//! I/O Registry, service matching, object lifecycle, user-client connections,
//! and notification ports.

use alloc::vec::Vec;
use core::ffi::{c_char, c_void};
use poly_iokit::error::{
    IO_OBJECT_NULL, IoConnect, IoIterator, IoObject, IoOptionBits, IoRegistryEntry, IoService, KernReturn,
    MACH_SEND_INVALID_DEST, MachPort, kIORegistryIterateRecursively, kIOReturnBadArgument, kIOReturnSuccess,
    kIOReturnUnsupported,
};
use poly_iokit::{IoKitState, Registry};

use crate::cf::{self, Boolean, CFAllocatorRef, CFMutableDictionaryRef, CFRunLoopSourceRef, CFStringRef, CFTypeRef};
use crate::with_state;

/// Exported default main port constant (`0`).
#[allow(non_upper_case_globals)]
#[unsafe(no_mangle)]
pub static kIOMainPortDefault: MachPort = 0;

/// Helper: read a NUL-terminated C string safely.
fn c_str_to_str<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: caller contract provides a valid NUL-terminated C string.
    let cstr = unsafe { core::ffi::CStr::from_ptr(ptr) };
    cstr.to_str().ok()
}

/// Resolves a matching dictionary into matching registry entry IDs.
fn match_entries(state: &IoKitState, matching: CFTypeRef) -> Vec<u64> {
    if matching.is_null() {
        return Vec::new();
    }
    // SAFETY: verify `matching` is a CFDictionary before calling `CFDictionaryGetValue`.
    let is_dict = unsafe { cf::CFGetTypeID(matching) == cf::CFDictionaryGetTypeID() };
    if !is_dict {
        return Vec::new();
    }

    let k_class = cf::cf_string(core::ptr::null(), "IOProviderClass");
    // SAFETY: valid dictionary and key.
    let v_class = unsafe { cf::CFDictionaryGetValue(matching, k_class) };
    // SAFETY: releasing temporary key we created.
    unsafe { cf::CFRelease(k_class) };
    if let Some(class_name) = cf::read_cf_string(v_class) {
        return state.registry.match_class(&class_name);
    }

    let k_id = cf::cf_string(core::ptr::null(), "IORegistryEntryID");
    // SAFETY: valid dictionary and key.
    let v_id = unsafe { cf::CFDictionaryGetValue(matching, k_id) };
    // SAFETY: releasing temporary key we created.
    unsafe { cf::CFRelease(k_id) };
    if let Some(entry_id) = cf::read_cf_i64(v_id) {
        return state.registry.match_entry_id(entry_id as u64);
    }

    let k_bsd = cf::cf_string(core::ptr::null(), "IOBSDName");
    // SAFETY: valid dictionary and key.
    let v_bsd = unsafe { cf::CFDictionaryGetValue(matching, k_bsd) };
    // SAFETY: releasing temporary key we created.
    unsafe { cf::CFRelease(k_bsd) };
    if let Some(bsd_name) = cf::read_cf_string(v_bsd) {
        return state.registry.match_bsd_name(&bsd_name);
    }

    Vec::new()
}

/// Returns a new mutable dictionary with `IOProviderClass = name`.
#[unsafe(no_mangle)]
pub extern "C" fn IOServiceMatching(name: *const c_char) -> CFMutableDictionaryRef {
    let name_str = c_str_to_str(name).unwrap_or("");
    let dict = cf::new_mutable_dict(core::ptr::null());
    let key = cf::cf_string(core::ptr::null(), "IOProviderClass");
    let val = cf::cf_string(core::ptr::null(), name_str);
    // SAFETY: valid mutable dictionary, key, and value.
    unsafe { cf::CFDictionarySetValue(dict, key, val) };
    // SAFETY: dictionary retained both key and value.
    unsafe {
        cf::CFRelease(key);
        cf::CFRelease(val);
    }
    dict
}

