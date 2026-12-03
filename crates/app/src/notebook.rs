//! The Test view: a notebook of markdown and code cells (see docs/m4-spec.md).
//!
//! State lives in `Ctx::nb` (the cells as stored in `Project.notebook`). Each code cell has a lazily injected
//! Blockly workspace (js/src/cmb.js `cellInject`). Running a cell compiles it with core (`compile_cell`),
//! instantiates the designed component once per build and passes its exports to the cell component
//! (js/src/notebook.js); the output (JSON value, type key, status, timestamp, fingerprint) is stored in the cell.
use crate::{Ctx, compile, js};
use brickwit_core::Cell;
use leptos::{html, prelude::*, task::spawn_local};
use serde_json::{Value, json};
use wasm_bindgen::{JsCast, closure::Closure};

/// What the UI shows about a code cell besides its stored data (`analyze_cell`).
#[derive(Clone, Default)]
pub struct CellView {
    pub result_type: String,
    pub wit: String,
    pub error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    NotRun,
    Fresh,
    Stale,
}

fn is_code(c: &Cell) -> bool {
    matches!(c, Cell::Code { .. })
}

fn output_of(c: &Cell) -> Option<&Value> {
    match c {
        Cell::Code { output, .. } => output.as_ref(),
        _ => None,
    }
}

fn out_str<'a>(o: &'a Value, k: &str) -> &'a str {
    o.get(k).and_then(Value::as_str).unwrap_or("")
}

/// Names of the cells a workspace references (`cm_cell_ref` blocks).
fn scan_refs(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            if m.get("type").and_then(Value::as_str) == Some("cm_cell_ref")
                && let Some(n) = m
                    .get("extraState")
                    .and_then(|e| e.get("cell"))
                    .and_then(Value::as_str)
            {
                out.push(n.to_string());
            }
            m.values().for_each(|x| scan_refs(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| scan_refs(x, out)),
        _ => {}
    }
}

fn has_type(v: &Value, ty: &str) -> bool {
    match v {
        Value::Object(m) => {
            m.get("type").and_then(Value::as_str) == Some(ty) || m.values().any(|x| has_type(x, ty))
        }
        Value::Array(a) => a.iter().any(|x| has_type(x, ty)),
        _ => false,
    }
}

/// Replace `extraState.cell == old` by `new` in a workspace; true if anything changed.
fn rename_refs(v: &mut Value, old: &str, new: &str) -> bool {
    let mut changed = false;
    match v {
        Value::Object(m) => {
            if m.get("type").and_then(Value::as_str) == Some("cm_cell_ref")
                && let Some(c) = m.get_mut("extraState").and_then(|e| e.get_mut("cell"))
                && c.as_str() == Some(old)
            {
                *c = json!(new);
                changed = true;
            }
            for x in m.values_mut() {
                changed |= rename_refs(x, old, new);
            }
        }
        Value::Array(a) => {
            for x in a {
                changed |= rename_refs(x, old, new);
            }
        }
        _ => {}
    }
    changed
}

/// A referenceable cell name: kebab-case WIT label (or empty = unnamed).
fn valid_name(n: &str) -> bool {
    n.is_empty()
        || (n.split('-').all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                && !p.starts_with(|c: char| c.is_ascii_digit())
        }))
}

fn error_message(e: &wasm_bindgen::JsValue) -> String {
    e.as_string()
        .or_else(|| {
            js_sys::Reflect::get(e, &"message".into())
                .ok()
                .and_then(|m| m.as_string())
        })
        .unwrap_or_else(|| format!("{e:?}"))
}

impl Ctx {
    pub fn set_view(&self, test: bool) {
        if test {
            self.sync_current();
            self.refresh_notebook();
        }
        self.test_view.set(test);
    }

    pub fn load_notebook(&self, cells: Vec<Cell>) {
        for c in self.nb.get_untracked() {
            js::cell_dispose(c.id());
        }
        self.toolboxes.set_value(Default::default());
        self.cell_info.set(Default::default());
        self.nb.set(cells);
        self.built_fp.set_value(None);
        self.nb_rev.update(|r| *r += 1);
    }

    fn nb_changed(&self) {
        self.nb_rev.update(|r| *r += 1);
        self.autosave();
    }

