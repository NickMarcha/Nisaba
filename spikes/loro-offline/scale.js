// 5,000 notes, each ~2 KB with 30 edit sessions of history. Measures size, load time and memory.
import { LoroDoc } from 'loro-crdt';
import { newPeer, applyMarkdown, projectMd, commit } from './lib.js';
const N = Number(process.argv[2] ?? 5000);
const para = (i, k) => `Paragraph ${k} of note ${i}. ` + 'Some ordinary prose about the content pipeline and who owns what. '.repeat(4) + '\n\n';
const mb = (b) => (b / 1048576).toFixed(1) + ' MB';
const gc = () => global.gc && global.gc();

let t0 = performance.now();
const snapshots = [];
let mdBytes = 0;
for (let i = 0; i < N; i++) {
  const d = newPeer(1 + (i % 3));
  let md = `---\nid: N${i}\ntype: topic\nstatus: to stream\ntags: [a, b]\n---\n# Note ${i}\n\n` + Array.from({ length: 6 }, (_, k) => para(i, k)).join('');
  applyMarkdown(d, md); commit(d, 'create');
  for (let e = 0; e < 30; e++) {               // 30 edit sessions: change a sentence, sometimes a property
    md = md.replace(`Paragraph ${e % 6} of note`, `Paragraph ${e % 6} (rev ${e}) of note`).replace(/\(rev \d+\) \(rev/, '(rev');
    if (e % 10 === 0) md = md.replace(/status: .*/, `status: s${e}`);
    applyMarkdown(d, md); commit(d, 'edit ' + e);
  }
  mdBytes += projectMd(d).length;
  snapshots.push(d.export({ mode: 'snapshot' }));
  d.free();
}
const build = performance.now() - t0;
const snapBytes = snapshots.reduce((s, b) => s + b.length, 0);
console.log(`notes: ${N} | markdown total: ${mb(mdBytes)} | Loro snapshots incl. full history: ${mb(snapBytes)} (${(snapBytes / mdBytes).toFixed(2)}x markdown) | build ${(build / 1000).toFixed(1)} s`);

gc(); const heap0 = process.memoryUsage();
t0 = performance.now();
const docs = snapshots.map((s) => { const d = new LoroDoc(); d.import(s); return d; });
const load = performance.now() - t0;
gc(); const heap1 = process.memoryUsage();
console.log(`load all ${N} into memory: ${(load / 1000).toFixed(2)} s | RSS +${mb(heap1.rss - heap0.rss)} | wasm/arrayBuffers +${mb(heap1.arrayBuffers - heap0.arrayBuffers)}`);

t0 = performance.now();
let total = 0;
for (const d of docs) total += projectMd(d).length;
console.log(`project all to Markdown: ${((performance.now() - t0) / 1000).toFixed(2)} s`);

t0 = performance.now();
const one = docs[42]; const f = one.frontiers();
const old = one.forkAt([one.getAllChanges().get('1')?.[0] ? { peer: '1', counter: 0 } : f[0]]);
console.log(`open note 42 as of its first version: ${(performance.now() - t0).toFixed(1)} ms`);
