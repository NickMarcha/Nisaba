//! Convergence: every client, every server and every vault folder hold the
//! same thing, and the manifest is consistent.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use loro::{ToJson, VersionVector};
use nisaba_server::docmodel;
use nisaba_server::protocol::MANIFEST_ID;
use nisaba_server::RunningServer;

use super::{disk, Client, SLOW};

/// A server to check: a fresh client of it stands for its docs.
pub struct Endpoint<'a> {
    pub name: String,
    pub url: String,
    /// In-process servers can be asked to flush; a child process cannot.
    pub server: Option<&'a RunningServer>,
    /// Vault mode: the folder, whose files must equal the projections.
    pub vault: Option<PathBuf>,
    /// Single mode: the Markdown copy, whose files must equal the projections.
    pub markdown: Option<PathBuf>,
}

/// Each doc's value and version. Docs with no changes are left out, since a
/// client creates an empty doc when it merely looks one up.
pub type State = BTreeMap<String, (serde_json::Value, VersionVector)>;

pub fn state(c: &Client) -> State {
    c.docs
        .iter()
        .filter_map(|(id, d)| {
            let vv = d.oplog_vv();
            (!vv.is_empty()).then(|| (id.clone(), (d.get_deep_value().to_json_value(), vv)))
        })
        .collect()
}

/// What differs between two states, at most a few lines.
pub fn state_diff(a_name: &str, a: &State, b_name: &str, b: &State) -> Vec<String> {
    let mut out = Vec::new();
    for id in a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))) {
        match (a.get(id), b.get(id)) {
            (Some(x), Some(y)) if x == y => {}
            (Some(x), Some(y)) if x.0 == y.0 => out.push(format!(
                "{id}: same value, versions differ: {a_name} {:?}, {b_name} {:?}",
                x.1, y.1
            )),
            (Some(x), Some(y)) => out.push(format!(
                "{id}: {a_name} has {}, {b_name} has {}",
                short(&x.0),
                short(&y.0)
            )),
            (Some(_), None) => out.push(format!("{id}: only {a_name} has it")),
            (None, Some(_)) => out.push(format!("{id}: only {b_name} has it")),
            (None, None) => {}
        }
        if out.len() >= 5 {
            out.push("...".into());
            break;
        }
    }
    out
}

fn short(v: &serde_json::Value) -> String {
    let s = v.to_string();
    if s.len() > 300 {
        let cut = (0..=300)
            .rev()
            .find(|i| s.is_char_boundary(*i))
            .unwrap_or(0);
        format!("{}...", &s[..cut])
    } else {
        s
    }
}

/// Manifest invariants: no path (compared without case) has two live ids,
/// and every live entry has a doc.
pub fn manifest_problems(c: &Client) -> Vec<String> {
    let mut out = Vec::new();
    let mut by_path: HashMap<String, String> = HashMap::new();
    for (id, e) in c.entries() {
        let Some(path) = e.live_path() else { continue };
        if let Some(other) = by_path.insert(path.to_lowercase(), id.clone()) {
            out.push(format!("{path}: live ids {other} and {id}"));
        }
        if !c.has(&id) {
            out.push(format!("{id} at {path} is live but has no doc"));
        }
    }
    out
}

/// A vault folder against a client's view of the workspace: every live entry
/// has its file at its path with exactly the doc's projection, no id is in
/// two files, and no tracked file is unknown or belongs to a deleted entry.
pub fn vault_problems(c: &Client, vault: &Path) -> Vec<String> {
    let entries = c.entries();
    let mut out = Vec::new();
    let mut seen: HashMap<String, String> = HashMap::new();
    for rel in disk::tracked(vault) {
        let Some(content) = disk::read(vault, &rel) else {
            continue;
        };
        let Some(id) = disk::id_in(&content) else {
            out.push(format!("{rel}: no id"));
            continue;
        };
        if let Some(other) = seen.insert(id.clone(), rel.clone()) {
            out.push(format!("{id} is in two files: {other} and {rel}"));
        }
        match entries.get(&id) {
            None => out.push(format!("{rel}: id {id} is not in the manifest")),
            Some(e) if e.deleted => out.push(format!("{rel}: {id} is deleted")),
            Some(e) if e.path.as_deref() != Some(rel.as_str()) => {
                out.push(format!("{rel}: {id} belongs at {:?}", e.path))
            }
            Some(_) => {
                let want = docmodel::project(&c.docs[&id]);
                if content != want {
                    out.push(format!(
                        "{rel}: file differs from the doc\n--- file\n{content}--- doc\n{want}---"
                    ));
                }
            }
        }
    }
    for (id, e) in &entries {
        if let Some(path) = e.live_path() {
            if nisaba_server::vault::paths::writable(path) && !seen.contains_key(id) {
                out.push(format!("{id}: no file at {path}"));
            }
        }
    }
    out
}

