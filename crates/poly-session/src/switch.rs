//! Quick-switch handoff & one-shot auto-relogin orchestration.
//!
//! Implements the `Settings -> Desktop -> Switch now` lifecycle described in
//! `docs/desktop-sessions-plan.md` §7.1:
//!
//! 1. Validate the target desktop is installed and build a [`SwitchRequest`]
//!    carrying a single-use handoff token (30 s TTL by default).
//! 2. Ask open applications to save and close (and persist a restore manifest
//!    path so Linux apps and Windows `RegisterApplicationRestart` apps return).
//! 3. Write the root-owned handoff token to tmpfs (`/run/poly/switch/`), sync
//!    shared user preferences (language, keyboard, time zone, display scale)
//!    for the target desktop, and optionally keep win32k windows detached for
//!    live carry-over.
//! 4. Release DRM master on the active seat/VT, consume and delete the one-shot
//!    token (skipping the password prompt once), and emit a [`LaunchSpec`] with
//!    an isolated environment (`XDG_SESSION_TYPE`, `XDG_CURRENT_DESKTOP`,
//!    `DBUS_SESSION_BUS_ADDRESS`, `XDG_RUNTIME_DIR`, `XDG_SEAT`, `XDG_VTNR`).

use crate::config::{DEFAULT_TICKET_TTL_NS, SwitchTicket, TicketError};
use crate::login1::LoginSession;
use crate::session::{GNOME_SESSION_ID, PLASMA_SESSION_ID, POLY_SESSION_ID, SessionDescriptor, SessionRegistry};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// Directory (tmpfs, mode `0700`, root-owned) holding pending quick-switch handoff tokens.
pub const SWITCH_HANDOFF_DIR: &str = "/run/poly/switch";
/// File mode required for serialized handoff tokens on tmpfs.
pub const SWITCH_HANDOFF_MODE: u32 = 0o600;
/// Default validity window for a quick-switch handoff token (30 seconds).
pub const DEFAULT_SWITCH_TTL_NS: u64 = DEFAULT_TICKET_TTL_NS;
/// Default time to wait for open apps to close before surfacing a timeout (10 seconds).
pub const DEFAULT_LOGOUT_TIMEOUT_NS: u64 = 10 * 1_000_000_000;

/// One-shot quick-switch request persisted on tmpfs or held in memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchRequest {
    pub uid: u32,
    pub gid: u32,
    pub user: String,
    pub home: String,
    pub target_desktop: String,
    pub from_desktop: String,
    pub seat: String,
    pub vtnr: u32,
    /// When true, win32k keeps Windows apps' windows alive across the handoff
    /// instead of asking them to exit and restart.
    pub preserve_windows_apps: bool,
    /// Monotonic timestamp (nanoseconds) when the switch was requested.
    pub timestamp_ns: u64,
    /// Lifetime (nanoseconds) before the handoff token expires.
    pub ttl_ns: u64,
    /// Single-use secret token authorizing passwordless relogin once.
    pub token: String,
}

