//! M4: notebook cells compiled into cell components and run in wasmtime; host closures
//! stand in for the designed component.

mod common;

use brickwit_core::{Cell, CompileError, Notebook, Project, analyze_cell, compile_cell};
use common::*;
use serde_json::{Value, json};
use wasmtime::component::{Linker, Val};

const STATS: &str = "cm:demo/stats@1.0.0";
const POINT: &str = "cm:demo/stats@1.0.0#point";

const WIT: &str = "package cm:demo@1.0.0;
interface stats {
  record point { x: s32, y: s32 }
  total: func(l: list<s32>) -> s32;
  origin: func() -> point;
  points: func(n: u32) -> list<point>;
  greet: func(name: string) -> string;
}
world demo {
  export stats;
  export calc: func(a: s32, b: s32) -> s32;
}";

fn cm_cell(body: Vec<Value>, value: Option<Value>) -> Value {
    let mut ins = Vec::new();
    if !body.is_empty() {
        ins.push(("BODY", chain(body)));
    }
    if let Some(v) = value {
        ins.push(("VALUE", v));
    }
    let b = bk("cm_cell", "hat", Value::Null, ins, Value::Null);
    json!({ "blocks": { "blocks": [b] }, "variables": [] })
}

fn code(id: &str, name: &str, ws: Value) -> Cell {
    Cell::Code {
        id: id.into(),
        name: name.into(),
        workspace: ws,
        output: None,
    }
}

fn nb(wit: &str, cells: Vec<Cell>) -> Project {
    Project {
        sources: vec![brickwit_core::Source::wit("demo.wit", wit)],
        notebook: Notebook { cells },
        ..Project::default()
    }
}

fn assert_block(id: &str, cond: Value, msg: &str) -> Value {
    bk(
        "cm_assert",
        id,
        json!({ "MSG": msg }),
        vec![("COND", cond)],
        Value::Null,
    )
}

fn cell_ref(id: &str, name: &str) -> Value {
    bk(
        "cm_cell_ref",
        id,
        Value::Null,
        vec![],
        json!({ "cell": name }),
    )
}

fn point(x: i32, y: i32) -> Val {
    rec(vec![("x", Val::S32(x)), ("y", Val::S32(y))])
}

/// Instantiates a cell component; the designed component is played by closures, earlier
/// cells by `cell-pts` (a list of points) and `cell-n` (an s32).
fn run_cell(p: &Project, id: &str) -> (Result<Option<Val>, String>, Vec<String>) {
    let bytes = compile_cell(p, id).unwrap_or_else(|e| panic!("{e}"));
    let mut rt = instantiate(&bytes, |linker: &mut Linker<Log>| {
        let root = &mut linker.root();
        root.func_new("calc", |_, _, args, results| {
            let (Val::S32(a), Val::S32(b)) = (&args[0], &args[1]) else {
                panic!()
            };
            results[0] = Val::S32(a * 10 + b);
            Ok(())
        })
        .unwrap();
        root.func_new("assert-failed", |mut st, _, args, _| {
            let Val::String(m) = &args[0] else { panic!() };
            st.data_mut().push(m.to_string());
            Ok(())
        })
        .unwrap();
        root.func_new("cell-pts", |_, _, _, results| {
            results[0] = Val::List(vec![point(1, 2), point(3, 4), point(5, 6)]);
            Ok(())
        })
        .unwrap();
        root.func_new("cell-n", |_, _, _, results| {
            results[0] = Val::S32(41);
            Ok(())
        })
        .unwrap();
        let mut stats = linker.instance(STATS).unwrap();
        stats
            .func_new("total", |_, _, args, results| {
                let Val::List(l) = &args[0] else { panic!() };
                let t: i32 = l
                    .iter()
                    .map(|v| if let Val::S32(x) = v { *x } else { 0 })
                    .sum();
                results[0] = Val::S32(t);
                Ok(())
            })
            .unwrap();
        stats
            .func_new("origin", |_, _, _, results| {
                results[0] = point(0, 0);
                Ok(())
            })
            .unwrap();
        stats
            .func_new("points", |_, _, args, results| {
                let Val::U32(n) = &args[0] else { panic!() };
                results[0] = Val::List((0..*n as i32).map(|i| point(i, i * i)).collect());
                Ok(())
            })
            .unwrap();
        stats
            .func_new("greet", |_, _, args, results| {
                let Val::String(n) = &args[0] else { panic!() };
                results[0] = Val::String(format!("hi {n}"));
                Ok(())
            })
            .unwrap();
    });
    let r = rt.call("run", &[]).map_err(|e| format!("{e:?}"));
    (r, std::mem::take(&mut rt.store.data_mut().clone()))
}

