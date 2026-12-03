# M2 – WIT-driven toolbox: contract between `core` and `app`

Builds on M1 (see m1-spec.md; its block contract still holds unless changed here).

## Goal

The user loads WIT sources (pasted/uploaded `.wit` text, or uploaded `.wasm`
components whose WIT is decoded), picks the world to implement, and gets:
one Blockly workspace per exported function (world-level functions and
functions of exported interfaces), and a toolbox with a call block for every
imported function. Calls to imports compile and run in the browser against
**stub imports** (log the call, return a default value). Composition with
uploaded component implementations is M3.

Types stay M1 primitives (`bool, s32, s64, u32, u64, f32, f64`). Functions
using other types are still *listed* (with their WIT signature text) but
marked `supported: false`; they get no toolbox block, and an export using them
gets no workspace (compile fails with a clear message if such an export exists
— M3 lifts this).

## Project model (core, serde, JSON-stable — also the saved project file)

```jsonc
{
  "version": 1,
  "sources": [
    { "name": "deps.wit",   "kind": "wit",  "text": "package dep:math; interface ops { ... }" },
    { "name": "impl.wasm",  "kind": "wasm", "base64": "AGFzbQ..." }
  ],
  "world": "cm:demo/demo",            // qualified world id "ns:pkg/world" (version suffix "@x.y.z" on pkg if present)
  "workspaces": { "<export key>": { /* Blockly workspace JSON */ } }
}
```

`kind: "wasm"` sources contribute their decoded WIT package(s) (via
`wit_component::decode`, merged into one `Resolve`). Multiple `.wit` sources may
depend on each other in any order — core resolves them regardless of order
(e.g. parse each into an unresolved package and push in dependency order).

## Keys

- Export key: world-level function → `"calc"`; function of exported interface
  `ns:pkg/iface@ver` → `"ns:pkg/iface@ver#calc"` (no `@ver` if unversioned).
  The `cm_function` block's `NAME` field holds the export key (M1 fixtures with
  plain names remain valid).
- Import identity: `{ "iface": "ns:pkg/iface@ver" | null, "func": "name" }`
  (`iface: null` = world-level imported function).

## Core API (crate `brickwit-core`)

```rust
pub fn analyze(project: &Project) -> Result<Analysis, CompileError>;   // project.workspaces ignored
pub fn compile_project(project: &Project) -> Result<Vec<u8>, CompileError>;
// keep M1 `compile(wit, world, workspaces)` as a thin wrapper (single wit source).
```

`Analysis` (serde, sent to the app as-is):

```jsonc
{
  "worlds": ["cm:demo/demo", "dep:math/consumer"],   // all worlds in all sources
  "world": "cm:demo/demo",                           // resolved selected world (null if project.world empty/invalid and there are 0 or >1 worlds; if exactly one world, pick it)
  "exports": [ FuncInfo ... ],
  "imports": [ FuncInfo ... ],
  "toolbox": { /* Blockly toolbox JSON, categoryToolbox kind */ },
  "wit_text": { "<package id>": "<pretty-printed WIT>" }   // for display (wit_component::WitPrinter)
}
FuncInfo = {
  "key": "calc" | "ns:pkg/iface#f",      // export key, or import key "iface#func" / "func"
  "iface": "ns:pkg/iface@ver" | null,
  "func": "name",
  "params": [{ "name": "a", "type": "s32" }],   // type = WIT type as text
  "result": "s32" | null,
  "docs": "doc comment or empty",
  "supported": true,
  "unsupported_reason": null | "type `string` not supported yet"
}
```

Toolbox (generated in Rust, new module `blocks` in core): categories
"Logic", "Loops", "Math", "Variables" (custom: `{"kind":"category","name":"Variables","custom":"CMB_TYPED_VARIABLES"}`),
"Function" (`cm_param`, `cm_return`), then one category per imported interface
(and "World imports" for world-level imported functions) containing one
`cm_call` block per supported function with `extraState` filled in. Category
colours: stable hue derived from the interface name.

## New / changed blocks

| type | fields | inputs | notes |
|---|---|---|---|
| `cm_function` | `NAME` (export key, not editable in UI) | statement `BODY` | one per workspace; the app creates it, user can't delete it (`deletable: false`) |
| `cm_param` | `NAME` dropdown of the enclosing export's param names | – | JSON unchanged (field value = WIT param name) |
| `cm_call` | – | value inputs `ARG0..ARG{n-1}` (positional), labelled with param names | `extraState: {"iface": string|null, "func": string}`. Has an output if the function has a result, else previous/next (statement). |

IR/codegen additions: `ExprKind::Call { import, args }`, `StmtKind::Expr` (call
used as a statement; only result-less calls in M2). Core module imports use
the names wit-component expects (`$root` / `<iface qualified name>` module,
function name field); exports of interface functions use
`"<iface qualified name>#<func>"`. Errors on a call block carry its id
(unknown import, arity/type mismatch, unsupported type).

## App (M2)

- Layout: left sidebar "Sources" (list of sources; add by paste-in textarea
  dialog or file upload `.wit`/`.wasm`; remove; edit `.wit` text in place),
  world dropdown (`analysis.worlds`), read-only WIT view of the selected
  world's package; centre: tabs, one per export (unsupported exports shown
  disabled with the reason), each tab one Blockly workspace (or one workspace
  instance whose content is swapped per tab — implementer's choice; workspaces
  must persist when switching tabs); right: Run panel.
- On any source/world change: re-run `analyze`, rebuild toolbox, register
  the import signatures in JS so `cm_call` can shape its inputs, create
  missing workspaces (prefilled `cm_function` with `NAME` = key), keep existing
  ones by key.
- Run panel: choose export, typed input fields per param, Run → compile_project
  → jco transpile → instantiate with stub imports: each import function logs
  `iface.func(args) -> default` to a call log shown in the panel and returns the
  default value of its result type (0 / 0n for 64-bit / false). Results are
  displayed correctly for BigInt. If the world imports `wasi:*`, use
  `@bytecodealliance/preview2-shim` browser implementations instead of stubs where feasible.
- Project: autosave to localStorage; "Save project" (download JSON), "Open
  project" (upload JSON); "Download .wasm".
- Initial project: a demo with two sources — `dep:math` (interface `ops` with
  `square: func(x: s32) -> s32`, `log: func(v: s32)`) and `cm:demo` (world `demo`
  importing `dep:math/ops`, exporting `calc: func(a: s32, b: s32) -> s32` and an
  interface `stats` with `mean: func(a: f64, b: f64) -> f64`).

## Tests

Core: wasmtime tests with a linker that defines imported functions (host
closures recording calls) covering world-level and interface imports, interface
exports, multi-source resolution in both orders, decoding WIT from a `.wasm`
component source (build one in the test with the M1 pipeline), analysis JSON
snapshot-ish assertions (supported/unsupported functions, toolbox categories),
and error cases on `cm_call` (wrong arity, type mismatch → block id).
App: headless-browser smoke test of the demo project: Run `calc` with stub
imports, call log shows `square`/`log` calls.
