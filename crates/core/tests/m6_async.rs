//! M6: component-model async (WASI p3), see docs/m6-spec.md.

mod common;

use brickwit_core::compile_project;
use common::*;
use serde_json::json;
use wasmtime::component::Val;

const BASIC_WIT: &str = "package brickwit:m6;
world basic {
  export add-async: async func(a: s32, b: s32) -> s32;
  export nothing: async func();
}";

#[test]
fn async_export_returns_a_value() {
    let p = project(
        &[("w.wit", BASIC_WIT)],
        "brickwit:m6/basic",
        vec![
            workspace(
                "add-async",
                &[],
                vec![ret(
                    "r",
                    arith("a", "ADD", param("p1", "a"), param("p2", "b")),
                )],
            ),
            workspace("nothing", &[], vec![]),
        ],
    );
    let bytes = compile_project(&p).expect("compiles");
    let mut rt = ainstantiate(&bytes, |_| {});
    assert!(same(
        &rt.aok("add-async", &[Val::S32(2), Val::S32(40)]),
        &Val::S32(42)
    ));
    assert!(rt.acall("nothing", &[]).unwrap().is_none());
    let _ = json!(null);
}

// ---- a provider of a stream interface, composed with a consumer ----

const TICKS_PKG: &str = "package brickwit:ticks@0.1.0;
interface ticks {
  ticker: async func(n: u32) -> stream<u32>;
  stamp: async func(v: u32) -> future<u32>;
  beats: async func(n: u32) -> stream;
  double: async func(v: u32) -> u32;
  echo: func(s: option<stream<u32>>) -> option<stream<u32>>;
  reverse: func(l: list<u32, 3>) -> list<u32, 3>;
}";
const TICKS: &str = "brickwit:ticks/ticks@0.1.0";

fn provider() -> Vec<u8> {
    let wit = format!("{TICKS_PKG}\nworld provider {{ export ticks; }}");
    let ticker = workspace(
        &format!("{TICKS}#ticker"),
        &[
            ("r", "r", "stream<u32>"),
            ("w", "w", "stream-writer<u32>"),
            ("i", "i", "u32"),
        ],
        vec![
            handle_new("new", "stream<u32>", "r", "w"),
            task_ret("tr", Some(getv("gr", "r"))),
            setv("i0", "i", num("z", 0)),
            whiles(
                "loop",
                cmp("lt", "LT", getv("gi", "i"), param("pn", "n")),
                chain(vec![
                    discard("d", swrite("sw", getv("gw", "w"), Some(getv("gi2", "i")))),
                    setv(
                        "inc",
                        "i",
                        arith("add", "ADD", getv("gi3", "i"), num("one", 1)),
                    ),
                ]),
            ),
            close("cl", getv("gw2", "w")),
        ],
    );
    let stamp = workspace(
        &format!("{TICKS}#stamp"),
        &[("r", "r", "future<u32>"), ("w", "w", "future-writer<u32>")],
        vec![
            handle_new("new", "future<u32>", "r", "w"),
            task_ret("tr", Some(getv("gr", "r"))),
            fwrite(
                "fw",
                getv("gw", "w"),
                Some(arith("m", "MULTIPLY", param("pv", "v"), num("t", 2))),
            ),
        ],
    );
    let beats = workspace(
        &format!("{TICKS}#beats"),
        &[
            ("r", "r", "stream"),
            ("w", "w", "stream-writer"),
            ("i", "i", "u32"),
        ],
        vec![
            handle_new("new", "stream", "r", "w"),
            task_ret("tr", Some(getv("gr", "r"))),
            whiles(
                "loop",
                cmp("lt", "LT", getv("gi", "i"), param("pn", "n")),
                chain(vec![
                    discard("d", swrite("sw", getv("gw", "w"), None)),
                    setv(
                        "inc",
                        "i",
                        arith("add", "ADD", getv("gi3", "i"), num("one", 1)),
                    ),
                ]),
            ),
            close("cl", getv("gw2", "w")),
        ],
    );
    let double = workspace(
        &format!("{TICKS}#double"),
        &[],
        vec![ret(
            "r",
            arith("m", "MULTIPLY", param("pv", "v"), num("t", 2)),
        )],
    );
    let echo = workspace(
        &format!("{TICKS}#echo"),
        &[],
        vec![ret("r", param("ps", "s"))],
    );
    let reverse = workspace(
        &format!("{TICKS}#reverse"),
        &[],
        vec![ret(
            "r",
            lcreate(
                "lc",
                "list<u32, 3>",
                vec![
                    lget("g2", param("pl2", "l"), num("i2", 2)),
                    lget("g1", param("pl1", "l"), num("i1", 1)),
                    lget("g0", param("pl0", "l"), num("i0", 0)),
                ],
            ),
        )],
    );
    compile_project(&project(
        &[("ticks.wit", &wit)],
        "brickwit:ticks/provider@0.1.0",
        vec![ticker, stamp, beats, double, echo, reverse],
    ))
    .unwrap_or_else(|e| panic!("provider: {e}"))
}

