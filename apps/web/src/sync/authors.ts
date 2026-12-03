// Names for the peer ids in a doc's history: the manifest's `peers` map
// (see manifest.ts), this session, and the vault bridge's commit messages.
import type { LoroDoc } from 'loro-crdt';
import { readPeers } from './manifest.ts';

export interface Author {
  /** Shown in sentences: "you", "Ana", "a change on disk". */
  label: string;
  /** For colour: the person's name, or the label. */
  key: string;
  self: boolean;
}

/** The commit message of `peer`'s latest change in `doc`, if any. */
function lastMessage(doc: LoroDoc, peer: string): string | undefined {
  const n = doc.oplogVersion().get(peer as `${number}`);
  if (!n) return undefined;
  try {
    return doc.getChangeAt({ peer: peer as `${number}`, counter: n - 1 }).message;
  } catch {
    return undefined;
  }
}

/** Who made the changes of `peer`. `self` is this session's peer id. */
export function authorOf(manifest: LoroDoc, doc: LoroDoc | null, peer: string, self: string): Author {
  if (peer === self) return { label: 'you', key: 'you', self: true };
  const info = readPeers(manifest)[peer];
  if (info) return { label: info.name, key: info.name, self: false };
  const msg = doc ? lastMessage(doc, peer) : undefined;
  if (msg?.startsWith('external edit') || msg === 'seed') return { label: 'a change on disk', key: 'disk', self: false };
  return { label: 'someone', key: 'someone', self: false };
}

/** "Ana", "Ana and Bo", "Ana, Bo and you". The same name counts once. */
export function joinNames(authors: Author[]): string {
  const names = [...new Set(authors.map((a) => a.label))];
  if (names.length === 0) return 'someone';
  if (names.length === 1) return names[0];
  return `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;
}
