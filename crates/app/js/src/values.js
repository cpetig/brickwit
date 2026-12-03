// Pure value helpers (no Blockly, no jco): type-key parsing, default values and JSON <-> jco
// value conversion. Conventions are those of jco's generated bindings (see test/values.test.mjs):
//   record -> object with camelCase keys, variant -> {tag, val?}, enum -> case name string,
//   flags -> {camelFlag: bool}, option<T> -> T | undefined (option<option<T>> -> {tag, val}),
//   result<T,E> nested in a value -> {tag:'ok'|'err', val}, tuple/list -> array (numeric lists
//   are typed arrays), 64-bit ints -> BigInt, char -> 1-char string, resource (own or borrow) -> an instance of the
//   resource's class (jco: UpperCamel class, `[Symbol.dispose]` drops; see the resource helpers below),
//   stream<T> -> AsyncIterable (result: items arrive as typed-array chunks for numeric T, else one item per
//   step; parameter: any async iterable, we pass an async generator), future<T> -> Promise<T>
//   (all verified against jco 1.43 in test/async.test.mjs), list<T, N> -> array of N.

/** kebab-case WIT name -> camelCase JS name, as jco does. */
export function camel(name) {
  return name.replace(/-([a-z0-9])/g, (_, c) => c.toUpperCase());
}

const PRIMS = new Set(['bool', 's8', 's16', 's32', 's64', 'u8', 'u16', 'u32', 'u64', 'f32', 'f64', 'char', 'string']);
export const isNumericPrim = (n) => PRIMS.has(n) && n !== 'bool' && n !== 'char' && n !== 'string';
/** Primitive types the run panel edits with a plain text input. */
export const isSimple = (key) => PRIMS.has(key);

const STREAMS = new Set(['stream', 'future', 'stream-writer', 'future-writer']);

const TYPED = {
  s8: Int8Array, s16: Int16Array, s32: Int32Array, s64: BigInt64Array,
  u8: Uint8Array, u16: Uint16Array, u32: Uint32Array, u64: BigUint64Array,
  f32: Float32Array, f64: Float64Array,
};

/**
 * Parse a type key into an AST:
 * {k:'prim',n} | {k:'list',t,n?} | {k:'option',t} | {k:'borrow',t} | {k:'result',ok,err} | {k:'tuple',ts} | {k:'named',key}
 * | {k:'stream'|'future'|'stream-writer'|'future-writer', t|null} (`t` null for unit streams/futures)
 * (`borrow<K>` wraps the named resource key K; `list<T, N>` has `n` = N).
 */
export function parseType(src) {
  let i = 0;
  const ws = () => { while (src[i] === ' ') i++; };
  const ident = () => {
    const st = i;
    while (i < src.length && !',<> '.includes(src[i])) i++;
    return src.slice(st, i);
  };
  const expect = (c) => {
    ws();
    if (src[i] !== c) throw new Error(`bad type key '${src}': expected '${c}' at ${i}`);
    i++;
  };
  const one = () => {
    ws();
    const id = ident();
    if (!id) throw new Error(`bad type key '${src}'`);
    if (id === 'list') {
      expect('<'); const t = one(); ws();
      let n;
      if (src[i] === ',') { i++; ws(); n = Number(ident()); }
      expect('>');
      return n === undefined ? { k: id, t } : { k: id, t, n };
    }
    if (id === 'option' || id === 'borrow') {
      expect('<'); const t = one(); expect('>');
      return { k: id, t };
    }
    if (STREAMS.has(id)) {
      ws();
      if (src[i] !== '<') return { k: id, t: null };
      i++; const t = one(); expect('>');
      return { k: id, t };
    }
    if (id === 'tuple') {
      expect('<'); const ts = [one()];
      ws();
      while (src[i] === ',') { i++; ts.push(one()); ws(); }
      expect('>');
      return { k: 'tuple', ts };
    }
    if (id === 'result') {
      ws();
      if (src[i] !== '<') return { k: 'result', ok: null, err: null };
      i++; ws();
      let ok = null, err = null;
      if (src[i] === '_') { i++; } else ok = one();
      ws();
      if (src[i] === ',') { i++; err = one(); }
      expect('>');
      return { k: 'result', ok, err };
    }
    if (PRIMS.has(id)) return { k: 'prim', n: id };
    return { k: 'named', key: id };
  };
  const t = one();
  ws();
  if (i < src.length) throw new Error(`bad type key '${src}': trailing '${src.slice(i)}'`);
  return t;
}

