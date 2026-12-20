//! Critical sections: `RTL_CRITICAL_SECTION` (`winnt.h`) and
//! `RtlInitializeCriticalSection*`, `RtlEnterCriticalSection`,
//! `RtlTryEnterCriticalSection`, `RtlLeaveCriticalSection`,
//! `RtlDeleteCriticalSection`, as Learn documents their Win32 counterparts
//! ("Critical Section Objects", `EnterCriticalSection`, ...): a lock one
//! thread owns at a time, recursively (each enter by the owner needs its
//! own leave), that a waiting thread may spin on before it blocks.
//!
//! # Fields (`winnt.h` layout: 40 bytes on x64, 24 on x86)
//!
//! The pointer-sized fields (`DebugInfo`, `OwningThread`, `LockSemaphore`, `SpinCount`) are 4 bytes
//! in a 32-bit process, so every offset after `DebugInfo` is the x86 one there: `LockCount` at 4,
//! `RecursionCount` at 8, `OwningThread` at 12, `LockSemaphore` at 16, `SpinCount` at 20 (ADR 0186:
//! a Delphi object embeds the structure, and a write past its 24 bytes lands in the next field).
//! The table is the x64 form.
//!
//! | Offset | Field | Poly's use |
//! |---|---|---|
//! | 0x00 | `DebugInfo` | 0 (no debug information is kept) |
//! | 0x08 | `LockCount` | -1 when free, -2 held with nothing waiting (observed on Windows 11 for the loader lock, spec-chrome-elf-null); each further enter by the owner or a waiter lowers it by one |
//! | 0x0C | `RecursionCount` | how often the owner entered |
//! | 0x10 | `OwningThread` | the owner's thread id (`CLIENT_ID.UniqueThread`), 0 when free |
//! | 0x18 | `LockSemaphore` | the auto-reset event waiters block on, created when first needed |
//! | 0x20 | `SpinCount` | spin iterations before blocking (low 24 bits); the top byte holds the `RTL_CRITICAL_SECTION_FLAG_*` bits |
//!
//! `OwningThread` is the lock: a thread owns the section when it moved that
//! field from 0 to its id. `LockCount` counts downwards from -1: each
//! enter by the owner and each waiter lowers it by one, each leave raises
//! it. The last leave frees the section and, when others are counted, sets
//! the event, which wakes one waiter that then tries to take the section
//! like any running thread (ADR 0242): a thread that is running takes a free
//! section at once instead of waiting until a sleeping one has been
//! scheduled, so busy threads do not form a convoy behind it. A woken
//! waiter that loses sleeps again; the winner's leave wakes it. Before it
//! counts itself as a waiter an enter spins (the spin count, at least
//! [`MIN_SPINS`]). The two values programs can observe (free = -1, held
//! once = -2) are those of a Windows 11 process (spec-chrome-elf-null); the
//! values with waiters are Poly's own continuation of the scheme.

use core::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

/// `RTL_CRITICAL_SECTION_ALL_FLAG_BITS` (`winnt.h`): the top byte of
/// `SpinCount`.
pub const FLAG_BITS: usize = 0xFF00_0000;

/// `RTL_CRITICAL_SECTION_FLAG_STATIC_INIT` (`winnt.h`): the section was not made by
/// `RtlInitializeCriticalSection` but is part of an image's data (the loader lock is one).
pub const FLAG_STATIC_INIT: usize = 0x0400_0000;

/// `LockCount` of a free section.
pub const FREE: i32 = -1;
/// `LockCount` of a section its owner holds once, with no waiter.
pub const HELD: i32 = -2;
/// Tries an enter makes before it waits, whatever the spin count (a section's spin count is 0
/// unless its program set one).
pub const MIN_SPINS: usize = 128;

/// What a critical section needs from the system: the thread id, and an
/// auto-reset event to block on (in `ntdll`: `NtCreateEvent`
/// (`SynchronizationEvent`), `NtWaitForSingleObject`, `NtSetEvent`,
/// `NtClose`).
pub trait Waiter {
    /// The calling thread's id (never 0).
    fn current_thread(&self) -> u64;
    /// A new auto-reset event, not signalled; 0 if none could be made.
    fn create_event(&self) -> u64;
    fn wait(&self, event: u64);
    fn set(&self, event: u64);
    fn close(&self, event: u64);
    /// Give the processor away (used while an event cannot be made).
    fn yield_now(&self) {}
}

