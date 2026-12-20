//! Additional real OLE helpers (`objidl.h`, `combaseapi.h`):
//! - `ReleaseStgMedium`
//! - `CreateILockBytesOnHGlobal`, `GetHGlobalFromILockBytes` (`ILockBytes`)
//! - `CoMarshalInterThreadInterfaceInStream`, `CoGetInterfaceAndReleaseStream`
//! - `WriteClassStm`
//! - `CoGetCurrentProcess`, `CoGetCallerTID`, `CoFreeUnusedLibraries`

use crate::stream::{
    Buf, CreateStreamOnHGlobal, GHND, GlobalAlloc, GlobalFree, GlobalLock, GlobalSize, GlobalUnlock, STGM_READWRITE,
    StatStg, write_all,
};
use crate::{CoTaskMemFree, IID_IUNKNOWN, Locked, release_unknown};
use alloc::boxed::Box;
use core::ffi::c_void;
use core::sync::atomic::{AtomicU32, Ordering};
use poly_com::guid::Guid;
use poly_com::hresult::{
    E_INVALIDARG, E_NOINTERFACE, E_OUTOFMEMORY, E_POINTER, Hresult, S_FALSE, S_OK, STG_E_INVALIDFUNCTION,
    STG_E_INVALIDPOINTER,
};
use poly_com::memstream::STREAM_SEEK_SET;
use poly_com::ole::{StgMediumRelease, TYMED_NULL, stg_medium_release_action};

/// `STGTY_LOCKBYTES` (`objidl.h`).
const STGTY_LOCKBYTES: u32 = 3;
/// `MSHCTX_INPROC` (`wtypesbase.h`).
const MSHCTX_INPROC: u32 = 3;
/// `MSHLFLAGS_NORMAL` (`wtypesbase.h`).
const MSHLFLAGS_NORMAL: u32 = 0;

/// `IID_ILockBytes` (`objidl.h`): `{0000000A-0000-0000-C000-000000000046}`.
const IID_ILOCK_BYTES: Guid = Guid { data1: 0x0A, data2: 0, data3: 0, data4: [0xC0, 0, 0, 0, 0, 0, 0, 0x46] };

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetCurrentProcessId() -> u32;
}

// ----- ReleaseStgMedium ----------------------------------------------------------------

/// `STGMEDIUM` (`objidl.h`).
#[repr(C)]
pub struct StgMedium {
    tymed: u32,
    data: *mut c_void,
    punk_for_release: *mut c_void,
}

/// `ReleaseStgMedium(pmedium)` (`objidl.h`, Learn).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ReleaseStgMedium(pmedium: *mut StgMedium) {
    if pmedium.is_null() {
        return;
    }
    // SAFETY: caller's `STGMEDIUM`.
    unsafe {
        let m = &mut *pmedium;
        let has_unk = !m.punk_for_release.is_null();
        match stg_medium_release_action(m.tymed, has_unk) {
            StgMediumRelease::Nothing => {}
            StgMediumRelease::ReleaseUnk => {
                release_unknown(m.punk_for_release);
            }
            StgMediumRelease::GlobalFree => {
                if !m.data.is_null() {
                    GlobalFree(m.data);
                }
            }
            StgMediumRelease::CoTaskMemFree => {
                CoTaskMemFree(m.data);
            }
            StgMediumRelease::ReleaseInterface => {
                if !m.data.is_null() {
                    release_unknown(m.data);
                }
            }
            StgMediumRelease::DeleteGdiObject | StgMediumRelease::DeleteEnhMetaFile => {
                // GDI32 is not linked by ole32; clear the medium descriptor cleanly.
            }
        }
        m.tymed = TYMED_NULL;
        m.data = core::ptr::null_mut();
        m.punk_for_release = core::ptr::null_mut();
    }
}

// ----- ILockBytes on HGLOBAL -----------------------------------------------------------

#[repr(C)]
struct HGlobalLockBytes {
    vtbl: *const LockBytesVtbl,
    refs: AtomicU32,
    buf: Locked<Buf>,
}

#[repr(C)]
struct LockBytesVtbl {
    qi: unsafe extern "system" fn(*mut HGlobalLockBytes, *const Guid, *mut *mut c_void) -> Hresult,
    add_ref: unsafe extern "system" fn(*mut HGlobalLockBytes) -> u32,
    release: unsafe extern "system" fn(*mut HGlobalLockBytes) -> u32,
    read_at: unsafe extern "system" fn(*mut HGlobalLockBytes, u64, *mut c_void, u32, *mut u32) -> Hresult,
    write_at: unsafe extern "system" fn(*mut HGlobalLockBytes, u64, *const c_void, u32, *mut u32) -> Hresult,
    flush: unsafe extern "system" fn(*mut HGlobalLockBytes) -> Hresult,
    set_size: unsafe extern "system" fn(*mut HGlobalLockBytes, u64) -> Hresult,
    lock_region: unsafe extern "system" fn(*mut HGlobalLockBytes, u64, u64, u32) -> Hresult,
    unlock_region: unsafe extern "system" fn(*mut HGlobalLockBytes, u64, u64, u32) -> Hresult,
    stat: unsafe extern "system" fn(*mut HGlobalLockBytes, *mut StatStg, u32) -> Hresult,
}

