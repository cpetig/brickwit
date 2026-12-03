//! M2 tests: multi-source projects, analysis, imports and interface exports, run with
//! wasmtime against host imports that record their calls.

use brickwit_core::{CompileError, Project, Source, analyze, compile_project};
use serde_json::{Value, json};
use wasmtime::component::{Component, Linker};
use wasmtime::{Engine, Store};

const MATH_WIT: &str = "package dep:math;
interface ops {
  square: func(x: s32) -> s32;
  log: func(v: s32);
}";

const DEMO_WIT: &str = "package cm:demo;
interface stats { mean: func(a: f64, b: f64) -> f64; }
world demo {
  import dep:math/ops;
  import offset: func(x: s32) -> s32;
  export calc: func(a: s32, b: s32) -> s32;
  export stats;
}
world other { export noop: func(); }";

// ---- block builders ----

fn num(id: &str, n: i64) -> Value {
    json!({ "type": "math_number", "id": id, "fields": { "NUM": n } })
}

fn param(id: &str, name: &str) -> Value {
    json!({ "type": "cm_param", "id": id, "fields": { "NAME": name } })
}

fn call(id: &str, iface: Option<&str>, func: &str, args: Vec<Value>) -> Value {
    let inputs: serde_json::Map<String, Value> = args
        .into_iter()
        .enumerate()
        .map(|(i, a)| (format!("ARG{i}"), json!({ "block": a })))
        .collect();
    json!({ "type": "cm_call", "id": id, "extraState": { "iface": iface, "func": func }, "inputs": inputs })
}

fn ret(id: &str, v: Value) -> Value {
    json!({ "type": "cm_return", "id": id, "inputs": { "VALUE": { "block": v } } })
}

fn arith(id: &str, op: &str, a: Value, b: Value) -> Value {
    json!({ "type": "math_arithmetic", "id": id, "fields": { "OP": op },
            "inputs": { "A": { "block": a }, "B": { "block": b } } })
}

/// Chains statements with `next`.
fn chain(mut stmts: Vec<Value>) -> Value {
    let mut tail = stmts.pop().unwrap();
    while let Some(mut s) = stmts.pop() {
        s["next"] = json!({ "block": tail });
        tail = s;
    }
    tail
}

fn workspace(key: &str, body: Vec<Value>) -> Value {
    json!({ "blocks": { "blocks": [{
        "type": "cm_function", "id": "fn", "fields": { "NAME": key },
        "inputs": { "BODY": { "block": chain(body) } },
    }] }, "variables": [] })
}

const OPS: Option<&str> = Some("dep:math/ops");

fn calc_workspace() -> Value {
    workspace(
        "calc",
        vec![
            call("log", OPS, "log", vec![param("pa", "a")]),
            ret(
                "ret",
                arith(
                    "sum",
                    "ADD",
                    call("sq", OPS, "square", vec![param("pa2", "a")]),
                    call("off", None, "offset", vec![param("pb", "b")]),
                ),
            ),
        ],
    )
}

fn mean_workspace() -> Value {
    workspace(
        "cm:demo/stats#mean",
        vec![ret(
            "ret",
            arith(
                "div",
                "DIVIDE",
                arith("add", "ADD", param("pa", "a"), param("pb", "b")),
                json!({ "type": "math_number", "id": "two", "fields": { "NUM": 2.5 } }),
            ),
        )],
    )
}

fn demo_project(deps_first: bool) -> Project {
    let mut sources = vec![
        Source::wit("deps.wit", MATH_WIT),
        Source::wit("demo.wit", DEMO_WIT),
    ];
    if !deps_first {
        sources.reverse();
    }
    Project {
        sources,
        world: "cm:demo/demo".into(),
        workspaces: [
            ("calc".to_owned(), calc_workspace()),
            ("cm:demo/stats#mean".to_owned(), mean_workspace()),
        ]
        .into(),
        ..Project::default()
    }
}

// ---- running ----

type Log = Vec<String>;

fn run(
    bytes: &[u8],
    setup: impl FnOnce(&mut Linker<Log>),
    test: impl FnOnce(&mut Store<Log>, &wasmtime::component::Instance),
) {
    let engine = Engine::default();
    let component = Component::new(&engine, bytes).expect("generated component is valid");
    let mut linker = Linker::new(&engine);
    setup(&mut linker);
    let mut store = Store::new(&engine, Log::new());
    let instance = linker
        .instantiate(&mut store, &component)
        .expect("instantiates");
    test(&mut store, &instance);
}

