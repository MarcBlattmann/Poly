//! Core geometry types (`NSPoint`/`CGPoint`, `NSSize`/`CGSize`,
//! `NSRect`/`CGRect`, `NSEdgeInsets`, `CATransform3D`, and backing alignment).
//!
//! Layouts match the public macOS 64-bit ABI (`<CoreGraphics/CGGeometry.h>`,
//! `<AppKit/NSView.h>`, `<QuartzCore/CATransform3D.h>`).

use crate::math;

/// `CGPoint` / `NSPoint` (16 bytes, `repr(C)`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    #[inline]
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// `CGSize` / `NSSize` (16 bytes, `repr(C)`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

impl Size {
    pub const ZERO: Self = Self { width: 0.0, height: 0.0 };

    #[inline]
    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }
}

/// `CGRect` / `NSRect` (32 bytes, `repr(C)`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct Rect {
    pub origin: Point,
    pub size: Size,
}

impl Rect {
    pub const ZERO: Self = Self { origin: Point::ZERO, size: Size::ZERO };

    #[inline]
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { origin: Point::new(x, y), size: Size::new(width, height) }
    }

    #[inline]
    pub fn min_x(self) -> f64 {
        self.origin.x
    }

    #[inline]
    pub fn min_y(self) -> f64 {
        self.origin.y
    }

    #[inline]
    pub fn max_x(self) -> f64 {
        self.origin.x + self.size.width
    }

    #[inline]
    pub fn max_y(self) -> f64 {
        self.origin.y + self.size.height
    }

    #[inline]
    pub fn is_empty(self) -> bool {
        self.size.width <= 0.0 || self.size.height <= 0.0
    }

    /// Standardizes negative width or height as observed in `NSView.initWithFrame:`:
    /// `(5, 7, -10, -20)` becomes `(-5, -13, 10, 20)`.
    #[inline]
    pub fn standardize(self) -> Self {
        let (x, w) = if self.size.width < 0.0 {
            (self.origin.x + self.size.width, -self.size.width)
        } else {
            (self.origin.x, self.size.width)
        };
        let (y, h) = if self.size.height < 0.0 {
            (self.origin.y + self.size.height, -self.size.height)
        } else {
            (self.origin.y, self.size.height)
        };
        Self::new(x, y, w, h)
    }

    /// Intersection of two rectangles; returns `Rect::ZERO` if disjoint.
    #[inline]
    pub fn intersection(self, other: Self) -> Self {
        let a = self.standardize();
        let b = other.standardize();
        let x0 = math::max(a.min_x(), b.min_x());
        let y0 = math::max(a.min_y(), b.min_y());
        let x1 = math::min(a.max_x(), b.max_x());
        let y1 = math::min(a.max_y(), b.max_y());
        if x1 <= x0 || y1 <= y0 { Self::ZERO } else { Self::new(x0, y0, x1 - x0, y1 - y0) }
    }

    /// Union of two non-empty rectangles.
    #[inline]
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other.standardize();
        }
        if other.is_empty() {
            return self.standardize();
        }
        let a = self.standardize();
        let b = other.standardize();
        let x0 = math::min(a.min_x(), b.min_x());
        let y0 = math::min(a.min_y(), b.min_y());
        let x1 = math::max(a.max_x(), b.max_x());
        let y1 = math::max(a.max_y(), b.max_y());
        Self::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// True if `self` intersects `other` with positive area.
    #[inline]
    pub fn intersects(self, other: Self) -> bool {
        !self.intersection(other).is_empty()
    }

    /// True if `other` is completely contained inside `self`.
    #[inline]
    pub fn contains_rect(self, other: Self) -> bool {
        let a = self.standardize();
        let b = other.standardize();
        if a.is_empty() {
            return false;
        }
        b.min_x() >= a.min_x() && b.min_y() >= a.min_y() && b.max_x() <= a.max_x() && b.max_y() <= a.max_y()
    }

    /// Aligns edges to backing pixels for the given `scale` factor.
    pub fn backing_aligned(self, scale: f64, options: AlignmentOptions) -> Self {
        let s = if scale > 0.0 { scale } else { 1.0 };
        let r = self.standardize();
        let mut min_x = r.min_x() * s;
        let mut min_y = r.min_y() * s;
        let mut max_x = r.max_x() * s;
        let mut max_y = r.max_y() * s;

        let bits = options.0;
        if bits & AlignmentOptions::MIN_X_OUTWARD != 0 {
            min_x = math::floor(min_x);
        } else if bits & AlignmentOptions::MIN_X_INWARD != 0 {
            min_x = math::ceil(min_x);
        } else if bits & AlignmentOptions::MIN_X_NEAREST != 0 {
            min_x = math::round(min_x);
        }

        if bits & AlignmentOptions::MIN_Y_OUTWARD != 0 {
            min_y = math::floor(min_y);
        } else if bits & AlignmentOptions::MIN_Y_INWARD != 0 {
            min_y = math::ceil(min_y);
        } else if bits & AlignmentOptions::MIN_Y_NEAREST != 0 {
            min_y = math::round(min_y);
        }

        if bits & AlignmentOptions::MAX_X_OUTWARD != 0 {
            max_x = math::ceil(max_x);
        } else if bits & AlignmentOptions::MAX_X_INWARD != 0 {
            max_x = math::floor(max_x);
        } else if bits & AlignmentOptions::MAX_X_NEAREST != 0 {
            max_x = math::round(max_x);
        }

        if bits & AlignmentOptions::MAX_Y_OUTWARD != 0 {
            max_y = math::ceil(max_y);
        } else if bits & AlignmentOptions::MAX_Y_INWARD != 0 {
            max_y = math::floor(max_y);
        } else if bits & AlignmentOptions::MAX_Y_NEAREST != 0 {
            max_y = math::round(max_y);
        }

        let x = min_x / s;
        let y = min_y / s;
        let w = math::max(0.0, (max_x - min_x) / s);
        let h = math::max(0.0, (max_y - min_y) / s);
        Self::new(x, y, w, h)
    }

    #[inline]
    pub fn scale(self, sx: f64, sy: f64) -> Self {
        Self::new(self.origin.x * sx, self.origin.y * sy, self.size.width * sx, self.size.height * sy)
    }
}

