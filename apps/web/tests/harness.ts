// Helpers for tests/run.ts: the server process, waiting, and reporting.
import { spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const WEB_DIR = path.resolve(fileURLToPath(new URL('..', import.meta.url)));
export const REPO = path.resolve(WEB_DIR, '../..');
export const SERVER_CRATE = path.join(REPO, 'crates/nisaba-server');
export const SERVER_BIN = path.join(
  process.env.CARGO_TARGET_DIR ?? path.join(SERVER_CRATE, 'target'),
  'debug',
  process.platform === 'win32' ? 'nisaba-server.exe' : 'nisaba-server',
);

export const DESKTOP_CRATE = path.join(REPO, 'apps/desktop/src-tauri');
/** The desktop app's server without its window: `examples/serve.rs`. */
export const DESKTOP_SERVE = path.join(
  process.env.CARGO_TARGET_DIR ?? path.join(DESKTOP_CRATE, 'target'),
  'debug',
  'examples',
  process.platform === 'win32' ? 'serve.exe' : 'serve',
);

export const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Poll until `fn` is truthy. Returns the time it took, or false on timeout. */
export async function waitFor(fn: () => unknown, timeout = 10_000, every = 10): Promise<number | false> {
  const t0 = performance.now();
  while (performance.now() - t0 < timeout) {
    try {
      if (await fn()) return performance.now() - t0;
    } catch {
      // not there yet
    }
    await sleep(every);
  }
  return false;
}

export interface Result {
  id: string;
  name: string;
  ok: boolean;
  detail: string;
}
export const results: Result[] = [];

export function check(id: string, name: string, ok: unknown, detail = '') {
  results.push({ id, name, ok: !!ok, detail });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${id.padEnd(4)} ${name}${detail ? '  -- ' + detail : ''}`);
}

export const ms = (x: number | false) => (x === false ? 'timed out' : `${x.toFixed(0)} ms`);
export const count = (s: string, sub: string) => s.split(sub).length - 1;

export function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.once('error', reject);
    srv.listen(0, '127.0.0.1', () => {
      const port = (srv.address() as net.AddressInfo).port;
      srv.close(() => resolve(port));
    });
  });
}

export interface ServerOpts {
  port: number;
  token: string;
  dataDir: string;
  vaultDir?: string;
  webDir?: string;
  /**
   * Start the server the way the desktop app does (`examples/serve.rs`:
   * random port and token, loopback and origin checks, data in an app data
   * folder) and serve the page from a separate origin, as the app's window
   * does. Needs `vaultDir` and `webDir`.
   */
  desktop?: boolean;
}

const MIME: Record<string, string> = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript',
  '.css': 'text/css',
  '.wasm': 'application/wasm',
  '.svg': 'image/svg+xml',
  '.json': 'application/json',
};

/** The built web client on its own origin, standing in for the app's `tauri://localhost`. */
function staticServer(dir: string, port: number): Promise<http.Server> {
  const srv = http.createServer((req, res) => {
    const rel = decodeURIComponent(new URL(req.url ?? '/', 'http://x').pathname).replace(/^\/+/, '');
    let file = path.join(dir, rel);
    if (!file.startsWith(dir) || !fs.existsSync(file) || fs.statSync(file).isDirectory()) file = path.join(dir, 'index.html');
    res.writeHead(200, { 'Content-Type': MIME[path.extname(file)] ?? 'application/octet-stream' });
    fs.createReadStream(file).pipe(res);
  });
  return new Promise((resolve) => srv.listen(port, '127.0.0.1', () => resolve(srv)));
}

export class Server {
  proc: ChildProcess | null = null;
  readonly opts: ServerOpts;
  log = '';
  /** The token the server wants: the one given, or the desktop server's own. */
  token: string;
  private desktopAddr: { http: string; ws: string } | null = null;
  private pages: http.Server | null = null;
  private pageOrigin: string | null = null;

  constructor(opts: ServerOpts) {
    this.opts = opts;
    this.token = opts.token;
  }

  get http() {
    return this.desktopAddr?.http ?? `http://127.0.0.1:${this.opts.port}`;
  }
  get ws() {
    return this.desktopAddr?.ws ?? `ws://127.0.0.1:${this.opts.port}`;
  }
  /** Where the browser loads the page from. */
  get page() {
    return this.pageOrigin ?? this.http;
  }

  async start() {
    if (this.opts.desktop) return this.startDesktop();
    const env: Record<string, string> = {
      ...(process.env as Record<string, string>),
      NISABA_ADDR: `127.0.0.1:${this.opts.port}`,
      NISABA_DATA_DIR: this.opts.dataDir,
      NISABA_TOKEN: this.opts.token,
      NISABA_MARKDOWN_DEBOUNCE_MS: '30',
      RUST_LOG: process.env.RUST_LOG ?? 'warn',
    };
    if (this.opts.vaultDir) env.NISABA_VAULT_DIR = this.opts.vaultDir;
    if (this.opts.webDir) env.NISABA_WEB_DIR = this.opts.webDir;
    this.proc = spawn(SERVER_BIN, [], { env, stdio: ['ignore', 'pipe', 'pipe'] });
    const keep = (d: Buffer) => {
      this.log += d.toString();
      if (process.env.SERVER_LOG) process.stderr.write('    [server] ' + d);
    };
    this.proc.stdout!.on('data', keep);
    this.proc.stderr!.on('data', keep);
    const up = await waitFor(async () => (await fetch(`${this.http}/healthz`)).ok, 20_000, 50);
    if (up === false) throw new Error(`server did not start:\n${this.log}`);
  }

  private async startDesktop() {
    if (!this.pages) {
      const port = await freePort();
      this.pages = await staticServer(this.opts.webDir!, port);
      // `localhost` rather than 127.0.0.1, so the page and the server differ in host too.
      this.pageOrigin = `http://localhost:${port}`;
    }
    const env = { ...(process.env as Record<string, string>), RUST_LOG: process.env.RUST_LOG ?? 'warn' };
    this.proc = spawn(DESKTOP_SERVE, [this.opts.vaultDir!, this.opts.dataDir, this.pageOrigin!], { env, stdio: ['pipe', 'pipe', 'pipe'] });
    let out = '';
    const ready = new Promise<void>((resolve, reject) => {
      this.proc!.stdout!.on('data', (d: Buffer) => {
        out += d.toString();
        const line = out.split('\n')[0];
        if (out.includes('\n') && !this.desktopAddr) {
          const info = JSON.parse(line) as { http: string; ws: string; token: string };
          this.desktopAddr = { http: info.http, ws: info.ws };
          this.token = info.token;
          resolve();
        }
      });
      this.proc!.once('exit', (code) => reject(new Error(`desktop server exited with ${code}:\n${this.log}`)));
    });
    this.proc.stderr!.on('data', (d: Buffer) => {
      this.log += d.toString();
      if (process.env.SERVER_LOG) process.stderr.write('    [server] ' + d);
    });
    await ready;
  }

  stop(): Promise<void> {
    const p = this.proc;
    this.proc = null;
    this.desktopAddr = null;
    const pages = this.pages;
    this.pages = null;
    pages?.closeAllConnections();
    pages?.close();
    if (!p || p.exitCode !== null) return Promise.resolve();
    return new Promise((r) => {
      p.once('exit', () => r());
      // The desktop server stops cleanly when its stdin closes.
      if (this.opts.desktop) p.stdin!.end();
      else p.kill();
    });
  }
}

/** Split a Markdown file into its frontmatter text and body, the way nisaba-core does for LF files. */
export function splitFile(text: string): { front: string | null; body: string } {
  const t = text.replace(/\r\n/g, '\n');
  const m = t.match(/^---\n([\s\S]*?\n)?---\n/);
  if (!m) return { front: null, body: t };
  return { front: m[1] ?? '', body: t.slice(m[0].length) };
}

export function readIfExists(p: string): string | null {
  try {
    return fs.readFileSync(p, 'utf8');
  } catch {
    return null;
  }
}

export function run(cmd: string, args: string[], cwd: string): Promise<void> {
  return new Promise((resolve, reject) => {
    // One command string: npm and cargo are .cmd/.exe shims on Windows and need the shell.
    const p = spawn([cmd, ...args].join(' '), { cwd, stdio: 'inherit', shell: true });
    p.once('exit', (code) => (code === 0 ? resolve() : reject(new Error(`${cmd} ${args.join(' ')} exited with ${code}`))));
  });
}

/**
 * Start a Chromium-family browser for the tests. Tries, in order: `BROWSER`
 * (a Playwright channel such as `msedge`, `chrome` or `chromium`) or
 * `CHROME_PATH` (an executable), then Edge on Windows or Chrome elsewhere,
 * then Playwright's own Chromium, then Chrome or Chromium at the usual
 * Linux paths. Fails with a message that lists what was tried.
 */
export async function launchBrowser(): Promise<import('playwright-core').Browser> {
  const { chromium } = await import('playwright-core');
  const tries: { label: string; opts: Parameters<typeof chromium.launch>[0] }[] = [];
  if (process.env.CHROME_PATH) tries.push({ label: `CHROME_PATH=${process.env.CHROME_PATH}`, opts: { executablePath: process.env.CHROME_PATH } });
  if (process.env.BROWSER) tries.push({ label: `BROWSER=${process.env.BROWSER}`, opts: { channel: process.env.BROWSER } });
  const native = process.platform === 'win32' ? 'msedge' : 'chrome';
  if (process.env.BROWSER !== native) tries.push({ label: `channel ${native}`, opts: { channel: native } });
  tries.push({ label: "Playwright's Chromium", opts: {} });
  for (const p of ['/usr/bin/google-chrome', '/usr/bin/chromium', '/usr/bin/chromium-browser', '/snap/bin/chromium']) {
    if (fs.existsSync(p)) tries.push({ label: p, opts: { executablePath: p } });
  }
  const errors: string[] = [];
  for (const t of tries) {
    try {
      const b = await chromium.launch({ ...t.opts, headless: true });
      console.log(`browser: ${t.label} (${b.version()})`);
      return b;
    } catch (e) {
      errors.push(`  ${t.label}: ${String(e instanceof Error ? e.message : e).split('\n')[0]}`);
    }
  }
  throw new Error(
    `No browser for the end-to-end tests could be started. Tried:\n${errors.join('\n')}\n` +
      'Install Google Chrome or Microsoft Edge, or run `npx playwright-core install chromium` (add --with-deps on a fresh Linux),\n' +
      'or set BROWSER to a Playwright channel or CHROME_PATH to a Chromium-based browser.',
  );
}
