// Headless-browser smoke test of the demo notebook (Test view). Usage:
//   (cd crates/app && trunk build) && python3 -m http.server 8089 -d crates/app/dist &
//   PW=/path/to/playwright-core/index.mjs SHOT=/tmp/notebook.png node js/test/notebook-smoke.mjs http://127.0.0.1:8089/
const { chromium } = await import(process.env.PW || 'playwright-core');
const url = process.argv[2] ?? 'http://127.0.0.1:8089/';
const b = await chromium.launch({ executablePath: process.env.CHROME || '/usr/bin/google-chrome', args: ['--no-sandbox'] });
const p = await b.newPage({ viewport: { width: 1400, height: 1000 } });
const errors = [];
p.on('pageerror', (e) => errors.push(e.message.slice(0, 300)));
const check = (c, m) => { if (!c) { console.log('FAIL:', m, errors); process.exit(1); } console.log('ok:', m); };
const byName = async (name) => {
  const all = p.locator('.cell.code');
  for (let i = 0; i < await all.count(); i++) if ((await all.nth(i).locator('input.cell-name').inputValue()) === name) return all.nth(i);
  throw new Error('no cell ' + name);
};
const idle = () => p.waitForFunction(() => !document.querySelector('.nb-busy')?.textContent, null, { timeout: 90000 });

await p.goto(url);
await p.evaluate(() => localStorage.clear());
await p.reload();
await p.waitForSelector('.blocklySvg', { timeout: 20000 });
await p.waitForSelector('#tabs .tab');
await p.click('#view-test');
await p.waitForSelector('.cell.code');
check((await p.locator('.cell.md').count()) === 5 && (await p.locator('.cell.code').count()) === 10, 'demo notebook: 5 markdown + 10 code cells');
check((await p.textContent('.cell.md h1')) === 'Test notebook', 'markdown rendered');
check((await p.locator('.cell.code .status-notrun').count()) === 10, 'all cells not run');

// Workspaces inject lazily and get a toolbox with Component / Cells / Test categories.
await p.waitForFunction(() => document.querySelectorAll('.cell-ws .blocklySvg').length >= 1, null, { timeout: 20000 });
const sumCell = await byName('sum');
await sumCell.scrollIntoViewIfNeeded();
await p.waitForTimeout(800);
await (await byName('checks')).scrollIntoViewIfNeeded();
await p.waitForFunction(() => window.__cmb.cellWorkspace('c8'), null, { timeout: 20000 });
await p.waitForTimeout(500);
const cats = await p.evaluate(() => window.__cmb.cellWorkspace('c8').getToolbox().getToolboxItems().map((i) => i.getName?.() ?? ''));
console.log('cell categories:', cats.join());
for (const c of ['Component', 'Cells', 'Test']) check(cats.includes(c), 'cell toolbox category ' + c);
check(!cats.includes('Function'), 'no Function category in cells');

// Run a single cell that needs an earlier one: error; then run all.
await (await byName('doubled')).locator('button.run').click();
await idle();
check((await (await byName('doubled')).locator('.cell-msg').textContent()).includes("'sum'"), 'ref to unrun cell is reported');

await p.click('#nb-run-all');
await idle();
const outText = async (n) => (await (await byName(n)).locator('.cell-out').textContent()).trim();
const status = async (n) => (await (await byName(n)).locator('.status').textContent()).trim();
for (const n of ['sum', 'doubled', 'series', 'shape', 'checks', 'counter', 'counter-total', 'counter-check', 'ticks', 'stream-sum']) check((await status(n)) === 'ok', `${n}: ${await status(n)} ${await (await byName(n)).locator('.cell-msg').textContent()}`);
check((await outText('sum')) === '10', 'sum = 10');
check((await outText('doubled')) === '20', 'doubled = 20 (cell ref)');
check((await (await byName('series')).locator('.viz-chart canvas').count()) === 1, 'chart drawn for list<s32>');
check((await (await byName('series')).locator('.viz-table tbody tr').count()) === 12, 'table rows for the list');
check((await (await byName('shape')).locator('.badge').first().textContent()) === 'rect', 'variant badge');
check((await outText('shape')).includes('x') && (await outText('shape')).includes('3'), 'variant payload record: ' + (await outText('shape')));
check((await outText('checks')).includes('Hello, notebook!'), 'checks result string');
check((await p.textContent('#nb-summary')).includes('tests: 3 passed, 0 failed'), 'summary: ' + (await p.textContent('#nb-summary')));
// M5: a resource result is a badge; the later cells used the live counter (10 + 5 + 7 = 22).
check((await (await byName('counter')).locator('.badge-resource').textContent()) === 'resource counter #1', 'resource badge: ' + (await outText('counter')));
check((await outText('counter-total')) === '22', 'counter methods share the instance state: ' + (await outText('counter-total')));
check(!(await (await byName('counter')).locator('.viz-stale').count()), 'live resource is not marked run again');
// M6: a stream result is collected into a list (badge + table); a cell consumed a stream with `for each`.
check((await (await byName('ticks')).locator('.viz-stream .badge').first().textContent()) === 'stream: 4 items', 'stream result badge: ' + (await outText('ticks')));
check((await (await byName('ticks')).locator('.viz-table tbody tr').count()) === 4, 'stream items as table rows');
check((await outText('stream-sum')) === '10', 'stream for each sums the ticker: ' + (await outText('stream-sum')));
// Regression: lazily injecting cell workspaces (scrolling them into view) must not mark cells stale.
for (const c of await p.locator('.cell').all()) { await c.scrollIntoViewIfNeeded(); await p.waitForTimeout(150); }
await p.waitForTimeout(600); // past the 400 ms change debounce
check(!(await p.textContent('#nb-summary')).includes('stale'), 'no stale cells after scrolling: ' + (await p.textContent('#nb-summary')));

