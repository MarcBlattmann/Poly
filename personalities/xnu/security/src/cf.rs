//! CoreFoundation bridge and CF-compatible object header for Security.framework.
//!
//! Only imports symbols that exist in
//! `personalities/xnu/corefoundation/exports/CoreFoundation.txt`.
//! Every object allocated here starts with the exact 32-byte header from
//! `personalities/xnu/corefoundation/src/base.rs`:
//! `+0 isa`, `+8 info` (low 16 bits = CFTypeID), `+16 rc`, `+24 alloc`.

use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::{c_char, c_void};
use core::sync::atomic::AtomicU64;

pub type Ref = *const c_void;
pub type CFIndex = isize;
pub type CFTypeID = usize;
pub type Boolean = u8;

/// `kCFStringEncodingUTF8`.
pub const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
/// `kCFNumberSInt64Type`.
pub const K_CF_NUMBER_SINT64_TYPE: CFIndex = 4;

/// CoreFoundation object type IDs for Security.framework objects (110..=129).
pub mod id {
    pub const CERTIFICATE: usize = 110;
    pub const KEY: usize = 111;
    pub const POLICY: usize = 112;
    pub const TRUST: usize = 113;
    pub const IDENTITY: usize = 114;
    pub const ACCESS_CONTROL: usize = 115;
    pub const ACCESS: usize = 116;
    pub const ACL: usize = 117;
    pub const KEYCHAIN: usize = 118;
    pub const KEYCHAIN_ITEM: usize = 119;
    pub const CODE: usize = 120;
    pub const STATIC_CODE: usize = 121;
    pub const REQUIREMENT: usize = 122;
    pub const TASK: usize = 123;
}

/// Class record matching CoreFoundation's `base::Class`.
#[repr(C)]
pub struct Class {
    pub objc: [usize; 10],
    pub type_id: usize,
}

impl Class {
    pub const fn new(type_id: usize) -> Self {
        Self { objc: [0; 10], type_id }
    }
}

// SAFETY: Class records are immutable statics.
unsafe impl Sync for Class {}

/// 32-byte object header matching CoreFoundation's `base::Header`.
#[repr(C)]
pub struct CfObjHeader {
    pub isa: *const Class,
    pub info: u64,
    pub rc: AtomicU64,
    pub alloc: Ref,
}

impl CfObjHeader {
    pub const fn new(class: &'static Class, type_id: usize) -> Self {
        Self { isa: class, info: type_id as u64, rc: AtomicU64::new(1), alloc: core::ptr::null() }
    }
}

// SAFETY: Pointee is an immutable static class record; `alloc` is null.
unsafe impl Sync for CfObjHeader {}

/// A `CFSTR` constant matching CoreFoundation's `string::ConstStr`.
#[repr(C)]
pub struct ConstStr {
    pub isa: *const c_void,
    pub flags: u32,
    pub pad: u32,
    pub ptr: *const u8,
    pub len: isize,
}

// SAFETY: Constant CFStrings are immutable statics.
unsafe impl Sync for ConstStr {}

/// A raw pointer wrapper that may live in an exported static.
#[repr(transparent)]
pub struct Shared<T>(pub *const T);

// SAFETY: Pointees are immutable static `ConstStr` structs.
unsafe impl<T> Sync for Shared<T> {}

pub const CONST_8BIT: u32 = 0x07C8;

macro_rules! sec_cfstr {
    ($text:expr) => {
        $crate::cf::ConstStr {
            // SAFETY: `__CFConstantStringClassReference` is exported by CoreFoundation.
            isa: (&raw const $crate::cf::__CFConstantStringClassReference).cast::<core::ffi::c_void>(),
            flags: $crate::cf::CONST_8BIT,
            pad: 0,
            ptr: concat!($text, "\0").as_ptr(),
            len: $text.len() as isize,
        }
    };
}
pub(crate) use sec_cfstr;

macro_rules! classes {
    ($($name:ident = $id:expr;)*) => {
        $(pub static $name: Class = Class::new($id);)*
    };
}

classes! {
    CERT_CLASS = id::CERTIFICATE;
    KEY_CLASS = id::KEY;
    POLICY_CLASS = id::POLICY;
    TRUST_CLASS = id::TRUST;
    IDENTITY_CLASS = id::IDENTITY;
    ACCESS_CONTROL_CLASS = id::ACCESS_CONTROL;
    ACCESS_CLASS = id::ACCESS;
    ACL_CLASS = id::ACL;
    KEYCHAIN_CLASS = id::KEYCHAIN;
    KEYCHAIN_ITEM_CLASS = id::KEYCHAIN_ITEM;
    CODE_CLASS = id::CODE;
    STATIC_CODE_CLASS = id::STATIC_CODE;
    REQUIREMENT_CLASS = id::REQUIREMENT;
    TASK_CLASS = id::TASK;
}

