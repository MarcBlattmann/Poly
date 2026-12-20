//! Poly's own `UniformTypeIdentifiers.framework`: thin Mach-O dylib shim over
//! `poly_mac_syslibs::uttype`, exporting all 11 Chrome-for-macOS x64 imports.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals)]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ffi::{c_char, c_void};
use core::ptr;
use poly_mac_syslibs::uttype::*;

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn calloc(n: usize, size: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
    static __CFConstantStringClassReference: u8;
    fn CFStringCreateWithBytes(
        alloc: *const c_void,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external: u8,
    ) -> *const c_void;
    fn CFStringGetCString(s: *const c_void, buf: *mut c_char, cap: isize, encoding: u32) -> u8;
    fn CFStringGetLength(s: *const c_void) -> isize;
    #[link_name = "OBJC_CLASS_$_NSObject"]
    static OBJC_CLASS_NSOBJECT: ClassObj;
    #[link_name = "OBJC_METACLASS_$_NSObject"]
    static OBJC_METACLASS_NSOBJECT: ClassObj;
    #[link_name = "_objc_empty_cache"]
    static OBJC_EMPTY_CACHE: u64;
}

struct Malloc;

// SAFETY: delegates to libSystem's 16-byte-aligned C allocator.
unsafe impl GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > 16 {
            return ptr::null_mut();
        }
        // SAFETY: plain C allocation.
        unsafe { malloc(layout.size().max(1)).cast() }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        // SAFETY: `ptr` came from malloc/realloc.
        unsafe { free(ptr.cast()) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if layout.align() > 16 {
            return ptr::null_mut();
        }
        // SAFETY: `ptr` came from malloc/realloc.
        unsafe { realloc(ptr.cast(), new_size.max(1)).cast() }
    }
}

#[global_allocator]
static ALLOC: Malloc = Malloc;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    let msg = b"UniformTypeIdentifiers[poly]: internal error\n";
    // SAFETY: static buffer write to stderr followed by abort.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

#[repr(transparent)]
pub struct Shared<T>(pub T);
// SAFETY: read-only static metadata.
unsafe impl<T> Sync for Shared<T> {}

struct Global<T>(UnsafeCell<T>);
// SAFETY: single-threaded v0 runtime.
unsafe impl<T> Sync for Global<T> {}
impl<T> Global<T> {
    const fn new(v: T) -> Self {
        Self(UnsafeCell::new(v))
    }
    #[allow(clippy::mut_from_ref)]
    fn get(&self) -> &mut T {
        // SAFETY: single-threaded v0 runtime.
        unsafe { &mut *self.0.get() }
    }
}

#[repr(C)]
pub struct CFConstStr {
    isa: *const u8,
    info: u64,
    data: *const u8,
    len: usize,
}
// SAFETY: immutable CFConstantString record.
unsafe impl Sync for CFConstStr {}

macro_rules! ut_str {
    ($sym:ident, $data:ident, $val:expr) => {
        static $data: CFConstStr = CFConstStr {
            isa: &raw const __CFConstantStringClassReference,
            info: 0x07C8,
            data: $val.as_ptr(),
            len: $val.len(),
        };
        #[unsafe(no_mangle)]
        pub static $sym: Shared<*const CFConstStr> = Shared(&raw const $data);
    };
}

ut_str!(UTTagClassFilenameExtension, D_TC_EXT, UT_TAG_CLASS_FILENAME_EXTENSION);
ut_str!(UTTagClassMIMEType, D_TC_MIME, UT_TAG_CLASS_MIME_TYPE);

#[repr(C)]
pub struct ClassObj {
    isa: *const ClassObj,
    superclass: *const ClassObj,
    cache: *const u64,
    vtable: usize,
    data: *const Ro,
}

#[repr(C)]
pub struct Ro {
    flags: u32,
    instance_start: u32,
    instance_size: u32,
    reserved: u32,
    ivar_layout: usize,
    name: *const u8,
    methods: *const u8,
    protocols: usize,
    ivars: usize,
    weak_ivar_layout: usize,
    properties: usize,
}

