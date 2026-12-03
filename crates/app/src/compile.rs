//! Single integration point with `brickwit-core` (analysis, compilation), plus browser helpers
//! (download, localStorage).
use brickwit_core::{Analysis, Project};
use std::collections::BTreeMap;
use wasm_bindgen::JsCast;

pub struct Failure {
    pub message: String,
    pub block_id: Option<String>,
}

impl From<brickwit_core::CompileError> for Failure {
    fn from(e: brickwit_core::CompileError) -> Self {
        Failure {
            message: e.message,
            block_id: e.block_id,
        }
    }
}

pub fn analyze(project: &Project) -> Result<Analysis, Failure> {
    Ok(brickwit_core::analyze(project)?)
}

/// Exported resource key -> key of the type that holds its state (`Project.resource_state`).
pub type ResourceState = BTreeMap<String, String>;

/// Import interface id -> name of the wasm source bound to it (project JSON `bindings`).
pub type Bindings = BTreeMap<String, String>;

/// Build the component to run: `compose_project`, i.e. our component composed with the bound sources
/// (just the compiled component if there are no bindings).
pub fn build(project: &Project, bindings: &Bindings) -> Result<Vec<u8>, Failure> {
    let mut project = project.clone();
    project.bindings = bindings.clone();
    Ok(brickwit_core::compose_project(&project)?)
}

/// What the notebook needs to know about a code cell (`brickwit_core::analyze_cell`).
#[derive(Clone, Default)]
pub struct CellInfo {
    pub result_type: String,
    pub refs: Vec<String>,
    pub wit: String,
    pub toolbox: serde_json::Value,
}

/// Analyze a code cell of `project.notebook` (result type, referenced cells, toolbox).
pub fn analyze_cell(project: &Project, cell_id: &str) -> Result<CellInfo, Failure> {
    let a = brickwit_core::analyze_cell(project, cell_id)?;
    Ok(CellInfo {
        result_type: a.result_type,
        refs: a.refs,
        wit: a.wit,
        toolbox: a.toolbox,
    })
}

/// Compile a code cell into its cell component.
pub fn compile_cell(project: &Project, cell_id: &str) -> Result<Vec<u8>, Failure> {
    Ok(brickwit_core::compile_cell(project, cell_id)?)
}

/// FNV-1a hash of `s` as hex (fingerprints of designed builds and cells; not cryptographic).
pub fn fingerprint(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// The analysis as JSON for the JS side (blocks are shaped from `imports`, `types`, `variable_types`) and for
/// the bindings UI (`bindable`).
pub fn analysis_json(a: &Analysis) -> serde_json::Value {
    serde_json::to_value(a).unwrap_or(serde_json::Value::Null)
}

/// Project file JSON; `bindings` are the app's current ones (the signal is the source of truth).
pub fn project_json(project: &Project, bindings: &Bindings) -> serde_json::Value {
    let mut v = serde_json::to_value(project).unwrap_or(serde_json::Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.insert("bindings".into(), serde_json::json!(bindings));
    }
    v
}

/// Parse a project file (or the autosave) into the project and its bindings.
pub fn project_from_json(text: &str) -> Result<(Project, Bindings), String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let bindings = v
        .get("bindings")
        .and_then(|b| serde_json::from_value::<Bindings>(b.clone()).ok())
        .unwrap_or_default();
    let project = serde_json::from_value::<Project>(v).map_err(|e| e.to_string())?;
    Ok((project, bindings))
}

pub fn download(name: &str, mime: &str, bytes: &[u8]) {
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type(mime);
    let Ok(blob) = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &opts) else {
        return;
    };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
        return;
    };
    let doc = leptos::prelude::document();
    if let Ok(a) = doc.create_element("a") {
        let a: web_sys::HtmlAnchorElement = a.unchecked_into();
        a.set_href(&url);
        a.set_download(name);
        a.click();
    }
    let _ = web_sys::Url::revoke_object_url(&url);
}

const STORAGE_KEY: &str = "cmb.project";

pub fn storage_save(json: &str) {
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = s.set_item(STORAGE_KEY, json);
    }
}

pub fn storage_load() -> Option<String> {
    web_sys::window()?
        .local_storage()
        .ok()
        .flatten()?
        .get_item(STORAGE_KEY)
        .ok()
        .flatten()
}
