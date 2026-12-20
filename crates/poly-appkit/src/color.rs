//! `NSColor` model (spec sheets `objc:NSColor+colorWithSRGBRed:green:blue:alpha:`
//! and `objc:NSColor+@labelColor`).

use crate::math;

/// `NSColorType` (`<AppKit/NSColor.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum ColorType {
    ComponentBased = 0,
    Pattern = 1,
    Catalog = 2,
}

/// Colour space tags tracked by `NSColor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorSpace {
    SRGB,
    DeviceRGB,
    GenericRGB,
    GenericGrayGamma22,
}

/// Errors raised by `NSColor` operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorError {
    /// Asking RGB/HSB components directly on a catalog colour raises
    /// `NSInvalidArgumentException`.
    InvalidArgumentCatalogColor,
    /// Asking RGB components on a gray colour or white on an RGB colour.
    InvalidColorSpace,
}

/// Named dynamic system catalog colours (`catalogNameComponent = "System"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemColor {
    Label,
    ControlText,
    SecondaryLabel,
    DisabledControlText,
    PlaceholderText,
    Separator,
    WindowBackground,
    TextBackground,
    ControlBackground,
    ControlAccent,
    SystemRed,
    SystemBlue,
    Link,
    SelectedTextBackground,
    Grid,
    Shadow,
}

