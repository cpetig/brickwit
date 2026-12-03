//! Initial/demo project and workspace templates.
use brickwit_core::{Cell, Notebook, Project, Source};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const MATH_WIT: &str = "package dep:math;\n\ninterface ops {\n  square: func(x: s32) -> s32;\n  log: func(v: s32);\n}\n";
const DEMO_WIT: &str = "package cm:demo;

interface stats {
  mean: func(a: f64, b: f64) -> f64;
}

interface shapes {
  record point { x: s32, y: s32 }
  variant shape { circle(s32), rect(point), empty }
  make-rect: func(w: s32, h: s32) -> shape;
  area: func(s: shape) -> s32;
}

world demo {
  import dep:math/ops;
  export calc: func(a: s32, b: s32) -> s32;
  export greet: func(name: string) -> string;
  export total: func(items: list<s32>) -> s32;
  export fib3: func(a: s32, b: s32) -> list<s32>;
  export stats;
  export shapes;
}
";

/// A workspace holding only the (non-deletable) `cm_function` block for export `key`.
pub fn empty_workspace(key: &str) -> Value {
    json!({"blocks": {"languageVersion": 0, "blocks": [function_block(key, None)]}})
}

fn function_block(key: &str, body: Option<Value>) -> Value {
    let mut b = json!({"type": "cm_function", "x": 30, "y": 30, "deletable": false, "fields": {"NAME": key}});
    if let Some(body) = body {
        b["inputs"] = json!({"BODY": {"block": body}});
    }
    b
}

fn param(name: &str) -> Value {
    json!({"type": "cm_param", "fields": {"NAME": name}})
}

fn call(func: &str, args: Vec<Value>) -> Value {
    let inputs: serde_json::Map<String, Value> = args
        .into_iter()
        .enumerate()
        .map(|(i, a)| (format!("ARG{i}"), json!({"block": a})))
        .collect();
    json!({"type": "cm_call", "extraState": {"iface": "dep:math/ops", "func": func}, "inputs": inputs})
}

fn workspace(f: Value) -> Value {
    json!({"blocks": {"languageVersion": 0, "blocks": [f]}})
}

/// Workspace with typed variables `(id, name, type)`.
fn workspace_vars(f: Value, vars: &[(&str, &str, &str)]) -> Value {
    let vars: Vec<Value> = vars
        .iter()
        .map(|(id, name, ty)| json!({"id": id, "name": name, "type": ty}))
        .collect();
    json!({"blocks": {"languageVersion": 0, "blocks": [f]}, "variables": vars})
}

fn num(n: i64) -> Value {
    json!({"type": "math_number", "fields": {"NUM": n}})
}

fn text(t: &str) -> Value {
    json!({"type": "text", "fields": {"TEXT": t}})
}

fn var_get(id: &str) -> Value {
    json!({"type": "variables_get", "fields": {"VAR": {"id": id}}})
}

fn arith(op: &str, a: Value, b: Value) -> Value {
    json!({"type": "math_arithmetic", "fields": {"OP": op}, "inputs": {"A": {"block": a}, "B": {"block": b}}})
}

fn ret(v: Value) -> Value {
    json!({"type": "cm_return", "inputs": {"VALUE": {"block": v}}})
}

/// Chain statements via `next`.
fn chain(mut stmts: Vec<Value>) -> Value {
    let mut tail = stmts.pop().expect("at least one statement");
    while let Some(mut prev) = stmts.pop() {
        prev["next"] = json!({"block": tail});
        tail = prev;
    }
    tail
}

const SHAPE: &str = "cm:demo/shapes#shape";
const POINT: &str = "cm:demo/shapes#point";

