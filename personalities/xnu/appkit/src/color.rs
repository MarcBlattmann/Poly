//! Full `NSColor`, `NSColorSpace`, and `NSFont` Objective-C methods for AppKit.

use crate::{
    DATA_CS_CAL_RGB, Entry, List, NSCOLORSPACE_CLASS, NSFONT_CLASS, NSFONTDESCRIPTOR_CLASS, NSFONTMANAGER_CLASS,
    Shared, alloc_obj, lock, make_color, menu, objc_getClass, objc_msgSend, objc_retain, sel_registerName,
};
use alloc::string::String;
use core::ffi::c_void;
use core::sync::atomic::{AtomicUsize, Ordering};
use poly_appkit::color::{Color, SystemColor};
use poly_appkit::font::{
    FONT_WEIGHT_BLACK, FONT_WEIGHT_BOLD, FONT_WEIGHT_HEAVY, FONT_WEIGHT_LIGHT, FONT_WEIGHT_MEDIUM, FONT_WEIGHT_REGULAR,
    FONT_WEIGHT_SEMIBOLD, Font, LABEL_FONT_SIZE, SMALL_SYSTEM_FONT_SIZE, SYSTEM_FONT_SIZE,
};
use poly_appkit::geometry::{Rect, Size};
use poly_appkit::view::ControlSize;

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const u8) -> *mut c_void;
}

static CG_COLOR_CREATE_FN: AtomicUsize = AtomicUsize::new(0);
static CG_CS_CREATE_NAME_FN: AtomicUsize = AtomicUsize::new(0);
static CG_CS_SRGB_KEY: AtomicUsize = AtomicUsize::new(0);
static CG_CTX_SET_FILL_FN: AtomicUsize = AtomicUsize::new(0);
static CG_CTX_SET_STROKE_FN: AtomicUsize = AtomicUsize::new(0);

static CUR_FILL_R: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static CUR_FILL_G: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static CUR_FILL_B: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static CUR_FILL_A: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0x3ff0_0000_0000_0000); // 1.0

pub(crate) fn current_fill_rgba() -> (f64, f64, f64, f64) {
    (
        f64::from_bits(CUR_FILL_R.load(Ordering::Acquire)),
        f64::from_bits(CUR_FILL_G.load(Ordering::Acquire)),
        f64::from_bits(CUR_FILL_B.load(Ordering::Acquire)),
        f64::from_bits(CUR_FILL_A.load(Ordering::Acquire)),
    )
}

pub(crate) fn color_rgba_of(obj: u64) -> (f64, f64, f64, f64) {
    color_rgba(obj)
}

fn cg_srgb_color_space() -> *const c_void {
    let mut fptr = CG_CS_CREATE_NAME_FN.load(Ordering::Acquire);
    let mut kptr = CG_CS_SRGB_KEY.load(Ordering::Acquire);
    if fptr == 0 || kptr == 0 {
        // SAFETY: RTLD_DEFAULT (-2) looks up already-loaded CoreGraphics symbols.
        unsafe {
            if fptr == 0 {
                fptr = dlsym((-2isize) as *mut c_void, c"CGColorSpaceCreateWithName".as_ptr().cast()) as usize;
                if fptr != 0 {
                    CG_CS_CREATE_NAME_FN.store(fptr, Ordering::Release);
                }
            }
            if kptr == 0 {
                kptr = dlsym((-2isize) as *mut c_void, c"kCGColorSpaceSRGB".as_ptr().cast()) as usize;
                if kptr != 0 {
                    CG_CS_SRGB_KEY.store(kptr, Ordering::Release);
                }
            }
        }
    }
    if fptr == 0 || kptr == 0 {
        return core::ptr::null();
    }
    // SAFETY: `kCGColorSpaceSRGB` is a `CFStringRef` global; `CGColorSpaceCreateWithName` returns an immortal singleton.
    unsafe {
        let key = *(kptr as *const *const c_void);
        let f: extern "C" fn(*const c_void) -> *const c_void = core::mem::transmute(fptr);
        f(key)
    }
}

fn cg_color_create_generic_rgb(r: f64, g: f64, b: f64, a: f64) -> *const c_void {
    let mut ptr = CG_COLOR_CREATE_FN.load(Ordering::Acquire);
    if ptr == 0 {
        // SAFETY: RTLD_DEFAULT (-2) looks up an already-loaded CoreGraphics symbol.
        ptr = unsafe { dlsym((-2isize) as *mut c_void, c"CGColorCreateGenericRGB".as_ptr().cast()) as usize };
        if ptr != 0 {
            CG_COLOR_CREATE_FN.store(ptr, Ordering::Release);
        }
    }
    if ptr == 0 {
        return core::ptr::null();
    }
    // SAFETY: `CGColorCreateGenericRGB` has signature `extern "C" fn(f64, f64, f64, f64) -> *const c_void`.
    let f: extern "C" fn(f64, f64, f64, f64) -> *const c_void = unsafe { core::mem::transmute(ptr) };
    f(r, g, b, a)
}

fn color_rgba(obj: u64) -> (f64, f64, f64, f64) {
    let c = lock().colors.get(&obj).copied().unwrap_or(Color::BLACK);
    match c {
        Color::Rgba { r, g, b, a, .. } => (r, g, b, a),
        Color::Gray { white, a } => (white, white, white, a),
        Color::Catalog(sc) => {
            let (r, g, b, a) = sc.resolve_rgba8(false);
            (f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0, f64::from(a) / 255.0)
        }
    }
}

fn make_sys(sc: SystemColor) -> u64 {
    let (r, g, b, a) = sc.resolve_rgba8(false);
    make_color(Color::srgb(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0, f64::from(a) / 255.0))
}

