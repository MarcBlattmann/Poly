//! libquarantine: process responsibility helpers (`<responsibility.h>`).

use core::ffi::c_void;

#[unsafe(no_mangle)]
extern "C" fn responsibility_get_pid_responsible_for_pid(pid: i32) -> i32 {
    pid
}

#[unsafe(no_mangle)]
extern "C" fn responsibility_spawnattrs_setdisclaim(_attrs: *mut c_void, _disclaim: i32) -> i32 {
    0
}
