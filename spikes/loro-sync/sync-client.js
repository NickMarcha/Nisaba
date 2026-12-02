// Sync client used by the browser editor, the vault bridge and the tests.
// Holds one LoroDoc per file plus the manifest; talks to server.js over one WebSocket.
//
// Handshake (one round trip each way, whatever the vault size):
//   C->S hello  {token, name, subscribe, docs[]}  blobs: version vector per doc the client has
//   S->C sync   {updates[], need[]}               blobs: missing updates, then server VVs for docs the server lacks
//   C->S push   {updates[]}                        blobs: what the server asked for
//   S->C ready
// Afterwards: `update` (both ways) and `eph` (presence, relayed, not stored).
import { LoroDoc, VersionVector, EphemeralStore } from 'loro-crdt';
import { encode, decode, MANIFEST } from './proto.js';

export class SyncClient {
  constructor({ url, token, name, subscribe = 'all', storage = null }) {
    Object.assign(this, { url, token, name, subscribe, storage });
    this.docs = new Map();
    this.eph = new Map();
    this.handlers = {};
    this.online = false;
    this.stopped = true;
    this.stats = { msgsIn: 0, msgsOut: 0, bytesIn: 0, bytesOut: 0 };
  }

  on(evt, fn) { (this.handlers[evt] ??= []).push(fn); return this; }
  emit(evt, ...a) { for (const fn of this.handlers[evt] ?? []) fn(...a); }

  get manifest() { return this.doc(MANIFEST); }

  /** Get or create the local replica. Creating an empty replica is safe; seeding from Markdown is not. */
  doc(id) {
    let d = this.docs.get(id);
    if (d) return d;
    d = new LoroDoc();
    d.setRecordTimestamp(true);
    this.docs.set(id, d);
    d.subscribeLocalUpdates((bytes) => { this.send({ t: 'update', id }, [bytes]); this.persist(id); });
    return d;
  }

  ephemeral(id) {
    let e = this.eph.get(id);
    if (e) return e;
    e = new EphemeralStore(30000);
    e.subscribeLocalUpdates((bytes) => this.send({ t: 'eph', id }, [bytes]));
    this.eph.set(id, e);
    return e;
  }

  /** Send bytes that were imported rather than committed locally (see lib.importExternal). */
  pushUpdate(id, bytes) { this.send({ t: 'update', id }, [bytes]); this.persist(id); }

  persist(id) { this.storage?.save(id, this.docs.get(id)); }

  async load(ids) {
    if (!this.storage) return;
    for (const id of ids ?? (await this.storage.keys())) {
      const snap = await this.storage.get(id);
      if (snap) this.doc(id).import(snap);
    }
  }

  send(header, blobs) {
    if (!this.ws || this.ws.readyState !== 1) return false;
    const msg = encode(header, blobs);
    this.stats.msgsOut++; this.stats.bytesOut += msg.length;
    this.ws.send(msg);
    return true;
  }

  connect() {
    this.stopped = false;
    const ws = (this.ws = new WebSocket(this.url));
    ws.binaryType = 'arraybuffer';
    ws.onopen = () => {
      const ids = this.subscribe === 'all' ? [...this.docs.keys()] : this.subscribe.filter((id) => this.docs.has(id));
      this.helloAt = Date.now();
      this.send({ t: 'hello', token: this.token, name: this.name, subscribe: this.subscribe, docs: ids },
        ids.map((id) => this.docs.get(id).oplogVersion().encode()));
    };
    ws.onmessage = (ev) => {
      const size = ev.data.byteLength;
      this.stats.msgsIn++; this.stats.bytesIn += size;
      this.handle(decode(ev.data));
    };
    ws.onclose = (ev) => {
      if (this.ws !== ws) return;
      const was = this.online;
      this.online = false;
      if (was) this.emit('offline');
      if (ev.code === 4001) { this.stopped = true; this.emit('error', 'auth'); return; }
      if (!this.stopped) this.retry = setTimeout(() => this.connect(), 300);
    };
    ws.onerror = () => {};
  }

  disconnect() {
    this.stopped = true;
    clearTimeout(this.retry);
    this.ws?.close();
    this.ws = null;
    if (this.online) { this.online = false; this.emit('offline'); }
  }

  handle({ header: h, blobs }) {
    if (h.t === 'sync') {
      h.updates.forEach((id, i) => { this.doc(id).import(blobs[i]); this.persist(id); });
      const off = h.updates.length;
      const ids = [], out = [];
      h.need.forEach((id, i) => {
        const doc = this.docs.get(id);
        if (!doc) return;
        ids.push(id);
        out.push(doc.export({ mode: 'update', from: VersionVector.decode(blobs[off + i]) }));
      });
      this.send({ t: 'push', updates: ids }, out);
      for (const id of h.updates) this.emit('remote', id);
    } else if (h.t === 'ready') {
      this.online = true;
      this.lastHandshakeMs = Date.now() - this.helloAt;
      this.emit('ready');
    } else if (h.t === 'update') {
      this.doc(h.id).import(blobs[0]);
      this.persist(h.id);
      this.emit('remote', h.id);
    } else if (h.t === 'eph') {
      this.ephemeral(h.id).apply(blobs[0]);
    } else if (h.t === 'error') {
      this.emit('error', h.msg);
    }
  }
}
