// Type-driven visualization of stored cell outputs (JSON in nested jco conventions, see notebook.js toJson).
import uPlot from 'uplot';
import uplotCss from 'uplot/dist/uPlot.min.css?inline';
import { marked } from 'marked';
import { camel, isNumericPrim, lookupResource, parseType } from './values.js';

let cssDone = false;
function ensureCss() {
  if (cssDone || typeof document === 'undefined') return;
  cssDone = true;
  const st = document.createElement('style');
  st.textContent = uplotCss;
  document.head.append(st);
}

const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
};

/** Compact one-line text of a JSON value. */
export function compact(v) {
  if (v === null || v === undefined) return 'none';
  if (typeof v === 'object' && '$resource' in v) return `<${v.$resource} #${v.id}>`;
  if (typeof v === 'string') return JSON.stringify(v);
  if (Array.isArray(v)) return '[' + v.map(compact).join(', ') + ']';
  if (typeof v === 'object') {
    if ('tag' in v) return v.val === undefined ? String(v.tag) : `${v.tag}(${compact(v.val)})`;
    return '{' + Object.entries(v).map(([k, x]) => `${k}: ${compact(x)}`).join(', ') + '}';
  }
  return String(v);
}

/** Collapsible, BigInt-safe JSON tree (values are already JSON-safe). */
export function jsonTree(v, key, open = true) {
  const isObj = v && typeof v === 'object';
  if (!isObj) {
    const row = el('div', 'jt-leaf');
    if (key !== undefined) row.append(el('span', 'jt-key', key + ': '));
    row.append(el('span', 'jt-' + (v === null ? 'null' : typeof v), v === null ? 'null' : JSON.stringify(v)));
    return row;
  }
  const d = el('details', 'jt');
  d.open = open;
  const entries = Array.isArray(v) ? v.map((x, i) => [String(i), x]) : Object.entries(v);
  const s = el('summary');
  if (key !== undefined) s.append(el('span', 'jt-key', key + ': '));
  s.append(el('span', 'jt-sum', Array.isArray(v) ? `[${entries.length}]` : `{${entries.length}}`));
  d.append(s);
  const MAX = 200;
  entries.slice(0, MAX).forEach(([k, x]) => d.append(jsonTree(x, k, entries.length <= 8 && open)));
  if (entries.length > MAX) d.append(el('div', 'jt-more', `... ${entries.length - MAX} more`));
  return d;
}

function badge(text, kind) {
  return el('span', 'badge badge-' + (kind || 'tag'), text);
}

function table(cols, rows, sortable) {
  const t = el('table', 'viz-table');
  const head = el('tr');
  let sort = { col: -1, dir: 1 };
  const body = el('tbody');
  const draw = () => {
    body.replaceChildren();
    let rs = rows.map((r, i) => ({ r, i }));
    if (sort.col >= 0) {
      rs.sort((a, b) => {
        const x = a.r[sort.col], y = b.r[sort.col];
        const c = typeof x === 'number' && typeof y === 'number' ? x - y : compact(x).localeCompare(compact(y), undefined, { numeric: true });
        return c * sort.dir || a.i - b.i;
      });
    }
    for (const { r } of rs.slice(0, 500)) {
      const tr = el('tr');
      r.forEach((c) => tr.append(el('td', typeof c === 'number' ? 'num' : '', typeof c === 'string' ? c : compact(c))));
      body.append(tr);
    }
    if (rows.length > 500) body.append(el('tr', '', `... ${rows.length - 500} more rows`));
  };
  cols.forEach((c, i) => {
    const th = el('th', sortable ? 'sortable' : '', c);
    if (sortable) {
      th.addEventListener('click', () => {
        sort = { col: i, dir: sort.col === i ? -sort.dir : 1 };
        head.querySelectorAll('th').forEach((h, j) => h.classList.toggle('sorted', j === i));
        th.dataset.dir = sort.dir > 0 ? 'asc' : 'desc';
        draw();
      });
    }
    head.append(th);
  });
  const thead = el('thead');
  thead.append(head);
  t.append(thead, body);
  draw();
  return t;
}

function chart(values, label) {
  ensureCss();
  const box = el('div', 'viz-chart');
  const ys = values.map((x) => Number(x));
  const xs = ys.map((_, i) => i);
  const bars = ys.length <= 64;
  const stroke = '#3b2f63';
  // uPlot needs a laid-out parent for its size; fixed width keeps it simple and testable.
  const opts = {
    width: 560, height: 220, legend: { show: false }, cursor: { show: true },
    // Bars are centred on their index: pad the x range by half a slot so the first and last bar are not clipped.
    scales: { x: { time: false, ...(bars ? { range: (_u, min, max) => [min - 0.5, max + 0.5] } : {}) } },
    axes: [{ label: 'index' }, { label }],
    series: [{}, bars
      ? { stroke, fill: 'rgba(59,47,99,0.55)', paths: uPlot.paths.bars({ size: [0.7, 80] }), points: { show: false } }
      : { stroke, width: 2, points: { show: ys.length <= 200 } }],
  };
  const make = () => new uPlot(opts, [xs, ys], box);
  try { make(); } catch (e) { box.textContent = 'chart failed: ' + e.message; }
  return box;
}

