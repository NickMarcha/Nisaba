// Browser editor: CodeMirror 6 + loro-codemirror, one doc from the server, state kept in IndexedDB.
// URL: /?ws=<workspace>&doc=<id>&name=<user>&token=<token>
import { EditorView, basicSetup } from 'codemirror';
import { EditorState, StateEffect, Prec } from '@codemirror/state';
import { keymap } from '@codemirror/view';
import { LoroExtensions } from 'loro-codemirror';
import { UndoManager } from 'loro-crdt';
import { get, set, keys, createStore } from 'idb-keyval';
import { SyncClient } from '../sync-client.js';
import { MANIFEST } from '../proto.js';
import { effectivePaths } from '../manifest.js';

const q = new URLSearchParams(location.search);
const wsName = q.get('ws') ?? 'default';
const docId = q.get('doc');
const name = q.get('name') ?? 'anon';

// IndexedDB: one snapshot per doc, written at most every 50 ms per doc.
const idb = createStore(`nisaba-${wsName}`, 'docs');
const pending = new Map();
const storage = {
  keys: () => keys(idb),
  get: (id) => get(id, idb),
  save(id, doc) {
    if (pending.has(id)) return;
    pending.set(id, setTimeout(() => { pending.delete(id); set(id, doc.export({ mode: 'snapshot' }), idb).then(() => window.__saved = (window.__saved ?? 0) + 1); }, 50));
  },
};

const client = new SyncClient({
  url: `${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws/${wsName}`,
  token: q.get('token') ?? 'dev-token', name, subscribe: [MANIFEST, docId], storage,
});
await client.load([MANIFEST, docId]);
const doc = client.doc(docId);
const undo = new UndoManager(doc, {});
const ephemeral = client.ephemeral(docId);

// Frontmatter shown read-only in the header. Reading 'props' before the editor binds 'body' matters:
// it changes the order of Loro events in a batch (see build.js patch).
const propsEl = document.getElementById('props');
const showProps = () => { propsEl.textContent = Object.entries(doc.getMap('props').toJSON()).filter(([k]) => k !== 'id').map(([k, v]) => `${k}: ${v}`).join(', '); };
doc.subscribe(showProps);
showProps();

const status = document.getElementById('status');
const pathEl = document.getElementById('path');
const showPath = () => { pathEl.textContent = effectivePaths(client.manifest)[docId] ?? '(not in manifest)'; };
client.manifest.subscribe(showPath);
showPath();
client.on('ready', () => { status.textContent = 'online'; status.dataset.state = 'online'; });
client.on('offline', () => { status.textContent = 'offline'; status.dataset.state = 'offline'; });

// Workaround: loro-codemirror 0.3.3 calls undoManager.undo() inside a CodeMirror state update. Loro 1.19 emits
// events synchronously, so its undo listener dispatches during that update and CodeMirror throws
// ('No tile at position'), leaving the view out of sync with the doc. Running undo/redo after the update avoids it.
const later = (fn) => () => { setTimeout(fn); return true; };
const undoKeys = Prec.highest(keymap.of([
  { key: 'Mod-z', run: later(() => undo.undo()), preventDefault: true },
  { key: 'Mod-y', mac: 'Mod-Shift-z', run: later(() => undo.redo()), preventDefault: true },
  { key: 'Mod-Shift-z', run: later(() => undo.redo()), preventDefault: true },
]));

const view = new EditorView({
  state: EditorState.create({
    doc: doc.getText('body').toString(),
    extensions: [
      undoKeys,
      basicSetup,
      LoroExtensions(doc, { ephemeral, user: { name, colorClassName: name === 'A' ? 'user1' : 'user2' } }, undo, (d) => d.getText('body')),
    ],
  }),
  parent: document.getElementById('editor'),
});

addEventListener('offline', () => client.disconnect());
addEventListener('online', () => client.connect());
if (navigator.onLine) client.connect();
if ('serviceWorker' in navigator) navigator.serviceWorker.register('/sw.js');

window.__nisaba = { client, doc, view, undo, ephemeral, docId, cm: { StateEffect, EditorView }, text: () => doc.getText('body').toString(), editorText: () => view.state.doc.toString() };
