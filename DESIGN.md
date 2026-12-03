# cm-blockly — Design WebAssembly components visually

Status: draft (2026-12-03)

## Goal

A browser tool for designing WebAssembly **components** with Blockly. The WIT
interfaces of other components supply the functions you can call and the data
types you can construct. The output is a real `.wasm` component that
implements a chosen WIT world. All new logic is Rust compiled to wasm. JS is
used only for Blockly itself and for visualization or runtime glue.

## Views

| View | Purpose | Milestone |
|------|---------|-----------|
| **Design** | Define the world (imports and exports). Each exported function gets its own Blockly workspace. Imported functions and WIT types appear as generated blocks in the toolbox. | M1–M3 |
| **Test / Notebook** | Jupyter-style cells. Each cell calls exports of the built component (or of uploaded deps), shows rich output inline (tables, trees, charts), and can pass values to later cells. | M4 |
| **Debug** | Step through blocks and inspect locals. Possible approach: instrumented codegen that reports the current block id. | future |

## Architecture

```
            ┌─────────────── browser ───────────────────────────────┐
 .wasm dep ─┤ wasmparser + wit-component::decode ─┐                │
 .wit text ─┤ wit-parser ─────────────────────────┴─► Resolve       │
            │                                         │             │
            │              block generator (Rust) ◄───┘             │
            │                 │ Blockly JSON block defs + toolbox   │
            │                 ▼                                     │
            │          Blockly (JS) workspaces  ── serialization ─┐ │
            │                                                     ▼ │
            │   Rust core:  blocks JSON → typed IR → type check      │
            │               → lowering (canonical ABI, memory,       │
            │                 cabi_realloc, string/list encoding)    │
            │               → wasm-encoder core module               │
            │               → wit-component (embed + encode)         │
            │               → wac-graph compose with uploaded deps   │
            │                 ▼                                     │
            │   download .wasm   |   jco transpile (wasm) → JS → run │
            └───────────────────────────────────────────────────────┘
```

### Crates (Cargo workspace)

- `core` – no UI. It handles WIT loading, the typed IR, the type checker, codegen and composition. Native `cargo test` covers it fully, and `wasmtime` runs the generated components in tests.
- `blocks` – turns WIT functions and types (record, variant, enum, flags, option, result, list, tuple, resource) into Blockly block definitions and the toolbox.
- `app` – Leptos (CSR) UI built with `trunk`. It includes thin `wasm-bindgen` bindings to Blockly and a jco bridge.

### Key choices

- **No compiler in the browser.** We emit core wasm ourselves with
  `wasm-encoder`. Lowering through a small IR keeps codegen testable.
- **Memory:** a bump allocator to start. It provides `cabi_realloc` and backs
  strings and lists. We can swap in a real allocator later.
- **Execution:** `jco transpile` runs in the browser (it is itself a wasm
  component), and `@bytecodealliance/preview2-shim` supplies `wasi:*`.
- **Dependencies:** an uploaded `.wasm` provides WIT plus an implementation,
  and its imports are satisfied by composition. A `.wit` file provides
  interfaces only, so its imports stay open (or are mocked in the Test view).
- **Project file:** JSON that holds the WIT sources, the uploaded deps
  (base64 or references), and the Blockly workspaces. It is versioned and
  diff-friendly.

## Block language (M1 scope)

- Function body with parameters, typed locals, `return`.
- Primitives `bool`, `s32/s64/u32/u64`, `f32/f64`, `char`, plus arithmetic,
  comparison and logic.
- `if / else`, `while`, `for each` over a list.
- Calls to imported functions, with one block per WIT function.
- Constructing and destructuring WIT types: record fields, a variant/`match`
  block, option and result.
- `string` and `list<T>` (requires the allocator and canonical ABI lowering
  and lifting).
- Later: resources (own/borrow handles, methods, drop), async (WASI p3).

## Milestones

1. **M1 – Pipeline spike.** A hard-coded WIT world, a single exported function,
   and blocks for numbers, arithmetic and `if`. The pipeline goes from blocks
   to IR to wasm-encoder to a component, which wasmtime runs in a test and jco
   runs in the browser.
2. **M2 – WIT-driven toolbox.** Upload `.wit` or `.wasm` to generate blocks
   for imports and types. Choose the world to implement, and get a workspace
   per export.
3. **M3 – Rich types and composition.** Strings, lists, records, variants,
   option and result. wac composition with uploaded components. Project
   save and load.
4. **M4 – Test notebook view.** Cells, inline outputs, visualization.
5. **Future** – debugging, resources, async, registry (wkg/OCI) import.

## Decisions (2026-12-03)

- **One world per project** (= one output component). Multi-component
  projects composed together may come later.
- **Statically typed variables:** a WIT type is chosen when a variable is declared.
- **WASI preview2 first**; p3/async later — keep the IR open for async calls.
