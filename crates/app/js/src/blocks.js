// M3 blocks: all `cm_*` value/record/variant/list/text blocks, shaped from Analysis.types.
// Inputs are positional (ITEM0.., FIELD0.., DO0..) and every block that depends on a type stores
// its type key in `extraState.type` (see docs/m3-spec.md).
import * as Blockly from 'blockly';
import { loops } from 'blockly/blocks';
import { parseType } from './values.js';

/** Named type table (Analysis.types) and suggested variable types (Analysis.variable_types). */
export const typeInfo = { types: {}, variableTypes: [] };
export function setTypeInfo(types, variableTypes) {
  typeInfo.types = types || {};
  typeInfo.variableTypes = variableTypes || [];
}

/** Colour of the async blocks (streams, futures, select). */
export const ASYNC_HUE = 300;

export function hue(name) {
  let h = 0;
  for (const c of name || 'world') h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return h % 360;
}

// ---- type helpers -----------------------------------------------------------------------------
/** Short display text of a type key: named types lose their interface prefix. */
export function typeLabel(key) {
  try { return label(parseType(key)); } catch { return key; }
}
function label(a) {
  switch (a.k) {
    case 'prim': return a.n;
    case 'list': return a.n === undefined ? `list<${label(a.t)}>` : `list<${label(a.t)}, ${a.n}>`;
    case 'option': case 'borrow': return `${a.k}<${label(a.t)}>`;
    case 'stream': case 'future': case 'stream-writer': case 'future-writer': return a.t ? `${a.k}<${label(a.t)}>` : a.k;
    case 'tuple': return `tuple<${a.ts.map(label).join(', ')}>`;
    case 'result': return a.ok || a.err ? `result<${a.ok ? label(a.ok) : '_'}${a.err ? ', ' + label(a.err) : ''}>` : 'result';
    default: return typeInfo.types[a.key]?.name ?? a.key.split('#').pop();
  }
}
/** Key text of an AST node (inverse of parseType, for element/payload types). */
export function keyOf(a) {
  switch (a.k) {
    case 'prim': return a.n;
    case 'named': return a.key;
    case 'list': return a.n === undefined ? `list<${keyOf(a.t)}>` : `list<${keyOf(a.t)}, ${a.n}>`;
    case 'option': case 'borrow': return `${a.k}<${keyOf(a.t)}>`;
    case 'stream': case 'future': case 'stream-writer': case 'future-writer': return a.t ? `${a.k}<${keyOf(a.t)}>` : a.k;
    case 'tuple': return `tuple<${a.ts.map(keyOf).join(', ')}>`;
    default: return a.ok || a.err ? `result<${a.ok ? keyOf(a.ok) : '_'}${a.err ? ', ' + keyOf(a.err) : ''}>` : 'result';
  }
}
function typeColour(key) {
  if (/^(stream|future)/.test(key)) return ASYNC_HUE;
  if (key.startsWith('list<')) return 260;
  if (key.startsWith('tuple<')) return 200;
  if (key.startsWith('option<') || key.startsWith('result')) return 40;
  return hue(key);
}

/** Cases of a variant-like type: [{name, type: key|null}], or null if the type has none. */
export function casesOf(key) {
  let a;
  try { a = parseType(key); } catch { return null; }
  if (a.k === 'option') return [{ name: 'some', type: keyOf(a.t) }, { name: 'none', type: null }];
  if (a.k === 'result') return [{ name: 'ok', type: a.ok ? keyOf(a.ok) : null }, { name: 'err', type: a.err ? keyOf(a.err) : null }];
  if (a.k === 'named') {
    const d = typeInfo.types[a.key];
    if (d?.kind === 'variant') return d.cases.map((c) => ({ name: c.name, type: c.type ?? null }));
    if (d?.kind === 'enum') return d.cases.map((n) => ({ name: n, type: null }));
  }
  return null;
}
function defOf(key) {
  try {
    const a = parseType(key);
    return a.k === 'named' ? typeInfo.types[a.key] ?? null : null;
  } catch { return null; }
}
function tupleItems(key) {
  try { const a = parseType(key); return a.k === 'tuple' ? a.ts.map(keyOf) : null; } catch { return null; }
}
function listElem(key) {
  try { const a = parseType(key); return a.k === 'list' ? keyOf(a.t) : null; } catch { return null; }
}

