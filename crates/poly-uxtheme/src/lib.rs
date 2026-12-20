//! Clean-room logic for `uxtheme.dll` (`uxtheme.h`, `vssym32.h`, `winerror.h`;
//! Microsoft Learn, "Visual Styles Reference" and "Buffered Paint Reference").
//!
//! Host-testable, `no_std` (with `alloc`). The Win32 DLL shim
//! (`personalities/nt/win32/uxtheme`) handles window validity checks via `user32`
//! and GDI drawing primitives, delegating all state, class-list parsing, handle
//! management, metrics, colors, content rects, and buffered paint bookkeeping here.

#![no_std]

extern crate alloc;

pub mod store;
pub mod theme;

pub use store::{BufferedPaintEntry, ThemeHandle, ThemeStore, WindowOverride};
pub use theme::{
    BackgroundStyle, DrawTextOptions, Margins, Rect, Size, ThemeClass, background_extent, background_style,
    background_style_themed, clip_rect, color, color_themed, content_margins, content_margins_for_dpi, content_rect,
    default_sys_color, default_sys_color_themed, int_prop, is_partially_transparent, metric, parse_class_list,
    parse_class_list_with_dark, parse_dttopts, part_defined, part_size, part_size_for_dpi, scale_for_dpi,
};

/// HRESULT codes (`winerror.h`).
pub mod hresult {
    pub const S_OK: u32 = 0x0000_0000;
    pub const E_HANDLE: u32 = 0x8007_0006;
    pub const E_INVALIDARG: u32 = 0x8007_0057;
    pub const E_NOTFOUND: u32 = 0x8007_0490; // ERROR_NOT_FOUND as HRESULT (E_PROP_ID_UNSUPPORTED)
}

/// `THEMESIZE` (`uxtheme.h`).
pub mod theme_size {
    pub const TS_MIN: i32 = 0;
    pub const TS_TRUE: i32 = 1;
    pub const TS_DRAW: i32 = 2;
}

/// `OTD_*` flags for `OpenThemeDataEx` (`uxtheme.h`).
pub mod otd {
    pub const FORCE_RECT_SIZING: u32 = 0x0000_0001;
    pub const NONCLIENT: u32 = 0x0000_0002;
    pub const VALIDBITS: u32 = FORCE_RECT_SIZING | NONCLIENT;
}

/// `STAP_*` flags for `GetThemeAppProperties` / `SetThemeAppProperties` (`uxtheme.h`).
pub mod stap {
    pub const ALLOW_NONCLIENT: u32 = 1;
    pub const ALLOW_CONTROLS: u32 = 2;
    pub const ALLOW_WEBCONTENT: u32 = 4;
}

/// `ETDT_*` flags for `EnableThemeDialogTexture` (`uxtheme.h`).
pub mod etdt {
    pub const DISABLE: u32 = 0x0000_0001;
    pub const ENABLE: u32 = 0x0000_0002;
    pub const USETABTEXTURE: u32 = 0x0000_0004;
    pub const ENABLETAB: u32 = ENABLE | USETABTEXTURE;
}

/// `WINDOWTHEMEATTRIBUTETYPE` and `WTNCA_*` flags (`uxtheme.h`).
pub mod wta {
    pub const NONCLIENT: u32 = 1;
    pub const NODRAWCAPTION: u32 = 0x0000_0001;
    pub const NODRAWICON: u32 = 0x0000_0002;
    pub const NOSYSMENU: u32 = 0x0000_0004;
    pub const NOMIRRORHELP: u32 = 0x0000_0008;
}

/// `BP_BUFFERFORMAT` (`uxtheme.h`).
pub mod bpbf {
    pub const COMPATIBLEBITMAP: u32 = 0;
    pub const DIB: u32 = 1;
    pub const TOPDOWNDIB: u32 = 2;
    pub const TOPDOWNMONODIB: u32 = 3;
}

/// `TMT_*` property identifiers (`vssym32.h`).
pub mod tmt {
    pub const WIDTH: i32 = 2416;
    pub const HEIGHT: i32 = 2417;
    pub const BORDERSIZE: i32 = 2403;
    pub const ROUNDCORNERWIDTH: i32 = 2404;
    pub const ROUNDCORNERHEIGHT: i32 = 2405;
    pub const GRADIENTRATIO1: i32 = 2406;
    pub const GLYPHFONTSIZE: i32 = 2412;
    pub const SIZINGMARGINS: i32 = 3601;
    pub const CONTENTMARGINS: i32 = 3602;
    pub const BORDERCOLOR: i32 = 3801;
    pub const FILLCOLOR: i32 = 3802;
    pub const TEXTCOLOR: i32 = 3803;
    pub const EDGELIGHTCOLOR: i32 = 3804;
    pub const EDGEHIGHLIGHTCOLOR: i32 = 3805;
    pub const EDGESHADOWCOLOR: i32 = 3806;
    pub const EDGEDKSHADOWCOLOR: i32 = 3807;
    pub const EDGEFILLCOLOR: i32 = 3808;
    pub const HOTTRACKING: i32 = 3816;
    pub const GRADIENTCOLOR1: i32 = 3810;
    pub const GRADIENTCOLOR2: i32 = 3811;
    pub const ACCENTCOLORHINT: i32 = 3823;
    pub const GLOWCOLOR: i32 = 3817;
    pub const TEXTSHADOWCOLOR: i32 = 3818;
    pub const TEXTBORDERCOLOR: i32 = 3819;
    pub const FILLCOLORHINT: i32 = 3821;
    pub const BORDERCOLORHINT: i32 = 3822;
}
