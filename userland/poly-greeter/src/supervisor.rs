//! Desktop session supervisor for `poly-greeter`.
//!
//! Reads `/etc/passwd`, `/etc/shadow`, `/etc/poly/session.conf`, per-user
//! preferences under `/var/lib/poly/users/`, and
//! `/usr/share/wayland-sessions/*.desktop` through [`GreeterBackend`], checks
//! for a one-shot quick-switch handoff token at [`SWITCH_TOKEN_PATH`], syncs
//! shared user preferences via [`poly_session::prefs_sync`], and emits a
//! complete [`poly_session::switch::LaunchSpec`].

use crate::shadow::verify_user_password;
use crate::ui::GreeterForm;
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use poly_session::catalog::{DesktopEntryStatus, probe_catalog, registry_from_catalog};
use poly_session::chooser::{ChooserState, UserAccount};
use poly_session::config::{SYSTEM_SESSION_CONF, SystemSessionConfig, TicketError, UserSessionConfig};
use poly_session::login1::LoginSession;
use poly_session::prefs_sync::{
    ConfigFile, GNOME_DCONF_KEYFILE_REL, KDE_KWINRC_REL, KDE_KXKBRC_REL, KDE_PLASMA_LOCALERC_REL, POLY_SHELL_CONF_REL,
    SharedUserPrefs, SyncPlan, USER_LOCALE_CONF_REL, build_sync_plan,
};
use poly_session::session::{POLY_SESSION_ID, SessionDescriptor, SessionRegistry, WAYLAND_SESSIONS_DIR};
use poly_session::switch::{
    LaunchSpec, SwitchError, SwitchRequest, SwitchStore, build_launch_spec, build_session_env, target_launch_argv,
};
use poly_session::users::{GROUP_PATH, UserDatabase};

/// Default path of `/etc/passwd`.
pub const PASSWD_PATH: &str = "/etc/passwd";
/// Default path of `/etc/group`.
pub const DEFAULT_GROUP_PATH: &str = GROUP_PATH;
/// Default path of `/etc/shadow`.
pub const SHADOW_PATH: &str = "/etc/shadow";
/// Default path of the one-shot quick-switch handoff token file.
pub const SWITCH_TOKEN_PATH: &str = "/run/poly-switch.token";
/// Default seat assigned to local graphical sessions.
pub const DEFAULT_SEAT: &str = "seat0";
/// Default virtual terminal assigned to the graphical session.
pub const DEFAULT_VTNR: u32 = 1;

/// Why authenticating or launching a session failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GreeterError {
    /// No loginable user accounts were found in `/etc/passwd`.
    NoUsers,
    /// Selected user does not exist in `/etc/passwd`.
    UnknownUser(String),
    /// Password verification against `/etc/shadow` failed.
    InvalidCredentials,
    /// Selected desktop session is not installed or unavailable.
    SessionUnavailable(String),
    /// Quick-switch handoff token was missing, malformed, expired, invalid, or already consumed.
    SwitchRejected(SwitchError),
    /// Backend I/O failure while reading or writing session state.
    Io(String),
}

impl From<SwitchError> for GreeterError {
    fn from(err: SwitchError) -> Self {
        GreeterError::SwitchRejected(err)
    }
}

/// Abstract filesystem / environment interface used by [`GreeterSupervisor`].
///
/// Keeping all I/O behind this trait allows the full login, shadow verification,
/// quick-switch token consumption, and shared-prefs sync flow to run on both
/// Windows and Linux hosts in unit tests.
pub trait GreeterBackend {
    /// Read a UTF-8 file if it exists.
    fn read_file(&self, path: &str) -> Option<String>;
    /// Write a UTF-8 file with POSIX permission hint `mode` (e.g. `0o644`, `0o600`).
    fn write_file(&mut self, path: &str, content: &str, mode: u32) -> Result<(), String>;
    /// Delete a file if it exists.
    fn remove_file(&mut self, path: &str) -> Result<(), String>;
    /// List `(file_name, contents)` pairs for all `*.desktop` files in `dir`.
    fn read_desktop_dir(&self, dir: &str) -> Vec<(String, String)>;
    /// Monotonic timestamp in nanoseconds used to validate quick-switch TTLs.
    fn now_ns(&self) -> u64;
}

