//! Tree view (`SysTreeView32`) state, sorting, expanding, selection, hit-testing, and keys
//! (`specs/windows/comctl32.dll/SysTreeView32.yaml`; `commctrl.h`).

use alloc::vec;
use alloc::vec::Vec;

/// A tree view item's handle (never 0).
pub type TreeItem = u32;

/// `TVGN_*` navigation / selection codes (`commctrl.h`).
pub const TVGN_ROOT: u32 = 0;
pub const TVGN_NEXT: u32 = 1;
pub const TVGN_PREVIOUS: u32 = 2;
pub const TVGN_PARENT: u32 = 3;
pub const TVGN_CHILD: u32 = 4;
pub const TVGN_FIRSTVISIBLE: u32 = 5;
pub const TVGN_NEXTVISIBLE: u32 = 6;
pub const TVGN_PREVIOUSVISIBLE: u32 = 7;
pub const TVGN_DROPHILITE: u32 = 8;
pub const TVGN_CARET: u32 = 9;
pub const TVGN_LASTVISIBLE: u32 = 10;

/// `TVI_*` sentinel handles (`commctrl.h`).
pub const TVI_ROOT: u64 = 0xFFFF_FFFF_FFFF_0000;
pub const TVI_FIRST: u64 = 0xFFFF_FFFF_FFFF_0001;
pub const TVI_LAST: u64 = 0xFFFF_FFFF_FFFF_0002;
pub const TVI_SORT: u64 = 0xFFFF_FFFF_FFFF_0003;

/// `TVIS_*` state flags (`commctrl.h`).
pub const TVIS_SELECTED: u32 = 0x0002;
pub const TVIS_DROPHILITED: u32 = 0x0008;
pub const TVIS_EXPANDED: u32 = 0x0020;
pub const TVIS_EXPANDEDONCE: u32 = 0x0040;

/// `TVE_*` expand action flags (`commctrl.h`).
pub const TVE_COLLAPSE: u32 = 0x0001;
pub const TVE_EXPAND: u32 = 0x0002;
pub const TVE_TOGGLE: u32 = 0x0003;
pub const TVE_COLLAPSERESET: u32 = 0x8000;

/// `TVHT_*` hit-test flags (`commctrl.h`).
pub const TVHT_NOWHERE: u32 = 0x0001;
pub const TVHT_ONITEMLABEL: u32 = 0x0004;
pub const TVHT_ONITEMBUTTON: u32 = 0x0010;
pub const TVHT_ONITEMRIGHT: u32 = 0x0020;
pub const TVHT_ABOVE: u32 = 0x0100;
pub const TVHT_TOLEFT: u32 = 0x0800;

/// `I_CHILDRENCALLBACK` (`commctrl.h`).
pub const I_CHILDRENCALLBACK: i32 = -1;
/// `CLR_NONE` / default tree colors (oracle returns `0xFFFF_FFFF`).
pub const CLR_DEFAULT_TREE: u32 = 0xFFFF_FFFF;
/// Default and minimum indent in pixels (oracle enforces min 17).
pub const DEFAULT_INDENT: i32 = 19;
pub const MIN_INDENT: i32 = 17;
/// Default item height in pixels (oracle rounds odd heights down to even).
pub const DEFAULT_ITEM_HEIGHT: i32 = 18;
/// Left margin before root item text (button area).
pub const ROOT_TEXT_OFFSET: i32 = 20;

/// Public snapshot of a node for `TVM_GETITEMW` and `NMTREEVIEWW`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeNode {
    pub id: TreeItem,
    pub parent: TreeItem,
    pub text: Vec<u16>,
    pub param: isize,
    pub image: i32,
    pub sel_image: i32,
    /// `None` = auto-derive from actual children; `Some(-1)` = `I_CHILDRENCALLBACK`.
    pub children: Option<i32>,
    pub state: u32,
    /// Set by `TVE_COLLAPSE | TVE_COLLAPSERESET`; cleared when a child is inserted.
    pub was_reset: bool,
}

