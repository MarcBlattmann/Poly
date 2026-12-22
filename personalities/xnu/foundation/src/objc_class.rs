//! Compiled Objective-C class metadata layout (matching `poly_objc::abi` and
//! `personalities/xnu/libobjc/src/nsobject.rs`) and `objc_msgSend` helpers.

#![allow(dead_code)]

use crate::sys;
use core::ffi::c_char;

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

#[repr(transparent)]
pub struct Shared<T>(pub T);

// SAFETY: written once by the linker and dyld, read-only at runtime.
unsafe impl<T> Sync for Shared<T> {}

macro_rules! m {
    ($name:literal, $types:literal, $f:expr) => {
        $crate::objc_class::Entry {
            name: concat!($name, "\0").as_ptr(),
            types: concat!($types, "\0").as_ptr(),
            imp: $f as *const (),
        }
    };
}
pub(crate) use m;

/// Helper macro to define an Objective-C class + metaclass pair inheriting from
/// `super_cls` / `super_meta` and exported as `OBJC_CLASS_$_<Name>` and
/// `OBJC_METACLASS_$_<Name>`.
macro_rules! define_class {
    (
        name: $name_str:literal,
        class_sym: $cls_sym:literal,
        meta_sym: $meta_sym:literal,
        class_ident: $cls:ident,
        meta_ident: $meta:ident,
        super_class: $super_cls:expr,
        super_meta: $super_meta:expr,
        instance_size: $inst_size:expr,
        instance_methods: [$($im:expr),* $(,)?],
        class_methods: [$($cm:expr),* $(,)?]
    ) => {
        const _: () = {};
        mod __cls_def {
            #[allow(unused_imports)]
            use super::*;
            use $crate::objc_class::{ClassObj, List, Ro, Shared};
            use $crate::sys;

            static NAME: &[u8] = concat!($name_str, "\0").as_bytes();
            const IM_COUNT: usize = 0usize $(+ { let _ = stringify!($im); 1 })*;
            const CM_COUNT: usize = 0usize $(+ { let _ = stringify!($cm); 1 })*;

            static IM_LIST: Shared<List<IM_COUNT>> = Shared(List {
                entsize: 24,
                count: IM_COUNT as u32,
                entries: [$($im),*],
            });
            static CM_LIST: Shared<List<CM_COUNT>> = Shared(List {
                entsize: 24,
                count: CM_COUNT as u32,
                entries: [$($cm),*],
            });

            static CLASS_RO: Shared<Ro> = Shared(Ro {
                flags: 0,
                instance_start: 8,
                instance_size: $inst_size,
                reserved: 0,
                ivar_layout: 0,
                name: NAME.as_ptr(),
                methods: if IM_COUNT == 0 { core::ptr::null() } else { &raw const IM_LIST.0 as *const u8 },
                protocols: 0,
                ivars: 0,
                weak_ivar_layout: 0,
                properties: 0,
            });

            static META_RO: Shared<Ro> = Shared(Ro {
                flags: 1,
                instance_start: 40,
                instance_size: 40,
                reserved: 0,
                ivar_layout: 0,
                name: NAME.as_ptr(),
                methods: if CM_COUNT == 0 { core::ptr::null() } else { &raw const CM_LIST.0 as *const u8 },
                protocols: 0,
                ivars: 0,
                weak_ivar_layout: 0,
                properties: 0,
            });

            #[unsafe(export_name = $meta_sym)]
            pub static $meta: Shared<ClassObj> = Shared(ClassObj {
                isa: &raw const sys::OBJC_METACLASS_NSOBJECT,
                superclass: $super_meta,
                cache: &raw const sys::_objc_empty_cache as *const u64,
                vtable: 0,
                data: &raw const META_RO.0,
            });

            #[unsafe(export_name = $cls_sym)]
            pub static $cls: Shared<ClassObj> = Shared(ClassObj {
                isa: &raw const $meta.0,
                superclass: $super_cls,
                cache: &raw const sys::_objc_empty_cache as *const u64,
                vtable: 0,
                data: &raw const CLASS_RO.0,
            });

            #[used]
            #[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
            static CLASSLIST_ENTRY: Shared<*const ClassObj> = Shared(&raw const $cls.0);
        }
        #[allow(unused_imports)]
        pub use self::__cls_def::{$cls, $meta};
    };
}
pub(crate) use define_class;

pub fn sel(name: &[u8]) -> u64 {
    // SAFETY: caller passes a NUL-terminated selector name.
    unsafe { sys::sel_registerName(name.as_ptr().cast::<c_char>()) }
}

pub fn send0(obj: u64, s: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    // SAFETY: standard 0-arg ObjC message send.
    unsafe { sys::objc_msgSend(obj, s) }
}

pub fn send1(obj: u64, s: u64, a: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    // SAFETY: `objc_msgSend` dispatches to the method's C ABI signature.
    let f: unsafe extern "C" fn(u64, u64, u64) -> u64 = unsafe { core::mem::transmute(sys::objc_msgSend as *const ()) };
    // SAFETY: valid message send.
    unsafe { f(obj, s, a) }
}

pub fn send2(obj: u64, s: u64, a: u64, b: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    // SAFETY: `objc_msgSend` dispatches to the method's C ABI signature.
    let f: unsafe extern "C" fn(u64, u64, u64, u64) -> u64 =
        unsafe { core::mem::transmute(sys::objc_msgSend as *const ()) };
    // SAFETY: valid message send.
    unsafe { f(obj, s, a, b) }
}

pub fn retain(obj: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    // SAFETY: valid ObjC object or bridged CF object.
    unsafe { sys::objc_retain(obj) }
}

pub fn release(obj: u64) {
    if obj != 0 {
        // SAFETY: valid ObjC object or bridged CF object.
        unsafe { sys::objc_release(obj) };
    }
}

pub fn autorelease(obj: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    // SAFETY: valid ObjC object or bridged CF object.
    unsafe { sys::objc_autorelease(obj) }
}

/// Shared retain/release/retainCount/isEqual/hash/description methods for all
/// toll-free bridged CoreFoundation classes (`NSString`, `NSData`, `NSArray`,
/// `NSDictionary`, `NSSet`, `NSNumber`, `NSNull`, `NSDate`, `NSURL`).
pub extern "C" fn cf_retain(this: u64, _cmd: u64) -> u64 {
    if this != 0 {
        // SAFETY: `this` is a valid CF object.
        unsafe { sys::CFRetain(this as sys::Ref) };
    }
    this
}

pub extern "C" fn cf_release(this: u64, _cmd: u64) {
    if this != 0 {
        // SAFETY: `this` is a valid CF object.
        unsafe { sys::CFRelease(this as sys::Ref) };
    }
}

pub extern "C" fn cf_retain_count(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: `this` is a valid CF object.
    unsafe { sys::CFGetRetainCount(this as sys::Ref) as u64 }
}

pub extern "C" fn cf_hash(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: `this` is a valid CF object.
    unsafe { sys::CFHash(this as sys::Ref) as u64 }
}

pub extern "C" fn cf_is_equal(this: u64, _cmd: u64, other: u64) -> i8 {
    if this == other {
        return 1;
    }
    if this == 0 || other == 0 {
        return 0;
    }
    // SAFETY: both are valid objects; `CFEqual` handles bridged CF types.
    unsafe { i8::from(sys::CFEqual(this as sys::Ref, other as sys::Ref) != 0) }
}

pub extern "C" fn cf_copy_self(this: u64, _cmd: u64, _zone: u64) -> u64 {
    cf_retain(this, _cmd)
}
