import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { buildImports, findExport, instantiateComponent, runComponent, transpileAndRun } from '../src/run.js';

const load = (n) => readFileSync(new URL(n, import.meta.url));

// M1: import-free component.
const r = await transpileAndRun(load('./calc.wasm'), 'calc', [10, 3]);
console.log('calc(10,3) =', r);
assert.equal(r, 7);

// M2: component with imports (built from imports.wit/imports.wat with wasm-tools).
const imports = [
  { iface: 'dep:math/ops@1.2.0', func: 'square', params: [{ name: 'x', type: 's32' }], result: 's32' },
  { iface: 'dep:math/ops@1.2.0', func: 'log', params: [{ name: 'v', type: 's32' }], result: null },
  { iface: 'dep:math/ops@1.2.0', func: 'big-add', params: [{ name: 'a', type: 's64' }, { name: 'b', type: 's64' }], result: 's64' },
  { iface: null, func: 'world-ping', params: [{ name: 'n-val', type: 'u32' }], result: 'u32' },
];
const bytes = load('./imports.wasm');

// Stubs + call log; world-level and interface-level exports; BigInt.
let out = await runComponent(bytes, { iface: null, func: 'calc', params: [{ name: 'a', type: 's32' }, { name: 'b', type: 's32' }] }, ['4', '5'], imports);
assert.equal(out.result, '9');
assert.deepEqual(out.log, ['dep:math/ops@1.2.0.square(4) -> 0', 'dep:math/ops@1.2.0.log(0)', 'world-ping(5) -> 0']);

out = await runComponent(bytes, { iface: 'dep:math/stats@1.2.0', func: 'mean-of', params: [{ name: 'a', type: 'f64' }, { name: 'b', type: 'f64' }] }, ['1', '4'], imports);
assert.equal(out.result, '2.5');

out = await runComponent(bytes, { iface: null, func: 'big', params: [{ name: 'a', type: 's64' }, { name: 'b', type: 's64' }] }, ['9007199254740993', '1'], imports);
assert.equal(out.result, '0'); // stub big-add returns 0n
assert.deepEqual(out.log, ['dep:math/ops@1.2.0.big-add(9007199254740993, 1) -> 0']);

// Naming: exact import keys / export names jco expects.
const keys = Object.keys(buildImports(imports, []));
assert.deepEqual(keys.sort(), ['dep:math/ops', 'dep:math/ops@1.2.0', 'world-ping']);
const inst = await instantiateComponent(bytes, buildImports(imports, []));
assert.equal(typeof findExport(inst, 'dep:math/stats@1.2.0', 'mean-of'), 'function');
assert.equal(typeof inst['dep:math/stats@1.2.0'].meanOf, 'function');
console.log('imports test ok');
