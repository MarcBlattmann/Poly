//! `NSString` and `NSMutableString` (toll-free bridged to `CFString` /
//! `CFMutableString`), built on `poly_foundation::path`,
//! `poly_foundation::compare`, and `poly_cf::format`.

use crate::exception;
use crate::objc_class::{
    self, ClassObj, Shared, cf_copy_self, cf_hash, cf_is_equal, cf_release, cf_retain, cf_retain_count, define_class, m,
};
use crate::sys::{self, CFIndex, CFRange, NSRange, Ref};
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::{c_char, c_void};
use poly_libsystem::printf::{VaList, VaListTag};

/// Extract UTF-16 code units from a `CFString` / `NSString`.
pub fn utf16_units(s: u64) -> Vec<u16> {
    if s == 0 {
        return Vec::new();
    }
    // SAFETY: `s` is a valid CFString / NSString.
    let len = unsafe { sys::CFStringGetLength(s as Ref) }.max(0) as usize;
    let mut buf = alloc::vec![0u16; len];
    if len > 0 {
        // SAFETY: `buf` has `len` elements.
        unsafe {
            sys::CFStringGetCharacters(s as Ref, CFRange { location: 0, length: len as CFIndex }, buf.as_mut_ptr());
        }
    }
    buf
}

/// Extract a Rust `String` (lossy UTF-8) from an `NSString` / `CFString`.
pub fn to_rust_string(s: u64) -> String {
    let units = utf16_units(s);
    let mut out = Vec::new();
    poly_cf::encoding::to_utf8_lossy(&units, &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

/// Create an owned (+1) immutable `NSString` (`CFString`) from Rust `&str`.
pub fn from_rust_str_owned(s: &str) -> u64 {
    let units: Vec<u16> = s.encode_utf16().collect();
    // SAFETY: `units` is a valid UTF-16 buffer.
    unsafe { sys::CFStringCreateWithCharacters(core::ptr::null(), units.as_ptr(), units.len() as CFIndex) as u64 }
}

/// Create an autoreleased immutable `NSString` from Rust `&str`.
pub fn from_rust_str(s: &str) -> u64 {
    objc_class::autorelease(from_rust_str_owned(s))
}

/// Create an autoreleased immutable `NSString` from UTF-16 units.
pub fn from_utf16(units: &[u16]) -> u64 {
    // SAFETY: `units` is a valid UTF-16 buffer.
    let s =
        unsafe { sys::CFStringCreateWithCharacters(core::ptr::null(), units.as_ptr(), units.len() as CFIndex) as u64 };
    objc_class::autorelease(s)
}

/// Helper for `%@` in `+[NSString stringWithFormat:]`: sends `-description` to
/// any ObjC object (or `class_getName` for a class object, or `"(null)"` for nil).
struct FormatHost;

impl poly_cf::format::Host for FormatHost {
    fn describe(&mut self, obj: u64, out: &mut Vec<u16>) {
        if obj == 0 {
            out.extend("(null)".encode_utf16());
            return;
        }
        // SAFETY: check whether `obj` is a class object (`[NSObject class]`).
        if unsafe { sys::object_isClass(obj) } != 0 {
            // SAFETY: `class_getName` returns a NUL-terminated C string.
            let name_ptr = unsafe { sys::class_getName(obj) };
            if !name_ptr.is_null() {
                // SAFETY: valid C string from `class_getName`.
                let mut len = 0usize;
                while unsafe { *name_ptr.add(len) } != 0 {
                    len += 1;
                }
                // SAFETY: `len` bytes before NUL.
                let bytes = unsafe { core::slice::from_raw_parts(name_ptr as *const u8, len) };
                if let Ok(s) = core::str::from_utf8(bytes) {
                    out.extend(s.encode_utf16());
                    return;
                }
            }
        }
        let desc = objc_class::send0(obj, objc_class::sel(b"description\0"));
        if desc == 0 {
            out.extend("(null)".encode_utf16());
        } else {
            out.extend_from_slice(&utf16_units(desc));
        }
    }
}

/// Render an `NSString` format with a System V `va_list`.
///
/// # Safety
/// `args` must be a valid `va_list` matching `fmt`.
pub unsafe fn format_with_va(fmt: u64, args: *mut VaListTag) -> Vec<u16> {
    let f = utf16_units(fmt);
    let mut va = VaList(args);
    let mut host = FormatHost;
    // SAFETY: caller's `va_list` contract.
    unsafe { poly_cf::format::format(&f, &mut va, &mut host) }
}

/// Back-end for the variadic `+[NSString stringWithFormat:]` trampoline.
///
/// # Safety
/// `args` is a live `va_list` built by the assembly trampoline.
#[unsafe(no_mangle)]
unsafe extern "C" fn poly_nsstring_format_va(_cls: u64, _cmd: u64, fmt: u64, args: *mut VaListTag) -> u64 {
    if fmt == 0 {
        return 0;
    }
    // SAFETY: valid `va_list` from trampoline.
    let units = unsafe { format_with_va(fmt, args) };
    from_utf16(&units)
}

core::arch::global_asm!(
    ".p2align 4",
    "_poly_nsstring_stringWithFormat:",
    "    push rbp",
    "    mov rbp, rsp",
    "    sub rsp, 208",
    "    mov [rsp], rdi",
    "    mov [rsp + 8], rsi",
    "    mov [rsp + 16], rdx",
    "    mov [rsp + 24], rcx",
    "    mov [rsp + 32], r8",
    "    mov [rsp + 40], r9",
    "    test al, al",
    "    je 2f",
    "    movaps [rsp + 48], xmm0",
    "    movaps [rsp + 64], xmm1",
    "    movaps [rsp + 80], xmm2",
    "    movaps [rsp + 96], xmm3",
    "    movaps [rsp + 112], xmm4",
    "    movaps [rsp + 128], xmm5",
    "    movaps [rsp + 144], xmm6",
    "    movaps [rsp + 160], xmm7",
    "2:",
    "    lea r10, [rsp + 176]",
    "    mov dword ptr [r10], 24",
    "    mov dword ptr [r10 + 4], 48",
    "    lea r11, [rbp + 16]",
    "    mov [r10 + 8], r11",
    "    mov [r10 + 16], rsp",
    "    mov rcx, r10",
    "    call _poly_nsstring_format_va",
    "    leave",
    "    ret",
);

unsafe extern "C" {
    fn poly_nsstring_stringWithFormat(this: u64, cmd: u64, fmt: u64) -> u64;
}

// ---- NSString class methods ------------------------------------------------

extern "C" fn c_load(_cls: u64, _cmd: u64) {
    crate::bridge::install_bridges();
}

extern "C" fn c_string(_cls: u64, _cmd: u64) -> u64 {
    from_rust_str("")
}

extern "C" fn c_string_with_utf8(_cls: u64, _cmd: u64, cstr: *const c_char) -> u64 {
    if cstr.is_null() {
        return 0;
    }
    let mut len = 0usize;
    // SAFETY: caller provides a NUL-terminated UTF-8 C string.
    while unsafe { *cstr.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `cstr` has `len` bytes; `CFStringCreateWithBytes` performs strict
    // UTF-8 validation and strips a leading BOM (matching the spec).
    let cf = unsafe {
        sys::CFStringCreateWithBytes(
            core::ptr::null(),
            cstr as *const u8,
            len as CFIndex,
            sys::K_CF_STRING_ENCODING_UTF8,
            1,
        )
    };
    if cf.is_null() { 0 } else { objc_class::autorelease(cf as u64) }
}

extern "C" fn c_string_with_string(_cls: u64, _cmd: u64, other: u64) -> u64 {
    if other == 0 {
        exception::throw_invalid_arg("stringWithString: nil argument");
    }
    // SAFETY: `other` is an NSString/CFString.
    let copy = unsafe { sys::CFStringCreateCopy(core::ptr::null(), other as Ref) };
    objc_class::autorelease(copy as u64)
}

extern "C" fn c_path_with_components(_cls: u64, _cmd: u64, arr: u64) -> u64 {
    if arr == 0 {
        return from_rust_str("");
    }
    let count = objc_class::send0(arr, objc_class::sel(b"count\0")) as usize;
    let mut owned = Vec::with_capacity(count);
    let sel_idx = objc_class::sel(b"objectAtIndex:\0");
    for i in 0..count {
        let item = objc_class::send1(arr, sel_idx, i as u64);
        owned.push(to_rust_string(item));
    }
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    from_rust_str(&poly_foundation::path::path_with_components(&refs))
}

// ---- NSString instance methods ---------------------------------------------

extern "C" fn i_length(this: u64, _cmd: u64) -> usize {
    // SAFETY: `this` is a valid CFString.
    unsafe { sys::CFStringGetLength(this as Ref).max(0) as usize }
}

extern "C" fn i_char_at(this: u64, _cmd: u64, idx: usize) -> u16 {
    let len = i_length(this, _cmd);
    if idx >= len {
        exception::throw_range("characterAtIndex: out of bounds");
    }
    // SAFETY: `idx < len`.
    unsafe { sys::CFStringGetCharacterAtIndex(this as Ref, idx as CFIndex) }
}

extern "C" fn i_utf8_string(this: u64, _cmd: u64) -> *const c_char {
    let units = utf16_units(this);
    let mut utf8 = Vec::new();
    // Strict UTF-16 -> UTF-8 encoding: lone or reversed surrogates return NULL!
    if !poly_cf::encoding::encode(&units, poly_cf::encoding::UTF8, false, &mut utf8) {
        return core::ptr::null();
    }
    utf8.push(0);
    // Keep the buffer alive in an autoreleased NSData so it survives at least
    // until the current `@autoreleasepool` drains, even if `NSMutableString`
    // is mutated afterwards!
    let data = crate::data::from_bytes_autoreleased(&utf8);
    // SAFETY: `data` is a non-empty autoreleased CFData holding `utf8` + NUL.
    unsafe { sys::CFDataGetBytePtr(data as Ref) as *const c_char }
}

extern "C" fn i_description(this: u64, _cmd: u64) -> u64 {
    this
}

extern "C" fn i_is_equal_to_string(this: u64, _cmd: u64, other: u64) -> i8 {
    if other == 0 {
        return 0;
    }
    if this == other {
        return 1;
    }
    // SAFETY: both are CFStrings.
    unsafe { i8::from(sys::CFEqual(this as Ref, other as Ref) != 0) }
}

extern "C" fn i_compare(this: u64, _cmd: u64, other: u64) -> isize {
    i_compare_opts(this, _cmd, other, 0)
}

extern "C" fn i_case_insensitive_compare(this: u64, _cmd: u64, other: u64) -> isize {
    i_compare_opts(this, _cmd, other, poly_foundation::compare::CASE_INSENSITIVE)
}

extern "C" fn i_compare_opts(this: u64, _cmd: u64, other: u64, opts: usize) -> isize {
    let a = utf16_units(this);
    let b = utf16_units(other);
    poly_foundation::compare::compare_utf16(&a, &b, opts, None).unwrap_or(0)
}

extern "C" fn i_compare_opts_range(this: u64, _cmd: u64, other: u64, opts: usize, range: NSRange) -> isize {
    let a = utf16_units(this);
    let b = utf16_units(other);
    match poly_foundation::compare::compare_utf16(&a, &b, opts, Some((range.location, range.length))) {
        Ok(ord) => ord,
        Err(_) => exception::throw_range("compare:options:range: range out of bounds"),
    }
}

extern "C" fn i_has_prefix(this: u64, _cmd: u64, prefix: u64) -> i8 {
    if prefix == 0 {
        return 0;
    }
    let a = utf16_units(this);
    let b = utf16_units(prefix);
    i8::from(!b.is_empty() && a.starts_with(&b))
}

extern "C" fn i_has_suffix(this: u64, _cmd: u64, suffix: u64) -> i8 {
    if suffix == 0 {
        return 0;
    }
    let a = utf16_units(this);
    let b = utf16_units(suffix);
    i8::from(!b.is_empty() && a.ends_with(&b))
}

extern "C" fn i_contains_string(this: u64, _cmd: u64, needle: u64) -> i8 {
    if needle == 0 {
        return 0;
    }
    let a = to_rust_string(this);
    let b = to_rust_string(needle);
    i8::from(!b.is_empty() && a.contains(&b))
}

extern "C" fn i_string_by_appending_string(this: u64, _cmd: u64, other: u64) -> u64 {
    if other == 0 {
        exception::throw_invalid_arg("stringByAppendingString: nil argument");
    }
    let mut u = utf16_units(this);
    u.extend_from_slice(&utf16_units(other));
    from_utf16(&u)
}

extern "C" fn i_last_path_component(this: u64, _cmd: u64) -> u64 {
    let s = to_rust_string(this);
    from_rust_str(poly_foundation::path::last_path_component(&s))
}

extern "C" fn i_path_extension(this: u64, _cmd: u64) -> u64 {
    let s = to_rust_string(this);
    from_rust_str(poly_foundation::path::path_extension(&s))
}

extern "C" fn i_deleting_last_path_component(this: u64, _cmd: u64) -> u64 {
    let s = to_rust_string(this);
    from_rust_str(&poly_foundation::path::string_by_deleting_last_path_component(&s))
}

extern "C" fn i_deleting_path_extension(this: u64, _cmd: u64) -> u64 {
    let s = to_rust_string(this);
    from_rust_str(&poly_foundation::path::string_by_deleting_path_extension(&s))
}

extern "C" fn i_appending_path_component(this: u64, _cmd: u64, comp: u64) -> u64 {
    if comp == 0 {
        exception::throw_invalid_arg("stringByAppendingPathComponent: nil argument");
    }
    let base = to_rust_string(this);
    let c = to_rust_string(comp);
    from_rust_str(&poly_foundation::path::string_by_appending_path_component(&base, &c))
}

extern "C" fn i_appending_path_extension(this: u64, _cmd: u64, ext: u64) -> u64 {
    if ext == 0 {
        exception::throw_invalid_arg("stringByAppendingPathExtension: nil argument");
    }
    let base = to_rust_string(this);
    let e = to_rust_string(ext);
    from_rust_str(&poly_foundation::path::string_by_appending_path_extension(&base, &e))
}

extern "C" fn i_path_components(this: u64, _cmd: u64) -> u64 {
    let s = to_rust_string(this);
    let comps = poly_foundation::path::path_components(&s);
    let objs: Vec<u64> = comps.iter().map(|c| from_rust_str_owned(c)).collect();
    let arr = crate::collections::array_from_slice(&objs);
    for o in objs {
        objc_class::release(o);
    }
    arr
}

extern "C" fn i_standardizing_path(this: u64, _cmd: u64) -> u64 {
    let s = to_rust_string(this);
    let home = crate::functions::home_dir_string();
    from_rust_str(&poly_foundation::path::string_by_standardizing_path(&s, &home))
}

extern "C" fn i_is_absolute_path(this: u64, _cmd: u64) -> i8 {
    let s = to_rust_string(this);
    i8::from(poly_foundation::path::is_absolute_path(&s))
}

extern "C" fn i_expanding_tilde(this: u64, _cmd: u64) -> u64 {
    let s = to_rust_string(this);
    let home = crate::functions::home_dir_string();
    from_rust_str(&poly_foundation::path::expand_tilde(&s, &home))
}

extern "C" fn i_abbreviating_tilde(this: u64, _cmd: u64) -> u64 {
    let s = to_rust_string(this);
    let home = crate::functions::home_dir_string();
    from_rust_str(&poly_foundation::path::abbreviate_with_tilde(&s, &home))
}

extern "C" fn i_mutable_copy(this: u64, _cmd: u64, _zone: u64) -> u64 {
    // SAFETY: `this` is a valid CFString.
    unsafe { sys::CFStringCreateMutableCopy(core::ptr::null(), 0, this as Ref) as u64 }
}

extern "C" fn i_int_value(this: u64, _cmd: u64) -> i32 {
    let s = to_rust_string(this);
    s.trim().parse::<i32>().unwrap_or(0)
}

extern "C" fn i_integer_value(this: u64, _cmd: u64) -> isize {
    let s = to_rust_string(this);
    s.trim().parse::<isize>().unwrap_or(0)
}

extern "C" fn i_double_value(this: u64, _cmd: u64) -> f64 {
    let s = to_rust_string(this);
    s.trim().parse::<f64>().unwrap_or(0.0)
}

extern "C" fn i_bool_value(this: u64, _cmd: u64) -> i8 {
    let s = to_rust_string(this);
    let trimmed = s.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '0' || c == '+' || c == '-');
    i8::from(trimmed.starts_with(['Y', 'y', 'T', 't', '1', '2', '3', '4', '5', '6', '7', '8', '9']))
}

extern "C" fn i_replacing_occurrences(this: u64, _cmd: u64, target: u64, replacement: u64) -> u64 {
    let s = to_rust_string(this);
    let t = to_rust_string(target);
    let r = to_rust_string(replacement);
    if t.is_empty() {
        return from_rust_str(&s);
    }
    from_rust_str(&s.replace(&t, &r))
}

extern "C" fn i_replacing_occurrences_opts(
    this: u64,
    _cmd: u64,
    target: u64,
    replacement: u64,
    _opts: usize,
    _loc: usize,
    _len: usize,
) -> u64 {
    i_replacing_occurrences(this, _cmd, target, replacement)
}

extern "C" fn i_components_sep_by(this: u64, _cmd: u64, sep: u64) -> u64 {
    let s = to_rust_string(this);
    let d = to_rust_string(sep);
    let parts: Vec<u64> = if d.is_empty() {
        alloc::vec![from_rust_str_owned(&s)]
    } else {
        s.split(&d).map(from_rust_str_owned).collect()
    };
    let arr = crate::collections::array_from_slice(&parts);
    for p in parts {
        objc_class::release(p);
    }
    arr
}

extern "C" fn i_lowercase(this: u64, _cmd: u64) -> u64 {
    from_rust_str(&to_rust_string(this).to_lowercase())
}

extern "C" fn i_uppercase(this: u64, _cmd: u64) -> u64 {
    from_rust_str(&to_rust_string(this).to_uppercase())
}

extern "C" fn i_substring_from(this: u64, _cmd: u64, idx: usize) -> u64 {
    let units = utf16_units(this);
    let start = idx.min(units.len());
    from_utf16(&units[start..])
}

extern "C" fn i_substring_to(this: u64, _cmd: u64, idx: usize) -> u64 {
    let units = utf16_units(this);
    let end = idx.min(units.len());
    from_utf16(&units[..end])
}

extern "C" fn i_substring_with_range(this: u64, _cmd: u64, loc: usize, len: usize) -> u64 {
    let units = utf16_units(this);
    let start = loc.min(units.len());
    let end = start.saturating_add(len).min(units.len());
    from_utf16(&units[start..end])
}

extern "C" fn i_range_of_string(this: u64, _cmd: u64, needle: u64) -> NSRange {
    const NS_NOT_FOUND: usize = isize::MAX as usize;
    if needle == 0 {
        return NSRange { location: NS_NOT_FOUND, length: 0 };
    }
    let hay = utf16_units(this);
    let ndl = utf16_units(needle);
    if ndl.is_empty() || ndl.len() > hay.len() {
        return NSRange { location: NS_NOT_FOUND, length: 0 };
    }
    for i in 0..=(hay.len() - ndl.len()) {
        if hay[i..i + ndl.len()] == ndl[..] {
            return NSRange { location: i, length: ndl.len() };
        }
    }
    NSRange { location: NS_NOT_FOUND, length: 0 }
}

extern "C" fn i_range_of_string_opts(this: u64, cmd: u64, needle: u64, _opts: usize) -> NSRange {
    i_range_of_string(this, cmd, needle)
}

extern "C" fn i_cstr_encoding(this: u64, cmd: u64, _enc: usize) -> *const core::ffi::c_char {
    i_utf8_string(this, cmd)
}

extern "C" fn i_get_chars_range(this: u64, _cmd: u64, buf: *mut u16, loc: usize, len: usize) {
    if buf.is_null() || len == 0 {
        return;
    }
    let units = utf16_units(this);
    let start = loc.min(units.len());
    let avail = units.len().saturating_sub(start).min(len);
    // SAFETY: caller provides writable buffer of `len` `u16`s.
    unsafe { core::ptr::copy_nonoverlapping(units.as_ptr().add(start), buf, avail) };
}

extern "C" fn i_get_chars(this: u64, cmd: u64, buf: *mut u16) {
    let n = i_length(this, cmd);
    i_get_chars_range(this, cmd, buf, 0, n);
}

extern "C" fn i_data_using_encoding(this: u64, _cmd: u64, _enc: usize) -> u64 {
    let s = to_rust_string(this);
    let b = s.as_bytes();
    let ptr = if b.is_empty() { core::ptr::null() } else { b.as_ptr() };
    // SAFETY: creates immutable CFData from UTF-8 bytes.
    let cf = unsafe { sys::CFDataCreate(core::ptr::null(), ptr, b.len() as sys::CFIndex) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn c_string_with_chars(_cls: u64, _cmd: u64, chars: *const u16, len: usize) -> u64 {
    if chars.is_null() || len == 0 {
        return from_utf16(&[]);
    }
    // SAFETY: caller provides `len` UTF-16 code units.
    let slice = unsafe { core::slice::from_raw_parts(chars, len) };
    from_utf16(slice)
}

extern "C" fn c_string_with_cstr_enc(_cls: u64, cmd: u64, s: *const core::ffi::c_char, _enc: usize) -> u64 {
    c_string_with_utf8(_cls, cmd, s)
}

extern "C" fn i_init_with_utf8(_this: u64, _cmd: u64, s: *const core::ffi::c_char) -> u64 {
    if s.is_null() {
        return from_rust_str_owned("");
    }
    // SAFETY: NUL-terminated C string.
    let len = unsafe { poly_libsystem::cstr::strlen(s.cast::<u8>()) };
    // SAFETY: `s` has `len` bytes.
    let bytes = unsafe { core::slice::from_raw_parts(s.cast::<u8>(), len) };
    from_rust_str_owned(&String::from_utf8_lossy(bytes))
}

extern "C" fn i_init_with_bytes(_this: u64, _cmd: u64, bytes: *const u8, len: usize, _enc: usize) -> u64 {
    if bytes.is_null() || len == 0 {
        return from_rust_str_owned("");
    }
    // SAFETY: caller provides `len` bytes.
    let slice = unsafe { core::slice::from_raw_parts(bytes, len) };
    from_rust_str_owned(&String::from_utf8_lossy(slice))
}

extern "C" fn i_init_with_chars(_this: u64, _cmd: u64, chars: *const u16, len: usize) -> u64 {
    if chars.is_null() || len == 0 {
        return from_rust_str_owned("");
    }
    // SAFETY: caller provides `len` UTF-16 units.
    let cf = unsafe { sys::CFStringCreateWithCharacters(core::ptr::null(), chars, len as sys::CFIndex) };
    cf as u64
}

define_class! {
    name: "NSString",
    class_sym: "OBJC_CLASS_$_NSString",
    meta_sym: "OBJC_METACLASS_$_NSString",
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
        m!("isEqualToString:", "c24@0:8@16", i_is_equal_to_string),
        m!("copyWithZone:", "@24@0:8^{_NSZone=}16", cf_copy_self),
        m!("mutableCopyWithZone:", "@24@0:8^{_NSZone=}16", i_mutable_copy),
        m!("description", "@16@0:8", i_description),
        m!("length", "Q16@0:8", i_length),
        m!("characterAtIndex:", "S24@0:8Q16", i_char_at),
        m!("UTF8String", "r*16@0:8", i_utf8_string),
        m!("compare:", "q24@0:8@16", i_compare),
        m!("caseInsensitiveCompare:", "q24@0:8@16", i_case_insensitive_compare),
        m!("compare:options:", "q32@0:8@16Q24", i_compare_opts),
        m!("compare:options:range:", "q48@0:8@16Q24{_NSRange=QQ}32", i_compare_opts_range),
        m!("hasPrefix:", "c24@0:8@16", i_has_prefix),
        m!("hasSuffix:", "c24@0:8@16", i_has_suffix),
        m!("containsString:", "c24@0:8@16", i_contains_string),
        m!("stringByAppendingString:", "@24@0:8@16", i_string_by_appending_string),
        m!("stringByReplacingOccurrencesOfString:withString:", "@32@0:8@16@24", i_replacing_occurrences),
        m!(
            "stringByReplacingOccurrencesOfString:withString:options:range:",
            "@56@0:8@16@24Q32{_NSRange=QQ}40",
            i_replacing_occurrences_opts
        ),
        m!("componentsSeparatedByString:", "@24@0:8@16", i_components_sep_by),
        m!("lowercaseString", "@16@0:8", i_lowercase),
        m!("uppercaseString", "@16@0:8", i_uppercase),
        m!("substringFromIndex:", "@24@0:8Q16", i_substring_from),
        m!("substringToIndex:", "@24@0:8Q16", i_substring_to),
        m!("substringWithRange:", "@32@0:8{_NSRange=QQ}16", i_substring_with_range),
        m!("rangeOfString:", "{_NSRange=QQ}24@0:8@16", i_range_of_string),
        m!("rangeOfString:options:", "{_NSRange=QQ}32@0:8@16Q24", i_range_of_string_opts),
        m!("fileSystemRepresentation", "r*16@0:8", i_utf8_string),
        m!("cStringUsingEncoding:", "r*24@0:8Q16", i_cstr_encoding),
        m!("getCharacters:", "v24@0:8^S16", i_get_chars),
        m!("getCharacters:range:", "v40@0:8^S16{_NSRange=QQ}24", i_get_chars_range),
        m!("dataUsingEncoding:", "@24@0:8Q16", i_data_using_encoding),
        m!("initWithUTF8String:", "@24@0:8r*16", i_init_with_utf8),
        m!("initWithBytes:length:encoding:", "@40@0:8r^v16Q24Q32", i_init_with_bytes),
        m!("initWithCharacters:length:", "@32@0:8r^S16Q24", i_init_with_chars),
        m!("stringByResolvingSymlinksInPath", "@16@0:8", i_standardizing_path),
        m!("lastPathComponent", "@16@0:8", i_last_path_component),
        m!("pathExtension", "@16@0:8", i_path_extension),
        m!("stringByDeletingLastPathComponent", "@16@0:8", i_deleting_last_path_component),
        m!("stringByDeletingPathExtension", "@16@0:8", i_deleting_path_extension),
        m!("stringByAppendingPathComponent:", "@24@0:8@16", i_appending_path_component),
        m!("stringByAppendingPathExtension:", "@24@0:8@16", i_appending_path_extension),
        m!("pathComponents", "@16@0:8", i_path_components),
        m!("stringByStandardizingPath", "@16@0:8", i_standardizing_path),
        m!("isAbsolutePath", "c16@0:8", i_is_absolute_path),
        m!("stringByExpandingTildeInPath", "@16@0:8", i_expanding_tilde),
        m!("stringByAbbreviatingWithTildeInPath", "@16@0:8", i_abbreviating_tilde),
        m!("intValue", "i16@0:8", i_int_value),
        m!("integerValue", "q16@0:8", i_integer_value),
        m!("doubleValue", "d16@0:8", i_double_value),
        m!("boolValue", "c16@0:8", i_bool_value),
    ],
    class_methods: [
        m!("load", "v16@0:8", c_load),
        m!("string", "@16@0:8", c_string),
        m!("stringWithUTF8String:", "@24@0:8r*16", c_string_with_utf8),
        m!("stringWithCString:encoding:", "@32@0:8r*16Q24", c_string_with_cstr_enc),
        m!("stringWithCharacters:length:", "@32@0:8r^S16Q24", c_string_with_chars),
        m!("stringWithString:", "@24@0:8@16", c_string_with_string),
        m!("stringWithFormat:", "@24@0:8@16", poly_nsstring_stringWithFormat),
        m!("pathWithComponents:", "@24@0:8@16", c_path_with_components),
    ]
}

// ---- NSMutableString -------------------------------------------------------

extern "C" fn cm_string(_cls: u64, _cmd: u64) -> u64 {
    // SAFETY: creates a mutable CFString.
    let cf = unsafe { sys::CFStringCreateMutable(core::ptr::null(), 0) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn cm_string_with_string(_cls: u64, _cmd: u64, s: u64) -> u64 {
    if s == 0 {
        exception::throw_invalid_arg("NSMutableString stringWithString: nil argument");
    }
    // SAFETY: creates a mutable copy of `s`.
    let cf = unsafe { sys::CFStringCreateMutableCopy(core::ptr::null(), 0, s as Ref) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn im_append_string(this: u64, _cmd: u64, other: u64) {
    if other == 0 {
        exception::throw_invalid_arg("appendString: nil argument");
    }
    // SAFETY: `this` is a mutable CFString and `other` is a CFString.
    unsafe { sys::CFStringAppend(this as Ref, other as Ref) };
}

extern "C" fn im_set_string(this: u64, _cmd: u64, other: u64) {
    if other == 0 {
        exception::throw_invalid_arg("setString: nil argument");
    }
    // SAFETY: `this` is a mutable CFString and `other` is a CFString.
    unsafe { sys::CFStringReplaceAll(this as Ref, other as Ref) };
}

extern "C" fn im_copy_immutable(this: u64, _cmd: u64, _zone: u64) -> u64 {
    // Copy of a mutable string MUST return an immutable snapshot (needed for
    // `NSDictionary` key copying!).
    // SAFETY: `this` is a valid CFString.
    unsafe { sys::CFStringCreateCopy(core::ptr::null(), this as Ref) as u64 }
}

pub mod mutable {
    use super::*;
    define_class! {
        name: "NSMutableString",
        class_sym: "OBJC_CLASS_$_NSMutableString",
        meta_sym: "OBJC_METACLASS_$_NSMutableString",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const super::CLASS.0,
        super_meta: &raw const super::META.0,
        instance_size: 32,
        instance_methods: [
            m!("copyWithZone:", "@24@0:8^{_NSZone=}16", im_copy_immutable),
            m!("appendString:", "v24@0:8@16", im_append_string),
            m!("setString:", "v24@0:8@16", im_set_string),
        ],
        class_methods: [
            m!("string", "@16@0:8", cm_string),
            m!("stringWithString:", "@24@0:8@16", cm_string_with_string),
        ]
    }
}

pub fn class_ptr() -> *const ClassObj {
    &raw const CLASS.0
}

pub fn mutable_class_ptr() -> *const ClassObj {
    &raw const mutable::CLASS.0
}

pub fn bridge_constant_string() {
    let cstr_cls = (&raw const sys::__CFConstantStringClassReference) as u64;
    let nsstr_cls = class_ptr() as u64;
    let nsobj_cls = (&raw const sys::OBJC_CLASS_NSOBJECT) as u64;
    // Install all `NSObject` and `NSString` methods onto `__NSCFConstantString`.
    for src in [nsobj_cls, nsstr_cls] {
        let mut count = 0u32;
        // SAFETY: `class_copyMethodList` returns a malloc'd array of `count` Method handles.
        let list = unsafe { sys::class_copyMethodList(src, &mut count) };
        if !list.is_null() {
            for i in 0..count as usize {
                // SAFETY: `i < count`.
                let m = unsafe { *list.add(i) };
                // SAFETY: valid method handle.
                unsafe {
                    let s = sys::method_getName(m);
                    let imp = sys::method_getImplementation(m);
                    let types = sys::method_getTypeEncoding(m);
                    sys::class_replaceMethod(cstr_cls, s, imp, types);
                }
            }
            // SAFETY: `list` came from `class_copyMethodList` (`malloc`).
            unsafe { sys::free(list.cast::<c_void>()) };
        }
    }
    extern "C" fn const_noop_init(_cls: u64, _cmd: u64) {}
    // Install `NSObject` class methods (including `+initialize`) onto
    // `__NSCFConstantString`'s metaclass, since its superclass is NULL.
    // SAFETY: valid class pointer.
    let cstr_meta = unsafe { sys::object_getClass(cstr_cls) };
    if cstr_meta != 0 {
        let nsobj_meta = (&raw const sys::OBJC_METACLASS_NSOBJECT) as u64;
        let mut count = 0u32;
        // SAFETY: `class_copyMethodList` returns a malloc'd array.
        let list = unsafe { sys::class_copyMethodList(nsobj_meta, &mut count) };
        if !list.is_null() {
            for i in 0..count as usize {
                // SAFETY: `i < count`.
                let m = unsafe { *list.add(i) };
                // SAFETY: valid method handle.
                unsafe {
                    sys::class_replaceMethod(
                        cstr_meta,
                        sys::method_getName(m),
                        sys::method_getImplementation(m),
                        sys::method_getTypeEncoding(m),
                    );
                }
            }
            // SAFETY: `list` came from `malloc`.
            unsafe { sys::free(list.cast::<c_void>()) };
        }
        // SAFETY: valid metaclass and IMP.
        unsafe {
            sys::class_replaceMethod(
                cstr_meta,
                objc_class::sel(b"initialize\0"),
                const_noop_init as *const (),
                c"v16@0:8".as_ptr(),
            );
        }
    }
    extern "C" fn const_is_kind(_this: u64, _cmd: u64, cls: u64) -> i8 {
        let cstr_cls = (&raw const sys::__CFConstantStringClassReference) as u64;
        let nsstr_cls = class_ptr() as u64;
        let nsobj_cls = (&raw const sys::OBJC_CLASS_NSOBJECT) as u64;
        i8::from(cls == nsstr_cls || cls == nsobj_cls || cls == cstr_cls)
    }
    // SAFETY: valid class and method signature.
    unsafe {
        sys::class_replaceMethod(
            cstr_cls,
            objc_class::sel(b"isKindOfClass:\0"),
            const_is_kind as *const (),
            c"c24@0:8#16".as_ptr(),
        );
    }
    let _ = Shared(0u8);
}
