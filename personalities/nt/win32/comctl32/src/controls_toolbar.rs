//! `ToolbarWindow32` message decoding, notifications, image list wiring, clicks, and painting.

use alloc::vec::Vec;
use poly_comctl::{TBSTATE_ENABLED, TBSTYLE_SEP, TbButton, Toolbar};

use super::controls::{
    CTLS, Model, NmHdr, SendMessageW, WM_COMMAND, fill_rect, get_client_rect, get_dlg_ctrl_id, get_parent, get_style,
    get_sys_color, hi, lo, put, rd, send_notify_hdr, set_style, wr,
};
use crate::imagelist::{ImageList_Add, ImageList_Create};

const TB_ENABLEBUTTON: u32 = 0x401;
const TB_CHECKBUTTON: u32 = 0x402;
const TB_PRESSBUTTON: u32 = 0x403;
const TB_HIDEBUTTON: u32 = 0x404;
const TB_INDETERMINATE: u32 = 0x405;
const TB_ISBUTTONENABLED: u32 = 0x409;
const TB_ISBUTTONCHECKED: u32 = 0x40A;
const TB_ISBUTTONPRESSED: u32 = 0x40B;
const TB_ISBUTTONHIDDEN: u32 = 0x40C;
const TB_ISBUTTONINDETERMINATE: u32 = 0x40D;
const TB_SETSTATE: u32 = 0x411;
const TB_GETSTATE: u32 = 0x412;
const TB_ADDBITMAP: u32 = 0x413;
const TB_ADDBUTTONSA: u32 = 0x414;
const TB_INSERTBUTTONA: u32 = 0x415;
const TB_DELETEBUTTON: u32 = 0x416;
const TB_GETBUTTON: u32 = 0x417;
const TB_BUTTONCOUNT: u32 = 0x418;
const TB_COMMANDTOINDEX: u32 = 0x419;
const TB_GETITEMRECT: u32 = 0x41D;
const TB_BUTTONSTRUCTSIZE: u32 = 0x41E;
const TB_SETBUTTONSIZE: u32 = 0x41F;
const TB_SETBITMAPSIZE: u32 = 0x420;
const TB_AUTOSIZE: u32 = 0x421;
const TB_GETROWS: u32 = 0x428;
const TB_GETBITMAPFLAGS: u32 = 0x429;
const TB_SETIMAGELIST: u32 = 0x430;
const TB_GETIMAGELIST: u32 = 0x431;
const TB_SETHOTIMAGELIST: u32 = 0x434;
const TB_GETHOTIMAGELIST: u32 = 0x435;
const TB_SETDISABLEDIMAGELIST: u32 = 0x436;
const TB_GETDISABLEDIMAGELIST: u32 = 0x437;
const TB_SETSTYLE: u32 = 0x438;
const TB_GETSTYLE: u32 = 0x439;
const TB_GETBUTTONSIZE: u32 = 0x43A;
const TB_INSERTBUTTONW: u32 = 0x443;
const TB_ADDBUTTONSW: u32 = 0x444;
const TB_HITTEST: u32 = 0x445;
const TB_GETBUTTONTEXTW: u32 = 0x44B;
const TB_ADDSTRINGW: u32 = 0x44D;
const TB_GETMAXSIZE: u32 = 0x453;
const TB_SETEXTENDEDSTYLE: u32 = 0x454;
const TB_GETEXTENDEDSTYLE: u32 = 0x455;
const TB_GETPADDING: u32 = 0x456;
const TB_SETPADDING: u32 = 0x457;

const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_NOTIFY: u32 = 0x004E;

const NM_CLICK: u32 = (-2i32) as u32;
const NM_RELEASEDCAPTURE: u32 = (-16i32) as u32;
const NM_LDOWN: u32 = (-20i32) as u32;
const TBN_BEGINDRAG: u32 = (-701i32) as u32;
const TBN_ENDDRAG: u32 = (-702i32) as u32;
const TBN_DELETINGBUTTON: u32 = (-715i32) as u32;

const COLOR_BTNFACE: i32 = 15;
const COLOR_BTNSHADOW: i32 = 16;
const COLOR_BTNHIGHLIGHT: i32 = 20;

const P: usize = core::mem::size_of::<usize>();

