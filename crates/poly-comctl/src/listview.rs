//! List view (`SysListView32`) state, columns, items, selection, virtual mode, and hit-testing
//! (`specs/windows/comctl32.dll/SysListView32.yaml`; `commctrl.h`).

use alloc::vec;
use alloc::vec::Vec;

/// `LVIF_*` mask flags (`commctrl.h`).
pub const LVIF_TEXT: u32 = 0x0001;
pub const LVIF_IMAGE: u32 = 0x0002;
pub const LVIF_PARAM: u32 = 0x0004;
pub const LVIF_STATE: u32 = 0x0008;
pub const LVIF_INDENT: u32 = 0x0010;

/// `LVIS_*` item state flags (`commctrl.h`).
pub const LVIS_FOCUSED: u32 = 0x0001;
pub const LVIS_SELECTED: u32 = 0x0002;

/// `LVNI_*` `LVM_GETNEXTITEM` flags (`commctrl.h`).
pub const LVNI_ALL: u32 = 0x0000;
pub const LVNI_FOCUSED: u32 = 0x0001;
pub const LVNI_SELECTED: u32 = 0x0002;
pub const LVNI_ABOVE: u32 = 0x0100;
pub const LVNI_BELOW: u32 = 0x0200;

/// `LVIR_*` `LVM_GETITEMRECT` codes (`commctrl.h`).
pub const LVIR_BOUNDS: i32 = 0;
pub const LVIR_ICON: i32 = 1;
pub const LVIR_LABEL: i32 = 2;
pub const LVIR_SELECTBOUNDS: i32 = 3;

/// `LVHT_*` hit-test flags (`commctrl.h`).
pub const LVHT_ONITEMLABEL: u32 = 0x0004;
pub const LVHT_NOWHERE: u32 = 0x0010;

/// `CLR_NONE` (`commctrl.h`).
pub const CLR_NONE: u32 = 0xFF00_0000;
/// `I_IMAGECALLBACK` (`commctrl.h`).
pub const I_IMAGECALLBACK: i32 = -1;
/// `LVCFMT_JUSTIFYMASK` / base bit added by Windows 5.82 `LVM_GETCOLUMNW`.
pub const LVCFMT_REPORT_BIT: i32 = 0x4000;
/// Default header and row heights (matches oracle report view at 96 dpi).
pub const HEADER_HEIGHT: i32 = 19;
pub const ROW_HEIGHT: i32 = 17;

/// A list view column.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Column {
    pub text: Vec<u16>,
    pub width: i32,
    pub fmt: i32,
    pub sub_item: i32,
}

/// One list view item and its sub-items. `None` text means `LPSTR_TEXTCALLBACK`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LvItem {
    pub sub_items: Vec<Option<Vec<u16>>>,
    pub state: u32,
    pub image: i32,
    pub param: isize,
    pub indent: i32,
}

/// Result of reading an item or sub-item's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemText<'a> {
    Literal(&'a [u16]),
    Callback,
    Missing,
}

/// A state-change notification (`LVN_ITEMCHANGING` / `LVN_ITEMCHANGED`) to send to the parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LvChange {
    pub changing: bool,
    pub item: i32,
    pub old_state: u32,
    pub new_state: u32,
    pub changed: u32,
}

/// The list view (`SysListView32`): report view columns, items (or virtual count with
/// `LVS_OWNERDATA`), selection/focus/mark, colors, and extended styles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListView {
    pub columns: Vec<Column>,
    pub items: Vec<LvItem>,
    pub owner_data: bool,
    pub virtual_count: usize,
    /// Sparse per-item states for `LVS_OWNERDATA` lists: `(index, state)`.
    pub virtual_states: Vec<(usize, u32)>,
    pub header: u64,
    pub ext_style: u32,
    pub single_sel: bool,
    pub selection_mark: i32,
    pub bk_color: Option<u32>,
    pub text_color: Option<u32>,
    pub text_bk_color: u32,
    pub row_height: i32,
    pub header_height: i32,
}

impl Default for ListView {
    fn default() -> Self {
        ListView {
            columns: Vec::new(),
            items: Vec::new(),
            owner_data: false,
            virtual_count: 0,
            virtual_states: Vec::new(),
            header: 0,
            ext_style: 0,
            single_sel: false,
            selection_mark: -1,
            bk_color: None,
            text_color: None,
            text_bk_color: CLR_NONE,
            row_height: ROW_HEIGHT,
            header_height: HEADER_HEIGHT,
        }
    }
}

