//! `SHFileOperationW` (`shellapi.h`): copy, move, delete, and rename files/directories with
//! wildcard expansion and recursive traversal. Parsing and path helpers live in
//! `poly_kernelbase::shellops`.

use crate::com::nul;
use alloc::vec::Vec;
use core::ffi::c_void;
use poly_kernelbase::{shellitem as si, shellops};

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CopyFileW(from: *const u16, to: *const u16, fail_if_exists: i32) -> i32;
    fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    fn DeleteFileW(name: *const u16) -> i32;
    fn CreateDirectoryW(name: *const u16, security: *const u8) -> i32;
    fn RemoveDirectoryW(name: *const u16) -> i32;
    fn GetFileAttributesW(name: *const u16) -> u32;
    fn SetFileAttributesW(name: *const u16, attrs: u32) -> i32;
    fn FindFirstFileW(pattern: *const u16, data: *mut u8) -> usize;
    fn FindNextFileW(find: usize, data: *mut u8) -> i32;
    fn FindClose(find: usize) -> i32;
    fn GetLastError() -> u32;
}

const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
const INVALID_HANDLE_VALUE: usize = usize::MAX;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
const MOVEFILE_COPY_ALLOWED: u32 = 0x2;
const ERROR_FILE_NOT_FOUND: i32 = 2;
const ERROR_INVALID_PARAMETER: i32 = 87;
const ERROR_CALL_NOT_IMPLEMENTED: i32 = 120;
const FIND_DATA_SIZE: usize = 592;
const FIND_ATTRS_AT: usize = 0;
const FIND_NAME_AT: usize = 44;

/// `SHFILEOPSTRUCTW` (`shellapi.h`).
#[repr(C)]
pub struct ShFileOpStructW {
    pub hwnd: usize,
    pub w_func: u32,
    pub p_from: *const u16,
    pub p_to: *const u16,
    pub f_flags: u16,
    pub f_any_operations_aborted: i32,
    pub h_name_mappings: *mut c_void,
    pub lpsz_progress_title: *const u16,
}

/// Read a double-NUL-terminated UTF-16 string list from caller memory.
///
/// # Safety
/// `p` must point to a valid double-NUL-terminated UTF-16 string list.
unsafe fn read_multi_sz(p: *const u16) -> Vec<Vec<u16>> {
    if p.is_null() {
        return Vec::new();
    }
    let mut len = 0usize;
    loop {
        // SAFETY: caller guarantees double-NUL termination.
        let c = unsafe { *p.add(len) };
        if c == 0 {
            // SAFETY: check next unit for double-NUL terminator.
            let next = unsafe { *p.add(len + 1) };
            len += 1;
            if next == 0 {
                break;
            }
        } else {
            len += 1;
        }
    }
    // SAFETY: `len + 1` units were just scanned.
    shellops::parse_multi_sz(unsafe { core::slice::from_raw_parts(p, len + 1) })
}

fn file_attrs(path: &[u16]) -> Option<u32> {
    let z = nul(path);
    // SAFETY: NUL-terminated path.
    let a = unsafe { GetFileAttributesW(z.as_ptr()) };
    (a != INVALID_FILE_ATTRIBUTES).then_some(a)
}

fn is_dir(path: &[u16]) -> bool {
    file_attrs(path).is_some_and(|a| a & FILE_ATTRIBUTE_DIRECTORY != 0)
}

fn unique_dest(dst: &[u16], flags: u16) -> Vec<u16> {
    if flags & shellops::FOF_RENAMEONCOLLISION == 0 || file_attrs(dst).is_none() {
        return dst.to_vec();
    }
    let parent = si::parent(dst).unwrap_or_default();
    let name = shellops::base_name(dst);
    let mut n = 1u32;
    loop {
        let candidate = shellops::join_path(&parent, &si::collision_name(name, n));
        if file_attrs(&candidate).is_none() {
            return candidate;
        }
        n += 1;
    }
}