fn host_imports(linker: &mut Linker<Log>) {
    let mut ops = linker.instance("dep:math/ops").unwrap();
    ops.func_wrap("square", |mut s, (x,): (i32,)| {
        s.data_mut().push(format!("ops.square({x})"));
        Ok((x * x,))
    })
    .unwrap();
    ops.func_wrap("log", |mut s, (v,): (i32,)| {
        s.data_mut().push(format!("ops.log({v})"));
        Ok(())
    })
    .unwrap();
    linker
        .root()
        .func_wrap("offset", |mut s, (x,): (i32,)| {
            s.data_mut().push(format!("offset({x})"));
            Ok((x + 100,))
        })
        .unwrap();
}

fn check_demo(project: &Project) {
    let bytes = compile_project(project).expect("compiles");
    run(&bytes, host_imports, |store, instance| {
        let calc = instance
            .get_typed_func::<(i32, i32), (i32,)>(&mut *store, "calc")
            .unwrap();
        assert_eq!(calc.call(&mut *store, (3, 4)).unwrap(), (113,));
        assert_eq!(store.data(), &["ops.log(3)", "ops.square(3)", "offset(4)"]);

        let stats = instance
            .get_export_index(&mut *store, None, "cm:demo/stats")
            .unwrap();
        let mean = instance
            .get_export_index(&mut *store, Some(&stats), "mean")
            .unwrap();
        let mean = instance
            .get_typed_func::<(f64, f64), (f64,)>(&mut *store, mean)
            .unwrap();
        assert_eq!(mean.call(&mut *store, (3.0, 7.0)).unwrap(), (4.0,));
    });
}

#[test]
fn imports_and_interface_exports() {
    check_demo(&demo_project(true));
}

#[test]
fn sources_in_any_order() {
    check_demo(&demo_project(false));
}

#[test]
fn project_json_roundtrip() {
    let p = demo_project(true);
    let text = serde_json::to_string(&p).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["version"], 1);
    assert_eq!(v["sources"][0]["kind"], "wit");
    assert_eq!(v["sources"][0]["name"], "deps.wit");
    assert!(v["sources"][0]["text"].is_string());
    assert_eq!(serde_json::from_str::<Project>(&text).unwrap(), p);
}

#[test]
fn wasm_source_is_decoded() {
    // A library component exporting interface `cm:demo/stats`...
    let lib = Project {
        sources: vec![Source::wit(
            "lib.wit",
            "package cm:demo;
             interface stats { mean: func(a: f64, b: f64) -> f64; }
             world lib { export stats; }",
        )],
        world: "cm:demo/lib".into(),
        workspaces: [("cm:demo/stats#mean".to_owned(), mean_workspace())].into(),
        ..Project::default()
    };
    let lib_wasm = compile_project(&lib).unwrap();

    // ...is the interface source of a consumer, in a project with a separate wit source.
    let consumer = Project {
        sources: vec![
            Source::wit(
                "app.wit",
                "package app:x; world w { import cm:demo/stats; export twice: func(a: f64) -> f64; }",
            ),
            Source::wasm("lib.wasm", &lib_wasm),
        ],
        world: "app:x/w".into(),
        workspaces: [(
            "twice".to_owned(),
            workspace(
                "twice",
                vec![ret(
                    "r",
                    call(
                        "c",
                        Some("cm:demo/stats"),
                        "mean",
                        vec![param("p1", "a"), param("p2", "a")],
                    ),
                )],
            ),
        )]
        .into(),
        ..Project::default()
    };
    let a = analyze(&consumer).unwrap();
    assert!(a.worlds.contains(&"app:x/w".to_owned()));
    assert_eq!(a.imports[0].key, "cm:demo/stats#mean");
    assert!(a.wit_text.contains_key("cm:demo"));

    let bytes = compile_project(&consumer).unwrap();
    run(
        &bytes,
        |linker| {
            linker
                .instance("cm:demo/stats")
                .unwrap()
                .func_wrap("mean", |mut s, (a, b): (f64, f64)| {
                    s.data_mut().push(format!("mean({a}, {b})"));
                    Ok((a + b,))
                })
                .unwrap();
        },
        |store, instance| {
            let f = instance
                .get_typed_func::<(f64,), (f64,)>(&mut *store, "twice")
                .unwrap();
            assert_eq!(f.call(&mut *store, (1.5,)).unwrap(), (3.0,));
            assert_eq!(store.data(), &["mean(1.5, 1.5)"]);
        },
    );

    // A project made of the wasm source alone also analyzes.
    let only = Project {
        sources: vec![Source::wasm("lib.wasm", &lib_wasm)],
        ..Project::default()
    };
    let a = analyze(&only).unwrap();
    assert_eq!(a.world.as_deref(), Some("root:component/root"));
    assert_eq!(a.exports[0].key, "cm:demo/stats#mean");
}

