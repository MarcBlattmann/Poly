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
    GNOME_SESSION_ID, PLASMA_SESSION_ID, POLY_SESSION_ID, SWAY_SESSION_ID, SessionDescriptor, SessionKind,
    SessionRegistry, Skip, WESTON_SESSION_ID, XFCE_SESSION_ID, parse_session_desktop,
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
    pub kind: SessionKind,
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
    PinnedPackage { name: "plasma-desktop", version: "6.3.*" },
    PinnedPackage { name: "plasma-workspace", version: "6.3.*" },
    PinnedPackage { name: "kwin-wayland", version: "6.3.*" },
    PinnedPackage { name: "qt6-svg-plugins", version: "6.8.*" },
    PinnedPackage { name: "dolphin", version: "25.*" },
    PinnedPackage { name: "ark", version: "25.*" },
    PinnedPackage { name: "unzip", version: "6.*" },
    PinnedPackage { name: "konsole", version: "25.*" },
    PinnedPackage { name: "xdg-desktop-portal-kde", version: "6.3.*" },
    PinnedPackage { name: "dbus-user-session", version: "1.16.*" },
];

/// Pinned Weston reference Wayland compositor package (Debian 13 trixie).
const WESTON_PACKAGES: &[PinnedPackage] = &[PinnedPackage { name: "weston", version: "14.*" }];

/// Pinned minimal Sway tiling Wayland compositor packages (Debian 13 trixie).
const SWAY_PACKAGES: &[PinnedPackage] = &[
    PinnedPackage { name: "sway", version: "1.10.*" },
    PinnedPackage { name: "foot", version: "1.20.*" },
    PinnedPackage { name: "wmenu", version: "0.1.*" },
];

/// Pinned minimal Xfce X11 desktop session packages (Debian 13 trixie).
const XFCE_PACKAGES: &[PinnedPackage] =
    &[PinnedPackage { name: "xfce4", version: "4.20.*" }, PinnedPackage { name: "xfce4-terminal", version: "1.1.*" }];

/// All declarative desktop environment definitions in canonical display order.
pub const DESKTOP_DEFINITIONS: &[DesktopDefinition] = &[
    DesktopDefinition {
        id: POLY_SESSION_ID,
        display_name: "Poly Desktop",
        description: "Poly's native desktop environment (default)",
        session_file: "/usr/share/wayland-sessions/poly.desktop",
        kind: SessionKind::Wayland,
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
        kind: SessionKind::Wayland,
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
        kind: SessionKind::Wayland,
        desktop_names: &["KDE"],
        exec: "/usr/bin/startplasma-wayland",
        try_exec: Some("/usr/bin/startplasma-wayland"),
        download_mb: 220,
        installed_mb: 710,
        removable: true,
        requires_network: true,
        packages: PLASMA_MINIMAL_PACKAGES,
    },
    DesktopDefinition {
        id: WESTON_SESSION_ID,
        display_name: "Weston",
        description: "Lightweight reference Wayland compositor (fast install)",
        session_file: "/usr/share/wayland-sessions/weston.desktop",
        kind: SessionKind::Wayland,
        desktop_names: &["Weston"],
        exec: "/usr/bin/weston",
        try_exec: Some("/usr/bin/weston"),
        download_mb: 15,
        installed_mb: 45,
        removable: true,
        requires_network: true,
        packages: WESTON_PACKAGES,
    },
    DesktopDefinition {
        id: SWAY_SESSION_ID,
        display_name: "Sway",
        description: "Lightweight tiling Wayland compositor (i3-compatible)",
        session_file: "/usr/share/wayland-sessions/sway.desktop",
        kind: SessionKind::Wayland,
        desktop_names: &["sway"],
        exec: "/usr/bin/sway",
        try_exec: Some("/usr/bin/sway"),
        download_mb: 25,
        installed_mb: 85,
        removable: true,
        requires_network: true,
        packages: SWAY_PACKAGES,
    },
    DesktopDefinition {
        id: XFCE_SESSION_ID,
        display_name: "Xfce",
        description: "Lightweight Xfce desktop session (X11)",
        session_file: "/usr/share/xsessions/xfce.desktop",
        kind: SessionKind::X11,
        desktop_names: &["XFCE"],
        exec: "/usr/bin/startxfce4",
        try_exec: Some("/usr/bin/startxfce4"),
        download_mb: 65,
        installed_mb: 220,
        removable: true,
        requires_network: true,
        packages: XFCE_PACKAGES,
    },
];

