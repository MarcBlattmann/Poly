//! Host-testable clean-room logic for Poly's `ApplicationServices.framework`.
//!
//! Derived strictly from public Apple documentation, public SDK headers
//! (`<HIServices/Processes.h>`, `<HIServices/AXUIElement.h>`,
//! `<HIServices/AXValue.h>`, `<ColorSync/ColorSyncProfile.h>`,
//! `<PrintCore/PMCore.h>`, `<LaunchServices/LSOpen.h>`), and the import name
//! list in `docs/macos/chrome-mac-imports.md`.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

// ---------------------------------------------------------------------------
// Public OSStatus / AXError constants
// ---------------------------------------------------------------------------

pub const NO_ERR: i32 = 0;
pub const PARAM_ERR: i32 = -50;
pub const PROC_NOT_FOUND: i32 = -600;
pub const K_LS_APPLICATION_NOT_FOUND_ERR: i32 = -10814;

pub const K_AX_ERROR_SUCCESS: i32 = 0;
pub const K_AX_ERROR_FAILURE: i32 = -25200;
pub const K_AX_ERROR_ILLEGAL_ARGUMENT: i32 = -25201;
pub const K_AX_ERROR_INVALID_UI_ELEMENT: i32 = -25202;
pub const K_AX_ERROR_CANNOT_COMPLETE: i32 = -25204;
pub const K_AX_ERROR_ATTRIBUTE_UNSUPPORTED: i32 = -25205;
pub const K_AX_ERROR_ACTION_UNSUPPORTED: i32 = -25206;
pub const K_AX_ERROR_NOTIFICATION_UNSUPPORTED: i32 = -25207;
pub const K_AX_ERROR_NOTIFICATION_ALREADY_REGISTERED: i32 = -25209;
pub const K_AX_ERROR_NOTIFICATION_NOT_REGISTERED: i32 = -25210;
pub const K_AX_ERROR_PARAMETERIZED_ATTRIBUTE_UNSUPPORTED: i32 = -25213;

pub const K_PM_NO_ERROR: i32 = 0;
pub const K_PM_INVALID_PARAMETER: i32 = -50;
pub const K_PM_INVALID_PRINT_SESSION: i32 = -30870;
pub const K_PM_INVALID_PAGE_FORMAT: i32 = -30871;
pub const K_PM_INVALID_PRINT_SETTINGS: i32 = -30872;
pub const K_PM_INVALID_PAPER: i32 = -30873;
pub const K_PM_INVALID_PRINTER: i32 = -30874;
pub const K_PM_INVALID_VALUE: i32 = -30875;

pub const K_PROCESS_TRANSFORM_TO_FOREGROUND_APPLICATION: u32 = 1;
pub const K_PROCESS_TRANSFORM_TO_BACKGROUND_APPLICATION: u32 = 2;
pub const K_PROCESS_TRANSFORM_TO_UI_ELEMENT_APPLICATION: u32 = 4;

pub const K_CURRENT_PROCESS: u32 = 2;
pub const K_NO_PROCESS: u32 = 0;

// ---------------------------------------------------------------------------
// ColorSync profiles
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSpaceSig {
    Rgb,
    Gray,
    Cmyk,
}

impl ColorSpaceSig {
    pub const fn as_fourcc(self) -> &'static [u8; 4] {
        match self {
            Self::Rgb => b"RGB ",
            Self::Gray => b"GRAY",
            Self::Cmyk => b"CMYK",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Rgb => "RGB",
            Self::Gray => "GRAY",
            Self::Cmyk => "CMYK",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileKind {
    SRgb,
    DisplayP3,
    GenericRgb,
}

impl ProfileKind {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "kColorSyncSRGBProfile" | "sRGB" | "sRGB IEC61966-2.1" => Some(Self::SRgb),
            "kColorSyncDisplayP3Profile" | "Display P3" => Some(Self::DisplayP3),
            "kColorSyncGenericRGBProfile" | "Generic RGB Profile" => Some(Self::GenericRgb),
            _ => None,
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::SRgb => "sRGB IEC61966-2.1",
            Self::DisplayP3 => "Display P3",
            Self::GenericRgb => "Generic RGB Profile",
        }
    }

    pub const fn color_space(self) -> ColorSpaceSig {
        ColorSpaceSig::Rgb
    }

