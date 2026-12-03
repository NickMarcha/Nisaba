// The vault manifest (doc `_manifest`): root map `files`, id -> map with
// `path`, `deleted`, `deletedAtVersion`, and fields the server adds
// (`restoredAfterDelete`, `collision`, `conflictOf`, `reservedName`).
// Root map `peers`: Loro peer id -> who edits with it (PeerInfo), so
// history and notices can name people.
// See crates/nisaba-server/src/manifest.rs and PROTOCOL.md, "Manifest rules".
//
// A client creates an entry map only for files it creates, so that a rename on
// one device and a delete on another both apply.
import { LoroMap, type LoroDoc } from 'loro-crdt';

export const FILES = 'files';
export const PEERS = 'peers';

/** Who a peer id belongs to. A session of the app uses one peer id for every doc. */
export interface PeerInfo {
  /** The name the person set, as shown next to their cursor. */
  name: string;
  /** `web`, `desktop`, or `agent` for an MCP token (then `device` is "MCP" and `name` the token's name). */
  client: string;
  /** Browser and system, such as "Firefox on Windows". */
  device?: string;
  /** When the session first edited, in milliseconds since 1970. */
  since: number;
}

/** Record who edits with `peer`. Does not commit. */
export function registerPeer(manifest: LoroDoc, peer: string, info: PeerInfo): void {
  manifest.getMap(PEERS).set(peer, info as never);
}

/** Every registered peer. */
export function readPeers(manifest: LoroDoc): Record<string, PeerInfo> {
  const all = manifest.getMap(PEERS).toJSON() as Record<string, unknown>;
  const out: Record<string, PeerInfo> = {};
  for (const [peer, v] of Object.entries(all)) {
    if (v && typeof v === 'object' && typeof (v as PeerInfo).name === 'string') out[peer] = v as PeerInfo;
  }
  return out;
}

export interface FileEntry {
  id: string;
  path: string;
}

const filesMap = (manifest: LoroDoc) => manifest.getMap(FILES);

/** Live files (not deleted, with a path), sorted by path. */
export function liveFiles(manifest: LoroDoc): FileEntry[] {
  const all = filesMap(manifest).toJSON() as Record<string, Record<string, unknown> | null>;
  const out: FileEntry[] = [];
  for (const [id, e] of Object.entries(all)) {
    if (!e || typeof e !== 'object' || e.deleted === true || typeof e.path !== 'string') continue;
    out.push({ id, path: e.path });
  }
  return out.sort((a, b) => a.path.localeCompare(b.path));
}

export function entryOf(manifest: LoroDoc, id: string): LoroMap | undefined {
  const e = filesMap(manifest).get(id);
  return e instanceof LoroMap ? e : undefined;
}

/** Add an entry for a file this device created. Does not commit. */
export function addFile(manifest: LoroDoc, id: string, path: string): void {
  const e = filesMap(manifest).setContainer(id, new LoroMap());
  e.set('path', path);
  e.set('deleted', false);
}

/** Does not commit. */
export function renameFile(manifest: LoroDoc, id: string, path: string): void {
  const e = entryOf(manifest, id);
  if (!e) throw new Error(`no manifest entry for ${id}`);
  e.set('path', path);
}

/**
 * Mark a file deleted, with the version of its doc this device has seen, so the
 * server can bring it back if someone edited it meanwhile. Does not commit.
 */
export function deleteFile(manifest: LoroDoc, id: string, doc: LoroDoc): void {
  const e = entryOf(manifest, id);
  if (!e) throw new Error(`no manifest entry for ${id}`);
  const vv: Record<string, number> = {};
  for (const [peer, counter] of doc.oplogVersion().toJSON()) vv[peer] = counter;
  e.set('deleted', true);
  e.set('deletedAtVersion', vv);
}

/**
 * `wanted`, or `name (2).md`, `name (3).md`... if a live file other than
 * `except` already has that path (compared without case). The server settles
 * collisions the same way; this just avoids most of them.
 */
export function freePath(manifest: LoroDoc, wanted: string, except?: string): string {
  const taken = new Set(liveFiles(manifest).filter((f) => f.id !== except).map((f) => f.path.toLowerCase()));
  const m = wanted.match(/^(.*?)(\.[^./]+)?$/)!;
  let p = wanted;
  for (let k = 2; taken.has(p.toLowerCase()); k++) p = `${m[1]} (${k})${m[2] ?? ''}`;
  return p;
}

/**
 * Clean up a path typed by the user, or say why it cannot be used. The vault
 * bridge skips paths that leave the folder or sit in hidden folders, so they
 * are refused here (`.nisaba/` at the top is allowed).
 */
export function normalisePath(input: string): { path: string } | { error: string } {
  let p = input.trim().replace(/\\/g, '/');
  if (!p) return { error: 'The name is empty.' };
  if (!/\.md$/i.test(p)) p += '.md';
  if (p.startsWith('/')) return { error: 'Use a path inside the vault, without a leading /.' };
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f:*?"<>|]/.test(p)) return { error: 'The name has a character that file systems do not allow.' };
  const parts = p.split('/');
  for (const [i, part] of parts.entries()) {
    if (part === '' || part === '.' || part === '..') return { error: 'The path has an empty or relative part.' };
    if (part.startsWith('.') && !(i === 0 && part === '.nisaba' && parts.length > 1)) {
      return { error: 'Names starting with a dot are hidden and do not sync.' };
    }
    if (/[ .]$/.test(part)) return { error: 'Names cannot end with a space or a dot.' };
  }
  return { path: p };
}

// Record ids, as `nisaba_core::new_id`: 10 characters of time in milliseconds
// and 8 of randomness (40 bits), in lower-case Crockford base 32, so ids sort
// by creation time. Strictly increasing within one page.
const ALPHABET = '0123456789abcdefghjkmnpqrstvwxyz';
const RANDOM_MAX = 2 ** 40 - 1;
let last = { ms: 0, rand: 0 };

function freshRandom(): number {
  const b = crypto.getRandomValues(new Uint8Array(5));
  const n = b.reduce((acc, x) => acc * 256 + x, 0);
  return n % 2 ** 39; // headroom for the monotonic step, as in Rust
}

function encodeBase32(n: number, chars: number): string {
  let out = '';
  for (let i = chars - 1; i >= 0; i--) out += ALPHABET[Math.floor(n / 2 ** (5 * i)) % 32];
  return out;
}

export function newId(): string {
  let ms = Date.now();
  let rand = freshRandom();
  if (ms <= last.ms) {
    ms = last.ms;
    rand = last.rand + 1;
    if (rand > RANDOM_MAX) {
      ms += 1;
      rand = freshRandom();
    }
  }
  last = { ms, rand };
  return encodeBase32(ms % 2 ** 48, 10) + encodeBase32(rand, 8);
}
