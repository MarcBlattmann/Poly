//! Foundation geometry helpers (`NSPoint`, `NSSize`, `NSRect` operations and
//! string formatters). Clean-room implementation from Apple's public
//! `NSGeometry.h` documentation.

use alloc::format;
use alloc::string::String;

/// Equivalent to `NSPoint` / `CGPoint`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// Equivalent to `NSSize` / `CGSize`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

/// Equivalent to `NSRect` / `CGRect`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub origin: Point,
    pub size: Size,
}

pub const ZERO_POINT: Point = Point { x: 0.0, y: 0.0 };
pub const ZERO_SIZE: Size = Size { width: 0.0, height: 0.0 };
pub const ZERO_RECT: Rect = Rect { origin: ZERO_POINT, size: ZERO_SIZE };

#[must_use]
pub fn equal_points(a: Point, b: Point) -> bool {
    a.x == b.x && a.y == b.y
}

#[must_use]
pub fn equal_sizes(a: Size, b: Size) -> bool {
    a.width == b.width && a.height == b.height
}

#[must_use]
pub fn equal_rects(a: Rect, b: Rect) -> bool {
    equal_points(a.origin, b.origin) && equal_sizes(a.size, b.size)
}

#[must_use]
pub fn is_empty_rect(r: Rect) -> bool {
    r.size.width <= 0.0 || r.size.height <= 0.0
}

#[must_use]
pub fn max_x(r: Rect) -> f64 {
    r.origin.x + r.size.width
}

#[must_use]
pub fn max_y(r: Rect) -> f64 {
    r.origin.y + r.size.height
}

#[must_use]
pub fn point_in_rect(p: Point, r: Rect) -> bool {
    p.x >= r.origin.x && p.x < max_x(r) && p.y >= r.origin.y && p.y < max_y(r)
}

#[must_use]
pub fn mouse_in_rect(p: Point, r: Rect, flipped: bool) -> bool {
    if p.x < r.origin.x || p.x >= max_x(r) {
        return false;
    }
    if flipped { p.y >= r.origin.y && p.y < max_y(r) } else { p.y > r.origin.y && p.y <= max_y(r) }
}

#[must_use]
pub fn contains_rect(outer: Rect, inner: Rect) -> bool {
    if is_empty_rect(outer) || is_empty_rect(inner) {
        return false;
    }
    outer.origin.x <= inner.origin.x
        && outer.origin.y <= inner.origin.y
        && max_x(outer) >= max_x(inner)
        && max_y(outer) >= max_y(inner)
}

#[must_use]
pub fn inset_rect(r: Rect, dx: f64, dy: f64) -> Rect {
    Rect {
        origin: Point { x: r.origin.x + dx, y: r.origin.y + dy },
        size: Size { width: r.size.width - 2.0 * dx, height: r.size.height - 2.0 * dy },
    }
}

#[must_use]
pub fn offset_rect(r: Rect, dx: f64, dy: f64) -> Rect {
    Rect { origin: Point { x: r.origin.x + dx, y: r.origin.y + dy }, size: r.size }
}

/// Floor/ceil helper avoiding `std` for `no_std` builds.
fn floor_f64(x: f64) -> f64 {
    let i = x as i64;
    if (i as f64) > x { (i - 1) as f64 } else { i as f64 }
}

fn ceil_f64(x: f64) -> f64 {
    let i = x as i64;
    if (i as f64) < x { (i + 1) as f64 } else { i as f64 }
}

#[must_use]
pub fn integral_rect(r: Rect) -> Rect {
    if is_empty_rect(r) {
        return ZERO_RECT;
    }
    let min_x = floor_f64(r.origin.x);
    let min_y = floor_f64(r.origin.y);
    let mx = ceil_f64(max_x(r));
    let my = ceil_f64(max_y(r));
    Rect { origin: Point { x: min_x, y: min_y }, size: Size { width: mx - min_x, height: my - min_y } }
}

#[must_use]
pub fn intersection_rect(a: Rect, b: Rect) -> Rect {
    if is_empty_rect(a) || is_empty_rect(b) {
        return ZERO_RECT;
    }
    let x0 = a.origin.x.max(b.origin.x);
    let y0 = a.origin.y.max(b.origin.y);
    let x1 = max_x(a).min(max_x(b));
    let y1 = max_y(a).min(max_y(b));
    if x1 <= x0 || y1 <= y0 {
        ZERO_RECT
    } else {
        Rect { origin: Point { x: x0, y: y0 }, size: Size { width: x1 - x0, height: y1 - y0 } }
    }
}

#[must_use]
pub fn string_from_point(p: Point) -> String {
    format!("{{{}, {}}}", p.x, p.y)
}

#[must_use]
pub fn string_from_rect(r: Rect) -> String {
    format!("{{{{{}, {}}}, {{{}, {}}}}}", r.origin.x, r.origin.y, r.size.width, r.size.height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equality_and_containment() {
        let a = Rect { origin: Point { x: 0.0, y: 0.0 }, size: Size { width: 100.0, height: 50.0 } };
        let b = Rect { origin: Point { x: 10.0, y: 5.0 }, size: Size { width: 20.0, height: 10.0 } };
        assert!(equal_rects(a, a));
        assert!(!equal_rects(a, b));
        assert!(equal_points(ZERO_POINT, Point { x: 0.0, y: 0.0 }));
        assert!(equal_sizes(ZERO_SIZE, Size { width: 0.0, height: 0.0 }));
        assert!(contains_rect(a, b));
        assert!(!contains_rect(b, a));
        assert!(!contains_rect(a, ZERO_RECT));
        assert!(point_in_rect(Point { x: 10.0, y: 5.0 }, b));
        assert!(!point_in_rect(Point { x: 30.0, y: 5.0 }, b));
        assert!(mouse_in_rect(Point { x: 10.0, y: 5.0 }, b, true));
        assert!(!mouse_in_rect(Point { x: 10.0, y: 5.0 }, b, false));
        assert!(mouse_in_rect(Point { x: 10.0, y: 15.0 }, b, false));
    }

    #[test]
    fn inset_offset_integral_intersection_format() {
        let r = Rect { origin: Point { x: 1.2, y: 2.3 }, size: Size { width: 10.4, height: 20.2 } };
        let ir = integral_rect(r);
        assert_eq!(ir, Rect { origin: Point { x: 1.0, y: 2.0 }, size: Size { width: 11.0, height: 21.0 } });
        let ins = inset_rect(ir, 2.0, 3.0);
        assert_eq!(ins, Rect { origin: Point { x: 3.0, y: 5.0 }, size: Size { width: 7.0, height: 15.0 } });
        let off = offset_rect(ins, -1.0, 4.0);
        assert_eq!(off, Rect { origin: Point { x: 2.0, y: 9.0 }, size: Size { width: 7.0, height: 15.0 } });
        let inter = intersection_rect(ir, off);
        assert_eq!(inter, Rect { origin: Point { x: 2.0, y: 9.0 }, size: Size { width: 7.0, height: 14.0 } });
        assert_eq!(intersection_rect(ZERO_RECT, ir), ZERO_RECT);
        assert_eq!(string_from_point(Point { x: 1.0, y: 2.0 }), "{1, 2}");
        assert_eq!(string_from_rect(ir), "{{1, 2}, {11, 21}}");
    }
}
