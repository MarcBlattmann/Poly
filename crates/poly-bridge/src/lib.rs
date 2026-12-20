//! Phase 8 cross-world integration bridges (`no_std` + `alloc`, no unsafe code).
//!
//! Provides host-testable, deterministic bridges so Linux, Windows, and macOS
//! applications running side-by-side on Poly share:
//!
//! - [`home`]: one user home and deterministic bi-directional path & `file://`
//!   URI translation across POSIX (`/home/<user>`), Windows (`C:\Users\<user>`),
//!   and macOS (`/Users/<user>`).
//! - [`clipboard`]: a unified [`clipboard::ClipboardHub`] converting lazily
//!   between Linux/Wayland/X11 MIME types, Windows clipboard formats
//!   (`CF_UNICODETEXT`, `CF_TEXT`, `CF_HTML`, `CF_DIB`, `CF_DIBV5`, `CF_HDROP`),
//!   and macOS `NSPasteboard` UTIs.
//! - [`dnd`]: cross-world drag-and-drop action negotiation (`Copy` / `Move` /
//!   `Link`) and payload translation through [`home`] and [`clipboard`].
//! - [`picker`]: one unified Open/Save file picker request & result contract
//!   translating Linux XDG Desktop Portal, Windows `OPENFILENAMEW`/`IFileDialog`,
//!   and macOS `NSOpenPanel`/`NSSavePanel` filters and paths.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod clipboard;
pub mod dnd;
pub mod home;
pub mod picker;

pub use clipboard::{
    CF_DIB, CF_DIBV5, CF_HDROP, CF_HTML, CF_TEXT, CF_UNICODETEXT, ClipboardError, ClipboardFormat, ClipboardHub,
    ClipboardPayload, ImageRgba,
};
pub use dnd::{DndAction, DndOffer, DndSession, DndSessionState};
pub use home::{HomeConfig, PathError, World};
pub use picker::{
    FileFilter, PickerMode, PickerRequest, PickerResponse, PickerResult, Win32PickerSpec, format_win32_filter,
    parse_win32_filter,
};
