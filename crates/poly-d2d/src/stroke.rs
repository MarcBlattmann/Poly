//! Direct2D stroke styles (`ID2D1StrokeStyle`) and polyline stroke expansion.

use alloc::vec;
use alloc::vec::Vec;
use core::f32::consts::PI;

use crate::math::{Point2F, cos_f32, sin_f32, sqrt_f32};

/// `D2D1_CAP_STYLE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapStyle {
    Flat = 0,
    Square = 1,
    Round = 2,
    Triangle = 3,
}

impl CapStyle {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Square,
            2 => Self::Round,
            3 => Self::Triangle,
            _ => Self::Flat,
        }
    }
}

/// `D2D1_LINE_JOIN`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineJoin {
    Miter = 0,
    Bevel = 1,
    Round = 2,
    MiterOrBevel = 3,
}

impl LineJoin {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Bevel,
            2 => Self::Round,
            3 => Self::MiterOrBevel,
            _ => Self::Miter,
        }
    }
}

/// `D2D1_DASH_STYLE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DashStyle {
    Solid = 0,
    Dash = 1,
    Dot = 2,
    DashDot = 3,
    DashDotDot = 4,
    Custom = 5,
}

impl DashStyle {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Dash,
            2 => Self::Dot,
            3 => Self::DashDot,
            4 => Self::DashDotDot,
            5 => Self::Custom,
            _ => Self::Solid,
        }
    }
}

/// `D2D1_STROKE_STYLE_PROPERTIES` + custom dashes.
#[derive(Clone, Debug, PartialEq)]
pub struct StrokeStyle {
    pub start_cap: CapStyle,
    pub end_cap: CapStyle,
    pub dash_cap: CapStyle,
    pub line_join: LineJoin,
    pub miter_limit: f32,
    pub dash_style: DashStyle,
    pub dash_offset: f32,
    pub dashes: Vec<f32>,
}

impl Default for StrokeStyle {
    fn default() -> Self {
        Self {
            start_cap: CapStyle::Flat,
            end_cap: CapStyle::Flat,
            dash_cap: CapStyle::Flat,
            line_join: LineJoin::Miter,
            miter_limit: 10.0,
            dash_style: DashStyle::Solid,
            dash_offset: 0.0,
            dashes: Vec::new(),
        }
    }
}

impl StrokeStyle {
    pub fn effective_dashes(&self) -> &[f32] {
        match self.dash_style {
            DashStyle::Solid => &[],
            DashStyle::Dash => &[2.0, 2.0],
            DashStyle::Dot => &[0.0, 2.0],
            DashStyle::DashDot => &[2.0, 2.0, 0.0, 2.0],
            DashStyle::DashDotDot => &[2.0, 2.0, 0.0, 2.0, 0.0, 2.0],
            DashStyle::Custom => &self.dashes,
        }
    }
}

