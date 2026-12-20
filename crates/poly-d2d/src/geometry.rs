//! Direct2D geometries (`Rectangle`, `RoundedRectangle`, `Ellipse`, `Path`,
//! `Transformed`, `Group`), Bezier/arc flattening, bounds, length, and
//! point-in-geometry hit testing.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::f32::consts::PI;

use crate::math::{Ellipse, Matrix3x2F, Point2F, RectF, RoundedRect, acos_f32, ceil_f32, cos_f32, sin_f32, sqrt_f32};
use crate::stroke::{StrokeStyle, expand_stroke};

/// `D2D1_FILL_MODE`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FillMode {
    #[default]
    Alternate = 0,
    Winding = 1,
}

impl FillMode {
    pub fn from_u32(v: u32) -> Self {
        if v == 1 { Self::Winding } else { Self::Alternate }
    }
}

/// `D2D1_FIGURE_BEGIN`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FigureBegin {
    Filled = 0,
    Hollow = 1,
}

/// `D2D1_FIGURE_END`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FigureEnd {
    Open = 0,
    Closed = 1,
}

/// `D2D1_SWEEP_DIRECTION`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SweepDirection {
    CounterClockwise = 0,
    Clockwise = 1,
}

/// `D2D1_ARC_SIZE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArcSize {
    Small = 0,
    Large = 1,
}

/// A flattened polyline figure.
#[derive(Clone, Debug)]
pub struct Polyline {
    pub points: Vec<Point2F>,
    pub closed: bool,
    pub filled: bool,
}

#[derive(Clone, Debug)]
pub enum PathCmd {
    Line(Point2F),
    Cubic(Point2F, Point2F, Point2F),
    Quad(Point2F, Point2F),
    Arc { end: Point2F, size: (f32, f32), rotation_deg: f32, sweep: SweepDirection, arc_size: ArcSize },
}

#[derive(Clone, Debug)]
pub struct PathFigure {
    pub start: Point2F,
    pub begin: FigureBegin,
    pub end: FigureEnd,
    pub commands: Vec<PathCmd>,
}

/// Stored path geometry (`ID2D1PathGeometry`).
#[derive(Clone, Debug, Default)]
pub struct PathGeometry {
    pub fill_mode: FillMode,
    pub figures: Vec<PathFigure>,
}

impl PathGeometry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn segment_count(&self) -> u32 {
        self.figures.iter().map(|f| f.commands.len() as u32).sum()
    }

    pub fn figure_count(&self) -> u32 {
        self.figures.len() as u32
    }

    pub fn flatten(&self, transform: Matrix3x2F, tolerance: f32) -> Vec<Polyline> {
        let tol = tolerance.max(0.05);
        let mut out = Vec::with_capacity(self.figures.len());
        for fig in &self.figures {
            let mut pts = Vec::new();
            let mut cur = fig.start;
            pts.push(transform.transform_point(cur));
            for cmd in &fig.commands {
                match *cmd {
                    PathCmd::Line(p) => {
                        pts.push(transform.transform_point(p));
                        cur = p;
                    }
                    PathCmd::Quad(c, p) => {
                        flatten_quad(cur, c, p, tol, transform, &mut pts);
                        cur = p;
                    }
                    PathCmd::Cubic(c1, c2, p) => {
                        flatten_cubic(cur, c1, c2, p, tol, transform, &mut pts);
                        cur = p;
                    }
                    PathCmd::Arc { end, size, rotation_deg, sweep, arc_size } => {
                        flatten_arc(cur, end, size.0, size.1, rotation_deg, sweep, arc_size, transform, &mut pts);
                        cur = end;
                    }
                }
            }
            out.push(Polyline {
                points: pts,
                closed: fig.end == FigureEnd::Closed,
                filled: fig.begin == FigureBegin::Filled,
            });
        }
        out
    }
}

/// Unified Direct2D geometry representation.
#[derive(Clone, Debug)]
pub enum Geometry {
    Rectangle(RectF),
    RoundedRectangle(RoundedRect),
    Ellipse(Ellipse),
    Path(PathGeometry),
    Transformed { inner: Box<Geometry>, transform: Matrix3x2F },
    Group { fill_mode: FillMode, items: Vec<Geometry> },
}

