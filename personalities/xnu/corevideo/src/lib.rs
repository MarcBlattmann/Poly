//! Poly's own `CoreVideo.framework`: a thin Mach-O dylib shim over
//! [`poly_corevideo`], linked against Poly's `libSystem.B.dylib`,
//! `CoreFoundation.framework`, and `IOSurface.framework`.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals, clippy::not_unsafe_ptr_arg_deref)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::{c_char, c_void};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use poly_corevideo::{
    ALL_PIXEL_FORMAT_TYPES, BufferLayout, CGRect, CGSize, CVOptionFlags, CVReturn, CVTime, CVTimeStamp,
    DEFAULT_ROW_ALIGNMENT, DisplayLinkOutputCallback, DisplayLinkState, K_CV_PIXEL_BUFFER_POOL_FLUSH_EXCESS_BUFFERS,
    K_CV_RETURN_ALLOCATION_FAILED, K_CV_RETURN_INVALID_ARGUMENT, K_CV_RETURN_PIXEL_BUFFER_NOT_METAL_COMPATIBLE,
    K_CV_RETURN_SUCCESS, K_CV_RETURN_WOULD_EXCEED_ALLOCATION_THRESHOLD, LockState, MetalTextureCacheState, OSType,
    PlaneLayout, PoolConfig, describe_pixel_format, is_compressed_pixel_format_available,
};

type Ref = *const c_void;
type Boolean = u8;
type CFIndex = isize;
type CFTypeID = usize;

const CF_STRING_UTF8: u32 = 0x0800_0100;
const CF_NUMBER_SINT32: isize = 3;
const CF_NUMBER_SINT64: isize = 4;

// Distinct stable CFTypeIDs for CoreVideo objects.
const TYPE_PIXEL_BUFFER: usize = 340;
const TYPE_PIXEL_BUFFER_POOL: usize = 341;
const TYPE_DISPLAY_LINK: usize = 342;
const TYPE_METAL_TEXTURE_CACHE: usize = 343;
const TYPE_METAL_TEXTURE: usize = 344;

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
// SAFETY: points to immutable static constant data.
unsafe impl<T> Sync for Shared<T> {}

#[repr(C)]
struct Header {
    isa: *const Class,
    info: u64,
    rc: AtomicU64,
    alloc: Ref,
}

impl Header {
    const fn new(class: &'static Class, type_id: usize) -> Self {
        Self { isa: class, info: type_id as u64, rc: AtomicU64::new(1), alloc: core::ptr::null() }
    }
}

static PIXEL_BUFFER_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_PIXEL_BUFFER };
static POOL_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_PIXEL_BUFFER_POOL };
static DISPLAY_LINK_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_DISPLAY_LINK };
static METAL_CACHE_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_METAL_TEXTURE_CACHE };
static METAL_TEX_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_METAL_TEXTURE };

#[repr(C)]
struct MachTimebaseInfo {
    numer: u32,
    denom: u32,
}

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn posix_memalign(out: *mut *mut c_void, align: usize, n: usize) -> i32;
    fn memset(p: *mut c_void, c: i32, n: usize) -> *mut c_void;
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut MachTimebaseInfo) -> i32;
    fn pthread_create(
        thread: *mut usize,
        attr: *const c_void,
        start_routine: extern "C" fn(*mut c_void) -> *mut c_void,
        arg: *mut c_void,
    ) -> i32;
    fn pthread_detach(thread: usize) -> i32;
    fn usleep(usec: u32) -> i32;

    static __CFConstantStringClassReference: Class;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    static kCFTypeArrayCallBacks: c_void;
    static kCFBooleanTrue: Ref;
    static kCFBooleanFalse: Ref;

    fn CFRetain(cf: Ref) -> Ref;
    fn CFRelease(cf: Ref);
    fn CFGetTypeID(cf: Ref) -> CFTypeID;
    fn CFStringGetTypeID() -> CFTypeID;
    fn CFNumberGetTypeID() -> CFTypeID;
    fn CFDictionaryGetTypeID() -> CFTypeID;
    fn CFStringGetLength(s: Ref) -> CFIndex;
    fn CFStringGetMaximumSizeForEncoding(len: CFIndex, enc: u32) -> CFIndex;
    fn CFStringGetCString(s: Ref, buf: *mut c_char, size: CFIndex, enc: u32) -> Boolean;
    fn CFStringCreateWithBytes(alloc: Ref, bytes: *const u8, len: CFIndex, enc: u32, ext: Boolean) -> Ref;
    fn CFNumberCreate(alloc: Ref, the_type: isize, value_ptr: *const c_void) -> Ref;
    fn CFNumberGetValue(num: Ref, the_type: isize, value_ptr: *mut c_void) -> Boolean;
    fn CFArrayCreate(alloc: Ref, values: *const Ref, num_values: CFIndex, cb: *const c_void) -> Ref;
    fn CFDictionaryCreateMutable(alloc: Ref, cap: CFIndex, kcb: *const c_void, vcb: *const c_void) -> Ref;
    fn CFDictionaryCreateCopy(alloc: Ref, dict: Ref) -> Ref;
    fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
    fn CFDictionaryContainsKey(dict: Ref, key: Ref) -> Boolean;
    fn CFDictionarySetValue(dict: Ref, key: Ref, val: Ref);
    fn CFDictionaryRemoveValue(dict: Ref, key: Ref);
    fn CFDictionaryRemoveAllValues(dict: Ref);
    fn CFDictionaryApplyFunction(dict: Ref, applier: extern "C" fn(Ref, Ref, *mut c_void), context: *mut c_void);

    fn IOSurfaceGetTypeID() -> CFTypeID;
    fn IOSurfaceGetWidth(surface: Ref) -> usize;
    fn IOSurfaceGetHeight(surface: Ref) -> usize;
    fn IOSurfaceGetBytesPerRow(surface: Ref) -> usize;
    fn IOSurfaceGetPixelFormat(surface: Ref) -> u32;
    fn IOSurfaceGetAllocSize(surface: Ref) -> usize;
    fn IOSurfaceGetBaseAddress(surface: Ref) -> *mut c_void;
    fn IOSurfaceGetPlaneCount(surface: Ref) -> usize;
    fn IOSurfaceGetWidthOfPlane(surface: Ref, plane: usize) -> usize;
    fn IOSurfaceGetHeightOfPlane(surface: Ref, plane: usize) -> usize;
    fn IOSurfaceGetBytesPerRowOfPlane(surface: Ref, plane: usize) -> usize;
    fn IOSurfaceGetBaseAddressOfPlane(surface: Ref, plane: usize) -> *mut c_void;
    fn IOSurfaceLock(surface: Ref, options: u32, seed: *mut u32) -> i32;
    fn IOSurfaceUnlock(surface: Ref, options: u32, seed: *mut u32) -> i32;
}

struct Malloc;

// SAFETY: delegates to libSystem's malloc/posix_memalign/realloc/free.
unsafe impl GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: plain C call.
            unsafe { malloc(layout.size().max(1)) as *mut u8 }
        } else {
            let mut p = core::ptr::null_mut();
            // SAFETY: valid out pointer.
            let r = unsafe { posix_memalign(&mut p, layout.align(), layout.size().max(1)) };
            if r == 0 { p as *mut u8 } else { core::ptr::null_mut() }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        // SAFETY: `ptr` came from malloc/posix_memalign.
        unsafe { free(ptr as *mut c_void) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: `ptr` came from malloc.
            unsafe { realloc(ptr as *mut c_void, new_size.max(1)) as *mut u8 }
        } else {
            // SAFETY: allocate, copy, free.
            unsafe {
                let new = self.alloc(Layout::from_size_align_unchecked(new_size, layout.align()));
                if !new.is_null() {
                    core::ptr::copy_nonoverlapping(ptr, new, layout.size().min(new_size));
                    self.dealloc(ptr, layout);
                }
                new
            }
        }
    }
}

