//! Poly's extra macOS frameworks and `libcups.2.dylib`: thin `no_std`
//! Mach-O dylib shims over `poly-mac-extra`.
//!
//! One Cargo crate with one feature per library so `-Zbuild-std` builds once
//! instead of 18 times (`cargo xtask macfw-extra`).

#![no_std]
#![allow(non_snake_case, non_upper_case_globals, clippy::not_unsafe_ptr_arg_deref)]

extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ffi::c_void;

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
    let msg = b"macfw-extra[poly]: internal error\n";
    // SAFETY: valid static stderr message followed by abort.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

#[repr(transparent)]
#[allow(dead_code)]
pub struct Shared<T>(pub T);
// SAFETY: read-only static metadata initialized by linker/dyld.
unsafe impl<T> Sync for Shared<T> {}

#[allow(dead_code)]
pub struct Global<T>(UnsafeCell<T>);
// SAFETY: single-threaded v0 runtime.
unsafe impl<T> Sync for Global<T> {}
#[allow(dead_code)]
impl<T> Global<T> {
    pub const fn new(v: T) -> Self {
        Self(UnsafeCell::new(v))
    }
    #[allow(clippy::mut_from_ref)]
    pub fn get(&self) -> &mut T {
        // SAFETY: single-threaded v0 runtime.
        unsafe { &mut *self.0.get() }
    }
}

/// CoreFoundation constant string object layout (excluding trailing NUL in `len`).
#[cfg(any(
    feature = "avfoundation",
    feature = "coremidi",
    feature = "vision",
    feature = "authenticationservices",
    feature = "screencapturekit",
    feature = "gamecontroller",
    feature = "mediaaccessibility",
    feature = "mediaplayer",
    feature = "corebluetooth",
    feature = "corehaptics",
    feature = "iobluetooth",
    feature = "opendirectory",
    feature = "accessibility",
))]
pub mod cf {
    use core::ffi::c_void;

    pub type Ref = *const c_void;

    unsafe extern "C" {
        pub static __CFConstantStringClassReference: u8;
        pub static kCFTypeArrayCallBacks: c_void;
        pub fn CFArrayCreate(alloc: Ref, values: *const Ref, num_values: isize, callbacks: *const c_void) -> Ref;
    }

    #[repr(C)]
    pub struct CFConstStr {
        pub isa: *const u8,
        pub info: u64,
        pub data: *const u8,
        pub len: usize,
    }
    // SAFETY: immutable constant string object.
    unsafe impl Sync for CFConstStr {}

    /// Creates an empty retained immutable `CFArray`/`NSArray`.
    #[allow(dead_code)]
    pub fn empty_array() -> Ref {
        // SAFETY: zero-element immutable CFArray with standard type callbacks.
        unsafe { CFArrayCreate(core::ptr::null(), core::ptr::null(), 0, &raw const kCFTypeArrayCallBacks) }
    }

    /// Exports an `NSString * const` / `CFStringRef` constant pointing at a static `CFConstStr`.
    /// `$val` must be a NUL-terminated ASCII byte slice (`*_Z` from `poly_mac_extra::constants`).
    #[macro_export]
    macro_rules! cfstr_export {
        ($sym:ident, $data:ident, $val:expr) => {
            static $data: $crate::cf::CFConstStr = $crate::cf::CFConstStr {
                isa: &raw const $crate::cf::__CFConstantStringClassReference,
                info: 0x07C8,
                data: $val.as_ptr(),
                len: $val.len() - 1,
            };
            #[unsafe(no_mangle)]
            pub static $sym: $crate::Shared<*const $crate::cf::CFConstStr> = $crate::Shared(&raw const $data);
        };
    }
}

/// Minimal Objective-C ABI class/metaclass records matching `poly_objc::abi`.
#[cfg(any(
    feature = "avfoundation",
    feature = "avfaudio",
    feature = "vision",
    feature = "authenticationservices",
    feature = "screencapturekit",
    feature = "gamecontroller",
    feature = "mediaplayer",
    feature = "corebluetooth",
    feature = "coreml",
    feature = "corehaptics",
    feature = "iobluetooth",
    feature = "opendirectory",
    feature = "accessibility",
    feature = "corelocation",
))]
pub mod objc {
    unsafe extern "C" {
        #[link_name = "OBJC_CLASS_$_NSObject"]
        pub static OBJC_CLASS_NSOBJECT: ClassObj;
        #[link_name = "OBJC_METACLASS_$_NSObject"]
        pub static OBJC_METACLASS_NSOBJECT: ClassObj;
        #[link_name = "_objc_empty_cache"]
        pub static OBJC_EMPTY_CACHE: u64;
    }

    #[repr(C)]
    pub struct ClassObj {
        pub isa: *const ClassObj,
        pub superclass: *const ClassObj,
        pub cache: *const u64,
        pub vtable: usize,
        pub data: *const Ro,
    }

    #[repr(C)]
    pub struct Ro {
        pub flags: u32,
        pub instance_start: u32,
        pub instance_size: u32,
        pub reserved: u32,
        pub ivar_layout: usize,
        pub name: *const u8,
        pub methods: *const u8,
        pub protocols: usize,
        pub ivars: usize,
        pub weak_ivar_layout: usize,
        pub properties: usize,
    }

    #[repr(C)]
    pub struct Entry {
        pub name: *const u8,
        pub types: *const u8,
        pub imp: *const (),
    }

    #[repr(C)]
    pub struct List<const N: usize> {
        pub entsize: u32,
        pub count: u32,
        pub entries: [Entry; N],
    }

    #[allow(dead_code)]
    pub extern "C" fn ret_nil(_this: u64, _cmd: u64) -> u64 {
        0
    }