/** Parse a resource function name: `[constructor]foo` / `[method]foo.bar` / `[static]foo.baz`. */
export function parseResourceFunc(func) {
  let m = /^\[constructor\](.+)$/.exec(func);
  if (m) return { kind: 'constructor', resource: m[1], name: null };
  m = /^\[(method|static)\]([^.]+)\.(.+)$/.exec(func);
  return m ? { kind: m[1], resource: m[2], name: m[3] } : null;
}

/**
 * `stream<T>` / `future<T>` (readable ends, the only ones in WIT signatures): { kind, elem: AST|null, numeric }, else null.
 * `numeric`: jco delivers stream items as typed-array chunks (the element type is a number primitive).
 */
export function streamInfo(key) {
  if (!key) return null;
  let a;
  try { a = typeof key === 'string' ? parseType(key) : key; } catch { return null; }
  if (a.k !== 'stream' && a.k !== 'future') return null;
  return { kind: a.k, elem: a.t, numeric: !!a.t && a.t.k === 'prim' && isNumericPrim(a.t.n) };
}

/** Items of one value a jco stream iterator yielded (numeric element types arrive as typed-array chunks). */
export function chunkItems(info, v) {
  if (info?.numeric) return ArrayBuffer.isView(v) ? Array.from(v) : [v];
  return [v];
}

export const isAsyncIterable = (v) => !!v && typeof v === 'object' && typeof v[Symbol.asyncIterator] === 'function';

// Stub streams (default value of `stream<T>`): N items, one every STREAM_PERIOD_MS.
export const STREAM_PERIOD_MS = 100;
let stubItems = 3;
/** Number of items stub streams produce from now on (see run.js `setStreamCounts`). */
export const setStubItems = (n) => { stubItems = Math.max(0, Math.floor(Number(n)) || 0); };

async function* stubStream(elem, types, n, period) {
  for (let i = 0; i < n; i++) {
    await new Promise((r) => setTimeout(r, period));
    yield elem ? dv(elem, types, false, null) : null; // unit items are `null` (undefined breaks the stream)
  }
}
/** An async generator yielding the given (already converted) items (a fresh stream for a parameter). */
async function* streamOf(items) { for (const x of items) yield x; }

// ---- resources ---------------------------------------------------------------------------------------
// jco conventions (verified in test/resources.test.mjs): a WIT resource `my-box` is a JS class `MyBox` (UpperCamel);
// the constructor is `new MyBox(..)`, methods are camelCase instance methods, statics are static methods, and the
// handle is dropped by `[Symbol.dispose]()`. Instances carry an own symbol property whose description is 'handle'.
// We number resource objects per resource name (`counter #1`) for display, in call logs and in stored outputs.
const STUB = Symbol('stub');
const ids = new WeakMap(); // object -> { name, id }
const counters = new Map(); // name -> last id
const byId = new Map(); // `${name}#${id}` -> object (the session's live resource objects)

/** WIT resource name -> JS class name (jco: UpperCamel). */
export const upperCamel = (name) => {
  const c = camel(name);
  return c.charAt(0).toUpperCase() + c.slice(1);
};
const kebab = (cls) => cls.replace(/([a-z0-9])([A-Z])/g, '$1-$2').toLowerCase();

/** True for resource objects: jco handles (own 'handle' symbol) and our stubs. */
export function isResource(v) {
  if (!v || typeof v !== 'object' || Array.isArray(v) || ArrayBuffer.isView(v)) return false;
  return STUB in v || Object.getOwnPropertySymbols(v).some((s) => s.description === 'handle');
}

