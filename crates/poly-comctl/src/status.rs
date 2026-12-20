//! Status bar (`msctls_statusbar32`) state and layout rules
//! (`specs/windows/comctl32.dll/msctls_statusbar32.yaml`, `CreateStatusWindowW.yaml`;
//! `commctrl.h`).

use alloc::vec;
use alloc::vec::Vec;

/// `SB_SIMPLEID` (`commctrl.h`): part index for simple mode text.
pub const SB_SIMPLEID: usize = 0xFF;
/// `CCS_*` style bits (`commctrl.h`).
pub const CCS_TOP: u32 = 0x0001;
pub const CCS_BOTTOM: u32 = 0x0003;
pub const CCS_NORESIZE: u32 = 0x0004;
pub const CCS_NOPARENTALIGN: u32 = 0x0008;
/// Default status bar height in pixels (matches the oracle's 22 px bar at 96 dpi).
pub const DEFAULT_HEIGHT: i32 = 22;
/// Borders returned by `SB_GETBORDERS`: horizontal, vertical, between parts.
pub const BORDERS: [i32; 3] = [0, 2, 2];

/// The status bar (`msctls_statusbar32`): the right edge of each part (-1: to the end),
/// its text and type (`SBT_*` in the high byte), per-part icon handles, simple mode, and
/// minimum height.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusBar {
    pub edges: Vec<i32>,
    pub texts: Vec<(Vec<u16>, u32)>,
    pub simple_text: (Vec<u16>, u32),
    pub simple: bool,
    pub icons: Vec<(usize, u64)>,
    pub min_height: i32,
}

impl Default for StatusBar {
    fn default() -> Self {
        StatusBar {
            edges: vec![-1],
            texts: vec![(Vec::new(), 0)],
            simple_text: (Vec::new(), 0),
            simple: false,
            icons: Vec::new(),
            min_height: 0,
        }
    }
}

impl StatusBar {
    /// `SB_SETPARTS`: 1..=256 parts. Non-negative edges that decrease are raised to the
    /// previous non-negative edge (`200, 100, -1` becomes `200, 200, -1`). Existing part
    /// texts are preserved; new parts start empty.
    pub fn set_parts(&mut self, edges: &[i32]) -> bool {
        if edges.is_empty() || edges.len() > 256 {
            return false;
        }
        let mut clamped = Vec::with_capacity(edges.len());
        let mut prev: Option<i32> = None;
        for &e in edges {
            if e == -1 {
                clamped.push(-1);
            } else {
                let v = match prev {
                    Some(p) if e < p => p,
                    _ => e,
                };
                prev = Some(v);
                clamped.push(v);
            }
        }
        self.edges = clamped;
        self.texts.resize(edges.len(), (Vec::new(), 0));
        true
    }

    /// `SB_SETTEXT`: `part` and `kind` as the message packs them (`SBT_*` in the high byte).
    /// Accepts `0..self.edges.len()` and `SB_SIMPLEID` (255).
    pub fn set_text(&mut self, part: usize, kind: u32, text: &[u16]) -> bool {
        if part == SB_SIMPLEID {
            self.simple_text = (text.to_vec(), kind & !0xFF);
            return true;
        }
        match self.texts.get_mut(part) {
            Some(t) => {
                *t = (text.to_vec(), kind & !0xFF);
                true
            }
            None => false,
        }
    }

    /// `SB_GETTEXT` / `SB_GETTEXTLENGTH`: the text and its type for a normal part.
    /// Returns `None` for out-of-range indices and `SB_SIMPLEID` (the oracle returns 0 for 255).
    pub fn text(&self, part: usize) -> Option<&(Vec<u16>, u32)> {
        self.texts.get(part)
    }

    /// `SB_SIMPLE`: sets simple mode and returns `true` if the mode changed (caller sends
    /// `SBN_SIMPLEMODECHANGE`).
    pub fn set_simple(&mut self, on: bool) -> bool {
        if self.simple == on {
            false
        } else {
            self.simple = on;
            true
        }
    }

    /// `SB_SETICON`: stores the icon handle for `part` (0 clears it). Accepted for any part.
    pub fn set_icon(&mut self, part: usize, icon: u64) {
        if let Some(entry) = self.icons.iter_mut().find(|(p, _)| *p == part) {
            if icon == 0 {
                self.icons.retain(|(p, _)| *p != part);
            } else {
                entry.1 = icon;
            }
        } else if icon != 0 {
            self.icons.push((part, icon));
        }
    }

    /// `SB_GETICON`: icon handle for `part`, or 0 if unset.
    pub fn icon(&self, part: usize) -> u64 {
        self.icons.iter().find(|(p, _)| *p == part).map_or(0, |(_, h)| *h)
    }

