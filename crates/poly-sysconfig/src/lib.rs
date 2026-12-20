//! Clean-room logic crate for Poly's macOS `SystemConfiguration.framework`.
//!
//! Provides `no_std` + `alloc` models for status codes, the in-memory dynamic
//! store, default proxy settings, virtual network interfaces, and network
//! reachability evaluation.

#![no_std]
#![allow(non_upper_case_globals)]

extern crate alloc;

pub mod error;
pub mod interface;
pub mod reachability;
pub mod store;
