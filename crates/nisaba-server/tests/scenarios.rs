//! The spike checks, ported to the harness in `common/`. Each test is named
//! after the check it ports: `c4_...` is check C4 in
//! `spikes/loro-sync/test.js`. Tests without an id port the merge scenarios
//! in `spikes/loro-offline/`. See `tests/README.md` for the full list and the
//! checks that wait for the web client.

mod common;

use std::time::{Duration, Instant};

use common::conflicts::Report;
use common::process::ProcServer;
use common::rng::usize_from_env;
use common::*;
use loro::{ToJson, VersionVector};
use nisaba_server::protocol::MANIFEST_ID;

const NOTE_BODY: &str =
    "# Meeting notes\n\nLine one.\nLine two.\nLine three.\n\n## Actions\n\n- call Ana\n";

fn note_md(id: &str) -> String {
    format!("---\nid: {id}\ntype: note\ntags: [work]\n---\n{NOTE_BODY}")
}

fn count(s: &str, sub: &str) -> usize {
    s.matches(sub).count()
}

fn manifest_json(c: &Client) -> serde_json::Value {
    c.docs[MANIFEST_ID].get_deep_value().to_json_value()
}

// ---- setup ------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn setup_new_file_gets_an_id_in_its_frontmatter() {
    let mut srv = TestServer::vault().await;
    let v = srv.dir().to_path_buf();
    write(
        &v,
        "note.md",
        &format!("---\ntype: note\ntags: [work]\n---\n{NOTE_BODY}"),
    );
    eventually("id written into note.md", || {
        file_id(&v, "note.md").is_some()
    })
    .await;
    let id = file_id(&v, "note.md").unwrap();
    let mut c = srv.client("a");
    c.connect().await.unwrap();
    until(&mut c, "note.md in the manifest", |c| {
        path_of(c, &id).as_deref() == Some("note.md")
    })
    .await;
    converge(&mut [&mut c], &[srv.endpoint("server")]).await;
    assert_eq!(c.text(&id), NOTE_BODY);
    srv.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_wrong_token_is_rejected() {
    let mut srv = TestServer::single().await;
    let u = srv.url();
    assert_eq!(open_socket(&u, Some("wrong")).await.err(), Some(401));
    assert_eq!(open_socket(&u, None).await.err(), Some(401));
    assert!(open_socket(&u, Some(TOKEN)).await.is_ok());
    srv.stop().await;
}

// ---- C: the vault bridge ------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn c1_client_edit_appears_in_the_file() {
    let mut srv = TestServer::vault().await;
    let v = srv.dir().to_path_buf();
    let mut c = srv.client("editor");
    c.connect().await.unwrap();
    c.create("n1", "note.md", &note_md("n1")).await;
    eventually("note.md written", || read(&v, "note.md").is_some()).await;

    let mut lat = Vec::new();
    for i in 0..10 {
        let mark = format!(" disk{i}");
        let t = Instant::now();
        c.append("n1", &mark).await;
        while !read(&v, "note.md").is_some_and(|s| s.contains(&mark)) {
            assert!(t.elapsed() < SLOW, "{mark} never reached the file");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        lat.push(t.elapsed());
    }
    lat.sort();
    println!(
        "C1: client edit -> file on disk: median {:?}, max {:?} (write debounce {:?})",
        lat[lat.len() / 2],
        lat[lat.len() - 1],
        srv.cfg.markdown_debounce
    );
    assert!(lat[lat.len() / 2] < Duration::from_secs(1), "{lat:?}");
    converge(&mut [&mut c], &[srv.endpoint("server")]).await;
    srv.stop().await;
}

const TYPED: &str = "CONCURRENT-EDIT-FROM-BROWSER ";

