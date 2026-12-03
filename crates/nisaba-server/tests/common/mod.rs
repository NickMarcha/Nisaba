//! The test harness, shared by every integration test.
//!
//! - this file: the scripted [`Client`], which keeps one Loro doc per id like
//!   the browser will, speaks the protocol over tokio-tungstenite, and can go
//!   offline, keep editing, and reconnect
//! - [`server`]: a server on a temp data dir that can be stopped and started
//!   again on the same data, in single or vault mode
//! - [`process`]: the server binary as a child process, for hard kills
//! - [`net`]: a remote server and two desktop servers with it as upstream
//! - [`disk`]: reading and changing vault files the way editors and agents do
//! - [`wait`]: waiting on a condition with a deadline
//! - [`check`]: convergence and manifest invariants
//! - [`conflicts`]: what a client should flag after reconnecting
//! - [`rng`]: a small seeded random generator for the soak test
#![allow(dead_code, unused_imports)]

pub mod check;
pub mod conflicts;
pub mod disk;
pub mod net;
pub mod process;
pub mod rng;
pub mod server;
pub mod wait;

pub use check::*;
pub use disk::*;
pub use net::*;
pub use server::*;
pub use wait::*;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use loro::{CommitOptions, ExportMode, LoroDoc, LoroMap, VersionVector};
use nisaba_server::protocol::{self, ClientMsg, ServerMsg, MANIFEST_ID};
use nisaba_server::{manifest, Config, RunningServer};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

pub type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub const TOKEN: &str = "test-token";
pub const WAIT: Duration = Duration::from_secs(20);

pub fn config(data: &Path) -> Config {
    Config {
        addr: "127.0.0.1:0".into(),
        data_dir: data.to_path_buf(),
        token: Some(TOKEN.into()),
        markdown_debounce: Duration::from_millis(20),
        maintenance_every: Duration::from_millis(100),
        // Tests that want compaction lower these.
        compact_min_rows: 1_000_000,
        compact_idle: Duration::from_secs(3600),
        ..Config::default()
    }
}

pub async fn start(cfg: Config) -> RunningServer {
    RunningServer::start(cfg).await.expect("server starts")
}

pub fn db_file(data: &Path) -> std::path::PathBuf {
    data.join("main").join("workspace.db")
}

pub fn md_root(data: &Path) -> std::path::PathBuf {
    data.join("main").join("markdown")
}

pub fn url(server: &RunningServer) -> String {
    format!("ws://{}/sync", server.addr)
}

/// Connect with the token as a query parameter. Err holds the HTTP status.
pub async fn open_socket(url: &str, token: Option<&str>) -> Result<Ws, u16> {
    let full = match token {
        Some(t) => format!("{url}?token={t}"),
        None => url.to_string(),
    };
    match tokio_tungstenite::connect_async(full).await {
        Ok((ws, _)) => Ok(ws),
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => Err(resp.status().as_u16()),
        Err(e) => panic!("connect failed: {e}"),
    }
}

#[derive(Default, Debug, Clone, Copy)]
pub struct Stats {
    pub msgs_in: usize,
    pub msgs_out: usize,
    pub bytes_in: usize,
    pub bytes_out: usize,
}

pub struct Client {
    pub name: String,
    pub url: String,
    pub docs: BTreeMap<String, LoroDoc>,
    pub last_seq: i64,
    /// Docs with local changes the server has not acked.
    pub dirty: BTreeSet<String>,
    pub stats: Stats,
    /// Every non-update message received, in order.
    pub log: Vec<ServerMsg>,
    pub closed: Option<(u16, String)>,
    /// Each doc's version when the client last went offline: the base for
    /// [`conflicts`] after it reconnects.
    pub synced: BTreeMap<String, VersionVector>,
    ws: Option<Ws>,
    next_ref: u64,
}

/// What a client keeps on disk between runs: its docs, `last_seq` and the
/// docs it changed offline.
#[derive(Clone)]
pub struct Saved {
    pub docs: Vec<(String, Vec<u8>)>,
    pub last_seq: i64,
    pub dirty: BTreeSet<String>,
}

impl Client {
    pub fn new(name: &str, url: &str) -> Client {
        Client {
            name: name.into(),
            url: url.into(),
            docs: BTreeMap::new(),
            last_seq: 0,
            dirty: BTreeSet::new(),
            stats: Stats::default(),
            log: Vec::new(),
            closed: None,
            synced: BTreeMap::new(),
            ws: None,
            next_ref: 1,
        }
    }

