//! CoreFoundation FFI bindings and object header matching
//! `personalities/xnu/corefoundation/src/base.rs`.
//!
//! Only symbols present in `personalities/xnu/corefoundation/exports/CoreFoundation.txt`
//! (and `libSystem`) are imported here.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::AtomicU64;

pub type Ref = *const c_void;
pub type CFIndex = isize;
pub type Boolean = u8;

/// `kCFStringEncodingUTF8`.
pub const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
/// `kCFNumberSInt32Type`.
pub const K_CF_NUMBER_SINT32_TYPE: CFIndex = 3;

/// Type IDs reserved for `SystemConfiguration.framework` objects (`130..=139`).
pub mod id {
    pub const DYNAMIC_STORE: usize = 130;
    pub const NETWORK_INTERFACE: usize = 131;
    pub const NETWORK_REACHABILITY: usize = 132;
}

/// CoreFoundation class record layout matching `corefoundation::base::Class`.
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

pub static DYNAMIC_STORE_CLASS: Class = Class::new(id::DYNAMIC_STORE);
pub static NETWORK_INTERFACE_CLASS: Class = Class::new(id::NETWORK_INTERFACE);
pub static NETWORK_REACHABILITY_CLASS: Class = Class::new(id::NETWORK_REACHABILITY);

/// 32-byte CoreFoundation object header matching `corefoundation::base::Header`.
#[repr(C)]
pub struct CfObjHeader {
    pub isa: *const Class,
    pub info: u64,
    pub rc: AtomicU64,
    pub alloc: Ref,
}

// SAFETY: Header is only mutated via atomic retain counts.
unsafe impl Sync for CfObjHeader {}

impl CfObjHeader {
    pub const fn new(class: &'static Class, type_id: usize) -> Self {
        Self { isa: class, info: type_id as u64, rc: AtomicU64::new(1), alloc: core::ptr::null() }
    }
}

/// A raw pointer wrapper that may live in a `static`.
#[repr(transparent)]
pub struct Shared<T>(pub *const T);

// SAFETY: Pointees are immortal read-only statics.
unsafe impl<T> Sync for Shared<T> {}

/// `CFSTR`-compatible constant string layout matching `corefoundation::string::ConstStr`.
#[repr(C)]
pub struct ConstStr {
    pub isa: *const Class,
    pub flags: u32,
    pub pad: u32,
    pub ptr: *const u8,
    pub len: isize,
}

// SAFETY: Constant strings are immutable static data.
unsafe impl Sync for ConstStr {}

/// Flags for an 8-bit constant `CFString`.
pub const CONST_8BIT: u32 = 0x07C8;

/// Declares an 8-bit `ConstStr` referencing `__CFConstantStringClassReference`.
macro_rules! cfstr {
    ($text:expr) => {
        $crate::cf::ConstStr {
            isa: &raw const $crate::cf::__CFConstantStringClassReference,
            flags: $crate::cf::CONST_8BIT,
            pad: 0,
            ptr: concat!($text, "\0").as_ptr(),
            len: $text.len() as isize,
        }
    };
}
pub(crate) use cfstr;

/// `CFRange`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CFRange {
    pub location: CFIndex,
    pub length: CFIndex,
}

/// `CFRunLoopSourceContext` layout (`<CoreFoundation/CFRunLoop.h>`).
#[repr(C)]
pub struct CFRunLoopSourceContext {
    pub version: CFIndex,
    pub info: *mut c_void,
    pub retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
    pub release: Option<extern "C" fn(*const c_void)>,
    pub copy_description: Option<extern "C" fn(*const c_void) -> Ref>,
    pub equal: Option<extern "C" fn(*const c_void, *const c_void) -> Boolean>,
    pub hash: Option<extern "C" fn(*const c_void) -> usize>,
    pub schedule: Option<extern "C" fn(*mut c_void, Ref, Ref)>,
    pub cancel: Option<extern "C" fn(*mut c_void, Ref, Ref)>,
    pub perform: Option<extern "C" fn(*mut c_void)>,
}