impl SwitchRequest {
    /// Construct a new request with default seat (`seat0`), VT (`1`), and TTL (30 s).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uid: u32,
        gid: u32,
        user: &str,
        home: &str,
        from_desktop: &str,
        target_desktop: &str,
        preserve_windows_apps: bool,
        timestamp_ns: u64,
        token: &str,
    ) -> SwitchRequest {
        SwitchRequest {
            uid,
            gid,
            user: user.to_string(),
            home: home.to_string(),
            target_desktop: target_desktop.to_string(),
            from_desktop: from_desktop.to_string(),
            seat: String::from("seat0"),
            vtnr: 1,
            preserve_windows_apps,
            timestamp_ns,
            ttl_ns: DEFAULT_SWITCH_TTL_NS,
            token: token.to_string(),
        }
    }

    /// Tmpfs handoff path for this user's UID.
    pub fn handoff_path_for(uid: u32) -> String {
        format!("{SWITCH_HANDOFF_DIR}/uid-{uid}.handoff")
    }

    /// Tmpfs handoff path for this request.
    pub fn handoff_path(&self) -> String {
        Self::handoff_path_for(self.uid)
    }

    /// Whether the token has expired at `now_ns`.
    pub fn is_expired(&self, now_ns: u64) -> bool {
        now_ns.saturating_sub(self.timestamp_ns) > self.ttl_ns
    }

    /// Validate a candidate token against this request using constant-time comparison.
    pub fn validate_token(&self, now_ns: u64, candidate: &str) -> Result<(), TicketError> {
        if self.token.is_empty() || !constant_time_eq(self.token.as_bytes(), candidate.as_bytes()) {
            return Err(TicketError::InvalidToken);
        }
        if self.is_expired(now_ns) {
            return Err(TicketError::Expired);
        }
        Ok(())
    }

    /// Convert into a [`SwitchTicket`] for interoperability with [`crate::ChooserState`].
    pub fn to_ticket(&self) -> SwitchTicket {
        let mut ticket = SwitchTicket::issue(&self.user, &self.target_desktop, self.timestamp_ns, &self.token);
        ticket.ttl_ns = self.ttl_ns;
        ticket
    }

    /// Serialize to `key=value` text for writing to tmpfs.
    pub fn to_text(&self) -> String {
        format!(
            "# Poly quick-switch handoff (single-use, mode 0600)\n\
             uid={}\n\
             gid={}\n\
             user={}\n\
             home={}\n\
             from_desktop={}\n\
             target_desktop={}\n\
             seat={}\n\
             vtnr={}\n\
             preserve_windows_apps={}\n\
             timestamp={}\n\
             ttl_ns={}\n\
             token={}\n",
            self.uid,
            self.gid,
            self.user,
            self.home,
            self.from_desktop,
            self.target_desktop,
            self.seat,
            self.vtnr,
            self.preserve_windows_apps,
            self.timestamp_ns,
            self.ttl_ns,
            self.token
        )
    }

    /// Parse a serialized handoff file from tmpfs.
    pub fn parse(text: &str) -> Result<SwitchRequest, SwitchError> {
        let mut uid = None;
        let mut gid = None;
        let mut user = None;
        let mut home = None;
        let mut from_desktop = None;
        let mut target_desktop = None;
        let mut seat = String::from("seat0");
        let mut vtnr = 1u32;
        let mut preserve_windows_apps = false;
        let mut timestamp_ns = None;
        let mut ttl_ns = DEFAULT_SWITCH_TTL_NS;
        let mut token = None;

        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { return Err(SwitchError::Malformed) };
            let (k, v) = (k.trim(), v.trim());
            match k {
                "uid" => uid = Some(v.parse().map_err(|_| SwitchError::Malformed)?),
                "gid" => gid = Some(v.parse().map_err(|_| SwitchError::Malformed)?),
                "user" if !v.is_empty() => user = Some(v.to_string()),
                "home" if !v.is_empty() => home = Some(v.to_string()),
                "from_desktop" if !v.is_empty() => from_desktop = Some(v.to_string()),
                "target_desktop" if !v.is_empty() => target_desktop = Some(v.to_string()),
                "seat" if !v.is_empty() => seat = v.to_string(),
                "vtnr" => vtnr = v.parse().map_err(|_| SwitchError::Malformed)?,
                "preserve_windows_apps" => preserve_windows_apps = v == "true",
                "timestamp" => timestamp_ns = Some(v.parse().map_err(|_| SwitchError::Malformed)?),
                "ttl_ns" => ttl_ns = v.parse().map_err(|_| SwitchError::Malformed)?,
                "token" if !v.is_empty() => token = Some(v.to_string()),
                _ => {}
            }
        }

        let uid = uid.ok_or(SwitchError::Malformed)?;
        let user = user.ok_or(SwitchError::Malformed)?;
        let home = home.unwrap_or_else(|| format!("/home/{user}"));
        Ok(SwitchRequest {
            uid,
            gid: gid.unwrap_or(uid),
            user,
            home,
            from_desktop: from_desktop.ok_or(SwitchError::Malformed)?,
            target_desktop: target_desktop.ok_or(SwitchError::Malformed)?,
            seat,
            vtnr,
            preserve_windows_apps,
            timestamp_ns: timestamp_ns.ok_or(SwitchError::Malformed)?,
            ttl_ns,
            token: token.ok_or(SwitchError::Malformed)?,
        })
    }
}

