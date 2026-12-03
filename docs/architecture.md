# Architecture

This describes the rebuild decided in December 2026. The core library, the server, the web client and the desktop app follow it; the March 2026 prototype they replace is described under [Prototype status](#prototype-status) at the end. Test results that back these decisions are in `spikes/`.

## Overview

Nisaba keeps a folder of Markdown files in sync between people and devices. Each file has a CRDT document that holds its live editing state and its history. The `.md` file is written out from that document after every change, and edits made to the file by other programs are merged back in.

```
 Desktop                                         Browser
 ┌──────────────────────────────────────┐        ┌──────────────────────────┐
 │ vault/*.md                           │        │ web UI                   │
 │    ⇅ file bridge                     │        │ Loro docs in IndexedDB   │
 │ local server (Loro docs, index)      │        │ index in SQLite (OPFS)   │
 │    ⇅                                 │        └────────────┬─────────────┘
 │ web UI in a Tauri window             │                     │
 └──────────────────┬───────────────────┘                     │
                    │        WebSocket sync protocol          │
                    └──────────────┬──────────────────────────┘
                                   │
                       Workspace server (same binary)
                       one SQLite file per workspace
                       Markdown folder kept current
```

There are four parts:

1. A **core library** in Rust that parses Markdown, writes it back out, diffs text, builds index rows and turns view queries into SQL. It compiles to native code for the server and desktop, and to WebAssembly for the browser, so there is one implementation.
2. A **server binary** that stores workspaces and relays changes. It runs in `single` mode for self-hosting and on the desktop, and in `multi` mode for hosted workspaces.
3. A **web client** with the editor and views. It works offline in the browser.
4. A **desktop app**: a Tauri window around the web client, talking to a local copy of the server that also watches the vault folder.

## Data model

### One file is one record

Each `.md` file is one record. A topic in a content pipeline is one file and one kanban card. There are no stored IDs for parts of a file. The index may list checklist items and headings as read-only entries, which needs no IDs.

### Identity

Every file has an `id` in its frontmatter, a short random string generated on creation. The path is not the identity. The vault manifest maps ids to paths, so a rename is a path change and keeps history and links.

```yaml
---
id: 01JTOPIC0001
type: topic
status: in progress
owner: "[[Theo]]"
tags:
  - ai
  - tooling
---
# Why I still use Notion
```

### The document behind each file

Each file has one [Loro](https://loro.dev) document with:

| Container | Holds | Merge behaviour |
|---|---|---|
| `body` (text) | Everything after the frontmatter | Character-level merge |
| `props` (map) | Scalar properties such as `status`, `due`, `owner` | Per key. When two people set the same key, the app picks the later edit by wall-clock time and shows a notice. |
| `set:<key>` (map per list property) | List properties such as `tags`, `authors`. Each value maps to `{on, pos}`: whether it is in the list, and a position key. | Per value, so two people adding different tags both keep theirs, and a removal on one side and an addition on the other both apply. The list keeps its order. |
| `keys` (map) | A position key per frontmatter key, so the file keeps its key order. `id` has none. | Per key. Keys without a position come after the others, by name. |

Loro's own rule for concurrent map writes orders them by a logical clock, not by time, so the person with more history wins. The app stores a timestamp with each property value and resolves by time instead.

#### List order

A list is the values that are on, sorted by position key and then by value. Position keys are fractional indexes: short strings over `0-9A-Za-z` with a key between any two others, so inserting or moving a value changes only that value's position. The core works out the edits (`plan_list` in `crates/nisaba-core/src/order.rs`): values that are already in order keep their positions, and the others get positions between their neighbours. Unchanged order makes no edits.

Keys are generated without randomness, so two people who insert at the same place offline get the same key, and the value decides the order. Each value's entry is a Loro mergeable map, so two people adding or moving the same value write to one entry: a move on one side and a removal on the other ends with the value removed.

Documents written before lists kept their order hold `true` or `false` per value. `true` counts as a position that sorts first, so those lists read sorted, as before, and the file does not change. An entry gets a position only when an edit needs one, such as a reorder or an insert before it.

### Writing the file

The file is a deterministic projection of the document. `id` comes first, the other keys follow in the order the file had (`keys` positions, the same scheme as list order; `sort_keys` and `plan_keys` in the core), YAML is written in one normalised style, and line endings are LF. Lists are written in their order in the document, which is the order the file had when it was read: `authors: [Smith, Adams]` stays `Smith, Adams`. YAML comments in frontmatter do not survive. Re-reading a file the app wrote produces no edits, which the spike confirmed.

Documents written before keys kept their order have no `keys` map, so their keys read sorted, as those files were written, and nothing changes until a file is edited in another order. A key added by a client that gives it no position goes last.

An edit to a file from another program that changes the order of a list moves the values that changed place. Moving a key works the same way. Values added in the file get positions between their neighbours in the file.

Property values use formats that Obsidian's Properties panel also reads: quoted `"[[links]]"`, YAML lists, ISO dates. The vault stays useful when opened in Obsidian or any other Markdown editor.

### Vault manifest

Each workspace has one manifest document with a map of `id` to `{path, deleted, deletedAtVersion}`. It records:

- renames, as a path change
- deletes, with the version of the file's document at the moment of deletion, so a later edit can be detected
- path collisions, such as two people creating `untitled.md` offline. The second gets `untitled (2).md`, and the resolved name is stored in the manifest when the collision is first seen. A computed name would shift if the other file were deleted.

### Schemas and views

Schemas and saved views are files in the vault under `.nisaba/`, so they sync and stay with the notes. Per-user preferences such as the last open view and column widths stay local (`localStorage` in the browser).

Schema files keep the format from the original design. They live in `.nisaba/schemas/`; a note uses one through its `type` property:

```yaml
---
type: schema
name: topic
version: 1
properties:
  status:
    type: select
    options: [to stream, recorded, in progress, done]
  release_date:
    type: date
  owner:
    type: relation
    target_type: person
---
```

Property types are `text`, `number`, `date`, `select`, `multi_select`, `relation` and `checkbox`. A property can also be written as `release_date: date` when it needs no options.

Saved views live in `.nisaba/views/`, one view per file, in Nisaba's own format. A view is a Markdown file with frontmatter like every other record, and each setting is a top-level key, so two people changing different settings merge cleanly. `nisaba_view` is the format version:

```yaml
---
nisaba_view: 1
type: view
name: Topic board
layout: kanban                  # table, kanban or calendar
filter:
  all:
    - type == topic
    - any:
        - status != done
        - priority >= 3
columns:                        # visible properties, in order
  - file.name
  - status
  - owner
sort:
  - release_date desc
  - file.name asc
group_by: status                # kanban columns
date_property: release_date     # calendar
---
```

- `columns` and `sort` are lists and keep their order (see [List order](#list-order)). A sort item is a property, then `asc` or `desc`.
- `filter` is a group: `all` (every item matches), `any` (at least one) or `not` (none). Items are conditions or other groups. A single condition can be written as text, and a plain list counts as `all`. An empty group filters nothing out.
- A condition is `property op value` with `==`, `!=`, `>`, `>=`, `<`, `<=`, `contains`, `!contains`, `is empty` or `is not empty`. A number compares as a number, anything else as text, so ISO dates compare in date order. On a list property `==` matches any item. There is no formula language.
- Besides frontmatter keys, conditions and sort can use `file.name`, `file.path`, `file.folder` and `file.tags`.

The filter is a nested value, so the document stores it as one value and replaces it whole when it is edited. If two people edit the filter of one view at the same time, the later edit wins, and history has the other. The file writes it in the same normalised YAML that reading it back produces, so re-reading the file makes no edits.

Files without `nisaba_view` are in the provisional format used before version 1, which had `filters` as a flat list and `order` and `sort` as comma-separated text. They are still read, and the first change to such a view from the app writes the whole file in version 1.

The core library parses view files, writes their frontmatter (`view_props`) and turns them into SQL (`crates/nisaba-core/src/view.rs`), so every host runs the same query and writes the same file. Importing and exporting Obsidian `.base` files could be added later as a converter; the format does not depend on Bases.

### Index

The index is a SQLite database built from the documents. It lives outside the vault, in the app data folder on desktop and in OPFS in the browser. Deleting it loses nothing. Views (table, kanban, calendar), full-text search (FTS5 over file name, title and body) and backlinks query it.

In the browser, the index runs in a worker (`apps/web/src/index/`) with the core library as WebAssembly and the official SQLite WebAssembly build on the OPFS SAH-pool VFS, which needs no cross-origin isolation headers. Rows come from the core's `index_rows`, from the Loro documents the browser already stores, so the index works offline. It is updated per document as documents change. At startup it compares a fingerprint of each stored document with the one it indexed and only re-indexes the ones that changed. If the stored schema version differs from the app's, it is dropped and rebuilt. The SAH pool can only be opened by one tab at a time, so the writing tab keeps the index on disk and read-only tabs build their own in memory. If OPFS is not available the writing tab also falls back to memory, and the footer says so.

## Sync

### One write path

Every change goes through the document: typing, a kanban drag, a property form, an agent editing a file. There is no REST endpoint that writes content. The prototype had two write paths that did not know about each other, and most of its sync bugs came from that.

### Creating documents

Only one place creates a document from Markdown. If two devices each load the same file into a fresh document and then sync, the body appears twice. The spike reproduced this.

- The device that first meets a file with no known document creates it, in a deterministic way, so the same file content on two devices produces identical documents that merge into one.
- If two devices create documents for the same `id` with different content before syncing (for example after a git clone), the server keeps the first and turns the second into a conflict copy with a new `id`. This is planned and not yet tested.

### Protocol

Messages carry a version number (`v`) so clients and servers of different versions can detect each other. On connect:

1. The client sends the manifest version, the last server sequence number it saw, and versions for documents it changed while offline.
2. The server replies with all missing updates in one batch and asks for what it lacks.
3. After that, both sides stream live updates.

In the spike, reconnecting a 5,000-document vault with 20 changed documents took 32 ms and 4 messages. That version sent a version vector for every document, 182 KB, which the sequence number replaces.

Clients authenticate with a token. Hosted workspaces need per-user tokens and permissions.

### Storage

- **Server.** One SQLite file per workspace holds the update log, document snapshots, the manifest and permissions. A background job compacts the update log into snapshots and keeps history according to the retention setting.
- **Desktop.** The app runs the server, which stores documents in the app data folder, outside the vault (see [Desktop](#desktop)).
- **Browser.** Documents are stored in IndexedDB, one database per server and workspace. One tab per browser writes it: the tab that holds a Web Lock. Other tabs are read-only and can ask the writer to hand over. See `apps/web/src/sync/tabs.ts`.

## Desktop file bridge

The bridge keeps the vault folder and the documents in step. These rules come from the spikes and from YAOS, an Obsidian sync plugin whose authors wrote down what failed for them.

1. Watcher events only mark a path dirty. One loop per path imports changes, so two writes to one file never race.
2. The bridge records a hash of every file it writes. A watcher event whose content matches is the bridge's own write and is ignored. Timers are not used for this.
3. External edits are imported line by line. Character-level diffs mangle text when two people rewrote the same sentence: `Notion went down mid-recorcrashed while I wasng,wice.` Line-level import keeps both sentences.
4. An external edit is diffed against the version the bridge last wrote to disk, not against the latest document. Otherwise, typing that arrived while an agent was editing the file gets erased. The bridge keeps the last 16 written versions and picks the closest match.
5. A file that appears with a known `id` at a new path is a rename. A second file with the same `id` is a copy and gets a new `id` written into it. A new file without an `id` gets one.
6. On start, the bridge compares each file with the hash it last wrote and imports files changed while the app was closed. Not yet tested.
7. Writing back an exact older version of a file looks like no change. Reverts go through the history view instead.

Agent edits to files go through the same rules as edits from vim or git.

## Offline and reconnect

Both the desktop app and the browser work fully offline, for days if needed. The rule for reconnecting: if two changes can merge without anyone thinking about it, merge them without asking.

| Situation | What happens |
|---|---|
| Edits to different paragraphs or different properties | Merge, no notice |
| Two people add different tags or relations | Both kept, no notice |
| Two people set the same property differently | One value wins (for now Loro's rule; by wall-clock time is planned). A notice above the note names both values, with the other one click away. |
| Both sides edited the same lines | Merge, then a one-line notice at the top of the note with "Show changes" and "Use …'s version" for each side |
| A file was deleted on one side and edited on the other | The file comes back, with a notice |
| A rename on one side, a rename on the other | Later rename wins, recorded in history |

The app records the document version before each reconnect merge, which makes "Undo merge" one action. A sidebar marker and a "changes since you were last here" view show what others did, coloured by author.

How the notices work: the client that reconnects knows its version from before the handshake, and the server sends its own version for each doc it needs changes for. Their common history is the base (for each peer, the lower count). The client compares the properties at the base, at its version and at the server's, and the body lines each side's changes touched (from Loro's diff, so the check does not guess). A property both sides set to different values, or a line both sides changed, gives a notice. Lists are left out, since they merge value by value. The notice goes in the doc's `notices` map, which the file never shows, so every device sees it and dismissing it removes it for everyone. It keeps both versions, so the note can show the changes between them or be set back to either side's version as a new edit. Edits made while both people are online get no notice; they see each other type.

"Changes since you were last here" is kept per device: when the app was last open, when each note was last open, and the peer ids this device used. A note gets a marker in the list and a row in the Changes tab when it has changes from someone else, or from an edit on disk, with a timestamp after both. Your own changes from other devices count as yours when they carry your name. Opening the note clears the marker, and when it is opened from the Changes tab, a line above it shows the changes since the first of them.

Who made a change comes from the manifest's `peers` map: each app session uses one Loro peer id for all docs and records the person's name, the client and the device there. Changes the vault bridge made carry the commit message `external edit` or `seed` and are shown as changes on disk.

No product we looked at flags two people setting the same field. Notion, Linear and Figma all let the later write win without saying so.

## History

History is the safety net, so it has to be good:

- Stored on the server and shared by every device, kept for a long time. Text is small.
- Every change records the device, the person, a timestamp from when it was made (even offline) and a message. Agent edits say so, for example "Claude Code via Nico".
- Grouped by author and by editing session.
- Any two versions can be compared.
- A section, a paragraph or one property can be restored. Restores are new edits, so later work by others stays.
- Named versions.

In the spike, opening a note as it was at an earlier version took 16 ms.

The history view reads the note's Loro doc. A session is the changes of one peer id (one app session) with no gap over ten minutes; the person and device come from the manifest's `peers` map. Comparing two versions forks the doc at each and diffs the properties and the body lines (the core's line diff, in the index worker). Restoring a property sets it, restoring a block of lines replaces the current lines with the old ones, and restoring the whole note applies Loro's diff from now to the old version; each is a new edit with a commit message. Named versions are kept in the doc's `versions` map. Notices and version names are left alone by restores.

## Components

### Core library (Rust)

Plain functions with no CRDT types in them:

- `parse(markdown) -> {props, body, links, tasks}`
- `project(props, body) -> markdown`
- `diff(old, new) -> line edits`
- `index_rows(record) -> rows`
- the index schema, full-text search, backlinks and outbound links as SQL
- schema and view files parsed, and a view turned into SQL

Each host applies the results to its own Loro documents and runs the SQL. Keeping CRDT types out of the core avoids two WebAssembly modules in the browser each holding a copy of the same document.

### Server (Rust: Axum, tokio, rusqlite, loro)

One binary in two modes:

- `single` serves one workspace directory. Self-hosters run it in Docker and reach it however they like, for example over Tailscale. The desktop app runs it locally.
- `multi` serves many workspaces for the hosted version.

It also:

- keeps a Markdown copy of each workspace current: a mounted folder for self-hosters, and a git mirror or download for hosted users. This is always on, so web-only users still own plain files.
- exposes an MCP endpoint at `/mcp` with scoped tokens (see [Agents](#agents)).

### Web client

- Svelte 5 for the UI.
- CodeMirror 6 with `loro-codemirror` for editing, live cursors and undo. The spike found two bugs in `loro-codemirror`: undo left the editor out of step with the document, and a sync batch containing a property change and a body change dropped the body change. Both fixes are a few lines and should go upstream. Until then the project carries a patched copy in `apps/web/src/vendor/loro-codemirror/`.
- `loro-crdt` using the web build with a separate `.wasm` file, 1.3 MB gzipped.
- The core library as WebAssembly, and the official SQLite WebAssembly build on OPFS in a worker for the offline index.
- Large views only render visible rows. A 2,000-row table rendered in full took 429 ms in WebKitGTK and 238 ms in Chromium; with only visible rows drawn, the view query and first render of 2,000 rows take well under 300 ms in Chromium (`npm run test:web`, check P2).

### Desktop

A Tauri 2 window around the web client from `apps/web`, with `crates/nisaba-server` running inside the app process in vault mode on the folder the user picked. The window is thin, so moving to Electron later would be cheap: the same page and the same server library, with a different shell around them.

Before committing to Tauri, repeat the Linux benchmark on Ubuntu 24.04 with Intel graphics. On CachyOS with WebKitGTK 2.54 and NVIDIA it matched Chromium for typing and scrolling, but that is close to the best case.

**The page.** The window loads the built web client from the app's own origin (`tauri://localhost` on Linux and macOS, `http://tauri.localhost` on Windows). That origin stays the same across launches, so IndexedDB, the OPFS index and the Web Lock keep working the way they do in a browser. The client asks the app for the server's address and token over IPC and then talks to the server as it would to a remote one, over `/sync` and `/api`. The service worker is not registered in the app, since its files come from the app itself. If the OPFS SAH pool cannot be opened (WebKitGTK has no `navigator.storage`), the index falls back to SQLite in memory and is rebuilt on each start, which the sidebar says, with the reason.

**The local server.** On launch the app opens the last vault: it starts the server on `127.0.0.1` on a free port with a new random token (32 bytes). Switching vaults stops the server, which writes out pending files, and starts one on the other folder; the page then reloads on the new address. Each start gets a new port and token, so the page keys its storage by vault (`desktop:<key>`) instead of by address. Other programs on the machine and pages in any browser can reach that port, so the server runs with two extra checks (`loopback_only` and `allowed_origins` in its config):

- Every request needs the token, `/healthz` included.
- Requests whose `Host` is not `127.0.0.1`, `localhost` or `[::1]` are refused. A web page can point a name it owns at 127.0.0.1 (DNS rebinding) and then call the server as its own origin; its requests still carry its own name in `Host`.
- `/sync` and `/api` refuse browser requests from any origin but the app's. Requests without an `Origin` header come from programs, not pages, and only need the token. The app's origins also get CORS headers.

The token reaches the page over IPC, not in a URL. It does appear in the WebSocket URL (`?token=`), since browsers cannot set headers on a WebSocket, but that URL goes to the local server only, which does not log it.

**IPC.** The app's commands are declared in `build.rs`, so each is a permission the window's capability must grant: read the state, choose a folder, open a vault, retry, forget a recent vault, set the remote server, check for and install an update. Plugin commands are not exposed to the page: the folder dialog and the updater are called from Rust. Notes never pass through IPC. The capability applies to the main window and the app's own origin only. Links to other sites open in the default browser, and pages cannot open new windows.

**Data.** Nothing but notes and `.nisaba/*.md` goes into the vault:

```text
<app data>/                   %APPDATA%\dev.nisaba on Windows, ~/.local/share/dev.nisaba on Linux,
                              or data\ next to Nisaba.exe in the portable build
  settings.json               recent vaults; the first is opened on launch
  nisaba.log                  the app's log
  vaults/<key>/               one per vault, keyed by a hash of the folder's path
    vault.json                which folder this is
    upstream.json             the remote server and its token
    main/workspace.db         the server's SQLite file: docs and history
  webview/                    portable build only: the window's storage
```

A vault moved to another folder gets a new data folder. Its files keep their ids, so nothing is lost but the local history, which the remote server also has. The token for the remote server is stored in `upstream.json`, created with mode 600 on Linux and macOS; on Windows the app data folder is already private to the user. The OS keychain was left out: on Linux it needs a running Secret Service, which not every desktop has, and the portable build would lose its token on another machine.

**Remote server.** The settings take the remote server's address and token, the same as `NISABA_UPSTREAM_URL` and `NISABA_UPSTREAM_TOKEN`, and restart the local server with them. The settings page shows the link's state from `/api/upstream/status`, and the files the bridge holds back or could not read from `/api/vault/status`, with buttons to confirm or restore held-back deletes. A browser shows the same panels when the server it talks to runs in vault mode or with an upstream.

**Removable drives.** A vault folder missing at launch is never created: the window explains and offers to try again or pick another folder. If the folder disappears while the app runs, the bridge stops reading, writing and deleting until it is back (so an unplugged drive does not turn into deletes, and writes do not recreate the folder on another disk), the window shows a notice, and changes from other devices are written when it returns.

Security rules for the desktop:

- The page has no file access. Files are read and written by the server's vault bridge, inside the vault only.
- A content security policy is set; the page may connect to itself, IPC and `127.0.0.1` only.
- No user or agent HTML runs in the main window.

## Hosting

Self-hosted and hosted run the same code.

- A workspace is a directory: one SQLite file plus attachments. Exporting a workspace is copying the directory. Deleting one is deleting it.
- In the hosted version, one node owns each live workspace and holds its documents in memory with a memory budget. Start with one node. Add a placement table and routing by workspace id when one node is not enough.
- Each workspace's SQLite file is replicated to object storage, with Litestream or with snapshots and log segments written directly.
- A small Postgres database holds accounts, billing and workspace placement. It holds no notes.
- Later, each workspace can run in its own container that stops when idle.

Relay, a collaboration plugin for Obsidian, splits its service the same way: an open-source data server plus a closed service for accounts. That split fits an AGPL project with a paid hosted version.

## HTML, plugins and agents

### HTML

Inline HTML is part of standard Markdown, so the editor allows it. It is cleaned with DOMPurify before rendering.

HTML that runs scripts, such as custom widgets, agent-built dashboards and MCP Apps, renders in an `<iframe sandbox="allow-scripts">` without `allow-same-origin`. It gets its own content security policy and talks to the app only through `postMessage`. Claude artifacts, MCP Apps and SilverBullet widgets use the same approach.

Anything essential must read as plain Markdown. Script-driven blocks show as code in other editors.

### Plugins

Not before the data model has stopped changing, because a plugin API freezes whatever sits under it. The planned shape follows SilverBullet:

- one small API that the app itself also uses
- plugin logic in web workers and plugin UI in sandboxed iframes
- permissions declared in a manifest and checked by the API
- installed from a git URL pinned to a commit, with no store

### Agents

- **First, an MCP server.** Built: `/mcp` on the server, with tools to list, read, search and query notes, follow backlinks, and create, update, edit, move and delete notes or set their properties. Each agent has its own token, read-only or read-write, optionally limited to one folder; the owner makes and revokes them in Settings. The server keeps a replica of every doc for it, as a client of the workspace like the vault bridge, with an in-memory copy of the index the web client uses. Its writes are ordinary Loro edits sent through the workspace, so they merge with everyone else's, and each token's changes show in history under the token's name. Details in [the server README](../crates/nisaba-server/README.md#agents-mcp).
- **On the desktop and on self-hosted setups,** the app can host the user's own agent CLIs (Claude Code, Codex) on the vault through a terminal pane or Zed's Agent Client Protocol. Their file edits go through the file bridge and show in history under the agent's name. The protocol is still changing, so this comes late and sits behind an interface.
- **In the hosted version,** no agents run on the server. Users connect their own agents through the remote MCP endpoint.

Scheduled agents that keep records up to date are a likely later feature. They need run limits and visible diffs from the start, since runaway cost and agents triggering each other are the main complaints about Notion's version.

## Tech choices

| Layer | Choice | Why | Rejected |
|---|---|---|---|
| Core and server | Rust | One implementation for desktop, server and browser through WebAssembly. Small static binary and low memory per hosted workspace. | Go: weak WebAssembly output and immature CRDT libraries, so the browser would need a second implementation. TypeScript: close second, fastest to build, but higher memory per workspace and weaker history support. |
| CRDT | Loro 1.19 | Built-in history with author and real timestamps per change, checkout of any version, same Rust code natively and in the browser, memory budgets | Yjs/yrs: more mature editor bindings, weaker history until Yjs 14 is stable. Fallback if Loro fails. Automerge 3: good history, sync tooling centred on JavaScript and unproven for large vaults. |
| Editor | CodeMirror 6 | Markdown stays text | ProseMirror-style editors make Markdown an export format |
| Desktop shell | Tauri 2 | Benchmark showed parity with Chromium for typing and scrolling on Linux, 3.4 MB `.deb` against 102 MB | Electron: same Chromium everywhere and stronger isolation for plugins. Fallback if the Ubuntu and Intel test fails. |
| UI | Svelte 5 | Plugins run in iframes and workers, so the framework does not leak into the plugin API | |
| Storage | SQLite everywhere, one file per workspace | Isolation by file, simple export, same code for self-host and hosted | Shared Postgres for notes |
| Protocol | WebSocket | Low latency, one connection per client | |

## Spikes

| Spike | Where | Result |
|---|---|---|
| Loro merge behaviour | `spikes/loro-offline` | Passed, with two rule changes: line-level import, and time-based resolution for properties |
| Editor, sync server, file bridge | `spikes/loro-sync` | 29 of 29 checks passed, after fixes for two `loro-codemirror` bugs and for agent edits |
| Linux webview | `/home/sage/nisaba-spikes/linux-webview` on the CachyOS machine | WebKitGTK matched Chromium for typing and scrolling, 1.5 to 1.8 times slower first render |

Still untested:

- two browser tabs offline at once (avoided: only one tab per browser writes)
- Firefox, Safari and mobile browsers
- files changed while the desktop app is closed
- file watching on Linux and macOS, case-only renames, moves between folders
- the Rust server, per-user auth, real networks
- Tauri on Ubuntu 24.04 with Intel graphics

## Prototype status

The March 2026 prototype was a few days of work. The rebuild replaced its sync layer and data model, and its code was removed in Phase 3, apart from the editor's live preview and wikilink completion, which moved into `apps/web`.

Known problems in the prototype:

- **Two write paths.** REST writes bypass the live document, so kanban moves are lost.
- **Path as identity.** A rename creates a new document.
- **No saved client state.** Offline edits are discarded on the next open.
- **Positional `block_ids`.** They were never written, and every non-empty line became a block.
- **Unsafe preview (fixed in v0.1.2).** Notes rendered without sanitising and the Tauri file commands accepted any path, so a synced note could read and write files on a collaborator's machine. The preview now goes through DOMPurify, both clients have a content security policy, and file commands only accept paths inside the vault picked in the folder dialog.
