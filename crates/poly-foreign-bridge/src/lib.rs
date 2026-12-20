//! Clean-room bridge exposing Poly's Windows (`win32k`) and macOS (`AppKit`)
//! apps natively inside foreign Wayland desktops (GNOME / Mutter and
//! KDE Plasma / KWin) — Phase 12.
//!
//! All modules are `#![no_std]` with `alloc` and perform zero I/O, so the
//! entire crate is host-testable on Windows and Linux without a compositor or
//! D-Bus daemon.
//!
//! - [`wayland_bridge`]: bridges Windows and macOS backing windows and shared
//!   memory buffers to standard Wayland `xdg_toplevel` / `xdg_popup` /
//!   `wl_shm` / `zxdg_toplevel_decoration_v1` surfaces, with seamless live
//!   reconnect (`detach_all` -> `reattach_all`) across desktop switches and
//!   pointer / XKB keyboard / focus / configure / close event translation.
//! - [`launcher_sync`]: generates XDG Desktop Entry 1.5 `.desktop` files for
//!   installed Windows and macOS apps, registers Poly's universal package
//!   opener (`poly-open.desktop`) in `mimeapps.list`, and plans sync updates.
//! - [`dbus_bridge`]: clean-room D-Bus marshalling and state machines built on
//!   [`poly_dbus`] for `org.freedesktop.Notifications` and
//!   `org.kde.StatusNotifierItem` / `org.kde.StatusNotifierWatcher`.
//!
//! Sources (public specifications only, `CLEAN_ROOM.md`): Wayland core
//! protocol, `xdg-shell`, `xdg-decoration`, Desktop Entry Specification 1.5,
//! XDG MIME Applications Specification 1.0, Desktop Notifications
//! Specification 1.2, and StatusNotifierItem / StatusNotifierWatcher D-Bus
//! interface documentation.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod dbus_bridge;
pub mod launcher_sync;
pub mod wayland_bridge;

pub use dbus_bridge::{
    DBUS_PROPERTIES_INTERFACE, DbusBridge, ForeignNotification, NotificationBridge, NotificationCallback,
    NotificationSource, SNI_ITEM_INTERFACE, SNI_ITEM_PATH, SNI_WATCHER_INTERFACE, SNI_WATCHER_NAME, SNI_WATCHER_PATH,
    StatusNotifierBridge, StatusNotifierWatcher, TrayCategory, TrayEvent, TrayIconPixmap, TrayItem, TraySource,
    TrayStatus,
};
pub use launcher_sync::{
    APP_PREFIX_MAC, APP_PREFIX_WIN, DesktopAppEntry, FileWrite, INSTALLER_DESKTOP_ID, INSTALLER_MIME_TYPES,
    LauncherSyncPlan, MimeAppsList, desktop_entry_path, escape_desktop_string, escape_exec_arg, mime_for_extension,
    render_app_desktop_file, render_installer_desktop_file, slugify, sync_launcher_files,
};
pub use wayland_bridge::{
    AppWorld, BridgeError, BridgeStats, BridgeWindow, CompositorKind, ConfigureState, DecorationMode,
    ForeignInputEvent, ForeignWindowId, PixelFormat, PopupGravity, Rect, ShmBuffer, WL_SHM_FORMAT_ARGB8888,
    WL_SHM_FORMAT_XRGB8888, WaylandBinding, WaylandBridge, WaylandCommand, WaylandEvent, WaylandObjectIds, WindowRole,
    XkbModifiers,
};