    /// Emit a minimal, well-formed ICC v4.3.0 profile header (`'acsp'`) with
    /// D50 illuminant, `mntr` device class, `RGB ` data space, and `XYZ ` PCS.
    /// No proprietary Apple ICC bytes are copied.
    pub fn icc_data(self) -> Vec<u8> {
        let desc = self.description().as_bytes();
        // Header (128 bytes) + tag table (4 + 12) + minimal 'desc' mluc tag payload.
        let desc_offset = 128u32 + 4 + 12;
        let str_offset = 28u32;
        let utf16_len = (desc.len() as u32) * 2;
        let desc_size = str_offset + utf16_len;
        let total = (desc_offset + desc_size) as usize;
        let mut buf = vec![0u8; total];

        // Profile size (big-endian u32 at 0..4)
        buf[0..4].copy_from_slice(&(total as u32).to_be_bytes());
        // Preferred CMM type: "POLY"
        buf[4..8].copy_from_slice(b"POLY");
        // Version: 4.3.0.0
        buf[8..12].copy_from_slice(&0x0430_0000u32.to_be_bytes());
        // Device class: display ('mntr')
        buf[12..16].copy_from_slice(b"mntr");
        // Data color space: 'RGB '
        buf[16..20].copy_from_slice(self.color_space().as_fourcc());
        // PCS: 'XYZ '
        buf[20..24].copy_from_slice(b"XYZ ");
        // Profile signature: 'acsp'
        buf[36..40].copy_from_slice(b"acsp");
        // Primary platform: 'APPL'
        buf[40..44].copy_from_slice(b"APPL");
        // PCS illuminant (D50 in s15Fixed16Number: X=0.9642, Y=1.0, Z=0.8249)
        buf[68..72].copy_from_slice(&0x0000_F6D6u32.to_be_bytes());
        buf[72..76].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        buf[76..80].copy_from_slice(&0x0000_D32Du32.to_be_bytes());
        // Tag count = 1 ('desc')
        buf[128..132].copy_from_slice(&1u32.to_be_bytes());
        buf[132..136].copy_from_slice(b"desc");
        buf[136..140].copy_from_slice(&desc_offset.to_be_bytes());
        buf[140..144].copy_from_slice(&desc_size.to_be_bytes());

        // 'mluc' tag payload
        let d = desc_offset as usize;
        buf[d..d + 4].copy_from_slice(b"mluc");
        buf[d + 8..d + 12].copy_from_slice(&1u32.to_be_bytes()); // record count
        buf[d + 12..d + 16].copy_from_slice(&12u32.to_be_bytes()); // record size
        buf[d + 16..d + 20].copy_from_slice(b"enUS");
        buf[d + 20..d + 24].copy_from_slice(&utf16_len.to_be_bytes());
        buf[d + 24..d + 28].copy_from_slice(&str_offset.to_be_bytes());
        for (i, &ch) in desc.iter().enumerate() {
            let p = d + (str_offset as usize) + i * 2;
            buf[p..p + 2].copy_from_slice(&(ch as u16).to_be_bytes());
        }
        buf
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorSyncProfile {
    pub kind: ProfileKind,
    pub icc: Vec<u8>,
}

impl ColorSyncProfile {
    pub fn from_kind(kind: ProfileKind) -> Self {
        Self { kind, icc: kind.icc_data() }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        ProfileKind::from_name(name).map(Self::from_kind)
    }

    pub fn description(&self) -> &'static str {
        self.kind.description()
    }

    pub fn color_space(&self) -> ColorSpaceSig {
        self.kind.color_space()
    }
}

// ---------------------------------------------------------------------------
// Process Manager (<HIServices/Processes.h>)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessSerialNumber {
    pub high_long_of_psn: u32,
    pub low_long_of_psn: u32,
}

impl ProcessSerialNumber {
    pub const CURRENT: Self = Self { high_long_of_psn: 0, low_long_of_psn: K_CURRENT_PROCESS };
    pub const NONE: Self = Self { high_long_of_psn: 0, low_long_of_psn: K_NO_PROCESS };

