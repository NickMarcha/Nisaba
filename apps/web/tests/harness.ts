// Helpers for tests/run.ts: the server process, waiting, and reporting.
import { spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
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
}

export class Server {
  proc: ChildProcess | null = null;
  readonly opts: ServerOpts;
  log = '';

  constructor(opts: ServerOpts) {
    this.opts = opts;
  }

  get http() {
    return `http://127.0.0.1:${this.opts.port}`;
  }
  get ws() {
    return `ws://127.0.0.1:${this.opts.port}`;
  }

  async start() {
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

  stop(): Promise<void> {
    const p = this.proc;
    this.proc = null;
    if (!p || p.exitCode !== null) return Promise.resolve();
    return new Promise((r) => {
      p.once('exit', () => r());
      p.kill();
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
