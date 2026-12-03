import { generate } from '@bytecodealliance/jco/component';
import { WASIShim } from '@bytecodealliance/preview2-shim/instantiation';

import { camel, chunkItems, parseResourceFunc, defaultValue, fmt, isAsyncIterable, markStub, parseArg, pretty, resetResources, resourceInfo, setStubItems, streamInfo, upperCamel } from './values.js';

export { camel, fmt, parseArg, parseResourceFunc, pretty };

/** Default (stub) return value of a WIT type key (`result` -> its ok value); `make(key)` creates stub resources. */
export function defaultFor(ty, types, make = null) {
  return ty ? defaultValue(ty, types, true, make) : undefined;
}

/** Stub stream lengths per import key (`iface#func`, as FuncInfo.key); default 3 items. */
let streamCounts = {};
export const DEFAULT_STREAM_COUNT = 3;
export function setStreamCounts(counts) { streamCounts = { ...(counts || {}) }; }

/**
 * True if this JS engine can run components that use the component-model async ABI: jco's generated code
 * needs WebAssembly JSPI (`WebAssembly.Suspending`): Chrome 137+, Node 24 with `--experimental-wasm-jspi`.
 */
export const jspiAvailable = () => typeof WebAssembly !== 'undefined' && typeof WebAssembly.Suspending === 'function';
export const NO_JSPI = 'this browser lacks WebAssembly JSPI (needed for async components): use Chrome 137+ or run the component with wasmtime';

export function stripVersion(iface) {
  const i = iface.lastIndexOf('@');
  return i < 0 ? iface : iface.slice(0, i);
}

/**
 * Build the jco instantiation-mode import object for the given imports (stubs). Verified naming (jco, see
 * test/run.test.mjs): interface import `ns:pkg/iface@ver`: the generated JS reads `imports["ns:pkg/iface"]`
 * (version stripped; both keys are set); value = object keyed by camelCase function names; world-level import
 * function `my-fn`: key `my-fn`, value `{ default: fn }`. `wasi:*` interfaces come from preview2-shim
 * where it has them. Result convention for stubs: a function whose result is `result<T,E>` returns the ok
 * value; throwing any value makes jco report `err` (payload = thrown value or its `.payload`).
 */
export function buildImports(imports, log, types = {}) {
  const obj = {};
  // Stub resource classes (see stubResource), created on first use per resource type key.
  const classes = new Map();
  const classFor = (key) => {
    let c = classes.get(key);
    if (!c) { c = stubResource(key, types, log); classes.set(key, c); }
    return c;
  };
  // A stub instance for a default return value of a resource type (no `new` in the log).
  const make = (key) => {
    const C = classFor(key);
    const o = Object.create(C.prototype);
    markStub(o, types[key]?.name ?? key.split('#').pop());
    return o;
  };
  const ifaceObj = (iface) => obj[stripVersion(iface)] ?? {};
  let wasi = null;
  const setIface = (iface, value) => {
    obj[iface] = value;
    obj[stripVersion(iface)] = value;
  };
  for (const f of imports) {
    if (f.iface && f.iface.startsWith('wasi:')) {
      wasi ??= new WASIShim().getImportObject();
      const shim = wasi[stripVersion(f.iface)];
      if (shim) { setIface(f.iface, shim); continue; }
    }
    const rf = f.iface ? parseResourceFunc(f.func) : null;
    if (rf) {
      const key = f.resource ?? `${stripVersion(f.iface)}#${rf.resource}`;
      const C = classFor(key);
      const o = ifaceObj(f.iface);
      o[C.name] = C;
      setIface(f.iface, o);
      const rname = types[key]?.name ?? rf.resource;
      const later = (fn) => (f.async ? async function (...a) { return fn.apply(this, a); } : fn);
      if (rf.kind === 'method') {
        C.prototype[camel(rf.name)] = later(function (...args) {
          return stubCall(`${rname}#${resourceInfo(this, rname).id}.${rf.name}`, args, f.result, types, log, make, f.key);
        });
      } else if (rf.kind === 'static') {
        C[camel(rf.name)] = later((...args) => stubCall(`${rname}.${rf.name}`, args, f.result, types, log, make, f.key));
      }
      continue;
    }
    const label = f.iface ? `${f.iface}.${f.func}` : f.func;
    let fn = stubFn(label, f.result, types, log, make, f.key);
    // Async imports return a promise (jco awaits it inside the async lower).
    if (f.async) { const sync = fn; fn = async (...a) => sync(...a); }
    if (f.iface) {
      const o = ifaceObj(f.iface);
      o[camel(f.func)] = fn;
      setIface(f.iface, o);
    } else obj[f.func] = { default: fn };
  }
  // Imported resources without functions in `imports` (drop only) still need their class.
  for (const [key, d] of Object.entries(types)) {
    if (d.kind !== 'resource' || d.exported || !key.includes('#')) continue;
    const iface = key.slice(0, key.indexOf('#'));
    if (iface.startsWith('wasi:')) continue;
    const C = classFor(key);
    const o = ifaceObj(iface);
    o[C.name] ??= C;
    setIface(iface, o);
  }
  return obj;
}

