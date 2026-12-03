# M1 – Pipeline spike: contract between `core` and `app`

## Workspace layout

```
Cargo.toml            # [workspace] members = ["crates/core", "crates/app"], resolver = "3", edition 2024
crates/core/          # package name: brickwit-core   (lib, no UI deps, must build for native AND wasm32-unknown-unknown)
crates/app/           # package name: brickwit-app    (Leptos CSR, built with trunk)
crates/app/js/        # npm project: blockly, @bytecodealliance/jco, @bytecodealliance/preview2-shim (bundled for the page)
```

Use the newest crate versions available in ~/.cargo/registry if offline (wasm-encoder / wit-component / wit-parser ~0.263 family, which must all share the same release family).

## Hard-coded world (M1)

```wit
package cm:demo;

world demo {
  export calc: func(a: s32, b: s32) -> s32;
}
```

M1 supports exported functions whose params/result are among: `bool, s32, s64, u32, u64, f32, f64` (flat, no memory needed). Core must take the WIT text as input (not hard-code it) so M2 can generalize; the app passes the text above.

## Core API (crate `brickwit-core`)

```rust
/// wit: WIT source text; world: world name; workspaces: one Blockly workspace JSON
/// (Blockly.serialization.workspaces.save output) per exported function.
pub fn compile(wit: &str, world: &str, workspaces: &[&str]) -> Result<Vec<u8>, CompileError>;

pub struct CompileError { pub message: String, pub block_id: Option<String> }
```

With the `wasm-bindgen` cargo feature (enabled by the app, not default), also export:

```rust
#[wasm_bindgen] pub fn compile_js(wit: &str, world: &str, workspaces_json_array: &str) -> Result<Vec<u8>, JsValue>
// error JsValue = JS object { message, blockId }
```

Pipeline: Blockly JSON → typed IR (`ir` module) → type check (errors carry block id) → core wasm via `wasm-encoder` (export names per canonical ABI: for a world-level function `calc` export core func `calc`; include `cabi_realloc` + memory even if unused, to be ready for M3) → `wit_component::embed_component_metadata` + `ComponentEncoder` → component bytes.

## Block types (Blockly JSON contract)

Variables are typed: the workspace JSON has `"variables": [{"name","id","type"}]` where `type` is a WIT primitive name (`s32`, `f64`, `bool`, ...).

| type | fields | inputs | notes |
|---|---|---|---|
| `cm_function` | `NAME` (export name) | statement `BODY` | top-level hat block; exactly one per workspace in M1. Params available via `cm_param`. |
| `cm_param` | `NAME` (param name) | – | value; type from the WIT signature |
| `cm_return` | – | value `VALUE` | statement |
| `math_number` | `NUM` | – | literal; its type is inferred from context (expected type), default s32 / f64 if it has a fraction |
| `math_arithmetic` | `OP` ∈ ADD MINUS MULTIPLY DIVIDE | `A`, `B` | operands must have the same type; DIVIDE on ints = signed/unsigned div per type, trap on /0 as wasm does |
| `logic_compare` | `OP` ∈ EQ NEQ LT LTE GT GTE | `A`, `B` | → bool |
| `logic_operation` | `OP` ∈ AND OR | `A`, `B` | bool, short-circuit |
| `logic_negate` | – | `BOOL` | |
| `logic_boolean` | `BOOL` ∈ TRUE FALSE | – | |
| `controls_if` | – | `IF0`,`DO0`,`IF1`,`DO1`…,`ELSE` | `extraState: {elseIfCount, hasElse}` |
| `controls_whileUntil` | `MODE` ∈ WHILE UNTIL | `BOOL`, statement `DO` | |
| `variables_set` | `VAR` = `{"id": ...}` | `VALUE` | |
| `variables_get` | `VAR` = `{"id": ...}` | – | |

Statement chaining uses Blockly's `next: {block: ...}`. Missing inputs → CompileError with that block's id. Falling off the end of a function with a result type → CompileError.

## Tests (core)

`cargo test -p brickwit-core` builds components from hand-written workspace JSON fixtures (`crates/core/tests/fixtures/*.json`) and runs them with `wasmtime` (dev-dependency, component model, `Func::call` via `typed_func`) — e.g. calc(a,b) = if a > b { a - b } else { b - a }, a while-loop sum, and error cases (type mismatch, missing input) asserting the block id.

## App (M1)

Single page: Blockly workspace with a toolbox containing the blocks above (custom `cm_*` blocks defined in JS for M1; M2 will generate them from Rust) prefilled with a `cm_function` named `calc`, plus a "Build & Run" panel: inputs for `a`, `b`, a Run button. On Run: serialize workspace → `compile_js` → `jco transpile` in the browser (instantiation mode, no wasi needed for this world) → instantiate → call `calc(a,b)` → show the result; on CompileError highlight/select the block by id and show the message. Also a "Download .wasm" button.
