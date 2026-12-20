//! `CFCharacterSet` (`<CoreFoundation/CFCharacterSet.h>`): bit-vector sets of
//! Unicode scalar values with BMP (plane 0) fast path and supplementary-plane
//! support.
//!
//! Bitmap wire format per Apple's public `CFCharacterSetCreateBitmapRepresentation`
//! documentation: 8192 bytes for plane 0 (bit `c & 7` of byte `c >> 3`),
//! optionally followed for each non-empty supplementary plane `p` (`1..=16`) by
//! a single plane-number byte `p` and 8192 bytes for that plane.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

pub const PLANE_BYTES: usize = 8192;
pub const PLANE_SIZE: u32 = 0x1_0000;
pub const MAX_CODE_POINT: u32 = 0x10_FFFF;

/// `CFCharacterSetPredefinedSet` constants (`<CoreFoundation/CFCharacterSet.h>`).
pub const CONTROL: i64 = 1;
pub const WHITESPACE: i64 = 2;
pub const WHITESPACE_AND_NEWLINE: i64 = 3;
pub const DECIMAL_DIGIT: i64 = 4;
pub const LETTER: i64 = 5;
pub const LOWERCASE_LETTER: i64 = 6;
pub const UPPERCASE_LETTER: i64 = 7;
pub const NON_BASE: i64 = 8;
pub const DECOMPOSABLE: i64 = 9;
pub const ALPHA_NUMERIC: i64 = 10;
pub const PUNCTUATION: i64 = 11;
pub const ILLEGAL: i64 = 12;
pub const CAPITALIZED_LETTER: i64 = 13;
pub const SYMBOL: i64 = 14;
pub const NEWLINE: i64 = 15;

/// Sorted, non-overlapping inclusive ranges `(start, end)` of Unicode code points
/// strictly above plane 0 (`0x1_0000..=0x10_FFFF`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct RangeList(Vec<(u32, u32)>);

impl RangeList {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn contains(&self, cp: u32) -> bool {
        self.0
            .binary_search_by(|&(s, e)| {
                if cp < s {
                    core::cmp::Ordering::Greater
                } else if cp > e {
                    core::cmp::Ordering::Less
                } else {
                    core::cmp::Ordering::Equal
                }
            })
            .is_ok()
    }

    fn add(&mut self, start: u32, end: u32) {
        if start > end {
            return;
        }
        let mut out = Vec::with_capacity(self.0.len() + 1);
        let mut s = start;
        let mut e = end;
        let mut inserted = false;
        for &(rs, re) in &self.0 {
            if re + 1 < s {
                out.push((rs, re));
            } else if e + 1 < rs {
                if !inserted {
                    out.push((s, e));
                    inserted = true;
                }
                out.push((rs, re));
            } else {
                s = s.min(rs);
                e = e.max(re);
            }
        }
        if !inserted {
            out.push((s, e));
        }
        self.0 = out;
    }

    fn remove(&mut self, start: u32, end: u32) {
        if start > end {
            return;
        }
        let mut out = Vec::with_capacity(self.0.len());
        for &(rs, re) in &self.0 {
            if re < start || rs > end {
                out.push((rs, re));
            } else {
                if rs < start {
                    out.push((rs, start - 1));
                }
                if re > end {
                    out.push((end + 1, re));
                }
            }
        }
        self.0 = out;
    }

    fn has_in_plane(&self, plane: u8) -> bool {
        let p_start = u32::from(plane) * PLANE_SIZE;
        let p_end = p_start + PLANE_SIZE - 1;
        self.0.iter().any(|&(s, e)| s <= p_end && e >= p_start)
    }

    fn union_with(&mut self, other: &RangeList) {
        for &(s, e) in &other.0 {
            self.add(s, e);
        }
    }

    fn intersect_with(&mut self, other: &RangeList) {
        let mut out = Vec::new();
        let (mut i, mut j) = (0, 0);
        while i < self.0.len() && j < other.0.len() {
            let (a0, a1) = self.0[i];
            let (b0, b1) = other.0[j];
            let s = a0.max(b0);
            let e = a1.min(b1);
            if s <= e {
                out.push((s, e));
            }
            if a1 < b1 {
                i += 1;
            } else {
                j += 1;
            }
        }
        self.0 = out;
    }

