//! Poly's own `CoreText.framework`: a thin Mach-O dylib over [`poly_ct`],
//! linked against Poly's `libSystem.B.dylib`, `CoreFoundation.framework`, and
//! `CoreGraphics.framework` (`cargo xtask coretext`).

#![no_std]
#![allow(non_snake_case, non_upper_case_globals, clippy::not_unsafe_ptr_arg_deref)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ffi::{c_char, c_void};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use poly_cg::{AffineTransform, PathElement, Point, Rect, Size};
use poly_ct::{NAME_COPYRIGHT, NAME_FULL, NAME_POSTSCRIPT, NAME_STYLE, NAME_UNIQUE, NAME_VERSION, ShapedRun};

type Ref = *const c_void;
type Boolean = u8;
type CFIndex = isize;
type CFTypeID = usize;

const CF_STRING_UTF8: u32 = 0x0800_0100;
const CF_NUMBER_SINT32: isize = 3;
const CF_NUMBER_FLOAT64: isize = 6;
const O_RDONLY: i32 = 0;

const TYPE_FONT: usize = 320;
const TYPE_DESCRIPTOR: usize = 321;
const TYPE_LINE: usize = 322;
const TYPE_RUN: usize = 323;
const TYPE_COLLECTION: usize = 324;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CFRange {
    location: CFIndex,
    length: CFIndex,
}

#[repr(C)]
pub struct Class {
    objc: [usize; 10],
    type_id: usize,
}
// SAFETY: immutable static class record.
unsafe impl Sync for Class {}

#[repr(C)]
pub struct ConstStr {
    isa: *const Class,
    flags: u32,
    pad: u32,
    ptr: *const u8,
    len: isize,
}
// SAFETY: immutable static constant string.
unsafe impl Sync for ConstStr {}

#[repr(C)]
pub struct Shared<T>(*const T);
// SAFETY: points to immutable static constant string.
unsafe impl<T> Sync for Shared<T> {}

#[repr(C)]
struct Header {
    isa: *const Class,
    info: u64,
    rc: AtomicU64,
    alloc: Ref,
}

impl Header {
    const fn new(class: &'static Class, type_id: usize) -> Self {
        Self { isa: class, info: type_id as u64, rc: AtomicU64::new(1), alloc: core::ptr::null() }
    }
}

static FONT_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_FONT };
static DESC_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_DESCRIPTOR };
static LINE_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_LINE };
static RUN_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_RUN };
static COLLECTION_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_COLLECTION };

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn posix_memalign(out: *mut *mut c_void, align: usize, n: usize) -> i32;
    fn open(path: *const c_char, flags: i32, ...) -> i32;
    fn read(fd: i32, buf: *mut c_void, n: usize) -> isize;
    fn close(fd: i32) -> i32;
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn dlsym(handle: *mut c_void, symbol: *const u8) -> *mut c_void;

    static __CFConstantStringClassReference: Class;
    static kCFTypeArrayCallBacks: c_void;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;

    fn CFGetTypeID(cf: Ref) -> CFTypeID;
    fn CFStringGetTypeID() -> CFTypeID;
    fn CFNumberGetTypeID() -> CFTypeID;
    fn CFDictionaryGetTypeID() -> CFTypeID;
    fn CFRetain(cf: Ref) -> Ref;
    fn CFRelease(cf: Ref);

    fn CFStringGetLength(s: Ref) -> CFIndex;
    fn CFStringGetCharacters(s: Ref, range: CFRange, buf: *mut u16);
    fn CFStringGetMaximumSizeForEncoding(len: CFIndex, enc: u32) -> CFIndex;
    fn CFStringGetCString(s: Ref, buf: *mut c_char, size: CFIndex, enc: u32) -> Boolean;
    fn CFStringCreateWithBytes(alloc: Ref, bytes: *const u8, len: CFIndex, enc: u32, ext: Boolean) -> Ref;
    fn CFDataCreate(alloc: Ref, bytes: *const u8, len: CFIndex) -> Ref;
    fn CFDataGetBytePtr(data: Ref) -> *const u8;
    fn CFDataGetLength(data: Ref) -> CFIndex;
    fn CFNumberCreate(alloc: Ref, the_type: isize, value_ptr: *const c_void) -> Ref;
    fn CFNumberGetValue(num: Ref, the_type: isize, value_ptr: *mut c_void) -> Boolean;
    fn CFArrayCreate(alloc: Ref, values: *const Ref, count: CFIndex, cb: *const c_void) -> Ref;
    fn CFDictionaryCreate(
        alloc: Ref,
        keys: *const Ref,
        values: *const Ref,
        count: CFIndex,
        kcb: *const c_void,
        vcb: *const c_void,
    ) -> Ref;
    fn CFDictionaryCreateCopy(alloc: Ref, dict: Ref) -> Ref;
    fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
    fn CFURLGetFileSystemRepresentation(url: Ref, resolve: Boolean, buf: *mut u8, max_len: CFIndex) -> Boolean;
    fn CFCharacterSetCreateMutable(alloc: Ref) -> *mut c_void;
    fn CFCharacterSetAddCharactersInRange(the_set: *mut c_void, the_range: CFRange);
    fn CFCharacterSetCreateCopy(alloc: Ref, the_set: Ref) -> Ref;

    fn CGDataProviderCreateWithCFData(data: Ref) -> Ref;
    fn CGDataProviderRelease(provider: Ref);
    fn CGFontCreateWithDataProvider(provider: Ref) -> Ref;
    fn CGPathCreateMutable() -> *mut c_void;
    fn CGPathMoveToPoint(path: *mut c_void, m: *const AffineTransform, x: f64, y: f64);
    fn CGPathAddLineToPoint(path: *mut c_void, m: *const AffineTransform, x: f64, y: f64);
    fn CGPathAddQuadCurveToPoint(path: *mut c_void, m: *const AffineTransform, cpx: f64, cpy: f64, x: f64, y: f64);
    fn CGPathAddCurveToPoint(
        path: *mut c_void,
        m: *const AffineTransform,
        c1x: f64,
        c1y: f64,
        c2x: f64,
        c2y: f64,
        x: f64,
        y: f64,
    );
    fn CGPathCloseSubpath(path: *mut c_void);
    fn CGPathRelease(path: Ref);
    fn CGContextBeginPath(ctx: Ref);
    fn CGContextAddPath(ctx: Ref, path: Ref);
    fn CGContextFillPath(ctx: Ref);
}

struct Malloc;

// SAFETY: delegates to libSystem allocator.
unsafe impl GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: plain C call.
            unsafe { malloc(layout.size().max(1)) as *mut u8 }
        } else {
            let mut p = core::ptr::null_mut();
            // SAFETY: valid out pointer.
            let r = unsafe { posix_memalign(&mut p, layout.align(), layout.size().max(1)) };
            if r == 0 { p as *mut u8 } else { core::ptr::null_mut() }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        // SAFETY: `ptr` came from malloc/posix_memalign.
        unsafe { free(ptr as *mut c_void) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: `ptr` came from malloc.
            unsafe { realloc(ptr as *mut c_void, new_size.max(1)) as *mut u8 }
        } else {
            // SAFETY: allocate, copy, free.
            unsafe {
                let new = self.alloc(Layout::from_size_align_unchecked(new_size, layout.align()));
                if !new.is_null() {
                    core::ptr::copy_nonoverlapping(ptr, new, layout.size().min(new_size));
                    self.dealloc(ptr, layout);
                }
                new
            }
        }
    }
}

#[global_allocator]
static HEAP: Malloc = Malloc;

