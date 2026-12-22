//! `NSArray`, `NSMutableArray`, `NSDictionary`, `NSMutableDictionary`, `NSSet`,
//! and `NSMutableSet` — toll-free bridged to CoreFoundation collections with
//! Objective-C aware retain/release/equal/hash/copy callbacks.

use crate::exception;
use crate::objc_class::{
    self, ClassObj, cf_copy_self, cf_hash, cf_is_equal, cf_release, cf_retain, cf_retain_count, define_class, m,
};
use crate::string;
use crate::sys::{
    self, Boolean, CFArrayCallBacks, CFDictionaryKeyCallBacks, CFDictionaryValueCallBacks, CFIndex, CFSetCallBacks, Ref,
};
use alloc::string::String;
use alloc::vec::Vec;

// ---- ObjC-aware CoreFoundation callback tables -----------------------------

unsafe extern "C" fn cb_retain(_alloc: Ref, val: Ref) -> Ref {
    objc_class::retain(val as u64) as Ref
}

unsafe extern "C" fn cb_copy_key(_alloc: Ref, val: Ref) -> Ref {
    let copied = objc_class::send1(val as u64, objc_class::sel(b"copyWithZone:\0"), 0);
    if copied != 0 { copied as Ref } else { objc_class::retain(val as u64) as Ref }
}

unsafe extern "C" fn cb_release(_alloc: Ref, val: Ref) {
    objc_class::release(val as u64);
}

unsafe extern "C" fn cb_desc(val: Ref) -> Ref {
    let d = objc_class::send0(val as u64, objc_class::sel(b"description\0"));
    if d != 0 { objc_class::retain(d) as Ref } else { string::from_rust_str_owned("(null)") as Ref }
}

unsafe extern "C" fn cb_equal(a: Ref, b: Ref) -> Boolean {
    if a == b {
        return 1;
    }
    if a.is_null() || b.is_null() {
        return 0;
    }
    let r = objc_class::send1(a as u64, objc_class::sel(b"isEqual:\0"), b as u64) as i8;
    u8::from(r != 0)
}

unsafe extern "C" fn cb_hash(val: Ref) -> usize {
    if val.is_null() {
        return 0;
    }
    objc_class::send0(val as u64, objc_class::sel(b"hash\0")) as usize
}

pub static OBJC_ARRAY_CALLBACKS: CFArrayCallBacks = CFArrayCallBacks {
    version: 0,
    retain: Some(cb_retain),
    release: Some(cb_release),
    copy_description: Some(cb_desc),
    equal: Some(cb_equal),
};

pub static OBJC_DICT_KEY_CALLBACKS: CFDictionaryKeyCallBacks = CFDictionaryKeyCallBacks {
    version: 0,
    retain: Some(cb_copy_key),
    release: Some(cb_release),
    copy_description: Some(cb_desc),
    equal: Some(cb_equal),
    hash: Some(cb_hash),
};

pub static OBJC_DICT_VAL_CALLBACKS: CFDictionaryValueCallBacks = CFDictionaryValueCallBacks {
    version: 0,
    retain: Some(cb_retain),
    release: Some(cb_release),
    copy_description: Some(cb_desc),
    equal: Some(cb_equal),
};

pub static OBJC_SET_CALLBACKS: CFSetCallBacks = CFSetCallBacks {
    version: 0,
    retain: Some(cb_retain),
    release: Some(cb_release),
    copy_description: Some(cb_desc),
    equal: Some(cb_equal),
    hash: Some(cb_hash),
};

// ---- Helpers ---------------------------------------------------------------

pub fn array_from_slice_owned(items: &[u64]) -> u64 {
    let ptrs: Vec<Ref> = items.iter().map(|&x| x as Ref).collect();
    let ptr = if ptrs.is_empty() { core::ptr::null() } else { ptrs.as_ptr() };
    // SAFETY: `ptrs` holds `ptrs.len()` valid ObjC object pointers.
    unsafe { sys::CFArrayCreate(core::ptr::null(), ptr, ptrs.len() as CFIndex, &OBJC_ARRAY_CALLBACKS) as u64 }
}

pub fn array_from_slice(items: &[u64]) -> u64 {
    objc_class::autorelease(array_from_slice_owned(items))
}

pub fn dict_from_pairs_owned(pairs: &[(u64, u64)]) -> u64 {
    let mut keys: Vec<Ref> = Vec::with_capacity(pairs.len());
    let mut vals: Vec<Ref> = Vec::with_capacity(pairs.len());
    for &(k, v) in pairs {
        keys.push(k as Ref);
        vals.push(v as Ref);
    }
    let kp = if keys.is_empty() { core::ptr::null() } else { keys.as_ptr() };
    let vp = if vals.is_empty() { core::ptr::null() } else { vals.as_ptr() };
    // SAFETY: `keys` and `vals` have equal lengths.
    unsafe {
        sys::CFDictionaryCreate(
            core::ptr::null(),
            kp,
            vp,
            pairs.len() as CFIndex,
            &OBJC_DICT_KEY_CALLBACKS,
            &OBJC_DICT_VAL_CALLBACKS,
        ) as u64
    }
}

pub fn dict_from_pairs(pairs: &[(u64, u64)]) -> u64 {
    objc_class::autorelease(dict_from_pairs_owned(pairs))
}

/// `NSFastEnumerationState` (`<Foundation/NSEnumerator.h>`).
#[repr(C)]
struct FastEnumState {
    state: usize,
    items_ptr: *mut u64,
    mutations_ptr: *mut usize,
    extra: [usize; 5],
}

static NO_MUTATIONS: usize = 0;

// ---- NSArray ---------------------------------------------------------------

extern "C" fn ca_array(_cls: u64, _cmd: u64) -> u64 {
    array_from_slice(&[])
}

extern "C" fn ca_array_with_objects_count(_cls: u64, _cmd: u64, objects: *const u64, count: usize) -> u64 {
    if count == 0 {
        return array_from_slice(&[]);
    }
    if objects.is_null() {
        exception::throw_invalid_arg("arrayWithObjects:count: NULL pointer with nonzero count");
    }
    let mut items = Vec::with_capacity(count);
    for i in 0..count {
        // SAFETY: caller passes an array of `count` object pointers.
        let obj = unsafe { *objects.add(i) };
        if obj == 0 {
            exception::throw_invalid_arg("arrayWithObjects:count: attempt to insert nil object");
        }
        items.push(obj);
    }
    array_from_slice(&items)
}

extern "C" fn ia_count(this: u64, _cmd: u64) -> usize {
    // SAFETY: `this` is a valid CFArray.
    unsafe { sys::CFArrayGetCount(this as Ref).max(0) as usize }
}

extern "C" fn ia_object_at_index(this: u64, _cmd: u64, idx: usize) -> u64 {
    let count = ia_count(this, _cmd);
    if idx >= count {
        exception::throw_range("NSArray objectAtIndex: index beyond bounds");
    }
    // SAFETY: `idx < count`.
    unsafe { sys::CFArrayGetValueAtIndex(this as Ref, idx as CFIndex) as u64 }
}

extern "C" fn ia_first_object(this: u64, _cmd: u64) -> u64 {
    if ia_count(this, _cmd) == 0 { 0 } else { ia_object_at_index(this, _cmd, 0) }
}

extern "C" fn ia_last_object(this: u64, _cmd: u64) -> u64 {
    let n = ia_count(this, _cmd);
    if n == 0 { 0 } else { ia_object_at_index(this, _cmd, n - 1) }
}

