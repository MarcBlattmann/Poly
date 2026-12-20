//! Vector paths (`<CoreGraphics/CGPath.h>`): elements, ellipse and arc
//! construction, Bezier flattening, dashing, stroke expansion, bounding boxes,
//! and hit testing.

use crate::geom::{AffineTransform, Point, Rect};
use alloc::vec;
use alloc::vec::Vec;
use poly_libm::{roots, trig};

/// Exact control-point factor for a quarter-circle cubic Bezier (`4/3 * tan(pi/8)`),
/// matching `CGPathAddEllipseInRect`'s observed bits.
pub const CIRCLE_KAPPA: f64 = 0.552_284_749_830_793_5;

/// `CGLineCap`.
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineCap {
    #[default]
    Butt = 0,
    Round = 1,
    Square = 2,
}

impl LineCap {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::Round,
            2 => Self::Square,
            _ => Self::Butt,
        }
    }
}

/// `CGLineJoin`.
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineJoin {
    #[default]
    Miter = 0,
    Round = 1,
    Bevel = 2,
}

impl LineJoin {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::Round,
            2 => Self::Bevel,
            _ => Self::Miter,
        }
    }
}

/// `CGPathElementType`.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathElementType {
    MoveToPoint = 0,
    AddLineToPoint = 1,
    AddQuadCurveToPoint = 2,
    AddCurveToPoint = 3,
    CloseSubpath = 4,
}

/// One element of a `CGPath`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathElement {
    MoveTo(Point),
    LineTo(Point),
    QuadCurveTo(Point, Point),
    CurveTo(Point, Point, Point),
    CloseSubpath,
}

impl PathElement {
    pub fn element_type(self) -> PathElementType {
        match self {
            Self::MoveTo(_) => PathElementType::MoveToPoint,
            Self::LineTo(_) => PathElementType::AddLineToPoint,
            Self::QuadCurveTo(_, _) => PathElementType::AddQuadCurveToPoint,
            Self::CurveTo(_, _, _) => PathElementType::AddCurveToPoint,
            Self::CloseSubpath => PathElementType::CloseSubpath,
        }
    }
}

/// A mutable or immutable CoreGraphics path.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    pub elements: Vec<PathElement>,
    current: Option<Point>,
    subpath_start: Option<Point>,
}

impl Path {
    pub const fn new() -> Self {
        Self { elements: Vec::new(), current: None, subpath_start: None }
    }

    pub fn is_empty(&self) -> bool {
        self.elements.is_empty()
    }

    pub fn current_point(&self) -> Point {
        self.current.unwrap_or(Point::ZERO)
    }

    pub fn clear(&mut self) {
        self.elements.clear();
        self.current = None;
        self.subpath_start = None;
    }

    pub fn move_to(&mut self, p: Point, t: Option<AffineTransform>) {
        let pt = apply_opt(p, t);
        self.elements.push(PathElement::MoveTo(pt));
        self.current = Some(pt);
        self.subpath_start = Some(pt);
    }

    pub fn line_to(&mut self, p: Point, t: Option<AffineTransform>) {
        let pt = apply_opt(p, t);
        if self.current.is_none() {
            self.move_to(pt, None);
            return;
        }
        self.elements.push(PathElement::LineTo(pt));
        self.current = Some(pt);
    }

    pub fn quad_curve_to(&mut self, cp: Point, end: Point, t: Option<AffineTransform>) {
        let c = apply_opt(cp, t);
        let e = apply_opt(end, t);
        if self.current.is_none() {
            self.move_to(e, None);
            return;
        }
        self.elements.push(PathElement::QuadCurveTo(c, e));
        self.current = Some(e);
    }

    pub fn curve_to(&mut self, cp1: Point, cp2: Point, end: Point, t: Option<AffineTransform>) {
        let c1 = apply_opt(cp1, t);
        let c2 = apply_opt(cp2, t);
        let e = apply_opt(end, t);
        if self.current.is_none() {
            self.move_to(e, None);
            return;
        }
        self.elements.push(PathElement::CurveTo(c1, c2, e));
        self.current = Some(e);
    }

    pub fn close_subpath(&mut self) {
        if self.subpath_start.is_some() {
            self.elements.push(PathElement::CloseSubpath);
            self.current = self.subpath_start;
        }
    }

