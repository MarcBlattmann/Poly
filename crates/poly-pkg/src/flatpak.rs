//! Flatpak `.flatpakref`, `.flatpakrepo`, and `.flatpak` single-file bundle
//! inspection and install planning (ADR 0132).
//!
//! Written from the public Flatpak documentation (`flatpak-flatpakref(5)`,
//! `flatpak-flatpakrepo(5)`, `flatpak-metadata(5)`, and `flatpak-build-bundle(1)`).
//! Poly does not unpack Flatpak OSTree deltas itself: `flatpak` and
//! `bubblewrap` run unchanged via [`FlatpakInstallPlan`], with Flathub remote
//! setup and a human-readable sandbox / XDG portal permissions summary.

use crate::Error;
use crate::appimage;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Default Flatpak executable path.
pub const FLATPAK: &str = "/usr/bin/flatpak";
/// Default Flathub remote name.
pub const FLATHUB_REMOTE: &str = "flathub";
/// Default Flathub `.flatpakrepo` descriptor URL.
pub const FLATHUB_REPO_URL: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";

/// XDG desktop file ID prefix for Flatpak apps registered in Poly's launcher.
pub const ID_PREFIX: &str = "poly-flatpak-";
/// Desktop entry key storing the Flatpak application ID.
pub const APP_ID_KEY: &str = "X-Poly-Flatpak-Id";
/// Desktop entry key storing the Flatpak remote name.
pub const REMOTE_KEY: &str = "X-Poly-Flatpak-Remote";
/// Desktop entry key storing the Flatpak branch.
pub const BRANCH_KEY: &str = "X-Poly-Flatpak-Branch";

/// Which Flatpak descriptor or bundle format a file is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FlatpakKind {
    /// A `.flatpakref` INI descriptor (`[Flatpak Ref]`).
    #[default]
    Ref,
    /// A `.flatpakrepo` INI descriptor (`[Flatpak Repo]`).
    Repo,
    /// A `.flatpak` single-file bundle.
    Bundle,
}

impl FlatpakKind {
    /// Human-readable label for the installer's "Kind" row.
    pub fn kind_label(self) -> &'static str {
        match self {
            FlatpakKind::Ref => "Flatpak app (.flatpakref)",
            FlatpakKind::Repo => "Flatpak repository (.flatpakrepo)",
            FlatpakKind::Bundle => "Flatpak bundle (.flatpak)",
        }
    }

    /// Short badge text for the installer header.
    pub fn badge(self) -> &'static str {
        match self {
            FlatpakKind::Repo => "Flathub repo",
            FlatpakKind::Ref | FlatpakKind::Bundle => "Flatpak sandbox",
        }
    }
}

/// Parsed sandbox and desktop-portal permissions from a Flatpak `[Context]`
/// and `[Session Bus Policy]` metadata block.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlatpakPermissions {
    pub shared: Vec<String>,
    pub sockets: Vec<String>,
    pub devices: Vec<String>,
    pub filesystems: Vec<String>,
    pub bus_names: Vec<String>,
}

impl FlatpakPermissions {
    /// Concise human-readable summary shown in the confirmation view.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.shared.iter().any(|s| s == "network") {
            parts.push("network".to_string());
        }
        for sock in &self.sockets {
            match sock.as_str() {
                "wayland" => parts.push("Wayland display".to_string()),
                "x11" => parts.push("X11 display".to_string()),
                "pulseaudio" => parts.push("audio".to_string()),
                "session-bus" | "system-bus" => parts.push(sock.clone()),
                _ => parts.push(sock.clone()),
            }
        }
        if self.devices.iter().any(|d| d == "dri") {
            parts.push("GPU acceleration".to_string());
        } else if self.devices.iter().any(|d| d == "all") {
            parts.push("all devices".to_string());
        }
        for fs in &self.filesystems {
            if !fs.is_empty() {
                parts.push(format!("files: {fs}"));
            }
        }
        if !self.bus_names.is_empty() {
            let portals = self.bus_names.iter().any(|b| b.starts_with("org.freedesktop.portal."));
            if portals {
                parts.push("XDG portals".to_string());
            } else {
                parts.push(format!(
                    "{} D-Bus name{}",
                    self.bus_names.len(),
                    if self.bus_names.len() == 1 { "" } else { "s" }
                ));
            }
        }
        if parts.is_empty() { "Sandboxed (XDG portals)".to_string() } else { parts.join(", ") }
    }
}

