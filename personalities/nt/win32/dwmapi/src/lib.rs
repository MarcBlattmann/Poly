//! Our `dwmapi.dll` (ADR 0172): the calls a browser window makes of the
//! desktop window manager. Composition is always on; the per-window
//! attributes live in window properties of the window (`user32`'s
//! `SetPropW`), so every thread of the process sees them
//! (`DwmSetWindowAttribute.yaml`, `DwmGetWindowAttribute.yaml`).

#![no_std]
#![allow(clippy::missing_safety_doc)]

use poly_win32_gui::set_last_error;
use poly_win32_rt as _;
use poly_win32k::guic;

#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn IsWindow(hwnd: usize) -> i32;
    fn GetDesktopWindow() -> usize;
    fn GetWindowLongW(hwnd: usize, index: i32) -> i32;
    fn GetLayeredWindowAttributes(hwnd: usize, key: *mut u32, alpha: *mut u8, flags: *mut u32) -> i32;
    fn GetWindowRect(hwnd: usize, rect: *mut i32) -> i32;
    fn SetPropW(hwnd: usize, key: *const u16, data: usize) -> i32;
    fn GetPropW(hwnd: usize, key: *const u16) -> usize;
    fn SendMessageW(hwnd: usize, msg: u32, w: usize, l: isize) -> isize;
}

#[cfg_attr(target_arch = "x86", link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CreateRectRgn(l: i32, t: i32, r: i32, b: i32) -> usize;
    fn DeleteObject(h: usize) -> i32;
}

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn Sleep(ms: u32);
    fn GetModuleHandleW(name: *const u16) -> usize;
    fn GetProcAddress(module: usize, name: *const u8) -> usize;
    fn QueryPerformanceCounter(v: *mut i64) -> i32;
    fn QueryPerformanceFrequency(v: *mut i64) -> i32;
}

const S_OK: i32 = 0;
const E_HANDLE: i32 = 0x8007_0006u32 as i32;
const E_INVALIDARG: i32 = 0x8007_0057u32 as i32;
const E_INSUFFICIENT: i32 = 0x8007_007Au32 as i32;
const DWM_E_NOT_PRESENTING: i32 = 0x8898_0090u32 as i32;

const WS_CHILD: u32 = 0x4000_0000;
const GWL_STYLE: i32 = -16;
const GWL_EXSTYLE: i32 = -20;

const WM_NCCALCSIZE: u32 = 0x83;
const WM_NCPAINT: u32 = 0x85;
const WM_WINDOWPOSCHANGED: u32 = 0x47;
const WM_DWMNCRENDERINGCHANGED: u32 = 0x31F;

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DwmIsCompositionEnabled(enabled: *mut i32) -> i32 {
    if enabled.is_null() {
        set_last_error(0);
        return E_INVALIDARG;
    }
    // SAFETY: the caller's BOOL.
    unsafe { *enabled = 1 };
    S_OK
}

#[unsafe(no_mangle)]
pub extern "system" fn DwmFlush() -> i32 {
    // The next composition pass of a 60 Hz screen.
    // SAFETY: no preconditions.
    unsafe { Sleep(8) };
    S_OK
}

/// `UNSIGNED_RATIO` (`dwmapi.h`).
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
struct UnsignedRatio {
    numerator: u32,
    denominator: u32,
}

/// `DWM_TIMING_INFO` (`dwmapi.h`, packed 1-byte alignment via `pshpack1.h`: 292 bytes).
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
struct DwmTimingInfo {
    cb_size: u32,
    rate_refresh: UnsignedRatio,
    qpc_refresh_period: u64,
    rate_compose: UnsignedRatio,
    qpc_vblank: u64,
    c_refresh: u64,
    c_dx_refresh: u32,
    qpc_compose: u64,
    c_frame: u64,
    c_dx_present: u32,
    c_refresh_frame: u64,
    c_frame_submitted: u64,
    c_dx_present_submitted: u32,
    c_frame_confirmed: u64,
    c_dx_present_confirmed: u32,
    c_refresh_confirmed: u64,
    c_dx_refresh_confirmed: u32,
    c_frames_late: u64,
    c_frames_outstanding: u32,
    c_frame_displayed: u64,
    qpc_frame_displayed: u64,
    c_refresh_frame_displayed: u64,
    c_frame_complete: u64,
    qpc_frame_complete: u64,
    c_frame_pending: u64,
    qpc_frame_pending: u64,
    c_frames_displayed: u64,
    c_frames_complete: u64,
    c_frames_pending: u64,
    c_frames_available: u64,
    c_frames_dropped: u64,
    c_frames_missed: u64,
    c_refresh_next_displayed: u64,
    c_refresh_next_presented: u64,
    c_refreshes_displayed: u64,
    c_refreshes_presented: u64,
    c_refresh_started: u64,
    c_pixels_received: u64,
    c_pixels_drawn: u64,
    c_buffers_empty: u64,
}

