//! Darwin `<runetype.h>` locale table (`RuneLocale`, `DEFAULT_RUNE_LOCALE`),
//! character classification/casing, case-insensitive string comparisons,
//! `strspn`/`strcspn`/`strtok_r`, `memset_pattern16`, POSIX `dirname_into`,
//! `fnmatch`, `strerror_bytes`, and `strsignal_bytes`.

use core::ptr;

/// Darwin `_CACHED_RUNES`.
pub const CACHED_RUNES: usize = 256;

// Darwin `<_ctype.h>` bitmasks.
pub const CTYPE_A: u32 = 0x0000_0100; // Alpha
pub const CTYPE_C: u32 = 0x0000_0200; // Control
pub const CTYPE_D: u32 = 0x0000_0400; // Digit
pub const CTYPE_G: u32 = 0x0000_0800; // Graph
pub const CTYPE_L: u32 = 0x0000_1000; // Lower
pub const CTYPE_P: u32 = 0x0000_2000; // Punct
pub const CTYPE_S: u32 = 0x0000_4000; // Space
pub const CTYPE_U: u32 = 0x0000_8000; // Upper
pub const CTYPE_X: u32 = 0x0001_0000; // Xdigit
pub const CTYPE_B: u32 = 0x0002_0000; // Blank
pub const CTYPE_R: u32 = 0x0004_0000; // Print
pub const CTYPE_I: u32 = 0x0008_0000; // Ideogram
pub const CTYPE_T: u32 = 0x0010_0000; // Special
pub const CTYPE_Q: u32 = 0x0020_0000; // Phonogram
pub const CTYPE_N: u32 = 0x0040_0000; // Number
pub const CTYPE_SW1: u32 = 0x4000_0000; // Width 1

/// Darwin `_RuneRange` from `<runetype.h>`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RuneRange {
    pub nranges: i32,
    pub ranges: usize,
}

/// Darwin `_RuneLocale` from `<runetype.h>` (64-bit layout).
///
/// Exact field offsets:
/// - `runetype`: 64
/// - `maplower`: 1088
/// - `mapupper`: 2112
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RuneLocale {
    pub magic: [u8; 8],
    pub encoding: [u8; 32],
    pub sgetrune: usize,
    pub sputrune: usize,
    pub invalid_rune: i32,
    pub runetype: [u32; CACHED_RUNES],
    pub maplower: [i32; CACHED_RUNES],
    pub mapupper: [i32; CACHED_RUNES],
    pub runetype_ext: RuneRange,
    pub maplower_ext: RuneRange,
    pub mapupper_ext: RuneRange,
    pub variable: usize,
    pub variable_len: i32,
    pub ncharclasses: i32,
    pub charclasses: usize,
}

const fn build_default_rune_locale() -> RuneLocale {
    let mut encoding = [0u8; 32];
    encoding[0] = b'N';
    encoding[1] = b'O';
    encoding[2] = b'N';
    encoding[3] = b'E';

    let mut runetype = [0u32; CACHED_RUNES];
    let mut maplower = [0i32; CACHED_RUNES];
    let mut mapupper = [0i32; CACHED_RUNES];

    let mut i = 0usize;
    while i < CACHED_RUNES {
        maplower[i] = i as i32;
        mapupper[i] = i as i32;
        let b = i as u8;
        let mut flags = 0u32;
        if b < 0x20 || b == 0x7f {
            flags |= CTYPE_C;
        }
        if matches!(b, b' ' | b'\t') {
            flags |= CTYPE_B;
        }
        if matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
            flags |= CTYPE_S;
        }
        if b >= 0x20 && b <= 0x7e {
            flags |= CTYPE_R | CTYPE_SW1;
        }
        if b >= 0x21 && b <= 0x7e {
            flags |= CTYPE_G;
        }
        if b >= b'0' && b <= b'9' {
            flags |= CTYPE_D | CTYPE_X | CTYPE_N;
        }
        if b >= b'A' && b <= b'Z' {
            flags |= CTYPE_A | CTYPE_U;
            if b <= b'F' {
                flags |= CTYPE_X;
            }
            maplower[i] = (b + 32) as i32;
        }
        if b >= b'a' && b <= b'z' {
            flags |= CTYPE_A | CTYPE_L;
            if b <= b'f' {
                flags |= CTYPE_X;
            }
            mapupper[i] = (b - 32) as i32;
        }
        if (b >= 0x21 && b <= 0x2f) || (b >= 0x3a && b <= 0x40) || (b >= 0x5b && b <= 0x60) || (b >= 0x7b && b <= 0x7e)
        {
            flags |= CTYPE_P;
        }
        runetype[i] = flags;
        i += 1;
    }

    RuneLocale {
        magic: *b"RuneMagA",
        encoding,
        sgetrune: 0,
        sputrune: 0,
        invalid_rune: -3, // _INVALID_RUNE
        runetype,
        maplower,
        mapupper,
        runetype_ext: RuneRange { nranges: 0, ranges: 0 },
        maplower_ext: RuneRange { nranges: 0, ranges: 0 },
        mapupper_ext: RuneRange { nranges: 0, ranges: 0 },
        variable: 0,
        variable_len: 0,
        ncharclasses: 0,
        charclasses: 0,
    }
}