/// Resolved result returned when either quick-switch or interactive login succeeds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchOutcome {
    pub user: String,
    pub uid: u32,
    pub gid: u32,
    pub supplementary_gids: Vec<u32>,
    pub home: String,
    pub windows_profile: String,
    pub macos_home: String,
    pub launch_spec: LaunchSpec,
    pub sync_plan: SyncPlan,
    pub via_quick_switch: bool,
}

/// Core host-testable supervisor driving `poly-greeter`.
#[derive(Debug)]
pub struct GreeterSupervisor {
    pub form: GreeterForm,
    pub desktop_statuses: Vec<DesktopEntryStatus>,
    user_db: UserDatabase,
    shadow_text: String,
    consumed_tokens: BTreeSet<String>,
    seat: String,
    vtnr: u32,
}

impl GreeterSupervisor {
    /// Load system accounts, session catalog, config, and shadow entries from `backend`.
    pub fn load(backend: &dyn GreeterBackend) -> Self {
        let system_config =
            backend.read_file(SYSTEM_SESSION_CONF).map(|t| SystemSessionConfig::parse(&t)).unwrap_or_default();

        let raw_sessions = backend.read_desktop_dir(WAYLAND_SESSIONS_DIR);
        let session_refs: Vec<(&str, &str)> = raw_sessions.iter().map(|(n, c)| (n.as_str(), c.as_str())).collect();
        let desktop_statuses = probe_catalog(&session_refs);
        let registry = registry_from_catalog(&session_refs);

        let passwd_text = backend.read_file(PASSWD_PATH).unwrap_or_default();
        let group_text = backend.read_file(DEFAULT_GROUP_PATH).unwrap_or_default();
        let shadow_text = backend.read_file(SHADOW_PATH).unwrap_or_default();
        let user_db = UserDatabase::parse(&passwd_text, &group_text, &shadow_text);

        let mut user_prefs = Vec::new();
        for user in ChooserState::parse_passwd_users(&passwd_text, &[]) {
            let pref_path = UserSessionConfig::path_for(&user.name);
            if let Some(pref_text) = backend.read_file(&pref_path) {
                user_prefs.push((user.name, UserSessionConfig::parse(&pref_text)));
            }
        }
        let users = ChooserState::parse_passwd_users(&passwd_text, &user_prefs);

        let chooser = ChooserState::new(registry, system_config, users);
        let form = GreeterForm::new(chooser);

        Self {
            form,
            desktop_statuses,
            user_db,
            shadow_text,
            consumed_tokens: BTreeSet::new(),
            seat: String::from(DEFAULT_SEAT),
            vtnr: DEFAULT_VTNR,
        }
    }

    /// Override the seat and VT assigned to launched sessions.
    pub fn with_seat_vt(mut self, seat: impl Into<String>, vtnr: u32) -> Self {
        self.seat = seat.into();
        self.vtnr = vtnr;
        self
    }

    /// Access the discovered session registry.
    pub fn registry(&self) -> &SessionRegistry {
        &self.form.chooser.registry
    }

