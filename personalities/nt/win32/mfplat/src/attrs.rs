//! `IMFAttributes` (`mfobjects.h`) and its reusable backing store shared by `IMFMediaType` and
//! `IMFSample`.

use crate::{
    CoTaskMemAlloc, CoTaskMemFree, MF_E_ATTRIBUTENOTFOUND, MF_E_INVALIDTYPE, MF_E_NOT_INITIALIZED, add_ref_unknown,
    ensure_started, release_unknown,
};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use poly_com::guid::Guid;
use poly_com::hresult::{E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_OUTOFMEMORY, E_POINTER, Hresult, S_OK};

/// `IID_IUnknown` (`unknwn.h`).
pub const IID_IUNKNOWN: Guid = Guid { data1: 0, data2: 0, data3: 0, data4: [0xC0, 0, 0, 0, 0, 0, 0, 0x46] };

/// `IID_IMFAttributes` (`mfobjects.h`): `{2CD2D921-C447-44A7-A13C-4ADABFC247E3}`.
pub const IID_IMF_ATTRIBUTES: Guid =
    Guid { data1: 0x2CD2_D921, data2: 0xC447, data3: 0x44A7, data4: [0xA1, 0x3C, 0x4A, 0xDA, 0xBF, 0xC2, 0x47, 0xE3] };

/// `PROPVARIANT` type constants used by `IMFAttributes` (`wtypes.h` / `mfobjects.h`).
pub const MF_ATTRIBUTE_UINT32: u32 = 19; // VT_UI4
pub const MF_ATTRIBUTE_UINT64: u32 = 21; // VT_UI8
pub const MF_ATTRIBUTE_DOUBLE: u32 = 5; // VT_R8
pub const MF_ATTRIBUTE_GUID: u32 = 72; // VT_CLSID
pub const MF_ATTRIBUTE_STRING: u32 = 31; // VT_LPWSTR
pub const MF_ATTRIBUTE_BLOB: u32 = 0x1011; // VT_VECTOR | VT_UI1
pub const MF_ATTRIBUTE_IUNKNOWN: u32 = 13; // VT_UNKNOWN

/// `MF_ATTRIBUTES_MATCH_TYPE` (`mfobjects.h`).
const MF_ATTRIBUTES_MATCH_OUR_ITEMS: u32 = 0;
const MF_ATTRIBUTES_MATCH_THEIR_ITEMS: u32 = 1;
const MF_ATTRIBUTES_MATCH_ALL_ITEMS: u32 = 2;
const MF_ATTRIBUTES_MATCH_INTERSECTION: u32 = 3;
const MF_ATTRIBUTES_MATCH_SMALLER: u32 = 4;

/// `PROPVARIANT` size and vector-pointer offset (`propidl.h`).
const PV_SIZE: usize = if cfg!(target_arch = "x86") { 16 } else { 24 };
const PV_BLOB_PTR_OFF: usize = if cfg!(target_arch = "x86") { 12 } else { 16 };

/// A spin lock (no `std`).
pub struct SpinLock<T> {
    flag: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: `flag` serialises all accesses to `value`.
unsafe impl<T> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    pub const fn new(value: T) -> Self {
        Self { flag: AtomicBool::new(false), value: UnsafeCell::new(value) }
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        while self.flag.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            core::hint::spin_loop();
        }
        // SAFETY: exclusive access while `flag` is held.
        let r = f(unsafe { &mut *self.value.get() });
        self.flag.store(false, Ordering::Release);
        r
    }
}

/// An attribute value stored in `AttrStore`.
pub enum AttrValue {
    U32(u32),
    U64(u64),
    F64(f64),
    Guid(Guid),
    /// UTF-16 code units *without* the trailing NUL terminator.
    String(Vec<u16>),
    Blob(Vec<u8>),
    /// Holds one `IUnknown` reference if non-null.
    Unknown(*mut c_void),
}

// SAFETY: COM pointers stored in `IMFAttributes` are transferred under the store lock.
unsafe impl Send for AttrValue {}

impl Clone for AttrValue {
    fn clone(&self) -> Self {
        match self {
            AttrValue::U32(v) => AttrValue::U32(*v),
            AttrValue::U64(v) => AttrValue::U64(*v),
            AttrValue::F64(v) => AttrValue::F64(*v),
            AttrValue::Guid(g) => AttrValue::Guid(*g),
            AttrValue::String(s) => AttrValue::String(s.clone()),
            AttrValue::Blob(b) => AttrValue::Blob(b.clone()),
            AttrValue::Unknown(p) => {
                if !p.is_null() {
                    // SAFETY: store holds a live COM reference.
                    unsafe { add_ref_unknown(*p) };
                }
                AttrValue::Unknown(*p)
            }
        }
    }
}

impl Drop for AttrValue {
    fn drop(&mut self) {
        if let AttrValue::Unknown(p) = self
            && !p.is_null()
        {
            let ptr = *p;
            *p = core::ptr::null_mut();
            // SAFETY: release the reference owned by this entry.
            unsafe { release_unknown(ptr) };
        }
    }
}

impl AttrValue {
    pub fn attr_type(&self) -> u32 {
        match self {
            AttrValue::U32(_) => MF_ATTRIBUTE_UINT32,
            AttrValue::U64(_) => MF_ATTRIBUTE_UINT64,
            AttrValue::F64(_) => MF_ATTRIBUTE_DOUBLE,
            AttrValue::Guid(_) => MF_ATTRIBUTE_GUID,
            AttrValue::String(_) => MF_ATTRIBUTE_STRING,
            AttrValue::Blob(_) => MF_ATTRIBUTE_BLOB,
            AttrValue::Unknown(_) => MF_ATTRIBUTE_IUNKNOWN,
        }
    }

