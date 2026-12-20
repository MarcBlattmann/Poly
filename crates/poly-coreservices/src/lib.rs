//! Poly's clean-room `CoreServices.framework` logic crate.
//!
//! Covers AppleEvents (`ae`), FSEvents (`fsevents`), LaunchServices &
//! SharedFileList (`launch`), Metadata items (`metadata`), `UCKeyTranslate`
//! (`unicode`), `UTType` mappings (`uttype`), and CarbonCore helpers (`misc`).
//!
//! Based strictly on Apple's public documentation and SDK header constants.

#![no_std]

extern crate alloc;

pub mod ae;
pub mod fsevents;
pub mod launch;
pub mod metadata;
pub mod misc;
pub mod unicode;
pub mod uttype;
