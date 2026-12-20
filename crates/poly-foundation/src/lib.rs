//! Host-testable `no_std` + `alloc` logic for Poly's Foundation implementation:
//! `NSString` path manipulation, `NSSearchPathForDirectoriesInDomains`,
//! Unicode-aware UTF-16 string comparison, `NSNotificationCenter` dispatch
//! tables, Cocoa descriptions and RFC 4122 UUID formatting, `NSFileManager`
//! error mapping and intermediate directory enumeration, and
//! `NSOperatingSystemVersion` helpers.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod compare;
pub mod file_error;
pub mod format;
pub mod geometry;
pub mod notification;
pub mod path;
pub mod search_path;
pub mod version;