/// Default C/POSIX `_RuneLocale` (`_DefaultRuneLocale`).
pub static DEFAULT_RUNE_LOCALE: RuneLocale = build_default_rune_locale();

/// Darwin `__maskrune`: returns non-zero if `c` has any flag in `f`.
pub const fn maskrune(c: i32, f: u32) -> i32 {
    if c < 0 || c >= CACHED_RUNES as i32 {
        return 0;
    }
    (DEFAULT_RUNE_LOCALE.runetype[c as usize] & f) as i32
}

/// `tolower`.
pub const fn tolower(c: i32) -> i32 {
    if c < 0 || c >= CACHED_RUNES as i32 {
        return c;
    }
    DEFAULT_RUNE_LOCALE.maplower[c as usize]
}

/// `toupper`.
pub const fn toupper(c: i32) -> i32 {
    if c < 0 || c >= CACHED_RUNES as i32 {
        return c;
    }
    DEFAULT_RUNE_LOCALE.mapupper[c as usize]
}

/// `strncasecmp`.
///
/// # Safety
/// Both `a` and `b` must be NUL-terminated or have at least `n` readable bytes.
pub unsafe fn strncasecmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    for i in 0..n {
        // SAFETY: caller guarantees readability until NUL or `n`.
        let (x, y) = unsafe { (*a.add(i), *b.add(i)) };
        let lx = tolower(i32::from(x));
        let ly = tolower(i32::from(y));
        if lx != ly {
            return lx - ly;
        }
        if x == 0 {
            return 0;
        }
    }
    0
}

/// `strcasecmp`.
///
/// # Safety
/// Both `a` and `b` must be NUL-terminated byte strings.
pub unsafe fn strcasecmp(a: *const u8, b: *const u8) -> i32 {
    // SAFETY: caller guarantees both strings are NUL-terminated.
    unsafe { strncasecmp(a, b, usize::MAX) }
}

/// `strspn`.
///
/// # Safety
/// Both `s` and `accept` must be NUL-terminated byte strings.
pub unsafe fn strspn(s: *const u8, accept: *const u8) -> usize {
    let mut table = [false; 256];
    let mut j = 0;
    // SAFETY: caller guarantees `accept` is NUL-terminated.
    while unsafe { *accept.add(j) } != 0 {
        // SAFETY: checked non-NUL immediately above.
        table[unsafe { *accept.add(j) } as usize] = true;
        j += 1;
    }
    let mut i = 0;
    // SAFETY: caller guarantees `s` is NUL-terminated.
    while unsafe { *s.add(i) } != 0 && table[unsafe { *s.add(i) } as usize] {
        i += 1;
    }
    i
}

/// `strcspn`.
///
/// # Safety
/// Both `s` and `reject` must be NUL-terminated byte strings.
pub unsafe fn strcspn(s: *const u8, reject: *const u8) -> usize {
    let mut table = [true; 256];
    table[0] = false;
    let mut j = 0;
    // SAFETY: caller guarantees `reject` is NUL-terminated.
    while unsafe { *reject.add(j) } != 0 {
        // SAFETY: checked non-NUL immediately above.
        table[unsafe { *reject.add(j) } as usize] = false;
        j += 1;
    }
    let mut i = 0;
    // SAFETY: caller guarantees `s` is NUL-terminated.
    while table[unsafe { *s.add(i) } as usize] {
        i += 1;
    }
    i
}

