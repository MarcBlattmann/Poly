//! Thread-local and fiber-local storage (Learn's `processthreadsapi.h`
//! TLS pages and `fibersapi.h`), ADR 0079's second slice.
//!
//! TLS values live where `winternl.h` puts them: `TEB.TlsSlots[64]` and
//! the 1,024 `TlsExpansionSlots` (allocated from the process heap the first
//! time a thread stores one), `poly_kernelbase::tls`. `kernelbase` keeps
//! the list of the process's threads' TEBs (from its `DllMain`'s attach
//! and detach notifications, which our `ntdll` sends, ADR 0071) so
//! `TlsFree` can clear an index in every thread: a reused index starts at
//! zero, as Learn says.
//!
//! FLS: Poly has no fibers yet, so each thread has one set of FLS values,
//! kept here by TEB. A thread's callbacks run (for its non-null values)
//! when it detaches, and `FlsFree` runs the index's callback for every
//! thread's non-null value (to be confirmed by the spec agent: Learn says
//! the callback runs "when the fiber is deleted, when the thread exits,
//! and when an FLS index is freed").

use crate::base::*;
use crate::nt;
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use poly_kernelbase::error::*;
use poly_kernelbase::tls::{self, FlsBitmap, FlsThreadData, Indices, Slot};
use poly_rtl::critsec::CriticalSection;

/// `PFLS_CALLBACK_FUNCTION`.
type FlsCallback = unsafe extern "system" fn(*mut u8);

/// Lock-free allocation bitmap mirroring `Storage.fls` so `FlsGetValue`/`FlsGetValue2`/`FlsSetValue`
/// never acquire `SHARED.lock` on the hot path.
static FLS_BITMAP: FlsBitmap = FlsBitmap::new();

struct Storage {
    tls: Option<Indices>,
    fls: Option<Indices>,
    callbacks: BTreeMap<u32, usize>,
    /// Live threads' `FlsThreadData` pointers (by TEB), kept so `FlsFree` can clear slots
    /// across all live threads while `SHARED.lock` prevents concurrent `thread_detach` teardown.
    fls_threads: BTreeMap<u64, usize>,
    /// Every live thread's TEB.
    tebs: Vec<u64>,
}

struct Shared {
    lock: CriticalSection,
    state: UnsafeCell<Storage>,
}

// SAFETY: `state` is only touched with `lock` held (`with`).
unsafe impl Sync for Shared {}

static SHARED: Shared = Shared {
    lock: CriticalSection::new(),
    state: UnsafeCell::new(Storage {
        tls: None,
        fls: None,
        callbacks: BTreeMap::new(),
        fls_threads: BTreeMap::new(),
        tebs: Vec::new(),
    }),
};

/// Run `f` with the storage state under its lock. `f` must not call
/// anything that takes it again.
fn with<R>(f: impl FnOnce(&mut Storage) -> R) -> R {
    let cs = &SHARED.lock as *const CriticalSection as *mut CriticalSection;
    // SAFETY: a static critical section.
    unsafe { nt::RtlEnterCriticalSection(cs) };
    // SAFETY: the lock gives exclusive access.
    let r = f(unsafe { &mut *SHARED.state.get() });
    // SAFETY: we entered it.
    unsafe { nt::RtlLeaveCriticalSection(cs) };
    r
}

/// The address of TLS `index`'s value in the thread whose TEB is `teb`;
/// `create` allocates the expansion slots if they are missing. `None` if
/// they are and `create` is false (the value is zero).
fn slot_address(teb: u64, index: u32, create: bool) -> Option<*mut usize> {
    match tls::slot(index)? {
        Slot::Teb(off) => Some((teb + off) as *mut usize),
        Slot::Expansion(i) => {
            let at = (teb + tls::TEB_TLS_EXPANSION_SLOTS) as *mut *mut usize;
            // SAFETY: a field of a live TEB.
            let mut array = unsafe { at.read() };
            if array.is_null() {
                if !create {
                    return None;
                }
                const HEAP_ZERO_MEMORY: u32 = 0x8;
                let bytes = tls::TLS_EXPANSION_SLOTS as usize * 8;
                // SAFETY: a valid heap.
                array = unsafe { nt::RtlAllocateHeap(process_heap(), HEAP_ZERO_MEMORY, bytes) } as *mut usize;
                if array.is_null() {
                    return None;
                }
                // SAFETY: as above.
                unsafe { at.write(array) };
            }
            // SAFETY: `i` < 1024, the array's length.
            Some(unsafe { array.add(i) })
        }
    }
}

