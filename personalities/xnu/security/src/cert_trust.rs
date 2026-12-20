//! `SecCertificate*`, `SecPolicy*`, `SecTrust*`, and `SecCopyErrorMessageString`.

use crate::cf::{self, Boolean, CERT_CLASS, CFIndex, CFTypeID, CfObjHeader, POLICY_CLASS, Ref, TRUST_CLASS, id};
use alloc::vec::Vec;
use core::ffi::c_void;
use poly_mac_security::cert::SecCert;
use poly_mac_security::error::{ERR_SEC_CREATE_CHAIN_FAILED, ERR_SEC_PARAM, ERR_SEC_SUCCESS, error_message};
use poly_mac_security::trust::{Policy, Trust};

#[repr(C)]
pub struct CertObj {
    pub h: CfObjHeader,
    pub cert: SecCert,
}

#[repr(C)]
pub struct PolicyObj {
    pub h: CfObjHeader,
    pub policy: Policy,
}

#[repr(C)]
pub struct TrustObj {
    pub h: CfObjHeader,
    pub trust: Trust,
}

/// Read the underlying `SecCert` from a `SecCertificateRef`.
pub fn get_cert(cf: Ref) -> Option<&'static SecCert> {
    if !cf::has_type(cf, id::CERTIFICATE) {
        return None;
    }
    // SAFETY: Type ID checked to be `CERTIFICATE`.
    unsafe { Some(&(*(cf as *const CertObj)).cert) }
}

/// Allocate a new `SecCertificateRef` wrapping `cert`.
pub fn wrap_cert(cert: SecCert) -> Ref {
    cf::box_obj(CertObj { h: CfObjHeader::new(&CERT_CLASS, id::CERTIFICATE), cert })
}

#[unsafe(no_mangle)]
pub extern "C" fn SecCertificateGetTypeID() -> CFTypeID {
    id::CERTIFICATE
}

#[unsafe(no_mangle)]
pub extern "C" fn SecCertificateCreateWithData(_allocator: Ref, data: Ref) -> Ref {
    let Some(bytes) = cf::read_cfdata(data) else {
        return core::ptr::null();
    };
    let Ok(cert) = SecCert::parse(&bytes) else {
        return core::ptr::null();
    };
    wrap_cert(cert)
}

#[unsafe(no_mangle)]
pub extern "C" fn SecCertificateCopyData(certificate: Ref) -> Ref {
    let Some(cert) = get_cert(certificate) else {
        return core::ptr::null();
    };
    cf::cfdata(cert.der())
}

#[unsafe(no_mangle)]
pub extern "C" fn SecPolicyGetTypeID() -> CFTypeID {
    id::POLICY
}

#[unsafe(no_mangle)]
pub extern "C" fn SecPolicyCreateSSL(server: Boolean, hostname: Ref) -> Ref {
    let host = cf::read_cfstring(hostname);
    let policy = Policy::Ssl { hostname: host, server: server != 0 };
    cf::box_obj(PolicyObj { h: CfObjHeader::new(&POLICY_CLASS, id::POLICY), policy })
}

#[unsafe(no_mangle)]
pub extern "C" fn SecPolicyCreateBasicX509() -> Ref {
    cf::box_obj(PolicyObj { h: CfObjHeader::new(&POLICY_CLASS, id::POLICY), policy: Policy::BasicX509 })
}

#[unsafe(no_mangle)]
pub extern "C" fn SecPolicyCopyProperties(policy_ref: Ref) -> Ref {
    if !cf::has_type(policy_ref, id::POLICY) {
        return core::ptr::null();
    }
    // SAFETY: Type ID checked to be `POLICY`.
    let policy = unsafe { &(*(policy_ref as *const PolicyObj)).policy };
    let dict = cf::cfdict_mutable();
    let oid_key = &raw const crate::consts::kSecPolicyOid as *const Ref;
    // SAFETY: Exported static holds a valid CFStringRef.
    let key = unsafe { *oid_key };
    let val = cf::cfstring(policy.oid());
    // SAFETY: Valid mutable dictionary, key, and value.
    unsafe {
        cf::CFDictionarySetValue(dict, key, val);
        cf::CFRelease(val);
    }
    dict
}

