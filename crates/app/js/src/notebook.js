// Notebook execution (no Blockly, no DOM): the designed component is instantiated once per build, each
// cell component is instantiated with imports passed through from the designed instance's jco exports
// (same jco value conventions on both sides) and `cell-*` imports returning the stored values of earlier cells.
import { buildImports, consumeStream, instantiateComponent, rewrap, stripVersion } from './run.js';
import { camel, coerce, isAsyncIterable, isResource, resetResources, resourceInfo, streamInfo } from './values.js';

/**
 * jco value -> JSON-safe value (BigInt beyond 2^53 -> decimal string, typed arrays -> arrays, undefined -> null,
 * resource object -> `{ $resource: 'counter', id: 3 }`; the object stays reachable for later cells of this session
 * (see values.js lookupResource) but a stored output cannot be restored after a reload: "resource: run again").
 */
export function toJson(v) {
  if (isResource(v)) { const r = resourceInfo(v); return { $resource: r.name, id: r.id }; }
  if (typeof v === 'bigint') return v >= -9007199254740991n && v <= 9007199254740991n ? Number(v) : v.toString();
  if (v === undefined) return null;
  if (typeof v === 'number') return Number.isFinite(v) ? v : String(v);
  if (ArrayBuffer.isView(v)) return Array.from(v, toJson);
  if (Array.isArray(v)) return v.map(toJson);
  if (isAsyncIterable(v)) return '<stream>';
  if (v && typeof v === 'object') return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, toJson(x)]));
  return v;
}

class AssertAbort extends Error {}

const isClass = (f) => /^class\b/.test(Function.prototype.toString.call(f));
const isThenable = (v) => !!v && typeof v.then === 'function';

/**
 * Wrap an export of the designed instance that is handed to a cell instance as an import: streams crossing
 * instances (arguments and results) are copied through the host (jco 1.43 cannot pass a guest stream on as is,
 * see run.js `rewrap`). Sync functions stay sync.
 */
export function passThrough(fn) {
  return function (...args) {
    const r = fn.apply(this, args.map((a) => (isAsyncIterable(a) ? rewrap(a) : a)));
    const wrap = (v) => (isAsyncIterable(v) ? rewrap(v) : v);
    return isThenable(r) ? r.then(wrap) : wrap(r);
  };
}
/** An interface object (or a single function) with its functions wrapped by passThrough; classes (resources) stay as they are. */
const passIface = (o) => (typeof o === 'function'
  ? passThrough(o)
  : Object.fromEntries(Object.entries(o).map(([k, f]) => [k, typeof f === 'function' && !isClass(f) ? passThrough(f) : f])));

const MAX_STREAM_ITEMS = 1000;
/**
 * A `stream<T>` result is read to its end (at most MAX_STREAM_ITEMS items, then the reader is dropped) into an array,
 * a `future<T>` result is awaited. The stored value is then an array / the plain value.
 */
async function settle(r, resultType, out) {
  const si = streamInfo(resultType);
  if (si?.kind === 'future') return si.elem ? await r : undefined;
  if (si?.kind !== 'stream' || !isAsyncIterable(r)) return r;
  const items = [];
  const handle = {};
  await consumeStream(r, si, (x) => {
    items.push(x);
    if (items.length >= MAX_STREAM_ITEMS) handle.stop();
  }, handle);
  if (items.length >= MAX_STREAM_ITEMS) out.truncated = MAX_STREAM_ITEMS;
  return items;
}

const isResult = (ty) => typeof ty === 'string' && ty.startsWith('result');

/** Stored cell output (JSON in nested conventions) -> the value a `cell-*` import returns (result: ok value or throw). */
export function refValue(type, json, types) {
  const v = coerce(type, json, types);
  if (!isResult(type)) return v;
  if (v.tag === 'ok') return v.val;
  throw v.val;
}

export class NotebookRunner {
  constructor() {
    this.designed = null; // { fp, inst, log }
  }

  /**
   * Instantiate the designed component unless the same build (`fp`) is already instantiated.
   * `imports`: FuncInfo[] to stub (imports not bound to a wasm source).
   */
  async prepare(bytes, imports, types, fp) {
    if (this.designed && this.designed.fp === fp) return;
    this.designed = null;
    resetResources();
    const log = [];
    const inst = await instantiateComponent(new Uint8Array(bytes), buildImports(imports || [], log, types), log);
    this.designed = { fp, inst, log };
  }

  reset() {
    this.designed = null;
  }

  /**
   * Run one cell component. spec = { resultType, refs: { cellName: { type, value } } }.
   * Returns { status: 'ok'|'assert'|'error', type, value, message, asserts, log, ms }.
   */
  async runCell(bytes, spec, types) {
    if (!this.designed) throw new Error('designed component is not instantiated');
    const { inst, log } = this.designed;
    log.length = 0;
    const asserts = [];
    const refs = spec.refs || {};
    const byKey = {};
    for (const k of Object.keys(inst)) byKey[stripVersion(k)] = inst[k];
    const importsFor = (needed) => {
      const obj = {};
      for (const name of needed) {
        const key = stripVersion(name);
        if (name === 'assert-failed' || key === 'assert-failed') {
          obj[name] = { default: (msg) => { asserts.push(String(msg)); throw new AssertAbort(String(msg)); } };
        } else if (name.startsWith('cell-') && refs[name.slice(5)]) {
          const r = refs[name.slice(5)];
          obj[name] = { default: () => refValue(r.type, r.value, types) };
        } else if (byKey[key] && typeof byKey[key] === 'object') {
          obj[name] = obj[key] = passIface(byKey[key]);
        } else if (typeof inst[camel(name)] === 'function') {
          obj[name] = { default: passThrough(inst[camel(name)]) };
        }
      }
      return obj;
    };
    const t0 = Date.now();
    const out = { status: 'ok', type: spec.resultType, value: null, message: null, asserts, log: [], ms: 0 };
    try {
      const cell = await instantiateComponent(new Uint8Array(bytes), importsFor, log);
      const fn = cell.run;
      if (typeof fn !== 'function') throw new Error("cell component has no 'run' export");
      let r;
      try {
        r = await settle(await fn(), spec.resultType, out);
        out.value = toJson(isResult(spec.resultType) ? { tag: 'ok', val: r } : r);
      } catch (e) {
        if (e instanceof AssertAbort) throw e;
        if (isResult(spec.resultType) && e && typeof e === 'object' && 'payload' in e) {
          out.value = toJson({ tag: 'err', val: e.payload });
        } else throw e;
      }
    } catch (e) {
      if (!(e instanceof AssertAbort)) {
        out.status = 'error';
        out.message = String(e && e.message ? e.message : e);
      }
    }
    if (asserts.length) { out.status = 'assert'; out.message = asserts.join('\n'); }
    out.log = [...log];
    out.ms = Date.now() - t0;
    return out;
  }
}