/// `TBBUTTON` (`commctrl.h`): 32 bytes on x64, 20 bytes on x86.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RawTbButton {
    bitmap: i32,
    command: i32,
    state: u8,
    style: u8,
    #[cfg(target_pointer_width = "64")]
    reserved: [u8; 6],
    #[cfg(target_pointer_width = "32")]
    reserved: [u8; 2],
    data: usize,
    string: isize,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(core::mem::size_of::<RawTbButton>() == 32);
#[cfg(target_pointer_width = "32")]
const _: () = assert!(core::mem::size_of::<RawTbButton>() == 20);

/// `NMTOOLBARW` (`commctrl.h`).
#[repr(C)]
struct NmToolbar {
    hdr: NmHdr,
    i_item: i32,
    tb_button: RawTbButton,
    cch_text: i32,
    psz_text: usize,
    rc_button: [i32; 4],
}

fn to_raw(b: &TbButton) -> RawTbButton {
    RawTbButton {
        bitmap: b.bitmap,
        command: b.command,
        state: b.state,
        style: b.style,
        reserved: Default::default(),
        data: b.data,
        string: b.string,
    }
}

/// Reads a `TBBUTTON` from `ptr`, tolerating a smaller `uStructSize` stride (oracle: `12` bytes).
unsafe fn read_btn(ptr: usize, stride: usize) -> TbButton {
    let sz = if stride == 0 { core::mem::size_of::<RawTbButton>() } else { stride };
    let mut raw = [0u8; 32];
    let n = sz.min(core::mem::size_of::<RawTbButton>());
    // SAFETY: caller's `TBBUTTON` buffer of `sz` bytes.
    unsafe { core::ptr::copy_nonoverlapping(ptr as *const u8, raw.as_mut_ptr(), n) };
    // SAFETY: `raw` is zero-initialized and aligned for reading unaligned `RawTbButton`.
    let b = unsafe { (raw.as_ptr() as *const RawTbButton).read_unaligned() };
    TbButton { bitmap: b.bitmap, command: b.command, state: b.state, style: b.style, data: b.data, string: b.string }
}

fn send_tbn(hwnd: usize, code: u32, cmd: i32, btn: Option<&TbButton>) {
    let parent = get_parent(hwnd);
    if parent == 0 {
        return;
    }
    let nm = NmToolbar {
        hdr: NmHdr { hwnd_from: hwnd, id_from: get_dlg_ctrl_id(hwnd) as usize, code },
        i_item: cmd,
        tb_button: btn.map_or_else(RawTbButton::default, to_raw),
        cch_text: 0,
        psz_text: 0,
        rc_button: [0; 4],
    };
    // SAFETY: synchronous `WM_NOTIFY` with a stack `NmToolbar`.
    unsafe { SendMessageW(parent, WM_NOTIFY, nm.hdr.id_from, (&raw const nm) as isize) };
}

/// Public helper for `CreateToolbarEx` to apply initial button/bitmap sizes.
pub fn apply_create_sizes(hwnd: usize, dx_btn: i32, dy_btn: i32, dx_bmp: i32, dy_bmp: i32) {
    CTLS.with(|m| {
        if let Some(Model::Toolbar(tb)) = m.get_mut(&hwnd) {
            tb.apply_create_sizes(dx_btn, dy_btn, dx_bmp, dy_bmp);
        }
    });
}

