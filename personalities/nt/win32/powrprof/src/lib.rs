//! Our `powrprof.dll` (ADR 0155, step 9), which also hosts the API sets `api-ms-win-power-base`
//! and `api-ms-win-power-setting` (`poly_ldr::apiset`). Chrome's browser delay-loads
//! `CallNtPowerInformation` through the first contract and calls it about once a second; with
//! the contract absent the browser hangs (the ablation of the gap map).
//!
//! The machine Poly shows is a desktop on mains power without a battery and without power
//! schemes. Learn: "CallNtPowerInformation function (powerbase.h)",
//! "PowerDeterminePlatformRoleEx", "PowerGetActiveScheme", "PowerReadACValue",
//! "PowerReadDCValue"; the answers are `poly_kernelbase::session`'s. Not observed on Windows.

#![no_std]
#![allow(clippy::missing_safety_doc)]

use poly_kernelbase::session;

poly_win32_rt::process_heap_allocator!();

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetSystemInfo(info: *mut u8);
}

/// `ERROR_SUCCESS`, `ERROR_FILE_NOT_FOUND`, `ERROR_INVALID_HANDLE`, `ERROR_INVALID_PARAMETER`,
/// `ERROR_NOT_ENOUGH_MEMORY` (`winerror.h`).
const ERROR_SUCCESS: u32 = 0;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// `DEVICE_NOTIFY_WINDOW_HANDLE` / `DEVICE_NOTIFY_CALLBACK` (`winuser.h`).
const DEVICE_NOTIFY_WINDOW_HANDLE: u32 = 0;
const DEVICE_NOTIFY_CALLBACK: u32 = 2;

const MAX_POWER_NOTIFIES: usize = 64;
const POWER_NOTIFY_BASE: usize = 0x5057_0001;

struct NotifyTable {
    lock: core::sync::atomic::AtomicBool,
    slots: core::cell::UnsafeCell<[bool; MAX_POWER_NOTIFIES]>,
}

// SAFETY: `slots` is only accessed while `lock` is held.
unsafe impl Sync for NotifyTable {}

static POWER_NOTIFIES: NotifyTable = NotifyTable {
    lock: core::sync::atomic::AtomicBool::new(false),
    slots: core::cell::UnsafeCell::new([false; MAX_POWER_NOTIFIES]),
};

fn with_notifies<R>(f: impl FnOnce(&mut [bool; MAX_POWER_NOTIFIES]) -> R) -> R {
    use core::sync::atomic::Ordering;
    while POWER_NOTIFIES.lock.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: `lock` is exclusively held.
    let r = f(unsafe { &mut *POWER_NOTIFIES.slots.get() });
    POWER_NOTIFIES.lock.store(false, Ordering::Release);
    r
}

/// `PowerRegisterSuspendResumeNotification(Flags, Recipient, RegistrationHandle)` (`powrprof.h`).
/// Poly runs on mains power without sleep/hibernate transitions, so registrations succeed and
/// track a unique handle until unregistered.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PowerRegisterSuspendResumeNotification(
    flags: u32,
    recipient: *mut u8,
    registration_handle: *mut usize,
) -> u32 {
    if recipient.is_null()
        || registration_handle.is_null()
        || (flags != DEVICE_NOTIFY_WINDOW_HANDLE && flags != DEVICE_NOTIFY_CALLBACK)
    {
        return ERROR_INVALID_PARAMETER;
    }
    let handle = with_notifies(|slots| {
        let idx = slots.iter().position(|&used| !used)?;
        slots[idx] = true;
        Some(POWER_NOTIFY_BASE + idx)
    });
    let Some(handle) = handle else {
        return ERROR_NOT_ENOUGH_MEMORY;
    };
    // SAFETY: `registration_handle` checked non-null.
    unsafe { registration_handle.write(handle) };
    ERROR_SUCCESS
}

/// `PowerUnregisterSuspendResumeNotification(RegistrationHandle)` (`powrprof.h`).
#[unsafe(no_mangle)]
pub extern "system" fn PowerUnregisterSuspendResumeNotification(registration_handle: usize) -> u32 {
    let Some(idx) = registration_handle.checked_sub(POWER_NOTIFY_BASE) else {
        return ERROR_INVALID_HANDLE;
    };
    if idx >= MAX_POWER_NOTIFIES {
        return ERROR_INVALID_HANDLE;
    }
    let removed = with_notifies(|slots| {
        if slots[idx] {
            slots[idx] = false;
            true
        } else {
            false
        }
    });
    if removed { ERROR_SUCCESS } else { ERROR_INVALID_HANDLE }
}

