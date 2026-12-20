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

extern "C" fn c_data(_cls: u64, _cmd: u64) -> u64 {
    from_bytes_autoreleased(&[])
}

extern "C" fn c_data_with_bytes(_cls: u64, _cmd: u64, bytes: *const u8, len: usize) -> u64 {
    // SAFETY: `CFDataCreate` copies `len` bytes (accepts NULL when `len == 0`).
    let cf = unsafe { sys::CFDataCreate(core::ptr::null(), bytes, len as CFIndex) };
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
    if path == 0 {
        return 0;
    }
    let p = sys::c_bytes(&string::to_rust_string(path));
    // SAFETY: NUL-terminated path.
    let fd = unsafe { sys::open(p.as_ptr().cast::<c_char>(), sys::O_RDONLY) };
    if fd < 0 {
        return 0;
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
    from_bytes_autoreleased(&out)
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
        m!("length", "Q16@0:8", i_length),
        m!("bytes", "r^v16@0:8", i_bytes),
        m!("subdataWithRange:", "@32@0:8{_NSRange=QQ}16", i_subdata),
        m!("description", "@16@0:8", i_description),
    ],
    class_methods: [
        m!("data", "@16@0:8", c_data),
        m!("dataWithBytes:length:", "@32@0:8r^v16Q24", c_data_with_bytes),
        m!("dataWithData:", "@24@0:8@16", c_data_with_data),
        m!("dataWithContentsOfFile:", "@24@0:8@16", c_data_with_contents_of_file),
    ]
}

extern "C" fn cm_data(_cls: u64, _cmd: u64) -> u64 {
    // SAFETY: creates a mutable CFData.
    let cf = unsafe { sys::CFDataCreateMutable(core::ptr::null(), 0) };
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

extern "C" fn im_append_bytes(this: u64, _cmd: u64, bytes: *const u8, len: usize) {
    if len == 0 {
        return;
    }
    // SAFETY: `this` is a mutable CFData and `bytes` has `len` bytes.
    unsafe { sys::CFDataAppendBytes(this as Ref, bytes, len as CFIndex) };
}

extern "C" fn im_set_length(this: u64, _cmd: u64, len: usize) {
    // SAFETY: `this` is a mutable CFData.
    unsafe { sys::CFDataSetLength(this as Ref, len as CFIndex) };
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
            m!("appendBytes:length:", "v32@0:8r^v16Q24", im_append_bytes),
            m!("setLength:", "v24@0:8Q16", im_set_length),
        ],
        class_methods: [
            m!("data", "@16@0:8", cm_data),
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
