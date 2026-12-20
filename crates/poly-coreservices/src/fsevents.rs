//! In-memory `FSEvents` stream state machine and monotonic event ID source.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

/// `FSEventStreamEventId`.
pub type EventId = u64;

/// `kFSEventStreamEventIdSinceNow`.
pub const EVENT_ID_SINCE_NOW: EventId = u64::MAX;

static NEXT_EVENT_ID: AtomicU64 = AtomicU64::new(1);

/// Returns the current global monotonic event ID (`FSEventsGetCurrentEventId`).
#[must_use]
pub fn current_event_id() -> EventId {
    NEXT_EVENT_ID.load(Ordering::Relaxed)
}

/// Advances and returns the next global monotonic event ID.
pub fn next_event_id() -> EventId {
    NEXT_EVENT_ID.fetch_add(1, Ordering::Relaxed) + 1
}

/// Lifecycle state of an [`FSEventStream`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamState {
    Created,
    Scheduled,
    Started,
    Stopped,
    Invalidated,
}

/// Model of an `FSEventStream`.
#[derive(Clone, Debug)]
pub struct FSEventStream {
    paths: Vec<String>,
    since_when: EventId,
    latest_event_id: EventId,
    latency: f64,
    flags: u32,
    state: StreamState,
    has_dispatch_queue: bool,
    callback: usize,
    callback_info: usize,
}

impl FSEventStream {
    /// Creates a new stream watching `paths` (`FSEventStreamCreate`).
    #[must_use]
    pub fn new(
        paths: Vec<String>,
        since_when: EventId,
        latency: f64,
        flags: u32,
        callback: usize,
        callback_info: usize,
    ) -> Self {
        let latest = if since_when == EVENT_ID_SINCE_NOW { current_event_id() } else { since_when };
        Self {
            paths,
            since_when,
            latest_event_id: latest,
            latency,
            flags,
            state: StreamState::Created,
            has_dispatch_queue: false,
            callback,
            callback_info,
        }
    }

    /// Attaches or detaches a dispatch queue (`FSEventStreamSetDispatchQueue`).
    pub fn set_dispatch_queue(&mut self, attached: bool) {
        if self.state == StreamState::Invalidated {
            return;
        }
        self.has_dispatch_queue = attached;
        if attached && self.state == StreamState::Created {
            self.state = StreamState::Scheduled;
        }
    }

    /// Starts event delivery (`FSEventStreamStart`).
    ///
    /// Returns `false` if the stream has been invalidated.
    pub fn start(&mut self) -> bool {
        if self.state == StreamState::Invalidated {
            return false;
        }
        self.state = StreamState::Started;
        true
    }

    /// Stops event delivery (`FSEventStreamStop`).
    pub fn stop(&mut self) {
        if self.state == StreamState::Started {
            self.state = StreamState::Stopped;
        }
    }

    /// Permanently invalidates the stream (`FSEventStreamInvalidate`).
    pub fn invalidate(&mut self) {
        self.has_dispatch_queue = false;
        self.state = StreamState::Invalidated;
    }

    /// Records a newer event ID observed by the stream.
    pub fn record_event(&mut self, event_id: EventId) {
        if event_id > self.latest_event_id {
            self.latest_event_id = event_id;
        }
    }

    #[must_use]
    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    #[must_use]
    pub const fn since_when(&self) -> EventId {
        self.since_when
    }

    #[must_use]
    pub const fn latest_event_id(&self) -> EventId {
        self.latest_event_id
    }

    #[must_use]
    pub const fn latency(&self) -> f64 {
        self.latency
    }

    #[must_use]
    pub const fn flags(&self) -> u32 {
        self.flags
    }

    #[must_use]
    pub const fn state(&self) -> StreamState {
        self.state
    }

    #[must_use]
    pub const fn has_dispatch_queue(&self) -> bool {
        self.has_dispatch_queue
    }

    #[must_use]
    pub const fn is_started(&self) -> bool {
        matches!(self.state, StreamState::Started)
    }

    #[must_use]
    pub const fn callback(&self) -> usize {
        self.callback
    }

    #[must_use]
    pub const fn callback_info(&self) -> usize {
        self.callback_info
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn current_event_id_is_monotonic() {
        let a = current_event_id();
        let b = next_event_id();
        let c = current_event_id();
        assert!(b > a);
        assert_eq!(c, b);
    }

    #[test]
    fn stream_state_machine() {
        let mut s = FSEventStream::new(vec![String::from("/tmp")], 10, 0.5, 0x10, 0xDEAD, 0xBEEF);
        assert_eq!(s.state(), StreamState::Created);
        assert_eq!(s.latest_event_id(), 10);
        assert_eq!(s.paths(), &[String::from("/tmp")]);
        assert!((s.latency() - 0.5).abs() < f64::EPSILON);
        assert_eq!(s.flags(), 0x10);

        s.set_dispatch_queue(true);
        assert_eq!(s.state(), StreamState::Scheduled);
        assert!(s.has_dispatch_queue());

        assert!(s.start());
        assert!(s.is_started());

        s.record_event(25);
        s.record_event(12);
        assert_eq!(s.latest_event_id(), 25);

        s.stop();
        assert_eq!(s.state(), StreamState::Stopped);
        assert!(!s.is_started());

        s.invalidate();
        assert_eq!(s.state(), StreamState::Invalidated);
        assert!(!s.has_dispatch_queue());
        assert!(!s.start());
    }

    #[test]
    fn since_now_initializes_from_current_id() {
        let now = current_event_id();
        let s = FSEventStream::new(Vec::new(), EVENT_ID_SINCE_NOW, 0.1, 0, 0, 0);
        assert!(s.latest_event_id() >= now);
    }

    #[test]
    fn stream_restart_and_invalidation_idempotency() {
        let mut s = FSEventStream::new(vec![String::from("/Users/test/Library")], 1, 0.25, 0, 0x100, 0x200);
        assert_eq!(s.callback(), 0x100);
        assert_eq!(s.callback_info(), 0x200);

        // Stop before start leaves state Created.
        s.stop();
        assert_eq!(s.state(), StreamState::Created);

        // Start, stop, restart cycle.
        assert!(s.start());
        assert!(s.start());
        assert!(s.is_started());
        s.stop();
        assert_eq!(s.state(), StreamState::Stopped);
        s.stop();
        assert_eq!(s.state(), StreamState::Stopped);
        assert!(s.start());
        assert!(s.is_started());

        // Detach dispatch queue keeps started state intact.
        s.set_dispatch_queue(true);
        assert!(s.has_dispatch_queue());
        s.set_dispatch_queue(false);
        assert!(!s.has_dispatch_queue());

        // Invalidation is permanent and idempotent.
        s.invalidate();
        assert_eq!(s.state(), StreamState::Invalidated);
        s.invalidate();
        s.set_dispatch_queue(true);
        assert!(!s.has_dispatch_queue());
        assert!(!s.start());
    }
}