    /// Check [`SWITCH_TOKEN_PATH`] for a one-shot quick-switch handoff token.
    ///
    /// Returns:
    /// - `Ok(None)` when no switch token file is present (proceed to interactive login).
    /// - `Ok(Some(outcome))` when a valid, unexpired, unused token is consumed once;
    ///   the token file is deleted immediately, password auth is skipped once,
    ///   shared prefs are synced for the target desktop, and [`LaunchSpec`] is returned.
    /// - `Err(GreeterError::SwitchRejected(_))` when a token file exists but is
    ///   malformed, expired, invalid, or already used (stale file is always removed).
    pub fn try_quick_switch(
        &mut self,
        backend: &mut dyn GreeterBackend,
        expected_token: Option<&str>,
        login_session_id: &str,
    ) -> Result<Option<LaunchOutcome>, GreeterError> {
        let Some(raw_token_file) = backend.read_file(SWITCH_TOKEN_PATH) else {
            return Ok(None);
        };

        let req = match SwitchRequest::parse(&raw_token_file) {
            Ok(req) => req,
            Err(err) => {
                let _ = backend.remove_file(SWITCH_TOKEN_PATH);
                return Err(GreeterError::SwitchRejected(err));
            }
        };

        if req.token.is_empty() {
            let _ = backend.remove_file(SWITCH_TOKEN_PATH);
            return Err(GreeterError::SwitchRejected(SwitchError::EmptyToken));
        }

        if self.consumed_tokens.contains(&req.token) {
            let _ = backend.remove_file(SWITCH_TOKEN_PATH);
            return Err(GreeterError::SwitchRejected(SwitchError::Ticket(TicketError::AlreadyConsumed)));
        }

        let candidate = expected_token.unwrap_or(req.token.as_str());
        let mut store = SwitchStore::new();
        if let Err(err) = store.deposit(req.clone()) {
            let _ = backend.remove_file(SWITCH_TOKEN_PATH);
            return Err(GreeterError::SwitchRejected(err));
        }
        let consumed = match store.consume(backend.now_ns(), candidate) {
            Ok(r) => r,
            Err(err) => {
                // Always purge expired or rejected one-shot token files so they cannot linger.
                if matches!(err, SwitchError::Ticket(TicketError::Expired | TicketError::AlreadyConsumed)) {
                    let _ = backend.remove_file(SWITCH_TOKEN_PATH);
                }
                return Err(GreeterError::SwitchRejected(err));
            }
        };

        // Mark consumed and remove the tmpfs handoff file before launching.
        self.consumed_tokens.insert(consumed.token.clone());
        let _ = backend.remove_file(SWITCH_TOKEN_PATH);

        let user_idx = self
            .form
            .chooser
            .users
            .iter()
            .position(|u| u.name == consumed.user && u.uid == consumed.uid)
            .or_else(|| self.form.chooser.users.iter().position(|u| u.name == consumed.user))
            .ok_or_else(|| GreeterError::UnknownUser(consumed.user.clone()))?;

        let target_desc = self
            .form
            .chooser
            .registry
            .get(&consumed.target_desktop)
            .filter(|s| s.available)
            .cloned()
            .ok_or_else(|| GreeterError::SessionUnavailable(consumed.target_desktop.clone()))?;

        // Sync user's remembered session to the quick-switch target.
        self.form.chooser.select_user(user_idx);
        self.form.chooser.selected_session_id = target_desc.id.clone();
        let user_account = self.form.chooser.users[user_idx].clone();
        self.persist_last_session(backend, user_idx, &target_desc.id)?;

        // Sync shared settings (locale, keyboard layout, timezone, display scale).
        let sync_plan = sync_shared_prefs(backend, &user_account.home, &target_desc.id)?;

        // Build LaunchSpec directly via poly_session::switch (skip_password_once = true).
        let supplementary_gids = self.user_db.group_gids_for_user(&user_account.name);
        let mut launch_spec = build_launch_spec(&consumed, &target_desc, login_session_id);
        launch_spec.uid = user_account.uid;
        launch_spec.gid = user_account.gid;
        launch_spec.supplementary_gids = supplementary_gids.clone();
        merge_env_overrides(&mut launch_spec.env, &sync_plan.env_overrides);

        let windows_profile = format!("C:\\Users\\{}", user_account.name);
        let macos_home = format!("/Users/{}", user_account.name);
        Ok(Some(LaunchOutcome {
            user: user_account.name,
            uid: user_account.uid,
            gid: user_account.gid,
            supplementary_gids,
            home: user_account.home,
            windows_profile,
            macos_home,
            launch_spec,
            sync_plan,
            via_quick_switch: true,
        }))
    }

