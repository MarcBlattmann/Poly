//! Toolbar (`ToolbarWindow32`) state, layout, buttons, strings, and click rules
//! (`specs/windows/comctl32.dll/ToolbarWindow32.yaml`, `CreateToolbarEx.yaml`; `commctrl.h`).

use alloc::vec::Vec;

/// Button state flags (`commctrl.h`).
pub const TBSTATE_CHECKED: u8 = 0x01;
pub const TBSTATE_PRESSED: u8 = 0x02;
pub const TBSTATE_ENABLED: u8 = 0x04;
pub const TBSTATE_HIDDEN: u8 = 0x08;
pub const TBSTATE_INDETERMINATE: u8 = 0x10;

/// Button style flags (`commctrl.h`).
pub const TBSTYLE_BUTTON: u8 = 0x00;
pub const TBSTYLE_SEP: u8 = 0x01;
pub const TBSTYLE_CHECK: u8 = 0x02;
pub const TBSTYLE_GROUP: u8 = 0x04;
pub const TBSTYLE_CHECKGROUP: u8 = TBSTYLE_GROUP | TBSTYLE_CHECK;

/// Toolbar window style mask for `TB_SETSTYLE` / `TB_GETSTYLE` (low 16 bits minus CCS_?).
/// Observed on oracle: `TBSTYLE_FLAT | TBSTYLE_TOOLTIPS` -> `0x900`.
pub const TBSTYLE_MASK: u32 = 0x0000_FFFF;

/// Default separator width (pixels), stored in `iBitmap` for `TBSTYLE_SEP` buttons.
pub const DEFAULT_SEP_WIDTH: i32 = 8;
/// Default padding returned by `TB_GETPADDING`: `(7, 6)` -> `0x0006_0007`.
pub const DEFAULT_PAD_X: i32 = 7;
pub const DEFAULT_PAD_Y: i32 = 6;
/// Default bitmap size (16 x 15).
pub const DEFAULT_BMP_W: i32 = 16;
pub const DEFAULT_BMP_H: i32 = 15;
/// Default button size (23 x 22 -> `0x0016_0017`).
pub const DEFAULT_BTN_W: i32 = DEFAULT_BMP_W + DEFAULT_PAD_X;
pub const DEFAULT_BTN_H: i32 = DEFAULT_BMP_H + DEFAULT_PAD_Y + 1;
/// Top offset of buttons when flat/default height 28 is taller than button height.
pub const DEFAULT_TOP_OFFSET: i32 = 2;

/// One button in a toolbar (`TBBUTTON` fields).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TbButton {
    pub bitmap: i32,
    pub command: i32,
    pub state: u8,
    pub style: u8,
    pub data: usize,
    pub string: isize,
}

/// What clicking a toolbar button tells the control shim to send to the parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolbarClick {
    /// Whether a button was hit (`Some((index, command, enabled))`).
    pub hit: Option<(usize, i32, bool)>,
    /// Whether `WM_COMMAND` should be sent (hit an enabled non-separator button).
    pub send_command: bool,
}

/// The toolbar control (`ToolbarWindow32`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toolbar {
    pub buttons: Vec<TbButton>,
    pub strings: Vec<Vec<u16>>,
    pub struct_size: u32,
    pub btn_w: i32,
    pub btn_h: i32,
    pub bmp_w: i32,
    pub bmp_h: i32,
    pub pad_x: i32,
    pub pad_y: i32,
    pub bitmap_count: i32,
    pub image_list: u64,
    pub hot_image_list: u64,
    pub disabled_image_list: u64,
    pub style: u32,
    pub ext_style: u32,
    pub rows: i32,
    pub top_offset: i32,
}

impl Default for Toolbar {
    fn default() -> Self {
        Toolbar {
            buttons: Vec::new(),
            strings: Vec::new(),
            struct_size: 0,
            btn_w: DEFAULT_BTN_W,
            btn_h: DEFAULT_BTN_H,
            bmp_w: DEFAULT_BMP_W,
            bmp_h: DEFAULT_BMP_H,
            pad_x: DEFAULT_PAD_X,
            pad_y: DEFAULT_PAD_Y,
            bitmap_count: 0,
            image_list: 0,
            hot_image_list: 0,
            disabled_image_list: 0,
            style: 0,
            ext_style: 0,
            rows: 1,
            top_offset: DEFAULT_TOP_OFFSET,
        }
    }
}

