#!/usr/bin/env node
// Set one version across the app: Tauri config, Cargo manifests and package.json files.
//
//   node scripts/set-version.mjs 0.1.0
//
// Then commit, tag v0.1.0 and push the tag to start a release (see docs/deployment.md).

import { readFileSync, writeFileSync } from 'node:fs';
import { execSync } from 'node:child_process';

const version = process.argv[2]?.replace(/^v/, '');
if (!version || !/^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$/.test(version)) {
  console.error('Usage: node scripts/set-version.mjs <major.minor.patch>');
  process.exit(1);
}

const json = (path, edit) => {
  const data = JSON.parse(readFileSync(path, 'utf8'));
  edit(data);
  writeFileSync(path, JSON.stringify(data, null, 2) + '\n');
  console.log(`${path} -> ${version}`);
};

const cargo = (path) => {
  const text = readFileSync(path, 'utf8');
  // Only the first `version = ` line, which is the [package] version.
  const next = text.replace(/^version = ".*"$/m, `version = "${version}"`);
  writeFileSync(path, next);
  console.log(`${path} -> ${version}`);
};

json('apps/desktop/src-tauri/tauri.conf.json', (c) => (c.version = version));
cargo('apps/desktop/src-tauri/Cargo.toml');
cargo('apps/sync-server/Cargo.toml');
for (const p of [
  'apps/desktop/package.json',
  'apps/web/package.json',
  'packages/core/package.json',
  'packages/ui/package.json',
  'packages/logger/package.json',
]) {
  json(p, (c) => (c.version = version));
}

// Refresh lockfiles so `cargo build --locked` and `npm ci` keep working.
execSync('cargo update --workspace --offline', { cwd: 'apps/desktop/src-tauri', stdio: 'inherit' });
execSync('cargo update --workspace --offline', { cwd: 'apps/sync-server', stdio: 'inherit' });
execSync('npm install --package-lock-only --no-audit --no-fund', { stdio: 'inherit' });

console.log(`\nNext: git commit -am "Release v${version}" && git tag v${version} && git push && git push origin v${version}`);
