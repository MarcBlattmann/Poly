//! The logic of Poly's own `libSystem.B.dylib` (ADR 0258), kept here so it
//! is tested on the host. The dylibs themselves (`personalities/xnu/libsystem`,
//! built for `x86_64-apple-darwin` and linked by `rust-lld`) export the C
//! functions and call into this crate.
//!
//! Inputs: the C standard, the System V x86-64 ABI, the macOS manual pages
//! and SDK headers (for constants and layouts), and the spec sheets of
//! `specs/macos/`. No part of Apple's libraries was read or disassembled.

#![no_std]

#[cfg(test)]
extern crate alloc;

pub mod atexit;
pub mod blocks;
pub mod cstr;
pub mod ctype;
pub mod dyld_rt;
pub mod heap;
pub mod launch;
pub mod mach_util;
pub mod macho_rt;
pub mod math;
pub mod net;
pub mod printf;
pub mod rand;
pub mod sort;
pub mod spawn;
pub mod stdio;
pub mod strtod;
pub mod sys;
pub mod time;
pub mod wchar;
pub mod xpc;
pub mod zone;