/// The M3 part of the demo: strings, lists, a record and a variant.
fn rich_workspaces(workspaces: &mut BTreeMap<String, Value>) {
    // greet(name) = "Hello, " ++ name ++ "!"
    let greet = ret(json!({"type": "cm_text_join", "inputs": {
        "A": {"block": {"type": "cm_text_join", "inputs": {"A": {"block": text("Hello, ")}, "B": {"block": param("name")}}}},
        "B": {"block": text("!")}}}));
    workspaces.insert(
        "greet".into(),
        workspace(function_block("greet", Some(greet))),
    );

    // total(items): sum = 0; for each x in items { sum = sum + x }; return sum
    let set_sum = |v: Value| json!({"type": "variables_set", "fields": {"VAR": {"id": "v_sum"}}, "inputs": {"VALUE": {"block": v}}});
    let each = json!({"type": "cm_for_each", "fields": {"VAR": {"id": "v_x"}},
        "inputs": {"LIST": {"block": param("items")},
            "DO": {"block": set_sum(arith("ADD", var_get("v_sum"), var_get("v_x")))}}});
    let total = chain(vec![set_sum(num(0)), each, ret(var_get("v_sum"))]);
    workspaces.insert(
        "total".into(),
        workspace_vars(
            function_block("total", Some(total)),
            &[("v_sum", "sum", "s32"), ("v_x", "x", "s32")],
        ),
    );

    // fib3(a, b) = [a, b] ++ [a + b]
    let list2 = json!({"type": "cm_list_create", "extraState": {"type": "list<s32>", "itemCount": 2},
        "inputs": {"ITEM0": {"block": param("a")}, "ITEM1": {"block": param("b")}}});
    let fib3 = ret(json!({"type": "cm_list_append", "inputs": {
        "LIST": {"block": list2}, "ITEM": {"block": arith("ADD", param("a"), param("b"))}}}));
    workspaces.insert("fib3".into(), workspace(function_block("fib3", Some(fib3))));

    // make-rect(w, h) = rect({x: w, y: h})
    let make_rect_key = "cm:demo/shapes#make-rect";
    let rect = ret(
        json!({"type": "cm_variant", "extraState": {"type": SHAPE, "case": "rect"}, "inputs": {"VALUE": {"block": {
        "type": "cm_record", "extraState": {"type": POINT},
        "inputs": {"FIELD0": {"block": param("w")}, "FIELD1": {"block": param("h")}}}}}}),
    );
    workspaces.insert(
        make_rect_key.into(),
        workspace(function_block(make_rect_key, Some(rect))),
    );

    // area(s): match s { circle(r) => r * r * 3, rect(p) => p.x * p.y, empty => (falls through) }; return 0
    let area_key = "cm:demo/shapes#area";
    let field = |f: &str| json!({"type": "cm_field", "extraState": {"type": POINT, "field": f}, "inputs": {"VALUE": {"block": var_get("v_p")}}});
    let m = json!({"type": "cm_match",
        "extraState": {"type": SHAPE, "cases": [
            {"case": "circle", "var": "v_r"}, {"case": "rect", "var": "v_p"}, {"case": "empty", "var": null}]},
        "inputs": {
            "VALUE": {"block": param("s")},
            "DO0": {"block": ret(arith("MULTIPLY", arith("MULTIPLY", var_get("v_r"), var_get("v_r")), num(3)))},
            "DO1": {"block": ret(arith("MULTIPLY", field("x"), field("y")))}}});
    let area = chain(vec![m, ret(num(0))]);
    workspaces.insert(
        area_key.into(),
        workspace_vars(
            function_block(area_key, Some(area)),
            &[("v_r", "r", "s32"), ("v_p", "p", POINT)],
        ),
    );
}

/// The initial demo project: `calc(a, b) = square(a) + b` (also logging `square(a)`).
pub fn demo() -> Project {
    // log(square(a)); return square(a) + b
    let ret = json!({"type": "cm_return", "inputs": {"VALUE": {"block": {
        "type": "math_arithmetic", "fields": {"OP": "ADD"},
        "inputs": {"A": {"block": call("square", vec![param("a")])}, "B": {"block": param("b")}}}}}});
    let mut log = call("log", vec![call("square", vec![param("a")])]);
    log["next"] = json!({"block": ret});
    let mean = json!({"type": "cm_return", "inputs": {"VALUE": {"block": {
        "type": "math_arithmetic", "fields": {"OP": "DIVIDE"},
        "inputs": {
            "A": {"block": {"type": "math_arithmetic", "fields": {"OP": "ADD"},
                "inputs": {"A": {"block": param("a")}, "B": {"block": param("b")}}}},
            "B": {"block": {"type": "math_number", "fields": {"NUM": 2}}}}}}}});
    let mut workspaces = BTreeMap::new();
    workspaces.insert(
        "calc".to_string(),
        workspace(function_block("calc", Some(log))),
    );
    workspaces.insert(
        "cm:demo/stats#mean".to_string(),
        workspace(function_block("cm:demo/stats#mean", Some(mean))),
    );
    rich_workspaces(&mut workspaces);
    Project {
        version: 1,
        sources: vec![
            Source::wit("math.wit", MATH_WIT),
            Source::wit("demo.wit", DEMO_WIT),
        ],
        world: "cm:demo/demo".into(),
        workspaces,
        bindings: demo_bindings(),
        notebook: demo_notebook(),
    }
}

/// Bindings of the demo project (none: imports are stubbed until a source is bound in the UI).
pub fn demo_bindings() -> std::collections::BTreeMap<String, String> {
    std::collections::BTreeMap::new()
}