    /// Authenticate the currently selected user with the form's password buffer,
    /// sync shared user prefs, persist `last_session`, and build the [`LaunchSpec`].
    pub fn submit_interactive_login(
        &mut self,
        backend: &mut dyn GreeterBackend,
        login_session_id: &str,
    ) -> Result<LaunchOutcome, GreeterError> {
        let user_idx = self.form.chooser.selected_user;
        let user_account = self.form.chooser.users.get(user_idx).cloned().ok_or(GreeterError::NoUsers)?;
        let session_id = self.form.chooser.selected_session_id.clone();

        let target_desc = match self.form.chooser.registry.get(&session_id).filter(|s| s.available).cloned() {
            Some(desc) => desc,
            None => {
                self.form.chooser.error = Some(String::from("Selected desktop session is not installed"));
                return Err(GreeterError::SessionUnavailable(session_id));
            }
        };

        // Never launch a desktop session as root.
        if user_account.uid == 0 || user_account.gid == 0 {
            self.form.clear_password();
            return Err(GreeterError::InvalidCredentials);
        }

        let password_ok = verify_user_password(&self.shadow_text, &user_account.name, self.form.password());
        self.form.clear_password();

        if !password_ok {
            self.form.chooser.error = Some(String::from("Incorrect password. Please try again."));
            return Err(GreeterError::InvalidCredentials);
        }

        self.form.chooser.error = None;
        self.persist_last_session(backend, user_idx, &target_desc.id)?;

        // Sync shared settings into the target desktop configuration files.
        let sync_plan = sync_shared_prefs(backend, &user_account.home, &target_desc.id)?;

        let supplementary_gids = self.user_db.group_gids_for_user(&user_account.name);
        let mut launch_spec =
            build_interactive_launch_spec(&user_account, &target_desc, &self.seat, self.vtnr, login_session_id);
        launch_spec.supplementary_gids = supplementary_gids.clone();
        merge_env_overrides(&mut launch_spec.env, &sync_plan.env_overrides);

        self.form.status_message = Some(format!("Starting {}", target_desc.name));

        let windows_profile = format!("C:\\Users\\{}", user_account.name);
        let macos_home = format!("/Users/{}", user_account.name);
        Ok(LaunchOutcome {
            user: user_account.name,
            uid: user_account.uid,
            gid: user_account.gid,
            supplementary_gids,
            home: user_account.home,
            windows_profile,
            macos_home,
            launch_spec,
            sync_plan,
            via_quick_switch: false,
        })
    }

    fn persist_last_session(
        &mut self,
        backend: &mut dyn GreeterBackend,
        user_idx: usize,
        session_id: &str,
    ) -> Result<(), GreeterError> {
        let user = &mut self.form.chooser.users[user_idx];
        user.prefs.record_login(session_id);
        let pref_path = UserSessionConfig::path_for(&user.name);
        backend.write_file(&pref_path, &user.prefs.to_text(), 0o644).map_err(GreeterError::Io)
    }
}

/// Build a [`LaunchSpec`] for a normal password-authenticated login.
fn build_interactive_launch_spec(
    user: &UserAccount,
    desc: &SessionDescriptor,
    seat: &str,
    vtnr: u32,
    login_session_id: &str,
) -> LaunchSpec {
    let mut pseudo_req =
        SwitchRequest::new(user.uid, user.gid, &user.name, &user.home, &desc.id, &desc.id, false, 0, "");
    pseudo_req.seat = seat.to_string();
    pseudo_req.vtnr = vtnr;
    LaunchSpec {
        desktop_id: desc.id.clone(),
        uid: user.uid,
        gid: user.gid,
        supplementary_gids: Vec::new(),
        argv: target_launch_argv(desc),
        env: build_session_env(&pseudo_req, desc, login_session_id),
        seat: seat.to_string(),
        vtnr,
        cgroup_path: LoginSession::default_cgroup_path(user.uid, login_session_id),
        preserve_windows_apps: false,
        skip_password_once: false,
        teardown_from_session: None,
    }
}

