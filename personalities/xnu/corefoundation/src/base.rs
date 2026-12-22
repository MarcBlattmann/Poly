//! CoreFoundation's objects: the header every object starts with, type
//! identifiers, reference counting, and the polymorphic functions
//! (`CFGetTypeID`, `CFEqual`, `CFHash`, `CFCopyDescription`, ...).
//!
//! Layout of an object made here:
//!
//! ```text
//!   +0   class word   a class record of this framework (the Objective-C
//!                     runtime may later put a bridged class here)
//!   +8   info         bits 0..16 the CFTypeID, bit 16 immortal, bit 17 mutable
//!   +16  retain count
//!   +24  allocator    the CFAllocator it was made with (retained), or null
//!   +32  the type's own fields
//! ```
//!
//! A `CFSTR` constant is laid out by the compiler instead (spec sheet
//! `__CFConstantStringClassReference`): its class word is the address of
//! `__CFConstantStringClassReference`, and that is how it is recognised.

use crate::string::{self, ConstStr, cfstr};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ffi::{c_char, c_void};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub type Ref = *const c_void;
pub type CFIndex = isize;
pub type CFTypeID = usize;
pub type CFHashCode = usize;
pub type Boolean = u8;

/// Type identifiers (the values the spec sheet `CFGetTypeID` saw, which it
/// calls informative; any distinct, stable values would do).
pub mod id {
    pub const ALLOCATOR: usize = 2;
    pub const STRING: usize = 7;
    pub const NULL: usize = 16;
    pub const SET: usize = 17;
    pub const DICTIONARY: usize = 18;
    pub const ARRAY: usize = 19;
    pub const DATA: usize = 20;
    pub const BOOLEAN: usize = 21;
    pub const NUMBER: usize = 22;
    pub const CHARACTER_SET: usize = 25;
    pub const ERROR: usize = 27;
    pub const URL: usize = 29;
    pub const BUNDLE: usize = 31;
    pub const UUID: usize = 34;
    pub const DATE: usize = 42;
    pub const RUN_LOOP: usize = 43;
    pub const OBSERVER: usize = 45;
    pub const SOURCE: usize = 46;
    pub const TIMER: usize = 47;
    pub const LOCALE: usize = 55;
    pub const ATTRIBUTED_STRING: usize = 56;
    pub const MACH_PORT: usize = 57;
    pub const NOTIFICATION_CENTER: usize = 58;
    /// First `CFTypeID` handed out by `_CFRuntimeRegisterClass`.
    pub const FIRST_EXTERNAL: usize = 64;
    /// Maximum `CFTypeID` representable in the low 16 bits of `Header::info`.
    pub const MAX_TYPE_ID: usize = 0xffff;
}

/// The class names `CFCopyTypeIDDescription` gives.
const NAMES: &[(usize, &str)] = &[
    (id::ALLOCATOR, "CFAllocator"),
    (id::STRING, "CFString"),
    (id::NULL, "CFNull"),
    (id::SET, "CFSet"),
    (id::DICTIONARY, "CFDictionary"),
    (id::ARRAY, "CFArray"),
    (id::DATA, "CFData"),
    (id::BOOLEAN, "CFBoolean"),
    (id::NUMBER, "CFNumber"),
    (id::CHARACTER_SET, "CFCharacterSet"),
    (id::ERROR, "CFError"),
    (id::URL, "CFURL"),
    (id::BUNDLE, "CFBundle"),
    (id::UUID, "CFUUID"),
    (id::DATE, "CFDate"),
    (id::RUN_LOOP, "CFRunLoop"),
    (id::OBSERVER, "CFRunLoopObserver"),
    (id::SOURCE, "CFRunLoopSource"),
    (id::TIMER, "CFRunLoopTimer"),
    (id::LOCALE, "CFLocale"),
    (id::ATTRIBUTED_STRING, "CFAttributedString"),
    (id::MACH_PORT, "CFMachPort"),
    (id::NOTIFICATION_CENTER, "CFNotificationCenter"),
];

pub fn type_name(t: usize) -> Option<&'static str> {
    NAMES.iter().find(|(i, _)| *i == t).map(|(_, n)| *n)
}

/// Public layout of `CFRuntimeClass` (`<CoreFoundation/CFRuntime.h>`).
/// Only the version-0 fields (9 pointers) are read unconditionally.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CFRuntimeClass {
    pub version: CFIndex,
    pub class_name: *const c_char,
    pub init: Option<unsafe extern "C" fn(Ref)>,
    pub copy: Option<unsafe extern "C" fn(Ref, Ref) -> Ref>,
    pub finalize: Option<unsafe extern "C" fn(Ref)>,
    pub equal: Option<unsafe extern "C" fn(Ref, Ref) -> Boolean>,
    pub hash: Option<unsafe extern "C" fn(Ref) -> CFHashCode>,
    pub copy_formatting_desc: Option<unsafe extern "C" fn(Ref, Ref) -> Ref>,
    pub copy_debug_desc: Option<unsafe extern "C" fn(Ref) -> Ref>,
}

/// An externally registered class stored on the heap so its address (and the
/// embedded [`Class`] record's address) stays stable across registrations.
struct RegisteredClass {
    raw: CFRuntimeClass,
    class: Class,
    name: String,
}

#[allow(clippy::vec_box)] // Entries are heap-pinned so returned `&'static RegisteredClass` refs stay valid on Vec growth.
static EXTERNAL_CLASSES: crate::Global<Vec<Box<RegisteredClass>>> = crate::Global::new(Vec::new());