/// Split a polyline into dashed sub-polylines using `pattern` (in stroke-width units).
pub fn dash_polyline(pts: &[Point2F], closed: bool, width: f32, style: &StrokeStyle) -> Vec<(Vec<Point2F>, bool)> {
    let raw = style.effective_dashes();
    if raw.is_empty() || pts.len() < 2 {
        return vec![(pts.to_vec(), closed)];
    }
    let scale = width.max(1.0);
    let mut pat: Vec<f32> = raw.iter().map(|&d| (d * scale).max(0.0)).collect();
    if !pat.len().is_multiple_of(2) {
        let copy = pat.clone();
        pat.extend(copy);
    }
    let total_pat: f32 = pat.iter().sum();
    if total_pat <= 1e-4 {
        return vec![(pts.to_vec(), closed)];
    }

    let mut out = Vec::new();
    let mut cur: Vec<Point2F> = Vec::new();
    let mut pat_idx = 0usize;
    let mut draw_on = true;
    let mut remaining = pat[0];

    let mut off = style.dash_offset * scale;
    let cycles = off / total_pat;
    if !off.is_finite() || !(-1.0e7..=1.0e7).contains(&cycles) {
        off = 0.0;
    } else {
        // Compute Euclidean remainder without calling libm `fmodf` (unavailable in no_std DLLs).
        off -= (cycles as i32 as f32) * total_pat;
        if off < 0.0 {
            off += total_pat;
        }
        if off >= total_pat {
            off = 0.0;
        }
    }
    while off > 0.0 && off >= remaining {
        off -= remaining;
        pat_idx = (pat_idx + 1) % pat.len();
        draw_on = !draw_on;
        remaining = pat[pat_idx];
    }
    remaining -= off;

    let seg_count = if closed { pts.len() } else { pts.len() - 1 };
    for s in 0..seg_count {
        let a = pts[s];
        let b = pts[(s + 1) % pts.len()];
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let seg_len = sqrt_f32(dx * dx + dy * dy);
        if seg_len <= 1e-6 {
            continue;
        }
        let mut t = 0.0f32;
        let mut dist_left = seg_len;
        while dist_left > 1e-6 {
            let p_start = Point2F::new(a.x + dx * t, a.y + dy * t);
            let step = remaining.min(dist_left);
            let t_next = (t + step / seg_len).min(1.0);
            let p_end = Point2F::new(a.x + dx * t_next, a.y + dy * t_next);
            if draw_on {
                if cur.is_empty() {
                    cur.push(p_start);
                }
                cur.push(p_end);
            } else if !cur.is_empty() {
                out.push((core::mem::take(&mut cur), false));
            }
            remaining -= step;
            dist_left -= step;
            t = t_next;
            if remaining <= 1e-5 {
                pat_idx = (pat_idx + 1) % pat.len();
                draw_on = !draw_on;
                remaining = pat[pat_idx];
                if !draw_on && !cur.is_empty() {
                    out.push((core::mem::take(&mut cur), false));
                }
            }
        }
    }
    if !cur.is_empty() {
        out.push((cur, false));
    }
    out
}

/// Expand a single stroked segment `(a, b)` into a closed polygon (with caps).
fn segment_quad(a: Point2F, b: Point2F, half_w: f32, start_cap: CapStyle, end_cap: CapStyle) -> Option<Vec<Point2F>> {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = sqrt_f32(dx * dx + dy * dy);
    if len <= 1e-6 {
        if matches!(start_cap, CapStyle::Round) || matches!(end_cap, CapStyle::Round) {
            return Some(circle_poly(a, half_w, 12));
        }
        return None;
    }
    let ux = dx / len;
    let uy = dy / len;
    let nx = -uy * half_w;
    let ny = ux * half_w;

    let mut poly = Vec::with_capacity(16);
    // Start cap side.
    let s_off = if start_cap == CapStyle::Square { half_w } else { 0.0 };
    let e_off = if end_cap == CapStyle::Square { half_w } else { 0.0 };
    let sa = Point2F::new(a.x - ux * s_off, a.y - uy * s_off);
    let eb = Point2F::new(b.x + ux * e_off, b.y + uy * e_off);

    poly.push(Point2F::new(sa.x + nx, sa.y + ny));
    poly.push(Point2F::new(eb.x + nx, eb.y + ny));
    match end_cap {
        CapStyle::Round => {
            let base = crate::math::atan2_f32(ny, nx);
            for k in 1..6 {
                let ang = base - PI * (k as f32 / 6.0);
                poly.push(Point2F::new(b.x + cos_f32(ang) * half_w, b.y + sin_f32(ang) * half_w));
            }
        }
        CapStyle::Triangle => {
            poly.push(Point2F::new(b.x + ux * half_w, b.y + uy * half_w));
        }
        CapStyle::Flat | CapStyle::Square => {}
    }
    poly.push(Point2F::new(eb.x - nx, eb.y - ny));
    poly.push(Point2F::new(sa.x - nx, sa.y - ny));
    match start_cap {
        CapStyle::Round => {
            let base = crate::math::atan2_f32(-ny, -nx);
            for k in 1..6 {
                let ang = base - PI * (k as f32 / 6.0);
                poly.push(Point2F::new(a.x + cos_f32(ang) * half_w, a.y + sin_f32(ang) * half_w));
            }
        }
        CapStyle::Triangle => {
            poly.push(Point2F::new(a.x - ux * half_w, a.y - uy * half_w));
        }
        CapStyle::Flat | CapStyle::Square => {}
    }
    Some(poly)
}

fn circle_poly(center: Point2F, radius: f32, steps: usize) -> Vec<Point2F> {
    let mut pts = Vec::with_capacity(steps);
    for i in 0..steps {
        let a = 2.0 * PI * (i as f32 / steps as f32);
        pts.push(Point2F::new(center.x + cos_f32(a) * radius, center.y + sin_f32(a) * radius));
    }
    pts
}

