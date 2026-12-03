// Value conversion / defaults tests, plus verification of jco's value and `result` conventions against
// a real component (conv.wasm, built with wasm-tools from conv.wit + conv.wat; see test/build-fixtures.sh).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { buildImports, instantiateComponent, runComponent } from '../src/run.js';
import { coerce, defaultText, defaultValue, parseArg, parseType, pretty } from '../src/values.js';

const types = {
  point: { kind: 'record', name: 'point', fields: [{ name: 'x', type: 's32' }, { name: 'y-val', type: 's32' }] },
  shape: { kind: 'variant', name: 'shape', cases: [{ name: 'a', type: 'u32' }, { name: 'b', type: null }] },
  color: { kind: 'enum', name: 'color', cases: ['red', 'dark-green'] },
  perms: { kind: 'flags', name: 'perms', flags: ['read', 'can-write'] },
};

// ---- parseType ----
assert.deepEqual(parseType('s32'), { k: 'prim', n: 's32' });
assert.deepEqual(parseType('list<option<dep:math/ops@1.0.0#point>>'), { k: 'list', t: { k: 'option', t: { k: 'named', key: 'dep:math/ops@1.0.0#point' } } });
assert.deepEqual(parseType('result<_, string>'), { k: 'result', ok: null, err: { k: 'prim', n: 'string' } });
assert.deepEqual(parseType('result<u8>'), { k: 'result', ok: { k: 'prim', n: 'u8' }, err: null });
assert.deepEqual(parseType('result'), { k: 'result', ok: null, err: null });
assert.deepEqual(parseType('tuple<u32, string, point>').ts.length, 3);
assert.throws(() => parseType('list<'));

// ---- defaults ----
assert.equal(defaultValue('s64', types), 0n);
assert.equal(defaultValue('string', types), '');
assert.deepEqual(defaultValue('point', types), { x: 0, yVal: 0 });
assert.deepEqual(defaultValue('shape', types), { tag: 'a', val: 0 });
assert.equal(defaultValue('color', types), 'red');
assert.deepEqual(defaultValue('perms', types), { read: false, canWrite: false });
assert.equal(defaultValue('option<u32>', types), undefined);
assert.deepEqual(defaultValue('option<option<u32>>', types), { tag: 'none' });
assert.deepEqual(defaultValue('tuple<u32,string>', types), [0, '']);
assert.deepEqual(defaultValue('result<u32,string>', types), { tag: 'ok', val: 0 });
assert.equal(defaultValue('result<u32,string>', types, true), 0); // stub return: ok value
assert.equal(defaultValue('result<_,string>', types, true), undefined);
assert.ok(defaultValue('list<u8>', types) instanceof Uint8Array);
assert.deepEqual(defaultValue('list<point>', types), []);
assert.equal(defaultText('point', types), '{\n  "x": 0,\n  "yVal": 0\n}');
assert.equal(defaultText('option<u32>', types), 'null');

// ---- pretty (BigInt safe) ----
assert.equal(pretty(9007199254740993n), '9007199254740993');
assert.equal(pretty({ a: 12345678901234567890n, b: [1n, undefined], c: new BigUint64Array([5n]) }, 0), '{"a":12345678901234567890,"b":[1,null],"c":[5]}');
assert.equal(pretty(undefined), 'null');
assert.equal(pretty('hi'), '"hi"');