/// `NSEdgeInsets` (32 bytes, `repr(C)`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct EdgeInsets {
    pub top: f64,
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
}

impl EdgeInsets {
    pub const ZERO: Self = Self { top: 0.0, left: 0.0, bottom: 0.0, right: 0.0 };

    #[inline]
    pub const fn new(top: f64, left: f64, bottom: f64, right: f64) -> Self {
        Self { top, left, bottom, right }
    }
}

/// `NSAlignmentOptions` constants (`<Foundation/NSGeometry.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AlignmentOptions(pub u64);

impl AlignmentOptions {
    pub const MIN_X_INWARD: u64 = 1 << 0;
    pub const MIN_Y_INWARD: u64 = 1 << 1;
    pub const MAX_X_INWARD: u64 = 1 << 2;
    pub const MAX_Y_INWARD: u64 = 1 << 3;
    pub const WIDTH_INWARD: u64 = 1 << 4;
    pub const HEIGHT_INWARD: u64 = 1 << 5;

    pub const MIN_X_OUTWARD: u64 = 1 << 8;
    pub const MIN_Y_OUTWARD: u64 = 1 << 9;
    pub const MAX_X_OUTWARD: u64 = 1 << 10;
    pub const MAX_Y_OUTWARD: u64 = 1 << 11;
    pub const WIDTH_OUTWARD: u64 = 1 << 12;
    pub const HEIGHT_OUTWARD: u64 = 1 << 13;

    pub const MIN_X_NEAREST: u64 = 1 << 16;
    pub const MIN_Y_NEAREST: u64 = 1 << 17;
    pub const MAX_X_NEAREST: u64 = 1 << 18;
    pub const MAX_Y_NEAREST: u64 = 1 << 19;

    pub const ALL_EDGES_INWARD: Self =
        Self(Self::MIN_X_INWARD | Self::MIN_Y_INWARD | Self::MAX_X_INWARD | Self::MAX_Y_INWARD);
    pub const ALL_EDGES_OUTWARD: Self =
        Self(Self::MIN_X_OUTWARD | Self::MIN_Y_OUTWARD | Self::MAX_X_OUTWARD | Self::MAX_Y_OUTWARD);
    pub const ALL_EDGES_NEAREST: Self =
        Self(Self::MIN_X_NEAREST | Self::MIN_Y_NEAREST | Self::MAX_X_NEAREST | Self::MAX_Y_NEAREST);
}

/// `CATransform3D` (`<QuartzCore/CATransform3D.h>`, 128 bytes, `repr(C)`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct Transform3D {
    pub m11: f64,
    pub m12: f64,
    pub m13: f64,
    pub m14: f64,
    pub m21: f64,
    pub m22: f64,
    pub m23: f64,
    pub m24: f64,
    pub m31: f64,
    pub m32: f64,
    pub m33: f64,
    pub m34: f64,
    pub m41: f64,
    pub m42: f64,
    pub m43: f64,
    pub m44: f64,
}

impl Transform3D {
    /// `CATransform3DIdentity`.
    pub const IDENTITY: Self = Self {
        m11: 1.0,
        m12: 0.0,
        m13: 0.0,
        m14: 0.0,
        m21: 0.0,
        m22: 1.0,
        m23: 0.0,
        m24: 0.0,
        m31: 0.0,
        m32: 0.0,
        m33: 1.0,
        m34: 0.0,
        m41: 0.0,
        m42: 0.0,
        m43: 0.0,
        m44: 1.0,
    };

    /// `CATransform3DMakeTranslation(tx, ty, tz)`.
    #[inline]
    pub const fn make_translation(tx: f64, ty: f64, tz: f64) -> Self {
        let mut t = Self::IDENTITY;
        t.m41 = tx;
        t.m42 = ty;
        t.m43 = tz;
        t
    }

    #[inline]
    pub fn is_identity(self) -> bool {
        self == Self::IDENTITY
    }
}

impl Default for Transform3D {
    fn default() -> Self {
        Self::IDENTITY
    }
}
