import { defineConfig } from 'vite';
import { fileURLToPath } from 'node:url';

const empty = fileURLToPath(new URL('./src/empty.js', import.meta.url));

// Library build: a single ES module (../public/cmb.js); jco's wasm is inlined.
export default defineConfig({
  base: './',
  resolve: { alias: { 'node:fs/promises': empty } },
  build: {
    outDir: '../public',
    emptyOutDir: true,
    assetsInlineLimit: Number.MAX_SAFE_INTEGER,
    chunkSizeWarningLimit: 20000,
    rolldownOptions: { output: { codeSplitting: false } },
    lib: { entry: 'src/cmb.js', formats: ['es'], fileName: () => 'cmb.js' },
  },
});
