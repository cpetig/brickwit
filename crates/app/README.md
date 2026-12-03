# brickwit-app

Leptos (CSR) front end. Blockly and jco stay in JavaScript (`js/`), bundled with Vite into
`public/cmb.js` (+ jco's wasm assets), which trunk copies into `dist/`.

## Prerequisites

- Rust with `wasm32-unknown-unknown`, `trunk` (`cargo install trunk --locked`)
- Node 20+ and npm

## Build / run

```sh
cd crates/app
(cd js && npm ci)      # once
trunk serve            # http://127.0.0.1:8080  (pre_build hook runs `npm run build` in js/)
trunk build --release  # static site in dist/
```

JS-only checks (fixtures are checked in; rebuild them with `js/test/build-fixtures.sh`, needs `wasm-tools`). `values.test.mjs` verifies value conversion/defaults and jco's value and `result` conventions against `conv.wasm`:

```sh
cd crates/app/js && npm test
```

## JS API (`js/src/cmb.js`)

`initWorkspace`, `setToolbox`, `setAnalysis(analysisJson)` (imports, types, variable_types), `loadWorkspace`, `saveWorkspace`, `defaultJson(type)`,
`runExport(bytes, target, args, imports)` (-> `{result, err, log}`), `highlightError`, `clearErrors`. Blocks live in `src/blocks.js`, value conversion in `src/values.js`.
Smoke test: `PW=/path/to/playwright-core/index.mjs node js/test/smoke.mjs http://127.0.0.1:8089/` against a served `dist/`. The compile step is isolated in `src/compile.rs`.

## Resources (M5)

jco conventions, verified in `js/test/resources.test.mjs` against components built from `js/test/res.wit` + WAT:

- A WIT resource `my-box` is a JS class `MyBox` (UpperCamel) in the interface object (`imports["ns:pkg/iface"].MyBox` for an imported
  resource, `instance["ns:pkg/iface"].MyBox` for an exported one). Constructor = `new MyBox(..)`, methods = camelCase prototype
  methods, statics = static methods, drop = `[Symbol.dispose]()` (called when an *own* handle is dropped; dropping a `borrow` does not
  call it, and a missing `[Symbol.dispose]` is fine). Instances of jco classes carry an own symbol property whose description is `handle`
  (used to recognize resource objects).
- An exported resource object of instance A is accepted as the imported resource of instance B for the same interface **as is**: pass A's
  interface object (class included) as B's import. No wrapper is needed. It works across many B instances (notebook cells), for objects
  returned by exports, returned by imports (`cell-*` references), lent as `borrow` and moved as `own` (the object is invalid afterwards,
  like any dropped handle).
- Stubs for unbound imported resources (`run.js` `buildImports`): generated classes whose constructor logs `new counter#1(5)`, methods
  `counter#1.add(5) -> 0`, statics `counter.zero() -> <counter #2>`, drop `drop counter#1`. Instances are numbered per resource name.
  A resource returned as a default value is a numbered stub instance.
- Resource objects are shown as `<counter #n>` (Run panel, call log) and stored in notebook outputs as `{"$resource": "counter", "id": n}`
  (badge `resource counter #n`). The live objects belong to the instantiated designed component; a stored output has no object after a
  reload or rebuild and shows "resource: run again" (a cell referencing it fails with that message).
- Run panel: constructors and statics of exported resources run directly; parameters holding resource handles (methods' `self`) cannot be
  entered, so the panel says to use the notebook and disables Run.
