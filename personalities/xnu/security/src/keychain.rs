//! `SecItem*` and `SecKeychain*` exports backed by [`poly_mac_security::Keychain`].

use crate::cf::{self, Boolean, CfObjHeader, KEYCHAIN_CLASS, KEYCHAIN_ITEM_CLASS, Ref, id};
use crate::consts;
use core::ffi::{c_char, c_void};
use poly_mac_security::error::{ERR_SEC_PARAM, ERR_SEC_SUCCESS};
use poly_mac_security::keychain::{Attributes, ItemClass, Keychain, MatchLimit, Query};

#[repr(C)]
pub struct KeychainObj {
    pub h: CfObjHeader,
}

#[repr(C)]
pub struct KeychainItemObj {
    pub h: CfObjHeader,
    pub item_id: u64,
}

static KEYCHAIN: crate::Global<Keychain> = crate::Global::new(Keychain::new());

fn keychain() -> &'static mut Keychain {
    // SAFETY: Single-threaded v0 runtime.
    unsafe { KEYCHAIN.get() }
}

fn read_const_ref(sym: *const cf::Shared<cf::ConstStr>) -> Ref {
    // SAFETY: Exported static holds an immutable `ConstStr` pointer.
    unsafe { (*sym).0.cast() }
}

fn parse_class(dict: Ref) -> Option<ItemClass> {
    let val = cf::dict_get(dict, read_const_ref(&raw const consts::kSecClass));
    let s = cf::read_cfstring(val)?;
    match s.as_str() {
        "genp" => Some(ItemClass::GenericPassword),
        "cert" => Some(ItemClass::Certificate),
        "idnt" => Some(ItemClass::Identity),
        "keys" => Some(ItemClass::Key),
        _ => None,
    }
}

fn parse_attrs(dict: Ref) -> Attributes {
    Attributes {
        account: cf::read_cfstring(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrAccount))),
        service: cf::read_cfstring(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrService))),
        label: cf::read_cfstring(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrLabel))),
        application_label: cf::read_cfdata(cf::dict_get(
            dict,
            read_const_ref(&raw const consts::kSecAttrApplicationLabel),
        )),
        application_tag: cf::read_cfdata(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrApplicationTag))),
        access_group: cf::read_cfstring(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrAccessGroup))),
        synchronizable: cf::read_cfbool(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrSynchronizable))),
        accessible: cf::read_cfstring(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrAccessible))),
        key_type: cf::read_cfstring(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrKeyType))),
        key_size_in_bits: cf::read_cfnumber_i64(cf::dict_get(
            dict,
            read_const_ref(&raw const consts::kSecAttrKeySizeInBits),
        ))
        .map(|n| n as u32),
        can_sign: cf::read_cfbool(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrCanSign))),
        is_permanent: cf::read_cfbool(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrIsPermanent))),
        token_id: cf::read_cfstring(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrTokenID))),
        value_data: cf::read_cfdata(cf::dict_get(dict, read_const_ref(&raw const consts::kSecValueData))),
        ..Attributes::default()
    }
}

fn parse_query(dict: Ref) -> Query {
    let limit =
        cf::read_cfstring(cf::dict_get(dict, read_const_ref(&raw const consts::kSecMatchLimit))).and_then(|s| match s
            .as_str()
        {
            "m_LimitOne" => Some(MatchLimit::One),
            "m_LimitAll" => Some(MatchLimit::All),
            _ => None,
        });
    Query {
        class: parse_class(dict),
        account: cf::read_cfstring(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrAccount))),
        service: cf::read_cfstring(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrService))),
        label: cf::read_cfstring(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrLabel))),
        application_label: cf::read_cfdata(cf::dict_get(
            dict,
            read_const_ref(&raw const consts::kSecAttrApplicationLabel),
        )),
        application_tag: cf::read_cfdata(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrApplicationTag))),
        access_group: cf::read_cfstring(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrAccessGroup))),
        token_id: cf::read_cfstring(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrTokenID))),
        key_type: cf::read_cfstring(cf::dict_get(dict, read_const_ref(&raw const consts::kSecAttrKeyType))),
        value_ref_id: None,
        limit,
    }
}

fn wrap_item(item_id: u64) -> Ref {
    cf::box_obj(KeychainItemObj { h: CfObjHeader::new(&KEYCHAIN_ITEM_CLASS, id::KEYCHAIN_ITEM), item_id })
}

