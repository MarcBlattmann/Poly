//! Poly's own `CoreAudio.framework`: thin Mach-O dylib shim over
//! `poly-coreaudio`, exporting all 19 symbols imported by Chrome for macOS.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals, clippy::not_unsafe_ptr_arg_deref)]

extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ffi::c_void;
use poly_coreaudio::{
    AudioHardwareState, AudioObjectID, AudioObjectPropertyAddress, K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR,
    K_AUDIO_OBJECT_UNKNOWN, ListenerEntry, NO_ERR, OSStatus, PARAM_ERR,
};

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
    #[link_name = "OBJC_CLASS_$_NSObject"]
    static OBJC_CLASS_NSOBJECT: ClassObj;
    #[link_name = "OBJC_METACLASS_$_NSObject"]
    static OBJC_METACLASS_NSOBJECT: ClassObj;
    #[link_name = "_objc_empty_cache"]
    static OBJC_EMPTY_CACHE: u64;
}

struct Malloc;

// SAFETY: delegates to libSystem's 16-byte-aligned C allocator.
unsafe impl GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > 16 {
            return core::ptr::null_mut();
        }
        // SAFETY: plain C allocation.
        unsafe { malloc(layout.size().max(1)).cast() }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        // SAFETY: `ptr` came from malloc/realloc.
        unsafe { free(ptr.cast()) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if layout.align() > 16 {
            return core::ptr::null_mut();
        }
        // SAFETY: `ptr` came from malloc/realloc.
        unsafe { realloc(ptr.cast(), new_size.max(1)).cast() }
    }
}

#[global_allocator]
static ALLOC: Malloc = Malloc;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    let msg = b"CoreAudio[poly]: internal error\n";
    // SAFETY: valid static stderr message followed by abort.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

#[repr(transparent)]
pub struct Shared<T>(pub T);
// SAFETY: read-only static metadata or single-threaded v0 runtime.
unsafe impl<T> Sync for Shared<T> {}

struct Global<T>(UnsafeCell<T>);
// SAFETY: single-threaded v0 runtime.
unsafe impl<T> Sync for Global<T> {}
impl<T> Global<T> {
    const fn new(v: T) -> Self {
        Self(UnsafeCell::new(v))
    }
    #[allow(clippy::mut_from_ref)]
    fn get(&self) -> &mut T {
        // SAFETY: single-threaded v0 runtime.
        unsafe { &mut *self.0.get() }
    }
}

static HAL: Global<AudioHardwareState> = Global::new(AudioHardwareState::new());

// Minimal Objective-C class record for `CATapDescription` (macOS 14.2+ process tap API).
#[repr(C)]
pub struct ClassObj {
    isa: *const ClassObj,
    superclass: *const ClassObj,
    cache: *const u64,
    vtable: usize,
    data: *const Ro,
}

#[repr(C)]
pub struct Ro {
    flags: u32,
    instance_start: u32,
    instance_size: u32,
    reserved: u32,
    ivar_layout: usize,
    name: *const u8,
    methods: *const u8,
    protocols: usize,
    ivars: usize,
    weak_ivar_layout: usize,
    properties: usize,
}

static CATAP_RO: Shared<Ro> = Shared(Ro {
    flags: 0,
    instance_start: 8,
    instance_size: 8,
    reserved: 0,
    ivar_layout: 0,
    name: b"CATapDescription\0".as_ptr(),
    methods: core::ptr::null(),
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});

static CATAP_META_RO: Shared<Ro> = Shared(Ro {
    flags: 1,
    instance_start: 40,
    instance_size: 40,
    reserved: 0,
    ivar_layout: 0,
    name: b"CATapDescription\0".as_ptr(),
    methods: core::ptr::null(),
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});

static CATAP_META: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const OBJC_METACLASS_NSOBJECT,
    superclass: &raw const OBJC_METACLASS_NSOBJECT,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const CATAP_META_RO.0,
});

#[unsafe(export_name = "OBJC_CLASS_$_CATapDescription")]
pub static OBJC_CLASS_CATAPDESCRIPTION: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const CATAP_META.0,
    superclass: &raw const OBJC_CLASS_NSOBJECT,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const CATAP_RO.0,
});

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static CATAP_CLASSLIST: Shared<*const ClassObj> = Shared(&raw const OBJC_CLASS_CATAPDESCRIPTION.0);

