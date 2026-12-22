//! `NSFileManager`, `NSError`, and file-attribute / error-domain constants.

use crate::collections;
use crate::data;
use crate::functions;
use crate::number;
use crate::objc_class::{self, ClassObj, Shared, define_class, m};
use crate::string;
use crate::sys;
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::{c_char, c_void};
use core::sync::atomic::{AtomicU64, Ordering};

// ---- Constant strings exported by Foundation.framework ---------------------

#[repr(C)]
pub struct ConstStr {
    isa: *const u8,
    flags: u32,
    pad: u32,
    ptr: *const u8,
    len: isize,
}

// SAFETY: immutable static constant strings laid out in the CFSTR ABI.
unsafe impl Sync for ConstStr {}

macro_rules! fn_const_str {
    ($sym:ident = $text:literal) => {
        static $sym: ConstStr = ConstStr {
            isa: &raw const sys::__CFConstantStringClassReference,
            flags: 0x07C8,
            pad: 0,
            ptr: concat!($text, "\0").as_ptr(),
            len: $text.len() as isize,
        };
    };
}

fn_const_str!(COCOA_ERR_STR = "NSCocoaErrorDomain");
fn_const_str!(FILE_SIZE_STR = "NSFileSize");
fn_const_str!(FILE_TYPE_STR = "NSFileType");
fn_const_str!(FILE_TYPE_REG_STR = "NSFileTypeRegular");
fn_const_str!(FILE_TYPE_DIR_STR = "NSFileTypeDirectory");
fn_const_str!(FILE_POSIX_PERMS_STR = "NSFilePosixPermissions");

#[unsafe(no_mangle)]
pub static NSCocoaErrorDomain: Shared<*const ConstStr> = Shared(&raw const COCOA_ERR_STR);
#[unsafe(no_mangle)]
pub static NSFileSize: Shared<*const ConstStr> = Shared(&raw const FILE_SIZE_STR);
#[unsafe(no_mangle)]
pub static NSFileType: Shared<*const ConstStr> = Shared(&raw const FILE_TYPE_STR);
#[unsafe(no_mangle)]
pub static NSFileTypeRegular: Shared<*const ConstStr> = Shared(&raw const FILE_TYPE_REG_STR);
#[unsafe(no_mangle)]
pub static NSFileTypeDirectory: Shared<*const ConstStr> = Shared(&raw const FILE_TYPE_DIR_STR);
#[unsafe(no_mangle)]
pub static NSFilePosixPermissions: Shared<*const ConstStr> = Shared(&raw const FILE_POSIX_PERMS_STR);

// ---- NSError ---------------------------------------------------------------

#[repr(C)]
struct ErrorObj {
    isa: *const ClassObj,
    domain: u64,
    code: isize,
    user_info: u64,
}

pub fn make_cocoa_error(code: isize) -> u64 {
    // SAFETY: allocate `NSError` instance (size 32).
    let obj = unsafe { sys::class_createInstance((&raw const error::CLASS.0) as u64, 0) };
    // SAFETY: valid `ErrorObj`.
    unsafe {
        let e = &mut *(obj as *mut ErrorObj);
        e.domain = (&raw const COCOA_ERR_STR) as u64;
        e.code = code;
        e.user_info = 0;
    }
    objc_class::autorelease(obj)
}

fn set_error(out: *mut u64, code: isize) {
    if !out.is_null() {
        // SAFETY: caller passed a valid `NSError **` out pointer.
        unsafe { *out = make_cocoa_error(code) };
    }
}

extern "C" fn ce_error_with(cls: u64, _cmd: u64, domain: u64, code: isize, user_info: u64) -> u64 {
    // SAFETY: allocate `NSError` instance (size 32).
    let obj = unsafe { sys::class_createInstance(cls, 0) };
    // SAFETY: valid `ErrorObj`.
    unsafe {
        let e = &mut *(obj as *mut ErrorObj);
        e.domain = objc_class::retain(domain);
        e.code = code;
        e.user_info = objc_class::retain(user_info);
    }
    objc_class::autorelease(obj)
}

extern "C" fn ie_domain(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `ErrorObj`.
    unsafe { (*(this as *const ErrorObj)).domain }
}

extern "C" fn ie_code(this: u64, _cmd: u64) -> isize {
    // SAFETY: valid `ErrorObj`.
    unsafe { (*(this as *const ErrorObj)).code }
}

extern "C" fn ie_user_info(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `ErrorObj`.
    unsafe { (*(this as *const ErrorObj)).user_info }
}

