#!/bin/sh
# Rebuild test/conv.wasm and test/mathimpl.wasm (needs wasm-tools).
set -e
cd "$(dirname "$0")"
wasm-tools component embed conv.wit --world conv conv.wat -o conv.core.wasm
wasm-tools component new conv.core.wasm -o conv.wasm
rm conv.core.wasm
# test/mathimpl.wasm: a real implementation of dep:math/ops (square = x*x, resource accumulator) to bind in the smoke test.
wasm-tools component embed mathimpl.wit --world impl mathimpl.wat -o mathimpl.core.wasm
wasm-tools component new mathimpl.core.wasm -o mathimpl.wasm
rm mathimpl.core.wasm
# test/cell.wasm: a notebook-style cell component (imports an interface + world functions of a designed
# component and cell-prev / assert-failed; export run) for notebook.test.mjs.
wasm-tools component embed cellfx --world cell cell.wat -o cell.core.wasm
wasm-tools component new cell.core.wasm -o cell.wasm
rm cell.core.wasm
# M5 resource fixtures (res.wit): res-exporter implements the exported resource `counter`, res-user uses it as an
# imported resource, res-cellmake / res-cellread are notebook-style cells over it (resources.test.mjs).
for w in exporter user cellmake cellread; do
  wasm-tools component embed res.wit --world $w res-$w.wat -o res.core.wasm
  wasm-tools component new res.core.wasm -o res-$w.wasm
  rm res.core.wasm
done
# M6 async fixtures (hand-written WAT components using the component-model async built-ins; plain `wasm-tools parse`):
# async-ticker: `ticker: async func(n: u32) -> stream<u32>` (stackful, task.return then writes n items) and `add`;
# async-ticker-tuple / -unit: the same ticker over stream<tuple<u32,u32>> / stream (chunk shapes);
# async-consumer-unit: the consumer over unit streams (counts items; host-made unit items must be `null`).
# async-consumer: imports `src: async func(n: u32) -> stream<u32>`, exports `consume(stream<u32>)` and `sumsrc(n)` (async_test).
for f in async-ticker async-ticker-tuple async-ticker-unit async-consumer async-consumer-unit; do
  wasm-tools parse $f.wat -o $f.wasm
done
