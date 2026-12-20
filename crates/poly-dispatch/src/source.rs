//! Dispatch event sources (`dispatch_source_*`): type validation, data
//! coalescing, timer firing, event delivery, and cancellation lifecycle.

use crate::queue::WorkItem;
use crate::time::DISPATCH_TIME_FOREVER;

/// Supported `dispatch_source_type_t` variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceType {
    /// Custom user-triggered source coalescing data by addition.
    DataAdd,
    /// Custom user-triggered source coalescing data by bitwise OR.
    DataOr,
    /// Periodic or one-shot timer source.
    Timer,
    /// File descriptor readability source.
    Read,
    /// File descriptor writability source.
    Write,
    /// POSIX signal delivery source.
    Signal,
    /// Process lifecycle event source.
    Proc,
    /// Mach port receive-right source.
    MachRecv,
    /// System memory pressure source.
    MemoryPressure,
}

/// Validates `(ty, handle, mask)` passed to `dispatch_source_create`.
///
/// - `Signal`: `handle` must be in `1..=31` and `mask == 0`.
/// - `DataAdd | DataOr`: `handle == 0` and `mask == 0`.
/// - `Timer`: `mask == 0` (nonzero `handle` is accepted).
/// - `Read | Write | Proc | MachRecv | MemoryPressure`: always accepted.
pub const fn validate_source(ty: SourceType, handle: usize, mask: usize) -> bool {
    match ty {
        SourceType::Signal => handle >= 1 && handle <= 31 && mask == 0,
        SourceType::DataAdd | SourceType::DataOr => handle == 0 && mask == 0,
        SourceType::Timer => mask == 0,
        SourceType::Read | SourceType::Write | SourceType::Proc | SourceType::MachRecv | SourceType::MemoryPressure => {
            true
        }
    }
}

/// Configuration for a [`SourceType::Timer`] dispatch source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimerConfig {
    /// Next deadline in nanoseconds (monotonic or wall-clock depending on
    /// `walltime`).
    pub next_fire_ns: u64,
    /// Repeat interval in nanoseconds (ignored when `one_shot` is `true`).
    pub interval_ns: u64,
    /// Scheduling leeway hint in nanoseconds.
    pub leeway_ns: u64,
    /// `true` if `next_fire_ns` is measured on the wall clock, `false` for the
    /// monotonic clock.
    pub walltime: bool,
    /// `true` if the timer disarms automatically after firing once.
    pub one_shot: bool,
}

/// State machine for a `dispatch_source_t`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// Event source type.
    pub ty: SourceType,
    /// Underlying handle (fd, signal number, pid, mach port, or 0).
    pub handle: usize,
    /// Event mask.
    pub mask: usize,
    /// Target queue identifier for event and cancel handlers.
    pub target_queue: u64,
    /// Handler invoked on each coalesced event batch.
    pub event_handler: Option<WorkItem>,
    /// One-time handler invoked after cancellation and any in-flight event.
    pub cancel_handler: Option<WorkItem>,
    /// Coalesced data accumulated since the last delivery.
    pub pending_data: usize,
    /// Data snapshot visible to `dispatch_source_get_data` during the current
    /// event handler invocation.
    pub current_data: usize,
    /// Whether `dispatch_source_cancel` has been called.
    pub cancelled: bool,
    /// Whether the cancel handler has already been handed off for delivery.
    pub cancel_delivered: bool,
    /// Whether an event handler invocation is currently in flight.
    pub running_event: bool,
    /// Active timer schedule (for [`SourceType::Timer`] sources).
    pub timer: Option<TimerConfig>,
}

impl Source {
    /// Creates a new dispatch source after validating `(ty, handle, mask)`.
    ///
    /// Returns `None` if [`validate_source`] rejects the parameters.
    pub fn new(ty: SourceType, handle: usize, mask: usize, target_queue: u64) -> Option<Self> {
        if !validate_source(ty, handle, mask) {
            return None;
        }
        Some(Self {
            ty,
            handle,
            mask,
            target_queue,
            event_handler: None,
            cancel_handler: None,
            pending_data: 0,
            current_data: 0,
            cancelled: false,
            cancel_delivered: false,
            running_event: false,
            timer: None,
        })
    }