fn ticks_call(id: &str, func: &str, args: Vec<serde_json::Value>) -> serde_json::Value {
    call(id, Some(TICKS), func, args)
}

fn compose_consumer(wit_world: &str, workspaces: Vec<(String, serde_json::Value)>) -> Vec<u8> {
    // the interface comes from the provider's component
    let wit = format!("package brickwit:cons;\n{wit_world}");
    let mut p = project(&[("cons.wit", &wit)], "brickwit:cons/consumer", workspaces);
    p.sources
        .push(brickwit_core::Source::wasm("provider", &provider()));
    p.bindings.insert(TICKS.into(), "provider".into());
    brickwit_core::compose_project(&p).unwrap_or_else(|e| panic!("compose: {e}"))
}

const CONSUMER_WORLD: &str = "world consumer {
  import brickwit:ticks/ticks@0.1.0;
  export sum: async func(n: u32) -> u32;
  export read-sum: async func(n: u32) -> u32;
  export select-sum: async func(a: u32, b: u32) -> u32;
  export odd-small: async func(n: u32) -> u32;
  export fut: async func(v: u32) -> u32;
  export dbl: async func(v: u32) -> u32;
  export count-beats: async func(n: u32) -> u32;
  export select-break: async func(a: u32, b: u32) -> u32;
  export nested: async func(n: u32) -> u32;
  export fixed: func(a: u32, b: u32, c: u32) -> u32;
}";

fn add_to(id: &str, var: &str, v: serde_json::Value) -> serde_json::Value {
    setv(
        id,
        var,
        arith(&format!("{id}a"), "ADD", getv(&format!("{id}g"), var), v),
    )
}