    fn new_id(&self) -> String {
        let nb = self.nb.get_untracked();
        (1..)
            .map(|i| format!("c{i}"))
            .find(|id| !nb.iter().any(|c| c.id() == id))
            .unwrap_or_default()
    }

    /// Pull the workspace JSON of every injected cell workspace into `nb` (no notification).
    pub fn sync_cells(&self) {
        let ids: Vec<String> = self
            .nb
            .get_untracked()
            .iter()
            .filter(|c| is_code(c))
            .map(|c| c.id().to_string())
            .collect();
        for id in ids {
            self.sync_cell(&id);
        }
    }

    fn sync_cell(&self, id: &str) {
        let Ok(v) = serde_json::from_str::<Value>(&js::cell_save(id)) else {
            return;
        };
        self.nb.update_untracked(|cells| {
            for c in cells {
                if let Cell::Code {
                    id: i, workspace, ..
                } = c
                    && i == id
                {
                    *workspace = v.clone();
                }
            }
        });
    }

    fn add_cell(&self, code: bool) {
        let id = self.new_id();
        let cell = if code {
            Cell::Code {
                id,
                name: String::new(),
                workspace: serde_json::from_str(&js::empty_cell_workspace()).unwrap_or(Value::Null),
                output: None,
            }
        } else {
            Cell::Markdown {
                id,
                text: String::new(),
            }
        };
        self.sync_cells();
        self.nb.update(|v| v.push(cell));
        self.refresh_notebook();
        self.nb_changed();
    }

    fn move_cell(&self, id: &str, delta: isize) {
        self.sync_cells();
        self.nb.update(|v| {
            if let Some(i) = v.iter().position(|c| c.id() == id) {
                let j = i as isize + delta;
                if j >= 0 && (j as usize) < v.len() {
                    v.swap(i, j as usize);
                }
            }
        });
        self.refresh_notebook();
        self.nb_changed();
    }

    fn delete_cell(&self, id: &str) {
        self.sync_cells();
        js::cell_dispose(id);
        self.nb.update(|v| v.retain(|c| c.id() != id));
        self.refresh_notebook();
        self.nb_changed();
    }

    fn set_text(&self, id: &str, new: String) {
        self.nb.update(|v| {
            for c in v {
                if let Cell::Markdown { id: i, text } = c
                    && i == id
                {
                    *text = new.clone();
                }
            }
        });
        self.nb_changed();
    }

    /// Rename a code cell (references in other cells follow). False if the name is not acceptable.
    fn rename_cell(&self, id: &str, new: String) -> bool {
        self.sync_cells();
        let cells = self.nb.get_untracked();
        let old = cells.iter().find_map(|c| match c {
            Cell::Code { id: i, name, .. } if i == id => Some(name.clone()),
            _ => None,
        });
        let Some(old) = old else { return false };
        if old == new {
            return true;
        }
        let taken = cells
            .iter()
            .any(|c| matches!(c, Cell::Code { id: i, name, .. } if i != id && *name == new && !new.is_empty()));
        if !valid_name(&new) || taken {
            self.nb_error.set(Some(format!(
                "invalid cell name '{new}': use lowercase letters, digits and '-' (starting with a letter), unique in the notebook"
            )));
            return false;
        }
        self.nb_error.set(None);
        let mut reload = vec![];
        self.nb.update(|v| {
            for c in v {
                if let Cell::Code {
                    id: i,
                    name,
                    workspace,
                    ..
                } = c
                {
                    if i == id {
                        *name = new.clone();
                    } else if !old.is_empty() && rename_refs(workspace, &old, &new) {
                        reload.push((i.clone(), workspace.to_string()));
                    }
                }
            }
        });
        for (i, ws) in reload {
            js::cell_load(&i, &ws);
        }
        self.refresh_notebook();
        self.nb_changed();
        true
    }

    fn clear_outputs(&self) {
        self.nb.update(|v| {
            for c in v {
                if let Cell::Code { output, .. } = c {
                    *output = None;
                }
            }
        });
        self.nb_changed();
    }

    fn set_output(&self, id: &str, new: Value) {
        self.nb.update(|v| {
            for c in v {
                if let Cell::Code { id: i, output, .. } = c
                    && i == id
                {
                    *output = Some(new.clone());
                }
            }
        });
        self.nb_changed();
    }