// ---- demo notebook (M4) ---------------------------------------------------------------------

fn cell_call(iface: Option<&str>, func: &str, args: Vec<Value>) -> Value {
    let inputs: serde_json::Map<String, Value> = args
        .into_iter()
        .enumerate()
        .map(|(i, a)| (format!("ARG{i}"), json!({"block": a})))
        .collect();
    json!({"type": "cm_call", "extraState": {"iface": iface, "func": func}, "inputs": inputs})
}

fn cell_ref(name: &str) -> Value {
    json!({"type": "cm_cell_ref", "extraState": {"cell": name}})
}

fn int_list(items: Vec<Value>) -> Value {
    let inputs: serde_json::Map<String, Value> = items
        .iter()
        .enumerate()
        .map(|(i, a)| (format!("ITEM{i}"), json!({"block": a})))
        .collect();
    json!({"type": "cm_list_create", "extraState": {"type": "list<s32>", "itemCount": items.len()}, "inputs": inputs})
}

fn compare(op: &str, a: Value, b: Value) -> Value {
    json!({"type": "logic_compare", "fields": {"OP": op}, "inputs": {"A": {"block": a}, "B": {"block": b}}})
}

fn assert_that(msg: &str, cond: Value) -> Value {
    json!({"type": "cm_assert", "fields": {"MSG": msg}, "inputs": {"COND": {"block": cond}}})
}

/// A cell workspace: `cm_cell` hat with statements (`body`) and the result expression.
fn cell_workspace(body: Option<Value>, value: Option<Value>) -> Value {
    let mut hat = json!({"type": "cm_cell", "x": 30, "y": 30, "deletable": false});
    let mut inputs = serde_json::Map::new();
    if let Some(b) = body {
        inputs.insert("BODY".into(), json!({"block": b}));
    }
    if let Some(v) = value {
        inputs.insert("VALUE".into(), json!({"block": v}));
    }
    hat["inputs"] = Value::Object(inputs);
    json!({"blocks": {"languageVersion": 0, "blocks": [hat]}})
}

fn code_cell(id: &str, name: &str, workspace: Value) -> Cell {
    Cell::Code {
        id: id.into(),
        name: name.into(),
        workspace,
        output: None,
    }
}

fn md_cell(id: &str, text: &str) -> Cell {
    Cell::Markdown {
        id: id.into(),
        text: text.into(),
    }
}

/// The demo notebook: markdown, an export call, a reference to an earlier cell, a chart and assertions.
pub fn demo_notebook() -> Notebook {
    let sum = cell_call(
        None,
        "total",
        vec![int_list(vec![num(1), num(2), num(3), num(4)])],
    );
    let doubled = arith("MULTIPLY", cell_ref("sum"), num(2));
    let series = int_list(vec![
        num(3),
        num(1),
        num(4),
        num(1),
        num(5),
        num(9),
        num(2),
        num(6),
        num(5),
        num(3),
        cell_ref("sum"),
        cell_ref("doubled"),
    ]);
    let shape = cell_call(Some("cm:demo/shapes"), "make-rect", vec![num(3), num(4)]);
    let checks = chain(vec![
        assert_that("sum of 1..4 is 10", compare("EQ", cell_ref("sum"), num(10))),
        assert_that("doubled is 20", compare("EQ", cell_ref("doubled"), num(20))),
        assert_that(
            "greet says hello",
            compare(
                "EQ",
                cell_call(None, "greet", vec![text("World")]),
                text("Hello, World!"),
            ),
        ),
    ]);
    let greeting = cell_call(None, "greet", vec![text("notebook")]);
    Notebook {
        cells: vec![
            md_cell(
                "c1",
                "# Test notebook\n\nTry out the component you are designing. Code cells call its **exports** with blocks \
                 (see the *Component* category), can use earlier cells' results (*Cells*) and check things with \
                 `assert` blocks (*Test*). Press **Run all** for a pass/fail summary. Double-click this text to edit it.",
            ),
            code_cell("c2", "sum", cell_workspace(None, Some(sum))),
            code_cell("c3", "doubled", cell_workspace(None, Some(doubled))),
            md_cell(
                "c4",
                "## A chart\n\nA `list<s32>` result is drawn as a bar chart, with a sortable table below.",
            ),
            code_cell("c5", "series", cell_workspace(None, Some(series))),
            md_cell("c6", "## Records, variants and assertions"),
            code_cell("c7", "shape", cell_workspace(None, Some(shape))),
            code_cell("c8", "checks", cell_workspace(Some(checks), Some(greeting))),
        ],
    }
}
