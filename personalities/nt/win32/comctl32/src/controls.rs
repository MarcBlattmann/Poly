//! The common control window classes of comctl32 5.82 and version 6 progress additions
//! (`InitCommonControlsEx.yaml`, `msctls_statusbar32.yaml`, `ToolbarWindow32.yaml`,
//! `SysListView32.yaml`, `SysTreeView32.yaml`, `CreateStatusWindowW.yaml`,
//! `CreateToolbarEx.yaml`, `tooltips_class32.yaml`, `comctl32_v6.dll/msctls_progress32.yaml`):
//! `InitCommonControls*` registers them, one window procedure serves all and keeps each
//! window's model in `CTLS` (`poly_comctl`); control-specific decoding and painting live in
//! `controls_status`, `controls_toolbar`, `controls_list`, and `controls_tree`.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};
use poly_comctl::{
    ListView, Progress, StatusBar, Tab, Tabs, Toolbar, Tooltip, Trackbar, TreeView, UpDown, class, class::Size,
};
use poly_win32_gui::SpinLock;

use super::{controls_list, controls_status, controls_toolbar, controls_tree};

#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn RegisterClassExW(wc: *const u8) -> u16;
    fn DefWindowProcW(hwnd: usize, msg: u32, w: usize, l: isize) -> isize;
    fn GetClassNameW(hwnd: usize, buf: *mut u16, max: i32) -> i32;
    fn GetWindowLongW(hwnd: usize, index: i32) -> i32;
    fn SetWindowLongW(hwnd: usize, index: i32, value: i32) -> i32;
    fn GetParent(hwnd: usize) -> usize;
    fn GetDlgCtrlID(hwnd: usize) -> i32;
    fn GetFocus() -> usize;
    fn GetClientRect(hwnd: usize, rect: *mut i32) -> i32;
    fn GetWindowRect(hwnd: usize, rect: *mut i32) -> i32;
    fn MapWindowPoints(from: usize, to: usize, pts: *mut i32, count: u32) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
    fn GetSysColor(index: i32) -> u32;
    fn FillRect(hdc: usize, rect: *const i32, brush: usize) -> i32;
    fn BeginPaint(hwnd: usize, ps: *mut u8) -> usize;
    fn EndPaint(hwnd: usize, ps: *const u8) -> i32;
    fn SetWindowPos(hwnd: usize, after: usize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn ShowWindow(hwnd: usize, cmd: i32) -> i32;
    fn LoadCursorW(instance: usize, name: *const u16) -> usize;
    pub(super) fn CreateWindowExW(
        ex: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: usize,
        menu: usize,
        instance: usize,
        param: usize,
    ) -> usize;
    pub(super) fn SendMessageW(hwnd: usize, msg: u32, w: usize, l: isize) -> isize;
}

#[cfg_attr(target_arch = "x86", link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CreateSolidBrush(color: u32) -> usize;
    fn DeleteObject(obj: usize) -> i32;
}

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    pub(super) fn GetModuleHandleW(name: *const u16) -> usize;
    fn GetLocalTime(st: *mut u16);
}

const GWL_STYLE: i32 = -16;
const WM_CREATE: u32 = 0x0001;
const WM_SIZE: u32 = 0x0005;
pub(super) const WM_SETTEXT: u32 = 0x000C;
pub(super) const WM_GETTEXT: u32 = 0x000D;
pub(super) const WM_GETTEXTLENGTH: u32 = 0x000E;
const WM_PAINT: u32 = 0x000F;
const WM_NOTIFY: u32 = 0x004E;
const WM_NCCREATE: u32 = 0x0081;
const WM_NCDESTROY: u32 = 0x0082;
pub(super) const WM_COMMAND: u32 = 0x0111;
const WM_PRINT: u32 = 0x0317;
const WM_PRINTCLIENT: u32 = 0x0318;
const CCS_NORESIZE: u32 = 0x0004;
const CCS_NOPARENTALIGN: u32 = 0x0008;
const WS_CHILD: u32 = 0x4000_0000;

/// `NMHDR` (`commctrl.h`): matches both x64 (24 bytes) and x86 (12 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct NmHdr {
    pub hwnd_from: usize,
    pub id_from: usize,
    pub code: u32,
}

/// What a window of each class keeps.
pub(super) enum Model {
    Plain,
    Status(StatusBar),
    Progress(Progress),
    Track(Trackbar),
    UpDown(UpDown),
    Tabs(Tabs),
    List(ListView),
    Tree(TreeView),
    Toolbar(Toolbar),
    /// The header starts with no items; this counts them.
    Count(i32),
    /// The rebar's bands.
    Rebar(i32),
    /// The tooltip's tools and tracking.
    Tip(Tooltip),
}

