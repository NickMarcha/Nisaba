// Sync server (Node stand-in for the planned Rust/Axum server; tests semantics and protocol only).
// One SQLite file per workspace; each row is one Loro update for one doc. Docs live in memory.
//   PORT (18788), TOKEN (dev-token), DATA_DIR (./data)
//   ws://host/ws/<workspace>, static files from ./public, GET /stats?ws=, GET /doc?ws=&id=
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { WebSocketServer } from 'ws';
import { LoroDoc, VersionVector } from 'loro-crdt';
import { encode, decode, MANIFEST, PROTOCOL_VERSION } from './proto.js';
import { files } from './manifest.js';

const PORT = +(process.env.PORT ?? 18788);
const TOKEN = process.env.TOKEN ?? 'dev-token';
const DATA_DIR = process.env.DATA_DIR ?? './data';
const PUBLIC = path.join(import.meta.dirname, 'public');
fs.mkdirSync(DATA_DIR, { recursive: true });

const workspaces = new Map();

function openWorkspace(name) {
  if (workspaces.has(name)) return workspaces.get(name);
  const t0 = performance.now();
  const db = new DatabaseSync(path.join(DATA_DIR, `${name}.db`));
  db.exec(`PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
    CREATE TABLE IF NOT EXISTS updates (seq INTEGER PRIMARY KEY AUTOINCREMENT, doc TEXT NOT NULL, data BLOB NOT NULL);`);
  const ws = { name, db, docs: new Map(), conns: new Set(), insert: db.prepare('INSERT INTO updates (doc, data) VALUES (?, ?)'),
    stats: { updatesIn: 0, byClient: {}, resurrections: 0, loadMs: 0, rows: 0 } };
  const grouped = new Map();
  for (const r of db.prepare('SELECT doc, data FROM updates ORDER BY seq').iterate()) {
    if (!grouped.has(r.doc)) grouped.set(r.doc, []);
    grouped.get(r.doc).push(r.data);
    ws.stats.rows++;
  }
  for (const [id, list] of grouped) getDoc(ws, id).importBatch(list);
  getDoc(ws, MANIFEST);
  ws.stats.loadMs = Math.round(performance.now() - t0);
  workspaces.set(name, ws);
  console.log(`[server] workspace ${name}: ${grouped.size} docs, ${ws.stats.rows} rows, loaded in ${ws.stats.loadMs} ms`);
  return ws;
}

function getDoc(ws, id) {
  let d = ws.docs.get(id);
  if (!d) { d = new LoroDoc(); ws.docs.set(id, d); }
  return d;
}

const subscribed = (conn, id) => id === MANIFEST || conn.subscribe === 'all' || conn.subscribe.includes(id);

function broadcast(ws, from, id, header, blob) {
  const msg = encode(header, [blob]);
  for (const c of ws.conns) if (c !== from && c.authed && subscribed(c, id)) c.sock.send(msg);
}

/** Import an update, store it, fan it out. Returns false if it added nothing. */
function applyUpdate(ws, conn, id, bytes) {
  const doc = getDoc(ws, id);
  const before = doc.oplogVersion();
  doc.import(bytes);
  if (doc.oplogVersion().compare(before) === 0) return false;
  ws.insert.run(id, bytes);
  ws.stats.updatesIn++;
  if (conn) ws.stats.byClient[conn.name] = (ws.stats.byClient[conn.name] ?? 0) + 1;
  broadcast(ws, conn, id, { t: 'update', id }, bytes);
  checkEditBeatsDelete(ws, id === MANIFEST ? Object.keys(files(ws.docs.get(MANIFEST)).toJSON()) : [id]);
  return true;
}

/**
 * Edits beat deletes: a file marked deleted comes back if its doc has ops the deleter had not seen.
 * The server writes the restore into the manifest (with a notice) and sends it to everyone.
 */
function checkEditBeatsDelete(ws, ids) {
  const manifest = getDoc(ws, MANIFEST);
  const before = manifest.oplogVersion();
  for (const id of ids) {
    const e = files(manifest).get(id);
    if (!e || !e.get('deleted') || !ws.docs.has(id)) continue;
    const seen = VersionVector.parseJSON(new Map(Object.entries(e.get('deletedAtVersion') ?? {})));
    const cmp = ws.docs.get(id).oplogVersion().compare(seen);
    if (cmp === 0 || cmp === -1) continue;
    e.set('deleted', false);
    e.set('restoredAfterDelete', { at: new Date().toISOString(), reason: 'edited while the delete was happening', deletedAtVersion: e.get('deletedAtVersion') });
    ws.stats.resurrections++;
  }
  manifest.commit({ message: 'server: edits beat deletes' });
  if (manifest.oplogVersion().compare(before) !== 0) {
    const bytes = manifest.export({ mode: 'update', from: before });
    ws.insert.run(MANIFEST, bytes);
    broadcast(ws, null, MANIFEST, { t: 'update', id: MANIFEST }, bytes);
  }
}

