//! Regions: sets of pixels made of rectangles, the contents of an `HRGN`
//! (`specs/windows/gdi32.dll/CombineRgn.yaml`, `CreateRectRgn.yaml`,
//! `GetRgnBox.yaml`, `PtInRegion.yaml`). Pure algebra with no handles, so
//! the window manager can use it for update and visible regions too.
//!
//! A [`Region`] is kept in one canonical form: non-overlapping rectangles
//! in y-x bands. Each band is a horizontal strip (its rectangles share top
//! and bottom); bands are sorted top to bottom, rectangles in a band left to
//! right; touching pieces in a band are merged, and vertically adjacent
//! bands with the same x spans are merged into one (the minimal band
//! decomposition). So two regions covering the same pixels compare equal,
//! and [`Region::rects`] lists the rectangles in the order `GetRegionData`
//! does (`CombineRgn.yaml`, `result_shape`).

use alloc::vec::Vec;

use crate::rgnshape;

/// `CombineRgn` modes (`wingdi.h`).
pub const RGN_AND: i32 = 1;
pub const RGN_OR: i32 = 2;
pub const RGN_XOR: i32 = 3;
pub const RGN_DIFF: i32 = 4;
pub const RGN_COPY: i32 = 5;

/// Region kinds, as `CombineRgn`, `GetRgnBox` and the clipping calls
/// return them (`wingdi.h`).
pub const ERROR: i32 = 0;
pub const NULLREGION: i32 = 1;
pub const SIMPLEREGION: i32 = 2;
pub const COMPLEXREGION: i32 = 3;

/// A rectangle (`RECT`, `windef.h`): the pixels with `left <= x < right`
/// and `top <= y < bottom`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect { left, top, right, bottom }
    }

    /// No pixels: zero or negative width or height.
    pub fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    /// The overlap of two rectangles (empty, possibly inverted, when they
    /// do not overlap: check [`Rect::is_empty`]).
    pub fn intersect(&self, o: &Rect) -> Rect {
        Rect::new(self.left.max(o.left), self.top.max(o.top), self.right.min(o.right), self.bottom.min(o.bottom))
    }

    pub fn contains_point(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    /// The same rectangle with swapped corners put in order.
    pub fn normalized(&self) -> Rect {
        Rect::new(
            self.left.min(self.right),
            self.top.min(self.bottom),
            self.left.max(self.right),
            self.top.max(self.bottom),
        )
    }

    /// Moved by (`dx`, `dy`), wrapping on overflow.
    pub fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(
            self.left.wrapping_add(dx),
            self.top.wrapping_add(dy),
            self.right.wrapping_add(dx),
            self.bottom.wrapping_add(dy),
        )
    }
}

/// A set of pixels as non-overlapping rectangles in canonical band form
/// (see the module documentation). The default is the empty region.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Region {
    rects: Vec<Rect>,
}

/// Append a horizontal band `(y0..y1, spans)` to `out`, merging vertically into the previous
/// band in place when it touches `y0` and has identical x spans.
fn push_band(out: &mut Vec<Rect>, last_band: &mut Option<(i32, usize)>, y0: i32, y1: i32, spans: &[(i32, i32)]) {
    if spans.is_empty() {
        *last_band = None;
        return;
    }
    if let Some((prev_bottom, start)) = *last_band
        && prev_bottom == y0
        && out.len() - start == spans.len()
        && out[start..].iter().zip(spans).all(|(r, &(l, rr))| r.left == l && r.right == rr)
    {
        for r in &mut out[start..] {
            r.bottom = y1;
        }
        *last_band = Some((y1, start));
        return;
    }
    let start = out.len();
    out.extend(spans.iter().map(|&(l, rr)| Rect::new(l, y0, rr, y1)));
    *last_band = Some((y1, start));
}

impl Region {
    /// The empty region.
    pub const fn new() -> Region {
        Region { rects: Vec::new() }
    }

    /// The pixels of one rectangle; swapped corners are put in order, an
    /// empty rectangle gives the empty region (`CreateRectRgn.yaml`).
    pub fn from_rect(r: Rect) -> Region {
        let r = r.normalized();
        if r.is_empty() { Region::new() } else { Region { rects: alloc::vec![r] } }
    }

