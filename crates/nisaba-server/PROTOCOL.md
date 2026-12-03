# Sync protocol, version 1

Clients talk to the server over one WebSocket at `/sync`. This is the protocol the browser, the desktop app, the tests and a server syncing with an upstream server use. The code is in `src/protocol.rs`, and `tests/interop.mjs` is a working JavaScript client in about 100 lines.

## Auth

The server checks `NISABA_TOKEN` before the upgrade. Send it as `Authorization: Bearer <token>`, or as `?token=<token>` from a browser, which cannot set headers on a WebSocket. A missing or wrong token gets HTTP 401 and no socket.

## Frames

Every message is one binary frame:

```
u32 header length, big endian | header (UTF-8 JSON) | blob | blob | ...
```

The header always has `v` (the protocol version, `1`), `t` (the message type) and `blob_lens`, the byte length of each blob in order. Blobs are raw Loro bytes: updates, snapshots and encoded version vectors.

Why this and not JSON with base64: the payload is almost all Loro bytes. Base64 adds a third to every update and costs an encode and a decode on each side, which matters for the first sync of a large vault (9 MB for 5,000 notes). A JSON header keeps the messages readable in browser dev tools and easy to extend. Decoding it in JavaScript takes a `DataView`, a `TextDecoder` and `JSON.parse`. Text frames are rejected.

The server reads `v` before anything else, so a client on another version always gets a version error rather than a parse error.

## Ids

Each Markdown file has a Loro doc whose id is the file's `id`. The manifest is the doc with the reserved id `_manifest`. Ids are 1 to 128 characters with no control characters; real ids never start with `_`.

## Sequence numbers

The server numbers every stored update with a global `seq`, the same for all docs in a workspace. Seqs only grow and are never reused, also after compaction. Every message that carries a stored update carries its seq, and a connection receives them in increasing order. A client keeps the highest seq it has seen as `last_seq`: it then has everything up to that point except its own unsent changes.

## Handshake

```
C -> S  hello   {workspace, last_seq, dirty: [id]}   blobs: one version vector per dirty id
S -> C  sync    {seq, docs: [id], need: [id]}         blobs: one per docs entry, then one version vector per need entry
C -> S  push    {ids: [id]}                           blobs: one update per id        (only if need is not empty)
S -> C  pushed  {seq, acks: [{id, seq, copy?, error?}]}                                  (reply to push)
```

`dirty` lists the docs the client changed while offline (or since its last ack). Version vectors are `VersionVector.encode()` in `loro-crdt`, `VersionVector::encode()` in Rust.

The server answers with:

- every update stored after `last_seq`, for docs the client did not list as dirty. A doc whose rows were compacted past `last_seq` is sent as its snapshot followed by any later updates. Ids in `docs` can repeat, one entry per blob. Import them in order (or with `importBatch`).
- for each dirty doc, the updates the client lacks, exported from the client's version vector.
- in `need`, the dirty docs that have changes the server lacks, with the server's version vector for each. The client replies with `push`, exporting each doc from that vector.

`last_seq` of 0 means "send everything". A `last_seq` above the server's newest seq (a client that last talked to another server, or to a restored backup) is treated as 0.

To fetch one doc in full again, list it in `dirty` with an empty version vector.

From the moment the server sends `sync`, the client also receives live `update` messages. The server handles one message at a time per workspace, so nothing stored after `sync.seq` is missed and nothing before it is sent twice.

Reconnecting a 5,000-doc vault after changing 20 docs offline, while another device changed 20 others, takes 4 messages, 3.6 KB up and 3.6 KB down (see the tests).

## Live messages

```
C -> S  update  {id, ref?}          blob: Loro update for one doc
S -> C  ack     {id, ref?, seq, copy?}
S -> C  update  {id, seq}           blob: an update someone else (or the server) stored
C -> S  eph     {id}                blob: presence, opaque to the server
S -> C  eph     {id}                blob: relayed presence
S -> C  error   {code, msg, id?, ref?}
```

