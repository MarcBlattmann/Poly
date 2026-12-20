//! Poly's Grand Central Dispatch (`libdispatch`) core logic.
//!
//! Host-testable, `no_std` (with `alloc`) state machines and pure algorithms
//! backing macOS `libdispatch` primitives:
//!
//! - [`time`]: monotonic and wall-clock deadline arithmetic (`dispatch_time`,
//!   `dispatch_walltime`).
//! - [`qos`]: QoS classes, legacy priorities, global queue metadata, and the
//!   interned static queue attribute table.
//! - [`once`]: atomic one-time initialization state machine (`dispatch_once`).
//! - [`semaphore`]: counting semaphore state and unbalanced-release tracking.
//! - [`group`]: task group reference balance and completion notifications.
//! - [`source`]: event source validation, data coalescing, timer firing, and
//!   cancellation lifecycle.
//! - [`queue`]: serial, concurrent, main, and global queue scheduling,
//!   barriers, queue-specific storage, and target-chain lookup.
//! - [`object`]: shared reference count, suspension, context, and finalizer
//!   metadata for dispatch objects.
//! - [`data`]: immutable byte-buffer objects (`dispatch_data_*`).

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod data;
pub mod group;
pub mod object;
pub mod once;
pub mod qos;
pub mod queue;
pub mod semaphore;
pub mod source;
pub mod time;
