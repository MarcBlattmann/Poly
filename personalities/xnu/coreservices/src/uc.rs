//! `CarbonCore.framework` shims (`UCKeyTranslate`, `CSCopyMachineName`, `Gestalt`, `_CSCheckFixDisable`).

use core::ffi::c_void;
use poly_coreservices::{misc, unicode};

use crate::cf::{self, Ref};

/// # Safety
/// `dead_key_state`, `actual_string_length`, and `unicode_string` must be null
/// or valid writable pointers of the specified lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn UCKeyTranslate(
    _key_layout_ptr: *const c_void,
    virtual_key_code: u16,
    _key_action: u16,
    modifier_key_state: u32,
    _keyboard_type: u32,
    _key_translate_options: u32,
    dead_key_state: *mut u32,
    max_string_length: usize,
    actual_string_length: *mut usize,
    unicode_string: *mut u16,
) -> i32 {
    let out = if unicode_string.is_null() || max_string_length == 0 {
        &mut [][..]
    } else {
        // SAFETY: Caller guarantees `unicode_string` is writable for `max_string_length` UTF-16 units.
        unsafe { core::slice::from_raw_parts_mut(unicode_string, max_string_length) }
    };
    let (written, new_dead_key) = unicode::translate_key(virtual_key_code, modifier_key_state, out);
    // SAFETY: Out pointers are checked non-null before writing.
    unsafe {
        if !dead_key_state.is_null() {
            *dead_key_state = new_dead_key;
        }
        if !actual_string_length.is_null() {
            *actual_string_length = written;
        }
    }
    unicode::NO_ERR
}

/// Returns a newly retained `CFStringRef` with the virtual Mac's display name.
#[unsafe(no_mangle)]
pub extern "C" fn CSCopyMachineName() -> Ref {
    cf::make_string(misc::machine_name())
}

/// # Safety
/// `response` must be null or a valid writable pointer to `i32`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Gestalt(selector: u32, response: *mut i32) -> i16 {
    match misc::gestalt(selector) {
        Some(value) => {
            if !response.is_null() {
                // SAFETY: `response` is non-null and writable per the contract.
                unsafe { *response = value };
            }
            0
        }
        None => misc::GESTALT_UNDEF_SELECTOR_ERR,
    }
}

/// Private SPI used to disable CarbonCore compatibility checks.
#[unsafe(no_mangle)]
pub extern "C" fn _CSCheckFixDisable() -> u8 {
    0
}
