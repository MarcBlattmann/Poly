//! Our `dbghelp.dll` (ADR 0155): what Chrome, Crashpad, Electron, Notepad++,
//! and Windows crash handlers import.
//!
//! Backed by the host-testable `poly_backtrace` crate:
//! - Per-process symbol handler sessions (`SymInitialize`/`W`, `SymCleanup`,
//!   `SymGetSearchPathW`/`SymSetSearchPathW`, `SymSetOptions`/`SymGetOptions`)
//! - Module tracking (`SymLoadModule64`, `SymLoadModuleExW`, `SymUnloadModule64`,
//!   `SymRefreshModuleList`, `SymGetModuleBase64`, `SymGetModuleInfo64`/`W64`,
//!   `EnumerateLoadedModules64`/`W64`) with PE export-table symbol lookup
//!   (`SymFromAddr`/`W`)
//! - Safe bounds-checked `StackWalk64` (via caller's `ReadMemoryRoutine` or
//!   `ReadProcessMemory`)
//! - MSVC C++ name undecoration (`UnDecorateSymbolName`/`W`)
//! - PE image helpers (`ImageNtHeader`, `ImageDirectoryEntryToData`,
//!   `ImagehlpApiVersionEx`)
//! - Valid `MDMP` minidump output (`MiniDumpWriteDump`) with `SystemInfoStream`,
//!   `ModuleListStream`, `ThreadListStream`, optional `ExceptionStream`, and
//!   `MiscInfoStream` so Crashpad / Electron crash handlers succeed cleanly.

#![no_std]
#![allow(clippy::missing_safety_doc)]

extern crate alloc;

use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use poly_backtrace::minidump::{self, ExceptionInfo, MinidumpOptions, ModuleRecord, ThreadRecord};
use poly_backtrace::sym::{self, LoadedModule, SymTable};
use poly_backtrace::undecorate;
use poly_win32_netrt as rt;

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn WriteFile(h: isize, buf: *const u8, len: u32, written: *mut u32, overlapped: *mut u8) -> i32;
    fn ReadProcessMemory(process: isize, base: *const u8, buf: *mut u8, size: usize, read: *mut usize) -> i32;
    fn GetCurrentThreadId() -> u32;
    fn GetCurrentProcessId() -> u32;
}

const TRUE: i32 = 1;
const FALSE: i32 = 0;
const INVALID_HANDLE_VALUE: isize = -1;

/// `winerror.h`.
const ERROR_SUCCESS: u32 = 0;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_SUPPORTED: u32 = 50;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_MOD_NOT_FOUND: u32 = 126;
const ERROR_INVALID_ADDRESS: u32 = 487;
const ERROR_WRITE_FAULT: u32 = 29;

/// `dbghelp.h`: `SYMOPT_UNDNAME`.
const SYMOPT_UNDNAME: u32 = 0x2;
/// `winnt.h`: `IMAGE_FILE_MACHINE_AMD64`.
const IMAGE_FILE_MACHINE_AMD64: u32 = 0x8664;
/// `dbghelp.h`: `ADDRESS_MODE::AddrModeFlat`.
const ADDR_MODE_FLAT: u32 = 3;
/// `dbghelp.h`: `SYM_TYPE::SymNone`, `SymExport`.
const SYM_NONE: u32 = 0;
const SYM_EXPORT: u32 = 8;

/// Minimal spinlock for `no_std` process-wide symbol table state.
struct Lock<T> {
    busy: AtomicBool,
    val: UnsafeCell<T>,
}

// SAFETY: mutual exclusion is enforced by `busy` acquire/release spinlock.
unsafe impl<T: Send> Sync for Lock<T> {}

impl<T> Lock<T> {
    const fn new(val: T) -> Self {
        Self { busy: AtomicBool::new(false), val: UnsafeCell::new(val) }
    }

    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        while self.busy.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            core::hint::spin_loop();
        }
        // SAFETY: spinlock acquired exclusively above.
        let r = f(unsafe { &mut *self.val.get() });
        self.busy.store(false, Ordering::Release);
        r
    }
}

static SYMS: Lock<SymTable> = Lock::new(SymTable::new());
static OPTIONS: AtomicU32 = AtomicU32::new(SYMOPT_UNDNAME);

fn no(e: u32) -> i32 {
    rt::set_error(e);
    FALSE
}

unsafe fn read_ansi(p: *const u8) -> Option<Vec<u8>> {
    if p.is_null() {
        return None;
    }
    let mut out = Vec::new();
    for i in 0..4096 {
        // SAFETY: caller's NUL-terminated ANSI string.
        let b = unsafe { *p.add(i) };
        if b == 0 {
            break;
        }
        out.push(b);
    }
    Some(out)
}

unsafe fn ansi_to_wide(p: *const u8) -> Option<Vec<u16>> {
    // SAFETY: delegated to `read_ansi`.
    unsafe { read_ansi(p) }.map(|b| b.into_iter().map(u16::from).collect())
}