/// `RTL_CRITICAL_SECTION`.
#[repr(C)]
#[derive(Debug)]
pub struct CriticalSection {
    pub debug_info: AtomicUsize,
    pub lock_count: AtomicI32,
    pub recursion_count: AtomicI32,
    pub owning_thread: AtomicUsize,
    pub lock_semaphore: AtomicUsize,
    pub spin_count: AtomicUsize,
}

/// `RTL_CRITICAL_SECTION_DEBUG` (`winnt.h`; 48 bytes on x64): what `DebugInfo` points to.
/// Poly keeps one only for sections that programs expect to have it (the loader lock, whose
/// `DebugInfo` is non-NULL in a Windows process, spec-chrome-elf-null item 4).
#[repr(C)]
#[derive(Debug)]
pub struct CriticalSectionDebug {
    /// `Type`: `RTL_CRITSECT_TYPE` (0).
    pub kind: u16,
    pub creator_back_trace_index: u16,
    /// `CriticalSection`: back to the section.
    pub critical_section: AtomicUsize,
    /// `ProcessLocksList` (`LIST_ENTRY`: `Flink`, `Blink`); an empty list points at itself.
    pub process_locks_list: [AtomicUsize; 2],
    pub entry_count: u32,
    pub contention_count: u32,
    pub flags: u32,
    pub creator_back_trace_index_high: u16,
    pub identifier: u16,
}

impl Default for CriticalSectionDebug {
    fn default() -> Self {
        CriticalSectionDebug::new()
    }
}

impl CriticalSectionDebug {
    pub const fn new() -> CriticalSectionDebug {
        CriticalSectionDebug {
            kind: 0,
            creator_back_trace_index: 0,
            critical_section: AtomicUsize::new(0),
            process_locks_list: [AtomicUsize::new(0), AtomicUsize::new(0)],
            entry_count: 0,
            contention_count: 0,
            flags: 0,
            creator_back_trace_index_high: 0,
            identifier: 0,
        }
    }
}

impl Default for CriticalSection {
    fn default() -> Self {
        CriticalSection::new()
    }
}

impl CriticalSection {
    /// A free critical section with no spinning.
    pub const fn new() -> CriticalSection {
        CriticalSection {
            debug_info: AtomicUsize::new(0),
            lock_count: AtomicI32::new(FREE),
            recursion_count: AtomicI32::new(0),
            owning_thread: AtomicUsize::new(0),
            lock_semaphore: AtomicUsize::new(0),
            spin_count: AtomicUsize::new(0),
        }
    }

    /// `RtlInitializeCriticalSectionAndSpinCount`: reset to free with this
    /// spin count (flag bits kept in the top byte).
    pub fn init(&self, spin_count: usize) {
        self.debug_info.store(0, Ordering::Relaxed);
        self.lock_count.store(FREE, Ordering::Relaxed);
        self.recursion_count.store(0, Ordering::Relaxed);
        self.owning_thread.store(0, Ordering::Relaxed);
        self.lock_semaphore.store(0, Ordering::Relaxed);
        self.spin_count.store(spin_count & (FLAG_BITS | 0x00FF_FFFF), Ordering::Release);
    }

    /// Mark a section that lives in an image's data as statically initialised and give it
    /// its debug record: `DebugInfo` points to `debug`, `debug` points back, its list is
    /// empty, and `SpinCount` gets `RTL_CRITICAL_SECTION_FLAG_STATIC_INIT`. The lock state
    /// is not touched. Both must stay where they are (statics).
    pub fn make_static(&self, debug: &CriticalSectionDebug) {
        let list = (&raw const debug.process_locks_list) as usize;
        debug.critical_section.store(self as *const CriticalSection as usize, Ordering::Relaxed);
        debug.process_locks_list[0].store(list, Ordering::Relaxed);
        debug.process_locks_list[1].store(list, Ordering::Relaxed);
        self.debug_info.store(debug as *const CriticalSectionDebug as usize, Ordering::Relaxed);
        self.spin_count.fetch_or(FLAG_STATIC_INIT, Ordering::Release);
    }

    /// The section's spin count (an enter spins at least [`MIN_SPINS`] times before it blocks).
    fn spins(&self) -> usize {
        self.spin_count.load(Ordering::Relaxed) & 0x00FF_FFFF
    }