pub(super) static CTLS: SpinLock<BTreeMap<usize, Model>> = SpinLock::new(BTreeMap::new());
static REGISTERED: AtomicBool = AtomicBool::new(false);

/// Registers the classes (once per process): called by `InitCommonControls` and `InitCommonControlsEx`.
pub fn register_all() {
    if REGISTERED.swap(true, Ordering::AcqRel) {
        return;
    }
    /// `WNDCLASSEXW` (`winuser.h`) in this process's layout: 80 bytes on x64, 48 on x86.
    #[repr(C)]
    #[derive(Default)]
    struct WndClassEx {
        size: u32,
        style: u32,
        wndproc: usize,
        cls_extra: i32,
        wnd_extra: i32,
        instance: usize,
        icon: usize,
        cursor: usize,
        brush: usize,
        menu_name: usize,
        class_name: usize,
        icon_sm: usize,
    }
    // SAFETY: plain calls with a WNDCLASSEXW of this process's size.
    unsafe {
        let module = GetModuleHandleW(core::ptr::null());
        let cursor = LoadCursorW(0, 32512usize as *const u16);
        for name in class::NAMES {
            let wide = wz(name);
            let wc = WndClassEx {
                size: core::mem::size_of::<WndClassEx>() as u32,
                // CS_GLOBALCLASS | CS_DBLCLKS
                style: 0x4008,
                wndproc: control_proc as *const () as usize,
                instance: module,
                cursor,
                class_name: wide.as_ptr() as usize,
                ..Default::default()
            };
            RegisterClassExW((&raw const wc).cast());
        }
    }
}

fn model_for(name: &str) -> Model {
    match name.to_ascii_lowercase().as_str() {
        "msctls_statusbar32" => Model::Status(StatusBar::default()),
        "msctls_progress32" => Model::Progress(Progress::default()),
        "msctls_trackbar32" => Model::Track(Trackbar::default()),
        "msctls_updown32" => Model::UpDown(UpDown::default()),
        "systabcontrol32" => Model::Tabs(Tabs::default()),
        "syslistview32" => Model::List(ListView::default()),
        "systreeview32" => Model::Tree(TreeView::default()),
        "toolbarwindow32" => Model::Toolbar(Toolbar::default()),
        "sysheader32" => Model::Count(0),
        "rebarwindow32" => Model::Rebar(0),
        "tooltips_class32" => Model::Tip(Tooltip::default()),
        _ => Model::Plain,
    }
}

fn class_name(hwnd: usize) -> String {
    let mut buf = [0u16; 64];
    // SAFETY: a buffer of 64 units.
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), 64) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// The bytes of a pointer in this process.
const P: usize = core::mem::size_of::<usize>();
/// `TCITEMW` offsets in this process's width (x64: 16, 24, 28, 32).
const TC_TEXT: usize = 12usize.next_multiple_of(P);
const TC_CCH: usize = TC_TEXT + P;
const TC_IMAGE: usize = TC_CCH + 4;
const TC_PARAM: usize = (TC_IMAGE + 4).next_multiple_of(P);

#[cfg(target_pointer_width = "64")]
const _: () = assert!(TC_TEXT == 16 && TC_CCH == 24 && TC_IMAGE == 28 && TC_PARAM == 32);
#[cfg(target_pointer_width = "32")]
const _: () = assert!(TC_TEXT == 12 && TC_CCH == 16 && TC_IMAGE == 20 && TC_PARAM == 24);

// --- Shared window/GDI/memory helpers for control submodules ---

pub(super) fn get_parent(hwnd: usize) -> usize {
    // SAFETY: plain user32 query.
    unsafe { GetParent(hwnd) }
}

pub(super) fn get_dlg_ctrl_id(hwnd: usize) -> i32 {
    // SAFETY: plain user32 query.
    unsafe { GetDlgCtrlID(hwnd) }
}

pub(super) fn get_focus() -> usize {
    // SAFETY: plain user32 query.
    unsafe { GetFocus() }
}

pub(super) fn get_style(hwnd: usize) -> u32 {
    // SAFETY: plain user32 query.
    unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 }
}

pub(super) fn set_style(hwnd: usize, style: u32) {
    // SAFETY: plain user32 style update.
    unsafe { SetWindowLongW(hwnd, GWL_STYLE, style as i32) };
}

pub(super) fn get_sys_color(index: i32) -> u32 {
    // SAFETY: plain user32 query.
    unsafe { GetSysColor(index) }
}

pub(super) fn get_client_rect(hwnd: usize) -> [i32; 4] {
    let mut r = [0i32; 4];
    // SAFETY: writable 16-byte RECT.
    unsafe { GetClientRect(hwnd, r.as_mut_ptr()) };
    r
}

