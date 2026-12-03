//! Vault mode: a server with a real folder attached, a remote client (the
//! test client from `common`) standing in for other devices, and files
//! edited the way editors, agents and git edit them.

mod common;

use std::path::Path;
use std::time::Duration;

use common::*;
use loro::ToJson;
use nisaba_server::protocol::MANIFEST_ID;
use nisaba_server::RunningServer;

fn updates(s: &RunningServer) -> u64 {
    s.vault().unwrap().stats.updates()
}

/// GET with the token; returns status and body.
async fn http_get(s: &RunningServer, path: &str, token: Option<&str>) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut tcp = tokio::net::TcpStream::connect(s.addr).await.unwrap();
    let auth = token.map_or(String::new(), |t| format!("Authorization: Bearer {t}\r\n"));
    tcp.write_all(format!("GET {path} HTTP/1.0\r\nHost: x\r\n{auth}\r\n").as_bytes())
        .await
        .unwrap();
    let mut buf = String::new();
    tcp.read_to_string(&mut buf).await.unwrap();
    let status = buf[9..12].parse().unwrap();
    let body = buf.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (status, body)
}

#[tokio::test(flavor = "multi_thread")]
async fn startup_scan_assigns_ids_splits_copies_and_skips_broken_files() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    write(
        v,
        "with-id.md",
        "---\nid: keep01\nstatus: draft\n---\n# Kept\n",
    );
    write(
        v,
        "with-id copy.md",
        "---\nid: keep01\nstatus: draft\n---\n# Kept\n",
    );
    write(v, "no-id.md", "# Fresh note\r\n\r\nWritten on Windows.\r\n");
    write(v, "sub/deep.md", "---\ntags: [a, b]\n---\nDeep.\n");
    let broken = "---\nid: [unclosed\ntitle: x\n---\nStill here.\n";
    write(v, "broken.md", broken);
    write(v, ".obsidian/workspace.md", "not a note\n");
    write(v, "notes.txt", "not markdown\n");

    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();

    // Ids written into the files that lacked one, in the normalised layout.
    let fresh = read(v, "no-id.md").unwrap();
    let fresh_id = id_in(&fresh).expect("no-id.md got an id");
    assert_eq!(
        fresh,
        format!("---\nid: {fresh_id}\n---\n# Fresh note\n\nWritten on Windows.\n")
    );
    let deep = read(v, "sub/deep.md").unwrap();
    let deep_id = id_in(&deep).expect("sub/deep.md got an id");
    assert!(deep.contains("tags:\n  - a\n  - b\n"), "{deep}");
    // The original keeps its id, the copy gets a new one.
    assert_eq!(
        id_in(&read(v, "with-id.md").unwrap()).as_deref(),
        Some("keep01")
    );
    let copy_id = id_in(&read(v, "with-id copy.md").unwrap()).unwrap();
    assert_ne!(copy_id, "keep01");
    // The broken file is left alone, and reported.
    assert_eq!(read(v, "broken.md").unwrap(), broken);
    assert_eq!(read(v, ".obsidian/workspace.md").unwrap(), "not a note\n");
    let (code, body) = http_get(&server, "/api/vault/status", Some(TOKEN)).await;
    assert_eq!(code, 200);
    let status: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(
        status["errors"]["broken.md"]
            .as_str()
            .unwrap()
            .contains("frontmatter"),
        "{body}"
    );
    assert_eq!(http_get(&server, "/api/vault/status", None).await.0, 401);
    println!("status: {body}");

    // The docs exist on the server, at the right paths.
    assert_eq!(path_of(&remote, "keep01").as_deref(), Some("with-id.md"));
    assert_eq!(
        path_of(&remote, &copy_id).as_deref(),
        Some("with-id copy.md")
    );
    assert_eq!(path_of(&remote, &fresh_id).as_deref(), Some("no-id.md"));
    assert_eq!(path_of(&remote, &deep_id).as_deref(), Some("sub/deep.md"));
    assert_eq!(remote.entries().len(), 4);
    assert_eq!(
        remote.text(&fresh_id),
        "# Fresh note\n\nWritten on Windows.\n"
    );
    assert_eq!(remote.markdown(&deep_id), deep);

    // Fixing the frontmatter imports the file and clears the error.
    write(
        v,
        "broken.md",
        "---\nid: fixed01\ntitle: x\n---\nStill here.\n",
    );
    until(&mut remote, "fixed file imported", |c| {
        path_of(c, "fixed01").as_deref() == Some("broken.md")
    })
    .await;
    assert_eq!(remote.text("fixed01"), "Still here.\n");
    let (_, body) = http_get(&server, "/api/vault/status", Some(TOKEN)).await;
    assert!(!body.contains("broken.md"), "{body}");
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn broken_frontmatter_is_never_overwritten_and_merges_once_fixed() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    remote
        .create(
            "b1",
            "draft.md",
            "---
id: b1
status: draft
---
first
",
        )
        .await;
    eventually("draft.md written", || read(v, "draft.md").is_some()).await;
    server.flush_vault().await;

    // The user breaks the frontmatter while editing the body...
    let broken = "---
