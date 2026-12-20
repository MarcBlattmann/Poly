//! Core Direct2D math types and affine 3x2 matrices (`d2d1.h`, `d2d1helper.h`).

use core::f64::consts::PI;

/// `D2D1_POINT_2F`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point2F {
    pub x: f32,
    pub y: f32,
}

impl Point2F {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// `D2D1_SIZE_F`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SizeF {
    pub width: f32,
    pub height: f32,
}

impl SizeF {
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

/// `D2D1_SIZE_U`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SizeU {
    pub width: u32,
    pub height: u32,
}

impl SizeU {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

/// `D2D1_RECT_F`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl RectF {
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self { left, top, right, bottom }
    }

    pub fn width(self) -> f32 {
        self.right - self.left
    }

    pub fn height(self) -> f32 {
        self.bottom - self.top
    }

    pub fn is_empty(self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    pub fn normalized(self) -> Self {
        Self {
            left: self.left.min(self.right),
            top: self.top.min(self.bottom),
            right: self.left.max(self.right),
            bottom: self.top.max(self.bottom),
        }
    }

    pub fn intersect(self, other: Self) -> Self {
        let a = self.normalized();
        let b = other.normalized();
        let left = a.left.max(b.left);
        let top = a.top.max(b.top);
        let right = a.right.min(b.right);
        let bottom = a.bottom.min(b.bottom);
        if right <= left || bottom <= top { Self::new(0.0, 0.0, 0.0, 0.0) } else { Self::new(left, top, right, bottom) }
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self::new(
            self.left.min(other.left),
            self.top.min(other.top),
            self.right.max(other.right),
            self.bottom.max(other.bottom),
        )
    }

    pub fn contains(self, p: Point2F) -> bool {
        p.x >= self.left && p.x <= self.right && p.y >= self.top && p.y <= self.bottom
    }
}

/// `D2D1_RECT_U`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RectU {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl RectU {
    pub const fn new(left: u32, top: u32, right: u32, bottom: u32) -> Self {
        Self { left, top, right, bottom }
    }
}

/// `D2D1_ROUNDED_RECT`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RoundedRect {
    pub rect: RectF,
    pub radius_x: f32,
    pub radius_y: f32,
}

/// `D2D1_ELLIPSE`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ellipse {
    pub point: Point2F,
    pub radius_x: f32,
    pub radius_y: f32,
}

/// `D2D1_COLOR_F` (straight RGBA floats in `[0, 1]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ColorF {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl ColorF {
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    pub const TRANSPARENT: Self = Self::rgba(0.0, 0.0, 0.0, 0.0);
    pub const BLACK: Self = Self::rgb(0.0, 0.0, 0.0);
    pub const WHITE: Self = Self::rgb(1.0, 1.0, 1.0);

    pub fn clamped(self) -> Self {
        Self { r: clamp01(self.r), g: clamp01(self.g), b: clamp01(self.b), a: clamp01(self.a) }
    }

    pub fn with_opacity(self, opacity: f32) -> Self {
        Self { a: clamp01(self.a * opacity), ..self.clamped() }
    }

    /// Convert to premultiplied BGRA8 bytes `[b, g, r, a]`.
    pub fn to_premul_bgra8(self) -> [u8; 4] {
        let c = self.clamped();
        let b = float_to_u8(c.b * c.a);
        let g = float_to_u8(c.g * c.a);
        let r = float_to_u8(c.r * c.a);
        let a = float_to_u8(c.a);
        [b, g, r, a]
    }

    /// Convert to straight BGRA8 bytes `[b, g, r, a]`.
    pub fn to_straight_bgra8(self) -> [u8; 4] {
        let c = self.clamped();
        [float_to_u8(c.b), float_to_u8(c.g), float_to_u8(c.r), float_to_u8(c.a)]
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        let u = 1.0 - t;
        Self {
            r: self.r * u + other.r * t,
            g: self.g * u + other.g * t,
            b: self.b * u + other.b * t,
            a: self.a * u + other.a * t,
        }
    }
}

#[inline]
pub fn clamp01(v: f32) -> f32 {
    if v.is_nan() || v <= 0.0 {
        0.0
    } else if v >= 1.0 {
        1.0
    } else {
        v
    }
}