#[unsafe(no_mangle)]
pub extern "C" fn SecTrustCreateWithCertificates(certificates: Ref, policies: Ref, trust_out: *mut Ref) -> i32 {
    if trust_out.is_null() {
        return ERR_SEC_PARAM;
    }
    // SAFETY: Caller passed a valid out pointer.
    unsafe { *trust_out = core::ptr::null() };

    let mut certs = Vec::new();
    if cf::has_type(certificates, id::CERTIFICATE) {
        if let Some(c) = get_cert(certificates) {
            certs.push(c.clone());
        }
    } else if !certificates.is_null() {
        // SAFETY: Valid CF object checked against CFArrayGetTypeID.
        unsafe {
            if cf::CFGetTypeID(certificates) == cf::CFArrayGetTypeID() {
                let count = cf::CFArrayGetCount(certificates);
                for i in 0..count {
                    let elem = cf::CFArrayGetValueAtIndex(certificates, i);
                    if let Some(c) = get_cert(elem) {
                        certs.push(c.clone());
                    }
                }
            }
        }
    }
    if certs.is_empty() {
        return ERR_SEC_PARAM;
    }

    let mut pols = Vec::new();
    if cf::has_type(policies, id::POLICY) {
        // SAFETY: Type ID checked to be `POLICY`.
        pols.push(unsafe { (*(policies as *const PolicyObj)).policy.clone() });
    } else if !policies.is_null() {
        // SAFETY: Valid CF object checked against CFArrayGetTypeID.
        unsafe {
            if cf::CFGetTypeID(policies) == cf::CFArrayGetTypeID() {
                let count = cf::CFArrayGetCount(policies);
                for i in 0..count {
                    let elem = cf::CFArrayGetValueAtIndex(policies, i);
                    if cf::has_type(elem, id::POLICY) {
                        pols.push((*(elem as *const PolicyObj)).policy.clone());
                    }
                }
            }
        }
    }
    if pols.is_empty() {
        pols.push(Policy::BasicX509);
    }

    let trust = Trust::new(certs, pols);
    let obj = cf::box_obj(TrustObj { h: CfObjHeader::new(&TRUST_CLASS, id::TRUST), trust });
    // SAFETY: Caller passed a valid out pointer.
    unsafe { *trust_out = obj };
    ERR_SEC_SUCCESS
}

unsafe extern "C" {
    fn time(tloc: *mut i64) -> i64;
}

fn current_unix_time() -> i64 {
    // SAFETY: `time(NULL)` is a plain C call with no preconditions.
    let now = unsafe { time(core::ptr::null_mut()) };
    if now < 0 { 0 } else { now }
}

#[unsafe(no_mangle)]
pub extern "C" fn SecTrustEvaluate(trust_ref: Ref, result_out: *mut u32) -> i32 {
    if !cf::has_type(trust_ref, id::TRUST) || result_out.is_null() {
        return ERR_SEC_PARAM;
    }
    // SAFETY: Type ID checked to be `TRUST`.
    let trust = unsafe { &(*(trust_ref as *const TrustObj)).trust };
    let ev = trust.evaluate(current_unix_time());
    // SAFETY: Caller passed a valid writable `SecTrustResultType*`.
    unsafe { *result_out = ev.result as u32 };
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecTrustEvaluateWithError(trust_ref: Ref, error_out: *mut Ref) -> Boolean {
    if !error_out.is_null() {
        // SAFETY: Caller passed a valid writable `CFErrorRef*`.
        unsafe { *error_out = core::ptr::null() };
    }
    if !cf::has_type(trust_ref, id::TRUST) {
        if !error_out.is_null() {
            // SAFETY: `kCFErrorDomainOSStatus` is exported by CoreFoundation.
            unsafe {
                *error_out = cf::CFErrorCreate(
                    core::ptr::null(),
                    cf::kCFErrorDomainOSStatus,
                    ERR_SEC_PARAM as CFIndex,
                    core::ptr::null(),
                );
            }
        }
        return 0;
    }
    // SAFETY: Type ID checked to be `TRUST`.
    let trust = unsafe { &(*(trust_ref as *const TrustObj)).trust };
    let ev = trust.evaluate(current_unix_time());
    if ev.status == ERR_SEC_SUCCESS {
        1
    } else {
        if !error_out.is_null() {
            // SAFETY: `kCFErrorDomainOSStatus` is exported by CoreFoundation.
            unsafe {
                *error_out = cf::CFErrorCreate(
                    core::ptr::null(),
                    cf::kCFErrorDomainOSStatus,
                    ev.status as CFIndex,
                    core::ptr::null(),
                );
            }
        }
        0
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn SecTrustCopyCertificateChain(trust_ref: Ref) -> Ref {
    if !cf::has_type(trust_ref, id::TRUST) {
        return core::ptr::null();
    }
    // SAFETY: Type ID checked to be `TRUST`.
    let trust = unsafe { &(*(trust_ref as *const TrustObj)).trust };
    let arr = cf::cfarray_mutable();
    for cert in &trust.certs {
        let obj = wrap_cert(cert.clone());
        // SAFETY: Valid mutable CFArray and retained object.
        unsafe {
            cf::CFArrayAppendValue(arr, obj);
            cf::CFRelease(obj);
        }
    }
    arr
}

#[unsafe(no_mangle)]
pub extern "C" fn SecTrustSettingsCopyCertificates(_domain: u32, certs_out: *mut Ref) -> i32 {
    if certs_out.is_null() {
        return ERR_SEC_PARAM;
    }
    // SAFETY: Caller passed a valid out pointer.
    unsafe { *certs_out = cf::cfarray(&[]) };
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecTrustSettingsCopyTrustSettings(_cert_ref: Ref, _domain: u32, settings_out: *mut Ref) -> i32 {
    if settings_out.is_null() {
        return ERR_SEC_PARAM;
    }
    // SAFETY: Caller passed a valid out pointer.
    unsafe { *settings_out = core::ptr::null() };
    ERR_SEC_CREATE_CHAIN_FAILED
}

#[unsafe(no_mangle)]
pub extern "C" fn SecCopyErrorMessageString(status: i32, _reserved: *mut c_void) -> Ref {
    let msg = error_message(status).unwrap_or("Unknown OSStatus error.");
    cf::cfstring(msg)
}

// Keep CFIndex referenced for clean builds when unused.
const _: CFIndex = 0;
