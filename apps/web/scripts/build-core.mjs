// Build crates/nisaba-core for the browser: cargo for wasm32, then
// wasm-bindgen into src/generated/nisaba-core/ (not committed).
//
// Needs the wasm32-unknown-unknown target and the wasm-bindgen CLI at the
// version in crates/nisaba-core/Cargo.lock:
//   rustup target add wasm32-unknown-unknown
//   cargo install wasm-bindgen-cli --version <version> --locked
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const web = path.resolve(fileURLToPath(new URL('..', import.meta.url)));
const crate = path.resolve(web, '../../crates/nisaba-core');
const out = path.join(web, 'src/generated/nisaba-core');

const lock = fs.readFileSync(path.join(crate, 'Cargo.lock'), 'utf8');
const want = lock.match(/name = "wasm-bindgen"\r?\nversion = "([^"]+)"/)?.[1];
if (!want) throw new Error('wasm-bindgen is not in crates/nisaba-core/Cargo.lock');

const fail = (msg) => {
  console.error(`\nbuild-core: ${msg}\n`);
  process.exit(1);
};

const probe = spawnSync('wasm-bindgen', ['--version'], { encoding: 'utf8' });
const have = probe.status === 0 ? probe.stdout.trim().split(/\s+/)[1] : null;
if (have !== want) {
  fail(
    `${have ? `wasm-bindgen ${have} is installed, but Cargo.lock needs ${want}` : 'the wasm-bindgen CLI is not installed'}.\n` +
      `Install it with:  cargo install wasm-bindgen-cli --version ${want} --locked`,
  );
}

const run = (cmd, args, cwd) => {
  try {
    execFileSync(cmd, args, { cwd, stdio: 'inherit' });
  } catch {
    fail(`${cmd} ${args.join(' ')} failed (see above).` + (cmd === 'cargo' ? ' Is the target installed? rustup target add wasm32-unknown-unknown' : ''));
  }
};

run('cargo', ['build', '--release', '--locked', '--target', 'wasm32-unknown-unknown', '--features', 'wasm'], crate);
const targetDir = process.env.CARGO_TARGET_DIR ?? path.join(crate, 'target');
const wasm = path.join(targetDir, 'wasm32-unknown-unknown', 'release', 'nisaba_core.wasm');
fs.mkdirSync(out, { recursive: true });
run('wasm-bindgen', ['--target', 'web', '--out-dir', out, '--out-name', 'nisaba_core', wasm], web);
const size = fs.statSync(path.join(out, 'nisaba_core_bg.wasm')).size;
console.log(`build-core: ${path.relative(web, out)} (${(size / 1024).toFixed(0)} KB wasm)`);