/// Dispatches `ToolbarWindow32` messages.
pub fn dispatch(hwnd: usize, msg: u32, w: usize, l: isize) -> Option<isize> {
    match msg {
        TB_DELETEBUTTON => {
            let deleted = CTLS.with(|m| {
                let Some(Model::Toolbar(tb)) = m.get_mut(&hwnd) else { return None };
                let btn = tb.button(w).cloned();
                let ok = tb.delete_button(w as i32);
                Some((ok, btn))
            })?;
            if let (true, Some(b)) = deleted {
                send_tbn(hwnd, TBN_DELETINGBUTTON, b.command, Some(&b));
                Some(1)
            } else {
                Some(0)
            }
        }
        TB_ADDBITMAP => {
            let (bmp_w, bmp_h, cur_il, start) = CTLS.with(|m| {
                let Some(Model::Toolbar(tb)) = m.get_mut(&hwnd) else { return None };
                let start = tb.add_bitmap_count(w as i32);
                Some((tb.bmp_w, tb.bmp_h, tb.image_list as usize, start))
            })?;
            let il = if cur_il != 0 {
                cur_il
            } else {
                let created = ImageList_Create(bmp_w, bmp_h, 0x21, 4, 4);
                CTLS.with(|m| {
                    if let Some(Model::Toolbar(tb)) = m.get_mut(&hwnd) {
                        tb.image_list = created as u64;
                    }
                });
                created
            };
            if l != 0 && il != 0 {
                // TBADDBITMAP: hInst at 0, nID at P.
                // SAFETY: caller's TBADDBITMAP.
                let (hinst, nid) = unsafe { (rd::<usize>(l as usize, 0), rd::<usize>(l as usize, P)) };
                if hinst == 0 && nid != 0 {
                    ImageList_Add(il, nid, 0);
                }
            }
            Some(start as isize)
        }
        TB_SETSTYLE => {
            let ok = CTLS.with(|m| {
                let Some(Model::Toolbar(tb)) = m.get_mut(&hwnd) else { return false };
                tb.style = l as u32;
                true
            });
            if !ok {
                return None;
            }
            let cur = get_style(hwnd);
            set_style(hwnd, (cur & !0xFFFF) | ((l as u32) & 0xFFFF));
            Some(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP => {
            let is_tb = CTLS.with(|m| matches!(m.get(&hwnd), Some(Model::Toolbar(_))));
            if !is_tb {
                return None;
            }
            let (x, y) = (lo(l), hi(l));
            if msg == WM_LBUTTONDOWN {
                let hit = CTLS.with(|m| {
                    let Some(Model::Toolbar(tb)) = m.get(&hwnd) else { return None };
                    let idx = tb.hit_test(x, y);
                    (idx >= 0).then(|| tb.buttons[idx as usize].clone())
                });
                if let Some(b) = hit {
                    send_tbn(hwnd, TBN_BEGINDRAG, b.command, Some(&b));
                }
                send_notify_hdr(hwnd, NM_LDOWN);
                Some(0)
            } else {
                let click = CTLS.with(|m| {
                    let Some(Model::Toolbar(tb)) = m.get_mut(&hwnd) else { return None };
                    Some(tb.click(x, y))
                })?;
                if let Some((_, cmd, _)) = click.hit {
                    send_notify_hdr(hwnd, NM_RELEASEDCAPTURE);
                    send_tbn(hwnd, TBN_ENDDRAG, cmd, None);
                    if click.send_command {
                        let parent = get_parent(hwnd);
                        if parent != 0 {
                            // SAFETY: synchronous `WM_COMMAND` to parent.
                            unsafe { SendMessageW(parent, WM_COMMAND, (cmd as u16) as usize, hwnd as isize) };
                        }
                    }
                }
                send_notify_hdr(hwnd, NM_CLICK);
                Some(0)
            }
        }
        TB_BUTTONSTRUCTSIZE
        | TB_BUTTONCOUNT
        | TB_ADDBUTTONSA
        | TB_ADDBUTTONSW
        | TB_INSERTBUTTONA
        | TB_INSERTBUTTONW
        | TB_GETBUTTON
        | TB_COMMANDTOINDEX
        | TB_GETITEMRECT
        | TB_SETBUTTONSIZE
        | TB_SETBITMAPSIZE
        | TB_AUTOSIZE
        | TB_GETROWS
        | TB_GETBITMAPFLAGS
        | TB_SETIMAGELIST
        | TB_GETIMAGELIST
        | TB_SETHOTIMAGELIST
        | TB_GETHOTIMAGELIST
        | TB_SETDISABLEDIMAGELIST
        | TB_GETDISABLEDIMAGELIST
        | TB_GETSTYLE
        | TB_GETMAXSIZE
        | TB_SETEXTENDEDSTYLE
        | TB_GETEXTENDEDSTYLE
        | TB_GETPADDING
        | TB_SETPADDING
        | TB_GETBUTTONSIZE
        | TB_HITTEST
        | TB_GETSTATE
        | TB_SETSTATE
        | TB_ENABLEBUTTON
        | TB_CHECKBUTTON
        | TB_PRESSBUTTON
        | TB_HIDEBUTTON
        | TB_INDETERMINATE
        | TB_ISBUTTONENABLED
        | TB_ISBUTTONCHECKED
        | TB_ISBUTTONPRESSED
        | TB_ISBUTTONHIDDEN
        | TB_ISBUTTONINDETERMINATE
        | TB_ADDSTRINGW
        | TB_GETBUTTONTEXTW => CTLS.with(|m| {
            let Some(Model::Toolbar(tb)) = m.get_mut(&hwnd) else { return None };
            // SAFETY: caller pointers follow `commctrl.h`.
            unsafe { handle_locked(hwnd, tb, msg, w, l) }
        }),
        _ => None,
    }
}

/// Paints the toolbar background and classic button frames onto `hdc`.
pub fn paint(hwnd: usize, hdc: usize) {
    let cr = get_client_rect(hwnd);
    let (cw, ch) = (cr[2] - cr[0], cr[3] - cr[1]);
    let items = CTLS.with(|m| {
        let Some(Model::Toolbar(tb)) = m.get(&hwnd) else { return None };
        let mut out = Vec::with_capacity(tb.buttons.len());
        for i in 0..tb.buttons.len() {
            if let Some(r) = tb.item_rect(i) {
                out.push((r, tb.buttons[i].style, tb.buttons[i].state));
            }
        }
        Some(out)
    });
    let Some(items) = items else { return };
    let face = get_sys_color(COLOR_BTNFACE);
    let shadow = get_sys_color(COLOR_BTNSHADOW);
    let hi = get_sys_color(COLOR_BTNHIGHLIGHT);
    fill_rect(hdc, [0, 0, cw, ch], face);
    for ([left, top, right, bottom], style, state) in items {
        if style & TBSTYLE_SEP != 0 {
            let mx = (left + right) / 2;
            fill_rect(hdc, [mx, top + 2, mx + 1, bottom - 2], shadow);
            fill_rect(hdc, [mx + 1, top + 2, mx + 2, bottom - 2], hi);
        } else {
            let pressed = state & 0x03 != 0;
            let (tl, br) = if pressed { (shadow, hi) } else { (hi, shadow) };
            fill_rect(hdc, [left, top, right, top + 1], tl);
            fill_rect(hdc, [left, top, left + 1, bottom], tl);
            fill_rect(hdc, [left, bottom - 1, right, bottom], br);
            fill_rect(hdc, [right - 1, top, right, bottom], br);
        }
    }
}

unsafe fn handle_locked(hwnd: usize, tb: &mut Toolbar, msg: u32, w: usize, l: isize) -> Option<isize> {
    let _ = hwnd;
    Some(match msg {
        TB_BUTTONSTRUCTSIZE => {
            tb.struct_size = w as u32;
            0
        }
        TB_BUTTONCOUNT => tb.buttons.len() as isize,
        TB_ADDBUTTONSA | TB_ADDBUTTONSW => {
            if l == 0 || w == 0 {
                return Some(1);
            }
            let stride =
                if tb.struct_size == 0 { core::mem::size_of::<RawTbButton>() } else { tb.struct_size as usize };
            let mut btns = Vec::with_capacity(w);
            for i in 0..w {
                // SAFETY: `w` buttons of `stride` bytes at `l`.
                btns.push(unsafe { read_btn(l as usize + i * stride, stride) });
            }
            tb.add_buttons(&btns);
            1
        }
        TB_INSERTBUTTONA | TB_INSERTBUTTONW => {
            if l == 0 {
                return Some(0);
            }
            let stride =
                if tb.struct_size == 0 { core::mem::size_of::<RawTbButton>() } else { tb.struct_size as usize };
            // SAFETY: one button of `stride` bytes at `l`.
            let btn = unsafe { read_btn(l as usize, stride) };
            isize::from(tb.insert_button(w as i32, btn))
        }
        TB_GETBUTTON => {
            if l == 0 {
                return Some(0);
            }
            let Some(b) = tb.button(w) else { return Some(0) };
            let raw = to_raw(b);
            // SAFETY: caller's writable `TBBUTTON`.
            unsafe { (l as *mut RawTbButton).write_unaligned(raw) };
            1
        }
        TB_COMMANDTOINDEX => tb.command_to_index(w as i32) as isize,
        TB_GETITEMRECT => {
            if l == 0 {
                return Some(0);
            }
            match tb.item_rect(w) {
                Some(r) => {
                    for (i, v) in r.iter().enumerate() {
                        // SAFETY: caller's writable RECT.
                        unsafe { wr(l as usize, 4 * i, *v) };
                    }
                    1
                }
                None => {
                    for i in 0..4 {
                        // SAFETY: caller's writable RECT zeroed on hidden/invalid.
                        unsafe { wr(l as usize, 4 * i, 0i32) };
                    }
                    0
                }
            }
        }
        TB_GETBUTTONSIZE => tb.button_size() as isize,
        TB_SETBUTTONSIZE => isize::from(tb.set_button_size(lo(l), hi(l))),
        TB_SETBITMAPSIZE => isize::from(tb.set_bitmap_size(lo(l), hi(l))),
        TB_GETMAXSIZE => {
            if l == 0 {
                return Some(0);
            }
            let (cx, cy) = tb.max_size();
            // SAFETY: caller's writable SIZE (2 i32s).
            unsafe {
                wr(l as usize, 0, cx);
                wr(l as usize, 4, cy);
            }
            1
        }
        TB_GETPADDING => tb.padding() as isize,
        TB_SETPADDING => tb.set_padding(lo(l), hi(l)) as isize,
        TB_AUTOSIZE => 0,
        TB_GETROWS => tb.rows as isize,
        TB_GETBITMAPFLAGS => 0,
        TB_SETIMAGELIST => core::mem::replace(&mut tb.image_list, l as usize as u64) as usize as isize,
        TB_GETIMAGELIST => tb.image_list as usize as isize,
        TB_SETHOTIMAGELIST => core::mem::replace(&mut tb.hot_image_list, l as usize as u64) as usize as isize,
        TB_GETHOTIMAGELIST => tb.hot_image_list as usize as isize,
        TB_SETDISABLEDIMAGELIST => core::mem::replace(&mut tb.disabled_image_list, l as usize as u64) as usize as isize,
        TB_GETDISABLEDIMAGELIST => tb.disabled_image_list as usize as isize,
        TB_GETSTYLE => (tb.style & 0xFFFF) as isize,
        TB_SETEXTENDEDSTYLE => core::mem::replace(&mut tb.ext_style, l as u32) as isize,
        TB_GETEXTENDEDSTYLE => tb.ext_style as isize,
        TB_HITTEST => {
            if l == 0 {
                return Some(-1);
            }
            // SAFETY: caller's POINT (2 i32s).
            let (x, y) = unsafe { (rd::<i32>(l as usize, 0), rd::<i32>(l as usize, 4)) };
            tb.hit_test(x, y) as isize
        }
        TB_GETSTATE => tb.get_state(w as i32) as isize,
        TB_SETSTATE => isize::from(tb.set_state(w as i32, (l as u32 & 0xFF) as u8)),
        TB_ENABLEBUTTON => isize::from(tb.set_flag(w as i32, TBSTATE_ENABLED, lo(l) != 0)),
        TB_CHECKBUTTON => isize::from(tb.set_flag(w as i32, 0x01, lo(l) != 0)),
        TB_PRESSBUTTON => isize::from(tb.set_flag(w as i32, 0x02, lo(l) != 0)),
        TB_HIDEBUTTON => isize::from(tb.set_flag(w as i32, 0x08, lo(l) != 0)),
        TB_INDETERMINATE => isize::from(tb.set_flag(w as i32, 0x10, lo(l) != 0)),
        TB_ISBUTTONENABLED => tb.is_flag(w as i32, TBSTATE_ENABLED) as isize,
        TB_ISBUTTONCHECKED => tb.is_flag(w as i32, 0x01) as isize,
        TB_ISBUTTONPRESSED => tb.is_flag(w as i32, 0x02) as isize,
        TB_ISBUTTONHIDDEN => tb.is_flag(w as i32, 0x08) as isize,
        TB_ISBUTTONINDETERMINATE => tb.is_flag(w as i32, 0x10) as isize,
        TB_ADDSTRINGW => {
            if w != 0 || l == 0 {
                return Some(-1);
            }
            // Double-NUL terminated list of UTF-16 strings.
            let mut list = Vec::new();
            let mut cur = Vec::new();
            let mut p = l as *const u16;
            loop {
                // SAFETY: caller's double-NUL-terminated string list.
                let ch = unsafe { *p };
                // SAFETY: advancing inside the string list.
                p = unsafe { p.add(1) };
                if ch == 0 {
                    if cur.is_empty() {
                        break;
                    }
                    list.push(core::mem::take(&mut cur));
                } else {
                    cur.push(ch);
                }
            }
            tb.add_strings(&list) as isize
        }
        TB_GETBUTTONTEXTW => {
            let Some(t) = tb.button_text(w as i32) else { return Some(-1) };
            if l != 0 {
                // SAFETY: caller's buffer receives the string and NUL.
                unsafe { put(l as usize, t.len() + 1, t) };
            }
            t.len() as isize
        }
        _ => return None,
    })
}
