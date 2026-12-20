//! `SysTreeView32` message decoding, `TVN_*` notifications (including refusal), keyboard
//! navigation, hit-testing, and classic painting.

use alloc::vec::Vec;
use poly_comctl::{
    TVE_COLLAPSE, TVE_COLLAPSERESET, TVE_EXPAND, TVGN_CARET, TVGN_DROPHILITE, TVGN_FIRSTVISIBLE, TVI_ROOT,
    TVIS_EXPANDED, TVIS_SELECTED, TreeItem, TreeNode,
};

use super::controls::{
    CTLS, Model, NmHdr, SendMessageW, fill_rect, get_client_rect, get_dlg_ctrl_id, get_focus, get_parent, get_style,
    get_sys_color, put, rd, rd_handle, send_notify_hdr, wide_at, wide_of_ansi, wr,
};

const TVM_INSERTITEMA: u32 = 0x1100;
const TVM_DELETEITEM: u32 = 0x1101;
const TVM_EXPAND: u32 = 0x1102;
const TVM_GETITEMRECT: u32 = 0x1104;
const TVM_GETCOUNT: u32 = 0x1105;
const TVM_GETINDENT: u32 = 0x1106;
const TVM_SETINDENT: u32 = 0x1107;
const TVM_GETNEXTITEM: u32 = 0x110A;
const TVM_SELECTITEM: u32 = 0x110B;
const TVM_HITTEST: u32 = 0x1111;
const TVM_ENSUREVISIBLE: u32 = 0x1114;
const TVM_SETITEMHEIGHT: u32 = 0x111B;
const TVM_GETITEMHEIGHT: u32 = 0x111C;
const TVM_SETBKCOLOR: u32 = 0x111D;
const TVM_SETTEXTCOLOR: u32 = 0x111E;
const TVM_GETBKCOLOR: u32 = 0x111F;
const TVM_GETTEXTCOLOR: u32 = 0x1120;
const TVM_INSERTITEMW: u32 = 0x1132;
const TVM_GETITEMW: u32 = 0x113E;
const TVM_SETITEMW: u32 = 0x113F;

const TVIF_TEXT: u32 = 0x01;
const TVIF_IMAGE: u32 = 0x02;
const TVIF_PARAM: u32 = 0x04;
const TVIF_STATE: u32 = 0x08;
const TVIF_HANDLE: u32 = 0x10;
const TVIF_SELECTEDIMAGE: u32 = 0x20;
const TVIF_CHILDREN: u32 = 0x40;

const TVS_SHOWSELALWAYS: u32 = 0x0020;
const TVC_UNKNOWN: u32 = 0;
const TVC_BYKEYBOARD: u32 = 2;

const WM_NOTIFY: u32 = 0x004E;
const WM_KEYDOWN: u32 = 0x0100;

const TVN_KEYDOWN: u32 = (-412i32) as u32;
const TVN_SELCHANGINGW: u32 = (-450i32) as u32;
const TVN_SELCHANGEDW: u32 = (-451i32) as u32;
const TVN_GETDISPINFOW: u32 = (-452i32) as u32;
const TVN_ITEMEXPANDINGW: u32 = (-454i32) as u32;
const TVN_ITEMEXPANDEDW: u32 = (-455i32) as u32;
const TVN_DELETEITEMW: u32 = (-458i32) as u32;

const COLOR_WINDOW: i32 = 5;
const COLOR_HIGHLIGHT: i32 = 13;
const COLOR_BTNFACE: i32 = 15;

const P: usize = core::mem::size_of::<usize>();

/// `TVITEMW` (`commctrl.h`).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RawTvItem {
    mask: u32,
    item: usize,
    state: u32,
    state_mask: u32,
    text: usize,
    text_max: i32,
    image: i32,
    sel_image: i32,
    children: i32,
    param: isize,
}

/// `NMTREEVIEWW` (`commctrl.h`).
#[repr(C)]
struct NmTreeView {
    hdr: NmHdr,
    action: u32,
    old: RawTvItem,
    new: RawTvItem,
    pt_x: i32,
    pt_y: i32,
}

/// `NMTVDISPINFOW` (`commctrl.h`).
#[repr(C)]
struct NmTvDispInfo {
    hdr: NmHdr,
    item: RawTvItem,
}