pub(super) fn get_window_rect(hwnd: usize) -> [i32; 4] {
    let mut r = [0i32; 4];
    // SAFETY: writable 16-byte RECT.
    unsafe { GetWindowRect(hwnd, r.as_mut_ptr()) };
    r
}

pub(super) fn map_screen_to_parent(parent: usize, x: i32, y: i32) -> (i32, i32) {
    let mut pt = [x, y];
    // SAFETY: writable POINT (8 bytes).
    unsafe { MapWindowPoints(0, parent, pt.as_mut_ptr(), 1) };
    (pt[0], pt[1])
}

pub(super) fn set_window_pos(hwnd: usize, after: usize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) {
    // SAFETY: plain user32 window placement call.
    unsafe { SetWindowPos(hwnd, after, x, y, cx, cy, flags) };
}

pub(super) fn fill_rect(hdc: usize, rect: [i32; 4], color: u32) {
    if rect[2] <= rect[0] || rect[3] <= rect[1] {
        return;
    }
    // SAFETY: creates a temporary brush, fills the rectangle, and deletes the brush.
    unsafe {
        let brush = CreateSolidBrush(color);
        if brush != 0 {
            FillRect(hdc, rect.as_ptr(), brush);
            DeleteObject(brush);
        }
    }
}

pub(super) fn send_notify_hdr(hwnd: usize, code: u32) {
    let parent = get_parent(hwnd);
    if parent == 0 {
        return;
    }
    let id = get_dlg_ctrl_id(hwnd) as usize;
    let nm = NmHdr { hwnd_from: hwnd, id_from: id, code };
    // SAFETY: synchronous `WM_NOTIFY` with a stack `NmHdr`.
    unsafe { SendMessageW(parent, WM_NOTIFY, id, (&raw const nm) as isize) };
}

/// A handle-sized field as the 64-bit value Poly keeps (sign-extended: `TVI_ROOT` is
/// `(HTREEITEM)-0x10000` in both widths).
pub(super) unsafe fn rd_handle(p: usize, off: usize) -> u64 {
    // SAFETY: inside a structure of the caller's.
    unsafe { rd::<isize>(p, off) as i64 as u64 }
}

pub(super) unsafe fn rd<T: Copy>(p: usize, off: usize) -> T {
    // SAFETY: inside a structure of the caller's.
    unsafe { ((p + off) as *const T).read_unaligned() }
}

pub(super) unsafe fn wr<T: Copy>(p: usize, off: usize, v: T) {
    // SAFETY: inside a structure of the caller's.
    unsafe { ((p + off) as *mut T).write_unaligned(v) }
}

/// A NUL-terminated wide string.
pub(super) unsafe fn wide_at(p: usize) -> Vec<u16> {
    if p == 0 || p == usize::MAX {
        return Vec::new();
    }
    // SAFETY: a NUL-terminated string.
    unsafe { poly_win32_gui::wide(p as *const u16, -1) }
}

/// A NUL-terminated ANSI string widened (code page 1252).
pub(super) unsafe fn wide_of_ansi(p: usize) -> Vec<u16> {
    if p == 0 || p == usize::MAX {
        return Vec::new();
    }
    let mut b = Vec::new();
    // SAFETY: a NUL-terminated string.
    unsafe {
        let mut q = p as *const u8;
        while *q != 0 {
            b.push(*q);
            q = q.add(1);
        }
    }
    poly_kernelbase::text::from_ansi(&b)
}

/// Copies `text` into the caller's buffer of `cap` units (a NUL after it); the units copied.
pub(super) unsafe fn put(buf: usize, cap: usize, text: &[u16]) -> usize {
    if buf == 0 || cap == 0 {
        return 0;
    }
    let n = text.len().min(cap - 1);
    // SAFETY: the caller's buffer of `cap` units.
    unsafe {
        core::ptr::copy_nonoverlapping(text.as_ptr(), buf as *mut u16, n);
        *(buf as *mut u16).add(n) = 0;
    }
    n
}

