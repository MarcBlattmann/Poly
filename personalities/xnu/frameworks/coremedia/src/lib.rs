//! Poly's own `CoreMedia.framework`: thin Mach-O dylib shim over
//! `poly-coremedia`, exporting all 55 symbols imported by Chrome for macOS.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals, clippy::not_unsafe_ptr_arg_deref)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_void;
use core::sync::atomic::AtomicU64;
use poly_coremedia::{
    AudioStreamBasicDescription, BlockBufferState, CGRect, CGSize, CMMediaType, CMSampleTimingInfo, CMTime,
    CMTimeRange, CMTimeScale, CMTimeValue, CMVideoDimensions, FormatDescriptionState, FourCharCode,
    K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR, K_CM_BLOCK_BUFFER_BAD_OFFSET_PARAMETER_ERR,
    K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR, K_CM_BLOCK_BUFFER_NO_ERR,
    K_CM_FORMAT_DESCRIPTION_ERROR_INVALID_PARAMETER, K_CM_SAMPLE_BUFFER_ERROR_INVALID_PARAMETER, K_CM_TIME_INVALID,
    K_CM_TIME_ZERO, K_CM_VIDEO_CODEC_TYPE_H264, K_CM_VIDEO_CODEC_TYPE_HEVC, NO_ERR, OSStatus, SampleBufferState,
};

type Ref = *const c_void;
type CFIndex = isize;
type CFTypeID = usize;

const CF_TYPE_CM_BLOCK_BUFFER: usize = 310;
const CF_TYPE_CM_FORMAT_DESCRIPTION: usize = 311;
const CF_TYPE_CM_SAMPLE_BUFFER: usize = 312;
const CF_TYPE_CM_CLOCK: usize = 313;

const CF_STRING_UTF8: u32 = 0x0800_0100;

#[repr(C)]
struct MachTimebaseInfo {
    numer: u32,
    denom: u32,
}

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
    fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut MachTimebaseInfo) -> i32;

    static __CFConstantStringClassReference: Class;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    static kCFTypeArrayCallBacks: c_void;

    fn CFRetain(cf: Ref) -> Ref;
    fn CFRelease(cf: Ref);
    fn CFStringCreateWithBytes(alloc: Ref, bytes: *const u8, len: CFIndex, enc: u32, ext: u8) -> Ref;
    fn CFDictionaryCreateMutable(alloc: Ref, cap: CFIndex, kcb: *const c_void, vcb: *const c_void) -> Ref;
    fn CFDictionaryCreateCopy(alloc: Ref, dict: Ref) -> Ref;
    fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
    fn CFDictionarySetValue(dict: Ref, key: Ref, val: Ref);
    fn CFArrayCreateMutable(alloc: Ref, cap: CFIndex, cb: *const c_void) -> Ref;
    fn CFArrayAppendValue(arr: Ref, val: Ref);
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
    let msg = b"CoreMedia[poly]: internal error\n";
    // SAFETY: valid static stderr message followed by abort.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

#[repr(C)]
pub struct Class {
    objc: [usize; 10],
    type_id: usize,
}
// SAFETY: static class records are immutable.
unsafe impl Sync for Class {}

#[repr(C)]
pub struct ConstStr {
    isa: *const Class,
    flags: u32,
    pad: u32,
    ptr: *const u8,
    len: isize,
}
// SAFETY: static constant strings are immutable.
unsafe impl Sync for ConstStr {}

#[repr(C)]
pub struct Shared<T>(*const T);
// SAFETY: points to immutable static constant strings.
unsafe impl<T> Sync for Shared<T> {}

/// Matches CoreFoundation's `Header` layout.
#[repr(C)]
struct Header {
    isa: *const Class,
    info: u64,
    rc: AtomicU64,
    alloc: Ref,
}

static BLOCK_BUF_CLASS: Class = Class { objc: [0; 10], type_id: CF_TYPE_CM_BLOCK_BUFFER };
static FORMAT_DESC_CLASS: Class = Class { objc: [0; 10], type_id: CF_TYPE_CM_FORMAT_DESCRIPTION };
static SAMPLE_BUF_CLASS: Class = Class { objc: [0; 10], type_id: CF_TYPE_CM_SAMPLE_BUFFER };
static CLOCK_CLASS: Class = Class { objc: [0; 10], type_id: CF_TYPE_CM_CLOCK };

#[repr(C)]
struct HostClockObj {
    header: Header,
}
// SAFETY: immortal static host clock singleton.
unsafe impl Sync for HostClockObj {}

static HOST_CLOCK: HostClockObj = HostClockObj {
    header: Header {
        isa: &CLOCK_CLASS,
        info: (CF_TYPE_CM_CLOCK as u64) | (1 << 16),
        rc: AtomicU64::new(1),
        alloc: core::ptr::null(),
    },
};

#[repr(C)]
struct BlockBufObj {
    header: Header,
    state: BlockBufferState,
}

#[repr(C)]
struct FormatDescObj {
    header: Header,
    state: FormatDescriptionState,
}

impl Drop for FormatDescObj {
    fn drop(&mut self) {
        if self.state.extensions_ptr != 0 {
            // SAFETY: retained on creation.
            unsafe { CFRelease(self.state.extensions_ptr as Ref) };
        }
    }
}

