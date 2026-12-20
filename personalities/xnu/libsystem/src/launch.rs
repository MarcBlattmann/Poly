//! liblaunch: `bootstrap_*` and `launch_data_*` / `launch_msg` over
//! `poly_libsystem::launch` (matching `specs/macos/liblaunch.dylib/*.yaml`).

use core::ffi::c_char;
use poly_libsystem::launch::{self, Alloc, BOOTSTRAP_UNKNOWN_SERVICE, BootstrapRegistry, LaunchData, LaunchDataType};

unsafe extern "C" {
    fn malloc(size: usize) -> *mut u8;
    fn free(p: *mut u8);
    fn getpid() -> i32;
    fn mach_port_allocate(task: u32, right: u32, name: *mut u32) -> i32;
    static mach_task_self_: u32;
}

const MACH_PORT_RIGHT_RECEIVE: u32 = 1;

struct LibcAlloc;

impl Alloc for LibcAlloc {
    fn alloc(&mut self, size: usize) -> *mut u8 {
        // SAFETY: delegates to libsystem_malloc.
        unsafe { malloc(size) }
    }
    fn free(&mut self, ptr: *mut u8) {
        // SAFETY: delegates to libsystem_malloc.
        unsafe { free(ptr) }
    }
}

static REGISTRY: crate::Global<BootstrapRegistry> = crate::Global::new(BootstrapRegistry::new());

fn reg() -> &'static mut BootstrapRegistry {
    // SAFETY: single-threaded v0.
    unsafe { REGISTRY.get() }
}

unsafe fn cstr_bytes<'a>(p: *const c_char) -> &'a [u8] {
    if p.is_null() {
        return b"";
    }
    // SAFETY: caller passes a NUL-terminated C string.
    unsafe { core::slice::from_raw_parts(p as *const u8, poly_libsystem::cstr::strlen(p as *const u8)) }
}

#[unsafe(no_mangle)]
extern "C" fn bootstrap_strerror(r: i32) -> *const c_char {
    launch::bootstrap_strerror(r) as *const c_char
}

#[unsafe(no_mangle)]
unsafe extern "C" fn bootstrap_check_in(bp: u32, service_name: *const c_char, sp: *mut u32) -> i32 {
    if bp == 0 || bp == u32::MAX {
        return launch::MACH_SEND_INVALID_DEST;
    }
    if service_name.is_null() || sp.is_null() {
        return launch::KERN_INVALID_VALUE;
    }
    // SAFETY: caller provides valid C string and output port pointer.
    let name = unsafe { cstr_bytes(service_name) };
    // SAFETY: getpid is always valid.
    let pid = unsafe { getpid() } as u32;
    let mut port = 0u32;
    // SAFETY: allocate a receive right on the calling task.
    let kr = unsafe { mach_port_allocate(mach_task_self_, MACH_PORT_RIGHT_RECEIVE, &mut port) };
    if kr != launch::KERN_SUCCESS {
        return kr;
    }
    match reg().check_in(bp, pid, name, port) {
        Ok(_qlimit) => {
            // SAFETY: caller provides output pointer.
            unsafe { *sp = port };
            launch::BOOTSTRAP_SUCCESS
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn bootstrap_look_up(bp: u32, service_name: *const c_char, sp: *mut u32) -> i32 {
    if bp == 0 || bp == u32::MAX {
        return launch::MACH_SEND_INVALID_DEST;
    }
    if service_name.is_null() || sp.is_null() {
        return launch::KERN_INVALID_VALUE;
    }
    // SAFETY: caller provides valid C string.
    let name = unsafe { cstr_bytes(service_name) };
    match reg().look_up(bp, name) {
        Ok((_owner_pid, p)) => {
            // SAFETY: caller provides output pointer.
            unsafe { *sp = p };
            launch::BOOTSTRAP_SUCCESS
        }
        Err(_) => BOOTSTRAP_UNKNOWN_SERVICE,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn bootstrap_register(bp: u32, service_name: *const c_char, sp: u32) -> i32 {
    if bp == 0 || bp == u32::MAX {
        return launch::MACH_SEND_INVALID_DEST;
    }
    if service_name.is_null() {
        return launch::KERN_INVALID_VALUE;
    }
    // SAFETY: caller provides valid C string.
    let name = unsafe { cstr_bytes(service_name) };
    // SAFETY: getpid is always valid.
    let pid = unsafe { getpid() } as u32;
    match reg().register(bp, pid, name, sp) {
        Ok(()) => launch::BOOTSTRAP_SUCCESS,
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
extern "C" fn launch_data_alloc(kind: i32) -> *mut LaunchData {
    let ty = match kind {
        1 => LaunchDataType::Data,
        2 => LaunchDataType::Dictionary,
        3 => LaunchDataType::Array,
        4 => LaunchDataType::Fd,
        5 => LaunchDataType::Integer,
        6 => LaunchDataType::Real,
        7 => LaunchDataType::Bool,
        8 => LaunchDataType::String,
        9 => LaunchDataType::Opaque,
        10 => LaunchDataType::Errno,
        _ => LaunchDataType::Dictionary,
    };
    launch::launch_data_alloc(&mut LibcAlloc, ty)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn launch_data_new_string(s: *const c_char) -> *mut LaunchData {
    // SAFETY: caller passes a NUL-terminated string.
    unsafe { launch::launch_data_new_string(&mut LibcAlloc, s as *const u8) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn launch_data_get_type(d: *const LaunchData) -> i32 {
    // SAFETY: caller passes a valid `launch_data_t`.
    unsafe { launch::launch_data_get_type(d) as i32 }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn launch_data_get_integer(d: *const LaunchData) -> i64 {
    // SAFETY: caller passes a valid `launch_data_t`.
    unsafe { launch::launch_data_get_integer(d) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn launch_data_get_errno(d: *const LaunchData) -> i32 {
    // SAFETY: caller passes a valid `launch_data_t`.
    unsafe { launch::launch_data_get_errno(d) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn launch_data_dict_insert(dict: *mut LaunchData, what: *mut LaunchData, key: *const c_char) -> bool {
    // SAFETY: caller passes valid dict, value, and NUL-terminated key.
    unsafe { launch::launch_data_dict_insert(&mut LibcAlloc, dict, what, key as *const u8) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn launch_data_dict_lookup(dict: *const LaunchData, key: *const c_char) -> *mut LaunchData {
    // SAFETY: caller passes valid dict and NUL-terminated key.
    unsafe { launch::launch_data_dict_lookup(dict, key as *const u8) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn launch_data_free(d: *mut LaunchData) {
    // SAFETY: caller passes a `launch_data_t` allocated by this library.
    unsafe { launch::launch_data_free(&mut LibcAlloc, d) };
}

#[unsafe(no_mangle)]
extern "C" fn launch_msg(_request: *const LaunchData) -> *mut LaunchData {
    // No launchd daemon in v0: report ESRCH (3) as a launch_data errno object.
    launch::launch_data_new_errno(&mut LibcAlloc, 3)
}