unsafe fn read_wide(p: *const u16) -> Option<Vec<u16>> {
    if p.is_null() {
        return None;
    }
    let mut out = Vec::new();
    for i in 0..4096 {
        // SAFETY: caller's NUL-terminated UTF-16 string.
        let c = unsafe { *p.add(i) };
        if c == 0 {
            break;
        }
        out.push(c);
    }
    Some(out)
}

unsafe fn write_ansi_trunc(dst: *mut u8, cap: usize, bytes: &[u8]) {
    if dst.is_null() || cap == 0 {
        return;
    }
    let n = bytes.len().min(cap - 1);
    // SAFETY: `dst` holds `cap` bytes and `n < cap`.
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, n);
        dst.add(n).write(0);
    }
}

unsafe fn write_wide_trunc(dst: *mut u16, cap: usize, units: &[u16]) {
    if dst.is_null() || cap == 0 {
        return;
    }
    let n = units.len().min(cap - 1);
    // SAFETY: `dst` holds `cap` UTF-16 code units and `n < cap`.
    unsafe {
        core::ptr::copy_nonoverlapping(units.as_ptr(), dst, n);
        dst.add(n).write(0);
    }
}

fn derive_module_name(image_name: &[u16]) -> Vec<u16> {
    let start = image_name.iter().rposition(|&c| c == b'\\' as u16 || c == b'/' as u16).map_or(0, |i| i + 1);
    let base = &image_name[start..];
    let end = base.iter().rposition(|&c| c == b'.' as u16).unwrap_or(base.len());
    base[..end].to_vec()
}

fn read_process_bytes(process: isize, addr: u64, buf: &mut [u8]) -> bool {
    let mut got = 0usize;
    // SAFETY: `ReadProcessMemory` safely validates target address; `buf` is writable.
    let ok = unsafe { ReadProcessMemory(process, addr as *const u8, buf.as_mut_ptr(), buf.len(), &mut got) };
    ok != 0 && got == buf.len()
}

fn format_symbol_name(name: &str) -> alloc::string::String {
    if OPTIONS.load(Ordering::SeqCst) & SYMOPT_UNDNAME != 0 {
        undecorate::undecorate(name, undecorate::flags::COMPLETE)
    } else {
        alloc::string::String::from(name)
    }
}

/// `SymInitialize(hProcess, UserSearchPath, fInvadeProcess)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SymInitialize(process: isize, path: *const u8, _invade: i32) -> i32 {
    // SAFETY: caller's optional NUL-terminated ANSI string.
    let wide = unsafe { ansi_to_wide(path) };
    match SYMS.with(|t| t.initialize(process as usize, wide.as_deref())) {
        Ok(()) => TRUE,
        Err(e) => no(e),
    }
}

/// `SymInitializeW(hProcess, UserSearchPath, fInvadeProcess)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SymInitializeW(process: isize, path: *const u16, _invade: i32) -> i32 {
    // SAFETY: caller's optional NUL-terminated UTF-16 string.
    let wide = unsafe { read_wide(path) };
    match SYMS.with(|t| t.initialize(process as usize, wide.as_deref())) {
        Ok(()) => TRUE,
        Err(e) => no(e),
    }
}

/// `SymCleanup(hProcess)`.
#[unsafe(no_mangle)]
pub extern "system" fn SymCleanup(process: isize) -> i32 {
    match SYMS.with(|t| t.cleanup(process as usize)) {
        Ok(()) => TRUE,
        Err(e) => no(e),
    }
}

/// `SymSetOptions(SymOptions)`: returns the options now set.
#[unsafe(no_mangle)]
pub extern "system" fn SymSetOptions(options: u32) -> u32 {
    OPTIONS.store(options, Ordering::SeqCst);
    options
}

/// `SymGetOptions()`.
#[unsafe(no_mangle)]
pub extern "system" fn SymGetOptions() -> u32 {
    OPTIONS.load(Ordering::SeqCst)
}

/// `SymSetSearchPathW(hProcess, SearchPath)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SymSetSearchPathW(process: isize, path: *const u16) -> i32 {
    // SAFETY: caller's optional NUL-terminated UTF-16 string.
    let wide = unsafe { read_wide(path) }.unwrap_or_default();
    match SYMS.with(|t| t.set_search_path(process as usize, &wide)) {
        Ok(()) => TRUE,
        Err(e) => no(e),
    }
}

/// `SymGetSearchPathW(hProcess, SearchPath, SearchPathLength)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SymGetSearchPathW(process: isize, path: *mut u16, length: u32) -> i32 {
    if path.is_null() || length == 0 {
        return no(ERROR_INSUFFICIENT_BUFFER);
    }
    let res = SYMS.with(|t| t.get_search_path(process as usize).map(|s| s.to_vec()));
    match res {
        Ok(wide) => {
            if wide.len() + 1 > length as usize {
                // SAFETY: caller buffer holds at least `length` UTF-16 code units.
                unsafe { write_wide_trunc(path, length as usize, &wide) };
                return no(ERROR_INSUFFICIENT_BUFFER);
            }
            // SAFETY: caller buffer holds at least `wide.len() + 1` UTF-16 code units.
            unsafe { write_wide_trunc(path, length as usize, &wide) };
            TRUE
        }
        Err(e) => no(e),
    }
}