// ---- shared block plumbing ------------------------------------------------------------------
/** Remove inputs `prefix0..`, returning their children (unplugged) in order. */
function detach(block, prefix) {
  const kids = [];
  for (let i = 0; block.getInput(prefix + i); i++) {
    const c = block.getInput(prefix + i).connection?.targetBlock() ?? null;
    if (c) c.unplug();
    kids.push(c);
  }
  for (let i = 0; i < kids.length; i++) block.removeInput(prefix + i);
  return kids;
}
function attach(input, child) {
  if (!child || !input?.connection) return;
  const c = child.outputConnection ?? child.previousConnection;
  try { input.connection.connect(c); } catch { /* incompatible: leave the child unattached */ }
}
function warn(block, msg) { block.setWarningText(msg || null); }

/**
 * Dropdown that changes the block's `type_` through `block.setType_`. `filter` selects the suggested type keys
 * from the variable types; "other..." asks for a free-form key (validated by core on build).
 */
function typePicker(block, filter, extra = () => []) {
  const f = new Blockly.FieldDropdown(() => {
    const keys = new Set([block.type_, ...typeInfo.variableTypes.filter(filter), ...extra()]);
    return [...keys].map((k) => [typeLabel(k), k]).concat([['other…', '__other__']]);
  }, (v) => {
    if (v === '__other__') {
      Blockly.dialog.prompt('Type (WIT syntax, e.g. list<u8>)', block.type_, (t) => {
        if (t && t.trim()) setTimeout(() => block.setType_(t.trim()), 0);
      });
    } else if (v !== block.type_) setTimeout(() => block.setType_(v), 0);
    return null;
  });
  f.SERIALIZABLE = false;
  return f;
}
const unserial = (field) => { field.SERIALIZABLE = false; return field; };

// ---- text -------------------------------------------------------------------------------------
Blockly.Blocks['cm_text_join'] = {
  init() {
    this.appendValueInput('A').appendField('join');
    this.appendValueInput('B').appendField('with');
    this.setInputsInline(true);
    this.setOutput(true, null);
    this.setColour(160);
    this.setTooltip('Concatenate two strings (new string).');
  },
};
Blockly.Blocks['cm_text_length'] = {
  init() {
    this.appendValueInput('VALUE').appendField('length of text');
    this.setOutput(true, null);
    this.setColour(160);
    this.setTooltip('Length of a string in UTF-8 bytes (u32).');
  },
};
Blockly.Blocks['cm_char'] = {
  init() {
    this.appendDummyInput().appendField('char').appendField(
      new Blockly.FieldTextInput('a', (v) => { const c = [...String(v ?? '')]; return c.length ? c[0] : null; }), 'CHAR');
    this.setOutput(true, null);
    this.setColour(160);
    this.setTooltip('A single Unicode scalar value (char).');
  },
};

// ---- lists ------------------------------------------------------------------------------------
Blockly.Blocks['cm_list_create'] = {
  init() {
    this.type_ = 'list<s32>';
    this.itemCount_ = 2;
    this.setOutput(true, null);
    this.setMutator(new Blockly.icons.MutatorIcon(['lists_create_with_item'], this));
    this.shape_();
  },
  saveExtraState() { return { type: this.type_, itemCount: this.itemCount_ }; },
  loadExtraState(s) {
    this.type_ = s.type ?? this.type_;
    this.itemCount_ = s.itemCount ?? 0;
    this.shape_();
  },
  setType_(t) { this.type_ = t; this.shape_(); },
  shape_(kids) {
    kids ??= detach(this, 'ITEM');
    if (this.getInput('HEAD')) this.removeInput('HEAD');
    const elem = listElem(this.type_);
    this.setColour(typeColour(this.type_));
    warn(this, elem ? null : `not a list type: ${this.type_}`);
    this.appendDummyInput('HEAD').appendField('list').appendField(typePicker(this, (k) => k.startsWith('list<')), 'TYPE');
    for (let i = 0; i < this.itemCount_; i++) {
      attach(this.appendValueInput('ITEM' + i), kids[i]);
    }
    this.getField('TYPE')?.setValue(this.type_);
    this.setTooltip(`Create a ${typeLabel(this.type_)} from the given items. Use the mutator to change the item count.`);
  },
  decompose(ws) {
    const container = ws.newBlock('lists_create_with_container');
    container.initSvg();
    let c = container.getInput('STACK').connection;
    for (let i = 0; i < this.itemCount_; i++) {
      const item = ws.newBlock('lists_create_with_item');
      item.initSvg();
      c.connect(item.previousConnection);
      c = item.nextConnection;
    }
    return container;
  },
  compose(container) {
    const old = detach(this, 'ITEM');
    const kids = [];
    let n = 0;
    for (let it = container.getInputTargetBlock('STACK'); it; it = it.nextConnection?.targetBlock()) {
      kids.push(it.valueConnection_ != null ? old[it.valueConnection_] ?? null : null);
      n++;
    }
    // Item blocks remember which old input they stood for (set in saveConnections).
    this.itemCount_ = n;
    this.shape_(kids);
  },
  saveConnections(container) {
    let i = 0;
    for (let it = container.getInputTargetBlock('STACK'); it; it = it.nextConnection?.targetBlock()) {
      it.valueConnection_ = i++;
    }
  },
};

