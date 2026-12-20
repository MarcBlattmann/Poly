//! CFAttributedString and CFMutableAttributedString
//! (`<CoreFoundation/CFAttributedString.h>`). Run-length attribute storage
//! lives in `poly_cf::attr_string`.

use crate::base::{self, Boolean, CFIndex, Header, Ref, id};
use crate::string::{self, CFRange};
use alloc::vec::Vec;
use poly_cf::attr_string::AttrRuns;

/// Smart-pointer wrapper over a retained CoreFoundation object reference so
/// `AttrRuns` maintains exact retain/release balance on every split, clone,
/// merge, slice, and replacement.
struct Retained(Ref);

impl Retained {
    fn from_borrowed(r: Ref) -> Self {
        Self(base::retain_opt(r))
    }

    fn as_ref(&self) -> Ref {
        self.0
    }
}

impl Clone for Retained {
    fn clone(&self) -> Self {
        Self(base::retain_opt(self.0))
    }
}

impl Drop for Retained {
    fn drop(&mut self) {
        base::release_opt(self.0);
    }
}

#[repr(C)]
pub struct AttributedString {
    h: Header,
    text: Ref,
    runs: AttrRuns<Retained>,
}

fn get<'a>(cf: Ref) -> &'a AttributedString {
    if base::type_of(cf) != id::ATTRIBUTED_STRING {
        base::crash("not a CFAttributedString");
    }
    // SAFETY: verified type id is `ATTRIBUTED_STRING`.
    unsafe { &*(cf as *const AttributedString) }
}

fn get_mut<'a>(cf: Ref) -> &'a mut AttributedString {
    if base::type_of(cf) != id::ATTRIBUTED_STRING {
        base::crash("not a CFAttributedString");
    }
    if !base::is_mutable(cf) {
        base::raise("NSInternalInconsistencyException", "mutating method sent to immutable object");
    }
    // SAFETY: verified mutable `AttributedString`; v0 is single-threaded.
    unsafe { &mut *(cf as *mut AttributedString) }
}

fn get_sync<'a>(cf: Ref) -> &'a AttributedString {
    if base::type_of(cf) != id::ATTRIBUTED_STRING {
        base::crash("not a CFAttributedString");
    }
    // SAFETY: verified type id is `ATTRIBUTED_STRING`; v0 is single-threaded.
    let m = unsafe { &mut *(cf as *mut AttributedString) };
    sync_length(m);
    m
}

fn cf_eq(a: &Retained, b: &Retained) -> bool {
    a.0 == b.0 || (!a.0.is_null() && !b.0.is_null() && base::equal(a.0, b.0))
}

fn collect_attrs(dict: Ref) -> Vec<(Vec<u16>, Retained)> {
    if dict.is_null() {
        return Vec::new();
    }
    let (keys, vals) = crate::dict::pairs(dict);
    keys.into_iter()
        .zip(vals)
        .filter(|(_, v)| !v.is_null())
        .map(|(k, v)| (string::units(k).to_vec(), Retained::from_borrowed(v)))
        .collect()
}

fn dict_from_attrs(alloc: Ref, attrs: &[(Vec<u16>, Retained)]) -> Ref {
    let mut keys = Vec::with_capacity(attrs.len());
    let mut vals = Vec::with_capacity(attrs.len());
    for (k, v) in attrs {
        keys.push(string::from_units(alloc, k.clone(), false));
        vals.push(v.as_ref());
    }
    let d = crate::dict::dictionary(alloc, &keys, &vals, &crate::dict::TYPE_KEYS, &crate::dict::TYPE_VALUES, false);
    for k in keys {
        base::release(k);
    }
    d
}

fn check_range(len: usize, r: CFRange) -> (usize, usize) {
    if r.location < 0 || r.length < 0 {
        base::raise("NSRangeException", "range out of bounds");
    }
    let start = r.location as usize;
    let length = r.length as usize;
    if start.checked_add(length).is_none_or(|end| end > len) {
        base::raise("NSRangeException", "range out of bounds");
    }
    (start, length)
}

fn sync_length(a: &mut AttributedString) {
    let len = string::CFStringGetLength(a.text).max(0) as usize;
    a.runs.sync_len(len, cf_eq);
}

/// # Safety
/// The object's retain count reached zero.
pub unsafe fn destroy(cf: Ref) {
    let text = get(cf).text;
    // SAFETY: `base::destroy` drops `runs` (releasing every `Retained` ref)
    // and frees the object allocation; then we release `text`.
    unsafe { base::destroy::<AttributedString>(cf) };
    base::release(text);
}

