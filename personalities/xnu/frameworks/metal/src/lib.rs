//! Poly's own `Metal.framework`: thin Mach-O dylib shim built for
//! `x86_64-apple-darwin` and linked via `rust-lld -flavor darwin` against
//! Poly's `libSystem`, `libobjc`, and `CoreFoundation`.
//!
//! Exports all 30 symbols Chrome for macOS (x86_64) imports from
//! `/System/Library/Frameworks/Metal.framework/Versions/A/Metal`.
//!
//! No hardware GPU is exposed in v0: `MTLCreateSystemDefaultDevice()` returns
//! null and `MTLCopyAllDevices()` returns an empty `NSArray`/`CFArray`, so
//! Chromium cleanly falls back to SwiftShader/software compositing.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals)]

extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_void;
use poly_mac_metal::metal::MetalRuntime;

type Ref = *const c_void;

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;

    static __CFConstantStringClassReference: u8;
    static kCFTypeArrayCallBacks: c_void;
    fn CFArrayCreate(alloc: Ref, values: *const Ref, num_values: isize, callbacks: *const c_void) -> Ref;

    #[link_name = "OBJC_CLASS_$_NSObject"]
    static OBJC_CLASS_NSOBJECT: ClassObj;
    #[link_name = "OBJC_METACLASS_$_NSObject"]
    static OBJC_METACLASS_NSOBJECT: ClassObj;
    #[link_name = "_objc_empty_cache"]
    static OBJC_EMPTY_CACHE: u64;
}

struct Malloc;

// SAFETY: libSystem's malloc/realloc/free satisfy GlobalAlloc for alignments <= 16.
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
    let msg = b"metal[poly]: internal error\n";
    // SAFETY: static buffer written to stderr before aborting.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

/// Compiler ABI class object layout matching `poly_objc::abi`.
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

#[repr(C)]
struct Entry {
    name: *const u8,
    types: *const u8,
    imp: *const (),
}

#[repr(C)]
struct List<const N: usize> {
    entsize: u32,
    count: u32,
    entries: [Entry; N],
}

#[repr(transparent)]
pub struct Shared<T>(pub T);
// SAFETY: read-only static metadata initialized by linker/dyld.
unsafe impl<T> Sync for Shared<T> {}

/// CoreFoundation constant string object layout (excluding trailing NUL in `len`).
#[repr(C)]
pub struct CFConstStr {
    isa: *const u8,
    info: u64,
    data: *const u8,
    len: usize,
}
// SAFETY: immutable constant string object.
unsafe impl Sync for CFConstStr {}

macro_rules! cfstr_export {
    ($sym:ident, $data_sym:ident, $text:literal) => {
        static $data_sym: CFConstStr = CFConstStr {
            isa: &raw const __CFConstantStringClassReference,
            info: 0x07C8,
            data: concat!($text, "\0").as_ptr(),
            len: $text.len(),
        };
        #[unsafe(no_mangle)]
        pub static $sym: Shared<*const CFConstStr> = Shared(&raw const $data_sym);
    };
}

// Public Apple Metal string constants (`MTLCounters.h`, `MTLDevice.h`).
cfstr_export!(MTLCommonCounterSetTimestamp, DATA_COUNTER_SET_TS, "timestamp");
cfstr_export!(MTLCommonCounterTimestamp, DATA_COUNTER_TS, "timestamp");
cfstr_export!(MTLDeviceRemovalRequestedNotification, DATA_DEV_REMOVAL_REQ, "MTLDeviceRemovalRequestedNotification");
cfstr_export!(MTLDeviceWasRemovedNotification, DATA_DEV_REMOVED, "MTLDeviceWasRemovedNotification");

/// `_MTLCreateSystemDefaultDevice()`: no hardware Metal GPU in v0.
#[unsafe(no_mangle)]
pub extern "C" fn MTLCreateSystemDefaultDevice() -> Ref {
    let _ = MetalRuntime::new();
    core::ptr::null()
}

