//! Thread-local and fiber-local storage indices (`TlsAlloc`, `TlsFree`,
//! `FlsAlloc`, `FlsFree`) and where a TLS slot lives in the TEB.
//!
//! Learn ("Thread Local Storage", `TlsAlloc`): at least
//! `TLS_MINIMUM_AVAILABLE` (64, `winnt.h`) indices, at most 1,088 per
//! process; a new index's slot is zero in every thread; `TlsAlloc` fails
//! with `TLS_OUT_OF_INDEXES` (`winbase.h`). The TEB (`winternl.h`, x64)
//! holds the first 64 slots in `TlsSlots[64]` at TEB + 0x1480 and a
//! pointer to the other 1,024 in `TlsExpansionSlots` at TEB + 0x1780
//! (allocated when a thread first stores into one of them).
//!
//! Fiber-local storage: `FLS_MAXIMUM_AVAILABLE` indices (`winnt.h`); each
//! index may have a callback that runs for a thread's non-null value when
//! the thread ends and when the index is freed (Learn: `FlsAlloc`,
//! `FlsFree`). Poly has no fibers yet, so FLS values are per thread.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, AtomicU64, AtomicUsize, Ordering};

/// `TLS_MINIMUM_AVAILABLE` (`winnt.h`): the slots in the TEB itself.
pub const TLS_MINIMUM_AVAILABLE: u32 = 64;
/// The expansion slots (Learn: 1,088 indices in all).
pub const TLS_EXPANSION_SLOTS: u32 = 1024;
pub const TLS_MAXIMUM: u32 = TLS_MINIMUM_AVAILABLE + TLS_EXPANSION_SLOTS;
/// `TLS_OUT_OF_INDEXES`, `FLS_OUT_OF_INDEXES` (`winbase.h`).
pub const TLS_OUT_OF_INDEXES: u32 = 0xFFFF_FFFF;
pub const FLS_OUT_OF_INDEXES: u32 = 0xFFFF_FFFF;
/// `FLS_MAXIMUM_AVAILABLE` (`winnt.h`).
pub const FLS_MAXIMUM_AVAILABLE: u32 = 4080;

/// `TEB.TlsSlots` and `TEB.TlsExpansionSlots` (`winternl.h`).
pub const TEB_TLS_SLOTS: u64 = 0x1480;
pub const TEB_TLS_EXPANSION_SLOTS: u64 = 0x1780;
/// `TEB.FlsData` (`winternl.h`, x64; inside Poly's 8 KiB TEB on both x64 and x86).
pub const TEB_FLS_DATA: u64 = 0x17C8;

/// Number of inline FLS slots directly inside [`FlsThreadData`].
pub const FLS_INLINE_SLOTS: usize = 64;
const FLS_OVERFLOW_CHUNKS: usize = (FLS_MAXIMUM_AVAILABLE as usize).div_ceil(FLS_INLINE_SLOTS) - 1;
const FLS_BITMAP_WORDS: usize = (FLS_MAXIMUM_AVAILABLE as usize).div_ceil(64);

/// Lock-free allocation bitmap mirroring the process's allocated FLS indices so `FlsGetValue`,
/// `FlsGetValue2`, and `FlsSetValue` can validate an index without taking the process-wide FLS lock.
#[derive(Debug)]
pub struct FlsBitmap {
    words: [AtomicU64; FLS_BITMAP_WORDS],
}

impl Default for FlsBitmap {
    fn default() -> Self {
        Self::new()
    }
}

impl FlsBitmap {
    pub const fn new() -> Self {
        Self { words: [const { AtomicU64::new(0) }; FLS_BITMAP_WORDS] }
    }

    #[inline]
    pub fn is_allocated(&self, index: u32) -> bool {
        if index >= FLS_MAXIMUM_AVAILABLE {
            return false;
        }
        let w = self.words[(index / 64) as usize].load(Ordering::Acquire);
        (w & (1u64 << (index % 64))) != 0
    }