fn class_const_ref(class: ItemClass) -> Ref {
    match class {
        ItemClass::GenericPassword => read_const_ref(&raw const consts::kSecClassGenericPassword),
        ItemClass::Certificate => read_const_ref(&raw const consts::kSecClassCertificate),
        ItemClass::Identity => read_const_ref(&raw const consts::kSecClassIdentity),
        ItemClass::Key => read_const_ref(&raw const consts::kSecClassKey),
    }
}

fn set_dict_str(dict: Ref, key_sym: *const cf::Shared<cf::ConstStr>, val: Option<&str>) {
    if let Some(s) = val {
        let cf_val = cf::cfstring(s);
        // SAFETY: Valid mutable dictionary, constant key, and newly allocated CFString.
        unsafe {
            cf::CFDictionarySetValue(dict, read_const_ref(key_sym), cf_val);
            cf::CFRelease(cf_val);
        }
    }
}

fn set_dict_data(dict: Ref, key_sym: *const cf::Shared<cf::ConstStr>, val: Option<&[u8]>) {
    if let Some(bytes) = val {
        let cf_val = cf::cfdata(bytes);
        // SAFETY: Valid mutable dictionary, constant key, and newly allocated CFData.
        unsafe {
            cf::CFDictionarySetValue(dict, read_const_ref(key_sym), cf_val);
            cf::CFRelease(cf_val);
        }
    }
}

fn item_to_attrs_dict(item: &poly_mac_security::keychain::KeychainItem, include_data: bool, include_ref: bool) -> Ref {
    let dict = cf::cfdict_mutable();
    // SAFETY: Valid mutable dictionary and immortal class constant.
    unsafe {
        cf::CFDictionarySetValue(dict, read_const_ref(&raw const consts::kSecClass), class_const_ref(item.class));
    }
    set_dict_str(dict, &raw const consts::kSecAttrAccount, item.attrs.account.as_deref());
    set_dict_str(dict, &raw const consts::kSecAttrService, item.attrs.service.as_deref());
    set_dict_str(dict, &raw const consts::kSecAttrLabel, item.attrs.label.as_deref());
    set_dict_data(dict, &raw const consts::kSecAttrApplicationLabel, item.attrs.application_label.as_deref());
    set_dict_data(dict, &raw const consts::kSecAttrApplicationTag, item.attrs.application_tag.as_deref());
    set_dict_str(dict, &raw const consts::kSecAttrAccessGroup, item.attrs.access_group.as_deref());
    set_dict_str(dict, &raw const consts::kSecAttrAccessible, item.attrs.accessible.as_deref());
    set_dict_str(dict, &raw const consts::kSecAttrKeyType, item.attrs.key_type.as_deref());
    set_dict_str(dict, &raw const consts::kSecAttrTokenID, item.attrs.token_id.as_deref());
    if let Some(sync) = item.attrs.synchronizable {
        // SAFETY: Valid mutable dictionary, constant key, and immortal CFBoolean.
        unsafe {
            cf::CFDictionarySetValue(dict, read_const_ref(&raw const consts::kSecAttrSynchronizable), cf::cfbool(sync));
        }
    }
    if let Some(bits) = item.attrs.key_size_in_bits {
        let num = cf::cfnumber_i64(i64::from(bits));
        // SAFETY: Valid mutable dictionary, constant key, and newly allocated CFNumber.
        unsafe {
            cf::CFDictionarySetValue(dict, read_const_ref(&raw const consts::kSecAttrKeySizeInBits), num);
            cf::CFRelease(num);
        }
    }
    if include_data {
        set_dict_data(dict, &raw const consts::kSecValueData, item.attrs.value_data.as_deref());
    }
    if include_ref {
        let item_ref = wrap_item(item.id);
        // SAFETY: Valid mutable dictionary, constant key, and newly allocated KeychainItemObj.
        unsafe {
            cf::CFDictionarySetValue(dict, read_const_ref(&raw const consts::kSecValueRef), item_ref);
            cf::CFRelease(item_ref);
        }
    }
    dict
}