fn external_class<'a>(t: usize) -> Option<&'a RegisteredClass> {
    if t < id::FIRST_EXTERNAL {
        return None;
    }
    // SAFETY: v0 is single-threaded; entries are append-only and heap-pinned.
    let table = unsafe { EXTERNAL_CLASSES.get() };
    let idx = t - id::FIRST_EXTERNAL;
    table.get(idx).map(|b| b.as_ref())
}

fn any_type_name(t: usize) -> Option<&'static str> {
    if let Some(n) = type_name(t) {
        return Some(n);
    }
    external_class(t).map(|r| r.name.as_str())
}

/// A class record: room for an Objective-C class structure (so the runtime
/// can make these classes later), then the type it stands for.
#[repr(C)]
pub struct Class {
    pub objc: [usize; 10],
    pub type_id: usize,
}

impl Class {
    pub const fn new(type_id: usize) -> Class {
        Class { objc: [0; 10], type_id }
    }
}

/// Objective-C `class_ro_t` for `__CFConstantStringClassReference` so
/// `libobjc` maps it automatically from `__DATA,__objc_classlist`.
#[repr(C)]
struct ObjcRo {
    flags: u32,
    instance_start: u32,
    instance_size: u32,
    reserved: u32,
    ivar_layout: usize,
    name: *const u8,
    methods: usize,
    protocols: usize,
    ivars: usize,
    weak_ivar_layout: usize,
    properties: usize,
}

#[repr(C)]
struct ObjcClassRecord {
    isa: *const ObjcClassRecord,
    superclass: *const ObjcClassRecord,
    cache: *const u64,
    vtable: usize,
    data: *const ObjcRo,
    extra: [usize; 5],
    type_id: usize,
}

// SAFETY: read-only ObjC metadata tables written only by the linker/dyld.
unsafe impl Sync for ObjcRo {}
// SAFETY: read-only ObjC class metadata written only by the linker/dyld.
unsafe impl Sync for ObjcClassRecord {}

static CONST_STR_NAME: &[u8] = b"__NSCFConstantString\0";
static CONST_STR_CACHE: [u64; 2] = [0; 2];

static CONST_STR_RO: ObjcRo = ObjcRo {
    flags: 0,
    instance_start: 8,
    instance_size: 32,
    reserved: 0,
    ivar_layout: 0,
    name: CONST_STR_NAME.as_ptr(),
    methods: 0,
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
};

static CONST_STR_META_RO: ObjcRo = ObjcRo {
    flags: 1,
    instance_start: 40,
    instance_size: 40,
    reserved: 0,
    ivar_layout: 0,
    name: CONST_STR_NAME.as_ptr(),
    methods: 0,
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
};

static CONST_STR_META: ObjcClassRecord = ObjcClassRecord {
    isa: &raw const CONST_STR_META,
    superclass: core::ptr::null(),
    cache: CONST_STR_CACHE.as_ptr(),
    vtable: 0,
    data: &raw const CONST_STR_META_RO,
    extra: [0; 5],
    type_id: id::STRING,
};

macro_rules! classes {
    ($($name:ident = $id:expr;)*) => {
        $(pub static $name: Class = Class::new($id);)*
    };
}

classes! {
    ALLOCATOR_CLASS = id::ALLOCATOR;
    STRING_CLASS = id::STRING;
    MUTABLE_STRING_CLASS = id::STRING;
    NULL_CLASS = id::NULL;
    SET_CLASS = id::SET;
    MUTABLE_SET_CLASS = id::SET;
    DICTIONARY_CLASS = id::DICTIONARY;
    MUTABLE_DICTIONARY_CLASS = id::DICTIONARY;
    ARRAY_CLASS = id::ARRAY;
    MUTABLE_ARRAY_CLASS = id::ARRAY;
    DATA_CLASS = id::DATA;
    MUTABLE_DATA_CLASS = id::DATA;
    BOOLEAN_CLASS = id::BOOLEAN;
    NUMBER_CLASS = id::NUMBER;
    CHARACTER_SET_CLASS = id::CHARACTER_SET;
    ERROR_CLASS = id::ERROR;
    URL_CLASS = id::URL;
    BUNDLE_CLASS = id::BUNDLE;
    UUID_CLASS = id::UUID;
    DATE_CLASS = id::DATE;
    RUN_LOOP_CLASS = id::RUN_LOOP;
    OBSERVER_CLASS = id::OBSERVER;
    SOURCE_CLASS = id::SOURCE;
    TIMER_CLASS = id::TIMER;
    LOCALE_CLASS = id::LOCALE;
    ATTRIBUTED_STRING_CLASS = id::ATTRIBUTED_STRING;
    MACH_PORT_CLASS = id::MACH_PORT;
    NOTIFICATION_CENTER_CLASS = id::NOTIFICATION_CENTER;
}
static OTHER_CLASS: Class = Class::new(0);

/// Bridged Objective-C class pointers installed by Foundation via
/// `_CFRuntimeBridgeClasses`, indexed by [`bridge_slot`]. Zero means not yet
/// bridged (fall back to CoreFoundation's static `*_CLASS`).
static BRIDGED_ISA: [AtomicUsize; 15] = [const { AtomicUsize::new(0) }; 15];

