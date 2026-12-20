//! Clean-room, `#![no_std]` (with `alloc`) implementations for Poly's macOS
//! system libraries and frameworks:
//! - `DiskArbitration.framework` (28 Chrome x64 imports)
//! - `CoreImage.framework` (7 imports)
//! - `UniformTypeIdentifiers.framework` (11 imports)
//! - `UserNotifications.framework` (12 imports)
//! - `libbz2.1.0.dylib` (3 imports — full clean-room bzip2 decompressor)
//! - `libresolv.9.dylib` (3 imports)
//! - `libsandbox.1.dylib` (6 imports)
//! - `libbsm.0.dylib` (1 import)
//!
//! All logic is host-testable on Windows and Linux without hardware or a
//! Darwin runtime. The Mach-O dylib shims in `personalities/xnu/frameworks/*`
//! wrap these modules thinly.

#![no_std]

extern crate alloc;

pub mod bsm;
pub mod bzip2;
pub mod coreimage;
pub mod diskarb;
pub mod resolv;
pub mod sandbox;
pub mod usernotif;
pub mod uttype;
