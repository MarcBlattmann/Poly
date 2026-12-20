//! `NSAutoreleasePool`: pushes and pops `libobjc`'s per-thread autorelease pool
//! stack (`objc_autoreleasePoolPush` / `objc_autoreleasePoolPop`).

use crate::objc_class::{ClassObj, define_class, m};
use crate::sys;
use core::ffi::c_void;

#[repr(C)]
struct PoolObj {
    isa: *const ClassObj,
    token: *mut c_void,
}

extern "C" fn i_init(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: `this` was allocated with `instance_size = 16` (`PoolObj`).
    let token = unsafe { sys::objc_autoreleasePoolPush() };
    // SAFETY: valid `PoolObj`.
    unsafe { (*(this as *mut PoolObj)).token = token };
    this
}

extern "C" fn i_drain_or_release(this: u64, _cmd: u64) {
    if this == 0 {
        return;
    }
    // SAFETY: valid `PoolObj`.
    let token = unsafe {
        let p = &mut *(this as *mut PoolObj);
        let t = p.token;
        p.token = core::ptr::null_mut();
        t
    };
    if !token.is_null() {
        // SAFETY: `token` came from `objc_autoreleasePoolPush`.
        unsafe { sys::objc_autoreleasePoolPop(token) };
    }
    // SAFETY: dispose the pool instance itself.
    unsafe { sys::object_dispose(this) };
}

define_class! {
    name: "NSAutoreleasePool",
    class_sym: "OBJC_CLASS_$_NSAutoreleasePool",
    meta_sym: "OBJC_METACLASS_$_NSAutoreleasePool",
    class_ident: CLASS,
    meta_ident: META,
    super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
    super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
    instance_size: 16,
    instance_methods: [
        m!("init", "@16@0:8", i_init),
        m!("drain", "v16@0:8", i_drain_or_release),
        m!("release", "Vv16@0:8", i_drain_or_release),
    ],
    class_methods: []
}