extern "C" fn c_srgb(_cls: u64, _cmd: u64, r: f64, g: f64, b: f64, a: f64) -> u64 {
    make_color(Color::srgb(r, g, b, a))
}
extern "C" fn c_white_alpha(_cls: u64, _cmd: u64, w: f64, a: f64) -> u64 {
    make_color(Color::srgb(w, w, w, a))
}
extern "C" fn c_catalog(_cls: u64, _cmd: u64, _cat: u64, name: u64) -> u64 {
    let s = crate::ax::cfstring_to_rust(name as *const c_void).unwrap_or_default();
    let sc = match s.as_str() {
        "labelColor" => SystemColor::Label,
        "secondaryLabelColor" | "tertiaryLabelColor" | "quaternaryLabelColor" => SystemColor::SecondaryLabel,
        "controlTextColor" => SystemColor::ControlText,
        "disabledControlTextColor" => SystemColor::DisabledControlText,
        "placeholderTextColor" => SystemColor::PlaceholderText,
        "separatorColor" => SystemColor::Separator,
        "windowBackgroundColor" | "underPageBackgroundColor" => SystemColor::WindowBackground,
        "textBackgroundColor" => SystemColor::TextBackground,
        "controlBackgroundColor" => SystemColor::ControlBackground,
        "controlAccentColor" | "keyboardFocusIndicatorColor" => SystemColor::ControlAccent,
        "selectedTextBackgroundColor" | "selectedContentBackgroundColor" => SystemColor::SelectedTextBackground,
        "linkColor" => SystemColor::Link,
        "gridColor" => SystemColor::Grid,
        "shadowColor" => SystemColor::Shadow,
        _ => SystemColor::ControlBackground,
    };
    make_sys(sc)
}
extern "C" fn c_cgcolor(_cls: u64, _cmd: u64, _cg: u64) -> u64 {
    make_color(Color::BLACK)
}
extern "C" fn c_black(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::BLACK)
}
extern "C" fn c_white(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::WHITE)
}
extern "C" fn c_clear(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::CLEAR)
}
extern "C" fn c_gray(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::srgb(0.5, 0.5, 0.5, 1.0))
}
extern "C" fn c_dark_gray(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::srgb(0.33, 0.33, 0.33, 1.0))
}
extern "C" fn c_light_gray(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::srgb(0.67, 0.67, 0.67, 1.0))
}
extern "C" fn c_red(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::RED)
}
extern "C" fn c_green(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::GREEN)
}
extern "C" fn c_blue(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::BLUE)
}
extern "C" fn c_yellow(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::srgb(1.0, 1.0, 0.0, 1.0))
}
extern "C" fn c_orange(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::srgb(1.0, 0.5, 0.0, 1.0))
}
extern "C" fn c_purple(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::srgb(0.5, 0.0, 0.5, 1.0))
}
extern "C" fn c_cyan(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::srgb(0.0, 1.0, 1.0, 1.0))
}
extern "C" fn c_magenta(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::srgb(1.0, 0.0, 1.0, 1.0))
}
extern "C" fn c_brown(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::srgb(0.6, 0.4, 0.2, 1.0))
}
extern "C" fn c_label(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::Label)
}
extern "C" fn c_sec_label(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::SecondaryLabel)
}
extern "C" fn c_ctrl_text(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::ControlText)
}
extern "C" fn c_disabled_text(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::DisabledControlText)
}
extern "C" fn c_placeholder(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::PlaceholderText)
}
extern "C" fn c_separator(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::Separator)
}
extern "C" fn c_win_bg(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::WindowBackground)
}
extern "C" fn c_text_bg(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::TextBackground)
}
extern "C" fn c_ctrl_bg(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::ControlBackground)
}
extern "C" fn c_accent(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::ControlAccent)
}
extern "C" fn c_sel_text_bg(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::SelectedTextBackground)
}
extern "C" fn c_link(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::Link)
}
extern "C" fn c_grid(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::Grid)
}
extern "C" fn c_shadow(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::Shadow)
}
extern "C" fn c_sys_red(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::SystemRed)
}
extern "C" fn c_sys_blue(_cls: u64, _cmd: u64) -> u64 {
    make_sys(SystemColor::SystemBlue)
}
extern "C" fn c_alternating(_cls: u64, _cmd: u64) -> u64 {
    let a = make_color(Color::WHITE);
    let b = make_color(Color::srgb(0.96, 0.96, 0.96, 1.0));
    menu::make_array(&[a, b])
}
extern "C" fn c_control_tint(_cls: u64, _cmd: u64) -> u64 {
    1 // NSBlueControlTint
}

// NSColor instance methods
extern "C" fn i_using_space(this: u64, _cmd: u64, _space: u64) -> u64 {
    this
}
extern "C" fn i_using_type(this: u64, _cmd: u64, _ty: i64) -> u64 {
    this
}
extern "C" fn i_color_space(_this: u64, _cmd: u64) -> u64 {
    cs_srgb(0, 0)
}
extern "C" fn i_color_space_name(_this: u64, _cmd: u64) -> u64 {
    (&raw const DATA_CS_CAL_RGB) as u64
}
extern "C" fn i_get_rgba(this: u64, _cmd: u64, rp: *mut f64, gp: *mut f64, bp: *mut f64, ap: *mut f64) {
    let (r, g, b, a) = color_rgba(this);
    // SAFETY: caller passes optional writable `CGFloat*` out pointers.
    unsafe {
        if !rp.is_null() {
            *rp = r;
        }
        if !gp.is_null() {
            *gp = g;
        }
        if !bp.is_null() {
            *bp = b;
        }
        if !ap.is_null() {
            *ap = a;
        }
    }
}
extern "C" fn i_red(this: u64, _cmd: u64) -> f64 {
    color_rgba(this).0
}
extern "C" fn i_green(this: u64, _cmd: u64) -> f64 {
    color_rgba(this).1
}
extern "C" fn i_blue(this: u64, _cmd: u64) -> f64 {
    color_rgba(this).2
}
extern "C" fn i_alpha(this: u64, _cmd: u64) -> f64 {
    color_rgba(this).3
}
extern "C" fn i_with_alpha(this: u64, _cmd: u64, alpha: f64) -> u64 {
    let (r, g, b, _) = color_rgba(this);
    make_color(Color::srgb(r, g, b, alpha))
}
extern "C" fn i_blended(this: u64, _cmd: u64, frac: f64, other: u64) -> u64 {
    let (r1, g1, b1, a1) = color_rgba(this);
    let (r2, g2, b2, a2) = color_rgba(other);
    let f = frac.clamp(0.0, 1.0);
    make_color(Color::srgb(r1 + (r2 - r1) * f, g1 + (g2 - g1) * f, b1 + (b2 - b1) * f, a1 + (a2 - a1) * f))
}
extern "C" fn i_cgcolor(this: u64, _cmd: u64) -> u64 {
    let (r, g, b, a) = color_rgba(this);
    cg_color_create_generic_rgb(r, g, b, a) as u64
}
extern "C" fn i_num_components(_this: u64, _cmd: u64) -> i64 {
    4
}
extern "C" fn i_get_components(this: u64, _cmd: u64, out: *mut f64) {
    if out.is_null() {
        return;
    }
    let (r, g, b, a) = color_rgba(this);
    // SAFETY: caller provides buffer for `numberOfComponents` (4) `CGFloat`s.
    unsafe {
        *out.add(0) = r;
        *out.add(1) = g;
        *out.add(2) = b;
        *out.add(3) = a;
    }
}
extern "C" fn i_type(_this: u64, _cmd: u64) -> i64 {
    0
}
extern "C" fn i_copy(this: u64, _cmd: u64, _zone: u64) -> u64 {
    // SAFETY: `copyWithZone:` returns a +1 retained object.
    unsafe { objc_retain(this) }
}
fn apply_cg_fill(r: f64, g: f64, b: f64, a: f64) {
    CUR_FILL_R.store(r.to_bits(), Ordering::Release);
    CUR_FILL_G.store(g.to_bits(), Ordering::Release);
    CUR_FILL_B.store(b.to_bits(), Ordering::Release);
    CUR_FILL_A.store(a.to_bits(), Ordering::Release);
    let ctx = crate::ui::current_cg_context();
    if ctx.is_null() {
        return;
    }
    let mut ptr = CG_CTX_SET_FILL_FN.load(Ordering::Acquire);
    if ptr == 0 {
        // SAFETY: RTLD_DEFAULT (-2) looks up already-loaded CoreGraphics symbol.
        ptr = unsafe { dlsym((-2isize) as *mut c_void, c"CGContextSetRGBFillColor".as_ptr().cast()) as usize };
        if ptr != 0 {
            CG_CTX_SET_FILL_FN.store(ptr, Ordering::Release);
        }
    }
    if ptr != 0 {
        // SAFETY: `CGContextSetRGBFillColor` takes `(CGContextRef, f64, f64, f64, f64)`.
        let f: extern "C" fn(*const c_void, f64, f64, f64, f64) = unsafe { core::mem::transmute(ptr) };
        f(ctx, r, g, b, a);
    }
}

