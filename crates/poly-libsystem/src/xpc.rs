//! `libxpc.dylib` object model, type descriptors, dictionaries, primitives,
//! and Mach service connection state.
//!
//! Inputs: `<xpc/xpc.h>` and the spec sheets in `specs/macos/libxpc.dylib/`.
//! No part of Apple's libraries was read or disassembled.

use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{AtomicUsize, Ordering};

pub use crate::launch::Alloc;

/// Flag passed to `xpc_connection_create_mach_service` for a listener connection.
pub const XPC_CONNECTION_MACH_SERVICE_LISTENER: u64 = 1 << 0;
/// Flag passed to `xpc_connection_create_mach_service` for a privileged service.
pub const XPC_CONNECTION_MACH_SERVICE_PRIVILEGED: u64 = 1 << 1;

/// Type descriptor for an XPC object (`xpc_type_t`).
#[repr(C)]
#[derive(Debug)]
pub struct XpcType {
    name: *const u8,
}

// SAFETY: `XpcType` holds only a pointer to a static NUL-terminated string.
unsafe impl Sync for XpcType {}

impl XpcType {
    const fn new(name: &'static [u8]) -> Self {
        Self { name: name.as_ptr() }
    }
}

pub static XPC_TYPE_DICTIONARY: XpcType = XpcType::new(b"dictionary\0");
pub static XPC_TYPE_ARRAY: XpcType = XpcType::new(b"array\0");
pub static XPC_TYPE_STRING: XpcType = XpcType::new(b"string\0");
pub static XPC_TYPE_INT64: XpcType = XpcType::new(b"int64\0");
pub static XPC_TYPE_UINT64: XpcType = XpcType::new(b"uint64\0");
pub static XPC_TYPE_BOOL: XpcType = XpcType::new(b"bool\0");
pub static XPC_TYPE_DATA: XpcType = XpcType::new(b"data\0");
pub static XPC_TYPE_NULL: XpcType = XpcType::new(b"null\0");
pub static XPC_TYPE_ERROR: XpcType = XpcType::new(b"error\0");
pub static XPC_TYPE_CONNECTION: XpcType = XpcType::new(b"connection\0");

const ERROR_DESC_CONNECTION_INVALID: &[u8] = b"Connection invalid\0";

/// Event handler callback for XPC connections.
pub type XpcHandler = extern "C" fn(ctx: *mut c_void, obj: *mut XpcObject);

/// One entry in an XPC dictionary.
#[repr(C)]
#[derive(Debug)]
struct DictEntry {
    key_ptr: *mut u8,
    key_len: usize,
    value: *mut XpcObject,
}

/// Internal payload variants for [`XpcObject`].
#[derive(Debug)]
enum XpcPayload {
    Null,
    Bool(bool),
    Int64(i64),
    Uint64(u64),
    String {
        ptr: *mut u8,
        len: usize,
    },
    Data {
        ptr: *mut u8,
        len: usize,
    },
    Array {
        items: *mut *mut XpcObject,
        len: usize,
        cap: usize,
    },
    Dictionary {
        entries: *mut DictEntry,
        len: usize,
        cap: usize,
    },
    Error {
        desc: *const u8,
    },
    Connection {
        name_ptr: *mut u8,
        #[allow(dead_code)]
        name_len: usize,
        flags: u64,
        cancelled: bool,
        resumed: bool,
        invalid_delivered: bool,
        event_handler: Option<XpcHandler>,
        event_ctx: *mut c_void,
    },
}

/// Reference-counted XPC object (`xpc_object_t`).
#[derive(Debug)]
pub struct XpcObject {
    ty: *const XpcType,
    refcount: AtomicUsize,
    immortal: bool,
    payload: XpcPayload,
}

/// Wrapper for immutable static singletons (bools, null, error objects).
#[repr(transparent)]
#[derive(Debug)]
pub struct StaticXpcObject(XpcObject);

// SAFETY: Static singletons are marked `immortal = true`, never mutated, and
// only hold pointers to static `XpcType` and static byte slices.
unsafe impl Sync for StaticXpcObject {}

impl StaticXpcObject {
    /// Returns a pointer to the underlying singleton object.
    pub fn as_ptr(&'static self) -> *mut XpcObject {
        (&self.0 as *const XpcObject).cast_mut()
    }
}

pub static XPC_NULL: StaticXpcObject = StaticXpcObject(XpcObject {
    ty: &XPC_TYPE_NULL,
    refcount: AtomicUsize::new(1),
    immortal: true,
    payload: XpcPayload::Null,
});

pub static XPC_BOOL_TRUE: StaticXpcObject = StaticXpcObject(XpcObject {
    ty: &XPC_TYPE_BOOL,
    refcount: AtomicUsize::new(1),
    immortal: true,
    payload: XpcPayload::Bool(true),
});

pub static XPC_BOOL_FALSE: StaticXpcObject = StaticXpcObject(XpcObject {
    ty: &XPC_TYPE_BOOL,
    refcount: AtomicUsize::new(1),
    immortal: true,
    payload: XpcPayload::Bool(false),
});

pub static XPC_ERROR_CONNECTION_INVALID: StaticXpcObject = StaticXpcObject(XpcObject {
    ty: &XPC_TYPE_ERROR,
    refcount: AtomicUsize::new(1),
    immortal: true,
    payload: XpcPayload::Error { desc: ERROR_DESC_CONNECTION_INVALID.as_ptr() },
});

/// Copies `bytes` into a freshly allocated NUL-terminated buffer.
fn dup_cstr(alloc: &mut impl Alloc, bytes: &[u8]) -> Option<*mut u8> {
    let size = bytes.len().checked_add(1)?;
    let dst = alloc.alloc(size);
    if dst.is_null() {
        return None;
    }
    if !bytes.is_empty() {
        // SAFETY: `dst` has at least `bytes.len() + 1` bytes and does not overlap `bytes`.
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len()) };
    }
    // SAFETY: trailing NUL fits at index `bytes.len()`.
    unsafe { *dst.add(bytes.len()) = 0 };
    Some(dst)
}

/// Copies raw bytes into a freshly allocated buffer (no trailing NUL).
fn dup_bytes(alloc: &mut impl Alloc, bytes: &[u8]) -> Option<*mut u8> {
    let dst = alloc.alloc(bytes.len().max(1));
    if dst.is_null() {
        return None;
    }
    if !bytes.is_empty() {
        // SAFETY: `dst` has at least `bytes.len()` bytes and does not overlap `bytes`.
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len()) };
    }
    Some(dst)
}

/// Reads a byte slice from a raw C string pointer.
///
/// # Safety
/// `s` must be NULL or a valid NUL-terminated C string.
unsafe fn cstr_bytes<'a>(s: *const u8) -> Option<&'a [u8]> {
    if s.is_null() {
        return None;
    }
    // SAFETY: caller guarantees `s` is NUL-terminated.
    let len = unsafe { crate::cstr::strlen(s) };
    // SAFETY: `s` is readable for `len` bytes.
    Some(unsafe { core::slice::from_raw_parts(s, len) })
}