#[repr(C)]
struct Entry {
    name: *const u8,
    types: *const u8,
    imp: *const (),
}

#[repr(C)]
struct List<const N: usize> {
    entsize: u32,
    count: u32,
    entries: [Entry; N],
}

/// Static singleton `UTType` instances exported as `UTType*` pointers.
#[repr(C)]
pub struct UTTypeConst {
    isa: *const ClassObj,
    id: &'static str,
}
// SAFETY: immutable static constant object.
unsafe impl Sync for UTTypeConst {}

macro_rules! ut_const {
    ($sym:ident, $inst:ident, $id:expr) => {
        static $inst: UTTypeConst = UTTypeConst { isa: &raw const UTTYPE_CLASS.0, id: $id };
        #[unsafe(no_mangle)]
        pub static $sym: Shared<*const UTTypeConst> = Shared(&raw const $inst);
    };
}

ut_const!(UTTypeContent, I_CONTENT, UT_TYPE_CONTENT);
ut_const!(UTTypeHTML, I_HTML, UT_TYPE_HTML);
ut_const!(UTTypeImage, I_IMAGE, UT_TYPE_IMAGE);
ut_const!(UTTypeInternetLocation, I_ILOC, UT_TYPE_INTERNET_LOCATION);
ut_const!(UTTypeInternetShortcut, I_ISHORT, UT_TYPE_INTERNET_SHORTCUT);
ut_const!(UTTypePNG, I_PNG, UT_TYPE_PNG);
ut_const!(UTTypeSVG, I_SVG, UT_TYPE_SVG);
ut_const!(UTTypeUTF8PlainText, I_UTF8, UT_TYPE_UTF8_PLAIN_TEXT);

static TYPES: Global<BTreeMap<u64, String>> = Global::new(BTreeMap::new());

fn cfstr(s: &str) -> *const c_void {
    // SAFETY: `s` is valid UTF-8 for the duration of the copy.
    unsafe { CFStringCreateWithBytes(ptr::null(), s.as_ptr(), s.len() as isize, K_CF_STRING_ENCODING_UTF8, 0) }
}

fn from_cfstr(cf: *const c_void) -> Option<String> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: caller passed a valid non-null CFStringRef.
    let len = unsafe { CFStringGetLength(cf) };
    if len <= 0 {
        return Some(String::new());
    }
    let cap = (len as usize).saturating_mul(4).saturating_add(1).min(4096);
    let mut buf = vec![0u8; cap];
    // SAFETY: `buf` is writable for `cap` bytes.
    if unsafe { CFStringGetCString(cf, buf.as_mut_ptr().cast(), cap as isize, K_CF_STRING_ENCODING_UTF8) } == 0 {
        return None;
    }
    let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    core::str::from_utf8(&buf[..nul]).ok().map(String::from)
}

fn id_of(obj: u64) -> Option<String> {
    if obj == 0 {
        return None;
    }
    if let Some(s) = TYPES.get().get(&obj) {
        return Some(s.clone());
    }
    // Check if `obj` points to one of the static singletons.
    let consts = [
        &raw const I_CONTENT,
        &raw const I_HTML,
        &raw const I_IMAGE,
        &raw const I_ILOC,
        &raw const I_ISHORT,
        &raw const I_PNG,
        &raw const I_SVG,
        &raw const I_UTF8,
    ];
    for p in consts {
        if obj == p as u64 {
            // SAFETY: `p` is a static immutable `UTTypeConst`.
            return Some(String::from(unsafe { (*p).id }));
        }
    }
    None
}

fn alloc_type(id: &str) -> u64 {
    // SAFETY: allocates an 8-byte ObjC instance header pointing to `UTTYPE_CLASS`.
    unsafe {
        let p = calloc(1, 8).cast::<*const ClassObj>();
        if p.is_null() {
            return 0;
        }
        *p = &raw const UTTYPE_CLASS.0;
        let addr = p as u64;
        TYPES.get().insert(addr, normalize_identifier(id));
        addr
    }
}

