//! Our `uxtheme.dll` (ADR 0155, step 9): visual styles state, theme queries,
//! drawing helpers, dialog texture flags, and buffered paint backed by the
//! host-testable `poly_uxtheme` crate.
//!
//! Because Poly draws Windows controls in the unthemed classic look (and the
//! oracle specs `specs/windows/uxtheme.dll/*.yaml` record `IsThemeActive() == FALSE`,
//! `IsAppThemed() == FALSE`, `GetWindowTheme() == 0`, and `SetWindowTheme` returning
//! `E_HANDLE` for invalid window handles), the store starts with `active = false`.
//! Buffered paint, `SetWindowTheme`, `EnableThemeDialogTexture`, `SetWindowThemeAttribute`,
//! and `GetThemeSysColor`/`Brush`/`Size` work unconditionally; handle-based functions
//! validate handles against `poly_uxtheme::ThemeStore` and perform real queries/drawing
//! for open handles while returning `E_HANDLE` otherwise.

#![no_std]
// rustc exports every `#[no_mangle]` function by name; `build.rs` exports one again with its
// ordinal, which lld-link keeps (the first specification), noting that the name came twice.
#![allow(linker_messages)]

extern crate alloc;

use alloc::vec::Vec;
use poly_uxtheme::hresult::{E_HANDLE, E_INVALIDARG, S_OK};
use poly_uxtheme::theme::{self, Margins, Rect, Size};
use poly_uxtheme::{ThemeStore, wta};
use poly_win32_gui::SpinLock;
use poly_win32_rt as _;

static STORE: SpinLock<ThemeStore> = SpinLock::new(ThemeStore::new(false));

const SRCCOPY: u32 = 0x00CC_0020;

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn IsWindow(hwnd: usize) -> i32;
    fn GetSysColor(index: i32) -> u32;
    fn GetSysColorBrush(index: i32) -> usize;
    fn GetSystemMetrics(index: i32) -> i32;
    fn FillRect(hdc: usize, rect: *const Rect, brush: usize) -> i32;
    fn FrameRect(hdc: usize, rect: *const Rect, brush: usize) -> i32;
    fn DrawTextW(hdc: usize, text: *const u16, count: i32, rect: *mut Rect, format: u32) -> i32;
}

#[cfg_attr(target_arch = "x86", link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CreateCompatibleDC(hdc: usize) -> usize;
    fn DeleteDC(hdc: usize) -> i32;
    fn CreateCompatibleBitmap(hdc: usize, cx: i32, cy: i32) -> usize;
    fn SelectObject(hdc: usize, obj: usize) -> usize;
    fn DeleteObject(obj: usize) -> i32;
    fn BitBlt(dst: usize, x: i32, y: i32, cx: i32, cy: i32, src: usize, sx: i32, sy: i32, rop: u32) -> i32;
    fn CreateSolidBrush(color: u32) -> usize;
    fn SetTextColor(hdc: usize, color: u32) -> u32;
    fn SetBkMode(hdc: usize, mode: i32) -> i32;
}

fn read_opt_wstr(p: *const u16) -> Option<Vec<u16>> {
    if p.is_null() {
        return None;
    }
    let mut out = Vec::new();
    for i in 0..512 {
        // SAFETY: caller's NUL-terminated UTF-16 string.
        let c = unsafe { *p.add(i) };
        if c == 0 {
            break;
        }
        out.push(c);
    }
    Some(out)
}

fn valid_window(hwnd: usize) -> bool {
    if hwnd == 0 {
        return false;
    }
    // SAFETY: `IsWindow` safely validates any HWND value.
    unsafe { IsWindow(hwnd) != 0 }
}

fn draw_part_bg(dc: usize, class: poly_uxtheme::ThemeClass, part: i32, state: i32, rect: &Rect, dark: bool) {
    let style = theme::background_style_themed(class, part, state, dark);
    // SAFETY: GDI brush creation, fill/frame, and cleanup on caller's valid HDC.
    unsafe {
        let fill = CreateSolidBrush(style.fill_color);
        if fill != 0 {
            FillRect(dc, rect, fill);
            DeleteObject(fill);
        }
        if style.border_size > 0 {
            let border = CreateSolidBrush(style.border_color);
            if border != 0 {
                FrameRect(dc, rect, border);
                DeleteObject(border);
            }
        }
    }
}

