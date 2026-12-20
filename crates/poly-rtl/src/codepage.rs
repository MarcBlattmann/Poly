//! Poly's ANSI code page: Windows-1252, the default ANSI code page of
//! Western-European and US English Windows (Learn: "Code Page
//! Identifiers", 1252 "ANSI Latin 1; Western European (Windows)").
//!
//! The mapping is the public one (Unicode Consortium's `CP1252.TXT`,
//! Microsoft's "Windows-1252" code chart): bytes 0x00-0x7F and 0xA0-0xFF are
//! the same code points; 0x80-0x9F hold the characters below. The five
//! bytes that chart leaves undefined (0x81, 0x8D, 0x8F, 0x90, 0x9D) map to
//! the C1 control of the same value, and a character the code page cannot
//! hold becomes `?` (0x3F), the code page's default character; whether
//! Windows' `Rtl*` conversions use a best-fit mapping instead is for the
//! spec agent to confirm (ADR 0071).

/// Code points of bytes 0x80-0x9F.
const HIGH: [u16; 32] = [
    0x20AC, 0x0081, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, // 0x80
    0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x008D, 0x017D, 0x008F, // 0x88
    0x0090, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, // 0x90
    0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x009D, 0x017E, 0x0178, // 0x98
];

/// Full Windows-1252 byte → UTF-16 lookup table (512 bytes, sits in L1 cache).
const TO_UNICODE: [u16; 256] = {
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = if i >= 0x80 && i <= 0x9F { HIGH[i - 0x80] } else { i as u16 };
        i += 1;
    }
    t
};

/// Full Windows-1252 `RtlUpperChar` lookup table (256 bytes, single-cycle load).
/// Matches `poly_ntobj::name::upcase(to_unicode(b))` mapped back to CP1252 when representable.
const UPCASE_TABLE: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = match i as u8 {
            b'a'..=b'z' => i as u8 - 32,
            0x9A => 0x8A, // š → Š
            0x9C => 0x8C, // œ → Œ
            0x9E => 0x8E, // ž → Ž
            0xE0..=0xF6 | 0xF8..=0xFE => i as u8 - 32,
            0xFF => 0x9F, // ÿ → Ÿ
            b => b,
        };
        i += 1;
    }
    t
};

/// The code page's default character.
pub const DEFAULT_CHAR: u8 = b'?';

/// The code page Poly reports as the ANSI code page (`GetACP`).
pub const ANSI_CODE_PAGE: u32 = 1252;

/// One byte to UTF-16.
#[inline]
pub const fn to_unicode(b: u8) -> u16 {
    TO_UNICODE[b as usize]
}

/// One UTF-16 code unit to a byte, or [`DEFAULT_CHAR`].
#[inline]
pub fn from_unicode(c: u16) -> u8 {
    if c < 0x80 || (0xA0..=0xFF).contains(&c) {
        return c as u8;
    }
    match c {
        0x20AC => 0x80,
        0x0081 => 0x81,
        0x201A => 0x82,
        0x0192 => 0x83,
        0x201E => 0x84,
        0x2026 => 0x85,
        0x2020 => 0x86,
        0x2021 => 0x87,
        0x02C6 => 0x88,
        0x2030 => 0x89,
        0x0160 => 0x8A,
        0x2039 => 0x8B,
        0x0152 => 0x8C,
        0x008D => 0x8D,
        0x017D => 0x8E,
        0x008F => 0x8F,
        0x0090 => 0x90,
        0x2018 => 0x91,
        0x2019 => 0x92,
        0x201C => 0x93,
        0x201D => 0x94,
        0x2022 => 0x95,
        0x2013 => 0x96,
        0x2014 => 0x97,
        0x02DC => 0x98,
        0x2122 => 0x99,
        0x0161 => 0x9A,
        0x203A => 0x9B,
        0x0153 => 0x9C,
        0x009D => 0x9D,
        0x017E => 0x9E,
        0x0178 => 0x9F,
        _ => DEFAULT_CHAR,
    }
}

/// Upcase one byte of the code page (`RtlUpperChar`): through UTF-16 and
/// the object manager's upcase rule, kept only if the result is a byte of
/// the code page again.
#[inline]
pub fn upcase(b: u8) -> u8 {
    UPCASE_TABLE[usize::from(b)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_byte_round_trips() {
        for b in 0..=255u8 {
            assert_eq!(from_unicode(to_unicode(b)), b, "{b:#x}");
        }
    }

    #[test]
    fn the_high_range_and_the_default_character() {
        assert_eq!(to_unicode(0x80), 0x20AC);
        assert_eq!(to_unicode(0x9F), 0x0178);
        assert_eq!(to_unicode(0xE9), 0xE9);
        assert_eq!(from_unicode(0x20AC), 0x80);
        assert_eq!(from_unicode(0x4E2D), b'?');
        assert_eq!(from_unicode(0xD800), b'?');
    }

    #[test]
    fn upcase_stays_in_the_code_page() {
        assert_eq!(upcase(b'a'), b'A');
        assert_eq!(upcase(0xE9), 0xC9); // é → É
        assert_eq!(upcase(0x9A), 0x8A); // š → Š
        assert_eq!(upcase(0xFF), 0x9F); // ÿ → Ÿ, which is 0x9F here
        assert_eq!(upcase(0xB5), 0xB5); // µ → Μ (Greek) is not in 1252: kept
        assert_eq!(upcase(b'?'), b'?');
        // Exhaustive parity check against poly_ntobj::name::upcase across all 256 bytes.
        for b in 0..=255u8 {
            let up = poly_ntobj::name::upcase(to_unicode(b));
            let back = from_unicode(up);
            let want = if back == DEFAULT_CHAR && up != u16::from(DEFAULT_CHAR) { b } else { back };
            assert_eq!(upcase(b), want, "upcase parity failed for {b:#x}");
        }
    }
}