    /// Sets or clears the source's event handler.
    pub fn set_event_handler(&mut self, handler: Option<WorkItem>) {
        self.event_handler = handler;
    }

    /// Sets or clears the source's cancel handler.
    pub fn set_cancel_handler(&mut self, handler: Option<WorkItem>) {
        self.cancel_handler = handler;
    }

    /// Configures (or reconfigures) the timer schedule.
    pub fn set_timer(&mut self, config: TimerConfig) {
        if !self.cancelled {
            self.timer = Some(config);
        }
    }

    /// Disarms the timer schedule.
    pub fn clear_timer(&mut self) {
        self.timer = None;
    }

    /// Returns the data value for the currently executing event handler
    /// (`dispatch_source_get_data`).
    #[inline]
    pub const fn data(&self) -> usize {
        self.current_data
    }

    /// Returns the source's handle (`dispatch_source_get_handle`).
    #[inline]
    pub const fn handle(&self) -> usize {
        self.handle
    }

    /// Returns the source's mask (`dispatch_source_get_mask`).
    #[inline]
    pub const fn mask(&self) -> usize {
        self.mask
    }

    /// Returns `true` if this source has been cancelled
    /// (`dispatch_source_testcancel`).
    #[inline]
    pub const fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    /// Returns `true` if an event is ready to be taken by [`Source::take_event`].
    #[inline]
    pub const fn has_pending_event(&self) -> bool {
        !self.cancelled && !self.running_event && self.pending_data != 0 && self.event_handler.is_some()
    }

    /// Merges `val` into `pending_data` (`dispatch_source_merge_data`).
    ///
    /// - Ignored (returns `false`) if `val == 0`, `self.cancelled`, or the
    ///   source type is neither [`SourceType::DataAdd`] nor [`SourceType::DataOr`].
    /// - Adds `val` (saturating) for `DataAdd`, bitwise-ORs `val` for `DataOr`.
    /// - Returns `true` if `pending_data` transitioned from `0` to nonzero.
    pub fn merge_data(&mut self, val: usize) -> bool {
        if val == 0 || self.cancelled {
            return false;
        }
        let was_zero = self.pending_data == 0;
        match self.ty {
            SourceType::DataAdd => {
                self.pending_data = self.pending_data.saturating_add(val);
            }
            SourceType::DataOr => {
                self.pending_data |= val;
            }
            _ => return false,
        }
        was_zero && self.pending_data != 0
    }

    /// Takes the next coalesced event batch for execution on `target_queue`.
    ///
    /// Succeeds only if `!cancelled && !running_event && pending_data != 0` and
    /// an `event_handler` is installed. Atomically moves `pending_data` into
    /// `current_data`, resets `pending_data = 0`, and sets `running_event = true`.
    pub fn take_event(&mut self) -> Option<(WorkItem, usize)> {
        if self.cancelled || self.running_event || self.pending_data == 0 {
            return None;
        }
        let handler = self.event_handler?;
        let data = core::mem::replace(&mut self.pending_data, 0);
        self.current_data = data;
        self.running_event = true;
        Some((handler, data))
    }

    /// Completes an in-flight event handler invocation.
    ///
    /// Clears `running_event` and `current_data`. If the source was cancelled
    /// while the event was running and cancellation has not yet been delivered,
    /// marks `cancel_delivered = true` and returns `cancel_handler.take()`.
    pub fn finish_event(&mut self) -> Option<WorkItem> {
        self.running_event = false;
        self.current_data = 0;
        if self.cancelled && !self.cancel_delivered {
            self.cancel_delivered = true;
            return self.cancel_handler.take();
        }
        None
    }

    /// Marks the source cancelled without delivering the cancel handler yet.
    ///
    /// Useful when the source is currently suspended and the caller wants to
    /// defer cancel-handler delivery until resume via [`Source::take_pending_cancel`].
    pub fn mark_cancelled(&mut self) {
        self.cancelled = true;
        self.pending_data = 0;
        self.timer = None;
    }