/// `strtok_r`.
///
/// # Safety
/// `delim` must be NUL-terminated, `saveptr` must be valid for read/write, and
/// either `s` or `*saveptr` must point to a mutable NUL-terminated string.
pub unsafe fn strtok_r(mut s: *mut u8, delim: *const u8, saveptr: *mut *mut u8) -> *mut u8 {
    if s.is_null() {
        // SAFETY: caller guarantees `saveptr` is valid.
        s = unsafe { *saveptr };
        if s.is_null() {
            return ptr::null_mut();
        }
    }
    // SAFETY: `s` and `delim` are NUL-terminated.
    s = unsafe { s.add(strspn(s, delim)) };
    // SAFETY: `s` points within the NUL-terminated buffer.
    if unsafe { *s } == 0 {
        // SAFETY: caller guarantees `saveptr` is writable.
        unsafe { *saveptr = s };
        return ptr::null_mut();
    }
    let token = s;
    // SAFETY: `token` and `delim` are NUL-terminated.
    let end = unsafe { token.add(strcspn(token, delim)) };
    // SAFETY: `end` points within the NUL-terminated buffer.
    if unsafe { *end } != 0 {
        // SAFETY: caller guarantees the string buffer is mutable.
        unsafe {
            *end = 0;
            *saveptr = end.add(1);
        }
    } else {
        // SAFETY: caller guarantees `saveptr` is writable.
        unsafe { *saveptr = end };
    }
    token
}

/// Darwin `memset_pattern16(b, pattern16, len)`.
///
/// Fills `len` bytes at `b` with the 16-byte pattern repeated, truncating the
/// last copy if `len % 16 != 0`. Does nothing when `len == 0` (tolerates null).
/// Works with any alignment for both `b` and `pattern16`.
///
/// # Safety
/// If `len > 0`, `b` must be valid for writes of `len` bytes and `pattern16`
/// must be valid for reads of 16 bytes (non-overlapping with `b`).
pub unsafe fn memset_pattern16(b: *mut u8, pattern16: *const u8, len: usize) {
    if len == 0 {
        return;
    }
    // SAFETY: caller guarantees `pattern16` has 16 readable bytes at any alignment.
    let pat = unsafe { ptr::read_unaligned(pattern16.cast::<[u8; 16]>()) };
    let mut off = 0;
    while off + 16 <= len {
        // SAFETY: `off + 16 <= len` and `write_unaligned` handles any alignment.
        unsafe { ptr::write_unaligned(b.add(off).cast::<[u8; 16]>(), pat) };
        off += 16;
    }
    let rem = len - off;
    if rem > 0 {
        // SAFETY: `off + rem == len` and `rem < 16`.
        unsafe { ptr::copy_nonoverlapping(pat.as_ptr(), b.add(off), rem) };
    }
}

/// POSIX `dirname` writing into caller-provided `buf` (size `buf_len`).
///
/// Returns `buf` on success, or null if `buf` is null or too small.
///
/// # Safety
/// If `path` is non-null it must be NUL-terminated. `buf` must have `buf_len`
/// writable bytes when non-null.
pub unsafe fn dirname_into(path: *const u8, buf: *mut u8, buf_len: usize) -> *mut u8 {
    if buf.is_null() || buf_len < 2 {
        return ptr::null_mut();
    }
    if path.is_null() {
        // SAFETY: `buf_len >= 2`.
        unsafe {
            *buf = b'.';
            *buf.add(1) = 0;
        }
        return buf;
    }
    let mut len = 0;
    // SAFETY: caller guarantees `path` is NUL-terminated.
    while unsafe { *path.add(len) } != 0 {
        len += 1;
    }
    if len == 0 {
        // SAFETY: `buf_len >= 2`.
        unsafe {
            *buf = b'.';
            *buf.add(1) = 0;
        }
        return buf;
    }
    // Strip trailing slashes.
    // SAFETY: `len > 0` implies `len - 1` is strictly before the terminating NUL.
    while len > 0 && unsafe { *path.add(len - 1) } == b'/' {
        len -= 1;
    }
    if len == 0 {
        // All slashes -> "/".
        // SAFETY: `buf_len >= 2`.
        unsafe {
            *buf = b'/';
            *buf.add(1) = 0;
        }
        return buf;
    }
    // Strip last path component.
    // SAFETY: `len > 0` implies `len - 1` is within the string.
    while len > 0 && unsafe { *path.add(len - 1) } != b'/' {
        len -= 1;
    }
    if len == 0 {
        // No slash -> ".".
        // SAFETY: `buf_len >= 2`.
        unsafe {
            *buf = b'.';
            *buf.add(1) = 0;
        }
        return buf;
    }
    // Strip trailing slashes before the removed component.
    // SAFETY: `len > 1` implies `len - 1` is within the string.
    while len > 1 && unsafe { *path.add(len - 1) } == b'/' {
        len -= 1;
    }
    if len + 1 > buf_len {
        return ptr::null_mut();
    }
    // SAFETY: `len` bytes are readable from `path` and `len + 1 <= buf_len`.
    unsafe {
        ptr::copy_nonoverlapping(path, buf, len);
        *buf.add(len) = 0;
    }
    buf
}