impl Toolbar {
    /// Normalizes a button on insertion: separators store their width in `bitmap` (default 8)
    /// and have command 0 unless specified otherwise.
    fn normalize(mut b: TbButton) -> TbButton {
        if b.style & TBSTYLE_SEP != 0 && b.bitmap <= 0 {
            b.bitmap = DEFAULT_SEP_WIDTH;
        }
        b
    }

    /// `TB_ADDBUTTONS`: appends buttons.
    pub fn add_buttons(&mut self, btns: &[TbButton]) {
        for b in btns {
            self.buttons.push(Self::normalize(b.clone()));
        }
    }

    /// `TB_INSERTBUTTON`: inserts at `index`; negative or past-the-end appends.
    pub fn insert_button(&mut self, index: i32, btn: TbButton) -> bool {
        let b = Self::normalize(btn);
        if index < 0 || index as usize >= self.buttons.len() {
            self.buttons.push(b);
        } else {
            self.buttons.insert(index as usize, b);
        }
        true
    }

    /// `TB_DELETEBUTTON`: removes the button at `index`.
    pub fn delete_button(&mut self, index: i32) -> bool {
        let Ok(i) = usize::try_from(index) else { return false };
        if i >= self.buttons.len() {
            return false;
        }
        self.buttons.remove(i);
        true
    }

    /// `TB_GETBUTTON`.
    pub fn button(&self, index: usize) -> Option<&TbButton> {
        self.buttons.get(index)
    }

    /// `TB_COMMANDTOINDEX`: index of the first button with `command`, or -1.
    pub fn command_to_index(&self, command: i32) -> i32 {
        self.buttons.iter().position(|b| b.command == command).map_or(-1, |i| i as i32)
    }

    /// `TB_GETBUTTONSIZE`: `MAKELONG(width, height)` (`width` low word, `height` high word).
    pub fn button_size(&self) -> u32 {
        (self.btn_w as u32 & 0xFFFF) | ((self.btn_h as u32 & 0xFFFF) << 16)
    }

    /// `TB_GETPADDING`: `MAKELONG(pad_x, pad_y)`.
    pub fn padding(&self) -> u32 {
        (self.pad_x as u32 & 0xFFFF) | ((self.pad_y as u32 & 0xFFFF) << 16)
    }

    /// `TB_SETPADDING`: returns old padding.
    pub fn set_padding(&mut self, pad_x: i32, pad_y: i32) -> u32 {
        let old = self.padding();
        self.pad_x = pad_x;
        self.pad_y = pad_y;
        old
    }

    /// `TB_SETBUTTONSIZE`: updates button dimensions (matches oracle: `30, 28` -> `0x1c001e`).
    pub fn set_button_size(&mut self, w: i32, h: i32) -> bool {
        if w <= 0 || h <= 0 {
            return false;
        }
        self.btn_w = w;
        self.btn_h = h;
        true
    }

    /// `TB_SETBITMAPSIZE`: updates bitmap dimensions and recomputes button size as
    /// `(bmp_w + pad_x, bmp_h + pad_y)`.
    pub fn set_bitmap_size(&mut self, w: i32, h: i32) -> bool {
        if w <= 0 || h <= 0 {
            return false;
        }
        self.bmp_w = w;
        self.bmp_h = h;
        self.btn_w = w + self.pad_x;
        self.btn_h = h + self.pad_y;
        true
    }

    /// Applies `CreateToolbarEx` `dxButton`/`dyButton` and `dxBitmap`/`dyBitmap` rules:
    /// observed on oracle:
    /// - `16x15` buttons and bitmaps -> `btn_w = 23, btn_h = 21` (`0x150017`), `top_offset = 2`
    /// - `24x22` buttons and bitmaps -> `btn_w = 31, btn_h = 28` (`0x1c001f`), `top_offset = 0`
    /// - `0x0` -> defaults (`23x22`, `0x160017`, `top_offset = 2`).
    pub fn apply_create_sizes(&mut self, dx_btn: i32, dy_btn: i32, dx_bmp: i32, dy_bmp: i32) {
        if dx_bmp > 0 && dy_bmp > 0 {
            self.bmp_w = dx_bmp;
            self.bmp_h = dy_bmp;
        }
        if dx_btn > 0 && dy_btn > 0 {
            self.btn_w = dx_btn + self.pad_x;
            self.btn_h = dy_btn + self.pad_y;
            self.top_offset = if self.btn_h >= 28 { 0 } else { DEFAULT_TOP_OFFSET };
        }
    }