    pub const fn matches(self, other: Self) -> bool {
        self.high_long_of_psn == other.high_long_of_psn && self.low_long_of_psn == other.low_long_of_psn
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessState {
    pub psn: ProcessSerialNumber,
    pub pid: i32,
    pub transform_state: u32,
    pub is_daemon: bool,
    pub is_front: bool,
}

impl ProcessState {
    pub const fn new(pid: i32) -> Self {
        Self {
            psn: ProcessSerialNumber { high_long_of_psn: 0, low_long_of_psn: 1 },
            pid,
            transform_state: K_PROCESS_TRANSFORM_TO_BACKGROUND_APPLICATION,
            is_daemon: false,
            is_front: true,
        }
    }

    pub fn resolves_to_self(&self, psn: ProcessSerialNumber) -> bool {
        psn.matches(ProcessSerialNumber::CURRENT) || psn.matches(self.psn)
    }

    pub fn same_process(&self, a: ProcessSerialNumber, b: ProcessSerialNumber) -> bool {
        let norm = |p: ProcessSerialNumber| if p.matches(ProcessSerialNumber::CURRENT) { self.psn } else { p };
        norm(a).matches(norm(b))
    }

    pub fn transform(&mut self, psn: ProcessSerialNumber, transform_type: u32) -> i32 {
        if !self.resolves_to_self(psn) {
            return PROC_NOT_FOUND;
        }
        match transform_type {
            K_PROCESS_TRANSFORM_TO_FOREGROUND_APPLICATION
            | K_PROCESS_TRANSFORM_TO_BACKGROUND_APPLICATION
            | K_PROCESS_TRANSFORM_TO_UI_ELEMENT_APPLICATION => {
                self.transform_state = transform_type;
                NO_ERR
            }
            _ => PARAM_ERR,
        }
    }

    pub fn set_front(&mut self, psn: ProcessSerialNumber) -> i32 {
        if !self.resolves_to_self(psn) {
            return PROC_NOT_FOUND;
        }
        self.is_front = true;
        NO_ERR
    }

    pub fn set_daemon(&mut self, is_daemon: bool) -> i32 {
        self.is_daemon = is_daemon;
        NO_ERR
    }
}

// ---------------------------------------------------------------------------
// Accessibility / AXValue / AXTextMarker / Zoom
// ---------------------------------------------------------------------------

pub const K_AX_VALUE_TYPE_CG_POINT: u32 = 1;
pub const K_AX_VALUE_TYPE_CG_SIZE: u32 = 2;
pub const K_AX_VALUE_TYPE_CG_RECT: u32 = 3;
pub const K_AX_VALUE_TYPE_CF_RANGE: u32 = 4;
pub const K_AX_VALUE_TYPE_AX_ERROR: u32 = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AxValueData {
    pub value_type: u32,
    pub bytes: Vec<u8>,
}

impl AxValueData {
    pub const fn expected_size(value_type: u32) -> Option<usize> {
        match value_type {
            K_AX_VALUE_TYPE_CG_POINT => Some(16), // 2 * f64
            K_AX_VALUE_TYPE_CG_SIZE => Some(16),  // 2 * f64
            K_AX_VALUE_TYPE_CG_RECT => Some(32),  // 4 * f64
            K_AX_VALUE_TYPE_CF_RANGE => Some(16), // 2 * isize (64-bit)
            K_AX_VALUE_TYPE_AX_ERROR => Some(4),  // i32
            _ => None,
        }
    }

    pub fn create(value_type: u32, raw: &[u8]) -> Option<Self> {
        let sz = Self::expected_size(value_type)?;
        if raw.len() != sz {
            return None;
        }
        Some(Self { value_type, bytes: raw.to_vec() })
    }

    pub fn copy_into(&self, value_type: u32, out: &mut [u8]) -> bool {
        if self.value_type != value_type || out.len() != self.bytes.len() {
            return false;
        }
        out.copy_from_slice(&self.bytes);
        true
    }
}

/// Kind of accessibility UI element root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxElementKind {
    Application,
    SystemWide,
}

/// Process-wide accessibility trust state (`AXIsProcessTrusted`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AxTrustState {
    trusted: bool,
}

impl AxTrustState {
    pub const fn new(trusted: bool) -> Self {
        Self { trusted }
    }

    pub const fn is_trusted(&self) -> bool {
        self.trusted
    }

    pub fn set_trusted(&mut self, trusted: bool) {
        self.trusted = trusted;
    }
}

/// Host-testable state for an `AXUIElement`.
#[derive(Clone, Debug, PartialEq)]
pub struct AxElementState {
    pub pid: i32,
    pub kind: AxElementKind,
    pub title: String,
    pub enhanced_ui: bool,
    pub messaging_timeout: f32,
    pub custom_attributes: BTreeMap<String, String>,
}

impl AxElementState {
    pub fn application(pid: i32) -> Self {
        Self {
            pid,
            kind: AxElementKind::Application,
            title: String::new(),
            enhanced_ui: false,
            messaging_timeout: 0.0,
            custom_attributes: BTreeMap::new(),
        }
    }

    pub fn system_wide() -> Self {
        Self {
            pid: 0,
            kind: AxElementKind::SystemWide,
            title: String::new(),
            enhanced_ui: false,
            messaging_timeout: 0.0,
            custom_attributes: BTreeMap::new(),
        }
    }

