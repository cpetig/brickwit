// Blockly-side API for the cmb app. Bundled into one ES module (public/cmb.js).
import * as Blockly from 'blockly';
import { runComponent, transpileAndRun } from './run.js';

const WIT_TYPES = ['s32', 's64', 'u32', 'u64', 'f32', 'f64', 'bool'];
const COLOUR = 290;

// ---- state shared with Rust -------------------------------------------------------------
let ws = null;
/** Import signatures: "iface|func" -> FuncInfo (set by Rust from Analysis.imports). */
let signatures = new Map();
/** Current export: { key, params: [{name,type}], result } */
let currentExport = { key: '', params: [], result: null };

const sigKey = (iface, func) => `${iface ?? ''}|${func}`;
function hue(name) {
  let h = 0;
  for (const c of name || 'world') h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return h % 360;
}

// ---- block definitions ------------------------------------------------------------------
Blockly.Blocks['cm_function'] = {
  init() {
    this.appendDummyInput().appendField('export function').appendField(new Blockly.FieldLabelSerializable(''), 'NAME');
    this.appendStatementInput('BODY');
    this.setColour(COLOUR);
    this.setDeletable(false);
    this.setTooltip('Exported component function. Parameters are available via "parameter" blocks.');
  },
};

/** Dropdown of the current export's params; accepts unknown values so saved blocks survive edits. */
class ParamField extends Blockly.FieldDropdown {
  constructor() {
    super(() => {
      const names = currentExport.params.map((p) => [p.name, p.name]);
      return names.length ? names : [['(none)', '']];
    });
  }
  doClassValidator_(v) {
    return v;
  }
}
Blockly.Blocks['cm_param'] = {
  init() {
    this.appendDummyInput().appendField('parameter').appendField(new ParamField(), 'NAME');
    this.setOutput(true, null);
    this.setColour(COLOUR);
    this.setTooltip('Value of a parameter of the exported function (type from the WIT signature).');
  },
};

Blockly.Blocks['cm_return'] = {
  init() {
    this.appendValueInput('VALUE').appendField('return');
    this.setPreviousStatement(true, null);
    this.setNextStatement(true, null);
    this.setColour(COLOUR);
    this.setTooltip('Return a value from the function.');
  },
};

/** Generic call of an imported function; inputs ARG0.. are shaped from the signature registry. */
Blockly.Blocks['cm_call'] = {
  init() {
    this.iface_ = null;
    this.func_ = '';
    this.setColour(hue(''));
  },
  saveExtraState() {
    return { iface: this.iface_, func: this.func_ };
  },
  loadExtraState(state) {
    this.iface_ = state.iface ?? null;
    this.func_ = state.func ?? '';
    this.shape_();
  },
  shape_() {
    const sig = signatures.get(sigKey(this.iface_, this.func_));
    this.setColour(hue(this.iface_));
    this.setInputsInline(false);
    this.appendDummyInput('HEAD').appendField(this.func_);
    if (!sig) {
      this.setPreviousStatement(true, null);
      this.setNextStatement(true, null);
      this.setWarningText(`unknown import ${this.iface_ ? this.iface_ + '#' : ''}${this.func_}`);
      return;
    }
    sig.params.forEach((p, i) => {
      this.appendValueInput('ARG' + i).setAlign(Blockly.inputs.Align.RIGHT).appendField(p.name);
    });
    if (sig.result) this.setOutput(true, null);
    else {
      this.setPreviousStatement(true, null);
      this.setNextStatement(true, null);
    }
    const sigText = `${this.func_}(${sig.params.map((p) => p.name + ': ' + p.type).join(', ')})${sig.result ? ' -> ' + sig.result : ''}`;
    this.setTooltip((this.iface_ ? this.iface_ + '\n' : '') + sigText + (sig.docs ? '\n' + sig.docs : ''));
  },
};

// ---- typed variables flyout (category callback CMB_TYPED_VARIABLES) -------------------------
const CATEGORY_KEY = 'CMB_TYPED_VARIABLES';
function variablesFlyout(w) {
  const out = [];
  for (const t of WIT_TYPES) {
    const key = 'CMB_CREATE_' + t;
    out.push({ kind: 'button', text: `Create ${t} variable...`, callbackkey: key });
    w.registerButtonCallback(key, () => {
      Blockly.Variables.createVariableButtonHandler(w, undefined, t);
    });
  }
  const vars = w.getAllVariables();
  vars.sort((a, b) => a.getName().localeCompare(b.getName()));
  if (vars.length) {
    const v0 = vars[0];
    out.push({
      kind: 'block',
      type: 'variables_set',
      fields: { VAR: { id: v0.getId(), name: v0.getName(), type: v0.getType() } },
    });
    for (const v of vars) {
      out.push({
        kind: 'block',
        type: 'variables_get',
        fields: { VAR: { id: v.getId(), name: v.getName(), type: v.getType() } },
      });
    }
  }
  return out;
}