    fn complement_supplementary(&self) -> RangeList {
        let mut out = Vec::new();
        let mut cur = PLANE_SIZE;
        for &(s, e) in &self.0 {
            if s > cur {
                out.push((cur, s - 1));
            }
            if e >= MAX_CODE_POINT {
                return RangeList(out);
            }
            cur = e + 1;
        }
        if cur <= MAX_CODE_POINT {
            out.push((cur, MAX_CODE_POINT));
        }
        RangeList(out)
    }

    fn is_subset_of(&self, superset: &RangeList) -> bool {
        self.0.iter().all(|&(s, e)| {
            let mut cur = s;
            for &(bs, be) in &superset.0 {
                if be < cur {
                    continue;
                }
                if bs > cur {
                    return false;
                }
                if be >= e {
                    return true;
                }
                cur = be + 1;
            }
            false
        })
    }
}

/// A set of Unicode code points (`0..=0x10_FFFF`).
#[derive(Clone, Debug)]
pub struct CharacterSet {
    bmp: Box<[u8; PLANE_BYTES]>,
    extra: RangeList,
    /// When `true`, membership is inverted across all code points `0..=0x10_FFFF`.
    inverted: bool,
}

impl CharacterSet {
    /// An empty character set.
    pub fn empty() -> Self {
        Self { bmp: Box::new([0u8; PLANE_BYTES]), extra: RangeList::new(), inverted: false }
    }

    /// A character set containing the inclusive code-point range
    /// `start .. start + length`.
    pub fn from_range(start: u32, length: u32) -> Self {
        let mut cs = Self::empty();
        cs.add_range(start, length);
        cs
    }

    /// A character set containing every Unicode scalar value decoded from UTF-16.
    pub fn from_utf16(units: &[u16]) -> Self {
        let mut cs = Self::empty();
        cs.add_utf16(units);
        cs
    }

    /// Decode a character set from Apple's bitmap representation format.
    pub fn from_bitmap(data: &[u8]) -> Option<Self> {
        if data.len() < PLANE_BYTES {
            return None;
        }
        let mut bmp = Box::new([0u8; PLANE_BYTES]);
        bmp.copy_from_slice(&data[..PLANE_BYTES]);
        let mut extra = RangeList::new();
        let mut offset = PLANE_BYTES;
        while offset < data.len() {
            let plane = data[offset];
            offset += 1;
            if plane == 0 || plane > 16 || offset + PLANE_BYTES > data.len() {
                break;
            }
            let base = u32::from(plane) * PLANE_SIZE;
            let slice = &data[offset..offset + PLANE_BYTES];
            for (byte_idx, &b) in slice.iter().enumerate() {
                if b == 0 {
                    continue;
                }
                for bit in 0..8u32 {
                    if b & (1 << bit) != 0 {
                        let cp = base + (byte_idx as u32) * 8 + bit;
                        extra.add(cp, cp);
                    }
                }
            }
            offset += PLANE_BYTES;
        }
        Some(Self { bmp, extra, inverted: false })
    }

