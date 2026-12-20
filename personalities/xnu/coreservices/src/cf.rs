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

/// Type IDs reserved for `CoreServices.framework` objects (`140..=159`).
pub mod id {
    pub const SHARED_FILE_LIST: usize = 140;
    pub const SHARED_FILE_LIST_ITEM: usize = 141;
    pub const MD_ITEM: usize = 142;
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

pub static SHARED_FILE_LIST_CLASS: Class = Class::new(id::SHARED_FILE_LIST);
pub static SHARED_FILE_LIST_ITEM_CLASS: Class = Class::new(id::SHARED_FILE_LIST_ITEM);
pub static MD_ITEM_CLASS: Class = Class::new(id::MD_ITEM);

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

unsafe extern "C" {
    pub static __CFConstantStringClassReference: Class;
    pub static kCFTypeArrayCallBacks: c_void;

    pub fn malloc(n: usize) -> *mut c_void;
    pub fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    pub fn free(p: *mut c_void);
    pub fn posix_memalign(out: *mut *mut c_void, align: usize, n: usize) -> i32;

    pub fn CFRetain(cf: Ref) -> Ref;
    pub fn CFRelease(cf: Ref);

    pub fn CFArrayCreate(alloc: Ref, values: *const Ref, num_values: CFIndex, callbacks: *const c_void) -> Ref;
    pub fn CFArrayGetCount(array: Ref) -> CFIndex;
    pub fn CFArrayGetValueAtIndex(array: Ref, idx: CFIndex) -> Ref;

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

    pub fn CFURLCreateWithString(alloc: Ref, url_string: Ref, base_url: Ref) -> Ref;
    pub fn CFURLGetString(an_url: Ref) -> Ref;
}

/// Allocates a new immutable `CFString` from a Rust `&str`.
pub fn make_string(s: &str) -> Ref {
    // SAFETY: `s` is valid UTF-8 for `s.len()` bytes.
    unsafe { CFStringCreateWithBytes(core::ptr::null(), s.as_ptr(), s.len() as CFIndex, K_CF_STRING_ENCODING_UTF8, 0) }
}

/// Allocates a new `CFURL` from a URL string.
pub fn make_url(url: &str) -> Ref {
    let s = make_string(url);
    if s.is_null() {
        return core::ptr::null();
    }
    // SAFETY: `s` is a valid non-null CFStringRef.
    let u = unsafe { CFURLCreateWithString(core::ptr::null(), s, core::ptr::null()) };
    release_opt(s);
    u
}

/// Creates a `CFArray` from borrowed `Ref` items (retaining each item).
pub fn make_array(items: &[Ref]) -> Ref {
    // SAFETY: `items` is valid for `items.len()` elements; `kCFTypeArrayCallBacks` is exported by CoreFoundation.
    unsafe {
        CFArrayCreate(core::ptr::null(), items.as_ptr(), items.len() as CFIndex, &raw const kCFTypeArrayCallBacks)
    }
}

/// Releases a non-null `Ref`.
pub fn release_opt(cf: Ref) {
    if !cf.is_null() {
        // SAFETY: caller passes an owned non-null CF object.
        unsafe { CFRelease(cf) };
    }
}

/// Retains a non-null `Ref`.
pub fn retain_opt(cf: Ref) -> Ref {
    if !cf.is_null() {
        // SAFETY: caller passes a valid non-null CF object.
        unsafe { CFRetain(cf) }
    } else {
        core::ptr::null()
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

/// Reads a `CFURL` into its string representation.
pub fn read_url_string(url: Ref) -> Option<String> {
    if url.is_null() {
        return None;
    }
    // SAFETY: `url` is a non-null CFURLRef per the API contract.
    let s = unsafe { CFURLGetString(url) };
    read_string(s)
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