fn analysis(p: &Project, id: &str) -> brickwit_core::CellAnalysis {
    analyze_cell(p, id).unwrap_or_else(|e| panic!("{e}"))
}

fn err(p: &Project, id: &str) -> CompileError {
    analyze_cell(p, id).expect_err("expected an error")
}

#[test]
fn calls_world_level_and_interface_exports() {
    let list = lcreate(
        "l",
        "list<s32>",
        vec![num("a", 1), num("b", 2), num("c", 3)],
    );
    let p = nb(
        WIT,
        vec![code(
            "c1",
            "main",
            cm_cell(
                vec![],
                Some(call(
                    "k",
                    None,
                    "calc",
                    vec![num("two", 2), call("t", Some(STATS), "total", vec![list])],
                )),
            ),
        )],
    );
    let a = analysis(&p, "c1");
    assert_eq!(a.result_type, "s32");
    assert!(a.refs.is_empty());
    assert!(a.interfaces.contains(&STATS.to_owned()));
    assert!(a.functions.contains(&"calc".to_owned()));
    assert!(a.functions.contains(&"assert-failed".to_owned()));
    assert!(a.wit.contains("world cell"), "{}", a.wit);
    assert!(a.wit.contains("run"), "{}", a.wit);
    let (r, log) = run_cell(&p, "c1");
    assert_eq!(r.unwrap().unwrap(), Val::S32(2 * 10 + 6));
    assert!(log.is_empty());
}

#[test]
fn infers_result_types() {
    let ty = |value: Value| {
        let p = nb(WIT, vec![code("c", "x", cm_cell(vec![], Some(value)))]);
        analysis(&p, "c").result_type
    };
    assert_eq!(ty(num("n", 5)), "s32");
    assert_eq!(
        ty(bk(
            "math_number",
            "f",
            json!({ "NUM": 1.5 }),
            vec![],
            Value::Null
        )),
        "f64"
    );
    assert_eq!(ty(text("t", "hi")), "string");
    assert_eq!(ty(chr("c", "x")), "char");
    assert_eq!(
        ty(bk(
            "logic_boolean",
            "b",
            json!({ "BOOL": "TRUE" }),
            vec![],
            Value::Null
        )),
        "bool"
    );
    assert_eq!(
        ty(call("k", None, "calc", vec![num("a", 1), num("b", 2)])),
        "s32"
    );
    assert_eq!(ty(call("k", Some(STATS), "origin", vec![])), POINT);
    assert_eq!(
        ty(call("k", Some(STATS), "points", vec![num("a", 3)])),
        format!("list<{POINT}>")
    );
    assert_eq!(
        ty(record("r", POINT, vec![num("a", 1), num("b", 2)])),
        POINT
    );
    assert_eq!(
        ty(lcreate("l", "list<string>", vec![text("t", "a")])),
        "list<string>"
    );
    assert_eq!(
        ty(tuple(
            "tu",
            "tuple<s32, string>",
            vec![num("a", 1), text("t", "a")]
        )),
        "tuple<s32, string>"
    );
    // no VALUE: no result
    let p = nb(WIT, vec![code("c", "x", cm_cell(vec![], None))]);
    assert_eq!(analysis(&p, "c").result_type, "");
    let (r, _) = run_cell(&p, "c");
    assert_eq!(r.unwrap(), None);
}

#[test]
fn compound_results_come_back() {
    let p = nb(
        WIT,
        vec![code(
            "c",
            "x",
            cm_cell(
                vec![],
                Some(call("k", Some(STATS), "points", vec![num("a", 3)])),
            ),
        )],
    );
    let (r, _) = run_cell(&p, "c");
    assert_eq!(
        r.unwrap().unwrap(),
        Val::List(vec![point(0, 0), point(1, 1), point(2, 4)])
    );
}

