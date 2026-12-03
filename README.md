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

> Status: early development. M1 (block-to-component pipeline) and M2
> (WIT-driven toolbox, imports, multiple exports) are done. M3 (rich types:
> strings, lists, records and variants, plus composition with uploaded
> components) is in progress. M4 (a notebook-style test view) is planned.
> See [DESIGN.md](DESIGN.md).

## How it works

```
.wit / .wasm ──► wit-parser / wit-component::decode ──► Resolve
                                                          │
                     Rust: toolbox + block definitions ◄──┘
                                   │
                     Blockly (JS) workspaces, one per export
                                   │  JSON
            Rust: typed IR ─► type check ─► wasm-encoder ─► wit-component
                                   │
                 .wasm component ──┴──► download | jco transpile ─► run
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
