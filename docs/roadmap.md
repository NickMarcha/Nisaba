# Roadmap

Revised December 2026. Decisions are in [Design principles](design-principles.md#decision-log). How they fit together is in [Architecture](architecture.md).

## Done

- **March 2026 prototype** in `apps/` and `packages/`. It showed live editing between desktop and web, and table, kanban and calendar views. Its sync layer and data model are being replaced.
- **Spikes, December 2026:**
  - Loro merge behaviour, in `spikes/loro-offline`.
  - Editor, sync server and file bridge, in `spikes/loro-sync`.
  - Tauri and Electron on Linux, on the CachyOS machine.

## Before building

- Repeat the Linux webview benchmark on Ubuntu 24.04 with Intel graphics. This settles Tauri or Electron.
- Send the two `loro-codemirror` fixes upstream.
- ~~Fix the prototype's unsafe preview.~~ Done in v0.1.2: DOMPurify, a content security policy, and file commands limited to the open vault.

## Phase 1: core and sync

1. ~~Rust core library~~ Done: `crates/nisaba-core` (parse, project, line diff, extract, index rows, ids; native and WebAssembly).
2. ~~Rust server in `single` mode~~ Done: `crates/nisaba-server` (see its README and PROTOCOL.md). Follow-ups: move Markdown projection off the workspace thread, cap per-connection send queues, history retention setting, reserved Windows file names in the Markdown copy.
   - per-workspace SQLite with an update log and compaction
   - the vault manifest
   - the versioned sync protocol with sequence numbers
   - token auth
3. ~~Desktop file bridge~~ Done: vault mode in `crates/nisaba-server` (`NISABA_VAULT_DIR`). `.md` files in `.nisaba/` (schemas, views) sync as records; other files there are ignored. A guard holds back mass deletes until confirmed or restored. Open: macOS testing. A file read while another program is still writing it is put off until it settles (100 ms, 1 s if the id is missing); if a writer pauses longer than that and the file is read empty, typing that writer never saw can be lost.
3b. ~~Upstream sync~~ Done: with `NISABA_UPSTREAM_URL` the local server replicates its workspace to a remote server as a client, so the desktop works offline and syncs when online. The remote settles path collisions and duplicate creations; the local server takes its decisions. Follow-ups:
   - a UI for held-back deletes and for the upstream status
   - per-user tokens upstream, so history shows who made a change rather than `upstream`
   - test against a real `wss://` server and through a proxy; only `ws://` is tested
   - a doc replaced by the upstream's version (duplicate creation) drops the local history of the losing version from that doc; the content lives on in the conflict copy
   - first sync of a large workspace is one `sync` message (381 KB for 2,000 docs); split it for very large vaults
4. ~~A test harness with scripted clients that go offline, edit, rename, delete and reconnect. Port the spike checks into it.~~ Done: `crates/nisaba-server/tests/common/` with the spike checks in `tests/scenarios.rs` and a seeded soak test in `tests/soak.rs` (see `tests/README.md`); the browser checks A1–A4, B0–B3 and C2c run in `apps/web/tests/run.ts` (Phase 2); A5 and A6 (latency) are not ported.

## Phase 2: web client

1. ~~CodeMirror with `loro-codemirror`, presence and undo.~~ Done: `apps/web` runs on `crates/nisaba-server` with no Yjs. The sync client, doc model, manifest and data layer are in `apps/web/src/sync/`, and every change (typing, properties, create, rename, delete) is a Loro edit. `loro-codemirror` 0.3.3 is carried as a patched copy in `apps/web/src/vendor/loro-codemirror/` with the two spike fixes. The server's content security policy now allows WebAssembly (`'wasm-unsafe-eval'`), so `nisaba-server` with `NISABA_WEB_DIR=apps/web/dist` is a working pair.
2. ~~Offline storage in IndexedDB, and one writing tab per browser.~~ Done: docs, `last_seq` and unacked docs are stored together in IndexedDB; reconnect sends `hello` with `last_seq` and the dirty docs. A service worker caches the app shell. The tab holding a Web Lock writes; other tabs are read-only with their own live connection and can take over. `npm run test:web` runs 30 end-to-end checks against a real server in vault mode (spike checks A1–A4, B0–B3, C2c, plus vault, create/rename/delete, tabs, and TypeScript against the Rust projection). Follow-ups:
   - send the `loro-codemirror` fixes upstream and drop the vendored copy
   - run `npm run test:web` in CI on Linux (only run on Windows with Edge so far)
   - the Docker image now runs `crates/nisaba-server`; the prototype desktop app still speaks the old protocol and cannot sync with it until Phase 3
   - server bug: changing a list property to a single value on disk (`tags: [a]` to `tags: foo`) keeps the list, and the server writes it back over the edit
   - docs that were never opened are stored as a growing list of updates; compact them in the background
   - a read-only tab keeps updates for docs it has not opened in memory
   - a conflict copy (`copy` in an ack) moves the local replica to the new id; not tested in a browser
   - browsers cannot write a float with no fraction: `3.0` set in the browser is written as `3`
   - the table, kanban and calendar views are hidden behind a placeholder until step 4
3. Offline index with the core in WebAssembly and SQLite on OPFS.
4. Table, kanban and calendar views that only render visible rows. Properties form. Schemas and saved views in `.nisaba/`.

## Phase 3: desktop

1. Tauri (or Electron) window around the web client, running the server locally.
2. Vault folder handling on Windows and Linux first, then macOS.

## Phase 4: merge notices and history

1. Notices for same-property conflicts, overlapping edits and files restored after delete.
2. Changes since you were last here.
3. History view: group by author and session, compare any two versions, restore a section or a property, named versions.

## Phase 5: agents

1. MCP server with scoped tokens.
2. On desktop, host the user's agent CLIs on the vault, with edits attributed in history.

## Phase 6: hosting

1. Docker image for self-hosters, with the Markdown folder on a volume.
2. `multi` mode, a placement table, object-storage replication, and a Postgres control plane for accounts and billing.

## Later

- Sanitised inline HTML, and sandboxed iframes for script blocks.
- Plugin API, once the data model has stopped changing.
- Scheduled agents with run limits.
- Optional private drafts.
- Mobile, starting with the web client in a mobile browser.
- Public publishing.