    /// `SB_SETMINHEIGHT`: sets the minimum client height; bar height becomes
    /// `(min_height + 2).max(DEFAULT_HEIGHT)`.
    pub fn set_min_height(&mut self, h: i32) {
        self.min_height = h.max(0);
    }

    /// Effective total bar height in pixels.
    pub fn height(&self) -> i32 {
        (self.min_height.saturating_add(BORDERS[1])).max(DEFAULT_HEIGHT)
    }

    /// `SB_GETRECT(part)`: `[left, top, right, bottom]` inside a bar of size `(bar_w, bar_h)`.
    /// Returns `None` if `part >= self.edges.len()`.
    pub fn part_rect(&self, part: usize, bar_w: i32, bar_h: i32) -> Option<[i32; 4]> {
        if part >= self.edges.len() {
            return None;
        }
        let mut left = BORDERS[0];
        for (i, &edge) in self.edges.iter().enumerate() {
            let right = if edge == -1 { bar_w } else { edge };
            if i == part {
                return Some([left, BORDERS[1], right, bar_h]);
            }
            left = right.saturating_add(BORDERS[2]);
        }
        None
    }

    /// Computes `[x, y, w, h]` placement in the parent's client coordinates on creation or
    /// `WM_SIZE`, respecting `CCS_NORESIZE`, `CCS_NOPARENTALIGN`, and `CCS_TOP`.
    /// Returns `None` when `CCS_NORESIZE` is set (keep current position and size).
    pub fn place(
        &self,
        style: u32,
        cur_x: i32,
        cur_y: i32,
        cur_w: i32,
        parent_w: i32,
        parent_h: i32,
    ) -> Option<[i32; 4]> {
        if style & CCS_NORESIZE != 0 {
            return None;
        }
        let h = self.height();
        if style & CCS_NOPARENTALIGN != 0 {
            return Some([cur_x, cur_y, cur_w, h]);
        }
        if style & CCS_BOTTOM == CCS_TOP {
            Some([0, 0, parent_w, h])
        } else {
            Some([0, parent_h.saturating_sub(h), parent_w, h])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn parts_clamp_and_preserve_text() {
        let mut s = StatusBar::default();
        assert_eq!(s.edges, [-1]);
        assert!(s.set_parts(&[100, 200, -1]));
        assert!(s.set_text(0, 0, &w("first")));
        assert!(s.set_text(1, 0x100, &w("second")));
        assert!(s.set_text(2, 0x200, &w("third")));
        assert_eq!(s.text(1).unwrap().1, 0x100);
        assert_eq!(s.text(2).unwrap().1, 0x200);
        assert!(!s.set_text(3, 0, &w("bad")));
        assert!(s.set_text(SB_SIMPLEID, 0, &w("simple")));
        assert!(s.text(SB_SIMPLEID).is_none());

        assert!(s.set_parts(&[200, 100, -1]));
        assert_eq!(s.edges, [200, 200, -1]);
        assert_eq!(s.text(0).unwrap().0, w("first"));
        assert_eq!(s.text(1).unwrap().0, w("second"));
        assert!(!s.set_parts(&[]));
        assert!(!s.set_parts(&[1; 257]));
        assert!(s.set_parts(&[1; 256]));
    }

    #[test]
    fn rects_icons_simple_and_height() {
        let mut s = StatusBar::default();
        assert!(s.set_parts(&[100, 200, -1]));
        assert_eq!(s.part_rect(0, 400, 22), Some([0, 2, 100, 22]));
        assert_eq!(s.part_rect(1, 400, 22), Some([102, 2, 200, 22]));
        assert_eq!(s.part_rect(2, 400, 22), Some([202, 2, 400, 22]));
        assert_eq!(s.part_rect(3, 400, 22), None);

        assert!(s.set_simple(true));
        assert!(!s.set_simple(true));
        assert!(s.simple);
        assert!(s.set_simple(false));
        assert!(!s.simple);

        s.set_icon(0, 0x1234);
        s.set_icon(5, 0x5678);
        assert_eq!(s.icon(0), 0x1234);
        assert_eq!(s.icon(5), 0x5678);
        s.set_icon(0, 0);
        assert_eq!(s.icon(0), 0);

        assert_eq!(s.height(), 22);
        s.set_min_height(40);
        assert_eq!(s.height(), 42);
    }

    #[test]
    fn placement_modes() {
        let s = StatusBar::default();
        assert_eq!(s.place(0, 10, 20, 50, 400, 300), Some([0, 278, 400, 22]));
        assert_eq!(s.place(CCS_TOP, 0, 100, 0, 400, 300), Some([0, 0, 400, 22]));
        assert_eq!(s.place(CCS_NORESIZE, 10, 20, 50, 400, 300), None);
        assert_eq!(s.place(CCS_NOPARENTALIGN, 10, 20, 50, 400, 300), Some([10, 20, 50, 22]));
    }
}
