//! CFCharacterSet and CFMutableCharacterSet
//! (`<CoreFoundation/CFCharacterSet.h>`). Logic lives in `poly_cf::charset`.

use crate::base::{self, Boolean, CFIndex, Header, Ref, id};
use crate::string::CFRange;
use poly_cf::charset::CharacterSet;

#[repr(C)]
pub struct CharSet {
    h: Header,
    set: CharacterSet,
}

fn get<'a>(cf: Ref) -> &'a CharSet {
    if base::type_of(cf) != id::CHARACTER_SET {
        base::crash("not a CFCharacterSet");
    }
    // SAFETY: verified type id is `CHARACTER_SET`.
    unsafe { &*(cf as *const CharSet) }
}

fn get_mut<'a>(cf: Ref) -> &'a mut CharSet {
    if base::type_of(cf) != id::CHARACTER_SET {
        base::crash("not a CFCharacterSet");
    }
    if !base::is_mutable(cf) {
        base::raise("NSInternalInconsistencyException", "mutating method sent to immutable object");
    }
    // SAFETY: verified mutable `CharSet`; v0 is single-threaded.
    unsafe { &mut *(cf as *mut CharSet) }
}

fn make(alloc: Ref, set: CharacterSet, mutable: bool) -> Ref {
    base::make(alloc, id::CHARACTER_SET, mutable, |h| CharSet { h, set }) as Ref
}

/// # Safety
/// The object's retain count reached zero.
pub unsafe fn destroy(cf: Ref) {
    // SAFETY: object was constructed by `make`.
    unsafe { base::destroy::<CharSet>(cf) }
}

pub fn equal(a: Ref, b: Ref) -> bool {
    get(a).set == get(b).set
}

// Cache of immortal predefined character sets (1..=15).
static PREDEFINED: crate::Global<[Ref; 16]> = crate::Global::new([core::ptr::null(); 16]);

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetGetTypeID() -> usize {
    id::CHARACTER_SET
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetGetPredefined(the_set_identifier: CFIndex) -> Ref {
    let idx = the_set_identifier as usize;
    if !(1..=15).contains(&idx) {
        return core::ptr::null();
    }
    // SAFETY: single-threaded v0; cached pointers are immortal.
    let cache = unsafe { PREDEFINED.get() };
    if cache[idx].is_null() {
        let Some(cs) = CharacterSet::predefined(the_set_identifier as i64) else {
            return core::ptr::null();
        };
        let p = base::make(core::ptr::null(), id::CHARACTER_SET, false, |mut h| {
            h.info |= base::IMMORTAL;
            CharSet { h, set: cs }
        }) as Ref;
        cache[idx] = p;
    }
    cache[idx]
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetCreateWithCharactersInRange(alloc: Ref, the_range: CFRange) -> Ref {
    let start = the_range.location.max(0) as u32;
    let len = the_range.length.max(0) as u32;
    make(alloc, CharacterSet::from_range(start, len), false)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetCreateWithCharactersInString(alloc: Ref, the_string: Ref) -> Ref {
    if the_string.is_null() {
        return core::ptr::null();
    }
    let units = crate::string::units(the_string);
    make(alloc, CharacterSet::from_utf16(&units), false)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetCreateWithBitmapRepresentation(alloc: Ref, the_data: Ref) -> Ref {
    if the_data.is_null() {
        return core::ptr::null();
    }
    let bytes = crate::data::bytes(the_data);
    match CharacterSet::from_bitmap(bytes) {
        Some(cs) => make(alloc, cs, false),
        None => core::ptr::null(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetCreateInvertedSet(alloc: Ref, the_set: Ref) -> Ref {
    let mut cs = get(the_set).set.clone();
    cs.invert();
    make(alloc, cs, false)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetCreateCopy(alloc: Ref, the_set: Ref) -> Ref {
    if !base::is_mutable(the_set) {
        return base::retain(the_set);
    }
    make(alloc, get(the_set).set.clone(), false)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetCreateMutable(alloc: Ref) -> Ref {
    make(alloc, CharacterSet::empty(), true)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetCreateMutableCopy(alloc: Ref, the_set: Ref) -> Ref {
    make(alloc, get(the_set).set.clone(), true)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetIsCharacterMember(the_set: Ref, the_char: u16) -> Boolean {
    get(the_set).set.is_member(u32::from(the_char)) as Boolean
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetIsLongCharacterMember(the_set: Ref, the_char: u32) -> Boolean {
    get(the_set).set.is_member(the_char) as Boolean
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetHasMemberInPlane(the_set: Ref, the_plane: CFIndex) -> Boolean {
    if !(0..=16).contains(&the_plane) {
        return 0;
    }
    get(the_set).set.has_member_in_plane(the_plane as u8) as Boolean
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetIsSupersetOfSet(the_set: Ref, the_otherset: Ref) -> Boolean {
    get(the_set).set.is_superset_of(&get(the_otherset).set) as Boolean
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetCreateBitmapRepresentation(alloc: Ref, the_set: Ref) -> Ref {
    let bytes = get(the_set).set.bitmap_representation();
    crate::data::from_vec(alloc, bytes, false)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetAddCharactersInRange(the_set: Ref, the_range: CFRange) {
    let start = the_range.location.max(0) as u32;
    let len = the_range.length.max(0) as u32;
    get_mut(the_set).set.add_range(start, len);
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetRemoveCharactersInRange(the_set: Ref, the_range: CFRange) {
    let start = the_range.location.max(0) as u32;
    let len = the_range.length.max(0) as u32;
    get_mut(the_set).set.remove_range(start, len);
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetAddCharactersInString(the_set: Ref, the_string: Ref) {
    if the_string.is_null() {
        return;
    }
    let units = crate::string::units(the_string);
    get_mut(the_set).set.add_utf16(&units);
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetRemoveCharactersInString(the_set: Ref, the_string: Ref) {
    if the_string.is_null() {
        return;
    }
    let units = crate::string::units(the_string);
    get_mut(the_set).set.remove_utf16(&units);
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetUnion(the_set: Ref, the_other_set: Ref) {
    if the_set == the_other_set {
        return;
    }
    let other = get(the_other_set).set.clone();
    get_mut(the_set).set.union_with(&other);
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetIntersect(the_set: Ref, the_other_set: Ref) {
    if the_set == the_other_set {
        return;
    }
    let other = get(the_other_set).set.clone();
    get_mut(the_set).set.intersect_with(&other);
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCharacterSetInvert(the_set: Ref) {
    get_mut(the_set).set.invert();
}