    /// Take a free section: `OwningThread` goes from 0 to the caller.
    fn grab(&self, me: usize) -> bool {
        self.owning_thread.load(Ordering::Relaxed) == 0
            && self.owning_thread.compare_exchange(0, me, Ordering::SeqCst, Ordering::Relaxed).is_ok()
    }

    /// The event, made now if no thread has made it yet.
    fn event(&self, w: &dyn Waiter) -> u64 {
        loop {
            let e = self.lock_semaphore.load(Ordering::Acquire);
            if e != 0 {
                return e as u64;
            }
            let new = w.create_event();
            if new == 0 {
                w.yield_now();
                continue;
            }
            match self.lock_semaphore.compare_exchange(0, new as usize, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return new,
                Err(theirs) => {
                    w.close(new);
                    return theirs as u64;
                }
            }
        }
    }

    /// `RtlEnterCriticalSection`.
    pub fn enter(&self, w: &dyn Waiter) {
        let me = w.current_thread() as usize;
        if self.owning_thread.load(Ordering::Relaxed) == me {
            self.lock_count.fetch_sub(1, Ordering::Relaxed);
            // Owner-only field: plain load + store avoids an extra LOCK XADD.
            let r = self.recursion_count.load(Ordering::Relaxed);
            self.recursion_count.store(r + 1, Ordering::Relaxed);
            return;
        }
        for _ in 0..=self.spins().max(MIN_SPINS) {
            if self.grab(me) {
                self.lock_count.fetch_sub(1, Ordering::Acquire);
                self.recursion_count.store(1, Ordering::Relaxed);
                return;
            }
            core::hint::spin_loop();
        }
        // Count ourselves, so that a leave wakes somebody, then take the section or sleep until
        // a leave sets the event, and try again.
        self.lock_count.fetch_sub(1, Ordering::SeqCst);
        while !self.grab(me) {
            w.wait(self.event(w));
        }
        self.recursion_count.store(1, Ordering::Relaxed);
    }

    /// `RtlTryEnterCriticalSection`.
    pub fn try_enter(&self, w: &dyn Waiter) -> bool {
        let me = w.current_thread() as usize;
        if self.owning_thread.load(Ordering::Relaxed) == me {
            self.lock_count.fetch_sub(1, Ordering::Relaxed);
            let r = self.recursion_count.load(Ordering::Relaxed);
            self.recursion_count.store(r + 1, Ordering::Relaxed);
            return true;
        }
        if self.grab(me) {
            self.lock_count.fetch_sub(1, Ordering::Acquire);
            self.recursion_count.store(1, Ordering::Relaxed);
            return true;
        }
        false
    }

    /// `RtlLeaveCriticalSection`. Leaving a section the caller does not own
    /// is a program error that Learn leaves undefined; Poly ignores it.
    pub fn leave(&self, w: &dyn Waiter) {
        if self.owning_thread.load(Ordering::Relaxed) != w.current_thread() as usize {
            return;
        }
        // `recursion_count` is only touched by the owning thread while `owning_thread == me`.
        let r = self.recursion_count.load(Ordering::Relaxed);
        if r > 1 {
            self.recursion_count.store(r - 1, Ordering::Relaxed);
            self.lock_count.fetch_add(1, Ordering::Release);
            return;
        }
        self.recursion_count.store(0, Ordering::Relaxed);
        // Free it first, then look whether others are counted: one of them is woken and takes it
        // (unless a running thread is faster), so nobody waits for a sleeper to be scheduled.
        self.owning_thread.store(0, Ordering::SeqCst);
        if self.lock_count.fetch_add(1, Ordering::SeqCst) < HELD {
            let e = self.event(w);
            w.set(e);
        }
    }

    /// `RtlDeleteCriticalSection`: close the event, if one was made.
    pub fn delete(&self, w: &dyn Waiter) {
        let e = self.lock_semaphore.swap(0, Ordering::AcqRel);
        if e != 0 {
            w.close(e as u64);
        }
    }

    /// `RtlIsCriticalSectionLocked`.
    pub fn is_locked(&self) -> bool {
        self.lock_count.load(Ordering::Relaxed) != FREE
    }

    /// `RtlIsCriticalSectionLockedByThread`: owned by the calling thread.
    pub fn is_owned_by(&self, thread: u64) -> bool {
        self.owning_thread.load(Ordering::Relaxed) == thread as usize
    }
}