/// ASCII case-insensitive comparison for UTF-16 slices (`TVI_SORT`).
fn cmp_ci(a: &[u16], b: &[u16]) -> core::cmp::Ordering {
    for (&x, &y) in a.iter().zip(b.iter()) {
        let lx = if x < 128 { (x as u8).to_ascii_lowercase() as u16 } else { x };
        let ly = if y < 128 { (y as u8).to_ascii_lowercase() as u16 } else { y };
        match lx.cmp(&ly) {
            core::cmp::Ordering::Equal => {}
            ord => return ord,
        }
    }
    a.len().cmp(&b.len())
}

/// The tree view (`SysTreeView32`): items in display order, each with its parent; handles are
/// allocated monotonically and never reused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeView {
    nodes: Vec<TreeNode>,
    next: TreeItem,
    pub caret: TreeItem,
    pub drop_hilite: TreeItem,
    pub first_visible: TreeItem,
    pub indent: i32,
    pub item_height: i32,
    pub bk_color: u32,
    pub text_color: u32,
}

impl Default for TreeView {
    fn default() -> Self {
        TreeView {
            nodes: Vec::new(),
            next: 0,
            caret: 0,
            drop_hilite: 0,
            first_visible: 0,
            indent: DEFAULT_INDENT,
            item_height: DEFAULT_ITEM_HEIGHT,
            bk_color: CLR_DEFAULT_TREE,
            text_color: CLR_DEFAULT_TREE,
        }
    }
}

impl TreeView {
    fn siblings(&self, parent: TreeItem) -> Vec<TreeItem> {
        self.nodes.iter().filter(|n| n.parent == parent).map(|n| n.id).collect()
    }

    fn position(&self, id: TreeItem) -> Option<usize> {
        self.nodes.iter().position(|n| n.id == id)
    }

