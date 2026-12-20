//! 2D geometry types and affine transforms matching `<CoreGraphics/CGGeometry.h>`
//! and `<CoreGraphics/CGAffineTransform.h>`.

use poly_libm::trig;

/// `CGPoint` (two `f64` values on 64-bit macOS).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn apply(self, t: AffineTransform) -> Self {
        Self { x: t.a * self.x + t.c * self.y + t.tx, y: t.b * self.x + t.d * self.y + t.ty }
    }
}

/// `CGSize`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

impl Size {
    pub const ZERO: Self = Self { width: 0.0, height: 0.0 };

    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }

    pub fn apply(self, t: AffineTransform) -> Self {
        Self { width: t.a * self.width + t.c * self.height, height: t.b * self.width + t.d * self.height }
    }
}

/// `CGRect`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub origin: Point,
    pub size: Size,
}

impl Rect {
    pub const ZERO: Self = Self { origin: Point::ZERO, size: Size::ZERO };

    pub const NULL: Self =
        Self { origin: Point { x: f64::INFINITY, y: f64::INFINITY }, size: Size { width: 0.0, height: 0.0 } };

    pub const INFINITE: Self = Self {
        origin: Point { x: -f64::MAX / 2.0, y: -f64::MAX / 2.0 },
        size: Size { width: f64::MAX, height: f64::MAX },
    };

    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { origin: Point { x, y }, size: Size { width, height } }
    }

    pub fn is_null(self) -> bool {
        self.origin.x == f64::INFINITY && self.origin.y == f64::INFINITY
    }

    pub fn is_infinite(self) -> bool {
        self.origin.x == Self::INFINITE.origin.x
            && self.origin.y == Self::INFINITE.origin.y
            && self.size.width == Self::INFINITE.size.width
            && self.size.height == Self::INFINITE.size.height
    }

    pub fn is_empty(self) -> bool {
        self.is_null()
            || self.size.width == 0.0
            || self.size.height == 0.0
            || self.origin.x.is_nan()
            || self.origin.y.is_nan()
            || self.size.width.is_nan()
            || self.size.height.is_nan()
    }

    pub fn standardize(self) -> Self {
        if self.is_null() {
            return Self::NULL;
        }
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

    pub fn min_x(self) -> f64 {
        self.standardize().origin.x
    }
    pub fn min_y(self) -> f64 {
        self.standardize().origin.y
    }
    pub fn max_x(self) -> f64 {
        let s = self.standardize();
        s.origin.x + s.size.width
    }
    pub fn max_y(self) -> f64 {
        let s = self.standardize();
        s.origin.y + s.size.height
    }
    pub fn mid_x(self) -> f64 {
        let s = self.standardize();
        s.origin.x + s.size.width * 0.5
    }
    pub fn mid_y(self) -> f64 {
        let s = self.standardize();
        s.origin.y + s.size.height * 0.5
    }
    pub fn width(self) -> f64 {
        self.size.width.abs()
    }
    pub fn height(self) -> f64 {
        self.size.height.abs()
    }

    pub fn equal_to(self, other: Self) -> bool {
        if self.is_null() && other.is_null() {
            return true;
        }
        if self.is_null() || other.is_null() {
            return false;
        }
        let a = self.standardize();
        let b = other.standardize();
        a == b
    }

    pub fn intersection(self, other: Self) -> Self {
        if self.is_null() || other.is_null() {
            return Self::NULL;
        }
        let a = self.standardize();
        let b = other.standardize();
        let x0 = a.origin.x.max(b.origin.x);
        let y0 = a.origin.y.max(b.origin.y);
        let x1 = (a.origin.x + a.size.width).min(b.origin.x + b.size.width);
        let y1 = (a.origin.y + a.size.height).min(b.origin.y + b.size.height);
        if x1 < x0 || y1 < y0 { Self::NULL } else { Self::new(x0, y0, x1 - x0, y1 - y0) }
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_null() {
            return other.standardize();
        }
        if other.is_null() {
            return self.standardize();
        }
        let a = self.standardize();
        let b = other.standardize();
        let x0 = a.origin.x.min(b.origin.x);
        let y0 = a.origin.y.min(b.origin.y);
        let x1 = (a.origin.x + a.size.width).max(b.origin.x + b.size.width);
        let y1 = (a.origin.y + a.size.height).max(b.origin.y + b.size.height);
        Self::new(x0, y0, x1 - x0, y1 - y0)
    }

    pub fn contains_point(self, p: Point) -> bool {
        if self.is_empty() {
            return false;
        }
        let r = self.standardize();
        p.x >= r.origin.x && p.x < r.origin.x + r.size.width && p.y >= r.origin.y && p.y < r.origin.y + r.size.height
    }

    pub fn apply(self, t: AffineTransform) -> Self {
        if self.is_null() {
            return Self::NULL;
        }
        if self.is_infinite() {
            return Self::INFINITE;
        }
        if t.is_identity() {
            return self.standardize();
        }
        let s = self.standardize();
        let p0 = Point::new(s.origin.x, s.origin.y).apply(t);
        let p1 = Point::new(s.origin.x + s.size.width, s.origin.y).apply(t);
        let p2 = Point::new(s.origin.x, s.origin.y + s.size.height).apply(t);
        let p3 = Point::new(s.origin.x + s.size.width, s.origin.y + s.size.height).apply(t);
        let min_x = p0.x.min(p1.x).min(p2.x).min(p3.x);
        let max_x = p0.x.max(p1.x).max(p2.x).max(p3.x);
        let min_y = p0.y.min(p1.y).min(p2.y).min(p3.y);
        let max_y = p0.y.max(p1.y).max(p2.y).max(p3.y);
        Self::new(min_x, min_y, max_x - min_x, max_y - min_y)
    }
}

