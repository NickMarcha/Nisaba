// JS interop smoke test: a loro-crdt client, as the browser will be, against
// the Rust server. Run by `cargo test --test js_interop -- --ignored`, which
// starts the server and a Rust client.
//
//   node interop.mjs <ws-url> <token> <path to the loro-crdt package>
//
// Steps: sync, check the Rust client's doc arrived, edit it, add a manifest
// entry, then wait for the Rust client's answer. Prints one JSON line.
import { createRequire } from 'node:module';

const [url, token, loroPath] = process.argv.slice(2);
const { LoroDoc, LoroMap, VersionVector } = createRequire(import.meta.url)(loroPath);

// Wire format: u32 header length (big endian) | JSON header | blobs.
const enc = new TextEncoder();
const dec = new TextDecoder();
function encode(header, blobs = []) {
  const h = enc.encode(JSON.stringify({ v: 1, ...header, blob_lens: blobs.map((b) => b.length) }));
  const out = new Uint8Array(4 + h.length + blobs.reduce((n, b) => n + b.length, 0));
  new DataView(out.buffer).setUint32(0, h.length);
  out.set(h, 4);
  let o = 4 + h.length;
  for (const b of blobs) { out.set(b, o); o += b.length; }
  return out;
}
function decode(data) {
  const u8 = new Uint8Array(data);
  const len = new DataView(u8.buffer, u8.byteOffset, u8.byteLength).getUint32(0);
  const header = JSON.parse(dec.decode(u8.subarray(4, 4 + len)));
  const blobs = [];
  let o = 4 + len;
  for (const n of header.blob_lens ?? []) { blobs.push(u8.slice(o, o + n)); o += n; }
  return { header, blobs };
}

const docs = new Map();
const doc = (id) => { if (!docs.has(id)) docs.set(id, new LoroDoc()); return docs.get(id); };
const fail = (msg) => { console.log(JSON.stringify({ ok: false, msg })); process.exit(1); };
setTimeout(() => fail('timed out'), 20000);

const ws = new WebSocket(`${url}?token=${encodeURIComponent(token)}`);
ws.binaryType = 'arraybuffer';
let lastSeq = 0;
let ref = 1;
const result = { ok: true };
let phase = 'sync';

function send(header, blobs) { ws.send(encode(header, blobs)); }
function edit(id, f) {
  const d = doc(id);
  const before = d.oplogVersion();
  f(d);
  d.commit();
  send({ t: 'update', id, ref: ref++ }, [d.export({ mode: 'update', from: before })]);
}

ws.onopen = () => send({ t: 'hello', workspace: 'main', last_seq: 0, dirty: [] });
ws.onclose = (ev) => { if (phase !== 'done') fail(`closed ${ev.code} ${ev.reason}`); };
ws.onmessage = (ev) => {
  const { header: h, blobs } = decode(ev.data);
  if (h.t === 'sync') {
    h.docs.forEach((id, i) => doc(id).import(blobs[i]));
    lastSeq = h.seq;
    result.fromRust = doc('shared').getText('body').toString();
    result.rustPath = doc('_manifest').getMap('files').get('shared')?.get('path');
    // Our own edit, and a manifest entry for a file created here.
    edit('shared', (d) => d.getText('body').insert(0, 'from js. '));
    edit('js-note', (d) => { d.getText('body').insert(0, 'written in node\n'); d.getMap('props').set('id', 'js-note'); });
    edit('_manifest', (d) => {
      const e = d.getMap('files').setContainer('js-note', new LoroMap());
      e.set('path', 'js-note.md');
      e.set('deleted', false);
    });
    phase = 'wait';
  } else if (h.t === 'ack') {
    if (h.seq == null) fail(`ack without seq for ${h.id}`);
    lastSeq = Math.max(lastSeq, h.seq);
    result.acks = (result.acks ?? 0) + 1;
  } else if (h.t === 'update') {
    doc(h.id).import(blobs[0]);
    lastSeq = Math.max(lastSeq, h.seq);
    const text = doc('shared').getText('body').toString();
    if (text.includes('rust again')) {
      result.final = text;
      result.vv = VersionVector.decode(doc('shared').oplogVersion().encode()).length();
      result.lastSeq = lastSeq;
      phase = 'done';
      console.log(JSON.stringify(result));
      ws.close();
      process.exit(0);
    }
  } else if (h.t === 'error') {
    fail(`server error: ${h.code}: ${h.msg}`);
  }
};