    pub const fn role(&self) -> &'static str {
        match self.kind {
            AxElementKind::Application => "AXApplication",
            AxElementKind::SystemWide => "AXSystemWide",
        }
    }

    pub const fn role_description(&self) -> &'static str {
        match self.kind {
            AxElementKind::Application => "application",
            AxElementKind::SystemWide => "system wide",
        }
    }

    pub fn attribute_names(&self) -> Vec<&'static str> {
        match self.kind {
            AxElementKind::Application => vec![
                "AXRole",
                "AXRoleDescription",
                "AXTitle",
                "AXChildren",
                "AXWindows",
                "AXFocused",
                "AXEnhancedUserInterface",
            ],
            AxElementKind::SystemWide => vec!["AXRole", "AXRoleDescription", "AXFocusedApplication"],
        }
    }

    pub fn is_attribute_settable(&self, name: &str) -> Result<bool, i32> {
        match (self.kind, name) {
            (AxElementKind::Application, "AXTitle") | (AxElementKind::Application, "AXEnhancedUserInterface") => {
                Ok(true)
            }
            (AxElementKind::Application, "AXRole")
            | (AxElementKind::Application, "AXRoleDescription")
            | (AxElementKind::Application, "AXChildren")
            | (AxElementKind::Application, "AXWindows")
            | (AxElementKind::Application, "AXFocused")
            | (AxElementKind::SystemWide, "AXRole")
            | (AxElementKind::SystemWide, "AXRoleDescription")
            | (AxElementKind::SystemWide, "AXFocusedApplication") => Ok(false),
            _ => Err(K_AX_ERROR_ATTRIBUTE_UNSUPPORTED),
        }
    }

    pub fn attribute_value_count(&self, name: &str) -> Result<isize, i32> {
        match (self.kind, name) {
            (AxElementKind::Application, "AXChildren") | (AxElementKind::Application, "AXWindows") => Ok(0),
            _ => Err(K_AX_ERROR_ATTRIBUTE_UNSUPPORTED),
        }
    }

    pub fn set_messaging_timeout(&mut self, timeout_seconds: f32) -> i32 {
        if timeout_seconds.is_nan() || timeout_seconds < 0.0 {
            return K_AX_ERROR_ILLEGAL_ARGUMENT;
        }
        self.messaging_timeout = timeout_seconds;
        K_AX_ERROR_SUCCESS
    }
}

/// Host-testable subscription table for an `AXObserver`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AxObserverState {
    pub pid: i32,
    subscriptions: Vec<(usize, String)>,
}

impl AxObserverState {
    pub fn new(pid: i32) -> Self {
        Self { pid, subscriptions: Vec::new() }
    }

    pub fn add_notification(&mut self, element_ptr: usize, notification: &str) -> i32 {
        if element_ptr == 0 || notification.is_empty() {
            return K_AX_ERROR_ILLEGAL_ARGUMENT;
        }
        if self.subscriptions.iter().any(|(e, n)| *e == element_ptr && n == notification) {
            return K_AX_ERROR_NOTIFICATION_ALREADY_REGISTERED;
        }
        self.subscriptions.push((element_ptr, notification.to_string()));
        K_AX_ERROR_SUCCESS
    }

    pub fn remove_notification(&mut self, element_ptr: usize, notification: &str) -> i32 {
        if let Some(pos) = self.subscriptions.iter().position(|(e, n)| *e == element_ptr && n == notification) {
            self.subscriptions.remove(pos);
            K_AX_ERROR_SUCCESS
        } else {
            K_AX_ERROR_NOTIFICATION_NOT_REGISTERED
        }
    }

    pub fn subscription_count(&self) -> usize {
        self.subscriptions.len()
    }
}

// ---------------------------------------------------------------------------
// ATSFont & CTFont metadata helpers (host-testable; not exported from the
// ApplicationServices umbrella dylib unless present in its SDK JSON list)
// ---------------------------------------------------------------------------

/// `ATSFontRef` numeric identifier (`<ATS/ATSFont.h>`).
pub type ATSFontRef = u32;

/// Clean-room font metrics normalized in font design units (`units_per_em`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics {
    pub units_per_em: u32,
    pub ascent: i32,
    pub descent: i32,
    pub leading: i32,
    pub x_height: i32,
    pub cap_height: i32,
}

/// Font metrics scaled to a requested point size (`CTFontGetAscent`, etc.).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScaledFontMetrics {
    pub point_size: f64,
    pub ascent: f64,
    pub descent: f64,
    pub leading: f64,
    pub x_height: f64,
    pub cap_height: f64,
    pub line_height: f64,
}

/// Clean-room metadata record shared by `ATSFont` and `CTFont` helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FontDescriptor {
    pub ats_ref: ATSFontRef,
    pub postscript_name: &'static str,
    pub full_name: &'static str,
    pub family_name: &'static str,
    pub is_monospace: bool,
    pub is_bold: bool,
    pub is_italic: bool,
    pub units_per_em: u32,
    pub ascent: i32,
    pub descent: i32,
    pub leading: i32,
    pub x_height: i32,
    pub cap_height: i32,
}

impl FontDescriptor {
    pub const fn metrics(&self) -> FontMetrics {
        FontMetrics {
            units_per_em: self.units_per_em,
            ascent: self.ascent,
            descent: self.descent,
            leading: self.leading,
            x_height: self.x_height,
            cap_height: self.cap_height,
        }
    }

