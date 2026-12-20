//! The rasteriser: exact anti-aliased coverage of filled outlines by
//! signed-area accumulation.
//!
//! Every edge of the outline, flattened into straight lines, adds to two
//! numbers per pixel cell it crosses: for the part of the edge inside a
//! cell, its signed height `d` (`+` going down, `-` going up) times the
//! fraction of the cell to the right of it goes to that cell, and the rest
//! of `d` to the cell after it. Summing a row from the left then gives,
//! for each pixel, the signed area of the outline inside it: cells right
//! of an edge see its whole height, cells it passes through the exact
//! trapezoid. The absolute value, clamped to 1, is the coverage under the
//! non-zero winding rule (overlapping contours of one direction saturate),
//! which is TrueType's and CFF's fill rule.
//!
//! Coordinates are pixels, y down; anything outside the canvas is clipped
//! (an edge left of it still covers the pixels to its right).

use crate::path::{Path, Point, Segment};
use alloc::vec;
use alloc::vec::Vec;

/// How far (in pixels) a flattened curve may stray from the true curve.
const TOLERANCE: f32 = 0.03;
/// The most line segments one curve is split into.
const MAX_SPLITS: u32 = 64;

/// Squared chord-deviation thresholds for `n = 1..=MAX_SPLITS`.
/// `n = ceil(sqrt(sqrt(d_sq) * scale / TOLERANCE)) <= k` iff
/// `d_sq <= (k^2 * TOLERANCE / scale)^2`.
const fn make_thresh_sq(inv_scale: f32) -> [f32; MAX_SPLITS as usize] {
    let mut table = [0.0f32; MAX_SPLITS as usize];
    let base = TOLERANCE * inv_scale;
    let mut i = 0;
    while i < MAX_SPLITS as usize {
        let k = (i + 1) as f32;
        let v = k * k * base;
        table[i] = v * v;
        i += 1;
    }
    table
}

/// For `quad`: `dev = sqrt(d_sq) * 0.25` -> `inv_scale = 4.0`.
static QUAD_THRESH_SQ: [f32; MAX_SPLITS as usize] = make_thresh_sq(4.0);
/// For `cubic`: `dev = sqrt(d_sq) * 0.75` -> `inv_scale = 4.0 / 3.0`.
static CUBIC_THRESH_SQ: [f32; MAX_SPLITS as usize] = make_thresh_sq(4.0 / 3.0);

