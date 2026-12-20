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

use alloc::boxed::Box;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_void;
use poly_mac_metal::metal::{CompileOptions, MetalRuntime, TextureDescriptor};
use poly_mac_metal::software::{MtlClearColor, MtlLoadAction, MtlRenderPassDescriptor, MtlStoreAction};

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

// Real descriptor object layouts backed by `poly_mac_metal`.
#[repr(C)]
struct MtlTextureDescObj {
    isa: *const ClassObj,
    desc: TextureDescriptor,
}

#[repr(C)]
struct MtlCompileOptsObj {
    isa: *const ClassObj,
    opts: CompileOptions,
}

#[repr(C)]
struct MtlRenderPassDescObj {
    isa: *const ClassObj,
    desc: MtlRenderPassDescriptor,
}

#[repr(C)]
struct MtlColorAttachmentObj {
    isa: *const ClassObj,
    pixel_format: u64,
    load_action: MtlLoadAction,
    store_action: MtlStoreAction,
    clear_color: MtlClearColor,
}

// Minimal class methods for descriptor factories frequently queried on nil/no-GPU fallback.
extern "C" fn mtl_return_nil(_this: u64, _cmd: u64) -> u64 {
    0
}

extern "C" fn mtl_return_self(this: u64, _cmd: u64) -> u64 {
    this
}

extern "C" fn tex_desc_2d(_cls: u64, _cmd: u64, pixel_format: u64, width: u64, height: u64, mipmapped: u8) -> u64 {
    let desc = TextureDescriptor::texture_2d(pixel_format, width, height, mipmapped != 0);
    Box::into_raw(Box::new(MtlTextureDescObj { isa: &raw const C_TEX.0, desc })) as u64
}

extern "C" fn tex_desc_alloc(_cls: u64, _cmd: u64) -> u64 {
    Box::into_raw(Box::new(MtlTextureDescObj { isa: &raw const C_TEX.0, desc: TextureDescriptor::default() })) as u64
}

extern "C" fn tex_desc_pixel_format(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: `this` is an `MtlTextureDescObj`.
    unsafe { (*(this as *const MtlTextureDescObj)).desc.pixel_format }
}

extern "C" fn tex_desc_set_pixel_format(this: u64, _cmd: u64, val: u64) {
    if this != 0 {
        // SAFETY: `this` is a live `MtlTextureDescObj`.
        unsafe { (*(this as *mut MtlTextureDescObj)).desc.pixel_format = val };
    }
}

extern "C" fn tex_desc_width(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: `this` is an `MtlTextureDescObj`.
    unsafe { (*(this as *const MtlTextureDescObj)).desc.width }
}

extern "C" fn tex_desc_set_width(this: u64, _cmd: u64, val: u64) {
    if this != 0 {
        // SAFETY: `this` is a live `MtlTextureDescObj`.
        unsafe { (*(this as *mut MtlTextureDescObj)).desc.width = val.max(1) };
    }
}

extern "C" fn tex_desc_height(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: `this` is an `MtlTextureDescObj`.
    unsafe { (*(this as *const MtlTextureDescObj)).desc.height }
}

extern "C" fn tex_desc_set_height(this: u64, _cmd: u64, val: u64) {
    if this != 0 {
        // SAFETY: `this` is a live `MtlTextureDescObj`.
        unsafe { (*(this as *mut MtlTextureDescObj)).desc.height = val.max(1) };
    }
}

extern "C" fn tex_desc_mipmap_levels(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: `this` is an `MtlTextureDescObj`.
    unsafe { (*(this as *const MtlTextureDescObj)).desc.mipmap_level_count }
}

extern "C" fn compile_opts_alloc(_cls: u64, _cmd: u64) -> u64 {
    Box::into_raw(Box::new(MtlCompileOptsObj { isa: &raw const C_COMP.0, opts: CompileOptions::default() })) as u64
}

extern "C" fn compile_opts_fast_math(this: u64, _cmd: u64) -> u8 {
    if this == 0 {
        return 0;
    }
    // SAFETY: `this` is an `MtlCompileOptsObj`.
    unsafe { u8::from((*(this as *const MtlCompileOptsObj)).opts.fast_math_enabled) }
}

extern "C" fn compile_opts_set_fast_math(this: u64, _cmd: u64, val: u8) {
    if this != 0 {
        // SAFETY: `this` is a live `MtlCompileOptsObj`.
        unsafe { (*(this as *mut MtlCompileOptsObj)).opts.fast_math_enabled = val != 0 };
    }
}

extern "C" fn compile_opts_lang_version(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: `this` is an `MtlCompileOptsObj`.
    unsafe { (*(this as *const MtlCompileOptsObj)).opts.language_version }
}

extern "C" fn rp_desc_factory(_cls: u64, _cmd: u64) -> u64 {
    Box::into_raw(Box::new(MtlRenderPassDescObj { isa: &raw const C_RP.0, desc: MtlRenderPassDescriptor::new() }))
        as u64
}

