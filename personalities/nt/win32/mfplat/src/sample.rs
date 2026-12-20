//! `IMFSample` (`mfobjects.h`), inheriting `IMFAttributes` and holding ordered `IMFMediaBuffer`s.

use crate::attrs::{
    AttrHeader, AttrStore, AttributesVtbl, IID_IMF_ATTRIBUTES, IID_IUNKNOWN, SpinLock, attr_add_ref, attr_compare,
    attr_compare_item, attr_copy_all_items, attr_delete_all_items, attr_delete_item, attr_get_allocated_blob,
    attr_get_allocated_string, attr_get_blob, attr_get_blob_size, attr_get_count, attr_get_double, attr_get_guid,
    attr_get_item, attr_get_item_by_index, attr_get_item_type, attr_get_string, attr_get_string_length,
    attr_get_uint32, attr_get_uint64, attr_get_unknown, attr_lock_store, attr_set_blob, attr_set_double, attr_set_guid,
    attr_set_item, attr_set_string, attr_set_uint32, attr_set_uint64, attr_set_unknown, attr_unlock_store, header,
};
use crate::buffer::{MFCreateMemoryBuffer, MediaBufferVtbl};
use crate::{
    MF_E_BUFFERTOOSMALL, MF_E_NO_SAMPLE_DURATION, MF_E_NO_SAMPLE_TIMESTAMP, MF_E_NOT_INITIALIZED, add_ref_unknown,
    ensure_started, release_unknown,
};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicU32, Ordering};
use poly_com::guid::Guid;
use poly_com::hresult::{E_INVALIDARG, E_NOINTERFACE, E_POINTER, E_UNEXPECTED, Hresult, S_OK};

/// `IID_IMFSample` (`mfobjects.h`): `{C40A00F2-B93A-4D80-AE8C-5A1C634F58E4}`.
pub const IID_IMF_SAMPLE: Guid =
    Guid { data1: 0xC40A_00F2, data2: 0xB93A, data3: 0x4D80, data4: [0xAE, 0x8C, 0x5A, 0x1C, 0x63, 0x4F, 0x58, 0xE4] };

/// `IMFSample` vtable (47 slots: 33 `IMFAttributes` + 14 `IMFSample`).
#[repr(C)]
struct SampleVtbl {
    base: AttributesVtbl,
    get_sample_flags: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hresult,
    set_sample_flags: unsafe extern "system" fn(*mut c_void, u32) -> Hresult,
    get_sample_time: unsafe extern "system" fn(*mut c_void, *mut i64) -> Hresult,
    set_sample_time: unsafe extern "system" fn(*mut c_void, i64) -> Hresult,
    get_sample_duration: unsafe extern "system" fn(*mut c_void, *mut i64) -> Hresult,
    set_sample_duration: unsafe extern "system" fn(*mut c_void, i64) -> Hresult,
    get_buffer_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hresult,
    get_buffer_by_index: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> Hresult,
    convert_to_contiguous_buffer: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hresult,
    add_buffer: unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hresult,
    remove_buffer_by_index: unsafe extern "system" fn(*mut c_void, u32) -> Hresult,
    remove_all_buffers: unsafe extern "system" fn(*mut c_void) -> Hresult,
    get_total_length: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hresult,
    copy_to_buffer: unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hresult,
}

// SAFETY: immutable table of function pointers.
unsafe impl Sync for SampleVtbl {}

struct SampleState {
    flags: u32,
    time: Option<i64>,
    duration: Option<i64>,
    buffers: Vec<*mut c_void>,
}

// SAFETY: accessed only under `SpinLock`.
unsafe impl Send for SampleState {}

impl Drop for SampleState {
    fn drop(&mut self) {
        for p in self.buffers.drain(..) {
            if !p.is_null() {
                // SAFETY: sample holds one COM reference per stored buffer.
                unsafe { release_unknown(p) };
            }
        }
    }
}

#[repr(C)]
struct SampleObject {
    hdr: AttrHeader,
    state: SpinLock<SampleState>,
}

