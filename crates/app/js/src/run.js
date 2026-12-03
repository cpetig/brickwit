import { generate } from '@bytecodealliance/jco/component';
import { WASIShim } from '@bytecodealliance/preview2-shim/instantiation';

/** kebab-case WIT name -> camelCase JS name, as jco does for function names. */
export function camel(name) {
  return name.replace(/-([a-z0-9])/g, (_, c) => c.toUpperCase());
}

/** Display a value (BigInt-safe, JSON-ish). */
export function fmt(v) {
  if (typeof v === 'bigint') return v.toString();
  if (typeof v === 'string') return JSON.stringify(v);
  if (v === undefined) return '()';
  if (Array.isArray(v)) return '[' + v.map(fmt).join(', ') + ']';
  if (v && typeof v === 'object') {
    return '{' + Object.entries(v).map(([k, x]) => `${k}: ${fmt(x)}`).join(', ') + '}';
  }
  return String(v);
}

/** Default (stub) value of a WIT type given as text. */
export function defaultFor(ty) {
  if (!ty) return undefined;
  switch (ty) {
    case 's64': case 'u64': return 0n;
    case 'bool': return false;
    case 's8': case 's16': case 's32': case 'u8': case 'u16': case 'u32': case 'f32': case 'f64': return 0;
    case 'string': return '';
    case 'char': return 'a';
  }
  if (ty.startsWith('list<')) return [];
  return undefined;
}

/** Parse a user-entered string into a JS value for a WIT type. */
export function parseArg(ty, s) {
  s = String(s).trim();
  switch (ty) {
    case 's64': case 'u64': return BigInt(s === '' ? '0' : s);
    case 'bool': return s === 'true' || s === '1';
    case 'f32': case 'f64': return s === '' ? 0 : Number(s);
    case 's32': case 'u32': return s === '' ? 0 : Number(s);
    default: return s;
  }
}

function stripVersion(iface) {
  const i = iface.lastIndexOf('@');
  return i < 0 ? iface : iface.slice(0, i);
}

/**
 * Build the jco instantiation-mode import object. Verified naming (jco 1.43, see test/run.test.mjs):
 *  - interface import `ns:pkg/iface@ver`: the generated JS reads `imports["ns:pkg/iface"]`
 *    (version stripped; the generated .d.ts claims the versioned name, so both keys are set);
 *    the value is an object keyed by camelCase function names (`big-add` -> `bigAdd`);
 *  - world-level import function `my-fn`: key `my-fn` (kebab, unchanged), value `{ default: fn }`.
 * `wasi:*` interfaces come from preview2-shim where it has them, else they are stubbed.
 */
export function buildImports(imports, log) {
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
    const fn = (...args) => {
      const ret = defaultFor(f.result);
      log.push(`${label}(${args.map(fmt).join(', ')})${f.result ? ' -> ' + fmt(ret) : ''}`);
      return ret;
    };
    if (f.iface) {
      const o = obj[stripVersion(f.iface)] ?? {};
      o[camel(f.func)] = fn;
      setIface(f.iface, o);
    } else obj[f.func] = { default: fn };
  }
  return obj;
}

/** Transpile a component in memory and instantiate it against `imports` (see buildImports). */
export async function instantiateComponent(componentBytes, importObject) {
  const { files } = await generate(new Uint8Array(componentBytes), {
    name: 'component',
    instantiation: { tag: 'async' },
    noTypescript: true,
    noNodejsCompat: true,
  });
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
 * target: { iface, func, params: [{name,type}] }, args: strings, imports: FuncInfo[].
 * Returns { result: string|null, log: string[] }.
 */
export async function runComponent(componentBytes, target, args, imports) {
  const log = [];
  const inst = await instantiateComponent(componentBytes, buildImports(imports || [], log));
  const fn = findExport(inst, target.iface, target.func);
  const vals = (target.params || []).map((p, i) => parseArg(p.type, args[i] ?? ''));
  const r = await fn(...vals);
  return { result: r === undefined ? null : fmt(r), log };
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
