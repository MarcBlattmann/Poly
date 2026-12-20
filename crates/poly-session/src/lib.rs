//! Session registry, desktop-environment chooser, quick-switch tickets, and
//! `org.freedesktop.login1` D-Bus object model for Poly (Phase 12).
//!
//! Designed so foreign Wayland compositors (`weston`, `KWin`, `Mutter`) and
//! Poly's own login screen share one clean, host-testable `#![no_std]` model:
//!
//! - [`session`]: built-in **Poly Desktop** (default), **GNOME**, and
//!   **KDE Plasma** descriptors plus discovery from standard
//!   `/usr/share/wayland-sessions/*.desktop` and `/usr/share/xsessions/*.desktop`
//!   files.
//! - [`config`]: persisted system default (`/etc/poly/session.conf`), per-user
//!   last session (`/var/lib/poly/users/<name>.conf`), and one-time
//!   quick-switch tickets (`SwitchTicket`).
//! - [`login1`]: `org.freedesktop.login1` Manager / Seat / Session / User
//!   D-Bus service built on [`poly_dbus`], including `TakeControl`,
//!   `ReleaseControl`, `TakeDevice`, `ReleaseDevice`, `PauseDeviceComplete`,
//!   `ActivateSession`, and `SwitchTo`.
//! - [`chooser`]: login-screen chooser view model producing a [`chooser::LoginPlan`]
//!   with environment variables, cgroup v2 scope path, and VT number.
//!
//! Sources (public documentation only, `CLEAN_ROOM.md`): freedesktop.org
//! Desktop Entry Specification 1.5, freedesktop.org `org.freedesktop.login1`
//! D-Bus interface documentation, and `docs/desktop-sessions-plan.md`.

#![no_std]

extern crate alloc;

pub mod chooser;
pub mod config;
pub mod login1;
pub mod session;

pub use chooser::{ChooserState, LoginPlan, UserAccount};
pub use config::{
    DEFAULT_TICKET_TTL_NS, SYSTEM_SESSION_CONF, SwitchTicket, SystemSessionConfig, TicketError, USER_SESSION_DIR,
    UserSessionConfig, effective_session,
};
pub use login1::{
    LOGIN1_INTERFACE_MANAGER, LOGIN1_INTERFACE_SEAT, LOGIN1_INTERFACE_SESSION, LOGIN1_INTERFACE_USER, LOGIN1_NAME,
    LOGIN1_PATH, LoginAction, LoginError, LoginManager, LoginSession, SeatState, SessionClass, SessionState,
    SessionType,
};
pub use session::{
    POLY_SESSION_ID, SessionDescriptor, SessionKind, SessionRegistry, Skip, WAYLAND_SESSIONS_DIR, XSESSIONS_DIR,
    parse_session_desktop,
};