impl Geometry {
    pub fn fill_mode(&self) -> FillMode {
        match self {
            Self::Path(p) => p.fill_mode,
            Self::Group { fill_mode, .. } => *fill_mode,
            Self::Transformed { inner, .. } => inner.fill_mode(),
            Self::Rectangle(_) | Self::RoundedRectangle(_) | Self::Ellipse(_) => FillMode::Winding,
        }
    }

    pub fn flatten(&self, transform: Matrix3x2F, tolerance: f32) -> Vec<Polyline> {
        match self {
            Self::Rectangle(r) => {
                let r = r.normalized();
                vec![Polyline {
                    points: vec![
                        transform.transform_point(Point2F::new(r.left, r.top)),
                        transform.transform_point(Point2F::new(r.right, r.top)),
                        transform.transform_point(Point2F::new(r.right, r.bottom)),
                        transform.transform_point(Point2F::new(r.left, r.bottom)),
                    ],
                    closed: true,
                    filled: true,
                }]
            }
            Self::RoundedRectangle(rr) => {
                vec![Polyline { points: flatten_rounded_rect(*rr, transform), closed: true, filled: true }]
            }
            Self::Ellipse(e) => {
                vec![Polyline { points: flatten_ellipse(*e, transform), closed: true, filled: true }]
            }
            Self::Path(p) => p.flatten(transform, tolerance),
            Self::Transformed { inner, transform: local } => inner.flatten(local.multiply(transform), tolerance),
            Self::Group { items, .. } => {
                let mut all = Vec::new();
                for it in items {
                    all.extend(it.flatten(transform, tolerance));
                }
                all
            }
        }
    }

    pub fn bounds(&self, transform: Matrix3x2F) -> RectF {
        let polys = self.flatten(transform, 0.25);
        let mut left = f32::INFINITY;
        let mut top = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        let mut bottom = f32::NEG_INFINITY;
        for pl in &polys {
            for p in &pl.points {
                left = left.min(p.x);
                top = top.min(p.y);
                right = right.max(p.x);
                bottom = bottom.max(p.y);
            }
        }
        if !left.is_finite() { RectF::default() } else { RectF::new(left, top, right, bottom) }
    }

    pub fn compute_length(&self, transform: Matrix3x2F, tolerance: f32) -> f32 {
        let polys = self.flatten(transform, tolerance);
        let mut total = 0.0f32;
        for pl in &polys {
            if pl.points.len() < 2 {
                continue;
            }
            let segs = if pl.closed { pl.points.len() } else { pl.points.len() - 1 };
            for i in 0..segs {
                let a = pl.points[i];
                let b = pl.points[(i + 1) % pl.points.len()];
                let dx = b.x - a.x;
                let dy = b.y - a.y;
                total += sqrt_f32(dx * dx + dy * dy);
            }
        }
        total
    }

    pub fn fill_contains_point(&self, point: Point2F, transform: Matrix3x2F, tolerance: f32) -> bool {
        let polys = self.flatten(transform, tolerance);
        let contours: Vec<&[Point2F]> = polys.iter().filter(|p| p.filled).map(|p| p.points.as_slice()).collect();
        point_in_contours(point, &contours, self.fill_mode())
    }

    pub fn stroke_contains_point(
        &self,
        point: Point2F,
        stroke_width: f32,
        style: Option<&StrokeStyle>,
        transform: Matrix3x2F,
        tolerance: f32,
    ) -> bool {
        let st = style.cloned().unwrap_or_default();
        let polys = self.flatten(transform, tolerance);
        let mut expanded = Vec::new();
        for pl in &polys {
            expanded.extend(expand_stroke(&pl.points, pl.closed, stroke_width, &st));
        }
        let refs: Vec<&[Point2F]> = expanded.iter().map(Vec::as_slice).collect();
        point_in_contours(point, &refs, FillMode::Winding)
    }
}