const _: () = assert!(core::mem::size_of::<DwmTimingInfo>() == 292);

/// Query `dcomp.dll` (only if already loaded in this process) for active composition targets and
/// committed frame count.
fn dcomp_presenting(hwnd: usize) -> Option<u64> {
    const DCOMP_DLL: [u16; 10] = [100, 99, 111, 109, 112, 46, 100, 108, 108, 0];
    // SAFETY: NUL-terminated static strings; `GetModuleHandleW` never loads a DLL.
    let module = unsafe { GetModuleHandleW(DCOMP_DLL.as_ptr()) };
    if module == 0 {
        return None;
    }
    // SAFETY: module is loaded; NUL-terminated export names.
    let (has_active_fn, commit_count_fn) = unsafe {
        (
            GetProcAddress(module, c"PolyDCompHasActiveTarget".as_ptr() as *const u8),
            GetProcAddress(module, c"PolyDCompGetCommitCount".as_ptr() as *const u8),
        )
    };
    if has_active_fn == 0 {
        return None;
    }
    type HasActive = unsafe extern "system" fn(usize) -> i32;
    // SAFETY: dcomp.dll's export of that signature.
    let active = unsafe { core::mem::transmute::<usize, HasActive>(has_active_fn)(hwnd) != 0 };
    if !active {
        return None;
    }
    let commits = if commit_count_fn != 0 {
        type CommitCount = unsafe extern "system" fn() -> u64;
        // SAFETY: dcomp.dll's export of that signature.
        unsafe { core::mem::transmute::<usize, CommitCount>(commit_count_fn)() }
    } else {
        0
    };
    Some(commits)
}

/// Returns `DWM_E_NOT_PRESENTING` (leaving `info` untouched) when this process has not committed a
/// DirectComposition target (`DwmGetCompositionTimingInfo.yaml`). When presenting through
/// DirectComposition/DXGI, validates `cbSize` and populates 60 Hz timing fields from QPC/QPF.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DwmGetCompositionTimingInfo(hwnd: usize, info: *mut u8) -> i32 {
    let Some(commits) = dcomp_presenting(hwnd) else {
        return DWM_E_NOT_PRESENTING;
    };
    if info.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's pointer begins with `cbSize: u32`.
    let cb_size = unsafe { core::ptr::read_unaligned(info as *const u32) };
    let expected = core::mem::size_of::<DwmTimingInfo>() as u32;
    if cb_size != expected {
        return E_INVALIDARG;
    }
    let (mut now, mut freq) = (0i64, 0i64);
    // SAFETY: local output variables.
    unsafe {
        QueryPerformanceCounter(&mut now);
        QueryPerformanceFrequency(&mut freq);
    }
    let freq = if freq > 0 { freq as u64 } else { 10_000_000 };
    let now = now.max(0) as u64;
    let period = (freq / 60).max(1);
    let refresh_count = now / period;
    let vblank = refresh_count.saturating_mul(period);
    let ratio = UnsignedRatio { numerator: 60, denominator: 1 };
    let ti = DwmTimingInfo {
        cb_size: expected,
        rate_refresh: ratio,
        qpc_refresh_period: period,
        rate_compose: ratio,
        qpc_vblank: vblank,
        c_refresh: refresh_count,
        c_dx_refresh: refresh_count as u32,
        qpc_compose: now,
        c_frame: commits,
        c_dx_present: commits as u32,
        c_refresh_frame: refresh_count,
        c_frame_submitted: commits,
        c_dx_present_submitted: commits as u32,
        c_frame_confirmed: commits,
        c_dx_present_confirmed: commits as u32,
        c_refresh_confirmed: refresh_count,
        c_dx_refresh_confirmed: refresh_count as u32,
        c_frame_displayed: commits,
        qpc_frame_displayed: vblank,
        c_refresh_frame_displayed: refresh_count,
        c_frame_complete: commits,
        qpc_frame_complete: vblank,
        c_frames_displayed: commits,
        c_frames_complete: commits,
        c_refresh_next_displayed: refresh_count.saturating_add(1),
        c_refresh_next_presented: refresh_count.saturating_add(1),
        c_refreshes_displayed: refresh_count,
        c_refreshes_presented: refresh_count,
        c_refresh_started: refresh_count,
        ..DwmTimingInfo::default()
    };
    // SAFETY: caller supplied a writable `cb_size == 292` byte `DWM_TIMING_INFO` buffer.
    unsafe { core::ptr::write_unaligned(info as *mut DwmTimingInfo, ti) };
    S_OK
}