impl ListView {
    /// `LVM_GETITEMCOUNT`.
    pub fn item_count(&self) -> usize {
        if self.owner_data { self.virtual_count } else { self.items.len() }
    }

    /// `LVM_SETITEMCOUNT` for `LVS_OWNERDATA`: returns previous virtual count.
    pub fn set_item_count(&mut self, count: usize) -> usize {
        let old = self.virtual_count;
        self.virtual_count = count;
        self.virtual_states.retain(|(i, _)| *i < count);
        old
    }

    /// `LVM_INSERTCOLUMN`: the index (one past the end appends), -1 for a negative one.
    pub fn insert_column(&mut self, index: i32, mut col: Column) -> i32 {
        if index < 0 {
            return -1;
        }
        let at = (index as usize).min(self.columns.len());
        col.fmt |= LVCFMT_REPORT_BIT;
        self.columns.insert(at, col);
        at as i32
    }

    /// `LVM_GETCOLUMN`.
    pub fn column(&self, index: i32) -> Option<&Column> {
        self.columns.get(usize::try_from(index).ok()?)
    }

    /// `LVM_GETCOLUMNWIDTH`.
    pub fn column_width(&self, index: i32) -> i32 {
        self.column(index).map_or(0, |c| c.width)
    }

    /// `LVM_SETCOLUMNWIDTH`.
    pub fn set_column_width(&mut self, index: i32, width: i32) -> bool {
        let Some(c) = usize::try_from(index).ok().and_then(|i| self.columns.get_mut(i)) else {
            return false;
        };
        c.width = width;
        true
    }

    /// `LVM_DELETECOLUMN`.
    pub fn delete_column(&mut self, index: i32) -> bool {
        match usize::try_from(index) {
            Ok(i) if i < self.columns.len() => {
                self.columns.remove(i);
                true
            }
            _ => false,
        }
    }

    /// Sum of column widths.
    pub fn total_column_width(&self) -> i32 {
        self.columns.iter().map(|c| c.width.max(0)).sum()
    }

    /// `LVM_INSERTITEM`: inserts an item at `index` (pushing others down; past the end appends).
    /// On an `LVS_OWNERDATA` list, returns 0 without inserting.
    pub fn insert_item(&mut self, index: i32, text: Option<&[u16]>, image: i32, param: isize) -> i32 {
        if self.owner_data {
            return 0;
        }
        if index < 0 {
            return -1;
        }
        let at = (index as usize).min(self.items.len());
        self.items.insert(at, LvItem { sub_items: vec![text.map(|t| t.to_vec())], state: 0, image, param, indent: 0 });
        at as i32
    }

    /// `LVM_SETITEMTEXT`: sets the text of a sub-item. Sub-items must be `< columns.len()`
    /// (sub-item 0 is always allowed when there are no columns).
    pub fn set_text(&mut self, item: i32, sub: i32, text: Option<&[u16]>) -> bool {
        let (Ok(i), Ok(s)) = (usize::try_from(item), usize::try_from(sub)) else {
            return false;
        };
        if s > 0 && s >= self.columns.len() {
            return false;
        }
        let Some(row) = self.items.get_mut(i) else {
            return false;
        };
        if row.sub_items.len() <= s {
            row.sub_items.resize(s + 1, None);
        }
        row.sub_items[s] = text.map(|t| t.to_vec());
        true
    }