    /// Takes the deferred cancel handler if the source is cancelled, not
    /// currently running an event, and has not yet delivered its cancel handler.
    pub fn take_pending_cancel(&mut self) -> Option<WorkItem> {
        if self.cancelled && !self.running_event && !self.cancel_delivered {
            self.cancel_delivered = true;
            return self.cancel_handler.take();
        }
        None
    }

    /// Cancels the source (`dispatch_source_cancel`).
    ///
    /// Idempotent. Marks `cancelled = true`, clears `pending_data`, and disarms
    /// any timer. If no event handler is currently running and cancellation has
    /// not already been delivered, marks `cancel_delivered = true` and returns
    /// `cancel_handler.take()`. Callers should verify the source is not
    /// suspended before dispatching the returned handler (or use
    /// [`Source::mark_cancelled`] + [`Source::take_pending_cancel`] when
    /// suspended).
    pub fn cancel(&mut self) -> Option<WorkItem> {
        self.mark_cancelled();
        self.take_pending_cancel()
    }

    /// Advances a timer source against the current monotonic and wall clocks.
    ///
    /// Computes how many timer fires are due (`>= 1`), adds that count into
    /// `pending_data`, and either advances `next_fire_ns` (repeating timers) or
    /// disarms `timer` (one-shot timers). Returns `true` if at least one fire
    /// occurred.
    pub fn poll_timer(&mut self, now_mono_ns: u64, now_wall_ns: u64) -> bool {
        if self.cancelled {
            return false;
        }
        let Some(timer) = self.timer.as_mut() else {
            return false;
        };
        let now = if timer.walltime { now_wall_ns } else { now_mono_ns };
        if now < timer.next_fire_ns {
            return false;
        }

        if timer.one_shot || timer.interval_ns == 0 || timer.interval_ns == DISPATCH_TIME_FOREVER {
            self.pending_data = self.pending_data.saturating_add(1);
            self.timer = None;
            return true;
        }

        let elapsed = now - timer.next_fire_ns;
        let fires_u64 = (elapsed / timer.interval_ns).saturating_add(1);
        let fires = usize::try_from(fires_u64).unwrap_or(usize::MAX);
        self.pending_data = self.pending_data.saturating_add(fires);

        let next_fire =
            fires_u64.checked_mul(timer.interval_ns).and_then(|advance| timer.next_fire_ns.checked_add(advance));
        match next_fire {
            Some(next) => timer.next_fire_ns = next,
            None => self.timer = None,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handler(id: usize) -> WorkItem {
        WorkItem { func: 0x3000 + id, context: 0x4000 + id, is_block: false, barrier: false, group_id: 0 }
    }

    #[test]
    fn validate_source_rules() {
        // Signal: handle 1..=31, mask == 0.
        assert!(!validate_source(SourceType::Signal, 0, 0));
        assert!(validate_source(SourceType::Signal, 1, 0));
        assert!(validate_source(SourceType::Signal, 15, 0));
        assert!(validate_source(SourceType::Signal, 31, 0));
        assert!(!validate_source(SourceType::Signal, 32, 0));
        assert!(!validate_source(SourceType::Signal, 15, 1));

        // DataAdd / DataOr: handle == 0, mask == 0.
        for ty in [SourceType::DataAdd, SourceType::DataOr] {
            assert!(validate_source(ty, 0, 0));
            assert!(!validate_source(ty, 1, 0));
            assert!(!validate_source(ty, 0, 1));
        }

        // Timer: mask == 0, accepts nonzero handle.
        assert!(validate_source(SourceType::Timer, 0, 0));
        assert!(validate_source(SourceType::Timer, 42, 0));
        assert!(!validate_source(SourceType::Timer, 0, 1));
        assert!(!validate_source(SourceType::Timer, 42, 1));

        // Other types accept any handle/mask.
        for ty in
            [SourceType::Read, SourceType::Write, SourceType::Proc, SourceType::MachRecv, SourceType::MemoryPressure]
        {
            assert!(validate_source(ty, 0, 0));
            assert!(validate_source(ty, 123, 0xFF));
        }

        assert!(Source::new(SourceType::Signal, 0, 0, 1).is_none());
        assert!(Source::new(SourceType::Timer, 7, 0, 1).is_some());
    }

    #[test]
    fn data_add_and_data_or_coalescing() {
        let mut add = Source::new(SourceType::DataAdd, 0, 0, 1).unwrap();
        let ev = handler(1);
        add.set_event_handler(Some(ev));

        // Zero value ignored.
        assert!(!add.merge_data(0));
        assert_eq!(add.pending_data, 0);

        // First nonzero transitions 0 -> nonzero (true); subsequent coalesces (false).
        assert!(add.merge_data(3));
        assert!(!add.merge_data(4));
        assert_eq!(add.pending_data, 7);

        let (h, data) = add.take_event().unwrap();
        assert_eq!(h, ev);
        assert_eq!(data, 7);
        assert_eq!(add.data(), 7);
        assert_eq!(add.pending_data, 0);
        assert!(add.running_event);

        // Data merged while event is running accumulates for next delivery.
        assert!(add.merge_data(10));
        assert_eq!(add.take_event(), None);

        assert_eq!(add.finish_event(), None);
        assert_eq!(add.data(), 0);
        assert!(!add.running_event);

        let (_, data2) = add.take_event().unwrap();
        assert_eq!(data2, 10);
        add.finish_event();

        // DataOr coalesces by bitwise OR.
        let mut or_src = Source::new(SourceType::DataOr, 0, 0, 1).unwrap();
        or_src.set_event_handler(Some(ev));
        assert!(or_src.merge_data(0b0101));
        assert!(!or_src.merge_data(0b0011));
        assert_eq!(or_src.take_event(), Some((ev, 0b0111)));
    }

    #[test]
    fn cancellation_idle_vs_in_flight_and_idempotency() {
        let ev = handler(1);
        let cancel_h = handler(2);

        // Cancel while idle immediately returns cancel_handler once.
        let mut s1 = Source::new(SourceType::DataAdd, 0, 0, 1).unwrap();
        s1.set_event_handler(Some(ev));
        s1.set_cancel_handler(Some(cancel_h));
        s1.merge_data(5);
        assert_eq!(s1.cancel(), Some(cancel_h));
        assert!(s1.is_cancelled());
        assert_eq!(s1.pending_data, 0);
        // Idempotent second cancel returns None.
        assert_eq!(s1.cancel(), None);
        // Merge and take_event ignored after cancel.
        assert!(!s1.merge_data(9));
        assert_eq!(s1.take_event(), None);

        // Cancel while event is in flight defers cancel_handler until finish_event.
        let mut s2 = Source::new(SourceType::DataAdd, 0, 0, 1).unwrap();
        s2.set_event_handler(Some(ev));
        s2.set_cancel_handler(Some(cancel_h));
        s2.merge_data(1);
        assert_eq!(s2.take_event(), Some((ev, 1)));

        assert_eq!(s2.cancel(), None);
        assert!(s2.is_cancelled());
        assert!(!s2.cancel_delivered);
        // Repeated cancel during event still returns None.
        assert_eq!(s2.cancel(), None);

        // Finishing the in-flight event delivers the cancel handler once.
        assert_eq!(s2.finish_event(), Some(cancel_h));
        assert!(s2.cancel_delivered);
        assert_eq!(s2.finish_event(), None);
        assert_eq!(s2.cancel(), None);
    }

    #[test]
    fn deferred_cancel_for_suspended_source() {
        let cancel_h = handler(9);
        let mut s = Source::new(SourceType::DataAdd, 0, 0, 1).unwrap();
        s.set_cancel_handler(Some(cancel_h));
        s.mark_cancelled();
        assert!(s.is_cancelled());
        assert!(!s.cancel_delivered);

        // Upon resume, caller takes the pending cancel handler.
        assert_eq!(s.take_pending_cancel(), Some(cancel_h));
        assert_eq!(s.take_pending_cancel(), None);
    }

    #[test]
    fn repeating_and_one_shot_timers() {
        let ev = handler(1);

        // Repeating monotonic timer.
        let mut t = Source::new(SourceType::Timer, 0, 0, 1).unwrap();
        t.set_event_handler(Some(ev));
        t.set_timer(TimerConfig {
            next_fire_ns: 1_000,
            interval_ns: 100,
            leeway_ns: 10,
            walltime: false,
            one_shot: false,
        });

        assert!(!t.poll_timer(999, 50_000));
        assert_eq!(t.pending_data, 0);

        // Exact fire at 1_000 -> 1 fire, next at 1_100.
        assert!(t.poll_timer(1_000, 0));
        assert_eq!(t.pending_data, 1);
        assert_eq!(t.timer.unwrap().next_fire_ns, 1_100);

        // Not due at 1_050.
        assert!(!t.poll_timer(1_050, 0));

        // Missed 3 fires at 1_350 (1_100, 1_200, 1_300) -> adds 3, next at 1_400.
        assert!(t.poll_timer(1_350, 0));
        assert_eq!(t.pending_data, 4);
        assert_eq!(t.timer.unwrap().next_fire_ns, 1_400);

        assert_eq!(t.take_event(), Some((ev, 4)));
        t.finish_event();

        // Walltime one-shot timer.
        let mut w = Source::new(SourceType::Timer, 0, 0, 1).unwrap();
        w.set_event_handler(Some(ev));
        w.set_timer(TimerConfig {
            next_fire_ns: 5_000,
            interval_ns: 100,
            leeway_ns: 0,
            walltime: true,
            one_shot: true,
        });

        // Uses wall clock, ignores monotonic clock.
        assert!(!w.poll_timer(99_999, 4_999));
        assert!(w.poll_timer(0, 6_000));
        assert_eq!(w.pending_data, 1);
        assert!(w.timer.is_none());
        // Disarmed after firing once.
        assert!(!w.poll_timer(0, 7_000));
    }

    #[test]
    fn take_event_requires_installed_handler() {
        let mut s = Source::new(SourceType::DataAdd, 0, 0, 1).unwrap();
        assert!(s.merge_data(5));
        assert!(!s.has_pending_event());
        assert_eq!(s.take_event(), None);
        // Pending data preserved until handler is installed.
        assert_eq!(s.pending_data, 5);

        let ev = handler(1);
        s.set_event_handler(Some(ev));
        assert!(s.has_pending_event());
        assert_eq!(s.take_event(), Some((ev, 5)));
    }

    #[test]
    fn read_mach_recv_and_signal_source_lifecycles() {
        let ev = handler(11);
        let cancel_h = handler(12);

        let cases = [(SourceType::Read, 5, 0), (SourceType::MachRecv, 0x103, 0), (SourceType::Signal, 15, 0)];
        for (ty, handle, mask) in cases {
            let mut src = Source::new(ty, handle, mask, 2).unwrap();
            assert_eq!(src.handle(), handle);
            assert_eq!(src.mask(), mask);
            assert!(!src.is_cancelled());

            src.set_event_handler(Some(ev));
            src.set_cancel_handler(Some(cancel_h));

            // merge_data ignores non-DataAdd/DataOr sources.
            assert!(!src.merge_data(1));
            assert_eq!(src.pending_data, 0);

            // External readiness delivery sets pending_data.
            src.pending_data = 64;
            assert!(src.has_pending_event());
            assert_eq!(src.take_event(), Some((ev, 64)));
            assert_eq!(src.data(), 64);
            assert_eq!(src.finish_event(), None);
            assert_eq!(src.data(), 0);

            // Cancel fires cancel_handler once.
            assert_eq!(src.cancel(), Some(cancel_h));
            assert!(src.is_cancelled());
            assert_eq!(src.cancel(), None);
        }
    }

    #[test]
    fn poll_timer_overflow_disarms_instead_of_saturating() {
        let mut s = Source::new(SourceType::Timer, 0, 0, 1).unwrap();
        s.set_timer(TimerConfig {
            next_fire_ns: 0,
            interval_ns: (u64::MAX / 2) + 1,
            leeway_ns: 0,
            walltime: false,
            one_shot: false,
        });
        assert!(s.poll_timer(u64::MAX, 0));
        assert_eq!(s.pending_data, 2);
        // Overflowing next_fire_ns must disarm the timer so a follow-up poll does not fire again.
        assert!(!s.poll_timer(u64::MAX, 0));
        assert_eq!(s.pending_data, 2);
    }
}
