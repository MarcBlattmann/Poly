//! Poly's own `/usr/lib/libsandbox.1.dylib`: thin Mach-O dylib shim over
//! `poly_mac_syslibs::sandbox`.

#![no_std]
#![allow(non_snake_case)]

extern crate alloc;

use alloc::boxed::Box;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::{CStr, c_char, c_int, c_void};
use poly_mac_syslibs::sandbox::{self, SandboxParams, SandboxProfile};

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
}

struct Malloc;

// SAFETY: delegates to libSystem's 16-byte-aligned C allocator.
unsafe impl GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > 16 {
            return core::ptr::null_mut();
        }
        // SAFETY: plain C allocation.
        unsafe { malloc(layout.size().max(1)).cast() }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        // SAFETY: `ptr` came from malloc/realloc.
        unsafe { free(ptr.cast()) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if layout.align() > 16 {
            return core::ptr::null_mut();
        }
        // SAFETY: `ptr` came from malloc/realloc.
        unsafe { realloc(ptr.cast(), new_size.max(1)).cast() }
    }
}

#[global_allocator]
static ALLOC: Malloc = Malloc;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    let msg = b"libsandbox[poly]: internal error\n";
    // SAFETY: static buffer write to stderr followed by abort.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

fn dup_cstr(msg: &str) -> *mut c_char {
    let len = msg.len();
    // SAFETY: plain C allocation for a NUL-terminated error message.
    unsafe {
        let p = malloc(len + 1).cast::<u8>();
        if p.is_null() {
            return core::ptr::null_mut();
        }
        core::ptr::copy_nonoverlapping(msg.as_ptr(), p, len);
        *p.add(len) = 0;
        p.cast()
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn sandbox_create_params() -> *mut SandboxParams {
    Box::into_raw(Box::new(SandboxParams::new()))
}

#[unsafe(no_mangle)]
pub extern "C" fn sandbox_free_params(params: *mut SandboxParams) {
    if !params.is_null() {
        // SAFETY: `params` came from `sandbox_create_params`.
        let _ = unsafe { Box::from_raw(params) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn sandbox_set_param(params: *mut SandboxParams, key: *const c_char, value: *const c_char) -> c_int {
    if params.is_null() || key.is_null() || value.is_null() {
        return -1;
    }
    // SAFETY: caller passes valid `params` and NUL-terminated C strings.
    let (p, k, v) = unsafe {
        (
            &mut *params,
            CStr::from_ptr(key).to_str().unwrap_or(""),
            CStr::from_ptr(value).to_str().unwrap_or(""),
        )
    };
    p.set(k, v)
}

#[unsafe(no_mangle)]
pub extern "C" fn sandbox_compile_string(
    profile: *const c_char,
    params: *const SandboxParams,
    errorbuf: *mut *mut c_char,
) -> *mut SandboxProfile {
    if !errorbuf.is_null() {
        // SAFETY: caller provides writable `char **` slot.
        unsafe { *errorbuf = core::ptr::null_mut() };
    }
    if profile.is_null() {
        if !errorbuf.is_null() {
            // SAFETY: caller provides writable `char **` slot.
            unsafe { *errorbuf = dup_cstr("null sandbox profile") };
        }
        return core::ptr::null_mut();
    }
    // SAFETY: caller passes valid NUL-terminated profile string.
    let src = match unsafe { CStr::from_ptr(profile) }.to_str() {
        Ok(s) => s,
        Err(_) => {
            if !errorbuf.is_null() {
                // SAFETY: caller provides writable `char **` slot.
                unsafe { *errorbuf = dup_cstr("non-UTF-8 sandbox profile") };
            }
            return core::ptr::null_mut();
        }
    };
    // SAFETY: `params` is either null or a valid `SandboxParams` from `sandbox_create_params`.
    let params_ref = if params.is_null() { None } else { Some(unsafe { &*params }) };
    match sandbox::compile_string(src, params_ref) {
        Ok(compiled) => Box::into_raw(Box::new(compiled)),
        Err(err) => {
            if !errorbuf.is_null() {
                // SAFETY: caller provides writable `char **` slot.
                unsafe { *errorbuf = dup_cstr(&err) };
            }
            core::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn sandbox_free_profile(profile: *mut SandboxProfile) {
    if !profile.is_null() {
        // SAFETY: `profile` came from `sandbox_compile_string`.
        let _ = unsafe { Box::from_raw(profile) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn sandbox_apply(profile: *const SandboxProfile) -> c_int {
    if profile.is_null() {
        return -1;
    }
    // SAFETY: `profile` came from `sandbox_compile_string`.
    sandbox::apply_profile(unsafe { &*profile })
}
