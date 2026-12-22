//! macOS `.pkg` (XAR/PBZX/cpio) and `.dmg` (UDIF/HFS+) package inspection,
//! XDG desktop launcher generation, install into `/Applications`, and
//! receipt-backed uninstall, powered by `poly-mac-pkg`.

use crate::Error;
use crate::appimage;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use poly_mac_pkg::install::{
    DEFAULT_APPLICATIONS_DIR, DEFAULT_LAUNCHERS_DIR, DEFAULT_RECEIPTS_DIR, InstallConfig, UninstallReport, install_dmg,
    install_pkg, uninstall_by_id,
};
pub use poly_mac_pkg::{ARM64_ONLY_MESSAGE, FsError, MacArch, TargetFs, inspect_macho_arch};
use poly_mac_pkg::{DmgArchive, LauncherEntry, Limits, MacAppMetadata, PkgPackage, parse_info_plist};

/// Default installation root for macOS `.app` bundles.
pub const APPLICATIONS_DIR: &str = DEFAULT_APPLICATIONS_DIR;
/// Default directory for Poly macOS package receipts.
pub const RECEIPTS_DIR: &str = DEFAULT_RECEIPTS_DIR;
/// Default directory for `poly-mac-pkg` `.launcher` descriptors.
pub const LAUNCHERS_DIR: &str = DEFAULT_LAUNCHERS_DIR;

/// The desktop file ID prefix of an installed macOS app.
pub const ID_PREFIX: &str = "poly-macos-";

/// Desktop entry key storing the `poly-mac-pkg` receipt package ID.
pub const PACKAGE_ID_KEY: &str = "X-Poly-Mac-Package-Id";
/// Desktop entry key storing the installed `.app` bundle path.
pub const BUNDLE_PATH_KEY: &str = "X-Poly-Mac-Bundle";
/// Desktop entry key storing the installed app version.
pub const VERSION_KEY: &str = "X-Poly-Mac-Version";
/// Desktop entry key storing the package format (`pkg` or `dmg`).
pub const KIND_KEY: &str = "X-Poly-Mac-Kind";
/// Desktop entry key storing the receipt file path.
pub const RECEIPT_KEY: &str = "X-Poly-Mac-Receipt";

/// Which macOS package container format a file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacKind {
    /// Flat installer package (`.pkg`, XAR container).
    Pkg,
    /// UDIF disk image (`.dmg`, trailing `koly` trailer).
    Dmg,
}

impl MacKind {
    /// Short identifier stored in desktop entries.
    pub fn as_str(self) -> &'static str {
        match self {
            MacKind::Pkg => "pkg",
            MacKind::Dmg => "dmg",
        }
    }

    /// Parse from a desktop entry value (`pkg` or `dmg`).
    pub fn parse(value: &str) -> Option<MacKind> {
        match value.trim() {
            "pkg" => Some(MacKind::Pkg),
            "dmg" => Some(MacKind::Dmg),
            _ => None,
        }
    }

    /// Display label for the installer window's facts row.
    pub fn kind_label(self) -> &'static str {
        match self {
            MacKind::Pkg => "macOS package (.pkg)",
            MacKind::Dmg => "macOS disk image (.dmg)",
        }
    }

    /// Display label for an installed app in the uninstall window.
    pub fn installed_label(self) -> &'static str {
        match self {
            MacKind::Pkg => "macOS app (.pkg)",
            MacKind::Dmg => "macOS app (.dmg)",
        }
    }
}

/// What the installer shows about a macOS `.pkg` or `.dmg` before installing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacPackageInfo {
    /// Whether the source file is a `.pkg` or `.dmg`.
    pub kind: MacKind,
    /// Display name from `Info.plist` (`CFBundleDisplayName` / `CFBundleName`)
    /// or `Distribution` title.
    pub name: String,
    /// Version string from `Info.plist` (`CFBundleShortVersionString` /
    /// `CFBundleVersion`) or `PackageInfo`.
    pub version: String,
    /// Primary bundle identifier (`CFBundleIdentifier`), or `package_id`.
    pub bundle_id: String,
    /// Receipt package identifier passed to `uninstall_by_id`.
    pub package_id: String,
    /// Bundle directory name (e.g. `"Demo.app"`).
    pub bundle_name: String,
    /// One-line summary shown under the heading.
    pub summary: String,
    /// Source archive file size in bytes.
    pub size: u64,
    /// Total uncompressed payload file size in bytes.
    pub installed_size: u64,
    /// Number of `.app` bundles found inside the package.
    pub app_count: usize,
    /// Primary bundle executable name, if declared.
    pub executable: Option<String>,
    /// Primary bundle icon file name, if declared.
    pub icon_file: Option<String>,
    /// Detected Mach-O CPU architecture of the primary `.app` executable.
    pub arch: MacArch,
}

