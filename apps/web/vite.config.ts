import { defineConfig, type Plugin } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const here = (p: string) => fileURLToPath(new URL(p, import.meta.url));

/**
 * Write dist/sw.js from sw-template.js with the list of built files, so the
 * service worker can cache the whole app shell when it installs.
 */
function serviceWorker(): Plugin {
  return {
    name: 'nisaba-service-worker',
    apply: 'build',
    generateBundle(_options, bundle) {
      const built = Object.keys(bundle).filter((f) => !f.endsWith('.map'));
      const pub = readdirSync(here('./public'));
      // index.html is emitted after this hook runs, so it is added by name.
      const files = [...new Set([...built, ...pub, 'index.html'])].map((f) => '/' + f).sort();
      const hash = createHash('sha256');
      for (const f of built) {
        const out = bundle[f];
        hash.update(f);
        hash.update(out.type === 'chunk' ? out.code : typeof out.source === 'string' ? out.source : Buffer.from(out.source));
      }
      const source = readFileSync(here('./sw-template.js'), 'utf8')
        .replace('__VERSION__', hash.digest('hex').slice(0, 12))
        .replace('__FILES__', JSON.stringify(files));
      this.emitFile({ type: 'asset', fileName: 'sw.js', source });
    },
  };
}

export default defineConfig({
  plugins: [svelte(), serviceWorker()],
  resolve: {
    // One loro-crdt for the app and loro-codemirror: the web build, which loads
    // its .wasm as a separate file. Code under src/sync imports plain
    // 'loro-crdt' so the same files run in Node for the tests.
    alias: [{ find: /^loro-crdt$/, replacement: 'loro-crdt/web' }],
  },
  // Pre-bundling moves loro-crdt's JavaScript away from its .wasm file, and the
  // dev server then answers the .wasm request with index.html.
  // The same for SQLite's .wasm (used by the index worker).
  optimizeDeps: { exclude: ['loro-crdt', '@sqlite.org/sqlite-wasm'] },
  // The desktop app's dev mode (tauri.conf.json devUrl) expects this port.
  server: { port: 5173, strictPort: true },
  // The index worker imports modules and WebAssembly, so it is built as an ES module.
  worker: { format: 'es' },
  build: {
    target: 'es2022',
    chunkSizeWarningLimit: 1500,
  },
});
