// Spike helpers: one Loro doc per Markdown file.
//   body          -> LoroText  "body"
//   scalar props  -> LoroMap   "props"      (last write wins per key)
//   list props    -> LoroMap   "set:<key>"  (one root map per list, value -> true, so concurrent adds merge)
// The .md file is a deterministic projection of the doc.

import { LoroDoc } from 'loro-crdt';
import YAML from 'yaml';
import { createHash } from 'node:crypto';

export const sha = (s) => createHash('sha256').update(s).digest('hex').slice(0, 12);

export function parseMd(md) {
  const text = md.replace(/\r\n/g, '\n'); // normalise Windows line endings before diffing
  const m = text.match(/^---\n([\s\S]*?)\n---\n?/);
  if (!m) return { props: {}, body: text };
  return { props: YAML.parse(m[1]) ?? {}, body: text.slice(m[0].length) };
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

/** Apply a full Markdown file (from disk, an agent, git) to the doc as minimal edits. */
export function applyMarkdown(doc, md) {
  const { props, body } = parseMd(md);
  const text = doc.getText('body');
  if (text.toString() !== body) text.update(body); // Loro diffs old vs new and emits only changed ranges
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

let fakeNow = Date.parse('2026-12-01T09:00:00Z') / 1000;
export const advance = (hours) => (fakeNow += hours * 3600);

export function commit(doc, message) {
  doc.commit({ message, timestamp: Math.floor(fakeNow) });
  fakeNow += 60;
}

export function newPeer(peerId) {
  const doc = new LoroDoc();
  doc.setPeerId(BigInt(peerId));
  doc.setRecordTimestamp(true);
  doc.setChangeMergeInterval(0);
  return doc;
}

/** A client replica with the version of the server it last saw. */
export class Client {
  constructor(name, peerId, server) {
    this.name = name;
    this.doc = newPeer(peerId);
    this.server = server;
    this.serverVV = null;
  }
  pull() {
    this.doc.import(this.server.export({ mode: 'update', from: this.doc.oplogVersion() }));
    this.serverVV = this.server.oplogVersion();
  }
  push() {
    this.server.import(this.doc.export({ mode: 'update', from: this.server.oplogVersion() }));
    this.serverVV = this.server.oplogVersion();
  }
}

// ---- line diff used to decide whether two sides touched the same region ----
function changedBaseLines(base, other) {
  const a = base.split('\n'), b = other.split('\n');
  const n = a.length, m = b.length;
  const L = Array.from({ length: n + 1 }, () => new Uint32Array(m + 1));
  for (let i = n - 1; i >= 0; i--)
    for (let j = m - 1; j >= 0; j--)
      L[i][j] = a[i] === b[j] ? L[i + 1][j + 1] + 1 : Math.max(L[i + 1][j], L[i][j + 1]);
  const touched = new Set();
  let i = 0, j = 0;
  while (i < n || j < m) {
    if (i < n && j < m && a[i] === b[j]) { i++; j++; }
    else if (j < m && (i >= n || L[i][j + 1] >= L[i + 1][j])) { touched.add(Math.min(i, n - 1)); touched.add(Math.max(i - 1, 0)); j++; }
    else { touched.add(i); i++; }
  }
  return touched;
}

/**
 * Reconnect: merge server changes into the client and report what (if anything) needs a notice.
 * Returns { preMergeFrontiers, propConflicts, overlappingLines }.
 */
export function reconnect(client) {
  const doc = client.doc;
  const preMergeFrontiers = doc.frontiers();
  const base = doc.forkAt(doc.vvToFrontiers(client.serverVV));
  const remote = base.fork();
  remote.import(client.server.export({ mode: 'update', from: remote.oplogVersion() }));

  const local = { props: readProps(doc), body: doc.getText('body').toString() };
  const baseV = { props: readProps(base), body: base.getText('body').toString() };
  const remoteV = { props: readProps(remote), body: remote.getText('body').toString() };

  client.push();
  client.pull();
  const final = readProps(doc);

  const propConflicts = [];
  const keys = new Set([...Object.keys(local.props), ...Object.keys(remoteV.props)]);
  const J = JSON.stringify;
  for (const k of keys) {
    const b = J(baseV.props[k]), l = J(local.props[k]), r = J(remoteV.props[k]);
    if (b !== l && b !== r && l !== r && !Array.isArray(local.props[k] ?? remoteV.props[k])) {
      propConflicts.push({ key: k, kept: final[k], other: J(final[k]) === l ? remoteV.props[k] : local.props[k] });
    }
  }
  const l = changedBaseLines(baseV.body, local.body);
  const r = changedBaseLines(baseV.body, remoteV.body);
  const overlappingLines = [...l].filter((x) => r.has(x)).sort((a, b) => a - b);
  return { preMergeFrontiers, propConflicts, overlappingLines };
}
