// Browser sync client for nisaba-server (protocol in crates/nisaba-server/PROTOCOL.md).
//
// It keeps one LoroDoc per file plus the manifest, stores them through a
// `Storage` (IndexedDB in the browser) and talks to the server over one
// WebSocket. It also runs in Node for the tests, with MemoryStorage.
//
// Docs are loaded into memory only when something opens them. Updates for docs
// that are not loaded are appended to storage as they are. The manifest and
// every doc with unacked local changes are loaded at start.
//
// Offline and reconnect: the client keeps `lastSeq`, the highest server seq it
// has seen, and `dirty`, the docs whose local changes the server has not acked.
// Both are stored with the docs. On connect it sends `hello {last_seq, dirty}`
// with a version vector per dirty doc, applies the `sync` reply and pushes what
// the server asks for. Local edits made before the handshake finished are sent
// right after it.
//
// A read-only client (a second tab, see tabs.ts) loads what is stored, receives
// live updates, and never writes storage or sends changes.
import { EphemeralStore, LoroDoc, VersionVector } from 'loro-crdt';
import { CLOSE, MANIFEST_ID, decode, encode, type Header } from './protocol.ts';
import type { DocWrite, Storage } from './store.ts';
import { registerPeer, type PeerInfo } from './manifest.ts';

export type Status =
  | 'offline' // not connected, will retry or waits for the network
  | 'connecting'
  | 'online' // handshake done, live
  | 'unauthorized' // the server refused the token
  | 'failed'; // the server refused the client for good (version, workspace)

export interface ClientOptions {
  /** WebSocket URL of `/sync`, without the token. */
  url: string;
  token: string | null;
  workspace: string;
  storage: Storage;
  readOnly?: boolean;
  /** Called after a connection failed before opening. Return false if the token is wrong. */
  checkToken?: () => Promise<boolean | null>;
  /** Wait this long before writing to storage, to batch keystrokes. */
  flushDelayMs?: number;
  log?: (msg: string, data?: unknown) => void;
  /** Who edits in this session, recorded in the manifest on the first local change. */
  author?: () => Omit<PeerInfo, 'since'>;
}

/** A random Loro peer id, as a decimal string. Loro reserves the largest value. */
export function newPeerId(): `${number}` {
  const [n] = crypto.getRandomValues(new BigUint64Array(1));
  return String(n >> 1n) as `${number}`;
}

type Listener = () => void;

/** Compact a loaded doc's stored blobs into one snapshot once there are this many. */
const COMPACT_AFTER = 100;
const RETRY_MIN_MS = 500;
const RETRY_MAX_MS = 30_000;

/** FNV-1a over the blobs, with their count and total length. */
function fingerprint(blobs: Uint8Array[]): string {
  let h = 0x811c9dc5;
  let total = 0;
  for (const b of blobs) {
    total += b.length;
    for (let i = 0; i < b.length; i++) h = Math.imul(h ^ b[i], 0x01000193);
  }
  return `${blobs.length}.${total}.${(h >>> 0).toString(36)}`;
}

export class SyncClient {
  readonly docs = new Map<string, LoroDoc>();
  readonly readOnly: boolean;
  /**
   * The Loro peer id of every doc in this session, so one entry in the
   * manifest's `peers` says who made its changes. A new one each session:
   * a peer id must never be used by two doc instances at once.
   */
  readonly peer = newPeerId();
  private registered = false;
  status: Status = 'offline';
  /** Why the server refused us, for `failed` and `unauthorized`. */
  statusDetail = '';
  lastSeq = 0;
  stats = { msgsIn: 0, msgsOut: 0, bytesIn: 0, bytesOut: 0, handshakes: 0, inByType: {} as Record<string, number> };