    /// Re-run `analyze_cell` for every code cell: result types, toolboxes.
    pub fn refresh_notebook(&self) {
        self.sync_cells();
        let snap = self.snapshot();
        let mut infos = std::collections::BTreeMap::new();
        for c in &snap.notebook.cells {
            let Cell::Code { id, .. } = c else { continue };
            match compile::analyze_cell(&snap, id) {
                Ok(a) => {
                    let tb = a.toolbox.to_string();
                    if self.toolboxes.with_value(|m| m.get(id) != Some(&tb)) {
                        js::cell_set_toolbox(id, &tb);
                        self.toolboxes.update_value(|m| {
                            m.insert(id.clone(), tb);
                        });
                    }
                    infos.insert(
                        id.clone(),
                        CellView {
                            result_type: a.result_type,
                            wit: a.wit,
                            error: None,
                        },
                    );
                }
                Err(e) => {
                    infos.insert(
                        id.clone(),
                        CellView {
                            error: Some(e.message),
                            ..Default::default()
                        },
                    );
                }
            }
        }
        self.cell_info.set(infos);
    }

    fn design_fp(&self) -> String {
        let rev = self.design_rev.get_untracked();
        let (r, fp) = self.fp_cache.get_value();
        if r == rev {
            return fp;
        }
        let v = json!([
            self.sources.get_untracked(),
            self.world.get_untracked(),
            self.workspaces.get_value(),
            self.bindings.get_untracked(),
            self.resource_state.get_untracked(),
            self.stub_counts.get_untracked()
        ]);
        let fp = compile::fingerprint(&v.to_string());
        self.fp_cache.set_value((rev, fp.clone()));
        fp
    }

    /// Fingerprint of a cell's inputs: designed project, its own workspace, the outputs of referenced cells.
    fn cell_fp(&self, cells: &[Cell], id: &str) -> String {
        let design = self.design_fp();
        let Some(Cell::Code { workspace, .. }) = cells.iter().find(|c| c.id() == id) else {
            return String::new();
        };
        let mut refs = vec![];
        scan_refs(workspace, &mut refs);
        let ref_fps: Vec<String> = refs
            .iter()
            .map(|r| {
                cells
                    .iter()
                    .find_map(|c| match c {
                        Cell::Code { name, output, .. } if name == r => Some(
                            output
                                .as_ref()
                                .map(|o| out_str(o, "fp").to_string())
                                .unwrap_or_default(),
                        ),
                        _ => None,
                    })
                    .unwrap_or_default()
            })
            .collect();
        let workspace = without_positions(workspace);
        compile::fingerprint(&format!("{design}|{workspace}|{}", ref_fps.join(",")))
    }

    fn status_in(&self, cells: &[Cell], id: &str, depth: usize) -> Status {
        let Some(Cell::Code {
            workspace, output, ..
        }) = cells.iter().find(|c| c.id() == id)
        else {
            return Status::NotRun;
        };
        let Some(o) = output else {
            return Status::NotRun;
        };
        if out_str(o, "fp") != self.cell_fp(cells, id) {
            return Status::Stale;
        }
        if depth < 32 {
            let mut refs = vec![];
            scan_refs(workspace, &mut refs);
            for r in refs {
                let rid = cells.iter().find_map(|c| match c {
                    Cell::Code { id, name, .. } if *name == r => Some(id.clone()),
                    _ => None,
                });
                if let Some(rid) = rid
                    && self.status_in(cells, &rid, depth + 1) != Status::Fresh
                {
                    return Status::Stale;
                }
            }
        }
        Status::Fresh
    }

    fn status(&self, id: &str) -> Status {
        self.nb_rev.track();
        self.design_rev.track();
        self.nb.with(|cells| self.status_in(cells, id, 0))
    }

    /// Run the given cells (ids; non-code cells are skipped) in order.
    pub async fn run_cells(self, ids: Vec<String>) {
        if self.nb_busy.get_untracked() {
            return;
        }
        self.nb_busy.set(true);
        self.nb_error.set(None);
        self.sync_cells();
        self.refresh_notebook();
        if let Err(msg) = self.prepare_designed().await {
            self.nb_error.set(Some(msg));
        } else {
            for id in ids {
                self.run_cell(&id).await;
            }
        }
        self.nb_busy.set(false);
    }