fn find_entries(dir: &[u16], pattern: &[u16]) -> Vec<(Vec<u16>, bool)> {
    let star = [u16::from(b'*')];
    let search = nul(&shellops::join_path(dir, &star));
    let mut data = [0u8; FIND_DATA_SIZE];
    let mut out = Vec::new();
    // SAFETY: NUL-terminated pattern and `WIN32_FIND_DATAW`-sized buffer.
    let h = unsafe { FindFirstFileW(search.as_ptr(), data.as_mut_ptr()) };
    if h == INVALID_HANDLE_VALUE {
        return out;
    }
    loop {
        let attrs = u32::from_le_bytes([
            data[FIND_ATTRS_AT],
            data[FIND_ATTRS_AT + 1],
            data[FIND_ATTRS_AT + 2],
            data[FIND_ATTRS_AT + 3],
        ]);
        let name: Vec<u16> = data[FIND_NAME_AT..FIND_NAME_AT + 520]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&c| c != 0)
            .collect();
        let is_dots = name == [u16::from(b'.')] || name == [u16::from(b'.'), u16::from(b'.')];
        if !is_dots && shellops::wildcard_match(pattern, &name) {
            out.push((shellops::join_path(dir, &name), attrs & FILE_ATTRIBUTE_DIRECTORY != 0));
        }
        // SAFETY: valid search handle and buffer.
        if unsafe { FindNextFileW(h, data.as_mut_ptr()) } == 0 {
            break;
        }
    }
    // SAFETY: search handle opened above.
    unsafe { FindClose(h) };
    out
}

fn expand_source(raw: &[u16], files_only: bool) -> Vec<Vec<u16>> {
    if !shellops::has_wildcard(raw) {
        return alloc::vec![shellops::strip_trailing_slash(raw)];
    }
    let (dir, pat) = shellops::split_dir_and_pattern(raw);
    find_entries(&dir, &pat).into_iter().filter(|&(_, dir_flag)| !files_only || !dir_flag).map(|(p, _)| p).collect()
}

fn ensure_dir(path: &[u16]) {
    if path.is_empty() || is_dir(path) {
        return;
    }
    if let Some(parent) = si::parent(path)
        && parent != path
    {
        ensure_dir(&parent);
    }
    let z = nul(path);
    // SAFETY: NUL-terminated path.
    unsafe { CreateDirectoryW(z.as_ptr(), core::ptr::null()) };
}

fn copy_tree(src: &[u16], dst: &[u16], flags: u16) -> Result<(), i32> {
    let Some(attrs) = file_attrs(src) else { return Err(ERROR_FILE_NOT_FOUND) };
    if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
        if shellops::is_subtree(src, dst) {
            return Err(shellops::DE_DESTSUBTREE);
        }
        ensure_dir(dst);
        if flags & shellops::FOF_NORECURSION != 0 {
            return Ok(());
        }
        let star = [u16::from(b'*')];
        for (child, _) in find_entries(src, &star) {
            let child_dst = shellops::join_path(dst, shellops::base_name(&child));
            copy_tree(&child, &child_dst, flags)?;
        }
        return Ok(());
    }
    if let Some(parent) = si::parent(dst) {
        ensure_dir(&parent);
    }
    let target = unique_dest(dst, flags);
    let (s, d) = (nul(src), nul(&target));
    // SAFETY: NUL-terminated paths.
    if unsafe { CopyFileW(s.as_ptr(), d.as_ptr(), 0) } != 0 {
        Ok(())
    } else {
        // SAFETY: plain call.
        Err(unsafe { GetLastError() } as i32)
    }
}

fn delete_tree(path: &[u16], flags: u16) -> Result<(), i32> {
    if shellops::is_root_dir(path) {
        return Err(shellops::DE_ROOTDIR);
    }
    let Some(attrs) = file_attrs(path) else { return Err(ERROR_FILE_NOT_FOUND) };
    let z = nul(path);
    // Clear read-only attribute if needed.
    if attrs & 1 != 0 {
        // SAFETY: NUL-terminated path.
        unsafe { SetFileAttributesW(z.as_ptr(), FILE_ATTRIBUTE_NORMAL) };
    }
    if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
        if flags & shellops::FOF_NORECURSION == 0 {
            let star = [u16::from(b'*')];
            for (child, _) in find_entries(path, &star) {
                delete_tree(&child, flags)?;
            }
        }
        // SAFETY: NUL-terminated directory path.
        if unsafe { RemoveDirectoryW(z.as_ptr()) } != 0 {
            Ok(())
        } else {
            // SAFETY: plain call.
            Err(unsafe { GetLastError() } as i32)
        }
    } else {
        // SAFETY: NUL-terminated file path.
        if unsafe { DeleteFileW(z.as_ptr()) } != 0 {
            Ok(())
        } else {
            // SAFETY: plain call.
            Err(unsafe { GetLastError() } as i32)
        }
    }
}

