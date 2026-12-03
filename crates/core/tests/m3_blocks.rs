//! M3: the new blocks (match, for each, lists, records, variants, flags, ...), imports of
//! rich types, small integers, error reporting, analysis.

mod common;

use brickwit_core::{CompileError, Project, analyze, compile_project};
use common::*;
use serde_json::json;
use wasmtime::component::Val;

const WIT: &str = "package cm:blk;
interface types {
  record point { x: s32, y: s32 }
  variant shape { circle(f64), rect(point), named(string), unit }
  enum color { red, green, blue }
  flags perms { read, write, exec }
}
world blk {
  use types.{point, shape, color, perms};
  import host-shout: func(s: string) -> string;
  import host-sum: func(ps: list<point>) -> point;
  import host-find: func(x: u32) -> option<string>;
  import host-shape: func(n: u32) -> shape;
  import host-log: func(m: string);
  export area: func(s: shape) -> f64;
  export mk: func(n: s32) -> shape;
  export swap: func(p: point) -> point;
  export next-color: func(c: color) -> color;
  export is-red: func(c: color) -> bool;
  export can-write: func(p: perms) -> bool;
  export rw: func() -> perms;
  export build: func(n: u32) -> list<u32>;
  export total: func(l: list<u32>) -> u32;
  export get: func(l: list<u32>, i: u32) -> u32;
  export unwrap-or: func(o: option<u32>, d: u32) -> u32;
  export safe-div: func(a: u32, b: u32) -> result<u32, string>;
  export names: func(l: list<string>) -> string;
  export shout: func(s: string) -> string;
  export sum-pts: func(a: s32, b: s32) -> point;
  export find: func(x: u32) -> string;
  export shape-name: func(n: u32) -> string;
  export wrap-u8: func(a: u8, b: u8) -> u8;
  export dec-s8: func(a: s8) -> s8;
  export mul-s16: func(a: s16, b: s16) -> s16;
  export cmp-u8: func(a: u8, b: u8) -> bool;
  export append3: func(l: list<string>) -> list<string>;
  export pt-list: func() -> list<point>;
  export sum-xy: func(l: list<point>) -> s32;
}";

const SHAPE: &str = "cm:blk/types#shape";
const POINT: &str = "cm:blk/types#point";
const COLOR: &str = "cm:blk/types#color";
const PERMS: &str = "cm:blk/types#perms";

fn pt(x: i32, y: i32) -> Val {
    rec(vec![("x", Val::S32(x)), ("y", Val::S32(y))])
}

