//! `poly-foreign-bridged`: Poly's foreign-desktop bridge daemon (Phase 12).
//!
//! Host-testable `#![no_std]` + `alloc` library wiring
//! [`poly_foreign_bridge`] (`WaylandBridge`, `DbusBridge`, `launcher_sync`)
//! with [`poly_session::switch`] live reconnect events, separated from the
//! thin cross-platform `main.rs` entry point.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod daemon;

pub use daemon::{
    APPLICATIONS_DIR_REL, BridgeDaemon, BridgeDaemonConfig, BridgeHost, DaemonEvent, DaemonStepResult, MIMEAPPS_REL,
    MemoryBridgeHost, SwitchReconnectReport, compositor_for_desktop, integer_buffer_scale,
};

#[cfg(test)]
mod tests;
