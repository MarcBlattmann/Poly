//! Poly's own `IOSurface.framework`: a thin Mach-O dylib over
//! [`poly_iosurface`], linked against Poly's `libSystem.B.dylib` and
//! `CoreFoundation.framework` (`cargo xtask iosurface`).
//!
//! v0 is single-process and single-threaded (like Poly's CoreFoundation v0):
//! surface memory is page-aligned (16 KiB) via `posix_memalign`, attachments
//! live in a `CFMutableDictionary` on the surface, and Mach port tokens map
//! live surfaces in the process table so `IOSurfaceCreateMachPort` /
//! `IOSurfaceLookupFromMachPort` round-trip cleanly. Cross-process surface
//! sharing awaits kernel shared-memory + `mach_msg` descriptor forwarding.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals, clippy::not_unsafe_ptr_arg_deref)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ffi::{c_char, c_void};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use poly_iosurface::{
    DirtyRect, IO_RETURN_BAD_ARGUMENT, IO_RETURN_SUCCESS, IdRegistry, LOCK_READ_ONLY, PAGE_SIZE, PlaneSpec,
    SurfaceLayout, SurfaceSpec, SurfaceState,
};

type Ref = *const c_void;
type Boolean = u8;
type CFIndex = isize;
type CFTypeID = usize;
type IOSurfaceID = u32;
type MachPort = u32;
type IOReturn = i32;

const CF_STRING_UTF8: u32 = 0x0800_0100;
const CF_NUMBER_SINT64: isize = 4;
const CF_TYPE_IOSURFACE: usize = 300;
const MACH_PORT_RIGHT_RECEIVE: u32 = 1;
const MACH_PORT_RIGHT_SEND: u32 = 0;
const MACH_MSG_TYPE_MAKE_SEND: u32 = 20;

#[repr(C)]
pub struct Class {
    objc: [usize; 10],
    type_id: usize,
}
// SAFETY: static class records are immutable.
unsafe impl Sync for Class {}

#[repr(C)]
pub struct ConstStr {
    isa: *const Class,
    flags: u32,
    pad: u32,
    ptr: *const u8,
    len: isize,
}
// SAFETY: static constant strings are immutable.
unsafe impl Sync for ConstStr {}

#[repr(C)]
pub struct Shared<T>(*const T);
// SAFETY: points to immutable static constant strings.
unsafe impl<T> Sync for Shared<T> {}

/// Matches CoreFoundation's `Header` layout so `CFGetTypeID`, `CFRetain`,
/// and `CFGetRetainCount` work directly on `IOSurfaceRef`.
#[repr(C)]
struct Header {
    isa: *const Class,
    info: u64,
    rc: AtomicU64,
    alloc: Ref,
}

static IOSURFACE_CLASS: Class = Class { objc: [0; 10], type_id: CF_TYPE_IOSURFACE };

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn posix_memalign(out: *mut *mut c_void, align: usize, n: usize) -> i32;
    fn memset(p: *mut c_void, c: i32, n: usize) -> *mut c_void;
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;

    static mach_task_self_: u32;
    fn mach_port_allocate(task: u32, right: u32, name: *mut u32) -> i32;
    fn mach_port_insert_right(task: u32, name: u32, poly: u32, poly_poly: u32) -> i32;
    fn mach_port_type(task: u32, name: u32, ptype: *mut u32) -> i32;

    static __CFConstantStringClassReference: Class;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;

    fn CFRetain(cf: Ref) -> Ref;
    fn CFRelease(cf: Ref);
    fn CFGetTypeID(cf: Ref) -> CFTypeID;
    fn CFStringGetTypeID() -> CFTypeID;
    fn CFNumberGetTypeID() -> CFTypeID;
    fn CFBooleanGetTypeID() -> CFTypeID;
    fn CFArrayGetTypeID() -> CFTypeID;
    fn CFDictionaryGetTypeID() -> CFTypeID;

    fn CFStringGetLength(s: Ref) -> CFIndex;
    fn CFStringGetMaximumSizeForEncoding(len: CFIndex, enc: u32) -> CFIndex;
    fn CFStringGetCString(s: Ref, buf: *mut c_char, size: CFIndex, enc: u32) -> Boolean;
    fn CFStringCreateWithBytes(alloc: Ref, bytes: *const u8, num_bytes: CFIndex, enc: u32, is_external: Boolean)
    -> Ref;
    fn CFNumberGetValue(num: Ref, the_type: isize, value_ptr: *mut c_void) -> Boolean;
    fn CFBooleanGetValue(b: Ref) -> Boolean;
    fn CFArrayGetCount(arr: Ref) -> CFIndex;
    fn CFArrayGetValueAtIndex(arr: Ref, idx: CFIndex) -> Ref;
    fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
    fn CFDictionaryCreateMutable(alloc: Ref, cap: CFIndex, kcb: *const c_void, vcb: *const c_void) -> Ref;
    fn CFDictionaryCreateCopy(alloc: Ref, dict: Ref) -> Ref;
    fn CFDictionarySetValue(dict: Ref, key: Ref, val: Ref);
    fn CFDictionaryRemoveValue(dict: Ref, key: Ref);
    fn CFDictionaryRemoveAllValues(dict: Ref);
}

