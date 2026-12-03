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
    /// True if values of the type hold a resource handle (cannot be entered in the run panel).
    #[wasm_bindgen(js_name = hasResource)]
    pub fn has_resource(type_key: &str) -> bool;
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
        on_update: &js_sys::Function,
    ) -> Result<JsValue, JsValue>;
    /// Stop the live stream of the running export.
    #[wasm_bindgen(js_name = stopRun)]
    pub fn stop_run();
    /// Items per stub stream, JSON `{importKey: n}` (applies to the next instantiation).
    #[wasm_bindgen(js_name = setStreamCounts)]
    pub fn set_stream_counts(json: &str);
    /// True if async components can run in this browser (WebAssembly JSPI).
    #[wasm_bindgen(js_name = asyncSupported)]
    pub fn async_supported() -> bool;
    #[wasm_bindgen(js_name = pickFile)]
    pub async fn pick_file(accept: &str) -> JsValue;
    // ---- notebook ----
    #[wasm_bindgen(js_name = emptyCellWorkspace)]
    pub fn empty_cell_workspace() -> String;
    #[wasm_bindgen(js_name = cellInject)]
    pub fn cell_inject(
        id: &str,
        div: &web_sys::Element,
        state_json: &str,
        toolbox_json: &str,
        on_change: &js_sys::Function,
    );
    #[wasm_bindgen(js_name = cellDispose)]
    pub fn cell_dispose(id: &str);
    #[wasm_bindgen(js_name = cellSave)]
    pub fn cell_save(id: &str) -> String;
    #[wasm_bindgen(js_name = cellLoad)]
    pub fn cell_load(id: &str, state_json: &str) -> String;
    #[wasm_bindgen(js_name = cellSetToolbox)]
    pub fn cell_set_toolbox(id: &str, toolbox_json: &str);
    #[wasm_bindgen(js_name = cellHighlight)]
    pub fn cell_highlight(id: &str, block_id: &str, message: &str) -> bool;
    #[wasm_bindgen(js_name = cellClearErrors)]
    pub fn cell_clear_errors(id: &str);
    #[wasm_bindgen(js_name = nbPrepare, catch)]
    pub async fn nb_prepare(bytes: &[u8], imports_json: &str, fp: &str)
    -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_name = nbRunCell, catch)]
    pub async fn nb_run_cell(bytes: &[u8], spec_json: &str) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_name = renderOutput)]
    pub fn render_output(div: &web_sys::Element, type_key: &str, value_json: &str);
    #[wasm_bindgen(js_name = renderMarkdown)]
    pub fn render_markdown(text: &str) -> String;
}