fn consumer() -> Vec<u8> {
    let st = |name: &str| (name.to_owned(), name.to_owned(), "stream<u32>".to_owned());
    let _ = st;
    let sum = workspace(
        "sum",
        &[
            ("s", "s", "stream<u32>"),
            ("x", "x", "u32"),
            ("t", "t", "u32"),
        ],
        vec![
            setv(
                "sets",
                "s",
                ticks_call("c", "ticker", vec![param("pn", "n")]),
            ),
            sforeach(
                "each",
                Some("x"),
                getv("gs", "s"),
                add_to("acc", "t", getv("gx", "x")),
            ),
            ret("r", getv("gt2", "t")),
        ],
    );
    // cm_stream_read in a loop, ended by `none` and a break
    let read_sum = workspace(
        "read-sum",
        &[
            ("s", "s", "stream<u32>"),
            ("o", "o", "option<u32>"),
            ("x", "x", "u32"),
            ("t", "t", "u32"),
        ],
        vec![
            setv(
                "sets",
                "s",
                ticks_call("c", "ticker", vec![param("pn", "n")]),
            ),
            whiles(
                "loop",
                bk(
                    "logic_boolean",
                    "yes",
                    json!({ "BOOL": "TRUE" }),
                    vec![],
                    serde_json::Value::Null,
                ),
                chain(vec![
                    setv("rd", "o", sread("sr", getv("gs", "s"))),
                    matchb(
                        "m",
                        "option<u32>",
                        getv("go", "o"),
                        vec![
                            ("none", None, flow("brk", "BREAK")),
                            ("some", Some("x"), add_to("acc", "t", getv("gx", "x"))),
                        ],
                    ),
                ]),
            ),
            ret("r", getv("gt2", "t")),
        ],
    );
    // select over two streams: a's items count once, b's a hundred times
    let select_sum = workspace(
        "select-sum",
        &[
            ("s1", "s1", "stream<u32>"),
            ("s2", "s2", "stream<u32>"),
            ("x", "x", "u32"),
            ("y", "y", "u32"),
            ("t", "t", "u32"),
        ],
        vec![
            setv(
                "set1",
                "s1",
                ticks_call("c1", "ticker", vec![param("pa", "a")]),
            ),
            setv(
                "set2",
                "s2",
                ticks_call("c2", "ticker", vec![param("pb", "b")]),
            ),
            select(
                "sel",
                vec![
                    (
                        getv("g1", "s1"),
                        Some("x"),
                        add_to("acc1", "t", getv("gx", "x")),
                    ),
                    (
                        getv("g2", "s2"),
                        Some("y"),
                        add_to(
                            "acc2",
                            "t",
                            arith("m", "MULTIPLY", getv("gy", "y"), num("h", 100)),
                        ),
                    ),
                ],
            ),
            ret("r", getv("gt2", "t")),
        ],
    );
    // sum of the odd items below 8 (continue on even ones, break at 8 and above)
    let odd_small = workspace(
        "odd-small",
        &[
            ("s", "s", "stream<u32>"),
            ("x", "x", "u32"),
            ("t", "t", "u32"),
        ],
        vec![
            setv(
                "sets",
                "s",
                ticks_call("c", "ticker", vec![param("pn", "n")]),
            ),
            sforeach(
                "each",
                Some("x"),
                getv("gs", "s"),
                chain(vec![
                    ifb(
                        "big",
                        cmp("ge", "GTE", getv("gx", "x"), num("eight", 8)),
                        flow("brk", "BREAK"),
                        None,
                    ),
                    ifb(
                        "even",
                        cmp(
                            "eq",
                            "EQ",
                            arith(
                                "mul",
                                "MULTIPLY",
                                arith("div", "DIVIDE", getv("gx2", "x"), num("two", 2)),
                                num("two2", 2),
                            ),
                            getv("gx3", "x"),
                        ),
                        flow("cont", "CONTINUE"),
                        None,
                    ),
                    add_to("acc", "t", getv("gx4", "x")),
                ]),
            ),
            ret("r", getv("gt2", "t")),
        ],
    );
    let fut = workspace(
        "fut",
        &[
            ("f", "f", "future<u32>"),
            ("o", "o", "option<u32>"),
            ("x", "x", "u32"),
        ],
        vec![
            setv(
                "setf",
                "f",
                ticks_call("c", "stamp", vec![param("pv", "v")]),
            ),
            setv("rd", "o", fread("fr", getv("gf", "f"))),
            matchb(
                "m",
                "option<u32>",
                getv("go", "o"),
                vec![("some", Some("x"), ret("r", getv("gx", "x")))],
            ),
            ret("r0", num("zero", 0)),
        ],
    );
    let dbl = workspace(
        "dbl",
        &[],
        vec![ret(
            "r",
            arith(
                "a",
                "ADD",
                ticks_call("c", "double", vec![param("pv", "v")]),
                num("one", 1),
            ),
        )],
    );
    let count_beats = workspace(
        "count-beats",
        &[("s", "s", "stream"), ("t", "t", "u32")],
        vec![
            setv(
                "sets",
                "s",
                ticks_call("c", "beats", vec![param("pn", "n")]),
            ),
            sforeach(
                "each",
                None,
                getv("gs", "s"),
                add_to("acc", "t", num("one", 1)),
            ),
            ret("r", getv("gt2", "t")),
        ],
    );
    // break out of a select before the streams ended: stop at the first item >= 3
    let select_break = workspace(
        "select-break",
        &[
            ("s1", "s1", "stream<u32>"),
            ("s2", "s2", "stream<u32>"),
            ("x", "x", "u32"),
            ("y", "y", "u32"),
            ("t", "t", "u32"),
        ],
        vec![
            setv(
                "set1",
                "s1",
                ticks_call("c1", "ticker", vec![param("pa", "a")]),
            ),
            setv(
                "set2",
                "s2",
                ticks_call("c2", "ticker", vec![param("pb", "b")]),
            ),
            select(
                "sel",
                vec![
                    (
                        getv("g1", "s1"),
                        Some("x"),
                        chain(vec![
                            add_to("acc1", "t", getv("gx", "x")),
                            ifb(
                                "stop",
                                cmp("ge", "GTE", getv("gx2", "x"), num("three", 3)),
                                flow("brk", "BREAK"),
                                None,
                            ),
                        ]),
                    ),
                    (getv("g2", "s2"), Some("y"), flow("cont", "CONTINUE")),
                ],
            ),
            ret("r", getv("gt2", "t")),
        ],
    );
    // a stream handle travels inside an option through the provider and back
    let opt = "option<stream<u32>>";
    let nested = workspace(
        "nested",
        &[
            ("s", "s", "stream<u32>"),
            ("o", "o", opt),
            ("x", "x", "u32"),
            ("t", "t", "u32"),
            ("s2", "s2", "stream<u32>"),
        ],
        vec![
            setv(
                "sets",
                "s",
                ticks_call("c", "ticker", vec![param("pn", "n")]),
            ),
            setv(
                "seto",
                "o",
                ticks_call(
                    "e",
                    "echo",
                    vec![variant("v", opt, "some", Some(getv("gs", "s")))],
                ),
            ),
            matchb(
                "m",
                opt,
                getv("go", "o"),
                vec![(
                    "some",
                    Some("s2"),
                    sforeach(
                        "each",
                        Some("x"),
                        getv("gs2", "s2"),
                        add_to("acc", "t", getv("gx", "x")),
                    ),
                )],
            ),
            ret("r", getv("gt2", "t")),
        ],
    );
    // list<u32, 3> parameter and result: 100a + 10b + c reversed is 100c + 10b + a
    let fixed = workspace(
        "fixed",
        &[("l", "l", "list<u32, 3>")],
        vec![
            setv(
                "setl",
                "l",
                ticks_call(
                    "rv",
                    "reverse",
                    vec![lcreate(
                        "lc",
                        "list<u32, 3>",
                        vec![param("pa", "a"), param("pb", "b"), param("pc", "c")],
                    )],
                ),
            ),
            ret(
                "r",
                arith(
                    "sum",
                    "ADD",
                    arith(
                        "hund",
                        "MULTIPLY",
                        lget("l0", getv("gl0", "l"), num("i0", 0)),
                        num("h", 100),
                    ),
                    arith(
                        "rest",
                        "ADD",
                        arith(
                            "tens",
                            "MULTIPLY",
                            lget("l1", getv("gl1", "l"), num("i1", 1)),
                            num("t", 10),
                        ),
                        lget("l2", getv("gl2", "l"), num("i2", 2)),
                    ),
                ),
            ),
        ],
    );
    compose_consumer(
        CONSUMER_WORLD,
        vec![
            sum,
            read_sum,
            select_sum,
            odd_small,
            fut,
            dbl,
            count_beats,
            select_break,
            nested,
            fixed,
        ],
    )
}

