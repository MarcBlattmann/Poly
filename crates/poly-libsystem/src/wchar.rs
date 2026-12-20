//! Wide-character string functions (Darwin `wchar_t` is `i32` / UTF-32) and
//! UTF-8 <-> UTF-32 conversion helpers for `mbrlen_l`, `mbrtowc_l`,
//! `mbsnrtowcs_l`, `mbsrtowcs_l`, `mbtowc_l`, `wcrtomb_l`, and `wcsnrtombs_l`.

use core::ptr;

/// Darwin `wchar_t` (32-bit signed UTF-32 code point).
pub type Wchar = i32;

/// POSIX `(size_t)-1`: invalid multibyte or wide character sequence (`EILSEQ`).
pub const EILSEQ_RESULT: usize = usize::MAX;

/// POSIX `(size_t)-2`: incomplete multibyte character sequence.
pub const INCOMPLETE_RESULT: usize = usize::MAX - 1;

/// `wcslen`.
///
/// # Safety
/// `s` must point to a NUL-terminated array of `Wchar`.
pub unsafe fn wcslen(s: *const Wchar) -> usize {
    let mut n = 0;
    // SAFETY: caller guarantees `s` is NUL-terminated.
    while unsafe { *s.add(n) } != 0 {
        n += 1;
    }
    n
}

/// `wcsncmp` (`wcscmp` with `usize::MAX`).
///
/// # Safety
/// Both pointers must be NUL-terminated or have at least `n` readable elements.
pub unsafe fn wcsncmp(a: *const Wchar, b: *const Wchar, n: usize) -> i32 {
    for i in 0..n {
        // SAFETY: caller guarantees both arrays are readable until NUL or `n`.
        let (x, y) = unsafe { (*a.add(i), *b.add(i)) };
        if x != y {
            return if x < y { -1 } else { 1 };
        }
        if x == 0 {
            return 0;
        }
    }
    0
}

/// `wcscmp`.
///
/// # Safety
/// Both pointers must point to NUL-terminated arrays of `Wchar`.
pub unsafe fn wcscmp(a: *const Wchar, b: *const Wchar) -> i32 {
    // SAFETY: caller guarantees both arrays are NUL-terminated.
    unsafe { wcsncmp(a, b, usize::MAX) }
}

/// `wcscpy`.
///
/// # Safety
/// `src` must be NUL-terminated and `dst` must have space for `wcslen(src) + 1`
/// elements without overlapping `src`.
pub unsafe fn wcscpy(dst: *mut Wchar, src: *const Wchar) -> *mut Wchar {
    let mut i = 0;
    loop {
        // SAFETY: caller guarantees `src` is NUL-terminated and `dst` has space.
        let c = unsafe { *src.add(i) };
        // SAFETY: same.
        unsafe { *dst.add(i) = c };
        if c == 0 {
            break;
        }
        i += 1;
    }
    dst
}

/// `wcschr`.
///
/// # Safety
/// `s` must point to a NUL-terminated array of `Wchar`.
pub unsafe fn wcschr(s: *const Wchar, c: Wchar) -> *mut Wchar {
    let mut i = 0;
    loop {
        // SAFETY: caller guarantees `s` is NUL-terminated.
        let p = unsafe { s.add(i) };
        // SAFETY: `p` is within the NUL-terminated string.
        let x = unsafe { *p };
        if x == c {
            return p.cast_mut();
        }
        if x == 0 {
            return ptr::null_mut();
        }
        i += 1;
    }
}

