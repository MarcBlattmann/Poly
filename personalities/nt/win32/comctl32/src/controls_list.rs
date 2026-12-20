//! `SysListView32` message decoding, child `SysHeader32`, `LVN_*` notifications, virtual lists,
//! keyboard navigation, and report-view painting.

use alloc::vec;
use alloc::vec::Vec;
use poly_comctl::{
    Column, ItemText, LVIF_IMAGE, LVIF_INDENT, LVIF_PARAM, LVIF_STATE, LVIF_TEXT, LVIS_SELECTED, LvChange,
};

use super::controls::{
    CTLS, CreateWindowExW, GetModuleHandleW, Model, NmHdr, SendMessageW, fill_rect, get_client_rect, get_dlg_ctrl_id,
    get_focus, get_parent, get_style, get_sys_color, put, rd, send_notify_hdr, wide_at, wr, wz,
};

const LVM_GETBKCOLOR: u32 = 0x1000;
const LVM_SETBKCOLOR: u32 = 0x1001;
const LVM_GETITEMCOUNT: u32 = 0x1004;
const LVM_DELETEITEM: u32 = 0x1008;
const LVM_DELETEALLITEMS: u32 = 0x1009;
const LVM_GETNEXTITEM: u32 = 0x100C;
const LVM_GETITEMRECT: u32 = 0x100E;
const LVM_HITTEST: u32 = 0x1012;
const LVM_DELETECOLUMN: u32 = 0x101C;
const LVM_GETCOLUMNWIDTH: u32 = 0x101D;
const LVM_SETCOLUMNWIDTH: u32 = 0x101E;
const LVM_GETHEADER: u32 = 0x101F;
const LVM_GETTEXTCOLOR: u32 = 0x1023;
const LVM_SETTEXTCOLOR: u32 = 0x1024;
const LVM_GETTEXTBKCOLOR: u32 = 0x1025;
const LVM_SETTEXTBKCOLOR: u32 = 0x1026;
const LVM_SETITEMSTATE: u32 = 0x102B;
const LVM_GETITEMSTATE: u32 = 0x102C;
const LVM_SETITEMCOUNT: u32 = 0x102F;
const LVM_GETSELECTEDCOUNT: u32 = 0x1032;
const LVM_SETEXTENDEDLISTVIEWSTYLE: u32 = 0x1036;
const LVM_GETEXTENDEDLISTVIEWSTYLE: u32 = 0x1037;
const LVM_GETSELECTIONMARK: u32 = 0x1042;
const LVM_SETSELECTIONMARK: u32 = 0x1043;
const LVM_GETITEMW: u32 = 0x104B;
const LVM_SETITEMW: u32 = 0x104C;
const LVM_INSERTITEMW: u32 = 0x104D;
const LVM_GETCOLUMNW: u32 = 0x105F;
const LVM_SETCOLUMNW: u32 = 0x1060;
const LVM_INSERTCOLUMNW: u32 = 0x1061;
const LVM_GETITEMTEXTW: u32 = 0x1073;
const LVM_SETITEMTEXTW: u32 = 0x1074;

const HDM_INSERTITEMW: u32 = 0x120A;
const HDM_DELETEITEM: u32 = 0x1202;

const LVCF_FMT: u32 = 0x01;
const LVCF_WIDTH: u32 = 0x02;
const LVCF_TEXT: u32 = 0x04;
const LVCF_SUBITEM: u32 = 0x08;

const LVS_SINGLESEL: u32 = 0x0004;
const LVS_SHOWSELALWAYS: u32 = 0x0008;
const LVS_OWNERDATA: u32 = 0x1000;
const LVS_EX_FULLROWSELECT: u32 = 0x0020;

const WM_NOTIFY: u32 = 0x004E;
const WM_KEYDOWN: u32 = 0x0100;

const NM_CUSTOMDRAW: u32 = (-12i32) as u32;
const LVN_ITEMCHANGING: u32 = (-100i32) as u32;
const LVN_ITEMCHANGED: u32 = (-101i32) as u32;
const LVN_INSERTITEM: u32 = (-102i32) as u32;
const LVN_DELETEITEM: u32 = (-103i32) as u32;
const LVN_DELETEALLITEMS: u32 = (-104i32) as u32;
const LVN_ODCACHEHINT: u32 = (-113i32) as u32;
const LVN_KEYDOWN: u32 = (-155i32) as u32;
const LVN_GETDISPINFOW: u32 = (-177i32) as u32;
const HDN_ITEMCHANGINGW: u32 = (-320i32) as u32;
const HDN_ITEMCHANGEDW: u32 = (-321i32) as u32;