struct Malloc;

// SAFETY: delegates to libSystem's malloc/posix_memalign/realloc/free.
unsafe impl GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: plain C call.
            unsafe { malloc(layout.size().max(1)) as *mut u8 }
        } else {
            let mut p = core::ptr::null_mut();
            // SAFETY: valid out pointer and non-zero size.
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
            // SAFETY: allocates a fresh block, copies, frees old.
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
    // SAFETY: valid stderr buffers.
    unsafe {
        write(2, b"IOSurface: ".as_ptr() as *const c_void, 11);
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

struct SpinLock<T> {
    locked: AtomicBool,
    val: UnsafeCell<T>,
}
// SAFETY: access to `val` is serialized by `locked`.
unsafe impl<T> Sync for SpinLock<T> {}
struct SpinGuard<'a, T>(&'a SpinLock<T>);
impl<T> core::ops::Deref for SpinGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: lock held.
        unsafe { &*self.0.val.get() }
    }
}
impl<T> core::ops::DerefMut for SpinGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: lock held exclusively.
        unsafe { &mut *self.0.val.get() }
    }
}
impl<T> Drop for SpinGuard<'_, T> {
    fn drop(&mut self) {
        self.0.locked.store(false, Ordering::Release);
    }
}
impl<T> SpinLock<T> {
    const fn new(v: T) -> Self {
        Self { locked: AtomicBool::new(false), val: UnsafeCell::new(v) }
    }
    fn lock(&self) -> SpinGuard<'_, T> {
        while self.locked.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            core::hint::spin_loop();
        }
        SpinGuard(self)
    }
}

/// Shared backing state referenced by one or more `IOSurfaceRef` handles.
struct Backing {
    id: IOSurfaceID,
    layout: SurfaceLayout,
    base: *mut u8,
    state: SurfaceState,
    dirty: Option<DirtyRect>,
    values: Ref,
    name: Ref,
    purgeable: u32,
}

#[repr(C)]
struct SurfaceObj {
    header: Header,
    backing: *mut Backing,
}

struct Tables {
    by_id: IdRegistry<*mut Backing>,
    by_port: BTreeMap<MachPort, IOSurfaceID>,
}

static TABLES: SpinLock<Tables> = SpinLock::new(Tables { by_id: IdRegistry::new(), by_port: BTreeMap::new() });

fn tables() -> SpinGuard<'static, Tables> {
    TABLES.lock()
}

fn new_surface_obj(backing: *mut Backing) -> Ref {
    let obj = Box::new(SurfaceObj {
        header: Header {
            isa: &IOSURFACE_CLASS,
            info: CF_TYPE_IOSURFACE as u64,
            rc: AtomicU64::new(1),
            alloc: core::ptr::null(),
        },
        backing,
    });
    Box::into_raw(obj) as Ref
}

/// Borrow the backing state of a non-null `IOSurfaceRef`.
unsafe fn backing<'a>(surface: Ref) -> &'a mut Backing {
    if surface.is_null() {
        crash("NULL IOSurfaceRef");
    }
    // SAFETY: caller passes a live `IOSurfaceRef` created by this framework.
    unsafe { &mut *(*(surface as *const SurfaceObj)).backing }
}

// ----- CoreFoundation helpers -----

