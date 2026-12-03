//! Shared helpers for the M3 tests: Blockly JSON builders and a wasmtime runner.
#![allow(dead_code)]

use brickwit_core::{Project, Source};
use serde_json::{Map, Value, json};
use wasmtime::component::{Component, Instance, Linker, Val};
use wasmtime::{Engine, Store};

// ---- block builders ----

pub fn bk(ty: &str, id: &str, fields: Value, ins: Vec<(&str, Value)>, extra: Value) -> Value {
    let inputs: Map<String, Value> = ins
        .into_iter()
        .map(|(k, v)| (k.to_owned(), json!({ "block": v })))
        .collect();
    let mut b = json!({ "type": ty, "id": id, "inputs": inputs });
    if !fields.is_null() {
        b["fields"] = fields;
    }
    if !extra.is_null() {
        b["extraState"] = extra;
    }
    b
}

pub fn num(id: &str, n: i64) -> Value {
    bk("math_number", id, json!({ "NUM": n }), vec![], Value::Null)
}
pub fn param(id: &str, name: &str) -> Value {
    bk("cm_param", id, json!({ "NAME": name }), vec![], Value::Null)
}
pub fn ret(id: &str, v: Value) -> Value {
    bk(
        "cm_return",
        id,
        Value::Null,
        vec![("VALUE", v)],
        Value::Null,
    )
}
pub fn arith(id: &str, op: &str, a: Value, b: Value) -> Value {
    bk(
        "math_arithmetic",
        id,
        json!({ "OP": op }),
        vec![("A", a), ("B", b)],
        Value::Null,
    )
}
pub fn cmp(id: &str, op: &str, a: Value, b: Value) -> Value {
    bk(
        "logic_compare",
        id,
        json!({ "OP": op }),
        vec![("A", a), ("B", b)],
        Value::Null,
    )
}
pub fn text(id: &str, s: &str) -> Value {
    bk("text", id, json!({ "TEXT": s }), vec![], Value::Null)
}
pub fn join(id: &str, a: Value, b: Value) -> Value {
    bk(
        "cm_text_join",
        id,
        Value::Null,
        vec![("A", a), ("B", b)],
        Value::Null,
    )
}
pub fn tlen(id: &str, a: Value) -> Value {
    bk(
        "cm_text_length",
        id,
        Value::Null,
        vec![("VALUE", a)],
        Value::Null,
    )
}
pub fn chr(id: &str, c: &str) -> Value {
    bk("cm_char", id, json!({ "CHAR": c }), vec![], Value::Null)
}
pub fn lcreate(id: &str, ty: &str, items: Vec<Value>) -> Value {
    let n = items.len();
    let ins = items
        .into_iter()
        .enumerate()
        .map(|(i, v)| (format!("ITEM{i}"), v))
        .collect::<Vec<_>>();
    let mut b = bk(
        "cm_list_create",
        id,
        Value::Null,
        vec![],
        json!({ "type": ty, "itemCount": n }),
    );
    for (k, v) in ins {
        b["inputs"][k] = json!({ "block": v });
    }
    b
}
pub fn llen(id: &str, l: Value) -> Value {
    bk(
        "cm_list_length",
        id,
        Value::Null,
        vec![("VALUE", l)],
        Value::Null,
    )
}
pub fn lget(id: &str, l: Value, i: Value) -> Value {
    bk(
        "cm_list_get",
        id,
        Value::Null,
        vec![("LIST", l), ("INDEX", i)],
        Value::Null,
    )
}
pub fn lappend(id: &str, l: Value, item: Value) -> Value {
    bk(
        "cm_list_append",
        id,
        Value::Null,
        vec![("LIST", l), ("ITEM", item)],
        Value::Null,
    )
}
pub fn getv(id: &str, var: &str) -> Value {
    bk(
        "variables_get",
        id,
        json!({ "VAR": { "id": var } }),
        vec![],
        Value::Null,
    )
}
pub fn setv(id: &str, var: &str, v: Value) -> Value {
    bk(
        "variables_set",
        id,
        json!({ "VAR": { "id": var } }),
        vec![("VALUE", v)],
        Value::Null,
    )
}
pub fn foreach(id: &str, var: &str, list: Value, body: Value) -> Value {
    bk(
        "cm_for_each",
        id,
        json!({ "VAR": { "id": var } }),
        vec![("LIST", list), ("DO", body)],
        Value::Null,
    )
}
pub fn whiles(id: &str, cond: Value, body: Value) -> Value {
    bk(
        "controls_whileUntil",
        id,
        json!({ "MODE": "WHILE" }),
        vec![("BOOL", cond), ("DO", body)],
        Value::Null,
    )
}
pub fn ifb(id: &str, cond: Value, then: Value, otherwise: Option<Value>) -> Value {
    let mut ins = vec![("IF0", cond), ("DO0", then)];
    let mut extra = json!({ "elseIfCount": 0, "hasElse": false });
    if let Some(e) = otherwise {
        ins.push(("ELSE", e));
        extra["hasElse"] = json!(true);
    }
    bk("controls_if", id, Value::Null, ins, extra)
}
pub fn record(id: &str, ty: &str, fields: Vec<Value>) -> Value {
    let mut b = bk("cm_record", id, Value::Null, vec![], json!({ "type": ty }));
    for (i, v) in fields.into_iter().enumerate() {
        b["inputs"][format!("FIELD{i}")] = json!({ "block": v });
    }
    b
}
pub fn field(id: &str, ty: &str, name: &str, v: Value) -> Value {
    bk(
        "cm_field",
        id,
        Value::Null,
        vec![("VALUE", v)],
        json!({ "type": ty, "field": name }),
    )
}
pub fn variant(id: &str, ty: &str, case: &str, v: Option<Value>) -> Value {
    let ins = v.map(|v| vec![("VALUE", v)]).unwrap_or_default();
    bk(
        "cm_variant",
        id,
        Value::Null,
        ins,
        json!({ "type": ty, "case": case }),
    )
}
/// `cases`: (case, bound variable id, body).
pub fn matchb(id: &str, ty: &str, v: Value, cases: Vec<(&str, Option<&str>, Value)>) -> Value {
    let listed: Vec<Value> = cases
        .iter()
        .map(|(c, var, _)| json!({ "case": c, "var": var }))
        .collect();
    let mut ins = vec![("VALUE".to_owned(), v)];
    for (i, (_, _, body)) in cases.into_iter().enumerate() {
        ins.push((format!("DO{i}"), body));
    }
    let mut b = bk(
        "cm_match",
        id,
        Value::Null,
        vec![],
        json!({ "type": ty, "cases": listed }),
    );
    for (k, v) in ins {
        b["inputs"][k] = json!({ "block": v });
    }
    b
}
pub fn tuple(id: &str, ty: &str, items: Vec<Value>) -> Value {
    let mut b = bk("cm_tuple", id, Value::Null, vec![], json!({ "type": ty }));
    for (i, v) in items.into_iter().enumerate() {
        b["inputs"][format!("ITEM{i}")] = json!({ "block": v });
    }
    b
}
pub fn tuple_get(id: &str, ty: &str, index: u32, v: Value) -> Value {
    bk(
        "cm_tuple_get",
        id,
        Value::Null,
        vec![("VALUE", v)],
        json!({ "type": ty, "index": index }),
    )
}
pub fn flags(id: &str, ty: &str, set: &[&str]) -> Value {
    bk(
        "cm_flags",
        id,
        Value::Null,
        vec![],
        json!({ "type": ty, "set": set }),
    )
}
pub fn flags_has(id: &str, ty: &str, flag: &str, v: Value) -> Value {
    bk(
        "cm_flags_has",
        id,
        Value::Null,
        vec![("VALUE", v)],
        json!({ "type": ty, "flag": flag }),
    )
}
pub fn call(id: &str, iface: Option<&str>, func: &str, args: Vec<Value>) -> Value {
    let mut b = bk(
        "cm_call",
        id,
        Value::Null,
        vec![],
        json!({ "iface": iface, "func": func }),
    );
    for (i, a) in args.into_iter().enumerate() {
        b["inputs"][format!("ARG{i}")] = json!({ "block": a });
    }
    b
}