Blockly.Blocks['cm_list_length'] = {
  init() {
    this.appendValueInput('VALUE').appendField('length of list');
    this.setOutput(true, null);
    this.setColour(260);
    this.setTooltip('Number of items (u32).');
  },
};
Blockly.Blocks['cm_list_get'] = {
  init() {
    this.appendValueInput('LIST').appendField('item of list');
    this.appendValueInput('INDEX').appendField('at index');
    this.setInputsInline(true);
    this.setOutput(true, null);
    this.setColour(260);
    this.setTooltip('Item at a u32 index (0-based). Traps if the index is out of range.');
  },
};
Blockly.Blocks['cm_list_append'] = {
  init() {
    this.appendValueInput('LIST').appendField('list');
    this.appendValueInput('ITEM').appendField('append');
    this.setInputsInline(true);
    this.setOutput(true, null);
    this.setColour(260);
    this.setTooltip('A new list with the item added at the end (the original is unchanged).');
  },
};
Blockly.Blocks['cm_for_each'] = {
  init() {
    this.appendValueInput('LIST').appendField('for each').appendField(new Blockly.FieldVariable('item'), 'VAR').appendField('in');
    this.appendStatementInput('DO').appendField('do');
    this.setPreviousStatement(true, null);
    this.setNextStatement(true, null);
    this.setColour(260);
    this.setTooltip('Run the statements for each item of the list; the variable (of the item type) holds the item.');
  },
};

// ---- records ----------------------------------------------------------------------------------
Blockly.Blocks['cm_record'] = {
  init() { this.type_ = ''; this.setOutput(true, null); },
  saveExtraState() { return { type: this.type_ }; },
  loadExtraState(s) { this.type_ = s.type ?? ''; this.shape_(); },
  shape_() {
    const kids = detach(this, 'FIELD');
    if (this.getInput('HEAD')) this.removeInput('HEAD');
    const d = defOf(this.type_);
    this.setColour(typeColour(this.type_));
    this.appendDummyInput('HEAD').appendField('new ' + typeLabel(this.type_));
    if (d?.kind !== 'record') { warn(this, `unknown record type ${this.type_}`); return; }
    warn(this, null);
    d.fields.forEach((f, i) => {
      attach(this.appendValueInput('FIELD' + i).setAlign(Blockly.inputs.Align.RIGHT).appendField(f.name), kids[i]);
    });
    this.setTooltip(`${this.type_}\n${d.docs || ''}`.trim());
  },
};
Blockly.Blocks['cm_field'] = {
  init() { this.type_ = ''; this.field_ = ''; this.setOutput(true, null); },
  saveExtraState() { return { type: this.type_, field: this.field_ }; },
  loadExtraState(s) { this.type_ = s.type ?? ''; this.field_ = s.field ?? ''; this.shape_(); },
  shape_() {
    const kid = this.getInput('VALUE')?.connection?.targetBlock() ?? null;
    if (kid) kid.unplug();
    if (this.getInput('VALUE')) this.removeInput('VALUE');
    const d = defOf(this.type_);
    this.setColour(typeColour(this.type_));
    warn(this, d?.kind === 'record' && d.fields.some((f) => f.name === this.field_) ? null : `unknown field ${this.field_} of ${this.type_}`);
    this.appendValueInput('VALUE').appendField(`${this.field_} of ${typeLabel(this.type_)}`);
    attach(this.getInput('VALUE'), kid);
    this.setTooltip(`Field ${this.field_} of ${this.type_}`);
  },
};

