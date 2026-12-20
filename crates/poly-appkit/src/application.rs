//! `NSApplication` lifecycle, activation policy, event queue, and delegate
//! ordering (spec sheets `objc:NSApplication+@sharedApplication`,
//! `objc:NSApplication.setActivationPolicy:`,
//! `objc:NSApplication.finishLaunching`, `objc:NSApplication.run`,
//! `objc:NSApplication.stop:`,
//! `objc:NSApplication.nextEventMatchingMask:untilDate:inMode:dequeue:`,
//! `objc:NSApplicationDelegate.applicationDidFinishLaunching:`).

use crate::appearance::AppearanceId;
use crate::event::{Event, Menu};
use crate::window::{Window, WindowId};
use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// `NSApplicationActivationPolicy` (`<AppKit/NSRunningApplication.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum ActivationPolicy {
    Regular = 0,
    Accessory = 1,
    Prohibited = 2,
}

impl ActivationPolicy {
    pub const fn from_raw(raw: i64) -> Option<Self> {
        match raw {
            0 => Some(Self::Regular),
            1 => Some(Self::Accessory),
            2 => Some(Self::Prohibited),
            _ => None,
        }
    }
}

/// Notifications and delegate callbacks recorded during lifecycle transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEvent {
    WillFinishLaunchingDelegate,
    WillFinishLaunchingNotification,
    DidFinishLaunchingDelegate,
    DidFinishLaunchingNotification,
    ShouldTerminateAfterLastWindowClosed,
}

#[derive(Debug)]
pub struct Application {
    pub activation_policy: ActivationPolicy,
    pub is_running: bool,
    pub is_active: bool,
    pub is_hidden: bool,
    stop_requested: bool,
    did_finish_launching_pending: bool,
    did_finish_launching_sent: bool,
    will_finish_launching_sent_in_run: bool,
    pub has_delegate: bool,
    pub appearance_override: Option<AppearanceId>,
    pub main_menu: Option<Menu>,
    pub key_window: Option<WindowId>,
    pub main_window: Option<WindowId>,
    pub current_event: Option<Event>,
    windows: Vec<WindowId>,
    event_queue: VecDeque<Event>,
    pub lifecycle_log: Vec<AppEvent>,
}

impl Default for Application {
    fn default() -> Self {
        Self::new()
    }
}

impl Application {
    /// New unbundled application defaults (`objc:NSApplication+@sharedApplication`).
    pub fn new() -> Self {
        Self {
            activation_policy: ActivationPolicy::Prohibited,
            is_running: false,
            is_active: false,
            is_hidden: false,
            stop_requested: false,
            did_finish_launching_pending: false,
            did_finish_launching_sent: false,
            will_finish_launching_sent_in_run: false,
            has_delegate: false,
            appearance_override: None,
            main_menu: None,
            key_window: None,
            main_window: None,
            current_event: None,
            windows: Vec::new(),
            event_queue: VecDeque::new(),
            lifecycle_log: Vec::new(),
        }
    }

    /// `-[NSApplication setActivationPolicy:]`.
    /// Returns `true` only when the value is valid AND changed.
    pub fn set_activation_policy(&mut self, raw: i64) -> bool {
        let Some(policy) = ActivationPolicy::from_raw(raw) else {
            return false;
        };
        if policy == self.activation_policy {
            return false;
        }
        self.activation_policy = policy;
        true
    }

    /// Registers a created window in creation order.
    pub fn register_window(&mut self, id: WindowId) {
        if !self.windows.contains(&id) {
            self.windows.push(id);
        }
    }

    /// `-[NSApplication windows]` — returns a copy snapshot in creation order.
    pub fn windows(&self) -> Vec<WindowId> {
        self.windows.clone()
    }

    /// `-[NSApplication orderedWindows]`.
    pub fn ordered_windows(&self) -> Vec<WindowId> {
        self.windows.clone()
    }

    /// `-[NSApplication postEvent:atStart:]`.
    pub fn post_event(&mut self, event: Event, at_start: bool) {
        if at_start {
            self.event_queue.push_front(event);
        } else {
            self.event_queue.push_back(event);
        }
    }

    /// `-[NSApplication finishLaunching]`.
    ///
    /// Fires `applicationWillFinishLaunching:` and its notification immediately
    /// (every time called), and queues `applicationDidFinishLaunching:` to be
    /// delivered once from the event loop.
    pub fn finish_launching(&mut self) {
        if self.has_delegate {
            self.lifecycle_log.push(AppEvent::WillFinishLaunchingDelegate);
        }
        self.lifecycle_log.push(AppEvent::WillFinishLaunchingNotification);
        self.will_finish_launching_sent_in_run = true;
        if !self.did_finish_launching_sent {
            self.did_finish_launching_pending = true;
        }
    }

    fn deliver_pending_did_finish_launching(&mut self) {
        if self.did_finish_launching_pending && !self.did_finish_launching_sent {
            self.did_finish_launching_pending = false;
            self.did_finish_launching_sent = true;
            if self.has_delegate {
                self.lifecycle_log.push(AppEvent::DidFinishLaunchingDelegate);
            }
            self.lifecycle_log.push(AppEvent::DidFinishLaunchingNotification);
        }
    }

    /// `-[NSApplication nextEventMatchingMask:untilDate:inMode:dequeue:]`.
    /// Returns a cloned event matching `mask` (leaves queued when `dequeue == false`).
    pub fn next_event_matching_mask(&mut self, mask: u64, dequeue: bool) -> Option<Event> {
        self.deliver_pending_did_finish_launching();
        if mask == 0 {
            return None;
        }
        let idx = self.event_queue.iter().position(|e| e.matches_mask(mask))?;
        let ev = if dequeue { self.event_queue.remove(idx)? } else { self.event_queue[idx].clone() };
        self.current_event = Some(ev.clone());
        Some(ev)
    }

    /// Begins `-[NSApplication run]`. Calling `run` a second time does not
    /// repeat launch callbacks.
    pub fn begin_run(&mut self) {
        self.is_running = true;
        self.stop_requested = false;
        if !self.will_finish_launching_sent_in_run {
            self.finish_launching();
        }
        self.deliver_pending_did_finish_launching();
    }

    /// `-[NSApplication stop:]`.
    /// Sets `is_running` to `false` immediately; the active loop exits only
    /// when the next event is processed (`poll_run_step`).
    pub fn stop(&mut self) {
        if !self.is_running {
            return;
        }
        self.is_running = false;
        self.stop_requested = true;
    }

    /// Advances one turn of the `run` loop. Returns `true` if `run` should exit
    /// (only after `stop:` AND an event has been handled).
    pub fn poll_run_step(&mut self) -> bool {
        if let Some(_ev) = self.next_event_matching_mask(crate::event::EVENT_MASK_ANY, true)
            && self.stop_requested
        {
            self.stop_requested = false;
            self.is_running = false;
            return true;
        }
        false
    }

    /// Handles last-window-closed delegate query when a window closes inside `run`.
    /// Returns `true` if the application should terminate.
    pub fn notify_window_closed(&mut self, all_windows: &[Window], delegate_should_terminate: bool) -> bool {
        let any_visible = all_windows.iter().any(|w| w.visible);
        if !any_visible && self.is_running && self.has_delegate {
            self.lifecycle_log.push(AppEvent::ShouldTerminateAfterLastWindowClosed);
            if delegate_should_terminate {
                self.stop();
                return true;
            }
        }
        false
    }

    pub fn stop_requested(&self) -> bool {
        self.stop_requested
    }
}