fn read_addr(p: *const AudioObjectPropertyAddress) -> Option<AudioObjectPropertyAddress> {
    if p.is_null() {
        return None;
    }
    // SAFETY: caller passes a valid pointer to `AudioObjectPropertyAddress`.
    Some(unsafe { *p })
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioObjectHasProperty(object_id: AudioObjectID, address: *const AudioObjectPropertyAddress) -> u8 {
    let Some(addr) = read_addr(address) else {
        return 0;
    };
    HAL.get().has_property(object_id, addr) as u8
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioObjectIsPropertySettable(
    object_id: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
    out_is_settable: *mut u8,
) -> OSStatus {
    let Some(addr) = read_addr(address) else {
        return PARAM_ERR;
    };
    if out_is_settable.is_null() {
        return PARAM_ERR;
    }
    match HAL.get().is_property_settable(object_id, addr) {
        Ok(settable) => {
            // SAFETY: checked non-null out pointer.
            unsafe { *out_is_settable = settable as u8 };
            NO_ERR
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioObjectGetPropertyDataSize(
    object_id: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
    _qualifier_data_size: u32,
    _qualifier_data: *const c_void,
    out_data_size: *mut u32,
) -> OSStatus {
    let Some(addr) = read_addr(address) else {
        return PARAM_ERR;
    };
    if out_data_size.is_null() {
        return PARAM_ERR;
    }
    match HAL.get().property_data_size(object_id, addr) {
        Ok(sz) => {
            // SAFETY: checked non-null out pointer.
            unsafe { *out_data_size = sz };
            NO_ERR
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioObjectGetPropertyData(
    object_id: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
    _qualifier_data_size: u32,
    _qualifier_data: *const c_void,
    io_data_size: *mut u32,
    out_data: *mut c_void,
) -> OSStatus {
    let Some(addr) = read_addr(address) else {
        return PARAM_ERR;
    };
    if io_data_size.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: checked non-null `io_data_size`.
    let cap = unsafe { *io_data_size } as usize;
    let slice = if cap == 0 || out_data.is_null() {
        &mut [][..]
    } else {
        // SAFETY: caller provides writable buffer of at least `cap` bytes.
        unsafe { core::slice::from_raw_parts_mut(out_data.cast::<u8>(), cap) }
    };
    match HAL.get().get_property_data(object_id, addr, slice) {
        Ok(written) => {
            // SAFETY: checked non-null `io_data_size`.
            unsafe { *io_data_size = written };
            NO_ERR
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioObjectSetPropertyData(
    object_id: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
    _qualifier_data_size: u32,
    _qualifier_data: *const c_void,
    data_size: u32,
    data: *const c_void,
) -> OSStatus {
    let Some(addr) = read_addr(address) else {
        return PARAM_ERR;
    };
    let slice = if data_size == 0 || data.is_null() {
        &[][..]
    } else {
        // SAFETY: caller provides readable buffer of `data_size` bytes.
        unsafe { core::slice::from_raw_parts(data.cast::<u8>(), data_size as usize) }
    };
    HAL.get().set_property_data(object_id, addr, slice)
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioObjectAddPropertyListener(
    object_id: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
    listener: *const c_void,
    client_data: *mut c_void,
) -> OSStatus {
    let Some(addr) = read_addr(address) else {
        return PARAM_ERR;
    };
    HAL.get().add_listener(ListenerEntry {
        object_id,
        address: addr,
        proc_addr: listener as usize,
        client_data: client_data as usize,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioObjectRemovePropertyListener(
    object_id: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
    listener: *const c_void,
    client_data: *mut c_void,
) -> OSStatus {
    let Some(addr) = read_addr(address) else {
        return PARAM_ERR;
    };
    HAL.get().remove_listener(ListenerEntry {
        object_id,
        address: addr,
        proc_addr: listener as usize,
        client_data: client_data as usize,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioObjectAddPropertyListenerBlock(
    object_id: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
    dispatch_queue: *const c_void,
    block: *const c_void,
) -> OSStatus {
    let Some(addr) = read_addr(address) else {
        return PARAM_ERR;
    };
    HAL.get().add_listener(ListenerEntry {
        object_id,
        address: addr,
        proc_addr: block as usize,
        client_data: dispatch_queue as usize,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioObjectRemovePropertyListenerBlock(
    object_id: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
    dispatch_queue: *const c_void,
    block: *const c_void,
) -> OSStatus {
    let Some(addr) = read_addr(address) else {
        return PARAM_ERR;
    };
    HAL.get().remove_listener(ListenerEntry {
        object_id,
        address: addr,
        proc_addr: block as usize,
        client_data: dispatch_queue as usize,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioDeviceCreateIOProcID(
    device: AudioObjectID,
    _proc: *const c_void,
    _client_data: *mut c_void,
    out_io_proc_id: *mut *const c_void,
) -> OSStatus {
    match HAL.get().create_io_proc(device) {
        Ok(id) => {
            if !out_io_proc_id.is_null() {
                // SAFETY: checked non-null out pointer.
                unsafe { *out_io_proc_id = core::ptr::without_provenance(id) };
            }
            NO_ERR
        }
        Err(e) => {
            if !out_io_proc_id.is_null() {
                // SAFETY: checked non-null out pointer.
                unsafe { *out_io_proc_id = core::ptr::null() };
            }
            e
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioDeviceDestroyIOProcID(device: AudioObjectID, _io_proc_id: *const c_void) -> OSStatus {
    HAL.get().destroy_io_proc(device)
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioDeviceStart(device: AudioObjectID, _proc_id: *const c_void) -> OSStatus {
    HAL.get().start_device(device)
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioDeviceStop(device: AudioObjectID, _proc_id: *const c_void) -> OSStatus {
    HAL.get().stop_device(device)
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioDeviceDuck(
    _device: AudioObjectID,
    _level: f32,
    _start_time: *const c_void,
    _ramp_duration: f32,
) -> OSStatus {
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioHardwareCreateAggregateDevice(
    _description: *const c_void,
    out_device_id: *mut AudioObjectID,
) -> OSStatus {
    if !out_device_id.is_null() {
        // SAFETY: checked non-null out pointer.
        unsafe { *out_device_id = K_AUDIO_OBJECT_UNKNOWN };
    }
    K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioHardwareDestroyAggregateDevice(_device_id: AudioObjectID) -> OSStatus {
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioHardwareCreateProcessTap(
    _description: *const c_void,
    out_tap_id: *mut AudioObjectID,
) -> OSStatus {
    if !out_tap_id.is_null() {
        // SAFETY: checked non-null out pointer.
        unsafe { *out_tap_id = K_AUDIO_OBJECT_UNKNOWN };
    }
    K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioHardwareDestroyProcessTap(_tap_id: AudioObjectID) -> OSStatus {
    NO_ERR
}
