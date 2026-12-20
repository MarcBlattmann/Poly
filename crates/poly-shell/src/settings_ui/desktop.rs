//! Desktop session state and `poly-session` hooks for Settings -> Desktop.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use poly_session::catalog::{
    CatalogError, DesktopEntryStatus, DesktopState, PackagePlan, desktop_definitions, plan_install, plan_remove,
    probe_catalog,
};
use poly_session::session::{POLY_SESSION_ID, SessionKind, SessionRegistry};
use poly_session::switch::{SwitchError, SwitchRequest};

/// One row displayed on the Settings -> Desktop page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopRow {
    pub id: String,
    pub name: String,
    pub description: String,
    pub state: DesktopState,
    pub active: bool,
    pub download_mb: u32,
    pub installed_mb: u32,
    pub removable: bool,
}

impl DesktopRow {
    pub fn from_status(status: &DesktopEntryStatus, active_desktop: &str) -> DesktopRow {
        let def = status.definition;
        DesktopRow {
            id: def.id.to_string(),
            name: def.display_name.to_string(),
            description: def.description.to_string(),
            state: status.state,
            active: def.id == active_desktop,
            download_mb: def.download_mb,
            installed_mb: def.installed_mb,
            removable: def.removable,
        }
    }

    pub fn is_usable(&self) -> bool {
        self.state.is_usable()
    }

    pub fn subtitle(&self) -> String {
        match (self.state, self.active) {
            (DesktopState::BuiltIn, true) => String::from("Default · Active session"),
            (DesktopState::BuiltIn, false) => String::from("Default · Installed"),
            (DesktopState::Installed, true) => String::from("Installed · Active session"),
            (DesktopState::Installed, false) => String::from("Installed side-by-side"),
            (DesktopState::NotInstalled, _) => {
                format!("Not installed · ~{} MB download, ~{} MB disk", self.download_mb, self.installed_mb)
            }
            (DesktopState::Broken, _) => String::from("Session entry failed validation"),
        }
    }
}

/// View state backing Settings -> Desktop (installed desktops, active session,
/// install/remove action planning, and quick-switch handoff requests).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopSettingsState {
    pub active_desktop: String,
    pub desktops: Vec<DesktopRow>,
    pub preserve_windows_apps: bool,
    pub pending_switch: Option<SwitchRequest>,
    pub status_message: Option<String>,
}

impl Default for DesktopSettingsState {
    fn default() -> Self {
        let desktops = desktop_definitions()
            .iter()
            .map(|def| DesktopRow {
                id: def.id.to_string(),
                name: def.display_name.to_string(),
                description: def.description.to_string(),
                state: if def.removable { DesktopState::NotInstalled } else { DesktopState::BuiltIn },
                active: def.id == POLY_SESSION_ID,
                download_mb: def.download_mb,
                installed_mb: def.installed_mb,
                removable: def.removable,
            })
            .collect();
        DesktopSettingsState {
            active_desktop: String::from(POLY_SESSION_ID),
            desktops,
            preserve_windows_apps: true,
            pending_switch: None,
            status_message: None,
        }
    }
}

impl DesktopSettingsState {
    /// Build desktop settings state from probed `/usr/share/wayland-sessions/*.desktop` contents.
    pub fn with_probed_sessions(active_desktop: &str, entries: &[(&str, &str)]) -> Self {
        let statuses = probe_catalog(entries);
        let desktops = statuses.iter().map(|s| DesktopRow::from_status(s, active_desktop)).collect();
        DesktopSettingsState {
            active_desktop: active_desktop.to_string(),
            desktops,
            preserve_windows_apps: true,
            pending_switch: None,
            status_message: None,
        }
    }

    /// Look up a desktop row by ID.
    pub fn row(&self, desktop_id: &str) -> Option<&DesktopRow> {
        self.desktops.iter().find(|d| d.id == desktop_id)
    }

    /// Mark which desktop is currently active.
    pub fn set_active(&mut self, desktop_id: &str) {
        self.active_desktop = desktop_id.to_string();
        for d in &mut self.desktops {
            d.active = d.id == desktop_id;
        }
    }

    /// Whether the user can click "Switch now" on `desktop_id`.
    pub fn can_switch_to(&self, desktop_id: &str) -> bool {
        self.row(desktop_id).is_some_and(|d| d.is_usable() && !d.active)
    }

    /// Build a [`SwitchRequest`] via `poly-session` and record it as pending.
    #[allow(clippy::too_many_arguments)]
    pub fn request_switch_now(
        &mut self,
        uid: u32,
        gid: u32,
        user: &str,
        home: &str,
        target_desktop: &str,
        timestamp_ns: u64,
        token: &str,
    ) -> Result<SwitchRequest, SwitchError> {
        let Some(row) = self.row(target_desktop) else {
            return Err(SwitchError::TargetNotInstalled);
        };
        if !row.is_usable() {
            return Err(SwitchError::TargetNotInstalled);
        }
        if row.active || target_desktop == self.active_desktop {
            return Err(SwitchError::SameDesktop);
        }
        if token.is_empty() {
            return Err(SwitchError::EmptyToken);
        }
        let target_name = row.name.clone();
        let req = SwitchRequest::new(
            uid,
            gid,
            user,
            home,
            &self.active_desktop,
            target_desktop,
            self.preserve_windows_apps,
            timestamp_ns,
            token,
        );
        self.pending_switch = Some(req.clone());
        self.status_message = Some(format!("Switching to {target_name}…"));
        Ok(req)
    }

    /// Plan an install or remove action for `desktop_id` via `poly-session::catalog`.
    pub fn plan_package_action(&self, desktop_id: &str, install: bool) -> Result<PackagePlan, CatalogError> {
        let state = self.row(desktop_id).map(|d| d.state).ok_or(CatalogError::UnknownDesktop)?;
        if install { plan_install(desktop_id, state) } else { plan_remove(desktop_id, state) }
    }

    /// Build a [`SessionRegistry`] matching this UI state's installed desktops.
    pub fn to_registry(&self) -> SessionRegistry {
        let mut reg = SessionRegistry::with_builtins();
        let entries: Vec<(&str, &str)> = self
            .desktops
            .iter()
            .filter(|d| d.state == DesktopState::Installed)
            .filter_map(|d| match d.id.as_str() {
                "gnome" => Some((
                    "gnome.desktop",
                    "[Desktop Entry]\nName=GNOME\nExec=/usr/bin/gnome-session\nDesktopNames=GNOME\n",
                )),
                "plasma" => Some((
                    "plasma.desktop",
                    "[Desktop Entry]\nName=KDE Plasma\nExec=/usr/bin/startplasma-wayland\nDesktopNames=KDE\n",
                )),
                _ => None,
            })
            .collect();
        reg.load_entries(SessionKind::Wayland, &entries);
        reg
    }
}
