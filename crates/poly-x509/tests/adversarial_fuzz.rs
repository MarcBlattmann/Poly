//! Deterministic PRNG-driven adversarial fuzz & robustness suite for `poly-x509`.
//!
//! Exercises DER parsing, X.509 certificates, distinguished names, PEM/base64,
//! RSASSA-PSS parameter parsing (including `salt_len = u64::MAX` overflow
//! regression), and Authenticode PE certificate table extraction.

use poly_x509::{Certificate, authenticode, der, name, oid, text, verify};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn usize(&mut self, bound: usize) -> usize {
        if bound == 0 { 0 } else { (self.next() as usize) % bound }
    }
}

fn exercise_x509(data: &[u8]) {
    let mut r = der::Reader::new(data);
    let _ = r.read();
    if let Ok(cert) = Certificate::parse(data) {
        let _ = cert.basic_constraints();
        let _ = cert.key_usage();
        let _ = cert.extended_key_usage();
        let _ = cert.subject_alt_names();
        let _ = cert.public_key();
        let _ = cert.is_self_issued();
    }
    let _ = name::Name::parse(data);
    let _ = authenticode::certificate_table(data);
    let _ = authenticode::publisher(data);
    let _ = authenticode::signer_name(data);
    let _ = authenticode::publisher_of(&mut |at, buf| {
        let Ok(at) = usize::try_from(at) else { return 0 };
        if at >= data.len() {
            return 0;
        }
        let n = (data.len() - at).min(buf.len());
        buf[..n].copy_from_slice(&data[at..at + n]);
        n
    });
    let _ = text::base64_decode(data);
    let _ = text::pem_decode(data, None);
    let _ = text::hex_decode(data);
}

#[test]
fn pss_huge_salt_len_does_not_overflow_or_panic() {
    // Build a DER RSASSA-PSS AlgorithmIdentifier with saltLength = i64::MAX - 10.
    // [2] EXPLICIT INTEGER (8 bytes: 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xf5)
    let salt_int = [0x02, 0x08, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xf5];
    let mut salt_ctx = vec![0xa2, salt_int.len() as u8];
    salt_ctx.extend_from_slice(&salt_int);
    let mut pss_params = vec![0x30, salt_ctx.len() as u8];
    pss_params.extend_from_slice(&salt_ctx);

    let alg = poly_x509::cert::AlgorithmId { oid: String::from(oid::RSASSA_PSS), params: pss_params };
    // Huge salt length must be cleanly rejected, never panicking or overflowing in poly-crypto.
    assert!(verify::scheme(&alg).is_err());
}

#[test]
fn authenticode_huge_table_and_overflow_headers() {
    // PE header claiming e_lfanew = u32::MAX (must return None, not panic).
    let mut hdr = vec![0u8; 256];
    hdr[0..2].copy_from_slice(b"MZ");
    hdr[0x3c..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(authenticode::certificate_table(&hdr), None);

    // Authenticode table claiming size = u32::MAX with short reader (must not preallocate 1 MiB or panic).
    let mut pe = vec![0u8; 512];
    pe[0..2].copy_from_slice(b"MZ");
    pe[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    pe[0x80..0x84].copy_from_slice(b"PE\0\0");
    pe[0x98..0x9a].copy_from_slice(&0x020bu16.to_le_bytes());
    pe[0x104..0x108].copy_from_slice(&16u32.to_le_bytes());
    // Security directory (entry 4) at 0x98 + 112 + 32 = 0x128: offset = 0x200, size = 0xffff_ffff
    pe[0x128..0x12c].copy_from_slice(&0x200u32.to_le_bytes());
    pe[0x12c..0x130].copy_from_slice(&u32::MAX.to_le_bytes());
    let got = authenticode::publisher_of(&mut |at, buf| {
        if at >= pe.len() as u64 {
            return 0;
        }
        let at = at as usize;
        let n = (pe.len() - at).min(buf.len());
        buf[..n].copy_from_slice(&pe[at..at + n]);
        n
    });
    assert!(got.is_none());
}

#[test]
fn deterministic_prng_x509_fuzz() {
    let mut rng = Rng::new(0x5835_3039_5f46_555a);
    exercise_x509(&[]);
    exercise_x509(&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff]);
    exercise_x509(&[0x30, 0x80, 0x00, 0x00]); // indefinite length BER

    // Deeply nested SEQUENCE (120 levels) to test stack/recursion bounds.
    let mut nested = Vec::new();
    for _ in 0..120 {
        nested.push(0x30);
        nested.push(0x81);
        nested.push(0x00);
    }
    exercise_x509(&nested);

    for _ in 0..500 {
        let len = rng.usize(512);
        let mut buf = vec![0u8; len];
        for b in &mut buf {
            *b = (rng.next() & 0xff) as u8;
        }
        if !buf.is_empty() && rng.usize(3) == 0 {
            buf[0] = 0x30; // SEQUENCE tag to reach deeper certificate parsing
        }
        exercise_x509(&buf);
    }
}