#[test]
fn cell_refs_with_compound_types() {
    let get_x = field(
        "fx",
        POINT,
        "x",
        lget("g", cell_ref("r1", "pts"), num("one", 1)),
    );
    let p = nb(
        WIT,
        vec![
            code(
                "c1",
                "pts",
                cm_cell(
                    vec![],
                    Some(call("k", Some(STATS), "points", vec![num("a", 3)])),
                ),
            ),
            Cell::Markdown {
                id: "md".into(),
                text: "# hello".into(),
            },
            code("c2", "n", cm_cell(vec![], Some(num("v", 41)))),
            code(
                "c3",
                "sum",
                cm_cell(
                    vec![],
                    Some(arith(
                        "add",
                        "ADD",
                        get_x,
                        // a second ref to a scalar cell; same cell twice is deduplicated
                        arith("m", "ADD", cell_ref("r2", "n"), cell_ref("r3", "n")),
                    )),
                ),
            ),
            code("c4", "whole", cm_cell(vec![], Some(cell_ref("r4", "pts")))),
        ],
    );
    let a = analysis(&p, "c3");
    assert_eq!(a.result_type, "s32");
    assert_eq!(a.refs, ["pts", "n"]);
    assert!(a.functions.contains(&"cell-pts".to_owned()));
    assert!(a.functions.contains(&"cell-n".to_owned()));
    assert!(a.wit.contains("cell-pts"), "{}", a.wit);
    let (r, _) = run_cell(&p, "c3");
    // points[1].x = 3, n = 41 (twice)
    assert_eq!(r.unwrap().unwrap(), Val::S32(3 + 82));

    let w = analysis(&p, "c4");
    assert_eq!(w.result_type, format!("list<{POINT}>"));
    let (r, _) = run_cell(&p, "c4");
    assert_eq!(
        r.unwrap().unwrap(),
        Val::List(vec![point(1, 2), point(3, 4), point(5, 6)])
    );
}

#[test]
fn assertions_pass_and_fail() {
    let ok = assert_block(
        "as1",
        cmp("eq", "EQ", num("a", 2), num("b", 2)),
        "two is two",
    );
    let bad = assert_block(
        "as2",
        cmp("ne", "EQ", num("c", 1), num("d", 2)),
        "one is not two",
    );
    let p = nb(
        WIT,
        vec![
            code("pass", "p", cm_cell(vec![ok.clone()], Some(num("v", 7)))),
            code("fail", "f", cm_cell(vec![ok, bad], Some(num("v", 7)))),
        ],
    );
    let (r, log) = run_cell(&p, "pass");
    assert_eq!(r.unwrap().unwrap(), Val::S32(7));
    assert!(log.is_empty());
    let (r, log) = run_cell(&p, "fail");
    assert!(r.is_err(), "the cell traps after reporting");
    assert_eq!(log, ["one is not two"]);
}

#[test]
fn errors_carry_block_ids() {
    // forward reference
    let p = nb(
        WIT,
        vec![
            code(
                "c1",
                "first",
                cm_cell(vec![], Some(cell_ref("bad", "second"))),
            ),
            code("c2", "second", cm_cell(vec![], Some(num("v", 1)))),
        ],
    );
    let e = err(&p, "c1");
    assert_eq!(e.block_id.as_deref(), Some("bad"));
    assert!(e.message.contains("forward reference"), "{e}");
    assert!(compile_cell(&p, "c1").is_err());
    // the later cell is fine
    assert_eq!(analysis(&p, "c2").result_type, "s32");

    // unknown cell, self reference
    let p = nb(
        WIT,
        vec![code(
            "c1",
            "me",
            cm_cell(vec![], Some(cell_ref("u", "nobody"))),
        )],
    );
    let e = err(&p, "c1");
    assert_eq!(e.block_id.as_deref(), Some("u"));
    assert!(e.message.contains("unknown cell 'nobody'"), "{e}");
    let p = nb(
        WIT,
        vec![code("c1", "me", cm_cell(vec![], Some(cell_ref("u", "me"))))],
    );
    assert!(err(&p, "c1").message.contains("itself"));

    // an error in the referenced cell is reported at the reference
    let p = nb(
        WIT,
        vec![
            code(
                "c1",
                "broken",
                cm_cell(vec![], Some(arith("m", "ADD", num("a", 1), text("t", "x")))),
            ),
            code("c2", "user", cm_cell(vec![], Some(cell_ref("r", "broken")))),
        ],
    );
    assert_eq!(err(&p, "c1").block_id.as_deref(), Some("m"));
    let e = err(&p, "c2");
    assert_eq!(e.block_id.as_deref(), Some("r"));
    assert!(e.message.contains("broken"), "{e}");

    // reference to a cell without a result; non-kebab name
    let p = nb(
        WIT,
        vec![
            code("c1", "quiet", cm_cell(vec![], None)),
            code("c2", "Loud Name", cm_cell(vec![], Some(num("v", 1)))),
            code("c3", "user", cm_cell(vec![], Some(cell_ref("r", "quiet")))),
            code(
                "c4",
                "user2",
                cm_cell(vec![], Some(cell_ref("r2", "Loud Name"))),
            ),
        ],
    );
    assert!(err(&p, "c3").message.contains("no result value"));
    let e = err(&p, "c4");
    assert_eq!(e.block_id.as_deref(), Some("r2"));
    assert!(
        e.message.contains("kebab") || e.message.contains("lowercase"),
        "{e}"
    );

    // a markdown cell, a missing cell, no hat block
    let p = nb(
        WIT,
        vec![
            Cell::Markdown {
                id: "m".into(),
                text: String::new(),
            },
            code("c", "x", json!({})),
        ],
    );
    assert!(err(&p, "m").message.contains("not a code cell"));
    assert!(err(&p, "zzz").message.contains("no cell"));
    assert!(err(&p, "c").message.contains("cm_cell"));

    // cm_return is for functions
    let p = nb(
        WIT,
        vec![code("c", "x", cm_cell(vec![ret("rr", num("a", 1))], None))],
    );
    assert_eq!(err(&p, "c").block_id.as_deref(), Some("rr"));
}