/// `NMTVKEYDOWN` (`commctrl.h`).
#[repr(C)]
struct NmTvKeyDown {
    hdr: NmHdr,
    vkey: u16,
    flags: u32,
}

fn send_tvn(hwnd: usize, code: u32, action: u32, old: RawTvItem, new: RawTvItem) -> isize {
    let parent = get_parent(hwnd);
    if parent == 0 {
        return 0;
    }
    let nm = NmTreeView {
        hdr: NmHdr { hwnd_from: hwnd, id_from: get_dlg_ctrl_id(hwnd) as usize, code },
        action,
        old,
        new,
        pt_x: 0,
        pt_y: 0,
    };
    // SAFETY: synchronous `WM_NOTIFY` with a stack `NmTreeView`.
    unsafe { SendMessageW(parent, WM_NOTIFY, nm.hdr.id_from, (&raw const nm) as isize) }
}

fn sel_raw(id: TreeItem, state: u32, param: isize) -> RawTvItem {
    RawTvItem { mask: TVIF_HANDLE | TVIF_STATE | TVIF_PARAM, item: id as usize, state, param, ..Default::default() }
}

fn expand_raw(id: TreeItem, state: u32, mask: u32, n: &TreeNode, children: i32) -> RawTvItem {
    RawTvItem {
        mask,
        item: id as usize,
        state,
        image: n.image,
        sel_image: n.sel_image,
        children,
        param: n.param,
        ..Default::default()
    }
}

fn ask_children(hwnd: usize, item: TreeItem, state: u32, param: isize) -> i32 {
    let parent = get_parent(hwnd);
    if parent == 0 {
        return 0;
    }
    let mut info = NmTvDispInfo {
        hdr: NmHdr { hwnd_from: hwnd, id_from: get_dlg_ctrl_id(hwnd) as usize, code: TVN_GETDISPINFOW },
        item: RawTvItem { mask: TVIF_CHILDREN, item: item as usize, state, param, ..Default::default() },
    };
    // SAFETY: synchronous `WM_NOTIFY` with a mutable stack `NmTvDispInfo`.
    unsafe { SendMessageW(parent, WM_NOTIFY, info.hdr.id_from, (&raw mut info) as isize) };
    info.item.children
}

/// Expands `item` with `TVN_ITEMEXPANDINGW` refusal support.
fn try_expand(hwnd: usize, raw_action: u32, item: TreeItem) -> bool {
    let info = CTLS.with(|m| {
        let Some(Model::Tree(tv)) = m.get_mut(&hwnd) else { return None };
        let node = tv.node(item)?.clone();
        let has_ch = tv.has_children(item);
        let reset = raw_action & TVE_COLLAPSERESET != 0;
        let act = tv.resolve_expand_action(raw_action, item)?;
        if reset && act == TVE_COLLAPSE {
            let gone = tv.collapse_reset(item);
            return Some((act, node, true, has_ch, gone));
        }
        Some((act, node, false, has_ch, Vec::new()))
    });
    let Some((act, node, was_reset, has_ch, gone)) = info else { return false };
    if was_reset {
        for (id, param) in gone {
            send_tvn(
                hwnd,
                TVN_DELETEITEMW,
                0,
                RawTvItem { mask: TVIF_HANDLE | TVIF_PARAM, item: id as usize, param, ..Default::default() },
                RawTvItem::default(),
            );
        }
        return true;
    }
    let is_exp = node.state & TVIS_EXPANDED != 0;
    if act == TVE_EXPAND && is_exp {
        return true;
    }
    if act == TVE_COLLAPSE && !is_exp {
        return false;
    }
    if !has_ch && node.children != Some(1) {
        if act == TVE_EXPAND && node.was_reset {
            send_tvn(
                hwnd,
                TVN_ITEMEXPANDINGW,
                TVE_EXPAND,
                RawTvItem::default(),
                expand_raw(item, node.state, 0x7E, &node, 0),
            );
        }
        return false;
    }
    if act == TVE_EXPAND {
        let refused = send_tvn(
            hwnd,
            TVN_ITEMEXPANDINGW,
            TVE_EXPAND,
            RawTvItem::default(),
            expand_raw(item, node.state, 0x3E, &node, 1),
        );
        if refused != 0 {
            return false;
        }
        let after_state = CTLS.with(|m| {
            let Some(Model::Tree(tv)) = m.get_mut(&hwnd) else { return node.state };
            tv.apply_expand(TVE_EXPAND, item);
            tv.node(item).map_or(node.state, |n| n.state)
        });
        send_tvn(
            hwnd,
            TVN_ITEMEXPANDEDW,
            TVE_EXPAND,
            RawTvItem::default(),
            expand_raw(item, after_state, 0x3E, &node, 1),
        );
        true
    } else {
        CTLS.with(|m| {
            if let Some(Model::Tree(tv)) = m.get_mut(&hwnd) {
                tv.apply_expand(TVE_COLLAPSE, item);
            }
        });
        true
    }
}