/// `wcspbrk`.
///
/// # Safety
/// Both `s` and `accept` must point to NUL-terminated arrays of `Wchar`.
pub unsafe fn wcspbrk(s: *const Wchar, accept: *const Wchar) -> *mut Wchar {
    let mut i = 0;
    loop {
        // SAFETY: caller guarantees `s` is NUL-terminated.
        let p = unsafe { s.add(i) };
        // SAFETY: `p` is within `s`.
        let x = unsafe { *p };
        if x == 0 {
            return ptr::null_mut();
        }
        let mut j = 0;
        loop {
            // SAFETY: caller guarantees `accept` is NUL-terminated.
            let a = unsafe { *accept.add(j) };
            if a == 0 {
                break;
            }
            if a == x {
                return p.cast_mut();
            }
            j += 1;
        }
        i += 1;
    }
}

/// `wmemchr`.
///
/// # Safety
/// `s` must have at least `n` readable elements.
pub unsafe fn wmemchr(s: *const Wchar, c: Wchar, n: usize) -> *mut Wchar {
    for i in 0..n {
        // SAFETY: caller guarantees `s` has `n` readable elements.
        let p = unsafe { s.add(i) };
        // SAFETY: `i < n`.
        if unsafe { *p } == c {
            return p.cast_mut();
        }
    }
    ptr::null_mut()
}

/// `wmemcmp`.
///
/// # Safety
/// Both `a` and `b` must have at least `n` readable elements.
pub unsafe fn wmemcmp(a: *const Wchar, b: *const Wchar, n: usize) -> i32 {
    for i in 0..n {
        // SAFETY: caller guarantees both arrays have `n` readable elements.
        let (x, y) = unsafe { (*a.add(i), *b.add(i)) };
        if x != y {
            return if x < y { -1 } else { 1 };
        }
    }
    0
}

#[inline]
const fn is_wspace(c: Wchar) -> bool {
    matches!(c, 0x20 | 0x09 | 0x0a | 0x0d | 0x0b | 0x0c)
}

#[inline]
const fn digit_value(c: Wchar) -> Option<u32> {
    if c >= b'0' as i32 && c <= b'9' as i32 {
        Some((c - b'0' as i32) as u32)
    } else if c >= b'a' as i32 && c <= b'z' as i32 {
        Some((c - b'a' as i32 + 10) as u32)
    } else if c >= b'A' as i32 && c <= b'Z' as i32 {
        Some((c - b'A' as i32 + 10) as u32)
    } else {
        None
    }
}

/// `wcstol`: parses a wide string as a signed integer (`isize`), storing the
/// stop pointer in `endptr` when non-null.
///
/// # Safety
/// `s` must point to a NUL-terminated array of `Wchar`, and `endptr`, if
/// non-null, must be valid for a write of `*const Wchar`.
pub unsafe fn wcstol(s: *const Wchar, endptr: *mut *const Wchar, mut base: i32) -> isize {
    let mut i = 0;
    // SAFETY: caller guarantees `s` is NUL-terminated.
    while is_wspace(unsafe { *s.add(i) }) {
        i += 1;
    }

    // SAFETY: caller guarantees `s` is NUL-terminated.
    let neg = match unsafe { *s.add(i) } {
        c if c == b'-' as i32 => {
            i += 1;
            true
        }
        c if c == b'+' as i32 => {
            i += 1;
            false
        }
        _ => false,
    };

    if base != 0 && !(2..=36).contains(&base) {
        if !endptr.is_null() {
            // SAFETY: caller guarantees `endptr` is writable when non-null.
            unsafe { *endptr = s };
        }
        return 0;
    }

    // SAFETY: reading within the NUL-terminated string.
    let c0 = unsafe { *s.add(i) };
    if (base == 0 || base == 16) && c0 == b'0' as i32 && {
        // SAFETY: `c0` is non-NUL, so `s.add(i + 1)` is in bounds.
        let c1 = unsafe { *s.add(i + 1) };
        c1 == b'x' as i32 || c1 == b'X' as i32
    } {
        // SAFETY: `s.add(i + 1)` is non-NUL, so `s.add(i + 2)` is in bounds.
        if let Some(d) = digit_value(unsafe { *s.add(i + 2) })
            && d < 16
        {
            base = 16;
            i += 2;
        }
    }
    if base == 0 {
        base = if c0 == b'0' as i32 { 8 } else { 10 };
    }

    let radix = base as u32;
    let cutoff = if neg { (isize::MAX as usize) + 1 } else { isize::MAX as usize };
    let mut acc: usize = 0;
    let mut overflow = false;
    let mut any = false;

    loop {
        // SAFETY: caller guarantees `s` is NUL-terminated.
        let c = unsafe { *s.add(i) };
        let Some(d) = digit_value(c) else {
            break;
        };
        if d >= radix {
            break;
        }
        any = true;
        if let Some(next) = acc.checked_mul(radix as usize).and_then(|v| v.checked_add(d as usize))
            && next <= cutoff
        {
            acc = next;
        } else {
            overflow = true;
        }
        i += 1;
    }

    if !endptr.is_null() {
        let stop = if any {
            // SAFETY: `i` does not exceed the string length.
            unsafe { s.add(i) }
        } else {
            s
        };
        // SAFETY: caller guarantees `endptr` is writable when non-null.
        unsafe { *endptr = stop };
    }

    if !any {
        return 0;
    }
    if overflow {
        return if neg { isize::MIN } else { isize::MAX };
    }
    if neg { acc.wrapping_neg() as isize } else { acc as isize }
}

