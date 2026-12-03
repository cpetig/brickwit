//! M3: composition with bound wasm sources (wac-graph).

mod common;

use brickwit_core::{Project, Source, analyze, compile_project, compose_project};
use common::*;
use wasmtime::Engine;
use wasmtime::component::{Component, Val};

const OPS: &str = "dep:math/ops@1.0.0";
const BASE: &str = "dep:math/base@1.0.0";

const MATH_WIT: &str = "package dep:math@1.0.0;
interface base { double: func(x: s32) -> s32; }
interface ops {
  record point { x: s32, y: s32 }
  square: func(x: s32) -> s32;
  greet: func(name: string) -> string;
  origin: func() -> point;
}
world base-impl { export base; }
world ops-impl { import base; export ops; }";

/// Library exporting `base` (double).
fn base_lib() -> Vec<u8> {
    let p = project(
        &[("math.wit", MATH_WIT)],
        "dep:math/base-impl@1.0.0",
        vec![workspace(
            &format!("{BASE}#double"),
            &[],
            vec![ret(
                "r",
                arith("m", "MULTIPLY", param("p", "x"), num("two", 2)),
            )],
        )],
    );
    compile_project(&p).unwrap_or_else(|e| panic!("{e}"))
}

/// Library exporting `ops`, importing `base`: square(x) = double(x) * x / 2.
fn ops_lib() -> Vec<u8> {
    let point = format!("{OPS}#point");
    let p = project(
        &[("math.wit", MATH_WIT)],
        "dep:math/ops-impl@1.0.0",
        vec![
            workspace(
                &format!("{OPS}#square"),
                &[],
                vec![ret(
                    "r",
                    arith(
                        "d",
                        "DIVIDE",
                        arith(
                            "m",
                            "MULTIPLY",
                            call("c", Some(BASE), "double", vec![param("p1", "x")]),
                            param("p2", "x"),
                        ),
                        num("two", 2),
                    ),
                )],
            ),
            workspace(
                &format!("{OPS}#greet"),
                &[],
                vec![ret("r", join("j", text("t", "hello "), param("p", "name")))],
            ),
            workspace(
                &format!("{OPS}#origin"),
                &[],
                vec![ret(
                    "r",
                    record("rec", &point, vec![num("a", 7), num("b", 8)]),
                )],
            ),
        ],
    );
    compile_project(&p).unwrap_or_else(|e| panic!("{e}"))
}

const APP_WIT: &str = "package cm:app;
world app {
  import dep:math/ops@1.0.0;
  import other: func(x: s32) -> s32;
  export run: func(n: s32, who: string) -> tuple<s32, string, s32>;
}";

fn app_project(sources: Vec<Source>, bindings: &[(&str, &str)]) -> Project {
    let ws = workspace(
        "run",
        &[],
        vec![ret(
            "r",
            tuple(
                "t",
                "tuple<s32, string, s32>",
                vec![
                    arith(
                        "sum",
                        "ADD",
                        call("sq", Some(OPS), "square", vec![param("pn", "n")]),
                        call("ot", None, "other", vec![param("pn2", "n")]),
                    ),
                    call("gr", Some(OPS), "greet", vec![param("pw", "who")]),
                    field(
                        "fx",
                        &format!("{OPS}#point"),
                        "y",
                        call("or", Some(OPS), "origin", vec![]),
                    ),
                ],
            ),
        )],
    );
    let mut p = project(&[("app.wit", APP_WIT)], "cm:app/app", vec![ws]);
    p.sources.extend(sources);
    p.bindings = bindings
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    p
}

fn import_names(bytes: &[u8]) -> Vec<String> {
    let engine = Engine::default();
    let c = Component::new(&engine, bytes).unwrap();
    c.component_type()
        .imports(&engine)
        .map(|(n, _)| n.to_string())
        .collect()
}

