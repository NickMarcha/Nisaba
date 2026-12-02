//! What a client should tell the user after reconnecting: properties both
//! sides set to different values, and body lines both sides changed.
//!
//! The server merges silently and has no notice for these; the spike did
//! this on the client (`spikes/loro-offline/lib.js`, `reconnect`), and this
//! is the same check in Rust. The base is each doc's version when the client
//! went offline; the remote side is the merged doc without the client's own
//! offline changes.

use std::collections::{BTreeMap, BTreeSet};

use loro::{Frontiers, LoroDoc, VersionVector};
use nisaba_core::{line_diff, PropValue};
use nisaba_server::docmodel;

use super::Client;

#[derive(Debug, Clone, PartialEq)]
pub struct PropConflict {
    pub id: String,
    pub key: String,
    pub local: Option<PropValue>,
    pub remote: Option<PropValue>,
    /// What the merge kept.
    pub kept: Option<PropValue>,
}

#[derive(Debug, Default)]
pub struct Report {
    pub props: Vec<PropConflict>,
    /// Doc id -> base lines (from 0) both sides changed.
    pub overlapping: BTreeMap<String, Vec<usize>>,
    /// Doc id -> the client's version just before the merge, for restoring
    /// part of it as a new edit.
    pub before_merge: BTreeMap<String, Frontiers>,
}

/// Base lines an edit from `base` to `other` touched. An insert between two
/// lines touches both neighbours, as in the spike.
fn touched(base: &str, other: &str) -> BTreeSet<usize> {
    let n = nisaba_core::split_lines(base).len().max(1);
    let mut out = BTreeSet::new();
    for e in line_diff(base, other) {
        if e.delete_lines == 0 {
            out.insert(e.start_line.min(n - 1));
            out.insert(e.start_line.saturating_sub(1));
        }
        for l in e.start_line..e.start_line + e.delete_lines {
            out.insert(l);
        }
    }
    out
}

fn body(d: &LoroDoc) -> String {
    d.get_text(docmodel::BODY).to_string()
}

impl Client {
    /// Connect like [`Client::connect`], and report what both sides changed
    /// in the docs this client changed offline.
    pub async fn connect_with_report(&mut self) -> Report {
        struct Before {
            id: String,
            base: LoroDoc,
            local: LoroDoc,
            base_vv: VersionVector,
        }
        let mut before = Vec::new();
        let mut report = Report::default();
        for id in self.dirty.clone() {
            let Some(base_vv) = self.synced.get(&id).cloned() else {
                continue; // created offline: nothing to conflict with
            };
            let doc = &self.docs[&id];
            report
                .before_merge
                .insert(id.clone(), doc.oplog_frontiers());
            let base = doc
                .fork_at(&doc.vv_to_frontiers(&base_vv))
                .expect("base version exists");
            before.push(Before {
                id,
                base,
                local: doc.fork(),
                base_vv,
            });
        }
        self.connect().await.expect("reconnect");
        for b in before {
            let merged = &self.docs[&b.id];
            // The remote side: everything merged except this client's own
            // offline changes, which are all from its current peer.
            let me = merged.peer_id();
            let mut remote_vv = merged.oplog_vv();
            match b.base_vv.get(&me) {
                Some(c) => {
                    remote_vv.insert(me, *c);
                }
                None => {
                    remote_vv.remove(&me);
                }
            }
            let remote = merged
                .fork_at(&merged.vv_to_frontiers(&remote_vv))
                .expect("remote version exists");
            let (bp, lp, rp, kp) = (
                docmodel::read_props(&b.base),
                docmodel::read_props(&b.local),
                docmodel::read_props(&remote),
                docmodel::read_props(merged),
            );
            let keys: BTreeSet<&String> = lp.keys().chain(rp.keys()).collect();
            for k in keys {
                let (bv, lv, rv) = (bp.get(k), lp.get(k), rp.get(k));
                let list = matches!(lv.or(rv), Some(PropValue::List(_)));
                if !list && bv != lv && bv != rv && lv != rv {
                    report.props.push(PropConflict {
                        id: b.id.clone(),
                        key: k.clone(),
                        local: lv.cloned(),
                        remote: rv.cloned(),
                        kept: kp.get(k).cloned(),
                    });
                }
            }
            let base_body = body(&b.base);
            let l = touched(&base_body, &body(&b.local));
            let r = touched(&base_body, &body(&remote));
            let both: Vec<usize> = l.intersection(&r).copied().collect();
            if !both.is_empty() {
                report.overlapping.insert(b.id.clone(), both);
            }
        }
        report
    }
}
