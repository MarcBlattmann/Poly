//! Poly's own `CoreGraphics.framework`: a thin Mach-O dylib over [`poly_cg`],
//! linked against Poly's `libSystem.B.dylib` and `CoreFoundation.framework`
//! (`cargo xtask coregraphics`).

#![no_std]
#![allow(non_snake_case, non_upper_case_globals, clippy::not_unsafe_ptr_arg_deref)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::{c_char, c_void};
use core::sync::atomic::{AtomicU64, Ordering};
use poly_cg::color::convert_components;
use poly_cg::{
    ALPHA_ONLY, AffineTransform, BlendMode, ColorSpaceKind, ContextState, Gradient, Image, InterpolationQuality,
    LineCap, LineJoin, Path, PathElement, PixelFormat, Point, Rect, Size,
};

type Ref = *const c_void;
type Boolean = u8;
type CFIndex = isize;
type CFTypeID = usize;

const CF_STRING_UTF8: u32 = 0x0800_0100;
const IMMORTAL: u64 = 1 << 16;

// Distinct stable CFTypeIDs for CoreGraphics objects.
const TYPE_COLOR_SPACE: usize = 310;
const TYPE_COLOR: usize = 311;
const TYPE_DATA_PROVIDER: usize = 312;
const TYPE_IMAGE: usize = 313;
const TYPE_PATH: usize = 314;
const TYPE_GRADIENT: usize = 315;
const TYPE_CONTEXT: usize = 316;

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
// SAFETY: points to immutable static data.
unsafe impl<T> Sync for Shared<T> {}

#[repr(C)]
struct Header {
    isa: *const Class,
    info: u64,
    rc: AtomicU64,
    alloc: Ref,
}
// SAFETY: immortal statics never mutate after initialization.
unsafe impl Sync for Header {}

impl Header {
    const fn new(class: &'static Class, type_id: usize) -> Self {
        Self { isa: class, info: type_id as u64, rc: AtomicU64::new(1), alloc: core::ptr::null() }
    }
    const fn immortal(class: &'static Class, type_id: usize) -> Self {
        Self { isa: class, info: type_id as u64 | IMMORTAL, rc: AtomicU64::new(1), alloc: core::ptr::null() }
    }
}

static CS_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_COLOR_SPACE };
static COLOR_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_COLOR };
static DP_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_DATA_PROVIDER };
static IMG_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_IMAGE };
static PATH_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_PATH };
static GRAD_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_GRADIENT };
static CTX_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_CONTEXT };

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn posix_memalign(out: *mut *mut c_void, align: usize, n: usize) -> i32;
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;

    static __CFConstantStringClassReference: Class;
    fn CFGetTypeID(cf: Ref) -> CFTypeID;
    fn CFStringGetTypeID() -> CFTypeID;
    fn CFStringGetLength(s: Ref) -> CFIndex;
    fn CFStringGetMaximumSizeForEncoding(len: CFIndex, enc: u32) -> CFIndex;
    fn CFStringGetCString(s: Ref, buf: *mut c_char, size: CFIndex, enc: u32) -> Boolean;
    fn CFStringCreateWithBytes(alloc: Ref, bytes: *const u8, len: CFIndex, enc: u32, ext: Boolean) -> Ref;
    fn CFDataCreate(alloc: Ref, bytes: *const u8, len: CFIndex) -> Ref;
    fn CFDataGetBytePtr(data: Ref) -> *const u8;
    fn CFDataGetLength(data: Ref) -> CFIndex;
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
        write(2, b"CoreGraphics: ".as_ptr() as *const c_void, 14);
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

fn cf_str_to_rust(cf: Ref) -> Option<String> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: checks CFString type ID first.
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

fn rust_to_cf_str(s: &str) -> Ref {
    // SAFETY: valid UTF-8 slice.
    unsafe { CFStringCreateWithBytes(core::ptr::null(), s.as_ptr(), s.len() as CFIndex, CF_STRING_UTF8, 0) }
}

fn retain(cf: Ref) -> Ref {
    if cf.is_null() {
        return core::ptr::null();
    }
    // SAFETY: every CG object begins with `Header`.
    let h = unsafe { &*(cf as *const Header) };
    if h.info & IMMORTAL == 0 {
        h.rc.fetch_add(1, Ordering::Relaxed);
    }
    cf
}

unsafe fn release_as<T>(cf: Ref) {
    if cf.is_null() {
        return;
    }
    // SAFETY: caller guarantees `cf` is an object of type `T` with `Header` first.
    let h = unsafe { &*(cf as *const Header) };
    if h.info & IMMORTAL != 0 {
        return;
    }
    if h.rc.fetch_sub(1, Ordering::AcqRel) == 1 {
        // SAFETY: last reference dropped.
        unsafe { drop(Box::from_raw(cf as *mut T)) };
    }
}

// ----- Constant strings & geometry globals -----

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

key_const!(K_COLOR_BLACK, kCGColorBlack, "kCGColorBlack");
key_const!(K_COLOR_WHITE, kCGColorWhite, "kCGColorWhite");
key_const!(K_COLOR_CLEAR, kCGColorClear, "kCGColorClear");
key_const!(K_CS_SRGB, kCGColorSpaceSRGB, "kCGColorSpaceSRGB");
key_const!(K_CS_DISPLAY_P3, kCGColorSpaceDisplayP3, "kCGColorSpaceDisplayP3");
key_const!(K_CS_GENERIC_RGB, kCGColorSpaceGenericRGB, "kCGColorSpaceGenericRGB");
key_const!(K_CS_GENERIC_RGB_LIN, kCGColorSpaceGenericRGBLinear, "kCGColorSpaceGenericRGBLinear");
key_const!(K_CS_EXT_SRGB, kCGColorSpaceExtendedSRGB, "kCGColorSpaceExtendedSRGB");
key_const!(K_CS_LIN_SRGB, kCGColorSpaceLinearSRGB, "kCGColorSpaceLinearSRGB");
key_const!(K_CS_EXT_LIN_SRGB, kCGColorSpaceExtendedLinearSRGB, "kCGColorSpaceExtendedLinearSRGB");
key_const!(K_CS_EXT_LIN_2020, kCGColorSpaceExtendedLinearITUR_2020, "kCGColorSpaceExtendedLinearITUR_2020");
key_const!(K_CS_PQ, kCGColorSpaceITUR_2100_PQ, "kCGColorSpaceITUR_2100_PQ");
key_const!(K_CS_HLG, kCGColorSpaceITUR_2100_HLG, "kCGColorSpaceITUR_2100_HLG");
key_const!(K_CS_ADOBE, kCGColorSpaceAdobeRGB1998, "kCGColorSpaceAdobeRGB1998");
key_const!(K_CS_GENERIC_GRAY, kCGColorSpaceGenericGray, "kCGColorSpaceGenericGray");
key_const!(K_CS_GENERIC_GRAY_22, kCGColorSpaceGenericGrayGamma2_2, "kCGColorSpaceGenericGrayGamma2_2");
key_const!(K_CS_GENERIC_CMYK, kCGColorSpaceGenericCMYK, "kCGColorSpaceGenericCMYK");