fn crash(msg: &str) -> ! {
    // SAFETY: valid stderr slices.
    unsafe {
        write(2, b"CoreText: ".as_ptr() as *const c_void, 10);
        write(2, msg.as_ptr() as *const c_void, msg.len());
        write(2, b"\n".as_ptr() as *const c_void, 1);
        core::arch::asm!("ud2", options(noreturn));
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    crash("internal error")
}

#[unsafe(no_mangle)]
extern "C" fn __atomic_load_16(_p: *const u8, _order: i32) -> u128 {
    crash("16-byte atomics are not supported")
}

struct Global<T>(UnsafeCell<T>);
// SAFETY: single-threaded v0 runtime.
unsafe impl<T> Sync for Global<T> {}
impl<T> Global<T> {
    const fn new(v: T) -> Self {
        Self(UnsafeCell::new(v))
    }
    #[allow(clippy::mut_from_ref)]
    unsafe fn get(&self) -> &mut T {
        // SAFETY: single-threaded v0 runtime.
        unsafe { &mut *self.0.get() }
    }
}

// ----- Constant strings -----

macro_rules! key_const {
    ($static_name:ident, $export_name:ident, $text:literal) => {
        static $static_name: ConstStr = ConstStr {
            isa: &raw const __CFConstantStringClassReference,
            flags: 0x07C8,
            pad: 0,
            ptr: concat!($text, "\0").as_ptr(),
            len: $text.len() as isize,
        };
        #[unsafe(no_mangle)]
        pub static $export_name: Shared<ConstStr> = Shared(&$static_name);
    };
}

key_const!(K_FONT_ATTR, kCTFontAttributeName, "NSFont");
key_const!(K_COPYRIGHT, kCTFontCopyrightNameKey, "CTFontCopyrightNameKey");
key_const!(K_DISPLAY_ATTR, kCTFontDisplayNameAttribute, "NSFontVisibleNameAttribute");
key_const!(K_FAMILY_ATTR, kCTFontFamilyNameAttribute, "NSFontFamilyAttribute");
key_const!(K_FAMILY_KEY, kCTFontFamilyNameKey, "CTFontFamilyNameKey");
key_const!(K_FULL_KEY, kCTFontFullNameKey, "CTFontFullNameKey");
key_const!(K_NAME_ATTR, kCTFontNameAttribute, "NSFontNameAttribute");
key_const!(K_PS_KEY, kCTFontPostScriptNameKey, "CTFontPostScriptNameKey");
key_const!(K_SIZE_ATTR, kCTFontSizeAttribute, "NSFontSizeAttribute");
key_const!(K_SLANT_TRAIT, kCTFontSlantTrait, "CTFontSlantTrait");
key_const!(K_STYLE_ATTR, kCTFontStyleNameAttribute, "NSFontFaceAttribute");
key_const!(K_STYLE_KEY, kCTFontStyleNameKey, "CTFontStyleNameKey");
key_const!(K_SYMBOLIC_TRAIT, kCTFontSymbolicTrait, "CTFontSymbolicTrait");
key_const!(K_TRAITS_ATTR, kCTFontTraitsAttribute, "NSFontTraitsAttribute");
key_const!(K_UNIQUE_KEY, kCTFontUniqueNameKey, "CTFontUniqueNameKey");
key_const!(K_VERSION_KEY, kCTFontVersionNameKey, "CTFontVersionNameKey");
key_const!(K_WEIGHT_TRAIT, kCTFontWeightTrait, "CTFontWeightTrait");
key_const!(K_WIDTH_TRAIT, kCTFontWidthTrait, "CTFontWidthTrait");
key_const!(K_CASCADE_LIST_ATTR, kCTFontCascadeListAttribute, "NSCTFontCascadeListAttribute");
key_const!(K_COLL_REMOVE_DUPS, kCTFontCollectionRemoveDuplicatesOption, "CTFontCollectionRemoveDuplicatesOption");
key_const!(K_FORMAT_ATTR, kCTFontFormatAttribute, "NSCTFontFormatAttribute");
key_const!(
    K_MGR_FONTS_CHANGED,
    kCTFontManagerRegisteredFontsChangedNotification,
    "CTFontManagerRegisteredFontsChangedNotification"
);
key_const!(K_VARIATION_ATTR, kCTFontVariationAttribute, "NSCTFontVariationAttribute");
key_const!(K_VARIATION_AXES_ATTR, kCTFontVariationAxesAttribute, "NSCTFontVariationAxesAttribute");
key_const!(K_VAR_DEFAULT_KEY, kCTFontVariationAxisDefaultValueKey, "NSCTFontVariationAxisDefaultValueKey");
key_const!(K_VAR_ID_KEY, kCTFontVariationAxisIdentifierKey, "NSCTFontVariationAxisIdentifierKey");
key_const!(K_VAR_MAX_KEY, kCTFontVariationAxisMaximumValueKey, "NSCTFontVariationAxisMaximumValueKey");
key_const!(K_VAR_MIN_KEY, kCTFontVariationAxisMinimumValueKey, "NSCTFontVariationAxisMinimumValueKey");

// ----- Font registry & objects -----

type FontBytes = Arc<Vec<u8>>;

struct FontEntry {
    family: String,
    postscript: String,
    full: String,
    bytes: FontBytes,
}

static REGISTRY_LOCK: AtomicBool = AtomicBool::new(false);
static REGISTRY: Global<Vec<FontEntry>> = Global::new(Vec::new());
static REGISTRY_INIT: AtomicBool = AtomicBool::new(false);

struct RegGuard;
impl core::ops::Deref for RegGuard {
    type Target = Vec<FontEntry>;
    fn deref(&self) -> &Vec<FontEntry> {
        // SAFETY: `REGISTRY_LOCK` is held.
        unsafe { &*REGISTRY.get() }
    }
}
impl core::ops::DerefMut for RegGuard {
    fn deref_mut(&mut self) -> &mut Vec<FontEntry> {
        // SAFETY: `REGISTRY_LOCK` is held exclusively.
        unsafe { REGISTRY.get() }
    }
}
impl Drop for RegGuard {
    fn drop(&mut self) {
        REGISTRY_LOCK.store(false, Ordering::Release);
    }
}

fn build_default_ttf(family: &str, postscript: &str) -> Vec<u8> {
    let num_glyphs: u16 = 96; // 0 = .notdef, 1..=95 = ASCII 0x20..=0x7E
    let mut tables: Vec<(&[u8; 4], Vec<u8>)> = Vec::new();

    // head (54 bytes)
    let mut head = alloc::vec![0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[4..8].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[16..18].copy_from_slice(&0x000Bu16.to_be_bytes()); // flags
    head[18..20].copy_from_slice(&1000u16.to_be_bytes()); // unitsPerEm
    head[36..38].copy_from_slice(&0i16.to_be_bytes());
    head[38..40].copy_from_slice(&(-200i16).to_be_bytes());
    head[40..42].copy_from_slice(&600i16.to_be_bytes());
    head[42..44].copy_from_slice(&800i16.to_be_bytes());
    head[46..48].copy_from_slice(&8u16.to_be_bytes()); // lowestRecPPEM
    head[48..50].copy_from_slice(&2i16.to_be_bytes()); // fontDirectionHint
    head[50..52].copy_from_slice(&1i16.to_be_bytes()); // indexToLocFormat = long (32-bit)
    tables.push((b"head", head));

    // hhea (36 bytes)
    let mut hhea = alloc::vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
    hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
    hhea[8..10].copy_from_slice(&100i16.to_be_bytes());
    hhea[10..12].copy_from_slice(&600u16.to_be_bytes()); // advanceWidthMax
    hhea[16..18].copy_from_slice(&600i16.to_be_bytes()); // xMaxExtent
    hhea[18..20].copy_from_slice(&1i16.to_be_bytes()); // caretSlopeRise
    hhea[34..36].copy_from_slice(&num_glyphs.to_be_bytes());
    tables.push((b"hhea", hhea));

    // maxp v1.0 (32 bytes)
    let mut maxp = alloc::vec![0u8; 32];
    maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    maxp[4..6].copy_from_slice(&num_glyphs.to_be_bytes());
    maxp[6..8].copy_from_slice(&4u16.to_be_bytes());
    maxp[8..10].copy_from_slice(&1u16.to_be_bytes());
    tables.push((b"maxp", maxp));

    // hmtx
    let mut hmtx = Vec::with_capacity(usize::from(num_glyphs) * 4);
    for g in 0..num_glyphs {
        let (adv, lsb): (u16, i16) = if g == 1 { (300, 0) } else { (600, 50) };
        hmtx.extend_from_slice(&adv.to_be_bytes());
        hmtx.extend_from_slice(&lsb.to_be_bytes());
    }
    tables.push((b"hmtx", hmtx));

    // loca (long format, num_glyphs + 1 entries, all 0) + minimal glyf
    tables.push((b"loca", alloc::vec![0u8; (usize::from(num_glyphs) + 1) * 4]));
    tables.push((b"glyf", alloc::vec![0u8; 4]));

    // post v3.0 (32 bytes)
    let mut post = alloc::vec![0u8; 32];
    post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
    post[8..10].copy_from_slice(&(-100i16).to_be_bytes());
    post[10..12].copy_from_slice(&50i16.to_be_bytes());
    tables.push((b"post", post));

    // OS/2 v4 (96 bytes)
    let mut os2 = alloc::vec![0u8; 96];
    os2[0..2].copy_from_slice(&4u16.to_be_bytes());
    os2[2..4].copy_from_slice(&600i16.to_be_bytes()); // xAvgCharWidth
    os2[4..6].copy_from_slice(&400u16.to_be_bytes()); // usWeightClass
    os2[6..8].copy_from_slice(&5u16.to_be_bytes()); // usWidthClass
    os2[62..64].copy_from_slice(&0x0040u16.to_be_bytes()); // fsSelection = REGULAR
    os2[64..66].copy_from_slice(&0x0020u16.to_be_bytes()); // usFirstCharIndex
    os2[66..68].copy_from_slice(&0x007Eu16.to_be_bytes()); // usLastCharIndex
    os2[68..70].copy_from_slice(&800i16.to_be_bytes()); // sTypoAscender
    os2[70..72].copy_from_slice(&(-200i16).to_be_bytes()); // sTypoDescender
    os2[72..74].copy_from_slice(&100i16.to_be_bytes()); // sTypoLineGap
    os2[74..76].copy_from_slice(&800u16.to_be_bytes()); // usWinAscent
    os2[76..78].copy_from_slice(&200u16.to_be_bytes()); // usWinDescent
    os2[86..88].copy_from_slice(&500i16.to_be_bytes()); // sxHeight
    os2[88..90].copy_from_slice(&700i16.to_be_bytes()); // sCapHeight
    tables.push((b"OS/2", os2));

    // cmap: 2 encoding records (platform 0 enc 3, platform 3 enc 1) -> single format 4 subtable
    // Format 4 with 2 segments: [0x0020..=0x007E] (idDelta = -31 = 0xFFE1) and [0xFFFF..=0xFFFF] (idDelta = 1).
    let mut fmt4 = Vec::with_capacity(32);
    fmt4.extend_from_slice(&4u16.to_be_bytes()); // format
    fmt4.extend_from_slice(&32u16.to_be_bytes()); // length
    fmt4.extend_from_slice(&0u16.to_be_bytes()); // language
    fmt4.extend_from_slice(&4u16.to_be_bytes()); // segCountX2 (2 segments)
    fmt4.extend_from_slice(&4u16.to_be_bytes()); // searchRange
    fmt4.extend_from_slice(&1u16.to_be_bytes()); // entrySelector
    fmt4.extend_from_slice(&0u16.to_be_bytes()); // rangeShift
    fmt4.extend_from_slice(&0x007Eu16.to_be_bytes()); // endCode[0]
    fmt4.extend_from_slice(&0xFFFFu16.to_be_bytes()); // endCode[1]
    fmt4.extend_from_slice(&0u16.to_be_bytes()); // reservedPad
    fmt4.extend_from_slice(&0x0020u16.to_be_bytes()); // startCode[0]
    fmt4.extend_from_slice(&0xFFFFu16.to_be_bytes()); // startCode[1]
    fmt4.extend_from_slice(&((-31i16) as u16).to_be_bytes()); // idDelta[0]: 0x20 -> 1
    fmt4.extend_from_slice(&1u16.to_be_bytes()); // idDelta[1]: 0xFFFF -> 0
    fmt4.extend_from_slice(&0u16.to_be_bytes()); // idRangeOffset[0]
    fmt4.extend_from_slice(&0u16.to_be_bytes()); // idRangeOffset[1]
    let sub_off = 4u32 + 2 * 8;
    let mut cmap = Vec::with_capacity(sub_off as usize + fmt4.len());
    cmap.extend_from_slice(&0u16.to_be_bytes()); // version
    cmap.extend_from_slice(&2u16.to_be_bytes()); // numTables
    // Unicode BMP (0, 3)
    cmap.extend_from_slice(&0u16.to_be_bytes());
    cmap.extend_from_slice(&3u16.to_be_bytes());
    cmap.extend_from_slice(&sub_off.to_be_bytes());
    // Windows Unicode BMP (3, 1)
    cmap.extend_from_slice(&3u16.to_be_bytes());
    cmap.extend_from_slice(&1u16.to_be_bytes());
    cmap.extend_from_slice(&sub_off.to_be_bytes());
    cmap.extend_from_slice(&fmt4);
    tables.push((b"cmap", cmap));

    // name table (platform 3, enc 1, lang 0x0409, UTF-16BE)
    let entries: [(u16, &str); 6] =
        [(1, family), (2, "Regular"), (3, postscript), (4, family), (5, "Version 1.0"), (6, postscript)];
    let mut str_buf = Vec::new();
    let mut recs = Vec::new();
    for (name_id, text) in entries {
        let off = str_buf.len() as u16;
        for u in text.encode_utf16() {
            str_buf.extend_from_slice(&u.to_be_bytes());
        }
        let len = (str_buf.len() as u16) - off;
        recs.push((name_id, len, off));
    }
    let string_offset = (6 + recs.len() * 12) as u16;
    let mut name = Vec::with_capacity(usize::from(string_offset) + str_buf.len());
    name.extend_from_slice(&0u16.to_be_bytes()); // format
    name.extend_from_slice(&(recs.len() as u16).to_be_bytes());
    name.extend_from_slice(&string_offset.to_be_bytes());
    for (name_id, len, off) in recs {
        name.extend_from_slice(&3u16.to_be_bytes()); // platformID = Windows
        name.extend_from_slice(&1u16.to_be_bytes()); // encodingID = Unicode BMP
        name.extend_from_slice(&0x0409u16.to_be_bytes()); // languageID = en-US
        name.extend_from_slice(&name_id.to_be_bytes());
        name.extend_from_slice(&len.to_be_bytes());
        name.extend_from_slice(&off.to_be_bytes());
    }
    name.extend_from_slice(&str_buf);
    tables.push((b"name", name));

    tables.sort_by_key(|(tag, _)| u32::from_be_bytes(**tag));
    let n = tables.len() as u16;
    let entry_selector = 15 - n.leading_zeros() as u16;
    let search_range = (1u16 << entry_selector) * 16;
    let range_shift = n * 16 - search_range;
    let mut out = alloc::vec![0u8; 12 + usize::from(n) * 16];
    out[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    out[4..6].copy_from_slice(&n.to_be_bytes());
    out[6..8].copy_from_slice(&search_range.to_be_bytes());
    out[8..10].copy_from_slice(&entry_selector.to_be_bytes());
    out[10..12].copy_from_slice(&range_shift.to_be_bytes());
    for (i, (tag, body)) in tables.iter().enumerate() {
        let off = out.len();
        let rec = 12 + i * 16;
        let mut csum = 0u32;
        for chunk in body.chunks(4) {
            let mut b = [0u8; 4];
            b[..chunk.len()].copy_from_slice(chunk);
            csum = csum.wrapping_add(u32::from_be_bytes(b));
        }
        out[rec..rec + 4].copy_from_slice(*tag);
        out[rec + 4..rec + 8].copy_from_slice(&csum.to_be_bytes());
        out[rec + 8..rec + 12].copy_from_slice(&(off as u32).to_be_bytes());
        out[rec + 12..rec + 16].copy_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(body);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }
    out
}

fn read_disk_font(path: &[u8]) -> Option<FontBytes> {
    // SAFETY: `path` is NUL-terminated.
    let fd = unsafe { open(path.as_ptr() as *const c_char, O_RDONLY) };
    if fd < 0 {
        return None;
    }
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        // SAFETY: valid read buffer.
        let n = unsafe { read(fd, chunk.as_mut_ptr() as *mut c_void, chunk.len()) };
        if n <= 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n as usize]);
    }
    // SAFETY: closes our descriptor.
    unsafe { close(fd) };
    if poly_ct::scaled_metrics(&bytes, 12.0).is_some() { Some(Arc::new(bytes)) } else { None }
}