static SAMPLE_VTBL: SampleVtbl = SampleVtbl {
    base: AttributesVtbl {
        qi: smp_qi,
        add_ref: attr_add_ref,
        release: smp_release,
        get_item: attr_get_item,
        get_item_type: attr_get_item_type,
        compare_item: attr_compare_item,
        compare: attr_compare,
        get_uint32: attr_get_uint32,
        get_uint64: attr_get_uint64,
        get_double: attr_get_double,
        get_guid: attr_get_guid,
        get_string_length: attr_get_string_length,
        get_string: attr_get_string,
        get_allocated_string: attr_get_allocated_string,
        get_blob_size: attr_get_blob_size,
        get_blob: attr_get_blob,
        get_allocated_blob: attr_get_allocated_blob,
        get_unknown: attr_get_unknown,
        set_item: attr_set_item,
        delete_item: attr_delete_item,
        delete_all_items: attr_delete_all_items,
        set_uint32: attr_set_uint32,
        set_uint64: attr_set_uint64,
        set_double: attr_set_double,
        set_guid: attr_set_guid,
        set_string: attr_set_string,
        set_blob: attr_set_blob,
        set_unknown: attr_set_unknown,
        lock_store: attr_lock_store,
        unlock_store: attr_unlock_store,
        get_count: attr_get_count,
        get_item_by_index: attr_get_item_by_index,
        copy_all_items: attr_copy_all_items,
    },
    get_sample_flags: smp_get_flags,
    set_sample_flags: smp_set_flags,
    get_sample_time: smp_get_time,
    set_sample_time: smp_set_time,
    get_sample_duration: smp_get_duration,
    set_sample_duration: smp_set_duration,
    get_buffer_count: smp_get_buffer_count,
    get_buffer_by_index: smp_get_buffer_by_index,
    convert_to_contiguous_buffer: smp_convert_to_contiguous,
    add_buffer: smp_add_buffer,
    remove_buffer_by_index: smp_remove_buffer_by_index,
    remove_all_buffers: smp_remove_all_buffers,
    get_total_length: smp_get_total_length,
    copy_to_buffer: smp_copy_to_buffer,
};

unsafe fn sample<'a>(this: *mut c_void) -> &'a SampleObject {
    // SAFETY: caller guarantees `this` is a live `SampleObject`.
    unsafe { &*this.cast::<SampleObject>() }
}

unsafe extern "system" fn smp_qi(this: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's out parameter and IID; `this` is a live `SampleObject`.
    unsafe {
        *out = core::ptr::null_mut();
        if iid.is_null() {
            return E_POINTER;
        }
        let g = *iid;
        if g == IID_IUNKNOWN || g == IID_IMF_ATTRIBUTES || g == IID_IMF_SAMPLE {
            header(this).refs.fetch_add(1, Ordering::AcqRel);
            *out = this;
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn smp_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `SampleObject` created by `Box::into_raw`.
    let n = unsafe { header(this).refs.fetch_sub(1, Ordering::AcqRel) } - 1;
    if n == 0 {
        // SAFETY: last reference released.
        drop(unsafe { Box::from_raw(this.cast::<SampleObject>()) });
    }
    n
}

unsafe extern "system" fn smp_get_flags(this: *mut c_void, out: *mut u32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `SampleObject`.
    let f = unsafe { sample(this) }.state.with(|s| s.flags);
    // SAFETY: caller's validated output pointer.
    unsafe { *out = f };
    S_OK
}

unsafe extern "system" fn smp_set_flags(this: *mut c_void, flags: u32) -> Hresult {
    // SAFETY: `this` is a live `SampleObject`.
    unsafe { sample(this) }.state.with(|s| s.flags = flags);
    S_OK
}

unsafe extern "system" fn smp_get_time(this: *mut c_void, out: *mut i64) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `SampleObject`.
    match unsafe { sample(this) }.state.with(|s| s.time) {
        Some(t) => {
            // SAFETY: caller's validated output pointer.
            unsafe { *out = t };
            S_OK
        }
        None => MF_E_NO_SAMPLE_TIMESTAMP,
    }
}

unsafe extern "system" fn smp_set_time(this: *mut c_void, time: i64) -> Hresult {
    // SAFETY: `this` is a live `SampleObject`.
    unsafe { sample(this) }.state.with(|s| s.time = Some(time));
    S_OK
}

unsafe extern "system" fn smp_get_duration(this: *mut c_void, out: *mut i64) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `SampleObject`.
    match unsafe { sample(this) }.state.with(|s| s.duration) {
        Some(d) => {
            // SAFETY: caller's validated output pointer.
            unsafe { *out = d };
            S_OK
        }
        None => MF_E_NO_SAMPLE_DURATION,
    }
}

unsafe extern "system" fn smp_set_duration(this: *mut c_void, duration: i64) -> Hresult {
    // SAFETY: `this` is a live `SampleObject`.
    unsafe { sample(this) }.state.with(|s| s.duration = Some(duration));
    S_OK
}

unsafe extern "system" fn smp_get_buffer_count(this: *mut c_void, out: *mut u32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `SampleObject`.
    let n = unsafe { sample(this) }.state.with(|s| s.buffers.len() as u32);
    // SAFETY: caller's validated output pointer.
    unsafe { *out = n };
    S_OK
}

