//! Update regions (ADR 0131): sets of pixels as y-x banded rectangles, the
//! form Windows reports them in (InvalidateRect.yaml: "kept as y-x banded
//! rectangles"; GetUpdateRgn.yaml's region dumps).
//!
//! A region is a list of bands, top to bottom; a band is a run of rows
//! with the same x intervals, left to right, which neither touch nor
//! overlap; two bands one above the other with the same intervals are one
//! band. So equal sets of pixels have equal lists, and the rectangles come
//! out in the order the oracle prints them.

use crate::frame::Rect;
use alloc::vec::Vec;

/// A set of pixels.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rgn {
    rects: Vec<Rect>,
}

/// How [`Rgn::combine`] joins two regions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Union,
    Intersect,
    Subtract,
    Xor,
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

impl Rgn {
    pub fn new() -> Rgn {
        Rgn::default()
    }

    /// The pixels of `r` (none for an empty or inverted rectangle).
    pub fn rect(r: Rect) -> Rgn {
        if r.right > r.left && r.bottom > r.top { Rgn { rects: alloc::vec![r] } } else { Rgn::new() }
    }

    /// The union of rectangles.
    pub fn from_rects(rects: &[Rect]) -> Rgn {
        if rects.is_empty() {
            return Rgn::new();
        }
        if rects.len() == 1 {
            return Rgn::rect(rects[0]);
        }
        let mut valid: Vec<Rect> = rects.iter().copied().filter(|r| r.right > r.left && r.bottom > r.top).collect();
        if valid.is_empty() {
            return Rgn::new();
        }
        if valid.len() == 1 {
            return Rgn { rects: valid };
        }
        valid.sort_unstable_by_key(|r| r.top);
        let mut ys: Vec<i32> = Vec::with_capacity(valid.len() * 2);
        for r in &valid {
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
            while next < valid.len() && valid[next].top <= y0 {
                if valid[next].bottom > y0 {
                    active.push(valid[next]);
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
        Rgn { rects: out }
    }

    pub fn rects(&self) -> &[Rect] {
        &self.rects
    }

    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    /// NULLREGION (1), SIMPLEREGION (2) or COMPLEXREGION (3), wingdi.h.
    pub fn kind(&self) -> i32 {
        match self.rects.len() {
            0 => 1,
            1 => 2,
            _ => 3,
        }
    }

    /// The bounding box (0,0,0,0 when empty).
    pub fn bounds(&self) -> Rect {
        let mut it = self.rects.iter();
        let Some(&first) = it.next() else { return Rect::default() };
        it.fold(first, |b, r| {
            Rect::new(b.left.min(r.left), b.top.min(r.top), b.right.max(r.right), b.bottom.max(r.bottom))
        })
    }

    pub fn offset(&self, dx: i32, dy: i32) -> Rgn {
        Rgn {
            rects: self.rects.iter().map(|r| Rect::new(r.left + dx, r.top + dy, r.right + dx, r.bottom + dy)).collect(),
        }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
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

    /// Whether the region covers all of `r`.
    pub fn covers(&self, r: Rect) -> bool {
        if r.right <= r.left || r.bottom <= r.top {
            return true;
        }
        if self.rects.len() == 1 {
            let s = self.rects[0];
            return s.left <= r.left && s.top <= r.top && s.right >= r.right && s.bottom >= r.bottom;
        }
        Rgn::rect(r).combine(self, Op::Subtract).is_empty()
    }

    pub fn union(&self, other: &Rgn) -> Rgn {
        self.combine(other, Op::Union)
    }

    pub fn subtract(&self, other: &Rgn) -> Rgn {
        self.combine(other, Op::Subtract)
    }

    pub fn intersect(&self, other: &Rgn) -> Rgn {
        self.combine(other, Op::Intersect)
    }

    /// Clip a canonical region against a single non-empty rectangle in O(N).
    fn intersect_rect(&self, r: Rect) -> Rgn {
        if r.right <= r.left || r.bottom <= r.top || self.rects.is_empty() {
            return Rgn::new();
        }
        if self.rects.len() == 1 {
            let s = self.rects[0];
            return Rgn::rect(Rect::new(
                s.left.max(r.left),
                s.top.max(r.top),
                s.right.min(r.right),
                s.bottom.min(r.bottom),
            ));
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
            push_band(&mut out, &mut last_band, btop.max(r.top), bbot.min(r.bottom), &spans);
        }
        Rgn { rects: out }
    }

    /// `self` op `other`, by a sweep over every band edge of both.
    pub fn combine(&self, other: &Rgn, op: Op) -> Rgn {
        // Fast paths for empty and single-rectangle damage regions (the overwhelmingly common
        // case for `InvalidateRect` / `ValidateRect` / `SetRects`).
        if self.rects.is_empty() {
            return match op {
                Op::Union | Op::Xor => other.clone(),
                Op::Intersect | Op::Subtract => Rgn::new(),
            };
        }
        if other.rects.is_empty() {
            return match op {
                Op::Union | Op::Subtract | Op::Xor => self.clone(),
                Op::Intersect => Rgn::new(),
            };
        }
        match op {
            Op::Intersect if other.rects.len() == 1 => return self.intersect_rect(other.rects[0]),
            Op::Intersect if self.rects.len() == 1 => return other.intersect_rect(self.rects[0]),
            Op::Union if self.rects.len() == 1 && other.rects.len() == 1 => {
                let (a, b) = (self.rects[0], other.rects[0]);
                if a.left <= b.left && a.top <= b.top && a.right >= b.right && a.bottom >= b.bottom {
                    return self.clone();
                }
                if b.left <= a.left && b.top <= a.top && b.right >= a.right && b.bottom >= a.bottom {
                    return other.clone();
                }
                if a.left == b.left && a.right == b.right && a.bottom >= b.top && b.bottom >= a.top {
                    return Rgn::rect(Rect::new(a.left, a.top.min(b.top), a.right, a.bottom.max(b.bottom)));
                }
                if a.top == b.top && a.bottom == b.bottom && a.right >= b.left && b.right >= a.left {
                    return Rgn::rect(Rect::new(a.left.min(b.left), a.top, a.right.max(b.right), a.bottom));
                }
            }
            Op::Subtract if self.rects.len() == 1 && other.rects.len() == 1 => {
                let (a, b) = (self.rects[0], other.rects[0]);
                if a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top {
                    return self.clone();
                }
                if b.left <= a.left && b.top <= a.top && b.right >= a.right && b.bottom >= a.bottom {
                    return Rgn::new();
                }
            }
            _ => {}
        }
        let mut ys: Vec<i32> = Vec::with_capacity((self.rects.len() + other.rects.len()) * 2);
        for r in self.rects.iter().chain(&other.rects) {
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
            band_spans(&self.rects, &mut ca, y0, y1, &mut sa);
            band_spans(&other.rects, &mut cb, y0, y1, &mut sb);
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
                let keep = match op {
                    Op::Union => in_a || in_b,
                    Op::Intersect => in_a && in_b,
                    Op::Subtract => in_a && !in_b,
                    Op::Xor => in_a != in_b,
                };
                if keep {
                    match spans.last_mut() {
                        Some(last) if last.1 == x0 => last.1 = x1,
                        _ => spans.push((x0, x1)),
                    }
                }
            }
            push_band(&mut out, &mut last_band, y0, y1, &spans);
        }
        Rgn { rects: out }
    }
}

/// Collect x spans of the band covering `y0..y1`, advancing `cursor` monotonically.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn r(l: i32, t: i32, rr: i32, b: i32) -> Rect {
        Rect::new(l, t, rr, b)
    }

    #[test]
    fn regions_are_banded_as_the_oracle_prints_them() {
        // InvalidateRect.yaml: 10,20,30,40 then 50,5,60,15.
        let a = Rgn::from_rects(&[r(10, 20, 30, 40), r(50, 5, 60, 15)]);
        assert_eq!(a.rects(), &[r(50, 5, 60, 15), r(10, 20, 30, 40)]);
        assert_eq!((a.kind(), a.bounds()), (3, r(10, 5, 60, 40)));
        // GetUpdateRgn.yaml gurg_kinds.
        let mut g = Rgn::rect(r(10, 10, 30, 20));
        g = g.union(&Rgn::rect(r(20, 15, 40, 25)));
        assert_eq!(g.rects(), &[r(10, 10, 30, 15), r(10, 15, 40, 20), r(20, 20, 40, 25)]);
        g = g.union(&Rgn::rect(r(40, 10, 50, 25)));
        assert_eq!(g.rects(), &[r(10, 10, 30, 15), r(40, 10, 50, 15), r(10, 15, 50, 20), r(20, 20, 50, 25)]);
        g = g.union(&Rgn::rect(r(10, 20, 30, 40)));
        assert_eq!(g.rects(), &[r(10, 10, 30, 15), r(40, 10, 50, 15), r(10, 15, 50, 25), r(10, 25, 30, 40)]);
        let s = Rgn::from_rects(&[r(0, 0, 50, 40), r(0, 40, 50, 80)]);
        assert_eq!(s.rects(), &[r(0, 0, 50, 80)]);
        // ValidateRect.yaml: a hole.
        let mut v = Rgn::rect(r(50, 40, 100, 80));
        v = v.subtract(&Rgn::rect(r(70, 50, 80, 60)));
        assert_eq!(v.rects(), &[r(50, 40, 100, 50), r(50, 50, 70, 60), r(80, 50, 100, 60), r(50, 60, 100, 80)]);
        assert!(v.contains(50, 40) && !v.contains(75, 55) && !v.contains(100, 40));
        assert!(Rgn::rect(r(5, 5, 5, 9)).is_empty());
        assert!(v.covers(r(50, 40, 60, 50)) && !v.covers(r(60, 45, 75, 55)));
    }
}
