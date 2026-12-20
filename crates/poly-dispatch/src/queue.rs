//! Dispatch queue scheduling, barrier ordering, queue-specific key-value
//! storage, delayed work descriptors, and target-queue chain lookup.

use alloc::collections::VecDeque;
use alloc::vec;
use alloc::vec::Vec;

use crate::qos::{GlobalQueueKind, QOS_CLASS_USER_INTERACTIVE};

/// A single unit of work submitted to a dispatch queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkItem {
    /// Function pointer (or block invoke pointer when `is_block` is `true`).
    pub func: usize,
    /// Context pointer (or block pointer when `is_block` is `true`).
    pub context: usize,
    /// Whether this item is an Objective-C/C block.
    pub is_block: bool,
    /// Whether this item was submitted as a barrier (`dispatch_barrier_*`).
    pub barrier: bool,
    /// Associated group identifier (`0` if not part of a group).
    pub group_id: u64,
}

/// A delayed work item scheduled via `dispatch_after` / `dispatch_after_f`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DelayedItem {
    /// `dispatch_time_t` deadline (monotonic ticks or wall-clock encoded).
    pub deadline: u64,
    /// Monotonically increasing sequence number for FIFO tie-breaking.
    pub seq: u64,
    /// Target queue identifier.
    pub queue_id: u64,
    /// Work item to enqueue once `deadline` elapses.
    pub item: WorkItem,
}

/// Kind of dispatch queue, determining concurrency and barrier semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QueueKind {
    /// Main-thread serial queue (`dispatch_get_main_queue`).
    Main,
    /// Global concurrent root queue (`dispatch_get_global_queue`).
    Global(GlobalQueueKind),
    /// User-created serial queue.
    Serial,
    /// User-created concurrent queue.
    Concurrent,
}

/// State of a dispatch queue: pending FIFO work items, active/barrier tracking,
/// label, QoS metadata, target queue, and queue-specific key-value storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Queue {
    /// Unique queue identifier.
    pub id: u64,
    /// Concurrency/role kind of this queue.
    pub kind: QueueKind,
    /// NUL-terminated copy of the queue label (always ends with `0u8`).
    pub label: Vec<u8>,
    /// Reported QoS class (`QOS_CLASS_*`).
    pub qos_class: u32,
    /// Relative priority within the QoS class (`0` down to `-15`).
    pub relative_priority: i32,
    /// Optional target queue identifier.
    pub target_queue: Option<u64>,
    /// FIFO queue of pending work items.
    pub pending: VecDeque<WorkItem>,
    /// Number of currently executing work items on this queue.
    pub active_count: usize,
    /// Whether a barrier item is currently executing (custom concurrent queues).
    pub barrier_active: bool,
    /// Queue-specific `(key, value, destructor_fn)` entries.
    pub specifics: Vec<(usize, usize, Option<usize>)>,
}

/// Normalizes an optional byte label into a guaranteed NUL-terminated `Vec<u8>`.
fn copy_nul_terminated_label(label: Option<&[u8]>) -> Vec<u8> {
    let Some(bytes) = label else {
        return vec![0u8];
    };
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let mut out = Vec::with_capacity(end + 1);
    out.extend_from_slice(&bytes[..end]);
    out.push(0);
    out
}

impl Queue {
    /// Creates a new queue with a NUL-terminated copy of `label`.
    pub fn new(
        id: u64,
        kind: QueueKind,
        label: Option<&[u8]>,
        qos_class: u32,
        relative_priority: i32,
        target_queue: Option<u64>,
    ) -> Self {
        Self {
            id,
            kind,
            label: copy_nul_terminated_label(label),
            qos_class,
            relative_priority,
            target_queue,
            pending: VecDeque::new(),
            active_count: 0,
            barrier_active: false,
            specifics: Vec::new(),
        }
    }

    /// Creates the main-thread serial queue (`"com.apple.main-thread\0"`).
    pub fn new_main(id: u64) -> Self {
        Self::new(id, QueueKind::Main, Some(b"com.apple.main-thread\0"), QOS_CLASS_USER_INTERACTIVE, 0, None)
    }

