//! Task group synchronization state (`dispatch_group_*`).

use alloc::vec::Vec;
use core::fmt;

/// A completion callback registered via `dispatch_group_notify` /
/// `dispatch_group_notify_f`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotifyItem {
    /// Target queue identifier to dispatch the callback onto.
    pub queue_id: u64,
    /// Work function or block invocation pointer.
    pub work_fn: u64,
    /// Context argument (or block pointer when `is_block` is `true`).
    pub ctx: u64,
    /// Whether this callback is an Objective-C/C block rather than a function
    /// pointer with separate context.
    pub is_block: bool,
}

/// Returned by [`Group::leave`] when `leave()` is called more times than
/// `enter()` (unbalanced leave, which traps on macOS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupUnderflow;

impl fmt::Display for GroupUnderflow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("dispatch group leave called with count already at zero")
    }
}

/// Dispatch group state tracking outstanding entries and queued notify items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    count: isize,
    notify: Vec<NotifyItem>,
}

impl Group {
    /// Creates a new empty dispatch group (`count == 0`).
    pub const fn new() -> Self {
        Self { count: 0, notify: Vec::new() }
    }

    /// Returns the current number of outstanding entries.
    #[inline]
    pub const fn count(&self) -> isize {
        self.count
    }

    /// Returns the number of currently queued notify callbacks.
    #[inline]
    pub fn pending_notify_count(&self) -> usize {
        self.notify.len()
    }

    /// Returns `true` when there are no outstanding entries (`count == 0`).
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Increments the group's active entry count (`dispatch_group_enter`).
    pub fn enter(&mut self) {
        self.count = self.count.saturating_add(1);
    }

    /// Decrements the group's active entry count (`dispatch_group_leave`).
    ///
    /// - Returns `Err(GroupUnderflow)` if `count <= 0` without modifying state.
    /// - When `count` transitions from `1 -> 0`, drains and returns all queued
    ///   [`NotifyItem`]s in FIFO order for immediate submission.
    /// - Otherwise returns `Ok(Vec::new())`.
    pub fn leave(&mut self) -> Result<Vec<NotifyItem>, GroupUnderflow> {
        if self.count <= 0 {
            return Err(GroupUnderflow);
        }
        self.count -= 1;
        if self.count == 0 { Ok(core::mem::take(&mut self.notify)) } else { Ok(Vec::new()) }
    }

    /// Registers a notification callback (`dispatch_group_notify`).
    ///
    /// If the group is already empty (`count == 0`), returns `Some(item)` so
    /// the caller dispatches it immediately. Otherwise queues `item` until the
    /// next `1 -> 0` transition and returns `None`.
    pub fn add_notify(&mut self, item: NotifyItem) -> Option<NotifyItem> {
        if self.count == 0 {
            Some(item)
        } else {
            self.notify.push(item);
            None
        }
    }
}

impl Default for Group {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn item(id: u64) -> NotifyItem {
        NotifyItem { queue_id: id, work_fn: 0x1000 + id, ctx: 0x2000 + id, is_block: id.is_multiple_of(2) }
    }

    #[test]
    fn empty_group_fires_notify_immediately_and_rejects_leave() {
        let mut g = Group::new();
        assert!(g.is_empty());
        assert_eq!(g.count(), 0);
        assert_eq!(g.leave(), Err(GroupUnderflow));
        assert!(g.is_empty());

        let n = item(1);
        assert_eq!(g.add_notify(n), Some(n));
        assert_eq!(g.pending_notify_count(), 0);
    }

    #[test]
    fn enter_leave_drains_notifies_in_fifo_order() {
        let mut g = Group::default();
        g.enter();
        g.enter();
        assert!(!g.is_empty());
        assert_eq!(g.count(), 2);

        let n1 = item(10);
        let n2 = item(20);
        assert_eq!(g.add_notify(n1), None);
        assert_eq!(g.add_notify(n2), None);
        assert_eq!(g.pending_notify_count(), 2);

        // First leave brings count 2 -> 1: nothing drained yet.
        assert_eq!(g.leave(), Ok(Vec::new()));
        assert_eq!(g.count(), 1);
        assert_eq!(g.pending_notify_count(), 2);

        // Second leave brings count 1 -> 0: both drained in FIFO order.
        assert_eq!(g.leave(), Ok(vec![n1, n2]));
        assert!(g.is_empty());
        assert_eq!(g.pending_notify_count(), 0);

        // Extra leave underflows.
        assert_eq!(g.leave(), Err(GroupUnderflow));
    }

    #[test]
    fn reusable_across_multiple_cycles() {
        let mut g = Group::new();
        g.enter();
        let n1 = item(1);
        assert_eq!(g.add_notify(n1), None);
        assert_eq!(g.leave(), Ok(vec![n1]));

        // Second cycle does not re-fire n1.
        g.enter();
        let n2 = item(2);
        assert_eq!(g.add_notify(n2), None);
        assert_eq!(g.leave(), Ok(vec![n2]));

        // Notify on now-empty group fires immediately.
        let n3 = item(3);
        assert_eq!(g.add_notify(n3), Some(n3));
    }
}
