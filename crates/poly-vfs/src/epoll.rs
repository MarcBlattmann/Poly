//! Epoll sets, as epoll(7), epoll_ctl(2) and epoll_wait(2) describe them.
//!
//! An [`Epoll`] has an interest list (entries keyed by descriptor number
//! and open file description, as Linux keys them) and a ready list. Each
//! entry is a [`Waker`] registered on its file's [`WaitQueue`]: a
//! notification puts it on the ready list and wakes the threads waiting on
//! the set (and the sets that contain this one). [`Epoll::wait`] takes the
//! ready list and asks each file what it is ready for now:
//!
//! - level-triggered (the default): a file still ready goes back on the
//!   ready list, so the next wait reports it again;
//! - edge-triggered (`EPOLLET`): it is reported once per notification;
//! - `EPOLLONESHOT`: after one report the entry is disabled until
//!   `EPOLL_CTL_MOD` re-arms it.
//!
//! `EPOLLEXCLUSIVE` is accepted with the documented restrictions and
//! otherwise has no effect: every waiter is woken (the man page allows
//! "one or more"). `EPOLLWAKEUP` is accepted and ignored (there is no
//! suspend). An entry whose open file description has been closed
//! everywhere is dropped at the next call (epoll(7): closing every
//! descriptor of a description removes it from all interest lists).
//! Regular files and directories cannot be added (`EPERM`).

use crate::file::OpenFile;
use crate::object::FileObject;
use crate::poll::{Blocker, PollEvents, Registration, Timeout, WaitQueue, Waker, Woke};
use crate::sync::SpinMutex;
use crate::{Errno, Result};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// `EPOLLEXCLUSIVE` (UAPI `linux/eventpoll.h`).
pub const EPOLLEXCLUSIVE: u32 = 1 << 28;
/// `EPOLLWAKEUP`.
pub const EPOLLWAKEUP: u32 = 1 << 29;
/// `EPOLLONESHOT`.
pub const EPOLLONESHOT: u32 = 1 << 30;
/// `EPOLLET`.
pub const EPOLLET: u32 = 1 << 31;

/// The flags `EPOLLEXCLUSIVE` may be combined with (epoll_ctl(2):
/// "EPOLLIN, EPOLLOUT, EPOLLWAKEUP, and EPOLLET").
const EXCLUSIVE_OK: u32 = 0x001 | 0x004 | EPOLLWAKEUP | EPOLLET | EPOLLEXCLUSIVE;

/// How deep epoll sets may nest (epoll_ctl(2): "a nesting depth of epoll
/// instances greater than 5" is `ELOOP`).
pub const MAX_NESTING: usize = 5;

/// `epoll_ctl`'s operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EpollOp {
    Add,
    Mod,
    Del,
}

/// `struct epoll_event`: the events (and flags) and the caller's data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EpollEvent {
    pub events: u32,
    pub data: u64,
}

/// An interest list entry's key: the descriptor and the open file
/// description's address.
type Key = (i32, usize);

fn key_of(fd: i32, file: &Arc<OpenFile>) -> Key {
    (fd, Arc::as_ptr(file) as usize)
}

/// One interest list entry.
struct Item {
    key: Key,
    file: Weak<OpenFile>,
    set: Weak<Epoll>,
    /// Events & flags as the last `ADD` / `MOD` gave them (lock-free).
    events: AtomicU32,
    /// Caller's `u64` user data (lock-free).
    data: AtomicU64,
    /// On the ready list.
    queued: AtomicBool,
    /// `EPOLLONESHOT` reported: no more events until `MOD`.
    disabled: AtomicBool,
    /// Removed via `DEL` or replaced after close; any stale ready-list
    /// reference is skipped in O(1) without scanning `ready`.
    removed: AtomicBool,
}

impl Item {
    #[inline]
    fn interest(&self) -> PollEvents {
        PollEvents::from_bits(self.events.load(Ordering::Acquire)) & PollEvents::ALL
    }

    #[inline]
    fn load_event(&self) -> EpollEvent {
        let events = self.events.load(Ordering::Acquire);
        let data = self.data.load(Ordering::Acquire);
        EpollEvent { events, data }
    }

    #[inline]
    fn store_event(&self, ev: EpollEvent) {
        self.data.store(ev.data, Ordering::Release);
        self.events.store(ev.events, Ordering::Release);
    }
}

impl Waker for Item {
    fn wake(&self, events: PollEvents) {
        if self.removed.load(Ordering::Acquire)
            || self.disabled.load(Ordering::Acquire)
            || !events.intersects(self.interest() | PollEvents::ALWAYS)
        {
            return;
        }
        if let Some(set) = self.set.upgrade() {
            set.mark_ready(self.key);
        }
    }
}