fn cf_string_to_rust(cf: Ref) -> Option<String> {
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

fn rust_to_cf_string(s: &str) -> Ref {
    // SAFETY: valid UTF-8 byte slice.
    unsafe { CFStringCreateWithBytes(core::ptr::null(), s.as_ptr(), s.len() as CFIndex, CF_STRING_UTF8, 0) }
}

fn dict_get_i64(dict: Ref, key: &str) -> Option<i64> {
    let k = rust_to_cf_string(key);
    // SAFETY: queries caller's CFDictionary and releases temporary key.
    let val = unsafe {
        let v = CFDictionaryGetValue(dict, k);
        CFRelease(k);
        v
    };
    if val.is_null() {
        return None;
    }
    // SAFETY: checks CFNumber type before reading i64.
    unsafe {
        if CFGetTypeID(val) != CFNumberGetTypeID() {
            return None;
        }
        let mut out = 0i64;
        if CFNumberGetValue(val, CF_NUMBER_SINT64, (&raw mut out) as *mut c_void) != 0 { Some(out) } else { None }
    }
}

fn dict_get_usize(dict: Ref, key: &str) -> Option<Option<usize>> {
    let v = dict_get_i64(dict, key)?;
    if v < 0 { Some(None) } else { Some(Some(v as usize)) }
}

fn dict_get_bool(dict: Ref, key: &str) -> bool {
    let k = rust_to_cf_string(key);
    // SAFETY: queries caller's CFDictionary and releases temporary key.
    let val = unsafe {
        let v = CFDictionaryGetValue(dict, k);
        CFRelease(k);
        v
    };
    if val.is_null() {
        return false;
    }
    // SAFETY: checks CFBoolean type.
    unsafe { CFGetTypeID(val) == CFBooleanGetTypeID() && CFBooleanGetValue(val) != 0 }
}

fn dict_get_ref(dict: Ref, key: &str) -> Ref {
    let k = rust_to_cf_string(key);
    // SAFETY: queries caller's CFDictionary and releases temporary key.
    unsafe {
        let v = CFDictionaryGetValue(dict, k);
        CFRelease(k);
        v
    }
}

fn is_builtin_key(key: &str) -> bool {
    matches!(
        key,
        "IOSurfaceWidth"
            | "IOSurfaceHeight"
            | "IOSurfaceBytesPerElement"
            | "IOSurfaceBytesPerRow"
            | "IOSurfaceAllocSize"
            | "IOSurfacePixelFormat"
            | "IOSurfaceElementWidth"
            | "IOSurfaceElementHeight"
            | "IOSurfacePlaneInfo"
            | "IOSurfaceCacheMode"
            | "IOSurfaceIsGlobal"
    )
}

// ----- Constant keys -----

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

key_const!(K_ALLOC_SIZE, kIOSurfaceAllocSize, "IOSurfaceAllocSize");
key_const!(K_BYTES_PER_ELEMENT, kIOSurfaceBytesPerElement, "IOSurfaceBytesPerElement");
key_const!(K_BYTES_PER_ROW, kIOSurfaceBytesPerRow, "IOSurfaceBytesPerRow");
key_const!(K_CACHE_MODE, kIOSurfaceCacheMode, "IOSurfaceCacheMode");
key_const!(K_ELEMENT_HEIGHT, kIOSurfaceElementHeight, "IOSurfaceElementHeight");
key_const!(K_ELEMENT_WIDTH, kIOSurfaceElementWidth, "IOSurfaceElementWidth");
key_const!(K_HEIGHT, kIOSurfaceHeight, "IOSurfaceHeight");
key_const!(K_IS_GLOBAL, kIOSurfaceIsGlobal, "IOSurfaceIsGlobal");
key_const!(K_NAME, kIOSurfaceName, "IOSurfaceName");
key_const!(K_PIXEL_FORMAT, kIOSurfacePixelFormat, "IOSurfacePixelFormat");
key_const!(K_PLANE_BPE, kIOSurfacePlaneBytesPerElement, "IOSurfacePlaneBytesPerElement");
key_const!(K_PLANE_BPR, kIOSurfacePlaneBytesPerRow, "IOSurfacePlaneBytesPerRow");
key_const!(K_PLANE_EH, kIOSurfacePlaneElementHeight, "IOSurfacePlaneElementHeight");
key_const!(K_PLANE_EW, kIOSurfacePlaneElementWidth, "IOSurfacePlaneElementWidth");
key_const!(K_PLANE_H, kIOSurfacePlaneHeight, "IOSurfacePlaneHeight");
key_const!(K_PLANE_INFO, kIOSurfacePlaneInfo, "IOSurfacePlaneInfo");
key_const!(K_PLANE_OFFSET, kIOSurfacePlaneOffset, "IOSurfacePlaneOffset");
key_const!(K_PLANE_SIZE, kIOSurfacePlaneSize, "IOSurfacePlaneSize");
key_const!(K_PLANE_W, kIOSurfacePlaneWidth, "IOSurfacePlaneWidth");
key_const!(K_WIDTH, kIOSurfaceWidth, "IOSurfaceWidth");

// ----- Exported functions -----

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetTypeID() -> CFTypeID {
    CF_TYPE_IOSURFACE
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceAlignProperty(property: Ref, value: usize) -> usize {
    match cf_string_to_rust(property) {
        Some(k) => poly_iosurface::align_property(&k, value),
        None => value,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetPropertyAlignment(property: Ref) -> usize {
    match cf_string_to_rust(property) {
        Some(k) => poly_iosurface::property_alignment(&k),
        None => 1,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetPropertyMaximum(property: Ref) -> usize {
    match cf_string_to_rust(property) {
        Some(k) => poly_iosurface::property_maximum(&k),
        None => 0,
    }
}

fn opt_usize(dict: Ref, key: &str) -> Result<Option<usize>, ()> {
    match dict_get_usize(dict, key) {
        None => Ok(None),
        Some(Some(v)) => Ok(Some(v)),
        Some(None) => Err(()),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceCreate(properties: Ref) -> Ref {
    if properties.is_null() {
        return core::ptr::null();
    }
    // SAFETY: verifies CFDictionary type ID before reading keys.
    if unsafe { CFGetTypeID(properties) != CFDictionaryGetTypeID() } {
        return core::ptr::null();
    }
    let (Ok(width), Ok(height), Ok(bpe), Ok(bpr), Ok(alloc_size), Ok(elem_w), Ok(elem_h)) = (
        opt_usize(properties, "IOSurfaceWidth"),
        opt_usize(properties, "IOSurfaceHeight"),
        opt_usize(properties, "IOSurfaceBytesPerElement"),
        opt_usize(properties, "IOSurfaceBytesPerRow"),
        opt_usize(properties, "IOSurfaceAllocSize"),
        opt_usize(properties, "IOSurfaceElementWidth"),
        opt_usize(properties, "IOSurfaceElementHeight"),
    ) else {
        return core::ptr::null();
    };
    let pixel_format = dict_get_i64(properties, "IOSurfacePixelFormat").unwrap_or(0) as u32;
    let is_global = dict_get_bool(properties, "IOSurfaceIsGlobal");

    let planes_ref = dict_get_ref(properties, "IOSurfacePlaneInfo");
    let planes = if !planes_ref.is_null() {
        // SAFETY: checks CFArray type ID.
        if unsafe { CFGetTypeID(planes_ref) != CFArrayGetTypeID() } {
            return core::ptr::null();
        }
        // SAFETY: valid CFArray.
        let count = unsafe { CFArrayGetCount(planes_ref) };
        if count <= 0 {
            return core::ptr::null();
        }
        let mut list = Vec::with_capacity(count as usize);
        for i in 0..count {
            // SAFETY: index in bounds.
            let item = unsafe { CFArrayGetValueAtIndex(planes_ref, i) };
            // SAFETY: checks CFDictionary type ID.
            if item.is_null() || unsafe { CFGetTypeID(item) != CFDictionaryGetTypeID() } {
                return core::ptr::null();
            }
            let (Ok(Some(pw)), Ok(Some(ph)), Ok(Some(pbpe)), Ok(pew), Ok(peh), Ok(pbpr), Ok(poff), Ok(psize)) = (
                opt_usize(item, "IOSurfacePlaneWidth"),
                opt_usize(item, "IOSurfacePlaneHeight"),
                opt_usize(item, "IOSurfacePlaneBytesPerElement"),
                opt_usize(item, "IOSurfacePlaneElementWidth"),
                opt_usize(item, "IOSurfacePlaneElementHeight"),
                opt_usize(item, "IOSurfacePlaneBytesPerRow"),
                opt_usize(item, "IOSurfacePlaneOffset"),
                opt_usize(item, "IOSurfacePlaneSize"),
            ) else {
                return core::ptr::null();
            };
            list.push(PlaneSpec {
                width: pw,
                height: ph,
                bytes_per_element: pbpe,
                element_width: pew,
                element_height: peh,
                bytes_per_row: pbpr,
                offset: poff,
                size: psize,
            });
        }
        Some(list)
    } else {
        None
    };

    let spec = SurfaceSpec {
        width,
        height,
        bytes_per_element: bpe,
        bytes_per_row: bpr,
        alloc_size,
        element_width: elem_w,
        element_height: elem_h,
        pixel_format,
        is_global,
        planes,
    };
    let Some(layout) = SurfaceLayout::from_spec(&spec) else {
        return core::ptr::null();
    };

    let mut raw: *mut c_void = core::ptr::null_mut();
    // SAFETY: allocates zero-filled page-aligned buffer for the surface.
    let rc = unsafe { posix_memalign(&mut raw, PAGE_SIZE, layout.alloc_size) };
    if rc != 0 || raw.is_null() {
        return core::ptr::null();
    }
    // SAFETY: `raw` holds `layout.alloc_size` writable bytes.
    unsafe { memset(raw, 0, layout.alloc_size) };

    // SAFETY: creates an empty CFMutableDictionary with type callbacks.
    let values = unsafe {
        CFDictionaryCreateMutable(
            core::ptr::null(),
            0,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    };
    let name_ref = dict_get_ref(properties, "IOSurfaceName");
    let name = if !name_ref.is_null() {
        // SAFETY: retains caller's kIOSurfaceName value.
        unsafe { CFRetain(name_ref) }
    } else {
        core::ptr::null()
    };

    let backing = Box::into_raw(Box::new(Backing {
        id: 0,
        layout,
        base: raw as *mut u8,
        state: SurfaceState::new(),
        dirty: None,
        values,
        name,
        purgeable: 0,
    }));
    let id = tables().by_id.insert(backing);
    // SAFETY: freshly created backing pointer.
    unsafe { (*backing).id = id };
    new_surface_obj(backing)
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetID(surface: Ref) -> IOSurfaceID {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).id }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceLookup(id: IOSurfaceID) -> Ref {
    let ptr = tables().by_id.get(id).copied();
    match ptr {
        Some(ptr) => new_surface_obj(ptr),
        None => core::ptr::null(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetWidth(surface: Ref) -> usize {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.width }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetHeight(surface: Ref) -> usize {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.height }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetBytesPerElement(surface: Ref) -> usize {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.bytes_per_element }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetBytesPerRow(surface: Ref) -> usize {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.bytes_per_row }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetElementWidth(surface: Ref) -> usize {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.element_width }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetElementHeight(surface: Ref) -> usize {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.element_height }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetAllocSize(surface: Ref) -> usize {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.alloc_size }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetPixelFormat(surface: Ref) -> u32 {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.pixel_format }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetBaseAddress(surface: Ref) -> *mut c_void {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).base as *mut c_void }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetPlaneCount(surface: Ref) -> usize {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.plane_count() }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetWidthOfPlane(surface: Ref, plane: usize) -> usize {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.width_of_plane(plane) }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetHeightOfPlane(surface: Ref, plane: usize) -> usize {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.height_of_plane(plane) }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetBytesPerElementOfPlane(surface: Ref, plane: usize) -> usize {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.bytes_per_element_of_plane(plane) }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetBytesPerRowOfPlane(surface: Ref, plane: usize) -> usize {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.bytes_per_row_of_plane(plane) }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetElementWidthOfPlane(surface: Ref, plane: usize) -> usize {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.element_width_of_plane(plane) }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetElementHeightOfPlane(surface: Ref, plane: usize) -> usize {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).layout.element_height_of_plane(plane) }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetBaseAddressOfPlane(surface: Ref, plane: usize) -> *mut c_void {
    // SAFETY: valid surface ref; offset is validated within `alloc_size`.
    unsafe {
        let b = backing(surface);
        match b.layout.offset_of_plane(plane) {
            Some(off) if off <= b.layout.alloc_size => b.base.add(off) as *mut c_void,
            _ => core::ptr::null_mut(),
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceLock(surface: Ref, options: u32, seed: *mut u32) -> IOReturn {
    // SAFETY: valid surface ref; optional `seed` out pointer.
    unsafe {
        let b = backing(surface);
        let (rc, s) = b.state.lock(options);
        if !seed.is_null() {
            *seed = s;
        }
        rc
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceUnlock(surface: Ref, options: u32, seed: *mut u32) -> IOReturn {
    // SAFETY: valid surface ref; optional `seed` out pointer.
    unsafe {
        let b = backing(surface);
        let (rc, s) = b.state.unlock(options);
        if rc == IO_RETURN_SUCCESS && options & LOCK_READ_ONLY == 0 {
            let full = DirtyRect::new(0, 0, b.layout.width, b.layout.height);
            b.dirty = Some(match b.dirty {
                Some(prev) => prev.union(full),
                None => full,
            });
        }
        if !seed.is_null() {
            *seed = s;
        }
        rc
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetSeed(surface: Ref) -> u32 {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).state.seed }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceIncrementUseCount(surface: Ref) {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).state.increment_use_count() };
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceDecrementUseCount(surface: Ref) {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).state.decrement_use_count() };
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceGetUseCount(surface: Ref) -> i32 {
    // SAFETY: valid surface ref.
    unsafe { backing(surface).state.use_count as i32 }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceIsInUse(surface: Ref) -> Boolean {
    // SAFETY: valid surface ref.
    let b = unsafe { backing(surface) };
    // Reap port entries that were deallocated via mach_port_deallocate.
    let dead: Vec<MachPort> = tables()
        .by_port
        .iter()
        .filter_map(|(&port, &sid)| {
            if sid != b.id {
                return None;
            }
            let mut ptype = 0u32;
            // SAFETY: checks whether the Mach send right is still valid.
            let kr = unsafe { mach_port_type(mach_task_self_, port, &mut ptype) };
            (kr != 0 || ptype == 0).then_some(port)
        })
        .collect();
    for port in dead {
        tables().by_port.remove(&port);
        b.state.remove_port_ref();
    }
    b.state.is_in_use() as Boolean
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceCreateMachPort(surface: Ref) -> MachPort {
    // SAFETY: valid surface ref.
    let b = unsafe { backing(surface) };
    let mut name: MachPort = 0;
    // SAFETY: allocates a receive right and adds a send right in this task.
    let kr = unsafe { mach_port_allocate(mach_task_self_, MACH_PORT_RIGHT_RECEIVE, &mut name) };
    if kr != 0 || name == 0 {
        return 0;
    }
    // SAFETY: valid port name just allocated.
    let _ = unsafe { mach_port_insert_right(mach_task_self_, name, name, MACH_MSG_TYPE_MAKE_SEND) };
    let _ = MACH_PORT_RIGHT_SEND;
    tables().by_port.insert(name, b.id);
    b.state.add_port_ref();
    name
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceLookupFromMachPort(port: MachPort) -> Ref {
    if port == 0 || port == u32::MAX {
        return core::ptr::null();
    }
    let Some(id) = tables().by_port.get(&port).copied() else {
        return core::ptr::null();
    };
    IOSurfaceLookup(id)
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceSetValue(surface: Ref, key: Ref, value: Ref) {
    if key.is_null() || value.is_null() {
        return;
    }
    // SAFETY: valid surface ref and CF dictionary.
    unsafe { CFDictionarySetValue(backing(surface).values, key, value) };
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceCopyValue(surface: Ref, key: Ref) -> Ref {
    let Some(k) = cf_string_to_rust(key) else {
        return core::ptr::null();
    };
    if k.is_empty() {
        return core::ptr::null();
    }
    // SAFETY: valid surface ref.
    let b = unsafe { backing(surface) };
    // SAFETY: queries attachments dictionary.
    let val = unsafe { CFDictionaryGetValue(b.values, key) };
    if !val.is_null() {
        // SAFETY: returns caller-owned retained reference.
        return unsafe { CFRetain(val) };
    }
    if k == "IOSurfaceName" && !b.name.is_null() {
        // SAFETY: returns caller-owned retained reference.
        return unsafe { CFRetain(b.name) };
    }
    if is_builtin_key(&k) {
        return core::ptr::null();
    }
    core::ptr::null()
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceRemoveValue(surface: Ref, key: Ref) {
    if key.is_null() {
        return;
    }
    // SAFETY: removes attachment (creation name stays in `b.name`).
    unsafe { CFDictionaryRemoveValue(backing(surface).values, key) };
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceRemoveAllValues(surface: Ref) {
    // SAFETY: clears attachments dictionary.
    unsafe { CFDictionaryRemoveAllValues(backing(surface).values) };
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceCopyAllValues(surface: Ref) -> Ref {
    // SAFETY: returns a snapshot copy of the attachments dictionary.
    unsafe { CFDictionaryCreateCopy(core::ptr::null(), backing(surface).values) }
}

#[unsafe(no_mangle)]
pub extern "C" fn IOSurfaceSetPurgeable(surface: Ref, new_state: u32, old_state: *mut u32) -> IOReturn {
    // SAFETY: valid surface ref; optional `old_state` pointer.
    unsafe {
        let b = backing(surface);
        if !old_state.is_null() {
            *old_state = b.purgeable;
        }
        if new_state <= 3 {
            b.purgeable = new_state;
            0
        } else {
            IO_RETURN_BAD_ARGUMENT
        }
    }
}