    /// Save what a client keeps on disk, as snapshots.
    pub fn persist(&self) -> Saved {
        Saved {
            docs: self
                .docs
                .iter()
                .map(|(id, d)| (id.clone(), d.export(ExportMode::Snapshot).unwrap()))
                .collect(),
            last_seq: self.last_seq,
            dirty: self.dirty.clone(),
        }
    }

    /// A client started again from what it saved, offline. Its docs get new
    /// peer ids, as after a page reload.
    pub fn restore(name: &str, url: &str, saved: &Saved) -> Client {
        let mut c = Client::new(name, url);
        for (id, bytes) in &saved.docs {
            c.doc(id).import(bytes).expect("saved snapshot imports");
        }
        c.last_seq = saved.last_seq;
        c.dirty = saved.dirty.clone();
        c
    }

    /// True when the client has the doc with some content in it.
    pub fn has(&self, id: &str) -> bool {
        self.docs.get(id).is_some_and(|d| !d.oplog_vv().is_empty())
    }

    pub fn online(&self) -> bool {
        self.ws.is_some()
    }

    pub fn doc(&mut self, id: &str) -> &LoroDoc {
        self.docs.entry(id.to_string()).or_insert_with(|| {
            let d = LoroDoc::new();
            d.set_record_timestamp(true);
            d
        })
    }

    pub fn text(&self, id: &str) -> String {
        self.docs
            .get(id)
            .map(|d| d.get_text("body").to_string())
            .unwrap_or_default()
    }

    pub fn markdown(&self, id: &str) -> String {
        self.docs
            .get(id)
            .map(nisaba_server::docmodel::project)
            .unwrap_or_default()
    }

    pub fn entries(&self) -> manifest::Entries {
        self.docs
            .get(MANIFEST_ID)
            .map(manifest::entries)
            .unwrap_or_default()
    }

    async fn send_frame(&mut self, frame: Vec<u8>) {
        self.stats.msgs_out += 1;
        self.stats.bytes_out += frame.len();
        let ws = self.ws.as_mut().expect("online");
        ws.send(Message::Binary(frame.into())).await.expect("send");
    }

    pub async fn send_msg(&mut self, msg: &ClientMsg, blobs: &[&[u8]]) {
        self.send_frame(protocol::encode(msg, blobs)).await;
    }

    /// Send any bytes as one binary frame.
    pub async fn send_raw(&mut self, frame: Vec<u8>) {
        self.send_frame(frame).await;
    }

    /// Connect and run the handshake: hello, sync, and push + pushed when the
    /// server asks for something. Returns the messages and bytes it took.
    pub async fn connect(&mut self) -> Result<Stats, (u16, String)> {
        let ws = open_socket(&self.url, Some(TOKEN))
            .await
            .map_err(|s| (s, "http".to_string()))?;
        self.ws = Some(ws);
        self.closed = None;
        let before = self.stats;
        let dirty: Vec<String> = self.dirty.iter().cloned().collect();
        let vvs: Vec<Vec<u8>> = dirty
            .iter()
            .map(|id| self.docs[id].oplog_vv().encode())
            .collect();
        let hello = ClientMsg::Hello {
            workspace: "main".into(),
            last_seq: self.last_seq,
            dirty: dirty.clone(),
        };
        let refs: Vec<&[u8]> = vvs.iter().map(Vec::as_slice).collect();
        self.send_msg(&hello, &refs).await;
        let need = loop {
            match self.recv(WAIT).await {
                Some(ServerMsg::Sync { need, .. }) => break need,
                Some(_) => continue,
                None => return Err(self.closed.clone().unwrap_or((0, "no sync".into()))),
            }
        };
        if !need.is_empty() {
            loop {
                match self.recv(WAIT).await {
                    Some(ServerMsg::Pushed { .. }) => break,
                    Some(_) => continue,
                    None => return Err(self.closed.clone().unwrap_or((0, "no pushed".into()))),
                }
            }
        }
        self.dirty.clear();
        Ok(Stats {
            msgs_in: self.stats.msgs_in - before.msgs_in,
            msgs_out: self.stats.msgs_out - before.msgs_out,
            bytes_in: self.stats.bytes_in - before.bytes_in,
            bytes_out: self.stats.bytes_out - before.bytes_out,
        })
    }

