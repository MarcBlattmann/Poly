//! Poly's own `AudioToolbox.framework`: thin Mach-O dylib shim over
//! `poly-coreaudio`, exporting all 13 symbols imported by Chrome for macOS,
//! plus `AudioConverterConvertBuffer` and the `AudioQueue*` playback API.

#![no_std]
#![allow(non_snake_case, clippy::not_unsafe_ptr_arg_deref)]

extern crate alloc;

use alloc::boxed::Box;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_void;
use poly_coreaudio::{
    AudioConverterState, AudioFileState, AudioQueueState, AudioStreamBasicDescription,
    K_AUDIO_FORMAT_PROPERTY_FORMAT_INFO, K_AUDIO_FORMAT_PROPERTY_FORMAT_IS_EXTERNALLY_FRAMED,
    K_AUDIO_FORMAT_UNSUPPORTED_PROPERTY_ERROR, NO_ERR, OSStatus, PARAM_ERR, audio_format_property_info,
};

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
    let msg = b"AudioToolbox[poly]: internal error\n";
    // SAFETY: valid static stderr message followed by abort.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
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

/// Public `AudioQueueBuffer` ABI (`AudioToolbox/AudioQueue.h`).
#[repr(C)]
pub struct AudioQueueBuffer {
    pub audio_data_bytes_capacity: u32,
    pub audio_data: *mut c_void,
    pub audio_data_byte_size: u32,
    pub user_data: *mut c_void,
    pub packet_description_capacity: u32,
    pub packet_descriptions: *mut c_void,
    pub packet_description_count: u32,
}

type AudioConverterComplexInputDataProc = extern "C" fn(
    converter: *mut c_void,
    io_number_data_packets: *mut u32,
    io_data: *mut AudioBufferList,
    out_data_packet_description: *mut *mut c_void,
    in_user_data: *mut c_void,
) -> OSStatus;

