//! `SCDynamicStore` exported functions.

use crate::cf::{self, Boolean, CFIndex, CFRunLoopSourceContext, CfObjHeader, DYNAMIC_STORE_CLASS, Ref, id};
use alloc::boxed::Box;
use core::ffi::c_void;
use poly_sysconfig::error;
use poly_sysconfig::store::DynamicStore;

/// Opaque CoreFoundation-compatible `SCDynamicStore` object.
#[repr(C)]
pub struct SCDynamicStoreObj {
    header: CfObjHeader,
    store: DynamicStore,
    callback: Option<extern "C" fn(Ref, Ref, *mut c_void)>,
    info: *mut c_void,
}

fn default_store() -> DynamicStore {
    DynamicStore::new()
}

/// Returns a reference to the backing `DynamicStore` if `store` is non-null.
///
/// # Safety
/// If non-null, `store` must point to a live `SCDynamicStoreObj`.
unsafe fn store_mut<'a>(store: Ref) -> Option<&'a mut SCDynamicStoreObj> {
    if store.is_null() {
        None
    } else {
        // SAFETY: verify the CF header belongs to a live `SCDynamicStoreObj`.
        let hdr = unsafe { &*(store as *const crate::cf::CfObjHeader) };
        if core::ptr::eq(hdr.isa, &raw const DYNAMIC_STORE_CLASS) && (hdr.info & 0xffff) == id::DYNAMIC_STORE as u64 {
            Some(unsafe { &mut *(store as *mut SCDynamicStoreObj) })
        } else {
            None
        }
    }
}

/// Creates a new `SCDynamicStore` session backed by default Poly VM state.
#[unsafe(no_mangle)]
pub extern "C" fn SCDynamicStoreCreate(
    _allocator: Ref,
    _name: Ref,
    callout: Option<extern "C" fn(Ref, Ref, *mut c_void)>,
    context: *const c_void,
) -> Ref {
    let info = if context.is_null() {
        core::ptr::null_mut()
    } else {
        // `SCDynamicStoreContext` layout: { version: CFIndex, info: *mut c_void, ... }.
        // SAFETY: `context` is non-null and points to `SCDynamicStoreContext`.
        unsafe { *(context as *const *mut c_void).add(1) }
    };
    let obj = Box::new(SCDynamicStoreObj {
        header: CfObjHeader::new(&DYNAMIC_STORE_CLASS, id::DYNAMIC_STORE),
        store: default_store(),
        callback: callout,
        info,
    });
    error::set_last_error(error::kSCStatusOK);
    Box::into_raw(obj) as Ref
}

/// Copies the value associated with `key` from `store`.
#[unsafe(no_mangle)]
pub extern "C" fn SCDynamicStoreCopyValue(store: Ref, key: Ref) -> Ref {
    let Some(key_str) = cf::read_string(key) else {
        error::set_last_error(error::kSCStatusInvalidArgument);
        return core::ptr::null();
    };

    // SAFETY: `store` is null or a valid `SCDynamicStoreObj`.
    let value = if let Some(obj) = unsafe { store_mut(store) } {
        obj.store.get(&key_str).map(cf::store_value_to_cf)
    } else {
        default_store().get(&key_str).map(cf::store_value_to_cf)
    };

    match value {
        Some(cf_val) => {
            error::set_last_error(error::kSCStatusOK);
            cf_val
        }
        None => {
            error::set_last_error(error::kSCStatusNoKey);
            core::ptr::null()
        }
    }
}

/// Copies the current computer name as a `CFStringRef`.
#[unsafe(no_mangle)]
pub extern "C" fn SCDynamicStoreCopyComputerName(store: Ref, name_encoding: *mut u32) -> Ref {
    if !name_encoding.is_null() {
        // SAFETY: caller provided a writable `CFStringEncoding*`.
        unsafe { *name_encoding = cf::K_CF_STRING_ENCODING_UTF8 };
    }
    // SAFETY: `store` is null or a valid `SCDynamicStoreObj`.
    let name = if let Some(obj) = unsafe { store_mut(store) } {
        cf::make_string(obj.store.computer_name())
    } else {
        cf::make_string(poly_sysconfig::store::DEFAULT_COMPUTER_NAME)
    };
    error::set_last_error(error::kSCStatusOK);
    name
}

