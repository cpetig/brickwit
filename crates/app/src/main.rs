mod compile;
mod js;
mod project;

use brickwit_core::{Analysis, FuncInfo, Project, Source, SourceKind};
use leptos::{mount::mount_to_body, prelude::*, task::spawn_local};
use serde_json::Value;
use std::collections::BTreeMap;
use wasm_bindgen::{JsCast, closure::Closure};

fn main() {
    console_error_panic_hook::set_once();
    mount_to_body(App);
}

/// Source being added or edited in the dialog.
#[derive(Clone)]
struct Editing {
    index: Option<usize>,
    name: String,
    text: String,
}

/// All app state; every field is a `Copy` handle, so the struct is `Copy` too.
#[derive(Clone, Copy)]
struct Ctx {
    sources: RwSignal<Vec<Source>>,
    world: RwSignal<String>,
    /// Blockly workspace JSON per export key (the JS workspace holds the one for `shown`).
    workspaces: StoredValue<BTreeMap<String, Value>>,
    shown: StoredValue<Option<String>>,
    analysis: RwSignal<Option<Analysis>>,
    analysis_error: RwSignal<Option<String>>,
    tab: RwSignal<Option<String>>,
    editing: RwSignal<Option<Editing>>,
    run_key: RwSignal<String>,
    run_args: RwSignal<Vec<String>>,
    result: RwSignal<Option<String>>,
    call_log: RwSignal<Vec<String>>,
    error: RwSignal<Option<String>>,
    wasm: RwSignal<Option<Vec<u8>>>,
    busy: RwSignal<bool>,
}

impl Ctx {
    fn new() -> Self {
        Ctx {
            sources: RwSignal::new(vec![]),
            world: RwSignal::new(String::new()),
            workspaces: StoredValue::new(BTreeMap::new()),
            shown: StoredValue::new(None),
            analysis: RwSignal::new(None),
            analysis_error: RwSignal::new(None),
            tab: RwSignal::new(None),
            editing: RwSignal::new(None),
            run_key: RwSignal::new(String::new()),
            run_args: RwSignal::new(vec![]),
            result: RwSignal::new(None),
            call_log: RwSignal::new(vec![]),
            error: RwSignal::new(None),
            wasm: RwSignal::new(None),
            busy: RwSignal::new(false),
        }
    }

    fn snapshot(&self) -> Project {
        Project {
            version: 1,
            sources: self.sources.get_untracked(),
            world: self.world.get_untracked(),
            workspaces: self.workspaces.get_value(),
        }
    }

    /// Replace the whole project (open / initial), then re-analyze.
    fn load_project(&self, p: Project) {
        self.shown.set_value(None); // the JS workspace must not overwrite the new store
        self.sources.set(p.sources);
        self.world.set(p.world);
        self.workspaces.set_value(p.workspaces);
        self.tab.set(None);
        self.refresh();
    }

    /// Store the JS workspace content under the key it is showing.
    fn sync_current(&self) {
        if let Some(k) = self.shown.get_value()
            && let Ok(v) = serde_json::from_str::<Value>(&js::save_workspace())
        {
            self.workspaces.update_value(|m| {
                m.insert(k, v);
            });
        }
    }

    fn autosave(&self) {
        if let Ok(s) = serde_json::to_string(&self.snapshot()) {
            compile::storage_save(&s);
        }
    }

    /// Re-run analysis after a source/world change; rebuild toolbox, signatures, workspaces.
    fn refresh(&self) {
        self.sync_current();
        match compile::analyze(&self.snapshot()) {
            Ok(a) => {
                self.analysis_error.set(None);
                if let Some(w) = &a.world
                    && *w != self.world.get_untracked()
                {
                    self.world.set(w.clone());
                }
                js::set_signatures(
                    &serde_json::to_string(&a.imports).unwrap_or_else(|_| "[]".into()),
                );
                js::set_toolbox(&a.toolbox.to_string());
                self.workspaces.update_value(|m| {
                    for e in a.exports.iter().filter(|e| e.supported) {
                        m.entry(e.key.clone())
                            .or_insert_with(|| project::empty_workspace(&e.key));
                    }
                });
                let cur = self.tab.get_untracked();
                let next = cur
                    .filter(|k| a.exports.iter().any(|e| e.supported && &e.key == k))
                    .or_else(|| {
                        a.exports
                            .iter()
                            .find(|e| e.supported)
                            .map(|e| e.key.clone())
                    });
                self.analysis.set(Some(a));
                self.show(next);
            }
            Err(e) => self.analysis_error.set(Some(e.message)),
        }
        self.autosave();
    }