    pub fn add_path(&mut self, other: &Path, t: Option<AffineTransform>) {
        for &elem in &other.elements {
            match elem {
                PathElement::MoveTo(p) => self.move_to(p, t),
                PathElement::LineTo(p) => self.line_to(p, t),
                PathElement::QuadCurveTo(c, e) => self.quad_curve_to(c, e, t),
                PathElement::CurveTo(c1, c2, e) => self.curve_to(c1, c2, e, t),
                PathElement::CloseSubpath => self.close_subpath(),
            }
        }
    }

    pub fn add_rect(&mut self, rect: Rect, t: Option<AffineTransform>) {
        if rect.is_null() || rect.is_empty() {
            return;
        }
        let r = rect.standardize();
        let (x0, y0) = (r.origin.x, r.origin.y);
        let (x1, y1) = (x0 + r.size.width, y0 + r.size.height);
        self.move_to(Point::new(x0, y0), t);
        self.line_to(Point::new(x1, y0), t);
        self.line_to(Point::new(x1, y1), t);
        self.line_to(Point::new(x0, y1), t);
        self.close_subpath();
    }

    /// `CGPathAddEllipseInRect`: move to `(maxX, midY)` followed by four cubic
    /// Bezier segments (exact `CIRCLE_KAPPA`) and `CloseSubpath`.
    pub fn add_ellipse_in_rect(&mut self, rect: Rect, t: Option<AffineTransform>) {
        if rect.is_null() || rect.is_empty() {
            return;
        }
        let r = rect.standardize();
        let rx = r.size.width * 0.5;
        let ry = r.size.height * 0.5;
        let cx = r.origin.x + rx;
        let cy = r.origin.y + ry;
        let kx = rx * CIRCLE_KAPPA;
        let ky = ry * CIRCLE_KAPPA;

        self.move_to(Point::new(cx + rx, cy), t);
        self.curve_to(Point::new(cx + rx, cy + ky), Point::new(cx + kx, cy + ry), Point::new(cx, cy + ry), t);
        self.curve_to(Point::new(cx - kx, cy + ry), Point::new(cx - rx, cy + ky), Point::new(cx - rx, cy), t);
        self.curve_to(Point::new(cx - rx, cy - ky), Point::new(cx - kx, cy - ry), Point::new(cx, cy - ry), t);
        self.curve_to(Point::new(cx + kx, cy - ry), Point::new(cx + rx, cy - ky), Point::new(cx + rx, cy), t);
        self.close_subpath();
    }

    /// `CGPathAddArc` / `CGContextAddArc`: y-up user space where
    /// `clockwise = false` sweeps toward increasing angle (CCW).
    #[allow(clippy::too_many_arguments)]
    pub fn add_arc(
        &mut self,
        cx: f64,
        cy: f64,
        radius: f64,
        start_angle: f64,
        end_angle: f64,
        clockwise: bool,
        t: Option<AffineTransform>,
    ) {
        if radius <= 0.0 || !radius.is_finite() || !start_angle.is_finite() || !end_angle.is_finite() {
            return;
        }
        let two_pi = core::f64::consts::TAU;
        let sweep = if clockwise {
            let mut d = end_angle - start_angle;
            while d > 0.0 {
                d -= two_pi;
            }
            if d < -two_pi { -two_pi } else { d }
        } else {
            let mut d = end_angle - start_angle;
            while d < 0.0 {
                d += two_pi;
            }
            if d > two_pi { two_pi } else { d }
        };

        let start = Point::new(cx + radius * trig::cos(start_angle), cy + radius * trig::sin(start_angle));
        if self.current.is_none() {
            self.move_to(start, t);
        } else {
            self.line_to(start, t);
        }

        if sweep == 0.0 {
            return;
        }

        // Split into chunks of at most pi/2 radians.
        let n = (crate::color::ceil_f64(sweep.abs() / core::f64::consts::FRAC_PI_2) as usize).max(1);
        let step = sweep / n as f64;
        let alpha = (4.0 / 3.0) * trig::tan(step * 0.25);
        let mut a = start_angle;
        for _ in 0..n {
            let a_next = a + step;
            let (sa, ca) = (trig::sin(a), trig::cos(a));
            let (sn, cn) = (trig::sin(a_next), trig::cos(a_next));
            let p1 = Point::new(cx + radius * (ca - alpha * sa), cy + radius * (sa + alpha * ca));
            let p2 = Point::new(cx + radius * (cn + alpha * sn), cy + radius * (sn - alpha * cn));
            let end = Point::new(cx + radius * cn, cy + radius * sn);
            self.curve_to(p1, p2, end, t);
            a = a_next;
        }
    }