// ---- coerce / parseArg ----
assert.equal(parseArg('s64', '9007199254740993', types), 9007199254740993n);
assert.equal(parseArg('u32', '', types), 0);
assert.equal(parseArg('string', ' hi ', types), ' hi ');
assert.equal(parseArg('bool', 'true', types), true);
assert.deepEqual(parseArg('point', '{"x": 1, "yVal": 2}', types), { x: 1, yVal: 2 });
assert.deepEqual(parseArg('point', '{"x": 1, "y-val": 2}', types), { x: 1, yVal: 2 });
assert.deepEqual(parseArg('point', '', types), { x: 0, yVal: 0 });
assert.deepEqual(parseArg('shape', '{"tag":"b"}', types), { tag: 'b' });
assert.deepEqual(parseArg('list<s64>', '[1, "2"]', types), new BigInt64Array([1n, 2n]));
assert.deepEqual(parseArg('list<point>', '[{"x":1,"yVal":2}]', types), [{ x: 1, yVal: 2 }]);
assert.equal(parseArg('option<u32>', 'null', types), undefined);
assert.deepEqual(parseArg('option<option<u32>>', '{"tag":"some","val":null}', types), { tag: 'some', val: undefined });
assert.deepEqual(parseArg('perms', '{"canWrite":true}', types), { read: false, canWrite: true });
assert.throws(() => parseArg('color', '"purple"', types), /expected one of/);
assert.throws(() => parseArg('shape', '{"tag":"zzz"}', types), /expected \{"tag"/);
assert.throws(() => parseArg('point', '{"x": "q"}', types), /\.x: expected a number/);
assert.throws(() => parseArg('point', '{oops', types), /invalid JSON/);
assert.throws(() => coerce('tuple<u32,u32>', [1], types), /array of 2/);

// ---- jco conventions against a real component ----
const bytes = readFileSync(new URL('./conv.wasm', import.meta.url));
const tys = {
  p: 'point', s: 'string', r: 'result<u32, u32>', o: 'option<u32>', oo: 'option<option<u32>>', v: 'shape', c: 'color',
  f: 'perms', l: 'list<u8>', lp: 'list<point>', t: 'tuple<u32, string>', ch: 'char', u: 'result',
};
// Stubs: import `src-X` returns the default of X (ok value for results) -> `get-X` returns it unchanged.
const imports = Object.entries(tys).map(([k, t]) => ({
  iface: null, func: 'src-' + k, params: k === 'r' || k === 'u' ? [{ name: 'x', type: 'u32' }] : [], result: t,
}));
const call = async (func, params, result, args) => (await runComponent(bytes, { iface: null, func, params, result }, args, imports, types));

for (const k of ['p', 's', 'o', 'oo', 'v', 'c', 'f', 'l', 'lp', 't', 'ch']) {
  const out = await call('get-' + k, [], tys[k], []);
  assert.equal(out.result, tys[k] === 'option<u32>' ? null : pretty(defaultValue(tys[k], types)), `stub default for ${tys[k]}`);
}
// result imports: stub returns ok value; export result is the ok value (jco unwraps)
let out = await call('get-r', [{ name: 'x', type: 'u32' }], tys.r, ['1']);
assert.equal(out.result, '0');
out = await call('get-u', [{ name: 'x', type: 'u32' }], tys.u, ['1']);
assert.equal(out.result, null); assert.equal(out.err, null);

// Roundtrip arbitrary values through echo-X (lowering + lifting).
const samples = {
  p: '{"x": -5, "yVal": 7}', s: '"héllo 世界"', o: '3', oo: '{"tag":"some","val":null}', v: '{"tag":"a","val":9}',
  c: '"dark-green"', f: '{"read":true,"canWrite":true}', l: '[1,2,255]', lp: '[{"x":1,"yVal":2},{"x":3,"yVal":4}]',
  t: '[7,"seven"]', ch: 'é',
};
for (const [k, text] of Object.entries(samples)) {
  const out = await runComponent(bytes, { iface: null, func: 'echo-' + k, params: [{ name: 'a', type: tys[k] }], result: tys[k] }, [text], imports, types);
  assert.equal(out.result, (k === 's' || k === 'ch') ? pretty(text) : pretty(JSON.parse(text)), `echo ${tys[k]}`);
}
// plain-text string arg is raw
out = await runComponent(bytes, { iface: null, func: 'echo-s', params: [{ name: 'a', type: 'string' }], result: 'string' }, ['a "q"'], imports, types);
assert.equal(out.result, '"a \\"q\\""');
// none option and nested none
out = await runComponent(bytes, { iface: null, func: 'echo-oo', params: [{ name: 'a', type: tys.oo }], result: tys.oo }, ['null'], imports, types);
assert.equal(out.result, '{\n  "tag": "none"\n}');
out = await runComponent(bytes, { iface: null, func: 'echo-oo', params: [{ name: 'a', type: tys.oo }], result: tys.oo }, ['{"tag":"some","val":4}'], imports, types);
assert.equal(out.result, '{\n  "tag": "some",\n  "val": 4\n}');
// echo of result args takes {tag,val}; the export throws on err and returns ok val otherwise
const rt = { iface: null, func: 'echo-r', params: [{ name: 'a', type: tys.r }], result: tys.r };
out = await runComponent(bytes, rt, ['{"tag":"ok","val":5}'], imports, types);
assert.equal(out.result, '5'); assert.equal(out.err, null);
out = await runComponent(bytes, rt, ['{"tag":"err","val":6}'], imports, types);
assert.equal(out.result, null); assert.equal(out.err, '6');
// result<_, E> export with a string error
const dt = { iface: null, func: 'div', params: [{ name: 'a', type: 'u32' }, { name: 'b', type: 'u32' }], result: 'result<u32, string>' };
out = await runComponent(bytes, dt, ['9', '3'], [], types);
assert.equal(out.result, '3');
out = await runComponent(bytes, dt, ['9', '0'], [], types);
assert.equal(out.err, '"div0"'); assert.equal(out.result, null);
// result without payloads: err throws
out = await runComponent(bytes, { iface: null, func: 'echo-u', params: [{ name: 'a', type: 'result' }], result: 'result' }, ['{"tag":"err"}'], imports, types);
assert.notEqual(out.err, null);

// Imports returning `result`: a stub returns the ok value; a thrown value is the err (here visible through get-r).
const inst = await instantiateComponent(bytes, {
  ...buildImports(imports.filter((i) => i.func !== 'src-r'), [], types),
  'src-r': { default: (x) => { if (x === 1) throw 42; return x + 10; } },
});
assert.equal(inst.getR(5), 15);
assert.throws(() => inst.getR(1), (e) => e.payload === 42);
// ...and a thrown ComponentError-like object uses its payload
const inst2 = await instantiateComponent(bytes, {
  ...buildImports(imports.filter((i) => i.func !== 'src-r'), [], types),
  'src-r': { default: () => { throw Object.assign(new Error('x'), { payload: 7 }); } },
});
assert.throws(() => inst2.getR(1), (e) => e.payload === 7);

// Imports unknown to the analysis (e.g. still-open imports of a bound dependency) fall back to untyped stubs
// (return undefined), so the component still instantiates; functions returning numbers/unit work, others throw.
const log = [];
const inst3 = await instantiateComponent(bytes, {}, log);
assert.equal(typeof inst3.getP, 'function');
console.log('values test ok');