unsafe extern "C" {
    pub static __CFConstantStringClassReference: Class;
    pub static kCFTypeArrayCallBacks: c_void;
    pub static kCFTypeDictionaryKeyCallBacks: c_void;
    pub static kCFTypeDictionaryValueCallBacks: c_void;

    pub fn malloc(n: usize) -> *mut c_void;
    pub fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    pub fn free(p: *mut c_void);
    pub fn posix_memalign(out: *mut *mut c_void, align: usize, n: usize) -> i32;

    pub fn CFRelease(cf: Ref);

    pub fn CFArrayCreate(alloc: Ref, values: *const Ref, num_values: CFIndex, callbacks: *const c_void) -> Ref;
    pub fn CFArrayGetCount(array: Ref) -> CFIndex;
    pub fn CFArrayGetValueAtIndex(array: Ref, idx: CFIndex) -> Ref;

    pub fn CFDictionaryCreate(
        alloc: Ref,
        keys: *const Ref,
        values: *const Ref,
        num_values: CFIndex,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> Ref;

    pub fn CFNumberCreate(alloc: Ref, the_type: CFIndex, value_ptr: *const c_void) -> Ref;

    pub fn CFRunLoopSourceCreate(alloc: Ref, order: CFIndex, context: *mut CFRunLoopSourceContext) -> Ref;

    pub fn CFStringCreateWithBytes(
        alloc: Ref,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: u32,
        is_external_representation: Boolean,
    ) -> Ref;
    pub fn CFStringGetLength(the_string: Ref) -> CFIndex;
    pub fn CFStringGetBytes(
        the_string: Ref,
        range: CFRange,
        encoding: u32,
        loss_byte: u8,
        is_external_representation: Boolean,
        buffer: *mut u8,
        max_buf_len: CFIndex,
        used_buf_len: *mut CFIndex,
    ) -> CFIndex;
}

/// Allocates a new immutable `CFString` from a Rust `&str`.
pub fn make_string(s: &str) -> Ref {
    // SAFETY: `s` is valid UTF-8 for `s.len()` bytes.
    unsafe { CFStringCreateWithBytes(core::ptr::null(), s.as_ptr(), s.len() as CFIndex, K_CF_STRING_ENCODING_UTF8, 0) }
}

/// Allocates a new `CFNumber` holding an `i32`.
pub fn make_i32(value: i32) -> Ref {
    // SAFETY: `value` is a valid `i32` living for the duration of the call.
    unsafe { CFNumberCreate(core::ptr::null(), K_CF_NUMBER_SINT32_TYPE, (&raw const value) as *const c_void) }
}

/// Creates a `CFArray` from borrowed `Ref` items (retaining each item).
pub fn make_array(items: &[Ref]) -> Ref {
    // SAFETY: `items` is valid for `items.len()` elements; `kCFTypeArrayCallBacks` is exported by CoreFoundation.
    unsafe {
        CFArrayCreate(core::ptr::null(), items.as_ptr(), items.len() as CFIndex, &raw const kCFTypeArrayCallBacks)
    }
}

/// Creates a `CFDictionary` from parallel key/value slices (retaining each entry).
pub fn make_dict(keys: &[Ref], values: &[Ref]) -> Ref {
    debug_assert_eq!(keys.len(), values.len());
    // SAFETY: `keys` and `values` are valid slices of equal length and callback tables are exported by CoreFoundation.
    unsafe {
        CFDictionaryCreate(
            core::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            keys.len() as CFIndex,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    }
}

/// Releases a non-null `Ref`.
pub fn release_opt(cf: Ref) {
    if !cf.is_null() {
        // SAFETY: caller passes an owned non-null CF object.
        unsafe { CFRelease(cf) };
    }
}

/// Reads a `CFString` into an owned Rust `String`.
pub fn read_string(cf: Ref) -> Option<String> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: `cf` is a non-null CFStringRef per the API contract.
    let len = unsafe { CFStringGetLength(cf) };
    if len <= 0 {
        return Some(String::new());
    }
    let range = CFRange { location: 0, length: len };
    let mut used: CFIndex = 0;
    // SAFETY: querying required UTF-8 buffer size with null buffer.
    unsafe {
        CFStringGetBytes(cf, range, K_CF_STRING_ENCODING_UTF8, 0, 0, core::ptr::null_mut(), 0, &mut used);
    }
    if used <= 0 {
        return Some(String::new());
    }
    let mut buf = vec![0u8; used as usize];
    let mut written: CFIndex = 0;
    // SAFETY: `buf` has capacity `used` bytes.
    unsafe {
        CFStringGetBytes(cf, range, K_CF_STRING_ENCODING_UTF8, 0, 0, buf.as_mut_ptr(), used, &mut written);
    }
    buf.truncate(written.max(0) as usize);
    String::from_utf8(buf).ok()
}

/// Reads a `CFArray` of `CFString` values into a `Vec<String>`.
pub fn read_string_array(array: Ref) -> Vec<String> {
    if array.is_null() {
        return Vec::new();
    }
    // SAFETY: `array` is a non-null CFArrayRef per the API contract.
    let count = unsafe { CFArrayGetCount(array) };
    let mut out = Vec::with_capacity(count.max(0) as usize);
    for i in 0..count {
        // SAFETY: `0 <= i < count`.
        let item = unsafe { CFArrayGetValueAtIndex(array, i) };
        if let Some(s) = read_string(item) {
            out.push(s);
        }
    }
    out
}

/// Converts a `poly_sysconfig::store::StoreValue` into a newly owned CF object.
pub fn store_value_to_cf(value: &poly_sysconfig::store::StoreValue) -> Ref {
    use poly_sysconfig::store::StoreValue;
    match value {
        StoreValue::String(s) => make_string(s),
        StoreValue::Int(i) => make_i32(*i),
        StoreValue::StringArray(items) => {
            let refs: Vec<Ref> = items.iter().map(|s| make_string(s)).collect();
            let arr = make_array(&refs);
            for r in refs {
                release_opt(r);
            }
            arr
        }
        StoreValue::Dict(map) => {
            let mut keys = Vec::with_capacity(map.len());
            let mut vals = Vec::with_capacity(map.len());
            for (k, v) in map {
                keys.push(make_string(k));
                vals.push(store_value_to_cf(v));
            }
            let dict = make_dict(&keys, &vals);
            for r in keys.into_iter().chain(vals) {
                release_opt(r);
            }
            dict
        }
    }
}