    /// The union of rectangles (each normalised as in [`Region::from_rect`]).
    pub fn from_rects(rects: &[Rect]) -> Region {
        if rects.is_empty() {
            return Region::new();
        }
        if rects.len() == 1 {
            return Region::from_rect(rects[0]);
        }
        let mut norm: Vec<Rect> = rects.iter().map(Rect::normalized).filter(|r| !r.is_empty()).collect();
        if norm.is_empty() {
            return Region::new();
        }
        if norm.len() == 1 {
            return Region { rects: norm };
        }
        norm.sort_unstable_by_key(|r| r.top);
        let mut ys: Vec<i32> = Vec::with_capacity(norm.len() * 2);
        for r in &norm {
            ys.push(r.top);
            ys.push(r.bottom);
        }
        ys.sort_unstable();
        ys.dedup();
        let mut out: Vec<Rect> = Vec::new();
        let mut last_band: Option<(i32, usize)> = None;
        let mut active: Vec<Rect> = Vec::new();
        let mut raw_spans: Vec<(i32, i32)> = Vec::new();
        let mut merged: Vec<(i32, i32)> = Vec::new();
        let mut next = 0usize;
        for w in ys.windows(2) {
            let (y0, y1) = (w[0], w[1]);
            active.retain(|r| r.bottom > y0);
            while next < norm.len() && norm[next].top <= y0 {
                if norm[next].bottom > y0 {
                    active.push(norm[next]);
                }
                next += 1;
            }
            if active.is_empty() {
                last_band = None;
                continue;
            }
            raw_spans.clear();
            for r in &active {
                raw_spans.push((r.left, r.right));
            }
            raw_spans.sort_unstable();
            merged.clear();
            for &(l, rr) in &raw_spans {
                match merged.last_mut() {
                    Some(last) if l <= last.1 => last.1 = last.1.max(rr),
                    _ => merged.push((l, rr)),
                }
            }
            push_band(&mut out, &mut last_band, y0, y1, &merged);
        }
        Region { rects: out }
    }

    /// `CreateEllipticRgn` (`CreateEllipticRgn.yaml`): the elliptic region of
    /// the rectangle `l, t, r, b`. Only its size matters: the region of
    /// `0, 0, |r-l|, |b-t|` moved to the lesser corner; one
    /// run of pixels per row, from [`crate::rgnshape`]. `None` when a
    /// coordinate is outside `-2^27 .. 2^27-1` (`ERROR_INVALID_PARAMETER`).
    pub fn ellipse(l: i32, t: i32, r: i32, b: i32) -> Option<Region> {
        Region::from_shape(l, t, r, b, rgnshape::ellipse_rows)
    }

    /// `CreateRoundRectRgn` (`CreateRoundRectRgn.yaml`): the rectangle
    /// `l, t, r, b` with corners `ew` wide and `eh` high, built like the
    /// ellipse ([`Region::ellipse`]; a corner as large as the rectangle
    /// gives the ellipse). `None` when a coordinate is outside
    /// `-2^27 .. 2^27-1`; the corner sizes have no limit.
    pub fn round_rect(l: i32, t: i32, r: i32, b: i32, ew: i32, eh: i32) -> Option<Region> {
        Region::from_shape(l, t, r, b, |w, h| rgnshape::round_rect_rows(w, h, i64::from(ew), i64::from(eh)))
    }

    /// The rows `shape(W, H)` makes, moved to the corner of the rectangle.
    fn from_shape(
        l: i32,
        t: i32,
        r: i32,
        b: i32,
        shape: impl FnOnce(i64, i64) -> Vec<(i64, i64, i64)>,
    ) -> Option<Region> {
        const LIMIT: i64 = 1 << 27;
        if [l, t, r, b].iter().any(|&c| !(-LIMIT..LIMIT).contains(&i64::from(c))) {
            return None;
        }
        let n = Rect::new(l, t, r, b).normalized();
        let (w, h) = (i64::from(n.right) - i64::from(n.left), i64::from(n.bottom) - i64::from(n.top));
        let mut rects: Vec<Rect> = Vec::new();
        for (y, x0, x1) in shape(w, h) {
            // At most 2^28 + 2^27 in magnitude: fits an i32.
            let (top, left, right) = (n.top + y as i32, n.left + x0 as i32, n.left + x1 as i32);
            // One run per row: equal runs of consecutive rows make one band.
            match rects.last_mut() {
                Some(last) if last.bottom == top && last.left == left && last.right == right => last.bottom = top + 1,
                _ => rects.push(Rect::new(left, top, right, top + 1)),
            }
        }
        Some(Region { rects })
    }

