//! CFLocale (`<CoreFoundation/CFLocale.h>`) and related locale/calendar/time
//! zone string constants. Identifier parsing lives in `poly_cf::locale`.

use crate::base::{self, Header, Ref, Shared, id};
use crate::string::{self, ConstStr, cfstr};
use poly_cf::locale::{self, LocaleParts};

static IDENT_KEY: ConstStr = cfstr!("kCFLocaleIdentifierKey");
static LANG_KEY: ConstStr = cfstr!("kCFLocaleLanguageCodeKey");
static COUNTRY_KEY: ConstStr = cfstr!("kCFLocaleCountryCodeKey");
static SCRIPT_KEY: ConstStr = cfstr!("kCFLocaleScriptCodeKey");
static VARIANT_KEY: ConstStr = cfstr!("kCFLocaleVariantCodeKey");
static GREGORIAN_ID: ConstStr = cfstr!("gregorian");
static TZ_DID_CHANGE: ConstStr = cfstr!("NSSystemTimeZoneDidChangeNotification");

#[unsafe(no_mangle)]
pub static kCFLocaleIdentifier: Shared<ConstStr> = Shared(&IDENT_KEY);
#[unsafe(no_mangle)]
pub static kCFLocaleLanguageCode: Shared<ConstStr> = Shared(&LANG_KEY);
#[unsafe(no_mangle)]
pub static kCFLocaleCountryCode: Shared<ConstStr> = Shared(&COUNTRY_KEY);
#[unsafe(no_mangle)]
pub static kCFLocaleScriptCode: Shared<ConstStr> = Shared(&SCRIPT_KEY);
#[unsafe(no_mangle)]
pub static kCFLocaleVariantCode: Shared<ConstStr> = Shared(&VARIANT_KEY);
#[unsafe(no_mangle)]
pub static NSLocaleLanguageCode: Shared<ConstStr> = Shared(&LANG_KEY);
#[unsafe(no_mangle)]
pub static NSCalendarIdentifierGregorian: Shared<ConstStr> = Shared(&GREGORIAN_ID);
#[unsafe(no_mangle)]
pub static NSSystemTimeZoneDidChangeNotification: Shared<ConstStr> = Shared(&TZ_DID_CHANGE);

#[repr(C)]
pub struct Locale {
    h: Header,
    parts: LocaleParts,
    ident: Ref,
    values: Ref,
}

static CURRENT: crate::Global<Ref> = crate::Global::new(core::ptr::null());

fn get<'a>(cf: Ref) -> &'a Locale {
    if base::type_of(cf) != id::LOCALE {
        base::crash("not a CFLocale");
    }
    // SAFETY: verified type id is `LOCALE`.
    unsafe { &*(cf as *const Locale) }
}

fn make_locale(alloc: Ref, identifier: &str, immortal: bool) -> Ref {
    let parts = locale::parse_identifier(identifier);
    let ident = string::from_units(alloc, base::units_of(&parts.identifier), false);
    let values = crate::dict::dictionary(alloc, &[], &[], &crate::dict::TYPE_KEYS, &crate::dict::TYPE_VALUES, true);
    crate::dict::CFDictionarySetValue(values, string::constant(&IDENT_KEY), ident);
    if !parts.language.is_empty() {
        let v = string::from_units(alloc, base::units_of(&parts.language), false);
        crate::dict::CFDictionarySetValue(values, string::constant(&LANG_KEY), v);
        base::release(v);
    }
    if let Some(ref c) = parts.country {
        let v = string::from_units(alloc, base::units_of(c), false);
        crate::dict::CFDictionarySetValue(values, string::constant(&COUNTRY_KEY), v);
        base::release(v);
    }
    if let Some(ref s) = parts.script {
        let v = string::from_units(alloc, base::units_of(s), false);
        crate::dict::CFDictionarySetValue(values, string::constant(&SCRIPT_KEY), v);
        base::release(v);
    }
    if let Some(ref var) = parts.variant {
        let v = string::from_units(alloc, base::units_of(var), false);
        crate::dict::CFDictionarySetValue(values, string::constant(&VARIANT_KEY), v);
        base::release(v);
    }
    base::make(alloc, id::LOCALE, false, |mut h| {
        if immortal {
            h.info |= base::IMMORTAL;
        }
        Locale { h, parts, ident, values }
    }) as Ref
}

/// # Safety
/// The object's retain count reached zero.
pub unsafe fn destroy(cf: Ref) {
    let l = get(cf);
    let ident = l.ident;
    let values = l.values;
    // SAFETY: object was constructed by `base::make`.
    unsafe { base::destroy::<Locale>(cf) };
    base::release_opt(ident);
    base::release_opt(values);
}

pub fn equal(a: Ref, b: Ref) -> bool {
    get(a).parts.identifier == get(b).parts.identifier
}

#[unsafe(no_mangle)]
pub extern "C" fn CFLocaleGetTypeID() -> usize {
    id::LOCALE
}

#[unsafe(no_mangle)]
pub extern "C" fn CFLocaleCopyCurrent() -> Ref {
    // SAFETY: v0 is single-threaded.
    let cur = unsafe { CURRENT.get() };
    if cur.is_null() {
        *cur = make_locale(core::ptr::null(), "en_US", true);
    }
    base::retain(*cur)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFLocaleCreate(alloc: Ref, locale_identifier: Ref) -> Ref {
    if locale_identifier.is_null() {
        return CFLocaleCopyCurrent();
    }
    let id_str = string::text(locale_identifier);
    make_locale(alloc, &id_str, false)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFLocaleGetIdentifier(loc: Ref) -> Ref {
    get(loc).ident
}

#[unsafe(no_mangle)]
pub extern "C" fn CFLocaleGetValue(loc: Ref, key: Ref) -> Ref {
    if key.is_null() {
        return core::ptr::null();
    }
    crate::dict::lookup(get(loc).values, key).unwrap_or(core::ptr::null())
}
