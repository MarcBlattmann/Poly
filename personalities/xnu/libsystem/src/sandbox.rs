//! libsystem_sandbox: Seatbelt sandbox constants & entry points (`<sandbox.h>`).

use core::ffi::{c_char, c_void};

#[repr(transparent)]
struct SyncStr(*const c_char);
// SAFETY: points to an immutable `'static` C string literal.
unsafe impl Sync for SyncStr {}

#[unsafe(no_mangle)]
static APP_SANDBOX_READ: SyncStr = SyncStr(c"com.apple.app-sandbox.read".as_ptr());

#[unsafe(no_mangle)]
static APP_SANDBOX_READ_WRITE: SyncStr = SyncStr(c"com.apple.app-sandbox.read-write".as_ptr());

#[unsafe(no_mangle)]
extern "C" fn sandbox_check(_pid: i32, _operation: *const c_char, _kind: i32) -> i32 {
    // 0 = allowed (no sandbox profile active on Poly).
    0
}

#[unsafe(no_mangle)]
extern "C" fn sandbox_extension_consume(_token: *const c_char) -> i64 {
    0
}

#[unsafe(no_mangle)]
extern "C" fn sandbox_extension_issue_file(
    _extension_class: *const c_char,
    _path: *const c_char,
    _flags: u32,
) -> *mut c_char {
    core::ptr::null_mut()
}

#[unsafe(no_mangle)]
extern "C" fn sandbox_extension_release(_handle: i64) -> i32 {
    0
}

#[unsafe(no_mangle)]
extern "C" fn sandbox_free_error(_errbuf: *mut c_char) {}

#[unsafe(no_mangle)]
unsafe extern "C" fn sandbox_init_with_parameters(
    _profile: *const c_char,
    _flags: u64,
    _params: *const *const c_char,
    errorbuf: *mut *mut c_char,
) -> i32 {
    if !errorbuf.is_null() {
        // SAFETY: caller provides output pointer.
        unsafe { *errorbuf = core::ptr::null_mut() };
    }
    0
}

#[allow(dead_code)]
const _: *const c_void = core::ptr::null();
