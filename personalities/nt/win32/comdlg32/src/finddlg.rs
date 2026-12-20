//! Modeless Find and Replace dialogs (`FindTextW`, `ReplaceTextW`; Learn, "FINDREPLACEW
//! structure", "Find and Replace Dialog Boxes").
//!
//! Creates a modeless dialog using `CreateDialogIndirectParamW` (or the caller's resource
//! template when `FR_ENABLETEMPLATE` is set) and sends the registered `commdlg_FindReplace`
//! window message to `hwndOwner` whenever the user clicks Find Next, Replace, Replace All, or
//! closes the dialog (`FR_DIALOGTERM`).

use crate::sys::{self, H};
use crate::util::*;
use alloc::boxed::Box;
use alloc::vec::Vec;
use poly_comdlg::cderr;
use poly_comdlg::find::{self, FindFacts, fr, id};

/// Byte offsets in `FINDREPLACEW` / `FINDREPLACEA` on x64 (`commdlg.h`).
mod at {
    pub const SIZE: usize = 0;
    pub const OWNER: usize = 8;
    pub const INSTANCE: usize = 16;
    pub const FLAGS: usize = 24;
    pub const FIND_WHAT: usize = 32;
    pub const REPLACE_WITH: usize = 40;
    pub const FIND_WHAT_LEN: usize = 48;
    pub const REPLACE_WITH_LEN: usize = 50;
    pub const HOOK: usize = 64;
    pub const TEMPLATE: usize = 72;
}

const WM_CLOSE: u32 = 0x0010;
const WM_DESTROY: u32 = 0x0002;
const SW_SHOW: i32 = 5;

struct State {
    fr_ptr: *mut u8,
    owner: H,
    hook: usize,
    replace: bool,
    ansi: bool,
    find_msg: u32,
}

fn state<'a>(hdlg: H) -> Option<&'a mut State> {
    // SAFETY: `GWLP_USERDATA` holds the boxed `State` stored during `WM_INITDIALOG` and freed on `WM_DESTROY`.
    let p = unsafe { sys::GetWindowLongPtrW(hdlg, GWLP_USERDATA) } as *mut State;
    // SAFETY: valid until `WM_DESTROY`.
    unsafe { p.as_mut() }
}

fn find_message_id() -> u32 {
    let name = sys::wz(find::FINDMSGSTRING);
    // SAFETY: NUL-terminated UTF-16 string.
    unsafe { sys::RegisterWindowMessageW(name.as_ptr()) }
}

fn read_ansi(p: *const u8, max_bytes: usize) -> Vec<u16> {
    if p.is_null() || max_bytes == 0 {
        return Vec::new();
    }
    let mut n = 0;
    // SAFETY: caller's buffer of `max_bytes` bytes.
    while n < max_bytes && unsafe { *p.add(n) } != 0 {
        n += 1;
    }
    if n == 0 {
        return Vec::new();
    }
    let mut out = alloc::vec![0u16; n];
    // SAFETY: `n` bytes in, `n` UTF-16 code units capacity out.
    let got = unsafe { sys::MultiByteToWideChar(0, 0, p, n as i32, out.as_mut_ptr(), n as i32) };
    out.truncate(got.max(0) as usize);
    out
}

fn write_ansi(dst: *mut u8, cap_bytes: usize, text: &[u16]) {
    if dst.is_null() || cap_bytes == 0 {
        return;
    }
    if text.is_empty() {
        // SAFETY: `cap_bytes >= 1`.
        unsafe { *dst = 0 };
        return;
    }
    let max_out = cap_bytes - 1;
    // SAFETY: `text` is valid UTF-16 and `dst` has `cap_bytes` bytes.
    let got = unsafe {
        sys::WideCharToMultiByte(
            0,
            0,
            text.as_ptr(),
            text.len() as i32,
            dst,
            max_out as i32,
            core::ptr::null(),
            core::ptr::null_mut(),
        )
    };
    let written = got.max(0) as usize;
    let end = written.min(max_out);
    // SAFETY: `end < cap_bytes`.
    unsafe { *dst.add(end) = 0 };
}

