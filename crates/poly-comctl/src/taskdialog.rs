//! Clean-room `TaskDialog` / `TaskDialogIndirect` configuration, button/icon
//! mapping, body formatting, and result resolution (`commctrl.h`; Microsoft
//! Learn, "TaskDialog", "TaskDialogIndirect", "TASKDIALOGCONFIG").

use alloc::vec::Vec;

/// `TDCBF_*` common button flags (`commctrl.h`).
pub mod buttons {
    pub const OK: u32 = 0x0001;
    pub const YES: u32 = 0x0002;
    pub const NO: u32 = 0x0004;
    pub const CANCEL: u32 = 0x0008;
    pub const RETRY: u32 = 0x0010;
    pub const CLOSE: u32 = 0x0020;
}

/// `TDF_*` task dialog flags (`commctrl.h`).
pub mod flags {
    pub const ENABLE_HYPERLINKS: u32 = 0x0001;
    pub const USE_HICON_MAIN: u32 = 0x0002;
    pub const USE_HICON_FOOTER: u32 = 0x0004;
    pub const ALLOW_DIALOG_CANCELLATION: u32 = 0x0008;
    pub const USE_COMMAND_LINKS: u32 = 0x0010;
    pub const USE_COMMAND_LINKS_NO_ICON: u32 = 0x0020;
    pub const EXPAND_FOOTER_AREA: u32 = 0x0040;
    pub const EXPANDED_BY_DEFAULT: u32 = 0x0080;
    pub const VERIFICATION_FLAG_CHECKED: u32 = 0x0100;
    pub const SHOW_PROGRESS_BAR: u32 = 0x0200;
    pub const SHOW_MARQUEE_PROGRESS_BAR: u32 = 0x0400;
}

/// Standard button command IDs (`winuser.h`).
pub mod id {
    pub const OK: i32 = 1;
    pub const CANCEL: i32 = 2;
    pub const RETRY: i32 = 4;
    pub const YES: i32 = 6;
    pub const NO: i32 = 7;
    pub const CLOSE: i32 = 8;
}

/// `TD_*_ICON` MAKEINTRESOURCEW constants (`commctrl.h`).
pub mod icon {
    pub const WARNING: usize = 0xFFFF; // (WORD)-1
    pub const ERROR: usize = 0xFFFE; // (WORD)-2
    pub const INFORMATION: usize = 0xFFFD; // (WORD)-3
    pub const SHIELD: usize = 0xFFFC; // (WORD)-4
}

/// `TDN_*` task dialog callback notifications (`commctrl.h`).
pub mod notify {
    pub const CREATED: u32 = 0;
    pub const NAVIGATED: u32 = 1;
    pub const BUTTON_CLICKED: u32 = 2;
    pub const DESTROYED: u32 = 5;
}

/// `MB_*` message box flags (`winuser.h`).
pub mod mb {
    pub const OK: u32 = 0x0000_0000;
    pub const OKCANCEL: u32 = 0x0000_0001;
    pub const YESNOCANCEL: u32 = 0x0000_0003;
    pub const YESNO: u32 = 0x0000_0004;
    pub const RETRYCANCEL: u32 = 0x0000_0005;
    pub const ICONERROR: u32 = 0x0000_0010;
    pub const ICONWARNING: u32 = 0x0000_0030;
    pub const ICONINFORMATION: u32 = 0x0000_0040;
    pub const DEFBUTTON2: u32 = 0x0000_0100;
    pub const DEFBUTTON3: u32 = 0x0000_0200;
}