    /// Send one hello and read until the server closes or goes quiet.
    pub async fn ws_hello_raw(&mut self, hello: ClientMsg) {
        self.ws = Some(open_socket(&self.url, Some(TOKEN)).await.expect("socket"));
        self.send_msg(&hello, &[]).await;
        while self.recv(WAIT).await.is_some() {}
    }

    pub async fn disconnect(&mut self) {
        self.remember_synced();
        if let Some(mut ws) = self.ws.take() {
            let _ = ws.close(None).await;
        }
    }

    /// Drop the socket without a close frame, like a laptop losing its network.
    pub fn drop_socket(&mut self) {
        self.remember_synced();
        self.ws = None;
    }

    fn remember_synced(&mut self) {
        if self.ws.is_some() {
            self.synced = self
                .docs
                .iter()
                .map(|(id, d)| (id.clone(), d.oplog_vv()))
                .collect();
        }
    }

    /// Receive one message and apply it. Updates are imported; the sync
    /// reply is imported and answered with a push. Returns None on timeout or close.
    pub async fn recv(&mut self, timeout: Duration) -> Option<ServerMsg> {
        loop {
            let ws = self.ws.as_mut()?;
            let next = tokio::time::timeout(timeout, ws.next()).await.ok()?;
            let data = match next {
                Some(Ok(Message::Binary(b))) => b,
                Some(Ok(Message::Close(frame))) => {
                    self.remember_synced();
                    self.closed = Some(frame.map_or((1005, String::new()), |f| {
                        (u16::from(f.code), f.reason.to_string())
                    }));
                    self.ws = None;
                    return None;
                }
                Some(Ok(_)) => continue,
                Some(Err(_)) | None => {
                    self.remember_synced();
                    self.closed.get_or_insert((1006, String::new()));
                    self.ws = None;
                    return None;
                }
            };
            self.stats.msgs_in += 1;
            self.stats.bytes_in += data.len();
            let (msg, blobs): (ServerMsg, _) =
                protocol::decode(&data).expect("server frames decode");
            match &msg {
                ServerMsg::Update { id, seq } => {
                    self.doc(id)
                        .import(&blobs[0])
                        .expect("server update imports");
                    self.last_seq = self.last_seq.max(*seq);
                }
                ServerMsg::Sync { seq, docs, need } => {
                    for (id, blob) in docs.iter().zip(&blobs) {
                        self.doc(id).import(blob).expect("sync blob imports");
                    }
                    let mut ids = Vec::new();
                    let mut out = Vec::new();
                    for (id, vv) in need.iter().zip(&blobs[docs.len()..]) {
                        let vv = VersionVector::decode(vv).expect("vv");
                        if let Some(d) = self.docs.get(id) {
                            ids.push(id.clone());
                            out.push(d.export(ExportMode::updates(&vv)).unwrap());
                        }
                    }
                    if !need.is_empty() {
                        let refs: Vec<&[u8]> = out.iter().map(Vec::as_slice).collect();
                        self.send_msg(&ClientMsg::Push { ids }, &refs).await;
                    }
                    self.last_seq = self.last_seq.max(*seq);
                }
                ServerMsg::Ack { seq: Some(s), .. } => self.last_seq = self.last_seq.max(*s),
                ServerMsg::Pushed { seq, .. } => self.last_seq = self.last_seq.max(*seq),
                _ => {}
            }
            if !matches!(msg, ServerMsg::Update { .. }) {
                self.log.push(msg.clone());
            }
            return Some(msg);
        }
    }

    /// Process messages until `cond` holds. False on timeout.
    pub async fn pump_until(&mut self, cond: impl Fn(&Client) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + WAIT;
        while !cond(self) {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() || self.recv(left).await.is_none() && !cond(self) {
                return cond(self);
            }
        }
        true
    }

