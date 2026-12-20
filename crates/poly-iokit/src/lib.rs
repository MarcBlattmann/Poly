//! Core logic of Poly's `IOKit.framework`: virtual machine I/O Registry tree,
//! service matching, reference-counted object/iterator handles, power
//! management, HID state models, and minimal dynamic store state.
//!
//! Clean-room implementation based on public Apple documentation, SDK header
//! constants, and committed spec sheets under `specs/macos/IOKit.framework/`.

#![no_std]
#![allow(non_upper_case_globals)]

extern crate alloc;

pub mod dynstore;
pub mod error;
pub mod handles;
pub mod hid;
pub mod power;
pub mod registry;

pub use error::*;
pub use handles::{HandleTable, IoObjectKind};
pub use registry::{PropertyValue, Registry, RegistryEntry};

/// Combined runtime state for a process's IOKit session.
#[derive(Debug)]
pub struct IoKitState {
    pub registry: Registry,
    pub handles: HandleTable,
    pub power: power::PowerState,
    pub dynstore: dynstore::ErrorState,
}

impl IoKitState {
    /// Creates a new IOKit state initialized with the default virtual machine
    /// I/O Registry tree.
    pub fn new() -> Self {
        Self {
            registry: Registry::default_vm(),
            handles: HandleTable::new(),
            power: power::PowerState::new(),
            dynstore: dynstore::ErrorState::new(),
        }
    }
}

impl Default for IoKitState {
    fn default() -> Self {
        Self::new()
    }
}
