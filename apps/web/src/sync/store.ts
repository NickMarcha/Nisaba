// Where the sync client keeps its state between page loads.
//
// Each doc is stored as a list of Loro blobs to import in order: usually one
// snapshot, followed by updates appended since. A doc that is open gets
// compacted back to one snapshot once the list grows. `meta` holds the last
// server seq and the docs with local changes the server has not acked.
//
// The client writes docs and meta in one transaction, so the stored `lastSeq`
// never runs ahead of the stored docs.

export interface StoredMeta {
  lastSeq: number;
  dirty: string[];
}

export interface DocWrite {
  /** Replace what is stored with these blobs: one snapshot, or none to forget the doc. */
  replace?: Uint8Array[];
  /** Add these blobs after what is stored, or after `replace`. */
  append?: Uint8Array[];
}

export interface Storage {
  readMeta(): Promise<StoredMeta | null>;
  readDoc(id: string): Promise<Uint8Array[] | null>;
  /** Several docs in one read, in the order of `ids`. */
  readDocs(ids: string[]): Promise<(Uint8Array[] | null)[]>;
  /** Starts the write before returning, so a call from `pagehide` still gets to disk. */
  write(docs: Map<string, DocWrite>, meta: StoredMeta): Promise<void>;
  close(): void;
}

/** For tests and for Node. Nothing survives the process. */
export class MemoryStorage implements Storage {
  docs = new Map<string, Uint8Array[]>();
  meta: StoredMeta | null = null;
  async readMeta() {
    return this.meta && { ...this.meta, dirty: [...this.meta.dirty] };
  }
  async readDoc(id: string) {
    return this.docs.get(id)?.slice() ?? null;
  }
  async readDocs(ids: string[]) {
    return ids.map((id) => this.docs.get(id)?.slice() ?? null);
  }
  async write(docs: Map<string, DocWrite>, meta: StoredMeta) {
    for (const [id, w] of docs) {
      const list = [...(w.replace ?? this.docs.get(id) ?? []), ...(w.append ?? [])];
      if (list.length) this.docs.set(id, list);
      else this.docs.delete(id);
    }
    this.meta = { ...meta, dirty: [...meta.dirty] };
  }
  close() {}
}

const DB_VERSION = 1;
const DOCS = 'docs';
const META = 'meta';

const req = <T>(r: IDBRequest<T>) =>
  new Promise<T>((resolve, reject) => {
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });

/** IndexedDB database names start with this; one database per server and workspace. */
export const DB_PREFIX = 'nisaba:';

export async function openIdbStorage(name: string): Promise<Storage> {
  const open = indexedDB.open(DB_PREFIX + name, DB_VERSION);
  open.onupgradeneeded = () => {
    const db = open.result;
    if (!db.objectStoreNames.contains(DOCS)) db.createObjectStore(DOCS);
    if (!db.objectStoreNames.contains(META)) db.createObjectStore(META);
  };
  const db = await req(open);
  return {
    async readMeta() {
      const tx = db.transaction(META, 'readonly');
      return ((await req(tx.objectStore(META).get('state'))) as StoredMeta | undefined) ?? null;
    },
    async readDoc(id) {
      const tx = db.transaction(DOCS, 'readonly');
      return ((await req(tx.objectStore(DOCS).get(id))) as Uint8Array[] | undefined) ?? null;
    },
    async readDocs(ids) {
      const store = db.transaction(DOCS, 'readonly').objectStore(DOCS);
      return Promise.all(ids.map(async (id) => ((await req(store.get(id))) as Uint8Array[] | undefined) ?? null));
    },
    write(docs, meta) {
      const tx = db.transaction([DOCS, META], 'readwrite');
      const store = tx.objectStore(DOCS);
      for (const [id, w] of docs) {
        if (w.replace) {
          const list = [...w.replace, ...(w.append ?? [])];
          if (list.length) store.put(list, id);
          else store.delete(id);
        } else if (w.append?.length) {
          const get = store.get(id);
          get.onsuccess = () => store.put([...((get.result as Uint8Array[] | undefined) ?? []), ...w.append!], id);
        }
      }
      tx.objectStore(META).put(meta, 'state');
      return new Promise<void>((resolve, reject) => {
        tx.oncomplete = () => resolve();
        tx.onerror = () => reject(tx.error);
        tx.onabort = () => reject(tx.error ?? new Error('IndexedDB transaction aborted'));
      });
    },
    close() {
      db.close();
    },
  };
}