/// Error returned by [`decode_utf8_one`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// More input bytes are needed to complete the sequence.
    Incomplete,
    /// Invalid UTF-8 byte sequence (`EILSEQ`).
    Invalid,
}

/// Decodes a single UTF-8 code point from `src` into a Darwin UTF-32 `Wchar`.
///
/// Rejects overlong encodings, UTF-16 surrogates (`0xD800..=0xDFFF`), and code
/// points above `0x10_FFFF`.
pub fn decode_utf8_one(src: &[u8]) -> Result<(Wchar, usize), DecodeError> {
    if src.is_empty() {
        return Err(DecodeError::Incomplete);
    }
    let b0 = src[0];
    if b0 < 0x80 {
        return Ok((i32::from(b0), 1));
    }
    let (len, min_cp, mut cp) = if (b0 & 0xe0) == 0xc0 {
        (2usize, 0x80u32, u32::from(b0 & 0x1f))
    } else if (b0 & 0xf0) == 0xe0 {
        (3usize, 0x800u32, u32::from(b0 & 0x0f))
    } else if (b0 & 0xf8) == 0xf0 {
        (4usize, 0x10_000u32, u32::from(b0 & 0x07))
    } else {
        return Err(DecodeError::Invalid);
    };

    for &b in &src[1..src.len().min(len)] {
        if (b & 0xc0) != 0x80 {
            return Err(DecodeError::Invalid);
        }
        cp = (cp << 6) | u32::from(b & 0x3f);
    }
    if src.len() < len {
        return Err(DecodeError::Incomplete);
    }
    if cp < min_cp || cp > 0x10_ffff || (0xd800..=0xdfff).contains(&cp) {
        return Err(DecodeError::Invalid);
    }
    Ok((cp as Wchar, len))
}

/// Encodes a single Darwin UTF-32 `Wchar` as UTF-8 into `dst`.
///
/// Returns `Some(bytes_written)` on success, or `None` if `wc` is not a valid
/// Unicode scalar value or `dst` is too small.
pub fn encode_utf8_one(wc: Wchar, dst: &mut [u8]) -> Option<usize> {
    let ch = char::from_u32(wc as u32)?;
    let mut tmp = [0u8; 4];
    let encoded = ch.encode_utf8(&mut tmp).as_bytes();
    if dst.len() < encoded.len() {
        return None;
    }
    dst[..encoded.len()].copy_from_slice(encoded);
    Some(encoded.len())
}

