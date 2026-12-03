// Blockly-side API for the cmb app. Bundled into one ES module (public/cmb.js).
import * as Blockly from 'blockly';
import { transpileAndRun } from './run.js';

const WIT_TYPES = ['s32', 's64', 'u32', 'u64', 'f32', 'f64', 'bool'];
const COLOUR = 290;

Blockly.defineBlocksWithJsonArray([
  {
    type: 'cm_function',
    message0: 'export function %1',
    args0: [{ type: 'field_input', name: 'NAME', text: 'calc' }],
    message1: '%1',
    args1: [{ type: 'input_statement', name: 'BODY' }],
    colour: COLOUR,
    tooltip: 'Exported component function. Parameters are available via "parameter" blocks.',
  },
  {
    type: 'cm_param',
    message0: 'parameter %1',
    args0: [{ type: 'field_input', name: 'NAME', text: 'a' }],
    output: null,
    colour: COLOUR,
    tooltip: 'Value of a parameter of the exported function (type from the WIT signature).',
  },
  {
    type: 'cm_return',
    message0: 'return %1',
    args0: [{ type: 'input_value', name: 'VALUE' }],
    previousStatement: null,
    nextStatement: null,
    colour: COLOUR,
    tooltip: 'Return a value from the function.',
  },
]);

// Typed variables flyout: one "create" button per WIT type, then set/get blocks.
const CATEGORY_KEY = 'CMB_VARIABLES';
function variablesFlyout(ws) {
  const out = [];
  for (const t of WIT_TYPES) {
    const key = 'CMB_CREATE_' + t;
    out.push({ kind: 'button', text: `Create ${t} variable...`, callbackkey: key });
    ws.registerButtonCallback(key, () => {
      Blockly.Variables.createVariableButtonHandler(ws, undefined, t);
    });
  }
  const vars = ws.getAllVariables();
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

const num = (n) => ({ kind: 'block', type: 'math_number', fields: { NUM: n } });
const blk = (type, fields) => ({ kind: 'block', type, ...(fields ? { fields } : {}) });
export const defaultToolbox = {
  kind: 'categoryToolbox',
  contents: [
    { kind: 'category', name: 'Function', colour: String(COLOUR), contents: [blk('cm_function'), blk('cm_param'), blk('cm_return')] },
    { kind: 'category', name: 'Logic', colour: '210', contents: [
      blk('controls_if'), blk('logic_compare', { OP: 'EQ' }), blk('logic_operation', { OP: 'AND' }),
      blk('logic_negate'), blk('logic_boolean', { BOOL: 'TRUE' }),
    ] },
    { kind: 'category', name: 'Loops', colour: '120', contents: [blk('controls_whileUntil', { MODE: 'WHILE' })] },
    { kind: 'category', name: 'Math', colour: '230', contents: [
      num(0), blk('math_arithmetic', { OP: 'ADD' }), blk('math_arithmetic', { OP: 'MINUS' }),
      blk('math_arithmetic', { OP: 'MULTIPLY' }), blk('math_arithmetic', { OP: 'DIVIDE' }),
    ] },
    { kind: 'category', name: 'Variables', colour: '330', custom: CATEGORY_KEY },
  ],
};

export const defaultState = {
  blocks: {
    languageVersion: 0,
    blocks: [
      {
        type: 'cm_function',
        x: 30,
        y: 30,
        fields: { NAME: 'calc' },
        inputs: {
          BODY: {
            block: {
              type: 'cm_return',
              inputs: {
                VALUE: {
                  block: {
                    type: 'math_arithmetic',
                    fields: { OP: 'MINUS' },
                    inputs: {
                      A: { block: { type: 'cm_param', fields: { NAME: 'a' } } },
                      B: { block: { type: 'cm_param', fields: { NAME: 'b' } } },
                    },
                  },
                },
              },
            },
          },
        },
      },
    ],
  },
};

let ws = null;

/** Create (or recreate) the workspace in `div`. Both JSON args are strings (empty = default). */
export function createWorkspace(div, toolboxJson, initialStateJson) {
  if (ws) ws.dispose();
  const toolbox = toolboxJson ? JSON.parse(toolboxJson) : defaultToolbox;
  ws = Blockly.inject(div, { toolbox, trashcan: true, grid: { spacing: 20, length: 3, colour: '#ccc', snap: true } });
  ws.registerToolboxCategoryCallback(CATEGORY_KEY, variablesFlyout);
  const state = initialStateJson ? JSON.parse(initialStateJson) : defaultState;
  Blockly.serialization.workspaces.load(state, ws);
  const ro = new ResizeObserver(() => Blockly.svgResize(ws));
  ro.observe(div);
  return true;
}

/** Workspace JSON (Blockly.serialization.workspaces.save) as a string. */
export function saveWorkspace() {
  return JSON.stringify(Blockly.serialization.workspaces.save(ws));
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

export { transpileAndRun };