/// Packed `TASKDIALOGCONFIG` layout (`commctrl.h`, `#include <pshpack1.h>`):
/// 160 bytes on 64-bit, 96 bytes on 32-bit.
#[repr(C, packed)]
#[derive(Clone, Copy, Debug)]
pub struct TaskDialogConfig {
    pub cb_size: u32,
    pub hwnd_parent: usize,
    pub h_instance: usize,
    pub dw_flags: u32,
    pub dw_common_buttons: u32,
    pub psz_window_title: usize,
    pub main_icon: usize,
    pub psz_main_instruction: usize,
    pub psz_content: usize,
    pub c_buttons: u32,
    pub p_buttons: usize,
    pub n_default_button: i32,
    pub c_radio_buttons: u32,
    pub p_radio_buttons: usize,
    pub n_default_radio_button: i32,
    pub psz_verification_text: usize,
    pub psz_expanded_information: usize,
    pub psz_expanded_control_text: usize,
    pub psz_collapsed_control_text: usize,
    pub footer_icon: usize,
    pub psz_footer: usize,
    pub pf_callback: usize,
    pub lp_callback_data: isize,
    pub cx_width: u32,
}

/// Packed `TASKDIALOG_BUTTON` layout (`commctrl.h`): 12 bytes on 64-bit, 8 bytes on 32-bit.
#[repr(C, packed)]
#[derive(Clone, Copy, Debug)]
pub struct TaskDialogButton {
    pub button_id: i32,
    pub psz_button_text: usize,
}

/// Validate `TASKDIALOGCONFIG.cbSize` for pointer width `ptr_bytes` (4 or 8).
pub const fn valid_config_size(cb_size: u32, ptr_bytes: usize) -> bool {
    let expected = 4 * 8 + 16 * ptr_bytes;
    cb_size as usize == expected
}

/// Return the enabled common buttons as `(id, label)` in standard dialog order.
pub fn common_buttons(mask: u32) -> Vec<(i32, &'static str)> {
    let mut out = Vec::new();
    if mask & buttons::OK != 0 {
        out.push((id::OK, "OK"));
    }
    if mask & buttons::YES != 0 {
        out.push((id::YES, "Yes"));
    }
    if mask & buttons::NO != 0 {
        out.push((id::NO, "No"));
    }
    if mask & buttons::RETRY != 0 {
        out.push((id::RETRY, "Retry"));
    }
    if mask & buttons::CANCEL != 0 {
        out.push((id::CANCEL, "Cancel"));
    }
    if mask & buttons::CLOSE != 0 {
        out.push((id::CLOSE, "Close"));
    }
    out
}

/// Determine the effective default button ID given common flags, custom button IDs,
/// and the requested `nDefaultButton`.
pub fn resolve_default_button(common_mask: u32, custom_ids: &[i32], requested: i32) -> i32 {
    if requested != 0 {
        let in_custom = custom_ids.contains(&requested);
        let in_common = common_buttons(common_mask).iter().any(|&(cid, _)| cid == requested);
        if in_custom || in_common {
            return requested;
        }
    }
    if let Some(&first_custom) = custom_ids.first() {
        return first_custom;
    }
    if let Some(&(first_common, _)) = common_buttons(common_mask).first() {
        return first_common;
    }
    id::OK
}

/// Map `TDCBF_*` flags and main icon to `MessageBoxW` flags (`MB_*`).
pub fn messagebox_flags(common_mask: u32, main_icon: usize, use_hicon_main: bool, default_button: i32) -> u32 {
    let mut f = if common_mask & (buttons::YES | buttons::NO | buttons::CANCEL)
        == (buttons::YES | buttons::NO | buttons::CANCEL)
    {
        mb::YESNOCANCEL
    } else if common_mask & (buttons::YES | buttons::NO) == (buttons::YES | buttons::NO) {
        mb::YESNO
    } else if common_mask & (buttons::RETRY | buttons::CANCEL) == (buttons::RETRY | buttons::CANCEL) {
        mb::RETRYCANCEL
    } else if common_mask & (buttons::OK | buttons::CANCEL) == (buttons::OK | buttons::CANCEL) {
        mb::OKCANCEL
    } else {
        mb::OK
    };

    if !use_hicon_main {
        f |= match main_icon {
            icon::WARNING | icon::SHIELD => mb::ICONWARNING,
            icon::ERROR => mb::ICONERROR,
            icon::INFORMATION => mb::ICONINFORMATION,
            _ => 0,
        };
    }

    // Apply default button index when matching a 2- or 3-button MessageBox layout.
    match f & 0x0F {
        mb::OKCANCEL if default_button == id::CANCEL => f |= mb::DEFBUTTON2,
        mb::YESNO if default_button == id::NO => f |= mb::DEFBUTTON2,
        mb::RETRYCANCEL if default_button == id::CANCEL => f |= mb::DEFBUTTON2,
        mb::YESNOCANCEL if default_button == id::NO => f |= mb::DEFBUTTON2,
        mb::YESNOCANCEL if default_button == id::CANCEL => f |= mb::DEFBUTTON3,
        _ => {}
    }
    f
}