/// `PowerReadACValueIndex(RootPowerKey, SchemeGuid, SubGroupOfPowerSettingsGuid, PowerSettingGuid,
/// AcValueIndex)`: no power schemes are defined on Poly (`ERROR_FILE_NOT_FOUND`).
#[unsafe(no_mangle)]
pub extern "system" fn PowerReadACValueIndex(
    _root: usize,
    _scheme: *const u8,
    _subgroup: *const u8,
    _setting: *const u8,
    _ac_value_index: *mut u32,
) -> u32 {
    ERROR_FILE_NOT_FOUND
}

/// The number of processors (`SYSTEM_INFO.dwNumberOfProcessors`, offset 32, `sysinfoapi.h`).
fn processors() -> u32 {
    let mut info = [0u8; 48];
    // SAFETY: a SYSTEM_INFO is 48 bytes on x64.
    unsafe { GetSystemInfo(info.as_mut_ptr()) };
    u32::from_le_bytes([info[32], info[33], info[34], info[35]])
}

/// `CallNtPowerInformation(InformationLevel, InputBuffer, InputBufferLength, OutputBuffer,
/// OutputBufferLength)`: an `NTSTATUS`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CallNtPowerInformation(
    level: u32,
    input: *const u8,
    input_len: u32,
    output: *mut u8,
    output_len: u32,
) -> u32 {
    let size = if output.is_null() { 0 } else { output_len as usize };
    match session::power_information(level, processors(), !input.is_null() && input_len > 0, size) {
        Ok(bytes) => {
            // SAFETY: the caller's buffer holds `output_len` bytes, at least `bytes.len()`.
            unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), output, bytes.len()) };
            session::STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

/// `PowerDeterminePlatformRoleEx(Version)`: a desktop.
#[unsafe(no_mangle)]
pub extern "system" fn PowerDeterminePlatformRoleEx(_version: u32) -> u32 {
    session::PLATFORM_ROLE_DESKTOP
}

/// `PowerDeterminePlatformRole()`.
#[unsafe(no_mangle)]
pub extern "system" fn PowerDeterminePlatformRole() -> u32 {
    session::PLATFORM_ROLE_DESKTOP
}

/// `PowerGetActiveScheme(UserRootPowerKey, ActivePolicyGuid)`: "Returns ERROR_SUCCESS (zero)
/// if the call was successful, and a nonzero value if the call failed" (Learn). Poly has no
/// power schemes.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn PowerGetActiveScheme(_root: usize, scheme: *mut *mut u8) -> u32 {
    if !scheme.is_null() {
        // SAFETY: the caller's out-pointer.
        unsafe { scheme.write(core::ptr::null_mut()) };
    }
    ERROR_FILE_NOT_FOUND
}

/// `PowerReadACValue(RootPowerKey, SchemeGuid, SubGroupOfPowerSettingsGuid, PowerSettingGuid,
/// Type, Buffer, BufferSize)`: no scheme, no value.
#[unsafe(no_mangle)]
pub extern "system" fn PowerReadACValue(
    _root: usize,
    _scheme: *const u8,
    _subgroup: *const u8,
    _setting: *const u8,
    _ty: *mut u32,
    _buffer: *mut u8,
    _size: *mut u32,
) -> u32 {
    ERROR_FILE_NOT_FOUND
}

/// `PowerReadDCValue`: as `PowerReadACValue`.
#[unsafe(no_mangle)]
pub extern "system" fn PowerReadDCValue(
    _root: usize,
    _scheme: *const u8,
    _subgroup: *const u8,
    _setting: *const u8,
    _ty: *mut u32,
    _buffer: *mut u8,
    _size: *mut u32,
) -> u32 {
    ERROR_FILE_NOT_FOUND
}

/// The entry point (`DllMain`): nothing to set up.
#[unsafe(no_mangle)]
pub extern "system" fn powrprof_main(_module: *mut u8, _reason: u32, _reserved: *mut u8) -> i32 {
    1
}

mod apps;