fn workspaces() -> Vec<(String, serde_json::Value)> {
    let sel = |id: &str, v: &str| field(id, POINT, "x", getv(&format!("{id}g"), v));
    let _ = sel;
    vec![
        // area: circle -> r*r*3, rect -> x*y, others 0
        workspace(
            "area",
            &[("r", "r", "f64"), ("p", "p", POINT), ("n", "n", "string")],
            vec![matchb(
                "m",
                SHAPE,
                param("sp", "s"),
                vec![
                    (
                        "circle",
                        Some("r"),
                        ret(
                            "ret1",
                            arith(
                                "mul",
                                "MULTIPLY",
                                arith("mul0", "MULTIPLY", getv("g1", "r"), getv("g2", "r")),
                                bk(
                                    "math_number",
                                    "three",
                                    json!({ "NUM": 3 }),
                                    vec![],
                                    json!(null),
                                ),
                            ),
                        ),
                    ),
                    (
                        "rect",
                        Some("p"),
                        ret(
                            "ret2",
                            // x*y as f64 is not possible; use x only via comparison
                            bk(
                                "math_number",
                                "k",
                                json!({ "NUM": 12 }),
                                vec![],
                                json!(null),
                            ),
                        ),
                    ),
                    (
                        "named",
                        Some("n"),
                        ret(
                            "ret3",
                            bk(
                                "math_number",
                                "k2",
                                json!({ "NUM": 99 }),
                                vec![],
                                json!(null),
                            ),
                        ),
                    ),
                    (
                        "unit",
                        None,
                        ret(
                            "ret4",
                            bk(
                                "math_number",
                                "k3",
                                json!({ "NUM": 0 }),
                                vec![],
                                json!(null),
                            ),
                        ),
                    ),
                ],
            )],
        ),
        workspace(
            "mk",
            &[],
            vec![ifb(
                "if",
                cmp("c", "EQ", param("pn", "n"), num("z", 0)),
                ret(
                    "r0",
                    variant(
                        "v0",
                        SHAPE,
                        "circle",
                        Some(bk(
                            "math_number",
                            "f",
                            json!({ "NUM": 1.5 }),
                            vec![],
                            json!(null),
                        )),
                    ),
                ),
                Some(chain(vec![
                    ifb(
                        "if2",
                        cmp("c2", "EQ", param("pn2", "n"), num("one", 1)),
                        ret("r1", variant("v1", SHAPE, "unit", None)),
                        None,
                    ),
                    ret(
                        "r2",
                        variant(
                            "v2",
                            SHAPE,
                            "rect",
                            Some(record(
                                "rec",
                                POINT,
                                vec![
                                    param("pn3", "n"),
                                    arith("dbl", "ADD", param("pn4", "n"), param("pn5", "n")),
                                ],
                            )),
                        ),
                    ),
                ])),
            )],
        ),
        workspace(
            "swap",
            &[],
            vec![ret(
                "r",
                record(
                    "rec",
                    POINT,
                    vec![
                        field("fy", POINT, "y", param("p1", "p")),
                        field("fx", POINT, "x", param("p2", "p")),
                    ],
                ),
            )],
        ),
        workspace(
            "next-color",
            &[],
            vec![matchb(
                "m",
                COLOR,
                param("c", "c"),
                vec![
                    ("red", None, ret("r1", variant("v1", COLOR, "green", None))),
                    ("green", None, ret("r2", variant("v2", COLOR, "blue", None))),
                    ("blue", None, ret("r3", variant("v3", COLOR, "red", None))),
                ],
            )],
        ),
        workspace(
            "is-red",
            &[],
            vec![ret(
                "r",
                cmp("c", "EQ", param("p", "c"), variant("v", COLOR, "red", None)),
            )],
        ),
        workspace(
            "can-write",
            &[],
            vec![ret("r", flags_has("h", PERMS, "write", param("p", "p")))],
        ),
        workspace(
            "rw",
            &[],
            vec![ret("r", flags("f", PERMS, &["read", "write"]))],
        ),
        workspace(
            "build",
            &[("l", "l", "list<u32>"), ("i", "i", "u32")],
            vec![
                whiles(
                    "w",
                    cmp("lt", "LT", getv("gi", "i"), param("pn", "n")),
                    chain(vec![
                        setv(
                            "s1",
                            "l",
                            lappend(
                                "ap",
                                getv("gl", "l"),
                                arith("sq", "MULTIPLY", getv("gi2", "i"), getv("gi3", "i")),
                            ),
                        ),
                        setv(
                            "s2",
                            "i",
                            arith("inc", "ADD", getv("gi4", "i"), num("one", 1)),
                        ),
                    ]),
                ),
                ret("r", getv("gl2", "l")),
            ],
        ),
        workspace(
            "total",
            &[("x", "x", "u32"), ("t", "t", "u32")],
            vec![
                foreach(
                    "fe",
                    "x",
                    param("pl", "l"),
                    setv(
                        "st",
                        "t",
                        arith("add", "ADD", getv("gt", "t"), getv("gx", "x")),
                    ),
                ),
                ret("r", getv("gt2", "t")),
            ],
        ),
        workspace(
            "get",
            &[],
            vec![ret("r", lget("g", param("pl", "l"), param("pi", "i")))],
        ),
        workspace(
            "unwrap-or",
            &[("v", "v", "u32")],
            vec![
                matchb(
                    "m",
                    "option<u32>",
                    param("po", "o"),
                    vec![("some", Some("v"), ret("r1", getv("gv", "v")))],
                ),
                ret("r2", param("pd", "d")),
            ],
        ),
        workspace(
            "safe-div",
            &[],
            vec![ifb(
                "if",
                cmp("c", "EQ", param("pb", "b"), num("z", 0)),
                ret(
                    "r1",
                    variant(
                        "e",
                        "result<u32, string>",
                        "err",
                        Some(text("t", "div by zero")),
                    ),
                ),
                Some(ret(
                    "r2",
                    variant(
                        "o",
                        "result<u32, string>",
                        "ok",
                        Some(arith("d", "DIVIDE", param("pa", "a"), param("pb2", "b"))),
                    ),
                )),
            )],
        ),
        workspace(
            "names",
            &[("x", "x", "string"), ("acc", "acc", "string")],
            vec![
                foreach(
                    "fe",
                    "x",
                    param("pl", "l"),
                    setv(
                        "s",
                        "acc",
                        join(
                            "j",
                            join("j0", getv("ga", "acc"), getv("gx", "x")),
                            text("sep", ","),
                        ),
                    ),
                ),
                ret("r", getv("ga2", "acc")),
            ],
        ),
        workspace(
            "shout",
            &[],
            vec![ret(
                "r",
                call("c", None, "host-shout", vec![param("p", "s")]),
            )],
        ),
        workspace(
            "sum-pts",
            &[],
            vec![ret(
                "r",
                call(
                    "c",
                    None,
                    "host-sum",
                    vec![lcreate(
                        "l",
                        &format!("list<{POINT}>"),
                        vec![
                            record("r1", POINT, vec![param("pa", "a"), num("n1", 1)]),
                            record("r2", POINT, vec![param("pb", "b"), num("n2", 2)]),
                        ],
                    )],
                ),
            )],
        ),
        workspace(
            "find",
            &[("v", "v", "string")],
            vec![
                matchb(
                    "m",
                    "option<string>",
                    call("c", None, "host-find", vec![param("px", "x")]),
                    vec![("some", Some("v"), ret("r1", getv("gv", "v")))],
                ),
                ret("r2", text("none", "<none>")),
            ],
        ),
        workspace(
            "shape-name",
            &[("n", "n", "string")],
            vec![
                matchb(
                    "m",
                    SHAPE,
                    call("c", None, "host-shape", vec![param("pn", "n")]),
                    vec![
                        ("circle", None, ret("r1", text("t1", "circle"))),
                        ("named", Some("n"), ret("r2", getv("gn", "n"))),
                    ],
                ),
                ret("r3", text("t3", "other")),
            ],
        ),
        workspace(
            "wrap-u8",
            &[],
            vec![ret(
                "r",
                arith("a", "ADD", param("pa", "a"), param("pb", "b")),
            )],
        ),
        workspace(
            "dec-s8",
            &[],
            vec![ret(
                "r",
                arith("a", "MINUS", param("pa", "a"), num("one", 1)),
            )],
        ),
        workspace(
            "mul-s16",
            &[],
            vec![ret(
                "r",
                arith("a", "MULTIPLY", param("pa", "a"), param("pb", "b")),
            )],
        ),
        workspace(
            "cmp-u8",
            &[],
            vec![ret("r", cmp("c", "GT", param("pa", "a"), param("pb", "b")))],
        ),
        workspace(
            "append3",
            &[],
            vec![ret(
                "r",
                lappend(
                    "ap",
                    lappend("ap2", param("pl", "l"), text("a", "x")),
                    text("b", "y"),
                ),
            )],
        ),
        workspace(
            "pt-list",
            &[],
            vec![ret(
                "r",
                lcreate(
                    "l",
                    &format!("list<{POINT}>"),
                    vec![
                        record("r1", POINT, vec![num("a", 1), num("b", 2)]),
                        record("r2", POINT, vec![num("c", 3), num("d", 4)]),
                    ],
                ),
            )],
        ),
        workspace(
            "sum-xy",
            &[("p", "p", POINT), ("t", "t", "s32")],
            vec![
                foreach(
                    "fe",
                    "p",
                    param("pl", "l"),
                    setv(
                        "s",
                        "t",
                        arith(
                            "add",
                            "ADD",
                            arith(
                                "a1",
                                "ADD",
                                getv("gt", "t"),
                                field("fx", POINT, "x", getv("gp1", "p")),
                            ),
                            field("fy", POINT, "y", getv("gp2", "p")),
                        ),
                    ),
                ),
                ret("r", getv("gt2", "t")),
            ],
        ),
    ]
}