/// `mbrlen_l` for a UTF-8 locale (stateless).
pub fn mbrlen_l(src: &[u8]) -> usize {
    match decode_utf8_one(src) {
        Ok((0, _)) => 0,
        Ok((_, len)) => len,
        Err(DecodeError::Incomplete) => INCOMPLETE_RESULT,
        Err(DecodeError::Invalid) => EILSEQ_RESULT,
    }
}

/// `mbrtowc_l` for a UTF-8 locale (stateless).
pub fn mbrtowc_l(pwc: Option<&mut Wchar>, src: &[u8]) -> usize {
    match decode_utf8_one(src) {
        Ok((wc, len)) => {
            if let Some(out) = pwc {
                *out = wc;
            }
            if wc == 0 { 0 } else { len }
        }
        Err(DecodeError::Incomplete) => INCOMPLETE_RESULT,
        Err(DecodeError::Invalid) => EILSEQ_RESULT,
    }
}

/// `mbtowc_l` for a UTF-8 locale (stateless).
pub fn mbtowc_l(pwc: Option<&mut Wchar>, src: &[u8]) -> i32 {
    match decode_utf8_one(src) {
        Ok((wc, len)) => {
            if let Some(out) = pwc {
                *out = wc;
            }
            if wc == 0 { 0 } else { len as i32 }
        }
        Err(_) => -1,
    }
}

/// `wcrtomb_l` for a UTF-8 locale (stateless).
pub fn wcrtomb_l(dst: &mut [u8], wc: Wchar) -> usize {
    encode_utf8_one(wc, dst).unwrap_or(EILSEQ_RESULT)
}

/// Result of a string-level multibyte <-> wide conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StrConvResult {
    /// Number of output units written (excluding NUL), or [`EILSEQ_RESULT`].
    pub count: usize,
    /// Number of input units consumed (including NUL when `hit_nul` is true).
    pub consumed: usize,
    /// True if conversion stopped after converting a NUL terminator.
    pub hit_nul: bool,
}

/// `mbsnrtowcs_l` for a UTF-8 locale: converts up to `nms` bytes from `src`
/// into `dst` (or counts without writing when `dst` is `None`).
pub fn mbsnrtowcs_l(mut dst: Option<&mut [Wchar]>, src: &[u8], nms: usize) -> StrConvResult {
    let limit = src.len().min(nms);
    let mut si = 0;
    let mut di = 0;

    while si < limit {
        if let Some(out) = dst.as_deref()
            && di >= out.len()
        {
            break;
        }
        match decode_utf8_one(&src[si..limit]) {
            Ok((wc, len)) => {
                if let Some(out) = dst.as_deref_mut() {
                    out[di] = wc;
                }
                si += len;
                if wc == 0 {
                    return StrConvResult { count: di, consumed: si, hit_nul: true };
                }
                di += 1;
            }
            Err(DecodeError::Incomplete) => {
                // Stop before an incomplete trailing sequence when capped by `nms`.
                break;
            }
            Err(DecodeError::Invalid) => {
                return StrConvResult { count: EILSEQ_RESULT, consumed: si, hit_nul: false };
            }
        }
    }
    StrConvResult { count: di, consumed: si, hit_nul: false }
}

/// `mbsrtowcs_l` for a UTF-8 locale.
pub fn mbsrtowcs_l(dst: Option<&mut [Wchar]>, src: &[u8]) -> StrConvResult {
    mbsnrtowcs_l(dst, src, src.len())
}

