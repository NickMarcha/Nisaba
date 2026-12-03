//! The MCP endpoint for agents: tokens and their scopes, the JSON-RPC
//! methods, each tool, and that an agent's writes are ordinary edits that
//! reach other clients, the vault folder and the history.

mod common;

use std::net::SocketAddr;

use common::*;
use loro::{ToJson, ID};
use nisaba_server::protocol::MANIFEST_ID;
use serde_json::{json, Value};

/// One JSON-RPC request to `/mcp`. Returns the HTTP status and the body as
/// JSON (Null when there is none).
async fn rpc(addr: SocketAddr, token: Option<&str>, msg: Value) -> (u16, Value) {
    let (status, body) = http(addr, "POST", "/mcp", token, Some(&msg.to_string())).await;
    let v = serde_json::from_str(&body).unwrap_or(Value::Null);
    (status, v)
}

/// Call a tool and return its result (`content`, `structuredContent`, `isError`).
async fn call(addr: SocketAddr, token: &str, tool: &str, args: Value) -> Value {
    let (status, v) = rpc(
        addr,
        Some(token),
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": tool, "arguments": args}}),
    )
    .await;
    assert_eq!(status, 200, "{tool}: {v}");
    assert!(v.get("error").is_none(), "{tool}: {v}");
    v["result"].clone()
}

/// A tool call that must succeed; returns its structured result.
async fn ok(addr: SocketAddr, token: &str, tool: &str, args: Value) -> Value {
    let r = call(addr, token, tool, args).await;
    assert_eq!(
        r["isError"], false,
        "{tool} failed: {}",
        r["content"][0]["text"]
    );
    r["structuredContent"].clone()
}

/// A tool call that must fail; returns its message.
async fn fails(addr: SocketAddr, token: &str, tool: &str, args: Value) -> String {
    let r = call(addr, token, tool, args).await;
    assert_eq!(r["isError"], true, "{tool} should fail: {r}");
    r["content"][0]["text"].as_str().unwrap().to_string()
}