/// Selects `item` for `TVGN_CARET` with refusal check and ancestor auto-expansion.
fn try_select(hwnd: usize, item: TreeItem, action: u32) -> bool {
    let snap = CTLS.with(|m| {
        let Some(Model::Tree(tv)) = m.get(&hwnd) else { return None };
        if item != 0 && tv.node(item).is_none() {
            return Some(Err(()));
        }
        if item == tv.caret {
            return Some(Ok(None));
        }
        let old = tv.node(tv.caret).cloned();
        let new = tv.node(item).cloned();
        let anc = if item != 0 { tv.collapsed_ancestors(item) } else { Vec::new() };
        Some(Ok(Some((old, new, anc))))
    });
    let Some(res) = snap else { return false };
    let Ok(opt) = res else { return false };
    let Some((old, new, anc)) = opt else { return true };

    let old_raw = old.as_ref().map_or_else(RawTvItem::default, |n| sel_raw(n.id, n.state, n.param));
    let new_raw = new.as_ref().map_or_else(RawTvItem::default, |n| sel_raw(n.id, n.state, n.param));
    if send_tvn(hwnd, TVN_SELCHANGINGW, action, old_raw, new_raw) != 0 {
        return false;
    }
    for a in anc {
        try_expand(hwnd, TVE_EXPAND, a);
    }
    let (old_after, new_after) = CTLS.with(|m| {
        let Some(Model::Tree(tv)) = m.get_mut(&hwnd) else {
            return (old_raw, new_raw);
        };
        tv.select(item);
        let oa = old
            .as_ref()
            .and_then(|n| tv.node(n.id))
            .map_or_else(RawTvItem::default, |n| sel_raw(n.id, n.state, n.param));
        let na = new
            .as_ref()
            .and_then(|n| tv.node(n.id))
            .map_or_else(RawTvItem::default, |n| sel_raw(n.id, n.state, n.param));
        (oa, na)
    });
    send_tvn(hwnd, TVN_SELCHANGEDW, action, old_after, new_after);
    true
}

