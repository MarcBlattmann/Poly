//! `Authorization*` exports backed by [`poly_mac_security::Authorization`].

use core::ffi::{c_char, c_void};
use poly_mac_security::Authorization;
use poly_mac_security::error::{ERR_AUTHORIZATION_INVALID_POINTER, ERR_AUTHORIZATION_SUCCESS};

#[unsafe(no_mangle)]
pub extern "C" fn AuthorizationCreate(
    _rights: *const c_void,
    _environment: *const c_void,
    _flags: u32,
    auth_out: *mut *mut c_void,
) -> i32 {
    if auth_out.is_null() {
        return ERR_AUTHORIZATION_INVALID_POINTER;
    }
    let ptr = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(Authorization::new())).cast::<c_void>();
    // SAFETY: Caller passed a valid out pointer.
    unsafe { *auth_out = ptr };
    ERR_AUTHORIZATION_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn AuthorizationCopyRights(
    _auth: *mut c_void,
    _rights: *const c_void,
    _environment: *const c_void,
    _flags: u32,
    _authorized_rights: *mut *mut c_void,
) -> i32 {
    ERR_AUTHORIZATION_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn AuthorizationFree(auth: *mut c_void, _flags: u32) -> i32 {
    if !auth.is_null() {
        // SAFETY: Pointer came from `AuthorizationCreate`.
        unsafe { drop(alloc::boxed::Box::from_raw(auth.cast::<Authorization>())) };
    }
    ERR_AUTHORIZATION_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn AuthorizationRightGet(_right_name: *const c_char, right_def_out: *mut *const c_void) -> i32 {
    if !right_def_out.is_null() {
        // SAFETY: Caller passed a valid out pointer.
        unsafe { *right_def_out = core::ptr::null() };
    }
    ERR_AUTHORIZATION_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn AuthorizationRightSet(
    auth: *mut c_void,
    right_name: *const c_char,
    _right_def: *const c_void,
    _description_key: *const c_void,
    _bundle: *const c_void,
    _locale_table_name: *const c_void,
) -> i32 {
    if !auth.is_null() && !right_name.is_null() {
        // SAFETY: `right_name` is a NUL-terminated C string per the API contract.
        if let Ok(name) = unsafe { core::ffi::CStr::from_ptr(right_name) }.to_str() {
            // SAFETY: `auth` came from `AuthorizationCreate`.
            let ctx = unsafe { &mut *auth.cast::<Authorization>() };
            return ctx.set_right(name, alloc::vec::Vec::new());
        }
    }
    ERR_AUTHORIZATION_SUCCESS
}
