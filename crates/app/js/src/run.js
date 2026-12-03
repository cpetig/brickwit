import { generate } from '@bytecodealliance/jco/component';
import { WASIShim } from '@bytecodealliance/preview2-shim/instantiation';

import { camel, defaultValue, fmt, parseArg, pretty } from './values.js';

export { camel, fmt, parseArg, pretty };

/** Default (stub) return value of a WIT type key (`result` -> its ok value). */
export function defaultFor(ty, types) {
  return ty ? defaultValue(ty, types, true) : undefined;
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
    const label = f.iface ? `${f.iface}.${f.func}` : f.func;
    const fn = stubFn(label, f.result, types, log);
    if (f.iface) {
      const o = obj[stripVersion(f.iface)] ?? {};
      o[camel(f.func)] = fn;
      setIface(f.iface, o);
    } else obj[f.func] = { default: fn };
  }
  return obj;
}

function stubFn(label, resultType, types, log) {
  return (...args) => {
    const ret = defaultFor(resultType, types);
    log.push(`${label}(${args.map(fmt).join(', ')})${resultType ? ' -> ' + fmt(ret) : ''}`);
    return ret;
  };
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

/** Look up an exported function: world-level `calc` or `inst[iface][camel(func)]`. */
export function findExport(inst, iface, func) {
  const ns = iface && (inst[iface] ?? inst[stripVersion(iface)]);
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
