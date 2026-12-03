// Merge notices: what to tell people after a reconnect merged changes that
// two sides made to the same thing.
//
// The client that reconnects knows its version from before the merge
// (`mine`) and the server's (`theirs`). Their common history is the base.
// A property both sides set to different values, or base lines both sides
// edited, gives a notice. The notice is stored in the doc's root map
// `notices` (id -> Notice), so everyone sees it and dismissing it removes it
// for everyone. The file never shows it.
//
// Lists merge value by value, so two people adding tags get no notice.
// Edits made while both sides are online are not checked: people see each
// other type.
import { VersionVector, type Frontiers, type LoroDoc, type PeerID, type TextDiff } from 'loro-crdt';
import { BODY, NON_EDITOR_ORIGIN, readProps, type PropValue } from './docmodel.ts';

export const NOTICES = 'notices';

interface Base {
  id: string;
  /** Peer ids that made the other side's changes. */
  mineBy: string[];
  theirsBy: string[];
  /** The two versions before the merge, to compare or keep one of them. */
  mine: Frontiers;
  theirs: Frontiers;
  /** Milliseconds since 1970. */
  at: number;
}

export interface PropertyNotice extends Base {
  kind: 'property';
  key: string;
  mineValue: PropValue;
  theirsValue: PropValue;
}

export interface LinesNotice extends Base {
  kind: 'lines';
  /** The first line both sides edited, as it was before, for the message. */
  excerpt: string;
  /** How many lines of the old text both sides edited. */
  count: number;
}

export type Notice = PropertyNotice | LinesNotice;

/** The history both versions share: for each peer, the lower count. */
export function commonVersion(a: VersionVector, b: VersionVector): VersionVector {
  const bj = b.toJSON();
  const out = new Map<PeerID, number>();
  for (const [peer, n] of a.toJSON()) {
    const m = bj.get(peer);
    if (m !== undefined) out.set(peer, Math.min(n, m));
  }
  return new VersionVector(out);
}

/** Peers with changes in `v` that `base` lacks. */
function authorsSince(base: VersionVector, v: VersionVector): string[] {
  const out: string[] = [];
  for (const [peer, n] of v.toJSON()) if (n > (base.get(peer) ?? 0)) out.push(peer);
  return out;
}

/** Line starts of `text`, as UTF-16 offsets. */
function lineStarts(text: string): number[] {
  const out = [0];
  for (let i = 0; i < text.length; i++) if (text[i] === '\n' && i + 1 < text.length) out.push(i + 1);
  return out;
}

function lineOf(starts: number[], pos: number): number {
  let lo = 0;
  let hi = starts.length - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (starts[mid] <= pos) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

/**
 * Lines of `base` that a text delta on it touched. An insert between two
 * lines touches both neighbours, as in the spike and the Rust tests.
 */
export function touchedLines(base: string, delta: TextDiff['diff']): Set<number> {
  const starts = lineStarts(base);
  const n = starts.length;
  const out = new Set<number>();
  let pos = 0;
  for (const d of delta) {
    if (d.retain !== undefined) pos += d.retain;
    else if (d.delete !== undefined) {
      const last = lineOf(starts, Math.max(pos, pos + d.delete - 1));
      for (let l = lineOf(starts, pos); l <= last; l++) out.add(l);
      pos += d.delete;
    } else if (d.insert !== undefined) {
      const l = pos >= base.length ? n : lineOf(starts, pos);
      if (pos >= base.length || starts[l] === pos) {
        out.add(Math.min(l, n - 1));
        if (l > 0) out.add(l - 1);
      } else out.add(l);
    }
  }
  return out;
}

const bodyId = `cid:root-${BODY}:Text`;

function bodyDelta(doc: LoroDoc, from: Frontiers, to: Frontiers): TextDiff['diff'] {
  for (const [cid, d] of doc.diff(from, to, false)) {
    if (cid === bodyId && d.type === 'text') return d.diff;
  }
  return [];
}

const same = (a: unknown, b: unknown) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);

/**
 * What a merge of `mine` and `theirs` (both in `doc`) needs to tell people.
 * Returns notices without ids.
 */
export function findNotices(doc: LoroDoc, mine: VersionVector, theirs: VersionVector, now = Date.now()): Omit<Notice, 'id'>[] {
  const cmp = mine.compare(theirs);
  if (cmp !== undefined) return []; // one side has all of the other's changes
  const base = commonVersion(mine, theirs);
  const [fb, fm, ft] = [base, mine, theirs].map((v) => doc.vvToFrontiers(v));
  const common = {
    mineBy: authorsSince(base, mine),
    theirsBy: authorsSince(base, theirs),
    mine: fm,
    theirs: ft,
    at: now,
  };
  const out: Omit<Notice, 'id'>[] = [];

  const [pb, pm, pt] = [fb, fm, ft].map((f) => readProps(doc.forkAt(f)));
  for (const key of new Set([...Object.keys(pm), ...Object.keys(pt)])) {
    if (key === 'id') continue;
    const [b, m, t] = [pb[key], pm[key], pt[key]];
    if (same(m, b) || same(t, b) || same(m, t)) continue;
    if (Array.isArray(m) && Array.isArray(t)) continue; // lists merge per value
    out.push({ ...common, kind: 'property', key, mineValue: m ?? null, theirsValue: t ?? null });
  }

  const baseText = doc.forkAt(fb).getText(BODY).toString();
  const a = touchedLines(baseText, bodyDelta(doc, fb, fm));
  const b = touchedLines(baseText, bodyDelta(doc, fb, ft));
  const both = [...a].filter((l) => b.has(l)).sort((x, y) => x - y);
  if (both.length) {
    const lines = baseText.split('\n');
    const first = both.map((l) => lines[l]?.trim() ?? '').find((t) => t) ?? '';
    out.push({ ...common, kind: 'lines', excerpt: first.slice(0, 80), count: both.length });
  }
  return out;
}

function newNoticeId(): string {
  return Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) => b.toString(16).padStart(2, '0')).join('');
}

/** Store notices in the doc and commit. */
export function addNotices(doc: LoroDoc, notices: Omit<Notice, 'id'>[]): void {
  if (!notices.length) return;
  const map = doc.getMap(NOTICES);
  for (const n of notices) {
    const id = newNoticeId();
    map.set(id, { ...n, id } as never);
  }
  doc.commit({ origin: NON_EDITOR_ORIGIN + 'notice', message: 'merge notice' });
}

/** The doc's notices, oldest first. Reads without creating the map. */
export function readNotices(doc: LoroDoc): Notice[] {
  const root = doc.toJSON() as Record<string, unknown>;
  const all = root[NOTICES];
  if (!all || typeof all !== 'object') return [];
  return Object.values(all as Record<string, Notice>)
    .filter((n) => n && typeof n === 'object' && (n.kind === 'property' || n.kind === 'lines'))
    .sort((x, y) => x.at - y.at);
}

/** Remove a notice. Does not commit. */
export function dismissNotice(doc: LoroDoc, id: string): void {
  const map = doc.getMap(NOTICES);
  if (map.get(id) !== undefined) map.delete(id);
}

/** The body at a version. */
export function bodyAt(doc: LoroDoc, f: Frontiers): string {
  return doc.forkAt(f).getText(BODY).toString();
}