extern "C" fn ut_with_id(_cls: u64, _cmd: u64, id: *const c_void) -> u64 {
    from_cfstr(id).map_or(0, |s| alloc_type(&s))
}
extern "C" fn ut_with_ext(_cls: u64, _cmd: u64, ext: *const c_void) -> u64 {
    let Some(s) = from_cfstr(ext) else { return 0 };
    lookup_by_extension(&s).map_or(0, |r| alloc_type(r.identifier))
}
extern "C" fn ut_with_mime(_cls: u64, _cmd: u64, mime: *const c_void) -> u64 {
    let Some(s) = from_cfstr(mime) else { return 0 };
    lookup_by_mime(&s).map_or(0, |r| alloc_type(r.identifier))
}
extern "C" fn ut_identifier(this: u64, _cmd: u64) -> *const c_void {
    id_of(this).map_or(ptr::null(), |s| cfstr(&s))
}
extern "C" fn ut_pref_ext(this: u64, _cmd: u64) -> *const c_void {
    let Some(id) = id_of(this) else { return ptr::null() };
    lookup_by_identifier(&id).and_then(|r| r.preferred_extension).map_or(ptr::null(), cfstr)
}
extern "C" fn ut_pref_mime(this: u64, _cmd: u64) -> *const c_void {
    let Some(id) = id_of(this) else { return ptr::null() };
    lookup_by_identifier(&id).and_then(|r| r.preferred_mime).map_or(ptr::null(), cfstr)
}
extern "C" fn ut_conforms(this: u64, _cmd: u64, other: u64) -> i8 {
    let (Some(a), Some(b)) = (id_of(this), id_of(other)) else { return 0 };
    i8::from(conforms_to(&a, &b))
}

macro_rules! m {
    ($name:literal, $types:literal, $f:expr) => {
        Entry { name: concat!($name, "\0").as_ptr(), types: concat!($types, "\0").as_ptr(), imp: $f as *const () }
    };
}

static UTTYPE_CLS_M: Shared<List<3>> = Shared(List {
    entsize: 24,
    count: 3,
    entries: [
        m!("typeWithIdentifier:", "@24@0:8@16", ut_with_id),
        m!("typeWithFilenameExtension:", "@24@0:8@16", ut_with_ext),
        m!("typeWithMIMEType:", "@24@0:8@16", ut_with_mime),
    ],
});
static UTTYPE_INST_M: Shared<List<4>> = Shared(List {
    entsize: 24,
    count: 4,
    entries: [
        m!("identifier", "@16@0:8", ut_identifier),
        m!("preferredFilenameExtension", "@16@0:8", ut_pref_ext),
        m!("preferredMIMEType", "@16@0:8", ut_pref_mime),
        m!("conformsToType:", "c24@0:8@16", ut_conforms),
    ],
});

static UTTYPE_RO: Shared<Ro> = Shared(Ro {
    flags: 0,
    instance_start: 8,
    instance_size: 8,
    reserved: 0,
    ivar_layout: 0,
    name: b"UTType\0".as_ptr(),
    methods: &raw const UTTYPE_INST_M.0 as *const u8,
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});
static UTTYPE_META_RO: Shared<Ro> = Shared(Ro {
    flags: 1,
    instance_start: 40,
    instance_size: 40,
    reserved: 0,
    ivar_layout: 0,
    name: b"UTType\0".as_ptr(),
    methods: &raw const UTTYPE_CLS_M.0 as *const u8,
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});
#[unsafe(export_name = "OBJC_METACLASS_$_UTType")]
pub static UTTYPE_META: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const OBJC_METACLASS_NSOBJECT,
    superclass: &raw const OBJC_METACLASS_NSOBJECT,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const UTTYPE_META_RO.0,
});
#[unsafe(export_name = "OBJC_CLASS_$_UTType")]
pub static UTTYPE_CLASS: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const UTTYPE_META.0,
    superclass: &raw const OBJC_CLASS_NSOBJECT,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const UTTYPE_RO.0,
});

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static CLASS_LIST: Shared<[*const ClassObj; 1]> = Shared([&raw const UTTYPE_CLASS.0]);