// ---- variants / enums / option / result -------------------------------------------------------
Blockly.Blocks['cm_variant'] = {
  init() { this.type_ = ''; this.case_ = ''; this.setOutput(true, null); },
  saveExtraState() { return { type: this.type_, case: this.case_ }; },
  loadExtraState(s) { this.type_ = s.type ?? ''; this.case_ = s.case ?? ''; this.shape_(); },
  setType_(t) {
    this.type_ = t;
    const cs = casesOf(t);
    if (cs && !cs.some((c) => c.name === this.case_)) this.case_ = cs[0].name;
    this.shape_();
  },
  shape_() {
    const kid = this.getInput('VALUE')?.connection?.targetBlock() ?? null;
    if (kid) kid.unplug();
    for (const n of ['VALUE', 'HEAD']) if (this.getInput(n)) this.removeInput(n);
    const cs = casesOf(this.type_);
    const c = cs?.find((c) => c.name === this.case_);
    this.setColour(typeColour(this.type_));
    warn(this, c ? null : `unknown case ${this.case_} of ${this.type_}`);
    const head = c?.type ? this.appendValueInput('VALUE') : this.appendDummyInput('HEAD');
    const optLike = this.type_.startsWith('option<') || this.type_.startsWith('result');
    if (optLike) {
      head.appendField(typePicker(this, (k) => k.startsWith('option<') || k.startsWith('result')), 'TYPE');
      this.getField('TYPE').setValue(this.type_);
      head.appendField(this.case_);
    } else head.appendField(`${typeLabel(this.type_)}: ${this.case_}`);
    if (c?.type) attach(this.getInput('VALUE'), kid);
    this.setTooltip(`${this.type_} case ${this.case_}${c?.type ? ' with ' + typeLabel(c.type) : ''}`);
  },
};

const MATCH_ITEM = 'cm_match_item';
Blockly.Blocks['cm_match_container'] = {
  init() {
    this.appendDummyInput().appendField('cases');
    this.appendStatementInput('STACK');
    this.setColour(20);
    this.contextMenu = false;
  },
};
Blockly.Blocks[MATCH_ITEM] = {
  init() {
    const blk = this;
    this.cases_ = [];
    this.appendDummyInput().appendField('case').appendField(
      new Blockly.FieldDropdown(() => (blk.cases_.length ? blk.cases_.map((c) => [c, c]) : [['?', '']]), (v) => v), 'CASE');
    this.setPreviousStatement(true, null);
    this.setNextStatement(true, null);
    this.setColour(20);
    this.contextMenu = false;
  },
};
Blockly.Blocks['cm_match'] = {
  init() {
    this.type_ = '';
    this.cases_ = [];
    this.setPreviousStatement(true, null);
    this.setNextStatement(true, null);
    this.setMutator(new Blockly.icons.MutatorIcon([MATCH_ITEM], this));
  },
  saveExtraState() {
    return {
      type: this.type_,
      cases: this.cases_.map((c, i) => {
        const f = this.getField('VAR' + i);
        return { case: c.case, var: f ? f.getValue() || null : null };
      }),
    };
  },
  loadExtraState(s) {
    this.type_ = s.type ?? '';
    this.cases_ = (s.cases ?? []).map((c) => ({ case: c.case, var: c.var ?? null }));
    this.shape_();
  },
  setType_(t) {
    this.type_ = t;
    const cs = casesOf(t);
    this.cases_ = cs ? cs.map((c) => ({ case: c.name, var: null })) : [];
    this.shape_();
  },
  /** `kids[i]` = block to attach to the statement input of case i. */
  shape_(kids) {
    kids ??= detach(this, 'DO');
    if (this.getInput('VALUE')) this.removeInput('VALUE');
    const cs = casesOf(this.type_) ?? [];
    this.setColour(typeColour(this.type_));
    warn(this, cs.length ? null : `cannot match on type ${this.type_}`);
    const optLike = this.type_.startsWith('option<') || this.type_.startsWith('result');
    const v = this.appendValueInput('VALUE').appendField('match');
    if (optLike) {
      v.appendField(typePicker(this, (k) => k.startsWith('option<') || k.startsWith('result')), 'TYPE');
      this.getField('TYPE').setValue(this.type_);
    } else v.appendField(typeLabel(this.type_));
    this.cases_.forEach((c, i) => {
      const info = cs.find((x) => x.name === c.case);
      const inp = this.appendStatementInput('DO' + i).appendField(`case ${c.case}`);
      if (info?.type) {
        // Pass the existing variable's name so the field binds to it on init (a null name would create a stray
        // default variable whenever an initialised block is reshaped).
        const existing = c.var ? this.workspace.getVariableMap().getVariableById(c.var) : null;
        const f = unserial(new Blockly.FieldVariable(existing ? existing.getName() : null, null, [info.type], info.type));
        inp.appendField('as').appendField(f, 'VAR' + i);
      }
      attach(inp, kids[i]);
    });
    this.setTooltip(`Match on a ${this.type_} value. Use the mutator to choose which cases to handle.`);
  },
  decompose(ws) {
    const container = ws.newBlock('cm_match_container');
    container.initSvg();
    const names = (casesOf(this.type_) ?? []).map((c) => c.name);
    let c = container.getInput('STACK').connection;
    for (const cs of this.cases_) {
      const item = ws.newBlock(MATCH_ITEM);
      item.cases_ = names;
      item.initSvg();
      item.setFieldValue(cs.case, 'CASE');
      c.connect(item.previousConnection);
      c = item.nextConnection;
    }
    return container;
  },
  compose(container) {
    // Remember children and payload variables by case name; first match wins.
    const old = new Map();
    const oldVars = this.cases_.map((_, i) => this.getField('VAR' + i)?.getValue() ?? null);
    const oldKids = detach(this, 'DO');
    this.cases_.forEach((c, i) => {
      if (!old.has(c.case)) old.set(c.case, { child: oldKids[i], v: oldVars[i] });
    });
    const cases = [];
    const kids = [];
    for (let it = container.getInputTargetBlock('STACK'); it; it = it.nextConnection?.targetBlock()) {
      const name = it.getFieldValue('CASE');
      const keep = old.get(name);
      old.delete(name);
      cases.push({ case: name, var: keep?.v ?? null });
      kids.push(keep?.child ?? null);
    }
    this.cases_ = cases;
    this.shape_(kids);
    // children of dropped cases stay on the workspace
  },
};

