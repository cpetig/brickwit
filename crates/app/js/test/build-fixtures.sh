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
