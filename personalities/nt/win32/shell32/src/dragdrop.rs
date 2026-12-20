//! Shell drag-and-drop functions (`shellapi.h`):
//! `DragAcceptFiles`, `DragQueryFileW`, `DragFinish`, `DragQueryPoint`.
//! Logic lives in `poly_kernelbase::shellops`.

use core::ffi::c_void;
use poly_kernelbase::shellops;

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GlobalLock(mem: *mut c_void) -> *const u8;
    fn GlobalUnlock(mem: *mut c_void) -> i32;
    fn GlobalSize(mem: *mut c_void) -> usize;
    fn GlobalFree(mem: *mut c_void) -> *mut c_void;
}

#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn SetPropW(hwnd: usize, name: *const u16, data: usize) -> i32;
    fn RemovePropW(hwnd: usize, name: *const u16) -> usize;
}

/// Window property recording `DragAcceptFiles(hwnd, TRUE)`.
const ACCEPT_FILES_PROP: &[u16] = &[
    b'S' as u16,
    b'h' as u16,
    b'e' as u16,
    b'l' as u16,
    b'l' as u16,
    b'A' as u16,
    b'c' as u16,
    b'c' as u16,
    b'e' as u16,
    b'p' as u16,
    b't' as u16,
    b'F' as u16,
    b'i' as u16,
    b'l' as u16,
    b'e' as u16,
    b's' as u16,
    0,
];

/// `POINT` (`windef.h`).
#[repr(C)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// `DragAcceptFiles(hWnd, fAccept)`: registers whether `hWnd` accepts dropped files (`WM_DROPFILES`).
#[unsafe(no_mangle)]
pub extern "system" fn DragAcceptFiles(hwnd: usize, accept: i32) {
    if hwnd == 0 {
        return;
    }
    // SAFETY: `ACCEPT_FILES_PROP` is NUL-terminated static UTF-16; `user32` validates `hwnd`.
    unsafe {
        if accept != 0 {
            SetPropW(hwnd, ACCEPT_FILES_PROP.as_ptr(), 1);
        } else {
            RemovePropW(hwnd, ACCEPT_FILES_PROP.as_ptr());
        }
    }
}

/// `DragQueryFileW(hDrop, iFile, lpszFile, cch)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DragQueryFileW(hdrop: *mut c_void, file_idx: u32, out: *mut u16, cch: u32) -> u32 {
    if hdrop.is_null() {
        return 0;
    }
    // SAFETY: `hdrop` is an `HGLOBAL` containing a `DROPFILES` structure.
    unsafe {
        let size = GlobalSize(hdrop);
        if size < shellops::DROPFILES_HEADER_SIZE {
            return 0;
        }
        let ptr = GlobalLock(hdrop);
        if ptr.is_null() {
            return 0;
        }
        let bytes = core::slice::from_raw_parts(ptr, size);
        let buf =
            if out.is_null() || cch == 0 { None } else { Some(core::slice::from_raw_parts_mut(out, cch as usize)) };
        let res = shellops::drag_query_file(bytes, file_idx, buf);
        GlobalUnlock(hdrop);
        res
    }
}

/// `DragQueryPoint(hDrop, ppt)`: retrieves the drop position in client coordinates; returns
/// non-zero when the drop occurred in the client area.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DragQueryPoint(hdrop: *mut c_void, pt: *mut Point) -> i32 {
    if hdrop.is_null() || pt.is_null() {
        return 0;
    }
    // SAFETY: `hdrop` is an `HGLOBAL` containing a `DROPFILES` structure; `pt` is writable.
    unsafe {
        let size = GlobalSize(hdrop);
        if size < shellops::DROPFILES_HEADER_SIZE {
            return 0;
        }
        let ptr = GlobalLock(hdrop);
        if ptr.is_null() {
            return 0;
        }
        let bytes = core::slice::from_raw_parts(ptr, size);
        let res = shellops::drag_query_point(bytes);
        GlobalUnlock(hdrop);
        match res {
            Some((x, y, in_client)) => {
                pt.write(Point { x, y });
                i32::from(in_client)
            }
            None => 0,
        }
    }
}

/// `DragFinish(hDrop)`: releases memory allocated for transferring dropped file names.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DragFinish(hdrop: *mut c_void) {
    if !hdrop.is_null() {
        // SAFETY: `hdrop` is owned by the caller per Learn docs (`GlobalFree`).
        unsafe { GlobalFree(hdrop) };
    }
}
