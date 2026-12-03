# nisaba-server

The sync server: it stores each workspace's Loro documents in one SQLite file, relays changes between clients over a WebSocket, and keeps a Markdown copy of every workspace on disk. In [vault mode](#vault-mode) the Markdown folder works both ways: edits made to the files by other programs are merged back into the documents. See [docs/architecture.md](../../docs/architecture.md) for where it fits and [PROTOCOL.md](PROTOCOL.md) for the wire protocol.

It runs on its own (Docker, `cargo run`) and inside the desktop app, which uses it as a library (`nisaba_server::start`) in vault mode on the user's folder. This crate only has `single` mode so far: one workspace per server. With [upstream sync](#upstream-sync) a server can also replicate its workspace to another server, as the desktop app does.

## Running

```
cargo run --release
NISABA_TOKEN=change-me NISABA_DATA_DIR=/srv/nisaba cargo run --release
```

`nisaba-server healthcheck` requests `/healthz` on the local port and exits 0 on a 200, for Docker's `HEALTHCHECK`.

Routes:

- `/sync`: the WebSocket, behind the token
- `/api/vault/status`: in vault mode, whether the folder is `missing`, the files the bridge could not import and why, and the deletes the [guard](#mass-delete-guard) is holding back, behind the token (404 otherwise)
- `POST /api/vault/deletes`: in vault mode, `{"action": "confirm"}` or `{"action": "restore"}` for held-back deletes, behind the token
- `/api/upstream/status`: with [upstream sync](#upstream-sync), the state of the link, behind the token (404 otherwise)
- `/api/agent-tokens`: list (`GET`), create (`POST`) and revoke (`DELETE /api/agent-tokens/<id>`) tokens for agents, behind the token. See [Agents (MCP)](#agents-mcp).
- `/mcp`: the MCP endpoint for agents, with an agent token or the main token
- `/healthz`: `ok`, no token (with `NISABA_LOOPBACK_ONLY`, behind the token)
- everything else: the web client from `NISABA_WEB_DIR`, if set, with the prototype server's content security policy plus `'wasm-unsafe-eval'`, which the client needs to run Loro as WebAssembly

## Configuration

| Variable | Default | Meaning |
|---|---|---|
| `NISABA_ADDR` | `0.0.0.0:8765` | Listen address. `NISABA_SYNC_ADDR` from the prototype is read if this is unset. |
| `NISABA_DATA_DIR` | `data` | Folder that holds the workspace folders |
| `NISABA_WORKSPACE` | `main` | Name of the workspace (letters, digits, `-`, `_`) |
| `NISABA_TOKEN` | unset | Shared token. Without it the server logs a warning and lets anyone in, as the prototype did. |
| `NISABA_WEB_DIR` | unset | Serve the built web client from this folder |
| `NISABA_MODE` | `single` | `multi` is not built yet |
| `NISABA_COMPACT_MIN_ROWS` | `200` | Compact a doc once it has more update rows than this... |
| `NISABA_COMPACT_IDLE_SECS` | `60` | ...and none of them is newer than this |
| `NISABA_DOC_IDLE_SECS` | `600` | Drop a doc from memory after this long unused |
| `NISABA_MARKDOWN_DEBOUNCE_MS` | `500` | Wait this long after the last change before writing a file's Markdown copy (or vault file) |
| `NISABA_VAULT_DIR` | unset | Vault mode: keep this folder and the workspace in step both ways, instead of writing `markdown/` |
| `NISABA_VAULT_DELETE_GUARD_FILES` | `20` | Vault mode: hold back disk deletes of more than this many files at once... |
| `NISABA_VAULT_DELETE_GUARD_PERCENT` | `25` | ...that are also more than this percentage of the vault (0 to 100). Both must be passed. |
| `NISABA_UPSTREAM_URL` | unset | Upstream sync: `ws://` or `wss://` URL of another server's `/sync`. Add `?workspace=<name>` for a remote workspace with another name than the local one. |
| `NISABA_UPSTREAM_TOKEN` | unset | Token for the upstream, sent as `Authorization: Bearer` |
| `NISABA_LORO_MEMORY_MB` | unset | Soft memory budget for all live Loro docs. Above it Loro frees caches. |
| `NISABA_MAX_MESSAGE_MB` | `256` | Largest WebSocket message accepted |
| `NISABA_LOOPBACK_ONLY` | `0` | `1`: answer only requests whose `Host` is `127.0.0.1`, `localhost` or `[::1]` (403 otherwise), and put `/healthz` behind the token too. Needs `NISABA_TOKEN`; the server refuses to start without it. See [Access checks](#access-checks). |
| `NISABA_ALLOWED_ORIGINS` | unset | Comma or space separated list of page origins. When set, a request to `/sync` or `/api` that carries an `Origin` header not in the list gets 403, and these origins get CORS headers. Requests without `Origin` (other programs) only need the token. |
| `RUST_LOG` | `info` | Log filter |

## Access checks

Every request to `/sync` and `/api` needs the token, as `Authorization: Bearer <token>` or `?token=` on the WebSocket URL (browsers cannot set headers on a WebSocket). `/mcp` takes the main token or an agent token, as `Authorization: Bearer` only; agent tokens work nowhere else. The desktop app turns on two more checks for its local server, since it listens on 127.0.0.1 where any program and any web page in a browser can reach it:

- `NISABA_LOOPBACK_ONLY=1` refuses requests whose `Host` is not a loopback name. A web page that points a DNS name of its own at 127.0.0.1 (DNS rebinding) sends its own name as `Host`, so it gets 403 before the token is even checked.
- `NISABA_ALLOWED_ORIGINS` limits browsers to the app's own page (`tauri://localhost`, `http://tauri.localhost`). Another page in a browser on the same machine cannot open the WebSocket or call `/api`, even if the token leaked to it.

Both apply to `/mcp` too. MCP clients send no `Origin`, so they only need the token.

Both are off by default, which is what Docker needs: there the server sits behind a reverse proxy or Tailscale with its own host name, and the web client it serves is on the same origin, so browsers send no foreign `Origin`. Turn on `NISABA_ALLOWED_ORIGINS` there only if the page is served from somewhere else. `tests/access.rs` covers both checks.

## Storage

```
<NISABA_DATA_DIR>/<workspace>/
  workspace.db           SQLite, WAL mode
  markdown/              the Markdown copy
    notes/topic.md
    .trash/old/file.md   files whose doc was deleted
```

A workspace is its directory. Back it up or move it by copying the folder while the server is stopped, or with `sqlite3 workspace.db ".backup ..."` while it runs.

Tables in `workspace.db`:

| Table | Holds |
|---|---|
| `meta(key, value)` | `schema_version`, currently 1 |
| `updates(seq, doc_id, bytes, peer, author, received_at)` | Append-only log, one Loro update per row. `seq` is `INTEGER PRIMARY KEY AUTOINCREMENT`, so it is never reused. `peer` lists the Loro peer ids whose changes the row added, `author` is who sent it (`token` until there are per-user tokens; `server` for the server's own manifest changes), `received_at` is in Unix milliseconds. |
| `snapshots(doc_id, upto_seq, bytes)` | One Loro snapshot per compacted doc, covering all of its rows up to `upto_seq` |
| `diverted(doc_id, peer, copy_id)` | Duplicate creations turned into conflict copies, so later updates from that device follow the copy |
| `md_files(doc_id, path, seq)` | Where each doc's Markdown copy was last written, and how current it is |
| `vault_files(doc_id, path, hash, frontiers)` | Vault mode: what the bridge last wrote to or read from each doc's file, the content hash, and the doc version it matches |
| `upstream_dirty(doc_id, seq)` | Upstream sync: docs changed locally that the upstream has not acked, with the local seq of the latest change. Written in the same transaction as the update. |

With upstream sync, `meta` also holds `upstream_url` and `upstream_seq`, the last upstream seq whose updates are stored here.

The manifest is a doc like the others, with the id `_manifest`. Loading a doc means importing its snapshot, then its rows after `upto_seq`.

Every update is committed (with `synchronous=FULL`) before it is acknowledged or sent to anyone else.

### Compaction

Every 5 seconds the server looks for docs with more than `NISABA_COMPACT_MIN_ROWS` rows whose newest row is older than `NISABA_COMPACT_IDLE_SECS`. For each, in one transaction, it builds the doc from storage, writes a Loro snapshot, and deletes the rows it covers. Loro snapshots include the full history, so any earlier version can still be checked out; the tests check this. There is no retention limit yet: history is kept forever.

### Markdown copy

After a doc changes, and once it has been quiet for the debounce time, the server projects it with `nisaba_core::project` and writes it to `markdown/<path>`, with the path from the manifest. Files are written to a temporary name and renamed into place. A rename in the manifest moves the file, and a delete moves it to `markdown/.trash/`. Paths that could leave the folder (`..`, absolute paths, backslashes, drive letters) are skipped with a warning.

This copy is for the user: it can be mounted, backed up or put in git. The server never reads it, so editing these files changes nothing in the workspace. After a restart the server compares `md_files` with the database and rewrites whatever is behind. In vault mode there is no `markdown/` folder; the vault replaces it.

## Vault mode

`NISABA_VAULT_DIR=<folder>` attaches a folder of Markdown files to the workspace. This is how the desktop app runs the server: the user's vault folder, edited by Nisaba, vim, VS Code, Obsidian, git or an agent, kept in step with the workspace and through it with other devices. It follows the rules in [Desktop file bridge](../../docs/architecture.md#desktop-file-bridge).

```
NISABA_VAULT_DIR=~/Notes NISABA_TOKEN=change-me cargo run --release
```

### What it does

On start the bridge reads every `.md` file in the folder. It skips `.git/`, `.obsidian/`, `.trash/` and any other file or folder whose name starts with a dot (`SKIP_DIRS` in `src/vault/paths.rs`), except `.nisaba/` at the top of the vault (see [below](#schemas-and-views-in-nisaba)).

- A file without an `id` gets a new one, written into its frontmatter, and a new doc.
- A file with an `id` the workspace does not know (from git, a backup, another vault) keeps it. Its doc is created the same way on every device: a peer id derived from the id and the content, timestamp 0 and the message `seed`. Two devices that adopt the same file make identical changes, which merge into one doc instead of a doubled body. If the content differs, the workspace keeps the first and stores the second as a conflict copy, `name (conflict).md`.
- A second file with the same `id` is a copy and gets a new id. On first sight the shorter path keeps the id, since copies get longer names.
- A known `id` at a new path is a rename. One whose file is gone is a delete. Both are decided after the whole folder is read.
- A file that changed since the bridge last wrote it (by content hash) is imported as an external edit.
- Docs without a file, such as ones another device created while the app was closed, are written out.

While running, the watcher (`notify-debouncer-full`) only marks paths dirty. One thread reads each dirty path, so imports and writes to one file never race. A burst of events for one file is read once.

An external edit is imported like this:

0. Wait until the file has not been modified for 100 ms (`vault_settle`; one second for a known file that has lost its `id`, as an empty file or one cut inside the frontmatter would). Programs that write in place truncate the file and then write it, and a read in between sees it empty or cut short. A file that keeps changing is imported as it is after a few seconds. If a short read was imported anyway (a writer that paused longer), the full file that follows is applied on top of that read, so the lines it removed come back.
1. Parse the file. If the frontmatter cannot be read, nothing is imported and the file is never overwritten, even when remote edits arrive. The error is listed at `/api/vault/status` until the file is fixed, then the file is imported and merged with what arrived meanwhile. A new file with broken frontmatter gets no id.
2. Pick the base: of the last 16 versions the bridge wrote to this file, the one sharing the most lines with the new content. The doc's current state is used only when it matches strictly better. Diffing against the current doc would erase whatever arrived while an agent was working on the file.
3. On a fork of the doc at that base, apply the body line by line (`nisaba_core::text_edits`) and the properties key by key, list properties value by value. Commit with the message `external edit: <path>`, then merge the fork into the doc and send the update. When two people rewrite the same line, both lines are kept whole.
4. If the merged doc differs from the file (other edits arrived, or the file was not in the normalised layout, or had CRLF line endings), write it back.

Writing back a file exactly as it was at an earlier version looks like no change, so it is not imported. Reverts go through history.

When a doc changes through sync, the bridge waits `NISABA_MARKDOWN_DEBOUNCE_MS`, projects it with `nisaba_core::project` and writes it to a temp file in the same folder, then renames it into place. It records the content hash and the version. When the watcher reports that write, the hash matches and the event is ignored. Hashes are taken after normalising line endings, so a file an editor saves back with CRLF and no other change is not an edit.

- A rename in the manifest moves the file.
- A delete moves it to `.trash/<path>`. Edits on disk that were not imported yet are imported first, and undo the delete.
- If another file is already at the target path (a different `id`, no `id`, or broken frontmatter), the bridge does not overwrite it: the doc gets `name (2).md` in the manifest, with `collision: {wanted, at}`.
- Names Windows cannot store (`CON`, `NUL`, `COM1` and the rest, or a trailing dot or space) are never written: `CON.md` becomes `CON_.md` in the manifest, with `reservedName: {wanted, at}`, on every platform so all devices agree.
- Files the bridge cannot open because another process holds them (antivirus, indexers) are retried with backoff up to about 600 ms, then retried a second later.

A file deleted on disk becomes a manifest delete after 500 ms, unless its id shows up at another path first (a rename). The delete records the doc version that was last on disk, so an edit from another device that the user never saw brings the file back (edits beat deletes).

### Schemas and views in `.nisaba/`

Schemas and saved views are Markdown files under `.nisaba/`, for example `.nisaba/schemas/topic.md` and `.nisaba/views/pipeline.md`. They are records like any other note: they get an `id`, a manifest entry and a doc, they merge, they have history, and they sync to other devices.

Only `.md` files there are tracked. Anything else in `.nisaba/` (a `views.json` from the prototype, a cache) is ignored, and so are hidden files and folders inside it. Since the folder syncs, nothing per-user or per-device belongs in it, such as the last open view or column widths. The server writes no such state; its own state is in the data folder.

### Mass-delete guard

An emptied vault folder, a bad git checkout or a sync tool that wipes files would otherwise turn into deletes on every device. When the bridge would delete more than `NISABA_VAULT_DELETE_GUARD_FILES` files (20) that are also more than `NISABA_VAULT_DELETE_GUARD_PERCENT` of the files it tracks (25%), it holds the deletes back instead:

- Every file whose delete is waiting counts towards one batch, since a folder emptied at once reaches the bridge as a burst of watcher events. Deletes applied in the last 10 seconds count too, which catches a slow wipe. The startup scan checks the files that went missing while the server was stopped the same way.
- While deletes are held, the docs stay live everywhere and their files are not written back. Edits and new files keep syncing. Further disk deletes join the held ones.
- `GET /api/vault/status` lists them under `paused_deletes` (`count`, `since`, `files`).
- `POST /api/vault/deletes` with `{"action": "confirm"}` sends the deletes, as one manifest change. `{"action": "restore"}` writes the files back from their docs, with any edits made meanwhile. Both reply `{"action", "files"}`.
- A file that comes back on its own (restored from git, moved back) leaves the held set. Held deletes are not stored: after a restart the startup scan finds the files missing again and holds them again.

The decision is `guard::decide` in `src/vault/guard.rs`. Deletes from other devices are not checked; they already move files to `.trash/`.

### Threads

The bridge is a client of the workspace actor, like a WebSocket connection, with its own replica of every doc. It runs on its own thread (`vault-bridge`) and does all parsing, projection and file I/O there. The actor does no Markdown work in vault mode, so a slow disk or a large projection never holds up sync. A second thread forwards frames from the actor, and `notify` runs the watcher on its own threads. The bridge's updates go through the actor's usual path, author `vault`, so the manifest rules apply to them as to anyone's.

The replica doubles the memory used for docs. For a desktop vault this is a few megabytes.

### Safety

- The bridge stores which folder its `vault_files` rows belong to. Pointing `NISABA_VAULT_DIR` at another folder starts fresh rather than treating every file as deleted.
- If the folder is missing at start and the bridge has written to it before (an unmounted drive), the server refuses to start.
- If the folder disappears while the server runs (a USB drive pulled out), the bridge stops watching it and deletes nothing: it skips imports, deletes and writes, and `/api/vault/status` shows `"missing": true`. Sync with clients and the upstream goes on. When the folder is back, it watches again and checks every file, writing what changed meanwhile.
- Manifest paths come from other devices and are checked before writing: no `..`, no absolute paths or drive letters, nothing inside skipped or hidden folders.

## Upstream sync

`NISABA_UPSTREAM_URL` makes the server a client of another server for its workspace. This is how the desktop app works: the server runs locally in vault mode, local clients and the vault folder talk to it, and it replicates to the shared server whenever it can reach it.

```
NISABA_VAULT_DIR=~/Notes NISABA_UPSTREAM_URL=wss://notes.example.com/sync \
  NISABA_UPSTREAM_TOKEN=team-token cargo run --release
```

The link (`src/upstream.rs`) uses the ordinary [protocol](PROTOCOL.md):

- Toward the local workspace it is one more connection, author `upstream`. It gets every update stored locally, and forwards it upstream with the local seq as `ref`. What comes from the upstream is applied through the same code path as a client's `push`, so manifest rules, the vault bridge and the Markdown copy see it like any other update. The workspace never sends a connection its own updates, so nothing from the upstream goes back to it, and an update both sides already have adds nothing on either.
- Each local update marks its doc in `upstream_dirty`, in the transaction that stores it. The upstream's seq is stored in the transaction that stores the upstream's updates. On every connection the link sends `hello` with that seq and the marked docs with their version vectors, applies the `sync` reply, pushes what the upstream asks for, and clears a mark when the upstream acks the doc as of that local seq. A restart or a crash resumes from what is on disk. A change that reaches the upstream twice (an ack lost with the connection) is stored once, since the second copy adds nothing.
- When the upstream cannot be reached, local clients and the vault keep working. The link retries after a wait that starts at 0.5 s and doubles up to 60 s, with jitter (each wait is between half and all of it). It pings every 20 s and treats 60 s of silence as a lost connection.
- `GET /api/upstream/status` shows `connected`, `connected_since`, `last_seq`, `pending` (marked docs), `last_error` and message and byte counts.

The upstream is the authority for the shared workspace:

- **Path collisions** in updates from the upstream are not settled locally. The upstream settles them when the local server's own entry reaches it, and the local server takes that decision. Collisions caused by local clients are still settled locally; the upstream then sees no collision. When the bridge has to write a file where another doc's file still is, it waits for that file to move rather than picking another name.
- **Edits beat deletes** runs on both sides. Both reach the same answer, and the second restore changes nothing.
- **Duplicate creations**: if the upstream sends a second creation of a doc the local server has, it is not merged locally. When the upstream answers the local push with `copy`, the link fetches the upstream's version in full, stores it in place of the local one, records that later local edits to the old version go to the copy, and sends local clients `error {code: conflict_copy, id}` without a `ref`, which tells them to fetch the doc again. The vault bridge does that and rewrites the file.
- Other refusals are logged and shown as `last_error`. After `missing_deps` or `storage` the link reconnects, which offers the marked docs again.

Presence (`eph`) is relayed both ways.

When `NISABA_UPSTREAM_URL` changes, every local doc is marked and the upstream seq starts at 0, so the new upstream gets everything it lacks. TLS uses rustls with the system's root certificates.

Reconnecting after offline work costs one round trip: in the tests, a 2,000-doc vault with 10 files changed on the desktop and 10 docs changed on the server took 2 messages each way, 2.3 KB up and 1.8 KB down.

## Agents (MCP)

`/mcp` is an [MCP](https://modelcontextprotocol.io) server, so agents such as Claude Code can search, read and change notes. It speaks the Streamable HTTP transport with JSON answers only: each `POST` carries one JSON-RPC message and gets one JSON reply, or 202 for a notification. `GET` gets 405, since there is no event stream. Methods: `initialize`, `ping`, `tools/list`, `tools/call`. Protocol versions 2025-06-18, 2025-03-26 and 2024-11-05.

### Tokens

Each agent gets its own token, made in the web client's Settings ("Agent access") or with the API:

```
curl -H "Authorization: Bearer $NISABA_TOKEN" -H "Content-Type: application/json" \
  -d '{"name": "Claude Code", "access": "write", "folder": "projects/"}' \
  https://notes.example.com/api/agent-tokens
```

The answer holds the token (64 hex characters from the OS random source) once. The workspace database keeps its SHA-256 in `agent_tokens`, with the name, the access, the folder, when it was made and when it was last used (written at most once a minute). `DELETE /api/agent-tokens/<id>` revokes it at once.

- `access` is `read` or `write`. A read token does not get the write tools in `tools/list`, and calling one fails.
- `folder` (optional) is a path prefix such as `projects/`, compared with case. The token sees and changes only notes under it; anything else answers as if it did not exist. Schemas and views in `.nisaba/` are reachable only by tokens without a folder or with `.nisaba/` as their folder.
- The main `NISABA_TOKEN` works on `/mcp` as the owner: write access to everything, named `owner` in history.

### Tools

| Tool | Does |
|---|---|
| `list_notes` | Paths, ids and titles, sorted by path, optionally under a folder (`limit` 200). `.nisaba/` only when asked for |
| `read_note` | The Markdown file as the server writes it, by `path` or `id` |
| `search` | Full-text search, best match first, with a snippet (`limit` 20) |
| `query_notes` | Notes by property, with the [view filter](../../docs/architecture.md#schemas-and-views) conditions joined by `and`/`or` (`type == topic and status != done`) or an `all`/`any`/`not` group, and `sort` such as `due desc, file.name`. Returns path, id, title and properties |
| `backlinks` | Notes that link to a note |
| `create_note` | A new note from Markdown. The server gives it an id; an id in the content is replaced. Fails if the path is taken |
| `update_note` | Replace a whole note. Applied line by line and key by key, like an edit to the file on disk, so edits made elsewhere to other lines are kept |
| `edit_note` | Replace one exact piece of the body; fails with the number of matches unless there is exactly one |
| `set_properties` | Set and remove frontmatter properties; a list becomes a list property |
| `move_note` | Change the path; the id stays |
| `delete_note` | Mark the note deleted with the version it had seen, as clients do, so an edit made elsewhere meanwhile brings it back |

A tool that fails returns a result with `isError: true` and a message the agent can act on. Paths follow the web client's rules: `.md` is added, no hidden names except `.nisaba/` at the top, nothing Windows cannot store.

### How it works

`src/mcp/replica.rs` is one more client of the workspace actor, like the vault bridge and the upstream link (connection `u64::MAX - 3`, author `mcp`). It starts on the first `/mcp` call, syncs every doc and the manifest, and keeps them current from the actor's updates. An in-memory SQLite index built with `nisaba_core`'s schema and rows serves search, backlinks and queries; it is brought up to date before each read. One thread holds all of this and handles one call at a time.

Writes edit the replica's docs and go to the actor as `update` messages, the same path as any client's edit, so edits beat deletes, path collisions and conflict copies apply to them. A write tool answers after the actor has acked every update it sent, so a read right after it sees the change. Each token edits with its own Loro peer id for the server's run, and its first change also adds that peer to the manifest's `peers` map as `{name: <token name>, client: "agent", device: "MCP", since}`. Commits carry messages such as `mcp: edit_note` and the time, so the history view names the agent and shows what it did.

The replica holds every doc in memory, as the vault bridge does. On a large vault the first call waits for the sync.

### Client setup

Claude Code:

```
claude mcp add --transport http nisaba https://notes.example.com/mcp \
  --header "Authorization: Bearer <agent token>"
```

Other clients need the URL and the header. The desktop app's local server gets a new port on each start, so point agents at the server it syncs with rather than at the app.

## Code

| Module | Does |
|---|---|
| `protocol` | Frame encoding, message types, close and error codes |
| `storage` | SQLite schema, the update log, loading docs, compaction |
| `workspace` | The actor: one thread per workspace that owns the live docs, the manifest, the connections and the transaction around each message |
| `manifest` | Reading the manifest, and the rules: edits beat deletes, collisions, conflict copies |
| `markdown` | The thread that writes the Markdown copy |
| `vault` | Vault mode: `bridge` (state, link to the actor), `import` (files changed on disk), `writeout` (writes, moves, trash), `scan` (startup), `merge` (seeding, base choice, fork import), `guard` (mass-delete decision), `disk` (file I/O with retries), `paths` (skip list, `.nisaba/`, reserved names) |
| `upstream` | Upstream sync: the link to another server |
| `docmodel` | The doc layout (`body`, `props`, `set:<key>`) and conversion to and from Markdown |
| `http` | Routes, token, Host and Origin checks, the per-connection loop |
| `mcp` | The MCP endpoint: `access` (tokens, scopes, path rules), `replica` (the workspace client with every doc), `index` (in-memory SQLite), `tools` |
| `config` | Environment variables |

One actor per workspace, not per doc: the global `seq`, the manifest rules and the handshake all need one consistent view of the workspace, and a single thread gives that without locks. A `multi` mode would keep a registry of these actors (the `Registry` in `http.rs` already maps names to them) and open them on demand.

## Tests

```
cargo test
cargo clippy --all-targets -- -D warnings
cargo test --test js_interop -- --ignored --nocapture   # needs Node and loro-crdt
```

[tests/README.md](tests/README.md) describes the test harness in `tests/common/`, the spike checks in `tests/scenarios.rs`, the soak test in `tests/soak.rs`, and how to run them.

The integration tests in `tests/sync.rs` start a server on a random port and connect clients built on the `loro` crate. `tests/vault.rs` runs servers in vault mode on temporary folders and edits the files the way editors, agents and git do, with the test client standing in for other devices. `tests/access.rs` checks the token, Host and Origin rules. `tests/mcp.rs` checks agent tokens and their scopes, the JSON-RPC methods, every tool, and that an agent's edit reaches other clients and the vault folder, merges with a concurrent edit and is named in history. `tests/upstream.rs` runs three servers: a remote one and two local ones in vault mode with it as their upstream, behind TCP proxies the tests cut and restore to take a device offline. The JavaScript test starts the server and runs `tests/interop.mjs` with `loro-crdt` from `spikes/loro-sync/node_modules`, or from the folder in `LORO_CRDT`.