/// Alias emphasizing that each desktop definition is a pinned package set.
pub type DesktopPackageSet = DesktopDefinition;

/// Canonical IDs of the built-in browser choices.
pub const CHROMIUM_BROWSER_ID: &str = "chromium";
pub const FIREFOX_BROWSER_ID: &str = "firefox";
pub const CHROME_BROWSER_ID: &str = "chrome";

/// Declarative definition of a chooseable default browser package set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrowserPackageSet {
    pub id: &'static str,
    pub display_name: &'static str,
    pub description: &'static str,
    /// XDG desktop file ID written to `/etc/xdg/mimeapps.list`.
    pub desktop_entry: &'static str,
    pub download_mb: u32,
    pub installed_mb: u32,
    pub preinstalled: bool,
    pub removable: bool,
    pub requires_network: bool,
    /// Optional third-party apt repository URL (e.g. Google Chrome).
    pub apt_source: Option<&'static str>,
    pub packages: &'static [PinnedPackage],
}

/// Pinned Firefox ESR package (Debian 13 trixie).
const FIREFOX_PACKAGES: &[PinnedPackage] = &[PinnedPackage { name: "firefox-esr", version: "128.*" }];

/// Pinned Google Chrome package (Google Debian repo).
const CHROME_PACKAGES: &[PinnedPackage] = &[PinnedPackage { name: "google-chrome-stable", version: "131.*" }];

/// All declarative browser package sets in canonical display order (Chromium default first).
pub const BROWSER_DEFINITIONS: &[BrowserPackageSet] = &[
    BrowserPackageSet {
        id: CHROMIUM_BROWSER_ID,
        display_name: "Chromium",
        description: "Preinstalled default, ready offline.",
        desktop_entry: "chromium.desktop",
        download_mb: 0,
        installed_mb: 0,
        preinstalled: true,
        removable: false,
        requires_network: false,
        apt_source: None,
        packages: &[],
    },
    BrowserPackageSet {
        id: FIREFOX_BROWSER_ID,
        display_name: "Firefox",
        description: "Firefox ESR from Debian packages (~110 MB download).",
        desktop_entry: "firefox-esr.desktop",
        download_mb: 110,
        installed_mb: 420,
        preinstalled: false,
        removable: true,
        requires_network: true,
        apt_source: None,
        packages: FIREFOX_PACKAGES,
    },
    BrowserPackageSet {
        id: CHROME_BROWSER_ID,
        display_name: "Google Chrome",
        description: "Installed on request from Google (~153 MB download).",
        desktop_entry: "google-chrome.desktop",
        download_mb: 153,
        installed_mb: 380,
        preinstalled: false,
        removable: true,
        requires_network: true,
        apt_source: Some("https://dl.google.com/linux/chrome/deb/"),
        packages: CHROME_PACKAGES,
    },
];

/// Return all declarative browser package sets.
pub fn browser_definitions() -> &'static [BrowserPackageSet] {
    BROWSER_DEFINITIONS
}

/// Look up a browser package set by canonical ID.
pub fn find_browser_definition(id: &str) -> Option<&'static BrowserPackageSet> {
    BROWSER_DEFINITIONS.iter().find(|b| b.id == id)
}

/// Installed state of a browser package set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserState {
    Preinstalled,
    Installed,
    NotInstalled,
}

impl BrowserState {
    pub const fn is_usable(self) -> bool {
        matches!(self, BrowserState::Preinstalled | BrowserState::Installed)
    }
}

/// Where packages in a [`PackagePlan`] will be sourced from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageSource {
    /// Built into the base OS image (zero downloads).
    BuiltIn,
    /// Every required package is present in the offline install medium cache.
    OfflineCache { cached_packages: Vec<String> },
    /// Every required package must be downloaded over the network.
    Network,
    /// Some packages are cached offline and the rest must be downloaded.
    Mixed { cached: Vec<String>, download: Vec<String> },
}

/// Return all declarative desktop definitions.
pub fn desktop_definitions() -> &'static [DesktopDefinition] {
    DESKTOP_DEFINITIONS
}

/// Look up a desktop definition by canonical ID.
pub fn find_definition(id: &str) -> Option<&'static DesktopDefinition> {
    DESKTOP_DEFINITIONS.iter().find(|d| d.id == id)
}

/// Installed state of a desktop definition after probing session directories
/// and overlaying any live package operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopState {
    BuiltIn,
    Installed,
    NotInstalled,
    Installing { percent: Option<u8> },
    Removing,
    Broken,
}

