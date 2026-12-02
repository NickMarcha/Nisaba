//! Upstream sync: a remote server R, and two local servers A and B in vault
//! mode, each with its own folder and R as its upstream. A TCP proxy sits
//! between each local server and R, so a test can take one device offline
//! and bring it back without stopping anything.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::*;
use nisaba_server::protocol::MANIFEST_ID;
use nisaba_server::{Config, RunningServer};

/// Convergence across three servers takes a few hops; allow more than `WAIT`.
const SLOW: Duration = Duration::from_secs(60);

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn local_config(data: &Path, vault: &Path, upstream: &Proxy) -> Config {
    Config {
        vault_dir: Some(vault.to_path_buf()),
        vault_watch_debounce: Duration::from_millis(30),
        vault_delete_grace: Duration::from_millis(300),
        upstream_url: Some(upstream.url()),
        upstream_token: Some(TOKEN.into()),
        upstream_backoff_min: Duration::from_millis(50),
        upstream_backoff_max: Duration::from_millis(300),
        ..config(data)
    }
}

fn read(vault: &Path, rel: &str) -> Option<String> {
    std::fs::read_to_string(vault.join(rel)).ok()
}

fn write(vault: &Path, rel: &str, content: &str) {
    let p = vault.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

fn id_in(content: &str) -> Option<String> {
    match nisaba_core::parse(content).props.get("id") {
        Some(nisaba_core::PropValue::String(s)) => Some(s.clone()),
        _ => None,
    }
}

fn prop(content: &str, key: &str) -> Option<String> {
    match nisaba_core::parse(content).props.get(key) {
        Some(nisaba_core::PropValue::String(s)) => Some(s.clone()),
        _ => None,
    }
}

fn body_of(content: &str) -> String {
    nisaba_core::parse(content).body
}

fn md_names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".md"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

async fn eventually(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + SLOW;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn until(c: &mut Client, what: &str, cond: impl Fn(&Client) -> bool) {
    let deadline = Instant::now() + SLOW;
    while !cond(c) {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        c.pump_for(Duration::from_millis(25)).await;
    }
}

fn id_at(c: &Client, path: &str) -> Option<String> {
    c.entries()
        .iter()
        .find(|(_, e)| e.live_path() == Some(path))
        .map(|(id, _)| id.clone())
}

fn sql(db: &PathBuf, q: &str) -> i64 {
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.query_row(q, [], |r| r.get(0)).unwrap()
}

/// Highest seq R has handed out: grows with every update R stores.
fn r_head(net: &Net) -> i64 {
    sql(
        &db_file(net.dr.path()),
        "SELECT COALESCE((SELECT seq FROM sqlite_sequence WHERE name = 'updates'), 0)",
    )
}

/// Wait until `s` has exactly `n` docs waiting to go upstream.
async fn wait_pending(s: &RunningServer, n: usize) {
    let deadline = Instant::now() + SLOW;
    loop {
        let p = pending(s).await;
        if p == n {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "pending stayed at {p}, wanted {n}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Wait until a local edit is imported and waits to go upstream.
async fn wait_some_pending(s: &RunningServer) -> usize {
    let deadline = Instant::now() + SLOW;
    loop {
        let p = pending(s).await;
        if p > 0 {
            return p;
        }
        assert!(Instant::now() < deadline, "nothing became pending");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn status(s: &RunningServer) -> serde_json::Value {
    get_json(s.addr, "/api/upstream/status").await
}

async fn pending(s: &RunningServer) -> usize {
    s.upstream().unwrap().pending().await
}

struct Net {
    dr: tempfile::TempDir,
    da: tempfile::TempDir,
    /// B's data folder, kept until the end.
    _db: tempfile::TempDir,
    va: tempfile::TempDir,
    vb: tempfile::TempDir,
    r: RunningServer,
    a: Option<RunningServer>,
    b: RunningServer,
    pa: Proxy,
    pb: Proxy,
}

impl Net {
    async fn start() -> Net {
        Net::start_with(|_| {}).await
    }

    /// `prepare` runs on A's vault folder before A starts.
    async fn start_with(prepare: impl FnOnce(&Path)) -> Net {
        let (dr, da, db, va, vb) = (tmp(), tmp(), tmp(), tmp(), tmp());
        let r = start(config(dr.path())).await;
        let pa = Proxy::start(r.addr).await;
        let pb = Proxy::start(r.addr).await;
        prepare(va.path());
        let a = start(local_config(da.path(), va.path(), &pa)).await;
        let b = start(local_config(db.path(), vb.path(), &pb)).await;
        let net = Net {
            dr,
            da,
            _db: db,
            va,
            vb,
            r,
            a: Some(a),
            b,
            pa,
            pb,
        };
        eventually("A and B connected", || {
            net.a().upstream().unwrap().connected() && net.b.upstream().unwrap().connected()
        })
        .await;
        net
    }

    fn a(&self) -> &RunningServer {
        self.a.as_ref().unwrap()
    }

    fn va(&self) -> &Path {
        self.va.path()
    }

    fn vb(&self) -> &Path {
        self.vb.path()
    }

    async fn restart_a(&mut self) {
        self.a.take().unwrap().shutdown().await;
        self.a = Some(start(local_config(self.da.path(), self.va.path(), &self.pa)).await);
    }

    async fn flush(&self) {
        self.a().flush_vault().await;
        self.b.flush_vault().await;
    }

    async fn observer(&self) -> Client {
        let mut c = Client::new("observer", &url(&self.r));
        c.connect().await.unwrap();
        c
    }

    async fn shutdown(mut self) {
        self.a.take().unwrap().shutdown().await;
        self.b.shutdown().await;
        self.r.shutdown().await;
    }
}

/// R's update count stays the same for a while: nothing is bouncing
/// between the servers.
async fn assert_quiet(net: &Net) {
    net.flush().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = r_head(net);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    net.flush().await;
    let after = r_head(net);
    println!("R head seq over 1.5 s: {before} -> {after}");
    assert_eq!(before, after, "updates keep arriving at R: an echo loop");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_in_a_appears_in_b() {
    let net = Net::start().await;
    write(net.va(), "hello.md", "# Hello\n\nWritten on A.\n");
    eventually("hello.md on B", || {
        read(net.vb(), "hello.md").is_some_and(|s| s.contains("Written on A."))
    })
    .await;
    let on_a = read(net.va(), "hello.md").unwrap();
    let id = id_in(&on_a).unwrap();
    assert_eq!(id_in(&read(net.vb(), "hello.md").unwrap()), Some(id));

    write(
        net.va(),
        "hello.md",
        &on_a.replace("Written on A.", "Edited on A."),
    );
    eventually("edit on B", || {
        read(net.vb(), "hello.md").is_some_and(|s| s.contains("Edited on A."))
    })
    .await;
    // And back.
    let on_b = read(net.vb(), "hello.md").unwrap();
    write(net.vb(), "hello.md", &format!("{on_b}Reply from B.\n"));
    eventually("reply on A", || {
        read(net.va(), "hello.md").is_some_and(|s| s.contains("Reply from B."))
    })
    .await;

    let st = status(net.a()).await;
    println!("A upstream status: {st}");
    assert_eq!(st["connected"], true);
    assert!(st["last_seq"].as_i64().unwrap() > 0);
    // The route needs the token, and is 404 without upstream sync.
    assert_eq!(
        http(net.a().addr, "GET", "/api/upstream/status", None, None)
            .await
            .0,
        401
    );
    assert_eq!(
        http(net.r.addr, "GET", "/api/upstream/status", Some(TOKEN), None)
            .await
            .0,
        404
    );
    assert_quiet(&net).await;
    assert_eq!(pending(net.a()).await, 0);
    assert_eq!(pending(&net.b).await, 0);
    net.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn offline_edits_on_both_devices_converge() {
    let net = Net::start().await;
    let original = "---\nstatus: draft\n---\n# Plan\n\nFirst paragraph.\n\nSecond paragraph.\n\nThird paragraph.\n";
    write(net.va(), "plan.md", original);
    eventually("plan.md on B", || read(net.vb(), "plan.md").is_some()).await;
    net.flush().await;

    // Both devices go offline.
    net.pa.cut();
    net.pb.cut();
    eventually("both offline", || {
        !net.a().upstream().unwrap().connected() && !net.b.upstream().unwrap().connected()
    })
    .await;

    // A rewrites the first paragraph and sets the status; B the third
    // paragraph and the same status to something else. Each adds a file.
    let a_file = read(net.va(), "plan.md").unwrap();
    write(
        net.va(),
        "plan.md",
        &a_file
            .replace("First paragraph.", "First paragraph, edited on A.")
            .replace("status: draft", "status: review"),
    );
    let b_file = read(net.vb(), "plan.md").unwrap();
    write(
        net.vb(),
        "plan.md",
        &b_file
            .replace("Third paragraph.", "Third paragraph, edited on B.")
            .replace("status: draft", "status: done"),
    );
    write(net.va(), "from-a.md", "# Made on A offline\n");
    write(net.vb(), "from-b.md", "# Made on B offline\n");
    eventually("offline edits imported", || {
        read(net.va(), "from-a.md").is_some_and(|s| id_in(&s).is_some())
            && read(net.vb(), "from-b.md").is_some_and(|s| id_in(&s).is_some())
    })
    .await;
    net.flush().await;
    let st = status(net.a()).await;
    println!("A while offline: {st}");
    assert_eq!(st["connected"], false);
    assert!(st["pending"].as_u64().unwrap() >= 3, "{st}");
    assert!(st["last_error"].is_object(), "{st}");

    // Back online.
    net.pa.restore();
    net.pb.restore();
    let converged = |v: &Path| {
        read(v, "plan.md").is_some_and(|s| {
            s.contains("First paragraph, edited on A.")
                && s.contains("Third paragraph, edited on B.")
                && s.contains("Second paragraph.")
        }) && read(v, "from-a.md").is_some()
            && read(v, "from-b.md").is_some()
    };
    eventually("both folders converge", || {
        converged(net.va()) && converged(net.vb())
    })
    .await;
    net.flush().await;
    eventually("same file on both", || {
        read(net.va(), "plan.md") == read(net.vb(), "plan.md")
    })
    .await;
    let merged = read(net.va(), "plan.md").unwrap();
    println!("merged plan.md:\n{merged}");
    assert_eq!(
        body_of(&merged),
        "# Plan\n\nFirst paragraph, edited on A.\n\nSecond paragraph.\n\nThird paragraph, edited on B.\n"
    );

    // Both set `status`: one value wins on every device, by Loro's rule for
    // concurrent map writes, as between any two clients of one server.
    let status_a = prop(&merged, "status").unwrap();
    assert!(status_a == "review" || status_a == "done", "{status_a}");
    let id = id_in(&merged).unwrap();
    let mut obs = net.observer().await;
    until(&mut obs, "R has the merge", |c| {
        c.markdown(&id).contains("edited on B") && c.markdown(&id).contains("edited on A")
    })
    .await;
    assert_eq!(obs.markdown(&id), merged, "R, A and B agree");
    println!("status after the merge: {status_a}");

    assert_quiet(&net).await;
    assert_eq!(pending(net.a()).await, 0);
    assert_eq!(pending(&net.b).await, 0);
    net.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn same_path_created_offline_on_both_devices() {
    let net = Net::start().await;
    net.pa.cut();
    net.pb.cut();
    eventually("both offline", || {
        !net.a().upstream().unwrap().connected() && !net.b.upstream().unwrap().connected()
    })
    .await;
    write(net.va(), "untitled.md", "Written on A.\n");
    write(net.vb(), "untitled.md", "Written on B.\n");
    eventually("ids written", || {
        read(net.va(), "untitled.md").is_some_and(|s| id_in(&s).is_some())
            && read(net.vb(), "untitled.md").is_some_and(|s| id_in(&s).is_some())
    })
    .await;
    net.flush().await;
    let a_id = id_in(&read(net.va(), "untitled.md").unwrap()).unwrap();
    let b_id = id_in(&read(net.vb(), "untitled.md").unwrap()).unwrap();

    // B reaches R first and keeps the name; A's file is renamed by R.
    net.pb.restore();
    let mut obs = net.observer().await;
    until(&mut obs, "B's file on R", |c| {
        id_at(c, "untitled.md").as_deref() == Some(b_id.as_str())
    })
    .await;
    net.pa.restore();
    until(&mut obs, "A's file renamed on R", |c| {
        id_at(c, "untitled (2).md").as_deref() == Some(a_id.as_str())
    })
    .await;

    let settled = |v: &Path| {
        let names = md_names(v);
        names == ["untitled (2).md", "untitled.md"]
            && read(v, "untitled.md").is_some_and(|s| id_in(&s).as_deref() == Some(b_id.as_str()))
            && read(v, "untitled (2).md")
                .is_some_and(|s| id_in(&s).as_deref() == Some(a_id.as_str()))
    };
    eventually("both disks have both files", || {
        settled(net.va()) && settled(net.vb())
    })
    .await;
    assert_eq!(
        body_of(&read(net.va(), "untitled (2).md").unwrap()),
        "Written on A.\n"
    );
    assert_eq!(
        body_of(&read(net.va(), "untitled.md").unwrap()),
        "Written on B.\n"
    );
    assert_eq!(
        body_of(&read(net.vb(), "untitled (2).md").unwrap()),
        "Written on A.\n"
    );
    let notice = obs.doc(MANIFEST_ID).get_deep_value();
    println!(
        "A's entry on R: {:?}",
        loro::ToJson::to_json_value(&notice)["files"][&a_id]
    );

    assert_quiet(&net).await;
    obs.pump_for(Duration::from_millis(100)).await;
    // Still two live files at two paths: nobody renamed anything further.
    let live: Vec<String> = obs
        .entries()
        .values()
        .filter_map(|e| e.live_path().map(str::to_string))
        .collect();
    assert_eq!(live.len(), 2, "{live:?}");
    net.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn delete_on_a_while_b_edits_offline_brings_the_file_back() {
    let net = Net::start().await;
    write(net.va(), "x.md", "# X\n\nKeep me.\n");
    eventually("x.md on B", || read(net.vb(), "x.md").is_some()).await;
    net.flush().await;
    let id = id_in(&read(net.va(), "x.md").unwrap()).unwrap();

    net.pb.cut();
    eventually("B offline", || !net.b.upstream().unwrap().connected()).await;
    std::fs::remove_file(net.va().join("x.md")).unwrap();
    let mut obs = net.observer().await;
    until(&mut obs, "delete on R", |c| {
        c.entries().get(&id).is_some_and(|e| e.deleted)
    })
    .await;
    let b_file = read(net.vb(), "x.md").unwrap();
    write(
        net.vb(),
        "x.md",
        &b_file.replace("Keep me.", "Keep me. Edited on B."),
    );
    wait_some_pending(&net.b).await;
    net.b.flush_vault().await;

    net.pb.restore();
    until(&mut obs, "restored on R", |c| {
        c.entries().get(&id).is_some_and(|e| !e.deleted)
    })
    .await;
    eventually("x.md back on both, with B's edit", || {
        [net.va(), net.vb()]
            .iter()
            .all(|v| read(v, "x.md").is_some_and(|s| s.contains("Edited on B.")))
    })
    .await;
    assert_quiet(&net).await;
    obs.pump_for(Duration::from_millis(100)).await;
    assert!(!obs.entries()[&id].deleted);
    assert!(read(net.va(), "x.md").is_some());
    net.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_while_offline_keeps_pending_changes_and_sends_them_once() {
    let mut net = Net::start().await;
    write(net.va(), "note.md", "# Note\n\nBefore.\n");
    eventually("note.md on B", || read(net.vb(), "note.md").is_some()).await;
    net.flush().await;
    let id = id_in(&read(net.va(), "note.md").unwrap()).unwrap();
    let rows_q = format!("SELECT COUNT(*) FROM updates WHERE doc_id = '{id}'");
    let r_db = db_file(net.dr.path());
    let rows_before = sql(&r_db, &rows_q);

    net.pa.cut();
    eventually("A offline", || !net.a().upstream().unwrap().connected()).await;
    let on_a = read(net.va(), "note.md").unwrap();
    write(
        net.va(),
        "note.md",
        &on_a.replace("Before.", "Before.\n\nAfter, offline."),
    );
    wait_some_pending(net.a()).await;
    net.a().flush_vault().await;
    let waiting = pending(net.a()).await;

    // A restarts while still offline: the changes are still waiting.
    net.restart_a().await;
    assert_eq!(pending(net.a()).await, waiting);
    let st = status(net.a()).await;
    assert_eq!(st["connected"], false, "{st}");

    net.pa.restore();
    eventually("edit on B", || {
        read(net.vb(), "note.md").is_some_and(|s| s.contains("After, offline."))
    })
    .await;
    wait_pending(net.a(), 0).await;
    assert_quiet(&net).await;
    let rows_after = sql(&r_db, &rows_q);
    assert_eq!(
        rows_after - rows_before,
        1,
        "the offline edit reached R once"
    );

    // Another reconnect and another restart send nothing again.
    let head = r_head(&net);
    net.pa.cut();
    eventually("A offline", || !net.a().upstream().unwrap().connected()).await;
    net.pa.restore();
    eventually("A back", || net.a().upstream().unwrap().connected()).await;
    net.restart_a().await;
    eventually("A back", || net.a().upstream().unwrap().connected()).await;
    assert_quiet(&net).await;
    assert_eq!(r_head(&net), head);
    assert_eq!(sql(&r_db, &rows_q), rows_after);
    net.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn paused_mass_delete_on_a_is_not_sent_upstream() {
    let net = Net::start_with(|v| {
        for i in 0..30 {
            write(v, &format!("notes/n{i:02}.md"), &format!("# Note {i}\n"));
        }
    })
    .await;
    eventually("30 files on B", || {
        md_names(&net.vb().join("notes")).len() == 30
    })
    .await;
    net.flush().await;

    std::fs::remove_dir_all(net.va().join("notes")).unwrap();
    eventually("deletes paused on A", || {
        net.a().vault().unwrap().paused.lock().unwrap().files.len() == 30
    })
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    net.flush().await;
    let mut obs = net.observer().await;
    obs.pump_for(Duration::from_millis(200)).await;
    assert_eq!(obs.entries().values().filter(|e| e.deleted).count(), 0);
    assert_eq!(md_names(&net.vb().join("notes")).len(), 30);
    assert_eq!(pending(net.a()).await, 0, "nothing waits to go upstream");

    // Confirming sends them; B moves the files to its trash.
    let (code, body) = http(
        net.a().addr,
        "POST",
        "/api/vault/deletes",
        Some(TOKEN),
        Some("{\"action\": \"confirm\"}"),
    )
    .await;
    assert_eq!(code, 200, "{body}");
    eventually("B's files trashed", || {
        md_names(&net.vb().join("notes")).is_empty()
            && md_names(&net.vb().join(".trash/notes")).len() == 30
    })
    .await;
    net.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn same_id_adopted_with_different_content_on_both_devices() {
    let net = Net::start().await;
    net.pa.cut();
    net.pb.cut();
    eventually("both offline", || {
        !net.a().upstream().unwrap().connected() && !net.b.upstream().unwrap().connected()
    })
    .await;
    // The same file from git, changed differently on each machine before
    // either synced it.
    write(net.va(), "differs.md", "---\nid: g2\n---\nversion A\n");
    write(net.vb(), "differs.md", "---\nid: g2\n---\nversion B\n");
    net.flush().await;
    net.pb.restore();
    let mut obs = net.observer().await;
    until(&mut obs, "B's version on R", |c| {
        c.text("g2") == "version B\n"
    })
    .await;
    net.pa.restore();

    let settled = |v: &Path| {
        read(v, "differs.md").is_some_and(|s| body_of(&s) == "version B\n")
            && read(v, "differs (conflict).md").is_some_and(|s| body_of(&s) == "version A\n")
    };
    eventually(
        "one version keeps the id, the other is a copy, on both",
        || settled(net.va()) && settled(net.vb()),
    )
    .await;
    assert_eq!(md_names(net.va()), md_names(net.vb()));
    let st = status(net.a()).await;
    println!("A after the split: {}", st["last_error"]);
    assert_quiet(&net).await;
    net.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnect_cost_2000_docs_10_changed() {
    let (dr, da, va) = (tmp(), tmp(), tmp());
    let r = start(config(dr.path())).await;
    // 2,000 docs on R, from another device.
    let mut other = Client::new("other", &url(&r));
    for i in 0..2000 {
        let id = format!("doc{i:04}");
        other
            .create(
                &id,
                &format!("notes/{id}.md"),
                &format!("---\nid: {id}\n---\n# Note {i}\n\nSome text.\n"),
            )
            .await;
    }
    other.connect().await.unwrap();

    let pa = Proxy::start(r.addr).await;
    let t0 = Instant::now();
    let a = start(local_config(da.path(), va.path(), &pa)).await;
    let notes = va.path().join("notes");
    eventually("2,000 files on A", || md_names(&notes).len() == 2000).await;
    a.flush_vault().await;
    let first = a.upstream().unwrap().stats.traffic();
    println!(
        "FIRST SYNC: 2,000 docs to A in {:?}: {} messages and {} KB in, {} messages and {} KB out",
        t0.elapsed(),
        first.messages_in,
        first.bytes_in / 1024,
        first.messages_out,
        first.bytes_out / 1024
    );

    // A goes offline; 10 files change on A, and 10 docs on R.
    pa.cut();
    eventually("A offline", || !a.upstream().unwrap().connected()).await;
    for i in 0..10 {
        let rel = format!("notes/doc{:04}.md", i * 7);
        let s = read(va.path(), &rel).unwrap();
        write(
            va.path(),
            &rel,
            &s.replace("Some text.", "Some text, edited on A."),
        );
    }
    a.flush_vault().await;
    wait_pending(&a, 10).await;
    for i in 0..10 {
        let id = format!("doc{:04}", 1000 + i);
        other
            .edit(&id, |d| {
                d.get_text("body").insert(0, "Edited on R. ").unwrap();
            })
            .await;
    }

    let before = a.upstream().unwrap().stats.traffic();
    let t1 = Instant::now();
    pa.restore();
    wait_pending(&a, 0).await;
    eventually("R's edits on A", || {
        read(va.path(), "notes/doc1009.md").is_some_and(|s| s.contains("Edited on R."))
    })
    .await;
    let took = t1.elapsed();
    a.flush_vault().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let cost = a.upstream().unwrap().stats.traffic() - before;
    println!(
        "RECONNECT: 2,000 docs, 10 changed on A and 10 on R while offline: {} messages A->R ({} bytes), {} messages R->A ({} bytes), {took:?} until both sides had everything",
        cost.messages_out, cost.bytes_out, cost.messages_in, cost.bytes_in
    );
    other.pump_for(Duration::from_millis(300)).await;
    assert!(other.text("doc0007").contains("edited on A"));
    // hello and push out; sync and pushed in, plus the vault's write-backs
    // are not echoed: 0 live updates.
    assert!(cost.messages_out <= 3, "{cost:?}");
    assert!(cost.messages_in <= 3, "{cost:?}");
    assert!(cost.bytes_out < 20_000, "{cost:?}");
    assert!(cost.bytes_in < 20_000, "{cost:?}");
    a.shutdown().await;
    r.shutdown().await;
}