#[test]
fn analysis() {
    let mut p = demo_project(true);
    p.sources.push(Source::wit(
        "extra.wit",
        "package cm:extra;
         interface res { resource blob; }
         world w {
           use res.{blob};
           /// Greets someone.
           import greet: func(name: borrow<blob>) -> own<blob>;
           import add: func(a: u64, b: u64) -> u64;
           export calc: func(a: s32) -> s32;
           export bad: func(s: borrow<blob>);
         }",
    ));
    let a = analyze(&p).unwrap();
    assert_eq!(a.worlds, ["cm:demo/demo", "cm:demo/other", "cm:extra/w"]);
    assert_eq!(a.world.as_deref(), Some("cm:demo/demo"));
    assert_eq!(
        a.exports.iter().map(|f| f.key.as_str()).collect::<Vec<_>>(),
        ["calc", "cm:demo/stats#mean"]
    );
    let square = a.imports.iter().find(|f| f.func == "square").unwrap();
    assert_eq!(square.key, "dep:math/ops#square");
    assert_eq!(square.iface.as_deref(), Some("dep:math/ops"));
    assert_eq!(square.params[0].name, "x");
    assert_eq!(square.params[0].ty, "s32");
    assert_eq!(square.result.as_deref(), Some("s32"));
    assert!(square.supported && square.unsupported_reason.is_none());
    assert!(a.wit_text["dep:math"].contains("square: func(x: s32) -> s32;"));

    // Select another world by bare name (unique) and see unsupported functions.
    p.world = "w".into();
    let a = analyze(&p).unwrap();
    assert_eq!(a.world.as_deref(), Some("cm:extra/w"));
    let greet = a.imports.iter().find(|f| f.func == "greet").unwrap();
    assert!(!greet.supported);
    assert_eq!(greet.docs, "Greets someone.");
    assert_eq!(greet.result.as_deref(), Some("blob"));
    assert!(
        greet
            .unsupported_reason
            .as_deref()
            .is_some_and(|r| r.contains("not supported yet")),
        "{greet:?}"
    );
    let bad = a.exports.iter().find(|f| f.func == "bad").unwrap();
    assert!(!bad.supported);

    // The toolbox has calls for supported imports only.
    let json = serde_json::to_value(&a).unwrap();
    let cats: Vec<&str> = json["toolbox"]["contents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        cats,
        [
            "Logic",
            "Loops",
            "Math",
            "Text",
            "Lists",
            "Tuples",
            "Variables",
            "Function",
            "World imports"
        ]
    );
    let calls = serde_json::to_string(&json["toolbox"]).unwrap();
    assert!(calls.contains("\"func\":\"add\""));
    assert!(!calls.contains("greet"));
    assert_eq!(json["toolbox"]["kind"], "categoryToolbox");

    // And the interface category of the demo world.
    p.world = "cm:demo/demo".into();
    let json = serde_json::to_value(analyze(&p).unwrap()).unwrap();
    let contents = json["toolbox"]["contents"].as_array().unwrap();
    let ops = contents
        .iter()
        .find(|c| c["name"] == "dep:math/ops")
        .unwrap();
    assert_eq!(ops["contents"].as_array().unwrap().len(), 2);
    assert_eq!(
        ops["contents"][0],
        json!({ "kind": "block", "type": "cm_call",
                "extraState": { "iface": "dep:math/ops", "func": "square" } })
    );
    assert!(contents.iter().any(|c| c["name"] == "World imports"));
    assert!(
        contents
            .iter()
            .any(|c| c["custom"] == "CMB_TYPED_VARIABLES")
    );
}

#[test]
fn world_selection() {
    let mut p = demo_project(true);
    p.world = String::new();
    let a = analyze(&p).unwrap();
    assert_eq!((a.world, a.exports.len(), a.imports.len()), (None, 0, 0));
    assert!(compile_project(&p).is_err());
    p.world = "nope:x/y".into();
    assert_eq!(analyze(&p).unwrap().world, None);

    // Exactly one world: picked automatically.
    p.sources.remove(1);
    p.sources.push(Source::wit(
        "w.wit",
        "package a:b; world only { export f: func(); }",
    ));
    p.world = String::new();
    assert_eq!(analyze(&p).unwrap().world.as_deref(), Some("a:b/only"));
}