/// `_MTLCopyAllDevices()`: returns an empty retained `CFArray`/`NSArray`.
#[unsafe(no_mangle)]
pub extern "C" fn MTLCopyAllDevices() -> Ref {
    // SAFETY: creating a 0-element immutable CFArray with standard type callbacks.
    unsafe { CFArrayCreate(core::ptr::null(), core::ptr::null(), 0, &raw const kCFTypeArrayCallBacks) }
}

/// `_MTLCopyAllDevicesWithObserver(observer, handler)`.
///
/// Clears `*observer` to null when non-null and returns an empty `NSArray`/`CFArray`.
#[unsafe(no_mangle)]
pub extern "C" fn MTLCopyAllDevicesWithObserver(observer: *mut *mut c_void, _handler: *const c_void) -> Ref {
    if !observer.is_null() {
        // SAFETY: caller supplied a valid out pointer for the observer token.
        unsafe { *observer = core::ptr::null_mut() };
    }
    MTLCopyAllDevices()
}

// Minimal class methods for descriptor factories frequently queried on nil/no-GPU fallback.
extern "C" fn mtl_return_nil(_this: u64, _cmd: u64) -> u64 {
    0
}

extern "C" fn mtl_return_self(this: u64, _cmd: u64) -> u64 {
    this
}

macro_rules! m {
    ($name:literal, $types:literal, $f:expr) => {
        Entry { name: concat!($name, "\0").as_ptr(), types: concat!($types, "\0").as_ptr(), imp: $f as *const () }
    };
}

static SHARED_CAPTURE_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("sharedCaptureManager", "@16@0:8", mtl_return_nil)] });

static INIT_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("init", "@16@0:8", mtl_return_self)] });

macro_rules! define_mtl_class {
    ($name:literal, $cls_sym:ident, $meta_sym:ident, $cls_export:literal, $meta_export:literal,
     $cls_ro:ident, $meta_ro:ident, $inst_methods:expr, $cls_methods:expr) => {
        static $cls_ro: Shared<Ro> = Shared(Ro {
            flags: 0,
            instance_start: 8,
            instance_size: 8,
            reserved: 0,
            ivar_layout: 0,
            name: concat!($name, "\0").as_ptr(),
            methods: $inst_methods,
            protocols: 0,
            ivars: 0,
            weak_ivar_layout: 0,
            properties: 0,
        });
        static $meta_ro: Shared<Ro> = Shared(Ro {
            flags: 1,
            instance_start: 40,
            instance_size: 40,
            reserved: 0,
            ivar_layout: 0,
            name: concat!($name, "\0").as_ptr(),
            methods: $cls_methods,
            protocols: 0,
            ivars: 0,
            weak_ivar_layout: 0,
            properties: 0,
        });
        #[unsafe(export_name = $meta_export)]
        pub static $meta_sym: Shared<ClassObj> = Shared(ClassObj {
            isa: &raw const OBJC_METACLASS_NSOBJECT,
            superclass: &raw const OBJC_METACLASS_NSOBJECT,
            cache: &raw const OBJC_EMPTY_CACHE,
            vtable: 0,
            data: &raw const $meta_ro.0,
        });
        #[unsafe(export_name = $cls_export)]
        pub static $cls_sym: Shared<ClassObj> = Shared(ClassObj {
            isa: &raw const $meta_sym.0,
            superclass: &raw const OBJC_CLASS_NSOBJECT,
            cache: &raw const OBJC_EMPTY_CACHE,
            vtable: 0,
            data: &raw const $cls_ro.0,
        });
    };
}

macro_rules! define_mtl_desc {
    ($name:literal, $cls_export:literal, $meta_export:literal, $cls:ident, $meta:ident, $cls_ro:ident, $meta_ro:ident) => {
        define_mtl_class!(
            $name,
            $cls,
            $meta,
            $cls_export,
            $meta_export,
            $cls_ro,
            $meta_ro,
            &raw const INIT_METHODS.0 as *const u8,
            core::ptr::null()
        );
    };
}