    /// The rectangles in band order (`GetRegionData`'s order).
    pub fn rects(&self) -> &[Rect] {
        &self.rects
    }

    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    /// [`NULLREGION`], [`SIMPLEREGION`] (one rectangle) or
    /// [`COMPLEXREGION`].
    pub fn kind(&self) -> i32 {
        match self.rects.len() {
            0 => NULLREGION,
            1 => SIMPLEREGION,
            _ => COMPLEXREGION,
        }
    }

    /// The smallest rectangle around the region; 0,0,0,0 when it is empty
    /// (`GetRgnBox.yaml`).
    pub fn bounds(&self) -> Rect {
        let (Some(first), Some(last)) = (self.rects.first(), self.rects.last()) else { return Rect::default() };
        let left = self.rects.iter().map(|r| r.left).min().unwrap_or(0);
        let right = self.rects.iter().map(|r| r.right).max().unwrap_or(0);
        Rect::new(left, first.top, right, last.bottom)
    }

    /// Whether pixel (`x`, `y`) is in the region (`PtInRegion`).
    pub fn contains_point(&self, x: i32, y: i32) -> bool {
        let start = self.rects.partition_point(|r| r.bottom <= y);
        for r in &self.rects[start..] {
            if r.top > y {
                return false;
            }
            if x >= r.left && x < r.right {
                return true;
            }
            if r.left > x {
                return false;
            }
        }
        false
    }

    /// Whether any part of `r` (normalised) lies in the region
    /// (`RectInRegion`): an edge shared from outside does not count; an
    /// empty or zero-height rectangle strictly inside does (observed,
    /// `PtInRegion.yaml`).
    pub fn intersects_rect(&self, r: Rect) -> bool {
        let r = r.normalized();
        let start = self.rects.partition_point(|q| q.bottom <= r.top);
        for q in &self.rects[start..] {
            if q.top >= r.bottom {
                return false;
            }
            if q.left < r.right && q.right > r.left {
                return true;
            }
        }
        false
    }

    pub fn union(&self, o: &Region) -> Region {
        self.op(o, |a, b| a || b)
    }

    pub fn intersect(&self, o: &Region) -> Region {
        if self.rects.is_empty() || o.rects.is_empty() {
            return Region::new();
        }
        if o.rects.len() == 1 {
            return self.intersect_rect(o.rects[0]);
        }
        if self.rects.len() == 1 {
            return o.intersect_rect(self.rects[0]);
        }
        self.op(o, |a, b| a && b)
    }

    /// The pixels of `self` that are not in `o` (`RGN_DIFF`).
    pub fn subtract(&self, o: &Region) -> Region {
        self.op(o, |a, b| a && !b)
    }

    pub fn xor(&self, o: &Region) -> Region {
        self.op(o, |a, b| a != b)
    }

    /// `self` combined with `o` by a `CombineRgn` mode ([`RGN_AND`] ...
    /// [`RGN_COPY`], which gives `self`); `None` for any other mode.
    pub fn combine(&self, o: &Region, mode: i32) -> Option<Region> {
        Some(match mode {
            RGN_AND => self.intersect(o),
            RGN_OR => self.union(o),
            RGN_XOR => self.xor(o),
            RGN_DIFF => self.subtract(o),
            RGN_COPY => self.clone(),
            _ => return None,
        })
    }

    /// The region within rectangle `r`.
    pub fn intersect_rect(&self, r: Rect) -> Region {
        let r = r.normalized();
        if r.is_empty() || self.rects.is_empty() {
            return Region::new();
        }
        if self.rects.len() == 1 {
            let inter = self.rects[0].intersect(&r);
            return if inter.is_empty() { Region::new() } else { Region { rects: alloc::vec![inter] } };
        }
        let mut out: Vec<Rect> = Vec::new();
        let mut last_band: Option<(i32, usize)> = None;
        let mut spans: Vec<(i32, i32)> = Vec::new();
        let mut i = self.rects.partition_point(|q| q.bottom <= r.top);
        let n = self.rects.len();
        while i < n && self.rects[i].top < r.bottom {
            let btop = self.rects[i].top;
            let bbot = self.rects[i].bottom;
            spans.clear();
            while i < n && self.rects[i].top == btop {
                let q = self.rects[i];
                let l = q.left.max(r.left);
                let rr = q.right.min(r.right);
                if l < rr {
                    spans.push((l, rr));
                }
                i += 1;
            }
            let top = btop.max(r.top);
            let bot = bbot.min(r.bottom);
            push_band(&mut out, &mut last_band, top, bot, &spans);
        }
        Region { rects: out }
    }