fn build() -> Project {
    project(&[("blk.wit", WIT)], "cm:blk/blk", workspaces())
}

fn runtime() -> Rt {
    let bytes = compile_project(&build()).unwrap_or_else(|e| panic!("{e}"));
    instantiate(&bytes, |linker| {
        let root = &mut linker.root();
        root.func_new("host-shout", |mut st, _, args, results| {
            let Val::String(x) = &args[0] else { panic!() };
            st.data_mut().push(format!("shout({x})"));
            results[0] = s(&x.to_uppercase());
            Ok(())
        })
        .unwrap();
        root.func_new("host-sum", |_, _, args, results| {
            let Val::List(l) = &args[0] else { panic!() };
            let (mut x, mut y) = (0, 0);
            for p in l {
                let Val::Record(f) = p else { panic!() };
                let (Val::S32(a), Val::S32(b)) = (&f[0].1, &f[1].1) else {
                    panic!()
                };
                x += a;
                y += b;
            }
            results[0] = pt(x, y);
            Ok(())
        })
        .unwrap();
        root.func_new("host-find", |_, _, args, results| {
            let Val::U32(x) = args[0] else { panic!() };
            results[0] = if x == 0 {
                none()
            } else {
                some(s(&format!("found{x}")))
            };
            Ok(())
        })
        .unwrap();
        root.func_new("host-shape", |_, _, args, results| {
            let Val::U32(x) = args[0] else { panic!() };
            results[0] = match x {
                0 => var("circle", Some(Val::Float64(1.0))),
                1 => var("named", Some(s("hexagon"))),
                _ => var("unit", None),
            };
            Ok(())
        })
        .unwrap();
        root.func_new("host-log", |_, _, _, _| Ok(())).unwrap();
    })
}

