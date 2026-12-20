//! `msctls_statusbar32` message decoding, `WM_SIZE` placement, and classic sunken painting.

use alloc::vec::Vec;
use poly_comctl::{SB_BORDERS, StatusBar};

use super::controls::{
    CTLS, Model, WM_GETTEXT, WM_GETTEXTLENGTH, WM_SETTEXT, fill_rect, get_client_rect, get_parent, get_style,
    get_sys_color, get_window_rect, map_screen_to_parent, put, rd, send_notify_hdr, set_window_pos, wide_at,
    wide_of_ansi, wr,
};

const SB_SETTEXTA: u32 = 0x401;
const SB_GETTEXTA: u32 = 0x402;
const SB_GETTEXTLENGTHA: u32 = 0x403;
const SB_SETPARTS: u32 = 0x404;
const SB_GETPARTS: u32 = 0x406;
const SB_GETBORDERS: u32 = 0x407;
const SB_SETMINHEIGHT: u32 = 0x408;
const SB_SIMPLE: u32 = 0x409;
const SB_GETRECT: u32 = 0x40A;
const SB_SETTEXTW: u32 = 0x40B;
const SB_GETTEXTLENGTHW: u32 = 0x40C;
const SB_GETTEXTW: u32 = 0x40D;
const SB_ISSIMPLE: u32 = 0x40E;
const SB_SETICON: u32 = 0x40F;
const SB_GETICON: u32 = 0x414;
const SBN_SIMPLEMODECHANGE: u32 = (-880i32) as u32;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;
const COLOR_BTNFACE: i32 = 15;
const COLOR_BTNSHADOW: i32 = 16;
const COLOR_BTNHIGHLIGHT: i32 = 20;

/// Handles `msctls_statusbar32` messages outside `CTLS` lock when notifications/window moves run.
pub fn dispatch(hwnd: usize, msg: u32, w: usize, l: isize) -> Option<isize> {
    match msg {
        SB_SETPARTS | SB_GETPARTS | SB_SETTEXTA | SB_SETTEXTW | SB_GETTEXTLENGTHA | SB_GETTEXTLENGTHW | SB_GETTEXTA
        | SB_GETTEXTW | SB_GETBORDERS | SB_SETMINHEIGHT | SB_ISSIMPLE | SB_SETICON | SB_GETICON | WM_SETTEXT
        | WM_GETTEXT | WM_GETTEXTLENGTH => CTLS.with(|m| {
            let Some(Model::Status(s)) = m.get_mut(&hwnd) else { return None };
            // SAFETY: caller pointers follow `commctrl.h`.
            unsafe { handle_locked(hwnd, s, msg, w, l) }
        }),
        SB_GETRECT => {
            if l == 0 {
                return Some(0);
            }
            let cr = get_client_rect(hwnd);
            let rect = CTLS.with(|m| {
                let Some(Model::Status(s)) = m.get(&hwnd) else { return None };
                Some(s.part_rect(w, cr[2] - cr[0], cr[3] - cr[1]))
            })?;
            match rect {
                Some(r) => {
                    for (i, v) in r.iter().enumerate() {
                        // SAFETY: caller's writable RECT (16 bytes).
                        unsafe { wr(l as usize, 4 * i, *v) };
                    }
                    Some(1)
                }
                None => Some(0),
            }
        }
        SB_SIMPLE => {
            let changed = CTLS.with(|m| {
                let Some(Model::Status(s)) = m.get_mut(&hwnd) else { return None };
                Some(s.set_simple(w != 0))
            })?;
            if changed {
                send_notify_hdr(hwnd, SBN_SIMPLEMODECHANGE);
            }
            Some(0)
        }
        _ => None,
    }
}

/// Applies `WM_SIZE` placement for a status bar.
pub fn on_size(hwnd: usize) -> Option<isize> {
    let is_status = CTLS.with(|m| matches!(m.get(&hwnd), Some(Model::Status(_))));
    if !is_status {
        return None;
    }
    place_now(hwnd);
    Some(0)
}