pub(super) fn wz(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

pub(super) fn lo(v: isize) -> i32 {
    v as i16 as i32
}

pub(super) fn hi(v: isize) -> i32 {
    (v >> 16) as i16 as i32
}

fn today() -> Vec<u16> {
    let mut st = [0u16; 8];
    // SAFETY: a SYSTEMTIME of 16 bytes.
    unsafe { GetLocalTime(st.as_mut_ptr()) };
    alloc::format!("{}.{}.{}", st[3], st[1], st[0]).encode_utf16().collect()
}

fn paint_hwnd(hwnd: usize, hdc: usize) {
    controls_status::paint(hwnd, hdc);
    controls_toolbar::paint(hwnd, hdc);
    controls_list::paint(hwnd, hdc);
    controls_tree::paint(hwnd, hdc);
}

/// The window procedure of every common control class.
pub unsafe extern "system" fn control_proc(hwnd: usize, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        WM_NCCREATE => {
            let name = class_name(hwnd);
            let make = class::make(&name);
            let mut model = model_for(&name);
            if let Model::Progress(p) = &mut model {
                p.style = get_style(hwnd);
            }
            CTLS.with(|m| m.insert(hwnd, model));
            if let Some(mk) = make {
                let style = get_style(hwnd);
                let add = if name.eq_ignore_ascii_case("toolbarwindow32") && style & 0x3 != 0 {
                    mk.add_style & !0x3
                } else {
                    mk.add_style
                };
                let new = (style | add) & !mk.drop_style;
                if new != style {
                    set_style(hwnd, new);
                }
                if name.eq_ignore_ascii_case("tooltips_class32") {
                    const GWL_EXSTYLE: i32 = -20;
                    const WS_EX_TOOLWINDOW: u32 = 0x80;
                    // SAFETY: plain window ex-style update on the tooltip being made.
                    unsafe {
                        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                        SetWindowLongW(hwnd, GWL_EXSTYLE, (ex | WS_EX_TOOLWINDOW) as i32);
                    }
                }
            }
            // SAFETY: the default procedure keeps the text the window was made with.
            let r = unsafe { DefWindowProcW(hwnd, msg, w, l) };
            let text: Option<Vec<u16>> = match name.to_ascii_lowercase().as_str() {
                "sysdatetimepick32" | "sysmonthcal32" => Some(today()),
                _ => make.and_then(|m| m.text).map(|t| t.encode_utf16().collect()),
            };
            if let Some(mut t) = text {
                t.push(0);
                // SAFETY: a NUL-terminated string.
                unsafe { DefWindowProcW(hwnd, WM_SETTEXT, 0, t.as_ptr() as isize) };
            }
            r
        }
        WM_CREATE => {
            let name = class_name(hwnd);
            if let Some(mk) = class::make(&name) {
                size_on_create(hwnd, mk.size);
            }
            // SAFETY: CREATESTRUCTW holds lpszName at offset (4*P + 20) aligned to P.
            let text = unsafe { wide_at(rd::<usize>(l as usize, (4 * P + 20).next_multiple_of(P))) };
            CTLS.with(|m| {
                if let Some(Model::Status(s)) = m.get_mut(&hwnd) {
                    s.set_text(0, 0, &text);
                }
            });
            if name.eq_ignore_ascii_case("syslistview32") {
                controls_list::on_create(hwnd);
            }
            0
        }
        WM_SIZE => {
            if let Some(r) = controls_status::on_size(hwnd) {
                return r;
            }
            // SAFETY: default procedure for other control classes.
            unsafe { DefWindowProcW(hwnd, msg, w, l) }
        }
        WM_PAINT => {
            let mut ps = [0u8; 72];
            // SAFETY: standard BeginPaint / EndPaint pair on this window.
            let hdc = unsafe { BeginPaint(hwnd, ps.as_mut_ptr()) };
            if hdc != 0 {
                paint_hwnd(hwnd, hdc);
            }
            // SAFETY: matches BeginPaint above.
            unsafe { EndPaint(hwnd, ps.as_ptr()) };
            0
        }
        WM_PRINT | WM_PRINTCLIENT => {
            if w != 0 {
                paint_hwnd(hwnd, w);
            }
            0
        }
        WM_NCDESTROY => {
            CTLS.with(|m| m.remove(&hwnd));
            // SAFETY: the default procedure.
            unsafe { DefWindowProcW(hwnd, msg, w, l) }
        }
        _ => {
            if let Some(r) = tooltip(hwnd, msg, w, l) {
                return r;
            }
            if let Some(r) = controls_status::dispatch(hwnd, msg, w, l) {
                return r;
            }
            if let Some(r) = controls_toolbar::dispatch(hwnd, msg, w, l) {
                return r;
            }
            if let Some(r) = controls_list::dispatch(hwnd, msg, w, l) {
                return r;
            }
            if let Some(r) = controls_tree::dispatch(hwnd, msg, w, l) {
                return r;
            }
            if let Some(r) = CTLS.with(|m| m.get_mut(&hwnd).and_then(|model| handle(model, msg, w, l))) {
                return r;
            }
            // SAFETY: the default procedure.
            unsafe { DefWindowProcW(hwnd, msg, w, l) }
        }
    }
}

