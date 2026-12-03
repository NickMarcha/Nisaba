// A note's history from its Loro doc: changes grouped into sessions (one
// peer id, no gap over ten minutes), named versions, and text and property
// edits used to restore part of an old version.
import type { Change, Frontiers, LoroDoc } from 'loro-crdt';
import { BODY, NON_EDITOR_ORIGIN, readProps, type Props } from './docmodel.ts';

export const VERSIONS = 'versions';
const GAP_SECONDS = 10 * 60;

export interface HistoryGroup {
  /** Stable key: the first change's id. */
  key: string;
  peer: string;
  /** Seconds since 1970. */
  start: number;
  end: number;
  changes: number;
  /** Distinct commit messages, such as "set status" or "external edit: a.md". */
  messages: string[];
  /** The version before the first change and after the last one. */
  before: Frontiers;
  after: Frontiers;
}

export interface NamedVersion {
  id: string;
  name: string;
  version: Frontiers;
  /** Milliseconds since 1970. */
  at: number;
  peer: string;
}

const lastOp = (c: Change): Frontiers => [{ peer: c.peer, counter: c.counter + c.length - 1 }];

/** The doc's changes as sessions, newest first. */
export function historyGroups(doc: LoroDoc): HistoryGroup[] {
  const all: Change[] = [];
  for (const changes of doc.getAllChanges().values()) all.push(...changes);
  all.sort((a, b) => a.lamport - b.lamport);
  const groups: HistoryGroup[] = [];
  const open = new Map<string, HistoryGroup>();
  // A file added from disk is seeded with timestamp 0 (see the server's
  // merge.rs); show it at the time of the earliest change that has one.
  const first = Math.min(...all.map((c) => c.timestamp || Infinity));
  for (const c of all) {
    const t = c.timestamp || (Number.isFinite(first) ? first : 0);
    const g = open.get(c.peer);
    if (g && t - g.end <= GAP_SECONDS) {
      g.end = Math.max(g.end, t);
      g.changes++;
      g.after = lastOp(c);
      if (c.message && !g.messages.includes(c.message)) g.messages.push(c.message);
      continue;
    }
    const next: HistoryGroup = {
      key: `${c.peer}@${c.counter}`,
      peer: c.peer,
      start: t,
      end: t,
      changes: 1,
      messages: c.message ? [c.message] : [],
      before: c.deps,
      after: lastOp(c),
    };
    groups.push(next);
    open.set(c.peer, next);
  }
  // Newest first; groups that end in the same second in reverse causal order.
  const order = new Map(groups.map((g, i) => [g, i]));
  return groups.sort((a, b) => b.end - a.end || order.get(b)! - order.get(a)!);
}

export function readVersions(doc: LoroDoc): NamedVersion[] {
  const root = doc.toJSON() as Record<string, unknown>;
  const all = root[VERSIONS];
  if (!all || typeof all !== 'object') return [];
  return Object.values(all as Record<string, NamedVersion>)
    .filter((v) => v && typeof v.name === 'string' && Array.isArray(v.version))
    .sort((a, b) => b.at - a.at);
}

/** Name a version. Commits. */
export function nameVersion(doc: LoroDoc, name: string, version: Frontiers): void {
  const id = Array.from(crypto.getRandomValues(new Uint8Array(6)), (b) => b.toString(16).padStart(2, '0')).join('');
  doc.getMap(VERSIONS).set(id, { id, name, version, at: Date.now(), peer: doc.peerIdStr } as never);
  doc.commit({ origin: NON_EDITOR_ORIGIN + 'version', message: `name version ${name}` });
}

export function propsAt(doc: LoroDoc, f: Frontiers): Props {
  return readProps(doc.forkAt(f));
}

export function bodyAtVersion(doc: LoroDoc, f: Frontiers): string {
  return doc.forkAt(f).getText(BODY).toString();
}

/** A changed block in a diff of an old text against the current one. */
export interface Block {
  /** Lines of the new text (from 0) the block covers. */
  newStart: number;
  newCount: number;
  /** The old lines, with line endings. */
  oldLines: string[];
}

/** Lines of `text` with their line endings. */
export function linesOf(text: string): string[] {
  return text.match(/[^\n]*\n|[^\n]+$/g) ?? [];
}

/**
 * Replace lines `start .. start + count` of the body (from 0) with `lines`
 * (each with its line ending), as one text edit. Does not commit.
 */
export function replaceLines(doc: LoroDoc, start: number, count: number, lines: string[]): void {
  const text = doc.getText(BODY);
  const cur = linesOf(text.toString());
  const pos = cur.slice(0, start).reduce((n, l) => n + l.length, 0);
  const del = cur.slice(start, start + count).reduce((n, l) => n + l.length, 0);
  let insert = lines.join('');
  // Keep a line ending between the inserted lines and what follows.
  if (insert && !insert.endsWith('\n') && start + count < cur.length) insert += '\n';
  if (del) text.delete(pos, del);
  if (insert) text.insert(pos, insert);
}
