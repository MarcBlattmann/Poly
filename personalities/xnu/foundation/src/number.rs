//! `NSValue`, `NSNumber`, `NSNull`, `NSDate`, `NSURL`, and `NSUUID` (bridged
//! to CoreFoundation `CFNumber`/`CFBoolean`/`CFNull`/`CFDate`/`CFURL`).

use crate::objc_class::{
    self, ClassObj, cf_copy_self, cf_hash, cf_is_equal, cf_release, cf_retain, cf_retain_count, define_class, m,
};
use crate::string;
use crate::sys::{self, Ref};
use core::ffi::{c_char, c_void};

// ---- NSValue ---------------------------------------------------------------

#[repr(C)]
struct ValueObj {
    isa: *const ClassObj,
    ptr: u64,
}

extern "C" fn cv_nonretained(cls: u64, _cmd: u64, obj: u64) -> u64 {
    // SAFETY: allocate `NSValue` instance (size 16).
    let v = unsafe { sys::class_createInstance(cls, 0) };
    // SAFETY: valid `ValueObj`.
    unsafe { (*(v as *mut ValueObj)).ptr = obj };
    objc_class::autorelease(v)
}

extern "C" fn iv_nonretained(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `ValueObj`.
    unsafe { (*(this as *const ValueObj)).ptr }
}

pub mod value {
    use super::*;
    define_class! {
        name: "NSValue",
        class_sym: "OBJC_CLASS_$_NSValue",
        meta_sym: "OBJC_METACLASS_$_NSValue",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 16,
        instance_methods: [
            m!("nonretainedObjectValue", "@16@0:8", iv_nonretained),
            m!("pointerValue", "^v16@0:8", iv_nonretained),
        ],
        class_methods: [
            m!("valueWithNonretainedObject:", "@24@0:8@16", cv_nonretained),
            m!("valueWithPointer:", "@24@0:8r^v16", cv_nonretained),
        ]
    }
}

// ---- NSNumber --------------------------------------------------------------

pub fn number_with_i64_owned(v: i64) -> u64 {
    // SAFETY: `v` lives on stack for the call.
    unsafe { sys::CFNumberCreate(core::ptr::null(), sys::K_CF_NUMBER_SINT64_TYPE, (&raw const v).cast()) as u64 }
}

pub fn number_with_u64_owned(v: u64) -> u64 {
    let signed = v as i64;
    number_with_i64_owned(signed)
}

extern "C" fn cn_bool(_cls: u64, _cmd: u64, v: i8) -> u64 {
    // Spec: `@YES == kCFBooleanTrue`, `@NO == kCFBooleanFalse`.
    // SAFETY: exported immortal CFBoolean singletons.
    unsafe { if v != 0 { sys::kCFBooleanTrue as u64 } else { sys::kCFBooleanFalse as u64 } }
}

