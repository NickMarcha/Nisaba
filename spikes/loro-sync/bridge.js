// Desktop vault bridge: keeps a folder of .md files in sync with the server.
//  - remote change -> write the projection, remember its hash and doc version (echo suppression)
//  - disk change   -> coalesce per path (40 ms), import line by line against the version that was on disk
//  - frontmatter `id` identifies a file: same id at a new path = rename; same id at two paths = copy
//  - files without an id get one, written back into the file
// Usage: node bridge.js <dir> [ws-url] [name]
import fs from 'node:fs';
import path from 'node:path';
import chokidar from 'chokidar';
import { SyncClient } from './sync-client.js';
import { MANIFEST } from './proto.js';
import { addFile, entry, effectivePaths, newId } from './manifest.js';
import { applyMarkdown, importExternal, parseMd, projectMd, normalize, sha } from './lib.js';

export class Bridge {
  constructor({ dir, url, token, name = 'bridge' }) {
    this.dir = path.resolve(dir);
    this.client = new SyncClient({ url, token, name, subscribe: 'all' });
    this.diskPath = new Map();   // id -> relative path where this id's file is on disk
    this.fileState = new Map();  // rel -> { id, hash, frontiers } of the content we last wrote or imported
    this.recent = new Map();     // id -> last 16 versions put on disk: { frontiers, lines }, newest last
    this.selfRemoved = new Set();
    this.timers = new Map();
    this.events = [];            // what happened, for tests and logs
    this.writes = 0;
  }

  get manifest() { return this.client.manifest; }
  abs(rel) { return path.join(this.dir, rel); }
  idAt(rel) { for (const [id, p] of this.diskPath) if (p === rel) return id; }
  read(rel) {
    for (let i = 0; i < 5; i++) {
      try { return fs.readFileSync(this.abs(rel), 'utf8'); }
      catch (e) { if (e.code === 'ENOENT') return null; } // EBUSY/EPERM on Windows while another process writes: retry
    }
    return null;
  }
  remember(id, md, frontiers) {
    const list = this.recent.get(id) ?? [];
    list.push({ frontiers, lines: normalize(md).split('\n') });
    if (list.length > 16) list.shift();
    this.recent.set(id, list);
  }
  /**
   * The version an external writer most likely started from: the recent projection sharing the most
   * lines with the new file (ties: newest). An agent that read the file, thought, then wrote leaves
   * untouched lines identical to what it read, even if we rewrote the file in between.
   */
  likelyBase(id, md) {
    const lines = normalize(md).split('\n');
    let best = null, bestScore = -1;
    for (const v of this.recent.get(id) ?? []) {
      const pool = new Map();
      for (const l of v.lines) pool.set(l, (pool.get(l) ?? 0) + 1);
      let score = 0;
      for (const l of lines) if (pool.get(l) > 0) { score++; pool.set(l, pool.get(l) - 1); }
      if (score >= bestScore) { best = v; bestScore = score; }
    }
    return best?.frontiers;
  }
  log(e) { this.events.push({ ...e, t: Date.now() }); }
  schedule(key, fn, ms) {
    clearTimeout(this.timers.get(key));
    this.timers.set(key, setTimeout(() => { this.timers.delete(key); fn(); }, ms));
  }

  async start({ connect = true } = {}) {
    fs.mkdirSync(this.dir, { recursive: true });
    this.client.on('ready', () => this.reconcile());
    this.client.on('remote', (id) => (id === MANIFEST ? this.schedule('#m', () => this.reconcile(), 10) : this.schedule('#d' + id, () => this.project(id), 5)));
    this.watcher = chokidar.watch(this.dir, { ignored: (p) => path.basename(p).startsWith('.') && p !== this.dir });
    const onFs = (abs) => {
      if (!abs.endsWith('.md')) return;
      const rel = path.relative(this.dir, abs).split(path.sep).join('/');
      this.schedule('p:' + rel, () => this.onPath(rel), 40);
    };
    this.watcher.on('add', onFs).on('change', onFs).on('unlink', onFs);
    await new Promise((r) => this.watcher.on('ready', r));
    if (connect) this.client.connect();
  }

