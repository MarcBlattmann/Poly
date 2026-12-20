//! CFError (`<CoreFoundation/CFError.h>`).

use crate::base::{self, CFIndex, Header, Ref, Shared, id};
use crate::string::{self, ConstStr, cfstr};

static DOMAIN_POSIX: ConstStr = cfstr!("NSPOSIXErrorDomain");
static DOMAIN_OSSTATUS: ConstStr = cfstr!("NSOSStatusErrorDomain");
static DOMAIN_MACH: ConstStr = cfstr!("NSMachErrorDomain");
static DOMAIN_COCOA: ConstStr = cfstr!("NSCocoaErrorDomain");
static DESC_KEY: ConstStr = cfstr!("NSDescription");
static LOC_DESC_KEY: ConstStr = cfstr!("NSLocalizedDescription");
static LOC_REASON_KEY: ConstStr = cfstr!("NSLocalizedFailureReason");
static LOC_RECOVERY_KEY: ConstStr = cfstr!("NSLocalizedRecoverySuggestion");
static UNDERLYING_KEY: ConstStr = cfstr!("NSUnderlyingError");

#[unsafe(no_mangle)]
pub static kCFErrorDomainPOSIX: Shared<ConstStr> = Shared(&DOMAIN_POSIX);
#[unsafe(no_mangle)]
pub static kCFErrorDomainOSStatus: Shared<ConstStr> = Shared(&DOMAIN_OSSTATUS);
#[unsafe(no_mangle)]
pub static kCFErrorDomainMach: Shared<ConstStr> = Shared(&DOMAIN_MACH);
#[unsafe(no_mangle)]
pub static kCFErrorDomainCocoa: Shared<ConstStr> = Shared(&DOMAIN_COCOA);
#[unsafe(no_mangle)]
pub static kCFErrorDescriptionKey: Shared<ConstStr> = Shared(&DESC_KEY);
#[unsafe(no_mangle)]
pub static kCFErrorLocalizedDescriptionKey: Shared<ConstStr> = Shared(&LOC_DESC_KEY);
#[unsafe(no_mangle)]
pub static kCFErrorLocalizedFailureReasonKey: Shared<ConstStr> = Shared(&LOC_REASON_KEY);
#[unsafe(no_mangle)]
pub static kCFErrorLocalizedRecoverySuggestionKey: Shared<ConstStr> = Shared(&LOC_RECOVERY_KEY);
#[unsafe(no_mangle)]
pub static kCFErrorUnderlyingErrorKey: Shared<ConstStr> = Shared(&UNDERLYING_KEY);

#[repr(C)]
pub struct Error {
    h: Header,
    domain: Ref,
    code: CFIndex,
    user_info: Ref,
}

fn get<'a>(cf: Ref) -> &'a Error {
    if base::type_of(cf) != id::ERROR {
        base::crash("not a CFError");
    }
    // SAFETY: verified type id is `ERROR`.
    unsafe { &*(cf as *const Error) }
}

/// # Safety
/// The object's retain count reached zero.
pub unsafe fn destroy(cf: Ref) {
    let e = get(cf);
    let domain = e.domain;
    let user_info = e.user_info;
    // SAFETY: object was constructed by `base::make`.
    unsafe { base::destroy::<Error>(cf) };
    base::release_opt(domain);
    base::release_opt(user_info);
}

pub fn equal(a: Ref, b: Ref) -> bool {
    let x = get(a);
    let y = get(b);
    x.code == y.code && base::equal(x.domain, y.domain) && base::equal(x.user_info, y.user_info)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFErrorGetTypeID() -> usize {
    id::ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn CFErrorCreate(alloc: Ref, domain: Ref, code: CFIndex, user_info: Ref) -> Ref {
    if domain.is_null() {
        return core::ptr::null();
    }
    let domain_copy = string::CFStringCreateCopy(alloc, domain);
    let info = if user_info.is_null() {
        crate::dict::dictionary(alloc, &[], &[], &crate::dict::TYPE_KEYS, &crate::dict::TYPE_VALUES, false)
    } else {
        crate::dict::CFDictionaryCreateCopy(alloc, user_info)
    };
    base::make(alloc, id::ERROR, false, |h| Error { h, domain: domain_copy, code, user_info: info }) as Ref
}

/// # Safety
/// `keys` and `values` hold `num_user_info_values` pointers when non-zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn CFErrorCreateWithUserInfoKeysAndValues(
    alloc: Ref,
    domain: Ref,
    code: CFIndex,
    keys: *const Ref,
    values: *const Ref,
    num_user_info_values: CFIndex,
) -> Ref {
    // SAFETY: caller guarantees readable arrays of `num_user_info_values` pointers.
    let info = unsafe {
        crate::dict::CFDictionaryCreate(
            alloc,
            keys,
            values,
            num_user_info_values,
            &crate::dict::kCFTypeDictionaryKeyCallBacks,
            &crate::dict::kCFTypeDictionaryValueCallBacks,
        )
    };
    let err = CFErrorCreate(alloc, domain, code, info);
    base::release_opt(info);
    err
}

#[unsafe(no_mangle)]
pub extern "C" fn CFErrorGetDomain(err: Ref) -> Ref {
    get(err).domain
}

#[unsafe(no_mangle)]
pub extern "C" fn CFErrorGetCode(err: Ref) -> CFIndex {
    get(err).code
}

#[unsafe(no_mangle)]
pub extern "C" fn CFErrorCopyUserInfo(err: Ref) -> Ref {
    base::retain(get(err).user_info)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFErrorCopyDescription(err: Ref) -> Ref {
    let e = get(err);
    if let Some(v) = crate::dict::lookup(e.user_info, string::constant(&LOC_DESC_KEY)) {
        return base::retain(v);
    }
    if let Some(v) = crate::dict::lookup(e.user_info, string::constant(&DESC_KEY)) {
        return base::retain(v);
    }
    let dom = string::text(e.domain);
    let msg = alloc::format!("The operation couldn\u{2019}t be completed. ({dom} error {}.)", e.code);
    string::from_str(&msg)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFErrorCopyFailureReason(err: Ref) -> Ref {
    let e = get(err);
    crate::dict::lookup(e.user_info, string::constant(&LOC_REASON_KEY)).map_or(core::ptr::null(), base::retain)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFErrorCopyRecoverySuggestion(err: Ref) -> Ref {
    let e = get(err);
    crate::dict::lookup(e.user_info, string::constant(&LOC_RECOVERY_KEY)).map_or(core::ptr::null(), base::retain)
}
