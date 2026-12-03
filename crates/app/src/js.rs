//! Bindings to the bundled Blockly module (js/src/cmb.js -> public/cmb.js).
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/public/cmb.js")]
extern "C" {
    #[wasm_bindgen(js_name = createWorkspace)]
    pub fn create_workspace(div: &web_sys::Element, toolbox_json: &str, initial_state_json: &str) -> bool;
    #[wasm_bindgen(js_name = saveWorkspace)]
    pub fn save_workspace() -> String;
    #[wasm_bindgen(js_name = selectBlock)]
    pub fn select_block(id: &str) -> bool;
    #[wasm_bindgen(js_name = highlightError)]
    pub fn highlight_error(id: &str, message: &str) -> bool;
    #[wasm_bindgen(js_name = clearErrors)]
    pub fn clear_errors();
    #[wasm_bindgen(js_name = transpileAndRun, catch)]
    pub async fn transpile_and_run(bytes: &[u8], fn_name: &str, args: js_sys::Array) -> Result<JsValue, JsValue>;
}