fn load_module_inner(process: isize, image_name: Vec<u16>, module_name: Option<Vec<u16>>, base: u64, size: u32) -> u64 {
    if base == 0 {
        rt::set_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let derived = module_name.unwrap_or_else(|| derive_module_name(&image_name));
    let mut img_size = size;
    let mut checksum = 0u32;
    let mut timestamp = 0u32;

    // Best-effort read of PE header metadata when readable in target process.
    let mut dos = [0u8; 64];
    if read_process_bytes(process, base, &mut dos) && u16::from_le_bytes([dos[0], dos[1]]) == 0x5A4D {
        let lfanew = u32::from_le_bytes([dos[0x3C], dos[0x3D], dos[0x3E], dos[0x3F]]);
        if (0x40..0x1000_0000).contains(&lfanew) {
            let mut nt = [0u8; 24 + 96];
            if read_process_bytes(process, base.saturating_add(u64::from(lfanew)), &mut nt)
                && u32::from_le_bytes([nt[0], nt[1], nt[2], nt[3]]) == 0x0000_4550
            {
                timestamp = u32::from_le_bytes([nt[8], nt[9], nt[10], nt[11]]);
                let opt_magic = u16::from_le_bytes([nt[24], nt[25]]);
                if opt_magic == 0x10B || opt_magic == 0x20B {
                    if img_size == 0 {
                        img_size = u32::from_le_bytes([nt[24 + 56], nt[24 + 57], nt[24 + 58], nt[24 + 59]]);
                    }
                    checksum = u32::from_le_bytes([nt[24 + 64], nt[24 + 65], nt[24 + 66], nt[24 + 67]]);
                }
            }
        }
    }

    let symbols = sym::read_pe_exports(img_size, |rva, buf| {
        read_process_bytes(process, base.saturating_add(u64::from(rva)), buf)
    });
    let module = LoadedModule { base, size: img_size, checksum, timestamp, image_name, module_name: derived, symbols };
    match SYMS.with(|t| t.load_module(process as usize, module)) {
        Ok(Some(loaded)) => loaded,
        Ok(None) => {
            // Learn: module already loaded returns 0 with ERROR_SUCCESS.
            rt::set_error(ERROR_SUCCESS);
            0
        }
        Err(e) => {
            rt::set_error(e);
            0
        }
    }
}

/// `SymLoadModuleExW(hProcess, hFile, ImageName, ModuleName, BaseOfDll, DllSize, Data, Flags)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SymLoadModuleExW(
    process: isize,
    _file: isize,
    image_name: *const u16,
    module_name: *const u16,
    base: u64,
    size: u32,
    _data: *const u8,
    _flags: u32,
) -> u64 {
    // SAFETY: caller's optional NUL-terminated UTF-16 strings.
    let img = unsafe { read_wide(image_name) }.unwrap_or_default();
    // SAFETY: as above.
    let mod_name = unsafe { read_wide(module_name) };
    load_module_inner(process, img, mod_name, base, size)
}

/// `SymLoadModule64(hProcess, hFile, ImageName, ModuleName, BaseOfDll, SizeOfDll)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SymLoadModule64(
    process: isize,
    _file: isize,
    image_name: *const u8,
    module_name: *const u8,
    base: u64,
    size: u32,
) -> u64 {
    // SAFETY: caller's optional NUL-terminated ANSI strings.
    let img = unsafe { ansi_to_wide(image_name) }.unwrap_or_default();
    // SAFETY: as above.
    let mod_name = unsafe { ansi_to_wide(module_name) };
    load_module_inner(process, img, mod_name, base, size)
}

/// `SymUnloadModule64(hProcess, BaseOfDll)`.
#[unsafe(no_mangle)]
pub extern "system" fn SymUnloadModule64(process: isize, base: u64) -> i32 {
    match SYMS.with(|t| t.unload_module(process as usize, base)) {
        Ok(()) => TRUE,
        Err(e) => no(e),
    }
}

/// `SymRefreshModuleList(hProcess)`.
#[unsafe(no_mangle)]
pub extern "system" fn SymRefreshModuleList(process: isize) -> i32 {
    if SYMS.with(|t| t.is_initialized(process as usize)) { TRUE } else { no(ERROR_INVALID_HANDLE) }
}

