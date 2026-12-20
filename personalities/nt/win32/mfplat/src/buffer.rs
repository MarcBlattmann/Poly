//! `IMFMediaBuffer` (`mfobjects.h`): `MFCreateMemoryBuffer` and `MFCreateAlignedMemoryBuffer`.

use crate::attrs::{IID_IUNKNOWN, SpinLock};
use crate::{MF_E_NOT_INITIALIZED, ensure_started};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicU32, Ordering};
use poly_com::guid::Guid;
use poly_com::hresult::{E_INVALIDARG, E_NOINTERFACE, E_POINTER, Hresult, S_OK};

/// `IID_IMFMediaBuffer` (`mfobjects.h`): `{045FA593-8799-42B8-BC8D-8968C6453507}`.
pub const IID_IMF_MEDIA_BUFFER: Guid =
    Guid { data1: 0x045F_A593, data2: 0x8799, data3: 0x42B8, data4: [0xBC, 0x8D, 0x89, 0x68, 0xC6, 0x45, 0x35, 0x07] };

#[repr(C)]
pub struct MediaBufferVtbl {
    pub qi: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hresult,
    pub add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    pub release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub lock: unsafe extern "system" fn(*mut c_void, *mut *mut u8, *mut u32, *mut u32) -> Hresult,
    pub unlock: unsafe extern "system" fn(*mut c_void) -> Hresult,
    pub get_current_length: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hresult,
    pub set_current_length: unsafe extern "system" fn(*mut c_void, u32) -> Hresult,
    pub get_max_length: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hresult,
}

// SAFETY: immutable table of function pointers.
unsafe impl Sync for MediaBufferVtbl {}

struct BufferState {
    data: Vec<u8>,
    base_offset: usize,
    max_len: usize,
    cur_len: usize,
    locks: u32,
}

#[repr(C)]
struct MediaBufferObject {
    vtbl: *const MediaBufferVtbl,
    refs: AtomicU32,
    state: SpinLock<BufferState>,
}

static MEDIA_BUFFER_VTBL: MediaBufferVtbl = MediaBufferVtbl {
    qi: buf_qi,
    add_ref: buf_add_ref,
    release: buf_release,
    lock: buf_lock,
    unlock: buf_unlock,
    get_current_length: buf_get_current_length,
    set_current_length: buf_set_current_length,
    get_max_length: buf_get_max_length,
};

