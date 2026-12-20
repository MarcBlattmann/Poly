//! Declarative desktop package-set catalog and side-by-side install manager.
//!
//! Aligns with `docs/desktop-sessions-plan.md` §4.1 & §6.2:
//! - **Poly Desktop** (built-in default, always installed, cannot be removed)
//! - **GNOME** minimal session (side-by-side Debian 13 package set)
//! - **KDE Plasma** minimal session (side-by-side Debian 13 package set)
//!
//! Desktops remain installed side by side and are never reinstalled to switch.

use crate::config::{SystemSessionConfig, UserSessionConfig};
use crate::session::{
    GNOME_SESSION_ID, PLASMA_SESSION_ID, POLY_SESSION_ID, SessionDescriptor, SessionKind, SessionRegistry, Skip,
    parse_session_desktop,
};
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// One pinned Debian package belonging to a desktop session set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinnedPackage {
    pub name: &'static str,
    pub version: &'static str,
}

/// Declarative definition of a chooseable desktop environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopDefinition {
    pub id: &'static str,
    pub display_name: &'static str,
    pub description: &'static str,
    pub session_file: &'static str,
    pub desktop_names: &'static [&'static str],
    pub exec: &'static str,
    pub try_exec: Option<&'static str>,
    /// Extra download size on top of the base disk (MB, see `docs/desktop-sessions-plan.md` §6.2).
    pub download_mb: u32,
    /// Extra installed size on top of the base disk (MB).
    pub installed_mb: u32,
    pub removable: bool,
    pub requires_network: bool,
    pub packages: &'static [PinnedPackage],
}

/// Pinned minimal GNOME Wayland session packages (Debian 13 trixie).
const GNOME_MINIMAL_PACKAGES: &[PinnedPackage] = &[
    PinnedPackage { name: "gnome-shell", version: "48.*" },
    PinnedPackage { name: "gnome-session", version: "48.*" },
    PinnedPackage { name: "mutter", version: "48.*" },
    PinnedPackage { name: "nautilus", version: "48.*" },
    PinnedPackage { name: "gnome-terminal", version: "3.56.*" },
    PinnedPackage { name: "xdg-desktop-portal-gnome", version: "48.*" },
    PinnedPackage { name: "dbus-user-session", version: "1.16.*" },
];

/// Pinned minimal KDE Plasma Wayland session packages (Debian 13 trixie).
const PLASMA_MINIMAL_PACKAGES: &[PinnedPackage] = &[
    PinnedPackage { name: "plasma-workspace", version: "6.3.*" },
    PinnedPackage { name: "kwin-wayland", version: "6.3.*" },
    PinnedPackage { name: "dolphin", version: "25.*" },
    PinnedPackage { name: "konsole", version: "25.*" },
    PinnedPackage { name: "xdg-desktop-portal-kde", version: "6.3.*" },
    PinnedPackage { name: "dbus-user-session", version: "1.16.*" },
];

/// All declarative desktop environment definitions in canonical display order.
pub const DESKTOP_DEFINITIONS: &[DesktopDefinition] = &[
    DesktopDefinition {
        id: POLY_SESSION_ID,
        display_name: "Poly Desktop",
        description: "Poly's native desktop environment (default)",
        session_file: "/usr/share/wayland-sessions/poly.desktop",
        desktop_names: &["Poly"],
        exec: "poly-compositor --desktop",
        try_exec: None,
        download_mb: 0,
        installed_mb: 0,
        removable: false,
        requires_network: false,
        packages: &[],
    },
    DesktopDefinition {
        id: GNOME_SESSION_ID,
        display_name: "GNOME",
        description: "Minimal GNOME Wayland session (side-by-side)",
        session_file: "/usr/share/wayland-sessions/gnome.desktop",
        desktop_names: &["GNOME"],
        exec: "/usr/bin/gnome-session",
        try_exec: Some("/usr/bin/gnome-session"),
        download_mb: 90,
        installed_mb: 350,
        removable: true,
        requires_network: true,
        packages: GNOME_MINIMAL_PACKAGES,
    },
    DesktopDefinition {
        id: PLASMA_SESSION_ID,
        display_name: "KDE Plasma",
        description: "Minimal KDE Plasma Wayland session (side-by-side)",
        session_file: "/usr/share/wayland-sessions/plasma.desktop",
        desktop_names: &["KDE"],
        exec: "/usr/bin/startplasma-wayland",
        try_exec: Some("/usr/bin/startplasma-wayland"),
        download_mb: 220,
        installed_mb: 710,
        removable: true,
        requires_network: true,
        packages: PLASMA_MINIMAL_PACKAGES,
    },
];

