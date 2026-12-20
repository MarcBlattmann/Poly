//! Poly's own `VideoToolbox.framework`: thin Mach-O dylib shim over
//! `poly-coremedia`, exporting all 57 symbols imported by Chrome for macOS.
//!
//! `VTIsHardwareDecodeSupported` returns `false` and hardware decoder/encoder
//! session creation returns `kVTVideoDecoderNotAvailableNowErr` /
//! `kVTVideoEncoderNotAvailableNowErr` so Chrome cleanly falls back to its
//! built-in software FFmpeg/libvpx/libaom codecs.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals, clippy::not_unsafe_ptr_arg_deref)]

extern crate alloc;

use alloc::boxed::Box;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_void;
use core::sync::atomic::AtomicU64;
use poly_coremedia::{
    CMTime, FourCharCode, K_VT_INVALID_SESSION_ERR, K_VT_PARAMETER_ERR, K_VT_PIXEL_TRANSFER_NOT_SUPPORTED_ERR,
    K_VT_VIDEO_DECODER_NOT_AVAILABLE_NOW_ERR, K_VT_VIDEO_ENCODER_NOT_AVAILABLE_NOW_ERR, NO_ERR, OSStatus,
    VTSessionProps,
};

type Ref = *const c_void;
type CFIndex = isize;
type CFTypeID = usize;

const CF_TYPE_VT_SESSION: usize = 320;
const CF_TYPE_VT_DECOMPRESSION_SESSION: usize = 321;
const CF_TYPE_VT_COMPRESSION_SESSION: usize = 322;
const CF_TYPE_VT_PIXEL_TRANSFER_SESSION: usize = 323;

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;

    static __CFConstantStringClassReference: Class;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;

    fn CFRetain(cf: Ref) -> Ref;
    fn CFRelease(cf: Ref);
    fn CFGetTypeID(cf: Ref) -> CFTypeID;
    fn CFDictionaryGetTypeID() -> CFTypeID;
    fn CFDictionaryCreateMutable(alloc: Ref, cap: CFIndex, kcb: *const c_void, vcb: *const c_void) -> Ref;
    fn CFDictionarySetValue(dict: Ref, key: Ref, val: Ref);
    fn CFDictionaryApplyFunction(dict: Ref, applier: extern "C" fn(Ref, Ref, *mut c_void), context: *mut c_void);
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
    let msg = b"VideoToolbox[poly]: internal error\n";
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

#[repr(C)]
struct Header {
    isa: *const Class,
    info: u64,
    rc: AtomicU64,
    alloc: Ref,
}

static VT_SESSION_CLASS: Class = Class { objc: [0; 10], type_id: CF_TYPE_VT_SESSION };
static VT_DEC_CLASS: Class = Class { objc: [0; 10], type_id: CF_TYPE_VT_DECOMPRESSION_SESSION };
static VT_ENC_CLASS: Class = Class { objc: [0; 10], type_id: CF_TYPE_VT_COMPRESSION_SESSION };
static VT_XFER_CLASS: Class = Class { objc: [0; 10], type_id: CF_TYPE_VT_PIXEL_TRANSFER_SESSION };

#[repr(C)]
struct SessionObj {
    header: Header,
    props: VTSessionProps,
}

impl Drop for SessionObj {
    fn drop(&mut self) {
        for (&_k, &v) in self.props.iter() {
            if v != 0 {
                // SAFETY: retained when stored via `VTSessionSetProperty`.
                unsafe { CFRelease(v as Ref) };
            }
        }
    }
}

fn new_session(class: &'static Class, type_id: usize) -> Ref {
    let _ = (&VT_SESSION_CLASS, &VT_DEC_CLASS, &VT_ENC_CLASS);
    Box::into_raw(Box::new(SessionObj {
        header: Header { isa: class, info: type_id as u64, rc: AtomicU64::new(1), alloc: core::ptr::null() },
        props: VTSessionProps::new(),
    }))
    .cast()
}