fn bridge_slot(t: usize, mutable: bool) -> Option<usize> {
    match (t, mutable) {
        (id::STRING, false) => Some(0),
        (id::STRING, true) => Some(1),
        (id::ARRAY, false) => Some(2),
        (id::ARRAY, true) => Some(3),
        (id::DICTIONARY, false) => Some(4),
        (id::DICTIONARY, true) => Some(5),
        (id::DATA, false) => Some(6),
        (id::DATA, true) => Some(7),
        (id::SET, false) => Some(8),
        (id::SET, true) => Some(9),
        (id::NUMBER, _) => Some(10),
        (id::BOOLEAN, _) => Some(11),
        (id::NULL, _) => Some(12),
        (id::DATE, _) => Some(13),
        (id::URL, _) => Some(14),
        _ => None,
    }
}

/// The class record of a type (using Foundation's bridged Objective-C class
/// once registered).
pub fn class_of(t: usize, mutable: bool) -> *const Class {
    if let Some(slot) = bridge_slot(t, mutable) {
        let bridged = BRIDGED_ISA[slot].load(Ordering::Acquire);
        if bridged != 0 {
            return bridged as *const Class;
        }
    }
    match (t, mutable) {
        (id::ALLOCATOR, _) => &ALLOCATOR_CLASS,
        (id::STRING, false) => &STRING_CLASS,
        (id::STRING, true) => &MUTABLE_STRING_CLASS,
        (id::NULL, _) => &NULL_CLASS,
        (id::SET, false) => &SET_CLASS,
        (id::SET, true) => &MUTABLE_SET_CLASS,
        (id::DICTIONARY, false) => &DICTIONARY_CLASS,
        (id::DICTIONARY, true) => &MUTABLE_DICTIONARY_CLASS,
        (id::ARRAY, false) => &ARRAY_CLASS,
        (id::ARRAY, true) => &MUTABLE_ARRAY_CLASS,
        (id::DATA, false) => &DATA_CLASS,
        (id::DATA, true) => &MUTABLE_DATA_CLASS,
        (id::BOOLEAN, _) => &BOOLEAN_CLASS,
        (id::NUMBER, _) => &NUMBER_CLASS,
        (id::CHARACTER_SET, _) => &CHARACTER_SET_CLASS,
        (id::ERROR, _) => &ERROR_CLASS,
        (id::URL, _) => &URL_CLASS,
        (id::BUNDLE, _) => &BUNDLE_CLASS,
        (id::UUID, _) => &UUID_CLASS,
        (id::DATE, _) => &DATE_CLASS,
        (id::RUN_LOOP, _) => &RUN_LOOP_CLASS,
        (id::OBSERVER, _) => &OBSERVER_CLASS,
        (id::SOURCE, _) => &SOURCE_CLASS,
        (id::TIMER, _) => &TIMER_CLASS,
        (id::LOCALE, _) => &LOCALE_CLASS,
        (id::ATTRIBUTED_STRING, _) => &ATTRIBUTED_STRING_CLASS,
        (id::MACH_PORT, _) => &MACH_PORT_CLASS,
        (id::NOTIFICATION_CENTER, _) => &NOTIFICATION_CENTER_CLASS,
        (t, _) => match external_class(t) {
            Some(reg) => &reg.class,
            None => &OTHER_CLASS,
        },
    }
}

/// The class every `CFSTR` constant points to (exported data; the compiler
/// emits a reference to it in each constant string). Laid out as an Objective-C
/// class record and listed in `__DATA,__objc_classlist` so `libobjc` maps it.
#[unsafe(no_mangle)]
static __CFConstantStringClassReference: ObjcClassRecord = ObjcClassRecord {
    isa: &raw const CONST_STR_META,
    superclass: core::ptr::null(),
    cache: CONST_STR_CACHE.as_ptr(),
    vtable: 0,
    data: &raw const CONST_STR_RO,
    extra: [0; 5],
    type_id: id::STRING,
};

#[repr(transparent)]
struct ClassList([*const ObjcClassRecord; 1]);
// SAFETY: read-only pointer table mapped by dyld/libobjc.
unsafe impl Sync for ClassList {}

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static CF_CLASS_LIST: ClassList = ClassList([&raw const __CFConstantStringClassReference]);

/// Address of `__CFConstantStringClassReference` as a `*const Class` for `ConstStr`.
pub const fn constant_string_class() -> *const Class {
    (&raw const __CFConstantStringClassReference) as *const Class
}

/// Standard Foundation exception name constants exported by CoreFoundation.
static GENERIC_EXCEPTION: ConstStr = cfstr!("NSGenericException");
static RANGE_EXCEPTION: ConstStr = cfstr!("NSRangeException");
static INVALID_ARG_EXCEPTION: ConstStr = cfstr!("NSInvalidArgumentException");

#[unsafe(no_mangle)]
pub static NSGenericException: Shared<ConstStr> = Shared(&GENERIC_EXCEPTION);
#[unsafe(no_mangle)]
pub static NSRangeException: Shared<ConstStr> = Shared(&RANGE_EXCEPTION);
#[unsafe(no_mangle)]
pub static NSInvalidArgumentException: Shared<ConstStr> = Shared(&INVALID_ARG_EXCEPTION);

pub const IMMORTAL: u64 = 1 << 16;
pub const MUTABLE: u64 = 1 << 17;
/// What `CFGetRetainCount` says of an object that is never freed.
pub const IMMORTAL_COUNT: CFIndex = 0x0FFF_FFFF_FFFF_FFFF;

/// The header of every object made here.
#[repr(C)]
pub struct Header {
    pub isa: UnsafeCell<*const Class>,
    pub info: u64,
    pub rc: AtomicU64,
    pub alloc: Ref,
}