/// Errors produced by quick-switch orchestration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchError {
    /// Target desktop is unknown or not installed.
    TargetNotInstalled,
    /// Target desktop matches the currently running desktop.
    SameDesktop,
    /// A switch is already in progress.
    AlreadyInProgress,
    /// No active switch exists for this operation.
    NoActiveSwitch,
    /// Token validation or consumption failed.
    Ticket(TicketError),
    /// Serialized handoff file is incomplete or malformed.
    Malformed,
    /// Token string was empty.
    EmptyToken,
    /// Open applications did not close before the logout timeout.
    TimedOut,
}

impl From<TicketError> for SwitchError {
    fn from(err: TicketError) -> Self {
        SwitchError::Ticket(err)
    }
}

/// Lifecycle phase of a quick-switch operation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwitchPhase {
    #[default]
    Idle,
    ClosingApps,
    HandoffReady,
    LaunchingTarget,
    Complete,
    Cancelled,
    Failed(SwitchError),
}

/// Complete specification for spawning the target desktop session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchSpec {
    pub desktop_id: String,
    pub uid: u32,
    pub gid: u32,
    pub supplementary_gids: Vec<u32>,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub seat: String,
    pub vtnr: u32,
    pub cgroup_path: String,
    pub preserve_windows_apps: bool,
    pub skip_password_once: bool,
    pub teardown_from_session: Option<String>,
}

/// Concrete host-side step emitted by [`SwitchCoordinator`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwitchStep {
    /// Persist open application descriptors for restoration in the target session.
    SaveRestoreManifest { path: String },
    /// Ask running applications to save state and close cleanly.
    RequestAppClose { app_ids: Vec<String> },
    /// Write the serialized single-use handoff token to tmpfs (`mode 0600`).
    WriteHandoffToken { path: String, contents: String, mode: u32 },
    /// Sync shared user settings (locale, keyboard, timezone, scale) into the target desktop.
    SyncSharedPrefs { desktop_id: String },
    /// Detach the win32k desktop link while preserving Windows app processes.
    DetachWin32kLink { keep_windows: bool },
    /// Drop DRM master and release evdev grabs on the leaving session's seat/VT.
    ReleaseDrmMaster { seat: String, vtnr: u32 },
    /// Unlink the consumed or cancelled handoff token from tmpfs.
    RemoveHandoffToken { path: String },
    /// Spawn the target desktop compositor/session manager.
    SpawnSession(LaunchSpec),
}

/// Single-slot in-memory model of `/run/poly/switch` tmpfs token storage.
///
/// Enforces single-use semantics: consuming a valid token removes it, and
/// attempting to redeem an expired token also purges it so stale tokens never linger.
#[derive(Clone, Debug, Default)]
pub struct SwitchStore {
    pending: Option<SwitchRequest>,
}

impl SwitchStore {
    pub fn new() -> SwitchStore {
        SwitchStore { pending: None }
    }

    /// Store a pending quick-switch request; returns its tmpfs path.
    pub fn deposit(&mut self, req: SwitchRequest) -> Result<String, SwitchError> {
        if req.token.is_empty() {
            return Err(SwitchError::EmptyToken);
        }
        let path = req.handoff_path();
        self.pending = Some(req);
        Ok(path)
    }

    /// Inspect the pending request without consuming it.
    pub fn peek(&self) -> Option<&SwitchRequest> {
        self.pending.as_ref()
    }

    /// Consume the pending token once for passwordless relogin.
    pub fn consume(&mut self, now_ns: u64, token: &str) -> Result<SwitchRequest, SwitchError> {
        let Some(req) = self.pending.as_ref() else {
            return Err(SwitchError::Ticket(TicketError::AlreadyConsumed));
        };
        if let Err(err) = req.validate_token(now_ns, token) {
            if err == TicketError::Expired {
                self.pending = None;
            }
            return Err(SwitchError::Ticket(err));
        }
        Ok(self.pending.take().expect("checked above"))
    }

    /// Clear any pending handoff token without consuming it.
    pub fn cancel(&mut self) -> Option<String> {
        self.pending.take().map(|r| r.handoff_path())
    }
}

/// State machine coordinating `Settings -> Desktop -> Switch now`.
#[derive(Clone, Debug, Default)]
pub struct SwitchCoordinator {
    phase: SwitchPhase,
    active: Option<SwitchRequest>,
    pending_apps: Vec<String>,
    restore_manifest_path: Option<String>,
    store: SwitchStore,
}