impl MacPackageInfo {
    /// Label for the installer's "Kind" fact row.
    pub fn kind_label(&self) -> &'static str {
        self.kind.kind_label()
    }
}

/// Summary returned after installing a macOS `.pkg` or `.dmg`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacInstallOutcome {
    pub package_id: String,
    pub version: String,
    pub title: String,
    pub receipt_path: String,
    /// Created XDG launcher entries: `(desktop_id, display_name, icon_path)`.
    pub entries: Vec<(String, String, Option<String>)>,
}

/// Convert a `poly_mac_pkg::Error` into `poly_pkg::Error`.
pub fn map_error(err: poly_mac_pkg::Error) -> Error {
    match err {
        poly_mac_pkg::Error::Truncated(_) => Error::Truncated,
        poly_mac_pkg::Error::LimitExceeded(_) => Error::TooLarge,
        poly_mac_pkg::Error::UnsupportedFormat(_) => Error::Compression,
        poly_mac_pkg::Error::NotFound(_) => Error::NotThisFormat,
        poly_mac_pkg::Error::InvalidFormat(_)
        | poly_mac_pkg::Error::CorruptData(_)
        | poly_mac_pkg::Error::ChecksumMismatch(_)
        | poly_mac_pkg::Error::PathTraversal(_)
        | poly_mac_pkg::Error::Fs(_) => Error::Corrupt,
    }
}

/// Inspect a macOS `.pkg` or `.dmg` from its full raw bytes.
pub fn inspect(kind: MacKind, bytes: &[u8]) -> Result<MacPackageInfo, Error> {
    match kind {
        MacKind::Pkg => inspect_pkg(bytes),
        MacKind::Dmg => inspect_dmg(bytes),
    }
}

/// Inspect a flat macOS `.pkg` archive using `poly-mac-pkg`.
pub fn inspect_pkg(bytes: &[u8]) -> Result<MacPackageInfo, Error> {
    let pkg = PkgPackage::parse(bytes).map_err(map_error)?;
    let plan = pkg.build_install_plan(APPLICATIONS_DIR).map_err(map_error)?;
    if plan.apps.is_empty() {
        return Err(Error::Corrupt);
    }
    check_apps_arch(&plan.apps)?;
    let installed_size = total_entry_bytes(&plan.entries);
    Ok(info_from_plan(
        MacKind::Pkg,
        &plan.package_id,
        &plan.version,
        &plan.title,
        &plan.apps,
        bytes.len() as u64,
        installed_size,
    ))
}

/// Inspect a UDIF macOS `.dmg` image using `poly-mac-pkg`.
pub fn inspect_dmg(bytes: &[u8]) -> Result<MacPackageInfo, Error> {
    let limits = Limits::default();
    let dmg = DmgArchive::parse_with_limits(bytes, &limits).map_err(map_error)?;
    let plan = dmg.build_install_plan(APPLICATIONS_DIR, &limits).map_err(map_error)?;
    if plan.apps.is_empty() {
        return Err(Error::Corrupt);
    }
    check_apps_arch(&plan.apps)?;
    let installed_size = total_entry_bytes(&plan.entries);
    Ok(info_from_plan(
        MacKind::Dmg,
        &plan.package_id,
        &plan.version,
        &plan.title,
        &plan.apps,
        bytes.len() as u64,
        installed_size,
    ))
}