/// Returns a new mutable dictionary with `IOBSDName = name`.
#[unsafe(no_mangle)]
pub extern "C" fn IOBSDNameMatching(
    _main_port: MachPort,
    _options: u32,
    bsd_name: *const c_char,
) -> CFMutableDictionaryRef {
    let name_str = c_str_to_str(bsd_name).unwrap_or("");
    let dict = cf::new_mutable_dict(core::ptr::null());
    let key = cf::cf_string(core::ptr::null(), "IOBSDName");
    let val = cf::cf_string(core::ptr::null(), name_str);
    // SAFETY: valid mutable dictionary, key, and value.
    unsafe { cf::CFDictionarySetValue(dict, key, val) };
    // SAFETY: dictionary retained both key and value.
    unsafe {
        cf::CFRelease(key);
        cf::CFRelease(val);
    }
    dict
}

/// Returns a new mutable dictionary with `IORegistryEntryID = entry_id`.
#[unsafe(no_mangle)]
pub extern "C" fn IORegistryEntryIDMatching(entry_id: u64) -> CFMutableDictionaryRef {
    let dict = cf::new_mutable_dict(core::ptr::null());
    let key = cf::cf_string(core::ptr::null(), "IORegistryEntryID");
    let raw = entry_id as i64;
    // SAFETY: valid stack pointer for `CFNumberCreate`.
    let val = unsafe {
        cf::CFNumberCreate(core::ptr::null(), cf::K_CF_NUMBER_SINT64_TYPE, (&raw const raw) as *const c_void)
    };
    // SAFETY: valid mutable dictionary, key, and value.
    unsafe { cf::CFDictionarySetValue(dict, key, val) };
    // SAFETY: dictionary retained both key and value.
    unsafe {
        cf::CFRelease(key);
        cf::CFRelease(val);
    }
    dict
}

/// Obtains a send right representing the IOKit main port.
#[unsafe(no_mangle)]
pub extern "C" fn IOMainPort(_bootstrap_port: MachPort, main_port: *mut MachPort) -> KernReturn {
    if main_port.is_null() {
        return kIOReturnBadArgument;
    }
    let port = with_state(|s| s.handles.create_main_port());
    // SAFETY: caller supplied a non-null out pointer.
    unsafe { *main_port = port };
    kIOReturnSuccess
}

/// Looks up the first matching service and consumes `matching`.
#[unsafe(no_mangle)]
pub extern "C" fn IOServiceGetMatchingService(main_port: MachPort, matching: CFTypeRef) -> IoService {
    if matching.is_null() {
        return IO_OBJECT_NULL;
    }
    let result = with_state(|state| {
        if !state.handles.is_valid_main_port(main_port) {
            return IO_OBJECT_NULL;
        }
        let ids = match_entries(state, matching);
        match ids.first() {
            Some(&id) => state.handles.acquire_entry(id),
            None => IO_OBJECT_NULL,
        }
    });
    // SAFETY: per spec, `IOServiceGetMatchingService` consumes `matching`.
    unsafe { cf::CFRelease(matching) };
    result
}

/// Looks up all matching services, stores an iterator (or 0 if none matched),
/// and consumes `matching`.
#[unsafe(no_mangle)]
pub extern "C" fn IOServiceGetMatchingServices(
    main_port: MachPort,
    matching: CFTypeRef,
    existing: *mut IoIterator,
) -> KernReturn {
    if matching.is_null() {
        return kIOReturnBadArgument;
    }
    let res = with_state(|state| {
        if !state.handles.is_valid_main_port(main_port) {
            return Err(MACH_SEND_INVALID_DEST);
        }
        let ids = match_entries(state, matching);
        if ids.is_empty() { Ok(IO_OBJECT_NULL) } else { Ok(state.handles.create_iterator(ids)) }
    });
    // SAFETY: per spec, `IOServiceGetMatchingServices` consumes `matching`.
    unsafe { cf::CFRelease(matching) };
    match res {
        Ok(iter) => {
            if !existing.is_null() {
                // SAFETY: caller supplied a valid out pointer.
                unsafe { *existing = iter };
            }
            kIOReturnSuccess
        }
        Err(kr) => kr,
    }
}