    /// `LVM_GETITEMTEXT`: reads a sub-item's text (or signals callback / missing).
    /// On an `LVS_OWNERDATA` list, any item `< virtual_count` is `ItemText::Callback`.
    pub fn text(&self, item: i32, sub: i32) -> ItemText<'_> {
        let (Ok(i), Ok(s)) = (usize::try_from(item), usize::try_from(sub)) else {
            return ItemText::Missing;
        };
        if self.owner_data {
            return if i < self.virtual_count { ItemText::Callback } else { ItemText::Missing };
        }
        let Some(row) = self.items.get(i) else {
            return ItemText::Missing;
        };
        if s >= self.columns.len() && s > 0 {
            return ItemText::Literal(&[]);
        }
        match row.sub_items.get(s) {
            Some(Some(t)) => ItemText::Literal(t.as_slice()),
            Some(None) => ItemText::Callback,
            None if s == 0 => ItemText::Literal(&[]),
            None => ItemText::Callback,
        }
    }

    /// Reads raw state bits for `item`.
    pub fn raw_state(&self, item: usize) -> u32 {
        if self.owner_data {
            self.virtual_states.iter().find(|(i, _)| *i == item).map_or(0, |(_, s)| *s)
        } else {
            self.items.get(item).map_or(0, |it| it.state)
        }
    }

    fn write_raw_state(&mut self, item: usize, state: u32) {
        if self.owner_data {
            if state == 0 {
                self.virtual_states.retain(|(i, _)| *i != item);
            } else if let Some(e) = self.virtual_states.iter_mut().find(|(i, _)| *i == item) {
                e.1 = state;
            } else {
                self.virtual_states.push((item, state));
            }
        } else if let Some(it) = self.items.get_mut(item) {
            it.state = state;
        }
    }

    /// `LVM_GETITEMSTATE(item, mask)`.
    pub fn get_item_state(&self, item: i32, mask: u32) -> u32 {
        let Ok(i) = usize::try_from(item) else { return 0 };
        if i >= self.item_count() {
            return 0;
        }
        self.raw_state(i) & mask
    }

    /// `LVM_SETITEMSTATE(item, state, mask)`. Returns `(ok, notifications)`.
    /// Mirrors the oracle's exact notification ordering for focus moves, single-selection,
    /// select-all (`-1`), unchanged state, and `LVS_OWNERDATA`.
    pub fn set_item_state(&mut self, item: i32, state: u32, mask: u32) -> (bool, Vec<LvChange>) {
        let mut ev = Vec::new();
        let count = self.item_count();
        if item == -1 {
            if self.single_sel && (state & mask & LVIS_SELECTED != 0) {
                return (false, ev);
            }
            for i in 0..count {
                let (_, mut sub) = self.set_one_state(i, state, mask, false);
                ev.append(&mut sub);
            }
            return (true, ev);
        }
        let Ok(idx) = usize::try_from(item) else {
            return (false, ev);
        };
        if idx >= count {
            return (false, ev);
        }
        self.set_one_state(idx, state, mask, true)
    }

    fn set_one_state(&mut self, idx: usize, state: u32, mask: u32, allow_side_effects: bool) -> (bool, Vec<LvChange>) {
        let mut ev = Vec::new();
        let old_full = self.raw_state(idx);
        let old_masked = old_full & mask;
        let new_masked = state & mask;
        let new_full = (old_full & !mask) | new_masked;

        if self.owner_data {
            if old_masked != new_masked {
                self.write_raw_state(idx, new_full);
                if new_masked & LVIS_FOCUSED != 0 {
                    self.selection_mark = idx as i32;
                }
                ev.push(LvChange {
                    changing: false,
                    item: idx as i32,
                    old_state: old_masked,
                    new_state: new_masked,
                    changed: LVIF_STATE,
                });
            }
            return (true, ev);
        }

        // Single-selection: deselect any other selected item before selecting this one.
        if allow_side_effects && self.single_sel && (new_masked & LVIS_SELECTED != 0) {
            for j in 0..self.items.len() {
                if j != idx && self.items[j].state & LVIS_SELECTED != 0 {
                    let prev = self.items[j].state;
                    let next = prev & !LVIS_SELECTED;
                    ev.push(LvChange {
                        changing: true,
                        item: j as i32,
                        old_state: prev & LVIS_SELECTED,
                        new_state: 0,
                        changed: LVIF_STATE,
                    });
                    self.items[j].state = next;
                    ev.push(LvChange {
                        changing: false,
                        item: j as i32,
                        old_state: prev & LVIS_SELECTED,
                        new_state: 0,
                        changed: LVIF_STATE,
                    });
                }
            }
        }

        let old_focus = if allow_side_effects && (new_masked & LVIS_FOCUSED != 0) {
            (0..self.items.len()).find(|&j| j != idx && self.items[j].state & LVIS_FOCUSED != 0)
        } else {
            None
        };

        ev.push(LvChange {
            changing: true,
            item: idx as i32,
            old_state: old_masked,
            new_state: new_masked,
            changed: LVIF_STATE,
        });

        if let Some(prev_f) = old_focus {
            ev.push(LvChange {
                changing: true,
                item: prev_f as i32,
                old_state: LVIS_FOCUSED,
                new_state: 0,
                changed: LVIF_STATE,
            });
            self.items[prev_f].state &= !LVIS_FOCUSED;
            ev.push(LvChange {
                changing: false,
                item: prev_f as i32,
                old_state: LVIS_FOCUSED,
                new_state: 0,
                changed: LVIF_STATE,
            });
        }

        if old_masked != new_masked {
            self.items[idx].state = new_full;
            if new_masked & LVIS_FOCUSED != 0 && old_focus.is_none() {
                self.selection_mark = idx as i32;
            }
            ev.push(LvChange {
                changing: false,
                item: idx as i32,
                old_state: old_masked,
                new_state: new_masked,
                changed: LVIF_STATE,
            });
        }

        (true, ev)
    }

    /// `LVM_GETSELECTEDCOUNT`.
    pub fn selected_count(&self) -> usize {
        if self.owner_data {
            self.virtual_states.iter().filter(|(_, s)| *s & LVIS_SELECTED != 0).count()
        } else {
            self.items.iter().filter(|it| it.state & LVIS_SELECTED != 0).count()
        }
    }

    /// `LVM_GETNEXTITEM(from, flags)`.
    pub fn get_next_item(&self, from: i32, flags: u32) -> i32 {
        let count = self.item_count() as i32;
        if count == 0 {
            return -1;
        }
        let want_sel = flags & LVNI_SELECTED != 0;
        let want_foc = flags & LVNI_FOCUSED != 0;
        let matches = |i: usize| {
            let st = self.raw_state(i);
            (!want_sel || st & LVIS_SELECTED != 0) && (!want_foc || st & LVIS_FOCUSED != 0)
        };
        if flags & LVNI_ABOVE != 0 {
            let start = if from < 0 { count - 1 } else { from - 1 };
            if start < 0 {
                return -1;
            }
            for i in (0..=start.min(count - 1)).rev() {
                if matches(i as usize) {
                    return i;
                }
            }
            -1
        } else {
            let start = if from < 0 { 0 } else { from + 1 };
            for i in start..count {
                if matches(i as usize) {
                    return i;
                }
            }
            -1
        }
    }

    /// `LVM_GETITEMRECT(item, code)`: `[left, top, right, bottom]`.
    pub fn item_rect(&self, item: i32, code: i32) -> Option<[i32; 4]> {
        let idx = usize::try_from(item).ok()?;
        if idx >= self.item_count() {
            return None;
        }
        let top = self.header_height + (idx as i32) * self.row_height;
        let bottom = top + self.row_height;
        let total = self.total_column_width();
        let label_right = match self.text(item, 0) {
            ItemText::Literal(t) => ((t.len() as i32) * 7 + 12).max(20).min(total.max(20)),
            _ => 60,
        };
        Some(match code {
            LVIR_BOUNDS => [0, top, total, bottom],
            LVIR_ICON => [2, top, 18, bottom],
            LVIR_LABEL => [2, top, label_right, bottom],
            LVIR_SELECTBOUNDS => [2, top, label_right, bottom],
            _ => return None,
        })
    }

    /// `LVM_HITTEST(x, y)`: returns `(item_index_or_minus1, LVHT_*)`.
    pub fn hit_test(&self, x: i32, y: i32) -> (i32, u32) {
        if y < self.header_height || x < 0 {
            return (-1, LVHT_NOWHERE);
        }
        let idx = (y - self.header_height) / self.row_height;
        if idx >= 0 && (idx as usize) < self.item_count() && x < self.total_column_width().max(1) {
            (idx, LVHT_ONITEMLABEL)
        } else {
            (-1, LVHT_NOWHERE)
        }
    }

    /// Handles `WM_KEYDOWN` navigation keys (`VK_DOWN`, `VK_UP`, `VK_HOME`, `VK_END`),
    /// returning the state-change notifications emitted.
    pub fn key_down(&mut self, vk: u32) -> Vec<LvChange> {
        let count = self.item_count() as i32;
        if count == 0 {
            return Vec::new();
        }
        let cur = self.get_next_item(-1, LVNI_FOCUSED);
        let target = match vk {
            // VK_DOWN
            0x28 => {
                if cur < 0 {
                    0
                } else {
                    (cur + 1).min(count - 1)
                }
            }
            // VK_UP
            0x26 => {
                if cur < 0 {
                    0
                } else {
                    (cur - 1).max(0)
                }
            }
            // VK_HOME
            0x24 => 0,
            // VK_END
            0x23 => count - 1,
            _ => return Vec::new(),
        };
        let mut ev = Vec::new();
        // Deselect/unfocus existing items.
        if cur >= 0 && cur != target {
            let old = self.raw_state(cur as usize);
            for bit in [LVIS_FOCUSED, LVIS_SELECTED] {
                if old & bit != 0 {
                    ev.push(LvChange { changing: true, item: cur, old_state: bit, new_state: 0, changed: LVIF_STATE });
                    let s = self.raw_state(cur as usize) & !bit;
                    self.write_raw_state(cur as usize, s);
                    ev.push(LvChange { changing: false, item: cur, old_state: bit, new_state: 0, changed: LVIF_STATE });
                }
            }
        }
        for i in 0..count as usize {
            if i as i32 != target && self.raw_state(i) & LVIS_SELECTED != 0 {
                ev.push(LvChange {
                    changing: true,
                    item: i as i32,
                    old_state: LVIS_SELECTED,
                    new_state: 0,
                    changed: LVIF_STATE,
                });
                let s = self.raw_state(i) & !LVIS_SELECTED;
                self.write_raw_state(i, s);
                ev.push(LvChange {
                    changing: false,
                    item: i as i32,
                    old_state: LVIS_SELECTED,
                    new_state: 0,
                    changed: LVIF_STATE,
                });
            }
        }
        let want = LVIS_FOCUSED | LVIS_SELECTED;
        let old = self.raw_state(target as usize) & want;
        if old != want {
            ev.push(LvChange { changing: true, item: target, old_state: old, new_state: want, changed: LVIF_STATE });
            self.write_raw_state(target as usize, (self.raw_state(target as usize) & !want) | want);
            self.selection_mark = target;
            ev.push(LvChange { changing: false, item: target, old_state: old, new_state: want, changed: LVIF_STATE });
        }
        ev
    }

    /// `LVM_DELETEITEM`.
    pub fn delete(&mut self, item: i32) -> bool {
        if self.owner_data {
            return usize::try_from(item).is_ok_and(|i| i < self.virtual_count);
        }
        match usize::try_from(item) {
            Ok(i) if i < self.items.len() => {
                self.items.remove(i);
                true
            }
            _ => false,
        }
    }

    /// `LVM_DELETEALLITEMS`: returns how many items existed before clearing.
    pub fn delete_all(&mut self) -> usize {
        if self.owner_data {
            let n = self.virtual_count;
            self.virtual_count = 0;
            self.virtual_states.clear();
            n
        } else {
            let n = self.items.len();
            self.items.clear();
            n
        }
    }

    /// `LVM_SETEXTENDEDLISTVIEWSTYLE(mask, style)`: returns old extended style.
    pub fn set_ext_style(&mut self, mask: u32, style: u32) -> u32 {
        let old = self.ext_style;
        if mask == 0 {
            self.ext_style = style;
        } else {
            self.ext_style = (self.ext_style & !mask) | (style & mask);
        }
        old
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn columns_items_and_sub_items() {
        let mut l = ListView::default();
        assert_eq!(l.insert_column(0, Column { text: w("Name"), width: 120, fmt: 0, sub_item: 0 }), 0);
        assert_eq!(l.insert_column(1, Column { text: w("Size"), width: 80, fmt: 1, sub_item: 1 }), 1);
        assert_eq!(l.insert_column(0, Column { text: w("Front"), width: 30, fmt: 0, sub_item: 3 }), 0);
        assert_eq!(l.column(0).unwrap().fmt, 16384);
        assert_eq!(l.column(2).unwrap().fmt, 16385);
        assert_eq!(l.total_column_width(), 230);
        assert!(l.set_column_width(1, 90));
        assert!(!l.set_column_width(9, 90));
        assert!(l.delete_column(0));
        assert!(!l.delete_column(9));

        assert_eq!(l.insert_item(0, Some(&w("alpha")), 0, 11), 0);
        assert_eq!(l.insert_item(0, Some(&w("gamma")), 0, 33), 0);
        assert_eq!(l.insert_item(-1, Some(&w("bad")), 0, 0), -1);
        assert!(l.set_text(1, 1, Some(&w("one-1"))));
        assert!(!l.set_text(1, 4, Some(&w("no-col"))));
        assert_eq!(l.text(1, 1), ItemText::Literal(&w("one-1")));
        assert_eq!(l.text(1, 0), ItemText::Literal(&w("alpha")));
        assert_eq!(l.text(9, 0), ItemText::Missing);

        // Callback text.
        assert!(l.set_text(1, 1, None));
        assert_eq!(l.text(1, 1), ItemText::Callback);
    }

    #[test]
    fn selection_single_sel_and_keys() {
        let mut l = ListView::default();
        l.insert_column(0, Column { text: w("Name"), width: 200, fmt: 0, sub_item: 0 });
        for i in 0..5 {
            l.insert_item(i, Some(&w("row")), 0, i as isize);
        }
        let (ok, ev) = l.set_item_state(1, LVIS_SELECTED, LVIS_SELECTED);
        assert!(ok && ev.len() == 2);
        assert_eq!(l.selected_count(), 1);
        let (_, ev_same) = l.set_item_state(1, LVIS_SELECTED, LVIS_SELECTED);
        assert_eq!(ev_same.len(), 1);
        assert!(ev_same[0].changing);

        let (_, ev_foc) = l.set_item_state(3, LVIS_FOCUSED, LVIS_FOCUSED);
        assert!(ev_foc.len() == 2);
        assert_eq!(l.selection_mark, 3);
        l.set_item_state(2, LVIS_FOCUSED, LVIS_FOCUSED);
        assert_eq!(l.selection_mark, 3);

        assert_eq!(l.get_next_item(-1, LVNI_SELECTED), 1);
        assert_eq!(l.get_next_item(-1, LVNI_FOCUSED), 2);
        assert_eq!(l.get_next_item(4, LVNI_ABOVE | LVNI_SELECTED), 1);

        // Single-sel mode.
        l.single_sel = true;
        l.set_item_state(-1, 0, LVIS_SELECTED);
        assert!(l.set_item_state(1, LVIS_SELECTED, LVIS_SELECTED).0);
        assert!(l.set_item_state(3, LVIS_SELECTED, LVIS_SELECTED).0);
        assert_eq!(l.selected_count(), 1);
        assert_eq!(l.get_next_item(-1, LVNI_SELECTED), 3);
        assert!(!l.set_item_state(-1, LVIS_SELECTED, LVIS_SELECTED).0);

        // Hit-test & keys.
        let r = l.item_rect(2, LVIR_BOUNDS).unwrap();
        assert_eq!(l.hit_test(10, (r[1] + r[3]) / 2), (2, LVHT_ONITEMLABEL));
        assert_eq!(l.hit_test(5, 5000), (-1, LVHT_NOWHERE));

        l.set_item_state(2, 0, LVIS_FOCUSED);
        l.key_down(0x28); // VK_DOWN -> item 0
        assert_eq!(l.get_next_item(-1, LVNI_FOCUSED), 0);
        l.key_down(0x28); // VK_DOWN -> item 1
        assert_eq!(l.get_next_item(-1, LVNI_FOCUSED), 1);
        l.key_down(0x23); // VK_END -> item 4
        assert_eq!(l.get_next_item(-1, LVNI_FOCUSED), 4);
        l.key_down(0x24); // VK_HOME -> item 0
        assert_eq!(l.get_next_item(-1, LVNI_FOCUSED), 0);
    }

    #[test]
    fn owner_data_and_ext_style() {
        let mut l = ListView { owner_data: true, ..Default::default() };
        l.set_item_count(100);
        assert_eq!(l.item_count(), 100);
        assert_eq!(l.insert_item(0, Some(&w("x")), 0, 0), 0);
        assert_eq!(l.text(7, 2), ItemText::Callback);
        assert_eq!(l.text(120, 0), ItemText::Missing);
        let (ok, ev) = l.set_item_state(3, LVIS_SELECTED, LVIS_SELECTED);
        assert!(ok && ev.len() == 1 && !ev[0].changing);
        assert_eq!(l.selected_count(), 1);
        assert_eq!(l.delete_all(), 100);
        assert_eq!(l.item_count(), 0);

        assert_eq!(l.set_ext_style(0, 0x21), 0);
        assert_eq!(l.ext_style, 0x21);
        assert_eq!(l.set_ext_style(0x01, 0), 0x21);
        assert_eq!(l.ext_style, 0x20);
    }
}