    /// Construct a predefined character set (`kCFCharacterSet*`).
    pub fn predefined(id: i64) -> Option<Self> {
        let mut cs = Self::empty();
        match id {
            CONTROL => fill_bmp(&mut cs.bmp, is_control),
            WHITESPACE => fill_bmp(&mut cs.bmp, is_whitespace),
            WHITESPACE_AND_NEWLINE => fill_bmp(&mut cs.bmp, |c| is_whitespace(c) || is_newline(c)),
            DECIMAL_DIGIT => fill_bmp(&mut cs.bmp, is_decimal_digit),
            LETTER => fill_bmp(&mut cs.bmp, |c| c.is_alphabetic()),
            LOWERCASE_LETTER => fill_bmp(&mut cs.bmp, |c| c.is_lowercase()),
            UPPERCASE_LETTER => fill_bmp(&mut cs.bmp, |c| c.is_uppercase()),
            NON_BASE => fill_bmp(&mut cs.bmp, is_non_base),
            DECOMPOSABLE => fill_bmp(&mut cs.bmp, is_decomposable),
            ALPHA_NUMERIC => fill_bmp(&mut cs.bmp, |c| c.is_alphabetic() || is_decimal_digit(c)),
            PUNCTUATION => fill_bmp(&mut cs.bmp, is_punctuation),
            ILLEGAL => {
                // Surrogate range D800..=DFFF and noncharacters FDD0..=FDEF, xFFFE..=xFFFF.
                cs.add_range(0xD800, 0x0800);
                cs.add_range(0xFDD0, 0x20);
                cs.add_range(0xFFFE, 2);
                for plane in 1..=16u32 {
                    cs.add_range(plane * PLANE_SIZE + 0xFFFE, 2);
                }
            }
            CAPITALIZED_LETTER => fill_bmp(&mut cs.bmp, is_capitalized_letter),
            SYMBOL => fill_bmp(&mut cs.bmp, is_symbol),
            NEWLINE => fill_bmp(&mut cs.bmp, is_newline),
            _ => return None,
        }
        Some(cs)
    }

    /// Materialize the inverted flag into the raw BMP and range list.
    fn normalize(&mut self) {
        if !self.inverted {
            return;
        }
        for b in self.bmp.iter_mut() {
            *b = !*b;
        }
        self.extra = self.extra.complement_supplementary();
        self.inverted = false;
    }

    /// Whether `cp` is a member of this set.
    pub fn is_member(&self, cp: u32) -> bool {
        if cp > MAX_CODE_POINT {
            return false;
        }
        let raw = if cp < PLANE_SIZE {
            (self.bmp[(cp >> 3) as usize] & (1 << (cp & 7))) != 0
        } else {
            self.extra.contains(cp)
        };
        if self.inverted { !raw } else { raw }
    }

    /// Whether `plane` (`0..=16`) contains at least one member.
    pub fn has_member_in_plane(&self, plane: u8) -> bool {
        if plane > 16 {
            return false;
        }
        if plane == 0 {
            if self.inverted { self.bmp.iter().any(|&b| b != 0xFF) } else { self.bmp.iter().any(|&b| b != 0) }
        } else if self.inverted {
            let p_start = u32::from(plane) * PLANE_SIZE;
            let p_end = p_start + PLANE_SIZE - 1;
            let mut covered = 0u32;
            for &(s, e) in &self.extra.0 {
                if e < p_start {
                    continue;
                }
                if s > p_end {
                    break;
                }
                let lo = s.max(p_start);
                let hi = e.min(p_end);
                covered += hi - lo + 1;
            }
            covered < PLANE_SIZE
        } else {
            self.extra.has_in_plane(plane)
        }
    }

    /// Add `length` consecutive code points starting at `start`.
    pub fn add_range(&mut self, start: u32, length: u32) {
        if length == 0 || start > MAX_CODE_POINT {
            return;
        }
        self.normalize();
        let end = start.saturating_add(length - 1).min(MAX_CODE_POINT);
        if start < PLANE_SIZE {
            let bmp_end = end.min(PLANE_SIZE - 1);
            set_bmp_range(&mut self.bmp, start, bmp_end, true);
        }
        if end >= PLANE_SIZE {
            let sup_start = start.max(PLANE_SIZE);
            self.extra.add(sup_start, end);
        }
    }

    /// Remove `length` consecutive code points starting at `start`.
    pub fn remove_range(&mut self, start: u32, length: u32) {
        if length == 0 || start > MAX_CODE_POINT {
            return;
        }
        self.normalize();
        let end = start.saturating_add(length - 1).min(MAX_CODE_POINT);
        if start < PLANE_SIZE {
            let bmp_end = end.min(PLANE_SIZE - 1);
            set_bmp_range(&mut self.bmp, start, bmp_end, false);
        }
        if end >= PLANE_SIZE {
            let sup_start = start.max(PLANE_SIZE);
            self.extra.remove(sup_start, end);
        }
    }

    /// Add every Unicode scalar value from UTF-16 `units`.
    pub fn add_utf16(&mut self, units: &[u16]) {
        for_each_code_point(units, |cp| self.add_range(cp, 1));
    }

