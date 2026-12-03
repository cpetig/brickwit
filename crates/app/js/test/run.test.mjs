import { readFileSync } from 'node:fs';
import { transpileAndRun } from '../src/run.js';
const bytes = readFileSync(new URL(process.argv[2] ?? './calc.wasm', import.meta.url));
const r = await transpileAndRun(bytes, 'calc', [10, 3]);
console.log('calc(10,3) =', r);
if (r !== 7) process.exit(1);