pub fn point_in_contours(pt: Point2F, contours: &[&[Point2F]], fill_mode: FillMode) -> bool {
    let mut winding = 0i32;
    let mut crossings = 0i32;
    for c in contours {
        if c.len() < 2 {
            continue;
        }
        for i in 0..c.len() {
            let a = c[i];
            let b = c[(i + 1) % c.len()];
            if a.y <= pt.y {
                if b.y > pt.y && is_left(a, b, pt) > 0.0 {
                    winding += 1;
                    crossings += 1;
                }
            } else if b.y <= pt.y && is_left(a, b, pt) < 0.0 {
                winding -= 1;
                crossings += 1;
            }
        }
    }
    match fill_mode {
        FillMode::Alternate => crossings & 1 != 0,
        FillMode::Winding => winding != 0,
    }
}

#[inline]
fn is_left(a: Point2F, b: Point2F, p: Point2F) -> f32 {
    (b.x - a.x) * (p.y - a.y) - (p.x - a.x) * (b.y - a.y)
}

fn flatten_quad(p0: Point2F, c: Point2F, p1: Point2F, tol: f32, m: Matrix3x2F, out: &mut Vec<Point2F>) {
    let dist = ((p0.x + p1.x) * 0.5 - c.x).abs() + ((p0.y + p1.y) * 0.5 - c.y).abs();
    let steps = (ceil_f32(dist / tol) as usize).clamp(4, 32);
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        let p = Point2F::new(
            u * u * p0.x + 2.0 * u * t * c.x + t * t * p1.x,
            u * u * p0.y + 2.0 * u * t * c.y + t * t * p1.y,
        );
        out.push(m.transform_point(p));
    }
}

fn flatten_cubic(p0: Point2F, c1: Point2F, c2: Point2F, p1: Point2F, tol: f32, m: Matrix3x2F, out: &mut Vec<Point2F>) {
    let d1 = (c1.x - p0.x).abs() + (c1.y - p0.y).abs();
    let d2 = (c2.x - c1.x).abs() + (c2.y - c1.y).abs();
    let d3 = (p1.x - c2.x).abs() + (p1.y - c2.y).abs();
    let steps = (ceil_f32((d1 + d2 + d3) / (tol * 8.0)) as usize).clamp(6, 48);
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        let p = Point2F::new(
            u * u * u * p0.x + 3.0 * u * u * t * c1.x + 3.0 * u * t * t * c2.x + t * t * t * p1.x,
            u * u * u * p0.y + 3.0 * u * u * t * c1.y + 3.0 * u * t * t * c2.y + t * t * t * p1.y,
        );
        out.push(m.transform_point(p));
    }
}

