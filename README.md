# brickwit

Design [WebAssembly components](https://component-model.bytecodealliance.org/)
visually in the browser with [Blockly](https://developers.google.com/blockly).

You load the WIT interfaces of other components, either as `.wit` text or
read out of uploaded `.wasm` components. You then pick the world to implement
and build each exported function from blocks. Imported functions and WIT
types show up as generated blocks. brickwit compiles the blocks straight to
a real `.wasm` component, without running a compiler toolchain in the
browser. It can run the component in the page via
[jco](https://github.com/bytecodealliance/jco) or download it.

![brickwit: an exported function matching on a WIT variant, built and run in the browser](docs/screenshot.png)

The **Test** view is a notebook. It mixes Markdown and Blockly code cells
that call the designed component's exports, use earlier cells' results and
check `assert`s. Results are shown according to their type: charts, tables,
variant badges or JSON trees.

![brickwit Test view: a notebook cell returning a list, drawn as a bar chart and a table](docs/screenshot-notebook.png)

> Status: early development. Done: M1 (block-to-component pipeline), M2
> (WIT-driven toolbox, imports, multiple exports), M3 (all WIT value types
> and composition with uploaded components), M4 (notebook-style Test view)
> M5 (resources, imported and exported) and M6 (component-model async:
> async functions, streams, futures, select; runs in Chrome via JSPI).
> Next: debugging.
> See [DESIGN.md](DESIGN.md).

## How it works

```mermaid
flowchart TD
  src[".wit / .wasm"] --> parse["wit-parser / wit-component::decode"]
  parse --> resolve[(Resolve)]
  resolve --> toolbox["Rust: toolbox + block definitions"]
  toolbox --> blockly["Blockly workspaces (JS), one per export"]
  blockly -- "JSON" --> ir["Rust: typed IR → type check"]
  ir --> enc["wasm-encoder → wit-component"]
  enc --> out[".wasm component"]
  out --> dl["Download"]
  out --> jco["jco transpile → run in page"]
```

All of the tool's own logic is Rust compiled to WebAssembly. JavaScript is
used only for Blockly, jco and visualization.

| Crate | Purpose |
|---|---|
| [`crates/core`](crates/core) (`brickwit-core`) | WIT loading, analysis and toolbox generation, Blockly JSON → typed IR → type check → core wasm → component. No UI. Tested natively with wasmtime. |
| [`crates/app`](crates/app) (`brickwit-app`) | Leptos (CSR) web UI hosting Blockly, built with `trunk`. JS parts live in `crates/app/js` and are bundled with Vite. |

## Getting started

Requirements: a Rust toolchain with the `wasm32-unknown-unknown` target,
[`trunk`](https://trunkrs.dev), and Node.js with npm.

```sh
rustup target add wasm32-unknown-unknown
cargo install trunk --locked

cd crates/app
(cd js && npm ci)
trunk serve            # open http://127.0.0.1:8080
```

Run the tests:

```sh
cargo test -p brickwit-core      # compiler pipeline, runs components in wasmtime
(cd crates/app/js && npm test)   # jco transpile / run path
```

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms or
conditions.