extern "C" fn cn_char(_cls: u64, _cmd: u64, v: i8) -> u64 {
    // SAFETY: valid stack value.
    let cf = unsafe { sys::CFNumberCreate(core::ptr::null(), sys::K_CF_NUMBER_SINT8_TYPE, (&raw const v).cast()) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn cn_short(_cls: u64, _cmd: u64, v: i16) -> u64 {
    // SAFETY: valid stack value.
    let cf = unsafe { sys::CFNumberCreate(core::ptr::null(), sys::K_CF_NUMBER_SINT16_TYPE, (&raw const v).cast()) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn cn_int(_cls: u64, _cmd: u64, v: i32) -> u64 {
    // SAFETY: valid stack value.
    let cf = unsafe { sys::CFNumberCreate(core::ptr::null(), sys::K_CF_NUMBER_SINT32_TYPE, (&raw const v).cast()) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn cn_uint(_cls: u64, _cmd: u64, v: u32) -> u64 {
    let wide = i64::from(v);
    objc_class::autorelease(number_with_i64_owned(wide))
}

extern "C" fn cn_long_long(_cls: u64, _cmd: u64, v: i64) -> u64 {
    objc_class::autorelease(number_with_i64_owned(v))
}

extern "C" fn cn_float(_cls: u64, _cmd: u64, v: f32) -> u64 {
    // SAFETY: valid stack value.
    let cf = unsafe { sys::CFNumberCreate(core::ptr::null(), sys::K_CF_NUMBER_FLOAT32_TYPE, (&raw const v).cast()) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn cn_double(_cls: u64, _cmd: u64, v: f64) -> u64 {
    // SAFETY: valid stack value.
    let cf = unsafe { sys::CFNumberCreate(core::ptr::null(), sys::K_CF_NUMBER_FLOAT64_TYPE, (&raw const v).cast()) };
    objc_class::autorelease(cf as u64)
}

fn is_cf_bool(this: u64) -> bool {
    // SAFETY: `this` is a valid CFNumber or CFBoolean.
    unsafe { sys::CFGetTypeID(this as Ref) == sys::CF_ID_BOOLEAN }
}

fn read_i64(this: u64) -> i64 {
    if is_cf_bool(this) {
        // SAFETY: `this` is a CFBoolean.
        return i64::from(unsafe { sys::CFBooleanGetValue(this as Ref) != 0 });
    }
    let mut v = 0i64;
    // SAFETY: `v` is a valid 8-byte out buffer.
    unsafe { sys::CFNumberGetValue(this as Ref, sys::K_CF_NUMBER_SINT64_TYPE, (&raw mut v).cast::<c_void>()) };
    v
}

fn read_f64(this: u64) -> f64 {
    if is_cf_bool(this) {
        // SAFETY: `this` is a CFBoolean.
        return if unsafe { sys::CFBooleanGetValue(this as Ref) != 0 } { 1.0 } else { 0.0 };
    }
    let mut v = 0.0f64;
    // SAFETY: `v` is a valid 8-byte out buffer.
    unsafe { sys::CFNumberGetValue(this as Ref, sys::K_CF_NUMBER_FLOAT64_TYPE, (&raw mut v).cast::<c_void>()) };
    v
}

extern "C" fn in_char(this: u64, _cmd: u64) -> i8 {
    read_i64(this) as i8
}
extern "C" fn in_bool(this: u64, _cmd: u64) -> i8 {
    i8::from(read_f64(this) != 0.0)
}
extern "C" fn in_int(this: u64, _cmd: u64) -> i32 {
    read_i64(this) as i32
}
extern "C" fn in_long_long(this: u64, _cmd: u64) -> i64 {
    read_i64(this)
}
extern "C" fn in_ulong_long(this: u64, _cmd: u64) -> u64 {
    read_i64(this) as u64
}
extern "C" fn in_double(this: u64, _cmd: u64) -> f64 {
    read_f64(this)
}
extern "C" fn in_float(this: u64, _cmd: u64) -> f32 {
    read_f64(this) as f32
}

extern "C" fn in_objc_type(this: u64, _cmd: u64) -> *const c_char {
    if is_cf_bool(this) {
        return c"c".as_ptr();
    }
    // SAFETY: `this` is a CFNumber.
    let t = unsafe { sys::CFNumberGetType(this as Ref) };
    match t {
        sys::K_CF_NUMBER_SINT8_TYPE | sys::K_CF_NUMBER_CHAR_TYPE => c"c".as_ptr(),
        sys::K_CF_NUMBER_SINT16_TYPE | sys::K_CF_NUMBER_SHORT_TYPE => c"s".as_ptr(),
        sys::K_CF_NUMBER_SINT32_TYPE | sys::K_CF_NUMBER_INT_TYPE => c"i".as_ptr(),
        sys::K_CF_NUMBER_FLOAT32_TYPE | sys::K_CF_NUMBER_FLOAT_TYPE => c"f".as_ptr(),
        sys::K_CF_NUMBER_FLOAT64_TYPE | sys::K_CF_NUMBER_DOUBLE_TYPE => c"d".as_ptr(),
        _ => c"q".as_ptr(),
    }
}

extern "C" fn in_string_value(this: u64, _cmd: u64) -> u64 {
    if is_cf_bool(this) {
        return string::from_rust_str(if read_i64(this) != 0 { "1" } else { "0" });
    }
    // SAFETY: `this` is a CFNumber.
    let t = unsafe { sys::CFNumberGetType(this as Ref) };
    let text = if t == sys::K_CF_NUMBER_FLOAT32_TYPE
        || t == sys::K_CF_NUMBER_FLOAT64_TYPE
        || t == sys::K_CF_NUMBER_FLOAT_TYPE
        || t == sys::K_CF_NUMBER_DOUBLE_TYPE
    {
        alloc::format!("{}", read_f64(this))
    } else {
        alloc::format!("{}", read_i64(this))
    };
    string::from_rust_str(&text)
}

extern "C" fn in_compare(this: u64, _cmd: u64, other: u64) -> isize {
    if is_cf_bool(this) || is_cf_bool(other) {
        let a = read_f64(this);
        let b = read_f64(other);
        return if a < b {
            -1
        } else if a > b {
            1
        } else {
            0
        };
    }
    // SAFETY: both are CFNumbers.
    unsafe { sys::CFNumberCompare(this as Ref, other as Ref, core::ptr::null_mut()) }
}

extern "C" fn in_is_equal(this: u64, _cmd: u64, other: u64) -> i8 {
    if this == other {
        return 1;
    }
    if other == 0 {
        return 0;
    }
    // SAFETY: check whether `other` is CFNumber or CFBoolean.
    let ot = unsafe { sys::CFGetTypeID(other as Ref) };
    if ot != sys::CF_ID_NUMBER && ot != sys::CF_ID_BOOLEAN {
        return 0;
    }
    // Spec: `[@(NAN) isEqual:@(NAN)]` is `YES`.
    let a = read_f64(this);
    let b = read_f64(other);
    if a.is_nan() && b.is_nan() {
        return 1;
    }
    // SAFETY: CFEqual compares numbers and booleans by numeric value.
    unsafe { i8::from(sys::CFEqual(this as Ref, other as Ref) != 0) }
}

define_class! {
    name: "NSNumber",
    class_sym: "OBJC_CLASS_$_NSNumber",
    meta_sym: "OBJC_METACLASS_$_NSNumber",
    class_ident: NUMBER_CLASS,
    meta_ident: NUMBER_META,
    super_class: &raw const value::CLASS.0,
    super_meta: &raw const value::META.0,
    instance_size: 48,
    instance_methods: [
        m!("retain", "@16@0:8", cf_retain),
        m!("release", "Vv16@0:8", cf_release),
        m!("retainCount", "Q16@0:8", cf_retain_count),
        m!("hash", "Q16@0:8", cf_hash),
        m!("isEqual:", "c24@0:8@16", in_is_equal),
        m!("isEqualToNumber:", "c24@0:8@16", in_is_equal),
        m!("copyWithZone:", "@24@0:8^{_NSZone=}16", cf_copy_self),
        m!("compare:", "q24@0:8@16", in_compare),
        m!("charValue", "c16@0:8", in_char),
        m!("unsignedCharValue", "C16@0:8", in_char),
        m!("boolValue", "c16@0:8", in_bool),
        m!("shortValue", "s16@0:8", in_int),
        m!("unsignedShortValue", "S16@0:8", in_int),
        m!("intValue", "i16@0:8", in_int),
        m!("unsignedIntValue", "I16@0:8", in_int),
        m!("integerValue", "q16@0:8", in_long_long),
        m!("unsignedIntegerValue", "Q16@0:8", in_ulong_long),
        m!("longValue", "q16@0:8", in_long_long),
        m!("unsignedLongValue", "Q16@0:8", in_ulong_long),
        m!("longLongValue", "q16@0:8", in_long_long),
        m!("unsignedLongLongValue", "Q16@0:8", in_ulong_long),
        m!("floatValue", "f16@0:8", in_float),
        m!("doubleValue", "d16@0:8", in_double),
        m!("objCType", "r*16@0:8", in_objc_type),
        m!("stringValue", "@16@0:8", in_string_value),
        m!("description", "@16@0:8", in_string_value),
    ],
    class_methods: [
        m!("numberWithBool:", "@20@0:8c16", cn_bool),
        m!("numberWithChar:", "@20@0:8c16", cn_char),
        m!("numberWithShort:", "@20@0:8s16", cn_short),
        m!("numberWithInt:", "@20@0:8i16", cn_int),
        m!("numberWithUnsignedInt:", "@20@0:8I16", cn_uint),
        m!("numberWithInteger:", "@24@0:8q16", cn_long_long),
        m!("numberWithUnsignedInteger:", "@24@0:8Q16", cn_long_long),
        m!("numberWithLong:", "@24@0:8q16", cn_long_long),
        m!("numberWithLongLong:", "@24@0:8q16", cn_long_long),
        m!("numberWithUnsignedLongLong:", "@24@0:8Q16", cn_long_long),
        m!("numberWithFloat:", "@20@0:8f16", cn_float),
        m!("numberWithDouble:", "@24@0:8d16", cn_double),
    ]
}

// ---- NSNull ----------------------------------------------------------------

extern "C" fn cnull_null(_cls: u64, _cmd: u64) -> u64 {
    // SAFETY: exported immortal `kCFNull` singleton.
    unsafe { sys::kCFNull as u64 }
}

extern "C" fn inull_desc(_this: u64, _cmd: u64) -> u64 {
    string::from_rust_str("<null>")
}

pub mod null {
    use super::*;
    define_class! {
        name: "NSNull",
        class_sym: "OBJC_CLASS_$_NSNull",
        meta_sym: "OBJC_METACLASS_$_NSNull",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 32,
        instance_methods: [
            m!("retain", "@16@0:8", cf_retain),
            m!("release", "Vv16@0:8", cf_release),
            m!("retainCount", "Q16@0:8", cf_retain_count),
            m!("hash", "Q16@0:8", cf_hash),
            m!("isEqual:", "c24@0:8@16", cf_is_equal),
            m!("copyWithZone:", "@24@0:8^{_NSZone=}16", cf_copy_self),
            m!("description", "@16@0:8", inull_desc),
        ],
        class_methods: [
            m!("null", "@16@0:8", cnull_null),
        ]
    }
}

// ---- NSDate ----------------------------------------------------------------

const APPLE_UNIX_EPOCH_DELTA: f64 = 978_307_200.0;

extern "C" fn cdate_now(_cls: u64, _cmd: u64) -> u64 {
    // SAFETY: plain CF call.
    let now = unsafe { sys::CFAbsoluteTimeGetCurrent() };
    cdate_since_ref(_cls, _cmd, now)
}

extern "C" fn cdate_since_now(_cls: u64, _cmd: u64, secs: f64) -> u64 {
    // SAFETY: plain CF call.
    let now = unsafe { sys::CFAbsoluteTimeGetCurrent() };
    cdate_since_ref(_cls, _cmd, now + secs)
}

extern "C" fn cdate_since_ref(_cls: u64, _cmd: u64, ti: f64) -> u64 {
    // SAFETY: plain CF call.
    let cf = unsafe { sys::CFDateCreate(core::ptr::null(), ti) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn cdate_since_1970(_cls: u64, _cmd: u64, secs: f64) -> u64 {
    cdate_since_ref(_cls, _cmd, secs - APPLE_UNIX_EPOCH_DELTA)
}

extern "C" fn cdate_distant_future(_cls: u64, _cmd: u64) -> u64 {
    cdate_since_ref(_cls, _cmd, 63_113_904_000.0)
}

extern "C" fn cdate_distant_past(_cls: u64, _cmd: u64) -> u64 {
    cdate_since_ref(_cls, _cmd, -63_114_076_800.0)
}

extern "C" fn cdate_ti_since_ref(_cls: u64, _cmd: u64) -> f64 {
    // SAFETY: plain CF call.
    unsafe { sys::CFAbsoluteTimeGetCurrent() }
}

extern "C" fn cdate_with_ti_since_date(_cls: u64, _cmd: u64, secs: f64, other: u64) -> u64 {
    let base = if other == 0 { 0.0 } else { idate_since_ref(other, _cmd) };
    cdate_since_ref(_cls, _cmd, base + secs)
}

extern "C" fn idate_since_ref(this: u64, _cmd: u64) -> f64 {
    // SAFETY: `this` is a valid CFDate.
    unsafe { sys::CFDateGetAbsoluteTime(this as Ref) }
}

extern "C" fn idate_since_1970(this: u64, _cmd: u64) -> f64 {
    idate_since_ref(this, _cmd) + APPLE_UNIX_EPOCH_DELTA
}

extern "C" fn idate_since_now(this: u64, _cmd: u64) -> f64 {
    // SAFETY: plain CF call.
    let now = unsafe { sys::CFAbsoluteTimeGetCurrent() };
    idate_since_ref(this, _cmd) - now
}

extern "C" fn idate_since_date(this: u64, _cmd: u64, other: u64) -> f64 {
    idate_since_ref(this, _cmd) - idate_since_ref(other, _cmd)
}

extern "C" fn idate_adding(this: u64, _cmd: u64, secs: f64) -> u64 {
    cdate_since_ref(0, _cmd, idate_since_ref(this, _cmd) + secs)
}

extern "C" fn idate_compare(this: u64, _cmd: u64, other: u64) -> i64 {
    let a = idate_since_ref(this, _cmd);
    let b = if other == 0 { 0.0 } else { idate_since_ref(other, _cmd) };
    if a < b {
        -1
    } else if a > b {
        1
    } else {
        0
    }
}

extern "C" fn idate_earlier(this: u64, _cmd: u64, other: u64) -> u64 {
    if other == 0 || idate_compare(this, _cmd, other) <= 0 { this } else { other }
}

extern "C" fn idate_later(this: u64, _cmd: u64, other: u64) -> u64 {
    if other == 0 || idate_compare(this, _cmd, other) >= 0 { this } else { other }
}

extern "C" fn idate_is_equal_to_date(this: u64, _cmd: u64, other: u64) -> i8 {
    i8::from(other != 0 && idate_since_ref(this, _cmd) == idate_since_ref(other, _cmd))
}

pub mod date {
    use super::*;
    define_class! {
        name: "NSDate",
        class_sym: "OBJC_CLASS_$_NSDate",
        meta_sym: "OBJC_METACLASS_$_NSDate",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 40,
        instance_methods: [
            m!("retain", "@16@0:8", cf_retain),
            m!("release", "Vv16@0:8", cf_release),
            m!("retainCount", "Q16@0:8", cf_retain_count),
            m!("hash", "Q16@0:8", cf_hash),
            m!("isEqual:", "c24@0:8@16", cf_is_equal),
            m!("isEqualToDate:", "c24@0:8@16", idate_is_equal_to_date),
            m!("copyWithZone:", "@24@0:8^{_NSZone=}16", cf_copy_self),
            m!("timeIntervalSinceReferenceDate", "d16@0:8", idate_since_ref),
            m!("timeIntervalSince1970", "d16@0:8", idate_since_1970),
            m!("timeIntervalSinceNow", "d16@0:8", idate_since_now),
            m!("timeIntervalSinceDate:", "d24@0:8@16", idate_since_date),
            m!("dateByAddingTimeInterval:", "@24@0:8d16", idate_adding),
            m!("compare:", "q24@0:8@16", idate_compare),
            m!("earlierDate:", "@24@0:8@16", idate_earlier),
            m!("laterDate:", "@24@0:8@16", idate_later),
        ],
        class_methods: [
            m!("date", "@16@0:8", cdate_now),
            m!("distantFuture", "@16@0:8", cdate_distant_future),
            m!("distantPast", "@16@0:8", cdate_distant_past),
            m!("dateWithTimeIntervalSinceNow:", "@24@0:8d16", cdate_since_now),
            m!("dateWithTimeIntervalSince1970:", "@24@0:8d16", cdate_since_1970),
            m!("dateWithTimeIntervalSinceReferenceDate:", "@24@0:8d16", cdate_since_ref),
            m!("dateWithTimeInterval:sinceDate:", "@32@0:8d16@24", cdate_with_ti_since_date),
            m!("timeIntervalSinceReferenceDate", "d16@0:8", cdate_ti_since_ref),
        ]
    }
}

// ---- NSURL -----------------------------------------------------------------

pub fn file_url_owned(path: &str, is_dir: bool) -> u64 {
    let ps = string::from_rust_str_owned(path);
    // SAFETY: valid CFString path.
    let url = unsafe {
        sys::CFURLCreateWithFileSystemPath(
            core::ptr::null(),
            ps as Ref,
            sys::K_CF_URL_POSIX_PATH_STYLE,
            u8::from(is_dir),
        )
    };
    objc_class::release(ps);
    url as u64
}

extern "C" fn curl_file_url(_cls: u64, _cmd: u64, path: u64) -> u64 {
    if path == 0 {
        return 0;
    }
    // SAFETY: valid CFString.
    let cf = unsafe {
        sys::CFURLCreateWithFileSystemPath(core::ptr::null(), path as Ref, sys::K_CF_URL_POSIX_PATH_STYLE, 0)
    };
    objc_class::autorelease(cf as u64)
}

extern "C" fn curl_file_url_is_dir(_cls: u64, _cmd: u64, path: u64, is_dir: i8) -> u64 {
    if path == 0 {
        return 0;
    }
    // SAFETY: valid CFString.
    let cf = unsafe {
        sys::CFURLCreateWithFileSystemPath(
            core::ptr::null(),
            path as Ref,
            sys::K_CF_URL_POSIX_PATH_STYLE,
            u8::from(is_dir != 0),
        )
    };
    objc_class::autorelease(cf as u64)
}

extern "C" fn curl_file_url_fsrep(_cls: u64, _cmd: u64, rep: *const i8, is_dir: i8, _rel: u64) -> u64 {
    if rep.is_null() {
        return 0;
    }
    // SAFETY: NUL-terminated C string from caller.
    let s = unsafe { core::ffi::CStr::from_ptr(rep) }.to_string_lossy();
    objc_class::autorelease(file_url_owned(&s, is_dir != 0))
}

extern "C" fn curl_with_string(_cls: u64, _cmd: u64, s: u64) -> u64 {
    if s == 0 {
        return 0;
    }
    // SAFETY: valid CFString.
    let cf = unsafe { sys::CFURLCreateWithString(core::ptr::null(), s as Ref, core::ptr::null()) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn iurl_init_file_url(this: u64, _cmd: u64, path: u64) -> u64 {
    objc_class::release(this);
    if path == 0 {
        return 0;
    }
    // SAFETY: valid CFString.
    unsafe {
        sys::CFURLCreateWithFileSystemPath(core::ptr::null(), path as Ref, sys::K_CF_URL_POSIX_PATH_STYLE, 0) as u64
    }
}

extern "C" fn iurl_init_file_url_is_dir(this: u64, _cmd: u64, path: u64, is_dir: i8) -> u64 {
    objc_class::release(this);
    if path == 0 {
        return 0;
    }
    // SAFETY: valid CFString.
    unsafe {
        sys::CFURLCreateWithFileSystemPath(
            core::ptr::null(),
            path as Ref,
            sys::K_CF_URL_POSIX_PATH_STYLE,
            u8::from(is_dir != 0),
        ) as u64
    }
}

extern "C" fn iurl_init_with_string(this: u64, _cmd: u64, s: u64) -> u64 {
    objc_class::release(this);
    if s == 0 {
        return 0;
    }
    // SAFETY: valid CFString.
    unsafe { sys::CFURLCreateWithString(core::ptr::null(), s as Ref, core::ptr::null()) as u64 }
}

extern "C" fn iurl_path(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid CFURL.
    let cf = unsafe { sys::CFURLCopyFileSystemPath(this as Ref, sys::K_CF_URL_POSIX_PATH_STYLE) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn iurl_fs_rep(this: u64, _cmd: u64) -> *const i8 {
    let p = iurl_path(this, _cmd);
    if p == 0 {
        return c"".as_ptr();
    }
    let s = string::to_rust_string(p);
    let owned = string::from_rust_str(&s);
    let sel = objc_class::sel(b"UTF8String\0");
    objc_class::send0(owned, sel) as *const i8
}

extern "C" fn iurl_abs_string(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid CFURL.
    unsafe { sys::CFURLGetString(this as Ref) as u64 }
}

extern "C" fn iurl_self(this: u64, _cmd: u64) -> u64 {
    this
}

extern "C" fn iurl_scheme(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid CFURL.
    let cf = unsafe { sys::CFURLCopyScheme(this as Ref) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn iurl_is_file_url(this: u64, _cmd: u64) -> i8 {
    // SAFETY: valid CFURL.
    let scheme = unsafe { sys::CFURLCopyScheme(this as Ref) };
    if scheme.is_null() {
        return 0;
    }
    let s = string::to_rust_string(scheme as u64);
    // SAFETY: release owned CFString.
    unsafe { sys::CFRelease(scheme) };
    i8::from(s.eq_ignore_ascii_case("file"))
}

extern "C" fn iurl_appending_component(this: u64, _cmd: u64, comp: u64) -> u64 {
    iurl_appending_component_dir(this, _cmd, comp, 0)
}

extern "C" fn iurl_appending_component_dir(this: u64, _cmd: u64, comp: u64, is_dir: i8) -> u64 {
    let base = string::to_rust_string(iurl_path(this, 0));
    let c = string::to_rust_string(comp);
    let joined = poly_foundation::path::string_by_appending_path_component(&base, &c);
    objc_class::autorelease(file_url_owned(&joined, is_dir != 0))
}

extern "C" fn iurl_deleting_last(this: u64, _cmd: u64) -> u64 {
    let base = string::to_rust_string(iurl_path(this, 0));
    let parent = poly_foundation::path::string_by_deleting_last_path_component(&base);
    objc_class::autorelease(file_url_owned(&parent, true))
}

extern "C" fn iurl_last_component(this: u64, _cmd: u64) -> u64 {
    let base = string::to_rust_string(iurl_path(this, 0));
    string::from_rust_str(poly_foundation::path::last_path_component(&base))
}

extern "C" fn iurl_path_extension(this: u64, _cmd: u64) -> u64 {
    let base = string::to_rust_string(iurl_path(this, 0));
    string::from_rust_str(poly_foundation::path::path_extension(&base))
}

extern "C" fn iurl_standardized(this: u64, _cmd: u64) -> u64 {
    let base = string::to_rust_string(iurl_path(this, 0));
    let std = poly_foundation::path::string_by_standardizing_path(&base, &crate::functions::home_dir_string());
    objc_class::autorelease(file_url_owned(&std, false))
}

extern "C" fn iurl_get_resource_value(this: u64, _cmd: u64, out_val: *mut u64, key: u64, out_err: *mut u64) -> i8 {
    if !out_err.is_null() {
        // SAFETY: caller passed optional `NSError **` out pointer.
        unsafe { *out_err = 0 };
    }
    let path = string::to_rust_string(iurl_path(this, 0));
    let key_s = if key != 0 { string::to_rust_string(key) } else { alloc::string::String::new() };
    let stat = crate::file_manager::stat_path(&path);
    let val: u64 = match key_s.as_str() {
        "NSURLIsDirectoryKey" => {
            let is_dir = stat.is_some_and(|(m, _)| m & sys::S_IFMT == sys::S_IFDIR);
            // SAFETY: `kCFBooleanTrue`/`kCFBooleanFalse` are immortal singletons.
            unsafe { (if is_dir { sys::kCFBooleanTrue } else { sys::kCFBooleanFalse }) as u64 }
        }
        "NSURLIsRegularFileKey" => {
            let is_reg = stat.is_some_and(|(m, _)| m & sys::S_IFMT == sys::S_IFREG);
            // SAFETY: immortal CFBoolean singletons.
            unsafe { (if is_reg { sys::kCFBooleanTrue } else { sys::kCFBooleanFalse }) as u64 }
        }
        "NSURLIsSymbolicLinkKey"
        | "NSURLIsPackageKey"
        | "NSURLIsHiddenKey"
        | "NSURLIsExcludedFromBackupKey"
        | "NSURLVolumeIsReadOnlyKey"
        | "NSURLVolumeIsRemovableKey"
        | "NSURLVolumeIsEjectableKey" => {
            // SAFETY: immortal CFBooleanFalse.
            unsafe { sys::kCFBooleanFalse as u64 }
        }
        "NSURLIsReadableKey" | "NSURLIsWritableKey" | "NSURLVolumeIsLocalKey" | "NSURLVolumeIsInternalKey" => {
            // SAFETY: immortal CFBooleanTrue.
            unsafe { sys::kCFBooleanTrue as u64 }
        }
        "NSURLFileSizeKey" | "NSURLTotalFileSizeKey" => {
            let sz = stat.map_or(0, |(_, s)| s);
            objc_class::autorelease(number_with_u64_owned(sz))
        }
        "NSURLNameKey" | "NSURLLocalizedNameKey" => {
            string::from_rust_str(poly_foundation::path::last_path_component(&path))
        }
        "NSURLPathKey" => string::from_rust_str(&path),
        "NSURLParentDirectoryURLKey" => iurl_deleting_last(this, 0),
        _ => 0,
    };
    if !out_val.is_null() {
        // SAFETY: caller passed writable `id *` out pointer.
        unsafe { *out_val = val };
    }
    1
}

extern "C" fn iurl_set_resource_value(_this: u64, _cmd: u64, _val: u64, _key: u64, out_err: *mut u64) -> i8 {
    if !out_err.is_null() {
        // SAFETY: caller passed optional `NSError **` out pointer.
        unsafe { *out_err = 0 };
    }
    1
}

extern "C" fn iurl_set_resource_values(_this: u64, _cmd: u64, _vals: u64, out_err: *mut u64) -> i8 {
    if !out_err.is_null() {
        // SAFETY: caller passed optional `NSError **` out pointer.
        unsafe { *out_err = 0 };
    }
    1
}

extern "C" fn iurl_resource_values(this: u64, _cmd: u64, keys: u64, out_err: *mut u64) -> u64 {
    if !out_err.is_null() {
        // SAFETY: caller passed optional `NSError **` out pointer.
        unsafe { *out_err = 0 };
    }
    let mut pairs: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::new();
    if keys != 0 {
        let count = objc_class::send0(keys, objc_class::sel(b"count\0"));
        let sel_at = objc_class::sel(b"objectAtIndex:\0");
        for i in 0..count {
            let k = objc_class::send1(keys, sel_at, i);
            let mut v = 0u64;
            if iurl_get_resource_value(this, 0, &raw mut v, k, core::ptr::null_mut()) != 0 && v != 0 {
                pairs.push((k, v));
            }
        }
    }
    crate::collections::dict_from_pairs(&pairs)
}

extern "C" fn iurl_check_reachable(this: u64, _cmd: u64, out_err: *mut u64) -> i8 {
    if !out_err.is_null() {
        // SAFETY: caller passed optional `NSError **` out pointer.
        unsafe { *out_err = 0 };
    }
    let path = string::to_rust_string(iurl_path(this, 0));
    if crate::file_manager::stat_path(&path).is_some() {
        1
    } else {
        if !out_err.is_null() {
            // SAFETY: caller passed optional `NSError **` out pointer.
            unsafe {
                *out_err =
                    crate::file_manager::make_cocoa_error(poly_foundation::file_error::NS_FILE_NO_SUCH_FILE_ERROR)
            };
        }
        0
    }
}

extern "C" fn iurl_has_dir_path(this: u64, _cmd: u64) -> i8 {
    let path = string::to_rust_string(iurl_path(this, 0));
    i8::from(
        path.ends_with('/')
            || crate::file_manager::stat_path(&path).is_some_and(|(m, _)| m & sys::S_IFMT == sys::S_IFDIR),
    )
}

extern "C" fn iurl_get_fs_rep(this: u64, _cmd: u64, buf: *mut u8, max_len: usize) -> i8 {
    if buf.is_null() || max_len == 0 {
        return 0;
    }
    let path = string::to_rust_string(iurl_path(this, 0));
    let bytes = path.as_bytes();
    if bytes.len() + 1 > max_len {
        return 0;
    }
    // SAFETY: `buf` has at least `max_len >= bytes.len() + 1` bytes.
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, bytes.len());
        *buf.add(bytes.len()) = 0;
    }
    1
}

extern "C" fn iurl_ret_yes(_this: u64, _cmd: u64) -> i8 {
    1
}

extern "C" fn iurl_noop(_this: u64, _cmd: u64) {}

extern "C" fn iurl_ret_nil(_this: u64, _cmd: u64) -> u64 {
    0
}

extern "C" fn iurl_bookmark(_this: u64, _cmd: u64, _opts: u64, _keys: u64, _rel: u64, out_err: *mut u64) -> u64 {
    if !out_err.is_null() {
        // SAFETY: caller passed optional `NSError **` out pointer.
        unsafe { *out_err = 0 };
    }
    0
}

pub mod url {
    use super::*;
    define_class! {
        name: "NSURL",
        class_sym: "OBJC_CLASS_$_NSURL",
        meta_sym: "OBJC_METACLASS_$_NSURL",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 48,
        instance_methods: [
            m!("retain", "@16@0:8", cf_retain),
            m!("release", "Vv16@0:8", cf_release),
            m!("retainCount", "Q16@0:8", cf_retain_count),
            m!("hash", "Q16@0:8", cf_hash),
            m!("isEqual:", "c24@0:8@16", cf_is_equal),
            m!("copyWithZone:", "@24@0:8^{_NSZone=}16", cf_copy_self),
            m!("initFileURLWithPath:", "@24@0:8@16", iurl_init_file_url),
            m!("initFileURLWithPath:isDirectory:", "@28@0:8@16c24", iurl_init_file_url_is_dir),
            m!("initWithString:", "@24@0:8@16", iurl_init_with_string),
            m!("path", "@16@0:8", iurl_path),
            m!("relativePath", "@16@0:8", iurl_path),
            m!("fileSystemRepresentation", "r*16@0:8", iurl_fs_rep),
            m!("getFileSystemRepresentation:maxLength:", "c32@0:8*16Q24", iurl_get_fs_rep),
            m!("absoluteString", "@16@0:8", iurl_abs_string),
            m!("relativeString", "@16@0:8", iurl_abs_string),
            m!("description", "@16@0:8", iurl_abs_string),
            m!("absoluteURL", "@16@0:8", iurl_self),
            m!("filePathURL", "@16@0:8", iurl_self),
            m!("fileReferenceURL", "@16@0:8", iurl_self),
            m!("standardizedURL", "@16@0:8", iurl_standardized),
            m!("URLByStandardizingPath", "@16@0:8", iurl_standardized),
            m!("URLByResolvingSymlinksInPath", "@16@0:8", iurl_standardized),
            m!("scheme", "@16@0:8", iurl_scheme),
            m!("baseURL", "@16@0:8", iurl_ret_nil),
            m!("host", "@16@0:8", iurl_ret_nil),
            m!("port", "@16@0:8", iurl_ret_nil),
            m!("query", "@16@0:8", iurl_ret_nil),
            m!("fragment", "@16@0:8", iurl_ret_nil),
            m!("isFileURL", "c16@0:8", iurl_is_file_url),
            m!("hasDirectoryPath", "c16@0:8", iurl_has_dir_path),
            m!("URLByAppendingPathComponent:", "@24@0:8@16", iurl_appending_component),
            m!("URLByAppendingPathComponent:isDirectory:", "@28@0:8@16c24", iurl_appending_component_dir),
            m!("URLByDeletingLastPathComponent", "@16@0:8", iurl_deleting_last),
            m!("lastPathComponent", "@16@0:8", iurl_last_component),
            m!("pathExtension", "@16@0:8", iurl_path_extension),
            m!("getResourceValue:forKey:error:", "c40@0:8^@16@24^@32", iurl_get_resource_value),
            m!("setResourceValue:forKey:error:", "c40@0:8@16@24^@32", iurl_set_resource_value),
            m!("setResourceValues:error:", "c32@0:8@16^@24", iurl_set_resource_values),
            m!("resourceValuesForKeys:error:", "@32@0:8@16^@24", iurl_resource_values),
            m!("checkResourceIsReachableAndReturnError:", "c24@0:8^@16", iurl_check_reachable),
            m!("startAccessingSecurityScopedResource", "c16@0:8", iurl_ret_yes),
            m!("stopAccessingSecurityScopedResource", "v16@0:8", iurl_noop),
            m!("bookmarkDataWithOptions:includingResourceValuesForKeys:relativeToURL:error:", "@48@0:8Q16@24@32^@40", iurl_bookmark),
        ],
        class_methods: [
            m!("fileURLWithPath:", "@24@0:8@16", curl_file_url),
            m!("fileURLWithPath:isDirectory:", "@28@0:8@16c24", curl_file_url_is_dir),
            m!("fileURLWithFileSystemRepresentation:isDirectory:relativeToURL:", "@36@0:8r*16c24@28", curl_file_url_fsrep),
            m!("URLWithString:", "@24@0:8@16", curl_with_string),
        ]
    }
}

// ---- NSUUID ----------------------------------------------------------------

#[repr(C)]
struct UuidObj {
    isa: *const ClassObj,
    bytes: [u8; 16],
}

static UUID_FALLBACK_CTR: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);

extern "C" fn cuuid_new(cls: u64, _cmd: u64) -> u64 {
    let mut bytes = [0u8; 16];
    // SAFETY: `bytes` is a 16-byte writable buffer.
    if unsafe { sys::getentropy(bytes.as_mut_ptr().cast(), 16) } != 0 {
        let n = UUID_FALLBACK_CTR.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        bytes[..8].copy_from_slice(&n.to_le_bytes());
        bytes[8..].copy_from_slice(&n.wrapping_mul(0x9e37_79b9_7f4a_7c15).to_le_bytes());
    }
    // SAFETY: allocate `NSUUID` instance (size 24).
    let obj = unsafe { sys::class_createInstance(cls, 0) };
    // SAFETY: valid `UuidObj`.
    unsafe { (*(obj as *mut UuidObj)).bytes = poly_foundation::format::stamp_uuid_v4(bytes) };
    objc_class::autorelease(obj)
}

extern "C" fn iuuid_string(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `UuidObj`.
    let bytes = unsafe { (*(this as *const UuidObj)).bytes };
    string::from_rust_str(&poly_foundation::format::format_uuid(bytes))
}

pub mod uuid {
    use super::*;
    define_class! {
        name: "NSUUID",
        class_sym: "OBJC_CLASS_$_NSUUID",
        meta_sym: "OBJC_METACLASS_$_NSUUID",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 24,
        instance_methods: [
            m!("UUIDString", "@16@0:8", iuuid_string),
            m!("description", "@16@0:8", iuuid_string),
        ],
        class_methods: [
            m!("UUID", "@16@0:8", cuuid_new),
        ]
    }
}

pub fn number_class_ptr() -> *const ClassObj {
    &raw const NUMBER_CLASS.0
}
pub fn null_class_ptr() -> *const ClassObj {
    &raw const null::CLASS.0
}
pub fn date_class_ptr() -> *const ClassObj {
    &raw const date::CLASS.0
}
pub fn url_class_ptr() -> *const ClassObj {
    &raw const url::CLASS.0
}