/// Chains statements with `next`.
pub fn chain(mut stmts: Vec<Value>) -> Value {
    let Some(mut tail) = stmts.pop() else {
        return Value::Null;
    };
    while let Some(mut s) = stmts.pop() {
        s["next"] = json!({ "block": tail });
        tail = s;
    }
    tail
}

/// `vars`: (id, name, type key).
pub fn workspace(key: &str, vars: &[(&str, &str, &str)], body: Vec<Value>) -> (String, Value) {
    let variables: Vec<Value> = vars
        .iter()
        .map(|(id, name, ty)| json!({ "id": id, "name": name, "type": ty }))
        .collect();
    (
        key.to_owned(),
        json!({ "blocks": { "blocks": [{
            "type": "cm_function", "id": "fn", "fields": { "NAME": key },
            "inputs": { "BODY": { "block": chain(body) } },
        }] }, "variables": variables }),
    )
}

pub fn project(wit: &[(&str, &str)], world: &str, workspaces: Vec<(String, Value)>) -> Project {
    Project {
        sources: wit.iter().map(|(n, t)| Source::wit(*n, *t)).collect(),
        world: world.into(),
        workspaces: workspaces.into_iter().collect(),
        ..Project::default()
    }
}

// ---- running ----

pub type Log = Vec<String>;