    /// Process whatever arrives within `d`.
    pub async fn pump_for(&mut self, d: Duration) {
        let deadline = tokio::time::Instant::now() + d;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() || self.recv(left).await.is_none() {
                return;
            }
        }
    }

    /// Send one update and wait for its ack or error.
    pub async fn send_update(&mut self, id: &str, bytes: &[u8]) -> ServerMsg {
        let r = self.next_ref;
        self.next_ref += 1;
        self.send_msg(
            &ClientMsg::Update {
                id: id.into(),
                reference: Some(r),
            },
            &[bytes],
        )
        .await;
        loop {
            match self.recv(WAIT).await {
                Some(
                    m @ ServerMsg::Ack {
                        reference: Some(x), ..
                    },
                ) if x == r => return m,
                Some(
                    m @ ServerMsg::Error {
                        reference: Some(x), ..
                    },
                ) if x == r => return m,
                Some(_) => continue,
                None => panic!(
                    "{}: connection closed while waiting for ack: {:?}",
                    self.name, self.closed
                ),
            }
        }
    }

    /// Change a doc locally and commit. Online, send it and wait for the
    /// ack; offline, remember it for the next hello. Returns the update bytes
    /// and the server's reply.
    pub async fn edit(
        &mut self,
        id: &str,
        f: impl FnOnce(&LoroDoc),
    ) -> (Vec<u8>, Option<ServerMsg>) {
        self.edit_as(id, None, f).await
    }

    /// [`Client::edit`] with a commit message, as history shows it.
    pub async fn edit_as(
        &mut self,
        id: &str,
        msg: Option<&str>,
        f: impl FnOnce(&LoroDoc),
    ) -> (Vec<u8>, Option<ServerMsg>) {
        let doc = self.doc(id);
        let before = doc.oplog_vv();
        f(doc);
        match msg {
            Some(m) => doc.commit_with(CommitOptions::new().commit_msg(m)),
            None => doc.commit(),
        }
        let bytes = doc.export(ExportMode::updates(&before)).unwrap();
        if !self.online() {
            self.dirty.insert(id.to_string());
            return (bytes, None);
        }
        let reply = self.send_update(id, &bytes).await;
        (bytes, Some(reply))
    }

    // ---- body and property helpers ----

    /// Type text at the end of the body.
    pub async fn append(&mut self, id: &str, text: &str) {
        let text = text.to_string();
        self.edit(id, move |d| {
            let t = d.get_text("body");
            t.insert(t.len_unicode(), &text).unwrap();
        })
        .await;
    }

    /// Type text at a character position in the body.
    pub async fn type_at(&mut self, id: &str, pos: usize, text: &str) {
        let text = text.to_string();
        self.edit(id, move |d| d.get_text("body").insert(pos, &text).unwrap())
            .await;
    }

    /// Set a scalar property.
    pub async fn set_prop(&mut self, id: &str, key: &str, value: &str) {
        let (key, value) = (key.to_string(), value.to_string());
        self.edit(id, move |d| {
            d.get_map("props").insert(&key, value.as_str()).unwrap();
        })
        .await;
    }

    /// Add a value at the end of a list property such as `tags`.
    pub async fn add_to_list(&mut self, id: &str, key: &str, value: &str) {
        let (key, value) = (key.to_string(), value.to_string());
        self.edit(id, move |d| {
            let mut items = nisaba_server::docmodel::list(d, &key);
            items.push(value);
            nisaba_server::docmodel::set_list(d, &key, &items);
        })
        .await;
    }

    /// Set a list property to these values, in this order, as the
    /// properties form does.
    pub async fn set_list(&mut self, id: &str, key: &str, values: &[&str]) {
        let key = key.to_string();
        let values: Vec<String> = values.iter().map(|s| s.to_string()).collect();
        self.edit(id, move |d| {
            nisaba_server::docmodel::set_list(d, &key, &values)
        })
        .await;
    }

    /// The values of a list property, in order.
    pub fn list(&self, id: &str, key: &str) -> Vec<String> {
        nisaba_server::docmodel::list(&self.docs[id], key)
    }

    /// Replace the body line by line, as an import from a file does.
    pub async fn set_body(&mut self, id: &str, body: &str) {
        let body = body.to_string();
        self.edit(id, move |d| nisaba_server::docmodel::set_body(d, &body))
            .await;
    }

    /// Apply a whole Markdown file to the doc, line by line, as the bridge does.
    pub async fn apply_markdown(&mut self, id: &str, msg: Option<&str>, md: &str) {
        let md = md.to_string();
        self.edit_as(id, msg, move |d| {
            assert!(nisaba_server::docmodel::apply_markdown(d, &md))
        })
        .await;
    }

    // ---- manifest helpers ----

    pub async fn add_file(&mut self, id: &str, path: &str) {
        let (id, path) = (id.to_string(), path.to_string());
        self.edit(MANIFEST_ID, move |m| {
            let e = m
                .get_map("files")
                .insert_container(&id, LoroMap::new())
                .unwrap();
            e.insert("path", path.as_str()).unwrap();
            e.insert("deleted", false).unwrap();
        })
        .await;
    }

    fn entry(&mut self, id: &str) -> LoroMap {
        match self.doc(MANIFEST_ID).get_map("files").get(id) {
            Some(loro::ValueOrContainer::Container(loro::Container::Map(m))) => m,
            other => panic!("{}: no manifest entry for {id}: {other:?}", self.name),
        }
    }

    pub async fn rename(&mut self, id: &str, path: &str) {
        let e = self.entry(id);
        let path = path.to_string();
        self.edit(MANIFEST_ID, move |_| {
            e.insert("path", path.as_str()).unwrap()
        })
        .await;
    }

    /// Delete the way the bridge does: record the doc version this device saw.
    pub async fn delete(&mut self, id: &str) {
        let vv = self.doc(id).oplog_vv();
        let e = self.entry(id);
        self.edit(MANIFEST_ID, move |_| {
            e.insert("deleted", true).unwrap();
            e.insert("deletedAtVersion", manifest::vv_to_value(&vv))
                .unwrap();
        })
        .await;
    }

    /// Create a file from Markdown: the doc and its manifest entry.
    pub async fn create(&mut self, id: &str, path: &str, markdown: &str) {
        let md = markdown.to_string();
        self.edit(id, move |d| {
            assert!(nisaba_server::docmodel::apply_markdown(d, &md))
        })
        .await;
        self.add_file(id, path).await;
    }
}