#[test]
fn compose_with_bound_sources() {
    let (ops, base) = (ops_lib(), base_lib());
    let p = app_project(
        vec![
            Source::wasm("ops.wasm", &ops),
            Source::wasm("base.wasm", &base),
        ],
        &[(OPS, "ops.wasm"), (BASE, "base.wasm")],
    );

    let a = analyze(&p).unwrap();
    assert_eq!(a.bindable[OPS], ["ops.wasm"]);

    // without bindings the component still imports ops
    let mut unbound = p.clone();
    unbound.bindings.clear();
    let plain = compose_project(&unbound).unwrap();
    assert!(import_names(&plain).contains(&OPS.to_owned()));

    let bytes = compose_project(&p).unwrap_or_else(|e| panic!("{e}"));
    let imports = import_names(&bytes);
    assert_eq!(imports, ["other"], "only the unbound import remains");

    let mut rt = instantiate(&bytes, |linker| {
        linker
            .root()
            .func_wrap("other", |_, (x,): (i32,)| Ok((x + 1000,)))
            .unwrap();
    });
    // square(6) = double(6) * 6 / 2 = 36; other(6) = 1006
    let got = rt.ok("run", &[Val::S32(6), s("bob")]);
    assert!(
        same(
            &got,
            &Val::Tuple(vec![Val::S32(1042), s("hello bob"), Val::S32(8)])
        ),
        "{got:?}"
    );
}

#[test]
fn partially_bound_keeps_other_imports() {
    // ops bound, but its own `base` import is left open and surfaces as an import
    let ops = ops_lib();
    let p = app_project(vec![Source::wasm("ops.wasm", &ops)], &[(OPS, "ops.wasm")]);
    let bytes = compose_project(&p).unwrap_or_else(|e| panic!("{e}"));
    let mut imports = import_names(&bytes);
    imports.sort();
    assert_eq!(imports, [BASE, "other"]);
    let mut rt = instantiate(&bytes, |linker| {
        linker
            .root()
            .func_wrap("other", |_, (x,): (i32,)| Ok((x,)))
            .unwrap();
        linker
            .instance(BASE)
            .unwrap()
            .func_wrap("double", |_, (x,): (i32,)| Ok((x * 2,)))
            .unwrap();
    });
    assert!(matches!(
        rt.ok("run", &[Val::S32(4), s("x")]),
        Val::Tuple(_)
    ));
}

#[test]
fn version_mismatch_is_not_bindable() {
    let other_version = MATH_WIT.replace("@1.0.0", "@2.0.0");
    let p2 = project(
        &[("math.wit", &other_version)],
        "dep:math/base-impl@2.0.0",
        vec![workspace(
            "dep:math/base@2.0.0#double",
            &[],
            vec![ret("r", param("p", "x"))],
        )],
    );
    let v2 = compile_project(&p2).unwrap();
    let p = app_project(
        vec![
            Source::wasm("v2.wasm", &v2),
            Source::wasm("ops.wasm", &ops_lib()),
        ],
        &[],
    );
    let a = analyze(&p).unwrap();
    assert_eq!(a.bindable[OPS], ["ops.wasm"]);
    assert!(
        a.bindable
            .values()
            .all(|v| !v.contains(&"v2.wasm".to_owned()))
    );

    // binding a source that does not export the interface is an error
    let mut bad = p.clone();
    bad.bindings.insert(OPS.into(), "v2.wasm".into());
    let e = compose_project(&bad).unwrap_err();
    assert!(e.message.contains("does not export"), "{e}");

    // unknown source
    let mut bad = p.clone();
    bad.bindings.insert(OPS.into(), "nope.wasm".into());
    let e = compose_project(&bad).unwrap_err();
    assert!(e.message.contains("nope.wasm"), "{e}");
}

#[test]
fn no_bindings_is_plain_compile() {
    let p = app_project(vec![], &[]);
    // no wasm source needed for imports of a wit-only project
    let mut p = p;
    p.sources.push(Source::wit("math.wit", MATH_WIT));
    assert_eq!(compose_project(&p).unwrap(), compile_project(&p).unwrap());
}
