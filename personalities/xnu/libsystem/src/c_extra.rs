//! Extended `libsystem_c` exports required by Chrome for macOS (all 156
//! missing symbols outside the original v0 `c.rs`), delegating logic to
//! `poly_libsystem::{rand, sort, strtod, time, wchar, ctype, cstr, printf}`.

use core::ffi::{c_char, c_void};
use poly_libsystem::ctype::{self, RuneLocale};
use poly_libsystem::printf::{self, VaList, VaListTag};
use poly_libsystem::rand::{Arc4State, StdRand, Uuid};
use poly_libsystem::sort::{self, DivT};
use poly_libsystem::stdio::{self, File};
use poly_libsystem::strtod;
use poly_libsystem::sys::errno::*;
use poly_libsystem::time::{self, Tm};
use poly_libsystem::wchar::{self, Wchar};
use poly_libsystem::{cstr, sys};

unsafe extern "C" {
    fn malloc(size: usize) -> *mut u8;
    fn realloc(p: *mut u8, size: usize) -> *mut u8;
    fn free(p: *mut u8);
    fn write(fd: i32, buf: *const u8, len: usize) -> isize;
    fn read(fd: i32, buf: *mut u8, len: usize) -> isize;
    fn open(path: *const c_char, oflag: i32, ...) -> i32;
    fn close(fd: i32) -> i32;
    fn lseek(fd: i32, offset: i64, whence: i32) -> i64;
    fn unlink(path: *const c_char) -> i32;
    fn rmdir(path: *const c_char) -> i32;
    fn __sysctl(
        name: *const i32,
        namelen: u32,
        oldp: *mut c_void,
        oldlenp: *mut usize,
        newp: *const c_void,
        newlen: usize,
    ) -> i32;
    fn __sysctlbyname(
        name: *const c_char,
        namelen: usize,
        oldp: *mut c_void,
        oldlenp: *mut usize,
        newp: *const c_void,
        newlen: usize,
    ) -> i32;
    fn __getdirentries64(fd: i32, buf: *mut u8, nbytes: usize, basep: *mut i64) -> isize;
    fn getentropy(buf: *mut u8, len: usize) -> i32;
    fn getpid() -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
    fn wait4(pid: i32, status: *mut i32, options: i32, rusage: *mut c_void) -> i32;
    fn posix_spawn(
        pid: *mut i32,
        path: *const c_char,
        file_actions: *const c_void,
        attrp: *const c_void,
        argv: *const *const c_char,
        envp: *const *const c_char,
    ) -> i32;
    fn sendto(s: i32, buf: *const c_void, len: usize, flags: i32, to: *const c_void, tolen: u32) -> isize;
    fn recvmsg(s: i32, msg: *mut c_void, flags: i32) -> isize;
    fn ioctl(fd: i32, req: usize, ...) -> i32;
    fn __ulock_wait(operation: u32, addr: *mut c_void, value: u64, timeout: u32) -> i32;
    fn abort() -> !;
    fn getenv(name: *const u8) -> *const u8;
    fn fputc(c: i32, f: *mut File) -> i32;
    fn fgetc(f: *mut File) -> i32;
    fn fputs(s: *const u8, f: *mut File) -> i32;
    fn fflush(f: *mut File) -> i32;
    fn vsnprintf(buf: *mut u8, n: usize, fmt: *const u8, ap: *mut VaListTag) -> i32;
    fn vasprintf(out: *mut *mut u8, fmt: *const u8, ap: *mut VaListTag) -> i32;
    static mut __stderrp: *mut File;
    static mut environ: *const *const c_char;
}

// ------------------------------------------------ ctype / rune / locale

#[unsafe(no_mangle)]
static _DefaultRuneLocale: RuneLocale = ctype::DEFAULT_RUNE_LOCALE;

#[unsafe(no_mangle)]
extern "C" fn ___mb_cur_max_l(_loc: *const c_void) -> i32 {
    1
}

#[unsafe(no_mangle)]
extern "C" fn __maskrune(c: i32, f: usize) -> i32 {
    ctype::maskrune(c, f as u32)
}

#[unsafe(no_mangle)]
extern "C" fn __maskrune_l(c: i32, f: usize, _loc: *const c_void) -> i32 {
    ctype::maskrune(c, f as u32)
}

#[unsafe(no_mangle)]
extern "C" fn __tolower(c: i32) -> i32 {
    ctype::tolower(c)
}

#[unsafe(no_mangle)]
extern "C" fn __toupper(c: i32) -> i32 {
    ctype::toupper(c)
}

#[unsafe(no_mangle)]
extern "C" fn newlocale(_mask: i32, _locale: *const c_char, base: *mut c_void) -> *mut c_void {
    if base.is_null() { core::ptr::dangling_mut::<c_void>() } else { base }
}

#[unsafe(no_mangle)]
extern "C" fn uselocale(_loc: *mut c_void) -> *mut c_void {
    core::ptr::dangling_mut::<c_void>()
}

#[unsafe(no_mangle)]
extern "C" fn freelocale(_loc: *mut c_void) -> i32 {
    0
}

#[unsafe(no_mangle)]
extern "C" fn setlocale(_category: i32, _locale: *const c_char) -> *const c_char {
    c"C".as_ptr()
}

// ------------------------------------------- rand / arc4random / uuid

static ARC4: crate::Global<Arc4State> = crate::Global::new(Arc4State::new());
static ARC4_SEEDED: crate::Global<bool> = crate::Global::new(false);
static STD_RAND: crate::Global<StdRand> = crate::Global::new(StdRand::new(1));

fn arc4() -> &'static mut Arc4State {
    // SAFETY: single-threaded v0.
    let state = unsafe { ARC4.get() };
    // SAFETY: single-threaded one-time seeding.
    let seeded = unsafe { ARC4_SEEDED.get() };
    if !*seeded {
        *seeded = true;
        let mut seed = [0u8; 32];
        // SAFETY: `seed` is 32 writable bytes.
        if unsafe { getentropy(seed.as_mut_ptr(), seed.len()) } != 0 {
            // SAFETY: `rdtsc` is always available on x86-64.
            let mut x = unsafe { core::arch::x86_64::_rdtsc() } ^ (&raw const seed as u64);
            for chunk in seed.chunks_exact_mut(8) {
                x = x.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(17);
                chunk.copy_from_slice(&x.to_le_bytes());
            }
        }
        state.seed(&seed);
    }
    state
}

