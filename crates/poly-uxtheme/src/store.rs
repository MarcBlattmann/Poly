//! Stateful bookkeeping for `uxtheme.dll`: open `HTHEME` handles, per-window
//! `SetWindowTheme` overrides, dialog texture flags, non-client window theme
//! attributes, per-thread `BufferedPaintInit` refcounts, and active
//! `HPAINTBUFFER` sessions.

use crate::etdt;
use crate::hresult;
use crate::otd;
use crate::theme::{Rect, ThemeClass, parse_class_list_with_dark};
use alloc::vec::Vec;

/// An open theme handle entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeHandle {
    pub handle: usize,
    pub hwnd: usize,
    pub class: ThemeClass,
    pub flags: u32,
    pub dpi: u32,
    pub dark: bool,
}

/// Per-window override recorded by `SetWindowTheme`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowOverride {
    pub hwnd: usize,
    pub sub_app_name: Option<Vec<u16>>,
    pub sub_id_list: Option<Vec<u16>>,
}

/// An active buffered paint session (`BeginBufferedPaint` .. `EndBufferedPaint`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferedPaintEntry {
    pub handle: usize,
    pub target_dc: usize,
    pub mem_dc: usize,
    pub bitmap: usize,
    pub old_bitmap: usize,
    pub rect: Rect,
    pub format: u32,
}

/// Process-wide `uxtheme.dll` state container.
#[derive(Debug)]
pub struct ThemeStore {
    active: bool,
    app_themed: bool,
    app_properties: u32,
    next_theme: usize,
    next_buffer: usize,
    themes: Vec<ThemeHandle>,
    overrides: Vec<WindowOverride>,
    dark_windows: Vec<(usize, bool)>,
    preferred_dark: bool,
    dialog_textures: Vec<(usize, u32)>,
    nc_attributes: Vec<(usize, u32)>,
    bp_refs: Vec<(u32, u32)>,
    buffers: Vec<BufferedPaintEntry>,
}

impl Default for ThemeStore {
    fn default() -> Self {
        Self::new(false)
    }
}

impl ThemeStore {
    /// Create a new store. `active` controls whether `IsThemeActive`/`IsAppThemed`
    /// report visual styles enabled and whether `OpenThemeData` issues handles.
    pub const fn new(active: bool) -> Self {
        Self {
            active,
            app_themed: active,
            app_properties: 0,
            next_theme: 0x0001_0001,
            next_buffer: 0x0002_0001,
            themes: Vec::new(),
            overrides: Vec::new(),
            dark_windows: Vec::new(),
            preferred_dark: false,
            dialog_textures: Vec::new(),
            nc_attributes: Vec::new(),
            bp_refs: Vec::new(),
            buffers: Vec::new(),
        }
    }

    pub fn set_preferred_dark(&mut self, dark: bool) {
        self.preferred_dark = dark;
    }

    pub fn allow_dark_for_window(&mut self, hwnd: usize, allow: bool) {
        match self.dark_windows.iter_mut().find(|(h, _)| *h == hwnd) {
            Some(entry) => entry.1 = allow,
            None => self.dark_windows.push((hwnd, allow)),
        }
    }

    pub fn is_window_dark(&self, hwnd: usize) -> bool {
        self.dark_windows.iter().find(|&&(h, _)| h == hwnd).map_or(self.preferred_dark, |&(_, d)| d)
    }

    pub fn is_theme_active(&self) -> bool {
        self.active
    }

    pub fn is_app_themed(&self) -> bool {
        self.active && self.app_themed
    }

    pub fn set_active(&mut self, active: bool) {
        self.active = active;
        self.app_themed = active;
    }

    pub fn app_properties(&self) -> u32 {
        self.app_properties
    }

    pub fn set_app_properties(&mut self, flags: u32) {
        self.app_properties = flags;
    }

    /// Open a theme handle (`OpenThemeData`, `OpenThemeDataEx`, `OpenThemeDataForDpi`).
    /// Returns `0` (`NULL`) when visual styles are inactive or `class_list` matches no known class.
    pub fn open_theme(&mut self, hwnd: usize, class_list: &[u16], flags: u32, dpi: u32) -> usize {
        if !self.active || class_list.is_empty() {
            return 0;
        }
        // Check if this window explicitly disabled theming via `SetWindowTheme(hwnd, L"", L"")`.
        if let Some(ov) = self.overrides.iter().find(|o| o.hwnd == hwnd)
            && ov.sub_app_name.as_deref() == Some(&[])
            && ov.sub_id_list.as_deref() == Some(&[])
        {
            return 0;
        }
        let Some((class, class_dark)) = parse_class_list_with_dark(class_list) else {
            return 0;
        };
        let dark = class_dark || self.is_window_dark(hwnd);
        let handle = self.next_theme;
        self.next_theme = self.next_theme.wrapping_add(1).max(1);
        self.themes.push(ThemeHandle { handle, hwnd, class, flags: flags & otd::VALIDBITS, dpi, dark });
        handle
    }