/// Metadata extracted from a `.flatpakref`, `.flatpakrepo`, or `.flatpak` bundle.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlatpakInfo {
    pub kind: FlatpakKind,
    /// Application or runtime reverse-DNS ID (e.g. `org.mozilla.firefox`).
    pub app_id: String,
    /// Human-readable display title.
    pub title: String,
    /// Branch name (defaults to `"stable"`).
    pub branch: String,
    /// OSTree repository URL or `.flatpakrepo` URL.
    pub url: String,
    /// Optional `RuntimeRepo` URL pointing to a `.flatpakrepo`.
    pub runtime_repo: String,
    /// Suggested remote name (e.g. `flathub`).
    pub remote_name: String,
    /// True when `IsRuntime=true` or `[Runtime]` metadata.
    pub is_runtime: bool,
    /// Optional one-line summary/comment.
    pub comment: String,
    /// Optional homepage URL.
    pub homepage: String,
    /// Optional icon name or URL.
    pub icon: String,
    /// Runtime ref (for `.flatpak` bundles).
    pub runtime: String,
    /// Exec command inside the sandbox (for `.flatpak` bundles).
    pub command: String,
    /// Sandbox and portal permissions summary.
    pub permissions: FlatpakPermissions,
    /// Source file size in bytes.
    pub size: u64,
}

impl FlatpakInfo {
    /// Human-readable display name for the installer heading.
    pub fn display_name(&self) -> &str {
        if !self.title.is_empty() { &self.title } else { &self.app_id }
    }

    /// Short summary line shown under the heading.
    pub fn summary(&self) -> &str {
        if !self.comment.is_empty() {
            &self.comment
        } else if self.kind == FlatpakKind::Repo {
            "Adds a Flatpak software repository"
        } else if self.is_runtime {
            "Flatpak runtime environment"
        } else {
            "Sandboxed Linux app via Flatpak"
        }
    }

    /// Effective remote URL used when setting up the remote (`RuntimeRepo`, then
    /// `Url`, else Flathub).
    pub fn effective_repo_url(&self) -> &str {
        if !self.runtime_repo.is_empty() {
            &self.runtime_repo
        } else if self.kind == FlatpakKind::Repo && !self.url.is_empty() {
            &self.url
        } else {
            FLATHUB_REPO_URL
        }
    }

    /// Label for the installer's "Kind" row.
    pub fn kind_label(&self) -> &'static str {
        self.kind.kind_label()
    }
}

/// Complete sandboxed Flatpak install/run/uninstall command plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlatpakInstallPlan {
    pub app_id: String,
    pub remote_name: String,
    pub remote_url: String,
    pub needs_remote_setup: bool,
    pub remote_add_cmd: Vec<String>,
    pub install_cmd: Vec<String>,
    pub run_cmd: Vec<String>,
    pub uninstall_cmd: Vec<String>,
    pub sandbox_summary: String,
}

/// `flatpak remote-add --if-not-exists <remote> <url>`
pub fn remote_add_command(remote: &str, url: &str) -> Vec<String> {
    alloc::vec![
        FLATPAK.to_string(),
        "remote-add".to_string(),
        "--if-not-exists".to_string(),
        remote.to_string(),
        url.to_string(),
    ]
}

/// `flatpak install -y --from|--bundle -- <path>`
pub fn install_command(kind: FlatpakKind, path: &str, remote: &str) -> Vec<String> {
    match kind {
        FlatpakKind::Ref => alloc::vec![
            FLATPAK.to_string(),
            "install".to_string(),
            "-y".to_string(),
            "--from".to_string(),
            path.to_string(),
        ],
        FlatpakKind::Bundle => alloc::vec![
            FLATPAK.to_string(),
            "install".to_string(),
            "-y".to_string(),
            "--bundle".to_string(),
            path.to_string(),
        ],
        FlatpakKind::Repo => remote_add_command(remote, path),
    }
}

/// `flatpak run <app_id>`
pub fn run_command(app_id: &str) -> Vec<String> {
    alloc::vec![FLATPAK.to_string(), "run".to_string(), app_id.to_string()]
}

/// `flatpak uninstall -y <app_id>`
pub fn uninstall_command(app_id: &str) -> Vec<String> {
    alloc::vec![FLATPAK.to_string(), "uninstall".to_string(), "-y".to_string(), app_id.to_string()]
}