fn apply_cg_stroke(r: f64, g: f64, b: f64, a: f64) {
    let ctx = crate::ui::current_cg_context();
    if ctx.is_null() {
        return;
    }
    let mut ptr = CG_CTX_SET_STROKE_FN.load(Ordering::Acquire);
    if ptr == 0 {
        // SAFETY: RTLD_DEFAULT (-2) looks up already-loaded CoreGraphics symbol.
        ptr = unsafe { dlsym((-2isize) as *mut c_void, c"CGContextSetRGBStrokeColor".as_ptr().cast()) as usize };
        if ptr != 0 {
            CG_CTX_SET_STROKE_FN.store(ptr, Ordering::Release);
        }
    }
    if ptr != 0 {
        // SAFETY: `CGContextSetRGBStrokeColor` takes `(CGContextRef, f64, f64, f64, f64)`.
        let f: extern "C" fn(*const c_void, f64, f64, f64, f64) = unsafe { core::mem::transmute(ptr) };
        f(ctx, r, g, b, a);
    }
}

extern "C" fn i_set(this: u64, _cmd: u64) {
    let (r, g, b, a) = color_rgba(this);
    apply_cg_fill(r, g, b, a);
    apply_cg_stroke(r, g, b, a);
}
extern "C" fn i_set_fill(this: u64, _cmd: u64) {
    let (r, g, b, a) = color_rgba(this);
    apply_cg_fill(r, g, b, a);
}
extern "C" fn i_set_stroke(this: u64, _cmd: u64) {
    let (r, g, b, a) = color_rgba(this);
    apply_cg_stroke(r, g, b, a);
}

// NSColorSpace
extern "C" fn cs_srgb(_cls: u64, _cmd: u64) -> u64 {
    let obj = alloc_obj(&NSCOLORSPACE_CLASS.0);
    // SAFETY: autorelease allocated NSColorSpace.
    unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
}
extern "C" fn cs_cg_color_space(_this: u64, _cmd: u64) -> u64 {
    cg_srgb_color_space() as u64
}
extern "C" fn cs_model(_this: u64, _cmd: u64) -> i64 {
    1 // NSColorSpaceModelRGB
}
extern "C" fn cs_num_components(_this: u64, _cmd: u64) -> i64 {
    3
}
extern "C" fn cs_localized_name(_this: u64, _cmd: u64) -> u64 {
    crate::ax::rust_to_cfstring("sRGB IEC61966-2.1") as u64
}
extern "C" fn cs_icc_data(_this: u64, _cmd: u64) -> u64 {
    0
}
extern "C" fn cs_init_with_cg(this: u64, _cmd: u64, _cg: u64) -> u64 {
    this
}

// NSFont & NSFontDescriptor

/// Stored descriptor state for `NSFontDescriptor` instances.
#[derive(Clone, Debug)]
pub(crate) struct FontDesc {
    pub font_name: String,
    pub family_name: String,
    pub point_size: f64,
    pub weight: f64,
    pub symbolic_traits: u32,
    pub fixed_pitch: bool,
}

impl Default for FontDesc {
    fn default() -> Self {
        Self {
            font_name: String::from(".AppleSystemUIFont"),
            family_name: String::from(".AppleSystemUIFont"),
            point_size: SYSTEM_FONT_SIZE,
            weight: FONT_WEIGHT_REGULAR,
            symbolic_traits: 0,
            fixed_pitch: false,
        }
    }
}

const TRAIT_ITALIC: u32 = 1 << 0;
const TRAIT_BOLD: u32 = 1 << 1;
const TRAIT_MONOSPACE: u32 = 1 << 10;

fn font_from_name_and_size(name: &str, size: f64) -> Font {
    let pt = if size > 0.0 && size.is_finite() { size } else { 12.0 };
    if name.is_empty() || name.starts_with(".AppleSystemUIFont") || name.starts_with(".SFNS") {
        let lower = name.to_ascii_lowercase();
        let mono = lower.contains("mono");
        let weight = if lower.contains("black") {
            FONT_WEIGHT_BLACK
        } else if lower.contains("heavy") {
            FONT_WEIGHT_HEAVY
        } else if lower.contains("bold") {
            FONT_WEIGHT_BOLD
        } else if lower.contains("demi") || lower.contains("semibold") {
            FONT_WEIGHT_SEMIBOLD
        } else if lower.contains("medium") {
            FONT_WEIGHT_MEDIUM
        } else if lower.contains("light") || lower.contains("thin") {
            FONT_WEIGHT_LIGHT
        } else {
            FONT_WEIGHT_REGULAR
        };
        if mono {
            return Font::monospaced_system_font(pt, weight);
        }
        return Font::system_font_with_weight(pt, weight);
    }
    let lower = name.to_ascii_lowercase();
    let fixed_pitch = lower.contains("mono") || lower.contains("courier") || lower.contains("menlo");
    let weight = if lower.contains("black") {
        FONT_WEIGHT_BLACK
    } else if lower.contains("heavy") {
        FONT_WEIGHT_HEAVY
    } else if lower.contains("bold") {
        FONT_WEIGHT_BOLD
    } else if lower.contains("semibold") || lower.contains("demi") {
        FONT_WEIGHT_SEMIBOLD
    } else if lower.contains("medium") {
        FONT_WEIGHT_MEDIUM
    } else if lower.contains("light") || lower.contains("thin") {
        FONT_WEIGHT_LIGHT
    } else {
        FONT_WEIGHT_REGULAR
    };
    let italic_angle = if lower.contains("italic") || lower.contains("oblique") { -12.0 } else { 0.0 };
    let family = name.split('-').next().unwrap_or(name);
    Font {
        font_name: String::from(name),
        family_name: String::from(family),
        display_name: String::from(name),
        point_size: pt,
        weight,
        fixed_pitch,
        italic_angle,
    }
}

fn desc_from_font(f: &Font) -> FontDesc {
    let mut traits = 0u32;
    if f.weight >= FONT_WEIGHT_SEMIBOLD {
        traits |= TRAIT_BOLD;
    }
    if f.italic_angle != 0.0 {
        traits |= TRAIT_ITALIC;
    }
    if f.fixed_pitch {
        traits |= TRAIT_MONOSPACE;
    }
    FontDesc {
        font_name: f.font_name.clone(),
        family_name: f.family_name.clone(),
        point_size: f.point_size,
        weight: f.weight,
        symbolic_traits: traits,
        fixed_pitch: f.fixed_pitch,
    }
}