/// What the control does to its size at creation (toolbar and rebar across the top, status bar
/// along the bottom, ...).
fn size_on_create(hwnd: usize, size: Size) {
    let style = get_style(hwnd);
    let parent = get_parent(hwnd);
    let cr = if parent != 0 { get_client_rect(parent) } else { [0; 4] };
    let (pw, ph) = (cr[2] - cr[0], cr[3] - cr[1]);
    let wr = get_window_rect(hwnd);
    let (cw, ch) = (wr[2] - wr[0], wr[3] - wr[1]);
    let aligned = style & (CCS_NORESIZE | CCS_NOPARENTALIGN) == 0;
    match size {
        Size::TopBar(h) if aligned => set_window_pos(hwnd, 0, 0, 0, pw, h, 0x14),
        Size::BottomBar(h) if aligned => set_window_pos(hwnd, 0, 0, ph - h, pw, h, 0x14),
        Size::ScrollWidth => {
            // SAFETY: plain user32 metric query.
            let sw = unsafe { GetSystemMetrics(2) };
            set_window_pos(hwnd, 0, 0, 0, sw, ch, 0x16);
        }
        Size::Height(h) => set_window_pos(hwnd, 0, 0, 0, cw, h, 0x16),
        _ => {}
    }
}

/// The messages of the remaining compact models; `None` leaves a message to `DefWindowProcW`.
fn handle(model: &mut Model, msg: u32, w: usize, l: isize) -> Option<isize> {
    // SAFETY: caller pointers follow `commctrl.h`.
    unsafe {
        match model {
            Model::Progress(p) => progress(p, msg, w, l),
            Model::Track(t) => track(t, msg, w, l),
            Model::UpDown(u) => updown(u, msg, w, l),
            Model::Tabs(t) => tabs(t, msg, w, l),
            Model::Count(n) => count(n, msg, w),
            Model::Rebar(n) => rebar(n, msg, w),
            _ => None,
        }
    }
}

unsafe fn progress(p: &mut Progress, msg: u32, w: usize, l: isize) -> Option<isize> {
    const PBM_SETRANGE: u32 = 0x401;
    const PBM_SETPOS: u32 = 0x402;
    const PBM_DELTAPOS: u32 = 0x403;
    const PBM_SETSTEP: u32 = 0x404;
    const PBM_STEPIT: u32 = 0x405;
    const PBM_SETRANGE32: u32 = 0x406;
    const PBM_GETRANGE: u32 = 0x407;
    const PBM_GETPOS: u32 = 0x408;
    const PBM_SETBARCOLOR: u32 = 0x409;
    const PBM_SETMARQUEE: u32 = 0x40A;
    const PBM_GETSTEP: u32 = 0x40D;
    const PBM_GETBKCOLOR: u32 = 0x40E;
    const PBM_GETBARCOLOR: u32 = 0x40F;
    const PBM_SETSTATE: u32 = 0x410;
    const PBM_GETSTATE: u32 = 0x411;
    const PBM_SETBKCOLOR: u32 = 0x2001;
    Some(match msg {
        PBM_SETRANGE => p.set_range(l as u16 as i32, (l >> 16) as u16 as i32) as isize,
        PBM_SETRANGE32 => p.set_range(w as i32, l as i32) as isize,
        PBM_SETPOS => p.set_pos(w as i32) as isize,
        PBM_DELTAPOS => p.delta_pos(w as i32) as isize,
        PBM_SETSTEP => p.set_step(w as i32) as isize,
        PBM_GETSTEP => p.step as isize,
        PBM_STEPIT => p.step_it() as isize,
        PBM_GETPOS => p.pos as isize,
        PBM_SETSTATE => p.set_state(w as i32) as isize,
        PBM_GETSTATE => p.state as isize,
        PBM_SETBARCOLOR => p.set_bar_color(l as u32) as isize,
        PBM_GETBARCOLOR => p.bar_color as isize,
        PBM_SETBKCOLOR => p.set_bk_color(l as u32) as isize,
        PBM_GETBKCOLOR => p.bk_color as isize,
        PBM_SETMARQUEE => p.set_marquee(w != 0) as isize,
        PBM_GETRANGE => {
            if l != 0 {
                // SAFETY: a PBRANGE (two integers).
                unsafe {
                    wr(l as usize, 0, p.lo);
                    wr(l as usize, 4, p.hi);
                }
            }
            (if w != 0 { p.lo } else { p.hi }) as isize
        }
        _ => return None,
    })
}