    /// `TB_GETITEMRECT(index)`: `[left, top, right, bottom]`; `None` for hidden or invalid button.
    pub fn item_rect(&self, index: usize) -> Option<[i32; 4]> {
        let target = self.buttons.get(index)?;
        if target.state & TBSTATE_HIDDEN != 0 {
            return None;
        }
        let mut x = 0i32;
        for (i, b) in self.buttons.iter().enumerate() {
            if b.state & TBSTATE_HIDDEN != 0 {
                continue;
            }
            let w = if b.style & TBSTYLE_SEP != 0 { b.bitmap.max(DEFAULT_SEP_WIDTH) } else { self.btn_w };
            if i == index {
                return Some([x, self.top_offset, x + w, self.top_offset + self.btn_h]);
            }
            x += w;
        }
        None
    }

    /// `TB_GETMAXSIZE`: total `(width, height)` of all visible buttons.
    pub fn max_size(&self) -> (i32, i32) {
        let mut w = 0i32;
        let mut any = false;
        for b in &self.buttons {
            if b.state & TBSTATE_HIDDEN != 0 {
                continue;
            }
            any = true;
            w += if b.style & TBSTYLE_SEP != 0 { b.bitmap.max(DEFAULT_SEP_WIDTH) } else { self.btn_w };
        }
        (w, if any { self.btn_h } else { 0 })
    }

    /// `TB_HITTEST(x, y)`: index of the visible button containing `(x, y)`, or negative
    /// (-(buttons.len() as i32) or -1) when outside all buttons.
    pub fn hit_test(&self, x: i32, y: i32) -> i32 {
        for i in 0..self.buttons.len() {
            if let Some(r) = self.item_rect(i)
                && x >= r[0]
                && x < r[2]
                && y >= r[1]
                && y < r[3]
            {
                return i as i32;
            }
        }
        -(self.buttons.len() as i32).max(1)
    }

    /// `TB_ADDBITMAP`: adds `count` images, returning the index of the first new image.
    pub fn add_bitmap_count(&mut self, count: i32) -> i32 {
        let start = self.bitmap_count;
        if count > 0 {
            self.bitmap_count = self.bitmap_count.saturating_add(count);
        }
        start
    }

    /// `TB_GETSTATE`: returns the button's state byte, or -1 if unknown command id.
    pub fn get_state(&self, command: i32) -> i32 {
        let idx = self.command_to_index(command);
        if idx < 0 { -1 } else { i32::from(self.buttons[idx as usize].state) }
    }

    /// `TB_SETSTATE`: replaces the entire state byte for `command`.
    pub fn set_state(&mut self, command: i32, state: u8) -> bool {
        let idx = self.command_to_index(command);
        if idx < 0 {
            return false;
        }
        self.buttons[idx as usize].state = state;
        true
    }

    /// `TB_ENABLEBUTTON` / `TB_CHECKBUTTON` / `TB_PRESSBUTTON` / `TB_HIDEBUTTON` /
    /// `TB_INDETERMINATE`: sets or clears a single state flag.
    pub fn set_flag(&mut self, command: i32, flag: u8, on: bool) -> bool {
        let idx = self.command_to_index(command);
        if idx < 0 {
            return false;
        }
        let s = &mut self.buttons[idx as usize].state;
        if on {
            *s |= flag;
        } else {
            *s &= !flag;
        }
        true
    }

    /// `TB_ISBUTTON*`: returns `-1` for unknown id, `flag` if set, `0` otherwise.
    pub fn is_flag(&self, command: i32, flag: u8) -> i32 {
        let idx = self.command_to_index(command);
        if idx < 0 {
            -1
        } else if self.buttons[idx as usize].state & flag != 0 {
            i32::from(flag)
        } else {
            0
        }
    }

