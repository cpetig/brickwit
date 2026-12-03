// Notebook execution (no Blockly, no DOM): the designed component is instantiated once per build, each
// cell component is instantiated with imports passed through from the designed instance's jco exports
// (same jco value conventions on both sides) and `cell-*` imports returning the stored values of earlier cells.
import { buildImports, instantiateComponent, stripVersion } from './run.js';
import { camel, coerce, isResource, resetResources, resourceInfo } from './values.js';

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
  if (v && typeof v === 'object') return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, toJson(x)]));
  return v;
}

class AssertAbort extends Error {}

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
          obj[name] = obj[key] = byKey[key];
        } else if (typeof inst[camel(name)] === 'function') {
          obj[name] = { default: inst[camel(name)] };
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
        r = await fn();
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