extern "C" fn ia_index_of_object(this: u64, _cmd: u64, obj: u64) -> usize {
    let n = ia_count(this, _cmd);
    let sel_eq = objc_class::sel(b"isEqual:\0");
    for i in 0..n {
        let cur = ia_object_at_index(this, _cmd, i);
        if cur == obj || (cur != 0 && obj != 0 && objc_class::send1(cur, sel_eq, obj) as i8 != 0) {
            return i;
        }
    }
    usize::MAX // NSNotFound
}

extern "C" fn ia_contains_object(this: u64, _cmd: u64, obj: u64) -> i8 {
    i8::from(ia_index_of_object(this, _cmd, obj) != usize::MAX)
}

extern "C" fn ia_components_joined(this: u64, _cmd: u64, sep: u64) -> u64 {
    let sep_str = if sep == 0 { String::new() } else { string::to_rust_string(sep) };
    let n = ia_count(this, _cmd);
    let sel_desc = objc_class::sel(b"description\0");
    let mut out = String::new();
    for i in 0..n {
        if i > 0 {
            out.push_str(&sep_str);
        }
        let item = ia_object_at_index(this, _cmd, i);
        let d = objc_class::send0(item, sel_desc);
        out.push_str(&string::to_rust_string(d));
    }
    string::from_rust_str(&out)
}

extern "C" fn ia_is_equal_to_array(this: u64, _cmd: u64, other: u64) -> i8 {
    if this == other {
        return 1;
    }
    if other == 0 {
        return 0;
    }
    let n = ia_count(this, _cmd);
    let m = objc_class::send0(other, objc_class::sel(b"count\0")) as usize;
    if n != m {
        return 0;
    }
    let sel_at = objc_class::sel(b"objectAtIndex:\0");
    let sel_eq = objc_class::sel(b"isEqual:\0");
    for i in 0..n {
        let a = ia_object_at_index(this, _cmd, i);
        let b = objc_class::send1(other, sel_at, i as u64);
        if a != b && objc_class::send1(a, sel_eq, b) as i8 == 0 {
            return 0;
        }
    }
    1
}

extern "C" fn ia_description(this: u64, _cmd: u64) -> u64 {
    let n = ia_count(this, _cmd);
    let sel_desc = objc_class::sel(b"description\0");
    let mut owned = Vec::with_capacity(n);
    for i in 0..n {
        let item = ia_object_at_index(this, _cmd, i);
        let d = objc_class::send0(item, sel_desc);
        owned.push(string::to_rust_string(d));
    }
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    string::from_rust_str(&poly_foundation::format::format_array_description(&refs))
}

extern "C" fn ia_sorted_using_selector(this: u64, _cmd: u64, sel_cmp: u64) -> u64 {
    let n = ia_count(this, _cmd);
    let mut items: Vec<u64> = (0..n).map(|i| ia_object_at_index(this, _cmd, i)).collect();
    items.sort_by(|&a, &b| {
        let ord = objc_class::send1(a, sel_cmp, b) as isize;
        ord.cmp(&0)
    });
    array_from_slice(&items)
}

extern "C" fn ia_mutable_copy(this: u64, _cmd: u64, _zone: u64) -> u64 {
    // SAFETY: creates a mutable CFArray copy.
    unsafe { sys::CFArrayCreateMutableCopy(core::ptr::null(), 0, this as Ref) as u64 }
}

extern "C" fn ia_fast_enum(this: u64, _cmd: u64, state_ptr: *mut FastEnumState, buf: *mut u64, len: usize) -> usize {
    if state_ptr.is_null() || buf.is_null() || len == 0 {
        return 0;
    }
    // SAFETY: caller provides valid `NSFastEnumerationState` and `len`-slot stack buffer.
    let st = unsafe { &mut *state_ptr };
    let total = ia_count(this, _cmd);
    let pos = st.state;
    if pos >= total {
        return 0;
    }
    let take = (total - pos).min(len);
    for i in 0..take {
        // SAFETY: `i < take <= len`.
        unsafe { *buf.add(i) = ia_object_at_index(this, _cmd, pos + i) };
    }
    st.state = pos + take;
    st.items_ptr = buf;
    st.mutations_ptr = (&raw const NO_MUTATIONS) as *mut usize;
    take
}

extern "C" fn ia_init(_this: u64, _cmd: u64) -> u64 {
    array_from_slice_owned(&[])
}

extern "C" fn ia_init_with_objects_count(_this: u64, _cmd: u64, objects: *const u64, count: usize) -> u64 {
    if count == 0 {
        return array_from_slice_owned(&[]);
    }
    if objects.is_null() {
        exception::throw_invalid_arg("initWithObjects:count: NULL pointer with nonzero count");
    }
    let mut items = Vec::with_capacity(count);
    for i in 0..count {
        // SAFETY: caller passes an array of `count` object pointers.
        let obj = unsafe { *objects.add(i) };
        if obj == 0 {
            exception::throw_invalid_arg("initWithObjects:count: attempt to insert nil object");
        }
        items.push(obj);
    }
    array_from_slice_owned(&items)
}

extern "C" fn ia_init_with_array(_this: u64, _cmd: u64, other: u64) -> u64 {
    if other == 0 {
        return array_from_slice_owned(&[]);
    }
    // SAFETY: `other` is a valid CFArray.
    unsafe { sys::CFArrayCreateCopy(core::ptr::null(), other as Ref) as u64 }
}

extern "C" fn ca_array_with_object(_cls: u64, _cmd: u64, obj: u64) -> u64 {
    if obj == 0 {
        exception::throw_invalid_arg("arrayWithObject: attempt to insert nil object");
    }
    array_from_slice(&[obj])
}

extern "C" fn ca_array_with_array(_cls: u64, _cmd: u64, other: u64) -> u64 {
    if other == 0 {
        return array_from_slice(&[]);
    }
    // SAFETY: `other` is a valid CFArray.
    let cf = unsafe { sys::CFArrayCreateCopy(core::ptr::null(), other as Ref) };
    objc_class::autorelease(cf as u64)
}

define_class! {
    name: "NSArray",
    class_sym: "OBJC_CLASS_$_NSArray",
    meta_sym: "OBJC_METACLASS_$_NSArray",
    class_ident: ARRAY_CLASS,
    meta_ident: ARRAY_META,
    super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
    super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
    instance_size: 32,
    instance_methods: [
        m!("init", "@16@0:8", ia_init),
        m!("initWithObjects:count:", "@32@0:8r^@16Q24", ia_init_with_objects_count),
        m!("initWithArray:", "@24@0:8@16", ia_init_with_array),
        m!("retain", "@16@0:8", cf_retain),
        m!("release", "Vv16@0:8", cf_release),
        m!("retainCount", "Q16@0:8", cf_retain_count),
        m!("hash", "Q16@0:8", cf_hash),
        m!("isEqual:", "c24@0:8@16", ia_is_equal_to_array),
        m!("isEqualToArray:", "c24@0:8@16", ia_is_equal_to_array),
        m!("copyWithZone:", "@24@0:8^{_NSZone=}16", cf_copy_self),
        m!("mutableCopyWithZone:", "@24@0:8^{_NSZone=}16", ia_mutable_copy),
        m!("count", "Q16@0:8", ia_count),
        m!("objectAtIndex:", "@24@0:8Q16", ia_object_at_index),
        m!("objectAtIndexedSubscript:", "@24@0:8Q16", ia_object_at_index),
        m!("firstObject", "@16@0:8", ia_first_object),
        m!("lastObject", "@16@0:8", ia_last_object),
        m!("indexOfObject:", "Q24@0:8@16", ia_index_of_object),
        m!("containsObject:", "c24@0:8@16", ia_contains_object),
        m!("componentsJoinedByString:", "@24@0:8@16", ia_components_joined),
        m!("description", "@16@0:8", ia_description),
        m!("sortedArrayUsingSelector:", "@24@0:8:16", ia_sorted_using_selector),
        m!("countByEnumeratingWithState:objects:count:", "Q40@0:8^{?=Q^@^Q[5Q]}16^@24Q32", ia_fast_enum),
    ],
    class_methods: [
        m!("array", "@16@0:8", ca_array),
        m!("arrayWithObject:", "@24@0:8@16", ca_array_with_object),
        m!("arrayWithArray:", "@24@0:8@16", ca_array_with_array),
        m!("arrayWithObjects:count:", "@32@0:8r^@16Q24", ca_array_with_objects_count),
    ]
}