/// `OpenThemeData(hwnd, pszClassList)`.
#[unsafe(no_mangle)]
pub extern "system" fn OpenThemeData(hwnd: usize, class_list: *const u16) -> usize {
    OpenThemeDataEx(hwnd, class_list, 0)
}

/// `OpenThemeDataEx(hwnd, pszClassList, dwFlags)`.
#[unsafe(no_mangle)]
pub extern "system" fn OpenThemeDataEx(hwnd: usize, class_list: *const u16, flags: u32) -> usize {
    let Some(list) = read_opt_wstr(class_list) else {
        return 0;
    };
    STORE.with(|s| s.open_theme(hwnd, &list, flags, 96))
}

/// `OpenThemeDataForDpi(hwnd, pszClassList, dpi)`.
#[unsafe(no_mangle)]
pub extern "system" fn OpenThemeDataForDpi(hwnd: usize, class_list: *const u16, dpi: u32) -> usize {
    let Some(list) = read_opt_wstr(class_list) else {
        return 0;
    };
    STORE.with(|s| s.open_theme(hwnd, &list, 0, dpi))
}

/// `CloseThemeData(hTheme)`.
#[unsafe(no_mangle)]
pub extern "system" fn CloseThemeData(theme: usize) -> u32 {
    STORE.with(|s| s.close_theme(theme))
}

/// `DrawThemeBackground(hTheme, hdc, iPartId, iStateId, pRect, pClipRect)`.
#[unsafe(no_mangle)]
pub extern "system" fn DrawThemeBackground(
    handle: usize,
    dc: usize,
    part: i32,
    state: i32,
    rect: *const Rect,
    clip: *const Rect,
) -> u32 {
    let Some(entry) = STORE.with(|s| s.get_theme(handle)) else {
        return E_HANDLE;
    };
    if rect.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `rect` was checked non-null.
    let mut r = unsafe { *rect };
    if !clip.is_null() {
        // SAFETY: `clip` was checked non-null.
        let Some(clipped) = theme::clip_rect(r, unsafe { *clip }) else {
            return S_OK;
        };
        r = clipped;
    }
    if r.width() <= 0 || r.height() <= 0 {
        return S_OK;
    }
    draw_part_bg(dc, entry.class, part, state, &r, entry.dark);
    S_OK
}

/// `DrawThemeBackgroundEx(hTheme, hdc, iPartId, iStateId, pRect, pOptions)` (ordinal 47).
#[unsafe(no_mangle)]
pub extern "system" fn DrawThemeBackgroundEx(
    handle: usize,
    dc: usize,
    part: i32,
    state: i32,
    rect: *const Rect,
    _options: *const u8,
) -> u32 {
    DrawThemeBackground(handle, dc, part, state, rect, core::ptr::null())
}

/// `DrawThemeText(hTheme, hdc, iPartId, iStateId, pszText, cchText, dwTextFlags, dwTextFlags2, pRect)`.
#[unsafe(no_mangle)]
pub extern "system" fn DrawThemeText(
    handle: usize,
    dc: usize,
    part: i32,
    state: i32,
    text: *const u16,
    count: i32,
    text_flags: u32,
    _text_flags2: u32,
    rect: *const Rect,
) -> u32 {
    let Some(entry) = STORE.with(|s| s.get_theme(handle)) else {
        return E_HANDLE;
    };
    if rect.is_null() {
        return E_INVALIDARG;
    }
    let style = theme::background_style_themed(entry.class, part, state, entry.dark);
    // SAFETY: `rect` is non-null; `text` is passed through to `DrawTextW`.
    unsafe {
        let mut r = *rect;
        SetBkMode(dc, 1); // TRANSPARENT
        SetTextColor(dc, style.text_color);
        DrawTextW(dc, text, count, &mut r, text_flags);
    }
    S_OK
}