    /// Close an open theme handle (`CloseThemeData`).
    pub fn close_theme(&mut self, handle: usize) -> u32 {
        if let Some(pos) = self.themes.iter().position(|t| t.handle == handle) {
            self.themes.swap_remove(pos);
            hresult::S_OK
        } else {
            hresult::E_HANDLE
        }
    }

    /// Look up an open theme handle.
    pub fn get_theme(&self, handle: usize) -> Option<ThemeHandle> {
        self.themes.iter().copied().find(|t| t.handle == handle)
    }

    /// `GetWindowTheme(hwnd)`: returns the most recently opened handle for `hwnd`, or `0`.
    pub fn get_window_theme(&self, hwnd: usize) -> usize {
        if !self.active || hwnd == 0 {
            return 0;
        }
        self.themes.iter().rev().find(|t| t.hwnd == hwnd).map_or(0, |t| t.handle)
    }

    /// Record a `SetWindowTheme` override for a validated `hwnd`.
    pub fn set_window_theme(&mut self, hwnd: usize, sub_app_name: Option<Vec<u16>>, sub_id_list: Option<Vec<u16>>) {
        if let Some(entry) = self.overrides.iter_mut().find(|o| o.hwnd == hwnd) {
            entry.sub_app_name = sub_app_name;
            entry.sub_id_list = sub_id_list;
        } else {
            self.overrides.push(WindowOverride { hwnd, sub_app_name, sub_id_list });
        }
    }

    /// Read the `SetWindowTheme` override for `hwnd`, if any.
    pub fn window_theme_override(&self, hwnd: usize) -> Option<&WindowOverride> {
        self.overrides.iter().find(|o| o.hwnd == hwnd)
    }

    /// `EnableThemeDialogTexture(hwnd, flags)` for a validated `hwnd`.
    pub fn enable_dialog_texture(&mut self, hwnd: usize, flags: u32) -> u32 {
        if flags & etdt::DISABLE != 0 {
            self.dialog_textures.retain(|&(h, _)| h != hwnd);
            return hresult::S_OK;
        }
        match self.dialog_textures.iter_mut().find(|(h, _)| *h == hwnd) {
            Some(entry) => entry.1 = flags,
            None => self.dialog_textures.push((hwnd, flags)),
        }
        hresult::S_OK
    }

    /// `IsThemeDialogTextureEnabled(hwnd)`.
    pub fn is_dialog_texture_enabled(&self, hwnd: usize) -> bool {
        self.dialog_textures.iter().any(|&(h, flags)| h == hwnd && flags & etdt::ENABLE != 0)
    }

    /// `SetWindowThemeAttribute(hwnd, WTA_NONCLIENT, &opts)` for a validated `hwnd`.
    pub fn set_window_nc_attributes(&mut self, hwnd: usize, flags: u32) {
        match self.nc_attributes.iter_mut().find(|(h, _)| *h == hwnd) {
            Some(entry) => entry.1 = flags,
            None => self.nc_attributes.push((hwnd, flags)),
        }
    }

    pub fn window_nc_attributes(&self, hwnd: usize) -> u32 {
        self.nc_attributes.iter().find(|&&(h, _)| h == hwnd).map_or(0, |&(_, f)| f)
    }

    /// `BufferedPaintInit()` for `tid`.
    pub fn buffered_paint_init(&mut self, tid: u32) -> u32 {
        match self.bp_refs.iter_mut().find(|(t, _)| *t == tid) {
            Some(entry) => entry.1 = entry.1.saturating_add(1),
            None => self.bp_refs.push((tid, 1)),
        }
        hresult::S_OK
    }

    /// `BufferedPaintUnInit()` for `tid`.
    pub fn buffered_paint_uninit(&mut self, tid: u32) -> u32 {
        if let Some(pos) = self.bp_refs.iter().position(|&(t, _)| t == tid) {
            if self.bp_refs[pos].1 <= 1 {
                self.bp_refs.swap_remove(pos);
            } else {
                self.bp_refs[pos].1 -= 1;
            }
        }
        hresult::S_OK
    }

    pub fn buffered_paint_refcount(&self, tid: u32) -> u32 {
        self.bp_refs.iter().find(|&&(t, _)| t == tid).map_or(0, |&(_, c)| c)
    }