/// `SymFromAddr(hProcess, Address, Displacement, Symbol)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SymFromAddr(
    process: isize,
    address: u64,
    displacement: *mut u64,
    symbol: *mut u8,
) -> i32 {
    if symbol.is_null() {
        return no(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: `SYMBOL_INFO` starts with `SizeOfStruct` (4 bytes) == 88.
    let size_of_struct = unsafe { core::ptr::read_unaligned(symbol as *const u32) };
    if size_of_struct != 88 {
        return no(ERROR_INVALID_PARAMETER);
    }
    let found = SYMS.with(|t| {
        t.sym_from_addr(process as usize, address)
            .map(|(m, s, disp)| (m.base, m.base.saturating_add(u64::from(s.rva)), s.name.clone(), disp))
    });
    let Ok((mod_base, sym_addr, raw_name, disp)) = found else {
        return no(ERROR_MOD_NOT_FOUND);
    };
    let name = format_symbol_name(&raw_name);
    let bytes = name.as_bytes();
    // SAFETY: caller's `SYMBOL_INFO` struct of 88 bytes + `MaxNameLen` tail.
    unsafe {
        let max_name = core::ptr::read_unaligned(symbol.add(80) as *const u32) as usize;
        core::ptr::write_unaligned(symbol.add(32) as *mut u64, mod_base);
        core::ptr::write_unaligned(symbol.add(56) as *mut u64, sym_addr);
        let written_len = if max_name > 0 { bytes.len().min(max_name - 1) } else { 0 };
        core::ptr::write_unaligned(symbol.add(76) as *mut u32, written_len as u32);
        if max_name > 0 {
            write_ansi_trunc(symbol.add(84), max_name, bytes);
        }
        if !displacement.is_null() {
            core::ptr::write_unaligned(displacement, disp);
        }
    }
    TRUE
}

/// `SymFromAddrW(hProcess, Address, Displacement, Symbol)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SymFromAddrW(
    process: isize,
    address: u64,
    displacement: *mut u64,
    symbol: *mut u8,
) -> i32 {
    if symbol.is_null() {
        return no(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: `SYMBOL_INFOW` starts with `SizeOfStruct` == 88.
    let size_of_struct = unsafe { core::ptr::read_unaligned(symbol as *const u32) };
    if size_of_struct != 88 {
        return no(ERROR_INVALID_PARAMETER);
    }
    let found = SYMS.with(|t| {
        t.sym_from_addr(process as usize, address)
            .map(|(m, s, disp)| (m.base, m.base.saturating_add(u64::from(s.rva)), s.name.clone(), disp))
    });
    let Ok((mod_base, sym_addr, raw_name, disp)) = found else {
        return no(ERROR_MOD_NOT_FOUND);
    };
    let name = format_symbol_name(&raw_name);
    let units: Vec<u16> = name.encode_utf16().collect();
    // SAFETY: caller's `SYMBOL_INFOW` struct of 88 bytes + `MaxNameLen` UTF-16 tail.
    unsafe {
        let max_name = core::ptr::read_unaligned(symbol.add(80) as *const u32) as usize;
        core::ptr::write_unaligned(symbol.add(32) as *mut u64, mod_base);
        core::ptr::write_unaligned(symbol.add(56) as *mut u64, sym_addr);
        let written_len = if max_name > 0 { units.len().min(max_name - 1) } else { 0 };
        core::ptr::write_unaligned(symbol.add(76) as *mut u32, written_len as u32);
        if max_name > 0 {
            write_wide_trunc(symbol.add(84) as *mut u16, max_name, &units);
        }
        if !displacement.is_null() {
            core::ptr::write_unaligned(displacement, disp);
        }
    }
    TRUE
}

/// `SymGetLineFromAddr64(hProcess, qwAddr, pdwDisplacement, Line64)`: no PDB line tables.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SymGetLineFromAddr64(
    _process: isize,
    _address: u64,
    _displacement: *mut u32,
    _line: *mut u8,
) -> i32 {
    no(ERROR_MOD_NOT_FOUND)
}

/// `SymGetLineFromAddrW64(hProcess, qwAddr, pdwDisplacement, Line64)`: no PDB line tables.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SymGetLineFromAddrW64(
    _process: isize,
    _address: u64,
    _displacement: *mut u32,
    _line: *mut u8,
) -> i32 {
    no(ERROR_MOD_NOT_FOUND)
}

/// `SymGetModuleInfo64(hProcess, qwAddr, ModuleInfo)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SymGetModuleInfo64(process: isize, address: u64, info: *mut u8) -> i32 {
    if info.is_null() {
        return no(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: `IMAGEHLP_MODULE64` starts with `SizeOfStruct`.
    let size = unsafe { core::ptr::read_unaligned(info as *const u32) };
    if size < 580 {
        return no(ERROR_INVALID_PARAMETER);
    }
    let found = SYMS.with(|t| t.find_module(process as usize, address).cloned());
    let Some(m) = found else {
        return no(ERROR_MOD_NOT_FOUND);
    };
    let sym_type = if m.symbols.is_empty() { SYM_NONE } else { SYM_EXPORT };
    let mod_a: Vec<u8> = m.module_name.iter().map(|&c| if c < 0x80 { c as u8 } else { b'?' }).collect();
    let img_a: Vec<u8> = m.image_name.iter().map(|&c| if c < 0x80 { c as u8 } else { b'?' }).collect();
    // SAFETY: `size >= 580` covers all fields written below (`dbghelp.h` `IMAGEHLP_MODULE64`).
    unsafe {
        core::ptr::write_unaligned(info.add(8) as *mut u64, m.base);
        core::ptr::write_unaligned(info.add(16) as *mut u32, m.size);
        core::ptr::write_unaligned(info.add(20) as *mut u32, m.timestamp);
        core::ptr::write_unaligned(info.add(24) as *mut u32, m.checksum);
        core::ptr::write_unaligned(info.add(28) as *mut u32, m.symbols.len() as u32);
        core::ptr::write_unaligned(info.add(32) as *mut u32, sym_type);
        write_ansi_trunc(info.add(36), 32, &mod_a);
        write_ansi_trunc(info.add(68), 256, &img_a);
        write_ansi_trunc(info.add(324), 256, &img_a);
    }
    TRUE
}

/// `SymGetModuleInfoW64(hProcess, qwAddr, ModuleInfo)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SymGetModuleInfoW64(process: isize, address: u64, info: *mut u8) -> i32 {
    if info.is_null() {
        return no(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: `IMAGEHLP_MODULEW64` starts with `SizeOfStruct`.
    let size = unsafe { core::ptr::read_unaligned(info as *const u32) };
    if size < 1124 {
        return no(ERROR_INVALID_PARAMETER);
    }
    let found = SYMS.with(|t| t.find_module(process as usize, address).cloned());
    let Some(m) = found else {
        return no(ERROR_MOD_NOT_FOUND);
    };
    let sym_type = if m.symbols.is_empty() { SYM_NONE } else { SYM_EXPORT };
    // SAFETY: `size >= 1124` covers all fields written below (`dbghelp.h` `IMAGEHLP_MODULEW64`).
    unsafe {
        core::ptr::write_unaligned(info.add(8) as *mut u64, m.base);
        core::ptr::write_unaligned(info.add(16) as *mut u32, m.size);
        core::ptr::write_unaligned(info.add(20) as *mut u32, m.timestamp);
        core::ptr::write_unaligned(info.add(24) as *mut u32, m.checksum);
        core::ptr::write_unaligned(info.add(28) as *mut u32, m.symbols.len() as u32);
        core::ptr::write_unaligned(info.add(32) as *mut u32, sym_type);
        write_wide_trunc(info.add(36) as *mut u16, 32, &m.module_name);
        write_wide_trunc(info.add(100) as *mut u16, 256, &m.image_name);
        write_wide_trunc(info.add(612) as *mut u16, 256, &m.image_name);
    }
    TRUE
}

/// `EnumerateLoadedModules64(hProcess, EnumLoadedModulesCallback, UserContext)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn EnumerateLoadedModules64(process: isize, callback: usize, context: usize) -> i32 {
    if callback == 0 {
        return no(ERROR_INVALID_PARAMETER);
    }
    type Cb = unsafe extern "system" fn(*const u8, u64, u32, usize) -> i32;
    let list = match SYMS.with(|t| t.modules(process as usize).map(|m| m.to_vec())) {
        Ok(m) => m,
        Err(e) => return no(e),
    };
    for m in list {
        let mut name: Vec<u8> = m.module_name.iter().map(|&c| if c < 0x80 { c as u8 } else { b'?' }).collect();
        name.push(0);
        // SAFETY: caller-provided `PENUMLOADED_MODULES_CALLBACK64`.
        let cont = unsafe { core::mem::transmute::<usize, Cb>(callback)(name.as_ptr(), m.base, m.size, context) };
        if cont == 0 {
            break;
        }
    }
    TRUE
}

/// `EnumerateLoadedModulesW64(hProcess, EnumLoadedModulesCallback, UserContext)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn EnumerateLoadedModulesW64(process: isize, callback: usize, context: usize) -> i32 {
    if callback == 0 {
        return no(ERROR_INVALID_PARAMETER);
    }
    type Cb = unsafe extern "system" fn(*const u16, u64, u32, usize) -> i32;
    let list = match SYMS.with(|t| t.modules(process as usize).map(|m| m.to_vec())) {
        Ok(m) => m,
        Err(e) => return no(e),
    };
    for m in list {
        let mut name = m.module_name;
        name.push(0);
        // SAFETY: caller-provided `PENUMLOADED_MODULES_CALLBACKW64`.
        let cont = unsafe { core::mem::transmute::<usize, Cb>(callback)(name.as_ptr(), m.base, m.size, context) };
        if cont == 0 {
            break;
        }
    }
    TRUE
}

/// `ImageNtHeader(Base)` (Learn; the layouts of `winnt.h`): the `IMAGE_NT_HEADERS` of the PE
/// image (mapped as an image or as a file) at `base`: `base` plus the DOS header's `e_lfanew`
/// (offset 0x3C), when the image starts with "MZ" and the headers with "PE\0\0"; NULL otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ImageNtHeader(base: *const u8) -> *const u8 {
    if base.is_null() {
        return core::ptr::null();
    }
    // SAFETY: the caller's mapped image: its DOS header (64 bytes) is readable.
    let (mz, lfanew) = unsafe {
        (core::ptr::read_unaligned(base as *const u16), core::ptr::read_unaligned(base.add(0x3C) as *const u32))
    };
    if mz != 0x5A4D || !(0x40..0x1000_0000).contains(&lfanew) {
        return core::ptr::null();
    }
    // SAFETY: the NT headers' offset the image's DOS header gives.
    let nt = unsafe { base.add(lfanew as usize) };
    // SAFETY: as above: the image's own headers.
    if unsafe { core::ptr::read_unaligned(nt as *const u32) } != 0x0000_4550 {
        return core::ptr::null();
    }
    nt
}