#[test]
fn composed_provider_and_consumer() {
    let bytes = consumer();
    wasmtime::component::Component::new(&async_engine(), &bytes).expect("composed component");
    let mut rt = ainstantiate(&bytes, |_| {});
    let u = |n| Val::U32(n);
    // for each: 0 + 1 + ... + 9
    assert!(same(&rt.aok("sum", &[u(10)]), &u(45)));
    assert!(same(&rt.aok("sum", &[u(0)]), &u(0)));
    assert!(same(&rt.aok("sum", &[u(1)]), &u(0)));
    assert!(same(&rt.aok("sum", &[u(2)]), &u(1)));
    // read until none
    assert!(same(&rt.aok("read-sum", &[u(10)]), &u(45)));
    assert!(same(&rt.aok("read-sum", &[u(0)]), &u(0)));
    // select over two streams
    assert!(same(&rt.aok("select-sum", &[u(5), u(4)]), &u(10 + 600)));
    assert!(same(&rt.aok("select-sum", &[u(0), u(3)]), &u(300)));
    assert!(same(&rt.aok("select-sum", &[u(4), u(0)]), &u(6)));
    assert!(same(&rt.aok("select-sum", &[u(0), u(0)]), &u(0)));
    // continue and break inside a stream for-each
    assert!(same(&rt.aok("odd-small", &[u(20)]), &u(1 + 3 + 5 + 7)));
    assert!(same(&rt.aok("odd-small", &[u(4)]), &u(1 + 3)));
    // futures, async calls, unit streams
    assert!(same(&rt.aok("fut", &[u(21)]), &u(42)));
    assert!(same(&rt.aok("dbl", &[u(20)]), &u(41)));
    assert!(same(&rt.aok("count-beats", &[u(7)]), &u(7)));
    assert!(same(&rt.aok("count-beats", &[u(0)]), &u(0)));
    // handles inside option, fixed-length lists through a call
    assert!(same(&rt.aok("nested", &[u(6)]), &u(15)));
    assert!(same(&rt.ok("fixed", &[u(1), u(2), u(3)]), &u(321)));
    // break leaves a select with reads in flight
    let v = rt.aok("select-break", &[u(10), u(10)]);
    assert!(matches!(v, Val::U32(n) if n >= 3), "{v:?}");
}

