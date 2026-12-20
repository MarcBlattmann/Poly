//! Visual style classes, class-list parsing, metrics, colors, ints, part sizes,
//! content rectangles, and classic/default fallback styling (`uxtheme.h`, `vssym32.h`;
//! Microsoft Learn, "Parts and States").

use crate::{hresult, theme_size, tmt};

/// Win32 `RECT` layout (`windef.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn width(&self) -> i32 {
        self.right.saturating_sub(self.left)
    }

    pub const fn height(&self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }
}

/// Win32 `SIZE` layout (`windef.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub cx: i32,
    pub cy: i32,
}

/// Win32 `MARGINS` layout (`uxtheme.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Margins {
    pub cx_left_width: i32,
    pub cx_right_width: i32,
    pub cy_top_height: i32,
    pub cy_bottom_height: i32,
}

/// Resolved background colors and border geometry for drawing a theme part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BackgroundStyle {
    /// `COLORREF` (`0x00BBGGRR`).
    pub fill_color: u32,
    /// `COLORREF` (`0x00BBGGRR`).
    pub border_color: u32,
    pub border_size: i32,
    pub text_color: u32,
}

/// Recognized Windows visual style class names (`vsstyle.h` / Learn, "Parts and States").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeClass {
    Button,
    Edit,
    Static,
    ListBox,
    ComboBox,
    ScrollBar,
    Toolbar,
    Status,
    Header,
    ListView,
    TreeView,
    Tab,
    Progress,
    Trackbar,
    Rebar,
    Tooltip,
    Window,
    Menu,
    Spin,
    TaskDialog,
    Custom,
}

/// Pack `(r, g, b)` into a Win32 `COLORREF` (`0x00BBGGRR`).
pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

fn eq_ascii_ignore_case(a: &[u16], b: &str) -> bool {
    let mut bi = b.bytes();
    for &cu in a {
        let Some(bc) = bi.next() else {
            return false;
        };
        if cu > 0x7F {
            return false;
        }
        if !(cu as u8).eq_ignore_ascii_case(&bc) {
            return false;
        }
    }
    bi.next().is_none()
}

fn starts_with_ascii_ignore_case(a: &[u16], prefix: &str) -> bool {
    if a.len() < prefix.len() {
        return false;
    }
    a.iter().zip(prefix.bytes()).all(|(&cu, bc)| cu <= 0x7F && (cu as u8).eq_ignore_ascii_case(&bc))
}