/// Read shared prefs from `~/.config/poly/shell.conf` and write the translated
/// config files for `desktop_id` (`poly`, `gnome`, or `plasma`).
pub fn sync_shared_prefs(
    backend: &mut dyn GreeterBackend,
    home: &str,
    desktop_id: &str,
) -> Result<SyncPlan, GreeterError> {
    let h = home.trim_end_matches('/');
    let shell_path = format!("{h}/{POLY_SHELL_CONF_REL}");
    let prefs =
        backend.read_file(&shell_path).map(|text| SharedUserPrefs::from_poly_shell_conf(&text)).unwrap_or_default();

    let candidate_rels = [
        POLY_SHELL_CONF_REL,
        GNOME_DCONF_KEYFILE_REL,
        USER_LOCALE_CONF_REL,
        KDE_KXKBRC_REL,
        KDE_PLASMA_LOCALERC_REL,
        KDE_KWINRC_REL,
    ];
    let mut existing = Vec::new();
    for rel in candidate_rels {
        let path = format!("{h}/{rel}");
        if let Some(content) = backend.read_file(&path) {
            existing.push((path, content));
        }
    }

    let plan = build_sync_plan(desktop_id, h, &prefs, &existing);
    for ConfigFile { path, content } in &plan.files {
        backend.write_file(path, content, 0o644).map_err(GreeterError::Io)?;
    }
    Ok(plan)
}

fn merge_env_overrides(env: &mut Vec<(String, String)>, overrides: &[(String, String)]) {
    for (key, value) in overrides {
        if let Some((_, existing)) = env.iter_mut().find(|(k, _)| k == key) {
            *existing = value.clone();
        } else {
            env.push((key.clone(), value.clone()));
        }
    }
}

/// Hooks executed by [`execute_session_handoff`] when switching from
/// `poly-greeter` / Poly Desktop into a target desktop session (and reclaiming
/// the screen cleanly when that session exits on logout without rebooting).
pub trait SessionHandoffHooks {
    /// Release DRM master (`DRM_IOCTL_DROP_MASTER`) so the target compositor
    /// can claim `/dev/dri/card0`.
    fn drop_drm_master(&mut self) -> Result<(), String>;
    /// Release exclusive evdev grabs (`EVIOCGRAB(0)`).
    fn ungrab_input(&mut self) -> Result<(), String>;
    /// Spawn the target desktop compositor described by `spec`.
    fn spawn_session(&mut self, spec: &LaunchSpec) -> Result<(), String>;
    /// Start `poly-foreign-bridged` for a foreign Wayland session.
    fn spawn_bridge(&mut self, desktop_id: &str, home: &str) -> Result<(), String>;
    /// Block until the spawned desktop session exits (logout).
    fn wait_session_exit(&mut self) -> Result<(), String>;
    /// Stop `poly-foreign-bridged` after a foreign session exits.
    fn stop_bridge(&mut self) -> Result<(), String>;
    /// Reacquire DRM master (`DRM_IOCTL_SET_MASTER`) so `poly-greeter` regains
    /// the screen on logout.
    fn acquire_drm_master(&mut self) -> Result<(), String>;
    /// Reacquire exclusive evdev grabs (`EVIOCGRAB(1)`).
    fn regrab_input(&mut self) -> Result<(), String>;
}

/// Summary of one completed [`execute_session_handoff`] cycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffReport {
    pub desktop_id: String,
    pub foreign_session: bool,
    pub bridge_started: bool,
    pub drm_reacquired: bool,
    pub input_regrabbed: bool,
}

