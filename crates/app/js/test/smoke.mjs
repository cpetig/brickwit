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
check((await p.locator('#tabs .tab').allTextContents()).join() === 'calc,cm:demo/stats#mean', 'tabs: calc + stats#mean');
check((await p.inputValue('#world')) === 'cm:demo/demo', 'world selected');
check((await p.textContent('#wit-view')).includes('world demo'), 'WIT view shows world');

// Run calc(a=4, b=5): square stub returns 0 -> 0 + 5.
await p.locator('#run-params input.arg').nth(0).fill('4');
await p.locator('#run-params input.arg').nth(1).fill('5');
await p.click('#run');
await settled();
check(!(await p.textContent('#error')), 'no error: ' + (await p.textContent('#error')));
check((await p.textContent('#result')).includes('calc = 5'), 'result: ' + (await p.textContent('#result')));
const log = await p.locator('#calllog li').allTextContents();
console.log(log);
check(log.length === 3 && log[0].endsWith('ops.square(4) -> 0') && log[1].endsWith('ops.log(0)') && log[2].endsWith('ops.square(4) -> 0'), 'call log has square/log calls');

// Switch tab and run stats mean (no imports).
await p.click('#tabs .tab:nth-child(2)');
await p.selectOption('#run-export', 'cm:demo/stats#mean');
await p.locator('#run-params input.arg').nth(0).fill('1');
await p.locator('#run-params input.arg').nth(1).fill('4');
await p.click('#run');
await p.waitForFunction(() => /mean/.test(document.querySelector('#result').textContent) || document.querySelector('#error').textContent);
check((await p.textContent('#result')).includes('= 2.5'), 'mean: ' + (await p.textContent('#result')));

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
