//! Atomic one-time initialization state machine (`dispatch_once`).

use core::sync::atomic::{AtomicIsize, Ordering};

/// Predicate values for `dispatch_once_t`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(isize)]
pub enum OnceState {
    /// Initialization has not started (`0`).
    NotStarted = 0,
    /// A caller is currently executing the initializer (`1`).
    Running = 1,
    /// Initialization has completed (`-1`).
    Done = -1,
}

impl OnceState {
    /// Raw predicate value when initialization has not started.
    pub const NOT_STARTED: isize = 0;

    /// Raw predicate value while initialization is in progress.
    pub const RUNNING: isize = 1;

    /// Raw predicate value once initialization has completed.
    pub const DONE: isize = -1;
}

/// Outcome of attempting to enter a one-time initialization section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnceAction {
    /// This caller claimed the predicate and must execute the initializer and
    /// then call [`finish`].
    Run,
    /// Another caller is currently running the initializer; this caller should
    /// wait/yield and retry [`begin`].
    Wait,
    /// Initialization has already completed; nothing left to do.
    Done,
}

/// Attempts to begin a `dispatch_once` initialization on `pred`.
///
/// Uses an acquire fast-path load for the completed (`DONE`) state so repeat
/// calls do not issue an atomic RMW.
pub fn begin(pred: &AtomicIsize) -> OnceAction {
    let cur = pred.load(Ordering::Acquire);
    if cur == OnceState::DONE {
        return OnceAction::Done;
    }
    if cur == OnceState::NOT_STARTED {
        match pred.compare_exchange(OnceState::NOT_STARTED, OnceState::RUNNING, Ordering::Acquire, Ordering::Acquire) {
            Ok(_) => return OnceAction::Run,
            Err(observed) => {
                return if observed == OnceState::DONE { OnceAction::Done } else { OnceAction::Wait };
            }
        }
    }
    OnceAction::Wait
}

/// Marks a `dispatch_once` predicate as completed with release ordering so all
/// writes performed inside the initializer are visible to other threads.
#[inline]
pub fn finish(pred: &AtomicIsize) {
    pred.store(OnceState::DONE, Ordering::Release);
}

/// Executes `f` at most once for the given predicate `pred`, spinning with
/// [`core::hint::spin_loop`] while another caller holds [`OnceState::RUNNING`].
pub fn run_once(pred: &AtomicIsize, f: impl FnOnce()) {
    loop {
        match begin(pred) {
            OnceAction::Done => return,
            OnceAction::Run => {
                f();
                finish(pred);
                return;
            }
            OnceAction::Wait => core::hint::spin_loop(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::sync::atomic::AtomicUsize;

    #[test]
    fn state_constants() {
        assert_eq!(OnceState::NOT_STARTED, 0);
        assert_eq!(OnceState::RUNNING, 1);
        assert_eq!(OnceState::DONE, -1);
        assert_eq!(OnceState::NotStarted as isize, 0);
        assert_eq!(OnceState::Running as isize, 1);
        assert_eq!(OnceState::Done as isize, -1);
    }

    #[test]
    fn state_machine_transitions() {
        let pred = AtomicIsize::new(OnceState::NOT_STARTED);

        // First caller claims Run.
        assert_eq!(begin(&pred), OnceAction::Run);
        assert_eq!(pred.load(Ordering::Relaxed), OnceState::RUNNING);

        // Concurrent caller sees Wait while RUNNING.
        assert_eq!(begin(&pred), OnceAction::Wait);

        // After finish, predicate is DONE and callers immediately see Done.
        finish(&pred);
        assert_eq!(pred.load(Ordering::Relaxed), OnceState::DONE);
        assert_eq!(begin(&pred), OnceAction::Done);
        assert_eq!(begin(&pred), OnceAction::Done);
    }

    #[test]
    fn run_once_executes_exactly_once() {
        let pred = AtomicIsize::new(OnceState::NOT_STARTED);
        let calls = AtomicUsize::new(0);

        for _ in 0..10 {
            run_once(&pred, || {
                calls.fetch_add(1, Ordering::Relaxed);
            });
        }

        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(pred.load(Ordering::Acquire), OnceState::DONE);
    }

    #[test]
    fn non_standard_nonzero_predicate_waits() {
        // Any value other than 0 (NOT_STARTED) or -1 (DONE) is treated as
        // in-progress and yields Wait.
        let pred = AtomicIsize::new(0x1234);
        assert_eq!(begin(&pred), OnceAction::Wait);
        finish(&pred);
        assert_eq!(begin(&pred), OnceAction::Done);
    }
}