/// `ImageDirectoryEntryToData(Base, MappedAsImage, DirectoryEntry, Size)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ImageDirectoryEntryToData(
    base: *const u8,
    mapped_as_image: u8,
    dir_entry: u16,
    size: *mut u32,
) -> *mut u8 {
    if !size.is_null() {
        // SAFETY: caller's out-pointer.
        unsafe { size.write_unaligned(0) };
    }
    // SAFETY: validated inside `ImageNtHeader`.
    let nt = unsafe { ImageNtHeader(base) };
    if nt.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: valid NT headers returned by `ImageNtHeader`.
    unsafe {
        let num_sections = core::ptr::read_unaligned(nt.add(6) as *const u16) as usize;
        let opt_size = core::ptr::read_unaligned(nt.add(20) as *const u16) as usize;
        let opt = nt.add(24);
        let magic = core::ptr::read_unaligned(opt as *const u16);
        let (dd_off, num_dd_off) = match magic {
            0x10B => (96usize, 92usize),
            0x20B => (112usize, 108usize),
            _ => return core::ptr::null_mut(),
        };
        let num_dd = core::ptr::read_unaligned(opt.add(num_dd_off) as *const u32) as usize;
        if usize::from(dir_entry) >= num_dd {
            return core::ptr::null_mut();
        }
        let dd = opt.add(dd_off + usize::from(dir_entry) * 8);
        let rva = core::ptr::read_unaligned(dd as *const u32);
        let dir_size = core::ptr::read_unaligned(dd.add(4) as *const u32);
        if rva == 0 || dir_size == 0 {
            return core::ptr::null_mut();
        }
        if !size.is_null() {
            size.write_unaligned(dir_size);
        }
        if mapped_as_image != 0 {
            return base.add(rva as usize) as *mut u8;
        }
        // File-mapped: translate RVA through the section table.
        let sections = opt.add(opt_size);
        for i in 0..num_sections {
            let sec = sections.add(i * 40);
            let va = core::ptr::read_unaligned(sec.add(12) as *const u32);
            let raw_size = core::ptr::read_unaligned(sec.add(16) as *const u32);
            let raw_ptr = core::ptr::read_unaligned(sec.add(20) as *const u32);
            if rva >= va && rva < va.saturating_add(raw_size) {
                return base.add((raw_ptr + (rva - va)) as usize) as *mut u8;
            }
        }
        core::ptr::null_mut()
    }
}