/// `DrawThemeTextEx(hTheme, hdc, iPartId, iStateId, pszText, cchText, dwTextFlags, pRect, pOptions)`.
#[unsafe(no_mangle)]
pub extern "system" fn DrawThemeTextEx(
    handle: usize,
    dc: usize,
    part: i32,
    state: i32,
    text: *const u16,
    count: i32,
    text_flags: u32,
    rect: *mut Rect,
    options: *const u8,
) -> u32 {
    const DT_CALCRECT: u32 = 0x0400;
    let Some(entry) = STORE.with(|s| s.get_theme(handle)) else {
        return E_HANDLE;
    };
    if rect.is_null() {
        return E_INVALIDARG;
    }
    let style = theme::background_style_themed(entry.class, part, state, entry.dark);
    let parsed_opts = if !options.is_null() {
        // SAFETY: `DTTOPTS` has `dwSize` (4), `dwFlags` (4), `crText` (4) in its first 12 bytes.
        let hdr = unsafe { core::slice::from_raw_parts(options, 12) };
        theme::parse_dttopts(hdr)
    } else {
        None
    };
    let text_color = parsed_opts.and_then(|o| o.text_color).unwrap_or(style.text_color);
    let flags = if parsed_opts.is_some_and(|o| o.calc_rect) { text_flags | DT_CALCRECT } else { text_flags };
    // SAFETY: `rect` is non-null; `text` is passed through to `DrawTextW`.
    unsafe {
        SetBkMode(dc, 1); // TRANSPARENT
        SetTextColor(dc, text_color);
        DrawTextW(dc, text, count, rect, flags);
    }
    S_OK
}

/// `GetThemeBackgroundContentRect(hTheme, hdc, iPartId, iStateId, pBoundingRect, pContentRect)`.
#[unsafe(no_mangle)]
pub extern "system" fn GetThemeBackgroundContentRect(
    handle: usize,
    _dc: usize,
    part: i32,
    state: i32,
    bounding: *const Rect,
    content: *mut Rect,
) -> u32 {
    let Some(entry) = STORE.with(|s| s.get_theme(handle)) else {
        return E_HANDLE;
    };
    if bounding.is_null() || content.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: both pointers checked non-null.
    unsafe {
        *content = theme::content_rect(entry.class, part, state, *bounding);
    }
    S_OK
}

/// `GetThemeBackgroundExtent(hTheme, hdc, iPartId, iStateId, pContentRect, pExtentRect)`.
#[unsafe(no_mangle)]
pub extern "system" fn GetThemeBackgroundExtent(
    handle: usize,
    _dc: usize,
    part: i32,
    state: i32,
    content: *const Rect,
    extent: *mut Rect,
) -> u32 {
    let Some(entry) = STORE.with(|s| s.get_theme(handle)) else {
        return E_HANDLE;
    };
    if content.is_null() || extent.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: both pointers checked non-null.
    unsafe {
        *extent = theme::background_extent(entry.class, part, state, *content);
    }
    S_OK
}

/// `GetThemePartSize(hTheme, hdc, iPartId, iStateId, prc, eSize, psz)`.
#[unsafe(no_mangle)]
pub extern "system" fn GetThemePartSize(
    handle: usize,
    _dc: usize,
    part: i32,
    state: i32,
    rect: *const Rect,
    size_kind: i32,
    size: *mut Size,
) -> u32 {
    let Some(entry) = STORE.with(|s| s.get_theme(handle)) else {
        return E_HANDLE;
    };
    if size.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `rect` is optionally null; `size` was checked non-null.
    let r = if rect.is_null() { None } else { Some(unsafe { *rect }) };
    // SAFETY: `size` was checked non-null.
    unsafe {
        *size = theme::part_size_for_dpi(entry.class, part, state, r, size_kind, entry.dpi);
    }
    S_OK
}

/// `GetThemeColor(hTheme, iPartId, iStateId, iPropId, pColor)`.
#[unsafe(no_mangle)]
pub extern "system" fn GetThemeColor(handle: usize, part: i32, state: i32, prop_id: i32, out: *mut u32) -> u32 {
    let Some(entry) = STORE.with(|s| s.get_theme(handle)) else {
        return E_HANDLE;
    };
    if out.is_null() {
        return E_INVALIDARG;
    }
    match theme::color_themed(entry.class, part, state, prop_id, entry.dark) {
        Ok(c) => {
            // SAFETY: `out` checked non-null.
            unsafe { *out = c };
            S_OK
        }
        Err(hr) => hr,
    }
}

/// `GetThemeInt(hTheme, iPartId, iStateId, iPropId, piVal)`.
#[unsafe(no_mangle)]
pub extern "system" fn GetThemeInt(handle: usize, part: i32, state: i32, prop_id: i32, out: *mut i32) -> u32 {
    let Some(entry) = STORE.with(|s| s.get_theme(handle)) else {
        return E_HANDLE;
    };
    if out.is_null() {
        return E_INVALIDARG;
    }
    match theme::int_prop(entry.class, part, state, prop_id) {
        Ok(v) => {
            // SAFETY: `out` checked non-null.
            unsafe { *out = v };
            S_OK
        }
        Err(hr) => hr,
    }
}

