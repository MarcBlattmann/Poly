//! libsystem_trace: unified logging & signpost primitives (`<os/log.h>`,
//! `<os/signpost.h>`).

use core::ffi::{c_char, c_void};

#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static mut _os_log_default: u64 = 1;

#[unsafe(no_mangle)]
extern "C" fn os_log_create(_subsystem: *const c_char, _category: *const c_char) -> *mut c_void {
    (&raw mut _os_log_default).cast()
}

#[unsafe(no_mangle)]
extern "C" fn os_log_type_enabled(_log: *const c_void, _level: u8) -> bool {
    false
}

#[unsafe(no_mangle)]
extern "C" fn _os_log_impl(
    _dso: *mut c_void,
    _log: *mut c_void,
    _level: u8,
    _format: *const c_char,
    _buf: *mut u8,
    _size: u32,
) {
}

#[unsafe(no_mangle)]
extern "C" fn os_signpost_enabled(_log: *const c_void) -> bool {
    false
}

#[unsafe(no_mangle)]
extern "C" fn _os_signpost_emit_with_name_impl(
    _dso: *mut c_void,
    _log: *mut c_void,
    _kind: u8,
    _spid: u64,
    _name: *const c_char,
    _format: *const c_char,
    _buf: *mut u8,
    _size: u32,
) {
}
