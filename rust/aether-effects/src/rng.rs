//! Small seedable PRNG (splitmix64) standing in for Python's `random`.

#[derive(Debug, Clone)]
pub struct Rng {
    state: u64,
    scripted: bool,
}

impl Rng {
    pub fn seeded(seed: u64) -> Self {
        Rng { state: seed, scripted: false }
    }

    /// Seed from the wall clock (used by `Renderer::new`).
    pub fn from_time() -> Self {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        Rng::seeded(n)
    }

    /// Test mode matching the golden generator: `random()` is always 0.0 and
    /// `choice` always picks the first element.
    pub fn scripted() -> Self {
        Rng { state: 0, scripted: true }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, 1).
    pub fn random(&mut self) -> f64 {
        if self.scripted {
            return 0.0;
        }
        (self.next_u64() >> 11) as f64 * (1.0 / 9007199254740992.0)
    }

    /// Uniform index in 0..n (n >= 1).
    pub fn index(&mut self, n: usize) -> usize {
        if self.scripted || n <= 1 {
            return 0;
        }
        ((self.random() * n as f64) as usize).min(n - 1)
    }

    pub fn choice<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.index(items.len())]
    }
}
