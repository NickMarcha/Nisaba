//! The mass-delete guard: when many files disappear from the vault at once
//! (an emptied folder, a bad git checkout, a sync tool wiping files), the
//! bridge holds the deletes back instead of sending them to the workspace,
//! until someone confirms them or restores the files.
//!
//! Only deletes the bridge sees on disk go through here. Deletes from other
//! devices already move files to `.trash/`.

use std::time::Duration;

/// When a batch of deletes counts as a mass delete. Both limits must be
/// passed: more than `files` files, and more than `percent` of the files in
/// the vault.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub files: usize,
    pub percent: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            files: 20,
            percent: 25,
        }
    }
}

/// Deletes applied within this window still count towards the next batch,
/// so a slow wipe (one file every few hundred milliseconds) is caught too.
pub const WINDOW: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    Apply,
    Pause,
}

/// Decide what to do with `pending` files that are gone from disk.
///
/// - `recent`: deletes the bridge applied within [`WINDOW`]
/// - `tracked`: files the bridge tracked before any of these deletes
/// - `paused`: whether deletes are already held back; new ones join them,
///   since they are likely part of the same accident
pub fn decide(
    pending: usize,
    recent: usize,
    tracked: usize,
    paused: bool,
    limits: Limits,
) -> Verdict {
    if pending == 0 {
        return Verdict::Apply;
    }
    if paused {
        return Verdict::Pause;
    }
    let deleting = pending + recent;
    let many = deleting > limits.files;
    let share = deleting as u128 * 100 > u128::from(limits.percent) * tracked as u128;
    if many && share {
        Verdict::Pause
    } else {
        Verdict::Apply
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: Limits = Limits {
        files: 20,
        percent: 25,
    };

    #[test]
    fn small_deletes_go_through() {
        assert_eq!(decide(3, 0, 10, false, D), Verdict::Apply);
        assert_eq!(
            decide(20, 0, 20, false, D),
            Verdict::Apply,
            "20 is not more than 20"
        );
        assert_eq!(decide(0, 0, 0, true, D), Verdict::Apply, "nothing to do");
    }

    #[test]
    fn both_limits_must_be_passed() {
        // 21 files, but only 21% of a 100-file vault.
        assert_eq!(decide(21, 0, 100, false, D), Verdict::Apply);
        // 26% of the vault, but only 13 files.
        assert_eq!(decide(13, 0, 50, false, D), Verdict::Apply);
        // 25% exactly is not more than 25%.
        assert_eq!(decide(25, 0, 100, false, D), Verdict::Apply);
        assert_eq!(decide(26, 0, 100, false, D), Verdict::Pause);
        assert_eq!(
            decide(30, 0, 30, false, D),
            Verdict::Pause,
            "an emptied folder"
        );
    }

    #[test]
    fn recent_deletes_count_towards_the_batch() {
        assert_eq!(decide(5, 0, 40, false, D), Verdict::Apply);
        assert_eq!(decide(5, 20, 40, false, D), Verdict::Pause);
    }

    #[test]
    fn new_deletes_join_paused_ones() {
        assert_eq!(decide(1, 0, 1000, true, D), Verdict::Pause);
    }

    #[test]
    fn limits_can_be_turned_off_or_made_strict() {
        let off = Limits {
            files: usize::MAX,
            percent: 100,
        };
        assert_eq!(decide(10_000, 0, 10_000, false, off), Verdict::Apply);
        let strict = Limits {
            files: 0,
            percent: 0,
        };
        assert_eq!(decide(1, 0, 1000, false, strict), Verdict::Pause);
    }
}