/**
 * Stub class of an imported resource (jco conventions: UpperCamel class, camelCase methods, static methods,
 * `[Symbol.dispose]` = drop). Constructor, drop and (see buildImports) methods and statics log their call,
 * e.g. `new counter#1(5)`, `counter#1.add(5) -> 5`, `drop counter#1`. Instances are numbered per resource name.
 */
function stubResource(key, types, log) {
  const rname = types[key]?.name ?? key.split('#').pop();
  const C = class {
    constructor(...args) {
      const r = markStub(this, rname);
      log.push(`new ${rname}#${r.id}(${args.map(fmt).join(', ')})`);
    }
    [Symbol.dispose]() {
      log.push(`drop ${rname}#${resourceInfo(this, rname).id}`);
    }
  };
  Object.defineProperty(C, 'name', { value: upperCamel(rname) });
  return C;
}

function stubCall(label, args, resultType, types, log, make, key = null) {
  setStubItems(streamCounts[key] ?? DEFAULT_STREAM_COUNT);
  const ret = defaultFor(resultType, types, make);
  log.push(`${label}(${args.map(fmt).join(', ')})${resultType ? ' -> ' + fmt(ret) : ''}`);
  return ret;
}

function stubFn(label, resultType, types, log, make = null, key = null) {
  return (...args) => stubCall(label, args, resultType, types, log, make, key);
}

/** Stub for an import we know nothing about (e.g. a still-open import of a bound dependency): any function returns undefined. */
function fallbackImport(name, log) {
  if (name.startsWith('wasi:')) {
    const shim = new WASIShim().getImportObject()[stripVersion(name)];
    if (shim) return shim;
  }
  return new Proxy({}, {
    get: (_, prop) => (typeof prop === 'string' ? stubFn(`${name}.${prop}`, null, {}, log) : undefined),
  });
}

/**
 * Workaround for jco 1.43: the host cannot write into a unit stream (`stream` / `stream<_>`): the buffer for
 * "none" elements fails its element metadata check ("missing/invalid element metadata"; items given as
 * `undefined` even deadlock). The metadata of such elements has `isNone` set and no alignment, so accept that.
 * Without the string (a different jco version) the code is left alone.
 */
export function patchJco(code) {
  return code.replace('typeof args.elemMeta.align32 != "number")', 'typeof args.elemMeta.align32 != "number" && !args.elemMeta.isNone)');
}

/** Transpile a component in memory and instantiate it against `imports` (see buildImports). */
export async function instantiateComponent(componentBytes, importObject, log = []) {
  // `importObject` may be a function (neededImportNames) -> import object (used by notebook cells).
  const { files, imports: needed } = await generate(new Uint8Array(componentBytes), {
    name: 'component',
    instantiation: { tag: 'async' },
    noTypescript: true,
    noNodejsCompat: true,
  });
  if (typeof importObject === 'function') importObject = importObject(needed || []);
  for (const name of needed || []) {
    if (!(name in importObject) && !(stripVersion(name) in importObject)) importObject[name] = importObject[stripVersion(name)] = fallbackImport(name, log);
  }
  const byName = new Map(files);
  const jsKey = [...byName.keys()].find((k) => k.endsWith('.js'));
  const url = 'data:text/javascript;base64,' + toBase64(new TextEncoder().encode(patchJco(new TextDecoder().decode(byName.get(jsKey)))));
  try {
    const mod = await import(/* @vite-ignore */ url);
    return await mod.instantiate(async (path) => {
      const bytes = byName.get(path);
      if (!bytes) throw new Error('missing core module ' + path);
      return WebAssembly.compile(bytes);
    }, importObject);
  } catch (e) {
    // Generated code of async components builds `WebAssembly.Suspending` wrappers while instantiating.
    if (!jspiAvailable() && /Suspending/.test(String(e?.message))) throw new Error(NO_JSPI);
    throw e;
  }
}