fn font_from_desc(d: &FontDesc, size_override: f64) -> Font {
    let pt = if size_override > 0.0 && size_override.is_finite() {
        size_override
    } else if d.point_size > 0.0 && d.point_size.is_finite() {
        d.point_size
    } else {
        SYSTEM_FONT_SIZE
    };
    let mut f = font_from_name_and_size(&d.font_name, pt);
    if !d.family_name.is_empty() {
        f.family_name = d.family_name.clone();
    }
    if (d.symbolic_traits & TRAIT_BOLD) != 0 && f.weight < FONT_WEIGHT_BOLD {
        f.weight = FONT_WEIGHT_BOLD;
        if f.family_name == ".AppleSystemUIFont" {
            f.font_name = String::from(".AppleSystemUIFontBold");
        }
    } else if d.weight != 0.0 {
        f.weight = d.weight;
    }
    if (d.symbolic_traits & TRAIT_ITALIC) != 0 {
        f.italic_angle = -12.0;
    }
    if (d.symbolic_traits & TRAIT_MONOSPACE) != 0 || d.fixed_pitch {
        f.fixed_pitch = true;
    }
    f
}

fn make_font_obj(font: Font) -> u64 {
    let obj = alloc_obj(&NSFONT_CLASS.0);
    if obj != 0 {
        lock().fonts.insert(obj, font);
        // SAFETY: autorelease allocated NSFont.
        unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
    } else {
        0
    }
}

fn make_desc_obj(desc: FontDesc) -> u64 {
    let obj = alloc_obj(&NSFONTDESCRIPTOR_CLASS.0);
    if obj != 0 {
        lock().font_descriptors.insert(obj, desc);
        // SAFETY: autorelease allocated NSFontDescriptor.
        unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
    } else {
        0
    }
}

fn font_of(this: u64) -> Font {
    if let Some(f) = lock().fonts.get(&this).cloned() {
        return f;
    }
    Font::system_font(SYSTEM_FONT_SIZE)
}

fn desc_of(this: u64) -> FontDesc {
    if let Some(d) = lock().font_descriptors.get(&this).cloned() {
        return d;
    }
    FontDesc::default()
}

fn apply_attrs_to_desc(desc: &mut FontDesc, attrs: u64) {
    if attrs == 0 {
        return;
    }
    // SAFETY: query optional NSDictionary entries via `objectForKey:`.
    unsafe {
        let sel_get = sel_registerName(c"objectForKey:".as_ptr().cast());
        let f_get: extern "C" fn(u64, u64, u64) -> u64 = core::mem::transmute(objc_msgSend as *const ());

        let k_name = crate::ax::rust_to_cfstring("NSFontNameAttribute") as u64;
        let v_name = f_get(attrs, sel_get, k_name);
        if let Some(s) = crate::ax::cfstring_to_rust(v_name as *const c_void)
            && !s.is_empty()
        {
            desc.font_name = s.clone();
            desc.family_name = String::from(s.split('-').next().unwrap_or(&s));
        }

        let k_fam = crate::ax::rust_to_cfstring("NSFontFamilyAttribute") as u64;
        let v_fam = f_get(attrs, sel_get, k_fam);
        if let Some(s) = crate::ax::cfstring_to_rust(v_fam as *const c_void)
            && !s.is_empty()
        {
            desc.family_name = s.clone();
            if v_name == 0 {
                desc.font_name = s;
            }
        }

        let k_sz = crate::ax::rust_to_cfstring("NSFontSizeAttribute") as u64;
        let v_sz = f_get(attrs, sel_get, k_sz);
        if v_sz != 0 {
            let sel_dbl = sel_registerName(c"doubleValue".as_ptr().cast());
            let f_dbl: extern "C" fn(u64, u64) -> f64 = core::mem::transmute(objc_msgSend as *const ());
            let sz = f_dbl(v_sz, sel_dbl);
            if sz > 0.0 && sz.is_finite() {
                desc.point_size = sz;
            }
        }

        let k_traits = crate::ax::rust_to_cfstring("NSFontTraitsAttribute") as u64;
        let v_traits = f_get(attrs, sel_get, k_traits);
        if v_traits != 0 {
            let k_sym = crate::ax::rust_to_cfstring("NSFontSymbolicTrait") as u64;
            let v_sym = f_get(v_traits, sel_get, k_sym);
            if v_sym != 0 {
                let sel_u32 = sel_registerName(c"unsignedIntValue".as_ptr().cast());
                let f_u32: extern "C" fn(u64, u64) -> u32 = core::mem::transmute(objc_msgSend as *const ());
                desc.symbolic_traits = f_u32(v_sym, sel_u32);
                if (desc.symbolic_traits & TRAIT_BOLD) != 0 && desc.weight < FONT_WEIGHT_BOLD {
                    desc.weight = FONT_WEIGHT_BOLD;
                }
                if (desc.symbolic_traits & TRAIT_MONOSPACE) != 0 {
                    desc.fixed_pitch = true;
                }
            }
            let k_wt = crate::ax::rust_to_cfstring("NSFontWeightTrait") as u64;
            let v_wt = f_get(v_traits, sel_get, k_wt);
            if v_wt != 0 {
                let sel_dbl = sel_registerName(c"doubleValue".as_ptr().cast());
                let f_dbl: extern "C" fn(u64, u64) -> f64 = core::mem::transmute(objc_msgSend as *const ());
                let wt = f_dbl(v_wt, sel_dbl);
                if wt.is_finite() {
                    desc.weight = wt;
                    if wt >= FONT_WEIGHT_SEMIBOLD {
                        desc.symbolic_traits |= TRAIT_BOLD;
                    }
                }
            }
        }
    }
}