    pub fn equals(&self, other: &AttrValue) -> bool {
        match (self, other) {
            (AttrValue::U32(a), AttrValue::U32(b)) => a == b,
            (AttrValue::U64(a), AttrValue::U64(b)) => a == b,
            (AttrValue::F64(a), AttrValue::F64(b)) => a.to_bits() == b.to_bits(),
            (AttrValue::Guid(a), AttrValue::Guid(b)) => a == b,
            (AttrValue::String(a), AttrValue::String(b)) => a == b,
            (AttrValue::Blob(a), AttrValue::Blob(b)) => a == b,
            (AttrValue::Unknown(a), AttrValue::Unknown(b)) => a == b,
            _ => false,
        }
    }

    /// Decode a `PROPVARIANT` pointer into an `AttrValue`.
    ///
    /// # Safety
    /// `pv` must point to a valid readable `PROPVARIANT`.
    pub unsafe fn from_propvariant(pv: *const u8) -> Result<Self, Hresult> {
        // SAFETY: caller guarantees `pv` is a valid readable `PROPVARIANT`.
        unsafe {
            let vt = pv.cast::<u16>().read_unaligned() as u32;
            match vt {
                MF_ATTRIBUTE_UINT32 => Ok(AttrValue::U32(pv.add(8).cast::<u32>().read_unaligned())),
                MF_ATTRIBUTE_UINT64 => Ok(AttrValue::U64(pv.add(8).cast::<u64>().read_unaligned())),
                MF_ATTRIBUTE_DOUBLE => Ok(AttrValue::F64(f64::from_bits(pv.add(8).cast::<u64>().read_unaligned()))),
                MF_ATTRIBUTE_GUID => {
                    let p = pv.add(8).cast::<*const Guid>().read_unaligned();
                    if p.is_null() {
                        return Err(E_INVALIDARG);
                    }
                    Ok(AttrValue::Guid(p.read_unaligned()))
                }
                MF_ATTRIBUTE_STRING => {
                    let p = pv.add(8).cast::<*const u16>().read_unaligned();
                    if p.is_null() {
                        return Err(E_INVALIDARG);
                    }
                    Ok(AttrValue::String(read_wide(p)))
                }
                MF_ATTRIBUTE_BLOB => {
                    let len = pv.add(8).cast::<u32>().read_unaligned() as usize;
                    let p = pv.add(PV_BLOB_PTR_OFF).cast::<*const u8>().read_unaligned();
                    if len > 0 && p.is_null() {
                        return Err(E_INVALIDARG);
                    }
                    let mut v = Vec::with_capacity(len);
                    if len > 0 {
                        v.extend_from_slice(core::slice::from_raw_parts(p, len));
                    }
                    Ok(AttrValue::Blob(v))
                }
                MF_ATTRIBUTE_IUNKNOWN => {
                    let p = pv.add(8).cast::<*mut c_void>().read_unaligned();
                    if !p.is_null() {
                        add_ref_unknown(p);
                    }
                    Ok(AttrValue::Unknown(p))
                }
                _ => Err(MF_E_INVALIDTYPE),
            }
        }
    }

    /// Write a deep copy of this value into `dst` (a caller-owned `PROPVARIANT`).
    ///
    /// # Safety
    /// `dst` must be writable for `PV_SIZE` bytes.
    pub unsafe fn write_to_propvariant(&self, dst: *mut u8) -> Hresult {
        // SAFETY: zero-initialize caller's `PV_SIZE`-byte `PROPVARIANT` and populate matching field.
        unsafe {
            core::ptr::write_bytes(dst, 0, PV_SIZE);
            match self {
                AttrValue::U32(v) => {
                    dst.cast::<u16>().write_unaligned(MF_ATTRIBUTE_UINT32 as u16);
                    dst.add(8).cast::<u32>().write_unaligned(*v);
                }
                AttrValue::U64(v) => {
                    dst.cast::<u16>().write_unaligned(MF_ATTRIBUTE_UINT64 as u16);
                    dst.add(8).cast::<u64>().write_unaligned(*v);
                }
                AttrValue::F64(v) => {
                    dst.cast::<u16>().write_unaligned(MF_ATTRIBUTE_DOUBLE as u16);
                    dst.add(8).cast::<u64>().write_unaligned(v.to_bits());
                }
                AttrValue::Guid(g) => {
                    let p = CoTaskMemAlloc(core::mem::size_of::<Guid>()).cast::<Guid>();
                    if p.is_null() {
                        return E_OUTOFMEMORY;
                    }
                    p.write_unaligned(*g);
                    dst.cast::<u16>().write_unaligned(MF_ATTRIBUTE_GUID as u16);
                    dst.add(8).cast::<*mut Guid>().write_unaligned(p);
                }
                AttrValue::String(s) => {
                    let Some(bytes) = s.len().checked_add(1).and_then(|n| n.checked_mul(2)) else {
                        return E_OUTOFMEMORY;
                    };
                    let p = CoTaskMemAlloc(bytes).cast::<u16>();
                    if p.is_null() {
                        return E_OUTOFMEMORY;
                    }
                    if !s.is_empty() {
                        core::ptr::copy_nonoverlapping(s.as_ptr(), p, s.len());
                    }
                    p.add(s.len()).write(0);
                    dst.cast::<u16>().write_unaligned(MF_ATTRIBUTE_STRING as u16);
                    dst.add(8).cast::<*mut u16>().write_unaligned(p);
                }
                AttrValue::Blob(b) => {
                    let p = if b.is_empty() {
                        core::ptr::null_mut()
                    } else {
                        let mem = CoTaskMemAlloc(b.len()).cast::<u8>();
                        if mem.is_null() {
                            return E_OUTOFMEMORY;
                        }
                        core::ptr::copy_nonoverlapping(b.as_ptr(), mem, b.len());
                        mem
                    };
                    dst.cast::<u16>().write_unaligned(MF_ATTRIBUTE_BLOB as u16);
                    dst.add(8).cast::<u32>().write_unaligned(b.len() as u32);
                    dst.add(PV_BLOB_PTR_OFF).cast::<*mut u8>().write_unaligned(p);
                }
                AttrValue::Unknown(p) => {
                    if !p.is_null() {
                        add_ref_unknown(*p);
                    }
                    dst.cast::<u16>().write_unaligned(MF_ATTRIBUTE_IUNKNOWN as u16);
                    dst.add(8).cast::<*mut c_void>().write_unaligned(*p);
                }
            }
        }
        S_OK
    }
}