// Darwin `<fnmatch.h>` constants.
pub const FNM_NOMATCH: i32 = 1;
pub const FNM_NOESCAPE: i32 = 0x01;
pub const FNM_PATHNAME: i32 = 0x02;
pub const FNM_PERIOD: i32 = 0x04;
pub const FNM_CASEFOLD: i32 = 0x10;

/// POSIX/Darwin `fnmatch`.
///
/// Returns `0` on match and [`FNM_NOMATCH`] otherwise.
///
/// # Safety
/// Both `pattern` and `string` must be NUL-terminated byte strings.
pub unsafe fn fnmatch(pattern: *const u8, string: *const u8, flags: i32) -> i32 {
    let mut plen = 0;
    // SAFETY: caller guarantees `pattern` is NUL-terminated.
    while unsafe { *pattern.add(plen) } != 0 {
        plen += 1;
    }
    let mut slen = 0;
    // SAFETY: caller guarantees `string` is NUL-terminated.
    while unsafe { *string.add(slen) } != 0 {
        slen += 1;
    }
    // SAFETY: both slices span the bytes before NUL.
    let pat = unsafe { core::slice::from_raw_parts(pattern, plen) };
    // SAFETY: same.
    let s = unsafe { core::slice::from_raw_parts(string, slen) };
    if fnmatch_bytes(pat, s, flags) { 0 } else { FNM_NOMATCH }
}

fn fold_byte(b: u8, casefold: bool) -> u8 {
    if casefold { b.to_ascii_lowercase() } else { b }
}

fn fnmatch_bytes(pat: &[u8], s: &[u8], flags: i32) -> bool {
    let noescape = (flags & FNM_NOESCAPE) != 0;
    let pathname = (flags & FNM_PATHNAME) != 0;
    let period = (flags & FNM_PERIOD) != 0;
    let casefold = (flags & FNM_CASEFOLD) != 0;

    let mut pi = 0usize;
    let mut si = 0usize;
    let mut star_pi: Option<usize> = None;
    let mut star_si: usize = 0;

    while si < s.len() {
        let sc = s[si];
        let at_period = period && sc == b'.' && (si == 0 || (pathname && s[si - 1] == b'/'));

        if pi < pat.len() {
            match pat[pi] {
                b'?' => {
                    if !((pathname && sc == b'/') || at_period) {
                        pi += 1;
                        si += 1;
                        continue;
                    }
                }
                b'*' => {
                    // Collapse consecutive '*'.
                    while pi < pat.len() && pat[pi] == b'*' {
                        pi += 1;
                    }
                    star_pi = Some(pi);
                    star_si = si;
                    continue;
                }
                b'[' => {
                    if !((pathname && sc == b'/') || at_period)
                        && let Some((matched, next_pi)) = match_bracket(&pat[pi + 1..], sc, noescape, casefold)
                        && matched
                    {
                        pi = pi + 1 + next_pi;
                        si += 1;
                        continue;
                    }
                }
                b'\\' if !noescape => {
                    pi += 1;
                    if pi < pat.len() && fold_byte(pat[pi], casefold) == fold_byte(sc, casefold) {
                        pi += 1;
                        si += 1;
                        continue;
                    }
                }
                pc => {
                    if fold_byte(pc, casefold) == fold_byte(sc, casefold) {
                        pi += 1;
                        si += 1;
                        continue;
                    }
                }
            }
        }

        if let Some(sp) = star_pi {
            let skipped = s[star_si];
            let skip_period = period && skipped == b'.' && (star_si == 0 || (pathname && s[star_si - 1] == b'/'));
            if (pathname && skipped == b'/') || skip_period {
                return false;
            }
            star_si += 1;
            si = star_si;
            pi = sp;
        } else {
            return false;
        }
    }

    while pi < pat.len() && pat[pi] == b'*' {
        pi += 1;
    }
    pi == pat.len()
}