// ---- tuples -----------------------------------------------------------------------------------
Blockly.Blocks['cm_tuple'] = {
  init() { this.type_ = 'tuple<s32, s32>'; this.setOutput(true, null); this.shape_(); },
  saveExtraState() { return { type: this.type_ }; },
  loadExtraState(s) { this.type_ = s.type ?? this.type_; this.shape_(); },
  setType_(t) { this.type_ = t; this.shape_(); },
  shape_() {
    const kids = detach(this, 'ITEM');
    if (this.getInput('HEAD')) this.removeInput('HEAD');
    const items = tupleItems(this.type_);
    this.setColour(typeColour(this.type_));
    warn(this, items ? null : `not a tuple type: ${this.type_}`);
    this.appendDummyInput('HEAD').appendField('tuple').appendField(typePicker(this, (k) => k.startsWith('tuple<')), 'TYPE');
    this.getField('TYPE').setValue(this.type_);
    (items ?? []).forEach((t, i) => {
      attach(this.appendValueInput('ITEM' + i).setAlign(Blockly.inputs.Align.RIGHT).appendField(`${i}: ${typeLabel(t)}`), kids[i]);
    });
    this.setTooltip('Build a tuple. Use the type picker to change the element types.');
  },
};
Blockly.Blocks['cm_tuple_get'] = {
  init() { this.type_ = 'tuple<s32, s32>'; this.index_ = 0; this.setOutput(true, null); this.shape_(); },
  saveExtraState() { return { type: this.type_, index: this.index_ }; },
  loadExtraState(s) { this.type_ = s.type ?? this.type_; this.index_ = s.index ?? 0; this.shape_(); },
  setType_(t) { this.type_ = t; this.shape_(); },
  shape_() {
    const kid = this.getInput('VALUE')?.connection?.targetBlock() ?? null;
    if (kid) kid.unplug();
    if (this.getInput('VALUE')) this.removeInput('VALUE');
    const items = tupleItems(this.type_);
    this.setColour(typeColour(this.type_));
    warn(this, items && this.index_ < items.length ? null : `bad tuple type or index: ${this.type_}[${this.index_}]`);
    const inp = this.appendValueInput('VALUE').appendField('item');
    const idx = unserial(new Blockly.FieldDropdown(() => (items ?? [null]).map((_, i) => [String(i), String(i)]), (v) => { this.index_ = Number(v); return v; }));
    inp.appendField(idx, 'INDEX').appendField('of').appendField(typePicker(this, (k) => k.startsWith('tuple<')), 'TYPE');
    this.getField('TYPE').setValue(this.type_);
    idx.setValue(String(this.index_));
    attach(inp, kid);
    this.setTooltip('Element of a tuple.');
  },
};

