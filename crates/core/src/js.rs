//! JavaScript entry point (feature `wasm-bindgen`).

use crate::{CompileError, blockly::Workspace, compile_workspaces};
use serde_json::Value;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = Reflect, js_name = set)]
    fn reflect_set(target: &JsValue, key: &JsValue, value: &JsValue) -> bool;
    type Object;
    #[wasm_bindgen(constructor)]
    fn new() -> Object;
}

/// Compiles to a component; `workspaces_json_array` is a JSON array of workspace
/// objects (strings holding workspace JSON are accepted too). On failure the
/// thrown value is an object `{ message: string, blockId: string | null }`.
#[wasm_bindgen]
pub fn compile_js(wit: &str, world: &str, workspaces_json_array: &str) -> Result<Vec<u8>, JsValue> {
    compile_json(wit, world, workspaces_json_array).map_err(error_to_js)
}

fn compile_json(
    wit: &str,
    world: &str,
    workspaces_json_array: &str,
) -> Result<Vec<u8>, CompileError> {
    let invalid = |e: serde_json::Error| CompileError::new(format!("invalid workspace JSON: {e}"));
    let items: Vec<Value> = serde_json::from_str(workspaces_json_array).map_err(invalid)?;
    let workspaces = items
        .into_iter()
        .map(|v| match v {
            Value::String(s) => serde_json::from_str(&s),
            v => serde_json::from_value(v),
        })
        .collect::<Result<Vec<Workspace>, _>>()
        .map_err(invalid)?;
    compile_workspaces(wit, world, &workspaces)
}

fn error_to_js(e: CompileError) -> JsValue {
    let obj: JsValue = Object::new().into();
    reflect_set(&obj, &"message".into(), &e.message.into());
    let id = e.block_id.map_or(JsValue::NULL, JsValue::from);
    reflect_set(&obj, &"blockId".into(), &id);
    obj
}