    pub fn set(&self, index: u32) {
        if index < FLS_MAXIMUM_AVAILABLE {
            self.words[(index / 64) as usize].fetch_or(1u64 << (index % 64), Ordering::Release);
        }
    }

    pub fn clear(&self, index: u32) {
        if index < FLS_MAXIMUM_AVAILABLE {
            self.words[(index / 64) as usize].fetch_and(!(1u64 << (index % 64)), Ordering::AcqRel);
        }
    }
}

type FlsChunk = [AtomicUsize; FLS_INLINE_SLOTS];

/// Per-thread lock-free FLS value storage pointed to by `TEB.FlsData`.
///
/// The first 64 indices live inline (covering virtually all programs with a single allocation);
/// indices 64..4080 are allocated lazily in 64-slot chunks. Once created, neither the struct nor
/// any overflow chunk moves or is freed until the owning thread detaches (after unlinking from
/// the process's thread list under the FLS lock), so concurrent `FlsFree` can safely read/clear
/// any slot atomically.
#[derive(Debug)]
pub struct FlsThreadData {
    inline: FlsChunk,
    overflow: [AtomicPtr<FlsChunk>; FLS_OVERFLOW_CHUNKS],
}

impl Default for FlsThreadData {
    fn default() -> Self {
        Self::new()
    }
}

impl FlsThreadData {
    pub fn new() -> Self {
        Self {
            inline: core::array::from_fn(|_| AtomicUsize::new(0)),
            overflow: core::array::from_fn(|_| AtomicPtr::new(null_mut())),
        }
    }

    pub fn new_boxed() -> Box<Self> {
        Box::new(Self::new())
    }

    #[inline]
    pub fn get(&self, index: u32) -> usize {
        if index >= FLS_MAXIMUM_AVAILABLE {
            return 0;
        }
        let idx = index as usize;
        if idx < FLS_INLINE_SLOTS {
            return self.inline[idx].load(Ordering::Relaxed);
        }
        let c = (idx / FLS_INLINE_SLOTS) - 1;
        let p = self.overflow[c].load(Ordering::Acquire);
        if p.is_null() {
            0
        } else {
            // SAFETY: `p` was published with `Release` after initialization and lives until `Drop`.
            unsafe { (*p)[idx % FLS_INLINE_SLOTS].load(Ordering::Relaxed) }
        }
    }

    /// Store `value` into slot `index` (called only by the owning thread).
    #[inline]
    pub fn set(&self, index: u32, value: usize) {
        if index >= FLS_MAXIMUM_AVAILABLE {
            return;
        }
        let idx = index as usize;
        if idx < FLS_INLINE_SLOTS {
            self.inline[idx].store(value, Ordering::Release);
            return;
        }
        let c = (idx / FLS_INLINE_SLOTS) - 1;
        let mut p = self.overflow[c].load(Ordering::Acquire);
        if p.is_null() {
            let chunk: Box<FlsChunk> = Box::new(core::array::from_fn(|_| AtomicUsize::new(0)));
            p = Box::into_raw(chunk);
            self.overflow[c].store(p, Ordering::Release);
        }
        // SAFETY: `p` points to an initialized `FlsChunk` owned by `self`.
        unsafe { (*p)[idx % FLS_INLINE_SLOTS].store(value, Ordering::Release) };
    }

    /// Atomically clear slot `index` and return its previous value (used by `FlsFree`).
    pub fn take(&self, index: u32) -> usize {
        if index >= FLS_MAXIMUM_AVAILABLE {
            return 0;
        }
        let idx = index as usize;
        if idx < FLS_INLINE_SLOTS {
            return self.inline[idx].swap(0, Ordering::AcqRel);
        }
        let c = (idx / FLS_INLINE_SLOTS) - 1;
        let p = self.overflow[c].load(Ordering::Acquire);
        if p.is_null() {
            0
        } else {
            // SAFETY: `p` was published with `Release` and stays alive while the FLS lock is held.
            unsafe { (*p)[idx % FLS_INLINE_SLOTS].swap(0, Ordering::AcqRel) }
        }
    }

