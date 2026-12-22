//! Thin shim for `MediaAccessibility.framework` (11 Chrome x86_64 imports).

use core::ffi::c_void;
use core::sync::atomic::{AtomicUsize, Ordering};
use poly_mac_extra::constants::MA_CAPTION_SETTINGS_CHANGED_NOTIFICATION_Z;
use poly_mac_extra::misc::CAPTION_DEFAULTS;

use crate::cfstr_export;

/// `kMACaptionAppearanceBehaviorUseInitialValue` (0): allow content to define
/// its own style unless the user explicitly overrides it.
const MA_BEHAVIOR_USE_INITIAL_VALUE: isize = 0;

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const u8) -> *mut c_void;
}

static CG_COLOR_CREATE_FN: AtomicUsize = AtomicUsize::new(0);

fn create_cg_color(r: f64, g: f64, b: f64, a: f64) -> *const c_void {
    let mut ptr = CG_COLOR_CREATE_FN.load(Ordering::Acquire);
    if ptr == 0 {
        // SAFETY: `RTLD_DEFAULT` (-2) resolves `CGColorCreateGenericRGB` from loaded CoreGraphics.
        ptr = unsafe { dlsym((-2isize) as *mut c_void, b"CGColorCreateGenericRGB\0".as_ptr()) as usize };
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

cfstr_export!(
    kMACaptionAppearanceSettingsChangedNotification,
    DATA_MA_CHANGED,
    MA_CAPTION_SETTINGS_CHANGED_NOTIFICATION_Z
);

fn write_behavior(behavior: *mut isize) {
    if !behavior.is_null() {
        // SAFETY: checked non-null out pointer.
        unsafe { *behavior = MA_BEHAVIOR_USE_INITIAL_VALUE };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceCopyBackgroundColor(_domain: isize, behavior: *mut isize) -> *const c_void {
    write_behavior(behavior);
    create_cg_color(0.0, 0.0, 0.0, 1.0)
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceCopyFontDescriptorForStyle(
    _domain: isize,
    behavior: *mut isize,
    _font_style: isize,
) -> *const c_void {
    write_behavior(behavior);
    core::ptr::null()
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceCopyForegroundColor(_domain: isize, behavior: *mut isize) -> *const c_void {
    write_behavior(behavior);
    create_cg_color(1.0, 1.0, 1.0, 1.0)
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceCopyWindowColor(_domain: isize, behavior: *mut isize) -> *const c_void {
    write_behavior(behavior);
    create_cg_color(0.0, 0.0, 0.0, 0.0)
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceGetBackgroundOpacity(_domain: isize, behavior: *mut isize) -> f64 {
    write_behavior(behavior);
    CAPTION_DEFAULTS.background_opacity
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceGetForegroundOpacity(_domain: isize, behavior: *mut isize) -> f64 {
    write_behavior(behavior);
    CAPTION_DEFAULTS.foreground_opacity
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceGetRelativeCharacterSize(_domain: isize, behavior: *mut isize) -> f64 {
    write_behavior(behavior);
    CAPTION_DEFAULTS.relative_character_size
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceGetTextEdgeStyle(_domain: isize, behavior: *mut isize) -> isize {
    write_behavior(behavior);
    CAPTION_DEFAULTS.text_edge_style
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceGetWindowOpacity(_domain: isize, behavior: *mut isize) -> f64 {
    write_behavior(behavior);
    CAPTION_DEFAULTS.window_opacity
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceGetWindowRoundedCornerRadius(_domain: isize, behavior: *mut isize) -> f64 {
    write_behavior(behavior);
    CAPTION_DEFAULTS.window_rounded_corner_radius
}
