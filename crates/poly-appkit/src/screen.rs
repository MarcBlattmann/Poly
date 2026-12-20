//! `NSScreen` model (spec sheet `objc:NSScreen+@mainScreen`).

use crate::geometry::{EdgeInsets, Rect, Size};
use crate::window::{WindowStyleMask, frame_rect_for_content_rect};

/// Standard `deviceDescription` key names (`<AppKit/NSGraphics.h>`).
pub const DEVICE_BITS_PER_SAMPLE: &str = "NSDeviceBitsPerSample";
pub const DEVICE_COLOR_SPACE_NAME: &str = "NSDeviceColorSpaceName";
pub const DEVICE_IS_SCREEN: &str = "NSDeviceIsScreen";
pub const DEVICE_RESOLUTION: &str = "NSDeviceResolution";
pub const DEVICE_SIZE: &str = "NSDeviceSize";
pub const DEVICE_SCREEN_NUMBER: &str = "NSScreenNumber";
pub const CALIBRATED_RGB_COLOR_SPACE: &str = "NSCalibratedRGBColorSpace";

/// Typed representation of `NSScreen.deviceDescription` containing the exact
/// six spec'd keys.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceDescription {
    pub bits_per_sample: u32,
    pub color_space_name: &'static str,
    pub is_screen: &'static str,
    pub resolution: Size,
    pub size: Size,
    pub screen_number: u32,
}

impl DeviceDescription {
    pub const KEY_COUNT: usize = 6;

    pub const KEYS: [&'static str; Self::KEY_COUNT] = [
        DEVICE_BITS_PER_SAMPLE,
        DEVICE_COLOR_SPACE_NAME,
        DEVICE_IS_SCREEN,
        DEVICE_RESOLUTION,
        DEVICE_SIZE,
        DEVICE_SCREEN_NUMBER,
    ];
}

#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub screen_number: u32,
    pub frame: Rect,
    pub visible_frame: Rect,
    pub backing_scale_factor: f64,
    pub depth: u32,
    pub bits_per_sample: u32,
    pub color_space_name: &'static str,
    pub maximum_frames_per_second: u32,
    pub localized_name: &'static str,
    pub safe_area_insets: EdgeInsets,
}

impl Default for Screen {
    fn default() -> Self {
        Self::main_default()
    }
}

impl Screen {
    /// Default primary display (1512x982 pt at 2x scale, menu bar inset at top).
    pub const fn main_default() -> Self {
        Self {
            screen_number: 1,
            frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
            visible_frame: Rect::new(0.0, 0.0, 1512.0, 944.0),
            backing_scale_factor: 2.0,
            depth: 24,
            bits_per_sample: 8,
            color_space_name: CALIBRATED_RGB_COLOR_SPACE,
            maximum_frames_per_second: 60,
            localized_name: "Built-in Display",
            safe_area_insets: EdgeInsets::new(38.0, 0.0, 0.0, 0.0),
        }
    }

    pub fn device_description(&self) -> DeviceDescription {
        let dpi = 72.0 * self.backing_scale_factor;
        DeviceDescription {
            bits_per_sample: self.bits_per_sample,
            color_space_name: self.color_space_name,
            is_screen: "YES",
            resolution: Size::new(dpi, dpi),
            size: self.frame.size,
            screen_number: self.screen_number,
        }
    }

    /// `-[NSScreen convertRectToBacking:]`.
    #[inline]
    pub fn convert_rect_to_backing(&self, rect: Rect) -> Rect {
        rect.scale(self.backing_scale_factor, self.backing_scale_factor)
    }

    /// `-[NSScreen convertRectFromBacking:]`.
    #[inline]
    pub fn convert_rect_from_backing(&self, rect: Rect) -> Rect {
        let inv = if self.backing_scale_factor > 0.0 { 1.0 / self.backing_scale_factor } else { 1.0 };
        rect.scale(inv, inv)
    }

    /// `-[NSWindow constrainFrameRect:toScreen:]`.
    ///
    /// Moves a titled window positioned far below the screen up so its title
    /// bar fits within `visible_frame`, leaving `x` unchanged. Borderless
    /// windows are returned unchanged.
    pub fn constrain_frame_rect(&self, frame: Rect, style_mask: WindowStyleMask) -> Rect {
        if !style_mask.contains(WindowStyleMask::TITLED) {
            return frame;
        }
        let mut out = frame;
        let vis = self.visible_frame;
        let title_bar = frame_rect_for_content_rect(Rect::ZERO, style_mask).size.height;
        let top = out.origin.y + out.size.height;
        if top > vis.max_y() {
            out.origin.y = vis.max_y() - out.size.height;
        }
        if out.origin.y + out.size.height < vis.min_y() + title_bar {
            out.origin.y = vis.min_y() + title_bar - out.size.height;
        }
        out
    }
}