    async fn prepare_designed(&self) -> Result<(), String> {
        let fp = self.design_fp();
        if self.built_fp.get_value().as_deref() == Some(fp.as_str()) {
            return Ok(());
        }
        let bytes = compile::build(&self.snapshot(), &self.bindings.get_untracked())
            .map_err(|e| format!("the designed component does not build: {}", e.message))?;
        js::nb_prepare(&bytes, &self.stub_imports_json(), &fp)
            .await
            .map_err(|e| {
                format!(
                    "cannot instantiate the designed component: {}",
                    error_message(&e)
                )
            })?;
        self.built_fp.set_value(Some(fp));
        Ok(())
    }

    fn fail(&self, id: &str, fp: String, message: String) {
        self.set_output(
            id,
            json!({"status": "error", "type": "", "value": null, "message": message, "asserts": [],
                   "log": [], "ts": js_sys::Date::now(), "ms": 0, "fp": fp}),
        );
    }

    async fn run_cell(&self, id: &str) {
        let snap = self.snapshot();
        if !snap
            .notebook
            .cells
            .iter()
            .any(|c| c.id() == id && is_code(c))
        {
            return;
        }
        js::cell_clear_errors(id);
        let fp = self.cell_fp(&snap.notebook.cells, id);
        let failure = |e: compile::Failure| {
            if let Some(b) = &e.block_id {
                js::cell_highlight(id, b, &e.message);
            }
            self.fail(id, fp.clone(), e.message);
        };
        let info = match compile::analyze_cell(&snap, id) {
            Ok(i) => i,
            Err(e) => return failure(e),
        };
        let bytes = match compile::compile_cell(&snap, id) {
            Ok(b) => b,
            Err(e) => return failure(e),
        };
        let mut refs = serde_json::Map::new();
        for r in &info.refs {
            let out = snap.notebook.cells.iter().find_map(|c| match c {
                Cell::Code { name, output, .. } if name == r => Some(output.clone()),
                _ => None,
            });
            match out.flatten() {
                Some(o) if out_str(&o, "status") == "ok" => {
                    refs.insert(r.clone(), json!({"type": o["type"], "value": o["value"]}));
                }
                Some(_) => {
                    return self.fail(id, fp, format!("cell '{r}' has no result (it failed)"));
                }
                None => {
                    return self.fail(id, fp, format!("cell '{r}' has not been run: run it first"));
                }
            }
        }
        let spec = json!({"resultType": info.result_type, "refs": refs});
        match js::nb_run_cell(&bytes, &spec.to_string()).await {
            Ok(v) => {
                let mut out: Value = v
                    .as_string()
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or(Value::Null);
                out["fp"] = json!(fp);
                out["ts"] = json!(js_sys::Date::now());
                self.set_output(id, out);
            }
            Err(e) => self.fail(id, fp, format!("run failed: {}", error_message(&e))),
        }
    }

    fn code_ids(&self) -> Vec<String> {
        self.nb
            .get_untracked()
            .iter()
            .filter(|c| is_code(c))
            .map(|c| c.id().to_string())
            .collect()
    }

    fn run_ids(&self, ids: Vec<String>) {
        let ctx = *self;
        spawn_local(async move { ctx.run_cells(ids).await });
    }

    fn run_below(&self, id: &str) {
        self.sync_cells();
        let ids: Vec<String> = self
            .code_ids()
            .into_iter()
            .skip_while(|c| c != id)
            .collect();
        self.run_ids(ids);
    }

    /// "N cells ok, tests: X passed, Y failed, Z errors, S stale" over all stored outputs.
    fn summary(&self) -> (String, bool) {
        self.nb_rev.track();
        self.design_rev.track();
        self.nb.with(|cells| {
            let (mut tests_ok, mut tests_bad, mut other_ok, mut errors, mut stale, mut not_run) = (0, 0, 0, 0, 0, 0);
            for c in cells {
                let Cell::Code { id, workspace, output, .. } = c else { continue };
                let is_test = has_type(workspace, "cm_assert");
                match output.as_ref().map(|o| out_str(o, "status")) {
                    None => not_run += 1,
                    Some("ok") if is_test => tests_ok += 1,
                    Some("ok") => other_ok += 1,
                    Some("assert") => tests_bad += 1,
                    Some(_) if is_test => tests_bad += 1,
                    Some(_) => errors += 1,
                }
                if output.is_some() && self.status_in(cells, id, 0) == Status::Stale {
                    stale += 1;
                }
            }
            let mut s = format!("tests: {tests_ok} passed, {tests_bad} failed; cells ok: {other_ok}, errors: {errors}");
            if stale > 0 {
                s += &format!("; {stale} stale");
            }
            if not_run > 0 {
                s += &format!("; {not_run} not run");
            }
            (s, tests_bad + errors > 0)
        })
    }
}

