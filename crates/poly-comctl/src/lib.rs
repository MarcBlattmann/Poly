//! The state of the common controls of comctl32 5.82 and version 6 progress additions
//! (`specs/windows/comctl32.dll/*.yaml`, `specs/windows/comctl32_v6.dll/msctls_progress32.yaml`;
//! Learn, "Common Controls"). No window handling is here: `comctl32.dll` decodes the messages
//! (their numbers and structures are from `commctrl.h`) and calls these models.

#![no_std]

extern crate alloc;

use alloc::vec::Vec;

pub mod listview;
pub mod status;
pub mod taskdialog;
pub mod toolbar;
pub mod treeview;

pub use listview::{
    CLR_NONE, Column, I_IMAGECALLBACK, ItemText, LVHT_NOWHERE, LVHT_ONITEMLABEL, LVIF_IMAGE, LVIF_INDENT, LVIF_PARAM,
    LVIF_STATE, LVIF_TEXT, LVIR_BOUNDS, LVIR_ICON, LVIR_LABEL, LVIR_SELECTBOUNDS, LVIS_FOCUSED, LVIS_SELECTED,
    LVNI_ABOVE, LVNI_ALL, LVNI_BELOW, LVNI_FOCUSED, LVNI_SELECTED, ListView, LvChange, LvItem,
};
pub use status::{BORDERS as SB_BORDERS, SB_SIMPLEID, StatusBar};
pub use toolbar::{
    TBSTATE_CHECKED, TBSTATE_ENABLED, TBSTATE_HIDDEN, TBSTATE_INDETERMINATE, TBSTATE_PRESSED, TBSTYLE_BUTTON,
    TBSTYLE_CHECK, TBSTYLE_CHECKGROUP, TBSTYLE_GROUP, TBSTYLE_SEP, TbButton, Toolbar, ToolbarClick,
};
pub use treeview::{
    CLR_DEFAULT_TREE, I_CHILDRENCALLBACK, TVE_COLLAPSE, TVE_COLLAPSERESET, TVE_EXPAND, TVE_TOGGLE, TVGN_CARET,
    TVGN_CHILD, TVGN_DROPHILITE, TVGN_FIRSTVISIBLE, TVGN_LASTVISIBLE, TVGN_NEXT, TVGN_NEXTVISIBLE, TVGN_PARENT,
    TVGN_PREVIOUS, TVGN_PREVIOUSVISIBLE, TVGN_ROOT, TVHT_ABOVE, TVHT_NOWHERE, TVHT_ONITEMBUTTON, TVHT_ONITEMLABEL,
    TVHT_ONITEMRIGHT, TVHT_TOLEFT, TVI_FIRST, TVI_LAST, TVI_ROOT, TVI_SORT, TVIS_DROPHILITED, TVIS_EXPANDED,
    TVIS_EXPANDEDONCE, TVIS_SELECTED, TreeItem, TreeNode, TreeView,
};