/// `API_VERSION` (`dbghelp.h`).
#[repr(C)]
struct ApiVersion {
    major: u16,
    minor: u16,
    revision: u16,
    reserved: u16,
}

static API_VER: ApiVersion = ApiVersion { major: 4, minor: 0, revision: 12, reserved: 0 };

/// `ImagehlpApiVersionEx(AppVersion)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ImagehlpApiVersionEx(_app_version: *const u8) -> *const u8 {
    core::ptr::addr_of!(API_VER) as *const u8
}

/// `SymGetModuleBase64(hProcess, qwAddr)`.
#[unsafe(no_mangle)]
pub extern "system" fn SymGetModuleBase64(process: isize, address: u64) -> u64 {
    match SYMS.with(|t| t.find_module(process as usize, address).map(|m| m.base)) {
        Some(base) => base,
        None => {
            rt::set_error(ERROR_MOD_NOT_FOUND);
            0
        }
    }
}

/// `SymFunctionTableAccess64(hProcess, AddrBase)`: no function table.
#[unsafe(no_mangle)]
pub extern "system" fn SymFunctionTableAccess64(_process: isize, _address: u64) -> *mut u8 {
    core::ptr::null_mut()
}

/// `SymSrvGetFileIndexInfo(File, Info, Flags)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SymSrvGetFileIndexInfo(_file: *const u8, _info: *mut u8, _flags: u32) -> i32 {
    no(ERROR_NOT_SUPPORTED)
}

/// `UnDecorateSymbolName(name, outputString, maxStringLength, flags)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn UnDecorateSymbolName(name: *const u8, output: *mut u8, max_len: u32, flags: u32) -> u32 {
    if name.is_null() || output.is_null() || max_len == 0 {
        rt::set_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    // SAFETY: caller's NUL-terminated ANSI string.
    let Some(bytes) = (unsafe { read_ansi(name) }) else {
        return 0;
    };
    let Ok(s) = core::str::from_utf8(&bytes) else {
        // SAFETY: caller's output buffer holds `max_len` bytes.
        unsafe { write_ansi_trunc(output, max_len as usize, &bytes) };
        return bytes.len().min(max_len as usize - 1) as u32;
    };
    let undec = undecorate::undecorate(s, flags);
    let out_bytes = undec.as_bytes();
    // SAFETY: caller's output buffer holds `max_len` bytes.
    unsafe { write_ansi_trunc(output, max_len as usize, out_bytes) };
    out_bytes.len().min(max_len as usize - 1) as u32
}