/// Execute the full `poly-greeter` handoff sequence:
///
/// 1. Drop DRM master and ungrab input devices.
/// 2. Spawn the target desktop session (`LaunchSpec`).
/// 3. For foreign sessions (`gnome`, `plasma`, ...), start
///    `poly-foreign-bridged` beside it so Windows/macOS windows, notifications,
///    and tray icons follow the user.
/// 4. Wait for the session to exit (logout), stopping the bridge if started.
/// 5. Reacquire DRM master and regrab input so `poly-greeter` returns cleanly
///    without rebooting.
pub fn execute_session_handoff(
    outcome: &LaunchOutcome,
    hooks: &mut dyn SessionHandoffHooks,
) -> Result<HandoffReport, GreeterError> {
    let desktop_id = outcome.launch_spec.desktop_id.clone();
    let foreign_session = desktop_id != POLY_SESSION_ID;

    hooks.drop_drm_master().map_err(GreeterError::Io)?;
    if let Err(err) = hooks.ungrab_input() {
        let _ = hooks.acquire_drm_master();
        return Err(GreeterError::Io(err));
    }

    let spawn_res = hooks.spawn_session(&outcome.launch_spec);
    if let Err(err) = spawn_res {
        let _ = hooks.acquire_drm_master();
        let _ = hooks.regrab_input();
        return Err(GreeterError::Io(err));
    }

    let mut bridge_started = false;
    if foreign_session {
        if let Err(err) = hooks.spawn_bridge(&desktop_id, &outcome.home) {
            let _ = hooks.wait_session_exit();
            let _ = hooks.acquire_drm_master();
            let _ = hooks.regrab_input();
            return Err(GreeterError::Io(err));
        }
        bridge_started = true;
    }

    let wait_res = hooks.wait_session_exit();
    if bridge_started {
        let _ = hooks.stop_bridge();
    }

    let acquire_res = hooks.acquire_drm_master();
    let regrab_res = hooks.regrab_input();

    wait_res.map_err(GreeterError::Io)?;
    acquire_res.map_err(GreeterError::Io)?;
    regrab_res.map_err(GreeterError::Io)?;

    Ok(HandoffReport { desktop_id, foreign_session, bridge_started, drm_reacquired: true, input_regrabbed: true })
}

/// In-memory [`GreeterBackend`] for deterministic host unit tests.
#[derive(Clone, Debug, Default)]
pub struct MemoryBackend {
    pub files: alloc::collections::BTreeMap<String, String>,
    pub writes: Vec<(String, String, u32)>,
    pub removals: Vec<String>,
    pub desktop_dirs: alloc::collections::BTreeMap<String, Vec<(String, String)>>,
    pub clock_ns: u64,
}

impl MemoryBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_file(&mut self, path: impl Into<String>, content: impl Into<String>) {
        self.files.insert(path.into(), content.into());
    }

    pub fn add_wayland_session(&mut self, file_name: impl Into<String>, content: impl Into<String>) {
        self.desktop_dirs.entry(WAYLAND_SESSIONS_DIR.to_string()).or_default().push((file_name.into(), content.into()));
    }
}

impl GreeterBackend for MemoryBackend {
    fn read_file(&self, path: &str) -> Option<String> {
        self.files.get(path).cloned()
    }

    fn write_file(&mut self, path: &str, content: &str, mode: u32) -> Result<(), String> {
        self.files.insert(path.to_string(), content.to_string());
        self.writes.push((path.to_string(), content.to_string(), mode));
        Ok(())
    }

    fn remove_file(&mut self, path: &str) -> Result<(), String> {
        self.files.remove(path);
        self.removals.push(path.to_string());
        Ok(())
    }

    fn read_desktop_dir(&self, dir: &str) -> Vec<(String, String)> {
        self.desktop_dirs.get(dir).cloned().unwrap_or_default()
    }

    fn now_ns(&self) -> u64 {
        self.clock_ns
    }
}
