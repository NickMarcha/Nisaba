// What the UI needs from a workspace: the file list from the manifest, and
// open, create, rename, delete and properties. Every change is a Loro edit
// that the sync client sends like any other; there is no REST write.
import type { Frontiers, LoroDoc } from 'loro-crdt';
import type { SyncClient } from './client.ts';
import { NON_EDITOR_ORIGIN, deleteProp, initDoc, orderKeys, setProp, type PropValue } from './docmodel.ts';
import { addFile, deleteFile, entryOf, freePath, liveFiles, newId, normalisePath, renameFile, type FileEntry } from './manifest.ts';
import { NOTICES, addNotices, dismissNotice, findNotices } from './notices.ts';
import { MANIFEST_ID } from './protocol.ts';
import { VERSIONS, nameVersion, replaceLines, type Block } from './history.ts';

export class Vault {
  readonly client: SyncClient;

  constructor(client: SyncClient) {
    this.client = client;
    // After a reconnect, record what both sides changed, for everyone to see.
    if (!client.readOnly) {
      client.onMerged((id, mine, theirs) => {
        if (id === MANIFEST_ID) return;
        const doc = client.docs.get(id);
        if (!doc) return;
        try {
          addNotices(doc, findNotices(doc, mine, theirs));
        } catch (e) {
          console.warn('merge notices failed', id, e);
        }
      });
    }
  }

  /** Remove a merge notice, for everyone. */
  dismissNotice(doc: LoroDoc, noticeId: string): void {
    this.writable();
    dismissNotice(doc, noticeId);
    doc.commit({ origin: NON_EDITOR_ORIGIN + 'notice', message: 'dismiss notice' });
  }

  /**
   * Make the note's text and properties what they were at `version`, as a new
   * edit. Later changes stay in history.
   */
  restoreVersion(doc: LoroDoc, version: Frontiers, message = 'restore version'): void {
    this.writable();
    // Notices and version names are about the history, not the note.
    const skip = [`cid:root-${NOTICES}:`, `cid:root-${VERSIONS}:`];
    const diff = doc.diff(doc.frontiers(), version, false).filter(([cid]) => !skip.some((p) => cid.startsWith(p)));
    doc.applyDiff(diff);
    doc.commit({ origin: NON_EDITOR_ORIGIN + 'restore', message });
  }

  /** Put old lines back in place of a block of the current text, as a new edit. */
  restoreLines(doc: LoroDoc, block: Block): void {
    this.writable();
    replaceLines(doc, block.newStart, block.newCount, block.oldLines);
    doc.commit({ origin: NON_EDITOR_ORIGIN + 'restore', message: 'restore lines' });
  }

  /** Give a version of the note a name, kept in its history. */
  nameVersion(doc: LoroDoc, name: string, version: Frontiers): void {
    this.writable();
    if (!name.trim()) throw new Error('Give the version a name.');
    nameVersion(doc, name.trim(), version);
  }

  /** Remove a note the server set on a file's manifest entry, such as `restoredAfterDelete`. */
  dismissFileNotice(id: string, field: 'restoredAfterDelete' | 'collision'): void {
    this.writable();
    const e = entryOf(this.manifest, id);
    if (!e || e.get(field) === undefined) return;
    e.delete(field);
    this.manifest.commit({ origin: NON_EDITOR_ORIGIN + 'notice', message: `dismiss ${field}` });
  }

  get manifest(): LoroDoc {
    return this.client.manifest;
  }

  get readOnly(): boolean {
    return this.client.readOnly;
  }

  files(): FileEntry[] {
    return liveFiles(this.manifest);
  }

  pathOf(id: string): string | undefined {
    return this.files().find((f) => f.id === id)?.path;
  }

  /** Called after every manifest change, local or remote. */
  onFilesChange(fn: () => void): () => void {
    return this.manifest.subscribe(() => fn());
  }

  open(id: string): Promise<LoroDoc> {
    return this.client.getDoc(id);
  }

  private writable() {
    if (this.readOnly) throw new Error('This tab is read-only.');
  }

  /** A new note: a doc with its id, then its manifest entry. */
  create(wanted = 'Untitled.md', text = '', props: Record<string, PropValue> = {}): { id: string; path: string } {
    this.writable();
    const norm = normalisePath(wanted);
    if ('error' in norm) throw new Error(norm.error);
    const id = newId();
    // The doc first, so the server never sees an entry without a doc.
    const doc = this.client.createDoc(id);
    initDoc(doc, id, text);
    if (Object.keys(props).length) this.updateProps(doc, props, [], 'create', Object.keys(props));
    const path = freePath(this.manifest, norm.path);
    addFile(this.manifest, id, path);
    this.manifest.commit({ origin: NON_EDITOR_ORIGIN + 'create', message: `create ${path}` });
    return { id, path };
  }

  /** Returns the path the file got, which has ` (2)` added if another file has that name. */
  rename(id: string, input: string): string {
    this.writable();
    const norm = normalisePath(input);
    if ('error' in norm) throw new Error(norm.error);
    const current = this.pathOf(id);
    if (current === norm.path) return current;
    const path = freePath(this.manifest, norm.path, id);
    renameFile(this.manifest, id, path);
    this.manifest.commit({ origin: NON_EDITOR_ORIGIN + 'rename', message: `rename ${current} -> ${path}` });
    return path;
  }

  /** Mark the file deleted. The server moves it to `.trash/`, and an edit made elsewhere meanwhile brings it back. */
  async remove(id: string): Promise<void> {
    this.writable();
    const doc = await this.client.getDoc(id);
    deleteFile(this.manifest, id, doc);
    this.manifest.commit({ origin: NON_EDITOR_ORIGIN + 'delete', message: `delete ${this.pathOf(id) ?? id}` });
  }

  setProp(doc: LoroDoc, key: string, value: PropValue): void {
    this.writable();
    if (key === 'id') throw new Error('The id cannot be changed.');
    setProp(doc, key, value);
    doc.commit({ origin: NON_EDITOR_ORIGIN + 'props', message: `set ${key}` });
  }

  /** Set and remove several properties in one commit. With `order`, those keys go first, in that order. */
  updateProps(doc: LoroDoc, set: Record<string, PropValue>, remove: string[] = [], message = 'update properties', order?: string[]): void {
    this.writable();
    if ('id' in set || remove.includes('id')) throw new Error('The id cannot be changed.');
    for (const [k, v] of Object.entries(set)) setProp(doc, k, v);
    for (const k of remove) deleteProp(doc, k);
    if (order) orderKeys(doc, order);
    doc.commit({ origin: NON_EDITOR_ORIGIN + 'props', message });
  }

  deleteProp(doc: LoroDoc, key: string): void {
    this.writable();
    if (key === 'id') throw new Error('The id cannot be removed.');
    deleteProp(doc, key);
    doc.commit({ origin: NON_EDITOR_ORIGIN + 'props', message: `remove ${key}` });
  }
}