  private opts: ClientOptions;
  private storage: Storage;
  private loading = new Map<string, Promise<LoroDoc>>();
  private loadBuffer = new Map<string, Uint8Array[]>();
  /** Blobs to append to storage on the next flush. */
  private appendQueue = new Map<string, Uint8Array[]>();
  /** Loaded docs to store as one snapshot on the next flush. */
  private compactQueue = new Set<string>();
  /** Docs whose stored blobs to drop on the next flush (before any appends queued for them). */
  private clearQueue = new Set<string>();
  /** Number of blobs stored per doc, to know when to compact. */
  private storedCount = new Map<string, number>();
  private dirty = new Set<string>();
  /** Docs to fetch again in full (after a conflict copy). */
  private refetch = new Set<string>();
  /** Count of local changes per doc, to tell whether an ack covers the latest one. */
  private gen = new Map<string, number>();
  private inflight = new Map<number, { id: string; gen: number }>();
  private pushGens = new Map<string, number>();
  private nextRef = 1;
  /** State of the handshake in progress: per loaded doc, its change count and version at `hello`. */
  private hello: { gens: Map<string, number>; base: Map<string, VersionVector>; dirty: Set<string> } | null = null;
  private ws: WebSocket | null = null;
  private opened = false;
  private ready = false;
  private wanted = false;
  private retryMs = RETRY_MIN_MS;
  private retryTimer: ReturnType<typeof setTimeout> | null = null;
  private flushTimer: ReturnType<typeof setTimeout> | null = null;
  private flushing: Promise<void> = Promise.resolve();
  private ephemerals = new Map<string, EphemeralStore>();
  private listeners = { status: new Set<Listener>(), pending: new Set<Listener>(), remote: new Set<(id: string) => void>(), local: new Set<(id: string) => void>(), replaced: new Set<(from: string, to: string) => void>(), merged: new Set<(id: string, mine: VersionVector, theirs: VersionVector) => void>() };
  private closed = false;

  constructor(opts: ClientOptions) {
    this.opts = opts;
    this.storage = opts.storage;
    this.readOnly = !!opts.readOnly;
  }

  get manifest(): LoroDoc {
    const m = this.docs.get(MANIFEST_ID);
    if (!m) throw new Error('call start() first');
    return m;
  }

  /** Docs with local changes the server has not acked. */
  get pending(): number {
    return this.dirty.size;
  }

  onStatus(fn: Listener) {
    this.listeners.status.add(fn);
    return () => this.listeners.status.delete(fn);
  }
  onPending(fn: Listener) {
    this.listeners.pending.add(fn);
    return () => this.listeners.pending.delete(fn);
  }
  /** A doc received changes from the server. */
  onRemote(fn: (id: string) => void) {
    this.listeners.remote.add(fn);
    return () => this.listeners.remote.delete(fn);
  }
  /**
   * A reconnect merged changes this client made offline (`mine`, its version
   * at the handshake) with changes the server had (`theirs`).
   */
  onMerged(fn: (id: string, mine: VersionVector, theirs: VersionVector) => void) {
    this.listeners.merged.add(fn);
    return () => this.listeners.merged.delete(fn);
  }
  /** A doc was changed here (typing, properties, create). */
  onLocalChange(fn: (id: string) => void) {
    this.listeners.local.add(fn);
    return () => this.listeners.local.delete(fn);
  }
  /** A local doc was replaced by a conflict copy with a new id. */
  onReplaced(fn: (from: string, to: string) => void) {
    this.listeners.replaced.add(fn);
    return () => this.listeners.replaced.delete(fn);
  }

  private log(msg: string, data?: unknown) {
    this.opts.log?.(msg, data);
  }

  private setStatus(s: Status, detail = '') {
    if (this.status === s && this.statusDetail === detail) return;
    this.status = s;
    this.statusDetail = detail;
    for (const fn of this.listeners.status) fn();
  }

  private pendingChanged() {
    for (const fn of this.listeners.pending) fn();
  }

  /** Load the stored state: meta, the manifest, and every doc with unsent changes. */
  async start(): Promise<void> {
    const meta = await this.storage.readMeta();
    this.lastSeq = meta?.lastSeq ?? 0;
    if (!this.readOnly) for (const id of meta?.dirty ?? []) this.dirty.add(id);
    await this.getDoc(MANIFEST_ID);
    for (const id of [...this.dirty]) await this.getDoc(id);
  }

  // ---------- docs ----------

  private makeDoc(id: string): LoroDoc {
    const doc = new LoroDoc();
    doc.setPeerId(this.peer);
    doc.setRecordTimestamp(true);
    doc.subscribeLocalUpdates((bytes) => this.onLocal(id, bytes));
    return doc;
  }

