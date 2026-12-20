//! ChaCha20-based PRNG (`arc4random` family), the POSIX/BSD LCG (`rand` /
//! `rand_r` / `srand`), and RFC 4122 version 4 UUID generation.
//!
//! No OS calls live here: callers supply entropy slices to [`Arc4State`].

/// ChaCha20 state backing `arc4random`, `arc4random_buf`, and
/// `arc4random_uniform`.
#[derive(Clone, Debug)]
pub struct Arc4State {
    key: [u32; 8],
    nonce: [u32; 3],
    counter: u32,
    buf: [u8; 64],
    pos: usize,
    seeded: bool,
}

const CHACHA_SIGMA: [u32; 4] = [0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574];

impl Default for Arc4State {
    fn default() -> Self {
        Self::new()
    }
}

impl Arc4State {
    /// Creates an unseeded generator state.
    pub const fn new() -> Self {
        Self { key: [0; 8], nonce: [0; 3], counter: 0, buf: [0; 64], pos: 64, seeded: false }
    }

    /// Creates a generator seeded from `entropy`.
    pub fn from_seed(entropy: &[u8]) -> Self {
        let mut s = Self::new();
        s.seed(entropy);
        s
    }

    /// Returns whether [`Self::seed`] or [`Self::reseed`] has been called.
    pub const fn is_seeded(&self) -> bool {
        self.seeded
    }

    /// Replaces the state using `entropy`.
    pub fn seed(&mut self, entropy: &[u8]) {
        let mut material = [0u8; 44];
        absorb_entropy(&mut material, entropy);
        self.load_material(&material);
        self.counter = 0;
        self.pos = 64;
        self.seeded = true;
    }

    /// Mixes new `entropy` into the existing state (used after `fork` or
    /// periodic reseeding) so subsequent output diverges from prior streams.
    pub fn reseed(&mut self, entropy: &[u8]) {
        let mut material = [0u8; 44];
        if self.seeded {
            self.fill_bytes(&mut material);
        }
        absorb_entropy(&mut material, entropy);
        self.load_material(&material);
        self.counter = 0;
        self.pos = 64;
        self.seeded = true;
    }

    fn load_material(&mut self, material: &[u8; 44]) {
        for (i, word) in self.key.iter_mut().enumerate() {
            let off = i * 4;
            *word = u32::from_le_bytes([material[off], material[off + 1], material[off + 2], material[off + 3]]);
        }
        for (i, word) in self.nonce.iter_mut().enumerate() {
            let off = 32 + i * 4;
            *word = u32::from_le_bytes([material[off], material[off + 1], material[off + 2], material[off + 3]]);
        }
    }

    fn refill(&mut self) {
        self.buf = chacha20_block(&self.key, self.counter, &self.nonce);
        self.pos = 0;
        let (next, wrapped) = self.counter.overflowing_add(1);
        self.counter = next;
        if wrapped {
            let (n0, c0) = self.nonce[0].overflowing_add(1);
            self.nonce[0] = n0;
            if c0 {
                self.nonce[1] = self.nonce[1].wrapping_add(1);
            }
        }
    }

    /// Fills `out` with pseudorandom bytes of any length.
    pub fn fill_bytes(&mut self, out: &mut [u8]) {
        let mut written = 0;
        while written < out.len() {
            if self.pos >= 64 {
                self.refill();
            }
            let avail = 64 - self.pos;
            let take = avail.min(out.len() - written);
            out[written..written + take].copy_from_slice(&self.buf[self.pos..self.pos + take]);
            self.pos += take;
            written += take;
        }
    }

    /// Raw-pointer equivalent of `arc4random_buf(buf, n)`.
    ///
    /// When `n == 0`, nothing is written and `buf` may be null.
    ///
    /// # Safety
    /// If `n > 0`, `buf` must be valid for writes of `n` bytes.
    pub unsafe fn fill_bytes_raw(&mut self, buf: *mut u8, n: usize) {
        if n == 0 {
            return;
        }
        // SAFETY: the caller guarantees `buf` is valid for `n` bytes when `n > 0`.
        let slice = unsafe { core::slice::from_raw_parts_mut(buf, n) };
        self.fill_bytes(slice);
    }

    /// Returns a uniformly distributed `u32` across the full 32-bit range.
    pub fn next_u32(&mut self) -> u32 {
        let mut b = [0u8; 4];
        self.fill_bytes(&mut b);
        u32::from_le_bytes(b)
    }

    /// `arc4random_uniform(upper_bound)`: returns a value uniformly distributed
    /// in `[0, upper_bound)` without modulo bias. Bounds `0` and `1` return `0`.
    pub fn uniform(&mut self, upper_bound: u32) -> u32 {
        if upper_bound < 2 {
            return 0;
        }
        // 2^32 % upper_bound == (-upper_bound) % upper_bound in 32-bit modular arithmetic.
        let min = upper_bound.wrapping_neg() % upper_bound;
        loop {
            let r = self.next_u32();
            if r >= min {
                return r % upper_bound;
            }
        }
    }
}