#[unsafe(no_mangle)]
extern "C" fn arc4random() -> u32 {
    arc4().next_u32()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn arc4random_buf(buf: *mut u8, n: usize) {
    if n == 0 || buf.is_null() {
        return;
    }
    // SAFETY: caller provides writable `buf` of `n` bytes.
    arc4().fill_bytes(unsafe { core::slice::from_raw_parts_mut(buf, n) });
}

#[unsafe(no_mangle)]
extern "C" fn rand() -> i32 {
    // SAFETY: single-threaded v0.
    unsafe { STD_RAND.get().rand() }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rand_r(seed: *mut u32) -> i32 {
    if seed.is_null() {
        return 0;
    }
    // SAFETY: caller provides mutable seed pointer.
    unsafe { StdRand::rand_r(&mut *seed) }
}

#[unsafe(no_mangle)]
extern "C" fn srand(seed: u32) {
    // SAFETY: single-threaded v0.
    unsafe { *STD_RAND.get() = StdRand::new(seed) };
}

#[unsafe(no_mangle)]
extern "C" fn random() -> i64 {
    i64::from(arc4().next_u32() & 0x7fff_ffff)
}

#[unsafe(no_mangle)]
extern "C" fn srandomdev() {
    let mut seed = [0u8; 32];
    // SAFETY: `seed` is 32 writable bytes.
    if unsafe { getentropy(seed.as_mut_ptr(), seed.len()) } == 0 {
        arc4().reseed(&seed);
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn uuid_generate(out: *mut u8) {
    if out.is_null() {
        return;
    }
    let u = Uuid::generate_v4(arc4());
    // SAFETY: `uuid_t` is 16 writable bytes.
    unsafe { core::ptr::copy_nonoverlapping(u.as_bytes().as_ptr(), out, 16) };
}

// ------------------------------------------------- sort / bsearch / div

#[unsafe(no_mangle)]
unsafe extern "C" fn qsort(
    base: *mut c_void,
    nel: usize,
    width: usize,
    compar: Option<unsafe extern "C" fn(*const u8, *const u8) -> i32>,
) {
    if let Some(cmp) = compar {
        // SAFETY: caller provides array of `nel` items of `width` bytes.
        unsafe { sort::qsort(base.cast(), nel, width, cmp) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn bsearch(
    key: *const c_void,
    base: *const c_void,
    nel: usize,
    width: usize,
    compar: Option<unsafe extern "C" fn(*const u8, *const u8) -> i32>,
) -> *mut c_void {
    let Some(cmp) = compar else { return core::ptr::null_mut() };
    // SAFETY: caller provides sorted array and key.
    unsafe { sort::bsearch(key.cast(), base.cast(), nel, width, cmp) }.cast()
}

#[unsafe(no_mangle)]
extern "C" fn div(numer: i32, denom: i32) -> DivT {
    sort::div(numer, denom)
}

// --------------------------------------------- strtod / strtof / atof

#[unsafe(no_mangle)]
unsafe extern "C" fn strtod(s: *const u8, end: *mut *const u8) -> f64 {
    // SAFETY: caller provides NUL-terminated string and optional end pointer.
    unsafe {
        let (v, used, range) = strtod::parse_f64(s);
        if !end.is_null() {
            *end = s.add(used);
        }
        if range {
            crate::set_errno(ERANGE);
        }
        v
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strtod_l(s: *const u8, end: *mut *const u8, _loc: *const c_void) -> f64 {
    // SAFETY: delegates to `strtod`.
    unsafe { strtod(s, end) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strtold_l(s: *const u8, end: *mut *const u8, _loc: *const c_void) -> f64 {
    // SAFETY: delegates to `strtod` (matches poly_libsystem's float conversion).
    unsafe { strtod(s, end) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strtof(s: *const u8, end: *mut *const u8) -> f32 {
    // SAFETY: caller provides NUL-terminated string and optional end pointer.
    unsafe {
        let (v, used, range) = strtod::parse_f32(s);
        if !end.is_null() {
            *end = s.add(used);
        }
        if range {
            crate::set_errno(ERANGE);
        }
        v
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strtof_l(s: *const u8, end: *mut *const u8, _loc: *const c_void) -> f32 {
    // SAFETY: delegates to `strtof`.
    unsafe { strtof(s, end) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn atof(s: *const u8) -> f64 {
    // SAFETY: caller provides NUL-terminated string.
    unsafe { strtod::atof(s) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strtoll_l(s: *const u8, end: *mut *const u8, base: i32, _loc: *const c_void) -> i64 {
    // SAFETY: caller provides NUL-terminated string and optional end pointer.
    unsafe {
        let r = cstr::strto(s, base, true, 64);
        if !end.is_null() {
            *end = s.add(r.used);
        }
        if r.bad_base {
            crate::set_errno(EINVAL);
        } else if r.range {
            crate::set_errno(ERANGE);
        }
        r.value as i64
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strtoull_l(s: *const u8, end: *mut *const u8, base: i32, _loc: *const c_void) -> u64 {
    // SAFETY: caller provides NUL-terminated string and optional end pointer.
    unsafe {
        let r = cstr::strto(s, base, false, 64);
        if !end.is_null() {
            *end = s.add(r.used);
        }
        if r.bad_base {
            crate::set_errno(EINVAL);
        } else if r.range {
            crate::set_errno(ERANGE);
        }
        r.value
    }
}

// --------------------------------------------------- strings & pattern

#[unsafe(no_mangle)]
unsafe extern "C" fn strcasecmp(a: *const u8, b: *const u8) -> i32 {
    // SAFETY: caller passes NUL-terminated strings.
    unsafe { ctype::strcasecmp(a, b) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strncasecmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    // SAFETY: caller passes NUL-terminated strings.
    unsafe { ctype::strncasecmp(a, b, n) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strspn(s: *const u8, accept: *const u8) -> usize {
    // SAFETY: caller passes NUL-terminated strings.
    unsafe { ctype::strspn(s, accept) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strcspn(s: *const u8, reject: *const u8) -> usize {
    // SAFETY: caller passes NUL-terminated strings.
    unsafe { ctype::strcspn(s, reject) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strtok_r(s: *mut u8, delim: *const u8, saveptr: *mut *mut u8) -> *mut u8 {
    // SAFETY: caller passes valid string, delimiter, and state pointer.
    unsafe { ctype::strtok_r(s, delim, saveptr) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memset_pattern16(b: *mut c_void, pattern16: *const c_void, len: usize) {
    // SAFETY: caller passes writable `b` of `len` bytes and readable 16-byte pattern.
    unsafe { ctype::memset_pattern16(b.cast(), pattern16.cast(), len) };
}

static DIRNAME_BUF: crate::Global<[u8; 1024]> = crate::Global::new([0; 1024]);

#[unsafe(no_mangle)]
unsafe extern "C" fn dirname(path: *const c_char) -> *mut c_char {
    // SAFETY: single-threaded static buffer (per POSIX `dirname(3)`).
    unsafe {
        let buf = DIRNAME_BUF.get();
        ctype::dirname_into(path as *const u8, buf.as_mut_ptr(), buf.len()) as *mut c_char
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn fnmatch(pattern: *const u8, string: *const u8, flags: i32) -> i32 {
    // SAFETY: caller passes NUL-terminated pattern and string.
    unsafe { ctype::fnmatch(pattern, string, flags) }
}

#[unsafe(no_mangle)]
extern "C" fn strerror(errnum: i32) -> *const c_char {
    ctype::strerror_bytes(errnum).as_ptr() as *const c_char
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strerror_r(errnum: i32, buf: *mut u8, buflen: usize) -> i32 {
    if buf.is_null() || buflen == 0 {
        return EINVAL;
    }
    let msg = ctype::strerror_bytes(errnum);
    let len = msg.len().saturating_sub(1); // exclude trailing NUL
    let copy = len.min(buflen - 1);
    // SAFETY: caller provides writable `buf` of `buflen` bytes.
    unsafe {
        core::ptr::copy_nonoverlapping(msg.as_ptr(), buf, copy);
        *buf.add(copy) = 0;
    }
    if len >= buflen { ERANGE } else { 0 }
}

#[unsafe(no_mangle)]
extern "C" fn strsignal(sig: i32) -> *const c_char {
    ctype::strsignal_bytes(sig).as_ptr() as *const c_char
}

#[unsafe(no_mangle)]
unsafe extern "C" fn perror(s: *const u8) {
    let err = crate::errno();
    // SAFETY: writes to stderr.
    unsafe {
        if !s.is_null() && *s != 0 {
            fputs(s, __stderrp);
            fputs(c": ".as_ptr().cast::<u8>(), __stderrp);
        }
        fputs(strerror(err) as *const u8, __stderrp);
        fputc(i32::from(b'\n'), __stderrp);
    }
}

// --------------------------------------------------- wchar / multibyte

#[unsafe(no_mangle)]
unsafe extern "C" fn wcslen(s: *const Wchar) -> usize {
    // SAFETY: caller passes NUL-terminated wide string.
    unsafe { wchar::wcslen(s) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wcscmp(a: *const Wchar, b: *const Wchar) -> i32 {
    // SAFETY: caller passes NUL-terminated wide strings.
    unsafe { wchar::wcscmp(a, b) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wcsncmp(a: *const Wchar, b: *const Wchar, n: usize) -> i32 {
    // SAFETY: caller passes wide strings.
    unsafe { wchar::wcsncmp(a, b, n) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wcscpy(dst: *mut Wchar, src: *const Wchar) -> *mut Wchar {
    // SAFETY: caller passes valid buffers.
    unsafe { wchar::wcscpy(dst, src) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wcschr(s: *const Wchar, c: Wchar) -> *mut Wchar {
    // SAFETY: caller passes NUL-terminated wide string.
    unsafe { wchar::wcschr(s, c) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wcspbrk(s: *const Wchar, accept: *const Wchar) -> *mut Wchar {
    // SAFETY: caller passes NUL-terminated wide strings.
    unsafe { wchar::wcspbrk(s, accept) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wcstol(s: *const Wchar, endptr: *mut *const Wchar, base: i32) -> isize {
    // SAFETY: caller passes NUL-terminated wide string.
    unsafe { wchar::wcstol(s, endptr, base) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wmemchr(s: *const Wchar, c: Wchar, n: usize) -> *mut Wchar {
    // SAFETY: caller passes `n` wide chars.
    unsafe { wchar::wmemchr(s, c, n) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wmemcmp(a: *const Wchar, b: *const Wchar, n: usize) -> i32 {
    // SAFETY: caller passes `n` wide chars.
    unsafe { wchar::wmemcmp(a, b, n) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mbrlen_l(s: *const u8, n: usize, _ps: *mut c_void, _loc: *const c_void) -> usize {
    if s.is_null() {
        return 0;
    }
    // SAFETY: caller provides `n` readable bytes.
    wchar::mbrlen_l(unsafe { core::slice::from_raw_parts(s, n) })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mbrtowc_l(
    pwc: *mut Wchar,
    s: *const u8,
    n: usize,
    _ps: *mut c_void,
    _loc: *const c_void,
) -> usize {
    if s.is_null() {
        return 0;
    }
    // SAFETY: caller provides `n` readable bytes and optional `pwc`.
    let out = unsafe { pwc.as_mut() };
    wchar::mbrtowc_l(out, unsafe { core::slice::from_raw_parts(s, n) })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mbtowc_l(pwc: *mut Wchar, s: *const u8, n: usize, _loc: *const c_void) -> i32 {
    if s.is_null() {
        return 0;
    }
    // SAFETY: caller provides `n` readable bytes and optional `pwc`.
    let out = unsafe { pwc.as_mut() };
    wchar::mbtowc_l(out, unsafe { core::slice::from_raw_parts(s, n) })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wcrtomb_l(s: *mut u8, wc: Wchar, _ps: *mut c_void, _loc: *const c_void) -> usize {
    if s.is_null() {
        return 1;
    }
    // SAFETY: caller provides `MB_CUR_MAX` writable bytes at `s`.
    wchar::wcrtomb_l(unsafe { core::slice::from_raw_parts_mut(s, 4) }, wc)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mbsnrtowcs_l(
    dst: *mut Wchar,
    src: *mut *const u8,
    nms: usize,
    len: usize,
    _ps: *mut c_void,
    _loc: *const c_void,
) -> usize {
    if src.is_null() {
        return 0;
    }
    // SAFETY: caller provides valid pointers and lengths.
    unsafe {
        let p = *src;
        if p.is_null() {
            return 0;
        }
        let s = core::slice::from_raw_parts(p, nms);
        let d = if dst.is_null() { None } else { Some(core::slice::from_raw_parts_mut(dst, len)) };
        let r = wchar::mbsnrtowcs_l(d, s, nms);
        if r.count != wchar::EILSEQ_RESULT && !dst.is_null() {
            *src = if r.consumed == usize::MAX { core::ptr::null() } else { p.add(r.consumed) };
        }
        r.count
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mbsrtowcs_l(
    dst: *mut Wchar,
    src: *mut *const u8,
    len: usize,
    _ps: *mut c_void,
    _loc: *const c_void,
) -> usize {
    if src.is_null() {
        return 0;
    }
    // SAFETY: caller provides valid NUL-terminated string pointer.
    unsafe {
        let p = *src;
        if p.is_null() {
            return 0;
        }
        let slen = cstr::strlen(p) + 1;
        let s = core::slice::from_raw_parts(p, slen);
        let d = if dst.is_null() { None } else { Some(core::slice::from_raw_parts_mut(dst, len)) };
        let r = wchar::mbsrtowcs_l(d, s);
        if r.count != wchar::EILSEQ_RESULT && !dst.is_null() {
            *src = if r.consumed == usize::MAX { core::ptr::null() } else { p.add(r.consumed) };
        }
        r.count
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wcsnrtombs_l(
    dst: *mut u8,
    src: *mut *const Wchar,
    nwc: usize,
    len: usize,
    _ps: *mut c_void,
    _loc: *const c_void,
) -> usize {
    if src.is_null() {
        return 0;
    }
    // SAFETY: caller provides valid wide-string pointer and buffer lengths.
    unsafe {
        let p = *src;
        if p.is_null() {
            return 0;
        }
        let s = core::slice::from_raw_parts(p, nwc);
        let d = if dst.is_null() { None } else { Some(core::slice::from_raw_parts_mut(dst, len)) };
        let r = wchar::wcsnrtombs_l(d, s, nwc);
        if r.count != wchar::EILSEQ_RESULT && !dst.is_null() {
            *src = if r.consumed == usize::MAX { core::ptr::null() } else { p.add(r.consumed) };
        }
        r.count
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn fputwc(wc: Wchar, stream: *mut File) -> Wchar {
    // SAFETY: delegates single-byte ASCII/Latin-1 to `fputc`.
    unsafe { fputc(wc & 0xff, stream) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn getwc(stream: *mut File) -> Wchar {
    // SAFETY: delegates to `fgetc`.
    unsafe { fgetc(stream) }
}

#[unsafe(no_mangle)]
extern "C" fn ungetwc(_wc: Wchar, _stream: *mut File) -> Wchar {
    stdio::EOF
}

#[unsafe(no_mangle)]
unsafe extern "C" fn vswprintf(ws: *mut Wchar, n: usize, fmt: *const Wchar, _ap: *mut VaListTag) -> i32 {
    if ws.is_null() || n == 0 || fmt.is_null() {
        return -1;
    }
    // SAFETY: basic literal copy up to `n - 1` wide chars.
    unsafe {
        let len = wchar::wcslen(fmt).min(n - 1);
        core::ptr::copy_nonoverlapping(fmt, ws, len);
        *ws.add(len) = 0;
        len as i32
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn swprintf(ws: *mut Wchar, n: usize, fmt: *const Wchar) -> i32 {
    // SAFETY: forward without consuming varargs beyond simple literal copy.
    unsafe { vswprintf(ws, n, fmt, core::ptr::null_mut()) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wcsftime(wcs: *mut Wchar, maxsize: usize, format: *const Wchar, timeptr: *const Tm) -> usize {
    if wcs.is_null() || maxsize == 0 || format.is_null() || timeptr.is_null() {
        return 0;
    }
    let mut fmt_b = [0u8; 256];
    let mut out_b = [0u8; 256];
    // SAFETY: caller provides valid wide format string and `Tm`.
    unsafe {
        let flen = wchar::wcslen(format).min(fmt_b.len() - 1);
        for (i, slot) in fmt_b.iter_mut().enumerate().take(flen) {
            *slot = (*format.add(i)) as u8;
        }
        let n = time::strftime(&mut out_b, &fmt_b[..flen], &*timeptr);
        if n == 0 || n >= maxsize {
            return 0;
        }
        for (i, &b) in out_b[..n].iter().enumerate() {
            *wcs.add(i) = i32::from(b);
        }
        *wcs.add(n) = 0;
        n
    }
}

// ------------------------------------------------------ time & clocks

#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static mut timezone: isize = 0;

#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static mut daylight: i32 = 0;

#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static mut tzname: [*const c_char; 2] = [c"UTC".as_ptr(), c"UTC".as_ptr()];

#[unsafe(no_mangle)]
extern "C" fn tzset() {}

static TM_BUF: crate::Global<Tm> = crate::Global::new(Tm {
    tm_sec: 0,
    tm_min: 0,
    tm_hour: 0,
    tm_mday: 1,
    tm_mon: 0,
    tm_year: 70,
    tm_wday: 4,
    tm_yday: 0,
    tm_isdst: 0,
    tm_gmtoff: 0,
    tm_zone: c"UTC".as_ptr() as *const u8,
});

#[repr(C)]
struct Timeval {
    tv_sec: i64,
    tv_usec: i32,
    _pad: i32,
}

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gettimeofday(tv: *mut Timeval, _tz: *mut c_void) -> i32 {
    match crate::raw3(116, tv as u64, 0, 0) {
        Ok(_) => 0,
        Err(e) => {
            crate::set_errno(e as i32);
            -1
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn time(tloc: *mut i64) -> i64 {
    let mut tv = Timeval { tv_sec: 0, tv_usec: 0, _pad: 0 };
    // SAFETY: local `Timeval`.
    let secs = if unsafe { gettimeofday(&mut tv, core::ptr::null_mut()) } == 0 { tv.tv_sec } else { 0 };
    if !tloc.is_null() {
        // SAFETY: caller provides output pointer.
        unsafe { *tloc = secs };
    }
    secs
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gmtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm {
    if timep.is_null() || result.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: caller provides input timestamp and output `Tm`.
    unsafe { time::gmtime_r(&*timep, &mut *result) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gmtime(timep: *const i64) -> *mut Tm {
    // SAFETY: single-threaded static buffer.
    unsafe { gmtime_r(timep, TM_BUF.get()) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm {
    // Poly runs UTC until timezone database loads.
    // SAFETY: delegates to `gmtime_r`.
    unsafe { gmtime_r(timep, result) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn localtime(timep: *const i64) -> *mut Tm {
    // SAFETY: single-threaded static buffer.
    unsafe { localtime_r(timep, TM_BUF.get()) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn timegm(tm: *mut Tm) -> i64 {
    if tm.is_null() {
        return -1;
    }
    // SAFETY: caller provides valid `Tm`.
    unsafe { time::timegm(&mut *tm) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mktime(tm: *mut Tm) -> i64 {
    // SAFETY: delegates to `timegm` (UTC).
    unsafe { timegm(tm) }
}

#[unsafe(no_mangle)]
extern "C" fn difftime(time1: i64, time0: i64) -> f64 {
    time::difftime(time1, time0)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strftime(buf: *mut u8, maxsize: usize, format: *const u8, tm: *const Tm) -> usize {
    if buf.is_null() || maxsize == 0 || format.is_null() || tm.is_null() {
        return 0;
    }
    // SAFETY: caller provides buffer, NUL-terminated format, and `Tm`.
    unsafe {
        let fmt = core::slice::from_raw_parts(format, cstr::strlen(format));
        time::strftime(core::slice::from_raw_parts_mut(buf, maxsize), fmt, &*tm)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strftime_l(
    buf: *mut u8,
    maxsize: usize,
    format: *const u8,
    tm: *const Tm,
    _loc: *const c_void,
) -> usize {
    // SAFETY: delegates to `strftime`.
    unsafe { strftime(buf, maxsize, format, tm) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strptime(s: *const u8, format: *const u8, tm: *mut Tm) -> *const u8 {
    if s.is_null() || format.is_null() || tm.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller provides NUL-terminated strings and `Tm`.
    unsafe {
        let input = core::slice::from_raw_parts(s, cstr::strlen(s));
        let fmt = core::slice::from_raw_parts(format, cstr::strlen(format));
        time::strptime(input, fmt, &mut *tm).map_or(core::ptr::null(), |n| s.add(n))
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn clock_gettime(clk_id: i32, tp: *mut Timespec) -> i32 {
    if tp.is_null() {
        crate::set_errno(EINVAL);
        return -1;
    }
    let _ = clk_id;
    let mut tv = Timeval { tv_sec: 0, tv_usec: 0, _pad: 0 };
    // SAFETY: local `Timeval` and caller's `Timespec`.
    unsafe {
        if gettimeofday(&mut tv, core::ptr::null_mut()) == 0 {
            (*tp).tv_sec = tv.tv_sec;
            (*tp).tv_nsec = i64::from(tv.tv_usec) * 1000;
            0
        } else {
            // Monotonic fallback via `rdtsc` (~1 GHz estimate).
            let t = core::arch::x86_64::_rdtsc();
            (*tp).tv_sec = (t / 1_000_000_000) as i64;
            (*tp).tv_nsec = (t % 1_000_000_000) as i64;
            0
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn clock_gettime_nsec_np(clk_id: i32) -> u64 {
    let mut ts = Timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: local `Timespec`.
    if unsafe { clock_gettime(clk_id, &mut ts) } == 0 {
        (ts.tv_sec as u64).saturating_mul(1_000_000_000).saturating_add(ts.tv_nsec as u64)
    } else {
        0
    }
}

static SLEEP_WORD: u32 = 0;

fn sleep_usec(mut usec: u64) {
    while usec > 0 {
        let chunk = usec.min(u64::from(u32::MAX)) as u32;
        // SAFETY: `SLEEP_WORD` is a valid aligned static u32; `UL_COMPARE_AND_WAIT = 1`
        // waits `chunk` microseconds because `*addr == 0`.
        let _ = unsafe { __ulock_wait(1, (&raw const SLEEP_WORD).cast_mut().cast(), 0, chunk) };
        usec -= u64::from(chunk);
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn nanosleep(req: *const Timespec, rem: *mut Timespec) -> i32 {
    if req.is_null() {
        crate::set_errno(EFAULT);
        return -1;
    }
    // SAFETY: caller provides a valid `Timespec`.
    let (sec, nsec) = unsafe { ((*req).tv_sec, (*req).tv_nsec) };
    if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
        crate::set_errno(EINVAL);
        return -1;
    }
    let usec = (sec as u64).saturating_mul(1_000_000).saturating_add((nsec as u64).div_ceil(1_000));
    sleep_usec(usec);
    if !rem.is_null() {
        // SAFETY: caller provides optional `rem`.
        unsafe {
            (*rem).tv_sec = 0;
            (*rem).tv_nsec = 0;
        }
    }
    0
}

#[unsafe(no_mangle)]
extern "C" fn usleep(usec: u32) -> i32 {
    sleep_usec(u64::from(usec));
    0
}

#[unsafe(no_mangle)]
extern "C" fn sleep(seconds: u32) -> u32 {
    sleep_usec(u64::from(seconds).saturating_mul(1_000_000));
    0
}

// -------------------------------------------------- env / sysctl / info

fn valid_env_name(name: *const u8) -> Option<usize> {
    if name.is_null() {
        return None;
    }
    // SAFETY: caller provides NUL-terminated name.
    let len = unsafe { cstr::strlen(name) };
    // SAFETY: `len` readable bytes.
    if len == 0 || unsafe { !cstr::memchr(name, i32::from(b'='), len).is_null() } {
        return None;
    }
    Some(len)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn setenv(name: *const u8, value: *const u8, overwrite: i32) -> i32 {
    let Some(nlen) = valid_env_name(name) else {
        crate::set_errno(EINVAL);
        return -1;
    };
    if value.is_null() {
        crate::set_errno(EINVAL);
        return -1;
    }
    // SAFETY: caller provides NUL-terminated value; `environ` is libdyld's.
    unsafe {
        if overwrite == 0 && !getenv(name).is_null() {
            return 0;
        }
        let vlen = cstr::strlen(value);
        let entry = malloc(nlen + 1 + vlen + 1);
        if entry.is_null() {
            crate::set_errno(ENOMEM);
            return -1;
        }
        core::ptr::copy_nonoverlapping(name, entry, nlen);
        *entry.add(nlen) = b'=';
        core::ptr::copy_nonoverlapping(value, entry.add(nlen + 1), vlen);
        *entry.add(nlen + 1 + vlen) = 0;

        let mut count = 0usize;
        let mut found = None;
        if !environ.is_null() {
            while !(*environ.add(count)).is_null() {
                let e = *environ.add(count) as *const u8;
                if found.is_none() && cstr::strncmp(e, name, nlen) == 0 && *e.add(nlen) == b'=' {
                    found = Some(count);
                }
                count += 1;
            }
        }
        let new_env = malloc((count + 2) * core::mem::size_of::<*const c_char>()) as *mut *const c_char;
        if new_env.is_null() {
            free(entry);
            crate::set_errno(ENOMEM);
            return -1;
        }
        for i in 0..count {
            *new_env.add(i) = *environ.add(i);
        }
        if let Some(idx) = found {
            *new_env.add(idx) = entry as *const c_char;
            *new_env.add(count) = core::ptr::null();
        } else {
            *new_env.add(count) = entry as *const c_char;
            *new_env.add(count + 1) = core::ptr::null();
        }
        environ = new_env;
        0
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn unsetenv(name: *const u8) -> i32 {
    let Some(nlen) = valid_env_name(name) else {
        crate::set_errno(EINVAL);
        return -1;
    };
    // SAFETY: `environ` is libdyld's NULL-terminated array.
    unsafe {
        if environ.is_null() {
            return 0;
        }
        let mut count = 0usize;
        while !(*environ.add(count)).is_null() {
            count += 1;
        }
        let new_env = malloc((count + 1) * core::mem::size_of::<*const c_char>()) as *mut *const c_char;
        if new_env.is_null() {
            crate::set_errno(ENOMEM);
            return -1;
        }
        let mut out = 0usize;
        for i in 0..count {
            let e = *environ.add(i) as *const u8;
            if cstr::strncmp(e, name, nlen) == 0 && *e.add(nlen) == b'=' {
                continue;
            }
            *new_env.add(out) = *environ.add(i);
            out += 1;
        }
        *new_env.add(out) = core::ptr::null();
        environ = new_env;
        0
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sysctl(
    name: *const i32,
    namelen: u32,
    oldp: *mut c_void,
    oldlenp: *mut usize,
    newp: *const c_void,
    newlen: usize,
) -> i32 {
    // SAFETY: forwards to `__sysctl` (BSD 202).
    unsafe { __sysctl(name, namelen, oldp, oldlenp, newp, newlen) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sysctlbyname(
    name: *const c_char,
    oldp: *mut c_void,
    oldlenp: *mut usize,
    newp: *const c_void,
    newlen: usize,
) -> i32 {
    if name.is_null() {
        crate::set_errno(EINVAL);
        return -1;
    }
    // SAFETY: caller provides NUL-terminated sysctl name.
    let len = unsafe { cstr::strlen(name as *const u8) };
    // SAFETY: forwards to `__sysctlbyname` (BSD 274).
    unsafe { __sysctlbyname(name, len, oldp, oldlenp, newp, newlen) }
}

#[unsafe(no_mangle)]
extern "C" fn getpagesize() -> i32 {
    4096
}

#[unsafe(no_mangle)]
extern "C" fn sysconf(name: i32) -> i64 {
    match name {
        29 | 8 => 4096, // _SC_PAGESIZE / _SC_PAGE_SIZE
        5 => 1024,      // _SC_OPEN_MAX
        57 | 58 => 1,   // _SC_NPROCESSORS_CONF / _SC_NPROCESSORS_ONLN
        1 => 1048576,   // _SC_ARG_MAX
        3 => 100,       // _SC_CLK_TCK
        _ => {
            crate::set_errno(EINVAL);
            -1
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn confstr(name: i32, buf: *mut u8, len: usize) -> usize {
    let val: &[u8] = match name {
        1 => b"/usr/bin:/bin:/usr/sbin:/sbin\0", // _CS_PATH
        65537 => b"/tmp/\0",                     // _CS_DARWIN_USER_TEMP_DIR
        65538 => b"/tmp/\0",                     // _CS_DARWIN_USER_CACHE_DIR
        _ => {
            crate::set_errno(EINVAL);
            return 0;
        }
    };
    if !buf.is_null() && len > 0 {
        let n = val.len().min(len);
        // SAFETY: caller provides `len` writable bytes.
        unsafe {
            core::ptr::copy_nonoverlapping(val.as_ptr(), buf, n);
            *buf.add(n - 1) = 0;
        }
    }
    val.len()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gethostname(name: *mut u8, namelen: usize) -> i32 {
    const HOST: &[u8] = b"poly\0";
    if name.is_null() || namelen == 0 {
        return 0;
    }
    let n = HOST.len().min(namelen);
    // SAFETY: caller provides `namelen` writable bytes.
    unsafe {
        core::ptr::copy_nonoverlapping(HOST.as_ptr(), name, n);
        *name.add(n - 1) = 0;
    }
    0
}

#[unsafe(no_mangle)]
extern "C" fn getlogin() -> *const c_char {
    c"poly".as_ptr()
}

#[repr(C)]
struct Utsname {
    sysname: [u8; 256],
    nodename: [u8; 256],
    release: [u8; 256],
    version: [u8; 256],
    machine: [u8; 256],
}

fn copy_field(dst: &mut [u8; 256], src: &[u8]) {
    let n = src.len().min(255);
    dst[..n].copy_from_slice(&src[..n]);
    dst[n] = 0;
}

#[unsafe(no_mangle)]
unsafe extern "C" fn uname(name: *mut Utsname) -> i32 {
    if name.is_null() {
        crate::set_errno(EFAULT);
        return -1;
    }
    // SAFETY: caller provides writable `utsname`.
    let u = unsafe { &mut *name };
    copy_field(&mut u.sysname, b"Darwin");
    copy_field(&mut u.nodename, b"poly");
    copy_field(&mut u.release, b"22.6.0");
    copy_field(&mut u.version, b"Darwin Kernel Version 22.6.0: Poly");
    copy_field(&mut u.machine, b"x86_64");
    0
}

// -------------------------------------------- fs / dir / tmp / realpath

#[unsafe(no_mangle)]
unsafe extern "C" fn getcwd(buf: *mut u8, size: usize) -> *mut u8 {
    let root = b"/\0";
    if buf.is_null() {
        let len = size.max(root.len());
        // SAFETY: allocates caller-owned buffer.
        let p = unsafe { malloc(len) };
        if p.is_null() {
            crate::set_errno(ENOMEM);
            return core::ptr::null_mut();
        }
        // SAFETY: `p` holds at least 2 bytes.
        unsafe { core::ptr::copy_nonoverlapping(root.as_ptr(), p, root.len()) };
        return p;
    }
    if size < root.len() {
        crate::set_errno(ERANGE);
        return core::ptr::null_mut();
    }
    // SAFETY: caller provides `size >= 2` writable bytes.
    unsafe { core::ptr::copy_nonoverlapping(root.as_ptr(), buf, root.len()) };
    buf
}

#[unsafe(export_name = "\u{1}_realpath$DARWIN_EXTSN")]
unsafe extern "C" fn realpath_darwin(path: *const u8, resolved: *mut u8) -> *mut u8 {
    if path.is_null() {
        crate::set_errno(EINVAL);
        return core::ptr::null_mut();
    }
    // SAFETY: caller passes NUL-terminated path.
    unsafe {
        let len = cstr::strlen(path);
        let out = if resolved.is_null() {
            let p = malloc(1024);
            if p.is_null() {
                crate::set_errno(ENOMEM);
                return core::ptr::null_mut();
            }
            p
        } else {
            resolved
        };
        let copy = len.min(1023);
        core::ptr::copy_nonoverlapping(path, out, copy);
        *out.add(copy) = 0;
        out
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn creat(path: *const c_char, mode: u16) -> i32 {
    // `O_WRONLY | O_CREAT | O_TRUNC = 0x0601`.
    // SAFETY: delegates to `open`.
    unsafe { open(path, 0x0601, i32::from(mode)) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn remove(path: *const c_char) -> i32 {
    // SAFETY: unlink first, fall back to rmdir on directory errors.
    unsafe { if unlink(path) == 0 { 0 } else { rmdir(path) } }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mkstemp(template: *mut u8) -> i32 {
    if template.is_null() {
        crate::set_errno(EINVAL);
        return -1;
    }
    // SAFETY: replaces trailing `XXXXXX` with random hex chars and opens.
    unsafe {
        let len = cstr::strlen(template);
        if len < 6 {
            crate::set_errno(EINVAL);
            return -1;
        }
        const HEX: &[u8] = b"0123456789abcdef";
        for i in (len - 6)..len {
            *template.add(i) = HEX[(arc4().next_u32() as usize) & 15];
        }
        open(template as *const c_char, 0x0a02, 0o600) // O_RDWR | O_CREAT | O_EXCL
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mkdtemp(template: *mut u8) -> *mut u8 {
    if template.is_null() {
        crate::set_errno(EINVAL);
        return core::ptr::null_mut();
    }
    // SAFETY: replaces trailing `XXXXXX` and calls `mkdir` (BSD 136).
    unsafe {
        let len = cstr::strlen(template);
        if len < 6 {
            crate::set_errno(EINVAL);
            return core::ptr::null_mut();
        }
        const HEX: &[u8] = b"0123456789abcdef";
        for i in (len - 6)..len {
            *template.add(i) = HEX[(arc4().next_u32() as usize) & 15];
        }
        if crate::raw3(136, template as u64, 0o700, 0).is_ok() { template } else { core::ptr::null_mut() }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tmpnam(s: *mut u8) -> *mut u8 {
    static TMP_BUF: crate::Global<[u8; 32]> = crate::Global::new([0; 32]);
    // SAFETY: single-threaded static buffer when `s` is null.
    unsafe {
        let out = if s.is_null() { TMP_BUF.get().as_mut_ptr() } else { s };
        core::ptr::copy_nonoverlapping(c"/tmp/tmpXXXXXX".as_ptr().cast::<u8>(), out, 15);
        const HEX: &[u8] = b"0123456789abcdef";
        for i in 8..14 {
            *out.add(i) = HEX[(arc4().next_u32() as usize) & 15];
        }
        out
    }
}

#[unsafe(no_mangle)]
extern "C" fn tmpfile() -> *mut File {
    let mut name = *b"/tmp/tmpXXXXXX\0";
    // SAFETY: opens and immediately unlinks a temp file.
    unsafe {
        let fd = mkstemp(name.as_mut_ptr());
        if fd < 0 {
            return core::ptr::null_mut();
        }
        let _ = unlink(name.as_ptr() as *const c_char);
        fdopen(fd, c"w+".as_ptr())
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn utime(path: *const c_char, times: *const i64) -> i32 {
    if path.is_null() {
        crate::set_errno(EINVAL);
        return -1;
    }
    if times.is_null() {
        return match crate::raw3(138, path as u64, 0, 0) {
            Ok(_) => 0,
            Err(e) => {
                crate::set_errno(e as i32);
                -1
            }
        };
    }
    // `struct utimbuf { actime, modtime }` -> two `struct timeval { tv_sec, tv_usec }`.
    // SAFETY: caller provides `times` holding two `time_t` values.
    let tv = unsafe {
        [Timeval { tv_sec: *times, tv_usec: 0, _pad: 0 }, Timeval { tv_sec: *times.add(1), tv_usec: 0, _pad: 0 }]
    };
    match crate::raw3(138, path as u64, tv.as_ptr() as u64, 0) {
        Ok(_) => 0,
        Err(e) => {
            crate::set_errno(e as i32);
            -1
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn statvfs(_path: *const c_char, buf: *mut u64) -> i32 {
    if buf.is_null() {
        crate::set_errno(EFAULT);
        return -1;
    }
    // `struct statvfs` is 64 bytes on x86-64 Darwin; report clean zeroed block info.
    // SAFETY: caller provides writable `statvfs`.
    unsafe { core::ptr::write_bytes(buf, 0, 8) };
    0
}

// -------------------------------------------------- stdio extensions

#[unsafe(no_mangle)]
unsafe extern "C" fn fdopen(fd: i32, mode: *const c_char) -> *mut File {
    if fd < 0 {
        crate::set_errno(EBADF);
        return core::ptr::null_mut();
    }
    // SAFETY: allocates a `File` backed by `fd`.
    unsafe {
        let f = malloc(core::mem::size_of::<File>()) as *mut File;
        if f.is_null() {
            crate::set_errno(ENOMEM);
            return core::ptr::null_mut();
        }
        let flags = if !mode.is_null() && (*mode == b'r' as c_char) { stdio::SRD } else { stdio::SWR };
        f.write(File::new(fd as i16, flags, core::ptr::null_mut()));
        f
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn fopen(path: *const c_char, mode: *const c_char) -> *mut File {
    if path.is_null() || mode.is_null() {
        crate::set_errno(EINVAL);
        return core::ptr::null_mut();
    }
    // SAFETY: maps C stdio mode prefix to Darwin `O_*` flags.
    unsafe {
        let m0 = *mode as u8;
        let plus = cstr::strchr(mode as *const u8, i32::from(b'+')).is_null();
        let oflag = match (m0, !plus) {
            (b'r', false) => 0x0000, // O_RDONLY
            (b'r', true) => 0x0002,  // O_RDWR
            (b'w', false) => 0x0601, // O_WRONLY | O_CREAT | O_TRUNC
            (b'w', true) => 0x0602,  // O_RDWR | O_CREAT | O_TRUNC
            (b'a', false) => 0x0209, // O_WRONLY | O_CREAT | O_APPEND
            (b'a', true) => 0x020a,  // O_RDWR | O_CREAT | O_APPEND
            _ => {
                crate::set_errno(EINVAL);
                return core::ptr::null_mut();
            }
        };
        let fd = open(path, oflag, 0o666);
        if fd < 0 {
            return core::ptr::null_mut();
        }
        fdopen(fd, mode)
    }
}

#[unsafe(export_name = "\u{1}_fopen$DARWIN_EXTSN")]
unsafe extern "C" fn fopen_darwin(path: *const c_char, mode: *const c_char) -> *mut File {
    // SAFETY: identical semantics to `fopen`.
    unsafe { fopen(path, mode) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn fclose(f: *mut File) -> i32 {
    if f.is_null() {
        return stdio::EOF;
    }
    // SAFETY: flushes, closes fd, and frees heap-allocated `FILE`.
    unsafe {
        let _ = fflush(f);
        let fd = i32::from((*f).file);
        let r = close(fd);
        free(f.cast());
        if r == 0 { 0 } else { stdio::EOF }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn fread(ptr: *mut u8, size: usize, n: usize, f: *mut File) -> usize {
    let Some(total) = size.checked_mul(n) else { return 0 };
    if total == 0 || ptr.is_null() || f.is_null() {
        return 0;
    }
    // SAFETY: reads directly from `(*f).file`.
    unsafe {
        let fd = i32::from((*f).file);
        let got = read(fd, ptr, total);
        if got <= 0 {
            if got == 0 {
                (*f).flags |= stdio::SEOF;
            } else {
                (*f).flags |= stdio::SERR;
            }
            0
        } else {
            (got as usize) / size
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn fseeko(f: *mut File, offset: i64, whence: i32) -> i32 {
    if f.is_null() {
        crate::set_errno(EBADF);
        return -1;
    }
    // SAFETY: delegates to `lseek`.
    unsafe {
        let _ = fflush(f);
        if lseek(i32::from((*f).file), offset, whence) < 0 {
            -1
        } else {
            (*f).flags &= !stdio::SEOF;
            0
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn fseek(f: *mut File, offset: isize, whence: i32) -> i32 {
    // SAFETY: delegates to `fseeko`.
    unsafe { fseeko(f, offset as i64, whence) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ftello(f: *mut File) -> i64 {
    if f.is_null() {
        crate::set_errno(EBADF);
        return -1;
    }
    // SAFETY: `lseek(fd, 0, SEEK_CUR)`.
    unsafe { lseek(i32::from((*f).file), 0, 1) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ftell(f: *mut File) -> isize {
    // SAFETY: delegates to `ftello`.
    unsafe { ftello(f) as isize }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rewind(f: *mut File) {
    // SAFETY: `fseek(f, 0, SEEK_SET)` and clear error.
    unsafe {
        let _ = fseeko(f, 0, 0);
        if !f.is_null() {
            (*f).flags &= !(stdio::SERR | stdio::SEOF);
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn setbuf(_f: *mut File, _buf: *mut u8) {}

#[unsafe(no_mangle)]
extern "C" fn setvbuf(_f: *mut File, _buf: *mut u8, _mode: i32, _size: usize) -> i32 {
    0
}

#[unsafe(no_mangle)]
extern "C" fn ungetc(_c: i32, _f: *mut File) -> i32 {
    stdio::EOF
}

// Real System V x86-64 variadic trampolines for `snprintf_l` and `asprintf_l`
// (ignoring the `locale_t` parameter and forwarding to `vsnprintf` / `vasprintf`).
core::arch::global_asm!(
    ".globl _snprintf_l",
    ".p2align 4",
    "_snprintf_l:",
    "    push rbp",
    "    mov rbp, rsp",
    "    sub rsp, 208",
    "    mov [rsp], rdi",
    "    mov [rsp + 8], rsi",
    "    mov [rsp + 16], rdx",
    "    mov [rsp + 24], rcx",
    "    mov [rsp + 32], r8",
    "    mov [rsp + 40], r9",
    "    test al, al",
    "    je 2f",
    "    movaps [rsp + 48], xmm0",
    "    movaps [rsp + 64], xmm1",
    "    movaps [rsp + 80], xmm2",
    "    movaps [rsp + 96], xmm3",
    "    movaps [rsp + 112], xmm4",
    "    movaps [rsp + 128], xmm5",
    "    movaps [rsp + 144], xmm6",
    "    movaps [rsp + 160], xmm7",
    "2:",
    "    lea r10, [rsp + 176]",
    "    mov dword ptr [r10], 32",
    "    mov dword ptr [r10 + 4], 48",
    "    lea r11, [rbp + 16]",
    "    mov [r10 + 8], r11",
    "    mov [r10 + 16], rsp",
    "    mov rdx, rcx",
    "    mov rcx, r10",
    "    call _vsnprintf",
    "    leave",
    "    ret",
    ".globl _asprintf_l",
    ".p2align 4",
    "_asprintf_l:",
    "    push rbp",
    "    mov rbp, rsp",
    "    sub rsp, 208",
    "    mov [rsp], rdi",
    "    mov [rsp + 8], rsi",
    "    mov [rsp + 16], rdx",
    "    mov [rsp + 24], rcx",
    "    mov [rsp + 32], r8",
    "    mov [rsp + 40], r9",
    "    test al, al",
    "    je 3f",
    "    movaps [rsp + 48], xmm0",
    "    movaps [rsp + 64], xmm1",
    "    movaps [rsp + 80], xmm2",
    "    movaps [rsp + 96], xmm3",
    "    movaps [rsp + 112], xmm4",
    "    movaps [rsp + 128], xmm5",
    "    movaps [rsp + 144], xmm6",
    "    movaps [rsp + 160], xmm7",
    "3:",
    "    lea r10, [rsp + 176]",
    "    mov dword ptr [r10], 24",
    "    mov dword ptr [r10 + 4], 48",
    "    lea r11, [rbp + 16]",
    "    mov [r10 + 8], r11",
    "    mov [r10 + 16], rsp",
    "    mov rsi, rdx",
    "    mov rdx, r10",
    "    call _vasprintf",
    "    leave",
    "    ret",
);

#[unsafe(no_mangle)]
unsafe extern "C" fn sscanf(_s: *const u8, _fmt: *const u8) -> i32 {
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sscanf_l(_s: *const u8, _loc: *const c_void, _fmt: *const u8) -> i32 {
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn fscanf(_f: *mut File, _fmt: *const u8) -> i32 {
    0
}

// Keep unused imports silent.
#[allow(dead_code)]
const _: (fn(usize) -> *mut u8, usize) = (|n| unsafe { realloc(core::ptr::null_mut(), n) }, 0);
#[allow(dead_code)]
const _: usize = core::mem::size_of::<VaList>();
#[allow(dead_code)]
const _: fn(&mut printf::Count) = |_| {};

// -------------------------------------------------- opendir / readdir

struct DirStream {
    fd: i32,
    pos: usize,
    end: usize,
    base: i64,
    buf: [u8; 4096],
}

#[unsafe(export_name = "\u{1}_fdopendir$INODE64")]
unsafe extern "C" fn fdopendir_inode64(fd: i32) -> *mut DirStream {
    if fd < 0 {
        crate::set_errno(EBADF);
        return core::ptr::null_mut();
    }
    // SAFETY: allocates a `DirStream`.
    unsafe {
        let d = malloc(core::mem::size_of::<DirStream>()) as *mut DirStream;
        if d.is_null() {
            crate::set_errno(ENOMEM);
            return core::ptr::null_mut();
        }
        (*d).fd = fd;
        (*d).pos = 0;
        (*d).end = 0;
        (*d).base = 0;
        d
    }
}

#[unsafe(export_name = "\u{1}_opendir$INODE64")]
unsafe extern "C" fn opendir_inode64(path: *const c_char) -> *mut DirStream {
    if path.is_null() {
        crate::set_errno(EINVAL);
        return core::ptr::null_mut();
    }
    // `O_RDONLY | O_DIRECTORY | O_CLOEXEC`.
    // SAFETY: opens directory and wraps in `DirStream`.
    unsafe {
        let fd = open(path, 0x0100_0000 | 0x0010_0000, 0);
        if fd < 0 {
            return core::ptr::null_mut();
        }
        let d = fdopendir_inode64(fd);
        if d.is_null() {
            let _ = close(fd);
        }
        d
    }
}

#[unsafe(export_name = "\u{1}_readdir$INODE64")]
unsafe extern "C" fn readdir_inode64(d: *mut DirStream) -> *mut u8 {
    if d.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: reads entries from `__getdirentries64` (BSD 344).
    unsafe {
        let d = &mut *d;
        if d.pos >= d.end {
            let n = __getdirentries64(d.fd, d.buf.as_mut_ptr(), d.buf.len(), &mut d.base);
            if n <= 0 {
                return core::ptr::null_mut();
            }
            d.pos = 0;
            d.end = n as usize;
        }
        let ent = d.buf.as_mut_ptr().add(d.pos);
        // `struct dirent` (64-bit): `d_reclen: u16` at offset 16.
        let reclen = (ent.add(16) as *const u16).read_unaligned() as usize;
        if reclen == 0 || d.pos + reclen > d.end {
            d.pos = d.end;
            return core::ptr::null_mut();
        }
        d.pos += reclen;
        ent
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn closedir(d: *mut DirStream) -> i32 {
    if d.is_null() {
        crate::set_errno(EBADF);
        return -1;
    }
    // SAFETY: closes fd and frees `DirStream`.
    unsafe {
        let fd = (*d).fd;
        free(d.cast());
        close(fd)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dirfd(d: *mut DirStream) -> i32 {
    if d.is_null() {
        crate::set_errno(EINVAL);
        return -1;
    }
    // SAFETY: valid `DirStream`.
    unsafe { (*d).fd }
}

// ---------------------------------------------- signals / process / tty

#[unsafe(no_mangle)]
unsafe extern "C" fn sigaction(sig: i32, act: *const c_void, oact: *mut c_void) -> i32 {
    match crate::raw3(46, sig as u64, act as u64, oact as u64) {
        Ok(_) => 0,
        Err(e) => {
            crate::set_errno(e as i32);
            -1
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn signal(_sig: i32, handler: usize) -> usize {
    handler
}

#[unsafe(no_mangle)]
extern "C" fn raise(sig: i32) -> i32 {
    // SAFETY: sends signal to self.
    unsafe { kill(getpid(), sig) }
}

#[unsafe(no_mangle)]
extern "C" fn pause() -> i32 {
    crate::set_errno(EINTR);
    -1
}

#[unsafe(no_mangle)]
extern "C" fn fork() -> i32 {
    // BSD 2 (`fork`).
    match crate::raw3(2, 0, 0, 0) {
        Ok(pid) => pid as i32,
        Err(e) => {
            crate::set_errno(e as i32);
            -1
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32 {
    // SAFETY: delegates to `wait4(pid, status, options, NULL)`.
    unsafe { wait4(pid, status, options, core::ptr::null_mut()) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn posix_spawnp(
    pid: *mut i32,
    file: *const c_char,
    file_actions: *const c_void,
    attrp: *const c_void,
    argv: *const *const c_char,
    envp: *const *const c_char,
) -> i32 {
    // SAFETY: delegates to `posix_spawn`.
    unsafe { posix_spawn(pid, file, file_actions, attrp, argv, envp) }
}

#[unsafe(no_mangle)]
extern "C" fn isatty(fd: i32) -> i32 {
    let mut buf = [0u8; 72];
    // `TIOCGETA = 0x40487413`.
    // SAFETY: probes whether fd is a terminal.
    i32::from(unsafe { ioctl(fd, 0x4048_7413, buf.as_mut_ptr()) } == 0)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tcgetattr(fd: i32, termios: *mut c_void) -> i32 {
    // SAFETY: `TIOCGETA`.
    unsafe { ioctl(fd, 0x4048_7413, termios) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tcsetattr(fd: i32, _opts: i32, termios: *const c_void) -> i32 {
    // SAFETY: `TIOCSETA`.
    unsafe { ioctl(fd, 0x8048_7414, termios) }
}

#[unsafe(no_mangle)]
extern "C" fn tcdrain(fd: i32) -> i32 {
    // SAFETY: `TIOCDRAIN`.
    unsafe { ioctl(fd, 0x2000_745e) }
}

#[unsafe(no_mangle)]
extern "C" fn tcflush(fd: i32, _queue: i32) -> i32 {
    let arg = 0i32;
    // SAFETY: `TIOCFLUSH`.
    unsafe { ioctl(fd, 0x8004_7410, &arg) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn cfgetispeed(t: *const u64) -> u64 {
    // `struct termios` on x86-64 Darwin: `c_ispeed` at offset 56.
    // SAFETY: caller provides valid `termios`.
    if t.is_null() { 0 } else { unsafe { *t.add(7) } }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn cfgetospeed(t: *const u64) -> u64 {
    // `c_ospeed` at offset 64.
    // SAFETY: caller provides valid `termios`.
    if t.is_null() { 0 } else { unsafe { *t.add(8) } }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn cfsetispeed(t: *mut u64, speed: u64) -> i32 {
    if t.is_null() {
        return -1;
    }
    // SAFETY: caller provides valid `termios`.
    unsafe { *t.add(7) = speed };
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn cfsetospeed(t: *mut u64, speed: u64) -> i32 {
    if t.is_null() {
        return -1;
    }
    // SAFETY: caller provides valid `termios`.
    unsafe { *t.add(8) = speed };
    0
}

// ---------------------------------------------- net / getopt / misc

#[unsafe(no_mangle)]
unsafe extern "C" fn inet_ntop(af: i32, src: *const u8, dst: *mut u8, size: u32) -> *const u8 {
    // SAFETY: delegates to `poly_libsystem::net::inet_ntop`.
    unsafe { poly_libsystem::net::inet_ntop(af, src, dst, size) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn inet_pton(af: i32, src: *const u8, dst: *mut u8) -> i32 {
    // SAFETY: delegates to `poly_libsystem::net::inet_pton`.
    unsafe { poly_libsystem::net::inet_pton(af, src, dst) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn recv(s: i32, buf: *mut c_void, len: usize, flags: i32) -> isize {
    // SAFETY: delegates to `recvfrom` (BSD 29).
    let _ = (flags, recvmsg);
    unsafe { read(s, buf.cast(), len) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn send(s: i32, buf: *const c_void, len: usize, flags: i32) -> isize {
    // SAFETY: delegates to `sendto(s, buf, len, flags, NULL, 0)`.
    unsafe { sendto(s, buf, len, flags, core::ptr::null(), 0) }
}

#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static mut optarg: *mut c_char = core::ptr::null_mut();

#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static mut optind: i32 = 1;

#[unsafe(no_mangle)]
extern "C" fn getopt_long(
    _argc: i32,
    _argv: *const *const c_char,
    _optstring: *const c_char,
    _longopts: *const c_void,
    _longindex: *mut i32,
) -> i32 {
    -1
}

#[unsafe(no_mangle)]
extern "C" fn catopen(_name: *const c_char, _oflag: i32) -> isize {
    -1
}

#[unsafe(no_mangle)]
extern "C" fn catgets(_catd: isize, _set_id: i32, _msg_id: i32, s: *const c_char) -> *const c_char {
    s
}

#[unsafe(no_mangle)]
extern "C" fn catclose(_catd: isize) -> i32 {
    -1
}

#[unsafe(no_mangle)]
extern "C" fn backtrace(_buffer: *mut *mut c_void, _size: i32) -> i32 {
    0
}

#[unsafe(no_mangle)]
extern "C" fn backtrace_symbols(_buffer: *const *mut c_void, _size: i32) -> *mut *mut c_char {
    core::ptr::null_mut()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn abort_report_np(fmt: *const u8) -> ! {
    if !fmt.is_null() {
        // SAFETY: best-effort message write to stderr.
        unsafe {
            let _ = write(2, fmt, cstr::strlen(fmt));
            let _ = write(2, b"\n".as_ptr(), 1);
        }
    }
    // SAFETY: ends the process with SIGABRT.
    unsafe { abort() }
}

// Unused helper hooks for potential future vararg wiring.
#[allow(dead_code)]
const _: (
    unsafe extern "C" fn(*mut u8, usize, *const u8, *mut VaListTag) -> i32,
    unsafe extern "C" fn(*mut *mut u8, *const u8, *mut VaListTag) -> i32,
) = (vsnprintf, vasprintf);
#[allow(dead_code)]
const _: i32 = sys::SIGABRT;
