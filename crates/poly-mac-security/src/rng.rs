//! Cryptographically secure random bytes helper backed by [`poly_random::Csprng`].

use poly_random::Csprng;

/// CSPRNG wrapper for `SecRandomCopyBytes` and ephemeral key generation.
#[derive(Debug)]
pub struct SecRng {
    inner: Csprng,
}

impl Default for SecRng {
    fn default() -> Self {
        Self::new()
    }
}

impl SecRng {
    /// Create an unseeded generator. Call [`mix`](Self::mix) or
    /// [`add_entropy`](Self::add_entropy) before generating secrets.
    pub const fn new() -> Self {
        Self { inner: Csprng::new() }
    }

    /// Create a generator seeded from caller-supplied entropy.
    pub fn from_seed(seed: &[u8]) -> Self {
        let mut rng = Self::new();
        let bits = (seed.len().saturating_mul(8)).min(u32::MAX as usize) as u32;
        rng.inner.add_entropy(seed, bits);
        rng
    }

    /// Mix additional material into the generator state without crediting entropy.
    pub fn mix(&mut self, data: &[u8]) {
        self.inner.mix(data);
    }

    /// Mix additional entropy and credit `bits` of entropy.
    pub fn add_entropy(&mut self, data: &[u8], bits: u32) {
        self.inner.add_entropy(data, bits);
    }

    /// Whether the generator has been credited with at least 256 bits of entropy.
    pub fn ready(&self) -> bool {
        self.inner.ready()
    }

    /// Fill `out` with pseudorandom bytes.
    pub fn fill_bytes(&mut self, out: &mut [u8]) {
        self.inner.fill(out);
    }
}
