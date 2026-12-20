//! `IMFMediaType` (`mfobjects.h`), inheriting `IMFAttributes`.

use crate::attrs::{
    AttrHeader, AttrStore, AttrValue, AttributesVtbl, IID_IMF_ATTRIBUTES, IID_IUNKNOWN, SpinLock, attr_add_ref,
    attr_compare, attr_compare_item, attr_copy_all_items, attr_delete_all_items, attr_delete_item,
    attr_get_allocated_blob, attr_get_allocated_string, attr_get_blob, attr_get_blob_size, attr_get_count,
    attr_get_double, attr_get_guid, attr_get_item, attr_get_item_by_index, attr_get_item_type, attr_get_string,
    attr_get_string_length, attr_get_uint32, attr_get_uint64, attr_get_unknown, attr_lock_store, attr_set_blob,
    attr_set_double, attr_set_guid, attr_set_item, attr_set_string, attr_set_uint32, attr_set_uint64, attr_set_unknown,
    attr_unlock_store, header,
};
use crate::{MF_E_ATTRIBUTENOTFOUND, MF_E_NOT_INITIALIZED, ensure_started};
use alloc::boxed::Box;
use core::ffi::c_void;
use core::sync::atomic::{AtomicU32, Ordering};
use poly_com::guid::Guid;
use poly_com::hresult::{E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_POINTER, Hresult, S_OK};

/// `IID_IMFMediaType` (`mfobjects.h`): `{44AE0FA8-EA31-4109-8D2E-4CAE4997C555}`.
pub const IID_IMF_MEDIA_TYPE: Guid =
    Guid { data1: 0x44AE_0FA8, data2: 0xEA31, data3: 0x4109, data4: [0x8D, 0x2E, 0x4C, 0xAE, 0x49, 0x97, 0xC5, 0x55] };

/// `MF_MT_MAJOR_TYPE` (`mfapi.h`): `{48EBA18E-F8C9-4687-BF11-0A74C9F96A8F}`.
const MF_MT_MAJOR_TYPE: Guid =
    Guid { data1: 0x48EB_A18E, data2: 0xF8C9, data3: 0x4687, data4: [0xBF, 0x11, 0x0A, 0x74, 0xC9, 0xF9, 0x6A, 0x8F] };

/// `MF_MT_SUBTYPE` (`mfapi.h`): `{F7E34C9A-42E8-4714-B74B-CB29D72C35E5}`.
const MF_MT_SUBTYPE: Guid =
    Guid { data1: 0xF7E3_4C9A, data2: 0x42E8, data3: 0x4714, data4: [0xB7, 0x4B, 0xCB, 0x29, 0xD7, 0x2C, 0x35, 0xE5] };

/// `MF_MT_COMPRESSED` (`mfapi.h`): `{3AFD6B2A-67D8-46D6-820F-B6AC7F4DBDFC}`.
const MF_MT_COMPRESSED: Guid =
    Guid { data1: 0x3AFD_6B2A, data2: 0x67D8, data3: 0x46D6, data4: [0x82, 0x0F, 0xB6, 0xAC, 0x7F, 0x4D, 0xBD, 0xFC] };

/// `MF_MEDIATYPES_EQUAL_*` (`mfobjects.h`).
const MF_MEDIATYPES_EQUAL_MAJOR_TYPES: u32 = 0x0001;
const MF_MEDIATYPES_EQUAL_FORMAT_TYPES: u32 = 0x0002;
const MF_MEDIATYPES_EQUAL_FORMAT_DATA: u32 = 0x0004;
const MF_MEDIATYPES_EQUAL_FORMAT_USER_DATA: u32 = 0x0008;

/// `IMFMediaType` vtable (38 slots: 33 `IMFAttributes` + 5 `IMFMediaType`).
#[repr(C)]
struct MediaTypeVtbl {
    base: AttributesVtbl,
    get_major_type: unsafe extern "system" fn(*mut c_void, *mut Guid) -> Hresult,
    is_compressed_format: unsafe extern "system" fn(*mut c_void, *mut i32) -> Hresult,
    is_equal: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut u32) -> Hresult,
    get_representation: unsafe extern "system" fn(*mut c_void, Guid, *mut *mut c_void) -> Hresult,
    free_representation: unsafe extern "system" fn(*mut c_void, Guid, *mut c_void) -> Hresult,
}

// SAFETY: immutable table of function pointers.
unsafe impl Sync for MediaTypeVtbl {}

#[repr(C)]
struct MediaTypeObject {
    hdr: AttrHeader,
}

