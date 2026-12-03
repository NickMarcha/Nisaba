# Roadmap

Revised December 2026. Decisions are in [Design principles](design-principles.md#decision-log). How they fit together is in [Architecture](architecture.md).

## Done

- **March 2026 prototype.** It showed live editing between desktop and web, and table, kanban and calendar views. Its sync layer and data model were replaced, and its code removed in Phase 3.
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
   - ~~a UI for held-back deletes and for the upstream status~~ done in Phase 3 (settings page)
   - per-user tokens upstream, so history shows who made a change rather than `upstream`
   - ~~test against a real `wss://` server and through a proxy~~ done in December 2026 with v0.2.0: two CachyOS desktops and one Windows desktop syncing through the home server over HTTPS (Tailscale)
   - a doc replaced by the upstream's version (duplicate creation) drops the local history of the losing version from that doc; the content lives on in the conflict copy
   - first sync of a large workspace is one `sync` message (381 KB for 2,000 docs); split it for very large vaults
4. ~~A test harness with scripted clients that go offline, edit, rename, delete and reconnect. Port the spike checks into it.~~ Done: `crates/nisaba-server/tests/common/` with the spike checks in `tests/scenarios.rs` and a seeded soak test in `tests/soak.rs` (see `tests/README.md`); the browser checks A1–A4, B0–B3 and C2c run in `apps/web/tests/run.ts` (Phase 2); A5 and A6 (latency) are not ported.

## Phase 2: web client

1. ~~CodeMirror with `loro-codemirror`, presence and undo.~~ Done: `apps/web` runs on `crates/nisaba-server` with no Yjs. The sync client, doc model, manifest and data layer are in `apps/web/src/sync/`, and every change (typing, properties, create, rename, delete) is a Loro edit. `loro-codemirror` 0.3.3 is carried as a patched copy in `apps/web/src/vendor/loro-codemirror/` with the two spike fixes. The server's content security policy now allows WebAssembly (`'wasm-unsafe-eval'`), so `nisaba-server` with `NISABA_WEB_DIR=apps/web/dist` is a working pair.
2. ~~Offline storage in IndexedDB, and one writing tab per browser.~~ Done: docs, `last_seq` and unacked docs are stored together in IndexedDB; reconnect sends `hello` with `last_seq` and the dirty docs. A service worker caches the app shell. The tab holding a Web Lock writes; other tabs are read-only with their own live connection and can take over. `npm run test:web` runs 30 end-to-end checks against a real server in vault mode (spike checks A1–A4, B0–B3, C2c, plus vault, create/rename/delete, tabs, and TypeScript against the Rust projection). Follow-ups:
   - send the `loro-codemirror` fixes upstream and drop the vendored copy
   - ~~run `npm run test:web` in CI on Linux~~ added to the CI `web` job (Chrome on `ubuntu-latest`); not yet seen passing there
   - ~~the Docker image now runs `crates/nisaba-server`; the prototype desktop app still speaks the old protocol~~ the Phase 3 desktop app syncs with it as its upstream
   - ~~server bug: changing a list property to a single value on disk keeps the list~~ fixed in `apply_parsed`, with a test in `crates/nisaba-server/tests/vault.rs`
   - docs that were never opened are stored as a growing list of updates; compact them in the background
   - a read-only tab keeps updates for docs it has not opened in memory
   - a conflict copy (`copy` in an ack) moves the local replica to the new id; not tested in a browser
   - browsers cannot write a float with no fraction: `3.0` set in the browser is written as `3`
3. ~~Offline index with the core in WebAssembly and SQLite on OPFS.~~ Done: `crates/nisaba-core` builds for `wasm32` (`npm run build:core` in `apps/web`, which needs the `wasm-bindgen` CLI at the version in `Cargo.lock`; CI and the Dockerfile install it). The index runs in a worker (`apps/web/src/index/`) with the official SQLite WebAssembly build on the OPFS SAH-pool VFS, built from the stored Loro docs and updated per doc. At start it re-indexes only docs whose stored state changed, and it is rebuilt when the schema version changes. The core gained full-text search (FTS5), backlinks and outbound links as SQL. Search, the backlinks panel and the views use it. The core build adds about 240 KB gzipped of WebAssembly and SQLite about 400 KB, both loaded by the worker only. Follow-ups:
   - read-only tabs build their own index in memory, since the SAH pool is held by one tab
   - the index skips flushes and the rollback journal for speed; a crash during a commit can damage it, which a `quick_check` at start catches and answers with a rebuild
   - a fresh browser receiving 2,000 docs takes about 7 s before the index is ready, most of it the first sync on the main thread
   - the SQLite package emits its worker1 and OPFS-proxy scripts, which the app does not use; the service worker caches them anyway
4. ~~Table, kanban and calendar views that only render visible rows. Properties form. Schemas and saved views in `.nisaba/`.~~ Done: `apps/web/src/views/`. Views are files in `.nisaba/views/` in Nisaba's own format, version 1 (`nisaba_view: 1`, see [Architecture](architecture.md#schemas-and-views)); files in the earlier provisional format are read and rewritten on the next save. List properties keep their order in the file. Cells, kanban cards and calendar entries edit the note's properties through its Loro doc. The properties form follows the schema for the note's `type`. A 2,000-row table renders about 30 rows, and takes 100–150 ms from the click to rows on screen in Edge (query about 100 ms). Column widths, the calendar month and the last open view are kept per browser. Follow-ups:
   - the view toolbar edits the top filter group (match all or any, add and remove conditions); nested groups written in the file show as one item and can be removed, but not edited in the UI. No formulas.
   - two people editing one view's filter at the same time: the later edit wins (history has the other)
   - import and export of Obsidian `.base` files, as a converter
   - no way to create a schema from the UI; schemas are written by hand
   - calendar shows one month and only dates (no times or ranges)
   - a view's rows carry every property of each record to the main thread; trim to the visible columns for very large vaults

## Phase 3: desktop

1. ~~Tauri window around the web client, running the server locally.~~ Done: `apps/desktop/src-tauri` runs `crates/nisaba-server` as a library inside the app, in vault mode on the chosen folder, on `127.0.0.1` with a new port and token at each start. The window loads `apps/web` from the app's own origin and gets the address and token over IPC. The server checks the token on every route, refuses a `Host` that is not a loopback name (DNS rebinding) and browser requests from other origins (`loopback_only` and `allowed_origins`, off for the Docker server). The window's capability grants only the app's eight commands. A settings page sets the remote server (upstream) and shows its status, held-back mass deletes with confirm and restore, and files that could not be read; a browser shows the same panels when its server runs in vault mode or with an upstream. Updates as before (Windows installer and AppImage), checked from Rust. The prototype's Yjs sync, data layer, watcher and indexer, `apps/sync-server` and `packages/` are gone; the editor pieces the web client used moved into `apps/web`. See [Architecture](architecture.md#desktop).
2. ~~Vault folder handling on Windows and Linux first, then macOS.~~ Done for Windows; Linux compiles and runs in CI, but the window has not been tried on a Linux desktop yet. Choose a folder, recent vaults, reopen the last on launch, switch vaults (the server stops and writes out pending files first). App data per vault in the OS data folder (or next to the exe in the portable build), keyed by the folder's path; nothing is written to the vault but notes. A vault missing at launch is reported and never created. The server now stops reading, writing and deleting while the vault folder is gone and picks it up again when it returns; before this, an unplugged drive with fewer than 20 files would have been deleted everywhere.

Tests: `tests/access.rs` in the server (token, Host, Origin, CORS preflight), a vault test for a folder that disappears, `apps/desktop/src-tauri/tests/embedded.rs` (the server as the app starts it: checks, a file synced both ways, switching vaults), `npm run test:desktop` (the 59 web end-to-end checks against that server with the page on another origin), and `npm run test:smoke -w @nisaba/desktop`, which drives the real window on Windows over WebView2's DevTools port (open, type, unplugged folder, remote server, missing vault at launch). CI runs the first three on Linux and `cargo check` on Windows; the smoke test is run by hand.

First run on CachyOS (KDE Plasma Wayland, NVIDIA 580, WebKitGTK 2.54), fixed after it:
- the AppImage showed a grey window (WebKitGTK's DMA-BUF renderer failing to make GBM buffers); the AppImage now sets `WEBKIT_DISABLE_DMABUF_RENDERER=1` before the webview starts, unless the user set it. Packages leave it alone.
- drop-downs were unreadable: the page did not declare `color-scheme`, so WebKitGTK drew light controls with the dark theme's light text. `:root` now has `color-scheme: dark` (and the `<meta>`), with explicit colours for `select` and `option`; an end-to-end check covers it.
- the window title stayed "Nisaba" when the last vault opened at launch, because the vault was opened before the window existed. The window is now built first.
- the taskbar showed a generic icon: the Wayland app id was the binary name, `nisaba-desktop`, and the desktop file is `Nisaba.desktop`. The app now sets the GTK program name to `Nisaba` and the deb, rpm and AppImage desktop file has `StartupWMClass=Nisaba` (`src-tauri/linux/main.desktop`). File names, the Windows exe and the updater artifacts are unchanged.
- the sidebar now says why the search index is in memory (WebKitGTK has no OPFS).
- local AppImage builds on Arch need `NO_STRIP=true` (linuxdeploy's `strip` is too old); documented.

Follow-ups:
- ~~re-test on CachyOS after the fixes above~~ done: the AppImage window, drop-downs, date inputs, checkboxes, title at launch and app id all pass. The taskbar icon of an installed deb or rpm was not checked (no system install on the test machine)
- the index on Linux: WebKitGTK has no OPFS, so the desktop index is rebuilt in memory at every launch. Fix: on desktop, keep the index file in the app data folder (`vaults/<key>/`), with the SQLite database opened by the app or the local server instead of the webview, and the worker querying it there
- still to try on CachyOS: Web Locks, `tauri://localhost` reaching `ws://127.0.0.1`, the folder dialog, a USB stick unplugged while open
- macOS: compiles in principle; not built or tested
- the Electron benchmark on Ubuntu 24.04 with Intel graphics is still open
- the upstream token is in a file in the app data folder (mode 600 on Unix), not the OS keychain
- moving a vault folder starts a new local data folder; local history stays with the old one (the remote has it if one is set)
- a vault inside another vault is not prevented. Only one copy of the app runs at a time (a second launch brings the first window forward), so one folder is never open twice on one machine.
- the server's port and token change at every start, so the page reloads after a switch or a change of remote server
- `Cargo.lock` holds Tauri 2.12.7 and `tauri-plugin-dialog` 2.8.0, the newest that build with Rust 1.93; newer versions need 1.94
- per-user tokens upstream (see Phase 1, 3b) so history shows who made a change

## Phase 4: merge notices and history

1. ~~Notices for same-property conflicts, overlapping edits and files restored after delete.~~ Done: after a reconnect the client compares its version from before the handshake with the server's and stores a notice in the doc's `notices` map for a property both sides set to different values or lines both sides changed. The notice shows above the note with both values, the changes between the two versions, and a button to use either side's version; dismissing it removes it for everyone. Notes brought back after a delete and notes renamed to avoid a clash show a notice from their manifest entry. Who made a change comes from the manifest's new `peers` map: one Loro peer id per app session, with the person's name, client and device. Notice text is in [Architecture](architecture.md#offline-and-reconnect).
2. ~~Changes since you were last here.~~ Done: per device, a marker in the note list and a Changes tab with who changed which note and when, and the changes since the first of them when a note is opened from there.
3. ~~History view: group by author and session, compare any two versions, restore a section or a property, named versions.~~ Done: a History button next to the editor modes. Sessions are one peer id with no gap over ten minutes. Any two versions (sessions, named versions, now) can be compared; against the current version each property and each changed block of lines has a restore button, and the whole note can be restored. Restores are new edits. Named versions are stored in the doc's `versions` map.

Tests: browser checks M16 (authors), N1–N5 (notices), R1–R3 (changes since last here) and H1–H3 (history) in `npm run test:web`, 73 in all.

Follow-ups:
- a property set on both sides keeps Loro's winner (the peer with more history), not the later edit by wall-clock time
- the kanban card and the table cell do not show the notice yet, only the note
- edits made while both people are online get no notice, by design; two people setting the same property at the same moment online are not flagged
- "Use …'s version" sets the whole note to that version, which also drops the other side's edits elsewhere in the note; history keeps them. Restoring a single block is in the history view
- "changes since you were last here" is per device and uses timestamps from the device that made the change, so a clock far behind can hide a change. Changes from your own name on other devices count as yours
- history shows one note at a time; renames and deletes are in the manifest's history, which has no view yet
- the vault bridge's changes have random peer ids and are named "a change on disk" from their commit message; the desktop could register them with the device name

## Phase 5: agents

1. ~~MCP server with scoped tokens.~~ Done: `/mcp` on the server (Streamable HTTP, JSON answers) with tools to list, read, search and query notes, backlinks, and create, update, edit, move and delete notes or set properties. Tokens are per agent, `read` or `write`, optionally limited to a folder, stored as SHA-256 hashes in the workspace database, and made and revoked in Settings ("Agent access"), which also shows the Claude Code command. The main token works as the owner. Reads come from a replica of every doc kept by an in-process client of the workspace, with an in-memory index from the core; writes are Loro edits sent through the workspace and answered after the ack. Each token edits with its own peer id, registered in the manifest's `peers` map with the token's name, so history names the agent. See [the server README](../crates/nisaba-server/README.md#agents-mcp).
2. On desktop, host the user's agent CLIs on the vault, with edits attributed in history.

Tests: `tests/mcp.rs` in the server (auth and scopes, every tool, a write reaching another client and the vault folder, a concurrent edit, attribution), and browser checks S5–S6 (create a token in Settings, use it, revoke it), 75 in all.

Follow-ups:
- the desktop app's local server gets a new port on each start, so an agent pointed at it stops working after a restart; for now agents should use the remote server
- no SSE stream, server notifications, resources or prompts; batches are not accepted
- the replica holds every doc in memory and syncs the whole workspace on the first call, which a large vault will feel; it could share the vault bridge's replica in vault mode
- `[[wikilinks]]` are not rewritten when an agent moves a note (nor when a person does)
- folder limits compare with case, so `Projects/` and `projects/` are different folders even on Windows
- tokens belong to one server: a token made on the desktop's local server does not reach the remote one, and the reverse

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
