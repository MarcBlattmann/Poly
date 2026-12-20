//! Our `mfplat.dll` (ADR 0155, step 9): Media Foundation platform initialization and real,
//! stateful COM objects used by Chrome, Electron, VLC, and media playback initialization:
//!
//! - `MFStartup` / `MFShutdown` (version check + atomic refcount)
//! - `MFCreateAttributes` (`IMFAttributes`, all 33 vtable methods)
//! - `MFCreateMediaType` (`IMFMediaType`, inheriting `IMFAttributes`)
//! - `MFCreateMemoryBuffer` / `MFCreateAlignedMemoryBuffer` (`IMFMediaBuffer`)
//! - `MFCreateSample` (`IMFSample`, inheriting `IMFAttributes`, holding `IMFMediaBuffer`s)
//! - `MFTEnumEx` / `MFTEnum` (returns `S_OK` with 0 matching transforms)
//! - `MFGetSystemTime`, `MFFrameRateToAverageTimePerFrame`, `MFGetStrideForBitmapInfoHeader`
//!
//! Sources (clean room, CLEAN_ROOM.md): Microsoft Learn pages for each function and interface;
//! constants and vtable orders from `mfapi.h`, `mfobjects.h`, and `mferror.h`.

#![no_std]
#![allow(clippy::missing_safety_doc)]

extern crate alloc;

use core::ffi::c_void;
use core::sync::atomic::{AtomicU32, Ordering};
use poly_com::guid::Guid;
use poly_com::hresult::{E_INVALIDARG, E_POINTER, Hresult, S_OK};
use poly_win32_rt as _;

mod apps;
mod attrs;
mod buffer;
mod delayed;
mod mediatype;
mod sample;

/// Media Foundation error codes (`mferror.h`).
pub const MF_E_BUFFERTOOSMALL: Hresult = 0xC00D_36B1_u32 as i32;
pub const MF_E_INVALIDTYPE: Hresult = 0xC00D_36B3_u32 as i32;
pub const MF_E_NOT_INITIALIZED: Hresult = 0xC00D_36D0_u32 as i32;
pub const MF_E_BAD_STARTUP_VERSION: Hresult = 0xC00D_36E3_u32 as i32;
pub const MF_E_ATTRIBUTENOTFOUND: Hresult = 0xC00D_36E6_u32 as i32;
pub const MF_E_NO_SAMPLE_TIMESTAMP: Hresult = 0xC00D_36EC_u32 as i32;
pub const MF_E_NO_SAMPLE_DURATION: Hresult = 0xC00D_36ED_u32 as i32;

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetProcessHeap() -> *mut u8;
    fn HeapAlloc(heap: *mut u8, flags: u32, bytes: usize) -> *mut u8;
    fn HeapFree(heap: *mut u8, flags: u32, p: *mut u8) -> i32;
    fn GetSystemTimeAsFileTime(out: *mut u64);
}

#[cfg_attr(target_arch = "x86", link(name = "ole32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ole32", kind = "raw-dylib"))]
unsafe extern "system" {
    pub(crate) fn CoTaskMemAlloc(cb: usize) -> *mut c_void;
    pub(crate) fn CoTaskMemFree(pv: *mut c_void);
}

/// Process-heap global allocator (`HeapAlloc` returns 16-byte aligned blocks).
struct ProcessHeap;

// SAFETY: `HeapAlloc` returns 16-byte aligned blocks; stricter alignments are refused.
unsafe impl core::alloc::GlobalAlloc for ProcessHeap {
    unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
        if layout.align() > 16 {
            return core::ptr::null_mut();
        }
        // SAFETY: allocates from the process heap.
        unsafe { HeapAlloc(GetProcessHeap(), 0, layout.size().max(1)) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _: core::alloc::Layout) {
        // SAFETY: frees a block obtained from `alloc`.
        unsafe { HeapFree(GetProcessHeap(), 0, ptr) };
    }
}

#[global_allocator]
static ALLOC: ProcessHeap = ProcessHeap;

/// Call `IUnknown::AddRef` (vtable slot 1).
pub(crate) unsafe fn add_ref_unknown(p: *mut c_void) {
    // SAFETY: caller passes a live COM object pointer.
    unsafe {
        let vtbl = *(p as *const *const unsafe extern "system" fn(*mut c_void) -> u32);
        (*vtbl.add(1))(p);
    }
}

/// Call `IUnknown::Release` (vtable slot 2).
pub(crate) unsafe fn release_unknown(p: *mut c_void) {
    // SAFETY: caller passes a live COM object pointer.
    unsafe {
        let vtbl = *(p as *const *const unsafe extern "system" fn(*mut c_void) -> u32);
        (*vtbl.add(2))(p);
    }
}

/// Atomic reference count of active `MFStartup` calls.
static STARTUP_COUNT: AtomicU32 = AtomicU32::new(0);

/// Returns `true` if `MFStartup` has been called at least once without a matching `MFShutdown`.
pub(crate) fn ensure_started() -> bool {
    STARTUP_COUNT.load(Ordering::Acquire) > 0
}

