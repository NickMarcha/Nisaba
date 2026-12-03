//! Randomized soak test. A remote server R with scripted clients, and two
//! desktop servers A and B in vault mode with R as their upstream. From a
//! fixed seed, clients and vault folders make random edits, renames,
//! deletes and creations, go offline and come back, and A restarts now and
//! then. At the end everyone reconnects and everything must converge
//! (see `common::check::converge`).
//!
//! Environment:
//! - `NISABA_SOAK_SEED`: the seed (printed when the test fails)
//! - `NISABA_SOAK_OPS`: number of operations, default 150
//! - `NISABA_SOAK_CLIENTS`: number of scripted clients, default 3

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::rng::{seed_from_env, usize_from_env, Rng};
use common::*;

const DEFAULT_SEED: u64 = 20_261_202;

/// Prints the seed and the last operations when the test panics.
struct Trail {
    seed: u64,
    ops: Vec<String>,
}

impl Trail {
    fn log(&mut self, op: String) {
        self.ops.push(op);
    }
}

impl Drop for Trail {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let from = self.ops.len().saturating_sub(40);
            eprintln!(
                "soak failed; rerun with NISABA_SOAK_SEED={}\nlast operations:\n{}",
                self.seed,
                self.ops[from..].join("\n")
            );
        }
    }
}

/// Paths clients pick from: some collide, some differ only in case.
fn client_path(rng: &mut Rng, who: usize, k: usize) -> String {
    match rng.below(6) {
        0 => "untitled.md".into(),
        1 => "Untitled.md".into(),
        2 => "notes/idea.md".into(),
        3 => "notes/todo.md".into(),
        4 => format!("c{who}/n{}.md", rng.below(3)),
        _ => format!("c{who}-{k}.md"),
    }
}

/// A path for a new file in a vault that no tracked file has, compared
/// without case.
fn free_vault_path(rng: &mut Rng, vault: &Path) -> Option<String> {
    let taken: Vec<String> = tracked(vault).iter().map(|p| p.to_lowercase()).collect();
    for _ in 0..10 {
        let p = match rng.below(3) {
            0 => format!("v{}.md", rng.below(12)),
            1 => format!("sub/v{}.md", rng.below(6)),
            _ => format!("notes/v{}.md", rng.below(6)),
        };
        if !taken.contains(&p.to_lowercase()) && !vault.join(&p).exists() {
            return Some(p);
        }
    }
    None
}

/// Docs a client can see and has content for.
fn known_live(c: &Client) -> Vec<String> {
    c.entries()
        .iter()
        .filter(|(id, e)| !e.deleted && c.has(id))
        .map(|(id, _)| id.clone())
        .collect()
}