#[inline]
pub fn float_to_u8(v: f32) -> u8 {
    (clamp01(v) * 255.0 + 0.5) as u8
}

/// Exact rounded `(x + 127) / 255` for `0 <= x <= 65025`.
#[inline(always)]
pub(crate) fn div255(x: u32) -> u32 {
    let t = x + 128;
    (t + (t >> 8)) >> 8
}

/// Exact rounded `(c * f + 127) / 255` for two 8-bit channels packed in bits `0..8` and `16..24`.
#[inline(always)]
pub(crate) fn mul_div255_pair(pair: u32, factor: u32) -> u32 {
    let prod = pair * factor + 0x0080_0080;
    ((prod + ((prod >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF
}

/// Saturating add of two 8-bit channels packed in bits `0..8` and `16..24`.
#[inline(always)]
pub(crate) fn sat_add_pair(a: u32, b: u32) -> u32 {
    let sum = a + b;
    let carry = sum & 0x0100_0100;
    let mask = carry - (carry >> 8);
    (sum | mask) & 0x00FF_00FF
}

/// Scale all four 8-bit channels of a packed BGRA8 `u32` by `factor` (`0..=255`).
#[inline(always)]
pub(crate) fn scale_bgra_u32(px: u32, factor: u32) -> u32 {
    let rb = mul_div255_pair(px & 0x00FF_00FF, factor);
    let ag = mul_div255_pair((px >> 8) & 0x00FF_00FF, factor);
    rb | (ag << 8)
}

/// Branchless premultiplied source-over blend of packed BGRA8 `src` onto packed BGRA8 `dst`
/// (exact for `sa == 0`, `sa == 255`, and all intermediate alpha; auto-vectorizable).
#[inline(always)]
pub(crate) fn blend_premul_u32_branchless(dst: u32, src: u32) -> u32 {
    let inv_a = 255 - (src >> 24);
    let d_rb = mul_div255_pair(dst & 0x00FF_00FF, inv_a);
    let d_ag = mul_div255_pair((dst >> 8) & 0x00FF_00FF, inv_a);
    let rb = sat_add_pair(src & 0x00FF_00FF, d_rb);
    let ag = sat_add_pair((src >> 8) & 0x00FF_00FF, d_ag);
    rb | (ag << 8)
}

/// Premultiplied source-over blend of packed BGRA8 `src` onto packed BGRA8 `dst`.
#[inline(always)]
pub(crate) fn blend_premul_u32(dst: u32, src: u32) -> u32 {
    let sa = src >> 24;
    if sa == 0 {
        return dst;
    }
    if sa == 255 {
        return src;
    }
    let inv_a = 255 - sa;
    let d_rb = mul_div255_pair(dst & 0x00FF_00FF, inv_a);
    let d_ag = mul_div255_pair((dst >> 8) & 0x00FF_00FF, inv_a);
    let rb = sat_add_pair(src & 0x00FF_00FF, d_rb);
    let ag = sat_add_pair((src >> 8) & 0x00FF_00FF, d_ag);
    rb | (ag << 8)
}

/// Premultiplied source-over blend where `src_rb`, `src_ag`, and `inv_a` are hoisted out of a span loop.
/// Caller guarantees `src` is a valid premultiplied color (`b, g, r <= a`), so no lane can overflow 255.
#[inline(always)]
pub(crate) fn blend_premul_u32_hoisted(dst: u32, src_rb: u32, src_ag: u32, inv_a: u32) -> u32 {
    let d_rb = mul_div255_pair(dst & 0x00FF_00FF, inv_a);
    let d_ag = mul_div255_pair((dst >> 8) & 0x00FF_00FF, inv_a);
    (src_rb + d_rb) | ((src_ag + d_ag) << 8)
}

/// Pack premultiplied RGBA floats `[r, g, b, a]` into BGRA8 `u32`.
#[inline(always)]
pub(crate) fn premul_f32_to_bgra_u32(rgba: [f32; 4]) -> u32 {
    let b = u32::from(float_to_u8(rgba[2]));
    let g = u32::from(float_to_u8(rgba[1]));
    let r = u32::from(float_to_u8(rgba[0]));
    let a = u32::from(float_to_u8(rgba[3]));
    b | (g << 8) | (r << 16) | (a << 24)
}

/// Source-over blend of premultiplied source RGBA floats `[r, g, b, a]` onto BGRA8 pixel.
#[inline]
pub fn blend_premul_bgra8(dst: &mut [u8; 4], src_r: f32, src_g: f32, src_b: f32, src_a: f32) {
    let a = clamp01(src_a);
    if a <= 0.0 {
        return;
    }
    if a >= 1.0 {
        dst[0] = float_to_u8(src_b);
        dst[1] = float_to_u8(src_g);
        dst[2] = float_to_u8(src_r);
        dst[3] = 255;
        return;
    }
    let inv = 1.0 - a;
    let db = f32::from(dst[0]) / 255.0;
    let dg = f32::from(dst[1]) / 255.0;
    let dr = f32::from(dst[2]) / 255.0;
    let da = f32::from(dst[3]) / 255.0;
    dst[0] = float_to_u8(src_b + db * inv);
    dst[1] = float_to_u8(src_g + dg * inv);
    dst[2] = float_to_u8(src_r + dr * inv);
    dst[3] = float_to_u8(a + da * inv);
}

/// Source-over blend of straight color `color` with coverage `cov` (`[0, 1]`) onto BGRA8 pixel.
#[inline]
pub fn blend_color_coverage(dst: &mut [u8; 4], color: ColorF, cov: f32) {
    let a = clamp01(color.a) * clamp01(cov);
    if a <= 0.0 {
        return;
    }
    blend_premul_bgra8(dst, clamp01(color.r) * a, clamp01(color.g) * a, clamp01(color.b) * a, a);
}

/// `D2D1_MATRIX_3X2_F`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix3x2F {
    pub m11: f32,
    pub m12: f32,
    pub m21: f32,
    pub m22: f32,
    pub dx: f32,
    pub dy: f32,
}

impl Default for Matrix3x2F {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Matrix3x2F {
    pub const IDENTITY: Self = Self { m11: 1.0, m12: 0.0, m21: 0.0, m22: 1.0, dx: 0.0, dy: 0.0 };

    pub const fn new(m11: f32, m12: f32, m21: f32, m22: f32, dx: f32, dy: f32) -> Self {
        Self { m11, m12, m21, m22, dx, dy }
    }

    pub const fn translation(x: f32, y: f32) -> Self {
        Self { m11: 1.0, m12: 0.0, m21: 0.0, m22: 1.0, dx: x, dy: y }
    }

    pub fn scale(sx: f32, sy: f32, center: Point2F) -> Self {
        Self { m11: sx, m12: 0.0, m21: 0.0, m22: sy, dx: center.x - sx * center.x, dy: center.y - sy * center.y }
    }

    /// `D2D1MakeRotateMatrix(angle, center, matrix)`: clockwise rotation in degrees (y-down).
    pub fn rotation(angle_deg: f32, center: Point2F) -> Self {
        let rad = f64::from(angle_deg) * (PI / 180.0);
        let c = poly_libm::cos(rad) as f32;
        let s = poly_libm::sin(rad) as f32;
        let dx = center.x - c * center.x + s * center.y;
        let dy = center.y - s * center.x - c * center.y;
        Self { m11: c, m12: s, m21: -s, m22: c, dx, dy }
    }

    /// `D2D1MakeSkewMatrix(angleX, angleY, center, matrix)`: skew angles in degrees.
    pub fn skew(angle_x_deg: f32, angle_y_deg: f32, center: Point2F) -> Self {
        let tx = poly_libm::tan(f64::from(angle_x_deg) * (PI / 180.0)) as f32;
        let ty = poly_libm::tan(f64::from(angle_y_deg) * (PI / 180.0)) as f32;
        let dx = -center.y * tx;
        let dy = -center.x * ty;
        Self { m11: 1.0, m12: ty, m21: tx, m22: 1.0, dx, dy }
    }

    pub fn determinant(self) -> f32 {
        self.m11 * self.m22 - self.m12 * self.m21
    }

    /// `D2D1IsMatrixInvertible`.
    pub fn is_invertible(self) -> bool {
        let d = self.determinant();
        d.is_finite() && d.abs() > 1e-12
    }

    /// `D2D1InvertMatrix`: returns the inverse if invertible.
    pub fn invert(self) -> Option<Self> {
        let det = self.determinant();
        if !det.is_finite() || det.abs() <= 1e-12 {
            return None;
        }
        let inv = 1.0 / det;
        Some(Self {
            m11: self.m22 * inv,
            m12: -self.m12 * inv,
            m21: -self.m21 * inv,
            m22: self.m11 * inv,
            dx: (self.m21 * self.dy - self.m22 * self.dx) * inv,
            dy: (self.m12 * self.dx - self.m11 * self.dy) * inv,
        })
    }

    /// Direct2D row-vector multiplication: `self * rhs` applies `self` first, then `rhs`.
    pub fn multiply(self, rhs: Self) -> Self {
        Self {
            m11: self.m11 * rhs.m11 + self.m12 * rhs.m21,
            m12: self.m11 * rhs.m12 + self.m12 * rhs.m22,
            m21: self.m21 * rhs.m11 + self.m22 * rhs.m21,
            m22: self.m21 * rhs.m12 + self.m22 * rhs.m22,
            dx: self.dx * rhs.m11 + self.dy * rhs.m21 + rhs.dx,
            dy: self.dx * rhs.m12 + self.dy * rhs.m22 + rhs.dy,
        }
    }

    pub fn transform_point(self, p: Point2F) -> Point2F {
        Point2F { x: p.x * self.m11 + p.y * self.m21 + self.dx, y: p.x * self.m12 + p.y * self.m22 + self.dy }
    }

    pub fn transform_vector(self, p: Point2F) -> Point2F {
        Point2F { x: p.x * self.m11 + p.y * self.m21, y: p.x * self.m12 + p.y * self.m22 }
    }

    pub fn is_identity(self) -> bool {
        self.is_translation() && self.dx == 0.0 && self.dy == 0.0
    }

    pub fn is_translation(self) -> bool {
        self.m11 == 1.0 && self.m12 == 0.0 && self.m21 == 0.0 && self.m22 == 1.0
    }

    pub fn is_axis_aligned(self) -> bool {
        self.m12.abs() < 1e-6 && self.m21.abs() < 1e-6
    }

    pub fn average_scale(self) -> f32 {
        let sx = sqrt_f32(self.m11 * self.m11 + self.m12 * self.m12);
        let sy = sqrt_f32(self.m21 * self.m21 + self.m22 * self.m22);
        0.5 * (sx + sy)
    }

    /// Transform a rectangle and return its axis-aligned bounding box.
    pub fn transform_rect_bounds(self, r: RectF) -> RectF {
        let corners = [
            self.transform_point(Point2F::new(r.left, r.top)),
            self.transform_point(Point2F::new(r.right, r.top)),
            self.transform_point(Point2F::new(r.right, r.bottom)),
            self.transform_point(Point2F::new(r.left, r.bottom)),
        ];
        let mut left = corners[0].x;
        let mut right = corners[0].x;
        let mut top = corners[0].y;
        let mut bottom = corners[0].y;
        for p in &corners[1..] {
            left = left.min(p.x);
            right = right.max(p.x);
            top = top.min(p.y);
            bottom = bottom.max(p.y);
        }
        RectF::new(left, top, right, bottom)
    }
}

#[inline]
pub fn floor_f32(v: f32) -> f32 {
    let t = v as i64 as f32;
    if t > v { t - 1.0 } else { t }
}

#[inline]
pub fn ceil_f32(v: f32) -> f32 {
    let t = v as i64 as f32;
    if t < v { t + 1.0 } else { t }
}

#[inline]
pub fn sqrt_f32(v: f32) -> f32 {
    if v <= 0.0 { 0.0 } else { poly_libm::sqrt(f64::from(v)) as f32 }
}

#[inline]
pub fn sin_f32(v: f32) -> f32 {
    poly_libm::sin(f64::from(v)) as f32
}

#[inline]
pub fn cos_f32(v: f32) -> f32 {
    poly_libm::cos(f64::from(v)) as f32
}

#[inline]
pub fn atan2_f32(y: f32, x: f32) -> f32 {
    poly_libm::atan2(f64::from(y), f64::from(x)) as f32
}

#[inline]
pub fn acos_f32(v: f32) -> f32 {
    poly_libm::acos(f64::from(v).clamp(-1.0, 1.0)) as f32
}
