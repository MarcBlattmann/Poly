//! libsystem_notify: Darwin notification registration (`<notify.h>`).

use core::ffi::{c_char, c_void};
use core::sync::atomic::{AtomicI32, Ordering};

const NOTIFY_STATUS_OK: u32 = 0;
const NOTIFY_STATUS_INVALID_TOKEN: u32 = 2;

static NEXT_TOKEN: AtomicI32 = AtomicI32::new(1);

#[unsafe(no_mangle)]
unsafe extern "C" fn notify_register_dispatch(
    name: *const c_char,
    out_token: *mut i32,
    _queue: *mut c_void,
    _handler: *const c_void,
) -> u32 {
    if name.is_null() || out_token.is_null() {
        return NOTIFY_STATUS_INVALID_TOKEN;
    }
    let tok = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    // SAFETY: caller provides output pointer.
    unsafe { *out_token = tok };
    NOTIFY_STATUS_OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn notify_register_file_descriptor(
    name: *const c_char,
    notify_fd: *mut i32,
    _flags: i32,
    out_token: *mut i32,
) -> u32 {
    if name.is_null() || notify_fd.is_null() || out_token.is_null() {
        return NOTIFY_STATUS_INVALID_TOKEN;
    }
    let tok = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    // SAFETY: caller provides output pointers.
    unsafe {
        *notify_fd = -1;
        *out_token = tok;
    }
    NOTIFY_STATUS_OK
}

#[unsafe(no_mangle)]
extern "C" fn notify_cancel(_token: i32) -> u32 {
    NOTIFY_STATUS_OK
}
