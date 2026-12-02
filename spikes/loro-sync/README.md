# Spike: Loro sync server, browser editor and vault bridge (2026-12-02)

Throwaway test of the sync design from `spikes/loro-offline` over a real network: a WebSocket server with SQLite, a CodeMirror editor in the browser, and a Node process that mirrors a folder of `.md` files. Loro 1.19.1, loro-codemirror 0.3.3, CodeMirror 6, Node 24, Edge 158 headless on Windows 11.

The server is Node, not Rust. This spike tests semantics and the protocol. The production server is planned in Rust/Axum, and the protocol here is small enough to port as is.

## How to run

```
npm install
npm test            # builds the client, starts the server, runs every check (about 20 s)
npm test -- BC      # only sections B and C (setup always runs). D needs C. G needs C.
BROWSER=chrome npm test   # use installed Chrome instead of Edge
```

The test spawns `server.js` on port 18790 and uses `tmp/` for SQLite files and two vault folders. Results also land in `results.json`.

By hand:

```
npm run build
npm run server                                   # port 18788, token dev-token, SQLite in ./data
node bridge.js ./vault                           # mirrors ./vault to workspace "default"
# drop a .md file in ./vault, copy the id the bridge writes into its frontmatter, then open
http://localhost:18788/?ws=default&doc=<id>&name=A
```

(Ports 8787, 8790 and 18787 were already taken on the test machine, hence the odd numbers.)

## Files

| File | What it does |
|---|---|
| `proto.js` | Wire format. One binary frame = u32 header length, JSON header with `v: 1`, raw Loro blobs. |
| `server.js` | WebSocket server. One SQLite file per workspace, one row per Loro update. Handshake, live fan-out, presence relay, "edits beat deletes". |
| `sync-client.js` | Client used by the browser, the bridge and the tests. |
| `manifest.js` | Vault manifest helpers, non-colliding path projection, ids. |
| `lib.js` | Markdown to doc and back (adapted from the earlier spike). Line-level import, fork-based merge of external edits. |
| `bridge.js` | Desktop vault bridge. |
| `client/main.js`, `public/` | Browser editor, service worker, page. |
| `build.js` | esbuild bundle, plus a patch for loro-codemirror (see problem 2). |
| `test.js` | All checks. |

### Protocol

```
C->S hello {v, token, name, subscribe, docs[]}  + one version vector per doc the client has
S->C sync  {v, updates[], need[]}               + missing updates, then the server's VV for docs it lacks
C->S push  {v, updates[]}                        + what the server asked for
S->C ready
then: update {id} both ways, eph {id} (presence, relayed, not stored)
```

A wrong token closes the socket with code 4001. A different `v` closes with 4002. The manifest is doc `_manifest` with a map `files: id -> {path, deleted, deletedAtVersion, restoredAfterDelete}`. Only the device that creates a file creates its entry map, so a rename on one device and a delete on another both apply.

## Results

All 29 checks pass, on three runs in a row.

