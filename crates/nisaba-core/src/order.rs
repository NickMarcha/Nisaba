//! Order for list properties.
//!
//! Hosts keep a list property as one entry per value, so that two people
//! adding different values both keep theirs. Each entry that is switched on
//! has a position key, and the list is the entries sorted by position, then
//! by value. Moving a value changes only its position.
//!
//! Position keys are strings over `0-9A-Za-z` that compare in byte order and
//! never end in `0`, so there is always a key between two others
//! (fractional indexing). Generating them is deterministic: two devices
//! that insert at the same place get the same key, and the value then
//! decides the order.
//!
//! Entries written before lists kept their order have no position. They
//! count as position `""`, which sorts before every key, so a list of only
//! such entries comes out sorted by value, as it always did. They get a
//! position only when a later edit needs one.
//!
//! `apps/web/src/sync/order.ts` is the same code in TypeScript; the web
//! tests compare the two.

use serde::{Deserialize, Serialize};

const DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn digit(c: u8) -> Option<usize> {
    DIGITS.iter().position(|&d| d == c)
}

/// A key that `key_between` can work with: digits only, not ending in `0`.
fn valid_key(k: &str) -> bool {
    !k.is_empty() && k.bytes().all(|c| digit(c).is_some()) && !k.ends_with('0')
}

/// The key halfway between `a` and `b`. `a` may be empty (the start), `b`
/// absent (the end). Inputs are valid and `a < b`.
fn midpoint(a: &[u8], b: Option<&[u8]>) -> Vec<u8> {
    if let Some(b) = b {
        // Skip the common prefix, reading a missing digit of `a` as 0.
        let mut n = 0;
        while n < b.len() && a.get(n).copied().unwrap_or(b'0') == b[n] {
            n += 1;
        }
        if n > 0 {
            let mut out = b[..n].to_vec();
            out.extend(midpoint(a.get(n..).unwrap_or(&[]), Some(&b[n..])));
            return out;
        }
    }
    let da = a.first().and_then(|&c| digit(c)).unwrap_or(0);
    let db = b.map_or(DIGITS.len(), |b| digit(b[0]).unwrap_or(0));
    if db - da > 1 {
        return vec![DIGITS[(da + db).div_ceil(2)]];
    }
    match b {
        Some(b) if b.len() > 1 => vec![b[0]],
        _ => {
            let mut out = vec![DIGITS[da]];
            out.extend(midpoint(a.get(1..).unwrap_or(&[]), None));
            out
        }
    }
}

/// A position key after `lo` and before `hi`. `lo` is `""` for the start and
/// `hi` is `None` for the end. `None` when there is no such key: `hi` is not
/// after `lo`, or either is not a key this module made (such as `""` for `hi`).
pub fn key_between(lo: &str, hi: Option<&str>) -> Option<String> {
    if !lo.is_empty() && !valid_key(lo) {
        return None;
    }
    if let Some(hi) = hi {
        if !valid_key(hi) || lo >= hi {
            return None;
        }
    }
    let out = midpoint(lo.as_bytes(), hi.map(str::as_bytes));
    Some(String::from_utf8(out).expect("digits are ASCII"))
}

/// `n` keys in order between `lo` and `hi`, spread out so that they stay
/// short: the middle one first, then each half the same way.
pub fn keys_between(lo: &str, hi: Option<&str>, n: usize) -> Option<Vec<String>> {
    if n == 0 {
        return Some(Vec::new());
    }
    let mid = key_between(lo, hi)?;
    let before = n / 2;
    let mut out = keys_between(lo, Some(&mid), before)?;
    let after = keys_between(&mid, hi, n - 1 - before)?;
    out.push(mid);
    out.extend(after);
    Some(out)
}

/// A value of a list property that is switched on, with its position (`""`
/// for an entry written before lists kept their order).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListEntry {
    pub value: String,
    pub pos: String,
}