async fn client_op(
    rng: &mut Rng,
    c: &mut Client,
    who: usize,
    k: usize,
    wants: &mut bool,
) -> String {
    let live = known_live(c);
    let roll = rng.below(100);
    if roll < 8 {
        // Go offline or come back.
        *wants = !*wants;
        if *wants {
            c.connect().await.expect("reconnect");
            return "connect".into();
        }
        if rng.chance(50) {
            c.disconnect().await;
        } else {
            c.drop_socket();
        }
        return "offline".into();
    }
    if live.is_empty() || roll < 18 {
        let id = format!("c{who}-{k}");
        let path = client_path(rng, who, k);
        let body = format!("# {}\n\n{}", rng.word(), rng.line());
        c.create(&id, &path, &format!("---\nid: {id}\n---\n{body}"))
            .await;
        return format!("create {id} at {path}");
    }
    let id = rng.pick(&live).clone();
    match roll {
        18..=47 => {
            // Type somewhere in the body, or delete a few characters.
            let len = c.docs[&id].get_text("body").len_unicode();
            let pos = rng.below(len + 1);
            if rng.chance(70) || len == 0 {
                let text = if rng.chance(50) {
                    rng.line()
                } else {
                    format!("{} ", rng.word())
                };
                c.type_at(&id, pos, &text).await;
                format!("type {text:?} at {pos} in {id}")
            } else {
                let n = (1 + rng.below(8)).min(len - pos.min(len - 1));
                let pos = pos.min(len - 1);
                c.edit(&id, |d| d.get_text("body").delete(pos, n).unwrap())
                    .await;
                format!("delete {n} chars at {pos} in {id}")
            }
        }
        48..=57 => {
            let v = rng
                .pick(&["draft", "review", "done", "blocked"])
                .to_string();
            c.set_prop(&id, "status", &v).await;
            format!("status {v} on {id}")
        }
        58..=62 => {
            let t = rng.word().to_string();
            c.add_to_list(&id, "tags", &t).await;
            format!("tag {t} on {id}")
        }
        63..=67 => {
            // Move one tag to another place, or drop one.
            let mut tags = c.list(&id, "tags");
            if tags.is_empty() {
                return format!("no tags to move on {id}");
            }
            let t = tags.remove(rng.below(tags.len()));
            if rng.chance(75) {
                tags.insert(rng.below(tags.len() + 1), t.clone());
                let order: Vec<&str> = tags.iter().map(String::as_str).collect();
                c.set_list(&id, "tags", &order).await;
                format!("move tag {t} on {id}: {tags:?}")
            } else {
                let order: Vec<&str> = tags.iter().map(String::as_str).collect();
                c.set_list(&id, "tags", &order).await;
                format!("untag {t} on {id}")
            }
        }
        68..=74 => {
            let line = rng.line();
            let body = format!("{}{line}", c.text(&id));
            c.set_body(&id, &body).await;
            format!("line-level append to {id}")
        }
        75..=87 => {
            let path = client_path(rng, who, k);
            c.rename(&id, &path).await;
            format!("rename {id} to {path}")
        }
        _ => {
            c.delete(&id).await;
            format!("delete {id}")
        }
    }
}