// SAFETY: immutable table of function pointers.
unsafe impl Sync for LockBytesVtbl {}

static LOCK_BYTES_VTBL: LockBytesVtbl = LockBytesVtbl {
    qi: lb_qi,
    add_ref: lb_add_ref,
    release: lb_release,
    read_at: lb_read_at,
    write_at: lb_write_at,
    flush: lb_flush,
    set_size: lb_set_size,
    lock_region: lb_lock_region,
    unlock_region: lb_unlock_region,
    stat: lb_stat,
};

unsafe extern "system" fn lb_qi(this: *mut HGlobalLockBytes, iid: *const Guid, out: *mut *mut c_void) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's out parameter and IID; live object.
    unsafe {
        *out = core::ptr::null_mut();
        if iid.is_null() {
            return E_POINTER;
        }
        let g = *iid;
        if g == IID_IUNKNOWN || g == IID_ILOCK_BYTES {
            (*this).refs.fetch_add(1, Ordering::AcqRel);
            *out = this.cast();
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn lb_add_ref(this: *mut HGlobalLockBytes) -> u32 {
    // SAFETY: live object.
    unsafe { (*this).refs.fetch_add(1, Ordering::AcqRel) + 1 }
}

unsafe extern "system" fn lb_release(this: *mut HGlobalLockBytes) -> u32 {
    // SAFETY: live object created with `Box::into_raw`.
    let n = unsafe { (*this).refs.fetch_sub(1, Ordering::AcqRel) } - 1;
    if n == 0 {
        // SAFETY: last reference.
        drop(unsafe { Box::from_raw(this) });
    }
    n
}

unsafe extern "system" fn lb_read_at(
    this: *mut HGlobalLockBytes,
    offset: u64,
    pv: *mut c_void,
    cb: u32,
    pcb_read: *mut u32,
) -> Hresult {
    if pv.is_null() && cb > 0 {
        return STG_E_INVALIDPOINTER;
    }
    // SAFETY: live object.
    let read = unsafe { &*this }.buf.with(|b| {
        let Some(pos) = usize::try_from(offset).ok() else {
            return 0;
        };
        let avail = b.len.saturating_sub(pos);
        let n = (cb as usize).min(avail);
        if n > 0 && !b.hglobal.is_null() {
            // SAFETY: `pos + n <= b.len <= b.cap`; `pv` has `cb >= n` writable bytes.
            unsafe {
                let src = GlobalLock(b.hglobal);
                if !src.is_null() {
                    core::ptr::copy_nonoverlapping(src.add(pos), pv.cast(), n);
                }
                GlobalUnlock(b.hglobal);
            }
        }
        n
    });
    if !pcb_read.is_null() {
        // SAFETY: caller's out parameter.
        unsafe { *pcb_read = read as u32 };
    }
    S_OK
}

unsafe extern "system" fn lb_write_at(
    this: *mut HGlobalLockBytes,
    offset: u64,
    pv: *const c_void,
    cb: u32,
    pcb_written: *mut u32,
) -> Hresult {
    if pv.is_null() && cb > 0 {
        return STG_E_INVALIDPOINTER;
    }
    let Some(pos) = usize::try_from(offset).ok() else {
        return E_OUTOFMEMORY;
    };
    let Some(end) = pos.checked_add(cb as usize) else {
        return E_OUTOFMEMORY;
    };
    // SAFETY: live object.
    let res = unsafe { &*this }.buf.with(|b| -> Result<(), Hresult> {
        b.ensure_cap(end)?;
        if !b.hglobal.is_null() {
            // SAFETY: `end <= b.cap`; `pv` has `cb` readable bytes.
            unsafe {
                let dst = GlobalLock(b.hglobal);
                if dst.is_null() {
                    return Err(E_OUTOFMEMORY);
                }
                if pos > b.len {
                    core::ptr::write_bytes(dst.add(b.len), 0, pos - b.len);
                }
                if cb > 0 {
                    core::ptr::copy_nonoverlapping(pv.cast::<u8>(), dst.add(pos), cb as usize);
                }
                GlobalUnlock(b.hglobal);
            }
        }
        if end > b.len {
            b.len = end;
        }
        Ok(())
    });
    if let Err(hr) = res {
        if !pcb_written.is_null() {
            // SAFETY: caller's out parameter.
            unsafe { *pcb_written = 0 };
        }
        return hr;
    }
    if !pcb_written.is_null() {
        // SAFETY: caller's out parameter.
        unsafe { *pcb_written = cb };
    }
    S_OK
}

unsafe extern "system" fn lb_flush(_this: *mut HGlobalLockBytes) -> Hresult {
    S_OK
}

unsafe extern "system" fn lb_set_size(this: *mut HGlobalLockBytes, new_size: u64) -> Hresult {
    let Some(n) = usize::try_from(new_size).ok() else {
        return E_OUTOFMEMORY;
    };
    // SAFETY: live object.
    let res = unsafe { &*this }.buf.with(|b| -> Result<(), Hresult> {
        if n > b.len {
            b.ensure_cap(n)?;
            if !b.hglobal.is_null() {
                // SAFETY: `n <= b.cap`.
                unsafe {
                    let dst = GlobalLock(b.hglobal);
                    if !dst.is_null() {
                        core::ptr::write_bytes(dst.add(b.len), 0, n - b.len);
                    }
                    GlobalUnlock(b.hglobal);
                }
            }
        }
        b.len = n;
        Ok(())
    });
    res.err().unwrap_or(S_OK)
}

unsafe extern "system" fn lb_lock_region(_this: *mut HGlobalLockBytes, _off: u64, _cb: u64, _kind: u32) -> Hresult {
    STG_E_INVALIDFUNCTION
}

unsafe extern "system" fn lb_unlock_region(_this: *mut HGlobalLockBytes, _off: u64, _cb: u64, _kind: u32) -> Hresult {
    STG_E_INVALIDFUNCTION
}

unsafe extern "system" fn lb_stat(this: *mut HGlobalLockBytes, out: *mut StatStg, _flag: u32) -> Hresult {
    if out.is_null() {
        return STG_E_INVALIDPOINTER;
    }
    // SAFETY: live object.
    let len = unsafe { &*this }.buf.with(|b| b.len as u64);
    // SAFETY: caller's STATSTG.
    unsafe {
        out.write(StatStg {
            pwcs_name: core::ptr::null_mut(),
            type_: STGTY_LOCKBYTES,
            cb_size: len,
            mtime: [0, 0],
            ctime: [0, 0],
            atime: [0, 0],
            grf_mode: STGM_READWRITE,
            grf_locks_supported: 0,
            clsid: Guid::default(),
            grf_state_bits: 0,
            reserved: 0,
        });
    }
    S_OK
}

/// `CreateILockBytesOnHGlobal(hGlobal, fDeleteOnRelease, pplkbyt)` (`objidl.h`, Learn).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CreateILockBytesOnHGlobal(
    hglobal: *mut c_void,
    delete_on_release: i32,
    out: *mut *mut c_void,
) -> Hresult {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's out parameter.
    unsafe { *out = core::ptr::null_mut() };
    let (h, len, cap) = if hglobal.is_null() {
        // SAFETY: kernel32's GlobalAlloc.
        let h = unsafe { GlobalAlloc(GHND, 0) };
        if h.is_null() {
            return E_OUTOFMEMORY;
        }
        (h, 0, 0)
    } else {
        // SAFETY: caller's HGLOBAL.
        let n = unsafe { GlobalSize(hglobal) };
        (hglobal, n, n)
    };
    let lb = Box::into_raw(Box::new(HGlobalLockBytes {
        vtbl: &LOCK_BYTES_VTBL,
        refs: AtomicU32::new(1),
        buf: Locked::new(Buf { hglobal: h, len, cap, delete_on_release: delete_on_release != 0 }),
    }));
    // SAFETY: caller's out parameter.
    unsafe { *out = lb.cast() };
    S_OK
}

/// `GetHGlobalFromILockBytes(plkbyt, phglobal)` (`objidl.h`, Learn).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetHGlobalFromILockBytes(plkbyt: *mut c_void, out: *mut *mut c_void) -> Hresult {
    if plkbyt.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's out parameter.
    unsafe { *out = core::ptr::null_mut() };
    // SAFETY: caller's COM pointer; verify its vtable matches ours.
    let v = unsafe { *(plkbyt as *const usize) };
    if v != (&raw const LOCK_BYTES_VTBL) as usize {
        return E_INVALIDARG;
    }
    // SAFETY: verified above to be one of our `HGlobalLockBytes` instances.
    let h = unsafe { &*(plkbyt as *const HGlobalLockBytes) }.buf.with(|b| b.hglobal);
    // SAFETY: caller's out parameter.
    unsafe { *out = h };
    S_OK
}