/// Increments the reference count of an IOKit object handle.
#[unsafe(no_mangle)]
pub extern "C" fn IOObjectRetain(object: IoObject) -> KernReturn {
    with_state(|s| s.handles.retain(object))
}

/// Decrements the reference count of an IOKit object handle.
#[unsafe(no_mangle)]
pub extern "C" fn IOObjectRelease(object: IoObject) -> KernReturn {
    with_state(|s| s.handles.release(object))
}

/// Writes the class name of `object` into `class_name` (`io_name_t`, 128 bytes).
#[unsafe(no_mangle)]
pub extern "C" fn IOObjectGetClass(object: IoObject, class_name: *mut c_char) -> KernReturn {
    if class_name.is_null() {
        return kIOReturnBadArgument;
    }
    with_state(|s| {
        let Some(id) = s.handles.entry_id(object) else {
            return MACH_SEND_INVALID_DEST;
        };
        let Some(entry) = s.registry.entry(id) else {
            return MACH_SEND_INVALID_DEST;
        };
        let buf = Registry::format_io_name(&entry.class);
        // SAFETY: `io_name_t` is 128 writable bytes.
        unsafe { core::ptr::copy_nonoverlapping(buf.as_ptr(), class_name as *mut u8, buf.len()) };
        kIOReturnSuccess
    })
}

/// Returns whether `object` conforms to `class_name`.
#[unsafe(no_mangle)]
pub extern "C" fn IOObjectConformsTo(object: IoObject, class_name: *const c_char) -> Boolean {
    let Some(name) = c_str_to_str(class_name) else {
        return 0;
    };
    with_state(|s| {
        let Some(id) = s.handles.entry_id(object) else {
            return 0;
        };
        s.registry.conforms_to(id, name) as Boolean
    })
}

/// Returns whether two handles refer to the same IOKit object/entry.
#[unsafe(no_mangle)]
pub extern "C" fn IOObjectIsEqualTo(object: IoObject, an_object: IoObject) -> Boolean {
    with_state(|s| s.handles.is_equal(object, an_object) as Boolean)
}

/// Returns the next object from `iterator`, or 0 at the end.
#[unsafe(no_mangle)]
pub extern "C" fn IOIteratorNext(iterator: IoIterator) -> IoObject {
    with_state(|s| s.handles.iterator_next(iterator))
}

/// Resets `iterator` to its starting position.
#[unsafe(no_mangle)]
pub extern "C" fn IOIteratorReset(iterator: IoIterator) {
    with_state(|s| s.handles.iterator_reset(iterator));
}

/// Returns whether `iterator` is still valid.
#[unsafe(no_mangle)]
pub extern "C" fn IOIteratorIsValid(iterator: IoIterator) -> Boolean {
    with_state(|s| s.handles.iterator_is_valid(iterator) as Boolean)
}

/// Writes an entry's name into `name` (`io_name_t`, 128 bytes).
#[unsafe(no_mangle)]
pub extern "C" fn IORegistryEntryGetName(entry: IoRegistryEntry, name: *mut c_char) -> KernReturn {
    if name.is_null() {
        return kIOReturnBadArgument;
    }
    with_state(|s| {
        let Some(id) = s.handles.entry_id(entry) else {
            return MACH_SEND_INVALID_DEST;
        };
        let Some(e) = s.registry.entry(id) else {
            return MACH_SEND_INVALID_DEST;
        };
        let buf = Registry::format_io_name(&e.name);
        // SAFETY: `io_name_t` is 128 writable bytes.
        unsafe { core::ptr::copy_nonoverlapping(buf.as_ptr(), name as *mut u8, buf.len()) };
        kIOReturnSuccess
    })
}

/// Writes the 64-bit registry entry ID of `entry` to `*entry_id`.
#[unsafe(no_mangle)]
pub extern "C" fn IORegistryEntryGetRegistryEntryID(entry: IoRegistryEntry, entry_id: *mut u64) -> KernReturn {
    if entry_id.is_null() {
        return kIOReturnBadArgument;
    }
    with_state(|s| {
        let Some(id) = s.handles.entry_id(entry) else {
            return MACH_SEND_INVALID_DEST;
        };
        // SAFETY: non-null out pointer.
        unsafe { *entry_id = id };
        kIOReturnSuccess
    })
}