/// Allocates a new heap-managed `XpcObject` with refcount 1.
fn alloc_obj(alloc: &mut impl Alloc, ty: &'static XpcType, payload: XpcPayload) -> *mut XpcObject {
    let raw = alloc.alloc(core::mem::size_of::<XpcObject>());
    if raw.is_null() {
        return ptr::null_mut();
    }
    let obj = raw.cast::<XpcObject>();
    // SAFETY: `raw` is a fresh aligned allocation large enough for `XpcObject`.
    unsafe {
        obj.write(XpcObject { ty, refcount: AtomicUsize::new(1), immortal: false, payload });
    }
    obj
}

/// `xpc_type_get_name(type)`: returns the static NUL-terminated name of `ty`,
/// or NULL if `ty` is NULL.
///
/// # Safety
/// `ty` must be NULL or a valid pointer to an `XpcType`.
pub unsafe fn xpc_type_get_name(ty: *const XpcType) -> *const u8 {
    if ty.is_null() {
        return ptr::null();
    }
    // SAFETY: caller guarantees `ty` is valid.
    unsafe { (*ty).name }
}

/// `xpc_get_type(obj)`: returns the `XpcType` descriptor for `obj`, or NULL if
/// `obj` is NULL.
///
/// # Safety
/// `obj` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_get_type(obj: *const XpcObject) -> *const XpcType {
    if obj.is_null() {
        return ptr::null();
    }
    // SAFETY: caller guarantees `obj` is valid and live.
    unsafe { (*obj).ty }
}

/// `xpc_retain(obj)`: atomically increments the retain count (no-op for NULL
/// and immortal singletons) and returns `obj`.
///
/// # Safety
/// `obj` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_retain(obj: *mut XpcObject) -> *mut XpcObject {
    if obj.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: caller guarantees `obj` is valid and live.
    let inner = unsafe { &*obj };
    if !inner.immortal {
        inner.refcount.fetch_add(1, Ordering::Relaxed);
    }
    obj
}

/// `xpc_release(obj)`: atomically decrements the retain count (no-op for NULL
/// and immortal singletons). When the count reaches 0, releases all child
/// references, frees owned buffers, and frees `obj`.
///
/// # Safety
/// `obj` must be NULL or a valid live `XpcObject` allocated with `alloc` (or
/// an immortal static singleton).
pub unsafe fn xpc_release(alloc: &mut impl Alloc, obj: *mut XpcObject) {
    if obj.is_null() {
        return;
    }
    // SAFETY: caller guarantees `obj` is valid and live.
    let inner = unsafe { &*obj };
    if inner.immortal {
        return;
    }
    if inner.refcount.fetch_sub(1, Ordering::AcqRel) != 1 {
        return;
    }
    // SAFETY: refcount hit 0 with AcqRel ordering, so we have exclusive ownership.
    let payload = unsafe { ptr::read(&(*obj).payload) };
    match payload {
        XpcPayload::Null
        | XpcPayload::Bool(_)
        | XpcPayload::Int64(_)
        | XpcPayload::Uint64(_)
        | XpcPayload::Error { .. } => {}
        XpcPayload::String { ptr, .. } | XpcPayload::Data { ptr, .. } => {
            alloc.free(ptr);
        }
        XpcPayload::Array { items, len, .. } => {
            if !items.is_null() {
                for i in 0..len {
                    // SAFETY: `i < len <= cap`.
                    let item = unsafe { *items.add(i) };
                    // SAFETY: the array owns one reference to each item.
                    unsafe { xpc_release(alloc, item) };
                }
                alloc.free(items.cast::<u8>());
            }
        }
        XpcPayload::Dictionary { entries, len, .. } => {
            if !entries.is_null() {
                for i in 0..len {
                    // SAFETY: `i < len <= cap`.
                    let entry = unsafe { &*entries.add(i) };
                    alloc.free(entry.key_ptr);
                    // SAFETY: the dictionary owns one reference to each value.
                    unsafe { xpc_release(alloc, entry.value) };
                }
                alloc.free(entries.cast::<u8>());
            }
        }
        XpcPayload::Connection { name_ptr, .. } => {
            alloc.free(name_ptr);
        }
    }
    alloc.free(obj.cast::<u8>());
}

/// `xpc_null_create()`: returns the shared immortal null object.
pub fn xpc_null_create() -> *mut XpcObject {
    XPC_NULL.as_ptr()
}

/// `xpc_bool_create(value)`: returns the shared immortal bool object.
pub fn xpc_bool_create(value: bool) -> *mut XpcObject {
    if value { XPC_BOOL_TRUE.as_ptr() } else { XPC_BOOL_FALSE.as_ptr() }
}

/// `xpc_bool_get_value(obj)`: returns the boolean value, or `false` if NULL or
/// not a bool object.
///
/// # Safety
/// `obj` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_bool_get_value(obj: *const XpcObject) -> bool {
    if obj.is_null() {
        return false;
    }
    // SAFETY: caller guarantees `obj` is valid and live.
    match unsafe { &(*obj).payload } {
        XpcPayload::Bool(v) => *v,
        _ => false,
    }
}

/// `xpc_int64_create(value)`: creates a new int64 object with retain count 1.
pub fn xpc_int64_create(alloc: &mut impl Alloc, value: i64) -> *mut XpcObject {
    alloc_obj(alloc, &XPC_TYPE_INT64, XpcPayload::Int64(value))
}

/// `xpc_int64_get_value(obj)`: returns the int64 value, or `0` if NULL or not
/// an int64 object.
///
/// # Safety
/// `obj` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_int64_get_value(obj: *const XpcObject) -> i64 {
    if obj.is_null() {
        return 0;
    }
    // SAFETY: caller guarantees `obj` is valid and live.
    match unsafe { &(*obj).payload } {
        XpcPayload::Int64(v) => *v,
        _ => 0,
    }
}

/// `xpc_uint64_create(value)`: creates a new uint64 object with retain count 1.
pub fn xpc_uint64_create(alloc: &mut impl Alloc, value: u64) -> *mut XpcObject {
    alloc_obj(alloc, &XPC_TYPE_UINT64, XpcPayload::Uint64(value))
}

/// `xpc_uint64_get_value(obj)`: returns the uint64 value, or `0` if NULL or not
/// a uint64 object.
///
/// # Safety
/// `obj` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_uint64_get_value(obj: *const XpcObject) -> u64 {
    if obj.is_null() {
        return 0;
    }
    // SAFETY: caller guarantees `obj` is valid and live.
    match unsafe { &(*obj).payload } {
        XpcPayload::Uint64(v) => *v,
        _ => 0,
    }
}

/// Creates a new string object holding a NUL-terminated copy of `bytes`.
pub fn xpc_string_create_bytes(alloc: &mut impl Alloc, bytes: &[u8]) -> *mut XpcObject {
    let ptr = match dup_cstr(alloc, bytes) {
        Some(p) => p,
        None => return ptr::null_mut(),
    };
    let obj = alloc_obj(alloc, &XPC_TYPE_STRING, XpcPayload::String { ptr, len: bytes.len() });
    if obj.is_null() {
        alloc.free(ptr);
    }
    obj
}

