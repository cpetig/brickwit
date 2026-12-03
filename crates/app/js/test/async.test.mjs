// Component-model async (M6) through jco 1.43: needs WebAssembly JSPI (node --experimental-wasm-jspi, see package.json).
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { buildImports, consumeStream, instantiateComponent, jspiAvailable, runComponent, setStreamCounts, stopRun } from '../src/run.js';
import { passThrough } from '../src/notebook.js';
import { parseArg, streamInfo } from '../src/values.js';

// Without JSPI an async component fails with a clear message (child process: never has the flag).
{
  const src = `import { readFileSync } from 'node:fs';
    import { instantiateComponent, jspiAvailable } from ${JSON.stringify(new URL('../src/run.js', import.meta.url).href)};
    if (jspiAvailable()) process.exit(2);
    try { await instantiateComponent(readFileSync(${JSON.stringify(new URL('./async-ticker.wasm', import.meta.url).pathname)}), {}); } catch (e) { console.log(e.message); }`;
  const r = spawnSync(process.execPath, ['--input-type=module', '-e', src], { encoding: 'utf8' });
  assert.match(r.stdout, /lacks WebAssembly JSPI/, r.stderr);
}

if (!jspiAvailable()) {
  console.log('async test skipped: no WebAssembly JSPI (run with node --experimental-wasm-jspi)');
  process.exit(0);
}
const load = (n) => readFileSync(new URL(n, import.meta.url));
const ticker = load('./async-ticker.wasm');
const consumer = load('./async-consumer.wasm');
const target = (func, params, result) => ({ iface: null, func, params, result, async: true });
const u32 = (name) => ({ name, type: 'u32' });

// async export returning a value
let out = await runComponent(ticker, target('add', [u32('a'), u32('b')], 'u32'), ['2', '3'], []);
assert.equal(out.result, '5');

// async export returning a stream: task.return, then the guest keeps writing (live updates)
const updates = [];
out = await runComponent(ticker, target('ticker', [u32('n')], 'stream<u32>'), ['5'], [], {}, (u) => updates.push(u));
assert.deepEqual(out.stream, { items: ['0', '1', '2', '3', '4'], count: 5, status: 'ended' });
assert.equal(out.result, null);
assert.ok(updates.length >= 2 && updates.at(-1).done && updates.at(-1).status === 'ended');
assert.ok(updates.slice(0, -1).every((u) => !u.done));

// Stop: the reader is dropped, the run ends early
const stopped = [];
const p = runComponent(ticker, target('ticker', [u32('n')], 'stream<u32>'), ['1000000'], [], {}, (u) => {
  stopped.push(u);
  if (u.count >= 3 && !u.done) stopRun();
});
out = await p;
assert.equal(out.stream.status, 'stopped');
assert.ok(out.stream.count >= 3 && out.stream.count < 1000000);

// non-numeric / unit streams: one item per step
for (const [file, expect] of [['./async-ticker-tuple.wasm', ['[0, 0]', '[1, 10]', '[2, 20]']], ['./async-ticker-unit.wasm', ['()', '()', '()']]]) {
  out = await runComponent(load(file), target('ticker', [u32('n')], file.includes('unit') ? 'stream' : 'stream<tuple<u32, u32>>'), ['3'], []);
  assert.deepEqual(out.stream.items, expect, file);
}

// stream parameter: a JSON array written into a fresh stream
let inst = await instantiateComponent(consumer, { src: { default: async () => parseArg('stream<u32>', '[]', {}) } });
assert.equal(await inst.consume(parseArg('stream<u32>', '[1, 2, 3, 4]', {})), 10);
assert.equal(await inst.consume(parseArg('stream<u32>', '', {})), 0);
assert.throws(() => parseArg('stream<u32>', '{"a":1}', {}), /JSON array/);
assert.deepEqual(streamInfo('stream<u32>'), { kind: 'stream', elem: { k: 'prim', n: 'u32' }, numeric: true });
assert.equal(streamInfo('stream').elem, null);

// unit streams written by the host: items are `null` ticks (undefined would stall the stream)
{
  const unit = await instantiateComponent(load('./async-consumer-unit.wasm'), { src: { default: async () => parseArg('stream', '[1, 1, 1]', {}) } });
  assert.equal(await unit.consume(parseArg('stream', '[null, null]', {})), 2);
  assert.equal(await unit.sumsrc(1), 3);
  setStreamCounts({ src: 2 });
  const stub = await instantiateComponent(load('./async-consumer-unit.wasm'), buildImports([{ key: 'src', iface: null, func: 'src', params: [u32('n')], result: 'stream', async: true }], [], {}));
  assert.equal(await stub.sumsrc(1), 2);
  setStreamCounts({});
}

// async import: a stub returning stream<u32> with N items every 100 ms (default value 0, so the sum is 0)
setStreamCounts({ 'src': 4 });
const imports = [{ key: 'src', iface: null, func: 'src', params: [u32('n')], result: 'stream<u32>', async: true }];
const log = [];
const t0 = Date.now();
inst = await instantiateComponent(consumer, buildImports(imports, log, {}), log);
assert.equal(await inst.sumsrc(1), 0);
assert.ok(Date.now() - t0 >= 380, 'four items at 100 ms');
const it = await buildImports(imports, log, {}).src.default(1);
const items = [];
await consumeStream(it, streamInfo('stream<u32>'), (x) => items.push(x));
assert.deepEqual(items, [0, 0, 0, 0]);
setStreamCounts({});

// guest -> guest through the host: the ticker's export serves the consumer's async import
const tick = await instantiateComponent(ticker, {});
// jco 1.43 cannot hand a guest-produced stream straight to another instance ("missing host stream with global rep"),
// so the notebook wraps passed-through exports in notebook.js `passThrough` (stream results and arguments go through a host async generator).
inst = await instantiateComponent(consumer, { src: { default: passThrough(tick.ticker) } });
assert.equal(await inst.sumsrc(6), 0 + 1 + 2 + 3 + 4 + 5);

console.log('async test ok');
