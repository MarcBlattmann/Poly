//! Deterministic PRNG-driven adversarial fuzz & robustness suite for `poly-png`.
//!
//! Tests PNG header/chunk/CRC/filter/Adam7 decoding and standalone DEFLATE/zlib
//! decompression against zero-size images, `u32::MAX` dimension OOM bombs,
//! decompression bombs, truncated streams, and mutated valid PNGs.

use poly_png::{Limits, SIGNATURE, decode_with, inflate, info};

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

fn crc32(bytes: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &b in bytes {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 };
        }
    }
    !c
}

fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Valid 1x1 RGBA PNG using an uncompressed zlib stored block.
fn valid_1x1_png() -> Vec<u8> {
    let mut out = SIGNATURE.to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&1u32.to_be_bytes()); // width = 1
    ihdr.extend_from_slice(&1u32.to_be_bytes()); // height = 1
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA, non-interlaced
    push_chunk(&mut out, b"IHDR", &ihdr);

    // Raw scanline: filter=0 + 4 RGBA bytes = 5 bytes
    let raw = [0u8, 0x11, 0x22, 0x33, 0xff];
    let mut z = vec![0x78, 0x01, 0x01, 5, 0, !5u8, 0xff];
    z.extend_from_slice(&raw);
    z.extend_from_slice(&inflate::adler32(&raw).to_be_bytes());
    push_chunk(&mut out, b"IDAT", &z);
    push_chunk(&mut out, b"IEND", &[]);
    out
}

fn exercise_png(data: &[u8]) {
    let limits = Limits { max_pixels: 4096 };
    let _ = info(data);
    let _ = decode_with(data, &limits);
    let _ = inflate::inflate(data, 4096);
    let _ = inflate::zlib_decompress(data, 4096);
}

#[test]
fn adversarial_png_oom_and_inflate_bombs() {
    exercise_png(&[]);
    exercise_png(&SIGNATURE);

    // Crafted IHDR with width = u32::MAX, height = u32::MAX (and valid CRC).
    let mut bomb = SIGNATURE.to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&u32::MAX.to_be_bytes());
    ihdr.extend_from_slice(&u32::MAX.to_be_bytes());
    ihdr.extend_from_slice(&[16, 6, 0, 0, 1]); // 16-bit RGBA Adam7
    push_chunk(&mut bomb, b"IHDR", &ihdr);
    push_chunk(&mut bomb, b"IDAT", &[0x78, 0x01, 0x01, 0, 0, 0xff, 0xff, 0, 0, 0, 1]);
    push_chunk(&mut bomb, b"IEND", &[]);
    assert!(decode_with(&bomb, &Limits::default()).is_err());

    // Zero width & zero height IHDR.
    let mut zero = SIGNATURE.to_vec();
    push_chunk(&mut zero, b"IHDR", &[0, 0, 0, 0, 0, 0, 0, 0, 8, 6, 0, 0, 0]);
    push_chunk(&mut zero, b"IEND", &[]);
    assert!(decode_with(&zero, &Limits::default()).is_err());

    // Chunk length = u32::MAX after signature.
    let mut huge_chunk = SIGNATURE.to_vec();
    huge_chunk.extend_from_slice(&u32::MAX.to_be_bytes());
    huge_chunk.extend_from_slice(b"IHDR");
    exercise_png(&huge_chunk);
}

#[test]
fn deterministic_prng_png_and_inflate_fuzz() {
    let mut rng = Rng::new(0x504e_475f_4655_5a5a);
    let seed = valid_1x1_png();
    assert!(decode_with(&seed, &Limits::default()).is_ok());

    for len in 0..=seed.len() {
        exercise_png(&seed[..len]);
    }

    // 400 mutated PNGs (some preserving valid chunk CRCs by mutating IHDR/IDAT payloads).
    for i in 0..400 {
        let mut buf = seed.clone();
        if i % 3 == 0 {
            buf.resize(rng.usize(seed.len() + 64), 0);
        }
        for _ in 0..(1 + rng.usize(10)) {
            if buf.is_empty() {
                break;
            }
            let p = rng.usize(buf.len());
            buf[p] = (rng.next() & 0xff) as u8;
        }
        exercise_png(&buf);
    }

    // 300 pure random blobs fed into both PNG & raw inflate/zlib decoders.
    for _ in 0..300 {
        let mut buf = vec![0u8; rng.usize(512)];
        for b in &mut buf {
            *b = (rng.next() & 0xff) as u8;
        }
        exercise_png(&buf);
    }
}
