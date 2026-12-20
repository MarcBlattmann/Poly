//! `TaskDialog` and `TaskDialogIndirect` (`commctrl.h`; Learn, "TaskDialog",
//! "TaskDialogIndirect"), backed by `poly_comctl::taskdialog`.

use alloc::vec::Vec;
use poly_comctl::taskdialog::{self, TaskDialogButton, TaskDialogConfig};

#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn MessageBoxW(hwnd: usize, text: *const u16, caption: *const u16, kind: u32) -> i32;
    fn LoadStringW(instance: usize, id: u32, buf: *mut u16, max: i32) -> i32;
}

const S_OK: i32 = 0;
const E_INVALIDARG: i32 = 0x8007_0057_u32 as i32;

/// `PFTASKDIALOGCALLBACK`.
type Callback = unsafe extern "system" fn(usize, u32, usize, isize, isize) -> i32;

/// Resolve a `PCWSTR` that may be either a string pointer or a `MAKEINTRESOURCEW` integer ID.
unsafe fn resolve_wstr(instance: usize, raw: usize) -> Vec<u16> {
    if raw == 0 {
        return Vec::new();
    }
    if raw < 0x10000 {
        let mut buf = [0u16; 512];
        // SAFETY: `buf` holds 512 UTF-16 code units.
        let n = unsafe { LoadStringW(instance, raw as u32, buf.as_mut_ptr(), 512) };
        if n > 0 {
            return buf[..n as usize].to_vec();
        }
        return Vec::new();
    }
    let p = raw as *const u16;
    let mut out = Vec::new();
    for i in 0..4096 {
        // SAFETY: caller's NUL-terminated UTF-16 string.
        let c = unsafe { *p.add(i) };
        if c == 0 {
            break;
        }
        out.push(c);
    }
    out
}

/// `TaskDialog(hwndOwner, hInstance, pszWindowTitle, pszMainInstruction, pszContent, dwCommonButtons, pszIcon, pnButton)`.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn TaskDialog(
    hwnd_owner: usize,
    h_instance: usize,
    title: *const u16,
    main_instruction: *const u16,
    content: *const u16,
    common_buttons: u32,
    icon: *const u16,
    button_out: *mut i32,
) -> i32 {
    let cfg = TaskDialogConfig {
        cb_size: core::mem::size_of::<TaskDialogConfig>() as u32,
        hwnd_parent: hwnd_owner,
        h_instance,
        dw_flags: 0,
        dw_common_buttons: common_buttons,
        psz_window_title: title as usize,
        main_icon: icon as usize,
        psz_main_instruction: main_instruction as usize,
        psz_content: content as usize,
        c_buttons: 0,
        p_buttons: 0,
        n_default_button: 0,
        c_radio_buttons: 0,
        p_radio_buttons: 0,
        n_default_radio_button: 0,
        psz_verification_text: 0,
        psz_expanded_information: 0,
        psz_expanded_control_text: 0,
        psz_collapsed_control_text: 0,
        footer_icon: 0,
        psz_footer: 0,
        pf_callback: 0,
        lp_callback_data: 0,
        cx_width: 0,
    };
    // SAFETY: `cfg` is a valid stack-allocated `TaskDialogConfig`.
    unsafe { TaskDialogIndirect(&cfg, button_out, core::ptr::null_mut(), core::ptr::null_mut()) }
}

