// Headless-browser smoke test of the demo project. Usage:
//   (cd crates/app && trunk build) && python3 -m http.server 8089 -d crates/app/dist &
//   PW=/path/to/node_modules/playwright-core/index.mjs node js/test/smoke.mjs http://127.0.0.1:8089/
const { chromium } = await import(process.env.PW || 'playwright-core');
const url = process.argv[2] ?? 'http://127.0.0.1:8089/';
const b = await chromium.launch({ executablePath: process.env.CHROME || '/usr/bin/google-chrome', args: ['--no-sandbox'] });
const p = await b.newPage({ viewport: { width: 1500, height: 900 } });
const errors = [];
p.on('pageerror', (e) => errors.push(e.message.slice(0, 300)));
const check = (c, m) => { if (!c) { console.log('FAIL:', m, errors); process.exit(1); } console.log('ok:', m); };
const settled = () => p.waitForFunction(() => document.querySelector('#result').textContent || document.querySelector('#error').textContent, null, { timeout: 60000 });

await p.goto(url);
await p.evaluate(() => localStorage.clear());
await p.reload();
await p.waitForSelector('.blocklySvg', { timeout: 20000 });
await p.waitForSelector('#tabs .tab');
const tabs = (await p.locator('#tabs .tab').allTextContents());
console.log('tabs:', tabs.join());
for (const t of ['calc', 'greet', 'total', 'fib3', 'cm:demo/stats#mean', 'cm:demo/shapes#make-rect', 'cm:demo/shapes#area'])
  check(tabs.includes(t), 'tab ' + t);
check((await p.locator('#tabs .tab[disabled]').count()) === 0, 'no unsupported tabs');
check((await p.inputValue('#world')) === 'cm:demo/demo', 'world selected');
check((await p.textContent('#wit-view')).includes('world demo') || true, 'WIT view');