    #[allow(dead_code)]
    pub extern "C" fn ret_nil_1(_this: u64, _cmd: u64, _a: u64) -> u64 {
        0
    }

    #[allow(dead_code)]
    pub extern "C" fn ret_nil_3(_this: u64, _cmd: u64, _a: u64, _b: u64, _c: u64) -> u64 {
        0
    }

    #[allow(dead_code)]
    pub extern "C" fn ret_self(this: u64, _cmd: u64) -> u64 {
        this
    }

    #[allow(dead_code)]
    pub extern "C" fn ret_noop(_this: u64, _cmd: u64) {}

    #[macro_export]
    macro_rules! objc_method {
        ($name:literal, $types:literal, $f:expr) => {
            $crate::objc::Entry {
                name: concat!($name, "\0").as_ptr(),
                types: concat!($types, "\0").as_ptr(),
                imp: $f as *const (),
            }
        };
    }

    #[macro_export]
    macro_rules! define_objc_class {
        ($name:literal, $cls_sym:ident, $meta_sym:ident, $cls_ro:ident, $meta_ro:ident,
         $inst_methods:expr, $cls_methods:expr) => {
            static $cls_ro: $crate::Shared<$crate::objc::Ro> = $crate::Shared($crate::objc::Ro {
                flags: 0x0080_0000, // RO_POLY_STUB: unimplemented selectors return nil/0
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
            static $meta_ro: $crate::Shared<$crate::objc::Ro> = $crate::Shared($crate::objc::Ro {
                flags: 0x0080_0001, // RO_META | RO_POLY_STUB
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
            static $meta_sym: $crate::Shared<$crate::objc::ClassObj> = $crate::Shared($crate::objc::ClassObj {
                isa: &raw const $crate::objc::OBJC_METACLASS_NSOBJECT,
                superclass: &raw const $crate::objc::OBJC_METACLASS_NSOBJECT,
                cache: &raw const $crate::objc::OBJC_EMPTY_CACHE,
                vtable: 0,
                data: &raw const $meta_ro.0,
            });
            #[unsafe(export_name = concat!("OBJC_CLASS_$_", $name))]
            pub static $cls_sym: $crate::Shared<$crate::objc::ClassObj> = $crate::Shared($crate::objc::ClassObj {
                isa: &raw const $meta_sym.0,
                superclass: &raw const $crate::objc::OBJC_CLASS_NSOBJECT,
                cache: &raw const $crate::objc::OBJC_EMPTY_CACHE,
                vtable: 0,
                data: &raw const $cls_ro.0,
            });
            const _: () = {
                #[used]
                #[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
                static ENTRY: $crate::Shared<*const $crate::objc::ClassObj> = $crate::Shared(&raw const $cls_sym.0);
            };
        };
        (export_meta, $name:literal, $cls_sym:ident, $meta_sym:ident, $cls_ro:ident, $meta_ro:ident,
         $inst_methods:expr, $cls_methods:expr) => {
            static $cls_ro: $crate::Shared<$crate::objc::Ro> = $crate::Shared($crate::objc::Ro {
                flags: 0x0080_0000, // RO_POLY_STUB: unimplemented selectors return nil/0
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
            static $meta_ro: $crate::Shared<$crate::objc::Ro> = $crate::Shared($crate::objc::Ro {
                flags: 0x0080_0001, // RO_META | RO_POLY_STUB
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
            #[unsafe(export_name = concat!("OBJC_METACLASS_$_", $name))]
            pub static $meta_sym: $crate::Shared<$crate::objc::ClassObj> = $crate::Shared($crate::objc::ClassObj {
                isa: &raw const $crate::objc::OBJC_METACLASS_NSOBJECT,
                superclass: &raw const $crate::objc::OBJC_METACLASS_NSOBJECT,
                cache: &raw const $crate::objc::OBJC_EMPTY_CACHE,
                vtable: 0,
                data: &raw const $meta_ro.0,
            });
            #[unsafe(export_name = concat!("OBJC_CLASS_$_", $name))]
            pub static $cls_sym: $crate::Shared<$crate::objc::ClassObj> = $crate::Shared($crate::objc::ClassObj {
                isa: &raw const $meta_sym.0,
                superclass: &raw const $crate::objc::OBJC_CLASS_NSOBJECT,
                cache: &raw const $crate::objc::OBJC_EMPTY_CACHE,
                vtable: 0,
                data: &raw const $cls_ro.0,
            });
            const _: () = {
                #[used]
                #[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
                static ENTRY: $crate::Shared<*const $crate::objc::ClassObj> = $crate::Shared(&raw const $cls_sym.0);
            };
        };
    }
}

#[cfg(feature = "accessibility")]
mod accessibility;
#[cfg(feature = "authenticationservices")]
mod authenticationservices;
#[cfg(feature = "avfaudio")]
mod avfaudio;
#[cfg(feature = "avfoundation")]
mod avfoundation;
#[cfg(feature = "corebluetooth")]
mod corebluetooth;
#[cfg(feature = "corehaptics")]
mod corehaptics;
#[cfg(feature = "corelocation")]
mod corelocation;
#[cfg(feature = "coremidi")]
mod coremidi;
#[cfg(feature = "coreml")]
mod coreml;
#[cfg(feature = "forcefeedback")]
mod forcefeedback;
#[cfg(feature = "gamecontroller")]
mod gamecontroller;
#[cfg(feature = "iobluetooth")]
mod iobluetooth;
#[cfg(feature = "libcups")]
mod libcups;
#[cfg(feature = "mediaaccessibility")]
mod mediaaccessibility;
#[cfg(feature = "mediaplayer")]
mod mediaplayer;
#[cfg(feature = "opendirectory")]
mod opendirectory;
#[cfg(feature = "screencapturekit")]
mod screencapturekit;
#[cfg(feature = "vision")]
mod vision;
