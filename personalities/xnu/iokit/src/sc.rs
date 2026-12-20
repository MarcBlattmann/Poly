//! Minimal `SCDynamicStore*` / `SCError` exports re-exported by
//! `IOKit.framework` so `IOKit` stays self-contained and only links
//! `libSystem.B.dylib` and `CoreFoundation`.

use alloc::boxed::Box;
use core::ffi::c_void;

use crate::cf::{
    self, Boolean, CFAllocatorRef, CFArrayRef, CFRunLoopSourceRef, CFStringRef, CFTypeRef, CfObjHeader, type_id,
};
use crate::with_state;

#[repr(C)]
struct SCDynamicStore {
    header: CfObjHeader,
}

#[unsafe(no_mangle)]
pub extern "C" fn SCDynamicStoreCreate(
    allocator: CFAllocatorRef,
    _name: CFStringRef,
    _callout: *const c_void,
    _context: *mut c_void,
) -> *mut c_void {
    with_state(|s| s.dynstore.last_error = 0);
    let obj = Box::new(SCDynamicStore { header: CfObjHeader::new(type_id::SC_DYNAMIC_STORE, allocator) });
    Box::into_raw(obj) as *mut c_void
}

#[unsafe(no_mangle)]
pub extern "C" fn SCDynamicStoreCopyValue(_store: *const c_void, _key: CFStringRef) -> CFTypeRef {
    with_state(|s| s.dynstore.last_error = 0);
    core::ptr::null()
}

#[unsafe(no_mangle)]
pub extern "C" fn SCDynamicStoreSetNotificationKeys(
    store: *mut c_void,
    _keys: CFArrayRef,
    _patterns: CFArrayRef,
) -> Boolean {
    if store.is_null() {
        return 0;
    }
    with_state(|s| s.dynstore.last_error = 0);
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn SCDynamicStoreCreateRunLoopSource(
    allocator: CFAllocatorRef,
    store: *const c_void,
    order: isize,
) -> CFRunLoopSourceRef {
    if store.is_null() {
        return core::ptr::null();
    }
    with_state(|s| s.dynstore.last_error = 0);
    // SAFETY: creating a minimal run loop source with null context.
    unsafe { cf::CFRunLoopSourceCreate(allocator, order, core::ptr::null_mut()) }
}

#[unsafe(no_mangle)]
pub extern "C" fn SCError() -> i32 {
    with_state(|s| s.dynstore.last_error)
}
