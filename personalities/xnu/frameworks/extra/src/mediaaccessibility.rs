//! Thin shim for `MediaAccessibility.framework` (11 Chrome x86_64 imports).

use core::ffi::c_void;
use poly_mac_extra::constants::MA_CAPTION_SETTINGS_CHANGED_NOTIFICATION_Z;
use poly_mac_extra::misc::{CAPTION_DEFAULTS, MA_BEHAVIOR_USE_VALUE};

use crate::cfstr_export;

cfstr_export!(
    kMACaptionAppearanceSettingsChangedNotification,
    DATA_MA_CHANGED,
    MA_CAPTION_SETTINGS_CHANGED_NOTIFICATION_Z
);

fn write_behavior(behavior: *mut isize) {
    if !behavior.is_null() {
        // SAFETY: checked non-null out pointer.
        unsafe { *behavior = MA_BEHAVIOR_USE_VALUE };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceCopyBackgroundColor(
    _domain: isize,
    behavior: *mut isize,
) -> *const c_void {
    write_behavior(behavior);
    core::ptr::null()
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
pub extern "C" fn MACaptionAppearanceCopyForegroundColor(
    _domain: isize,
    behavior: *mut isize,
) -> *const c_void {
    write_behavior(behavior);
    core::ptr::null()
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceCopyWindowColor(
    _domain: isize,
    behavior: *mut isize,
) -> *const c_void {
    write_behavior(behavior);
    core::ptr::null()
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceGetBackgroundOpacity(
    _domain: isize,
    behavior: *mut isize,
) -> f64 {
    write_behavior(behavior);
    CAPTION_DEFAULTS.background_opacity
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceGetForegroundOpacity(
    _domain: isize,
    behavior: *mut isize,
) -> f64 {
    write_behavior(behavior);
    CAPTION_DEFAULTS.foreground_opacity
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceGetRelativeCharacterSize(
    _domain: isize,
    behavior: *mut isize,
) -> f64 {
    write_behavior(behavior);
    CAPTION_DEFAULTS.relative_character_size
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceGetTextEdgeStyle(
    _domain: isize,
    behavior: *mut isize,
) -> isize {
    write_behavior(behavior);
    CAPTION_DEFAULTS.text_edge_style
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceGetWindowOpacity(
    _domain: isize,
    behavior: *mut isize,
) -> f64 {
    write_behavior(behavior);
    CAPTION_DEFAULTS.window_opacity
}

#[unsafe(no_mangle)]
pub extern "C" fn MACaptionAppearanceGetWindowRoundedCornerRadius(
    _domain: isize,
    behavior: *mut isize,
) -> f64 {
    write_behavior(behavior);
    CAPTION_DEFAULTS.window_rounded_corner_radius
}
