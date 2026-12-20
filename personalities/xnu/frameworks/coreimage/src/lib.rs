//! Poly's own `CoreImage.framework`: thin Mach-O dylib shim over
//! `poly_mac_syslibs::coreimage`, exporting all 7 Chrome-for-macOS x64 imports.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals)]

use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_void;
use core::ptr;
use poly_mac_syslibs::coreimage::*;

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn calloc(n: usize, size: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
    static __CFConstantStringClassReference: u8;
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
            return ptr::null_mut();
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
            return ptr::null_mut();
        }
        // SAFETY: `ptr` came from malloc/realloc.
        unsafe { realloc(ptr.cast(), new_size.max(1)).cast() }
    }
}

#[global_allocator]
static ALLOC: Malloc = Malloc;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    let msg = b"CoreImage[poly]: internal error\n";
    // SAFETY: static buffer write to stderr followed by abort.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

#[repr(transparent)]
pub struct Shared<T>(pub T);
// SAFETY: read-only static metadata.
unsafe impl<T> Sync for Shared<T> {}

#[repr(C)]
pub struct CFConstStr {
    isa: *const u8,
    info: u64,
    data: *const u8,
    len: usize,
}
// SAFETY: immutable CFConstantString record.
unsafe impl Sync for CFConstStr {}

macro_rules! ci_str {
    ($sym:ident, $data:ident, $val:expr) => {
        static $data: CFConstStr = CFConstStr {
            isa: &raw const __CFConstantStringClassReference,
            info: 0x07C8,
            data: $val.as_ptr(),
            len: $val.len(),
        };
        #[unsafe(no_mangle)]
        pub static $sym: Shared<*const CFConstStr> = Shared(&raw const $data);
    };
}

ci_str!(CIDetectorAccuracy, D_ACC, CI_DETECTOR_ACCURACY);
ci_str!(CIDetectorAccuracyHigh, D_ACC_HI, CI_DETECTOR_ACCURACY_HIGH);
ci_str!(CIDetectorAccuracyLow, D_ACC_LO, CI_DETECTOR_ACCURACY_LOW);
ci_str!(CIDetectorTypeFace, D_FACE, CI_DETECTOR_TYPE_FACE);
ci_str!(CIDetectorTypeText, D_TEXT, CI_DETECTOR_TYPE_TEXT);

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

fn alloc_obj(cls: &ClassObj) -> u64 {
    // SAFETY: allocates an 8-byte ObjC object header initialized with `cls`.
    unsafe {
        let p = calloc(1, 8).cast::<*const ClassObj>();
        if p.is_null() {
            return 0;
        }
        *p = cls;
        p as u64
    }
}

extern "C" fn detector_of_type(_cls: u64, _cmd: u64, _ty: u64, _ctx: u64, _opts: u64) -> u64 {
    alloc_obj(&CIDETECTOR_CLASS.0)
}
extern "C" fn detector_features(_this: u64, _cmd: u64, _image: u64) -> u64 {
    0
}
extern "C" fn image_with_cg(_cls: u64, _cmd: u64, _cg: u64) -> u64 {
    alloc_obj(&CIIMAGE_CLASS.0)
}

static DET_CLS_M: Shared<List<1>> = Shared(List {
    entsize: 24,
    count: 1,
    entries: [Entry {
        name: b"detectorOfType:context:options:\0".as_ptr(),
        types: b"@40@0:8@16@24@32\0".as_ptr(),
        imp: detector_of_type as *const (),
    }],
});
static DET_INST_M: Shared<List<1>> = Shared(List {
    entsize: 24,
    count: 1,
    entries: [Entry {
        name: b"featuresInImage:\0".as_ptr(),
        types: b"@24@0:8@16\0".as_ptr(),
        imp: detector_features as *const (),
    }],
});
static IMG_CLS_M: Shared<List<1>> = Shared(List {
    entsize: 24,
    count: 1,
    entries: [Entry {
        name: b"imageWithCGImage:\0".as_ptr(),
        types: b"@24@0:8^v16\0".as_ptr(),
        imp: image_with_cg as *const (),
    }],
});

macro_rules! define_cls {
    ($name:literal, $cls:ident, $meta:ident, $ro:ident, $mro:ident, $inst:expr, $cls_m:expr) => {
        static $ro: Shared<Ro> = Shared(Ro {
            flags: 0,
            instance_start: 8,
            instance_size: 8,
            reserved: 0,
            ivar_layout: 0,
            name: concat!($name, "\0").as_ptr(),
            methods: $inst,
            protocols: 0,
            ivars: 0,
            weak_ivar_layout: 0,
            properties: 0,
        });
        static $mro: Shared<Ro> = Shared(Ro {
            flags: 1,
            instance_start: 40,
            instance_size: 40,
            reserved: 0,
            ivar_layout: 0,
            name: concat!($name, "\0").as_ptr(),
            methods: $cls_m,
            protocols: 0,
            ivars: 0,
            weak_ivar_layout: 0,
            properties: 0,
        });
        #[unsafe(export_name = concat!("OBJC_METACLASS_$_", $name))]
        pub static $meta: Shared<ClassObj> = Shared(ClassObj {
            isa: &raw const OBJC_METACLASS_NSOBJECT,
            superclass: &raw const OBJC_METACLASS_NSOBJECT,
            cache: &raw const OBJC_EMPTY_CACHE,
            vtable: 0,
            data: &raw const $mro.0,
        });
        #[unsafe(export_name = concat!("OBJC_CLASS_$_", $name))]
        pub static $cls: Shared<ClassObj> = Shared(ClassObj {
            isa: &raw const $meta.0,
            superclass: &raw const OBJC_CLASS_NSOBJECT,
            cache: &raw const OBJC_EMPTY_CACHE,
            vtable: 0,
            data: &raw const $ro.0,
        });
    };
}

define_cls!(
    "CIDetector",
    CIDETECTOR_CLASS,
    CIDETECTOR_META,
    CIDETECTOR_RO,
    CIDETECTOR_META_RO,
    &raw const DET_INST_M.0 as *const u8,
    &raw const DET_CLS_M.0 as *const u8
);
define_cls!(
    "CIImage",
    CIIMAGE_CLASS,
    CIIMAGE_META,
    CIIMAGE_RO,
    CIIMAGE_META_RO,
    ptr::null(),
    &raw const IMG_CLS_M.0 as *const u8
);

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static CLASS_LIST: Shared<[*const ClassObj; 2]> = Shared([&raw const CIDETECTOR_CLASS.0, &raw const CIIMAGE_CLASS.0]);
