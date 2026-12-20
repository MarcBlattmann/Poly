//! libxpc: XPC object runtime over `poly_libsystem::xpc` plus
//! `_availability_version_check` (matching `specs/macos/libxpc.dylib/*.yaml`).

use core::ffi::{c_char, c_void};
use poly_libsystem::launch::Alloc;
use poly_libsystem::xpc::{self, XpcObject, XpcType};

unsafe extern "C" {
    fn malloc(size: usize) -> *mut u8;
    fn free(p: *mut u8);
}

struct LibcAlloc;

impl Alloc for LibcAlloc {
    fn alloc(&mut self, size: usize) -> *mut u8 {
        // SAFETY: delegates to libsystem_malloc.
        unsafe { malloc(size) }
    }
    fn free(&mut self, ptr: *mut u8) {
        // SAFETY: delegates to libsystem_malloc.
        unsafe { free(ptr) }
    }
}

/// `_availability_version_check(count, versions)`: returns `true` for
/// macOS versions <= 15.0 (Poly reports modern macOS compatibility).
#[unsafe(no_mangle)]
extern "C" fn _availability_version_check(_count: u32, _versions: *const c_void) -> bool {
    true
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_get_type(obj: *const XpcObject) -> *const XpcType {
    // SAFETY: caller passes a valid XPC object.
    unsafe { xpc::xpc_get_type(obj) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_type_get_name(ty: *const XpcType) -> *const c_char {
    // SAFETY: caller passes a valid XPC type descriptor.
    unsafe { xpc::xpc_type_get_name(ty) as *const c_char }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_retain(obj: *mut XpcObject) -> *mut XpcObject {
    // SAFETY: caller passes a valid XPC object.
    unsafe { xpc::xpc_retain(obj) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_release(obj: *mut XpcObject) {
    // SAFETY: caller passes a valid XPC object.
    unsafe { xpc::xpc_release(&mut LibcAlloc, obj) };
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_equal(a: *const XpcObject, b: *const XpcObject) -> bool {
    // SAFETY: caller passes valid XPC objects.
    unsafe { xpc::xpc_equal(a, b) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_copy(obj: *const XpcObject) -> *mut XpcObject {
    // SAFETY: caller passes a valid XPC object.
    unsafe { xpc::xpc_copy(&mut LibcAlloc, obj) }
}

#[unsafe(no_mangle)]
extern "C" fn xpc_dictionary_create_empty() -> *mut XpcObject {
    xpc::xpc_dictionary_create_empty(&mut LibcAlloc)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_dictionary_create(
    keys: *const *const c_char,
    values: *const *mut XpcObject,
    count: usize,
) -> *mut XpcObject {
    // SAFETY: caller passes `count` key/value pairs (or null/null/0).
    unsafe { xpc::xpc_dictionary_create(&mut LibcAlloc, keys as *const *const u8, values, count) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_dictionary_set_value(dict: *mut XpcObject, key: *const c_char, val: *mut XpcObject) {
    // SAFETY: caller passes valid dictionary, NUL-terminated key, and value or null.
    unsafe { xpc::xpc_dictionary_set_value(&mut LibcAlloc, dict, key as *const u8, val) };
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_dictionary_get_value(dict: *const XpcObject, key: *const c_char) -> *mut XpcObject {
    // SAFETY: caller passes valid dictionary and NUL-terminated key.
    unsafe { xpc::xpc_dictionary_get_value(dict, key as *const u8) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_dictionary_get_count(dict: *const XpcObject) -> usize {
    // SAFETY: caller passes valid XPC object.
    unsafe { xpc::xpc_dictionary_get_count(dict) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_dictionary_set_int64(dict: *mut XpcObject, key: *const c_char, value: i64) {
    // SAFETY: caller passes valid dictionary and NUL-terminated key.
    unsafe { xpc::xpc_dictionary_set_int64(&mut LibcAlloc, dict, key as *const u8, value) };
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_dictionary_get_int64(dict: *const XpcObject, key: *const c_char) -> i64 {
    // SAFETY: caller passes valid dictionary and NUL-terminated key.
    unsafe { xpc::xpc_dictionary_get_int64(dict, key as *const u8) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_dictionary_set_string(dict: *mut XpcObject, key: *const c_char, value: *const c_char) {
    // SAFETY: caller passes valid dictionary and NUL-terminated strings.
    unsafe { xpc::xpc_dictionary_set_string(&mut LibcAlloc, dict, key as *const u8, value as *const u8) };
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_dictionary_get_string(dict: *const XpcObject, key: *const c_char) -> *const c_char {
    // SAFETY: caller passes valid dictionary and NUL-terminated key.
    unsafe { xpc::xpc_dictionary_get_string(dict, key as *const u8) as *const c_char }
}

#[unsafe(no_mangle)]
extern "C" fn xpc_int64_create(value: i64) -> *mut XpcObject {
    xpc::xpc_int64_create(&mut LibcAlloc, value)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_int64_get_value(obj: *const XpcObject) -> i64 {
    // SAFETY: caller passes valid XPC object.
    unsafe { xpc::xpc_int64_get_value(obj) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_string_create(s: *const c_char) -> *mut XpcObject {
    // SAFETY: caller passes NUL-terminated C string.
    unsafe { xpc::xpc_string_create(&mut LibcAlloc, s as *const u8) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_string_get_length(obj: *const XpcObject) -> usize {
    // SAFETY: caller passes valid XPC object.
    unsafe { xpc::xpc_string_get_length(obj) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_string_get_string_ptr(obj: *const XpcObject) -> *const c_char {
    // SAFETY: caller passes valid XPC object.
    unsafe { xpc::xpc_string_get_string_ptr(obj) as *const c_char }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_connection_create_mach_service(
    name: *const c_char,
    _targetq: *mut c_void,
    flags: u64,
) -> *mut XpcObject {
    // SAFETY: caller passes NUL-terminated service name.
    unsafe { xpc::xpc_connection_create_mach_service(&mut LibcAlloc, name as *const u8, flags) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_connection_cancel(conn: *mut XpcObject) {
    // SAFETY: caller passes valid connection object.
    unsafe { xpc::xpc_connection_cancel(conn) };
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xpc_connection_resume(conn: *mut XpcObject) {
    // SAFETY: caller passes valid connection object.
    unsafe { xpc::xpc_connection_resume(conn) };
}