/// Inspect a standalone `.app` bundle directory from its `Contents/Info.plist`
/// and primary Mach-O executable header bytes.
pub fn inspect_app_bundle(
    bundle_dir_name: &str,
    plist_bytes: Option<&[u8]>,
    exe_head: Option<&[u8]>,
) -> Result<MacPackageInfo, Error> {
    let mut meta = match plist_bytes {
        Some(data) => parse_info_plist(data, bundle_dir_name).map_err(map_error)?,
        None => MacAppMetadata {
            bundle_name: bundle_dir_name.strip_suffix(".app").unwrap_or(bundle_dir_name).to_string(),
            bundle_dir_name: bundle_dir_name.to_string(),
            ..MacAppMetadata::default()
        },
    };
    if let Some(head) = exe_head {
        meta.arch = inspect_macho_arch(head);
    }
    if meta.arch == MacArch::Arm64Only {
        return Err(Error::Arm64OnlyMacApp);
    }
    let name = meta.label().to_string();
    let version = meta.version().unwrap_or_default().to_string();
    let bundle_id = if !meta.identifier.is_empty() { meta.identifier.clone() } else { bundle_dir_name.to_string() };
    Ok(MacPackageInfo {
        kind: MacKind::Dmg,
        name,
        version,
        bundle_id: bundle_id.clone(),
        package_id: bundle_id,
        bundle_name: meta.bundle_dir_name.clone(),
        summary: format!("macOS application bundle ({})", meta.arch.label()),
        size: 0,
        installed_size: 0,
        app_count: 1,
        executable: meta.executable,
        icon_file: meta.icon_file,
        arch: meta.arch,
    })
}

fn check_apps_arch(apps: &[MacAppMetadata]) -> Result<(), Error> {
    let has_arm64_only = apps.iter().any(|a| a.arch == MacArch::Arm64Only);
    let has_x86_64 = apps.iter().any(|a| a.arch.supports_x86_64());
    if has_arm64_only && !has_x86_64 {
        return Err(Error::Arm64OnlyMacApp);
    }
    Ok(())
}

fn total_entry_bytes(entries: &[poly_mac_pkg::PayloadEntry]) -> u64 {
    entries.iter().fold(0u64, |acc, e| acc.saturating_add(e.data.len() as u64))
}

fn info_from_plan(
    kind: MacKind,
    package_id: &str,
    version: &str,
    title: &str,
    apps: &[MacAppMetadata],
    size: u64,
    installed_size: u64,
) -> MacPackageInfo {
    let primary = &apps[0];
    let name = {
        let label = primary.label();
        if !label.is_empty() { label.to_string() } else { title.to_string() }
    };
    let ver = primary.version().filter(|v| !v.is_empty()).unwrap_or(version).to_string();
    let bundle_id = if !primary.identifier.is_empty() { primary.identifier.clone() } else { package_id.to_string() };
    let bundle_name = primary.bundle_dir_name.clone();
    let summary = if apps.len() > 1 {
        format!("Installs {} apps into {APPLICATIONS_DIR}", apps.len())
    } else if !bundle_name.is_empty() {
        format!("Installs {bundle_name} into {APPLICATIONS_DIR}")
    } else {
        format!("Installs {name} into {APPLICATIONS_DIR}")
    };
    MacPackageInfo {
        kind,
        name,
        version: ver,
        bundle_id,
        package_id: package_id.to_string(),
        bundle_name,
        summary,
        size,
        installed_size,
        app_count: apps.len(),
        executable: primary.executable.clone(),
        icon_file: primary.icon_file.clone(),
        arch: primary.arch,
    }
}

/// Whether `id` is a desktop file ID created for a macOS app.
pub fn is_mac_id(id: &str) -> bool {
    id.strip_prefix(ID_PREFIX).and_then(|s| s.strip_suffix(".desktop")).is_some_and(appimage::is_slug)
}

/// The XDG desktop file ID for a macOS app identifier or name.
pub fn desktop_id(identifier: &str) -> String {
    format!("{ID_PREFIX}{}.desktop", appimage::slug(identifier))
}

/// The path where `poly-mac-pkg` writes its receipt for `package_id`.
///
/// Mirrors the filename sanitization in `poly_mac_pkg::install`.
pub fn receipt_path(receipts_dir: &str, package_id: &str) -> String {
    let cleaned: String = package_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    let stem = if cleaned.is_empty() { "package" } else { &cleaned };
    format!("{}/{stem}.receipt", receipts_dir.trim_end_matches('/'))
}

/// Read a key from the `[Desktop Entry]` group of a desktop file.
pub fn desktop_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    appimage::desktop_keys(text).into_iter().find(|(k, _)| *k == key).map(|(_, v)| v)
}

