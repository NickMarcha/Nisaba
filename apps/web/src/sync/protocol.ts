// Wire format of the sync protocol, version 1 (crates/nisaba-server/PROTOCOL.md).
// One binary WebSocket frame: u32 header length (big endian) | JSON header | blobs.
// The header carries `v`, `t` and `blob_lens`; blobs are raw Loro bytes.

export const PROTOCOL_VERSION = 1;
/** Doc id of the vault manifest. */
export const MANIFEST_ID = '_manifest';

export interface Header {
  t: string;
  [key: string]: unknown;
}

const enc = new TextEncoder();
const dec = new TextDecoder();

export function encode(header: Header, blobs: Uint8Array[] = []): Uint8Array {
  const h = enc.encode(
    JSON.stringify({ v: PROTOCOL_VERSION, ...header, blob_lens: blobs.map((b) => b.length) }),
  );
  const out = new Uint8Array(4 + h.length + blobs.reduce((n, b) => n + b.length, 0));
  new DataView(out.buffer).setUint32(0, h.length);
  out.set(h, 4);
  let o = 4 + h.length;
  for (const b of blobs) {
    out.set(b, o);
    o += b.length;
  }
  return out;
}

export function decode(data: ArrayBuffer | Uint8Array): { header: Header & { v?: number }; blobs: Uint8Array[] } {
  const u8 = data instanceof Uint8Array ? data : new Uint8Array(data);
  const len = new DataView(u8.buffer, u8.byteOffset, u8.byteLength).getUint32(0);
  const header = JSON.parse(dec.decode(u8.subarray(4, 4 + len)));
  const blobs: Uint8Array[] = [];
  let o = 4 + len;
  for (const n of (header.blob_lens ?? []) as number[]) {
    blobs.push(u8.slice(o, o + n));
    o += n;
  }
  return { header, blobs };
}

/** Close codes the server uses (PROTOCOL.md, "Errors and close codes"). */
export const CLOSE = {
  BAD_MESSAGE: 4000,
  VERSION_MISMATCH: 4002,
  UNKNOWN_WORKSPACE: 4004,
} as const;
