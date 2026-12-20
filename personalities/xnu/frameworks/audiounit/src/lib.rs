//! Poly's own `AudioUnit.framework`: thin Mach-O dylib shim over
//! `poly-coreaudio`, exporting all 12 symbols imported by Chrome for macOS.

#![no_std]
#![allow(non_snake_case, clippy::not_unsafe_ptr_arg_deref)]

extern crate alloc;

use alloc::boxed::Box;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_void;
use poly_coreaudio::{AudioComponentDescription, AudioUnitState, NO_ERR, OSStatus, PARAM_ERR};

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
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
    let msg = b"AudioUnit[poly]: internal error\n";
    // SAFETY: valid static stderr message followed by abort.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioComponentFindNext(
    _in_component: *const c_void,
    _in_desc: *const AudioComponentDescription,
) -> *const c_void {
    // No hardware audio devices are attached; returning NULL prevents callers
    // from attempting to open a non-existent HAL output unit.
    core::ptr::null()
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioComponentInstanceNew(
    in_component: *const c_void,
    out_instance: *mut *mut c_void,
) -> OSStatus {
    if out_instance.is_null() {
        return PARAM_ERR;
    }
    if in_component.is_null() {
        // SAFETY: checked non-null.
        unsafe { *out_instance = core::ptr::null_mut() };
        return PARAM_ERR;
    }
    let unit = Box::new(AudioUnitState::new(AudioComponentDescription::default()));
    // SAFETY: checked non-null.
    unsafe { *out_instance = Box::into_raw(unit).cast() };
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioComponentInstanceDispose(in_instance: *mut c_void) -> OSStatus {
    if in_instance.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioComponentInstanceNew`.
    unsafe { drop(Box::from_raw(in_instance.cast::<AudioUnitState>())) };
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioUnitInitialize(in_unit: *mut c_void) -> OSStatus {
    if in_unit.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioComponentInstanceNew`.
    unsafe { (*in_unit.cast::<AudioUnitState>()).initialize() }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioUnitUninitialize(in_unit: *mut c_void) -> OSStatus {
    if in_unit.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioComponentInstanceNew`.
    unsafe { (*in_unit.cast::<AudioUnitState>()).uninitialize() }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioOutputUnitStart(ci: *mut c_void) -> OSStatus {
    if ci.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioComponentInstanceNew`.
    unsafe { (*ci.cast::<AudioUnitState>()).start() }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioOutputUnitStop(ci: *mut c_void) -> OSStatus {
    if ci.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioComponentInstanceNew`.
    unsafe { (*ci.cast::<AudioUnitState>()).stop() }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioUnitReset(in_unit: *mut c_void, _in_scope: u32, _in_element: u32) -> OSStatus {
    if in_unit.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioComponentInstanceNew`.
    unsafe { (*in_unit.cast::<AudioUnitState>()).reset() }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioUnitGetPropertyInfo(
    in_unit: *mut c_void,
    in_id: u32,
    in_scope: u32,
    in_element: u32,
    out_data_size: *mut u32,
    out_writable: *mut u8,
) -> OSStatus {
    if in_unit.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioComponentInstanceNew`.
    let unit = unsafe { &*in_unit.cast::<AudioUnitState>() };
    match unit.get_property_info(in_id, in_scope, in_element) {
        Ok((sz, writable)) => {
            if !out_data_size.is_null() {
                // SAFETY: checked non-null.
                unsafe { *out_data_size = sz };
            }
            if !out_writable.is_null() {
                // SAFETY: checked non-null.
                unsafe { *out_writable = writable as u8 };
            }
            NO_ERR
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioUnitGetProperty(
    in_unit: *mut c_void,
    in_id: u32,
    in_scope: u32,
    in_element: u32,
    out_data: *mut c_void,
    io_data_size: *mut u32,
) -> OSStatus {
    if in_unit.is_null() || out_data.is_null() || io_data_size.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioComponentInstanceNew`.
    let unit = unsafe { &*in_unit.cast::<AudioUnitState>() };
    // SAFETY: checked non-null.
    let cap = unsafe { *io_data_size } as usize;
    // SAFETY: caller provides writable buffer of `cap` bytes.
    let out = unsafe { core::slice::from_raw_parts_mut(out_data.cast::<u8>(), cap) };
    match unit.get_property(in_id, in_scope, in_element, out) {
        Ok(written) => {
            // SAFETY: checked non-null.
            unsafe { *io_data_size = written };
            NO_ERR
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioUnitSetProperty(
    in_unit: *mut c_void,
    in_id: u32,
    in_scope: u32,
    in_element: u32,
    in_data: *const c_void,
    in_data_size: u32,
) -> OSStatus {
    if in_unit.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioComponentInstanceNew`.
    let unit = unsafe { &mut *in_unit.cast::<AudioUnitState>() };
    let data = if in_data_size == 0 || in_data.is_null() {
        &[][..]
    } else {
        // SAFETY: caller provides readable buffer of `in_data_size` bytes.
        unsafe { core::slice::from_raw_parts(in_data.cast::<u8>(), in_data_size as usize) }
    };
    unit.set_property(in_id, in_scope, in_element, data)
}

#[repr(C)]
pub struct AudioBuffer {
    pub number_channels: u32,
    pub data_byte_size: u32,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct AudioBufferList {
    pub number_buffers: u32,
    pub buffers: [AudioBuffer; 1],
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioUnitRender(
    in_unit: *mut c_void,
    _io_action_flags: *mut u32,
    _in_time_stamp: *const c_void,
    _in_output_bus_number: u32,
    _in_number_frames: u32,
    io_data: *mut AudioBufferList,
) -> OSStatus {
    if in_unit.is_null() || io_data.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: caller provides a valid AudioBufferList with `number_buffers` entries.
    unsafe {
        let count = (*io_data).number_buffers as usize;
        let ptr = (*io_data).buffers.as_mut_ptr();
        for i in 0..count {
            let buf = &mut *ptr.add(i);
            if !buf.data.is_null() && buf.data_byte_size > 0 {
                core::ptr::write_bytes(buf.data.cast::<u8>(), 0, buf.data_byte_size as usize);
            }
        }
    }
    NO_ERR
}
