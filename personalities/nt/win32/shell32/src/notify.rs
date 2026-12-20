//! `Shell_NotifyIconW` (`shellapi.h`): maintains an in-process table of registered notification
//! area icons using `poly_kernelbase::shellops::NotifyIconTable`.

use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::sync::atomic::AtomicUsize;
use poly_kernelbase::shellops::{self, NotifyIconTable, NotifyIconUpdate};

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn AcquireSRWLockExclusive(lock: *mut usize);
    fn ReleaseSRWLockExclusive(lock: *mut usize);
}

static TRAY_LOCK: AtomicUsize = AtomicUsize::new(0);

struct TrayState(UnsafeCell<NotifyIconTable>);
// SAFETY: every access is serialized by `TRAY_LOCK`.
unsafe impl Sync for TrayState {}

static TRAY: TrayState = TrayState(UnsafeCell::new(NotifyIconTable::new()));

/// `NOTIFYICONDATAW` V1/V2/V3/V4 field offsets match `shellapi.h`:
/// - x64: cbSize(0), hWnd(8), uID(16), uFlags(20), uCallbackMessage(24), hIcon(32), szTip(40),
///   dwState(296), dwStateMask(300), szInfo(304), uVersion(816), szInfoTitle(820),
///   dwInfoFlags(948), guidItem(952), hBalloonIcon(968) -> sizes 168 / 952 / 968 / 976.
/// - x86: cbSize(0), hWnd(4), uID(8), uFlags(12), uCallbackMessage(16), hIcon(20), szTip(24),
///   dwState(280), dwStateMask(284), szInfo(288), uVersion(800), szInfoTitle(804),
///   dwInfoFlags(932), guidItem(936), hBalloonIcon(952) -> sizes 152 / 936 / 952 / 956.
fn wide_slice(buf: &[u16]) -> Vec<u16> {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    buf[..n].to_vec()
}

/// `Shell_NotifyIconW(dwMessage, lpData)`: registers, modifies, updates version, focuses, or
/// removes a notification-area icon. Returns `TRUE` (1) on success, `FALSE` (0) otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Shell_NotifyIconW(message: u32, data: *const u8) -> i32 {
    if data.is_null() {
        return 0;
    }
    // SAFETY: caller provides at least 4 bytes (`cbSize`) in `NOTIFYICONDATAW`.
    let cb_size = unsafe { data.cast::<u32>().read_unaligned() };
    let ptr_size = core::mem::size_of::<usize>();
    if !shellops::valid_notify_icon_size(cb_size, ptr_size) {
        return 0;
    }
    // SAFETY: `cb_size` is validated to cover at least the V1 fields (`cbSize`..`szTip[64]`).
    let mut update = unsafe {
        let off_hwnd = if ptr_size == 8 { 8 } else { 4 };
        let off_id = off_hwnd + ptr_size;
        let off_flags = off_id + 4;
        let off_msg = off_flags + 4;
        let off_icon = if ptr_size == 8 { 32 } else { 20 };
        let off_tip = off_icon + ptr_size;

        let hwnd = data.add(off_hwnd).cast::<usize>().read_unaligned();
        let id = data.add(off_id).cast::<u32>().read_unaligned();
        let flags = data.add(off_flags).cast::<u32>().read_unaligned();
        let callback_message = data.add(off_msg).cast::<u32>().read_unaligned();
        let icon = data.add(off_icon).cast::<usize>().read_unaligned();
        let tip_cap = if cb_size as usize >= off_tip + 128 * 2 { 128 } else { 64 };
        let tip_slice = core::slice::from_raw_parts(data.add(off_tip).cast::<u16>(), tip_cap);
        NotifyIconUpdate {
            hwnd,
            id,
            flags,
            callback_message,
            icon,
            tip: wide_slice(tip_slice),
            ..NotifyIconUpdate::default()
        }
    };
    // Read V2+ fields (`dwState`, `dwStateMask`, `szInfo`, `uTimeout/uVersion`, `szInfoTitle`,
    // `dwInfoFlags`) when `cb_size` covers them.
    let v2_min = if ptr_size == 8 { 952 } else { 936 };
    if cb_size >= v2_min {
        let base = if ptr_size == 8 { 296 } else { 280 };
        // SAFETY: `cb_size >= v2_min` guarantees these offsets are readable.
        unsafe {
            update.state = data.add(base).cast::<u32>().read_unaligned();
            update.state_mask = data.add(base + 4).cast::<u32>().read_unaligned();
            let info = core::slice::from_raw_parts(data.add(base + 8).cast::<u16>(), 256);
            update.info = wide_slice(info);
            update.version = data.add(base + 8 + 512).cast::<u32>().read_unaligned();
            let title = core::slice::from_raw_parts(data.add(base + 8 + 512 + 4).cast::<u16>(), 64);
            update.info_title = wide_slice(title);
            update.info_flags = data.add(base + 8 + 512 + 4 + 128).cast::<u32>().read_unaligned();
        }
    }
    let v3_min = if ptr_size == 8 { 968 } else { 952 };
    if cb_size >= v3_min {
        let off_guid = if ptr_size == 8 { 952 } else { 936 };
        // SAFETY: `cb_size >= v3_min` guarantees 16-byte GUID is readable.
        unsafe {
            core::ptr::copy_nonoverlapping(data.add(off_guid), update.guid.as_mut_ptr(), 16);
        }
    }

    // SAFETY: `TRAY_LOCK` serializes access to `TRAY`.
    let ok = unsafe {
        AcquireSRWLockExclusive(TRAY_LOCK.as_ptr());
        let r = (*TRAY.0.get()).apply(message, &update);
        ReleaseSRWLockExclusive(TRAY_LOCK.as_ptr());
        r
    };
    i32::from(ok)
}
