use crate::{Error, adler32, crc32, gzip, inflate_raw, lz4, lzo, zlib};
use alloc::vec;
use alloc::vec::Vec;

#[test]
fn lz4_literals_and_overlapping_match() {
    // "ab" then a match of 6 at distance 2 ("ababab" + "ab"), then the
    // closing literals "!".
    let src = [0x22, b'a', b'b', 2, 0, 0x10, b'!'];
    assert_eq!(lz4::decompress(&src, 100).unwrap(), b"abababab!");
    assert_eq!(lz4::decompress(&src, 3), Err(Error::TooLarge));
    assert_eq!(lz4::decompress(&[0x10, b'a', 5, 0, 0], 100), Err(Error::Corrupt));
    // Distance 1 RLE run and distance 3 overlapping match.
    let rle = [0x15, b'z', 1, 0, 0x10, b'!'];
    assert_eq!(lz4::decompress(&rle, 100).unwrap(), b"zzzzzzzzzz!");
    let ov3 = [0x38, b'a', b'b', b'c', 3, 0, 0x10, b'.'];
    assert_eq!(lz4::decompress(&ov3, 100).unwrap(), b"abcabcabcabcabc.");
}

#[test]
fn lzo_literal_run_and_end_marker() {
    // First byte 17 + 3: three literals, then the end marker 0x11 0 0.
    let src = [20, b'x', b'y', b'z', 0x11, 0, 0];
    assert_eq!(lzo::decompress(&src, 10).unwrap(), b"xyz");
    assert_eq!(lzo::decompress(&[20, b'x'], 10), Err(Error::Corrupt));
}

#[test]
fn crc32_and_adler32_match_known_vectors() {
    assert_eq!(crc32(b""), 0);
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    assert_eq!(adler32(b""), 1);
    assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    // Parity check across every remainder length 0..=31 and multi-block lengths.
    let data: Vec<u8> = (0..12_000u32).map(|i| (i.wrapping_mul(73) ^ (i >> 5)) as u8).collect();
    for len in (0..=31).chain([64, 5552, 5553, 11104, 12_000]) {
        let slice = &data[..len];
        let mut ref_crc = !0u32;
        for &b in slice {
            ref_crc ^= u32::from(b);
            for _ in 0..8 {
                ref_crc = if ref_crc & 1 != 0 { 0xEDB8_8320 ^ (ref_crc >> 1) } else { ref_crc >> 1 };
            }
        }
        assert_eq!(crc32(slice), !ref_crc, "crc32 mismatch at len {len}");
        assert_eq!(adler32(slice), poly_png::inflate::adler32(slice), "adler32 mismatch at len {len}");
    }
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
}

fn sample_text() -> Vec<u8> {
    let mut t = Vec::new();
    for _ in 0..3 {
        t.extend_from_slice(b"It was the best of times, it was the worst of times, it was the age of wisdom, ");
    }
    t.extend(0..=255u8);
    t
}