/// Create an agent token with the main token. Returns (id, token).
async fn new_token(
    addr: SocketAddr,
    name: &str,
    access: &str,
    folder: Option<&str>,
) -> (String, String) {
    let body = json!({"name": name, "access": access, "folder": folder}).to_string();
    let (status, body) = http(addr, "POST", "/api/agent-tokens", Some(TOKEN), Some(&body)).await;
    assert_eq!(status, 201, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    (
        v["id"].as_str().unwrap().to_string(),
        v["token"].as_str().unwrap().to_string(),
    )
}

fn paths(v: &Value, key: &str) -> Vec<String> {
    v[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["path"].as_str().unwrap().to_string())
        .collect()
}

/// Notes made by a client, so the replica has something to read.
async fn seed(c: &mut Client) {
    c.create(
        "n1",
        "projects/Plan.md",
        "---\nid: n1\ntype: topic\nstatus: open\npriority: 3\n---\n# The plan\n\nShip the agent endpoint. See [[Notes]].\n",
    )
    .await;
    c.create(
        "n2",
        "projects/Notes.md",
        "---\nid: n2\ntype: topic\nstatus: done\npriority: 1\n---\n# Notes\n\nline one\nline two\nline three\n",
    )
    .await;
    c.create(
        "n3",
        "private/Diary.md",
        "---\nid: n3\ntype: diary\n---\n# Diary\n\nThe plan is secret.\n",
    )
    .await;
    c.create(
        "v1",
        ".nisaba/views/Topics.md",
        "---\nid: v1\nnisaba_view: 1\ntype: view\nfilter: type == topic\n---\n",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tokens_open_mcp_only_and_can_be_revoked() {
    let s = TestServer::single().await;
    let addr = s.server().addr;
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});

    let (status, _) = rpc(addr, None, init.clone()).await;
    assert_eq!(status, 401, "no token");
    let (status, _) = rpc(addr, Some("nope"), init.clone()).await;
    assert_eq!(status, 401, "wrong token");
    let (status, v) = rpc(addr, Some(TOKEN), init.clone()).await;
    assert_eq!(
        (status, &v["result"]),
        (200, &json!({})),
        "the main token works on /mcp"
    );

    let (id, agent) = new_token(addr, "Claude", "read", None).await;
    assert_eq!(agent.len(), 64);
    let (status, _) = rpc(addr, Some(&agent), init.clone()).await;
    assert_eq!(status, 200);

    // Nowhere but /mcp.
    assert_eq!(
        open_socket(&s.url(), Some(&agent)).await.err(),
        Some(401),
        "/sync refuses an agent token"
    );
    for path in [
        "/api/agent-tokens",
        "/api/upstream/status",
        "/api/vault/status",
    ] {
        let (status, _) = http(addr, "GET", path, Some(&agent), None).await;
        assert_eq!(status, 401, "{path} refuses an agent token");
    }
    let (status, _) = http(
        addr,
        "POST",
        "/api/agent-tokens",
        Some(&agent),
        Some("{\"name\":\"x\",\"access\":\"write\"}"),
    )
    .await;
    assert_eq!(status, 401, "an agent cannot make itself a token");
    let (status, _) = http(addr, "GET", "/api/agent-tokens", None, None).await;
    assert_eq!(status, 401);

    // The list never holds the token or its hash.
    let (status, body) = http(addr, "GET", "/api/agent-tokens", Some(TOKEN), None).await;
    assert_eq!(status, 200);
    assert!(!body.contains(&agent) && !body.contains("hash"), "{body}");
    let list: Value = serde_json::from_str(&body).unwrap();
    let row = &list["tokens"][0];
    assert_eq!(
        (row["name"].as_str(), row["access"].as_str()),
        (Some("Claude"), Some("read"))
    );
    assert!(row["last_used_at"].is_i64(), "use is recorded: {row}");
    // Only the hash is stored.
    let stored: String = rusqlite::Connection::open(s.db())
        .unwrap()
        .query_row("SELECT hash FROM agent_tokens", [], |r| r.get(0))
        .unwrap();
    assert_ne!(stored, agent);

    // Bad requests.
    for body in [
        json!({"name": "", "access": "read"}),
        json!({"name": "x", "access": "admin"}),
        json!({"name": "x", "access": "read", "folder": "../up"}),
    ] {
        let (status, _) = http(
            addr,
            "POST",
            "/api/agent-tokens",
            Some(TOKEN),
            Some(&body.to_string()),
        )
        .await;
        assert_eq!(status, 400, "{body}");
    }

    let (status, _) = http(
        addr,
        "DELETE",
        &format!("/api/agent-tokens/{id}"),
        Some(TOKEN),
        None,
    )
    .await;
    assert_eq!(status, 204);
    let (status, _) = rpc(addr, Some(&agent), init).await;
    assert_eq!(status, 401, "a revoked token stops working at once");
    let (status, _) = http(
        addr,
        "DELETE",
        &format!("/api/agent-tokens/{id}"),
        Some(TOKEN),
        None,
    )
    .await;
    assert_eq!(status, 404);
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn initialize_and_the_tool_list() {
    let s = TestServer::single().await;
    let addr = s.server().addr;
    let (_, reader) = new_token(addr, "reader", "read", Some("projects")).await;

    let (status, v) = rpc(
        addr,
        Some(TOKEN),
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(v["id"], 1);
    assert_eq!(
        v["result"]["protocolVersion"], "2025-03-26",
        "a known version is echoed"
    );
    assert_eq!(v["result"]["serverInfo"]["name"], "nisaba");
    assert!(v["result"]["capabilities"]["tools"].is_object());
    let (_, v) = rpc(
        addr,
        Some(&reader),
        json!({"jsonrpc": "2.0", "id": "a", "method": "initialize", "params": {"protocolVersion": "1999-01-01"}}),
    )
    .await;
    assert_eq!(v["result"]["protocolVersion"], "2025-06-18");
    let text = v["result"]["instructions"].as_str().unwrap();
    assert!(text.contains("read notes under projects/ only"), "{text}");

    let (status, v) = rpc(
        addr,
        Some(TOKEN),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await;
    assert_eq!((status, v), (202, Value::Null));

    let names = |v: &Value| -> Vec<String> {
        v["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    };
    let (_, v) = rpc(
        addr,
        Some(TOKEN),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    )
    .await;
    let all = names(&v);
    for t in [
        "list_notes",
        "read_note",
        "search",
        "query_notes",
        "backlinks",
        "create_note",
        "update_note",
        "edit_note",
        "set_properties",
        "move_note",
        "delete_note",
    ] {
        assert!(all.contains(&t.to_string()), "{t} in {all:?}");
    }
    for tool in v["result"]["tools"].as_array().unwrap() {
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
        assert!(tool["description"].as_str().unwrap().len() > 20);
    }
    let (_, v) = rpc(
        addr,
        Some(&reader),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
    )
    .await;
    let read_only = names(&v);
    assert!(read_only.contains(&"search".to_string()));
    assert!(
        !read_only.contains(&"create_note".to_string()),
        "{read_only:?}"
    );

    let (_, v) = rpc(
        addr,
        Some(TOKEN),
        json!({"jsonrpc": "2.0", "id": 4, "method": "resources/list"}),
    )
    .await;
    assert_eq!(v["error"]["code"], -32601);
    let (_, v) = rpc(
        addr,
        Some(TOKEN),
        json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "rm_rf"}}),
    )
    .await;
    assert_eq!(v["error"]["code"], -32602);
    let (status, body) = http(addr, "POST", "/mcp", Some(TOKEN), Some("{not json")).await;
    assert_eq!(status, 400, "{body}");
    let (status, _) = http(addr, "GET", "/mcp", Some(TOKEN), None).await;
    assert_eq!(status, 405, "no event stream");
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_tool_works_and_writes_reach_other_clients() {
    let s = TestServer::single().await;
    let addr = s.server().addr;
    let mut c = s.client("ana");
    c.connect().await.unwrap();
    seed(&mut c).await;

    // Reads.
    let v = ok(addr, TOKEN, "list_notes", json!({})).await;
    assert_eq!(
        paths(&v, "notes"),
        ["private/Diary.md", "projects/Notes.md", "projects/Plan.md"],
        "views in .nisaba/ are left out"
    );
    assert_eq!(v["notes"][2]["title"], "The plan");
    let v = ok(addr, TOKEN, "list_notes", json!({"folder": ".nisaba"})).await;
    assert_eq!(paths(&v, "notes"), [".nisaba/views/Topics.md"]);
    let v = ok(addr, TOKEN, "list_notes", json!({"limit": 1})).await;
    assert_eq!(
        (v["total"].as_u64(), v["truncated"].as_bool()),
        (Some(3), Some(true))
    );

    let v = ok(addr, TOKEN, "read_note", json!({"path": "projects/Plan"})).await;
    assert_eq!(v["id"], "n1");
    assert_eq!(v["content"], c.markdown("n1"));
    let r = call(addr, TOKEN, "read_note", json!({"id": "n2"})).await;
    let text = r["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("path: projects/Notes.md\nid: n2\n\n---\n"),
        "{text}"
    );
    fails(addr, TOKEN, "read_note", json!({"path": "nowhere.md"})).await;

    let v = ok(addr, TOKEN, "search", json!({"query": "plan"})).await;
    assert_eq!(paths(&v, "results")[0], "projects/Plan.md");
    assert!(v["results"][0]["snippet"].as_str().unwrap().contains("**"));
    assert_eq!(
        paths(&v, "results").len(),
        2,
        "the diary mentions the plan too"
    );
    fails(addr, TOKEN, "search", json!({"query": "  "})).await;

    let v = ok(
        addr,
        TOKEN,
        "query_notes",
        json!({"filter": "type == topic and status != done"}),
    )
    .await;
    assert_eq!(paths(&v, "notes"), ["projects/Plan.md"]);
    assert_eq!(v["notes"][0]["properties"]["priority"], 3);
    let v = ok(
        addr,
        TOKEN,
        "query_notes",
        json!({"filter": {"any": ["type == diary", "priority >= 3"]}, "sort": "file.name desc"}),
    )
    .await;
    assert_eq!(paths(&v, "notes"), ["projects/Plan.md", "private/Diary.md"]);
    let msg = fails(addr, TOKEN, "query_notes", json!({"filter": "status"})).await;
    assert!(msg.contains("operator"), "{msg}");

    let v = ok(
        addr,
        TOKEN,
        "backlinks",
        json!({"path": "projects/Notes.md"}),
    )
    .await;
    assert_eq!(paths(&v, "backlinks"), ["projects/Plan.md"]);

    // Writes, each seen by the client.
    let v = ok(
        addr,
        TOKEN,
        "create_note",
        json!({"path": "projects/New", "content": "---\nid: fake\nstatus: draft\n---\n# New\n\nFrom an agent.\n"}),
    )
    .await;
    let new = v["id"].as_str().unwrap().to_string();
    assert_ne!(new, "fake", "the note gets its own id");
    assert_eq!(v["path"], "projects/New.md");
    until(&mut c, "the new note", |c| {
        c.markdown(&new).contains("From an agent.")
    })
    .await;
    assert_eq!(
        c.markdown(&new),
        format!("---\nid: {new}\nstatus: draft\n---\n# New\n\nFrom an agent.\n")
    );
    assert_eq!(path_of(&c, &new).as_deref(), Some("projects/New.md"));
    let msg = fails(
        addr,
        TOKEN,
        "create_note",
        json!({"path": "projects/new.md"}),
    )
    .await;
    assert!(msg.contains("already exists"), "{msg}");
    fails(addr, TOKEN, "create_note", json!({"path": "../out.md"})).await;
    fails(
        addr,
        TOKEN,
        "create_note",
        json!({"path": "x.md", "content": "---\na: [\n---\n"}),
    )
    .await;

    // A read right after a write sees it.
    let v = ok(addr, TOKEN, "search", json!({"query": "from agent"})).await;
    assert_eq!(paths(&v, "results"), ["projects/New.md"]);

    ok(
        addr,
        TOKEN,
        "update_note",
        json!({"path": "projects/New.md", "content": "---\nstatus: review\n---\n# New\n\nRewritten.\n"}),
    )
    .await;
    until(&mut c, "the update", |c| {
        c.text(&new).contains("Rewritten.")
    })
    .await;
    assert_eq!(
        c.markdown(&new),
        format!("---\nid: {new}\nstatus: review\n---\n# New\n\nRewritten.\n"),
        "the id is kept although the content left it out"
    );
    let msg = fails(
        addr,
        TOKEN,
        "update_note",
        json!({"id": new, "content": "---\nid: other\n---\nx\n"}),
    )
    .await;
    assert!(msg.contains("id"), "{msg}");

    ok(
        addr,
        TOKEN,
        "edit_note",
        json!({"id": "n2", "old_text": "line two", "new_text": "line 2"}),
    )
    .await;
    until(&mut c, "the edit", |c| c.text("n2").contains("line 2")).await;
    let msg = fails(
        addr,
        TOKEN,
        "edit_note",
        json!({"id": "n2", "old_text": "line", "new_text": "x"}),
    )
    .await;
    assert!(msg.contains("occurs 3 times"), "{msg}");
    let msg = fails(
        addr,
        TOKEN,
        "edit_note",
        json!({"id": "n2", "old_text": "missing", "new_text": "x"}),
    )
    .await;
    assert!(msg.contains("not found"), "{msg}");

    ok(
        addr,
        TOKEN,
        "set_properties",
        json!({"id": "n1", "set": {"status": "done", "tags": ["ai", "tooling"], "due": "2026-12-10"}, "remove": ["priority"]}),
    )
    .await;
    until(&mut c, "the properties", |c| {
        c.list("n1", "tags") == ["ai", "tooling"]
    })
    .await;
    assert!(
        c.markdown("n1").starts_with("---\nid: n1\ntype: topic\nstatus: done\ntags:\n  - ai\n  - tooling\ndue: 2026-12-10\n---\n"),
        "{}",
        c.markdown("n1")
    );
    fails(
        addr,
        TOKEN,
        "set_properties",
        json!({"id": "n1", "set": {"id": "x"}}),
    )
    .await;
    fails(
        addr,
        TOKEN,
        "set_properties",
        json!({"id": "n1", "set": {"a": {"b": 1}}}),
    )
    .await;
    let v = ok(addr, TOKEN, "query_notes", json!({"filter": "tags == ai"})).await;
    assert_eq!(paths(&v, "notes"), ["projects/Plan.md"]);

    let v = ok(
        addr,
        TOKEN,
        "move_note",
        json!({"id": "n2", "new_path": "archive/Notes.md"}),
    )
    .await;
    assert_eq!(v["path"], "archive/Notes.md");
    until(&mut c, "the move", |c| {
        path_of(c, "n2").as_deref() == Some("archive/Notes.md")
    })
    .await;
    let msg = fails(
        addr,
        TOKEN,
        "move_note",
        json!({"id": "n2", "new_path": "projects/plan.md"}),
    )
    .await;
    assert!(msg.contains("already exists"), "{msg}");

    ok(
        addr,
        TOKEN,
        "delete_note",
        json!({"path": "archive/Notes.md"}),
    )
    .await;
    until(&mut c, "the delete", |c| path_of(c, "n2").is_none()).await;
    assert!(c.entries()["n2"].deleted);
    fails(addr, TOKEN, "read_note", json!({"id": "n2"})).await;
    let v = ok(addr, TOKEN, "list_notes", json!({})).await;
    assert!(!paths(&v, "notes").contains(&"archive/Notes.md".to_string()));

    // The Markdown copy has the agent's note.
    s.flush().await;
    let file = std::fs::read_to_string(s.md_root().join("projects/New.md")).unwrap();
    assert!(file.contains("Rewritten."), "{file}");
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn folder_and_read_limits_hold_for_every_tool() {
    let s = TestServer::single().await;
    let addr = s.server().addr;
    let mut c = s.client("ana");
    c.connect().await.unwrap();
    seed(&mut c).await;
    let (_, writer) = new_token(addr, "projects bot", "write", Some("projects/")).await;
    let (_, reader) = new_token(addr, "reader", "read", None).await;
    let (_, views) = new_token(addr, "views bot", "write", Some(".nisaba")).await;

    let v = ok(addr, &writer, "list_notes", json!({})).await;
    assert_eq!(
        paths(&v, "notes"),
        ["projects/Notes.md", "projects/Plan.md"]
    );
    let v = ok(addr, &writer, "list_notes", json!({"folder": "private"})).await;
    assert!(paths(&v, "notes").is_empty());
    let v = ok(addr, &writer, "search", json!({"query": "plan"})).await;
    assert_eq!(
        paths(&v, "results"),
        ["projects/Plan.md"],
        "the diary is outside the folder"
    );
    let v = ok(addr, &writer, "query_notes", json!({})).await;
    assert_eq!(
        paths(&v, "notes"),
        ["projects/Notes.md", "projects/Plan.md"]
    );
    let msg = fails(
        addr,
        &writer,
        "read_note",
        json!({"path": "private/Diary.md"}),
    )
    .await;
    assert!(
        msg.starts_with("No note"),
        "outside looks like nothing: {msg}"
    );
    fails(addr, &writer, "read_note", json!({"id": "n3"})).await;
    fails(
        addr,
        &writer,
        "read_note",
        json!({"path": ".nisaba/views/Topics.md"}),
    )
    .await;
    fails(
        addr,
        &writer,
        "edit_note",
        json!({"id": "n3", "old_text": "secret", "new_text": "public"}),
    )
    .await;
    let msg = fails(
        addr,
        &writer,
        "create_note",
        json!({"path": "private/Note.md"}),
    )
    .await;
    assert!(msg.contains("only change notes under projects/"), "{msg}");
    fails(
        addr,
        &writer,
        "create_note",
        json!({"path": ".nisaba/views/Mine.md"}),
    )
    .await;
    fails(
        addr,
        &writer,
        "move_note",
        json!({"id": "n1", "new_path": "private/Plan.md"}),
    )
    .await;
    ok(
        addr,
        &writer,
        "create_note",
        json!({"path": "projects/Inside.md", "content": "inside\n"}),
    )
    .await;
    ok(
        addr,
        &writer,
        "edit_note",
        json!({"id": "n1", "old_text": "Ship", "new_text": "Shipped"}),
    )
    .await;

    // A read-only token reads everything and changes nothing.
    let v = ok(addr, &reader, "read_note", json!({"id": "n3"})).await;
    assert!(v["content"].as_str().unwrap().contains("secret"));
    for (tool, args) in [
        ("create_note", json!({"path": "x.md"})),
        ("update_note", json!({"id": "n1", "content": "x"})),
        (
            "edit_note",
            json!({"id": "n1", "old_text": "plan", "new_text": "x"}),
        ),
        ("set_properties", json!({"id": "n1", "set": {"a": 1}})),
        ("move_note", json!({"id": "n1", "new_path": "y.md"})),
        ("delete_note", json!({"id": "n1"})),
    ] {
        let msg = fails(addr, &reader, tool, args).await;
        assert!(msg.contains("only read"), "{tool}: {msg}");
    }

    // A token for .nisaba/ sees and changes views and nothing else.
    let v = ok(addr, &views, "list_notes", json!({})).await;
    assert_eq!(paths(&v, "notes"), [".nisaba/views/Topics.md"]);
    ok(
        addr,
        &views,
        "set_properties",
        json!({"path": ".nisaba/views/Topics.md", "set": {"name": "Topics"}}),
    )
    .await;
    fails(addr, &views, "read_note", json!({"id": "n1"})).await;

    c.pump_for(std::time::Duration::from_millis(200)).await;
    assert!(c.text("n3").contains("secret"), "the diary is unchanged");
    assert!(c.text("n1").contains("Shipped"));
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_edit_merges_with_a_concurrent_edit_and_is_attributed() {
    let s = TestServer::vault().await;
    let addr = s.server().addr;
    let (_, token) = new_token(addr, "Claude", "write", None).await;
    let mut c = s.client("ana");
    c.connect().await.unwrap();
    c.create(
        "n1",
        "Lines.md",
        "---\nid: n1\n---\none\ntwo\nthree\nfour\n",
    )
    .await;
    s.flush().await;
    // The replica starts and has the note.
    ok(addr, &token, "read_note", json!({"id": "n1"})).await;

    // Ana changes the first line offline while the agent changes the third.
    c.disconnect().await;
    c.edit("n1", |d| {
        let t = d.get_text("body");
        t.splice(0, 3, "ONE by Ana").unwrap();
    })
    .await;
    ok(
        addr,
        &token,
        "edit_note",
        json!({"id": "n1", "old_text": "three", "new_text": "THREE by the agent"}),
    )
    .await;
    c.connect().await.unwrap();
    let both = "ONE by Ana\ntwo\nTHREE by the agent\nfour\n";
    until(&mut c, "both edits", |c| c.text("n1") == both).await;
    let v = ok(addr, &token, "read_note", json!({"id": "n1"})).await;
    assert_eq!(
        v["content"],
        format!("---\nid: n1\n---\n{both}"),
        "the replica has Ana's edit too"
    );

    // The file in the vault has both.
    s.flush().await;
    let file = std::fs::read_to_string(s.dir().join("Lines.md")).unwrap();
    assert_eq!(file, format!("---\nid: n1\n---\n{both}"));

    // A note the agent creates is written to the vault folder.
    ok(
        addr,
        &token,
        "create_note",
        json!({"path": "agent/Made.md", "content": "# Made by an agent\n"}),
    )
    .await;
    s.flush().await;
    let made = std::fs::read_to_string(s.dir().join("agent").join("Made.md")).unwrap();
    assert!(made.contains("# Made by an agent"), "{made}");

    // History: the agent's peer is in the manifest's `peers` map, and its
    // change carries a commit message.
    until(&mut c, "the peer entry", |c| {
        c.docs.get(MANIFEST_ID).is_some_and(|m| {
            m.get_map("peers")
                .get_deep_value()
                .to_json_value()
                .as_object()
                .is_some_and(|p| !p.is_empty())
        })
    })
    .await;
    let peers = c.docs[MANIFEST_ID]
        .get_map("peers")
        .get_deep_value()
        .to_json_value();
    let (peer, info) = peers.as_object().unwrap().iter().next().unwrap();
    assert_eq!(info["name"], "Claude");
    assert_eq!(info["client"], "agent");
    assert_eq!(info["device"], "MCP");
    assert!(info["since"].as_i64().unwrap() > 1_700_000_000_000);
    let peer: u64 = peer.parse().unwrap();
    let doc = &c.docs["n1"];
    let n = doc
        .oplog_vv()
        .get(&peer)
        .copied()
        .expect("the agent's ops are in the doc");
    let change = doc.get_change(ID::new(peer, n - 1)).unwrap();
    assert_eq!(change.message(), "mcp: edit_note");
    assert!(change.timestamp > 1_700_000_000, "the change has a time");
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_keeps_the_desktop_host_and_origin_checks() {
    let data = tmp();
    let cfg = nisaba_server::Config {
        loopback_only: true,
        allowed_origins: Some(vec!["tauri://localhost".into()]),
        ..config(data.path())
    };
    let server = start(cfg).await;
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string();
    let send = |host: String, origin: Option<&'static str>| {
        let body = body.clone();
        async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut tcp = tokio::net::TcpStream::connect(server.addr).await.unwrap();
            let origin = origin.map_or(String::new(), |o| format!("Origin: {o}\r\n"));
            let req = format!(
                "POST /mcp HTTP/1.0\r\nHost: {host}\r\n{origin}Authorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            tcp.write_all(req.as_bytes()).await.unwrap();
            let mut buf = String::new();
            tcp.read_to_string(&mut buf).await.unwrap();
            buf[9..12].parse::<u16>().unwrap()
        }
    };
    let local = format!("127.0.0.1:{}", server.addr.port());
    assert_eq!(
        send(local.clone(), None).await,
        200,
        "an MCP client sends no Origin"
    );
    assert_eq!(
        send("attacker.example".into(), None).await,
        403,
        "DNS rebinding"
    );
    assert_eq!(
        send(local, Some("https://evil.example")).await,
        403,
        "another web page"
    );
    server.shutdown().await;
}