    /// Move the region by (`dx`, `dy`); false, leaving it as it was, when
    /// a coordinate would overflow.
    pub fn offset(&mut self, dx: i32, dy: i32) -> bool {
        let fits = self.rects.iter().all(|r| {
            r.left.checked_add(dx).is_some()
                && r.right.checked_add(dx).is_some()
                && r.top.checked_add(dy).is_some()
                && r.bottom.checked_add(dy).is_some()
        });
        if fits {
            for r in &mut self.rects {
                *r = r.offset(dx, dy);
            }
        }
        fits
    }

    /// A copy moved by (`dx`, `dy`), wrapping on overflow.
    pub fn offset_by(&self, dx: i32, dy: i32) -> Region {
        Region { rects: self.rects.iter().map(|r| r.offset(dx, dy)).collect() }
    }

    /// Collect the x spans of the band covering rows `y0..y1`, advancing `cursor` monotonically.
    fn band_spans(rects: &[Rect], cursor: &mut usize, y0: i32, y1: i32, dst: &mut Vec<(i32, i32)>) {
        dst.clear();
        while *cursor < rects.len() && rects[*cursor].bottom <= y0 {
            *cursor += 1;
        }
        let mut j = *cursor;
        while j < rects.len() && rects[j].top <= y0 {
            if rects[j].bottom >= y1 {
                dst.push((rects[j].left, rects[j].right));
            }
            j += 1;
        }
    }