/// Build a [`FlatpakInstallPlan`] for `info` at `path`.
pub fn plan_install(path: &str, info: &FlatpakInfo) -> FlatpakInstallPlan {
    let remote = if info.remote_name.is_empty() { FLATHUB_REMOTE } else { info.remote_name.as_str() };
    let remote_url = info.effective_repo_url().to_string();
    let needs_remote_setup = info.kind == FlatpakKind::Ref || !info.runtime_repo.is_empty();
    let remote_add_cmd = remote_add_command(remote, &remote_url);
    let install_cmd = match info.kind {
        FlatpakKind::Repo => remote_add_command(remote, if !info.url.is_empty() { &info.url } else { &remote_url }),
        _ => install_command(info.kind, path, remote),
    };
    let run_cmd = if info.app_id.is_empty() { Vec::new() } else { run_command(&info.app_id) };
    let uninstall_cmd = if info.app_id.is_empty() { Vec::new() } else { uninstall_command(&info.app_id) };
    FlatpakInstallPlan {
        app_id: info.app_id.clone(),
        remote_name: remote.to_string(),
        remote_url,
        needs_remote_setup,
        remote_add_cmd,
        install_cmd,
        run_cmd,
        uninstall_cmd,
        sandbox_summary: info.permissions.summary(),
    }
}

/// Whether `id` is a safe reverse-DNS Flatpak app ID (no whitespace, slashes, or leading `-`).
pub fn is_app_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && id.contains('.')
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Whether `id` is a desktop file ID registered by Poly for a Flatpak app.
pub fn is_flatpak_id(id: &str) -> bool {
    id.strip_prefix(ID_PREFIX).and_then(|s| s.strip_suffix(".desktop")).is_some_and(appimage::is_slug)
}

/// The XDG desktop file ID for a Flatpak application ID.
pub fn desktop_id(app_id: &str) -> String {
    format!("{ID_PREFIX}{}.desktop", appimage::slug(app_id))
}

/// Read a key from the `[Desktop Entry]` group of a desktop file.
pub fn desktop_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    appimage::desktop_keys(text).into_iter().find(|(k, _)| *k == key).map(|(_, v)| v)
}

fn single_line(s: &str) -> String {
    s.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect()
}

/// Format an XDG `.desktop` launcher entry for an installed Flatpak app.
pub fn desktop_file(info: &FlatpakInfo) -> String {
    let mut out = String::from("[Desktop Entry]\nType=Application\n");
    out.push_str(&format!("Name={}\n", single_line(info.display_name())));
    if !info.comment.is_empty() {
        out.push_str(&format!("Comment={}\n", single_line(&info.comment)));
    }
    out.push_str(&format!("Exec={FLATPAK} run {}\n", single_line(&info.app_id)));
    if !info.icon.is_empty() && !info.icon.starts_with("http") {
        out.push_str(&format!("Icon={}\n", single_line(&info.icon)));
    }
    out.push_str("Categories=Utility;\n");
    out.push_str(&format!("{APP_ID_KEY}={}\n", single_line(&info.app_id)));
    let remote = if info.remote_name.is_empty() { FLATHUB_REMOTE } else { info.remote_name.as_str() };
    out.push_str(&format!("{REMOTE_KEY}={}\n", single_line(remote)));
    let branch = if info.branch.is_empty() { "stable" } else { info.branch.as_str() };
    out.push_str(&format!("{BRANCH_KEY}={}\n", single_line(branch)));
    out
}

/// Parse an INI keyfile into `(group_name, Vec<(key, value)>)`.
fn parse_ini(text: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut groups: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let mut cur_name: Option<String> = None;
    let mut cur_items: Vec<(String, String)> = Vec::new();

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if let Some(name) = cur_name.take() {
                groups.push((name, core::mem::take(&mut cur_items)));
            }
            cur_name = Some(rest.trim().to_string());
        } else if let Some((k, v)) = line.split_once('=')
            && cur_name.is_some()
        {
            cur_items.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    if let Some(name) = cur_name {
        groups.push((name, cur_items));
    }
    groups
}

fn find_group<'a>(groups: &'a [(String, Vec<(String, String)>)], name: &str) -> Option<&'a [(String, String)]> {
    groups.iter().find(|(g, _)| g == name).map(|(_, items)| items.as_slice())
}