extern "C" fn ie_description(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `ErrorObj`.
    let (dom, code) = unsafe {
        let e = &*(this as *const ErrorObj);
        (e.domain, e.code)
    };
    let ds = if dom != 0 { string::to_rust_string(dom) } else { String::from("UnknownDomain") };
    let msg = alloc::format!("Error Domain={ds} Code={code}");
    string::from_rust_str(&msg)
}

extern "C" fn ie_dealloc(this: u64, _cmd: u64) {
    // SAFETY: valid `ErrorObj`.
    unsafe {
        let e = &*(this as *const ErrorObj);
        objc_class::release(e.domain);
        objc_class::release(e.user_info);
        sys::object_dispose(this);
    }
}

pub mod error {
    use super::*;
    define_class! {
        name: "NSError",
        class_sym: "OBJC_CLASS_$_NSError",
        meta_sym: "OBJC_METACLASS_$_NSError",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 32,
        instance_methods: [
            m!("domain", "@16@0:8", ie_domain),
            m!("code", "q16@0:8", ie_code),
            m!("userInfo", "@16@0:8", ie_user_info),
            m!("description", "@16@0:8", ie_description),
            m!("localizedDescription", "@16@0:8", ie_description),
            m!("dealloc", "v16@0:8", ie_dealloc),
        ],
        class_methods: [
            m!("errorWithDomain:code:userInfo:", "@40@0:8@16q24@32", ce_error_with),
        ]
    }
}

// ---- NSFileManager ---------------------------------------------------------

static DEFAULT_MANAGER: AtomicU64 = AtomicU64::new(0);

