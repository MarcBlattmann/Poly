//! `SHCreateMemStream` (ordinal 12, `shlwapi.h`): an in-memory COM `IStream` object
//! (`objidlbase.h`). Supports `IUnknown`, `ISequentialStream`, and `IStream` (`Read`, `Write`,
//! `Seek`, `SetSize`, `CopyTo`, `Commit`, `Revert`, `LockRegion`, `UnlockRegion`, `Stat`, `Clone`).
//!
//! Sources (clean-room, `CLEAN_ROOM.md`): Microsoft Learn public documentation and public SDK
//! headers (`shlwapi.h`, `objidlbase.h`, `winerror.h`).

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

const S_OK: i32 = 0;
const S_FALSE: i32 = 1;
const E_NOTIMPL: i32 = 0x8000_4001_u32 as i32;
const E_NOINTERFACE: i32 = 0x8000_4002_u32 as i32;
const E_POINTER: i32 = 0x8000_4003_u32 as i32;
const E_INVALIDARG: i32 = 0x8007_0057_u32 as i32;
const STG_E_INVALIDFUNCTION: i32 = 0x8003_0001_u32 as i32;
const STG_E_INVALIDPOINTER: i32 = 0x8003_0009_u32 as i32;
const STG_E_SEEKERROR: i32 = 0x8003_0019_u32 as i32;

const STREAM_SEEK_SET: u32 = 0;
const STREAM_SEEK_CUR: u32 = 1;
const STREAM_SEEK_END: u32 = 2;

const STGTY_STREAM: u32 = 2;
const STATFLAG_NONAME: u32 = 1;

const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
    let a = d1.to_le_bytes();
    let b = d2.to_le_bytes();
    let c = d3.to_le_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4], d4[5], d4[6], d4[7]]
}

const IID_IUNKNOWN: [u8; 16] = guid(0x0000_0000, 0x0000, 0x0000, [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46]);
const IID_ISEQUENTIALSTREAM: [u8; 16] =
    guid(0x0C73_3A30, 0x2A1C, 0x11CE, [0xAD, 0xE5, 0x00, 0xAA, 0x00, 0x44, 0x77, 0x3D]);
const IID_ISTREAM: [u8; 16] = guid(0x0000_000C, 0x0000, 0x0000, [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46]);

struct MemState {
    data: Vec<u8>,
    pos: usize,
}

struct SpinLock<T> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

// SAFETY: `data` is exclusively accessed while `locked` is held.
unsafe impl<T: Send> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    fn new(val: T) -> Self {
        Self { locked: AtomicBool::new(false), data: UnsafeCell::new(val) }
    }
    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        while self.locked.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            core::hint::spin_loop();
        }
        // SAFETY: `locked` is exclusively held.
        let r = f(unsafe { &mut *self.data.get() });
        self.locked.store(false, Ordering::Release);
        r
    }
}

#[repr(C)]
struct StreamVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const [u8; 16], *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    read: unsafe extern "system" fn(*mut c_void, *mut u8, u32, *mut u32) -> i32,
    write: unsafe extern "system" fn(*mut c_void, *const u8, u32, *mut u32) -> i32,
    seek: unsafe extern "system" fn(*mut c_void, i64, u32, *mut u64) -> i32,
    set_size: unsafe extern "system" fn(*mut c_void, u64) -> i32,
    copy_to: unsafe extern "system" fn(*mut c_void, *mut c_void, u64, *mut u64, *mut u64) -> i32,
    commit: unsafe extern "system" fn(*mut c_void, u32) -> i32,
    revert: unsafe extern "system" fn(*mut c_void) -> i32,
    lock_region: unsafe extern "system" fn(*mut c_void, u64, u64, u32) -> i32,
    unlock_region: unsafe extern "system" fn(*mut c_void, u64, u64, u32) -> i32,
    stat: unsafe extern "system" fn(*mut c_void, *mut u8, u32) -> i32,
    clone: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
}

#[repr(C)]
struct MemStream {
    vtbl: *const StreamVtbl,
    refs: AtomicU32,
    state: SpinLock<MemState>,
}

static MEM_STREAM_VTBL: StreamVtbl = StreamVtbl {
    query_interface: ms_query_interface,
    add_ref: ms_add_ref,
    release: ms_release,
    read: ms_read,
    write: ms_write,
    seek: ms_seek,
    set_size: ms_set_size,
    copy_to: ms_copy_to,
    commit: ms_commit,
    revert: ms_revert,
    lock_region: ms_lock_region,
    unlock_region: ms_unlock_region,
    stat: ms_stat,
    clone: ms_clone,
};