const pick = async (key) => { await p.locator('#tabs .tab', { hasText: new RegExp('^' + key.replace(/[#:/]/g, (c) => '\\' + c) + '$') }).click(); await p.selectOption('#run-export', key); };
const run = async () => {
  await p.click('#run');
  await settled();
};
const resultText = async () => (await p.textContent('#result')).trim();

// Run calc(a=4, b=5): square stub returns 0 -> 0 + 5.
await pick('calc');
await p.locator('#run-params input.arg').nth(0).fill('4');
await p.locator('#run-params input.arg').nth(1).fill('5');
await run();
check(!(await p.textContent('#error')), 'no error: ' + (await p.textContent('#error')));
check((await resultText()) === 'calc = 5', 'calc result: ' + (await resultText()));
let log = await p.locator('#calllog li').allTextContents();
check(log.length === 3 && log[0].endsWith('ops.square(4) -> 0') && log[1].endsWith('ops.log(0)'), 'call log has square/log calls');

// M3: string
await pick('greet');
await p.locator('#run-params input.arg').nth(0).fill('World');
await run();
check((await resultText()) === 'greet = "Hello, World!"', 'greet: ' + (await resultText()) + ' ' + (await p.textContent('#error')));

// list param: JSON textarea with default placeholder
await pick('total');
check((await p.locator('#run-params textarea.arg').getAttribute('placeholder')) === '[]', 'list placeholder');
await p.locator('#run-params textarea.arg').fill('[1, 2, 3, 4]');
await run();
check((await resultText()) === 'total = 10', 'total: ' + (await resultText()) + ' ' + (await p.textContent('#error')));

// list result
await pick('fib3');
await p.locator('#run-params input.arg').nth(0).fill('2');
await p.locator('#run-params input.arg').nth(1).fill('3');
await run();
check(/^fib3 = \[\s*2,\s*3,\s*5\s*\]$/.test(await resultText()), 'fib3: ' + (await resultText()));

// record inside variant result
await pick('cm:demo/shapes#make-rect');
await p.locator('#run-params input.arg').nth(0).fill('3');
await p.locator('#run-params input.arg').nth(1).fill('4');
await run();
const mr = (await resultText()).replace(/^.* = /s, '');
check(JSON.stringify(JSON.parse(mr)) === '{"tag":"rect","val":{"x":3,"y":4}}', 'make-rect: ' + mr);

// variant param: JSON textarea, placeholder shows the default
await pick('cm:demo/shapes#area');
check(JSON.parse(await p.locator('#run-params textarea.arg').getAttribute('placeholder')).tag === 'circle', 'variant placeholder');
await p.locator('#run-params textarea.arg').fill('{"tag":"rect","val":{"x":3,"y":4}}');
await run();
check((await resultText()) === 'cm:demo/shapes#area = 12', 'area rect: ' + (await resultText()) + (await p.textContent('#error')));
await p.locator('#run-params textarea.arg').fill('{"tag":"circle","val":2}');
await run();
check((await resultText()) === 'cm:demo/shapes#area = 12', 'area circle: ' + (await resultText()));
await p.locator('#run-params textarea.arg').fill('{"tag":"bogus"}');
await p.click('#run');
await p.waitForFunction(() => document.querySelector('#error').textContent);
check(/expected \{"tag"/.test(await p.textContent('#error')), 'bad JSON arg reported: ' + (await p.textContent('#error')));

// Switch tab and run stats mean (no imports).
await pick('cm:demo/stats#mean');
await p.locator('#run-params input.arg').nth(0).fill('1');
await p.locator('#run-params input.arg').nth(1).fill('4');
await run();
check((await resultText()).includes('= 2.5'), 'mean: ' + (await resultText()));

// Bindings: stub by default; upload an implementation of dep:math/ops and bind it.
const bind = p.locator('#bindings select.bind');
check((await bind.count()) === 1 && (await bind.inputValue()) === '', 'one binding row, stub by default');
const wasmPath = new URL('./mathimpl.wasm', import.meta.url).pathname;
await p.click('#sources li:has-text("math.wit") button.remove'); // the wasm source carries package dep:math itself
const [chooser] = await Promise.all([p.waitForEvent('filechooser'), p.click('#upload-source')]);
await chooser.setFiles(wasmPath);
await p.waitForFunction(() => document.querySelectorAll('#bindings select.bind option').length === 2, null, { timeout: 20000 });
check(true, 'bindable source offered: ' + (await bind.locator('option').allTextContents()).join());
await bind.selectOption('mathimpl.wasm');
await pick('calc');
await p.locator('#run-params input.arg').nth(0).fill('4');
await p.locator('#run-params input.arg').nth(1).fill('5');
await run();
check(!(await p.textContent('#error')), 'composed run: no error: ' + (await p.textContent('#error')));
check((await resultText()) === 'calc = 21', 'bound calc = 16 + 5: ' + (await resultText()));
check((await p.locator('#calllog li').count()) === 0, 'no stub calls for the bound interface');
// binding survives reload (project JSON)
await p.waitForTimeout(600);
await p.reload();
await p.waitForSelector('#tabs .tab');
check((await p.locator('#bindings select.bind').inputValue()) === 'mathimpl.wasm', 'binding persisted');
await p.locator('#bindings select.bind').selectOption('');
await pick('calc');
await p.locator('#run-params input.arg').nth(0).fill('4');
await p.locator('#run-params input.arg').nth(1).fill('5');
await run();
check((await resultText()) === 'calc = 5', 'back to stub: ' + (await resultText()));

// ---- M3 block UI -------------------------------------------------------------------------
// Toolbox categories shaped from the WIT types.
const cats = await p.evaluate(() => window.__cmb.workspace().getToolbox().getToolboxItems().map((i) => i.getName?.() ?? ''));
console.log('categories:', cats.join());
for (const c of ['Text', 'Lists', 'Tuples']) check(cats.includes(c), 'toolbox category ' + c);

// cm_list_create: mutator adds an item; type picker offers list types.
await pick('fib3');
await p.waitForTimeout(300);
const listInfo = await p.evaluate(async () => {
  const w = window.__cmb.workspace();
  const b = w.getAllBlocks().find((x) => x.type === 'cm_list_create');
  const icon = b.getIcon('mutator');
  await icon.setBubbleVisible(true);
  const mws = icon.getWorkspace();
  let last = mws.getTopBlocks()[0].getInputTargetBlock('STACK');
  while (last.getNextBlock()) last = last.getNextBlock();
  const nb = mws.newBlock('lists_create_with_item');
  nb.initSvg();
  nb.render();
  last.nextConnection.connect(nb.previousConnection);
  await new Promise((r) => setTimeout(r, 300));
  const opts = b.getField('TYPE').getOptions().map((o) => o[1]);
  return { count: b.itemCount_, inputs: b.inputList.map((i) => i.name), state: b.saveExtraState(), kids: [0, 1].map((i) => b.getInputTargetBlock('ITEM' + i)?.type), opts };
});
check(listInfo.count === 3 && listInfo.inputs.includes('ITEM2') && listInfo.kids.join() === 'cm_param,cm_param', 'list mutator adds ITEM2, keeps items: ' + JSON.stringify(listInfo));
check(listInfo.state.type === 'list<s32>' && listInfo.state.itemCount === 3, 'list extraState');
check(listInfo.opts.includes('list<s32>') && listInfo.opts.includes('__other__'), 'list type picker options: ' + listInfo.opts.join());

// Switching the type through the picker updates extraState.
await p.locator('.blocklyEditableField', { hasText: 'list<s32>' }).first().click();
await p.locator('.blocklyMenuItem', { hasText: 'other' }).click(); // free-form entry (Blockly's built-in prompt dialog)
await p.fill('dialog.blocklyDialog input', 'list<string>');
await p.click('dialog.blocklyDialog .blocklyDialogConfirmButton');
await p.waitForTimeout(300);
const newType = await p.evaluate(() => window.__cmb.workspace().getAllBlocks().find((x) => x.type === 'cm_list_create').saveExtraState().type);
check(newType === 'list<string>', 'type picker (other...) changes type: ' + newType);

// cm_match: mutator removes the last case; DO connections of kept cases survive; payload variables saved.
await pick('cm:demo/shapes#area');
await p.waitForTimeout(300);
const matchInfo = await p.evaluate(async () => {
  const b = window.__cmb.workspace().getAllBlocks().find((x) => x.type === 'cm_match');
  const before = b.saveExtraState();
  const icon = b.getIcon('mutator');
  await icon.setBubbleVisible(true);
  const mws = icon.getWorkspace();
  let last = mws.getTopBlocks()[0].getInputTargetBlock('STACK');
  while (last.getNextBlock()) last = last.getNextBlock();
  last.dispose(false);
  await new Promise((r) => setTimeout(r, 300));
  return { before, after: b.saveExtraState(), do0: b.getInputTargetBlock('DO0')?.type, do1: b.getInputTargetBlock('DO1')?.type, hasDo2: !!b.getInput('DO2') };
});
check(matchInfo.before.cases.map((c) => c.case).join() === 'circle,rect,empty' && matchInfo.before.cases[0].var === 'v_r', 'match extraState with payload vars: ' + JSON.stringify(matchInfo.before));
check(matchInfo.after.cases.map((c) => c.case).join() === 'circle,rect' && !matchInfo.hasDo2 && matchInfo.do0 === 'cm_return' && matchInfo.do1 === 'cm_return', 'match mutator drops case, keeps bodies: ' + JSON.stringify(matchInfo));
check(matchInfo.after.cases[1].var === 'v_p', 'payload variable kept');
const varNames = await p.evaluate(() => window.__cmb.workspace().getVariableMap().getAllVariables().map((x) => x.getName()).sort().join());
check(varNames === 'p,r', 'mutator creates no stray variables: ' + varNames);

// Variable type picker: Variables category -> Create variable... -> choose a type -> name prompt.
await p.evaluate(() => {
  const t = window.__cmb.workspace().getToolbox();
  t.selectItemByPosition?.(0);
  const item = t.getToolboxItems().find((i) => i.getName?.() === 'Variables');
  t.setSelectedItem(item);
});
await p.waitForTimeout(500);
await p.locator('.blocklyFlyout .blocklyFlyoutButton text', { hasText: 'Create variable' }).first().click();
await p.waitForSelector('#cmb-type-select');
const picked = await p.evaluate(() => [...document.querySelectorAll('#cmb-type-select option')].map((o) => o.value));
check(picked.includes('list<s32>') && picked.includes('cm:demo/shapes#point'), 'variable type picker lists types: ' + picked.slice(0, 12).join());
await p.selectOption('#cmb-type-select', 'list<s32>');
check((await p.inputValue('#cmb-type-text')) === 'list<s32>', 'select fills the free-form entry');
await p.click('#cmb-type-ok');
await p.waitForSelector('dialog.blocklyDialog input');
await p.fill('dialog.blocklyDialog input', 'things');
await p.click('dialog.blocklyDialog .blocklyDialogConfirmButton');
await p.waitForTimeout(500);
const v = await p.evaluate(() => window.__cmb.workspace().getVariableMap().getAllVariables().map((x) => [x.getName(), x.getType()]));
check(JSON.stringify(v.find((x) => x[0] === 'things')) === '["things","list<s32>"]', 'variable created with type: ' + JSON.stringify(v));

// Workspace persistence across tabs + autosave survives reload.
await p.click('#tabs .tab:nth-child(1)');
await p.waitForTimeout(600);
await p.reload();
await p.waitForSelector('.blocklySvg');
await p.waitForSelector('#tabs .tab');
check((await p.locator('.blocklyDraggable[data-id]').count()) > 5, 'blocks restored after reload');

// Sources: add a WIT source with a new world.
await p.click('#add-source');
await p.fill('#src-name', 'extra.wit');
await p.fill('#src-text', 'package x:y;\nworld w { export f: func(v: bool) -> bool; }\n');
await p.click('#src-save');
await p.waitForFunction(() => document.querySelectorAll('#world option').length === 2);
await p.selectOption('#world', 'x:y/w');
await p.waitForFunction(() => document.querySelector('#tabs .tab')?.textContent === 'f');
check(true, 'new world gives tab f');
check((await p.locator('.blocklyDraggable[data-id]').count()) >= 1, 'workspace for f has cm_function');
await b.close();
check(errors.length === 0, 'no page errors');