    /// Invoke `f(index, value)` for every non-zero slot in index order, clearing each slot.
    pub fn drain_non_zero(&self, mut f: impl FnMut(u32, usize)) {
        for (i, slot) in self.inline.iter().enumerate() {
            let v = slot.swap(0, Ordering::AcqRel);
            if v != 0 {
                f(i as u32, v);
            }
        }
        for (c, ptr) in self.overflow.iter().enumerate() {
            let p = ptr.load(Ordering::Acquire);
            if p.is_null() {
                continue;
            }
            let base = (c + 1) * FLS_INLINE_SLOTS;
            // SAFETY: `p` is an initialized `FlsChunk` owned by `self`.
            let chunk = unsafe { &*p };
            for (j, slot) in chunk.iter().enumerate() {
                let idx = base + j;
                if idx >= FLS_MAXIMUM_AVAILABLE as usize {
                    break;
                }
                let v = slot.swap(0, Ordering::AcqRel);
                if v != 0 {
                    f(idx as u32, v);
                }
            }
        }
    }
}

impl Drop for FlsThreadData {
    fn drop(&mut self) {
        for ptr in &self.overflow {
            let p = ptr.swap(null_mut(), Ordering::AcqRel);
            if !p.is_null() {
                // SAFETY: `p` came from `Box::into_raw` in `set` and is no longer shared.
                drop(unsafe { Box::from_raw(p) });
            }
        }
    }
}

/// Where index `index`'s value is for a thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// At this offset in the TEB.
    Teb(u64),
    /// At this position of the expansion array.
    Expansion(usize),
}

/// The slot of a TLS index, if it is one.
pub fn slot(index: u32) -> Option<Slot> {
    if index < TLS_MINIMUM_AVAILABLE {
        Some(Slot::Teb(TEB_TLS_SLOTS + 8 * u64::from(index)))
    } else if index < TLS_MAXIMUM {
        Some(Slot::Expansion((index - TLS_MINIMUM_AVAILABLE) as usize))
    } else {
        None
    }
}

/// FLS indices taken before a program runs: Windows' loader holds indices 0 and 1. The browser
/// process of Chrome recorded on Windows 11 (call-site trace, `s1-chrome-elf-init`) got 2 from its
/// first `FlsAlloc` and 3 from its second, and never 0 (programs use 0 as "not allocated").
pub const FLS_RESERVED: u32 = 2;

/// A set of indices handed out lowest first.
#[derive(Clone, Debug)]
pub struct Indices {
    used: Vec<bool>,
}

impl Indices {
    pub fn new(count: u32) -> Indices {
        Indices { used: vec![false; count as usize] }
    }

    /// A set whose first `reserved` indices are taken and cannot be freed by a program's
    /// `free` of an index it never got (it can still be freed: Windows' own would be).
    pub fn with_reserved(count: u32, reserved: u32) -> Indices {
        let mut i = Indices::new(count);
        for _ in 0..reserved {
            i.alloc();
        }
        i
    }

    /// The lowest free index, now taken.
    pub fn alloc(&mut self) -> Option<u32> {
        let i = self.used.iter().position(|u| !u)?;
        self.used[i] = true;
        Some(i as u32)
    }

    /// Free `index`: false if it was not allocated (Learn: `TlsFree` /
    /// `FlsFree` fail with `ERROR_INVALID_PARAMETER`).
    pub fn free(&mut self, index: u32) -> bool {
        match self.used.get_mut(index as usize) {
            Some(u) if *u => {
                *u = false;
                true
            }
            _ => false,
        }
    }