/** Number a resource object (once); `name` = WIT resource name (default: derived from the class name). */
export function resourceInfo(v, name) {
  let r = ids.get(v);
  if (!r) {
    const n = name ?? v[STUB] ?? kebab(v.constructor?.name || 'resource');
    r = { name: n, id: (counters.get(n) ?? 0) + 1 };
    counters.set(n, r.id);
    ids.set(v, r);
    byId.set(`${r.name}#${r.id}`, v);
  }
  return r;
}
export const markStub = (v, name) => { Object.defineProperty(v, STUB, { value: name }); return resourceInfo(v, name); };
/** `counter #3`, the display text of a resource object (wrapped in <> by callers). */
export const resourceText = (v) => { const r = resourceInfo(v); return `${r.name} #${r.id}`; };
/** Forget all numbering and live objects (a new instance of the designed component starts a new session). */
export function resetResources() { counters.clear(); byId.clear(); }
/** The live object for a stored `{ $resource, id }`, or undefined. */
export const lookupResource = (name, id) => byId.get(`${name}#${id}`);

/** Type definition (from Analysis.types) of a named AST node, else null. */
function def(ast, types) {
  if (ast.k !== 'named') return null;
  const d = types?.[ast.key];
  if (!d) throw new Error(`unknown type '${ast.key}'`);
  return d;
}

/** Default value of a type key in jco conventions. `top`: a `result` becomes its ok value (stub return). */
export function defaultValue(key, types, top = false, make = null) {
  return dv(typeof key === 'string' ? parseType(key) : key, types, top, make);
}
function dv(a, types, top, make) {
  switch (a.k) {
    case 'prim':
      switch (a.n) {
        case 's64': case 'u64': return 0n;
        case 'bool': return false;
        case 'string': return '';
        case 'char': return 'a';
        default: return 0;
      }
    case 'list': {
      const n = a.n ?? 0;
      if (a.t.k === 'prim' && TYPED[a.t.n]) return new TYPED[a.t.n](n);
      return Array.from({ length: n }, () => dv(a.t, types, false, make));
    }
    case 'stream': return stubStream(a.t, types, stubItems, STREAM_PERIOD_MS);
    case 'future': return Promise.resolve(a.t ? dv(a.t, types, false, make) : undefined);
    case 'stream-writer': case 'future-writer': return null;
    case 'option': return a.t.k === 'option' ? { tag: 'none' } : undefined;
    case 'result': {
      const v = a.ok ? dv(a.ok, types, false, make) : undefined;
      return top ? v : { tag: 'ok', val: v };
    }
    case 'tuple': return a.ts.map((t) => dv(t, types, false, make));
    case 'named': {
      const d = def(a, types);
      switch (d.kind) {
        case 'record': return Object.fromEntries(d.fields.map((f) => [camel(f.name), dv(parseType(f.type), types, false, make)]));
        case 'variant': {
          const c = d.cases[0];
          return c.type ? { tag: c.name, val: dv(parseType(c.type), types, false, make) } : { tag: c.name };
        }
        case 'enum': return d.cases[0];
        case 'flags': return Object.fromEntries(d.flags.map((f) => [camel(f), false]));
        case 'resource': return make ? make(a.key) : null;
        default: throw new Error(`unsupported type kind '${d.kind}'`);
      }
    }
    case 'borrow': return dv(a.t, types, top, make);
  }
  throw new Error('bad type');
}

/** BigInt-safe pretty JSON of a jco value (typed arrays -> arrays, undefined -> null). */
export function pretty(v, indent = 2) {
  const s = JSON.stringify(v, (_, x) => {
    if (typeof x === 'bigint') return '\u0000' + x;
    if (x === undefined) return null;
    if (isResource(x)) return '\u0000<' + resourceText(x) + '>';
    if (isAsyncIterable(x)) return '\u0000<stream>';
    if (x instanceof Promise) return '\u0000<future>';
    if (ArrayBuffer.isView(x)) return Array.from(x);
    if (typeof x === 'number' && !Number.isFinite(x)) return '\u0000' + String(x);
    return x;
  }, indent);
  return s.replace(/"\\u0000([^"]*)"/g, '$1');
}

/** Default value of a type as pretty JSON text (placeholder for the run panel). */
export function defaultText(key, types) {
  const si = streamInfo(key);
  if (si?.kind === 'stream') return '[]'; // a JSON array of items
  if (si?.kind === 'future') return si.elem ? pretty(defaultValue(si.elem, types)) : '';
  return pretty(defaultValue(key, types));
}

