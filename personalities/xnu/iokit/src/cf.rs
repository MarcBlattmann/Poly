//! CoreFoundation imports (every symbol is present in
//! `personalities/xnu/corefoundation/exports/CoreFoundation.txt`) and the
//! shared 32-byte `CfObjHeader` matching CoreFoundation's `base::Header`.

use alloc::string::String;
use alloc::vec;
use core::ffi::{c_char, c_void};
use core::sync::atomic::AtomicU64;
use poly_iokit::PropertyValue;

pub type CFTypeRef = *const c_void;
pub type CFAllocatorRef = *const c_void;
pub type CFStringRef = *const c_void;
pub type CFDataRef = *const c_void;
pub type CFNumberRef = *const c_void;
pub type CFDictionaryRef = *const c_void;
pub type CFMutableDictionaryRef = *mut c_void;
pub type CFArrayRef = *const c_void;
pub type CFMutableArrayRef = *mut c_void;
pub type CFRunLoopRef = *const c_void;
pub type CFRunLoopSourceRef = *const c_void;
pub type CFTypeID = usize;
pub type CFIndex = isize;
pub type Boolean = u8;

/// `kCFStringEncodingUTF8`.
pub const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
/// `kCFNumberSInt64Type`.
pub const K_CF_NUMBER_SINT64_TYPE: CFIndex = 4;
/// `kCFNumberSInt32Type`.
pub const K_CF_NUMBER_SINT32_TYPE: CFIndex = 3;

/// Type identifiers reserved for IOKit's CF-typed objects (`100..=109`).
pub mod type_id {
    pub const HID_MANAGER: usize = 100;
    pub const HID_DEVICE: usize = 101;
    pub const SC_DYNAMIC_STORE: usize = 104;
}

/// 32-byte header matching `personalities/xnu/corefoundation/src/base.rs::Header`.
#[repr(C)]
pub struct CfObjHeader {
    pub isa: *const c_void,
    pub info: u64,
    pub rc: AtomicU64,
    pub alloc: CFAllocatorRef,
}

impl CfObjHeader {
    /// Constructs a new reference-counted header with `type_id` and rc = 1.
    pub fn new(type_id: CFTypeID, alloc: CFAllocatorRef) -> Self {
        Self { isa: core::ptr::null(), info: type_id as u64, rc: AtomicU64::new(1), alloc }
    }
}

unsafe extern "C" {
    pub fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    pub fn CFRelease(cf: CFTypeRef);
    pub fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
    pub fn CFStringCreateWithBytes(
        alloc: CFAllocatorRef,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: u32,
        is_external_representation: Boolean,
    ) -> CFStringRef;
    pub fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: u32,
    ) -> Boolean;
    pub fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;
    pub fn CFStringGetTypeID() -> CFTypeID;
    pub fn CFDataCreate(alloc: CFAllocatorRef, bytes: *const u8, length: CFIndex) -> CFDataRef;
    pub fn CFDictionaryCreateMutable(
        alloc: CFAllocatorRef,
        capacity: CFIndex,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFMutableDictionaryRef;
    pub fn CFDictionarySetValue(the_dict: CFMutableDictionaryRef, key: *const c_void, value: *const c_void);
    pub fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
    pub fn CFDictionaryGetTypeID() -> CFTypeID;
    pub fn CFArrayCreateMutable(
        alloc: CFAllocatorRef,
        capacity: CFIndex,
        callbacks: *const c_void,
    ) -> CFMutableArrayRef;
    pub fn CFArrayAppendValue(the_array: CFMutableArrayRef, value: *const c_void);
    pub fn CFNumberCreate(allocator: CFAllocatorRef, the_type: CFIndex, value_ptr: *const c_void) -> CFNumberRef;
    pub fn CFNumberGetValue(number: CFNumberRef, the_type: CFIndex, value_ptr: *mut c_void) -> Boolean;
    pub fn CFNumberGetTypeID() -> CFTypeID;
    pub fn CFRunLoopSourceCreate(allocator: CFAllocatorRef, order: CFIndex, context: *mut c_void)
    -> CFRunLoopSourceRef;

    pub static kCFBooleanTrue: CFTypeRef;
    pub static kCFBooleanFalse: CFTypeRef;
    pub static kCFTypeDictionaryKeyCallBacks: u8;
    pub static kCFTypeDictionaryValueCallBacks: u8;
    pub static kCFTypeArrayCallBacks: u8;
}

