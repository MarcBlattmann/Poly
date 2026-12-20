//! Code units: `char` (bytes) and `wchar_t` (UTF-16 units on Windows), so
//! the narrow and wide functions (`strtol` / `wcstol`, `sprintf` /
//! `swprintf`) share one implementation.

const ASCII_U8_MASK: u64 = 0x8080_8080_8080_8080;
const ASCII_U16_MASK: u64 = 0xFF80_FF80_FF80_FF80;

/// Branchless SWAR ASCII lowercase for 8 packed `u8` bytes (all `< 0x80`).
#[inline(always)]
const fn downcase_ascii_u8x8(w: u64) -> u64 {
    let ge_a = w + 0x3F3F_3F3F_3F3F_3F3F;
    let gt_z = w + 0x2525_2525_2525_2525;
    let mask = (ge_a & !gt_z) & 0x8080_8080_8080_8080;
    w ^ (mask >> 2)
}

/// Branchless SWAR ASCII lowercase for 4 packed `u16` units (all `< 0x80`).
#[inline(always)]
const fn downcase_ascii_u16x4(w: u64) -> u64 {
    let ge_a = w + 0x003F_003F_003F_003F;
    let gt_z = w + 0x0025_0025_0025_0025;
    let mask = (ge_a & !gt_z) & 0x0080_0080_0080_0080;
    w ^ (mask >> 2)
}