fn absorb_entropy(material: &mut [u8; 44], entropy: &[u8]) {
    if entropy.is_empty() {
        return;
    }
    // XOR entropy across the 44-byte key+nonce buffer, running a ChaCha20
    // mixing step after each full block so arbitrary-length entropy contributes
    // to every bit of the state.
    let mut i = 0;
    let mut round = 0u32;
    while i < entropy.len() {
        let mut j = 0;
        while j < material.len() && i < entropy.len() {
            material[j] ^= entropy[i];
            j += 1;
            i += 1;
        }
        mix_material(material, round);
        round = round.wrapping_add(1);
    }
}

fn mix_material(material: &mut [u8; 44], counter: u32) {
    let mut key = [0u32; 8];
    let mut nonce = [0u32; 3];
    for (i, w) in key.iter_mut().enumerate() {
        let off = i * 4;
        *w = u32::from_le_bytes([material[off], material[off + 1], material[off + 2], material[off + 3]]);
    }
    for (i, w) in nonce.iter_mut().enumerate() {
        let off = 32 + i * 4;
        *w = u32::from_le_bytes([material[off], material[off + 1], material[off + 2], material[off + 3]]);
    }
    let block = chacha20_block(&key, counter, &nonce);
    for (m, b) in material.iter_mut().zip(block.iter()) {
        *m ^= *b;
    }
}

#[inline]
fn quarter_round(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = s[d].rotate_left(16);

    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = s[b].rotate_left(12);

    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = s[d].rotate_left(8);

    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = s[b].rotate_left(7);
}