#[test]
fn world_level_types_are_rejected_clearly() {
    let wit = "package cm:wl@1.0.0;
world w {
  record wr { a: s32 }
  export mk: func() -> wr;
  export plain: func() -> s32;
}";
    let p = nb(
        wit,
        vec![
            code(
                "c1",
                "a",
                cm_cell(vec![], Some(call("k", None, "mk", vec![]))),
            ),
            code(
                "c2",
                "b",
                cm_cell(vec![], Some(call("k2", None, "plain", vec![]))),
            ),
        ],
    );
    let e = err(&p, "c1");
    assert_eq!(e.block_id.as_deref(), Some("k"));
    assert!(e.message.contains("world level"), "{e}");
    assert!(compile_cell(&p, "c1").is_err());
    // other functions of that world still work
    assert_eq!(analysis(&p, "c2").result_type, "s32");
}

#[test]
fn cell_toolbox_categories() {
    let p = nb(
        WIT,
        vec![
            code("c1", "first", cm_cell(vec![], Some(num("v", 1)))),
            code("c2", "second", cm_cell(vec![], None)),
        ],
    );
    let a = analysis(&p, "c2");
    let cats = a.toolbox["contents"].as_array().unwrap();
    let names: Vec<&str> = cats.iter().filter_map(|c| c["name"].as_str()).collect();
    assert!(!names.contains(&"Function"), "{names:?}");
    for want in ["Component", "Cells", "Test", "Logic", "Variables"] {
        assert!(names.contains(&want), "{want} in {names:?}");
    }
    let find = |n: &str| cats.iter().find(|c| c["name"] == n).unwrap();
    let cells = find("Cells")["contents"].as_array().unwrap();
    assert_eq!(cells.len(), 1);
    assert_eq!(cells[0]["type"], "cm_cell_ref");
    assert_eq!(cells[0]["extraState"], json!({ "cell": "first" }));
    let comp = find("Component")["contents"].as_array().unwrap();
    assert_eq!(comp.len(), 5, "4 interface functions + calc");
    assert!(comp.iter().all(|b| b["type"] == "cm_call"));
    assert_eq!(find("Test")["contents"][0]["type"], "cm_assert");
    // the first cell has nothing before it
    assert!(
        !analysis(&p, "c1").toolbox["contents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "Cells")
    );
}

#[test]
fn notebook_json_shape() {
    let mut p = nb(
        WIT,
        vec![
            Cell::Markdown {
                id: "m".into(),
                text: "hi".into(),
            },
            Cell::Code {
                id: "c".into(),
                name: "x".into(),
                workspace: json!({ "blocks": {} }),
                output: Some(json!({ "value": 1, "type": "s32" })),
            },
        ],
    );
    let v = serde_json::to_value(&p).unwrap();
    assert_eq!(
        v["notebook"]["cells"][0],
        json!({ "kind": "markdown", "id": "m", "text": "hi" })
    );
    assert_eq!(
        v["notebook"]["cells"][1],
        json!({ "kind": "code", "id": "c", "name": "x", "workspace": { "blocks": {} },
                "output": { "value": 1, "type": "s32" } })
    );
    let back: Project = serde_json::from_value(v).unwrap();
    assert_eq!(back, p);
    // output is optional, and an empty notebook is omitted from the file
    let c: Cell =
        serde_json::from_value(json!({ "kind": "code", "id": "c", "name": "x" })).unwrap();
    assert!(matches!(c, Cell::Code { output: None, .. }));
    p.notebook = Notebook::default();
    assert!(serde_json::to_value(&p).unwrap().get("notebook").is_none());
    let old: Project = serde_json::from_str(r#"{"version":1}"#).unwrap();
    assert!(old.notebook.is_empty());
}
