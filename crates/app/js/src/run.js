import { generate } from '@bytecodealliance/jco/component';

/**
 * Transpile a component to JS in memory and call one exported function.
 * Works for components without imports (M1 world).
 */
export async function transpileAndRun(componentBytes, fnName, args) {
  const { files } = await generate(new Uint8Array(componentBytes), {
    name: 'component',
    instantiation: { tag: 'async' },
    noTypescript: true,
    noNodejsCompat: true,
  });
  const byName = new Map(files);
  const jsKey = [...byName.keys()].find((k) => k.endsWith('.js'));
  const url = 'data:text/javascript;base64,' + toBase64(byName.get(jsKey));
  {
    const mod = await import(/* @vite-ignore */ url);
    const inst = await mod.instantiate(
      async (path) => {
        const bytes = byName.get(path);
        if (!bytes) throw new Error('missing core module ' + path);
        return WebAssembly.compile(bytes);
      },
      {},
    );
    const fn = inst[fnName];
    if (typeof fn !== 'function') throw new Error(`export '${fnName}' not found`);
    return fn(...args);
  }
}

function toBase64(bytes) {
  let s = '';
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}