fn group_val<'a>(items: &'a [(String, String)], key: &str) -> Option<&'a str> {
    items.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn split_list(val: &str) -> Vec<String> {
    val.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

fn derive_title(app_id: &str) -> String {
    app_id.rsplit('.').next().unwrap_or(app_id).to_string()
}

/// Parse a `.flatpakref` or `.flatpakrepo` INI descriptor.
pub fn parse_descriptor(text: &str, size: u64) -> Result<FlatpakInfo, Error> {
    let groups = parse_ini(text);
    if let Some(items) = find_group(&groups, "Flatpak Ref") {
        let app_id = group_val(items, "Name").unwrap_or("").trim().to_string();
        if app_id.is_empty() {
            return Err(Error::NoControl);
        }
        let title = group_val(items, "Title")
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| derive_title(&app_id));
        let branch = group_val(items, "Branch").filter(|s| !s.is_empty()).unwrap_or("stable").to_string();
        let url = group_val(items, "Url").unwrap_or("").to_string();
        let runtime_repo = group_val(items, "RuntimeRepo").unwrap_or("").to_string();
        let is_runtime = group_val(items, "IsRuntime").is_some_and(|v| v.eq_ignore_ascii_case("true"));
        let remote_name =
            group_val(items, "SuggestRemoteName").filter(|s| !s.is_empty()).unwrap_or(FLATHUB_REMOTE).to_string();
        let comment = group_val(items, "Comment").unwrap_or("").to_string();
        let homepage = group_val(items, "Homepage").unwrap_or("").to_string();
        let icon = group_val(items, "Icon").unwrap_or("").to_string();
        return Ok(FlatpakInfo {
            kind: FlatpakKind::Ref,
            app_id,
            title,
            branch,
            url,
            runtime_repo,
            remote_name,
            is_runtime,
            comment,
            homepage,
            icon,
            size,
            ..FlatpakInfo::default()
        });
    }
    if let Some(items) = find_group(&groups, "Flatpak Repo") {
        let url = group_val(items, "Url").unwrap_or("").to_string();
        if url.is_empty() {
            return Err(Error::NoControl);
        }
        let title = group_val(items, "Title").filter(|s| !s.is_empty()).unwrap_or("Flatpak Repository").to_string();
        let remote_name = title.to_ascii_lowercase().replace(' ', "-");
        let branch = group_val(items, "DefaultBranch").filter(|s| !s.is_empty()).unwrap_or("stable").to_string();
        let comment = group_val(items, "Comment").unwrap_or("").to_string();
        let homepage = group_val(items, "Homepage").unwrap_or("").to_string();
        let icon = group_val(items, "Icon").unwrap_or("").to_string();
        return Ok(FlatpakInfo {
            kind: FlatpakKind::Repo,
            app_id: String::new(),
            title,
            branch,
            url,
            remote_name: if remote_name.is_empty() { FLATHUB_REMOTE.to_string() } else { remote_name },
            comment,
            homepage,
            icon,
            size,
            ..FlatpakInfo::default()
        });
    }
    Err(Error::NotThisFormat)
}

/// Parse Flatpak bundle metadata text (the `[Application]`/`[Runtime]` keyfile
/// with optional `[Context]` and `[Session Bus Policy]` sections).
pub fn parse_bundle_metadata(text: &str, size: u64) -> Result<FlatpakInfo, Error> {
    let groups = parse_ini(text);
    let (items, is_runtime) = if let Some(app) = find_group(&groups, "Application") {
        (app, false)
    } else if let Some(rt) = find_group(&groups, "Runtime") {
        (rt, true)
    } else {
        return Err(Error::NoControl);
    };
    let app_id = group_val(items, "name").unwrap_or("").trim().to_string();
    if app_id.is_empty() {
        return Err(Error::NoControl);
    }
    let runtime = group_val(items, "runtime").unwrap_or("").to_string();
    let command = group_val(items, "command").unwrap_or("").to_string();
    let branch = runtime.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or("stable").to_string();

    let mut permissions = FlatpakPermissions::default();
    if let Some(ctx) = find_group(&groups, "Context") {
        if let Some(v) = group_val(ctx, "shared") {
            permissions.shared = split_list(v);
        }
        if let Some(v) = group_val(ctx, "sockets") {
            permissions.sockets = split_list(v);
        }
        if let Some(v) = group_val(ctx, "devices") {
            permissions.devices = split_list(v);
        }
        if let Some(v) = group_val(ctx, "filesystems") {
            permissions.filesystems = split_list(v);
        }
    }
    if let Some(bus) = find_group(&groups, "Session Bus Policy") {
        permissions.bus_names = bus.iter().map(|(k, _)| k.clone()).collect();
    }

    Ok(FlatpakInfo {
        kind: FlatpakKind::Bundle,
        title: derive_title(&app_id),
        app_id,
        branch,
        remote_name: "local-bundle".to_string(),
        is_runtime,
        runtime,
        command,
        permissions,
        size,
        ..FlatpakInfo::default()
    })
}