define_mtl_desc!(
    "MTLArgumentDescriptor",
    "OBJC_CLASS_$_MTLArgumentDescriptor",
    "OBJC_METACLASS_$_MTLArgumentDescriptor",
    C_ARG,
    M_ARG,
    RO_ARG,
    MRO_ARG
);
define_mtl_desc!(
    "MTLBlitPassDescriptor",
    "OBJC_CLASS_$_MTLBlitPassDescriptor",
    "OBJC_METACLASS_$_MTLBlitPassDescriptor",
    C_BLIT,
    M_BLIT,
    RO_BLIT,
    MRO_BLIT
);
define_mtl_desc!(
    "MTLCaptureDescriptor",
    "OBJC_CLASS_$_MTLCaptureDescriptor",
    "OBJC_METACLASS_$_MTLCaptureDescriptor",
    C_CAPD,
    M_CAPD,
    RO_CAPD,
    MRO_CAPD
);
define_mtl_class!(
    "MTLCaptureManager",
    C_CAPM,
    M_CAPM,
    "OBJC_CLASS_$_MTLCaptureManager",
    "OBJC_METACLASS_$_MTLCaptureManager",
    RO_CAPM,
    MRO_CAPM,
    &raw const INIT_METHODS.0 as *const u8,
    &raw const SHARED_CAPTURE_METHODS.0 as *const u8
);
define_mtl_desc!(
    "MTLCommandQueueDescriptor",
    "OBJC_CLASS_$_MTLCommandQueueDescriptor",
    "OBJC_METACLASS_$_MTLCommandQueueDescriptor",
    C_CQ,
    M_CQ,
    RO_CQ,
    MRO_CQ
);
define_mtl_desc!(
    "MTLCompileOptions",
    "OBJC_CLASS_$_MTLCompileOptions",
    "OBJC_METACLASS_$_MTLCompileOptions",
    C_COMP,
    M_COMP,
    RO_COMP,
    MRO_COMP
);
define_mtl_desc!(
    "MTLComputePassDescriptor",
    "OBJC_CLASS_$_MTLComputePassDescriptor",
    "OBJC_METACLASS_$_MTLComputePassDescriptor",
    C_CP,
    M_CP,
    RO_CP,
    MRO_CP
);
define_mtl_desc!(
    "MTLComputePipelineDescriptor",
    "OBJC_CLASS_$_MTLComputePipelineDescriptor",
    "OBJC_METACLASS_$_MTLComputePipelineDescriptor",
    C_CPL,
    M_CPL,
    RO_CPL,
    MRO_CPL
);
define_mtl_desc!(
    "MTLCounterSampleBufferDescriptor",
    "OBJC_CLASS_$_MTLCounterSampleBufferDescriptor",
    "OBJC_METACLASS_$_MTLCounterSampleBufferDescriptor",
    C_CSB,
    M_CSB,
    RO_CSB,
    MRO_CSB
);
define_mtl_desc!(
    "MTLDepthStencilDescriptor",
    "OBJC_CLASS_$_MTLDepthStencilDescriptor",
    "OBJC_METACLASS_$_MTLDepthStencilDescriptor",
    C_DS,
    M_DS,
    RO_DS,
    MRO_DS
);
define_mtl_desc!(
    "MTLFunctionConstantValues",
    "OBJC_CLASS_$_MTLFunctionConstantValues",
    "OBJC_METACLASS_$_MTLFunctionConstantValues",
    C_FCV,
    M_FCV,
    RO_FCV,
    MRO_FCV
);
define_mtl_desc!(
    "MTLIndirectCommandBufferDescriptor",
    "OBJC_CLASS_$_MTLIndirectCommandBufferDescriptor",
    "OBJC_METACLASS_$_MTLIndirectCommandBufferDescriptor",
    C_ICB,
    M_ICB,
    RO_ICB,
    MRO_ICB
);
define_mtl_desc!(
    "MTLLogStateDescriptor",
    "OBJC_CLASS_$_MTLLogStateDescriptor",
    "OBJC_METACLASS_$_MTLLogStateDescriptor",
    C_LS,
    M_LS,
    RO_LS,
    MRO_LS
);
define_mtl_desc!(
    "MTLRenderPassDescriptor",
    "OBJC_CLASS_$_MTLRenderPassDescriptor",
    "OBJC_METACLASS_$_MTLRenderPassDescriptor",
    C_RP,
    M_RP,
    RO_RP,
    MRO_RP
);
define_mtl_desc!(
    "MTLRenderPipelineColorAttachmentDescriptor",
    "OBJC_CLASS_$_MTLRenderPipelineColorAttachmentDescriptor",
    "OBJC_METACLASS_$_MTLRenderPipelineColorAttachmentDescriptor",
    C_RPCA,
    M_RPCA,
    RO_RPCA,
    MRO_RPCA
);
define_mtl_desc!(
    "MTLRenderPipelineDescriptor",
    "OBJC_CLASS_$_MTLRenderPipelineDescriptor",
    "OBJC_METACLASS_$_MTLRenderPipelineDescriptor",
    C_RPD,
    M_RPD,
    RO_RPD,
    MRO_RPD
);
define_mtl_desc!(
    "MTLSamplerDescriptor",
    "OBJC_CLASS_$_MTLSamplerDescriptor",
    "OBJC_METACLASS_$_MTLSamplerDescriptor",
    C_SAMP,
    M_SAMP,
    RO_SAMP,
    MRO_SAMP
);
define_mtl_desc!(
    "MTLSharedEventListener",
    "OBJC_CLASS_$_MTLSharedEventListener",
    "OBJC_METACLASS_$_MTLSharedEventListener",
    C_SEL,
    M_SEL,
    RO_SEL,
    MRO_SEL
);
define_mtl_desc!(
    "MTLStencilDescriptor",
    "OBJC_CLASS_$_MTLStencilDescriptor",
    "OBJC_METACLASS_$_MTLStencilDescriptor",
    C_ST,
    M_ST,
    RO_ST,
    MRO_ST
);
define_mtl_desc!(
    "MTLTextureDescriptor",
    "OBJC_CLASS_$_MTLTextureDescriptor",
    "OBJC_METACLASS_$_MTLTextureDescriptor",
    C_TEX,
    M_TEX,
    RO_TEX,
    MRO_TEX
);
define_mtl_desc!(
    "MTLVertexAttributeDescriptor",
    "OBJC_CLASS_$_MTLVertexAttributeDescriptor",
    "OBJC_METACLASS_$_MTLVertexAttributeDescriptor",
    C_VA,
    M_VA,
    RO_VA,
    MRO_VA
);
define_mtl_desc!(
    "MTLVertexBufferLayoutDescriptor",
    "OBJC_CLASS_$_MTLVertexBufferLayoutDescriptor",
    "OBJC_METACLASS_$_MTLVertexBufferLayoutDescriptor",
    C_VBL,
    M_VBL,
    RO_VBL,
    MRO_VBL
);
define_mtl_desc!(
    "MTLVertexDescriptor",
    "OBJC_CLASS_$_MTLVertexDescriptor",
    "OBJC_METACLASS_$_MTLVertexDescriptor",
    C_VD,
    M_VD,
    RO_VD,
    MRO_VD
);

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static CLASS_LIST: Shared<[*const ClassObj; 23]> = Shared([
    &raw const C_ARG.0,
    &raw const C_BLIT.0,
    &raw const C_CAPD.0,
    &raw const C_CAPM.0,
    &raw const C_CQ.0,
    &raw const C_COMP.0,
    &raw const C_CP.0,
    &raw const C_CPL.0,
    &raw const C_CSB.0,
    &raw const C_DS.0,
    &raw const C_FCV.0,
    &raw const C_ICB.0,
    &raw const C_LS.0,
    &raw const C_RP.0,
    &raw const C_RPCA.0,
    &raw const C_RPD.0,
    &raw const C_SAMP.0,
    &raw const C_SEL.0,
    &raw const C_ST.0,
    &raw const C_TEX.0,
    &raw const C_VA.0,
    &raw const C_VBL.0,
    &raw const C_VD.0,
]);