    /// `TVM_INSERTITEM`: under `parent` (0: root) after `after` (`TVI_FIRST`, `TVI_LAST`,
    /// `TVI_SORT`, or a sibling handle).
    pub fn insert(&mut self, parent: TreeItem, after: u64, text: &[u16]) -> TreeItem {
        self.insert_full(parent, after, text, 0, 0, 0, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_full(
        &mut self,
        parent: TreeItem,
        after: u64,
        text: &[u16],
        param: isize,
        image: i32,
        sel_image: i32,
        children: Option<i32>,
    ) -> TreeItem {
        if parent != 0 && self.position(parent).is_none() {
            return 0;
        }
        self.next += 1;
        let id = self.next;
        let sibs = self.siblings(parent);
        let before: Option<TreeItem> = match after {
            TVI_FIRST => sibs.first().copied(),
            TVI_LAST => None,
            TVI_SORT => sibs.iter().copied().find(|&s| {
                self.position(s).is_some_and(|pi| cmp_ci(text, &self.nodes[pi].text) == core::cmp::Ordering::Less)
            }),
            a => match sibs.iter().position(|&s| u64::from(s) == a) {
                Some(p) => sibs.get(p + 1).copied(),
                None => None,
            },
        };
        let at = match before {
            Some(b) => self.position(b).unwrap_or(self.nodes.len()),
            None => match sibs.last() {
                Some(&last) => self.end_of(last),
                None => match parent {
                    0 => self.nodes.len(),
                    p => self.end_of(p),
                },
            },
        };
        if let Some(p) = self.node_mut(parent) {
            p.was_reset = false;
        }
        self.nodes.insert(
            at,
            TreeNode { id, parent, text: text.to_vec(), param, image, sel_image, children, state: 0, was_reset: false },
        );
        id
    }

    /// Index right after `id` and all its descendants.
    fn end_of(&self, id: TreeItem) -> usize {
        let Some(p) = self.position(id) else { return self.nodes.len() };
        let mut end = p + 1;
        let mut family = vec![id];
        while end < self.nodes.len() && family.contains(&self.nodes[end].parent) {
            family.push(self.nodes[end].id);
            end += 1;
        }
        end
    }

    /// `TVM_GETCOUNT`.
    pub fn count(&self) -> usize {
        self.nodes.len()
    }

    /// Read a node by handle.
    pub fn node(&self, id: TreeItem) -> Option<&TreeNode> {
        self.position(id).map(|i| &self.nodes[i])
    }

    /// Mutate a node by handle.
    pub fn node_mut(&mut self, id: TreeItem) -> Option<&mut TreeNode> {
        let i = self.position(id)?;
        Some(&mut self.nodes[i])
    }

    /// Whether `id` currently has any direct child nodes.
    pub fn has_children(&self, id: TreeItem) -> bool {
        self.nodes.iter().any(|n| n.parent == id)
    }

    /// Effective `cChildren`: `Some(n)` if resolved, `None` if `I_CHILDRENCALLBACK`.
    pub fn effective_children(&self, id: TreeItem) -> Option<i32> {
        let n = self.node(id)?;
        match n.children {
            Some(I_CHILDRENCALLBACK) => None,
            Some(v) => Some(v),
            None => Some(i32::from(self.has_children(id))),
        }
    }

    /// Depth of `id` (0 for roots).
    pub fn depth(&self, id: TreeItem) -> i32 {
        let mut d = 0i32;
        let mut cur = id;
        while let Some(n) = self.node(cur) {
            if n.parent == 0 {
                break;
            }
            d += 1;
            cur = n.parent;
        }
        d
    }

    /// Ancestors of `id` that are currently collapsed, from outermost root down.
    pub fn collapsed_ancestors(&self, id: TreeItem) -> Vec<TreeItem> {
        let mut list = Vec::new();
        let mut cur = match self.node(id) {
            Some(n) => n.parent,
            None => return list,
        };
        while cur != 0 {
            if let Some(n) = self.node(cur) {
                if n.state & TVIS_EXPANDED == 0 {
                    list.push(cur);
                }
                cur = n.parent;
            } else {
                break;
            }
        }
        list.reverse();
        list
    }

    /// All currently visible items (roots and descendants of expanded ancestors) in display order.
    pub fn visible_items(&self) -> Vec<TreeItem> {
        let mut out = Vec::new();
        let mut collapsed_depth: Option<i32> = None;
        for n in &self.nodes {
            let d = self.depth(n.id);
            if let Some(cd) = collapsed_depth {
                if d > cd {
                    continue;
                }
                collapsed_depth = None;
            }
            out.push(n.id);
            if n.state & TVIS_EXPANDED == 0 {
                collapsed_depth = Some(d);
            }
        }
        out
    }

    /// `TVM_GETNEXTITEM`: 0 for none.
    pub fn next_item(&self, kind: u32, item: TreeItem) -> TreeItem {
        match kind {
            TVGN_ROOT => self.siblings(0).first().copied().unwrap_or(0),
            TVGN_CHILD => {
                let p = if item as u64 == TVI_ROOT { 0 } else { item };
                self.siblings(p).first().copied().unwrap_or(0)
            }
            TVGN_PARENT => self.position(item).map_or(0, |i| self.nodes[i].parent),
            TVGN_NEXT | TVGN_PREVIOUS => {
                let Some(i) = self.position(item) else { return 0 };
                let sibs = self.siblings(self.nodes[i].parent);
                let at = sibs.iter().position(|&s| s == item).unwrap_or(0);
                if kind == TVGN_NEXT {
                    sibs.get(at + 1).copied().unwrap_or(0)
                } else {
                    at.checked_sub(1).map_or(0, |p| sibs[p])
                }
            }
            TVGN_CARET => self.caret,
            TVGN_DROPHILITE => self.drop_hilite,
            TVGN_FIRSTVISIBLE => {
                let vis = self.visible_items();
                if self.first_visible != 0 && vis.contains(&self.first_visible) {
                    self.first_visible
                } else {
                    vis.first().copied().unwrap_or(0)
                }
            }
            TVGN_LASTVISIBLE => self.visible_items().last().copied().unwrap_or(0),
            TVGN_NEXTVISIBLE => {
                let vis = self.visible_items();
                let at = vis.iter().position(|&x| x == item);
                at.and_then(|i| vis.get(i + 1).copied()).unwrap_or(0)
            }
            TVGN_PREVIOUSVISIBLE => {
                let vis = self.visible_items();
                let at = vis.iter().position(|&x| x == item);
                at.and_then(|i| i.checked_sub(1)).map_or(0, |p| vis[p])
            }
            _ => 0,
        }
    }

    /// `TVM_SETINDENT`: enforces minimum indent of `MIN_INDENT` (17).
    pub fn set_indent(&mut self, indent: i32) {
        self.indent = indent.max(MIN_INDENT);
    }

    /// `TVM_SETITEMHEIGHT`: odd heights round down to even; `-1` restores default. Returns old height.
    pub fn set_item_height(&mut self, h: i32) -> i32 {
        let old = self.item_height;
        self.item_height = if h < 0 { DEFAULT_ITEM_HEIGHT } else { (h & !1).max(2) };
        old
    }

    /// `TVM_GETITEMRECT`: `[left, top, right, bottom]` for a visible item.
    pub fn item_rect(&self, id: TreeItem, text_only: bool, width: i32) -> Option<[i32; 4]> {
        let vis = self.visible_items();
        let start =
            if self.first_visible != 0 { vis.iter().position(|&x| x == self.first_visible).unwrap_or(0) } else { 0 };
        let pos = vis[start..].iter().position(|&x| x == id)?;
        let top = (pos as i32) * self.item_height;
        let bottom = top + self.item_height;
        if !text_only {
            return Some([0, top, width.max(0), bottom]);
        }
        let d = self.depth(id);
        let text_left = ROOT_TEXT_OFFSET + d * self.indent;
        let len = self.node(id).map_or(0, |n| n.text.len() as i32);
        let text_right = (text_left + (len * 7).max(16) + 8).min(width.max(text_left + 16));
        Some([text_left, top, text_right, bottom])
    }

    /// `TVM_HITTEST(x, y, width)`: returns `(item_or_0, TVHT_*)`.
    pub fn hit_test(&self, x: i32, y: i32, width: i32) -> (TreeItem, u32) {
        let mut flags = 0u32;
        if x < 0 {
            flags |= TVHT_TOLEFT;
        }
        if y < 0 {
            flags |= TVHT_ABOVE;
        }
        if flags != 0 {
            return (0, flags);
        }
        let vis = self.visible_items();
        let start =
            if self.first_visible != 0 { vis.iter().position(|&x| x == self.first_visible).unwrap_or(0) } else { 0 };
        let row = (y / self.item_height) as usize;
        let Some(&id) = vis.get(start + row) else {
            return (0, TVHT_NOWHERE);
        };
        let Some(tr) = self.item_rect(id, true, width) else {
            return (0, TVHT_NOWHERE);
        };
        let btn_left = (tr[0] - 16).max(0);
        if x >= btn_left && x < tr[0] && self.has_children(id) {
            (id, TVHT_ONITEMBUTTON)
        } else if x >= tr[0] && x < tr[2] {
            (id, TVHT_ONITEMLABEL)
        } else if x >= tr[2] {
            (id, TVHT_ONITEMRIGHT)
        } else {
            (id, TVHT_ONITEMLABEL)
        }
    }

    /// `TVM_EXPAND` with `TVE_COLLAPSE | TVE_COLLAPSERESET`: clears expanded flags and removes
    /// all descendants, returning their `(id, param)` list for `TVN_DELETEITEMW`.
    pub fn collapse_reset(&mut self, item: TreeItem) -> Vec<(TreeItem, isize)> {
        let Some(p) = self.position(item) else {
            return Vec::new();
        };
        let end = self.end_of(item);
        let gone: Vec<(TreeItem, isize)> = self.nodes[p + 1..end].iter().map(|n| (n.id, n.param)).collect();
        self.nodes.drain(p + 1..end);
        if gone.iter().any(|(id, _)| *id == self.caret) {
            self.caret = 0;
        }
        if let Some(n) = self.node_mut(item) {
            n.state &= !(TVIS_EXPANDED | TVIS_EXPANDEDONCE);
            n.was_reset = true;
        }
        gone
    }

    /// Resolves `TVE_TOGGLE` to `TVE_EXPAND` or `TVE_COLLAPSE`.
    pub fn resolve_expand_action(&self, action: u32, item: TreeItem) -> Option<u32> {
        let st = self.node(item)?.state;
        match action & 0x3 {
            TVE_EXPAND => Some(TVE_EXPAND),
            TVE_COLLAPSE => Some(TVE_COLLAPSE),
            TVE_TOGGLE => Some(if st & TVIS_EXPANDED != 0 { TVE_COLLAPSE } else { TVE_EXPAND }),
            _ => None,
        }
    }

    /// Sets `TVIS_EXPANDED` / `TVIS_EXPANDEDONCE` for `TVE_EXPAND` or clears `TVIS_EXPANDED` for `TVE_COLLAPSE`.
    pub fn apply_expand(&mut self, action: u32, item: TreeItem) {
        if let Some(n) = self.node_mut(item) {
            if action == TVE_EXPAND {
                n.state |= TVIS_EXPANDED | TVIS_EXPANDEDONCE;
            } else if action == TVE_COLLAPSE {
                n.state &= !TVIS_EXPANDED;
            }
        }
    }

    /// `TVM_SELECTITEM` with `TVGN_CARET`. Updates `TVIS_SELECTED` on old and new items.
    pub fn select(&mut self, item: TreeItem) -> bool {
        if item != 0 && self.position(item).is_none() {
            return false;
        }
        if self.caret != 0
            && let Some(old) = self.node_mut(self.caret)
        {
            old.state &= !TVIS_SELECTED;
        }
        self.caret = item;
        if item != 0
            && let Some(new) = self.node_mut(item)
        {
            new.state |= TVIS_SELECTED;
        }
        true
    }

    /// `TVM_SELECTITEM` with `TVGN_DROPHILITE`.
    pub fn set_drop_hilite(&mut self, item: TreeItem) -> bool {
        if item != 0 && self.position(item).is_none() {
            return false;
        }
        if self.drop_hilite != 0
            && let Some(old) = self.node_mut(self.drop_hilite)
        {
            old.state &= !TVIS_DROPHILITED;
        }
        self.drop_hilite = item;
        if item != 0
            && let Some(new) = self.node_mut(item)
        {
            new.state |= TVIS_DROPHILITED;
        }
        true
    }

    /// `TVM_DELETEITEM`: removes the item and its descendants (`TVI_ROOT`: everything).
    /// Returns `Some((deleted, new_caret_candidate))` or `None` if handle not found.
    pub fn delete_with_info(&mut self, item: u64) -> Option<(Vec<(TreeItem, isize)>, TreeItem)> {
        if item == TVI_ROOT {
            let gone = self.nodes.iter().map(|n| (n.id, n.param)).collect();
            self.nodes.clear();
            self.caret = 0;
            self.drop_hilite = 0;
            self.first_visible = 0;
            return Some((gone, 0));
        }
        let id = u32::try_from(item).ok()?;
        let p = self.position(id)?;
        let parent = self.nodes[p].parent;
        let next_sib = {
            let sibs = self.siblings(parent);
            sibs.iter().position(|&s| s == id).and_then(|i| sibs.get(i + 1).copied()).unwrap_or(0)
        };
        let end = self.end_of(id);
        let gone: Vec<(TreeItem, isize)> = self.nodes[p..end].iter().map(|n| (n.id, n.param)).collect();
        self.nodes.drain(p..end);
        let deleted_caret = gone.iter().any(|(g, _)| *g == self.caret);
        if deleted_caret {
            self.caret = 0;
        }
        if gone.iter().any(|(g, _)| *g == self.drop_hilite) {
            self.drop_hilite = 0;
        }
        if gone.iter().any(|(g, _)| *g == self.first_visible) {
            self.first_visible = 0;
        }
        Some((gone, if deleted_caret { next_sib } else { 0 }))
    }

    /// Backwards-compatible `TVM_DELETEITEM` returning bool.
    pub fn delete(&mut self, item: u64) -> bool {
        self.delete_with_info(item).is_some()
    }

    /// The text of an item.
    pub fn text(&self, item: TreeItem) -> Option<&[u16]> {
        self.position(item).map(|i| self.nodes[i].text.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn sort_navigation_and_visibility() {
        let mut t = TreeView::default();
        let a = t.insert(0, TVI_LAST, &w("Root A"));
        let a1 = t.insert(a, TVI_LAST, &w("A1"));
        let _a2 = t.insert(a, TVI_LAST, &w("A2"));
        let a0 = t.insert(a, TVI_FIRST, &w("A0"));
        let _a1b = t.insert(a, u64::from(a1), &w("A1b"));
        let b = t.insert(0, TVI_LAST, &w("Root B"));
        let c = t.insert(0, TVI_SORT, &w("Aardvark"));
        let z = t.insert(0, TVI_SORT, &w("zebra"));
        let m = t.insert(0, TVI_SORT, &w("Middle"));
        assert_eq!(t.count(), 9);
        assert_eq!(t.next_item(TVGN_ROOT, 0), c);
        assert_eq!(t.next_item(TVGN_NEXT, c), m);
        assert_eq!(t.next_item(TVGN_NEXT, m), a);
        assert_eq!(t.next_item(TVGN_NEXT, a), b);
        assert_eq!(t.next_item(TVGN_NEXT, b), z);
        assert_eq!(t.next_item(TVGN_NEXTVISIBLE, a), b);
        assert_eq!(t.next_item(TVGN_LASTVISIBLE, 0), z);
        assert_eq!(t.next_item(TVGN_CHILD, a), a0);

        t.apply_expand(TVE_EXPAND, a);
        assert_eq!(t.next_item(TVGN_NEXTVISIBLE, a), a0);
        assert_eq!(t.node(a).unwrap().state, TVIS_EXPANDED | TVIS_EXPANDEDONCE);
        t.apply_expand(TVE_COLLAPSE, a);
        assert_eq!(t.node(a).unwrap().state, TVIS_EXPANDEDONCE);
    }

    #[test]
    fn indent_height_rects_and_hittest() {
        let mut t = TreeView::default();
        t.set_indent(2);
        assert_eq!(t.indent, MIN_INDENT);
        t.set_indent(30);
        assert_eq!(t.indent, 30);

        t.set_item_height(21);
        assert_eq!(t.item_height, 20);
        t.set_item_height(-1);
        assert_eq!(t.item_height, DEFAULT_ITEM_HEIGHT);
        t.set_item_height(20);

        let a = t.insert(0, TVI_LAST, &w("Root A"));
        let a1 = t.insert(a, TVI_LAST, &w("A1"));
        let b = t.insert(0, TVI_LAST, &w("Root B"));
        let ra = t.item_rect(a, false, 300).unwrap();
        let rb = t.item_rect(b, false, 300).unwrap();
        assert_eq!(rb[1], ra[3]);
        assert!(t.item_rect(a1, false, 300).is_none());

        t.apply_expand(TVE_EXPAND, a);
        let ta = t.item_rect(a, true, 300).unwrap();
        let ta1 = t.item_rect(a1, true, 300).unwrap();
        assert_eq!(ta1[0] - ta[0], t.indent);

        assert_eq!(t.hit_test(-1, -1, 300), (0, TVHT_ABOVE | TVHT_TOLEFT));
        assert_eq!(t.hit_test(10, 500, 300), (0, TVHT_NOWHERE));
        assert_eq!(t.hit_test(ta[0] + 2, ta[1] + 2, 300), (a, TVHT_ONITEMLABEL));
        assert_eq!(t.hit_test(ta[2] + 5, ta[1] + 2, 300), (a, TVHT_ONITEMRIGHT));
        assert_eq!(t.hit_test(ta[0] - 4, ta[1] + 2, 300), (a, TVHT_ONITEMBUTTON));
    }

    #[test]
    fn select_collapse_reset_and_delete_fallback() {
        let mut t = TreeView::default();
        let a = t.insert(0, TVI_LAST, &w("A"));
        let a1 = t.insert(a, TVI_LAST, &w("A1"));
        let a1x = t.insert(a1, TVI_LAST, &w("A1x"));
        let b = t.insert(0, TVI_LAST, &w("B"));
        let c = t.insert(0, TVI_LAST, &w("C"));
        assert_eq!(t.collapsed_ancestors(a1x), vec![a, a1]);
        assert!(t.select(b));
        assert_eq!(t.node(b).unwrap().state & TVIS_SELECTED, TVIS_SELECTED);
        assert!(t.set_drop_hilite(c));
        assert_eq!(t.node(c).unwrap().state & TVIS_DROPHILITED, TVIS_DROPHILITED);

        let (gone, next) = t.delete_with_info(u64::from(b)).unwrap();
        assert_eq!(gone.len(), 1);
        assert_eq!(next, c);
        assert_eq!(t.caret, 0);

        let reset = t.collapse_reset(a);
        assert_eq!(reset.len(), 2);
        assert_eq!(t.count(), 2);
        assert_eq!(t.node(a).unwrap().state, 0);
    }
}
