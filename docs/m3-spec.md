# M3 – Rich types and composition: contract between `core` and `app`

Builds on M1/M2 (m1-spec.md, m2-spec.md); their contracts hold unless changed here.

## Goal

1. All non-resource, non-async WIT value types work in exports, imports,
   variables and blocks: `string`, `char`, `list<T>`, `option<T>`,
   `result<T, E>` (incl. `result`, `result<T>`, `result<_, E>`), `tuple<..>`,
   `record`, `variant`, `enum`, `flags`, type aliases. Still unsupported (with
   a reason): resources/handles, async, `future`, `stream`, `error-context`.
2. Imports can be bound to an uploaded `.wasm` component that exports the
   interface; the app runs the **composed** component (wac-graph).

## Type strings ("type keys")

Used in `FuncInfo.params[].type`, `FuncInfo.result`, Blockly variable `type`,
and block `extraState`. Grammar = WIT surface syntax, except that named types
are written `<iface id>#<name>` (e.g. `dep:math/ops@1.0.0#point`), or the bare
`name` for types defined at world level:

```
bool s8 s16 s32 s64 u8 u16 u32 u64 f32 f64 char string
list<T>  option<T>  result  result<T>  result<_, E>  result<T, E>  tuple<A, B, ..>
dep:math/ops#point
```

Aliases (`type x = y`) are resolved to their target's key (never appear as a key).
`s8/s16/u8/u16` are now supported too.

`Analysis` gains:

```jsonc
"types": {                       // every named type reachable from the world (imports + exports)
  "dep:math/ops#point": { "kind": "record",  "name": "point", "fields": [{ "name": "x", "type": "s32" }] , "docs": "" },
  "dep:math/ops#shape": { "kind": "variant", "name": "shape", "cases":  [{ "name": "circle", "type": "f64" }, { "name": "none", "type": null }] },
  "dep:math/ops#color": { "kind": "enum",    "name": "color", "cases":  ["red", "green"] },
  "dep:math/ops#perms": { "kind": "flags",   "name": "perms", "flags":  ["read", "write"] }
},
"variable_types": ["s32", "string", "list<s32>", "dep:math/ops#point", ...]  // suggested types for the variable type picker: primitives + all named types + every distinct type key used in world function signatures
```

## Value semantics

Values are immutable (lists/strings/records are copied on construction; no
in-place mutation). Memory comes from the bump allocator (`cabi_realloc`), never
freed in M3. No `cabi_post_return` needed. Canonical ABI rules apply
for flattening (MAX_FLAT_PARAMS = 16, MAX_FLAT_RESULTS = 1, spill to memory /
return pointer), alignment, string encoding UTF-8.

## Blocks (Blockly JSON contract)

`extraState.type` is always a type key. Positional inputs keep the JSON stable.

| type | extraState | inputs / fields | result |
|---|---|---|---|
| `text` (Blockly std) | – | field `TEXT` | `string` |
| `cm_text_join` | – | `A`, `B` | `string` |
| `cm_text_length` | – | `VALUE` | `u32` (bytes) |
| `cm_char` | – | field `CHAR` (one Unicode scalar) | `char` |
| `cm_list_create` | `{type:"list<T>", itemCount:n}` | `ITEM0..` | `list<T>` |
| `cm_list_length` | – | `VALUE` | `u32` |
| `cm_list_get` | – | `LIST`, `INDEX` (u32) | `T`; traps if out of range |
| `cm_list_append` | – | `LIST`, `ITEM` | new `list<T>` (copy) |
| `cm_for_each` | – | field `VAR` (`{"id":..}` typed variable of type `T`), `LIST`, statement `DO` | statement |
| `cm_record` | `{type}` | `FIELD0..` (record field order) | record |
| `cm_field` | `{type, field}` | `VALUE` | field type |
| `cm_variant` | `{type, case}` | `VALUE` iff case has payload | variant / enum / option / result (cases `some`/`none`, `ok`/`err`) |
| `cm_match` | `{type, cases:[{case, var: varId \| null}]}` | `VALUE`, statements `DO0..` (one per listed case) | statement; payload bound to typed variable `var`; unlisted cases do nothing |
| `cm_tuple` | `{type}` | `ITEM0..` | tuple |
| `cm_tuple_get` | `{type, index}` | `VALUE` | element type |
| `cm_flags` | `{type, set:[names]}` | – | flags value |
| `cm_flags_has` | `{type, flag}` | `VALUE` | `bool` |
| `logic_compare` | | | `EQ`/`NEQ` now also on `char`, `string` (byte equality), `enum` |
| `variables_*` | | | variable `type` = any type key |

Typing for literals stays bidirectional (`math_number` adapts to expected
type; `cm_list_create` with zero items needs its `type`). `cm_call` and
`cm_return` work with all supported types.

Toolbox additions (Rust): categories "Text", "Lists", "Tuples" (generic blocks
whose `extraState.type` the app may change through a type picker on the
block), and per interface, after its functions: for each named type a
`cm_record` / one `cm_variant` per case / a `cm_match` with all cases / a
`cm_field` per field / `cm_flags` + `cm_flags_has` per flag, with `extraState`
filled. Plus "Option & Result" category with `cm_variant`/`cm_match` blocks for
option/result types used in the world.

## Composition

Project gains:

```jsonc
"bindings": { "dep:math/ops@1.0.0": "impl.wasm" }   // import interface id -> name of a wasm source exporting it
```

Core API additions:

```rust
pub fn compose_project(project: &Project) -> Result<Vec<u8>, CompileError>;
// = compile_project, then wac-graph: instantiate each bound wasm source, plug its exports
//   into our component's matching imports (and into other bound deps' imports, if bound);
//   unbound imports stay imports of the composed component; export our world's exports.
// If bindings is empty, returns compile_project's output.
```

`Analysis` gains `"bindable": { "<import iface id>": ["impl.wasm", ...] }` —
wasm sources that export a compatible interface (same id). Version mismatch
→ not bindable.

## App (M3)

- `cm_*` blocks above in JS, shaped from `analysis.types` (labels with field
  and case names); variable type picker uses `variable_types` (plus a free-form
  entry validated by core on build); `cm_match` mutator UI (choose cases) and
  `cm_list_create` item-count mutator; `cm_for_each` variable dropdown filtered
  by element type if feasible.
- Bindings UI: per imported interface, a dropdown "stub" / bindable sources.
  Run uses `compose_project` and stubs only the still-unbound imports.
- Run panel: param inputs for non-primitive types are JSON text areas using
  jco's JS value conventions (records → objects with camelCase fields,
  variants → `{tag, val}`, enums → strings, flags → `{flagName: bool}`,
  option → value or `undefined` (nested options as `{tag}`), lists → arrays,
  tuples → arrays, `result` export returns: jco returns ok value / throws err
  — show both); with a placeholder showing the default value. Stubs return
  the default value of their result type computed from `analysis.types`.
- Results shown as pretty JSON (BigInt-safe).
- Demo project updated to exercise strings, lists, a record and a variant.

## Tests

Core (wasmtime, host imports via component `Val`s or typed bindings):
round-trip every type through an export (identity functions and builders),
imports taking/returning strings, lists of records, variants, options,
results; flattening limits (>16 params, multi-value results via retptr);
`cm_match`, `cm_for_each`, list append, string equality; error cases with
block ids. Composition: build a library component with the pipeline, bind it,
compose, run the composed component in wasmtime.
App: JS tests for value conversion/defaults; headless smoke test running the
updated demo with a bound wasm source.
