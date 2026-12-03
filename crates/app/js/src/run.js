import { generate } from '@bytecodealliance/jco/component';
import { WASIShim } from '@bytecodealliance/preview2-shim/instantiation';

import { camel, parseResourceFunc, defaultValue, fmt, markStub, parseArg, pretty, resetResources, resourceInfo, upperCamel } from './values.js';

export { camel, fmt, parseArg, parseResourceFunc, pretty };

/** Default (stub) return value of a WIT type key (`result` -> its ok value); `make(key)` creates stub resources. */
export function defaultFor(ty, types, make = null) {
  return ty ? defaultValue(ty, types, true, make) : undefined;
}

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
      if (rf.kind === 'method') {
        C.prototype[camel(rf.name)] = function (...args) {
          return stubCall(`${rname}#${resourceInfo(this, rname).id}.${rf.name}`, args, f.result, types, log, make);
        };
      } else if (rf.kind === 'static') {
        C[camel(rf.name)] = (...args) => stubCall(`${rname}.${rf.name}`, args, f.result, types, log, make);
      }
      continue;
    }
    const label = f.iface ? `${f.iface}.${f.func}` : f.func;
    const fn = stubFn(label, f.result, types, log, make);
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

function stubCall(label, args, resultType, types, log, make) {
  const ret = defaultFor(resultType, types, make);
  log.push(`${label}(${args.map(fmt).join(', ')})${resultType ? ' -> ' + fmt(ret) : ''}`);
  return ret;
}

function stubFn(label, resultType, types, log, make = null) {
  return (...args) => stubCall(label, args, resultType, types, log, make);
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
  const url = 'data:text/javascript;base64,' + toBase64(byName.get(jsKey));
  const mod = await import(/* @vite-ignore */ url);
  return mod.instantiate(async (path) => {
    const bytes = byName.get(path);
    if (!bytes) throw new Error('missing core module ' + path);
    return WebAssembly.compile(bytes);
  }, importObject);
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
 * Run one export against stub/wasi imports.
 * target: { iface, func, params: [{name,type}], result }, args: strings (see parseArg), imports: FuncInfo[]
 * (the imports to stub), types: Analysis.types.
 * Returns { result: pretty JSON text | null, err: pretty JSON text | null, log }.
 * `err`: an export returning `result<_, E>` reports err by throwing (jco ComponentError, `.payload` = E).
 */
export async function runComponent(componentBytes, target, args, imports, types = {}) {
  const log = [];
  resetResources();
  const inst = await instantiateComponent(componentBytes, buildImports(imports || [], log, types), log);
  const fn = findExport(inst, target.iface, target.func);
  const vals = (target.params || []).map((p, i) => parseArg(p.type, args[i] ?? '', types));
  let r;
  try {
    r = await fn(...vals);
  } catch (e) {
    if (typeof target.result === 'string' && target.result.startsWith('result') && e && typeof e === 'object' && 'payload' in e) {
      return { result: null, err: pretty(e.payload), log };
    }
    throw e;
  }
  return { result: r === undefined ? null : pretty(r), err: null, log };
}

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