/// Expand a polyline into filled closed contours representing its stroke.
///
/// Using per-segment quads plus join discs/wedges keeps the stroke simple,
/// exact under non-zero winding, and immune to self-intersection artifacts.
pub fn expand_stroke(pts: &[Point2F], closed: bool, width: f32, style: &StrokeStyle) -> Vec<Vec<Point2F>> {
    if pts.len() < 2 || width.is_nan() || width <= 0.0 {
        return Vec::new();
    }
    let half_w = width * 0.5;
    let sub_lines = dash_polyline(pts, closed, width, style);
    let mut contours = Vec::new();

    for (line, is_closed) in sub_lines {
        if line.len() < 2 {
            continue;
        }
        let segs = if is_closed { line.len() } else { line.len() - 1 };
        let is_dashed = !style.effective_dashes().is_empty();
        for s in 0..segs {
            let a = line[s];
            let b = line[(s + 1) % line.len()];
            let sc = if is_closed {
                CapStyle::Flat
            } else if s == 0 {
                if is_dashed { style.dash_cap } else { style.start_cap }
            } else {
                CapStyle::Flat
            };
            let ec = if is_closed {
                CapStyle::Flat
            } else if s + 1 == segs {
                if is_dashed { style.dash_cap } else { style.end_cap }
            } else {
                CapStyle::Flat
            };
            if let Some(q) = segment_quad(a, b, half_w, sc, ec) {
                contours.push(q);
            }
            // Add join geometry at interior corners.
            let has_join = is_closed || s + 1 < segs;
            if has_join {
                let c = line[(s + 2) % line.len()];
                if let Some(j) = join_poly(a, b, c, half_w, style.line_join, style.miter_limit) {
                    contours.push(j);
                }
            }
        }
    }
    contours
}

fn join_poly(
    a: Point2F,
    b: Point2F,
    c: Point2F,
    half_w: f32,
    join: LineJoin,
    miter_limit: f32,
) -> Option<Vec<Point2F>> {
    let d1x = b.x - a.x;
    let d1y = b.y - a.y;
    let l1 = sqrt_f32(d1x * d1x + d1y * d1y);
    let d2x = c.x - b.x;
    let d2y = c.y - b.y;
    let l2 = sqrt_f32(d2x * d2x + d2y * d2y);
    if l1 <= 1e-6 || l2 <= 1e-6 {
        return None;
    }
    let u1x = d1x / l1;
    let u1y = d1y / l1;
    let u2x = d2x / l2;
    let u2y = d2y / l2;
    let cross = u1x * u2y - u1y * u2x;
    if cross.abs() < 1e-4 {
        return None;
    }
    match join {
        LineJoin::Round => Some(circle_poly(b, half_w, 12)),
        LineJoin::Bevel => {
            let sign = if cross > 0.0 { -1.0 } else { 1.0 };
            let n1 = Point2F::new(b.x - u1y * half_w * sign, b.y + u1x * half_w * sign);
            let n2 = Point2F::new(b.x - u2y * half_w * sign, b.y + u2x * half_w * sign);
            Some(vec![b, n1, n2])
        }
        LineJoin::Miter | LineJoin::MiterOrBevel => {
            let sign = if cross > 0.0 { -1.0 } else { 1.0 };
            let n1x = -u1y * sign;
            let n1y = u1x * sign;
            let n2x = -u2y * sign;
            let n2y = u2x * sign;
            let p1 = Point2F::new(b.x + n1x * half_w, b.y + n1y * half_w);
            let p2 = Point2F::new(b.x + n2x * half_w, b.y + n2y * half_w);
            // Intersect lines p1 + t*u1 and p2 + s*u2.
            let denom = u1x * u2y - u1y * u2x;
            let t = ((p2.x - p1.x) * u2y - (p2.y - p1.y) * u2x) / denom;
            let miter = Point2F::new(p1.x + u1x * t, p1.y + u1y * t);
            let mdx = miter.x - b.x;
            let mdy = miter.y - b.y;
            let miter_len = sqrt_f32(mdx * mdx + mdy * mdy);
            if miter_len > miter_limit * half_w { Some(vec![b, p1, p2]) } else { Some(vec![b, p1, miter, p2]) }
        }
    }
}
