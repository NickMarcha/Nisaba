//! SplitMix64: a small seeded generator, so a soak run can be repeated from
//! its seed without a dependency.

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..n`; n must not be 0.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    /// True with probability `percent` / 100.
    pub fn chance(&mut self, percent: u64) -> bool {
        self.next_u64() % 100 < percent
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    pub fn word(&mut self) -> &'static str {
        const WORDS: &[&str] = &[
            "plan", "draft", "notes", "river", "stone", "paper", "light", "north", "garden",
            "copper", "signal", "window", "harbor", "ledger", "field", "orbit",
        ];
        WORDS[self.below(WORDS.len())]
    }

    /// A line of a few words, ending in a newline.
    pub fn line(&mut self) -> String {
        let n = 2 + self.below(5);
        let words: Vec<&str> = (0..n).map(|_| self.word()).collect();
        format!("{}\n", words.join(" "))
    }
}

/// A seed from the environment, or the default.
pub fn seed_from_env(var: &str, default: u64) -> u64 {
    std::env::var(var)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

/// A number from the environment, or the default.
pub fn usize_from_env(var: &str, default: usize) -> usize {
    std::env::var(var)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}