    /// Remove every Unicode scalar value from UTF-16 `units`.
    pub fn remove_utf16(&mut self, units: &[u16]) {
        for_each_code_point(units, |cp| self.remove_range(cp, 1));
    }

    /// Form the union `self |= other`.
    pub fn union_with(&mut self, other: &CharacterSet) {
        self.normalize();
        if other.inverted {
            let mut o = other.clone();
            o.normalize();
            for (d, s) in self.bmp.iter_mut().zip(o.bmp.iter()) {
                *d |= *s;
            }
            self.extra.union_with(&o.extra);
        } else {
            for (d, s) in self.bmp.iter_mut().zip(other.bmp.iter()) {
                *d |= *s;
            }
            self.extra.union_with(&other.extra);
        }
    }

    /// Form the intersection `self &= other`.
    pub fn intersect_with(&mut self, other: &CharacterSet) {
        self.normalize();
        if other.inverted {
            let mut o = other.clone();
            o.normalize();
            for (d, s) in self.bmp.iter_mut().zip(o.bmp.iter()) {
                *d &= *s;
            }
            self.extra.intersect_with(&o.extra);
        } else {
            for (d, s) in self.bmp.iter_mut().zip(other.bmp.iter()) {
                *d &= *s;
            }
            self.extra.intersect_with(&other.extra);
        }
    }

    /// Invert membership across all Unicode code points `0..=0x10_FFFF`.
    pub fn invert(&mut self) {
        self.inverted = !self.inverted;
    }

    /// Whether every member of `other` is also a member of `self`.
    pub fn is_superset_of(&self, other: &CharacterSet) -> bool {
        if self.inverted == other.inverted {
            if self.inverted {
                // !A superset !B  <=>  A subset B
                let bmp_ok = self.bmp.iter().zip(other.bmp.iter()).all(|(&a, &b)| (a & !b) == 0);
                bmp_ok && self.extra.is_subset_of(&other.extra)
            } else {
                let bmp_ok = self.bmp.iter().zip(other.bmp.iter()).all(|(&a, &b)| (b & !a) == 0);
                bmp_ok && other.extra.is_subset_of(&self.extra)
            }
        } else {
            let mut a = self.clone();
            let mut b = other.clone();
            a.normalize();
            b.normalize();
            let bmp_ok = a.bmp.iter().zip(b.bmp.iter()).all(|(&x, &y)| (y & !x) == 0);
            bmp_ok && b.extra.is_subset_of(&a.extra)
        }
    }

    /// Encode this set as Apple's bitmap representation (plane 0 always
    /// included, followed by any non-empty supplementary planes).
    pub fn bitmap_representation(&self) -> Vec<u8> {
        let mut owned;
        let cs = if self.inverted {
            owned = self.clone();
            owned.normalize();
            &owned
        } else {
            self
        };
        let mut out = Vec::with_capacity(PLANE_BYTES);
        out.extend_from_slice(&*cs.bmp);
        for plane in 1..=16u8 {
            if !cs.extra.has_in_plane(plane) {
                continue;
            }
            out.push(plane);
            let mut plane_bits = vec![0u8; PLANE_BYTES];
            let p_start = u32::from(plane) * PLANE_SIZE;
            let p_end = p_start + PLANE_SIZE - 1;
            for &(s, e) in &cs.extra.0 {
                if e < p_start {
                    continue;
                }
                if s > p_end {
                    break;
                }
                let lo = s.max(p_start) - p_start;
                let hi = e.min(p_end) - p_start;
                for cp in lo..=hi {
                    plane_bits[(cp >> 3) as usize] |= 1 << (cp & 7);
                }
            }
            out.extend_from_slice(&plane_bits);
        }
        out
    }
}

impl PartialEq for CharacterSet {
    fn eq(&self, other: &Self) -> bool {
        if self.inverted == other.inverted {
            return self.bmp == other.bmp && self.extra == other.extra;
        }
        let mut a = self.clone();
        let mut b = other.clone();
        a.normalize();
        b.normalize();
        a.bmp == b.bmp && a.extra == b.extra
    }
}

impl Eq for CharacterSet {}

