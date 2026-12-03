//! Bindings to the bundled Blockly/jco module (js/src/cmb.js -> public/cmb.js).
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/public/cmb.js")]
extern "C" {
    #[wasm_bindgen(js_name = initWorkspace)]
    pub fn init_workspace(div: &web_sys::Element, on_change: &js_sys::Function) -> bool;
    #[wasm_bindgen(js_name = setToolbox)]
    pub fn set_toolbox(toolbox_json: &str);
    #[wasm_bindgen(js_name = setAnalysis)]
    pub fn set_analysis(analysis_json: &str);
    #[wasm_bindgen(js_name = defaultJson)]
    pub fn default_json(type_key: &str) -> String;
    #[wasm_bindgen(js_name = setCurrentExport)]
    pub fn set_current_export(json: &str);
    #[wasm_bindgen(js_name = loadWorkspace)]
    pub fn load_workspace(state_json: &str) -> String;
    #[wasm_bindgen(js_name = saveWorkspace)]
    pub fn save_workspace() -> String;
    #[wasm_bindgen(js_name = highlightError)]
    pub fn highlight_error(id: &str, message: &str) -> bool;
    #[wasm_bindgen(js_name = clearErrors)]
    pub fn clear_errors();
    #[wasm_bindgen(js_name = runExport, catch)]
    pub async fn run_export(
        bytes: &[u8],
        target_json: &str,
        args_json: &str,
        imports_json: &str,
    ) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_name = pickFile)]
    pub async fn pick_file(accept: &str) -> JsValue;
}
