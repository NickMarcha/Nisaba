// Smoke test of the real desktop window on Windows: starts the built app as a
// portable copy in a temp folder (so it touches no real settings), with
// WebView2's remote debugging on, and drives the window over the Chrome
// DevTools Protocol with playwright-core.
//
//   npx tauri build --debug --no-bundle        (in apps/desktop)
//   npm run test:smoke -w @nisaba/desktop [-- <path to nisaba-desktop.exe>]
//
// Checks: the last vault opens on launch, the web client in the window
// connects to the embedded server, the index runs, typing reaches the file,
// a vault folder that disappears is reported and picked up again, the folder
// picker screen shows when the vault is missing at launch, and the app stops
// cleanly. With crates/nisaba-server built, it also sets that server as the
// remote in the settings and checks a note reaches it. Screenshots go to the
// temp folder, which is printed.
import { spawn, execFileSync } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';

if (process.platform !== 'win32') {
  console.log('smoke-windows: Windows only (WebView2 remote debugging)');
  process.exit(0);
}

const here = path.dirname(fileURLToPath(import.meta.url));
const exe = process.argv[2] ?? path.join(here, '..', 'src-tauri', 'target', 'debug', 'nisaba-desktop.exe');
const TMP = fs.mkdtempSync(path.join(os.tmpdir(), 'nisaba-smoke-'));
const vault = path.join(TMP, 'Vault');
const away = path.join(TMP, 'Vault-unplugged');
fs.copyFileSync(exe, path.join(TMP, 'Nisaba.exe'));
fs.writeFileSync(path.join(TMP, '.portable'), 'smoke test\n');
fs.mkdirSync(vault);
fs.writeFileSync(path.join(vault, 'Welcome.md'), '# Welcome\n\nWritten before the app started.\n');
fs.mkdirSync(path.join(TMP, 'data'));
fs.writeFileSync(path.join(TMP, 'data', 'settings.json'), JSON.stringify({ recent: [fs.realpathSync.native(vault)] }));