| Check | Result | Measured |
|---|---|---|
| New file without id gets one written into its frontmatter | PASS | |
| Wrong token rejected | PASS | close code 4001 |
| A1 Two pages type at different places, converge | PASS | |
| A2 Two pages type at the same spot at the same time | PASS | `xxxxxxxxYYYYYYYY` (or `YYYYYYYYxxxxxxxx`). No interleaving, nothing lost. |
| A3 Remote cursor rendered (`.loro-cursor`) | PASS | |
| A4 Undo in page 1 undoes only page 1's typing | PASS | only with workaround, problem 1 |
| A5 Local keystroke latency, 5,001-line doc | PASS | keydown to CodeMirror update 1.2 ms median (p95 2.8). Keydown to next frame 8.3 ms (p95 16.7), so within one frame. |
| A6 Remote latency, page A keydown to page B editor, localhost | PASS | 3 ms median, 4 ms p95 |
| B0 Page notices it went offline | PASS | `offline` event closes the socket |
| B1 Reload while offline, offline text still there | PASS | shell from the service worker, doc from IndexedDB, 27 ms |
| B2 Other page edits online meanwhile | PASS | |
| B3 Back online, both converge | PASS | 21 ms |
| C1 Editor change appears in the `.md` file | PASS | N = 23 ms median, 24 ms max (includes Playwright typing 6 chars) |
| C2 Agent overwrites the file (CRLF) while the browser types, both kept | PASS | only with the base-selection fix, problem 3 |
| C2b Agent's frontmatter change kept, file back to LF | PASS | |
| C2c Editor view equals Loro doc after a body + props import | PASS | only with the build patch, problem 2 |
| C3 No echo loop | PASS | bridge sent 1 update (the agent edit), then 0 while writing the file 20 times for 20 keystrokes |
| C4 Rename on disk becomes a manifest path change, same id | PASS | 52 ms to server (40 ms is the watcher debounce), 4 ms on to both browsers |
| C5 Copy on disk gets a new id | PASS | |
| C6 Two offline devices both create `untitled.md` | PASS | `untitled.md` (device 1) and `untitled (2).md` (device 2), same on both disks |
| D0 Delete reaches the server as a tombstone | PASS | |
| D1 Device that was offline editing reconnects, file returns on the deleting device | PASS | |
| D2 Restore recorded for a UI notice | PASS | `restoredAfterDelete: {at, reason, deletedAtVersion}` in the manifest |
| D3 Reverse order: offline delete arrives after the online edit | PASS | |
| G1 Same file with the same id appears on two offline devices (git clone) | PASS | body not doubled, with deterministic seeding (problem 4) |
| G2 Same id, different content on two devices | not solved | both bodies kept, one after the other |
| E0 Seed 5,000 docs (~1.7 KB each) in one push | info | 9.2 MB up, 1.6 s |
| E1 Fresh client, full sync of 5,000 docs | info | 0.63 s, 9.0 MB down, 4 messages |
| E2 Reconnect after 20 of 5,000 docs changed | PASS | 32 ms, 182 KB up, 2.9 KB down, 4 messages (one batch) |
| F1 Server killed mid-session, restarted | PASS | browsers and bridge back 0.4 s after restart. Text typed in the browser and a disk edit made while the server was down each appear once. |
| F2 Second kill/restart, SQLite reload | PASS | docs and manifest identical. 10 docs, 267 rows, 50 ms |
| F3 Reload of the 5,000-doc workspace | info | 5,021 rows, 0.2 to 0.3 s |
| F4 Still in sync after second restart | PASS | |

## Problems found

1. **loro-codemirror undo breaks the editor.** Pressing Ctrl+Z undid the right ops in the Loro doc, but page 1's view kept the old text and the console showed `No tile at position 119`. The plugin calls `undoManager.undo()` inside a CodeMirror state-field update. Loro 1.19 emits events synchronously, so the plugin's undo listener dispatches a second transaction while the first is running. After that, every remote change lands at the wrong offsets. Workaround in `client/main.js`: a higher-precedence keymap that runs `undo()` in a `setTimeout` (8 lines). Upstream fix is the same idea in `undo.ts`, small.

2. **loro-codemirror drops body changes that arrive with a frontmatter change.** Its import handler loops over the events in a batch and does `return` on the first event that is not the editor's text. Loro orders events by the order the receiving doc registered its containers. If the page reads `props` before the editor binds `body`, a batch with both arrives map-first and the body change never reaches the view. With a frontmatter line in the header (which Nisaba will have) this broke the very first sync: the editor stayed empty. `build.js` patches `return` to `continue` at bundle time. Upstream fix is two lines. Without it, any form that reads properties will make editors drift from the doc with no error.