    /// Creates one of the system's global concurrent queues.
    pub fn new_global(id: u64, global_kind: GlobalQueueKind) -> Self {
        Self::new(
            id,
            QueueKind::Global(global_kind),
            Some(global_kind.label()),
            global_kind.reported_qos_class(),
            0,
            None,
        )
    }

    /// Returns the NUL-terminated label slice.
    #[inline]
    pub fn label_bytes(&self) -> &[u8] {
        &self.label
    }

    /// Sets, replaces, or clears (`value == 0`) a queue-specific entry
    /// (`dispatch_queue_set_specific`).
    ///
    /// Returns `Some((old_dtor, old_value))` when an existing entry with a
    /// non-null destructor is replaced or cleared, so the caller can invoke
    /// `old_dtor(old_value)` asynchronously.
    pub fn set_specific(&mut self, key: usize, value: usize, dtor: Option<usize>) -> Option<(usize, usize)> {
        if let Some(idx) = self.specifics.iter().position(|&(k, _, _)| k == key) {
            let (_, old_val, old_dtor) = if value == 0 {
                self.specifics.remove(idx)
            } else {
                core::mem::replace(&mut self.specifics[idx], (key, value, dtor))
            };
            old_dtor.filter(|&d| d != 0).and_then(|d| (old_val != 0).then_some((d, old_val)))
        } else {
            if value != 0 {
                self.specifics.push((key, value, dtor));
            }
            None
        }
    }

    /// Returns the value associated with `key` on this queue, or `0` if absent
    /// (`dispatch_queue_get_specific`).
    pub fn get_specific(&self, key: usize) -> usize {
        self.specifics.iter().find(|&&(k, _, _)| k == key).map_or(0, |&(_, v, _)| v)
    }

    /// Drains all queue-specific entries and returns `(dtor, value)` pairs for
    /// entries that have a non-null destructor and non-zero value (for queue
    /// deallocation).
    pub fn take_all_specifics(&mut self) -> Vec<(usize, usize)> {
        self.specifics
            .drain(..)
            .filter_map(|(_, val, dtor)| {
                let d = dtor.filter(|&d| d != 0)?;
                (val != 0).then_some((d, val))
            })
            .collect()
    }

    /// Appends `item` to the tail of this queue's pending FIFO.
    pub fn push_work(&mut self, item: WorkItem) {
        self.pending.push_back(item);
    }

    /// Pops and marks active the next runnable work item according to queue
    /// concurrency and barrier rules:
    ///
    /// - `Serial` / `Main`: runnable iff `active_count == 0`.
    /// - `Concurrent`: if the front item has `barrier == true`, runnable iff
    ///   `active_count == 0`; if `barrier == false`, runnable iff
    ///   `!barrier_active`.
    /// - `Global(_)`: `barrier` flag is ignored; front item is always runnable.
    pub fn pop_next_runnable(&mut self) -> Option<WorkItem> {
        let front = self.pending.front()?;
        match self.kind {
            QueueKind::Serial | QueueKind::Main => {
                if self.active_count != 0 {
                    return None;
                }
                let item = self.pending.pop_front()?;
                self.active_count = 1;
                Some(item)
            }
            QueueKind::Concurrent => {
                if front.barrier {
                    if self.active_count != 0 {
                        return None;
                    }
                    let item = self.pending.pop_front()?;
                    self.active_count += 1;
                    self.barrier_active = true;
                    Some(item)
                } else {
                    if self.barrier_active {
                        return None;
                    }
                    let item = self.pending.pop_front()?;
                    self.active_count += 1;
                    Some(item)
                }
            }
            QueueKind::Global(_) => {
                let item = self.pending.pop_front()?;
                self.active_count += 1;
                Some(item)
            }
        }
    }