extern "C" fn font_sys_size(_cls: u64, _cmd: u64) -> f64 {
    SYSTEM_FONT_SIZE
}
extern "C" fn font_small_sys_size(_cls: u64, _cmd: u64) -> f64 {
    SMALL_SYSTEM_FONT_SIZE
}
extern "C" fn font_label_size(_cls: u64, _cmd: u64) -> f64 {
    LABEL_FONT_SIZE
}
extern "C" fn font_of_size(_cls: u64, _cmd: u64, sz: f64) -> u64 {
    make_font_obj(Font::system_font(sz))
}
extern "C" fn font_bold_of_size(_cls: u64, _cmd: u64, sz: f64) -> u64 {
    make_font_obj(Font::bold_system_font(sz))
}
extern "C" fn font_of_size_weight(_cls: u64, _cmd: u64, sz: f64, w: f64) -> u64 {
    make_font_obj(Font::system_font_with_weight(sz, w))
}
extern "C" fn font_mono_of_size_weight(_cls: u64, _cmd: u64, sz: f64, w: f64) -> u64 {
    make_font_obj(Font::monospaced_system_font(sz, w))
}
extern "C" fn font_mono_digit_of_size_weight(_cls: u64, _cmd: u64, sz: f64, w: f64) -> u64 {
    make_font_obj(Font::monospaced_digit_system_font(sz, w))
}
extern "C" fn font_menu_of_size(_cls: u64, _cmd: u64, sz: f64) -> u64 {
    make_font_obj(Font::menu_font(sz))
}
extern "C" fn font_tooltip_of_size(_cls: u64, _cmd: u64, sz: f64) -> u64 {
    make_font_obj(Font::system_font(if sz <= 0.0 { SMALL_SYSTEM_FONT_SIZE } else { sz }))
}
extern "C" fn font_label_of_size(_cls: u64, _cmd: u64, sz: f64) -> u64 {
    make_font_obj(Font::system_font(if sz <= 0.0 { LABEL_FONT_SIZE } else { sz }))
}
extern "C" fn font_message_of_size(_cls: u64, _cmd: u64, sz: f64) -> u64 {
    make_font_obj(Font::message_font(sz))
}
extern "C" fn font_ctrl_content_of_size(_cls: u64, _cmd: u64, sz: f64) -> u64 {
    make_font_obj(Font::control_content_font(sz))
}
extern "C" fn font_user_of_size(_cls: u64, _cmd: u64, sz: f64) -> u64 {
    make_font_obj(Font::user_font(sz))
}
extern "C" fn font_user_fixed_of_size(_cls: u64, _cmd: u64, sz: f64) -> u64 {
    make_font_obj(Font::user_fixed_pitch_font(sz))
}
extern "C" fn font_titlebar_of_size(_cls: u64, _cmd: u64, sz: f64) -> u64 {
    make_font_obj(Font::title_bar_font(sz))
}
extern "C" fn font_with_name(_cls: u64, _cmd: u64, name: u64, sz: f64) -> u64 {
    let name_s = crate::ax::cfstring_to_rust(name as *const c_void).unwrap_or_default();
    make_font_obj(font_from_name_and_size(&name_s, sz))
}
extern "C" fn font_point_size(this: u64, _cmd: u64) -> f64 {
    font_of(this).point_size
}
extern "C" fn font_ascender(this: u64, _cmd: u64) -> f64 {
    font_of(this).ascender()
}
extern "C" fn font_descender(this: u64, _cmd: u64) -> f64 {
    font_of(this).descender()
}
extern "C" fn font_leading(this: u64, _cmd: u64) -> f64 {
    font_of(this).leading()
}
extern "C" fn font_xheight(this: u64, _cmd: u64) -> f64 {
    font_of(this).x_height()
}
extern "C" fn font_capheight(this: u64, _cmd: u64) -> f64 {
    font_of(this).cap_height()
}
extern "C" fn font_name(this: u64, _cmd: u64) -> u64 {
    crate::ax::rust_to_cfstring(&font_of(this).font_name) as u64
}
extern "C" fn font_family_name(this: u64, _cmd: u64) -> u64 {
    crate::ax::rust_to_cfstring(&font_of(this).family_name) as u64
}
extern "C" fn font_display_name(this: u64, _cmd: u64) -> u64 {
    crate::ax::rust_to_cfstring(&font_of(this).display_name) as u64
}
extern "C" fn font_descriptor(this: u64, _cmd: u64) -> u64 {
    make_desc_obj(desc_from_font(&font_of(this)))
}
extern "C" fn font_with_desc(_cls: u64, _cmd: u64, desc: u64, sz: f64) -> u64 {
    let d = desc_of(desc);
    make_font_obj(font_from_desc(&d, sz))
}
extern "C" fn font_sys_size_ctrl(_cls: u64, _cmd: u64, ctrl: u64) -> f64 {
    let cs = match ctrl {
        1 => ControlSize::Small,
        2 => ControlSize::Mini,
        3 => ControlSize::Large,
        _ => ControlSize::Regular,
    };
    Font::system_font_size_for_control_size(cs)
}
extern "C" fn font_bounding_rect(this: u64, _cmd: u64) -> Rect {
    font_of(this).bounding_rect_for_font()
}
extern "C" fn font_underline_pos(this: u64, _cmd: u64) -> f64 {
    -2.0 * (font_of(this).point_size / SYSTEM_FONT_SIZE)
}
extern "C" fn font_underline_thick(this: u64, _cmd: u64) -> f64 {
    (font_of(this).point_size / SYSTEM_FONT_SIZE).max(0.5)
}
extern "C" fn font_italic_angle(this: u64, _cmd: u64) -> f64 {
    font_of(this).italic_angle
}
extern "C" fn font_is_fixed(this: u64, _cmd: u64) -> i8 {
    i8::from(font_of(this).fixed_pitch)
}
extern "C" fn font_num_glyphs(_this: u64, _cmd: u64) -> u64 {
    256
}
extern "C" fn font_encoding(_this: u64, _cmd: u64) -> u64 {
    4 // NSUTF8StringEncoding
}
extern "C" fn font_advancement(this: u64, _cmd: u64, _glyph: u32) -> Size {
    let pt = font_of(this).point_size;
    Size::new(pt * (8.0 / SYSTEM_FONT_SIZE), 0.0)
}
extern "C" fn fd_with_name(_cls: u64, _cmd: u64, name: u64, sz: f64) -> u64 {
    let name_s = crate::ax::cfstring_to_rust(name as *const c_void).unwrap_or_default();
    let f = font_from_name_and_size(&name_s, sz);
    make_desc_obj(desc_from_font(&f))
}
extern "C" fn fd_with_attrs(_cls: u64, _cmd: u64, attrs: u64) -> u64 {
    let mut d = FontDesc::default();
    apply_attrs_to_desc(&mut d, attrs);
    make_desc_obj(d)
}
extern "C" fn fd_attrs(_this: u64, _cmd: u64) -> u64 {
    // SAFETY: returns an empty autoreleased `NSDictionary`.
    unsafe {
        let cls = objc_getClass(c"NSDictionary".as_ptr().cast());
        if cls != 0 { objc_msgSend(cls, sel_registerName(c"dictionary".as_ptr().cast())) } else { 0 }
    }
}
extern "C" fn fd_obj_for_key(this: u64, _cmd: u64, key: u64) -> u64 {
    let k = crate::ax::cfstring_to_rust(key as *const c_void).unwrap_or_default();
    let d = desc_of(this);
    match k.as_str() {
        "NSFontNameAttribute" => crate::ax::rust_to_cfstring(&d.font_name) as u64,
        "NSFontFamilyAttribute" => crate::ax::rust_to_cfstring(&d.family_name) as u64,
        "NSFontSizeAttribute" => {
            // SAFETY: construct autoreleased `NSNumber` for `point_size`.
            unsafe {
                let cls = objc_getClass(c"NSNumber".as_ptr().cast());
                if cls == 0 {
                    return 0;
                }
                let sel = sel_registerName(c"numberWithDouble:".as_ptr().cast());
                let f: extern "C" fn(u64, u64, f64) -> u64 = core::mem::transmute(objc_msgSend as *const ());
                f(cls, sel, d.point_size)
            }
        }
        _ => 0,
    }
}
extern "C" fn fd_postscript_name(this: u64, _cmd: u64) -> u64 {
    crate::ax::rust_to_cfstring(&desc_of(this).font_name) as u64
}
extern "C" fn fd_point_size(this: u64, _cmd: u64) -> f64 {
    desc_of(this).point_size
}
extern "C" fn fd_traits(this: u64, _cmd: u64) -> u32 {
    desc_of(this).symbolic_traits
}
extern "C" fn fd_adding_attrs(this: u64, _cmd: u64, attrs: u64) -> u64 {
    let mut d = desc_of(this);
    apply_attrs_to_desc(&mut d, attrs);
    make_desc_obj(d)
}
extern "C" fn fd_with_sym_traits(this: u64, _cmd: u64, traits: u32) -> u64 {
    let mut d = desc_of(this);
    d.symbolic_traits = traits;
    if (traits & TRAIT_BOLD) != 0 {
        d.weight = d.weight.max(FONT_WEIGHT_BOLD);
        if d.family_name == ".AppleSystemUIFont" {
            d.font_name = String::from(".AppleSystemUIFontBold");
        }
    } else if d.weight >= FONT_WEIGHT_BOLD {
        d.weight = FONT_WEIGHT_REGULAR;
        if d.family_name == ".AppleSystemUIFont" {
            d.font_name = String::from(".AppleSystemUIFont");
        }
    }
    if (traits & TRAIT_MONOSPACE) != 0 {
        d.fixed_pitch = true;
    }
    make_desc_obj(d)
}
extern "C" fn fd_derive_size(this: u64, _cmd: u64, sz: f64) -> u64 {
    let mut d = desc_of(this);
    if sz > 0.0 && sz.is_finite() {
        d.point_size = sz;
    }
    make_desc_obj(d)
}
extern "C" fn fd_derive_family(this: u64, _cmd: u64, fam: u64) -> u64 {
    let mut d = desc_of(this);
    if let Some(s) = crate::ax::cfstring_to_rust(fam as *const c_void)
        && !s.is_empty()
    {
        d.family_name = s.clone();
        d.font_name = s;
    }
    make_desc_obj(d)
}
extern "C" fn fd_derive_face(this: u64, _cmd: u64, face: u64) -> u64 {
    let mut d = desc_of(this);
    if let Some(s) = crate::ax::cfstring_to_rust(face as *const c_void) {
        let lower = s.to_ascii_lowercase();
        if lower.contains("bold") {
            d.weight = FONT_WEIGHT_BOLD;
            d.symbolic_traits |= TRAIT_BOLD;
        } else if lower.contains("regular") {
            d.weight = FONT_WEIGHT_REGULAR;
            d.symbolic_traits &= !TRAIT_BOLD;
        }
        if lower.contains("italic") || lower.contains("oblique") {
            d.symbolic_traits |= TRAIT_ITALIC;
        }
    }
    make_desc_obj(d)
}
extern "C" fn fm_shared(_cls: u64, _cmd: u64) -> u64 {
    let obj = alloc_obj(&NSFONTMANAGER_CLASS.0);
    // SAFETY: autorelease NSFontManager.
    unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
}
extern "C" fn fm_available(_this: u64, _cmd: u64) -> u64 {
    menu::make_array(&[])
}
extern "C" fn fm_available_1(_this: u64, _cmd: u64, _arg: u64) -> u64 {
    menu::make_array(&[])
}
extern "C" fn fm_convert_weight(_this: u64, _cmd: u64, up: i8, font: u64) -> u64 {
    let mut f = font_of(font);
    f.weight = if up != 0 { (f.weight + 0.2).min(FONT_WEIGHT_BLACK) } else { (f.weight - 0.2).max(FONT_WEIGHT_LIGHT) };
    if f.family_name == ".AppleSystemUIFont" {
        f = Font::system_font_with_weight(f.point_size, f.weight);
    }
    make_font_obj(f)
}
extern "C" fn fm_convert_to_have_trait(_this: u64, _cmd: u64, font: u64, trait_mask: u64) -> u64 {
    let mut f = font_of(font);
    if (trait_mask & 0x2) != 0 {
        // NSBoldFontMask
        f.weight = f.weight.max(FONT_WEIGHT_BOLD);
        if f.family_name == ".AppleSystemUIFont" {
            f = Font::bold_system_font(f.point_size);
        }
    }
    if (trait_mask & 0x1) != 0 {
        // NSItalicFontMask
        f.italic_angle = -12.0;
    }
    if (trait_mask & 0x400) != 0 {
        // NSFixedPitchFontMask
        f.fixed_pitch = true;
    }
    make_font_obj(f)
}
extern "C" fn fm_convert_to_not_have_trait(_this: u64, _cmd: u64, font: u64, trait_mask: u64) -> u64 {
    let mut f = font_of(font);
    if (trait_mask & 0x2) != 0 {
        f.weight = FONT_WEIGHT_REGULAR;
        if f.family_name == ".AppleSystemUIFont" {
            f = Font::system_font(f.point_size);
        }
    }
    if (trait_mask & 0x1) != 0 {
        f.italic_angle = 0.0;
    }
    make_font_obj(f)
}
extern "C" fn fm_convert_size(_this: u64, _cmd: u64, font: u64, sz: f64) -> u64 {
    let mut f = font_of(font);
    if sz > 0.0 && sz.is_finite() {
        f.point_size = sz;
    }
    make_font_obj(f)
}
extern "C" fn fm_weight(_this: u64, _cmd: u64, font: u64) -> i64 {
    let w = font_of(font).weight;
    if w >= FONT_WEIGHT_BLACK {
        11
    } else if w >= FONT_WEIGHT_HEAVY {
        10
    } else if w >= FONT_WEIGHT_BOLD {
        9
    } else if w >= FONT_WEIGHT_SEMIBOLD {
        8
    } else if w >= FONT_WEIGHT_MEDIUM {
        6
    } else if w <= FONT_WEIGHT_LIGHT {
        3
    } else {
        5
    }
}
extern "C" fn fm_traits(_this: u64, _cmd: u64, font: u64) -> u64 {
    let f = font_of(font);
    let mut t = 0u64;
    if f.weight >= FONT_WEIGHT_SEMIBOLD {
        t |= 0x2; // NSBoldFontMask
    }
    if f.italic_angle != 0.0 {
        t |= 0x1; // NSItalicFontMask
    }
    if f.fixed_pitch {
        t |= 0x400; // NSFixedPitchFontMask
    }
    t
}
extern "C" fn fm_font_with(_this: u64, _cmd: u64, fam: u64, traits: u64, weight: i64, sz: f64) -> u64 {
    let fam_s = crate::ax::cfstring_to_rust(fam as *const c_void).unwrap_or_default();
    let mut f = font_from_name_and_size(&fam_s, sz);
    if (traits & 0x2) != 0 || weight >= 8 {
        f.weight = FONT_WEIGHT_BOLD;
        if f.family_name == ".AppleSystemUIFont" {
            f = Font::bold_system_font(f.point_size);
        }
    }
    if (traits & 0x1) != 0 {
        f.italic_angle = -12.0;
    }
    if (traits & 0x400) != 0 {
        f.fixed_pitch = true;
    }
    make_font_obj(f)
}