  /** The doc for `id`, loaded from storage if needed. A doc nobody has synced yet is empty. */
  getDoc(id: string): Promise<LoroDoc> {
    const have = this.docs.get(id);
    if (have) return Promise.resolve(have);
    const busy = this.loading.get(id);
    if (busy) return busy;
    const queued = [...(this.appendQueue.get(id) ?? [])];
    this.loadBuffer.set(id, []);
    const p = (async () => {
      const dropped = this.clearQueue.has(id);
      const stored = dropped ? [] : ((await this.storage.readDoc(id)) ?? []);
      const doc = this.makeDoc(id);
      // Blobs that arrived while reading may also be stored by now; importing twice is harmless.
      const late = this.loadBuffer.get(id) ?? [];
      const blobs = [...stored, ...queued, ...late];
      if (blobs.length) doc.importBatch(blobs);
      this.docs.set(id, doc);
      this.loading.delete(id);
      this.loadBuffer.delete(id);
      this.storedCount.set(id, stored.length);
      if (this.readOnly) this.appendQueue.delete(id);
      if (!this.readOnly && (stored.length > 1 || queued.length || late.length)) {
        this.compactQueue.add(id);
        this.scheduleFlush();
      }
      if (this.hello) {
        this.hello.gens.set(id, this.gen.get(id) ?? 0);
        this.hello.base.set(id, doc.oplogVersion());
      }
      return doc;
    })();
    this.loading.set(id, p);
    return p;
  }

  /**
   * A cheap fingerprint of each doc's stored state (a hash of its stored
   * blobs), to tell whether it changed since it was last looked at without
   * importing it. Empty for docs that are loaded or have queued changes,
   * since storage is behind for those; absent for docs not stored.
   */
  async storedFingerprints(ids: string[]): Promise<Map<string, string>> {
    const out = new Map<string, string>();
    const stored = await this.storage.readDocs(ids);
    ids.forEach((id, i) => {
      const blobs = stored[i];
      if (this.docs.has(id) || this.appendQueue.has(id) || this.loadBuffer.has(id) || this.clearQueue.has(id)) out.set(id, '');
      else if (blobs?.length) out.set(id, fingerprint(blobs));
    });
    return out;
  }

  /**
   * The current state of each doc in `ids`, without keeping it loaded: a
   * loaded doc is returned as is, any other is built from storage plus
   * what is queued for it, and `temp` says the caller should free it. Docs
   * this client has nothing for are left out.
   */
  async peekDocs(ids: string[]): Promise<Map<string, { doc: LoroDoc; temp: boolean }>> {
    const out = new Map<string, { doc: LoroDoc; temp: boolean }>();
    const read = ids.filter((id) => !this.docs.has(id));
    const queued = new Map(read.map((id) => [id, [...(this.appendQueue.get(id) ?? []), ...(this.loadBuffer.get(id) ?? [])]]));
    const pos = new Map(read.map((id, i) => [id, i]));
    const stored = read.length ? await this.storage.readDocs(read.map((id) => (this.clearQueue.has(id) ? '' : id))) : [];
    for (const id of ids) {
      const live = this.docs.get(id);
      if (live) {
        out.set(id, { doc: live, temp: false });
        continue;
      }
      const blobs = [...(stored[pos.get(id)!] ?? []), ...(queued.get(id) ?? [])];
      if (!blobs.length) continue;
      const doc = new LoroDoc();
      try {
        doc.importBatch(blobs);
      } catch (e) {
        this.log('cannot read stored doc', { id, error: String(e) });
        doc.free();
        continue;
      }
      out.set(id, { doc, temp: true });
    }
    return out;
  }

  /** A new doc for a new id. Only for ids this client just made. */
  createDoc(id: string): LoroDoc {
    if (this.docs.has(id) || this.loading.has(id)) throw new Error(`doc ${id} exists`);
    const doc = this.makeDoc(id);
    this.docs.set(id, doc);
    if (this.hello) {
      this.hello.gens.set(id, 0);
      this.hello.base.set(id, doc.oplogVersion());
    }
    return doc;
  }

  /** Presence for one doc. Local changes are sent to the server, remote ones applied. */
  ephemeral(id: string): EphemeralStore {
    let e = this.ephemerals.get(id);
    if (e) return e;
    e = new EphemeralStore(30_000);
    e.subscribeLocalUpdates((bytes) => {
      if (!this.readOnly && this.ready) this.send({ t: 'eph', id }, [bytes]);
    });
    this.ephemerals.set(id, e);
    return e;
  }

