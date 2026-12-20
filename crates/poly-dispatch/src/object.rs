//! Shared dispatch object lifecycle metadata: reference counts, suspension
//! counts, user context, finalizers, and target queues.

/// Sentinel reference count for immortal dispatch objects (the main queue and
/// global concurrent queues).
pub const IMMORTAL_REFCOUNT: usize = usize::MAX;

/// Common metadata embedded in every dispatch object (`Queue`, `Group`,
/// `Semaphore`, `Source`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectMeta {
    /// Reference count (`usize::MAX` for immortal objects).
    pub refcount: usize,
    /// Suspension depth (`0` means active/resumed; `> 0` means suspended).
    pub suspend_count: usize,
    /// User-supplied context pointer (`dispatch_set_context`).
    pub context: usize,
    /// Optional finalizer function pointer (`dispatch_set_finalizer_f`).
    pub finalizer: Option<usize>,
    /// Optional target queue identifier (`dispatch_set_target_queue`).
    pub target_queue: Option<u64>,
}

impl ObjectMeta {
    /// Creates metadata for a normal active object (`refcount = 1`,
    /// `suspend_count = 0`).
    pub const fn new() -> Self {
        Self { refcount: 1, suspend_count: 0, context: 0, finalizer: None, target_queue: None }
    }

    /// Creates metadata for an object that starts suspended (such as a newly
    /// created `dispatch_source_t` with `refcount = 1`, `suspend_count = 1`).
    pub const fn new_suspended() -> Self {
        Self { refcount: 1, suspend_count: 1, context: 0, finalizer: None, target_queue: None }
    }

    /// Creates metadata for an immortal object (`refcount = usize::MAX`).
    ///
    /// Retain, release, suspend, and resume are no-ops on immortal objects.
    pub const fn immortal() -> Self {
        Self { refcount: IMMORTAL_REFCOUNT, suspend_count: 0, context: 0, finalizer: None, target_queue: None }
    }

    /// Returns `true` if this object is immortal (`refcount == usize::MAX`).
    #[inline]
    pub const fn is_immortal(&self) -> bool {
        self.refcount == IMMORTAL_REFCOUNT
    }

    /// Returns `true` if this object is currently suspended.
    #[inline]
    pub const fn is_suspended(&self) -> bool {
        self.suspend_count > 0
    }

    /// Increments the reference count (`dispatch_retain`).
    ///
    /// No-op for immortal objects; saturates below [`IMMORTAL_REFCOUNT`] so a
    /// normal object can never accidentally become immortal.
    pub fn retain(&mut self) {
        if !self.is_immortal() && self.refcount < IMMORTAL_REFCOUNT - 1 {
            self.refcount += 1;
        }
    }

    /// Decrements the reference count (`dispatch_release`).
    ///
    /// Returns `true` when `refcount` transitions to `0` (indicating the
    /// object should be finalized and freed). Immortal objects never reach `0`
    /// and always return `false`.
    pub fn release(&mut self) -> bool {
        if self.is_immortal() || self.refcount == 0 {
            return false;
        }
        self.refcount -= 1;
        self.refcount == 0
    }

    /// Increments the suspension depth (`dispatch_suspend`).
    ///
    /// No-op for immortal objects (main and global queues cannot be suspended).
    pub fn suspend(&mut self) {
        if self.is_immortal() {
            return;
        }
        self.suspend_count = self.suspend_count.saturating_add(1);
    }

    /// Decrements the suspension depth (`dispatch_resume`).
    ///
    /// Returns `true` strictly when `suspend_count` transitions from `1 -> 0`
    /// (indicating the object became active and pending work/events should now
    /// be scheduled). No-op returning `false` for immortal objects or when
    /// `suspend_count == 0`.
    pub fn resume(&mut self) -> bool {
        if self.is_immortal() || self.suspend_count == 0 {
            return false;
        }
        self.suspend_count -= 1;
        self.suspend_count == 0
    }

    /// Returns `Some((finalizer, context))` if a non-null finalizer is
    /// installed **and** `context != 0`.
    ///
    /// Matches macOS `libdispatch`: finalizers are never invoked when the
    /// object's context is `NULL` (`0`).
    pub fn finalizer_if_nonnull_context(&self) -> Option<(usize, usize)> {
        if self.context == 0 {
            return None;
        }
        self.finalizer.filter(|&f| f != 0).map(|f| (f, self.context))
    }
}

impl Default for ObjectMeta {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retain_and_release_lifecycle() {
        let mut meta = ObjectMeta::new();
        assert_eq!(meta.refcount, 1);
        assert!(!meta.is_immortal());

        meta.retain();
        assert_eq!(meta.refcount, 2);
        assert!(!meta.release());
        assert_eq!(meta.refcount, 1);
        assert!(meta.release());
        assert_eq!(meta.refcount, 0);

        // Further release does not underflow or report 0-transition twice.
        assert!(!meta.release());
        assert_eq!(meta.refcount, 0);
    }

    #[test]
    fn immortal_never_releases_or_suspends() {
        let mut meta = ObjectMeta::immortal();
        assert!(meta.is_immortal());
        meta.retain();
        assert_eq!(meta.refcount, IMMORTAL_REFCOUNT);
        for _ in 0..10 {
            assert!(!meta.release());
            assert_eq!(meta.refcount, IMMORTAL_REFCOUNT);
        }

        meta.suspend();
        assert!(!meta.is_suspended());
        assert_eq!(meta.suspend_count, 0);
        assert!(!meta.resume());
    }

    #[test]
    fn suspend_and_resume_transitions() {
        let mut meta = ObjectMeta::new();
        assert!(!meta.is_suspended());
        assert!(!meta.resume());

        meta.suspend();
        assert!(meta.is_suspended());
        meta.suspend();
        assert_eq!(meta.suspend_count, 2);

        // 2 -> 1: still suspended, returns false.
        assert!(!meta.resume());
        assert!(meta.is_suspended());

        // 1 -> 0: transitioned to active, returns true.
        assert!(meta.resume());
        assert!(!meta.is_suspended());

        // 0 -> 0: returns false.
        assert!(!meta.resume());

        // Sources start suspended (count = 1).
        let mut src_meta = ObjectMeta::new_suspended();
        assert!(src_meta.is_suspended());
        assert!(src_meta.resume());
        assert!(!src_meta.is_suspended());
    }

    #[test]
    fn finalizer_requires_nonnull_context_and_nonnull_fn() {
        let mut meta = ObjectMeta::new();
        assert_eq!(meta.finalizer_if_nonnull_context(), None);

        // Finalizer set, context still 0 -> None!
        meta.finalizer = Some(0xDEAD_BEEF);
        assert_eq!(meta.finalizer_if_nonnull_context(), None);

        // Context set -> Some((finalizer, context)).
        meta.context = 0x1234_5678;
        assert_eq!(meta.finalizer_if_nonnull_context(), Some((0xDEAD_BEEF, 0x1234_5678)));

        // Context cleared back to 0 -> None!
        meta.context = 0;
        assert_eq!(meta.finalizer_if_nonnull_context(), None);

        // Non-zero context with None or Some(0) finalizer -> None.
        meta.context = 0x1234;
        meta.finalizer = None;
        assert_eq!(meta.finalizer_if_nonnull_context(), None);
        meta.finalizer = Some(0);
        assert_eq!(meta.finalizer_if_nonnull_context(), None);
    }
}
