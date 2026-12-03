//! M3: every value type round-trips through exports; flattening limits; imports.

mod common;

use brickwit_core::compile_project;
use common::*;
use serde_json::json;
use wasmtime::component::Val;

const TYPES_WIT: &str = "package cm:rich;
interface types {
  record point { x: s32, y: s32 }
  record mixed { a: u8, b: u64, c: string, d: f32, e: list<u16> }
  variant shape { circle(f64), rect(point), named(string), unit, big(tuple<u8, u8, u8>), wide(s64) }
  enum color { red, green, blue }
  flags perms { read, write, exec }
  type pts = list<point>;
}";

fn point(x: i32, y: i32) -> Val {
    rec(vec![("x", Val::S32(x)), ("y", Val::S32(y))])
}

/// (export name, WIT type, key used by the checker, a value)
fn cases() -> Vec<(&'static str, &'static str, Val)> {
    vec![
        ("id-bool", "bool", Val::Bool(true)),
        ("id-s8", "s8", Val::S8(-128)),
        ("id-u8", "u8", Val::U8(255)),
        ("id-s16", "s16", Val::S16(-32768)),
        ("id-u16", "u16", Val::U16(65535)),
        ("id-s32", "s32", Val::S32(i32::MIN)),
        ("id-u32", "u32", Val::U32(u32::MAX)),
        ("id-s64", "s64", Val::S64(i64::MIN)),
        ("id-u64", "u64", Val::U64(u64::MAX)),
        ("id-f32", "f32", Val::Float32(1.5)),
        ("id-f64", "f64", Val::Float64(-2.25)),
        ("id-char", "char", Val::Char('é')),
        ("id-char4", "char", Val::Char('\u{1F980}')),
        ("id-string", "string", s("héllo \u{1F980}")),
        ("id-empty", "string", s("")),
        (
            "id-list-s32",
            "list<s32>",
            Val::List(vec![Val::S32(1), Val::S32(-2), Val::S32(3)]),
        ),
        ("id-list-empty", "list<u8>", Val::List(vec![])),
        (
            "id-list-string",
            "list<string>",
            Val::List(vec![s("a"), s(""), s("ccc")]),
        ),
        (
            "id-list-point",
            "list<point>",
            Val::List(vec![point(1, 2), point(3, 4)]),
        ),
        ("id-pts", "pts", Val::List(vec![point(5, 6)])),
        ("id-option-some", "option<u8>", some(Val::U8(7))),
        ("id-option-none", "option<u8>", none()),
        ("id-option-string", "option<string>", some(s("x"))),
        ("id-option-option", "option<option<u32>>", some(none())),
        (
            "id-result-ok",
            "result<s32, string>",
            ok_(Some(Val::S32(-5))),
        ),
        ("id-result-err", "result<s32, string>", err_(Some(s("bad")))),
        ("id-result-unit", "result", ok_(None)),
        ("id-result-unit-err", "result", err_(None)),
        ("id-result-ok-only", "result<u64>", ok_(Some(Val::U64(9)))),
        (
            "id-result-err-only",
            "result<_, f32>",
            err_(Some(Val::Float32(0.5))),
        ),
        (
            "id-tuple",
            "tuple<s8, u64, f32>",
            Val::Tuple(vec![Val::S8(-1), Val::U64(1 << 40), Val::Float32(2.5)]),
        ),
        ("id-point", "point", point(-1, 1)),
        (
            "id-mixed",
            "mixed",
            rec(vec![
                ("a", Val::U8(9)),
                ("b", Val::U64(1 << 50)),
                ("c", s("mix")),
                ("d", Val::Float32(0.25)),
                ("e", Val::List(vec![Val::U16(1), Val::U16(65535)])),
            ]),
        ),
        (
            "id-shape-circle",
            "shape",
            var("circle", Some(Val::Float64(2.5))),
        ),
        ("id-shape-rect", "shape", var("rect", Some(point(3, 4)))),
        ("id-shape-named", "shape", var("named", Some(s("sq")))),
        ("id-shape-unit", "shape", var("unit", None)),
        (
            "id-shape-big",
            "shape",
            var(
                "big",
                Some(Val::Tuple(vec![Val::U8(1), Val::U8(2), Val::U8(3)])),
            ),
        ),
        ("id-shape-wide", "shape", var("wide", Some(Val::S64(-9)))),
        ("id-color", "color", Val::Enum("blue".into())),
        (
            "id-perms",
            "perms",
            Val::Flags(vec!["read".into(), "exec".into()]),
        ),
        (
            "id-nested",
            "option<list<shape>>",
            some(Val::List(vec![
                var("unit", None),
                var("circle", Some(Val::Float64(1.0))),
            ])),
        ),
        (
            "id-list-option",
            "list<option<u32>>",
            Val::List(vec![some(Val::U32(1)), none(), some(Val::U32(3))]),
        ),
        (
            "id-result-complex",
            "result<list<point>, color>",
            ok_(Some(Val::List(vec![point(1, 1)]))),
        ),
        (
            "id-result-complex-err",
            "result<list<point>, color>",
            err_(Some(Val::Enum("green".into()))),
        ),
        (
            "id-tuple-string",
            "tuple<string, string, string, string, string, string, string, string, string>",
            Val::Tuple((0..9).map(|i| s(&format!("s{i}"))).collect()),
        ),
    ]
}