    pub fn transformed(&self, t: AffineTransform) -> Path {
        let mut p = Path::new();
        p.add_path(self, Some(t));
        p
    }

    /// Bounding box containing all control points (`CGPathGetBoundingBox`).
    pub fn bounding_box(&self) -> Rect {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut include = |p: Point| {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        };
        for &elem in &self.elements {
            match elem {
                PathElement::MoveTo(p) | PathElement::LineTo(p) => include(p),
                PathElement::QuadCurveTo(c, e) => {
                    include(c);
                    include(e);
                }
                PathElement::CurveTo(c1, c2, e) => {
                    include(c1);
                    include(c2);
                    include(e);
                }
                PathElement::CloseSubpath => {}
            }
        }
        if min_x > max_x { Rect::NULL } else { Rect::new(min_x, min_y, max_x - min_x, max_y - min_y) }
    }

    /// Tight bounding box of the flattened curve (`CGPathGetPathBoundingBox`).
    pub fn path_bounding_box(&self) -> Rect {
        let subpaths = self.flatten(0.1);
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for sp in &subpaths {
            for p in &sp.points {
                min_x = min_x.min(p.x);
                min_y = min_y.min(p.y);
                max_x = max_x.max(p.x);
                max_y = max_y.max(p.y);
            }
        }
        if min_x > max_x { Rect::NULL } else { Rect::new(min_x, min_y, max_x - min_x, max_y - min_y) }
    }

    /// Flatten all curves into polylines using adaptive de Casteljau subdivision.
    pub fn flatten(&self, tolerance: f64) -> Vec<Subpath> {
        let tol = tolerance.max(0.01);
        let mut out = Vec::new();
        let mut cur: Option<Subpath> = None;
        for &elem in &self.elements {
            match elem {
                PathElement::MoveTo(p) => {
                    if let Some(sp) = cur.take()
                        && !sp.points.is_empty()
                    {
                        out.push(sp);
                    }
                    cur = Some(Subpath { points: vec![p], closed: false });
                }
                PathElement::LineTo(p) => {
                    if let Some(sp) = cur.as_mut() {
                        sp.points.push(p);
                    } else {
                        cur = Some(Subpath { points: vec![p], closed: false });
                    }
                }
                PathElement::QuadCurveTo(c, e) => {
                    if let Some(sp) = cur.as_mut()
                        && let Some(&p0) = sp.points.last()
                    {
                        flatten_quad(p0, c, e, tol, 0, &mut sp.points);
                    }
                }
                PathElement::CurveTo(c1, c2, e) => {
                    if let Some(sp) = cur.as_mut()
                        && let Some(&p0) = sp.points.last()
                    {
                        flatten_cubic(p0, c1, c2, e, tol, 0, &mut sp.points);
                    }
                }
                PathElement::CloseSubpath => {
                    if let Some(mut sp) = cur.take() {
                        sp.closed = true;
                        if !sp.points.is_empty() {
                            out.push(sp);
                        }
                    }
                }
            }
        }
        if let Some(sp) = cur.take()
            && !sp.points.is_empty()
        {
            out.push(sp);
        }
        out
    }

    /// `CGPathContainsPoint`.
    pub fn contains_point(&self, point: Point, eo_fill: bool) -> bool {
        let subpaths = self.flatten(0.1);
        let mut winding = 0i32;
        for sp in &subpaths {
            let n = sp.points.len();
            if n < 2 {
                continue;
            }
            for i in 0..n {
                let a = sp.points[i];
                let b = if i + 1 < n { sp.points[i + 1] } else { sp.points[0] };
                if a.y <= point.y {
                    if b.y > point.y && cross(a, b, point) > 0.0 {
                        winding += 1;
                    }
                } else if b.y <= point.y && cross(a, b, point) < 0.0 {
                    winding -= 1;
                }
            }
        }
        if eo_fill { winding & 1 != 0 } else { winding != 0 }
    }
}

/// A flattened polyline subpath.
#[derive(Clone, Debug, PartialEq)]
pub struct Subpath {
    pub points: Vec<Point>,
    pub closed: bool,
}

#[inline]
fn apply_opt(p: Point, t: Option<AffineTransform>) -> Point {
    match t {
        Some(m) => p.apply(m),
        None => p,
    }
}