unsafe extern "system" fn smp_get_buffer_by_index(this: *mut c_void, index: u32, out: *mut *mut c_void) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's validated output pointer.
    unsafe { *out = core::ptr::null_mut() };
    // SAFETY: `this` is a live `SampleObject`.
    let buf = unsafe { sample(this) }.state.with(|s| {
        let p = *s.buffers.get(index as usize)?;
        if !p.is_null() {
            // SAFETY: give caller its own COM reference.
            unsafe { add_ref_unknown(p) };
        }
        Some(p)
    });
    match buf {
        Some(p) => {
            // SAFETY: caller's validated output pointer.
            unsafe { *out = p };
            S_OK
        }
        None => E_INVALIDARG,
    }
}

unsafe extern "system" fn smp_add_buffer(this: *mut c_void, buf: *mut c_void) -> Hresult {
    if buf.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: take sample's reference on caller's `IMFMediaBuffer*`.
    unsafe { add_ref_unknown(buf) };
    // SAFETY: `this` is a live `SampleObject`.
    unsafe { sample(this) }.state.with(|s| s.buffers.push(buf));
    S_OK
}

unsafe extern "system" fn smp_remove_buffer_by_index(this: *mut c_void, index: u32) -> Hresult {
    // SAFETY: `this` is a live `SampleObject`.
    let removed = unsafe { sample(this) }.state.with(|s| {
        let i = index as usize;
        if i < s.buffers.len() { Some(s.buffers.remove(i)) } else { None }
    });
    match removed {
        Some(p) => {
            // SAFETY: release the reference removed from `buffers`.
            unsafe { release_unknown(p) };
            S_OK
        }
        None => E_INVALIDARG,
    }
}

unsafe extern "system" fn smp_remove_all_buffers(this: *mut c_void) -> Hresult {
    // SAFETY: `this` is a live `SampleObject`.
    let gone = unsafe { sample(this) }.state.with(|s| core::mem::take(&mut s.buffers));
    for p in gone {
        // SAFETY: release each reference removed from `buffers`.
        unsafe { release_unknown(p) };
    }
    S_OK
}

unsafe fn buffer_len(buf: *mut c_void) -> Result<u32, Hresult> {
    let mut len = 0u32;
    // SAFETY: `buf` is a live `IMFMediaBuffer*`.
    let hr = unsafe {
        let vtbl = *(buf as *const *const MediaBufferVtbl);
        ((*vtbl).get_current_length)(buf, &mut len)
    };
    if hr < 0 { Err(hr) } else { Ok(len) }
}

unsafe fn snapshot_buffers(this: *mut c_void) -> Vec<*mut c_void> {
    // SAFETY: `this` is a live `SampleObject`; each returned pointer is `AddRef`'d.
    unsafe { sample(this) }.state.with(|s| {
        for &p in &s.buffers {
            // SAFETY: sample holds a live reference on `p`.
            unsafe { add_ref_unknown(p) };
        }
        s.buffers.clone()
    })
}

unsafe fn release_all(bufs: Vec<*mut c_void>) {
    for p in bufs {
        // SAFETY: release the reference taken by `snapshot_buffers`.
        unsafe { release_unknown(p) };
    }
}

unsafe extern "system" fn smp_get_total_length(this: *mut c_void, out: *mut u32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's validated output pointer.
    unsafe { *out = 0 };
    // SAFETY: `this` is a live `SampleObject`.
    let bufs = unsafe { snapshot_buffers(this) };
    let mut total = 0u32;
    let mut res = S_OK;
    for &p in &bufs {
        // SAFETY: `p` is a live `AddRef`'d `IMFMediaBuffer*`.
        match unsafe { buffer_len(p) } {
            Ok(n) => total = total.saturating_add(n),
            Err(hr) => {
                res = hr;
                break;
            }
        }
    }
    // SAFETY: release snapshot references.
    unsafe { release_all(bufs) };
    if res == S_OK {
        // SAFETY: caller's validated output pointer.
        unsafe { *out = total };
    }
    res
}

