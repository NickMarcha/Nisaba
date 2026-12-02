# nisaba-server

The sync server from the rebuild: it stores each workspace's Loro documents in one SQLite file, relays changes between clients over a WebSocket, and keeps a Markdown copy of every workspace on disk. In [vault mode](#vault-mode) the Markdown folder works both ways: edits made to the files by other programs are merged back into the documents. See [docs/architecture.md](../../docs/architecture.md) for where it fits and [PROTOCOL.md](PROTOCOL.md) for the wire protocol.

It replaces `apps/sync-server`, the prototype server, which keeps running until the clients move over. This crate only has `single` mode so far: one workspace per server.

## Running

```
cargo run --release
NISABA_TOKEN=change-me NISABA_DATA_DIR=/srv/nisaba cargo run --release
```

`nisaba-server healthcheck` requests `/healthz` on the local port and exits 0 on a 200, for Docker's `HEALTHCHECK`.

Routes:

- `/sync`: the WebSocket, behind the token
- `/api/vault/status`: in vault mode, the files the bridge could not import and why, behind the token (404 otherwise)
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
| `NISABA_MARKDOWN_DEBOUNCE_MS` | `500` | Wait this long after the last change before writing a file's Markdown copy (or vault file) |
| `NISABA_VAULT_DIR` | unset | Vault mode: keep this folder and the workspace in step both ways, instead of writing `markdown/` |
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
| `vault_files(doc_id, path, hash, frontiers)` | Vault mode: what the bridge last wrote to or read from each doc's file, the content hash, and the doc version it matches |

The manifest is a doc like the others, with the id `_manifest`. Loading a doc means importing its snapshot, then its rows after `upto_seq`.

Every update is committed (with `synchronous=FULL`) before it is acknowledged or sent to anyone else.

### Compaction

Every 5 seconds the server looks for docs with more than `NISABA_COMPACT_MIN_ROWS` rows whose newest row is older than `NISABA_COMPACT_IDLE_SECS`. For each, in one transaction, it builds the doc from storage, writes a Loro snapshot, and deletes the rows it covers. Loro snapshots include the full history, so any earlier version can still be checked out; the tests check this. There is no retention limit yet: history is kept forever.

### Markdown copy

After a doc changes, and once it has been quiet for the debounce time, the server projects it with `nisaba_core::project` and writes it to `markdown/<path>`, with the path from the manifest. Files are written to a temporary name and renamed into place. A rename in the manifest moves the file, and a delete moves it to `markdown/.trash/`. Paths that could leave the folder (`..`, absolute paths, backslashes, drive letters) are skipped with a warning.

This copy is for the user: it can be mounted, backed up or put in git. The server never reads it, so editing these files changes nothing in the workspace. After a restart the server compares `md_files` with the database and rewrites whatever is behind. In vault mode there is no `markdown/` folder; the vault replaces it.

## Vault mode

`NISABA_VAULT_DIR=<folder>` attaches a folder of Markdown files to the workspace. This is how the desktop app will run the server: the user's vault folder, edited by Nisaba, vim, VS Code, Obsidian, git or an agent, kept in step with the workspace and through it with other devices. It follows the rules in [Desktop file bridge](../../docs/architecture.md#desktop-file-bridge).

```
NISABA_VAULT_DIR=~/Notes NISABA_TOKEN=change-me cargo run --release
```

### What it does

On start the bridge reads every `.md` file in the folder. It skips `.nisaba/`, `.git/`, `.obsidian/`, `.trash/` and any other file or folder whose name starts with a dot (`SKIP_DIRS` in `src/vault/paths.rs`).

- A file without an `id` gets a new one, written into its frontmatter, and a new doc.
- A file with an `id` the workspace does not know (from git, a backup, another vault) keeps it. Its doc is created the same way on every device: a peer id derived from the id and the content, timestamp 0 and the message `seed`. Two devices that adopt the same file make identical changes, which merge into one doc instead of a doubled body. If the content differs, the workspace keeps the first and stores the second as a conflict copy, `name (conflict).md`.
- A second file with the same `id` is a copy and gets a new id. On first sight the shorter path keeps the id, since copies get longer names.
- A known `id` at a new path is a rename. One whose file is gone is a delete. Both are decided after the whole folder is read.
- A file that changed since the bridge last wrote it (by content hash) is imported as an external edit.
- Docs without a file, such as ones another device created while the app was closed, are written out.

While running, the watcher (`notify-debouncer-full`) only marks paths dirty. One thread reads each dirty path, so imports and writes to one file never race. A burst of events for one file is read once.

An external edit is imported like this:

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

### Threads

The bridge is a client of the workspace actor, like a WebSocket connection, with its own replica of every doc. It runs on its own thread (`vault-bridge`) and does all parsing, projection and file I/O there. The actor does no Markdown work in vault mode, so a slow disk or a large projection never holds up sync. A second thread forwards frames from the actor, and `notify` runs the watcher on its own threads. The bridge's updates go through the actor's usual path, author `vault`, so the manifest rules apply to them as to anyone's.

The replica doubles the memory used for docs. For a desktop vault this is a few megabytes.

### Safety

- The bridge stores which folder its `vault_files` rows belong to. Pointing `NISABA_VAULT_DIR` at another folder starts fresh rather than treating every file as deleted.
- If the folder is missing at start and the bridge has written to it before (an unmounted drive), the server refuses to start.
- Manifest paths come from other devices and are checked before writing: no `..`, no absolute paths or drive letters, nothing inside skipped or hidden folders.

## Code

| Module | Does |
|---|---|
| `protocol` | Frame encoding, message types, close and error codes |
| `storage` | SQLite schema, the update log, loading docs, compaction |
| `workspace` | The actor: one thread per workspace that owns the live docs, the manifest, the connections and the transaction around each message |
| `manifest` | Reading the manifest, and the rules: edits beat deletes, collisions, conflict copies |
| `markdown` | The thread that writes the Markdown copy |
| `vault` | Vault mode: `bridge` (state, link to the actor), `import` (files changed on disk), `writeout` (writes, moves, trash), `scan` (startup), `merge` (seeding, base choice, fork import), `disk` (file I/O with retries), `paths` (skip list, reserved names) |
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

The integration tests in `tests/sync.rs` start a server on a random port and connect clients built on the `loro` crate. `tests/vault.rs` runs servers in vault mode on temporary folders and edits the files the way editors, agents and git do, with the test client standing in for other devices. The JavaScript test starts the server and runs `tests/interop.mjs` with `loro-crdt` from `spikes/loro-sync/node_modules`, or from the folder in `LORO_CRDT`.