/// The lock of a heap (`RtlLockHeap`, and every call without `HEAP_NO_SERIALIZE`): not a
/// critical section, which hands itself to a waiter on leave, so that a thread that runs takes a
/// free lock at once rather than waiting behind threads that still have to be woken. With a
/// strict hand-off the busy threads of a process formed a convoy on the process heap: every
/// allocation of every thread waited for a full wake-up of the next waiter (Chrome's browser,
/// ~60 ms per allocation while a tab opened). It spins a while before it blocks, as the heap
/// manager does (Learn, "InitializeCriticalSectionAndSpinCount": the heap manager uses a spin
/// count of roughly 4,000 for its per-heap critical sections). Its owner may take it again.
#[derive(Debug)]
pub struct HeapLock {
    /// [`UNLOCKED`], [`LOCKED`], or [`CONTENDED`] (locked, and someone may be blocked).
    state: AtomicI32,
    recursion: AtomicI32,
    owner: AtomicUsize,
    /// The auto-reset event blocked threads wait on; made when first needed.
    event: AtomicUsize,
}

const UNLOCKED: i32 = 0;
const LOCKED: i32 = 1;
const CONTENDED: i32 = 2;
/// Tries before a thread blocks on a heap lock.
pub const HEAP_SPINS: usize = 4000;

impl Default for HeapLock {
    fn default() -> HeapLock {
        HeapLock::new()
    }
}

impl HeapLock {
    pub const fn new() -> HeapLock {
        HeapLock {
            state: AtomicI32::new(UNLOCKED),
            recursion: AtomicI32::new(0),
            owner: AtomicUsize::new(0),
            event: AtomicUsize::new(0),
        }
    }

    fn event(&self, w: &dyn Waiter) -> u64 {
        loop {
            let e = self.event.load(Ordering::Acquire);
            if e != 0 {
                return e as u64;
            }
            let new = w.create_event();
            if new == 0 {
                w.yield_now();
                continue;
            }
            match self.event.compare_exchange(0, new as usize, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return new,
                Err(theirs) => {
                    w.close(new);
                    return theirs as u64;
                }
            }
        }
    }

    fn own(&self, me: usize) {
        self.owner.store(me, Ordering::Relaxed);
        self.recursion.store(1, Ordering::Relaxed);
    }

    /// Take the lock (again, for its owner).
    pub fn enter(&self, w: &dyn Waiter) {
        let me = w.current_thread() as usize;
        if self.owner.load(Ordering::Relaxed) == me {
            let r = self.recursion.load(Ordering::Relaxed);
            self.recursion.store(r + 1, Ordering::Relaxed);
            return;
        }
        for _ in 0..HEAP_SPINS {
            if self.state.load(Ordering::Relaxed) == UNLOCKED
                && self.state.compare_exchange(UNLOCKED, LOCKED, Ordering::Acquire, Ordering::Relaxed).is_ok()
            {
                self.own(me);
                return;
            }
            core::hint::spin_loop();
        }
        // Mark it contended; whoever leaves wakes one blocked thread, which tries again.
        while self.state.swap(CONTENDED, Ordering::Acquire) != UNLOCKED {
            w.wait(self.event(w));
        }
        self.own(me);
    }

    /// Give the lock back (once, for a nested enter); a caller that does not own it changes nothing.
    pub fn leave(&self, w: &dyn Waiter) {
        if self.owner.load(Ordering::Relaxed) != w.current_thread() as usize {
            return;
        }
        let r = self.recursion.load(Ordering::Relaxed);
        if r > 1 {
            self.recursion.store(r - 1, Ordering::Relaxed);
            return;
        }
        self.recursion.store(0, Ordering::Relaxed);
        self.owner.store(0, Ordering::Relaxed);
        if self.state.swap(UNLOCKED, Ordering::Release) == CONTENDED {
            w.set(self.event(w));
        }
    }