#[global_allocator]
static HEAP: Malloc = Malloc;

fn crash(msg: &str) -> ! {
    // SAFETY: valid stderr buffers.
    unsafe {
        write(2, b"CoreVideo: ".as_ptr() as *const c_void, 11);
        write(2, msg.as_ptr() as *const c_void, msg.len());
        write(2, b"\n".as_ptr() as *const c_void, 1);
        core::arch::asm!("ud2", options(noreturn));
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    crash("internal error")
}

#[unsafe(no_mangle)]
extern "C" fn __atomic_load_16(_p: *const u8, _order: i32) -> u128 {
    crash("16-byte atomics are not supported")
}

fn retain(cf: Ref) -> Ref {
    if cf.is_null() {
        return core::ptr::null();
    }
    // SAFETY: every CoreVideo object starts with `Header`.
    unsafe { (*(cf as *const Header)).rc.fetch_add(1, Ordering::Relaxed) };
    cf
}

unsafe fn release_as<T>(cf: Ref) {
    if cf.is_null() {
        return;
    }
    // SAFETY: caller guarantees `cf` was boxed as `T` with `Header` first.
    let h = unsafe { &*(cf as *const Header) };
    if h.rc.fetch_sub(1, Ordering::AcqRel) == 1 {
        // SAFETY: last reference dropped.
        unsafe { drop(Box::from_raw(cf as *mut T)) };
    }
}

fn cf_str_to_rust(cf: Ref) -> Option<String> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: checks CFString type ID before calling CFString APIs.
    unsafe {
        if CFGetTypeID(cf) != CFStringGetTypeID() {
            return None;
        }
        let len = CFStringGetLength(cf);
        let cap = CFStringGetMaximumSizeForEncoding(len, CF_STRING_UTF8).max(0) as usize + 1;
        let mut buf = alloc::vec![0u8; cap];
        if CFStringGetCString(cf, buf.as_mut_ptr() as *mut c_char, cap as CFIndex, CF_STRING_UTF8) == 0 {
            return None;
        }
        let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Some(String::from_utf8_lossy(&buf[..nul]).into_owned())
    }
}

fn rust_to_cf_str(s: &str) -> Ref {
    // SAFETY: valid UTF-8 slice.
    unsafe { CFStringCreateWithBytes(core::ptr::null(), s.as_ptr(), s.len() as CFIndex, CF_STRING_UTF8, 0) }
}