    pub fn scaled_metrics(&self, point_size: f64) -> ScaledFontMetrics {
        let size = if point_size > 0.0 && point_size.is_finite() { point_size } else { 12.0 };
        let scale = size / (self.units_per_em.max(1) as f64);
        let ascent = (self.ascent as f64) * scale;
        let descent = (self.descent as f64) * scale;
        let leading = (self.leading as f64) * scale;
        let x_height = (self.x_height as f64) * scale;
        let cap_height = (self.cap_height as f64) * scale;
        ScaledFontMetrics {
            point_size: size,
            ascent,
            descent,
            leading,
            x_height,
            cap_height,
            line_height: ascent + descent + leading,
        }
    }
}

/// Built-in clean-room system font metadata table covering standard macOS UI
/// and web-fallback fonts used by Chrome.
pub const SYSTEM_FONTS: &[FontDescriptor] = &[
    FontDescriptor {
        ats_ref: 1,
        postscript_name: ".AppleSystemUIFont",
        full_name: "System Font Regular",
        family_name: ".AppleSystemUIFont",
        is_monospace: false,
        is_bold: false,
        is_italic: false,
        units_per_em: 2048,
        ascent: 1950,
        descent: 420,
        leading: 0,
        x_height: 1080,
        cap_height: 1443,
    },
    FontDescriptor {
        ats_ref: 2,
        postscript_name: "Helvetica",
        full_name: "Helvetica",
        family_name: "Helvetica",
        is_monospace: false,
        is_bold: false,
        is_italic: false,
        units_per_em: 2048,
        ascent: 1577,
        descent: 471,
        leading: 0,
        x_height: 1071,
        cap_height: 1470,
    },
    FontDescriptor {
        ats_ref: 3,
        postscript_name: "Helvetica-Bold",
        full_name: "Helvetica Bold",
        family_name: "Helvetica",
        is_monospace: false,
        is_bold: true,
        is_italic: false,
        units_per_em: 2048,
        ascent: 1577,
        descent: 471,
        leading: 0,
        x_height: 1090,
        cap_height: 1470,
    },
    FontDescriptor {
        ats_ref: 4,
        postscript_name: "HelveticaNeue",
        full_name: "Helvetica Neue",
        family_name: "Helvetica Neue",
        is_monospace: false,
        is_bold: false,
        is_italic: false,
        units_per_em: 1000,
        ascent: 952,
        descent: 213,
        leading: 28,
        x_height: 517,
        cap_height: 714,
    },
    FontDescriptor {
        ats_ref: 5,
        postscript_name: "ArialMT",
        full_name: "Arial",
        family_name: "Arial",
        is_monospace: false,
        is_bold: false,
        is_italic: false,
        units_per_em: 2048,
        ascent: 1854,
        descent: 434,
        leading: 67,
        x_height: 1062,
        cap_height: 1467,
    },
    FontDescriptor {
        ats_ref: 6,
        postscript_name: "Menlo-Regular",
        full_name: "Menlo Regular",
        family_name: "Menlo",
        is_monospace: true,
        is_bold: false,
        is_italic: false,
        units_per_em: 2048,
        ascent: 1901,
        descent: 483,
        leading: 0,
        x_height: 1120,
        cap_height: 1493,
    },
    FontDescriptor {
        ats_ref: 7,
        postscript_name: "CourierNewPSMT",
        full_name: "Courier New",
        family_name: "Courier New",
        is_monospace: true,
        is_bold: false,
        is_italic: false,
        units_per_em: 2048,
        ascent: 1705,
        descent: 615,
        leading: 0,
        x_height: 866,
        cap_height: 1170,
    },
    FontDescriptor {
        ats_ref: 8,
        postscript_name: "TimesNewRomanPSMT",
        full_name: "Times New Roman",
        family_name: "Times New Roman",
        is_monospace: false,
        is_bold: false,
        is_italic: false,
        units_per_em: 2048,
        ascent: 1825,
        descent: 443,
        leading: 87,
        x_height: 916,
        cap_height: 1356,
    },
    FontDescriptor {
        ats_ref: 9,
        postscript_name: "Georgia",
        full_name: "Georgia",
        family_name: "Georgia",
        is_monospace: false,
        is_bold: false,
        is_italic: false,
        units_per_em: 2048,
        ascent: 1878,
        descent: 449,
        leading: 0,
        x_height: 986,
        cap_height: 1419,
    },
];

/// Look up a font by `ATSFontRef`.
pub fn ats_font_by_ref(font_ref: ATSFontRef) -> Option<&'static FontDescriptor> {
    SYSTEM_FONTS.iter().find(|f| f.ats_ref == font_ref)
}

