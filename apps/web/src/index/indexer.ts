// Keeps the index in step with the docs this client holds.
//
// At start it compares the stored index with the manifest and the stored
// docs: records whose file is gone are dropped, renames are applied, and docs
// whose stored state changed since they were indexed (by a fingerprint of
// their stored blobs) are indexed again. After that, every local change,
// every remote update and every manifest change marks docs to reindex, in
// small batches.
import { MANIFEST_ID } from '../sync/protocol.ts';
import { BODY, readProps } from '../sync/docmodel.ts';
import type { SyncClient } from '../sync/client.ts';
import type { Vault } from '../sync/vault.ts';
import type { IndexClient } from './client.ts';
import type { OpenResult, Upsert } from './types.ts';

const BATCH = 250;
const DELAY_MS = 40;

export type IndexState = 'opening' | 'building' | 'ready' | 'failed';

export class Indexer {
  readonly index: IndexClient;
  state: IndexState = 'opening';
  info: OpenResult | null = null;
  error: string | null = null;
  /** Timings for the tests and dev tools: the first full pass, and every write so far. */
  stats = { startMs: 0, openMs: 0, indexed: 0, applies: 0, workerMs: 0 };
  readonly ready: Promise<void>;

  private client: SyncClient;
  private vault: Vault;
  /** Path of each record as the index has it. */
  private known = new Map<string, string>();
  private marked = new Set<string>();
  /** Marked ids handed to the work queue and not indexed yet. */
  private queued = new Set<string>();
  private timer: ReturnType<typeof setTimeout> | null = null;
  private work: Promise<void> = Promise.resolve();
  private offs: (() => void)[] = [];
  private listeners = new Set<() => void>();
  private closed = false;

  constructor(client: SyncClient, vault: Vault, index: IndexClient, opts: { name: string; persist: boolean }) {
    this.client = client;
    this.vault = vault;
    this.index = index;
    this.ready = this.start(opts).catch((e) => {
      this.error = e instanceof Error ? e.message : String(e);
      this.setState('failed');
    });
  }

  onState(fn: () => void) {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  private setState(s: IndexState) {
    this.state = s;
    for (const fn of this.listeners) fn();
  }

  private async start(opts: { name: string; persist: boolean }) {
    const t0 = performance.now();
    this.info = await this.index.call('open', opts);
    this.stats.openMs = performance.now() - t0;
    this.setState('building');
    for (const s of await this.index.call('states', null)) this.known.set(s.id, s.path);
    const fps = new Map((await this.index.call('states', null)).map((s) => [s.id, s.fp]));
    // Changes from now on are queued; they run after the first pass.
    this.offs.push(
      this.client.onRemote((id) => id !== MANIFEST_ID && this.mark(id)),
      this.client.onLocalChange((id) => id !== MANIFEST_ID && this.mark(id)),
      this.vault.onFilesChange(() => this.enqueue(() => this.syncPaths())),
    );
    await this.enqueue(async () => {
      const live = this.livePaths();
      await this.syncPaths(live, false);
      const ids = [...live.keys()];
      for (let i = 0; i < ids.length; i += BATCH) {
        if (this.closed) return;
        const chunk = ids.slice(i, i + BATCH);
        const stored = await this.client.storedFingerprints(chunk);
        const stale = chunk.filter((id) => {
          const fp = stored.get(id);
          if (fp === undefined) return this.client.docs.has(id); // not stored: only a loaded doc has anything
          return fp === '' || fps.get(id) !== fp || !this.known.has(id);
        });
        await this.reindex(stale, stored);
      }
    });
    this.stats.startMs = performance.now() - t0;
    if (!this.closed) this.setState('ready');
  }

  private livePaths(): Map<string, string> {
    return new Map(this.vault.files().map((f) => [f.id, f.path]));
  }

  private enqueue(fn: () => Promise<void> | void): Promise<void> {
    this.work = this.work.then(fn).catch((e) => {
      this.error = e instanceof Error ? e.message : String(e);
      console.warn('index update failed', e);
    });
    return this.work;
  }

  private mark(id: string) {
    this.marked.add(id);
    if (this.timer || this.closed) return;
    this.timer = setTimeout(() => {
      this.timer = null;
      const ids = [...this.marked];
      this.marked.clear();
      for (const id of ids) this.queued.add(id);
      void this.enqueue(async () => {
        try {
          for (let i = 0; i < ids.length; i += BATCH) await this.reindex(ids.slice(i, i + BATCH));
        } finally {
          for (const id of ids) this.queued.delete(id);
        }
      });
    }, DELAY_MS);
  }

  /** Apply deletes and renames from the manifest; new files get indexed. */
  private async syncPaths(live = this.livePaths(), markNew = true) {
    const deletes = [...this.known.keys()].filter((id) => !live.has(id));
    const renames: { id: string; path: string }[] = [];
    for (const [id, path] of live) {
      const had = this.known.get(id);
      if (had === undefined) {
        // Each manifest change lists every file not indexed yet; mark each once.
        if (markNew && !this.marked.has(id) && !this.queued.has(id)) this.mark(id);
      } else if (had !== path) renames.push({ id, path });
    }
    if (!deletes.length && !renames.length) return;
    await this.index.call('apply', { upserts: [], deletes, renames });
    for (const id of deletes) this.known.delete(id);
    for (const r of renames) this.known.set(r.id, r.path);
  }

  private async reindex(ids: string[], fps?: Map<string, string>) {
    if (!ids.length || this.closed) return;
    const live = this.livePaths();
    const want = ids.filter((id) => live.has(id));
    const gone = ids.filter((id) => !live.has(id) && this.known.has(id));
    const docs = await this.client.peekDocs(want);
    const upserts: Upsert[] = [];
    try {
      for (const [id, { doc }] of docs) {
        // A doc this client has not received yet: wait for it.
        if (doc.oplogVersion().length() === 0) continue;
        upserts.push({ id, path: live.get(id)!, props: readProps(doc), body: doc.getText(BODY).toString(), fp: fps?.get(id) ?? '' });
      }
    } finally {
      for (const { doc, temp } of docs.values()) if (temp) doc.free();
    }
    if (!upserts.length && !gone.length) return;
    const { ms } = await this.index.call('apply', { upserts, deletes: gone, renames: [] });
    this.stats.workerMs += ms;
    this.stats.applies++;
    for (const u of upserts) this.known.set(u.id, u.path);
    for (const id of gone) this.known.delete(id);
    this.stats.indexed += upserts.length;
  }

  /** Resolves once everything marked so far is in the index. */
  async settled(): Promise<void> {
    await this.ready;
    while (this.timer || this.marked.size) {
      await new Promise((r) => setTimeout(r, DELAY_MS));
    }
    await this.work;
  }

  async close() {
    this.closed = true;
    if (this.timer) clearTimeout(this.timer);
    this.offs.forEach((off) => off());
    this.listeners.clear();
    await this.work.catch(() => {});
    await this.index.close();
  }
}