    fn export_info(&self, key: &str) -> Option<FuncInfo> {
        self.analysis.with_untracked(|a| {
            a.as_ref()
                .and_then(|a| a.exports.iter().find(|e| e.key == key).cloned())
        })
    }

    /// Show the workspace of export `key` (or an empty workspace) in the JS editor.
    fn show(&self, key: Option<String>) {
        self.sync_current();
        let info = key.as_deref().and_then(|k| self.export_info(k));
        match (&key, &info) {
            (Some(k), Some(info)) => {
                js::set_current_export(&serde_json::to_string(info).unwrap_or_default());
                let state = self
                    .workspaces
                    .with_value(|m| m.get(k).map(|v| v.to_string()))
                    .unwrap_or_else(|| project::empty_workspace(k).to_string());
                let err = js::load_workspace(&state);
                if !err.is_empty() {
                    self.error
                        .set(Some(format!("cannot load workspace {k}: {err}")));
                }
                self.shown.set_value(Some(k.clone()));
            }
            _ => {
                js::set_current_export("");
                js::load_workspace("{}");
                self.shown.set_value(None);
            }
        }
        self.tab.set(key.clone());
        if let Some(k) = key {
            self.set_run_key(k);
        }
    }

    fn set_run_key(&self, key: String) {
        let defaults = self
            .export_info(&key)
            .map(|e| {
                e.params
                    .iter()
                    .map(|p| {
                        if p.ty == "bool" {
                            "false".to_string()
                        } else {
                            "0".to_string()
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.run_key.set(key);
        self.run_args.set(defaults);
    }

    fn run(&self) {
        let ctx = *self;
        ctx.result.set(None);
        ctx.error.set(None);
        ctx.call_log.set(vec![]);
        js::clear_errors();
        ctx.sync_current();
        let key = ctx.run_key.get_untracked();
        let Some(info) = ctx.export_info(&key) else {
            ctx.error.set(Some("no export selected".into()));
            return;
        };
        let bytes = match compile::compile_project(&ctx.snapshot()) {
            Ok(b) => b,
            Err(e) => {
                if let Some(id) = &e.block_id {
                    // The failing block may live in another tab.
                    let owner = ctx.workspaces.with_value(|m| {
                        m.iter()
                            .find(|(_, v)| v.to_string().contains(&format!("\"id\":\"{id}\"")))
                            .map(|(k, _)| k.clone())
                    });
                    if let Some(k) = owner
                        && ctx.tab.get_untracked().as_deref() != Some(&k)
                    {
                        ctx.show(Some(k));
                    }
                    js::highlight_error(id, &e.message);
                }
                ctx.error.set(Some(e.message));
                return;
            }
        };
        ctx.wasm.set(Some(bytes.clone()));
        let imports = ctx
            .analysis
            .with_untracked(|a| {
                a.as_ref()
                    .map(|a| serde_json::to_string(&a.imports).unwrap_or_default())
            })
            .unwrap_or_else(|| "[]".into());
        let target = serde_json::to_string(&info).unwrap_or_default();
        let args = serde_json::to_string(&ctx.run_args.get_untracked()).unwrap_or_default();
        ctx.busy.set(true);
        spawn_local(async move {
            match js::run_export(&bytes, &target, &args, &imports).await {
                Ok(v) => {
                    let parsed: Value = v
                        .as_string()
                        .and_then(|s| serde_json::from_str(&s).ok())
                        .unwrap_or(Value::Null);
                    let r = parsed["result"].as_str().map(str::to_string);
                    ctx.result.set(Some(match r {
                        Some(r) => format!("{} = {r}", info.key),
                        None => format!("{} returned (no value)", info.key),
                    }));
                    let log = parsed["log"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    ctx.call_log.set(log);
                }
                Err(e) => {
                    let msg = e
                        .as_string()
                        .or_else(|| {
                            js_sys::Reflect::get(&e, &"message".into())
                                .ok()
                                .and_then(|m| m.as_string())
                        })
                        .unwrap_or_else(|| format!("{e:?}"));
                    ctx.error.set(Some(format!("run failed: {msg}")));
                }
            }
            ctx.busy.set(false);
        });
    }

    fn add_source(&self, s: Source) {
        self.sources
            .update(|v| match v.iter().position(|x| x.name == s.name) {
                Some(i) => v[i] = s,
                None => v.push(s),
            });
        self.refresh();
    }
}

#[component]
fn App() -> impl IntoView {
    let ctx = Ctx::new();
    let started = std::cell::Cell::new(false);

    // Create the workspace once the container div is in the DOM, then load the project.
    Effect::new(move |_| {
        if started.replace(true) {
            return;
        }
        let Some(div) = document().get_element_by_id("blockly") else {
            return;
        };
        let on_change = Closure::<dyn FnMut()>::new(move || {
            ctx.sync_current();
            ctx.autosave();
        });
        js::init_workspace(&div, on_change.as_ref().unchecked_ref());
        on_change.forget();
        let initial = compile::storage_load()
            .and_then(|s| serde_json::from_str::<Project>(&s).ok())
            .filter(|p| !p.sources.is_empty())
            .unwrap_or_else(project::demo);
        ctx.load_project(initial);
    });

    let upload_source = move |_| {
        spawn_local(async move {
            let f = js::pick_file(".wit,.wasm").await;
            if f.is_null() {
                return;
            }
            let get = |k: &str| {
                js_sys::Reflect::get(&f, &k.into())
                    .ok()
                    .and_then(|v| v.as_string())
                    .unwrap_or_default()
            };
            let name = get("name");
            let source = if name.ends_with(".wasm") {
                Source {
                    name,
                    kind: SourceKind::Wasm {
                        base64: get("base64"),
                    },
                }
            } else {
                Source {
                    name,
                    kind: SourceKind::Wit { text: get("text") },
                }
            };
            ctx.add_source(source);
        });
    };
    let save_project = move |_| {
        ctx.sync_current();
        if let Ok(s) = serde_json::to_string_pretty(&ctx.snapshot()) {
            compile::download("project.json", "application/json", s.as_bytes());
        }
    };
    let open_project = move |_| {
        spawn_local(async move {
            let f = js::pick_file(".json").await;
            if f.is_null() {
                return;
            }
            let text = js_sys::Reflect::get(&f, &"text".into())
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_default();
            match serde_json::from_str::<Project>(&text) {
                Ok(p) => ctx.load_project(p),
                Err(e) => ctx.error.set(Some(format!("cannot open project: {e}"))),
            }
        });
    };
    let download_wasm = move |_| {
        if let Some(bytes) = ctx.wasm.get_untracked() {
            compile::download("component.wasm", "application/wasm", &bytes);
        }
    };
    let new_source = move |_| {
        ctx.editing.set(Some(Editing {
            index: None,
            name: "new.wit".into(),
            text: String::new(),
        }))
    };

    let source_list = move || {
        ctx.sources
            .get()
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                let is_wit = matches!(s.kind, SourceKind::Wit { .. });
                let name = s.name.clone();
                let edit_src = s.clone();
                view! {
                    <li>
                        <span class="srcname">{name}</span>
                        {is_wit.then(|| view! {
                            <button class="edit" on:click=move |_| {
                                if let SourceKind::Wit { text } = &edit_src.kind {
                                    ctx.editing.set(Some(Editing { index: Some(i), name: edit_src.name.clone(), text: text.clone() }));
                                }
                            }>"edit"</button>
                        })}
                        <button class="remove" on:click=move |_| {
                            ctx.sources.update(|v| { v.remove(i); });
                            ctx.refresh();
                        }>"remove"</button>
                    </li>
                }
            })
            .collect_view()
    };

    let editor = move || {
        ctx.editing.get().map(|ed| {
            let name = RwSignal::new(ed.name.clone());
            let text = RwSignal::new(ed.text.clone());
            let index = ed.index;
            view! {
                <div class="editor">
                    <input id="src-name" type="text" prop:value=name on:input=move |ev| name.set(event_target_value(&ev)) />
                    <textarea id="src-text" rows="12" placeholder="package ns:name; ..." prop:value=text on:input=move |ev| text.set(event_target_value(&ev))></textarea>
                    <button id="src-save" on:click=move |_| {
                        let s = Source { name: name.get_untracked(), kind: SourceKind::Wit { text: text.get_untracked() } };
                        match index {
                            Some(i) => { ctx.sources.update(|v| v[i] = s); ctx.refresh(); }
                            None => ctx.add_source(s),
                        }
                        ctx.editing.set(None);
                    }>"Save"</button>
                    <button on:click=move |_| ctx.editing.set(None)>"Cancel"</button>
                </div>
            }
        })
    };

    let world_select = move || {
        let a = ctx.analysis.get();
        let cur = a.as_ref().and_then(|a| a.world.clone());
        let worlds = a.map(|a| a.worlds).unwrap_or_default();
        view! {
            <select id="world" on:change=move |ev| {
                ctx.world.set(event_target_value(&ev));
                ctx.refresh();
            }>
                {cur.is_none().then(|| view! { <option value="" selected=true>"(choose a world)"</option> })}
                {worlds.into_iter().map(|w| {
                    let sel = cur.as_deref() == Some(w.as_str());
                    view! { <option value=w.clone() selected=sel>{w.clone()}</option> }
                }).collect_view()}
            </select>
        }
    };

    let wit_view = move || {
        ctx.analysis.get().map(|a| {
            let w = a.world.clone().unwrap_or_default();
            let pkg = w.split('/').next().unwrap_or("").to_string();
            a.wit_text
                .get(&pkg)
                .cloned()
                .or_else(|| {
                    a.wit_text
                        .iter()
                        .find(|(k, _)| pkg.starts_with(k.as_str()))
                        .map(|(_, v)| v.clone())
                })
                .unwrap_or_default()
        })
    };

    let tabs = move || {
        let cur = ctx.tab.get();
        ctx.analysis
            .get()
            .map(|a| a.exports)
            .unwrap_or_default()
            .into_iter()
            .map(|e| {
                let key = e.key.clone();
                let active = cur.as_deref() == Some(e.key.as_str());
                let title = e
                    .unsupported_reason
                    .clone()
                    .unwrap_or_else(|| e.docs.clone());
                view! {
                    <button class="tab" class:active=active disabled=!e.supported title=title
                        on:click=move |_| ctx.show(Some(key.clone()))>
                        {e.key.clone()}
                    </button>
                }
            })
            .collect_view()
    };

    let run_inputs = move || {
        let key = ctx.run_key.get();
        let info = ctx.export_info(&key);
        info.map(|e| {
            e.params
                .into_iter()
                .enumerate()
                .map(|(i, p)| {
                    let is_bool = p.ty == "bool";
                    view! {
                        <div class="param">
                            <label>{p.name.clone()} <span class="ty">{format!(": {}", p.ty)}</span></label>
                            {if is_bool {
                                view! {
                                    <select class="arg" on:change=move |ev| ctx.run_args.update(|v| v[i] = event_target_value(&ev))>
                                        <option value="false">"false"</option>
                                        <option value="true">"true"</option>
                                    </select>
                                }.into_any()
                            } else {
                                view! {
                                    <input class="arg" type="text" prop:value=move || ctx.run_args.with(|v| v.get(i).cloned().unwrap_or_default())
                                        on:input=move |ev| ctx.run_args.update(|v| if i < v.len() { v[i] = event_target_value(&ev) }) />
                                }.into_any()
                            }}
                        </div>
                    }
                })
                .collect_view()
        })
    };

    let export_options = move || {
        let key = ctx.run_key.get();
        ctx.analysis
            .get()
            .map(|a| a.exports)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| e.supported)
            .map(|e| {
                let sel = e.key == key;
                view! { <option value=e.key.clone() selected=sel>{e.key.clone()}</option> }
            })
            .collect_view()
    };

    view! {
        <div class="app">
            <header>
                <h1>"brickwit \u{2013} Blockly to WebAssembly components"</h1>
                <span class="spacer"></span>
                <button id="save-project" on:click=save_project>"Save project"</button>
                <button id="open-project" on:click=open_project>"Open project"</button>
            </header>
            <main>
                <aside class="left">
                    <h2>"Sources"</h2>
                    <ul id="sources">{source_list}</ul>
                    <button id="add-source" on:click=new_source>"Paste WIT..."</button>
                    <button id="upload-source" on:click=upload_source>"Upload .wit/.wasm"</button>
                    {editor}
                    <div class="error" id="analysis-error">{move || ctx.analysis_error.get()}</div>
                    <h2>"World"</h2>
                    {world_select}
                    <h2>"WIT (read-only)"</h2>
                    <pre class="wit" id="wit-view">{wit_view}</pre>
                </aside>
                <section class="center">
                    <div id="tabs">{tabs}</div>
                    <div id="blockly"></div>
                </section>
                <aside class="right">
                    <h2>"Run"</h2>
                    <select id="run-export" on:change=move |ev| ctx.set_run_key(event_target_value(&ev))>{export_options}</select>
                    <div id="run-params">{run_inputs}</div>
                    <div>
                        <button id="run" on:click=move |_| ctx.run() disabled=move || ctx.busy.get()>"Build & Run"</button>
                        <button id="download" on:click=download_wasm disabled=move || ctx.wasm.get().is_none()>"Download .wasm"</button>
                    </div>
                    <div id="result" class="result">{move || ctx.result.get()}</div>
                    <div id="error" class="error">{move || ctx.error.get()}</div>
                    <h2>"Import call log"</h2>
                    <ol id="calllog">
                        {move || ctx.call_log.get().into_iter().map(|l| view! { <li>{l}</li> }).collect_view()}
                    </ol>
                </aside>
            </main>
        </div>
    }
}
