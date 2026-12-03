# Server tests and the harness

These are the integration tests for `nisaba-server`. They start real servers on random ports, connect clients built on the `loro` crate, and change vault folders on disk.

## Running

```
cargo test                                    # everything except the Node test
cargo test --test scenarios                   # the spike checks
cargo test --test soak -- --nocapture         # the soak test; prints the seed
cargo test --test js_interop -- --ignored     # needs Node and loro-crdt
```

The soak test reads three variables:

| Variable | Default | Meaning |
|---|---|---|
| `NISABA_SOAK_SEED` | `20261202` | Seed for the operations |
| `NISABA_SOAK_OPS` | `150` | Number of operations |
| `NISABA_SOAK_CLIENTS` | `3` | Number of scripted clients |

```
NISABA_SOAK_SEED=7 NISABA_SOAK_OPS=2000 NISABA_SOAK_CLIENTS=6 cargo test --test soak -- --nocapture
```

When it fails it prints the seed and the last 40 operations. The operations come from the seed; their timing does not, so a failure may need a few runs to repeat.

`NISABA_E2_DOCS` sets the size of the E2 test (default 5,000 docs, a few seconds).

## Files

| File | Tests |
|---|---|
| `scenarios.rs` | The spike checks, one test per check, named after it |
| `soak.rs` | Random operations from a seed, then convergence |
| `sync.rs` | Protocol, storage, compaction, the Markdown copy |
| `vault.rs` | Vault mode: the file bridge, the mass-delete guard |
| `upstream.rs` | Upstream sync between three servers |
| `access.rs` | The token, and the Host and Origin checks of the desktop's local server |
| `mcp.rs` | The MCP endpoint: agent tokens and their scopes, every tool, attribution in history |
| `js_interop.rs` | A `loro-crdt` client in Node against the server |

## The harness (`common/`)

| Module | What it has |
|---|---|
| `mod.rs` | `Client`: a scripted client. It holds one Loro doc per id, `last_seq` and the docs it changed offline. It can connect, go offline (`disconnect`, or `drop_socket` with no close frame), keep editing offline (body, properties, lists), create, rename, delete, save its state (`persist`) and start again from it (`restore`) |
| `server.rs` | `TestServer`: a server on a temp data folder, single or vault mode, that can be stopped and started again on the same data and port |
| `process.rs` | `ProcServer`: the server binary as a child process, for kills without a clean shutdown |
| `net.rs` | `Net`: a remote server R and two vault-mode servers A and B with R as upstream, each behind a TCP proxy that a test can cut |
| `disk.rs` | File changes the way editors and agents make them: write, CRLF rewrite, temp file and rename, append, rename, copy, delete |
| `wait.rs` | `eventually` and `until`: poll a condition until a deadline (60 s) instead of sleeping |
| `check.rs` | `converge` and the invariants below |
| `conflicts.rs` | After a reconnect, which properties both sides set and which body lines both sides changed |
| `rng.rs` | A seeded random generator |

`converge` brings every client online and waits until, twice in a row with nothing changing in between:

- every client and every server (seen through a fresh client) has the same docs, with the same values and versions
- no path, compared without case, has two live ids, and every live entry has a doc
- in vault mode, every live entry has its file at its path, with exactly the doc's projection; no id is in two files; no tracked file is unknown or belongs to a deleted entry
- in single mode, the Markdown copy of every live entry equals its projection

If that does not happen within 60 seconds it fails with what still differs.

The server does not flag conflicts itself; it merges. `conflicts.rs` is the client-side check the spike did in `spikes/loro-offline/lib.js`: a property both sides set to different values, and base lines both sides changed. The web client will need the same check for its notices.

## Spike checks

From `spikes/loro-sync/test.js`:

| Check | What | Test |
|---|---|---|
| setup | A new file gets an id written into its frontmatter | `setup_new_file_gets_an_id_in_its_frontmatter` |
| setup | A wrong token is rejected | `setup_wrong_token_is_rejected` (HTTP 401 before the upgrade; the spike server closed with 4001) |
| C1 | A client edit appears in the file on disk | `c1_client_edit_appears_in_the_file` |
| C2 | An agent's CRLF overwrite arrives, and typing during its read-write gap is kept | `c2_agent_crlf_overwrite_keeps_typing_from_the_gap` |
| C2b | The agent's frontmatter change is kept, the file is LF again | `c2b_agent_frontmatter_change_kept_and_file_is_lf_again` |
| C3 | The bridge writing its own projection does not loop | `c3_bridge_writes_do_not_echo` |
| C4 | A rename on disk changes the path and keeps the id | `c4_rename_on_disk_keeps_id` |
| C5 | A copy on disk gets a new id | `c5_copy_on_disk_gets_a_new_id` |
| C6 | Two offline devices create `untitled.md`: both kept, same on both disks | `c6_same_path_created_offline_on_two_devices` |
| D0 | A delete on disk reaches the server as a tombstone | `d0_delete_on_disk_reaches_the_server_as_a_tombstone` |
| D1, D2 | An offline edit brings the deleted file back, and the restore is in the manifest | `d1_d2_offline_edit_beats_the_delete_and_is_recorded` |
| D3 | An offline delete arriving after an online edit is undone on both devices | `d3_offline_delete_after_an_online_edit_restores_on_both` |
| G1 | An identical file with the same id on two offline devices is not doubled | `g1_identical_file_adopted_on_two_devices_is_not_doubled` |
| G2 | Same id, different content (a note in the spike, unsolved then) | Solved since with conflict copies; tested by `upstream.rs` `same_id_adopted_with_different_content_on_both_devices` and `vault.rs` `two_devices_adopt_the_same_file_without_doubling_it` |
| E0, E1 | Seed 5,000 docs, fresh full sync (notes) | Printed by `e2_f3_reconnect_after_20_of_5000_changed_and_reload` |
| E2 | Reconnect after 20 of 5,000 docs changed is one batch | `e2_f3_reconnect_after_20_of_5000_changed_and_reload` |
| F1 | Server killed and restarted: offline edits from a client and from disk are kept once | `f1_kill_and_restart_keeps_offline_edits_from_client_and_disk_once` |
| F2, F4 | Docs identical after a second kill, and still in sync | `f2_f4_second_kill_reloads_the_same_docs_and_stays_in_sync` |
| F3 | Reload of the 5,000-doc workspace (a note) | `e2_f3_reconnect_after_20_of_5000_changed_and_reload` |

F1 and F2 kill the server process (`ProcServer::kill`), with no clean shutdown.

From `spikes/loro-offline/`:

| Spike | Test |
|---|---|
| `scenario.js`: days offline, an agent rewrite with CRLF, both reconnect; tags, conflicts, history, partial restore | `offline_two_people_and_an_agent_rewrite_converge` |
| `variant-line.js`: two rewrites of one sentence, imported line by line | `line_import_keeps_both_rewrites_of_one_sentence` |
| `variant-lww.js`: the same property set on both sides | `same_property_set_on_both_sides_is_detected_and_converges` |
| Results table: concurrent tag additions | `concurrent_tag_additions_are_all_kept` |
| Lists keep their order: a move and an insert on two offline clients and an addition on disk | `list_order_from_two_offline_clients_and_disk_converges` |

Section 6 of `scenario.js` (two devices seeding one file doubles the body) is what G1 and G2 test against. Section 7 (delete versus edit) is the D checks. `scale.js` measures Loro alone and is not ported.

`persisted_client_restarts_offline_and_syncs_its_edits_once` tests the protocol part of B1: a client that saved its docs, `last_seq` and dirty set starts again offline, and its edits reach the server once.

`harness_checks_catch_clashes_stale_files_and_differences` checks that the invariants above fail when they should.

## Deferred to Phase 2

These checks need a browser and CodeMirror and wait for the web client:

| Check | What |
|---|---|
| A1 | Typing at different places in two editors converges |
| A2 | Typing at the same spot at the same time converges, no lost or extra characters |
| A3 | The remote cursor is shown |
| A4 | Undo removes only your own typing |
| A5 | Local keystroke latency in a 5,000-line doc |
| A6 | Remote latency over localhost |
| B0 | The page notices it is offline |
| B1 | Offline reload keeps the text (service worker, IndexedDB) |
| B2 | The other page keeps editing online and does not see the offline text |
| B3 | Back online, both pages converge |
| C2c | Editor views match their Loro docs after an import that changes body and properties |