fn registry() -> RegGuard {
    while REGISTRY_LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    let mut guard = RegGuard;
    if !REGISTRY_INIT.load(Ordering::Acquire) {
        let sans = read_disk_font(b"/usr/share/poly/fonts/Geist-Regular.ttf\0")
            .or_else(|| read_disk_font(b"/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf\0"));
        let sans_bold = read_disk_font(b"/usr/share/poly/fonts/Geist-SemiBold.ttf\0")
            .or_else(|| read_disk_font(b"/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf\0"));
        let serif = read_disk_font(b"/usr/share/poly/fonts/AveriaSerifLibre-Regular.ttf\0")
            .or_else(|| read_disk_font(b"/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf\0"));
        let mono = read_disk_font(b"/usr/share/poly/fonts/GeistMono-Regular.ttf\0")
            .or_else(|| read_disk_font(b"/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf\0"));
        for (fam, ps, disk) in [
            (".AppleSystemUIFont", ".SFNS-Regular", &sans),
            (".AppleSystemUIFont", ".SFNS-Bold", &sans_bold),
            (".AppleSystemUIFont", ".AppleSystemUIFontBold", &sans_bold),
            (".AppleSystemUIFont", ".AppleSystemUIFontDemi", &sans_bold),
            (".AppleSystemUIFont", ".AppleSystemUIFontMedium", &sans_bold),
            (".AppleSystemUIFont", ".AppleSystemUIFontHeavy", &sans_bold),
            (".AppleSystemUIFont", ".AppleSystemUIFontBlack", &sans_bold),
            (".AppleSystemUIFont", ".AppleSystemUIFaceHeadline", &sans_bold),
            (".AppleSystemUIFontMonospaced", ".AppleSystemUIFontMonospaced-Regular", &mono),
            ("Helvetica", "Helvetica", &sans),
            ("Helvetica", "Helvetica-Bold", &sans_bold),
            ("Helvetica Neue", "HelveticaNeue", &sans),
            ("Helvetica Neue", "HelveticaNeue-Bold", &sans_bold),
            ("Arial", "ArialMT", &sans),
            ("DejaVu Sans", "DejaVuSans", &sans),
            ("Times", "Times-Roman", &serif),
            ("Times New Roman", "TimesNewRomanPSMT", &serif),
            ("Courier", "Courier", &mono),
            ("Menlo", "Menlo-Regular", &mono),
        ] {
            let bytes =
                disk.as_ref().or(sans.as_ref()).cloned().unwrap_or_else(|| Arc::new(build_default_ttf(fam, ps)));
            guard.push(FontEntry {
                family: String::from(fam),
                postscript: String::from(ps),
                full: String::from(fam),
                bytes,
            });
        }
        REGISTRY_INIT.store(true, Ordering::Release);
    }
    guard
}

fn find_font_by_name(name: &str) -> Option<FontBytes> {
    let reg = registry();
    if let Some(e) = reg.iter().find(|e| e.postscript == name || e.family == name || e.full == name) {
        return Some(e.bytes.clone());
    }
    let lower = name.to_ascii_lowercase();
    if (lower.contains("mono") || lower.contains("courier") || lower.contains("menlo"))
        && let Some(e) = reg.iter().find(|e| e.postscript == "Menlo-Regular")
    {
        return Some(e.bytes.clone());
    }
    if (lower.contains("times") || lower.contains("serif"))
        && let Some(e) = reg.iter().find(|e| e.postscript == "Times-Roman")
    {
        return Some(e.bytes.clone());
    }
    if (lower.contains("bold")
        || lower.contains("demi")
        || lower.contains("semibold")
        || lower.contains("heavy")
        || lower.contains("black")
        || lower.contains("headline"))
        && let Some(e) = reg.iter().find(|e| e.postscript == ".SFNS-Bold")
    {
        return Some(e.bytes.clone());
    }
    reg.first().map(|e| e.bytes.clone())
}

#[repr(C)]
struct DescriptorObj {
    header: Header,
    bytes: Option<FontBytes>,
    attrs: Ref,
    size: f64,
}

#[repr(C)]
struct FontObj {
    header: Header,
    bytes: FontBytes,
    size: f64,
    matrix: AffineTransform,
}

const RTLD_DEFAULT: *mut c_void = (-2isize) as *mut c_void;
static OBJC_MSGSEND_FN: AtomicUsize = AtomicUsize::new(0);
static SEL_REG_FN: AtomicUsize = AtomicUsize::new(0);
static SEL_POINT_SIZE: AtomicUsize = AtomicUsize::new(0);
static SEL_FONT_NAME: AtomicUsize = AtomicUsize::new(0);
static SEL_POSTSCRIPT_NAME: AtomicUsize = AtomicUsize::new(0);

fn resolve_sym(slot: &AtomicUsize, name: &[u8]) -> usize {
    let cur = slot.load(Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    // SAFETY: `name` is NUL-terminated; `RTLD_DEFAULT` searches loaded Mach-O images.
    let ptr = unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) as usize };
    if ptr != 0 {
        slot.store(ptr, Ordering::Release);
    }
    ptr
}

fn objc_sel(slot: &AtomicUsize, name: &[u8]) -> u64 {
    let cur = slot.load(Ordering::Acquire);
    if cur != 0 {
        return cur as u64;
    }
    let reg = resolve_sym(&SEL_REG_FN, b"sel_registerName\0");
    if reg == 0 {
        return 0;
    }
    // SAFETY: `sel_registerName` takes a NUL-terminated C string and returns a selector.
    let sel = unsafe {
        let f: extern "C" fn(*const u8) -> u64 = core::mem::transmute(reg);
        f(name.as_ptr())
    };
    if sel != 0 {
        slot.store(sel as usize, Ordering::Release);
    }
    sel
}

fn query_objc_point_size(obj: Ref) -> Option<f64> {
    let send = resolve_sym(&OBJC_MSGSEND_FN, b"objc_msgSend\0");
    let sel = objc_sel(&SEL_POINT_SIZE, b"pointSize\0");
    if send == 0 || sel == 0 {
        return None;
    }
    // SAFETY: `obj` is a toll-free bridged `NSFont` or `NSFontDescriptor` responding to `-pointSize`.
    let sz = unsafe {
        let f: extern "C" fn(u64, u64) -> f64 = core::mem::transmute(send);
        f(obj as u64, sel)
    };
    if sz > 0.0 && sz.is_finite() { Some(sz) } else { None }
}

fn query_objc_string(obj: Ref, sel_slot: &AtomicUsize, sel_name: &[u8]) -> Option<String> {
    let send = resolve_sym(&OBJC_MSGSEND_FN, b"objc_msgSend\0");
    let sel = objc_sel(sel_slot, sel_name);
    if send == 0 || sel == 0 {
        return None;
    }
    // SAFETY: `obj` responds to the string getter selector returning a `CFStringRef`/`NSString*`.
    let s = unsafe {
        let f: extern "C" fn(u64, u64) -> Ref = core::mem::transmute(send);
        f(obj as u64, sel)
    };
    cf_str_to_rust(s)
}

static FALLBACK_LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static BRIDGED_FONTS: Global<Vec<(usize, u64, usize)>> = Global::new(Vec::new());
static BRIDGED_DESCS: Global<Vec<(usize, u64, usize)>> = Global::new(Vec::new());

fn lock_fallback() {
    while FALLBACK_LOCK
        .compare_exchange_weak(
            false,
            true,
            core::sync::atomic::Ordering::Acquire,
            core::sync::atomic::Ordering::Relaxed,
        )
        .is_err()
    {
        core::hint::spin_loop();
    }
}

