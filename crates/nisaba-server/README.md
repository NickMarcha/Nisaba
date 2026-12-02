# nisaba-server

The sync server from the rebuild: it stores each workspace's Loro documents in one SQLite file, relays changes between clients over a WebSocket, and keeps a Markdown copy of every workspace on disk. See [docs/architecture.md](../../docs/architecture.md) for where it fits and [PROTOCOL.md](PROTOCOL.md) for the wire protocol.

It replaces `apps/sync-server`, the prototype server, which keeps running until the clients move over. This crate only has `single` mode so far: one workspace per server.

## Running

```
cargo run --release
NISABA_TOKEN=change-me NISABA_DATA_DIR=/srv/nisaba cargo run --release
```

`nisaba-server healthcheck` requests `/healthz` on the local port and exits 0 on a 200, for Docker's `HEALTHCHECK`.

Routes:

- `/sync`: the WebSocket, behind the token
- `/healthz`: `ok`, no token
- everything else: the web client from `NISABA_WEB_DIR`, if set, with the same content security policy as the prototype server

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
| `NISABA_MARKDOWN_DEBOUNCE_MS` | `500` | Wait this long after the last change before writing a file's Markdown copy |
| `NISABA_LORO_MEMORY_MB` | unset | Soft memory budget for all live Loro docs. Above it Loro frees caches. |
| `NISABA_MAX_MESSAGE_MB` | `256` | Largest WebSocket message accepted |
| `RUST_LOG` | `info` | Log filter |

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

The manifest is a doc like the others, with the id `_manifest`. Loading a doc means importing its snapshot, then its rows after `upto_seq`.

Every update is committed (with `synchronous=FULL`) before it is acknowledged or sent to anyone else.

### Compaction

Every 5 seconds the server looks for docs with more than `NISABA_COMPACT_MIN_ROWS` rows whose newest row is older than `NISABA_COMPACT_IDLE_SECS`. For each, in one transaction, it builds the doc from storage, writes a Loro snapshot, and deletes the rows it covers. Loro snapshots include the full history, so any earlier version can still be checked out; the tests check this. There is no retention limit yet: history is kept forever.

### Markdown copy

After a doc changes, and once it has been quiet for the debounce time, the server projects it with `nisaba_core::project` and writes it to `markdown/<path>`, with the path from the manifest. Files are written to a temporary name and renamed into place. A rename in the manifest moves the file, and a delete moves it to `markdown/.trash/`. Paths that could leave the folder (`..`, absolute paths, backslashes, drive letters) are skipped with a warning.

This copy is for the user: it can be mounted, backed up or put in git. The server never reads it, so editing these files changes nothing in the workspace. After a restart the server compares `md_files` with the database and rewrites whatever is behind.

## Code

| Module | Does |
|---|---|
| `protocol` | Frame encoding, message types, close and error codes |
| `storage` | SQLite schema, the update log, loading docs, compaction |
| `workspace` | The actor: one thread per workspace that owns the live docs, the manifest, the connections and the transaction around each message |
| `manifest` | Reading the manifest, and the rules: edits beat deletes, collisions, conflict copies |
| `markdown` | The thread that writes the Markdown copy |
| `docmodel` | The doc layout (`body`, `props`, `set:<key>`) and conversion to and from Markdown |
| `http` | Routes, token check, the per-connection loop |
| `config` | Environment variables |

One actor per workspace, not per doc: the global `seq`, the manifest rules and the handshake all need one consistent view of the workspace, and a single thread gives that without locks. A `multi` mode would keep a registry of these actors (the `Registry` in `http.rs` already maps names to them) and open them on demand.

## Tests

```
cargo test
cargo clippy --all-targets -- -D warnings
cargo test --test js_interop -- --ignored --nocapture   # needs Node and loro-crdt
```

The integration tests in `tests/sync.rs` start a server on a random port and connect clients built on the `loro` crate. The JavaScript test starts the server and runs `tests/interop.mjs` with `loro-crdt` from `spikes/loro-sync/node_modules`, or from the folder in `LORO_CRDT`.
