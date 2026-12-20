//! `CFUUID` helpers (`<CoreFoundation/CFUUID.h>`, RFC 4122 canonical format):
//! uppercase hyphenated formatting, parsing, and version-4 byte generation.

use alloc::format;
use alloc::string::String;

/// Format 16 UUID bytes as `XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX` (uppercase).
pub fn format_uuid(b: &[u8; 16]) -> String {
    format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15],
    )
}

/// Parse a canonical hyphenated UUID string (`8-4-4-4-12` hex digits, case-insensitive).
pub fn parse_uuid(s: &str) -> Option<[u8; 16]> {
    let bytes = s.as_bytes();
    if bytes.len() != 36 {
        return None;
    }
    if bytes[8] != b'-' || bytes[13] != b'-' || bytes[18] != b'-' || bytes[23] != b'-' {
        return None;
    }
    let mut out = [0u8; 16];
    let mut src = 0usize;
    for slot in &mut out {
        if src == 8 || src == 13 || src == 18 || src == 23 {
            src += 1;
        }
        let hi = hex_digit(bytes[src])?;
        let lo = hex_digit(bytes[src + 1])?;
        *slot = (hi << 4) | lo;
        src += 2;
    }
    Some(out)
}

fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Generate a 16-byte RFC 4122 version-4 UUID from a SplitMix64 state seeded
/// by caller-supplied entropy (timestamp, pid, monotonic counter).
pub fn generate_v4(mut seed: u64) -> [u8; 16] {
    let mut next = || {
        seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    let a = next().to_le_bytes();
    let b = next().to_le_bytes();
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&a);
    out[8..].copy_from_slice(&b);
    // Version 4 (bits 4..7 of byte 6 = 0b0100) and RFC 4122 variant (10xx).
    out[6] = (out[6] & 0x0F) | 0x40;
    out[8] = (out[8] & 0x3F) | 0x80;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_case_insensitive_parse() {
        let bytes = [0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0x10, 0x32, 0x54, 0x76, 0x98, 0xBA, 0xDC, 0xFE];
        let text = format_uuid(&bytes);
        assert_eq!(text, "01234567-89AB-CDEF-1032-547698BADCFE");
        assert_eq!(parse_uuid(&text), Some(bytes));
        assert_eq!(parse_uuid(&text.to_ascii_lowercase()), Some(bytes));
        assert_eq!(parse_uuid("not-a-uuid"), None);
    }

    #[test]
    fn generate_v4_bits() {
        let u1 = generate_v4(1);
        let u2 = generate_v4(2);
        assert_ne!(u1, u2);
        assert_eq!(u1[6] >> 4, 4);
        assert_eq!(u1[8] >> 6, 0b10);
    }
}
