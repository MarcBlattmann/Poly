//! Power management assertions, CPU power status, power source info, and
//! system power notification exports.

use core::ffi::c_void;
use poly_iokit::error::{IO_OBJECT_NULL, IOReturn, IoConnect, kIOReturnBadArgument, kIOReturnSuccess};
use poly_iokit::power::{CpuPowerStatus, PowerSourceDesc};

use crate::cf::{self, CFArrayRef, CFDictionaryRef, CFRunLoopSourceRef, CFStringRef, CFTypeRef};
use crate::with_state;

#[unsafe(no_mangle)]
pub extern "C" fn IOAllowPowerChange(_kernel_port: IoConnect, _notification_id: isize) -> IOReturn {
    kIOReturnSuccess
}

#[unsafe(no_mangle)]
pub extern "C" fn IORegisterForSystemPower(
    _refcon: *mut c_void,
    the_port_ref: *mut *mut c_void,
    _callback: *const c_void,
    notifier: *mut u32,
) -> IoConnect {
    let port = crate::io::IONotificationPortCreate(0);
    if !the_port_ref.is_null() {
        // SAFETY: non-null out pointer.
        unsafe { *the_port_ref = port };
    }
    let root = with_state(|s| s.handles.create_connect(5, 0));
    if !notifier.is_null() {
        // SAFETY: non-null out pointer.
        unsafe { *notifier = root };
    }
    root
}

#[unsafe(no_mangle)]
pub extern "C" fn IODeregisterForSystemPower(notifier: *mut u32) -> IOReturn {
    if notifier.is_null() {
        return kIOReturnBadArgument;
    }
    // SAFETY: non-null pointer.
    let h = unsafe { *notifier };
    if h != IO_OBJECT_NULL {
        with_state(|s| {
            let _ = s.handles.close_connect(h);
        });
        // SAFETY: non-null pointer.
        unsafe { *notifier = IO_OBJECT_NULL };
    }
    kIOReturnSuccess
}

#[unsafe(no_mangle)]
pub extern "C" fn IOPMAssertionCreateWithName(
    assertion_type: CFStringRef,
    _level: u32,
    assertion_name: CFStringRef,
    assertion_id: *mut u32,
) -> IOReturn {
    if assertion_id.is_null() {
        return kIOReturnBadArgument;
    }
    let ty = cf::read_cf_string(assertion_type).unwrap_or_default();
    let name = cf::read_cf_string(assertion_name).unwrap_or_default();
    let (rc, id) = with_state(|s| s.power.create_assertion(&ty, &name));
    // SAFETY: non-null out pointer.
    unsafe { *assertion_id = id };
    rc
}

#[unsafe(no_mangle)]
pub extern "C" fn IOPMAssertionRelease(assertion_id: u32) -> IOReturn {
    with_state(|s| s.power.release_assertion(assertion_id))
}

fn dict_set_i32(dict: *mut c_void, key: &str, value: i32) {
    let ck = cf::cf_string(core::ptr::null(), key);
    // SAFETY: valid stack pointer for `CFNumberCreate`.
    let cv = unsafe {
        cf::CFNumberCreate(core::ptr::null(), cf::K_CF_NUMBER_SINT32_TYPE, (&raw const value) as *const c_void)
    };
    // SAFETY: valid mutable dictionary, key, and value.
    unsafe { cf::CFDictionarySetValue(dict, ck, cv) };
    // SAFETY: dictionary retained both key and value.
    unsafe {
        cf::CFRelease(ck);
        cf::CFRelease(cv);
    }
}

fn dict_set_str(dict: *mut c_void, key: &str, value: &str) {
    let ck = cf::cf_string(core::ptr::null(), key);
    let cv = cf::cf_string(core::ptr::null(), value);
    // SAFETY: valid mutable dictionary, key, and value.
    unsafe { cf::CFDictionarySetValue(dict, ck, cv) };
    // SAFETY: dictionary retained both key and value.
    unsafe {
        cf::CFRelease(ck);
        cf::CFRelease(cv);
    }
}

