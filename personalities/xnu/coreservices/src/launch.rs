//! `LaunchServices.framework` and `SharedFileList.framework` C API shims.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::c_void;
use poly_coreservices::launch::{self, SharedFileList};

use crate::cf::{self, CfObjHeader, Ref};

#[repr(C)]
struct SharedFileListObj {
    header: CfObjHeader,
    inner: SharedFileList,
}

#[repr(C)]
struct SharedFileListItemObj {
    header: CfObjHeader,
    list: *mut SharedFileListObj,
    item_id: u64,
}

/// Registers an application bundle URL with LaunchServices.
#[unsafe(no_mangle)]
pub extern "C" fn LSRegisterURL(in_url: Ref, _in_update: u8) -> i32 {
    match cf::read_url_string(in_url) {
        Some(url) => launch::register_url(&url),
        None => launch::PARAM_ERR,
    }
}

/// Returns the bundle identifier of the default handler for a URL scheme.
#[unsafe(no_mangle)]
pub extern "C" fn LSCopyDefaultHandlerForURLScheme(in_url_scheme: Ref) -> Ref {
    let Some(scheme) = cf::read_string(in_url_scheme) else {
        return core::ptr::null();
    };
    match launch::default_handler_for_url_scheme(&scheme) {
        Some(bundle_id) => cf::make_string(bundle_id),
        None => core::ptr::null(),
    }
}

/// Opens a URL via LaunchServices.
#[unsafe(no_mangle)]
pub extern "C" fn LSOpenCFURLRef(in_url: Ref, out_launched_url: *mut Ref) -> i32 {
    let Some(url) = cf::read_url_string(in_url) else {
        return launch::PARAM_ERR;
    };
    let status = launch::open_url(&url);
    if status == launch::NO_ERR && !out_launched_url.is_null() {
        // SAFETY: `out_launched_url` is non-null and writable per the contract.
        unsafe { *out_launched_url = cf::retain_opt(in_url) };
    }
    status
}

/// Private SPI used by Chrome to toggle LaunchServices server connection status.
#[unsafe(no_mangle)]
pub extern "C" fn _LSSetApplicationLaunchServicesServerConnectionStatus(_flags: u64, _block: *const c_void) {}

/// Creates an in-memory `LSSharedFileListRef`.
#[unsafe(no_mangle)]
pub extern "C" fn LSSharedFileListCreate(_allocator: Ref, list_type: Ref, _list_options: Ref) -> Ref {
    let ty = cf::read_string(list_type).unwrap_or_default();
    let obj = Box::new(SharedFileListObj {
        header: CfObjHeader::new(&cf::SHARED_FILE_LIST_CLASS, cf::id::SHARED_FILE_LIST),
        inner: SharedFileList::new(ty),
    });
    Box::into_raw(obj) as Ref
}

/// # Safety
/// `list` must be a valid `LSSharedFileListRef`; `out_snapshot_seed` may be null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn LSSharedFileListCopySnapshot(list: Ref, out_snapshot_seed: *mut u32) -> Ref {
    if list.is_null() {
        return core::ptr::null();
    }
    if !out_snapshot_seed.is_null() {
        // SAFETY: `out_snapshot_seed` is non-null and writable per the contract.
        unsafe { *out_snapshot_seed = 1 };
    }
    let list_ptr = list as *mut SharedFileListObj;
    // SAFETY: `list_ptr` points to a valid `SharedFileListObj`.
    let snap = unsafe { (*list_ptr).inner.snapshot() };
    let mut item_refs: Vec<Ref> = Vec::with_capacity(snap.len());
    for entry in snap {
        let item_obj = Box::new(SharedFileListItemObj {
            header: CfObjHeader::new(&cf::SHARED_FILE_LIST_ITEM_CLASS, cf::id::SHARED_FILE_LIST_ITEM),
            list: list_ptr,
            item_id: entry.id,
        });
        item_refs.push(Box::into_raw(item_obj) as Ref);
    }
    let array = cf::make_array(&item_refs);
    for r in item_refs {
        cf::release_opt(r);
    }
    array
}

/// # Safety
/// `list` must be a valid `LSSharedFileListRef`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn LSSharedFileListInsertItemURL(
    list: Ref,
    _insert_after_item: Ref,
    display_name: Ref,
    _icon_ref: *const c_void,
    url: Ref,
    _properties_to_set: Ref,
    _properties_to_clear: Ref,
) -> Ref {
    if list.is_null() {
        return core::ptr::null();
    }
    let Some(url_str) = cf::read_url_string(url) else {
        return core::ptr::null();
    };
    let name = cf::read_string(display_name);
    let list_ptr = list as *mut SharedFileListObj;
    // SAFETY: `list_ptr` points to a valid `SharedFileListObj`.
    let item_id = unsafe { (*list_ptr).inner.insert_item_url(url_str, name, BTreeMap::new()) };
    let item_obj = Box::new(SharedFileListItemObj {
        header: CfObjHeader::new(&cf::SHARED_FILE_LIST_ITEM_CLASS, cf::id::SHARED_FILE_LIST_ITEM),
        list: list_ptr,
        item_id,
    });
    Box::into_raw(item_obj) as Ref
}

/// # Safety
/// `item` must be a valid `LSSharedFileListItemRef`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn LSSharedFileListItemCopyProperty(item: Ref, property_name: Ref) -> Ref {
    if item.is_null() || property_name.is_null() {
        return core::ptr::null();
    }
    let Some(key) = cf::read_string(property_name) else {
        return core::ptr::null();
    };
    // SAFETY: `item` points to a valid `SharedFileListItemObj`.
    let obj = unsafe { &*(item as *const SharedFileListItemObj) };
    if obj.list.is_null() {
        return core::ptr::null();
    }
    // SAFETY: `obj.list` points to the owning `SharedFileListObj`.
    match unsafe { (*obj.list).inner.copy_property(obj.item_id, &key) } {
        Some(val) => cf::make_string(val),
        None => core::ptr::null(),
    }
}

/// # Safety
/// `item` must be a valid `LSSharedFileListItemRef`; `out_error` may be null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn LSSharedFileListItemCopyResolvedURL(
    item: Ref,
    _resolution_flags: u32,
    out_error: *mut Ref,
) -> Ref {
    if !out_error.is_null() {
        // SAFETY: `out_error` is non-null and writable per the contract.
        unsafe { *out_error = core::ptr::null() };
    }
    if item.is_null() {
        return core::ptr::null();
    }
    // SAFETY: `item` points to a valid `SharedFileListItemObj`.
    let obj = unsafe { &*(item as *const SharedFileListItemObj) };
    if obj.list.is_null() {
        return core::ptr::null();
    }
    // SAFETY: `obj.list` points to the owning `SharedFileListObj`.
    let url_str: Option<String> = unsafe { (*obj.list).inner.resolve_url(obj.item_id).map(String::from) };
    match url_str {
        Some(u) => cf::make_url(&u),
        None => core::ptr::null(),
    }
}

/// # Safety
/// `list` and `item` must be valid `LSSharedFileListRef` / `LSSharedFileListItemRef`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn LSSharedFileListItemRemove(list: Ref, item: Ref) -> i32 {
    if list.is_null() || item.is_null() {
        return launch::PARAM_ERR;
    }
    // SAFETY: `item` points to a valid `SharedFileListItemObj` and `list` to a valid `SharedFileListObj`.
    let item_id = unsafe { (*(item as *const SharedFileListItemObj)).item_id };
    let removed = unsafe { (*(list as *mut SharedFileListObj)).inner.remove_item(item_id) };
    if removed { launch::NO_ERR } else { launch::FNF_ERR }
}