fn check_active_session(session: Ref) -> Result<&'static mut SessionObj, OSStatus> {
    if session.is_null() {
        return Err(K_VT_INVALID_SESSION_ERR);
    }
    // SAFETY: caller passes a session handle created by this framework.
    let s = unsafe { &mut *(session as *mut SessionObj) };
    if s.props.is_invalidated() {
        return Err(K_VT_INVALID_SESSION_ERR);
    }
    Ok(s)
}

// ----- VideoToolbox functions -----

#[unsafe(no_mangle)]
pub extern "C" fn VTIsHardwareDecodeSupported(_codec_type: FourCharCode) -> u8 {
    // Report no hardware decoder so Chrome cleanly uses its software decoders.
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn VTRegisterSupplementalVideoDecoderIfAvailable(_codec_type: FourCharCode) {}

#[unsafe(no_mangle)]
pub extern "C" fn VTDecompressionSessionGetTypeID() -> CFTypeID {
    CF_TYPE_VT_DECOMPRESSION_SESSION
}

#[unsafe(no_mangle)]
pub extern "C" fn VTDecompressionSessionCreate(
    _allocator: Ref,
    _video_format_description: Ref,
    _video_decoder_specification: Ref,
    _destination_image_buffer_attributes: Ref,
    _output_callback: *const c_void,
    decompression_session_out: *mut Ref,
) -> OSStatus {
    if decompression_session_out.is_null() {
        return K_VT_PARAMETER_ERR;
    }
    // SAFETY: checked non-null out pointer.
    unsafe { *decompression_session_out = core::ptr::null() };
    K_VT_VIDEO_DECODER_NOT_AVAILABLE_NOW_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn VTDecompressionSessionCanAcceptFormatDescription(session: Ref, new_format_desc: Ref) -> u8 {
    if check_active_session(session).is_err() || new_format_desc.is_null() {
        return 0;
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn VTDecompressionSessionDecodeFrame(
    session: Ref,
    _sample_buffer: Ref,
    _decode_flags: u32,
    _source_frame_ref_con: *mut c_void,
    _info_flags_out: *mut u32,
) -> OSStatus {
    if check_active_session(session).is_err() {
        return K_VT_INVALID_SESSION_ERR;
    }
    K_VT_VIDEO_DECODER_NOT_AVAILABLE_NOW_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn VTDecompressionSessionWaitForAsynchronousFrames(session: Ref) -> OSStatus {
    if check_active_session(session).is_err() {
        return K_VT_INVALID_SESSION_ERR;
    }
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn VTDecompressionSessionFinishDelayedFrames(session: Ref) -> OSStatus {
    if check_active_session(session).is_err() {
        return K_VT_INVALID_SESSION_ERR;
    }
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn VTDecompressionSessionInvalidate(session: Ref) {
    if !session.is_null() {
        // SAFETY: caller passes a session handle created by this framework.
        unsafe { (*(session as *mut SessionObj)).props.invalidate() };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn VTCompressionSessionGetTypeID() -> CFTypeID {
    CF_TYPE_VT_COMPRESSION_SESSION
}

#[unsafe(no_mangle)]
pub extern "C" fn VTCompressionSessionCreate(
    _allocator: Ref,
    width: i32,
    height: i32,
    _codec_type: FourCharCode,
    _encoder_specification: Ref,
    _source_image_buffer_attributes: Ref,
    _compressed_data_allocator: Ref,
    _output_callback: *const c_void,
    _output_callback_ref_con: *mut c_void,
    compression_session_out: *mut Ref,
) -> OSStatus {
    if compression_session_out.is_null() {
        return K_VT_PARAMETER_ERR;
    }
    // SAFETY: checked non-null out pointer.
    unsafe { *compression_session_out = core::ptr::null() };
    if width <= 0 || height <= 0 {
        return K_VT_PARAMETER_ERR;
    }
    K_VT_VIDEO_ENCODER_NOT_AVAILABLE_NOW_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn VTCompressionSessionPrepareToEncodeFrames(session: Ref) -> OSStatus {
    if check_active_session(session).is_err() {
        return K_VT_INVALID_SESSION_ERR;
    }
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn VTCompressionSessionGetPixelBufferPool(_session: Ref) -> Ref {
    core::ptr::null()
}

#[unsafe(no_mangle)]
pub extern "C" fn VTCompressionSessionEncodeFrame(
    session: Ref,
    _image_buffer: Ref,
    _presentation_time_stamp: CMTime,
    _duration: CMTime,
    _frame_properties: Ref,
    _source_frame_ref_con: *mut c_void,
    _info_flags_out: *mut u32,
) -> OSStatus {
    if check_active_session(session).is_err() {
        return K_VT_INVALID_SESSION_ERR;
    }
    K_VT_VIDEO_ENCODER_NOT_AVAILABLE_NOW_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn VTCompressionSessionCompleteFrames(session: Ref, _complete_until_pts: CMTime) -> OSStatus {
    if check_active_session(session).is_err() {
        return K_VT_INVALID_SESSION_ERR;
    }
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn VTCompressionSessionInvalidate(session: Ref) {
    if !session.is_null() {
        // SAFETY: caller passes a session handle created by this framework.
        unsafe { (*(session as *mut SessionObj)).props.invalidate() };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn VTPixelTransferSessionGetTypeID() -> CFTypeID {
    CF_TYPE_VT_PIXEL_TRANSFER_SESSION
}

#[unsafe(no_mangle)]
pub extern "C" fn VTPixelTransferSessionCreate(_allocator: Ref, pixel_transfer_session_out: *mut Ref) -> OSStatus {
    if pixel_transfer_session_out.is_null() {
        return K_VT_PARAMETER_ERR;
    }
    // SAFETY: checked non-null out pointer.
    unsafe { *pixel_transfer_session_out = new_session(&VT_XFER_CLASS, CF_TYPE_VT_PIXEL_TRANSFER_SESSION) };
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn VTPixelTransferSessionTransferImage(
    session: Ref,
    _source_buffer: Ref,
    _destination_buffer: Ref,
) -> OSStatus {
    if check_active_session(session).is_err() {
        return K_VT_INVALID_SESSION_ERR;
    }
    K_VT_PIXEL_TRANSFER_NOT_SUPPORTED_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn VTPixelTransferSessionInvalidate(session: Ref) {
    if !session.is_null() {
        // SAFETY: caller passes a session handle created by this framework.
        unsafe { (*(session as *mut SessionObj)).props.invalidate() };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn VTSessionSetProperty(session: Ref, property_key: Ref, property_value: Ref) -> OSStatus {
    let s = match check_active_session(session) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if property_key.is_null() {
        return K_VT_PARAMETER_ERR;
    }
    if let Ok(prev) = s.props.get(property_key as usize)
        && prev != 0
    {
        // SAFETY: previously retained value for this key.
        unsafe { CFRelease(prev as Ref) };
    }
    if !property_value.is_null() {
        // SAFETY: retains value stored in session property map.
        unsafe { CFRetain(property_value) };
    }
    s.props.set(property_key as usize, property_value as usize)
}

struct SetPropsCtx {
    session: Ref,
    status: OSStatus,
}

extern "C" fn set_prop_applier(key: Ref, value: Ref, ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: stack `SetPropsCtx` valid for duration of `CFDictionaryApplyFunction`.
    let c = unsafe { &mut *(ctx as *mut SetPropsCtx) };
    let st = VTSessionSetProperty(c.session, key, value);
    if c.status == NO_ERR && st != NO_ERR {
        c.status = st;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn VTSessionSetProperties(session: Ref, property_dictionary: Ref) -> OSStatus {
    if check_active_session(session).is_err() {
        return K_VT_INVALID_SESSION_ERR;
    }
    if property_dictionary.is_null() {
        return K_VT_PARAMETER_ERR;
    }
    // SAFETY: validates CFDictionary type ID before iterating.
    unsafe {
        if CFGetTypeID(property_dictionary) != CFDictionaryGetTypeID() {
            return K_VT_PARAMETER_ERR;
        }
        let mut ctx = SetPropsCtx { session, status: NO_ERR };
        CFDictionaryApplyFunction(property_dictionary, set_prop_applier, (&raw mut ctx).cast());
        ctx.status
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn VTSessionCopyProperty(
    session: Ref,
    property_key: Ref,
    _allocator: Ref,
    property_value_out: *mut Ref,
) -> OSStatus {
    let s = match check_active_session(session) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if property_key.is_null() || property_value_out.is_null() {
        return K_VT_PARAMETER_ERR;
    }
    match s.props.get(property_key as usize) {
        Ok(val) => {
            let cf = val as Ref;
            // SAFETY: caller owns the returned retained value.
            unsafe { *property_value_out = if cf.is_null() { cf } else { CFRetain(cf) } };
            NO_ERR
        }
        Err(e) => {
            // SAFETY: checked non-null out pointer.
            unsafe { *property_value_out = core::ptr::null() };
            e
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn VTSessionCopySupportedPropertyDictionary(
    session: Ref,
    supported_property_dictionary_out: *mut Ref,
) -> OSStatus {
    let s = match check_active_session(session) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if supported_property_dictionary_out.is_null() {
        return K_VT_PARAMETER_ERR;
    }
    // SAFETY: creates a CFMutableDictionary populated with set property keys.
    let dict = unsafe {
        CFDictionaryCreateMutable(
            core::ptr::null(),
            0,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    };
    for (&k, &v) in s.props.iter() {
        if k != 0 && v != 0 {
            // SAFETY: valid CF key and value stored in `s.props`.
            unsafe { CFDictionarySetValue(dict, k as Ref, v as Ref) };
        }
    }
    // SAFETY: checked non-null out pointer.
    unsafe { *supported_property_dictionary_out = dict };
    NO_ERR
}

// ----- VideoToolbox CFString constants -----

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

key_const!(K_COMP_ALLOW_REORDER, kVTCompressionPropertyKey_AllowFrameReordering, "AllowFrameReordering");
key_const!(K_COMP_AVG_BITRATE, kVTCompressionPropertyKey_AverageBitRate, "AverageBitRate");
key_const!(K_COMP_BASE_FPS, kVTCompressionPropertyKey_BaseLayerFrameRateFraction, "BaseLayerFrameRateFraction");
key_const!(K_COMP_CALC_MSE, kVTCompressionPropertyKey_CalculateMeanSquaredError, "CalculateMeanSquaredError");
key_const!(K_COMP_COLOR_PRIM, kVTCompressionPropertyKey_ColorPrimaries, "ColorPrimaries");
key_const!(K_COMP_CLL, kVTCompressionPropertyKey_ContentLightLevelInfo, "ContentLightLevelInfo");
key_const!(K_COMP_ENC_ID, kVTCompressionPropertyKey_EncoderID, "EncoderID");
key_const!(K_COMP_EXP_FPS, kVTCompressionPropertyKey_ExpectedFrameRate, "ExpectedFrameRate");
key_const!(K_COMP_HDR_MODE, kVTCompressionPropertyKey_HDRMetadataInsertionMode, "HDRMetadataInsertionMode");
key_const!(K_COMP_MDCV, kVTCompressionPropertyKey_MasteringDisplayColorVolume, "MasteringDisplayColorVolume");
key_const!(K_COMP_MAX_DELAY, kVTCompressionPropertyKey_MaxFrameDelayCount, "MaxFrameDelayCount");
key_const!(K_COMP_MAX_KF, kVTCompressionPropertyKey_MaxKeyFrameInterval, "MaxKeyFrameInterval");
key_const!(K_COMP_MAX_KF_DUR, kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, "MaxKeyFrameIntervalDuration");
key_const!(K_COMP_OUT_BITS, kVTCompressionPropertyKey_OutputBitDepth, "OutputBitDepth");
key_const!(K_COMP_PT_PROPS, kVTCompressionPropertyKey_PixelTransferProperties, "PixelTransferProperties");
key_const!(K_COMP_PROFILE, kVTCompressionPropertyKey_ProfileLevel, "ProfileLevel");
key_const!(K_COMP_REALTIME, kVTCompressionPropertyKey_RealTime, "RealTime");
key_const!(K_COMP_REF_CNT, kVTCompressionPropertyKey_ReferenceBufferCount, "ReferenceBufferCount");
key_const!(K_COMP_TF, kVTCompressionPropertyKey_TransferFunction, "TransferFunction");
key_const!(
    K_COMP_HW_ENC,
    kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
    "UsingHardwareAcceleratedVideoEncoder"
);
key_const!(K_COMP_YCBCR, kVTCompressionPropertyKey_YCbCrMatrix, "YCbCrMatrix");
key_const!(K_ENC_BASE_QP, kVTEncodeFrameOptionKey_BaseFrameQP, "BaseFrameQP");
key_const!(K_ENC_FORCE_KF, kVTEncodeFrameOptionKey_ForceKeyFrame, "ForceKeyFrame");
key_const!(K_HDR_AUTO, kVTHDRMetadataInsertionMode_Auto, "Auto");
key_const!(K_PT_SCALING, kVTPixelTransferPropertyKey_ScalingMode, "ScalingMode");
key_const!(K_PL_H264_BASE, kVTProfileLevel_H264_Baseline_AutoLevel, "H264_Baseline_AutoLevel");
key_const!(K_PL_H264_HIGH, kVTProfileLevel_H264_High_AutoLevel, "H264_High_AutoLevel");
key_const!(K_PL_H264_MAIN, kVTProfileLevel_H264_Main_AutoLevel, "H264_Main_AutoLevel");
key_const!(K_PL_HEVC_MAIN10, kVTProfileLevel_HEVC_Main10_AutoLevel, "HEVC_Main10_AutoLevel");
key_const!(K_PL_HEVC_MAIN42210, kVTProfileLevel_HEVC_Main42210_AutoLevel, "HEVC_Main42210_AutoLevel");
key_const!(K_PL_HEVC_MAIN, kVTProfileLevel_HEVC_Main_AutoLevel, "HEVC_Main_AutoLevel");
key_const!(K_SA_QM, kVTSampleAttachmentKey_QualityMetrics, "QualityMetrics");
key_const!(K_QM_CB, kVTSampleAttachmentQualityMetricsKey_ChromaBlueMeanSquaredError, "ChromaBlueMeanSquaredError");
key_const!(K_QM_CR, kVTSampleAttachmentQualityMetricsKey_ChromaRedMeanSquaredError, "ChromaRedMeanSquaredError");
key_const!(K_QM_LUMA, kVTSampleAttachmentQualityMetricsKey_LumaMeanSquaredError, "LumaMeanSquaredError");
key_const!(K_SM_CROP, kVTScalingMode_CropSourceToCleanAperture, "CropSourceToCleanAperture");
key_const!(
    K_DEC_ENABLE_HW,
    kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder,
    "EnableHardwareAcceleratedVideoDecoder"
);
key_const!(
    K_DEC_REQ_HW,
    kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder,
    "RequireHardwareAcceleratedVideoDecoder"
);
key_const!(
    K_ENC_ENABLE_HW,
    kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder,
    "EnableHardwareAcceleratedVideoEncoder"
);
key_const!(K_ENC_LOW_LAT, kVTVideoEncoderSpecification_EnableLowLatencyRateControl, "EnableLowLatencyRateControl");
key_const!(
    K_ENC_REQ_HW,
    kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder,
    "RequireHardwareAcceleratedVideoEncoder"
);
