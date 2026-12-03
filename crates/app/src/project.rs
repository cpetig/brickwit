//! Initial/demo project and workspace templates.
use brickwit_core::{Cell, Notebook, Project, Source};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const MATH_WIT: &str = "package dep:math;

interface ops {
  square: func(x: s32) -> s32;
  log: func(v: s32);
  resource accumulator {
    constructor(start: s32);
    add: func(n: s32);
    total: func() -> s32;
  }
}
";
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

interface counters {
  record counter-state { total: s32, count: u32 }
  resource counter {
    constructor(start: s32);
    add: func(n: s32);
    total: func() -> s32;
    count: func() -> u32;
    zero: static func() -> counter;
  }
}

interface ticks {
  /// Returns a stream right away, then keeps writing 0, 1, ..., n-1 into it.
  ticker: async func(n: u32) -> stream<u32>;
}

world demo {
  import dep:math/ops;
  export calc: func(a: s32, b: s32) -> s32;
  export greet: func(name: string) -> string;
  export total: func(items: list<s32>) -> s32;
  export fib3: func(a: s32, b: s32) -> list<s32>;
  export stats;
  export shapes;
  export counters;
  export ticks;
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
    call_in("dep:math/ops", func, args)
}

fn call_in(iface: &str, func: &str, args: Vec<Value>) -> Value {
    let inputs: serde_json::Map<String, Value> = args
        .into_iter()
        .enumerate()
        .map(|(i, a)| (format!("ARG{i}"), json!({"block": a})))
        .collect();
    json!({"type": "cm_call", "extraState": {"iface": iface, "func": func}, "inputs": inputs})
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

const ACCUMULATOR: &str = "dep:math/ops#accumulator";
const COUNTER: &str = "cm:demo/counters#counter";
const COUNTER_STATE: &str = "cm:demo/counters#counter-state";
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

/// The M5 part of the demo: the exported resource `counter` whose state is a record (total, count).
fn counter_workspaces(workspaces: &mut BTreeMap<String, Value>) {
    let state_of = |h: Value| json!({"type": "cm_resource_state", "extraState": {"type": COUNTER}, "inputs": {"HANDLE": {"block": h}}});
    let field = |f: &str, h: Value| json!({"type": "cm_field", "extraState": {"type": COUNTER_STATE, "field": f}, "inputs": {"VALUE": {"block": state_of(h)}}});
    let record = |total: Value, count: Value| {
        json!({"type": "cm_record", "extraState": {"type": COUNTER_STATE},
        "inputs": {"FIELD0": {"block": total}, "FIELD1": {"block": count}}})
    };
    let new_counter = |state: Value| json!({"type": "cm_resource_new", "extraState": {"type": COUNTER}, "inputs": {"STATE": {"block": state}}});
    let mut put = |key: &str, body: Value| {
        workspaces.insert(key.to_string(), workspace(function_block(key, Some(body))));
    };
    // constructor(start) = new counter { total: start, count: 0 }
    put(
        "cm:demo/counters#[constructor]counter",
        ret(new_counter(record(param("start"), num(0)))),
    );
    // add(n): self.state = { total: total + n, count: count + 1 }
    put(
        "cm:demo/counters#[method]counter.add",
        json!({"type": "cm_resource_set_state", "extraState": {"type": COUNTER}, "inputs": {
            "HANDLE": {"block": param("self")},
            "VALUE": {"block": record(
                arith("ADD", field("total", param("self")), param("n")),
                arith("ADD", field("count", param("self")), num(1)))}}}),
    );
    put(
        "cm:demo/counters#[method]counter.total",
        ret(field("total", param("self"))),
    );
    put(
        "cm:demo/counters#[method]counter.count",
        ret(field("count", param("self"))),
    );
    // zero() = new counter { total: 0, count: 0 }
    put(
        "cm:demo/counters#[static]counter.zero",
        ret(new_counter(record(num(0), num(0)))),
    );
}

const TICKER: &str = "cm:demo/ticks#ticker";

fn set_var(id: &str, v: Value) -> Value {
    json!({"type": "variables_set", "fields": {"VAR": {"id": id}}, "inputs": {"VALUE": {"block": v}}})
}

/// The M6 part of the demo: `ticker(n)` returns a stream at once (`cm_task_return`) and keeps writing 0..n-1 into it.
fn ticker_workspace(workspaces: &mut BTreeMap<String, Value>) {
    // reader, writer = new stream<u32>; task-return reader; i = 0;
    // while i < n { discard (write writer i); i = i + 1 }; close writer
    let new_stream = json!({"type": "cm_stream_new", "extraState": {"type": "stream<u32>"},
        "fields": {"READ": {"id": "v_rd"}, "WRITE": {"id": "v_wr"}}});
    let task_return =
        json!({"type": "cm_task_return", "inputs": {"VALUE": {"block": var_get("v_rd")}}});
    let write = json!({"type": "cm_stream_write", "inputs": {
        "STREAM": {"block": var_get("v_wr")}, "VALUE": {"block": var_get("v_i")}}});
    let body = chain(vec![
        json!({"type": "cm_discard", "inputs": {"VALUE": {"block": write}}}),
        set_var("v_i", arith("ADD", var_get("v_i"), num(1))),
    ]);
    let looped = json!({"type": "controls_whileUntil", "fields": {"MODE": "WHILE"}, "inputs": {
        "BOOL": {"block": compare("LT", var_get("v_i"), param("n"))}, "DO": {"block": body}}});
    let close = json!({"type": "cm_close", "inputs": {"HANDLE": {"block": var_get("v_wr")}}});
    let ticker = chain(vec![
        new_stream,
        task_return,
        set_var("v_i", num(0)),
        looped,
        close,
    ]);
    workspaces.insert(
        TICKER.into(),
        workspace_vars(
            function_block(TICKER, Some(ticker)),
            &[
                ("v_rd", "reader", "stream<u32>"),
                ("v_wr", "writer", "stream-writer<u32>"),
                ("v_i", "i", "u32"),
            ],
        ),
    );
}

/// The initial demo project: `calc(a, b) = square(a) + b` (also logging `square(a)`).
pub fn demo() -> Project {
    // calc(a, b): acc = new accumulator(b); acc.add(square(a)); t = acc.total(); log(t); drop acc; return t
    let set = |id: &str, v: Value| json!({"type": "variables_set", "fields": {"VAR": {"id": id}}, "inputs": {"VALUE": {"block": v}}});
    let calc = chain(vec![
        set("v_acc", call("[constructor]accumulator", vec![param("b")])),
        call(
            "[method]accumulator.add",
            vec![var_get("v_acc"), call("square", vec![param("a")])],
        ),
        set(
            "v_t",
            call("[method]accumulator.total", vec![var_get("v_acc")]),
        ),
        call("log", vec![var_get("v_t")]),
        json!({"type": "cm_resource_drop", "extraState": {"type": ACCUMULATOR}, "inputs": {"VALUE": {"block": var_get("v_acc")}}}),
        ret(var_get("v_t")),
    ]);
    let mean = json!({"type": "cm_return", "inputs": {"VALUE": {"block": {
        "type": "math_arithmetic", "fields": {"OP": "DIVIDE"},
        "inputs": {
            "A": {"block": {"type": "math_arithmetic", "fields": {"OP": "ADD"},
                "inputs": {"A": {"block": param("a")}, "B": {"block": param("b")}}}},
            "B": {"block": {"type": "math_number", "fields": {"NUM": 2}}}}}}}});
    let mut workspaces = BTreeMap::new();
    workspaces.insert(
        "calc".to_string(),
        workspace_vars(
            function_block("calc", Some(calc)),
            &[("v_acc", "acc", ACCUMULATOR), ("v_t", "t", "s32")],
        ),
    );
    workspaces.insert(
        "cm:demo/stats#mean".to_string(),
        workspace(function_block("cm:demo/stats#mean", Some(mean))),
    );
    rich_workspaces(&mut workspaces);
    counter_workspaces(&mut workspaces);
    ticker_workspace(&mut workspaces);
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
        resource_state: BTreeMap::from([(COUNTER.to_string(), COUNTER_STATE.to_string())]),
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

/// Like `cell_workspace`, with typed variables `(id, name, type)`.
fn cell_workspace_vars(
    body: Option<Value>,
    value: Option<Value>,
    vars: &[(&str, &str, &str)],
) -> Value {
    let mut w = cell_workspace(body, value);
    w["variables"] = Value::Array(
        vars.iter()
            .map(|(id, name, ty)| json!({"id": id, "name": name, "type": ty}))
            .collect(),
    );
    w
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
    // Resources: a counter made by one cell is used by the following ones (state lives in the designed instance).
    let counters = Some("cm:demo/counters");
    let new_counter = cell_call(counters, "[constructor]counter", vec![num(10)]);
    let add = |n: i64| {
        cell_call(
            counters,
            "[method]counter.add",
            vec![cell_ref("counter"), num(n)],
        )
    };
    let total = cell_call(counters, "[method]counter.total", vec![cell_ref("counter")]);
    let count = cell_call(counters, "[method]counter.count", vec![cell_ref("counter")]);
    let counter_checks = chain(vec![
        assert_that("total is 10 + 5 + 7", compare("EQ", total.clone(), num(22))),
        assert_that("two additions", compare("EQ", count, num(2))),
    ]);
    // Streams: the ticker's result is shown as the list of its items; a consumer cell sums a stream with `for each`.
    let ticks = Some("cm:demo/ticks");
    let stream_sum = chain(vec![
        set_var("c_sum", num(0)),
        json!({"type": "cm_stream_for_each", "fields": {"VAR": {"id": "c_x"}}, "inputs": {
            "STREAM": {"block": cell_call(ticks, "ticker", vec![num(5)])},
            "DO": {"block": set_var("c_sum", arith("ADD", var_get("c_sum"), var_get("c_x")))}}}),
        assert_that("0+1+2+3+4 is 10", compare("EQ", var_get("c_sum"), num(10))),
    ]);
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
            md_cell(
                "c9",
                "## Resources\n\nThe `counter` resource is implemented by this component (its state is a record). The first cell \
                 creates one; later cells pass it around. The counter lives in the component instance, so running the *add* \
                 cell twice adds twice: use **Run all** to start over.",
            ),
            code_cell("c10", "counter", cell_workspace(None, Some(new_counter))),
            code_cell(
                "c11",
                "counter-total",
                cell_workspace(Some(chain(vec![add(5), add(7)])), Some(total)),
            ),
            code_cell(
                "c12",
                "counter-check",
                cell_workspace(Some(counter_checks), None),
            ),
            md_cell(
                "c13",
                "## Async streams\n\nThe exported `ticker` is an `async func` returning a `stream<u32>`; it is built from blocks with *return \
                 (and keep running)*. A stream result is collected into a list. The second cell reads the stream with *for each ... from stream*.",
            ),
            code_cell(
                "c14",
                "ticks",
                cell_workspace(None, Some(cell_call(ticks, "ticker", vec![num(4)]))),
            ),
            code_cell(
                "c15",
                "stream-sum",
                cell_workspace_vars(
                    Some(stream_sum),
                    Some(var_get("c_sum")),
                    &[("c_sum", "sum", "u32"), ("c_x", "x", "u32")],
                ),
            ),
        ],
    }
}
