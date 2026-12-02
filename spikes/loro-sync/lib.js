// Markdown <-> Loro doc (Node only; adapted from spikes/loro-offline/lib.js).
//   body          -> LoroText "body"
//   scalar props  -> LoroMap  "props"
//   list props    -> LoroMap  "set:<key>" (value -> true/false)
// Changes from the earlier spike: body import uses updateByLine, and importExternal() applies
// a disk edit on a fork at the version the file was written from, so it does not revert
// edits that arrived after that write.
import YAML from 'yaml';
import { createHash } from 'node:crypto';

export const sha = (s) => createHash('sha256').update(s).digest('hex').slice(0, 16);
export const normalize = (s) => s.replace(/\r\n/g, '\n');

export function parseMd(md) {
  const text = normalize(md);
  const m = text.match(/^---\n([\s\S]*?)\n---\n?/);
  if (!m) return { props: {}, body: text };
  let props = {};
  try { props = YAML.parse(m[1]) ?? {}; } catch { return { props: {}, body: text }; }
  return { props, body: text.slice(m[0].length) };
}

export function readProps(doc) {
  const out = { ...doc.getMap('props').toJSON() };
  for (const key of Object.keys(doc.toJSON())) {
    if (!key.startsWith('set:')) continue;
    const vals = Object.entries(doc.getMap(key).toJSON()).filter(([, v]) => v).map(([k]) => k).sort();
    if (vals.length) out[key.slice(4)] = vals;
  }
  return out;
}

export function projectMd(doc) {
  const props = readProps(doc);
  const ordered = {};
  if ('id' in props) ordered.id = props.id;
  for (const k of Object.keys(props).sort()) if (k !== 'id') ordered[k] = props[k];
  const fm = Object.keys(ordered).length ? `---\n${YAML.stringify(ordered).trimEnd()}\n---\n` : '';
  return fm + doc.getText('body').toString();
}

/** Apply a whole Markdown file to the doc as minimal edits. Body diffed line by line. */
export function applyMarkdown(doc, md, overrides = {}) {
  const parsed = parseMd(md);
  const props = { ...parsed.props, ...overrides };
  const text = doc.getText('body');
  if (text.toString() !== parsed.body) text.updateByLine(parsed.body);
  const scalars = doc.getMap('props');
  const current = readProps(doc);
  for (const [k, v] of Object.entries(props)) {
    if (Array.isArray(v)) {
      const set = doc.getMap('set:' + k);
      const want = new Set(v.map(String));
      for (const x of want) if (set.get(x) !== true) set.set(x, true);
      for (const [x, on] of Object.entries(set.toJSON())) if (on && !want.has(x)) set.set(x, false);
    } else if (JSON.stringify(scalars.get(k)) !== JSON.stringify(v)) {
      scalars.set(k, v);
    }
  }
  for (const k of Object.keys(current)) {
    if (k in props) continue;
    if (Array.isArray(current[k])) for (const x of current[k]) doc.getMap('set:' + k).set(x, false);
    else scalars.delete(k);
  }
}

/**
 * Import an external edit of the file. `baseFrontiers` is the doc version the file on disk was
 * projected from. The edit is diffed against that version on a fork, then merged, so changes
 * that reached the doc after the write are kept. Returns the update bytes (or null if no change).
 */
export function importExternal(doc, md, baseFrontiers, message = 'external edit') {
  const fork = baseFrontiers ? doc.forkAt(baseFrontiers) : doc.fork();
  fork.setPeerId(randomPeer()); // never share a peer id with the main doc
  const before = fork.oplogVersion();
  applyMarkdown(fork, md);
  fork.commit({ message, timestamp: Math.floor(Date.now() / 1000) });
  if (fork.oplogVersion().compare(before) === 0) return { bytes: null, frontiers: fork.frontiers() };
  const bytes = fork.export({ mode: 'update', from: before });
  doc.import(bytes);
  return { bytes, frontiers: fork.frontiers() };
}

const randomPeer = () => BigInt.asUintN(64, BigInt(Math.floor(Math.random() * 2 ** 53)) * 2048n + BigInt(Date.now() % 2048));
