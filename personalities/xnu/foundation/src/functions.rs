//! Foundation C functions: `NSHomeDirectory`, `NSTemporaryDirectory`,
//! `NSSearchPathForDirectoriesInDomains`, `NSUserName`, `NSFullUserName`,
//! `NSHomeDirectoryForUser`, `NSClassFromString`, `NSSelectorFromString`,
//! `NSStringFromSelector`, `NSStringFromRange`, `NSLog`, `NSLogv`.

use crate::collections;
use crate::objc_class;
use crate::string;
use crate::sys::{self, NSRange};
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::c_char;
use poly_libsystem::printf::VaListTag;

/// Poly's per-user home directory path (no trailing slash). Does NOT depend
/// on `$HOME` (matching macOS spec: comes from the user database, not env).
pub fn home_dir_string() -> String {
    String::from("/Users/poly")
}

/// Poly's per-user temporary directory path (always has trailing slash and
/// `/var/folders/` prefix per spec). Does NOT depend on `$TMPDIR`.
pub fn temp_dir_string() -> String {
    let dir = "/var/folders/po/poly/T/";
    // Best-effort ensure the directory tree exists on the filesystem.
    for step in poly_foundation::file_error::intermediate_dirs(dir) {
        let p = sys::c_bytes(&step);
        // SAFETY: NUL-terminated path.
        unsafe { sys::mkdir(p.as_ptr().cast::<c_char>(), 0o755) };
    }
    String::from(dir)
}

#[unsafe(no_mangle)]
pub extern "C" fn NSHomeDirectory() -> u64 {
    let home = home_dir_string();
    for step in poly_foundation::file_error::intermediate_dirs(&home) {
        let p = sys::c_bytes(&step);
        // SAFETY: NUL-terminated path.
        unsafe { sys::mkdir(p.as_ptr().cast::<c_char>(), 0o755) };
    }
    string::from_rust_str(&home)
}

#[unsafe(no_mangle)]
pub extern "C" fn NSUserName() -> u64 {
    string::from_rust_str("poly")
}

#[unsafe(no_mangle)]
pub extern "C" fn NSFullUserName() -> u64 {
    string::from_rust_str("Poly User")
}

#[unsafe(no_mangle)]
pub extern "C" fn NSHomeDirectoryForUser(user_name: u64) -> u64 {
    if user_name == 0 {
        return NSHomeDirectory();
    }
    let u = string::to_rust_string(user_name);
    if u == "poly" || u.is_empty() {
        NSHomeDirectory()
    } else if u == "root" {
        string::from_rust_str("/var/root")
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn NSTemporaryDirectory() -> u64 {
    string::from_rust_str(&temp_dir_string())
}

#[unsafe(no_mangle)]
pub extern "C" fn NSSearchPathForDirectoriesInDomains(directory: usize, domain_mask: usize, expand_tilde: i8) -> u64 {
    let home = home_dir_string();
    let paths = poly_foundation::search_path::search_paths(directory, domain_mask, expand_tilde != 0, &home);
    let objs: Vec<u64> = paths.iter().map(|p| string::from_rust_str_owned(p)).collect();
    let arr = collections::array_from_slice(&objs);
    for o in objs {
        objc_class::release(o);
    }
    arr
}

#[unsafe(no_mangle)]
pub extern "C" fn NSClassFromString(name: u64) -> u64 {
    if name == 0 {
        return 0;
    }
    let s = sys::c_bytes(&string::to_rust_string(name));
    // SAFETY: NUL-terminated class name.
    unsafe { sys::objc_lookUpClass(s.as_ptr().cast::<c_char>()) }
}

#[unsafe(no_mangle)]
pub extern "C" fn NSSelectorFromString(name: u64) -> u64 {
    if name == 0 {
        return 0;
    }
    let s = sys::c_bytes(&string::to_rust_string(name));
    // SAFETY: NUL-terminated selector name.
    unsafe { sys::sel_registerName(s.as_ptr().cast::<c_char>()) }
}

#[unsafe(no_mangle)]
pub extern "C" fn NSStringFromSelector(sel: u64) -> u64 {
    if sel == 0 {
        return 0;
    }
    // SAFETY: `sel_getName` returns a NUL-terminated C string.
    let p = unsafe { sys::sel_getName(sel) };
    if p.is_null() {
        return 0;
    }
    let mut len = 0usize;
    // SAFETY: NUL-terminated C string.
    while unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `len` bytes before NUL.
    let bytes = unsafe { core::slice::from_raw_parts(p as *const u8, len) };
    string::from_rust_str(&String::from_utf8_lossy(bytes))
}

#[unsafe(no_mangle)]
pub extern "C" fn NSStringFromRange(range: NSRange) -> u64 {
    let text = alloc::format!("{{{}, {}}}", range.location, range.length);
    string::from_rust_str(&text)
}

/// # Safety
/// `args` must be a valid `va_list` matching `fmt`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn NSLogv(fmt: u64, args: *mut VaListTag) {
    if fmt == 0 {
        return;
    }
    // SAFETY: caller's `va_list` contract.
    let units = unsafe { string::format_with_va(fmt, args) };
    let mut out = Vec::new();
    poly_cf::encoding::to_utf8_lossy(&units, &mut out);
    out.push(b'\n');
    sys::stderr(&out);
}

core::arch::global_asm!(
    ".globl _NSLog",
    ".p2align 4",
    "_NSLog:",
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
    "    mov dword ptr [r10], 8",
    "    mov dword ptr [r10 + 4], 48",
    "    lea r11, [rbp + 16]",
    "    mov [r10 + 8], r11",
    "    mov [r10 + 16], rsp",
    "    mov rsi, r10",
    "    call _NSLogv",
    "    leave",
    "    ret",
);