const fail = (path, msg) => { throw new Error(`${path || 'value'}: ${msg}`); };

function toBig(path, j) {
  if (typeof j === 'bigint') return j;
  if (typeof j === 'number' && Number.isInteger(j)) return BigInt(j);
  if (typeof j === 'string' && /^-?\d+$/.test(j.trim())) return BigInt(j.trim());
  return fail(path, `expected an integer, got ${JSON.stringify(j)}`);
}

/** Convert a parsed-JSON value to the jco value of a type (lenient: missing fields get defaults). */
export function coerce(key, j, types, path = '') {
  return co(typeof key === 'string' ? parseType(key) : key, j, types, path);
}
function co(a, j, types, path) {
  switch (a.k) {
    case 'prim':
      switch (a.n) {
        case 's64': case 'u64': return toBig(path, j);
        case 'bool':
          if (typeof j !== 'boolean') fail(path, 'expected true or false');
          return j;
        case 'string':
          if (typeof j !== 'string') fail(path, 'expected a string');
          return j;
        case 'char':
          if (typeof j !== 'string' || [...j].length !== 1) fail(path, 'expected a one-character string');
          return j;
        default: {
          const n = typeof j === 'string' && j.trim() !== '' ? Number(j) : j;
          if (typeof n !== 'number' || Number.isNaN(n)) fail(path, `expected a number, got ${JSON.stringify(j)}`);
          return n;
        }
      }
    case 'stream': {
      if (!Array.isArray(j)) fail(path, 'expected a JSON array of items (written into a fresh stream)');
      return streamOf(j.map((x, i) => (a.t ? co(a.t, x, types, `${path}[${i}]`) : null)));
    }
    case 'future': return Promise.resolve(a.t ? co(a.t, j, types, path) : undefined);
    case 'stream-writer': case 'future-writer': return fail(path, 'writable ends cannot be passed');
    case 'list': {
      if (!Array.isArray(j)) fail(path, 'expected an array');
      if (a.n !== undefined && j.length !== a.n) fail(path, `expected an array of exactly ${a.n} items`);
      const items = j.map((x, i) => co(a.t, x, types, `${path}[${i}]`));
      return a.t.k === 'prim' && TYPED[a.t.n] ? TYPED[a.t.n].from(items) : items;
    }
    case 'tuple':
      if (!Array.isArray(j) || j.length !== a.ts.length) fail(path, `expected an array of ${a.ts.length}`);
      return a.ts.map((t, i) => co(t, j[i], types, `${path}[${i}]`));
    case 'option':
      if (a.t.k === 'option') {
        if (j == null) return { tag: 'none' };
        if (j.tag === 'none') return { tag: 'none' };
        if (j.tag === 'some') return { tag: 'some', val: co(a.t, j.val ?? null, types, path + '.val') };
        return fail(path, 'expected {"tag":"none"} or {"tag":"some","val":...}');
      }
      return j == null ? undefined : co(a.t, j, types, path);
    case 'result': {
      if (!j || (j.tag !== 'ok' && j.tag !== 'err')) fail(path, 'expected {"tag":"ok"|"err","val":...}');
      const t = j.tag === 'ok' ? a.ok : a.err;
      return t ? { tag: j.tag, val: co(t, j.val, types, path + '.val') } : { tag: j.tag };
    }
    case 'borrow': return co(a.t, j, types, path);
    case 'named': {
      const d = def(a, types);
      if (d.kind === 'resource') {
        // Resources only exist as live objects of this session; stored outputs refer to them as { $resource, id }.
        const o = j && typeof j === 'object' ? lookupResource(j.$resource, j.id) ?? (isResource(j) ? j : undefined) : undefined;
        if (!o) fail(path, `resource: run again (the ${d.name} object is gone, e.g. after a reload or rebuild)`);
        return o;
      }
      if (d.kind === 'enum') {
        if (!d.cases.includes(j)) fail(path, `expected one of ${d.cases.map((c) => JSON.stringify(c)).join(', ')}`);
        return j;
      }
      if (d.kind === 'flags') {
        if (j == null) return {};
        if (typeof j !== 'object' || Array.isArray(j)) fail(path, 'expected an object {flag: bool}');
        return Object.fromEntries(d.flags.map((f) => [camel(f), !!(j[camel(f)] ?? j[f])]));
      }
      if (d.kind === 'record') {
        if (!j || typeof j !== 'object' || Array.isArray(j)) fail(path, 'expected an object');
        return Object.fromEntries(d.fields.map((f) => {
          const ft = parseType(f.type);
          const given = camel(f.name) in j ? j[camel(f.name)] : f.name in j ? j[f.name] : undefined;
          const p = `${path}.${camel(f.name)}`;
          return [camel(f.name), given === undefined && ft.k !== 'option' ? dv(ft, types, false) : co(ft, given, types, p)];
        }));
      }
      if (d.kind === 'variant') {
        const c = j && d.cases.find((c) => c.name === j.tag);
        if (!c) fail(path, `expected {"tag": one of ${d.cases.map((c) => JSON.stringify(c.name)).join(', ')}, "val": ...}`);
        return c.type ? { tag: c.name, val: co(parseType(c.type), j.val, types, path + '.val') } : { tag: c.name };
      }
      return fail(path, `unsupported type kind '${d.kind}'`);
    }
  }
  return fail(path, 'bad type');
}