fn dict_set_bool(dict: *mut c_void, key: &str, value: bool) {
    let ck = cf::cf_string(core::ptr::null(), key);
    // SAFETY: reading exported immortal CoreFoundation boolean constants.
    let cv = unsafe { if value { cf::kCFBooleanTrue } else { cf::kCFBooleanFalse } };
    // SAFETY: valid mutable dictionary, key, and value.
    unsafe { cf::CFDictionarySetValue(dict, ck, cv) };
    // SAFETY: dictionary retained key.
    unsafe { cf::CFRelease(ck) };
}

#[unsafe(no_mangle)]
pub extern "C" fn IOPMCopyCPUPowerStatus(cpu_power_status: *mut CFDictionaryRef) -> IOReturn {
    if cpu_power_status.is_null() {
        return kIOReturnBadArgument;
    }
    let st = CpuPowerStatus::nominal();
    let dict = cf::new_mutable_dict(core::ptr::null());
    dict_set_i32(dict, "CPU_Speed_Limit", st.processor_speed_limit);
    dict_set_i32(dict, "CPU_Available_CPUs", st.processor_available_count);
    dict_set_i32(dict, "CPU_Scheduler_Limit", st.scheduler_limit);
    dict_set_i32(dict, "Thermal_Warning_Level", st.thermal_warning_level);
    // SAFETY: non-null out pointer.
    unsafe { *cpu_power_status = dict };
    kIOReturnSuccess
}

fn build_power_source_dict() -> *mut c_void {
    let ps = PowerSourceDesc::default_ac();
    let dict = cf::new_mutable_dict(core::ptr::null());
    dict_set_str(dict, "Name", ps.name);
    dict_set_str(dict, "Type", ps.source_type);
    dict_set_str(dict, "Power Source State", ps.state);
    dict_set_bool(dict, "Is Present", ps.is_present);
    dict_set_bool(dict, "Is Charging", ps.is_charging);
    dict_set_bool(dict, "Is Charged", ps.is_charged);
    dict_set_i32(dict, "Current Capacity", ps.current_capacity);
    dict_set_i32(dict, "Max Capacity", ps.max_capacity);
    dict_set_i32(dict, "Time to Empty", ps.time_to_empty);
    dict_set_i32(dict, "Time to Full Charge", ps.time_to_full);
    dict
}

#[unsafe(no_mangle)]
pub extern "C" fn IOPSCopyPowerSourcesInfo() -> CFTypeRef {
    let arr = cf::new_mutable_array(core::ptr::null());
    let dict = build_power_source_dict();
    // SAFETY: valid mutable array and dictionary.
    unsafe { cf::CFArrayAppendValue(arr, dict) };
    // SAFETY: array retained dict.
    unsafe { cf::CFRelease(dict) };
    arr
}

#[unsafe(no_mangle)]
pub extern "C" fn IOPSCopyPowerSourcesList(blob: CFTypeRef) -> CFArrayRef {
    if !blob.is_null() {
        // SAFETY: returning a retained copy of the power sources array.
        return unsafe { cf::CFRetain(blob) };
    }
    cf::new_mutable_array(core::ptr::null())
}

#[unsafe(no_mangle)]
pub extern "C" fn IOPSGetPowerSourceDescription(_blob: CFTypeRef, ps: CFTypeRef) -> CFDictionaryRef {
    ps
}

#[unsafe(no_mangle)]
pub extern "C" fn IOPSNotificationCreateRunLoopSource(
    _callback: *const c_void,
    _context: *mut c_void,
) -> CFRunLoopSourceRef {
    let mut ctx = [0usize; 10];
    // SAFETY: valid zeroed version-0 `CFRunLoopSourceContext` (10 words).
    unsafe { cf::CFRunLoopSourceCreate(core::ptr::null(), 0, ctx.as_mut_ptr().cast()) }
}