/// `xpc_string_create(s)`: creates a new string object holding a copy of the
/// C string `s`.
///
/// # Safety
/// `s` must be NULL or a valid NUL-terminated C string.
pub unsafe fn xpc_string_create(alloc: &mut impl Alloc, s: *const u8) -> *mut XpcObject {
    // SAFETY: forwarded from caller contract.
    let bytes = match unsafe { cstr_bytes(s) } {
        Some(b) => b,
        None => return ptr::null_mut(),
    };
    xpc_string_create_bytes(alloc, bytes)
}

/// `xpc_string_get_length(obj)`: returns the byte length (excluding NUL), or
/// `0` if NULL or not a string object.
///
/// # Safety
/// `obj` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_string_get_length(obj: *const XpcObject) -> usize {
    if obj.is_null() {
        return 0;
    }
    // SAFETY: caller guarantees `obj` is valid and live.
    match unsafe { &(*obj).payload } {
        XpcPayload::String { len, .. } => *len,
        _ => 0,
    }
}

/// `xpc_string_get_string_ptr(obj)`: returns the stable borrowed C string
/// pointer, or NULL if NULL or not a string object.
///
/// # Safety
/// `obj` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_string_get_string_ptr(obj: *const XpcObject) -> *const u8 {
    if obj.is_null() {
        return ptr::null();
    }
    // SAFETY: caller guarantees `obj` is valid and live.
    match unsafe { &(*obj).payload } {
        XpcPayload::String { ptr, .. } => *ptr,
        _ => ptr::null(),
    }
}

/// `xpc_data_create(bytes, len)`: creates a new data object holding a copy of
/// `bytes[..len]`.
///
/// # Safety
/// If `len > 0`, `bytes` must be valid for `len` readable bytes.
pub unsafe fn xpc_data_create(alloc: &mut impl Alloc, bytes: *const u8, len: usize) -> *mut XpcObject {
    let slice = if len == 0 || bytes.is_null() {
        &[]
    } else {
        // SAFETY: caller guarantees `bytes` is readable for `len` bytes.
        unsafe { core::slice::from_raw_parts(bytes, len) }
    };
    let ptr = match dup_bytes(alloc, slice) {
        Some(p) => p,
        None => return ptr::null_mut(),
    };
    let obj = alloc_obj(alloc, &XPC_TYPE_DATA, XpcPayload::Data { ptr, len: slice.len() });
    if obj.is_null() {
        alloc.free(ptr);
    }
    obj
}

/// `xpc_data_get_length(obj)`: returns the byte length of `obj`, or `0` if
/// NULL or not a data object.
///
/// # Safety
/// `obj` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_data_get_length(obj: *const XpcObject) -> usize {
    if obj.is_null() {
        return 0;
    }
    // SAFETY: caller guarantees `obj` is valid and live.
    match unsafe { &(*obj).payload } {
        XpcPayload::Data { len, .. } => *len,
        _ => 0,
    }
}

/// `xpc_data_get_bytes_ptr(obj)`: returns the borrowed byte buffer of `obj`,
/// or NULL if NULL or not a data object.
///
/// # Safety
/// `obj` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_data_get_bytes_ptr(obj: *const XpcObject) -> *const u8 {
    if obj.is_null() {
        return ptr::null();
    }
    // SAFETY: caller guarantees `obj` is valid and live.
    match unsafe { &(*obj).payload } {
        XpcPayload::Data { ptr, .. } => *ptr,
        _ => ptr::null(),
    }
}

/// Returns the static description C string for an error object, or NULL if
/// `obj` is NULL or not an error object.
///
/// # Safety
/// `obj` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_error_get_description(obj: *const XpcObject) -> *const u8 {
    if obj.is_null() {
        return ptr::null();
    }
    // SAFETY: caller guarantees `obj` is valid and live.
    match unsafe { &(*obj).payload } {
        XpcPayload::Error { desc } => *desc,
        _ => ptr::null(),
    }
}

/// `xpc_array_create(objects, count)`: creates an array retaining each item.
///
/// # Safety
/// If `count > 0`, `objects` must point to `count` valid `XpcObject` pointers.
pub unsafe fn xpc_array_create(alloc: &mut impl Alloc, objects: *const *mut XpcObject, count: usize) -> *mut XpcObject {
    let arr = alloc_obj(alloc, &XPC_TYPE_ARRAY, XpcPayload::Array { items: ptr::null_mut(), len: 0, cap: 0 });
    if arr.is_null() {
        return ptr::null_mut();
    }
    if !objects.is_null() {
        for i in 0..count {
            // SAFETY: caller guarantees `objects` holds `count` elements.
            let item = unsafe { *objects.add(i) };
            // SAFETY: `arr` is valid and `item` is valid per caller contract.
            unsafe { xpc_array_append_value(alloc, arr, item) };
        }
    }
    arr
}

/// `xpc_array_get_count(arr)`: returns the element count, or `0` for NULL or
/// non-array objects.
///
/// # Safety
/// `arr` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_array_get_count(arr: *const XpcObject) -> usize {
    if arr.is_null() {
        return 0;
    }
    // SAFETY: caller guarantees `arr` is valid and live.
    match unsafe { &(*arr).payload } {
        XpcPayload::Array { len, .. } => *len,
        _ => 0,
    }
}

/// `xpc_array_get_value(arr, index)`: returns a borrowed pointer to the item
/// at `index`, or NULL if out of bounds or not an array.
///
/// # Safety
/// `arr` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_array_get_value(arr: *const XpcObject, index: usize) -> *mut XpcObject {
    if arr.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: caller guarantees `arr` is valid and live.
    match unsafe { &(*arr).payload } {
        XpcPayload::Array { items, len, .. } if index < *len => {
            // SAFETY: `index < *len <= *cap`.
            unsafe { *items.add(index) }
        }
        _ => ptr::null_mut(),
    }
}

/// `xpc_array_append_value(arr, value)`: retains and appends `value` to `arr`.
///
/// # Safety
/// `arr` and `value` must be NULL or valid live `XpcObject` pointers.
pub unsafe fn xpc_array_append_value(alloc: &mut impl Alloc, arr: *mut XpcObject, value: *mut XpcObject) {
    if arr.is_null() || value.is_null() {
        return;
    }
    // SAFETY: caller guarantees `arr` is valid and uniquely accessed here.
    let (items, len, cap) = match unsafe { &mut (*arr).payload } {
        XpcPayload::Array { items, len, cap } => (items, len, cap),
        _ => return,
    };
    if *len == *cap {
        let new_cap = if *cap == 0 {
            4
        } else {
            match cap.checked_mul(2) {
                Some(c) => c,
                None => return,
            }
        };
        let bytes = match new_cap.checked_mul(core::mem::size_of::<*mut XpcObject>()) {
            Some(b) => b,
            None => return,
        };
        let new_buf = alloc.alloc(bytes).cast::<*mut XpcObject>();
        if new_buf.is_null() {
            return;
        }
        if !items.is_null() {
            if *len > 0 {
                // SAFETY: `new_buf` is larger and does not overlap `*items`.
                unsafe { ptr::copy_nonoverlapping(*items, new_buf, *len) };
            }
            alloc.free(items.cast::<u8>());
        }
        *items = new_buf;
        *cap = new_cap;
    }
    // SAFETY: caller guarantees `value` is valid and live.
    unsafe { xpc_retain(value) };
    // SAFETY: `*len < *cap`.
    unsafe { items.add(*len).write(value) };
    *len += 1;
}