#[test]
fn matching_and_constructing() {
    let mut rt = runtime();
    let f = |x| Val::Float64(x);
    assert!(same(
        &rt.ok("area", &[var("circle", Some(f(2.0)))]),
        &f(12.0)
    ));
    assert!(same(
        &rt.ok("area", &[var("rect", Some(pt(1, 2)))]),
        &f(12.0)
    ));
    assert!(same(
        &rt.ok("area", &[var("named", Some(s("q")))]),
        &f(99.0)
    ));
    assert!(same(&rt.ok("area", &[var("unit", None)]), &f(0.0)));
    assert!(same(
        &rt.ok("mk", &[Val::S32(0)]),
        &var("circle", Some(f(1.5)))
    ));
    assert!(same(&rt.ok("mk", &[Val::S32(1)]), &var("unit", None)));
    assert!(same(
        &rt.ok("mk", &[Val::S32(5)]),
        &var("rect", Some(pt(5, 10)))
    ));
    assert!(same(&rt.ok("swap", &[pt(1, 2)]), &pt(2, 1)));
    for (a, b) in [("red", "green"), ("green", "blue"), ("blue", "red")] {
        assert!(same(
            &rt.ok("next-color", &[Val::Enum(a.into())]),
            &Val::Enum(b.into())
        ));
    }
    assert!(matches!(
        rt.ok("is-red", &[Val::Enum("red".into())]),
        Val::Bool(true)
    ));
    assert!(matches!(
        rt.ok("is-red", &[Val::Enum("blue".into())]),
        Val::Bool(false)
    ));
    let flags = |f: &[&str]| Val::Flags(f.iter().map(|s| s.to_string()).collect());
    assert!(matches!(
        rt.ok("can-write", &[flags(&["write"])]),
        Val::Bool(true)
    ));
    assert!(matches!(
        rt.ok("can-write", &[flags(&["read", "exec"])]),
        Val::Bool(false)
    ));
    assert!(same(&rt.ok("rw", &[]), &flags(&["read", "write"])));
    assert!(matches!(
        rt.ok("unwrap-or", &[some(Val::U32(4)), Val::U32(9)]),
        Val::U32(4)
    ));
    assert!(matches!(
        rt.ok("unwrap-or", &[none(), Val::U32(9)]),
        Val::U32(9)
    ));
    assert!(same(
        &rt.ok("safe-div", &[Val::U32(9), Val::U32(2)]),
        &ok_(Some(Val::U32(4)))
    ));
    assert!(same(
        &rt.ok("safe-div", &[Val::U32(9), Val::U32(0)]),
        &err_(Some(s("div by zero")))
    ));
}

