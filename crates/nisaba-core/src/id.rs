//! Record ids.

use std::sync::Mutex;

/// Crockford base 32 in lower case. Its ASCII order matches its numeric
/// order, so ids sort by creation time.
const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// Length of an id: 10 characters of time and 8 of randomness.
pub const ID_LEN: usize = 18;

const RANDOM_BITS: u32 = 40;
const RANDOM_MAX: u64 = (1 << RANDOM_BITS) - 1;

/// Last id handed out by [`new_id`] in this process, as (time, random).
static LAST: Mutex<(u64, u64)> = Mutex::new((0, 0));

/// A new record id, such as `01kbx7n2k8q3vd5wz2`.
///
/// The first 10 characters are the time in milliseconds since 1970 (48 bits,
/// good until the year 10889), the last 8 are 40 random bits. Within one
/// process ids are strictly increasing: an id made in the same millisecond as
/// the previous one takes the previous random part plus one, as in monotonic
/// ULIDs. Ids from different devices collide only if they are made in the
/// same millisecond and draw the same 40 bits.
///
/// Uses the system clock and the OS random source. On
/// `wasm32-unknown-unknown` that is `Date.now()` and `crypto.getRandomValues`.
pub fn new_id() -> String {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let (mut ms, mut rand) = (now_ms(), fresh_random());
    if ms <= last.0 {
        ms = last.0;
        rand = last.1 + 1;
        if rand > RANDOM_MAX {
            ms += 1;
            rand = fresh_random();
        }
    }
    *last = (ms, rand);
    encode(ms, rand)
}

fn fresh_random() -> u64 {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes[3..]).expect("no random source available");
    // Leave headroom so the monotonic increment rarely overflows.
    u64::from_be_bytes(bytes) & (RANDOM_MAX >> 1)
}

/// Build an id from a timestamp and 5 random bytes, without the monotonic
/// step of [`new_id`].
pub fn new_id_from(ms: u64, random: [u8; 5]) -> String {
    let mut bytes = [0u8; 8];
    bytes[3..].copy_from_slice(&random);
    encode(ms, u64::from_be_bytes(bytes))
}

fn encode(ms: u64, rand: u64) -> String {
    let mut out = String::with_capacity(ID_LEN);
    let time = ms & ((1 << 48) - 1);
    for i in (0..10).rev() {
        out.push(ALPHABET[((time >> (i * 5)) & 31) as usize] as char);
    }
    let rand = rand & RANDOM_MAX;
    for i in (0..8).rev() {
        out.push(ALPHABET[((rand >> (i * 5)) & 31) as usize] as char);
    }
    out
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn now_ms() -> u64 {
    js_sys::Date::now() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape() {
        let id = new_id();
        assert_eq!(id.len(), ID_LEN);
        assert!(id.bytes().all(|b| ALPHABET.contains(&b)));
    }

    #[test]
    fn known_values() {
        assert_eq!(new_id_from(0, [0; 5]), "000000000000000000");
        assert_eq!(new_id_from((1 << 48) - 1, [0xff; 5]), "7zzzzzzzzzzzzzzzzz");
        assert_eq!(new_id_from(1, [0, 0, 0, 0, 1]), "000000000100000001");
    }

    #[test]
    fn sorts_by_time() {
        let a = new_id_from(1_764_000_000_000, [0xff; 5]);
        let b = new_id_from(1_764_000_000_001, [0; 5]);
        assert!(a < b);
    }

    #[test]
    fn ids_increase_within_a_process() {
        let ids: Vec<_> = (0..10_000).map(|_| new_id()).collect();
        assert!(ids.windows(2).all(|w| w[0] < w[1]));
    }
}