/// Dispatches `SysTreeView32` messages.
pub fn dispatch(hwnd: usize, msg: u32, w: usize, l: isize) -> Option<isize> {
    match msg {
        TVM_GETCOUNT => CTLS.with(|m| {
            let Some(Model::Tree(tv)) = m.get(&hwnd) else { return None };
            Some(tv.count() as isize)
        }),
        TVM_GETBKCOLOR => CTLS.with(|m| {
            let Some(Model::Tree(tv)) = m.get(&hwnd) else { return None };
            Some(tv.bk_color as isize)
        }),
        TVM_SETBKCOLOR => CTLS.with(|m| {
            let Some(Model::Tree(tv)) = m.get_mut(&hwnd) else { return None };
            Some(core::mem::replace(&mut tv.bk_color, l as u32) as isize)
        }),
        TVM_GETTEXTCOLOR => CTLS.with(|m| {
            let Some(Model::Tree(tv)) = m.get(&hwnd) else { return None };
            Some(tv.text_color as isize)
        }),
        TVM_SETTEXTCOLOR => CTLS.with(|m| {
            let Some(Model::Tree(tv)) = m.get_mut(&hwnd) else { return None };
            Some(core::mem::replace(&mut tv.text_color, l as u32) as isize)
        }),
        TVM_GETINDENT => CTLS.with(|m| {
            let Some(Model::Tree(tv)) = m.get(&hwnd) else { return None };
            Some(tv.indent as isize)
        }),
        TVM_SETINDENT => CTLS.with(|m| {
            let Some(Model::Tree(tv)) = m.get_mut(&hwnd) else { return None };
            tv.set_indent(w as i32);
            Some(0)
        }),
        TVM_GETITEMHEIGHT => CTLS.with(|m| {
            let Some(Model::Tree(tv)) = m.get(&hwnd) else { return None };
            Some(tv.item_height as isize)
        }),
        TVM_SETITEMHEIGHT => CTLS.with(|m| {
            let Some(Model::Tree(tv)) = m.get_mut(&hwnd) else { return None };
            Some(tv.set_item_height(w as i16 as i32) as isize)
        }),
        TVM_INSERTITEMW | TVM_INSERTITEMA => {
            if l == 0 {
                return Some(0);
            }
            // SAFETY: caller's `TVINSERTSTRUCT` (`hParent`, `hInsertAfter`, then `RawTvItem`).
            let (parent, after, item) = unsafe {
                (rd_handle(l as usize, 0), rd_handle(l as usize, P), ((l as usize) + 2 * P) as *const RawTvItem)
            };
            // SAFETY: `RawTvItem` inside `TVINSERTSTRUCT`.
            let it = unsafe { item.read_unaligned() };
            let parent = if parent == TVI_ROOT { 0 } else { parent as u32 };
            let txt = if it.mask & TVIF_TEXT != 0 {
                // SAFETY: NUL-terminated string.
                if msg == TVM_INSERTITEMW { unsafe { wide_at(it.text) } } else { unsafe { wide_of_ansi(it.text) } }
            } else {
                Vec::new()
            };
            let param = if it.mask & TVIF_PARAM != 0 { it.param } else { 0 };
            let image = if it.mask & TVIF_IMAGE != 0 { it.image } else { 0 };
            let sel_image = if it.mask & TVIF_SELECTEDIMAGE != 0 { it.sel_image } else { 0 };
            let children = if it.mask & TVIF_CHILDREN != 0 { Some(it.children) } else { None };
            CTLS.with(|m| {
                let Some(Model::Tree(tv)) = m.get_mut(&hwnd) else { return None };
                Some(tv.insert_full(parent, after, &txt, param, image, sel_image, children) as isize)
            })
        }
        TVM_GETNEXTITEM => CTLS.with(|m| {
            let Some(Model::Tree(tv)) = m.get(&hwnd) else { return None };
            Some(tv.next_item(w as u32, l as u32) as isize)
        }),
        TVM_GETITEMW => {
            if l == 0 {
                return Some(0);
            }
            // SAFETY: caller's `TVITEMW`.
            let mut it = unsafe { (l as *const RawTvItem).read_unaligned() };
            let id = it.item as u32;
            let (node, eff_ch) = CTLS.with(|m| {
                let Some(Model::Tree(tv)) = m.get(&hwnd) else { return None };
                Some((tv.node(id).cloned(), tv.effective_children(id)))
            })?;
            let Some(n) = node else { return Some(0) };
            if it.mask & TVIF_TEXT != 0 && it.text != 0 {
                // SAFETY: caller's buffer.
                unsafe { put(it.text, it.text_max.max(0) as usize, &n.text) };
            }
            if it.mask & TVIF_PARAM != 0 {
                it.param = n.param;
            }
            if it.mask & TVIF_IMAGE != 0 {
                it.image = n.image;
            }
            if it.mask & TVIF_SELECTEDIMAGE != 0 {
                it.sel_image = n.sel_image;
            }
            if it.mask & TVIF_STATE != 0 {
                it.state = n.state & it.state_mask;
            }
            if it.mask & TVIF_CHILDREN != 0 {
                it.children = match eff_ch {
                    Some(c) => c,
                    None => ask_children(hwnd, id, n.state, n.param),
                };
            }
            // SAFETY: writes updated fields back to caller's `TVITEMW`.
            unsafe { (l as *mut RawTvItem).write_unaligned(it) };
            Some(1)
        }
        TVM_SETITEMW => {
            if l == 0 {
                return Some(0);
            }
            // SAFETY: caller's `TVITEMW`.
            let it = unsafe { (l as *const RawTvItem).read_unaligned() };
            let text = if it.mask & TVIF_TEXT != 0 {
                // SAFETY: NUL-terminated string.
                Some(unsafe { wide_at(it.text) })
            } else {
                None
            };
            CTLS.with(|m| {
                let Some(Model::Tree(tv)) = m.get_mut(&hwnd) else { return None };
                let Some(n) = tv.node_mut(it.item as u32) else { return Some(0) };
                if let Some(t) = text {
                    n.text = t;
                }
                if it.mask & TVIF_PARAM != 0 {
                    n.param = it.param;
                }
                if it.mask & TVIF_IMAGE != 0 {
                    n.image = it.image;
                }
                if it.mask & TVIF_SELECTEDIMAGE != 0 {
                    n.sel_image = it.sel_image;
                }
                if it.mask & TVIF_CHILDREN != 0 {
                    n.children = Some(it.children);
                }
                if it.mask & TVIF_STATE != 0 {
                    n.state = (n.state & !it.state_mask) | (it.state & it.state_mask);
                }
                Some(1)
            })
        }
        TVM_EXPAND => Some(isize::from(try_expand(hwnd, w as u32, l as u32))),
        TVM_ENSUREVISIBLE => {
            let anc = CTLS.with(|m| {
                let Some(Model::Tree(tv)) = m.get(&hwnd) else { return None };
                Some(tv.collapsed_ancestors(l as u32))
            })?;
            for a in anc {
                try_expand(hwnd, TVE_EXPAND, a);
            }
            Some(0)
        }
        TVM_SELECTITEM => match w as u32 {
            TVGN_CARET => Some(isize::from(try_select(hwnd, l as u32, TVC_UNKNOWN))),
            TVGN_DROPHILITE => CTLS.with(|m| {
                let Some(Model::Tree(tv)) = m.get_mut(&hwnd) else { return None };
                Some(isize::from(tv.set_drop_hilite(l as u32)))
            }),
            TVGN_FIRSTVISIBLE => CTLS.with(|m| {
                let Some(Model::Tree(tv)) = m.get_mut(&hwnd) else { return None };
                if l == 0 || tv.node(l as u32).is_some() {
                    tv.first_visible = l as u32;
                    Some(1)
                } else {
                    Some(0)
                }
            }),
            _ => Some(1),
        },
        TVM_DELETEITEM => {
            let res = CTLS.with(|m| {
                let Some(Model::Tree(tv)) = m.get_mut(&hwnd) else { return None };
                Some(tv.delete_with_info(l as u64))
            })?;
            let Some((gone, next_caret)) = res else { return Some(0) };
            for (id, param) in gone {
                send_tvn(
                    hwnd,
                    TVN_DELETEITEMW,
                    0,
                    RawTvItem { mask: TVIF_HANDLE | TVIF_PARAM, item: id as usize, param, ..Default::default() },
                    RawTvItem::default(),
                );
            }
            if next_caret != 0 {
                try_select(hwnd, next_caret, TVC_UNKNOWN);
            }
            Some(1)
        }
        TVM_GETITEMRECT => {
            if l == 0 {
                return Some(0);
            }
            // SAFETY: caller puts the HTREEITEM in the first pointer-sized slot of the RECT.
            let id = unsafe { rd_handle(l as usize, 0) } as u32;
            let cr = get_client_rect(hwnd);
            let rect = CTLS.with(|m| {
                let Some(Model::Tree(tv)) = m.get(&hwnd) else { return None };
                Some(tv.item_rect(id, w != 0, cr[2] - cr[0]))
            })?;
            match rect {
                Some(r) => {
                    for (i, v) in r.iter().enumerate() {
                        // SAFETY: caller's writable RECT.
                        unsafe { wr(l as usize, 4 * i, *v) };
                    }
                    Some(1)
                }
                None => Some(0),
            }
        }
        TVM_HITTEST => {
            if l == 0 {
                return Some(0);
            }
            // SAFETY: caller's `TVHITTESTINFO` (`pt.x` at 0, `pt.y` at 4).
            let (x, y) = unsafe { (rd::<i32>(l as usize, 0), rd::<i32>(l as usize, 4)) };
            let cr = get_client_rect(hwnd);
            let (item, flags) = CTLS.with(|m| {
                let Some(Model::Tree(tv)) = m.get(&hwnd) else { return None };
                Some(tv.hit_test(x, y, cr[2] - cr[0]))
            })?;
            // SAFETY: writes `flags` at 8, `hItem` at 16 (x64) / 12 (x86).
            unsafe {
                wr(l as usize, 8, flags);
                wr(l as usize, 12usize.next_multiple_of(P), item as usize);
            }
            Some(item as isize)
        }
        WM_KEYDOWN => {
            let is_tv = CTLS.with(|m| matches!(m.get(&hwnd), Some(Model::Tree(_))));
            if !is_tv {
                return None;
            }
            let parent = get_parent(hwnd);
            if parent != 0 {
                let nm = NmTvKeyDown {
                    hdr: NmHdr { hwnd_from: hwnd, id_from: get_dlg_ctrl_id(hwnd) as usize, code: TVN_KEYDOWN },
                    vkey: w as u16,
                    flags: 0,
                };
                // SAFETY: synchronous `WM_NOTIFY` with a stack `NmTvKeyDown`.
                unsafe { SendMessageW(parent, WM_NOTIFY, nm.hdr.id_from, (&raw const nm) as isize) };
            }
            let action = CTLS.with(|m| {
                let Some(Model::Tree(tv)) = m.get(&hwnd) else { return None };
                let cur = tv.caret;
                let vis = tv.visible_items();
                match w as u32 {
                    // VK_DOWN
                    0x28 => vis
                        .iter()
                        .position(|&x| x == cur)
                        .and_then(|i| vis.get(i + 1).copied())
                        .or_else(|| if cur == 0 { vis.first().copied() } else { None })
                        .map(|t| (0u32, t)),
                    // VK_UP
                    0x26 => vis
                        .iter()
                        .position(|&x| x == cur)
                        .and_then(|i| i.checked_sub(1).map(|p| vis[p]))
                        .map(|t| (0u32, t)),
                    // VK_HOME
                    0x24 => vis.first().copied().map(|t| (0u32, t)),
                    // VK_END
                    0x23 => vis.last().copied().map(|t| (0u32, t)),
                    // VK_RIGHT
                    0x27 => {
                        let n = tv.node(cur)?;
                        if n.state & TVIS_EXPANDED != 0 {
                            let ch = tv.next_item(4, cur);
                            (ch != 0).then_some((0u32, ch))
                        } else {
                            Some((TVE_EXPAND, cur))
                        }
                    }
                    // VK_LEFT
                    0x25 => {
                        let n = tv.node(cur)?;
                        if n.state & TVIS_EXPANDED != 0 {
                            Some((TVE_COLLAPSE, cur))
                        } else if n.parent != 0 {
                            Some((0u32, n.parent))
                        } else {
                            None
                        }
                    }
                    // VK_ADD
                    0x6B => Some((TVE_EXPAND, cur)),
                    // VK_SUBTRACT
                    0x6D => Some((TVE_COLLAPSE, cur)),
                    _ => None,
                }
            });
            if let Some((exp, target)) = action {
                if exp != 0 {
                    try_expand(hwnd, exp, target);
                } else {
                    try_select(hwnd, target, TVC_BYKEYBOARD);
                }
            }
            Some(0)
        }
        _ => None,
    }
}

/// Paints tree view background and selected item label highlight.
pub fn paint(hwnd: usize, hdc: usize) {
    let _ = send_notify_hdr;
    let cr = get_client_rect(hwnd);
    let (cw, ch) = (cr[2] - cr[0], cr[3] - cr[1]);
    let focused = get_focus() == hwnd;
    let style = get_style(hwnd);
    let sel_rect = CTLS.with(|m| {
        let Some(Model::Tree(tv)) = m.get(&hwnd) else { return None };
        let vis = tv.visible_items();
        for id in vis {
            if tv.node(id).is_some_and(|n| n.state & TVIS_SELECTED != 0) {
                return Some(tv.item_rect(id, true, cw));
            }
        }
        Some(None)
    });
    let Some(sel_rect) = sel_rect else { return };
    fill_rect(hdc, [0, 0, cw, ch], get_sys_color(COLOR_WINDOW));
    let color = if focused {
        Some(get_sys_color(COLOR_HIGHLIGHT))
    } else if style & TVS_SHOWSELALWAYS != 0 {
        Some(get_sys_color(COLOR_BTNFACE))
    } else {
        None
    };
    if let (Some(r), Some(c)) = (sel_rect, color) {
        fill_rect(hdc, r, c);
    }
}