/// The class names of the controls the DLL registers, with what a window of each class starts as.
pub mod class {
    /// What creating a window of a class changes.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Make {
        /// Style bits added (`CCS_TOP` for the toolbar, `WS_CLIPSIBLINGS` for the tab control, ...).
        pub add_style: u32,
        /// Style bits removed.
        pub drop_style: u32,
        /// The window text the control keeps: `None`: what it was made with.
        pub text: Option<&'static str>,
        /// The size the control gives itself instead of the one asked for.
        pub size: Size,
    }

    /// How a control sizes itself at creation.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Size {
        /// As asked.
        Asked,
        /// The parent's client width and this height (toolbar, rebar), at the top.
        TopBar(i32),
        /// The parent's client width and this height at the bottom (status bar).
        BottomBar(i32),
        /// The width of a scroll bar button and the height asked (the up-down control).
        ScrollWidth,
        /// The width asked and this height (the combo box of `ComboBoxEx32`).
        Height(i32),
    }

    pub const CCS_TOP: u32 = 0x0001;
    pub const CCS_BOTTOM: u32 = 0x0003;
    pub const WS_POPUP: u32 = 0x8000_0000;
    pub const WS_BORDER: u32 = 0x0080_0000;
    pub const WS_CHILD: u32 = 0x4000_0000;
    pub const WS_CLIPSIBLINGS: u32 = 0x0400_0000;

    const fn plain() -> Make {
        Make { add_style: 0, drop_style: 0, text: None, size: Size::Asked }
    }

    /// The common control classes of version 5.82, by name.
    pub const NAMES: &[&str] = &[
        "SysListView32",
        "SysTreeView32",
        "ToolbarWindow32",
        "msctls_statusbar32",
        "SysTabControl32",
        "msctls_progress32",
        "msctls_trackbar32",
        "msctls_updown32",
        "ReBarWindow32",
        "SysHeader32",
        "tooltips_class32",
        "SysAnimate32",
        "msctls_hotkey32",
        "SysDateTimePick32",
        "SysMonthCal32",
        "ComboBoxEx32",
        "SysIPAddress32",
        "SysPager",
        "NativeFontCtl",
    ];

    /// What a window of class `name` (any case) is made as; `None`: not a common control class here.
    pub fn make(name: &str) -> Option<Make> {
        let n = NAMES.iter().find(|c| c.eq_ignore_ascii_case(name))?;
        Some(match *n {
            "ToolbarWindow32" => Make { add_style: CCS_TOP, text: Some(""), size: Size::TopBar(28), ..plain() },
            "ReBarWindow32" => Make { add_style: CCS_TOP, text: Some(""), size: Size::TopBar(0), ..plain() },
            "msctls_statusbar32" => Make { size: Size::BottomBar(22), ..plain() },
            "SysTabControl32" => Make { add_style: WS_CLIPSIBLINGS, ..plain() },
            "msctls_updown32" => Make { size: Size::ScrollWidth, ..plain() },
            "tooltips_class32" => {
                Make { add_style: WS_POPUP | WS_BORDER, drop_style: WS_CHILD, text: Some(""), ..plain() }
            }
            "msctls_hotkey32" => Make { text: Some(""), ..plain() },
            "ComboBoxEx32" => Make { text: Some(""), size: Size::Height(24), ..plain() },
            "SysIPAddress32" => Make { text: Some("0.0.0.0"), ..plain() },
            _ => plain(),
        })
    }
}

/// The tooltip control (`tooltips_class32`) as a program that draws a tracking tooltip uses it
/// (`tooltips_class32.yaml`): its tools, the tracking position and whether the tracking tooltip is
/// shown. The window (shown, hidden, placed at the position) is `comctl32.dll`'s.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tooltip {
    /// The tools: (window, id).
    pub tools: Vec<(u64, u64)>,
    /// `TTM_TRACKPOSITION`: the window's top-left corner, screen coordinates.
    pub track: (i32, i32),
    /// `TTM_TRACKACTIVATE` 1 and not 0 since.
    pub active: bool,
}

impl Tooltip {
    /// The largest `TTTOOLINFOW` that version 5.82 takes, in a process with pointers of `ptr`
    /// bytes: the structure up to `lParam` (`tool_size`: 72, the size with `lpReserved`, is
    /// refused; 64, 48, 40 and 0 are taken on x64).
    pub fn max_tool_size(ptr: u32) -> u32 {
        // cbSize, uFlags, hwnd, uId, rect, hinst, lpszText, lParam
        8 + 2 * ptr + 16 + 3 * ptr
    }

    /// `TTM_ADDTOOLW`: whether the tool was added (`size` is its `cbSize`); one tool per call,
    /// the same window and id twice too.
    pub fn add(&mut self, size: u32, ptr: u32, hwnd: u64, id: u64) -> bool {
        if size > Self::max_tool_size(ptr) {
            return false;
        }
        self.tools.push((hwnd, id));
        true
    }

    /// `TTM_DELTOOLW`: the tool of `hwnd` and `id` goes (the message returns 0 either way).
    pub fn delete(&mut self, hwnd: u64, id: u64) {
        if let Some(i) = self.tools.iter().position(|&t| t == (hwnd, id)) {
            self.tools.remove(i);
        }
    }

    /// `TTM_GETTOOLCOUNT`.
    pub fn count(&self) -> usize {
        self.tools.len()
    }

