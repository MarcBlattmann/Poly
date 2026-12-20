//! `ExtractIconExW` and `ExtractIconW` (`shellapi.h`).
//!
//! Loads the target PE as a datafile (`LOAD_LIBRARY_AS_DATAFILE`), enumerates `RT_GROUP_ICON`
//! resources to count or extract real embedded icons (`CreateIconFromResourceEx`), and falls back
//! to Poly's built-in program icon (`fileinfo::make_icon`) when a module has no icon resources.

use crate::fileinfo::make_icon;
use alloc::vec::Vec;
use core::ffi::c_void;
use poly_kernelbase::fileinfo::Icon;
use poly_kernelbase::shellops::{self, IconQuery};

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn LoadLibraryExW(name: *const u16, file: usize, flags: u32) -> usize;
    fn FreeLibrary(module: usize) -> i32;
    fn EnumResourceNamesW(
        module: usize,
        res_type: *const u16,
        cb: unsafe extern "system" fn(usize, *const u16, *const u16, isize) -> i32,
        lparam: isize,
    ) -> i32;
    fn FindResourceW(module: usize, name: *const u16, res_type: *const u16) -> usize;
    fn LoadResource(module: usize, res: usize) -> usize;
    fn LockResource(mem: usize) -> *const u8;
    fn SizeofResource(module: usize, res: usize) -> u32;
}

#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn LookupIconIdFromDirectoryEx(
        presbits: *const u8,
        f_icon: i32,
        cx_desired: i32,
        cy_desired: i32,
        flags: u32,
    ) -> i32;
    fn CreateIconFromResourceEx(
        presbits: *const u8,
        dw_res_size: u32,
        f_icon: i32,
        dw_ver: u32,
        cx_desired: i32,
        cy_desired: i32,
        flags: u32,
    ) -> usize;
}

const LOAD_LIBRARY_AS_DATAFILE: u32 = 0x2;
/// `RT_ICON` = 3, `RT_GROUP_ICON` = 14 (`winuser.h`).
const RT_ICON: *const u16 = 3 as *const u16;
const RT_GROUP_ICON: *const u16 = 14 as *const u16;
const ICON_RES_VER: u32 = 0x0003_0000;

enum ResName {
    Int(u16),
    Str(Vec<u16>),
}

unsafe extern "system" fn enum_group_icons(
    _module: usize,
    _res_type: *const u16,
    name: *const u16,
    lparam: isize,
) -> i32 {
    // SAFETY: `lparam` points to our local `Vec<ResName>`.
    let list = unsafe { &mut *(lparam as *mut Vec<ResName>) };
    if (name as usize) <= 0xFFFF {
        list.push(ResName::Int(name as usize as u16));
    } else {
        // SAFETY: resource string name is NUL-terminated.
        list.push(ResName::Str(unsafe { crate::com::wstr(name) }.to_vec()));
    }
    1
}

fn load_icon_from_group(module: usize, res_name: *const u16, size: i32) -> usize {
    // SAFETY: valid datafile module handle and resource identifiers.
    unsafe {
        let h_grp = FindResourceW(module, res_name, RT_GROUP_ICON);
        if h_grp == 0 {
            return 0;
        }
        let g_mem = LoadResource(module, h_grp);
        let g_ptr = LockResource(g_mem);
        if g_ptr.is_null() {
            return 0;
        }
        let icon_id = LookupIconIdFromDirectoryEx(g_ptr, 1, size, size, 0);
        if icon_id <= 0 {
            return 0;
        }
        let h_ico = FindResourceW(module, icon_id as usize as *const u16, RT_ICON);
        if h_ico == 0 {
            return 0;
        }
        let i_mem = LoadResource(module, h_ico);
        let i_ptr = LockResource(i_mem);
        let i_size = SizeofResource(module, h_ico);
        if i_ptr.is_null() || i_size == 0 {
            return 0;
        }
        CreateIconFromResourceEx(i_ptr, i_size, 1, ICON_RES_VER, size, size, 0)
    }
}