/// Checks whether a dictionary entry's stored key matches `key_bytes`.
///
/// # Safety
/// `entry.key_ptr` must be valid for `entry.key_len` bytes.
unsafe fn entry_key_eq(entry: &DictEntry, key_bytes: &[u8]) -> bool {
    if entry.key_len != key_bytes.len() {
        return false;
    }
    if key_bytes.is_empty() {
        return true;
    }
    // SAFETY: invariant of `DictEntry`.
    let stored = unsafe { core::slice::from_raw_parts(entry.key_ptr, entry.key_len) };
    stored == key_bytes
}

/// `xpc_dictionary_create_empty()`: creates an empty dictionary (retain count 1).
pub fn xpc_dictionary_create_empty(alloc: &mut impl Alloc) -> *mut XpcObject {
    alloc_obj(alloc, &XPC_TYPE_DICTIONARY, XpcPayload::Dictionary { entries: ptr::null_mut(), len: 0, cap: 0 })
}

/// `xpc_dictionary_create(keys, values, count)`: creates a dictionary with the
/// given pairs, copying keys and retaining values.
///
/// # Safety
/// If `count > 0`, `keys` and `values` must point to `count` entries.
pub unsafe fn xpc_dictionary_create(
    alloc: &mut impl Alloc,
    keys: *const *const u8,
    values: *const *mut XpcObject,
    count: usize,
) -> *mut XpcObject {
    let dict = xpc_dictionary_create_empty(alloc);
    if dict.is_null() {
        return ptr::null_mut();
    }
    if !keys.is_null() && !values.is_null() {
        for i in 0..count {
            // SAFETY: caller guarantees `keys` and `values` have `count` elements.
            let (k, v) = unsafe { (*keys.add(i), *values.add(i)) };
            // SAFETY: `dict` is valid; `k`/`v` satisfy caller contract.
            unsafe { xpc_dictionary_set_value(alloc, dict, k, v) };
        }
    }
    dict
}

/// `xpc_dictionary_set_value(dict, key, value)`: stores `value` (retained)
/// under a copy of `key`. Passing `value = NULL` removes `key`. Replacing an
/// existing key releases its old value without changing the count.
///
/// # Safety
/// `dict` and `value` must be NULL or valid live `XpcObject` pointers. `key`
/// must be NULL or a valid NUL-terminated C string.
pub unsafe fn xpc_dictionary_set_value(
    alloc: &mut impl Alloc,
    dict: *mut XpcObject,
    key: *const u8,
    value: *mut XpcObject,
) {
    if dict.is_null() {
        return;
    }
    // SAFETY: caller contract for `key`.
    let key_bytes = match unsafe { cstr_bytes(key) } {
        Some(b) => b,
        None => return,
    };
    // SAFETY: caller guarantees `dict` is valid and live.
    let (entries, len, cap) = match unsafe { &mut (*dict).payload } {
        XpcPayload::Dictionary { entries, len, cap } => (entries, len, cap),
        _ => return,
    };

    for i in 0..*len {
        // SAFETY: `i < *len <= *cap`.
        let entry = unsafe { &mut *entries.add(i) };
        // SAFETY: `DictEntry` invariant.
        if unsafe { entry_key_eq(entry, key_bytes) } {
            if value.is_null() {
                let old_key = entry.key_ptr;
                let old_val = entry.value;
                let last = *len - 1;
                if i != last {
                    // SAFETY: `i < last < *len`.
                    let moved = unsafe { entries.add(last).read() };
                    // SAFETY: `i < *len`.
                    unsafe { entries.add(i).write(moved) };
                }
                *len = last;
                alloc.free(old_key);
                // SAFETY: dictionary owned one reference to `old_val`.
                unsafe { xpc_release(alloc, old_val) };
            } else {
                // Retain before releasing old in case `value == old_val`.
                // SAFETY: caller guarantees `value` is valid and live.
                unsafe { xpc_retain(value) };
                let old_val = entry.value;
                entry.value = value;
                // SAFETY: dictionary owned one reference to `old_val`.
                unsafe { xpc_release(alloc, old_val) };
            }
            return;
        }
    }

    if value.is_null() {
        return;
    }

    if *len == *cap {
        let new_cap = if *cap == 0 {
            8
        } else {
            match cap.checked_mul(2) {
                Some(c) => c,
                None => return,
            }
        };
        let bytes = match new_cap.checked_mul(core::mem::size_of::<DictEntry>()) {
            Some(b) => b,
            None => return,
        };
        let new_buf = alloc.alloc(bytes).cast::<DictEntry>();
        if new_buf.is_null() {
            return;
        }
        if !entries.is_null() {
            if *len > 0 {
                // SAFETY: `new_buf` is larger and does not overlap `*entries`.
                unsafe { ptr::copy_nonoverlapping(*entries, new_buf, *len) };
            }
            alloc.free(entries.cast::<u8>());
        }
        *entries = new_buf;
        *cap = new_cap;
    }

    let key_copy = match dup_cstr(alloc, key_bytes) {
        Some(p) => p,
        None => return,
    };
    // SAFETY: caller guarantees `value` is valid and live.
    unsafe { xpc_retain(value) };
    // SAFETY: `*len < *cap`.
    unsafe {
        entries.add(*len).write(DictEntry { key_ptr: key_copy, key_len: key_bytes.len(), value });
    }
    *len += 1;
}

/// `xpc_dictionary_get_value(dict, key)`: returns a borrowed pointer to the
/// value stored under `key`, or NULL if missing or `dict` is not a dictionary.
///
/// # Safety
/// `dict` must be NULL or a valid live `XpcObject`. `key` must be NULL or a
/// valid NUL-terminated C string.
pub unsafe fn xpc_dictionary_get_value(dict: *const XpcObject, key: *const u8) -> *mut XpcObject {
    if dict.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: caller contract for `key`.
    let key_bytes = match unsafe { cstr_bytes(key) } {
        Some(b) => b,
        None => return ptr::null_mut(),
    };
    // SAFETY: caller guarantees `dict` is valid and live.
    let (entries, len) = match unsafe { &(*dict).payload } {
        XpcPayload::Dictionary { entries, len, .. } => (*entries, *len),
        _ => return ptr::null_mut(),
    };
    for i in 0..len {
        // SAFETY: `i < len <= cap`.
        let entry = unsafe { &*entries.add(i) };
        // SAFETY: `DictEntry` invariant.
        if unsafe { entry_key_eq(entry, key_bytes) } {
            return entry.value;
        }
    }
    ptr::null_mut()
}

