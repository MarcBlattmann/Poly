//! libsystem_coreservices: `_dirhelper` (per-user temp/cache directories).

use core::ffi::c_char;

/// `_dirhelper(which, buf, bufsize)`: returns `buf` filled with a temporary
/// directory path (`/tmp/`), or NULL if `buf` is too small.
#[unsafe(no_mangle)]
unsafe extern "C" fn _dirhelper(_which: i32, buf: *mut c_char, bufsize: usize) -> *mut c_char {
    const TMP: &[u8] = b"/tmp/\0";
    if buf.is_null() || bufsize < TMP.len() {
        return core::ptr::null_mut();
    }
    // SAFETY: caller provides writable `buf` of at least `bufsize` bytes.
    unsafe { core::ptr::copy_nonoverlapping(TMP.as_ptr(), buf as *mut u8, TMP.len()) };
    buf
}