impl DesktopState {
    pub const fn is_usable(self) -> bool {
        matches!(self, DesktopState::BuiltIn | DesktopState::Installed)
    }

    pub const fn is_busy(self) -> bool {
        matches!(self, DesktopState::Installing { .. } | DesktopState::Removing)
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
                Some((file_name, text)) => match validate_session_desktop(file_name, text, def.kind) {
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
    for &(name, text) in entries {
        let kind = if name.contains("xsessions/") {
            SessionKind::X11
        } else {
            DESKTOP_DEFINITIONS
                .iter()
                .find(|d| file_matches_desktop(name, d.id))
                .map_or(SessionKind::Wayland, |d| d.kind)
        };
        if validate_session_desktop(name, text, kind).is_ok() {
            reg.load_entries(kind, &[(name, text)]);
        }
    }
    reg
}

/// Kind of side-by-side package operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackagePlanKind {
    Install,
    Remove,
}

/// Actionable `apt-get` plan for installing or removing a desktop or browser package set.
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
    pub source: PackageSource,
    pub offline_ready: bool,
}

/// Errors returned when planning desktop or browser installation or removal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogError {
    UnknownDesktop,
    UnknownBrowser,
    CannotRemoveBuiltIn,
    AlreadyInstalled,
    NotInstalled,
    OperationInProgress,
}

/// Compute package source resolution against an offline install-medium package list.
fn resolve_source(packages: &[PinnedPackage], offline_cache: &[&str]) -> (PackageSource, bool) {
    if packages.is_empty() {
        return (PackageSource::BuiltIn, true);
    }
    let mut cached = Vec::new();
    let mut download = Vec::new();
    for pkg in packages {
        let pinned = alloc::format!("{}={}", pkg.name, pkg.version);
        if offline_cache.iter().any(|&c| c == pkg.name || c == pinned) {
            cached.push(pkg.name.to_string());
        } else {
            download.push(pkg.name.to_string());
        }
    }
    if download.is_empty() {
        (PackageSource::OfflineCache { cached_packages: cached }, true)
    } else if cached.is_empty() {
        (PackageSource::Network, false)
    } else {
        (PackageSource::Mixed { cached, download }, false)
    }
}

/// Generate a side-by-side install plan for `desktop_id`.
pub fn plan_install(desktop_id: &str, current_state: DesktopState) -> Result<PackagePlan, CatalogError> {
    plan_install_with_media(desktop_id, current_state, &[])
}

/// Generate a side-by-side install plan for `desktop_id`, checking `offline_cache`
/// for pinned Debian packages available on the install medium.
pub fn plan_install_with_media(
    desktop_id: &str,
    current_state: DesktopState,
    offline_cache: &[&str],
) -> Result<PackagePlan, CatalogError> {
    let def = find_definition(desktop_id).ok_or(CatalogError::UnknownDesktop)?;
    if current_state.is_busy() {
        return Err(CatalogError::OperationInProgress);
    }
    if current_state.is_usable() {
        return Err(CatalogError::AlreadyInstalled);
    }
    let packages: Vec<String> = def.packages.iter().map(|p| p.name.to_string()).collect();
    let (source, offline_ready) = resolve_source(def.packages, offline_cache);
    let mut apt_args = vec![
        String::from("apt-get"),
        String::from("install"),
        String::from("--no-install-recommends"),
        String::from("-y"),
    ];
    if offline_ready && !packages.is_empty() {
        apt_args.push(String::from("--no-download"));
    }
    apt_args.extend(packages.iter().cloned());
    let download_mb = if offline_ready { 0 } else { def.download_mb };
    Ok(PackagePlan {
        desktop_id: def.id,
        kind: PackagePlanKind::Install,
        packages,
        apt_args,
        post_remove_autoremove: false,
        download_mb,
        disk_delta_mb: def.installed_mb as i32,
        fallback_session_id: None,
        source,
        offline_ready,
    })
}

/// Generate a side-by-side removal plan for `desktop_id` (`apt-get remove --auto-remove -y`).
pub fn plan_remove(desktop_id: &str, current_state: DesktopState) -> Result<PackagePlan, CatalogError> {
    let def = find_definition(desktop_id).ok_or(CatalogError::UnknownDesktop)?;
    if !def.removable {
        return Err(CatalogError::CannotRemoveBuiltIn);
    }
    if current_state.is_busy() {
        return Err(CatalogError::OperationInProgress);
    }
    if current_state == DesktopState::NotInstalled {
        return Err(CatalogError::NotInstalled);
    }
    let packages: Vec<String> = def.packages.iter().map(|p| p.name.to_string()).collect();
    let mut apt_args =
        vec![String::from("apt-get"), String::from("remove"), String::from("--auto-remove"), String::from("-y")];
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
        source: PackageSource::BuiltIn,
        offline_ready: true,
    })
}