/// `GetThemeMetric(hTheme, hdc, iPartId, iStateId, iPropId, piVal)`.
#[unsafe(no_mangle)]
pub extern "system" fn GetThemeMetric(
    handle: usize,
    _dc: usize,
    part: i32,
    state: i32,
    prop_id: i32,
    out: *mut i32,
) -> u32 {
    let Some(entry) = STORE.with(|s| s.get_theme(handle)) else {
        return E_HANDLE;
    };
    if out.is_null() {
        return E_INVALIDARG;
    }
    match theme::metric(entry.class, part, state, prop_id) {
        Ok(v) => {
            // SAFETY: `out` checked non-null.
            unsafe { *out = v };
            S_OK
        }
        Err(hr) => hr,
    }
}

/// `GetThemeMargins(hTheme, hdc, iPartId, iStateId, iPropId, prc, pMargins)`.
#[unsafe(no_mangle)]
pub extern "system" fn GetThemeMargins(
    handle: usize,
    _dc: usize,
    part: i32,
    state: i32,
    _prop_id: i32,
    _rect: *const Rect,
    out: *mut Margins,
) -> u32 {
    let Some(entry) = STORE.with(|s| s.get_theme(handle)) else {
        return E_HANDLE;
    };
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `out` checked non-null.
    unsafe { *out = theme::content_margins_for_dpi(entry.class, part, state, entry.dpi) };
    S_OK
}

/// `IsThemePartDefined(hTheme, iPartId, iStateId)`.
#[unsafe(no_mangle)]
pub extern "system" fn IsThemePartDefined(handle: usize, part: i32, state: i32) -> i32 {
    let Some(entry) = STORE.with(|s| s.get_theme(handle)) else {
        return 0;
    };
    i32::from(theme::part_defined(entry.class, part, state))
}

/// `IsThemeBackgroundPartiallyTransparent(hTheme, iPartId, iStateId)`.
#[unsafe(no_mangle)]
pub extern "system" fn IsThemeBackgroundPartiallyTransparent(handle: usize, part: i32, state: i32) -> i32 {
    let Some(entry) = STORE.with(|s| s.get_theme(handle)) else {
        return 0;
    };
    i32::from(theme::is_partially_transparent(entry.class, part, state))
}

/// `IsThemeActive()`: FALSE while Poly renders controls unthemed (matches oracle specs).
#[unsafe(no_mangle)]
pub extern "system" fn IsThemeActive() -> i32 {
    i32::from(STORE.with(|s| s.is_theme_active()))
}

/// `IsAppThemed()`: FALSE while Poly renders controls unthemed (matches oracle specs).
#[unsafe(no_mangle)]
pub extern "system" fn IsAppThemed() -> i32 {
    i32::from(STORE.with(|s| s.is_app_themed()))
}

/// `BufferedPaintInit()`: initialize buffered painting for the current thread.
#[unsafe(no_mangle)]
pub extern "system" fn BufferedPaintInit() -> u32 {
    // SAFETY: no preconditions.
    let tid = unsafe { GetCurrentThreadId() };
    STORE.with(|s| s.buffered_paint_init(tid))
}

/// `BufferedPaintUnInit()`: uninitialize buffered painting for the current thread.
#[unsafe(no_mangle)]
pub extern "system" fn BufferedPaintUnInit() -> u32 {
    // SAFETY: no preconditions.
    let tid = unsafe { GetCurrentThreadId() };
    STORE.with(|s| s.buffered_paint_uninit(tid))
}