  private onLocal(id: string, bytes: Uint8Array) {
    if (this.readOnly) {
      this.log('local change in a read-only client, not sent', { id });
      return;
    }
    const g = (this.gen.get(id) ?? 0) + 1;
    this.gen.set(id, g);
    const wasDirty = this.dirty.has(id);
    this.dirty.add(id);
    this.queueAppend(id, bytes);
    if (this.ready) this.sendUpdate(id, bytes, g);
    if (!wasDirty) this.pendingChanged();
    for (const fn of this.listeners.local) fn(id);
    this.register();
  }

  /** Record this session in the manifest's `peers`, once, after its first change. */
  private register() {
    if (this.registered || !this.opts.author) return;
    const manifest = this.docs.get(MANIFEST_ID);
    if (!manifest) return;
    this.registered = true;
    const info: PeerInfo = { ...this.opts.author(), since: Date.now() };
    // Not inside the commit that called us.
    queueMicrotask(() => {
      registerPeer(manifest, this.peer, info);
      manifest.commit({ origin: 'nisaba:peer', message: 'register peer' });
    });
  }

  private sendUpdate(id: string, bytes: Uint8Array, gen: number) {
    const ref = this.nextRef++;
    this.inflight.set(ref, { id, gen });
    this.send({ t: 'update', id, ref }, [bytes]);
  }

  /** Apply a blob from the server to a loaded doc, or queue it for storage. */
  private ingest(id: string, blob: Uint8Array) {
    const doc = this.docs.get(id);
    if (doc) {
      doc.import(blob);
    } else {
      this.loadBuffer.get(id)?.push(blob);
    }
    this.queueAppend(id, blob);
  }

  private queueAppend(id: string, blob: Uint8Array) {
    if (this.readOnly) {
      // A follower never writes, but a doc it opens later still needs what arrived meanwhile.
      if (!this.docs.has(id)) (this.appendQueue.get(id) ?? this.appendQueue.set(id, []).get(id)!).push(blob);
      return;
    }
    (this.appendQueue.get(id) ?? this.appendQueue.set(id, []).get(id)!).push(blob);
    this.scheduleFlush();
  }

  // ---------- storage ----------

  private scheduleFlush() {
    if (this.readOnly || this.closed || this.flushTimer) return;
    this.flushTimer = setTimeout(() => {
      this.flushTimer = null;
      void this.flush();
    }, this.opts.flushDelayMs ?? 100);
  }

  /** Write queued changes now. The transaction starts before this returns. */
  flush(): Promise<void> {
    if (this.readOnly || this.closed) return Promise.resolve();
    if (this.flushTimer) {
      clearTimeout(this.flushTimer);
      this.flushTimer = null;
    }
    const writes = new Map<string, DocWrite>();
    const compacted: string[] = [];
    for (const id of this.clearQueue) writes.set(id, { replace: [], append: this.appendQueue.get(id) ?? [] });
    for (const id of this.compactQueue) {
      const doc = this.docs.get(id);
      if (!doc || writes.has(id)) continue;
      writes.set(id, { replace: [doc.export({ mode: 'snapshot' })] });
      compacted.push(id);
    }
    const appended = new Map<string, Uint8Array[]>();
    for (const [id, blobs] of this.appendQueue) {
      if (writes.has(id)) continue;
      writes.set(id, { append: blobs });
      appended.set(id, blobs);
    }
    const cleared = [...this.clearQueue];
    this.clearQueue.clear();
    this.compactQueue.clear();
    this.appendQueue.clear();
    const meta = { lastSeq: this.lastSeq, dirty: [...this.dirty] };
    let write: Promise<void>;
    try {
      write = this.storage.write(writes, meta);
    } catch (e) {
      write = Promise.reject(e);
    }
    const done = write.then(
      () => {
        for (const id of compacted) this.storedCount.set(id, 1);
        for (const [id, blobs] of appended) {
          const n = (this.storedCount.get(id) ?? 0) + blobs.length;
          this.storedCount.set(id, n);
          if (n > COMPACT_AFTER && this.docs.has(id)) {
            this.compactQueue.add(id);
            this.scheduleFlush();
          }
        }
      },
      (e) => {
        // Put everything back for the next try. A failed write is only possible
        // when the disk is full or the database was deleted under us.
        this.log('storage write failed', String(e));
        for (const id of compacted) this.compactQueue.add(id);
        for (const id of cleared) this.clearQueue.add(id);
        for (const [id, blobs] of appended) this.appendQueue.set(id, [...blobs, ...(this.appendQueue.get(id) ?? [])]);
        setTimeout(() => this.scheduleFlush(), 1000);
      },
    );
    this.flushing = done;
    return done;
  }