#[test]
fn inflate_zlib_fixed_dynamic_rle_stored_and_errors() {
    const FIXED: &str = "7801f32c51284f2c5628c94855484a2d2e51c84f5328c9cc4d2dd651c844c894e717e1924a4c4f0549946716a7e4e7ea28780e6ae3181899985958d9d83938b9b87978f9f8050485844544c5c42524a5a46564e5e4151495945554d5d43534b5b47574f5f40d0c8d8c4d4ccdcc2d2cadac6d6cedec1d1c9d9c5d5cdddc3d3cbdbc7d7cfdfc030283824342c3c22322a3a26362e3e2131293925352d3d23332b3b27372f3f20b0a812e2b2d2bafa8acaaaea9adab6f686c6a6e696d6befe8eceaeee9edeb9f3071d2e42953a74d9f3173d6ec3973e7cd5fb070d1e2254b972d5fb172d5ea356bd7addfb071d3e62d5bb76ddfb173d7ee3d7bf7ed3f70f0d0e123478f1d3f71f2d4e93367cf9dbf70f1d2e52b57af5dbf71f3d6ed3b77efdd7ff0f0d1e3274f9f3d7ff1f2d5eb376fdfbdfff0f1d3e72f5fbf7dfff1f3d7ef3f7ffffd0700cbfcd16e";
    const RLE: &str = "78014b1c05a360140c7b0000f9d87af8";
    const DYNAMIC: &str = "780105c103a054411806d06cdb7db95737dbc6665bb3edccdea96e53fbff35d9b66dd7ebbd6cdbb66ddb38c7c7b082c0ae845f12c328b0f62439d00c2b08ec4a581322865160ed4972a0195610d895104109a36035058ce7c0c7b082c0ae845f12c328b0f62439d00c2b08ec4a581322865160ed4972a0195610d895104109a36035058ce7c0c7b082c0ae845f12c328b0f62439d00c2b08ec4a581322865160ed4972a0195610d895104109a36035058ce7204ad468d163c48c153b4edc78f113244c943849d264c953a44c953a4dda74e93364cc941959b266cb9e2367aedc6179f23af9f2172858a87091a2c58a972859aa7499b2e5ca57a858a97295aad5aad7a8e9ab55bb4edd7af51b346cd4b849d366cd5bb46cd5ba4ddb76ed3b087fc78054415777eadcc5eb6aba750f11f7e8697bf5eed3b75fff0103070d1e3274d8f01123478d1e3376dcf80913274d9e3275daf4193367cd9e3377defc050b172d5eb274d9f2152b57ad5e13be362272ddfa0d1b376ddeb275dbf61d3b77eddeb377dffe03070f1d3e72f4d8f113274f9d3e73f6dcf90b172f5dbe72f5daf51b376fddbe73f7defd070f1f3d7ef2f4d9f3172f5fbd7ef3f6ddfb0f1f3f7dfef2f5dbf71f3f7ffdfef3f7df7fcbfcd16e";

    let expected = sample_text();
    let fixed = unhex(FIXED);
    let dynamic = unhex(DYNAMIC);
    let rle = unhex(RLE);
    assert_eq!(zlib(&fixed, 1 << 20).unwrap(), expected);
    assert_eq!(zlib(&dynamic, 1 << 20).unwrap(), expected);
    assert_eq!(zlib(&rle, 1 << 20).unwrap(), vec![b'a'; 1000]);
    assert_eq!(zlib(&fixed, 492), Err(Error::TooLarge));
    assert_eq!(zlib(&rle, 999), Err(Error::TooLarge));

    // Stored blocks
    let raw = [0, 2, 0, 0xfd, 0xff, b'a', b'b', 1, 1, 0, 0xfe, 0xff, b'c'];
    let (out, used) = inflate_raw(&raw, 100).unwrap();
    assert_eq!(out, b"abc");
    assert_eq!(used, raw.len());

    // Truncated prefixes and single-bit corruptions never panic.
    for n in 0..fixed.len() {
        assert!(zlib(&fixed[..n], 1 << 20).is_err());
    }
    let mut bad_crc = fixed.clone();
    *bad_crc.last_mut().unwrap() ^= 1;
    assert_eq!(zlib(&bad_crc, 1 << 20), Err(Error::Corrupt));
    for i in 0..dynamic.len() * 8 {
        let mut z = dynamic.clone();
        z[i / 8] ^= 1 << (i % 8);
        let _ = zlib(&z, 1 << 16);
    }

    // Wrap the raw DEFLATE bytes of `dynamic` in a valid gzip header + trailer (with FNAME).
    let raw_deflate = &dynamic[2..dynamic.len() - 4];
    let mut gz = vec![0x1F, 0x8B, 8, 0x08, 0, 0, 0, 0, 0, 3];
    gz.extend_from_slice(b"test.txt\0");
    gz.extend_from_slice(raw_deflate);
    gz.extend_from_slice(&crc32(&expected).to_le_bytes());
    gz.extend_from_slice(&(expected.len() as u32).to_le_bytes());
    assert_eq!(gzip(&gz, 1 << 20).unwrap(), expected);
    let flip = gz.len() - 5;
    gz[flip] ^= 1;
    assert_eq!(gzip(&gz, 1 << 20), Err(Error::Corrupt));
}
