//! `SecKey*` and `SecIdentity*` exports.

use crate::cf::{self, Boolean, CFTypeID, CfObjHeader, IDENTITY_CLASS, KEY_CLASS, Ref, id};
use crate::consts;
use crate::random;
use poly_crypto::ec::Curve;
use poly_mac_security::cert::SecCert;
use poly_mac_security::error::{ERR_SEC_ITEM_NOT_FOUND, ERR_SEC_PARAM, ERR_SEC_SUCCESS, ERR_SEC_UNIMPLEMENTED};
use poly_mac_security::key::{KeyAlgorithm, SecKey};

#[repr(C)]
pub struct KeyObj {
    pub h: CfObjHeader,
    pub key: SecKey,
}

#[repr(C)]
pub struct IdentityObj {
    pub h: CfObjHeader,
    pub cert: SecCert,
    pub key: SecKey,
}

fn read_const_ref(sym: *const cf::Shared<cf::ConstStr>) -> Ref {
    // SAFETY: Exported static holds an immutable `ConstStr` pointer.
    unsafe { (*sym).0.cast() }
}

pub fn get_key(cf: Ref) -> Option<&'static SecKey> {
    if !cf::has_type(cf, id::KEY) {
        return None;
    }
    // SAFETY: Type ID checked to be `KEY`.
    unsafe { Some(&(*(cf as *const KeyObj)).key) }
}

pub fn wrap_key(key: SecKey) -> Ref {
    cf::box_obj(KeyObj { h: CfObjHeader::new(&KEY_CLASS, id::KEY), key })
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeyGetTypeID() -> CFTypeID {
    id::KEY
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeyCreateRandomKey(parameters: Ref, _error_out: *mut Ref) -> Ref {
    let bits =
        cf::read_cfnumber_i64(cf::dict_get(parameters, read_const_ref(&raw const consts::kSecAttrKeySizeInBits)))
            .unwrap_or(256);
    let curve = if bits == 384 { Curve::P384 } else { Curve::P256 };
    let Some(mut rng) = random::seeded_rng() else {
        return core::ptr::null();
    };
    let Some(mut key) = SecKey::generate_ec(curve, &mut rng) else {
        return core::ptr::null();
    };
    key.label = cf::read_cfstring(cf::dict_get(parameters, read_const_ref(&raw const consts::kSecAttrLabel)));
    key.application_label =
        cf::read_cfdata(cf::dict_get(parameters, read_const_ref(&raw const consts::kSecAttrApplicationLabel)));
    key.application_tag =
        cf::read_cfdata(cf::dict_get(parameters, read_const_ref(&raw const consts::kSecAttrApplicationTag)));
    if let Some(perm) =
        cf::read_cfbool(cf::dict_get(parameters, read_const_ref(&raw const consts::kSecAttrIsPermanent)))
    {
        key.is_permanent = perm;
    }
    wrap_key(key)
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeyCopyPublicKey(key_ref: Ref) -> Ref {
    let Some(key) = get_key(key_ref) else {
        return core::ptr::null();
    };
    let Some(pub_key) = key.public_key() else {
        return core::ptr::null();
    };
    wrap_key(pub_key)
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeyCopyAttributes(key_ref: Ref) -> Ref {
    let Some(key) = get_key(key_ref) else {
        return core::ptr::null();
    };
    let dict = cf::cfdict_mutable();
    let k_size = read_const_ref(&raw const consts::kSecAttrKeySizeInBits);
    let v_size = cf::cfnumber_i64(i64::from(key.bits));
    let k_sign = read_const_ref(&raw const consts::kSecAttrCanSign);
    let v_sign = cf::cfbool(key.can_sign);
    // SAFETY: Valid mutable CF dictionary and CF values.
    unsafe {
        cf::CFDictionarySetValue(dict, k_size, v_size);
        cf::CFRelease(v_size);
        cf::CFDictionarySetValue(dict, k_sign, v_sign);
        if let Some(ref label) = key.label {
            let v = cf::cfstring(label);
            cf::CFDictionarySetValue(dict, read_const_ref(&raw const consts::kSecAttrLabel), v);
            cf::CFRelease(v);
        }
    }
    dict
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeyCopyExternalRepresentation(key_ref: Ref, _error_out: *mut Ref) -> Ref {
    let Some(key) = get_key(key_ref) else {
        return core::ptr::null();
    };
    let Some(bytes) = key.external_representation() else {
        return core::ptr::null();
    };
    cf::cfdata(&bytes)
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeyIsAlgorithmSupported(key_ref: Ref, _operation: u32, algorithm: Ref) -> Boolean {
    let Some(key) = get_key(key_ref) else {
        return 0;
    };
    let Some(name) = cf::read_cfstring(algorithm) else {
        return 0;
    };
    let Some(alg) = KeyAlgorithm::from_name(&name) else {
        return 0;
    };
    u8::from(key.is_algorithm_supported(alg))
}

#[unsafe(no_mangle)]
pub extern "C" fn SecKeyCreateSignature(key_ref: Ref, algorithm: Ref, data_to_sign: Ref, _error_out: *mut Ref) -> Ref {
    let Some(key) = get_key(key_ref) else {
        return core::ptr::null();
    };
    let Some(name) = cf::read_cfstring(algorithm) else {
        return core::ptr::null();
    };
    let Some(alg) = KeyAlgorithm::from_name(&name) else {
        return core::ptr::null();
    };
    let Some(data) = cf::read_cfdata(data_to_sign) else {
        return core::ptr::null();
    };
    let Ok(sig) = key.sign(alg, &data) else {
        return core::ptr::null();
    };
    cf::cfdata(&sig)
}

#[unsafe(no_mangle)]
pub extern "C" fn SecIdentityCopyCertificate(identity_ref: Ref, cert_out: *mut Ref) -> i32 {
    if cert_out.is_null() {
        return ERR_SEC_PARAM;
    }
    if !cf::has_type(identity_ref, id::IDENTITY) {
        return ERR_SEC_PARAM;
    }
    // SAFETY: Type ID checked to be `IDENTITY`; out pointer is non-null.
    unsafe {
        let obj = &*(identity_ref as *const IdentityObj);
        *cert_out = crate::cert_trust::wrap_cert(obj.cert.clone());
    }
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecIdentityCopyPrivateKey(identity_ref: Ref, key_out: *mut Ref) -> i32 {
    if key_out.is_null() {
        return ERR_SEC_PARAM;
    }
    if !cf::has_type(identity_ref, id::IDENTITY) {
        return ERR_SEC_PARAM;
    }
    // SAFETY: Type ID checked to be `IDENTITY`; out pointer is non-null.
    unsafe {
        let obj = &*(identity_ref as *const IdentityObj);
        *key_out = wrap_key(obj.key.clone());
    }
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecIdentityCopyPreferred(_name: Ref, _key_usage: Ref, _valid_issuers: Ref) -> Ref {
    core::ptr::null()
}

// Keep unused constants referenced cleanly.
const _: i32 = ERR_SEC_ITEM_NOT_FOUND + ERR_SEC_UNIMPLEMENTED;
const _: &cf::Class = &IDENTITY_CLASS;