#[inline]
fn cross(a: Point, b: Point, p: Point) -> f64 {
    (b.x - a.x) * (p.y - a.y) - (p.x - a.x) * (b.y - a.y)
}

#[inline]
fn mid(a: Point, b: Point) -> Point {
    Point::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5)
}

fn point_line_dist_sq(p: Point, a: Point, b: Point) -> f64 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-18 {
        let px = p.x - a.x;
        let py = p.y - a.y;
        return px * px + py * py;
    }
    let c = (p.x - a.x) * dy - (p.y - a.y) * dx;
    (c * c) / len_sq
}

fn flatten_quad(p0: Point, p1: Point, p2: Point, tol: f64, depth: u32, out: &mut Vec<Point>) {
    if depth >= 10 || point_line_dist_sq(p1, p0, p2) <= tol * tol {
        out.push(p2);
        return;
    }
    let p01 = mid(p0, p1);
    let p12 = mid(p1, p2);
    let p012 = mid(p01, p12);
    flatten_quad(p0, p01, p012, tol, depth + 1, out);
    flatten_quad(p012, p12, p2, tol, depth + 1, out);
}

fn flatten_cubic(p0: Point, p1: Point, p2: Point, p3: Point, tol: f64, depth: u32, out: &mut Vec<Point>) {
    let d1 = point_line_dist_sq(p1, p0, p3);
    let d2 = point_line_dist_sq(p2, p0, p3);
    if depth >= 10 || (d1.max(d2) <= tol * tol) {
        out.push(p3);
        return;
    }
    let p01 = mid(p0, p1);
    let p12 = mid(p1, p2);
    let p23 = mid(p2, p3);
    let p012 = mid(p01, p12);
    let p123 = mid(p12, p23);
    let p0123 = mid(p012, p123);
    flatten_cubic(p0, p01, p012, p0123, tol, depth + 1, out);
    flatten_cubic(p0123, p123, p23, p3, tol, depth + 1, out);
}

/// Apply a dash pattern to flattened subpaths (CoreGraphics odd-length patterns
/// repeat twice with on/off swapped).
pub fn dash_subpaths(subpaths: &[Subpath], phase: f64, pattern: &[f64]) -> Vec<Subpath> {
    if pattern.is_empty() || pattern.iter().all(|&l| l <= 0.0) {
        return subpaths.to_vec();
    }
    let full: Vec<f64> = if pattern.len() % 2 == 1 {
        let mut v = Vec::with_capacity(pattern.len() * 2);
        v.extend_from_slice(pattern);
        v.extend_from_slice(pattern);
        v
    } else {
        pattern.to_vec()
    };
    let total: f64 = full.iter().sum();
    if total <= 1e-12 {
        return subpaths.to_vec();
    }
    let mut start_phase = crate::color::rem_f64(phase, total);
    if start_phase < 0.0 {
        start_phase += total;
    }

    let mut out = Vec::new();
    for sp in subpaths {
        let n = sp.points.len();
        if n < 2 {
            continue;
        }
        let mut idx = 0usize;
        let mut rem = full[0];
        let mut drawing = true;
        // Advance to start_phase.
        let mut skip = start_phase;
        while skip > 0.0 {
            if skip < rem {
                rem -= skip;
                break;
            }
            skip -= rem;
            idx = (idx + 1) % full.len();
            drawing = !drawing;
            rem = full[idx];
        }

        let seg_count = if sp.closed { n } else { n - 1 };
        let mut cur: Option<Vec<Point>> = None;
        for i in 0..seg_count {
            let mut a = sp.points[i];
            let b = sp.points[(i + 1) % n];
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let mut seg_len = roots::sqrt(dx * dx + dy * dy);
            if seg_len <= 1e-12 {
                continue;
            }
            let (ux, uy) = (dx / seg_len, dy / seg_len);
            while seg_len > 1e-12 {
                if rem <= 1e-12 {
                    if drawing
                        && let Some(pts) = cur.take()
                        && !pts.is_empty()
                    {
                        out.push(Subpath { points: pts, closed: false });
                    }
                    idx = (idx + 1) % full.len();
                    drawing = !drawing;
                    rem = full[idx];
                    continue;
                }
                let step = seg_len.min(rem);
                let next = Point::new(a.x + ux * step, a.y + uy * step);
                if drawing {
                    match cur.as_mut() {
                        Some(pts) => pts.push(next),
                        None => cur = Some(vec![a, next]),
                    }
                }
                a = next;
                seg_len -= step;
                rem -= step;
            }
        }
        if let Some(pts) = cur.take()
            && !pts.is_empty()
        {
            out.push(Subpath { points: pts, closed: false });
        }
    }
    out
}