/// Returns a newly retained CF property from `entry` for `key`, or NULL.
#[unsafe(no_mangle)]
pub extern "C" fn IORegistryEntryCreateCFProperty(
    entry: IoRegistryEntry,
    key: CFStringRef,
    allocator: CFAllocatorRef,
    _options: IoOptionBits,
) -> CFTypeRef {
    let Some(key_str) = cf::read_cf_string(key) else {
        return core::ptr::null();
    };
    with_state(|s| {
        let Some(id) = s.handles.entry_id(entry) else {
            return core::ptr::null();
        };
        let Some(val) = s.registry.property(id, &key_str) else {
            return core::ptr::null();
        };
        cf::property_to_cf(allocator, val)
    })
}

/// Populates `*properties` with a new mutable dictionary of all properties of `entry`.
#[unsafe(no_mangle)]
pub extern "C" fn IORegistryEntryCreateCFProperties(
    entry: IoRegistryEntry,
    properties: *mut CFMutableDictionaryRef,
    allocator: CFAllocatorRef,
    _options: IoOptionBits,
) -> KernReturn {
    if properties.is_null() {
        return kIOReturnBadArgument;
    }
    with_state(|s| {
        let Some(id) = s.handles.entry_id(entry) else {
            return MACH_SEND_INVALID_DEST;
        };
        let Some(e) = s.registry.entry(id) else {
            return MACH_SEND_INVALID_DEST;
        };
        let dict = cf::new_mutable_dict(allocator);
        for (k, v) in &e.properties {
            let ck = cf::cf_string(allocator, k);
            let cv = cf::property_to_cf(allocator, v);
            // SAFETY: valid mutable dictionary, key, and value.
            unsafe { cf::CFDictionarySetValue(dict, ck, cv) };
            // SAFETY: dictionary retained both key and value.
            unsafe {
                cf::CFRelease(ck);
                cf::CFRelease(cv);
            }
        }
        // SAFETY: non-null out pointer.
        unsafe { *properties = dict };
        kIOReturnSuccess
    })
}

/// Searches for a CF property starting at `entry` in `plane`.
#[unsafe(no_mangle)]
pub extern "C" fn IORegistryEntrySearchCFProperty(
    entry: IoRegistryEntry,
    plane: *const c_char,
    key: CFStringRef,
    allocator: CFAllocatorRef,
    options: IoOptionBits,
) -> CFTypeRef {
    let Some(plane_str) = c_str_to_str(plane) else {
        return core::ptr::null();
    };
    let Some(key_str) = cf::read_cf_string(key) else {
        return core::ptr::null();
    };
    with_state(|s| {
        let Some(id) = s.handles.entry_id(entry) else {
            return core::ptr::null();
        };
        match s.registry.search_property(id, plane_str, &key_str, options) {
            Ok(Some(val)) => cf::property_to_cf(allocator, val),
            _ => core::ptr::null(),
        }
    })
}

/// Returns the parent entry of `entry` in `plane`.
#[unsafe(no_mangle)]
pub extern "C" fn IORegistryEntryGetParentEntry(
    entry: IoRegistryEntry,
    plane: *const c_char,
    parent: *mut IoRegistryEntry,
) -> KernReturn {
    if parent.is_null() {
        return kIOReturnBadArgument;
    }
    let Some(plane_str) = c_str_to_str(plane) else {
        return kIOReturnBadArgument;
    };
    with_state(|s| {
        let Some(id) = s.handles.entry_id(entry) else {
            return MACH_SEND_INVALID_DEST;
        };
        match s.registry.parent_entry(id, plane_str) {
            Ok(pid) => {
                let h = s.handles.acquire_entry(pid);
                // SAFETY: non-null out pointer.
                unsafe { *parent = h };
                kIOReturnSuccess
            }
            Err(err) => err,
        }
    })
}

