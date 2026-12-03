// End-to-end checks for the web client against a real nisaba-server in vault mode.
//
//   npm run test:e2e -w @nisaba/web            build the server and the web client, run everything
//   SKIP_BUILD=1 node tests/run.ts M A         only some sections (setup always runs)
//   node tests/run.ts --desktop                the server as the desktop app runs it (apps/desktop/src-tauri/examples/serve.rs),
//                                              with the page on another origin like the app's window (npm run test:desktop)
//   BROWSER=chrome node tests/run.ts           a Playwright channel (default: msedge on Windows, chrome elsewhere);
//                                              CHROME_PATH=/path/to/chrome for an executable. See launchBrowser().
//
// Sections:
//   M  the TypeScript doc model against the server's Rust projection, list order included (Node clients, no browser)
//   A  editor: concurrent typing, remote cursors, undo (spike checks A1-A4)
//   B  offline: reload offline keeps text, reconnect converges (B0-B3)
//   C  editor stays equal to the doc after an import that changed body and properties (C2c)
//   V  vault: browser edit -> .md on disk, disk edit -> browser, properties both ways
//   D  create, rename and delete from the UI
//   I  offline index: search, backlinks, updates from the browser and from disk
//   W  schemas and views: properties form, table, kanban, calendar, saved view files, offline, dark native controls
//   T  one writing tab per browser
//   S  settings: vault status, held-back mass deletes restored and confirmed from the UI, agent tokens for /mcp
//   P  2,000-row table: first sync, index build, render time
//   H  history: sessions by author, restore a property and lines, named versions
//   R  changes since you were last here: marker, Changes tab, after a reload
//   N  merge notices: a property and a line both sides changed offline, dismiss, use one side's version
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { parse as parseYaml } from 'yaml';
import type { Browser, BrowserContext, Page } from 'playwright-core';
import type { LoroDoc } from 'loro-crdt';
import { SyncClient } from '../src/sync/client.ts';
import { MemoryStorage } from '../src/sync/store.ts';
import { Vault } from '../src/sync/vault.ts';
import { keyOrder, readProps, type Props } from '../src/sync/docmodel.ts';
import { readPeers } from '../src/sync/manifest.ts';
import { readNotices } from '../src/sync/notices.ts';
import { planList, type ListEntry } from '../src/sync/order.ts';
import {
  DESKTOP_CRATE,
  SERVER_CRATE,
  WEB_DIR,
  Server,
  check,
  count,
  freePort,
  launchBrowser,
  ms,
  readIfExists,
  results,
  run,
  sleep,
  splitFile,
  waitFor,
} from './harness.ts';

const args = process.argv.slice(2);
const DESKTOP = args.includes('--desktop');
const only = args.filter((a) => !a.startsWith('--')).join('');
const want = (s: string) => !only || only.includes(s);
const TOKEN = 'e2e-token';
const t0 = performance.now();

if (!process.env.SKIP_BUILD) {
  console.log('building nisaba-server and the web client...');
  if (DESKTOP) await run('cargo', ['build', '--locked', '--example', 'serve'], DESKTOP_CRATE);
  else await run('cargo', ['build', '--locked'], SERVER_CRATE);
  await run('npm', ['run', 'build'], WEB_DIR);
}

const TMP = fs.mkdtempSync(path.join(os.tmpdir(), 'nisaba-web-e2e-'));
const VAULT = path.join(TMP, 'vault');
fs.mkdirSync(VAULT, { recursive: true });

// ---------- vault contents ----------
const noteBody = ['# Meeting notes', '', 'Line one.', 'Line two.', 'Line three.', '', '## Actions', '', '- call Ana', ''].join('\n');
fs.writeFileSync(path.join(VAULT, 'note.md'), `---\ntype: note\ntags: [work]\n---\n${noteBody}`);
fs.mkdirSync(path.join(VAULT, 'model'));
fs.writeFileSync(
  path.join(VAULT, 'model', 'values.md'),
  [
    '---',
    'title: "a: b"',
    'count: 3',
    'ratio: 2.5',
    'whole: 3.0',
    'big: 1e300',
    'flag: true',
    'empty:',
    'due: 2026-12-10',
    'owner: "[[Theo]]"',
    'quoted: "yes"',
    'tags: [b, a, ä, Z, "#x"]',
    'nested:',
    '  name: Ana',
    '  langs: [en, no]',
    'deep: [[1, 2], [3]]',
    '---',
    '# Values',
    '',
    'Unicode: æøå 漢字 🙂',
    '',
  ].join('\n'),
);

// For the index and views: a schema, two topics that link to each other's
// files, a person a relation points at.
const pad2 = (n: number) => String(n).padStart(2, '0');
const now = new Date();
const THIS_MONTH = `${now.getFullYear()}-${pad2(now.getMonth() + 1)}`;
const RELEASE = `${THIS_MONTH}-15`;
fs.mkdirSync(path.join(VAULT, '.nisaba', 'schemas'), { recursive: true });
fs.writeFileSync(
  path.join(VAULT, '.nisaba', 'schemas', 'topic.md'),
  [
    '---',
    'type: schema',
    'name: topic',
    'version: 1',
    'properties:',
    '  status:',
    '    type: select',
    '    options: [to stream, recorded, in progress, done]',
    '  release_date:',
    '    type: date',
    '  owner:',
    '    type: relation',
    '    target_type: person',
    '  priority: number',
    '  published: checkbox',
    '  channels:',
    '    type: multi_select',
    '    options: [youtube, blog]',
    '---',
    'Topics in the content pipeline.',
    '',
  ].join('\n'),
);
fs.mkdirSync(path.join(VAULT, 'topics'));
fs.mkdirSync(path.join(VAULT, 'people'));
fs.writeFileSync(path.join(VAULT, 'people', 'Theo.md'), '---\ntype: person\n---\n# Theo\n');
fs.writeFileSync(
  path.join(VAULT, 'topics', 'Why Notion.md'),
  `---\ntype: topic\nstatus: in progress\nrelease_date: ${RELEASE}\nowner: "[[Theo]]"\npriority: 2\n---\n# Why I still use Notion\n\nNotion went down while recording the zeppelin episode.\n`,
);
fs.writeFileSync(
  path.join(VAULT, 'topics', 'Obsidian.md'),
  '---\ntype: topic\nstatus: to stream\npriority: 1\n---\n# Obsidian bases\n\nCompare with [[Why Notion]].\n',
);

const server = new Server({ port: await freePort(), token: TOKEN, dataDir: path.join(TMP, 'data'), vaultDir: VAULT, webDir: path.join(WEB_DIR, 'dist'), desktop: DESKTOP });
let browser: Browser | null = null;
let exitCode = 1;

const fileAt = (rel: string) => path.join(VAULT, ...rel.split('/'));
const idInFile = (rel: string) => readIfExists(fileAt(rel))?.match(/^id: (\S+)$/m)?.[1];

/** A Node sync client, as the browser runs it, with in-memory storage. */
async function nodeClient(name = 'Node'): Promise<{ client: SyncClient; vault: Vault }> {
  const client = new SyncClient({
    url: `${server.ws}/sync`,
    token: server.token,
    workspace: 'main',
    storage: new MemoryStorage(),
    author: () => ({ name, client: 'web', device: 'Node test' }),
  });
  await client.start();
  client.connect();
  if ((await waitFor(() => client.status === 'online', 10_000)) === false) throw new Error(`node client did not connect: ${client.status}`);
  return { client, vault: new Vault(client) };
}

/** The file's properties as YAML reads them, with nested YAML kept the way the doc model holds it. */
function fileProps(text: string): Props {
  const { front } = splitFile(text);
  const raw = (front ? parseYaml(front) : {}) as Record<string, unknown>;
  return raw;
}

/** Doc props in the same shape as fileProps: `{$yaml}` values parsed. */
function comparableProps(p: Props): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(p)) {
    out[k] = v !== null && typeof v === 'object' && !Array.isArray(v) ? parseYaml(v.$yaml) : v;
  }
  return out;
}

const canon = (v: unknown): string =>
  JSON.stringify(v, (_k, x) => (x && typeof x === 'object' && !Array.isArray(x) ? Object.fromEntries(Object.entries(x).sort(([a], [b]) => (a < b ? -1 : 1))) : x));