#[test]
fn unsupported_export_fails_compile() {
    let p = Project {
        sources: vec![Source::wit(
            "w.wit",
            "package a:b; interface res { resource blob; } world w { use res.{blob}; export f: func(s: borrow<blob>); }",
        )],
        world: "a:b/w".into(),
        ..Project::default()
    };
    let e = compile_project(&p).unwrap_err();
    assert!(
        e.message.contains("export 'f'") && e.message.contains("not supported"),
        "{e}"
    );
}

#[test]
fn missing_workspace_fails_compile() {
    let mut p = demo_project(true);
    p.workspaces.remove("cm:demo/stats#mean");
    let e = compile_project(&p).unwrap_err();
    assert!(e.message.contains("cm:demo/stats#mean"), "{e}");
}

fn calc_error(body: Vec<Value>) -> CompileError {
    let mut p = demo_project(true);
    p.workspaces.insert("calc".into(), workspace("calc", body));
    compile_project(&p).unwrap_err()
}

#[test]
fn call_errors() {
    let bool_lit =
        |id: &str| json!({ "type": "logic_boolean", "id": id, "fields": { "BOOL": "TRUE" } });

    // wrong arity: too many arguments
    let e = calc_error(vec![
        call("c", OPS, "log", vec![num("n1", 1), num("n2", 2)]),
        ret("r", num("z", 0)),
    ]);
    assert_eq!(e.block_id.as_deref(), Some("c"), "{e}");
    assert!(e.message.contains("argument"), "{e}");

    // wrong arity: too few
    let e = calc_error(vec![call("c", OPS, "log", vec![]), ret("r", num("z", 0))]);
    assert_eq!(e.block_id.as_deref(), Some("c"), "{e}");

    // argument type mismatch: reported at the argument block
    let e = calc_error(vec![
        call("c", OPS, "log", vec![bool_lit("b")]),
        ret("r", num("z", 0)),
    ]);
    assert_eq!(e.block_id.as_deref(), Some("b"), "{e}");
    assert!(e.message.contains("type mismatch"), "{e}");

    // result type mismatch: bool where s32 is expected
    let e = calc_error(vec![ret(
        "r",
        arith(
            "a",
            "ADD",
            call("c", None, "offset", vec![num("n", 1)]),
            bool_lit("b"),
        ),
    )]);
    assert_eq!(e.block_id.as_deref(), Some("a"), "{e}");

    // unknown import
    let e = calc_error(vec![call("c", OPS, "nope", vec![]), ret("r", num("z", 0))]);
    assert_eq!(e.block_id.as_deref(), Some("c"), "{e}");
    assert!(e.message.contains("imports no function"), "{e}");

    // result-less call used as a value
    let e = calc_error(vec![ret("r", call("c", OPS, "log", vec![num("n", 1)]))]);
    assert_eq!(e.block_id.as_deref(), Some("c"), "{e}");
}

#[test]
fn unsupported_import_call_is_an_error() {
    let p = Project {
        sources: vec![Source::wit(
            "w.wit",
            "package a:b; interface res { resource blob; } world w { use res.{blob}; import greet: func(n: borrow<blob>); export f: func(); }",
        )],
        world: "a:b/w".into(),
        workspaces: [(
            "f".to_owned(),
            workspace("f", vec![call("c", None, "greet", vec![num("n", 1)])]),
        )]
        .into(),
        ..Project::default()
    };
    let e = compile_project(&p).unwrap_err();
    assert_eq!(e.block_id.as_deref(), Some("c"), "{e}");
    assert!(e.message.contains("not supported"), "{e}");
}

#[test]
fn m1_compile_still_takes_bare_world_name() {
    let wit = "package cm:demo; world demo { export calc: func(a: s32, b: s32) -> s32; }";
    let ws = workspace(
        "calc",
        vec![ret(
            "r",
            arith("a", "ADD", param("p", "a"), param("q", "b")),
        )],
    );
    let bytes = brickwit_core::compile(wit, "demo", &[&ws.to_string()]).unwrap();
    run(
        &bytes,
        |_| {},
        |store, instance| {
            let f = instance
                .get_typed_func::<(i32, i32), (i32,)>(&mut *store, "calc")
                .unwrap();
            assert_eq!(f.call(&mut *store, (2, 3)).unwrap(), (5,));
        },
    );
}