pub fn create(data: Vec<u8>, pos: usize) -> *mut u8 {
    Box::into_raw(Box::new(MemStream {
        vtbl: &MEM_STREAM_VTBL,
        refs: AtomicU32::new(1),
        state: SpinLock::new(MemState { data, pos }),
    }))
    .cast::<u8>()
}

unsafe extern "system" fn ms_query_interface(this: *mut c_void, riid: *const [u8; 16], ppv: *mut *mut c_void) -> i32 {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppv` is checked non-null.
    unsafe { ppv.write(core::ptr::null_mut()) };
    if riid.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `riid` points to a 16-byte IID.
    let iid = unsafe { riid.read_unaligned() };
    if iid == IID_IUNKNOWN || iid == IID_ISEQUENTIALSTREAM || iid == IID_ISTREAM {
        // SAFETY: `this` is a live `MemStream`.
        unsafe {
            ms_add_ref(this);
            ppv.write(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn ms_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `MemStream`.
    unsafe { &*this.cast::<MemStream>() }.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn ms_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `MemStream` allocated by `Box::into_raw`.
    unsafe {
        let obj = &*this.cast::<MemStream>();
        let prev = obj.refs.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            core::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(this.cast::<MemStream>()));
        }
        prev - 1
    }
}

unsafe extern "system" fn ms_read(this: *mut c_void, pv: *mut u8, cb: u32, read_out: *mut u32) -> i32 {
    if pv.is_null() && cb > 0 {
        return STG_E_INVALIDPOINTER;
    }
    // SAFETY: `this` is a live `MemStream`.
    let obj = unsafe { &*this.cast::<MemStream>() };
    let n = obj.state.with(|st| {
        let avail = st.data.len().saturating_sub(st.pos);
        let n = avail.min(cb as usize);
        if n > 0 {
            // SAFETY: `pv` holds `cb >= n` writable bytes.
            unsafe { core::ptr::copy_nonoverlapping(st.data.as_ptr().add(st.pos), pv, n) };
            st.pos += n;
        }
        n
    });
    if !read_out.is_null() {
        // SAFETY: `read_out` checked non-null.
        unsafe { read_out.write_unaligned(n as u32) };
    }
    if n < cb as usize { S_FALSE } else { S_OK }
}

unsafe extern "system" fn ms_write(this: *mut c_void, pv: *const u8, cb: u32, written_out: *mut u32) -> i32 {
    if pv.is_null() && cb > 0 {
        return STG_E_INVALIDPOINTER;
    }
    // SAFETY: `this` is a live `MemStream`.
    let obj = unsafe { &*this.cast::<MemStream>() };
    let n = cb as usize;
    obj.state.with(|st| {
        if n > 0 {
            let end = st.pos.saturating_add(n);
            if end > st.data.len() {
                st.data.resize(end, 0);
            }
            // SAFETY: `pv` holds `n` readable bytes; `st.data[st.pos..st.pos + n]` is allocated.
            unsafe { core::ptr::copy_nonoverlapping(pv, st.data.as_mut_ptr().add(st.pos), n) };
            st.pos += n;
        }
    });
    if !written_out.is_null() {
        // SAFETY: `written_out` checked non-null.
        unsafe { written_out.write_unaligned(cb) };
    }
    S_OK
}

unsafe extern "system" fn ms_seek(this: *mut c_void, move_: i64, origin: u32, new_pos: *mut u64) -> i32 {
    // SAFETY: `this` is a live `MemStream`.
    let obj = unsafe { &*this.cast::<MemStream>() };
    let res = obj.state.with(|st| {
        let base = match origin {
            STREAM_SEEK_SET => 0i128,
            STREAM_SEEK_CUR => st.pos as i128,
            STREAM_SEEK_END => st.data.len() as i128,
            _ => return Err(E_INVALIDARG),
        };
        let target = base + i128::from(move_);
        if target < 0 || target > usize::MAX as i128 {
            return Err(STG_E_SEEKERROR);
        }
        st.pos = target as usize;
        Ok(st.pos as u64)
    });
    match res {
        Ok(pos) => {
            if !new_pos.is_null() {
                // SAFETY: `new_pos` checked non-null.
                unsafe { new_pos.write_unaligned(pos) };
            }
            S_OK
        }
        Err(hr) => hr,
    }
}

unsafe extern "system" fn ms_set_size(this: *mut c_void, new_size: u64) -> i32 {
    if new_size > usize::MAX as u64 {
        return E_INVALIDARG;
    }
    // SAFETY: `this` is a live `MemStream`.
    let obj = unsafe { &*this.cast::<MemStream>() };
    obj.state.with(|st| st.data.resize(new_size as usize, 0));
    S_OK
}

unsafe extern "system" fn ms_copy_to(
    this: *mut c_void,
    stm: *mut c_void,
    cb: u64,
    read_out: *mut u64,
    written_out: *mut u64,
) -> i32 {
    if stm.is_null() {
        return STG_E_INVALIDPOINTER;
    }
    // SAFETY: `this` is a live `MemStream`.
    let obj = unsafe { &*this.cast::<MemStream>() };
    let chunk = obj.state.with(|st| {
        let avail = st.data.len().saturating_sub(st.pos) as u64;
        let n = avail.min(cb) as usize;
        let copy = st.data[st.pos..st.pos + n].to_vec();
        st.pos += n;
        copy
    });
    let mut written = 0u32;
    // SAFETY: `stm` is a caller-supplied `IStream`; slot 4 of its vtable is `Write`.
    let hr = unsafe {
        let vtbl = stm.cast::<*const StreamVtbl>().read();
        ((*vtbl).write)(stm, chunk.as_ptr(), chunk.len() as u32, &mut written)
    };
    if !read_out.is_null() {
        // SAFETY: `read_out` checked non-null.
        unsafe { read_out.write_unaligned(chunk.len() as u64) };
    }
    if !written_out.is_null() {
        // SAFETY: `written_out` checked non-null.
        unsafe { written_out.write_unaligned(u64::from(written)) };
    }
    hr
}

unsafe extern "system" fn ms_commit(_this: *mut c_void, _flags: u32) -> i32 {
    S_OK
}

unsafe extern "system" fn ms_revert(_this: *mut c_void) -> i32 {
    S_OK
}

unsafe extern "system" fn ms_lock_region(_this: *mut c_void, _off: u64, _cb: u64, _lock_type: u32) -> i32 {
    STG_E_INVALIDFUNCTION
}

unsafe extern "system" fn ms_unlock_region(_this: *mut c_void, _off: u64, _cb: u64, _lock_type: u32) -> i32 {
    STG_E_INVALIDFUNCTION
}

unsafe extern "system" fn ms_stat(this: *mut c_void, statstg: *mut u8, grf_stat_flag: u32) -> i32 {
    if statstg.is_null() {
        return STG_E_INVALIDPOINTER;
    }
    // `STATSTG` (`objidlbase.h`): 80 bytes on x64 (`pwcsName` 0, `type` 8, `cbSize` 16, ...).
    // SAFETY: `this` is live; `statstg` is writable.
    let size = unsafe { &*this.cast::<MemStream>() }.state.with(|st| st.data.len() as u64);
    let _ = grf_stat_flag & STATFLAG_NONAME;
    // SAFETY: zero-init `STATSTG` (80 bytes on x64, 72 on x86) and populate `type` & `cbSize`.
    unsafe {
        let len = if core::mem::size_of::<usize>() == 8 { 80 } else { 72 };
        core::ptr::write_bytes(statstg, 0, len);
        let ty_off = core::mem::size_of::<usize>();
        let sz_off = if core::mem::size_of::<usize>() == 8 { 16 } else { 8 };
        statstg.add(ty_off).cast::<u32>().write_unaligned(STGTY_STREAM);
        statstg.add(sz_off).cast::<u64>().write_unaligned(size);
    }
    S_OK
}

unsafe extern "system" fn ms_clone(this: *mut c_void, ppstm: *mut *mut c_void) -> i32 {
    if ppstm.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `MemStream`.
    let (data, pos) = unsafe { &*this.cast::<MemStream>() }.state.with(|st| (st.data.clone(), st.pos));
    let cloned = create(data, pos).cast::<c_void>();
    if cloned.is_null() {
        return E_NOTIMPL;
    }
    // SAFETY: `ppstm` checked non-null.
    unsafe { ppstm.write(cloned) };
    S_OK
}
