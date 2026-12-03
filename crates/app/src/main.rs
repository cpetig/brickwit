mod compile;
mod js;
mod notebook;
mod project;

use brickwit_core::{Analysis, Cell, FuncInfo, Notebook, Project, Source, SourceKind};
use compile::{Bindings, ResourceState};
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
    /// The analysis as JSON (carries optional M3 keys such as `bindable`).
    analysis_json: RwSignal<Value>,
    /// Import interface id -> bound wasm source name.
    bindings: RwSignal<Bindings>,
    /// Exported resource key -> state type key (`Project.resource_state`).
    resource_state: RwSignal<ResourceState>,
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
    /// Design | Test.
    test_view: RwSignal<bool>,
    /// Notebook cells (the workspace JSON of an injected cell is synced in on change / before runs).
    nb: RwSignal<Vec<Cell>>,
    /// Bumped on every notebook change (stale markers depend on it).
    nb_rev: RwSignal<u64>,
    /// Bumped on every change of the designed project (sources, world, workspaces, bindings).
    design_rev: RwSignal<u64>,
    cell_info: RwSignal<BTreeMap<String, notebook::CellView>>,
    collapsed: RwSignal<std::collections::BTreeSet<String>>,
    nb_busy: RwSignal<bool>,
    nb_error: RwSignal<Option<String>>,
    /// Fingerprint of the designed project the instantiated designed component was built from.
    built_fp: StoredValue<Option<String>>,
    /// (design_rev, fingerprint) cache.
    fp_cache: StoredValue<(u64, String)>,
    toolboxes: StoredValue<BTreeMap<String, String>>,
    /// Live items of a `stream<T>` result (compact text per item; the last ones if there are many).
    stream_items: RwSignal<Vec<String>>,
    /// (status, total item count) of the stream result: running | ended | stopped.
    stream_status: RwSignal<Option<(String, u64)>>,
    /// Items per stub stream, by import key (default `DEFAULT_STUB_ITEMS`).
    stub_counts: RwSignal<BTreeMap<String, u32>>,
}

/// Default number of items of a stub stream (one every 100 ms).
const DEFAULT_STUB_ITEMS: u32 = 3;

impl Ctx {
    fn new() -> Self {
        Ctx {
            sources: RwSignal::new(vec![]),
            world: RwSignal::new(String::new()),
            workspaces: StoredValue::new(BTreeMap::new()),
            shown: StoredValue::new(None),
            analysis: RwSignal::new(None),
            analysis_json: RwSignal::new(Value::Null),
            bindings: RwSignal::new(Bindings::new()),
            resource_state: RwSignal::new(ResourceState::new()),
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
            test_view: RwSignal::new(false),
            nb: RwSignal::new(vec![]),
            nb_rev: RwSignal::new(0),
            design_rev: RwSignal::new(0),
            cell_info: RwSignal::new(BTreeMap::new()),
            collapsed: RwSignal::new(Default::default()),
            nb_busy: RwSignal::new(false),
            nb_error: RwSignal::new(None),
            built_fp: StoredValue::new(None),
            fp_cache: StoredValue::new((u64::MAX, String::new())),
            toolboxes: StoredValue::new(BTreeMap::new()),
            stream_items: RwSignal::new(vec![]),
            stream_status: RwSignal::new(None),
            stub_counts: RwSignal::new(BTreeMap::new()),
        }
    }

    fn snapshot(&self) -> Project {
        Project {
            version: 1,
            sources: self.sources.get_untracked(),
            world: self.world.get_untracked(),
            workspaces: self.workspaces.get_value(),
            bindings: self.bindings.get_untracked(),
            notebook: Notebook {
                cells: self.nb.get_untracked(),
            },
            resource_state: self.resource_state.get_untracked(),
        }
    }