/// SVG endpoint-to-center elliptical arc flattening (matches public SVG/D2D arc spec).
#[allow(clippy::too_many_arguments)]
fn flatten_arc(
    p0: Point2F,
    p1: Point2F,
    rx_in: f32,
    ry_in: f32,
    rot_deg: f32,
    sweep: SweepDirection,
    arc_size: ArcSize,
    m: Matrix3x2F,
    out: &mut Vec<Point2F>,
) {
    let mut rx = rx_in.abs();
    let mut ry = ry_in.abs();
    if (p0.x - p1.x).abs() < 1e-5 && (p0.y - p1.y).abs() < 1e-5 {
        return;
    }
    if rx < 1e-5 || ry < 1e-5 {
        out.push(m.transform_point(p1));
        return;
    }
    let phi = rot_deg * (PI / 180.0);
    let cos_phi = cos_f32(phi);
    let sin_phi = sin_f32(phi);
    let dx2 = (p0.x - p1.x) * 0.5;
    let dy2 = (p0.y - p1.y) * 0.5;
    let x1p = cos_phi * dx2 + sin_phi * dy2;
    let y1p = -sin_phi * dx2 + cos_phi * dy2;

    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let s = sqrt_f32(lambda);
        rx *= s;
        ry *= s;
    }
    let rx2 = rx * rx;
    let ry2 = ry * ry;
    let x1p2 = x1p * x1p;
    let y1p2 = y1p * y1p;
    let num = (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2).max(0.0);
    let den = (rx2 * y1p2 + ry2 * x1p2).max(1e-10);
    let fs = if (arc_size == ArcSize::Large) == (sweep == SweepDirection::Clockwise) { -1.0 } else { 1.0 };
    let coef = fs * sqrt_f32(num / den);
    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * -(ry * x1p / rx);
    let cx = cos_phi * cxp - sin_phi * cyp + (p0.x + p1.x) * 0.5;
    let cy = sin_phi * cxp + cos_phi * cyp + (p0.y + p1.y) * 0.5;

    let angle = |ux: f32, uy: f32, vx: f32, vy: f32| -> f32 {
        let n = sqrt_f32((ux * ux + uy * uy) * (vx * vx + vy * vy)).max(1e-10);
        let c = ((ux * vx + uy * vy) / n).clamp(-1.0, 1.0);
        let a = acos_f32(c);
        if ux * vy - uy * vx < 0.0 { -a } else { a }
    };

    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;
    let theta1 = angle(1.0, 0.0, ux, uy);
    let mut dtheta = angle(ux, uy, vx, vy);
    if sweep == SweepDirection::CounterClockwise && dtheta > 0.0 {
        dtheta -= 2.0 * PI;
    } else if sweep == SweepDirection::Clockwise && dtheta < 0.0 {
        dtheta += 2.0 * PI;
    }
    let steps = (ceil_f32(dtheta.abs() / (PI / 16.0)) as usize).clamp(4, 64);
    for i in 1..=steps {
        let a = theta1 + dtheta * (i as f32 / steps as f32);
        let lx = rx * cos_f32(a);
        let ly = ry * sin_f32(a);
        let p = Point2F::new(cos_phi * lx - sin_phi * ly + cx, sin_phi * lx + cos_phi * ly + cy);
        out.push(m.transform_point(p));
    }
}

pub fn flatten_ellipse(e: Ellipse, transform: Matrix3x2F) -> Vec<Point2F> {
    let rx = e.radius_x.abs();
    let ry = e.radius_y.abs();
    if rx <= 0.0 || ry <= 0.0 {
        return Vec::new();
    }
    let scale = transform.average_scale().max(0.5);
    let perim = 2.0 * PI * sqrt_f32(0.5 * (rx * rx + ry * ry)) * scale;
    let steps = (ceil_f32(perim / 3.0) as usize).clamp(16, 128);
    let mut pts = Vec::with_capacity(steps);
    for i in 0..steps {
        let a = 2.0 * PI * (i as f32 / steps as f32);
        pts.push(transform.transform_point(Point2F::new(e.point.x + rx * cos_f32(a), e.point.y + ry * sin_f32(a))));
    }
    pts
}

pub fn flatten_rounded_rect(rr: RoundedRect, transform: Matrix3x2F) -> Vec<Point2F> {
    let r = rr.rect.normalized();
    let w = r.width();
    let h = r.height();
    if w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    let rx = rr.radius_x.abs().min(w * 0.5);
    let ry = rr.radius_y.abs().min(h * 0.5);
    if rx <= 1e-4 || ry <= 1e-4 {
        return vec![
            transform.transform_point(Point2F::new(r.left, r.top)),
            transform.transform_point(Point2F::new(r.right, r.top)),
            transform.transform_point(Point2F::new(r.right, r.bottom)),
            transform.transform_point(Point2F::new(r.left, r.bottom)),
        ];
    }
    let segs = 8usize;
    let mut pts = Vec::with_capacity((segs + 1) * 4);
    let corners = [
        (r.right - rx, r.top + ry, -PI * 0.5, 0.0),
        (r.right - rx, r.bottom - ry, 0.0, PI * 0.5),
        (r.left + rx, r.bottom - ry, PI * 0.5, PI),
        (r.left + rx, r.top + ry, PI, PI * 1.5),
    ];
    for &(cx, cy, a0, a1) in &corners {
        for i in 0..=segs {
            let a = a0 + (a1 - a0) * (i as f32 / segs as f32);
            pts.push(transform.transform_point(Point2F::new(cx + rx * cos_f32(a), cy + ry * sin_f32(a))));
        }
    }
    pts
}
