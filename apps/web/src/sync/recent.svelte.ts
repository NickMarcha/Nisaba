// "Changes since you were last here": notes other people (or edits on disk)
// changed while this device was away or while the note was not open.
//
// Per device and workspace, in localStorage: when the app was last open
// (`lastVisit`), when each note was last open here (`seenAt`), the peer ids
// of this device's sessions, and the notes with unseen changes. A note
// counts as changed when it has changes from someone else with a timestamp
// after both. Changes by peers this device used, or by peers the manifest
// names with your name, are yours. Loro records timestamps in seconds.
import type { Change, Frontiers, LoroDoc } from 'loro-crdt';
import type { SyncClient } from './client.ts';
import { readPeers } from './manifest.ts';
import { MANIFEST_ID } from './protocol.ts';

export interface Unseen {
  id: string;
  /** Peer ids of the changes, in order of first change. */
  peers: string[];
  count: number;
  /** Seconds since 1970 of the latest change. */
  last: number;
  /** The version before the first of these changes, to show what changed. */
  from: Frontiers;
}

const now = () => Math.floor(Date.now() / 1000);

function load<T>(key: string, fallback: T): T {
  try {
    const raw = localStorage.getItem(key);
    return raw ? (JSON.parse(raw) as T) : fallback;
  } catch {
    return fallback;
  }
}

function save(key: string, value: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Storage full or blocked: the list is a convenience.
  }
}

/** Changes in `doc` made after `after` (seconds) by peers `mine` says are not ours. */
export function changesBy(doc: LoroDoc, after: number, mine: (peer: string) => boolean): Change[] {
  const out: Change[] = [];
  for (const [peer, changes] of doc.getAllChanges()) {
    if (mine(peer)) continue;
    for (const c of changes) if (c.timestamp > after) out.push(c);
  }
  return out.sort((a, b) => a.lamport - b.lamport);
}

export class RecentChanges {
  unseen = $state<Record<string, Unseen>>({});
  /** The note open now, which gets no marker. */
  open: string | null = null;
  /** When this device was last here before this session, in seconds. */
  readonly since: number;

  private client: SyncClient;
  private key: string;
  private name: () => string;
  private seenAt: Record<string, number>;
  private own: Set<string>;
  private timers = new Map<string, ReturnType<typeof setTimeout>>();
  private offs: (() => void)[] = [];
  private skip = false;

  constructor(client: SyncClient, store: string, name: () => string) {
    this.client = client;
    this.key = `nisaba-recent|${store}`;
    this.name = name;
    // First visit on this device: nothing counts as unseen yet, and the
    // first sync, which brings every note, is not worth checking.
    const fresh = load<number | null>(`${this.key}|lastVisit`, null) === null;
    this.since = load<number>(`${this.key}|lastVisit`, now());
    if (fresh) {
      this.skip = true;
      const off = client.onStatus(() => {
        if (client.status !== 'online') return;
        off();
        // The handshake tells listeners about its docs right after this.
        queueMicrotask(() => (this.skip = false));
      });
      this.offs.push(() => off());
    }
    this.seenAt = load<Record<string, number>>(`${this.key}|seenAt`, {});
    this.own = new Set(load<string[]>(`${this.key}|peers`, []));
    this.own.add(client.peer);
    save(`${this.key}|peers`, [...this.own].slice(-200));
    this.unseen = load<Record<string, Unseen>>(`${this.key}|unseen`, {});
    this.offs.push(client.onRemote((id) => this.schedule(id)));
    const visit = () => save(`${this.key}|lastVisit`, now());
    visit();
    const tick = setInterval(visit, 30_000);
    const hidden = () => document.visibilityState === 'hidden' && visit();
    addEventListener('pagehide', visit);
    document.addEventListener('visibilitychange', hidden);
    this.offs.push(() => {
      clearInterval(tick);
      removeEventListener('pagehide', visit);
      document.removeEventListener('visibilitychange', hidden);
      visit();
    });
  }

  /** Whether changes by `peer` are this person's. */
  mine = (peer: string): boolean => {
    if (this.own.has(peer)) return true;
    const info = readPeers(this.client.manifest)[peer];
    return !!info && info.name === this.name();
  };

  private schedule(id: string) {
    if (this.skip || id === MANIFEST_ID || id === this.open) return;
    clearTimeout(this.timers.get(id));
    this.timers.set(
      id,
      setTimeout(() => {
        this.timers.delete(id);
        void this.check(id);
      }, 300),
    );
  }

  /** Work out whether `id` has unseen changes. */
  async check(id: string): Promise<void> {
    if (id === this.open) return;
    const doc = await this.client.getDoc(id);
    const after = Math.max(this.since, this.seenAt[id] ?? 0);
    const changes = changesBy(doc, after, this.mine);
    const next = { ...this.unseen };
    if (changes.length === 0) delete next[id];
    else {
      const peers = [...new Set(changes.map((c) => c.peer as string))];
      next[id] = { id, peers, count: changes.length, last: Math.max(...changes.map((c) => c.timestamp)), from: changes[0].deps };
    }
    this.unseen = next;
    save(`${this.key}|unseen`, next);
  }

  /** The note `id` is open (or was just left): its changes count as seen. */
  seen(id: string): void {
    this.seenAt[id] = now();
    save(`${this.key}|seenAt`, this.seenAt);
    if (this.unseen[id]) {
      const next = { ...this.unseen };
      delete next[id];
      this.unseen = next;
      save(`${this.key}|unseen`, next);
    }
  }

  seenAll(): void {
    for (const id of Object.keys(this.unseen)) this.seenAt[id] = now();
    save(`${this.key}|seenAt`, this.seenAt);
    this.unseen = {};
    save(`${this.key}|unseen`, {});
  }

  destroy(): void {
    for (const t of this.timers.values()) clearTimeout(t);
    this.offs.forEach((off) => off());
  }
}