/// Generate an install plan for a browser package set, checking `offline_cache`.
pub fn plan_browser_install(
    browser_id: &str,
    current_state: BrowserState,
    offline_cache: &[&str],
) -> Result<PackagePlan, CatalogError> {
    let def = find_browser_definition(browser_id).ok_or(CatalogError::UnknownBrowser)?;
    if current_state.is_usable() {
        return Err(CatalogError::AlreadyInstalled);
    }
    let packages: Vec<String> = def.packages.iter().map(|p| p.name.to_string()).collect();
    let (source, offline_ready) = resolve_source(def.packages, offline_cache);
    let mut apt_args = vec![
        String::from("apt-get"),
        String::from("install"),
        String::from("--no-install-recommends"),
        String::from("-y"),
    ];
    if offline_ready && !packages.is_empty() {
        apt_args.push(String::from("--no-download"));
    }
    apt_args.extend(packages.iter().cloned());
    let download_mb = if offline_ready { 0 } else { def.download_mb };
    Ok(PackagePlan {
        desktop_id: def.id,
        kind: PackagePlanKind::Install,
        packages,
        apt_args,
        post_remove_autoremove: false,
        download_mb,
        disk_delta_mb: def.installed_mb as i32,
        fallback_session_id: None,
        source,
        offline_ready,
    })
}

/// Generate a removal plan for a browser package set (Chromium is protected as built-in).
pub fn plan_browser_remove(browser_id: &str, current_state: BrowserState) -> Result<PackagePlan, CatalogError> {
    let def = find_browser_definition(browser_id).ok_or(CatalogError::UnknownBrowser)?;
    if !def.removable {
        return Err(CatalogError::CannotRemoveBuiltIn);
    }
    if current_state == BrowserState::NotInstalled {
        return Err(CatalogError::NotInstalled);
    }
    let packages: Vec<String> = def.packages.iter().map(|p| p.name.to_string()).collect();
    let mut apt_args =
        vec![String::from("apt-get"), String::from("remove"), String::from("--auto-remove"), String::from("-y")];
    apt_args.extend(packages.iter().cloned());
    Ok(PackagePlan {
        desktop_id: def.id,
        kind: PackagePlanKind::Remove,
        packages,
        apt_args,
        post_remove_autoremove: true,
        download_mb: 0,
        disk_delta_mb: -(def.installed_mb as i32),
        fallback_session_id: Some(CHROMIUM_BROWSER_ID),
        source: PackageSource::BuiltIn,
        offline_ready: true,
    })
}