`ref` is any number the client picks; the server echoes it in the `ack` or `error` for that update. A server syncing with an upstream sends its own local seq as `ref`, so the `ack` tells it how far that doc is stored upstream.

The server imports the update into its copy of the doc, writes it to SQLite, and only then sends the `ack` and the broadcast. An acked update is on disk. `ack.seq` is null when the update added nothing new, for example a resend. Updates are not echoed back to their sender; server changes (manifest rules, conflict copies) go to everyone.

`eph` messages (cursors, selections) are relayed to every other client of the workspace and never stored. Use `EphemeralStore` from `loro-crdt` for the blob.

## Manifest rules

Manifest updates use `update` with id `_manifest`. The manifest's root map `files` maps each id to a map with `path`, `deleted`, and `deletedAtVersion` (the file doc's version vector when it was deleted, as `{peer: counter}`). After storing a manifest or doc update the server applies these rules, and stores and broadcasts its own changes as one more update to `_manifest`:

The root map `peers` says who edits with each Loro peer id: `{name, client, device?, since}`, where `client` is `web`, `desktop` or `agent` (an MCP token, with `device: "MCP"` and the token's name) and `since` is in milliseconds. A client uses one random peer id for every doc in a session and adds its entry after its first change. The server does not read it. Changes the vault bridge makes carry the commit message `external edit: <path>` (a file changed on disk) or `seed` (a file added from disk), and history names them by that.

- **Edits beat deletes.** If a deleted file's doc has changes that `deletedAtVersion` does not include, the server sets `deleted: false` and `restoredAfterDelete: {at, reason, deletedAtVersion}`. This works in both orders: the edit arriving after the delete, or the delete arriving after the edit.
- **Path collisions.** No two live files share a path, compared without case. The file that already had the path keeps it. The other is renamed to `name (2).md` (or `(3)`, ...), the new name is stored as its `path`, and `collision: {wanted, at}` records what happened. A stored name does not shift when the first file is later deleted.
- **Duplicate creations.** If an update brings a second, independent creation of a doc that already exists (two root changes, as when one file with an id is adopted on two devices with different content), the server keeps the first. It stores the second as a new doc with a new id and `props.id` set to that id, and adds a manifest entry `path: "<name> (conflict).md"` with `conflictOf: {of, at, reason}`. The sender gets `copy: <new id>` in its `ack` or `pushed` entry. Later updates from a device that only knows its own version follow the copy. A device whose replica already merged both versions (it received the original in the handshake) gets the error `conflict_copy` for further edits. It should move its local changes to the copy, drop its replica of the original, and fetch it again by listing it as dirty with an empty version vector.

The server can also send `error {code: conflict_copy, id}` with no `ref`, outside any reply. It means the server replaced its own copy of `id`, which a server with an upstream does when the upstream kept another device's creation of the doc. The client should drop its replica of `id` and fetch it again the same way. Updates it still sends on its old version go to the conflict copy.

## Errors and close codes

`error.code` values:

| code | when | connection |
|---|---|---|
| `bad_message` | malformed frame, text frame, message before `hello`, a second `hello`, wrong blob count | closed with 4000 |
| `version_mismatch` | `v` is not 1 | closed with 4002 |
| `unknown_workspace` | `hello.workspace` does not exist | closed with 4004 |
| `bad_update` | the blob is not a Loro update, fails its checksum, or is a shallow snapshot | stays open |
| `missing_deps` | the update depends on changes the server does not have | stays open; send a new `hello` |
| `conflict_copy` | see duplicate creations above | stays open |
| `storage` | the server could not write the update; nothing was stored or broadcast | stays open; resend |

A rejected update leaves the server's doc as it was. Other close codes: 1011 when the workspace stopped, 1012 when the server shuts down or restarts (reconnect with backoff).

## Limits

Frames up to 256 MiB by default (`NISABA_MAX_MESSAGE_MB`). A client pushing a very large vault for the first time should split its push.