#[test]
fn lists_and_loops() {
    let mut rt = runtime();
    let list = |v: &[u32]| Val::List(v.iter().copied().map(Val::U32).collect());
    assert!(same(
        &rt.ok("build", &[Val::U32(5)]),
        &list(&[0, 1, 4, 9, 16])
    ));
    assert!(same(&rt.ok("build", &[Val::U32(0)]), &list(&[])));
    assert!(matches!(
        rt.ok("total", &[list(&[1, 2, 3, 4])]),
        Val::U32(10)
    ));
    assert!(matches!(rt.ok("total", &[list(&[])]), Val::U32(0)));
    assert!(matches!(
        rt.ok("get", &[list(&[7, 8, 9]), Val::U32(2)]),
        Val::U32(9)
    ));
    assert!(same(
        &rt.ok("names", &[Val::List(vec![s("a"), s("bc")])]),
        &s("a,bc,")
    ));
    assert!(same(
        &rt.ok("append3", &[Val::List(vec![s("w")])]),
        &Val::List(vec![s("w"), s("x"), s("y")])
    ));
    assert!(same(
        &rt.ok("append3", &[Val::List(vec![])]),
        &Val::List(vec![s("x"), s("y")])
    ));
    assert!(same(
        &rt.ok("pt-list", &[]),
        &Val::List(vec![pt(1, 2), pt(3, 4)])
    ));
    assert!(matches!(
        rt.ok("sum-xy", &[Val::List(vec![pt(1, 2), pt(3, 4), pt(-10, 0)])]),
        Val::S32(0)
    ));
    // out of range traps (and poisons the instance, so use fresh ones)
    assert!(rt.call("get", &[list(&[7, 8, 9]), Val::U32(3)]).is_err());
    assert!(runtime().call("get", &[list(&[]), Val::U32(0)]).is_err());
}

#[test]
fn imports_with_rich_types() {
    let mut rt = runtime();
    assert!(same(&rt.ok("shout", &[s("héllo")]), &s("HÉLLO")));
    assert_eq!(rt.store.data(), &["shout(héllo)"]);
    assert!(same(
        &rt.ok("sum-pts", &[Val::S32(10), Val::S32(20)]),
        &pt(30, 3)
    ));
    assert!(same(&rt.ok("find", &[Val::U32(3)]), &s("found3")));
    assert!(same(&rt.ok("find", &[Val::U32(0)]), &s("<none>")));
    assert!(same(&rt.ok("shape-name", &[Val::U32(0)]), &s("circle")));
    assert!(same(&rt.ok("shape-name", &[Val::U32(1)]), &s("hexagon")));
    assert!(same(&rt.ok("shape-name", &[Val::U32(2)]), &s("other")));
}

#[test]
fn small_integers_wrap() {
    let mut rt = runtime();
    assert!(matches!(
        rt.ok("wrap-u8", &[Val::U8(200), Val::U8(100)]),
        Val::U8(44)
    ));
    assert!(matches!(rt.ok("dec-s8", &[Val::S8(-128)]), Val::S8(127)));
    assert!(matches!(rt.ok("dec-s8", &[Val::S8(5)]), Val::S8(4)));
    assert!(matches!(
        rt.ok("mul-s16", &[Val::S16(300), Val::S16(300)]),
        Val::S16(24464)
    ));
    assert!(matches!(
        rt.ok("cmp-u8", &[Val::U8(200), Val::U8(100)]),
        Val::Bool(true)
    ));
}

// ---- errors ----

fn error_in(body: Vec<serde_json::Value>, vars: &[(&str, &str, &str)]) -> CompileError {
    let mut p = build();
    p.workspaces
        .insert("swap".into(), workspace("swap", vars, body).1);
    compile_project(&p).unwrap_err()
}