fn chacha20_block(key: &[u32; 8], counter: u32, nonce: &[u32; 3]) -> [u8; 64] {
    let initial = [
        CHACHA_SIGMA[0],
        CHACHA_SIGMA[1],
        CHACHA_SIGMA[2],
        CHACHA_SIGMA[3],
        key[0],
        key[1],
        key[2],
        key[3],
        key[4],
        key[5],
        key[6],
        key[7],
        counter,
        nonce[0],
        nonce[1],
        nonce[2],
    ];
    let mut x = initial;
    for _ in 0..10 {
        quarter_round(&mut x, 0, 4, 8, 12);
        quarter_round(&mut x, 1, 5, 9, 13);
        quarter_round(&mut x, 2, 6, 10, 14);
        quarter_round(&mut x, 3, 7, 11, 15);
        quarter_round(&mut x, 0, 5, 10, 15);
        quarter_round(&mut x, 1, 6, 11, 12);
        quarter_round(&mut x, 2, 7, 8, 13);
        quarter_round(&mut x, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        let word = x[i].wrapping_add(initial[i]).to_le_bytes();
        out[i * 4..i * 4 + 4].copy_from_slice(&word);
    }
    out
}

/// Classic Park-Miller LCG matching Darwin's `rand`, `rand_r`, and `srand`.
///
/// Outputs values in `[0, RAND_MAX]` where `RAND_MAX == 0x7fff_ffff`.
#[derive(Clone, Copy, Debug)]
pub struct StdRand {
    state: u32,
}

/// Darwin `RAND_MAX` (`INT32_MAX`).
pub const RAND_MAX: i32 = 0x7fff_ffff;

impl Default for StdRand {
    fn default() -> Self {
        Self::new(1)
    }
}

impl StdRand {
    /// Creates a generator initialized with `seed`.
    pub const fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    /// Sets the generator seed (`srand`).
    pub fn srand(&mut self, seed: u32) {
        self.state = seed;
    }

    /// Returns the next pseudorandom value in `[0, RAND_MAX]` (`rand`).
    pub fn rand(&mut self) -> i32 {
        Self::rand_r(&mut self.state)
    }

    /// Re-entrant Park-Miller LCG (`rand_r`) using Schrage's method to avoid
    /// 32-bit overflow.
    pub fn rand_r(ctx: &mut u32) -> i32 {
        // Seed 0 is a fixed point of the multiplicative LCG; Darwin remaps it.
        if *ctx == 0 {
            *ctx = 123_459_876;
        }
        let hi = u64::from(*ctx) / 127_773;
        let lo = u64::from(*ctx) % 127_773;
        let mut x = 16_807_i64 * (lo as i64) - 2_836_i64 * (hi as i64);
        if x <= 0 {
            x += 0x7fff_ffff;
        }
        *ctx = x as u32;
        (x & 0x7fff_ffff) as i32
    }
}

/// An RFC 4122 128-bit UUID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Uuid([u8; 16]);

impl Uuid {
    /// Wraps raw UUID bytes.
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// Generates an RFC 4122 version 4 (random) UUID using `rng`.
    pub fn generate_v4(rng: &mut Arc4State) -> Self {
        let mut bytes = [0u8; 16];
        rng.fill_bytes(&mut bytes);
        // Set version 4 (0100xxxx) in byte 6.
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        // Set RFC 4122 variant (10xxxxxx) in byte 8.
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        Self(bytes)
    }

    /// Borrows the raw 16 bytes.
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// Returns the raw 16 bytes.
    pub const fn into_bytes(self) -> [u8; 16] {
        self.0
    }

    /// Formats the UUID in lowercase canonical `8-4-4-4-12` form.
    pub fn format_lower(&self, out: &mut [u8; 36]) {
        self.format_with_table(out, b"0123456789abcdef");
    }

    /// Formats the UUID in uppercase canonical `8-4-4-4-12` form.
    pub fn format_upper(&self, out: &mut [u8; 36]) {
        self.format_with_table(out, b"0123456789ABCDEF");
    }

    fn format_with_table(&self, out: &mut [u8; 36], hex: &[u8; 16]) {
        let mut pos = 0;
        for (i, &b) in self.0.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                out[pos] = b'-';
                pos += 1;
            }
            out[pos] = hex[(b >> 4) as usize];
            out[pos + 1] = hex[(b & 0x0f) as usize];
            pos += 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chacha20_rfc8439_vector() {
        let key =
            [0x0302_0100, 0x0706_0504, 0x0b0a_0908, 0x0f0e_0d0c, 0x1312_1110, 0x1716_1514, 0x1b1a_1918, 0x1f1e_1d1c];
        let nonce = [0x0900_0000, 0x4a00_0000, 0x0000_0000];
        let block = chacha20_block(&key, 1, &nonce);
        assert_eq!(
            &block[..16],
            &[0x10, 0xf1, 0xe7, 0xe4, 0xd1, 0x3b, 0x59, 0x15, 0x50, 0x0f, 0xdd, 0x1f, 0xa3, 0x20, 0x71, 0xc4,]
        );
    }

    #[test]
    fn arc4_fill_bytes_and_guards() {
        let mut rng = Arc4State::from_seed(b"test entropy seed 0123456789abcdef");
        // Zero-length call accepts null pointer.
        // SAFETY: n is 0 so fill_bytes_raw does not dereference the pointer.
        unsafe { rng.fill_bytes_raw(core::ptr::null_mut(), 0) };

        let mut buf = [0xAAu8; 100];
        rng.fill_bytes(&mut buf[10..90]);
        assert!(buf[..10].iter().all(|&b| b == 0xAA));
        assert!(buf[90..].iter().all(|&b| b == 0xAA));
        assert!(buf[10..90].iter().any(|&b| b != 0xAA));

        let mut other = [0u8; 80];
        rng.fill_bytes(&mut other);
        assert_ne!(&buf[10..90], &other[..]);
    }

    #[test]
    fn arc4_reseed_diverges() {
        let mut parent = Arc4State::from_seed(b"shared-initial-seed");
        let mut child = parent.clone();
        child.reseed(b"fork-child-entropy");

        let mut p = [0u8; 32];
        let mut c = [0u8; 32];
        parent.fill_bytes(&mut p);
        child.fill_bytes(&mut c);
        assert_ne!(p, c);
    }

    #[test]
    fn arc4_uniform_bounds_and_distribution() {
        let mut rng = Arc4State::from_seed(b"uniform-distribution-seed");
        assert_eq!(rng.uniform(0), 0);
        assert_eq!(rng.uniform(1), 0);

        for upper in 2..=300 {
            let v = rng.uniform(upper);
            assert!(v < upper);
        }

        let mut counts = [0u32; 3];
        for _ in 0..30_000 {
            let v = rng.uniform(3);
            counts[v as usize] += 1;
        }
        for c in counts {
            assert!((9_000..=11_000).contains(&c), "unexpected count: {c}");
        }

        assert!(rng.uniform(0x8000_0001) < 0x8000_0001);
        assert!(rng.uniform(u32::MAX) < u32::MAX);
    }

    #[test]
    fn std_rand_sequence_and_range() {
        let mut r1 = StdRand::new(42);
        let mut r2 = StdRand::new(42);
        for _ in 0..100 {
            let v1 = r1.rand();
            let v2 = r2.rand();
            assert_eq!(v1, v2);
            assert!((0..=RAND_MAX).contains(&v1));
        }

        let mut zero = 0u32;
        let first = StdRand::rand_r(&mut zero);
        assert!((0..=RAND_MAX).contains(&first));
        assert_ne!(zero, 0);
    }

    #[test]
    fn uuid_v4_bits_and_format() {
        let mut rng = Arc4State::from_seed(b"uuid-seed-material");
        let u = Uuid::generate_v4(&mut rng);
        let b = u.as_bytes();
        assert_eq!(b[6] & 0xf0, 0x40);
        assert_eq!(b[8] & 0xc0, 0x80);

        let mut lower = [0u8; 36];
        u.format_lower(&mut lower);
        assert_eq!(lower[8], b'-');
        assert_eq!(lower[13], b'-');
        assert_eq!(lower[14], b'4');
        assert_eq!(lower[18], b'-');
        assert_eq!(lower[23], b'-');

        let mut upper = [0u8; 36];
        u.format_upper(&mut upper);
        assert_eq!(upper[14], b'4');
        for (&l, &up) in lower.iter().zip(upper.iter()) {
            assert_eq!(l.to_ascii_uppercase(), up);
        }
    }
}