  async stop() { this.client.disconnect(); await this.watcher.close(); for (const t of this.timers.values()) clearTimeout(t); }

  onPath(rel) {
    const content = this.read(rel);
    if (content === null) {
      if (this.selfRemoved.delete(rel)) return;
      const id = this.idAt(rel);
      if (!id) return;
      this.fileState.delete(rel);
      // wait: a rename shows up as unlink + add, and the add may come second
      setTimeout(() => { if (this.diskPath.get(id) === rel && !fs.existsSync(this.abs(rel))) this.markDeleted(id, rel); }, 250);
      return;
    }
    if (this.fileState.get(rel)?.hash === sha(content)) return; // our own write
    const fid = parseMd(content).props.id;
    if (!fid || typeof fid !== 'string') return this.create(rel, content);
    const e = entry(this.manifest, fid);
    if (!e) return this.create(rel, content, fid, true); // id unknown to the vault (e.g. file from git): adopt it
    const home = this.diskPath.get(fid) ?? effectivePaths(this.manifest)[fid];
    if (home && home !== rel) {
      if (parseMd(this.read(home) ?? '').props.id === fid) return this.create(rel, content); // copy: original still there
      e.set('path', rel); // rename/move outside the app
      this.manifest.commit({ message: `rename ${home} -> ${rel}` });
      const st = this.fileState.get(home);
      this.fileState.delete(home);
      if (st) this.fileState.set(rel, st);
      this.log({ type: 'rename', id: fid, from: home, to: rel });
    }
    if (e.get('deleted')) { e.set('deleted', false); this.manifest.commit({ message: `file reappeared: ${rel}` }); }
    this.diskPath.set(fid, rel);
    this.importFile(fid, rel, content);
  }

  /**
   * Seed a doc from a file. The only place a doc is created from Markdown.
   * A brand-new id is unique, so a normal seed is safe. An adopted id (file already had one, e.g. from a
   * git clone) may be adopted on another device too; then the seed is deterministic: peer id from
   * hash(id + content), no timestamp, fixed message. Identical files give identical ops, which Loro
   * dedupes, instead of a doubled body. Different content still gives two seeds (see README).
   */
  create(rel, content, id = newId(), adopted = false) {
    const doc = this.client.doc(id);
    if (adopted && doc.oplogVersion().length() === 0) {
      doc.setPeerId(BigInt('0x' + sha(id + '\n' + normalize(content))) >> 1n);
      applyMarkdown(doc, content, { id });
      doc.commit({ message: 'seed', timestamp: 0 });
      doc.setPeerId(BigInt.asUintN(63, BigInt(Math.floor(Math.random() * 2 ** 53)) << 10n)); // back to a fresh peer for later edits
    } else {
      applyMarkdown(doc, content, { id });
      doc.commit({ message: `create ${rel}`, timestamp: Math.floor(Date.now() / 1000) });
    }
    addFile(this.manifest, id, rel);
    this.manifest.commit({ message: `add ${rel}` });
    this.diskPath.set(id, rel);
    this.log({ type: 'create', id, path: rel });
    this.reconcile(); // may land at "name (2).md"; writes the id into the file
  }

  importFile(id, rel, content) {
    const doc = this.client.doc(id);
    const st = this.fileState.get(rel);
    const base = this.likelyBase(id, content) ?? (st?.id === id ? st.frontiers : undefined);
    const { bytes, frontiers } = importExternal(doc, content, base, `external edit: ${rel}`);
    if (bytes) this.client.pushUpdate(id, bytes);
    this.fileState.set(rel, { id, hash: sha(content), frontiers });
    this.remember(id, content, frontiers);
    this.log({ type: 'import', id, path: rel, changed: !!bytes });
    if (projectMd(doc) !== normalize(content)) this.write(id, rel); // merged result differs from what is on disk
  }