id: b1
status: [draft
---
first
local line
";
    write(v, "draft.md", broken);
    eventually("error reported", || {
        server
            .vault()
            .unwrap()
            .status
            .lock()
            .unwrap()
            .contains_key("draft.md")
    })
    .await;
    // ...and a remote edit arrives: the broken file stays as the user left it.
    remote
        .edit("b1", |d| {
            let t = d.get_text("body");
            t.insert(
                t.len_unicode(),
                "remote line
",
            )
            .unwrap();
        })
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    server.flush_vault().await;
    assert_eq!(read(v, "draft.md").unwrap(), broken);
    assert_eq!(
        remote.text("b1"),
        "first
remote line
"
    );

    // Fixed: imported, merged with the remote edit, error cleared.
    write(v, "draft.md", &broken.replace("[draft", "review"));
    until(&mut remote, "fixed file imported", |c| {
        c.text("b1").contains("local line") && c.markdown("b1").contains("status: review")
    })
    .await;
    eventually("merge written", || {
        read(v, "draft.md").is_some_and(|s| s.contains("local line") && s.contains("remote line"))
    })
    .await;
    assert!(server.vault().unwrap().status.lock().unwrap().is_empty());
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn echo_twenty_remote_edits_written_zero_updates_back() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    remote
        .create("e1", "echo.md", "---\nid: e1\n---\nstart\n")
        .await;
    eventually("echo.md written", || read(v, "echo.md").is_some()).await;
    server.flush_vault().await;
    let sent_before = updates(&server);
    let written_before = server.vault().unwrap().stats.written();
    let remote_vv = remote.doc("e1").oplog_vv();

    for i in 0..20 {
        remote
            .edit("e1", |d| {
                let t = d.get_text("body");
                t.insert(t.len_unicode(), &format!("line {i}\n")).unwrap();
            })
            .await;
        let marker = format!("line {i}\n");
        eventually("edit on disk", || {
            read(v, "echo.md").is_some_and(|s| s.contains(&marker))
        })
        .await;
    }
    // Give the watcher time to report every write, then settle.
    tokio::time::sleep(Duration::from_millis(500)).await;
    server.flush_vault().await;
    remote.pump_for(Duration::from_millis(200)).await;

    let written = server.vault().unwrap().stats.written() - written_before;
    let sent = updates(&server) - sent_before;
    println!("ECHO: bridge wrote echo.md {written} times, sent {sent} updates back");
    assert_eq!(written, 20);
    assert_eq!(sent, 0);
    // Nothing from another peer reached the remote doc.
    let after = remote.doc("e1").oplog_vv();
    assert_eq!(
        after.len(),
        remote_vv.len(),
        "a new peer edited e1: {after:?}"
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_edit_while_remote_types_keeps_both() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("browser", &url(&server));
    remote.connect().await.unwrap();
    remote
        .create(
            "m1",
            "meeting.md",
            "---\nid: m1\n---\n# Meeting notes\n\n- item one\n- item two\n",
        )
        .await;
    eventually("meeting.md written", || read(v, "meeting.md").is_some()).await;
    // The agent reads the file...
    let seen_by_agent = read(v, "meeting.md").unwrap();

    // ...the browser starts typing at the start of line 1, and the bridge
    // writes that to the file...
    let typed = "CONCURRENT-EDIT-FROM-BROWSER";
    let (first, rest) = typed.split_at(8);
    for (i, ch) in first.chars().enumerate() {
        remote
            .edit("m1", |d| {
                d.get_text("body").insert(i, &ch.to_string()).unwrap()
            })
            .await;
    }
    eventually("typing on disk", || {
        read(v, "meeting.md").is_some_and(|s| s.contains(first))
    })
    .await;

    // ...then the agent writes its version, based on what it read, while the
    // browser keeps typing.
    let agent = format!("{seen_by_agent}- agent item\n");
    write(v, "meeting.md", &agent);
    for (i, ch) in rest.chars().enumerate() {
        remote
            .edit("m1", |d| {
                d.get_text("body").insert(8 + i, &ch.to_string()).unwrap()
            })
            .await;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let want = format!("{typed}# Meeting notes\n\n- item one\n- item two\n- agent item\n");
    until(&mut remote, "both edits in the doc", |c| {
        c.text("m1") == want
    })
    .await;
    server.flush_vault().await;
    eventually("both edits on disk", || {
        read(v, "meeting.md").is_some_and(|s| body_of(&s) == want)
    })
    .await;
    let on_disk = read(v, "meeting.md").unwrap();
    println!("line 1 after the agent edit: {:?}", on_disk.lines().nth(3));
    assert_eq!(
        on_disk.lines().nth(3),
        Some("CONCURRENT-EDIT-FROM-BROWSER# Meeting notes")
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_rewrites_whole_file_with_crlf_minimal_ops() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    let mut body = String::from("# Release plan\n\n");
    for i in 1..=40 {
        body.push_str(&format!(
            "Line {i}: some text that the agent should leave alone.\n"
        ));
    }
    let md = format!("---\nid: a1\nstatus: draft\ntags:\n  - plan\n---\n{body}");
    remote.create("a1", "plan.md", &md).await;
    eventually("plan.md written", || {
        read(v, "plan.md").as_deref() == Some(md.as_str())
    })
    .await;
    server.flush_vault().await;

    // The remote device edits line 35 while offline.
    remote.disconnect().await;
    remote
        .edit("a1", |d| {
            let t = d.get_text("body");
            let at = t.to_string().find("Line 35:").unwrap();
            let at = t.to_string()[..at].chars().count();
            t.insert(at, "[remote] ").unwrap();
        })
        .await;

    // The agent rewrites the whole file, with CRLF: one changed line, one new
    // line, a changed property and a new tag.
    let rewritten = md
        .replace("status: draft", "status: review")
        .replace("  - plan\n", "  - plan\n  - q3\n")
        .replace(
            "Line 5: some text that the agent should leave alone.",
            "Line 5: rewritten by the agent.",
        )
        .replace(
            "Line 40: some text that the agent should leave alone.\n",
            "Line 40: some text that the agent should leave alone.\nLine 41: added by the agent.\n",
        )
        .replace('\n', "\r\n");
    let (ops0, sent0) = (server.vault().unwrap().stats.ops(), updates(&server));
    write(v, "plan.md", &rewritten);
    eventually("agent edit imported", || updates(&server) > sent0).await;
    server.flush_vault().await;
    let ops = server.vault().unwrap().stats.ops() - ops0;
    let sent = updates(&server) - sent0;
    let naive = md.chars().count() + rewritten.chars().count();
    println!("AGENT REWRITE: {sent} update(s), {ops} Loro ops (deleting and re-inserting the file would be about {naive})");
    // "Line 5: some text that the agent should leave alone.\n" deleted (54),
    // the new line 5 inserted (32) and line 41 inserted (29), plus status and
    // one tag: 116 ops.
    assert_eq!(sent, 1);
    assert!(ops <= 130, "{ops} ops");

    remote.connect().await.unwrap();
    until(&mut remote, "agent edit reached the remote", |c| {
        c.text("a1").contains("rewritten by the agent")
    })
    .await;
    let want_line35 = "[remote] Line 35: some text that the agent should leave alone.";
    eventually("remote edit on disk", || {
        read(v, "plan.md").is_some_and(|s| s.contains(want_line35))
    })
    .await;
    server.flush_vault().await;
    let on_disk = read(v, "plan.md").unwrap();
    assert!(!on_disk.contains('\r'), "file is LF again");
    assert_eq!(on_disk, remote.markdown("a1"));
    assert!(on_disk.contains("status: review"));
    assert!(on_disk.contains("  - q3\n"));
    assert!(on_disk.contains("Line 41: added by the agent.\n"));
    assert!(on_disk.contains(want_line35));
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_rewrites_of_one_sentence_keep_both_lines() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    let md = "---\nid: s1\n---\n## Research\n\nNotion died during filming today.\n\n## Next\n";
    remote.create("s1", "research.md", md).await;
    eventually("research.md written", || read(v, "research.md").is_some()).await;
    server.flush_vault().await;

    // Another device rewrites the sentence offline through its own file
    // bridge (or an agent), so as a line-level edit.
    remote.disconnect().await;
    remote
        .edit("s1", |d| {
            let t = d.get_text("body").to_string();
            let new = t.replace(
                "Notion died during filming today.",
                "Notion went down mid-recording, twice.",
            );
            nisaba_server::docmodel::set_body(d, &new);
        })
        .await;
    // On disk, someone else rewrites the same sentence.
    let sent0 = updates(&server);
    write(
        v,
        "research.md",
        &md.replace(
            "Notion died during filming today.",
            "Notion crashed while I was recording.",
        ),
    );
    eventually("disk rewrite imported", || updates(&server) > sent0).await;
    remote.connect().await.unwrap();
    until(&mut remote, "both rewrites merged", |c| {
        let t = c.text("s1");
        t.contains("mid-recording") && t.contains("crashed")
    })
    .await;
    let text = remote.text("s1");
    println!("merged: {text:?}");
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines.contains(&"Notion went down mid-recording, twice."),
        "{text}"
    );
    assert!(
        lines.contains(&"Notion crashed while I was recording."),
        "{text}"
    );
    assert!(!text.contains("died"));
    eventually("merge on disk", || {
        read(v, "research.md").is_some_and(|s| body_of(&s) == text)
    })
    .await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rename_and_case_only_rename_on_disk() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    remote
        .create("r1", "Note.md", "---\nid: r1\n---\nrename me\n")
        .await;
    eventually("Note.md written", || read(v, "Note.md").is_some()).await;
    server.flush_vault().await;

    std::fs::create_dir_all(v.join("sub")).unwrap();
    std::fs::rename(v.join("Note.md"), v.join("sub").join("moved.md")).unwrap();
    until(&mut remote, "rename reached the remote", |c| {
        path_of(c, "r1").as_deref() == Some("sub/moved.md")
    })
    .await;

    std::fs::rename(
        v.join("sub").join("moved.md"),
        v.join("sub").join("Moved.md"),
    )
    .unwrap();
    until(&mut remote, "case-only rename reached the remote", |c| {
        path_of(c, "r1").as_deref() == Some("sub/Moved.md")
    })
    .await;
    // Wait past the delete grace: nothing may be taken as deleted.
    tokio::time::sleep(Duration::from_millis(600)).await;
    server.flush_vault().await;
    remote.pump_for(Duration::from_millis(100)).await;
    let entries = remote.entries();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert!(!entries["r1"].deleted);
    assert_eq!(names(&v.join("sub")), vec!["Moved.md".to_string()]);
    assert_eq!(names(v), vec!["sub".to_string()]);
    assert_eq!(remote.text("r1"), "rename me\n");
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn copying_a_file_gives_the_copy_a_new_id() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    remote
        .create(
            "c1",
            "orig.md",
            "---\nid: c1\nstatus: draft\n---\ncopy me\n",
        )
        .await;
    eventually("orig.md written", || read(v, "orig.md").is_some()).await;
    server.flush_vault().await;

    std::fs::copy(v.join("orig.md"), v.join("orig copy.md")).unwrap();
    until(&mut remote, "copy reached the remote", |c| {
        id_at(c, "orig copy.md").is_some()
    })
    .await;
    let copy_id = id_at(&remote, "orig copy.md").unwrap();
    assert_ne!(copy_id, "c1");
    eventually("new id written into the copy", || {
        read(v, "orig copy.md").and_then(|s| id_in(&s)) == Some(copy_id.clone())
    })
    .await;
    assert_eq!(id_in(&read(v, "orig.md").unwrap()).as_deref(), Some("c1"));
    assert_eq!(path_of(&remote, "c1").as_deref(), Some("orig.md"));
    until(&mut remote, "copy doc", |c| c.text(&copy_id) == "copy me\n").await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn deletes_on_disk_remote_deletes_and_delete_versus_edit() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    remote
        .create("d1", "gone.md", "---\nid: d1\n---\nbye\n")
        .await;
    remote
        .create("d2", "notes/trash-me.md", "---\nid: d2\n---\ntrash\n")
        .await;
    remote
        .create("d3", "edited.md", "---\nid: d3\n---\nkeep editing\n")
        .await;
    eventually("files written", || {
        ["gone.md", "notes/trash-me.md", "edited.md"]
            .iter()
            .all(|f| read(v, f).is_some())
    })
    .await;
    server.flush_vault().await;

    // Deleted on disk: a manifest delete.
    std::fs::remove_file(v.join("gone.md")).unwrap();
    until(&mut remote, "disk delete reached the remote", |c| {
        c.entries().get("d1").is_some_and(|e| e.deleted)
    })
    .await;

    // Deleted by the remote: the file goes to .trash.
    remote.delete("d2").await;
    eventually("file moved to .trash", || {
        read(v, "notes/trash-me.md").is_none() && read(v, ".trash/notes/trash-me.md").is_some()
    })
    .await;

    // The remote edits d3 offline while the file is deleted on disk.
    remote.disconnect().await;
    remote
        .edit("d3", |d| {
            d.get_text("body").insert(0, "offline edit. ").unwrap()
        })
        .await;
    std::fs::remove_file(v.join("edited.md")).unwrap();
    let mut observer = Client::new("observer", &url(&server));
    observer.connect().await.unwrap();
    until(&mut observer, "disk delete of d3", |c| {
        c.entries().get("d3").is_some_and(|e| e.deleted)
    })
    .await;
    // Back online: the edit beats the delete, and the file comes back.
    remote.connect().await.unwrap();
    until(&mut remote, "d3 restored", |c| {
        c.entries().get("d3").is_some_and(|e| !e.deleted)
    })
    .await;
    eventually("edited.md back on disk with the edit", || {
        read(v, "edited.md").is_some_and(|s| s.contains("offline edit. keep editing"))
    })
    .await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_imports_what_changed_while_closed() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    remote
        .create("k1", "one.md", "---\nid: k1\n---\none\n")
        .await;
    remote
        .create("k2", "two.md", "---\nid: k2\n---\ntwo\n")
        .await;
    eventually("files written", || {
        read(v, "one.md").is_some() && read(v, "two.md").is_some()
    })
    .await;
    server.flush_vault().await;
    server.shutdown().await;
    remote.pump_until(|_| false).await;

    // App closed: edit two files, add one.
    write(v, "one.md", "---\nid: k1\n---\none\nedited while closed\n");
    write(v, "two.md", "---\nid: k2\nstatus: done\n---\ntwo\n");
    write(v, "three.md", "# Three\n");

    let server = start(vault_config(data.path(), v)).await;
    remote.url = url(&server);
    remote.connect().await.unwrap();
    until(&mut remote, "changes imported", |c| {
        c.text("k1") == "one\nedited while closed\n"
            && c.markdown("k2").contains("status: done")
            && id_at(c, "three.md").is_some()
    })
    .await;
    let three = id_at(&remote, "three.md").unwrap();
    assert_eq!(id_in(&read(v, "three.md").unwrap()), Some(three.clone()));
    until(&mut remote, "three.md doc", |c| {
        c.text(&three) == "# Three\n"
    })
    .await;
    assert_eq!(remote.entries().len(), 3);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn editor_save_through_temp_file_is_imported_once() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    remote
        .create("t1", "temp.md", "---\nid: t1\n---\nbefore\n")
        .await;
    eventually("temp.md written", || read(v, "temp.md").is_some()).await;
    server.flush_vault().await;
    let sent0 = updates(&server);

    // Like VS Code, vim (backupcopy=no) or Obsidian: write a temp file,
    // then rename it over the original.
    write(v, "temp.md.tmp", "---\nid: t1\n---\nafter\n");
    std::fs::rename(v.join("temp.md.tmp"), v.join("temp.md")).unwrap();
    until(&mut remote, "save imported", |c| c.text("t1") == "after\n").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    server.flush_vault().await;
    let sent = updates(&server) - sent0;
    println!("TEMP+RENAME SAVE: {sent} update(s)");
    assert_eq!(sent, 1);
    assert_eq!(names(v), vec!["temp.md".to_string()]);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reserved_windows_name_from_a_remote_device_is_written_safely() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    remote
        .create("w1", "CON.md", "---\nid: w1\n---\nconsole\n")
        .await;
    until(&mut remote, "safe name in the manifest", |c| {
        path_of(c, "w1").as_deref() == Some("CON_.md")
    })
    .await;
    eventually("CON_.md on disk", || {
        names(v) == vec!["CON_.md".to_string()]
    })
    .await;
    assert_eq!(read(v, "CON_.md").unwrap(), remote.markdown("w1"));
    let notice = remote.doc(MANIFEST_ID).get_deep_value().to_json_value()["files"]["w1"]
        ["reservedName"]["wanted"]
        .clone();
    assert_eq!(notice, "CON.md");
    server.shutdown().await;
}

/// Upstream sync (a server that is itself a client of another server) does
/// not exist yet, so the test client carries docs from one vault-mode server
/// to the other, as the second device's sync would.
#[tokio::test(flavor = "multi_thread")]
async fn two_devices_adopt_the_same_file_without_doubling_it() {
    let (data_a, vault_a, data_b, vault_b) = (tmp(), tmp(), tmp(), tmp());
    let same = "---\nid: g1\n---\n# Shared\n\nCloned from git on both machines.\n";
    write(vault_a.path(), "shared.md", same);
    write(vault_b.path(), "shared.md", same);
    write(
        vault_a.path(),
        "differs.md",
        "---\nid: g2\n---\nversion A\n",
    );
    write(
        vault_b.path(),
        "differs.md",
        "---\nid: g2\n---\nversion B\n",
    );
    let a = start(vault_config(data_a.path(), vault_a.path())).await;
    let b = start(vault_config(data_b.path(), vault_b.path())).await;

    let mut courier = Client::new("courier", &url(&a));
    courier.connect().await.unwrap();
    courier.disconnect().await;
    courier.url = url(&b);
    courier.last_seq = 0;
    courier.dirty = courier.docs.keys().cloned().collect();
    courier.connect().await.unwrap();

    let vb = vault_b.path();
    eventually("conflict copy written on B", || {
        read(vb, "differs (conflict).md").is_some()
    })
    .await;
    b.flush_vault().await;
    courier.pump_for(Duration::from_millis(200)).await;
    // Identical files made identical docs: the body is there once.
    assert_eq!(body_of(&read(vb, "shared.md").unwrap()), body_of(same));
    assert_eq!(courier.text("g1"), body_of(same));
    // Different content: B keeps its own, A's becomes a conflict copy.
    assert_eq!(body_of(&read(vb, "differs.md").unwrap()), "version B\n");
    assert_eq!(
        body_of(&read(vb, "differs (conflict).md").unwrap()),
        "version A\n"
    );
    a.shutdown().await;
    b.shutdown().await;
}

/// Antivirus scanners and indexers open files without sharing for a moment.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn write_waits_out_a_file_locked_by_another_process() {
    use std::os::windows::fs::OpenOptionsExt;
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    remote
        .create("l1", "locked.md", "---\nid: l1\n---\nbefore\n")
        .await;
    eventually("locked.md written", || read(v, "locked.md").is_some()).await;
    server.flush_vault().await;

    // No sharing at all: reads, writes and renames over it fail with a
    // sharing violation until the handle is closed.
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(v.join("locked.md"))
        .unwrap();
    remote
        .edit("l1", |d| {
            d.get_text("body").insert(0, "while locked ").unwrap()
        })
        .await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    drop(lock);
    eventually("write went through after the lock", || {
        read(v, "locked.md").is_some_and(|s| s.contains("while locked before"))
    })
    .await;
    server.flush_vault().await;
    assert_eq!(updates(&server), 0, "the retried write echoed back");
    server.shutdown().await;
}

// ---- .nisaba/ -------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn schemas_and_views_under_dot_nisaba_sync_like_notes() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    let schema =
        "---\ntype: schema\nname: topic\nversion: 1\n---\nTopics in the content pipeline.\n";
    write(v, ".nisaba/schemas/topic.md", schema);
    write(v, ".nisaba/views.json", "{\"legacy\": true}\n");
    write(v, ".nisaba/.cache/x.md", "local cache\n");
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();

    // The schema is a record: it got an id, a manifest entry and a doc.
    let on_disk = read(v, ".nisaba/schemas/topic.md").unwrap();
    let schema_id = id_in(&on_disk).expect("the schema got an id");
    assert_eq!(
        path_of(&remote, &schema_id).as_deref(),
        Some(".nisaba/schemas/topic.md")
    );
    assert!(remote.markdown(&schema_id).contains("name: topic"));
    // Everything else in .nisaba/ is left alone.
    assert_eq!(remote.entries().len(), 1, "{:?}", remote.entries());
    assert_eq!(
        read(v, ".nisaba/views.json").unwrap(),
        "{\"legacy\": true}\n"
    );
    assert_eq!(read(v, ".nisaba/.cache/x.md").unwrap(), "local cache\n");

    // Another device edits the schema and adds a saved view.
    remote
        .edit(&schema_id, |d| {
            d.get_map("props").insert("version", 2).unwrap();
        })
        .await;
    remote
        .create(
            "view01",
            ".nisaba/views/pipeline.md",
            "---\nid: view01\ntype: view\nlayout: kanban\n---\n",
        )
        .await;
    eventually("schema edit and view on disk", || {
        read(v, ".nisaba/schemas/topic.md").is_some_and(|s| s.contains("version: 2"))
            && read(v, ".nisaba/views/pipeline.md").is_some_and(|s| s.contains("layout: kanban"))
    })
    .await;

    // Edits on disk go the other way.
    let edited = read(v, ".nisaba/schemas/topic.md")
        .unwrap()
        .replace("Topics in", "All topics in");
    write(v, ".nisaba/schemas/topic.md", &edited);
    until(&mut remote, "schema edit from disk", |c| {
        c.text(&schema_id).starts_with("All topics in")
    })
    .await;

    // New non-Markdown files in .nisaba/ stay out of the workspace.
    write(
        v,
        ".nisaba/local-state.json",
        "{\"column_widths\": [1, 2]}\n",
    );
    write(v, ".nisaba/views/board.json", "{}\n");
    tokio::time::sleep(Duration::from_millis(300)).await;
    server.flush_vault().await;
    remote.pump_for(Duration::from_millis(100)).await;
    assert_eq!(remote.entries().len(), 2, "{:?}", remote.entries());
    assert!(server.vault().unwrap().status.lock().unwrap().is_empty());
    assert_eq!(
        read(v, ".nisaba/local-state.json").unwrap(),
        "{\"column_widths\": [1, 2]}\n"
    );

    // Deleting a view on disk deletes the record; the file goes to .trash.
    std::fs::remove_file(v.join(".nisaba/views/pipeline.md")).unwrap();
    until(&mut remote, "view deleted", |c| {
        c.entries().get("view01").is_some_and(|e| e.deleted)
    })
    .await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn list_property_changed_to_one_value_on_disk_stays() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    write(v, "tagged.md", "---\nid: tag01\ntags: [a]\n---\nBody.\n");
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    until(&mut remote, "tagged.md imported", |c| {
        c.markdown("tag01").contains("  - a\n")
    })
    .await;

    let edited = read(v, "tagged.md")
        .unwrap()
        .replace("tags:\n  - a\n", "tags: foo\n");
    assert!(edited.contains("tags: foo\n"), "{edited}");
    write(v, "tagged.md", &edited);
    until(&mut remote, "single value from disk", |c| {
        c.markdown("tag01").contains("tags: foo\n")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    server.flush_vault().await;
    remote.pump_for(Duration::from_millis(100)).await;
    // The server did not write the list back over the edit.
    assert_eq!(read(v, "tagged.md").unwrap(), edited);
    assert!(!remote.markdown("tag01").contains("  - a"));

    // And back to a list.
    let listed = edited.replace("tags: foo\n", "tags:\n  - b\n");
    write(v, "tagged.md", &listed);
    until(&mut remote, "list from disk", |c| {
        c.markdown("tag01").contains("tags:\n  - b\n")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    server.flush_vault().await;
    assert_eq!(read(v, "tagged.md").unwrap(), listed);
    server.shutdown().await;
}

// ---- mass-delete guard ------------------------------------------------------

fn write_notes(v: &Path, n: usize) {
    for i in 0..n {
        write(v, &format!("notes/n{i:02}.md"), &format!("# Note {i}\n"));
    }
}

fn md_files(v: &Path) -> usize {
    names(&v.join("notes"))
        .iter()
        .filter(|n| n.ends_with(".md"))
        .count()
}

async fn paused_count(s: &RunningServer) -> usize {
    get_json(s.addr, "/api/vault/status").await["paused_deletes"]["count"]
        .as_u64()
        .unwrap() as usize
}

async fn post_deletes(s: &RunningServer, action: &str) -> serde_json::Value {
    let body = format!("{{\"action\": \"{action}\"}}");
    let (code, reply) = http(
        s.addr,
        "POST",
        "/api/vault/deletes",
        Some(TOKEN),
        Some(&body),
    )
    .await;
    assert_eq!(code, 200, "{reply}");
    serde_json::from_str(&reply).unwrap()
}

fn deleted(c: &Client) -> usize {
    c.entries().values().filter(|e| e.deleted).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn emptying_the_vault_folder_pauses_the_deletes() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    write_notes(v, 30);
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    assert_eq!(remote.entries().len(), 30);
    server.flush_vault().await;

    // Someone empties the folder.
    std::fs::remove_dir_all(v.join("notes")).unwrap();
    let mut count = 0;
    for _ in 0..200 {
        count = paused_count(&server).await;
        if count == 30 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(count, 30);
    let status = get_json(server.addr, "/api/vault/status").await;
    println!("status while paused: {}", status["paused_deletes"]["since"]);
    assert_eq!(status["paused_deletes"]["files"][0], "notes/n00.md");
    // Past the delete grace: nothing was deleted in the workspace.
    tokio::time::sleep(Duration::from_millis(500)).await;
    server.flush_vault().await;
    remote.pump_for(Duration::from_millis(100)).await;
    assert_eq!(deleted(&remote), 0);

    // While paused, edits and new files keep syncing; held files stay off disk.
    let some = id_at(&remote, "notes/n05.md").unwrap();
    remote
        .edit(&some, |d| {
            d.get_text("body").insert(0, "remote edit. ").unwrap()
        })
        .await;
    write(v, "fresh.md", "# Fresh\n");
    until(&mut remote, "new file synced while paused", |c| {
        id_at(c, "fresh.md").is_some()
    })
    .await;
    server.flush_vault().await;
    assert!(
        read(v, "notes/n05.md").is_none(),
        "a held file was written back"
    );
    assert_eq!(paused_count(&server).await, 30);

    // Restore: the files come back from the docs, with the remote edit.
    let reply = post_deletes(&server, "restore").await;
    assert_eq!(reply["files"], 30);
    assert_eq!(md_files(v), 30);
    assert!(read(v, "notes/n05.md")
        .unwrap()
        .contains("remote edit. # Note 5"));
    assert_eq!(id_in(&read(v, "notes/n05.md").unwrap()), Some(some.clone()));
    assert_eq!(paused_count(&server).await, 0);
    tokio::time::sleep(Duration::from_millis(500)).await;
    server.flush_vault().await;
    remote.pump_for(Duration::from_millis(100)).await;
    assert_eq!(deleted(&remote), 0);

    // Again, and this time confirm.
    std::fs::remove_dir_all(v.join("notes")).unwrap();
    eventually("paused again", || {
        server.vault().unwrap().paused.lock().unwrap().files.len() == 30
    })
    .await;
    let reply = post_deletes(&server, "confirm").await;
    assert_eq!(reply["files"], 30);
    until(&mut remote, "deletes confirmed", |c| deleted(c) == 30).await;
    assert!(!remote.entries()[&id_at(&remote, "fresh.md").unwrap()].deleted);
    assert_eq!(paused_count(&server).await, 0);

    // Nothing left to resolve.
    assert_eq!(post_deletes(&server, "restore").await["files"], 0);
    let (code, _) = http(
        server.addr,
        "POST",
        "/api/vault/deletes",
        Some(TOKEN),
        Some("{\"action\": \"oops\"}"),
    )
    .await;
    assert_eq!(code, 400);
    let (code, _) = http(
        server.addr,
        "POST",
        "/api/vault/deletes",
        None,
        Some("{\"action\": \"confirm\"}"),
    )
    .await;
    assert_eq!(code, 401);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn files_removed_while_closed_pause_at_startup() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    write_notes(v, 30);
    let server = start(vault_config(data.path(), v)).await;
    server.flush_vault().await;
    server.shutdown().await;

    // A bad checkout while the app was closed removes 25 of 30 files.
    for i in 0..25 {
        std::fs::remove_file(v.join(format!("notes/n{i:02}.md"))).unwrap();
    }
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    assert_eq!(paused_count(&server).await, 25);
    assert_eq!(deleted(&remote), 0);
    assert_eq!(md_files(v), 5, "held files must not be written back");

    // Still held after another restart.
    server.shutdown().await;
    let server = start(vault_config(data.path(), v)).await;
    remote.url = url(&server);
    remote.connect().await.unwrap();
    assert_eq!(paused_count(&server).await, 25);
    assert_eq!(deleted(&remote), 0);

    assert_eq!(post_deletes(&server, "confirm").await["files"], 25);
    until(&mut remote, "deletes confirmed", |c| deleted(c) == 25).await;
    assert_eq!(md_files(v), 5);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_small_delete_goes_through() {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    write_notes(v, 10);
    let server = start(vault_config(data.path(), v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    server.flush_vault().await;
    for i in 0..3 {
        std::fs::remove_file(v.join(format!("notes/n{i:02}.md"))).unwrap();
    }
    until(&mut remote, "three deletes", |c| deleted(c) == 3).await;
    assert_eq!(paused_count(&server).await, 0);
    server.shutdown().await;
}

// ---- non-atomic writers -------------------------------------------------------

/// An editor or agent that writes in place truncates the file first, then
/// writes it. A read in between sees an empty file or the first part of it.
/// The agent here read the file before the browser typed at the top, so its
/// write does not have the typing; the merge must keep both.
///
/// With `settle` set, the bridge must put the half-written read off and
/// import only the full file. With `settle` zero it imports the half-written
/// read, and the full file that follows must bring back what it removed.
async fn partial_read_then_full_write(
    settle: Duration,
    partial: impl Fn(&str) -> String,
    keeps_typing: bool,
) {
    let (data, vault) = (tmp(), tmp());
    let v = vault.path();
    let cfg = nisaba_server::Config {
        vault_settle: settle,
        ..vault_config(data.path(), v)
    };
    let server = start(cfg).await;
    let mut remote = Client::new("browser", &url(&server));
    remote.connect().await.unwrap();
    let md = "---\nid: p1\ntype: note\n---\n# Meeting notes\n\nLine one.\nLine two.\nLine three.\n";
    remote.create("p1", "note.md", md).await;
    eventually("note.md written", || {
        read(v, "note.md").as_deref() == Some(md)
    })
    .await;
    server.flush_vault().await;

    // The agent reads the file; the browser types at the top meanwhile.
    let agent_read = read(v, "note.md").unwrap();
    remote.type_at("p1", 0, "TYPED ").await;
    eventually("typing on disk", || {
        read(v, "note.md").is_some_and(|s| s.contains("TYPED "))
    })
    .await;
    server.flush_vault().await;

    // The agent writes its version; the bridge reads it half-written.
    let full = format!(
        "{}Agent line.\n",
        agent_read.replace("Line two.", "Line two, edited.")
    )
    .replace('\n', "\r\n");
    let stats = &server.vault().unwrap().stats;
    let status = &server.vault().unwrap().status;
    let seen = || {
        stats.put_off()
            + stats.imports.load(std::sync::atomic::Ordering::Relaxed)
            + status.lock().unwrap().len() as u64
    };
    let (seen0, put_off0) = (seen(), stats.put_off());
    write(v, "note.md", &partial(&full));
    eventually("the bridge read the half-written file", || seen() > seen0).await;
    if settle.is_zero() {
        // Imported; let the bridge write it back, as it would, and wait for
        // that write to land so it cannot overwrite the agent's full write
        // below (that race is the documented limit when nothing waits).
        server.flush_vault().await;
        eventually("the bridge wrote the imported read back", || {
            read(v, "note.md").is_some_and(|s| s.starts_with("---\nid: p1\n"))
        })
        .await;
        server.flush_vault().await;
    } else {
        // Put off. No flush here: a flush waits until the file settles.
        assert!(
            stats.put_off() > put_off0,
            "the half-written read was imported"
        );
    }
    write(v, "note.md", &full);
    server.flush_vault().await;

    until(&mut remote, "the agent's edit", |c| {
        c.text("p1").contains("Agent line.")
    })
    .await;
    let body = "# Meeting notes\n\nLine one.\nLine two, edited.\nLine three.\nAgent line.\n";
    let want = if keeps_typing {
        format!("TYPED {body}")
    } else {
        body.to_string()
    };
    assert_eq!(remote.text("p1"), want);
    converge(
        &mut [&mut remote],
        &[Endpoint {
            name: "server".into(),
            url: url(&server),
            server: Some(&server),
            vault: Some(v.to_path_buf()),
            markdown: None,
        }],
    )
    .await;
    server.shutdown().await;
}

fn empty(_: &str) -> String {
    String::new()
}

fn cut_mid_line(full: &str) -> String {
    full[..full.find("Line one").unwrap() + 4].to_string()
}

fn cut_in_frontmatter(full: &str) -> String {
    full[..full.find("type:").unwrap()].to_string()
}

const SETTLE: Duration = Duration::from_millis(500);

#[tokio::test(flavor = "multi_thread")]
async fn empty_read_of_a_file_being_written_is_put_off() {
    partial_read_then_full_write(SETTLE, empty, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn half_written_read_is_put_off() {
    partial_read_then_full_write(SETTLE, cut_mid_line, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn read_cut_in_the_frontmatter_is_put_off() {
    partial_read_then_full_write(SETTLE, cut_in_frontmatter, true).await;
}

/// The writer paused longer than the settle time, so the bridge imported the
/// half-written file. The full file brings every line back.
#[tokio::test(flavor = "multi_thread")]
async fn half_written_read_that_was_imported_is_repaired_by_the_full_file() {
    partial_read_then_full_write(Duration::ZERO, cut_mid_line, true).await;
}

/// Same, with the file read empty. The full file is all there; the typing
/// the agent never saw is lost, since the empty read removed it.
#[tokio::test(flavor = "multi_thread")]
async fn empty_read_that_was_imported_is_repaired_by_the_full_file() {
    partial_read_then_full_write(Duration::ZERO, empty, false).await;
}

/// An unplugged drive: the vault folder disappears while the server runs.
/// Nothing may be deleted, and nothing written to recreate the folder; once
/// it is back, edits made meanwhile are written and watching resumes.
#[tokio::test(flavor = "multi_thread")]
async fn vault_folder_that_disappears_deletes_nothing_and_resumes() {
    let (data, parent) = (tmp(), tmp());
    let v = parent.path().join("vault");
    let away = parent.path().join("unplugged");
    for i in 0..3 {
        write(&v, &format!("n{i}.md"), &format!("# Note {i}\n"));
    }
    let server = start(vault_config(data.path(), &v)).await;
    let mut remote = Client::new("remote", &url(&server));
    remote.connect().await.unwrap();
    until(&mut remote, "three notes", |c| c.entries().len() == 3).await;
    let id0 = file_id(&v, "n0.md").unwrap();

    std::fs::rename(&v, &away).expect("rename the vault folder away");
    let vault = server.vault().unwrap();
    eventually("the bridge notices the folder is gone", || {
        vault.is_missing()
    })
    .await;
    assert_eq!(
        get_json(server.addr, "/api/vault/status").await["missing"],
        true
    );
    // Edits from another device while the folder is gone.
    remote.append(&id0, "Written while unplugged.\n").await;
    remote.pump_for(Duration::from_millis(1500)).await;
    server.flush_vault().await;
    assert!(!v.exists(), "the folder was not recreated");
    assert!(
        remote.entries().values().all(|e| !e.deleted),
        "no note was deleted: {:?}",
        remote.entries()
    );

    std::fs::rename(&away, &v).expect("plug the folder back in");
    eventually("the bridge notices the folder is back", || {
        !vault.is_missing()
    })
    .await;
    eventually("the edit made meanwhile is written", || {
        read(&v, "n0.md").is_some_and(|t| t.contains("Written while unplugged."))
    })
    .await;
    // Watching again: an edit on disk reaches the other device.
    append(&v, "n1.md", "Edited after the drive came back.\n");
    let id1 = file_id(&v, "n1.md").unwrap();
    until(&mut remote, "the disk edit after the return", |c| {
        c.text(&id1).contains("Edited after the drive came back.")
    })
    .await;
    assert_eq!(remote.entries().values().filter(|e| e.deleted).count(), 0);
    server.shutdown().await;
}