  // ---------- connection ----------

  /** Connect, and keep reconnecting with backoff until `disconnect()`. */
  connect() {
    if (this.closed) return;
    this.wanted = true;
    if (this.ws || this.status === 'failed') return;
    if (this.retryTimer) {
      clearTimeout(this.retryTimer);
      this.retryTimer = null;
    }
    this.open();
  }

  /** Close the socket and stop reconnecting (for example when the browser goes offline). */
  disconnect() {
    this.wanted = false;
    if (this.retryTimer) {
      clearTimeout(this.retryTimer);
      this.retryTimer = null;
    }
    const ws = this.ws;
    this.dropSocket();
    ws?.close(1000);
    if (this.status !== 'failed' && this.status !== 'unauthorized') this.setStatus('offline');
  }

  /** Stop for good: flush, close, drop listeners. */
  async close() {
    if (this.closed) return;
    this.disconnect();
    await this.flushing.catch(() => {});
    await this.flush().catch(() => {});
    // Nothing writes after this, so the caller can close the storage.
    this.closed = true;
    if (this.flushTimer) {
      clearTimeout(this.flushTimer);
      this.flushTimer = null;
    }
    this.listeners.status.clear();
    this.listeners.pending.clear();
    this.listeners.remote.clear();
    this.listeners.local.clear();
    this.listeners.replaced.clear();
  }

  private open() {
    const token = this.opts.token;
    const url = token ? `${this.opts.url}?token=${encodeURIComponent(token)}` : this.opts.url;
    this.setStatus('connecting');
    let ws: WebSocket;
    try {
      ws = new WebSocket(url);
    } catch (e) {
      this.log('cannot open socket', String(e));
      this.scheduleRetry();
      return;
    }
    ws.binaryType = 'arraybuffer';
    this.ws = ws;
    this.opened = false;
    ws.onopen = () => {
      if (this.ws !== ws) return;
      this.opened = true;
      this.sendHello();
    };
    ws.onmessage = (ev) => {
      if (this.ws !== ws) return;
      const data = ev.data as ArrayBuffer;
      this.stats.msgsIn++;
      this.stats.bytesIn += data.byteLength;
      try {
        const { header, blobs } = decode(data);
        this.handle(header, blobs);
      } catch (e) {
        this.log('bad message from server', String(e));
        this.reconnect();
      }
    };
    ws.onclose = (ev) => {
      if (this.ws !== ws) return;
      const opened = this.opened;
      this.dropSocket();
      if (ev.code === CLOSE.VERSION_MISMATCH) {
        this.setStatus('failed', 'This page and the server speak different protocol versions. Reload the page.');
        return;
      }
      if (ev.code === CLOSE.UNKNOWN_WORKSPACE) {
        this.setStatus('failed', `The server has no workspace named "${this.opts.workspace}".`);
        return;
      }
      if (!this.wanted) {
        this.setStatus('offline');
        return;
      }
      if (!opened && this.opts.checkToken) {
        void this.opts.checkToken().then((ok) => {
          if (ok === false) {
            this.setStatus('unauthorized', 'The server refused the token.');
            this.scheduleRetry(RETRY_MAX_MS);
          } else {
            this.setStatus('offline');
            this.scheduleRetry();
          }
        });
        return;
      }
      this.setStatus('offline');
      this.scheduleRetry();
    };
    ws.onerror = () => {};
  }

  private dropSocket() {
    const ws = this.ws;
    if (ws) {
      ws.onopen = ws.onmessage = ws.onclose = null;
    }
    this.ws = null;
    this.opened = false;
    this.ready = false;
    this.hello = null;
    this.inflight.clear();
    this.pushGens.clear();
  }