macro_rules! m {
    ($name:literal, $types:literal, $f:expr) => {
        Entry { name: concat!($name, "\0").as_ptr(), types: concat!($types, "\0").as_ptr(), imp: $f as *const () }
    };
}

pub static NSCOLOR_CLS_METHODS: Shared<List<75>> = Shared(List {
    entsize: 24,
    count: 75,
    entries: [
        m!("colorWithSRGBRed:green:blue:alpha:", "@48@0:8d16d24d32d40", c_srgb),
        m!("colorWithRed:green:blue:alpha:", "@48@0:8d16d24d32d40", c_srgb),
        m!("colorWithCalibratedRed:green:blue:alpha:", "@48@0:8d16d24d32d40", c_srgb),
        m!("colorWithDeviceRed:green:blue:alpha:", "@48@0:8d16d24d32d40", c_srgb),
        m!("colorWithDisplayP3Red:green:blue:alpha:", "@48@0:8d16d24d32d40", c_srgb),
        m!("colorWithWhite:alpha:", "@32@0:8d16d24", c_white_alpha),
        m!("colorWithCalibratedWhite:alpha:", "@32@0:8d16d24", c_white_alpha),
        m!("colorWithDeviceWhite:alpha:", "@32@0:8d16d24", c_white_alpha),
        m!("colorWithGenericGamma22White:alpha:", "@32@0:8d16d24", c_white_alpha),
        m!("colorWithCatalogName:colorName:", "@32@0:8@16@24", c_catalog),
        m!("colorWithCGColor:", "@24@0:8^{CGColor=}16", c_cgcolor),
        m!("blackColor", "@16@0:8", c_black),
        m!("whiteColor", "@16@0:8", c_white),
        m!("clearColor", "@16@0:8", c_clear),
        m!("grayColor", "@16@0:8", c_gray),
        m!("darkGrayColor", "@16@0:8", c_dark_gray),
        m!("lightGrayColor", "@16@0:8", c_light_gray),
        m!("redColor", "@16@0:8", c_red),
        m!("greenColor", "@16@0:8", c_green),
        m!("blueColor", "@16@0:8", c_blue),
        m!("yellowColor", "@16@0:8", c_yellow),
        m!("orangeColor", "@16@0:8", c_orange),
        m!("purpleColor", "@16@0:8", c_purple),
        m!("cyanColor", "@16@0:8", c_cyan),
        m!("magentaColor", "@16@0:8", c_magenta),
        m!("brownColor", "@16@0:8", c_brown),
        m!("labelColor", "@16@0:8", c_label),
        m!("secondaryLabelColor", "@16@0:8", c_sec_label),
        m!("tertiaryLabelColor", "@16@0:8", c_sec_label),
        m!("quaternaryLabelColor", "@16@0:8", c_sec_label),
        m!("linkColor", "@16@0:8", c_link),
        m!("placeholderTextColor", "@16@0:8", c_placeholder),
        m!("windowFrameTextColor", "@16@0:8", c_label),
        m!("selectedMenuItemTextColor", "@16@0:8", c_white),
        m!("alternateSelectedControlTextColor", "@16@0:8", c_white),
        m!("headerTextColor", "@16@0:8", c_label),
        m!("separatorColor", "@16@0:8", c_separator),
        m!("gridColor", "@16@0:8", c_grid),
        m!("windowBackgroundColor", "@16@0:8", c_win_bg),
        m!("underPageBackgroundColor", "@16@0:8", c_win_bg),
        m!("controlBackgroundColor", "@16@0:8", c_ctrl_bg),
        m!("selectedContentBackgroundColor", "@16@0:8", c_accent),
        m!("unemphasizedSelectedContentBackgroundColor", "@16@0:8", c_light_gray),
        m!("alternatingContentBackgroundColors", "@16@0:8", c_alternating),
        m!("controlAlternatingRowBackgroundColors", "@16@0:8", c_alternating),
        m!("findHighlightColor", "@16@0:8", c_yellow),
        m!("textColor", "@16@0:8", c_label),
        m!("textBackgroundColor", "@16@0:8", c_text_bg),
        m!("selectedTextColor", "@16@0:8", c_label),
        m!("selectedTextBackgroundColor", "@16@0:8", c_sel_text_bg),
        m!("unemphasizedSelectedTextBackgroundColor", "@16@0:8", c_light_gray),
        m!("unemphasizedSelectedTextColor", "@16@0:8", c_label),
        m!("controlColor", "@16@0:8", c_ctrl_bg),
        m!("controlTextColor", "@16@0:8", c_ctrl_text),
        m!("disabledControlTextColor", "@16@0:8", c_disabled_text),
        m!("selectedControlColor", "@16@0:8", c_sel_text_bg),
        m!("selectedControlTextColor", "@16@0:8", c_ctrl_text),
        m!("controlAccentColor", "@16@0:8", c_accent),
        m!("keyboardFocusIndicatorColor", "@16@0:8", c_accent),
        m!("highlightColor", "@16@0:8", c_white),
        m!("shadowColor", "@16@0:8", c_shadow),
        m!("scrollBarColor", "@16@0:8", c_light_gray),
        m!("knobColor", "@16@0:8", c_gray),
        m!("selectedKnobColor", "@16@0:8", c_dark_gray),
        m!("systemBlueColor", "@16@0:8", c_sys_blue),
        m!("systemRedColor", "@16@0:8", c_sys_red),
        m!("systemGreenColor", "@16@0:8", c_green),
        m!("systemOrangeColor", "@16@0:8", c_orange),
        m!("systemYellowColor", "@16@0:8", c_yellow),
        m!("systemPurpleColor", "@16@0:8", c_purple),
        m!("systemPinkColor", "@16@0:8", c_sys_red),
        m!("systemTealColor", "@16@0:8", c_cyan),
        m!("systemIndigoColor", "@16@0:8", c_sys_blue),
        m!("systemGrayColor", "@16@0:8", c_gray),
        m!("currentControlTint", "Q16@0:8", c_control_tint),
    ],
});