    /// Replace the whole project (open / initial), then re-analyze.
    fn load_project(&self, p: Project, bindings: Bindings) {
        self.bindings.set(bindings);
        self.resource_state.set(p.resource_state);
        self.shown.set_value(None); // the JS workspace must not overwrite the new store
        self.sources.set(p.sources);
        self.world.set(p.world);
        self.workspaces.set_value(p.workspaces);
        self.tab.set(None);
        self.load_notebook(p.notebook.cells);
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
        let v = compile::project_json(&self.snapshot(), &self.bindings.get_untracked());
        compile::storage_save(&v.to_string());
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
                let aj = compile::analysis_json(&a);
                js::set_analysis(&aj.to_string());
                // Drop bindings whose source or interface is gone.
                let srcs = self.sources.get_untracked();
                self.bindings.update(|b| {
                    b.retain(|iface, src| {
                        srcs.iter().any(|s| &s.name == src)
                            && a.imports
                                .iter()
                                .any(|f| f.iface.as_deref() == Some(iface.as_str()))
                    })
                });
                self.analysis_json.set(aj);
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
        self.design_rev.update(|r| *r += 1);
        if self.test_view.get_untracked() {
            self.refresh_notebook();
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
            .map(|e| e.params.iter().map(|p| default_arg(&p.ty)).collect())
            .unwrap_or_default();
        self.run_key.set(key);
        self.run_args.set(defaults);
    }

    /// FuncInfo JSON of the imports that are not bound to a wasm source (bound ones are satisfied by composition).
    fn stub_imports_json(&self) -> String {
        let bound = self.bindings.get_untracked();
        js::set_stream_counts(
            &serde_json::to_string(&self.stub_counts.get_untracked()).unwrap_or_default(),
        );
        self.analysis
            .with_untracked(|a| {
                a.as_ref().map(|a| {
                    let open: Vec<&FuncInfo> = a
                        .imports
                        .iter()
                        .filter(|f| !f.iface.as_ref().is_some_and(|i| bound.contains_key(i)))
                        .collect();
                    serde_json::to_string(&open).unwrap_or_default()
                })
            })
            .unwrap_or_else(|| "[]".into())
    }

    fn run(&self) {
        let ctx = *self;
        ctx.result.set(None);
        ctx.error.set(None);
        ctx.call_log.set(vec![]);
        ctx.stream_items.set(vec![]);
        ctx.stream_status.set(None);
        js::clear_errors();
        ctx.sync_current();
        let key = ctx.run_key.get_untracked();
        let Some(info) = ctx.export_info(&key) else {
            ctx.error.set(Some("no export selected".into()));
            return;
        };
        if info.is_async && !js::async_supported() {
            ctx.error.set(Some(ASYNC_UNSUPPORTED.into()));
            return;
        }
        let bytes = match compile::build(&ctx.snapshot(), &ctx.bindings.get_untracked()) {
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
        let imports = ctx.stub_imports_json();
        let target = serde_json::to_string(&info).unwrap_or_default();
        let args = serde_json::to_string(&ctx.run_args.get_untracked()).unwrap_or_default();
        ctx.busy.set(true);
        // Live items of a stream result arrive through this callback (it must outlive the run).
        let on_update = Closure::<dyn FnMut(String)>::new(move |json: String| {
            if let Ok(u) = serde_json::from_str::<Value>(&json) {
                ctx.show_stream(&u);
            }
        });
        spawn_local(async move {
            let res = js::run_export(
                &bytes,
                &target,
                &args,
                &imports,
                on_update.as_ref().unchecked_ref(),
            )
            .await;
            drop(on_update);
            match res {
                Ok(v) => {
                    let parsed: Value = v
                        .as_string()
                        .and_then(|s| serde_json::from_str(&s).ok())
                        .unwrap_or(Value::Null);
                    let r = parsed["result"].as_str().map(str::to_string);
                    let err = parsed["err"].as_str().map(str::to_string);
                    if parsed["stream"].is_object() {
                        ctx.show_stream(&parsed["stream"]);
                    }
                    ctx.result.set(Some(match (r, err) {
                        (_, Some(e)) => format!("{} returned err: {e}", info.key),
                        (Some(r), _) => format!("{} = {r}", info.key),
                        (None, None) if parsed["stream"].is_object() => format!(
                            "{} = {}",
                            info.key,
                            info.result.as_deref().unwrap_or("stream")
                        ),
                        (None, None) => format!("{} returned (no value)", info.key),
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

    /// Show a stream update `{items, count, status}` from JS (live while the status is `running`).
    fn show_stream(&self, u: &Value) {
        let items = u["items"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        self.stream_items.set(items);
        self.stream_status.set(Some((
            u["status"].as_str().unwrap_or("running").to_string(),
            u["count"].as_u64().unwrap_or(0),
        )));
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
    provide_context(ctx);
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
            ctx.design_rev.update(|r| *r += 1);
            ctx.autosave();
        });
        js::init_workspace(&div, on_change.as_ref().unchecked_ref());
        on_change.forget();
        let (initial, bindings) = compile::storage_load()
            .and_then(|s| compile::project_from_json(&s).ok())
            .filter(|(p, _)| !p.sources.is_empty())
            .unwrap_or_else(|| (project::demo(), project::demo_bindings()));
        ctx.load_project(initial, bindings);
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
        let v = compile::project_json(&ctx.snapshot(), &ctx.bindings.get_untracked());
        if let Ok(s) = serde_json::to_string_pretty(&v) {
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
            match compile::project_from_json(&text) {
                Ok((p, b)) => ctx.load_project(p, b),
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
                let is_async = e.is_async;
                view! {
                    <button class="tab" class:active=active disabled=!e.supported title=title
                        on:click=move |_| ctx.show(Some(key.clone()))>
                        {e.key.clone()}
                        {is_async.then(|| view! { <span class="badge-async" title="async function">"async"</span> })}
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
                    if js::has_resource(&p.ty) {
                        return view! {
                            <div class="param resource-param">
                                <label>{p.name.clone()} <span class="ty">{format!(": {}", p.ty)}</span></label>
                                <span class="res-note">"resource handle: cannot be entered here"</span>
                            </div>
                        }.into_any();
                    }
                    let kind = arg_kind(&p.ty);
                    let value = move || ctx.run_args.with(|v| v.get(i).cloned().unwrap_or_default());
                    let set = move |s: String| ctx.run_args.update(|v| if i < v.len() { v[i] = s });
                    let input = match kind {
                        ArgKind::Bool => view! {
                            <select class="arg" on:change=move |ev| set(event_target_value(&ev))>
                                <option value="false">"false"</option>
                                <option value="true">"true"</option>
                            </select>
                        }.into_any(),
                        ArgKind::Text => view! {
                            <input class="arg" type="text" prop:value=value on:input=move |ev| set(event_target_value(&ev)) />
                        }.into_any(),
                        ArgKind::Json => {
                            let placeholder = js::default_json(&p.ty);
                            view! {
                                <textarea class="arg json" rows="4" placeholder=placeholder prop:value=value
                                    on:input=move |ev| set(event_target_value(&ev))></textarea>
                            }.into_any()
                        }
                    };
                    view! {
                        <div class="param" class:stacked=(kind == ArgKind::Json)>
                            <label>{p.name.clone()} <span class="ty">{format!(": {}", p.ty)}</span></label>
                            {input}
                        </div>
                    }.into_any()
                })
                .collect_view()
        })
    };

    // Exports with a resource-typed parameter cannot be run from this panel (handles only exist at run time).
    let needs_notebook = move || {
        ctx.export_info(&ctx.run_key.get())
            .is_some_and(|e| e.params.iter().any(|p| js::has_resource(&p.ty)))
    };

    // Async exports need WebAssembly JSPI in the browser (see ASYNC_UNSUPPORTED).
    let async_blocked = move || {
        ctx.export_info(&ctx.run_key.get())
            .is_some_and(|e| e.is_async)
            && !js::async_supported()
    };

    // Stub streams: number of items of each unbound import that returns a stream.
    let stub_view = move || {
        let bound = ctx.bindings.get();
        let counts = ctx.stub_counts.get();
        ctx.analysis
            .get()
            .map(|a| a.imports)
            .unwrap_or_default()
            .into_iter()
            .filter(|f| {
                f.result.as_deref().is_some_and(|r| r.contains("stream"))
                    && !f.iface.as_ref().is_some_and(|i| bound.contains_key(i))
            })
            .map(|f| {
                let key = f.key.clone();
                let n = counts.get(&key).copied().unwrap_or(DEFAULT_STUB_ITEMS);
                view! {
                    <div class="binding stub-stream">
                        <label title=key.clone()>{key.clone()}</label>
                        <input class="stub-count" type="number" min="0" prop:value=n.to_string()
                            data-key=key.clone()
                            on:input=move |ev| {
                                let v = event_target_value(&ev).parse::<u32>().unwrap_or(DEFAULT_STUB_ITEMS);
                                ctx.stub_counts.update(|m| { m.insert(key.clone(), v); });
                                ctx.design_rev.update(|r| *r += 1);
                            } />
                        <span class="note">"items, one per 100 ms"</span>
                    </div>
                }
            })
            .collect_view()
    };
    let has_stub_streams = move || {
        let bound = ctx.bindings.get();
        ctx.analysis.get().is_some_and(|a| {
            a.imports.iter().any(|f| {
                f.result.as_deref().is_some_and(|r| r.contains("stream"))
                    && !f.iface.as_ref().is_some_and(|i| bound.contains_key(i))
            })
        })
    };

    // One state type picker per exported resource (`Project.resource_state`).
    let resource_view = move || {
        let aj = ctx.analysis_json.get();
        let chosen = ctx.resource_state.get();
        let types = aj["types"].as_object().cloned().unwrap_or_default();
        let is_value_type = |t: &str| {
            !t.starts_with("borrow<")
                && types
                    .get(t)
                    .is_none_or(|d| d["kind"].as_str() != Some("resource"))
        };
        let candidates: Vec<String> = aj["variable_types"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .filter(|t| is_value_type(t))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        types
            .iter()
            .filter(|(_, d)| d["kind"].as_str() == Some("resource") && d["exported"].as_bool() == Some(true))
            .map(|(key, d)| {
                let name = d["name"].as_str().unwrap_or(key).to_string();
                let cur = chosen
                    .get(key)
                    .cloned()
                    .or_else(|| d["state"].as_str().map(str::to_string));
                let mut options = candidates.clone();
                if let Some(c) = &cur
                    && !options.contains(c)
                {
                    options.push(c.clone());
                }
                let key2 = key.clone();
                view! {
                    <div class="binding resource-state">
                        <label title=key.clone()>{format!("{name} state")}</label>
                        <select class="res-state" data-resource=key.clone() on:change=move |ev| {
                            let v = event_target_value(&ev);
                            ctx.resource_state.update(|m| {
                                if v.is_empty() { m.remove(&key2); } else { m.insert(key2.clone(), v); }
                            });
                            ctx.refresh();
                        }>
                            <option value="" selected=cur.is_none()>"(choose a type)"</option>
                            {options.into_iter().map(|o| {
                                let sel = cur.as_deref() == Some(o.as_str());
                                view! { <option value=o.clone() selected=sel>{o.clone()}</option> }
                            }).collect_view()}
                        </select>
                    </div>
                }
            })
            .collect_view()
    };

    let bindings_view = move || {
        let aj = ctx.analysis_json.get();
        let bound = ctx.bindings.get();
        let mut ifaces: Vec<String> = ctx
            .analysis
            .get()
            .map(|a| a.imports.into_iter().filter_map(|f| f.iface).collect())
            .unwrap_or_default();
        ifaces.sort();
        ifaces.dedup();
        ifaces
            .into_iter()
            .filter(|i| !i.starts_with("wasi:"))
            .map(|iface| {
                let mut options: Vec<String> = aj["bindable"][&iface]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                let cur = bound.get(&iface).cloned();
                if let Some(c) = &cur
                    && !options.contains(c)
                {
                    options.push(c.clone());
                }
                let iface2 = iface.clone();
                view! {
                    <div class="binding">
                        <label>{iface.clone()}</label>
                        <select class="bind" data-iface=iface.clone() on:change=move |ev| {
                            let v = event_target_value(&ev);
                            ctx.bindings.update(|b| {
                                if v.is_empty() { b.remove(&iface2); } else { b.insert(iface2.clone(), v); }
                            });
                            ctx.design_rev.update(|r| *r += 1);
                            ctx.autosave();
                        }>
                            <option value="" selected=cur.is_none()>"stub"</option>
                            {options.into_iter().map(|o| {
                                let sel = cur.as_deref() == Some(o.as_str());
                                view! { <option value=o.clone() selected=sel>{o.clone()}</option> }
                            }).collect_view()}
                        </select>
                    </div>
                }
            })
            .collect_view()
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
                <button id="view-design" class="viewswitch" class:active=move || !ctx.test_view.get()
                    on:click=move |_| ctx.set_view(false)>"Design"</button>
                <button id="view-test" class="viewswitch" class:active=move || ctx.test_view.get()
                    on:click=move |_| ctx.set_view(true)>"Test"</button>
                <span class="spacer"></span>
                <button id="save-project" on:click=save_project>"Save project"</button>
                <button id="open-project" on:click=open_project>"Open project"</button>
            </header>
            <notebook::Notebook />
            <main class:hidden=move || ctx.test_view.get()>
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
                    <h2>"Import bindings"</h2>
                    <div id="bindings">{bindings_view}</div>
                    <div id="resource-states" class:hidden=move || ctx.analysis_json.get()["types"].as_object()
                        .is_none_or(|t| !t.values().any(|d| d["kind"] == "resource" && d["exported"] == true))>
                        <h2>"Resource state types"</h2>
                        {resource_view}
                    </div>
                    <div id="stub-streams" class:hidden=move || !has_stub_streams()>
                        <h2>"Stub streams"</h2>
                        {stub_view}
                    </div>
                    <h2>"Run"</h2>
                    <select id="run-export" on:change=move |ev| ctx.set_run_key(event_target_value(&ev))>{export_options}</select>
                    <div id="run-params">{run_inputs}</div>
                    <div>
                        <button id="run" on:click=move |_| ctx.run() disabled=move || ctx.busy.get() || needs_notebook() || async_blocked()>"Build & Run"</button>
                        <button id="stop" on:click=move |_| js::stop_run()
                            class:hidden=move || ctx.stream_status.get().is_none_or(|(s, _)| s != "running")>"Stop"</button>
                        <button id="download" on:click=download_wasm disabled=move || ctx.wasm.get().is_none()>"Download .wasm"</button>
                    </div>
                    <div id="run-note" class="note" class:hidden=move || !needs_notebook()>
                        "This export takes a resource handle, which cannot be typed in. Run it from the Test notebook: create the resource there and pass it on."
                    </div>
                    <div id="async-note" class="note" class:hidden=move || !async_blocked()>{ASYNC_UNSUPPORTED}</div>
                    <div id="result" class="result">{move || ctx.result.get()}</div>
                    <div id="stream" class="stream" class:hidden=move || ctx.stream_status.get().is_none()>
                        <div id="stream-status" class="note">{move || ctx.stream_status.get().map(|(s, n)| {
                            let shown = ctx.stream_items.with(Vec::len) as u64;
                            let tail = if n > shown { format!(" (showing the last {shown})") } else { String::new() };
                            format!("stream {s}: {n} item{}{tail}", if n == 1 { "" } else { "s" })
                        })}</div>
                        <ol id="stream-items" start=move || (ctx.stream_status.get().map_or(0, |(_, n)| n).saturating_sub(ctx.stream_items.with(Vec::len) as u64) + 1).to_string()>
                            {move || ctx.stream_items.get().into_iter().map(|l| view! { <li>{l}</li> }).collect_view()}
                        </ol>
                    </div>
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

/// Shown when an async export cannot run in this browser (jco needs WebAssembly JSPI for the component-model async ABI).
const ASYNC_UNSUPPORTED: &str = "This is an async export: it runs outside the browser only (e.g. wasmtime with component-model-async). \
This browser lacks WebAssembly JSPI, which jco needs to run async components in the page (Chrome 137+ works). \
Build, analysis and download still work.";

#[derive(Clone, Copy, PartialEq)]
enum ArgKind {
    Bool,
    /// Entered as plain text (numbers, strings, chars).
    Text,
    /// Entered as JSON in jco value conventions.
    Json,
}

fn arg_kind(ty: &str) -> ArgKind {
    match ty {
        "bool" => ArgKind::Bool,
        "s8" | "s16" | "s32" | "s64" | "u8" | "u16" | "u32" | "u64" | "f32" | "f64" | "char"
        | "string" => ArgKind::Text,
        _ => ArgKind::Json,
    }
}

/// Initial text of a run-panel input (JSON inputs start empty and show the default as placeholder).
fn default_arg(ty: &str) -> String {
    match arg_kind(ty) {
        ArgKind::Bool => "false".into(),
        ArgKind::Text if ty != "string" && ty != "char" => "0".into(),
        _ => String::new(),
    }
}