#[component]
pub fn Notebook() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let ids = move || {
        ctx.nb.with(|v| {
            v.iter()
                .map(|c| (c.id().to_string(), is_code(c)))
                .collect::<Vec<_>>()
        })
    };
    view! {
        <div id="notebook" class:hidden=move || !ctx.test_view.get()>
            <div class="nb-toolbar">
                <button id="nb-add-md" on:click=move |_| ctx.add_cell(false)>"+ Markdown"</button>
                <button id="nb-add-code" on:click=move |_| ctx.add_cell(true)>"+ Code"</button>
                <button id="nb-run-all" on:click=move |_| { ctx.sync_cells(); ctx.run_ids(ctx.code_ids()) }
                    disabled=move || ctx.nb_busy.get()>"Run all"</button>
                <button id="nb-clear" on:click=move |_| ctx.clear_outputs()>"Clear outputs"</button>
                <span id="nb-summary" class="nb-summary" class:bad=move || ctx.summary().1>{move || ctx.summary().0}</span>
                <span class="nb-busy">{move || ctx.nb_busy.get().then_some("running...")}</span>
            </div>
            <div id="nb-error" class="error">{move || ctx.nb_error.get()}</div>
            <div class="nb-cells">
                <For each=ids key=|(id, _)| id.clone() children=move |(id, code)| {
                    if code { view! { <CodeCell id /> }.into_any() } else { view! { <MarkdownCell id /> }.into_any() }
                } />
            </div>
        </div>
    }
}

/// Buttons shared by both cell kinds: move up/down, collapse, delete.
fn cell_buttons(ctx: Ctx, id: String) -> impl IntoView {
    let (a, b, c, d) = (id.clone(), id.clone(), id.clone(), id);
    view! {
        <button class="up" title="Move up" on:click=move |_| ctx.move_cell(&a, -1)>"\u{2191}"</button>
        <button class="down" title="Move down" on:click=move |_| ctx.move_cell(&b, 1)>"\u{2193}"</button>
        <button class="collapse" title="Collapse / expand" on:click=move |_| {
            ctx.collapsed.update(|s| { if !s.remove(&c) { s.insert(c.clone()); } })
        }>"\u{25be}"</button>
        <button class="delete" title="Delete cell" on:click=move |_| ctx.delete_cell(&d)>"\u{2715}"</button>
    }
}

#[component]
fn MarkdownCell(id: String) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let text = {
        let id = id.clone();
        move || {
            ctx.nb.with(|v| {
                v.iter()
                    .find_map(|c| match c {
                        Cell::Markdown { id: i, text } if *i == id => Some(text.clone()),
                        _ => None,
                    })
                    .unwrap_or_default()
            })
        }
    };
    let editing = RwSignal::new(text().is_empty());
    let collapsed = {
        let id = id.clone();
        move || ctx.collapsed.with(|s| s.contains(&id))
    };
    let commit = {
        let id = id.clone();
        move |s: String| {
            ctx.set_text(&id, s);
            editing.set(false);
        }
    };
    let body = {
        let commit = commit.clone();
        let text = text.clone();
        move || {
            let text = text.clone();
            if editing.get() {
                let commit2 = commit.clone();
                view! {
                    <textarea class="md-edit" rows="6" prop:value=text
                        on:blur={
                            let commit = commit.clone();
                            move |ev| commit(event_target_value(&ev))
                        }
                        on:keydown=move |ev| {
                            if ev.key() == "Enter" && (ev.ctrl_key() || ev.meta_key()) {
                                commit2(event_target_value(&ev));
                            } else if ev.key() == "Escape" {
                                editing.set(false);
                            }
                        }></textarea>
                }
                .into_any()
            } else {
                let html = move || {
                    let t = text();
                    if t.trim().is_empty() {
                        "<p class=\"empty\">(empty markdown cell: double-click to edit)</p>"
                            .to_string()
                    } else {
                        js::render_markdown(&t)
                    }
                };
                view! {
                    <div class="md-rendered" title="Double-click to edit" inner_html=html
                        on:dblclick=move |_| editing.set(true)></div>
                }
                .into_any()
            }
        }
    };
    let collapsed2 = collapsed.clone();
    let buttons = cell_buttons(ctx, id.clone());
    view! {
        <div class="cell md" data-cell=id class:collapsed=collapsed2>
            <div class="cell-head">
                <span class="cell-kind">"markdown"</span>
                <span class="spacer"></span>
                <button class="edit" on:click=move |_| editing.update(|e| *e = !*e)>"edit"</button>
                {buttons}
            </div>
            <div class="cell-body" class:hidden=collapsed>{body}</div>
        </div>
    }
}