/// Return all declarative desktop definitions.
pub fn desktop_definitions() -> &'static [DesktopDefinition] {
    DESKTOP_DEFINITIONS
}

/// Look up a desktop definition by canonical ID.
pub fn find_definition(id: &str) -> Option<&'static DesktopDefinition> {
    DESKTOP_DEFINITIONS.iter().find(|d| d.id == id)
}

/// Installed state of a desktop definition after probing `/usr/share/wayland-sessions/`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopState {
    BuiltIn,
    Installed,
    NotInstalled,
    Broken,
}

impl DesktopState {
    pub const fn is_usable(self) -> bool {
        matches!(self, DesktopState::BuiltIn | DesktopState::Installed)
    }
}

/// Why a Wayland session `.desktop` file failed strict validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopValidationError {
    MissingDesktopEntryHeader,
    NotAnApplication,
    Hidden,
    BadExec,
    MissingDesktopNames,
    EmptyExecutable,
}

/// Validate a `.desktop` file from `/usr/share/wayland-sessions/`.
pub fn validate_session_desktop(
    file_name: &str,
    text: &str,
    kind: SessionKind,
) -> Result<SessionDescriptor, DesktopValidationError> {
    let desc = parse_session_desktop(file_name, text, kind).map_err(|skip| match skip {
        Skip::Incomplete => DesktopValidationError::MissingDesktopEntryHeader,
        Skip::NotAnApplication => DesktopValidationError::NotAnApplication,
        Skip::Hidden => DesktopValidationError::Hidden,
        Skip::BadExec => DesktopValidationError::BadExec,
    })?;
    if desc.exec.first().is_none_or(|e| e.trim().is_empty()) {
        return Err(DesktopValidationError::EmptyExecutable);
    }
    if desc.desktop_names.is_empty() {
        return Err(DesktopValidationError::MissingDesktopNames);
    }
    Ok(desc)
}

/// Result of probing one catalog desktop against discovered `.desktop` files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopEntryStatus {
    pub definition: &'static DesktopDefinition,
    pub state: DesktopState,
    pub validation_error: Option<DesktopValidationError>,
    pub discovered: Option<SessionDescriptor>,
}

/// Probe `/usr/share/wayland-sessions/*.desktop` contents against the catalog.
pub fn probe_catalog(entries: &[(&str, &str)]) -> Vec<DesktopEntryStatus> {
    DESKTOP_DEFINITIONS
        .iter()
        .map(|def| {
            if !def.removable {
                return DesktopEntryStatus {
                    definition: def,
                    state: DesktopState::BuiltIn,
                    validation_error: None,
                    discovered: Some(SessionDescriptor::poly_desktop()),
                };
            }
            let matched = entries.iter().find(|(file_name, _)| file_matches_desktop(file_name, def.id));
            match matched {
                None => DesktopEntryStatus {
                    definition: def,
                    state: DesktopState::NotInstalled,
                    validation_error: None,
                    discovered: None,
                },
                Some((file_name, text)) => match validate_session_desktop(file_name, text, SessionKind::Wayland) {
                    Ok(mut desc) => {
                        desc.builtin = true;
                        DesktopEntryStatus {
                            definition: def,
                            state: DesktopState::Installed,
                            validation_error: None,
                            discovered: Some(desc),
                        }
                    }
                    Err(err) => DesktopEntryStatus {
                        definition: def,
                        state: DesktopState::Broken,
                        validation_error: Some(err),
                        discovered: None,
                    },
                },
            }
        })
        .collect()
}