/// Expand stroked subpaths (in device or user space) into closed filled
/// polygons honouring line width, cap, join, and miter limit.
pub fn stroke_to_polygons(
    subpaths: &[Subpath],
    line_width: f64,
    cap: LineCap,
    join: LineJoin,
    miter_limit: f64,
) -> Vec<Subpath> {
    let hw = line_width * 0.5;
    if hw <= 0.0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for sp in subpaths {
        let mut pts: Vec<Point> = Vec::with_capacity(sp.points.len());
        for &p in &sp.points {
            if pts.last().is_none_or(|&q| dist_sq(p, q) > 1e-18) {
                pts.push(p);
            }
        }
        if pts.is_empty() {
            continue;
        }
        if pts.len() == 1 {
            // Zero-length subpath: butt draws nothing, round draws a disc, square draws a box.
            let p = pts[0];
            match cap {
                LineCap::Butt => {}
                LineCap::Round => {
                    let mut circle = Path::new();
                    circle.add_ellipse_in_rect(Rect::new(p.x - hw, p.y - hw, line_width, line_width), None);
                    out.extend(circle.flatten(0.1));
                }
                LineCap::Square => {
                    out.push(Subpath {
                        points: vec![
                            Point::new(p.x - hw, p.y - hw),
                            Point::new(p.x + hw, p.y - hw),
                            Point::new(p.x + hw, p.y + hw),
                            Point::new(p.x - hw, p.y + hw),
                        ],
                        closed: true,
                    });
                }
            }
            continue;
        }
        if sp.closed && pts.len() >= 2 && dist_sq(*pts.first().unwrap(), *pts.last().unwrap()) <= 1e-18 {
            pts.pop();
        }
        let n = pts.len();
        if n < 2 {
            continue;
        }

        // Emit one quad per segment + caps + joins as clean closed convex polygons.
        // Using individual quads + join shapes avoids self-intersection artifacts
        // when filling with nonzero winding!
        let seg_count = if sp.closed { n } else { n - 1 };
        for i in 0..seg_count {
            let a = pts[i];
            let b = pts[(i + 1) % n];
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let len = roots::sqrt(dx * dx + dy * dy);
            if len <= 1e-12 {
                continue;
            }
            let (tx, ty) = (dx / len, dy / len);
            let (nx, ny) = (-ty * hw, tx * hw);
            let (ea, eb) = if !sp.closed && cap == LineCap::Square {
                (
                    if i == 0 { Point::new(a.x - tx * hw, a.y - ty * hw) } else { a },
                    if i + 1 == seg_count { Point::new(b.x + tx * hw, b.y + ty * hw) } else { b },
                )
            } else {
                (a, b)
            };
            out.push(Subpath {
                points: vec![
                    Point::new(ea.x + nx, ea.y + ny),
                    Point::new(eb.x + nx, eb.y + ny),
                    Point::new(eb.x - nx, eb.y - ny),
                    Point::new(ea.x - nx, ea.y - ny),
                ],
                closed: true,
            });
            if !sp.closed && cap == LineCap::Round {
                if i == 0 {
                    add_round_cap(&mut out, a, -tx, -ty, hw);
                }
                if i + 1 == seg_count {
                    add_round_cap(&mut out, b, tx, ty, hw);
                }
            }
        }

        // Emit joins at interior vertices (or all vertices if closed).
        let join_count = if sp.closed { n } else { n - 2 };
        for j in 0..join_count {
            let prev = pts[if sp.closed { (j + n - 1) % n } else { j }];
            let curr = pts[if sp.closed { j } else { j + 1 }];
            let next = pts[if sp.closed { (j + 1) % n } else { j + 2 }];
            let (dx0, dy0) = (curr.x - prev.x, curr.y - prev.y);
            let (dx1, dy1) = (next.x - curr.x, next.y - curr.y);
            let l0 = roots::sqrt(dx0 * dx0 + dy0 * dy0);
            let l1 = roots::sqrt(dx1 * dx1 + dy1 * dy1);
            if l0 <= 1e-12 || l1 <= 1e-12 {
                continue;
            }
            let (t0x, t0y) = (dx0 / l0, dy0 / l0);
            let (t1x, t1y) = (dx1 / l1, dy1 / l1);
            let turn = t0x * t1y - t0y * t1x;
            if turn.abs() <= 1e-9 {
                continue;
            }
            let sign = if turn > 0.0 { -1.0 } else { 1.0 };
            let o0 = Point::new(curr.x + (-t0y) * hw * sign, curr.y + t0x * hw * sign);
            let o1 = Point::new(curr.x + (-t1y) * hw * sign, curr.y + t1x * hw * sign);
            match join {
                LineJoin::Bevel => {
                    out.push(Subpath { points: vec![curr, o0, o1], closed: true });
                }
                LineJoin::Round => {
                    let a0 = poly_libm::atan::atan2(o0.y - curr.y, o0.x - curr.x);
                    let a1 = poly_libm::atan::atan2(o1.y - curr.y, o1.x - curr.x);
                    let mut p = Path::new();
                    p.move_to(curr, None);
                    p.add_arc(curr.x, curr.y, hw, a0, a1, sign > 0.0, None);
                    p.close_subpath();
                    out.extend(p.flatten(0.1));
                }
                LineJoin::Miter => {
                    let denom = t0x * t1y - t0y * t1x;
                    if denom.abs() > 1e-12 {
                        let s = ((o1.x - o0.x) * t1y - (o1.y - o0.y) * t1x) / denom;
                        let m = Point::new(o0.x + t0x * s, o0.y + t0y * s);
                        let miter_len = roots::sqrt(dist_sq(m, curr));
                        if miter_len / hw <= miter_limit {
                            out.push(Subpath { points: vec![curr, o0, m, o1], closed: true });
                        } else {
                            out.push(Subpath { points: vec![curr, o0, o1], closed: true });
                        }
                    }
                }
            }
        }
    }
    out
}

