// Vault manifest helpers (browser and Node).
// Manifest doc: root map "files": id -> LoroMap { path, deleted, deletedAtVersion, restoredAfterDelete }.
// The per-file map is created only by the peer that created the file, so fields merge independently
// (a rename on one device and a delete on another both apply).
import { LoroMap } from 'loro-crdt';

export const files = (manifest) => manifest.getMap('files');

export function addFile(manifest, id, path) {
  const e = files(manifest).setContainer(id, new LoroMap());
  e.set('path', path);
  e.set('deleted', false);
  return e;
}

export const entry = (manifest, id) => files(manifest).get(id); // LoroMap or undefined

/**
 * Deterministic, non-colliding paths for live files. Two files that want the same path
 * (case-insensitive, for Windows/macOS) are ordered by id (ids sort by creation time);
 * the first keeps the name, later ones get "name (2).md", "name (3).md".
 */
export function effectivePaths(manifest) {
  const all = files(manifest).toJSON();
  const live = Object.entries(all).filter(([, e]) => e && !e.deleted && e.path).sort(([a], [b]) => (a < b ? -1 : 1));
  const taken = new Set();
  const out = {};
  for (const [id, e] of live) {
    let p = e.path;
    const m = p.match(/^(.*?)(\.[^./]+)?$/);
    for (let k = 2; taken.has(p.toLowerCase()); k++) p = `${m[1]} (${k})${m[2] ?? ''}`;
    taken.add(p.toLowerCase());
    out[id] = p;
  }
  return out;
}

export function newId() {
  return Date.now().toString(36).padStart(9, '0') + Math.random().toString(36).slice(2, 8);
}