pub static NSCOLOR_INST_METHODS: Shared<List<21>> = Shared(List {
    entsize: 24,
    count: 21,
    entries: [
        m!("colorUsingColorSpace:", "@24@0:8@16", i_using_space),
        m!("colorUsingColorSpaceName:", "@24@0:8@16", i_using_space),
        m!("colorUsingType:", "@24@0:8q16", i_using_type),
        m!("colorSpace", "@16@0:8", i_color_space),
        m!("colorSpaceName", "@16@0:8", i_color_space_name),
        m!("getRed:green:blue:alpha:", "v48@0:8^d16^d24^d32^d40", i_get_rgba),
        m!("redComponent", "d16@0:8", i_red),
        m!("greenComponent", "d16@0:8", i_green),
        m!("blueComponent", "d16@0:8", i_blue),
        m!("alphaComponent", "d16@0:8", i_alpha),
        m!("whiteComponent", "d16@0:8", i_red),
        m!("colorWithAlphaComponent:", "@24@0:8d16", i_with_alpha),
        m!("blendedColorWithFraction:ofColor:", "@32@0:8d16@24", i_blended),
        m!("CGColor", "^{CGColor=}16@0:8", i_cgcolor),
        m!("numberOfComponents", "q16@0:8", i_num_components),
        m!("getComponents:", "v24@0:8^d16", i_get_components),
        m!("type", "q16@0:8", i_type),
        m!("copyWithZone:", "@24@0:8^{_NSZone=}16", i_copy),
        m!("set", "v16@0:8", i_set),
        m!("setFill", "v16@0:8", i_set_fill),
        m!("setStroke", "v16@0:8", i_set_stroke),
    ],
});