fn add_round_cap(out: &mut Vec<Subpath>, center: Point, dir_x: f64, dir_y: f64, r: f64) {
    let base = poly_libm::atan::atan2(dir_y, dir_x);
    let mut p = Path::new();
    p.move_to(center, None);
    p.add_arc(
        center.x,
        center.y,
        r,
        base - core::f64::consts::FRAC_PI_2,
        base + core::f64::consts::FRAC_PI_2,
        false,
        None,
    );
    p.close_subpath();
    out.extend(p.flatten(0.1));
}

#[inline]
fn dist_sq(a: Point, b: Point) -> f64 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    dx * dx + dy * dy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ellipse_matches_spec_elements_and_contains_point() {
        let mut p = Path::new();
        p.add_ellipse_in_rect(Rect::new(0.0, 0.0, 10.0, 10.0), None);
        assert_eq!(p.elements.len(), 6);
        assert_eq!(p.elements[0], PathElement::MoveTo(Point::new(10.0, 5.0)));
        assert_eq!(p.elements[5], PathElement::CloseSubpath);
        assert_eq!(p.bounding_box(), Rect::new(0.0, 0.0, 10.0, 10.0));
        assert!(p.contains_point(Point::new(5.0, 5.0), false));
        assert!(!p.contains_point(Point::new(0.2, 0.2), false));

        let mut empty = Path::new();
        empty.add_ellipse_in_rect(Rect::new(0.0, 0.0, 0.0, 10.0), None);
        assert!(empty.is_empty());
        empty.add_ellipse_in_rect(Rect::NULL, None);
        assert!(empty.is_empty());
    }

    #[test]
    fn arc_quarter_turn_matches_spec() {
        let mut p = Path::new();
        p.add_arc(10.0, 10.0, 5.0, 0.0, core::f64::consts::FRAC_PI_2, false, None);
        assert_eq!(p.elements.len(), 2);
        assert_eq!(p.elements[0], PathElement::MoveTo(Point::new(15.0, 10.0)));
        if let PathElement::CurveTo(c1, c2, end) = p.elements[1] {
            assert!((c1.x - 15.0).abs() < 1e-12);
            assert!((c1.y - 12.761_423_749_153_968).abs() < 1e-12);
            assert!((c2.x - 12.761_423_749_153_968).abs() < 1e-12);
            assert!((c2.y - 15.0).abs() < 1e-12);
            assert!((end.x - 10.0).abs() < 1e-12);
            assert!((end.y - 15.0).abs() < 1e-12);
        } else {
            panic!("expected CurveTo");
        }
    }
}
