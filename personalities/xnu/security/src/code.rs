//! `SecCode*`, `SecStaticCode*`, `SecRequirement*`, `SecTask*`,
//! `SecAccessControl*`, `SecAccess*`, and `SecACL*` exports.

use crate::cf::{
    self, ACCESS_CLASS, ACCESS_CONTROL_CLASS, ACL_CLASS, CODE_CLASS, CfObjHeader, REQUIREMENT_CLASS, Ref,
    STATIC_CODE_CLASS, TASK_CLASS, id,
};
use core::ffi::c_void;
use poly_mac_security::code::{SecAccess, SecAccessControl, SecCode, SecRequirement, SecStaticCode, SecTask};
use poly_mac_security::error::{ERR_SEC_CS_UNSIGNED, ERR_SEC_PARAM, ERR_SEC_SUCCESS};

#[repr(C)]
pub struct CodeObj {
    pub h: CfObjHeader,
    pub code: SecCode,
}

#[repr(C)]
pub struct StaticCodeObj {
    pub h: CfObjHeader,
    pub code: SecStaticCode,
}

#[repr(C)]
pub struct RequirementObj {
    pub h: CfObjHeader,
    pub req: SecRequirement,
}

#[repr(C)]
pub struct TaskObj {
    pub h: CfObjHeader,
    pub task: SecTask,
}

#[repr(C)]
pub struct AccessControlObj {
    pub h: CfObjHeader,
    pub ac: SecAccessControl,
}

#[repr(C)]
pub struct AccessObj {
    pub h: CfObjHeader,
    pub access: SecAccess,
}