// ---- public API -------------------------------------------------------------------------
const EMPTY_TOOLBOX = { kind: 'categoryToolbox', contents: [] };

/** Inject the (single, reused) workspace into `div`. `onChange` fires (debounced) on user edits. */
export function initWorkspace(div, onChange) {
  if (ws) ws.dispose();
  ws = Blockly.inject(div, { toolbox: EMPTY_TOOLBOX, trashcan: true, grid: { spacing: 20, length: 3, colour: '#ccc', snap: true } });
  ws.registerToolboxCategoryCallback(CATEGORY_KEY, variablesFlyout);
  new ResizeObserver(() => Blockly.svgResize(ws)).observe(div);
  let timer = null;
  ws.addChangeListener((e) => {
    if (e.isUiEvent || loading) return;
    clearTimeout(timer);
    timer = setTimeout(() => onChange && onChange(), 400);
  });
  return true;
}

/** Replace the toolbox (Analysis.toolbox as JSON string). */
export function setToolbox(toolboxJson) {
  if (!ws) return;
  ws.updateToolbox(toolboxJson ? JSON.parse(toolboxJson) : EMPTY_TOOLBOX);
}

/** Register import signatures (JSON array of FuncInfo) used to shape cm_call blocks. */
export function setSignatures(importsJson) {
  signatures = new Map();
  for (const f of JSON.parse(importsJson)) signatures.set(sigKey(f.iface, f.func), f);
}

/** Tell the cm_param dropdown which export is shown: JSON { key, params, result }. */
export function setCurrentExport(json) {
  currentExport = json ? JSON.parse(json) : { key: '', params: [], result: null };
}

let loading = false;
/** Load a workspace state (JSON string). Returns '' on success, else an error message. */
export function loadWorkspace(stateJson) {
  clearErrors();
  loading = true;
  try {
    ws.clear();
    Blockly.serialization.workspaces.load(JSON.parse(stateJson), ws);
    ws.getTopBlocks(false).filter((b) => b.type === 'cm_function').forEach((b) => b.setDeletable(false));
    ws.clearUndo();
    return '';
  } catch (e) {
    return String(e && e.message ? e.message : e);
  } finally {
    loading = false;
  }
}

/** Workspace JSON (Blockly.serialization.workspaces.save) as a string ('' if none). */
export function saveWorkspace() {
  return ws ? JSON.stringify(Blockly.serialization.workspaces.save(ws)) : '';
}

/** Select a block and scroll to it; returns false if unknown. */
export function selectBlock(id) {
  const b = ws && ws.getBlockById(id);
  if (!b) return false;
  Blockly.common.setSelected(b);
  ws.centerOnBlock(id);
  return true;
}

/** Mark a block as erroneous (red warning icon + highlight); clearErrors() removes. */
export function highlightError(id, message) {
  clearErrors();
  const b = ws && ws.getBlockById(id);
  if (!b) return false;
  b.setWarningText(message || 'error');
  b.setHighlighted(true);
  errorBlock = b;
  selectBlock(id);
  return true;
}
let errorBlock = null;
export function clearErrors() {
  if (errorBlock && !errorBlock.isDeadOrDying()) {
    errorBlock.setWarningText(null);
    errorBlock.setHighlighted(false);
  }
  errorBlock = null;
}

/** Run one export; returns JSON string { result: string|null, log: string[] }. */
export async function runExport(bytes, targetJson, argsJson, importsJson) {
  const out = await runComponent(new Uint8Array(bytes), JSON.parse(targetJson), JSON.parse(argsJson), JSON.parse(importsJson));
  return JSON.stringify(out);
}

/** Open a file picker; resolves { name, text, base64 } or null if cancelled. */
export function pickFile(accept) {
  return new Promise((resolve) => {
    const input = document.createElement('input');
    input.type = 'file';
    input.accept = accept;
    input.style.display = 'none';
    document.body.appendChild(input);
    input.addEventListener('change', async () => {
      const f = input.files[0];
      input.remove();
      if (!f) return resolve(null);
      const buf = new Uint8Array(await f.arrayBuffer());
      let bin = '';
      for (let i = 0; i < buf.length; i += 0x8000) bin += String.fromCharCode(...buf.subarray(i, i + 0x8000));
      resolve({ name: f.name, text: new TextDecoder().decode(buf), base64: btoa(bin) });
    });
    input.addEventListener('cancel', () => { input.remove(); resolve(null); });
    input.click();
  });
}

export { transpileAndRun };