  markDeleted(id, rel) {
    const e = entry(this.manifest, id);
    if (!e || e.get('deleted')) return;
    e.set('deleted', true);
    e.set('deletedAtVersion', Object.fromEntries(this.client.doc(id).oplogVersion().toJSON()));
    this.manifest.commit({ message: `delete ${rel}` });
    this.diskPath.delete(id);
    this.log({ type: 'delete', id, path: rel });
  }

  project(id) {
    const want = effectivePaths(this.manifest)[id];
    if (!want || this.diskPath.get(id) !== want) return this.reconcile();
    this.write(id, want);
  }

  write(id, rel) {
    const doc = this.client.doc(id);
    const md = projectMd(doc);
    const cur = this.read(rel);
    const st = this.fileState.get(rel);
    if (cur !== null && (!st || sha(cur) !== st.hash) && parseMd(cur).props.id === id) {
      return this.importFile(id, rel, cur); // disk changed and we have not imported it yet: merge first
    }
    if (cur !== null && normalize(cur) === md) { this.fileState.set(rel, { id, hash: sha(cur), frontiers: doc.frontiers() }); return; }
    fs.mkdirSync(path.dirname(this.abs(rel)), { recursive: true });
    fs.writeFileSync(this.abs(rel), md);
    this.fileState.set(rel, { id, hash: sha(md), frontiers: doc.frontiers() });
    this.remember(id, md, doc.frontiers());
    this.diskPath.set(id, rel);
    this.writes++;
    this.log({ type: 'write', id, path: rel });
  }

  /** Make the folder match the manifest: apply remote deletes, moves (incl. collision renames), writes. */
  reconcile() {
    const eff = effectivePaths(this.manifest);
    for (const [id, rel] of [...this.diskPath]) {
      if (eff[id]) continue;
      if (parseMd(this.read(rel) ?? '').props.id === id) { this.selfRemoved.add(rel); fs.rmSync(this.abs(rel), { force: true }); }
      this.diskPath.delete(id);
      this.fileState.delete(rel);
      this.log({ type: 'remote-delete', id, path: rel });
    }
    const moves = [...this.diskPath].filter(([id, rel]) => eff[id] !== rel);
    for (const [id, rel] of moves) { // two phases through hidden temp names, so swaps work
      if (fs.existsSync(this.abs(rel))) { this.selfRemoved.add(rel); fs.renameSync(this.abs(rel), this.abs(`.move-${id}.md`)); }
    }
    for (const [id, rel] of moves) {
      const tmp = this.abs(`.move-${id}.md`);
      const st = this.fileState.get(rel);
      this.fileState.delete(rel);
      if (fs.existsSync(tmp)) { fs.mkdirSync(path.dirname(this.abs(eff[id])), { recursive: true }); fs.renameSync(tmp, this.abs(eff[id])); if (st) this.fileState.set(eff[id], st); }
      this.diskPath.set(id, eff[id]);
      this.log({ type: 'move', id, from: rel, to: eff[id] });
    }
    setTimeout(() => this.selfRemoved.clear(), 1000);
    for (const [id, rel] of Object.entries(eff)) {
      if (!this.diskPath.has(id) && entry(this.manifest, id)?.get('restoredAfterDelete')) this.log({ type: 'restored', id, path: rel });
      this.write(id, rel);
    }
  }

  /** Files that came back because someone edited them while another device deleted them. */
  notices() {
    return Object.entries(this.manifest.getMap('files').toJSON()).filter(([, e]) => e.restoredAfterDelete).map(([id, e]) => ({ id, path: e.path, ...e.restoredAfterDelete }));
  }
}

if (process.argv[1] && import.meta.filename === path.resolve(process.argv[1])) {
  const [dir = './vault', url = 'ws://localhost:18788/ws/default', name = 'bridge'] = process.argv.slice(2);
  new Bridge({ dir, url, name, token: process.env.TOKEN ?? 'dev-token' }).start();
}