unsafe fn track(t: &mut Trackbar, msg: u32, w: usize, l: isize) -> Option<isize> {
    const TBM_GETPOS: u32 = 0x400;
    const TBM_GETRANGEMIN: u32 = 0x401;
    const TBM_GETRANGEMAX: u32 = 0x402;
    const TBM_SETPOS: u32 = 0x405;
    const TBM_SETRANGE: u32 = 0x406;
    const TBM_SETRANGEMIN: u32 = 0x407;
    const TBM_SETRANGEMAX: u32 = 0x408;
    const TBM_SETPAGESIZE: u32 = 0x415;
    const TBM_GETPAGESIZE: u32 = 0x416;
    const TBM_SETLINESIZE: u32 = 0x417;
    const TBM_GETLINESIZE: u32 = 0x418;
    Some(match msg {
        TBM_GETPOS => t.pos as isize,
        TBM_GETRANGEMIN => t.lo as isize,
        TBM_GETRANGEMAX => t.hi as isize,
        TBM_SETPOS => {
            t.set_pos(l as i32);
            0
        }
        TBM_SETRANGE => {
            t.set_range(l as u16 as i32, (l >> 16) as u16 as i32);
            0
        }
        TBM_SETRANGEMIN => {
            t.set_range(l as i32, t.hi);
            0
        }
        TBM_SETRANGEMAX => {
            t.set_range(t.lo, l as i32);
            0
        }
        TBM_SETPAGESIZE => core::mem::replace(&mut t.page, l as i32) as isize,
        TBM_GETPAGESIZE => t.page as isize,
        TBM_SETLINESIZE => core::mem::replace(&mut t.line, l as i32) as isize,
        TBM_GETLINESIZE => t.line as isize,
        _ => {
            let _ = w;
            return None;
        }
    })
}

unsafe fn updown(u: &mut UpDown, msg: u32, w: usize, l: isize) -> Option<isize> {
    const UDM_SETRANGE: u32 = 0x465;
    const UDM_GETRANGE: u32 = 0x466;
    const UDM_SETPOS: u32 = 0x467;
    const UDM_GETPOS: u32 = 0x468;
    const UDM_SETBASE: u32 = 0x46D;
    const UDM_GETBASE: u32 = 0x46E;
    const UDM_SETRANGE32: u32 = 0x46F;
    const UDM_GETRANGE32: u32 = 0x470;
    const UDM_SETPOS32: u32 = 0x471;
    const UDM_GETPOS32: u32 = 0x472;
    Some(match msg {
        UDM_SETRANGE => {
            u.set_range(l as i16 as i32, (l >> 16) as i16 as i32);
            0
        }
        UDM_GETRANGE => ((u.lower as u32 & 0xFFFF) << 16 | (u.upper as u32 & 0xFFFF)) as isize,
        UDM_SETRANGE32 => {
            u.set_range(l as i32, w as i32);
            0
        }
        UDM_GETRANGE32 => {
            // SAFETY: two integers (when given).
            unsafe {
                if w != 0 {
                    wr(w, 0, u.lower);
                }
                if l != 0 {
                    wr(l as usize, 0, u.upper);
                }
            }
            0
        }
        UDM_SETPOS => (u.set_pos(lo(l)) as u32 & 0xFFFF) as isize,
        UDM_GETPOS => (u.pos as u32 & 0xFFFF) as isize,
        UDM_SETPOS32 => u.set_pos(l as i32) as isize,
        UDM_GETPOS32 => {
            if l != 0 {
                // SAFETY: a BOOL (when given): no error.
                unsafe { wr(l as usize, 0, 0i32) };
            }
            u.pos as isize
        }
        UDM_SETBASE => {
            if w == 10 || w == 16 {
                core::mem::replace(&mut u.base, w as i32) as isize
            } else {
                0
            }
        }
        UDM_GETBASE => u.base as isize,
        _ => return None,
    })
}