#[unsafe(no_mangle)]
pub extern "C" fn AudioConverterNew(
    in_source_format: *const AudioStreamBasicDescription,
    in_destination_format: *const AudioStreamBasicDescription,
    out_audio_converter: *mut *mut c_void,
) -> OSStatus {
    if in_source_format.is_null() || in_destination_format.is_null() || out_audio_converter.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: caller provides valid ASBD pointers.
    let (src, dst) = unsafe { (*in_source_format, *in_destination_format) };
    match AudioConverterState::new(src, dst) {
        Ok(state) => {
            // SAFETY: checked non-null out pointer.
            unsafe { *out_audio_converter = Box::into_raw(Box::new(state)).cast() };
            NO_ERR
        }
        Err(e) => {
            // SAFETY: checked non-null out pointer.
            unsafe { *out_audio_converter = core::ptr::null_mut() };
            e
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioConverterDispose(in_audio_converter: *mut c_void) -> OSStatus {
    if in_audio_converter.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioConverterNew`.
    unsafe { drop(Box::from_raw(in_audio_converter.cast::<AudioConverterState>())) };
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioConverterReset(in_audio_converter: *mut c_void) -> OSStatus {
    if in_audio_converter.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioConverterNew`.
    unsafe { (*in_audio_converter.cast::<AudioConverterState>()).reset() }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioConverterGetPropertyInfo(
    in_audio_converter: *mut c_void,
    in_property_id: u32,
    out_size: *mut u32,
    out_writable: *mut u8,
) -> OSStatus {
    if in_audio_converter.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioConverterNew`.
    let conv = unsafe { &*in_audio_converter.cast::<AudioConverterState>() };
    match conv.property_info(in_property_id) {
        Ok((sz, writable)) => {
            if !out_size.is_null() {
                // SAFETY: checked non-null.
                unsafe { *out_size = sz };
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
pub extern "C" fn AudioConverterGetProperty(
    in_audio_converter: *mut c_void,
    in_property_id: u32,
    io_property_data_size: *mut u32,
    out_property_data: *mut c_void,
) -> OSStatus {
    if in_audio_converter.is_null() || io_property_data_size.is_null() || out_property_data.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioConverterNew`, pointers non-null.
    let conv = unsafe { &*in_audio_converter.cast::<AudioConverterState>() };
    // SAFETY: checked non-null.
    let cap = unsafe { *io_property_data_size } as usize;
    // SAFETY: caller provides writable buffer of `cap` bytes.
    let out = unsafe { core::slice::from_raw_parts_mut(out_property_data.cast::<u8>(), cap) };
    match conv.get_property(in_property_id, out) {
        Ok(written) => {
            // SAFETY: checked non-null.
            unsafe { *io_property_data_size = written };
            NO_ERR
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioConverterSetProperty(
    in_audio_converter: *mut c_void,
    in_property_id: u32,
    in_property_data_size: u32,
    in_property_data: *const c_void,
) -> OSStatus {
    if in_audio_converter.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioConverterNew`.
    let conv = unsafe { &mut *in_audio_converter.cast::<AudioConverterState>() };
    let data = if in_property_data_size == 0 || in_property_data.is_null() {
        &[][..]
    } else {
        // SAFETY: caller provides readable buffer of `in_property_data_size` bytes.
        unsafe { core::slice::from_raw_parts(in_property_data.cast::<u8>(), in_property_data_size as usize) }
    };
    conv.set_property(in_property_id, data)
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioConverterConvertBuffer(
    in_audio_converter: *mut c_void,
    in_input_data_size: u32,
    in_input_data: *const c_void,
    io_output_data_size: *mut u32,
    out_output_data: *mut c_void,
) -> OSStatus {
    if in_audio_converter.is_null() || io_output_data_size.is_null() || out_output_data.is_null() {
        return PARAM_ERR;
    }
    if in_input_data_size > 0 && in_input_data.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle created by `AudioConverterNew`, pointers validated above.
    let conv = unsafe { &*in_audio_converter.cast::<AudioConverterState>() };
    let src = if in_input_data_size == 0 {
        &[][..]
    } else {
        // SAFETY: caller provides readable buffer of `in_input_data_size` bytes.
        unsafe { core::slice::from_raw_parts(in_input_data.cast::<u8>(), in_input_data_size as usize) }
    };
    // SAFETY: checked non-null `io_output_data_size`.
    let cap = unsafe { *io_output_data_size } as usize;
    // SAFETY: caller provides writable buffer of `cap` bytes.
    let dst = unsafe { core::slice::from_raw_parts_mut(out_output_data.cast::<u8>(), cap) };
    let (_consumed, written) = conv.convert_pcm(src, dst);
    // SAFETY: checked non-null `io_output_data_size`.
    unsafe { *io_output_data_size = (written * conv.output.bytes_per_frame as usize) as u32 };
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioConverterFillComplexBuffer(
    in_audio_converter: *mut c_void,
    in_input_data_proc: AudioConverterComplexInputDataProc,
    in_input_data_proc_user_data: *mut c_void,
    io_output_data_packet_size: *mut u32,
    out_output_data: *mut AudioBufferList,
    _out_packet_description: *mut c_void,
) -> OSStatus {
    if in_audio_converter.is_null() || io_output_data_packet_size.is_null() || out_output_data.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioConverterNew`.
    let conv = unsafe { &*in_audio_converter.cast::<AudioConverterState>() };
    // SAFETY: checked non-null.
    let mut packets = unsafe { *io_output_data_packet_size };
    let mut in_buf = AudioBufferList {
        number_buffers: 1,
        buffers: [AudioBuffer {
            number_channels: conv.input.channels_per_frame,
            data_byte_size: 0,
            data: core::ptr::null_mut(),
        }],
    };
    let status = in_input_data_proc(
        in_audio_converter,
        &mut packets,
        &mut in_buf,
        core::ptr::null_mut(),
        in_input_data_proc_user_data,
    );
    if status != NO_ERR {
        // SAFETY: checked non-null.
        unsafe { *io_output_data_packet_size = 0 };
        return status;
    }
    if in_buf.buffers[0].data.is_null() || in_buf.buffers[0].data_byte_size == 0 {
        // SAFETY: checked non-null.
        unsafe { *io_output_data_packet_size = 0 };
        return NO_ERR;
    }
    // SAFETY: `in_buf` was populated by callback.
    let src = unsafe {
        core::slice::from_raw_parts(in_buf.buffers[0].data.cast::<u8>(), in_buf.buffers[0].data_byte_size as usize)
    };
    // SAFETY: `out_output_data` points to caller's writable AudioBufferList.
    let out_list = unsafe { &mut *out_output_data };
    if out_list.number_buffers == 0 || out_list.buffers[0].data.is_null() {
        // SAFETY: checked non-null.
        unsafe { *io_output_data_packet_size = 0 };
        return PARAM_ERR;
    }
    // SAFETY: caller's output buffer is writable for `data_byte_size` bytes.
    let dst = unsafe {
        core::slice::from_raw_parts_mut(
            out_list.buffers[0].data.cast::<u8>(),
            out_list.buffers[0].data_byte_size as usize,
        )
    };
    let (_consumed, written) = conv.convert_pcm(src, dst);
    out_list.buffers[0].data_byte_size = (written * conv.output.bytes_per_frame as usize) as u32;
    // SAFETY: checked non-null.
    unsafe { *io_output_data_packet_size = written as u32 };
    NO_ERR
}

// ---------------------------------------------------------------------------
// AudioQueue playback API
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn AudioQueueNewOutput(
    in_format: *const AudioStreamBasicDescription,
    _in_callback_proc: *const c_void,
    _in_user_data: *mut c_void,
    _in_callback_run_loop: *mut c_void,
    _in_callback_run_loop_mode: *const c_void,
    _in_flags: u32,
    out_aq: *mut *mut c_void,
) -> OSStatus {
    if in_format.is_null() || out_aq.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: caller provides valid ASBD pointer.
    let fmt = unsafe { *in_format };
    match AudioQueueState::new(fmt) {
        Ok(state) => {
            // SAFETY: checked non-null out pointer.
            unsafe { *out_aq = Box::into_raw(Box::new(state)).cast() };
            NO_ERR
        }
        Err(e) => {
            // SAFETY: checked non-null out pointer.
            unsafe { *out_aq = core::ptr::null_mut() };
            e
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioQueueDispose(in_aq: *mut c_void, _in_immediate: u8) -> OSStatus {
    if in_aq.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle created by `AudioQueueNewOutput`.
    unsafe { drop(Box::from_raw(in_aq.cast::<AudioQueueState>())) };
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioQueueStart(in_aq: *mut c_void, _in_start_time: *const c_void) -> OSStatus {
    if in_aq.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle created by `AudioQueueNewOutput`.
    unsafe { (*in_aq.cast::<AudioQueueState>()).start() }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioQueueStop(in_aq: *mut c_void, in_immediate: u8) -> OSStatus {
    if in_aq.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle created by `AudioQueueNewOutput`.
    unsafe { (*in_aq.cast::<AudioQueueState>()).stop(in_immediate != 0) }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioQueuePause(in_aq: *mut c_void) -> OSStatus {
    if in_aq.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle created by `AudioQueueNewOutput`.
    unsafe { (*in_aq.cast::<AudioQueueState>()).pause() }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioQueueFlush(in_aq: *mut c_void) -> OSStatus {
    if in_aq.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle created by `AudioQueueNewOutput`.
    unsafe { (*in_aq.cast::<AudioQueueState>()).flush() }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioQueueReset(in_aq: *mut c_void) -> OSStatus {
    if in_aq.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle created by `AudioQueueNewOutput`.
    unsafe { (*in_aq.cast::<AudioQueueState>()).reset() }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioQueueAllocateBuffer(
    in_aq: *mut c_void,
    in_buffer_byte_size: u32,
    out_buffer: *mut *mut AudioQueueBuffer,
) -> OSStatus {
    if in_aq.is_null() || out_buffer.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: allocates backing PCM buffer via libSystem malloc.
    let data = unsafe { malloc((in_buffer_byte_size as usize).max(1)) };
    if data.is_null() {
        // SAFETY: checked non-null out pointer.
        unsafe { *out_buffer = core::ptr::null_mut() };
        return PARAM_ERR;
    }
    // SAFETY: handle created by `AudioQueueNewOutput`.
    let aq = unsafe { &mut *in_aq.cast::<AudioQueueState>() };
    let _id = aq.allocate_buffer(in_buffer_byte_size as usize);
    let buf = Box::new(AudioQueueBuffer {
        audio_data_bytes_capacity: in_buffer_byte_size,
        audio_data: data,
        audio_data_byte_size: 0,
        user_data: core::ptr::null_mut(),
        packet_description_capacity: 0,
        packet_descriptions: core::ptr::null_mut(),
        packet_description_count: 0,
    });
    // SAFETY: checked non-null out pointer.
    unsafe { *out_buffer = Box::into_raw(buf) };
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioQueueFreeBuffer(in_aq: *mut c_void, in_buffer: *mut AudioQueueBuffer) -> OSStatus {
    if in_aq.is_null() || in_buffer.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: `in_buffer` was allocated by `AudioQueueAllocateBuffer`.
    let buf = unsafe { Box::from_raw(in_buffer) };
    if !buf.audio_data.is_null() {
        // SAFETY: `audio_data` came from `malloc`.
        unsafe { free(buf.audio_data) };
    }
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioQueueEnqueueBuffer(
    in_aq: *mut c_void,
    in_buffer: *const AudioQueueBuffer,
    _in_num_packet_descs: u32,
    _in_packet_descs: *const c_void,
) -> OSStatus {
    if in_aq.is_null() || in_buffer.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle created by `AudioQueueNewOutput`, buffer by `AudioQueueAllocateBuffer`.
    let (aq, buf) = unsafe { (&mut *in_aq.cast::<AudioQueueState>(), &*in_buffer) };
    if buf.audio_data.is_null() || buf.audio_data_byte_size == 0 {
        return NO_ERR;
    }
    // SAFETY: caller populated `audio_data_byte_size` readable bytes in `audio_data`.
    let bytes = unsafe { core::slice::from_raw_parts(buf.audio_data.cast::<u8>(), buf.audio_data_byte_size as usize) };
    match aq.enqueue_bytes(0, bytes) {
        Ok(_) => NO_ERR,
        Err(e) => e,
    }
}

// ---------------------------------------------------------------------------
// AudioFile & AudioFormat APIs
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn AudioFileInitializeWithCallbacks(
    _in_client_data: *mut c_void,
    _in_read_func: *const c_void,
    _in_write_func: *const c_void,
    _in_get_size_func: *const c_void,
    _in_set_size_func: *const c_void,
    in_file_type: u32,
    in_format: *const AudioStreamBasicDescription,
    _in_flags: u32,
    out_audio_file: *mut *mut c_void,
) -> OSStatus {
    if in_format.is_null() || out_audio_file.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: caller provides valid ASBD pointer.
    let fmt = unsafe { *in_format };
    let state = Box::new(AudioFileState::new(in_file_type, fmt));
    // SAFETY: checked non-null out pointer.
    unsafe { *out_audio_file = Box::into_raw(state).cast() };
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioFileClose(in_audio_file: *mut c_void) -> OSStatus {
    if in_audio_file.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioFileInitializeWithCallbacks`.
    unsafe { drop(Box::from_raw(in_audio_file.cast::<AudioFileState>())) };
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioFileSetProperty(
    in_audio_file: *mut c_void,
    in_property_id: u32,
    in_data_size: u32,
    in_property_data: *const c_void,
) -> OSStatus {
    if in_audio_file.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioFileInitializeWithCallbacks`.
    let af = unsafe { &mut *in_audio_file.cast::<AudioFileState>() };
    let data = if in_data_size == 0 || in_property_data.is_null() {
        &[][..]
    } else {
        // SAFETY: caller provides readable buffer of `in_data_size` bytes.
        unsafe { core::slice::from_raw_parts(in_property_data.cast::<u8>(), in_data_size as usize) }
    };
    af.set_property(in_property_id, data)
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioFileWritePackets(
    in_audio_file: *mut c_void,
    _in_use_cache: u8,
    in_num_bytes: u32,
    _in_packet_descriptions: *const c_void,
    _in_starting_packet: i64,
    io_num_packets: *mut u32,
    _in_buffer: *const c_void,
) -> OSStatus {
    if in_audio_file.is_null() || io_num_packets.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: handle was created by `AudioFileInitializeWithCallbacks`.
    let af = unsafe { &mut *in_audio_file.cast::<AudioFileState>() };
    // SAFETY: checked non-null.
    let packets = unsafe { *io_num_packets };
    af.record_write(packets, in_num_bytes as usize);
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioFormatGetPropertyInfo(
    in_property_id: u32,
    in_specifier_size: u32,
    _in_specifier: *const c_void,
    out_property_data_size: *mut u32,
) -> OSStatus {
    if out_property_data_size.is_null() {
        return PARAM_ERR;
    }
    match audio_format_property_info(in_property_id, in_specifier_size as usize) {
        Ok(sz) => {
            // SAFETY: checked non-null.
            unsafe { *out_property_data_size = sz };
            NO_ERR
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AudioFormatGetProperty(
    in_property_id: u32,
    in_specifier_size: u32,
    in_specifier: *const c_void,
    io_property_data_size: *mut u32,
    out_property_data: *mut c_void,
) -> OSStatus {
    if io_property_data_size.is_null() || out_property_data.is_null() {
        return PARAM_ERR;
    }
    let asbd_sz = core::mem::size_of::<AudioStreamBasicDescription>();
    // SAFETY: checked non-null.
    let cap = unsafe { *io_property_data_size } as usize;
    match in_property_id {
        K_AUDIO_FORMAT_PROPERTY_FORMAT_INFO => {
            if in_specifier.is_null() || (in_specifier_size as usize) < asbd_sz || cap < asbd_sz {
                return PARAM_ERR;
            }
            // SAFETY: sizes validated above.
            unsafe {
                core::ptr::copy_nonoverlapping(in_specifier.cast::<u8>(), out_property_data.cast::<u8>(), asbd_sz);
                *io_property_data_size = asbd_sz as u32;
            }
            NO_ERR
        }
        K_AUDIO_FORMAT_PROPERTY_FORMAT_IS_EXTERNALLY_FRAMED => {
            if cap < 4 {
                return PARAM_ERR;
            }
            // SAFETY: capacity >= 4 validated above.
            unsafe {
                *out_property_data.cast::<u32>() = 0;
                *io_property_data_size = 4;
            }
            NO_ERR
        }
        _ => K_AUDIO_FORMAT_UNSUPPORTED_PROPERTY_ERROR,
    }
}
