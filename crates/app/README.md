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
cd crates/app/js && npm test   # includes test/async.test.mjs, run with node --experimental-wasm-jspi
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

## Async / WASI p3 (M6)

Verified with jco 1.43.0 (`@bytecodealliance/jco`, the latest on npm; `jco-transpile` 0.25.0, `preview3-shim` 0.15.0 is not needed), wasm-tools 1.263,
Node 24.19 and Chrome 158, using hand-written WAT components (`js/test/async-*.wat`, built by `build-fixtures.sh` with plain
`wasm-tools parse`; no feature flags needed) and a third-party composition (com3 + position-server3, scratchpad only, not in the repo).
**Result: jco can transpile and run the component-model async ABI**: async lift (stackful, no callback) and async lower, `stream<T>`, `future<T>`
(not exercised beyond type mapping), `waitable-set` built-ins, `task.return` followed by more work, subtasks. No transpile flags are needed
(`--async-mode`, `--async-imports` etc. are for the older core-function JSPI mode and are not used); the generated code uses the bundled
component-model runtime.

- **JSPI is required** at run time, also for components that only use async exports: the generated code builds `WebAssembly.Suspending`
  wrappers. Chrome 137+ has it on by default (headless Chrome 158 verified, no flags). Node 24 needs `node --experimental-wasm-jspi`
  (the `npm test` script passes it for the async test). Without JSPI instantiation fails with `platform.Suspending is not a constructor`;
  `run.js` turns that into "this browser lacks WebAssembly JSPI ..." and the Run panel shows the "runs outside the browser only (wasmtime)"
  note for async exports (`asyncSupported()`). Sync components still work without JSPI.
- **Value conventions** (all in `values.js`, tested in `test/async.test.mjs`): async export = function returning a Promise; `stream<T>` result =
  `AsyncIterable`: numeric `T` arrive as typed-array chunks (`Uint32Array`, any length), every other `T` one item per step (a tuple item is an
  array, so the element type decides how a yielded value is read); a unit `stream` yields `null` per item. `stream<T>` parameter = any async
  iterable (also sync iterables and `ReadableStream`); we pass an async generator. `future<T>` = Promise. `list<T, N>` = array / typed array of N.
  Async imports are functions returning a Promise (a plain sync return is not accepted for `async func`).
- **jco 1.43 bugs and the workarounds**
  - A host-written unit stream (`stream`, also a stub or a JSON-array parameter) throws `missing/invalid element metadata`, and yielding
    `undefined` instead of `null` deadlocks. `run.js patchJco` patches the generated JS (accept elements with `isNone`); without the patch the
    third-party `intervals` import (`async func(ns) -> stream`) cannot be served. Items must be `null`.
  - A stream produced by one instance cannot be returned as the result of a host import / passed as an argument to another instance
    (`missing host stream with global rep`, then the instance hangs). The notebook copies such streams through the host
    (`notebook.js passThrough`, `run.js rewrap`: a host async generator over the guest stream). Use the same when wiring instances by hand.
  - A trap inside an async task can leave the pending call hanging instead of rejecting (seen with the failing pass-through above).
- Third-party check: `wasm-tools compose com3.wasm -d position-server3.wasm` transpiles and instantiates (exports `run`, `autosar:classic/can`
  resource `Instance`); with stubs `intervals.createInterval` (unit stream of `null`s every 100 ms) and `dlt.sendLogMessage`, `run()` keeps running.

Run panel / notebook behaviour:

- `stream<T>` results are consumed live: `runExport(..., onUpdate)` reports `{items, count, done, status}` (throttled to 30 ms, the last 500
  items are kept); the Run panel lists them under the result with a **Stop** button (`stopRun()` drops the reader; the guest's writes then
  report "dropped"). `future<T>` results are awaited.
- `stream<T>` parameters take a JSON array (items in the jco value conventions), written into a fresh stream; `future<T>` the JSON of T.
- Stub imports whose result contains a stream produce N items, one every 100 ms (the default value of T, `null` ticks for unit streams). N is
  set per import in the "Stub streams" section (default 3, `setStreamCounts`, part of the notebook build fingerprint).
- Notebook cells: a `stream<T>` result is read to its end (max 1000 items) and stored/shown as an array (`stream: n items` badge plus the list
  view); a `future<T>` result is awaited. Cells are lifted async by core when they use async calls or stream blocks.
- Blocks: the M6 blocks are in `js/src/blocks.js` (`cm_stream_new`/`cm_future_new` with type pickers and typed read/write variables,
  `cm_stream_write/read`, `cm_stream_for_each`, `cm_future_write/read`, `cm_close`, `cm_discard`, `cm_select` with a mutator for branches)
  and `cmb.js` (`cm_task_return`). `break`/`continue` (`controls_flow_statements`) are allowed inside `cm_for_each`, `cm_stream_for_each` and
  `cm_select` (added to Blockly's loop check). The "Async" toolbox category comes from core. Tabs of async exports carry an `async` badge.
  Always-present inputs: `cm_stream_write` / `cm_future_write` keep their VALUE input and `cm_stream_for_each` / `cm_select` their variable
  also for unit streams (core ignores them there).
- Tests: `js/test/async.test.mjs` (node, JSPI), `js/test/async-blocks-smoke.mjs` (blocks in headless Chrome), the async parts of
  `smoke.mjs` (ticker run, live items, Stop, Async category, stub stream setting) and `notebook-smoke.mjs` (stream result cell, `for each from stream` cell).