function onHello(ws, conn, h, blobs) {
  conn.name = h.name ?? 'anon';
  conn.subscribe = h.subscribe ?? 'all';
  const clientVV = new Map(h.docs.map((id, i) => [id, VersionVector.decode(blobs[i])]));
  const scope = new Set(conn.subscribe === 'all' ? [...ws.docs.keys(), ...clientVV.keys()] : [MANIFEST, ...conn.subscribe]);
  const updates = [], updBlobs = [], need = [], needBlobs = [];
  for (const id of scope) {
    const doc = ws.docs.get(id);
    const cv = clientVV.get(id);
    if (!doc || doc.oplogVersion().length() === 0) { if (cv) { need.push(id); needBlobs.push(new VersionVector(null).encode()); } continue; }
    if (!cv) { updates.push(id); updBlobs.push(doc.export({ mode: 'update' })); continue; }
    const cmp = doc.oplogVersion().compare(cv);
    if (cmp === 1 || cmp === undefined) { updates.push(id); updBlobs.push(doc.export({ mode: 'update', from: cv })); }
    if (cmp === -1 || cmp === undefined) { need.push(id); needBlobs.push(doc.oplogVersion().encode()); }
  }
  conn.sock.send(encode({ t: 'sync', updates, need }, [...updBlobs, ...needBlobs]));
}

function onMessage(ws, conn, data) {
  const { header: h, blobs } = decode(data);
  if (h.v !== PROTOCOL_VERSION) return conn.sock.close(4002, `protocol v${h.v} not supported`);
  if (!conn.authed) {
    if (h.t !== 'hello' || h.token !== TOKEN) return conn.sock.close(4001, 'bad token');
    conn.authed = true;
    return onHello(ws, conn, h, blobs);
  }
  if (h.t === 'push') {
    h.updates.forEach((id, i) => applyUpdate(ws, conn, id, blobs[i]));
    conn.ready = true;
    conn.sock.send(encode({ t: 'ready' }));
  } else if (h.t === 'update') {
    applyUpdate(ws, conn, h.id, blobs[0]);
  } else if (h.t === 'eph') {
    broadcast(ws, conn, h.id, { t: 'eph', id: h.id }, blobs[0]);
  }
}

const server = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://x');
  if (url.pathname === '/stats' || url.pathname === '/doc') {
    if (req.headers.authorization !== `Bearer ${TOKEN}`) { res.writeHead(401); return res.end(); }
    const ws = openWorkspace(url.searchParams.get('ws'));
    res.writeHead(200, { 'content-type': 'application/json' });
    if (url.pathname === '/stats') return res.end(JSON.stringify({ ...ws.stats, docs: ws.docs.size, conns: ws.conns.size }));
    const doc = ws.docs.get(url.searchParams.get('id'));
    return res.end(JSON.stringify(doc ? doc.toJSON() : null));
  }
  const file = path.join(PUBLIC, url.pathname === '/' ? 'index.html' : path.normalize(url.pathname));
  if (!file.startsWith(PUBLIC) || !fs.existsSync(file)) { res.writeHead(404); return res.end(); }
  const type = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css' }[path.extname(file)] ?? 'application/octet-stream';
  res.writeHead(200, { 'content-type': type, 'cache-control': 'no-cache' });
  fs.createReadStream(file).pipe(res);
});

const wss = new WebSocketServer({ server, maxPayload: 256 * 1024 * 1024 });
wss.on('connection', (sock, req) => {
  const m = req.url.match(/^\/ws\/([\w-]+)$/);
  if (!m) return sock.close(4004, 'no workspace');
  const ws = openWorkspace(m[1]);
  const conn = { sock, authed: false, ready: false, subscribe: [] };
  ws.conns.add(conn);
  sock.on('message', (data) => {
    try { onMessage(ws, conn, data); } catch (e) { console.error('[server]', e); }
  });
  sock.on('close', () => ws.conns.delete(conn));
});

server.listen(PORT, () => console.log(`[server] listening on ${PORT}`));