    /// Register a newly allocated buffered paint session and return its `HPAINTBUFFER`.
    pub fn begin_buffered_paint(
        &mut self,
        target_dc: usize,
        mem_dc: usize,
        bitmap: usize,
        old_bitmap: usize,
        rect: Rect,
        format: u32,
    ) -> usize {
        let handle = self.next_buffer;
        self.next_buffer = self.next_buffer.wrapping_add(1).max(1);
        self.buffers.push(BufferedPaintEntry { handle, target_dc, mem_dc, bitmap, old_bitmap, rect, format });
        handle
    }

    /// Remove and return the buffered paint entry for `handle` (`EndBufferedPaint`).
    pub fn end_buffered_paint(&mut self, handle: usize) -> Option<BufferedPaintEntry> {
        let pos = self.buffers.iter().position(|b| b.handle == handle)?;
        Some(self.buffers.swap_remove(pos))
    }

    /// Check whether `handle` refers to an active buffered paint session.
    pub fn has_buffered_paint(&self, handle: usize) -> bool {
        self.buffers.iter().any(|b| b.handle == handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{
        background_extent, color, content_rect, default_sys_color, int_prop, metric, parse_class_list, part_size, rgb,
    };
    use crate::{bpbf, theme_size, tmt};
    use alloc::vec::Vec;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn class_list_parsing() {
        assert_eq!(parse_class_list(&w("Button")), Some(ThemeClass::Button));
        assert_eq!(parse_class_list(&w("Explorer::TreeView")), Some(ThemeClass::TreeView));
        assert_eq!(parse_class_list(&w("Unknown; ListView ; Button")), Some(ThemeClass::ListView));
        assert_eq!(parse_class_list(&w("NoSuchTheme")), None);
        assert_eq!(parse_class_list(&[]), None);
    }

    #[test]
    fn inactive_store_matches_unthemed_contract() {
        let mut s = ThemeStore::new(false);
        assert!(!s.is_theme_active());
        assert!(!s.is_app_themed());
        assert_eq!(s.open_theme(10, &w("Button"), 0, 96), 0);
        assert_eq!(s.get_window_theme(10), 0);
        assert_eq!(s.close_theme(0), hresult::E_HANDLE);
        assert_eq!(s.close_theme(0x1234), hresult::E_HANDLE);
    }

    #[test]
    fn active_store_handles_open_close_and_overrides() {
        let mut s = ThemeStore::new(true);
        let h1 = s.open_theme(10, &w("Explorer::ListView"), otd::FORCE_RECT_SIZING, 96);
        assert_ne!(h1, 0);
        assert_eq!(s.get_window_theme(10), h1);
        let entry = s.get_theme(h1).unwrap();
        assert_eq!(entry.class, ThemeClass::ListView);
        assert_eq!(entry.flags, otd::FORCE_RECT_SIZING);
        assert_eq!(entry.dpi, 96);

        // Disabling theme via SetWindowTheme(hwnd, "", "") blocks opening.
        s.set_window_theme(20, Some(Vec::new()), Some(Vec::new()));
        assert_eq!(s.open_theme(20, &w("Button"), 0, 96), 0);

        assert_eq!(s.close_theme(h1), hresult::S_OK);
        assert_eq!(s.close_theme(h1), hresult::E_HANDLE);
        assert_eq!(s.get_window_theme(10), 0);
    }

    #[test]
    fn dialog_texture_and_nc_attributes() {
        let mut s = ThemeStore::new(false);
        assert!(!s.is_dialog_texture_enabled(42));
        assert_eq!(s.enable_dialog_texture(42, etdt::ENABLETAB), hresult::S_OK);
        assert!(s.is_dialog_texture_enabled(42));
        assert_eq!(s.enable_dialog_texture(42, etdt::DISABLE), hresult::S_OK);
        assert!(!s.is_dialog_texture_enabled(42));

        s.set_window_nc_attributes(42, 3);
        assert_eq!(s.window_nc_attributes(42), 3);
    }

    #[test]
    fn buffered_paint_refcounts_and_sessions() {
        let mut s = ThemeStore::new(false);
        assert_eq!(s.buffered_paint_init(7), hresult::S_OK);
        assert_eq!(s.buffered_paint_init(7), hresult::S_OK);
        assert_eq!(s.buffered_paint_refcount(7), 2);
        assert_eq!(s.buffered_paint_uninit(7), hresult::S_OK);
        assert_eq!(s.buffered_paint_refcount(7), 1);

        let r = Rect { left: 0, top: 0, right: 100, bottom: 40 };
        let h = s.begin_buffered_paint(1, 2, 3, 4, r, bpbf::TOPDOWNDIB);
        assert_ne!(h, 0);
        let entry = s.end_buffered_paint(h).unwrap();
        assert_eq!(entry.target_dc, 1);
        assert_eq!(entry.rect, r);
        assert!(s.end_buffered_paint(h).is_none());

        assert_eq!(s.buffered_paint_uninit(7), hresult::S_OK);
        assert_eq!(s.buffered_paint_refcount(7), 0);
    }

    #[test]
    fn metrics_colors_and_content_rects() {
        let b = Rect { left: 10, top: 20, right: 110, bottom: 50 };
        let c = content_rect(ThemeClass::Button, 1, 1, b);
        assert_eq!(c, Rect { left: 13, top: 23, right: 107, bottom: 47 });
        assert_eq!(background_extent(ThemeClass::Button, 1, 1, c), b);

        assert_eq!(part_size(ThemeClass::Button, 2, 1, None, theme_size::TS_TRUE).cx, 13);
        assert_eq!(part_size(ThemeClass::Button, 1, 1, Some(b), theme_size::TS_DRAW).cx, 100);
        assert_eq!(color(ThemeClass::Button, 1, 1, tmt::TEXTCOLOR), Ok(0));
        assert_eq!(color(ThemeClass::Button, 1, 1, 99999), Err(hresult::E_NOTFOUND));
        assert_eq!(int_prop(ThemeClass::Button, 1, 1, tmt::BORDERSIZE), Ok(1));
        assert_eq!(metric(ThemeClass::Button, 1, 1, tmt::WIDTH), Ok(75));
        assert_eq!(default_sys_color(5), rgb(0xFF, 0xFF, 0xFF));
    }

    #[test]
    fn dark_mode_prefixes_dpi_scaling_clip_and_dttopts() {
        use crate::theme::{
            clip_rect, color_themed, content_margins_for_dpi, default_sys_color_themed, parse_class_list_with_dark,
            parse_dttopts, part_size_for_dpi, scale_for_dpi,
        };

        assert_eq!(parse_class_list_with_dark(&w("DarkMode_Explorer::ScrollBar")), Some((ThemeClass::ScrollBar, true)));
        assert_eq!(parse_class_list_with_dark(&w("DarkMode_CFD::Combobox")), Some((ThemeClass::ComboBox, true)));
        assert_eq!(parse_class_list_with_dark(&w("Explorer::ListView")), Some((ThemeClass::ListView, false)));

        let mut s = ThemeStore::new(true);
        let h_dark = s.open_theme(1, &w("DarkMode_Explorer::Button"), 0, 144);
        assert!(s.get_theme(h_dark).unwrap().dark);
        assert_eq!(s.get_theme(h_dark).unwrap().dpi, 144);

        s.allow_dark_for_window(2, true);
        let h_win_dark = s.open_theme(2, &w("Edit"), 0, 192);
        assert!(s.get_theme(h_win_dark).unwrap().dark);

        let light_bg = color_themed(ThemeClass::Edit, 1, 1, tmt::FILLCOLOR, false).unwrap();
        let dark_bg = color_themed(ThemeClass::Edit, 1, 1, tmt::FILLCOLOR, true).unwrap();
        assert_ne!(light_bg, dark_bg);
        assert_eq!(default_sys_color_themed(5, true), rgb(0x20, 0x20, 0x20));
        assert_eq!(color_themed(ThemeClass::Edit, 1, 1, tmt::TEXTCOLOR, true).unwrap(), rgb(0xF1, 0xF1, 0xF1));

        assert_eq!(scale_for_dpi(16, 96), 16);
        assert_eq!(scale_for_dpi(16, 144), 24);
        assert_eq!(scale_for_dpi(16, 192), 32);
        assert_eq!(part_size_for_dpi(ThemeClass::Button, 2, 1, None, theme_size::TS_TRUE, 192).cx, 26);
        assert_eq!(content_margins_for_dpi(ThemeClass::Button, 1, 1, 192).cx_left_width, 6);

        let a = Rect { left: 0, top: 0, right: 100, bottom: 50 };
        let b = Rect { left: 20, top: 10, right: 80, bottom: 60 };
        assert_eq!(clip_rect(a, b), Some(Rect { left: 20, top: 10, right: 80, bottom: 50 }));
        assert_eq!(clip_rect(a, Rect { left: 200, top: 0, right: 250, bottom: 50 }), None);

        let mut raw = [0u8; 72];
        raw[0..4].copy_from_slice(&72u32.to_le_bytes());
        raw[4..8].copy_from_slice(&0x201u32.to_le_bytes()); // DTT_TEXTCOLOR | DTT_CALCRECT
        raw[8..12].copy_from_slice(&rgb(0xAA, 0xBB, 0xCC).to_le_bytes());
        let opts = parse_dttopts(&raw).unwrap();
        assert_eq!(opts.text_color, Some(rgb(0xAA, 0xBB, 0xCC)));
        assert!(opts.calc_rect);
    }
}