#[component]
fn CodeCell(id: String) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let name = {
        let id = id.clone();
        move || name_now_tracked(ctx, &id)
    };
    let output = {
        let id = id.clone();
        move || {
            ctx.nb.with(|v| {
                v.iter()
                    .find(|c| c.id() == id)
                    .and_then(|c| output_of(c).cloned())
            })
        }
    };
    let info = {
        let id = id.clone();
        move || {
            ctx.cell_info
                .with(|m| m.get(&id).cloned().unwrap_or_default())
        }
    };
    let status = {
        let id = id.clone();
        move || ctx.status(&id)
    };
    let out_status = {
        let output = output.clone();
        move || {
            output()
                .map(|o| out_str(&o, "status").to_string())
                .unwrap_or_default()
        }
    };
    let collapsed = {
        let id = id.clone();
        move || ctx.collapsed.with(|s| s.contains(&id))
    };

    // Blockly workspace, injected lazily when the cell first scrolls into view.
    let ws_div = NodeRef::<html::Div>::new();
    {
        let id = id.clone();
        let started = std::cell::Cell::new(false);
        Effect::new(move |_| {
            let Some(div) = ws_div.get() else { return };
            if started.replace(true) {
                return;
            }
            let state = ctx
                .nb
                .with_untracked(|v| {
                    v.iter().find_map(|c| match c {
                        Cell::Code {
                            id: i, workspace, ..
                        } if *i == id => Some(workspace.to_string()),
                        _ => None,
                    })
                })
                .unwrap_or_default();
            let toolbox = ctx
                .toolboxes
                .with_value(|m| m.get(&id).cloned())
                .unwrap_or_default();
            let on_change = Closure::<dyn FnMut(String)>::new(move |cell: String| {
                ctx.sync_cell(&cell);
                ctx.nb_changed();
            });
            js::cell_inject(
                &id,
                &div,
                &state,
                &toolbox,
                on_change.as_ref().unchecked_ref(),
            );
            on_change.forget();
        });
    }

    // Output visualization.
    let out_div = NodeRef::<html::Div>::new();
    {
        let output = output.clone();
        Effect::new(move |_| {
            let Some(div) = out_div.get() else { return };
            let o = output();
            match o {
                Some(o)
                    if !out_str(&o, "type").is_empty()
                        && !o["value"].is_null()
                        && out_str(&o, "status") != "error" =>
                {
                    js::render_output(&div, out_str(&o, "type"), &o["value"].to_string());
                }
                _ => div.set_inner_html(""),
            }
        });
    }

    let rename = {
        let id = id.clone();
        move |ev: leptos::ev::Event| {
            let input = event_target::<web_sys::HtmlInputElement>(&ev);
            if !ctx.rename_cell(&id, input.value().trim().to_string()) {
                input.set_value(&name_now(ctx, &id));
            }
        }
    };
    let run_id = id.clone();
    let below_id = id.clone();
    let header = {
        let (status, out_status, info, output) = (
            status.clone(),
            out_status.clone(),
            info.clone(),
            output.clone(),
        );
        move || {
            let (label, cls) = match (out_status().as_str(), status()) {
                ("", _) => ("not run", "notrun"),
                (_, Status::Stale) => ("stale", "stale"),
                ("ok", _) => ("ok", "ok"),
                ("assert", _) => ("assertion failed", "bad"),
                _ => ("error", "bad"),
            };
            let when = output()
                .map(|o| {
                    let ts = o["ts"].as_f64().unwrap_or(0.0);
                    let t = js_sys::Date::new(&ts.into()).to_locale_time_string("en-GB");
                    format!(
                        "{} ({} ms)",
                        t.as_string().unwrap_or_default(),
                        o["ms"].as_f64().unwrap_or(0.0)
                    )
                })
                .unwrap_or_default();
            let ty = info().result_type;
            view! {
                <span class=format!("status status-{cls}")>{label}</span>
                <span class="cell-type" title="result type">{(!ty.is_empty()).then(|| format!("\u{2192} {ty}"))}</span>
                <span class="cell-time">{when}</span>
            }
        }
    };
    let (info1, info2) = (info.clone(), info.clone());
    let (output1, output2) = (output.clone(), output.clone());
    let (st1, st2) = (status.clone(), status.clone());
    let (os1, os2, os3) = (out_status.clone(), out_status.clone(), out_status.clone());
    view! {
        <div class="cell code" data-cell=id.clone() class:stale=move || st1() == Status::Stale && !os1().is_empty()
            class:failed=move || matches!(os2().as_str(), "assert" | "error")
            class:passed=move || os3() == "ok" && st2() == Status::Fresh>
            <div class="cell-head">
                <span class="cell-kind">"code"</span>
                <input class="cell-name" type="text" placeholder="name (optional)" prop:value=name on:change=rename />
                {header}
                <span class="spacer"></span>
                <button class="run" title="Run this cell" on:click=move |_| { ctx.sync_cells(); ctx.run_ids(vec![run_id.clone()]) }
                    disabled=move || ctx.nb_busy.get()>"\u{25b6} Run"</button>
                <button class="run-below" title="Run this cell and all below" on:click=move |_| ctx.run_below(&below_id)
                    disabled=move || ctx.nb_busy.get()>"\u{25b6}\u{25b6} Below"</button>
                {cell_buttons(ctx, id.clone())}
            </div>
            <div class="cell-body" class:hidden=collapsed>
                <div class="cell-ws" node_ref=ws_div></div>
                <div class="error cell-analysis">{move || info1().error}</div>
                <details class="cell-wit"><summary>"cell WIT"</summary><pre>{move || info2().wit}</pre></details>
            </div>
            <div class="cell-result">
                <div class="error cell-msg">{move || output1().and_then(|o| {
                    let m = out_str(&o, "message");
                    (!m.is_empty()).then(|| m.to_string())
                })}</div>
                <div class="cell-out" node_ref=out_div></div>
                {move || {
                    let log: Vec<String> = output2()
                        .and_then(|o| o["log"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()))
                        .unwrap_or_default();
                    (!log.is_empty()).then(|| view! {
                        <details class="cell-log"><summary>{format!("import calls ({})", log.len())}</summary>
                            <ol>{log.into_iter().map(|l| view! { <li>{l}</li> }).collect_view()}</ol></details>
                    })
                }}
            </div>
        </div>
    }
}

fn name_now(ctx: Ctx, id: &str) -> String {
    ctx.nb.with_untracked(|v| {
        v.iter()
            .find_map(|c| match c {
                Cell::Code { id: i, name, .. } if i == id => Some(name.clone()),
                _ => None,
            })
            .unwrap_or_default()
    })
}

fn name_now_tracked(ctx: Ctx, id: &str) -> String {
    ctx.nb.with(|v| {
        v.iter()
            .find_map(|c| match c {
                Cell::Code { id: i, name, .. } if i == id => Some(name.clone()),
                _ => None,
            })
            .unwrap_or_default()
    })
}

/// Copy of a Blockly workspace JSON without block positions (`x`/`y` of top-level blocks),
/// so moving blocks around does not mark a cell stale.
fn without_positions(workspace: &Value) -> Value {
    let mut ws = workspace.clone();
    if let Some(blocks) = ws
        .pointer_mut("/blocks/blocks")
        .and_then(Value::as_array_mut)
    {
        for b in blocks.iter_mut().filter_map(Value::as_object_mut) {
            b.remove("x");
            b.remove("y");
        }
    }
    ws
}