/// A thread starts (`DLL_PROCESS_ATTACH` for the first, then
/// `DLL_THREAD_ATTACH`).
pub fn thread_attach() {
    let me = teb();
    with(|s| {
        if !s.tebs.contains(&me) {
            s.tebs.push(me);
        }
    });
}

/// This thread's `TEB.FlsData` pointer (`null` if this thread has never set an FLS value).
#[inline]
fn fls_data(me: u64) -> *mut FlsThreadData {
    let at = (me + tls::TEB_FLS_DATA) as *const *mut FlsThreadData;
    // SAFETY: `TEB_FLS_DATA` is a field of the current thread's live TEB.
    unsafe { at.read() }
}

/// Allocate and publish `FlsThreadData` for the current thread (slow path, at most once per thread).
#[cold]
fn ensure_fls_data(me: u64) -> *mut FlsThreadData {
    let ptr = Box::into_raw(FlsThreadData::new_boxed());
    let at = (me + tls::TEB_FLS_DATA) as *mut *mut FlsThreadData;
    // SAFETY: `TEB_FLS_DATA` is a field of the current thread's live TEB.
    unsafe { at.write(ptr) };
    with(|s| {
        s.fls_threads.insert(me, ptr as usize);
    });
    ptr
}

/// A thread ends (`DLL_THREAD_DETACH`): its FLS callbacks, then its
/// expansion slots and its place in the list go.
pub fn thread_detach() {
    let me = teb();
    let fls_slot = (me + tls::TEB_FLS_DATA) as *mut *mut FlsThreadData;
    // SAFETY: this thread's TEB; clearing before teardown prevents callbacks from seeing a freed table.
    unsafe { fls_slot.write(core::ptr::null_mut()) };
    let (fls_ptr, callbacks) = with(|s| {
        s.tebs.retain(|&t| t != me);
        (s.fls_threads.remove(&me), s.callbacks.clone())
    });
    if let Some(ptr) = fls_ptr {
        // SAFETY: unlinked from `fls_threads` under `SHARED.lock` and cleared from this thread's TEB.
        let td = unsafe { Box::from_raw(ptr as *mut FlsThreadData) };
        let mut pending = Vec::new();
        td.drain_non_zero(|i, v| {
            if let Some(&cb) = callbacks.get(&i) {
                pending.push((cb, v));
            }
        });
        drop(td);
        for (cb, v) in pending {
            // SAFETY: the callback the program registered with FlsAlloc.
            unsafe { core::mem::transmute::<usize, FlsCallback>(cb)(v as *mut u8) };
        }
    }
    let at = (me + tls::TEB_TLS_EXPANSION_SLOTS) as *mut *mut u8;
    // SAFETY: this thread's TEB; the array came from the process heap.
    unsafe {
        let array = at.read();
        if !array.is_null() {
            at.write(core::ptr::null_mut());
            nt::RtlFreeHeap(process_heap(), 0, array);
        }
    }
}

/// `TlsAlloc`: the lowest free index, or `TLS_OUT_OF_INDEXES` with
/// `ERROR_NO_MORE_ITEMS`.
#[unsafe(no_mangle)]
pub extern "system" fn TlsAlloc() -> u32 {
    match with(|s| s.tls.get_or_insert_with(|| Indices::new(tls::TLS_MAXIMUM)).alloc()) {
        Some(i) => i,
        None => fail(ERROR_NO_MORE_ITEMS, tls::TLS_OUT_OF_INDEXES),
    }
}

/// `TlsFree`: the index's slot is cleared in every thread.
#[unsafe(no_mangle)]
pub extern "system" fn TlsFree(index: u32) -> i32 {
    with(|s| {
        if !s.tls.as_mut().is_some_and(|t| t.free(index)) {
            return fail(ERROR_INVALID_PARAMETER, FALSE);
        }
        for &t in &s.tebs {
            if let Some(p) = slot_address(t, index, false) {
                // SAFETY: a slot of a live thread's TEB (or its array).
                unsafe { p.write(0) };
            }
        }
        TRUE
    })
}

/// `TlsGetValue`: Learn: on success the last error is cleared (so a zero
/// value can be told from a failure). An index out of range is
/// `ERROR_INVALID_PARAMETER`; an in-range index is not checked for being
/// allocated (to be confirmed).
#[unsafe(no_mangle)]
pub extern "system" fn TlsGetValue(index: u32) -> *mut u8 {
    if index >= tls::TLS_MAXIMUM {
        return fail(ERROR_INVALID_PARAMETER, core::ptr::null_mut());
    }
    set_last_error(ERROR_SUCCESS);
    match slot_address(teb(), index, false) {
        // SAFETY: a slot of this thread's TEB (or its array).
        Some(p) => unsafe { p.read() as *mut u8 },
        None => core::ptr::null_mut(),
    }
}