/// C2: an agent reads the file while the client types at the top, the client
/// keeps typing (so the bridge rewrites the file under the agent), then the
/// agent writes its edited copy of what it read, with CRLF and a frontmatter
/// change, while the client still types.
async fn agent_overwrite_while_client_types() -> (TestServer, Client) {
    let srv = TestServer::vault().await;
    let v = srv.dir().to_path_buf();
    let mut c = srv.client("browser");
    c.connect().await.unwrap();
    c.create("n1", "note.md", &note_md("n1")).await;
    let want = c.markdown("n1");
    eventually("note.md written", || {
        read(&v, "note.md").as_deref() == Some(want.as_str())
    })
    .await;

    let chars: Vec<char> = TYPED.chars().collect();
    for (i, ch) in chars[..8].iter().enumerate() {
        c.type_at("n1", i, &ch.to_string()).await;
    }
    eventually("typing on disk", || {
        read(&v, "note.md").is_some_and(|s| s.contains("CONCURRE"))
    })
    .await;
    let agent_read = read(&v, "note.md").unwrap();
    for (i, ch) in chars[8..16].iter().enumerate() {
        c.type_at("n1", 8 + i, &ch.to_string()).await;
    }
    eventually("more typing on disk", || {
        read(&v, "note.md").is_some_and(|s| s.contains("CONCURRENT-EDIT-"))
    })
    .await;
    let agent_write = format!(
        "{}\n## Added by agent\n\nAgent paragraph.\n",
        agent_read
            .replace("Line two.", "Line two, rewritten by the agent.")
            .replace("type: note", "type: note\nstatus: done")
    );
    write_crlf(&v, "note.md", &agent_write);
    for (i, ch) in chars[16..].iter().enumerate() {
        c.type_at("n1", 16 + i, &ch.to_string()).await;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    until(&mut c, "agent edit reached the client", |c| {
        c.text("n1").contains("Agent paragraph.")
    })
    .await;
    converge(&mut [&mut c], &[srv.endpoint("server")]).await;
    (srv, c)
}

#[tokio::test(flavor = "multi_thread")]
async fn c2_agent_crlf_overwrite_keeps_typing_from_the_gap() {
    let (mut srv, c) = agent_overwrite_while_client_types().await;
    let t = c.text("n1");
    println!("C2 line 1: {:?}", t.lines().next());
    assert!(t.starts_with(&format!("{TYPED}# Meeting notes")), "{t}");
    assert_eq!(count(&t, TYPED), 1, "{t}");
    assert_eq!(count(&t, "Agent paragraph."), 1, "{t}");
    assert_eq!(count(&t, "Line two"), 1, "{t}");
    assert!(t.contains("Line two, rewritten by the agent."), "{t}");
    srv.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn c2b_agent_frontmatter_change_kept_and_file_is_lf_again() {
    let (mut srv, c) = agent_overwrite_while_client_types().await;
    let disk = read(srv.dir(), "note.md").unwrap();
    assert_eq!(prop(&disk, "status").as_deref(), Some("done"), "{disk}");
    assert!(!disk.contains('\r'), "{disk:?}");
    assert_eq!(disk, c.markdown("n1"));
    srv.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn c3_bridge_writes_do_not_echo() {
    let mut srv = TestServer::vault().await;
    let v = srv.dir().to_path_buf();
    let mut c = srv.client("browser");
    c.connect().await.unwrap();
    c.create("e1", "echo.md", &note_md("e1")).await;
    eventually("echo.md written", || read(&v, "echo.md").is_some()).await;
    srv.flush().await;
    let sent0 = srv.bridge_updates();
    let written0 = srv.server().vault().unwrap().stats.written();
    let vv0 = c.docs["e1"].oplog_vv();

    // 20 keystrokes, each written to the file by the bridge.
    for ch in " echo-check-20chars!".chars() {
        c.append("e1", &ch.to_string()).await;
    }
    eventually("all keystrokes on disk", || {
        read(&v, "echo.md").is_some_and(|s| s.contains("echo-check-20chars!"))
    })
    .await;
    // Give the watcher time to report the writes, then settle.
    tokio::time::sleep(Duration::from_millis(400)).await;
    srv.flush().await;
    c.pump_for(Duration::from_millis(100)).await;
    let written = srv.server().vault().unwrap().stats.written() - written0;
    let sent = srv.bridge_updates() - sent0;
    println!("C3: bridge wrote echo.md {written} times, sent {sent} updates back");
    assert!(written >= 1);
    assert_eq!(sent, 0);
    // Only the client's own peer added changes.
    let vv = c.docs["e1"].oplog_vv();
    assert_eq!(vv.len(), vv0.len(), "another peer edited e1: {vv:?}");
    converge(&mut [&mut c], &[srv.endpoint("server")]).await;
    srv.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn c4_rename_on_disk_keeps_id() {
    let mut srv = TestServer::vault().await;
    let v = srv.dir().to_path_buf();
    let (mut a, mut b) = (srv.client("a"), srv.client("b"));
    a.connect().await.unwrap();
    b.connect().await.unwrap();
    a.create("n1", "note.md", &note_md("n1")).await;
    eventually("note.md written", || read(&v, "note.md").is_some()).await;
    until(&mut b, "b has note.md", |c| {
        path_of(c, "n1").as_deref() == Some("note.md")
    })
    .await;
    let before = b.entries().len();

    rename(&v, "note.md", "renamed.md").unwrap();
    for c in [&mut a, &mut b] {
        until(c, "rename reached the client", |c| {
            path_of(c, "n1").as_deref() == Some("renamed.md")
        })
        .await;
    }
    // Past the delete grace: the rename was not taken as a delete.
    tokio::time::sleep(Duration::from_millis(500)).await;
    converge(&mut [&mut a, &mut b], &[srv.endpoint("server")]).await;
    assert_eq!(b.entries().len(), before);
    assert!(!b.entries()["n1"].deleted);
    assert_eq!(file_id(&v, "renamed.md").as_deref(), Some("n1"));
    srv.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn c5_copy_on_disk_gets_a_new_id() {
    let mut srv = TestServer::vault().await;
    let v = srv.dir().to_path_buf();
    let mut a = srv.client("a");
    a.connect().await.unwrap();
    a.create("n1", "renamed.md", &note_md("n1")).await;
    eventually("renamed.md written", || read(&v, "renamed.md").is_some()).await;
    srv.flush().await;

    copy(&v, "renamed.md", "renamed copy.md").unwrap();
    eventually("the copy got a new id", || {
        file_id(&v, "renamed copy.md").is_some_and(|id| id != "n1")
    })
    .await;
    let copy_id = file_id(&v, "renamed copy.md").unwrap();
    until(&mut a, "copy in the manifest", |c| {
        id_at(c, "renamed copy.md").as_deref() == Some(copy_id.as_str())
    })
    .await;
    converge(&mut [&mut a], &[srv.endpoint("server")]).await;
    assert_eq!(path_of(&a, "n1").as_deref(), Some("renamed.md"));
    assert_eq!(file_id(&v, "renamed.md").as_deref(), Some("n1"));
    assert_eq!(a.text(&copy_id), NOTE_BODY);
    srv.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn c6_same_path_created_offline_on_two_devices() {
    let net = Net::start().await;
    net.both_offline().await;
    write(net.va(), "untitled.md", "Written on device 1\n");
    write(net.vb(), "untitled.md", "Written on device 2\n");
    eventually("ids written on both devices", || {
        file_id(net.va(), "untitled.md").is_some() && file_id(net.vb(), "untitled.md").is_some()
    })
    .await;
    net.flush().await;
    let (ia, ib) = (
        file_id(net.va(), "untitled.md").unwrap(),
        file_id(net.vb(), "untitled.md").unwrap(),
    );
    assert_ne!(ia, ib);

    net.pa.restore();
    net.pb.restore();
    let names = |v: &std::path::Path| {
        md_names(v)
            .into_iter()
            .filter(|n| n.starts_with("untitled"))
            .collect::<Vec<_>>()
    };
    eventually("both files on both disks", || {
        names(net.va()) == ["untitled (2).md", "untitled.md"]
            && names(net.vb()) == ["untitled (2).md", "untitled.md"]
    })
    .await;
    converge(&mut [], &net.endpoints()).await;
    for f in ["untitled.md", "untitled (2).md"] {
        assert_eq!(read(net.va(), f), read(net.vb(), f), "{f}");
    }
    let mut ids = [
        file_id(net.va(), "untitled.md").unwrap(),
        file_id(net.va(), "untitled (2).md").unwrap(),
    ];
    ids.sort();
    let mut want = [ia, ib];
    want.sort();
    assert_eq!(ids, want);
    net.shutdown().await;
}

// ---- D: delete versus edit ----------------------------------------------------

/// D0: target.md exists on both devices; B goes offline and edits it; A
/// deletes it. Returns the id and a client of R that saw the delete.
async fn delete_on_a_while_b_edits_offline(net: &Net) -> (String, Client) {
    write(
        net.va(),
        "target.md",
        "Draft that will be deleted on device 1.\n",
    );
    eventually("target.md on B with its id", || {
        file_id(net.vb(), "target.md").is_some()
    })
    .await;
    net.flush().await;
    let id = file_id(net.vb(), "target.md").unwrap();

    net.b_offline().await;
    append(net.vb(), "target.md", "Added on device 2 while offline.\n");
    wait_some_pending(net.b()).await;
    net.b().flush_vault().await;
    remove(net.va(), "target.md").unwrap();
    let mut obs = net.observer().await;
    until(&mut obs, "the delete reached R", |c| {
        c.entries().get(&id).is_some_and(|e| e.deleted)
    })
    .await;
    (id, obs)
}

#[tokio::test(flavor = "multi_thread")]
async fn d0_delete_on_disk_reaches_the_server_as_a_tombstone() {
    let net = Net::start().await;
    let (id, obs) = delete_on_a_while_b_edits_offline(&net).await;
    let entry = &manifest_json(&obs)["files"][&id];
    assert_eq!(entry["deleted"], true, "{entry}");
    assert!(entry["deletedAtVersion"].is_object(), "{entry}");
    assert!(read(net.va(), "target.md").is_none());
    net.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn d1_d2_offline_edit_beats_the_delete_and_is_recorded() {
    let net = Net::start().await;
    let (id, mut obs) = delete_on_a_while_b_edits_offline(&net).await;
    net.pb.restore();
    // D1: the file comes back on A with B's offline edit.
    eventually("target.md back on A with B's edit", || {
        read(net.va(), "target.md").is_some_and(|s| s.contains("Added on device 2"))
    })
    .await;
    until(&mut obs, "restored on R", |c| {
        c.entries().get(&id).is_some_and(|e| !e.deleted)
    })
    .await;
    assert!(read(net.vb(), "target.md").is_some());
    // D2: the restore is in the manifest, for a notice.
    let entry = &manifest_json(&obs)["files"][&id];
    assert!(
        entry["restoredAfterDelete"]["reason"].is_string(),
        "{entry}"
    );
    println!("D2 notice: {}", entry["restoredAfterDelete"]);
    converge(&mut [&mut obs], &net.endpoints()).await;
    net.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn d3_offline_delete_after_an_online_edit_restores_on_both() {
    let net = Net::start().await;
    write(net.va(), "target2.md", "Second draft.\n");
    eventually("target2.md on B with its id", || {
        file_id(net.vb(), "target2.md").is_some()
    })
    .await;
    net.flush().await;
    let id = file_id(net.vb(), "target2.md").unwrap();

    // A goes offline and deletes; B edits online and R stores it first.
    net.a_offline().await;
    let mut on_a = Client::new("local client of A", &url(net.a()));
    on_a.connect().await.unwrap();
    remove(net.va(), "target2.md").unwrap();
    until(&mut on_a, "the delete on A", |c| {
        c.entries().get(&id).is_some_and(|e| e.deleted)
    })
    .await;
    append(net.vb(), "target2.md", "Edited online on device 2.\n");
    let mut obs = net.observer().await;
    until(&mut obs, "B's edit on R", |c| {
        c.text(&id).contains("Edited online")
    })
    .await;

    net.pa.restore();
    eventually("target2.md back on A with B's edit", || {
        read(net.va(), "target2.md").is_some_and(|s| s.contains("Edited online"))
    })
    .await;
    until(&mut obs, "R has the delete and the restore", |c| {
        let m = manifest_json(c);
        m["files"][&id]["deleted"] == false && m["files"][&id]["restoredAfterDelete"].is_object()
    })
    .await;
    assert!(read(net.vb(), "target2.md").is_some());
    converge(&mut [&mut obs, &mut on_a], &net.endpoints()).await;
    net.shutdown().await;
}

// ---- G: the same file on two devices ------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn g1_identical_file_adopted_on_two_devices_is_not_doubled() {
    let net = Net::start().await;
    net.both_offline().await;
    let shared =
        "---\nid: from-git-0001\ntitle: Cloned\n---\n# Cloned from git\n\nSame bytes on both machines.\n";
    write(net.va(), "cloned.md", shared);
    write(net.vb(), "cloned.md", shared);
    net.flush().await;
    wait_some_pending(net.a()).await;
    wait_some_pending(net.b()).await;
    net.pa.restore();
    net.pb.restore();
    let mut obs = net.observer().await;
    until(&mut obs, "R has the doc", |c| c.has("from-git-0001")).await;
    converge(&mut [&mut obs], &net.endpoints()).await;
    let body = obs.text("from-git-0001");
    assert_eq!(count(&body, "# Cloned from git"), 1, "{body:?}");
    assert_eq!(read(net.va(), "cloned.md"), read(net.vb(), "cloned.md"));
    assert_eq!(read(net.va(), "cloned.md").as_deref(), Some(shared));
    assert!(
        !md_names(net.va()).iter().any(|n| n.contains("conflict")),
        "{:?}",
        md_names(net.va())
    );
    net.shutdown().await;
}

// ---- E and F: scale, restarts -------------------------------------------------

/// E0 to E2 and F3: seed a workspace, sync it fresh, reconnect after 20
/// offline changes, then reload it from SQLite. `NISABA_E2_DOCS` sets the size.
#[tokio::test(flavor = "multi_thread")]
async fn e2_f3_reconnect_after_20_of_5000_changed_and_reload() {
    let n = usize_from_env("NISABA_E2_DOCS", 5000);
    let mut srv = TestServer::single().await;
    let body = |i: usize| {
        format!(
            "# Note {i}\n\n{}\n",
            "Some text about the topic of this note. ".repeat(40)
        )
    };

    // E0: seed the docs offline, then connect: one hello, one push.
    let mut seeder = srv.client("seeder");
    let t = Instant::now();
    for i in 0..n {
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
        "E0: built {n} docs in {build:?}, handshake {:?}, {seed:?}",
        t.elapsed()
    );

    // E1: a second device syncs everything from scratch.
    let mut laptop = srv.client("laptop");
    let t = Instant::now();
    let full = laptop.connect().await.unwrap();
    println!(
        "E1: fresh full sync of {n} docs: {:?}, {full:?}",
        t.elapsed()
    );
    assert_eq!(laptop.docs.len(), n + 1);

    // E2: the laptop goes offline and edits 20 docs; the seeder edits 20 others.
    laptop.disconnect().await;
    for i in 0..20 {
        laptop
            .type_at(&format!("doc{i:05}"), 0, "Edited on the laptop. ")
            .await;
    }
    for i in 100..120 {
        seeder
            .type_at(&format!("doc{i:05}"), 0, "Edited online. ")
            .await;
    }
    let t = Instant::now();
    let re = laptop.connect().await.unwrap();
    println!(
        "E2: reconnect, {n} docs, 20 changed offline + 20 changed by others: {:?}, {} msgs out, {} msgs in, {} bytes up, {} bytes down",
        t.elapsed(), re.msgs_out, re.msgs_in, re.bytes_out, re.bytes_in
    );
    assert!(re.msgs_out + re.msgs_in <= 4, "{re:?}");
    assert!(re.bytes_out < 20_000, "{re:?}");
    for i in 100..120 {
        assert!(laptop
            .text(&format!("doc{i:05}"))
            .starts_with("Edited online. "));
    }
    until(&mut seeder, "the laptop's edits", |c| {
        (0..20).all(|i| {
            c.text(&format!("doc{i:05}"))
                .starts_with("Edited on the laptop. ")
        })
    })
    .await;

    // F3: reload the whole workspace from SQLite.
    let t = Instant::now();
    srv.restart().await;
    let restart = t.elapsed();
    let t = Instant::now();
    let fresh = srv.observer().await;
    println!(
        "F3: restart {restart:?}, then a fresh full sync of {} docs {:?}",
        fresh.docs.len(),
        t.elapsed()
    );
    assert_eq!(state(&fresh), state(&seeder));
    srv.stop().await;
}

/// F1: a vault-mode server is killed (no clean shutdown) while two clients
/// are connected. One client edits offline, someone edits the file on disk,
/// then the server starts again.
async fn kill_with_offline_edits_from_client_and_disk() -> (
    tempfile::TempDir,
    tempfile::TempDir,
    ProcServer,
    Client,
    Client,
) {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path().to_path_buf();
    let mut srv = ProcServer::spawn(data.path(), Some(&v)).await;
    let (mut p1, mut p2) = (Client::new("p1", &srv.url()), Client::new("p2", &srv.url()));
    p1.connect().await.unwrap();
    p2.connect().await.unwrap();
    p1.create("n1", "note.md", &note_md("n1")).await;
    let want = p1.markdown("n1");
    eventually("note.md written", || {
        read(&v, "note.md").as_deref() == Some(want.as_str())
    })
    .await;
    until(&mut p2, "p2 has the note", |c| c.text("n1") == NOTE_BODY).await;

    srv.kill();
    for c in [&mut p1, &mut p2] {
        until(c, "the socket closed", |c| !c.online()).await;
    }
    p1.append("n1", " WHILE-DOWN").await;
    append(&v, "note.md", "\nDisk edit while the server was down.\n");
    srv.start().await;
    converge(&mut [&mut p1, &mut p2], &[srv.endpoint("server")]).await;
    (data, vault, srv, p1, p2)
}

#[tokio::test(flavor = "multi_thread")]
async fn f1_kill_and_restart_keeps_offline_edits_from_client_and_disk_once() {
    let (_data, vault, mut srv, p1, _p2) = kill_with_offline_edits_from_client_and_disk().await;
    let t = p1.text("n1");
    assert_eq!(count(&t, "WHILE-DOWN"), 1, "{t}");
    assert_eq!(count(&t, "Disk edit while the server was down."), 1, "{t}");
    let mut obs = Client::new("observer", &srv.url());
    obs.connect().await.unwrap();
    assert_eq!(obs.text("n1"), t);
    assert_eq!(read(vault.path(), "note.md").unwrap(), p1.markdown("n1"));
    srv.kill();
}

#[tokio::test(flavor = "multi_thread")]
async fn f2_f4_second_kill_reloads_the_same_docs_and_stays_in_sync() {
    let (_data, vault, mut srv, mut p1, mut p2) =
        kill_with_offline_edits_from_client_and_disk().await;
    let mut obs = Client::new("before", &srv.url());
    obs.connect().await.unwrap();
    let before = state(&obs);

    srv.kill();
    srv.start().await;
    // F2: docs and manifest identical after the reload.
    let mut after = Client::new("after", &srv.url());
    after.connect().await.unwrap();
    assert_eq!(state(&after), before);
    println!("F2: {} docs identical after the second kill", before.len());

    // F4: still in sync: the clients reconnect, and an edit still flows.
    converge(&mut [&mut p1, &mut p2], &[srv.endpoint("server")]).await;
    p2.append("n1", "\nAfter the second restart.\n").await;
    eventually("the edit on disk", || {
        read(vault.path(), "note.md").is_some_and(|s| s.contains("After the second restart."))
    })
    .await;
    converge(&mut [&mut p1, &mut p2], &[srv.endpoint("server")]).await;
    srv.kill();
}

/// The protocol part of B1: a client saves its docs, `last_seq` and dirty set,
/// starts again from them offline, and its offline edits reach the server once.
/// (B1 itself, a browser reload from IndexedDB, waits for the web client.)
#[tokio::test(flavor = "multi_thread")]
async fn persisted_client_restarts_offline_and_syncs_its_edits_once() {
    let mut srv = TestServer::single().await;
    let mut a = srv.client("a");
    let mut b = srv.client("b");
    a.connect().await.unwrap();
    b.connect().await.unwrap();
    a.create("n1", "note.md", &note_md("n1")).await;
    until(&mut b, "b has n1", |c| c.text("n1") == NOTE_BODY).await;
    a.drop_socket();
    a.append("n1", "OFFLINE-A\n").await;
    b.type_at("n1", 0, "ONLINE-B ").await;
    let saved = a.persist();
    drop(a);

    let mut a = Client::restore("a", &srv.url(), &saved);
    a.append("n1", "AFTER-RELOAD\n").await;
    assert!(!b.text("n1").contains("OFFLINE-A"));
    converge(&mut [&mut a, &mut b], &[srv.endpoint("server")]).await;
    let t = b.text("n1");
    for mark in ["OFFLINE-A", "AFTER-RELOAD", "ONLINE-B"] {
        assert_eq!(count(&t, mark), 1, "{mark} in {t}");
    }
    srv.stop().await;
}

// ---- merge scenarios from spikes/loro-offline ---------------------------------

const TOPIC: &str = "---
id: 01JTOPIC0001
type: topic
status: to stream
owner: \"[[Theo]]\"
tags: [ai, tooling]
---
# Why I still use Notion

Intro paragraph about the pipeline.

## Research

Notion died during filming today.

## Thumbnail ideas

- angry face
- notion logo on fire
";

/// `scenario.js`: Ana (a client of the shared server) and Nico (a desktop
/// with a vault folder) both edit one record offline; an agent on Nico's
/// machine rewrites the whole file with CRLF; Nico reconnects, then Ana.
#[tokio::test(flavor = "multi_thread")]
async fn offline_two_people_and_an_agent_rewrite_converge() {
    let net = Net::start().await;
    let nico = net.va().to_path_buf();
    let id = "01JTOPIC0001";
    let mut ana = Client::new("ana", &url(&net.r));
    ana.connect().await.unwrap();

    // 1. Ana creates the note; Nico's desktop writes it to his folder.
    ana.apply_markdown(id, Some("Ana: create note"), TOPIC)
        .await;
    ana.add_file(id, "topic.md").await;
    let first = ana.markdown(id);
    eventually("topic.md on Nico's disk", || {
        read(&nico, "topic.md").as_deref() == Some(first.as_str())
    })
    .await;
    // Writing back the file as it is changes nothing.
    net.flush().await;
    let sent0 = net.a().vault().unwrap().stats.updates();
    write(&nico, "topic.md", &first);
    tokio::time::sleep(Duration::from_millis(300)).await;
    net.flush().await;
    assert_eq!(net.a().vault().unwrap().stats.updates(), sent0, "echo");

    // 2. Both offline for days.
    ana.disconnect().await;
    net.a_offline().await;
    let ana_md = ana
        .markdown(id)
        .replace(
            "Intro paragraph about the pipeline.",
            "Intro: how one Notion workspace runs the whole channel.",
        )
        .replace(
            "Notion died during filming today.",
            "Notion went down mid-recording, twice.",
        )
        .replace("status: to stream", "status: in progress")
        .replace("  - ai\n", "  - ai\n  - notion\n");
    ana.apply_markdown(id, Some("Ana: edit intro, status, research"), &ana_md)
        .await;

    let stats = &net.a().vault().unwrap().stats;
    let sent = stats.updates();
    let nico_md = first
        .replace("status: to stream", "status: recorded")
        .replace(
            "Notion died during filming today.",
            "Notion crashed while I was filming.",
        )
        .replace("  - ai\n", "  - ai\n  - outage\n");
    write(&nico, "topic.md", &nico_md);
    eventually("Nico's edit imported", || stats.updates() > sent).await;
    net.a().flush_vault().await;

    // The agent rewrites the whole file on Nico's machine, with CRLF.
    let (sent, ops0) = (stats.updates(), stats.ops());
    let agent = format!(
        "{}\n## Sponsor slot\n\nG2I read at 2:10.\n",
        read(&nico, "topic.md").unwrap()
    )
    .replace("- angry face", "- angry face, red background");
    write_crlf(&nico, "topic.md", &agent);
    eventually("agent edit imported", || stats.updates() > sent).await;
    net.a().flush_vault().await;
    let ops = stats.ops() - ops0;
    println!(
        "agent rewrite with CRLF: {ops} ops for a {} character file",
        agent.chars().count()
    );
    assert!(ops < 120, "{ops} ops: not a minimal edit");
    eventually("Nico's file is LF again", || {
        read(&nico, "topic.md").is_some_and(|s| !s.contains('\r') && s.contains("Sponsor slot"))
    })
    .await;

    // 3. Nico reconnects first, then Ana.
    net.pa.restore();
    let mut obs = net.observer().await;
    until(&mut obs, "Nico's edits on R", |c| {
        c.text(id).contains("Sponsor slot")
    })
    .await;
    let report: Report = ana.connect_with_report().await;
    converge(&mut [&mut ana, &mut obs], &net.endpoints()).await;

    let merged = read(&nico, "topic.md").unwrap();
    println!("--- merged file ---\n{merged}--- end ---");
    assert_eq!(merged, ana.markdown(id));
    assert!(
        merged.contains("tags:\n  - ai\n  - notion\n  - outage\n  - tooling\n"),
        "concurrent tag additions both kept"
    );
    assert_eq!(count(&merged, "## Sponsor slot"), 1);
    assert_eq!(count(&merged, "## Research"), 1);
    assert!(merged.contains("Intro: how one Notion workspace runs the whole channel."));
    assert!(merged.contains("- angry face, red background\n"));
    let lines: Vec<&str> = merged.lines().collect();
    assert!(lines.contains(&"Notion went down mid-recording, twice."));
    assert!(lines.contains(&"Notion crashed while I was filming."));
    assert!(!merged.contains("died"));

    // Conflicts Ana's client should show.
    println!("report: {report:?}");
    assert!(
        report.props.iter().any(|c| c.id == id && c.key == "status"),
        "same-key conflict detected"
    );
    assert!(
        report.overlapping.get(id).is_some_and(|l| !l.is_empty()),
        "overlapping body edit detected"
    );
    println!(
        "status kept: {:?} (by Loro's Lamport order, not by wall-clock time)",
        prop(&merged, "status")
    );

    // 4. History: every change has its message and a timestamp.
    let doc = &obs.docs[id];
    let json = doc
        .export_json_updates(&VersionVector::default(), &doc.oplog_vv())
        .unwrap();
    for ch in &json.changes {
        println!("change {:?} at {}: {:?}", ch.id, ch.timestamp, ch.msg);
        assert!(ch.timestamp > 0, "{:?}", ch.id);
        assert!(
            ch.msg.as_deref().is_some_and(|m| !m.is_empty()),
            "{:?}",
            ch.id
        );
    }
    assert!(json
        .changes
        .iter()
        .any(|c| c.msg.as_deref() == Some("external edit: topic.md")));

    // 5. Ana restores her Research sentence from before the merge, as a new edit.
    let old = ana.docs[id]
        .fork_at(&report.before_merge[id])
        .unwrap()
        .get_text("body")
        .to_string();
    let research = |t: &str| {
        let start = t.find("## Research\n\n").unwrap() + "## Research\n\n".len();
        let end = start + t[start..].find("\n\n").unwrap() + 1;
        (start, end)
    };
    let (s, e) = research(&old);
    let old_para = old[s..e].to_string();
    assert_eq!(old_para, "Notion went down mid-recording, twice.\n");
    let now = ana.text(id);
    let (s, e) = research(&now);
    let restored = format!("{}{}{}", &now[..s], old_para, &now[e..]);
    ana.set_body(id, &restored).await;
    converge(&mut [&mut ana, &mut obs], &net.endpoints()).await;
    let after = read(&nico, "topic.md").unwrap();
    assert!(after.contains("## Research\n\nNotion went down mid-recording, twice.\n\n"));
    assert!(!after.contains("crashed"));
    assert!(after.contains("Sponsor slot"));
    net.shutdown().await;
}

/// `variant-line.js`: two people rewrite the same sentence offline. Imported
/// line by line, as edits from files are, both sentences survive whole.
#[tokio::test(flavor = "multi_thread")]
async fn line_import_keeps_both_rewrites_of_one_sentence() {
    let mut srv = TestServer::single().await;
    let base = "## Research\n\nNotion died during filming today.\n\nOther paragraph.\n";
    let (mut a, mut b) = (srv.client("a"), srv.client("b"));
    a.connect().await.unwrap();
    b.connect().await.unwrap();
    a.create("s1", "research.md", &format!("---\nid: s1\n---\n{base}"))
        .await;
    until(&mut b, "b has s1", |c| c.text("s1") == base).await;
    a.disconnect().await;
    b.disconnect().await;
    let rewrite = |s: &str| base.replace("Notion died during filming today.", s);
    a.set_body("s1", &rewrite("Notion went down mid-recording, twice."))
        .await;
    b.set_body("s1", &rewrite("Notion crashed while I was filming."))
        .await;
    a.connect().await.unwrap();
    let report = b.connect_with_report().await;
    assert!(report.overlapping.contains_key("s1"), "{report:?}");
    converge(&mut [&mut a, &mut b], &[srv.endpoint("server")]).await;
    let t = a.text("s1");
    println!("line-level merge:\n{t}");
    let lines: Vec<&str> = t.lines().collect();
    assert!(lines.contains(&"Notion went down mid-recording, twice."));
    assert!(lines.contains(&"Notion crashed while I was filming."));
    assert!(!t.contains("died"));
    assert!(t.ends_with("\n\nOther paragraph.\n"), "{t}");

    // For comparison, what a character-level diff of the same two files does.
    let char_level = {
        let s = loro::LoroDoc::new();
        s.get_text("body").insert(0, base).unwrap();
        s.commit();
        let snap = s.export(loro::ExportMode::Snapshot).unwrap();
        let (x, y) = (loro::LoroDoc::new(), loro::LoroDoc::new());
        x.import(&snap).unwrap();
        y.import(&snap).unwrap();
        x.get_text("body")
            .update(
                &rewrite("Notion went down mid-recording, twice."),
                Default::default(),
            )
            .unwrap();
        y.get_text("body")
            .update(
                &rewrite("Notion crashed while I was filming."),
                Default::default(),
            )
            .unwrap();
        x.commit();
        y.commit();
        x.import(&y.export(loro::ExportMode::all_updates()).unwrap())
            .unwrap();
        x.get_text("body").to_string()
    };
    println!("character-level merge, for comparison:\n{char_level}");
    srv.stop().await;
}

/// Concurrent tag additions from two offline clients and a file on disk are
/// all kept.
#[tokio::test(flavor = "multi_thread")]
async fn concurrent_tag_additions_are_all_kept() {
    let mut srv = TestServer::vault().await;
    let v = srv.dir().to_path_buf();
    let (mut a, mut b) = (srv.client("a"), srv.client("b"));
    a.connect().await.unwrap();
    b.connect().await.unwrap();
    a.create(
        "t1",
        "tagged.md",
        "---\nid: t1\ntags: [ai, tooling]\n---\nBody.\n",
    )
    .await;
    let want = a.markdown("t1");
    eventually("tagged.md written", || {
        read(&v, "tagged.md").as_deref() == Some(want.as_str())
    })
    .await;
    until(&mut b, "b has t1", |c| c.has("t1")).await;
    a.disconnect().await;
    b.disconnect().await;
    a.add_to_list("t1", "tags", "notion").await;
    b.add_to_list("t1", "tags", "outage").await;
    let sent = srv.bridge_updates();
    write(
        &v,
        "tagged.md",
        &want.replace("  - ai\n", "  - ai\n  - rust\n"),
    );
    eventually("disk edit imported", || srv.bridge_updates() > sent).await;

    converge(&mut [&mut a, &mut b], &[srv.endpoint("server")]).await;
    // Both clients appended at the same place, so the value decides.
    assert!(
        a.markdown("t1")
            .contains("tags:\n  - ai\n  - rust\n  - tooling\n  - notion\n  - outage\n"),
        "{}",
        a.markdown("t1")
    );
    srv.stop().await;
}

/// List order with two offline clients and an edit on disk: one client moves
/// a value, the other removes one and inserts another, and the file gets a
/// value added at the end. Every change applies, the order is the same
/// everywhere, and writing the merged file back makes no edits.
#[tokio::test(flavor = "multi_thread")]
async fn list_order_from_two_offline_clients_and_disk_converges() {
    let mut srv = TestServer::vault().await;
    let v = srv.dir().to_path_buf();
    let (mut a, mut b) = (srv.client("a"), srv.client("b"));
    a.connect().await.unwrap();
    b.connect().await.unwrap();
    a.create(
        "l1",
        "paper.md",
        "---\nid: l1\nauthors: [Smith, Adams, Lee]\n---\nBody.\n",
    )
    .await;
    let want = a.markdown("l1");
    assert!(
        want.contains("authors:\n  - Smith\n  - Adams\n  - Lee\n"),
        "{want}"
    );
    eventually("paper.md written", || {
        read(&v, "paper.md").as_deref() == Some(want.as_str())
    })
    .await;
    until(&mut b, "b has l1", |c| c.has("l1")).await;
    a.disconnect().await;
    b.disconnect().await;
    a.set_list("l1", "authors", &["Lee", "Smith", "Adams"])
        .await;
    b.set_list("l1", "authors", &["Smith", "Baker", "Lee"])
        .await;
    let sent = srv.bridge_updates();
    write(
        &v,
        "paper.md",
        &want.replace("  - Lee\n", "  - Lee\n  - Young\n"),
    );
    eventually("disk edit imported", || srv.bridge_updates() > sent).await;

    converge(&mut [&mut a, &mut b], &[srv.endpoint("server")]).await;
    assert_eq!(a.list("l1", "authors"), ["Lee", "Smith", "Baker", "Young"]);
    let merged = a.markdown("l1");
    assert!(
        merged.contains("authors:\n  - Lee\n  - Smith\n  - Baker\n  - Young\n"),
        "{merged}"
    );
    eventually("merged file on disk", || {
        read(&v, "paper.md").as_deref() == Some(merged.as_str())
    })
    .await;
    // The file as written reads back with no edits.
    srv.flush().await;
    let sent = srv.bridge_updates();
    write(&v, "paper.md", &merged);
    tokio::time::sleep(Duration::from_millis(300)).await;
    srv.flush().await;
    assert_eq!(srv.bridge_updates(), sent, "echo");
    srv.stop().await;
}

/// `variant-lww.js`: two people set the same property offline. Every replica
/// ends with the same value, and the client that reconnects second can tell
/// the user. Which value wins follows Loro's Lamport order, not wall-clock
/// time (an open item in the roadmap).
#[tokio::test(flavor = "multi_thread")]
async fn same_property_set_on_both_sides_is_detected_and_converges() {
    let mut srv = TestServer::single().await;
    let (mut a, mut b) = (srv.client("ana"), srv.client("nico"));
    a.connect().await.unwrap();
    b.connect().await.unwrap();
    a.create("p1", "p.md", "---\nid: p1\nstatus: to stream\n---\nx\n")
        .await;
    until(&mut b, "b has p1", |c| c.has("p1")).await;
    a.disconnect().await;
    b.disconnect().await;
    // Ana types a lot, then sets the status; Nico sets it later.
    a.set_body("p1", &format!("{}\n", "x".repeat(50))).await;
    a.set_prop("p1", "status", "in progress").await;
    b.set_prop("p1", "status", "recorded").await;

    a.connect().await.unwrap();
    let report = b.connect_with_report().await;
    println!("report: {report:?}");
    let c = report
        .props
        .iter()
        .find(|c| c.key == "status")
        .expect("the status conflict is detected");
    assert_eq!(
        c.local,
        Some(nisaba_core::PropValue::String("recorded".into()))
    );
    assert_eq!(
        c.remote,
        Some(nisaba_core::PropValue::String("in progress".into()))
    );
    converge(&mut [&mut a, &mut b], &[srv.endpoint("server")]).await;
    let kept = prop(&a.markdown("p1"), "status");
    assert_eq!(kept, prop(&b.markdown("p1"), "status"));
    println!("status kept on every replica: {kept:?}");
    srv.stop().await;
}

// ---- the harness itself -------------------------------------------------------

/// The checks in `common::check` find what they are meant to find, so a run
/// that converges means something. No server: an offline client and a folder.
#[tokio::test(flavor = "multi_thread")]
async fn harness_checks_catch_clashes_stale_files_and_differences() {
    let dir = tmp();
    let v = dir.path();
    let mut c = Client::new("offline", "ws://127.0.0.1:9/sync");
    c.create("x1", "same.md", "---\nid: x1\n---\none\n").await;
    c.create("x2", "Same.md", "---\nid: x2\n---\ntwo\n").await;
    let found = manifest_problems(&c);
    assert!(found.iter().any(|p| p.contains("live ids")), "{found:?}");

    write(v, "same.md", &c.markdown("x1"));
    let found = vault_problems(&c, v);
    assert!(found.iter().any(|p| p.contains("x2: no file")), "{found:?}");
    assert!(!found.iter().any(|p| p.starts_with("same.md")), "{found:?}");
    write(v, "same.md", "---\nid: x1\n---\nstale\n");
    let found = vault_problems(&c, v);
    assert!(found.iter().any(|p| p.contains("differs")), "{found:?}");
    write(v, "sub/copy.md", "---\nid: x1\n---\none\n");
    let found = vault_problems(&c, v);
    assert!(found.iter().any(|p| p.contains("two files")), "{found:?}");

    let mut d = Client::new("other", "ws://127.0.0.1:9/sync");
    d.create("x1", "same.md", "---\nid: x1\n---\none\n").await;
    assert!(!state_diff("c", &state(&c), "d", &state(&d)).is_empty());
}