impl SwitchCoordinator {
    pub fn new() -> SwitchCoordinator {
        SwitchCoordinator::default()
    }

    pub fn phase(&self) -> SwitchPhase {
        self.phase
    }

    pub fn active_request(&self) -> Option<&SwitchRequest> {
        self.active.as_ref()
    }

    pub fn pending_apps(&self) -> &[String] {
        &self.pending_apps
    }

    pub fn store(&self) -> &SwitchStore {
        &self.store
    }

    /// Initiate a quick switch from `req.from_desktop` to `req.target_desktop`.
    pub fn begin(
        &mut self,
        req: SwitchRequest,
        registry: &SessionRegistry,
        open_app_ids: Vec<String>,
        allow_same: bool,
    ) -> Result<Vec<SwitchStep>, SwitchError> {
        if matches!(self.phase, SwitchPhase::ClosingApps | SwitchPhase::HandoffReady | SwitchPhase::LaunchingTarget) {
            return Err(SwitchError::AlreadyInProgress);
        }
        if !registry.get(&req.target_desktop).is_some_and(|s| s.available) {
            return Err(SwitchError::TargetNotInstalled);
        }
        if !allow_same && req.target_desktop == req.from_desktop {
            return Err(SwitchError::SameDesktop);
        }
        if req.token.is_empty() {
            return Err(SwitchError::EmptyToken);
        }

        let manifest_path = crate::restore::RestoreManifest::manifest_path_for(&req.home);
        self.store.deposit(req.clone())?;
        self.active = Some(req);
        self.restore_manifest_path = Some(manifest_path.clone());

        let mut steps = vec![SwitchStep::SaveRestoreManifest { path: manifest_path }];
        if open_app_ids.is_empty() {
            self.pending_apps.clear();
            self.phase = SwitchPhase::HandoffReady;
            steps.extend(self.handoff_steps());
        } else {
            self.pending_apps = open_app_ids.clone();
            self.phase = SwitchPhase::ClosingApps;
            steps.push(SwitchStep::RequestAppClose { app_ids: open_app_ids });
        }
        Ok(steps)
    }

    /// Notify that an open app finished saving and closing.
    pub fn app_closed(&mut self, app_id: &str) -> Vec<SwitchStep> {
        if self.phase != SwitchPhase::ClosingApps {
            return Vec::new();
        }
        self.pending_apps.retain(|id| id != app_id);
        if self.pending_apps.is_empty() {
            self.phase = SwitchPhase::HandoffReady;
            return self.handoff_steps();
        }
        Vec::new()
    }

    /// Check whether waiting for closing apps exceeded `timeout_ns`.
    pub fn check_timeout(&mut self, now_ns: u64, timeout_ns: u64) -> Option<SwitchError> {
        if self.phase != SwitchPhase::ClosingApps {
            return None;
        }
        let req = self.active.as_ref()?;
        if now_ns.saturating_sub(req.timestamp_ns) > timeout_ns {
            self.phase = SwitchPhase::Failed(SwitchError::TimedOut);
            return Some(SwitchError::TimedOut);
        }
        None
    }

    /// Force the switch to proceed even if some apps refused to close or timed out.
    pub fn force_proceed(&mut self) -> Result<Vec<SwitchStep>, SwitchError> {
        if !matches!(self.phase, SwitchPhase::ClosingApps | SwitchPhase::Failed(SwitchError::TimedOut)) {
            return Err(SwitchError::NoActiveSwitch);
        }
        self.pending_apps.clear();
        self.phase = SwitchPhase::HandoffReady;
        Ok(self.handoff_steps())
    }

    /// Cancel an in-progress switch and remove any deposited handoff token.
    pub fn cancel(&mut self) -> Vec<SwitchStep> {
        let mut steps = Vec::new();
        if let Some(path) = self.store.cancel() {
            steps.push(SwitchStep::RemoveHandoffToken { path });
        }
        self.active = None;
        self.pending_apps.clear();
        self.restore_manifest_path = None;
        self.phase = SwitchPhase::Cancelled;
        steps
    }