// ---- flags ------------------------------------------------------------------------------------
Blockly.Blocks['cm_flags'] = {
  init() { this.type_ = ''; this.set_ = []; this.setOutput(true, null); },
  saveExtraState() {
    const d = defOf(this.type_);
    const set = d?.kind === 'flags' ? d.flags.filter((_, i) => this.getFieldValue('F' + i) === 'TRUE') : this.set_;
    return { type: this.type_, set };
  },
  loadExtraState(s) { this.type_ = s.type ?? ''; this.set_ = s.set ?? []; this.shape_(); },
  shape_() {
    if (this.getInput('HEAD')) this.removeInput('HEAD');
    const d = defOf(this.type_);
    this.setColour(typeColour(this.type_));
    warn(this, d?.kind === 'flags' ? null : `unknown flags type ${this.type_}`);
    const inp = this.appendDummyInput('HEAD').appendField(typeLabel(this.type_));
    (d?.flags ?? []).forEach((name, i) => {
      inp.appendField(unserial(new Blockly.FieldCheckbox(this.set_.includes(name))), 'F' + i).appendField(name);
    });
    this.setTooltip(`A ${this.type_} value with the checked flags set.`);
  },
};
Blockly.Blocks['cm_flags_has'] = {
  init() { this.type_ = ''; this.flag_ = ''; this.setOutput(true, null); },
  saveExtraState() { return { type: this.type_, flag: this.flag_ }; },
  loadExtraState(s) { this.type_ = s.type ?? ''; this.flag_ = s.flag ?? ''; this.shape_(); },
  shape_() {
    const kid = this.getInput('VALUE')?.connection?.targetBlock() ?? null;
    if (kid) kid.unplug();
    if (this.getInput('VALUE')) this.removeInput('VALUE');
    const d = defOf(this.type_);
    this.setColour(typeColour(this.type_));
    warn(this, d?.kind === 'flags' && d.flags.includes(this.flag_) ? null : `unknown flag ${this.flag_} of ${this.type_}`);
    const inp = this.appendValueInput('VALUE').appendField(`has ${this.flag_} in`);
    attach(inp, kid);
    this.setTooltip(`True if flag ${this.flag_} of ${this.type_} is set (bool).`);
  },
};

// ---- resources (M5) -----------------------------------------------------------------------------
// `extraState.type` is the resource's type key (`dep:x/y#foo`, see Analysis.types kind "resource").
const resourceDef = (key) => {
  const d = typeInfo.types[key];
  return d?.kind === 'resource' ? d : null;
};
const resourceColour = (key) => hue(String(key).split('#')[0]);

/** Define a block whose single `extraState.type` is a resource key and whose shape is built by `build(block, def)`. */
function resourceBlock(name, build, { exportedOnly = false } = {}) {
  Blockly.Blocks[name] = {
    init() { this.type_ = ''; },
    saveExtraState() { return { type: this.type_ }; },
    loadExtraState(s) { this.type_ = s.type ?? ''; this.shape_(); },
    shape_() {
      const d = resourceDef(this.type_);
      this.setColour(resourceColour(this.type_));
      warn(this, !d ? `unknown resource ${this.type_}`
        : exportedOnly && !d.exported ? `${d.name} is an imported resource: only resources the component exports have a state` : null);
      build(this, d?.name ?? typeLabel(this.type_));
    },
  };
}
resourceBlock('cm_resource_drop', (b, n) => {
  if (!b.getInput('VALUE')) {
    b.appendValueInput('VALUE').appendField(`drop ${n}`);
    b.setPreviousStatement(true, null);
    b.setNextStatement(true, null);
  }
  b.setTooltip(`Drop an own ${n} handle (calls the destructor unless other references remain). Using it afterwards traps.`);
});
resourceBlock('cm_resource_new', (b, n) => {
  if (!b.getInput('STATE')) {
    const d = resourceDef(b.type_);
    b.appendValueInput('STATE').appendField(`new ${n} from state`);
    b.setOutput(true, null);
    b.setTooltip(`Create a ${n} handle holding the given state${d?.state ? ' (' + typeLabel(d.state) + ')' : ''}.`);
  }
}, { exportedOnly: true });
resourceBlock('cm_resource_state', (b, n) => {
  if (!b.getInput('HANDLE')) {
    b.appendValueInput('HANDLE').appendField(`state of ${n}`);
    b.setOutput(true, null);
  }
  b.setTooltip(`The state value currently held by a ${n} handle (own or borrow).`);
}, { exportedOnly: true });
resourceBlock('cm_resource_set_state', (b, n) => {
  if (!b.getInput('HANDLE')) {
    b.appendValueInput('HANDLE').appendField(`set state of ${n}`);
    b.appendValueInput('VALUE').setAlign(Blockly.inputs.Align.RIGHT).appendField('to');
    b.setInputsInline(true);
    b.setPreviousStatement(true, null);
    b.setNextStatement(true, null);
  }
  b.setTooltip(`Replace the state held by a ${n} handle. All references to the handle see the new state.`);
}, { exportedOnly: true });

// ---- async (M6): streams, futures, select ---------------------------------------------------------
// Types are keys like `stream<u32>`, `stream` (unit), `future<string>`. The readable end is what WIT signatures
// carry (`stream<T>`); `new stream` creates both ends into two typed variables (`stream<T>`, `stream-writer<T>`).
const isStreamKey = (k) => /^stream(<|$)/.test(k);
const isFutureKey = (k) => /^future(<|$)/.test(k);
const writerKey = (k) => k.replace(/^(stream|future)/, '$1-writer');
const ASYNC_TIP = ' Only allowed in async functions (it may wait).';