const defOf = (a, types) => (a.k === 'named' ? types[a.key] : null);

/** Render `json` of type `key` into a new element. */
export function renderValue(key, json, types) {
  let a;
  try { a = parseType(key); } catch { return jsonTree(json); }
  const root = el('div', 'viz');
  try { root.append(render(a, json, types, true)); } catch (e) { root.append(jsonTree(json)); }
  return root;
}

/** Badge `resource counter #3`; "resource: run again" if the object is gone (reload, rebuild). */
function resourceBadge(j) {
  const w = el('span', 'viz-resource');
  w.append(badge(`resource ${j.$resource} #${j.id}`, 'resource'));
  if (!lookupResource(j.$resource, j.id)) w.append(' ', el('span', 'viz-stale', 'resource: run again'));
  return w;
}

function render(a, j, types, top) {
  if (j && typeof j === 'object' && '$resource' in j) return resourceBadge(j);
  switch (a.k) {
    case 'prim': {
      const s = el('span', 'viz-prim viz-' + (a.n === 'string' ? 'string' : a.n === 'bool' ? 'bool' : 'num'));
      s.textContent = a.n === 'string' || a.n === 'char' ? JSON.stringify(j) : String(j);
      return s;
    }
    case 'list': {
      if (a.t.k === 'prim' && isNumericPrim(a.t.n) && Array.isArray(j)) {
        const w = el('div', 'viz-list');
        if (j.length) w.append(chart(j, a.t.n));
        w.append(table(['#', 'value'], j.map((x, i) => [i, x]), true));
        return w;
      }
      const d = a.t.k === 'named' ? types[a.t.key] : null;
      if (d && d.kind === 'record' && Array.isArray(j)) {
        const cols = d.fields.map((f) => f.name);
        return table(['#', ...cols], j.map((r, i) => [i, ...d.fields.map((f) => r[camel(f.name)])]), true);
      }
      return jsonTree(j);
    }
    case 'stream': {
      // A stream result is stored as the array of its items.
      if (!Array.isArray(j)) return jsonTree(j);
      const w = el('div', 'viz-stream');
      w.append(badge(`stream: ${j.length} item${j.length === 1 ? '' : 's'}`, 'ok'));
      if (a.t) w.append(render({ k: 'list', t: a.t }, j, types, true));
      return w;
    }
    case 'future': return a.t ? render(a.t, j, types, top) : badge('future resolved', 'ok');
    case 'option': {
      const w = el('span', 'viz-variant');
      if (j === null || j === undefined || (a.t.k === 'option' && j.tag === 'none')) { w.append(badge('none', 'none')); return w; }
      if (a.t.k === 'option') { w.append(badge('some'), ' ', render(a.t, j.val, types)); return w; }
      w.append(badge('some'), ' ', render(a.t, j, types));
      return w;
    }
    case 'result': {
      const w = el('span', 'viz-variant');
      const t = j.tag === 'ok' ? a.ok : a.err;
      w.append(badge(j.tag, j.tag === 'ok' ? 'ok' : 'err'));
      if (t) w.append(' ', render(t, j.val, types));
      return w;
    }
    case 'named': {
      const d = defOf(a, types);
      if (!d) return jsonTree(j);
      if (d.kind === 'enum') return badge(String(j));
      if (d.kind === 'flags') {
        const w = el('span', 'viz-flags');
        const on = d.flags.filter((f) => j && j[camel(f)]);
        if (!on.length) w.append(badge('(none)', 'none'));
        on.forEach((f) => w.append(badge(f), ' '));
        return w;
      }
      if (d.kind === 'variant') {
        const w = el('span', 'viz-variant');
        w.append(badge(j.tag));
        const c = d.cases.find((x) => x.name === j.tag);
        if (c && c.type) w.append(' ', render(parseType(c.type), j.val, types));
        return w;
      }
      if (d.kind === 'record') {
        if (!top) { const s = el('span', 'viz-inline', compact(j)); return s; }
        return table(['field', 'value'], d.fields.map((f) => [f.name, j[camel(f.name)]]), false);
      }
      return jsonTree(j);
    }
    default:
      return jsonTree(j);
  }
}

// ---- markdown ------------------------------------------------------------------------------------
const BAD_TAGS = new Set(['SCRIPT', 'IFRAME', 'OBJECT', 'EMBED', 'STYLE', 'LINK', 'META', 'BASE', 'FORM']);

/** Render markdown to a sanitized HTML string (scripts, event handlers and javascript: URLs removed). */
export function renderMarkdown(text) {
  const tpl = document.createElement('template');
  tpl.innerHTML = marked.parse(text || '', { async: false });
  const walk = (node) => {
    for (const c of [...node.children]) {
      if (BAD_TAGS.has(c.tagName)) { c.remove(); continue; }
      for (const at of [...c.attributes]) {
        if (/^on/i.test(at.name) || (/^(href|src|xlink:href|action)$/i.test(at.name) && /^\s*(javascript|data):/i.test(at.value))) c.removeAttribute(at.name);
      }
      walk(c);
    }
  };
  walk(tpl.content);
  const div = document.createElement('div');
  div.append(tpl.content);
  return div.innerHTML;
}