/// Creates an iterator over children of `entry` in `plane`.
#[unsafe(no_mangle)]
pub extern "C" fn IORegistryEntryCreateIterator(
    entry: IoRegistryEntry,
    plane: *const c_char,
    options: IoOptionBits,
    iterator: *mut IoIterator,
) -> KernReturn {
    if iterator.is_null() {
        return kIOReturnBadArgument;
    }
    let Some(plane_str) = c_str_to_str(plane) else {
        return kIOReturnBadArgument;
    };
    let recursive = (options & kIORegistryIterateRecursively) != 0;
    with_state(|s| {
        let Some(id) = s.handles.entry_id(entry) else {
            return MACH_SEND_INVALID_DEST;
        };
        match s.registry.child_entries(id, plane_str, recursive) {
            Ok(ids) => {
                let it = s.handles.create_iterator(ids);
                // SAFETY: non-null out pointer.
                unsafe { *iterator = it };
                kIOReturnSuccess
            }
            Err(err) => err,
        }
    })
}

/// Creates an iterator over the entire registry in `plane`.
#[unsafe(no_mangle)]
pub extern "C" fn IORegistryCreateIterator(
    main_port: MachPort,
    plane: *const c_char,
    options: IoOptionBits,
    iterator: *mut IoIterator,
) -> KernReturn {
    if iterator.is_null() {
        return kIOReturnBadArgument;
    }
    let Some(plane_str) = c_str_to_str(plane) else {
        return kIOReturnBadArgument;
    };
    let recursive = (options & kIORegistryIterateRecursively) != 0;
    with_state(|s| {
        if !s.handles.is_valid_main_port(main_port) {
            return MACH_SEND_INVALID_DEST;
        }
        match s.registry.root_entries(plane_str, recursive) {
            Ok(ids) => {
                let it = s.handles.create_iterator(ids);
                // SAFETY: non-null out pointer.
                unsafe { *iterator = it };
                kIOReturnSuccess
            }
            Err(err) => err,
        }
    })
}

/// Opens a user-client connection to `service`.
#[unsafe(no_mangle)]
pub extern "C" fn IOServiceOpen(
    service: IoService,
    _owning_task: MachPort,
    connect_type: u32,
    connect: *mut IoConnect,
) -> KernReturn {
    if connect.is_null() {
        return kIOReturnBadArgument;
    }
    with_state(|s| {
        let Some(id) = s.handles.entry_id(service) else {
            return MACH_SEND_INVALID_DEST;
        };
        let c = s.handles.create_connect(id, connect_type);
        // SAFETY: non-null out pointer.
        unsafe { *connect = c };
        kIOReturnSuccess
    })
}

/// Closes a user-client connection handle.
#[unsafe(no_mangle)]
pub extern "C" fn IOServiceClose(connect: IoConnect) -> KernReturn {
    with_state(|s| s.handles.close_connect(connect))
}

/// Generic user-client method call (unsupported on v0 virtual devices).
#[unsafe(no_mangle)]
pub extern "C" fn IOConnectCallMethod(
    connection: IoConnect,
    _selector: u32,
    _input: *const u64,
    _input_cnt: u32,
    _input_struct: *const c_void,
    _input_struct_cnt: usize,
    _output: *mut u64,
    _output_cnt: *mut u32,
    _output_struct: *mut c_void,
    _output_struct_cnt: *mut usize,
) -> KernReturn {
    with_state(|s| {
        if s.handles.connect_service(connection).is_some() { kIOReturnUnsupported } else { MACH_SEND_INVALID_DEST }
    })
}

/// Struct-only user-client method call (unsupported on v0 virtual devices).
#[unsafe(no_mangle)]
pub extern "C" fn IOConnectCallStructMethod(
    connection: IoConnect,
    _selector: u32,
    _input_struct: *const c_void,
    _input_struct_cnt: usize,
    _output_struct: *mut c_void,
    _output_struct_cnt: *mut usize,
) -> KernReturn {
    with_state(|s| {
        if s.handles.connect_service(connection).is_some() { kIOReturnUnsupported } else { MACH_SEND_INVALID_DEST }
    })
}

