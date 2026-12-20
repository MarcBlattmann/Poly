//! Clean-room host-testable logic for Poly's `Network.framework`.
//!
//! Reports a satisfied online wired Ethernet path by default so Chrome's
//! network service initializes cleanly as online. Constants follow Apple's
//! public `Network` framework documentation (`path.h`, `interface.h`,
//! `error.h`, `browse_result.h`, `browser.h`, `parameters.h`).

#![no_std]

extern crate alloc;

use alloc::ffi::CString;
use alloc::string::String;

/// `nw_path_status_t` (`Network/path.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum NwPathStatus {
    Invalid = 0,
    Satisfied = 1,
    Unsatisfied = 2,
    Satisfiable = 3,
}

/// `nw_interface_type_t` (`Network/interface.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum NwInterfaceType {
    Other = 0,
    Wifi = 1,
    Cellular = 2,
    Wired = 3,
    Loopback = 4,
}

impl NwInterfaceType {
    pub const fn from_raw(raw: u32) -> Self {
        match raw {
            1 => Self::Wifi,
            2 => Self::Cellular,
            3 => Self::Wired,
            4 => Self::Loopback,
            _ => Self::Other,
        }
    }
}

/// `nw_browse_result_change_t` bit flags (`Network/browse_result.h`).
pub const NW_BROWSE_RESULT_CHANGE_INVALID: u64 = 0x00;
pub const NW_BROWSE_RESULT_CHANGE_IDENTICAL: u64 = 0x01;
pub const NW_BROWSE_RESULT_CHANGE_RESULT_ADDED: u64 = 0x02;
pub const NW_BROWSE_RESULT_CHANGE_RESULT_REMOVED: u64 = 0x04;
pub const NW_BROWSE_RESULT_CHANGE_INTERFACE_ADDED: u64 = 0x08;
pub const NW_BROWSE_RESULT_CHANGE_INTERFACE_REMOVED: u64 = 0x10;
pub const NW_BROWSE_RESULT_CHANGE_TXT_RECORD_CHANGED: u64 = 0x20;

/// Snapshot of a network path (`nw_path_t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NwPathState {
    pub status: NwPathStatus,
    pub primary_interface: NwInterfaceType,
    pub expensive: bool,
    pub constrained: bool,
}

impl Default for NwPathState {
    fn default() -> Self {
        Self::online_wired()
    }
}

impl NwPathState {
    /// Default satisfied online path backed by a wired Ethernet interface.
    pub const fn online_wired() -> Self {
        Self {
            status: NwPathStatus::Satisfied,
            primary_interface: NwInterfaceType::Wired,
            expensive: false,
            constrained: false,
        }
    }

    pub const fn unsatisfied(iface: NwInterfaceType) -> Self {
        Self { status: NwPathStatus::Unsatisfied, primary_interface: iface, expensive: false, constrained: false }
    }

    pub const fn uses_interface_type(self, iface: NwInterfaceType) -> bool {
        self.status as u32 == NwPathStatus::Satisfied as u32 && self.primary_interface as u32 == iface as u32
    }
}

/// Lifecycle state for `nw_path_monitor_t`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NwMonitorState {
    pub required_interface: Option<NwInterfaceType>,
    pub started: bool,
    pub cancelled: bool,
}

impl NwMonitorState {
    pub const fn new(required_interface: Option<NwInterfaceType>) -> Self {
        Self { required_interface, started: false, cancelled: false }
    }

    /// Transitions the monitor into `started` state if not already cancelled.
    /// Returns the initial path snapshot to deliver to the update handler.
    pub fn start(&mut self) -> Option<NwPathState> {
        if self.cancelled || self.started {
            return None;
        }
        self.started = true;
        let path = match self.required_interface {
            None | Some(NwInterfaceType::Wired) => NwPathState::online_wired(),
            Some(other) => NwPathState::unsatisfied(other),
        };
        Some(path)
    }

    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.started = false;
    }
}

/// Bonjour browse descriptor (`nw_browse_descriptor_t`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NwBrowseDescriptor {
    pub service_type: String,
    pub domain: Option<String>,
}

/// Bonjour endpoint (`nw_endpoint_t`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NwEndpoint {
    pub service_name: CString,
    pub service_type: CString,
}

/// Security / transport options for `nw_parameters_t`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NwParametersState {
    pub tls_enabled: bool,
    pub tcp_enabled: bool,
}

/// Compute `nw_browse_result_get_changes(old, new)`.
pub const fn browse_result_changes(old_present: bool, new_present: bool, same_id: bool) -> u64 {
    match (old_present, new_present) {
        (false, false) => NW_BROWSE_RESULT_CHANGE_INVALID,
        (false, true) => NW_BROWSE_RESULT_CHANGE_RESULT_ADDED,
        (true, false) => NW_BROWSE_RESULT_CHANGE_RESULT_REMOVED,
        (true, true) => {
            if same_id {
                NW_BROWSE_RESULT_CHANGE_IDENTICAL
            } else {
                NW_BROWSE_RESULT_CHANGE_RESULT_ADDED | NW_BROWSE_RESULT_CHANGE_RESULT_REMOVED
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_path_is_satisfied_wired_not_expensive_or_constrained() {
        let p = NwPathState::default();
        assert_eq!(p.status as u32, 1);
        assert_eq!(p.primary_interface, NwInterfaceType::Wired);
        assert!(p.uses_interface_type(NwInterfaceType::Wired));
        assert!(!p.uses_interface_type(NwInterfaceType::Wifi));
        assert!(!p.expensive);
        assert!(!p.constrained);
    }

    #[test]
    fn path_monitor_lifecycle_delivers_initial_path_once() {
        let mut m = NwMonitorState::new(None);
        let first = m.start().expect("first start emits path");
        assert_eq!(first.status, NwPathStatus::Satisfied);
        assert!(m.start().is_none(), "second start is a no-op");
        m.cancel();
        assert!(m.cancelled);
        assert!(m.start().is_none(), "cancelled monitor does not restart");
    }

    #[test]
    fn path_monitor_with_cellular_filter_reports_unsatisfied() {
        let mut m = NwMonitorState::new(Some(NwInterfaceType::Cellular));
        let path = m.start().unwrap();
        assert_eq!(path.status, NwPathStatus::Unsatisfied);
        assert!(!path.uses_interface_type(NwInterfaceType::Cellular));
    }

    #[test]
    fn browse_result_changes_flags_match_apple_docs() {
        assert_eq!(browse_result_changes(false, false, false), NW_BROWSE_RESULT_CHANGE_INVALID);
        assert_eq!(browse_result_changes(false, true, false), NW_BROWSE_RESULT_CHANGE_RESULT_ADDED);
        assert_eq!(browse_result_changes(true, false, false), NW_BROWSE_RESULT_CHANGE_RESULT_REMOVED);
        assert_eq!(browse_result_changes(true, true, true), NW_BROWSE_RESULT_CHANGE_IDENTICAL);
        assert_eq!(
            browse_result_changes(true, true, false),
            NW_BROWSE_RESULT_CHANGE_RESULT_ADDED | NW_BROWSE_RESULT_CHANGE_RESULT_REMOVED
        );
    }
}