// Break/continue also work inside our loops (Blockly's check only knows its own).
for (const t of ['cm_for_each', 'cm_stream_for_each', 'cm_select']) loops.loopTypes.add(t);

/** `new stream<T>` / `new future<T>`: creates both ends into the typed variables READ and WRITE. */
function newHandleBlock(name, kind) {
  Blockly.Blocks[name] = {
    init() {
      this.type_ = kind === 'stream' ? 'stream<u32>' : 'future<u32>';
      this.setPreviousStatement(true, null);
      this.setNextStatement(true, null);
      this.setColour(ASYNC_HUE);
      this.shape_();
    },
    saveExtraState() { return { type: this.type_ }; },
    loadExtraState(s) { this.type_ = s.type ?? this.type_; this.shape_(); },
    setType_(t) { this.type_ = t; this.shape_(); },
    shape_() {
      if (this.getInput('HEAD')) this.removeInput('HEAD');
      const ok = kind === 'stream' ? isStreamKey(this.type_) : isFutureKey(this.type_);
      warn(this, ok ? null : `not a ${kind} type: ${this.type_}`);
      const inp = this.appendDummyInput('HEAD').appendField('new').appendField(typePicker(this, kind === 'stream' ? isStreamKey : isFutureKey, () => [kind, ...typeInfo.variableTypes.filter((t) => /^[a-z0-9]+$/.test(t)).map((t) => `${kind}<${t}>`)]), 'TYPE');
      this.getField('TYPE').setValue(this.type_);
      const w = writerKey(this.type_);
      // Typed variables; a fresh field creates its variable lazily (a null name picks a unique one).
      inp.appendField('read end').appendField(new Blockly.FieldVariable(null, null, [this.type_], this.type_), 'READ');
      inp.appendField('write end').appendField(new Blockly.FieldVariable(null, null, [w], w), 'WRITE');
      this.setTooltip(`Create a ${this.type_}: the reader goes into the first variable, the writer (${w}) into the second.`);
    },
  };
}
newHandleBlock('cm_stream_new', 'stream');
newHandleBlock('cm_future_new', 'future');

/** A block with value inputs (name, label) and an optional output / statement shape. */
function simpleBlock(name, { inputs, output = false, tip, colour = ASYNC_HUE, inline = true }) {
  Blockly.Blocks[name] = {
    init() {
      inputs.forEach(([n, label], i) => {
        const inp = this.appendValueInput(n);
        if (label) inp.appendField(label);
        if (i > 0) inp.setAlign(Blockly.inputs.Align.RIGHT);
      });
      this.setInputsInline(inline);
      if (output) this.setOutput(true, null);
      else { this.setPreviousStatement(true, null); this.setNextStatement(true, null); }
      this.setColour(colour);
      this.setTooltip(tip);
    },
  };
}
simpleBlock('cm_stream_write', {
  inputs: [['STREAM', 'write to stream writer'], ['VALUE', 'item']],
  output: true,
  tip: 'Write one item (waits until the reader takes it). true, or false if the reader was dropped. For a unit stream leave the item empty.' + ASYNC_TIP,
});
simpleBlock('cm_stream_read', {
  inputs: [['STREAM', 'read from stream']],
  output: true,
  tip: 'Read one item (waits). Result: option<T> (none = the stream ended); for a unit stream a bool (false = ended).' + ASYNC_TIP,
});
simpleBlock('cm_future_write', {
  inputs: [['FUTURE', 'write to future writer'], ['VALUE', 'value']],
  tip: 'Resolve the future with a value (waits for the reader). For a unit future leave the value empty.' + ASYNC_TIP,
});
simpleBlock('cm_future_read', {
  inputs: [['FUTURE', 'read future']],
  output: true,
  tip: 'Wait for the value of a future: option<T>, none if the writer was dropped.' + ASYNC_TIP,
});
simpleBlock('cm_close', {
  inputs: [['HANDLE', 'close']],
  tip: 'Drop a stream or future end (reader or writer). The other side sees the stream end / the future dropped.',
});
simpleBlock('cm_discard', {
  inputs: [['VALUE', 'discard']],
  colour: 160,
  tip: 'Evaluate a value (for example a call that returns something) and ignore it.',
});