#[repr(C)]
struct SampleBufObj {
    header: Header,
    data_buffer: Ref,
    image_buffer: Ref,
    format_desc: Ref,
    state: SampleBufferState,
    attachments: Ref,
    sample_attachments: Ref,
}

impl Drop for SampleBufObj {
    fn drop(&mut self) {
        for r in [self.data_buffer, self.image_buffer, self.format_desc, self.attachments, self.sample_attachments] {
            if !r.is_null() {
                // SAFETY: retained or created owned on construction.
                unsafe { CFRelease(r) };
            }
        }
    }
}

fn new_header(isa: &'static Class, type_id: usize) -> Header {
    Header { isa, info: type_id as u64, rc: AtomicU64::new(1), alloc: core::ptr::null() }
}

fn new_dict() -> Ref {
    // SAFETY: creates an empty CFMutableDictionary with type callbacks.
    unsafe {
        CFDictionaryCreateMutable(
            core::ptr::null(),
            0,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    }
}

fn retain_opt(cf: Ref) -> Ref {
    if cf.is_null() {
        core::ptr::null()
    } else {
        // SAFETY: caller passes a valid CF object.
        unsafe { CFRetain(cf) }
    }
}

fn box_block_buf(state: BlockBufferState) -> Ref {
    Box::into_raw(Box::new(BlockBufObj { header: new_header(&BLOCK_BUF_CLASS, CF_TYPE_CM_BLOCK_BUFFER), state })).cast()
}

fn box_format_desc(state: FormatDescriptionState) -> Ref {
    Box::into_raw(Box::new(FormatDescObj {
        header: new_header(&FORMAT_DESC_CLASS, CF_TYPE_CM_FORMAT_DESCRIPTION),
        state,
    }))
    .cast()
}

fn monotonic_ns() -> u64 {
    let mut tb = MachTimebaseInfo { numer: 1, denom: 1 };
    // SAFETY: valid out pointer to MachTimebaseInfo.
    unsafe {
        let _ = mach_timebase_info(&mut tb);
        let t = mach_absolute_time();
        let d = if tb.denom == 0 { 1 } else { tb.denom as u64 };
        ((t as u128).saturating_mul(tb.numer as u128) / (d as u128)) as u64
    }
}

// ----- CMTime constants & functions -----

#[unsafe(no_mangle)]
pub static kCMTimeZero: CMTime = K_CM_TIME_ZERO;

#[unsafe(no_mangle)]
pub static kCMTimeInvalid: CMTime = K_CM_TIME_INVALID;

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeMake(value: CMTimeValue, timescale: CMTimeScale) -> CMTime {
    CMTime::make(value, timescale)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeMakeWithSeconds(seconds: f64, preferred_timescale: CMTimeScale) -> CMTime {
    CMTime::make_with_seconds(seconds, preferred_timescale)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeGetSeconds(time: CMTime) -> f64 {
    time.get_seconds()
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeAdd(lhs: CMTime, rhs: CMTime) -> CMTime {
    lhs.add_time(rhs)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeSubtract(lhs: CMTime, rhs: CMTime) -> CMTime {
    lhs.sub_time(rhs)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeCompare(time1: CMTime, time2: CMTime) -> i32 {
    time1.compare(time2)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeConvertScale(time: CMTime, new_timescale: CMTimeScale, method: u32) -> CMTime {
    time.convert_scale(new_timescale, method)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeMultiply(time: CMTime, multiplier: i32) -> CMTime {
    time.multiply(multiplier)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeMultiplyByFloat64(time: CMTime, multiplier: f64) -> CMTime {
    time.multiply_by_float64(multiplier)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeMultiplyByRatio(time: CMTime, multiplier: i32, divisor: i32) -> CMTime {
    time.multiply_by_ratio(multiplier, divisor)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeAbsoluteValue(time: CMTime) -> CMTime {
    time.absolute_value()
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeMinimum(time1: CMTime, time2: CMTime) -> CMTime {
    time1.minimum(time2)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeMaximum(time1: CMTime, time2: CMTime) -> CMTime {
    time1.maximum(time2)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeClampToRange(time: CMTime, range: CMTimeRange) -> CMTime {
    time.clamp_to_range(range)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeCopyDescription(_allocator: Ref, time: CMTime) -> Ref {
    let text = alloc::format!(
        "{{value/timescale = {}/{}, flags = 0x{:x}, epoch = {}}}",
        time.value,
        time.timescale,
        time.flags,
        time.epoch
    );
    // SAFETY: valid UTF-8 slice.
    unsafe { CFStringCreateWithBytes(core::ptr::null(), text.as_ptr(), text.len() as CFIndex, CF_STRING_UTF8, 0) }
}

// ----- CMTimeRange functions -----

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeRangeMake(start: CMTime, duration: CMTime) -> CMTimeRange {
    CMTimeRange::make(start, duration)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeRangeGetEnd(range: CMTimeRange) -> CMTime {
    range.get_end()
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeRangeContainsTime(range: CMTimeRange, time: CMTime) -> u8 {
    range.contains_time(time) as u8
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeRangeGetIntersection(range: CMTimeRange, other_range: CMTimeRange) -> CMTimeRange {
    range.get_intersection(other_range)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeRangeGetUnion(range: CMTimeRange, other_range: CMTimeRange) -> CMTimeRange {
    range.get_union(other_range)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMTimeRangeEqual(range1: CMTimeRange, range2: CMTimeRange) -> u8 {
    range1.equal(range2) as u8
}

// ----- CMClock functions -----

#[unsafe(no_mangle)]
pub extern "C" fn CMClockGetHostTimeClock() -> Ref {
    (&raw const HOST_CLOCK) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn CMClockGetTime(_clock: Ref) -> CMTime {
    CMTime::make(monotonic_ns() as i64, 1_000_000_000)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMClockConvertHostTimeToSystemUnits(host_time: CMTime) -> u64 {
    if !host_time.is_numeric() || host_time.value <= 0 {
        return 0;
    }
    ((host_time.value as u128) * 1_000_000_000u128 / (host_time.timescale as u128)) as u64
}

// ----- CMBlockBuffer functions -----

#[unsafe(no_mangle)]
pub extern "C" fn CMBlockBufferGetTypeID() -> CFTypeID {
    CF_TYPE_CM_BLOCK_BUFFER
}

#[unsafe(no_mangle)]
pub extern "C" fn CMBlockBufferCreateEmpty(
    _structure_allocator: Ref,
    capacity: u32,
    _flags: u32,
    out_block_buffer: *mut Ref,
) -> OSStatus {
    if out_block_buffer.is_null() {
        return K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR;
    }
    // SAFETY: checked non-null out pointer.
    unsafe { *out_block_buffer = box_block_buf(BlockBufferState::empty(capacity as usize)) };
    K_CM_BLOCK_BUFFER_NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn CMBlockBufferCreateWithMemoryBlock(
    _structure_allocator: Ref,
    memory_block: *mut c_void,
    block_length: usize,
    _block_allocator: Ref,
    _custom_block_source: *const c_void,
    offset_to_data: usize,
    data_length: usize,
    _flags: u32,
    out_block_buffer: *mut Ref,
) -> OSStatus {
    if out_block_buffer.is_null() {
        return K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR;
    }
    let slice_len = if data_length == 0 { block_length.saturating_sub(offset_to_data) } else { data_length };
    if !memory_block.is_null() {
        let Some(end) = offset_to_data.checked_add(slice_len) else {
            return K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR;
        };
        if end > block_length {
            return K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR;
        }
    }
    let bytes = if memory_block.is_null() || slice_len == 0 {
        poly_coremedia::zero_bytes(slice_len)
    } else {
        // SAFETY: validated `offset_to_data + slice_len <= block_length`.
        unsafe { core::slice::from_raw_parts(memory_block.cast::<u8>().add(offset_to_data), slice_len).to_vec() }
    };
    // SAFETY: checked non-null out pointer.
    unsafe { *out_block_buffer = box_block_buf(BlockBufferState::with_data(bytes)) };
    K_CM_BLOCK_BUFFER_NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn CMBlockBufferAppendMemoryBlock(
    the_buffer: Ref,
    memory_block: *mut c_void,
    block_length: usize,
    _block_allocator: Ref,
    _custom_block_source: *const c_void,
    offset_to_data: usize,
    data_length: usize,
    _flags: u32,
) -> OSStatus {
    if the_buffer.is_null() {
        return K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR;
    }
    // SAFETY: caller passes a `CMBlockBufferRef` created by this framework.
    let bb = unsafe { &mut (*(the_buffer as *mut BlockBufObj)).state };
    let slice_len = if data_length == 0 { block_length.saturating_sub(offset_to_data) } else { data_length };
    if memory_block.is_null() {
        bb.append_zeros(slice_len)
    } else {
        let Some(end) = offset_to_data.checked_add(slice_len) else {
            return K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR;
        };
        if end > block_length {
            return K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR;
        }
        // SAFETY: validated `offset_to_data + slice_len <= block_length`.
        let bytes = unsafe { core::slice::from_raw_parts(memory_block.cast::<u8>().add(offset_to_data), slice_len) };
        bb.append_bytes(bytes)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMBlockBufferAssureBlockMemory(the_buffer: Ref) -> OSStatus {
    if the_buffer.is_null() {
        return K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR;
    }
    // SAFETY: caller passes a `CMBlockBufferRef` created by this framework.
    let bb = unsafe { &mut (*(the_buffer as *mut BlockBufObj)).state };
    bb.ensure_memory()
}

#[unsafe(no_mangle)]
pub extern "C" fn CMBlockBufferCreateContiguous(
    _structure_allocator: Ref,
    source_buffer: Ref,
    _block_allocator: Ref,
    _custom_block_source: *const c_void,
    offset_to_data: usize,
    data_length: usize,
    _flags: u32,
    out_block_buffer: *mut Ref,
) -> OSStatus {
    if source_buffer.is_null() || out_block_buffer.is_null() {
        return K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR;
    }
    // SAFETY: caller passes a `CMBlockBufferRef` created by this framework.
    let src = unsafe { &(*(source_buffer as *const BlockBufObj)).state };
    match src.clone_range(offset_to_data, data_length) {
        Ok(bytes) => {
            // SAFETY: checked non-null out pointer.
            unsafe { *out_block_buffer = box_block_buf(BlockBufferState::with_data(bytes)) };
            K_CM_BLOCK_BUFFER_NO_ERR
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMBlockBufferGetDataLength(the_buffer: Ref) -> usize {
    if the_buffer.is_null() {
        return 0;
    }
    // SAFETY: caller passes a `CMBlockBufferRef` created by this framework.
    unsafe { (*(the_buffer as *const BlockBufObj)).state.data_len() }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMBlockBufferGetDataPointer(
    the_buffer: Ref,
    offset: usize,
    length_at_offset: *mut usize,
    total_length: *mut usize,
    data_pointer: *mut *mut u8,
) -> OSStatus {
    if the_buffer.is_null() {
        return K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR;
    }
    // SAFETY: caller passes a `CMBlockBufferRef` created by this framework.
    let bb = unsafe { &mut (*(the_buffer as *mut BlockBufObj)).state };
    let total = bb.data_len();
    if offset > total {
        return K_CM_BLOCK_BUFFER_BAD_OFFSET_PARAMETER_ERR;
    }
    if !length_at_offset.is_null() {
        // SAFETY: checked non-null.
        unsafe { *length_at_offset = total - offset };
    }
    if !total_length.is_null() {
        // SAFETY: checked non-null.
        unsafe { *total_length = total };
    }
    if !data_pointer.is_null() {
        // SAFETY: offset <= total checked above.
        unsafe { *data_pointer = bb.as_mut_slice().as_mut_ptr().add(offset) };
    }
    K_CM_BLOCK_BUFFER_NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn CMBlockBufferIsRangeContiguous(the_buffer: Ref, offset: usize, length: usize) -> u8 {
    if the_buffer.is_null() {
        return 0;
    }
    // SAFETY: caller passes a `CMBlockBufferRef` created by this framework.
    unsafe { (*(the_buffer as *const BlockBufObj)).state.is_range_contiguous(offset, length) as u8 }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMBlockBufferReplaceDataBytes(
    source_bytes: *const c_void,
    destination_buffer: Ref,
    offset_into_destination: usize,
    data_length: usize,
) -> OSStatus {
    if source_bytes.is_null() || destination_buffer.is_null() {
        return K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR;
    }
    // SAFETY: caller provides readable source bytes and valid `CMBlockBufferRef`.
    let src = unsafe { core::slice::from_raw_parts(source_bytes.cast::<u8>(), data_length) };
    // SAFETY: caller passes a `CMBlockBufferRef` created by this framework.
    let bb = unsafe { &mut (*(destination_buffer as *mut BlockBufObj)).state };
    bb.replace_bytes(offset_into_destination, src)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMBlockBufferCopyDataBytes(
    the_source_buffer: Ref,
    offset_to_data: usize,
    data_length: usize,
    destination: *mut c_void,
) -> OSStatus {
    if the_source_buffer.is_null() || destination.is_null() {
        return K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR;
    }
    // SAFETY: caller passes valid `CMBlockBufferRef` and writable destination slice.
    let bb = unsafe { &(*(the_source_buffer as *const BlockBufObj)).state };
    // SAFETY: caller guarantees `destination` holds `data_length` writable bytes.
    let dst = unsafe { core::slice::from_raw_parts_mut(destination.cast::<u8>(), data_length) };
    bb.copy_data_bytes(offset_to_data, dst)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMBlockBufferFillDataBytes(
    fill_byte: u8,
    destination_buffer: Ref,
    offset_into_destination: usize,
    data_length: usize,
) -> OSStatus {
    if destination_buffer.is_null() {
        return K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR;
    }
    // SAFETY: caller passes a `CMBlockBufferRef` created by this framework.
    let bb = unsafe { &mut (*(destination_buffer as *mut BlockBufObj)).state };
    bb.fill_bytes(offset_into_destination, data_length, fill_byte)
}

#[unsafe(no_mangle)]
pub extern "C" fn CMBlockBufferIsEmpty(the_buffer: Ref) -> u8 {
    if the_buffer.is_null() {
        return 1;
    }
    // SAFETY: caller passes a `CMBlockBufferRef` created by this framework.
    unsafe { (*(the_buffer as *const BlockBufObj)).state.is_empty() as u8 }
}

// ----- CMFormatDescription functions -----

#[unsafe(no_mangle)]
pub extern "C" fn CMFormatDescriptionGetTypeID() -> CFTypeID {
    CF_TYPE_CM_FORMAT_DESCRIPTION
}

#[unsafe(no_mangle)]
pub extern "C" fn CMFormatDescriptionGetMediaType(desc: Ref) -> CMMediaType {
    if desc.is_null() {
        return 0;
    }
    // SAFETY: caller passes a `CMFormatDescriptionRef` created by this framework.
    unsafe { (*(desc as *const FormatDescObj)).state.media_type }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMFormatDescriptionEqual(desc1: Ref, desc2: Ref) -> u8 {
    if desc1 == desc2 {
        return 1;
    }
    if desc1.is_null() || desc2.is_null() {
        return 0;
    }
    // SAFETY: caller passes `CMFormatDescriptionRef` instances created by this framework.
    unsafe { (*(desc1 as *const FormatDescObj)).state.equal(&(*(desc2 as *const FormatDescObj)).state) as u8 }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMFormatDescriptionGetExtensions(desc: Ref) -> Ref {
    if desc.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passes a `CMFormatDescriptionRef` created by this framework.
    unsafe { (*(desc as *const FormatDescObj)).state.extensions_ptr as Ref }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMVideoFormatDescriptionGetCleanAperture(desc: Ref, _origin_is_at_top_left: u8) -> CGRect {
    if desc.is_null() {
        return CGRect::default();
    }
    // SAFETY: caller passes a `CMFormatDescriptionRef` created by this framework.
    unsafe { (*(desc as *const FormatDescObj)).state.clean_aperture() }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMVideoFormatDescriptionGetPresentationDimensions(
    desc: Ref,
    _use_pixel_aspect_ratio: u8,
    _use_clean_aperture: u8,
) -> CGSize {
    if desc.is_null() {
        return CGSize::default();
    }
    // SAFETY: caller passes a `CMFormatDescriptionRef` created by this framework.
    unsafe { (*(desc as *const FormatDescObj)).state.presentation_dimensions() }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMAudioFormatDescriptionCreate(
    _allocator: Ref,
    asbd: *const AudioStreamBasicDescription,
    _layout_size: usize,
    _layout: *const c_void,
    _magic_cookie_size: usize,
    _magic_cookie: *const c_void,
    extensions: Ref,
    out_desc: *mut Ref,
) -> OSStatus {
    if asbd.is_null() || out_desc.is_null() {
        return K_CM_FORMAT_DESCRIPTION_ERROR_INVALID_PARAMETER;
    }
    // SAFETY: caller provides valid ASBD pointer.
    let fmt = unsafe { *asbd };
    let ext = retain_opt(extensions);
    // SAFETY: checked non-null out pointer.
    unsafe { *out_desc = box_format_desc(FormatDescriptionState::audio(fmt, ext as usize)) };
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn CMAudioFormatDescriptionGetStreamBasicDescription(desc: Ref) -> *const AudioStreamBasicDescription {
    if desc.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passes a `CMFormatDescriptionRef` created by this framework.
    let fd = unsafe { &(*(desc as *const FormatDescObj)).state };
    match &fd.audio_asbd {
        Some(a) => a as *const AudioStreamBasicDescription,
        None => core::ptr::null(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMVideoFormatDescriptionCreate(
    _allocator: Ref,
    codec_type: FourCharCode,
    width: i32,
    height: i32,
    extensions: Ref,
    out_desc: *mut Ref,
) -> OSStatus {
    if out_desc.is_null() {
        return K_CM_FORMAT_DESCRIPTION_ERROR_INVALID_PARAMETER;
    }
    let ext = retain_opt(extensions);
    // SAFETY: checked non-null out pointer.
    unsafe { *out_desc = box_format_desc(FormatDescriptionState::video(codec_type, width, height, ext as usize)) };
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn CMVideoFormatDescriptionCreateForImageBuffer(
    _allocator: Ref,
    _image_buffer: Ref,
    out_desc: *mut Ref,
) -> OSStatus {
    if out_desc.is_null() {
        return K_CM_FORMAT_DESCRIPTION_ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null out pointer.
    unsafe { *out_desc = box_format_desc(FormatDescriptionState::video(u32::from_be_bytes(*b"BGRA"), 0, 0, 0)) };
    NO_ERR
}

fn create_video_from_param_sets(
    codec: FourCharCode,
    count: usize,
    ptrs: *const *const u8,
    sizes: *const usize,
    nal_len: i32,
    out_desc: *mut Ref,
) -> OSStatus {
    if out_desc.is_null() || (count > 0 && (ptrs.is_null() || sizes.is_null())) {
        return K_CM_FORMAT_DESCRIPTION_ERROR_INVALID_PARAMETER;
    }
    let mut sets = Vec::with_capacity(count);
    for i in 0..count {
        // SAFETY: caller guarantees `ptrs` and `sizes` have `count` entries.
        unsafe {
            let p = *ptrs.add(i);
            let n = *sizes.add(i);
            if p.is_null() || n == 0 {
                sets.push(Vec::new());
            } else {
                sets.push(core::slice::from_raw_parts(p, n).to_vec());
            }
        }
    }
    // SAFETY: checked non-null out pointer.
    unsafe {
        *out_desc = box_format_desc(FormatDescriptionState::video_with_parameter_sets(codec, nal_len, sets));
    }
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn CMVideoFormatDescriptionCreateFromH264ParameterSets(
    _allocator: Ref,
    parameter_set_count: usize,
    parameter_set_pointers: *const *const u8,
    parameter_set_sizes: *const usize,
    nal_unit_header_length: i32,
    out_desc: *mut Ref,
) -> OSStatus {
    create_video_from_param_sets(
        K_CM_VIDEO_CODEC_TYPE_H264,
        parameter_set_count,
        parameter_set_pointers,
        parameter_set_sizes,
        nal_unit_header_length,
        out_desc,
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn CMVideoFormatDescriptionCreateFromHEVCParameterSets(
    _allocator: Ref,
    parameter_set_count: usize,
    parameter_set_pointers: *const *const u8,
    parameter_set_sizes: *const usize,
    nal_unit_header_length: i32,
    _extensions: Ref,
    out_desc: *mut Ref,
) -> OSStatus {
    create_video_from_param_sets(
        K_CM_VIDEO_CODEC_TYPE_HEVC,
        parameter_set_count,
        parameter_set_pointers,
        parameter_set_sizes,
        nal_unit_header_length,
        out_desc,
    )
}

fn get_param_set_at_index(
    video_desc: Ref,
    index: usize,
    ptr_out: *mut *const u8,
    size_out: *mut usize,
    count_out: *mut usize,
    nal_len_out: *mut i32,
) -> OSStatus {
    if video_desc.is_null() {
        return K_CM_FORMAT_DESCRIPTION_ERROR_INVALID_PARAMETER;
    }
    // SAFETY: caller passes a `CMFormatDescriptionRef` created by this framework.
    let fd = unsafe { &(*(video_desc as *const FormatDescObj)).state };
    if !count_out.is_null() {
        // SAFETY: checked non-null.
        unsafe { *count_out = fd.parameter_set_count() };
    }
    if !nal_len_out.is_null() {
        // SAFETY: checked non-null.
        unsafe { *nal_len_out = fd.nal_unit_header_length };
    }
    let Some(ps) = fd.parameter_set(index) else {
        return K_CM_FORMAT_DESCRIPTION_ERROR_INVALID_PARAMETER;
    };
    if !ptr_out.is_null() {
        // SAFETY: checked non-null.
        unsafe { *ptr_out = ps.as_ptr() };
    }
    if !size_out.is_null() {
        // SAFETY: checked non-null.
        unsafe { *size_out = ps.len() };
    }
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
    video_desc: Ref,
    parameter_set_index: usize,
    parameter_set_pointer_out: *mut *const u8,
    parameter_set_size_out: *mut usize,
    parameter_set_count_out: *mut usize,
    nal_unit_header_length_out: *mut i32,
) -> OSStatus {
    get_param_set_at_index(
        video_desc,
        parameter_set_index,
        parameter_set_pointer_out,
        parameter_set_size_out,
        parameter_set_count_out,
        nal_unit_header_length_out,
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
    video_desc: Ref,
    parameter_set_index: usize,
    parameter_set_pointer_out: *mut *const u8,
    parameter_set_size_out: *mut usize,
    parameter_set_count_out: *mut usize,
    nal_unit_header_length_out: *mut i32,
) -> OSStatus {
    get_param_set_at_index(
        video_desc,
        parameter_set_index,
        parameter_set_pointer_out,
        parameter_set_size_out,
        parameter_set_count_out,
        nal_unit_header_length_out,
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn CMVideoFormatDescriptionGetDimensions(desc: Ref) -> CMVideoDimensions {
    if desc.is_null() {
        return CMVideoDimensions { width: 0, height: 0 };
    }
    // SAFETY: caller passes a `CMFormatDescriptionRef` created by this framework.
    unsafe { (*(desc as *const FormatDescObj)).state.dimensions }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMFormatDescriptionGetMediaSubType(desc: Ref) -> CMMediaType {
    if desc.is_null() {
        return 0;
    }
    // SAFETY: caller passes a `CMFormatDescriptionRef` created by this framework.
    unsafe { (*(desc as *const FormatDescObj)).state.media_sub_type }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMFormatDescriptionGetExtension(desc: Ref, extension_key: Ref) -> Ref {
    if desc.is_null() || extension_key.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passes a `CMFormatDescriptionRef` created by this framework.
    let ext = unsafe { (*(desc as *const FormatDescObj)).state.extensions_ptr as Ref };
    if ext.is_null() {
        return core::ptr::null();
    }
    // SAFETY: `ext` is a retained CFDictionary.
    unsafe { CFDictionaryGetValue(ext, extension_key) }
}

// ----- CMSampleBuffer functions -----

fn make_sample_buffer(data_buffer: Ref, image_buffer: Ref, format_desc: Ref, state: SampleBufferState) -> Ref {
    let attachments = new_dict();
    // SAFETY: creates an empty CFMutableArray holding one empty CFMutableDictionary.
    let sample_attachments = unsafe {
        let arr = CFArrayCreateMutable(core::ptr::null(), 1, &raw const kCFTypeArrayCallBacks);
        let d = new_dict();
        CFArrayAppendValue(arr, d);
        CFRelease(d);
        arr
    };
    Box::into_raw(Box::new(SampleBufObj {
        header: new_header(&SAMPLE_BUF_CLASS, CF_TYPE_CM_SAMPLE_BUFFER),
        data_buffer: retain_opt(data_buffer),
        image_buffer: retain_opt(image_buffer),
        format_desc: retain_opt(format_desc),
        state,
        attachments,
        sample_attachments,
    }))
    .cast()
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferGetTypeID() -> CFTypeID {
    CF_TYPE_CM_SAMPLE_BUFFER
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferCreate(
    _allocator: Ref,
    data_buffer: Ref,
    data_ready: u8,
    _make_data_ready_cb: *const c_void,
    _make_data_ready_refcon: *mut c_void,
    format_description: Ref,
    num_samples: CFIndex,
    num_sample_timing_entries: CFIndex,
    sample_timing_array: *const CMSampleTimingInfo,
    num_sample_size_entries: CFIndex,
    sample_size_array: *const usize,
    out_sample_buffer: *mut Ref,
) -> OSStatus {
    if out_sample_buffer.is_null() {
        return K_CM_SAMPLE_BUFFER_ERROR_INVALID_PARAMETER;
    }
    let timings = if num_sample_timing_entries > 0 && !sample_timing_array.is_null() {
        // SAFETY: caller provides `num_sample_timing_entries` entries.
        unsafe { core::slice::from_raw_parts(sample_timing_array, num_sample_timing_entries as usize).to_vec() }
    } else {
        Vec::new()
    };
    let sizes = if num_sample_size_entries > 0 && !sample_size_array.is_null() {
        // SAFETY: caller provides `num_sample_size_entries` entries.
        unsafe { core::slice::from_raw_parts(sample_size_array, num_sample_size_entries as usize).to_vec() }
    } else {
        Vec::new()
    };
    let state = SampleBufferState::new(num_samples, timings, sizes, data_ready != 0);
    // SAFETY: checked non-null out pointer.
    unsafe {
        *out_sample_buffer = make_sample_buffer(data_buffer, core::ptr::null(), format_description, state);
    }
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferCreateForImageBuffer(
    _allocator: Ref,
    image_buffer: Ref,
    data_ready: u8,
    _make_data_ready_cb: *const c_void,
    _make_data_ready_refcon: *mut c_void,
    format_description: Ref,
    sample_timing: *const CMSampleTimingInfo,
    out_sample_buffer: *mut Ref,
) -> OSStatus {
    if out_sample_buffer.is_null() {
        return K_CM_SAMPLE_BUFFER_ERROR_INVALID_PARAMETER;
    }
    let timings = if !sample_timing.is_null() {
        // SAFETY: caller provides valid `CMSampleTimingInfo`.
        alloc::vec![unsafe { *sample_timing }]
    } else {
        Vec::new()
    };
    let state = SampleBufferState::new(1, timings, Vec::new(), data_ready != 0);
    // SAFETY: checked non-null out pointer.
    unsafe {
        *out_sample_buffer = make_sample_buffer(core::ptr::null(), image_buffer, format_description, state);
    }
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferGetDataBuffer(sbuf: Ref) -> Ref {
    if sbuf.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *const SampleBufObj)).data_buffer }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferGetImageBuffer(sbuf: Ref) -> Ref {
    if sbuf.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *const SampleBufObj)).image_buffer }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferGetFormatDescription(sbuf: Ref) -> Ref {
    if sbuf.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *const SampleBufObj)).format_desc }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferGetNumSamples(sbuf: Ref) -> CFIndex {
    if sbuf.is_null() {
        return 0;
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *const SampleBufObj)).state.num_samples }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferGetPresentationTimeStamp(sbuf: Ref) -> CMTime {
    if sbuf.is_null() {
        return K_CM_TIME_INVALID;
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *const SampleBufObj)).state.presentation_time_stamp() }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferGetOutputPresentationTimeStamp(sbuf: Ref) -> CMTime {
    if sbuf.is_null() {
        return K_CM_TIME_INVALID;
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *const SampleBufObj)).state.output_presentation_time_stamp() }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferSetOutputPresentationTimeStamp(sbuf: Ref, output_pts: CMTime) -> OSStatus {
    if sbuf.is_null() {
        return K_CM_SAMPLE_BUFFER_ERROR_INVALID_PARAMETER;
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *mut SampleBufObj)).state.set_output_presentation_time_stamp(output_pts) }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferGetDuration(sbuf: Ref) -> CMTime {
    if sbuf.is_null() {
        return K_CM_TIME_INVALID;
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *const SampleBufObj)).state.duration() }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferGetOutputDuration(sbuf: Ref) -> CMTime {
    if sbuf.is_null() {
        return K_CM_TIME_INVALID;
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *const SampleBufObj)).state.output_duration() }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferGetDecodeTimeStamp(sbuf: Ref) -> CMTime {
    if sbuf.is_null() {
        return K_CM_TIME_INVALID;
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *const SampleBufObj)).state.decode_time_stamp() }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferGetSampleSize(sbuf: Ref, sample_index: CFIndex) -> usize {
    if sbuf.is_null() || sample_index < 0 {
        return 0;
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *const SampleBufObj)).state.sample_size(sample_index as usize) }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferGetTotalSampleSize(sbuf: Ref) -> usize {
    if sbuf.is_null() {
        return 0;
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *const SampleBufObj)).state.total_sample_size() }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferGetSampleTimingInfo(
    sbuf: Ref,
    sample_index: CFIndex,
    timing_info_out: *mut CMSampleTimingInfo,
) -> OSStatus {
    if sbuf.is_null() || sample_index < 0 || timing_info_out.is_null() {
        return K_CM_SAMPLE_BUFFER_ERROR_INVALID_PARAMETER;
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    let res = unsafe { (*(sbuf as *const SampleBufObj)).state.sample_timing_info(sample_index as usize) };
    match res {
        Ok(info) => {
            // SAFETY: checked non-null out pointer.
            unsafe { *timing_info_out = info };
            NO_ERR
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferIsValid(sbuf: Ref) -> u8 {
    if sbuf.is_null() {
        return 0;
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *const SampleBufObj)).state.valid as u8 }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferDataIsReady(sbuf: Ref) -> u8 {
    if sbuf.is_null() {
        return 0;
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *const SampleBufObj)).state.data_ready as u8 }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferMakeDataReady(sbuf: Ref) -> OSStatus {
    if sbuf.is_null() {
        return K_CM_SAMPLE_BUFFER_ERROR_INVALID_PARAMETER;
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *mut SampleBufObj)).state.make_data_ready() }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferInvalidate(sbuf: Ref) -> OSStatus {
    if sbuf.is_null() {
        return K_CM_SAMPLE_BUFFER_ERROR_INVALID_PARAMETER;
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *mut SampleBufObj)).state.invalidate() }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSampleBufferGetSampleAttachmentsArray(sbuf: Ref, _create_if_necessary: u8) -> Ref {
    if sbuf.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passes a `CMSampleBufferRef` created by this framework.
    unsafe { (*(sbuf as *const SampleBufObj)).sample_attachments }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMSetAttachment(target: Ref, key: Ref, value: Ref, _attachment_mode: u32) {
    if target.is_null() || key.is_null() || value.is_null() {
        return;
    }
    // SAFETY: check type ID stored in header before accessing `attachments`.
    unsafe {
        if (*(target as *const Header)).info == CF_TYPE_CM_SAMPLE_BUFFER as u64 {
            CFDictionarySetValue((*(target as *const SampleBufObj)).attachments, key, value);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CMCopyDictionaryOfAttachments(_allocator: Ref, target: Ref, _attachment_mode: u32) -> Ref {
    if target.is_null() {
        return core::ptr::null();
    }
    // SAFETY: check type ID stored in header before copying attachments.
    unsafe {
        if (*(target as *const Header)).info == CF_TYPE_CM_SAMPLE_BUFFER as u64 {
            CFDictionaryCreateCopy(core::ptr::null(), (*(target as *const SampleBufObj)).attachments)
        } else {
            new_dict()
        }
    }
}

// ----- CoreMedia CFString constants -----

macro_rules! key_const {
    ($static_name:ident, $export_name:ident, $text:literal) => {
        static $static_name: ConstStr = ConstStr {
            isa: &raw const __CFConstantStringClassReference,
            flags: 0x07C8,
            pad: 0,
            ptr: concat!($text, "\0").as_ptr(),
            len: $text.len() as isize,
        };
        #[unsafe(no_mangle)]
        pub static $export_name: Shared<ConstStr> = Shared(&$static_name);
    };
}

key_const!(K_CP_DCI_P3, kCMFormatDescriptionColorPrimaries_DCI_P3, "DCI_P3");
key_const!(K_CP_BT2020, kCMFormatDescriptionColorPrimaries_ITU_R_2020, "ITU_R_2020");
key_const!(K_CP_P3_D65, kCMFormatDescriptionColorPrimaries_P3_D65, "P3_D65");
key_const!(K_EXT_CLL, kCMFormatDescriptionExtension_ContentLightLevelInfo, "ContentLightLevelInfo");
key_const!(K_EXT_DEPTH, kCMFormatDescriptionExtension_Depth, "Depth");
key_const!(K_EXT_FMT_NAME, kCMFormatDescriptionExtension_FormatName, "FormatName");
key_const!(K_EXT_FULL_RANGE, kCMFormatDescriptionExtension_FullRangeVideo, "FullRangeVideo");
key_const!(K_EXT_MDCV, kCMFormatDescriptionExtension_MasteringDisplayColorVolume, "MasteringDisplayColorVolume");
key_const!(
    K_EXT_ATOMS,
    kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms,
    "SampleDescriptionExtensionAtoms"
);
key_const!(K_TF_BT2020, kCMFormatDescriptionTransferFunction_ITU_R_2020, "ITU_R_2020");
key_const!(K_TF_HLG, kCMFormatDescriptionTransferFunction_ITU_R_2100_HLG, "ITU_R_2100_HLG");
key_const!(K_TF_LINEAR, kCMFormatDescriptionTransferFunction_Linear, "Linear");
key_const!(K_TF_PQ, kCMFormatDescriptionTransferFunction_SMPTE_ST_2084_PQ, "SMPTE_ST_2084_PQ");
key_const!(K_TF_428_1, kCMFormatDescriptionTransferFunction_SMPTE_ST_428_1, "SMPTE_ST_428_1");
key_const!(K_TF_SRGB, kCMFormatDescriptionTransferFunction_sRGB, "sRGB");
key_const!(K_YCBCR_2020, kCMFormatDescriptionYCbCrMatrix_ITU_R_2020, "ITU_R_2020");
key_const!(K_SA_DISPLAY_IMM, kCMSampleAttachmentKey_DisplayImmediately, "DisplayImmediately");
key_const!(K_SA_DEPENDED, kCMSampleAttachmentKey_IsDependedOnByOthers, "IsDependedOnByOthers");
key_const!(K_SA_NOT_SYNC, kCMSampleAttachmentKey_NotSync, "NotSync");
key_const!(K_SBA_RESET_DEC, kCMSampleBufferAttachmentKey_ResetDecoderBeforeDecoding, "ResetDecoderBeforeDecoding");
