//! JavaScript entry point (feature `wasm-bindgen`).

use crate::{
    CompileError, Project, analyze, analyze_cell, blockly::Workspace, compile_cell,
    compile_project, compile_workspaces, compose_project,
};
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

/// Analyzes a project (JSON string, see [`Project`]); returns the `Analysis` as a JSON
/// string. Errors are thrown like in [`compile_js`].
#[wasm_bindgen]
pub fn analyze_js(project_json: &str) -> Result<String, JsValue> {
    let run = || {
        let analysis = analyze(&parse_project(project_json)?)?;
        serde_json::to_string(&analysis)
            .map_err(|e| CompileError::new(format!("cannot serialize analysis: {e}")))
    };
    run().map_err(error_to_js)
}

/// Compiles a project (JSON string, see [`Project`]) into a component. Errors are
/// thrown like in [`compile_js`].
#[wasm_bindgen]
pub fn compile_project_js(project_json: &str) -> Result<Vec<u8>, JsValue> {
    parse_project(project_json)
        .and_then(|p| compile_project(&p))
        .map_err(error_to_js)
}

/// Compiles a project and composes it with its bound wasm sources (see
/// [`compose_project`]). Errors are thrown like in [`compile_js`].
#[wasm_bindgen]
pub fn compose_project_js(project_json: &str) -> Result<Vec<u8>, JsValue> {
    parse_project(project_json)
        .and_then(|p| compose_project(&p))
        .map_err(error_to_js)
}

/// Analyzes a code cell of a project (JSON string, see [`Project`]); returns the
/// `CellAnalysis` as a JSON string. Errors are thrown like in [`compile_js`].
#[wasm_bindgen]
pub fn analyze_cell_js(project_json: &str, cell_id: &str) -> Result<String, JsValue> {
    let run = || {
        let analysis = analyze_cell(&parse_project(project_json)?, cell_id)?;
        serde_json::to_string(&analysis)
            .map_err(|e| CompileError::new(format!("cannot serialize analysis: {e}")))
    };
    run().map_err(error_to_js)
}

/// Compiles a code cell of a project into a cell component (see
/// [`compile_cell`]). Errors are thrown like in [`compile_js`].
#[wasm_bindgen]
pub fn compile_cell_js(project_json: &str, cell_id: &str) -> Result<Vec<u8>, JsValue> {
    parse_project(project_json)
        .and_then(|p| compile_cell(&p, cell_id))
        .map_err(error_to_js)
}

fn parse_project(json: &str) -> Result<Project, CompileError> {
    serde_json::from_str(json).map_err(|e| CompileError::new(format!("invalid project JSON: {e}")))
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