    /// Consume the one-shot handoff token and produce the target [`LaunchSpec`]
    /// plus teardown/spawn steps. Password prompting is skipped once.
    pub fn complete_handoff(
        &mut self,
        now_ns: u64,
        token: &str,
        registry: &SessionRegistry,
        login_session_id: &str,
    ) -> Result<(LaunchSpec, Vec<SwitchStep>), SwitchError> {
        if self.phase != SwitchPhase::HandoffReady {
            return Err(SwitchError::NoActiveSwitch);
        }
        let req = self.store.consume(now_ns, token)?;
        let Some(desc) = registry.get(&req.target_desktop).filter(|s| s.available) else {
            self.phase = SwitchPhase::Failed(SwitchError::TargetNotInstalled);
            return Err(SwitchError::TargetNotInstalled);
        };
        let path = req.handoff_path();
        let spec = build_launch_spec(&req, desc, login_session_id);
        let steps = vec![
            SwitchStep::ReleaseDrmMaster { seat: req.seat.clone(), vtnr: req.vtnr },
            SwitchStep::RemoveHandoffToken { path },
            SwitchStep::SpawnSession(spec.clone()),
        ];
        self.active = None;
        self.restore_manifest_path = None;
        self.phase = SwitchPhase::Complete;
        Ok((spec, steps))
    }

    fn handoff_steps(&self) -> Vec<SwitchStep> {
        let Some(req) = self.active.as_ref() else {
            return Vec::new();
        };
        let mut steps = vec![
            SwitchStep::SyncSharedPrefs { desktop_id: req.target_desktop.clone() },
            SwitchStep::WriteHandoffToken {
                path: req.handoff_path(),
                contents: req.to_text(),
                mode: SWITCH_HANDOFF_MODE,
            },
        ];
        if req.preserve_windows_apps {
            steps.push(SwitchStep::DetachWin32kLink { keep_windows: true });
        }
        steps
    }
}

/// Resolve the target desktop's spawn `argv`.
///
/// Poly's native desktop always receives `--desktop`. Foreign desktops use their
/// `.desktop` `Exec=` vector (e.g. `gnome-session` / `mutter`,
/// `startplasma-wayland` / `kwin_wayland`).
pub fn target_launch_argv(desc: &SessionDescriptor) -> Vec<String> {
    let mut argv = desc.exec.clone();
    if desc.id == POLY_SESSION_ID {
        if argv.is_empty() {
            argv.push(String::from("poly-compositor"));
        }
        if !argv.iter().any(|a| a == "--desktop") {
            argv.push(String::from("--desktop"));
        }
    }
    argv
}

/// Build an isolated, non-leaking environment for launching `desc` on `seat`/`vtnr`.
pub fn build_session_env(
    req: &SwitchRequest,
    desc: &SessionDescriptor,
    login_session_id: &str,
) -> Vec<(String, String)> {
    let runtime_dir = format!("/run/user/{}", req.uid);
    let dbus_addr = format!("unix:path={runtime_dir}/bus");
    let mut env = desc.session_env();
    env.push((String::from("XDG_RUNTIME_DIR"), runtime_dir));
    env.push((String::from("DBUS_SESSION_BUS_ADDRESS"), dbus_addr));
    env.push((String::from("XDG_SEAT"), req.seat.clone()));
    env.push((String::from("XDG_VTNR"), format!("{}", req.vtnr)));
    env.push((String::from("XDG_SESSION_ID"), login_session_id.to_string()));
    env.push((String::from("XDG_CONFIG_DIRS"), String::from("/etc/xdg")));
    env.push((String::from("USER"), req.user.clone()));
    env.push((String::from("LOGNAME"), req.user.clone()));
    env.push((String::from("HOME"), req.home.clone()));
    env.push((String::from("USERNAME"), req.user.clone()));
    env.push((String::from("USERPROFILE"), format!("C:\\Users\\{}", req.user)));
    env.push((String::from("MACOS_HOME"), format!("/Users/{}", req.user)));
    match desc.id.as_str() {
        GNOME_SESSION_ID => {
            env.push((String::from("GDK_BACKEND"), String::from("wayland,x11")));
        }
        PLASMA_SESSION_ID => {
            env.push((String::from("KDE_FULL_SESSION"), String::from("true")));
            env.push((String::from("KDE_SESSION_VERSION"), String::from("6")));
            env.push((String::from("QT_QPA_PLATFORM"), String::from("wayland;xcb")));
        }
        _ => {}
    }
    env
}