const results = [];
const check = (name, ok, detail = '') => {
  results.push(ok);
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  -- ' + detail : ''}`);
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function waitFor(fn, timeout = 20_000) {
  const t0 = Date.now();
  while (Date.now() - t0 < timeout) {
    try {
      if (await fn()) return true;
    } catch {
      // not yet
    }
    await sleep(100);
  }
  return false;
}
const freePort = () =>
  new Promise((resolve) => {
    const s = net.createServer().listen(0, '127.0.0.1', () => {
      const p = s.address().port;
      s.close(() => resolve(p));
    });
  });

/** Start the app and attach to its window. */
async function launch() {
  const port = await freePort();
  let log = '';
  const proc = spawn(path.join(TMP, 'Nisaba.exe'), [], {
    env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`, RUST_LOG: 'info' },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  proc.stdout.on('data', (d) => (log += d));
  proc.stderr.on('data', (d) => (log += d));
  let browser = null;
  await waitFor(async () => {
    browser = await chromium.connectOverCDP(`http://127.0.0.1:${port}`);
    return true;
  }, 30_000);
  if (!browser) throw new Error(`no DevTools endpoint:\n${log}`);
  let page = null;
  await waitFor(() => (page = browser.contexts().flatMap((c) => c.pages())[0]));
  return { proc, browser, page, log: () => log };
}

/** Close the window the way a user does, and wait for the process to end. */
async function close(app) {
  await app.browser.close().catch(() => {});
  const exited = new Promise((r) => app.proc.once('exit', (code) => r(code)));
  try {
    execFileSync('taskkill', ['/PID', String(app.proc.pid)], { stdio: 'ignore' });
  } catch {
    // already gone
  }
  const code = await Promise.race([exited, sleep(15_000).then(() => 'timeout')]);
  if (code === 'timeout') app.proc.kill();
  return code;
}

let exit = 1;
let remote = null;
try {
  // ---- 1. Launch: the last vault opens, the client connects ----
  let app = await launch();
  const p = app.page;
  const online = await waitFor(() => p.evaluate(() => window.__nisaba?.session.client.status === 'online'), 30_000);
  const origin = await p.evaluate(() => location.origin);
  check('The window shows the web client from the app origin and it connects to the embedded server', online, origin);
  const id = fs.readFileSync(path.join(vault, 'Welcome.md'), 'utf8').match(/^id: (\S+)$/m)?.[1];
  check('The vault was opened: the note got an id in its file', !!id, id ?? '');
  const title = await waitFor(async () => (await p.locator('[data-testid=vault-name]').textContent()) === 'Vault');
  check('The sidebar names the vault', title);
  const index = await waitFor(() => p.evaluate(() => window.__nisaba?.session.indexer.state === 'ready'), 30_000);
  const info = await p.evaluate(() => window.__nisaba?.session.indexer.info);
  check('The index runs in the window (WebView2)', index, JSON.stringify(info));

  // Typing reaches the file.
  await p.click(`[data-id="${id}"]`);
  await waitFor(() => p.evaluate((id) => window.__nisabaEditor?.id === id, id));
  await p.click('.cm-content');
  await p.keyboard.press('Control+End');
  await p.keyboard.type('Typed in the desktop window.');
  const typed = await waitFor(() => fs.readFileSync(path.join(vault, 'Welcome.md'), 'utf8').includes('Typed in the desktop window.'));
  check('Typing in the window reaches the file on disk', typed);
  await p.screenshot({ path: path.join(TMP, 'window.png') });

  // Settings: the vault section with its path.
  await p.click('[data-testid=open-settings]');
  const settings = await waitFor(async () => ((await p.locator('[data-testid=vault-path]').textContent()) ?? '').endsWith('Vault'));
  check('Settings show the vault and the sync form', settings && (await p.locator('[data-testid=settings-sync] input').count()) === 2);
  await p.screenshot({ path: path.join(TMP, 'settings.png') });

  // The folder disappears while the app runs, then comes back.
  fs.renameSync(vault, away);
  const missing = await waitFor(async () => (await p.locator('[data-testid=vault-missing-notice]').count()) === 1, 20_000);
  check('A vault folder that disappears is reported in the window', missing);
  await p.screenshot({ path: path.join(TMP, 'missing.png') });
  fs.renameSync(away, vault);
  const back = await waitFor(async () => (await p.locator('[data-testid=vault-missing-notice]').count()) === 0, 20_000);
  const kept = fs.readFileSync(path.join(vault, 'Welcome.md'), 'utf8').includes('Typed in the desktop window.');
  check('When it is back the notice goes away and nothing was deleted', back && kept);

  // Sync with a server: a standalone nisaba-server on this machine, set up
  // in the settings like a remote one.
  const serverExe = path.join(here, '..', '..', '..', 'crates', 'nisaba-server', 'target', 'debug', 'nisaba-server.exe');
  if (fs.existsSync(serverExe)) {
    const rport = await freePort();
    const rdata = path.join(TMP, 'remote');
    remote = spawn(serverExe, [], {
      env: { ...process.env, NISABA_ADDR: `127.0.0.1:${rport}`, NISABA_DATA_DIR: rdata, NISABA_TOKEN: 'remote-token', NISABA_MARKDOWN_DEBOUNCE_MS: '50' },
      stdio: 'ignore',
    });
    await waitFor(async () => (await fetch(`http://127.0.0.1:${rport}/healthz`)).ok);
    await p.click('[data-testid=open-settings]');
    await p.fill('[data-testid=settings-sync] input[type=text]', `http://127.0.0.1:${rport}`);
    await p.fill('[data-testid=settings-sync] input[type=password]', 'remote-token');
    await p.click('[data-testid=settings-sync] button[type=submit]');
    // The local server restarts with the upstream and the page reloads on it.
    await sleep(1000);
    await waitFor(() => p.evaluate(() => window.__nisaba?.session.client.status === 'online'), 30_000);
    const copy = path.join(rdata, 'main', 'markdown', 'Welcome.md');
    const synced = await waitFor(() => fs.existsSync(copy) && fs.readFileSync(copy, 'utf8').includes('Typed in the desktop window.'), 30_000);
    await p.click('[data-testid=open-settings]');
    const shown = await waitFor(async () => ((await p.locator('[data-testid=upstream-state]').textContent()) ?? '').includes('Connected to ws://127.0.0.1'), 15_000);
    const stored = JSON.parse(fs.readFileSync(fs.readdirSync(path.join(TMP, 'data', 'vaults')).map((k) => path.join(TMP, 'data', 'vaults', k, 'upstream.json')).find((f) => fs.existsSync(f)), 'utf8'));
    check('Sync with a server set in the settings: the note reaches it and the status shows the link', synced && shown && stored.url === `ws://127.0.0.1:${rport}/sync`, stored.url);
    await p.screenshot({ path: path.join(TMP, 'sync.png') });
  } else {
    console.log(`skip  sync with a server: build crates/nisaba-server first (${serverExe})`);
  }

  const code = await close(app);
  check('Closing the window ends the app', code !== 'timeout', `exit ${code}`);

  // ---- 2. Launch with the vault missing: the start screen explains ----
  fs.renameSync(vault, away);
  app = await launch();
  const problem = await waitFor(async () => (await app.page.locator('[data-testid=start-problem]').count()) === 1, 30_000);
  const text = problem ? await app.page.locator('[data-testid=start-problem]').textContent() : '';
  check('A missing vault at launch shows the start screen with the reason', problem && text.includes('cannot be found'), text);
  check('The missing folder was not created', !fs.existsSync(vault));
  await app.page.screenshot({ path: path.join(TMP, 'start-missing.png') });
  await close(app);

  // ---- 3. App data stayed out of the vault ----
  const inVault = fs.readdirSync(away);
  check('Nothing but notes in the vault folder', inVault.length === 1 && inVault[0] === 'Welcome.md', inVault.join(', '));
  check(
    'The portable copy kept its data, log and window storage next to the exe',
    ['vaults', 'webview', 'nisaba.log'].every((f) => fs.existsSync(path.join(TMP, 'data', f))),
  );
  exit = results.every(Boolean) ? 0 : 1;
} catch (e) {
  console.log('ERROR', e);
} finally {
  remote?.kill();
}
console.log(`\n${results.filter(Boolean).length} of ${results.length} passed. Screenshots and data: ${TMP}`);
process.exit(exit);
