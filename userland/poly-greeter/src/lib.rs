//! `poly-greeter`: Poly's login screen and desktop session supervisor (Phase 12).
//!
//! Host-testable `#![no_std]` + `alloc` library separating session discovery,
//! `/etc/shadow` SHA-512 password verification, one-shot quick-switch handoff
//! handling, shared preference syncing, and the Alpine-Shell-style login UI
//! model from the thin `main.rs` entry point.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod shadow;
pub mod supervisor;
pub mod ui;

pub use shadow::{ShadowEntry, parse_shadow, verify_user_password};
pub use supervisor::{
    DEFAULT_GROUP_PATH, DEFAULT_SEAT, DEFAULT_VTNR, GreeterBackend, GreeterError, GreeterSupervisor, HandoffReport,
    LaunchOutcome, MemoryBackend, PASSWD_PATH, SHADOW_PATH, SWITCH_TOKEN_PATH, SessionHandoffHooks,
    execute_session_handoff, sync_shared_prefs,
};
pub use ui::{AlpineGreeterTheme, FocusField, GreeterAction, GreeterForm, GreeterUiModel};

#[cfg(test)]
mod tests;