extern "C" fn c_default_manager(_cls: u64, _cmd: u64) -> u64 {
    let cur = DEFAULT_MANAGER.load(Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    // SAFETY: allocate singleton `NSFileManager` instance.
    let inst = unsafe { sys::class_createInstance(class_ptr() as u64, 0) };
    match DEFAULT_MANAGER.compare_exchange(0, inst, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => inst,
        Err(existing) => {
            // SAFETY: another thread won the race; dispose extra instance.
            unsafe { sys::object_dispose(inst) };
            existing
        }
    }
}

/// Stat a path (following symlinks): returns `(mode, size)` on success.
pub(crate) fn stat_path(path: &str) -> Option<(u16, u64)> {
    if path.is_empty() {
        return None;
    }
    let p = sys::c_bytes(path);
    let mut st = [0u8; 144];
    // SAFETY: NUL-terminated path and 144-byte `struct stat64` buffer.
    if unsafe { sys::stat(p.as_ptr().cast::<c_char>(), st.as_mut_ptr()) } != 0 {
        return None;
    }
    // Darwin `struct stat64`: st_mode at offset 4 (u16), st_size at offset 96 (i64).
    let mode = u16::from_le_bytes([st[4], st[5]]);
    let size = u64::from_le_bytes(st[96..104].try_into().unwrap_or([0; 8]));
    Some((mode, size))
}

extern "C" fn i_cwd(_this: u64, _cmd: u64) -> u64 {
    string::from_rust_str(&sys::cwd())
}

extern "C" fn i_home_url(_this: u64, _cmd: u64) -> u64 {
    let u = number::file_url_owned(&functions::home_dir_string(), true);
    objc_class::autorelease(u)
}

extern "C" fn i_tmp_url(_this: u64, _cmd: u64) -> u64 {
    let u = number::file_url_owned(&functions::temp_dir_string(), true);
    objc_class::autorelease(u)
}

extern "C" fn i_urls_for_dir(_this: u64, _cmd: u64, dir: usize, domains: usize) -> u64 {
    let home = functions::home_dir_string();
    let paths = poly_foundation::search_path::search_paths(dir, domains, true, &home);
    let urls: Vec<u64> = paths.iter().map(|p| number::file_url_owned(p, true)).collect();
    let arr = collections::array_from_slice(&urls);
    for u in urls {
        objc_class::release(u);
    }
    arr
}

extern "C" fn i_file_exists(_this: u64, _cmd: u64, path: u64) -> i8 {
    if path == 0 {
        return 0;
    }
    let s = string::to_rust_string(path);
    i8::from(stat_path(&s).is_some())
}

extern "C" fn i_file_exists_is_dir(_this: u64, _cmd: u64, path: u64, is_dir: *mut i8) -> i8 {
    if path == 0 {
        return 0;
    }
    let s = string::to_rust_string(path);
    match stat_path(&s) {
        Some((mode, _)) => {
            if !is_dir.is_null() {
                // SAFETY: caller passed a valid `BOOL *`.
                unsafe { *is_dir = i8::from(mode & sys::S_IFMT == sys::S_IFDIR) };
            }
            1
        }
        None => 0,
    }
}

extern "C" fn i_is_writable(_this: u64, _cmd: u64, path: u64) -> i8 {
    if path == 0 {
        return 0;
    }
    let s = string::to_rust_string(path);
    match stat_path(&s) {
        Some((mode, _)) => i8::from(mode & 0o222 != 0),
        None => 0,
    }
}

fn posix_perms_from_attrs(attrs: u64) -> Option<u16> {
    if attrs == 0 {
        return None;
    }
    let val = objc_class::send1(attrs, objc_class::sel(b"objectForKey:\0"), (&raw const FILE_POSIX_PERMS_STR) as u64);
    if val == 0 {
        return None;
    }
    let mode = objc_class::send0(val, objc_class::sel(b"intValue\0")) as i32;
    Some((mode & 0o7777) as u16)
}

extern "C" fn i_create_dir(_this: u64, _cmd: u64, path: u64, intermediates: i8, attrs: u64, err_out: *mut u64) -> i8 {
    if path == 0 {
        set_error(err_out, poly_foundation::file_error::NS_FILE_NO_SUCH_FILE_ERROR);
        return 0;
    }
    let raw = string::to_rust_string(path);
    if raw.is_empty() {
        set_error(err_out, poly_foundation::file_error::NS_FILE_NO_SUCH_FILE_ERROR);
        return 0;
    }
    let req_mode = posix_perms_from_attrs(attrs);
    let mode = req_mode.unwrap_or(0o755);

    if intermediates == 0 {
        let p = sys::c_bytes(&raw);
        // SAFETY: NUL-terminated path.
        if unsafe { sys::mkdir(p.as_ptr().cast::<c_char>(), mode) } == 0 {
            if let Some(exact) = req_mode {
                // SAFETY: apply exact permissions bypassing umask.
                unsafe { sys::chmod(p.as_ptr().cast::<c_char>(), exact) };
            }
            return 1;
        }
        let code = poly_foundation::file_error::errno_to_cocoa_create_dir(sys::current_errno());
        set_error(err_out, code);
        return 0;
    }

    // `withIntermediateDirectories:YES`
    if let Some((m, _)) = stat_path(&raw) {
        if m & sys::S_IFMT == sys::S_IFDIR {
            return 1;
        }
        set_error(err_out, poly_foundation::file_error::NS_FILE_WRITE_FILE_EXISTS_ERROR);
        return 0;
    }
    let chain = poly_foundation::file_error::intermediate_dirs(&raw);
    for (idx, step) in chain.iter().enumerate() {
        let is_last = idx + 1 == chain.len();
        if let Some((m, _)) = stat_path(step) {
            if m & sys::S_IFMT == sys::S_IFDIR {
                continue;
            }
            set_error(err_out, poly_foundation::file_error::NS_FILE_WRITE_FILE_EXISTS_ERROR);
            return 0;
        }
        let p = sys::c_bytes(step);
        let step_mode = if is_last { mode } else { 0o755 };
        // SAFETY: NUL-terminated path.
        if unsafe { sys::mkdir(p.as_ptr().cast::<c_char>(), step_mode) } != 0 {
            let e = sys::current_errno();
            // Ignore race if directory appeared concurrently.
            if let Some((m, _)) = stat_path(step)
                && m & sys::S_IFMT == sys::S_IFDIR
            {
                continue;
            }
            set_error(err_out, poly_foundation::file_error::errno_to_cocoa_create_dir(e));
            return 0;
        }
        if is_last && let Some(exact) = req_mode {
            // SAFETY: apply exact permissions bypassing umask.
            unsafe { sys::chmod(p.as_ptr().cast::<c_char>(), exact) };
        }
    }
    1
}

extern "C" fn i_create_file(_this: u64, _cmd: u64, path: u64, contents: u64, attrs: u64) -> i8 {
    if path == 0 {
        return 0;
    }
    let raw = string::to_rust_string(path);
    let p = sys::c_bytes(&raw);
    let mode = posix_perms_from_attrs(attrs).unwrap_or(0o644);
    // SAFETY: NUL-terminated path; variadic `mode` passed as `u32`.
    let fd =
        unsafe { sys::open(p.as_ptr().cast::<c_char>(), sys::O_WRONLY | sys::O_CREAT | sys::O_TRUNC, u32::from(mode)) };
    if fd < 0 {
        return 0;
    }
    if contents != 0 {
        let bytes = data::as_slice(contents);
        let mut off = 0usize;
        while off < bytes.len() {
            // SAFETY: valid slice write.
            let n = unsafe { sys::write(fd, bytes[off..].as_ptr().cast::<c_void>(), bytes.len() - off) };
            if n <= 0 {
                // SAFETY: close descriptor before returning failure.
                unsafe { sys::close(fd) };
                return 0;
            }
            off += n as usize;
        }
    }
    // SAFETY: our descriptor.
    unsafe { sys::close(fd) };
    if let Some(exact) = posix_perms_from_attrs(attrs) {
        // SAFETY: apply explicit permissions.
        unsafe { sys::chmod(p.as_ptr().cast::<c_char>(), exact) };
    }
    1
}

extern "C" fn i_attributes(_this: u64, _cmd: u64, path: u64, err_out: *mut u64) -> u64 {
    if path == 0 {
        set_error(err_out, poly_foundation::file_error::NS_FILE_NO_SUCH_FILE_ERROR);
        return 0;
    }
    let s = string::to_rust_string(path);
    let Some((mode, size)) = stat_path(&s) else {
        set_error(err_out, poly_foundation::file_error::NS_FILE_NO_SUCH_FILE_ERROR);
        return 0;
    };
    let size_num = number::number_with_u64_owned(size);
    let perms_num = number::number_with_i64_owned(i64::from(mode & 0o7777));
    let ftype = if mode & sys::S_IFMT == sys::S_IFDIR {
        (&raw const FILE_TYPE_DIR_STR) as u64
    } else {
        (&raw const FILE_TYPE_REG_STR) as u64
    };
    let dict = collections::dict_from_pairs(&[
        ((&raw const FILE_SIZE_STR) as u64, size_num),
        ((&raw const FILE_TYPE_STR) as u64, ftype),
        ((&raw const FILE_POSIX_PERMS_STR) as u64, perms_num),
    ]);
    objc_class::release(size_num);
    objc_class::release(perms_num);
    dict
}

extern "C" fn i_contents_of_dir(_this: u64, _cmd: u64, path: u64, err_out: *mut u64) -> u64 {
    if path == 0 {
        set_error(err_out, poly_foundation::file_error::NS_FILE_NO_SUCH_FILE_ERROR);
        return 0;
    }
    let p = sys::c_bytes(&string::to_rust_string(path));
    // SAFETY: NUL-terminated path.
    let fd = unsafe { sys::open(p.as_ptr().cast::<c_char>(), sys::O_RDONLY | sys::O_DIRECTORY) };
    if fd < 0 {
        set_error(err_out, poly_foundation::file_error::NS_FILE_NO_SUCH_FILE_ERROR);
        return 0;
    }
    let mut names: Vec<String> = Vec::new();
    let mut buf = alloc::vec![0u8; 8192];
    let mut base = 0u64;
    while let Ok((n, _)) = sys::bsd4(344, fd as u64, buf.as_mut_ptr() as u64, buf.len() as u64, (&raw mut base) as u64)
    {
        if n == 0 {
            break;
        }
        let mut at = 0usize;
        while at + 21 <= n as usize {
            let reclen = usize::from(u16::from_le_bytes([buf[at + 16], buf[at + 17]]));
            let namlen = usize::from(u16::from_le_bytes([buf[at + 18], buf[at + 19]]));
            if reclen == 0 {
                break;
            }
            let raw_name = &buf[at + 21..(at + 21 + namlen).min(buf.len())];
            if raw_name != b"." && raw_name != b".." {
                names.push(String::from_utf8_lossy(raw_name).into_owned());
            }
            at += reclen;
        }
    }
    // SAFETY: our descriptor.
    unsafe { sys::close(fd) };
    let objs: Vec<u64> = names.iter().map(|n| string::from_rust_str_owned(n)).collect();
    let arr = collections::array_from_slice(&objs);
    for o in objs {
        objc_class::release(o);
    }
    arr
}

extern "C" fn i_copy_item(_this: u64, _cmd: u64, src: u64, dst: u64, err_out: *mut u64) -> i8 {
    if src == 0 || dst == 0 {
        set_error(err_out, poly_foundation::file_error::NS_FILE_NO_SUCH_FILE_ERROR);
        return 0;
    }
    let s_path = string::to_rust_string(src);
    let d_path = string::to_rust_string(dst);
    if stat_path(&d_path).is_some() {
        set_error(err_out, poly_foundation::file_error::NS_FILE_WRITE_FILE_EXISTS_ERROR);
        return 0;
    }
    let bytes_obj = objc_class::send1(data::class_ptr() as u64, objc_class::sel(b"dataWithContentsOfFile:\0"), src);
    if bytes_obj == 0 {
        set_error(err_out, poly_foundation::file_error::NS_FILE_NO_SUCH_FILE_ERROR);
        return 0;
    }
    let ok = i_create_file(_this, _cmd, dst, bytes_obj, 0);
    if ok == 0 {
        set_error(err_out, poly_foundation::file_error::NS_FILE_WRITE_UNKNOWN_ERROR);
    }
    let _ = s_path;
    ok
}

extern "C" fn i_remove_item(_this: u64, _cmd: u64, path: u64, err_out: *mut u64) -> i8 {
    if path == 0 {
        set_error(err_out, poly_foundation::file_error::NS_FILE_NO_SUCH_FILE_ERROR);
        return 0;
    }
    let raw = string::to_rust_string(path);
    let p = sys::c_bytes(&raw);
    // Try `unlink` first (files and symlinks), then `rmdir` (directories).
    // SAFETY: NUL-terminated path.
    if unsafe { sys::unlink(p.as_ptr().cast::<c_char>()) } == 0 {
        return 1;
    }
    // SAFETY: NUL-terminated path.
    if unsafe { sys::rmdir(p.as_ptr().cast::<c_char>()) } == 0 {
        return 1;
    }
    let code = poly_foundation::file_error::errno_to_cocoa_remove(sys::current_errno());
    set_error(err_out, code);
    0
}

extern "C" fn i_create_symlink(_this: u64, _cmd: u64, path: u64, dest: u64, err_out: *mut u64) -> i8 {
    if path == 0 || dest == 0 {
        set_error(err_out, poly_foundation::file_error::NS_FILE_NO_SUCH_FILE_ERROR);
        return 0;
    }
    let lp = sys::c_bytes(&string::to_rust_string(path));
    let tp = sys::c_bytes(&string::to_rust_string(dest));
    // SAFETY: NUL-terminated paths.
    if unsafe { sys::symlink(tp.as_ptr().cast::<c_char>(), lp.as_ptr().cast::<c_char>()) } == 0 {
        return 1;
    }
    set_error(err_out, poly_foundation::file_error::errno_to_cocoa_create_dir(sys::current_errno()));
    0
}

define_class! {
    name: "NSFileManager",
    class_sym: "OBJC_CLASS_$_NSFileManager",
    meta_sym: "OBJC_METACLASS_$_NSFileManager",
    class_ident: CLASS,
    meta_ident: META,
    super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
    super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
    instance_size: 8,
    instance_methods: [
        m!("currentDirectoryPath", "@16@0:8", i_cwd),
        m!("homeDirectoryForCurrentUser", "@16@0:8", i_home_url),
        m!("temporaryDirectory", "@16@0:8", i_tmp_url),
        m!("URLsForDirectory:inDomains:", "@32@0:8Q16Q24", i_urls_for_dir),
        m!("fileExistsAtPath:", "c24@0:8@16", i_file_exists),
        m!("fileExistsAtPath:isDirectory:", "c32@0:8@16^c24", i_file_exists_is_dir),
        m!("isWritableFileAtPath:", "c24@0:8@16", i_is_writable),
        m!("createDirectoryAtPath:withIntermediateDirectories:attributes:error:", "c44@0:8@16c24@28^@36", i_create_dir),
        m!("createFileAtPath:contents:attributes:", "c40@0:8@16@24@32", i_create_file),
        m!("attributesOfItemAtPath:error:", "@32@0:8@16^@24", i_attributes),
        m!("contentsOfDirectoryAtPath:error:", "@32@0:8@16^@24", i_contents_of_dir),
        m!("copyItemAtPath:toPath:error:", "c40@0:8@16@24^@32", i_copy_item),
        m!("removeItemAtPath:error:", "c32@0:8@16^@24", i_remove_item),
        m!("createSymbolicLinkAtPath:withDestinationPath:error:", "c40@0:8@16@24^@32", i_create_symlink),
    ],
    class_methods: [
        m!("defaultManager", "@16@0:8", c_default_manager),
    ]
}

pub fn class_ptr() -> *const ClassObj {
    &raw const CLASS.0
}