pub struct Rt {
    pub store: Store<Log>,
    pub instance: Instance,
}

pub fn instantiate(bytes: &[u8], setup: impl FnOnce(&mut Linker<Log>)) -> Rt {
    let engine = Engine::default();
    let component = Component::new(&engine, bytes).expect("generated component is valid");
    let mut linker = Linker::new(&engine);
    setup(&mut linker);
    let mut store = Store::new(&engine, Log::new());
    let instance = linker
        .instantiate(&mut store, &component)
        .expect("instantiates");
    Rt { store, instance }
}

impl Rt {
    /// Calls an export (`name` or `iface#name`); returns the result (if any).
    pub fn call(&mut self, path: &str, args: &[Val]) -> wasmtime::Result<Option<Val>> {
        let func = match path.split_once('#') {
            Some((iface, name)) => {
                let i = self
                    .instance
                    .get_export_index(&mut self.store, None, iface)
                    .expect("interface export");
                let f = self
                    .instance
                    .get_export_index(&mut self.store, Some(&i), name)
                    .expect("function export");
                self.instance.get_func(&mut self.store, f).unwrap()
            }
            None => self
                .instance
                .get_func(&mut self.store, path)
                .unwrap_or_else(|| panic!("no export {path}")),
        };
        let n = func.ty(&self.store).results().len();
        let mut results = vec![Val::Bool(false); n];
        func.call(&mut self.store, args, &mut results)?;
        Ok(results.pop())
    }

    pub fn ok(&mut self, path: &str, args: &[Val]) -> Val {
        self.call(path, args)
            .unwrap_or_else(|e| panic!("{path} failed: {e:?}"))
            .expect("a result")
    }
}

/// Compares values structurally via their debug form.
pub fn same(a: &Val, b: &Val) -> bool {
    format!("{a:?}") == format!("{b:?}")
}