unsafe extern "system" fn buf_qi(this: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's out parameter and IID; `this` is a live `MediaBufferObject`.
    unsafe {
        *out = core::ptr::null_mut();
        if iid.is_null() {
            return E_POINTER;
        }
        let g = *iid;
        if g == IID_IUNKNOWN || g == IID_IMF_MEDIA_BUFFER {
            (*this.cast::<MediaBufferObject>()).refs.fetch_add(1, Ordering::AcqRel);
            *out = this;
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn buf_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `MediaBufferObject`.
    unsafe { (*this.cast::<MediaBufferObject>()).refs.fetch_add(1, Ordering::AcqRel) + 1 }
}

unsafe extern "system" fn buf_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `MediaBufferObject` created by `Box::into_raw`.
    let n = unsafe { (*this.cast::<MediaBufferObject>()).refs.fetch_sub(1, Ordering::AcqRel) } - 1;
    if n == 0 {
        // SAFETY: last reference released.
        drop(unsafe { Box::from_raw(this.cast::<MediaBufferObject>()) });
    }
    n
}

unsafe extern "system" fn buf_lock(
    this: *mut c_void,
    ptr_out: *mut *mut u8,
    max_out: *mut u32,
    cur_out: *mut u32,
) -> Hresult {
    if ptr_out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `MediaBufferObject`.
    let obj = unsafe { &*this.cast::<MediaBufferObject>() };
    let (ptr, max_len, cur_len) = obj.state.with(|st| {
        st.locks = st.locks.saturating_add(1);
        // SAFETY: `st.base_offset <= st.data.len()`, buffer is never reallocated after construction.
        let p = unsafe { st.data.as_mut_ptr().add(st.base_offset) };
        (p, st.max_len as u32, st.cur_len as u32)
    });
    // SAFETY: caller's validated output pointers.
    unsafe {
        *ptr_out = ptr;
        if !max_out.is_null() {
            *max_out = max_len;
        }
        if !cur_out.is_null() {
            *cur_out = cur_len;
        }
    }
    S_OK
}

unsafe extern "system" fn buf_unlock(this: *mut c_void) -> Hresult {
    // SAFETY: `this` is a live `MediaBufferObject`.
    let obj = unsafe { &*this.cast::<MediaBufferObject>() };
    obj.state.with(|st| {
        st.locks = st.locks.saturating_sub(1);
    });
    S_OK
}

unsafe extern "system" fn buf_get_current_length(this: *mut c_void, out: *mut u32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `MediaBufferObject`.
    let obj = unsafe { &*this.cast::<MediaBufferObject>() };
    let n = obj.state.with(|st| st.cur_len as u32);
    // SAFETY: caller's validated output pointer.
    unsafe { *out = n };
    S_OK
}

unsafe extern "system" fn buf_set_current_length(this: *mut c_void, len: u32) -> Hresult {
    // SAFETY: `this` is a live `MediaBufferObject`.
    let obj = unsafe { &*this.cast::<MediaBufferObject>() };
    let ok = obj.state.with(|st| {
        if len as usize > st.max_len {
            false
        } else {
            st.cur_len = len as usize;
            true
        }
    });
    if ok { S_OK } else { E_INVALIDARG }
}

unsafe extern "system" fn buf_get_max_length(this: *mut c_void, out: *mut u32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `MediaBufferObject`.
    let obj = unsafe { &*this.cast::<MediaBufferObject>() };
    let n = obj.state.with(|st| st.max_len as u32);
    // SAFETY: caller's validated output pointer.
    unsafe { *out = n };
    S_OK
}

fn create_buffer(max_length: u32, alignment: usize) -> *mut c_void {
    let max_len = max_length as usize;
    let align = alignment.max(1);
    let total = max_len.saturating_add(align - 1);
    let data = vec![0u8; total.max(1)];
    let addr = data.as_ptr() as usize;
    let rem = addr % align;
    let base_offset = if rem == 0 { 0 } else { align - rem };
    Box::into_raw(Box::new(MediaBufferObject {
        vtbl: &MEDIA_BUFFER_VTBL,
        refs: AtomicU32::new(1),
        state: SpinLock::new(BufferState { data, base_offset, max_len, cur_len: 0, locks: 0 }),
    }))
    .cast()
}

/// `MFCreateMemoryBuffer(cbMaxLength, ppBuffer)` (`mfapi.h`).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn MFCreateMemoryBuffer(max_length: u32, out: *mut *mut c_void) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's validated output pointer.
    unsafe { *out = core::ptr::null_mut() };
    if !ensure_started() {
        return MF_E_NOT_INITIALIZED;
    }
    // SAFETY: caller's validated output pointer receives our new ref.
    unsafe { *out = create_buffer(max_length, 16) };
    S_OK
}

/// `MFCreateAlignedMemoryBuffer(cbMaxLength, cbAlignmentThreshold, ppBuffer)` (`mfapi.h`).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn MFCreateAlignedMemoryBuffer(
    max_length: u32,
    alignment_threshold: u32,
    out: *mut *mut c_void,
) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's validated output pointer.
    unsafe { *out = core::ptr::null_mut() };
    if !ensure_started() {
        return MF_E_NOT_INITIALIZED;
    }
    // Windows treats alignment thresholds as `MF_n_BYTE_ALIGNMENT` (`2^k - 1`) or raw power-of-two.
    let align = if alignment_threshold == 0 {
        1
    } else if alignment_threshold.is_power_of_two() {
        alignment_threshold as usize
    } else {
        alignment_threshold.saturating_add(1).next_power_of_two() as usize
    };
    // SAFETY: caller's validated output pointer receives our new ref.
    unsafe { *out = create_buffer(max_length, align.min(4096)) };
    S_OK
}