struct Entry {
    item: Arc<Item>,
    /// On the file's wait queue (none for a file whose readiness never
    /// changes).
    registration: Option<Registration>,
}

#[derive(Default)]
struct State {
    items: BTreeMap<Key, Entry>,
    ready: VecDeque<Arc<Item>>,
}

/// An epoll set.
pub struct Epoll {
    state: SpinMutex<State>,
    queue: Arc<WaitQueue>,
}

impl Epoll {
    pub fn new() -> Arc<Epoll> {
        Arc::new(Epoll { state: SpinMutex::new(State::default()), queue: Arc::new(WaitQueue::new()) })
    }

    /// Entries in the interest list (pruning dead entries if any).
    pub fn len(&self) -> usize {
        self.state.lock().items.values().filter(|e| e.item.file.strong_count() > 0).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The open file of the `nth` live entry registered as descriptor
    /// `fd` (kcmp(2) `KCMP_EPOLL_TFD`), entries with the same number in a
    /// fixed order.
    pub fn target(&self, fd: i32, nth: usize) -> Option<Arc<OpenFile>> {
        let s = self.state.lock();
        s.items.range((fd, 0)..=(fd, usize::MAX)).filter_map(|(_, e)| e.item.file.upgrade()).nth(nth)
    }

    /// Put entry `key` on the ready list (once) and wake the waiters.
    fn mark_ready(&self, key: Key) {
        let notify = {
            let mut s = self.state.lock();
            let Some(entry) = s.items.get(&key) else { return };
            if entry.item.removed.load(Ordering::Acquire) || entry.item.queued.swap(true, Ordering::AcqRel) {
                false
            } else {
                let item = entry.item.clone();
                s.ready.push_back(item);
                true
            }
        };
        if notify {
            self.queue.notify(PollEvents::READABLE);
        }
    }

    /// Put a known `item` on the ready list (once) without a `BTreeMap` lookup.
    fn mark_ready_item(&self, item: &Arc<Item>) {
        if item.removed.load(Ordering::Acquire) {
            return;
        }
        let notify = {
            let mut s = self.state.lock();
            if item.removed.load(Ordering::Acquire) || item.queued.swap(true, Ordering::AcqRel) {
                false
            } else {
                s.ready.push_back(item.clone());
                true
            }
        };
        if notify {
            self.queue.notify(PollEvents::READABLE);
        }
    }

    /// The epoll sets in this one's interest list.
    fn children(&self) -> Vec<Arc<Epoll>> {
        let files: Vec<Arc<OpenFile>> =
            self.state.lock().items.values().filter_map(|e| e.item.file.upgrade()).collect();
        files.iter().filter_map(|f| f.object_as::<Epoll>()).collect()
    }

    /// Whether `target` reaches `self` through nested sets, or nests more
    /// than `budget` deep.
    fn too_deep_or_loops(&self, target: &Arc<Epoll>, budget: usize) -> bool {
        if core::ptr::eq(Arc::as_ptr(target), self) {
            return true;
        }
        if budget == 0 {
            return true;
        }
        target.children().iter().any(|c| self.too_deep_or_loops(c, budget - 1))
    }

    /// `epoll_ctl(2)` for descriptor `fd`, open as `file`. Errors:
    /// `EINVAL` for `file` being this set, bad `EPOLLEXCLUSIVE` use;
    /// `EPERM` for a regular file or directory; `EEXIST` (`Add`) and
    /// `ENOENT` (`Mod`, `Del`); `ELOOP` for a loop of sets or nesting
    /// deeper than [`MAX_NESTING`].
    pub fn ctl(self: &Arc<Self>, op: EpollOp, fd: i32, file: &Arc<OpenFile>, event: EpollEvent) -> Result<()> {
        if file.object_as::<Epoll>().is_some_and(|e| Arc::ptr_eq(&e, self)) {
            return Err(Errno::EINVAL);
        }
        if file.object().is_none() && file.device().is_none() {
            return Err(if file.is_path_only() { Errno::EBADF } else { Errno::EPERM });
        }
        let exclusive = event.events & EPOLLEXCLUSIVE != 0;
        if op == EpollOp::Add && exclusive && event.events & !EXCLUSIVE_OK != 0 {
            return Err(Errno::EINVAL);
        }
        if op == EpollOp::Add
            && let Some(inner) = file.object_as::<Epoll>()
        {
            if exclusive {
                return Err(Errno::EINVAL);
            }
            if self.too_deep_or_loops(&inner, MAX_NESTING - 1) {
                return Err(Errno::ELOOP);
            }
        }
        let key = key_of(fd, file);
        let mut stale_entry: Option<Entry> = None;
        let mut unregistered: Option<Registration> = None;
        let mut added_item: Option<Arc<Item>> = None;
        let res = {
            let mut s = self.state.lock();
            match op {
                EpollOp::Add => {
                    if let Some(existing) = s.items.get(&key) {
                        if existing.item.file.strong_count() > 0 {
                            Err(Errno::EEXIST)
                        } else {
                            let old = s.items.remove(&key);
                            if let Some(ref o) = old {
                                o.item.removed.store(true, Ordering::Release);
                            }
                            stale_entry = old;
                            let item = Arc::new(Item {
                                key,
                                file: Arc::downgrade(file),
                                set: Arc::downgrade(self),
                                events: AtomicU32::new(event.events),
                                data: AtomicU64::new(event.data),
                                queued: AtomicBool::new(false),
                                disabled: AtomicBool::new(false),
                                removed: AtomicBool::new(false),
                            });
                            let interest = item.interest();
                            let registration = file.wait_queue().map(|q| q.register(interest, item.clone()));
                            added_item = Some(item.clone());
                            s.items.insert(key, Entry { item, registration });
                            Ok(())
                        }
                    } else {
                        let item = Arc::new(Item {
                            key,
                            file: Arc::downgrade(file),
                            set: Arc::downgrade(self),
                            events: AtomicU32::new(event.events),
                            data: AtomicU64::new(event.data),
                            queued: AtomicBool::new(false),
                            disabled: AtomicBool::new(false),
                            removed: AtomicBool::new(false),
                        });
                        let interest = item.interest();
                        let registration = file.wait_queue().map(|q| q.register(interest, item.clone()));
                        added_item = Some(item.clone());
                        s.items.insert(key, Entry { item, registration });
                        Ok(())
                    }
                }
                EpollOp::Mod => match s.items.get_mut(&key) {
                    None => Err(Errno::ENOENT),
                    Some(entry) if entry.item.file.strong_count() == 0 => {
                        let old = s.items.remove(&key);
                        if let Some(ref o) = old {
                            o.item.removed.store(true, Ordering::Release);
                        }
                        stale_entry = old;
                        Err(Errno::ENOENT)
                    }
                    Some(entry) => {
                        let old_events = entry.item.events.load(Ordering::Acquire);
                        if exclusive || old_events & EPOLLEXCLUSIVE != 0 {
                            Err(Errno::EINVAL)
                        } else {
                            entry.item.store_event(event);
                            entry.item.disabled.store(false, Ordering::Release);
                            let interest = entry.item.interest();
                            let item = entry.item.clone();
                            unregistered = entry.registration.take();
                            entry.registration = file.wait_queue().map(|q| q.register(interest, item.clone()));
                            added_item = Some(item);
                            Ok(())
                        }
                    }
                },
                EpollOp::Del => match s.items.remove(&key) {
                    None => Err(Errno::ENOENT),
                    Some(entry) => {
                        let alive = entry.item.file.strong_count() > 0;
                        entry.item.removed.store(true, Ordering::Release);
                        stale_entry = Some(entry);
                        if alive { Ok(()) } else { Err(Errno::ENOENT) }
                    }
                },
            }
        };
        // Old registrations go with no lock of the set held.
        drop(stale_entry);
        drop(unregistered);
        res?;
        if let Some(item) = added_item {
            // A file that is ready already is reported by the next wait.
            let interest = PollEvents::from_bits(event.events) & PollEvents::ALL;
            if file.poll().intersects(interest | PollEvents::ALWAYS) {
                self.mark_ready_item(&item);
            }
        }
        Ok(())
    }

    /// Take up to `max` events off the ready list (see the module
    /// documentation for what goes back on it).
    fn collect(&self, max: usize) -> Vec<EpollEvent> {
        let mut out = Vec::new();
        let mut reported: Vec<Arc<Item>> = Vec::new();
        let mut dead_keys: Vec<(Key, Arc<Item>)> = Vec::new();
        // Drain at most `max` items per pass from `s.ready` so we never
        // over-drain and re-enqueue untouched ready entries. A second pass
        // only runs if some popped entries turned out not ready / removed.
        let mut budget = {
            let s = self.state.lock();
            if s.ready.is_empty() {
                return out;
            }
            s.ready.len()
        };
        let mut stack_batch: [Option<Arc<Item>>; 32] = [const { None }; 32];
        let mut heap_batch: Vec<Arc<Item>> = Vec::new();
        while out.len() < max && budget > 0 {
            let want = (max - out.len()).min(budget);
            let mut stack_len = 0usize;
            heap_batch.clear();
            {
                let mut s = self.state.lock();
                if s.ready.is_empty() {
                    break;
                }
                let take_n = want.min(s.ready.len());
                if take_n <= stack_batch.len() {
                    for slot in &mut stack_batch[..take_n] {
                        let item = s.ready.pop_front().unwrap();
                        item.queued.store(false, Ordering::Release);
                        *slot = Some(item);
                    }
                    stack_len = take_n;
                } else {
                    heap_batch.reserve(take_n);
                    for _ in 0..take_n {
                        let item = s.ready.pop_front().unwrap();
                        item.queued.store(false, Ordering::Release);
                        heap_batch.push(item);
                    }
                }
            }
            let taken = if stack_len > 0 { stack_len } else { heap_batch.len() };
            budget = budget.saturating_sub(taken);

            let mut process = |item: Arc<Item>| {
                if item.removed.load(Ordering::Acquire) || item.disabled.load(Ordering::Acquire) {
                    return;
                }
                let Some(file) = item.file.upgrade() else {
                    dead_keys.push((item.key, item));
                    return;
                };
                let event = item.load_event();
                let interest = PollEvents::from_bits(event.events) & PollEvents::ALL;
                let events = file.poll() & (interest | PollEvents::ALWAYS);
                if events.is_empty() {
                    return;
                }
                out.push(EpollEvent { events: events.bits(), data: event.data });
                if event.events & EPOLLONESHOT != 0 {
                    item.disabled.store(true, Ordering::Release);
                } else if event.events & EPOLLET == 0 {
                    reported.push(item);
                }
            };

            if stack_len > 0 {
                for slot in &mut stack_batch[..stack_len] {
                    if let Some(item) = slot.take() {
                        process(item);
                    }
                }
            } else {
                for item in heap_batch.drain(..) {
                    process(item);
                }
            }
        }
        if !reported.is_empty() || !dead_keys.is_empty() {
            let mut dropped = Vec::new();
            {
                let mut s = self.state.lock();
                for item in reported {
                    if !item.removed.load(Ordering::Acquire) && !item.queued.swap(true, Ordering::AcqRel) {
                        s.ready.push_back(item);
                    }
                }
                for (key, dead_item) in dead_keys {
                    if s.items.get(&key).is_some_and(|e| Arc::ptr_eq(&e.item, &dead_item))
                        && let Some(e) = s.items.remove(&key)
                    {
                        e.item.removed.store(true, Ordering::Release);
                        dropped.push(e);
                    }
                }
            }
            drop(dropped);
        }
        out
    }

    /// `epoll_wait(2)`: up to `max` (at least 1) ready events; waits until
    /// there are some, `timeout` passes (then none) or the thread is
    /// interrupted (`EINTR`).
    pub fn wait(&self, max: usize, blocker: &mut dyn Blocker, timeout: Timeout) -> Result<Vec<EpollEvent>> {
        let max = max.max(1);
        let out = self.collect(max);
        if !out.is_empty() || timeout == Timeout::Now {
            return Ok(out);
        }
        let _registered = self.queue.register(PollEvents::READABLE, blocker.waker());
        let until = match timeout {
            Timeout::At(t) => Some(t),
            _ => None,
        };
        loop {
            let out = self.collect(max);
            if !out.is_empty() {
                return Ok(out);
            }
            match blocker.block(until) {
                Woke::Interrupted => return Err(Errno::EINTR),
                Woke::TimedOut => return Ok(self.collect(max)),
                Woke::Woken => {}
            }
        }
    }
}

impl core::fmt::Debug for Epoll {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let s = self.state.lock();
        f.debug_struct("Epoll").field("items", &s.items.len()).field("ready", &s.ready.len()).finish()
    }
}

impl FileObject for Epoll {
    fn seek_stays_at_zero(&self) -> bool {
        true
    }

    fn read(&self, _: &mut [u8]) -> Result<usize> {
        Err(Errno::EINVAL)
    }

    fn write(&self, _: &[u8]) -> Result<usize> {
        Err(Errno::EINVAL)
    }

    /// Readable when a wait would report something (epoll(7): an epoll
    /// file descriptor is "readable" when it has events), without taking
    /// anything off the ready list.
    fn poll(&self) -> PollEvents {
        let ready: Vec<Arc<Item>> = {
            let s = self.state.lock();
            if s.ready.is_empty() {
                return PollEvents::NONE;
            }
            s.ready.iter().cloned().collect()
        };
        let any = ready.iter().any(|item| {
            !item.removed.load(Ordering::Acquire)
                && !item.disabled.load(Ordering::Acquire)
                && item.file.upgrade().is_some_and(|f| f.poll().intersects(item.interest() | PollEvents::ALWAYS))
        });
        if any { PollEvents::READABLE } else { PollEvents::NONE }
    }

    fn wait_queue(&self) -> Option<&Arc<WaitQueue>> {
        Some(&self.queue)
    }
}