/// `BeginBufferedPaint(hdcTarget, prcTarget, dwFormat, pPaintParams, phdc)`.
#[unsafe(no_mangle)]
pub extern "system" fn BeginBufferedPaint(
    target: usize,
    rect: *const Rect,
    format: u32,
    _params: *const u8,
    dc_out: *mut usize,
) -> usize {
    if !dc_out.is_null() {
        // SAFETY: caller's out variable.
        unsafe { dc_out.write(0) };
    }
    if target == 0 || rect.is_null() || dc_out.is_null() {
        return 0;
    }
    // SAFETY: `rect` checked non-null.
    let r = unsafe { *rect };
    let w = r.width();
    let h = r.height();
    if w <= 0 || h <= 0 {
        return 0;
    }
    // SAFETY: creating a compatible memory DC and bitmap for `target`.
    let (mem_dc, bmp, old_bmp) = unsafe {
        let mem_dc = CreateCompatibleDC(target);
        if mem_dc == 0 {
            return 0;
        }
        let bmp = CreateCompatibleBitmap(target, w, h);
        if bmp == 0 {
            DeleteDC(mem_dc);
            return 0;
        }
        let old = SelectObject(mem_dc, bmp);
        (mem_dc, bmp, old)
    };
    let handle = STORE.with(|s| s.begin_buffered_paint(target, mem_dc, bmp, old_bmp, r, format));
    // SAFETY: `dc_out` checked non-null.
    unsafe { dc_out.write(mem_dc) };
    handle
}

/// `EndBufferedPaint(hBufferedPaint, fUpdateTarget)`.
#[unsafe(no_mangle)]
pub extern "system" fn EndBufferedPaint(buffer: usize, update: i32) -> u32 {
    let Some(entry) = STORE.with(|s| s.end_buffered_paint(buffer)) else {
        return E_HANDLE;
    };
    // SAFETY: releasing GDI objects created by `BeginBufferedPaint`.
    unsafe {
        if update != 0 {
            BitBlt(
                entry.target_dc,
                entry.rect.left,
                entry.rect.top,
                entry.rect.width(),
                entry.rect.height(),
                entry.mem_dc,
                0,
                0,
                SRCCOPY,
            );
        }
        SelectObject(entry.mem_dc, entry.old_bitmap);
        DeleteObject(entry.bitmap);
        DeleteDC(entry.mem_dc);
    }
    S_OK
}

// ----- the rest of the theme API: E_HANDLE when no theme handle is open --------------------------

macro_rules! hresult_fn {
    ($($name:ident($($arg:ident),*);)*) => {
        $(
            #[doc = concat!("`", stringify!($name), "`: `E_HANDLE` when no theme handle is valid.")]
            #[unsafe(no_mangle)]
            pub extern "system" fn $name($(_: $arg),*) -> u32 {
                E_HANDLE
            }
        )*
    };
}

macro_rules! false_fn {
    ($($name:ident($($arg:ident),*);)*) => {
        $(
            #[doc = concat!("`", stringify!($name), "`: FALSE.")]
            #[unsafe(no_mangle)]
            pub extern "system" fn $name($(_: $arg),*) -> i32 {
                0
            }
        )*
    };
}

type P = usize;
type I = i32;
type U = u32;

hresult_fn! {
    GetThemeTextExtent(P, P, I, I, P, I, U, P, P);
    GetThemeTextMetrics(P, P, I, I, P);
    GetThemeBackgroundRegion(P, P, I, I, P, P);
    HitTestThemeBackground(P, P, I, I, U, P, P, I, I, P);
    DrawThemeEdge(P, P, I, I, P, U, U, P);
    DrawThemeIcon(P, P, I, I, P, P, I);
    GetThemeString(P, I, I, I, P, I);
    GetThemeBool(P, I, I, I, P);
    GetThemeEnumValue(P, I, I, I, P);
    GetThemePosition(P, I, I, I, P);
    GetThemeFont(P, P, I, I, I, P);
    GetThemeRect(P, I, I, I, P);
    GetThemeIntList(P, I, I, I, P);
    GetThemePropertyOrigin(P, I, I, I, P);
    GetThemeFilename(P, I, I, I, P, I);
    GetThemeSysFont(P, I, P);
    GetThemeSysString(P, I, P, I);
    GetThemeSysInt(P, I, P);
    GetCurrentThemeName(P, I, P, I, P, I);
    GetThemeDocumentationProperty(P, P, P, I);
    DrawThemeParentBackground(P, P, P);
}

false_fn! {
    GetThemeSysBool(P, I);
}

/// `SetWindowTheme(hwnd, pszSubAppName, pszSubIdList)`.
/// Per `specs/windows/uxtheme.dll/SetWindowTheme.yaml`, returns `E_HANDLE` for
/// NULL, made-up, or destroyed window handles, and `S_OK` for valid windows.
#[unsafe(no_mangle)]
pub extern "system" fn SetWindowTheme(hwnd: P, app: *const u16, ids: *const u16) -> u32 {
    if !valid_window(hwnd) {
        return E_HANDLE;
    }
    let sub_app = read_opt_wstr(app);
    let sub_ids = read_opt_wstr(ids);
    STORE.with(|s| s.set_window_theme(hwnd, sub_app, sub_ids));
    S_OK
}