    /// Marks one executing work item as completed, clearing `barrier_active`
    /// when `was_barrier` is `true`.
    pub fn finish_work(&mut self, was_barrier: bool) {
        self.active_count = self.active_count.saturating_sub(1);
        if was_barrier {
            self.barrier_active = false;
        }
    }
}

/// Walks a queue's target-queue chain nearest-first to resolve
/// `dispatch_get_specific(key)`, with stack-allocated cycle detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpecificLookup;

impl SpecificLookup {
    /// Maximum target-queue chain depth walked before stopping.
    pub const MAX_DEPTH: usize = 64;

    /// Walks from `start_queue_id` through `parent_of`, returning the first
    /// non-zero value returned by `get_on_queue(queue_id, key)`, or `0` if
    /// absent or a cycle is encountered.
    pub fn get<G, P>(start_queue_id: u64, key: usize, mut get_on_queue: G, mut parent_of: P) -> usize
    where
        G: FnMut(u64, usize) -> usize,
        P: FnMut(u64) -> Option<u64>,
    {
        let mut visited = [0u64; Self::MAX_DEPTH];
        let mut len = 0usize;
        let mut current = Some(start_queue_id);
        while let Some(qid) = current {
            if len >= Self::MAX_DEPTH || visited[..len].contains(&qid) {
                break;
            }
            visited[len] = qid;
            len += 1;
            let val = get_on_queue(qid, key);
            if val != 0 {
                return val;
            }
            current = parent_of(qid);
        }
        0
    }

    /// Convenience wrapper over [`SpecificLookup::get`] that reads specifics
    /// from `queue_by_id` while walking `parent_of`.
    pub fn get_in_queues<'a, F, P>(start_queue_id: u64, key: usize, mut queue_by_id: F, parent_of: P) -> usize
    where
        F: FnMut(u64) -> Option<&'a Queue>,
        P: FnMut(u64) -> Option<u64>,
    {
        Self::get(start_queue_id, key, |qid, k| queue_by_id(qid).map_or(0, |q| q.get_specific(k)), parent_of)
    }

