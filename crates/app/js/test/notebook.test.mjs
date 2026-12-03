// M4: values flow from a designed component instance into a cell component instance.
// designed = imports.wasm (stubbed imports; calc(a, b) = a + b, stats#mean-of = (a + b) / 2),
// cell = cell.wasm (imports stats + world-level calc, cell-prev, assert-failed; run = calc(prev, 5) + mean-of(1, 3)).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { NotebookRunner, refValue, toJson } from '../src/notebook.js';

const load = (n) => readFileSync(new URL(n, import.meta.url));
const stubs = [
  { iface: 'dep:math/ops@1.2.0', func: 'square', params: [{ name: 'x', type: 's32' }], result: 's32' },
  { iface: 'dep:math/ops@1.2.0', func: 'log', params: [{ name: 'v', type: 's32' }], result: null },
  { iface: 'dep:math/ops@1.2.0', func: 'big-add', params: [{ name: 'a', type: 's64' }, { name: 'b', type: 's64' }], result: 's64' },
  { iface: null, func: 'world-ping', params: [{ name: 'n-val', type: 'u32' }], result: 'u32' },
];
const runner = new NotebookRunner();
await runner.prepare(load('./imports.wasm'), stubs, {}, 'fp1');
const designed = runner.designed;
await runner.prepare(load('./imports.wasm'), stubs, {}, 'fp1');
assert.equal(runner.designed, designed, 'same build: designed component instantiated once');

// prev = 7: passes the assertion; run = calc(7, 5) + 2 = 14 (calc and stats come from the designed instance).
let out = await runner.runCell(load('./cell.wasm'), { resultType: 's32', refs: { prev: { type: 's32', value: 7 } } }, {});
assert.equal(out.status, 'ok', out.message);
assert.equal(out.value, 14);
assert.deepEqual(out.log, ['dep:math/ops@1.2.0.square(7) -> 0', 'dep:math/ops@1.2.0.log(0)', 'world-ping(5) -> 0']);

// prev = 8: the assert import is called -> assert status with the message.
out = await runner.runCell(load('./cell.wasm'), { resultType: 's32', refs: { prev: { type: 's32', value: 8 } } }, {});
assert.equal(out.status, 'assert');
assert.deepEqual(out.asserts, ['prev must be 7']);

// Stored values rehydrate with the jco conventions (BigInt, results).
assert.equal(refValue('s64', '9007199254740993', {}), 9007199254740993n);
assert.deepEqual(Array.from(refValue('list<s32>', [1, 2], {})), [1, 2]);
assert.equal(refValue('result<s32, string>', { tag: 'ok', val: 3 }, {}), 3);
assert.throws(() => refValue('result<s32, string>', { tag: 'err', val: 'bad' }, {}), (e) => e === 'bad');
assert.deepEqual(toJson({ a: 10n ** 20n, b: new Int32Array([1, 2]), c: undefined }), { a: '100000000000000000000', b: [1, 2], c: null });

// A cell with an unresolvable import still reports an error instead of throwing.
out = await runner.runCell(new Uint8Array([0, 1, 2]), { resultType: 's32', refs: {} }, {});
assert.equal(out.status, 'error');
console.log('notebook test ok');