/// `CGAffineTransform` using CoreGraphics' row-vector convention:
/// `[x' y' 1] = [x y 1] * [a b 0; c d 0; tx ty 1]`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AffineTransform {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

impl Default for AffineTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl AffineTransform {
    pub const IDENTITY: Self = Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 };

    pub const fn new(a: f64, b: f64, c: f64, d: f64, tx: f64, ty: f64) -> Self {
        Self { a, b, c, d, tx, ty }
    }

    pub const fn make_translation(tx: f64, ty: f64) -> Self {
        Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx, ty }
    }

    pub const fn make_scale(sx: f64, sy: f64) -> Self {
        Self { a: sx, b: 0.0, c: 0.0, d: sy, tx: 0.0, ty: 0.0 }
    }

    pub fn make_rotation(angle: f64) -> Self {
        let s = trig::sin(angle);
        let c = trig::cos(angle);
        Self { a: c, b: s, c: -s, d: c, tx: 0.0, ty: 0.0 }
    }

    pub fn is_identity(self) -> bool {
        self.a == 1.0 && self.b == 0.0 && self.c == 0.0 && self.d == 1.0 && self.tx == 0.0 && self.ty == 0.0
    }

    pub fn equal_to(self, other: Self) -> bool {
        self == other
    }

    /// `CGAffineTransformConcat(self, t2)` = `self` followed by `t2`.
    pub fn concat(self, t2: Self) -> Self {
        Self {
            a: self.a * t2.a + self.b * t2.c,
            b: self.a * t2.b + self.b * t2.d,
            c: self.c * t2.a + self.d * t2.c,
            d: self.c * t2.b + self.d * t2.d,
            tx: self.tx * t2.a + self.ty * t2.c + t2.tx,
            ty: self.tx * t2.b + self.ty * t2.d + t2.ty,
        }
    }

    /// `CGAffineTransformTranslate(self, tx, ty)` = `concat(make_translation, self)`.
    pub fn translate(self, tx: f64, ty: f64) -> Self {
        Self::make_translation(tx, ty).concat(self)
    }

    /// `CGAffineTransformScale(self, sx, sy)` = `concat(make_scale, self)`.
    pub fn scale(self, sx: f64, sy: f64) -> Self {
        Self::make_scale(sx, sy).concat(self)
    }

    /// `CGAffineTransformRotate(self, angle)` = `concat(make_rotation, self)`.
    pub fn rotate(self, angle: f64) -> Self {
        Self::make_rotation(angle).concat(self)
    }

    /// `CGAffineTransformInvert(self)`. Returns `self` unchanged if singular.
    pub fn invert(self) -> Self {
        let det = self.a * self.d - self.b * self.c;
        if det == 0.0 || det.is_nan() {
            return self;
        }
        let inv = 1.0 / det;
        Self {
            a: self.d * inv,
            b: -self.b * inv,
            c: -self.c * inv,
            d: self.a * inv,
            tx: (self.c * self.ty - self.d * self.tx) * inv,
            ty: (self.b * self.tx - self.a * self.ty) * inv,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concat_order_matches_spec() {
        let t = AffineTransform::make_translation(10.0, 20.0);
        let s = AffineTransform::make_scale(2.0, 3.0);
        assert_eq!(t.concat(s), AffineTransform::new(2.0, 0.0, 0.0, 3.0, 20.0, 60.0));
        assert_eq!(s.concat(t), AffineTransform::new(2.0, 0.0, 0.0, 3.0, 10.0, 20.0));
        assert!(AffineTransform::IDENTITY.is_identity());
        assert!(!t.is_identity());
        assert_eq!(t.concat(AffineTransform::IDENTITY), t);
        assert_eq!(s.translate(10.0, 20.0), t.concat(s));
        assert_eq!(t.scale(2.0, 3.0), s.concat(t));
    }

    #[test]
    fn invert_and_rect_apply_match_spec() {
        assert_eq!(
            AffineTransform::make_translation(10.0, 20.0).invert(),
            AffineTransform::new(1.0, 0.0, 0.0, 1.0, -10.0, -20.0)
        );
        assert_eq!(AffineTransform::make_scale(2.0, 4.0).invert(), AffineTransform::new(0.5, 0.0, 0.0, 0.25, 0.0, 0.0));
        let singular = AffineTransform::new(1.0, 2.0, 2.0, 4.0, 3.0, 4.0);
        assert_eq!(singular.invert(), singular);
        let zero = AffineTransform::new(0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        assert_eq!(zero.invert(), zero);

        let m = AffineTransform::new(2.0, 0.0, 0.0, 4.0, 5.0, 6.0);
        let p = Point::new(3.0, 4.0);
        assert_eq!(p.apply(m).apply(m.invert()), p);

        let r = Rect::new(1.0, 2.0, 4.0, 2.0);
        let rot = r.apply(AffineTransform::make_rotation(core::f64::consts::FRAC_PI_2));
        assert!((rot.origin.x - (-4.0)).abs() < 1e-12);
        assert!((rot.origin.y - 1.0).abs() < 1e-12);
        assert!((rot.size.width - 2.0).abs() < 1e-12);
        assert!((rot.size.height - 4.0).abs() < 1e-12);

        let m2 = AffineTransform::new(2.0, 0.0, 0.0, -1.0, 3.0, 0.0);
        assert_eq!(r.apply(m2), Rect::new(5.0, -4.0, 8.0, 2.0));
        assert!(Rect::NULL.apply(m2).is_null());
    }

    #[test]
    fn rect_operations() {
        let neg = Rect::new(5.0, 6.0, -2.0, -3.0);
        assert_eq!(neg.standardize(), Rect::new(3.0, 3.0, 2.0, 3.0));
        assert!(Rect::NULL.is_empty());
        assert!(Rect::new(0.0, 0.0, 0.0, 5.0).is_empty());
        assert!(!Rect::INFINITE.is_empty());
        assert!(Rect::INFINITE.is_infinite());
        assert_eq!(
            Rect::new(0.0, 0.0, 4.0, 4.0).intersection(Rect::new(2.0, 2.0, 4.0, 4.0)),
            Rect::new(2.0, 2.0, 2.0, 2.0)
        );
        assert!(Rect::new(0.0, 0.0, 1.0, 1.0).intersection(Rect::new(5.0, 5.0, 1.0, 1.0)).is_null());
    }
}