const COLOR_WINDOW: i32 = 5;
const COLOR_HIGHLIGHT: i32 = 13;
const COLOR_BTNFACE: i32 = 15;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;

/// `LVITEMW` (`commctrl.h`).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RawLvItem {
    mask: u32,
    item: i32,
    sub_item: i32,
    state: u32,
    state_mask: u32,
    text: usize,
    text_max: i32,
    image: i32,
    param: isize,
    indent: i32,
}

/// `LVCOLUMNW` (`commctrl.h`).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RawLvColumn {
    mask: u32,
    fmt: i32,
    cx: i32,
    text: usize,
    text_max: i32,
    sub_item: i32,
    image: i32,
    order: i32,
}

/// `NMLISTVIEW` (`commctrl.h`).
#[repr(C)]
struct NmListView {
    hdr: NmHdr,
    item: i32,
    sub_item: i32,
    new_state: u32,
    old_state: u32,
    changed: u32,
    pt_x: i32,
    pt_y: i32,
    param: isize,
}

/// `NMLVDISPINFOW` (`commctrl.h`).
#[repr(C)]
struct NmLvDispInfo {
    hdr: NmHdr,
    item: RawLvItem,
}

/// `NMLVKEYDOWN` (`commctrl.h`).
#[repr(C)]
struct NmLvKeyDown {
    hdr: NmHdr,
    vkey: u16,
    flags: u32,
}

fn send_lvn(hwnd: usize, code: u32, item: i32, sub: i32, new_st: u32, old_st: u32, changed: u32) {
    let parent = get_parent(hwnd);
    if parent == 0 {
        return;
    }
    let nm = NmListView {
        hdr: NmHdr { hwnd_from: hwnd, id_from: get_dlg_ctrl_id(hwnd) as usize, code },
        item,
        sub_item: sub,
        new_state: new_st,
        old_state: old_st,
        changed,
        pt_x: 0,
        pt_y: 0,
        param: 0,
    };
    // SAFETY: synchronous `WM_NOTIFY` with a stack `NmListView`.
    unsafe { SendMessageW(parent, WM_NOTIFY, nm.hdr.id_from, (&raw const nm) as isize) };
}

fn send_changes(hwnd: usize, events: &[LvChange]) {
    for ev in events {
        let code = if ev.changing { LVN_ITEMCHANGING } else { LVN_ITEMCHANGED };
        send_lvn(hwnd, code, ev.item, 0, ev.new_state, ev.old_state, ev.changed);
    }
}

fn send_hdn(lv_hwnd: usize, hdr_hwnd: usize, code: u32) {
    let parent = get_parent(lv_hwnd);
    if parent == 0 {
        return;
    }
    let nm = NmHdr { hwnd_from: hdr_hwnd, id_from: 0, code };
    // SAFETY: synchronous `WM_NOTIFY` from the header (id 0) to the list view's parent.
    unsafe { SendMessageW(parent, WM_NOTIFY, 0, (&raw const nm) as isize) };
}

fn ask_dispinfo(hwnd: usize, item: i32, sub: i32, mask: u32, buf: &mut [u16]) -> (usize, i32) {
    let parent = get_parent(hwnd);
    if parent == 0 {
        return (0, -1);
    }
    let mut info = NmLvDispInfo {
        hdr: NmHdr { hwnd_from: hwnd, id_from: get_dlg_ctrl_id(hwnd) as usize, code: LVN_GETDISPINFOW },
        item: RawLvItem {
            mask,
            item,
            sub_item: sub,
            state: 0,
            state_mask: 0,
            text: if buf.is_empty() { 0 } else { buf.as_mut_ptr() as usize },
            text_max: buf.len() as i32,
            image: -1,
            param: 0,
            indent: 0,
        },
    };
    if !buf.is_empty() {
        buf[0] = 0;
    }
    // SAFETY: synchronous `WM_NOTIFY` with a mutable stack `NmLvDispInfo`.
    unsafe { SendMessageW(parent, WM_NOTIFY, info.hdr.id_from, (&raw mut info) as isize) };
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    (len, info.item.image)
}