fn style(hwnd: usize) -> u32 {
    // SAFETY: a user32 call on a window handle.
    unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 }
}

fn ex_style(hwnd: usize) -> u32 {
    // SAFETY: a user32 call on a window handle.
    unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 }
}

/// The attribute number the "UpdateLayeredWindow has been called" mark is kept under.
const LAYERED_UPDATED: u32 = 91;

/// A layered window that has no attributes yet: neither
/// `SetLayeredWindowAttributes` nor `UpdateLayeredWindow` has been called
/// (`DwmGetWindowAttribute.yaml` `layered`).
fn layered_unset(hwnd: usize) -> bool {
    if ex_style(hwnd) & guic::WS_EX_LAYERED == 0 {
        return false;
    }
    // SAFETY: no outputs asked for.
    let set = unsafe {
        GetLayeredWindowAttributes(hwnd, core::ptr::null_mut(), core::ptr::null_mut(), core::ptr::null_mut())
    };
    set == 0 && stored(hwnd, LAYERED_UPDATED).is_none()
}

/// The style and extended style the window manager judges the window by.
fn frame_styles(hwnd: usize) -> (u32, u32) {
    guic::dwm_style_of(style(hwnd), ex_style(hwnd), layered_unset(hwnd))
}

fn is_window(hwnd: usize) -> bool {
    // SAFETY: a user32 call on a window handle.
    hwnd != 0 && unsafe { IsWindow(hwnd) } != 0
}