/// Strip line breaks so untrusted `Info.plist` fields cannot inject extra
/// desktop entry keys.
fn single_line(s: &str) -> String {
    s.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect()
}

/// Format an XDG `.desktop` launcher entry for an installed macOS `.app` bundle.
pub fn desktop_file(launcher: &LauncherEntry, package_id: &str, kind: MacKind, receipt: &str) -> String {
    let mut out = String::from("[Desktop Entry]\nType=Application\n");
    out.push_str(&format!("Name={}\n", single_line(&launcher.name)));
    let exec = launcher.exec_path.as_deref().filter(|s| !s.is_empty()).unwrap_or(&launcher.bundle_path);
    out.push_str(&format!("Exec={}\n", single_line(exec)));
    if let Some(icon) = launcher.icon_path.as_deref().filter(|s| !s.is_empty()) {
        out.push_str(&format!("Icon={}\n", single_line(icon)));
    }
    out.push_str("Categories=Utility;\n");
    out.push_str(&format!("{PACKAGE_ID_KEY}={}\n", single_line(package_id)));
    out.push_str(&format!("{BUNDLE_PATH_KEY}={}\n", single_line(&launcher.bundle_path)));
    if let Some(ver) = launcher.version.as_deref().filter(|s| !s.is_empty()) {
        out.push_str(&format!("{VERSION_KEY}={}\n", single_line(ver)));
    }
    out.push_str(&format!("{KIND_KEY}={}\n", kind.as_str()));
    out.push_str(&format!("{RECEIPT_KEY}={}\n", single_line(receipt)));
    out
}

/// Default [`InstallConfig`] targeting `/Applications`, `/Library/Receipts/poly`,
/// and `/Applications/.poly-launchers`.
pub fn default_config() -> InstallConfig {
    InstallConfig::default()
}

/// Install a macOS `.pkg` or `.dmg` onto `fs` using `poly-mac-pkg`, then write
/// XDG `.desktop` launcher entries into `<data_home>/applications/`.
pub fn install_package(
    fs: &mut dyn TargetFs,
    kind: MacKind,
    bytes: &[u8],
    data_home: &str,
    config: &InstallConfig,
) -> Result<MacInstallOutcome, String> {
    let result = match kind {
        MacKind::Pkg => install_pkg(fs, bytes, config),
        MacKind::Dmg => install_dmg(fs, bytes, config),
    }
    .map_err(|e| e.to_string())?;

    let apps_dir = appimage::applications_dir(data_home);
    fs.create_dir_all(&apps_dir).map_err(|e| format!("{apps_dir}: {e:?}"))?;

    let mut entries = Vec::with_capacity(result.plan.launchers.len());
    for launcher in &result.plan.launchers {
        let id = desktop_id(&launcher.identifier);
        let dpath = format!("{apps_dir}/{id}");
        let content = desktop_file(launcher, &result.plan.package_id, kind, &result.receipt.receipt_path);
        fs.write_file(&dpath, content.as_bytes(), 0o644).map_err(|e| format!("{dpath}: {e:?}"))?;
        entries.push((id, launcher.name.clone(), launcher.icon_path.clone()));
    }

    Ok(MacInstallOutcome {
        package_id: result.plan.package_id,
        version: result.plan.version,
        title: result.plan.title,
        receipt_path: result.receipt.receipt_path,
        entries,
    })
}

/// Uninstall a macOS package by `package_id` via `poly_mac_pkg::install::uninstall_by_id`
/// and remove its XDG `.desktop` entries from `<data_home>/applications/`.
pub fn uninstall_package(
    fs: &mut dyn TargetFs,
    package_id: &str,
    desktop_ids: &[String],
    data_home: &str,
    receipts_dir: &str,
) -> Result<UninstallReport, String> {
    let report = uninstall_by_id(fs, package_id, receipts_dir).map_err(|e| e.to_string())?;
    let apps_dir = appimage::applications_dir(data_home);
    for id in desktop_ids {
        if !is_mac_id(id) {
            continue;
        }
        let dpath = format!("{apps_dir}/{id}");
        match fs.remove_file(&dpath) {
            Ok(()) | Err(FsError::NotFound) => {}
            Err(e) => return Err(format!("{dpath}: {e:?}")),
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests;
