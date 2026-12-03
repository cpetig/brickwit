// Pure value helpers (no Blockly, no jco): type-key parsing, default values and JSON <-> jco
// value conversion. Conventions are those of jco's generated bindings (see test/values.test.mjs):
//   record -> object with camelCase keys, variant -> {tag, val?}, enum -> case name string,
//   flags -> {camelFlag: bool}, option<T> -> T | undefined (option<option<T>> -> {tag, val}),
//   result<T,E> nested in a value -> {tag:'ok'|'err', val}, tuple/list -> array (numeric lists
//   are typed arrays), 64-bit ints -> BigInt, char -> 1-char string.

/** kebab-case WIT name -> camelCase JS name, as jco does. */
export function camel(name) {
  return name.replace(/-([a-z0-9])/g, (_, c) => c.toUpperCase());
}

const PRIMS = new Set(['bool', 's8', 's16', 's32', 's64', 'u8', 'u16', 'u32', 'u64', 'f32', 'f64', 'char', 'string']);
export const isNumericPrim = (n) => PRIMS.has(n) && n !== 'bool' && n !== 'char' && n !== 'string';
/** Primitive types the run panel edits with a plain text input. */
export const isSimple = (key) => PRIMS.has(key);

const TYPED = {
  s8: Int8Array, s16: Int16Array, s32: Int32Array, s64: BigInt64Array,
  u8: Uint8Array, u16: Uint16Array, u32: Uint32Array, u64: BigUint64Array,
  f32: Float32Array, f64: Float64Array,
};

/**
 * Parse a type key into an AST:
 * {k:'prim',n} | {k:'list',t} | {k:'option',t} | {k:'result',ok,err} | {k:'tuple',ts} | {k:'named',key}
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
    if (id === 'list' || id === 'option') {
      expect('<'); const t = one(); expect('>');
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

/** Type definition (from Analysis.types) of a named AST node, else null. */
function def(ast, types) {
  if (ast.k !== 'named') return null;
  const d = types?.[ast.key];
  if (!d) throw new Error(`unknown type '${ast.key}'`);
  return d;
}

/** Default value of a type key in jco conventions. `top`: a `result` becomes its ok value (stub return). */
export function defaultValue(key, types, top = false) {
  return dv(typeof key === 'string' ? parseType(key) : key, types, top);
}
function dv(a, types, top) {
  switch (a.k) {
    case 'prim':
      switch (a.n) {
        case 's64': case 'u64': return 0n;
        case 'bool': return false;
        case 'string': return '';
        case 'char': return 'a';
        default: return 0;
      }
    case 'list': return a.t.k === 'prim' && TYPED[a.t.n] ? new TYPED[a.t.n](0) : [];
    case 'option': return a.t.k === 'option' ? { tag: 'none' } : undefined;
    case 'result': {
      const v = a.ok ? dv(a.ok, types, false) : undefined;
      return top ? v : { tag: 'ok', val: v };
    }
    case 'tuple': return a.ts.map((t) => dv(t, types, false));
    case 'named': {
      const d = def(a, types);
      switch (d.kind) {
        case 'record': return Object.fromEntries(d.fields.map((f) => [camel(f.name), dv(parseType(f.type), types, false)]));
        case 'variant': {
          const c = d.cases[0];
          return c.type ? { tag: c.name, val: dv(parseType(c.type), types, false) } : { tag: c.name };
        }
        case 'enum': return d.cases[0];
        case 'flags': return Object.fromEntries(d.flags.map((f) => [camel(f), false]));
        default: throw new Error(`unsupported type kind '${d.kind}'`);
      }
    }
  }
  throw new Error('bad type');
}

/** BigInt-safe pretty JSON of a jco value (typed arrays -> arrays, undefined -> null). */
export function pretty(v, indent = 2) {
  const s = JSON.stringify(v, (_, x) => {
    if (typeof x === 'bigint') return '\u0000' + x;
    if (x === undefined) return null;
    if (ArrayBuffer.isView(x)) return Array.from(x);
    if (typeof x === 'number' && !Number.isFinite(x)) return '\u0000' + String(x);
    return x;
  }, indent);
  return s.replace(/"\\u0000(-?\w+)"/g, '$1');
}

/** Default value of a type as pretty JSON text (placeholder for the run panel). */
export function defaultText(key, types) {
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
    case 'list': {
      if (!Array.isArray(j)) fail(path, 'expected an array');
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
    case 'named': {
      const d = def(a, types);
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

/**
 * Parse text entered in the run panel. Plain primitives are entered as plain text (strings raw);
 * anything else is JSON (empty text = the type's default value).
 */
export function parseArg(key, text, types) {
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
  if (t === '') return defaultValue(key, types);
  let j;
  try { j = JSON.parse(t, (_, x) => x); } catch (e) { throw new Error(`invalid JSON for ${key}: ${e.message}`); }
  return coerce(key, j, types);
}

/** Compact one-line display for the call log (BigInt-safe). */
export function fmt(v) {
  if (typeof v === 'bigint') return v.toString();
  if (typeof v === 'string') return JSON.stringify(v);
  if (v === undefined) return '()';
  if (ArrayBuffer.isView(v)) return '[' + Array.from(v, fmt).join(', ') + ']';
  if (Array.isArray(v)) return '[' + v.map(fmt).join(', ') + ']';
  if (v && typeof v === 'object') return '{' + Object.entries(v).map(([k, x]) => `${k}: ${fmt(x)}`).join(', ') + '}';
  return String(v);
}