try {
  await server.start();
  const ids = await waitFor(() => idInFile('note.md') && idInFile('model/values.md'), 20_000);
  const NOTE = idInFile('note.md')!;
  const VALUES = idInFile('model/values.md')!;
  check('set', 'Server in vault mode gave the seeded files ids', ids !== false, `note=${NOTE}`);

  // ---------- M. doc model: TypeScript reading and writing vs the Rust projection ----------
  if (want('M')) {
    const { client, vault } = await nodeClient();
    const doc = await client.getDoc(VALUES);
    await waitFor(() => readProps(doc).id === VALUES);
    const settle = async (rel: string) => {
      let last = '';
      await waitFor(() => {
        const now = readIfExists(fileAt(rel)) ?? '';
        const same = now === last;
        last = now;
        return same && now;
      }, 5000, 200);
      return last;
    };
    let disk = await settle('model/values.md');
    const firstFront = splitFile(disk).front ?? '';
    let ok = canon(comparableProps(readProps(doc))) === canon(fileProps(disk));
    check('M1', 'Properties read in TypeScript equal the file the Rust server wrote', ok, ok ? '' : `ts=${canon(comparableProps(readProps(doc)))} file=${canon(fileProps(disk))}`);
    check('M2', 'Body read in TypeScript equals the body in the file', doc.getText('body').toString() === splitFile(disk).body);

    // Write from TypeScript, then let the server project.
    vault.setProp(doc, 'count', 4);
    vault.setProp(doc, 'ratio', 1.25);
    vault.setProp(doc, 'status', 'in progress');
    vault.setProp(doc, 'done', false);
    vault.setProp(doc, 'tags', ['a', 'c', 'ä']);
    vault.setProp(doc, 'link', '[[Ana]]');
    vault.setProp(doc, 'nothing', null);
    vault.setProp(doc, 'nested', { $yaml: 'name: Bo\n' });
    vault.deleteProp(doc, 'flag');
    const textNow = doc.getText('body');
    textNow.insert(textNow.length, 'Written from TypeScript.\n');
    doc.commit();
    await waitFor(() => readIfExists(fileAt('model/values.md'))?.includes('Written from TypeScript.'));
    disk = await settle('model/values.md');
    ok = canon(comparableProps(readProps(doc))) === canon(fileProps(disk));
    check('M3', 'After TypeScript edits, the doc and the projected file still agree', ok, ok ? '' : `ts=${canon(comparableProps(readProps(doc)))} file=${canon(fileProps(disk))}`);
    const front = splitFile(disk).front ?? '';
    const lines = front.split('\n');
    check(
      'M4',
      'Projection details: id first, integer stays an integer, quoted link, list in block style, removed key gone',
      lines[0] === `id: ${VALUES}` &&
        lines.includes('count: 4') &&
        lines.includes('ratio: 1.25') &&
        lines.includes('link: "[[Ana]]"') &&
        front.includes('tags:\n  - a\n  - c\n  - ä\n') &&
        lines.includes('nothing:') &&
        lines.includes('done: false') &&
        !lines.some((l) => l.startsWith('flag:')),
      JSON.stringify(front.slice(0, 400)),
    );
    // A list replaced by a scalar: the list's values are switched off.
    vault.setProp(doc, 'tags', 'single');
    const scalarShown = await waitFor(() => fileProps(readIfExists(fileAt('model/values.md')) ?? '').tags === 'single', 5000);
    check('M5', 'A scalar set over a list property replaces the list in the file', scalarShown !== false);

    // A note created from TypeScript lands on disk with its id first.
    const made = vault.create('model/made here.md', 'hello from node\n');
    vault.setProp(await client.getDoc(made.id), 'kind', 'test');
    const created = await waitFor(() => readIfExists(fileAt('model/made here.md'))?.includes('kind: test'), 5000);
    const madeText = readIfExists(fileAt('model/made here.md')) ?? '';
    check('M6', 'A note created through the data layer is written to the vault', created !== false && madeText === `---\nid: ${made.id}\nkind: test\n---\nhello from node\n`, JSON.stringify(madeText));
    // Count doc updates only: a late ack for the edit above is not an echo.
    await sleep(200);
    const before = { ...client.stats.inByType };
    await sleep(500);
    const arrived = Object.entries(client.stats.inByType)
      .map(([t, n]) => [t, n - (before[t] ?? 0)] as const)
      .filter(([, n]) => n > 0);
    const updates = arrived.find(([t]) => t === 'update')?.[1] ?? 0;
    check('M7', 'No echo: the server sends no doc update back for a file it wrote itself', updates === 0, JSON.stringify(Object.fromEntries(arrived)));

    // ---- list order: the TypeScript doc model and the Rust projection agree ----
    const frontOf = (rel: string) => splitFile(readIfExists(fileAt(rel)) ?? '').front ?? '';
    const listOnDisk = (rel: string, key: string) => {
      const v = fileProps(readIfExists(fileAt(rel)) ?? '')[key];
      return Array.isArray(v) ? v.map(String) : [];
    };
    check(
      'M8',
      'A list keeps the order the file had: tags: [b, a, ä, Z, "#x"] is read and written in that order',
      firstFront.includes('tags:\n  - b\n  - a\n  - ä\n  - Z\n  - "#x"\n'),
      JSON.stringify(firstFront),
    );

    // Old docs held true/false per value; they still read sorted, in both languages.
    const legacy = doc.getMap('set:legacy');
    for (const v of ['b', 'c', 'a']) legacy.set(v, true);
    legacy.set('gone', false);
    doc.commit();
    const legacyShown = await waitFor(() => frontOf('model/values.md').includes('legacy:\n  - a\n  - b\n  - c\n'), 5000);
    disk = await settle('model/values.md');
    ok = legacyShown !== false && canon(comparableProps(readProps(doc))) === canon(fileProps(disk));
    check('M9', 'A list stored the old way (value -> true) reads sorted in TypeScript and in the Rust projection', ok, ok ? '' : JSON.stringify(frontOf('model/values.md')));

    // A reorder from TypeScript gives the old entries positions.
    vault.setProp(doc, 'legacy', ['c', 'a', 'b']);
    const reordered = await waitFor(() => listOnDisk('model/values.md', 'legacy').join() === 'c,a,b', 5000);
    disk = await settle('model/values.md');
    ok = reordered !== false && canon(comparableProps(readProps(doc))) === canon(fileProps(disk));
    check('M10', 'A reorder written from TypeScript reaches the file in that order, and the doc and file agree', ok, JSON.stringify(listOnDisk('model/values.md', 'legacy')));

    // Two devices insert at the same place at the same time: one order, the same on both sides and on disk.
    vault.setProp(doc, 'pair', ['a', 'c']);
    await waitFor(() => listOnDisk('model/values.md', 'pair').join() === 'a,c', 5000);
    const second = await nodeClient();
    const doc2 = await second.client.getDoc(VALUES);
    await waitFor(() => JSON.stringify(readProps(doc2).pair) === '["a","c"]', 5000);
    // Both edits are made before either client hears of the other's.
    vault.setProp(doc, 'pair', ['a', 'x', 'c']);
    second.vault.setProp(doc2, 'pair', ['a', 'b', 'c']);
    const merged = await waitFor(
      () => listOnDisk('model/values.md', 'pair').join() === 'a,b,x,c' && JSON.stringify(readProps(doc2).pair) === '["a","b","x","c"]' && JSON.stringify(readProps(doc).pair) === '["a","b","x","c"]',
      5000,
    );
    await second.client.close();
    disk = await settle('model/values.md');
    ok = merged !== false && canon(comparableProps(readProps(doc))) === canon(fileProps(disk));
    check('M11', 'Concurrent inserts at one place from two clients converge to one order (by value), the same in both docs and in the file', ok, JSON.stringify(listOnDisk('model/values.md', 'pair')));

    // A reorder on disk comes back to TypeScript in that order.
    const reorderedText = disk.replace('pair:\n  - a\n  - b\n  - x\n  - c\n', 'pair:\n  - x\n  - a\n  - b\n  - c\n');
    if (reorderedText === disk) throw new Error(`M12: the pair list is not in the file as expected: ${JSON.stringify(disk)}`);
    fs.writeFileSync(fileAt('model/values.md'), reorderedText);
    const fromDisk = await waitFor(() => JSON.stringify(readProps(doc).pair) === '["x","a","b","c"]', 5000);
    check('M12', 'A reorder made in the file on disk reaches the TypeScript doc in that order', fromDisk !== false, `doc ${JSON.stringify(readProps(doc).pair)}, file ${JSON.stringify(listOnDisk('model/values.md', 'pair'))}`);

    // Frontmatter keys keep the file's order, read the same in both languages.
    const keysOnDisk = () =>
      frontOf('model/values.md')
        .split('\n')
        .filter((l) => /^[^\s#-][^:]*:/.test(l))
        .map((l) => l.slice(0, l.indexOf(':')));
    let diskKeys = keysOnDisk();
    check('M14', 'Key order read in TypeScript equals the key order in the file the server wrote', JSON.stringify(keyOrder(doc)) === JSON.stringify(diskKeys), `ts ${JSON.stringify(keyOrder(doc))} file ${JSON.stringify(diskKeys)}`);
    vault.setProp(doc, 'added_last', 'yes');
    const lastOnDisk = await waitFor(() => keysOnDisk().at(-1) === 'added_last', 5000);
    disk = await settle('model/values.md');
    diskKeys = keysOnDisk();
    const [k1, k2] = diskKeys.slice(1, 3);
    const lines14 = disk.split('\n');
    const at = (k: string) => lines14.findIndex((l) => l.startsWith(`${k}:`));
    // Move the first key after id to just before the second one's next key:
    // swap the two keys' blocks, keeping their values.
    const block = (k: string) => {
      const i = at(k);
      let j = i + 1;
      while (j < lines14.length && /^\s/.test(lines14[j])) j++;
      return [i, j] as const;
    };
    const [a0, a1] = block(k1);
    const [b0, b1] = block(k2);
    const swapped = [...lines14.slice(0, a0), ...lines14.slice(b0, b1), ...lines14.slice(a0, a1), ...lines14.slice(b1)].join('\n');
    fs.writeFileSync(fileAt('model/values.md'), swapped);
    const movedBack = await waitFor(() => JSON.stringify(keyOrder(doc).slice(1, 3)) === JSON.stringify([k2, k1]), 5000);
    check('M15', 'A key added from TypeScript is written last, and keys moved in the file on disk reach the TypeScript doc in that order', lastOnDisk !== false && movedBack !== false, `file ${JSON.stringify(keysOnDisk())}, ts ${JSON.stringify(keyOrder(doc))}`);

    // The session's peer id names its author in the manifest, seen by another client.
    {
      const other = await nodeClient('Reader');
      const seen = await waitFor(() => readPeers(other.client.manifest)[client.peer]?.name === 'Node', 5000);
      const mine = (doc.oplogVersion().get(client.peer) ?? 0) > 0;
      check('M16', 'Edits carry the session peer id, which the manifest names: another client sees who made them', seen !== false && mine, JSON.stringify(readPeers(other.client.manifest)));
      await other.client.close();
    }

    // The position plan in TypeScript equals the one in the Rust core, on random lists.
    const core = await import('../src/generated/nisaba-core/nisaba_core.js');
    core.initSync({ module: fs.readFileSync(path.join(WEB_DIR, 'src/generated/nisaba-core/nisaba_core_bg.wasm')) });
    let seed = 12345;
    const rand = (n: number) => {
      seed = (seed * 1103515245 + 12345) % 2147483648;
      return seed % n;
    };
    const pool = ['a', 'b', 'c', 'd', 'e', 'f', 'ä', 'Z'];
    const posPool = ['', 'V', 'G', 'O', 'VV', '0V', 'z', 'ä', 'V0'];
    let differ = '';
    for (let i = 0; i < 2000 && !differ; i++) {
      const current: ListEntry[] = [];
      for (const v of pool) if (rand(2)) current.push({ value: v, pos: posPool[rand(posPool.length)] });
      const want = Array.from({ length: rand(8) }, () => pool[rand(pool.length)]);
      const ts = planList(current, want);
      const rs = core.planList(current, want);
      if (JSON.stringify(ts) !== JSON.stringify(rs)) differ = JSON.stringify({ current, want, ts, rs });
    }
    check('M13', 'List position plans from TypeScript and from the Rust core are identical (2,000 random cases)', differ === '', differ.slice(0, 400));
    await client.close();
  }

  // ---------- N. merge notices after a reconnect ----------
  let noticeNote: string | null = null;
  if (want('N')) {
    const ana = await nodeClient('Ana');
    const bo = await nodeClient('Bo');
    const made = ana.vault.create('notices/merge.md', 'Line one.\nLine two.\nLine three.\nLine four.\n', { status: 'open', tags: ['a'] });
    noticeNote = made.id;
    const da = await ana.client.getDoc(made.id);
    const db = await bo.client.getDoc(made.id);
    await waitFor(() => db.getText('body').length > 0 && readProps(db).status === 'open', 5000);
    const replaceLine = (doc: LoroDoc, from: string, to: string) => {
      const t = doc.getText('body');
      const i = t.toString().indexOf(from);
      if (i < 0) throw new Error(`no ${from}`);
      t.delete(i, from.length);
      t.insert(i, to);
      doc.commit();
    };
    ana.client.disconnect();
    await waitFor(() => ana.client.status === 'offline', 5000);
    ana.vault.setProp(da, 'status', 'done');
    ana.vault.setProp(da, 'tags', ['a', 'x']);
    replaceLine(da, 'Line two.', 'Line two from Ana.');
    bo.vault.setProp(db, 'status', 'blocked');
    bo.vault.setProp(db, 'tags', ['a', 'y']);
    replaceLine(db, 'Line two.', 'Line two from Bo.');
    replaceLine(db, 'Line four.', 'Line four from Bo.');
    const boBody = db.getText('body').toString();
    await waitFor(() => readIfExists(fileAt('notices/merge.md'))?.includes('from Bo') && bo.client.pending === 0, 5000);
    ana.client.connect();
    const both = await waitFor(() => readNotices(da).length === 2 && readNotices(db).length === 2, 10_000);
    const ns = readNotices(da);
    const prop = ns.find((n) => n.kind === 'property');
    const lines = ns.find((n) => n.kind === 'lines');
    check(
      'N1',
      'Reconnect after both sides set one property: a notice with both values, seen by both clients; tags added on both sides give none',
      both !== false && ns.length === 2 && prop?.kind === 'property' && prop.key === 'status' && prop.mineValue === 'done' && prop.theirsValue === 'blocked',
      JSON.stringify(ns.map((n) => ({ ...n, mine: undefined, theirs: undefined }))),
    );
    const names = (peers: string[]) => peers.map((p) => readPeers(bo.client.manifest)[p]?.name).join();
    check(
      'N2',
      'Both sides edited the same line: one lines notice naming that line and who made each side',
      lines?.kind === 'lines' && lines.excerpt === 'Line two.' && lines.count >= 1 && names(lines.mineBy) === 'Ana' && names(lines.theirsBy) === 'Bo',
      JSON.stringify(lines && { excerpt: (lines as any).excerpt, count: (lines as any).count, mineBy: names(lines.mineBy), theirsBy: names(lines.theirsBy) }),
    );
    const file = readIfExists(fileAt('notices/merge.md')) ?? '';
    check('N3', 'Notices are not written to the file', !file.includes('notices') && !file.includes('mineBy'), JSON.stringify(file));
    bo.vault.dismissNotice(db, prop!.id);
    const gone = await waitFor(() => readNotices(da).length === 1, 5000);
    ana.vault.restoreVersion(da, lines!.theirs, 'test');
    const restored = await waitFor(() => readIfExists(fileAt('notices/merge.md'))?.includes('Line two from Bo.') && db.getText('body').toString() === boBody, 5000);
    check(
      'N4',
      'Dismissing on one client removes the notice on the other; using the other side’s version restores its text for everyone',
      gone !== false && restored !== false && da.getText('body').toString() === boBody && readNotices(da).length === 1,
      JSON.stringify({ ana: da.getText('body').toString(), bo: db.getText('body').toString(), notices: readNotices(da).length }),
    );
    await ana.client.close();
    await bo.client.close();
  }

  // ---------- browser ----------
  const needBrowser = ['A', 'B', 'C', 'V', 'D', 'I', 'W', 'T', 'S', 'P', 'N', 'R', 'H'].some(want);
  if (needBrowser) {
    browser = await launchBrowser();
    const newContext = async (name: string, token = server.token) => {
      const ctx = await browser!.newContext();
      await ctx.addInitScript(
        ([url, n]) => {
          localStorage.setItem('nisaba-web-server-url', url);
          localStorage.setItem('nisaba-web-name', n);
        },
        [`${server.http}#token=${token}`, name] as const,
      );
      return ctx;
    };
    const pages: Page[] = [];
    const attach = (page: Page, name: string) => {
      page.on('pageerror', (e) => console.log(`    [${name} pageerror] ${e.message}`));
      page.on('console', (m) => m.type() === 'error' && console.log(`    [${name} console.error] ${m.text().slice(0, 300)}`));
      page.on('dialog', (d) => void d.accept());
      pages.push(page);
    };
    async function open(ctx: BrowserContext, id: string, name: string, expectReady = true) {
      const page = await ctx.newPage();
      attach(page, name);
      await page.goto(`${server.page}/#note=${id}`);
      if (expectReady) {
        await page.waitForFunction(
          (id) => {
            const w = window as any;
            return w.__nisabaEditor?.id === id && w.__nisaba?.session.client.status === 'online' && w.__nisabaEditor.view.state.doc.toString() === w.__nisabaEditor.doc.getText('body').toString() && w.__nisabaEditor.doc.getText('body').length > 0;
          },
          id,
          { timeout: 20_000 },
        );
      }
      return page;
    }
    const T = (p: Page) => p.evaluate(() => (window as any).__nisabaEditor.doc.getText('body').toString() as string);
    const E = (p: Page) => p.evaluate(() => (window as any).__nisabaEditor.view.state.doc.toString() as string);
    const status = (p: Page) => p.evaluate(() => (window as any).__nisaba?.session.client.status as string);
    async function converged(ps: Page[]) {
      const ts = await Promise.all(ps.map(T));
      const es = await Promise.all(ps.map(E));
      if (!ts.every((t) => t === ts[0]) || !es.every((e) => e === ts[0])) return false;
      return ts[0];
    }
    const diskBody = (rel: string) => splitFile(readIfExists(fileAt(rel)) ?? '').body;

    const ctx1 = await newContext('Ana');
    const ctx2 = await newContext('Bo');
    const p1 = await open(ctx1, NOTE, 'Ana');
    const p2 = await open(ctx2, NOTE, 'Bo');

    // ---------- A. Editor ----------
    if (want('A')) {
      await p1.click('.cm-content');
      await p1.keyboard.press('Control+Home');
      await p2.click('.cm-content');
      await p2.keyboard.press('Control+End');
      await Promise.all([p1.keyboard.type('A-start ', { delay: 25 }), p2.keyboard.type('B-end ', { delay: 25 })]);
      await waitFor(() => converged([p1, p2]));
      let t = await converged([p1, p2]);
      check('A1', 'Typing at different places converges', t && t.startsWith('A-start # Meeting') && t.endsWith('B-end '), t ? `${JSON.stringify(t.slice(0, 20))} ... ${JSON.stringify(t.slice(-12))}` : 'not converged');

      await p1.keyboard.press('Control+End');
      await p1.keyboard.press('Enter');
      await waitFor(() => converged([p1, p2]));
      for (const p of [p1, p2]) await p.keyboard.press('Control+End');
      await Promise.all([p1.keyboard.type('xxxxxxxx', { delay: 30 }), p2.keyboard.type('YYYYYYYY', { delay: 30 })]);
      await waitFor(() => converged([p1, p2]));
      t = await converged([p1, p2]);
      check('A2', 'Typing at the same spot at the same time converges, nothing lost or doubled', t && count(t, 'x') === 8 && count(t, 'Y') === 8, t ? `last line: ${JSON.stringify(t.split('\n').pop())}` : 'not converged');

      await p1.keyboard.press('Control+Home');
      const cursor = await waitFor(async () => (await p2.locator('.loro-cursor').count()) > 0, 5000);
      const label = cursor !== false ? await p2.locator('.loro-cursor').first().evaluate((el) => `${el.className} ${getComputedStyle(el).getPropertyValue('--name')}`) : '';
      check('A3', 'Remote cursor with the other person\'s name is shown (.loro-cursor)', cursor !== false && label.includes('Ana'), label);

      await p1.keyboard.press('Control+End');
      await p1.keyboard.press('Enter');
      await p1.keyboard.type('UNDO-ME');
      await sleep(1200); // edits within 1 s merge into one undo step
      await p2.keyboard.press('Control+End');
      await p2.keyboard.type(' KEEP-B');
      await waitFor(async () => (await T(p1)).includes('KEEP-B'));
      const beforeUndo = await T(p1);
      await p1.keyboard.press('Control+z');
      await waitFor(async () => !(await T(p2)).includes('UNDO-ME'), 5000);
      await waitFor(() => converged([p1, p2]));
      t = await converged([p1, p2]);
      check(
        'A4',
        'Undo removes only this page\'s typing, and the editor stays equal to the doc',
        t && !t.includes('UNDO-ME') && t.includes('KEEP-B') && t === beforeUndo.replace('\nUNDO-ME', ''),
        t ? JSON.stringify(t.split('\n').slice(-2)) : `not converged: p1 doc ${JSON.stringify((await T(p1)).slice(-30))} view ${JSON.stringify((await E(p1)).slice(-30))}`,
      );
    }

    // ---------- B. Offline ----------
    if (want('B')) {
      await p1.evaluate(() => navigator.serviceWorker.ready.then(() => true));
      await ctx1.setOffline(true);
      const off = await waitFor(async () => (await status(p1)) !== 'online', 5000);
      check('B0', 'The page notices it is offline and closes its connection', off !== false, ms(off));
      await p1.click('.cm-content');
      await p1.keyboard.press('Control+End');
      await p1.keyboard.type(' OFFLINE-A');
      await p2.click('.cm-content');
      await p2.keyboard.press('Control+Home');
      await p2.keyboard.type('ONLINE-B ');
      await sleep(400); // the IndexedDB write is batched over 100 ms
      let reloaded = true;
      try {
        await p1.reload();
      } catch (e) {
        reloaded = false;
        console.log('    reload failed:', String(e));
      }
      const back = reloaded && (await waitFor(() => p1.evaluate(() => (window as any).__nisabaEditor?.view.state.doc.toString().includes('OFFLINE-A')), 10_000));
      const stillOffline = reloaded && (await status(p1).catch(() => '')) !== 'online';
      const label = reloaded ? await p1.locator('[data-testid=status]').textContent() : '';
      check('B1', 'Reload while offline: shell from the service worker, text typed offline from IndexedDB', back !== false && back !== true && stillOffline, `${ms(back as number | false)}, status "${label}"`);
      const t2 = await T(p2);
      check('B2', 'The other page kept editing online and has not seen the offline text', t2.includes('ONLINE-B') && !t2.includes('OFFLINE-A'));
      await ctx1.setOffline(false);
      const conv = await waitFor(async () => {
        const t = await converged([p1, p2]);
        return t && t.includes('OFFLINE-A') && t.includes('ONLINE-B');
      }, 15_000);
      const t = (await converged([p1, p2])) || '';
      const onDisk = await waitFor(() => diskBody('note.md').includes('OFFLINE-A'), 5000);
      check('B3', 'Back online: both pages converge with both edits, once each, and the file has them', conv !== false && count(t, 'OFFLINE-A') === 1 && count(t, 'ONLINE-B') === 1 && onDisk !== false, `after ${ms(conv)}`);
    }

    // ---------- C. Import with body and properties together ----------
    if (want('C')) {
      await waitFor(async () => (await converged([p1, p2])) === diskBody('note.md'), 5000);
      const file = readIfExists(fileAt('note.md'))!;
      // The way an agent writes: read, change, write back with CRLF.
      const agent = file.replace('type: note', 'status: done\ntype: note').replace('Line two.', 'Line two, rewritten by the agent.').replace(/\n?$/, '\n\nAgent paragraph.\n').replace(/\n/g, '\r\n');
      fs.writeFileSync(fileAt('note.md'), agent);
      const seen = await waitFor(async () => (await T(p1)).includes('Agent paragraph.') && (await T(p2)).includes('Agent paragraph.'), 10_000);
      await sleep(200);
      const match = (await E(p1)) === (await T(p1)) && (await E(p2)) === (await T(p2));
      const statusShown = await waitFor(async () => (await p1.locator('[data-testid=prop-row][data-key=status] input').inputValue()) === 'done', 3000);
      check('C2c', 'Editors equal their docs after an import that changed body and properties together', seen !== false && match && statusShown !== false, `seen after ${ms(seen)}`);
    }

    // ---------- V. Vault mode ----------
    if (want('V')) {
      await p2.click('.cm-content');
      await p2.keyboard.press('Control+End');
      const lat: number[] = [];
      for (let i = 0; i < 5; i++) {
        const mark = ` disk${i}`;
        const s = performance.now();
        await p2.keyboard.type(mark);
        await waitFor(() => readIfExists(fileAt('note.md'))?.includes(mark), 5000, 2);
        lat.push(performance.now() - s);
      }
      const ok1 = readIfExists(fileAt('note.md'))?.includes(' disk4');
      check('V1', 'Typing in the browser reaches the .md file on disk', ok1, `median ${lat.sort((a, b) => a - b)[2].toFixed(0)} ms per keystroke batch`);

      const cur = readIfExists(fileAt('note.md'))!;
      fs.writeFileSync(fileAt('note.md'), cur.replace('- call Ana', '- call Ana\n- written on disk'));
      const seen = await waitFor(async () => (await E(p1)).includes('- written on disk') && (await E(p2)).includes('- written on disk'), 10_000);
      check('V2', 'An edit to the file on disk shows up in both browsers', seen !== false, ms(seen));

      await p1.fill('[data-testid=new-prop-key]', 'owner');
      await p1.fill('[data-testid=new-prop-value]', '[[Theo]]');
      await p1.click('[data-testid=new-prop-add]');
      const propOnDisk = await waitFor(() => readIfExists(fileAt('note.md'))?.includes('owner: "[[Theo]]"'), 5000);
      check('V3', 'A property added in the browser is written to the frontmatter', propOnDisk !== false, ms(propOnDisk));

      const cur2 = readIfExists(fileAt('note.md'))!;
      fs.writeFileSync(fileAt('note.md'), cur2.replace('status: done', 'status: shipped'));
      const propInBrowser = await waitFor(async () => (await p2.locator('[data-testid=prop-row][data-key=status] input').inputValue()) === 'shipped', 10_000);
      check('V4', 'A property changed on disk shows up in the browser\'s form', propInBrowser !== false, ms(propInBrowser));
    }

    // ---------- D. Create, rename, delete from the UI ----------
    if (want('D')) {
      const before = new Set(await p1.evaluate(() => (window as any).__nisaba.session.vault.files().map((f: any) => f.path) as string[]));
      await p1.click('[data-testid=new-note]');
      const created = await waitFor(() => readIfExists(fileAt('Untitled.md')) !== null, 10_000);
      const newId = await p1.evaluate(() => (window as any).__nisabaEditor?.id as string);
      check('D1', 'New note from the UI creates Untitled.md on disk with its id', created !== false && !before.has('Untitled.md') && idInFile('Untitled.md') === newId, `id=${newId}`);
      await p1.waitForFunction((id) => (window as any).__nisabaEditor?.id === id, newId);
      await p1.click('.cm-content');
      await p1.keyboard.type('Created in the browser.');
      const typed = await waitFor(() => readIfExists(fileAt('Untitled.md'))?.includes('Created in the browser.'), 5000);
      check('D2', 'Text typed in the new note reaches its file', typed !== false);

      await p1.click(`[data-id="${newId}"]`, { button: 'right' });
      await p1.click('[data-testid=menu-rename]');
      await p1.fill('[data-testid=rename-input]', 'projects/Renamed');
      await p1.press('[data-testid=rename-input]', 'Enter');
      const moved = await waitFor(() => readIfExists(fileAt('projects/Renamed.md')) !== null && readIfExists(fileAt('Untitled.md')) === null, 10_000);
      const otherSees = await waitFor(async () => (await p2.locator(`[data-id="${newId}"]`).getAttribute('data-path')) === 'projects/Renamed.md', 5000);
      check('D3', 'Rename from the UI moves the file on disk, keeps the id, and the other page sees the new path', moved !== false && idInFile('projects/Renamed.md') === newId && otherSees !== false && (await p1.locator('[data-testid=note-path]').textContent()) === 'projects/Renamed.md');

      await p1.click(`[data-id="${newId}"]`, { button: 'right' });
      await p1.click('[data-testid=menu-delete]');
      const gone = await waitFor(() => readIfExists(fileAt('projects/Renamed.md')) === null && readIfExists(path.join(VAULT, '.trash', 'projects', 'Renamed.md')) !== null, 10_000);
      const otherDropped = await waitFor(async () => (await p2.locator(`[data-id="${newId}"]`).count()) === 0, 5000);
      check('D4', 'Delete from the UI moves the file to .trash and the other page drops it from the list', gone !== false && otherDropped !== false);

      const bad = await newContext('Intruder', 'wrong-token');
      const pb = await bad.newPage();
      attach(pb, 'Intruder');
      await pb.goto(`${server.page}/`);
      const refused = await waitFor(async () => (await status(pb)) === 'unauthorized', 10_000);
      check('D5', 'A wrong token is reported as such', refused !== false, (await pb.locator('[data-testid=status]').textContent()) ?? '');
      await bad.close();
    }

    // ---------- I. Offline index: search, backlinks, updates ----------
    const indexReady = (p: Page) => p.waitForFunction(() => (window as any).__nisaba?.session.indexer.state === 'ready', null, { timeout: 30_000 });
    const WHY = idInFile('topics/Why Notion.md')!;
    const OBS = idInFile('topics/Obsidian.md')!;
    const THEO = idInFile('people/Theo.md')!;
    async function notesTab(p: Page) {
      if ((await p.locator('[data-testid=search]').count()) === 0) await p.click('[data-testid=tab-notes]');
    }
    /** Search in the sidebar until the note shows up. */
    async function searchFinds(p: Page, text: string, id: string, timeout = 10_000) {
      await notesTab(p);
      await p.fill('[data-testid=search]', text);
      const t = await waitFor(async () => (await p.locator(`[data-testid=search-result][data-id="${id}"]`).count()) > 0, timeout, 25);
      return t;
    }
    async function openNote(p: Page, id: string) {
      await notesTab(p);
      await p.fill('[data-testid=search]', '');
      await p.click(`[data-testid=note-list] [data-id="${id}"]`);
      await p.waitForFunction((id) => (window as any).__nisabaEditor?.id === id, id, { timeout: 10_000 });
    }
    if (want('N') && noticeNote) {
      await openNote(p1, noticeNote);
      const shown = await waitFor(async () => (await p1.locator('[data-testid=notice][data-kind=lines]').count()) === 1, 10_000);
      await p1.click('[data-testid=notice][data-kind=lines] button:has-text("Show changes")');
      const diff = await waitFor(async () => ((await p1.locator('[data-testid=diff]').textContent()) ?? '').includes('Line two from Ana.'), 5000);
      check('N5', 'The notice shows above the note, and Show changes compares the two versions', shown !== false && diff !== false, `${ms(shown)}, ${ms(diff)}`);
    }
    if (want('I')) {
      await Promise.all([indexReady(p1), indexReady(p2)]);
      const info = await p1.evaluate(() => (window as any).__nisaba.session.indexer.info);
      const startMs = await p1.evaluate(() => (window as any).__nisaba.session.indexer.stats.startMs as number);
      check('I0', 'The index runs in a worker: SQLite WebAssembly, stored in OPFS for the writing tab', info?.storage === 'opfs', `${JSON.stringify(info)}, first pass ${startMs.toFixed(0)} ms`);

      const found = await searchFinds(p1, 'zeppelin', WHY);
      const mark = found !== false ? await p1.locator(`[data-testid=search-result][data-id="${WHY}"] mark`).first().textContent() : '';
      check('I1', 'Search finds a note by a word in its body, and marks the match', found !== false && mark?.toLowerCase() === 'zeppelin', ms(found));
      check('I1b', 'Search matches the start of a word in the title', (await searchFinds(p1, 'obsid', OBS)) !== false);

      await openNote(p1, WHY);
      await p1.click('.cm-content');
      await p1.keyboard.press('Control+End');
      await p1.keyboard.type(' quixotic');
      const here = await searchFinds(p1, 'quixotic', WHY);
      const there = await searchFinds(p2, 'quixotic', WHY);
      check('I2', 'Typing in a note updates the index here and in the other browser', here !== false && there !== false, `here ${ms(here)}, other browser ${ms(there)}`);

      fs.writeFileSync(fileAt('topics/Obsidian.md'), readIfExists(fileAt('topics/Obsidian.md'))!.replace('Compare with', 'A xylophone. Compare with'));
      fs.writeFileSync(fileAt('topics/Fresh.md'), '# Fresh\n\nMarzipan from disk.\n');
      const fromDisk = await searchFinds(p1, 'xylophone', OBS, 15_000);
      const newOnDisk = await waitFor(async () => {
        const id = idInFile('topics/Fresh.md');
        return id && (await searchFinds(p2, 'marzipan', id, 500)) !== false;
      }, 15_000);
      check('I3', 'Edits and new files on disk (vault mode) reach the index', fromDisk !== false && newOnDisk !== false, `edit ${ms(fromDisk)}, new file ${ms(newOnDisk)}`);

      await openNote(p1, WHY);
      const back = await waitFor(async () => (await p1.locator(`[data-testid=backlink][data-id="${OBS}"]`).count()) === 1, 5000);
      fs.writeFileSync(fileAt('people/Theo.md'), readIfExists(fileAt('people/Theo.md'))!.replace('# Theo', '# Theo\n\nHosts [[why notion]].'));
      const liveBack = await waitFor(async () => (await p1.locator(`[data-testid=backlink][data-id="${THEO}"]`).count()) === 1, 10_000);
      const outlink = await waitFor(async () => (await p1.locator(`[data-testid=outlink][data-id="${THEO}"]`).count()) === 1, 5000);
      check('I4', 'Backlinks (by file name, any case) and outbound links, updated when another file starts linking', back !== false && liveBack !== false && outlink !== false, `backlink ${ms(back)}, new one from disk ${ms(liveBack)}`);
    }

    // ---------- W. Schemas and views ----------
    let viewId = '';
    const viewFile = '.nisaba/views/New view.md';
    const diskProps = (rel: string) => fileProps(readIfExists(fileAt(rel)) ?? '');
    if (want('W')) {
      await Promise.all([indexReady(p1), indexReady(p2)]);
      await openNote(p1, WHY);
      const form = await waitFor(async () => (await p1.locator('[data-testid=properties][data-schema=topic]').count()) === 1, 10_000);
      const statusSel = p1.locator('[data-testid=prop-row][data-key=status] select');
      const options = form !== false ? await statusSel.locator('option').allTextContents() : [];
      const dateType = await p1.locator('[data-testid=prop-row][data-key=release_date] input').getAttribute('type').catch(() => null);
      const owner = await p1.locator('[data-testid=prop-row][data-key=owner] input').inputValue().catch(() => '');
      const missing = await p1.locator('[data-testid=prop-row][data-key=published] input[type=checkbox]').count();
      await statusSel.selectOption('recorded');
      await p1.locator('[data-testid=prop-row][data-key=channels] label', { hasText: 'youtube' }).locator('input').check();
      const written = await waitFor(() => {
        const p = diskProps('topics/Why Notion.md');
        return p.status === 'recorded' && JSON.stringify(p.channels) === '["youtube"]';
      }, 5000);
      check(
        'W1',
        'Properties form from the schema: a select with the options, a date input, a relation, unset properties shown; edits reach the file',
        form !== false && options.join('|') === '|to stream|recorded|in progress|done' && dateType === 'date' && owner === 'Theo' && missing === 1 && written !== false,
        `options ${JSON.stringify(options)}, date input ${dateType}, owner ${JSON.stringify(owner)}`,
      );

      await p1.click('[data-testid=tab-views]');
      await p1.click('[data-testid=new-view]');
      const created = await waitFor(() => diskProps(viewFile).type === 'view' && diskProps(viewFile).layout === 'table', 10_000);
      viewId = idInFile(viewFile) ?? '';
      await p1.waitForSelector(`[data-testid=view][data-view="${viewId}"]`, { timeout: 10_000 });
      await p1.fill('[data-testid=filter-property]', 'type');
      await p1.selectOption('[data-testid=filter-op]', 'eq');
      await p1.fill('[data-testid=filter-value]', 'topic');
      await p1.click('[data-testid=filter-add]');
      await p1.fill('[data-testid=view-name]', 'Pipeline');
      await p1.press('[data-testid=view-name]', 'Enter');
      const filtered = await waitFor(async () => {
        const p = diskProps(viewFile);
        const ids = await p1.locator('[data-testid=row]').evaluateAll((els) => els.map((e) => e.getAttribute('data-id')).sort());
        return JSON.stringify(p.filter) === '{"all":["type == topic"]}' && p.nisaba_view === 1 && p.name === 'Pipeline' && JSON.stringify(ids) === JSON.stringify([WHY, OBS].sort());
      }, 10_000);
      check('W2', 'New view from the UI is a file in .nisaba/views/; a filter and a name added in the UI are written to it and applied', created !== false && filtered !== false, `${viewFile}: ${JSON.stringify(diskProps(viewFile))}`);

      // Native controls follow the dark theme (WebKitGTK drew light popups with light text).
      const theme = await p1.evaluate(() => {
        const root = getComputedStyle(document.documentElement);
        const sel = document.querySelector('[data-testid=filter-op]')!;
        const opt = getComputedStyle(sel.querySelector('option')!);
        return { scheme: root.colorScheme, text: root.getPropertyValue('--text').trim(), select: getComputedStyle(sel).colorScheme, optColor: opt.color, optBg: opt.backgroundColor };
      });
      check(
        'W2b',
        'The page asks for dark native controls (color-scheme on :root), and options have the theme colours',
        theme.scheme === 'dark' && theme.select === 'dark' && theme.text === '#e2e8f0' && theme.optColor === 'rgb(226, 232, 240)' && theme.optBg === 'rgb(26, 26, 26)',
        JSON.stringify(theme),
      );

      // Disk to UI: columns and sort written in the file show up in the table.
      fs.writeFileSync(fileAt(viewFile), readIfExists(fileAt(viewFile))!.replace('type: view\n', 'columns: [file.name, status, priority, release_date]\nsort: [priority desc]\ntype: view\n'));
      const cols = await waitFor(async () => {
        const keys = await p1.locator('[data-testid=table] .th').evaluateAll((els) => els.map((e) => e.getAttribute('data-key')));
        const first = await p1.locator('[data-testid=row]').first().getAttribute('data-id');
        return keys.join(',') === 'file.name,status,priority,release_date' && first === WHY;
      }, 10_000);
      check('W3', 'Columns and sort edited in the view file on disk show up in the table', cols !== false, ms(cols));

      await p1.click(`[data-testid=row][data-id="${WHY}"] [data-key=priority] button`);
      await p1.fill('[data-testid=cell-editor]', '5');
      await p1.press('[data-testid=cell-editor]', 'Enter');
      const cell = await waitFor(() => diskProps('topics/Why Notion.md').priority === 5, 5000);
      await p1.click(`[data-testid=row][data-id="${OBS}"] [data-key=status] button`);
      await p1.selectOption('[data-testid=cell-editor]', 'done');
      const cell2 = await waitFor(() => diskProps('topics/Obsidian.md').status === 'done', 5000);
      check('W4', 'Editing table cells (number, select) writes the frontmatter on disk', cell !== false && cell2 !== false, `${ms(cell)}, ${ms(cell2)}`);

      await p1.click('[data-testid=layout-kanban]');
      await p1.selectOption('[data-testid=group-by]', 'status');
      await p2.click('[data-testid=tab-views]');
      await p2.click(`[data-testid=view-item][data-id="${viewId}"]`);
      const card = (p: Page, value: string, id: string) => p.locator(`[data-testid=kanban-column][data-value="${value}"] [data-testid=card][data-id="${id}"]`);
      const shown = await waitFor(async () => (await card(p1, 'recorded', WHY).count()) === 1 && (await card(p2, 'recorded', WHY).count()) === 1, 10_000);
      await p1.dragAndDrop(`[data-testid=card][data-id="${WHY}"]`, '[data-testid=kanban-column][data-value="in progress"]');
      const moved = await waitFor(() => diskProps('topics/Why Notion.md').status === 'in progress', 5000);
      const seen = await waitFor(async () => (await card(p2, 'in progress', WHY).count()) === 1, 10_000);
      const layoutOnDisk = diskProps(viewFile);
      check(
        'W5',
        'Kanban by a select property: dragging a card sets the property on disk, and the other browser sees the card move',
        shown !== false && moved !== false && seen !== false && layoutOnDisk.layout === 'kanban' && layoutOnDisk.group_by === 'status',
        `card shown ${ms(shown)}, file ${ms(moved)}, other browser ${ms(seen)}`,
      );

      await p1.click('[data-testid=layout-calendar]');
      await p1.selectOption('[data-testid=date-property]', 'release_date');
      const item = (day: string) => p1.locator(`[data-testid=calendar-day][data-date="${day}"] [data-testid=calendar-item][data-id="${WHY}"]`);
      const dated = await waitFor(async () => (await item(RELEASE).count()) === 1, 10_000);
      await p1.dragAndDrop(`[data-testid=calendar-item][data-id="${WHY}"]`, `[data-testid=calendar-day][data-date="${THIS_MONTH}-20"]`);
      const redated = await waitFor(() => diskProps('topics/Why Notion.md').release_date === `${THIS_MONTH}-20`, 5000);
      check('W6', 'Calendar shows a dated note on its day; dragging it to another day changes the date on disk', dated !== false && redated !== false, `${ms(dated)}, ${ms(redated)}`);

      // The view file as the server wrote it, after the UI edits: one normalised layout.
      await waitFor(() => diskProps(viewFile).date_property === 'release_date', 5000);
      const expected = [
        '---',
        `id: ${viewId}`,
        'nisaba_view: 1',
        'type: view',
        'name: Pipeline',
        'layout: calendar',
        'filter:',
        '  all:',
        '    - type == topic',
        'columns:',
        '  - file.name',
        '  - status',
        '  - priority',
        '  - release_date',
        'sort:',
        '  - priority desc',
        'group_by: status',
        'date_property: release_date',
        '---',
        '',
      ].join('\n');
      const onDisk = readIfExists(fileAt(viewFile));
      fs.writeFileSync(fileAt(viewFile), onDisk!.replace('name: Pipeline', 'name: Pipeline from disk').replace('layout: calendar', 'layout: table'));
      const back = await waitFor(
        async () =>
          (await p2.locator(`[data-testid=view-item][data-id="${viewId}"]`).textContent())?.includes('Pipeline from disk') &&
          (await p2.locator(`[data-testid=view][data-view="${viewId}"]`).getAttribute('data-layout')) === 'table',
        10_000,
      );
      check('W7', 'Saved view round trip: the file the UI produced is in the normalised layout, and edits to it on disk reach the UI', onDisk === expected && back !== false, onDisk === expected ? ms(back) : JSON.stringify(onDisk));

      // A view file in the provisional format is read, and the first change from the UI writes it in format 1.
      const oldFile = '.nisaba/views/Old style.md';
      fs.writeFileSync(fileAt(oldFile), '---\ntype: view\nname: Old style\nlayout: table\nfilters: [type == topic, status != done]\norder: file.name, priority\nsort: priority desc, file.name\n---\n');
      await waitFor(() => idInFile(oldFile), 10_000);
      const oldId = idInFile(oldFile) ?? '';
      await waitFor(async () => (await p1.locator(`[data-testid=view-item][data-id="${oldId}"]`).count()) === 1, 10_000);
      await p1.click(`[data-testid=view-item][data-id="${oldId}"]`);
      const oldShown = await waitFor(async () => {
        const keys = await p1.locator('[data-testid=table] .th').evaluateAll((els) => els.map((e) => e.getAttribute('data-key')));
        return keys.join(',') === 'file.name,priority' && (await p1.locator('[data-testid=filter]').count()) === 2;
      }, 10_000);
      await p1.click('[data-testid=layout-kanban]');
      const converted = await waitFor(() => {
        const p = diskProps(oldFile);
        return (
          p.nisaba_view === 1 &&
          p.layout === 'kanban' &&
          p.filters === undefined &&
          p.order === undefined &&
          JSON.stringify(p.filter) === '{"all":["type == topic","status != done"]}' &&
          JSON.stringify(p.columns) === '["file.name","priority"]' &&
          JSON.stringify(p.sort) === '["priority desc","file.name asc"]'
        );
      }, 10_000);
      check('W9', 'A view file in the provisional format shows its filters and columns, and the first edit rewrites it in format 1', oldShown !== false && converted !== false, JSON.stringify(diskProps(oldFile)));

      // Offline after a reload: the stored index opens without a rebuild and search works.
      await ctx1.setOffline(true);
      await waitFor(async () => (await status(p1)) !== 'online', 5000);
      await p1.reload();
      await indexReady(p1);
      const after = await p1.evaluate(() => (window as any).__nisaba.session.indexer.info);
      const offlineFind = await searchFinds(p1, 'zeppelin', WHY);
      await ctx1.setOffline(false);
      check('W8', 'Offline after a reload: the index is read back from OPFS (no rebuild) and search works', after?.storage === 'opfs' && after?.rebuilt === false && offlineFind !== false, JSON.stringify(after));
      await waitFor(async () => (await status(p1)) === 'online', 15_000);
    }

    // ---------- T. One writing tab ----------
    if (want('T')) {
      // Earlier sections left both pages elsewhere; go back to the shared note.
      await openNote(p1, NOTE);
      await openNote(p2, NOTE);
      const p2b = await open(ctx2, NOTE, 'Bo second tab');
      const notice = await waitFor(async () => (await p2b.locator('[data-testid=readonly-notice]').count()) === 1, 5000);
      const editable = await p2b.locator('.cm-content').getAttribute('contenteditable');
      check('T1', 'A second tab in the same browser is read-only and says so', notice !== false && editable === 'false' && (await p2.locator('[data-testid=readonly-notice]').count()) === 0);

      await p2.click('.cm-content');
      await p2.keyboard.press('Control+End');
      await p2.keyboard.type(' FROM-WRITER');
      const follows = await waitFor(async () => (await E(p2b)).includes('FROM-WRITER'), 5000);
      check('T2', 'The read-only tab shows the writer tab\'s typing live', follows !== false, ms(follows));

      await p2b.click('[data-testid=edit-here]');
      const swapped = await waitFor(
        async () => (await p2b.locator('[data-testid=readonly-notice]').count()) === 0 && (await p2.locator('[data-testid=readonly-notice]').count()) === 1 && (await status(p2b)) === 'online',
        10_000,
      );
      await p2b.waitForFunction(() => (window as any).__nisabaEditor?.view.contentDOM.getAttribute('contenteditable') === 'true', null, { timeout: 10_000 });
      await p2b.click('.cm-content');
      await p2b.keyboard.press('Control+End');
      await p2b.keyboard.type(' FROM-NEW-WRITER');
      const reached = await waitFor(async () => (await E(p1)).includes('FROM-NEW-WRITER') && (await E(p2)).includes('FROM-NEW-WRITER'), 10_000);
      const tail = async (p: Page) => JSON.stringify((await E(p)).slice(-40));
      check(
        'T3',
        '"Edit in this tab" moves the writer role; the old writer becomes read-only',
        swapped !== false && reached !== false,
        reached !== false ? ms(swapped) : `swapped ${ms(swapped)}; new writer ${await tail(p2b)} (${await status(p2b)}), p1 ${await tail(p1)}, p2 ${await tail(p2)}`,
      );

      await p2b.close();
      const promoted = await waitFor(async () => (await p2.locator('[data-testid=readonly-notice]').count()) === 0 && (await status(p2)) === 'online', 10_000);
      await p2.waitForFunction(() => (window as any).__nisabaEditor?.view.contentDOM.getAttribute('contenteditable') === 'true', null, { timeout: 10_000 });
      await p2.click('.cm-content');
      await p2.keyboard.press('Control+End');
      await p2.keyboard.type(' AFTER-CLOSE');
      const reached2 = await waitFor(async () => (await E(p1)).includes('AFTER-CLOSE'), 10_000);
      check('T4', 'Closing the writer tab makes the waiting tab the writer, without a reload', promoted !== false && reached2 !== false, ms(promoted));
    }

    // ---------- S. Settings: vault status and held-back deletes ----------
    if (want('S')) {
      await p1.click('[data-testid=open-settings]');
      const shown = await waitFor(async () => ((await p1.locator('[data-testid=vault-path]').textContent()) ?? '').endsWith('vault'), 10_000);
      check('S1', 'In vault mode the settings show the vault folder of the server', shown !== false, (await p1.locator('[data-testid=vault-path]').textContent()) ?? '');

      // A mass delete on disk: 30 files at once, three quarters of the vault.
      const HELD = 30;
      fs.mkdirSync(fileAt('held'), { recursive: true });
      for (let i = 0; i < HELD; i++) fs.writeFileSync(fileAt(`held/h${String(i).padStart(2, '0')}.md`), `# Held ${i}\n`);
      await waitFor(() => idInFile(`held/h${HELD - 1}.md`), 20_000);
      const heldId = idInFile('held/h00.md')!;
      await openNote(p1, NOTE);
      fs.rmSync(fileAt('held'), { recursive: true, force: true });
      const notice = await waitFor(async () => (await p1.locator('[data-testid=held-deletes-notice]').count()) === 1, 20_000);
      await p1.click('[data-testid=held-deletes-notice] button');
      const listed = await waitFor(async () => ((await p1.locator('[data-testid=held-deletes]').textContent()) ?? '').includes(`${HELD} files disappeared`), 5000);
      check('S2', 'Files deleted on disk all at once are held back and shown, with a notice', notice !== false && listed !== false, ms(notice));

      await p1.click('[data-testid=restore-deletes]');
      const back = await waitFor(() => readIfExists(fileAt('held/h00.md')) !== null && readIfExists(fileAt(`held/h${HELD - 1}.md`)) !== null, 10_000);
      const cleared = await waitFor(async () => (await p1.locator('[data-testid=held-deletes]').count()) === 0, 10_000);
      check('S3', '"Put the files back" writes them back from their notes', back !== false && cleared !== false && idInFile('held/h00.md') === heldId);

      fs.rmSync(fileAt('held'), { recursive: true, force: true });
      const again = await waitFor(async () => (await p1.locator('[data-testid=confirm-deletes]').count()) === 1, 20_000);
      await p1.click('[data-testid=confirm-deletes]');
      const cleared2 = await waitFor(async () => (await p1.locator('[data-testid=held-deletes]').count()) === 0, 10_000);
      const { client: watcher, vault: seen } = await nodeClient();
      const gone = await waitFor(() => !seen.files().some((f) => f.id === heldId), 10_000);
      await watcher.close();
      check('S4', 'Confirming deletes the notes everywhere and leaves the folder empty', again !== false && cleared2 !== false && gone !== false && readIfExists(fileAt('held/h00.md')) === null);

      // Agent access: a token made in Settings works on /mcp, inside its folder, until it is revoked.
      await p1.click('[data-testid=open-settings]');
      await p1.waitForSelector('[data-testid=settings-agents]', { timeout: 10_000 });
      await p1.fill('[data-testid=agent-name]', 'E2E agent');
      await p1.selectOption('[data-testid=agent-access]', 'write');
      await p1.fill('[data-testid=agent-folder]', 'agents');
      await p1.click('[data-testid=create-token]');
      const tokenText = () => p1.locator('[data-testid=new-token-value]').textContent().then((t) => (t ?? '').trim());
      const shownToken = await waitFor(async () => (await tokenText()).length === 64, 10_000);
      const agentToken = await tokenText();
      const command = (await p1.locator('[data-testid=new-token-command]').textContent()) ?? '';
      const mcp = (token: string, method: string, params: unknown = {}) =>
        fetch(`${server.http}/mcp`, {
          method: 'POST',
          headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' },
          body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
        });
      const call = async (name: string, args: unknown) => ((await (await mcp(agentToken, 'tools/call', { name, arguments: args })).json()) as { result?: { isError?: boolean } }).result;
      const inside = await call('create_note', { path: 'agents/From agent.md', content: '# Written by an agent\n' });
      const outside = await call('create_note', { path: 'elsewhere.md', content: 'no\n' });
      const onDisk = await waitFor(() => !!readIfExists(fileAt('agents/From agent.md'))?.includes('# Written by an agent'), 10_000);
      check(
        'S5',
        'Settings create an agent token, shown once with the MCP URL and a Claude Code command; it writes in its folder only',
        shownToken !== false && command.includes(`${server.http}/mcp`) && command.includes(agentToken) && inside?.isError === false && outside?.isError === true && onDisk !== false,
        `token ${ms(shownToken)}, file ${ms(onDisk)}`,
      );

      await p1.click('[data-testid=agent-token]:has-text("E2E agent") [data-testid=revoke-token]');
      const revoked = await waitFor(async () => (await p1.locator('[data-testid=agent-token]:has-text("E2E agent")').count()) === 0, 10_000);
      const refused = (await mcp(agentToken, 'ping')).status;
      check('S6', 'Revoking the token in Settings stops it at once', revoked !== false && refused === 401, `status after revoke ${refused}`);
      await openNote(p1, NOTE);
    }

    // ---------- P. 2,000-row table ----------
    if (want('P')) {
      const N = 2000;
      fs.mkdirSync(fileAt('bulk'), { recursive: true });
      fs.mkdirSync(fileAt('.nisaba/views'), { recursive: true });
      const statuses = ['to stream', 'recorded', 'in progress', 'done'];
      for (let i = 0; i < N; i++) {
        const n = String(i).padStart(4, '0');
        fs.writeFileSync(fileAt(`bulk/item ${n}.md`), `---\ntype: bulk\nn: ${i}\nstatus: ${statuses[i % 4]}\ndue: ${THIS_MONTH}-${pad2((i % 28) + 1)}\n---\n# Item ${n}\n\nBulk note number ${i}.\n`);
      }
      fs.writeFileSync(fileAt('.nisaba/views/Bulk.md'), '---\nnisaba_view: 1\ntype: view\nname: Bulk\nlayout: table\nfilter: type == bulk\ncolumns: [file.name, n, status, due]\nsort: [n asc]\n---\n');
      const imported = await waitFor(() => idInFile(`bulk/item ${String(N - 1).padStart(4, '0')}.md`) && idInFile('.nisaba/views/Bulk.md'), 120_000, 250);
      const bulkView = idInFile('.nisaba/views/Bulk.md')!;
      // A fresh browser profile: the first sync and the first index build.
      const ctx3 = await newContext('Cy');
      const p3 = await ctx3.newPage();
      attach(p3, 'Cy');
      const t0 = performance.now();
      await p3.goto(`${server.page}/#view=${bulkView}`);
      await indexReady(p3);
      const indexed = performance.now() - t0;
      const firstRows = await waitFor(async () => (await p3.locator('[data-testid=row]').count()) > 0, 60_000);
      // Docs still arriving when the first pass ends are indexed right after it.
      await waitFor(async () => (await p3.evaluate(() => (window as any).__nisabaView?.rows as number)) === N, 30_000);
      const all = performance.now() - t0;
      const total = await p3.evaluate(() => (window as any).__nisabaView?.rows as number);
      const startMs = await p3.evaluate(() => (window as any).__nisaba.session.indexer.stats.startMs as number);
      // First render of the table with the index ready: from the click to rows on screen.
      const times: number[] = [];
      const inner: string[] = [];
      for (let k = 0; k < 3; k++) {
        await p3.click('[data-testid=view-all]');
        await p3.waitForSelector('[data-testid=view][data-view="all"] [data-testid=row]');
        const ms = await p3.evaluate(async (id) => {
          const t = performance.now();
          (document.querySelector(`[data-testid=view-item][data-id="${id}"]`) as HTMLElement).click();
          await new Promise<void>((resolve) => {
            const tick = () => {
              const v = (window as any).__nisabaView;
              if (v?.key === id && v.renderMs > 0 && document.querySelector(`[data-testid=view][data-view="${id}"] [data-testid=row]`)) resolve();
              else requestAnimationFrame(tick);
            };
            tick();
          });
          return performance.now() - t;
        }, bulkView);
        times.push(ms);
        const v = await p3.evaluate(() => (window as any).__nisabaView);
        inner.push(`query ${v.queryMs.toFixed(0)} ms + render ${(v.renderMs - v.queryMs).toFixed(0)} ms`);
      }
      const domRows = await p3.locator('[data-testid=row]').count();
      await p3.locator('[data-testid=table]').evaluate((el) => (el.scrollTop = el.scrollHeight));
      const last = idInFile(`bulk/item ${String(N - 1).padStart(4, '0')}.md`)!;
      const scrolled = await waitFor(async () => (await p3.locator(`[data-testid=row][data-id="${last}"]`).count()) === 1, 3000);
      const best = Math.min(...times);
      check('P1', `A ${N}-row table renders only the rows in view`, imported !== false && firstRows !== false && total === N && domRows < 100 && scrolled !== false, `${total} rows, ${domRows} in the DOM; fresh browser: index ready ${(indexed / 1000).toFixed(1)} s (first pass ${startMs.toFixed(0)} ms), all rows ${(all / 1000).toFixed(1)} s`);
      check('P2', `First render of the ${N}-row table after a click is under 300 ms`, best < 300, `click to rows: ${times.map((t) => t.toFixed(0)).join(', ')} ms (${inner.join('; ')})`);
      const writerIndexed = await waitFor(async () => (await p1.evaluate(() => (window as any).__nisaba?.session.indexer.state)) === 'ready' && (await searchFinds(p1, 'item 1999', last, 1000)) !== false, 60_000);
      const w = await p1.evaluate(() => (window as any).__nisaba.session.indexer.stats);
      check('P3', `The open writer tab indexed the ${N} files that arrived from disk`, writerIndexed !== false, `${ms(writerIndexed)}; ${w.indexed} docs in ${w.applies} writes, ${(w.workerMs / 1000).toFixed(1)} s in the worker`);
      await ctx3.close();
    }

    // ---------- H. history ----------
    if (want('H')) {
      const first = await nodeClient('Bo');
      const made = first.vault.create('history/h.md', 'one\ntwo\nthree\n', { status: 'draft' });
      await waitFor(() => readIfExists(fileAt('history/h.md'))?.includes('two'), 5000);
      await first.client.close();
      // A second session of Bo's: its own group in the history.
      const second = await nodeClient('Bo');
      const d = await second.client.getDoc(made.id);
      await waitFor(() => d.getText('body').length > 0, 5000);
      second.vault.setProp(d, 'status', 'final');
      const t = d.getText('body');
      const i = t.toString().indexOf('two');
      t.delete(i, 3);
      t.insert(i, 'two changed');
      d.commit();
      await waitFor(() => readIfExists(fileAt('history/h.md'))?.includes('two changed'), 5000);

      await waitFor(async () => (await p1.locator(`[data-testid=note-list] [data-id="${made.id}"]`).count()) === 1, 10_000);
      await openNote(p1, made.id);
      await p1.click('[data-testid=open-history]');
      const groupsShown = await waitFor(async () => (await p1.locator('[data-testid=history-group]').count()) >= 2, 5000);
      const firstGroup = ((await p1.locator('[data-testid=history-group]').first().textContent()) ?? '').includes('Bo');
      const propRow = await waitFor(async () => ((await p1.locator('[data-testid=history-prop][data-key=status]').textContent()) ?? '').includes('final'), 5000);
      const diff = await waitFor(async () => ((await p1.locator('[data-testid=diff]').textContent()) ?? '').includes('two changed'), 5000);
      check('H1', 'History lists sessions by author, newest first, and shows the latest session\'s property and text changes', groupsShown !== false && firstGroup && propRow !== false && diff !== false, `groups ${ms(groupsShown)}, first is Bo ${firstGroup}, prop ${ms(propRow)}, diff ${ms(diff)}`);

      await p1.selectOption('[data-testid=history-to]', 'now');
      await p1.click('[data-testid=history-prop][data-key=status] [data-testid=restore-prop]');
      await p1.locator('[data-testid=restore-block]').first().click();
      const restored = await waitFor(() => {
        const f = readIfExists(fileAt('history/h.md')) ?? '';
        return f.includes('status: draft') && f.includes('\ntwo\n') && !f.includes('two changed');
      }, 5000);
      check('H2', 'Restoring one property and one block of lines from an older version writes them back as a new edit', restored !== false, JSON.stringify(readIfExists(fileAt('history/h.md'))));

      await p1.fill('[data-testid=version-name]', 'First draft');
      await p1.press('[data-testid=version-name]', 'Enter');
      const named = await waitFor(async () => (await p1.locator('[data-testid=named-version]').count()) === 1, 5000);
      const remote = await waitFor(() => JSON.stringify(d.toJSON().versions ?? {}).includes('First draft'), 5000);
      check('H3', 'A named version shows in the history and reaches other devices', named !== false && remote !== false, `${ms(named)}, ${ms(remote)}`);
      await p1.click('[data-testid=history-close]');
      await second.client.close();
    }

    // ---------- R. changes since you were last here ----------
    if (want('R')) {
      const bo = await nodeClient('Bo');
      const x = bo.vault.create('recent/x.md', 'x line\n');
      const y = bo.vault.create('recent/y.md', 'y line\n');
      const dx = await bo.client.getDoc(x.id);
      const dy = await bo.client.getDoc(y.id);
      const append = (doc: LoroDoc, text: string) => {
        const t = doc.getText('body');
        t.insert(t.length, text);
        doc.commit();
      };
      const marked = (p: Page, id: string) => p.locator(`[data-testid=note-list] [data-id="${id}"] [data-testid=unseen-marker]`).count();

      // Live: a note changed while another one is open.
      await waitFor(async () => (await p1.locator(`[data-testid=note-list] [data-id="${y.id}"]`).count()) === 1, 10_000);
      await openNote(p1, x.id);
      await openNote(p1, y.id);
      await sleep(1100);
      append(dx, 'from Bo\n');
      // Other sections changed other notes, so the count is at least one.
      const live1 = await waitFor(async () => (await marked(p1, x.id)) === 1 && Number(await p1.locator('[data-testid=changes-count]').textContent()) >= 1, 10_000);
      check('R1', 'A note someone else changed while another note is open gets a marker and counts in the Changes tab', live1 !== false, ms(live1));

      await p1.click('[data-testid=tab-changes]');
      const item = p1.locator(`[data-testid=change-item][data-id="${x.id}"]`);
      const named = ((await item.textContent()) ?? '').includes('Bo');
      await item.click();
      await p1.waitForFunction((id) => (window as any).__nisabaEditor?.id === id, x.id, { timeout: 10_000 });
      const bar = p1.locator('[data-testid=notice][data-kind=recent]');
      await bar.locator('button:has-text("Show changes")').click();
      const diff = await waitFor(async () => ((await p1.locator('[data-testid=diff]').textContent()) ?? '').includes('from Bo'), 5000);
      await notesTab(p1);
      const cleared = (await marked(p1, x.id)) === 0 && (await p1.locator(`[data-testid=change-item][data-id="${x.id}"]`).count()) === 0;
      check('R2', 'The Changes list names who changed the note; opening it shows what changed and clears the marker', named && diff !== false && cleared, `named ${named}, diff ${ms(diff)}, cleared ${cleared}`);

      // Away: a note changed while this browser was closed.
      const ctxR = await newContext('Cy');
      let pr = await ctxR.newPage();
      attach(pr, 'Cy');
      await pr.goto(`${server.page}/#note=${x.id}`);
      await pr.waitForFunction(() => (window as any).__nisaba?.session.client.status === 'online', null, { timeout: 20_000 });
      await sleep(500);
      await pr.close();
      await sleep(1100);
      append(dy, 'while Cy was away\n');
      await waitFor(() => readIfExists(fileAt('recent/y.md'))?.includes('while Cy was away'), 5000);
      pr = await ctxR.newPage();
      attach(pr, 'Cy');
      await pr.goto(`${server.page}/#note=${x.id}`);
      const away = await waitFor(async () => (await marked(pr, y.id)) === 1, 15_000);
      const notX = (await marked(pr, x.id)) === 0;
      check('R3', 'After closing and reopening the app, a note others changed meanwhile is marked, and the open note is not', away !== false && notX, `${ms(away)}, open note unmarked ${notX}`);
      await ctxR.close();
      await bo.client.close();
    }
  }
  exitCode = results.every((r) => r.ok) ? 0 : 1;
} catch (e) {
  console.log('ERROR', e);
  if (server.log) console.log('--- server log ---\n' + server.log.slice(-4000));
} finally {
  await browser?.close().catch(() => {});
  await server.stop();
  fs.rmSync(TMP, { recursive: true, force: true, maxRetries: 5 });
}

const failed = results.filter((r) => !r.ok);
console.log(`\n${results.length - failed.length} of ${results.length} checks passed in ${((performance.now() - t0) / 1000).toFixed(1)} s${failed.length ? `; failed: ${failed.map((r) => r.id).join(', ')}` : ''}`);
process.exit(exitCode);