// ----- inter-thread stream marshaling --------------------------------------------------

/// `CoMarshalInterThreadInterfaceInStream(riid, pUnk, ppStm)` (`combaseapi.h`, Learn).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CoMarshalInterThreadInterfaceInStream(
    riid: *const Guid,
    punk: *mut c_void,
    ppstm: *mut *mut c_void,
) -> Hresult {
    if ppstm.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's out parameter.
    unsafe { *ppstm = core::ptr::null_mut() };
    if riid.is_null() || punk.is_null() {
        return E_INVALIDARG;
    }
    let mut stm: *mut c_void = core::ptr::null_mut();
    // SAFETY: creates a stream owned by `stm`.
    let hr = unsafe { CreateStreamOnHGlobal(core::ptr::null_mut(), 1, &mut stm) };
    if hr < 0 {
        return hr;
    }
    // SAFETY: marshal `punk` into `stm` for in-process inter-apartment use.
    let hr = unsafe {
        crate::oop::marshal::CoMarshalInterface(stm, riid, punk, MSHCTX_INPROC, core::ptr::null_mut(), MSHLFLAGS_NORMAL)
    };
    if hr < 0 {
        // SAFETY: release our stream on error.
        unsafe { release_unknown(stm) };
        return hr;
    }
    // Rewind stream to offset 0 (IStream::Seek is vtable slot 5).
    let mut new_pos = 0u64;
    // SAFETY: `stm` is our `HGlobalStream`; slot 5 is `IStream::Seek`.
    let seek_hr = unsafe {
        let vtbl = *(stm as *const *const usize);
        let seek: unsafe extern "system" fn(*mut c_void, i64, u32, *mut u64) -> Hresult =
            core::mem::transmute(*vtbl.add(5));
        seek(stm, 0, STREAM_SEEK_SET, &mut new_pos)
    };
    if seek_hr < 0 {
        // SAFETY: release our stream on error.
        unsafe { release_unknown(stm) };
        return seek_hr;
    }
    // SAFETY: caller's out parameter receives our stream reference.
    unsafe { *ppstm = stm };
    S_OK
}

