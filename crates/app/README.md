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

JS-only check of the transpile-and-run path (needs `wasm-tools`; fixture `js/test/calc.wasm` is checked in):

```sh
cd crates/app/js && npm test
```

## JS API (`js/src/cmb.js`)

`createWorkspace(div, toolboxJson, initialStateJson)` (empty strings = defaults),
`saveWorkspace() -> string`, `selectBlock(id)`, `highlightError(id, msg)`, `clearErrors()`,
`transpileAndRun(bytes, fnName, args)`. The compile step is isolated in `src/compile.rs`.
