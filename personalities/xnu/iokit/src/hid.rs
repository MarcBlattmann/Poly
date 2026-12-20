//! `IOHIDManager`, `IOHIDDevice`, `IOHIDElement`, and `IOHIDValue` exports.

use alloc::boxed::Box;
use core::ffi::c_void;
use poly_iokit::error::{
    IO_OBJECT_NULL, IOReturn, IoOptionBits, IoService, kIOReturnBadArgument, kIOReturnSuccess, kIOReturnUnsupported,
};
use poly_iokit::hid::{HidDeviceState, HidElementState, HidManagerState, HidValueState};

use crate::cf::{
    self, CFAllocatorRef, CFArrayRef, CFIndex, CFRunLoopRef, CFStringRef, CFTypeID, CFTypeRef, CfObjHeader, type_id,
};

#[repr(C)]
struct IOHIDManager {
    header: CfObjHeader,
    state: HidManagerState,
}

#[repr(C)]
struct IOHIDDevice {
    header: CfObjHeader,
    state: HidDeviceState,
}

#[repr(C)]
struct IOHIDElement {
    header: CfObjHeader,
    state: HidElementState,
    device: *const IOHIDDevice,
    parent: *const IOHIDElement,
}

#[repr(C)]
struct IOHIDValue {
    header: CfObjHeader,
    state: HidValueState,
    element: *const IOHIDElement,
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDCheckAccess(_request_type: u32) -> u32 {
    poly_iokit::hid::check_access()
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDManagerGetTypeID() -> CFTypeID {
    type_id::HID_MANAGER
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDManagerCreate(allocator: CFAllocatorRef, _options: IoOptionBits) -> *mut c_void {
    let obj = Box::new(IOHIDManager {
        header: CfObjHeader::new(type_id::HID_MANAGER, allocator),
        state: HidManagerState::default(),
    });
    Box::into_raw(obj) as *mut c_void
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDManagerOpen(manager: *mut c_void, _options: IoOptionBits) -> IOReturn {
    if manager.is_null() {
        return kIOReturnBadArgument;
    }
    // SAFETY: caller passed a live `IOHIDManagerRef`.
    unsafe { (*(manager as *mut IOHIDManager)).state.opened = true };
    kIOReturnSuccess
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDManagerClose(manager: *mut c_void, _options: IoOptionBits) -> IOReturn {
    if manager.is_null() {
        return kIOReturnBadArgument;
    }
    // SAFETY: caller passed a live `IOHIDManagerRef`.
    unsafe { (*(manager as *mut IOHIDManager)).state.opened = false };
    kIOReturnSuccess
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDManagerSetDeviceMatchingMultiple(_manager: *mut c_void, _multiple: CFArrayRef) {}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDManagerScheduleWithRunLoop(
    manager: *mut c_void,
    _run_loop: CFRunLoopRef,
    _run_loop_mode: CFStringRef,
) {
    if !manager.is_null() {
        // SAFETY: caller passed a live `IOHIDManagerRef`.
        unsafe { (*(manager as *mut IOHIDManager)).state.scheduled = true };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDManagerUnscheduleFromRunLoop(
    manager: *mut c_void,
    _run_loop: CFRunLoopRef,
    _run_loop_mode: CFStringRef,
) {
    if !manager.is_null() {
        // SAFETY: caller passed a live `IOHIDManagerRef`.
        unsafe { (*(manager as *mut IOHIDManager)).state.scheduled = false };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDManagerRegisterDeviceMatchingCallback(
    _manager: *mut c_void,
    _callback: *const c_void,
    _context: *mut c_void,
) {
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDManagerRegisterDeviceRemovalCallback(
    _manager: *mut c_void,
    _callback: *const c_void,
    _context: *mut c_void,
) {
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDManagerRegisterInputValueCallback(
    _manager: *mut c_void,
    _callback: *const c_void,
    _context: *mut c_void,
) {
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDDeviceCreate(allocator: CFAllocatorRef, service: IoService) -> *mut c_void {
    let obj = Box::new(IOHIDDevice {
        header: CfObjHeader::new(type_id::HID_DEVICE, allocator),
        state: HidDeviceState::new(service),
    });
    Box::into_raw(obj) as *mut c_void
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDDeviceGetService(device: *const c_void) -> IoService {
    if device.is_null() {
        return IO_OBJECT_NULL;
    }
    // SAFETY: caller passed a live `IOHIDDeviceRef`.
    unsafe { (*(device as *const IOHIDDevice)).state.service }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDDeviceOpen(device: *mut c_void, _options: IoOptionBits) -> IOReturn {
    if device.is_null() {
        return kIOReturnBadArgument;
    }
    // SAFETY: caller passed a live `IOHIDDeviceRef`.
    unsafe { (*(device as *mut IOHIDDevice)).state.opened = true };
    kIOReturnSuccess
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDDeviceClose(device: *mut c_void, _options: IoOptionBits) -> IOReturn {
    if device.is_null() {
        return kIOReturnBadArgument;
    }
    // SAFETY: caller passed a live `IOHIDDeviceRef`.
    unsafe { (*(device as *mut IOHIDDevice)).state.opened = false };
    kIOReturnSuccess
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDDeviceGetProperty(device: *const c_void, key: CFStringRef) -> CFTypeRef {
    if device.is_null() {
        return core::ptr::null();
    }
    let Some(key_str) = cf::read_cf_string(key) else {
        return core::ptr::null();
    };
    // SAFETY: caller passed a live `IOHIDDeviceRef`.
    let service = unsafe { (*(device as *const IOHIDDevice)).state.service };
    crate::with_state(|s| {
        let Some(id) = s.handles.entry_id(service) else {
            return core::ptr::null();
        };
        let Some(val) = s.registry.property(id, &key_str) else {
            return core::ptr::null();
        };
        cf::property_to_cf(core::ptr::null(), val)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDDeviceCopyMatchingElements(
    _device: *const c_void,
    _matching: CFTypeRef,
    _options: IoOptionBits,
) -> CFArrayRef {
    cf::new_mutable_array(core::ptr::null())
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDDeviceGetReport(
    _device: *mut c_void,
    _report_type: u32,
    _report_id: CFIndex,
    _report: *mut u8,
    _report_length: *mut CFIndex,
) -> IOReturn {
    kIOReturnUnsupported
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDDeviceSetReport(
    _device: *mut c_void,
    _report_type: u32,
    _report_id: CFIndex,
    _report: *const u8,
    _report_length: CFIndex,
) -> IOReturn {
    kIOReturnUnsupported
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDDeviceRegisterInputReportCallback(
    _device: *mut c_void,
    _report: *mut u8,
    _report_length: CFIndex,
    _callback: *const c_void,
    _context: *mut c_void,
) {
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDDeviceScheduleWithRunLoop(
    device: *mut c_void,
    _run_loop: CFRunLoopRef,
    _run_loop_mode: CFStringRef,
) {
    if !device.is_null() {
        // SAFETY: caller passed a live `IOHIDDeviceRef`.
        unsafe { (*(device as *mut IOHIDDevice)).state.scheduled = true };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDDeviceUnscheduleFromRunLoop(
    device: *mut c_void,
    _run_loop: CFRunLoopRef,
    _run_loop_mode: CFStringRef,
) {
    if !device.is_null() {
        // SAFETY: caller passed a live `IOHIDDeviceRef`.
        unsafe { (*(device as *mut IOHIDDevice)).state.scheduled = false };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDElementGetDevice(element: *const c_void) -> *const c_void {
    if element.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passed a live `IOHIDElementRef`.
    unsafe { (*(element as *const IOHIDElement)).device as *const c_void }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDElementGetParent(element: *const c_void) -> *const c_void {
    if element.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passed a live `IOHIDElementRef`.
    unsafe { (*(element as *const IOHIDElement)).parent as *const c_void }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDElementGetType(element: *const c_void) -> u32 {
    if element.is_null() {
        return 0;
    }
    // SAFETY: caller passed a live `IOHIDElementRef`.
    unsafe { (*(element as *const IOHIDElement)).state.element_type }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDElementGetUsagePage(element: *const c_void) -> u32 {
    if element.is_null() {
        return 0;
    }
    // SAFETY: caller passed a live `IOHIDElementRef`.
    unsafe { (*(element as *const IOHIDElement)).state.usage_page }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDElementGetUsage(element: *const c_void) -> u32 {
    if element.is_null() {
        return 0;
    }
    // SAFETY: caller passed a live `IOHIDElementRef`.
    unsafe { (*(element as *const IOHIDElement)).state.usage }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDElementGetReportID(element: *const c_void) -> u32 {
    if element.is_null() {
        return 0;
    }
    // SAFETY: caller passed a live `IOHIDElementRef`.
    unsafe { (*(element as *const IOHIDElement)).state.report_id }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDElementGetReportSize(element: *const c_void) -> u32 {
    if element.is_null() {
        return 0;
    }
    // SAFETY: caller passed a live `IOHIDElementRef`.
    unsafe { (*(element as *const IOHIDElement)).state.report_size }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDElementGetLogicalMin(element: *const c_void) -> CFIndex {
    if element.is_null() {
        return 0;
    }
    // SAFETY: caller passed a live `IOHIDElementRef`.
    unsafe { (*(element as *const IOHIDElement)).state.logical_min }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDElementGetLogicalMax(element: *const c_void) -> CFIndex {
    if element.is_null() {
        return 0;
    }
    // SAFETY: caller passed a live `IOHIDElementRef`.
    unsafe { (*(element as *const IOHIDElement)).state.logical_max }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDValueGetElement(value: *const c_void) -> *const c_void {
    if value.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passed a live `IOHIDValueRef`.
    unsafe { (*(value as *const IOHIDValue)).element as *const c_void }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDValueGetIntegerValue(value: *const c_void) -> CFIndex {
    if value.is_null() {
        return 0;
    }
    // SAFETY: caller passed a live `IOHIDValueRef`.
    unsafe { (*(value as *const IOHIDValue)).state.integer_value }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDValueGetLength(value: *const c_void) -> CFIndex {
    if value.is_null() {
        return 0;
    }
    // SAFETY: caller passed a live `IOHIDValueRef`.
    unsafe { (*(value as *const IOHIDValue)).state.length }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOHIDValueGetBytePtr(value: *const c_void) -> *const u8 {
    if value.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passed a live `IOHIDValueRef`.
    unsafe { (*(value as *const IOHIDValue)).state.bytes.as_ptr() }
}