unsafe extern "C" {
    pub static __CFConstantStringClassReference: u8;
    pub static kCFBooleanTrue: Ref;
    pub static kCFBooleanFalse: Ref;
    pub static kCFTypeArrayCallBacks: c_void;
    pub static kCFTypeDictionaryKeyCallBacks: c_void;
    pub static kCFTypeDictionaryValueCallBacks: c_void;
    pub static kCFErrorDomainOSStatus: Ref;

    pub fn CFRelease(cf: Ref);
    pub fn CFGetTypeID(cf: Ref) -> CFTypeID;
    pub fn CFBooleanGetValue(boolean: Ref) -> Boolean;
    pub fn CFBooleanGetTypeID() -> CFTypeID;
    pub fn CFErrorCreate(allocator: Ref, domain: Ref, code: CFIndex, user_info: Ref) -> Ref;

    pub fn CFDataCreate(allocator: Ref, bytes: *const u8, length: CFIndex) -> Ref;
    pub fn CFDataGetBytePtr(data: Ref) -> *const u8;
    pub fn CFDataGetLength(data: Ref) -> CFIndex;
    pub fn CFDataGetTypeID() -> CFTypeID;

    pub fn CFStringCreateWithBytes(
        allocator: Ref,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: u32,
        is_external_representation: Boolean,
    ) -> Ref;
    pub fn CFStringGetLength(s: Ref) -> CFIndex;
    pub fn CFStringGetCString(s: Ref, buffer: *mut c_char, buffer_size: CFIndex, encoding: u32) -> Boolean;
    pub fn CFStringGetTypeID() -> CFTypeID;

    pub fn CFNumberCreate(allocator: Ref, the_type: CFIndex, value_ptr: *const c_void) -> Ref;
    pub fn CFNumberGetValue(number: Ref, the_type: CFIndex, value_ptr: *mut c_void) -> Boolean;
    pub fn CFNumberGetTypeID() -> CFTypeID;

    pub fn CFArrayCreate(allocator: Ref, values: *const Ref, num_values: CFIndex, call_backs: *const c_void) -> Ref;
    pub fn CFArrayCreateMutable(allocator: Ref, capacity: CFIndex, call_backs: *const c_void) -> Ref;
    pub fn CFArrayAppendValue(array: Ref, value: Ref);
    pub fn CFArrayGetCount(array: Ref) -> CFIndex;
    pub fn CFArrayGetValueAtIndex(array: Ref, idx: CFIndex) -> Ref;
    pub fn CFArrayGetTypeID() -> CFTypeID;

    pub fn CFDictionaryCreateMutable(
        allocator: Ref,
        capacity: CFIndex,
        key_call_backs: *const c_void,
        value_call_backs: *const c_void,
    ) -> Ref;
    pub fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
    pub fn CFDictionarySetValue(dict: Ref, key: Ref, value: Ref);
    pub fn CFDictionaryGetTypeID() -> CFTypeID;

    pub fn CFURLCopyFileSystemPath(url: Ref, path_style: CFIndex) -> Ref;
    pub fn CFURLGetTypeID() -> CFTypeID;
}

/// Check the low 16 bits of a CF object's header `info` field for `expected_id`.
pub fn has_type(cf: Ref, expected_id: CFTypeID) -> bool {
    if cf.is_null() {
        return false;
    }
    // SAFETY: Caller passes a valid CF object reference.
    unsafe { CFGetTypeID(cf) == expected_id }
}

/// Allocate a boxed CF-compatible object on the heap and return its raw pointer.
pub fn box_obj<T>(val: T) -> Ref {
    alloc::boxed::Box::into_raw(alloc::boxed::Box::new(val)).cast::<c_void>()
}

/// Create an immutable `CFString` from a Rust `&str`.
pub fn cfstring(s: &str) -> Ref {
    // SAFETY: Valid UTF-8 byte slice and length.
    unsafe { CFStringCreateWithBytes(core::ptr::null(), s.as_ptr(), s.len() as CFIndex, K_CF_STRING_ENCODING_UTF8, 0) }
}

/// Read a `CFString` into an owned Rust `String`.
pub fn read_cfstring(cf: Ref) -> Option<String> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: `CFStringGetTypeID` and `CFStringGetLength` take no pointers or a valid CFRef.
    unsafe {
        if CFGetTypeID(cf) != CFStringGetTypeID() {
            return None;
        }
        let len = CFStringGetLength(cf);
        if len < 0 {
            return None;
        }
        let cap = (len as usize).saturating_mul(4).saturating_add(1);
        let mut buf = alloc::vec![0u8; cap];
        if CFStringGetCString(cf, buf.as_mut_ptr().cast::<c_char>(), cap as CFIndex, K_CF_STRING_ENCODING_UTF8) == 0 {
            return None;
        }
        let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        buf.truncate(nul);
        String::from_utf8(buf).ok()
    }
}