  /** Drop the socket and connect again: used after errors that need a new handshake. */
  private reconnect() {
    const ws = this.ws;
    this.dropSocket();
    ws?.close(1000);
    this.setStatus('offline');
    if (this.wanted) this.scheduleRetry(0);
  }

  private scheduleRetry(min?: number) {
    if (!this.wanted || this.closed || this.retryTimer) return;
    const base = min ?? this.retryMs;
    // Each wait is between half and all of the current backoff.
    const wait = min === 0 ? 0 : base / 2 + Math.random() * (base / 2);
    if (min === undefined) this.retryMs = Math.min(this.retryMs * 2, RETRY_MAX_MS);
    this.retryTimer = setTimeout(() => {
      this.retryTimer = null;
      if (this.wanted && !this.ws) this.open();
    }, wait);
  }

  private send(header: Header, blobs: Uint8Array[] = []): boolean {
    const ws = this.ws;
    if (!ws || ws.readyState !== 1) return false;
    const msg = encode(header, blobs);
    this.stats.msgsOut++;
    this.stats.bytesOut += msg.length;
    ws.send(msg);
    return true;
  }

  private sendHello() {
    const ids = this.readOnly ? [] : [...new Set([...this.dirty, ...this.refetch])].filter((id) => this.docs.has(id) || this.refetch.has(id));
    const vvs = ids.map((id) =>
      this.refetch.has(id) || !this.docs.has(id) ? new VersionVector(null).encode() : this.docs.get(id)!.oplogVersion().encode(),
    );
    const gens = new Map<string, number>();
    const base = new Map<string, VersionVector>();
    for (const [id, doc] of this.docs) {
      gens.set(id, this.gen.get(id) ?? 0);
      base.set(id, doc.oplogVersion());
    }
    this.hello = { gens, base, dirty: new Set(ids) };
    this.send({ t: 'hello', workspace: this.opts.workspace, last_seq: this.lastSeq, dirty: ids }, vvs);
  }

  // ---------- messages ----------

  private handle(h: Header, blobs: Uint8Array[]) {
    const t = String(h.t);
    this.stats.inByType[t] = (this.stats.inByType[t] ?? 0) + 1;
    switch (h.t) {
      case 'sync':
        return this.onSync(h as Header & { seq: number; docs: string[]; need: string[] }, blobs);
      case 'pushed':
        return this.onPushed(h as Header & { acks: { id: string; seq: number | null; copy?: string; error?: string }[] });
      case 'ack':
        return this.onAck(h as Header & { id: string; ref?: number; seq: number | null; copy?: string });
      case 'update': {
        const id = h.id as string;
        this.ingest(id, blobs[0]);
        this.bumpSeq(h.seq as number);
        for (const fn of this.listeners.remote) fn(id);
        return;
      }
      case 'eph':
        this.ephemeral(h.id as string).apply(blobs[0]);
        return;
      case 'error':
        return this.onError(h as Header & { code: string; msg: string; id?: string; ref?: number });
      default:
        this.log('unknown message', h.t);
    }
  }

  private bumpSeq(seq: number | null | undefined) {
    if (typeof seq === 'number' && seq > this.lastSeq) {
      this.lastSeq = seq;
      this.scheduleFlush();
    }
  }