fn move_path(src: &[u16], dst: &[u16], flags: u16) -> Result<(), i32> {
    if file_attrs(src).is_none() {
        return Err(ERROR_FILE_NOT_FOUND);
    }
    if is_dir(src) && shellops::is_subtree(src, dst) {
        return Err(shellops::DE_DESTSUBTREE);
    }
    let target = unique_dest(dst, flags);
    if si::same_path(src, &target) {
        return Ok(());
    }
    if let Some(parent) = si::parent(&target) {
        ensure_dir(&parent);
    }
    let (s, d) = (nul(src), nul(&target));
    // SAFETY: NUL-terminated paths.
    if unsafe { MoveFileExW(s.as_ptr(), d.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_COPY_ALLOWED) } != 0 {
        Ok(())
    } else {
        // SAFETY: plain call.
        Err(unsafe { GetLastError() } as i32)
    }
}

/// `SHFileOperationW(lpFileOp)`: performs copy, move, delete, or rename on double-NUL-terminated
/// source/destination lists. Returns 0 on success or a Win32 / `DE_*` error code.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SHFileOperationW(op: *mut ShFileOpStructW) -> i32 {
    if op.is_null() {
        return ERROR_INVALID_PARAMETER;
    }
    // SAFETY: caller provides a live `SHFILEOPSTRUCTW`.
    let op = unsafe { &mut *op };
    op.f_any_operations_aborted = 0;
    op.h_name_mappings = core::ptr::null_mut();
    let flags = op.f_flags;
    let files_only = flags & shellops::FOF_FILESONLY != 0;
    // SAFETY: double-NUL-terminated strings per `SHFILEOPSTRUCTW` contract.
    let raw_srcs = unsafe { read_multi_sz(op.p_from) };
    if raw_srcs.is_empty() {
        return shellops::DE_INVALIDFILES;
    }
    let mut srcs = Vec::new();
    for s in &raw_srcs {
        srcs.extend(expand_source(s, files_only));
    }
    if srcs.is_empty() {
        return ERROR_FILE_NOT_FOUND;
    }

    match op.w_func {
        shellops::FO_DELETE => {
            for s in &srcs {
                if let Err(e) = delete_tree(s, flags) {
                    return e;
                }
            }
            0
        }
        shellops::FO_RENAME => {
            // SAFETY: double-NUL-terminated string.
            let dsts = unsafe { read_multi_sz(op.p_to) };
            if let Err(e) = shellops::validate_rename(&srcs, &dsts) {
                return e;
            }
            match move_path(&srcs[0], &shellops::strip_trailing_slash(&dsts[0]), flags) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }
        shellops::FO_COPY | shellops::FO_MOVE => {
            // SAFETY: double-NUL-terminated string.
            let dsts = unsafe { read_multi_sz(op.p_to) };
            if dsts.is_empty() {
                return shellops::DE_INVALIDFILES;
            }
            let multi = flags & shellops::FOF_MULTIDESTFILES != 0;
            if multi && dsts.len() != srcs.len() {
                return shellops::DE_MANYDEST;
            }
            let single_dst_is_dir = !multi && (srcs.len() > 1 || is_dir(&dsts[0]));
            if single_dst_is_dir {
                ensure_dir(&shellops::strip_trailing_slash(&dsts[0]));
            }
            for (i, s) in srcs.iter().enumerate() {
                let d_raw = if multi { &dsts[i] } else { &dsts[0] };
                let dst = shellops::resolve_dest(s, d_raw, single_dst_is_dir);
                let res =
                    if op.w_func == shellops::FO_COPY { copy_tree(s, &dst, flags) } else { move_path(s, &dst, flags) };
                if let Err(e) = res {
                    return e;
                }
            }
            0
        }
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}