/// Build a [`SessionRegistry`] synchronized with probed catalog statuses.
pub fn registry_from_catalog(entries: &[(&str, &str)]) -> SessionRegistry {
    let mut reg = SessionRegistry::with_builtins();
    let valid_entries: Vec<(&str, &str)> = entries
        .iter()
        .copied()
        .filter(|(name, text)| validate_session_desktop(name, text, SessionKind::Wayland).is_ok())
        .collect();
    reg.load_entries(SessionKind::Wayland, &valid_entries);
    reg
}

/// Kind of side-by-side package operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackagePlanKind {
    Install,
    Remove,
}

/// Actionable `apt-get` plan for installing or removing a desktop side by side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackagePlan {
    pub desktop_id: &'static str,
    pub kind: PackagePlanKind,
    pub packages: Vec<String>,
    pub apt_args: Vec<String>,
    pub post_remove_autoremove: bool,
    pub download_mb: u32,
    pub disk_delta_mb: i32,
    pub fallback_session_id: Option<&'static str>,
}

/// Errors returned when planning desktop installation or removal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogError {
    UnknownDesktop,
    CannotRemoveBuiltIn,
    AlreadyInstalled,
    NotInstalled,
}

/// Generate a side-by-side install plan for `desktop_id`.
pub fn plan_install(desktop_id: &str, current_state: DesktopState) -> Result<PackagePlan, CatalogError> {
    let def = find_definition(desktop_id).ok_or(CatalogError::UnknownDesktop)?;
    if current_state.is_usable() {
        return Err(CatalogError::AlreadyInstalled);
    }
    let packages: Vec<String> = def.packages.iter().map(|p| p.name.to_string()).collect();
    let mut apt_args = vec![
        String::from("apt-get"),
        String::from("install"),
        String::from("--no-install-recommends"),
        String::from("-y"),
    ];
    apt_args.extend(packages.iter().cloned());
    Ok(PackagePlan {
        desktop_id: def.id,
        kind: PackagePlanKind::Install,
        packages,
        apt_args,
        post_remove_autoremove: false,
        download_mb: def.download_mb,
        disk_delta_mb: def.installed_mb as i32,
        fallback_session_id: None,
    })
}

/// Generate a side-by-side removal plan for `desktop_id` (plus `autoremove`).
pub fn plan_remove(desktop_id: &str, current_state: DesktopState) -> Result<PackagePlan, CatalogError> {
    let def = find_definition(desktop_id).ok_or(CatalogError::UnknownDesktop)?;
    if !def.removable {
        return Err(CatalogError::CannotRemoveBuiltIn);
    }
    if current_state == DesktopState::NotInstalled {
        return Err(CatalogError::NotInstalled);
    }
    let packages: Vec<String> = def.packages.iter().map(|p| p.name.to_string()).collect();
    let mut apt_args = vec![String::from("apt-get"), String::from("remove"), String::from("-y")];
    apt_args.extend(packages.iter().cloned());
    Ok(PackagePlan {
        desktop_id: def.id,
        kind: PackagePlanKind::Remove,
        packages,
        apt_args,
        post_remove_autoremove: true,
        download_mb: 0,
        disk_delta_mb: -(def.installed_mb as i32),
        fallback_session_id: Some(POLY_SESSION_ID),
    })
}

/// If a removed desktop was the user's last session or the system default,
/// fall back cleanly to Poly Desktop (`docs/desktop-sessions-plan.md` §6.3).
pub fn fallback_after_removal(
    removed_id: &str,
    user_prefs: &mut UserSessionConfig,
    system_cfg: &mut SystemSessionConfig,
) {
    if user_prefs.last_session.as_deref() == Some(removed_id) {
        user_prefs.last_session = Some(String::from(POLY_SESSION_ID));
    }
    if user_prefs.switch_target.as_deref() == Some(removed_id) {
        user_prefs.switch_target = None;
    }
    if system_cfg.default_session == removed_id {
        system_cfg.default_session = String::from(POLY_SESSION_ID);
    }
}