unsafe fn tabs(t: &mut Tabs, msg: u32, w: usize, l: isize) -> Option<isize> {
    const TCM_GETITEMCOUNT: u32 = 0x1304;
    const TCM_INSERTITEMA: u32 = 0x1307;
    const TCM_DELETEITEM: u32 = 0x1308;
    const TCM_DELETEALLITEMS: u32 = 0x1309;
    const TCM_GETCURSEL: u32 = 0x130B;
    const TCM_SETCURSEL: u32 = 0x130C;
    const TCM_GETITEMW: u32 = 0x133C;
    const TCM_SETITEMW: u32 = 0x133D;
    const TCM_INSERTITEMW: u32 = 0x133E;
    const TCIF_TEXT: u32 = 1;
    const TCIF_IMAGE: u32 = 2;
    const TCIF_PARAM: u32 = 8;
    Some(match msg {
        TCM_GETITEMCOUNT => t.items.len() as isize,
        TCM_INSERTITEMW | TCM_INSERTITEMA => {
            if l == 0 {
                return Some(-1);
            }
            // SAFETY: a TCITEM.
            let (mask, text, image, param) = unsafe {
                (
                    rd::<u32>(l as usize, 0),
                    rd::<usize>(l as usize, TC_TEXT),
                    rd::<i32>(l as usize, TC_IMAGE),
                    rd::<isize>(l as usize, TC_PARAM),
                )
            };
            let text = if mask & TCIF_TEXT != 0 {
                // SAFETY: a NUL-terminated string.
                if msg == TCM_INSERTITEMW { unsafe { wide_at(text) } } else { unsafe { wide_of_ansi(text) } }
            } else {
                Vec::new()
            };
            t.insert(
                w as i32,
                Tab {
                    text,
                    image: if mask & TCIF_IMAGE != 0 { image } else { -1 },
                    param: if mask & TCIF_PARAM != 0 { param } else { 0 },
                },
            ) as isize
        }
        TCM_DELETEITEM => isize::from(t.delete(w as i32)),
        TCM_DELETEALLITEMS => {
            t.delete_all();
            1
        }
        TCM_GETCURSEL => t.cur as isize,
        TCM_SETCURSEL => t.set_cur_sel(w as i32) as isize,
        TCM_GETITEMW | TCM_SETITEMW => {
            let Some(tab) = t.items.get_mut(w) else { return Some(0) };
            if l == 0 {
                return Some(0);
            }
            // SAFETY: a TCITEM.
            let mask = unsafe { rd::<u32>(l as usize, 0) };
            if msg == TCM_GETITEMW {
                if mask & TCIF_TEXT != 0 {
                    // SAFETY: caller's buffer.
                    unsafe {
                        put(rd::<usize>(l as usize, TC_TEXT), rd::<i32>(l as usize, TC_CCH).max(0) as usize, &tab.text)
                    };
                }
                if mask & TCIF_IMAGE != 0 {
                    // SAFETY: as above.
                    unsafe { wr(l as usize, TC_IMAGE, tab.image) };
                }
                if mask & TCIF_PARAM != 0 {
                    // SAFETY: as above.
                    unsafe { wr(l as usize, TC_PARAM, tab.param) };
                }
            } else {
                if mask & TCIF_TEXT != 0 {
                    // SAFETY: a NUL-terminated string.
                    tab.text = unsafe { wide_at(rd::<usize>(l as usize, TC_TEXT)) };
                }
                if mask & TCIF_IMAGE != 0 {
                    // SAFETY: as above.
                    tab.image = unsafe { rd::<i32>(l as usize, TC_IMAGE) };
                }
                if mask & TCIF_PARAM != 0 {
                    // SAFETY: as above.
                    tab.param = unsafe { rd::<isize>(l as usize, TC_PARAM) };
                }
            }
            1
        }
        _ => return None,
    })
}

fn count(n: &mut i32, msg: u32, w: usize) -> Option<isize> {
    const HDM_GETITEMCOUNT: u32 = 0x1200;
    const HDM_DELETEITEM: u32 = 0x1202;
    const HDM_INSERTITEMW: u32 = 0x120A;
    Some(match msg {
        HDM_GETITEMCOUNT => *n as isize,
        HDM_INSERTITEMW => {
            let at = w as i32;
            *n += 1;
            at.clamp(0, *n - 1) as isize
        }
        HDM_DELETEITEM => {
            if (w as i32) < *n {
                *n -= 1;
                1
            } else {
                0
            }
        }
        _ => return None,
    })
}