fn vault_op(rng: &mut Rng, v: &Path) -> String {
    let files = tracked(v);
    let roll = rng.below(100);
    if files.is_empty() || roll < 15 {
        let Some(p) = free_vault_path(rng, v) else {
            return "no free path".into();
        };
        write(v, &p, &format!("# {}\n\n{}", rng.word(), rng.line()));
        return format!("create {p}");
    }
    let f = rng.pick(&files).clone();
    match roll {
        15..=59 => {
            // An editor or agent rewrites the file.
            let Some(content) = read(v, &f) else {
                return format!("{f} gone before edit");
            };
            let mut parsed = nisaba_core::parse(&content);
            if parsed.error.is_some() {
                return format!("{f} unreadable");
            }
            let mut lines: Vec<String> = nisaba_core::split_lines(&parsed.body)
                .into_iter()
                .map(str::to_string)
                .collect();
            match rng.below(4) {
                0 => lines.push(rng.line()),
                1 if !lines.is_empty() => {
                    let i = rng.below(lines.len());
                    lines[i] = rng.line();
                }
                2 if lines.len() > 1 => {
                    lines.remove(rng.below(lines.len()));
                }
                _ => {
                    let i = rng.below(lines.len() + 1);
                    lines.insert(i, rng.line());
                }
            }
            if let Some(last) = lines.last_mut() {
                if !last.ends_with('\n') {
                    last.push('\n');
                }
            }
            parsed.body = lines.concat();
            if rng.chance(25) {
                // Add a tag, or move the last one to the front.
                use nisaba_core::PropValue;
                let mut tags = match parsed.props.get("tags") {
                    Some(PropValue::List(items)) => items.clone(),
                    _ => Vec::new(),
                };
                if tags.len() > 1 && rng.chance(60) {
                    let last = tags.pop().expect("two or more");
                    tags.insert(0, last);
                } else {
                    tags.push(PropValue::String(rng.word().to_string()));
                }
                parsed.props.insert("tags".into(), PropValue::List(tags));
            }
            if rng.chance(25) {
                let s = rng.pick(&["draft", "review", "done"]).to_string();
                parsed
                    .props
                    .insert("status".into(), nisaba_core::PropValue::String(s));
            }
            let out = nisaba_core::project(&parsed.props, &parsed.body);
            match rng.below(3) {
                0 => write_crlf(v, &f, &out),
                1 => editor_save(v, &f, &out),
                _ => write(v, &f, &out),
            }
            format!("edit {f}")
        }
        60..=74 => match free_vault_path(rng, v) {
            Some(to) => match rename(v, &f, &to) {
                Ok(()) => format!("rename {f} to {to}"),
                Err(e) => format!("rename {f} failed: {e}"),
            },
            None => "no free path".into(),
        },
        75..=84 => match free_vault_path(rng, v) {
            Some(to) => match copy(v, &f, &to) {
                Ok(()) => format!("copy {f} to {to}"),
                Err(e) => format!("copy {f} failed: {e}"),
            },
            None => "no free path".into(),
        },
        _ => match remove(v, &f) {
            Ok(()) => format!("remove {f}"),
            Err(e) => format!("remove {f} failed: {e}"),
        },
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn soak_random_clients_and_vaults_converge() {
    let seed = seed_from_env("NISABA_SOAK_SEED", DEFAULT_SEED);
    let ops = usize_from_env("NISABA_SOAK_OPS", 150);
    let n_clients = usize_from_env("NISABA_SOAK_CLIENTS", 3).max(1);
    let mut trail = Trail {
        seed,
        ops: Vec::new(),
    };
    println!("soak: seed {seed}, {ops} operations, {n_clients} clients, 2 vaults");
    let t0 = Instant::now();
    let mut rng = Rng::new(seed);
    let mut net = Net::start().await;
    let mut clients: Vec<Client> = (0..n_clients)
        .map(|i| Client::new(&format!("c{i}"), &url(&net.r)))
        .collect();
    let mut wants_online = vec![true; n_clients];
    for c in &mut clients {
        c.connect().await.unwrap();
    }
    let (mut a_online, mut b_online) = (true, true);

    for k in 0..ops {
        let roll = rng.below(100);
        let op = if roll < 55 {
            let who = rng.below(n_clients);
            let c = &mut clients[who];
            if wants_online[who] && !c.online() {
                c.connect().await.expect("reconnect");
            }
            let op = client_op(&mut rng, c, who, k, &mut wants_online[who]).await;
            format!("c{who}: {op}")
        } else if roll < 92 {
            let (name, v) = if rng.chance(50) {
                ("A", net.va().to_path_buf())
            } else {
                ("B", net.vb().to_path_buf())
            };
            format!("{name}: {}", vault_op(&mut rng, &v))
        } else if roll < 98 {
            if rng.chance(50) {
                a_online = !a_online;
                if a_online {
                    net.pa.restore()
                } else {
                    net.pa.cut()
                }
                format!("A network {}", if a_online { "on" } else { "off" })
            } else {
                b_online = !b_online;
                if b_online {
                    net.pb.restore()
                } else {
                    net.pb.cut()
                }
                format!("B network {}", if b_online { "on" } else { "off" })
            }
        } else {
            net.restart_a().await;
            "A restarts".to_string()
        };
        trail.log(format!("{k}: {op}"));
        // Let the bridges and the other clients keep up a little.
        if rng.chance(30) {
            tokio::time::sleep(Duration::from_millis(rng.below(40) as u64)).await;
        }
        for c in clients.iter_mut() {
            if c.online() {
                c.pump_for(Duration::from_millis(1)).await;
            }
        }
    }

    trail.log("everyone reconnects".into());
    net.pa.restore();
    net.pb.restore();
    let mut refs: Vec<&mut Client> = clients.iter_mut().collect();
    let observers = converge(&mut refs, &net.endpoints()).await;
    let entries = observers[0].entries();
    let live = entries.values().filter(|e| !e.deleted).count();
    println!(
        "soak converged in {:?}: {} files in the manifest, {live} live, {} on A's disk",
        t0.elapsed(),
        entries.len(),
        tracked(net.va()).len()
    );
    drop(refs);
    drop(observers);
    net.shutdown().await;
    drop(trail);
}