unsafe extern "system" fn smp_copy_to_buffer(this: *mut c_void, dst: *mut c_void) -> Hresult {
    if dst.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `this` is a live `SampleObject`.
    let bufs = unsafe { snapshot_buffers(this) };
    let mut total = 0usize;
    for &p in &bufs {
        // SAFETY: `p` is a live `AddRef`'d `IMFMediaBuffer*`.
        match unsafe { buffer_len(p) } {
            Ok(n) => total = total.saturating_add(n as usize),
            Err(hr) => {
                // SAFETY: release snapshot references.
                unsafe { release_all(bufs) };
                return hr;
            }
        }
    }
    let mut dst_ptr: *mut u8 = core::ptr::null_mut();
    let mut dst_max = 0u32;
    let mut dst_cur = 0u32;
    // SAFETY: `dst` is caller's `IMFMediaBuffer*`.
    let hr = unsafe {
        let vtbl = *(dst as *const *const MediaBufferVtbl);
        ((*vtbl).lock)(dst, &mut dst_ptr, &mut dst_max, &mut dst_cur)
    };
    if hr < 0 {
        // SAFETY: release snapshot references.
        unsafe { release_all(bufs) };
        return hr;
    }
    if (dst_max as usize) < total {
        // SAFETY: unlock `dst` and release snapshot references.
        unsafe {
            let vtbl = *(dst as *const *const MediaBufferVtbl);
            ((*vtbl).unlock)(dst);
            release_all(bufs);
        }
        return MF_E_BUFFERTOOSMALL;
    }
    let mut offset = 0usize;
    let mut copy_hr = S_OK;
    for &p in &bufs {
        let mut src_ptr: *mut u8 = core::ptr::null_mut();
        let mut src_max = 0u32;
        let mut src_cur = 0u32;
        // SAFETY: `p` is a live `IMFMediaBuffer*`.
        let lhr = unsafe {
            let vtbl = *(p as *const *const MediaBufferVtbl);
            ((*vtbl).lock)(p, &mut src_ptr, &mut src_max, &mut src_cur)
        };
        if lhr < 0 {
            copy_hr = lhr;
            break;
        }
        if src_cur > 0 && !src_ptr.is_null() && !dst_ptr.is_null() {
            // SAFETY: `offset + src_cur <= total <= dst_max`; source and dest are locked buffers.
            unsafe { core::ptr::copy_nonoverlapping(src_ptr, dst_ptr.add(offset), src_cur as usize) };
        }
        offset += src_cur as usize;
        // SAFETY: unlock `p`.
        unsafe {
            let vtbl = *(p as *const *const MediaBufferVtbl);
            ((*vtbl).unlock)(p);
        }
    }
    // SAFETY: unlock `dst`, update current length on success, and release snapshot references.
    unsafe {
        let vtbl = *(dst as *const *const MediaBufferVtbl);
        ((*vtbl).unlock)(dst);
        if copy_hr == S_OK {
            copy_hr = ((*vtbl).set_current_length)(dst, offset as u32);
        }
        release_all(bufs);
    }
    copy_hr
}

unsafe extern "system" fn smp_convert_to_contiguous(this: *mut c_void, out: *mut *mut c_void) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's validated output pointer.
    unsafe { *out = core::ptr::null_mut() };
    // SAFETY: `this` is a live `SampleObject`.
    let bufs = unsafe { snapshot_buffers(this) };
    if bufs.is_empty() {
        return E_UNEXPECTED;
    }
    if bufs.len() == 1 {
        // SAFETY: transfer the single `AddRef`'d reference to caller.
        unsafe { *out = bufs[0] };
        return S_OK;
    }
    let mut total = 0u32;
    for &p in &bufs {
        // SAFETY: `p` is a live `AddRef`'d `IMFMediaBuffer*`.
        match unsafe { buffer_len(p) } {
            Ok(n) => total = total.saturating_add(n),
            Err(hr) => {
                // SAFETY: release snapshot references.
                unsafe { release_all(bufs) };
                return hr;
            }
        }
    }
    // SAFETY: release snapshot references before allocating the combined buffer.
    unsafe { release_all(bufs) };
    let mut combined: *mut c_void = core::ptr::null_mut();
    // SAFETY: allocate a contiguous memory buffer of `total` bytes.
    let hr = unsafe { MFCreateMemoryBuffer(total, &mut combined) };
    if hr < 0 {
        return hr;
    }
    // SAFETY: copy all buffers into `combined`.
    let chr = unsafe { smp_copy_to_buffer(this, combined) };
    if chr < 0 {
        // SAFETY: release `combined` on copy failure.
        unsafe { release_unknown(combined) };
        return chr;
    }
    // SAFETY: caller receives our reference to `combined`.
    unsafe { *out = combined };
    S_OK
}

/// `MFCreateSample(ppIMFSample)` (`mfapi.h`).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn MFCreateSample(out: *mut *mut c_void) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's validated output pointer.
    unsafe { *out = core::ptr::null_mut() };
    if !ensure_started() {
        return MF_E_NOT_INITIALIZED;
    }
    let obj = Box::into_raw(Box::new(SampleObject {
        hdr: AttrHeader {
            vtbl: (&raw const SAMPLE_VTBL).cast(),
            refs: AtomicU32::new(1),
            store: SpinLock::new(AttrStore::new(4)),
        },
        state: SpinLock::new(SampleState { flags: 0, time: None, duration: None, buffers: Vec::new() }),
    }));
    // SAFETY: caller's validated output pointer receives our new ref.
    unsafe { *out = obj.cast() };
    S_OK
}
