// Headless-browser check of the M6 blocks (shapes, typed variables, select mutator, break inside our loops, save/load).
//   PW=/path/to/playwright-core/index.mjs node js/test/async-blocks-smoke.mjs http://127.0.0.1:8089/
const { chromium } = await import(process.env.PW || 'playwright-core');
const url = process.argv[2] ?? 'http://127.0.0.1:8089/';
const b = await chromium.launch({ executablePath: process.env.CHROME || '/usr/bin/google-chrome', args: ['--no-sandbox'] });
const p = await b.newPage({ viewport: { width: 1400, height: 900 } });
const errors = [];
p.on('pageerror', (e) => errors.push(e.message.slice(0, 300)));
const check = (c, m) => { if (!c) { console.log('FAIL:', m, errors); process.exit(1); } console.log('ok:', m); };
await p.goto(url);
await p.evaluate(() => localStorage.clear());
await p.reload();
await p.waitForSelector('.blocklySvg', { timeout: 20000 });
await p.waitForSelector('#tabs .tab');

const r = await p.evaluate(async () => {
  const { Blockly, workspace } = window.__cmb;
  const ws = workspace();
  const out = {};
  const mk = (type, state) => {
    const blk = ws.newBlock(type);
    if (state) blk.loadExtraState(state);
    blk.initSvg();
    blk.render();
    return blk;
  };
  // new stream / future: typed variables
  const sn = mk('cm_stream_new', { type: 'stream<u8>' });
  const vt = (f) => ws.getVariableMap().getVariableById(sn.getFieldValue(f))?.getType();
  out.streamVars = [vt('READ'), vt('WRITE')];
  const fn = mk('cm_future_new', { type: 'future<string>' });
  const vf = (f) => ws.getVariableMap().getVariableById(fn.getFieldValue(f))?.getType();
  out.futureVars = [vf('READ'), vf('WRITE')];
  out.unitStream = (() => { const u = mk('cm_stream_new', { type: 'stream' }); return [u.saveExtraState().type, ws.getVariableMap().getVariableById(u.getFieldValue('WRITE'))?.getType()]; })();
  sn.setType_('stream<s32>');
  out.retyped = sn.saveExtraState().type;
  out.pickerOptions = sn.getField('TYPE').getOptions().map((o) => o[1]);
  // shapes
  const shape = (type) => { const x = mk(type); return { inputs: x.inputList.map((i) => i.name).filter(Boolean), out: !!x.outputConnection, stmt: !!x.previousConnection }; };
  for (const t of ['cm_stream_write', 'cm_stream_read', 'cm_stream_for_each', 'cm_future_write', 'cm_future_read', 'cm_close', 'cm_discard', 'cm_task_return', 'cm_select']) out[t] = shape(t);
  // break inside our loops: no warning / not disabled
  const loop = mk('cm_stream_for_each');
  const brk = mk('controls_flow_statements');
  loop.getInput('DO').connection.connect(brk.previousConnection);
  Blockly.Events.fire(new Blockly.Events.BlockMove(brk));
  await new Promise((r) => setTimeout(r, 100));
  out.breakInLoop = { inLoop: !!brk.getSurroundLoop?.(), disabled: !brk.isEnabled() };
  // select mutator: add a third branch, keep children, remove the first
  const sel = mk('cm_select', { branches: [{ var: null }, { var: null }] });
  const s0 = mk('variables_get'); const s1 = mk('variables_get');
  sel.getInput('STREAM0').connection.connect(s0.outputConnection);
  sel.getInput('STREAM1').connection.connect(s1.outputConnection);
  const body1 = mk('cm_discard');
  sel.getInput('DO1').connection.connect(body1.previousConnection);
  const icon = sel.getIcon('mutator');
  await icon.setBubbleVisible(true);
  const mws = icon.getWorkspace();
  let last = mws.getTopBlocks()[0].getInputTargetBlock('STACK');
  while (last.getNextBlock()) last = last.getNextBlock();
  const nb = mws.newBlock('cm_select_item');
  nb.initSvg(); nb.render();
  last.nextConnection.connect(nb.previousConnection);
  await new Promise((r) => setTimeout(r, 300));
  out.selAdd = { n: sel.branches_.length, inputs: sel.inputList.map((i) => i.name).filter(Boolean), kid1: sel.getInputTargetBlock('STREAM1') === s1, body1: sel.getInputTargetBlock('DO1') === body1 };
  mws.getTopBlocks()[0].getInputTargetBlock('STACK').dispose(true); // remove the first branch (heals the stack)
  await new Promise((r) => setTimeout(r, 300));
  out.selRemove = { n: sel.branches_.length, kid0: sel.getInputTargetBlock('STREAM0') === s1, body0: sel.getInputTargetBlock('DO0') === body1, inputs: sel.inputList.map((i) => i.name).filter(Boolean) };
  out.selState = sel.saveExtraState();
  // save / load round trip of everything
  const saved = Blockly.serialization.workspaces.save(ws);
  ws.clear();
  Blockly.serialization.workspaces.load(saved, ws);
  const again = Blockly.serialization.workspaces.save(ws);
  const types = (s) => (s.blocks?.blocks ?? []).map((x) => x.type).sort().join();
  out.roundTrip = types(saved) === types(again) && JSON.stringify(saved.blocks.blocks.map((x) => x.extraState)) === JSON.stringify(again.blocks.blocks.map((x) => x.extraState));
  out.varsAfter = ws.getVariableMap().getAllVariables().map((v) => v.getType()).sort().join();
  out.warned = ws.getAllBlocks().filter((x) => x.getIcon('warning')).map((x) => x.type);
  return out;
});
console.log(JSON.stringify(r));
check(r.streamVars.join() === 'stream<u8>,stream-writer<u8>', 'cm_stream_new variables typed stream<T> / stream-writer<T>');
check(r.futureVars.join() === 'future<string>,future-writer<string>', 'cm_future_new variables typed');
check(r.unitStream.join() === 'stream,stream-writer', 'unit stream types');
check(r.retyped === 'stream<s32>' && r.pickerOptions.includes('stream') && r.pickerOptions.includes('stream<u32>') && r.pickerOptions.includes('__other__'), 'type picker offers stream types: ' + r.pickerOptions.join());
check(r.cm_stream_write.inputs.join() === 'STREAM,VALUE' && r.cm_stream_write.out, 'cm_stream_write shape');
check(r.cm_stream_read.inputs.join() === 'STREAM' && r.cm_stream_read.out, 'cm_stream_read shape');
check(r.cm_stream_for_each.inputs.join() === 'STREAM,DO' && r.cm_stream_for_each.stmt, 'cm_stream_for_each shape');
check(r.cm_future_write.inputs.join() === 'FUTURE,VALUE' && r.cm_future_read.inputs.join() === 'FUTURE' && r.cm_future_read.out, 'future blocks');
check(r.cm_close.inputs.join() === 'HANDLE' && r.cm_discard.inputs.join() === 'VALUE' && r.cm_task_return.inputs.join() === 'VALUE', 'close / discard / task_return');
check(r.breakInLoop.inLoop && !r.breakInLoop.disabled, 'break is allowed inside the stream for-each loop');
check(r.selAdd.n === 3 && r.selAdd.inputs.join() === 'STREAM0,DO0,STREAM1,DO1,STREAM2,DO2' && r.selAdd.kid1 && r.selAdd.body1, 'select mutator adds a branch, keeps children: ' + JSON.stringify(r.selAdd));
check(r.selRemove.n === 2 && r.selRemove.kid0 && r.selRemove.body0 && r.selRemove.inputs.length === 4, 'select mutator removes a branch, children shift: ' + JSON.stringify(r.selRemove));
check(r.selState.branches.length === 2 && r.selState.branches.every((x) => 'var' in x), 'select extraState branches: ' + JSON.stringify(r.selState));
check(r.roundTrip, 'save/load round trip keeps types and extraState');
check(errors.length === 0, 'no page errors');
await b.close();
console.log('async blocks smoke ok');