fn format_item_result(
    item: &poly_mac_security::keychain::KeychainItem,
    want_data: bool,
    want_attrs: bool,
    want_ref: bool,
) -> Ref {
    if want_attrs {
        item_to_attrs_dict(item, want_data, want_ref)
    } else if want_data {
        item.attrs.value_data.as_deref().map(cf::cfdata).unwrap_or(core::ptr::null())
    } else {
        wrap_item(item.id)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn SecItemAdd(attributes: Ref, result_out: *mut Ref) -> i32 {
    if attributes.is_null() {
        return ERR_SEC_PARAM;
    }
    let class = parse_class(attributes).unwrap_or(ItemClass::GenericPassword);
    let attrs = parse_attrs(attributes);
    match keychain().add(class, attrs.clone()) {
        Ok(item_id) => {
            if !result_out.is_null() {
                let want_data =
                    cf::read_cfbool(cf::dict_get(attributes, read_const_ref(&raw const consts::kSecReturnData)))
                        .unwrap_or(false);
                let want_attrs =
                    cf::read_cfbool(cf::dict_get(attributes, read_const_ref(&raw const consts::kSecReturnAttributes)))
                        .unwrap_or(false);
                let want_ref =
                    cf::read_cfbool(cf::dict_get(attributes, read_const_ref(&raw const consts::kSecReturnRef)))
                        .unwrap_or(false);
                let item = poly_mac_security::keychain::KeychainItem { id: item_id, class, attrs };
                let out = format_item_result(&item, want_data, want_attrs, want_ref);
                // SAFETY: Caller passed a valid out pointer.
                unsafe { *result_out = out };
            }
            ERR_SEC_SUCCESS
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn SecItemCopyMatching(query_dict: Ref, result_out: *mut Ref) -> i32 {
    if query_dict.is_null() {
        return ERR_SEC_PARAM;
    }
    let query = parse_query(query_dict);
    let items = match keychain().copy_matching(&query) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !result_out.is_null() {
        let want_data = cf::read_cfbool(cf::dict_get(query_dict, read_const_ref(&raw const consts::kSecReturnData)))
            .unwrap_or(false);
        let want_attrs =
            cf::read_cfbool(cf::dict_get(query_dict, read_const_ref(&raw const consts::kSecReturnAttributes)))
                .unwrap_or(false);
        let want_ref = cf::read_cfbool(cf::dict_get(query_dict, read_const_ref(&raw const consts::kSecReturnRef)))
            .unwrap_or(false);
        let out = if query.limit == Some(MatchLimit::All) {
            let arr = cf::cfarray_mutable();
            for item in &items {
                let elem = format_item_result(item, want_data, want_attrs, want_ref);
                if !elem.is_null() {
                    // SAFETY: Valid mutable CFArray and retained element.
                    unsafe {
                        cf::CFArrayAppendValue(arr, elem);
                        cf::CFRelease(elem);
                    }
                }
            }
            arr
        } else {
            format_item_result(&items[0], want_data, want_attrs, want_ref)
        };
        // SAFETY: Caller passed a valid out pointer.
        unsafe { *result_out = out };
    }
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecItemUpdate(query_dict: Ref, attributes_to_update: Ref) -> i32 {
    if query_dict.is_null() || attributes_to_update.is_null() {
        return ERR_SEC_PARAM;
    }
    let query = parse_query(query_dict);
    let attrs = parse_attrs(attributes_to_update);
    match keychain().update(&query, &attrs) {
        Ok(_) => ERR_SEC_SUCCESS,
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn SecItemDelete(query_dict: Ref) -> i32 {
    if query_dict.is_null() {
        return ERR_SEC_PARAM;
    }
    let query = parse_query(query_dict);
    match keychain().delete(&query) {
        Ok(_) => ERR_SEC_SUCCESS,
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeychainAddCallback(_callback: *const c_void, _event_mask: u32, _context: *mut c_void) -> i32 {
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeychainCopyDefault(keychain_out: *mut Ref) -> i32 {
    if keychain_out.is_null() {
        return ERR_SEC_PARAM;
    }
    let obj = cf::box_obj(KeychainObj { h: CfObjHeader::new(&KEYCHAIN_CLASS, id::KEYCHAIN) });
    // SAFETY: Caller passed a valid out pointer.
    unsafe { *keychain_out = obj };
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeychainGetStatus(_keychain: Ref, status_out: *mut u32) -> i32 {
    if status_out.is_null() {
        return ERR_SEC_PARAM;
    }
    // Unlocked + readable + writable status bits (0x7).
    // SAFETY: Caller passed a valid out pointer.
    unsafe { *status_out = 0x07 };
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeychainGetUserInteractionAllowed(state_out: *mut Boolean) -> i32 {
    if state_out.is_null() {
        return ERR_SEC_PARAM;
    }
    // SAFETY: Caller passed a valid out pointer.
    unsafe { *state_out = u8::from(keychain().user_interaction_allowed) };
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeychainSetUserInteractionAllowed(state: Boolean) -> i32 {
    keychain().user_interaction_allowed = state != 0;
    ERR_SEC_SUCCESS
}

unsafe fn bytes_from_raw(ptr: *const c_char, len: u32) -> Option<alloc::string::String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller supplies pointer and byte length.
    let slice = unsafe { core::slice::from_raw_parts(ptr.cast::<u8>(), len as usize) };
    alloc::string::String::from_utf8(slice.to_vec()).ok()
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeychainAddGenericPassword(
    _keychain: Ref,
    service_len: u32,
    service_name: *const c_char,
    account_len: u32,
    account_name: *const c_char,
    password_len: u32,
    password_data: *const c_void,
    item_ref_out: *mut Ref,
) -> i32 {
    // SAFETY: Caller supplies valid pointer + length pairs.
    let (service, account) = unsafe {
        (
            bytes_from_raw(service_name, service_len).unwrap_or_default(),
            bytes_from_raw(account_name, account_len).unwrap_or_default(),
        )
    };
    let bytes = if password_data.is_null() || password_len == 0 {
        &[][..]
    } else {
        // SAFETY: Caller supplies valid password buffer pointer and byte length.
        unsafe { core::slice::from_raw_parts(password_data.cast::<u8>(), password_len as usize) }
    };
    match keychain().add_generic_password(&service, &account, bytes) {
        Ok(id) => {
            if !item_ref_out.is_null() {
                // SAFETY: Valid caller out pointer.
                unsafe { *item_ref_out = wrap_item(id) };
            }
            ERR_SEC_SUCCESS
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeychainFindGenericPassword(
    _keychain_or_array: Ref,
    service_len: u32,
    service_name: *const c_char,
    account_len: u32,
    account_name: *const c_char,
    password_len_out: *mut u32,
    password_data_out: *mut *mut c_void,
    item_ref_out: *mut Ref,
) -> i32 {
    // SAFETY: Caller supplies valid pointer + length pairs.
    let (service, account) = unsafe {
        (
            bytes_from_raw(service_name, service_len).unwrap_or_default(),
            bytes_from_raw(account_name, account_len).unwrap_or_default(),
        )
    };
    let item = match keychain().find_generic_password(&service, &account) {
        Ok(it) => it,
        Err(e) => return e,
    };
    if !password_data_out.is_null() && !password_len_out.is_null() {
        let data = item.attrs.value_data.unwrap_or_default();
        let len = data.len();
        // SAFETY: Allocate via libSystem `malloc` so `SecKeychainItemFreeContent` can free with `free`.
        let ptr = unsafe { crate::malloc(len.max(1)) };
        if ptr.is_null() {
            return poly_mac_security::error::ERR_SEC_ALLOCATE;
        }
        if len > 0 {
            // SAFETY: `ptr` has capacity >= `len` and does not overlap `data`.
            unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast::<u8>(), len) };
        }
        // SAFETY: Valid caller out pointers.
        unsafe {
            *password_len_out = len as u32;
            *password_data_out = ptr;
        }
    }
    if !item_ref_out.is_null() {
        // SAFETY: Valid caller out pointer.
        unsafe { *item_ref_out = wrap_item(item.id) };
    }
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeychainItemCopyKeychain(_item_ref: Ref, keychain_out: *mut Ref) -> i32 {
    SecKeychainCopyDefault(keychain_out)
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeychainItemCreateFromContent(
    _item_class: u32,
    _attr_list: *const c_void,
    length: u32,
    data: *const c_void,
    _keychain_ref: Ref,
    _initial_access: Ref,
    item_ref_out: *mut Ref,
) -> i32 {
    let bytes = if data.is_null() || length == 0 {
        &[][..]
    } else {
        // SAFETY: Caller supplies valid buffer pointer and length.
        unsafe { core::slice::from_raw_parts(data.cast::<u8>(), length as usize) }
    };
    match keychain().create_from_content(ItemClass::GenericPassword, None, None, bytes) {
        Ok(id) => {
            if !item_ref_out.is_null() {
                // SAFETY: Valid caller out pointer.
                unsafe { *item_ref_out = wrap_item(id) };
            }
            ERR_SEC_SUCCESS
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeychainItemDelete(item_ref: Ref) -> i32 {
    if !cf::has_type(item_ref, id::KEYCHAIN_ITEM) {
        return ERR_SEC_PARAM;
    }
    // SAFETY: Type ID checked to be `KEYCHAIN_ITEM`.
    let item_id = unsafe { (*(item_ref as *const KeychainItemObj)).item_id };
    match keychain().delete_item(item_id) {
        Ok(()) => ERR_SEC_SUCCESS,
        Err(status) => status,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeychainItemFreeContent(_attr_list: *mut c_void, data: *mut c_void) -> i32 {
    if !data.is_null() {
        // SAFETY: `data` was allocated by `crate::malloc` in `SecKeychainFindGenericPassword`.
        unsafe { crate::free(data) };
    }
    ERR_SEC_SUCCESS
}