/// Create an immutable `CFData` from a byte slice.
pub fn cfdata(bytes: &[u8]) -> Ref {
    // SAFETY: Valid byte slice pointer and length.
    unsafe { CFDataCreate(core::ptr::null(), bytes.as_ptr(), bytes.len() as CFIndex) }
}

/// Read a `CFData` into an owned `Vec<u8>`.
pub fn read_cfdata(cf: Ref) -> Option<Vec<u8>> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: Caller passes a valid CFRef; checked to be CFData.
    unsafe {
        if CFGetTypeID(cf) != CFDataGetTypeID() {
            return None;
        }
        let ptr = CFDataGetBytePtr(cf);
        let len = CFDataGetLength(cf);
        if ptr.is_null() || len <= 0 {
            return Some(Vec::new());
        }
        Some(core::slice::from_raw_parts(ptr, len as usize).to_vec())
    }
}

/// Read a `CFBoolean` value.
pub fn read_cfbool(cf: Ref) -> Option<bool> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: Checked to be CFBoolean.
    unsafe {
        if CFGetTypeID(cf) != CFBooleanGetTypeID() {
            return None;
        }
        Some(CFBooleanGetValue(cf) != 0)
    }
}

/// Create a `CFNumber` from an `i64`.
pub fn cfnumber_i64(val: i64) -> Ref {
    // SAFETY: `val` lives on stack for the duration of `CFNumberCreate`.
    unsafe { CFNumberCreate(core::ptr::null(), K_CF_NUMBER_SINT64_TYPE, (&raw const val).cast::<c_void>()) }
}

/// Read a `CFNumber` as an `i64`.
pub fn read_cfnumber_i64(cf: Ref) -> Option<i64> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: Checked to be CFNumber; `out` is valid stack storage.
    unsafe {
        if CFGetTypeID(cf) != CFNumberGetTypeID() {
            return None;
        }
        let mut out: i64 = 0;
        if CFNumberGetValue(cf, K_CF_NUMBER_SINT64_TYPE, (&raw mut out).cast::<c_void>()) == 0 {
            return None;
        }
        Some(out)
    }
}

/// Create an empty mutable `CFDictionary` with standard CF type callbacks.
pub fn cfdict_mutable() -> Ref {
    // SAFETY: Uses CoreFoundation's exported callback tables.
    unsafe {
        CFDictionaryCreateMutable(
            core::ptr::null(),
            0,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    }
}

/// Create an empty mutable `CFArray` with standard CF type callbacks.
pub fn cfarray_mutable() -> Ref {
    // SAFETY: Uses CoreFoundation's exported callback table.
    unsafe { CFArrayCreateMutable(core::ptr::null(), 0, &raw const kCFTypeArrayCallBacks) }
}

/// Create an immutable `CFArray` from a slice of `Ref`s.
pub fn cfarray(items: &[Ref]) -> Ref {
    // SAFETY: `items` slice and length are valid.
    unsafe {
        CFArrayCreate(core::ptr::null(), items.as_ptr(), items.len() as CFIndex, &raw const kCFTypeArrayCallBacks)
    }
}

/// Read a value from a `CFDictionary` by pointer-key.
pub fn dict_get(dict: Ref, key: Ref) -> Ref {
    if dict.is_null() || key.is_null() {
        return core::ptr::null();
    }
    // SAFETY: Valid dictionary and key references.
    unsafe {
        if CFGetTypeID(dict) != CFDictionaryGetTypeID() {
            return core::ptr::null();
        }
        CFDictionaryGetValue(dict, key)
    }
}

/// Return a `CFBoolean` singleton.
pub fn cfbool(v: bool) -> Ref {
    // SAFETY: Reads CoreFoundation's exported singleton pointers.
    unsafe { if v { kCFBooleanTrue } else { kCFBooleanFalse } }
}

/// Extract a filesystem path from a `CFURL` (`kCFURLPOSIXPathStyle = 0`).
pub fn url_path(url: Ref) -> Option<String> {
    if url.is_null() {
        return None;
    }
    // SAFETY: Valid CFURL reference.
    unsafe {
        if CFGetTypeID(url) != CFURLGetTypeID() {
            return None;
        }
        let s = CFURLCopyFileSystemPath(url, 0);
        if s.is_null() {
            return None;
        }
        let out = read_cfstring(s);
        CFRelease(s);
        out
    }
}