#[unsafe(no_mangle)]
pub static CGPointZero: Point = Point::ZERO;
#[unsafe(no_mangle)]
pub static CGSizeZero: Size = Size::ZERO;
#[unsafe(no_mangle)]
pub static CGRectZero: Rect = Rect::ZERO;
#[unsafe(no_mangle)]
pub static CGRectNull: Rect = Rect::NULL;
#[unsafe(no_mangle)]
pub static CGRectInfinite: Rect = Rect::INFINITE;
#[unsafe(no_mangle)]
pub static CGAffineTransformIdentity: AffineTransform = AffineTransform::IDENTITY;

// ----- Geometry & AffineTransform exports -----

#[unsafe(no_mangle)]
pub extern "C" fn CGRectGetWidth(r: Rect) -> f64 {
    r.width()
}
#[unsafe(no_mangle)]
pub extern "C" fn CGRectGetHeight(r: Rect) -> f64 {
    r.height()
}
#[unsafe(no_mangle)]
pub extern "C" fn CGRectIsEmpty(r: Rect) -> bool {
    r.is_empty()
}
#[unsafe(no_mangle)]
pub extern "C" fn CGRectIsNull(r: Rect) -> bool {
    r.is_null()
}
#[unsafe(no_mangle)]
pub extern "C" fn CGRectEqualToRect(a: Rect, b: Rect) -> bool {
    a.equal_to(b)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGRectStandardize(r: Rect) -> Rect {
    r.standardize()
}
#[unsafe(no_mangle)]
pub extern "C" fn CGRectIntersection(a: Rect, b: Rect) -> Rect {
    a.intersection(b)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGRectUnion(a: Rect, b: Rect) -> Rect {
    a.union(b)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGRectApplyAffineTransform(r: Rect, t: AffineTransform) -> Rect {
    r.apply(t)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPointApplyAffineTransform(p: Point, t: AffineTransform) -> Point {
    p.apply(t)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGSizeApplyAffineTransform(s: Size, t: AffineTransform) -> Size {
    s.apply(t)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGAffineTransformMakeTranslation(tx: f64, ty: f64) -> AffineTransform {
    AffineTransform::make_translation(tx, ty)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGAffineTransformMakeScale(sx: f64, sy: f64) -> AffineTransform {
    AffineTransform::make_scale(sx, sy)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGAffineTransformMakeRotation(angle: f64) -> AffineTransform {
    AffineTransform::make_rotation(angle)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGAffineTransformIsIdentity(t: AffineTransform) -> bool {
    t.is_identity()
}
#[unsafe(no_mangle)]
pub extern "C" fn CGAffineTransformEqualToTransform(a: AffineTransform, b: AffineTransform) -> bool {
    a.equal_to(b)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGAffineTransformConcat(t1: AffineTransform, t2: AffineTransform) -> AffineTransform {
    t1.concat(t2)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGAffineTransformTranslate(t: AffineTransform, tx: f64, ty: f64) -> AffineTransform {
    t.translate(tx, ty)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGAffineTransformScale(t: AffineTransform, sx: f64, sy: f64) -> AffineTransform {
    t.scale(sx, sy)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGAffineTransformRotate(t: AffineTransform, angle: f64) -> AffineTransform {
    t.rotate(angle)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGAffineTransformInvert(t: AffineTransform) -> AffineTransform {
    t.invert()
}

// ----- CGColorSpace -----

#[repr(C)]
struct ColorSpaceObj {
    header: Header,
    kind: ColorSpaceKind,
}

macro_rules! cs_static {
    ($name:ident, $kind:expr) => {
        static $name: ColorSpaceObj =
            ColorSpaceObj { header: Header::immortal(&CS_CLASS, TYPE_COLOR_SPACE), kind: $kind };
    };
}

cs_static!(CS_DEVICE_GRAY, ColorSpaceKind::DeviceGray);
cs_static!(CS_DEVICE_RGB, ColorSpaceKind::DeviceRgb);
cs_static!(CS_DEVICE_CMYK, ColorSpaceKind::DeviceCmyk);
cs_static!(CS_SRGB, ColorSpaceKind::SRgb);
cs_static!(CS_DISPLAY_P3, ColorSpaceKind::DisplayP3);
cs_static!(CS_GENERIC_RGB, ColorSpaceKind::GenericRgb);
cs_static!(CS_GENERIC_RGB_LIN, ColorSpaceKind::GenericRgbLinear);
cs_static!(CS_EXT_SRGB, ColorSpaceKind::ExtendedSRgb);
cs_static!(CS_LIN_SRGB, ColorSpaceKind::LinearSRgb);
cs_static!(CS_EXT_LIN_SRGB, ColorSpaceKind::ExtendedLinearSRgb);
cs_static!(CS_EXT_LIN_2020, ColorSpaceKind::ExtendedLinearItur2020);
cs_static!(CS_PQ, ColorSpaceKind::Itur2100Pq);
cs_static!(CS_HLG, ColorSpaceKind::Itur2100Hlg);
cs_static!(CS_ADOBE, ColorSpaceKind::AdobeRgb1998);
cs_static!(CS_GENERIC_GRAY, ColorSpaceKind::GenericGray);
cs_static!(CS_GENERIC_GRAY_22, ColorSpaceKind::GenericGrayGamma2_2);
cs_static!(CS_GENERIC_CMYK, ColorSpaceKind::GenericCmyk);

fn cs_singleton(kind: ColorSpaceKind) -> Ref {
    let p: *const ColorSpaceObj = match kind {
        ColorSpaceKind::DeviceGray => &CS_DEVICE_GRAY,
        ColorSpaceKind::DeviceRgb => &CS_DEVICE_RGB,
        ColorSpaceKind::DeviceCmyk => &CS_DEVICE_CMYK,
        ColorSpaceKind::SRgb => &CS_SRGB,
        ColorSpaceKind::DisplayP3 => &CS_DISPLAY_P3,
        ColorSpaceKind::GenericRgb => &CS_GENERIC_RGB,
        ColorSpaceKind::GenericRgbLinear => &CS_GENERIC_RGB_LIN,
        ColorSpaceKind::ExtendedSRgb => &CS_EXT_SRGB,
        ColorSpaceKind::LinearSRgb => &CS_LIN_SRGB,
        ColorSpaceKind::ExtendedLinearSRgb => &CS_EXT_LIN_SRGB,
        ColorSpaceKind::ExtendedLinearItur2020 => &CS_EXT_LIN_2020,
        ColorSpaceKind::Itur2100Pq => &CS_PQ,
        ColorSpaceKind::Itur2100Hlg => &CS_HLG,
        ColorSpaceKind::AdobeRgb1998 => &CS_ADOBE,
        ColorSpaceKind::GenericGray => &CS_GENERIC_GRAY,
        ColorSpaceKind::GenericGrayGamma2_2 => &CS_GENERIC_GRAY_22,
        ColorSpaceKind::GenericCmyk => &CS_GENERIC_CMYK,
    };
    p as Ref
}

fn cs_kind(space: Ref) -> Option<ColorSpaceKind> {
    if space.is_null() {
        return None;
    }
    // SAFETY: caller passes a CGColorSpaceRef.
    Some(unsafe { (*(space as *const ColorSpaceObj)).kind })
}

#[unsafe(no_mangle)]
pub extern "C" fn CGColorSpaceGetTypeID() -> CFTypeID {
    TYPE_COLOR_SPACE
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorSpaceCreateDeviceGray() -> Ref {
    cs_singleton(ColorSpaceKind::DeviceGray)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorSpaceCreateDeviceRGB() -> Ref {
    cs_singleton(ColorSpaceKind::DeviceRgb)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorSpaceCreateDeviceCMYK() -> Ref {
    cs_singleton(ColorSpaceKind::DeviceCmyk)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorSpaceCreateWithName(name: Ref) -> Ref {
    let Some(s) = cf_str_to_rust(name) else {
        return core::ptr::null();
    };
    ColorSpaceKind::from_name(&s).map_or(core::ptr::null(), cs_singleton)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorSpaceCopyName(space: Ref) -> Ref {
    cs_kind(space).map_or(core::ptr::null(), |k| rust_to_cf_str(k.name()))
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorSpaceGetModel(space: Ref) -> i32 {
    cs_kind(space).map_or(-1, |k| k.model() as i32)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorSpaceGetNumberOfComponents(space: Ref) -> usize {
    cs_kind(space).map_or(0, ColorSpaceKind::components)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorSpaceSupportsOutput(space: Ref) -> bool {
    cs_kind(space).is_some()
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorSpaceIsWideGamutRGB(space: Ref) -> bool {
    cs_kind(space).is_some_and(ColorSpaceKind::is_wide_gamut)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorSpaceRetain(space: Ref) -> Ref {
    retain(space)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorSpaceRelease(space: Ref) {
    // SAFETY: singletons are immortal.
    unsafe { release_as::<ColorSpaceObj>(space) };
}

// ----- CGColor -----

#[repr(C)]
struct ColorObj {
    header: Header,
    space: ColorSpaceKind,
    components: Vec<f64>,
}

static BLACK_COMPS: [f64; 2] = [0.0, 1.0];
static WHITE_COMPS: [f64; 2] = [1.0, 1.0];
static CLEAR_COMPS: [f64; 2] = [0.0, 0.0];

fn make_color(space: ColorSpaceKind, components: &[f64]) -> Ref {
    Box::into_raw(Box::new(ColorObj {
        header: Header::new(&COLOR_CLASS, TYPE_COLOR),
        space,
        components: components.to_vec(),
    })) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn CGColorGetTypeID() -> CFTypeID {
    TYPE_COLOR
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorCreate(space: Ref, components: *const f64) -> Ref {
    let Some(kind) = cs_kind(space) else {
        return core::ptr::null();
    };
    if components.is_null() {
        return core::ptr::null();
    }
    let n = kind.components() + 1;
    // SAFETY: caller provides `n` doubles.
    let slice = unsafe { core::slice::from_raw_parts(components, n) };
    make_color(kind, slice)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorCreateGenericRGB(r: f64, g: f64, b: f64, a: f64) -> Ref {
    make_color(ColorSpaceKind::GenericRgb, &[r, g, b, a])
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorCreateGenericGray(gray: f64, a: f64) -> Ref {
    make_color(ColorSpaceKind::GenericGray, &[gray, a])
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorGetConstantColor(name: Ref) -> Ref {
    let Some(s) = cf_str_to_rust(name) else {
        return core::ptr::null();
    };
    match s.as_str() {
        "kCGColorBlack" => make_color(ColorSpaceKind::DeviceGray, &BLACK_COMPS),
        "kCGColorWhite" => make_color(ColorSpaceKind::DeviceGray, &WHITE_COMPS),
        "kCGColorClear" => make_color(ColorSpaceKind::DeviceGray, &CLEAR_COMPS),
        _ => core::ptr::null(),
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorCreateCopyWithAlpha(color: Ref, alpha: f64) -> Ref {
    if color.is_null() {
        return core::ptr::null();
    }
    // SAFETY: valid CGColorRef.
    let c = unsafe { &*(color as *const ColorObj) };
    let mut comps = c.components.clone();
    if let Some(last) = comps.last_mut() {
        *last = alpha;
    }
    make_color(c.space, &comps)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorCreateCopyByMatchingToColorSpace(space: Ref, _intent: i32, color: Ref, _options: Ref) -> Ref {
    let (Some(dst), false) = (cs_kind(space), color.is_null()) else {
        return core::ptr::null();
    };
    // SAFETY: valid CGColorRef.
    let c = unsafe { &*(color as *const ColorObj) };
    if c.space == dst {
        return make_color(dst, &c.components);
    }
    let lin = poly_cg::color::to_linear_srgb(c.space, &c.components);
    let mut out = alloc::vec![0.0; dst.components() + 1];
    poly_cg::color::from_linear_srgb(dst, lin, &mut out[..dst.components()]);
    out[dst.components()] = c.components.last().copied().unwrap_or(1.0);
    make_color(dst, &out)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorGetColorSpace(color: Ref) -> Ref {
    if color.is_null() {
        return core::ptr::null();
    }
    // SAFETY: valid CGColorRef.
    cs_singleton(unsafe { (*(color as *const ColorObj)).space })
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorGetNumberOfComponents(color: Ref) -> usize {
    if color.is_null() {
        return 0;
    }
    // SAFETY: valid CGColorRef.
    unsafe { (*(color as *const ColorObj)).components.len() }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorGetComponents(color: Ref) -> *const f64 {
    if color.is_null() {
        return core::ptr::null();
    }
    // SAFETY: valid CGColorRef.
    unsafe { (*(color as *const ColorObj)).components.as_ptr() }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorGetAlpha(color: Ref) -> f64 {
    if color.is_null() {
        return 0.0;
    }
    // SAFETY: valid CGColorRef.
    unsafe { (*(color as *const ColorObj)).components.last().copied().unwrap_or(1.0) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorEqualToColor(a: Ref, b: Ref) -> bool {
    if a == b {
        return true;
    }
    if a.is_null() || b.is_null() {
        return false;
    }
    // SAFETY: valid CGColorRefs.
    unsafe {
        let ca = &*(a as *const ColorObj);
        let cb = &*(b as *const ColorObj);
        ca.space == cb.space && ca.components == cb.components
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorRetain(color: Ref) -> Ref {
    retain(color)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGColorRelease(color: Ref) {
    // SAFETY: valid CGColorRef.
    unsafe { release_as::<ColorObj>(color) };
}

// ----- CGDataProvider -----

#[repr(C)]
struct DataProviderObj {
    header: Header,
    data: Vec<u8>,
}

#[unsafe(no_mangle)]
pub extern "C" fn CGDataProviderCreateWithData(
    _info: *mut c_void,
    data: *const c_void,
    size: usize,
    _release_data: Option<extern "C" fn(*mut c_void, *const c_void, usize)>,
) -> Ref {
    if data.is_null() && size > 0 {
        return core::ptr::null();
    }
    let slice = if size == 0 {
        &[]
    } else {
        // SAFETY: caller provides `size` readable bytes.
        unsafe { core::slice::from_raw_parts(data as *const u8, size) }
    };
    Box::into_raw(Box::new(DataProviderObj {
        header: Header::new(&DP_CLASS, TYPE_DATA_PROVIDER),
        data: slice.to_vec(),
    })) as Ref
}
#[unsafe(no_mangle)]
pub extern "C" fn CGDataProviderCreateWithCFData(cf_data: Ref) -> Ref {
    if cf_data.is_null() {
        return core::ptr::null();
    }
    // SAFETY: reads CFData bytes.
    let slice = unsafe {
        let ptr = CFDataGetBytePtr(cf_data);
        let len = CFDataGetLength(cf_data).max(0) as usize;
        if ptr.is_null() || len == 0 { &[] } else { core::slice::from_raw_parts(ptr, len) }
    };
    Box::into_raw(Box::new(DataProviderObj {
        header: Header::new(&DP_CLASS, TYPE_DATA_PROVIDER),
        data: slice.to_vec(),
    })) as Ref
}
#[unsafe(no_mangle)]
pub extern "C" fn CGDataProviderCopyData(provider: Ref) -> Ref {
    if provider.is_null() {
        return core::ptr::null();
    }
    // SAFETY: valid CGDataProviderRef.
    unsafe {
        let dp = &*(provider as *const DataProviderObj);
        CFDataCreate(core::ptr::null(), dp.data.as_ptr(), dp.data.len() as CFIndex)
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGDataProviderRetain(provider: Ref) -> Ref {
    retain(provider)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGDataProviderRelease(provider: Ref) {
    // SAFETY: valid CGDataProviderRef.
    unsafe { release_as::<DataProviderObj>(provider) };
}

// ----- CGImage -----

#[repr(C)]
struct ImageObj {
    header: Header,
    img: Image,
}

#[unsafe(no_mangle)]
pub extern "C" fn CGImageGetTypeID() -> CFTypeID {
    TYPE_IMAGE
}
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn CGImageCreate(
    width: usize,
    height: usize,
    bits_per_component: usize,
    bits_per_pixel: usize,
    bytes_per_row: usize,
    space: Ref,
    bitmap_info: u32,
    provider: Ref,
    decode: *const f64,
    should_interpolate: bool,
    _intent: i32,
) -> Ref {
    if width == 0 || height == 0 || bits_per_component == 0 || provider.is_null() || space.is_null() {
        return core::ptr::null();
    }
    if bits_per_pixel == 0 || !bits_per_pixel.is_multiple_of(bits_per_component) {
        return core::ptr::null();
    }
    let min_bpr = width.saturating_mul(bits_per_pixel).div_ceil(8);
    if bytes_per_row < min_bpr {
        return core::ptr::null();
    }
    let Some(kind) = cs_kind(space) else {
        return core::ptr::null();
    };
    // SAFETY: valid provider ref.
    let data = unsafe { (*(provider as *const DataProviderObj)).data.clone() };
    let dec = if decode.is_null() {
        None
    } else {
        let n = (kind.components() * 2).max(2);
        // SAFETY: caller provides decode array.
        Some(unsafe { core::slice::from_raw_parts(decode, n).to_vec() })
    };
    let format = PixelFormat { bits_per_component, bits_per_pixel, bitmap_info, space: Some(kind) };
    Box::into_raw(Box::new(ImageObj {
        header: Header::new(&IMG_CLASS, TYPE_IMAGE),
        img: Image { width, height, bytes_per_row, format, is_mask: false, should_interpolate, decode: dec, data },
    })) as Ref
}
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn CGImageMaskCreate(
    width: usize,
    height: usize,
    bits_per_component: usize,
    bits_per_pixel: usize,
    bytes_per_row: usize,
    provider: Ref,
    decode: *const f64,
    should_interpolate: bool,
) -> Ref {
    if width == 0 || height == 0 || provider.is_null() {
        return core::ptr::null();
    }
    // SAFETY: valid provider ref.
    let data = unsafe { (*(provider as *const DataProviderObj)).data.clone() };
    let dec = if decode.is_null() {
        None
    } else {
        // SAFETY: mask decode array has 2 entries.
        Some(unsafe { core::slice::from_raw_parts(decode, 2).to_vec() })
    };
    let format = PixelFormat { bits_per_component, bits_per_pixel, bitmap_info: ALPHA_ONLY, space: None };
    Box::into_raw(Box::new(ImageObj {
        header: Header::new(&IMG_CLASS, TYPE_IMAGE),
        img: Image { width, height, bytes_per_row, format, is_mask: true, should_interpolate, decode: dec, data },
    })) as Ref
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageCreateCopy(image: Ref) -> Ref {
    if image.is_null() {
        return core::ptr::null();
    }
    // SAFETY: valid CGImageRef.
    let img = unsafe { (*(image as *const ImageObj)).img.clone() };
    Box::into_raw(Box::new(ImageObj { header: Header::new(&IMG_CLASS, TYPE_IMAGE), img })) as Ref
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageCreateWithImageInRect(image: Ref, rect: Rect) -> Ref {
    if image.is_null() {
        return core::ptr::null();
    }
    // SAFETY: valid CGImageRef.
    let Some(img) = (unsafe { (*(image as *const ImageObj)).img.crop(rect) }) else {
        return core::ptr::null();
    };
    Box::into_raw(Box::new(ImageObj { header: Header::new(&IMG_CLASS, TYPE_IMAGE), img })) as Ref
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageGetWidth(image: Ref) -> usize {
    if image.is_null() { 0 } else { unsafe { (*(image as *const ImageObj)).img.width } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageGetHeight(image: Ref) -> usize {
    if image.is_null() { 0 } else { unsafe { (*(image as *const ImageObj)).img.height } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageGetBitsPerComponent(image: Ref) -> usize {
    if image.is_null() { 0 } else { unsafe { (*(image as *const ImageObj)).img.format.bits_per_component } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageGetBitsPerPixel(image: Ref) -> usize {
    if image.is_null() { 0 } else { unsafe { (*(image as *const ImageObj)).img.format.bits_per_pixel } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageGetBytesPerRow(image: Ref) -> usize {
    if image.is_null() { 0 } else { unsafe { (*(image as *const ImageObj)).img.bytes_per_row } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageGetBitmapInfo(image: Ref) -> u32 {
    if image.is_null() { 0 } else { unsafe { (*(image as *const ImageObj)).img.format.bitmap_info } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageGetAlphaInfo(image: Ref) -> u32 {
    if image.is_null() { 0 } else { unsafe { (*(image as *const ImageObj)).img.format.alpha_info() } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageGetColorSpace(image: Ref) -> Ref {
    if image.is_null() {
        return core::ptr::null();
    }
    // SAFETY: valid CGImageRef.
    unsafe { (*(image as *const ImageObj)).img.format.space.map_or(core::ptr::null(), cs_singleton) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageGetDataProvider(image: Ref) -> Ref {
    if image.is_null() {
        return core::ptr::null();
    }
    // SAFETY: valid CGImageRef.
    let data = unsafe { (*(image as *const ImageObj)).img.data.clone() };
    Box::into_raw(Box::new(DataProviderObj { header: Header::new(&DP_CLASS, TYPE_DATA_PROVIDER), data })) as Ref
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageGetDecode(image: Ref) -> *const f64 {
    if image.is_null() {
        return core::ptr::null();
    }
    // SAFETY: valid CGImageRef.
    unsafe { (*(image as *const ImageObj)).img.decode.as_ref().map_or(core::ptr::null(), Vec::as_ptr) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageGetShouldInterpolate(image: Ref) -> bool {
    if image.is_null() { false } else { unsafe { (*(image as *const ImageObj)).img.should_interpolate } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageGetRenderingIntent(_image: Ref) -> i32 {
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageIsMask(image: Ref) -> bool {
    if image.is_null() { false } else { unsafe { (*(image as *const ImageObj)).img.is_mask } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageRetain(image: Ref) -> Ref {
    retain(image)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGImageRelease(image: Ref) {
    // SAFETY: valid CGImageRef.
    unsafe { release_as::<ImageObj>(image) };
}

// ----- CGPath -----

#[repr(C)]
pub struct PathObj {
    header: Header,
    path: Path,
}

#[repr(C)]
pub struct RawPathElement {
    elem_type: i32,
    points: *mut Point,
}

#[unsafe(no_mangle)]
pub extern "C" fn CGPathGetTypeID() -> CFTypeID {
    TYPE_PATH
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathCreateMutable() -> Ref {
    Box::into_raw(Box::new(PathObj { header: Header::new(&PATH_CLASS, TYPE_PATH), path: Path::new() })) as Ref
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathCreateCopy(path: Ref) -> Ref {
    if path.is_null() {
        return core::ptr::null();
    }
    // SAFETY: valid CGPathRef.
    let p = unsafe { (*(path as *const PathObj)).path.clone() };
    Box::into_raw(Box::new(PathObj { header: Header::new(&PATH_CLASS, TYPE_PATH), path: p })) as Ref
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathIsEmpty(path: Ref) -> bool {
    if path.is_null() { true } else { unsafe { (*(path as *const PathObj)).path.is_empty() } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathGetCurrentPoint(path: Ref) -> Point {
    if path.is_null() { Point::ZERO } else { unsafe { (*(path as *const PathObj)).path.current_point() } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathGetBoundingBox(path: Ref) -> Rect {
    if path.is_null() { Rect::NULL } else { unsafe { (*(path as *const PathObj)).path.bounding_box() } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathGetPathBoundingBox(path: Ref) -> Rect {
    if path.is_null() { Rect::NULL } else { unsafe { (*(path as *const PathObj)).path.path_bounding_box() } }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathContainsPoint(path: Ref, m: *const AffineTransform, point: Point, eo_fill: bool) -> bool {
    if path.is_null() {
        return false;
    }
    let pt = if m.is_null() {
        point
    } else {
        // SAFETY: valid transform pointer.
        point.apply(unsafe { (*m).invert() })
    };
    // SAFETY: valid CGPathRef.
    unsafe { (*(path as *const PathObj)).path.contains_point(pt, eo_fill) }
}
fn opt_transform(m: *const AffineTransform) -> Option<AffineTransform> {
    // SAFETY: caller passes null or valid transform.
    if m.is_null() { None } else { Some(unsafe { *m }) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathMoveToPoint(path: *mut PathObj, m: *const AffineTransform, x: f64, y: f64) {
    if !path.is_null() {
        // SAFETY: valid mutable path.
        unsafe { (*path).path.move_to(Point::new(x, y), opt_transform(m)) };
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathAddLineToPoint(path: *mut PathObj, m: *const AffineTransform, x: f64, y: f64) {
    if !path.is_null() {
        // SAFETY: valid mutable path.
        unsafe { (*path).path.line_to(Point::new(x, y), opt_transform(m)) };
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathAddQuadCurveToPoint(
    path: *mut PathObj,
    m: *const AffineTransform,
    cpx: f64,
    cpy: f64,
    x: f64,
    y: f64,
) {
    if !path.is_null() {
        // SAFETY: valid mutable path.
        unsafe { (*path).path.quad_curve_to(Point::new(cpx, cpy), Point::new(x, y), opt_transform(m)) };
    }
}
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn CGPathAddCurveToPoint(
    path: *mut PathObj,
    m: *const AffineTransform,
    cp1x: f64,
    cp1y: f64,
    cp2x: f64,
    cp2y: f64,
    x: f64,
    y: f64,
) {
    if !path.is_null() {
        // SAFETY: valid mutable path.
        unsafe {
            (*path).path.curve_to(Point::new(cp1x, cp1y), Point::new(cp2x, cp2y), Point::new(x, y), opt_transform(m));
        }
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathCloseSubpath(path: *mut PathObj) {
    if !path.is_null() {
        // SAFETY: valid mutable path.
        unsafe { (*path).path.close_subpath() };
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathAddRect(path: *mut PathObj, m: *const AffineTransform, rect: Rect) {
    if !path.is_null() {
        // SAFETY: valid mutable path.
        unsafe { (*path).path.add_rect(rect, opt_transform(m)) };
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathAddEllipseInRect(path: *mut PathObj, m: *const AffineTransform, rect: Rect) {
    if !path.is_null() {
        // SAFETY: valid mutable path.
        unsafe { (*path).path.add_ellipse_in_rect(rect, opt_transform(m)) };
    }
}
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn CGPathAddArc(
    path: *mut PathObj,
    m: *const AffineTransform,
    x: f64,
    y: f64,
    radius: f64,
    start_angle: f64,
    end_angle: f64,
    clockwise: bool,
) {
    if !path.is_null() {
        // SAFETY: valid mutable path.
        unsafe { (*path).path.add_arc(x, y, radius, start_angle, end_angle, clockwise, opt_transform(m)) };
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathAddPath(path: *mut PathObj, m: *const AffineTransform, path2: Ref) {
    if !path.is_null() && !path2.is_null() {
        // SAFETY: valid path pointers.
        unsafe { (*path).path.add_path(&(*(path2 as *const PathObj)).path, opt_transform(m)) };
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathApply(
    path: Ref,
    info: *mut c_void,
    function: Option<extern "C" fn(*mut c_void, *const RawPathElement)>,
) {
    let (false, Some(f)) = (path.is_null(), function) else {
        return;
    };
    // SAFETY: valid CGPathRef.
    let elems = unsafe { &(*(path as *const PathObj)).path.elements };
    let mut pts = [Point::ZERO; 3];
    for &elem in elems {
        let raw = match elem {
            PathElement::MoveTo(p) => {
                pts[0] = p;
                RawPathElement { elem_type: 0, points: pts.as_mut_ptr() }
            }
            PathElement::LineTo(p) => {
                pts[0] = p;
                RawPathElement { elem_type: 1, points: pts.as_mut_ptr() }
            }
            PathElement::QuadCurveTo(c, p) => {
                pts[0] = c;
                pts[1] = p;
                RawPathElement { elem_type: 2, points: pts.as_mut_ptr() }
            }
            PathElement::CurveTo(c1, c2, p) => {
                pts[0] = c1;
                pts[1] = c2;
                pts[2] = p;
                RawPathElement { elem_type: 3, points: pts.as_mut_ptr() }
            }
            PathElement::CloseSubpath => RawPathElement { elem_type: 4, points: core::ptr::null_mut() },
        };
        f(info, &raw);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathRetain(path: Ref) -> Ref {
    retain(path)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGPathRelease(path: Ref) {
    // SAFETY: valid CGPathRef.
    unsafe { release_as::<PathObj>(path) };
}

// ----- CGGradient -----

#[repr(C)]
struct GradientObj {
    header: Header,
    grad: Gradient,
}

#[unsafe(no_mangle)]
pub extern "C" fn CGGradientGetTypeID() -> CFTypeID {
    TYPE_GRADIENT
}
#[unsafe(no_mangle)]
pub extern "C" fn CGGradientCreateWithColorComponents(
    space: Ref,
    components: *const f64,
    locations: *const f64,
    count: usize,
) -> Ref {
    let Some(kind) = cs_kind(space) else {
        return core::ptr::null();
    };
    if components.is_null() || count == 0 {
        return core::ptr::null();
    }
    let stride = kind.components() + 1;
    // SAFETY: caller provides `count * stride` doubles.
    let comps = unsafe { core::slice::from_raw_parts(components, count * stride) };
    let locs = if locations.is_null() {
        None
    } else {
        // SAFETY: caller provides `count` doubles.
        Some(unsafe { core::slice::from_raw_parts(locations, count) })
    };
    let Some(grad) = Gradient::from_components(kind, comps, locs, count) else {
        return core::ptr::null();
    };
    Box::into_raw(Box::new(GradientObj { header: Header::new(&GRAD_CLASS, TYPE_GRADIENT), grad })) as Ref
}
#[unsafe(no_mangle)]
pub extern "C" fn CGGradientRetain(gradient: Ref) -> Ref {
    retain(gradient)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGGradientRelease(gradient: Ref) {
    // SAFETY: valid CGGradientRef.
    unsafe { release_as::<GradientObj>(gradient) };
}

// ----- CGBitmapContext & CGContext -----

#[repr(C)]
struct ContextObj {
    header: Header,
    data: *mut u8,
    owns_data: bool,
    inner: ContextState,
}

impl Drop for ContextObj {
    fn drop(&mut self) {
        if self.owns_data && !self.data.is_null() {
            // SAFETY: allocated by malloc in `CGBitmapContextCreate`.
            unsafe { free(self.data as *mut c_void) };
        }
    }
}

unsafe fn ctx_mut<'a>(ctx: Ref) -> Option<&'a mut ContextObj> {
    if ctx.is_null() {
        None
    } else {
        // SAFETY: caller passes a valid CGContextRef.
        Some(unsafe { &mut *(ctx as *mut ContextObj) })
    }
}

unsafe fn ctx_buf<'a>(c: &mut ContextObj) -> &'a mut [u8] {
    let len = c.inner.bytes_per_row * c.inner.height;
    // SAFETY: buffer covers `height * bytes_per_row` bytes.
    unsafe { core::slice::from_raw_parts_mut(c.data, len) }
}

#[unsafe(no_mangle)]
pub extern "C" fn CGBitmapContextCreate(
    data: *mut c_void,
    width: usize,
    height: usize,
    bits_per_component: usize,
    bytes_per_row: usize,
    space: Ref,
    bitmap_info: u32,
) -> Ref {
    let kind = cs_kind(space);
    let Some(format) =
        PixelFormat::validate_bitmap_context(width, height, bits_per_component, bytes_per_row, kind, bitmap_info)
    else {
        return core::ptr::null();
    };
    let (ptr, owns) = if data.is_null() {
        let len = bytes_per_row.saturating_mul(height).max(1);
        // SAFETY: allocates owned zeroed backing buffer.
        let p = unsafe { malloc(len) as *mut u8 };
        if p.is_null() {
            return core::ptr::null();
        }
        // SAFETY: `p` holds `len` bytes.
        unsafe { core::ptr::write_bytes(p, 0, len) };
        (p, true)
    } else {
        (data as *mut u8, false)
    };
    Box::into_raw(Box::new(ContextObj {
        header: Header::new(&CTX_CLASS, TYPE_CONTEXT),
        data: ptr,
        owns_data: owns,
        inner: ContextState::new(width, height, bytes_per_row, format),
    })) as Ref
}
#[unsafe(no_mangle)]
pub extern "C" fn CGBitmapContextCreateImage(ctx: Ref) -> Ref {
    // SAFETY: valid CGContextRef.
    let Some(c) = (unsafe { ctx_mut(ctx) }) else {
        return core::ptr::null();
    };
    let len = c.inner.bytes_per_row * c.inner.height;
    // SAFETY: valid pixel buffer.
    let bytes = unsafe { core::slice::from_raw_parts(c.data, len).to_vec() };
    let img = Image {
        width: c.inner.width,
        height: c.inner.height,
        bytes_per_row: c.inner.bytes_per_row,
        format: c.inner.format,
        is_mask: false,
        should_interpolate: false,
        decode: None,
        data: bytes,
    };
    Box::into_raw(Box::new(ImageObj { header: Header::new(&IMG_CLASS, TYPE_IMAGE), img })) as Ref
}
#[unsafe(no_mangle)]
pub extern "C" fn CGBitmapContextGetWidth(ctx: Ref) -> usize {
    unsafe { ctx_mut(ctx).map_or(0, |c| c.inner.width) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGBitmapContextGetHeight(ctx: Ref) -> usize {
    unsafe { ctx_mut(ctx).map_or(0, |c| c.inner.height) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGBitmapContextGetBitsPerComponent(ctx: Ref) -> usize {
    unsafe { ctx_mut(ctx).map_or(0, |c| c.inner.format.bits_per_component) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGBitmapContextGetBitsPerPixel(ctx: Ref) -> usize {
    unsafe { ctx_mut(ctx).map_or(0, |c| c.inner.format.bits_per_pixel) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGBitmapContextGetBytesPerRow(ctx: Ref) -> usize {
    unsafe { ctx_mut(ctx).map_or(0, |c| c.inner.bytes_per_row) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGBitmapContextGetData(ctx: Ref) -> *mut c_void {
    unsafe { ctx_mut(ctx).map_or(core::ptr::null_mut(), |c| c.data as *mut c_void) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGBitmapContextGetAlphaInfo(ctx: Ref) -> u32 {
    unsafe { ctx_mut(ctx).map_or(0, |c| c.inner.format.alpha_info()) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGBitmapContextGetBitmapInfo(ctx: Ref) -> u32 {
    unsafe { ctx_mut(ctx).map_or(0, |c| c.inner.format.bitmap_info) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGBitmapContextGetColorSpace(ctx: Ref) -> Ref {
    unsafe { ctx_mut(ctx).and_then(|c| c.inner.format.space).map_or(core::ptr::null(), cs_singleton) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextRetain(ctx: Ref) -> Ref {
    retain(ctx)
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextRelease(ctx: Ref) {
    // SAFETY: valid CGContextRef.
    unsafe { release_as::<ContextObj>(ctx) };
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSaveGState(ctx: Ref) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.save_gstate();
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextRestoreGState(ctx: Ref) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.restore_gstate();
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextTranslateCTM(ctx: Ref, tx: f64, ty: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.state.ctm = c.inner.state.ctm.translate(tx, ty);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextScaleCTM(ctx: Ref, sx: f64, sy: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.state.ctm = c.inner.state.ctm.scale(sx, sy);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextRotateCTM(ctx: Ref, angle: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.state.ctm = c.inner.state.ctm.rotate(angle);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextGetCTM(ctx: Ref) -> AffineTransform {
    unsafe { ctx_mut(ctx).map_or(AffineTransform::IDENTITY, |c| c.inner.state.ctm) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextGetUserSpaceToDeviceSpaceTransform(ctx: Ref) -> AffineTransform {
    unsafe { ctx_mut(ctx).map_or(AffineTransform::IDENTITY, |c| c.inner.user_to_device()) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextConvertPointToDeviceSpace(ctx: Ref, p: Point) -> Point {
    unsafe { ctx_mut(ctx).map_or(p, |c| p.apply(c.inner.user_to_device())) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextConvertPointToUserSpace(ctx: Ref, p: Point) -> Point {
    unsafe { ctx_mut(ctx).map_or(p, |c| p.apply(c.inner.user_to_device().invert())) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextConvertRectToDeviceSpace(ctx: Ref, r: Rect) -> Rect {
    unsafe { ctx_mut(ctx).map_or(r, |c| r.apply(c.inner.user_to_device())) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextConvertSizeToDeviceSpace(ctx: Ref, s: Size) -> Size {
    unsafe { ctx_mut(ctx).map_or(s, |c| s.apply(c.inner.user_to_device())) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetAlpha(ctx: Ref, alpha: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.set_alpha(alpha);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetBlendMode(ctx: Ref, mode: i32) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.state.blend_mode = BlendMode::from_i32(mode);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetShouldAntialias(ctx: Ref, should: bool) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.state.should_antialias = should;
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetInterpolationQuality(ctx: Ref, quality: i32) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.state.interpolation_quality = InterpolationQuality::from_i32(quality);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextGetInterpolationQuality(ctx: Ref) -> i32 {
    unsafe { ctx_mut(ctx).map_or(0, |c| c.inner.state.interpolation_quality as i32) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetLineWidth(ctx: Ref, width: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.state.line_width = width;
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetLineCap(ctx: Ref, cap: i32) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.state.line_cap = LineCap::from_i32(cap);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetLineJoin(ctx: Ref, join: i32) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.state.line_join = LineJoin::from_i32(join);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetMiterLimit(ctx: Ref, limit: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.state.miter_limit = limit;
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetLineDash(ctx: Ref, phase: f64, lengths: *const f64, count: usize) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        if lengths.is_null() || count == 0 {
            c.inner.set_line_dash(phase, &[]);
        } else {
            // SAFETY: caller provides `count` doubles.
            let pat = unsafe { core::slice::from_raw_parts(lengths, count) };
            c.inner.set_line_dash(phase, pat);
        }
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetRGBFillColor(ctx: Ref, r: f64, g: f64, b: f64, a: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        let dst = c.inner.dst_space();
        c.inner.set_fill_color(dst, &[r, g, b, a]);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetRGBStrokeColor(ctx: Ref, r: f64, g: f64, b: f64, a: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        let dst = c.inner.dst_space();
        c.inner.set_stroke_color(dst, &[r, g, b, a]);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetGrayFillColor(ctx: Ref, gray: f64, a: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.set_fill_color(ColorSpaceKind::DeviceGray, &[gray, a]);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetGrayStrokeColor(ctx: Ref, gray: f64, a: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.set_stroke_color(ColorSpaceKind::DeviceGray, &[gray, a]);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetFillColorWithColor(ctx: Ref, color: Ref) {
    if let (Some(c), false) = (unsafe { ctx_mut(ctx) }, color.is_null()) {
        // SAFETY: valid CGColorRef.
        let col = unsafe { &*(color as *const ColorObj) };
        c.inner.state.fill_color = convert_components(col.space, c.inner.dst_space(), &col.components);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextSetStrokeColorWithColor(ctx: Ref, color: Ref) {
    if let (Some(c), false) = (unsafe { ctx_mut(ctx) }, color.is_null()) {
        // SAFETY: valid CGColorRef.
        let col = unsafe { &*(color as *const ColorObj) };
        c.inner.state.stroke_color = convert_components(col.space, c.inner.dst_space(), &col.components);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextBeginPath(ctx: Ref) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.path.clear();
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextIsPathEmpty(ctx: Ref) -> bool {
    unsafe { ctx_mut(ctx).is_none_or(|c| c.inner.path.is_empty()) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextMoveToPoint(ctx: Ref, x: f64, y: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.path.move_to(Point::new(x, y), None);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextAddLineToPoint(ctx: Ref, x: f64, y: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.path.line_to(Point::new(x, y), None);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextAddQuadCurveToPoint(ctx: Ref, cpx: f64, cpy: f64, x: f64, y: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.path.quad_curve_to(Point::new(cpx, cpy), Point::new(x, y), None);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextAddCurveToPoint(ctx: Ref, c1x: f64, c1y: f64, c2x: f64, c2y: f64, x: f64, y: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.path.curve_to(Point::new(c1x, c1y), Point::new(c2x, c2y), Point::new(x, y), None);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextAddArc(
    ctx: Ref,
    x: f64,
    y: f64,
    radius: f64,
    start_angle: f64,
    end_angle: f64,
    clockwise: i32,
) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.path.add_arc(x, y, radius, start_angle, end_angle, clockwise != 0, None);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextAddRect(ctx: Ref, rect: Rect) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.path.add_rect(rect, None);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextAddPath(ctx: Ref, path: Ref) {
    if let (Some(c), false) = (unsafe { ctx_mut(ctx) }, path.is_null()) {
        // SAFETY: valid CGPathRef.
        c.inner.path.add_path(unsafe { &(*(path as *const PathObj)).path }, None);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextClosePath(ctx: Ref) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.path.close_subpath();
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextFillRect(ctx: Ref, rect: Rect) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        let buf = unsafe { ctx_buf(c) };
        c.inner.fill_rect(buf, rect);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextClearRect(ctx: Ref, rect: Rect) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        let buf = unsafe { ctx_buf(c) };
        c.inner.clear_rect(buf, rect);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextFillEllipseInRect(ctx: Ref, rect: Rect) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        let buf = unsafe { ctx_buf(c) };
        c.inner.fill_ellipse_in_rect(buf, rect);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextFillPath(ctx: Ref) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        let buf = unsafe { ctx_buf(c) };
        c.inner.fill_path(buf, false);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextEOFillPath(ctx: Ref) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        let buf = unsafe { ctx_buf(c) };
        c.inner.fill_path(buf, true);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextStrokePath(ctx: Ref) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        let buf = unsafe { ctx_buf(c) };
        c.inner.stroke_path(buf);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextStrokeRect(ctx: Ref, rect: Rect) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        let buf = unsafe { ctx_buf(c) };
        c.inner.stroke_rect(buf, rect, c.inner.state.line_width);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextStrokeRectWithWidth(ctx: Ref, rect: Rect, width: f64) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        let buf = unsafe { ctx_buf(c) };
        c.inner.stroke_rect(buf, rect, width);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextDrawPath(ctx: Ref, mode: i32) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        let p = core::mem::take(&mut c.inner.path);
        let buf = unsafe { ctx_buf(c) };
        match mode {
            0 => c.inner.fill_any_path(buf, &p, false),
            1 => c.inner.fill_any_path(buf, &p, true),
            2 => c.inner.stroke_any_path(buf, &p, c.inner.state.line_width),
            3 => {
                c.inner.fill_any_path(buf, &p, false);
                c.inner.stroke_any_path(buf, &p, c.inner.state.line_width);
            }
            4 => {
                c.inner.fill_any_path(buf, &p, true);
                c.inner.stroke_any_path(buf, &p, c.inner.state.line_width);
            }
            _ => {}
        }
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextClip(ctx: Ref) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.clip(false);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextEOClip(ctx: Ref) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.clip(true);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextClipToRect(ctx: Ref, rect: Rect) {
    if let Some(c) = unsafe { ctx_mut(ctx) } {
        c.inner.clip_to_rect(rect);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextClipToMask(ctx: Ref, rect: Rect, mask: Ref) {
    if let (Some(c), false) = (unsafe { ctx_mut(ctx) }, mask.is_null()) {
        // SAFETY: valid CGImageRef.
        c.inner.clip_to_mask(rect, unsafe { &(*(mask as *const ImageObj)).img });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextGetClipBoundingBox(ctx: Ref) -> Rect {
    unsafe { ctx_mut(ctx).map_or(Rect::NULL, |c| c.inner.state.clip_box) }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextDrawImage(ctx: Ref, rect: Rect, image: Ref) {
    if let (Some(c), false) = (unsafe { ctx_mut(ctx) }, image.is_null()) {
        let buf = unsafe { ctx_buf(c) };
        // SAFETY: valid CGImageRef.
        c.inner.draw_image(buf, rect, unsafe { &(*(image as *const ImageObj)).img });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn CGContextDrawLinearGradient(ctx: Ref, gradient: Ref, start: Point, end: Point, options: u32) {
    if let (Some(c), false) = (unsafe { ctx_mut(ctx) }, gradient.is_null()) {
        let buf = unsafe { ctx_buf(c) };
        // SAFETY: valid CGGradientRef.
        c.inner.draw_linear_gradient(buf, unsafe { &(*(gradient as *const GradientObj)).grad }, start, end, options);
    }
}
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn CGContextDrawRadialGradient(
    ctx: Ref,
    gradient: Ref,
    start_center: Point,
    start_radius: f64,
    end_center: Point,
    end_radius: f64,
    options: u32,
) {
    if let (Some(c), false) = (unsafe { ctx_mut(ctx) }, gradient.is_null()) {
        let buf = unsafe { ctx_buf(c) };
        // SAFETY: valid CGGradientRef.
        c.inner.draw_radial_gradient(
            buf,
            unsafe { &(*(gradient as *const GradientObj)).grad },
            start_center,
            start_radius,
            end_center,
            end_radius,
            options,
        );
    }
}