    /// The lock goes with its heap: close its event, if one was made.
    pub fn delete(&self, w: &dyn Waiter) {
        let e = self.event.swap(0, Ordering::AcqRel);
        if e != 0 {
            w.close(e as u64);
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::AtomicUsize as StdAtomicUsize;
    use std::sync::{Arc, Condvar, Mutex};
    use std::vec::Vec;

    /// A test event: signalled flag and its condition variable.
    type Event = Arc<(Mutex<bool>, Condvar)>;

    /// Events as (signalled, condvar) pairs; thread ids from a thread-local.
    #[derive(Default)]
    struct Host {
        events: Mutex<HashMap<u64, Event>>,
        next: AtomicU64,
        made: StdAtomicUsize,
    }

    std::thread_local!(static TID: u64 = {
        static NEXT: AtomicU64 = AtomicU64::new(100);
        NEXT.fetch_add(4, Ordering::Relaxed)
    });

    impl Host {
        fn ev(&self, e: u64) -> Event {
            self.events.lock().unwrap().get(&e).expect("an event").clone()
        }
    }

    impl Waiter for Host {
        fn current_thread(&self) -> u64 {
            TID.with(|t| *t)
        }
        fn create_event(&self) -> u64 {
            let h = self.next.fetch_add(4, Ordering::Relaxed) + 4;
            self.events.lock().unwrap().insert(h, Arc::new((Mutex::new(false), Condvar::new())));
            self.made.fetch_add(1, Ordering::Relaxed);
            h
        }
        fn wait(&self, e: u64) {
            let ev = self.ev(e);
            let mut s = ev.0.lock().unwrap();
            while !*s {
                s = ev.1.wait(s).unwrap();
            }
            *s = false;
        }
        fn set(&self, e: u64) {
            let ev = self.ev(e);
            *ev.0.lock().unwrap() = true;
            ev.1.notify_one();
        }
        fn close(&self, e: u64) {
            self.events.lock().unwrap().remove(&e);
        }
    }

    #[test]
    fn layout_is_winnt_h() {
        // The x64 layout (this test runs on a 64-bit host), then the rule that gives the x86 one.
        assert_eq!(core::mem::size_of::<CriticalSection>(), 40);
        assert_eq!(core::mem::offset_of!(CriticalSection, lock_count), 0x08);
        assert_eq!(core::mem::offset_of!(CriticalSection, recursion_count), 0x0C);
        assert_eq!(core::mem::offset_of!(CriticalSection, owning_thread), 0x10);
        assert_eq!(core::mem::offset_of!(CriticalSection, lock_semaphore), 0x18);
        assert_eq!(core::mem::offset_of!(CriticalSection, spin_count), 0x20);
        // `winnt.h` for a 32-bit process: 24 bytes, `DebugInfo` 0, `LockCount` 4, `RecursionCount` 8,
        // `OwningThread` 12, `LockSemaphore` 16, `SpinCount` 20 (pointer-sized fields are 4 bytes).
        let p = 4usize;
        let (lock, recursion, owning) = (p, p + 4, 2 * p + 4 - (p % 4));
        assert_eq!((lock, recursion, owning, owning + p, owning + 2 * p, owning + 3 * p), (4, 8, 12, 16, 20, 24));
    }

    /// The values a Windows 11 process shows for its loader lock (spec-chrome-elf-null items 4
    /// and 5): free = (-1, 0, 0), held once = (-2, 1, the owner's id).
    #[test]
    fn free_and_held_fields_are_the_observed_ones() {
        let h = Host::default();
        let cs = CriticalSection::new();
        let at = |cs: &CriticalSection| {
            (
                cs.lock_count.load(Ordering::Relaxed),
                cs.recursion_count.load(Ordering::Relaxed),
                cs.owning_thread.load(Ordering::Relaxed),
            )
        };
        assert_eq!(at(&cs), (-1, 0, 0));
        cs.enter(&h);
        assert_eq!(at(&cs), (-2, 1, h.current_thread() as usize));
        cs.enter(&h);
        assert_eq!(at(&cs), (-3, 2, h.current_thread() as usize));
        cs.leave(&h);
        assert_eq!(at(&cs), (-2, 1, h.current_thread() as usize));
        cs.leave(&h);
        assert_eq!(at(&cs), (-1, 0, 0));
    }

    /// `winnt.h`'s `RTL_CRITICAL_SECTION_DEBUG` on x64, and what a static section shows
    /// (spec-chrome-elf-null item 4: `DebugInfo` non-NULL, `SpinCount` 0x4000000).
    #[test]
    fn a_static_section_has_a_debug_record_and_the_static_flag() {
        assert_eq!(core::mem::size_of::<CriticalSectionDebug>(), 48);
        assert_eq!(core::mem::offset_of!(CriticalSectionDebug, critical_section), 0x08);
        assert_eq!(core::mem::offset_of!(CriticalSectionDebug, process_locks_list), 0x10);
        assert_eq!(core::mem::offset_of!(CriticalSectionDebug, entry_count), 0x20);
        assert_eq!(core::mem::offset_of!(CriticalSectionDebug, identifier), 0x2E);
        let h = Host::default();
        let cs = CriticalSection::new();
        let debug = CriticalSectionDebug::new();
        cs.make_static(&debug);
        assert_eq!(cs.debug_info.load(Ordering::Relaxed), &raw const debug as usize);
        assert_eq!(debug.critical_section.load(Ordering::Relaxed), &raw const cs as usize);
        let list = &raw const debug.process_locks_list as usize;
        assert_eq!(debug.process_locks_list[0].load(Ordering::Relaxed), list);
        assert_eq!(debug.process_locks_list[1].load(Ordering::Relaxed), list);
        assert_eq!(cs.spin_count.load(Ordering::Relaxed), 0x0400_0000);
        // The flag is not a spin count, and the section still works and stays free.
        assert_eq!(cs.spins(), 0);
        assert_eq!(cs.lock_count.load(Ordering::Relaxed), FREE);
        cs.enter(&h);
        assert_eq!(cs.lock_count.load(Ordering::Relaxed), HELD);
        cs.leave(&h);
        assert!(!cs.is_locked());
    }

    #[test]
    fn recursion_and_try_enter() {
        let h = Host::default();
        let cs = CriticalSection::new();
        assert!(!cs.is_locked());
        cs.enter(&h);
        cs.enter(&h);
        assert!(cs.try_enter(&h));
        assert_eq!(cs.recursion_count.load(Ordering::Relaxed), 3);
        assert!(cs.is_owned_by(h.current_thread()));
        cs.leave(&h);
        cs.leave(&h);
        assert!(cs.is_locked());
        cs.leave(&h);
        assert!(!cs.is_locked());
        assert_eq!(cs.owning_thread.load(Ordering::Relaxed), 0);
        assert_eq!(h.made.load(Ordering::Relaxed), 0, "no event without contention");
        // A stray leave changes nothing.
        cs.leave(&h);
        assert_eq!(cs.lock_count.load(Ordering::Relaxed), -1);
    }

    #[test]
    fn another_thread_cannot_try_enter() {
        let h = Arc::new(Host::default());
        let cs = Arc::new(CriticalSection::new());
        cs.enter(&*h);
        let (h2, cs2) = (h.clone(), cs.clone());
        assert!(!std::thread::spawn(move || cs2.try_enter(&*h2)).join().unwrap());
        cs.leave(&*h);
        let (h2, cs2) = (h.clone(), cs.clone());
        assert!(
            std::thread::spawn(move || {
                let ok = cs2.try_enter(&*h2);
                cs2.leave(&*h2);
                ok
            })
            .join()
            .unwrap()
        );
    }

    /// The heap's lock: one owner at a time under contention, nested enters by the owner, every
    /// blocked thread gets it in the end, and one event at most is kept.
    #[test]
    fn a_heap_lock_excludes_and_nests_and_lets_running_threads_in() {
        let h = Arc::new(Host::default());
        let l = Arc::new(HeapLock::new());
        let inside = Arc::new(AtomicUsize::new(0));
        let total = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (h, l, inside, total) = (h.clone(), l.clone(), inside.clone(), total.clone());
                std::thread::spawn(move || {
                    for i in 0..3000 {
                        l.enter(&*h);
                        if i % 4 == 0 {
                            l.enter(&*h);
                        }
                        assert_eq!(inside.fetch_add(1, Ordering::SeqCst), 0, "two owners at once");
                        total.fetch_add(1, Ordering::Relaxed);
                        if i % 50 == 0 {
                            std::thread::yield_now();
                        }
                        inside.fetch_sub(1, Ordering::SeqCst);
                        if i % 4 == 0 {
                            l.leave(&*h);
                        }
                        l.leave(&*h);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(total.load(Ordering::Relaxed), 24000);
        assert_eq!(l.state.load(Ordering::Relaxed), UNLOCKED);
        assert!(h.made.load(Ordering::Relaxed) <= 8, "at most one event kept, losers closed");
        // A thread that does not own it leaves nothing.
        l.enter(&*h);
        let (l2, h2) = (l.clone(), h.clone());
        std::thread::spawn(move || l2.leave(&*h2)).join().unwrap();
        assert_eq!(l.state.load(Ordering::Relaxed), LOCKED);
        l.leave(&*h);
        l.delete(&*h);
        assert!(h.events.lock().unwrap().is_empty());
    }

    #[test]
    fn mutual_exclusion_under_contention() {
        for spin in [0usize, 4000] {
            let h = Arc::new(Host::default());
            let cs = Arc::new(CriticalSection::new());
            cs.init(spin);
            let inside = Arc::new(AtomicUsize::new(0));
            let total = Arc::new(AtomicUsize::new(0));
            let threads: Vec<_> = (0..6)
                .map(|_| {
                    let (h, cs, inside, total) = (h.clone(), cs.clone(), inside.clone(), total.clone());
                    std::thread::spawn(move || {
                        for i in 0..2000 {
                            cs.enter(&*h);
                            if i % 3 == 0 {
                                cs.enter(&*h); // recursion under contention
                            }
                            assert_eq!(inside.fetch_add(1, Ordering::SeqCst), 0, "two owners at once");
                            total.fetch_add(1, Ordering::Relaxed);
                            inside.fetch_sub(1, Ordering::SeqCst);
                            if i % 3 == 0 {
                                cs.leave(&*h);
                            }
                            cs.leave(&*h);
                        }
                    })
                })
                .collect();
            for t in threads {
                t.join().unwrap();
            }
            assert_eq!(total.load(Ordering::Relaxed), 12000);
            assert_eq!(cs.lock_count.load(Ordering::Relaxed), -1);
            assert!(h.made.load(Ordering::Relaxed) <= 6, "at most one event kept, losers closed");
            cs.delete(&*h);
            assert!(h.events.lock().unwrap().is_empty());
        }
    }

    /// A host whose `set` can be held back, so that a test acts between a leave and the run of
    /// the waiter it woke.
    #[derive(Default)]
    struct Gated {
        host: Host,
        hold: std::sync::atomic::AtomicBool,
        pending: Mutex<Vec<u64>>,
    }

    impl Gated {
        fn open(&self) {
            self.hold.store(false, Ordering::SeqCst);
            for e in self.pending.lock().unwrap().drain(..) {
                self.host.set(e);
            }
        }
    }

    impl Waiter for Gated {
        fn current_thread(&self) -> u64 {
            self.host.current_thread()
        }
        fn create_event(&self) -> u64 {
            self.host.create_event()
        }
        fn wait(&self, e: u64) {
            self.host.wait(e)
        }
        fn set(&self, e: u64) {
            if self.hold.load(Ordering::SeqCst) {
                self.pending.lock().unwrap().push(e);
            } else {
                self.host.set(e);
            }
        }
        fn close(&self, e: u64) {
            self.host.close(e)
        }
    }

    /// ADR 0242: a leave frees the section and wakes a waiter, which competes for it: a running
    /// thread may take it first, and the waiter gets it at the next leave. The counts stay right.
    #[test]
    fn a_running_thread_takes_a_left_section_and_the_waiter_gets_it_later() {
        let h = Arc::new(Gated::default());
        let cs = Arc::new(CriticalSection::new());
        let got = Arc::new(AtomicU64::new(0));
        cs.enter(&*h);
        let t = {
            let (h, cs, got) = (h.clone(), cs.clone(), got.clone());
            std::thread::spawn(move || {
                cs.enter(&*h);
                got.store(1, Ordering::SeqCst);
                assert_eq!(cs.recursion_count.load(Ordering::Relaxed), 1);
                cs.leave(&*h);
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(cs.lock_count.load(Ordering::Relaxed), -3, "owner and one waiter counted");
        h.hold.store(true, Ordering::SeqCst);
        cs.leave(&*h);
        assert_eq!(cs.owning_thread.load(Ordering::Relaxed), 0, "free, not handed over");
        assert!(cs.try_enter(&*h), "a running thread takes it");
        assert_eq!(cs.lock_count.load(Ordering::Relaxed), -3);
        h.open();
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(got.load(Ordering::SeqCst), 0, "the waiter sleeps again");
        cs.leave(&*h);
        t.join().unwrap();
        assert_eq!(got.load(Ordering::SeqCst), 1);
        assert_eq!(cs.lock_count.load(Ordering::Relaxed), FREE);
        assert_eq!(cs.owning_thread.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn spin_count_keeps_the_flag_byte() {
        let cs = CriticalSection::new();
        cs.init(0x8100_0FA0);
        assert_eq!(cs.spin_count.load(Ordering::Relaxed), 0x8100_0FA0);
        assert_eq!(cs.spins(), 0xFA0);
    }
}