fn tooltip(hwnd: usize, msg: u32, w: usize, l: isize) -> Option<isize> {
    const TTM_TRACKACTIVATE: u32 = 0x411;
    const TTM_TRACKPOSITION: u32 = 0x412;
    const TTM_ADDTOOLA: u32 = 0x404;
    const TTM_DELTOOLA: u32 = 0x405;
    const TTM_GETTOOLCOUNT: u32 = 0x40D;
    const TTM_ADDTOOLW: u32 = 0x432;
    const TTM_DELTOOLW: u32 = 0x433;
    const HWND_TOPMOST: usize = usize::MAX;
    const SWP_NOSIZE: u32 = 0x1;
    const SWP_NOZORDER: u32 = 0x4;
    const SWP_NOACTIVATE: u32 = 0x10;
    const SWP_SHOWWINDOW: u32 = 0x40;
    const SW_HIDE: i32 = 0;
    if !matches!(
        msg,
        TTM_TRACKACTIVATE
            | TTM_TRACKPOSITION
            | TTM_ADDTOOLA
            | TTM_DELTOOLA
            | TTM_GETTOOLCOUNT
            | TTM_ADDTOOLW
            | TTM_DELTOOLW
    ) {
        return None;
    }
    let tool = |l: isize| -> (u32, u64, u64, usize) {
        if l == 0 {
            return (u32::MAX, 0, 0, 0);
        }
        // SAFETY: the caller's TTTOOLINFO.
        unsafe {
            let size = rd::<u32>(l as usize, 0);
            (size, rd_handle(l as usize, 8), rd_handle(l as usize, 8 + P), rd::<usize>(l as usize, 24 + 3 * P))
        }
    };
    enum Then {
        Reply(isize),
        Show(i32, i32, usize),
        Hide,
        Move(i32, i32),
    }
    let then = CTLS.with(|m| {
        let Some(Model::Tip(t)) = m.get_mut(&hwnd) else { return None };
        Some(match msg {
            TTM_ADDTOOLW | TTM_ADDTOOLA => {
                let (size, owner, id, _) = tool(l);
                Then::Reply(isize::from(t.add(size, P as u32, owner, id)))
            }
            TTM_DELTOOLW | TTM_DELTOOLA => {
                let (_, owner, id, _) = tool(l);
                t.delete(owner, id);
                Then::Reply(0)
            }
            TTM_GETTOOLCOUNT => Then::Reply(t.count() as isize),
            TTM_TRACKPOSITION => {
                t.track = (lo(l), hi(l));
                if t.active { Then::Move(lo(l), hi(l)) } else { Then::Reply(0) }
            }
            _ => {
                t.active = w != 0;
                if t.active {
                    let (_, _, _, text) = tool(l);
                    let chars = if text > 0xFFFF && text != usize::MAX && msg == TTM_TRACKACTIVATE {
                        // SAFETY: the tool's NUL-terminated text.
                        unsafe { wide_at(text).len() }
                    } else {
                        0
                    };
                    Then::Show(t.track.0, t.track.1, chars)
                } else {
                    Then::Hide
                }
            }
        })
    })?;
    // SAFETY: plain window calls on the tooltip window.
    unsafe {
        match then {
            Then::Reply(r) => return Some(r),
            Then::Show(x, y, chars) => {
                let (cx, cy) = Tooltip::window_size(chars);
                SetWindowPos(hwnd, HWND_TOPMOST, x, y, cx, cy, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            Then::Hide => {
                ShowWindow(hwnd, SW_HIDE);
            }
            Then::Move(x, y) => {
                SetWindowPos(hwnd, 0, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }
    Some(0)
}

fn rebar(n: &mut i32, msg: u32, w: usize) -> Option<isize> {
    const RB_DELETEBAND: u32 = 0x402;
    const RB_INSERTBANDW: u32 = 0x40A;
    const RB_GETBANDCOUNT: u32 = 0x40C;
    Some(match msg {
        RB_GETBANDCOUNT => *n as isize,
        RB_INSERTBANDW => {
            *n += 1;
            1
        }
        RB_DELETEBAND => {
            if (w as i32) < *n {
                *n -= 1;
                1
            } else {
                0
            }
        }
        _ => return None,
    })
}

/// `CreateStatusWindowW(style, text, parent, id)`: a status bar made with the style given.
/// Fails with NULL when `parent` is NULL or `WS_CHILD` is missing.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CreateStatusWindowW(style: u32, text: *const u16, parent: usize, id: usize) -> usize {
    if parent == 0 || style & WS_CHILD == 0 {
        return 0;
    }
    register_all();
    let class = wz("msctls_statusbar32");
    // SAFETY: plain calls with a NUL-terminated class name.
    unsafe {
        CreateWindowExW(0, class.as_ptr(), text, style, 0, 0, 0, 0, parent, id, GetModuleHandleW(core::ptr::null()), 0)
    }
}

/// `CreateToolbarEx(...)`: a toolbar with `iNumButtons` buttons from `lpButtons` (`TBBUTTON`s of
/// `uStructSize` bytes). Adds `CCS_TOP` only when no `CCS_` position is given; returns NULL for a
/// NULL parent.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn CreateToolbarEx(
    parent: usize,
    style: u32,
    id: usize,
    n_bitmaps: i32,
    bm_inst: usize,
    bm_id: usize,
    buttons: usize,
    n_buttons: i32,
    dx_button: i32,
    dy_button: i32,
    dx_bitmap: i32,
    dy_bitmap: i32,
    struct_size: u32,
) -> usize {
    if parent == 0 {
        return 0;
    }
    register_all();
    let class = wz("ToolbarWindow32");
    let final_style = Toolbar::create_style(style);
    // SAFETY: plain calls with a NUL-terminated class name.
    unsafe {
        let h = CreateWindowExW(
            0,
            class.as_ptr(),
            core::ptr::null(),
            final_style,
            0,
            0,
            0,
            0,
            parent,
            id,
            GetModuleHandleW(core::ptr::null()),
            0,
        );
        if h == 0 {
            return 0;
        }
        controls_toolbar::apply_create_sizes(h, dx_button, dy_button, dx_bitmap, dy_bitmap);
        SendMessageW(h, 0x41E, struct_size as usize, 0);
        if n_bitmaps > 0 {
            let ab: [usize; 2] = [bm_inst, bm_id];
            SendMessageW(h, 0x413, n_bitmaps as usize, ab.as_ptr() as isize);
        }
        if struct_size > 0 && n_buttons > 0 && buttons != 0 {
            SendMessageW(h, 0x414, n_buttons as usize, buttons as isize);
        }
        h
    }
}