/// Look up a font by full name, family name, or PostScript name (case-insensitive ASCII).
pub fn ats_font_find_from_name(name: &str) -> Option<&'static FontDescriptor> {
    SYSTEM_FONTS.iter().find(|f| {
        f.postscript_name.eq_ignore_ascii_case(name)
            || f.full_name.eq_ignore_ascii_case(name)
            || f.family_name.eq_ignore_ascii_case(name)
    })
}

/// `ATSFontGetName` equivalent.
pub fn ats_font_get_name(font_ref: ATSFontRef) -> Option<&'static str> {
    ats_font_by_ref(font_ref).map(|f| f.full_name)
}

/// `ATSFontGetPostScriptName` equivalent.
pub fn ats_font_get_postscript_name(font_ref: ATSFontRef) -> Option<&'static str> {
    ats_font_by_ref(font_ref).map(|f| f.postscript_name)
}

/// `CTFont`-style handle combining a resolved descriptor and point size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CtFontMetadata {
    pub descriptor: &'static FontDescriptor,
    pub point_size: f64,
}

impl CtFontMetadata {
    /// Resolve a `CTFont` by name (falling back to `.AppleSystemUIFont`).
    pub fn create_with_name(name: &str, size: f64) -> Self {
        let descriptor = ats_font_find_from_name(name).unwrap_or(&SYSTEM_FONTS[0]);
        let point_size = if size > 0.0 && size.is_finite() { size } else { 12.0 };
        Self { descriptor, point_size }
    }

    pub const fn postscript_name(&self) -> &'static str {
        self.descriptor.postscript_name
    }

    pub const fn full_name(&self) -> &'static str {
        self.descriptor.full_name
    }

    pub const fn family_name(&self) -> &'static str {
        self.descriptor.family_name
    }

    pub fn metrics(&self) -> ScaledFontMetrics {
        self.descriptor.scaled_metrics(self.point_size)
    }
}