    /// `TB_ADDSTRINGW`: appends a batch of strings (already split on NUL), returning the index
    /// of the first new string.
    pub fn add_strings(&mut self, list: &[Vec<u16>]) -> i32 {
        let first = self.strings.len() as i32;
        for s in list {
            self.strings.push(s.clone());
        }
        first
    }

    /// `TB_GETBUTTONTEXTW`: returns the string referenced by `command`'s `iString` field.
    pub fn button_text(&self, command: i32) -> Option<&[u16]> {
        let idx = self.command_to_index(command);
        if idx < 0 {
            return None;
        }
        let str_idx = self.buttons[idx as usize].string;
        if str_idx < 0 {
            return None;
        }
        self.strings.get(str_idx as usize).map(|s| s.as_slice())
    }

    /// Handles a complete button click (down + up at `(x, y)`), applying `TBSTYLE_CHECK` and
    /// `TBSTYLE_CHECKGROUP` state updates.
    pub fn click(&mut self, x: i32, y: i32) -> ToolbarClick {
        let idx = self.hit_test(x, y);
        if idx < 0 {
            return ToolbarClick { hit: None, send_command: false };
        }
        let i = idx as usize;
        let cmd = self.buttons[i].command;
        let style = self.buttons[i].style;
        let enabled = self.buttons[i].state & TBSTATE_ENABLED != 0;
        let is_sep = style & TBSTYLE_SEP != 0;
        if enabled && !is_sep {
            if style & TBSTYLE_CHECKGROUP == TBSTYLE_CHECKGROUP {
                // Walk backwards and forwards within the contiguous group.
                let mut start = i;
                while start > 0 && (self.buttons[start - 1].style & TBSTYLE_GROUP != 0) {
                    start -= 1;
                }
                let mut end = i + 1;
                while end < self.buttons.len() && (self.buttons[end].style & TBSTYLE_GROUP != 0) {
                    end += 1;
                }
                for (j, b) in self.buttons.iter_mut().enumerate().take(end).skip(start) {
                    if j == i {
                        b.state |= TBSTATE_CHECKED;
                    } else {
                        b.state &= !TBSTATE_CHECKED;
                    }
                }
            } else if style & TBSTYLE_CHECK != 0 {
                self.buttons[i].state ^= TBSTATE_CHECKED;
            }
        }
        ToolbarClick { hit: Some((i, cmd, enabled)), send_command: enabled && !is_sep }
    }