    /// The size of the tooltip window for `chars` characters of text: the system font's average
    /// width and height with the control's margins (an estimate: the control measures its text).
    pub fn window_size(chars: usize) -> (i32, i32) {
        let w = (chars.min(80) as i32) * 7 + 10;
        (w.max(20), 19)
    }
}

/// Progress bar states (`commctrl.h`).
pub const PBST_NORMAL: i32 = 1;
pub const PBST_ERROR: i32 = 2;
pub const PBST_PAUSED: i32 = 3;
/// `CLR_DEFAULT` (`commctrl.h`).
pub const CLR_DEFAULT: u32 = 0xFF00_0000;
/// `PBS_MARQUEE` (`commctrl.h`).
pub const PBS_MARQUEE: u32 = 0x08;

/// The progress bar (`msctls_progress32`), including version 6 state, colors, and marquee.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub lo: i32,
    pub hi: i32,
    pub pos: i32,
    pub step: i32,
    pub state: i32,
    pub bar_color: u32,
    pub bk_color: u32,
    pub marquee: bool,
    pub style: u32,
}

impl Default for Progress {
    fn default() -> Self {
        Progress {
            lo: 0,
            hi: 100,
            pos: 0,
            step: 10,
            state: PBST_NORMAL,
            bar_color: CLR_DEFAULT,
            bk_color: CLR_DEFAULT,
            marquee: false,
            style: 0,
        }
    }
}

impl Progress {
    /// `PBM_SETRANGE` / `PBM_SETRANGE32`: the old range (low in the low word, high in the high word).
    pub fn set_range(&mut self, lo: i32, hi: i32) -> u32 {
        let old = (self.lo as u32 & 0xFFFF) | (self.hi as u32) << 16;
        self.lo = lo;
        self.hi = hi;
        self.pos = self.pos.clamp(lo.min(hi), hi.max(lo));
        old
    }

    /// `PBM_SETPOS`: the old position; the new one stays inside the range.
    /// With `PBS_MARQUEE`, returns 0 and leaves `pos` unchanged.
    pub fn set_pos(&mut self, pos: i32) -> i32 {
        if self.style & PBS_MARQUEE != 0 {
            return 0;
        }
        let old = self.pos;
        self.pos = pos.clamp(self.lo.min(self.hi), self.hi.max(self.lo));
        old
    }

    /// `PBM_DELTAPOS`: the old position.
    pub fn delta_pos(&mut self, d: i32) -> i32 {
        self.set_pos(self.pos.saturating_add(d))
    }

    /// `PBM_SETSTEP`: the old step.
    pub fn set_step(&mut self, step: i32) -> i32 {
        core::mem::replace(&mut self.step, step)
    }

    /// `PBM_STEPIT`: the old position; past the top the bar starts again at the bottom.
    pub fn step_it(&mut self) -> i32 {
        let old = self.pos;
        let next = self.pos.saturating_add(self.step);
        self.pos = if next > self.hi { self.lo } else { next.max(self.lo) };
        old
    }

    /// `PBM_SETSTATE`: returns old state for `PBST_NORMAL`/`PBST_ERROR`/`PBST_PAUSED`, else 0.
    pub fn set_state(&mut self, state: i32) -> i32 {
        if !matches!(state, PBST_NORMAL | PBST_ERROR | PBST_PAUSED) {
            return 0;
        }
        core::mem::replace(&mut self.state, state)
    }

    /// `PBM_SETBARCOLOR`: returns previous color.
    pub fn set_bar_color(&mut self, color: u32) -> u32 {
        core::mem::replace(&mut self.bar_color, color)
    }

    /// `PBM_SETBKCOLOR`: returns previous color.
    pub fn set_bk_color(&mut self, color: u32) -> u32 {
        core::mem::replace(&mut self.bk_color, color)
    }

    /// `PBM_SETMARQUEE`: sets marquee mode, always returns 1.
    pub fn set_marquee(&mut self, on: bool) -> i32 {
        self.marquee = on;
        1
    }
}

/// The trackbar (`msctls_trackbar32`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trackbar {
    pub lo: i32,
    pub hi: i32,
    pub pos: i32,
    pub page: i32,
    pub line: i32,
}