fn match_bracket(pat: &[u8], ch: u8, noescape: bool, casefold: bool) -> Option<(bool, usize)> {
    let mut i = 0;
    if i >= pat.len() {
        return None;
    }
    let negate = if matches!(pat[i], b'!' | b'^') {
        i += 1;
        true
    } else {
        false
    };
    let c = fold_byte(ch, casefold);
    let mut matched = false;
    let mut first = true;

    while i < pat.len() {
        if !first && pat[i] == b']' {
            return Some((matched != negate, i + 1));
        }
        first = false;
        let mut lo = pat[i];
        if !noescape && lo == b'\\' && i + 1 < pat.len() {
            i += 1;
            lo = pat[i];
        }
        i += 1;
        if i + 1 < pat.len() && pat[i] == b'-' && pat[i + 1] != b']' {
            i += 1;
            let mut hi = pat[i];
            if !noescape && hi == b'\\' && i + 1 < pat.len() {
                i += 1;
                hi = pat[i];
            }
            i += 1;
            let fl = fold_byte(lo, casefold);
            let fh = fold_byte(hi, casefold);
            if fl <= c && c <= fh {
                matched = true;
            }
        } else if fold_byte(lo, casefold) == c {
            matched = true;
        }
    }
    None
}

/// Darwin `<sys/errno.h>` error message bytes (without trailing NUL).
pub fn strerror_bytes(errno: i32) -> &'static [u8] {
    match errno {
        0 => b"Undefined error: 0",
        1 => b"Operation not permitted",
        2 => b"No such file or directory",
        3 => b"No such process",
        4 => b"Interrupted system call",
        5 => b"Input/output error",
        6 => b"Device not configured",
        7 => b"Argument list too long",
        8 => b"Exec format error",
        9 => b"Bad file descriptor",
        10 => b"No child processes",
        11 => b"Resource deadlock avoided",
        12 => b"Cannot allocate memory",
        13 => b"Permission denied",
        14 => b"Bad address",
        15 => b"Block device required",
        16 => b"Resource busy",
        17 => b"File exists",
        18 => b"Cross-device link",
        19 => b"Operation not supported by device",
        20 => b"Not a directory",
        21 => b"Is a directory",
        22 => b"Invalid argument",
        23 => b"Too many open files in system",
        24 => b"Too many open files",
        25 => b"Inappropriate ioctl for device",
        26 => b"Text file busy",
        27 => b"File too large",
        28 => b"No space left on device",
        29 => b"Illegal seek",
        30 => b"Read-only file system",
        31 => b"Too many links",
        32 => b"Broken pipe",
        33 => b"Numerical argument out of domain",
        34 => b"Result too large",
        35 => b"Resource temporarily unavailable",
        36 => b"Operation now in progress",
        37 => b"Operation already in progress",
        38 => b"Socket operation on non-socket",
        39 => b"Destination address required",
        40 => b"Message too long",
        41 => b"Protocol wrong type for socket",
        42 => b"Protocol not available",
        43 => b"Protocol not supported",
        44 => b"Socket type not supported",
        45 => b"Operation not supported",
        46 => b"Protocol family not supported",
        47 => b"Address family not supported by protocol family",
        48 => b"Address already in use",
        49 => b"Can't assign requested address",
        50 => b"Network is down",
        51 => b"Network is unreachable",
        52 => b"Network dropped connection on reset",
        53 => b"Software caused connection abort",
        54 => b"Connection reset by peer",
        55 => b"No buffer space available",
        56 => b"Socket is already connected",
        57 => b"Socket is not connected",
        58 => b"Can't send after socket shutdown",
        59 => b"Too many references: can't splice",
        60 => b"Operation timed out",
        61 => b"Connection refused",
        62 => b"Too many levels of symbolic links",
        63 => b"File name too long",
        64 => b"Host is down",
        65 => b"No route to host",
        66 => b"Directory not empty",
        67 => b"Too many processes",
        68 => b"Too many users",
        69 => b"Disc quota exceeded",
        70 => b"Stale NFS file handle",
        71 => b"Too many levels of remote in path",
        72 => b"RPC struct is bad",
        73 => b"RPC version wrong",
        74 => b"RPC prog. not avail",
        75 => b"Program version wrong",
        76 => b"Bad procedure for program",
        77 => b"No locks available",
        78 => b"Function not implemented",
        79 => b"Inappropriate file type or format",
        80 => b"Authentication error",
        81 => b"Need authenticator",
        82 => b"Device power is off",
        83 => b"Device error",
        84 => b"Value too large to be stored in data type",
        85 => b"Bad executable (or shared library)",
        86 => b"Bad CPU type in executable",
        87 => b"Shared library version mismatch",
        88 => b"Malformed Mach-o file",
        89 => b"Operation canceled",
        90 => b"Identifier removed",
        91 => b"No message of desired type",
        92 => b"Illegal byte sequence",
        93 => b"Attribute not found",
        94 => b"Bad message",
        95 => b"EMULTIHOP (Reserved)",
        96 => b"No message available on STREAM",
        97 => b"ENOLINK (Reserved)",
        98 => b"No STREAM resources",
        99 => b"Not a STREAM",
        100 => b"Protocol error",
        101 => b"STREAM ioctl timeout",
        102 => b"Operation not supported on socket",
        103 => b"Policy not found",
        104 => b"State not recoverable",
        105 => b"Previous owner died",
        106 => b"Interface output queue is full",
        _ => b"Unknown error",
    }
}

