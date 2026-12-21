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
//! - [`catalog`]: declarative pinned desktop definitions (`Poly Desktop`,
//!   `GNOME`, `KDE Plasma`), `/usr/share/wayland-sessions/*.desktop` probing,
//!   validation, and side-by-side install/remove plans.
//! - [`prefs_sync`]: cross-desktop shared settings translator for language,
//!   keyboard layout, time zone, and display scale across Poly, GNOME, and KDE.
//! - [`restore`]: session restore manifest for Linux `.desktop` apps, Windows
//!   `RegisterApplicationRestart` metadata, and Poly native apps.
//! - [`switch`]: one-shot quick-switch handoff & auto-relogin token lifecycle.
//!
//! Sources (public documentation only, `CLEAN_ROOM.md`): freedesktop.org
//! Desktop Entry Specification 1.5, freedesktop.org `org.freedesktop.login1`
//! D-Bus interface documentation, and `docs/desktop-sessions-plan.md`.

#![no_std]

extern crate alloc;

pub mod catalog;
pub mod chooser;
pub mod config;
pub mod crypt;
pub mod login1;
pub mod prefs_sync;
pub mod restore;
pub mod session;
pub mod switch;
pub mod users;

pub use catalog::{
    BROWSER_DEFINITIONS, BrowserPackageSet, BrowserState, CHROME_BROWSER_ID, CHROMIUM_BROWSER_ID, CatalogError,
    DESKTOP_DEFINITIONS, DesktopDefinition, DesktopEntryStatus, DesktopPackageSet, DesktopState,
    DesktopValidationError, FIREFOX_BROWSER_ID, PackagePlan, PackagePlanKind, PackageSource, PinnedPackage,
    browser_definitions, desktop_definitions, fallback_after_removal, find_browser_definition, find_definition,
    generate_mimeapps_list, plan_browser_install, plan_browser_remove, plan_install, plan_install_with_media,
    plan_remove, probe_catalog, registry_from_catalog, validate_session_desktop,
};
pub use chooser::{ChooserState, GreeterSessionItem, GreeterUserItem, GreeterViewModel, LoginPlan, UserAccount};
pub use config::{
    DEFAULT_TICKET_TTL_NS, SYSTEM_SESSION_CONF, SwitchTicket, SystemSessionConfig, TicketError, USER_SESSION_DIR,
    UserSessionConfig, effective_session,
};
pub use crypt::{CryptError, DEFAULT_ROUNDS, MAX_ROUNDS, MAX_SALT_LEN, MIN_ROUNDS, sha512_crypt, verify_sha512_crypt};
pub use login1::{
    LOGIN1_INTERFACE_MANAGER, LOGIN1_INTERFACE_SEAT, LOGIN1_INTERFACE_SESSION, LOGIN1_INTERFACE_USER, LOGIN1_NAME,
    LOGIN1_PATH, LoginAction, LoginError, LoginManager, LoginSession, SeatState, SessionClass, SessionState,
    SessionType,
};
pub use prefs_sync::{
    ConfigFile, GNOME_DCONF_KEYFILE_REL, KDE_KWINRC_REL, KDE_KXKBRC_REL, KDE_PLASMA_LOCALERC_REL, NtLocaleProjection,
    POLY_SHELL_CONF_REL, SYSTEM_DEFAULT_KEYBOARD_PATH, SYSTEM_LOCALE_CONF_PATH, SYSTEM_TIMEZONE_PATH,
    SYSTEM_VCONSOLE_CONF_PATH, SharedUserPrefs, SyncPlan, USER_LOCALE_CONF_REL, build_sync_plan,
    build_system_sync_files, parse_gnome_dconf_keyfile, parse_kde_kwinrc_scale, parse_kde_kxkbrc, parse_kde_localerc,
    parse_locale_conf, parse_timezone_file, parse_vconsole_conf, sync_default_keyboard, sync_gnome_dconf_keyfile,
    sync_kde_kwinrc, sync_kde_kxkbrc, sync_kde_localerc, sync_locale_conf, sync_poly_shell_conf,
    sync_system_locale_conf, sync_timezone_file, sync_vconsole_conf,
};
pub use restore::{
    AppKind, RESTART_NO_CRASH, RESTART_NO_HANG, RESTART_NO_PATCH, RESTART_NO_REBOOT, RESTORE_MANIFEST_REL,
    RESTORE_MANIFEST_VERSION, RestoreEntry, RestoreError, RestoreManifest, WindowsRestartRegistry,
};
pub use session::{
    GNOME_SESSION_ID, PLASMA_SESSION_ID, POLY_SESSION_ID, SWAY_SESSION_ID, SessionDescriptor, SessionKind,
    SessionRegistry, Skip, WAYLAND_SESSIONS_DIR, WESTON_SESSION_ID, XFCE_SESSION_ID, XSESSIONS_DIR,
    parse_session_desktop,
};
pub use switch::{
    DEFAULT_LOGOUT_TIMEOUT_NS, DEFAULT_SWITCH_TTL_NS, LaunchSpec, SWITCH_HANDOFF_DIR, SWITCH_HANDOFF_MODE,
    SwitchCoordinator, SwitchError, SwitchPhase, SwitchRequest, SwitchStep, SwitchStore, build_launch_spec,
    build_session_env, target_launch_argv,
};
pub use users::{
    AccountError, DEFAULT_SHADOW_DAY, DEFAULT_SHELL, DESKTOP_GROUPS, FIRST_HUMAN_UID, GROUP_PATH, GroupEntry,
    HOMES_CONF_PATH, LAST_HUMAN_UID, PASSWD_PATH, RESERVED_USERNAMES, SHADOW_PATH, ShadowRecord, UserDatabase,
    derive_windows_sid, is_nologin_shell, parse_group, parse_passwd, parse_shadow, validate_username,
};
