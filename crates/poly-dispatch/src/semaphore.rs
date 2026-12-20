//! Counting semaphore state machine (`dispatch_semaphore_*`).

/// Return value from `dispatch_semaphore_wait` / `dispatch_group_wait` on
/// timeout (matches `KERN_OPERATION_TIMED_OUT`).
pub const KERN_OPERATION_TIMED_OUT: isize = 49;

/// Counting semaphore state tracked under an external lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Semaphore {
    initial: isize,
    count: isize,
    waiters: usize,
}

impl Semaphore {
    /// Creates a new semaphore with initial count `value`.
    ///
    /// Returns `None` if `value < 0`.
    pub const fn new(value: isize) -> Option<Self> {
        if value < 0 {
            return None;
        }
        Some(Self { initial: value, count: value, waiters: 0 })
    }

    /// Returns the initial value passed to [`Semaphore::new`].
    #[inline]
    pub const fn initial(&self) -> isize {
        self.initial
    }

    /// Returns the current available count.
    #[inline]
    pub const fn count(&self) -> isize {
        self.count
    }

    /// Returns the number of threads currently registered as waiting.
    #[inline]
    pub const fn waiters(&self) -> usize {
        self.waiters
    }

    /// Attempts to decrement the semaphore without blocking.
    ///
    /// Returns `true` if a permit was acquired, or `false` if `count == 0`.
    pub fn try_acquire(&mut self) -> bool {
        if self.count > 0 {
            self.count -= 1;
            true
        } else {
            false
        }
    }

    /// Registers a thread about to block waiting for a signal.
    pub fn add_waiter(&mut self) {
        self.waiters = self.waiters.saturating_add(1);
    }

    /// Unregisters a thread that has woken up or timed out.
    pub fn remove_waiter(&mut self) {
        self.waiters = self.waiters.saturating_sub(1);
    }

    /// Increments the semaphore count.
    ///
    /// Returns `true` if a waiting thread should be woken (i.e., there is an
    /// unserved waiter for this newly available permit).
    pub fn signal(&mut self) -> bool {
        self.count = self.count.saturating_add(1);
        self.waiters > 0 && self.count > 0 && (self.count as usize) <= self.waiters
    }

    /// Returns `true` if the current count is strictly less than the initial
    /// value, which triggers an unbalanced-release trap on final deallocation
    /// in macOS `libdispatch`.
    #[inline]
    pub const fn is_under_initial(&self) -> bool {
        self.count < self.initial
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_initial_value_rejected() {
        assert!(Semaphore::new(-1).is_none());
        assert!(Semaphore::new(isize::MIN).is_none());
        assert!(Semaphore::new(0).is_some());
        assert!(Semaphore::new(5).is_some());
    }

    #[test]
    fn acquire_signal_and_under_initial() {
        let mut sem = Semaphore::new(2).unwrap();
        assert_eq!(sem.initial(), 2);
        assert_eq!(sem.count(), 2);
        assert!(!sem.is_under_initial());

        assert!(sem.try_acquire());
        assert_eq!(sem.count(), 1);
        assert!(sem.is_under_initial());

        assert!(sem.try_acquire());
        assert_eq!(sem.count(), 0);
        assert!(sem.is_under_initial());

        assert!(!sem.try_acquire());
        assert_eq!(sem.count(), 0);

        // No waiters, so signal returns false.
        assert!(!sem.signal());
        assert_eq!(sem.count(), 1);
        assert!(sem.is_under_initial());

        assert!(!sem.signal());
        assert_eq!(sem.count(), 2);
        assert!(!sem.is_under_initial());

        // Over-signaling above initial is valid and not under initial.
        assert!(!sem.signal());
        assert_eq!(sem.count(), 3);
        assert!(!sem.is_under_initial());
    }

    #[test]
    fn waiter_wakeup_accounting() {
        let mut sem = Semaphore::new(0).unwrap();
        assert!(!sem.try_acquire());

        // Two waiters block.
        sem.add_waiter();
        sem.add_waiter();
        assert_eq!(sem.waiters(), 2);

        // First two signals each wake one waiter; third finds no unserved waiter.
        assert!(sem.signal());
        assert!(sem.signal());
        assert!(!sem.signal());
        assert_eq!(sem.count(), 3);

        // Both waiters wake, unregister, and acquire.
        sem.remove_waiter();
        assert!(sem.try_acquire());
        sem.remove_waiter();
        assert!(sem.try_acquire());
        assert_eq!(sem.waiters(), 0);
        assert_eq!(sem.count(), 1);
    }

    #[test]
    fn timeout_removes_waiter_cleanly() {
        let mut sem = Semaphore::new(0).unwrap();
        sem.add_waiter();
        assert_eq!(sem.waiters(), 1);
        sem.remove_waiter();
        assert_eq!(sem.waiters(), 0);
        // Saturating remove never underflows.
        sem.remove_waiter();
        assert_eq!(sem.waiters(), 0);
        // Subsequent signal sees no waiters.
        assert!(!sem.signal());
        assert_eq!(sem.count(), 1);
        assert_eq!(KERN_OPERATION_TIMED_OUT, 49);
    }
}
