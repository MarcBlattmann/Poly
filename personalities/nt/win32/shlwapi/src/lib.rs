//! Our `shlwapi.dll` (ADR 0155, step 9). Chrome's browser delay-loads eight of its functions;
//! without the DLL the delay load fails and the browser ends itself with a breakpoint. The
//! three it calls in a headless run are `PathMatchSpecW`, `QISearch` (ordinal 219) and `IsOS`
//! (ordinal 437); the others are there so that their delay loads bind.
//!
//! The behaviour is Learn's (`shlwapi.h`) and, for `IsOS`, `UrlCanonicalizeW` and
//! `AssocQueryStringW` (what Chrome's setup calls), the sheets under `specs/windows/shlwapi.dll`;
//! the logic is `poly_kernelbase::shlwapi` and `poly_kernelbase::assoc`, host-tested.

#![no_std]
#![allow(clippy::missing_safety_doc)]
// rustc exports every `#[no_mangle]` function by name; `build.rs` exports three again with their
// ordinals, which lld-link keeps (the first specification), noting that the name came twice.
#![allow(linker_messages)]

extern crate alloc;

use alloc::vec::Vec;
use poly_kernelbase::shlwapi as logic;

mod assoc;
mod path;
mod regkey;
mod stream;

poly_win32_rt::process_heap_allocator!();

#[cfg_attr(target_arch = "x86", link(name = "ole32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ole32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CoTaskMemAlloc(bytes: usize) -> *mut u8;
}

/// `S_OK`, `E_NOINTERFACE`, `E_POINTER`, `E_INVALIDARG` (`winerror.h`).
const S_OK: u32 = 0;
const E_NOINTERFACE: u32 = 0x8000_4002;
const E_POINTER: u32 = 0x8000_4003;
const E_INVALIDARG: u32 = 0x8007_0057;

/// The characters of a NUL-terminated string (empty for a null pointer).
///
/// # Safety
/// `p` is null or a NUL-terminated UTF-16 string that lives as long as `'a`.
unsafe fn wide<'a>(p: *const u16) -> &'a [u16] {
    if p.is_null() {
        return &[];
    }
    let mut n = 0;
    // SAFETY: the caller's contract.
    unsafe {
        while *p.add(n) != 0 {
            n += 1;
        }
        core::slice::from_raw_parts(p, n)
    }
}

/// `PathMatchSpecW(pszFile, pszSpec)`: TRUE if the name matches the wildcard specification.
/// A null string matches nothing.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PathMatchSpecW(file: *const u16, spec: *const u16) -> i32 {
    if file.is_null() || spec.is_null() {
        return 0;
    }
    // SAFETY: the caller's strings.
    i32::from(logic::path_match_spec(unsafe { wide(file) }, unsafe { wide(spec) }))
}

/// `PathFindExtensionW(pszPath)`: the address of the `.` of the extension, or of the
/// terminating NUL; NULL for a null path.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PathFindExtensionW(path: *const u16) -> *const u16 {
    if path.is_null() {
        return path;
    }
    // SAFETY: the caller's string; the index is at most its length.
    unsafe { path.add(logic::find_extension(wide(path))) }
}

/// `PathFindFileNameW(pszPath)`: the address where the file name starts (the path itself when
/// it has no separator the name could follow).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PathFindFileNameW(path: *const u16) -> *const u16 {
    if path.is_null() {
        return path;
    }
    // SAFETY: the caller's string; the index is at most its length.
    unsafe { path.add(logic::find_file_name(wide(path))) }
}

/// `PathRemoveExtensionW(pszPath)`: the extension is cut off in place.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PathRemoveExtensionW(path: *mut u16) {
    if path.is_null() {
        return;
    }
    // SAFETY: the caller's writable string; the index is at most its length, where the NUL is.
    unsafe {
        let at = logic::find_extension(wide(path));
        path.add(at).write(0);
    }
}

/// `SHCreateMemStream(pInit, cbInit)` (ordinal 12): returns a COM `IStream` backed by an
/// in-memory byte vector initialized from `[init..init+size]` when `init` is non-null.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SHCreateMemStream(init: *const u8, size: u32) -> *mut u8 {
    let data = if !init.is_null() && size > 0 {
        // SAFETY: caller provides `size` readable bytes at `init`.
        unsafe { core::slice::from_raw_parts(init, size as usize) }.to_vec()
    } else {
        Vec::new()
    };
    stream::create(data, 0)
}