/// `TlsSetValue`.
#[unsafe(no_mangle)]
pub extern "system" fn TlsSetValue(index: u32, value: *mut u8) -> i32 {
    if index >= tls::TLS_MAXIMUM {
        return fail(ERROR_INVALID_PARAMETER, FALSE);
    }
    match slot_address(teb(), index, true) {
        Some(p) => {
            // SAFETY: as above.
            unsafe { p.write(value as usize) };
            TRUE
        }
        None => fail(ERROR_NOT_ENOUGH_MEMORY, FALSE),
    }
}

/// `FlsAlloc`.
#[unsafe(no_mangle)]
pub extern "system" fn FlsAlloc(callback: Option<FlsCallback>) -> u32 {
    let r = with(|s| {
        let fls = s.fls.get_or_insert_with(|| {
            for r in 0..tls::FLS_RESERVED {
                FLS_BITMAP.set(r);
            }
            Indices::with_reserved(tls::FLS_MAXIMUM_AVAILABLE, tls::FLS_RESERVED)
        });
        let i = fls.alloc()?;
        match callback {
            Some(cb) => s.callbacks.insert(i, cb as usize),
            None => s.callbacks.remove(&i),
        };
        FLS_BITMAP.set(i);
        Some(i)
    });
    r.unwrap_or_else(|| fail(ERROR_NO_MORE_ITEMS, tls::FLS_OUT_OF_INDEXES))
}

/// `FlsFree`: every thread's non-null value goes to the callback, then
/// the index is free.
#[unsafe(no_mangle)]
pub extern "system" fn FlsFree(index: u32) -> i32 {
    let taken = with(|s| {
        if !s.fls.as_mut().is_some_and(|f| f.free(index)) {
            return None;
        }
        FLS_BITMAP.clear(index);
        let cb = s.callbacks.remove(&index);
        let mut values = Vec::new();
        for &ptr in s.fls_threads.values() {
            // SAFETY: `SHARED.lock` prevents `thread_detach` from freeing any entry in `fls_threads`.
            let v = unsafe { (&*(ptr as *const FlsThreadData)).take(index) };
            if v != 0 {
                values.push(v);
            }
        }
        Some((cb, values))
    });
    let Some((cb, values)) = taken else { return fail(ERROR_INVALID_PARAMETER, FALSE) };
    if let Some(cb) = cb {
        for v in values {
            // SAFETY: the callback the program registered with FlsAlloc.
            unsafe { core::mem::transmute::<usize, FlsCallback>(cb)(v as *mut u8) };
        }
    }
    TRUE
}

/// `FlsGetValue`: as `TlsGetValue`, for an allocated index (lock-free hot path).
#[unsafe(no_mangle)]
pub extern "system" fn FlsGetValue(index: u32) -> *mut u8 {
    if !FLS_BITMAP.is_allocated(index) {
        return fail(ERROR_INVALID_PARAMETER, core::ptr::null_mut());
    }
    set_last_error(ERROR_SUCCESS);
    let td = fls_data(teb());
    if td.is_null() {
        core::ptr::null_mut()
    } else {
        // SAFETY: `td` belongs to the current thread and lives until `thread_detach`.
        unsafe { (*td).get(index) as *mut u8 }
    }
}

/// `FlsGetValue2` (`api-ms-win-core-fibers-l1-1-2`, which the C runtime looks up with
/// `GetProcAddress`): `FlsGetValue` that leaves the last error alone (lock-free hot path).
#[unsafe(no_mangle)]
pub extern "system" fn FlsGetValue2(index: u32) -> *mut u8 {
    if !FLS_BITMAP.is_allocated(index) {
        return core::ptr::null_mut();
    }
    let td = fls_data(teb());
    if td.is_null() {
        core::ptr::null_mut()
    } else {
        // SAFETY: `td` belongs to the current thread and lives until `thread_detach`.
        unsafe { (*td).get(index) as *mut u8 }
    }
}

/// `FlsSetValue`: lock-free once this thread's `FlsThreadData` exists.
#[unsafe(no_mangle)]
pub extern "system" fn FlsSetValue(index: u32, value: *mut u8) -> i32 {
    if !FLS_BITMAP.is_allocated(index) {
        return fail(ERROR_INVALID_PARAMETER, FALSE);
    }
    let me = teb();
    let mut td = fls_data(me);
    if td.is_null() {
        td = ensure_fls_data(me);
    }
    // SAFETY: `td` belongs to the current thread and lives until `thread_detach`.
    unsafe { (*td).set(index, value as usize) };
    TRUE
}