fn unlock_fallback() {
    FALLBACK_LOCK.store(false, core::sync::atomic::Ordering::Release);
}

fn as_font(font: Ref) -> Option<&'static FontObj> {
    if font.is_null() {
        return None;
    }
    // SAFETY: every CF/ObjC object has an `isa` pointer at offset 0.
    let isa = unsafe { (*(font as *const Header)).isa };
    if isa == &raw const FONT_CLASS {
        // SAFETY: verified `FONT_CLASS` isa -> valid `FontObj`.
        return Some(unsafe { &*(font as *const FontObj) });
    }
    // Toll-free bridged AppKit `NSFont`: query real `pointSize` & `fontName` and cache a
    // matching `FontObj` per `(font_face, point_size)` so every requested size & weight works.
    let size = query_objc_point_size(font).unwrap_or(13.0);
    let name = query_objc_string(font, &SEL_FONT_NAME, b"fontName\0").unwrap_or_default();
    let bytes = find_font_by_name(&name)
        .or_else(|| registry().first().map(|e| e.bytes.clone()))
        .unwrap_or_else(|| Arc::new(Vec::new()));
    let key_ptr = bytes.as_ptr() as usize;
    let key_sz = size.to_bits();

    lock_fallback();
    // SAFETY: guarded by `FALLBACK_LOCK`; cached `FontObj` pointers are immortal allocations.
    let ptr = unsafe {
        let cache = BRIDGED_FONTS.get();
        if let Some(&(_, _, p)) = cache.iter().find(|&&(kp, ks, _)| kp == key_ptr && ks == key_sz) {
            p as *const FontObj
        } else {
            let p = Box::into_raw(Box::new(FontObj {
                header: Header::new(&FONT_CLASS, TYPE_FONT),
                bytes,
                size,
                matrix: AffineTransform::IDENTITY,
            })) as *const FontObj;
            cache.push((key_ptr, key_sz, p as usize));
            p
        }
    };
    unlock_fallback();
    // SAFETY: `ptr` is an immortal leaked `FontObj`.
    Some(unsafe { &*ptr })
}

fn as_desc(desc: Ref) -> Option<&'static DescriptorObj> {
    if desc.is_null() {
        return None;
    }
    // SAFETY: every CF/ObjC object has an `isa` pointer at offset 0.
    let isa = unsafe { (*(desc as *const Header)).isa };
    if isa == &raw const DESC_CLASS {
        // SAFETY: verified `DESC_CLASS` isa -> valid `DescriptorObj`.
        return Some(unsafe { &*(desc as *const DescriptorObj) });
    }
    // Toll-free bridged AppKit `NSFontDescriptor`: query real `pointSize` & `postscriptName`.
    let size = query_objc_point_size(desc).unwrap_or(13.0);
    let name = query_objc_string(desc, &SEL_POSTSCRIPT_NAME, b"postscriptName\0").unwrap_or_default();
    let bytes = find_font_by_name(&name).or_else(|| registry().first().map(|e| e.bytes.clone()));
    let key_ptr = bytes.as_ref().map_or(0, |b| b.as_ptr() as usize);
    let key_sz = size.to_bits();

    lock_fallback();
    // SAFETY: guarded by `FALLBACK_LOCK`; cached `DescriptorObj` pointers are immortal allocations.
    let ptr = unsafe {
        let cache = BRIDGED_DESCS.get();
        if let Some(&(_, _, p)) = cache.iter().find(|&&(kp, ks, _)| kp == key_ptr && ks == key_sz) {
            p as *const DescriptorObj
        } else {
            let p = Box::into_raw(Box::new(DescriptorObj {
                header: Header::new(&DESC_CLASS, TYPE_DESCRIPTOR),
                bytes,
                attrs: core::ptr::null(),
                size,
            })) as *const DescriptorObj;
            cache.push((key_ptr, key_sz, p as usize));
            p
        }
    };
    unlock_fallback();
    // SAFETY: `ptr` is an immortal leaked `DescriptorObj`.
    Some(unsafe { &*ptr })
}

#[repr(C)]
struct RunObj {
    header: Header,
    font: Ref,
    shaped: ShapedRun,
    range: CFRange,
}

#[repr(C)]
struct LineObj {
    header: Header,
    runs: Vec<Ref>,
    runs_array: Ref,
    width: f64,
    trailing_whitespace: f64,
    ascent: f64,
    descent: f64,
    leading: f64,
}

fn cf_str_to_rust(cf: Ref) -> Option<String> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: checks type ID before calling CFString APIs.
    unsafe {
        if CFGetTypeID(cf) != CFStringGetTypeID() {
            return None;
        }
        let len = CFStringGetLength(cf);
        let cap = CFStringGetMaximumSizeForEncoding(len, CF_STRING_UTF8).max(0) as usize + 1;
        let mut buf = alloc::vec![0u8; cap];
        if CFStringGetCString(cf, buf.as_mut_ptr() as *mut c_char, cap as CFIndex, CF_STRING_UTF8) == 0 {
            return None;
        }
        let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Some(String::from_utf8_lossy(&buf[..nul]).into_owned())
    }
}

fn cf_str_to_utf16(cf: Ref) -> Vec<u16> {
    if cf.is_null() {
        return Vec::new();
    }
    // SAFETY: checks type ID before reading UTF-16 code units.
    unsafe {
        if CFGetTypeID(cf) != CFStringGetTypeID() {
            return Vec::new();
        }
        let len = CFStringGetLength(cf).max(0) as usize;
        let mut out = alloc::vec![0u16; len];
        if len > 0 {
            CFStringGetCharacters(cf, CFRange { location: 0, length: len as CFIndex }, out.as_mut_ptr());
        }
        out
    }
}

fn rust_to_cf_str(s: &str) -> Ref {
    // SAFETY: valid UTF-8 byte slice.
    unsafe { CFStringCreateWithBytes(core::ptr::null(), s.as_ptr(), s.len() as CFIndex, CF_STRING_UTF8, 0) }
}

fn make_font(bytes: FontBytes, size: f64, matrix: Option<AffineTransform>) -> Ref {
    let pt = if size > 0.0 { size } else { 12.0 };
    Box::into_raw(Box::new(FontObj {
        header: Header::new(&FONT_CLASS, TYPE_FONT),
        bytes,
        size: pt,
        matrix: matrix.unwrap_or(AffineTransform::IDENTITY),
    })) as Ref
}

// ----- Font Manager & Descriptors -----