/// `SetWindowThemeAttribute(hwnd, eAttribute, pvAttribute, cbAttribute)`.
#[unsafe(no_mangle)]
pub extern "system" fn SetWindowThemeAttribute(hwnd: P, attr: U, value: *const u8, size: U) -> u32 {
    if !valid_window(hwnd) {
        return E_HANDLE;
    }
    if value.is_null() || size < 8 {
        return E_INVALIDARG;
    }
    if attr == wta::NONCLIENT {
        // SAFETY: `value` checked non-null and at least 8 bytes (`WTA_OPTIONS`: `dwFlags`, `dwMask`).
        let (flags, mask) = unsafe {
            let f = core::ptr::read_unaligned(value as *const u32);
            let m = core::ptr::read_unaligned(value.add(4) as *const u32);
            (f, m)
        };
        STORE.with(|s| {
            let prev = s.window_nc_attributes(hwnd);
            s.set_window_nc_attributes(hwnd, (prev & !mask) | (flags & mask));
        });
    }
    S_OK
}

/// `EnableThemeDialogTexture(hwnd, dwFlags)`.
#[unsafe(no_mangle)]
pub extern "system" fn EnableThemeDialogTexture(hwnd: P, flags: U) -> u32 {
    if !valid_window(hwnd) {
        return E_HANDLE;
    }
    STORE.with(|s| s.enable_dialog_texture(hwnd, flags))
}

/// `IsThemeDialogTextureEnabled(hwnd)`.
#[unsafe(no_mangle)]
pub extern "system" fn IsThemeDialogTextureEnabled(hwnd: P) -> i32 {
    i32::from(STORE.with(|s| s.is_dialog_texture_enabled(hwnd)))
}

#[unsafe(no_mangle)]
pub extern "system" fn EnableTheming(_enable: I) -> u32 {
    S_OK
}

/// `GetWindowTheme(hwnd)`.
#[unsafe(no_mangle)]
pub extern "system" fn GetWindowTheme(hwnd: P) -> P {
    STORE.with(|s| s.get_window_theme(hwnd))
}

/// `GetThemeAppProperties()`.
#[unsafe(no_mangle)]
pub extern "system" fn GetThemeAppProperties() -> U {
    STORE.with(|s| s.app_properties())
}

/// `SetThemeAppProperties(dwFlags)`.
#[unsafe(no_mangle)]
pub extern "system" fn SetThemeAppProperties(flags: U) {
    STORE.with(|s| s.set_app_properties(flags));
}

/// `BufferedPaintSetAlpha(hBufferedPaint, prc, alpha)`.
#[unsafe(no_mangle)]
pub extern "system" fn BufferedPaintSetAlpha(buffer: usize, _rect: *const Rect, _alpha: u8) -> u32 {
    if STORE.with(|s| s.has_buffered_paint(buffer)) { S_OK } else { E_HANDLE }
}

/// `GetThemeSysColor(hTheme, iColorId)`: with no theme, delegates to `GetSysColor` (Learn).
#[unsafe(no_mangle)]
pub extern "system" fn GetThemeSysColor(handle: P, color: I) -> U {
    if handle != 0
        && let Some(entry) = STORE.with(|s| s.get_theme(handle))
    {
        return theme::default_sys_color_themed(color, entry.dark);
    }
    // SAFETY: no preconditions.
    unsafe { GetSysColor(color) }
}

/// `GetThemeSysColorBrush(hTheme, iColorId)`.
#[unsafe(no_mangle)]
pub extern "system" fn GetThemeSysColorBrush(_theme: P, color: I) -> P {
    // SAFETY: no preconditions.
    unsafe { GetSysColorBrush(color) }
}

/// `GetThemeSysSize(hTheme, iSizeId)`.
#[unsafe(no_mangle)]
pub extern "system" fn GetThemeSysSize(_theme: P, size: I) -> I {
    // SAFETY: no preconditions.
    unsafe { GetSystemMetrics(size) }
}

/// The entry point (`DllMain`): nothing to set up.
#[unsafe(no_mangle)]
pub extern "system" fn uxtheme_main(_module: *mut u8, _reason: u32, _reserved: *mut u8) -> i32 {
    1
}

mod apps;