// SAFETY: statics of these are immortal and immutable after optional
// single-threaded Foundation bridging during startup.
unsafe impl Sync for Header {}

impl Header {
    /// The header of a static object that is never counted or freed.
    pub const fn immortal(class: &'static Class, t: usize) -> Header {
        Header {
            isa: UnsafeCell::new(class),
            info: t as u64 | IMMORTAL,
            rc: AtomicU64::new(1),
            alloc: core::ptr::null(),
        }
    }

    /// Update the `isa` word of a static immortal singleton when Foundation
    /// installs its bridged Objective-C class at startup.
    ///
    /// # Safety
    /// Called once during single-threaded image initialization before any
    /// concurrent access.
    pub unsafe fn patch_isa(&self, cls: *const Class) {
        // SAFETY: caller ensures single-threaded initialization.
        unsafe { *self.isa.get() = cls };
    }
}

/// A raw pointer that may live in a static.
#[repr(transparent)]
pub struct Shared<T>(pub *const T);
// SAFETY: the pointees are immortal objects or tables, never written.
unsafe impl<T> Sync for Shared<T> {}

/// Print a message and stop the process the way CoreFoundation's checks
/// do on x86-64 (an invalid instruction, SIGILL).
pub fn crash(msg: &str) -> ! {
    crate::sys::stderr(b"CoreFoundation: ");
    crate::sys::stderr(msg.as_bytes());
    crate::sys::stderr(b"\n");
    // SAFETY: `ud2` raises #UD; the process ends with SIGILL.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}

/// What the spec sheets call raising an Objective-C exception: the reason
/// on stderr, then the process ends (there is no runtime to catch it yet).
pub fn raise(name: &str, reason: &str) -> ! {
    crate::sys::stderr(b"*** Terminating app due to uncaught exception '");
    crate::sys::stderr(name.as_bytes());
    crate::sys::stderr(b"', reason: '");
    crate::sys::stderr(reason.as_bytes());
    crate::sys::stderr(b"'\n");
    crash("uncaught exception")
}

pub fn is_constant_string(cf: Ref) -> bool {
    // SAFETY: every CF object starts with its class word.
    !cf.is_null() && unsafe { *(cf as *const *const Class) } == constant_string_class()
}

/// True when `cf` is a non-CF Objective-C object (e.g. AppKit `NSFont` or
/// `NSFontDescriptor` bridged to CoreText, or any plain `NSObject` subclass)
/// that does NOT start with CoreFoundation's 32-byte [`Header`].
///
/// Genuine CF `Class` records (in CoreFoundation, CoreGraphics, CoreText,
/// CoreVideo, IOSurface, SystemConfiguration, Security, IOKit) have `objc[0] == 0`,
/// whereas Objective-C classes have a non-zero metaclass pointer at offset 0 of
/// their class record. The 15 Foundation classes bridged via
/// `_CFRuntimeBridgeClasses` DO have a CF [`Header`] and live in `BRIDGED_ISA`.
pub fn is_pure_objc(cf: Ref) -> bool {
    if cf.is_null() || is_constant_string(cf) {
        return false;
    }
    // SAFETY: every CF and ObjC object starts with an `isa` pointer at offset 0.
    let isa = unsafe { *(cf as *const usize) };
    if isa == 0 {
        return false;
    }
    // SAFETY: `isa` points to a class record (either a CF `Class` or ObjC `ClassObj`).
    let meta = unsafe { *(isa as *const usize) };
    if meta == 0 {
        return false;
    }
    for slot in &BRIDGED_ISA {
        if slot.load(Ordering::Acquire) == isa {
            return false;
        }
    }
    true
}

static OBJC_RETAIN_FN: AtomicUsize = AtomicUsize::new(0);
static OBJC_RELEASE_FN: AtomicUsize = AtomicUsize::new(0);
static OBJC_MSGSEND_FN: AtomicUsize = AtomicUsize::new(0);
static SEL_REG_FN: AtomicUsize = AtomicUsize::new(0);
static SEL_IS_EQUAL: AtomicUsize = AtomicUsize::new(0);
static SEL_HASH: AtomicUsize = AtomicUsize::new(0);

fn resolve_sym(slot: &AtomicUsize, name: &'static [u8]) -> Option<usize> {
    let cur = slot.load(Ordering::Acquire);
    if cur != 0 {
        return (cur != 1).then_some(cur);
    }
    const RTLD_DEFAULT: *mut c_void = (-2isize) as *mut c_void;
    // SAFETY: NUL-terminated static symbol name queried via `libdyld::dlsym`.
    let p = unsafe { crate::sys::dlsym(RTLD_DEFAULT, name.as_ptr().cast()) } as usize;
    if p != 0 {
        slot.store(p, Ordering::Release);
        Some(p)
    } else {
        // Don't permanently cache miss in case libobjc loads slightly later.
        None
    }
}

fn objc_retain_raw(obj: Ref) -> Ref {
    if let Some(p) = resolve_sym(&OBJC_RETAIN_FN, b"objc_retain\0") {
        // SAFETY: `objc_retain` has C signature `fn(id) -> id`.
        let f: unsafe extern "C" fn(Ref) -> Ref = unsafe { core::mem::transmute(p) };
        // SAFETY: `obj` is a live ObjC object.
        return unsafe { f(obj) };
    }
    obj
}

fn objc_release_raw(obj: Ref) {
    if let Some(p) = resolve_sym(&OBJC_RELEASE_FN, b"objc_release\0") {
        // SAFETY: `objc_release` has C signature `fn(id)`.
        let f: unsafe extern "C" fn(Ref) = unsafe { core::mem::transmute(p) };
        // SAFETY: `obj` is a live ObjC object.
        unsafe { f(obj) };
    }
}

fn objc_sel(slot: &AtomicUsize, name: &'static [u8]) -> Option<usize> {
    let cur = slot.load(Ordering::Acquire);
    if cur != 0 {
        return Some(cur);
    }
    let reg = resolve_sym(&SEL_REG_FN, b"sel_registerName\0")?;
    // SAFETY: `sel_registerName` has C signature `fn(*const c_char) -> SEL`.
    let f: unsafe extern "C" fn(*const c_char) -> usize = unsafe { core::mem::transmute(reg) };
    // SAFETY: static NUL-terminated selector name.
    let s = unsafe { f(name.as_ptr().cast()) };
    if s != 0 {
        slot.store(s, Ordering::Release);
        Some(s)
    } else {
        None
    }
}

fn objc_is_equal(a: Ref, b: Ref) -> bool {
    if a == b {
        return true;
    }
    if let (Some(ms), Some(sel)) =
        (resolve_sym(&OBJC_MSGSEND_FN, b"objc_msgSend\0"), objc_sel(&SEL_IS_EQUAL, b"isEqual:\0"))
    {
        // SAFETY: `-[NSObject isEqual:]` has signature `fn(id, SEL, id) -> i8`.
        let f: unsafe extern "C" fn(Ref, usize, Ref) -> i8 = unsafe { core::mem::transmute(ms) };
        // SAFETY: `a` is a live ObjC object.
        return unsafe { f(a, sel, b) != 0 };
    }
    false
}

fn objc_hash(obj: Ref) -> u64 {
    if let (Some(ms), Some(sel)) = (resolve_sym(&OBJC_MSGSEND_FN, b"objc_msgSend\0"), objc_sel(&SEL_HASH, b"hash\0")) {
        // SAFETY: `-[NSObject hash]` has signature `fn(id, SEL) -> u64`.
        let f: unsafe extern "C" fn(Ref, usize) -> u64 = unsafe { core::mem::transmute(ms) };
        // SAFETY: `obj` is a live ObjC object.
        return unsafe { f(obj, sel) };
    }
    obj as u64 >> 4
}

/// The header of an object made here (not a `CFSTR` constant).
///
/// # Safety
/// `cf` is a live object of this framework.
pub unsafe fn header<'a>(cf: Ref) -> &'a Header {
    // SAFETY: the caller's contract.
    unsafe { &*(cf as *const Header) }
}

/// The type of an object.
pub fn type_of(cf: Ref) -> usize {
    if cf.is_null() {
        crash("CFGetTypeID: NULL");
    }
    if is_constant_string(cf) {
        return id::STRING;
    }
    if is_pure_objc(cf) {
        return 0;
    }
    // SAFETY: a CF object (the API's contract).
    (unsafe { header(cf) }.info & 0xffff) as usize
}

pub fn is_mutable(cf: Ref) -> bool {
    // SAFETY: a CF object made here.
    !is_constant_string(cf) && !is_pure_objc(cf) && unsafe { header(cf) }.info & MUTABLE != 0
}

/// Make an object of `T` (whose first field is its [`Header`]) with
/// `alloc` (null: the default allocator); `None` if the allocator gave no
/// memory.
pub fn make<T>(alloc: Ref, t: usize, mutable: bool, build: impl FnOnce(Header) -> T) -> *mut T {
    let alloc = crate::allocator::resolve(alloc);
    let p = crate::allocator::allocate(alloc, core::mem::size_of::<T>()) as *mut T;
    if p.is_null() {
        crash("out of memory");
    }
    let h = Header {
        isa: UnsafeCell::new(class_of(t, mutable)),
        info: t as u64 | if mutable { MUTABLE } else { 0 },
        rc: AtomicU64::new(1),
        alloc: crate::allocator::retain_for_object(alloc),
    };
    // SAFETY: fresh memory of the size of `T` from the allocator (16-byte
    // aligned, as CF allocators return).
    unsafe { p.write(build(h)) };
    p
}

/// Free an object whose count reached zero: its type's clean-up, then its
/// memory back to its allocator.
///
/// # Safety
/// `cf` is an object of `T` made by [`make`] and nobody uses it any more.
pub unsafe fn destroy<T>(cf: Ref) {
    let p = cf as *mut T;
    // SAFETY: the caller's contract.
    let alloc = unsafe { header(cf) }.alloc;
    // SAFETY: as above; the value is dropped once.
    unsafe { core::ptr::drop_in_place(p) };
    crate::allocator::deallocate(alloc, p as *mut c_void);
    crate::allocator::release_for_object(alloc);
}

/// Run the clean-up of a type and free the object.
///
/// # Safety
/// `cf`'s count reached zero.
unsafe fn finalize(cf: Ref) {
    // SAFETY: the caller's contract; each type frees its own kind.
    unsafe {
        match type_of(cf) {
            id::STRING => string::destroy(cf),
            id::ARRAY => crate::array::destroy(cf),
            id::DICTIONARY | id::SET => crate::dict::destroy(cf),
            id::DATA => crate::data::destroy(cf),
            id::NUMBER => crate::number::destroy(cf),
            id::DATE => crate::date::destroy(cf),
            id::URL => crate::url::destroy(cf),
            id::ALLOCATOR => crate::allocator::destroy(cf),
            id::BUNDLE => crate::bundle::destroy(cf),
            id::SOURCE | id::TIMER | id::OBSERVER | id::RUN_LOOP => crate::runloop::destroy(cf),
            id::CHARACTER_SET => crate::charset::destroy(cf),
            id::ATTRIBUTED_STRING => crate::attr_string::destroy(cf),
            id::ERROR => crate::error::destroy(cf),
            id::UUID => crate::uuid::destroy(cf),
            id::LOCALE => crate::locale::destroy(cf),
            id::MACH_PORT => crate::mach_port::destroy(cf),
            t => {
                if let Some(reg) = external_class(t) {
                    if let Some(fin) = reg.raw.finalize {
                        fin(cf);
                    }
                    let alloc = header(cf).alloc;
                    crate::allocator::deallocate(alloc, cf as *mut c_void);
                    crate::allocator::release_for_object(alloc);
                }
            }
        }
    }
}

pub fn retain(cf: Ref) -> Ref {
    if cf.is_null() {
        crash("CFRetain: NULL");
    }
    if is_constant_string(cf) {
        return cf;
    }
    if is_pure_objc(cf) {
        return objc_retain_raw(cf);
    }
    // SAFETY: a CF object (the API's contract).
    let h = unsafe { header(cf) };
    if h.info & IMMORTAL == 0 {
        h.rc.fetch_add(1, Ordering::Relaxed);
    }
    cf
}

pub fn release(cf: Ref) {
    if cf.is_null() {
        crash("CFRelease: NULL");
    }
    if is_constant_string(cf) {
        return;
    }
    if is_pure_objc(cf) {
        objc_release_raw(cf);
        return;
    }
    // SAFETY: a CF object (the API's contract).
    let h = unsafe { header(cf) };
    if h.info & IMMORTAL != 0 {
        return;
    }
    if h.rc.fetch_sub(1, Ordering::AcqRel) == 1 {
        // SAFETY: the last reference went.
        unsafe { finalize(cf) };
    }
}

/// Retain `cf` unless it is null.
pub fn retain_opt(cf: Ref) -> Ref {
    if !cf.is_null() {
        retain(cf);
    }
    cf
}

pub fn release_opt(cf: Ref) {
    if !cf.is_null() {
        release(cf);
    }
}

pub fn equal(a: Ref, b: Ref) -> bool {
    if a.is_null() || b.is_null() {
        crash("CFEqual: NULL");
    }
    if a == b {
        return true;
    }
    if is_pure_objc(a) {
        return objc_is_equal(a, b);
    }
    if is_pure_objc(b) {
        return objc_is_equal(b, a);
    }
    let (ta, tb) = (type_of(a), type_of(b));
    // A number equals a Boolean of the same value, either way round.
    if (ta == id::NUMBER && tb == id::BOOLEAN) || (ta == id::BOOLEAN && tb == id::NUMBER) {
        return crate::number::number_or_bool(a) == crate::number::number_or_bool(b);
    }
    if ta != tb {
        return false;
    }
    match ta {
        id::STRING => string::units(a)[..] == string::units(b)[..],
        id::NUMBER => crate::number::equal(a, b),
        id::DATA => crate::data::bytes(a) == crate::data::bytes(b),
        id::ARRAY => crate::array::equal(a, b),
        id::DICTIONARY | id::SET => crate::dict::equal(a, b),
        id::DATE => crate::date::time(a) == crate::date::time(b),
        id::URL => crate::url::equal(a, b),
        id::CHARACTER_SET => crate::charset::equal(a, b),
        id::ATTRIBUTED_STRING => crate::attr_string::equal(a, b),
        id::UUID => crate::uuid::equal(a, b),
        id::ERROR => crate::error::equal(a, b),
        id::LOCALE => crate::locale::equal(a, b),
        t => external_class(t)
            .and_then(|reg| reg.raw.equal)
            // SAFETY: registered class callback invoked with two live instances of that class.
            .is_some_and(|eq_fn| unsafe { eq_fn(a, b) } != 0),
    }
}

pub fn hash(cf: Ref) -> u64 {
    if cf.is_null() {
        crash("CFHash: NULL");
    }
    if is_pure_objc(cf) {
        return objc_hash(cf);
    }
    match type_of(cf) {
        id::STRING => poly_cf::text::hash_units(&string::units(cf)),
        id::NUMBER | id::BOOLEAN => poly_cf::number::hash(crate::number::number_or_bool(cf)),
        id::DATA => poly_cf::text::hash_bytes(crate::data::bytes(cf)),
        id::ARRAY => crate::array::count(cf) as u64,
        id::DICTIONARY | id::SET => crate::dict::count(cf) as u64,
        id::DATE => crate::date::time(cf).to_bits(),
        id::URL => crate::url::hash(cf),
        id::UUID => crate::uuid::hash(cf),
        id::ATTRIBUTED_STRING => crate::attr_string::hash(cf),
        id::NULL => 1984,
        t => match external_class(t).and_then(|reg| reg.raw.hash) {
            // SAFETY: registered class callback invoked with a live instance of that class.
            Some(hash_fn) => (unsafe { hash_fn(cf) }) as u64,
            None => cf as u64 >> 4,
        },
    }
}

/// Text helpers for descriptions.
pub fn units_of(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// `<CFType 0xADDR [0xALLOC]>` with the object's and its allocator's
/// addresses.
pub fn prefix(cf: Ref, name: &str) -> alloc::string::String {
    let alloc = if is_constant_string(cf) || is_pure_objc(cf) {
        crate::allocator::system_default()
    } else {
        // SAFETY: a CF object made here.
        let h = unsafe { header(cf) };
        if h.info & IMMORTAL != 0 || h.alloc.is_null() { crate::allocator::system_default() } else { h.alloc }
    };
    alloc::format!("<{name} {:p} [{:p}]>", cf, alloc)
}

/// `CFCopyDescription`'s text.
pub fn describe(cf: Ref) -> Vec<u16> {
    let t = type_of(cf);
    let name = any_type_name(t).unwrap_or("CFType");
    match t {
        id::STRING => {
            let mut v = units_of(&prefix(cf, name));
            v.extend(units_of("{contents = \""));
            v.extend_from_slice(&string::units(cf));
            v.extend(units_of("\"}"));
            v
        }
        id::NULL => units_of(&prefix(cf, name)),
        id::BOOLEAN => units_of(&alloc::format!(
            "{}{{value = {}}}",
            prefix(cf, name),
            if crate::number::bool_value(cf) { "true" } else { "false" }
        )),
        id::NUMBER => units_of(&alloc::format!("{}{}", prefix(cf, name), crate::number::description_body(cf))),
        id::DATA => {
            let b = crate::data::bytes(cf);
            units_of(&alloc::format!(
                "{}{{length = {}, capacity = {}, bytes = {}}}",
                prefix(cf, name),
                b.len(),
                crate::data::capacity(cf),
                poly_cf::text::data_bytes(b)
            ))
        }
        id::ARRAY => crate::array::describe(cf),
        id::DICTIONARY => crate::dict::describe(cf),
        id::SET => crate::dict::describe_set(cf),
        id::DATE => units_of(&alloc::format!("{}{{time = {}}}", prefix(cf, name), crate::date::time(cf))),
        id::URL => {
            let mut v = units_of(&prefix(cf, name));
            v.extend(units_of("{string = "));
            v.extend_from_slice(&string::units(crate::url::string(cf)));
            v.extend(units_of("}"));
            v
        }
        _ => {
            if let Some(reg) = external_class(t) {
                let custom = if let Some(desc_fn) = reg.raw.copy_debug_desc {
                    // SAFETY: registered class callback invoked with a live instance.
                    unsafe { desc_fn(cf) }
                } else if let Some(fmt_fn) = reg.raw.copy_formatting_desc {
                    // SAFETY: registered class callback invoked with a live instance and null options.
                    unsafe { fmt_fn(cf, core::ptr::null()) }
                } else {
                    core::ptr::null()
                };
                if !custom.is_null() {
                    let units = string::units(custom).to_vec();
                    release(custom);
                    return units;
                }
            }
            units_of(&prefix(cf, name))
        }
    }
}

/// The text of an object inside a collection or for `%@`: a string as
/// itself, a number as its value, a Boolean as `true`/`false`, the rest
/// as its description.
pub fn formatting(cf: Ref) -> Vec<u16> {
    match type_of(cf) {
        id::STRING => string::units(cf).to_vec(),
        id::NUMBER => units_of(&crate::number::value_text(cf)),
        id::BOOLEAN => units_of(if crate::number::bool_value(cf) { "true" } else { "false" }),
        _ => describe(cf),
    }
}

// ----- exports -----

#[unsafe(no_mangle)]
pub extern "C" fn CFRetain(cf: Ref) -> Ref {
    retain(cf)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFRelease(cf: Ref) {
    release(cf)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAutorelease(cf: Ref) -> Ref {
    // No autorelease pool yet (it comes with the Objective-C runtime): the
    // object stays alive, as if the pool were never drained.
    cf
}

#[unsafe(no_mangle)]
pub extern "C" fn CFGetRetainCount(cf: Ref) -> CFIndex {
    if cf.is_null() {
        crash("CFGetRetainCount: NULL");
    }
    if is_constant_string(cf) {
        return IMMORTAL_COUNT;
    }
    if is_pure_objc(cf) {
        return 1;
    }
    // SAFETY: a CF object.
    let h = unsafe { header(cf) };
    if h.info & IMMORTAL != 0 { IMMORTAL_COUNT } else { h.rc.load(Ordering::Relaxed) as CFIndex }
}

#[unsafe(no_mangle)]
pub extern "C" fn CFGetTypeID(cf: Ref) -> CFTypeID {
    type_of(cf)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFEqual(a: Ref, b: Ref) -> Boolean {
    equal(a, b) as Boolean
}

#[unsafe(no_mangle)]
pub extern "C" fn CFHash(cf: Ref) -> CFHashCode {
    hash(cf) as CFHashCode
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCopyDescription(cf: Ref) -> Ref {
    if cf.is_null() {
        crash("CFCopyDescription: NULL");
    }
    string::from_units(core::ptr::null(), describe(cf), false)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFCopyTypeIDDescription(t: CFTypeID) -> Ref {
    match any_type_name(t) {
        Some(n) => string::from_units(core::ptr::null(), units_of(n), false),
        None => core::ptr::null(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CFGetAllocator(cf: Ref) -> Ref {
    if is_constant_string(cf) || is_pure_objc(cf) {
        return crate::allocator::system_default();
    }
    // SAFETY: a CF object.
    let h = unsafe { header(cf) };
    if h.info & IMMORTAL != 0 || h.alloc.is_null() { crate::allocator::system_default() } else { h.alloc }
}

#[unsafe(no_mangle)]
pub extern "C" fn CFShow(cf: Ref) {
    let mut out = Vec::new();
    if cf.is_null() {
        out.extend_from_slice(b"(null)");
    } else {
        let text = if type_of(cf) == id::STRING { string::units(cf).to_vec() } else { describe(cf) };
        poly_cf::encoding::to_utf8_lossy(&text, &mut out);
    }
    out.push(b'\n');
    crate::sys::stderr(&out);
}

/// Install a bridged Objective-C class pointer for a CoreFoundation type.
/// `type_and_flags`: low 16 bits are the `CFTypeID`, bit 17 (`MUTABLE`) selects
/// the mutable class variant. Also updates immortal singletons (`kCFBoolean*`,
/// `kCFNull`, `kCFNumberNaN`, infinities) so they immediately respond to ObjC
/// messages.
#[unsafe(no_mangle)]
pub extern "C" fn _CFRuntimeBridgeClasses(type_and_flags: usize, objc_class: *const c_void) {
    let t = type_and_flags & 0xffff;
    let mutable = (type_and_flags as u64) & MUTABLE != 0;
    if let Some(slot) = bridge_slot(t, mutable) {
        BRIDGED_ISA[slot].store(objc_class as usize, Ordering::Release);
    }
    if !objc_class.is_null() {
        let cls = objc_class as *const Class;
        // SAFETY: called once during Foundation's image initialization.
        unsafe {
            match t {
                id::NUMBER => crate::number::bridge_numbers(cls),
                id::BOOLEAN => crate::number::bridge_booleans(cls),
                id::NULL => crate::number::bridge_null(cls),
                _ => {}
            }
        }
    }
}

/// Register an external CoreFoundation class (`<CoreFoundation/CFRuntime.h>`).
/// Returns the newly assigned `CFTypeID`, or `0` (`_kCFRuntimeNotATypeID`) if
/// `cls` is null or the type ID table is full.
///
/// # Safety
/// `cls` is null or points to a valid `CFRuntimeClass` struct (version-0 fields).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _CFRuntimeRegisterClass(cls: *const CFRuntimeClass) -> CFTypeID {
    if cls.is_null() {
        return 0;
    }
    // SAFETY: caller guarantees `cls` points to a readable `CFRuntimeClass`.
    let raw = unsafe { *cls };
    let name = if raw.class_name.is_null() {
        String::from("CFType")
    } else {
        // SAFETY: `class_name` is a NUL-terminated ASCII C string per CFRuntime.h.
        let bytes = unsafe { string::c_bytes(raw.class_name) };
        String::from_utf8_lossy(bytes).into_owned()
    };
    // SAFETY: v0 is single-threaded; no callbacks run during registration.
    let table = unsafe { EXTERNAL_CLASSES.get() };
    let type_id = id::FIRST_EXTERNAL + table.len();
    if type_id > id::MAX_TYPE_ID {
        return 0;
    }
    table.push(Box::new(RegisteredClass { raw, class: Class::new(type_id), name }));
    type_id
}

/// Return the `CFRuntimeClass` registered for `type_id`, or null if `type_id`
/// does not refer to an externally registered class.
#[unsafe(no_mangle)]
pub extern "C" fn _CFRuntimeGetClassWithTypeID(type_id: CFTypeID) -> *const CFRuntimeClass {
    match external_class(type_id) {
        Some(reg) => &raw const reg.raw,
        None => core::ptr::null(),
    }
}

/// Allocate and initialize an instance of a CoreFoundation class
/// (`<CoreFoundation/CFRuntime.h>`). The caller's `extra_bytes` following the
/// framework [`Header`] are zero-initialized.
#[unsafe(no_mangle)]
pub extern "C" fn _CFRuntimeCreateInstance(
    alloc: Ref,
    type_id: CFTypeID,
    extra_bytes: CFIndex,
    _category: *const u8,
) -> Ref {
    let extra = extra_bytes.max(0) as usize;
    let hdr_size = core::mem::size_of::<Header>();
    let Some(total) = hdr_size.checked_add(extra) else {
        return core::ptr::null();
    };
    let resolved = crate::allocator::resolve(alloc);
    let p = crate::allocator::allocate(resolved, total) as *mut u8;
    if p.is_null() {
        return core::ptr::null();
    }
    if extra > 0 {
        // SAFETY: `p` has `hdr_size + extra` allocated bytes.
        unsafe { core::ptr::write_bytes(p.add(hdr_size), 0, extra) };
    }
    let h = Header {
        isa: UnsafeCell::new(class_of(type_id, false)),
        info: (type_id & id::MAX_TYPE_ID) as u64,
        rc: AtomicU64::new(1),
        alloc: crate::allocator::retain_for_object(resolved),
    };
    // SAFETY: `p` points to freshly allocated memory at least `size_of::<Header>()` bytes,
    // 16-byte aligned as CF allocators return.
    unsafe { (p as *mut Header).write(h) };
    let cf = p as Ref;
    if let Some(init_fn) = external_class(type_id).and_then(|reg| reg.raw.init) {
        // SAFETY: registered class `init` callback invoked on a freshly initialized instance.
        unsafe { init_fn(cf) };
    }
    cf
}

/// Static empty array and dictionary singletons exported for Objective-C
/// constant collections (`___NSArray0__struct`, `___NSDictionary0__struct`).
#[unsafe(no_mangle)]
pub static __NSArray0__struct: Header = Header::immortal(&ARRAY_CLASS, id::ARRAY);
#[unsafe(no_mangle)]
pub static __NSDictionary0__struct: Header = Header::immortal(&DICTIONARY_CLASS, id::DICTIONARY);