    /// The pixels where `keep(in self, in o)` holds, in canonical form: a
    /// sweep over the strips between all band edges, then over the x edges
    /// within each strip; equal neighbouring strips are merged.
    fn op(&self, o: &Region, keep: impl Fn(bool, bool) -> bool) -> Region {
        if self.rects.is_empty() {
            return if keep(false, true) { o.clone() } else { Region::new() };
        }
        if o.rects.is_empty() {
            return if keep(true, false) { self.clone() } else { Region::new() };
        }
        let mut ys: Vec<i32> = Vec::with_capacity((self.rects.len() + o.rects.len()) * 2);
        for r in self.rects.iter().chain(&o.rects) {
            ys.push(r.top);
            ys.push(r.bottom);
        }
        ys.sort_unstable();
        ys.dedup();
        let mut out: Vec<Rect> = Vec::new();
        let mut last_band: Option<(i32, usize)> = None;
        let mut sa: Vec<(i32, i32)> = Vec::new();
        let mut sb: Vec<(i32, i32)> = Vec::new();
        let mut xs: Vec<i32> = Vec::new();
        let mut spans: Vec<(i32, i32)> = Vec::new();
        let (mut ca, mut cb) = (0usize, 0usize);
        for w in ys.windows(2) {
            let (y0, y1) = (w[0], w[1]);
            Self::band_spans(&self.rects, &mut ca, y0, y1, &mut sa);
            Self::band_spans(&o.rects, &mut cb, y0, y1, &mut sb);
            spans.clear();
            if sa.is_empty() && sb.is_empty() {
                last_band = None;
                continue;
            }
            xs.clear();
            for &(l, rr) in sa.iter().chain(&sb) {
                xs.push(l);
                xs.push(rr);
            }
            xs.sort_unstable();
            xs.dedup();
            let (mut ia, mut ib) = (0usize, 0usize);
            for v in xs.windows(2) {
                let (x0, x1) = (v[0], v[1]);
                while ia < sa.len() && sa[ia].1 <= x0 {
                    ia += 1;
                }
                while ib < sb.len() && sb[ib].1 <= x0 {
                    ib += 1;
                }
                let in_a = ia < sa.len() && sa[ia].0 <= x0;
                let in_b = ib < sb.len() && sb[ib].0 <= x0;
                if !keep(in_a, in_b) {
                    continue;
                }
                match spans.last_mut() {
                    Some(last) if last.1 == x0 => last.1 = x1,
                    _ => spans.push((x0, x1)),
                }
            }
            push_band(&mut out, &mut last_band, y0, y1, &spans);
        }
        Region { rects: out }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn r(l: i32, t: i32, rr: i32, b: i32) -> Rect {
        Rect::new(l, t, rr, b)
    }

    fn rg(l: i32, t: i32, rr: i32, b: i32) -> Region {
        Region::from_rect(r(l, t, rr, b))
    }

    #[test]
    fn rect_regions_are_normalised_and_empty_ones_are_empty() {
        assert_eq!(rg(110, 20, 10, 70).rects(), &[r(10, 20, 110, 70)]);
        assert_eq!(rg(110, 70, 10, 20), rg(10, 20, 110, 70));
        assert!(rg(10, 20, 10, 70).is_empty());
        assert_eq!(rg(5, 5, 5, 5), rg(7, 7, 7, 9));
        assert_eq!(rg(5, 5, 5, 5).bounds(), Rect::default());
        assert_eq!(rg(5, 5, 5, 5).kind(), NULLREGION);
        assert_eq!(rg(i32::MIN, i32::MIN, i32::MAX, i32::MAX).kind(), SIMPLEREGION);
    }

    #[test]
    fn overlapping_rectangles_combine_into_bands() {
        let (a, b) = (rg(10, 10, 50, 40), rg(30, 20, 70, 60));
        assert_eq!(a.intersect(&b).rects(), &[r(30, 20, 50, 40)]);
        assert_eq!(a.union(&b).rects(), &[r(10, 10, 50, 20), r(10, 20, 70, 40), r(30, 40, 70, 60)]);
        assert_eq!(a.xor(&b).rects(), &[r(10, 10, 50, 20), r(10, 20, 30, 40), r(50, 20, 70, 40), r(30, 40, 70, 60)]);
        assert_eq!(a.subtract(&b).rects(), &[r(10, 10, 50, 20), r(10, 20, 30, 40)]);
        assert_eq!(b.subtract(&a).rects(), &[r(50, 20, 70, 40), r(30, 40, 70, 60)]);
        assert_eq!(a.combine(&b, RGN_COPY), Some(a.clone()));
        assert_eq!(a.combine(&b, 0), None);
        assert_eq!(a.combine(&b, 6), None);
        assert_eq!(a.union(&b).kind(), COMPLEXREGION);
        assert_eq!(a.union(&b).bounds(), r(10, 10, 70, 60));
    }

    #[test]
    fn touching_pieces_merge() {
        assert_eq!(rg(0, 0, 10, 10).union(&rg(10, 0, 20, 10)).rects(), &[r(0, 0, 20, 10)]);
        assert_eq!(rg(0, 0, 10, 10).xor(&rg(10, 0, 20, 10)).rects(), &[r(0, 0, 20, 10)]);
        assert_eq!(rg(0, 0, 10, 10).union(&rg(0, 10, 10, 20)).rects(), &[r(0, 0, 10, 20)]);
        let tiles = Region::from_rects(&[r(0, 0, 10, 10), r(10, 0, 20, 10), r(0, 10, 10, 20), r(10, 10, 20, 20)]);
        assert_eq!(tiles.rects(), &[r(0, 0, 20, 20)]);
        assert_eq!(
            rg(0, 0, 10, 10).union(&rg(10, 5, 20, 15)).rects(),
            &[r(0, 0, 10, 5), r(0, 5, 20, 10), r(10, 10, 20, 15)]
        );
        assert_eq!(rg(0, 0, 10, 10).union(&rg(20, 0, 30, 10)).rects(), &[r(0, 0, 10, 10), r(20, 0, 30, 10)]);
    }

    #[test]
    fn nested_identical_and_empty() {
        let (o, i) = (rg(0, 0, 30, 30), rg(10, 10, 20, 20));
        let frame = [r(0, 0, 30, 10), r(0, 10, 10, 20), r(20, 10, 30, 20), r(0, 20, 30, 30)];
        assert_eq!(o.union(&i), o);
        assert_eq!(o.intersect(&i), i);
        assert_eq!(o.subtract(&i).rects(), &frame);
        assert_eq!(o.xor(&i).rects(), &frame);
        assert!(o.subtract(&o).is_empty());
        assert!(o.xor(&o).is_empty());
        let e = Region::new();
        assert_eq!(e.union(&i), i);
        assert_eq!(i.xor(&e), i);
        assert!(e.subtract(&i).is_empty());
        assert!(e.intersect(&i).is_empty());
        // Rectangles touching at a corner have nothing in common.
        assert!(rg(0, 0, 10, 10).intersect(&rg(10, 10, 20, 20)).is_empty());
    }

    #[test]
    fn many_rectangle_unions() {
        let stairs = Region::from_rects(&[r(0, 0, 10, 10), r(10, 10, 20, 20), r(20, 20, 30, 30)]);
        assert_eq!(stairs.rects().len(), 3);
        let frame = Region::from_rects(&[r(0, 0, 30, 5), r(0, 25, 30, 30), r(0, 0, 5, 30), r(25, 0, 30, 30)]);
        assert_eq!(frame.rects(), &[r(0, 0, 30, 5), r(0, 5, 5, 25), r(25, 5, 30, 25), r(0, 25, 30, 30)]);
        let cross = Region::from_rects(&[r(10, 0, 20, 30), r(0, 10, 30, 20)]);
        assert_eq!(cross.rects(), &[r(10, 0, 20, 10), r(0, 10, 30, 20), r(10, 20, 20, 30)]);
        let comb = Region::from_rects(&[r(0, 0, 2, 10), r(4, 0, 6, 10), r(8, 0, 10, 10), r(0, 10, 10, 12)]);
        assert_eq!(comb.rects(), &[r(0, 0, 2, 10), r(4, 0, 6, 10), r(8, 0, 10, 10), r(0, 10, 10, 12)]);
        assert_eq!(comb.bounds(), r(0, 0, 10, 12));
        // Equal pixels, equal regions, whatever the order of the pieces.
        assert_eq!(Region::from_rects(&[r(0, 10, 30, 20), r(10, 0, 20, 30)]), cross);
        assert_ne!(stairs, rg(0, 0, 30, 30));
    }

    #[test]
    fn points_and_rectangles() {
        let x = rg(10, 10, 20, 20);
        for (px, py) in [(10, 10), (19, 19), (19, 10), (10, 19), (15, 15)] {
            assert!(x.contains_point(px, py));
        }
        for (px, py) in [(20, 20), (20, 10), (10, 20), (9, 15), (15, 9), (19, 20), (20, 19)] {
            assert!(!x.contains_point(px, py));
        }
        assert!(!x.contains_point(i32::MIN, i32::MIN) && !x.contains_point(i32::MAX, i32::MAX));
        assert!(!Region::new().contains_point(0, 0));
        let l = rg(0, 0, 10, 30).union(&rg(0, 20, 30, 30));
        assert!(l.contains_point(9, 19) && l.contains_point(29, 29) && !l.contains_point(10, 19));
        assert!(x.intersects_rect(r(15, 15, 25, 25)));
        assert!(!x.intersects_rect(r(20, 10, 30, 20)));
        assert!(!x.intersects_rect(r(0, 10, 10, 20)));
        assert!(x.intersects_rect(r(25, 15, 15, 18)));
        assert!(x.intersects_rect(r(15, 15, 15, 15)));
        assert!(x.intersects_rect(r(12, 15, 18, 15)));
        assert!(!l.intersects_rect(r(15, 5, 25, 15)));
        assert!(l.intersects_rect(r(0, 10, 10, 20)));
    }

    #[test]
    fn offset_moves_or_refuses() {
        let mut a = rg(0, 0, 10, 10).union(&rg(20, 0, 30, 10));
        assert!(a.offset(5, -5));
        assert_eq!(a.rects(), &[r(5, -5, 15, 5), r(25, -5, 35, 5)]);
        let before = a.clone();
        assert!(!a.offset(i32::MAX, 0));
        assert_eq!(a, before);
        let mut e = Region::new();
        assert!(e.offset(3, 3));
        assert_eq!(e.bounds(), Rect::default());
        assert_eq!(rg(1, 1, 2, 2).offset_by(1, 2).rects(), &[r(2, 3, 3, 4)]);
        assert_eq!(rg(0, 0, 20, 20).intersect_rect(r(10, 10, 30, 30)).rects(), vec![r(10, 10, 20, 20)].as_slice());
    }
}
