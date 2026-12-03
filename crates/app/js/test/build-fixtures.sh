#!/bin/sh
# Rebuild test/conv.wasm and test/mathimpl.wasm (needs wasm-tools).
set -e
cd "$(dirname "$0")"
wasm-tools component embed conv.wit --world conv conv.wat -o conv.core.wasm
wasm-tools component new conv.core.wasm -o conv.wasm
rm conv.core.wasm
# test/mathimpl.wasm: a real implementation of dep:math/ops (square = x*x) to bind in the smoke test.
wasm-tools component embed mathimpl.wit --world impl mathimpl.wat -o mathimpl.core.wasm
wasm-tools component new mathimpl.core.wasm -o mathimpl.wasm
rm mathimpl.core.wasm
# test/cell.wasm: a notebook-style cell component (imports an interface + world functions of a designed
# component and cell-prev / assert-failed; export run) for notebook.test.mjs.
wasm-tools component embed cellfx --world cell cell.wat -o cell.core.wasm
wasm-tools component new cell.core.wasm -o cell.wasm
rm cell.core.wasm