// ---- sync contexts and errors ----

const SYNC_WIT: &str = "package brickwit:sync;
interface src {
  ticker: async func(n: u32) -> stream<u32>;
  slow: async func() -> u32;
}
world w {
  import src;
  export sync-fn: func() -> u32;
  export async-fn: async func() -> u32;
  export pass: func(s: stream<u32>) -> stream<u32>;
}";

fn sync_project(sync_body: Vec<serde_json::Value>) -> brickwit_core::Project {
    let mut p = project(
        &[("w.wit", SYNC_WIT)],
        "brickwit:sync/w",
        vec![workspace(
            "sync-fn",
            &[("s", "s", "stream<u32>")],
            sync_body,
        )],
    );
    p.world = "brickwit:sync/w".into();
    p
}

#[test]
fn async_blocks_in_sync_functions_are_errors_with_block_ids() {
    let src = "brickwit:sync/src";
    // an async import called from a sync function
    let e = compile_project(&sync_project(vec![ret(
        "r",
        call("slow", Some(src), "slow", vec![]),
    )]))
    .unwrap_err();
    assert_eq!(e.block_id.as_deref(), Some("slow"), "{e}");
    assert!(e.message.contains("async"), "{e}");
    // stream blocks in a sync function
    let e = compile_project(&sync_project(vec![
        sforeach("each", None, getv("gs", "s"), chain(vec![])),
        ret("r", num("z", 0)),
    ]))
    .unwrap_err();
    assert_eq!(e.block_id.as_deref(), Some("each"), "{e}");
    let e = compile_project(&sync_project(vec![
        discard("d", swrite("sw", getv("gs", "s"), None)),
        ret("r", num("z", 0)),
    ]))
    .unwrap_err();
    assert!(e.block_id.is_some(), "{e}");
    // task return in a sync function
    let e = compile_project(&sync_project(vec![task_ret("tr", Some(num("z", 0)))])).unwrap_err();
    assert_eq!(e.block_id.as_deref(), Some("tr"), "{e}");
}

#[test]
fn break_outside_a_loop_is_an_error() {
    let e = compile_project(&sync_project(vec![
        flow("brk", "BREAK"),
        ret("r", num("z", 0)),
    ]))
    .unwrap_err();
    assert_eq!(e.block_id.as_deref(), Some("brk"), "{e}");
}

#[test]
fn handles_in_resource_state_compile() {
    const WIT: &str = "package brickwit:rs;
interface r {
  resource holder { constructor(); }
}
world w { export r; }";
    let key = "brickwit:rs/r#holder";
    let ty = "option<stream<u32>>";
    let ctor = workspace(
        "brickwit:rs/r#[constructor]holder",
        &[],
        vec![ret(
            "r",
            bk(
                "cm_resource_new",
                "new",
                json!({}),
                vec![("STATE", variant("none", ty, "none", None))],
                json!({ "type": key }),
            ),
        )],
    );
    let mut p = project(&[("rs.wit", WIT)], "brickwit:rs/w", vec![ctor]);
    p.resource_state.insert(key.into(), ty.into());
    let bytes = compile_project(&p).unwrap_or_else(|e| panic!("{e}"));
    wasmtime::component::Component::new(&async_engine(), &bytes).expect("valid");
    let a = brickwit_core::analyze(&p).unwrap();
    assert!(serde_json::to_string(&a).unwrap().contains("stream<u32>"));
}

#[test]
fn analysis_marks_async_functions_and_offers_the_async_category() {
    let p = project(&[("w.wit", BASIC_WIT)], "brickwit:m6/basic", vec![]);
    let a = serde_json::to_value(brickwit_core::analyze(&p).unwrap()).unwrap();
    let text = a.to_string();
    assert!(text.contains("\"async\":true"), "{text}");
}