/// Map a `MessageBoxW` return value back to the task dialog button ID (honoring
/// `TDCBF_CLOSE_BUTTON` when only Close was requested).
pub fn map_messagebox_result(mb_result: i32, common_mask: u32) -> i32 {
    if mb_result == id::OK && common_mask & buttons::OK == 0 && common_mask & buttons::CLOSE != 0 {
        return id::CLOSE;
    }
    mb_result
}

/// Join non-empty UTF-16 sections (`main_instruction`, `content`, optional
/// `expanded_info`, optional `footer`) with blank lines for display.
pub fn format_body(sections: &[&[u16]]) -> Vec<u16> {
    let mut out = Vec::new();
    for &sec in sections {
        if sec.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(b'\r' as u16);
            out.push(b'\n' as u16);
            out.push(b'\r' as u16);
            out.push(b'\n' as u16);
        }
        out.extend_from_slice(sec);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn config_and_button_struct_sizes_match_commctrl_h() {
        let expected_cfg = if core::mem::size_of::<usize>() == 8 { 160 } else { 96 };
        let expected_btn = if core::mem::size_of::<usize>() == 8 { 12 } else { 8 };
        assert_eq!(core::mem::size_of::<TaskDialogConfig>(), expected_cfg);
        assert_eq!(core::mem::size_of::<TaskDialogButton>(), expected_btn);
        assert!(valid_config_size(160, 8));
        assert!(valid_config_size(96, 4));
        assert!(!valid_config_size(152, 8));
    }

    #[test]
    fn button_resolution_and_messagebox_mapping() {
        assert_eq!(common_buttons(buttons::OK | buttons::CANCEL), alloc::vec![(id::OK, "OK"), (id::CANCEL, "Cancel")]);
        assert_eq!(resolve_default_button(buttons::OK | buttons::CANCEL, &[], 0), id::OK);
        assert_eq!(resolve_default_button(buttons::OK | buttons::CANCEL, &[], id::CANCEL), id::CANCEL);
        assert_eq!(resolve_default_button(buttons::OK, &[101, 102], 102), 102);
        assert_eq!(resolve_default_button(buttons::OK, &[101], 999), 101);
        assert_eq!(resolve_default_button(0, &[], 0), id::OK);

        assert_eq!(
            messagebox_flags(buttons::YES | buttons::NO | buttons::CANCEL, icon::WARNING, false, id::CANCEL),
            mb::YESNOCANCEL | mb::ICONWARNING | mb::DEFBUTTON3
        );
        assert_eq!(messagebox_flags(buttons::OK, icon::ERROR, true, id::OK), mb::OK);
        assert_eq!(map_messagebox_result(id::OK, buttons::CLOSE), id::CLOSE);
        assert_eq!(map_messagebox_result(id::OK, buttons::OK | buttons::CLOSE), id::OK);
    }

    #[test]
    fn formats_non_empty_body_sections() {
        let a = w("Heading");
        let b = w("Details");
        let body = format_body(&[&a, &[], &b]);
        assert_eq!(body, w("Heading\r\n\r\nDetails"));
    }
}