pub fn s(x: &str) -> Val {
    Val::String(x.into())
}
pub fn rec(fields: Vec<(&str, Val)>) -> Val {
    Val::Record(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}
pub fn var(case: &str, v: Option<Val>) -> Val {
    Val::Variant(case.into(), v.map(Box::new))
}
pub fn some(v: Val) -> Val {
    Val::Option(Some(Box::new(v)))
}
pub fn none() -> Val {
    Val::Option(None)
}
pub fn ok_(v: Option<Val>) -> Val {
    Val::Result(Ok(v.map(Box::new)))
}
pub fn err_(v: Option<Val>) -> Val {
    Val::Result(Err(v.map(Box::new)))
}

// ---- running async components ----

/// An engine with the component-model async features the generated components use.
pub fn async_engine() -> Engine {
    let mut config = wasmtime::Config::new();
    config.wasm_component_model_async(true);
    config.wasm_component_model_async_stackful(true);
    config.wasm_component_model_more_async_builtins(true);
    config.wasm_component_model_fixed_length_lists(true);
    Engine::new(&config).expect("engine")
}

pub fn ainstantiate(bytes: &[u8], setup: impl FnOnce(&mut Linker<Log>)) -> Rt {
    let engine = async_engine();
    let component = Component::new(&engine, bytes).expect("generated component is valid");
    let mut linker = Linker::new(&engine);
    setup(&mut linker);
    let mut store = Store::new(&engine, Log::new());
    let instance = futures::executor::block_on(linker.instantiate_async(&mut store, &component))
        .expect("instantiates");
    Rt { store, instance }
}

impl Rt {
    fn export_func(&mut self, path: &str) -> wasmtime::component::Func {
        match path.split_once('#') {
            Some((iface, name)) => {
                let i = self
                    .instance
                    .get_export_index(&mut self.store, None, iface)
                    .expect("interface export");
                let f = self
                    .instance
                    .get_export_index(&mut self.store, Some(&i), name)
                    .expect("function export");
                self.instance.get_func(&mut self.store, f).unwrap()
            }
            None => self
                .instance
                .get_func(&mut self.store, path)
                .unwrap_or_else(|| panic!("no export {path}")),
        }
    }

    /// Calls an (async or sync) export to completion.
    pub fn acall(&mut self, path: &str, args: &[Val]) -> wasmtime::Result<Option<Val>> {
        let func = self.export_func(path);
        let n = func.ty(&self.store).results().len();
        let mut results = vec![Val::Bool(false); n];
        futures::executor::block_on(func.call_async(&mut self.store, args, &mut results))?;
        Ok(results.pop())
    }

    pub fn aok(&mut self, path: &str, args: &[Val]) -> Val {
        self.acall(path, args)
            .unwrap_or_else(|e| panic!("{path} failed: {e:?}"))
            .expect("a result")
    }
}

// ---- M6 block builders ----

fn varf(id: &str) -> Value {
    json!({ "id": id })
}
pub fn task_ret(id: &str, v: Option<Value>) -> Value {
    bk(
        "cm_task_return",
        id,
        Value::Null,
        v.map(|v| vec![("VALUE", v)]).unwrap_or_default(),
        Value::Null,
    )
}
pub fn discard(id: &str, v: Value) -> Value {
    bk(
        "cm_discard",
        id,
        Value::Null,
        vec![("VALUE", v)],
        Value::Null,
    )
}
pub fn flow(id: &str, kind: &str) -> Value {
    bk(
        "controls_flow_statements",
        id,
        json!({ "FLOW": kind }),
        vec![],
        Value::Null,
    )
}
/// `cm_stream_new` / `cm_future_new` (`ty` is the reader type key).
pub fn handle_new(id: &str, ty: &str, read: &str, write: &str) -> Value {
    let block = if ty.starts_with("stream") {
        "cm_stream_new"
    } else {
        "cm_future_new"
    };
    bk(
        block,
        id,
        json!({ "READ": varf(read), "WRITE": varf(write) }),
        vec![],
        json!({ "type": ty }),
    )
}
pub fn swrite(id: &str, stream: Value, v: Option<Value>) -> Value {
    let mut ins = vec![("STREAM", stream)];
    ins.extend(v.map(|v| ("VALUE", v)));
    bk("cm_stream_write", id, Value::Null, ins, Value::Null)
}
pub fn sread(id: &str, stream: Value) -> Value {
    bk(
        "cm_stream_read",
        id,
        Value::Null,
        vec![("STREAM", stream)],
        Value::Null,
    )
}
pub fn sforeach(id: &str, var: Option<&str>, stream: Value, body: Value) -> Value {
    let fields = var
        .map(|v| json!({ "VAR": varf(v) }))
        .unwrap_or(Value::Null);
    bk(
        "cm_stream_for_each",
        id,
        fields,
        vec![("STREAM", stream), ("DO", body)],
        Value::Null,
    )
}
pub fn fwrite(id: &str, future: Value, v: Option<Value>) -> Value {
    let mut ins = vec![("FUTURE", future)];
    ins.extend(v.map(|v| ("VALUE", v)));
    bk("cm_future_write", id, Value::Null, ins, Value::Null)
}
pub fn fread(id: &str, future: Value) -> Value {
    bk(
        "cm_future_read",
        id,
        Value::Null,
        vec![("FUTURE", future)],
        Value::Null,
    )
}
pub fn close(id: &str, h: Value) -> Value {
    bk(
        "cm_close",
        id,
        Value::Null,
        vec![("HANDLE", h)],
        Value::Null,
    )
}
/// `branches`: (stream, bound variable, body).
pub fn select(id: &str, branches: Vec<(Value, Option<&str>, Value)>) -> Value {
    let listed: Vec<Value> = branches
        .iter()
        .map(|(_, v, _)| json!({ "var": v }))
        .collect();
    let mut b = bk(
        "cm_select",
        id,
        Value::Null,
        vec![],
        json!({ "branches": listed }),
    );
    for (i, (s, _, body)) in branches.into_iter().enumerate() {
        b["inputs"][format!("STREAM{i}")] = json!({ "block": s });
        b["inputs"][format!("DO{i}")] = json!({ "block": body });
    }
    b
}
/// An `option`/`stream` etc. `cm_match` is `matchb`; this is `cm_list_create`'s sibling for
/// `cm_list_get` of a constant index.
pub fn some_of(id: &str, ty: &str, v: Value) -> Value {
    variant(id, ty, "some", Some(v))
}

impl Rt {
    /// Calls an async export without a result.
    pub fn aok_unit(&mut self, path: &str) {
        let r = self
            .acall(path, &[])
            .unwrap_or_else(|e| panic!("{path} failed: {e:?}"));
        assert!(r.is_none());
    }
}