3. **External edits need the right base, not the current doc.** Diffing an agent's file against the current doc reverts every edit that arrived after the file was written. Diffing against the last version the bridge wrote is not enough either. An agent reads the file, works, then writes. The bridge rewrites the file meanwhile, and the agent's write reverts those rewrites. Seen in C2 before the fix: the browser was typing `CONCURRENT-EDIT-FROM-BROWSER` and line 1 ended up as `CONCURR# Meeting notes`. Fix in the bridge: keep the last 16 projections per id, pick the one with the most lines in common with the new file as the base, apply the file with `updateByLine` on a fork at that base, and merge the fork. One catch: if someone writes back an exact earlier version on purpose (a revert), the bridge picks that version as the base and sees no change, so the revert is lost. A stale editor buffer saving old content gets the same treatment, which is the right result there. For reverts, the app should offer restore from history instead.

4. **Adopting an existing id seeds twice.** A vault cloned from git onto two machines has ids already. Each bridge creates the doc from the file, and on sync the body doubles (the earlier spike showed this in-process). Fix tried here: for an adopted id, seed with a peer id derived from `hash(id + content)`, timestamp 0 and a fixed message, then switch to a random peer. Identical files produce identical ops and Loro dedupes them (G1). Files that differ still produce two seeds and both bodies (G2). Proposed fix for that case: the server sees two root changes with message `seed` for one doc, keeps the first, and turns the second into a conflict copy file with a new id.

5. **The hello grows with the vault.** Reconnecting with 20 changed docs sent 182 KB up, because the hello carries 5,001 version vectors. It is one batch and took 32 ms on localhost, but on a phone that is 182 KB on every reconnect. Proposed fix: the server already has a global `seq` per workspace (the SQLite row id). The client stores the last `seq` it saw, sends `{sinceSeq}` plus version vectors only for docs it changed offline. The server answers from the rows after `sinceSeq`. Keep the full version vector exchange as a fallback when the server has compacted past `sinceSeq`.

6. **One SQLite row per keystroke.** 267 rows for 10 small docs after this test. Reload is still fast (5,021 rows in 0.25 s), but rows grow without bound. Needs compaction: replace a doc's rows with one snapshot row in a transaction once it passes N rows or goes idle.

7. **Derived collision paths can move files.** `untitled (2).md` is computed from the manifest, not stored. If someone deletes `untitled.md`, the other file renames itself on every device to `untitled.md`. Proposed fix: the first bridge that sees a collision writes the computed name into the manifest. The rule is deterministic, so two bridges doing it at once write the same value.

8. **Browser bundle is 6.1 MB.** That is the base64 build of loro-crdt, chosen so esbuild needs no WASM loader. Use `loro-crdt/web` with a separate `.wasm` file (1.3 MB gzipped, per the earlier spike).

9. **Bridge reconcile reads every file.** Each manifest change runs `reconcile()`, which reads every file on disk. Fine at 10 files, not at 5,000. Reconcile should only touch manifest entries that changed (Loro gives the changed keys in the event).

10. **Measurement trap.** `performance.timeOrigin + performance.now()` differs between Chromium renderer processes by about 100 ms, which first made remote latency look like 106 ms. Use `Date.now()` when comparing times across pages.

## Not tested

- The Rust server. Real networks: latency, packet loss, TLS, proxies that drop idle WebSockets.
- Real auth. One shared token, no per-user identity, no per-workspace permissions, no token expiry.
- Several tabs of one browser profile. Each tab writes a whole snapshot per doc to IndexedDB, so two tabs offline can overwrite each other's saved edits. Likely fix: store updates append-only and compact, or let one tab own storage via Web Locks.
- Firefox, Safari, mobile.
- Presence after reconnect (presence state is not re-sent), presence with many users, the cursor name label.
- Bridge restart. Its echo hashes and recent bases live in memory. Edits made to files while the bridge is not running.
- macOS and Linux file watching, case-only renames, moves between folders, very large files, attachments.
- Property conflict notices from the earlier spike are not wired into this flow.
- Undo after a reconnect that merged remote lines into the same region.