/// Initializes a freshly created `SysListView32` window (style flags + child `SysHeader32`).
pub fn on_create(hwnd: usize) {
    let style = get_style(hwnd);
    let cr = get_client_rect(hwnd);
    let hclass = wz("SysHeader32");
    // SAFETY: creates the child `SysHeader32` window owned by this list view.
    let hdr = unsafe {
        CreateWindowExW(
            0,
            hclass.as_ptr(),
            core::ptr::null(),
            WS_CHILD | WS_VISIBLE,
            0,
            0,
            (cr[2] - cr[0]).max(0),
            19,
            hwnd,
            0,
            GetModuleHandleW(core::ptr::null()),
            0,
        )
    };
    CTLS.with(|m| {
        if let Some(Model::List(lv)) = m.get_mut(&hwnd) {
            lv.owner_data = style & LVS_OWNERDATA != 0;
            lv.single_sel = style & LVS_SINGLESEL != 0;
            lv.header = hdr as u64;
        }
    });
}

/// Dispatches `SysListView32` messages outside the `CTLS` lock when notifications are sent.
pub fn dispatch(hwnd: usize, msg: u32, w: usize, l: isize) -> Option<isize> {
    match msg {
        LVM_GETITEMCOUNT => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
            Some(lv.item_count() as isize)
        }),
        LVM_GETHEADER => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
            Some(lv.header as usize as isize)
        }),
        LVM_INSERTCOLUMNW => {
            if l == 0 {
                return Some(-1);
            }
            // SAFETY: caller's `LVCOLUMNW`.
            let c = unsafe { (l as *const RawLvColumn).read_unaligned() };
            let text = if c.mask & LVCF_TEXT != 0 {
                // SAFETY: NUL-terminated string.
                unsafe { wide_at(c.text) }
            } else {
                Vec::new()
            };
            let (idx, hdr) = CTLS.with(|m| {
                let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
                let col = Column {
                    text,
                    width: if c.mask & LVCF_WIDTH != 0 { c.cx } else { 0 },
                    fmt: if c.mask & LVCF_FMT != 0 { c.fmt } else { 0 },
                    sub_item: if c.mask & LVCF_SUBITEM != 0 { c.sub_item } else { w as i32 },
                };
                Some((lv.insert_column(w as i32, col), lv.header as usize))
            })?;
            if idx >= 0 && hdr != 0 {
                // SAFETY: notifies the child `SysHeader32` of the new column.
                unsafe { SendMessageW(hdr, HDM_INSERTITEMW, idx as usize, 0) };
                send_hdn(hwnd, hdr, HDN_ITEMCHANGINGW);
                send_hdn(hwnd, hdr, HDN_ITEMCHANGEDW);
            }
            Some(idx as isize)
        }
        LVM_DELETECOLUMN => {
            let (ok, hdr) = CTLS.with(|m| {
                let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
                Some((lv.delete_column(w as i32), lv.header as usize))
            })?;
            if ok && hdr != 0 {
                // SAFETY: removes the matching item from the child `SysHeader32`.
                unsafe { SendMessageW(hdr, HDM_DELETEITEM, w, 0) };
            }
            Some(isize::from(ok))
        }
        LVM_GETCOLUMNW => {
            if l == 0 {
                return Some(0);
            }
            // SAFETY: caller's `LVCOLUMNW`.
            let mut c = unsafe { (l as *const RawLvColumn).read_unaligned() };
            let col = CTLS.with(|m| {
                let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
                Some(lv.column(w as i32).cloned())
            })?;
            let Some(col) = col else { return Some(0) };
            if c.mask & LVCF_TEXT != 0 && c.text != 0 {
                // SAFETY: caller's buffer.
                unsafe { put(c.text, c.text_max.max(0) as usize, &col.text) };
            }
            if c.mask & LVCF_WIDTH != 0 {
                c.cx = col.width;
            }
            if c.mask & LVCF_FMT != 0 {
                c.fmt = col.fmt;
            }
            if c.mask & LVCF_SUBITEM != 0 {
                c.sub_item = col.sub_item;
            }
            // SAFETY: writes updated fields back to caller's `LVCOLUMNW`.
            unsafe { (l as *mut RawLvColumn).write_unaligned(c) };
            Some(1)
        }
        LVM_SETCOLUMNW => {
            if l == 0 {
                return Some(0);
            }
            // SAFETY: caller's `LVCOLUMNW`.
            let c = unsafe { (l as *const RawLvColumn).read_unaligned() };
            let text = if c.mask & LVCF_TEXT != 0 {
                // SAFETY: NUL-terminated string.
                Some(unsafe { wide_at(c.text) })
            } else {
                None
            };
            CTLS.with(|m| {
                let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
                let Some(col) = lv.columns.get_mut(w) else { return Some(0) };
                if let Some(t) = text {
                    col.text = t;
                }
                if c.mask & LVCF_WIDTH != 0 {
                    col.width = c.cx;
                }
                if c.mask & LVCF_FMT != 0 {
                    col.fmt = c.fmt | 0x4000;
                }
                if c.mask & LVCF_SUBITEM != 0 {
                    col.sub_item = c.sub_item;
                }
                Some(1)
            })
        }
        LVM_GETCOLUMNWIDTH => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
            Some(lv.column_width(w as i32) as isize)
        }),
        LVM_SETCOLUMNWIDTH => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
            Some(isize::from(lv.set_column_width(w as i32, l as i32)))
        }),
        LVM_INSERTITEMW => {
            if l == 0 {
                return Some(-1);
            }
            // SAFETY: caller's `LVITEMW`.
            let it = unsafe { (l as *const RawLvItem).read_unaligned() };
            let text = if it.mask & LVIF_TEXT != 0 {
                if it.text == usize::MAX {
                    None
                } else {
                    // SAFETY: NUL-terminated string.
                    Some(unsafe { wide_at(it.text) })
                }
            } else {
                Some(Vec::new())
            };
            let image = if it.mask & LVIF_IMAGE != 0 { it.image } else { 0 };
            let param = if it.mask & LVIF_PARAM != 0 { it.param } else { 0 };
            let (idx, owner_data) = CTLS.with(|m| {
                let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
                let idx = lv.insert_item(it.item, text.as_deref(), image, param);
                Some((idx, lv.owner_data))
            })?;
            if owner_data {
                send_lvn(hwnd, LVN_INSERTITEM, 0, 0, 0, 0, 0);
                return Some(0);
            }
            if idx >= 0 {
                send_lvn(hwnd, LVN_INSERTITEM, idx, 0, 0, 0, 0);
            }
            Some(idx as isize)
        }
        LVM_SETITEMTEXTW | LVM_SETITEMW => {
            if l == 0 {
                return Some(0);
            }
            // SAFETY: caller's `LVITEMW`.
            let it = unsafe { (l as *const RawLvItem).read_unaligned() };
            let item = if msg == LVM_SETITEMTEXTW { w as i32 } else { it.item };
            let text = if msg == LVM_SETITEMTEXTW || it.mask & LVIF_TEXT != 0 {
                if it.text == usize::MAX {
                    Some(None)
                } else {
                    // SAFETY: NUL-terminated string.
                    Some(Some(unsafe { wide_at(it.text) }))
                }
            } else {
                None
            };
            let (ok, notify_mask) = CTLS.with(|m| {
                let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
                if msg == LVM_SETITEMTEXTW {
                    let t = text.flatten();
                    return Some((lv.set_text(item, it.sub_item, t.as_deref()), 0));
                }
                if item < 0 {
                    return Some((false, 0));
                }
                let Some(row) = lv.items.get_mut(item as usize) else {
                    return Some((false, 0));
                };
                if let Some(t) = text {
                    if row.sub_items.len() <= it.sub_item.max(0) as usize {
                        row.sub_items.resize(it.sub_item.max(0) as usize + 1, None);
                    }
                    row.sub_items[it.sub_item.max(0) as usize] = t;
                }
                if it.mask & LVIF_PARAM != 0 {
                    row.param = it.param;
                }
                if it.mask & LVIF_IMAGE != 0 {
                    row.image = it.image;
                }
                if it.mask & LVIF_INDENT != 0 {
                    row.indent = it.indent;
                }
                Some((true, it.mask & (LVIF_TEXT | LVIF_PARAM)))
            })?;
            if ok && msg == LVM_SETITEMW && notify_mask != 0 {
                send_lvn(hwnd, LVN_ITEMCHANGING, item, 0, 0, 0, notify_mask);
                send_lvn(hwnd, LVN_ITEMCHANGED, item, 0, 0, 0, notify_mask);
            }
            Some(isize::from(ok))
        }
        LVM_GETITEMTEXTW | LVM_GETITEMW => {
            if l == 0 {
                return Some(0);
            }
            // SAFETY: caller's `LVITEMW`.
            let mut it = unsafe { (l as *const RawLvItem).read_unaligned() };
            let item = if msg == LVM_GETITEMTEXTW { w as i32 } else { it.item };
            let sub = it.sub_item;
            enum Fetch {
                Missing,
                Literal(Vec<u16>, i32, isize, u32, i32),
                Callback(i32, isize, u32, i32),
            }
            let fetch = CTLS.with(|m| {
                let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
                let Ok(idx) = usize::try_from(item) else { return Some(Fetch::Missing) };
                let st = lv.raw_state(idx);
                let (img, param, indent) = if lv.owner_data {
                    (0, 0, 0)
                } else {
                    lv.items.get(idx).map_or((0, 0, 0), |r| (r.image, r.param, r.indent))
                };
                Some(match lv.text(item, sub) {
                    ItemText::Missing => Fetch::Missing,
                    ItemText::Literal(t) => Fetch::Literal(t.to_vec(), img, param, st, indent),
                    ItemText::Callback => Fetch::Callback(img, param, st, indent),
                })
            })?;
            match fetch {
                Fetch::Missing => Some(0),
                Fetch::Literal(t, img, param, st, indent) => {
                    let cap = it.text_max.max(0) as usize;
                    let n = if msg == LVM_GETITEMTEXTW || it.mask & LVIF_TEXT != 0 {
                        // SAFETY: caller's text buffer.
                        unsafe { put(it.text, cap, &t) }
                    } else {
                        0
                    };
                    if msg == LVM_GETITEMW {
                        if it.mask & LVIF_PARAM != 0 {
                            it.param = param;
                        }
                        if it.mask & LVIF_IMAGE != 0 {
                            it.image = img;
                        }
                        if it.mask & LVIF_STATE != 0 {
                            it.state = st & it.state_mask;
                        }
                        if it.mask & LVIF_INDENT != 0 {
                            it.indent = indent;
                        }
                        // SAFETY: writes updated fields back to caller's `LVITEMW`.
                        unsafe { (l as *mut RawLvItem).write_unaligned(it) };
                        Some(1)
                    } else {
                        Some(n as isize)
                    }
                }
                Fetch::Callback(img, param, st, indent) => {
                    let cap = it.text_max.max(0) as usize;
                    let mut buf = vec![0u16; cap];
                    let cb_mask = if msg == LVM_GETITEMTEXTW { LVIF_TEXT } else { it.mask & (LVIF_TEXT | LVIF_IMAGE) };
                    let (len, cb_img) =
                        if cb_mask != 0 { ask_dispinfo(hwnd, item, sub, cb_mask, &mut buf) } else { (0, img) };
                    if it.text != 0 && cap > 0 && (msg == LVM_GETITEMTEXTW || it.mask & LVIF_TEXT != 0) {
                        // SAFETY: caller's text buffer.
                        unsafe { put(it.text, cap, &buf[..len]) };
                    }
                    if msg == LVM_GETITEMW {
                        if it.mask & LVIF_PARAM != 0 {
                            it.param = param;
                        }
                        if it.mask & LVIF_IMAGE != 0 {
                            it.image = cb_img;
                        }
                        if it.mask & LVIF_STATE != 0 {
                            it.state = st & it.state_mask;
                        }
                        if it.mask & LVIF_INDENT != 0 {
                            it.indent = indent;
                        }
                        // SAFETY: writes updated fields back to caller's `LVITEMW`.
                        unsafe { (l as *mut RawLvItem).write_unaligned(it) };
                        Some(1)
                    } else {
                        Some(len.min(cap.saturating_sub(1)) as isize)
                    }
                }
            }
        }
        LVM_SETITEMSTATE => {
            if l == 0 {
                return Some(0);
            }
            // SAFETY: caller's `LVITEMW`.
            let it = unsafe { (l as *const RawLvItem).read_unaligned() };
            let (ok, events, owner_data) = CTLS.with(|m| {
                let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
                let (ok, ev) = lv.set_item_state(w as i32, it.state, it.state_mask);
                Some((ok, ev, lv.owner_data))
            })?;
            send_changes(hwnd, &events);
            if owner_data && !events.is_empty() {
                ask_dispinfo(hwnd, w as i32, 0, LVIF_INDENT, &mut []);
            }
            Some(isize::from(ok))
        }
        LVM_GETITEMSTATE => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
            Some(lv.get_item_state(w as i32, l as u32) as isize)
        }),
        LVM_GETSELECTEDCOUNT => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
            Some(lv.selected_count() as isize)
        }),
        LVM_GETNEXTITEM => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
            Some(lv.get_next_item(w as i32, l as u32) as isize)
        }),
        LVM_GETSELECTIONMARK => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
            Some(lv.selection_mark as isize)
        }),
        LVM_SETSELECTIONMARK => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
            Some(core::mem::replace(&mut lv.selection_mark, l as i32) as isize)
        }),
        LVM_GETITEMRECT => {
            if l == 0 {
                return Some(0);
            }
            // SAFETY: `rect.left` carries the `LVIR_*` code.
            let code = unsafe { rd::<i32>(l as usize, 0) };
            let rect = CTLS.with(|m| {
                let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
                Some(lv.item_rect(w as i32, code))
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
        LVM_HITTEST => {
            if l == 0 {
                return Some(-1);
            }
            // SAFETY: caller's `LVHITTESTINFO` (`pt.x` at 0, `pt.y` at 4).
            let (x, y) = unsafe { (rd::<i32>(l as usize, 0), rd::<i32>(l as usize, 4)) };
            let (item, flags) = CTLS.with(|m| {
                let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
                Some(lv.hit_test(x, y))
            })?;
            // SAFETY: writes `flags` at 8, `item` at 12.
            unsafe {
                wr(l as usize, 8, flags);
                wr(l as usize, 12, item);
            }
            Some(item as isize)
        }
        LVM_DELETEITEM => {
            let (ok, owner_data) = CTLS.with(|m| {
                let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
                Some((lv.delete(w as i32), lv.owner_data))
            })?;
            if ok {
                if !owner_data {
                    send_lvn(hwnd, LVN_ITEMCHANGING, w as i32, 0, 0, 0, LVIF_STATE);
                }
                send_lvn(hwnd, LVN_DELETEITEM, w as i32, 0, 0, 0, 0);
            }
            Some(isize::from(ok))
        }
        LVM_DELETEALLITEMS => {
            let n = CTLS.with(|m| {
                let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
                Some(lv.delete_all())
            })?;
            send_lvn(hwnd, LVN_DELETEALLITEMS, 0, 0, 0, 0, 0);
            for i in (0..n).rev() {
                send_lvn(hwnd, LVN_DELETEITEM, i as i32, 0, 0, 0, 0);
            }
            Some(1)
        }
        LVM_SETITEMCOUNT => {
            let old = CTLS.with(|m| {
                let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
                if lv.owner_data { Some(lv.set_item_count(w)) } else { None }
            });
            if let Some(old_n) = old {
                let _ = old_n;
                return Some(1);
            }
            Some(1)
        }
        LVM_GETBKCOLOR => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
            Some(lv.bk_color.unwrap_or_else(|| get_sys_color(COLOR_WINDOW)) as isize)
        }),
        LVM_SETBKCOLOR => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
            lv.bk_color = Some(l as u32);
            Some(1)
        }),
        LVM_GETTEXTCOLOR => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
            Some(lv.text_color.unwrap_or(0) as isize)
        }),
        LVM_SETTEXTCOLOR => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
            lv.text_color = Some(l as u32);
            Some(1)
        }),
        LVM_GETTEXTBKCOLOR => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
            Some(lv.text_bk_color as isize)
        }),
        LVM_SETTEXTBKCOLOR => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
            lv.text_bk_color = l as u32;
            Some(1)
        }),
        LVM_GETEXTENDEDLISTVIEWSTYLE => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
            Some(lv.ext_style as isize)
        }),
        LVM_SETEXTENDEDLISTVIEWSTYLE => CTLS.with(|m| {
            let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return None };
            Some(lv.set_ext_style(w as u32, l as u32) as isize)
        }),
        WM_KEYDOWN => {
            let is_lv = CTLS.with(|m| matches!(m.get(&hwnd), Some(Model::List(_))));
            if !is_lv {
                return None;
            }
            let parent = get_parent(hwnd);
            if parent != 0 {
                let nm = NmLvKeyDown {
                    hdr: NmHdr { hwnd_from: hwnd, id_from: get_dlg_ctrl_id(hwnd) as usize, code: LVN_KEYDOWN },
                    vkey: w as u16,
                    flags: 0,
                };
                // SAFETY: synchronous `WM_NOTIFY` with a stack `NmLvKeyDown`.
                unsafe { SendMessageW(parent, WM_NOTIFY, nm.hdr.id_from, (&raw const nm) as isize) };
            }
            let events = CTLS.with(|m| {
                let Some(Model::List(lv)) = m.get_mut(&hwnd) else { return Vec::new() };
                lv.key_down(w as u32)
            });
            send_changes(hwnd, &events);
            Some(0)
        }
        _ => None,
    }
}