/// Build a complete [`LaunchSpec`] from a validated [`SwitchRequest`].
pub fn build_launch_spec(req: &SwitchRequest, desc: &SessionDescriptor, login_session_id: &str) -> LaunchSpec {
    LaunchSpec {
        desktop_id: desc.id.clone(),
        uid: req.uid,
        gid: req.gid,
        supplementary_gids: Vec::new(),
        argv: target_launch_argv(desc),
        env: build_session_env(req, desc, login_session_id),
        seat: req.seat.clone(),
        vtnr: req.vtnr,
        cgroup_path: LoginSession::default_cgroup_path(req.uid, login_session_id),
        preserve_windows_apps: req.preserve_windows_apps,
        skip_password_once: true,
        teardown_from_session: Some(req.from_desktop.clone()),
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionKind;

    fn registry_with_all() -> SessionRegistry {
        let mut reg = SessionRegistry::with_builtins();
        reg.load_entries(
            SessionKind::Wayland,
            &[
                ("gnome.desktop", "[Desktop Entry]\nName=GNOME\nExec=/usr/bin/gnome-session\nDesktopNames=GNOME\n"),
                (
                    "plasma.desktop",
                    "[Desktop Entry]\nName=KDE Plasma\nExec=/usr/bin/startplasma-wayland\nDesktopNames=KDE\n",
                ),
            ],
        );
        reg
    }

    fn req(from: &str, to: &str, ts: u64, token: &str) -> SwitchRequest {
        SwitchRequest::new(1000, 1000, "poly", "/home/poly", from, to, true, ts, token)
    }

    #[test]
    fn switch_request_round_trips_and_bridges_ticket() {
        let r = req("poly", "plasma", 50_000, "tok-abc-123");
        let parsed = SwitchRequest::parse(&r.to_text()).unwrap();
        assert_eq!(parsed, r);
        assert_eq!(r.handoff_path(), "/run/poly/switch/uid-1000.handoff");
        let mut ticket = r.to_ticket();
        assert_eq!(ticket.redeem(60_000, "tok-abc-123"), Ok(("poly", "plasma")));
        assert_eq!(ticket.redeem(60_001, "tok-abc-123"), Err(TicketError::AlreadyConsumed));
    }

    #[test]
    fn switch_store_enforces_single_use_and_expiry() {
        let mut store = SwitchStore::new();
        assert_eq!(store.deposit(req("poly", "gnome", 100, "")), Err(SwitchError::EmptyToken));
        assert_eq!(store.deposit(req("poly", "gnome", 1_000, "good")).unwrap(), "/run/poly/switch/uid-1000.handoff");
        assert_eq!(store.consume(2_000, "wrong"), Err(SwitchError::Ticket(TicketError::InvalidToken)));
        // Invalid token does not consume the slot.
        assert!(store.peek().is_some());
        let consumed = store.consume(2_000, "good").unwrap();
        assert_eq!(consumed.target_desktop, "gnome");
        assert!(store.peek().is_none());
        assert_eq!(store.consume(2_001, "good"), Err(SwitchError::Ticket(TicketError::AlreadyConsumed)));

        // Expired token is purged on redemption attempt.
        store.deposit(req("poly", "plasma", 1_000, "old")).unwrap();
        assert_eq!(
            store.consume(1_000 + DEFAULT_SWITCH_TTL_NS + 1, "old"),
            Err(SwitchError::Ticket(TicketError::Expired))
        );
        assert!(store.peek().is_none());
    }

    #[test]
    fn coordinator_runs_full_quick_switch_lifecycle() {
        let reg = registry_with_all();
        let mut coord = SwitchCoordinator::new();
        let steps = coord
            .begin(req("poly", "gnome", 10_000, "sw-1"), &reg, vec!["firefox".into(), "term".into()], false)
            .unwrap();
        assert_eq!(coord.phase(), SwitchPhase::ClosingApps);
        assert!(steps.iter().any(|s| matches!(s, SwitchStep::SaveRestoreManifest { .. })));
        assert!(steps.iter().any(|s| matches!(s, SwitchStep::RequestAppClose { app_ids } if app_ids.len() == 2)));

        assert!(coord.app_closed("firefox").is_empty());
        assert_eq!(coord.phase(), SwitchPhase::ClosingApps);
        let ready_steps = coord.app_closed("term");
        assert_eq!(coord.phase(), SwitchPhase::HandoffReady);
        assert!(
            ready_steps
                .iter()
                .any(|s| matches!(s, SwitchStep::SyncSharedPrefs { desktop_id } if desktop_id == "gnome"))
        );
        assert!(ready_steps.iter().any(|s| matches!(s, SwitchStep::WriteHandoffToken { mode: 0o600, .. })));
        assert!(ready_steps.iter().any(|s| matches!(s, SwitchStep::DetachWin32kLink { keep_windows: true })));

        let (spec, finish_steps) = coord.complete_handoff(15_000, "sw-1", &reg, "7").unwrap();
        assert_eq!(coord.phase(), SwitchPhase::Complete);
        assert_eq!(spec.desktop_id, "gnome");
        assert_eq!(spec.argv, ["/usr/bin/gnome-session"]);
        assert!(spec.skip_password_once);
        assert!(spec.preserve_windows_apps);
        assert_eq!(spec.cgroup_path, "/user.slice/user-1000.slice/session-7.scope");
        assert!(spec.env.contains(&("XDG_SESSION_TYPE".into(), "wayland".into())));
        assert!(spec.env.contains(&("XDG_CURRENT_DESKTOP".into(), "GNOME".into())));
        assert!(spec.env.contains(&("DBUS_SESSION_BUS_ADDRESS".into(), "unix:path=/run/user/1000/bus".into())));
        assert!(spec.env.contains(&("XDG_RUNTIME_DIR".into(), "/run/user/1000".into())));
        assert!(
            finish_steps.iter().any(|s| matches!(s, SwitchStep::ReleaseDrmMaster { seat, vtnr: 1 } if seat == "seat0"))
        );
        assert!(finish_steps.iter().any(|s| matches!(s, SwitchStep::RemoveHandoffToken { .. })));
        assert!(finish_steps.iter().any(|s| matches!(s, SwitchStep::SpawnSession(_))));

        // Switching back to Poly includes `--desktop` and no foreign KDE/GTK env vars.
        let back = coord.begin(req("gnome", "poly", 20_000, "sw-2"), &reg, vec![], false).unwrap();
        assert_eq!(coord.phase(), SwitchPhase::HandoffReady);
        assert!(back.iter().any(|s| matches!(s, SwitchStep::WriteHandoffToken { .. })));
        let (poly_spec, _) = coord.complete_handoff(21_000, "sw-2", &reg, "8").unwrap();
        assert_eq!(poly_spec.argv, ["poly-compositor", "--desktop"]);
        assert!(poly_spec.env.contains(&("XDG_CURRENT_DESKTOP".into(), "Poly".into())));
        assert!(!poly_spec.env.iter().any(|(k, _)| k == "KDE_FULL_SESSION" || k == "GDK_BACKEND"));
    }

    #[test]
    fn coordinator_rejects_invalid_targets_and_supports_timeout_cancel() {
        let mut reg = SessionRegistry::with_builtins();
        let mut coord = SwitchCoordinator::new();
        assert_eq!(
            coord.begin(req("poly", "gnome", 10, "t"), &reg, vec![], false),
            Err(SwitchError::TargetNotInstalled)
        );
        assert_eq!(coord.begin(req("poly", "poly", 10, "t"), &reg, vec![], false), Err(SwitchError::SameDesktop));

        reg.load_entries(
            SessionKind::Wayland,
            &[("plasma.desktop", "[Desktop Entry]\nName=KDE Plasma\nExec=startplasma-wayland\nDesktopNames=KDE\n")],
        );
        coord.begin(req("poly", "plasma", 1_000, "t2"), &reg, vec!["stuck-app".into()], false).unwrap();
        assert_eq!(
            coord.check_timeout(1_000 + DEFAULT_LOGOUT_TIMEOUT_NS + 1, DEFAULT_LOGOUT_TIMEOUT_NS),
            Some(SwitchError::TimedOut)
        );
        let forced = coord.force_proceed().unwrap();
        assert_eq!(coord.phase(), SwitchPhase::HandoffReady);
        assert!(forced.iter().any(|s| matches!(s, SwitchStep::WriteHandoffToken { .. })));
        let cancelled = coord.cancel();
        assert_eq!(coord.phase(), SwitchPhase::Cancelled);
        assert!(cancelled.iter().any(|s| matches!(s, SwitchStep::RemoveHandoffToken { .. })));
    }
}