#[unsafe(no_mangle)]
pub extern "C" fn SecCodeCopySelf(_flags: u32, code_out: *mut Ref) -> i32 {
    if code_out.is_null() {
        return ERR_SEC_PARAM;
    }
    let obj = cf::box_obj(CodeObj { h: CfObjHeader::new(&CODE_CLASS, id::CODE), code: SecCode::copy_self() });
    // SAFETY: Valid caller out pointer.
    unsafe { *code_out = obj };
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecCodeCopyGuestWithAttributes(
    _host: Ref,
    _attributes: Ref,
    _flags: u32,
    guest_out: *mut Ref,
) -> i32 {
    SecCodeCopySelf(0, guest_out)
}

#[unsafe(no_mangle)]
pub extern "C" fn SecCodeCheckValidity(code_ref: Ref, _flags: u32, _req: Ref) -> i32 {
    if !cf::has_type(code_ref, id::CODE) {
        return ERR_SEC_CS_UNSIGNED;
    }
    // SAFETY: Type ID checked to be `CODE`.
    unsafe { (*(code_ref as *const CodeObj)).code.check_validity() }
}

#[unsafe(no_mangle)]
pub extern "C" fn SecCodeCopyDesignatedRequirement(_code: Ref, _flags: u32, req_out: *mut Ref) -> i32 {
    if req_out.is_null() {
        return ERR_SEC_PARAM;
    }
    let obj = cf::box_obj(RequirementObj {
        h: CfObjHeader::new(&REQUIREMENT_CLASS, id::REQUIREMENT),
        req: SecRequirement::new(""),
    });
    // SAFETY: Valid caller out pointer.
    unsafe { *req_out = obj };
    ERR_SEC_CS_UNSIGNED
}

#[unsafe(no_mangle)]
pub extern "C" fn SecCodeCopySigningInformation(_code: Ref, _flags: u32, info_out: *mut Ref) -> i32 {
    if info_out.is_null() {
        return ERR_SEC_PARAM;
    }
    // SAFETY: Valid caller out pointer.
    unsafe { *info_out = cf::cfdict_mutable() };
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecCodeSignerCreate(_parameters: Ref, _flags: u32, signer_out: *mut Ref) -> i32 {
    if signer_out.is_null() {
        return ERR_SEC_PARAM;
    }
    // SAFETY: Valid caller out pointer.
    unsafe { *signer_out = core::ptr::null() };
    ERR_SEC_CS_UNSIGNED
}

#[unsafe(no_mangle)]
pub extern "C" fn SecCodeSignerAddSignatureWithErrors(
    _signer: Ref,
    _code: Ref,
    _flags: u32,
    _errors_out: *mut Ref,
) -> i32 {
    ERR_SEC_CS_UNSIGNED
}

#[unsafe(no_mangle)]
pub extern "C" fn SecStaticCodeCreateWithPath(path: Ref, _flags: u32, static_code_out: *mut Ref) -> i32 {
    if static_code_out.is_null() {
        return ERR_SEC_PARAM;
    }
    let p = cf::url_path(path).unwrap_or_default();
    let obj = cf::box_obj(StaticCodeObj {
        h: CfObjHeader::new(&STATIC_CODE_CLASS, id::STATIC_CODE),
        code: SecStaticCode::with_path(&p),
    });
    // SAFETY: Valid caller out pointer.
    unsafe { *static_code_out = obj };
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecStaticCodeCheckValidity(static_code: Ref, _flags: u32, _req: Ref) -> i32 {
    if !cf::has_type(static_code, id::STATIC_CODE) {
        return ERR_SEC_CS_UNSIGNED;
    }
    // SAFETY: Type ID checked to be `STATIC_CODE`.
    unsafe { (*(static_code as *const StaticCodeObj)).code.check_validity() }
}

#[unsafe(no_mangle)]
pub extern "C" fn SecStaticCodeCheckValidityWithErrors(
    static_code: Ref,
    flags: u32,
    req: Ref,
    _errors_out: *mut Ref,
) -> i32 {
    SecStaticCodeCheckValidity(static_code, flags, req)
}

#[unsafe(no_mangle)]
pub extern "C" fn SecRequirementCreateWithString(text: Ref, _flags: u32, req_out: *mut Ref) -> i32 {
    if req_out.is_null() {
        return ERR_SEC_PARAM;
    }
    let s = cf::read_cfstring(text).unwrap_or_default();
    let obj = cf::box_obj(RequirementObj {
        h: CfObjHeader::new(&REQUIREMENT_CLASS, id::REQUIREMENT),
        req: SecRequirement::new(&s),
    });
    // SAFETY: Valid caller out pointer.
    unsafe { *req_out = obj };
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecRequirementCopyString(req_ref: Ref, _flags: u32, text_out: *mut Ref) -> i32 {
    if text_out.is_null() || !cf::has_type(req_ref, id::REQUIREMENT) {
        return ERR_SEC_PARAM;
    }
    // SAFETY: Type ID checked to be `REQUIREMENT`; out pointer is valid.
    unsafe {
        let s = (*(req_ref as *const RequirementObj)).req.as_str();
        *text_out = cf::cfstring(s);
    }
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecTaskCreateFromSelf(_allocator: Ref) -> Ref {
    cf::box_obj(TaskObj { h: CfObjHeader::new(&TASK_CLASS, id::TASK), task: SecTask::from_self() })
}

#[unsafe(no_mangle)]
pub extern "C" fn SecTaskCopySigningIdentifier(task_ref: Ref, error_out: *mut Ref) -> Ref {
    if !error_out.is_null() {
        // SAFETY: Caller passed a valid writable `CFErrorRef*`.
        unsafe { *error_out = core::ptr::null() };
    }
    if !cf::has_type(task_ref, id::TASK) {
        return core::ptr::null();
    }
    // SAFETY: Type ID checked to be `TASK`.
    let task = unsafe { &(*(task_ref as *const TaskObj)).task };
    match task.signing_identifier.as_deref() {
        Some(id) => cf::cfstring(id),
        None => core::ptr::null(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn SecTaskCopyValueForEntitlement(task_ref: Ref, entitlement: Ref, error_out: *mut Ref) -> Ref {
    if !error_out.is_null() {
        // SAFETY: Caller passed a valid writable `CFErrorRef*`.
        unsafe { *error_out = core::ptr::null() };
    }
    if !cf::has_type(task_ref, id::TASK) {
        return core::ptr::null();
    }
    let Some(key) = cf::read_cfstring(entitlement) else {
        return core::ptr::null();
    };
    // SAFETY: Type ID checked to be `TASK`.
    let task = unsafe { &(*(task_ref as *const TaskObj)).task };
    match task.entitlement(&key) {
        Some(val) => cf::cfstring(val),
        None => core::ptr::null(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn SecTaskGetCodeSignStatus(task_ref: Ref) -> u32 {
    if !cf::has_type(task_ref, id::TASK) {
        return 0;
    }
    // SAFETY: Type ID checked to be `TASK`.
    unsafe { (*(task_ref as *const TaskObj)).task.code_sign_status }
}

#[unsafe(no_mangle)]
pub extern "C" fn SecAccessControlCreateWithFlags(
    _allocator: Ref,
    protection: Ref,
    flags: u64,
    _error_out: *mut Ref,
) -> Ref {
    let prot = cf::read_cfstring(protection).unwrap_or_default();
    cf::box_obj(AccessControlObj {
        h: CfObjHeader::new(&ACCESS_CONTROL_CLASS, id::ACCESS_CONTROL),
        ac: SecAccessControl { protection: prot, flags },
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn SecAccessCreate(descriptor: Ref, _trusted_list: Ref, access_out: *mut Ref) -> i32 {
    if access_out.is_null() {
        return ERR_SEC_PARAM;
    }
    let desc = cf::read_cfstring(descriptor).unwrap_or_default();
    let obj = cf::box_obj(AccessObj {
        h: CfObjHeader::new(&ACCESS_CLASS, id::ACCESS),
        access: SecAccess { descriptor: desc, acls: alloc::vec::Vec::new() },
    });
    // SAFETY: Valid caller out pointer.
    unsafe { *access_out = obj };
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecAccessCopyACLList(_access: Ref, acl_list_out: *mut Ref) -> i32 {
    if acl_list_out.is_null() {
        return ERR_SEC_PARAM;
    }
    // SAFETY: Valid caller out pointer.
    unsafe { *acl_list_out = cf::cfarray(&[]) };
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecACLCopyContents(
    _acl: Ref,
    app_list_out: *mut Ref,
    desc_out: *mut Ref,
    prompt_out: *mut u32,
) -> i32 {
    if !app_list_out.is_null() {
        // SAFETY: Valid caller out pointer.
        unsafe { *app_list_out = cf::cfarray(&[]) };
    }
    if !desc_out.is_null() {
        // SAFETY: Valid caller out pointer.
        unsafe { *desc_out = cf::cfstring("") };
    }
    if !prompt_out.is_null() {
        // SAFETY: Valid caller out pointer.
        unsafe { *prompt_out = 0 };
    }
    ERR_SEC_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn SecACLSetContents(_acl: Ref, _app_list: Ref, _desc: Ref, _prompt: u32) -> i32 {
    ERR_SEC_SUCCESS
}

const _: &cf::Class = &ACL_CLASS;
const _: *const c_void = core::ptr::null();