fn set_bmp_range(bmp: &mut [u8; PLANE_BYTES], start: u32, end: u32, set: bool) {
    for cp in start..=end {
        let byte = &mut bmp[(cp >> 3) as usize];
        let mask = 1u8 << (cp & 7);
        if set {
            *byte |= mask;
        } else {
            *byte &= !mask;
        }
    }
}

fn fill_bmp(bmp: &mut [u8; PLANE_BYTES], pred: impl Fn(char) -> bool) {
    for cp in 0..PLANE_SIZE {
        if let Some(c) = char::from_u32(cp)
            && pred(c)
        {
            bmp[(cp >> 3) as usize] |= 1u8 << (cp & 7);
        }
    }
}

fn for_each_code_point(units: &[u16], mut f: impl FnMut(u32)) {
    let mut i = 0;
    while i < units.len() {
        let u = units[i];
        if (0xD800..=0xDBFF).contains(&u) && i + 1 < units.len() {
            let low = units[i + 1];
            if (0xDC00..=0xDFFF).contains(&low) {
                let cp = 0x1_0000 + ((u32::from(u - 0xD800) << 10) | u32::from(low - 0xDC00));
                f(cp);
                i += 2;
                continue;
            }
        }
        f(u32::from(u));
        i += 1;
    }
}

fn is_control(c: char) -> bool {
    let u = c as u32;
    c.is_control()
        || matches!(
            u,
            0x00AD | 0x061C | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB
        )
}

fn is_newline(c: char) -> bool {
    matches!(c as u32, 0x000A..=0x000D | 0x0085 | 0x2028 | 0x2029)
}

fn is_whitespace(c: char) -> bool {
    matches!(c as u32, 0x0009 | 0x0020 | 0x00A0 | 0x1680 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000)
}

fn is_decimal_digit(c: char) -> bool {
    let u = c as u32;
    matches!(
        u,
        0x0030..=0x0039
            | 0x0660..=0x0669
            | 0x06F0..=0x06F9
            | 0x0966..=0x096F
            | 0x09E6..=0x09EF
            | 0x0A66..=0x0A6F
            | 0x0AE6..=0x0AEF
            | 0x0B66..=0x0B6F
            | 0x0BE6..=0x0BEF
            | 0x0C66..=0x0C6F
            | 0x0CE6..=0x0CEF
            | 0x0D66..=0x0D6F
            | 0x0E50..=0x0E59
            | 0x0ED0..=0x0ED9
            | 0x0F20..=0x0F29
            | 0xFF10..=0xFF19
    )
}

fn is_non_base(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x064B..=0x065F
            | 0x0670
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
    )
}

fn is_decomposable(c: char) -> bool {
    let u = c as u32;
    u <= 0xFFFF && crate::compare::decompose(u as u16).is_some()
}

fn is_punctuation(c: char) -> bool {
    let u = c as u32;
    c.is_ascii_punctuation()
        || matches!(
            u,
            0x00A1
                | 0x00A7
                | 0x00AB
                | 0x00B6
                | 0x00B7
                | 0x00BB
                | 0x00BF
                | 0x2010..=0x2027
                | 0x2030..=0x205E
                | 0x3001..=0x3003
                | 0x3008..=0x3011
                | 0x3014..=0x301F
                | 0xFF01..=0xFF03
                | 0xFF05..=0xFF0A
                | 0xFF0C..=0xFF0F
                | 0xFF1A..=0xFF1B
                | 0xFF1F..=0xFF20
                | 0xFF3B..=0xFF3D
                | 0xFF3F
                | 0xFF5B
                | 0xFF5D
        )
}

fn is_capitalized_letter(c: char) -> bool {
    matches!(
        c as u32,
        0x01C5
            | 0x01C8
            | 0x01CB
            | 0x01F2
            | 0x1F88..=0x1F8F
            | 0x1F98..=0x1F9F
            | 0x1FA8..=0x1FAF
            | 0x1FBC
            | 0x1FCC
            | 0x1FFC
    )
}