#[inline]
fn splits_from_sq(d_sq: f32, table: &[f32; MAX_SPLITS as usize]) -> u32 {
    if !d_sq.is_finite() || d_sq <= table[0] {
        return 1;
    }
    if d_sq <= table[1] {
        return 2;
    }
    if d_sq <= table[2] {
        return 3;
    }
    if d_sq <= table[3] {
        return 4;
    }
    if d_sq > table[MAX_SPLITS as usize - 1] {
        return MAX_SPLITS;
    }
    let mut lo = 4usize;
    let mut hi = MAX_SPLITS as usize - 1;
    while lo < hi {
        let mid = (lo + hi) >> 1;
        if table[mid] < d_sq {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    (lo + 1) as u32
}

/// A borrowed accumulation buffer (either heap `Vec<f32>` or a stack array for
/// small glyphs).
pub(crate) struct RasterBuf<'a> {
    width: usize,
    height: usize,
    acc: &'a mut [f32],
}

impl<'a> RasterBuf<'a> {
    #[inline]
    pub(crate) fn new(width: usize, height: usize, acc: &'a mut [f32]) -> Self {
        debug_assert!(acc.len() >= (width + 2) * height);
        Self { width, height, acc }
    }

    #[inline]
    fn add_row_span(line: &mut [f32], x: f32, x_next: f32, d: f32, w: f32) {
        let (xa, xb) = if x < x_next { (x, x_next) } else { (x_next, x) };
        let xa = xa.clamp(0.0, w);
        let xb = xb.clamp(0.0, w);
        let ia = xa as usize;
        let ib = xb as usize;
        let dx = xb - xa;
        if ia == ib || dx < 1e-6 {
            let frac = (xa + xb) * 0.5 - ia as f32;
            let df = d * frac;
            line[ia] += d - df;
            line[ia + 1] += df;
        } else {
            let per_x = d / dx;
            let c0 = ia as f32;
            let w0 = (c0 + 1.0) - xa;
            if w0 > 0.0 {
                let dd = per_x * w0;
                let frac = (xa + c0 + 1.0) * 0.5 - c0;
                let df = dd * frac;
                line[ia] += dd - df;
                line[ia + 1] += df;
            }
            if ia + 1 < ib {
                let half = per_x * 0.5;
                line[ia + 1] += half;
                for cell in &mut line[ia + 2..ib] {
                    *cell += per_x;
                }
                line[ib] += half;
            }
            let cb = ib as f32;
            let wb = xb - cb;
            if wb > 0.0 {
                let dd = per_x * wb;
                let frac = wb * 0.5;
                let df = dd * frac;
                line[ib] += dd - df;
                line[ib + 1] += df;
            }
        }
    }

    #[inline]
    pub(crate) fn line(&mut self, p0: Point, p1: Point) {
        if p0.y == p1.y || !(p0.x.is_finite() && p0.y.is_finite() && p1.x.is_finite() && p1.y.is_finite()) {
            return;
        }
        let (dir, top, bottom) = if p0.y < p1.y { (1.0f32, p0, p1) } else { (-1.0f32, p1, p0) };
        let h = self.height as f32;
        let y_start = top.y.max(0.0);
        let y_end = bottom.y.min(h);
        if y_start >= y_end {
            return;
        }
        let dxdy = (bottom.x - top.x) / (bottom.y - top.y);
        let stride = self.width + 2;
        let w = self.width as f32;
        let mut x = top.x + dxdy * (y_start - top.y);
        let first_row = y_start as usize;
        let ye_i = y_end as usize;
        let last_row = (if (ye_i as f32) < y_end { ye_i + 1 } else { ye_i }).min(self.height);
        if first_row >= last_row {
            return;
        }
        if first_row + 1 == last_row {
            let dy = y_end - y_start;
            let x_next = x + dxdy * dy;
            let off = first_row * stride;
            Self::add_row_span(&mut self.acc[off..off + stride], x, x_next, dy * dir, w);
            return;
        }
        // First (possibly partial) row.
        let mut off = first_row * stride;
        let dy0 = (first_row + 1) as f32 - y_start;
        let x_next = x + dxdy * dy0;
        Self::add_row_span(&mut self.acc[off..off + stride], x, x_next, dy0 * dir, w);
        x = x_next;
        off += stride;
        // Middle full rows (`dy == 1.0`, `d == dir`).
        for _ in (first_row + 1)..(last_row - 1) {
            let x_next = x + dxdy;
            Self::add_row_span(&mut self.acc[off..off + stride], x, x_next, dir, w);
            x = x_next;
            off += stride;
        }
        // Last (possibly partial) row.
        let dy_last = y_end - (last_row - 1) as f32;
        if dy_last > 0.0 {
            let x_next = x + dxdy * dy_last;
            Self::add_row_span(&mut self.acc[off..off + stride], x, x_next, dy_last * dir, w);
        }
    }

    #[inline]
    pub(crate) fn quad(&mut self, p0: Point, c: Point, p1: Point) {
        let ax = p0.x - 2.0 * c.x + p1.x;
        let ay = p0.y - 2.0 * c.y + p1.y;
        let n = splits_from_sq(ax * ax + ay * ay, &QUAD_THRESH_SQ);
        if n == 1 {
            self.line(p0, p1);
            return;
        }
        let dt = 1.0 / n as f32;
        let dt2 = dt * dt;
        let bx = 2.0 * (c.x - p0.x);
        let by = 2.0 * (c.y - p0.y);
        let ddx = 2.0 * ax * dt2;
        let ddy = 2.0 * ay * dt2;
        let mut dx = bx * dt + ax * dt2;
        let mut dy = by * dt + ay * dt2;
        let mut prev = p0;
        for _ in 1..n {
            let p = Point::new(prev.x + dx, prev.y + dy);
            self.line(prev, p);
            prev = p;
            dx += ddx;
            dy += ddy;
        }
        self.line(prev, p1);
    }

    #[inline]
    pub(crate) fn cubic(&mut self, p0: Point, c1: Point, c2: Point, p1: Point) {
        let d1x = p0.x - 2.0 * c1.x + c2.x;
        let d1y = p0.y - 2.0 * c1.y + c2.y;
        let d2x = c1.x - 2.0 * c2.x + p1.x;
        let d2y = c1.y - 2.0 * c2.y + p1.y;
        let d_sq = (d1x * d1x + d1y * d1y).max(d2x * d2x + d2y * d2y);
        let n = splits_from_sq(d_sq, &CUBIC_THRESH_SQ);
        if n == 1 {
            self.line(p0, p1);
            return;
        }
        let h = 1.0 / n as f32;
        let h2 = h * h;
        let h3 = h2 * h;
        let ax = -p0.x + 3.0 * (c1.x - c2.x) + p1.x;
        let ay = -p0.y + 3.0 * (c1.y - c2.y) + p1.y;
        let bx = 3.0 * d1x;
        let by = 3.0 * d1y;
        let cx = 3.0 * (c1.x - p0.x);
        let cy = 3.0 * (c1.y - p0.y);
        let dddx = 6.0 * ax * h3;
        let dddy = 6.0 * ay * h3;
        let mut ddx = dddx + 2.0 * bx * h2;
        let mut ddy = dddy + 2.0 * by * h2;
        let mut dx = ax * h3 + bx * h2 + cx * h;
        let mut dy = ay * h3 + by * h2 + cy * h;
        let mut prev = p0;
        for _ in 1..n {
            let p = Point::new(prev.x + dx, prev.y + dy);
            self.line(prev, p);
            prev = p;
            dx += ddx;
            dy += ddy;
            ddx += dddx;
            ddy += dddy;
        }
        self.line(prev, p1);
    }

    pub(crate) fn path(&mut self, path: &Path, to_pixels: impl Fn(Point) -> Point) {
        let mut start = Point::default();
        let mut cur = Point::default();
        let mut open = false;
        for s in &path.segments {
            match *s {
                Segment::MoveTo(p) => {
                    if open {
                        self.line(cur, start);
                    }
                    start = to_pixels(p);
                    cur = start;
                    open = true;
                }
                Segment::LineTo(p) => {
                    let p = to_pixels(p);
                    self.line(cur, p);
                    cur = p;
                }
                Segment::QuadTo(c, p) => {
                    let (c, p) = (to_pixels(c), to_pixels(p));
                    self.quad(cur, c, p);
                    cur = p;
                }
                Segment::CubicTo(c1, c2, p) => {
                    let (c1, c2, p) = (to_pixels(c1), to_pixels(c2), to_pixels(p));
                    self.cubic(cur, c1, c2, p);
                    cur = p;
                }
                Segment::Close => {
                    if open {
                        self.line(cur, start);
                        cur = start;
                        open = false;
                    }
                }
            }
        }
        if open {
            self.line(cur, start);
        }
    }

    /// Directly convert accumulated signed area to `u8` coverage without an
    /// intermediate `Vec<f32>`.
    pub(crate) fn coverage_u8(&self) -> Vec<u8> {
        let total = self.width * self.height;
        let mut out = vec![0u8; total];
        let stride = self.width + 2;
        for row in 0..self.height {
            let src = &self.acc[row * stride..row * stride + self.width];
            let dst = &mut out[row * self.width..(row + 1) * self.width];
            let mut sum = 0.0f32;
            for (d, &a) in dst.iter_mut().zip(src) {
                sum += a;
                let c = sum.abs().min(1.0);
                *d = (c * 255.0 + 0.5) as u8;
            }
        }
        out
    }

    /// Accumulate 3x-horizontal subpixel coverage and apply the 5-tap LCD
    /// filter `(1 2 3 2 1)/9` directly row by row, avoiding a full-image
    /// `Vec<f32>` intermediate allocation.
    pub(crate) fn coverage_lcd(&self, w: usize, h: usize) -> Vec<u8> {
        const SCALE: f32 = 255.0 / 9.0;
        let sw = w * 3;
        debug_assert_eq!(self.width, sw);
        debug_assert_eq!(self.height, h);
        let mut out = vec![0u8; sw * h];
        let stride = sw + 2;
        let mut stack_row = [0.0f32; 512];
        let mut heap_row;
        let row_cov: &mut [f32] = if sw <= stack_row.len() {
            &mut stack_row[..sw]
        } else {
            heap_row = vec![0.0f32; sw];
            &mut heap_row
        };

        for y in 0..h {
            let src = &self.acc[y * stride..y * stride + sw];
            let mut sum = 0.0f32;
            for (c, &a) in row_cov.iter_mut().zip(src) {
                sum += a;
                *c = sum.abs().min(1.0);
            }
            let dst = &mut out[y * sw..(y + 1) * sw];
            if sw >= 4 {
                // Left 2 border samples.
                let v0 = (3.0 * row_cov[0] + 2.0 * row_cov[1] + row_cov[2]).min(9.0);
                dst[0] = (v0 * SCALE + 0.5) as u8;
                let v1 = (2.0 * row_cov[0] + 3.0 * row_cov[1] + 2.0 * row_cov[2] + row_cov[3]).min(9.0);
                dst[1] = (v1 * SCALE + 0.5) as u8;
                // Fast interior without bounds checks.
                let mut x = 2;
                let end = sw - 2;
                while x < end {
                    let v = ((row_cov[x - 2] + row_cov[x + 2])
                        + 2.0 * (row_cov[x - 1] + row_cov[x + 1])
                        + 3.0 * row_cov[x])
                        .min(9.0);
                    dst[x] = (v * SCALE + 0.5) as u8;
                    x += 1;
                }
                // Right 2 border samples.
                let r1 = sw - 2;
                let vr1 =
                    (row_cov[r1 - 2] + 2.0 * row_cov[r1 - 1] + 3.0 * row_cov[r1] + 2.0 * row_cov[r1 + 1]).min(9.0);
                dst[r1] = (vr1 * SCALE + 0.5) as u8;
                let r2 = sw - 1;
                let vr2 = (row_cov[r2 - 2] + 2.0 * row_cov[r2 - 1] + 3.0 * row_cov[r2]).min(9.0);
                dst[r2] = (vr2 * SCALE + 0.5) as u8;
            } else {
                const WEIGHTS: [f32; 5] = [1.0, 2.0, 3.0, 2.0, 1.0];
                for (x, d) in dst.iter_mut().enumerate().take(sw) {
                    let mut v = 0.0f32;
                    for (k, &wt) in WEIGHTS.iter().enumerate() {
                        if let Some(&c) = (x + k).checked_sub(2).and_then(|i| row_cov.get(i)) {
                            v += c * wt;
                        }
                    }
                    *d = (v.min(9.0) * SCALE + 0.5) as u8;
                }
            }
        }
        out
    }
}

/// An accumulation buffer for one bitmap.
#[derive(Clone, Debug)]
pub struct Rasterizer {
    width: usize,
    height: usize,
    /// Rows of `width + 2` cells: an edge right of the canvas lands in the
    /// spare cells and is ignored.
    acc: Vec<f32>,
}

impl Rasterizer {
    /// A rasteriser for a `width` × `height` bitmap.
    pub fn new(width: usize, height: usize) -> Rasterizer {
        Rasterizer { width, height, acc: vec![0.0; (width + 2) * height] }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// Forget everything drawn, keeping the buffer.
    pub fn clear(&mut self) {
        self.acc.fill(0.0);
    }

    /// Add a straight edge.
    pub fn line(&mut self, p0: Point, p1: Point) {
        RasterBuf::new(self.width, self.height, &mut self.acc).line(p0, p1);
    }

    /// Add a quadratic Bézier edge, flattened.
    pub fn quad(&mut self, p0: Point, c: Point, p1: Point) {
        RasterBuf::new(self.width, self.height, &mut self.acc).quad(p0, c, p1);
    }

    /// Add a cubic Bézier edge, flattened.
    pub fn cubic(&mut self, p0: Point, c1: Point, c2: Point, p1: Point) {
        RasterBuf::new(self.width, self.height, &mut self.acc).cubic(p0, c1, c2, p1);
    }

    /// Add every contour of `path`, each point mapped through `to_pixels`
    /// first. Open contours are closed.
    pub fn path(&mut self, path: &Path, to_pixels: impl Fn(Point) -> Point) {
        RasterBuf::new(self.width, self.height, &mut self.acc).path(path, to_pixels);
    }

    /// The coverage of each pixel, 0.0 to 1.0, row by row.
    pub fn coverage_f32(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.width * self.height);
        let stride = self.width + 2;
        for row in 0..self.height {
            let mut sum = 0.0f32;
            for &a in &self.acc[row * stride..row * stride + self.width] {
                sum += a;
                out.push(sum.abs().min(1.0));
            }
        }
        out
    }

    /// The coverage of each pixel, 0 to 255, row by row.
    pub fn coverage(&self) -> Vec<u8> {
        let total = self.width * self.height;
        let mut out = vec![0u8; total];
        let stride = self.width + 2;
        for row in 0..self.height {
            let src = &self.acc[row * stride..row * stride + self.width];
            let dst = &mut out[row * self.width..(row + 1) * self.width];
            let mut sum = 0.0f32;
            for (d, &a) in dst.iter_mut().zip(src) {
                sum += a;
                let c = sum.abs().min(1.0);
                *d = (c * 255.0 + 0.5) as u8;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(r: &mut Rasterizer, x0: f32, y0: f32, x1: f32, y1: f32) {
        let mut p = Path::new();
        p.move_to(Point::new(x0, y0));
        p.line_to(Point::new(x1, y0));
        p.line_to(Point::new(x1, y1));
        p.line_to(Point::new(x0, y1));
        p.close();
        r.path(&p, |p| p);
    }

    #[test]
    fn pixel_aligned_rectangle_is_solid() {
        let mut r = Rasterizer::new(6, 4);
        rect(&mut r, 1.0, 1.0, 4.0, 3.0);
        let c = r.coverage();
        #[rustfmt::skip]
        let want = [
            0, 0, 0, 0, 0, 0,
            0, 255, 255, 255, 0, 0,
            0, 255, 255, 255, 0, 0,
            0, 0, 0, 0, 0, 0,
        ];
        assert_eq!(c, want);
    }

    #[test]
    fn fractional_edges_give_partial_coverage() {
        let mut r = Rasterizer::new(4, 2);
        rect(&mut r, 0.25, 0.5, 2.5, 2.0);
        let c = r.coverage_f32();
        let close = |a: f32, b: f32| (a - b).abs() < 1e-5;
        assert!(close(c[0], 0.375), "{}", c[0]); // 0.75 wide × 0.5 high
        assert!(close(c[1], 0.5));
        assert!(close(c[2], 0.25));
        assert!(close(c[3], 0.0));
        assert!(close(c[4], 0.75));
        assert!(close(c[5], 1.0));
        assert!(close(c[6], 0.5));
    }

    #[test]
    fn a_diagonal_halves_its_pixels() {
        // A right triangle covering exactly the lower-left half of a 4×4
        // square: diagonal pixels half covered, the area sums to 8.
        let mut r = Rasterizer::new(4, 4);
        let mut p = Path::new();
        p.move_to(Point::new(0.0, 0.0));
        p.line_to(Point::new(4.0, 4.0));
        p.line_to(Point::new(0.0, 4.0));
        p.close();
        r.path(&p, |p| p);
        let c = r.coverage_f32();
        for i in 0..4 {
            assert!((c[i * 4 + i] - 0.5).abs() < 1e-5);
        }
        let total: f32 = c.iter().sum();
        assert!((total - 8.0).abs() < 1e-4, "{total}");
    }

    #[test]
    fn winding_direction_and_holes() {
        // Both directions fill; an inner contour of the other direction is
        // a hole; one of the same direction saturates.
        for (inner_reversed, want) in [(true, 0.0), (false, 1.0)] {
            let mut r = Rasterizer::new(6, 6);
            rect(&mut r, 0.0, 0.0, 6.0, 6.0);
            if inner_reversed {
                rect(&mut r, 4.0, 2.0, 2.0, 4.0);
            } else {
                rect(&mut r, 2.0, 2.0, 4.0, 4.0);
            }
            let c = r.coverage_f32();
            assert_eq!(c[0], 1.0);
            assert_eq!(c[2 * 6 + 2], want);
        }
    }

    #[test]
    fn clipped_shapes_and_bad_input() {
        let mut r = Rasterizer::new(4, 4);
        // Starts left of and above the canvas, ends right of and below it.
        rect(&mut r, -10.0, -10.0, 2.0, 20.0);
        rect(&mut r, 3.5, 1.0, 50.0, 2.0);
        let c = r.coverage_f32();
        assert_eq!(&c[0..4], &[1.0, 1.0, 0.0, 0.0]);
        assert_eq!(&c[4..8], &[1.0, 1.0, 0.0, 0.5]);
        r.line(Point::new(f32::NAN, 0.0), Point::new(1.0, 3.0));
        r.line(Point::new(0.0, f32::INFINITY), Point::new(1.0, 3.0));
        assert_eq!(r.coverage_f32(), c);
        let mut empty = Rasterizer::new(0, 0);
        rect(&mut empty, 0.0, 0.0, 1.0, 1.0);
        assert!(empty.coverage().is_empty());
    }

    #[test]
    fn curves_approach_a_circle() {
        // A circle of radius 8 from four quadratic arcs (each control point
        // at a corner of the bounding square is a poor circle) and from
        // cubic arcs with the usual 0.5523 handle: areas near pi*r^2.
        let (cx, cy, rad) = (10.0f32, 10.0f32, 8.0f32);
        let k = 0.552_284_8 * rad;
        let mut p = Path::new();
        p.move_to(Point::new(cx + rad, cy));
        p.cubic_to(Point::new(cx + rad, cy + k), Point::new(cx + k, cy + rad), Point::new(cx, cy + rad));
        p.cubic_to(Point::new(cx - k, cy + rad), Point::new(cx - rad, cy + k), Point::new(cx - rad, cy));
        p.cubic_to(Point::new(cx - rad, cy - k), Point::new(cx - k, cy - rad), Point::new(cx, cy - rad));
        p.cubic_to(Point::new(cx + k, cy - rad), Point::new(cx + rad, cy - k), Point::new(cx + rad, cy));
        p.close();
        let mut r = Rasterizer::new(20, 20);
        r.path(&p, |p| p);
        let area: f32 = r.coverage_f32().iter().sum();
        // The flattened curve is a polygon inside the circle (here of 40
        // sides, 0.4% smaller).
        let want = core::f32::consts::PI * rad * rad;
        assert!(area < want && want - area < 1.0, "{area} vs {want}");
        // Quadratic arcs with their control points on the corners of the
        // square around the circle: parabolic segments, whose area is known.
        let mut q = Path::new();
        q.move_to(Point::new(cx + rad, cy));
        q.quad_to(Point::new(cx + rad, cy + rad), Point::new(cx, cy + rad));
        q.quad_to(Point::new(cx - rad, cy + rad), Point::new(cx - rad, cy));
        q.quad_to(Point::new(cx - rad, cy - rad), Point::new(cx, cy - rad));
        q.quad_to(Point::new(cx + rad, cy - rad), Point::new(cx + rad, cy));
        let mut r = Rasterizer::new(20, 20);
        r.path(&q, |p| p);
        let area: f32 = r.coverage_f32().iter().sum();
        // Diamond 2r² plus four parabolic caps, each 2/3 of its triangle
        // (r²/2): 2r² + 4·(2/3)(r²/2) = (10/3) r².
        let want = 10.0 / 3.0 * rad * rad;
        assert!(area < want && want - area < 1.0, "{area} vs {want}");
    }

    #[test]
    fn shallow_multi_cell_line_matches_reference() {
        let mut r = Rasterizer::new(12, 4);
        r.line(Point::new(0.25, 0.25), Point::new(10.75, 2.75));
        let c = r.coverage_f32();
        let sum: f32 = c.iter().sum();
        assert!(sum > 0.0);
        assert_eq!(r.coverage(), c.iter().map(|&v| (v * 255.0 + 0.5) as u8).collect::<Vec<u8>>());
    }
}