/// Read a NUL-terminated UTF-16 string without the trailing NUL.
///
/// # Safety
/// `p` is a readable NUL-terminated UTF-16 string.
pub unsafe fn read_wide(p: *const u16) -> Vec<u16> {
    let mut out = Vec::new();
    let mut i = 0usize;
    // SAFETY: caller's contract.
    unsafe {
        while *p.add(i) != 0 && i < 0x10_0000 {
            out.push(*p.add(i));
            i += 1;
        }
    }
    out
}

/// In-memory key-value attribute store.
#[derive(Default)]
pub struct AttrStore {
    items: Vec<(Guid, AttrValue)>,
}

impl AttrStore {
    pub fn new(capacity: usize) -> Self {
        Self { items: Vec::with_capacity(capacity.min(256)) }
    }

    pub fn get(&self, key: &Guid) -> Option<&AttrValue> {
        self.items.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn set(&mut self, key: Guid, val: AttrValue) -> Option<AttrValue> {
        if let Some((_, slot)) = self.items.iter_mut().find(|(k, _)| *k == key) {
            Some(core::mem::replace(slot, val))
        } else {
            self.items.push((key, val));
            None
        }
    }

    pub fn delete(&mut self, key: &Guid) -> Option<AttrValue> {
        let pos = self.items.iter().position(|(k, _)| k == key)?;
        Some(self.items.remove(pos).1)
    }

    pub fn clear(&mut self) -> Vec<(Guid, AttrValue)> {
        core::mem::take(&mut self.items)
    }

    pub fn count(&self) -> usize {
        self.items.len()
    }

    pub fn at(&self, index: usize) -> Option<(&Guid, &AttrValue)> {
        self.items.get(index).map(|(k, v)| (k, v))
    }

    pub fn snapshot(&self) -> Vec<(Guid, AttrValue)> {
        self.items.iter().map(|(k, v)| (*k, v.clone())).collect()
    }
}

/// Full `IMFAttributes` COM vtable (33 methods, exact `mfobjects.h` slot order).
#[repr(C)]
pub struct AttributesVtbl {
    pub qi: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hresult,
    pub add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    pub release: unsafe extern "system" fn(*mut c_void) -> u32,
    pub get_item: unsafe extern "system" fn(*mut c_void, *const Guid, *mut u8) -> Hresult,
    pub get_item_type: unsafe extern "system" fn(*mut c_void, *const Guid, *mut u32) -> Hresult,
    pub compare_item: unsafe extern "system" fn(*mut c_void, *const Guid, *const u8, *mut i32) -> Hresult,
    pub compare: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *mut i32) -> Hresult,
    pub get_uint32: unsafe extern "system" fn(*mut c_void, *const Guid, *mut u32) -> Hresult,
    pub get_uint64: unsafe extern "system" fn(*mut c_void, *const Guid, *mut u64) -> Hresult,
    pub get_double: unsafe extern "system" fn(*mut c_void, *const Guid, *mut f64) -> Hresult,
    pub get_guid: unsafe extern "system" fn(*mut c_void, *const Guid, *mut Guid) -> Hresult,
    pub get_string_length: unsafe extern "system" fn(*mut c_void, *const Guid, *mut u32) -> Hresult,
    pub get_string: unsafe extern "system" fn(*mut c_void, *const Guid, *mut u16, u32, *mut u32) -> Hresult,
    pub get_allocated_string: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut u16, *mut u32) -> Hresult,
    pub get_blob_size: unsafe extern "system" fn(*mut c_void, *const Guid, *mut u32) -> Hresult,
    pub get_blob: unsafe extern "system" fn(*mut c_void, *const Guid, *mut u8, u32, *mut u32) -> Hresult,
    pub get_allocated_blob: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut u8, *mut u32) -> Hresult,
    pub get_unknown: unsafe extern "system" fn(*mut c_void, *const Guid, *const Guid, *mut *mut c_void) -> Hresult,
    pub set_item: unsafe extern "system" fn(*mut c_void, *const Guid, *const u8) -> Hresult,
    pub delete_item: unsafe extern "system" fn(*mut c_void, *const Guid) -> Hresult,
    pub delete_all_items: unsafe extern "system" fn(*mut c_void) -> Hresult,
    pub set_uint32: unsafe extern "system" fn(*mut c_void, *const Guid, u32) -> Hresult,
    pub set_uint64: unsafe extern "system" fn(*mut c_void, *const Guid, u64) -> Hresult,
    pub set_double: unsafe extern "system" fn(*mut c_void, *const Guid, f64) -> Hresult,
    pub set_guid: unsafe extern "system" fn(*mut c_void, *const Guid, *const Guid) -> Hresult,
    pub set_string: unsafe extern "system" fn(*mut c_void, *const Guid, *const u16) -> Hresult,
    pub set_blob: unsafe extern "system" fn(*mut c_void, *const Guid, *const u8, u32) -> Hresult,
    pub set_unknown: unsafe extern "system" fn(*mut c_void, *const Guid, *mut c_void) -> Hresult,
    pub lock_store: unsafe extern "system" fn(*mut c_void) -> Hresult,
    pub unlock_store: unsafe extern "system" fn(*mut c_void) -> Hresult,
    pub get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hresult,
    pub get_item_by_index: unsafe extern "system" fn(*mut c_void, u32, *mut Guid, *mut u8) -> Hresult,
    pub copy_all_items: unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hresult,
}

