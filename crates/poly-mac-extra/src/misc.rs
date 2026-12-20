//! Clean-room defaults for `MediaAccessibility.framework` caption appearance,
//! `ForceFeedback.framework`, and `IOBluetooth.framework`.
//!
//! References: public Apple headers (`MACaptionAppearance.h`, `ForceFeedback.h`,
//! `IOBluetooth.h`).

/// `kMACaptionAppearanceBehaviorUseValue` (`MACaptionAppearance.h`).
pub const MA_BEHAVIOR_USE_VALUE: isize = 0;
/// `kMACaptionAppearanceBehaviorUseContentIfAvailable` (`MACaptionAppearance.h`).
pub const MA_BEHAVIOR_USE_CONTENT_IF_AVAILABLE: isize = 1;
/// `kMACaptionAppearanceTextEdgeStyleUndefined` (`MACaptionAppearance.h`).
pub const MA_TEXT_EDGE_STYLE_UNDEFINED: isize = 0;

/// Default caption appearance values when no user override is configured.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaptionDefaults {
    pub background_opacity: f64,
    pub foreground_opacity: f64,
    pub window_opacity: f64,
    pub relative_character_size: f64,
    pub window_rounded_corner_radius: f64,
    pub text_edge_style: isize,
}

pub const CAPTION_DEFAULTS: CaptionDefaults = CaptionDefaults {
    background_opacity: 0.0,
    foreground_opacity: 1.0,
    window_opacity: 0.0,
    relative_character_size: 1.0,
    window_rounded_corner_radius: 0.0,
    text_edge_style: MA_TEXT_EDGE_STYLE_UNDEFINED,
};

// ----- ForceFeedback (`ForceFeedback.h`) -----
pub const FF_OK: i32 = 0;
pub const FFERR_GENERIC: i32 = 0x8000_4005_u32 as i32; // E_FAIL
pub const FFERR_NOINTERFACE: i32 = 0x8000_4002_u32 as i32; // E_NOINTERFACE
pub const FFERR_UNSUPPORTED: i32 = 0x8000_4001_u32 as i32; // E_NOTIMPL
pub const FFERR_INVALIDPARAM: i32 = 0x8007_0057_u32 as i32; // E_INVALIDARG

/// Returns `true` if a device reports force-feedback capability (none in v0).
pub const fn is_force_feedback_device(_io_service: u32) -> bool {
    false
}