/// The live path of `id` in the client's manifest.
pub fn path_of(c: &Client, id: &str) -> Option<String> {
    c.entries()
        .get(id)
        .and_then(|e| e.live_path().map(str::to_string))
}

/// The live id at `path` in the client's manifest.
pub fn id_at(c: &Client, path: &str) -> Option<String> {
    c.entries()
        .iter()
        .find(|(_, e)| e.live_path() == Some(path))
        .map(|(id, _)| id.clone())
}

pub fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

pub fn close_code(c: CloseCode) -> u16 {
    u16::from(c)
}

/// One HTTP/1.0 request with the token; returns the status and the body.
pub async fn http(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut tcp = TcpStream::connect(addr).await.unwrap();
    let auth = token.map_or(String::new(), |t| format!("Authorization: Bearer {t}\r\n"));
    let body = body.unwrap_or("");
    let req = format!(
        "{method} {path} HTTP/1.0\r\nHost: x\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    tcp.write_all(req.as_bytes()).await.unwrap();
    let mut buf = String::new();
    tcp.read_to_string(&mut buf).await.unwrap();
    let status = buf[9..12].parse().unwrap();
    let body = buf.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (status, body)
}

/// GET a JSON route with the token.
pub async fn get_json(addr: std::net::SocketAddr, path: &str) -> serde_json::Value {
    let (code, body) = http(addr, "GET", path, Some(TOKEN), None).await;
    assert_eq!(code, 200, "{path}: {body}");
    serde_json::from_str(&body).unwrap()
}

/// A TCP proxy in front of a server, so a test can cut the network between
/// a local server and its upstream and restore it, without stopping either.
pub struct Proxy {
    pub addr: std::net::SocketAddr,
    online: std::sync::Arc<std::sync::atomic::AtomicBool>,
    conns: std::sync::Arc<std::sync::Mutex<Vec<tokio::task::AbortHandle>>>,
    accept: tokio::task::JoinHandle<()>,
}

impl Proxy {
    pub async fn start(target: std::net::SocketAddr) -> Proxy {
        use std::sync::atomic::Ordering;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let online = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let conns: std::sync::Arc<std::sync::Mutex<Vec<tokio::task::AbortHandle>>> =
            std::sync::Arc::default();
        let (on, cs) = (online.clone(), conns.clone());
        let accept = tokio::spawn(async move {
            while let Ok((mut inbound, _)) = listener.accept().await {
                if !on.load(Ordering::SeqCst) {
                    drop(inbound);
                    continue;
                }
                let Ok(mut outbound) = TcpStream::connect(target).await else {
                    continue;
                };
                let task = tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                });
                cs.lock().unwrap().push(task.abort_handle());
            }
        });
        Proxy {
            addr,
            online,
            conns,
            accept,
        }
    }

    /// Drop every connection and refuse new ones.
    pub fn cut(&self) {
        self.online
            .store(false, std::sync::atomic::Ordering::SeqCst);
        for c in self.conns.lock().unwrap().drain(..) {
            c.abort();
        }
    }

    pub fn restore(&self) {
        self.online.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn url(&self) -> String {
        format!("ws://{}/sync", self.addr)
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.cut();
        self.accept.abort();
    }
}
