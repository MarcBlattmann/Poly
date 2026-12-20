//! Minimal in-memory dynamic store error state for the `SCDynamicStore*` /
//! `SCError` symbols re-exported by `IOKit.framework`.

/// `kSCStatusOK`.
pub const K_SC_STATUS_OK: i32 = 0;

/// Tracks the last `SCError` code.
#[derive(Debug, Default)]
pub struct ErrorState {
    pub last_error: i32,
}

impl ErrorState {
    /// Creates a new error state initialized to `kSCStatusOK` (0).
    pub const fn new() -> Self {
        Self { last_error: K_SC_STATUS_OK }
    }
}
