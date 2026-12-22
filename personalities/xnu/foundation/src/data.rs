//! `NSData` and `NSMutableData` (toll-free bridged to `CFData` / `CFMutableData`).

use crate::exception;
use crate::objc_class::{
    self, ClassObj, cf_copy_self, cf_hash, cf_is_equal, cf_release, cf_retain, cf_retain_count, define_class, m,
};
use crate::string;
use crate::sys::{self, CFIndex, NSRange, Ref};
use alloc::vec::Vec;
use core::ffi::{c_char, c_void};

pub fn from_bytes_autoreleased(bytes: &[u8]) -> u64 {
    let ptr = if bytes.is_empty() { core::ptr::null() } else { bytes.as_ptr() };
    // SAFETY: `ptr` has `bytes.len()` bytes (or null when empty).
    let cf = unsafe { sys::CFDataCreate(core::ptr::null(), ptr, bytes.len() as CFIndex) };
    objc_class::autorelease(cf as u64)
}

pub fn as_slice<'a>(this: u64) -> &'a [u8] {
    if this == 0 {
        return &[];
    }
    // SAFETY: `this` is a valid CFData.
    let len = unsafe { sys::CFDataGetLength(this as Ref).max(0) as usize };
    if len == 0 {
        return &[];
    }
    // SAFETY: non-empty CFData returns a valid byte pointer for `len` bytes.
    let ptr = unsafe { sys::CFDataGetBytePtr(this as Ref) };
    if ptr.is_null() {
        return &[];
    }
    // SAFETY: `ptr` is valid for `len` bytes.
    unsafe { core::slice::from_raw_parts(ptr, len) }
}