fn is_symbol(c: char) -> bool {
    let u = c as u32;
    matches!(
        u,
        0x0024
            | 0x002B
            | 0x003C..=0x003E
            | 0x005E
            | 0x0060
            | 0x007C
            | 0x007E
            | 0x00A2..=0x00A6
            | 0x00A8..=0x00A9
            | 0x00AC
            | 0x00AE..=0x00B1
            | 0x00B4
            | 0x00B8
            | 0x00D7
            | 0x00F7
            | 0x20A0..=0x20CF
            | 0x2190..=0x2BFF
            | 0xFF04
            | 0xFF0B
            | 0xFF1C..=0xFF1E
            | 0xFF3E
            | 0xFF40
            | 0xFF5C
            | 0xFF5E
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_and_string_membership() {
        let cs = CharacterSet::from_range(b'a' as u32, 26);
        assert!(cs.is_member(b'a' as u32));
        assert!(cs.is_member(b'z' as u32));
        assert!(!cs.is_member(b'A' as u32));
        assert!(cs.has_member_in_plane(0));
        assert!(!cs.has_member_in_plane(1));

        // UTF-16 surrogate pair for U+1F600 (😀): D83D DE00
        let units = [b'x' as u16, 0xD83D, 0xDE00];
        let s = CharacterSet::from_utf16(&units);
        assert!(s.is_member(b'x' as u32));
        assert!(s.is_member(0x1F600));
        assert!(!s.is_member(0xD83D));
        assert!(s.has_member_in_plane(1));
    }

    #[test]
    fn bitmap_roundtrip_with_supplementary_plane() {
        let mut cs = CharacterSet::from_range(b'0' as u32, 10);
        cs.add_range(0x1F600, 3);
        let bytes = cs.bitmap_representation();
        assert_eq!(bytes.len(), PLANE_BYTES + 1 + PLANE_BYTES);
        let decoded = CharacterSet::from_bitmap(&bytes).unwrap();
        assert_eq!(decoded, cs);
        assert!(decoded.is_member(b'5' as u32));
        assert!(decoded.is_member(0x1F602));
        assert!(!decoded.is_member(0x1F603));
    }

    #[test]
    fn invert_union_intersect_superset() {
        let mut a = CharacterSet::from_range(b'a' as u32, 3);
        let b = CharacterSet::from_range(b'b' as u32, 3);
        a.union_with(&b);
        assert!(a.is_member(b'a' as u32));
        assert!(a.is_member(b'd' as u32));
        assert!(a.is_superset_of(&b));

        a.intersect_with(&b);
        assert!(!a.is_member(b'a' as u32));
        assert!(a.is_member(b'b' as u32));

        a.invert();
        assert!(a.is_member(b'a' as u32));
        assert!(!a.is_member(b'b' as u32));
        assert!(a.is_member(0x1F600));
        assert!(a.has_member_in_plane(1));

        let mut c = CharacterSet::empty();
        c.add_range(b'b' as u32, 3);
        c.invert();
        assert_eq!(a, c);
    }

    #[test]
    fn predefined_sets() {
        let ws = CharacterSet::predefined(WHITESPACE).unwrap();
        assert!(ws.is_member(b' ' as u32));
        assert!(ws.is_member(b'\t' as u32));
        assert!(!ws.is_member(b'\n' as u32));

        let wsnl = CharacterSet::predefined(WHITESPACE_AND_NEWLINE).unwrap();
        assert!(wsnl.is_member(b'\n' as u32));
        assert!(wsnl.is_superset_of(&ws));

        let digits = CharacterSet::predefined(DECIMAL_DIGIT).unwrap();
        assert!(digits.is_member(b'0' as u32));
        assert!(digits.is_member(b'9' as u32));
        assert!(!digits.is_member(b'a' as u32));

        let alnum = CharacterSet::predefined(ALPHA_NUMERIC).unwrap();
        assert!(alnum.is_member(b'7' as u32));
        assert!(alnum.is_member(b'Z' as u32));
        assert!(alnum.is_member(0x00E9)); // é

        let illegal = CharacterSet::predefined(ILLEGAL).unwrap();
        assert!(illegal.is_member(0xD800));
        assert!(illegal.is_member(0xFFFF));
        assert!(illegal.is_member(0x1FFFF));
        assert!(!illegal.is_member(b'A' as u32));
    }
}
