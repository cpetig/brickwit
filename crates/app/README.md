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
