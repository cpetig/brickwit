// M5: WIT resources in jco (conventions) and in brickwit's stubs / notebook pass-through. Fixtures: res.wit.
//   exporter  = component implementing the exported resource `counter` (rep = cell holding the total)
//   user      = component importing `counter` (run = new counter(5), add 3, total, drop -> 8; make/peek/eat/reuse)
//   cellmake / cellread = notebook-style cells over the exported counter
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { buildImports, instantiateComponent, runComponent } from '../src/run.js';
import { NotebookRunner, refValue, toJson } from '../src/notebook.js';
import { containsResource, defaultValue, fmt, isResource, parseArg, parseType, pretty, resetResources } from '../src/values.js';

const load = (n) => readFileSync(new URL(n, import.meta.url));
const IFACE = 'test:res/types';

// ---- jco conventions: exported resource ------------------------------------------------------------
const A = await instantiateComponent(load('./res-exporter.wasm'), {});
// The exported interface is available under the versioned and the plain name; resources are UpperCamel classes.
assert.deepEqual(Object.keys(A[IFACE + '@1.0.0']).sort(), ['Counter', 'MyBox']);
assert.equal(A.types, A[IFACE + '@1.0.0']);
const { Counter } = A.types;
assert.equal(typeof Counter.make, 'function', 'statics are static methods');
assert.deepEqual(Object.getOwnPropertyNames(Counter.prototype).sort(), ['add', 'constructor', 'total'], 'methods are camelCase prototype methods');
const c = new Counter(5);
assert.equal(c.add(3), 8);
assert.equal(c.total(), 8);
assert.ok(Counter.make(10) instanceof Counter, 'a static returning an own handle returns an instance of the class');
assert.ok(isResource(c) && !isResource({}) && !isResource([1]) && !isResource(new Int8Array(1)));
assert.ok(Object.getOwnPropertySymbols(c).some((s) => s.description === 'handle'), 'instances carry a `handle` symbol');
assert.ok(Object.getOwnPropertySymbols(c).includes(Symbol.dispose), '[Symbol.dispose] drops the handle');

// ---- exported resource object of instance A used as the imported resource of instance B ---------------
// jco accepts it directly: pass A's exported interface object (or just { Counter }) as B's import.
const cellRead = { 'cell-prev': { default: () => c }, 'assert-failed': { default: (m) => { throw new Error(m); } } };
const mkUser = (prev = c) => instantiateComponent(load('./res-user.wasm'), { [IFACE]: A.types, 'cell-prev': { default: () => prev } });
const B = await mkUser();
assert.equal(B.run(), 8, 'B constructs, calls and drops A-implemented counters');
const made = B.make(7);
assert.ok(made instanceof Counter, 'a handle returned by B is an instance of A\'s class');
assert.equal(B.peek(made), 7, 'borrow<counter> param: the same object works afterwards');
assert.equal(made.total(), 7);
assert.equal(B.peek(c), 8, 'an object created in JS by A can be lent to B');
// A second instance of B (another notebook cell) shares the same objects.
const B2 = await mkUser();
assert.equal(B2.peek(made), 7);
// A handle returned from an import (cell-prev) can be used by several instances and stays valid (no drop).
assert.equal(B.reuse(), 8);
assert.equal(B2.reuse(), 8);
// own<counter> param moves: B drops it, so the object is invalid afterwards (traps in the host).
assert.equal(B.eat(made), 7);
assert.throws(() => made.total(), /not a valid "Counter" resource/i);
assert.throws(() => B.eat(made), /not a valid "Counter" resource/i);
assert.equal(c.total(), 8, 'other handles are unaffected');

// ---- jco conventions: imported resource provided as a JS class ------------------------------------------
{
  const log = [];
  let n = 0;
  class Plain {
    constructor(start) { this.id = ++n; this.t = start; log.push(`new ${this.id}(${start})`); }
    add(x) { return (this.t += x); }
    total() { return this.t; }
    static make(s) { return new Plain(s); }
    [Symbol.dispose]() { log.push(`drop ${this.id}`); }
  }
  const U = await instantiateComponent(load('./res-user.wasm'), { [IFACE]: { Counter: Plain }, 'cell-prev': { default: () => new Plain(1) } });
  assert.equal(U.run(), 8);
  assert.deepEqual(log, ['new 1(5)', 'drop 1'], 'constructor via `new`, own handle dropped via [Symbol.dispose]');
  const o = U.make(3);
  assert.ok(o instanceof Plain);
  log.length = 0;
  assert.equal(U.peek(new Plain(9)), 9);
  assert.deepEqual(log, ['new 3(9)'], 'dropping a borrow does not call [Symbol.dispose]');
  // Dropping without a dispose method is fine.
  class NoDispose { constructor(s) { this.t = s; } add(x) { return (this.t += x); } total() { return this.t; } }
  const U2 = await instantiateComponent(load('./res-user.wasm'), { [IFACE]: { Counter: NoDispose }, 'cell-prev': { default: () => new NoDispose(1) } });
  assert.equal(U2.run(), 8);
}

// ---- value helpers -------------------------------------------------------------------------------------
const KEY = 'test:res/types#counter';
const types = {
  [KEY]: { kind: 'resource', name: 'counter', exported: false, constructor: null, methods: [], statics: [], state: null },
  'cm:t#holder': { kind: 'record', name: 'holder', fields: [{ name: 'c', type: KEY }, { name: 'n', type: 's32' }] },
};
assert.deepEqual(parseType(`borrow<${KEY}>`), { k: 'borrow', t: { k: 'named', key: KEY } });
assert.deepEqual(parseType(`option<borrow<${KEY}>>`), { k: 'option', t: { k: 'borrow', t: { k: 'named', key: KEY } } });
assert.ok(containsResource(KEY, types) && containsResource(`borrow<${KEY}>`, types) && containsResource(`list<${KEY}>`, types));
assert.ok(containsResource('cm:t#holder', types) && !containsResource('list<s32>', types));
assert.throws(() => parseArg(`borrow<${KEY}>`, '', types), /run this export from the notebook/);
assert.equal(defaultValue(KEY, types), null, 'no stub factory: null');