/// `UnDecorateSymbolNameW(name, outputString, maxStringLength, flags)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn UnDecorateSymbolNameW(
    name: *const u16,
    output: *mut u16,
    max_len: u32,
    flags: u32,
) -> u32 {
    if name.is_null() || output.is_null() || max_len == 0 {
        rt::set_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    // SAFETY: caller's NUL-terminated UTF-16 string.
    let Some(units) = (unsafe { read_wide(name) }) else {
        return 0;
    };
    let s: alloc::string::String = char::decode_utf16(units.iter().copied()).map(|c| c.unwrap_or('?')).collect();
    let undec = undecorate::undecorate(&s, flags);
    let out_units: Vec<u16> = undec.encode_utf16().collect();
    // SAFETY: caller's output buffer holds `max_len` UTF-16 code units.
    unsafe { write_wide_trunc(output, max_len as usize, &out_units) };
    out_units.len().min(max_len as usize - 1) as u32
}

/// `StackWalk64(...)`: bounds-checked frame-pointer stack walk for x64.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn StackWalk64(
    machine: u32,
    process: isize,
    _thread: isize,
    frame: *mut u8,
    context: *mut u8,
    read_memory: usize,
    _function_table: usize,
    _module_base: usize,
    _translate: usize,
) -> i32 {
    if frame.is_null() || machine != IMAGE_FILE_MACHINE_AMD64 {
        return no(ERROR_INVALID_ADDRESS);
    }
    type ReadMemFn = unsafe extern "system" fn(isize, u64, *mut u8, u32, *mut u32) -> i32;
    let read_qword = |addr: u64| -> Option<u64> {
        let mut buf = [0u8; 8];
        if read_memory != 0 {
            let mut got = 0u32;
            // SAFETY: caller-provided `PREAD_PROCESS_MEMORY_ROUTINE64`.
            let ok = unsafe {
                core::mem::transmute::<usize, ReadMemFn>(read_memory)(process, addr, buf.as_mut_ptr(), 8, &mut got)
            };
            (ok != 0 && got == 8).then(|| u64::from_le_bytes(buf))
        } else {
            read_process_bytes(process, addr, &mut buf).then(|| u64::from_le_bytes(buf))
        }
    };

    // SAFETY: caller's `STACKFRAME64` (264 bytes on x64).
    let (pc, fp, pc_mode, fp_mode) = unsafe {
        (
            core::ptr::read_unaligned(frame as *const u64),
            core::ptr::read_unaligned(frame.add(32) as *const u64),
            core::ptr::read_unaligned(frame.add(12) as *const u32),
            core::ptr::read_unaligned(frame.add(44) as *const u32),
        )
    };
    if pc == 0 || pc_mode != ADDR_MODE_FLAT || fp_mode != ADDR_MODE_FLAT {
        return no(ERROR_INVALID_ADDRESS);
    }
    let Some((caller_fp, ret_addr)) = sym::step_frame_x64(fp, read_qword) else {
        return no(ERROR_INVALID_ADDRESS);
    };
    // SAFETY: updating caller's `STACKFRAME64` (and optional x64 `CONTEXT`).
    unsafe {
        core::ptr::write_unaligned(frame.add(16) as *mut u64, ret_addr); // AddrReturn.Offset
        core::ptr::write_unaligned(frame.add(28) as *mut u32, ADDR_MODE_FLAT);
        core::ptr::write_unaligned(frame as *mut u64, ret_addr); // AddrPC.Offset
        core::ptr::write_unaligned(frame.add(32) as *mut u64, caller_fp); // AddrFrame.Offset
        core::ptr::write_unaligned(frame.add(48) as *mut u64, fp.saturating_add(16)); // AddrStack.Offset
        core::ptr::write_unaligned(frame.add(60) as *mut u32, ADDR_MODE_FLAT);
        if !context.is_null() {
            core::ptr::write_unaligned(context.add(0x98) as *mut u64, fp.saturating_add(16)); // Rsp
            core::ptr::write_unaligned(context.add(0xA0) as *mut u64, caller_fp); // Rbp
            core::ptr::write_unaligned(context.add(0xF8) as *mut u64, ret_addr); // Rip
        }
    }
    TRUE
}