/// Darwin signal message bytes for signals `1..=31` (without trailing NUL).
pub fn strsignal_bytes(sig: i32) -> &'static [u8] {
    match sig {
        1 => b"Hangup",
        2 => b"Interrupt",
        3 => b"Quit",
        4 => b"Illegal instruction",
        5 => b"Trace/BPT trap",
        6 => b"Abort trap",
        7 => b"EMT trap",
        8 => b"Floating point exception",
        9 => b"Killed",
        10 => b"Bus error",
        11 => b"Segmentation fault",
        12 => b"Bad system call",
        13 => b"Broken pipe",
        14 => b"Alarm clock",
        15 => b"Terminated",
        16 => b"Urgent I/O condition",
        17 => b"Suspended (signal)",
        18 => b"Suspended",
        19 => b"Continued",
        20 => b"Child exited",
        21 => b"Stopped (tty input)",
        22 => b"Stopped (tty output)",
        23 => b"I/O possible",
        24 => b"Cputime limit exceeded",
        25 => b"Filesize limit exceeded",
        26 => b"Virtual timer expired",
        27 => b"Profiling timer expired",
        28 => b"Window size changes",
        29 => b"Information request",
        30 => b"User defined signal 1",
        31 => b"User defined signal 2",
        _ => b"Unknown signal",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rune_locale_darwin_offsets() {
        // Darwin `<runetype.h>`: magic(8) + encoding(32) + sgetrune(8) +
        // sputrune(8) + invalid_rune(4) = 60 bytes before __runetype[256].
        assert_eq!(core::mem::offset_of!(RuneLocale, runetype), 60);
        assert_eq!(core::mem::offset_of!(RuneLocale, maplower), 1084);
        assert_eq!(core::mem::offset_of!(RuneLocale, mapupper), 2108);
        assert_eq!(&DEFAULT_RUNE_LOCALE.magic, b"RuneMagA");
    }

    #[test]
    fn ctype_and_case_ops() {
        assert_ne!(maskrune(b'A' as i32, CTYPE_U), 0);
        assert_ne!(maskrune(b'a' as i32, CTYPE_L), 0);
        assert_ne!(maskrune(b'5' as i32, CTYPE_D | CTYPE_X), 0);
        assert_eq!(maskrune(-1, CTYPE_A), 0);
        assert_eq!(tolower(b'Z' as i32), b'z' as i32);
        assert_eq!(toupper(b'a' as i32), b'A' as i32);

        // SAFETY: all test strings are NUL-terminated.
        unsafe {
            assert_eq!(strcasecmp(c"Hello".as_ptr().cast(), c"hELLO".as_ptr().cast()), 0);
            assert_eq!(strncasecmp(c"abcX".as_ptr().cast(), c"ABZY".as_ptr().cast(), 2), 0);
            assert_eq!(strspn(c"aaabbb123".as_ptr().cast(), c"ab".as_ptr().cast()), 6);
            assert_eq!(strcspn(c"hello,world".as_ptr().cast(), c",;".as_ptr().cast()), 5);
        }
    }

    #[test]
    fn strtok_r_splits() {
        let mut s = *b"one,two,,three\0";
        let mut save = ptr::null_mut();
        // SAFETY: `s` is mutable NUL-terminated and `save` is valid.
        unsafe {
            let t1 = strtok_r(s.as_mut_ptr(), c",".as_ptr().cast(), &raw mut save);
            assert_eq!(core::slice::from_raw_parts(t1, 3), b"one");
            let t2 = strtok_r(ptr::null_mut(), c",".as_ptr().cast(), &raw mut save);
            assert_eq!(core::slice::from_raw_parts(t2, 3), b"two");
            let t3 = strtok_r(ptr::null_mut(), c",".as_ptr().cast(), &raw mut save);
            assert_eq!(core::slice::from_raw_parts(t3, 5), b"three");
            let t4 = strtok_r(ptr::null_mut(), c",".as_ptr().cast(), &raw mut save);
            assert!(t4.is_null());
        }
    }

    #[test]
    fn memset_pattern16_spec_cases() {
        let pat = *b"0123456789abcdef";
        let mut buf = [0xFFu8; 48];
        // SAFETY: len is 0 so nothing is written.
        unsafe { memset_pattern16(ptr::null_mut(), pat.as_ptr(), 0) };

        // SAFETY: 40 bytes fit inside `buf`.
        unsafe { memset_pattern16(buf.as_mut_ptr(), pat.as_ptr(), 40) };
        assert_eq!(&buf[..16], &pat);
        assert_eq!(&buf[16..32], &pat);
        assert_eq!(&buf[32..40], &pat[..8]);
        assert!(buf[40..].iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn dirname_cases() {
        let mut out = [0u8; 32];
        let mut check = |input: &[u8], expected: &[u8]| {
            // SAFETY: input is NUL-terminated and `out` has 32 bytes.
            let p = unsafe { dirname_into(input.as_ptr(), out.as_mut_ptr(), out.len()) };
            assert!(!p.is_null());
            // SAFETY: `p` is NUL-terminated inside `out`.
            let len = unsafe {
                let mut n = 0;
                while *p.add(n) != 0 {
                    n += 1;
                }
                n
            };
            assert_eq!(&out[..len], expected);
        };
        check(b"/usr/lib\0", b"/usr");
        check(b"/usr/\0", b"/");
        check(b"usr\0", b".");
        check(b"/\0", b"/");
        check(b"///\0", b"/");
        check(b"\0", b".");
    }

    #[test]
    fn fnmatch_cases() {
        // SAFETY: all test strings are NUL-terminated.
        unsafe {
            assert_eq!(fnmatch(c"*.rs".as_ptr().cast(), c"main.rs".as_ptr().cast(), 0), 0);
            assert_eq!(fnmatch(c"*.RS".as_ptr().cast(), c"main.rs".as_ptr().cast(), FNM_CASEFOLD), 0);
            assert_eq!(fnmatch(c"a*b".as_ptr().cast(), c"a/b".as_ptr().cast(), FNM_PATHNAME), FNM_NOMATCH);
            assert_eq!(fnmatch(c"*".as_ptr().cast(), c".hidden".as_ptr().cast(), FNM_PERIOD), FNM_NOMATCH);
            assert_eq!(fnmatch(c"[a-c]?".as_ptr().cast(), c"bx".as_ptr().cast(), 0), 0);
            assert_eq!(fnmatch(c"[!a-c]?".as_ptr().cast(), c"bx".as_ptr().cast(), 0), FNM_NOMATCH);
        }
    }

    #[test]
    fn strerror_and_strsignal() {
        assert_eq!(strerror_bytes(2), b"No such file or directory");
        assert_eq!(strerror_bytes(22), b"Invalid argument");
        assert_eq!(strerror_bytes(999), b"Unknown error");
        assert_eq!(strsignal_bytes(1), b"Hangup");
        assert_eq!(strsignal_bytes(15), b"Terminated");
        assert_eq!(strsignal_bytes(31), b"User defined signal 2");
        assert_eq!(strsignal_bytes(99), b"Unknown signal");
    }
}