/// `MFStartup(Version, dwFlags)` (`mfapi.h`, Learn).
///
/// Accepts Media Foundation SDK major version 1 (`0x0001_xxxx`, Vista) or 2 (`0x0002_xxxx`, Win7+).
#[unsafe(no_mangle)]
pub extern "system" fn MFStartup(version: u32, _flags: u32) -> Hresult {
    let major = version >> 16;
    if major != 1 && major != 2 {
        return MF_E_BAD_STARTUP_VERSION;
    }
    STARTUP_COUNT.fetch_add(1, Ordering::AcqRel);
    S_OK
}

/// `MFShutdown()` (`mfapi.h`, Learn).
#[unsafe(no_mangle)]
pub extern "system" fn MFShutdown() -> Hresult {
    let _ = STARTUP_COUNT.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
    S_OK
}

/// `MFTEnumEx(guidCategory, Flags, pInputType, pOutputType, pppMFTActivate, pnumMFTActivate)`
/// (`mfapi.h`, Learn): returns `S_OK` with zero matching transforms when no MFTs are registered.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn MFTEnumEx(
    _category: Guid,
    _flags: u32,
    _input_type: *const c_void,
    _output_type: *const c_void,
    ppp_activate: *mut *mut *mut c_void,
    pnum_activate: *mut u32,
) -> Hresult {
    if ppp_activate.is_null() || pnum_activate.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's output pointers.
    unsafe {
        *ppp_activate = core::ptr::null_mut();
        *pnum_activate = 0;
    }
    if !ensure_started() {
        return MF_E_NOT_INITIALIZED;
    }
    S_OK
}

/// `MFTEnum(guidCategory, Flags, pInputType, pOutputType, pAttributes, ppclsidMFT, pcMFTs)`
/// (`mfapi.h`, Learn): returns `S_OK` with zero matching transforms.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn MFTEnum(
    _category: Guid,
    _flags: u32,
    _input_type: *const c_void,
    _output_type: *const c_void,
    _attributes: *mut c_void,
    pp_clsids: *mut *mut Guid,
    pc_mfts: *mut u32,
) -> Hresult {
    if pp_clsids.is_null() || pc_mfts.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's output pointers.
    unsafe {
        *pp_clsids = core::ptr::null_mut();
        *pc_mfts = 0;
    }
    if !ensure_started() {
        return MF_E_NOT_INITIALIZED;
    }
    S_OK
}

/// `MFGetSystemTime()` (`mfapi.h`, Learn): current system time in 100-nanosecond units.
#[unsafe(no_mangle)]
pub extern "system" fn MFGetSystemTime() -> i64 {
    let mut ft = 0u64;
    // SAFETY: valid 8-byte out parameter.
    unsafe { GetSystemTimeAsFileTime(&mut ft) };
    ft as i64
}

/// `MFFrameRateToAverageTimePerFrame(unNumerator, unDenominator, punAverageTimePerFrame)`
/// (`mfapi.h`, Learn).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn MFFrameRateToAverageTimePerFrame(
    numerator: u32,
    denominator: u32,
    out: *mut u64,
) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    if numerator == 0 {
        return E_INVALIDARG;
    }
    let num = u64::from(numerator);
    let den = u64::from(denominator);
    let avg = (den.saturating_mul(10_000_000).saturating_add(num / 2)) / num;
    // SAFETY: caller's out parameter.
    unsafe { *out = avg };
    S_OK
}

/// `MFGetStrideForBitmapInfoHeader(format, dwWidth, plStride)` (`mfapi.h`, Learn).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn MFGetStrideForBitmapInfoHeader(format: u32, width: u32, out: *mut i32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    let w = width as usize;
    let stride = match format {
        // BI_RGB / D3DFMT_X8R8G8B8 (22) / D3DFMT_A8R8G8B8 (21)
        0 | 21 | 22 => w.checked_mul(4),
        // D3DFMT_R8G8B8 (20): 24-bit BGR, DWORD aligned
        20 => w.checked_mul(3).map(|b| (b + 3) & !3),
        // D3DFMT_R5G6B5 (23) / D3DFMT_X1R5G5B5 (24) / YUY2 / UYVY
        23 | 24 | 0x3259_5559 | 0x5956_5955 => w.checked_mul(2),
        // NV12 / YV12 / I420 / IMC1..IMC4
        0x3231_564E | 0x3231_5659 | 0x3032_3449 | 0x3143_4D49..=0x3443_4D49 => Some(w),
        _ => return E_INVALIDARG,
    };
    let Some(s) = stride.and_then(|v| i32::try_from(v).ok()) else {
        return E_INVALIDARG;
    };
    // SAFETY: caller's out parameter.
    unsafe { *out = s };
    S_OK
}

/// The entry point (`DllMain`): nothing to set up.
#[unsafe(no_mangle)]
pub extern "system" fn mfplat_main(_module: *mut u8, _reason: u32, _reserved: *mut u8) -> i32 {
    1
}
