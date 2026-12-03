//! Single integration point with `cmb-core`, plus the .wasm download helper.
use wasm_bindgen::JsCast;

pub struct CompileFailure {
    pub message: String,
    pub block_id: Option<String>,
}

pub fn compile(wit: &str, world: &str, workspace_json: &str) -> Result<Vec<u8>, CompileFailure> {
    cmb_core::compile(wit, world, &[workspace_json]).map_err(|e| CompileFailure { message: e.message, block_id: e.block_id })
}

pub fn download(name: &str, bytes: &[u8]) {
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type("application/wasm");
    let Ok(blob) = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &opts) else { return };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else { return };
    let doc = leptos::prelude::document();
    if let Ok(a) = doc.create_element("a") {
        let a: web_sys::HtmlAnchorElement = a.unchecked_into();
        a.set_href(&url);
        a.set_download(name);
        a.click();
    }
    let _ = web_sys::Url::revoke_object_url(&url);
}