/// Copies the current local (Bonjour) host name as a `CFStringRef`.
#[unsafe(no_mangle)]
pub extern "C" fn SCDynamicStoreCopyLocalHostName(store: Ref) -> Ref {
    // SAFETY: `store` is null or a valid `SCDynamicStoreObj`.
    let name = if let Some(obj) = unsafe { store_mut(store) } {
        cf::make_string(obj.store.local_host_name())
    } else {
        cf::make_string(poly_sysconfig::store::DEFAULT_LOCAL_HOST_NAME)
    };
    error::set_last_error(error::kSCStatusOK);
    name
}

/// Copies the current proxy settings dictionary.
#[unsafe(no_mangle)]
pub extern "C" fn SCDynamicStoreCopyProxies(store: Ref) -> Ref {
    // SAFETY: `store` is null or a valid `SCDynamicStoreObj`.
    let dict = if let Some(obj) = unsafe { store_mut(store) } {
        cf::store_value_to_cf(&obj.store.proxies().to_store_dict())
    } else {
        cf::store_value_to_cf(&poly_sysconfig::store::ProxySettings::disabled().to_store_dict())
    };
    error::set_last_error(error::kSCStatusOK);
    dict
}

/// Builds a global network entity dynamic store key.
#[unsafe(no_mangle)]
pub extern "C" fn SCDynamicStoreKeyCreateNetworkGlobalEntity(_allocator: Ref, domain: Ref, entity: Ref) -> Ref {
    let Some(domain_str) = cf::read_string(domain) else {
        error::set_last_error(error::kSCStatusInvalidArgument);
        return core::ptr::null();
    };
    let Some(entity_str) = cf::read_string(entity) else {
        error::set_last_error(error::kSCStatusInvalidArgument);
        return core::ptr::null();
    };
    let key = poly_sysconfig::store::key_network_global_entity(&domain_str, &entity_str);
    error::set_last_error(error::kSCStatusOK);
    cf::make_string(&key)
}

/// Builds the proxy settings dynamic store key (`State:/Network/Global/Proxies`).
#[unsafe(no_mangle)]
pub extern "C" fn SCDynamicStoreKeyCreateProxies(_allocator: Ref) -> Ref {
    let key = poly_sysconfig::store::key_proxies(poly_sysconfig::store::DOMAIN_STATE);
    error::set_last_error(error::kSCStatusOK);
    cf::make_string(&key)
}

/// Creates a `CFRunLoopSourceRef` associated with `store`.
#[unsafe(no_mangle)]
pub extern "C" fn SCDynamicStoreCreateRunLoopSource(allocator: Ref, store: Ref, order: CFIndex) -> Ref {
    if store.is_null() {
        error::set_last_error(error::kSCStatusInvalidArgument);
        return core::ptr::null();
    }
    let mut ctx = CFRunLoopSourceContext {
        version: 0,
        info: store as *mut c_void,
        retain: None,
        release: None,
        copy_description: None,
        equal: None,
        hash: None,
        schedule: None,
        cancel: None,
        perform: None,
    };
    // SAFETY: `ctx` is initialized and valid for the duration of `CFRunLoopSourceCreate`.
    let src = unsafe { cf::CFRunLoopSourceCreate(allocator, order, &mut ctx) };
    if src.is_null() {
        error::set_last_error(error::kSCStatusFailed);
    } else {
        error::set_last_error(error::kSCStatusOK);
    }
    src
}

/// Records the exact keys and regex patterns monitored by `store`.
#[unsafe(no_mangle)]
pub extern "C" fn SCDynamicStoreSetNotificationKeys(store: Ref, keys: Ref, patterns: Ref) -> Boolean {
    // SAFETY: `store` is null or a valid `SCDynamicStoreObj`.
    let Some(obj) = (unsafe { store_mut(store) }) else {
        error::set_last_error(error::kSCStatusNoStoreSession);
        return 0;
    };
    let key_vec = cf::read_string_array(keys);
    let pat_vec = cf::read_string_array(patterns);
    obj.store.set_notification_keys(key_vec, pat_vec);
    let _ = (obj.callback, obj.info);
    error::set_last_error(error::kSCStatusOK);
    1
}