/// `wcsnrtombs_l` for a UTF-8 locale: converts up to `nwc` wide characters from
/// `src` into `dst` (or counts without writing when `dst` is `None`).
pub fn wcsnrtombs_l(mut dst: Option<&mut [u8]>, src: &[Wchar], nwc: usize) -> StrConvResult {
    let limit = src.len().min(nwc);
    let mut si = 0;
    let mut di = 0;
    let mut tmp = [0u8; 4];

    while si < limit {
        let wc = src[si];
        let Some(len) = encode_utf8_one(wc, &mut tmp) else {
            return StrConvResult { count: EILSEQ_RESULT, consumed: si, hit_nul: false };
        };
        if let Some(out) = dst.as_deref_mut() {
            if di + len > out.len() {
                break;
            }
            out[di..di + len].copy_from_slice(&tmp[..len]);
        }
        si += 1;
        if wc == 0 {
            return StrConvResult { count: di, consumed: si, hit_nul: true };
        }
        di += len;
    }
    StrConvResult { count: di, consumed: si, hit_nul: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_string_ops() {
        let a = ['h' as Wchar, 'e' as Wchar, 'l' as Wchar, 'l' as Wchar, 'o' as Wchar, 0];
        let b = ['h' as Wchar, 'e' as Wchar, 'l' as Wchar, 'p' as Wchar, 0];
        // SAFETY: both arrays are NUL-terminated.
        unsafe {
            assert_eq!(wcslen(a.as_ptr()), 5);
            assert!(wcscmp(a.as_ptr(), b.as_ptr()) < 0);
            assert_eq!(wcsncmp(a.as_ptr(), b.as_ptr(), 3), 0);
            assert!(!wcschr(a.as_ptr(), 'l' as Wchar).is_null());
            assert!(wcschr(a.as_ptr(), 'z' as Wchar).is_null());
            let hit = wcspbrk(a.as_ptr(), b.as_ptr());
            assert_eq!(hit, a.as_ptr().cast_mut());
            assert!(!wmemchr(a.as_ptr(), 'o' as Wchar, 5).is_null());
            assert_eq!(wmemcmp(a.as_ptr(), b.as_ptr(), 3), 0);
        }

        let mut dst = [0 as Wchar; 8];
        // SAFETY: `dst` has room for `a` including NUL.
        unsafe {
            wcscpy(dst.as_mut_ptr(), a.as_ptr());
            assert_eq!(wcscmp(dst.as_ptr(), a.as_ptr()), 0);
        }
    }

    #[test]
    fn wcstol_bases_and_overflow() {
        let s = [
            b' ' as Wchar,
            b'-' as Wchar,
            b'0' as Wchar,
            b'x' as Wchar,
            b'1' as Wchar,
            b'a' as Wchar,
            b'z' as Wchar,
            0,
        ];
        let mut end = ptr::null();
        // SAFETY: `s` is NUL-terminated and `end` is writable.
        let v = unsafe { wcstol(s.as_ptr(), &raw mut end, 0) };
        assert_eq!(v, -26);
        // SAFETY: `end` points to `'z'` inside `s`.
        assert_eq!(unsafe { *end }, b'z' as Wchar);
    }

    #[test]
    fn utf8_roundtrip_and_errors() {
        let utf8 = "aé中𝄞\0".as_bytes();
        let mut wbuf = [0 as Wchar; 8];
        let res = mbsrtowcs_l(Some(&mut wbuf), utf8);
        assert_eq!(res.count, 4);
        assert!(res.hit_nul);
        assert_eq!(&wbuf[..5], &['a' as Wchar, 'é' as Wchar, '中' as Wchar, 0x1_D11E, 0]);

        let mut out = [0u8; 16];
        let back = wcsnrtombs_l(Some(&mut out), &wbuf, wbuf.len());
        assert!(back.hit_nul);
        assert_eq!(&out[..back.count + 1], utf8);

        // Overlong 2-byte encoding of '/' and surrogate U+D800 must be rejected.
        assert_eq!(decode_utf8_one(&[0xc0, 0xaf]), Err(DecodeError::Invalid));
        assert_eq!(decode_utf8_one(&[0xed, 0xa0, 0x80]), Err(DecodeError::Invalid));
        assert_eq!(mbrlen_l(&[0xe2, 0x82]), INCOMPLETE_RESULT);
        let mut tmp = [0u8; 4];
        assert_eq!(wcrtomb_l(&mut tmp, 0xd800), EILSEQ_RESULT);
    }
}
