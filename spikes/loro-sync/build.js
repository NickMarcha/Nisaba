// Bundle the browser client. loro-crdt is aliased to its base64 build (WASM inlined),
// so loro-codemirror and our code share one instance and no .wasm loader is needed.
import fs from 'node:fs';
import * as esbuild from 'esbuild';

// Patch for loro-codemirror 0.3.3 (dist/sync.js and dist/undo.js): the import/undo handlers `return` on the
// first event in a batch that is not the editor's text. Loro orders events by container registration, so a
// batch with a frontmatter (map) change before the body change drops the body change from the view and the
// editor silently drifts from the doc. Skipping the event (`continue`) instead fixes it.
// Set NO_PATCH=1 to build without it and watch test C2c (and page load) fail.
const patchLoroCodemirror = {
  name: 'patch-loro-codemirror',
  setup(build) {
    build.onLoad({ filter: /loro-codemirror[\\/]dist[\\/](sync|undo)\.js$/ }, (args) => {
      let src = fs.readFileSync(args.path, 'utf8');
      const before = src;
      src = src.replace(/if \(diff\.type !== "text"\)\s*return;/g, 'if (diff.type !== "text") continue;')
        .replace(/if \(target !== text\.id\)\s*return;/g, 'if (target !== text.id) continue;');
      if (src === before) throw new Error(`loro-codemirror patch did not apply to ${args.path}`);
      return { contents: src, loader: 'js' };
    });
  },
};

const r = await esbuild.build({
  entryPoints: ['client/main.js'], bundle: true, format: 'esm', target: 'es2022',
  outfile: 'public/bundle.js', minify: true, metafile: true,
  alias: { 'loro-crdt': './node_modules/loro-crdt/base64/index.js' },
  plugins: process.env.NO_PATCH ? [] : [patchLoroCodemirror],
});
const bytes = Object.values(r.metafile.outputs).reduce((n, o) => n + o.bytes, 0);
console.log(`built public/bundle.js (${(bytes / 1e6).toFixed(2)} MB)${process.env.NO_PATCH ? ' WITHOUT loro-codemirror patch' : ''}`);