fn file_matches_desktop(file_name: &str, desktop_id: &str) -> bool {
    let base = file_name.rsplit('/').next().unwrap_or(file_name);
    let stem = base.strip_suffix(".desktop").unwrap_or(base);
    match desktop_id {
        GNOME_SESSION_ID => matches!(stem, "gnome" | "gnome-wayland"),
        PLASMA_SESSION_ID => matches!(stem, "plasma" | "plasmawayland"),
        other => stem == other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_GNOME: &str =
        "[Desktop Entry]\nName=GNOME\nExec=/usr/bin/gnome-session\nDesktopNames=GNOME\nType=Application\n";
    const VALID_PLASMA: &str =
        "[Desktop Entry]\nName=KDE Plasma\nExec=/usr/bin/startplasma-wayland\nDesktopNames=KDE\nType=Application\n";
    const BROKEN_PLASMA: &str = "[Desktop Entry]\nName=Broken\nExec=\"unterminated\n";

    #[test]
    fn probe_detects_builtin_installed_missing_and_broken_desktops() {
        let statuses = probe_catalog(&[("gnome-wayland.desktop", VALID_GNOME), ("plasma.desktop", BROKEN_PLASMA)]);
        assert_eq!(statuses.len(), 3);
        assert_eq!(statuses[0].definition.id, "poly");
        assert_eq!(statuses[0].state, DesktopState::BuiltIn);
        assert_eq!(statuses[1].definition.id, "gnome");
        assert_eq!(statuses[1].state, DesktopState::Installed);
        assert_eq!(statuses[2].definition.id, "plasma");
        assert_eq!(statuses[2].state, DesktopState::Broken);
        assert_eq!(statuses[2].validation_error, Some(DesktopValidationError::BadExec));

        let missing = probe_catalog(&[("plasma.desktop", VALID_PLASMA)]);
        assert_eq!(missing[1].state, DesktopState::NotInstalled);
        assert_eq!(missing[2].state, DesktopState::Installed);
    }

    #[test]
    fn install_and_remove_plans_guard_builtin_and_compute_deltas() {
        assert_eq!(plan_install("poly", DesktopState::BuiltIn), Err(CatalogError::AlreadyInstalled));
        assert_eq!(plan_remove("poly", DesktopState::BuiltIn), Err(CatalogError::CannotRemoveBuiltIn));
        assert_eq!(plan_install("unknown", DesktopState::NotInstalled), Err(CatalogError::UnknownDesktop));

        let install_gnome = plan_install("gnome", DesktopState::NotInstalled).unwrap();
        assert_eq!(install_gnome.kind, PackagePlanKind::Install);
        assert!(install_gnome.apt_args.contains(&String::from("--no-install-recommends")));
        assert!(install_gnome.packages.contains(&String::from("gnome-shell")));
        assert_eq!(install_gnome.download_mb, 90);
        assert_eq!(install_gnome.disk_delta_mb, 350);

        let remove_plasma = plan_remove("plasma", DesktopState::Installed).unwrap();
        assert_eq!(remove_plasma.kind, PackagePlanKind::Remove);
        assert!(remove_plasma.post_remove_autoremove);
        assert_eq!(remove_plasma.disk_delta_mb, -710);
        assert_eq!(remove_plasma.fallback_session_id, Some("poly"));
    }

    #[test]
    fn fallback_after_removal_resets_user_and_system_default_to_poly() {
        let mut user = UserSessionConfig {
            last_session: Some("plasma".into()),
            switch_target: Some("plasma".into()),
            extra: Vec::new(),
        };
        let mut sys = SystemSessionConfig { default_session: "plasma".into(), extra: Vec::new() };
        fallback_after_removal("plasma", &mut user, &mut sys);
        assert_eq!(user.last_session.as_deref(), Some("poly"));
        assert_eq!(user.switch_target, None);
        assert_eq!(sys.default_session, "poly");
    }

    #[test]
    fn registry_from_catalog_skips_invalid_desktop_files() {
        let reg = registry_from_catalog(&[("gnome.desktop", VALID_GNOME), ("plasma.desktop", BROKEN_PLASMA)]);
        assert!(reg.get("poly").unwrap().available);
        assert!(reg.get("gnome").unwrap().available);
        assert!(!reg.get("plasma").unwrap().available);
    }
}
