//! Thin shim for `ForceFeedback.framework` (9 Chrome x86_64 imports).

use core::ffi::c_void;
use poly_mac_extra::misc::{
    FF_OK, FFERR_GENERIC, FFERR_NOINTERFACE, FFERR_UNSUPPORTED, is_force_feedback_device,
};

#[unsafe(no_mangle)]
pub extern "C" fn FFIsForceFeedback(hid_device: u32) -> i32 {
    if is_force_feedback_device(hid_device) { FF_OK } else { FFERR_NOINTERFACE }
}

#[unsafe(no_mangle)]
pub extern "C" fn FFCreateDevice(hid_device: u32, device_ref: *mut *mut c_void) -> i32 {
    let _ = hid_device;
    if !device_ref.is_null() {
        // SAFETY: checked non-null out pointer.
        unsafe { *device_ref = core::ptr::null_mut() };
    }
    FFERR_NOINTERFACE
}

#[unsafe(no_mangle)]
pub extern "C" fn FFReleaseDevice(_device_ref: *mut c_void) -> i32 {
    FF_OK
}

#[unsafe(no_mangle)]
pub extern "C" fn FFDeviceGetForceFeedbackCapabilities(
    _device_ref: *mut c_void,
    _capabilities: *mut c_void,
) -> i32 {
    FFERR_UNSUPPORTED
}

#[unsafe(no_mangle)]
pub extern "C" fn FFDeviceCreateEffect(
    _device_ref: *mut c_void,
    _uuid_ref: *const c_void,
    _effect_def: *const c_void,
    effect_ref: *mut *mut c_void,
) -> i32 {
    if !effect_ref.is_null() {
        // SAFETY: checked non-null out pointer.
        unsafe { *effect_ref = core::ptr::null_mut() };
    }
    FFERR_UNSUPPORTED
}

#[unsafe(no_mangle)]
pub extern "C" fn FFDeviceReleaseEffect(_device_ref: *mut c_void, _effect_ref: *mut c_void) -> i32 {
    FF_OK
}

#[unsafe(no_mangle)]
pub extern "C" fn FFEffectSetParameters(
    _effect_ref: *mut c_void,
    _effect: *const c_void,
    _flags: u32,
) -> i32 {
    FFERR_GENERIC
}

#[unsafe(no_mangle)]
pub extern "C" fn FFEffectStart(_effect_ref: *mut c_void, _iterations: u32, _flags: u32) -> i32 {
    FFERR_GENERIC
}

#[unsafe(no_mangle)]
pub extern "C" fn FFEffectStop(_effect_ref: *mut c_void) -> i32 {
    FF_OK
}