// ---- NSMutableArray --------------------------------------------------------

extern "C" fn cma_array(_cls: u64, _cmd: u64) -> u64 {
    // SAFETY: creates an empty mutable CFArray.
    let cf = unsafe { sys::CFArrayCreateMutable(core::ptr::null(), 0, &OBJC_ARRAY_CALLBACKS) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn cma_array_with_capacity(_cls: u64, _cmd: u64, _cap: usize) -> u64 {
    cma_array(_cls, _cmd)
}

extern "C" fn cma_array_with_array(_cls: u64, _cmd: u64, arr: u64) -> u64 {
    if arr == 0 {
        return cma_array(_cls, _cmd);
    }
    // SAFETY: creates a mutable copy of `arr`.
    let cf = unsafe { sys::CFArrayCreateMutableCopy(core::ptr::null(), 0, arr as Ref) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn ima_init(_this: u64, _cmd: u64) -> u64 {
    // SAFETY: returns owned empty mutable CFArray.
    unsafe { sys::CFArrayCreateMutable(core::ptr::null(), 0, &OBJC_ARRAY_CALLBACKS) as u64 }
}

extern "C" fn ima_init_with_capacity(_this: u64, _cmd: u64, _cap: usize) -> u64 {
    ima_init(_this, _cmd)
}

extern "C" fn ima_init_with_array(_this: u64, _cmd: u64, arr: u64) -> u64 {
    if arr == 0 {
        return ima_init(_this, _cmd);
    }
    // SAFETY: returns owned mutable CFArray copy.
    unsafe { sys::CFArrayCreateMutableCopy(core::ptr::null(), 0, arr as Ref) as u64 }
}

extern "C" fn ima_add_object(this: u64, _cmd: u64, obj: u64) {
    if obj == 0 {
        exception::throw_invalid_arg("NSMutableArray addObject: object cannot be nil");
    }
    // SAFETY: `this` is a mutable CFArray.
    unsafe { sys::CFArrayAppendValue(this as Ref, obj as Ref) };
}

extern "C" fn ima_insert_object(this: u64, _cmd: u64, obj: u64, idx: usize) {
    if obj == 0 {
        exception::throw_invalid_arg("NSMutableArray insertObject:atIndex: object cannot be nil");
    }
    let n = ia_count(this, _cmd);
    if idx > n {
        exception::throw_range("NSMutableArray insertObject:atIndex: index beyond bounds");
    }
    // SAFETY: `idx <= n`.
    unsafe { sys::CFArrayInsertValueAtIndex(this as Ref, idx as CFIndex, obj as Ref) };
}

extern "C" fn ima_remove_at(this: u64, _cmd: u64, idx: usize) {
    let n = ia_count(this, _cmd);
    if idx >= n {
        exception::throw_range("NSMutableArray removeObjectAtIndex: index beyond bounds");
    }
    // SAFETY: `idx < n`.
    unsafe { sys::CFArrayRemoveValueAtIndex(this as Ref, idx as CFIndex) };
}

extern "C" fn ima_remove_object(this: u64, cmd: u64, obj: u64) {
    if obj == 0 {
        return;
    }
    let sel_eq = objc_class::sel(b"isEqual:\0");
    let mut i = ia_count(this, cmd);
    while i > 0 {
        i -= 1;
        let cur = ia_object_at_index(this, cmd, i);
        if cur == obj || (cur != 0 && objc_class::send1(cur, sel_eq, obj) as i8 != 0) {
            // SAFETY: `i` is in bounds.
            unsafe { sys::CFArrayRemoveValueAtIndex(this as Ref, i as CFIndex) };
        }
    }
}

extern "C" fn ima_remove_last(this: u64, cmd: u64) {
    let n = ia_count(this, cmd);
    if n > 0 {
        // SAFETY: `n - 1` is in bounds.
        unsafe { sys::CFArrayRemoveValueAtIndex(this as Ref, (n - 1) as CFIndex) };
    }
}

extern "C" fn ima_remove_all(this: u64, _cmd: u64) {
    // SAFETY: `this` is a mutable CFArray.
    unsafe { sys::CFArrayRemoveAllValues(this as Ref) };
}

extern "C" fn ima_copy_immutable(this: u64, _cmd: u64, _zone: u64) -> u64 {
    // SAFETY: creates an immutable CFArray copy.
    unsafe { sys::CFArrayCreateCopy(core::ptr::null(), this as Ref) as u64 }
}

pub mod mutable_array {
    use super::*;
    define_class! {
        name: "NSMutableArray",
        class_sym: "OBJC_CLASS_$_NSMutableArray",
        meta_sym: "OBJC_METACLASS_$_NSMutableArray",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const super::ARRAY_CLASS.0,
        super_meta: &raw const super::ARRAY_META.0,
        instance_size: 32,
        instance_methods: [
            m!("init", "@16@0:8", ima_init),
            m!("initWithCapacity:", "@24@0:8Q16", ima_init_with_capacity),
            m!("initWithArray:", "@24@0:8@16", ima_init_with_array),
            m!("copyWithZone:", "@24@0:8^{_NSZone=}16", ima_copy_immutable),
            m!("addObject:", "v24@0:8@16", ima_add_object),
            m!("insertObject:atIndex:", "v32@0:8@16Q24", ima_insert_object),
            m!("removeObjectAtIndex:", "v24@0:8Q16", ima_remove_at),
            m!("removeObject:", "v24@0:8@16", ima_remove_object),
            m!("removeLastObject", "v16@0:8", ima_remove_last),
            m!("removeAllObjects", "v16@0:8", ima_remove_all),
        ],
        class_methods: [
            m!("array", "@16@0:8", cma_array),
            m!("arrayWithCapacity:", "@24@0:8Q16", cma_array_with_capacity),
            m!("arrayWithArray:", "@24@0:8@16", cma_array_with_array),
        ]
    }
}

// ---- NSDictionary ----------------------------------------------------------

extern "C" fn cd_dict(_cls: u64, _cmd: u64) -> u64 {
    dict_from_pairs(&[])
}

extern "C" fn cd_dict_with_obj_for_key(_cls: u64, _cmd: u64, obj: u64, key: u64) -> u64 {
    if obj == 0 || key == 0 {
        exception::throw_invalid_arg("dictionaryWithObject:forKey: nil key or value");
    }
    dict_from_pairs(&[(key, obj)])
}

extern "C" fn cd_dict_with_dict(_cls: u64, _cmd: u64, other: u64) -> u64 {
    if other == 0 {
        return dict_from_pairs(&[]);
    }
    // SAFETY: `other` is a valid CFDictionary.
    let cf = unsafe { sys::CFDictionaryCreateCopy(core::ptr::null(), other as Ref) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn cd_dict_with_objects_for_keys(
    _cls: u64,
    _cmd: u64,
    objects: *const u64,
    keys: *const u64,
    count: usize,
) -> u64 {
    if count == 0 {
        return dict_from_pairs(&[]);
    }
    if objects.is_null() || keys.is_null() {
        exception::throw_invalid_arg("dictionaryWithObjects:forKeys:count: NULL pointer");
    }
    // Spec: duplicate equal keys keep the FIRST pair!
    let mut pairs: Vec<(u64, u64)> = Vec::with_capacity(count);
    let sel_eq = objc_class::sel(b"isEqual:\0");
    for i in 0..count {
        // SAFETY: caller supplies `count` pointers in both `objects` and `keys`.
        let v = unsafe { *objects.add(i) };
        // SAFETY: as above.
        let k = unsafe { *keys.add(i) };
        if k == 0 || v == 0 {
            exception::throw_invalid_arg("dictionaryWithObjects:forKeys:count: nil key or value");
        }
        let dup = pairs.iter().any(|&(ek, _)| ek == k || objc_class::send1(ek, sel_eq, k) as i8 != 0);
        if !dup {
            pairs.push((k, v));
        }
    }
    dict_from_pairs(&pairs)
}

extern "C" fn id_count(this: u64, _cmd: u64) -> usize {
    // SAFETY: `this` is a valid CFDictionary.
    unsafe { sys::CFDictionaryGetCount(this as Ref).max(0) as usize }
}

extern "C" fn id_object_for_key(this: u64, _cmd: u64, key: u64) -> u64 {
    if key == 0 {
        return 0;
    }
    // SAFETY: `this` is a valid CFDictionary.
    unsafe { sys::CFDictionaryGetValue(this as Ref, key as Ref) as u64 }
}

extern "C" fn id_all_keys(this: u64, _cmd: u64) -> u64 {
    let n = id_count(this, _cmd);
    let mut keys: Vec<Ref> = alloc::vec![core::ptr::null(); n];
    if n > 0 {
        // SAFETY: `keys` has `n` slots.
        unsafe { sys::CFDictionaryGetKeysAndValues(this as Ref, keys.as_mut_ptr(), core::ptr::null_mut()) };
    }
    let u64s: Vec<u64> = keys.into_iter().map(|p| p as u64).collect();
    array_from_slice(&u64s)
}

extern "C" fn id_is_equal_to_dict(this: u64, _cmd: u64, other: u64) -> i8 {
    if this == other {
        return 1;
    }
    if other == 0 {
        return 0;
    }
    let n = id_count(this, _cmd);
    let m = objc_class::send0(other, objc_class::sel(b"count\0")) as usize;
    if n != m {
        return 0;
    }
    let mut keys: Vec<Ref> = alloc::vec![core::ptr::null(); n];
    let mut vals: Vec<Ref> = alloc::vec![core::ptr::null(); n];
    if n > 0 {
        // SAFETY: both slices have `n` slots.
        unsafe { sys::CFDictionaryGetKeysAndValues(this as Ref, keys.as_mut_ptr(), vals.as_mut_ptr()) };
    }
    let sel_get = objc_class::sel(b"objectForKey:\0");
    let sel_eq = objc_class::sel(b"isEqual:\0");
    for i in 0..n {
        let k = keys[i] as u64;
        let va = vals[i] as u64;
        let vb = objc_class::send1(other, sel_get, k);
        if vb == 0 || (va != vb && objc_class::send1(va, sel_eq, vb) as i8 == 0) {
            return 0;
        }
    }
    1
}

extern "C" fn id_description(this: u64, _cmd: u64) -> u64 {
    let n = id_count(this, _cmd);
    let mut keys: Vec<Ref> = alloc::vec![core::ptr::null(); n];
    let mut vals: Vec<Ref> = alloc::vec![core::ptr::null(); n];
    if n > 0 {
        // SAFETY: both slices have `n` slots.
        unsafe { sys::CFDictionaryGetKeysAndValues(this as Ref, keys.as_mut_ptr(), vals.as_mut_ptr()) };
    }
    let sel_desc = objc_class::sel(b"description\0");
    let mut owned = Vec::with_capacity(n);
    for i in 0..n {
        let kd = string::to_rust_string(objc_class::send0(keys[i] as u64, sel_desc));
        let vd = string::to_rust_string(objc_class::send0(vals[i] as u64, sel_desc));
        owned.push((kd, vd));
    }
    let refs: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    string::from_rust_str(&poly_foundation::format::format_dict_description(&refs))
}

extern "C" fn id_init(_this: u64, _cmd: u64) -> u64 {
    dict_from_pairs_owned(&[])
}

extern "C" fn id_init_with_dict(_this: u64, _cmd: u64, other: u64) -> u64 {
    if other == 0 {
        return dict_from_pairs_owned(&[]);
    }
    // SAFETY: `other` is a valid CFDictionary.
    unsafe { sys::CFDictionaryCreateCopy(core::ptr::null(), other as Ref) as u64 }
}

extern "C" fn id_init_with_objects_for_keys(
    _this: u64,
    _cmd: u64,
    objects: *const u64,
    keys: *const u64,
    count: usize,
) -> u64 {
    if count == 0 {
        return dict_from_pairs_owned(&[]);
    }
    if objects.is_null() || keys.is_null() {
        exception::throw_invalid_arg("initWithObjects:forKeys:count: NULL pointer");
    }
    let mut pairs: Vec<(u64, u64)> = Vec::with_capacity(count);
    let sel_eq = objc_class::sel(b"isEqual:\0");
    for i in 0..count {
        // SAFETY: caller supplies `count` pointers in both `objects` and `keys`.
        let v = unsafe { *objects.add(i) };
        // SAFETY: as above.
        let k = unsafe { *keys.add(i) };
        if k == 0 || v == 0 {
            exception::throw_invalid_arg("initWithObjects:forKeys:count: nil key or value");
        }
        let dup = pairs.iter().any(|&(ek, _)| ek == k || objc_class::send1(ek, sel_eq, k) as i8 != 0);
        if !dup {
            pairs.push((k, v));
        }
    }
    dict_from_pairs_owned(&pairs)
}

extern "C" fn id_all_values(this: u64, _cmd: u64) -> u64 {
    let n = id_count(this, _cmd);
    let mut vals: Vec<Ref> = alloc::vec![core::ptr::null(); n];
    if n > 0 {
        // SAFETY: `vals` has `n` slots.
        unsafe { sys::CFDictionaryGetKeysAndValues(this as Ref, core::ptr::null_mut(), vals.as_mut_ptr()) };
    }
    let u64s: Vec<u64> = vals.into_iter().map(|p| p as u64).collect();
    array_from_slice(&u64s)
}

extern "C" fn id_fast_enum(this: u64, cmd: u64, state_ptr: *mut FastEnumState, buf: *mut u64, len: usize) -> usize {
    if state_ptr.is_null() || buf.is_null() || len == 0 {
        return 0;
    }
    // SAFETY: caller provides valid `NSFastEnumerationState` and `len`-slot stack buffer.
    let st = unsafe { &mut *state_ptr };
    let total = id_count(this, cmd);
    let pos = st.state;
    if pos >= total {
        return 0;
    }
    let mut keys: Vec<Ref> = alloc::vec![core::ptr::null(); total];
    // SAFETY: `keys` has `total` slots.
    unsafe { sys::CFDictionaryGetKeysAndValues(this as Ref, keys.as_mut_ptr(), core::ptr::null_mut()) };
    let take = (total - pos).min(len);
    for i in 0..take {
        // SAFETY: `i < take <= len`.
        unsafe { *buf.add(i) = keys[pos + i] as u64 };
    }
    st.state = pos + take;
    st.items_ptr = buf;
    st.mutations_ptr = (&raw const NO_MUTATIONS) as *mut usize;
    take
}

extern "C" fn id_mutable_copy(this: u64, _cmd: u64, _zone: u64) -> u64 {
    // SAFETY: creates a mutable CFDictionary copy.
    unsafe { sys::CFDictionaryCreateMutableCopy(core::ptr::null(), 0, this as Ref) as u64 }
}

pub mod dict {
    use super::*;
    define_class! {
        name: "NSDictionary",
        class_sym: "OBJC_CLASS_$_NSDictionary",
        meta_sym: "OBJC_METACLASS_$_NSDictionary",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 32,
        instance_methods: [
            m!("init", "@16@0:8", id_init),
            m!("initWithDictionary:", "@24@0:8@16", id_init_with_dict),
            m!("initWithObjects:forKeys:count:", "@40@0:8r^@16r^@24Q32", id_init_with_objects_for_keys),
            m!("retain", "@16@0:8", cf_retain),
            m!("release", "Vv16@0:8", cf_release),
            m!("retainCount", "Q16@0:8", cf_retain_count),
            m!("hash", "Q16@0:8", cf_hash),
            m!("isEqual:", "c24@0:8@16", id_is_equal_to_dict),
            m!("isEqualToDictionary:", "c24@0:8@16", id_is_equal_to_dict),
            m!("copyWithZone:", "@24@0:8^{_NSZone=}16", cf_copy_self),
            m!("mutableCopyWithZone:", "@24@0:8^{_NSZone=}16", id_mutable_copy),
            m!("count", "Q16@0:8", id_count),
            m!("objectForKey:", "@24@0:8@16", id_object_for_key),
            m!("objectForKeyedSubscript:", "@24@0:8@16", id_object_for_key),
            m!("allKeys", "@16@0:8", id_all_keys),
            m!("allValues", "@16@0:8", id_all_values),
            m!("description", "@16@0:8", id_description),
            m!("countByEnumeratingWithState:objects:count:", "Q40@0:8^{?=Q^@^Q[5Q]}16^@24Q32", id_fast_enum),
        ],
        class_methods: [
            m!("dictionary", "@16@0:8", cd_dict),
            m!("dictionaryWithObject:forKey:", "@32@0:8@16@24", cd_dict_with_obj_for_key),
            m!("dictionaryWithDictionary:", "@24@0:8@16", cd_dict_with_dict),
            m!("dictionaryWithObjects:forKeys:count:", "@40@0:8r^@16r^@24Q32", cd_dict_with_objects_for_keys),
        ]
    }
}

// ---- NSMutableDictionary ---------------------------------------------------

extern "C" fn cmd_dict(_cls: u64, _cmd: u64) -> u64 {
    // SAFETY: creates a mutable CFDictionary with ObjC key-copying & value-retaining callbacks.
    let cf = unsafe {
        sys::CFDictionaryCreateMutable(core::ptr::null(), 0, &OBJC_DICT_KEY_CALLBACKS, &OBJC_DICT_VAL_CALLBACKS)
    };
    objc_class::autorelease(cf as u64)
}

extern "C" fn cmd_dict_with_capacity(_cls: u64, _cmd: u64, _cap: usize) -> u64 {
    cmd_dict(_cls, _cmd)
}

extern "C" fn cmd_dict_with_dict(_cls: u64, _cmd: u64, d: u64) -> u64 {
    if d == 0 {
        return cmd_dict(_cls, _cmd);
    }
    // SAFETY: creates a mutable copy of `d`.
    let cf = unsafe { sys::CFDictionaryCreateMutableCopy(core::ptr::null(), 0, d as Ref) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn imd_init(_this: u64, _cmd: u64) -> u64 {
    // SAFETY: returns owned empty mutable CFDictionary.
    unsafe {
        sys::CFDictionaryCreateMutable(core::ptr::null(), 0, &OBJC_DICT_KEY_CALLBACKS, &OBJC_DICT_VAL_CALLBACKS) as u64
    }
}

extern "C" fn imd_init_with_capacity(_this: u64, _cmd: u64, _cap: usize) -> u64 {
    imd_init(_this, _cmd)
}

extern "C" fn imd_init_with_dict(_this: u64, _cmd: u64, d: u64) -> u64 {
    if d == 0 {
        return imd_init(_this, _cmd);
    }
    // SAFETY: returns owned mutable CFDictionary copy.
    unsafe { sys::CFDictionaryCreateMutableCopy(core::ptr::null(), 0, d as Ref) as u64 }
}

extern "C" fn imd_copy_immutable(this: u64, _cmd: u64, _zone: u64) -> u64 {
    // SAFETY: creates an immutable CFDictionary copy.
    unsafe { sys::CFDictionaryCreateCopy(core::ptr::null(), this as Ref) as u64 }
}

extern "C" fn imd_add_entries(this: u64, cmd: u64, other: u64) {
    if other == 0 {
        return;
    }
    let n = id_count(other, cmd);
    if n == 0 {
        return;
    }
    let mut keys: Vec<Ref> = alloc::vec![core::ptr::null(); n];
    let mut vals: Vec<Ref> = alloc::vec![core::ptr::null(); n];
    // SAFETY: `other` is a valid CFDictionary with `n` entries.
    unsafe { sys::CFDictionaryGetKeysAndValues(other as Ref, keys.as_mut_ptr(), vals.as_mut_ptr()) };
    for i in 0..n {
        // SAFETY: `this` is a mutable CFDictionary.
        unsafe { sys::CFDictionarySetValue(this as Ref, keys[i], vals[i]) };
    }
}

extern "C" fn imd_set_object(this: u64, _cmd: u64, obj: u64, key: u64) {
    if obj == 0 || key == 0 {
        exception::throw_invalid_arg("NSMutableDictionary setObject:forKey: nil object or key");
    }
    // SAFETY: `this` is a mutable CFDictionary.
    unsafe { sys::CFDictionarySetValue(this as Ref, key as Ref, obj as Ref) };
}

extern "C" fn imd_set_subscript(this: u64, _cmd: u64, obj: u64, key: u64) {
    if key == 0 {
        exception::throw_invalid_arg("NSMutableDictionary setObject:forKeyedSubscript: nil key");
    }
    if obj == 0 {
        // SAFETY: nil subscript value removes the key per Foundation semantics.
        unsafe { sys::CFDictionaryRemoveValue(this as Ref, key as Ref) };
    } else {
        // SAFETY: `this` is a mutable CFDictionary.
        unsafe { sys::CFDictionarySetValue(this as Ref, key as Ref, obj as Ref) };
    }
}

extern "C" fn imd_remove_key(this: u64, _cmd: u64, key: u64) {
    if key == 0 {
        return;
    }
    // SAFETY: `this` is a mutable CFDictionary.
    unsafe { sys::CFDictionaryRemoveValue(this as Ref, key as Ref) };
}

extern "C" fn imd_remove_all(this: u64, _cmd: u64) {
    // SAFETY: `this` is a mutable CFDictionary.
    unsafe { sys::CFDictionaryRemoveAllValues(this as Ref) };
}

pub mod mutable_dict {
    use super::*;
    define_class! {
        name: "NSMutableDictionary",
        class_sym: "OBJC_CLASS_$_NSMutableDictionary",
        meta_sym: "OBJC_METACLASS_$_NSMutableDictionary",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const super::dict::CLASS.0,
        super_meta: &raw const super::dict::META.0,
        instance_size: 32,
        instance_methods: [
            m!("init", "@16@0:8", imd_init),
            m!("initWithCapacity:", "@24@0:8Q16", imd_init_with_capacity),
            m!("initWithDictionary:", "@24@0:8@16", imd_init_with_dict),
            m!("copyWithZone:", "@24@0:8^{_NSZone=}16", imd_copy_immutable),
            m!("setObject:forKey:", "v32@0:8@16@24", imd_set_object),
            m!("setObject:forKeyedSubscript:", "v32@0:8@16@24", imd_set_subscript),
            m!("addEntriesFromDictionary:", "v24@0:8@16", imd_add_entries),
            m!("removeObjectForKey:", "v24@0:8@16", imd_remove_key),
            m!("removeAllObjects", "v16@0:8", imd_remove_all),
        ],
        class_methods: [
            m!("dictionary", "@16@0:8", cmd_dict),
            m!("dictionaryWithCapacity:", "@24@0:8Q16", cmd_dict_with_capacity),
            m!("dictionaryWithDictionary:", "@24@0:8@16", cmd_dict_with_dict),
        ]
    }
}

// ---- NSSet / NSMutableSet --------------------------------------------------

extern "C" fn cs_set(_cls: u64, _cmd: u64) -> u64 {
    // SAFETY: empty CFSet.
    let cf = unsafe { sys::CFSetCreate(core::ptr::null(), core::ptr::null(), 0, &OBJC_SET_CALLBACKS) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn is_init(_this: u64, _cmd: u64) -> u64 {
    // SAFETY: owned empty CFSet.
    unsafe { sys::CFSetCreate(core::ptr::null(), core::ptr::null(), 0, &OBJC_SET_CALLBACKS) as u64 }
}

extern "C" fn is_init_with_array(_this: u64, cmd: u64, arr: u64) -> u64 {
    if arr == 0 {
        return is_init(_this, cmd);
    }
    let n = ia_count(arr, cmd);
    let mut items: Vec<Ref> = Vec::with_capacity(n);
    for i in 0..n {
        items.push(ia_object_at_index(arr, cmd, i) as Ref);
    }
    let p = if items.is_empty() { core::ptr::null() } else { items.as_ptr() };
    // SAFETY: `p` points to `n` object refs.
    unsafe { sys::CFSetCreate(core::ptr::null(), p, n as CFIndex, &OBJC_SET_CALLBACKS) as u64 }
}

extern "C" fn cs_set_with_array(_cls: u64, cmd: u64, arr: u64) -> u64 {
    objc_class::autorelease(is_init_with_array(0, cmd, arr))
}

extern "C" fn is_count(this: u64, _cmd: u64) -> usize {
    // SAFETY: valid CFSet.
    unsafe { sys::CFSetGetCount(this as Ref).max(0) as usize }
}

extern "C" fn is_contains(this: u64, _cmd: u64, obj: u64) -> i8 {
    if obj == 0 {
        return 0;
    }
    // SAFETY: valid CFSet.
    unsafe { i8::from(sys::CFSetContainsValue(this as Ref, obj as Ref) != 0) }
}

pub mod set {
    use super::*;
    define_class! {
        name: "NSSet",
        class_sym: "OBJC_CLASS_$_NSSet",
        meta_sym: "OBJC_METACLASS_$_NSSet",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 32,
        instance_methods: [
            m!("init", "@16@0:8", is_init),
            m!("initWithArray:", "@24@0:8@16", is_init_with_array),
            m!("retain", "@16@0:8", cf_retain),
            m!("release", "Vv16@0:8", cf_release),
            m!("retainCount", "Q16@0:8", cf_retain_count),
            m!("hash", "Q16@0:8", cf_hash),
            m!("isEqual:", "c24@0:8@16", cf_is_equal),
            m!("copyWithZone:", "@24@0:8^{_NSZone=}16", cf_copy_self),
            m!("count", "Q16@0:8", is_count),
            m!("containsObject:", "c24@0:8@16", is_contains),
        ],
        class_methods: [
            m!("set", "@16@0:8", cs_set),
            m!("setWithArray:", "@24@0:8@16", cs_set_with_array),
        ]
    }
}

extern "C" fn cms_set(_cls: u64, _cmd: u64) -> u64 {
    // SAFETY: empty mutable CFSet.
    let cf = unsafe { sys::CFSetCreateMutable(core::ptr::null(), 0, &OBJC_SET_CALLBACKS) };
    objc_class::autorelease(cf as u64)
}

extern "C" fn cms_set_with_capacity(_cls: u64, _cmd: u64, _cap: usize) -> u64 {
    cms_set(_cls, _cmd)
}

extern "C" fn ims_init(_this: u64, _cmd: u64) -> u64 {
    // SAFETY: owned empty mutable CFSet.
    unsafe { sys::CFSetCreateMutable(core::ptr::null(), 0, &OBJC_SET_CALLBACKS) as u64 }
}

extern "C" fn ims_init_with_capacity(_this: u64, _cmd: u64, _cap: usize) -> u64 {
    ims_init(_this, _cmd)
}

extern "C" fn ims_add(this: u64, _cmd: u64, obj: u64) {
    if obj == 0 {
        exception::throw_invalid_arg("NSMutableSet addObject: nil object");
    }
    // SAFETY: mutable CFSet.
    unsafe { sys::CFSetAddValue(this as Ref, obj as Ref) };
}

extern "C" fn ims_remove(this: u64, _cmd: u64, obj: u64) {
    if obj != 0 {
        // SAFETY: mutable CFSet.
        unsafe { sys::CFSetRemoveValue(this as Ref, obj as Ref) };
    }
}

pub mod mutable_set {
    use super::*;
    define_class! {
        name: "NSMutableSet",
        class_sym: "OBJC_CLASS_$_NSMutableSet",
        meta_sym: "OBJC_METACLASS_$_NSMutableSet",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const super::set::CLASS.0,
        super_meta: &raw const super::set::META.0,
        instance_size: 32,
        instance_methods: [
            m!("init", "@16@0:8", ims_init),
            m!("initWithCapacity:", "@24@0:8Q16", ims_init_with_capacity),
            m!("addObject:", "v24@0:8@16", ims_add),
            m!("removeObject:", "v24@0:8@16", ims_remove),
        ],
        class_methods: [
            m!("set", "@16@0:8", cms_set),
            m!("setWithCapacity:", "@24@0:8Q16", cms_set_with_capacity),
        ]
    }
}

pub fn array_class_ptr() -> *const ClassObj {
    &raw const ARRAY_CLASS.0
}
pub fn mutable_array_class_ptr() -> *const ClassObj {
    &raw const mutable_array::CLASS.0
}
pub fn dict_class_ptr() -> *const ClassObj {
    &raw const dict::CLASS.0
}
pub fn mutable_dict_class_ptr() -> *const ClassObj {
    &raw const mutable_dict::CLASS.0
}
pub fn set_class_ptr() -> *const ClassObj {
    &raw const set::CLASS.0
}
pub fn mutable_set_class_ptr() -> *const ClassObj {
    &raw const mutable_set::CLASS.0
}

// ---- NSConstantArray & NSConstantDictionary (Clang literal ABI) ------------

/// Compiler-emitted layout for `@[ ... ]` (`NSConstantArray`).
#[repr(C)]
struct ConstArrayObj {
    isa: u64,
    count: usize,
    objects: *const u64,
}

/// Compiler-emitted layout for `@{ ... }` (`NSConstantDictionary`).
#[repr(C)]
struct ConstDictObj {
    isa: u64,
    options: u64,
    count: usize,
    keys: *const u64,
    values: *const u64,
}

extern "C" fn const_noop_init(_cls: u64, _cmd: u64) {}

extern "C" fn const_self(this: u64, _cmd: u64) -> u64 {
    this
}

extern "C" fn const_copy_zone(this: u64, _cmd: u64, _zone: u64) -> u64 {
    this
}

extern "C" fn const_release(_this: u64, _cmd: u64) {}

extern "C" fn const_retain_count(_this: u64, _cmd: u64) -> usize {
    usize::MAX
}

extern "C" fn ca_const_count(this: u64, _cmd: u64) -> usize {
    // SAFETY: compiler-emitted `NSConstantArray`.
    unsafe { (*(this as *const ConstArrayObj)).count }
}

extern "C" fn ca_const_object_at(this: u64, _cmd: u64, idx: usize) -> u64 {
    // SAFETY: compiler-emitted `NSConstantArray`.
    let a = unsafe { &*(this as *const ConstArrayObj) };
    if idx >= a.count || a.objects.is_null() {
        exception::throw_range("NSConstantArray objectAtIndex: out of bounds");
    }
    // SAFETY: `idx < a.count`.
    unsafe { *a.objects.add(idx) }
}

extern "C" fn ca_const_first(this: u64, _cmd: u64) -> u64 {
    // SAFETY: compiler-emitted `NSConstantArray`.
    let a = unsafe { &*(this as *const ConstArrayObj) };
    if a.count == 0 || a.objects.is_null() { 0 } else { unsafe { *a.objects } }
}

extern "C" fn ca_const_last(this: u64, _cmd: u64) -> u64 {
    // SAFETY: compiler-emitted `NSConstantArray`.
    let a = unsafe { &*(this as *const ConstArrayObj) };
    if a.count == 0 || a.objects.is_null() { 0 } else { unsafe { *a.objects.add(a.count - 1) } }
}

extern "C" fn ca_const_contains(this: u64, _cmd: u64, obj: u64) -> i8 {
    // SAFETY: compiler-emitted `NSConstantArray`.
    let a = unsafe { &*(this as *const ConstArrayObj) };
    if obj == 0 || a.objects.is_null() {
        return 0;
    }
    for i in 0..a.count {
        // SAFETY: `i < a.count`.
        let item = unsafe { *a.objects.add(i) };
        if item == obj || objc_class::send1(item, objc_class::sel(b"isEqual:\0"), obj) as i8 != 0 {
            return 1;
        }
    }
    0
}

extern "C" fn ca_const_fast_enum(
    this: u64,
    _cmd: u64,
    state: *mut FastEnumState,
    _buf: *mut u64,
    _len: usize,
) -> usize {
    if state.is_null() {
        return 0;
    }
    // SAFETY: valid `NSFastEnumerationState` and `NSConstantArray`.
    let st = unsafe { &mut *state };
    if st.state != 0 {
        return 0;
    }
    // SAFETY: compiler-emitted `NSConstantArray`.
    let a = unsafe { &*(this as *const ConstArrayObj) };
    st.state = 1;
    st.items_ptr = a.objects.cast_mut();
    st.mutations_ptr = (&raw const NO_MUTATIONS).cast_mut();
    a.count
}

extern "C" fn ca_const_mutable_copy(this: u64, _cmd: u64, _zone: u64) -> u64 {
    // SAFETY: compiler-emitted `NSConstantArray`.
    let a = unsafe { &*(this as *const ConstArrayObj) };
    // SAFETY: create mutable copy via CFArrayCreateMutable.
    let m = unsafe { sys::CFArrayCreateMutable(core::ptr::null(), a.count as CFIndex, &OBJC_ARRAY_CALLBACKS) };
    for i in 0..a.count {
        // SAFETY: `i < a.count`.
        let item = unsafe { *a.objects.add(i) };
        // SAFETY: append item to mutable array.
        unsafe { sys::CFArrayAppendValue(m, item as Ref) };
    }
    m as u64
}

extern "C" fn ca_const_is_kind(_this: u64, _cmd: u64, cls: u64) -> i8 {
    // SAFETY: lookup `NSConstantArray`.
    let c_cls = unsafe { sys::objc_getClass(c"NSConstantArray".as_ptr()) };
    let arr_cls = array_class_ptr() as u64;
    let nsobj_cls = (&raw const sys::OBJC_CLASS_NSOBJECT) as u64;
    i8::from(cls == c_cls || cls == arr_cls || cls == nsobj_cls)
}

extern "C" fn cd_const_count(this: u64, _cmd: u64) -> usize {
    // SAFETY: compiler-emitted `NSConstantDictionary`.
    unsafe { (*(this as *const ConstDictObj)).count }
}

extern "C" fn cd_const_object_for_key(this: u64, _cmd: u64, key: u64) -> u64 {
    if key == 0 {
        return 0;
    }
    // SAFETY: compiler-emitted `NSConstantDictionary`.
    let d = unsafe { &*(this as *const ConstDictObj) };
    if d.keys.is_null() || d.values.is_null() {
        return 0;
    }
    for i in 0..d.count {
        // SAFETY: `i < d.count`.
        let k = unsafe { *d.keys.add(i) };
        if k == key || (k != 0 && objc_class::send1(k, objc_class::sel(b"isEqual:\0"), key) as i8 != 0) {
            // SAFETY: `i < d.count`.
            return unsafe { *d.values.add(i) };
        }
    }
    0
}

extern "C" fn cd_const_all_keys(this: u64, _cmd: u64) -> u64 {
    // SAFETY: compiler-emitted `NSConstantDictionary`.
    let d = unsafe { &*(this as *const ConstDictObj) };
    if d.count == 0 || d.keys.is_null() {
        return array_from_slice(&[]);
    }
    // SAFETY: `d.keys` has `d.count` valid ObjC pointers.
    let slice = unsafe { core::slice::from_raw_parts(d.keys, d.count) };
    array_from_slice(slice)
}

extern "C" fn cd_const_all_values(this: u64, _cmd: u64) -> u64 {
    // SAFETY: compiler-emitted `NSConstantDictionary`.
    let d = unsafe { &*(this as *const ConstDictObj) };
    if d.count == 0 || d.values.is_null() {
        return array_from_slice(&[]);
    }
    // SAFETY: `d.values` has `d.count` valid ObjC pointers.
    let slice = unsafe { core::slice::from_raw_parts(d.values, d.count) };
    array_from_slice(slice)
}

extern "C" fn cd_const_fast_enum(
    this: u64,
    _cmd: u64,
    state: *mut FastEnumState,
    _buf: *mut u64,
    _len: usize,
) -> usize {
    if state.is_null() {
        return 0;
    }
    // SAFETY: valid `NSFastEnumerationState`.
    let st = unsafe { &mut *state };
    if st.state != 0 {
        return 0;
    }
    // SAFETY: compiler-emitted `NSConstantDictionary`.
    let d = unsafe { &*(this as *const ConstDictObj) };
    st.state = 1;
    st.items_ptr = d.keys.cast_mut();
    st.mutations_ptr = (&raw const NO_MUTATIONS).cast_mut();
    d.count
}

extern "C" fn cd_const_mutable_copy(this: u64, _cmd: u64, _zone: u64) -> u64 {
    // SAFETY: compiler-emitted `NSConstantDictionary`.
    let d = unsafe { &*(this as *const ConstDictObj) };
    // SAFETY: create mutable dictionary with ObjC callbacks.
    let m = unsafe {
        sys::CFDictionaryCreateMutable(
            core::ptr::null(),
            d.count as CFIndex,
            &OBJC_DICT_KEY_CALLBACKS,
            &OBJC_DICT_VAL_CALLBACKS,
        )
    };
    for i in 0..d.count {
        // SAFETY: `i < d.count`.
        let (k, v) = unsafe { (*d.keys.add(i), *d.values.add(i)) };
        // SAFETY: valid mutable dictionary.
        unsafe { sys::CFDictionarySetValue(m, k as Ref, v as Ref) };
    }
    m as u64
}

extern "C" fn cd_const_is_kind(_this: u64, _cmd: u64, cls: u64) -> i8 {
    // SAFETY: lookup `NSConstantDictionary`.
    let c_cls = unsafe { sys::objc_getClass(c"NSConstantDictionary".as_ptr()) };
    let dict_cls = dict_class_ptr() as u64;
    let nsobj_cls = (&raw const sys::OBJC_CLASS_NSOBJECT) as u64;
    i8::from(cls == c_cls || cls == dict_cls || cls == nsobj_cls)
}

fn copy_methods_from(dst: u64, src: u64) {
    let mut count = 0u32;
    // SAFETY: `class_copyMethodList` returns a malloc'd array.
    let list = unsafe { sys::class_copyMethodList(src, &mut count) };
    if list.is_null() {
        return;
    }
    for i in 0..count as usize {
        // SAFETY: `i < count`.
        let m = unsafe { *list.add(i) };
        // SAFETY: valid method handle.
        unsafe {
            let s = sys::method_getName(m);
            let imp = sys::method_getImplementation(m);
            let types = sys::method_getTypeEncoding(m);
            sys::class_replaceMethod(dst, s, imp, types);
        }
    }
    // SAFETY: `list` came from `malloc`.
    unsafe { sys::free(list.cast::<core::ffi::c_void>()) };
}

fn install_const_base_methods(cls: u64) {
    let nsobj_cls = (&raw const sys::OBJC_CLASS_NSOBJECT) as u64;
    copy_methods_from(cls, nsobj_cls);
    // SAFETY: get metaclass and install `+initialize` and NSObject class methods.
    let meta = unsafe { sys::object_getClass(cls) };
    if meta != 0 {
        let nsobj_meta = (&raw const sys::OBJC_METACLASS_NSOBJECT) as u64;
        copy_methods_from(meta, nsobj_meta);
        // SAFETY: valid metaclass and IMP.
        unsafe {
            sys::class_replaceMethod(
                meta,
                objc_class::sel(b"initialize\0"),
                const_noop_init as *const (),
                c"v16@0:8".as_ptr(),
            );
        }
    }
    let base: &[(&[u8], *const (), &core::ffi::CStr)] = &[
        (b"retain\0", const_self as *const (), c"@16@0:8"),
        (b"autorelease\0", const_self as *const (), c"@16@0:8"),
        (b"release\0", const_release as *const (), c"v16@0:8"),
        (b"retainCount\0", const_retain_count as *const (), c"Q16@0:8"),
        (b"copy\0", const_self as *const (), c"@16@0:8"),
        (b"copyWithZone:\0", const_copy_zone as *const (), c"@24@0:8^v16"),
    ];
    for &(sel_name, imp, types) in base {
        // SAFETY: valid class and IMP.
        unsafe { sys::class_replaceMethod(cls, objc_class::sel(sel_name), imp, types.as_ptr()) };
    }
}

/// Wire compiler-emitted `NSConstantArray` and `NSConstantDictionary` classes
/// (exported by `CoreFoundation`) to real read-only collection methods.
pub fn bridge_constant_collections() {
    // SAFETY: query `libobjc` for `NSConstantArray`.
    let arr_cls = unsafe { sys::objc_getClass(c"NSConstantArray".as_ptr()) };
    if arr_cls != 0 {
        install_const_base_methods(arr_cls);
        let methods: &[(&[u8], *const (), &core::ffi::CStr)] = &[
            (b"count\0", ca_const_count as *const (), c"Q16@0:8"),
            (b"objectAtIndex:\0", ca_const_object_at as *const (), c"@24@0:8Q16"),
            (b"objectAtIndexedSubscript:\0", ca_const_object_at as *const (), c"@24@0:8Q16"),
            (b"firstObject\0", ca_const_first as *const (), c"@16@0:8"),
            (b"lastObject\0", ca_const_last as *const (), c"@16@0:8"),
            (b"containsObject:\0", ca_const_contains as *const (), c"c24@0:8@16"),
            (b"countByEnumeratingWithState:objects:count:\0", ca_const_fast_enum as *const (), c"Q40@0:8^v16^@24Q32"),
            (b"mutableCopyWithZone:\0", ca_const_mutable_copy as *const (), c"@24@0:8^v16"),
            (b"mutableCopy\0", ca_const_mutable_copy as *const (), c"@16@0:8"),
            (b"isKindOfClass:\0", ca_const_is_kind as *const (), c"c24@0:8#16"),
        ];
        for &(sel_name, imp, types) in methods {
            // SAFETY: valid class and IMP.
            unsafe { sys::class_replaceMethod(arr_cls, objc_class::sel(sel_name), imp, types.as_ptr()) };
        }
    }

    // SAFETY: query `libobjc` for `NSConstantDictionary`.
    let dict_cls = unsafe { sys::objc_getClass(c"NSConstantDictionary".as_ptr()) };
    if dict_cls != 0 {
        install_const_base_methods(dict_cls);
        let methods: &[(&[u8], *const (), &core::ffi::CStr)] = &[
            (b"count\0", cd_const_count as *const (), c"Q16@0:8"),
            (b"objectForKey:\0", cd_const_object_for_key as *const (), c"@24@0:8@16"),
            (b"objectForKeyedSubscript:\0", cd_const_object_for_key as *const (), c"@24@0:8@16"),
            (b"allKeys\0", cd_const_all_keys as *const (), c"@16@0:8"),
            (b"allValues\0", cd_const_all_values as *const (), c"@16@0:8"),
            (b"countByEnumeratingWithState:objects:count:\0", cd_const_fast_enum as *const (), c"Q40@0:8^v16^@24Q32"),
            (b"mutableCopyWithZone:\0", cd_const_mutable_copy as *const (), c"@24@0:8^v16"),
            (b"mutableCopy\0", cd_const_mutable_copy as *const (), c"@16@0:8"),
            (b"isKindOfClass:\0", cd_const_is_kind as *const (), c"c24@0:8#16"),
        ];
        for &(sel_name, imp, types) in methods {
            // SAFETY: valid class and IMP.
            unsafe { sys::class_replaceMethod(dict_cls, objc_class::sel(sel_name), imp, types.as_ptr()) };
        }
    }
}
