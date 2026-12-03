//! Single integration point with `brickwit-core` (analysis, compilation), plus browser helpers
//! (download, localStorage).
use brickwit_core::{Analysis, Project};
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

pub fn compile_project(project: &Project) -> Result<Vec<u8>, Failure> {
    Ok(brickwit_core::compile_project(project)?)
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