fn read_file_bytes(path_obj: u64) -> Option<Vec<u8>> {
    if path_obj == 0 {
        return None;
    }
    let p = sys::c_bytes(&string::to_rust_string(path_obj));
    // SAFETY: NUL-terminated path.
    let fd = unsafe { sys::open(p.as_ptr().cast::<c_char>(), sys::O_RDONLY) };
    if fd < 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        // SAFETY: valid buffer read.
        let n = unsafe { sys::read(fd, buf.as_mut_ptr().cast::<c_void>(), buf.len()) };
        if n <= 0 {
            break;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
    // SAFETY: our descriptor.
    unsafe { sys::close(fd) };
    Some(out)
}

fn write_file_bytes(path_obj: u64, bytes: &[u8]) -> bool {
    if path_obj == 0 {
        return false;
    }
    let p = sys::c_bytes(&string::to_rust_string(path_obj));
    // SAFETY: NUL-terminated path.
    let fd = unsafe { sys::open(p.as_ptr().cast::<c_char>(), sys::O_WRONLY | sys::O_CREAT | sys::O_TRUNC, 0o644u32) };
    if fd < 0 {
        return false;
    }
    let mut off = 0usize;
    let mut ok = true;
    while off < bytes.len() {
        // SAFETY: valid buffer slice within `bytes`.
        let n = unsafe { sys::write(fd, bytes.as_ptr().add(off).cast::<c_void>(), bytes.len() - off) };
        if n <= 0 {
            ok = false;
            break;
        }
        off += n as usize;
    }
    // SAFETY: our descriptor.
    unsafe { sys::close(fd) };
    ok
}

fn url_to_path_obj(url: u64) -> u64 {
    if url == 0 {
        return 0;
    }
    objc_class::send0(url, objc_class::sel(b"path\0"))
}

extern "C" fn c_data(_cls: u64, _cmd: u64) -> u64 {
    from_bytes_autoreleased(&[])
}

extern "C" fn c_data_with_bytes(_cls: u64, _cmd: u64, bytes: *const u8, len: usize) -> u64 {
    // SAFETY: `CFDataCreate` copies `len` bytes (accepts NULL when `len == 0`).
    let cf = unsafe { sys::CFDataCreate(core::ptr::null(), bytes, len as CFIndex) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn c_data_with_bytes_nocopy(_cls: u64, _cmd: u64, bytes: *mut u8, len: usize) -> u64 {
    c_data_with_bytes_nocopy_free(_cls, _cmd, bytes, len, 1)
}

extern "C" fn c_data_with_bytes_nocopy_free(
    _cls: u64,
    _cmd: u64,
    bytes: *mut u8,
    len: usize,
    free_when_done: i8,
) -> u64 {
    // SAFETY: `CFDataCreate` copies `len` bytes before optional free.
    let cf = unsafe { sys::CFDataCreate(core::ptr::null(), bytes, len as CFIndex) };
    if free_when_done != 0 && !bytes.is_null() {
        // SAFETY: caller transferred heap buffer ownership with `freeWhenDone:YES`.
        unsafe { sys::free(bytes.cast::<c_void>()) };
    }
    objc_class::autorelease(cf as u64)
}

extern "C" fn c_data_with_data(_cls: u64, _cmd: u64, other: u64) -> u64 {
    if other == 0 {
        return from_bytes_autoreleased(&[]);
    }
    // SAFETY: `other` is a valid CFData.
    let cf = unsafe { sys::CFDataCreateCopy(core::ptr::null(), other as Ref) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn c_data_with_contents_of_file(_cls: u64, _cmd: u64, path: u64) -> u64 {
    match read_file_bytes(path) {
        Some(out) => from_bytes_autoreleased(&out),
        None => 0,
    }
}

extern "C" fn c_data_with_contents_of_file_opts(_cls: u64, _cmd: u64, path: u64, _opts: u64, err_out: *mut u64) -> u64 {
    match read_file_bytes(path) {
        Some(out) => from_bytes_autoreleased(&out),
        None => {
            if !err_out.is_null() {
                // SAFETY: caller provides writable `NSError**`.
                unsafe { *err_out = 0 };
            }
            0
        }
    }
}

extern "C" fn c_data_with_contents_of_url(_cls: u64, cmd: u64, url: u64) -> u64 {
    c_data_with_contents_of_file(_cls, cmd, url_to_path_obj(url))
}

extern "C" fn c_data_with_contents_of_url_opts(_cls: u64, cmd: u64, url: u64, opts: u64, err_out: *mut u64) -> u64 {
    c_data_with_contents_of_file_opts(_cls, cmd, url_to_path_obj(url), opts, err_out)
}

extern "C" fn i_init(_this: u64, _cmd: u64) -> u64 {
    // SAFETY: returns owned empty CFData.
    unsafe { sys::CFDataCreate(core::ptr::null(), core::ptr::null(), 0) as u64 }
}

extern "C" fn i_init_with_bytes(_this: u64, _cmd: u64, bytes: *const u8, len: usize) -> u64 {
    // SAFETY: `CFDataCreate` copies `len` bytes and returns an owned CFData.
    unsafe { sys::CFDataCreate(core::ptr::null(), bytes, len as CFIndex) as u64 }
}

extern "C" fn i_init_with_bytes_nocopy(_this: u64, _cmd: u64, bytes: *mut u8, len: usize) -> u64 {
    i_init_with_bytes_nocopy_free(_this, _cmd, bytes, len, 1)
}

extern "C" fn i_init_with_bytes_nocopy_free(
    _this: u64,
    _cmd: u64,
    bytes: *mut u8,
    len: usize,
    free_when_done: i8,
) -> u64 {
    // SAFETY: `CFDataCreate` copies `len` bytes before optional free.
    let cf = unsafe { sys::CFDataCreate(core::ptr::null(), bytes, len as CFIndex) };
    if free_when_done != 0 && !bytes.is_null() {
        // SAFETY: caller transferred heap buffer ownership with `freeWhenDone:YES`.
        unsafe { sys::free(bytes.cast::<c_void>()) };
    }
    cf as u64
}

extern "C" fn i_init_with_bytes_nocopy_dealloc(
    _this: u64,
    _cmd: u64,
    bytes: *const u8,
    len: usize,
    _dealloc: u64,
) -> u64 {
    // SAFETY: `CFDataCreate` copies `len` bytes into an owned CFData.
    unsafe { sys::CFDataCreate(core::ptr::null(), bytes, len as CFIndex) as u64 }
}

extern "C" fn i_init_with_data(_this: u64, _cmd: u64, other: u64) -> u64 {
    if other == 0 {
        return i_init(_this, _cmd);
    }
    // SAFETY: `other` is a valid CFData.
    unsafe { sys::CFDataCreateCopy(core::ptr::null(), other as Ref) as u64 }
}

extern "C" fn i_init_with_contents_of_file(_this: u64, _cmd: u64, path: u64) -> u64 {
    match read_file_bytes(path) {
        Some(out) => {
            let ptr = if out.is_empty() { core::ptr::null() } else { out.as_ptr() };
            // SAFETY: returns owned CFData.
            unsafe { sys::CFDataCreate(core::ptr::null(), ptr, out.len() as CFIndex) as u64 }
        }
        None => 0,
    }
}

extern "C" fn i_init_with_contents_of_file_opts(
    _this: u64,
    _cmd: u64,
    path: u64,
    _opts: u64,
    err_out: *mut u64,
) -> u64 {
    let r = i_init_with_contents_of_file(_this, _cmd, path);
    if r == 0 && !err_out.is_null() {
        // SAFETY: caller provides writable `NSError**`.
        unsafe { *err_out = 0 };
    }
    r
}

extern "C" fn i_init_with_contents_of_url(_this: u64, cmd: u64, url: u64) -> u64 {
    i_init_with_contents_of_file(_this, cmd, url_to_path_obj(url))
}

extern "C" fn i_init_with_contents_of_url_opts(_this: u64, cmd: u64, url: u64, opts: u64, err_out: *mut u64) -> u64 {
    i_init_with_contents_of_file_opts(_this, cmd, url_to_path_obj(url), opts, err_out)
}

extern "C" fn i_get_bytes_len(this: u64, _cmd: u64, buf: *mut u8, len: usize) {
    if buf.is_null() || len == 0 {
        return;
    }
    let slice = as_slice(this);
    let n = len.min(slice.len());
    if n > 0 {
        // SAFETY: caller provides writable `buf` of at least `len` bytes.
        unsafe { core::ptr::copy_nonoverlapping(slice.as_ptr(), buf, n) };
    }
}

extern "C" fn i_get_bytes_range(this: u64, _cmd: u64, buf: *mut u8, range: NSRange) {
    if buf.is_null() || range.length == 0 {
        return;
    }
    let slice = as_slice(this);
    let start = range.location.min(slice.len());
    let end = start.saturating_add(range.length).min(slice.len());
    let n = end - start;
    if n > 0 {
        // SAFETY: caller provides writable `buf` of at least `range.length` bytes.
        unsafe { core::ptr::copy_nonoverlapping(slice.as_ptr().add(start), buf, n) };
    }
}

extern "C" fn i_write_to_file(this: u64, _cmd: u64, path: u64, _atomically: i8) -> i8 {
    i8::from(write_file_bytes(path, as_slice(this)))
}

extern "C" fn i_write_to_file_opts(this: u64, _cmd: u64, path: u64, _opts: u64, err_out: *mut u64) -> i8 {
    let ok = write_file_bytes(path, as_slice(this));
    if !ok && !err_out.is_null() {
        // SAFETY: caller provides writable `NSError**`.
        unsafe { *err_out = 0 };
    }
    i8::from(ok)
}

extern "C" fn i_write_to_url(this: u64, cmd: u64, url: u64, atomically: i8) -> i8 {
    i_write_to_file(this, cmd, url_to_path_obj(url), atomically)
}

extern "C" fn i_write_to_url_opts(this: u64, cmd: u64, url: u64, opts: u64, err_out: *mut u64) -> i8 {
    i_write_to_file_opts(this, cmd, url_to_path_obj(url), opts, err_out)
}

extern "C" fn i_length(this: u64, _cmd: u64) -> usize {
    // SAFETY: `this` is a valid CFData.
    unsafe { sys::CFDataGetLength(this as Ref).max(0) as usize }
}

extern "C" fn i_bytes(this: u64, _cmd: u64) -> *const u8 {
    // SAFETY: `this` is a valid CFData; `CFDataGetBytePtr` returns NULL for empty data.
    unsafe { sys::CFDataGetBytePtr(this as Ref) }
}

extern "C" fn i_is_equal_to_data(this: u64, _cmd: u64, other: u64) -> i8 {
    if other == 0 {
        return 0;
    }
    // SAFETY: both are valid CFData objects.
    unsafe { i8::from(sys::CFEqual(this as Ref, other as Ref) != 0) }
}

extern "C" fn i_subdata(this: u64, _cmd: u64, range: NSRange) -> u64 {
    let slice = as_slice(this);
    let Some(end) = range.location.checked_add(range.length) else {
        exception::throw_range("subdataWithRange: range overflow");
    };
    if end > slice.len() {
        exception::throw_range("subdataWithRange: range exceeds data length");
    }
    from_bytes_autoreleased(&slice[range.location..end])
}

extern "C" fn i_description(this: u64, _cmd: u64) -> u64 {
    let desc = poly_foundation::format::format_data_description(as_slice(this));
    string::from_rust_str(&desc)
}

extern "C" fn i_mutable_copy(this: u64, _cmd: u64, _zone: u64) -> u64 {
    // SAFETY: `this` is a valid CFData.
    unsafe { sys::CFDataCreateMutableCopy(core::ptr::null(), 0, this as Ref) as u64 }
}

define_class! {
    name: "NSData",
    class_sym: "OBJC_CLASS_$_NSData",
    meta_sym: "OBJC_METACLASS_$_NSData",
    class_ident: CLASS,
    meta_ident: META,
    super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
    super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
    instance_size: 32,
    instance_methods: [
        m!("retain", "@16@0:8", cf_retain),
        m!("release", "Vv16@0:8", cf_release),
        m!("retainCount", "Q16@0:8", cf_retain_count),
        m!("hash", "Q16@0:8", cf_hash),
        m!("isEqual:", "c24@0:8@16", cf_is_equal),
        m!("isEqualToData:", "c24@0:8@16", i_is_equal_to_data),
        m!("copyWithZone:", "@24@0:8^{_NSZone=}16", cf_copy_self),
        m!("mutableCopyWithZone:", "@24@0:8^{_NSZone=}16", i_mutable_copy),
        m!("init", "@16@0:8", i_init),
        m!("initWithBytes:length:", "@32@0:8r^v16Q24", i_init_with_bytes),
        m!("initWithBytesNoCopy:length:", "@32@0:8^v16Q24", i_init_with_bytes_nocopy),
        m!("initWithBytesNoCopy:length:freeWhenDone:", "@36@0:8^v16Q24c32", i_init_with_bytes_nocopy_free),
        m!("initWithBytesNoCopy:length:deallocator:", "@40@0:8^v16Q24@?32", i_init_with_bytes_nocopy_dealloc),
        m!("initWithData:", "@24@0:8@16", i_init_with_data),
        m!("initWithContentsOfFile:", "@24@0:8@16", i_init_with_contents_of_file),
        m!("initWithContentsOfFile:options:error:", "@40@0:8@16Q24^@32", i_init_with_contents_of_file_opts),
        m!("initWithContentsOfURL:", "@24@0:8@16", i_init_with_contents_of_url),
        m!("initWithContentsOfURL:options:error:", "@40@0:8@16Q24^@32", i_init_with_contents_of_url_opts),
        m!("length", "Q16@0:8", i_length),
        m!("bytes", "r^v16@0:8", i_bytes),
        m!("getBytes:length:", "v32@0:8^v16Q24", i_get_bytes_len),
        m!("getBytes:range:", "v40@0:8^v16{_NSRange=QQ}24", i_get_bytes_range),
        m!("subdataWithRange:", "@32@0:8{_NSRange=QQ}16", i_subdata),
        m!("writeToFile:atomically:", "c28@0:8@16c24", i_write_to_file),
        m!("writeToFile:options:error:", "c40@0:8@16Q24^@32", i_write_to_file_opts),
        m!("writeToURL:atomically:", "c28@0:8@16c24", i_write_to_url),
        m!("writeToURL:options:error:", "c40@0:8@16Q24^@32", i_write_to_url_opts),
        m!("description", "@16@0:8", i_description),
    ],
    class_methods: [
        m!("data", "@16@0:8", c_data),
        m!("dataWithBytes:length:", "@32@0:8r^v16Q24", c_data_with_bytes),
        m!("dataWithBytesNoCopy:length:", "@32@0:8^v16Q24", c_data_with_bytes_nocopy),
        m!("dataWithBytesNoCopy:length:freeWhenDone:", "@36@0:8^v16Q24c32", c_data_with_bytes_nocopy_free),
        m!("dataWithData:", "@24@0:8@16", c_data_with_data),
        m!("dataWithContentsOfFile:", "@24@0:8@16", c_data_with_contents_of_file),
        m!("dataWithContentsOfFile:options:error:", "@40@0:8@16Q24^@32", c_data_with_contents_of_file_opts),
        m!("dataWithContentsOfURL:", "@24@0:8@16", c_data_with_contents_of_url),
        m!("dataWithContentsOfURL:options:error:", "@40@0:8@16Q24^@32", c_data_with_contents_of_url_opts),
    ]
}

extern "C" fn cm_data(_cls: u64, _cmd: u64) -> u64 {
    // SAFETY: creates a mutable CFData.
    let cf = unsafe { sys::CFDataCreateMutable(core::ptr::null(), 0) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn cm_data_with_capacity(_cls: u64, _cmd: u64, cap: usize) -> u64 {
    // SAFETY: creates a mutable CFData.
    let cf = unsafe { sys::CFDataCreateMutable(core::ptr::null(), cap as CFIndex) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn cm_data_with_length(_cls: u64, _cmd: u64, len: usize) -> u64 {
    // SAFETY: creates a zero-filled mutable CFData of `len` bytes.
    let cf = unsafe { sys::CFDataCreateMutable(core::ptr::null(), 0) };
    if !cf.is_null() && len > 0 {
        // SAFETY: `cf` is a valid mutable CFData.
        unsafe { sys::CFDataSetLength(cf, len as CFIndex) };
    }
    objc_class::autorelease(cf as u64)
}

extern "C" fn cm_data_with_bytes(_cls: u64, _cmd: u64, bytes: *const u8, len: usize) -> u64 {
    // SAFETY: creates a mutable CFData populated with `bytes[..len]`.
    let cf = unsafe { sys::CFDataCreateMutable(core::ptr::null(), 0) };
    if !cf.is_null() && !bytes.is_null() && len > 0 {
        // SAFETY: `cf` is a valid mutable CFData and `bytes` has `len` bytes.
        unsafe { sys::CFDataAppendBytes(cf, bytes, len as CFIndex) };
    }
    objc_class::autorelease(cf as u64)
}

extern "C" fn cm_data_with_data(_cls: u64, _cmd: u64, other: u64) -> u64 {
    if other == 0 {
        return cm_data(_cls, _cmd);
    }
    // SAFETY: creates a mutable copy of `other`.
    let cf = unsafe { sys::CFDataCreateMutableCopy(core::ptr::null(), 0, other as Ref) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn im_init(_this: u64, _cmd: u64) -> u64 {
    // SAFETY: returns owned mutable CFData.
    unsafe { sys::CFDataCreateMutable(core::ptr::null(), 0) as u64 }
}

extern "C" fn im_init_with_capacity(_this: u64, _cmd: u64, cap: usize) -> u64 {
    // SAFETY: returns owned mutable CFData.
    unsafe { sys::CFDataCreateMutable(core::ptr::null(), cap as CFIndex) as u64 }
}

extern "C" fn im_init_with_length(_this: u64, _cmd: u64, len: usize) -> u64 {
    // SAFETY: returns owned zero-filled mutable CFData.
    let cf = unsafe { sys::CFDataCreateMutable(core::ptr::null(), 0) };
    if !cf.is_null() && len > 0 {
        // SAFETY: `cf` is a valid mutable CFData.
        unsafe { sys::CFDataSetLength(cf, len as CFIndex) };
    }
    cf as u64
}

extern "C" fn im_init_with_bytes(_this: u64, _cmd: u64, bytes: *const u8, len: usize) -> u64 {
    // SAFETY: returns owned mutable CFData populated with `bytes[..len]`.
    let cf = unsafe { sys::CFDataCreateMutable(core::ptr::null(), 0) };
    if !cf.is_null() && !bytes.is_null() && len > 0 {
        // SAFETY: `cf` is valid and `bytes` has `len` bytes.
        unsafe { sys::CFDataAppendBytes(cf, bytes, len as CFIndex) };
    }
    cf as u64
}

extern "C" fn im_init_with_data(_this: u64, _cmd: u64, other: u64) -> u64 {
    if other == 0 {
        return im_init(_this, _cmd);
    }
    // SAFETY: returns owned mutable copy of `other`.
    unsafe { sys::CFDataCreateMutableCopy(core::ptr::null(), 0, other as Ref) as u64 }
}

extern "C" fn im_mutable_bytes(this: u64, _cmd: u64) -> *mut u8 {
    // SAFETY: `this` is a mutable CFData.
    unsafe { sys::CFDataGetMutableBytePtr(this as Ref) }
}

extern "C" fn im_append_bytes(this: u64, _cmd: u64, bytes: *const u8, len: usize) {
    if len == 0 {
        return;
    }
    // SAFETY: `this` is a mutable CFData and `bytes` has `len` bytes.
    unsafe { sys::CFDataAppendBytes(this as Ref, bytes, len as CFIndex) };
}

extern "C" fn im_append_data(this: u64, _cmd: u64, other: u64) {
    let slice = as_slice(other);
    if !slice.is_empty() {
        // SAFETY: `this` is a mutable CFData and `slice` is valid.
        unsafe { sys::CFDataAppendBytes(this as Ref, slice.as_ptr(), slice.len() as CFIndex) };
    }
}

extern "C" fn im_set_length(this: u64, _cmd: u64, len: usize) {
    // SAFETY: `this` is a mutable CFData.
    unsafe { sys::CFDataSetLength(this as Ref, len as CFIndex) };
}

extern "C" fn im_increase_length(this: u64, _cmd: u64, extra: usize) {
    // SAFETY: `this` is a mutable CFData.
    unsafe { sys::CFDataIncreaseLength(this as Ref, extra as CFIndex) };
}

extern "C" fn im_replace_bytes(this: u64, _cmd: u64, range: NSRange, bytes: *const u8) {
    let r = sys::CFRange { location: range.location as CFIndex, length: range.length as CFIndex };
    // SAFETY: `this` is a mutable CFData; replaces `range.length` bytes in-place.
    unsafe { sys::CFDataReplaceBytes(this as Ref, r, bytes, range.length as CFIndex) };
}

extern "C" fn im_replace_bytes_len(this: u64, _cmd: u64, range: NSRange, bytes: *const u8, len: usize) {
    let r = sys::CFRange { location: range.location as CFIndex, length: range.length as CFIndex };
    // SAFETY: `this` is a mutable CFData and `bytes` has `len` bytes.
    unsafe { sys::CFDataReplaceBytes(this as Ref, r, bytes, len as CFIndex) };
}

extern "C" fn im_reset_bytes(this: u64, _cmd: u64, range: NSRange) {
    if range.length == 0 {
        return;
    }
    let zeros = alloc::vec![0u8; range.length];
    let r = sys::CFRange { location: range.location as CFIndex, length: range.length as CFIndex };
    // SAFETY: `this` is a mutable CFData and `zeros` has `range.length` bytes.
    unsafe { sys::CFDataReplaceBytes(this as Ref, r, zeros.as_ptr(), zeros.len() as CFIndex) };
}

extern "C" fn im_set_data(this: u64, _cmd: u64, other: u64) {
    let cur = i_length(this, _cmd);
    let slice = as_slice(other);
    let r = sys::CFRange { location: 0, length: cur as CFIndex };
    let ptr = if slice.is_empty() { core::ptr::null() } else { slice.as_ptr() };
    // SAFETY: `this` is a mutable CFData and `slice` is valid.
    unsafe { sys::CFDataReplaceBytes(this as Ref, r, ptr, slice.len() as CFIndex) };
}

extern "C" fn im_copy_immutable(this: u64, _cmd: u64, _zone: u64) -> u64 {
    // SAFETY: `this` is a valid CFData.
    unsafe { sys::CFDataCreateCopy(core::ptr::null(), this as Ref) as u64 }
}

pub mod mutable {
    use super::*;
    define_class! {
        name: "NSMutableData",
        class_sym: "OBJC_CLASS_$_NSMutableData",
        meta_sym: "OBJC_METACLASS_$_NSMutableData",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const super::CLASS.0,
        super_meta: &raw const super::META.0,
        instance_size: 32,
        instance_methods: [
            m!("copyWithZone:", "@24@0:8^{_NSZone=}16", im_copy_immutable),
            m!("init", "@16@0:8", im_init),
            m!("initWithCapacity:", "@24@0:8Q16", im_init_with_capacity),
            m!("initWithLength:", "@24@0:8Q16", im_init_with_length),
            m!("initWithBytes:length:", "@32@0:8r^v16Q24", im_init_with_bytes),
            m!("initWithData:", "@24@0:8@16", im_init_with_data),
            m!("mutableBytes", "^v16@0:8", im_mutable_bytes),
            m!("appendBytes:length:", "v32@0:8r^v16Q24", im_append_bytes),
            m!("appendData:", "v24@0:8@16", im_append_data),
            m!("setLength:", "v24@0:8Q16", im_set_length),
            m!("increaseLengthBy:", "v24@0:8Q16", im_increase_length),
            m!("replaceBytesInRange:withBytes:", "v40@0:8{_NSRange=QQ}16r^v32", im_replace_bytes),
            m!("replaceBytesInRange:withBytes:length:", "v48@0:8{_NSRange=QQ}16r^v32Q40", im_replace_bytes_len),
            m!("resetBytesInRange:", "v32@0:8{_NSRange=QQ}16", im_reset_bytes),
            m!("setData:", "v24@0:8@16", im_set_data),
        ],
        class_methods: [
            m!("data", "@16@0:8", cm_data),
            m!("dataWithCapacity:", "@24@0:8Q16", cm_data_with_capacity),
            m!("dataWithLength:", "@24@0:8Q16", cm_data_with_length),
            m!("dataWithBytes:length:", "@32@0:8r^v16Q24", cm_data_with_bytes),
            m!("dataWithData:", "@24@0:8@16", cm_data_with_data),
        ]
    }
}

pub fn class_ptr() -> *const ClassObj {
    &raw const CLASS.0
}

pub fn mutable_class_ptr() -> *const ClassObj {
    &raw const mutable::CLASS.0
}