/// `xpc_dictionary_get_count(dict)`: returns the number of entries, or `0`
/// for NULL or non-dictionary objects.
///
/// # Safety
/// `dict` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_dictionary_get_count(dict: *const XpcObject) -> usize {
    if dict.is_null() {
        return 0;
    }
    // SAFETY: caller guarantees `dict` is valid and live.
    match unsafe { &(*dict).payload } {
        XpcPayload::Dictionary { len, .. } => *len,
        _ => 0,
    }
}

/// `xpc_dictionary_set_int64(dict, key, value)`: stores a new int64 object
/// under `key`.
///
/// # Safety
/// `dict` must be NULL or a valid live `XpcObject`. `key` must be NULL or a
/// valid NUL-terminated C string.
pub unsafe fn xpc_dictionary_set_int64(alloc: &mut impl Alloc, dict: *mut XpcObject, key: *const u8, value: i64) {
    if dict.is_null() || key.is_null() {
        return;
    }
    let obj = xpc_int64_create(alloc, value);
    if obj.is_null() {
        return;
    }
    // SAFETY: `dict`, `key`, and `obj` are valid.
    unsafe { xpc_dictionary_set_value(alloc, dict, key, obj) };
    // Release our creator reference; the dictionary retains its own.
    // SAFETY: `obj` has refcount >= 1.
    unsafe { xpc_release(alloc, obj) };
}

/// `xpc_dictionary_get_int64(dict, key)`: returns the int64 stored under `key`,
/// or `0` if missing or not an int64.
///
/// # Safety
/// `dict` must be NULL or a valid live `XpcObject`. `key` must be NULL or a
/// valid NUL-terminated C string.
pub unsafe fn xpc_dictionary_get_int64(dict: *const XpcObject, key: *const u8) -> i64 {
    // SAFETY: forwarded from caller contract.
    let val = unsafe { xpc_dictionary_get_value(dict, key) };
    // SAFETY: `val` is NULL or a borrowed live object.
    unsafe { xpc_int64_get_value(val) }
}

/// `xpc_dictionary_set_string(dict, key, value)`: stores a copy of the C
/// string `value` under `key`.
///
/// # Safety
/// `dict` must be NULL or a valid live `XpcObject`. `key` and `value` must be
/// NULL or valid NUL-terminated C strings.
pub unsafe fn xpc_dictionary_set_string(
    alloc: &mut impl Alloc,
    dict: *mut XpcObject,
    key: *const u8,
    value: *const u8,
) {
    if dict.is_null() || key.is_null() || value.is_null() {
        return;
    }
    // SAFETY: caller guarantees `value` is a valid C string.
    let obj = unsafe { xpc_string_create(alloc, value) };
    if obj.is_null() {
        return;
    }
    // SAFETY: `dict`, `key`, and `obj` are valid.
    unsafe { xpc_dictionary_set_value(alloc, dict, key, obj) };
    // SAFETY: `obj` has refcount >= 1.
    unsafe { xpc_release(alloc, obj) };
}

/// `xpc_dictionary_get_string(dict, key)`: returns the borrowed C string
/// pointer stored under `key`, or NULL if missing or not a string.
///
/// # Safety
/// `dict` must be NULL or a valid live `XpcObject`. `key` must be NULL or a
/// valid NUL-terminated C string.
pub unsafe fn xpc_dictionary_get_string(dict: *const XpcObject, key: *const u8) -> *const u8 {
    // SAFETY: forwarded from caller contract.
    let val = unsafe { xpc_dictionary_get_value(dict, key) };
    // SAFETY: `val` is NULL or a borrowed live object.
    unsafe { xpc_string_get_string_ptr(val) }
}

/// `xpc_dictionary_apply(dict, applier)`: visits each `(key, value)` pair once.
/// Stops immediately and returns `false` if `applier` returns `false`;
/// otherwise returns `true`.
///
/// # Safety
/// `dict` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_dictionary_apply(
    dict: *const XpcObject,
    mut applier: impl FnMut(*const u8, *mut XpcObject) -> bool,
) -> bool {
    if dict.is_null() {
        return true;
    }
    // SAFETY: caller guarantees `dict` is valid and live.
    let (entries, len) = match unsafe { &(*dict).payload } {
        XpcPayload::Dictionary { entries, len, .. } => (*entries, *len),
        _ => return true,
    };
    for i in 0..len {
        // SAFETY: `i < len <= cap`.
        let entry = unsafe { &*entries.add(i) };
        if !applier(entry.key_ptr, entry.value) {
            return false;
        }
    }
    true
}

/// `xpc_equal(a, b)`: compares two XPC objects for structural equality.
///
/// # Safety
/// `a` and `b` must be NULL or valid live `XpcObject` pointers.
pub unsafe fn xpc_equal(a: *const XpcObject, b: *const XpcObject) -> bool {
    if ptr::eq(a, b) {
        return true;
    }
    if a.is_null() || b.is_null() {
        return false;
    }
    // SAFETY: caller guarantees both are valid and live.
    let (oa, ob) = unsafe { (&*a, &*b) };
    if oa.ty != ob.ty {
        return false;
    }
    match (&oa.payload, &ob.payload) {
        (XpcPayload::Null, XpcPayload::Null) => true,
        (XpcPayload::Bool(x), XpcPayload::Bool(y)) => x == y,
        (XpcPayload::Int64(x), XpcPayload::Int64(y)) => x == y,
        (XpcPayload::Uint64(x), XpcPayload::Uint64(y)) => x == y,
        (XpcPayload::String { ptr: pa, len: la }, XpcPayload::String { ptr: pb, len: lb })
        | (XpcPayload::Data { ptr: pa, len: la }, XpcPayload::Data { ptr: pb, len: lb }) => {
            if la != lb {
                return false;
            }
            if *la == 0 {
                return true;
            }
            // SAFETY: both buffers are valid for `*la` bytes.
            let sa = unsafe { core::slice::from_raw_parts(*pa, *la) };
            // SAFETY: both buffers are valid for `*lb == *la` bytes.
            let sb = unsafe { core::slice::from_raw_parts(*pb, *lb) };
            sa == sb
        }
        (XpcPayload::Array { items: ia, len: la, .. }, XpcPayload::Array { items: ib, len: lb, .. }) => {
            if la != lb {
                return false;
            }
            for i in 0..*la {
                // SAFETY: `i < *la == *lb`.
                let (va, vb) = unsafe { (*ia.add(i), *ib.add(i)) };
                // SAFETY: array items are valid live objects.
                if !unsafe { xpc_equal(va, vb) } {
                    return false;
                }
            }
            true
        }
        (XpcPayload::Dictionary { entries: ea, len: la, .. }, XpcPayload::Dictionary { .. }) => {
            // SAFETY: `b` is a valid dictionary.
            let lb = unsafe { xpc_dictionary_get_count(b) };
            if *la != lb {
                return false;
            }
            for i in 0..*la {
                // SAFETY: `i < *la`.
                let entry = unsafe { &*ea.add(i) };
                // SAFETY: `b` is valid and `entry.key_ptr` is NUL-terminated.
                let vb = unsafe { xpc_dictionary_get_value(b, entry.key_ptr) };
                if vb.is_null() {
                    return false;
                }
                // SAFETY: both values are valid live objects.
                if !unsafe { xpc_equal(entry.value, vb) } {
                    return false;
                }
            }
            true
        }
        (XpcPayload::Error { desc: da }, XpcPayload::Error { desc: db }) => {
            if *da == *db {
                return true;
            }
            // SAFETY: error descriptions are static NUL-terminated strings.
            unsafe { crate::cstr::strncmp(*da, *db, usize::MAX) == 0 }
        }
        _ => false,
    }
}

