//! Integration tests: a real server on a random port, clients built on the
//! `loro` crate talking over WebSocket.

mod common;

use std::time::{Duration, Instant};

use common::*;
use loro::{LoroDoc, ToJson};
use nisaba_server::protocol::{self, close, code, ClientMsg, ServerMsg, MANIFEST_ID};
use nisaba_server::storage::Storage;
use rusqlite::Connection;

fn rows(data: &std::path::Path, sql: &str) -> i64 {
    let c = Connection::open(db_file(data)).unwrap();
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_clients_converge_on_concurrent_body_and_property_edits() {
    let dir = tmp();
    let server = start(config(dir.path())).await;
    let mut a = Client::new("a", &url(&server));
    let mut b = Client::new("b", &url(&server));
    a.connect().await.unwrap();
    b.connect().await.unwrap();

    a.create(
        "n1",
        "note.md",
        "---\nid: n1\nstatus: draft\ntags:\n  - ai\n---\nfirst line\nsecond line\n",
    )
    .await;
    assert!(
        b.pump_until(|c| c.text("n1") == "first line\nsecond line\n")
            .await
    );

    // Both edit before seeing the other's change.
    a.edit("n1", |d| {
        d.get_text("body").insert(0, "A: ").unwrap();
        d.get_map("props").insert("status", "review").unwrap();
        d.get_map("set:tags").insert("rust", true).unwrap();
    })
    .await;
    b.edit("n1", |d| {
        let t = d.get_text("body");
        t.insert(t.len_unicode(), "B was here\n").unwrap();
        d.get_map("props").insert("owner", "[[Theo]]").unwrap();
        d.get_map("set:tags").insert("sync", true).unwrap();
    })
    .await;

    let same = |c: &Client| c.text("n1").contains("A: ") && c.text("n1").contains("B was here");
    assert!(a.pump_until(same).await);
    assert!(b.pump_until(same).await);
    assert_eq!(a.markdown("n1"), b.markdown("n1"));
    assert_eq!(
        a.markdown("n1"),
        "---\nid: n1\nowner: \"[[Theo]]\"\nstatus: review\ntags:\n  - ai\n  - rust\n  - sync\n---\nA: first line\nsecond line\nB was here\n"
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnect_with_last_seq_5000_docs_20_changed() {
    let dir = tmp();
    let server = start(config(dir.path())).await;
    let body = |i: usize| {
        format!(
            "# Note {i}\n\n{}\n",
            "Some text about the topic of this note. ".repeat(40)
        )
    };

    // Seed 5,000 docs offline, then connect: one hello, one push.
    let mut seeder = Client::new("seeder", &url(&server));
    let t = Instant::now();
    for i in 0..5000 {
        let id = format!("doc{i:05}");
        let md = format!("---\nid: {id}\n---\n{}", body(i));
        seeder
            .edit(&id, |d| {
                assert!(nisaba_server::docmodel::apply_markdown(d, &md))
            })
            .await;
        seeder.add_file(&id, &format!("note-{i}.md")).await;
    }
    let build = t.elapsed();
    let t = Instant::now();
    let seed = seeder.connect().await.unwrap();
    println!(
        "seed: built 5,000 docs in {build:?}, handshake {:?}, {seed:?}",
        t.elapsed()
    );

    // A second device syncs everything from scratch.
    let mut laptop = Client::new("laptop", &url(&server));
    let t = Instant::now();
    let full = laptop.connect().await.unwrap();
    println!("fresh full sync: {:?}, {full:?}", t.elapsed());
    assert_eq!(laptop.docs.len(), 5001);
    assert_eq!(laptop.text("doc04999"), seeder.text("doc04999"));

    // The laptop goes offline and edits 20 docs; the seeder edits 20 others.
    laptop.disconnect().await;
    for i in 0..20 {
        laptop
            .edit(&format!("doc{i:05}"), |d| {
                d.get_text("body")
                    .insert(0, "Edited on the laptop. ")
                    .unwrap()
            })
            .await;
    }
    for i in 100..120 {
        seeder
            .edit(&format!("doc{i:05}"), |d| {
                d.get_text("body").insert(0, "Edited online. ").unwrap()
            })
            .await;
    }
    let t = Instant::now();
    let re = laptop.connect().await.unwrap();
    let took = t.elapsed();
    println!(
        "RECONNECT 5,000 docs, 20 changed offline + 20 changed by others: {took:?}, {} msgs out, {} msgs in, {} bytes up, {} bytes down",
        re.msgs_out, re.msgs_in, re.bytes_out, re.bytes_in
    );
    assert!(re.msgs_out + re.msgs_in <= 4, "{re:?}");
    assert!(re.bytes_out < 20_000, "{re:?}");
    for i in 100..120 {
        assert!(laptop
            .text(&format!("doc{i:05}"))
            .starts_with("Edited online. "));
    }
    assert!(
        seeder
            .pump_until(|c| (0..20).all(|i| c
                .text(&format!("doc{i:05}"))
                .starts_with("Edited on the laptop. ")))
            .await
    );
    let t = Instant::now();
    server.flush_markdown().await;
    println!("markdown flush: {:?}", t.elapsed());
    let t = Instant::now();
    server.shutdown().await;
    println!("shutdown: {:?}", t.elapsed());
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_mid_session_loses_and_duplicates_nothing() {
    let dir = tmp();
    let server = start(config(dir.path())).await;
    let mut a = Client::new("a", &url(&server));
    let mut b = Client::new("b", &url(&server));
    a.connect().await.unwrap();
    b.connect().await.unwrap();
    a.create("r1", "r1.md", "---\nid: r1\n---\nstart\n").await;
    a.edit("r1", |d| {
        d.get_text("body").insert(0, "[online-a]").unwrap()
    })
    .await;
    assert!(b.pump_until(|c| c.text("r1").contains("[online-a]")).await);
    let rows_before = rows(dir.path(), "SELECT COUNT(*) FROM updates");

    // Restart. Both sockets close with 1012.
    server.shutdown().await;
    assert!(!a.pump_until(|_| false).await);
    assert_eq!(a.closed.as_ref().map(|c| c.0), Some(close::RESTART));
    a.edit("r1", |d| {
        d.get_text("body").insert(0, "[offline-a]").unwrap()
    })
    .await;
    b.pump_until(|_| false).await;
    b.edit("r1", |d| {
        let t = d.get_text("body");
        t.insert(t.len_unicode(), "[offline-b]\n").unwrap();
    })
    .await;

    let server = start(config(dir.path())).await;
    a.url = url(&server);
    b.url = url(&server);
    a.connect().await.unwrap();
    b.connect().await.unwrap();
    let done =
        |c: &Client| c.text("r1").contains("[offline-a]") && c.text("r1").contains("[offline-b]");
    assert!(a.pump_until(done).await);
    assert!(b.pump_until(done).await);
    for c in [&a, &b] {
        let t = c.text("r1");
        for mark in ["[online-a]", "[offline-a]", "[offline-b]", "start"] {
            assert_eq!(t.matches(mark).count(), 1, "{mark} in {t:?}");
        }
    }
    assert_eq!(
        rows(dir.path(), "SELECT COUNT(*) FROM updates"),
        rows_before + 2
    );

    // Reconnecting again, or resending an update, stores nothing new.
    let (bytes, _) = a
        .edit("r1", |d| d.get_text("body").insert(0, "x").unwrap())
        .await;
    let again = a.send_update("r1", &bytes).await;
    assert!(
        matches!(again, ServerMsg::Ack { seq: None, .. }),
        "{again:?}"
    );
    a.disconnect().await;
    a.connect().await.unwrap();
    assert_eq!(
        rows(dir.path(), "SELECT COUNT(*) FROM updates"),
        rows_before + 3
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn updates_are_stored_before_ack_and_broadcast() {
    let dir = tmp();
    let mut cfg = config(dir.path());
    cfg.busy_timeout = Duration::from_millis(200);
    let server = start(cfg).await;
    let mut a = Client::new("a", &url(&server));
    let mut b = Client::new("b", &url(&server));
    a.connect().await.unwrap();
    b.connect().await.unwrap();
    a.create("p1", "p1.md", "hello\n").await;
    assert!(b.pump_until(|c| c.text("p1") == "hello\n").await);

    // The row exists by the time the ack arrives.
    let (_, ack) = a
        .edit("p1", |d| d.get_text("body").insert(0, "1 ").unwrap())
        .await;
    let Some(ServerMsg::Ack { seq: Some(seq), .. }) = ack else {
        panic!("{ack:?}")
    };
    assert_eq!(
        rows(
            dir.path(),
            &format!("SELECT COUNT(*) FROM updates WHERE seq = {seq} AND doc_id = 'p1'")
        ),
        1
    );
    assert!(b.pump_until(|c| c.text("p1") == "1 hello\n").await);

    // With the database locked, the write fails: no ack, no broadcast.
    let lock = Connection::open(db_file(dir.path())).unwrap();
    lock.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let (bytes, reply) = a
        .edit("p1", |d| d.get_text("body").insert(0, "2 ").unwrap())
        .await;
    assert!(
        matches!(&reply, Some(ServerMsg::Error { code: c, .. }) if c == code::STORAGE),
        "{reply:?}"
    );
    b.pump_for(Duration::from_millis(500)).await;
    assert_eq!(
        b.text("p1"),
        "1 hello\n",
        "a failed write must not be broadcast"
    );
    lock.execute_batch("COMMIT").unwrap();
    drop(lock);

    // The server dropped the failed import from memory, so a resend is stored once.
    let reply = a.send_update("p1", &bytes).await;
    assert!(
        matches!(reply, ServerMsg::Ack { seq: Some(_), .. }),
        "{reply:?}"
    );
    assert!(b.pump_until(|c| c.text("p1") == "2 1 hello\n").await);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn compaction_keeps_history_and_state() {
    let dir = tmp();
    let mut cfg = config(dir.path());
    cfg.compact_min_rows = 5;
    cfg.compact_idle = Duration::ZERO;
    let server = start(cfg).await;
    let mut a = Client::new("a", &url(&server));
    a.connect().await.unwrap();
    a.create("c1", "c1.md", "---\nid: c1\n---\n").await;
    let mut early = None;
    for i in 0..30 {
        a.edit("c1", |d| {
            let t = d.get_text("body");
            t.insert(t.len_unicode(), &format!("line {i}\n")).unwrap();
        })
        .await;
        if i == 2 {
            early = Some((a.docs["c1"].oplog_frontiers(), a.text("c1")));
        }
    }
    let (early_frontiers, early_text) = early.unwrap();

    // Compaction may run part-way through the edits; a tail of up to
    // `compact_min_rows` rows after the snapshot is then left alone.
    let deadline = Instant::now() + WAIT;
    while rows(
        dir.path(),
        "SELECT COUNT(*) FROM updates WHERE doc_id = 'c1'",
    ) > 5
        || rows(
            dir.path(),
            "SELECT COUNT(*) FROM snapshots WHERE doc_id = 'c1'",
        ) == 0
    {
        assert!(Instant::now() < deadline, "compaction did not run");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        rows(
            dir.path(),
            "SELECT COUNT(*) FROM snapshots WHERE doc_id = 'c1'"
        ),
        1
    );

    // A fresh client gets the snapshot, with the full history in it.
    let mut fresh = Client::new("fresh", &url(&server));
    fresh.connect().await.unwrap();
    let d = &fresh.docs["c1"];
    assert_eq!(d.get_deep_value(), a.docs["c1"].get_deep_value());
    assert_eq!(d.len_changes(), a.docs["c1"].len_changes());
    d.checkout(&early_frontiers).unwrap();
    assert_eq!(d.get_text("body").to_string(), early_text);
    d.try_checkout_to_latest().unwrap();

    // Later edits land after the snapshot and load fine.
    a.edit("c1", |d| d.get_text("body").insert(0, "after\n").unwrap())
        .await;
    server.shutdown().await;
    let s = Storage::open(&db_file(dir.path()), Duration::from_secs(1)).unwrap();
    let loaded = s.load_doc("c1").unwrap();
    assert_eq!(loaded.get_deep_value(), a.docs["c1"].get_deep_value());
    loaded.checkout(&early_frontiers).unwrap();
    assert_eq!(loaded.get_text("body").to_string(), early_text);
}

#[tokio::test(flavor = "multi_thread")]
async fn manifest_rename_and_delete_versus_edit_both_orders() {
    let dir = tmp();
    let server = start(config(dir.path())).await;
    let mut a = Client::new("a", &url(&server));
    let mut b = Client::new("b", &url(&server));
    a.connect().await.unwrap();
    b.connect().await.unwrap();

    // Rename.
    a.create("f1", "old.md", "f1\n").await;
    a.rename("f1", "folder/new.md").await;
    assert!(
        b.pump_until(|c| c
            .entries()
            .get("f1")
            .and_then(|e| e.path.clone())
            .as_deref()
            == Some("folder/new.md"))
            .await
    );

    // Order 1: the delete reaches the server first, the offline edit after.
    a.create("t1", "t1.md", "t1\n").await;
    assert!(
        b.pump_until(|c| c.text("t1") == "t1\n" && c.entries().contains_key("t1"))
            .await
    );
    b.disconnect().await;
    b.edit("t1", |d| {
        d.get_text("body").insert(0, "offline edit ").unwrap()
    })
    .await;
    a.delete("t1").await;
    assert!(a.entries()["t1"].deleted);
    b.connect().await.unwrap();
    let restored = |c: &Client| c.entries().get("t1").is_some_and(|e| !e.deleted);
    assert!(a.pump_until(restored).await);
    assert!(b.pump_until(restored).await);
    let notice = a.docs[MANIFEST_ID].get_deep_value().to_json_value();
    assert!(
        notice["files"]["t1"]["restoredAfterDelete"]["reason"].is_string(),
        "{notice}"
    );

    // Order 2: the edit reaches the server first, the offline delete after.
    a.create("t2", "t2.md", "t2\n").await;
    assert!(
        b.pump_until(|c| c.text("t2") == "t2\n" && c.entries().contains_key("t2"))
            .await
    );
    b.disconnect().await;
    b.delete("t2").await;
    a.edit("t2", |d| {
        d.get_text("body").insert(0, "online edit ").unwrap()
    })
    .await;
    b.connect().await.unwrap();
    let restored = |c: &Client| {
        c.entries().get("t2").is_some_and(|e| !e.deleted) && c.text("t2").starts_with("online edit")
    };
    assert!(a.pump_until(restored).await);
    assert!(b.pump_until(restored).await);

    // A delete of a version that includes every edit stays deleted.
    a.delete("f1").await;
    assert!(b.pump_until(|c| c.entries()["f1"].deleted).await);
    a.pump_for(Duration::from_millis(200)).await;
    assert!(a.entries()["f1"].deleted);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn path_collision_gets_a_stored_name() {
    let dir = tmp();
    let server = start(config(dir.path())).await;
    let mut a = Client::new("a", &url(&server));
    let mut b = Client::new("b", &url(&server));
    // Both create untitled.md offline.
    a.create("u1", "untitled.md", "from a\n").await;
    b.create("u2", "Untitled.md", "from b\n").await;
    a.connect().await.unwrap();
    b.connect().await.unwrap();
    let resolved = |c: &Client| {
        let e = c.entries();
        e.get("u1").and_then(|e| e.path.clone()).as_deref() == Some("untitled.md")
            && e.get("u2").and_then(|e| e.path.clone()).as_deref() == Some("Untitled (2).md")
    };
    assert!(a.pump_until(resolved).await, "{:?}", a.entries());
    assert!(b.pump_until(resolved).await, "{:?}", b.entries());

    // Deleting the first file does not move the second.
    a.delete("u1").await;
    assert!(b.pump_until(|c| c.entries()["u1"].deleted).await);
    assert_eq!(b.entries()["u2"].path.as_deref(), Some("Untitled (2).md"));
    server.flush_markdown().await;
    let md = md_root(dir.path());
    assert!(md.join("Untitled (2).md").exists());
    assert!(
        !md.join("untitled.md").exists()
            || std::fs::read_to_string(md.join("untitled.md"))
                .unwrap()
                .contains("from b")
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn duplicate_creation_becomes_a_conflict_copy() {
    let dir = tmp();
    let server = start(config(dir.path())).await;
    let mut a = Client::new("a", &url(&server));
    let mut b = Client::new("b", &url(&server));
    // The same id created on two devices with different content (a git clone, say).
    a.create("dup", "topic.md", "---\nid: dup\n---\nversion A\n")
        .await;
    b.create("dup", "topic.md", "---\nid: dup\n---\nversion B\n")
        .await;
    a.connect().await.unwrap();
    b.connect().await.unwrap();

    let copy = b
        .log
        .iter()
        .find_map(|m| match m {
            ServerMsg::Pushed { acks, .. } => acks
                .iter()
                .find(|x| x.id == "dup")
                .and_then(|x| x.copy.clone()),
            _ => None,
        })
        .expect("pushed ack names the conflict copy");

    // A fresh client sees the first version under the original id, the
    // second under the new id, and a manifest entry saying so.
    let mut c = Client::new("c", &url(&server));
    c.connect().await.unwrap();
    assert_eq!(c.text("dup"), "version A\n");
    assert_eq!(c.text(&copy), "version B\n");
    assert_eq!(
        c.markdown(&copy),
        format!("---\nid: {copy}\n---\nversion B\n")
    );
    let m = c.docs[MANIFEST_ID].get_deep_value().to_json_value();
    let entry = &m["files"][&copy];
    assert_eq!(entry["conflictOf"]["of"], "dup", "{m}");
    assert_eq!(entry["path"], "topic (conflict).md");
    assert_eq!(entry["deleted"], false);

    // B's replica of dup merged both versions during the handshake, so its
    // next edit mixes them. The server refuses it and says why.
    let (_, reply) = b
        .edit("dup", |d| d.get_text("body").insert(0, "more ").unwrap())
        .await;
    assert!(
        matches!(&reply, Some(ServerMsg::Error { code: x, .. }) if x == code::CONFLICT_COPY),
        "{reply:?}"
    );

    // Recovery: drop the replica and ask for it in full (dirty, empty version).
    b.disconnect().await;
    b.docs.remove("dup");
    b.doc("dup");
    b.dirty.insert("dup".into());
    b.connect().await.unwrap();
    assert_eq!(
        b.text("dup"),
        "version A
"
    );
    assert_eq!(
        b.text(&copy),
        "version B
"
    );

    // A device that creates a duplicate while online, without having seen
    // the original, keeps editing the copy: its edits follow it there.
    let head = rows(
        dir.path(),
        "SELECT seq FROM sqlite_sequence WHERE name = 'updates'",
    );
    let mut d = Client::new("d", &url(&server));
    d.last_seq = head;
    d.connect().await.unwrap();
    assert!(d.docs.is_empty());
    let (_, reply) = d
        .edit("dup", |doc| {
            doc.get_text("body")
                .insert(
                    0,
                    "version D
",
                )
                .unwrap()
        })
        .await;
    let Some(ServerMsg::Ack {
        copy: Some(copy_d), ..
    }) = reply
    else {
        panic!("{reply:?}")
    };
    let (_, reply) = d
        .edit("dup", |doc| {
            doc.get_text("body").insert(0, "more ").unwrap()
        })
        .await;
    assert!(
        matches!(&reply, Some(ServerMsg::Ack { copy: Some(x), seq: Some(_), .. }) if *x == copy_d),
        "{reply:?}"
    );
    assert!(
        c.pump_until(|c| c.text(&copy_d)
            == "more version D
")
            .await
    );
    assert_eq!(
        c.text("dup"),
        "version A
"
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_token_wrong_version_unknown_workspace_and_garbage() {
    let dir = tmp();
    let server = start(config(dir.path())).await;
    let u = url(&server);
    assert_eq!(open_socket(&u, None).await.err(), Some(401));
    assert_eq!(open_socket(&u, Some("wrong")).await.err(), Some(401));
    // Bearer header works too.
    let mut req =
        tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(u.as_str())
            .unwrap();
    req.headers_mut()
        .insert("Authorization", format!("Bearer {TOKEN}").parse().unwrap());
    assert!(tokio_tungstenite::connect_async(req).await.is_ok());

    // Wrong protocol version: an error message, then close 4002.
    let mut c = Client::new("old", &u);
    c.connect().await.unwrap();
    c.disconnect().await;
    let mut ws = open_socket(&u, Some(TOKEN)).await.unwrap();
    use futures_util::{SinkExt, StreamExt};
    let h = br#"{"v":2,"t":"hello","workspace":"main","last_seq":0,"dirty":[],"blob_lens":[]}"#;
    let mut frame = (h.len() as u32).to_be_bytes().to_vec();
    frame.extend_from_slice(h);
    ws.send(tokio_tungstenite::tungstenite::Message::Binary(
        frame.into(),
    ))
    .await
    .unwrap();
    let mut got_error = false;
    let mut close_code = None;
    while let Some(Ok(m)) = ws.next().await {
        match m {
            tokio_tungstenite::tungstenite::Message::Binary(b) => {
                let (msg, _): (ServerMsg, _) = protocol::decode(&b).unwrap();
                got_error =
                    matches!(msg, ServerMsg::Error { ref code, .. } if code == "version_mismatch");
            }
            tokio_tungstenite::tungstenite::Message::Close(f) => {
                close_code = f.map(|f| u16::from(f.code));
                break;
            }
            _ => {}
        }
    }
    assert!(got_error);
    assert_eq!(close_code, Some(close::VERSION_MISMATCH));

    // Unknown workspace: close 4004.
    let mut c2 = Client::new("lost", &u);
    c2.ws_hello_raw(ClientMsg::Hello {
        workspace: "nope".into(),
        last_seq: 0,
        dirty: vec![],
    })
    .await;
    assert_eq!(
        c2.closed.as_ref().map(|c| c.0),
        Some(close::UNKNOWN_WORKSPACE)
    );

    // Garbage update bytes: rejected, the doc and the connection keep working.
    let mut a = Client::new("a", &u);
    let mut b = Client::new("b", &u);
    a.connect().await.unwrap();
    b.connect().await.unwrap();
    a.create("g1", "g1.md", "good\n").await;
    for junk in [vec![0u8; 0], b"not loro at all".to_vec(), vec![0xff; 300]] {
        let r = a.send_update("g1", &junk).await;
        assert!(
            matches!(&r, ServerMsg::Error { code: c, .. } if c == code::BAD_UPDATE),
            "{r:?}"
        );
    }
    // A real update with a flipped byte fails its checksum.
    let (mut bytes, _) = {
        let d = LoroDoc::new();
        d.get_text("body").insert(0, "x").unwrap();
        d.commit();
        (d.export(loro::ExportMode::all_updates()).unwrap(), ())
    };
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0x55;
    let r = a.send_update("g1", &bytes).await;
    assert!(
        matches!(&r, ServerMsg::Error { code: c, .. } if c == code::BAD_UPDATE),
        "{r:?}"
    );
    let r = a.send_update(MANIFEST_ID, b"junk").await;
    assert!(matches!(&r, ServerMsg::Error { .. }), "{r:?}");

    a.edit("g1", |d| d.get_text("body").insert(0, "still ").unwrap())
        .await;
    assert!(b.pump_until(|c| c.text("g1") == "still good\n").await);
    let mut fresh = Client::new("fresh", &u);
    fresh.connect().await.unwrap();
    assert_eq!(fresh.text("g1"), "still good\n");
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn presence_is_relayed_not_stored() {
    let dir = tmp();
    let server = start(config(dir.path())).await;
    let mut a = Client::new("a", &url(&server));
    let mut b = Client::new("b", &url(&server));
    a.connect().await.unwrap();
    b.connect().await.unwrap();
    let before = rows(dir.path(), "SELECT COUNT(*) FROM updates");
    a.send_msg(&ClientMsg::Eph { id: "n1".into() }, &[b"cursor at 3"])
        .await;
    assert!(
        b.pump_until(|c| c
            .log
            .iter()
            .any(|m| matches!(m, ServerMsg::Eph { id } if id == "n1")))
            .await
    );
    assert_eq!(rows(dir.path(), "SELECT COUNT(*) FROM updates"), before);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn markdown_copy_follows_edits_renames_and_deletes() {
    let dir = tmp();
    let server = start(config(dir.path())).await;
    let md = md_root(dir.path());
    let mut a = Client::new("a", &url(&server));
    a.connect().await.unwrap();
    let source = "---\nid: m1\ntype: topic\nstatus: to stream\ntags: [ai, tooling]\n---\n# Why\n\nBody text.\n";
    a.create("m1", "notes/m1.md", source).await;
    server.flush_markdown().await;
    let on_disk = std::fs::read_to_string(md.join("notes/m1.md")).unwrap();
    let parsed = nisaba_core::parse(source);
    assert_eq!(on_disk, nisaba_core::project(&parsed.props, &parsed.body));
    assert_eq!(on_disk, a.markdown("m1"));

    a.edit("m1", |d| {
        d.get_text("body").insert(0, "Edited. ").unwrap();
        d.get_map("props").insert("status", "done").unwrap();
    })
    .await;
    server.flush_markdown().await;
    assert_eq!(
        std::fs::read_to_string(md.join("notes/m1.md")).unwrap(),
        a.markdown("m1")
    );
    assert!(a.markdown("m1").contains("status: done"));

    a.rename("m1", "archive/m1-renamed.md").await;
    server.flush_markdown().await;
    assert!(!md.join("notes/m1.md").exists());
    assert!(!md.join("notes").exists(), "empty folder left behind");
    assert_eq!(
        std::fs::read_to_string(md.join("archive/m1-renamed.md")).unwrap(),
        a.markdown("m1")
    );

    a.delete("m1").await;
    server.flush_markdown().await;
    assert!(!md.join("archive/m1-renamed.md").exists());
    assert_eq!(
        std::fs::read_to_string(md.join(".trash/archive/m1-renamed.md")).unwrap(),
        a.markdown("m1")
    );

    // A manifest path that tries to leave the folder is not written.
    a.create("evil", "../escape.md", "x\n").await;
    server.flush_markdown().await;
    assert!(!dir.path().join("main/escape.md").exists());

    // After a restart the copy is still current, and later changes still apply.
    server.shutdown().await;
    let server = start(config(dir.path())).await;
    a.url = url(&server);
    a.connect().await.unwrap();
    a.create("m2", "m2.md", "second\n").await;
    server.flush_markdown().await;
    assert_eq!(
        std::fs::read_to_string(md.join("m2.md")).unwrap(),
        "second\n"
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn markdown_catches_up_after_a_restart() {
    let dir = tmp();
    let mut cfg = config(dir.path());
    // Long enough that nothing is written while the server runs.
    cfg.markdown_debounce = Duration::from_secs(3600);
    let server = start(cfg).await;
    let mut a = Client::new("a", &url(&server));
    a.connect().await.unwrap();
    a.create("k1", "k1.md", "keep\n").await;
    // Simulate a crash before the debounced write: drop the md_files record and the file.
    server.shutdown().await;
    std::fs::remove_file(md_root(dir.path()).join("k1.md")).unwrap();
    Connection::open(db_file(dir.path()))
        .unwrap()
        .execute("DELETE FROM md_files", [])
        .unwrap();
    let server = start(config(dir.path())).await;
    server.flush_markdown().await;
    assert_eq!(
        std::fs::read_to_string(md_root(dir.path()).join("k1.md")).unwrap(),
        "keep\n"
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn healthz_and_static_files_with_csp() {
    let dir = tmp();
    let web = tmp();
    std::fs::write(web.path().join("index.html"), "<p>app</p>").unwrap();
    let mut cfg = config(dir.path());
    cfg.web_dir = Some(web.path().to_path_buf());
    let server = start(cfg).await;
    let get = |path: &str| {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(server.addr).unwrap();
        write!(s, "GET {path} HTTP/1.0\r\nHost: x\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    };
    assert!(get("/healthz").contains(" 200 "));
    let page = get("/some/route");
    assert!(page.contains(" 200 ") && page.contains("<p>app</p>"));
    assert!(page
        .to_lowercase()
        .contains("content-security-policy: default-src 'self'"));
    assert!(get("/sync").contains(" 401 "));
    server.shutdown().await;
}