    /// Convenience wrapper walking each queue's own `target_queue` field.
    pub fn get_following_targets<'a, F>(start_queue_id: u64, key: usize, mut queue_by_id: F) -> usize
    where
        F: FnMut(u64) -> Option<&'a Queue>,
    {
        let mut visited = [0u64; Self::MAX_DEPTH];
        let mut len = 0usize;
        let mut current = Some(start_queue_id);
        while let Some(qid) = current {
            if len >= Self::MAX_DEPTH || visited[..len].contains(&qid) {
                break;
            }
            visited[len] = qid;
            len += 1;
            let Some(q) = queue_by_id(qid) else {
                break;
            };
            let val = q.get_specific(key);
            if val != 0 {
                return val;
            }
            current = q.target_queue;
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qos::QOS_CLASS_DEFAULT;

    fn work(id: usize, barrier: bool) -> WorkItem {
        WorkItem { func: 0x1000 + id, context: 0x2000 + id, is_block: false, barrier, group_id: 0 }
    }

    #[test]
    fn label_copy_is_always_nul_terminated() {
        let q1 = Queue::new(1, QueueKind::Serial, Some(b"com.example.q"), 0, 0, None);
        assert_eq!(q1.label_bytes(), b"com.example.q\0");

        let q2 = Queue::new(2, QueueKind::Serial, Some(b"com.example.nul\0ignored"), 0, 0, None);
        assert_eq!(q2.label_bytes(), b"com.example.nul\0");

        let q3 = Queue::new(3, QueueKind::Serial, None, 0, 0, None);
        assert_eq!(q3.label_bytes(), b"\0");

        let main = Queue::new_main(0);
        assert_eq!(main.label_bytes(), b"com.apple.main-thread\0");

        let global = Queue::new_global(10, GlobalQueueKind::Default);
        assert_eq!(global.label_bytes(), b"com.apple.root.default-qos\0");
        assert_eq!(global.qos_class, 0);
    }

    #[test]
    fn serial_and_main_queue_allow_one_active_item() {
        for kind in [QueueKind::Serial, QueueKind::Main] {
            let mut q = Queue::new(1, kind, None, QOS_CLASS_DEFAULT, 0, None);
            let w1 = work(1, false);
            let w2 = work(2, true);
            q.push_work(w1);
            q.push_work(w2);

            assert_eq!(q.pop_next_runnable(), Some(w1));
            assert_eq!(q.active_count, 1);
            assert_eq!(q.pop_next_runnable(), None);

            q.finish_work(w1.barrier);
            assert_eq!(q.active_count, 0);
            assert_eq!(q.pop_next_runnable(), Some(w2));
            assert_eq!(q.pop_next_runnable(), None);

            q.finish_work(w2.barrier);
            assert_eq!(q.active_count, 0);
            assert_eq!(q.pop_next_runnable(), None);
        }
    }

    #[test]
    fn concurrent_queue_enforces_fifo_barriers() {
        let mut q = Queue::new(2, QueueKind::Concurrent, None, 0, 0, None);
        let n1 = work(1, false);
        let n2 = work(2, false);
        let b1 = work(3, true);
        let n3 = work(4, false);
        let b2 = work(5, true);
        let n4 = work(6, false);

        for item in [n1, n2, b1, n3, b2, n4] {
            q.push_work(item);
        }

        // n1 and n2 can run concurrently.
        assert_eq!(q.pop_next_runnable(), Some(n1));
        assert_eq!(q.pop_next_runnable(), Some(n2));
        assert_eq!(q.active_count, 2);
        assert!(!q.barrier_active);

        // Front is now b1: blocked while n1/n2 are active, and n3 cannot jump ahead!
        assert_eq!(q.pop_next_runnable(), None);

        q.finish_work(false);
        assert_eq!(q.pop_next_runnable(), None);

        q.finish_work(false);
        assert_eq!(q.active_count, 0);

        // Now b1 runs exclusively.
        assert_eq!(q.pop_next_runnable(), Some(b1));
        assert_eq!(q.active_count, 1);
        assert!(q.barrier_active);

        // n3 is blocked while b1 is active.
        assert_eq!(q.pop_next_runnable(), None);

        q.finish_work(true);
        assert_eq!(q.active_count, 0);
        assert!(!q.barrier_active);

        // n3 runs; b2 waits for n3.
        assert_eq!(q.pop_next_runnable(), Some(n3));
        assert_eq!(q.pop_next_runnable(), None);
        q.finish_work(false);

        // b2 runs exclusively; n4 waits.
        assert_eq!(q.pop_next_runnable(), Some(b2));
        assert_eq!(q.pop_next_runnable(), None);
        q.finish_work(true);

        // Finally n4 runs.
        assert_eq!(q.pop_next_runnable(), Some(n4));
        q.finish_work(false);
        assert_eq!(q.active_count, 0);
    }

    #[test]
    fn global_queue_ignores_barrier_flag() {
        let mut q = Queue::new_global(100, GlobalQueueKind::UserInitiated);
        let n1 = work(1, false);
        let b1 = work(2, true);
        let n2 = work(3, false);
        q.push_work(n1);
        q.push_work(b1);
        q.push_work(n2);

        // All three are immediately runnable without blocking on barrier.
        assert_eq!(q.pop_next_runnable(), Some(n1));
        assert_eq!(q.pop_next_runnable(), Some(b1));
        assert_eq!(q.pop_next_runnable(), Some(n2));
        assert_eq!(q.active_count, 3);
        assert!(!q.barrier_active);

        q.finish_work(false);
        q.finish_work(true);
        q.finish_work(false);
        assert_eq!(q.active_count, 0);
        assert!(!q.barrier_active);
    }

    #[test]
    fn queue_specifics_set_replace_clear_and_dealloc() {
        let mut q = Queue::new(1, QueueKind::Serial, None, 0, 0, None);
        let k1 = 0x10;
        let k2 = 0x20;
        let k3 = 0x30;

        assert_eq!(q.get_specific(k1), 0);
        // Clearing absent key is a no-op.
        assert_eq!(q.set_specific(k1, 0, Some(0xD1)), None);
        assert!(q.specifics.is_empty());

        // Set initial value.
        assert_eq!(q.set_specific(k1, 100, Some(0xD1)), None);
        assert_eq!(q.get_specific(k1), 100);

        // Replace returns old (dtor, value).
        assert_eq!(q.set_specific(k1, 200, Some(0xD2)), Some((0xD1, 100)));
        assert_eq!(q.get_specific(k1), 200);

        // Clear with value == 0 removes entry and returns old (dtor, value).
        assert_eq!(q.set_specific(k1, 0, None), Some((0xD2, 200)));
        assert_eq!(q.get_specific(k1), 0);

        // Key without destructor returns None on clear/replace.
        assert_eq!(q.set_specific(k2, 300, None), None);
        assert_eq!(q.set_specific(k2, 400, Some(0xD3)), None);
        assert_eq!(q.set_specific(k3, 500, None), None);

        // take_all_specifics drains all entries and returns only those with non-null dtor.
        let dtors = q.take_all_specifics();
        assert_eq!(dtors, vec![(0xD3, 400)]);
        assert!(q.specifics.is_empty());
        assert_eq!(q.get_specific(k2), 0);
        assert_eq!(q.get_specific(k3), 0);
    }

    #[test]
    fn specific_lookup_walks_target_chain_nearest_first_and_handles_cycles() {
        let mut root = Queue::new(1, QueueKind::Serial, None, 0, 0, None);
        let mut mid = Queue::new(2, QueueKind::Serial, None, 0, 0, Some(1));
        let mut leaf = Queue::new(3, QueueKind::Serial, None, 0, 0, Some(2));

        let key_shared = 0xAA;
        let key_root_only = 0xBB;
        let key_missing = 0xCC;

        root.set_specific(key_shared, 111, None);
        root.set_specific(key_root_only, 222, None);
        mid.set_specific(key_shared, 333, None);

        let queues = [root, mid, leaf.clone()];
        let lookup = |id: u64| queues.iter().find(|q| q.id == id);

        // Leaf inherits mid's shadowed value for key_shared, and root's value for key_root_only.
        assert_eq!(SpecificLookup::get_following_targets(3, key_shared, lookup), 333);
        assert_eq!(SpecificLookup::get_following_targets(3, key_root_only, lookup), 222);
        assert_eq!(SpecificLookup::get_following_targets(3, key_missing, lookup), 0);

        // Direct leaf value shadows mid and root.
        leaf.set_specific(key_shared, 444, None);
        let queues2 = [queues[0].clone(), queues[1].clone(), leaf];
        let lookup2 = |id: u64| queues2.iter().find(|q| q.id == id);
        assert_eq!(
            SpecificLookup::get_in_queues(3, key_shared, lookup2, |id| lookup2(id).and_then(|q| q.target_queue)),
            444
        );

        // Cycle (10 -> 11 -> 10) terminates cleanly and returns 0.
        let val = SpecificLookup::get(
            10,
            key_missing,
            |_, _| 0,
            |id| match id {
                10 => Some(11),
                11 => Some(10),
                _ => None,
            },
        );
        assert_eq!(val, 0);

        // Self-loop (20 -> 20) terminates immediately.
        let mut calls = 0usize;
        let val2 = SpecificLookup::get(
            20,
            key_missing,
            |_, _| {
                calls += 1;
                0
            },
            Some,
        );
        assert_eq!(val2, 0);
        assert_eq!(calls, 1);
    }

    #[test]
    fn delayed_item_fields_accessible() {
        let d = DelayedItem { deadline: 5000, seq: 1, queue_id: 7, item: work(9, false) };
        assert_eq!(d.deadline, 5000);
        assert_eq!(d.seq, 1);
        assert_eq!(d.queue_id, 7);
        assert_eq!(d.item.func, 0x1009);
    }
}
