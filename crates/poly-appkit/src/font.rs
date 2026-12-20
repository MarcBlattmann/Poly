//! `NSFont` model (spec sheet `objc:NSFont+systemFontOfSize:`).

use crate::geometry::Rect;
use crate::view::ControlSize;
use alloc::string::String;

/// Standard `NSFontWeight` constants (`<AppKit/NSFontDescriptor.h>`).
pub const FONT_WEIGHT_ULTRA_LIGHT: f64 = -0.8;
pub const FONT_WEIGHT_THIN: f64 = -0.6;
pub const FONT_WEIGHT_LIGHT: f64 = -0.4;
pub const FONT_WEIGHT_REGULAR: f64 = 0.0;
pub const FONT_WEIGHT_MEDIUM: f64 = 0.23;
pub const FONT_WEIGHT_SEMIBOLD: f64 = 0.3;
pub const FONT_WEIGHT_BOLD: f64 = 0.4;
pub const FONT_WEIGHT_HEAVY: f64 = 0.56;
pub const FONT_WEIGHT_BLACK: f64 = 0.62;

pub const SYSTEM_FONT_SIZE: f64 = 13.0;
pub const SMALL_SYSTEM_FONT_SIZE: f64 = 11.0;
pub const LABEL_FONT_SIZE: f64 = 10.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Font {
    pub font_name: String,
    pub family_name: String,
    pub display_name: String,
    pub point_size: f64,
    pub weight: f64,
    pub fixed_pitch: bool,
    pub italic_angle: f64,
}

impl Font {
    /// Resolves `size <= 0.0` to the default 13 pt system font size.
    #[inline]
    fn normalize_size(size: f64, default: f64) -> f64 {
        if size <= 0.0 { default } else { size }
    }

    pub fn system_font(size: f64) -> Self {
        Self::system_font_with_weight(size, FONT_WEIGHT_REGULAR)
    }

    pub fn bold_system_font(size: f64) -> Self {
        let s = Self::normalize_size(size, SYSTEM_FONT_SIZE);
        Self {
            font_name: String::from(".AppleSystemUIFontBold"),
            family_name: String::from(".AppleSystemUIFont"),
            display_name: String::from("System Font Bold"),
            point_size: s,
            weight: FONT_WEIGHT_BOLD,
            fixed_pitch: false,
            italic_angle: 0.0,
        }
    }

    pub fn system_font_with_weight(size: f64, weight: f64) -> Self {
        let s = Self::normalize_size(size, SYSTEM_FONT_SIZE);
        let (name, display) = if weight >= FONT_WEIGHT_BLACK {
            (".AppleSystemUIFontBlack", "System Font Black")
        } else if weight >= FONT_WEIGHT_HEAVY {
            (".AppleSystemUIFontHeavy", "System Font Heavy")
        } else if weight >= FONT_WEIGHT_BOLD {
            (".AppleSystemUIFontBold", "System Font Bold")
        } else if weight >= FONT_WEIGHT_SEMIBOLD {
            (".AppleSystemUIFontDemi", "System Font Semibold")
        } else if weight >= FONT_WEIGHT_MEDIUM {
            (".AppleSystemUIFontMedium", "System Font Medium")
        } else if weight <= FONT_WEIGHT_LIGHT {
            (".AppleSystemUIFontLight", "System Font Light")
        } else {
            (".AppleSystemUIFont", "System Font Regular")
        };
        Self {
            font_name: String::from(name),
            family_name: String::from(".AppleSystemUIFont"),
            display_name: String::from(display),
            point_size: s,
            weight,
            fixed_pitch: false,
            italic_angle: 0.0,
        }
    }

    pub fn monospaced_system_font(size: f64, weight: f64) -> Self {
        let s = Self::normalize_size(size, SYSTEM_FONT_SIZE);
        Self {
            font_name: String::from(".AppleSystemUIFontMonospaced-Regular"),
            family_name: String::from(".AppleSystemUIFontMonospaced"),
            display_name: String::from("SF Mono Regular"),
            point_size: s,
            weight,
            fixed_pitch: true,
            italic_angle: 0.0,
        }
    }