fn match_single_class_with_dark(raw: &[u16]) -> Option<(ThemeClass, bool)> {
    // Strip leading/trailing ASCII spaces.
    let mut s = raw;
    while let Some((&first, rest)) = s.split_first() {
        if first == b' ' as u16 || first == b'\t' as u16 {
            s = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = s.split_last() {
        if last == b' ' as u16 || last == b'\t' as u16 {
            s = rest;
        } else {
            break;
        }
    }
    if s.is_empty() {
        return None;
    }
    let mut dark = false;
    // Strip optional `App::` prefix (e.g. `Explorer::TreeView` -> `TreeView`,
    // `DarkMode_Explorer::ScrollBar` -> (`ScrollBar`, dark=true)).
    let mut i = 0;
    while i + 1 < s.len() {
        if s[i] == b':' as u16 && s[i + 1] == b':' as u16 {
            if starts_with_ascii_ignore_case(&s[..i], "darkmode_") || eq_ascii_ignore_case(&s[..i], "darkmode") {
                dark = true;
            }
            s = &s[i + 2..];
            i = 0;
        } else {
            i += 1;
        }
    }
    if s.is_empty() {
        return None;
    }
    let class = if eq_ascii_ignore_case(s, "button") {
        ThemeClass::Button
    } else if eq_ascii_ignore_case(s, "edit") {
        ThemeClass::Edit
    } else if eq_ascii_ignore_case(s, "static") {
        ThemeClass::Static
    } else if eq_ascii_ignore_case(s, "listbox") {
        ThemeClass::ListBox
    } else if eq_ascii_ignore_case(s, "combobox") {
        ThemeClass::ComboBox
    } else if eq_ascii_ignore_case(s, "scrollbar") {
        ThemeClass::ScrollBar
    } else if eq_ascii_ignore_case(s, "toolbar") {
        ThemeClass::Toolbar
    } else if eq_ascii_ignore_case(s, "status") {
        ThemeClass::Status
    } else if eq_ascii_ignore_case(s, "header") {
        ThemeClass::Header
    } else if eq_ascii_ignore_case(s, "listview") {
        ThemeClass::ListView
    } else if eq_ascii_ignore_case(s, "treeview") {
        ThemeClass::TreeView
    } else if eq_ascii_ignore_case(s, "tab") {
        ThemeClass::Tab
    } else if eq_ascii_ignore_case(s, "progress") {
        ThemeClass::Progress
    } else if eq_ascii_ignore_case(s, "trackbar") {
        ThemeClass::Trackbar
    } else if eq_ascii_ignore_case(s, "rebar") {
        ThemeClass::Rebar
    } else if eq_ascii_ignore_case(s, "tooltip") {
        ThemeClass::Tooltip
    } else if eq_ascii_ignore_case(s, "window") {
        ThemeClass::Window
    } else if eq_ascii_ignore_case(s, "menu") {
        ThemeClass::Menu
    } else if eq_ascii_ignore_case(s, "spin") {
        ThemeClass::Spin
    } else if eq_ascii_ignore_case(s, "taskdialog") {
        ThemeClass::TaskDialog
    } else {
        return None;
    };
    Some((class, dark))
}

/// Parse a semicolon-separated `pszClassList` (`OpenThemeData`, Learn).
/// Returns the first recognized class in the list, or `None` if empty/unknown.
pub fn parse_class_list(class_list: &[u16]) -> Option<ThemeClass> {
    parse_class_list_with_dark(class_list).map(|(c, _)| c)
}

/// Parse a semicolon-separated `pszClassList`, also reporting whether a
/// `DarkMode_*::` prefix requested dark-mode styling.
pub fn parse_class_list_with_dark(class_list: &[u16]) -> Option<(ThemeClass, bool)> {
    class_list.split(|&c| c == b';' as u16).find_map(match_single_class_with_dark)
}

/// Default Windows classic/standard system colors (`COLOR_*`, `winuser.h`).
pub fn default_sys_color(color_id: i32) -> u32 {
    match color_id {
        0 => rgb(0xC8, 0xC8, 0xC8),  // COLOR_SCROLLBAR
        1 => rgb(0x00, 0x78, 0xD7),  // COLOR_BACKGROUND
        2 => rgb(0x99, 0xB4, 0xD1),  // COLOR_ACTIVECAPTION
        3 => rgb(0xBF, 0xCD, 0xDB),  // COLOR_INACTIVECAPTION
        4 => rgb(0xF0, 0xF0, 0xF0),  // COLOR_MENU
        5 => rgb(0xFF, 0xFF, 0xFF),  // COLOR_WINDOW
        6 => rgb(0x64, 0x64, 0x64),  // COLOR_WINDOWFRAME
        7 => rgb(0x00, 0x00, 0x00),  // COLOR_MENUTEXT
        8 => rgb(0x00, 0x00, 0x00),  // COLOR_WINDOWTEXT
        9 => rgb(0x00, 0x00, 0x00),  // COLOR_CAPTIONTEXT
        10 => rgb(0xB4, 0xB4, 0xB4), // COLOR_ACTIVEBORDER
        11 => rgb(0xF4, 0xF7, 0xFC), // COLOR_INACTIVEBORDER
        12 => rgb(0xAB, 0xAB, 0xAB), // COLOR_APPWORKSPACE
        13 => rgb(0x00, 0x78, 0xD7), // COLOR_HIGHLIGHT
        14 => rgb(0xFF, 0xFF, 0xFF), // COLOR_HIGHLIGHTTEXT
        15 => rgb(0xF0, 0xF0, 0xF0), // COLOR_BTNFACE
        16 => rgb(0xA0, 0xA0, 0xA0), // COLOR_BTNSHADOW
        17 => rgb(0x6D, 0x6D, 0x6D), // COLOR_GRAYTEXT
        18 => rgb(0x00, 0x00, 0x00), // COLOR_BTNTEXT
        19 => rgb(0x00, 0x00, 0x00), // COLOR_INACTIVECAPTIONTEXT
        20 => rgb(0xFF, 0xFF, 0xFF), // COLOR_BTNHIGHLIGHT
        21 => rgb(0x69, 0x69, 0x69), // COLOR_3DDKSHADOW
        22 => rgb(0xE3, 0xE3, 0xE3), // COLOR_3DLIGHT
        23 => rgb(0x00, 0x00, 0x00), // COLOR_INFOTEXT
        24 => rgb(0xFF, 0xFF, 0xE1), // COLOR_INFOBK
        26 => rgb(0x00, 0x66, 0xCC), // COLOR_HOTLIGHT
        27 => rgb(0xB9, 0xD1, 0xEA), // COLOR_GRADIENTACTIVECAPTION
        28 => rgb(0xD7, 0xE4, 0xF2), // COLOR_GRADIENTINACTIVECAPTION
        29 => rgb(0x33, 0x99, 0xFF), // COLOR_MENUHILIGHT
        30 => rgb(0xF0, 0xF0, 0xF0), // COLOR_MENUBAR
        _ => 0,
    }
}

/// Content margins for a class/part/state.
pub fn content_margins(class: ThemeClass, part: i32, _state: i32) -> Margins {
    match (class, part) {
        (ThemeClass::Button, 1) => {
            Margins { cx_left_width: 3, cx_right_width: 3, cy_top_height: 3, cy_bottom_height: 3 }
        }
        (ThemeClass::Button, 2 | 3) => {
            Margins { cx_left_width: 0, cx_right_width: 0, cy_top_height: 0, cy_bottom_height: 0 }
        }
        (ThemeClass::Edit, _) | (ThemeClass::ListBox, _) | (ThemeClass::ComboBox, _) => {
            Margins { cx_left_width: 2, cx_right_width: 2, cy_top_height: 2, cy_bottom_height: 2 }
        }
        (ThemeClass::Toolbar, _) => {
            Margins { cx_left_width: 2, cx_right_width: 2, cy_top_height: 2, cy_bottom_height: 2 }
        }
        (ThemeClass::Tab, _) => Margins { cx_left_width: 4, cx_right_width: 4, cy_top_height: 2, cy_bottom_height: 2 },
        (ThemeClass::Progress, _) => {
            Margins { cx_left_width: 1, cx_right_width: 1, cy_top_height: 1, cy_bottom_height: 1 }
        }
        (ThemeClass::Header, _) => {
            Margins { cx_left_width: 3, cx_right_width: 3, cy_top_height: 2, cy_bottom_height: 2 }
        }
        (ThemeClass::Status, _) => {
            Margins { cx_left_width: 2, cx_right_width: 2, cy_top_height: 1, cy_bottom_height: 1 }
        }
        (ThemeClass::Tooltip, _) => {
            Margins { cx_left_width: 4, cx_right_width: 4, cy_top_height: 2, cy_bottom_height: 2 }
        }
        _ => Margins { cx_left_width: 1, cx_right_width: 1, cy_top_height: 1, cy_bottom_height: 1 },
    }
}

/// Compute `GetThemeBackgroundContentRect`.
pub fn content_rect(class: ThemeClass, part: i32, state: i32, bounding: Rect) -> Rect {
    let m = content_margins(class, part, state);
    Rect {
        left: bounding.left.saturating_add(m.cx_left_width),
        top: bounding.top.saturating_add(m.cy_top_height),
        right: bounding.right.saturating_sub(m.cx_right_width),
        bottom: bounding.bottom.saturating_sub(m.cy_bottom_height),
    }
}

/// Compute `GetThemeBackgroundExtent` (inverse of `content_rect`).
pub fn background_extent(class: ThemeClass, part: i32, state: i32, content: Rect) -> Rect {
    let m = content_margins(class, part, state);
    Rect {
        left: content.left.saturating_sub(m.cx_left_width),
        top: content.top.saturating_sub(m.cy_top_height),
        right: content.right.saturating_add(m.cx_right_width),
        bottom: content.bottom.saturating_add(m.cy_bottom_height),
    }
}

/// Compute `GetThemePartSize` for `TS_MIN`, `TS_TRUE`, or `TS_DRAW`.
pub fn part_size(class: ThemeClass, part: i32, state: i32, rect: Option<Rect>, size_kind: i32) -> Size {
    let (base_cx, base_cy) = match (class, part) {
        (ThemeClass::Button, 2 | 3) => (13, 13), // radio / checkbox glyph
        (ThemeClass::Button, 1) => (75, 23),     // pushbutton
        (ThemeClass::ScrollBar, 1) => (17, 17),  // arrow button
        (ThemeClass::ScrollBar, 2 | 3 | 8 | 9) => (17, 17),
        (ThemeClass::Header, 1) => (40, 24),
        (ThemeClass::ListView, 1) => (16, 16),
        (ThemeClass::TreeView, 2 | 4) => (16, 16), // glyph
        (ThemeClass::Progress, 1 | 2) => (10, 15),
        (ThemeClass::Progress, 3 | 4) => (8, 13),
        (ThemeClass::Trackbar, 3 | 6) => (11, 21), // thumb
        (ThemeClass::ComboBox, 1 | 6) => (17, 21), // drop-down button
        (ThemeClass::Spin, _) => (15, 11),
        (ThemeClass::Menu, 11) => (16, 16), // popup check
        (ThemeClass::Toolbar, 1..=3) => (22, 22),
        (ThemeClass::Status, 3) => (16, 16), // gripper
        (ThemeClass::Tab, _) => (40, 22),
        _ => (16, 16),
    };
    let _ = state;
    match size_kind {
        theme_size::TS_MIN => Size { cx: base_cx.min(13), cy: base_cy.min(13) },
        theme_size::TS_TRUE => Size { cx: base_cx, cy: base_cy },
        _ => {
            // TS_DRAW: if caller supplied a rect, honor it; otherwise return true size.
            match rect {
                Some(r) if r.width() > 0 && r.height() > 0 => Size { cx: r.width(), cy: r.height() },
                _ => Size { cx: base_cx, cy: base_cy },
            }
        }
    }
}

/// Resolve background fill, border, and text colors for a class/part/state.
pub fn background_style(class: ThemeClass, part: i32, state: i32) -> BackgroundStyle {
    let btn_face = default_sys_color(15);
    let win_bg = default_sys_color(5);
    let win_text = default_sys_color(8);
    let border = default_sys_color(16);
    let highlight = default_sys_color(13);
    let hot_bg = rgb(0xE5, 0xF1, 0xFB);
    let pressed_bg = rgb(0xCC, 0xE4, 0xF7);
    let disabled_text = default_sys_color(17);

    match class {
        ThemeClass::Button => match (part, state) {
            (1, 2) => {
                BackgroundStyle { fill_color: hot_bg, border_color: highlight, border_size: 1, text_color: win_text }
            }
            (1, 3) => BackgroundStyle {
                fill_color: pressed_bg,
                border_color: rgb(0x00, 0x54, 0x99),
                border_size: 1,
                text_color: win_text,
            },
            (1, 4) => BackgroundStyle {
                fill_color: rgb(0xCC, 0xCC, 0xCC),
                border_color: rgb(0xBF, 0xBF, 0xBF),
                border_size: 1,
                text_color: disabled_text,
            },
            (1, 5) => BackgroundStyle {
                fill_color: rgb(0xE1, 0xE1, 0xE1),
                border_color: highlight,
                border_size: 2,
                text_color: win_text,
            },
            _ => BackgroundStyle {
                fill_color: rgb(0xE1, 0xE1, 0xE1),
                border_color: rgb(0xAD, 0xAD, 0xAD),
                border_size: 1,
                text_color: win_text,
            },
        },
        ThemeClass::Edit | ThemeClass::ListBox => {
            BackgroundStyle { fill_color: win_bg, border_color: border, border_size: 1, text_color: win_text }
        }
        ThemeClass::Progress => match part {
            3 | 4 => BackgroundStyle {
                fill_color: rgb(0x06, 0xB0, 0x25),
                border_color: rgb(0x06, 0xB0, 0x25),
                border_size: 0,
                text_color: win_text,
            },
            _ => BackgroundStyle {
                fill_color: rgb(0xE6, 0xE6, 0xE6),
                border_color: rgb(0xBC, 0xBC, 0xBC),
                border_size: 1,
                text_color: win_text,
            },
        },
        ThemeClass::ListView | ThemeClass::TreeView => match state {
            2 | 3 | 6 => BackgroundStyle {
                fill_color: rgb(0xCD, 0xE8, 0xFF),
                border_color: rgb(0x99, 0xD1, 0xFF),
                border_size: 1,
                text_color: win_text,
            },
            _ => BackgroundStyle { fill_color: win_bg, border_color: border, border_size: 0, text_color: win_text },
        },
        ThemeClass::Toolbar => match state {
            2 => BackgroundStyle {
                fill_color: hot_bg,
                border_color: rgb(0x00, 0x78, 0xD7),
                border_size: 1,
                text_color: win_text,
            },
            3 | 5 | 6 => BackgroundStyle {
                fill_color: pressed_bg,
                border_color: rgb(0x00, 0x54, 0x99),
                border_size: 1,
                text_color: win_text,
            },
            _ => BackgroundStyle { fill_color: btn_face, border_color: btn_face, border_size: 0, text_color: win_text },
        },
        ThemeClass::Tooltip => BackgroundStyle {
            fill_color: default_sys_color(24),
            border_color: border,
            border_size: 1,
            text_color: default_sys_color(23),
        },
        ThemeClass::Header => match state {
            2 => BackgroundStyle {
                fill_color: rgb(0xD9, 0xEB, 0xF9),
                border_color: rgb(0xD9, 0xD9, 0xD9),
                border_size: 1,
                text_color: win_text,
            },
            3 => BackgroundStyle {
                fill_color: rgb(0xBC, 0xDC, 0xF4),
                border_color: rgb(0xBC, 0xDC, 0xF4),
                border_size: 1,
                text_color: win_text,
            },
            _ => BackgroundStyle {
                fill_color: win_bg,
                border_color: rgb(0xE5, 0xE5, 0xE5),
                border_size: 1,
                text_color: win_text,
            },
        },
        _ => BackgroundStyle { fill_color: btn_face, border_color: border, border_size: 1, text_color: win_text },
    }
}

/// Implement `GetThemeColor`.
pub fn color(class: ThemeClass, part: i32, state: i32, prop_id: i32) -> Result<u32, u32> {
    let bg = background_style(class, part, state);
    match prop_id {
        tmt::FILLCOLOR | tmt::FILLCOLORHINT | tmt::GRADIENTCOLOR1 | tmt::GRADIENTCOLOR2 => Ok(bg.fill_color),
        tmt::BORDERCOLOR | tmt::BORDERCOLORHINT => Ok(bg.border_color),
        tmt::TEXTCOLOR => Ok(bg.text_color),
        tmt::EDGELIGHTCOLOR => Ok(default_sys_color(22)),
        tmt::EDGEHIGHLIGHTCOLOR => Ok(default_sys_color(20)),
        tmt::EDGESHADOWCOLOR => Ok(default_sys_color(16)),
        tmt::EDGEDKSHADOWCOLOR => Ok(default_sys_color(21)),
        tmt::EDGEFILLCOLOR => Ok(default_sys_color(15)),
        tmt::HOTTRACKING => Ok(default_sys_color(26)),
        tmt::ACCENTCOLORHINT => Ok(default_sys_color(13)),
        tmt::GLOWCOLOR => Ok(rgb(0xFF, 0xFF, 0xFF)),
        tmt::TEXTSHADOWCOLOR => Ok(default_sys_color(16)),
        tmt::TEXTBORDERCOLOR => Ok(bg.border_color),
        _ => Err(hresult::E_NOTFOUND),
    }
}

/// Implement `GetThemeInt`.
pub fn int_prop(class: ThemeClass, part: i32, state: i32, prop_id: i32) -> Result<i32, u32> {
    let bg = background_style(class, part, state);
    match prop_id {
        tmt::BORDERSIZE => Ok(bg.border_size),
        tmt::ROUNDCORNERWIDTH | tmt::ROUNDCORNERHEIGHT => match class {
            ThemeClass::Button | ThemeClass::Edit | ThemeClass::Toolbar => Ok(2),
            _ => Ok(0),
        },
        tmt::GRADIENTRATIO1 => Ok(255),
        tmt::GLYPHFONTSIZE => Ok(9),
        _ => Err(hresult::E_NOTFOUND),
    }
}

/// Implement `GetThemeMetric`.
pub fn metric(class: ThemeClass, part: i32, state: i32, prop_id: i32) -> Result<i32, u32> {
    match prop_id {
        tmt::WIDTH => Ok(part_size(class, part, state, None, theme_size::TS_TRUE).cx),
        tmt::HEIGHT => Ok(part_size(class, part, state, None, theme_size::TS_TRUE).cy),
        tmt::BORDERSIZE | tmt::ROUNDCORNERWIDTH | tmt::ROUNDCORNERHEIGHT => int_prop(class, part, state, prop_id),
        _ => Err(hresult::E_NOTFOUND),
    }
}

/// Scale a 96-DPI pixel metric to `dpi` (rounded half-up).
pub fn scale_for_dpi(px: i32, dpi: u32) -> i32 {
    if dpi == 0 || dpi == 96 {
        return px;
    }
    let num = i64::from(px) * i64::from(dpi);
    let rounded = if num >= 0 { (num + 48) / 96 } else { (num - 48) / 96 };
    rounded.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Intersect two rectangles, returning `None` if the result is empty.
pub fn clip_rect(a: Rect, b: Rect) -> Option<Rect> {
    let r = Rect {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    (r.width() > 0 && r.height() > 0).then_some(r)
}

/// Subset of `DTTOPTS` fields (`uxtheme.h`) used by `DrawThemeTextEx`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawTextOptions {
    pub flags: u32,
    pub text_color: Option<u32>,
    pub calc_rect: bool,
}

/// `DTT_TEXTCOLOR` / `DTT_CALCRECT` (`uxtheme.h`).
const DTT_TEXTCOLOR: u32 = 0x0000_0001;
const DTT_CALCRECT: u32 = 0x0000_0200;

/// Parse a `DTTOPTS` buffer (`dwSize` at 0, `dwFlags` at 4, `crText` at 8).
pub fn parse_dttopts(bytes: &[u8]) -> Option<DrawTextOptions> {
    if bytes.len() < 12 {
        return None;
    }
    let size = u32::from_le_bytes(bytes[0..4].try_into().ok()?);
    if size < 12 {
        return None;
    }
    let flags = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    let cr_text = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
    Some(DrawTextOptions {
        flags,
        text_color: (flags & DTT_TEXTCOLOR != 0).then_some(cr_text),
        calc_rect: flags & DTT_CALCRECT != 0,
    })
}

/// Default Windows classic/standard system colors (`COLOR_*`, `winuser.h`),
/// with dark-mode counterparts when `dark` is true.
pub fn default_sys_color_themed(color_id: i32, dark: bool) -> u32 {
    if !dark {
        return default_sys_color(color_id);
    }
    match color_id {
        0 => rgb(0x2D, 0x2D, 0x2D),  // COLOR_SCROLLBAR
        1 => rgb(0x1E, 0x1E, 0x1E),  // COLOR_BACKGROUND
        2 => rgb(0x2D, 0x2D, 0x30),  // COLOR_ACTIVECAPTION
        3 => rgb(0x25, 0x25, 0x26),  // COLOR_INACTIVECAPTION
        4 => rgb(0x2B, 0x2B, 0x2B),  // COLOR_MENU
        5 => rgb(0x20, 0x20, 0x20),  // COLOR_WINDOW
        6 => rgb(0x3F, 0x3F, 0x46),  // COLOR_WINDOWFRAME
        7 => rgb(0xF1, 0xF1, 0xF1),  // COLOR_MENUTEXT
        8 => rgb(0xF1, 0xF1, 0xF1),  // COLOR_WINDOWTEXT
        9 => rgb(0xFF, 0xFF, 0xFF),  // COLOR_CAPTIONTEXT
        10 => rgb(0x3F, 0x3F, 0x46), // COLOR_ACTIVEBORDER
        11 => rgb(0x2D, 0x2D, 0x30), // COLOR_INACTIVEBORDER
        12 => rgb(0x1E, 0x1E, 0x1E), // COLOR_APPWORKSPACE
        13 => rgb(0x00, 0x78, 0xD7), // COLOR_HIGHLIGHT
        14 => rgb(0xFF, 0xFF, 0xFF), // COLOR_HIGHLIGHTTEXT
        15 => rgb(0x33, 0x33, 0x33), // COLOR_BTNFACE
        16 => rgb(0x45, 0x45, 0x45), // COLOR_BTNSHADOW
        17 => rgb(0x88, 0x88, 0x88), // COLOR_GRAYTEXT
        18 => rgb(0xF1, 0xF1, 0xF1), // COLOR_BTNTEXT
        19 => rgb(0xAA, 0xAA, 0xAA), // COLOR_INACTIVECAPTIONTEXT
        20 => rgb(0x50, 0x50, 0x50), // COLOR_BTNHIGHLIGHT
        21 => rgb(0x18, 0x18, 0x18), // COLOR_3DDKSHADOW
        22 => rgb(0x40, 0x40, 0x40), // COLOR_3DLIGHT
        23 => rgb(0xF1, 0xF1, 0xF1), // COLOR_INFOTEXT
        24 => rgb(0x2B, 0x2B, 0x2B), // COLOR_INFOBK
        26 => rgb(0x4C, 0xC2, 0xFF), // COLOR_HOTLIGHT
        29 => rgb(0x00, 0x67, 0xC0), // COLOR_MENUHILIGHT
        30 => rgb(0x25, 0x25, 0x26), // COLOR_MENUBAR
        _ => default_sys_color(color_id),
    }
}

/// Content margins scaled for `dpi`.
pub fn content_margins_for_dpi(class: ThemeClass, part: i32, state: i32, dpi: u32) -> Margins {
    let m = content_margins(class, part, state);
    Margins {
        cx_left_width: scale_for_dpi(m.cx_left_width, dpi),
        cx_right_width: scale_for_dpi(m.cx_right_width, dpi),
        cy_top_height: scale_for_dpi(m.cy_top_height, dpi),
        cy_bottom_height: scale_for_dpi(m.cy_bottom_height, dpi),
    }
}

/// Compute `GetThemePartSize` scaled for `dpi`.
pub fn part_size_for_dpi(
    class: ThemeClass,
    part: i32,
    state: i32,
    rect: Option<Rect>,
    size_kind: i32,
    dpi: u32,
) -> Size {
    let s = part_size(class, part, state, rect, size_kind);
    if size_kind == theme_size::TS_DRAW && rect.is_some_and(|r| r.width() > 0 && r.height() > 0) {
        return s;
    }
    Size { cx: scale_for_dpi(s.cx, dpi), cy: scale_for_dpi(s.cy, dpi) }
}

/// Resolve background style for light or dark mode.
pub fn background_style_themed(class: ThemeClass, part: i32, state: i32, dark: bool) -> BackgroundStyle {
    if !dark {
        return background_style(class, part, state);
    }
    let btn_face = default_sys_color_themed(15, true);
    let win_bg = default_sys_color_themed(5, true);
    let win_text = default_sys_color_themed(8, true);
    let border = rgb(0x55, 0x55, 0x55);
    let highlight = default_sys_color_themed(13, true);
    let disabled_text = default_sys_color_themed(17, true);
    match class {
        ThemeClass::Button => match (part, state) {
            (1, 2) => BackgroundStyle {
                fill_color: rgb(0x45, 0x45, 0x45),
                border_color: highlight,
                border_size: 1,
                text_color: win_text,
            },
            (1, 3) => BackgroundStyle {
                fill_color: rgb(0x28, 0x28, 0x28),
                border_color: highlight,
                border_size: 1,
                text_color: win_text,
            },
            (1, 4) => BackgroundStyle {
                fill_color: rgb(0x2A, 0x2A, 0x2A),
                border_color: rgb(0x3D, 0x3D, 0x3D),
                border_size: 1,
                text_color: disabled_text,
            },
            _ => BackgroundStyle { fill_color: btn_face, border_color: border, border_size: 1, text_color: win_text },
        },
        ThemeClass::Edit | ThemeClass::ListBox | ThemeClass::ListView | ThemeClass::TreeView => match state {
            2 | 3 | 6 => BackgroundStyle {
                fill_color: rgb(0x09, 0x47, 0x71),
                border_color: highlight,
                border_size: 1,
                text_color: win_text,
            },
            _ => BackgroundStyle { fill_color: win_bg, border_color: border, border_size: 1, text_color: win_text },
        },
        ThemeClass::Tooltip => BackgroundStyle {
            fill_color: default_sys_color_themed(24, true),
            border_color: border,
            border_size: 1,
            text_color: default_sys_color_themed(23, true),
        },
        _ => BackgroundStyle { fill_color: btn_face, border_color: border, border_size: 1, text_color: win_text },
    }
}

/// Implement `GetThemeColor` for light or dark mode.
pub fn color_themed(class: ThemeClass, part: i32, state: i32, prop_id: i32, dark: bool) -> Result<u32, u32> {
    if !dark {
        return color(class, part, state, prop_id);
    }
    let bg = background_style_themed(class, part, state, true);
    match prop_id {
        tmt::FILLCOLOR | tmt::FILLCOLORHINT | tmt::GRADIENTCOLOR1 | tmt::GRADIENTCOLOR2 => Ok(bg.fill_color),
        tmt::BORDERCOLOR | tmt::BORDERCOLORHINT => Ok(bg.border_color),
        tmt::TEXTCOLOR => Ok(bg.text_color),
        tmt::EDGELIGHTCOLOR => Ok(default_sys_color_themed(22, true)),
        tmt::EDGEHIGHLIGHTCOLOR => Ok(default_sys_color_themed(20, true)),
        tmt::EDGESHADOWCOLOR => Ok(default_sys_color_themed(16, true)),
        tmt::EDGEDKSHADOWCOLOR => Ok(default_sys_color_themed(21, true)),
        tmt::EDGEFILLCOLOR => Ok(default_sys_color_themed(15, true)),
        tmt::HOTTRACKING => Ok(default_sys_color_themed(26, true)),
        tmt::ACCENTCOLORHINT => Ok(default_sys_color_themed(13, true)),
        tmt::GLOWCOLOR => Ok(rgb(0x4C, 0xC2, 0xFF)),
        tmt::TEXTSHADOWCOLOR => Ok(rgb(0x00, 0x00, 0x00)),
        tmt::TEXTBORDERCOLOR => Ok(bg.border_color),
        _ => Err(hresult::E_NOTFOUND),
    }
}

/// Implement `IsThemePartDefined`.
pub fn part_defined(_class: ThemeClass, part: i32, state: i32) -> bool {
    part >= 1 && state >= 0
}

/// Implement `IsThemeBackgroundPartiallyTransparent`.
pub fn is_partially_transparent(class: ThemeClass, part: i32, _state: i32) -> bool {
    matches!((class, part), (ThemeClass::Button, 2 | 3) | (ThemeClass::TreeView, 2 | 4) | (ThemeClass::Status, 3))
}