impl Default for Trackbar {
    fn default() -> Self {
        Trackbar { lo: 0, hi: 100, pos: 0, page: 20, line: 1 }
    }
}

impl Trackbar {
    pub fn set_range(&mut self, lo: i32, hi: i32) {
        self.lo = lo;
        self.hi = hi;
        self.pos = self.pos.clamp(lo.min(hi), hi.max(lo));
    }

    pub fn set_pos(&mut self, pos: i32) {
        self.pos = pos.clamp(self.lo.min(self.hi), self.hi.max(self.lo));
    }
}

/// The up-down control (`msctls_updown32`): `upper` is the value the up arrow goes towards (it may be
/// below `lower`), 100 and 0 until a range is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpDown {
    pub upper: i32,
    pub lower: i32,
    pub pos: i32,
    pub base: i32,
}

impl Default for UpDown {
    fn default() -> Self {
        UpDown { upper: 100, lower: 0, pos: 0, base: 10 }
    }
}

impl UpDown {
    fn bounds(&self) -> (i32, i32) {
        (self.upper.min(self.lower), self.upper.max(self.lower))
    }

    /// `UDM_SETRANGE` / `UDM_SETRANGE32`.
    pub fn set_range(&mut self, upper: i32, lower: i32) {
        self.upper = upper;
        self.lower = lower;
        let (lo, hi) = self.bounds();
        self.pos = self.pos.clamp(lo, hi);
    }

    /// `UDM_SETPOS`: the old position.
    pub fn set_pos(&mut self, pos: i32) -> i32 {
        let (lo, hi) = self.bounds();
        core::mem::replace(&mut self.pos, pos.clamp(lo, hi))
    }
}

/// One tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tab {
    pub text: Vec<u16>,
    pub image: i32,
    pub param: isize,
}

/// The tab control (`SysTabControl32`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tabs {
    pub items: Vec<Tab>,
    pub cur: i32,
}

impl Default for Tabs {
    fn default() -> Self {
        Tabs { items: Vec::new(), cur: -1 }
    }
}

impl Tabs {
    /// `TCM_INSERTITEM`: the index; one past the end (or more) appends. The first tab is selected.
    pub fn insert(&mut self, index: i32, tab: Tab) -> i32 {
        if index < 0 {
            return -1;
        }
        let at = (index as usize).min(self.items.len());
        self.items.insert(at, tab);
        if self.items.len() == 1 {
            self.cur = 0;
        } else if self.cur >= at as i32 {
            self.cur += 1;
        }
        at as i32
    }

    /// `TCM_SETCURSEL`: the old selection (-1: none); an index that is no tab leaves it and gives -1.
    pub fn set_cur_sel(&mut self, index: i32) -> i32 {
        if index < -1 || index >= self.items.len() as i32 {
            return -1;
        }
        core::mem::replace(&mut self.cur, index)
    }

    /// `TCM_DELETEITEM`.
    pub fn delete(&mut self, index: i32) -> bool {
        if index < 0 || index as usize >= self.items.len() {
            return false;
        }
        self.items.remove(index as usize);
        if self.items.is_empty() {
            self.cur = -1;
        } else if self.cur > index {
            self.cur -= 1;
        } else if self.cur == index {
            self.cur = index.min(self.items.len() as i32 - 1);
        }
        true
    }