impl ListEntry {
    pub fn new(value: impl Into<String>, pos: impl Into<String>) -> Self {
        ListEntry {
            value: value.into(),
            pos: pos.into(),
        }
    }
}

/// Sort entries into list order: by position, then by value, both in byte
/// order.
pub fn sort_entries(entries: &mut [ListEntry]) {
    entries.sort_by(|a, b| a.pos.cmp(&b.pos).then_with(|| a.value.cmp(&b.value)));
}

/// The edits that turn a list into another.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ListPlan {
    /// Values to switch off.
    pub remove: Vec<String>,
    /// Values to switch on, if they are off, and to give this position.
    pub place: Vec<ListEntry>,
}

/// Indices into `seq` that form its longest increasing subsequence.
fn increasing_run(seq: &[usize]) -> Vec<bool> {
    let mut tails: Vec<usize> = Vec::new();
    let mut prev: Vec<Option<usize>> = vec![None; seq.len()];
    for i in 0..seq.len() {
        let j = tails.partition_point(|&t| seq[t] < seq[i]);
        prev[i] = j.checked_sub(1).map(|k| tails[k]);
        if j == tails.len() {
            tails.push(i);
        } else {
            tails[j] = i;
        }
    }
    let mut keep = vec![false; seq.len()];
    let mut at = tails.last().copied();
    while let Some(i) = at {
        keep[i] = true;
        at = prev[i];
    }
    keep
}

/// The edits that make the list `want`, given the entries that are on now.
///
/// Values not in `want` are switched off. If the values that stay are
/// already in `want`'s order and nothing is added, that is all, so reading
/// back a list in the order it has makes no edits. Otherwise the longest run
/// of values that are already in order keeps its positions, and the rest
/// get positions between their neighbours. When there is no room, as
/// between two values that were inserted at the same place at the same time
/// or between entries without positions, every value is given a new
/// position. Duplicates in `want` count once.
pub fn plan_list(current: &[ListEntry], want: &[String]) -> ListPlan {
    let mut current = current.to_vec();
    sort_entries(&mut current);
    let mut wanted: Vec<&str> = Vec::with_capacity(want.len());
    for w in want {
        if !wanted.contains(&w.as_str()) {
            wanted.push(w);
        }
    }
    let mut plan = ListPlan::default();
    for e in &current {
        if !wanted.contains(&e.value.as_str()) {
            plan.remove.push(e.value.clone());
        }
    }
    let kept: Vec<&ListEntry> = current
        .iter()
        .filter(|e| wanted.contains(&e.value.as_str()))
        .collect();
    if kept.len() == wanted.len() && kept.iter().zip(&wanted).all(|(e, w)| e.value == *w) {
        return plan;
    }

    // Where each wanted value is in the current list, if it is there.
    let index: Vec<Option<usize>> = wanted
        .iter()
        .map(|w| kept.iter().position(|e| e.value == *w))
        .collect();
    let seq: Vec<usize> = index.iter().flatten().copied().collect();
    let run = increasing_run(&seq);
    let mut anchor = vec![false; wanted.len()];
    let mut k = 0;
    for (i, at) in index.iter().enumerate() {
        if at.is_some() {
            anchor[i] = run[k];
            k += 1;
        }
    }

    let mut place: Vec<ListEntry> = Vec::new();
    let mut lo = String::new();
    let mut i = 0;
    let mut room = true;
    while i < wanted.len() {
        if anchor[i] {
            lo = kept[index[i].expect("anchors are kept")].pos.clone();
            i += 1;
            continue;
        }
        let j = (i..wanted.len())
            .find(|&j| anchor[j])
            .unwrap_or(wanted.len());
        let hi = (j < wanted.len()).then(|| kept[index[j].expect("anchor")].pos.as_str());
        match keys_between(&lo, hi, j - i) {
            Some(keys) => {
                for (w, pos) in wanted[i..j].iter().zip(keys) {
                    place.push(ListEntry::new(*w, pos));
                }
            }
            None => {
                room = false;
                break;
            }
        }
        i = j;
    }
    if !room {
        let keys = keys_between("", None, wanted.len()).expect("the whole range has room");
        place = wanted
            .iter()
            .zip(keys)
            .filter(|(w, pos)| !kept.iter().any(|e| e.value == **w && e.pos == *pos))
            .map(|(w, pos)| ListEntry::new(*w, pos))
            .collect();
    }
    plan.place = place;
    plan
}

