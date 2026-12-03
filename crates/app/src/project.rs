//! Initial/demo project and workspace templates.
use brickwit_core::{Project, Source};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const MATH_WIT: &str = "package dep:math;\n\ninterface ops {\n  square: func(x: s32) -> s32;\n  log: func(v: s32);\n}\n";
const DEMO_WIT: &str = "package cm:demo;\n\ninterface stats {\n  mean: func(a: f64, b: f64) -> f64;\n}\n\nworld demo {\n  import dep:math/ops;\n  export calc: func(a: s32, b: s32) -> s32;\n  export stats;\n}\n";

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
    Project {
        version: 1,
        sources: vec![
            Source::wit("math.wit", MATH_WIT),
            Source::wit("demo.wit", DEMO_WIT),
        ],
        world: "cm:demo/demo".into(),
        workspaces,
    }
}