/// Paints report-view background, header band, selection highlights, and requests callbacks.
pub fn paint(hwnd: usize, hdc: usize) {
    let cr = get_client_rect(hwnd);
    let (cw, ch) = (cr[2] - cr[0], cr[3] - cr[1]);
    let focused = get_focus() == hwnd;
    let style = get_style(hwnd);
    let snap = CTLS.with(|m| {
        let Some(Model::List(lv)) = m.get(&hwnd) else { return None };
        let cols = lv.columns.len();
        let total_w = lv.total_column_width();
        let count = lv.item_count();
        let vis_rows = ((ch - lv.header_height).max(0) / lv.row_height + 1).max(0) as usize;
        let max_row = count.min(vis_rows);
        let mut rows = Vec::with_capacity(max_row);
        for i in 0..max_row {
            let st = lv.raw_state(i);
            let r_bounds = lv.item_rect(i as i32, 0).unwrap_or([0, 0, total_w, 0]);
            let r_label = lv.item_rect(i as i32, 2).unwrap_or(r_bounds);
            let mut need_cb = Vec::new();
            for s in 0..cols {
                if matches!(lv.text(i as i32, s as i32), ItemText::Callback) {
                    need_cb.push(s as i32);
                }
            }
            rows.push((i as i32, st, r_bounds, r_label, need_cb));
        }
        Some((
            lv.bk_color.unwrap_or_else(|| get_sys_color(COLOR_WINDOW)),
            lv.header_height,
            lv.ext_style,
            lv.owner_data,
            rows,
        ))
    });
    let Some((bk, hdr_h, ext_style, owner_data, rows)) = snap else { return };

    send_notify_hdr(hwnd, NM_CUSTOMDRAW);
    if owner_data && !rows.is_empty() {
        send_lvn(hwnd, LVN_ODCACHEHINT, 0, (rows.len() - 1) as i32, 0, 0, 0);
    }

    let mut cb_buf = [0u16; 260];
    fill_rect(hdc, [0, 0, cw, ch], bk);
    fill_rect(hdc, [0, 0, cw, hdr_h], get_sys_color(COLOR_BTNFACE));

    let sel_color = if focused {
        Some(get_sys_color(COLOR_HIGHLIGHT))
    } else if style & LVS_SHOWSELALWAYS != 0 {
        Some(get_sys_color(COLOR_BTNFACE))
    } else {
        None
    };

    for (idx, st, r_bounds, r_label, need_cb) in rows {
        for sub in need_cb {
            let mask = if sub == 0 {
                if owner_data { LVIF_TEXT | LVIF_IMAGE | LVIF_INDENT } else { LVIF_TEXT | LVIF_IMAGE }
            } else {
                LVIF_TEXT
            };
            ask_dispinfo(hwnd, idx, sub, mask, &mut cb_buf);
        }
        if st & LVIS_SELECTED != 0
            && let Some(c) = sel_color
        {
            let rect = if ext_style & LVS_EX_FULLROWSELECT != 0 { r_bounds } else { r_label };
            fill_rect(hdc, rect, c);
        }
    }
}
