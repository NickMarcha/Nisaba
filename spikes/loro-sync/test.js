// End-to-end checks A-F. Run: npm test  (builds the client, starts the server as a child process,
// runs two vault bridges in-process, drives Edge/Chrome headless with playwright-core).
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { chromium } from 'playwright-core';
import { Bridge } from './bridge.js';
import { SyncClient } from './sync-client.js';
import { MANIFEST } from './proto.js';
import { addFile, effectivePaths, entry, newId } from './manifest.js';
import { applyMarkdown, parseMd } from './lib.js';

const PORT = 18790, TOKEN = 'spike-token', HTTP = `http://localhost:${PORT}`, WS = `ws://localhost:${PORT}/ws`;
const TMP = path.resolve('tmp');
const only = process.argv[2]; // e.g. "A" to run only A (setup always runs)
fs.rmSync(TMP, { recursive: true, force: true });
fs.mkdirSync(TMP, { recursive: true });

const results = [];
function check(id, name, ok, detail = '') {
  results.push({ id, name, ok: !!ok, detail });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${id}  ${name}${detail ? '  -- ' + detail : ''}`);
}
const note = (id, name, detail) => { results.push({ id, name, ok: null, detail }); console.log(`INFO  ${id}  ${name}  -- ${detail}`); };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function waitFor(fn, timeout = 10000, every = 5) {
  const t0 = performance.now();
  while (performance.now() - t0 < timeout) {
    try { if (await fn()) return performance.now() - t0; } catch {}
    await sleep(every);
  }
  return false;
}
const median = (a) => { const s = [...a].sort((x, y) => x - y); return s[Math.floor(s.length / 2)]; };
const p95 = (a) => { const s = [...a].sort((x, y) => x - y); return s[Math.min(s.length - 1, Math.floor(s.length * 0.95))]; };
const ms = (x) => `${x.toFixed(1)} ms`;
const count = (s, sub) => s.split(sub).length - 1;

// ---------- server process ----------
let server;
function startServer() {
  return new Promise((resolve) => {
    server = spawn(process.execPath, ['server.js'], { env: { ...process.env, PORT, TOKEN, DATA_DIR: path.join(TMP, 'data') } });
    server.stdout.on('data', (d) => { const s = d.toString(); process.stdout.write('    ' + s); if (s.includes('listening')) resolve(); });
    server.stderr.on('data', (d) => process.stderr.write('    [server err] ' + d));
  });
}
const killServer = () => new Promise((r) => { server.once('exit', r); server.kill('SIGKILL'); });
const api = async (p) => (await fetch(HTTP + p, { headers: { authorization: `Bearer ${TOKEN}` } })).json();
const serverDoc = (ws, id) => api(`/doc?ws=${ws}&id=${id}`);
const stats = (ws) => api(`/stats?ws=${ws}`);

// ---------- setup ----------
await startServer();
const v1 = path.join(TMP, 'v1'), v2 = path.join(TMP, 'v2');
const bridge1 = new Bridge({ dir: v1, url: `${WS}/main`, token: TOKEN, name: 'bridge1' });
await bridge1.start();
await waitFor(() => bridge1.client.online);

const noteBody = ['# Meeting notes', '', 'Line one.', 'Line two.', 'Line three.', '', '## Actions', '', '- call Ana', ''].join('\n');
fs.writeFileSync(path.join(v1, 'note.md'), `---\ntype: note\ntags: [work]\n---\n${noteBody}`);
fs.writeFileSync(path.join(v1, 'big.md'), Array.from({ length: 5000 }, (_, i) => `Line ${i + 1} of a long document, with some text to make it realistic.`).join('\n') + '\n');
const idOf = (p) => Object.entries(bridge1.manifest.getMap('files').toJSON()).find(([, e]) => e.path === p)?.[0];
await waitFor(() => idOf('note.md') && idOf('big.md') && parseMd(fs.readFileSync(path.join(v1, 'note.md'), 'utf8')).props.id);
const NOTE = idOf('note.md'), BIG = idOf('big.md');
check('setup', 'Bridge gave new files an id and wrote it into the frontmatter', parseMd(fs.readFileSync(path.join(v1, 'note.md'), 'utf8')).props.id === NOTE, `note=${NOTE}`);

{ // auth
  const bad = new SyncClient({ url: `${WS}/main`, token: 'wrong', name: 'intruder' });
  let err = null;
  bad.on('error', (e) => (err = e));
  bad.connect();
  await waitFor(() => err);
  check('setup', 'Wrong token is rejected (close code 4001)', err === 'auth' && !bad.online);
}

const browser = await chromium.launch({ channel: process.env.BROWSER ?? 'msedge', headless: true });
const ctx1 = await browser.newContext(), ctx2 = await browser.newContext(), ctx3 = await browser.newContext();
const url = (doc, name) => `${HTTP}/?ws=main&doc=${doc}&name=${name}&token=${TOKEN}`;
async function open(ctx, doc, name) {
  const page = await ctx.newPage();
  page.on('pageerror', (e) => console.log(`    [${name} pageerror] ${e.message}`));
  page.on('console', (m) => m.type() === 'error' && console.log(`    [${name} console.error] ${m.text().slice(0, 200)}`));
  await page.goto(url(doc, name));
  await page.waitForFunction(() => window.__nisaba?.client.online && window.__nisaba.editorText() === window.__nisaba.text() && window.__nisaba.text().length > 0, null, { timeout: 15000 });
  return page;
}
const T = (p) => p.evaluate(() => __nisaba.text());
const E = (p) => p.evaluate(() => __nisaba.editorText());
async function converged(pages, expectDisk = null) {
  const ts = await Promise.all(pages.map(T)), es = await Promise.all(pages.map(E));
  if (!ts.every((t) => t === ts[0]) || !es.every((e) => e === ts[0])) return false;
  if (expectDisk) { const f = fs.readFileSync(expectDisk, 'utf8'); if (parseMd(f).body !== ts[0]) return false; }
  return ts[0];
}
const diskPathOf = (bridge, id) => path.join(bridge.dir, effectivePaths(bridge.manifest)[id]);

const p1 = await open(ctx1, NOTE, 'A');
const p2 = await open(ctx2, NOTE, 'B');
const run = (s) => !only || only.includes(s);

// ---------- A. Editor ----------
if (run('A')) {
  await p1.click('.cm-content'); await p1.keyboard.press('Control+Home');
  await p2.click('.cm-content'); await p2.keyboard.press('Control+End');
  await Promise.all([p1.keyboard.type('A-start ', { delay: 25 }), p2.keyboard.type('B-end ', { delay: 25 })]);
  await waitFor(() => converged([p1, p2]));
  let t = await converged([p1, p2]);
  check('A1', 'Typing at different places converges', t && t.startsWith('A-start # Meeting') && t.endsWith('B-end '), JSON.stringify(t.slice(0, 20)) + ' ... ' + JSON.stringify(t.slice(-12)));

  await p1.keyboard.press('Control+End'); await p1.keyboard.press('Enter');
  await waitFor(() => converged([p1, p2]));
  for (const p of [p1, p2]) await p.keyboard.press('Control+End');
  await Promise.all([p1.keyboard.type('xxxxxxxx', { delay: 30 }), p2.keyboard.type('YYYYYYYY', { delay: 30 })]);
  await waitFor(() => converged([p1, p2]));
  t = await converged([p1, p2]);
  const tail = t ? t.split('\n').slice(-3).join('\\n') : '';
  check('A2', 'Typing at the same spot at the same time converges, no lost or extra characters',
    t && count(t, 'x') === 8 && count(t, 'Y') === 8, `last lines: "${tail}"`);

  // remote cursor (loro-codemirror renders .loro-cursor in a layer)
  await p1.keyboard.press('Control+Home');
  const cur2 = await waitFor(() => p2.locator('.loro-cursor').count().then((n) => n > 0), 3000);
  const label = cur2 !== false ? await p2.locator('.loro-cursor').first().evaluate((el) => el.className + ' / ' + el.textContent) : '';
  check('A3', 'Remote cursor is rendered in the other page (.loro-cursor)', cur2 !== false, label);

  // undo only undoes own typing
  await p1.keyboard.press('Control+End'); await p1.keyboard.press('Enter');
  await p1.keyboard.type('UNDO-ME');
  await sleep(1200); // UndoManager merges edits within 1 s into one step
  await p2.keyboard.press('Control+End'); await p2.keyboard.type(' KEEP-B');
  await waitFor(async () => (await T(p1)).includes('KEEP-B'));
  const beforeUndo = await T(p1);
  await p1.keyboard.press('Control+z');
  await waitFor(async () => !(await T(p2)).includes('UNDO-ME'), 3000);
  await waitFor(() => converged([p1, p2]));
  t = await converged([p1, p2]);
  const dbg = t ? JSON.stringify(t.split('\n').slice(-2)) : `NOT CONVERGED p1 doc=${JSON.stringify((await T(p1)).slice(-30))} p1 view=${JSON.stringify((await E(p1)).slice(-30))} p2 doc=${JSON.stringify((await T(p2)).slice(-30))} p2 view=${JSON.stringify((await E(p2)).slice(-30))}`;
  check('A4', 'Undo in page 1 removes only page 1\'s typing (Enter + UNDO-ME were one undo step)', t && !t.includes('UNDO-ME') && t.includes('KEEP-B') && t === beforeUndo.replace('\nUNDO-ME', ''), dbg);

  // latency: local keystroke -> CodeMirror update (Loro commit included) -> next frame, 5,000-line doc
  const p3 = await open(ctx3, BIG, 'C');
  await p3.evaluate(() => {
    const { view, cm } = __nisaba;
    window.__lat = { keys: [], upd: [], frame: [] };
    addEventListener('keydown', (e) => e.key.length === 1 && __lat.keys.push(performance.now()), true);
    view.dispatch({ effects: cm.StateEffect.appendConfig.of(cm.EditorView.updateListener.of((u) => {
      if (!u.docChanged || u.transactions.some((tr) => tr.annotation && !tr.isUserEvent('input'))) return;
      __lat.upd.push(performance.now());
      requestAnimationFrame(() => __lat.frame.push(performance.now()));
    })) });
    view.dispatch({ selection: { anchor: view.state.doc.line(2500).from }, scrollIntoView: true });
    view.focus();
  });
  await p3.keyboard.type('latency test typing in the middle of a big doc ', { delay: 30 });
  await sleep(200);
  const lat = await p3.evaluate(() => __lat);
  const n = Math.min(lat.keys.length, lat.upd.length, lat.frame.length);
  const upd = lat.upd.slice(0, n).map((x, i) => x - lat.keys[i]), frame = lat.frame.slice(0, n).map((x, i) => x - lat.keys[i]);
  const lines = await p3.evaluate(() => __nisaba.view.state.doc.lines);
  check('A5', `Local keystroke latency, ${lines}-line doc`, n > 40 && median(frame) < 50,
    `keydown->update median ${ms(median(upd))}, p95 ${ms(p95(upd))}; keydown->next frame median ${ms(median(frame))}, p95 ${ms(p95(frame))} (n=${n})`);

  // remote latency: p1 types, p2 shows it. Same machine clock via timeOrigin + now.
  const install = (p) => p.evaluate(() => {
    const { view, cm } = __nisaba;
    const now = () => Date.now(); // performance.timeOrigin differs between renderer processes by up to ~100 ms
    window.__rl = { keys: [], local: [], remote: [] };
    addEventListener('keydown', (e) => e.key.length === 1 && __rl.keys.push(now()), true);
    view.dispatch({ effects: cm.StateEffect.appendConfig.of(cm.EditorView.updateListener.of((u) => {
      if (!u.docChanged) return;
      const remote = u.transactions.some((tr) => !tr.isUserEvent('input') && !tr.isUserEvent('delete'));
      (remote ? __rl.remote : __rl.local).push({ t: now(), len: __nisaba.doc.getText('body').length });
    })) });
  });
  await install(p1); await install(p2);
  await p1.keyboard.press('Control+End');
  await p1.keyboard.type('remote latency probe text', { delay: 50 });
  await sleep(300);
  const a = await p1.evaluate(() => __rl), b = await p2.evaluate(() => __rl);
  const rl = a.local.map((l, i) => { const r = b.remote.find((x) => x.len >= l.len); return r ? r.t - a.keys[i] : null; }).filter((x) => x !== null);
  check('A6', 'Remote latency over localhost (page A keydown -> page B editor updated; Date.now, 1 ms resolution)', rl.length >= 20 && median(rl) < 100,
    `median ${ms(median(rl))}, p95 ${ms(p95(rl))} (n=${rl.length})`);
  await p3.close();
}

// ---------- B. Offline browser ----------
if (run('B')) {
  await p1.evaluate(() => navigator.serviceWorker.ready);
  await ctx1.setOffline(true);
  const wentOffline = await waitFor(() => p1.evaluate(() => !__nisaba.client.online), 3000);
  check('B0', 'Page 1 notices it is offline (window "offline" event closes the socket)', wentOffline !== false);
  await p1.click('.cm-content'); await p1.keyboard.press('Control+End');
  await p1.keyboard.type(' OFFLINE-A');
  await p2.click('.cm-content'); await p2.keyboard.press('Control+Home');
  await p2.keyboard.type('ONLINE-B ');
  await sleep(300); // let the 50 ms IndexedDB write finish
  let reloaded = true;
  try { await p1.reload(); } catch (e) { reloaded = false; console.log('    reload failed:', e.message); }
  const back = reloaded && (await waitFor(() => p1.evaluate(() => window.__nisaba && __nisaba.editorText().includes('OFFLINE-A')), 5000));
  const offlineStill = reloaded && (await p1.evaluate(() => !__nisaba.client.online).catch(() => false));
  check('B1', 'Offline reload: text typed offline is still there (app shell from service worker, doc from IndexedDB)', back !== false && offlineStill,
    reloaded ? `restored in ${back === false ? '-' : ms(back)}` : 'page did not load offline');
  const t2 = await T(p2);
  check('B2', 'Page 2 kept editing online meanwhile and does not see page 1\'s offline text', t2.includes('ONLINE-B') && !t2.includes('OFFLINE-A'));
  await ctx1.setOffline(false);
  const conv = await waitFor(async () => { const t = await converged([p1, p2]); return t && t.includes('OFFLINE-A') && t.includes('ONLINE-B'); });
  const t = await converged([p1, p2]);
  check('B3', 'Back online: both pages converge with both edits', conv !== false && count(t, 'OFFLINE-A') === 1 && count(t, 'ONLINE-B') === 1, conv !== false ? `after ${ms(conv)}` : '');
}

// ---------- C. Vault bridge ----------
const notePath = () => diskPathOf(bridge1, NOTE);
if (run('C')) {
  await p2.click('.cm-content'); await p2.keyboard.press('Control+End');
  const lat = [];
  for (let i = 0; i < 10; i++) {
    const mark = ` disk${i}`;
    const t0 = performance.now();
    await p2.keyboard.type(mark);
    await waitFor(() => fs.readFileSync(notePath(), 'utf8').includes(mark), 5000, 1);
    lat.push(performance.now() - t0);
  }
  check('C1', 'Editor change appears in the .md file on disk', median(lat) < 200, `N = median ${ms(median(lat))}, max ${ms(Math.max(...lat))} (keystroke -> file contains it; bridge debounce 5 ms)`);

  // An agent reads the file, the browser keeps typing (so the file changes under the agent), the agent writes
  // its edited copy of what it read, with CRLF and a frontmatter change.
  await waitFor(() => converged([p1, p2], notePath()));
  const before1 = (await stats('main')).byClient.bridge1 ?? 0;
  await p1.click('.cm-content'); await p1.keyboard.press('Control+Home');
  const typing = p1.keyboard.type('CONCURRENT-EDIT-FROM-BROWSER ', { delay: 20 });
  await sleep(150);
  const agentRead = fs.readFileSync(notePath(), 'utf8');
  await sleep(250); // browser keeps typing; the bridge rewrites the file several times
  const agentWrite = agentRead.replace('Line two.', 'Line two, rewritten by the agent.').replace('type: note', 'type: note\nstatus: done')
    .replace(/\n?$/, '\n\n## Added by agent\n\nAgent paragraph.\n').replace(/\n/g, '\r\n');
  fs.writeFileSync(notePath(), agentWrite);
  await typing;
  const ok = await waitFor(async () => { const t = await converged([p1, p2], notePath()); return t && t.includes('Agent paragraph.') && t.includes('rewritten by the agent'); });
  const t = await converged([p1, p2]);
  const disk = fs.readFileSync(notePath(), 'utf8');
  check('C2', 'External CRLF overwrite (agent) shows up in the browser, browser typing during the agent\'s read-write gap kept',
    ok !== false && count(t, 'CONCURRENT-EDIT-FROM-BROWSER ') === 1 && count(t, 'Agent paragraph.') === 1 && count(t, 'Line two') === 1,
    `line 1: "${t.split('\n')[0].slice(0, 60)}"`);
  check('C2b', 'Agent\'s frontmatter change kept, file on disk has LF endings again after the next projection', parseMd(disk).props.status === 'done' && !disk.includes('\r'));
  const editorsMatch = (await E(p1)) === (await T(p1)) && (await E(p2)) === (await T(p2));
  check('C2c', 'Editor views match their Loro docs after an import that touched body and props together', editorsMatch);

  // echo loop: typing in the browser makes the bridge write files, but those writes must not come back as updates
  await sleep(500);
  const mid = (await stats('main')).byClient.bridge1 ?? 0;
  const writesBefore = bridge1.writes;
  await p2.keyboard.press('Control+End'); await p2.keyboard.type(' echo-check-20chars!', { delay: 10 });
  await sleep(1000);
  const after = await stats('main');
  check('C3', 'Bridge writing its own projection does not cause a loop', (after.byClient.bridge1 ?? 0) === mid,
    `bridge1 sent ${mid - before1} update(s) for the agent edit, then 0 during 20 keystrokes while writing the file ${bridge1.writes - writesBefore} times`);

  // rename on disk
  const entriesBefore = Object.keys(bridge1.manifest.getMap('files').toJSON()).length;
  fs.renameSync(notePath(), path.join(v1, 'renamed.md'));
  const renamed = await waitFor(async () => (await serverDoc('main', MANIFEST)).files[NOTE].path === 'renamed.md');
  const shown = await waitFor(async () => (await p1.textContent('#path')) === 'renamed.md' && (await p2.textContent('#path')) === 'renamed.md');
  const m = await serverDoc('main', MANIFEST);
  check('C4', 'Rename on disk -> manifest path change, same id, browsers show the new path',
    renamed !== false && shown !== false && Object.keys(m.files).length === entriesBefore && !m.files[NOTE].deleted, `${ms(renamed)} to server, ${ms(shown)} to both browsers`);

  // copy on disk
  fs.copyFileSync(path.join(v1, 'renamed.md'), path.join(v1, 'renamed copy.md'));
  const copied = await waitFor(() => { const id = parseMd(fs.readFileSync(path.join(v1, 'renamed copy.md'), 'utf8')).props.id; return id && id !== NOTE; });
  const copyId = parseMd(fs.readFileSync(path.join(v1, 'renamed copy.md'), 'utf8')).props.id;
  await waitFor(async () => (await serverDoc('main', MANIFEST)).files[copyId]);
  const m2 = await serverDoc('main', MANIFEST);
  check('C5', 'Copy on disk gets a new id; original keeps its id and path',
    copied !== false && m2.files[copyId]?.path === 'renamed copy.md' && m2.files[NOTE].path === 'renamed.md' && parseMd(fs.readFileSync(path.join(v1, 'renamed.md'), 'utf8')).props.id === NOTE,
    `copy id ${copyId}`);

  // two devices offline each create untitled.md
  const bridge2 = new Bridge({ dir: v2, url: `${WS}/main`, token: TOKEN, name: 'bridge2' });
  globalThis.bridge2 = bridge2;
  await bridge2.start();
  await waitFor(() => fs.existsSync(path.join(v2, 'renamed.md')) && fs.existsSync(path.join(v2, 'renamed copy.md')));
  bridge1.client.disconnect(); bridge2.client.disconnect();
  fs.writeFileSync(path.join(v1, 'untitled.md'), 'Written on device 1\n');
  await sleep(5); // ids are time-ordered; make the order deterministic
  fs.writeFileSync(path.join(v2, 'untitled.md'), 'Written on device 2\n');
  await waitFor(() => parseMd(fs.readFileSync(path.join(v1, 'untitled.md'), 'utf8')).props.id && parseMd(fs.readFileSync(path.join(v2, 'untitled.md'), 'utf8')).props.id);
  bridge1.client.connect(); bridge2.client.connect();
  const files = (dir) => fs.readdirSync(dir).filter((f) => f.startsWith('untitled')).sort();
  const both = await waitFor(() => files(v1).length === 2 && files(v2).length === 2);
  const read = (dir, f) => fs.readFileSync(path.join(dir, f), 'utf8');
  const sameAcross = files(v1).every((f) => read(v1, f) === read(v2, f));
  const ids = files(v1).map((f) => parseMd(read(v1, f)).props.id);
  check('C6', 'Two offline devices both create untitled.md: both kept, different ids, non-colliding paths, same on both disks',
    both !== false && sameAcross && ids[0] !== ids[1] && files(v1).join('|') === 'untitled (2).md|untitled.md',
    files(v1).map((f) => `${f}: "${parseMd(read(v1, f)).body.trim()}"`).join(', '));
}

// ---------- D. Delete vs edit ----------
if (run('D')) {
  const bridge2 = globalThis.bridge2;
  fs.writeFileSync(path.join(v1, 'target.md'), 'Draft that will be deleted on device 1.\n');
  await waitFor(() => fs.existsSync(path.join(v2, 'target.md')) && parseMd(fs.readFileSync(path.join(v2, 'target.md'), 'utf8')).props.id);
  const TID = parseMd(fs.readFileSync(path.join(v2, 'target.md'), 'utf8')).props.id;
  bridge2.client.disconnect();
  fs.appendFileSync(path.join(v2, 'target.md'), 'Added on device 2 while offline.\n');
  await waitFor(() => bridge2.events.some((e) => e.type === 'import' && e.id === TID && e.changed));
  fs.unlinkSync(path.join(v1, 'target.md'));
  const del = await waitFor(async () => (await serverDoc('main', MANIFEST)).files[TID].deleted === true);
  check('D0', 'Delete on device 1 reaches the server as a manifest tombstone', del !== false);
  bridge2.client.connect();
  const back = await waitFor(() => fs.existsSync(path.join(v1, 'target.md')) && fs.readFileSync(path.join(v1, 'target.md'), 'utf8').includes('Added on device 2'));
  const m = await serverDoc('main', MANIFEST);
  const notices = bridge1.notices();
  check('D1', 'Device 2 reconnects: the file comes back on device 1 with the offline edit (edits beat deletes)', back !== false && !m.files[TID].deleted && fs.existsSync(path.join(v2, 'target.md')));
  check('D2', 'The restore is recorded in the manifest so the UI can show a notice', !!m.files[TID].restoredAfterDelete && notices.some((n) => n.id === TID), JSON.stringify(m.files[TID].restoredAfterDelete));

  // Reverse order: the deleting device is the one offline; the edit reached the server first.
  fs.writeFileSync(path.join(v1, 'target2.md'), 'Second draft.\n');
  await waitFor(() => fs.existsSync(path.join(v2, 'target2.md')) && parseMd(fs.readFileSync(path.join(v2, 'target2.md'), 'utf8')).props.id);
  const T2 = parseMd(fs.readFileSync(path.join(v2, 'target2.md'), 'utf8')).props.id;
  bridge1.client.disconnect();
  fs.unlinkSync(path.join(v1, 'target2.md'));
  await waitFor(() => bridge1.events.some((e) => e.type === 'delete' && e.id === T2));
  fs.appendFileSync(path.join(v2, 'target2.md'), 'Edited online on device 2.\n');
  await waitFor(async () => (await serverDoc('main', T2))?.body.includes('Edited online'));
  bridge1.client.connect();
  const back2 = await waitFor(() => fs.existsSync(path.join(v1, 'target2.md')) && fs.readFileSync(path.join(v1, 'target2.md'), 'utf8').includes('Edited online'));
  const m3 = await serverDoc('main', MANIFEST);
  check('D3', 'Offline delete arriving after an online edit: file restored on both devices, notice recorded',
    back2 !== false && !m3.files[T2].deleted && !!m3.files[T2].restoredAfterDelete && fs.existsSync(path.join(v2, 'target2.md')));
}

// ---------- G. Same pre-existing file (with id) appears on two devices before either syncs ----------
if (run('G') && globalThis.bridge2) {
  const bridge2 = globalThis.bridge2;
  bridge1.client.disconnect(); bridge2.client.disconnect();
  const shared = '---\nid: from-git-0001\ntitle: Cloned\n---\n# Cloned from git\n\nSame bytes on both machines.\n';
  fs.writeFileSync(path.join(v1, 'cloned.md'), shared);
  fs.writeFileSync(path.join(v2, 'cloned.md'), shared);
  const differ = '---\nid: from-git-0002\n---\nVersion A of a file that differs between clones.\n';
  fs.writeFileSync(path.join(v1, 'cloned-differs.md'), differ);
  fs.writeFileSync(path.join(v2, 'cloned-differs.md'), differ.replace('Version A', 'Version B'));
  await waitFor(() => ['from-git-0001', 'from-git-0002'].every((id) => bridge1.client.docs.has(id) && bridge2.client.docs.has(id)));
  bridge1.client.connect(); bridge2.client.connect();
  await waitFor(() => bridge1.client.online && bridge2.client.online);
  await sleep(300);
  const body = (await serverDoc('main', 'from-git-0001')).body;
  check('G1', 'Identical file with the same id adopted on two offline devices: deterministic seed, body not doubled',
    count(body, '# Cloned from git') === 1 && fs.readFileSync(path.join(v1, 'cloned.md'), 'utf8') === fs.readFileSync(path.join(v2, 'cloned.md'), 'utf8'), JSON.stringify(body));
  const body2 = (await serverDoc('main', 'from-git-0002')).body;
  note('G2', 'Same id, different content on two devices (not solved)', `merged body: ${JSON.stringify(body2)}`);
}

// ---------- E. Reconnect at scale ----------
if (run('E')) {
  const N = 5000;
  const body = (i) => `# Note ${i}\n\n` + 'Some paragraph text about the topic of this note, long enough to be realistic. '.repeat(20) + '\n';
  const seeder = new SyncClient({ url: `${WS}/scale`, token: TOKEN, name: 'seeder' });
  let t0 = performance.now();
  for (let i = 0; i < N; i++) {
    const id = newId() + i;
    applyMarkdown(seeder.doc(id), `---\nid: ${id}\n---\n${body(i)}`);
    seeder.doc(id).commit();
    addFile(seeder.manifest, id, `note-${i}.md`);
  }
  seeder.manifest.commit();
  const buildMs = performance.now() - t0;
  t0 = performance.now();
  seeder.connect();
  await waitFor(() => seeder.online, 120000);
  note('E0', 'Seed 5,000 docs (~1.7 KB each) from one client in one push', `build ${ms(buildMs)}, upload ${ms(performance.now() - t0)}, ${(seeder.stats.bytesOut / 1e6).toFixed(1)} MB out`);

  const c = new SyncClient({ url: `${WS}/scale`, token: TOKEN, name: 'laptop' });
  t0 = performance.now();
  c.connect();
  await waitFor(() => c.online, 120000);
  note('E1', 'Fresh client, first full sync of 5,000 docs', `${ms(performance.now() - t0)}, ${(c.stats.bytesIn / 1e6).toFixed(1)} MB in, ${c.stats.msgsIn} msgs in / ${c.stats.msgsOut} out`);
  c.disconnect();
  const ids = [...seeder.docs.keys()].filter((id) => id !== MANIFEST);
  const changed = ids.filter((_, i) => i % 250 === 0).slice(0, 20);
  const s0 = (await stats('scale')).updatesIn;
  for (const id of changed) { seeder.doc(id).getText('body').insert(0, 'Edited while laptop was away. '); seeder.doc(id).commit(); }
  await waitFor(async () => (await stats('scale')).updatesIn === s0 + 20);
  const snap = { ...c.stats };
  t0 = performance.now();
  c.connect();
  await waitFor(() => c.online, 60000);
  const reconnectMs = performance.now() - t0;
  const inB = c.stats.bytesIn - snap.bytesIn, outB = c.stats.bytesOut - snap.bytesOut;
  const msgs = (c.stats.msgsIn - snap.msgsIn) + (c.stats.msgsOut - snap.msgsOut);
  const allSame = changed.every((id) => c.doc(id).getText('body').toString() === seeder.doc(id).getText('body').toString());
  check('E2', 'Reconnect after 20 of 5,000 docs changed: one batch, all 20 changes arrive',
    allSame && msgs <= 4, `${ms(reconnectMs)} (handshake ${c.lastHandshakeMs} ms), ${(outB / 1024).toFixed(0)} KB up (hello with 5,001 version vectors), ${(inB / 1024).toFixed(1)} KB down, ${msgs} messages total`);
  seeder.disconnect();
  globalThis.scaleClient = c;
}