/** Look up an exported function: world-level `calc`, `inst[iface][camel(func)]` or a resource constructor/static. */
export function findExport(inst, iface, func) {
  const ns = iface && (inst[iface] ?? inst[stripVersion(iface)]);
  // Resource functions (jco): constructor = `new Class(..)`, static = `Class.fn(..)`; methods need an instance.
  const rf = iface ? parseResourceFunc(func) : null;
  if (rf) {
    const C = ns?.[upperCamel(rf.resource)];
    if (typeof C !== 'function') throw new Error(`export '${iface}#${func}': resource class not found`);
    if (rf.kind === 'constructor') return (...a) => new C(...a);
    if (rf.kind === 'static' && typeof C[camel(rf.name)] === 'function') return C[camel(rf.name)].bind(C);
    throw new Error(`export '${iface}#${func}' is a method: it needs a resource handle, run it from the notebook`);
  }
  const fn = iface ? ns?.[camel(func)] : inst[camel(func)];
  if (typeof fn !== 'function') throw new Error(`export '${iface ? iface + '#' : ''}${func}' not found`);
  return fn;
}

/**
 * Re-expose a stream a guest returned as a host-made async generator. jco 1.43 cannot pass a guest-produced
 * stream as the result of a host import to another instance, so streams crossing instances are copied through the host.
 */
export async function* rewrap(stream) {
  for await (const chunk of stream) yield chunk;
}

// The run in progress that can be stopped (stream consumption), see stopRun.
let live = null;
/** Stop the live stream of the current run (drops the readable end, the producer sees the drop). */
export function stopRun() { live?.stop(); }

/**
 * Consume a jco stream into `onItem(item)` until it ends or `stop()` is called. Items are converted to plain
 * element values (numeric streams arrive as typed-array chunks, see values.js `chunkItems`).
 * Returns 'ended' | 'stopped'.
 */
export async function consumeStream(stream, info, onItem, handle = {}) {
  const it = stream[Symbol.asyncIterator]();
  let stopped = false;
  let wake;
  const stopSignal = new Promise((r) => { wake = r; });
  handle.stop = () => { stopped = true; wake(); };
  try {
    for (;;) {
      const step = await Promise.race([it.next(), stopSignal.then(() => null)]);
      if (stopped || !step) break;
      if (step.done) return 'ended';
      for (const x of chunkItems(info, step.value)) onItem(x);
    }
  } finally {
    if (stopped) Promise.resolve(it.return?.()).catch(() => {}); // drop the reader (do not wait for a pending read)
  }
  return 'stopped';
}

/**
 * Run one export against stub/wasi imports.
 * target: { iface, func, params: [{name,type}], result, async? }, args: strings (see parseArg), imports: FuncInfo[]
 * (the imports to stub), types: Analysis.types. `onUpdate({items: string[], done, status})` reports the live
 * items of a `stream<T>` result (fmt text per item; `status`: running | ended | stopped).
 * Returns { result: pretty JSON text | null, err: pretty JSON text | null, log, stream?: {items, status} }.
 * `err`: an export returning `result<_, E>` reports err by throwing (jco ComponentError, `.payload` = E).
 * A `stream<T>` result is consumed to its end (or until stopRun()), `future<T>` is awaited.
 */
export async function runComponent(componentBytes, target, args, imports, types = {}, onUpdate = null) {
  const log = [];
  if (target.async && !jspiAvailable()) throw new Error(NO_JSPI);
  resetResources();
  const inst = await instantiateComponent(componentBytes, buildImports(imports || [], log, types), log);
  const fn = findExport(inst, target.iface, target.func);
  const vals = (target.params || []).map((p, i) => parseArg(p.type, args[i] ?? '', types));
  let r;
  try {
    r = await fn(...vals);
    const si = streamInfo(target.result);
    if (si?.kind === 'future') r = await r;
    else if (si?.kind === 'stream' && isAsyncIterable(r)) {
      const items = [];
      const handle = {};
      const run = { stop: () => handle.stop?.() };
      live = run;
      let timer = null;
      const push = (status, done) => onUpdate?.({ items: items.slice(-MAX_ITEMS), count: items.length, done, status });
      const flush = () => { timer = null; push('running', false); };
      push('running', false);
      let status;
      try {
        status = await consumeStream(r, si, (x) => {
          items.push(si.elem ? fmt(x) : '()');
          timer ??= setTimeout(flush, 30);
        }, handle);
      } finally {
        clearTimeout(timer);
        if (live === run) live = null;
      }
      push(status, true);
      return { result: null, err: null, log, stream: { items: items.slice(-MAX_ITEMS), count: items.length, status } };
    }
  } catch (e) {
    if (typeof target.result === 'string' && target.result.startsWith('result') && e && typeof e === 'object' && 'payload' in e) {
      return { result: null, err: pretty(e.payload), log };
    }
    throw e;
  }
  return { result: r === undefined ? null : pretty(r), err: null, log };
}
const MAX_ITEMS = 500;

/** M1 convenience: call a world-level export of an import-free component. */
export async function transpileAndRun(componentBytes, fnName, args) {
  const inst = await instantiateComponent(componentBytes, {});
  return findExport(inst, null, fnName)(...args);
}

function toBase64(bytes) {
  let s = '';
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}