/// Places a status bar according to its parent's client area and its `CCS_*` style bits.
pub fn place_now(hwnd: usize) {
    let parent = get_parent(hwnd);
    if parent == 0 {
        return;
    }
    let pcr = get_client_rect(parent);
    let wr = get_window_rect(hwnd);
    let (px, py) = map_screen_to_parent(parent, wr[0], wr[1]);
    let style = get_style(hwnd);
    let target = CTLS.with(|m| {
        let Some(Model::Status(s)) = m.get(&hwnd) else { return None };
        s.place(style, px, py, wr[2] - wr[0], pcr[2] - pcr[0], pcr[3] - pcr[1])
    });
    if let Some([x, y, cx, cy]) = target {
        set_window_pos(hwnd, 0, x, y, cx, cy, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Paints the status bar background and classic sunken part borders onto `hdc`.
pub fn paint(hwnd: usize, hdc: usize) {
    let cr = get_client_rect(hwnd);
    let (bw, bh) = (cr[2] - cr[0], cr[3] - cr[1]);
    let parts = CTLS.with(|m| {
        let Some(Model::Status(s)) = m.get(&hwnd) else { return None };
        let mut rects = Vec::with_capacity(s.edges.len());
        for i in 0..s.edges.len() {
            if let Some(r) = s.part_rect(i, bw, bh) {
                rects.push(r);
            }
        }
        Some(rects)
    });
    let Some(parts) = parts else { return };
    let face = get_sys_color(COLOR_BTNFACE);
    let shadow = get_sys_color(COLOR_BTNSHADOW);
    let hi = get_sys_color(COLOR_BTNHIGHLIGHT);
    fill_rect(hdc, [0, 0, bw, bh], face);
    for [left, top, right, bottom] in parts {
        if right <= left || bottom <= top {
            continue;
        }
        // Sunken border: shadow on top/left, highlight on bottom/right.
        fill_rect(hdc, [left, top, right, top + 1], shadow);
        fill_rect(hdc, [left, top, left + 1, bottom], shadow);
        fill_rect(hdc, [left, bottom - 1, right, bottom], hi);
        fill_rect(hdc, [right - 1, top, right, bottom], hi);
    }
}

unsafe fn handle_locked(hwnd: usize, s: &mut StatusBar, msg: u32, w: usize, l: isize) -> Option<isize> {
    let _ = hwnd;
    let text_len = |s: &StatusBar, part: usize| -> isize {
        s.text(part).map_or(0, |(t, ty)| (t.len() as u32 | ty << 16) as isize)
    };
    Some(match msg {
        SB_SETPARTS => {
            let n = w.min(256);
            let mut edges = Vec::with_capacity(n);
            for i in 0..n {
                // SAFETY: `w` i32 elements at `l`.
                edges.push(unsafe { rd::<i32>(l as usize, 4 * i) });
            }
            isize::from(l != 0 && s.set_parts(&edges))
        }
        SB_GETPARTS => {
            if l != 0 {
                for (i, e) in s.edges.iter().enumerate().take(w) {
                    // SAFETY: `w` i32 slots at `l`.
                    unsafe { wr(l as usize, 4 * i, *e) };
                }
            }
            s.edges.len() as isize
        }
        SB_GETBORDERS => {
            if l == 0 {
                return Some(0);
            }
            for (i, b) in SB_BORDERS.iter().enumerate() {
                // SAFETY: caller's 3-i32 array.
                unsafe { wr(l as usize, 4 * i, *b) };
            }
            1
        }
        SB_SETMINHEIGHT => {
            s.set_min_height(w as i32);
            0
        }
        SB_SETTEXTA | SB_SETTEXTW => {
            // SAFETY: NUL-terminated string.
            let t =
                if msg == SB_SETTEXTW { unsafe { wide_at(l as usize) } } else { unsafe { wide_of_ansi(l as usize) } };
            isize::from(s.set_text(w & 0xFF, (w as u32) & !0xFF, &t))
        }
        SB_GETTEXTLENGTHA | SB_GETTEXTLENGTHW => text_len(s, w & 0xFF),
        SB_GETTEXTA | SB_GETTEXTW => {
            let part = w & 0xFF;
            let Some((t, ty)) = s.text(part).cloned() else { return Some(0) };
            if l != 0 {
                if msg == SB_GETTEXTW {
                    // SAFETY: caller's buffer receives the text and NUL.
                    unsafe { put(l as usize, t.len() + 1, &t) };
                } else {
                    let a = poly_kernelbase::text::to_ansi(&t);
                    // SAFETY: caller's buffer receives the ANSI bytes and NUL.
                    unsafe {
                        core::ptr::copy_nonoverlapping(a.as_ptr(), l as *mut u8, a.len());
                        *(l as *mut u8).add(a.len()) = 0;
                    }
                }
            }
            (t.len() as u32 | ty << 16) as isize
        }
        SB_ISSIMPLE => isize::from(s.simple),
        SB_SETICON => {
            s.set_icon(w & 0xFF, l as usize as u64);
            1
        }
        SB_GETICON => s.icon(w & 0xFF) as usize as isize,
        WM_SETTEXT => {
            // SAFETY: NUL-terminated string.
            let t = unsafe { wide_at(l as usize) };
            s.set_text(0, 0, &t);
            return None;
        }
        WM_GETTEXT => {
            let t = s.text(0).map(|x| x.0.clone()).unwrap_or_default();
            // SAFETY: caller's buffer of `w` UTF-16 units.
            unsafe { put(l as usize, w, &t) as isize }
        }
        WM_GETTEXTLENGTH => s.text(0).map_or(0, |x| x.0.len() as isize),
        _ => return None,
    })
}