// ---- stub classes for unbound imported resources -------------------------------------------------------------
const fi = (func, params, result, kind) => ({ iface: 'test:res/types@1.0.0', func, params, result, resource: KEY, kind });
const stubImports = [
  fi('[constructor]counter', [{ name: 'start', type: 's32' }], KEY, 'constructor'),
  fi('[method]counter.add', [{ name: 'self', type: `borrow<${KEY}>` }, { name: 'n', type: 's32' }], 's32', 'method'),
  fi('[method]counter.total', [{ name: 'self', type: `borrow<${KEY}>` }], 's32', 'method'),
  fi('[static]counter.make', [{ name: 'start', type: 's32' }], KEY, 'static'),
];
{
  const log = [];
  const imp = buildImports(stubImports, log, types);
  assert.equal(imp[IFACE], imp[IFACE + '@1.0.0']);
  const C = imp[IFACE].Counter;
  assert.equal(C.name, 'Counter');
  assert.equal(typeof C.make, 'function');
  resetResources();
  const o = new C(1);
  assert.deepEqual(log, ['new counter#1(1)']);
  assert.equal(C.make(4).constructor, C, 'a static returns a stub instance of the class');
  assert.equal(fmt(C.make(4)), '<counter #3>');
}
{
  // End to end through the Run panel's runComponent (res-user: run / make / peek).
  let r = await runComponent(load('./res-user.wasm'), { iface: null, func: 'run', params: [], result: 's32' }, [], stubImports, types);
  assert.equal(r.result, '0');
  assert.deepEqual(r.log, ['new counter#1(5)', 'counter#1.add(3) -> 0', 'counter#1.total() -> 0', 'drop counter#1']);
  r = await runComponent(load('./res-user.wasm'), { iface: null, func: 'make', params: [{ name: 'n', type: 's32' }], result: KEY }, ['7'], stubImports, types);
  assert.equal(r.result, '<counter #1>', 'resource results are shown as <name #n>');
  assert.deepEqual(r.log, ['new counter#1(7)']);
  await assert.rejects(
    runComponent(load('./res-user.wasm'), { iface: null, func: 'peek', params: [{ name: 'c', type: `borrow<${KEY}>` }], result: 's32' }, [''], stubImports, types),
    /cannot be entered here/);
  // A stub static returning an own handle (default value) needs no `new`.
  const log = [];
  const C = buildImports(stubImports, log, types)[IFACE].Counter;
  resetResources();
  const m = C.make(2);
  assert.equal(pretty({ x: m }), '{\n  "x": <counter #1>\n}');
  assert.deepEqual(log, ['counter.make(2) -> <counter #1>']);
}
// A resource without any function in `imports` still gets a (drop-only) class.
{
  const imp = buildImports([], [], types);
  assert.equal(typeof imp[IFACE].Counter, 'function');
}

// ---- notebook: resources flow between cells through the designed instance --------------------------------------------
{
  const runner = new NotebookRunner();
  await runner.prepare(load('./res-exporter.wasm'), [], types, 'fp');
  const make = await runner.runCell(load('./res-cellmake.wasm'), { resultType: KEY, refs: {} }, types);
  assert.equal(make.status, 'ok', make.message);
  assert.deepEqual(make.value, { $resource: 'counter', id: 1 }, 'a resource result is stored as { $resource, id }');
  // A later cell of the same session gets the live object (type own<counter>); it adds 100 to 7 and asserts 107.
  const read = await runner.runCell(load('./res-cellread.wasm'), { resultType: 's32', refs: { prev: { type: KEY, value: make.value } } }, types);
  assert.equal(read.status, 'ok', read.message);
  assert.equal(read.value, 107);
  // The state lives in the designed instance: another cell sees 207.
  const again = await runner.runCell(load('./res-cellread.wasm'), { resultType: 's32', refs: { prev: { type: KEY, value: make.value } } }, types);
  assert.equal(again.status, 'assert', 'the assert-failed import reports a wrong total');
  assert.deepEqual(again.asserts, ['total is not 107']);
  // Restored (stored) outputs have no live object: a reference fails with "resource: run again".
  const stale = await runner.runCell(load('./res-cellread.wasm'), { resultType: 's32', refs: { prev: { type: KEY, value: { $resource: 'counter', id: 99 } } } }, types);
  assert.equal(stale.status, 'error');
  assert.match(stale.message, /resource: run again/);
  // A new build of the designed component starts a new session: old resource ids are gone.
  await runner.prepare(load('./res-exporter.wasm'), [], types, 'fp2');
  const gone = await runner.runCell(load('./res-cellread.wasm'), { resultType: 's32', refs: { prev: { type: KEY, value: make.value } } }, types);
  assert.match(gone.message, /resource: run again/);
  assert.throws(() => refValue(KEY, { $resource: 'counter', id: 1 }, types), /run again/);
  // toJson of nested resources
  const c2 = new Counter(1);
  assert.deepEqual(toJson([c2, { k: 1n }]).map((x) => x.$resource ?? x), ['counter', { k: 1 }]);
}
console.log('resources test ok');