/// Plug-in interface creation (not available on v0 virtual devices).
#[unsafe(no_mangle)]
pub extern "C" fn IOCreatePlugInInterfaceForService(
    _service: IoService,
    _plugin_type: CFTypeRef,
    _interface_type: CFTypeRef,
    the_interface: *mut *mut c_void,
    the_score: *mut i32,
) -> KernReturn {
    if !the_interface.is_null() {
        // SAFETY: caller supplied non-null out pointer.
        unsafe { *the_interface = core::ptr::null_mut() };
    }
    if !the_score.is_null() {
        // SAFETY: caller supplied non-null out pointer.
        unsafe { *the_score = 0 };
    }
    kIOReturnUnsupported
}

/// Minimal `IONotificationPort` holding an optional `CFRunLoopSourceRef`.
#[repr(C)]
struct NotificationPort {
    run_loop_source: CFRunLoopSourceRef,
}

#[unsafe(no_mangle)]
pub extern "C" fn IONotificationPortCreate(_main_port: MachPort) -> *mut c_void {
    let boxed = alloc::boxed::Box::new(NotificationPort { run_loop_source: core::ptr::null() });
    alloc::boxed::Box::into_raw(boxed) as *mut c_void
}

#[unsafe(no_mangle)]
pub extern "C" fn IONotificationPortDestroy(notify: *mut c_void) {
    if notify.is_null() {
        return;
    }
    // SAFETY: pointer originated from `IONotificationPortCreate`.
    let port = unsafe { alloc::boxed::Box::from_raw(notify as *mut NotificationPort) };
    if !port.run_loop_source.is_null() {
        // SAFETY: owned run loop source created by `IONotificationPortGetRunLoopSource`.
        unsafe { cf::CFRelease(port.run_loop_source) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn IONotificationPortGetRunLoopSource(notify: *mut c_void) -> CFRunLoopSourceRef {
    if notify.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passed a live `IONotificationPortRef`.
    let port = unsafe { &mut *(notify as *mut NotificationPort) };
    if port.run_loop_source.is_null() {
        let mut ctx = [0usize; 10];
        // SAFETY: valid zeroed version-0 `CFRunLoopSourceContext` (10 words).
        port.run_loop_source = unsafe { cf::CFRunLoopSourceCreate(core::ptr::null(), 0, ctx.as_mut_ptr().cast()) };
    }
    port.run_loop_source
}

#[unsafe(no_mangle)]
pub extern "C" fn IONotificationPortSetDispatchQueue(_notify: *mut c_void, _queue: *mut c_void) {}

#[unsafe(no_mangle)]
pub extern "C" fn IOServiceAddMatchingNotification(
    _notify_port: *mut c_void,
    _notification_type: *const c_char,
    matching: CFTypeRef,
    _callback: *const c_void,
    _ref_con: *mut c_void,
    notification: *mut IoIterator,
) -> KernReturn {
    if matching.is_null() {
        return kIOReturnBadArgument;
    }
    let iter = with_state(|state| {
        let ids = match_entries(state, matching);
        state.handles.create_iterator(ids)
    });
    // SAFETY: `IOServiceAddMatchingNotification` consumes `matching`.
    unsafe { cf::CFRelease(matching) };
    if !notification.is_null() {
        // SAFETY: non-null out pointer.
        unsafe { *notification = iter };
    }
    kIOReturnSuccess
}

#[unsafe(no_mangle)]
pub extern "C" fn IOServiceAddInterestNotification(
    _notify_port: *mut c_void,
    service: IoService,
    _interest_type: *const c_char,
    _callback: *const c_void,
    _ref_con: *mut c_void,
    notification: *mut IoObject,
) -> KernReturn {
    with_state(|state| {
        let Some(id) = state.handles.entry_id(service) else {
            return MACH_SEND_INVALID_DEST;
        };
        let h = state.handles.acquire_entry(id);
        if !notification.is_null() {
            // SAFETY: non-null out pointer.
            unsafe { *notification = h };
        }
        kIOReturnSuccess
    })
}