// SAFETY: table of immutable function pointers.
unsafe impl Sync for AttributesVtbl {}

/// Shared object header placed at the start of `AttributesObject`, `MediaTypeObject`, and
/// `SampleObject` so the same `IMFAttributes` methods work via direct pointer cast.
#[repr(C)]
pub struct AttrHeader {
    pub vtbl: *const AttributesVtbl,
    pub refs: AtomicU32,
    pub store: SpinLock<AttrStore>,
}

/// Extract `&AttrHeader` from any object starting with `AttrHeader`.
///
/// # Safety
/// `this` must point to a live object whose first field is `AttrHeader`.
pub unsafe fn header<'a>(this: *mut c_void) -> &'a AttrHeader {
    // SAFETY: caller's contract.
    unsafe { &*this.cast::<AttrHeader>() }
}

/// Standalone `IMFAttributes` object.
#[repr(C)]
struct AttributesObject {
    hdr: AttrHeader,
}

static ATTRIBUTES_VTBL: AttributesVtbl = AttributesVtbl {
    qi: attr_qi,
    add_ref: attr_add_ref,
    release: attr_release,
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
};

unsafe extern "system" fn attr_qi(this: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's out parameter and IID; live object.
    unsafe {
        *out = core::ptr::null_mut();
        if iid.is_null() {
            return E_POINTER;
        }
        let g = *iid;
        if g == IID_IUNKNOWN || g == IID_IMF_ATTRIBUTES {
            header(this).refs.fetch_add(1, Ordering::AcqRel);
            *out = this;
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}

pub unsafe extern "system" fn attr_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: live object starting with `AttrHeader`.
    unsafe { header(this).refs.fetch_add(1, Ordering::AcqRel) + 1 }
}

unsafe extern "system" fn attr_release(this: *mut c_void) -> u32 {
    // SAFETY: live `AttributesObject` created by `Box::into_raw`.
    let n = unsafe { header(this).refs.fetch_sub(1, Ordering::AcqRel) } - 1;
    if n == 0 {
        // SAFETY: last reference.
        drop(unsafe { Box::from_raw(this.cast::<AttributesObject>()) });
    }
    n
}

pub unsafe extern "system" fn attr_get_item(this: *mut c_void, key: *const Guid, val: *mut u8) -> Hresult {
    if key.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's GUID and live object.
    let k = unsafe { *key };
    // SAFETY: live object starting with `AttrHeader`.
    let cloned = unsafe { header(this) }.store.with(|s| s.get(&k).cloned());
    let Some(v) = cloned else { return MF_E_ATTRIBUTENOTFOUND };
    if val.is_null() {
        return S_OK;
    }
    // SAFETY: caller's PROPVARIANT.
    unsafe { v.write_to_propvariant(val) }
}

pub unsafe extern "system" fn attr_get_item_type(this: *mut c_void, key: *const Guid, ty: *mut u32) -> Hresult {
    if key.is_null() || ty.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's GUID.
    let k = unsafe { *key };
    // SAFETY: live object starting with `AttrHeader`.
    let got = unsafe { header(this) }.store.with(|s| s.get(&k).map(AttrValue::attr_type));
    match got {
        Some(t) => {
            // SAFETY: caller's out parameter.
            unsafe { *ty = t };
            S_OK
        }
        None => MF_E_ATTRIBUTENOTFOUND,
    }
}

pub unsafe extern "system" fn attr_compare_item(
    this: *mut c_void,
    key: *const Guid,
    val: *const u8,
    result: *mut i32,
) -> Hresult {
    if key.is_null() || val.is_null() || result.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's out parameter.
    unsafe { *result = 0 };
    // SAFETY: caller's GUID and PROPVARIANT.
    let k = unsafe { *key };
    // SAFETY: caller's readable PROPVARIANT.
    let rhs = match unsafe { AttrValue::from_propvariant(val) } {
        Ok(v) => v,
        Err(_) => return S_OK,
    };
    // SAFETY: live object starting with `AttrHeader`.
    let eq = unsafe { header(this) }.store.with(|s| s.get(&k).is_some_and(|lhs| lhs.equals(&rhs)));
    // SAFETY: caller's out parameter.
    unsafe { *result = i32::from(eq) };
    S_OK
}

/// Compare two `IMFAttributes` stores using `MF_ATTRIBUTES_MATCH_TYPE`.
pub unsafe extern "system" fn attr_compare(
    this: *mut c_void,
    theirs: *mut c_void,
    match_type: u32,
    result: *mut i32,
) -> Hresult {
    if theirs.is_null() || result.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's out parameter.
    unsafe { *result = 0 };
    // SAFETY: live object starting with `AttrHeader`.
    let ours = unsafe { header(this) }.store.with(|s| s.snapshot());
    // Call `theirs->GetCount` (slot 30) and `theirs->GetItemByIndex` (slot 31).
    let mut their_count = 0u32;
    // SAFETY: `theirs` is an `IMFAttributes*`.
    let hr = unsafe {
        let vtbl = *(theirs as *const *const AttributesVtbl);
        ((*vtbl).get_count)(theirs, &mut their_count)
    };
    if hr < 0 {
        return hr;
    }
    let mut their_items = Vec::with_capacity(their_count as usize);
    for i in 0..their_count {
        let mut k = Guid::default();
        let mut pv = [0u8; PV_SIZE];
        // SAFETY: `theirs` is an `IMFAttributes*`.
        let hr = unsafe {
            let vtbl = *(theirs as *const *const AttributesVtbl);
            ((*vtbl).get_item_by_index)(theirs, i, &mut k, pv.as_mut_ptr())
        };
        if hr < 0 {
            return hr;
        }
        // SAFETY: `pv` was populated by `theirs->GetItemByIndex`; free its allocations right after.
        let v = unsafe { AttrValue::from_propvariant(pv.as_ptr()) };
        // SAFETY: free any task-allocated buffers or interface refs in `pv`.
        unsafe { free_propvariant(pv.as_mut_ptr()) };
        if let Ok(val) = v {
            their_items.push((k, val));
        }
    }
    let all_in = |a: &[(Guid, AttrValue)], b: &[(Guid, AttrValue)]| {
        a.iter().all(|(k, v)| b.iter().any(|(bk, bv)| bk == k && bv.equals(v)))
    };
    let ok = match match_type {
        MF_ATTRIBUTES_MATCH_OUR_ITEMS => all_in(&ours, &their_items),
        MF_ATTRIBUTES_MATCH_THEIR_ITEMS => all_in(&their_items, &ours),
        MF_ATTRIBUTES_MATCH_ALL_ITEMS => ours.len() == their_items.len() && all_in(&ours, &their_items),
        MF_ATTRIBUTES_MATCH_INTERSECTION => {
            ours.iter().all(|(k, v)| match their_items.iter().find(|(tk, _)| tk == k) {
                Some((_, tv)) => v.equals(tv),
                None => true,
            })
        }
        MF_ATTRIBUTES_MATCH_SMALLER => {
            if ours.len() <= their_items.len() {
                all_in(&ours, &their_items)
            } else {
                all_in(&their_items, &ours)
            }
        }
        _ => return E_INVALIDARG,
    };
    // SAFETY: caller's out parameter.
    unsafe { *result = i32::from(ok) };
    S_OK
}

unsafe fn free_propvariant(pv: *mut u8) {
    // SAFETY: caller's PROPVARIANT containing values allocated by `theirs->GetItemByIndex`.
    unsafe {
        let vt = pv.cast::<u16>().read_unaligned() as u32;
        match vt {
            MF_ATTRIBUTE_GUID | MF_ATTRIBUTE_STRING => {
                CoTaskMemFree(pv.add(8).cast::<*mut c_void>().read_unaligned());
            }
            MF_ATTRIBUTE_BLOB => {
                CoTaskMemFree(pv.add(PV_BLOB_PTR_OFF).cast::<*mut c_void>().read_unaligned());
            }
            MF_ATTRIBUTE_IUNKNOWN => {
                let p = pv.add(8).cast::<*mut c_void>().read_unaligned();
                if !p.is_null() {
                    release_unknown(p);
                }
            }
            _ => {}
        }
        core::ptr::write_bytes(pv, 0, PV_SIZE);
    }
}

pub unsafe extern "system" fn attr_get_uint32(this: *mut c_void, key: *const Guid, out: *mut u32) -> Hresult {
    if key.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key` pointer and live `AttrHeader`.
    let (k, hdr) = unsafe { (*key, header(this)) };
    match hdr.store.with(|s| match s.get(&k) {
        Some(AttrValue::U32(v)) => Ok(*v),
        Some(_) => Err(MF_E_INVALIDTYPE),
        None => Err(MF_E_ATTRIBUTENOTFOUND),
    }) {
        Ok(v) => {
            // SAFETY: caller's validated output pointer.
            unsafe { *out = v };
            S_OK
        }
        Err(hr) => hr,
    }
}

pub unsafe extern "system" fn attr_get_uint64(this: *mut c_void, key: *const Guid, out: *mut u64) -> Hresult {
    if key.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key` pointer and live `AttrHeader`.
    let (k, hdr) = unsafe { (*key, header(this)) };
    match hdr.store.with(|s| match s.get(&k) {
        Some(AttrValue::U64(v)) => Ok(*v),
        Some(_) => Err(MF_E_INVALIDTYPE),
        None => Err(MF_E_ATTRIBUTENOTFOUND),
    }) {
        Ok(v) => {
            // SAFETY: caller's validated output pointer.
            unsafe { *out = v };
            S_OK
        }
        Err(hr) => hr,
    }
}

pub unsafe extern "system" fn attr_get_double(this: *mut c_void, key: *const Guid, out: *mut f64) -> Hresult {
    if key.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key` pointer and live `AttrHeader`.
    let (k, hdr) = unsafe { (*key, header(this)) };
    match hdr.store.with(|s| match s.get(&k) {
        Some(AttrValue::F64(v)) => Ok(*v),
        Some(_) => Err(MF_E_INVALIDTYPE),
        None => Err(MF_E_ATTRIBUTENOTFOUND),
    }) {
        Ok(v) => {
            // SAFETY: caller's validated output pointer.
            unsafe { *out = v };
            S_OK
        }
        Err(hr) => hr,
    }
}

pub unsafe extern "system" fn attr_get_guid(this: *mut c_void, key: *const Guid, out: *mut Guid) -> Hresult {
    if key.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key` pointer and live `AttrHeader`.
    let (k, hdr) = unsafe { (*key, header(this)) };
    match hdr.store.with(|s| match s.get(&k) {
        Some(AttrValue::Guid(v)) => Ok(*v),
        Some(_) => Err(MF_E_INVALIDTYPE),
        None => Err(MF_E_ATTRIBUTENOTFOUND),
    }) {
        Ok(v) => {
            // SAFETY: caller's validated output pointer.
            unsafe { *out = v };
            S_OK
        }
        Err(hr) => hr,
    }
}

pub unsafe extern "system" fn attr_get_string_length(this: *mut c_void, key: *const Guid, out: *mut u32) -> Hresult {
    if key.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key` pointer and live `AttrHeader`.
    let (k, hdr) = unsafe { (*key, header(this)) };
    match hdr.store.with(|s| match s.get(&k) {
        Some(AttrValue::String(v)) => Ok(v.len() as u32),
        Some(_) => Err(MF_E_INVALIDTYPE),
        None => Err(MF_E_ATTRIBUTENOTFOUND),
    }) {
        Ok(n) => {
            // SAFETY: caller's validated output pointer.
            unsafe { *out = n };
            S_OK
        }
        Err(hr) => hr,
    }
}

pub unsafe extern "system" fn attr_get_string(
    this: *mut c_void,
    key: *const Guid,
    buf: *mut u16,
    cap: u32,
    out_len: *mut u32,
) -> Hresult {
    if key.is_null() || buf.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key` pointer and live `AttrHeader`.
    let (k, hdr) = unsafe { (*key, header(this)) };
    let val = hdr.store.with(|s| match s.get(&k) {
        Some(AttrValue::String(v)) => Ok(v.clone()),
        Some(_) => Err(MF_E_INVALIDTYPE),
        None => Err(MF_E_ATTRIBUTENOTFOUND),
    });
    let s = match val {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    if (cap as usize) < s.len() + 1 {
        return crate::MF_E_BUFFERTOOSMALL;
    }
    // SAFETY: caller's buffer has at least `s.len() + 1` UTF-16 code units.
    unsafe {
        if !s.is_empty() {
            core::ptr::copy_nonoverlapping(s.as_ptr(), buf, s.len());
        }
        buf.add(s.len()).write(0);
        if !out_len.is_null() {
            *out_len = s.len() as u32;
        }
    }
    S_OK
}

pub unsafe extern "system" fn attr_get_allocated_string(
    this: *mut c_void,
    key: *const Guid,
    out: *mut *mut u16,
    out_len: *mut u32,
) -> Hresult {
    if key.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated output pointers, `key`, and live `AttrHeader`.
    let (k, hdr) = unsafe {
        *out = core::ptr::null_mut();
        if !out_len.is_null() {
            *out_len = 0;
        }
        (*key, header(this))
    };
    let s = match hdr.store.with(|st| match st.get(&k) {
        Some(AttrValue::String(v)) => Ok(v.clone()),
        Some(_) => Err(MF_E_INVALIDTYPE),
        None => Err(MF_E_ATTRIBUTENOTFOUND),
    }) {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    let Some(bytes) = s.len().checked_add(1).and_then(|n| n.checked_mul(2)) else {
        return E_OUTOFMEMORY;
    };
    // SAFETY: allocate via ole32's task allocator per MSDN contract.
    let p = unsafe { CoTaskMemAlloc(bytes).cast::<u16>() };
    if p.is_null() {
        return E_OUTOFMEMORY;
    }
    // SAFETY: `p` holds `s.len() + 1` UTF-16 units.
    unsafe {
        if !s.is_empty() {
            core::ptr::copy_nonoverlapping(s.as_ptr(), p, s.len());
        }
        p.add(s.len()).write(0);
        *out = p;
        if !out_len.is_null() {
            *out_len = s.len() as u32;
        }
    }
    S_OK
}

pub unsafe extern "system" fn attr_get_blob_size(this: *mut c_void, key: *const Guid, out: *mut u32) -> Hresult {
    if key.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key` pointer and live `AttrHeader`.
    let (k, hdr) = unsafe { (*key, header(this)) };
    match hdr.store.with(|s| match s.get(&k) {
        Some(AttrValue::Blob(b)) => Ok(b.len() as u32),
        Some(_) => Err(MF_E_INVALIDTYPE),
        None => Err(MF_E_ATTRIBUTENOTFOUND),
    }) {
        Ok(n) => {
            // SAFETY: caller's validated output pointer.
            unsafe { *out = n };
            S_OK
        }
        Err(hr) => hr,
    }
}

pub unsafe extern "system" fn attr_get_blob(
    this: *mut c_void,
    key: *const Guid,
    buf: *mut u8,
    cap: u32,
    out_size: *mut u32,
) -> Hresult {
    if key.is_null() || buf.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key` pointer and live `AttrHeader`.
    let (k, hdr) = unsafe { (*key, header(this)) };
    let b = match hdr.store.with(|s| match s.get(&k) {
        Some(AttrValue::Blob(b)) => Ok(b.clone()),
        Some(_) => Err(MF_E_INVALIDTYPE),
        None => Err(MF_E_ATTRIBUTENOTFOUND),
    }) {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    if (cap as usize) < b.len() {
        return crate::MF_E_BUFFERTOOSMALL;
    }
    // SAFETY: caller's buffer holds at least `b.len()` bytes.
    unsafe {
        if !b.is_empty() {
            core::ptr::copy_nonoverlapping(b.as_ptr(), buf, b.len());
        }
        if !out_size.is_null() {
            *out_size = b.len() as u32;
        }
    }
    S_OK
}

pub unsafe extern "system" fn attr_get_allocated_blob(
    this: *mut c_void,
    key: *const Guid,
    out: *mut *mut u8,
    out_size: *mut u32,
) -> Hresult {
    if key.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated output pointers, `key`, and live `AttrHeader`.
    let (k, hdr) = unsafe {
        *out = core::ptr::null_mut();
        if !out_size.is_null() {
            *out_size = 0;
        }
        (*key, header(this))
    };
    let b = match hdr.store.with(|s| match s.get(&k) {
        Some(AttrValue::Blob(b)) => Ok(b.clone()),
        Some(_) => Err(MF_E_INVALIDTYPE),
        None => Err(MF_E_ATTRIBUTENOTFOUND),
    }) {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    // SAFETY: allocate via ole32's task allocator per MSDN contract.
    let p = unsafe { CoTaskMemAlloc(b.len().max(1)).cast::<u8>() };
    if p.is_null() {
        return E_OUTOFMEMORY;
    }
    // SAFETY: `p` holds at least `b.len()` bytes.
    unsafe {
        if !b.is_empty() {
            core::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len());
        }
        *out = p;
        if !out_size.is_null() {
            *out_size = b.len() as u32;
        }
    }
    S_OK
}

pub unsafe extern "system" fn attr_get_unknown(
    this: *mut c_void,
    key: *const Guid,
    riid: *const Guid,
    out: *mut *mut c_void,
) -> Hresult {
    if key.is_null() || riid.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated output pointer, `key`, and live `AttrHeader`.
    let (k, hdr) = unsafe {
        *out = core::ptr::null_mut();
        (*key, header(this))
    };
    let ptr = match hdr.store.with(|s| match s.get(&k) {
        Some(AttrValue::Unknown(p)) => {
            if !p.is_null() {
                // SAFETY: take a temp ref before dropping the lock.
                unsafe { add_ref_unknown(*p) };
            }
            Ok(*p)
        }
        Some(_) => Err(MF_E_INVALIDTYPE),
        None => Err(MF_E_ATTRIBUTENOTFOUND),
    }) {
        Ok(p) => p,
        Err(hr) => return hr,
    };
    if ptr.is_null() {
        return E_NOINTERFACE;
    }
    // SAFETY: call QueryInterface (slot 0), then release our temp ref.
    let hr = unsafe {
        let vtbl =
            *(ptr as *const *const unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hresult);
        (*vtbl)(ptr, riid, out)
    };
    // SAFETY: release temp ref taken above.
    unsafe { release_unknown(ptr) };
    hr
}

pub unsafe extern "system" fn attr_set_item(this: *mut c_void, key: *const Guid, val: *const u8) -> Hresult {
    if key.is_null() || val.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key`, readable `PROPVARIANT`, and live `AttrHeader`.
    let (k, hdr, v) = unsafe { (*key, header(this), AttrValue::from_propvariant(val)) };
    let v = match v {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    let old = hdr.store.with(|s| s.set(k, v));
    drop(old);
    S_OK
}

pub unsafe extern "system" fn attr_delete_item(this: *mut c_void, key: *const Guid) -> Hresult {
    if key.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key` and live `AttrHeader`.
    let (k, hdr) = unsafe { (*key, header(this)) };
    let old = hdr.store.with(|s| s.delete(&k));
    drop(old);
    S_OK
}

pub unsafe extern "system" fn attr_delete_all_items(this: *mut c_void) -> Hresult {
    // SAFETY: live `AttrHeader`.
    let old = unsafe { header(this) }.store.with(AttrStore::clear);
    drop(old);
    S_OK
}

pub unsafe extern "system" fn attr_set_uint32(this: *mut c_void, key: *const Guid, val: u32) -> Hresult {
    if key.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key` and live `AttrHeader`.
    let (k, hdr) = unsafe { (*key, header(this)) };
    let old = hdr.store.with(|s| s.set(k, AttrValue::U32(val)));
    drop(old);
    S_OK
}

pub unsafe extern "system" fn attr_set_uint64(this: *mut c_void, key: *const Guid, val: u64) -> Hresult {
    if key.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key` and live `AttrHeader`.
    let (k, hdr) = unsafe { (*key, header(this)) };
    let old = hdr.store.with(|s| s.set(k, AttrValue::U64(val)));
    drop(old);
    S_OK
}

pub unsafe extern "system" fn attr_set_double(this: *mut c_void, key: *const Guid, val: f64) -> Hresult {
    if key.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key` and live `AttrHeader`.
    let (k, hdr) = unsafe { (*key, header(this)) };
    let old = hdr.store.with(|s| s.set(k, AttrValue::F64(val)));
    drop(old);
    S_OK
}

pub unsafe extern "system" fn attr_set_guid(this: *mut c_void, key: *const Guid, val: *const Guid) -> Hresult {
    if key.is_null() || val.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key`, `val`, and live `AttrHeader`.
    let (k, v, hdr) = unsafe { (*key, *val, header(this)) };
    let old = hdr.store.with(|s| s.set(k, AttrValue::Guid(v)));
    drop(old);
    S_OK
}

pub unsafe extern "system" fn attr_set_string(this: *mut c_void, key: *const Guid, val: *const u16) -> Hresult {
    if key.is_null() || val.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: validated `key`, NUL-terminated `val`, and live `AttrHeader`.
    let (k, text, hdr) = unsafe { (*key, read_wide(val), header(this)) };
    let old = hdr.store.with(|s| s.set(k, AttrValue::String(text)));
    drop(old);
    S_OK
}

pub unsafe extern "system" fn attr_set_blob(this: *mut c_void, key: *const Guid, buf: *const u8, size: u32) -> Hresult {
    if key.is_null() || (size > 0 && buf.is_null()) {
        return E_INVALIDARG;
    }
    let mut data = Vec::with_capacity(size as usize);
    if size > 0 {
        // SAFETY: `buf` is readable for `size` bytes.
        data.extend_from_slice(unsafe { core::slice::from_raw_parts(buf, size as usize) });
    }
    // SAFETY: validated `key` and live `AttrHeader`.
    let (k, hdr) = unsafe { (*key, header(this)) };
    let old = hdr.store.with(|s| s.set(k, AttrValue::Blob(data)));
    drop(old);
    S_OK
}

pub unsafe extern "system" fn attr_set_unknown(this: *mut c_void, key: *const Guid, unk: *mut c_void) -> Hresult {
    if key.is_null() {
        return E_INVALIDARG;
    }
    if !unk.is_null() {
        // SAFETY: take store's reference before locking.
        unsafe { add_ref_unknown(unk) };
    }
    // SAFETY: validated `key` and live `AttrHeader`.
    let (k, hdr) = unsafe { (*key, header(this)) };
    let old = hdr.store.with(|s| s.set(k, AttrValue::Unknown(unk)));
    drop(old);
    S_OK
}

pub unsafe extern "system" fn attr_lock_store(_this: *mut c_void) -> Hresult {
    // Store operations are individually lock-guarded; LockStore/UnlockStore succeed cleanly.
    S_OK
}

pub unsafe extern "system" fn attr_unlock_store(_this: *mut c_void) -> Hresult {
    S_OK
}

pub unsafe extern "system" fn attr_get_count(this: *mut c_void, out: *mut u32) -> Hresult {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: live `AttrHeader` and validated output pointer.
    unsafe {
        let n = header(this).store.with(|s| s.count() as u32);
        *out = n;
    }
    S_OK
}

pub unsafe extern "system" fn attr_get_item_by_index(
    this: *mut c_void,
    index: u32,
    key_out: *mut Guid,
    val_out: *mut u8,
) -> Hresult {
    if key_out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: live `AttrHeader`.
    let found = unsafe { header(this) }.store.with(|s| s.at(index as usize).map(|(k, v)| (*k, v.clone())));
    let Some((k, v)) = found else { return E_INVALIDARG };
    // SAFETY: validated `key_out` pointer.
    unsafe { *key_out = k };
    if !val_out.is_null() {
        // SAFETY: caller's `PROPVARIANT` output buffer.
        return unsafe { v.write_to_propvariant(val_out) };
    }
    S_OK
}

pub unsafe extern "system" fn attr_copy_all_items(this: *mut c_void, dest: *mut c_void) -> Hresult {
    if dest.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `dest` is an `IMFAttributes*`; delete all existing items then copy snapshot.
    let hr = unsafe {
        let vtbl = *(dest as *const *const AttributesVtbl);
        ((*vtbl).delete_all_items)(dest)
    };
    if hr < 0 {
        return hr;
    }
    // SAFETY: live `AttrHeader`.
    let snapshot = unsafe { header(this) }.store.with(|s| s.snapshot());
    for (k, v) in snapshot {
        let mut pv = [0u8; PV_SIZE];
        // SAFETY: populate stack `PROPVARIANT` buffer.
        let whr = unsafe { v.write_to_propvariant(pv.as_mut_ptr()) };
        if whr < 0 {
            return whr;
        }
        // SAFETY: `dest` is an `IMFAttributes*`.
        let shr = unsafe {
            let vtbl = *(dest as *const *const AttributesVtbl);
            ((*vtbl).set_item)(dest, &k, pv.as_ptr())
        };
        // SAFETY: free any task allocations or COM refs inside `pv`.
        unsafe { free_propvariant(pv.as_mut_ptr()) };
        if shr < 0 {
            return shr;
        }
    }
    S_OK
}

/// `MFCreateAttributes(ppMFAttributes, cInitialSize)` (`mfapi.h`).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn MFCreateAttributes(out: *mut *mut c_void, initial_size: u32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's validated output pointer.
    unsafe { *out = core::ptr::null_mut() };
    if !ensure_started() {
        return MF_E_NOT_INITIALIZED;
    }
    let obj = Box::into_raw(Box::new(AttributesObject {
        hdr: AttrHeader {
            vtbl: &ATTRIBUTES_VTBL,
            refs: AtomicU32::new(1),
            store: SpinLock::new(AttrStore::new(initial_size as usize)),
        },
    }));
    // SAFETY: caller's validated output pointer receives our new ref.
    unsafe { *out = obj.cast() };
    S_OK
}

/// Unused helper guard so `E_NOTIMPL` stays available if needed.
#[allow(dead_code)]
const _UNUSED_E_NOTIMPL: Hresult = E_NOTIMPL;