    /// Computes the creation style for `CreateToolbarEx`: adds `CCS_TOP` (1) only when no
    /// `CCS_` position (`style & 3 == 0`) is given, and ensures `WS_CHILD`.
    pub fn create_style(style: u32) -> u32 {
        let mut s = style | super::class::WS_CHILD;
        if s & 0x3 == 0 {
            s |= super::class::CCS_TOP;
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn btn(bitmap: i32, command: i32, state: u8, style: u8) -> TbButton {
        TbButton { bitmap, command, state, style, data: 0, string: 0 }
    }

    #[test]
    fn buttons_rects_and_sizes_match_oracle() {
        let mut tb = Toolbar::default();
        assert_eq!(tb.button_size(), 0x16_0017);
        assert_eq!(tb.padding(), 0x06_0007);
        assert_eq!(tb.add_bitmap_count(3), 0);
        assert_eq!(tb.add_bitmap_count(2), 3);

        tb.add_buttons(&[
            btn(0, 101, TBSTATE_ENABLED, TBSTYLE_BUTTON),
            btn(0, 0, 0, TBSTYLE_SEP),
            btn(1, 102, TBSTATE_ENABLED, TBSTYLE_CHECK),
            btn(2, 103, TBSTATE_ENABLED | TBSTATE_CHECKED, TBSTYLE_CHECK),
            btn(3, 104, TBSTATE_ENABLED | TBSTATE_HIDDEN, TBSTYLE_BUTTON),
            btn(4, 105, 0, TBSTYLE_BUTTON),
        ]);
        assert_eq!(tb.buttons.len(), 6);
        assert_eq!(tb.button(1).unwrap().bitmap, 8);
        assert_eq!(tb.command_to_index(101), 0);
        assert_eq!(tb.command_to_index(102), 2);
        assert_eq!(tb.command_to_index(0), 1);
        assert_eq!(tb.command_to_index(999), -1);

        assert_eq!(tb.item_rect(0), Some([0, 2, 23, 24]));
        assert_eq!(tb.item_rect(1), Some([23, 2, 31, 24]));
        assert_eq!(tb.item_rect(2), Some([31, 2, 54, 24]));
        assert_eq!(tb.item_rect(3), Some([54, 2, 77, 24]));
        assert_eq!(tb.item_rect(4), None);
        assert_eq!(tb.item_rect(5), Some([77, 2, 100, 24]));
        assert_eq!(tb.max_size(), (100, 22));

        assert!(tb.set_button_size(30, 28));
        assert_eq!(tb.button_size(), 0x1c_001e);
        assert_eq!(tb.item_rect(1), Some([30, 2, 38, 30]));
        assert!(tb.set_bitmap_size(20, 18));
        assert_eq!(tb.button_size(), 0x18_001b);
    }

    #[test]
    fn create_sizes_and_styles() {
        let mut tb = Toolbar::default();
        tb.apply_create_sizes(16, 15, 16, 15);
        assert_eq!(tb.button_size(), 0x15_0017);
        assert_eq!(tb.top_offset, 2);

        let mut tb2 = Toolbar::default();
        tb2.apply_create_sizes(24, 22, 24, 22);
        assert_eq!(tb2.button_size(), 0x1c_001f);
        assert_eq!(tb2.top_offset, 0);

        assert_eq!(Toolbar::create_style(0), 0x4000_0001);
        assert_eq!(Toolbar::create_style(0x5000_0803), 0x5000_0803);
    }

    #[test]
    fn states_hittest_strings_and_click_groups() {
        let mut tb = Toolbar::default();
        tb.add_buttons(&[
            btn(0, 1, TBSTATE_ENABLED, TBSTYLE_CHECK),
            btn(1, 2, TBSTATE_ENABLED, TBSTYLE_CHECKGROUP),
            btn(2, 3, TBSTATE_ENABLED, TBSTYLE_CHECKGROUP),
            btn(3, 4, 0, TBSTYLE_BUTTON),
        ]);
        assert_eq!(tb.get_state(1), 4);
        assert_eq!(tb.get_state(99), -1);
        assert_eq!(tb.is_flag(99, TBSTATE_ENABLED), -1);
        assert!(tb.set_state(4, 0xFF));
        assert_eq!(tb.get_state(4), 0xFF);
        assert!(tb.set_flag(4, 0xFF, false));

        assert_eq!(tb.hit_test(10, 10), 0);
        assert_eq!(tb.hit_test(30, 10), 1);
        assert!(tb.hit_test(500, 10) < 0);

        // Toggle check button.
        let c0 = tb.click(10, 10);
        assert!(c0.send_command);
        assert_eq!(tb.is_flag(1, TBSTATE_CHECKED), i32::from(TBSTATE_CHECKED));
        tb.click(10, 10);
        assert_eq!(tb.is_flag(1, TBSTATE_CHECKED), 0);

        // Check group: clicking button 2 checks it; clicking 3 switches to 3; clicking 3 again keeps it.
        tb.click(30, 10);
        assert_eq!(tb.is_flag(2, TBSTATE_CHECKED), i32::from(TBSTATE_CHECKED));
        tb.click(50, 10);
        assert_eq!(tb.is_flag(2, TBSTATE_CHECKED), 0);
        assert_eq!(tb.is_flag(3, TBSTATE_CHECKED), i32::from(TBSTATE_CHECKED));
        tb.click(50, 10);
        assert_eq!(tb.is_flag(3, TBSTATE_CHECKED), i32::from(TBSTATE_CHECKED));

        // Disabled button click does not send WM_COMMAND.
        let c3 = tb.click(75, 10);
        assert_eq!(c3.hit, Some((3, 4, false)));
        assert!(!c3.send_command);

        // Strings.
        assert_eq!(tb.add_strings(&["Open".encode_utf16().collect(), "Save".encode_utf16().collect()]), 0);
        assert_eq!(tb.add_strings(&["Quit".encode_utf16().collect()]), 2);
        tb.buttons[1].string = 1;
        assert_eq!(tb.button_text(2).unwrap(), &"Save".encode_utf16().collect::<Vec<_>>()[..]);
    }
}