fn is_desktop(hwnd: usize) -> bool {
    // SAFETY: a user32 call without preconditions.
    hwnd == unsafe { GetDesktopWindow() }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DwmExtendFrameIntoClientArea(hwnd: usize, _margins: *const i32) -> i32 {
    if !is_window(hwnd) {
        set_last_error(1400);
        return E_INVALIDARG;
    }
    if is_desktop(hwnd) || style(hwnd) & WS_CHILD != 0 {
        return E_INVALIDARG;
    }
    S_OK
}

// ----- window attributes, kept as properties of the window

fn key(attr: u32) -> [u16; 12] {
    // "PolyDwm" and two decimal digits.
    let mut k = [0u16; 12];
    for (i, c) in "PolyDwm".encode_utf16().enumerate() {
        k[i] = c;
    }
    k[7] = 0x30 + (attr / 10 % 10) as u16;
    k[8] = 0x30 + (attr % 10) as u16;
    k
}

/// The stored value of an attribute of the window, if any was set.
fn stored(hwnd: usize, attr: u32) -> Option<u32> {
    // SAFETY: a NUL-terminated key.
    let v = unsafe { GetPropW(hwnd, key(attr).as_ptr()) };
    (v != 0).then(|| (v - 1) as u32)
}

fn store(hwnd: usize, attr: u32, value: u32) {
    // SAFETY: a NUL-terminated key.
    unsafe { SetPropW(hwnd, key(attr).as_ptr(), value as usize + 1) };
}

const NCRENDERING_ENABLED: u32 = 1;
const NCRENDERING_POLICY: u32 = 2;
const CAPTION_BUTTON_BOUNDS: u32 = 5;
const EXTENDED_FRAME_BOUNDS: u32 = 9;
const CLOAK: u32 = 13;
const CLOAKED: u32 = 14;
const PASSIVE_UPDATE_MODE: u32 = 16;
const USE_IMMERSIVE_DARK_MODE: u32 = 20;
const WINDOW_CORNER_PREFERENCE: u32 = 33;
const BORDER_COLOR: u32 = 34;
const CAPTION_COLOR: u32 = 35;
const TEXT_COLOR: u32 = 36;
const VISIBLE_FRAME_BORDER_THICKNESS: u32 = 37;
const SYSTEMBACKDROP_TYPE: u32 = 38;

/// Attribute numbers that exist at all.
fn exists(attr: u32) -> bool {
    (1..=40).contains(&attr)
}

fn write_only(attr: u32) -> bool {
    matches!(attr, 2 | 3 | 4 | 6 | 7 | 10 | 11 | 12 | 13 | 17 | 34 | 35 | 36 | 39)
}

fn round_trip(attr: u32) -> bool {
    matches!(attr, 16 | 20 | 33 | 38)
}

/// The attribute number the effective non-client rendering state is kept under.
const NC_EFFECTIVE: u32 = 90;

/// Whether non-client rendering is in effect: the last valid policy's
/// state (a policy out of range changes nothing), else the style.
fn effective(hwnd: usize) -> bool {
    match stored(hwnd, NC_EFFECTIVE) {
        Some(v) => v != 0,
        None => {
            let (style, ex) = frame_styles(hwnd);
            guic::dwm_nc_rendering(style, ex)
        }
    }
}

/// What `DwmGetWindowAttribute(NCRENDERING_ENABLED)` reads: 0 after a
/// policy out of range.
fn nc_enabled(hwnd: usize) -> bool {
    match stored(hwnd, NCRENDERING_POLICY) {
        Some(p) if p > 2 => false,
        _ => effective(hwnd),
    }
}

#[repr(C)]
struct WindowPos {
    hwnd: usize,
    after: usize,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    flags: u32,
}

#[repr(C)]
struct NcCalcSize {
    rgrc: [[i32; 4]; 3],
    pos: *mut WindowPos,
}

/// The message cascade of a change of the non-client rendering state
/// (`DwmSetWindowAttribute.yaml` `ncrendering_policy`).
fn nc_changed(hwnd: usize, enabled: bool) {
    let mut r = [0i32; 4];
    // SAFETY: a RECT out.
    unsafe { GetWindowRect(hwnd, r.as_mut_ptr()) };
    let pos = |flags| WindowPos { hwnd, after: 0, x: r[0], y: r[1], cx: r[2] - r[0], cy: r[3] - r[1], flags };
    let mut p1 = pos(0x1837);
    let mut p2 = pos(0x0100_1837);
    let mut calc1 = NcCalcSize { rgrc: [r, r, r], pos: &mut p1 };
    let mut calc2 = NcCalcSize { rgrc: [r, r, r], pos: &mut p2 };
    // SAFETY: messages to a window with structures that outlive the calls.
    unsafe {
        SendMessageW(hwnd, WM_NCCALCSIZE, 1, &mut calc1 as *mut NcCalcSize as isize);
        let rgn = CreateRectRgn(r[0], r[1], r[2], r[3]);
        SendMessageW(hwnd, WM_NCPAINT, if rgn != 0 { rgn } else { 1 }, 0);
        SendMessageW(hwnd, WM_WINDOWPOSCHANGED, 0, &mut p1 as *mut WindowPos as isize);
        SendMessageW(hwnd, WM_NCCALCSIZE, 1, &mut calc2 as *mut NcCalcSize as isize);
        SendMessageW(hwnd, WM_NCPAINT, if rgn != 0 { rgn } else { 1 }, 0);
        if rgn != 0 {
            DeleteObject(rgn);
        }
        SendMessageW(hwnd, WM_DWMNCRENDERINGCHANGED, usize::from(enabled), 0);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DwmSetWindowAttribute(hwnd: usize, attr: u32, value: *const u8, size: u32) -> i32 {
    if !exists(attr) {
        return E_INVALIDARG;
    }
    if !is_window(hwnd) || is_desktop(hwnd) {
        set_last_error(6);
        return E_HANDLE;
    }
    if value.is_null() {
        return E_INVALIDARG;
    }
    if size == 0 {
        set_last_error(0);
        return E_INVALIDARG;
    }
    if matches!(attr, CAPTION_BUTTON_BOUNDS | EXTENDED_FRAME_BOUNDS) && size < 16 {
        return E_INSUFFICIENT;
    }
    let colour = matches!(attr, BORDER_COLOR | CAPTION_COLOR | TEXT_COLOR);
    if size < 4 || (colour && size != 4) || !(write_only(attr) || round_trip(attr)) {
        return E_INVALIDARG;
    }
    // SAFETY: at least four bytes.
    let v = unsafe { core::ptr::read_unaligned(value as *const u32) };
    let v = match attr {
        PASSIVE_UPDATE_MODE | USE_IMMERSIVE_DARK_MODE | CLOAK => u32::from(v != 0),
        WINDOW_CORNER_PREFERENCE => {
            if v > 4 {
                return E_INVALIDARG;
            }
            v
        }
        BORDER_COLOR | CAPTION_COLOR | TEXT_COLOR => {
            let default = v == 0xFFFF_FFFE && attr != TEXT_COLOR;
            if v != 0xFFFF_FFFF && !default && v > 0x00FF_FFFF {
                return E_INVALIDARG;
            }
            v
        }
        _ => v,
    };
    if attr == NCRENDERING_POLICY {
        let before = effective(hwnd);
        store(hwnd, attr, v);
        let after = match v {
            0 => {
                let (style, ex) = frame_styles(hwnd);
                guic::dwm_nc_rendering(style, ex)
            }
            1 => false,
            2 => true,
            _ => before,
        };
        store(hwnd, NC_EFFECTIVE, u32::from(after));
        if before != after {
            nc_changed(hwnd, after);
        }
        return S_OK;
    }
    store(hwnd, attr, v);
    S_OK
}

fn put_rect(out: *mut u8, b: [i32; 4]) -> i32 {
    // SAFETY: a RECT's worth of bytes at `out`.
    unsafe { core::ptr::copy_nonoverlapping(b.as_ptr() as *const u8, out, 16) };
    S_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DwmGetWindowAttribute(hwnd: usize, attr: u32, out: *mut u8, size: u32) -> i32 {
    if !exists(attr) {
        return E_INVALIDARG;
    }
    let valid = is_window(hwnd);
    let child_or_desktop = valid && (is_desktop(hwnd) || style(hwnd) & WS_CHILD != 0);
    let readable = matches!(attr, 1 | 5 | 9 | 14 | 15 | 16 | 19 | 20 | 33 | 37 | 38 | 40);
    if !valid {
        set_last_error(6);
        return E_HANDLE;
    }
    if child_or_desktop && !matches!(attr, CLOAKED | VISIBLE_FRAME_BORDER_THICKNESS) {
        if !readable {
            return E_INVALIDARG;
        }
        set_last_error(6);
        return E_HANDLE;
    }
    if size < 4 || out.is_null() || (attr == VISIBLE_FRAME_BORDER_THICKNESS && size != 4) {
        return E_INVALIDARG;
    }
    let rect = matches!(attr, CAPTION_BUTTON_BOUNDS | EXTENDED_FRAME_BOUNDS);
    if (rect && size < 16) || (attr == 40 && size == 4) {
        return E_INSUFFICIENT;
    }
    if attr == 40 {
        return E_INVALIDARG;
    }
    let put = |v: u32| {
        // SAFETY: at least four bytes.
        unsafe { core::ptr::write_unaligned(out as *mut u32, v) };
        S_OK
    };
    match attr {
        NCRENDERING_ENABLED => put(u32::from(nc_enabled(hwnd))),
        CLOAKED => put(stored(hwnd, CLOAK).unwrap_or(0)),
        15 | 19 | 40 => put(0),
        PASSIVE_UPDATE_MODE | USE_IMMERSIVE_DARK_MODE | WINDOW_CORNER_PREFERENCE | SYSTEMBACKDROP_TYPE => {
            put(stored(hwnd, attr).unwrap_or(0))
        }
        VISIBLE_FRAME_BORDER_THICKNESS => put(1),
        EXTENDED_FRAME_BOUNDS => {
            let mut r = [0i32; 4];
            // SAFETY: a RECT out.
            unsafe { GetWindowRect(hwnd, r.as_mut_ptr()) };
            let (style, ex) = frame_styles(hwnd);
            let inset = guic::dwm_frame_inset(style, ex);
            put_rect(out, [r[0] + inset, r[1], r[2] - inset, r[3] - inset])
        }
        CAPTION_BUTTON_BOUNDS => {
            let mut r = [0i32; 4];
            // SAFETY: a RECT out.
            unsafe { GetWindowRect(hwnd, r.as_mut_ptr()) };
            let (style, ex) = frame_styles(hwnd);
            put_rect(out, guic::dwm_caption_buttons(style, ex, r[2] - r[0]))
        }
        _ => E_INVALIDARG,
    }
}

/// The entry point (`DllMain`): nothing to set up.
#[unsafe(no_mangle)]
pub extern "system" fn dwmapi_main(_module: *mut u8, _reason: u32, _reserved: *mut u8) -> i32 {
    1
}

mod delayed;

mod apps;