    pub fn monospaced_digit_system_font(size: f64, weight: f64) -> Self {
        let s = Self::normalize_size(size, SYSTEM_FONT_SIZE);
        Self {
            font_name: String::from(".SFNS-Regular"),
            family_name: String::from(".AppleSystemUIFont"),
            display_name: String::from("System Font Regular"),
            point_size: s,
            weight,
            fixed_pitch: false,
            italic_angle: 0.0,
        }
    }

    pub fn message_font(size: f64) -> Self {
        Self::system_font(Self::normalize_size(size, SYSTEM_FONT_SIZE))
    }

    pub fn menu_font(size: f64) -> Self {
        Self::system_font(Self::normalize_size(size, SYSTEM_FONT_SIZE))
    }

    pub fn control_content_font(size: f64) -> Self {
        Self::system_font(Self::normalize_size(size, 12.0))
    }

    pub fn title_bar_font(size: f64) -> Self {
        let s = Self::normalize_size(size, SYSTEM_FONT_SIZE);
        Self {
            font_name: String::from(".AppleSystemUIFaceHeadline"),
            family_name: String::from(".AppleSystemUIFont"),
            display_name: String::from("System Font Headline"),
            point_size: s,
            weight: FONT_WEIGHT_BOLD,
            fixed_pitch: false,
            italic_angle: 0.0,
        }
    }

    pub fn user_font(size: f64) -> Self {
        let s = Self::normalize_size(size, 12.0);
        Self {
            font_name: String::from("Helvetica"),
            family_name: String::from("Helvetica"),
            display_name: String::from("Helvetica"),
            point_size: s,
            weight: FONT_WEIGHT_REGULAR,
            fixed_pitch: false,
            italic_angle: 0.0,
        }
    }

    pub fn user_fixed_pitch_font(size: f64) -> Self {
        let s = Self::normalize_size(size, 11.0);
        Self {
            font_name: String::from("Menlo-Regular"),
            family_name: String::from("Menlo"),
            display_name: String::from("Menlo Regular"),
            point_size: s,
            weight: FONT_WEIGHT_REGULAR,
            fixed_pitch: true,
            italic_angle: 0.0,
        }
    }

    /// `+[NSFont systemFontSizeForControlSize:]`.
    pub const fn system_font_size_for_control_size(size: ControlSize) -> f64 {
        match size {
            ControlSize::Regular | ControlSize::Large => 13.0,
            ControlSize::Small => 11.0,
            ControlSize::Mini => 9.0,
        }
    }

    /// Equality matches font name and point size.
    pub fn is_equal(&self, other: &Self) -> bool {
        self.font_name == other.font_name && (self.point_size - other.point_size).abs() < 1e-9
    }

    pub fn ascender(&self) -> f64 {
        let factor = if self.font_name == "Helvetica" { 9.24 / 12.0 } else { 12.57 / 13.0 };
        self.point_size * factor
    }

    pub fn descender(&self) -> f64 {
        let factor = if self.font_name == "Helvetica" { -2.76 / 12.0 } else { -2.74 / 13.0 };
        self.point_size * factor
    }

    pub fn leading(&self) -> f64 {
        0.0
    }

    pub fn cap_height(&self) -> f64 {
        self.point_size * (9.16 / 13.0)
    }

    pub fn x_height(&self) -> f64 {
        self.point_size * (6.84 / 13.0)
    }

    pub fn bounding_rect_for_font(&self) -> Rect {
        let scale = self.point_size / 13.0;
        Rect::new(-8.39 * scale, -3.58 * scale, 40.45 * scale, 16.02 * scale)
    }

    /// Linearly scaled character advance estimate matching spec ratios (`'H'`
    /// advance 9.57 at 13 pt, `"HH"` is exactly `2 * advance('H')`).
    pub fn advance_for_char(&self, ch: char) -> f64 {
        let scale = self.point_size / 13.0;
        if self.fixed_pitch {
            return 7.8 * scale;
        }
        let base = match ch {
            'H' => 9.57,
            'W' | 'M' => 11.2,
            'i' | 'l' | 'I' | '.' | ',' | ':' | ';' | '!' | '\'' => 3.2,
            ' ' => 3.5,
            't' | 'f' | 'r' | 'j' => 4.2,
            'A'..='Z' => 8.4,
            '0'..='9' => 7.2,
            _ => 6.0,
        };
        base * scale
    }

    pub fn measure_text_width(&self, text: &str) -> f64 {
        text.chars().map(|c| self.advance_for_char(c)).sum()
    }
}