/// `CoGetInterfaceAndReleaseStream(pStm, riid, ppv)` (`combaseapi.h`, Learn).
///
/// Always releases `pStm` when non-NULL, even if unmarshaling fails.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CoGetInterfaceAndReleaseStream(
    pstm: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> Hresult {
    if ppv.is_null() {
        if !pstm.is_null() {
            // SAFETY: Learn requires releasing `pstm` even on failure.
            unsafe { release_unknown(pstm) };
        }
        return E_POINTER;
    }
    // SAFETY: caller's out parameter.
    unsafe { *ppv = core::ptr::null_mut() };
    if pstm.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: unmarshal from `pstm`, then unconditionally release `pstm`.
    let hr = unsafe { crate::oop::marshal::CoUnmarshalInterface(pstm, riid, ppv) };
    // SAFETY: Learn: `pstm` is always released by this function.
    unsafe { release_unknown(pstm) };
    hr
}

// ----- WriteClassStm and small COM utilities -------------------------------------------

/// `WriteClassStm(pStm, rclsid)` (`combaseapi.h`, Learn): writes the 16-byte `CLSID` into `pStm`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WriteClassStm(pstm: *mut c_void, rclsid: *const Guid) -> Hresult {
    if pstm.is_null() || rclsid.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `rclsid` points to a 16-byte `Guid`; `pstm` is an `IStream*`.
    let bytes = unsafe { core::slice::from_raw_parts(rclsid.cast::<u8>(), 16) };
    // SAFETY: `pstm` is the caller's stream.
    unsafe { write_all(pstm, bytes) }
}

/// `CoGetCurrentProcess()` (`combaseapi.h`, Learn): returns a unique nonzero value for the
/// current process.
#[unsafe(no_mangle)]
pub extern "system" fn CoGetCurrentProcess() -> u32 {
    // SAFETY: no preconditions.
    let pid = unsafe { GetCurrentProcessId() };
    if pid == 0 { 1 } else { pid }
}

/// `CoGetCallerTID(lpdwTID)` (`combaseapi.h`, Learn): writes 0 and returns `S_FALSE` when there
/// is no cross-apartment caller on the stack.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CoGetCallerTID(tid_out: *mut u32) -> Hresult {
    if tid_out.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller's out parameter.
    unsafe { *tid_out = 0 };
    S_FALSE
}

/// `CoFreeUnusedLibraries()` (`combaseapi.h`, Learn): no dynamic DLL unloading is tracked here.
#[unsafe(no_mangle)]
pub extern "system" fn CoFreeUnusedLibraries() {}