/// `TaskDialogIndirect(pTaskConfig, pnButton, pnRadioButton, pfVerificationFlagChecked)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn TaskDialogIndirect(
    config: *const TaskDialogConfig,
    button_out: *mut i32,
    radio_out: *mut i32,
    verification_out: *mut i32,
) -> i32 {
    if config.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `config` was checked non-null; `cbSize` is its first member.
    let cfg = unsafe { config.read_unaligned() };
    let cb_size = cfg.cb_size;
    if !taskdialog::valid_config_size(cb_size, core::mem::size_of::<usize>()) {
        return E_INVALIDARG;
    }

    let inst = cfg.h_instance;
    let dw_flags = cfg.dw_flags;
    let common_mask = cfg.dw_common_buttons;
    let hwnd_parent = cfg.hwnd_parent;
    let main_icon = cfg.main_icon;
    let c_buttons = cfg.c_buttons;
    let p_buttons = cfg.p_buttons;
    let n_default_button = cfg.n_default_button;
    let n_default_radio = cfg.n_default_radio_button;
    let pf_callback = cfg.pf_callback;
    let cb_data = cfg.lp_callback_data;

    let mut custom_ids = Vec::new();
    if c_buttons > 0 && p_buttons != 0 {
        let base = p_buttons as *const TaskDialogButton;
        for i in 0..(c_buttons as usize).min(64) {
            // SAFETY: caller's array of `cButtons` `TASKDIALOG_BUTTON` entries.
            let btn = unsafe { base.add(i).read_unaligned() };
            custom_ids.push(btn.button_id);
        }
    }

    // SAFETY: caller's optional strings or resource IDs.
    let mut title = unsafe { resolve_wstr(inst, cfg.psz_window_title) };
    // SAFETY: as above.
    let instruction = unsafe { resolve_wstr(inst, cfg.psz_main_instruction) };
    // SAFETY: as above.
    let content = unsafe { resolve_wstr(inst, cfg.psz_content) };
    // SAFETY: as above.
    let expanded = if dw_flags & taskdialog::flags::EXPANDED_BY_DEFAULT != 0 {
        unsafe { resolve_wstr(inst, cfg.psz_expanded_information) }
    } else {
        Vec::new()
    };
    // SAFETY: as above.
    let footer = unsafe { resolve_wstr(inst, cfg.psz_footer) };

    let mut body = taskdialog::format_body(&[&instruction, &content, &expanded, &footer]);
    title.push(0);
    body.push(0);

    if pf_callback != 0 {
        // SAFETY: caller-provided `PFTASKDIALOGCALLBACK`.
        unsafe {
            core::mem::transmute::<usize, Callback>(pf_callback)(
                hwnd_parent,
                taskdialog::notify::CREATED,
                0,
                0,
                cb_data,
            );
        }
    }

    let default_btn = taskdialog::resolve_default_button(common_mask, &custom_ids, n_default_button);
    let mb_flags = taskdialog::messagebox_flags(
        common_mask,
        main_icon,
        dw_flags & taskdialog::flags::USE_HICON_MAIN != 0,
        default_btn,
    );

    // SAFETY: `body` and `title` are NUL-terminated UTF-16 slices.
    let raw_result = unsafe { MessageBoxW(hwnd_parent, body.as_ptr(), title.as_ptr(), mb_flags) };
    let selected =
        if raw_result > 0 { taskdialog::map_messagebox_result(raw_result, common_mask) } else { default_btn };

    if pf_callback != 0 {
        // SAFETY: caller-provided `PFTASKDIALOGCALLBACK`.
        unsafe {
            let cb = core::mem::transmute::<usize, Callback>(pf_callback);
            cb(hwnd_parent, taskdialog::notify::BUTTON_CLICKED, selected as usize, 0, cb_data);
            cb(hwnd_parent, taskdialog::notify::DESTROYED, 0, 0, cb_data);
        }
    }

    if !button_out.is_null() {
        // SAFETY: caller's out-pointer.
        unsafe { button_out.write_unaligned(selected) };
    }
    if !radio_out.is_null() {
        // SAFETY: caller's out-pointer.
        unsafe { radio_out.write_unaligned(n_default_radio) };
    }
    if !verification_out.is_null() {
        let checked = i32::from(dw_flags & taskdialog::flags::VERIFICATION_FLAG_CHECKED != 0);
        // SAFETY: caller's out-pointer.
        unsafe { verification_out.write_unaligned(checked) };
    }
    S_OK
}