// ---------- F. Server restart ----------
if (run('F')) {
  await waitFor(() => converged([p1, p2], notePath()));
  const before = await stats('main');
  await killServer();
  const off = await waitFor(() => p1.evaluate(() => !__nisaba.client.online), 3000);
  await p1.click('.cm-content'); await p1.keyboard.press('Control+End');
  await p1.keyboard.type(' WHILE-DOWN');
  fs.appendFileSync(notePath(), '\nDisk edit while the server was down.\n');
  await sleep(300);
  const tDown = performance.now();
  await startServer();
  const back = await waitFor(async () => (await p1.evaluate(() => __nisaba.client.online)) && (await p2.evaluate(() => __nisaba.client.online)) && bridge1.client.online);
  const conv = await waitFor(async () => { const t = await converged([p1, p2], notePath()); return t && t.includes('WHILE-DOWN') && t.includes('Disk edit while'); });
  const t = await converged([p1, p2], notePath());
  const sdoc = await serverDoc('main', NOTE);
  check('F1', 'Server killed and restarted: clients reconnect and converge, offline edits from browser and disk kept once',
    off !== false && back !== false && conv !== false && count(t, 'WHILE-DOWN') === 1 && count(t, 'Disk edit while the server was down.') === 1 && sdoc.body === t,
    `clients back ${ms(back)} after restart`);
  const pre = { note: JSON.stringify(sdoc), manifest: JSON.stringify(await serverDoc('main', MANIFEST)), st: await stats('main') };
  await killServer();
  await startServer();
  const post = { note: JSON.stringify(await serverDoc('main', NOTE)), manifest: JSON.stringify(await serverDoc('main', MANIFEST)), st: await stats('main') };
  check('F2', 'SQLite reload: docs and manifest identical after a second kill/restart',
    pre.note === post.note && pre.manifest === post.manifest && pre.st.docs === post.st.docs,
    `main: ${post.st.docs} docs, ${post.st.rows} update rows, loaded in ${post.st.loadMs} ms (docs before first kill: ${before.docs})`);
  if (globalThis.scaleClient) {
    const s = await stats('scale');
    note('F3', 'Reload of the 5,000-doc workspace from SQLite', `${s.docs} docs, ${s.rows} rows, ${s.loadMs} ms`);
  }
  await waitFor(() => converged([p1, p2], notePath()));
  check('F4', 'Still in sync after the second restart', !!(await converged([p1, p2], notePath())));
}

// ---------- done ----------
await browser.close();
await bridge1.stop();
await globalThis.bridge2?.stop();
globalThis.scaleClient?.disconnect();
await killServer();
const failed = results.filter((r) => r.ok === false).length;
console.log(`\n${results.filter((r) => r.ok).length} passed, ${failed} failed`);
fs.writeFileSync('results.json', JSON.stringify(results, null, 2));
process.exit(failed ? 1 : 0);
