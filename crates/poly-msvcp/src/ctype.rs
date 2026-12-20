//! Host-testable C-locale `std::ctype<char>` classification table and operations
//! (`??0?$ctype@D@std@@QEAA@PEBF_N_K@Z.yaml`).

/// `ctype_base::mask` constants (`short` / `i16`).
pub const UPPER: i16 = 0x001;
pub const LOWER: i16 = 0x002;
pub const DIGIT: i16 = 0x004;
pub const SPACE_BIT: i16 = 0x008;
pub const PUNCT: i16 = 0x010;
pub const CNTRL: i16 = 0x020;
pub const BLANK_BIT: i16 = 0x040;
pub const XDIGIT: i16 = 0x080;
pub const ALPHA_EXTRA: i16 = 0x100;

pub const SPACE: i16 = SPACE_BIT | BLANK_BIT; // 0x048
pub const BLANK: i16 = SPACE_BIT | BLANK_BIT; // 0x048 (matches MSVC mask)
pub const ALPHA: i16 = UPPER | LOWER | ALPHA_EXTRA; // 0x103
pub const ALNUM: i16 = ALPHA | DIGIT; // 0x107
pub const GRAPH: i16 = ALNUM | PUNCT; // 0x117
pub const PRINT: i16 = GRAPH | BLANK_BIT | XDIGIT; // 0x1D7

/// `ctype<char>::table_size`.
pub const TABLE_SIZE: usize = 256;

/// Build the exact 256-entry C-locale `ctype<char>` classification table.
const fn build_classic_table() -> [i16; TABLE_SIZE] {
    let mut t = [0i16; TABLE_SIZE];
    let mut i = 0usize;
    while i < 128 {
        let b = i as u8;
        t[i] = match b {
            0..=8 | 14..=31 | 127 => CNTRL,
            9..=13 => CNTRL | SPACE_BIT,
            b' ' => BLANK_BIT | SPACE_BIT,
            b'0'..=b'9' => DIGIT | XDIGIT,
            b'A'..=b'F' => UPPER | XDIGIT,
            b'G'..=b'Z' => UPPER,
            b'a'..=b'f' => LOWER | XDIGIT,
            b'g'..=b'z' => LOWER,
            _ => PUNCT,
        };
        i += 1;
    }
    t
}

/// The C-locale `ctype<char>::classic_table()` (256 entries, 512 bytes).
pub static CLASSIC_TABLE: [i16; TABLE_SIZE] = build_classic_table();

/// `is(mask, c)` using `table`.
#[inline]
pub fn is_char(table: &[i16; TABLE_SIZE], mask: i16, ch: u8) -> bool {
    (table[ch as usize] & mask) != 0
}

/// `is(first, last, dest)`: fills `dest[i] = table[input[i]]`.
pub fn is_range(table: &[i16; TABLE_SIZE], input: &[u8], dest: &mut [i16]) {
    for (&ch, out) in input.iter().zip(dest.iter_mut()) {
        *out = table[ch as usize];
    }
}

/// `scan_is(mask, input)`: returns index of first byte matching `mask`, or `input.len()`.
pub fn scan_is(table: &[i16; TABLE_SIZE], mask: i16, input: &[u8]) -> usize {
    input.iter().position(|&b| (table[b as usize] & mask) != 0).unwrap_or(input.len())
}

/// `scan_not(mask, input)`: returns index of first byte NOT matching `mask`, or `input.len()`.
pub fn scan_not(table: &[i16; TABLE_SIZE], mask: i16, input: &[u8]) -> usize {
    input.iter().position(|&b| (table[b as usize] & mask) == 0).unwrap_or(input.len())
}

/// C-locale `do_tolower(char)`: ASCII uppercase only; all other bytes (including >= 0x80) unchanged.
#[inline]
pub fn tolower_char(ch: u8) -> u8 {
    if ch.is_ascii_uppercase() { ch + 32 } else { ch }
}

/// C-locale `do_toupper(char)`: ASCII lowercase only; all other bytes (including >= 0x80) unchanged.
#[inline]
pub fn toupper_char(ch: u8) -> u8 {
    if ch.is_ascii_lowercase() { ch - 32 } else { ch }
}

/// In-place `do_tolower(first, last)`.
pub fn tolower_slice(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        *b = tolower_char(*b);
    }
}

/// In-place `do_toupper(first, last)`.
pub fn toupper_slice(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        *b = toupper_char(*b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verify every one of the 256 entries against `??0?$ctype@D@std@@QEAA@PEBF_N_K@Z.yaml`.
    #[test]
    fn classic_table_all_256_entries() {
        for (i, &actual) in CLASSIC_TABLE.iter().enumerate() {
            let want = match i as u8 {
                0..=8 | 14..=31 | 127 => 0x20,
                9..=13 => 0x28,
                b' ' => 0x48,
                b'0'..=b'9' => 0x84,
                b'A'..=b'F' => 0x81,
                b'G'..=b'Z' => 0x01,
                b'a'..=b'f' => 0x82,
                b'g'..=b'z' => 0x02,
                33..=47 | 58..=64 | 91..=96 | 123..=126 => 0x10,
                128..=255 => 0x00,
            };
            assert_eq!(actual, want, "byte {i:#x}");
        }
    }

    #[test]
    fn classic_table_entries_and_masks() {
        assert_eq!(CLASSIC_TABLE[b' ' as usize], 0x48);
        assert_eq!(CLASSIC_TABLE[b'a' as usize], 0x82);
        assert_eq!(CLASSIC_TABLE[b'A' as usize], 0x81);
        assert_eq!(CLASSIC_TABLE[b'0' as usize], 0x84);
        assert_eq!(CLASSIC_TABLE[b'\t' as usize], 0x28);
        assert_eq!(CLASSIC_TABLE[b'\n' as usize], 0x28);
        assert!(is_char(&CLASSIC_TABLE, BLANK, b' '));
        assert!(is_char(&CLASSIC_TABLE, BLANK, b'\n'));
        assert!(is_char(&CLASSIC_TABLE, ALPHA, b'q'));
        assert!(is_char(&CLASSIC_TABLE, XDIGIT, b'f'));
        assert!(!is_char(&CLASSIC_TABLE, XDIGIT, b'g'));
        assert!(is_char(&CLASSIC_TABLE, PUNCT, b'!'));
        for b in 128u8..=255 {
            assert_eq!(CLASSIC_TABLE[b as usize], 0);
            assert_eq!(tolower_char(b), b);
            assert_eq!(toupper_char(b), b);
        }
    }

    #[test]
    fn scans_and_case() {
        let s = b"   abc123!";
        assert_eq!(scan_not(&CLASSIC_TABLE, SPACE, s), 3);
        assert_eq!(scan_is(&CLASSIC_TABLE, DIGIT, s), 6);
        assert_eq!(scan_is(&CLASSIC_TABLE, CNTRL, s), s.len());
        let mut buf = *b"AbZ\xE9!";
        tolower_slice(&mut buf);
        assert_eq!(&buf, b"abz\xE9!");
        toupper_slice(&mut buf);
        assert_eq!(&buf, b"ABZ\xE9!");
    }
}