Blockly.Blocks['cm_stream_for_each'] = {
  init() {
    this.appendValueInput('STREAM').appendField('for each').appendField(new Blockly.FieldVariable('item'), 'VAR').appendField('from stream');
    this.appendStatementInput('DO').appendField('do');
    this.setPreviousStatement(true, null);
    this.setNextStatement(true, null);
    this.setColour(ASYNC_HUE);
    this.setTooltip('Read the stream item by item (waiting) and run the statements for each, until the stream ends. The variable must have the item type (ignored for a unit stream).' + ASYNC_TIP);
  },
};

// select: wait for an item from any listed stream.
const SELECT_ITEM = 'cm_select_item';
Blockly.Blocks['cm_select_container'] = {
  init() {
    this.appendDummyInput().appendField('streams');
    this.appendStatementInput('STACK');
    this.setColour(ASYNC_HUE);
    this.contextMenu = false;
  },
};
Blockly.Blocks[SELECT_ITEM] = {
  init() {
    this.appendDummyInput().appendField('stream');
    this.setPreviousStatement(true, null);
    this.setNextStatement(true, null);
    this.setColour(ASYNC_HUE);
    this.contextMenu = false;
  },
};
Blockly.Blocks['cm_select'] = {
  init() {
    this.branches_ = [{ var: null }, { var: null }];
    this.setPreviousStatement(true, null);
    this.setNextStatement(true, null);
    this.setColour(ASYNC_HUE);
    this.setMutator(new Blockly.icons.MutatorIcon([SELECT_ITEM], this));
    this.shape_();
  },
  saveExtraState() {
    return { branches: this.branches_.map((_, i) => ({ var: this.getField('VAR' + i)?.getValue() || null })) };
  },
  loadExtraState(s) {
    this.branches_ = (s.branches ?? []).map((b) => ({ var: b.var ?? null }));
    this.shape_();
  },
  /** `kids[i]` = { stream, body }: blocks to re-attach to branch i. */
  shape_(kids) {
    const olds = [];
    for (let i = 0; this.getInput('STREAM' + i); i++) {
      olds.push({ stream: this.getInput('STREAM' + i).connection?.targetBlock() ?? null, body: this.getInput('DO' + i)?.connection?.targetBlock() ?? null });
    }
    for (const k of olds) { k.stream?.unplug(); k.body?.unplug(); }
    for (let i = 0; i < olds.length; i++) { this.removeInput('STREAM' + i); if (this.getInput('DO' + i)) this.removeInput('DO' + i); }
    kids ??= olds;
    warn(this, this.branches_.length ? null : 'select needs at least one stream');
    this.branches_.forEach((br, i) => {
      // Pass the existing variable's name so the field binds to it instead of creating a stray variable.
      const existing = br.var ? this.workspace.getVariableMap().getVariableById(br.var) : null;
      const f = unserial(new Blockly.FieldVariable(existing ? existing.getName() : 'item', null, null, existing ? existing.getType() : ''));
      const inp = this.appendValueInput('STREAM' + i).appendField(i === 0 ? 'select: wait for an item from' : 'or from');
      attach(inp, kids[i]?.stream);
      const d = this.appendStatementInput('DO' + i).appendField('then bind to').appendField(f, 'VAR' + i);
      attach(d, kids[i]?.body);
    });
    this.setTooltip('Wait for an item from any listed stream; bind it to that branch\'s variable and run its statements. An ended stream leaves the set; the block ends when all have ended or on break. Use the mutator to add or remove streams.' + ASYNC_TIP);
  },
  decompose(ws) {
    const container = ws.newBlock('cm_select_container');
    container.initSvg();
    let c = container.getInput('STACK').connection;
    for (let i = 0; i < this.branches_.length; i++) {
      const item = ws.newBlock(SELECT_ITEM);
      item.initSvg();
      c.connect(item.previousConnection);
      c = item.nextConnection;
    }
    return container;
  },
  saveConnections(container) {
    let i = 0;
    for (let it = container.getInputTargetBlock('STACK'); it; it = it.nextConnection?.targetBlock()) it.branchIndex_ = i++;
  },
  compose(container) {
    const olds = this.branches_.map((b, i) => ({
      var: this.getField('VAR' + i)?.getValue() ?? b.var,
      stream: this.getInput('STREAM' + i)?.connection?.targetBlock() ?? null,
      body: this.getInput('DO' + i)?.connection?.targetBlock() ?? null,
    }));
    const branches = [];
    const kids = [];
    for (let it = container.getInputTargetBlock('STACK'); it; it = it.nextConnection?.targetBlock()) {
      const old = it.branchIndex_ != null ? olds[it.branchIndex_] : null;
      branches.push({ var: old?.var ?? null });
      kids.push({ stream: old?.stream ?? null, body: old?.body ?? null });
    }
    this.branches_ = branches;
    this.shape_(kids);
  },
};