    pub fn is_allocated(&self, index: u32) -> bool {
        self.used.get(index as usize).copied().unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_follow_the_teb_layout() {
        assert_eq!(slot(0), Some(Slot::Teb(0x1480)));
        assert_eq!(slot(63), Some(Slot::Teb(0x1478 + 0x200)));
        assert_eq!(slot(64), Some(Slot::Expansion(0)));
        assert_eq!(slot(1087), Some(Slot::Expansion(1023)));
        assert_eq!(slot(1088), None);
        // The 64 slots end before the expansion pointer, and FLS data fits in the 8 KiB TEB.
        const { assert!(TEB_TLS_SLOTS + 64 * 8 <= TEB_TLS_EXPANSION_SLOTS) };
        const { assert!(TEB_TLS_EXPANSION_SLOTS + 8 <= TEB_FLS_DATA && TEB_FLS_DATA + 8 <= 0x1838) };
    }

    #[test]
    fn fls_bitmap_and_thread_data_cover_inline_and_overflow_slots() {
        let bm = FlsBitmap::new();
        assert!(!bm.is_allocated(0));
        assert!(!bm.is_allocated(FLS_MAXIMUM_AVAILABLE));
        bm.set(2);
        bm.set(63);
        bm.set(64);
        bm.set(FLS_MAXIMUM_AVAILABLE - 1);
        assert!(bm.is_allocated(2) && bm.is_allocated(63) && bm.is_allocated(64));
        assert!(bm.is_allocated(FLS_MAXIMUM_AVAILABLE - 1));
        bm.clear(63);
        assert!(!bm.is_allocated(63));

        let td = FlsThreadData::new();
        assert_eq!(td.get(2), 0);
        assert_eq!(td.get(200), 0);
        td.set(2, 0x1111);
        td.set(63, 0x2222);
        td.set(64, 0x3333);
        td.set(FLS_MAXIMUM_AVAILABLE - 1, 0x4444);
        assert_eq!(td.get(2), 0x1111);
        assert_eq!(td.get(63), 0x2222);
        assert_eq!(td.get(64), 0x3333);
        assert_eq!(td.get(FLS_MAXIMUM_AVAILABLE - 1), 0x4444);
        assert_eq!(td.get(FLS_MAXIMUM_AVAILABLE), 0);

        assert_eq!(td.take(64), 0x3333);
        assert_eq!(td.get(64), 0);

        let mut drained = Vec::new();
        td.drain_non_zero(|i, v| drained.push((i, v)));
        assert_eq!(drained, alloc::vec![(2, 0x1111), (63, 0x2222), (FLS_MAXIMUM_AVAILABLE - 1, 0x4444)]);
        assert_eq!(td.get(2), 0);
        assert_eq!(td.get(FLS_MAXIMUM_AVAILABLE - 1), 0);
    }

    #[test]
    fn fls_starts_above_the_loaders_index() {
        let mut f = Indices::with_reserved(FLS_MAXIMUM_AVAILABLE, FLS_RESERVED);
        // Windows 11 gave Chrome 2 and then 3.
        assert_eq!(f.alloc(), Some(2));
        assert_eq!(f.alloc(), Some(3));
        assert!(f.is_allocated(0) && f.is_allocated(1));
        let mut n = 4;
        while f.alloc().is_some() {
            n += 1;
        }
        assert_eq!(n, FLS_MAXIMUM_AVAILABLE);
    }

    #[test]
    fn indices_are_reused_lowest_first() {
        let mut t = Indices::new(TLS_MAXIMUM);
        assert_eq!(t.alloc(), Some(0));
        assert_eq!(t.alloc(), Some(1));
        assert_eq!(t.alloc(), Some(2));
        assert!(t.free(1));
        assert!(!t.free(1));
        assert!(!t.free(5000));
        assert!(!t.is_allocated(1) && t.is_allocated(2));
        assert_eq!(t.alloc(), Some(1));
        let mut n = 3;
        while t.alloc().is_some() {
            n += 1;
        }
        assert_eq!(n, TLS_MAXIMUM);
    }
}