impl SystemColor {
    pub const fn color_name(self) -> &'static str {
        match self {
            Self::Label => "labelColor",
            Self::ControlText => "controlTextColor",
            Self::SecondaryLabel => "secondaryLabelColor",
            Self::DisabledControlText => "disabledControlTextColor",
            Self::PlaceholderText => "placeholderTextColor",
            Self::Separator => "separatorColor",
            Self::WindowBackground => "windowBackgroundColor",
            Self::TextBackground => "textBackgroundColor",
            Self::ControlBackground => "controlBackgroundColor",
            Self::ControlAccent => "controlAccentColor",
            Self::SystemRed => "systemRedColor",
            Self::SystemBlue => "systemBlueColor",
            Self::Link => "linkColor",
            Self::SelectedTextBackground => "selectedTextBackgroundColor",
            Self::Grid => "gridColor",
            Self::Shadow => "shadowColor",
        }
    }

    /// Resolves the catalog colour to sRGB 8-bit `(r, g, b, a)` for light or
    /// dark appearance, matching the observed values in `objc:NSColor+@labelColor`.
    pub const fn resolve_rgba8(self, dark: bool) -> (u8, u8, u8, u8) {
        if dark {
            match self {
                Self::Label | Self::ControlText => (255, 255, 255, 216),
                Self::SecondaryLabel | Self::PlaceholderText => (255, 255, 255, 140),
                Self::DisabledControlText => (255, 255, 255, 63),
                Self::Separator => (255, 255, 255, 25),
                Self::WindowBackground | Self::TextBackground | Self::ControlBackground => (30, 30, 30, 255),
                Self::ControlAccent => (0, 122, 255, 255),
                Self::SystemRed => (255, 66, 69, 255),
                Self::SystemBlue => (0, 145, 255, 255),
                Self::Link => (65, 156, 255, 255),
                Self::SelectedTextBackground => (49, 79, 120, 255),
                Self::Grid => (50, 50, 50, 255),
                Self::Shadow => (0, 0, 0, 255),
            }
        } else {
            match self {
                Self::Label | Self::ControlText => (0, 0, 0, 216),
                Self::SecondaryLabel | Self::PlaceholderText => (0, 0, 0, 127),
                Self::DisabledControlText => (0, 0, 0, 63),
                Self::Separator => (0, 0, 0, 25),
                Self::WindowBackground | Self::TextBackground | Self::ControlBackground => (255, 255, 255, 255),
                Self::ControlAccent => (0, 122, 255, 255),
                Self::SystemRed => (255, 56, 60, 255),
                Self::SystemBlue => (0, 136, 255, 255),
                Self::Link => (0, 104, 218, 255),
                Self::SelectedTextBackground => (179, 215, 255, 255),
                Self::Grid => (230, 230, 230, 255),
                Self::Shadow => (0, 0, 0, 255),
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Color {
    Rgba { space: ColorSpace, r: f64, g: f64, b: f64, a: f64 },
    Gray { white: f64, a: f64 },
    Catalog(SystemColor),
}

impl Color {
    /// `+[NSColor colorWithSRGBRed:green:blue:alpha:]` (keeps unclamped values).
    pub const fn srgb(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self::Rgba { space: ColorSpace::SRGB, r, g, b, a }
    }

    /// `+[NSColor colorWithDeviceRed:green:blue:alpha:]`.
    pub const fn device_rgb(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self::Rgba { space: ColorSpace::DeviceRGB, r, g, b, a }
    }

    /// `+[NSColor colorWithCalibratedRed:green:blue:alpha:]`.
    pub const fn calibrated_rgb(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self::Rgba { space: ColorSpace::GenericRGB, r, g, b, a }
    }

    /// `+[NSColor colorWithWhite:alpha:]` (generic gray gamma 2.2).
    pub const fn white(white: f64, a: f64) -> Self {
        Self::Gray { white, a }
    }

    pub const fn catalog(sys: SystemColor) -> Self {
        Self::Catalog(sys)
    }

    pub const BLACK: Self = Self::white(0.0, 1.0);
    pub const WHITE: Self = Self::white(1.0, 1.0);
    pub const CLEAR: Self = Self::white(0.0, 0.0);
    pub const RED: Self = Self::srgb(1.0, 0.0, 0.0, 1.0);
    pub const GREEN: Self = Self::srgb(0.0, 1.0, 0.0, 1.0);
    pub const BLUE: Self = Self::srgb(0.0, 0.0, 1.0, 1.0);

    pub const fn color_type(self) -> ColorType {
        match self {
            Self::Catalog(_) => ColorType::Catalog,
            Self::Rgba { .. } | Self::Gray { .. } => ColorType::ComponentBased,
        }
    }

    pub const fn color_space(self) -> Option<ColorSpace> {
        match self {
            Self::Rgba { space, .. } => Some(space),
            Self::Gray { .. } => Some(ColorSpace::GenericGrayGamma22),
            Self::Catalog(_) => None,
        }
    }

    pub const fn number_of_components(self) -> Option<usize> {
        match self {
            Self::Rgba { .. } => Some(4),
            Self::Gray { .. } => Some(2),
            Self::Catalog(_) => None,
        }
    }

    pub const fn catalog_name_component(self) -> Option<&'static str> {
        match self {
            Self::Catalog(_) => Some("System"),
            _ => None,
        }
    }

    pub const fn color_name_component(self) -> Option<&'static str> {
        match self {
            Self::Catalog(sys) => Some(sys.color_name()),
            _ => None,
        }
    }

    pub fn red_component(self) -> Result<f64, ColorError> {
        match self {
            Self::Rgba { r, .. } => Ok(r),
            Self::Gray { .. } => Err(ColorError::InvalidColorSpace),
            Self::Catalog(_) => Err(ColorError::InvalidArgumentCatalogColor),
        }
    }

    pub fn green_component(self) -> Result<f64, ColorError> {
        match self {
            Self::Rgba { g, .. } => Ok(g),
            Self::Gray { .. } => Err(ColorError::InvalidColorSpace),
            Self::Catalog(_) => Err(ColorError::InvalidArgumentCatalogColor),
        }
    }

    pub fn blue_component(self) -> Result<f64, ColorError> {
        match self {
            Self::Rgba { b, .. } => Ok(b),
            Self::Gray { .. } => Err(ColorError::InvalidColorSpace),
            Self::Catalog(_) => Err(ColorError::InvalidArgumentCatalogColor),
        }
    }

    pub fn white_component(self) -> Result<f64, ColorError> {
        match self {
            Self::Gray { white, .. } => Ok(white),
            Self::Rgba { .. } => Err(ColorError::InvalidColorSpace),
            Self::Catalog(_) => Err(ColorError::InvalidArgumentCatalogColor),
        }
    }

    pub fn alpha_component(self) -> Result<f64, ColorError> {
        match self {
            Self::Rgba { a, .. } | Self::Gray { a, .. } => Ok(a),
            Self::Catalog(_) => Err(ColorError::InvalidArgumentCatalogColor),
        }
    }

    /// `-[NSColor colorWithAlphaComponent:]`.
    pub fn with_alpha(self, alpha: f64) -> Self {
        match self {
            Self::Rgba { space, r, g, b, .. } => Self::Rgba { space, r, g, b, a: alpha },
            Self::Gray { white, .. } => Self::Gray { white, a: alpha },
            Self::Catalog(sys) => {
                let (r, g, b, _) = sys.resolve_rgba8(false);
                Self::srgb(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0, alpha)
            }
        }
    }

    /// Converts RGBA to `(hue, saturation, brightness, alpha)`.
    pub fn hsb(self) -> Result<(f64, f64, f64, f64), ColorError> {
        let (r, g, b, a) = match self {
            Self::Rgba { r, g, b, a, .. } => (r, g, b, a),
            Self::Gray { white, a } => (white, white, white, a),
            Self::Catalog(_) => return Err(ColorError::InvalidArgumentCatalogColor),
        };
        let mx = math::max(r, math::max(g, b));
        let mn = math::min(r, math::min(g, b));
        let delta = mx - mn;
        let sat = if mx <= 0.0 { 0.0 } else { delta / mx };
        let hue = if delta == 0.0 {
            0.0
        } else if (mx - r).abs() < 1e-12 {
            let mut h = (g - b) / delta / 6.0;
            if h < 0.0 {
                h += 1.0;
            }
            h
        } else if (mx - g).abs() < 1e-12 {
            ((b - r) / delta + 2.0) / 6.0
        } else {
            ((r - g) / delta + 4.0) / 6.0
        };
        Ok((hue, sat, mx, a))
    }

    /// `-[NSColor colorUsingColorSpace:]` resolving catalog colours against
    /// `dark` appearance.
    pub fn using_color_space(self, target: ColorSpace, dark: bool) -> Self {
        match (self, target) {
            (Self::Rgba { space, r, g, b, a }, tgt) if space == tgt => Self::Rgba { space, r, g, b, a },
            (Self::Catalog(sys), tgt) => {
                let (r8, g8, b8, a8) = sys.resolve_rgba8(dark);
                let base = Self::srgb(
                    f64::from(r8) / 255.0,
                    f64::from(g8) / 255.0,
                    f64::from(b8) / 255.0,
                    f64::from(a8) / 255.0,
                );
                base.using_color_space(tgt, dark)
            }
            (Self::Gray { white, a }, ColorSpace::GenericGrayGamma22) => Self::Gray { white, a },
            (Self::Gray { white, a }, tgt) => {
                let base = Self::Rgba { space: ColorSpace::SRGB, r: white, g: white, b: white, a };
                base.using_color_space(tgt, dark)
            }
            (Self::Rgba { r, g, b, a, .. }, ColorSpace::GenericGrayGamma22) => {
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                Self::Gray { white: luma, a }
            }
            (Self::Rgba { space: ColorSpace::SRGB, r, g, b, a }, ColorSpace::GenericRGB) => {
                // sRGB (~2.2) <-> GenericRGB (1.8 gamma approximation matching spec).
                let conv = |c: f64| if c <= 0.0 || c >= 1.0 { c } else { math::powf(c, 2.2 / 1.8) };
                Self::Rgba { space: ColorSpace::GenericRGB, r: conv(r), g: conv(g), b: conv(b), a }
            }
            (Self::Rgba { space: ColorSpace::GenericRGB, r, g, b, a }, ColorSpace::SRGB) => {
                let conv = |c: f64| if c <= 0.0 || c >= 1.0 { c } else { math::powf(c, 1.8 / 2.2) };
                Self::Rgba { space: ColorSpace::SRGB, r: conv(r), g: conv(g), b: conv(b), a }
            }
            (Self::Rgba { r, g, b, a, .. }, tgt) => Self::Rgba { space: tgt, r, g, b, a },
        }
    }

    /// Premultiplied 32-bit `0xRRGGBBAA` pixel value (for bitmap spec checks,
    /// e.g. `labelColor` dark -> `0xD8D8D8D8`, light -> `0x000000D8`).
    pub fn premultiplied_rgba8(self, dark: bool) -> u32 {
        let srgb = self.using_color_space(ColorSpace::SRGB, dark);
        let (r, g, b, a) = match srgb {
            Self::Rgba { r, g, b, a, .. } => (r, g, b, a),
            Self::Gray { white, a } => (white, white, white, a),
            Self::Catalog(_) => (0.0, 0.0, 0.0, 1.0),
        };
        let a_c = math::clamp(a, 0.0, 1.0);
        let pr = math::round(math::clamp(r, 0.0, 1.0) * a_c * 255.0) as u32;
        let pg = math::round(math::clamp(g, 0.0, 1.0) * a_c * 255.0) as u32;
        let pb = math::round(math::clamp(b, 0.0, 1.0) * a_c * 255.0) as u32;
        let pa = math::round(a_c * 255.0) as u32;
        (pr << 24) | (pg << 16) | (pb << 8) | pa
    }
}