/** True if values of this type contain a resource handle (own or borrow), directly or nested. */
export function containsResource(key, types, seen = new Set()) {
  let a;
  try { a = typeof key === 'string' ? parseType(key) : key; } catch { return false; }
  switch (a.k) {
    case 'borrow': return true;
    case 'list': case 'option': return containsResource(a.t, types, seen);
    case 'stream': case 'future': return !!a.t && containsResource(a.t, types, seen);
    case 'tuple': return a.ts.some((t) => containsResource(t, types, seen));
    case 'result': return !!((a.ok && containsResource(a.ok, types, seen)) || (a.err && containsResource(a.err, types, seen)));
    case 'named': {
      const d = types?.[a.key];
      if (!d) return false;
      if (d.kind === 'resource') return true;
      if (seen.has(a.key)) return false;
      seen.add(a.key);
      if (d.kind === 'record') return d.fields.some((f) => containsResource(f.type, types, seen));
      if (d.kind === 'variant') return d.cases.some((c) => c.type && containsResource(c.type, types, seen));
      return false;
    }
    default: return false;
  }
}

/**
 * Parse text entered in the run panel. Plain primitives are entered as plain text (strings raw);
 * anything else is JSON (empty text = the type's default value).
 */
export function parseArg(key, text, types) {
  if (containsResource(key, types)) {
    throw new Error(`a parameter of type ${key} holds a resource handle and cannot be entered here: run this export from the notebook`);
  }
  const s = String(text ?? '');
  const t = s.trim();
  switch (key) {
    case 's8': case 's16': case 's32': case 'u8': case 'u16': case 'u32': case 'f32': case 'f64':
      return t === '' ? 0 : coerce(key, t, types);
    case 's64': case 'u64': return t === '' ? 0n : coerce(key, t, types);
    case 'bool': return t === 'true' || t === '1';
    case 'string': return s;
    case 'char': return s === '' ? 'a' : coerce(key, s, types);
  }
  const si = streamInfo(key);
  if (t === '') return si?.kind === 'stream' ? coerce(key, [], types) : defaultValue(key, types);
  let j;
  try { j = JSON.parse(t, (_, x) => x); } catch (e) { throw new Error(`invalid JSON for ${key}: ${e.message}`); }
  return coerce(key, j, types);
}

/** Compact one-line display for the call log (BigInt-safe). */
export function fmt(v) {
  if (typeof v === 'bigint') return v.toString();
  if (typeof v === 'string') return JSON.stringify(v);
  if (v === undefined) return '()';
  if (isResource(v)) return '<' + resourceText(v) + '>';
  if (isAsyncIterable(v)) return '<stream>';
  if (v instanceof Promise) return '<future>';
  if (ArrayBuffer.isView(v)) return '[' + Array.from(v, fmt).join(', ') + ']';
  if (Array.isArray(v)) return '[' + v.map(fmt).join(', ') + ']';
  if (v && typeof v === 'object') return '{' + Object.entries(v).map(([k, x]) => `${k}: ${fmt(x)}`).join(', ') + '}';
  return String(v);
}
