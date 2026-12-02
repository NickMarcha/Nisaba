// Wire format, shared by server, Node clients and the browser.
// One binary WebSocket frame = u32 header length | JSON header | blobs back to back.
// The header lists blob lengths, so Loro updates travel as raw bytes (no base64).
export const PROTOCOL_VERSION = 1;
export const MANIFEST = '_manifest'; // doc id of the vault manifest

const enc = new TextEncoder();
const dec = new TextDecoder();

export function encode(header, blobs = []) {
  const h = enc.encode(JSON.stringify({ v: PROTOCOL_VERSION, ...header, blobLens: blobs.map((b) => b.length) }));
  const out = new Uint8Array(4 + h.length + blobs.reduce((n, b) => n + b.length, 0));
  new DataView(out.buffer).setUint32(0, h.length);
  out.set(h, 4);
  let o = 4 + h.length;
  for (const b of blobs) { out.set(b, o); o += b.length; }
  return out;
}

export function decode(data) {
  const u8 = data instanceof Uint8Array ? data : new Uint8Array(data);
  const len = new DataView(u8.buffer, u8.byteOffset, u8.byteLength).getUint32(0);
  const header = JSON.parse(dec.decode(u8.subarray(4, 4 + len)));
  const blobs = [];
  let o = 4 + len;
  for (const n of header.blobLens ?? []) { blobs.push(u8.slice(o, o + n)); o += n; }
  return { header, blobs };
}