fn read_exception_param(process: isize, param: *const u8) -> Option<ExceptionInfo> {
    if param.is_null() {
        return None;
    }
    // `MINIDUMP_EXCEPTION_INFORMATION`: ThreadId (0), pad (4), ExceptionPointers (8), ClientPointers (16).
    // SAFETY: caller's `PMINIDUMP_EXCEPTION_INFORMATION`.
    let (tid, ex_ptrs, client_ptrs) = unsafe {
        (
            core::ptr::read_unaligned(param as *const u32),
            core::ptr::read_unaligned(param.add(8) as *const u64),
            core::ptr::read_unaligned(param.add(16) as *const i32),
        )
    };
    if ex_ptrs == 0 {
        return None;
    }
    let mut ptrs_buf = [0u8; 8];
    let ex_rec_addr = if client_ptrs != 0 {
        read_process_bytes(process, ex_ptrs, &mut ptrs_buf).then(|| u64::from_le_bytes(ptrs_buf))?
    } else {
        // SAFETY: local `EXCEPTION_POINTERS.ExceptionRecord` pointer.
        unsafe { core::ptr::read_unaligned(ex_ptrs as *const u64) }
    };
    if ex_rec_addr == 0 {
        return None;
    }
    let mut rec = [0u8; 152];
    if client_ptrs != 0 {
        if !read_process_bytes(process, ex_rec_addr, &mut rec) {
            return None;
        }
    } else {
        // SAFETY: local `EXCEPTION_RECORD` (152 bytes on x64).
        unsafe { core::ptr::copy_nonoverlapping(ex_rec_addr as *const u8, rec.as_mut_ptr(), rec.len()) };
    }
    let rd_u32 = |o: usize| u32::from_le_bytes([rec[o], rec[o + 1], rec[o + 2], rec[o + 3]]);
    let rd_u64 = |o: usize| {
        u64::from_le_bytes([rec[o], rec[o + 1], rec[o + 2], rec[o + 3], rec[o + 4], rec[o + 5], rec[o + 6], rec[o + 7]])
    };
    let num_params = (rd_u32(24) as usize).min(15);
    let mut parameters = Vec::with_capacity(num_params);
    for i in 0..num_params {
        parameters.push(rd_u64(32 + i * 8));
    }
    Some(ExceptionInfo {
        thread_id: tid,
        exception_code: rd_u32(0),
        exception_flags: rd_u32(4),
        exception_record: rd_u64(8),
        exception_address: rd_u64(16),
        parameters,
    })
}

/// `MiniDumpWriteDump(hProcess, ProcessId, hFile, DumpType, ExceptionParam, UserStreamParam, CallbackParam)`.
///
/// Writes a valid `MDMP` minidump containing `SystemInfoStream`, `ModuleListStream`,
/// `ThreadListStream`, optional `ExceptionStream`, and `MiscInfoStream` so Chrome
/// Crashpad / Electron crash handlers succeed cleanly.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn MiniDumpWriteDump(
    process: isize,
    pid: u32,
    file: isize,
    dump_type: u32,
    exception: *const u8,
    _user_streams: *const u8,
    _callback: *const u8,
) -> i32 {
    if file == 0 || file == INVALID_HANDLE_VALUE {
        return no(ERROR_INVALID_HANDLE);
    }
    // SAFETY: plain kernel32 calls.
    let actual_pid = if pid != 0 { pid } else { unsafe { GetCurrentProcessId() } };
    // SAFETY: plain kernel32 call.
    let tid = unsafe { GetCurrentThreadId() };

    let modules: Vec<ModuleRecord> = SYMS.with(|t| {
        t.modules(process as usize)
            .map(|list| {
                list.iter()
                    .map(|m| ModuleRecord {
                        base: m.base,
                        size: m.size,
                        checksum: m.checksum,
                        timestamp: m.timestamp,
                        name_utf16: if m.image_name.is_empty() { m.module_name.clone() } else { m.image_name.clone() },
                        version: None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    });

    let ex_info = read_exception_param(process, exception);
    let opts = MinidumpOptions {
        process_id: actual_pid,
        timestamp: 0,
        dump_type: u64::from(dump_type),
        processor_arch: minidump::arch::AMD64,
        processor_count: 1,
        os_major: 10,
        os_minor: 0,
        os_build: 26200,
        modules,
        threads: alloc::vec![ThreadRecord { thread_id: tid, ..ThreadRecord::default() }],
        exception: ex_info,
    };
    let bytes = minidump::build_minidump(&opts);
    let mut written_total = 0usize;
    while written_total < bytes.len() {
        let mut chunk = 0u32;
        let rem = (bytes.len() - written_total).min(u32::MAX as usize) as u32;
        // SAFETY: `file` validated non-null/non-invalid; `bytes` slice is live.
        let ok = unsafe { WriteFile(file, bytes.as_ptr().add(written_total), rem, &mut chunk, core::ptr::null_mut()) };
        if ok == 0 || chunk == 0 {
            return no(ERROR_WRITE_FAULT);
        }
        written_total += chunk as usize;
    }
    TRUE
}

/// The entry point (`DllMain`): nothing to set up.
#[unsafe(no_mangle)]
pub extern "system" fn dbghelp_main(_module: *mut u8, _reason: u32, _reserved: *mut u8) -> i32 {
    1
}

mod apps;
