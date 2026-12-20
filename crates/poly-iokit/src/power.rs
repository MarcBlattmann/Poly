//! Power management assertions, CPU power status, and power source models.

use alloc::collections::BTreeMap;
use alloc::string::String;

use crate::error::{IOReturn, kIOReturnNotFound, kIOReturnSuccess};

/// Active power assertions for the process.
#[derive(Debug)]
pub struct PowerState {
    next_id: u32,
    assertions: BTreeMap<u32, (String, String)>,
}

impl PowerState {
    /// Creates an empty power assertion tracker.
    pub fn new() -> Self {
        Self { next_id: 1, assertions: BTreeMap::new() }
    }

    /// Creates a power assertion and returns its ID.
    pub fn create_assertion(&mut self, assertion_type: &str, name: &str) -> (IOReturn, u32) {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.assertions.insert(id, (String::from(assertion_type), String::from(name)));
        (kIOReturnSuccess, id)
    }

    /// Releases a previously created power assertion.
    pub fn release_assertion(&mut self, id: u32) -> IOReturn {
        if self.assertions.remove(&id).is_some() { kIOReturnSuccess } else { kIOReturnNotFound }
    }

    /// Returns `(assertion_type, name)` for an active assertion, if present.
    pub fn assertion_info(&self, id: u32) -> Option<(&str, &str)> {
        self.assertions.get(&id).map(|(ty, name)| (ty.as_str(), name.as_str()))
    }

    /// Number of active assertions.
    pub fn active_count(&self) -> usize {
        self.assertions.len()
    }
}

impl Default for PowerState {
    fn default() -> Self {
        Self::new()
    }
}

/// Snapshot of CPU power status reported by `IOPMCopyCPUPowerStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuPowerStatus {
    pub processor_speed_limit: i32,
    pub processor_available_count: i32,
    pub scheduler_limit: i32,
    pub thermal_warning_level: i32,
}

impl CpuPowerStatus {
    /// Healthy full-speed status for the virtual machine.
    pub const fn nominal() -> Self {
        Self {
            processor_speed_limit: 100,
            processor_available_count: 4,
            scheduler_limit: 100,
            thermal_warning_level: 0,
        }
    }
}

/// Snapshot of a single power source (AC-powered virtual machine at 100%).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerSourceDesc {
    pub name: &'static str,
    pub source_type: &'static str,
    pub state: &'static str,
    pub is_present: bool,
    pub is_charging: bool,
    pub is_charged: bool,
    pub current_capacity: i32,
    pub max_capacity: i32,
    pub time_to_empty: i32,
    pub time_to_full: i32,
}

impl PowerSourceDesc {
    /// Default AC-powered VM power source description.
    pub const fn default_ac() -> Self {
        Self {
            name: "AC Power",
            source_type: "InternalBattery",
            state: "AC Power",
            is_present: true,
            is_charging: false,
            is_charged: true,
            current_capacity: 100,
            max_capacity: 100,
            time_to_empty: -1,
            time_to_full: 0,
        }
    }
}