fn sync_from_controls(st: &State, hdlg: H) {
    let find_len = rd::<u16>(st.fr_ptr, at::FIND_WHAT_LEN) as usize;
    let find_text = get_text(hdlg, id::EDT_FIND as i32);
    if st.ansi {
        let find_buf = rd::<*mut u8>(st.fr_ptr, at::FIND_WHAT);
        write_ansi(find_buf, find_len, &find_text);
    } else {
        let find_buf = rd::<*mut u16>(st.fr_ptr, at::FIND_WHAT);
        write_wstr(find_buf, find_len, &find_text);
    }

    if st.replace {
        let rep_len = rd::<u16>(st.fr_ptr, at::REPLACE_WITH_LEN) as usize;
        let rep_text = get_text(hdlg, id::EDT_REPLACE as i32);
        if st.ansi {
            let rep_buf = rd::<*mut u8>(st.fr_ptr, at::REPLACE_WITH);
            write_ansi(rep_buf, rep_len, &rep_text);
        } else {
            let rep_buf = rd::<*mut u16>(st.fr_ptr, at::REPLACE_WITH);
            write_wstr(rep_buf, rep_len, &rep_text);
        }
    }

    let mut flags = rd::<u32>(st.fr_ptr, at::FLAGS);
    if flags & fr::HIDEWHOLEWORD == 0 {
        flags &= !fr::WHOLEWORD;
        // SAFETY: checkbox query on our dialog.
        if unsafe { sys::IsDlgButtonChecked(hdlg, id::CHX_WHOLEWORD as i32) } == BST_CHECKED {
            flags |= fr::WHOLEWORD;
        }
    }
    if flags & fr::HIDEMATCHCASE == 0 {
        flags &= !fr::MATCHCASE;
        // SAFETY: checkbox query on our dialog.
        if unsafe { sys::IsDlgButtonChecked(hdlg, id::CHX_MATCHCASE as i32) } == BST_CHECKED {
            flags |= fr::MATCHCASE;
        }
    }
    if !st.replace && flags & fr::HIDEUPDOWN == 0 {
        flags &= !fr::DOWN;
        // SAFETY: radio button query on our dialog.
        if unsafe { sys::IsDlgButtonChecked(hdlg, id::RAD_DOWN as i32) } == BST_CHECKED {
            flags |= fr::DOWN;
        }
    }
    wr(st.fr_ptr, at::FLAGS, flags);
}

fn send_action(st: &State, action: u32) {
    let flags = rd::<u32>(st.fr_ptr, at::FLAGS);
    wr(st.fr_ptr, at::FLAGS, find::flags_for_action(flags, action));
    if st.find_msg != 0 && st.owner != 0 {
        // SAFETY: notifying `hwndOwner` with the registered `FINDMSGSTRING` message and `lpfr`.
        unsafe { sys::SendMessageW(st.owner, st.find_msg, 0, st.fr_ptr as isize) };
    }
}

fn init(st: &State, hdlg: H) {
    let flags = rd::<u32>(st.fr_ptr, at::FLAGS);
    let find_len = rd::<u16>(st.fr_ptr, at::FIND_WHAT_LEN) as usize;
    let initial_find = if st.ansi {
        read_ansi(rd::<*const u8>(st.fr_ptr, at::FIND_WHAT), find_len)
    } else {
        read_wstr(rd::<*const u16>(st.fr_ptr, at::FIND_WHAT), find_len)
    };
    set_text(hdlg, id::EDT_FIND as i32, &initial_find);

    if st.replace {
        let rep_len = rd::<u16>(st.fr_ptr, at::REPLACE_WITH_LEN) as usize;
        let initial_rep = if st.ansi {
            read_ansi(rd::<*const u8>(st.fr_ptr, at::REPLACE_WITH), rep_len)
        } else {
            read_wstr(rd::<*const u16>(st.fr_ptr, at::REPLACE_WITH), rep_len)
        };
        set_text(hdlg, id::EDT_REPLACE as i32, &initial_rep);
    }

    if flags & fr::WHOLEWORD != 0 {
        // SAFETY: checkbox update on our dialog.
        unsafe { sys::CheckDlgButton(hdlg, id::CHX_WHOLEWORD as i32, BST_CHECKED) };
    }
    if flags & fr::MATCHCASE != 0 {
        // SAFETY: checkbox update on our dialog.
        unsafe { sys::CheckDlgButton(hdlg, id::CHX_MATCHCASE as i32, BST_CHECKED) };
    }
    if !st.replace && flags & fr::HIDEUPDOWN == 0 {
        let radio = if flags & fr::DOWN != 0 { id::RAD_DOWN } else { id::RAD_UP };
        // SAFETY: radio button update on our dialog.
        unsafe { sys::CheckDlgButton(hdlg, radio as i32, BST_CHECKED) };
    }
    // SAFETY: set focus to the Find What edit box.
    unsafe { sys::SetFocus(sys::GetDlgItem(hdlg, id::EDT_FIND as i32)) };
}