// Make the assertion fail: change sum's list via the stored workspace is intrusive; instead edit an assert message
// target: set the first number block of the `sum` list to 5 -> sum = 14 -> assertions fail, cell turns red.
await p.evaluate(() => {
  const w = window.__cmb.cellWorkspace('c2');
  const n = w.getAllBlocks().find((x) => x.type === 'math_number');
  n.setFieldValue(5, 'NUM');
});
await p.waitForTimeout(800);
check((await status('sum')) === 'stale', 'edited cell is stale: ' + (await status('sum')));
check((await status('doubled')) === 'stale', 'dependent cell is stale: ' + (await status('doubled')));
await p.click('#nb-run-all');
await idle();
check((await outText('sum')) === '14', 'sum = 14 after edit: ' + (await outText('sum')));
check((await status('checks')) === 'assertion failed', 'checks fail: ' + (await status('checks')));
check((await (await byName('checks')).locator('.cell-msg').textContent()).includes('sum of 1..4 is 10'), 'failure message shown');
check((await (await byName('checks')).evaluate((e) => e.classList.contains('failed'))), 'cell marked red');
check((await p.textContent('#nb-summary')).includes('tests: 2 passed, 1 failed'), 'summary shows failure: ' + (await p.textContent('#nb-summary')));

// Persistence: outputs survive a reload (autosave), still fresh.
await p.waitForTimeout(600);
await p.reload();
await p.waitForSelector('.cell.code', { state: 'attached' });
await p.click('#view-test');
await p.waitForTimeout(500);
check((await outText('sum')) === '14', 'output persisted over reload');
check((await status('sum')) === 'ok', 'persisted cell is not stale: ' + (await status('sum')));
// A restored resource output has no live object: "resource: run again"; running a cell that needs it explains.
check((await (await byName('counter')).locator('.viz-stale').textContent()) === 'resource: run again', 'restored resource output is marked run again');
await (await byName('counter-total')).locator('button.run').click();
await idle();
check((await (await byName('counter-total')).locator('.cell-msg').textContent()).includes('resource: run again'), 'cell using a restored resource asks to run again: ' + (await (await byName('counter-total')).locator('.cell-msg').textContent()));
await (await byName('counter')).locator('button.run-below').click();
await idle();
check((await status('counter-total')) === 'ok' && (await outText('counter-total')) === '22', 'run below recreates the counter: ' + (await outText('counter-total')));

// Design change makes everything stale.
await p.click('#view-design');
await p.locator('#tabs .tab', { hasText: /^greet$/ }).click();
await p.evaluate(() => {
  const w = window.__cmb.workspace();
  w.getAllBlocks().find((x) => x.type === 'text' && x.getFieldValue('TEXT') === 'Hello, ').setFieldValue('Hi, ', 'TEXT');
});
await p.waitForTimeout(800);
await p.click('#view-test');
check((await status('sum')) === 'stale', 'design edit marks cells stale: ' + (await status('sum')));
await p.click('#nb-run-all');
await idle();
check((await status('checks')) === 'assertion failed', 'rerun uses rebuilt component (assertion still failing)');

// Markdown edit on double-click.
await p.locator('.md-rendered').first().dblclick();
await p.locator('textarea.md-edit').fill('# Edited');
await p.locator('textarea.md-edit').blur();
check((await p.textContent('.cell.md h1')) === 'Edited', 'markdown edit');

// Add / rename / delete.
await p.click('#nb-add-code');
check((await p.locator('.cell.code').count()) === 11, 'add code cell');
const added = p.locator('.cell.code').last();
await added.locator('input.cell-name').fill('Bad Name');
await added.locator('input.cell-name').blur();
check((await p.textContent('#nb-error')).includes('invalid cell name'), 'invalid name rejected');
await added.locator('input.cell-name').fill('extra');
await added.locator('input.cell-name').blur();
check((await p.textContent('#nb-error')) === '', 'valid name accepted');
await added.locator('button.delete').click();
check((await p.locator('.cell.code').count()) === 10, 'delete cell');

// Final state for the screenshot: restore the greeting and run all.
await p.click('#view-design');
await p.evaluate(() => {
  const w = window.__cmb.workspace();
  w.getAllBlocks().find((x) => x.type === 'text' && x.getFieldValue('TEXT') === 'Hi, ').setFieldValue('Hello, ', 'TEXT');
});
await p.waitForTimeout(800);
await p.evaluate(() => {
  const w = window.__cmb.cellWorkspace('c2');
  w.getAllBlocks().find((x) => x.type === 'math_number').setFieldValue(1, 'NUM');
});
await p.click('#view-test');
await p.waitForTimeout(800);
await p.click('#nb-run-all');
await idle();
check((await p.textContent('#nb-summary')).includes('tests: 3 passed, 0 failed'), 'final summary: ' + (await p.textContent('#nb-summary')));
await (await byName('series')).scrollIntoViewIfNeeded();
await p.waitForTimeout(500);
if (process.env.SHOT) await p.screenshot({ path: process.env.SHOT, fullPage: false });
check(errors.length === 0, 'no page errors ' + errors.join('|'));
await b.close();
console.log('notebook smoke ok');