/// Stands in for a missing position when ordering frontmatter keys. It
/// sorts after every key `key_between` makes and is not a valid key, so a
/// plan that would need a key next to it gives every key a new position.
const UNPLACED: &str = "~";

fn key_pos(e: &ListEntry) -> &str {
    if e.pos.is_empty() {
        UNPLACED
    } else {
        &e.pos
    }
}

/// Sort frontmatter keys into file order: keys with a position by
/// position, then keys without one by name. `id` is not part of this; hosts
/// write it first.
///
/// Unlike list values, a key without a position goes last. Docs from before
/// keys kept their order have none, so they read sorted by name, as they
/// were written; a key added later by a client that does not place it
/// lands at the end.
pub fn sort_keys(entries: &mut [ListEntry]) {
    entries.sort_by(|a, b| {
        key_pos(a)
            .cmp(key_pos(b))
            .then_with(|| a.value.cmp(&b.value))
    });
}

/// The positions to set so that the keys `current` (each with its position,
/// `""` for none) read in the order `want`, as `plan_list` does for list
/// values. Keys in `want` that are not in `current` are placed too. Reading
/// back keys in the order they already have sets nothing.
pub fn plan_keys(current: &[ListEntry], want: &[String]) -> Vec<ListEntry> {
    let current: Vec<ListEntry> = current
        .iter()
        .map(|e| ListEntry::new(e.value.as_str(), key_pos(e)))
        .collect();
    plan_list(&current, want).place
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(pairs: &[(&str, &str)]) -> Vec<ListEntry> {
        pairs.iter().map(|(v, p)| ListEntry::new(*v, *p)).collect()
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// The list after applying `plan` to `current`.
    fn apply(current: &[ListEntry], plan: &ListPlan) -> Vec<String> {
        let mut out: Vec<ListEntry> = current
            .iter()
            .filter(|e| !plan.remove.contains(&e.value))
            .filter(|e| !plan.place.iter().any(|p| p.value == e.value))
            .cloned()
            .collect();
        out.extend(plan.place.iter().cloned());
        sort_entries(&mut out);
        out.into_iter().map(|e| e.value).collect()
    }

    #[test]
    fn keys_sort_between_their_bounds() {
        assert_eq!(key_between("", None).as_deref(), Some("V"));
        assert_eq!(key_between("V", Some("W")).as_deref(), Some("VV"));
        assert_eq!(key_between("", Some("1")).as_deref(), Some("0V"));
        assert_eq!(key_between("V", None).as_deref(), Some("l"));
        let mut lo = String::new();
        let mut hi: Option<String> = None;
        // Repeated inserts at the front, at the back and in the middle.
        for i in 0..300 {
            let k = key_between(&lo, hi.as_deref()).unwrap();
            assert!(valid_key(&k), "{k}");
            assert!(lo.as_str() < k.as_str(), "{lo} < {k}");
            if let Some(h) = &hi {
                assert!(k.as_str() < h.as_str(), "{k} < {h}");
            }
            match i % 3 {
                0 => lo = k,
                1 => hi = Some(k),
                _ => {}
            }
        }
    }

    #[test]
    fn no_key_without_room() {
        assert_eq!(key_between("V", Some("V")), None);
        assert_eq!(key_between("W", Some("V")), None);
        assert_eq!(key_between("", Some("")), None);
        assert_eq!(key_between("V0", None), None);
        assert_eq!(key_between("ä", None), None);
    }

    #[test]
    fn many_keys_stay_short() {
        let keys = keys_between("", None, 1000).unwrap();
        assert!(keys.windows(2).all(|w| w[0] < w[1]));
        assert!(keys.iter().all(|k| k.len() <= 3), "{keys:?}");
        assert_eq!(keys_between("", None, 2).unwrap(), ["G", "V"]);
    }

    #[test]
    fn new_list_gets_positions_in_order() {
        let want = strings(&["Smith", "Adams", "Lee"]);
        let plan = plan_list(&[], &want);
        assert!(plan.remove.is_empty());
        assert_eq!(apply(&[], &plan), want);
    }

    #[test]
    fn unchanged_order_makes_no_edits() {
        let cur = entries(&[("b", "G"), ("a", "V")]);
        assert_eq!(plan_list(&cur, &strings(&["b", "a"])), ListPlan::default());
        // Old entries without positions, read in sorted order.
        let old = entries(&[("b", ""), ("a", "")]);
        assert_eq!(plan_list(&old, &strings(&["a", "b"])), ListPlan::default());
        // Removing only switches off.
        let plan = plan_list(&cur, &strings(&["a"]));
        assert_eq!(plan.remove, ["b"]);
        assert!(plan.place.is_empty());
    }

    #[test]
    fn a_move_changes_one_position() {
        let want = strings(&["a", "b", "c", "d"]);
        let plan = plan_list(&[], &want);
        let cur = plan.place.clone();
        let moved = strings(&["a", "c", "d", "b"]);
        let plan = plan_list(&cur, &moved);
        assert_eq!(plan.place.len(), 1, "{plan:?}");
        assert_eq!(plan.place[0].value, "b");
        assert_eq!(apply(&cur, &plan), moved);
    }

    #[test]
    fn insert_between_and_at_the_ends() {
        let cur = plan_list(&[], &strings(&["a", "c"])).place;
        let want = strings(&["start", "a", "b", "c", "end"]);
        let plan = plan_list(&cur, &want);
        assert_eq!(plan.place.len(), 3);
        assert_eq!(apply(&cur, &plan), want);
    }

    #[test]
    fn old_entries_get_positions_only_when_needed() {
        let old = entries(&[("a", ""), ("b", "")]);
        // Adding at the end leaves them alone.
        let plan = plan_list(&old, &strings(&["a", "b", "c"]));
        assert_eq!(plan.place.len(), 1);
        assert_eq!(apply(&old, &plan), ["a", "b", "c"]);
        // A reorder or an insert before them gives every value a position.
        let plan = plan_list(&old, &strings(&["b", "a"]));
        assert_eq!(plan.place.len(), 2);
        assert_eq!(apply(&old, &plan), ["b", "a"]);
        let plan = plan_list(&old, &strings(&["z", "a", "b"]));
        assert_eq!(apply(&old, &plan), ["z", "a", "b"]);
    }

    #[test]
    fn same_place_inserts_are_ordered_by_value_and_can_be_split() {
        // Two devices inserted after `a` at once: same key, value decides.
        let mut cur = entries(&[("a", "G"), ("y", "O"), ("x", "O"), ("c", "V")]);
        sort_entries(&mut cur);
        let order: Vec<&str> = cur.iter().map(|e| e.value.as_str()).collect();
        assert_eq!(order, ["a", "x", "y", "c"]);
        // Putting something between the two needs new positions all round.
        let want = strings(&["a", "x", "new", "y", "c"]);
        let plan = plan_list(&cur, &want);
        assert_eq!(apply(&cur, &plan), want);
    }

    #[test]
    fn duplicates_and_bad_positions() {
        let plan = plan_list(&[], &strings(&["a", "a", "b"]));
        assert_eq!(apply(&[], &plan), ["a", "b"]);
        let cur = entries(&[("a", "ä"), ("b", "V0")]);
        let plan = plan_list(&cur, &strings(&["b", "c", "a"]));
        assert_eq!(apply(&cur, &plan), ["b", "c", "a"]);
    }

    #[test]
    fn random_plans_reach_their_target() {
        // A small deterministic generator: no extra dependency.
        let mut s: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = |n: usize| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % n as u64) as usize
        };
        let pool = ["a", "b", "c", "d", "e", "f", "g", "h"];
        let mut cur: Vec<ListEntry> = Vec::new();
        for _ in 0..2000 {
            let n = next(7);
            let mut want: Vec<String> = Vec::new();
            for _ in 0..n {
                want.push(pool[next(pool.len())].to_string());
            }
            if next(5) == 0 {
                // Entries without positions, or tied positions.
                cur = pool[..next(5)]
                    .iter()
                    .map(|v| ListEntry::new(*v, if next(2) == 0 { "" } else { "V" }))
                    .collect();
            }
            let plan = plan_list(&cur, &want);
            let mut expect: Vec<String> = Vec::new();
            for w in &want {
                if !expect.contains(w) {
                    expect.push(w.clone());
                }
            }
            let mut next_cur: Vec<ListEntry> = cur
                .iter()
                .filter(|e| expect.contains(&e.value))
                .filter(|e| !plan.place.iter().any(|p| p.value == e.value))
                .cloned()
                .collect();
            next_cur.extend(plan.place.iter().cloned());
            sort_entries(&mut next_cur);
            let got: Vec<String> = next_cur.iter().map(|e| e.value.clone()).collect();
            assert_eq!(got, expect, "from {cur:?} to {want:?}: {plan:?}");
            // Reading it back makes no edits.
            let again = plan_list(&next_cur, &expect);
            assert_eq!(again, ListPlan::default());
            cur = next_cur;
        }
    }

    #[test]
    fn keys_without_positions_go_last_by_name() {
        let mut e = entries(&[("b", ""), ("z", "V"), ("a", ""), ("y", "k")]);
        sort_keys(&mut e);
        let names: Vec<&str> = e.iter().map(|e| e.value.as_str()).collect();
        assert_eq!(names, ["z", "y", "a", "b"]);
    }

    /// The key order after applying `place` to `current`.
    fn apply_keys(current: &[ListEntry], place: &[ListEntry]) -> Vec<String> {
        let mut out: Vec<ListEntry> = current
            .iter()
            .filter(|e| !place.iter().any(|p| p.value == e.value))
            .cloned()
            .collect();
        out.extend(place.iter().cloned());
        sort_keys(&mut out);
        out.into_iter().map(|e| e.value).collect()
    }

    #[test]
    fn plan_keys_orders_and_leaves_sorted_old_docs_alone() {
        // Old doc read in its sorted order: nothing to do.
        let old = entries(&[("a", ""), ("b", ""), ("c", "")]);
        assert!(plan_keys(&old, &strings(&["a", "b", "c"])).is_empty());
        // The file has another order: every key gets a position.
        let want = strings(&["c", "a", "b"]);
        let place = plan_keys(&old, &want);
        assert_eq!(place.len(), 3);
        assert_eq!(apply_keys(&old, &place), want);
        // Placed keys, one new key at the end: only that key is placed.
        let placed: Vec<ListEntry> = place.clone();
        let want = strings(&["c", "a", "b", "d"]);
        let more = plan_keys(&placed, &want);
        assert_eq!(more.len(), 1);
        assert_eq!(more[0].value, "d");
        assert_eq!(apply_keys(&placed, &more), want);
        // A new key without a position, added by another client, reads last
        // and a file in that order needs nothing.
        let mut with_new = placed.clone();
        with_new.push(ListEntry::new("e", ""));
        assert!(plan_keys(&with_new, &strings(&["c", "a", "b", "e"])).is_empty());
    }
}