/// Inspect raw bytes of a `.flatpakref`, `.flatpakrepo`, or `.flatpak` bundle.
///
/// For binary `.flatpak` bundles (GVariant OSTree archives), scans safely for
/// an embedded `[Application]` or `[Runtime]` metadata keyfile. If none is
/// embedded in the slice, returns [`Error::NoControl`].
pub fn inspect(bytes: &[u8]) -> Result<FlatpakInfo, Error> {
    if bytes.is_empty() {
        return Err(Error::Truncated);
    }
    if let Ok(text) = core::str::from_utf8(bytes)
        && let Ok(info) = parse_descriptor(text, bytes.len() as u64)
    {
        return Ok(info);
    }
    if let Ok(text) = core::str::from_utf8(bytes)
        && let Ok(info) = parse_bundle_metadata(text, bytes.len() as u64)
    {
        return Ok(info);
    }
    // Scan bounded prefix for an embedded UTF-8 `[Application]` or `[Runtime]`
    // keyfile inside a binary `.flatpak` bundle.
    let scan = &bytes[..bytes.len().min(64 << 10)];
    for marker in [b"[Application]".as_slice(), b"[Runtime]".as_slice()] {
        if let Some(pos) = scan.windows(marker.len()).position(|w| w == marker) {
            let tail = &scan[pos..];
            let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
            if let Ok(meta) = core::str::from_utf8(&tail[..end])
                && let Ok(info) = parse_bundle_metadata(meta, bytes.len() as u64)
            {
                return Ok(info);
            }
        }
    }
    Err(Error::NotThisFormat)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_REF: &str = "\
# Flathub descriptor
[Flatpak Ref]
Title=Example Editor
Name=org.example.Editor
Branch=stable
Url=https://dl.flathub.org/repo/
RuntimeRepo=https://dl.flathub.org/repo/flathub.flatpakrepo
IsRuntime=false
SuggestRemoteName=flathub
Comment=Fast text editor
Homepage=https://example.org/editor
Icon=https://example.org/editor.png
";

    const SAMPLE_REPO: &str = "\
[Flatpak Repo]
Title=Flathub
Url=https://dl.flathub.org/repo/
DefaultBranch=stable
Comment=Central repository of Flatpak applications
Homepage=https://flathub.org/
";

    const SAMPLE_BUNDLE_META: &str = "\
[Application]
name=org.example.Player
runtime=org.freedesktop.Platform/x86_64/24.08
command=example-player

[Context]
shared=network;
sockets=wayland;pulseaudio;
devices=dri;
filesystems=xdg-download;

[Session Bus Policy]
org.freedesktop.portal.Desktop=talk
";

    #[test]
    fn parses_flatpakref_and_builds_flathub_plan() {
        let info = parse_descriptor(SAMPLE_REF, SAMPLE_REF.len() as u64).unwrap();
        assert_eq!(info.kind, FlatpakKind::Ref);
        assert_eq!(info.app_id, "org.example.Editor");
        assert_eq!(info.title, "Example Editor");
        assert_eq!(info.branch, "stable");
        assert_eq!(info.url, "https://dl.flathub.org/repo/");
        assert_eq!(info.runtime_repo, FLATHUB_REPO_URL);
        assert!(!info.is_runtime);
        assert_eq!(info.remote_name, "flathub");
        assert_eq!(info.comment, "Fast text editor");
        assert_eq!(info.homepage, "https://example.org/editor");
        assert_eq!(info.icon, "https://example.org/editor.png");

        let plan = plan_install("/home/poly/Downloads/editor.flatpakref", &info);
        assert!(plan.needs_remote_setup);
        assert_eq!(plan.remote_add_cmd, [FLATPAK, "remote-add", "--if-not-exists", "flathub", FLATHUB_REPO_URL]);
        assert_eq!(plan.install_cmd, [FLATPAK, "install", "-y", "--from", "/home/poly/Downloads/editor.flatpakref"]);
        assert_eq!(plan.run_cmd, [FLATPAK, "run", "org.example.Editor"]);
        assert_eq!(plan.uninstall_cmd, [FLATPAK, "uninstall", "-y", "org.example.Editor"]);
        assert_eq!(plan.sandbox_summary, "Sandboxed (XDG portals)");

        let entry = desktop_file(&info);
        let id = desktop_id(&info.app_id);
        assert!(is_flatpak_id(&id));
        assert_eq!(desktop_value(&entry, "Exec"), Some("/usr/bin/flatpak run org.example.Editor"));
        assert_eq!(desktop_value(&entry, APP_ID_KEY), Some("org.example.Editor"));
        assert_eq!(desktop_value(&entry, REMOTE_KEY), Some("flathub"));
        assert_eq!(desktop_value(&entry, BRANCH_KEY), Some("stable"));
        // HTTP icon URLs are omitted from desktop Entry Icon= lines.
        assert_eq!(desktop_value(&entry, "Icon"), None);
    }

    #[test]
    fn parses_flatpakrepo_and_bundle_metadata() {
        let repo = parse_descriptor(SAMPLE_REPO, SAMPLE_REPO.len() as u64).unwrap();
        assert_eq!(repo.kind, FlatpakKind::Repo);
        assert_eq!(repo.title, "Flathub");
        assert_eq!(repo.remote_name, "flathub");
        let repo_plan = plan_install("/tmp/flathub.flatpakrepo", &repo);
        assert_eq!(
            repo_plan.install_cmd,
            [FLATPAK, "remote-add", "--if-not-exists", "flathub", "https://dl.flathub.org/repo/"]
        );

        let bundle = parse_bundle_metadata(SAMPLE_BUNDLE_META, 4096).unwrap();
        assert_eq!(bundle.kind, FlatpakKind::Bundle);
        assert_eq!(bundle.app_id, "org.example.Player");
        assert_eq!(bundle.title, "Player");
        assert_eq!(bundle.runtime, "org.freedesktop.Platform/x86_64/24.08");
        assert_eq!(bundle.command, "example-player");
        assert_eq!(bundle.branch, "24.08");
        let summary = bundle.permissions.summary();
        assert!(summary.contains("network"), "{summary}");
        assert!(summary.contains("Wayland display"), "{summary}");
        assert!(summary.contains("audio"), "{summary}");
        assert!(summary.contains("GPU acceleration"), "{summary}");
        assert!(summary.contains("files: xdg-download"), "{summary}");
        assert!(summary.contains("XDG portals"), "{summary}");

        let bundle_plan = plan_install("/home/poly/Downloads/player.flatpak", &bundle);
        assert!(!bundle_plan.needs_remote_setup);
        assert_eq!(
            bundle_plan.install_cmd,
            [FLATPAK, "install", "-y", "--bundle", "/home/poly/Downloads/player.flatpak"]
        );

        // Embedded metadata inside a binary bundle wrapper is also detected.
        let mut raw = alloc::vec![0x00, 0x01, 0x02, 0xff, 0xfe];
        raw.extend_from_slice(SAMPLE_BUNDLE_META.as_bytes());
        raw.push(0);
        raw.extend_from_slice(&[0xaa; 32]);
        let scanned = inspect(&raw).unwrap();
        assert_eq!(scanned.app_id, "org.example.Player");
        assert_eq!(scanned.kind, FlatpakKind::Bundle);
    }

    #[test]
    fn rejects_invalid_and_empty_flatpak_inputs() {
        assert_eq!(inspect(b""), Err(Error::Truncated));
        assert_eq!(inspect(b"plain text file"), Err(Error::NotThisFormat));
        assert_eq!(parse_descriptor("[Flatpak Ref]\nTitle=NoId\n", 20), Err(Error::NoControl));
        assert_eq!(parse_descriptor("[Flatpak Repo]\nTitle=NoUrl\n", 20), Err(Error::NoControl));
        assert_eq!(parse_bundle_metadata("[Application]\ncommand=foo\n", 20), Err(Error::NoControl));
        assert!(is_app_id("org.example.App"));
        assert!(!is_app_id("not-an-id"));
        assert!(!is_app_id("-org.bad"));
    }
}