/// `xpc_copy(obj)`: returns an independent copy of `obj` (or the same pointer
/// for immortal singletons; retains connections).
///
/// # Safety
/// `obj` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_copy(alloc: &mut impl Alloc, obj: *const XpcObject) -> *mut XpcObject {
    if obj.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: caller guarantees `obj` is valid and live.
    let inner = unsafe { &*obj };
    if inner.immortal {
        return obj.cast_mut();
    }
    match &inner.payload {
        XpcPayload::Null => XPC_NULL.as_ptr(),
        XpcPayload::Bool(v) => xpc_bool_create(*v),
        XpcPayload::Int64(v) => xpc_int64_create(alloc, *v),
        XpcPayload::Uint64(v) => xpc_uint64_create(alloc, *v),
        XpcPayload::String { ptr, len } => {
            // SAFETY: `ptr` is valid for `len` bytes.
            let slice = if *len == 0 { &[] } else { unsafe { core::slice::from_raw_parts(*ptr, *len) } };
            xpc_string_create_bytes(alloc, slice)
        }
        XpcPayload::Data { ptr, len } => {
            // SAFETY: `ptr` is valid for `len` bytes.
            unsafe { xpc_data_create(alloc, *ptr, *len) }
        }
        XpcPayload::Array { items, len, .. } => {
            // SAFETY: `items` is valid for `len` elements.
            unsafe { xpc_array_create(alloc, *items, *len) }
        }
        XpcPayload::Dictionary { entries, len, .. } => {
            let copy = xpc_dictionary_create_empty(alloc);
            if copy.is_null() {
                return ptr::null_mut();
            }
            for i in 0..*len {
                // SAFETY: `i < *len`.
                let entry = unsafe { &*entries.add(i) };
                // SAFETY: `copy`, `entry.key_ptr`, and `entry.value` are valid.
                unsafe { xpc_dictionary_set_value(alloc, copy, entry.key_ptr, entry.value) };
            }
            copy
        }
        XpcPayload::Error { .. } => obj.cast_mut(),
        // SAFETY: `obj` is a live connection object.
        XpcPayload::Connection { .. } => unsafe { xpc_retain(obj.cast_mut()) },
    }
}

/// `xpc_connection_create_mach_service(name, flags)`: creates a connection
/// object in the suspended, uncancelled state. Nothing is validated until the
/// connection is resumed.
///
/// # Safety
/// `name` must be NULL or a valid NUL-terminated C string.
pub unsafe fn xpc_connection_create_mach_service(
    alloc: &mut impl Alloc,
    name: *const u8,
    flags: u64,
) -> *mut XpcObject {
    // SAFETY: caller contract for `name`.
    let name_bytes = match unsafe { cstr_bytes(name) } {
        Some(b) => b,
        None => &[],
    };
    let name_ptr = match dup_cstr(alloc, name_bytes) {
        Some(p) => p,
        None => return ptr::null_mut(),
    };
    let obj = alloc_obj(
        alloc,
        &XPC_TYPE_CONNECTION,
        XpcPayload::Connection {
            name_ptr,
            name_len: name_bytes.len(),
            flags,
            cancelled: false,
            resumed: false,
            invalid_delivered: false,
            event_handler: None,
            event_ctx: ptr::null_mut(),
        },
    );
    if obj.is_null() {
        alloc.free(name_ptr);
    }
    obj
}

/// `xpc_connection_set_event_handler(conn, handler, ctx)`.
///
/// # Safety
/// `conn` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_connection_set_event_handler(conn: *mut XpcObject, handler: Option<XpcHandler>, ctx: *mut c_void) {
    if conn.is_null() {
        return;
    }
    // SAFETY: caller guarantees `conn` is valid and live.
    if let XpcPayload::Connection { event_handler, event_ctx, .. } = unsafe { &mut (*conn).payload } {
        *event_handler = handler;
        *event_ctx = ctx;
    }
}

/// Returns the borrowed service name C string of a connection, or NULL.
///
/// # Safety
/// `conn` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_connection_get_name(conn: *const XpcObject) -> *const u8 {
    if conn.is_null() {
        return ptr::null();
    }
    // SAFETY: caller guarantees `conn` is valid and live.
    match unsafe { &(*conn).payload } {
        XpcPayload::Connection { name_ptr, .. } => *name_ptr,
        _ => ptr::null(),
    }
}

/// Returns the flags passed to `xpc_connection_create_mach_service`, or `0`.
///
/// # Safety
/// `conn` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_connection_get_flags(conn: *const XpcObject) -> u64 {
    if conn.is_null() {
        return 0;
    }
    // SAFETY: caller guarantees `conn` is valid and live.
    match unsafe { &(*conn).payload } {
        XpcPayload::Connection { flags, .. } => *flags,
        _ => 0,
    }
}

/// Returns whether the connection has been cancelled.
///
/// # Safety
/// `conn` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_connection_is_cancelled(conn: *const XpcObject) -> bool {
    if conn.is_null() {
        return false;
    }
    // SAFETY: caller guarantees `conn` is valid and live.
    match unsafe { &(*conn).payload } {
        XpcPayload::Connection { cancelled, .. } => *cancelled,
        _ => false,
    }
}

/// Returns whether the connection has been resumed.
///
/// # Safety
/// `conn` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_connection_is_resumed(conn: *const XpcObject) -> bool {
    if conn.is_null() {
        return false;
    }
    // SAFETY: caller guarantees `conn` is valid and live.
    match unsafe { &(*conn).payload } {
        XpcPayload::Connection { resumed, .. } => *resumed,
        _ => false,
    }
}

/// Delivers `XPC_ERROR_CONNECTION_INVALID` at most once to the connection's
/// event handler, if one is installed.
///
/// # Safety
/// `conn` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_connection_deliver_invalid(conn: *mut XpcObject) {
    if conn.is_null() {
        return;
    }
    // SAFETY: caller guarantees `conn` is valid and live.
    let (handler, ctx) = match unsafe { &mut (*conn).payload } {
        XpcPayload::Connection { invalid_delivered, event_handler, event_ctx, .. } => {
            if *invalid_delivered {
                return;
            }
            let Some(h) = *event_handler else {
                return;
            };
            *invalid_delivered = true;
            (h, *event_ctx)
        }
        _ => return,
    };
    handler(ctx, XPC_ERROR_CONNECTION_INVALID.as_ptr());
}