#[test]
fn error_cases_carry_block_ids() {
    // record field of the wrong type
    let e = error_in(
        vec![ret(
            "r",
            record("rec", POINT, vec![text("t", "no"), num("n", 1)]),
        )],
        &[],
    );
    assert_eq!(e.block_id.as_deref(), Some("t"), "{e}");

    // missing record field input
    let mut rec_missing = record("rec", POINT, vec![num("n", 1)]);
    rec_missing["inputs"].as_object_mut().unwrap();
    let e = error_in(vec![ret("r", rec_missing)], &[]);
    assert_eq!(e.block_id.as_deref(), Some("rec"), "{e}");

    // unknown field
    let e = error_in(vec![ret("r", field("f", POINT, "z", param("p", "p")))], &[]);
    assert_eq!(e.block_id.as_deref(), Some("f"), "{e}");

    // unknown case
    let e = error_in(vec![ret("r", variant("v", COLOR, "purple", None))], &[]);
    assert_eq!(e.block_id.as_deref(), Some("v"), "{e}");

    // payload missing
    let e = error_in(vec![ret("r", variant("v", SHAPE, "circle", None))], &[]);
    assert_eq!(e.block_id.as_deref(), Some("v"), "{e}");

    // match variable of the wrong type
    let e = error_in(
        vec![matchb(
            "m",
            SHAPE,
            variant("v", SHAPE, "unit", None),
            vec![("circle", Some("x"), ret("r", param("p", "p")))],
        )],
        &[("x", "x", "string")],
    );
    assert_eq!(e.block_id.as_deref(), Some("m"), "{e}");
    assert!(e.message.contains("type mismatch"), "{e}");

    // bad char
    let e = error_in(vec![ret("r", chr("c", "ab"))], &[]);
    assert_eq!(e.block_id.as_deref(), Some("c"), "{e}");

    // for each over a non-list
    let e = error_in(
        vec![foreach("fe", "x", num("n", 1), ret("r", param("p", "p")))],
        &[("x", "x", "s32")],
    );
    assert_eq!(e.block_id.as_deref(), Some("n"), "{e}");

    // for each variable of the wrong type
    let e = error_in(
        vec![foreach(
            "fe",
            "x",
            lcreate("l", "list<u8>", vec![]),
            ret("r", param("p", "p")),
        )],
        &[("x", "x", "string")],
    );
    assert_eq!(e.block_id.as_deref(), Some("fe"), "{e}");

    // literal out of range for u8
    let e = error_in(
        vec![ret(
            "r",
            arith(
                "a",
                "ADD",
                num("big", 300),
                lget(
                    "g",
                    lcreate("l", "list<u8>", vec![num("z", 1)]),
                    num("i", 0),
                ),
            ),
        )],
        &[],
    );
    assert_eq!(e.block_id.as_deref(), Some("big"), "{e}");

    // unknown type key in a variable
    let e = error_in(vec![ret("r", param("p", "p"))], &[("x", "x", "list<nope>")]);
    assert!(e.message.contains("list<nope>"), "{e}");

    // comparing records
    let e = error_in(
        vec![ret("r", cmp("c", "EQ", param("p1", "p"), param("p2", "p")))],
        &[],
    );
    assert_eq!(e.block_id.as_deref(), Some("c"), "{e}");

    // ordering strings
    let e = error_in(
        vec![ret("r", cmp("c", "LT", text("a", "a"), text("b", "b")))],
        &[],
    );
    assert_eq!(e.block_id.as_deref(), Some("c"), "{e}");
}

// ---- analysis ----

#[test]
fn analysis_reports_types_and_toolbox() {
    let a = analyze(&build()).unwrap();
    let j = serde_json::to_value(&a).unwrap();
    let types = &j["types"];
    assert_eq!(types[POINT]["kind"], "record");
    assert_eq!(types[POINT]["name"], "point");
    assert_eq!(
        types[POINT]["fields"][0],
        json!({ "name": "x", "type": "s32" })
    );
    assert_eq!(types[SHAPE]["kind"], "variant");
    assert_eq!(
        types[SHAPE]["cases"][0],
        json!({ "name": "circle", "type": "f64" })
    );
    assert_eq!(
        types[SHAPE]["cases"][3],
        json!({ "name": "unit", "type": null })
    );
    assert_eq!(types[COLOR]["kind"], "enum");
    assert_eq!(types[COLOR]["cases"], json!(["red", "green", "blue"]));
    assert_eq!(types[PERMS]["kind"], "flags");
    assert_eq!(types[PERMS]["flags"], json!(["read", "write", "exec"]));

    let vt: Vec<&str> = j["variable_types"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    for t in [
        "s32",
        "string",
        "char",
        "u8",
        POINT,
        SHAPE,
        "list<u32>",
        "option<u32>",
        "result<u32, string>",
        "option<string>",
    ] {
        assert!(vt.contains(&t), "{t} missing in {vt:?}");
    }
    let find = a.imports.iter().find(|f| f.func == "host-find").unwrap();
    assert_eq!(find.result.as_deref(), Some("option<string>"));
    let sum = a.imports.iter().find(|f| f.func == "host-sum").unwrap();
    assert_eq!(sum.params[0].ty, format!("list<{POINT}>"));

    let cats: Vec<&str> = j["toolbox"]["contents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    for c in [
        "Text",
        "Lists",
        "Tuples",
        "Option & Result",
        "cm:blk/types",
        "World imports",
    ] {
        assert!(cats.contains(&c), "{c} missing in {cats:?}");
    }
    let toolbox = j["toolbox"].to_string();
    for t in [
        "cm_record",
        "cm_field",
        "cm_variant",
        "cm_match",
        "cm_flags",
        "cm_flags_has",
        "cm_for_each",
        "cm_list_create",
    ] {
        assert!(toolbox.contains(t), "{t} missing in toolbox");
    }
    assert!(a.bindable.is_empty(), "{:?}", a.bindable);
}
