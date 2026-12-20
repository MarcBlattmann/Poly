//! Cocoa object description formatters (`NSData`, `NSArray`, `NSDictionary`)
//! and RFC 4122 UUID string formatting (`NSUUID`).

use alloc::format;
use alloc::string::String;

const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";
const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

/// Formats `NSData` description (`-[NSData description]`).
///
/// Produces `"{length = 0, bytes = 0x}"` when empty and
/// `"{length = N, bytes = 0x<lowercase hex>}"` when non-empty.
#[must_use]
pub fn format_data_description(bytes: &[u8]) -> String {
    let mut out = format!("{{length = {}, bytes = 0x", bytes.len());
    out.reserve(bytes.len() * 2 + 1);
    for &b in bytes {
        out.push(char::from(HEX_LOWER[usize::from(b >> 4)]));
        out.push(char::from(HEX_LOWER[usize::from(b & 0x0f)]));
    }
    out.push('}');
    out
}

/// Formats `NSArray` description (`-[NSArray description]`).
///
/// Produces `"(\n)"` when empty and `"(\n    a,\n    2\n)"` when non-empty.
#[must_use]
pub fn format_array_description(items: &[&str]) -> String {
    if items.is_empty() {
        return String::from("(\n)");
    }
    let mut out = String::from("(\n");
    for (idx, item) in items.iter().enumerate() {
        out.push_str("    ");
        for (line_idx, line) in item.split('\n').enumerate() {
            if line_idx > 0 {
                out.push_str("\n    ");
            }
            out.push_str(line);
        }
        if idx + 1 < items.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push(')');
    out
}

/// Formats `NSDictionary` description (`-[NSDictionary description]`).
///
/// Produces `"{\n}"` when empty and `"{\n    k = v;\n}"` when non-empty.
#[must_use]
pub fn format_dict_description(entries: &[(&str, &str)]) -> String {
    if entries.is_empty() {
        return String::from("{\n}");
    }
    let mut out = String::from("{\n");
    for &(key, val) in entries {
        out.push_str("    ");
        out.push_str(key);
        out.push_str(" = ");
        for (line_idx, line) in val.split('\n').enumerate() {
            if line_idx > 0 {
                out.push_str("\n    ");
            }
            out.push_str(line);
        }
        out.push_str(";\n");
    }
    out.push('}');
    out
}

/// Stamps the RFC 4122 version 4 and variant (`10xx`) bits into 16 random bytes.
#[must_use]
pub const fn stamp_uuid_v4(mut bytes: [u8; 16]) -> [u8; 16] {
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    bytes
}

/// Formats 16 UUID bytes as an uppercase `"XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX"`
/// string without altering any version or variant bits.
#[must_use]
pub fn format_uuid_raw(bytes: [u8; 16]) -> String {
    let mut out = String::with_capacity(36);
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(idx, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        out.push(char::from(HEX_UPPER[usize::from(b >> 4)]));
        out.push(char::from(HEX_UPPER[usize::from(b & 0x0f)]));
    }
    out
}

/// Formats 16 bytes as an RFC 4122 v4 uppercase UUID string
/// `"XXXXXXXX-XXXX-4XXX-YXXX-XXXXXXXXXXXX"` (`Y` in `{'8', '9', 'A', 'B'}`).
#[must_use]
pub fn format_uuid(bytes: [u8; 16]) -> String {
    format_uuid_raw(stamp_uuid_v4(bytes))
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Parses a canonical 36-character hyphenated UUID string (case-insensitive)
/// into its 16 raw bytes (`-[NSUUID initWithUUIDString:]`).
#[must_use]
pub fn parse_uuid(s: &str) -> Option<[u8; 16]> {
    let raw = s.as_bytes();
    if raw.len() != 36 {
        return None;
    }
    if raw[8] != b'-' || raw[13] != b'-' || raw[18] != b'-' || raw[23] != b'-' {
        return None;
    }
    let mut out = [0u8; 16];
    let mut src = 0usize;
    for byte in &mut out {
        if matches!(src, 8 | 13 | 18 | 23) {
            src += 1;
        }
        let hi = hex_nibble(raw[src])?;
        let lo = hex_nibble(raw[src + 1])?;
        *byte = (hi << 4) | lo;
        src += 2;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_description_cases() {
        assert_eq!(format_data_description(&[]), "{length = 0, bytes = 0x}");
        assert_eq!(format_data_description(b"abc"), "{length = 3, bytes = 0x616263}");
        assert_eq!(format_data_description(&[0x00, 0x0f, 0xab, 0xff]), "{length = 4, bytes = 0x000fabff}");
    }

    #[test]
    fn array_description_cases() {
        assert_eq!(format_array_description(&[]), "(\n)");
        assert_eq!(format_array_description(&["only"]), "(\n    only\n)");
        assert_eq!(format_array_description(&["a", "2"]), "(\n    a,\n    2\n)");
    }

    #[test]
    fn dict_description_cases() {
        assert_eq!(format_dict_description(&[]), "{\n}");
        assert_eq!(format_dict_description(&[("k", "v")]), "{\n    k = v;\n}");
        assert_eq!(format_dict_description(&[("a", "1"), ("b", "2")]), "{\n    a = 1;\n    b = 2;\n}");
    }

    #[test]
    fn uuid_v4_formatting_and_parsing() {
        let zeros = format_uuid([0u8; 16]);
        assert_eq!(zeros, "00000000-0000-4000-8000-000000000000");

        let all_ff = format_uuid([0xff; 16]);
        assert_eq!(all_ff, "FFFFFFFF-FFFF-4FFF-BFFF-FFFFFFFFFFFF");

        let bytes = [0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0x4d, 0xef, 0x91, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
        let formatted = format_uuid(bytes);
        assert_eq!(formatted, "12345678-9ABC-4DEF-9123-456789ABCDEF");
        assert_eq!(parse_uuid(&formatted), Some(bytes));
        assert_eq!(parse_uuid("12345678-9abc-4def-9123-456789abcdef"), Some(bytes));
        assert_eq!(parse_uuid("not-a-uuid"), None);
        assert_eq!(parse_uuid("12345678_9ABC-4DEF-9123-456789ABCDEF"), None);
        assert_eq!(format_uuid_raw([0u8; 16]), "00000000-0000-0000-0000-000000000000");
    }
}