unsafe extern "system" fn proc_(hdlg: H, msg: u32, w: usize, l: isize) -> isize {
    if msg == WM_INITDIALOG {
        // SAFETY: `l` is the raw `Box<State>` leaked by `run`.
        unsafe { sys::SetWindowLongPtrW(hdlg, GWLP_USERDATA, l) };
        let Some(st) = state(hdlg) else { return 0 };
        init(st, hdlg);
        if st.hook != 0 {
            let r = call_hook(st.hook, hdlg, msg, w, st.fr_ptr as isize);
            return r as isize;
        }
        return 0;
    }

    let Some(st) = state(hdlg) else { return 0 };
    if st.hook != 0 {
        let r = call_hook(st.hook, hdlg, msg, w, l);
        if r != 0 {
            return r as isize;
        }
    }

    match msg {
        WM_COMMAND => {
            let ctrl = loword(w) as u16;
            match ctrl {
                id::IDOK => {
                    sync_from_controls(st, hdlg);
                    send_action(st, fr::FINDNEXT);
                    1
                }
                id::PSH_REPLACE if st.replace => {
                    sync_from_controls(st, hdlg);
                    send_action(st, fr::REPLACE);
                    1
                }
                id::PSH_REPLACEALL if st.replace => {
                    sync_from_controls(st, hdlg);
                    send_action(st, fr::REPLACEALL);
                    1
                }
                id::IDCANCEL => {
                    sync_from_controls(st, hdlg);
                    send_action(st, fr::DIALOGTERM);
                    // SAFETY: destroys our modeless dialog.
                    unsafe { sys::DestroyWindow(hdlg) };
                    1
                }
                _ => 0,
            }
        }
        WM_CLOSE => {
            sync_from_controls(st, hdlg);
            send_action(st, fr::DIALOGTERM);
            // SAFETY: destroys our modeless dialog.
            unsafe { sys::DestroyWindow(hdlg) };
            1
        }
        WM_DESTROY => {
            // SAFETY: reclaims the `Box<State>` stored during `WM_INITDIALOG`.
            let p = unsafe { sys::SetWindowLongPtrW(hdlg, GWLP_USERDATA, 0) } as *mut State;
            if !p.is_null() {
                // SAFETY: `p` came from `Box::into_raw` in `run`.
                unsafe { drop(Box::from_raw(p)) };
            }
            0
        }
        _ => 0,
    }
}

/// Shared implementation for `FindTextW`, `ReplaceTextW`, `FindTextA`, and `ReplaceTextA`.
pub fn run(fr_ptr: *mut u8, replace: bool, ansi: bool) -> H {
    if fr_ptr.is_null() {
        crate::set_ext_error(cderr::INITIALIZATION);
        return 0;
    }
    let size: u32 = rd(fr_ptr, at::SIZE);
    let flags: u32 = rd(fr_ptr, at::FLAGS);
    let owner: H = rd(fr_ptr, at::OWNER);
    let instance: H = rd(fr_ptr, at::INSTANCE);
    let find_what: usize = rd(fr_ptr, at::FIND_WHAT);
    let replace_with: usize = rd(fr_ptr, at::REPLACE_WITH);
    let find_what_len: u16 = rd(fr_ptr, at::FIND_WHAT_LEN);
    let replace_with_len: u16 = rd(fr_ptr, at::REPLACE_WITH_LEN);
    let hook: usize = rd(fr_ptr, at::HOOK);
    let template: usize = rd(fr_ptr, at::TEMPLATE);

    let facts = FindFacts {
        struct_size: size,
        flags,
        has_owner: owner != 0,
        has_find_what: find_what != 0,
        find_what_len,
        has_replace_with: replace_with != 0,
        replace_with_len,
        has_hook: hook != 0,
        has_template_name: template != 0,
        has_instance: instance != 0,
    };
    if let Err(code) = find::validate(&facts, replace) {
        crate::set_ext_error(code);
        return 0;
    }
    // SAFETY: window handle validity check.
    if unsafe { sys::IsWindow(owner) } == 0 {
        crate::set_ext_error(cderr::DIALOGFAILURE);
        return 0;
    }
    if flags & fr::ENABLETEMPLATE != 0 && !has_dialog_resource(instance, template as *const u16) {
        crate::set_ext_error(cderr::FINDRESFAILURE);
        return 0;
    }

    let find_msg = find_message_id();
    let st = Box::into_raw(Box::new(State { fr_ptr, owner, hook, replace, ansi, find_msg }));

    let hdlg = if flags & fr::ENABLETEMPLATE != 0 {
        // SAFETY: caller's resource dialog template; `st` is reclaimed in `WM_DESTROY` or on failure below.
        unsafe { sys::CreateDialogParamW(instance, template as *const u16, owner, proc_, st as isize) }
    } else {
        let bytes = find::build_template(flags, replace);
        // SAFETY: in-memory template from `poly_comdlg::find::build_template`.
        unsafe { sys::CreateDialogIndirectParamW(dll_instance(), bytes.as_ptr(), owner, proc_, st as isize) }
    };

    if hdlg == 0 {
        // SAFETY: dialog creation failed, check whether `WM_INITDIALOG` already took ownership.
        // We reclaim only if not destroyed; standard Win32 failure path returns NULL.
        unsafe { drop(Box::from_raw(st)) };
        crate::set_ext_error(cderr::DIALOGFAILURE);
        return 0;
    }

    // SAFETY: show the newly created modeless dialog.
    unsafe { sys::ShowWindow(hdlg, SW_SHOW) };
    crate::set_ext_error(0);
    hdlg
}