/// `SHStrDupW(psz, ppwsz)`: duplicates a UTF-16 string into a `CoTaskMemAlloc` buffer.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SHStrDupW(src: *const u16, dst: *mut *mut u16) -> u32 {
    if dst.is_null() {
        return E_POINTER;
    }
    // SAFETY: `dst` checked non-null.
    unsafe { dst.write(core::ptr::null_mut()) };
    if src.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `src` is a NUL-terminated UTF-16 string.
    let units = unsafe { wide(src) };
    let bytes = (units.len() + 1).saturating_mul(2);
    // SAFETY: `CoTaskMemAlloc` returns `bytes` writable bytes or null.
    unsafe {
        let p = CoTaskMemAlloc(bytes) as *mut u16;
        if p.is_null() {
            return 0x8007_000E; /* E_OUTOFMEMORY */
        }
        if !units.is_empty() {
            core::ptr::copy_nonoverlapping(units.as_ptr(), p, units.len());
        }
        p.add(units.len()).write(0);
        dst.write(p);
    }
    S_OK
}

/// `UrlCombineW(pszBase, pszRelative, pszCombined, pcchCombined, dwFlags)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn UrlCombineW(
    base: *const u16,
    relative: *const u16,
    out: *mut u16,
    count: *mut u32,
    flags: u32,
) -> u32 {
    if base.is_null() || relative.is_null() || count.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's count and NUL-terminated URLs.
    let capacity = unsafe { count.read() };
    let base_s = alloc::string::String::from_utf16_lossy(unsafe { wide(base) });
    let rel_s = alloc::string::String::from_utf16_lossy(unsafe { wide(relative) });
    let combined = combine_url_str(&base_s, &rel_s);
    let combined_w: Vec<u16> = combined.encode_utf16().collect();
    let canon = logic::url::canonicalize(&combined_w, flags);
    let n = canon.len() as u32;
    if out.is_null() || capacity == 0 || n + 1 > capacity {
        // SAFETY: `count` checked non-null.
        unsafe { count.write(n + 1) };
        return if capacity == 0 || out.is_null() { E_INVALIDARG } else { E_POINTER };
    }
    // SAFETY: `out` holds at least `n + 1` writable units.
    unsafe {
        core::ptr::copy(canon.as_ptr(), out, canon.len());
        out.add(canon.len()).write(0);
        count.write(n);
    }
    S_OK
}

/// Combine a base URL with a relative reference (RFC 3986 subset for `UrlCombineW`).
fn combine_url_str(base: &str, rel: &str) -> alloc::string::String {
    use alloc::string::String;
    if rel.is_empty() {
        return String::from(base);
    }
    // Relative URL has an explicit scheme (`scheme:...`).
    if let Some(colon) = rel.find(':')
        && colon > 0
        && rel.as_bytes()[..colon].iter().all(|&b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.')
        && rel.as_bytes()[0].is_ascii_alphabetic()
    {
        return String::from(rel);
    }
    // Split base into scheme://authority and path.
    let (scheme_part, after_scheme) = match base.find("://") {
        Some(i) => (&base[..i + 3], &base[i + 3..]),
        None => ("", base),
    };
    if rel.starts_with("//") {
        return alloc::format!("{}{rel}", scheme_part.trim_end_matches('/'));
    }
    let (authority, base_path) = match after_scheme.find('/') {
        Some(i) => (&after_scheme[..i], &after_scheme[i..]),
        None => (after_scheme, "/"),
    };
    let merged_path = if rel.starts_with('/') {
        String::from(rel)
    } else if rel.starts_with('?') {
        let p = base_path.split(['?', '#']).next().unwrap_or("/");
        alloc::format!("{p}{rel}")
    } else if rel.starts_with('#') {
        let p = base_path.split('#').next().unwrap_or("/");
        alloc::format!("{p}{rel}")
    } else {
        let p = base_path.split(['?', '#']).next().unwrap_or("/");
        let dir = match p.rfind('/') {
            Some(i) => &p[..=i],
            None => "/",
        };
        alloc::format!("{dir}{rel}")
    };
    // Strip fragment/query before resolving dot-segments in the path portion.
    let (path_only, suffix) = match merged_path.find(['?', '#']) {
        Some(i) => (&merged_path[..i], &merged_path[i..]),
        None => (merged_path.as_str(), ""),
    };
    let mut segs: Vec<&str> = Vec::new();
    let trailing_slash = path_only.ends_with('/');
    for seg in path_only.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segs.pop();
            }
            s => segs.push(s),
        }
    }
    let mut out = String::from(scheme_part);
    out.push_str(authority);
    if segs.is_empty() {
        out.push('/');
    } else {
        for s in segs {
            out.push('/');
            out.push_str(s);
        }
        if trailing_slash {
            out.push('/');
        }
    }
    out.push_str(suffix);
    out
}