/// Creates a `CFStringRef` from a Rust `&str` (caller owns the returned ref).
pub fn cf_string(alloc: CFAllocatorRef, s: &str) -> CFStringRef {
    // SAFETY: valid UTF-8 byte slice and length passed to CoreFoundation.
    unsafe { CFStringCreateWithBytes(alloc, s.as_ptr(), s.len() as CFIndex, K_CF_STRING_ENCODING_UTF8, 0) }
}

/// Reads a `CFStringRef` into a Rust `String`, returning `None` if null or not
/// a `CFString`.
pub fn read_cf_string(cf: CFTypeRef) -> Option<String> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: non-null CF object checked against `CFStringGetTypeID`.
    let is_str = unsafe { CFGetTypeID(cf) == CFStringGetTypeID() };
    if !is_str {
        return None;
    }
    // SAFETY: verified CFString.
    let len = unsafe { CFStringGetLength(cf) };
    if len <= 0 {
        return Some(String::new());
    }
    let cap = (len as usize).saturating_mul(4).saturating_add(1);
    let mut buf = vec![0u8; cap];
    // SAFETY: writable buffer of length `cap`.
    let ok =
        unsafe { CFStringGetCString(cf, buf.as_mut_ptr() as *mut c_char, cap as CFIndex, K_CF_STRING_ENCODING_UTF8) };
    if ok == 0 {
        return None;
    }
    let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    Some(String::from(core::str::from_utf8(&buf[..nul]).unwrap_or("")))
}

/// Reads a `CFNumberRef` as `i64`.
pub fn read_cf_i64(cf: CFTypeRef) -> Option<i64> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: non-null CF object checked against `CFNumberGetTypeID`.
    let is_num = unsafe { CFGetTypeID(cf) == CFNumberGetTypeID() };
    if !is_num {
        return None;
    }
    let mut val = 0i64;
    // SAFETY: verified CFNumber and valid out pointer.
    let ok = unsafe { CFNumberGetValue(cf, K_CF_NUMBER_SINT64_TYPE, (&raw mut val) as *mut c_void) };
    if ok != 0 { Some(val) } else { None }
}

/// Converts a [`PropertyValue`] to a newly retained `CFTypeRef`.
pub fn property_to_cf(alloc: CFAllocatorRef, value: &PropertyValue) -> CFTypeRef {
    match value {
        PropertyValue::String(s) => cf_string(alloc, s),
        PropertyValue::Bytes(b) => {
            // SAFETY: valid slice pointer and length passed to `CFDataCreate`.
            unsafe { CFDataCreate(alloc, b.as_ptr(), b.len() as CFIndex) }
        }
        PropertyValue::Integer(n) => {
            let v = *n;
            // SAFETY: valid stack pointer for `CFNumberCreate`.
            unsafe { CFNumberCreate(alloc, K_CF_NUMBER_SINT64_TYPE, (&raw const v) as *const c_void) }
        }
        PropertyValue::Unsigned(n) => {
            let v = *n as i64;
            // SAFETY: valid stack pointer for `CFNumberCreate`.
            unsafe { CFNumberCreate(alloc, K_CF_NUMBER_SINT64_TYPE, (&raw const v) as *const c_void) }
        }
        PropertyValue::Bool(b) => {
            // SAFETY: reading exported immortal CoreFoundation boolean constants.
            let r = unsafe { if *b { kCFBooleanTrue } else { kCFBooleanFalse } };
            // SAFETY: retaining immortal CFBoolean returns itself.
            unsafe { CFRetain(r) }
        }
    }
}

/// Creates a new empty mutable `CFDictionaryRef` with standard CF callbacks.
pub fn new_mutable_dict(alloc: CFAllocatorRef) -> CFMutableDictionaryRef {
    // SAFETY: standard exported CoreFoundation callback tables.
    unsafe {
        CFDictionaryCreateMutable(
            alloc,
            0,
            (&raw const kCFTypeDictionaryKeyCallBacks) as *const c_void,
            (&raw const kCFTypeDictionaryValueCallBacks) as *const c_void,
        )
    }
}

/// Creates a new empty mutable `CFArrayRef` with standard CF callbacks.
pub fn new_mutable_array(alloc: CFAllocatorRef) -> CFMutableArrayRef {
    // SAFETY: standard exported CoreFoundation callback table.
    unsafe { CFArrayCreateMutable(alloc, 0, (&raw const kCFTypeArrayCallBacks) as *const c_void) }
}