extern "C" fn rpca_alloc(_cls: u64, _cmd: u64) -> u64 {
    Box::into_raw(Box::new(MtlColorAttachmentObj {
        isa: &raw const C_RPCA.0,
        pixel_format: 0,
        load_action: MtlLoadAction::DontCare,
        store_action: MtlStoreAction::DontCare,
        clear_color: MtlClearColor::CLEAR,
    })) as u64
}

extern "C" fn rpca_pixel_format(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: `this` is an `MtlColorAttachmentObj`.
    unsafe { (*(this as *const MtlColorAttachmentObj)).pixel_format }
}

extern "C" fn rpca_set_pixel_format(this: u64, _cmd: u64, val: u64) {
    if this != 0 {
        // SAFETY: `this` is a live `MtlColorAttachmentObj`.
        unsafe { (*(this as *mut MtlColorAttachmentObj)).pixel_format = val };
    }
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

static TEX_CLS_METHODS: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [
        m!("alloc", "@16@0:8", tex_desc_alloc),
        m!("texture2DDescriptorWithPixelFormat:width:height:mipmapped:", "@44@0:8Q16Q24Q32B40", tex_desc_2d),
    ],
});

static TEX_INST_METHODS: Shared<List<8>> = Shared(List {
    entsize: 24,
    count: 8,
    entries: [
        m!("init", "@16@0:8", mtl_return_self),
        m!("pixelFormat", "Q16@0:8", tex_desc_pixel_format),
        m!("setPixelFormat:", "v24@0:8Q16", tex_desc_set_pixel_format),
        m!("width", "Q16@0:8", tex_desc_width),
        m!("setWidth:", "v24@0:8Q16", tex_desc_set_width),
        m!("height", "Q16@0:8", tex_desc_height),
        m!("setHeight:", "v24@0:8Q16", tex_desc_set_height),
        m!("mipmapLevelCount", "Q16@0:8", tex_desc_mipmap_levels),
    ],
});

static COMP_CLS_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("alloc", "@16@0:8", compile_opts_alloc)] });

static COMP_INST_METHODS: Shared<List<4>> = Shared(List {
    entsize: 24,
    count: 4,
    entries: [
        m!("init", "@16@0:8", mtl_return_self),
        m!("fastMathEnabled", "B16@0:8", compile_opts_fast_math),
        m!("setFastMathEnabled:", "v20@0:8B16", compile_opts_set_fast_math),
        m!("languageVersion", "Q16@0:8", compile_opts_lang_version),
    ],
});

static RP_CLS_METHODS: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [m!("alloc", "@16@0:8", rp_desc_factory), m!("renderPassDescriptor", "@16@0:8", rp_desc_factory)],
});

static RPCA_CLS_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("alloc", "@16@0:8", rpca_alloc)] });

static RPCA_INST_METHODS: Shared<List<3>> = Shared(List {
    entsize: 24,
    count: 3,
    entries: [
        m!("init", "@16@0:8", mtl_return_self),
        m!("pixelFormat", "Q16@0:8", rpca_pixel_format),
        m!("setPixelFormat:", "v24@0:8Q16", rpca_set_pixel_format),
    ],
});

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
define_mtl_class!(
    "MTLCompileOptions",
    C_COMP,
    M_COMP,
    "OBJC_CLASS_$_MTLCompileOptions",
    "OBJC_METACLASS_$_MTLCompileOptions",
    RO_COMP,
    MRO_COMP,
    &raw const COMP_INST_METHODS.0 as *const u8,
    &raw const COMP_CLS_METHODS.0 as *const u8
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
define_mtl_class!(
    "MTLRenderPassDescriptor",
    C_RP,
    M_RP,
    "OBJC_CLASS_$_MTLRenderPassDescriptor",
    "OBJC_METACLASS_$_MTLRenderPassDescriptor",
    RO_RP,
    MRO_RP,
    &raw const INIT_METHODS.0 as *const u8,
    &raw const RP_CLS_METHODS.0 as *const u8
);
define_mtl_class!(
    "MTLRenderPipelineColorAttachmentDescriptor",
    C_RPCA,
    M_RPCA,
    "OBJC_CLASS_$_MTLRenderPipelineColorAttachmentDescriptor",
    "OBJC_METACLASS_$_MTLRenderPipelineColorAttachmentDescriptor",
    RO_RPCA,
    MRO_RPCA,
    &raw const RPCA_INST_METHODS.0 as *const u8,
    &raw const RPCA_CLS_METHODS.0 as *const u8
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
define_mtl_class!(
    "MTLTextureDescriptor",
    C_TEX,
    M_TEX,
    "OBJC_CLASS_$_MTLTextureDescriptor",
    "OBJC_METACLASS_$_MTLTextureDescriptor",
    RO_TEX,
    MRO_TEX,
    &raw const TEX_INST_METHODS.0 as *const u8,
    &raw const TEX_CLS_METHODS.0 as *const u8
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
