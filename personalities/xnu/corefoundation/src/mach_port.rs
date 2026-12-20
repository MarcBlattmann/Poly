//! CFMachPort (`<CoreFoundation/CFMachPort.h>`).

use crate::base::{self, Boolean, CFIndex, Header, Ref, id};
use crate::runloop::SourceContext;
use core::ffi::c_void;

pub type MachPortCallBack = Option<unsafe extern "C" fn(Ref, *mut c_void, CFIndex, *mut c_void)>;
pub type MachPortInvalidationCallBack = Option<unsafe extern "C" fn(Ref, *mut c_void)>;

/// `CFMachPortContext` (`<CoreFoundation/CFMachPort.h>`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MachPortContext {
    pub version: CFIndex,
    pub info: *mut c_void,
    pub retain: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    pub release: Option<unsafe extern "C" fn(*const c_void)>,
    pub copy_description: Option<unsafe extern "C" fn(*const c_void) -> Ref>,
}

const NO_CTX: MachPortContext =
    MachPortContext { version: 0, info: core::ptr::null_mut(), retain: None, release: None, copy_description: None };

#[repr(C)]
pub struct MachPort {
    h: Header,
    port: u32,
    callout: MachPortCallBack,
    ctx: MachPortContext,
    invalid_cb: MachPortInvalidationCallBack,
    valid: bool,
}

fn get_mut<'a>(cf: Ref) -> &'a mut MachPort {
    if base::type_of(cf) != id::MACH_PORT {
        base::crash("not a CFMachPort");
    }
    // SAFETY: verified type id is `MACH_PORT`; v0 is single-threaded.
    unsafe { &mut *(cf as *mut MachPort) }
}

/// # Safety
/// The object's retain count reached zero.
pub unsafe fn destroy(cf: Ref) {
    let mp = get_mut(cf);
    if let Some(rel) = mp.ctx.release {
        // SAFETY: user-provided release callback for `ctx.info`.
        unsafe { rel(mp.ctx.info) };
    }
    // SAFETY: object was constructed by `base::make`.
    unsafe { base::destroy::<MachPort>(cf) };
}

fn copy_ctx(ctx: *const MachPortContext) -> MachPortContext {
    if ctx.is_null() {
        return NO_CTX;
    }
    // SAFETY: caller guarantees `ctx` points to a valid `CFMachPortContext`.
    let mut c = unsafe { *ctx };
    if let Some(ret) = c.retain {
        // SAFETY: user-provided retain callback for `ctx.info`.
        c.info = unsafe { ret(c.info) } as *mut c_void;
    }
    c
}

#[unsafe(no_mangle)]
pub extern "C" fn CFMachPortGetTypeID() -> usize {
    id::MACH_PORT
}

/// # Safety
/// `ctx` and `should_free_info` are null or valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn CFMachPortCreateWithPort(
    alloc: Ref,
    port_num: u32,
    callout: MachPortCallBack,
    ctx: *const MachPortContext,
    should_free_info: *mut Boolean,
) -> Ref {
    if !should_free_info.is_null() {
        // SAFETY: caller guarantees `should_free_info` is writable.
        unsafe { *should_free_info = 0 };
    }
    if port_num == 0 {
        return core::ptr::null();
    }
    let c = copy_ctx(ctx);
    base::make(alloc, id::MACH_PORT, false, |h| MachPort {
        h,
        port: port_num,
        callout,
        ctx: c,
        invalid_cb: None,
        valid: true,
    }) as Ref
}

/// # Safety
/// `ctx` and `should_free_info` are null or valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn CFMachPortCreate(
    alloc: Ref,
    callout: MachPortCallBack,
    ctx: *const MachPortContext,
    should_free_info: *mut Boolean,
) -> Ref {
    let Some(port) = crate::sys::new_port() else {
        if !should_free_info.is_null() {
            // SAFETY: caller guarantees `should_free_info` is writable.
            unsafe { *should_free_info = 0 };
        }
        return core::ptr::null();
    };
    // SAFETY: delegates pointer validity contract.
    unsafe { CFMachPortCreateWithPort(alloc, port, callout, ctx, should_free_info) }
}

#[unsafe(no_mangle)]
pub extern "C" fn CFMachPortGetPort(mp: Ref) -> u32 {
    get_mut(mp).port
}

/// # Safety
/// `ctx` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn CFMachPortGetContext(mp: Ref, ctx: *mut MachPortContext) {
    if !ctx.is_null() {
        // SAFETY: caller guarantees `ctx` is writable.
        unsafe { *ctx = get_mut(mp).ctx };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CFMachPortIsValid(mp: Ref) -> Boolean {
    get_mut(mp).valid as Boolean
}

#[unsafe(no_mangle)]
pub extern "C" fn CFMachPortInvalidate(mp: Ref) {
    let m = get_mut(mp);
    if !m.valid {
        return;
    }
    m.valid = false;
    let cb = m.invalid_cb;
    let info = m.ctx.info;
    if let Some(f) = cb {
        // SAFETY: caller-registered invalidation callback.
        unsafe { f(mp, info) };
    }
}

unsafe extern "C" fn retain_mach_port(info: *const c_void) -> *const c_void {
    base::retain(info as Ref)
}

unsafe extern "C" fn release_mach_port(info: *const c_void) {
    base::release(info as Ref);
}

#[unsafe(no_mangle)]
pub extern "C" fn CFMachPortCreateRunLoopSource(alloc: Ref, mp: Ref, order: CFIndex) -> Ref {
    if mp.is_null() || !get_mut(mp).valid {
        return core::ptr::null();
    }
    let ctx = SourceContext {
        version: 0,
        info: mp as *mut c_void,
        retain: Some(retain_mach_port),
        release: Some(release_mach_port),
        copy_description: None,
        equal: None,
        hash: None,
        schedule: None,
        cancel: None,
        perform: None,
    };
    // SAFETY: local stack `SourceContext` copied by `CFRunLoopSourceCreate`.
    unsafe { crate::runloop::CFRunLoopSourceCreate(alloc, order, &ctx) }
}