// ---------------------------------------------------------------------------
// PrintCore models (<PrintCore/PMCore.h>)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PMRect {
    pub top: f64,
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PMPaperMargins {
    pub top: f64,
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PMResolution {
    pub h_res: f64,
    pub v_res: f64,
}

pub const K_PM_PORTRAIT: u16 = 1;
pub const K_PM_LANDSCAPE: u16 = 2;
pub const K_PM_DESTINATION_PRINTER: u16 = 1;
pub const K_PM_DESTINATION_FILE: u16 = 2;
pub const K_PM_DESTINATION_FAX: u16 = 3;
pub const K_PM_DESTINATION_PREVIEW: u16 = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct Paper {
    pub name: String,
    pub width: f64,
    pub height: f64,
    pub margins: PMPaperMargins,
}

impl Paper {
    pub fn us_letter() -> Self {
        Self {
            name: String::from("na-letter"),
            width: 612.0,
            height: 792.0,
            margins: PMPaperMargins { top: 18.0, left: 18.0, bottom: 18.0, right: 18.0 },
        }
    }

    pub fn custom(name: &str, width: f64, height: f64, margins: PMPaperMargins) -> Option<Self> {
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        Some(Self { name: name.to_string(), width, height, margins })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageFormat {
    pub paper: Paper,
    pub orientation: u16,
}

impl PageFormat {
    pub fn new(paper: Paper) -> Self {
        Self { paper, orientation: K_PM_PORTRAIT }
    }

    pub fn paper_rect(&self) -> PMRect {
        if self.orientation == K_PM_LANDSCAPE {
            PMRect { top: 0.0, left: 0.0, bottom: self.paper.width, right: self.paper.height }
        } else {
            PMRect { top: 0.0, left: 0.0, bottom: self.paper.height, right: self.paper.width }
        }
    }

    pub fn page_rect(&self) -> PMRect {
        let r = self.paper_rect();
        let m = self.paper.margins;
        PMRect {
            top: r.top + m.top,
            left: r.left + m.left,
            bottom: (r.bottom - m.bottom).max(r.top + m.top),
            right: (r.right - m.right).max(r.left + m.left),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64 + self.paper.name.len());
        out.extend_from_slice(b"PFM1");
        out.extend_from_slice(&self.orientation.to_le_bytes());
        out.extend_from_slice(&self.paper.width.to_le_bytes());
        out.extend_from_slice(&self.paper.height.to_le_bytes());
        out.extend_from_slice(&self.paper.margins.top.to_le_bytes());
        out.extend_from_slice(&self.paper.margins.left.to_le_bytes());
        out.extend_from_slice(&self.paper.margins.bottom.to_le_bytes());
        out.extend_from_slice(&self.paper.margins.right.to_le_bytes());
        out.extend_from_slice(&(self.paper.name.len() as u32).to_le_bytes());
        out.extend_from_slice(self.paper.name.as_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 4 + 2 + 6 * 8 + 4 || &bytes[0..4] != b"PFM1" {
            return None;
        }
        let orientation = u16::from_le_bytes(bytes[4..6].try_into().ok()?);
        let f64_at = |off: usize| -> Option<f64> { Some(f64::from_le_bytes(bytes[off..off + 8].try_into().ok()?)) };
        let width = f64_at(6)?;
        let height = f64_at(14)?;
        let margins = PMPaperMargins { top: f64_at(22)?, left: f64_at(30)?, bottom: f64_at(38)?, right: f64_at(46)? };
        let name_len = u32::from_le_bytes(bytes[54..58].try_into().ok()?) as usize;
        if bytes.len() < 58 + name_len {
            return None;
        }
        let name = core::str::from_utf8(&bytes[58..58 + name_len]).ok()?.to_string();
        Some(Self { paper: Paper { name, width, height, margins }, orientation })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrintSettings {
    pub copies: u32,
    pub collate: bool,
    pub duplex: u32,
    pub first_page: u32,
    pub last_page: u32,
    pub job_name: String,
    pub values: BTreeMap<String, String>,
}

impl Default for PrintSettings {
    fn default() -> Self {
        Self {
            copies: 1,
            collate: false,
            duplex: 1,
            first_page: 1,
            last_page: u32::MAX,
            job_name: String::new(),
            values: BTreeMap::new(),
        }
    }
}

impl PrintSettings {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(32 + self.job_name.len());
        out.extend_from_slice(b"PST1");
        out.extend_from_slice(&self.copies.to_le_bytes());
        out.push(self.collate as u8);
        out.extend_from_slice(&self.duplex.to_le_bytes());
        out.extend_from_slice(&self.first_page.to_le_bytes());
        out.extend_from_slice(&self.last_page.to_le_bytes());
        out.extend_from_slice(&(self.job_name.len() as u32).to_le_bytes());
        out.extend_from_slice(self.job_name.as_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 4 + 4 + 1 + 4 + 4 + 4 + 4 || &bytes[0..4] != b"PST1" {
            return None;
        }
        let copies = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
        let collate = bytes[8] != 0;
        let duplex = u32::from_le_bytes(bytes[9..13].try_into().ok()?);
        let first_page = u32::from_le_bytes(bytes[13..17].try_into().ok()?);
        let last_page = u32::from_le_bytes(bytes[17..21].try_into().ok()?);
        let name_len = u32::from_le_bytes(bytes[21..25].try_into().ok()?) as usize;
        if bytes.len() < 25 + name_len {
            return None;
        }
        let job_name = core::str::from_utf8(&bytes[25..25 + name_len]).ok()?.to_string();
        Some(Self { copies, collate, duplex, first_page, last_page, job_name, values: BTreeMap::new() })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Printer {
    pub id: String,
    pub resolutions: Vec<PMResolution>,
    pub output_resolution: PMResolution,
}

impl Printer {
    pub fn new(id: &str) -> Self {
        let default_res = PMResolution { h_res: 300.0, v_res: 300.0 };
        Self { id: id.to_string(), resolutions: vec![default_res], output_resolution: default_res }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrintSessionState {
    pub destination_type: u16,
    pub destination_format: String,
    pub destination_location: String,
    pub in_document: bool,
    pub in_page: bool,
}

impl Default for PrintSessionState {
    fn default() -> Self {
        Self {
            destination_type: K_PM_DESTINATION_PRINTER,
            destination_format: String::from("application/pdf"),
            destination_location: String::new(),
            in_document: false,
            in_page: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colorsync_profiles_emit_valid_icc_header() {
        for name in ["kColorSyncSRGBProfile", "kColorSyncDisplayP3Profile", "kColorSyncGenericRGBProfile"] {
            let p = ColorSyncProfile::from_name(name).unwrap();
            assert_eq!(p.color_space(), ColorSpaceSig::Rgb);
            assert_eq!(&p.icc[36..40], b"acsp");
            assert_eq!(&p.icc[16..20], b"RGB ");
            let len = u32::from_be_bytes(p.icc[0..4].try_into().unwrap()) as usize;
            assert_eq!(len, p.icc.len());
        }
        assert!(ColorSyncProfile::from_name("Unknown").is_none());
    }

    #[test]
    fn process_manager_lifecycle() {
        let mut proc_state = ProcessState::new(42);
        assert!(proc_state.same_process(ProcessSerialNumber::CURRENT, proc_state.psn));
        assert_eq!(
            proc_state.transform(ProcessSerialNumber::CURRENT, K_PROCESS_TRANSFORM_TO_FOREGROUND_APPLICATION),
            NO_ERR
        );
        assert_eq!(proc_state.transform_state, K_PROCESS_TRANSFORM_TO_FOREGROUND_APPLICATION);
        assert_eq!(proc_state.transform(ProcessSerialNumber::CURRENT, 99), PARAM_ERR);
        assert_eq!(
            proc_state.set_front(ProcessSerialNumber { high_long_of_psn: 9, low_long_of_psn: 9 }),
            PROC_NOT_FOUND
        );
        assert_eq!(proc_state.set_daemon(true), NO_ERR);
        assert!(proc_state.is_daemon);
    }

    #[test]
    fn ax_value_round_trip() {
        let pt = [1.5f64, 2.5f64];
        let mut bytes = [0u8; 16];
        bytes[0..8].copy_from_slice(&pt[0].to_le_bytes());
        bytes[8..16].copy_from_slice(&pt[1].to_le_bytes());
        let val = AxValueData::create(K_AX_VALUE_TYPE_CG_POINT, &bytes).unwrap();
        let mut out = [0u8; 16];
        assert!(val.copy_into(K_AX_VALUE_TYPE_CG_POINT, &mut out));
        assert_eq!(out, bytes);
        assert!(!val.copy_into(K_AX_VALUE_TYPE_CG_SIZE, &mut out));
    }

    #[test]
    fn print_page_format_and_settings_round_trip() {
        let mut pf = PageFormat::new(Paper::us_letter());
        pf.orientation = K_PM_LANDSCAPE;
        assert_eq!(pf.paper_rect().right, 792.0);
        assert_eq!(pf.page_rect().right, 774.0);
        let decoded = PageFormat::decode(&pf.encode()).unwrap();
        assert_eq!(decoded, pf);

        let settings = PrintSettings { copies: 3, collate: true, job_name: String::from("test"), ..Default::default() };
        let decoded_s = PrintSettings::decode(&settings.encode()).unwrap();
        assert_eq!(decoded_s, settings);
    }

    #[test]
    fn ax_element_observer_and_trust_lifecycle() {
        let mut trust = AxTrustState::new(false);
        assert!(!trust.is_trusted());
        trust.set_trusted(true);
        assert!(trust.is_trusted());

        let mut app = AxElementState::application(1234);
        assert_eq!(app.role(), "AXApplication");
        assert!(app.attribute_names().contains(&"AXWindows"));
        assert_eq!(app.is_attribute_settable("AXTitle"), Ok(true));
        assert_eq!(app.is_attribute_settable("AXRole"), Ok(false));
        assert_eq!(app.is_attribute_settable("AXBogus"), Err(K_AX_ERROR_ATTRIBUTE_UNSUPPORTED));
        assert_eq!(app.attribute_value_count("AXChildren"), Ok(0));
        assert_eq!(app.set_messaging_timeout(1.5), K_AX_ERROR_SUCCESS);
        assert_eq!(app.set_messaging_timeout(-1.0), K_AX_ERROR_ILLEGAL_ARGUMENT);

        let sys = AxElementState::system_wide();
        assert_eq!(sys.role(), "AXSystemWide");
        assert_eq!(sys.pid, 0);

        let mut obs = AxObserverState::new(1234);
        assert_eq!(obs.add_notification(0x1000, "AXWindowCreated"), K_AX_ERROR_SUCCESS);
        assert_eq!(obs.add_notification(0x1000, "AXWindowCreated"), K_AX_ERROR_NOTIFICATION_ALREADY_REGISTERED);
        assert_eq!(obs.subscription_count(), 1);
        assert_eq!(obs.remove_notification(0x1000, "AXWindowCreated"), K_AX_ERROR_SUCCESS);
        assert_eq!(obs.remove_notification(0x1000, "AXWindowCreated"), K_AX_ERROR_NOTIFICATION_NOT_REGISTERED);
    }

    #[test]
    fn ats_and_ct_font_metadata_helpers() {
        let f = ats_font_find_from_name("Menlo").unwrap();
        assert!(f.is_monospace);
        assert_eq!(ats_font_get_name(f.ats_ref), Some("Menlo Regular"));
        assert_eq!(ats_font_get_postscript_name(f.ats_ref), Some("Menlo-Regular"));
        assert!(ats_font_find_from_name("NoSuchFont").is_none());

        let ct = CtFontMetadata::create_with_name("HelveticaNeue", 16.0);
        assert_eq!(ct.postscript_name(), "HelveticaNeue");
        assert_eq!(ct.family_name(), "Helvetica Neue");
        let m = ct.metrics();
        assert_eq!(m.point_size, 16.0);
        assert!(m.ascent > 14.0 && m.ascent < 16.0);
        assert!(m.line_height > m.ascent + m.descent);

        let fallback = CtFontMetadata::create_with_name("UnknownFontXYZ", 0.0);
        assert_eq!(fallback.postscript_name(), ".AppleSystemUIFont");
        assert_eq!(fallback.point_size, 12.0);
    }
}