/// Fast SWAR `memchr`: index of first occurrence of `needle` in `hay`.
#[inline]
pub(crate) fn memchr_u8(hay: &[u8], needle: u8) -> Option<usize> {
    let len = hay.len();
    let mut i = 0;
    let splat = u64::from(needle) * 0x0101_0101_0101_0101;
    while i + 8 <= len {
        // SAFETY: `i + 8 <= len`.
        let w = unsafe { (hay.as_ptr().add(i) as *const u64).read_unaligned() };
        let x = w ^ splat;
        let has_zero = x.wrapping_sub(0x0101_0101_0101_0101) & !x & 0x8080_8080_8080_8080;
        if has_zero != 0 {
            #[cfg(target_endian = "little")]
            let off = (has_zero.trailing_zeros() >> 3) as usize;
            #[cfg(target_endian = "big")]
            let off = (has_zero.leading_zeros() >> 3) as usize;
            return Some(i + off);
        }
        i += 8;
    }
    while i < len {
        if hay[i] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Fast SWAR search for a `u16` in a slice.
#[inline]
pub(crate) fn memchr_u16(hay: &[u16], needle: u16) -> Option<usize> {
    let len = hay.len();
    let mut i = 0;
    let splat = u64::from(needle) * 0x0001_0001_0001_0001;
    while i + 4 <= len {
        // SAFETY: `i + 4 <= len`, reading 4 `u16`s = 8 bytes.
        let w = unsafe { (hay.as_ptr().add(i) as *const u64).read_unaligned() };
        let x = w ^ splat;
        let has_zero = x.wrapping_sub(0x0001_0001_0001_0001) & !x & 0x8000_8000_8000_8000;
        if has_zero != 0 {
            #[cfg(target_endian = "little")]
            let off = (has_zero.trailing_zeros() >> 4) as usize;
            #[cfg(target_endian = "big")]
            let off = (has_zero.leading_zeros() >> 4) as usize;
            return Some(i + off);
        }
        i += 4;
    }
    while i < len {
        if hay[i] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// A code unit of a C string.
pub trait Unit: Copy + Eq + Ord + Default + core::fmt::Debug + 'static {
    /// Whether this is `wchar_t`.
    const WIDE: bool;
    /// The unit with this value (truncated).
    fn from_u32(c: u32) -> Self;
    /// The unit's value, zero-extended.
    fn to_u32(self) -> u32;
    /// An ASCII character as a unit.
    fn ascii(b: u8) -> Self {
        Self::from_u32(u32::from(b))
    }
    /// Whether this is NUL.
    fn is_nul(self) -> bool {
        self.to_u32() == 0
    }
    /// The unit as an ASCII byte, if it is one.
    fn as_ascii(self) -> Option<u8> {
        let v = self.to_u32();
        if v < 0x80 { Some(v as u8) } else { None }
    }

    #[doc(hidden)]
    fn compare_slices(a: &[Self], b: &[Self]) -> i32 {
        match a.cmp(b) {
            core::cmp::Ordering::Less => -1,
            core::cmp::Ordering::Equal => 0,
            core::cmp::Ordering::Greater => 1,
        }
    }

    #[doc(hidden)]
    fn icompare_slices(a: &[Self], b: &[Self]) -> i32 {
        for (x, y) in a.iter().zip(b) {
            let (x, y) = (crate::string::fold(*x), crate::string::fold(*y));
            if x != y {
                return if x < y { -1 } else { 1 };
            }
        }
        (a.len() as i64 - b.len() as i64).signum() as i32
    }

    #[doc(hidden)]
    fn find_subslice(hay: &[Self], needle: &[Self]) -> Option<usize> {
        if needle.is_empty() {
            return Some(0);
        }
        hay.windows(needle.len()).position(|w| w == needle)
    }

    #[doc(hidden)]
    fn span_slice(s: &[Self], set: &[Self], accept: bool) -> usize {
        s.iter().position(|c| set.contains(c) != accept).unwrap_or(s.len())
    }
}

impl Unit for u8 {
    const WIDE: bool = false;
    #[inline]
    fn from_u32(c: u32) -> Self {
        c as u8
    }
    #[inline]
    fn to_u32(self) -> u32 {
        u32::from(self)
    }

    #[inline]
    fn compare_slices(a: &[u8], b: &[u8]) -> i32 {
        match a.cmp(b) {
            core::cmp::Ordering::Less => -1,
            core::cmp::Ordering::Equal => 0,
            core::cmp::Ordering::Greater => 1,
        }
    }

    fn icompare_slices(a: &[u8], b: &[u8]) -> i32 {
        let len = a.len().min(b.len());
        let mut i = 0;
        while i + 8 <= len {
            // SAFETY: `i + 8 <= len <= a.len(), b.len()`.
            let (wa, wb) = unsafe {
                ((a.as_ptr().add(i) as *const u64).read_unaligned(), (b.as_ptr().add(i) as *const u64).read_unaligned())
            };
            if wa == wb {
                i += 8;
                continue;
            }
            if ((wa | wb) & ASCII_U8_MASK) == 0 && downcase_ascii_u8x8(wa) == downcase_ascii_u8x8(wb) {
                i += 8;
                continue;
            }
            for k in 0..8 {
                let x = a[i + k].to_ascii_lowercase();
                let y = b[i + k].to_ascii_lowercase();
                if x != y {
                    return if x < y { -1 } else { 1 };
                }
            }
            i += 8;
        }
        while i < len {
            let x = a[i].to_ascii_lowercase();
            let y = b[i].to_ascii_lowercase();
            if x != y {
                return if x < y { -1 } else { 1 };
            }
            i += 1;
        }
        (a.len() as i64 - b.len() as i64).signum() as i32
    }

    fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
        let nlen = needle.len();
        if nlen == 0 {
            return Some(0);
        }
        if nlen > hay.len() {
            return None;
        }
        let first = needle[0];
        if nlen == 1 {
            return memchr_u8(hay, first);
        }
        let last_idx = nlen - 1;
        let last = needle[last_idx];
        let limit = hay.len() - nlen + 1;
        let mut pos = 0;
        while pos < limit {
            let off = memchr_u8(&hay[pos..limit], first)?;
            let idx = pos + off;
            if hay[idx + last_idx] == last && hay[idx + 1..idx + last_idx] == needle[1..last_idx] {
                return Some(idx);
            }
            pos = idx + 1;
        }
        None
    }

    fn span_slice(s: &[u8], set: &[u8], accept: bool) -> usize {
        // 256-bit stack lookup bitmap: O(|set| + |s|) instead of O(|set| * |s|).
        let mut bits = [0u64; 4];
        for &b in set {
            bits[(b >> 6) as usize] |= 1u64 << (b & 63);
        }
        for (i, &b) in s.iter().enumerate() {
            let in_set = (bits[(b >> 6) as usize] >> (b & 63)) & 1 != 0;
            if in_set != accept {
                return i;
            }
        }
        s.len()
    }
}

impl Unit for u16 {
    const WIDE: bool = true;
    #[inline]
    fn from_u32(c: u32) -> Self {
        c as u16
    }
    #[inline]
    fn to_u32(self) -> u32 {
        u32::from(self)
    }

    fn compare_slices(a: &[u16], b: &[u16]) -> i32 {
        let len = a.len().min(b.len());
        let mut i = 0;
        while i + 4 <= len {
            // SAFETY: `i + 4 <= len <= a.len(), b.len()`, reading 4 `u16`s = 8 bytes.
            let (wa, wb) = unsafe {
                ((a.as_ptr().add(i) as *const u64).read_unaligned(), (b.as_ptr().add(i) as *const u64).read_unaligned())
            };
            if wa != wb {
                break;
            }
            i += 4;
        }
        while i < len {
            if a[i] != b[i] {
                return if a[i] < b[i] { -1 } else { 1 };
            }
            i += 1;
        }
        (a.len() as i64 - b.len() as i64).signum() as i32
    }

    fn icompare_slices(a: &[u16], b: &[u16]) -> i32 {
        let len = a.len().min(b.len());
        let mut i = 0;
        while i + 4 <= len {
            // SAFETY: `i + 4 <= len <= a.len(), b.len()`, reading 4 `u16`s = 8 bytes.
            let (wa, wb) = unsafe {
                ((a.as_ptr().add(i) as *const u64).read_unaligned(), (b.as_ptr().add(i) as *const u64).read_unaligned())
            };
            if wa == wb {
                i += 4;
                continue;
            }
            if ((wa | wb) & ASCII_U16_MASK) == 0 && downcase_ascii_u16x4(wa) == downcase_ascii_u16x4(wb) {
                i += 4;
                continue;
            }
            for k in 0..4 {
                let x = crate::ctype::to_lower_wide(a[i + k]);
                let y = crate::ctype::to_lower_wide(b[i + k]);
                if x != y {
                    return if x < y { -1 } else { 1 };
                }
            }
            i += 4;
        }
        while i < len {
            let x = crate::ctype::to_lower_wide(a[i]);
            let y = crate::ctype::to_lower_wide(b[i]);
            if x != y {
                return if x < y { -1 } else { 1 };
            }
            i += 1;
        }
        (a.len() as i64 - b.len() as i64).signum() as i32
    }

    fn find_subslice(hay: &[u16], needle: &[u16]) -> Option<usize> {
        let nlen = needle.len();
        if nlen == 0 {
            return Some(0);
        }
        if nlen > hay.len() {
            return None;
        }
        let first = needle[0];
        if nlen == 1 {
            return memchr_u16(hay, first);
        }
        let last_idx = nlen - 1;
        let last = needle[last_idx];
        let limit = hay.len() - nlen + 1;
        let mut pos = 0;
        while pos < limit {
            let off = memchr_u16(&hay[pos..limit], first)?;
            let idx = pos + off;
            if hay[idx + last_idx] == last && hay[idx + 1..idx + last_idx] == needle[1..last_idx] {
                return Some(idx);
            }
            pos = idx + 1;
        }
        None
    }
}

/// The length of a NUL-terminated string, in units.
///
/// # Safety
/// `s` points to a NUL-terminated string.
pub unsafe fn len<C: Unit>(s: *const C) -> usize {
    let mut n = 0;
    loop {
        // SAFETY: the caller's string is readable up to its NUL; each check stops at NUL.
        unsafe {
            let p = s.add(n);
            if (*p).is_nul() {
                return n;
            }
            if (*p.add(1)).is_nul() {
                return n + 1;
            }
            if (*p.add(2)).is_nul() {
                return n + 2;
            }
            if (*p.add(3)).is_nul() {
                return n + 3;
            }
        }
        n += 4;
    }
}

/// A NUL-terminated string as a slice, without the NUL.
///
/// # Safety
/// `s` points to a NUL-terminated string that outlives `'a`.
pub unsafe fn slice<'a, C: Unit>(s: *const C) -> &'a [C] {
    // SAFETY: the caller's contract; `len` units are readable.
    unsafe { core::slice::from_raw_parts(s, len(s)) }
}

/// At most `max` units of a string that may lack its NUL (`strnlen`).
///
/// # Safety
/// `s` is readable up to its NUL or `max` units, whichever comes first.
pub unsafe fn slice_max<'a, C: Unit>(s: *const C, max: usize) -> &'a [C] {
    let mut n = 0;
    while n + 4 <= max {
        // SAFETY: `n < max` and we stop immediately upon reading NUL.
        unsafe {
            let p = s.add(n);
            if (*p).is_nul() {
                return core::slice::from_raw_parts(s, n);
            }
            if (*p.add(1)).is_nul() {
                return core::slice::from_raw_parts(s, n + 1);
            }
            if (*p.add(2)).is_nul() {
                return core::slice::from_raw_parts(s, n + 2);
            }
            if (*p.add(3)).is_nul() {
                return core::slice::from_raw_parts(s, n + 3);
            }
        }
        n += 4;
    }
    // SAFETY: the caller's contract.
    while n < max && !unsafe { *s.add(n) }.is_nul() {
        n += 1;
    }
    // SAFETY: `n` units were just read.
    unsafe { core::slice::from_raw_parts(s, n) }
}

/// The "C" locale's narrow ↔ wide conversions (`mbtowc` / `wctomb`): a
/// byte is the code point of the same value, and a wide character above
/// 0xFF has no narrow form (to be confirmed by the spec agent: Poly reads
/// the "C" locale's `LC_CTYPE` as ISO-8859-1, so `%ls` of other characters
/// fails with `EILSEQ`).
pub fn c_locale_to_wide(b: u8) -> u16 {
    u16::from(b)
}

/// See [`c_locale_to_wide`].
pub fn c_locale_to_narrow(c: u16) -> Option<u8> {
    u8::try_from(c).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths() {
        let s = b"abc\0def";
        // SAFETY: NUL-terminated.
        assert_eq!(unsafe { len(s.as_ptr()) }, 3);
        let w: [u16; 3] = [0x41, 0x100, 0];
        // SAFETY: NUL-terminated.
        assert_eq!(unsafe { slice(w.as_ptr()) }, &[0x41, 0x100]);
        // SAFETY: four readable bytes.
        assert_eq!(unsafe { slice_max(b"abcd".as_ptr(), 2) }, b"ab");
        assert_eq!(c_locale_to_narrow(0xE9), Some(0xE9));
        assert_eq!(c_locale_to_narrow(0x20AC), None);
        const { assert!(<u16 as Unit>::WIDE && !<u8 as Unit>::WIDE) };
        assert_eq!(u8::ascii(b'x').as_ascii(), Some(b'x'));
        assert_eq!(0xE9u8.as_ascii(), None);
    }
}