    /// `TCM_DELETEALLITEMS`.
    pub fn delete_all(&mut self) {
        self.items.clear();
        self.cur = -1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn classes_are_made_as_the_sheet_says() {
        assert_eq!(class::make("ToolbarWindow32").unwrap().add_style, 1);
        assert_eq!(class::make("tooltips_class32").unwrap().add_style, 0x8080_0000);
        assert_eq!(class::make("tooltips_class32").unwrap().drop_style, class::WS_CHILD);
        assert_eq!(class::make("SYSTABCONTROL32").unwrap().add_style, 0x0400_0000);
        assert_eq!(class::make("SysIPAddress32").unwrap().text, Some("0.0.0.0"));
        assert!(class::make("SysLink").is_none());
        assert!(class::make("Button").is_none());
    }

    #[test]
    fn tools_are_taken_up_to_the_5_82_size() {
        let mut t = Tooltip::default();
        assert!(!t.add(72, 8, 1, 1));
        assert_eq!(t.count(), 0);
        for (n, size) in [64u32, 48, 40, 0].into_iter().enumerate() {
            assert!(t.add(size, 8, 1, n as u64));
            assert_eq!(t.count(), n + 1);
        }
        t.delete(1, 64);
        assert_eq!(t.count(), 4, "no such tool");
        t.delete(1, 2);
        assert_eq!(t.count(), 3);
        assert_eq!(Tooltip::max_tool_size(4), 44);
        assert!(Tooltip::window_size(3).0 > 5 && Tooltip::window_size(3).1 > 5);
    }

    #[test]
    fn progress_v5_and_v6_rules() {
        let mut p = Progress::default();
        assert_eq!((p.lo, p.hi, p.step, p.state), (0, 100, 10, PBST_NORMAL));
        assert_eq!((p.bar_color, p.bk_color), (CLR_DEFAULT, CLR_DEFAULT));
        assert_eq!(p.set_pos(150), 0);
        assert_eq!(p.pos, 100);
        assert_eq!(p.set_range(0, 50), 100 << 16);
        assert_eq!(p.pos, 50);
        assert_eq!(p.delta_pos(-20), 50);
        assert_eq!(p.pos, 30);
        assert_eq!(p.set_step(5), 10);
        assert_eq!(p.step_it(), 30);
        assert_eq!(p.pos, 35);
        p.set_pos(48);
        p.step_it();
        assert_eq!(p.pos, 0, "past the top the bar starts again");

        // v6 state, colors, marquee.
        assert_eq!(p.set_state(PBST_ERROR), PBST_NORMAL);
        assert_eq!(p.state, PBST_ERROR);
        assert_eq!(p.set_state(0), 0);
        assert_eq!(p.set_state(4), 0);
        assert_eq!(p.state, PBST_ERROR);
        assert_eq!(p.set_state(PBST_PAUSED), PBST_ERROR);
        assert_eq!(p.set_bar_color(0x00FF00), CLR_DEFAULT);
        assert_eq!(p.set_bk_color(0x0000FF), CLR_DEFAULT);
        assert_eq!(p.set_bar_color(CLR_DEFAULT), 0x00FF00);
        assert_eq!(p.bk_color, 0x0000FF);
        assert_eq!(p.set_marquee(true), 1);

        let mut m = Progress { style: PBS_MARQUEE, ..Default::default() };
        assert_eq!(m.set_pos(50), 0);
        assert_eq!(m.pos, 0);
        assert_eq!(m.set_marquee(true), 1);
    }

    #[test]
    fn trackbar_and_updown_clamp() {
        let mut t = Trackbar::default();
        t.set_pos(500);
        assert_eq!(t.pos, 100);
        t.set_range(10, 20);
        assert_eq!(t.pos, 20);
        let mut u = UpDown::default();
        assert_eq!((u.upper, u.lower), (100, 0));
        u.set_range(10, 0);
        assert_eq!(u.set_pos(99), 0);
        assert_eq!(u.pos, 10);
        assert_eq!(u.set_pos(-5), 10);
        assert_eq!(u.pos, 0);
    }

    #[test]
    fn tabs_select_and_delete() {
        let mut t = Tabs::default();
        assert_eq!(t.cur, -1);
        assert_eq!(t.insert(0, Tab { text: w("a"), ..Tab::default() }), 0);
        assert_eq!(t.cur, 0);
        assert_eq!(t.insert(99, Tab { text: w("b"), ..Tab::default() }), 1);
        assert_eq!(t.insert(0, Tab { text: w("c"), ..Tab::default() }), 0);
        assert_eq!(t.cur, 1, "the selection follows its tab");
        assert_eq!(t.set_cur_sel(2), 1);
        assert_eq!(t.set_cur_sel(7), -1);
        assert_eq!(t.cur, 2);
        assert!(t.delete(0));
        assert_eq!(t.cur, 1);
        assert!(!t.delete(5));
        t.delete_all();
        assert_eq!((t.items.len(), t.cur), (0, -1));
    }
}