#[unsafe(no_mangle)]
pub extern "C" fn CTFontDescriptorGetTypeID() -> CFTypeID {
    TYPE_DESCRIPTOR
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontManagerCreateFontDescriptorFromData(data: Ref) -> Ref {
    if data.is_null() {
        return core::ptr::null();
    }
    // SAFETY: reads bytes from caller's CFData.
    let bytes = unsafe {
        let ptr = CFDataGetBytePtr(data);
        let len = CFDataGetLength(data).max(0) as usize;
        if ptr.is_null() || len == 0 {
            return core::ptr::null();
        }
        core::slice::from_raw_parts(ptr, len).to_vec()
    };
    if poly_ct::scaled_metrics(&bytes, 12.0).is_none() {
        return core::ptr::null();
    }
    Box::into_raw(Box::new(DescriptorObj {
        header: Header::new(&DESC_CLASS, TYPE_DESCRIPTOR),
        bytes: Some(Arc::new(bytes)),
        attrs: core::ptr::null(),
        size: 0.0,
    })) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontManagerRegisterFontsForURL(url: Ref, _scope: u32, _error: *mut Ref) -> Boolean {
    if url.is_null() {
        return 0;
    }
    let mut path_buf = [0u8; 1024];
    // SAFETY: extracts NUL-terminated filesystem path.
    if unsafe { CFURLGetFileSystemRepresentation(url, 1, path_buf.as_mut_ptr(), 1024) } == 0 {
        return 0;
    }
    // SAFETY: opens file read-only.
    let fd = unsafe { open(path_buf.as_ptr() as *const c_char, O_RDONLY) };
    if fd < 0 {
        return 0;
    }
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        // SAFETY: valid read buffer.
        let n = unsafe { read(fd, chunk.as_mut_ptr() as *mut c_void, chunk.len()) };
        if n <= 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n as usize]);
    }
    // SAFETY: closes our descriptor.
    unsafe { close(fd) };
    if poly_ct::scaled_metrics(&bytes, 12.0).is_none() {
        return 0;
    }
    let family = poly_ct::copy_family_name(&bytes).unwrap_or_default();
    let postscript = poly_ct::copy_name(&bytes, NAME_POSTSCRIPT).unwrap_or_default();
    let full = poly_ct::copy_name(&bytes, NAME_FULL).unwrap_or_default();
    registry().push(FontEntry { family, postscript, full, bytes: Arc::new(bytes) });
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontManagerCopyAvailableFontFamilyNames() -> Ref {
    let mut refs: Vec<Ref> = registry().iter().map(|e| rust_to_cf_str(&e.family)).collect();
    // SAFETY: creates CFArray over freshly created CFStringRefs.
    let arr = unsafe {
        CFArrayCreate(core::ptr::null(), refs.as_ptr(), refs.len() as CFIndex, &raw const kCFTypeArrayCallBacks)
    };
    for r in refs.drain(..) {
        // SAFETY: releases temporary references retained by the array.
        unsafe { CFRelease(r) };
    }
    arr
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontDescriptorCreateWithAttributes(attributes: Ref) -> Ref {
    if attributes.is_null() {
        return core::ptr::null();
    }
    // SAFETY: verifies CFDictionary type ID and snapshots it.
    let copy = unsafe {
        if CFGetTypeID(attributes) != CFDictionaryGetTypeID() {
            return core::ptr::null();
        }
        CFDictionaryCreateCopy(core::ptr::null(), attributes)
    };
    let mut size = 0.0f64;
    let size_key = rust_to_cf_str("NSFontSizeAttribute");
    // SAFETY: queries optional font size from attribute dict.
    let size_val = unsafe {
        let v = CFDictionaryGetValue(copy, size_key);
        CFRelease(size_key);
        v
    };
    if !size_val.is_null() {
        // SAFETY: checks CFNumber type ID.
        unsafe {
            if CFGetTypeID(size_val) == CFNumberGetTypeID() {
                CFNumberGetValue(size_val, CF_NUMBER_FLOAT64, (&raw mut size) as *mut c_void);
            }
        }
    }
    Box::into_raw(Box::new(DescriptorObj {
        header: Header::new(&DESC_CLASS, TYPE_DESCRIPTOR),
        bytes: None,
        attrs: copy,
        size,
    })) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontDescriptorCopyAttribute(desc: Ref, attribute: Ref) -> Ref {
    let Some(d) = as_desc(desc) else {
        return core::ptr::null();
    };
    if attribute.is_null() {
        return core::ptr::null();
    }
    let key = cf_str_to_rust(attribute).unwrap_or_default();
    if let Some(bytes) = &d.bytes {
        return match key.as_str() {
            "NSFontFamilyAttribute" => {
                poly_ct::copy_family_name(bytes).map_or(core::ptr::null(), |s| rust_to_cf_str(&s))
            }
            "NSFontNameAttribute" => {
                poly_ct::copy_name(bytes, NAME_POSTSCRIPT).map_or(core::ptr::null(), |s| rust_to_cf_str(&s))
            }
            "NSFontVisibleNameAttribute" => {
                poly_ct::copy_name(bytes, NAME_FULL).map_or(core::ptr::null(), |s| rust_to_cf_str(&s))
            }
            _ => core::ptr::null(),
        };
    }
    if !d.attrs.is_null() {
        // SAFETY: valid attributes dictionary.
        return unsafe { CFDictionaryGetValue(d.attrs, attribute) };
    }
    core::ptr::null()
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontDescriptorCopyAttributes(desc: Ref) -> Ref {
    let Some(d) = as_desc(desc) else {
        return core::ptr::null();
    };
    if !d.attrs.is_null() {
        // SAFETY: returns copy of descriptor attributes.
        return unsafe { CFDictionaryCreateCopy(core::ptr::null(), d.attrs) };
    }
    // SAFETY: returns empty CFDictionary.
    unsafe {
        CFDictionaryCreate(
            core::ptr::null(),
            core::ptr::null(),
            core::ptr::null(),
            0,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    }
}

// ----- CTFont -----

#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetTypeID() -> CFTypeID {
    TYPE_FONT
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCreateWithFontDescriptor(desc: Ref, size: f64, matrix: *const AffineTransform) -> Ref {
    let Some(d) = as_desc(desc) else {
        return core::ptr::null();
    };
    let bytes = if let Some(b) = &d.bytes {
        b.clone()
    } else if !d.attrs.is_null() {
        let name_k = rust_to_cf_str("NSFontNameAttribute");
        let fam_k = rust_to_cf_str("NSFontFamilyAttribute");
        // SAFETY: looks up optional font/family name key.
        let n = unsafe {
            let v = CFDictionaryGetValue(d.attrs, name_k);
            let v = if v.is_null() { CFDictionaryGetValue(d.attrs, fam_k) } else { v };
            CFRelease(name_k);
            CFRelease(fam_k);
            v
        };
        let found = cf_str_to_rust(n).and_then(|name| find_font_by_name(&name));
        match found.or_else(|| registry().first().map(|e| e.bytes.clone())) {
            Some(b) => b,
            None => return core::ptr::null(),
        }
    } else {
        match registry().first().map(|e| e.bytes.clone()) {
            Some(b) => b,
            None => return core::ptr::null(),
        }
    };
    let pt = if size > 0.0 {
        size
    } else if d.size > 0.0 {
        d.size
    } else {
        12.0
    };
    // SAFETY: optional matrix pointer.
    let m = if matrix.is_null() { None } else { Some(unsafe { *matrix }) };
    make_font(bytes, pt, m)
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCreateWithName(name: Ref, size: f64, matrix: *const AffineTransform) -> Ref {
    let n = cf_str_to_rust(name).unwrap_or_default();
    let Some(bytes) = find_font_by_name(&n) else {
        return core::ptr::null();
    };
    // SAFETY: optional matrix pointer.
    let m = if matrix.is_null() { None } else { Some(unsafe { *matrix }) };
    make_font(bytes, size, m)
}

/// Default point size and PostScript face name for `CTFontUIFontType`
/// (`<CoreText/CTFont.h>`).
fn ui_font_defaults(ui_type: u32) -> (f64, &'static str) {
    match ui_type {
        0 => (12.0, "Helvetica"),           // kCTFontUIFontUser
        1 => (11.0, "Menlo-Regular"),       // kCTFontUIFontUserFixedPitch
        2 => (13.0, ".SFNS-Regular"),       // kCTFontUIFontSystem
        3 => (13.0, ".SFNS-Bold"),          // kCTFontUIFontEmphasizedSystem
        4 => (11.0, ".SFNS-Regular"),       // kCTFontUIFontSmallSystem
        5 => (11.0, ".SFNS-Bold"),          // kCTFontUIFontSmallEmphasizedSystem
        6 => (9.0, ".SFNS-Regular"),        // kCTFontUIFontMiniSystem
        7 => (9.0, ".SFNS-Bold"),           // kCTFontUIFontMiniEmphasizedSystem
        8 => (12.0, ".SFNS-Regular"),       // kCTFontUIFontViews
        9 => (13.0, ".SFNS-Regular"),       // kCTFontUIFontApplication
        10 => (10.0, ".SFNS-Regular"),      // kCTFontUIFontLabel
        11..=14 => (13.0, ".SFNS-Regular"), // MenuTitle/Item/Mark/CmdKey
        15 => (13.0, ".SFNS-Bold"),         // kCTFontUIFontWindowTitle
        16 => (13.0, ".SFNS-Regular"),      // kCTFontUIFontPushButton
        17 => (11.0, ".SFNS-Regular"),      // kCTFontUIFontUtilityWindowTitle
        18 => (13.0, ".SFNS-Bold"),         // kCTFontUIFontAlertHeader
        19 => (9.0, ".SFNS-Regular"),       // kCTFontUIFontSystemDetail
        20 => (9.0, ".SFNS-Bold"),          // kCTFontUIFontEmphasizedSystemDetail
        21 => (11.0, ".SFNS-Regular"),      // kCTFontUIFontToolbar
        22 => (10.0, ".SFNS-Regular"),      // kCTFontUIFontSmallToolbar
        23 => (13.0, ".SFNS-Regular"),      // kCTFontUIFontMessage
        24 => (11.0, ".SFNS-Regular"),      // kCTFontUIFontPalette
        25 => (11.0, ".SFNS-Regular"),      // kCTFontUIFontToolTip
        26 => (12.0, ".SFNS-Regular"),      // kCTFontUIFontControlContent
        _ => (13.0, ".SFNS-Regular"),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCreateUIFontForLanguage(ui_type: u32, size: f64, _language: Ref) -> Ref {
    let (default_pt, ps_name) = ui_font_defaults(ui_type);
    let pt = if size > 0.0 && size.is_finite() { size } else { default_pt };
    let Some(bytes) = find_font_by_name(ps_name).or_else(|| registry().first().map(|e| e.bytes.clone())) else {
        return core::ptr::null();
    };
    make_font(bytes, pt, None)
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCreateCopyWithAttributes(
    font: Ref,
    size: f64,
    matrix: *const AffineTransform,
    attrs: Ref,
) -> Ref {
    let Some(f) = as_font(font) else {
        return core::ptr::null();
    };
    let desc_opt = if attrs.is_null() { None } else { as_desc(attrs) };
    let pt = if size > 0.0 && size.is_finite() {
        size
    } else if let Some(d) = desc_opt
        && d.size > 0.0
        && d.size.is_finite()
    {
        d.size
    } else {
        f.size
    };
    let bytes = if let Some(d) = desc_opt {
        if let Some(b) = &d.bytes {
            b.clone()
        } else if !d.attrs.is_null() {
            let name_k = rust_to_cf_str("NSFontNameAttribute");
            let fam_k = rust_to_cf_str("NSFontFamilyAttribute");
            // SAFETY: queries optional font/family name key from descriptor dict.
            let n = unsafe {
                let v = CFDictionaryGetValue(d.attrs, name_k);
                let v = if v.is_null() { CFDictionaryGetValue(d.attrs, fam_k) } else { v };
                CFRelease(name_k);
                CFRelease(fam_k);
                v
            };
            cf_str_to_rust(n).and_then(|s| find_font_by_name(&s)).unwrap_or_else(|| f.bytes.clone())
        } else {
            f.bytes.clone()
        }
    } else {
        f.bytes.clone()
    };
    // SAFETY: optional matrix pointer.
    let m = if matrix.is_null() { Some(f.matrix) } else { Some(unsafe { *matrix }) };
    make_font(bytes, pt, m)
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCreateCopyWithSymbolicTraits(
    font: Ref,
    size: f64,
    matrix: *const AffineTransform,
    sym_trait_value: u32,
    sym_trait_mask: u32,
) -> Ref {
    let Some(f) = as_font(font) else {
        return core::ptr::null();
    };
    let pt = if size > 0.0 && size.is_finite() { size } else { f.size };
    let bytes = if (sym_trait_mask & poly_ct::TRAIT_MONOSPACE) != 0 && (sym_trait_value & poly_ct::TRAIT_MONOSPACE) != 0
    {
        find_font_by_name("Menlo-Regular").unwrap_or_else(|| f.bytes.clone())
    } else if (sym_trait_mask & poly_ct::TRAIT_BOLD) != 0 {
        let want_bold = (sym_trait_value & poly_ct::TRAIT_BOLD) != 0;
        let ps = if want_bold { ".SFNS-Bold" } else { ".SFNS-Regular" };
        find_font_by_name(ps).unwrap_or_else(|| f.bytes.clone())
    } else {
        f.bytes.clone()
    };
    // SAFETY: optional matrix pointer.
    let m = if matrix.is_null() { Some(f.matrix) } else { Some(unsafe { *matrix }) };
    make_font(bytes, pt, m)
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCreateForString(font: Ref, string: Ref, range: CFRange) -> Ref {
    let Some(f) = as_font(font) else {
        return core::ptr::null();
    };
    let units = cf_str_to_utf16(string);
    let start = range.location.max(0) as usize;
    let end = if range.length > 0 { (start + range.length as usize).min(units.len()) } else { units.len() };
    let slice = if start < end { &units[start..end] } else { &units };
    let mut gids = alloc::vec![0u16; slice.len()];
    if poly_ct::glyphs_for_utf16(&f.bytes, slice, &mut gids) {
        return make_font(f.bytes.clone(), f.size, Some(f.matrix));
    }
    let matched = {
        let reg = registry();
        reg.iter().find_map(|entry| {
            let mut test = alloc::vec![0u16; slice.len()];
            poly_ct::glyphs_for_utf16(&entry.bytes, slice, &mut test).then(|| entry.bytes.clone())
        })
    };
    if let Some(bytes) = matched {
        return make_font(bytes, f.size, Some(f.matrix));
    }
    make_font(f.bytes.clone(), f.size, Some(f.matrix))
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyFontDescriptor(font: Ref) -> Ref {
    let Some(f) = as_font(font) else {
        return core::ptr::null();
    };
    Box::into_raw(Box::new(DescriptorObj {
        header: Header::new(&DESC_CLASS, TYPE_DESCRIPTOR),
        bytes: Some(f.bytes.clone()),
        attrs: core::ptr::null(),
        size: f.size,
    })) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetSize(font: Ref) -> f64 {
    as_font(font).map_or(0.0, |f| f.size)
}

fn font_metrics(font: Ref) -> Option<poly_ct::ScaledMetrics> {
    let f = as_font(font)?;
    poly_ct::scaled_metrics(&f.bytes, f.size)
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetUnitsPerEm(font: Ref) -> u32 {
    font_metrics(font).map_or(0, |m| m.units_per_em)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetGlyphCount(font: Ref) -> CFIndex {
    font_metrics(font).map_or(0, |m| m.glyph_count as CFIndex)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetAscent(font: Ref) -> f64 {
    font_metrics(font).map_or(0.0, |m| m.ascent)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetDescent(font: Ref) -> f64 {
    font_metrics(font).map_or(0.0, |m| m.descent)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetLeading(font: Ref) -> f64 {
    font_metrics(font).map_or(0.0, |m| m.leading)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetCapHeight(font: Ref) -> f64 {
    font_metrics(font).map_or(0.0, |m| m.cap_height)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetXHeight(font: Ref) -> f64 {
    font_metrics(font).map_or(0.0, |m| m.x_height)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetBoundingBox(font: Ref) -> Rect {
    font_metrics(font).map_or(Rect::NULL, |m| m.bounding_box)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetSlantAngle(font: Ref) -> f64 {
    font_metrics(font).map_or(0.0, |m| m.slant_angle)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetUnderlinePosition(font: Ref) -> f64 {
    font_metrics(font).map_or(0.0, |m| m.underline_position)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetUnderlineThickness(font: Ref) -> f64 {
    font_metrics(font).map_or(0.0, |m| m.underline_thickness)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetSymbolicTraits(font: Ref) -> u32 {
    font_metrics(font).map_or(0, |m| m.symbolic_traits)
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyFamilyName(font: Ref) -> Ref {
    let Some(f) = as_font(font) else {
        return core::ptr::null();
    };
    let name = poly_ct::copy_family_name(&f.bytes).unwrap_or_else(|| String::from(".AppleSystemUIFont"));
    rust_to_cf_str(&name)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyPostScriptName(font: Ref) -> Ref {
    let Some(f) = as_font(font) else {
        return core::ptr::null();
    };
    let name = poly_ct::copy_name(&f.bytes, NAME_POSTSCRIPT).unwrap_or_else(|| String::from(".AppleSystemUIFont"));
    rust_to_cf_str(&name)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyFullName(font: Ref) -> Ref {
    let Some(f) = as_font(font) else {
        return core::ptr::null();
    };
    let name = poly_ct::copy_name(&f.bytes, NAME_FULL).unwrap_or_else(|| String::from(".AppleSystemUIFont"));
    rust_to_cf_str(&name)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyDisplayName(font: Ref) -> Ref {
    CTFontCopyFullName(font)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyName(font: Ref, key: Ref) -> Ref {
    let Some(f) = as_font(font) else {
        return core::ptr::null();
    };
    if key.is_null() {
        return core::ptr::null();
    }
    let k = cf_str_to_rust(key).unwrap_or_default();
    let id = match k.as_str() {
        "CTFontCopyrightNameKey" => NAME_COPYRIGHT,
        "CTFontFamilyNameKey" => return CTFontCopyFamilyName(font),
        "CTFontStyleNameKey" => NAME_STYLE,
        "CTFontUniqueNameKey" => NAME_UNIQUE,
        "CTFontFullNameKey" => NAME_FULL,
        "CTFontVersionNameKey" => NAME_VERSION,
        "CTFontPostScriptNameKey" => NAME_POSTSCRIPT,
        _ => return rust_to_cf_str(""),
    };
    let val = poly_ct::copy_name(&f.bytes, id).unwrap_or_default();
    rust_to_cf_str(&val)
}
#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyLocalizedName(font: Ref, key: Ref, actual_language: *mut Ref) -> Ref {
    if !actual_language.is_null() {
        // SAFETY: valid out pointer.
        unsafe { *actual_language = rust_to_cf_str("en") };
    }
    CTFontCopyName(font, key)
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyAvailableTables(font: Ref, _options: u32) -> Ref {
    let Some(f) = as_font(font) else {
        return core::ptr::null();
    };
    let entries = poly_ct::parse_table_directory(&f.bytes);
    let mut nums: Vec<Ref> = entries
        .iter()
        .map(|e| {
            let v = e.tag as i32;
            // SAFETY: boxes table tag as CFNumber.
            unsafe { CFNumberCreate(core::ptr::null(), CF_NUMBER_SINT32, (&raw const v) as *const c_void) }
        })
        .collect();
    // SAFETY: creates CFArray over CFNumber tags.
    let arr = unsafe {
        CFArrayCreate(core::ptr::null(), nums.as_ptr(), nums.len() as CFIndex, &raw const kCFTypeArrayCallBacks)
    };
    for n in nums.drain(..) {
        // SAFETY: releases temporary reference retained by array.
        unsafe { CFRelease(n) };
    }
    arr
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyTable(font: Ref, tag: u32, _options: u32) -> Ref {
    let Some(f) = as_font(font) else {
        return core::ptr::null();
    };
    let Some(bytes) = poly_ct::copy_table(&f.bytes, tag) else {
        return core::ptr::null();
    };
    // SAFETY: copies table bytes into new CFData.
    unsafe { CFDataCreate(core::ptr::null(), bytes.as_ptr(), bytes.len() as CFIndex) }
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetGlyphsForCharacters(
    font: Ref,
    characters: *const u16,
    glyphs: *mut u16,
    count: CFIndex,
) -> Boolean {
    let Some(f) = as_font(font) else {
        return 0;
    };
    if characters.is_null() || glyphs.is_null() || count <= 0 {
        return 0;
    }
    // SAFETY: valid font and caller-provided slices of `count` elements.
    unsafe {
        let chars = core::slice::from_raw_parts(characters, count as usize);
        let out = core::slice::from_raw_parts_mut(glyphs, count as usize);
        poly_ct::glyphs_for_utf16(&f.bytes, chars, out) as Boolean
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetAdvancesForGlyphs(
    font: Ref,
    _orientation: u32,
    glyphs: *const u16,
    advances: *mut Size,
    count: CFIndex,
) -> f64 {
    let Some(f) = as_font(font) else {
        return 0.0;
    };
    if glyphs.is_null() || count <= 0 {
        return 0.0;
    }
    // SAFETY: valid font and slices of `count` elements.
    unsafe {
        let gs = core::slice::from_raw_parts(glyphs, count as usize);
        let out =
            if advances.is_null() { None } else { Some(core::slice::from_raw_parts_mut(advances, count as usize)) };
        poly_ct::advances_for_glyphs(&f.bytes, f.size, gs, out)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontGetBoundingRectsForGlyphs(
    font: Ref,
    _orientation: u32,
    glyphs: *const u16,
    bounding_rects: *mut Rect,
    count: CFIndex,
) -> Rect {
    let Some(f) = as_font(font) else {
        return Rect::NULL;
    };
    if glyphs.is_null() || count <= 0 {
        return Rect::NULL;
    }
    // SAFETY: valid font and slices of `count` elements.
    unsafe {
        let gs = core::slice::from_raw_parts(glyphs, count as usize);
        let out = if bounding_rects.is_null() {
            None
        } else {
            Some(core::slice::from_raw_parts_mut(bounding_rects, count as usize))
        };
        poly_ct::bounding_rects_for_glyphs(&f.bytes, f.size, gs, out)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCreatePathForGlyph(font: Ref, glyph: u16, matrix: *const AffineTransform) -> Ref {
    let Some(f) = as_font(font) else {
        return core::ptr::null();
    };
    // SAFETY: optional matrix pointer.
    let m = if matrix.is_null() { None } else { Some(unsafe { *matrix }) };
    let Some(path) = poly_ct::path_for_glyph(&f.bytes, f.size, glyph, m) else {
        return core::ptr::null();
    };
    // SAFETY: constructs a CGPath through CoreGraphics.
    unsafe {
        let cg = CGPathCreateMutable();
        for elem in path.elements {
            match elem {
                PathElement::MoveTo(p) => CGPathMoveToPoint(cg, core::ptr::null(), p.x, p.y),
                PathElement::LineTo(p) => CGPathAddLineToPoint(cg, core::ptr::null(), p.x, p.y),
                PathElement::QuadCurveTo(c, p) => {
                    CGPathAddQuadCurveToPoint(cg, core::ptr::null(), c.x, c.y, p.x, p.y);
                }
                PathElement::CurveTo(c1, c2, p) => {
                    CGPathAddCurveToPoint(cg, core::ptr::null(), c1.x, c1.y, c2.x, c2.y, p.x, p.y);
                }
                PathElement::CloseSubpath => CGPathCloseSubpath(cg),
            }
        }
        cg as Ref
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontDrawGlyphs(font: Ref, glyphs: *const u16, positions: *const Point, count: usize, ctx: Ref) {
    if font.is_null() || glyphs.is_null() || positions.is_null() || ctx.is_null() || count == 0 {
        return;
    }
    // SAFETY: caller provides valid slices of length `count`.
    unsafe {
        for i in 0..count {
            let g = *glyphs.add(i);
            let pos = *positions.add(i);
            let m = AffineTransform::make_translation(pos.x, pos.y);
            let p = CTFontCreatePathForGlyph(font, g, &m);
            if !p.is_null() {
                CGContextBeginPath(ctx);
                CGContextAddPath(ctx, p);
                CGContextFillPath(ctx);
                CGPathRelease(p);
            }
        }
    }
}

// ----- CTLine & CTRun -----

#[unsafe(no_mangle)]
pub extern "C" fn CTLineGetTypeID() -> CFTypeID {
    TYPE_LINE
}
#[unsafe(no_mangle)]
pub extern "C" fn CTRunGetTypeID() -> CFTypeID {
    TYPE_RUN
}

static CF_ATTR_STR_TID_FN: AtomicUsize = AtomicUsize::new(0);
static CF_ATTR_STR_GET_STR_FN: AtomicUsize = AtomicUsize::new(0);
static CF_ATTR_STR_GET_ATTR_FN: AtomicUsize = AtomicUsize::new(0);

#[unsafe(no_mangle)]
pub extern "C" fn CTLineCreateWithAttributedString(string: Ref) -> Ref {
    let mut text_ref = string;
    let mut attr_font: Option<&'static FontObj> = None;
    if !string.is_null() {
        let tid_fn = resolve_sym(&CF_ATTR_STR_TID_FN, b"CFAttributedStringGetTypeID\0");
        let str_fn = resolve_sym(&CF_ATTR_STR_GET_STR_FN, b"CFAttributedStringGetString\0");
        let get_fn = resolve_sym(&CF_ATTR_STR_GET_ATTR_FN, b"CFAttributedStringGetAttribute\0");
        if tid_fn != 0 && str_fn != 0 {
            // SAFETY: checks `CFGetTypeID` before calling `CFAttributedString` accessors.
            unsafe {
                let get_tid: extern "C" fn() -> CFTypeID = core::mem::transmute(tid_fn);
                if CFGetTypeID(string) == get_tid() {
                    let get_str: extern "C" fn(Ref) -> Ref = core::mem::transmute(str_fn);
                    text_ref = get_str(string);
                    if get_fn != 0 && !text_ref.is_null() && CFStringGetLength(text_ref) > 0 {
                        let get_attr: extern "C" fn(Ref, CFIndex, Ref, *mut CFRange) -> Ref =
                            core::mem::transmute(get_fn);
                        let f_ref = get_attr(string, 0, kCTFontAttributeName.0 as Ref, core::ptr::null_mut());
                        if !f_ref.is_null() {
                            attr_font = as_font(f_ref);
                        }
                    }
                }
            }
        }
    }
    let units = cf_str_to_utf16(text_ref);
    let (bytes, pt) = match attr_font {
        Some(f) => (f.bytes.clone(), f.size),
        None => {
            let Some(b) = registry().first().map(|e| e.bytes.clone()) else {
                return Box::into_raw(Box::new(LineObj {
                    header: Header::new(&LINE_CLASS, TYPE_LINE),
                    runs: Vec::new(),
                    runs_array: unsafe {
                        CFArrayCreate(core::ptr::null(), core::ptr::null(), 0, &raw const kCFTypeArrayCallBacks)
                    },
                    width: 0.0,
                    trailing_whitespace: 0.0,
                    ascent: 0.0,
                    descent: 0.0,
                    leading: 0.0,
                })) as Ref;
            };
            (b, 12.0)
        }
    };
    let font = make_font(bytes.clone(), pt, None);
    let shaped = poly_ct::shape_run(&bytes, pt, &units, 0);
    let (width, tw, ascent, descent, leading) =
        (shaped.width, shaped.trailing_whitespace, shaped.ascent, shaped.descent, shaped.leading);
    let run = Box::into_raw(Box::new(RunObj {
        header: Header::new(&RUN_CLASS, TYPE_RUN),
        font,
        shaped,
        range: CFRange { location: 0, length: units.len() as CFIndex },
    })) as Ref;
    let runs = alloc::vec![run];
    // SAFETY: creates CFArray referencing the run.
    let runs_array = unsafe {
        CFArrayCreate(core::ptr::null(), runs.as_ptr(), runs.len() as CFIndex, &raw const kCFTypeArrayCallBacks)
    };
    Box::into_raw(Box::new(LineObj {
        header: Header::new(&LINE_CLASS, TYPE_LINE),
        runs,
        runs_array,
        width,
        trailing_whitespace: tw,
        ascent,
        descent,
        leading,
    })) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn CTLineGetGlyphRuns(line: Ref) -> Ref {
    if line.is_null() { core::ptr::null() } else { unsafe { (*(line as *const LineObj)).runs_array } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CTLineGetGlyphCount(line: Ref) -> CFIndex {
    if line.is_null() {
        return 0;
    }
    // SAFETY: valid CTLineRef.
    unsafe {
        (*(line as *const LineObj)).runs.iter().map(|&r| (*(r as *const RunObj)).shaped.glyphs.len() as CFIndex).sum()
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CTLineGetTypographicBounds(line: Ref, ascent: *mut f64, descent: *mut f64, leading: *mut f64) -> f64 {
    if line.is_null() {
        return 0.0;
    }
    // SAFETY: valid CTLineRef and optional out pointers.
    unsafe {
        let l = &*(line as *const LineObj);
        if !ascent.is_null() {
            *ascent = l.ascent;
        }
        if !descent.is_null() {
            *descent = l.descent;
        }
        if !leading.is_null() {
            *leading = l.leading;
        }
        l.width
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CTLineGetTrailingWhitespaceWidth(line: Ref) -> f64 {
    if line.is_null() { 0.0 } else { unsafe { (*(line as *const LineObj)).trailing_whitespace } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CTLineDraw(line: Ref, ctx: Ref) {
    if line.is_null() || ctx.is_null() {
        return;
    }
    // SAFETY: draws each run's glyphs into `ctx`.
    unsafe {
        let l = &*(line as *const LineObj);
        for &r in &l.runs {
            let run = &*(r as *const RunObj);
            CTFontDrawGlyphs(
                run.font,
                run.shaped.glyphs.as_ptr(),
                run.shaped.positions.as_ptr(),
                run.shaped.glyphs.len(),
                ctx,
            );
        }
    }
}

fn resolve_range(total: usize, range: CFRange) -> (usize, usize) {
    let start = range.location.max(0) as usize;
    let len = if range.length <= 0 {
        total.saturating_sub(start)
    } else {
        (range.length as usize).min(total.saturating_sub(start))
    };
    (start, len)
}

#[unsafe(no_mangle)]
pub extern "C" fn CTRunGetGlyphCount(run: Ref) -> CFIndex {
    if run.is_null() { 0 } else { unsafe { (*(run as *const RunObj)).shaped.glyphs.len() as CFIndex } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CTRunGetStringRange(run: Ref) -> CFRange {
    if run.is_null() { CFRange { location: 0, length: 0 } } else { unsafe { (*(run as *const RunObj)).range } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CTRunGetStatus(run: Ref) -> u32 {
    if run.is_null() { 0 } else { unsafe { (*(run as *const RunObj)).shaped.status } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CTRunGetTextMatrix(_run: Ref) -> AffineTransform {
    AffineTransform::IDENTITY
}
#[unsafe(no_mangle)]
pub extern "C" fn CTRunGetAttributes(run: Ref) -> Ref {
    if run.is_null() {
        return core::ptr::null();
    }
    // SAFETY: builds attributes dict with kCTFontAttributeName -> run.font.
    unsafe {
        let r = &*(run as *const RunObj);
        let keys = [(&raw const kCTFontAttributeName) as Ref];
        let vals = [r.font];
        CFDictionaryCreate(
            core::ptr::null(),
            keys.as_ptr(),
            vals.as_ptr(),
            1,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CTRunGetGlyphsPtr(run: Ref) -> *const u16 {
    if run.is_null() { core::ptr::null() } else { unsafe { (*(run as *const RunObj)).shaped.glyphs.as_ptr() } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CTRunGetPositionsPtr(run: Ref) -> *const Point {
    if run.is_null() { core::ptr::null() } else { unsafe { (*(run as *const RunObj)).shaped.positions.as_ptr() } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CTRunGetGlyphs(run: Ref, range: CFRange, buffer: *mut u16) {
    if run.is_null() || buffer.is_null() {
        return;
    }
    // SAFETY: caller provides buffer for requested range.
    unsafe {
        let s = &(*(run as *const RunObj)).shaped.glyphs;
        let (start, len) = resolve_range(s.len(), range);
        core::ptr::copy_nonoverlapping(s.as_ptr().add(start), buffer, len);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CTRunGetPositions(run: Ref, range: CFRange, buffer: *mut Point) {
    if run.is_null() || buffer.is_null() {
        return;
    }
    // SAFETY: caller provides buffer for requested range.
    unsafe {
        let s = &(*(run as *const RunObj)).shaped.positions;
        let (start, len) = resolve_range(s.len(), range);
        core::ptr::copy_nonoverlapping(s.as_ptr().add(start), buffer, len);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CTRunGetAdvances(run: Ref, range: CFRange, buffer: *mut Size) {
    if run.is_null() || buffer.is_null() {
        return;
    }
    // SAFETY: caller provides buffer for requested range.
    unsafe {
        let s = &(*(run as *const RunObj)).shaped.advances;
        let (start, len) = resolve_range(s.len(), range);
        core::ptr::copy_nonoverlapping(s.as_ptr().add(start), buffer, len);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CTRunGetStringIndices(run: Ref, range: CFRange, buffer: *mut CFIndex) {
    if run.is_null() || buffer.is_null() {
        return;
    }
    // SAFETY: caller provides buffer for requested range.
    unsafe {
        let s = &(*(run as *const RunObj)).shaped.string_indices;
        let (start, len) = resolve_range(s.len(), range);
        for i in 0..len {
            *buffer.add(i) = s[start + i] as CFIndex;
        }
    }
}

// ----- Additional CoreText APIs (collections, descriptors, font attributes) -----

#[repr(C)]
struct CollectionObj {
    header: Header,
    descriptors: Vec<Ref>,
}

fn descriptor_from_entry(entry: &FontEntry) -> Ref {
    Box::into_raw(Box::new(DescriptorObj {
        header: Header::new(&DESC_CLASS, TYPE_DESCRIPTOR),
        bytes: Some(entry.bytes.clone()),
        attrs: core::ptr::null(),
        size: 0.0,
    })) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCollectionCreateFromAvailableFonts(_options: Ref) -> Ref {
    let descriptors: Vec<Ref> = registry().iter().map(descriptor_from_entry).collect();
    Box::into_raw(Box::new(CollectionObj { header: Header::new(&COLLECTION_CLASS, TYPE_COLLECTION), descriptors }))
        as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCollectionCreateMatchingFontDescriptors(collection: Ref) -> Ref {
    if collection.is_null() {
        return core::ptr::null();
    }
    // SAFETY: valid `CollectionObj`.
    let c = unsafe { &*(collection as *const CollectionObj) };
    // SAFETY: creates CFArray referencing descriptors.
    unsafe {
        CFArrayCreate(
            core::ptr::null(),
            c.descriptors.as_ptr(),
            c.descriptors.len() as CFIndex,
            &raw const kCFTypeArrayCallBacks,
        )
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCollectionCreateMatchingFontDescriptorsForFamily(family: Ref, _options: Ref) -> Ref {
    let want = cf_str_to_rust(family).unwrap_or_default();
    let descs: Vec<Ref> = registry()
        .iter()
        .filter(|e| want.is_empty() || e.family.eq_ignore_ascii_case(&want))
        .map(descriptor_from_entry)
        .collect();
    // SAFETY: creates CFArray referencing matched descriptors.
    unsafe {
        CFArrayCreate(core::ptr::null(), descs.as_ptr(), descs.len() as CFIndex, &raw const kCFTypeArrayCallBacks)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontDescriptorCopyLocalizedAttribute(desc: Ref, attribute: Ref, language: *mut Ref) -> Ref {
    if !language.is_null() {
        // SAFETY: caller out pointer.
        unsafe { *language = rust_to_cf_str("en") };
    }
    CTFontDescriptorCopyAttribute(desc, attribute)
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontDescriptorCreateMatchingFontDescriptor(desc: Ref, _mandatory: Ref) -> Ref {
    let Some(d) = as_desc(desc) else {
        return core::ptr::null();
    };
    if let Some(bytes) = &d.bytes {
        return Box::into_raw(Box::new(DescriptorObj {
            header: Header::new(&DESC_CLASS, TYPE_DESCRIPTOR),
            bytes: Some(bytes.clone()),
            attrs: core::ptr::null(),
            size: d.size,
        })) as Ref;
    }
    let name_k = rust_to_cf_str("NSFontNameAttribute");
    let fam_k = rust_to_cf_str("NSFontFamilyAttribute");
    let name_s = if !d.attrs.is_null() {
        // SAFETY: queries optional font/family name.
        unsafe {
            let v = CFDictionaryGetValue(d.attrs, name_k);
            let f = if v.is_null() { CFDictionaryGetValue(d.attrs, fam_k) } else { v };
            CFRelease(name_k);
            CFRelease(fam_k);
            cf_str_to_rust(f)
        }
    } else {
        // SAFETY: release temporary keys.
        unsafe {
            CFRelease(name_k);
            CFRelease(fam_k);
        }
        None
    };
    let bytes = name_s.as_deref().and_then(find_font_by_name).or_else(|| registry().first().map(|e| e.bytes.clone()));
    let Some(bytes) = bytes else {
        return core::ptr::null();
    };
    Box::into_raw(Box::new(DescriptorObj {
        header: Header::new(&DESC_CLASS, TYPE_DESCRIPTOR),
        bytes: Some(bytes),
        attrs: core::ptr::null(),
        size: d.size,
    })) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontDescriptorCreateMatchingFontDescriptors(desc: Ref, mandatory: Ref) -> Ref {
    let m = CTFontDescriptorCreateMatchingFontDescriptor(desc, mandatory);
    let items = if m.is_null() { alloc::vec![] } else { alloc::vec![m] };
    // SAFETY: creates CFArray of matched descriptors.
    unsafe {
        CFArrayCreate(core::ptr::null(), items.as_ptr(), items.len() as CFIndex, &raw const kCFTypeArrayCallBacks)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontDescriptorIsSystemUIFont(_desc: Ref) -> Boolean {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyAttribute(font: Ref, attribute: Ref) -> Ref {
    if font.is_null() || attribute.is_null() {
        return core::ptr::null();
    }
    let key = cf_str_to_rust(attribute).unwrap_or_default();
    match key.as_str() {
        "NSFontTraitsAttribute" => CTFontCopyTraits(font),
        "NSCTFontVariationAxesAttribute" => CTFontCopyVariationAxes(font),
        "NSCTFontVariationAttribute" => CTFontCopyVariation(font),
        _ => {
            let desc = CTFontCopyFontDescriptor(font);
            let val = CTFontDescriptorCopyAttribute(desc, attribute);
            // SAFETY: release temporary descriptor.
            unsafe { CFRelease(desc) };
            val
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyCharacterSet(font: Ref) -> Ref {
    let Some(f) = as_font(font) else {
        return core::ptr::null();
    };
    // SAFETY: creates mutable CFCharacterSet and populates font's covered BMP ranges.
    unsafe {
        let mset = CFCharacterSetCreateMutable(core::ptr::null());
        if mset.is_null() {
            return core::ptr::null();
        }
        for (start, len) in poly_ct::covered_bmp_ranges(&f.bytes) {
            CFCharacterSetAddCharactersInRange(mset, CFRange { location: start as CFIndex, length: len as CFIndex });
        }
        let copy = CFCharacterSetCreateCopy(core::ptr::null(), mset as Ref);
        CFRelease(mset as Ref);
        copy
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyDefaultCascadeListForLanguages(_font: Ref, _languages: Ref) -> Ref {
    let descs: Vec<Ref> = registry().iter().map(descriptor_from_entry).collect();
    // SAFETY: creates CFArray of fallback font descriptors.
    unsafe {
        CFArrayCreate(core::ptr::null(), descs.as_ptr(), descs.len() as CFIndex, &raw const kCFTypeArrayCallBacks)
    }
}

static CG_FONT_CACHE_LOCK: AtomicBool = AtomicBool::new(false);
static CG_FONT_CACHE: Global<Vec<(usize, usize, usize)>> = Global::new(Vec::new());

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyGraphicsFont(font: Ref, attributes: *mut Ref) -> Ref {
    if !attributes.is_null() {
        // SAFETY: caller out pointer.
        unsafe { *attributes = core::ptr::null() };
    }
    let Some(f) = as_font(font) else {
        return core::ptr::null();
    };
    let key_ptr = f.bytes.as_ptr() as usize;
    let key_len = f.bytes.len();
    while CG_FONT_CACHE_LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: guarded by `CG_FONT_CACHE_LOCK`.
    let cached = unsafe {
        (*CG_FONT_CACHE.get()).iter().find(|&&(p, l, _)| p == key_ptr && l == key_len).map(|&(_, _, cg)| cg as Ref)
    };
    CG_FONT_CACHE_LOCK.store(false, Ordering::Release);
    if let Some(cg_font) = cached {
        // SAFETY: retains immortal cached CGFontRef for caller's owned reference.
        return unsafe { CFRetain(cg_font) };
    }
    // SAFETY: valid `FontObj`; creates CGFont via CoreGraphics data provider.
    let cg_font = unsafe {
        let data = CFDataCreate(core::ptr::null(), f.bytes.as_ptr(), f.bytes.len() as CFIndex);
        if data.is_null() {
            return core::ptr::null();
        }
        let provider = CGDataProviderCreateWithCFData(data);
        CFRelease(data);
        if provider.is_null() {
            return core::ptr::null();
        }
        let cg_font = CGFontCreateWithDataProvider(provider);
        CGDataProviderRelease(provider);
        cg_font
    };
    if !cg_font.is_null() {
        while CG_FONT_CACHE_LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            core::hint::spin_loop();
        }
        // SAFETY: guarded by `CG_FONT_CACHE_LOCK`; retains one cache ref so the cached CGFont stays alive.
        unsafe {
            let cache = CG_FONT_CACHE.get();
            if !cache.iter().any(|&(p, l, _)| p == key_ptr && l == key_len) {
                let _ = CFRetain(cg_font);
                cache.push((key_ptr, key_len, cg_font as usize));
            }
        }
        CG_FONT_CACHE_LOCK.store(false, Ordering::Release);
    }
    cg_font
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyTraits(font: Ref) -> Ref {
    let m = font_metrics(font);
    let sym = m.map_or(0i32, |m| m.symbolic_traits as i32);
    let slant = m.map_or(0.0f64, |m| m.slant_angle);
    let weight = if (sym as u32 & poly_ct::TRAIT_BOLD) != 0 { 0.4f64 } else { 0.0f64 };
    let width = 0.0f64;
    // SAFETY: creates CFDictionary with standard CoreText trait keys.
    unsafe {
        let sym_n = CFNumberCreate(core::ptr::null(), CF_NUMBER_SINT32, (&raw const sym).cast());
        let w_n = CFNumberCreate(core::ptr::null(), CF_NUMBER_FLOAT64, (&raw const weight).cast());
        let wd_n = CFNumberCreate(core::ptr::null(), CF_NUMBER_FLOAT64, (&raw const width).cast());
        let sl_n = CFNumberCreate(core::ptr::null(), CF_NUMBER_FLOAT64, (&raw const slant).cast());
        let keys = [
            kCTFontSymbolicTrait.0 as Ref,
            kCTFontWeightTrait.0 as Ref,
            kCTFontWidthTrait.0 as Ref,
            kCTFontSlantTrait.0 as Ref,
        ];
        let vals = [sym_n, w_n, wd_n, sl_n];
        let dict = CFDictionaryCreate(
            core::ptr::null(),
            keys.as_ptr(),
            vals.as_ptr(),
            4,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        );
        CFRelease(sym_n);
        CFRelease(w_n);
        CFRelease(wd_n);
        CFRelease(sl_n);
        dict
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyVariation(_font: Ref) -> Ref {
    core::ptr::null()
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyVariationAxes(font: Ref) -> Ref {
    let Some(f) = as_font(font) else {
        return core::ptr::null();
    };
    let axes = poly_ct::parse_variation_axes(&f.bytes);
    if axes.is_empty() {
        return core::ptr::null();
    }
    let mut dicts = Vec::with_capacity(axes.len());
    for ax in axes {
        let tag = ax.tag as i32;
        // SAFETY: constructs CFDictionary for one variation axis.
        unsafe {
            let id_n = CFNumberCreate(core::ptr::null(), CF_NUMBER_SINT32, (&raw const tag).cast());
            let min_n = CFNumberCreate(core::ptr::null(), CF_NUMBER_FLOAT64, (&raw const ax.min_value).cast());
            let def_n = CFNumberCreate(core::ptr::null(), CF_NUMBER_FLOAT64, (&raw const ax.default_value).cast());
            let max_n = CFNumberCreate(core::ptr::null(), CF_NUMBER_FLOAT64, (&raw const ax.max_value).cast());
            let keys = [
                kCTFontVariationAxisIdentifierKey.0 as Ref,
                kCTFontVariationAxisMinimumValueKey.0 as Ref,
                kCTFontVariationAxisDefaultValueKey.0 as Ref,
                kCTFontVariationAxisMaximumValueKey.0 as Ref,
            ];
            let vals = [id_n, min_n, def_n, max_n];
            let d = CFDictionaryCreate(
                core::ptr::null(),
                keys.as_ptr(),
                vals.as_ptr(),
                4,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            );
            CFRelease(id_n);
            CFRelease(min_n);
            CFRelease(def_n);
            CFRelease(max_n);
            dicts.push(d);
        }
    }
    // SAFETY: creates CFArray of axis dictionaries.
    let arr = unsafe {
        CFArrayCreate(core::ptr::null(), dicts.as_ptr(), dicts.len() as CFIndex, &raw const kCFTypeArrayCallBacks)
    };
    for d in dicts {
        // SAFETY: array retains each dictionary.
        unsafe { CFRelease(d) };
    }
    arr
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCopyVariationAxesInternal(font: Ref) -> Ref {
    CTFontCopyVariationAxes(font)
}

#[unsafe(no_mangle)]
pub extern "C" fn CTFontCreateForStringWithLanguage(current_font: Ref, string: Ref, range: CFRange, _lang: Ref) -> Ref {
    CTFontCreateForString(current_font, string, range)
}