  private onSync(h: { seq: number; docs: string[]; need: string[] }, blobs: Uint8Array[]) {
    const hello = this.hello ?? { gens: new Map(), base: new Map(), dirty: new Set<string>() };
    h.docs.forEach((id, i) => this.ingest(id, blobs[i]));
    for (const id of h.docs) this.refetch.delete(id);
    // Everything up to sync.seq is now here; a seq lower than ours means the server was reset.
    this.lastSeq = h.seq;
    const need = new Set(h.need);
    const merged: [string, VersionVector, VersionVector][] = [];
    if (!this.readOnly) {
      const ids: string[] = [];
      const out: Uint8Array[] = [];
      h.need.forEach((id, j) => {
        const doc = this.docs.get(id);
        if (!doc) return;
        ids.push(id);
        const theirs = VersionVector.decode(blobs[h.docs.length + j]);
        out.push(doc.export({ mode: 'update', from: theirs }));
        const mine = hello.base.get(id);
        if (mine && h.docs.includes(id)) merged.push([id, mine, theirs]);
        this.pushGens.set(id, this.gen.get(id) ?? 0);
      });
      if (ids.length) this.send({ t: 'push', ids }, out);
      // Dirty docs the server did not ask for: it has everything we had at hello.
      for (const id of hello.dirty) {
        if (!need.has(id) && (this.gen.get(id) ?? 0) === (hello.gens.get(id) ?? 0)) this.dirty.delete(id);
      }
      // Local edits made during the handshake, in docs the push did not cover.
      for (const [id, g0] of hello.gens) {
        const g = this.gen.get(id) ?? 0;
        const doc = this.docs.get(id);
        if (need.has(id) || g === g0 || !doc) continue;
        this.sendUpdate(id, doc.export({ mode: 'update', from: hello.base.get(id) }), g);
      }
    }
    this.hello = null;
    this.ready = true;
    this.retryMs = RETRY_MIN_MS;
    this.stats.handshakes++;
    this.scheduleFlush();
    this.pendingChanged();
    this.setStatus('online');
    // Presence is not stored, so tell the others again where our cursors are.
    if (!this.readOnly) for (const [id, e] of this.ephemerals) this.send({ t: 'eph', id }, [e.encodeAll()]);
    for (const id of new Set(h.docs)) for (const fn of this.listeners.remote) fn(id);
    for (const [id, mine, theirs] of merged) for (const fn of this.listeners.merged) fn(id, mine, theirs);
  }

  private onPushed(h: { acks: { id: string; seq: number | null; copy?: string; error?: string }[] }) {
    for (const a of h.acks) {
      this.bumpSeq(a.seq);
      if (a.error) {
        this.log('push refused', a);
        continue;
      }
      if (a.copy) {
        this.becameCopy(a.id, a.copy);
        continue;
      }
      if (this.pushGens.get(a.id) === (this.gen.get(a.id) ?? 0)) this.dirty.delete(a.id);
      this.pushGens.delete(a.id);
    }
    this.scheduleFlush();
    this.pendingChanged();
  }

  private onAck(h: { id: string; ref?: number; seq: number | null; copy?: string }) {
    this.bumpSeq(h.seq);
    const sent = h.ref !== undefined ? this.inflight.get(h.ref) : undefined;
    if (h.ref !== undefined) this.inflight.delete(h.ref);
    if (h.copy) {
      this.becameCopy(h.id, h.copy);
      return;
    }
    if (sent && sent.gen === (this.gen.get(sent.id) ?? 0) && this.dirty.delete(sent.id)) {
      this.scheduleFlush();
      this.pendingChanged();
    }
  }

  private onError(h: { code: string; msg: string; id?: string; ref?: number }) {
    this.log(`server error ${h.code}`, h);
    if (h.ref !== undefined) this.inflight.delete(h.ref);
    switch (h.code) {
      case 'missing_deps':
      case 'storage':
        // The doc stays dirty; a new hello sends what the server lacks.
        this.reconnect();
        return;
      case 'conflict_copy':
        if (h.id) this.dropReplica(h.id);
        this.reconnect();
        return;
      default:
        // bad_message, version_mismatch and unknown_workspace come with a close frame.
        return;
    }
  }

  /**
   * The server stored our creation of `id` as a conflict copy `copy` (another
   * device created `id` first). Our replica becomes the copy, and the original
   * is fetched again in full.
   */
  private becameCopy(id: string, copy: string) {
    const doc = this.docs.get(id);
    if (!doc || this.docs.has(copy)) {
      this.dropReplica(id);
      this.reconnect();
      return;
    }
    // The copy gets a fresh doc made from our replica's state, under the new id.
    const fresh = this.makeDoc(copy);
    fresh.import(doc.export({ mode: 'snapshot' }));
    this.docs.set(copy, fresh);
    this.compactQueue.add(copy);
    this.dirty.delete(id);
    this.dropReplica(id);
    for (const fn of this.listeners.replaced) fn(id, copy);
    this.reconnect();
  }

  /** Forget our replica of `id` and fetch it again in full on the next handshake. */
  private dropReplica(id: string) {
    this.docs.delete(id);
    this.dirty.delete(id);
    this.gen.delete(id);
    this.appendQueue.delete(id);
    this.compactQueue.delete(id);
    this.storedCount.set(id, 0);
    this.refetch.add(id);
    if (!this.readOnly) {
      this.clearQueue.add(id);
      this.scheduleFlush();
    }
  }
}
