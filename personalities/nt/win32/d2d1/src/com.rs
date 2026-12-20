//! Shared COM scaffolding for `d2d1.dll`.

use core::ffi::c_void;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::abi::{GUID, HRESULT, IID_IUnknown};

// winerror.h
pub const S_OK: HRESULT = 0;
pub const E_NOTIMPL: HRESULT = 0x8000_4001u32 as i32;
pub const E_NOINTERFACE: HRESULT = 0x8000_4002u32 as i32;
pub const E_POINTER: HRESULT = 0x8000_4003u32 as i32;
pub const E_INVALIDARG: HRESULT = 0x8007_0057u32 as i32;

/// First field of every COM object handed out by `d2d1.dll`.
#[repr(C)]
pub struct Head {
    pub vtbl: *const c_void,
    pub refs: AtomicU32,
    pub dtor: unsafe fn(*mut Head),
    pub iids: &'static [GUID],
}

impl Head {
    pub fn new(vtbl: *const c_void, dtor: unsafe fn(*mut Head), iids: &'static [GUID]) -> Self {
        Self { vtbl, refs: AtomicU32::new(1), dtor, iids }
    }
}

pub fn into_raw<T>(obj: T) -> *mut T {
    alloc::boxed::Box::into_raw(alloc::boxed::Box::new(obj))
}

pub unsafe fn drop_box<T>(h: *mut Head) {
    // SAFETY: `h` was created by `Box::into_raw(Box::new(val: T))` whose first field is `Head`.
    drop(unsafe { alloc::boxed::Box::from_raw(h as *mut T) });
}

pub unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    // SAFETY: every object starts with a `Head`.
    let h = unsafe { &*(this as *const Head) };
    h.refs.fetch_add(1, Ordering::Relaxed) + 1
}

pub unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    // SAFETY: every object starts with a `Head`.
    let h = unsafe { &*(this as *const Head) };
    let n = h.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if n == 0 {
        // SAFETY: last reference dropped.
        unsafe { (h.dtor)(this as *mut Head) };
    }
    n
}

pub unsafe extern "system" fn query_interface(this: *mut c_void, riid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `out` is non-null.
    unsafe { *out = core::ptr::null_mut() };
    if riid.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: valid `GUID` and our COM object `Head`.
    let (iid, h) = unsafe { (*riid, &*(this as *const Head)) };
    if iid == IID_IUnknown || h.iids.contains(&iid) {
        // SAFETY: live object, writable output.
        unsafe {
            add_ref(this);
            *out = this;
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

pub unsafe fn com_add_ref(obj: *mut c_void) {
    if obj.is_null() {
        return;
    }
    // SAFETY: COM object slot 1 is `AddRef`.
    unsafe {
        let vt = *(obj as *const *const usize);
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = core::mem::transmute(*vt.add(1));
        f(obj);
    }
}

pub unsafe fn com_release(obj: *mut c_void) {
    if obj.is_null() {
        return;
    }
    // SAFETY: COM object slot 2 is `Release`.
    unsafe {
        let vt = *(obj as *const *const usize);
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = core::mem::transmute(*vt.add(2));
        f(obj);
    }
}

pub unsafe fn put<T>(out: *mut *mut T, v: *mut T) {
    if !out.is_null() {
        // SAFETY: caller passed writable output pointer.
        unsafe { *out = v };
    }
}

pub unsafe fn put_val<T>(out: *mut T, v: T) {
    if !out.is_null() {
        // SAFETY: caller passed writable output pointer.
        unsafe { *out = v };
    }
}

pub unsafe fn vtbl<'a, V>(obj: *mut c_void) -> &'a V {
    // SAFETY: first word of a COM object is its vtable pointer.
    unsafe { &**(obj as *const *const V) }
}

pub unsafe extern "system" fn not_implemented() -> HRESULT {
    E_NOTIMPL
}

#[macro_export]
macro_rules! stub {
    () => {
        // SAFETY: on x64 an `extern "system"` function ignoring arguments returns EAX.
        unsafe { core::mem::transmute::<unsafe extern "system" fn() -> i32, _>($crate::com::not_implemented) }
    };
}