pub fn equal(a: Ref, b: Ref) -> bool {
    let x = get_sync(a);
    let y = get_sync(b);
    base::equal(x.text, y.text) && x.runs.eq_with(&y.runs, cf_eq)
}

pub fn hash(cf: Ref) -> u64 {
    base::hash(get(cf).text)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringGetTypeID() -> usize {
    id::ATTRIBUTED_STRING
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringCreate(alloc: Ref, str_ref: Ref, attributes: Ref) -> Ref {
    let units = if str_ref.is_null() { Vec::new() } else { string::units(str_ref).to_vec() };
    let len = units.len();
    let text = string::from_units(alloc, units, false);
    let mut runs = AttrRuns::new(len);
    if len > 0 && !attributes.is_null() {
        let attrs = collect_attrs(attributes);
        runs.set_attributes(0, len, &attrs, true, cf_eq);
    }
    base::make(alloc, id::ATTRIBUTED_STRING, false, |h| AttributedString { h, text, runs }) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringCreateWithSubstring(alloc: Ref, a_str: Ref, range: CFRange) -> Ref {
    let src = get_sync(a_str);
    let total = string::CFStringGetLength(src.text).max(0) as usize;
    let (start, len) = check_range(total, range);
    let sub_units = string::units(src.text)[start..start + len].to_vec();
    let text = string::from_units(alloc, sub_units, false);
    let runs = src.runs.slice(start, len);
    base::make(alloc, id::ATTRIBUTED_STRING, false, |h| AttributedString { h, text, runs }) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringCreateCopy(alloc: Ref, a_str: Ref) -> Ref {
    if !base::is_mutable(a_str) {
        return base::retain(a_str);
    }
    let src = get_sync(a_str);
    let text = string::from_units(alloc, string::units(src.text).to_vec(), false);
    let runs = src.runs.clone();
    base::make(alloc, id::ATTRIBUTED_STRING, false, |h| AttributedString { h, text, runs }) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringCreateMutable(alloc: Ref, _max_length: CFIndex) -> Ref {
    let text = string::from_units(alloc, Vec::new(), true);
    let runs = AttrRuns::new(0);
    base::make(alloc, id::ATTRIBUTED_STRING, true, |h| AttributedString { h, text, runs }) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringCreateMutableCopy(alloc: Ref, _max_length: CFIndex, a_str: Ref) -> Ref {
    let src = get_sync(a_str);
    let text = string::from_units(alloc, string::units(src.text).to_vec(), true);
    let runs = src.runs.clone();
    base::make(alloc, id::ATTRIBUTED_STRING, true, |h| AttributedString { h, text, runs }) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringGetString(a_str: Ref) -> Ref {
    get(a_str).text
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringGetMutableString(a_str: Ref) -> Ref {
    get_mut(a_str).text
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringGetLength(a_str: Ref) -> CFIndex {
    string::CFStringGetLength(get(a_str).text)
}

/// # Safety
/// `effective_range` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn CFAttributedStringGetAttributes(
    a_str: Ref,
    loc: CFIndex,
    effective_range: *mut CFRange,
) -> Ref {
    let a = get_sync(a_str);
    let total = a.runs.total_len();
    if loc < 0 || (loc as usize) >= total {
        base::raise("NSRangeException", "index out of bounds");
    }
    let Some((attrs, range)) = a.runs.attributes_at(loc as usize) else {
        base::raise("NSRangeException", "index out of bounds");
    };
    if !effective_range.is_null() {
        // SAFETY: caller guarantees `effective_range` is writable.
        unsafe {
            *effective_range =
                CFRange { location: range.start as CFIndex, length: (range.end - range.start) as CFIndex };
        }
    }
    dict_from_attrs(core::ptr::null(), attrs)
}

/// # Safety
/// `longest_effective_range` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn CFAttributedStringGetAttributesAndLongestEffectiveRange(
    a_str: Ref,
    loc: CFIndex,
    in_range: CFRange,
    longest_effective_range: *mut CFRange,
) -> Ref {
    let a = get_sync(a_str);
    let total = a.runs.total_len();
    let (lim_start, lim_len) = check_range(total, in_range);
    if loc < 0 || (loc as usize) >= total {
        base::raise("NSRangeException", "index out of bounds");
    }
    let Some((attrs, range)) = a.runs.attributes_at_limited(loc as usize, lim_start..lim_start + lim_len) else {
        base::raise("NSRangeException", "index out of bounds");
    };
    if !longest_effective_range.is_null() {
        // SAFETY: caller guarantees `longest_effective_range` is writable.
        unsafe {
            *longest_effective_range =
                CFRange { location: range.start as CFIndex, length: (range.end - range.start) as CFIndex };
        }
    }
    dict_from_attrs(core::ptr::null(), attrs)
}

/// # Safety
/// `effective_range` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn CFAttributedStringGetAttribute(
    a_str: Ref,
    loc: CFIndex,
    attr_name: Ref,
    effective_range: *mut CFRange,
) -> Ref {
    let total = string::CFStringGetLength(get(a_str).text);
    // SAFETY: delegates pointer validity contract.
    unsafe {
        CFAttributedStringGetAttributeAndLongestEffectiveRange(
            a_str,
            loc,
            attr_name,
            CFRange { location: 0, length: total },
            effective_range,
        )
    }
}

/// # Safety
/// `longest_effective_range` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn CFAttributedStringGetAttributeAndLongestEffectiveRange(
    a_str: Ref,
    loc: CFIndex,
    attr_name: Ref,
    in_range: CFRange,
    longest_effective_range: *mut CFRange,
) -> Ref {
    let a = get_sync(a_str);
    let total = a.runs.total_len();
    let (lim_start, lim_len) = check_range(total, in_range);
    if loc < 0 || (loc as usize) >= total {
        base::raise("NSRangeException", "index out of bounds");
    }
    let key = string::units(attr_name);
    let Some((val, range)) = a.runs.attribute_at(loc as usize, &key, lim_start..lim_start + lim_len, cf_eq) else {
        base::raise("NSRangeException", "index out of bounds");
    };
    if !longest_effective_range.is_null() {
        // SAFETY: caller guarantees `longest_effective_range` is writable.
        unsafe {
            *longest_effective_range =
                CFRange { location: range.start as CFIndex, length: (range.end - range.start) as CFIndex };
        }
    }
    val.map_or(core::ptr::null(), Retained::as_ref)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringReplaceString(a_str: Ref, range: CFRange, replacement: Ref) {
    let a = get_mut(a_str);
    sync_length(a);
    let total = a.runs.total_len();
    let (start, len) = check_range(total, range);
    let new_len = if replacement.is_null() { 0 } else { string::CFStringGetLength(replacement).max(0) as usize };
    let inherited = a.runs.inherited_attributes(start, len);
    if replacement.is_null() {
        string::CFStringDelete(a.text, range);
    } else {
        string::CFStringReplace(a.text, range, replacement);
    }
    a.runs.replace_range(start, len, new_len, &inherited, cf_eq);
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringReplaceAttributedString(a_str: Ref, range: CFRange, replacement: Ref) {
    // Snapshot `replacement` first so self-replacement (`a_str == replacement`)
    // never creates aliased mutable and immutable references.
    let (rep_text, rep_vec) = {
        let src = get_sync(replacement);
        (string::from_units(core::ptr::null(), string::units(src.text).to_vec(), false), src.runs.runs().to_vec())
    };
    let a = get_mut(a_str);
    sync_length(a);
    let total = a.runs.total_len();
    let (start, len) = check_range(total, range);
    string::CFStringReplace(a.text, range, rep_text);
    base::release(rep_text);
    a.runs.replace_with_runs(start, len, rep_vec, cf_eq);
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringSetAttributes(
    a_str: Ref,
    range: CFRange,
    replacement: Ref,
    clear_other_attributes: Boolean,
) {
    let a = get_mut(a_str);
    sync_length(a);
    let total = a.runs.total_len();
    let (start, len) = check_range(total, range);
    let attrs = collect_attrs(replacement);
    a.runs.set_attributes(start, len, &attrs, clear_other_attributes != 0, cf_eq);
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringSetAttribute(a_str: Ref, range: CFRange, attr_name: Ref, value: Ref) {
    let a = get_mut(a_str);
    sync_length(a);
    let total = a.runs.total_len();
    let (start, len) = check_range(total, range);
    if attr_name.is_null() {
        return;
    }
    if value.is_null() {
        let key = string::units(attr_name);
        a.runs.remove_attribute(start, len, &key, cf_eq);
        return;
    }
    if len == 0 {
        return;
    }
    let key = string::units(attr_name).to_vec();
    a.runs.set_attribute(start, len, key, Retained::from_borrowed(value), cf_eq);
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringRemoveAttribute(a_str: Ref, range: CFRange, attr_name: Ref) {
    let a = get_mut(a_str);
    sync_length(a);
    let total = a.runs.total_len();
    let (start, len) = check_range(total, range);
    if attr_name.is_null() {
        return;
    }
    let key = string::units(attr_name);
    a.runs.remove_attribute(start, len, &key, cf_eq);
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringBeginEditing(_a_str: Ref) {}

#[unsafe(no_mangle)]
pub extern "C" fn CFAttributedStringEndEditing(_a_str: Ref) {}
