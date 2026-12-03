mod compile;
mod js;

use leptos::{mount::mount_to_body, prelude::*, task::spawn_local};

const WIT: &str = "package cm:demo;\n\nworld demo {\n  export calc: func(a: s32, b: s32) -> s32;\n}\n";
const WORLD: &str = "demo";
const FN_NAME: &str = "calc";

fn main() {
    console_error_panic_hook::set_once();
    mount_to_body(App);
}

#[component]
fn App() -> impl IntoView {
    let a = RwSignal::new("10".to_string());
    let b = RwSignal::new("3".to_string());
    let result = RwSignal::new(None::<String>);
    let error = RwSignal::new(None::<String>);
    let wasm = RwSignal::new(None::<Vec<u8>>);

    // Create the workspace once the container div is in the DOM.
    Effect::new(move |_| {
        if let Some(div) = leptos::prelude::document().get_element_by_id("blockly") {
            js::create_workspace(&div, "", "");
        }
    });

    let run = move |_| {
        result.set(None);
        error.set(None);
        js::clear_errors();
        spawn_local(async move {
            let state = js::save_workspace();
            let bytes = match compile::compile(WIT, WORLD, &state) {
                Ok(b) => b,
                Err(e) => {
                    if let Some(id) = &e.block_id {
                        js::highlight_error(id, &e.message);
                    }
                    error.set(Some(e.message));
                    return;
                }
            };
            wasm.set(Some(bytes.clone()));
            let args = js_sys::Array::new();
            args.push(&parse_arg(&a.get_untracked()));
            args.push(&parse_arg(&b.get_untracked()));
            match js::transpile_and_run(&bytes, FN_NAME, args).await {
                Ok(v) => result.set(Some(format!("{FN_NAME}({}, {}) = {}", a.get_untracked(), b.get_untracked(), js_sys::JSON::stringify(&v).ok().and_then(|s| s.as_string()).unwrap_or_default()))),
                Err(e) => error.set(Some(format!("run failed: {}", e.as_string().unwrap_or_else(|| format!("{e:?}"))))),
            }
        });
    };

    let download = move |_| {
        if let Some(bytes) = wasm.get_untracked() {
            compile::download("calc.wasm", &bytes);
        }
    };

    view! {
        <div class="app">
            <header><h1>"cm-blockly \u{2013} Blockly to WebAssembly components"</h1></header>
            <main>
                <div id="blockly"></div>
                <aside>
                    <h2>"WIT (read-only)"</h2>
                    <pre class="wit">{WIT}</pre>
                    <h2>"Build & Run"</h2>
                    <label>"a " <input type="number" prop:value=a on:input=move |ev| a.set(event_target_value(&ev)) /></label>
                    <label>"b " <input type="number" prop:value=b on:input=move |ev| b.set(event_target_value(&ev)) /></label>
                    <div>
                        <button id="run" on:click=run>"Build & Run"</button>
                        <button id="download" on:click=download disabled=move || wasm.get().is_none()>"Download .wasm"</button>
                    </div>
                    <div id="result" class="result">{move || result.get()}</div>
                    <div id="error" class="error">{move || error.get()}</div>
                </aside>
            </main>
        </div>
    }
}

fn parse_arg(s: &str) -> wasm_bindgen::JsValue {
    wasm_bindgen::JsValue::from_f64(s.trim().parse::<f64>().unwrap_or(0.0))
}