/// `ExtractIconExW(lpszFile, nIconIndex, phiconLarge, phiconSmall, nIcons)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ExtractIconExW(
    file: *const u16,
    index: i32,
    large_out: *mut usize,
    small_out: *mut usize,
    n_icons: u32,
) -> u32 {
    if file.is_null() {
        return 0;
    }
    let query = shellops::parse_icon_query(index, !large_out.is_null(), !small_out.is_null());
    // SAFETY: NUL-terminated path loaded read-only as a datafile.
    let module = unsafe { LoadLibraryExW(file, 0, LOAD_LIBRARY_AS_DATAFILE) };
    if module == 0 {
        return match query {
            IconQuery::Count => 0,
            _ => {
                // Fallback single icon if the file exists without PE resources.
                if n_icons == 0 {
                    return 0;
                }
                let mut written = 0u32;
                // SAFETY: caller's output slots.
                unsafe {
                    if !large_out.is_null() {
                        *large_out = make_icon(Icon::Program, 32);
                        written = 1;
                    }
                    if !small_out.is_null() {
                        *small_out = make_icon(Icon::Program, 16);
                        written = 1;
                    }
                }
                written
            }
        };
    }

    let mut groups: Vec<ResName> = Vec::new();
    // SAFETY: valid datafile module; `groups` lives across `EnumResourceNamesW`.
    unsafe {
        EnumResourceNamesW(module, RT_GROUP_ICON, enum_group_icons, (&raw mut groups) as isize);
    }

    let result = match query {
        IconQuery::Count => groups.len() as u32,
        IconQuery::ByResourceId(id) => {
            if n_icons == 0 {
                0
            } else {
                let res_ptr = id as usize as *const u16;
                let mut count = 0u32;
                if !large_out.is_null() {
                    let h = load_icon_from_group(module, res_ptr, 32);
                    // SAFETY: caller's output array.
                    unsafe { *large_out = h };
                    if h != 0 {
                        count += 1;
                    }
                }
                if !small_out.is_null() {
                    let h = load_icon_from_group(module, res_ptr, 16);
                    // SAFETY: caller's output array.
                    unsafe { *small_out = h };
                    if h != 0 && count == 0 {
                        count += 1;
                    }
                }
                count
            }
        }
        IconQuery::ByIndex(start) => {
            let start = start as usize;
            let mut count = 0u32;
            for i in 0..n_icons as usize {
                let Some(entry) = groups.get(start + i) else { break };
                let res_z;
                let res_ptr = match entry {
                    ResName::Int(id) => (*id) as usize as *const u16,
                    ResName::Str(s) => {
                        res_z = crate::com::nul(s);
                        res_z.as_ptr()
                    }
                };
                if !large_out.is_null() {
                    let h = load_icon_from_group(module, res_ptr, 32);
                    // SAFETY: caller provides `n_icons` slots.
                    unsafe { *large_out.add(i) = if h != 0 { h } else { make_icon(Icon::Program, 32) } };
                }
                if !small_out.is_null() {
                    let h = load_icon_from_group(module, res_ptr, 16);
                    // SAFETY: caller provides `n_icons` slots.
                    unsafe { *small_out.add(i) = if h != 0 { h } else { make_icon(Icon::Program, 16) } };
                }
                count += 1;
            }
            if count == 0 && start == 0 && n_icons > 0 {
                // SAFETY: caller provides at least 1 slot when `n_icons > 0`.
                unsafe {
                    if !large_out.is_null() {
                        *large_out = make_icon(Icon::Program, 32);
                        count = 1;
                    }
                    if !small_out.is_null() {
                        *small_out = make_icon(Icon::Program, 16);
                        count = 1;
                    }
                }
            }
            count
        }
    };

    // SAFETY: module handle loaded above.
    unsafe { FreeLibrary(module) };
    result
}

/// `ExtractIconW(hInst, pszExeFileName, nIconIndex)`: legacy wrapper returning a single large
/// `HICON`, or the icon count when `nIconIndex == -1`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ExtractIconW(_inst: *mut c_void, file: *const u16, index: u32) -> usize {
    if file.is_null() {
        return 0;
    }
    if index == u32::MAX {
        // SAFETY: querying count with null output buffers.
        return unsafe { ExtractIconExW(file, -1, core::ptr::null_mut(), core::ptr::null_mut(), 0) } as usize;
    }
    let mut icon = 0usize;
    // SAFETY: extracting one large icon into `icon`.
    let n = unsafe { ExtractIconExW(file, index as i32, &mut icon, core::ptr::null_mut(), 1) };
    if n > 0 { icon } else { 0 }
}