/// `IsOS(dwOS)` (ordinal 437).
#[unsafe(no_mangle)]
pub extern "system" fn IsOS(os: u32) -> i32 {
    i32::from(logic::is_os(os))
}

/// `UrlCanonicalizeW(pszUrl, pszCanonicalized, pcchCanonicalized, dwFlags)`: the canonical
/// form is `logic::url::canonicalize`'s; the buffer rules are the sheet's
/// (`UrlCanonicalizeW.yaml`): a null pointer or a capacity of 0 is `E_INVALIDARG` (the count
/// unchanged), too little room is `E_POINTER` with the count needed including the NUL (nothing
/// written), else the text and its NUL are written and the count is its length. The output may
/// be the input buffer: the input is read whole first.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn UrlCanonicalizeW(url: *const u16, out: *mut u16, count: *mut u32, flags: u32) -> u32 {
    if url.is_null() || out.is_null() || count.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: the caller's count.
    let capacity = unsafe { count.read() };
    if capacity == 0 {
        return E_INVALIDARG;
    }
    // SAFETY: the caller's NUL-terminated URL.
    let text = logic::url::canonicalize(unsafe { wide(url) }, flags);
    let n = text.len() as u32;
    if n + 1 > capacity {
        // SAFETY: the caller's count.
        unsafe { count.write(n + 1) };
        return E_POINTER;
    }
    // SAFETY: the caller's buffer holds `capacity` units, at least n + 1.
    unsafe {
        core::ptr::copy(text.as_ptr(), out, text.len());
        out.add(text.len()).write(0);
        count.write(n);
    }
    S_OK
}

/// `QITAB` (`shlwapi.h`): `const IID *piid; DWORD dwOffset;`, 16 bytes on x64.
#[repr(C)]
pub struct QiTab {
    piid: *const [u8; 16],
    offset: u32,
}

/// `QISearch(that, pqit, riid, ppv)` (ordinal 219): the table-driven `QueryInterface`. The
/// interface found is `that + dwOffset`; its `AddRef` (the second method of every COM
/// interface) is called.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn QISearch(
    that: *mut u8,
    table: *const QiTab,
    riid: *const [u8; 16],
    out: *mut *mut u8,
) -> u32 {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's out-pointer.
    unsafe { out.write(core::ptr::null_mut()) };
    if that.is_null() || table.is_null() || riid.is_null() {
        return E_INVALIDARG;
    }
    // The entries up to the one whose piid is NULL (Learn; at most 256 are read).
    let mut entries: Vec<([u8; 16], u32)> = Vec::new();
    // SAFETY: the table ends with an entry whose piid is NULL; each piid points to an IID.
    unsafe {
        let mut i = 0;
        while i < 256 && !(*table.add(i)).piid.is_null() {
            let e = &*table.add(i);
            entries.push((e.piid.read_unaligned(), e.offset));
            i += 1;
        }
    }
    // SAFETY: the caller's IID.
    let Some(offset) = logic::qi_search(&entries, &unsafe { riid.read_unaligned() }) else { return E_NOINTERFACE };
    // SAFETY: `that + offset` is an interface pointer of the caller's object: a pointer to a
    // vtable whose second entry is AddRef.
    unsafe {
        let interface = that.add(offset as usize);
        let vtable = interface.cast::<*const unsafe extern "system" fn(*mut u8) -> u32>().read();
        (*vtable.add(1))(interface);
        out.write(interface);
    }
    S_OK
}

/// The entry point (`DllMain`): nothing to set up.
#[unsafe(no_mangle)]
pub extern "system" fn shlwapi_main(_module: *mut u8, _reason: u32, _reserved: *mut u8) -> i32 {
    1
}

mod apps;