pub static NSCOLORSPACE_CLS_METHODS: Shared<List<7>> = Shared(List {
    entsize: 24,
    count: 7,
    entries: [
        m!("sRGBColorSpace", "@16@0:8", cs_srgb),
        m!("genericRGBColorSpace", "@16@0:8", cs_srgb),
        m!("deviceRGBColorSpace", "@16@0:8", cs_srgb),
        m!("displayP3ColorSpace", "@16@0:8", cs_srgb),
        m!("extendedSRGBColorSpace", "@16@0:8", cs_srgb),
        m!("genericGrayColorSpace", "@16@0:8", cs_srgb),
        m!("deviceGrayColorSpace", "@16@0:8", cs_srgb),
    ],
});

pub static NSCOLORSPACE_INST_METHODS: Shared<List<7>> = Shared(List {
    entsize: 24,
    count: 7,
    entries: [
        m!("CGColorSpace", "^{CGColorSpace=}16@0:8", cs_cg_color_space),
        m!("colorSpaceModel", "q16@0:8", cs_model),
        m!("numberOfColorComponents", "q16@0:8", cs_num_components),
        m!("localizedName", "@16@0:8", cs_localized_name),
        m!("ICCProfileData", "@16@0:8", cs_icc_data),
        m!("initWithCGColorSpace:", "@24@0:8^{CGColorSpace=}16", cs_init_with_cg),
        m!("copyWithZone:", "@24@0:8^{_NSZone=}16", i_copy),
    ],
});

pub static NSFONT_CLS_METHODS: Shared<List<20>> = Shared(List {
    entsize: 24,
    count: 20,
    entries: [
        m!("systemFontSize", "d16@0:8", font_sys_size),
        m!("smallSystemFontSize", "d16@0:8", font_small_sys_size),
        m!("labelFontSize", "d16@0:8", font_label_size),
        m!("systemFontSizeForControlSize:", "d24@0:8Q16", font_sys_size_ctrl),
        m!("systemFontOfSize:", "@24@0:8d16", font_of_size),
        m!("boldSystemFontOfSize:", "@24@0:8d16", font_bold_of_size),
        m!("systemFontOfSize:weight:", "@32@0:8d16d24", font_of_size_weight),
        m!("monospacedSystemFontOfSize:weight:", "@32@0:8d16d24", font_mono_of_size_weight),
        m!("monospacedDigitSystemFontOfSize:weight:", "@32@0:8d16d24", font_mono_digit_of_size_weight),
        m!("menuFontOfSize:", "@24@0:8d16", font_menu_of_size),
        m!("menuBarFontOfSize:", "@24@0:8d16", font_menu_of_size),
        m!("toolTipsFontOfSize:", "@24@0:8d16", font_tooltip_of_size),
        m!("labelFontOfSize:", "@24@0:8d16", font_label_of_size),
        m!("messageFontOfSize:", "@24@0:8d16", font_message_of_size),
        m!("controlContentFontOfSize:", "@24@0:8d16", font_ctrl_content_of_size),
        m!("userFontOfSize:", "@24@0:8d16", font_user_of_size),
        m!("userFixedPitchFontOfSize:", "@24@0:8d16", font_user_fixed_of_size),
        m!("titleBarFontOfSize:", "@24@0:8d16", font_titlebar_of_size),
        m!("fontWithName:size:", "@32@0:8@16d24", font_with_name),
        m!("fontWithDescriptor:size:", "@32@0:8@16d24", font_with_desc),
    ],
});

pub static NSFONT_INST_METHODS: Shared<List<19>> = Shared(List {
    entsize: 24,
    count: 19,
    entries: [
        m!("fontName", "@16@0:8", font_name),
        m!("familyName", "@16@0:8", font_family_name),
        m!("displayName", "@16@0:8", font_display_name),
        m!("fontDescriptor", "@16@0:8", font_descriptor),
        m!("pointSize", "d16@0:8", font_point_size),
        m!("ascender", "d16@0:8", font_ascender),
        m!("descender", "d16@0:8", font_descender),
        m!("leading", "d16@0:8", font_leading),
        m!("xHeight", "d16@0:8", font_xheight),
        m!("capHeight", "d16@0:8", font_capheight),
        m!("boundingRectForFont", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", font_bounding_rect),
        m!("underlinePosition", "d16@0:8", font_underline_pos),
        m!("underlineThickness", "d16@0:8", font_underline_thick),
        m!("italicAngle", "d16@0:8", font_italic_angle),
        m!("isFixedPitch", "c16@0:8", font_is_fixed),
        m!("numberOfGlyphs", "Q16@0:8", font_num_glyphs),
        m!("mostCompatibleStringEncoding", "Q16@0:8", font_encoding),
        m!("advancementForGlyph:", "{CGSize=dd}20@0:8I16", font_advancement),
        m!("copyWithZone:", "@24@0:8^{_NSZone=}16", i_copy),
    ],
});

pub static NSFONTDESC_CLS_METHODS: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [
        m!("fontDescriptorWithName:size:", "@32@0:8@16d24", fd_with_name),
        m!("fontDescriptorWithFontAttributes:", "@24@0:8@16", fd_with_attrs),
    ],
});

pub static NSFONTDESC_INST_METHODS: Shared<List<11>> = Shared(List {
    entsize: 24,
    count: 11,
    entries: [
        m!("fontAttributes", "@16@0:8", fd_attrs),
        m!("objectForKey:", "@24@0:8@16", fd_obj_for_key),
        m!("postscriptName", "@16@0:8", fd_postscript_name),
        m!("pointSize", "d16@0:8", fd_point_size),
        m!("symbolicTraits", "I16@0:8", fd_traits),
        m!("fontDescriptorByAddingAttributes:", "@24@0:8@16", fd_adding_attrs),
        m!("fontDescriptorWithSymbolicTraits:", "@20@0:8I16", fd_with_sym_traits),
        m!("fontDescriptorWithSize:", "@24@0:8d16", fd_derive_size),
        m!("fontDescriptorWithFamily:", "@24@0:8@16", fd_derive_family),
        m!("fontDescriptorWithFace:", "@24@0:8@16", fd_derive_face),
        m!("copyWithZone:", "@24@0:8^{_NSZone=}16", i_copy),
    ],
});

pub static NSFONTMGR_CLS_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("sharedFontManager", "@16@0:8", fm_shared)] });

pub static NSFONTMGR_INST_METHODS: Shared<List<11>> = Shared(List {
    entsize: 24,
    count: 11,
    entries: [
        m!("availableFonts", "@16@0:8", fm_available),
        m!("availableFontFamilies", "@16@0:8", fm_available),
        m!("availableMembersOfFontFamily:", "@24@0:8@16", fm_available_1),
        m!("availableFontNamesWithTraits:", "@24@0:8Q16", fm_available_1),
        m!("convertFont:toHaveTrait:", "@32@0:8@16Q24", fm_convert_to_have_trait),
        m!("convertFont:toNotHaveTrait:", "@32@0:8@16Q24", fm_convert_to_not_have_trait),
        m!("convertFont:toSize:", "@32@0:8@16d24", fm_convert_size),
        m!("convertWeight:ofFont:", "@28@0:8c16@20", fm_convert_weight),
        m!("weightOfFont:", "q24@0:8@16", fm_weight),
        m!("traitsOfFont:", "Q24@0:8@16", fm_traits),
        m!("fontWithFamily:traits:weight:size:", "@48@0:8@16Q24q32d40", fm_font_with),
    ],
});