/// `xpc_connection_cancel(conn)`: marks `conn` as cancelled. If it is already
/// resumed, delivers `XPC_ERROR_CONNECTION_INVALID` once. A second cancel is a
/// no-op.
///
/// # Safety
/// `conn` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_connection_cancel(conn: *mut XpcObject) {
    if conn.is_null() {
        return;
    }
    // SAFETY: caller guarantees `conn` is valid and live.
    let should_deliver = match unsafe { &mut (*conn).payload } {
        XpcPayload::Connection { cancelled, resumed, .. } => {
            *cancelled = true;
            *resumed
        }
        _ => false,
    };
    if should_deliver {
        // SAFETY: `conn` is valid and live.
        unsafe { xpc_connection_deliver_invalid(conn) };
    }
}

/// `xpc_connection_resume(conn)`: marks `conn` as resumed. If it was cancelled
/// before resume, delivers `XPC_ERROR_CONNECTION_INVALID` once.
///
/// # Safety
/// `conn` must be NULL or a valid live `XpcObject`.
pub unsafe fn xpc_connection_resume(conn: *mut XpcObject) {
    if conn.is_null() {
        return;
    }
    // SAFETY: caller guarantees `conn` is valid and live.
    let should_deliver = match unsafe { &mut (*conn).payload } {
        XpcPayload::Connection { cancelled, resumed, .. } => {
            *resumed = true;
            *cancelled
        }
        _ => false,
    };
    if should_deliver {
        // SAFETY: `conn` is valid and live.
        unsafe { xpc_connection_deliver_invalid(conn) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::alloc::{Layout, alloc, dealloc};
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;
    use core::ffi::CStr;

    struct TestAlloc {
        live: usize,
        sizes: Vec<(usize, usize)>,
    }

    impl TestAlloc {
        fn new() -> Self {
            Self { live: 0, sizes: Vec::new() }
        }
    }

    impl Alloc for TestAlloc {
        fn alloc(&mut self, size: usize) -> *mut u8 {
            let n = size.max(1);
            let layout = Layout::from_size_align(n, 16).unwrap();
            // SAFETY: `n >= 1`, alignment 16 is a power of two.
            let p = unsafe { alloc(layout) };
            assert!(!p.is_null());
            self.live += 1;
            self.sizes.push((p as usize, n));
            p
        }

        fn free(&mut self, ptr: *mut u8) {
            if ptr.is_null() {
                return;
            }
            let pos =
                self.sizes.iter().position(|&(addr, _)| addr == ptr as usize).expect("double free or unknown pointer");
            let (_, n) = self.sizes.swap_remove(pos);
            let layout = Layout::from_size_align(n, 16).unwrap();
            // SAFETY: `ptr` was allocated with this exact layout.
            unsafe { dealloc(ptr, layout) };
            self.live -= 1;
        }
    }

    fn cstr_to_str(p: *const u8) -> &'static str {
        assert!(!p.is_null());
        // SAFETY: caller ensures `p` is a valid NUL-terminated UTF-8 string.
        unsafe { CStr::from_ptr(p.cast()).to_str().unwrap() }
    }

    #[test]
    fn types_and_singletons() {
        // SAFETY: static descriptors and singletons are always valid.
        unsafe {
            assert_eq!(cstr_to_str(xpc_type_get_name(&XPC_TYPE_DICTIONARY)), "dictionary");
            assert_eq!(cstr_to_str(xpc_type_get_name(&XPC_TYPE_ARRAY)), "array");
            assert_eq!(cstr_to_str(xpc_type_get_name(&XPC_TYPE_STRING)), "string");
            assert_eq!(cstr_to_str(xpc_type_get_name(&XPC_TYPE_INT64)), "int64");
            assert_eq!(cstr_to_str(xpc_type_get_name(&XPC_TYPE_UINT64)), "uint64");
            assert_eq!(cstr_to_str(xpc_type_get_name(&XPC_TYPE_BOOL)), "bool");
            assert_eq!(cstr_to_str(xpc_type_get_name(&XPC_TYPE_DATA)), "data");
            assert_eq!(cstr_to_str(xpc_type_get_name(&XPC_TYPE_NULL)), "null");
            assert_eq!(cstr_to_str(xpc_type_get_name(&XPC_TYPE_ERROR)), "error");
            assert_eq!(cstr_to_str(xpc_type_get_name(&XPC_TYPE_CONNECTION)), "connection");
            assert!(xpc_type_get_name(ptr::null()).is_null());

            // Shared immortal singletons.
            assert_eq!(xpc_bool_create(true), xpc_bool_create(true));
            assert_eq!(xpc_bool_create(false), xpc_bool_create(false));
            assert_ne!(xpc_bool_create(true), xpc_bool_create(false));
            assert!(xpc_bool_get_value(xpc_bool_create(true)));
            assert!(!xpc_bool_get_value(xpc_bool_create(false)));
            assert_eq!(xpc_null_create(), xpc_null_create());
            assert_eq!(xpc_get_type(xpc_null_create()), &XPC_TYPE_NULL);

            let err = XPC_ERROR_CONNECTION_INVALID.as_ptr();
            assert_eq!(xpc_get_type(err), &XPC_TYPE_ERROR);
            assert_eq!(cstr_to_str(xpc_error_get_description(err)), "Connection invalid");

            let mut a = TestAlloc::new();
            assert_eq!(xpc_retain(err), err);
            xpc_release(&mut a, err);
            xpc_release(&mut a, xpc_bool_create(true));
            xpc_release(&mut a, xpc_null_create());
            assert_eq!(a.live, 0);
        }
    }

    #[test]
    fn retain_release_1000_times() {
        let mut a = TestAlloc::new();
        // SAFETY: all objects created and released via `a`.
        unsafe {
            let s = xpc_string_create(&mut a, c"persist".as_ptr().cast());
            let i = xpc_int64_create(&mut a, 123);
            let d = xpc_dictionary_create_empty(&mut a);

            for obj in [s, i, d] {
                for _ in 0..1000 {
                    assert_eq!(xpc_retain(obj), obj);
                }
                for _ in 0..1000 {
                    xpc_release(&mut a, obj);
                }
            }

            assert_eq!(cstr_to_str(xpc_string_get_string_ptr(s)), "persist");
            assert_eq!(xpc_int64_get_value(i), 123);
            assert_eq!(xpc_dictionary_get_count(d), 0);

            xpc_release(&mut a, s);
            xpc_release(&mut a, i);
            xpc_release(&mut a, d);
        }
        assert_eq!(a.live, 0);
    }

    #[test]
    fn dictionary_int64_and_apply_200_keys() {
        let mut a = TestAlloc::new();
        // SAFETY: all objects created and released via `a`.
        unsafe {
            let dict = xpc_dictionary_create_empty(&mut a);
            let dict2 = xpc_dictionary_create_empty(&mut a);
            assert_ne!(dict, dict2);
            assert_eq!(xpc_get_type(dict), &XPC_TYPE_DICTIONARY);

            // Non-dictionary count is 0.
            let num = xpc_int64_create(&mut a, 0);
            assert_eq!(xpc_dictionary_get_count(num), 0);
            assert_eq!(xpc_dictionary_get_count(ptr::null()), 0);

            // Edge int64 values including 0 vs missing key.
            xpc_dictionary_set_int64(&mut a, dict, c"zero".as_ptr().cast(), 0);
            xpc_dictionary_set_int64(&mut a, dict, c"neg".as_ptr().cast(), -7);
            xpc_dictionary_set_int64(&mut a, dict, c"min".as_ptr().cast(), i64::MIN);
            xpc_dictionary_set_int64(&mut a, dict, c"max".as_ptr().cast(), i64::MAX);

            let zero_obj = xpc_dictionary_get_value(dict, c"zero".as_ptr().cast());
            assert!(!zero_obj.is_null());
            assert!(xpc_equal(zero_obj, num));
            assert!(xpc_dictionary_get_value(dict, c"missing".as_ptr().cast()).is_null());
            assert_eq!(xpc_dictionary_get_int64(dict, c"min".as_ptr().cast()), i64::MIN);
            assert_eq!(xpc_dictionary_get_int64(dict, c"max".as_ptr().cast()), i64::MAX);
            assert_eq!(xpc_dictionary_get_int64(dict, c"neg".as_ptr().cast()), -7);

            // Replacing with another type keeps count unchanged; NULL removes.
            xpc_dictionary_set_string(&mut a, dict, c"neg".as_ptr().cast(), c"seven".as_ptr().cast());
            assert_eq!(xpc_dictionary_get_count(dict), 4);
            assert_eq!(cstr_to_str(xpc_dictionary_get_string(dict, c"neg".as_ptr().cast())), "seven");
            xpc_dictionary_set_value(&mut a, dict, c"neg".as_ptr().cast(), ptr::null_mut());
            assert_eq!(xpc_dictionary_get_count(dict), 3);

            // 200 keys visited by apply; early stop returns false.
            let big = xpc_dictionary_create_empty(&mut a);
            for k in 0..200i64 {
                let key = format!("k_{k}\0");
                xpc_dictionary_set_int64(&mut a, big, key.as_ptr(), k);
            }
            assert_eq!(xpc_dictionary_get_count(big), 200);
            let mut visited = 0usize;
            let done = xpc_dictionary_apply(big, |_k, _v| {
                visited += 1;
                true
            });
            assert!(done);
            assert_eq!(visited, 200);

            let mut early = 0usize;
            let stopped = xpc_dictionary_apply(big, |_k, _v| {
                early += 1;
                early < 5
            });
            assert!(!stopped);
            assert_eq!(early, 5);

            // Copy is independent and equal.
            let copy = xpc_copy(&mut a, dict);
            assert_ne!(copy, dict);
            assert!(xpc_equal(dict, copy));
            xpc_dictionary_set_int64(&mut a, copy, c"extra".as_ptr().cast(), 1);
            assert!(!xpc_equal(dict, copy));

            xpc_release(&mut a, copy);
            xpc_release(&mut a, big);
            xpc_release(&mut a, num);
            xpc_release(&mut a, dict2);
            xpc_release(&mut a, dict);
        }
        assert_eq!(a.live, 0);
    }

    #[test]
    fn dictionary_string_copy_and_keys() {
        let mut a = TestAlloc::new();
        // SAFETY: all objects created and released via `a`.
        unsafe {
            let d = xpc_dictionary_create_empty(&mut a);

            // Mutating source buffer after set_string has no effect.
            let mut src = *b"hello\0";
            xpc_dictionary_set_string(&mut a, d, c"".as_ptr().cast(), src.as_ptr());
            src[0] = b'X';
            assert_eq!(src[0], b'X');
            let p1 = xpc_dictionary_get_string(d, c"".as_ptr().cast());
            let p2 = xpc_dictionary_get_string(d, c"".as_ptr().cast());
            assert_eq!(p1, p2);
            assert_eq!(cstr_to_str(p1), "hello");

            // Long 1000-char string and 299-char key.
            let long_val = String::from("v").repeat(1000) + "\0";
            let long_key = String::from("k").repeat(299) + "\0";
            xpc_dictionary_set_string(&mut a, d, long_key.as_ptr(), long_val.as_ptr());
            let obj = xpc_dictionary_get_value(d, long_key.as_ptr());
            assert_eq!(xpc_string_get_length(obj), 1000);
            assert_eq!(cstr_to_str(xpc_string_get_string_ptr(obj)), &long_val[..1000]);

            // Retained value survives creator release and outer dict release.
            let outer = xpc_dictionary_create_empty(&mut a);
            let inner = xpc_dictionary_create_empty(&mut a);
            xpc_dictionary_set_value(&mut a, outer, c"inner".as_ptr().cast(), inner);
            xpc_release(&mut a, outer);
            assert_eq!(xpc_dictionary_get_count(inner), 0);

            xpc_release(&mut a, inner);
            xpc_release(&mut a, d);
        }
        assert_eq!(a.live, 0);
    }

    #[test]
    fn connection_cancel_and_resume_delivers_invalid_once() {
        struct HandlerState {
            calls: usize,
            last: *mut XpcObject,
        }

        extern "C" fn on_event(ctx: *mut c_void, obj: *mut XpcObject) {
            // SAFETY: `ctx` points to our local `HandlerState`.
            let state = unsafe { &mut *ctx.cast::<HandlerState>() };
            state.calls += 1;
            state.last = obj;
        }

        let mut a = TestAlloc::new();
        let mut state = HandlerState { calls: 0, last: ptr::null_mut() };
        // SAFETY: `conn` and `state` live for the entire test.
        unsafe {
            let conn = xpc_connection_create_mach_service(
                &mut a,
                c"com.test.missing".as_ptr().cast(),
                XPC_CONNECTION_MACH_SERVICE_LISTENER,
            );
            assert_eq!(xpc_get_type(conn), &XPC_TYPE_CONNECTION);
            assert_eq!(cstr_to_str(xpc_connection_get_name(conn)), "com.test.missing");
            assert_eq!(xpc_connection_get_flags(conn), XPC_CONNECTION_MACH_SERVICE_LISTENER);
            assert!(!xpc_connection_is_cancelled(conn));
            assert!(!xpc_connection_is_resumed(conn));

            xpc_connection_set_event_handler(conn, Some(on_event), (&mut state as *mut HandlerState).cast());
            xpc_connection_cancel(conn);
            assert!(xpc_connection_is_cancelled(conn));
            assert_eq!(state.calls, 0);

            xpc_connection_resume(conn);
            assert!(xpc_connection_is_resumed(conn));
            assert_eq!(state.calls, 1);
            assert_eq!(state.last, XPC_ERROR_CONNECTION_INVALID.as_ptr());

            // Second cancel changes nothing.
            xpc_connection_cancel(conn);
            assert_eq!(state.calls, 1);

            xpc_release(&mut a, conn);
        }
        assert_eq!(a.live, 0);
    }
}