fn new_cf_dict() -> Ref {
    // SAFETY: valid CoreFoundation dictionary callbacks.
    unsafe {
        CFDictionaryCreateMutable(
            core::ptr::null(),
            0,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    }
}

fn dict_get_i64(dict: Ref, key: &str) -> Option<i64> {
    if dict.is_null() {
        return None;
    }
    // SAFETY: verifies CFDictionary type ID before reading.
    if unsafe { CFGetTypeID(dict) != CFDictionaryGetTypeID() } {
        return None;
    }
    let k = rust_to_cf_str(key);
    // SAFETY: looks up key and releases temporary CFString.
    let val = unsafe {
        let v = CFDictionaryGetValue(dict, k);
        CFRelease(k);
        v
    };
    if val.is_null() {
        return None;
    }
    // SAFETY: verifies CFNumber type ID before reading value.
    unsafe {
        if CFGetTypeID(val) != CFNumberGetTypeID() {
            return None;
        }
        let mut out = 0i64;
        if CFNumberGetValue(val, CF_NUMBER_SINT64, (&raw mut out) as *mut c_void) != 0 { Some(out) } else { None }
    }
}

fn cf_number_i32(v: i32) -> Ref {
    // SAFETY: stack pointer valid for duration of call.
    unsafe { CFNumberCreate(core::ptr::null(), CF_NUMBER_SINT32, (&raw const v) as *const c_void) }
}

fn dict_set_cf(dict: Ref, key: &str, val: Ref) {
    if dict.is_null() || val.is_null() {
        return;
    }
    let k = rust_to_cf_str(key);
    // SAFETY: sets entry and releases temporary key.
    unsafe {
        CFDictionarySetValue(dict, k, val);
        CFRelease(k);
    }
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

// ---------------------------------------------------------------------------
// Exported string key constants
// ---------------------------------------------------------------------------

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

key_const!(K_IB_AMBIENT_VIEWING, kCVImageBufferAmbientViewingEnvironmentKey, "CVImageBufferAmbientViewingEnvironment");
key_const!(K_IB_CLEAN_AP_H, kCVImageBufferCleanApertureHeightKey, "Height");
key_const!(K_IB_CLEAN_AP_HOFF, kCVImageBufferCleanApertureHorizontalOffsetKey, "HorizontalOffset");
key_const!(K_IB_CLEAN_AP, kCVImageBufferCleanApertureKey, "CVImageBufferCleanAperture");
key_const!(K_IB_CLEAN_AP_VOFF, kCVImageBufferCleanApertureVerticalOffsetKey, "VerticalOffset");
key_const!(K_IB_CLEAN_AP_W, kCVImageBufferCleanApertureWidthKey, "Width");
key_const!(K_IB_CP_KEY, kCVImageBufferColorPrimariesKey, "CVImageBufferColorPrimaries");
key_const!(K_IB_CP_DCI_P3, kCVImageBufferColorPrimaries_DCI_P3, "DCI_P3");
key_const!(K_IB_CP_EBU_3213, kCVImageBufferColorPrimaries_EBU_3213, "EBU_3213");
key_const!(K_IB_CP_2020, kCVImageBufferColorPrimaries_ITU_R_2020, "ITU_R_2020");
key_const!(K_IB_CP_709, kCVImageBufferColorPrimaries_ITU_R_709_2, "ITU_R_709_2");
key_const!(K_IB_CP_P3_D65, kCVImageBufferColorPrimaries_P3_D65, "P3_D65");
key_const!(K_IB_CP_SMPTE_C, kCVImageBufferColorPrimaries_SMPTE_C, "SMPTE_C");
key_const!(K_IB_CLLI, kCVImageBufferContentLightLevelInfoKey, "ContentLightLevelInfo");
key_const!(K_IB_GAMMA, kCVImageBufferGammaLevelKey, "CVImageBufferGammaLevel");
key_const!(K_IB_MDCV, kCVImageBufferMasteringDisplayColorVolumeKey, "MasteringDisplayColorVolume");
key_const!(K_IB_TF_KEY, kCVImageBufferTransferFunctionKey, "CVImageBufferTransferFunction");
key_const!(K_IB_TF_2020, kCVImageBufferTransferFunction_ITU_R_2020, "ITU_R_2020");
key_const!(K_IB_TF_HLG, kCVImageBufferTransferFunction_ITU_R_2100_HLG, "ITU_R_2100_HLG");
key_const!(K_IB_TF_709, kCVImageBufferTransferFunction_ITU_R_709_2, "ITU_R_709_2");
key_const!(K_IB_TF_LIN, kCVImageBufferTransferFunction_Linear, "Linear");
key_const!(K_IB_TF_240M, kCVImageBufferTransferFunction_SMPTE_240M_1995, "SMPTE_240M_1995");
key_const!(K_IB_TF_PQ, kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ, "SMPTE_ST_2084_PQ");
key_const!(K_IB_TF_428, kCVImageBufferTransferFunction_SMPTE_ST_428_1, "SMPTE_ST_428_1");
key_const!(K_IB_TF_GAMMA, kCVImageBufferTransferFunction_UseGamma, "UseGamma");
key_const!(K_IB_TF_SRGB, kCVImageBufferTransferFunction_sRGB, "sRGB");
key_const!(K_IB_YCBCR_KEY, kCVImageBufferYCbCrMatrixKey, "CVImageBufferYCbCrMatrix");
key_const!(K_IB_YCBCR_2020, kCVImageBufferYCbCrMatrix_ITU_R_2020, "ITU_R_2020");
key_const!(K_IB_YCBCR_601, kCVImageBufferYCbCrMatrix_ITU_R_601_4, "ITU_R_601_4");
key_const!(K_IB_YCBCR_709, kCVImageBufferYCbCrMatrix_ITU_R_709_2, "ITU_R_709_2");
key_const!(K_IB_YCBCR_240M, kCVImageBufferYCbCrMatrix_SMPTE_240M_1995, "SMPTE_240M_1995");
key_const!(K_PB_HEIGHT, kCVPixelBufferHeightKey, "Height");
key_const!(K_PB_IOSURFACE_PROPS, kCVPixelBufferIOSurfacePropertiesKey, "IOSurfaceProperties");
key_const!(K_PB_PIXEL_FORMAT, kCVPixelBufferPixelFormatTypeKey, "PixelFormatType");
key_const!(K_PB_POOL_THRESHOLD, kCVPixelBufferPoolAllocationThresholdKey, "AllocationThreshold");
key_const!(K_PB_WIDTH, kCVPixelBufferWidthKey, "Width");
key_const!(K_PF_RANGE, kCVPixelFormatComponentRange, "ComponentRange");
key_const!(K_PF_RANGE_FULL, kCVPixelFormatComponentRange_FullRange, "FullRange");

// ---------------------------------------------------------------------------
// CVPixelBuffer / CVBuffer
// ---------------------------------------------------------------------------

type ReleaseBytesCb = Option<extern "C" fn(*mut c_void, *const c_void)>;
type ReleasePlanarCb = Option<extern "C" fn(*mut c_void, *const c_void, usize, usize, *mut *const c_void)>;

enum Backing {
    Owned {
        base: *mut u8,
        size: usize,
    },
    External {
        base: *mut u8,
        plane_ptrs: Vec<*mut u8>,
        release_bytes: ReleaseBytesCb,
        release_planar: ReleasePlanarCb,
        release_ctx: *mut c_void,
    },
    Surface {
        iosurface: Ref,
    },
}

#[repr(C)]
struct PixelBufferObj {
    header: Header,
    layout: BufferLayout,
    lock_state: LockState,
    backing: Backing,
    attachments: Ref,
    attachment_modes: Ref,
    attributes: Ref,
    pool: Ref,
}

impl Drop for PixelBufferObj {
    fn drop(&mut self) {
        match &self.backing {
            Backing::Owned { base, .. } => {
                if !base.is_null() {
                    // SAFETY: `base` was allocated via posix_memalign.
                    unsafe { free(*base as *mut c_void) };
                }
            }
            Backing::External { base, plane_ptrs, release_bytes, release_planar, release_ctx } => {
                if let Some(cb) = release_bytes {
                    cb(*release_ctx, *base as *const c_void);
                }
                if let Some(cb) = release_planar {
                    let mut const_ptrs: Vec<*const c_void> = plane_ptrs.iter().map(|&p| p as *const c_void).collect();
                    cb(
                        *release_ctx,
                        *base as *const c_void,
                        self.layout.data_size,
                        const_ptrs.len(),
                        const_ptrs.as_mut_ptr(),
                    );
                }
            }
            Backing::Surface { iosurface } => {
                if !iosurface.is_null() {
                    // SAFETY: we retained `iosurface` on creation.
                    unsafe { CFRelease(*iosurface) };
                }
            }
        }
        if !self.attachments.is_null() {
            // SAFETY: owned dictionary.
            unsafe { CFRelease(self.attachments) };
        }
        if !self.attachment_modes.is_null() {
            // SAFETY: owned dictionary.
            unsafe { CFRelease(self.attachment_modes) };
        }
        if !self.attributes.is_null() {
            // SAFETY: owned dictionary.
            unsafe { CFRelease(self.attributes) };
        }
        if !self.pool.is_null() {
            // SAFETY: retained pool reference.
            unsafe { release_as::<PoolObj>(self.pool) };
        }
    }
}

fn new_pixel_buffer_obj(layout: BufferLayout, backing: Backing, attributes: Ref) -> Ref {
    let retained_attrs = if !attributes.is_null()
        // SAFETY: validates CFDictionary type ID before copying.
        && unsafe { CFGetTypeID(attributes) == CFDictionaryGetTypeID() }
    {
        // SAFETY: copies immutable snapshot of attributes.
        unsafe { CFDictionaryCreateCopy(core::ptr::null(), attributes) }
    } else {
        new_cf_dict()
    };
    let obj = Box::new(PixelBufferObj {
        header: Header::new(&PIXEL_BUFFER_CLASS, TYPE_PIXEL_BUFFER),
        layout,
        lock_state: LockState::new(),
        backing,
        attachments: new_cf_dict(),
        attachment_modes: new_cf_dict(),
        attributes: retained_attrs,
        pool: core::ptr::null(),
    });
    Box::into_raw(obj) as Ref
}

fn as_pixel_buffer(pb: Ref) -> Option<&'static mut PixelBufferObj> {
    if pb.is_null() {
        return None;
    }
    // SAFETY: caller provides a valid CVPixelBufferRef.
    unsafe {
        if CFGetTypeID(pb) != TYPE_PIXEL_BUFFER {
            return None;
        }
        Some(&mut *(pb as *mut PixelBufferObj))
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetTypeID() -> CFTypeID {
    TYPE_PIXEL_BUFFER
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferRetain(texture: Ref) -> Ref {
    retain(texture)
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferRelease(texture: Ref) {
    if texture.is_null() {
        return;
    }
    // SAFETY: validates type ID and recycles pooled buffers before dropping.
    unsafe {
        if CFGetTypeID(texture) != TYPE_PIXEL_BUFFER {
            return;
        }
        let h = &*(texture as *const Header);
        if h.rc.fetch_sub(1, Ordering::AcqRel) == 1 {
            let pb = &mut *(texture as *mut PixelBufferObj);
            if !pb.pool.is_null() && !pb.lock_state.is_locked() {
                let pool_ref = pb.pool;
                pb.pool = core::ptr::null();
                let pool = &mut *(pool_ref as *mut PoolObj);
                pool.allocated = pool.allocated.saturating_sub(1);
                if pb.layout.width == pool.config.width.max(1)
                    && pb.layout.height == pool.config.height.max(1)
                    && pb.layout.pixel_format == pool.config.pixel_format
                {
                    if !pb.attachments.is_null() {
                        CFDictionaryRemoveAllValues(pb.attachments);
                    }
                    if !pb.attachment_modes.is_null() {
                        CFDictionaryRemoveAllValues(pb.attachment_modes);
                    }
                    h.rc.store(1, Ordering::Relaxed);
                    pool.free_list.push(texture);
                    release_as::<PoolObj>(pool_ref);
                    return;
                }
                release_as::<PoolObj>(pool_ref);
            }
            drop(Box::from_raw(texture as *mut PixelBufferObj));
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferCreate(
    _allocator: Ref,
    width: usize,
    height: usize,
    pixel_format_type: OSType,
    pixel_buffer_attributes: Ref,
    pixel_buffer_out: *mut Ref,
) -> CVReturn {
    if pixel_buffer_out.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    let layout = match BufferLayout::allocate(width, height, pixel_format_type) {
        Ok(l) => l,
        Err(e) => return e,
    };
    let mut raw: *mut c_void = core::ptr::null_mut();
    let alloc_size = layout.data_size.max(1);
    // SAFETY: allocates aligned backing buffer and zeroes it.
    let rc = unsafe { posix_memalign(&mut raw, DEFAULT_ROW_ALIGNMENT, alloc_size) };
    if rc != 0 || raw.is_null() {
        return K_CV_RETURN_ALLOCATION_FAILED;
    }
    // SAFETY: `raw` holds `alloc_size` writable bytes.
    unsafe { memset(raw, 0, alloc_size) };
    let obj = new_pixel_buffer_obj(
        layout,
        Backing::Owned { base: raw as *mut u8, size: alloc_size },
        pixel_buffer_attributes,
    );
    // SAFETY: validated non-null out pointer.
    unsafe { *pixel_buffer_out = obj };
    K_CV_RETURN_SUCCESS
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn CVPixelBufferCreateWithBytes(
    _allocator: Ref,
    width: usize,
    height: usize,
    pixel_format_type: OSType,
    base_address: *mut c_void,
    bytes_per_row: usize,
    release_callback: ReleaseBytesCb,
    release_ref_con: *mut c_void,
    pixel_buffer_attributes: Ref,
    pixel_buffer_out: *mut Ref,
) -> CVReturn {
    if pixel_buffer_out.is_null() || base_address.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    let layout = match BufferLayout::from_bytes(width, height, pixel_format_type, bytes_per_row) {
        Ok(l) => l,
        Err(e) => return e,
    };
    let backing = Backing::External {
        base: base_address as *mut u8,
        plane_ptrs: Vec::new(),
        release_bytes: release_callback,
        release_planar: None,
        release_ctx: release_ref_con,
    };
    let obj = new_pixel_buffer_obj(layout, backing, pixel_buffer_attributes);
    // SAFETY: validated non-null out pointer.
    unsafe { *pixel_buffer_out = obj };
    K_CV_RETURN_SUCCESS
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn CVPixelBufferCreateWithPlanarBytes(
    _allocator: Ref,
    width: usize,
    height: usize,
    pixel_format_type: OSType,
    data_ptr: *mut c_void,
    data_size: usize,
    number_of_planes: usize,
    plane_base_address: *const *mut c_void,
    plane_width: *const usize,
    plane_height: *const usize,
    plane_bytes_per_row: *const usize,
    release_callback: ReleasePlanarCb,
    release_ref_con: *mut c_void,
    pixel_buffer_attributes: Ref,
    pixel_buffer_out: *mut Ref,
) -> CVReturn {
    if pixel_buffer_out.is_null()
        || number_of_planes == 0
        || plane_base_address.is_null()
        || plane_width.is_null()
        || plane_height.is_null()
        || plane_bytes_per_row.is_null()
    {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    // SAFETY: caller provides arrays of length `number_of_planes`.
    let (ptrs, widths, heights, bprs) = unsafe {
        (
            core::slice::from_raw_parts(plane_base_address, number_of_planes),
            core::slice::from_raw_parts(plane_width, number_of_planes),
            core::slice::from_raw_parts(plane_height, number_of_planes),
            core::slice::from_raw_parts(plane_bytes_per_row, number_of_planes),
        )
    };
    let layout =
        match BufferLayout::from_planar_bytes(width, height, pixel_format_type, data_size, widths, heights, bprs) {
            Ok(l) => l,
            Err(e) => return e,
        };
    let base = if data_ptr.is_null() { ptrs[0] as *mut u8 } else { data_ptr as *mut u8 };
    let plane_ptrs: Vec<*mut u8> = ptrs.iter().map(|&p| p as *mut u8).collect();
    let backing = Backing::External {
        base,
        plane_ptrs,
        release_bytes: None,
        release_planar: release_callback,
        release_ctx: release_ref_con,
    };
    let obj = new_pixel_buffer_obj(layout, backing, pixel_buffer_attributes);
    // SAFETY: validated non-null out pointer.
    unsafe { *pixel_buffer_out = obj };
    K_CV_RETURN_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferCreateWithIOSurface(
    _allocator: Ref,
    surface: Ref,
    pixel_buffer_attributes: Ref,
    pixel_buffer_out: *mut Ref,
) -> CVReturn {
    if pixel_buffer_out.is_null() || surface.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    // SAFETY: validates IOSurface type ID and queries its geometry.
    let layout = unsafe {
        if CFGetTypeID(surface) != IOSurfaceGetTypeID() {
            return K_CV_RETURN_INVALID_ARGUMENT;
        }
        let width = IOSurfaceGetWidth(surface);
        let height = IOSurfaceGetHeight(surface);
        let fmt = IOSurfaceGetPixelFormat(surface);
        let bpr = IOSurfaceGetBytesPerRow(surface);
        let size = IOSurfaceGetAllocSize(surface);
        let pcount = IOSurfaceGetPlaneCount(surface);
        let mut planes = Vec::new();
        if pcount > 0 {
            let mut offset = 0usize;
            for i in 0..pcount {
                let pw = IOSurfaceGetWidthOfPlane(surface, i);
                let ph = IOSurfaceGetHeightOfPlane(surface, i);
                let pbpr = IOSurfaceGetBytesPerRowOfPlane(surface, i);
                let psize = pbpr.saturating_mul(ph);
                planes.push(PlaneLayout { width: pw, height: ph, bytes_per_row: pbpr, offset, size: psize });
                offset = offset.saturating_add(psize);
            }
        }
        CFRetain(surface);
        BufferLayout { width, height, pixel_format: fmt, bytes_per_row: bpr, data_size: size, planes }
    };
    let obj = new_pixel_buffer_obj(layout, Backing::Surface { iosurface: surface }, pixel_buffer_attributes);
    // SAFETY: validated non-null out pointer.
    unsafe { *pixel_buffer_out = obj };
    K_CV_RETURN_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetIOSurface(pixel_buffer: Ref) -> Ref {
    let Some(pb) = as_pixel_buffer(pixel_buffer) else {
        return core::ptr::null();
    };
    match &pb.backing {
        Backing::Surface { iosurface } => *iosurface,
        _ => core::ptr::null(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferLockBaseAddress(pixel_buffer: Ref, lock_flags: CVOptionFlags) -> CVReturn {
    let Some(pb) = as_pixel_buffer(pixel_buffer) else {
        return K_CV_RETURN_INVALID_ARGUMENT;
    };
    if let Backing::Surface { iosurface } = &pb.backing {
        // SAFETY: valid retained IOSurface.
        let rc = unsafe { IOSurfaceLock(*iosurface, lock_flags as u32, core::ptr::null_mut()) };
        if rc != 0 {
            return rc;
        }
    }
    pb.lock_state.lock(lock_flags)
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferUnlockBaseAddress(pixel_buffer: Ref, unlock_flags: CVOptionFlags) -> CVReturn {
    let Some(pb) = as_pixel_buffer(pixel_buffer) else {
        return K_CV_RETURN_INVALID_ARGUMENT;
    };
    let rc = pb.lock_state.unlock(unlock_flags);
    if rc == K_CV_RETURN_SUCCESS
        && let Backing::Surface { iosurface } = &pb.backing
    {
        // SAFETY: valid retained IOSurface.
        let _ = unsafe { IOSurfaceUnlock(*iosurface, unlock_flags as u32, core::ptr::null_mut()) };
    }
    rc
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetBaseAddress(pixel_buffer: Ref) -> *mut c_void {
    let Some(pb) = as_pixel_buffer(pixel_buffer) else {
        return core::ptr::null_mut();
    };
    match &pb.backing {
        Backing::Owned { base, .. } => *base as *mut c_void,
        Backing::External { base, .. } => *base as *mut c_void,
        // SAFETY: valid retained IOSurface.
        Backing::Surface { iosurface } => unsafe { IOSurfaceGetBaseAddress(*iosurface) },
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetBaseAddressOfPlane(pixel_buffer: Ref, plane_index: usize) -> *mut c_void {
    let Some(pb) = as_pixel_buffer(pixel_buffer) else {
        return core::ptr::null_mut();
    };
    match &pb.backing {
        Backing::Owned { base, size } => {
            if pb.layout.planes.is_empty() {
                if plane_index == 0 { *base as *mut c_void } else { core::ptr::null_mut() }
            } else if let Some(p) = pb.layout.planes.get(plane_index)
                && p.offset <= *size
            {
                // SAFETY: `p.offset` validated within allocation.
                unsafe { base.add(p.offset) as *mut c_void }
            } else {
                core::ptr::null_mut()
            }
        }
        Backing::External { base, plane_ptrs, .. } => {
            if let Some(&ptr) = plane_ptrs.get(plane_index) {
                ptr as *mut c_void
            } else if plane_index == 0 && plane_ptrs.is_empty() {
                *base as *mut c_void
            } else {
                core::ptr::null_mut()
            }
        }
        // SAFETY: valid retained IOSurface.
        Backing::Surface { iosurface } => unsafe { IOSurfaceGetBaseAddressOfPlane(*iosurface, plane_index) },
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetWidth(pixel_buffer: Ref) -> usize {
    as_pixel_buffer(pixel_buffer).map_or(0, |pb| pb.layout.width)
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetHeight(pixel_buffer: Ref) -> usize {
    as_pixel_buffer(pixel_buffer).map_or(0, |pb| pb.layout.height)
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetPixelFormatType(pixel_buffer: Ref) -> OSType {
    as_pixel_buffer(pixel_buffer).map_or(0, |pb| pb.layout.pixel_format)
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetBytesPerRow(pixel_buffer: Ref) -> usize {
    as_pixel_buffer(pixel_buffer).map_or(0, |pb| pb.layout.bytes_per_row)
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetBytesPerRowOfPlane(pixel_buffer: Ref, plane_index: usize) -> usize {
    as_pixel_buffer(pixel_buffer).map_or(0, |pb| pb.layout.bytes_per_row_of_plane(plane_index))
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetHeightOfPlane(pixel_buffer: Ref, plane_index: usize) -> usize {
    as_pixel_buffer(pixel_buffer).map_or(0, |pb| pb.layout.height_of_plane(plane_index))
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetWidthOfPlane(pixel_buffer: Ref, plane_index: usize) -> usize {
    as_pixel_buffer(pixel_buffer).map_or(0, |pb| pb.layout.width_of_plane(plane_index))
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetExtendedPixels(
    pixel_buffer: Ref,
    extra_columns_on_left: *mut usize,
    extra_columns_on_right: *mut usize,
    extra_rows_on_top: *mut usize,
    extra_rows_on_bottom: *mut usize,
) {
    let ext = as_pixel_buffer(pixel_buffer)
        .map_or(poly_corevideo::ExtendedPixels::default(), |pb| pb.layout.extended_pixels());
    // SAFETY: each out pointer is checked non-null before writing.
    unsafe {
        if !extra_columns_on_left.is_null() {
            *extra_columns_on_left = ext.left;
        }
        if !extra_columns_on_right.is_null() {
            *extra_columns_on_right = ext.right;
        }
        if !extra_rows_on_top.is_null() {
            *extra_rows_on_top = ext.top;
        }
        if !extra_rows_on_bottom.is_null() {
            *extra_rows_on_bottom = ext.bottom;
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferFillExtendedPixels(pixel_buffer: Ref) -> CVReturn {
    let Some(pb) = as_pixel_buffer(pixel_buffer) else {
        return K_CV_RETURN_INVALID_ARGUMENT;
    };
    let Some(desc) = describe_pixel_format(pb.layout.pixel_format) else {
        return K_CV_RETURN_SUCCESS;
    };
    let (base, total_size) = match &pb.backing {
        Backing::Owned { base, size } => (*base, *size),
        _ => return K_CV_RETURN_SUCCESS,
    };
    if base.is_null() || total_size == 0 {
        return K_CV_RETURN_SUCCESS;
    }
    // SAFETY: `base` owns `total_size` writable bytes.
    let buf = unsafe { core::slice::from_raw_parts_mut(base, total_size) };
    let pad_rows = |slice: &mut [u8], height: usize, bpr: usize, active_bytes: usize, px_bytes: usize| {
        if px_bytes == 0 || active_bytes == 0 || bpr <= active_bytes {
            return;
        }
        for y in 0..height {
            let row = y * bpr;
            if row + bpr > slice.len() || active_bytes < px_bytes {
                break;
            }
            let edge = row + active_bytes - px_bytes;
            let mut off = row + active_bytes;
            while off + px_bytes <= row + bpr {
                for i in 0..px_bytes {
                    slice[off + i] = slice[edge + i];
                }
                off += px_bytes;
            }
        }
    };
    if !desc.planar {
        let block_bytes = (desc.bits_per_block / 8) as usize;
        let active_bytes = pb.layout.width.div_ceil(desc.block_width as usize).saturating_mul(block_bytes);
        pad_rows(buf, pb.layout.height, pb.layout.bytes_per_row, active_bytes, block_bytes);
    } else {
        let elem = (desc.bits_per_block / 8).max(1) as usize;
        for (idx, p) in pb.layout.planes.iter().enumerate() {
            let comp = if pb.layout.planes.len() == 2 && idx == 1 { elem * 2 } else { elem };
            if let Some(slice) = buf.get_mut(p.offset..p.offset + p.size) {
                pad_rows(slice, p.height, p.bytes_per_row, p.width.saturating_mul(comp), comp);
            }
        }
    }
    K_CV_RETURN_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetAttributes(pixel_buffer: Ref) -> Ref {
    as_pixel_buffer(pixel_buffer).map_or(core::ptr::null(), |pb| pb.attributes)
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferCreateResolvedAttributesDictionary(
    _allocator: Ref,
    _attributes: Ref,
    resolved_dictionary_out: *mut Ref,
) -> CVReturn {
    if resolved_dictionary_out.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    let dict = new_cf_dict();
    // SAFETY: validated non-null out pointer.
    unsafe { *resolved_dictionary_out = dict };
    K_CV_RETURN_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetDataSize(pixel_buffer: Ref) -> usize {
    as_pixel_buffer(pixel_buffer).map_or(0, |pb| pb.layout.data_size)
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferGetPlaneCount(pixel_buffer: Ref) -> usize {
    as_pixel_buffer(pixel_buffer).map_or(0, |pb| pb.layout.plane_count())
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferIsPlanar(pixel_buffer: Ref) -> Boolean {
    as_pixel_buffer(pixel_buffer).is_some_and(|pb| pb.layout.is_planar()) as Boolean
}

#[unsafe(no_mangle)]
pub extern "C" fn CVImageBufferGetCleanRect(image_buffer: Ref) -> CGRect {
    as_pixel_buffer(image_buffer).map_or(CGRect::default(), |pb| pb.layout.clean_rect())
}

#[unsafe(no_mangle)]
pub extern "C" fn CVImageBufferGetEncodedSize(image_buffer: Ref) -> CGSize {
    as_pixel_buffer(image_buffer).map_or(CGSize::default(), |pb| pb.layout.encoded_size())
}

#[unsafe(no_mangle)]
pub extern "C" fn CVImageBufferGetDisplaySize(image_buffer: Ref) -> CGSize {
    as_pixel_buffer(image_buffer).map_or(CGSize::default(), |pb| pb.layout.display_size())
}

#[unsafe(no_mangle)]
pub extern "C" fn CVBufferSetAttachment(buffer: Ref, key: Ref, value: Ref, attachment_mode: u32) {
    let Some(pb) = as_pixel_buffer(buffer) else {
        return;
    };
    if key.is_null() || value.is_null() {
        return;
    }
    let mode_num = cf_number_i32(attachment_mode as i32);
    // SAFETY: stores value and attachment mode in owned dictionaries.
    unsafe {
        CFDictionarySetValue(pb.attachments, key, value);
        if !mode_num.is_null() {
            CFDictionarySetValue(pb.attachment_modes, key, mode_num);
            CFRelease(mode_num);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CVBufferCopyAttachment(buffer: Ref, key: Ref, attachment_mode: *mut u32) -> Ref {
    let Some(pb) = as_pixel_buffer(buffer) else {
        return core::ptr::null();
    };
    if key.is_null() {
        return core::ptr::null();
    }
    // SAFETY: queries owned attachment dictionaries.
    unsafe {
        let val = CFDictionaryGetValue(pb.attachments, key);
        if val.is_null() {
            return core::ptr::null();
        }
        if !attachment_mode.is_null() {
            let mode_num = CFDictionaryGetValue(pb.attachment_modes, key);
            let mut mode = 0i32;
            if !mode_num.is_null()
                && CFGetTypeID(mode_num) == CFNumberGetTypeID()
                && CFNumberGetValue(mode_num, CF_NUMBER_SINT32, (&raw mut mode) as *mut c_void) != 0
            {
                *attachment_mode = mode as u32;
            } else {
                *attachment_mode = 0;
            }
        }
        CFRetain(val)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CVBufferHasAttachment(buffer: Ref, key: Ref) -> Boolean {
    let Some(pb) = as_pixel_buffer(buffer) else {
        return 0;
    };
    if key.is_null() {
        return 0;
    }
    // SAFETY: queries owned dictionary.
    unsafe { CFDictionaryContainsKey(pb.attachments, key) }
}

#[unsafe(no_mangle)]
pub extern "C" fn CVBufferRemoveAttachment(buffer: Ref, key: Ref) {
    let Some(pb) = as_pixel_buffer(buffer) else {
        return;
    };
    if key.is_null() {
        return;
    }
    // SAFETY: removes key from owned attachment dictionaries.
    unsafe {
        CFDictionaryRemoveValue(pb.attachments, key);
        CFDictionaryRemoveValue(pb.attachment_modes, key);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CVBufferRemoveAllAttachments(buffer: Ref) {
    let Some(pb) = as_pixel_buffer(buffer) else {
        return;
    };
    // SAFETY: clears owned attachment dictionaries.
    unsafe {
        CFDictionaryRemoveAllValues(pb.attachments);
        CFDictionaryRemoveAllValues(pb.attachment_modes);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CVBufferGetAttachments(buffer: Ref, _attachment_mode: u32) -> Ref {
    let Some(pb) = as_pixel_buffer(buffer) else {
        return core::ptr::null();
    };
    pb.attachments
}

struct SetAttachmentsCtx {
    buffer: Ref,
    mode: u32,
}

extern "C" fn set_attachment_applier(key: Ref, value: Ref, ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: context points to stack `SetAttachmentsCtx` during `CFDictionaryApplyFunction`.
    let c = unsafe { &*(ctx as *const SetAttachmentsCtx) };
    CVBufferSetAttachment(c.buffer, key, value, c.mode);
}

#[unsafe(no_mangle)]
pub extern "C" fn CVBufferSetAttachments(buffer: Ref, the_attachments: Ref, attachment_mode: u32) {
    if buffer.is_null() || the_attachments.is_null() {
        return;
    }
    // SAFETY: validates CFDictionary type ID before applying.
    unsafe {
        if CFGetTypeID(the_attachments) != CFDictionaryGetTypeID() {
            return;
        }
        let mut ctx = SetAttachmentsCtx { buffer, mode: attachment_mode };
        CFDictionaryApplyFunction(the_attachments, set_attachment_applier, (&raw mut ctx).cast());
    }
}

// ---------------------------------------------------------------------------
// CVPixelBufferPool
// ---------------------------------------------------------------------------

#[repr(C)]
struct PoolObj {
    header: Header,
    config: PoolConfig,
    allocated: usize,
    free_list: Vec<Ref>,
    pool_attributes: Ref,
    pixel_buffer_attributes: Ref,
}

impl Drop for PoolObj {
    fn drop(&mut self) {
        for pb in self.free_list.drain(..) {
            if !pb.is_null() {
                // SAFETY: free-list buffers have `pool == null` and `rc == 1`.
                unsafe { drop(Box::from_raw(pb as *mut PixelBufferObj)) };
            }
        }
        if !self.pool_attributes.is_null() {
            // SAFETY: owned copy.
            unsafe { CFRelease(self.pool_attributes) };
        }
        if !self.pixel_buffer_attributes.is_null() {
            // SAFETY: owned copy.
            unsafe { CFRelease(self.pixel_buffer_attributes) };
        }
    }
}

fn as_pool(pool: Ref) -> Option<&'static mut PoolObj> {
    if pool.is_null() {
        return None;
    }
    // SAFETY: validates CFTypeID before dereferencing.
    unsafe { (CFGetTypeID(pool) == TYPE_PIXEL_BUFFER_POOL).then(|| &mut *(pool as *mut PoolObj)) }
}

fn copy_dict_opt(dict: Ref) -> Ref {
    if !dict.is_null()
        // SAFETY: validates CFDictionary type ID.
        && unsafe { CFGetTypeID(dict) == CFDictionaryGetTypeID() }
    {
        // SAFETY: creates immutable copy.
        unsafe { CFDictionaryCreateCopy(core::ptr::null(), dict) }
    } else {
        new_cf_dict()
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferPoolRetain(pixel_buffer_pool: Ref) -> Ref {
    retain(pixel_buffer_pool)
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferPoolRelease(pixel_buffer_pool: Ref) {
    // SAFETY: valid CVPixelBufferPoolRef.
    unsafe { release_as::<PoolObj>(pixel_buffer_pool) };
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferPoolGetAttributes(pool: Ref) -> Ref {
    as_pool(pool).map_or(core::ptr::null(), |p| p.pool_attributes)
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferPoolGetPixelBufferAttributes(pool: Ref) -> Ref {
    as_pool(pool).map_or(core::ptr::null(), |p| p.pixel_buffer_attributes)
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferPoolCreate(
    _allocator: Ref,
    pool_attributes: Ref,
    pixel_buffer_attributes: Ref,
    pool_out: *mut Ref,
) -> CVReturn {
    if pool_out.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    let width = dict_get_i64(pixel_buffer_attributes, "Width").unwrap_or(0).max(0) as usize;
    let height = dict_get_i64(pixel_buffer_attributes, "Height").unwrap_or(0).max(0) as usize;
    let fmt = dict_get_i64(pixel_buffer_attributes, "PixelFormatType")
        .unwrap_or(poly_corevideo::K_CV_PIXEL_FORMAT_TYPE_32BGRA as i64) as OSType;
    let min_count = dict_get_i64(pool_attributes, "MinimumBufferCount").unwrap_or(0).max(0) as usize;
    let mut cfg = PoolConfig::new(width, height, fmt);
    cfg.min_buffer_count = min_count;
    let obj = Box::into_raw(Box::new(PoolObj {
        header: Header::new(&POOL_CLASS, TYPE_PIXEL_BUFFER_POOL),
        config: cfg,
        allocated: 0,
        free_list: Vec::new(),
        pool_attributes: copy_dict_opt(pool_attributes),
        pixel_buffer_attributes: copy_dict_opt(pixel_buffer_attributes),
    })) as Ref;
    // SAFETY: validated non-null out pointer.
    unsafe { *pool_out = obj };
    K_CV_RETURN_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferPoolCreatePixelBuffer(
    allocator: Ref,
    pixel_buffer_pool: Ref,
    pixel_buffer_out: *mut Ref,
) -> CVReturn {
    CVPixelBufferPoolCreatePixelBufferWithAuxAttributes(
        allocator,
        pixel_buffer_pool,
        core::ptr::null(),
        pixel_buffer_out,
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferPoolCreatePixelBufferWithAuxAttributes(
    allocator: Ref,
    pixel_buffer_pool: Ref,
    aux_attributes: Ref,
    pixel_buffer_out: *mut Ref,
) -> CVReturn {
    if pixel_buffer_pool.is_null() || pixel_buffer_out.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    let Some(pool) = as_pool(pixel_buffer_pool) else {
        return K_CV_RETURN_INVALID_ARGUMENT;
    };
    let threshold = dict_get_i64(aux_attributes, "AllocationThreshold").map(|v| v.max(0) as usize);
    if !pool.config.can_allocate(pool.allocated, threshold) {
        return K_CV_RETURN_WOULD_EXCEED_ALLOCATION_THRESHOLD;
    }
    if let Some(recycled) = pool.free_list.pop() {
        // SAFETY: recycled buffer belongs to this pool and has `rc == 1`, `pool == null`.
        unsafe {
            (*(recycled as *mut PixelBufferObj)).pool = retain(pixel_buffer_pool);
            *pixel_buffer_out = recycled;
        }
        pool.allocated = pool.allocated.saturating_add(1);
        return K_CV_RETURN_SUCCESS;
    }
    let rc = CVPixelBufferCreate(
        allocator,
        pool.config.width.max(1),
        pool.config.height.max(1),
        pool.config.pixel_format,
        pool.pixel_buffer_attributes,
        pixel_buffer_out,
    );
    if rc == K_CV_RETURN_SUCCESS {
        // SAFETY: newly created buffer returned in `pixel_buffer_out`.
        unsafe {
            let pb = *pixel_buffer_out;
            (*(pb as *mut PixelBufferObj)).pool = retain(pixel_buffer_pool);
        }
        pool.allocated = pool.allocated.saturating_add(1);
    }
    rc
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelBufferPoolFlush(pool: Ref, options: CVOptionFlags) {
    let Some(p) = as_pool(pool) else {
        return;
    };
    let keep = if options & K_CV_PIXEL_BUFFER_POOL_FLUSH_EXCESS_BUFFERS != 0 { p.config.min_buffer_count } else { 0 };
    while p.free_list.len() > keep {
        if let Some(pb) = p.free_list.pop()
            && !pb.is_null()
        {
            // SAFETY: free-list buffers have `pool == null` and `rc == 1`.
            unsafe { drop(Box::from_raw(pb as *mut PixelBufferObj)) };
        }
    }
    if keep == 0 {
        p.allocated = 0;
    }
}

// ---------------------------------------------------------------------------
// Pixel format queries & descriptions
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn CVIsCompressedPixelFormatAvailable(pixel_format_type: OSType) -> Boolean {
    is_compressed_pixel_format_available(pixel_format_type) as Boolean
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelFormatDescriptionArrayCreateWithAllPixelFormatTypes(_allocator: Ref) -> Ref {
    let mut vals: Vec<Ref> = Vec::with_capacity(ALL_PIXEL_FORMAT_TYPES.len());
    for &fmt in ALL_PIXEL_FORMAT_TYPES {
        let num = cf_number_i32(fmt as i32);
        if !num.is_null() {
            vals.push(num);
        }
    }
    // SAFETY: `vals.as_ptr()` is non-null and holds `vals.len()` valid CFNumbers.
    let arr = unsafe {
        CFArrayCreate(core::ptr::null(), vals.as_ptr(), vals.len() as CFIndex, &raw const kCFTypeArrayCallBacks)
    };
    for num in vals {
        // SAFETY: array retained each CFNumber.
        unsafe { CFRelease(num) };
    }
    arr
}

#[unsafe(no_mangle)]
pub extern "C" fn CVPixelFormatDescriptionCreateWithPixelFormatType(_allocator: Ref, pixel_format: OSType) -> Ref {
    let Some(desc) = describe_pixel_format(pixel_format) else {
        return core::ptr::null();
    };
    let dict = new_cf_dict();
    let fmt_num = cf_number_i32(desc.format as i32);
    dict_set_cf(dict, "PixelFormat", fmt_num);
    if !fmt_num.is_null() {
        // SAFETY: dictionary retained `fmt_num`.
        unsafe { CFRelease(fmt_num) };
    }
    let bpb = cf_number_i32(desc.bits_per_block as i32);
    dict_set_cf(dict, "BitsPerBlock", bpb);
    if !bpb.is_null() {
        // SAFETY: dictionary retained `bpb`.
        unsafe { CFRelease(bpb) };
    }
    if desc.full_range {
        dict_set_cf(dict, "ComponentRange", (&raw const K_PF_RANGE_FULL) as Ref);
    }
    // SAFETY: reads immortal CoreFoundation boolean constants.
    let planar_bool = unsafe { if desc.planar { kCFBooleanTrue } else { kCFBooleanFalse } };
    dict_set_cf(dict, "ContainsYCbCr", planar_bool);
    let _ = cf_str_to_rust(core::ptr::null());
    dict
}

// ---------------------------------------------------------------------------
// Host clock & CVDisplayLink
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn CVGetCurrentHostTime() -> u64 {
    monotonic_ns()
}

#[unsafe(no_mangle)]
pub extern "C" fn CVGetHostClockFrequency() -> f64 {
    DisplayLinkState::host_clock_frequency()
}

#[unsafe(no_mangle)]
pub extern "C" fn CVGetHostClockMinimumTimeDelta() -> u32 {
    DisplayLinkState::host_clock_minimum_time_delta()
}

#[repr(C)]
struct DisplayLinkObj {
    header: Header,
    state: DisplayLinkState,
    active: AtomicBool,
    in_callback: AtomicBool,
    generation: AtomicU64,
    cb_ptr: AtomicUsize,
    ctx_ptr: AtomicUsize,
}

struct DisplayLinkThreadArg {
    dl: Ref,
    generation: u64,
}

extern "C" fn display_link_thread(raw: *mut c_void) -> *mut c_void {
    if raw.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: `raw` was boxed by `CVDisplayLinkStart` and transferred to this thread.
    let arg = unsafe { Box::from_raw(raw as *mut DisplayLinkThreadArg) };
    let dl_ref = arg.dl;
    let epoch = arg.generation;
    // SAFETY: `dl_ref` was retained for the lifetime of this worker thread.
    let dl = unsafe { &*(dl_ref as *const DisplayLinkObj) };
    while dl.active.load(Ordering::Acquire) && dl.generation.load(Ordering::Acquire) == epoch {
        // SAFETY: 60 Hz sleep (~16.6 ms) between vsync callbacks.
        unsafe { usleep(16_666) };
        dl.in_callback.store(true, Ordering::SeqCst);
        if !dl.active.load(Ordering::SeqCst) || dl.generation.load(Ordering::Acquire) != epoch {
            dl.in_callback.store(false, Ordering::Release);
            break;
        }
        let cb_raw = dl.cb_ptr.load(Ordering::Acquire);
        if cb_raw != 0 {
            let ctx = dl.ctx_ptr.load(Ordering::Acquire) as *mut c_void;
            let now_ns = monotonic_ns();
            let (now_ts, out_ts) = dl.state.output_timestamps(now_ns);
            let mut flags_out: CVOptionFlags = 0;
            // SAFETY: `cb_raw` is a `DisplayLinkOutputCallback` registered via `CVDisplayLinkSetOutputCallback`.
            let cb: DisplayLinkOutputCallback = unsafe { core::mem::transmute(cb_raw) };
            let _ = cb(dl_ref, &now_ts, &out_ts, 0, &mut flags_out, ctx);
        }
        dl.in_callback.store(false, Ordering::Release);
    }
    // SAFETY: releases the retain acquired in `CVDisplayLinkStart`.
    unsafe { release_as::<DisplayLinkObj>(dl_ref) };
    core::ptr::null_mut()
}

fn as_display_link(dl: Ref) -> Option<&'static mut DisplayLinkObj> {
    if dl.is_null() {
        return None;
    }
    // SAFETY: validates CFTypeID before dereferencing.
    unsafe {
        if CFGetTypeID(dl) != TYPE_DISPLAY_LINK {
            return None;
        }
        Some(&mut *(dl as *mut DisplayLinkObj))
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CVDisplayLinkGetTypeID() -> CFTypeID {
    TYPE_DISPLAY_LINK
}

#[unsafe(no_mangle)]
pub extern "C" fn CVDisplayLinkCreateWithCGDisplay(display_id: u32, display_link_out: *mut Ref) -> CVReturn {
    if display_link_out.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    let obj = Box::into_raw(Box::new(DisplayLinkObj {
        header: Header::new(&DISPLAY_LINK_CLASS, TYPE_DISPLAY_LINK),
        state: DisplayLinkState::new(display_id),
        active: AtomicBool::new(false),
        in_callback: AtomicBool::new(false),
        generation: AtomicU64::new(0),
        cb_ptr: AtomicUsize::new(0),
        ctx_ptr: AtomicUsize::new(0),
    })) as Ref;
    // SAFETY: validated non-null out pointer.
    unsafe { *display_link_out = obj };
    K_CV_RETURN_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn CVDisplayLinkCreateWithActiveCGDisplays(display_link_out: *mut Ref) -> CVReturn {
    CVDisplayLinkCreateWithCGDisplay(1, display_link_out)
}

#[unsafe(no_mangle)]
pub extern "C" fn CVDisplayLinkGetCurrentCGDisplay(display_link: Ref) -> u32 {
    as_display_link(display_link).map_or(0, |dl| dl.state.display_id)
}

#[unsafe(no_mangle)]
pub extern "C" fn CVDisplayLinkSetOutputCallback(
    display_link: Ref,
    callback: DisplayLinkOutputCallback,
    user_info: *mut c_void,
) -> CVReturn {
    let Some(dl) = as_display_link(display_link) else {
        return K_CV_RETURN_INVALID_ARGUMENT;
    };
    let rc = dl.state.set_output_callback(Some(callback), user_info);
    if rc == K_CV_RETURN_SUCCESS {
        dl.cb_ptr.store(callback as usize, Ordering::Release);
        dl.ctx_ptr.store(user_info as usize, Ordering::Release);
    }
    rc
}

#[unsafe(no_mangle)]
pub extern "C" fn CVDisplayLinkStart(display_link: Ref) -> CVReturn {
    let Some(dl) = as_display_link(display_link) else {
        return K_CV_RETURN_INVALID_ARGUMENT;
    };
    let rc = dl.state.start_at(monotonic_ns());
    if rc == K_CV_RETURN_SUCCESS {
        let epoch = dl.generation.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        dl.active.store(true, Ordering::Release);
        let retained = retain(display_link);
        let arg = Box::into_raw(Box::new(DisplayLinkThreadArg { dl: retained, generation: epoch }));
        let mut tid: usize = 0;
        // SAFETY: spawn a detached 60 Hz worker thread that owns `arg` and `retained`.
        let err = unsafe { pthread_create(&mut tid, core::ptr::null(), display_link_thread, arg.cast()) };
        if err == 0 {
            // SAFETY: detach newly created display-link thread so resources clean up on exit.
            unsafe { pthread_detach(tid) };
        } else {
            // Clean up on thread creation failure without failing `CVDisplayLinkStart`.
            // SAFETY: reclaim `arg` and release `retained` since thread did not start.
            unsafe {
                drop(Box::from_raw(arg));
                release_as::<DisplayLinkObj>(retained);
            }
        }
    }
    rc
}

#[unsafe(no_mangle)]
pub extern "C" fn CVDisplayLinkStop(display_link: Ref) -> CVReturn {
    let Some(dl) = as_display_link(display_link) else {
        return K_CV_RETURN_INVALID_ARGUMENT;
    };
    dl.active.store(false, Ordering::SeqCst);
    while dl.in_callback.load(Ordering::SeqCst) {
        core::hint::spin_loop();
    }
    dl.state.stop()
}

#[unsafe(no_mangle)]
pub extern "C" fn CVDisplayLinkIsRunning(display_link: Ref) -> Boolean {
    as_display_link(display_link).is_some_and(|dl| dl.active.load(Ordering::Acquire)) as Boolean
}

#[unsafe(no_mangle)]
pub extern "C" fn CVDisplayLinkGetNominalOutputVideoRefreshPeriod(display_link: Ref) -> CVTime {
    as_display_link(display_link).map_or(CVTime::INDEFINITE, |dl| dl.state.nominal_refresh_period())
}

#[unsafe(no_mangle)]
pub extern "C" fn CVDisplayLinkGetActualOutputVideoRefreshPeriod(display_link: Ref) -> f64 {
    as_display_link(display_link).map_or(0.0, |dl| dl.state.actual_refresh_period_seconds())
}

#[unsafe(no_mangle)]
pub extern "C" fn CVDisplayLinkGetCurrentTime(display_link: Ref, out_time: *mut CVTimeStamp) -> CVReturn {
    let Some(dl) = as_display_link(display_link) else {
        return K_CV_RETURN_INVALID_ARGUMENT;
    };
    if out_time.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    let ts = dl.state.timestamp_from_ns(monotonic_ns());
    // SAFETY: validated non-null out pointer.
    unsafe { *out_time = ts };
    K_CV_RETURN_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn CVDisplayLinkRetain(display_link: Ref) -> Ref {
    retain(display_link)
}

#[unsafe(no_mangle)]
pub extern "C" fn CVDisplayLinkRelease(display_link: Ref) {
    // SAFETY: valid CVDisplayLinkRef.
    unsafe { release_as::<DisplayLinkObj>(display_link) };
}

// ---------------------------------------------------------------------------
// CVMetalTextureCache graceful stubs
// ---------------------------------------------------------------------------

#[repr(C)]
struct MetalCacheObj {
    header: Header,
    state: MetalTextureCacheState,
}

#[repr(C)]
struct MetalTextureObj {
    header: Header,
}

#[unsafe(no_mangle)]
pub extern "C" fn CVMetalTextureCacheCreate(
    _allocator: Ref,
    _cache_attributes: Ref,
    _metal_device: Ref,
    _texture_attributes: Ref,
    cache_out: *mut Ref,
) -> CVReturn {
    if cache_out.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    let obj = Box::into_raw(Box::new(MetalCacheObj {
        header: Header::new(&METAL_CACHE_CLASS, TYPE_METAL_TEXTURE_CACHE),
        state: MetalTextureCacheState::new(),
    })) as Ref;
    // SAFETY: validated non-null out pointer.
    unsafe { *cache_out = obj };
    K_CV_RETURN_SUCCESS
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn CVMetalTextureCacheCreateTextureFromImage(
    _allocator: Ref,
    texture_cache: Ref,
    _source_image: Ref,
    _texture_attributes: Ref,
    _pixel_format: usize,
    _width: usize,
    _height: usize,
    _plane_index: usize,
    texture_out: *mut Ref,
) -> CVReturn {
    if !texture_out.is_null() {
        // SAFETY: validated non-null out pointer.
        unsafe { *texture_out = core::ptr::null() };
    }
    if texture_cache.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    // SAFETY: checks cache type ID.
    let cache = unsafe {
        if CFGetTypeID(texture_cache) != TYPE_METAL_TEXTURE_CACHE {
            return K_CV_RETURN_INVALID_ARGUMENT;
        }
        &*(texture_cache as *const MetalCacheObj)
    };
    let _ = K_CV_RETURN_PIXEL_BUFFER_NOT_METAL_COMPATIBLE;
    cache.state.create_texture_status()
}

#[unsafe(no_mangle)]
pub extern "C" fn CVMetalTextureCacheFlush(texture_cache: Ref, _options: CVOptionFlags) {
    if texture_cache.is_null() {
        return;
    }
    // SAFETY: checks cache type ID.
    unsafe {
        if CFGetTypeID(texture_cache) == TYPE_METAL_TEXTURE_CACHE {
            (*(texture_cache as *mut MetalCacheObj)).state.flush();
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CVMetalTextureGetTexture(image: Ref) -> Ref {
    let _ = &METAL_TEX_CLASS;
    let _ = core::mem::size_of::<MetalTextureObj>();
    if image.is_null() { core::ptr::null() } else { core::ptr::null() }
}