/// The single-mode Markdown copy: every live entry's file equals its projection.
pub fn markdown_copy_problems(c: &Client, root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for (id, e) in c.entries() {
        let Some(path) = e.live_path() else { continue };
        if nisaba_server::markdown::safe_path(path).is_none() || !c.has(&id) {
            continue;
        }
        let want = docmodel::project(&c.docs[&id]);
        match disk::read(root, path) {
            Some(s) if s == want => {}
            Some(_) => out.push(format!("markdown copy {path}: differs from {id}")),
            None => out.push(format!("markdown copy {path}: missing for {id}")),
        }
    }
    out
}

/// Everything that keeps the clients and servers from being converged.
pub fn problems(
    clients: &[&mut Client],
    observers: &[Client],
    endpoints: &[Endpoint<'_>],
) -> Vec<String> {
    let mut out = Vec::new();
    let reference = state(&observers[0]);
    let ref_name = &endpoints[0].name;
    for (o, ep) in observers.iter().zip(endpoints).skip(1) {
        out.extend(state_diff(ref_name, &reference, &ep.name, &state(o)));
    }
    for c in clients {
        out.extend(state_diff(ref_name, &reference, &c.name, &state(c)));
    }
    out.extend(manifest_problems(&observers[0]));
    for (o, ep) in observers.iter().zip(endpoints) {
        if let Some(v) = &ep.vault {
            out.extend(
                vault_problems(o, v)
                    .into_iter()
                    .map(|p| format!("{} vault: {p}", ep.name)),
            );
        }
        if let Some(m) = &ep.markdown {
            out.extend(
                markdown_copy_problems(o, m)
                    .into_iter()
                    .map(|p| format!("{}: {p}", ep.name)),
            );
        }
    }
    out
}

/// Bring every client online and wait until all of them, every server and
/// every folder agree, twice in a row with nothing changing in between.
/// Panics with what still differs after [`SLOW`]. Returns one fresh client
/// per endpoint, in step with it.
pub async fn converge(clients: &mut [&mut Client], endpoints: &[Endpoint<'_>]) -> Vec<Client> {
    let mut observers = Vec::new();
    for ep in endpoints {
        let mut o = Client::new(&format!("observer of {}", ep.name), &ep.url);
        o.connect().await.expect("observer connects");
        observers.push(o);
    }
    let deadline = Instant::now() + SLOW;
    let mut last_ok: Option<State> = None;
    loop {
        for c in clients.iter_mut() {
            if !c.online() {
                c.connect()
                    .await
                    .unwrap_or_else(|e| panic!("{} could not connect: {e:?}", c.name));
            }
        }
        for s in endpoints.iter().filter_map(|ep| ep.server) {
            s.flush_vault().await;
            s.flush_markdown().await;
        }
        for c in clients.iter_mut() {
            c.pump_for(Duration::from_millis(20)).await;
        }
        for o in observers.iter_mut() {
            o.pump_for(Duration::from_millis(20)).await;
        }
        let found = problems(clients, &observers, endpoints);
        if found.is_empty() {
            let now = state(&observers[0]);
            if last_ok.as_ref() == Some(&now) {
                return observers;
            }
            last_ok = Some(now);
            tokio::time::sleep(Duration::from_millis(150)).await;
            continue;
        }
        last_ok = None;
        if Instant::now() > deadline {
            let m = observers[0]
                .docs
                .get(MANIFEST_ID)
                .map(|d| d.get_deep_value().to_json_value().to_string())
                .unwrap_or_default();
            panic!(
                "not converged after {SLOW:?}:\n{}\nmanifest on {}: {m}",
                found.join("\n"),
                endpoints[0].name
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