#[test]
fn every_type_round_trips_through_an_identity_export() {
    let cases = cases();
    let mut wit = String::from(TYPES_WIT);
    wit.push_str("\nworld rich {\n  use types.{point, mixed, shape, color, perms, pts};\n");
    for (name, ty, _) in &cases {
        wit.push_str(&format!("  export {name}: func(v: {ty}) -> {ty};\n"));
    }
    wit.push_str("}\n");
    let workspaces = cases
        .iter()
        .map(|(name, _, _)| workspace(name, &[], vec![ret("r", param("p", "v"))]))
        .collect();
    let p = project(&[("rich.wit", &wit)], "cm:rich/rich", workspaces);
    let bytes = compile_project(&p).unwrap_or_else(|e| panic!("{e}"));
    let mut rt = instantiate(&bytes, |_| {});
    for (name, ty, val) in &cases {
        let got = rt.ok(name, std::slice::from_ref(val));
        assert!(same(&got, val), "{name} ({ty}): {got:?} != {val:?}");
    }
}

/// `n` parameters named `a0..`.
fn params(n: usize, ty: &str) -> String {
    (0..n)
        .map(|i| format!("a{i}: {ty}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn sum_of(n: usize) -> serde_json::Value {
    let mut e = param("p0", "a0");
    for i in 1..n {
        e = arith(
            &format!("add{i}"),
            "ADD",
            e,
            param(&format!("p{i}"), &format!("a{i}")),
        );
    }
    e
}

#[test]
fn flattening_limits() {
    let mut wit = String::from("package cm:lim;\nworld lim {\n");
    wit.push_str(&format!(
        "  export sum18: func({}) -> u32;\n",
        params(18, "u32")
    ));
    wit.push_str(&format!(
        "  export sum16: func({}) -> u32;\n",
        params(16, "u32")
    ));
    wit.push_str(&format!(
        "  export sum17: func({}) -> u64;\n",
        params(17, "u64")
    ));
    wit.push_str(
        "  export strs8: func(a0: string, a1: string, a2: string, a3: string, a4: string, a5: string, a6: string, a7: string) -> u32;\n",
    );
    wit.push_str(
        "  export strs9: func(a0: string, a1: string, a2: string, a3: string, a4: string, a5: string, a6: string, a7: string, a8: string) -> string;\n",
    );
    wit.push_str("  export pair: func(s: string) -> tuple<string, u32>;\n");
    wit.push_str("  export quad: func(a: u64, b: u64) -> tuple<u64, u64, u64, u64>;\n");
    wit.push_str(&format!(
        "  import many: func({}) -> tuple<u64, string>;\n",
        params(18, "u64")
    ));
    wit.push_str("  import two: func(a: string, b: list<u8>) -> tuple<u32, string>;\n");
    wit.push_str("  export call-many: func() -> tuple<u64, string>;\n");
    wit.push_str("  export call-two: func(a: string) -> string;\n");
    wit.push_str("}\n");

    let strs8_body = tlen("len", join("j", param("p0", "a0"), param("p7", "a7")));
    let strs9_body = {
        let mut e = param("p0", "a0");
        for i in 1..9 {
            e = join(
                &format!("j{i}"),
                e,
                param(&format!("p{i}"), &format!("a{i}")),
            );
        }
        e
    };
    let many_args = (1..=18).map(|i| num(&format!("n{i}"), i)).collect();
    let workspaces = vec![
        workspace("sum18", &[], vec![ret("r", sum_of(18))]),
        workspace("sum16", &[], vec![ret("r", sum_of(16))]),
        workspace("sum17", &[], vec![ret("r", sum_of(17))]),
        workspace("strs8", &[], vec![ret("r", strs8_body)]),
        workspace("strs9", &[], vec![ret("r", strs9_body)]),
        workspace(
            "pair",
            &[],
            vec![ret(
                "r",
                tuple(
                    "t",
                    "tuple<string, u32>",
                    vec![
                        join("j", param("p", "s"), param("q", "s")),
                        tlen("l", param("p2", "s")),
                    ],
                ),
            )],
        ),
        workspace(
            "quad",
            &[],
            vec![ret(
                "r",
                tuple(
                    "t",
                    "tuple<u64, u64, u64, u64>",
                    vec![
                        param("a", "a"),
                        param("b", "b"),
                        arith("s", "ADD", param("a2", "a"), param("b2", "b")),
                        arith("m", "MULTIPLY", param("a3", "a"), param("b3", "b")),
                    ],
                ),
            )],
        ),
        workspace(
            "call-many",
            &[],
            vec![ret("r", call("c", None, "many", many_args))],
        ),
        workspace(
            "call-two",
            &[],
            vec![ret(
                "r",
                tuple_get(
                    "g",
                    "tuple<u32, string>",
                    1,
                    call(
                        "c",
                        None,
                        "two",
                        vec![
                            param("p", "a"),
                            lcreate("l", "list<u8>", vec![num("x", 1), num("y", 255)]),
                        ],
                    ),
                ),
            )],
        ),
    ];
    let p = project(&[("lim.wit", &wit)], "cm:lim/lim", workspaces);
    let bytes = compile_project(&p).unwrap_or_else(|e| panic!("{e}"));
    let mut rt = instantiate(&bytes, |linker| {
        linker
            .root()
            .func_new("many", |_, _, args, results| {
                let sum: u64 = args
                    .iter()
                    .map(|a| match a {
                        Val::U64(v) => *v,
                        o => panic!("{o:?}"),
                    })
                    .sum();
                assert_eq!(args.len(), 18);
                results[0] = Val::Tuple(vec![Val::U64(sum), s("many")]);
                Ok(())
            })
            .unwrap();
        linker
            .root()
            .func_new("two", |_, _, args, results| {
                let Val::String(a) = &args[0] else { panic!() };
                let Val::List(l) = &args[1] else { panic!() };
                results[0] = Val::Tuple(vec![Val::U32(l.len() as u32), s(&format!("{a}:{l:?}"))]);
                Ok(())
            })
            .unwrap();
    });

    let u32s = |n: u32| (0..n).map(Val::U32).collect::<Vec<_>>();
    assert!(matches!(rt.ok("sum18", &u32s(18)), Val::U32(153)));
    assert!(matches!(rt.ok("sum16", &u32s(16)), Val::U32(120)));
    let u64s = (1..=17).map(Val::U64).collect::<Vec<_>>();
    assert!(matches!(rt.ok("sum17", &u64s), Val::U64(153)));
    let strs = |n: usize| {
        (0..n)
            .map(|i| s(&format!("{}", (b'a' + i as u8) as char)))
            .collect::<Vec<_>>()
    };
    assert!(matches!(rt.ok("strs8", &strs(8)), Val::U32(2)));
    assert!(same(&rt.ok("strs9", &strs(9)), &s("abcdefghi")));
    assert!(same(
        &rt.ok("pair", &[s("héy")]),
        &Val::Tuple(vec![s("héyhéy"), Val::U32(4)])
    ));
    assert!(same(
        &rt.ok("quad", &[Val::U64(6), Val::U64(7)]),
        &Val::Tuple(vec![Val::U64(6), Val::U64(7), Val::U64(13), Val::U64(42)])
    ));
    assert!(same(
        &rt.ok("call-many", &[]),
        &Val::Tuple(vec![Val::U64(171), s("many")])
    ));
    let got = rt.ok("call-two", &[s("k")]);
    assert!(same(&got, &s("k:[U8(1), U8(255)]")), "{got:?}");
}

#[test]
fn strings_lists_and_memory_growth() {
    let wit = "package cm:str;
world w {
  export greet: func(name: string) -> string;
  export same: func(a: string, b: string) -> bool;
  export differ: func(a: string, b: string) -> bool;
  export is-x: func(c: char) -> bool;
  export big: func() -> u32;
  export lits: func() -> list<string>;
}";
    let big = workspace(
        "big",
        &[("s", "s", "string"), ("i", "i", "u32")],
        vec![
            setv("s1", "s", text("t", "ab")),
            whiles(
                "w",
                cmp("lt", "LT", getv("gi", "i"), num("n", 18)),
                chain(vec![
                    setv("s2", "s", join("j", getv("g1", "s"), getv("g2", "s"))),
                    setv(
                        "s3",
                        "i",
                        arith("inc", "ADD", getv("g3", "i"), num("one", 1)),
                    ),
                ]),
            ),
            ret("r", tlen("l", getv("g4", "s"))),
        ],
    );
    let p = project(
        &[("w.wit", wit)],
        "cm:str/w",
        vec![
            workspace(
                "greet",
                &[],
                vec![ret(
                    "r",
                    join(
                        "j1",
                        join("j0", text("t1", "Hello, "), param("p", "name")),
                        text("t2", "!"),
                    ),
                )],
            ),
            workspace(
                "same",
                &[],
                vec![ret("r", cmp("c", "EQ", param("a", "a"), param("b", "b")))],
            ),
            workspace(
                "differ",
                &[],
                vec![ret("r", cmp("c", "NEQ", param("a", "a"), param("b", "b")))],
            ),
            workspace(
                "is-x",
                &[],
                vec![ret("r", cmp("c", "EQ", param("a", "c"), chr("x", "x")))],
            ),
            big,
            workspace(
                "lits",
                &[],
                vec![ret(
                    "r",
                    lcreate(
                        "l",
                        "list<string>",
                        vec![text("a", "one"), text("b", "one"), text("c", "")],
                    ),
                )],
            ),
        ],
    );
    let bytes = compile_project(&p).unwrap_or_else(|e| panic!("{e}"));
    let mut rt = instantiate(&bytes, |_| {});
    assert!(same(&rt.ok("greet", &[s("wörld")]), &s("Hello, wörld!")));
    assert!(matches!(
        rt.ok("same", &[s("abc"), s("abc")]),
        Val::Bool(true)
    ));
    assert!(matches!(
        rt.ok("same", &[s("abc"), s("abd")]),
        Val::Bool(false)
    ));
    assert!(matches!(
        rt.ok("same", &[s("abc"), s("ab")]),
        Val::Bool(false)
    ));
    assert!(matches!(rt.ok("same", &[s(""), s("")]), Val::Bool(true)));
    assert!(matches!(
        rt.ok("differ", &[s("é"), s("e")]),
        Val::Bool(true)
    ));
    assert!(matches!(rt.ok("is-x", &[Val::Char('x')]), Val::Bool(true)));
    assert!(matches!(rt.ok("is-x", &[Val::Char('y')]), Val::Bool(false)));
    // 2 * 2^18 bytes; grows the memory well past its first page
    assert!(matches!(rt.ok("big", &[]), Val::U32(524_288)));
    assert!(same(
        &rt.ok("lits", &[]),
        &Val::List(vec![s("one"), s("one"), s("")])
    ));
    let _ = json!(null);
}