/// Generate `/etc/xdg/mimeapps.list` assigning `browser_id` as the default web browser.
pub fn generate_mimeapps_list(browser_id: &str) -> Result<String, CatalogError> {
    let def = find_browser_definition(browser_id).ok_or(CatalogError::UnknownBrowser)?;
    let entry = def.desktop_entry;
    Ok(alloc::format!(
        "[Default Applications]\n\
         x-scheme-handler/http={entry}\n\
         x-scheme-handler/https={entry}\n\
         text/html={entry}\n\
         application/xhtml+xml={entry}\n"
    ))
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
        XFCE_SESSION_ID => matches!(stem, "xfce" | "xfce4"),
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
        assert_eq!(statuses.len(), 6);
        assert_eq!(statuses[0].definition.id, "poly");
        assert_eq!(statuses[0].state, DesktopState::BuiltIn);
        assert_eq!(statuses[1].definition.id, "gnome");
        assert_eq!(statuses[1].state, DesktopState::Installed);
        assert_eq!(statuses[2].definition.id, "plasma");
        assert_eq!(statuses[2].state, DesktopState::Broken);
        assert_eq!(statuses[2].validation_error, Some(DesktopValidationError::BadExec));
        assert_eq!(statuses[3].definition.id, "weston");
        assert_eq!(statuses[3].state, DesktopState::NotInstalled);
        assert_eq!(statuses[3].definition.download_mb, 15);
        assert_eq!(statuses[4].definition.id, "sway");
        assert_eq!(statuses[4].state, DesktopState::NotInstalled);
        assert_eq!(statuses[5].definition.id, "xfce");
        assert_eq!(statuses[5].definition.kind, SessionKind::X11);
        assert_eq!(statuses[5].state, DesktopState::NotInstalled);

        let missing = probe_catalog(&[
            ("plasma.desktop", VALID_PLASMA),
            (
                "weston.desktop",
                "[Desktop Entry]\nName=Weston\nExec=/usr/bin/weston\nDesktopNames=Weston\nType=Application\n",
            ),
            (
                "xfce.desktop",
                "[Desktop Entry]\nName=Xfce\nExec=/usr/bin/startxfce4\nDesktopNames=XFCE\nType=Application\n",
            ),
        ]);
        assert_eq!(missing[1].state, DesktopState::NotInstalled);
        assert_eq!(missing[2].state, DesktopState::Installed);
        assert_eq!(missing[3].state, DesktopState::Installed);
        assert_eq!(missing[5].state, DesktopState::Installed);
        assert_eq!(missing[5].discovered.as_ref().unwrap().kind, SessionKind::X11);
    }

    #[test]
    fn install_and_remove_plans_guard_busy_state() {
        assert!(DesktopState::Installing { percent: Some(40) }.is_busy());
        assert!(DesktopState::Removing.is_busy());
        assert!(!DesktopState::Installed.is_busy());
        assert!(!DesktopState::Installing { percent: Some(40) }.is_usable());
        assert_eq!(
            plan_install("weston", DesktopState::Installing { percent: Some(40) }),
            Err(CatalogError::OperationInProgress)
        );
        assert_eq!(plan_remove("weston", DesktopState::Removing), Err(CatalogError::OperationInProgress));
        let weston = plan_install("weston", DesktopState::NotInstalled).unwrap();
        assert_eq!(weston.download_mb, 15);
        assert_eq!(weston.packages, ["weston"]);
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

        let install_plasma = plan_install("plasma", DesktopState::NotInstalled).unwrap();
        assert!(install_plasma.packages.contains(&String::from("ark")));
        assert!(install_plasma.packages.contains(&String::from("unzip")));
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

    #[test]
    fn browser_package_sets_and_offline_media_cache_plans() {
        assert_eq!(browser_definitions().len(), 3);
        assert!(find_browser_definition("chromium").unwrap().preinstalled);
        assert_eq!(
            plan_browser_install("chromium", BrowserState::Preinstalled, &[]),
            Err(CatalogError::AlreadyInstalled)
        );
        assert_eq!(plan_browser_remove("chromium", BrowserState::Preinstalled), Err(CatalogError::CannotRemoveBuiltIn));
        assert_eq!(plan_browser_install("unknown", BrowserState::NotInstalled, &[]), Err(CatalogError::UnknownBrowser));

        let ff_net = plan_browser_install("firefox", BrowserState::NotInstalled, &[]).unwrap();
        assert_eq!(ff_net.source, PackageSource::Network);
        assert!(!ff_net.offline_ready);
        assert_eq!(ff_net.download_mb, 110);
        assert!(ff_net.apt_args.contains(&String::from("--no-install-recommends")));

        let ff_offline = plan_browser_install("firefox", BrowserState::NotInstalled, &["firefox-esr"]).unwrap();
        assert!(ff_offline.offline_ready);
        assert_eq!(ff_offline.download_mb, 0);
        assert!(ff_offline.apt_args.contains(&String::from("--no-download")));

        let chrome_rm = plan_browser_remove("chrome", BrowserState::Installed).unwrap();
        assert!(chrome_rm.apt_args.contains(&String::from("--auto-remove")));
        assert_eq!(chrome_rm.fallback_session_id, Some("chromium"));

        let mime = generate_mimeapps_list("firefox").unwrap();
        assert!(mime.contains("x-scheme-handler/http=firefox-esr.desktop\n"));
        assert!(mime.contains("x-scheme-handler/https=firefox-esr.desktop\n"));

        // Mixed offline cache for GNOME desktop.
        let gnome_mixed =
            plan_install_with_media("gnome", DesktopState::NotInstalled, &["gnome-shell", "mutter"]).unwrap();
        assert!(!gnome_mixed.offline_ready);
        assert!(matches!(gnome_mixed.source, PackageSource::Mixed { .. }));

        // Full offline cache for GNOME desktop.
        let all_gnome: Vec<&str> = find_definition("gnome").unwrap().packages.iter().map(|p| p.name).collect();
        let gnome_offline = plan_install_with_media("gnome", DesktopState::NotInstalled, &all_gnome).unwrap();
        assert!(gnome_offline.offline_ready);
        assert_eq!(gnome_offline.download_mb, 0);
        assert!(gnome_offline.apt_args.contains(&String::from("--no-download")));
    }
}