static MEDIA_TYPE_VTBL: MediaTypeVtbl = MediaTypeVtbl {
    base: AttributesVtbl {
        qi: mt_qi,
        add_ref: attr_add_ref,
        release: mt_release,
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
    get_major_type: mt_get_major_type,
    is_compressed_format: mt_is_compressed_format,
    is_equal: mt_is_equal,
    get_representation: mt_get_representation,
    free_representation: mt_free_representation,
};

unsafe extern "system" fn mt_qi(this: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's out parameter and IID; `this` is a live `MediaTypeObject`.
    unsafe {
        *out = core::ptr::null_mut();
        if iid.is_null() {
            return E_POINTER;
        }
        let g = *iid;
        if g == IID_IUNKNOWN || g == IID_IMF_ATTRIBUTES || g == IID_IMF_MEDIA_TYPE {
            header(this).refs.fetch_add(1, Ordering::AcqRel);
            *out = this;
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn mt_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `MediaTypeObject` created by `Box::into_raw`.
    let n = unsafe { header(this).refs.fetch_sub(1, Ordering::AcqRel) } - 1;
    if n == 0 {
        // SAFETY: last reference released.
        drop(unsafe { Box::from_raw(this.cast::<MediaTypeObject>()) });
    }
    n
}

unsafe extern "system" fn mt_get_major_type(this: *mut c_void, out: *mut Guid) -> Hresult {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `this` is a live `MediaTypeObject`.
    let hdr = unsafe { header(this) };
    match hdr.store.with(|s| match s.get(&MF_MT_MAJOR_TYPE) {
        Some(AttrValue::Guid(g)) => Some(*g),
        _ => None,
    }) {
        Some(g) => {
            // SAFETY: caller's validated output pointer.
            unsafe { *out = g };
            S_OK
        }
        None => MF_E_ATTRIBUTENOTFOUND,
    }
}

unsafe extern "system" fn mt_is_compressed_format(this: *mut c_void, out: *mut i32) -> Hresult {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `this` is a live `MediaTypeObject`.
    let hdr = unsafe { header(this) };
    let compressed = hdr.store.with(|s| match s.get(&MF_MT_COMPRESSED) {
        Some(AttrValue::U32(v)) => *v != 0,
        _ => false,
    });
    // SAFETY: caller's validated output pointer.
    unsafe { *out = i32::from(compressed) };
    S_OK
}

unsafe extern "system" fn mt_is_equal(this: *mut c_void, other: *mut c_void, flags_out: *mut u32) -> Hresult {
    if other.is_null() || flags_out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's validated output pointer.
    unsafe { *flags_out = 0 };
    let mut major_a = Guid::default();
    let mut major_b = Guid::default();
    // SAFETY: `this` and `other` are `IMFMediaType*`; query their major types.
    let has_ma = unsafe { attr_get_guid(this, &MF_MT_MAJOR_TYPE, &mut major_a) } == S_OK;
    // SAFETY: `other` is an `IMFAttributes*` / `IMFMediaType*`.
    let has_mb = unsafe {
        let vtbl = *(other as *const *const AttributesVtbl);
        ((*vtbl).get_guid)(other, &MF_MT_MAJOR_TYPE, &mut major_b)
    } == S_OK;
    if !has_ma || !has_mb || major_a != major_b {
        return S_OK;
    }
    let mut flags = MF_MEDIATYPES_EQUAL_MAJOR_TYPES;

    let mut sub_a = Guid::default();
    let mut sub_b = Guid::default();
    // SAFETY: `this` is a live `MediaTypeObject`.
    let has_sa = unsafe { attr_get_guid(this, &MF_MT_SUBTYPE, &mut sub_a) } == S_OK;
    // SAFETY: `other` is an `IMFAttributes*` / `IMFMediaType*`.
    let has_sb = unsafe {
        let vtbl = *(other as *const *const AttributesVtbl);
        ((*vtbl).get_guid)(other, &MF_MT_SUBTYPE, &mut sub_b)
    } == S_OK;
    if has_sa && has_sb && sub_a == sub_b {
        flags |= MF_MEDIATYPES_EQUAL_FORMAT_TYPES;
    }

    let mut same = 0i32;
    // SAFETY: `this` and `other` are `IMFAttributes*`; compare all items (match type 2).
    if unsafe { attr_compare(this, other, 2, &mut same) } == S_OK && same != 0 {
        flags |= MF_MEDIATYPES_EQUAL_FORMAT_DATA | MF_MEDIATYPES_EQUAL_FORMAT_USER_DATA;
    }
    // SAFETY: caller's validated output pointer.
    unsafe { *flags_out = flags };
    S_OK
}

unsafe extern "system" fn mt_get_representation(_this: *mut c_void, _repr: Guid, out: *mut *mut c_void) -> Hresult {
    if !out.is_null() {
        // SAFETY: caller's validated output pointer.
        unsafe { *out = core::ptr::null_mut() };
    }
    E_NOTIMPL
}

unsafe extern "system" fn mt_free_representation(_this: *mut c_void, _repr: Guid, _ptr: *mut c_void) -> Hresult {
    E_NOTIMPL
}

/// `MFCreateMediaType(ppMFType)` (`mfapi.h`).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn MFCreateMediaType(out: *mut *mut c_void) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's validated output pointer.
    unsafe { *out = core::ptr::null_mut() };
    if !ensure_started() {
        return MF_E_NOT_INITIALIZED;
    }
    let obj = Box::into_raw(Box::new(MediaTypeObject {
        hdr: AttrHeader {
            vtbl: (&raw const MEDIA_TYPE_VTBL).cast(),
            refs: AtomicU32::new(1),
            store: SpinLock::new(AttrStore::new(8)),
        },
    }));
    // SAFETY: caller's validated output pointer receives our new ref.
    unsafe { *out = obj.cast() };
    S_OK
}
