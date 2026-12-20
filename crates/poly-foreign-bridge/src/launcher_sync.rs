//! FreeDesktop `.desktop` launcher and MIME file-association sync (Phase 12).
//!
//! Generates spec-compliant XDG Desktop Entry Specification 1.5 files under
//! `~/.local/share/applications/` for installed Windows (`.exe`/`.lnk`) and
//! macOS (`.app`) apps so they appear directly in GNOME Overview and
//! KDE Plasma Kickoff, and registers Poly's universal package opener
//! (`poly-open.desktop` + `mimeapps.list`) for `.deb`, `.rpm`, `.AppImage`,
//! `.exe`, `.msi`, `.dmg`, and `.pkg` files in Nautilus and Dolphin.
//!
//! Sources (public specifications only): freedesktop.org Desktop Entry
//! Specification 1.5 and XDG MIME Applications Specification 1.0.

use crate::wayland_bridge::AppWorld;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// Filename prefix for generated Windows application desktop entries.
pub const APP_PREFIX_WIN: &str = "poly-win-";
/// Filename prefix for generated macOS application desktop entries.
pub const APP_PREFIX_MAC: &str = "poly-mac-";
/// Desktop file ID for Poly's universal package opener.
pub const INSTALLER_DESKTOP_ID: &str = "poly-open.desktop";
/// Default runner binary for Windows `.exe` / `.lnk` launcher entries.
pub const DEFAULT_WIN_RUNNER: &str = "poly-run-win";
/// Default runner binary for macOS `.app` launcher entries.
pub const DEFAULT_MAC_RUNNER: &str = "poly-run-mac";
/// Default binary for Poly's universal package installer/opener.
pub const DEFAULT_INSTALLER_BIN: &str = "poly-installer-app";

/// Maximum length of the slug portion in generated `.desktop` filenames.
const MAX_SLUG_LEN: usize = 64;

/// MIME types handled by Poly's universal package opener (`poly-open.desktop`).
pub const INSTALLER_MIME_TYPES: &[&str] = &[
    // .deb
    "application/vnd.debian.binary-package",
    // .rpm
    "application/x-rpm",
    // .AppImage
    "application/x-iso9660-appimage",
    "application/vnd.appimage",
    // .exe
    "application/x-ms-dos-executable",
    "application/x-msdownload",
    "application/vnd.microsoft.portable-executable",
    // .msi
    "application/x-msi",
    // .dmg
    "application/x-apple-diskimage",
    // .pkg
    "application/x-newton-compatible-pkg",
    "application/x-apple-installer-package",
];

/// Return the canonical MIME type for a supported package or executable extension.
/// Accepts either a full path/filename (`"setup.MSI"`) or a bare extension (`"deb"`, `".AppImage"`).
pub fn mime_for_extension(path_or_ext: &str) -> Option<&'static str> {
    let trimmed = path_or_ext.trim();
    let ext = match trimmed.rsplit_once('.') {
        Some((_, suffix)) => suffix,
        None => trimmed,
    };
    match ext.to_ascii_lowercase().as_str() {
        "deb" => Some("application/vnd.debian.binary-package"),
        "rpm" => Some("application/x-rpm"),
        "appimage" => Some("application/x-iso9660-appimage"),
        "exe" => Some("application/x-ms-dos-executable"),
        "msi" => Some("application/x-msi"),
        "dmg" => Some("application/x-apple-diskimage"),
        "pkg" => Some("application/x-newton-compatible-pkg"),
        _ => None,
    }
}

/// Metadata for a Windows (`.exe`/`.lnk`) or macOS (`.app`) launcher entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopAppEntry {
    pub world: AppWorld,
    /// Stable application identifier used to derive the `.desktop` filename.
    pub id: String,
    pub name: String,
    pub comment: Option<String>,
    /// Target executable path (`.exe`, `.lnk`, or `.app` bundle path).
    pub target_path: String,
    /// Extra command-line arguments passed after `target_path`.
    pub args: Vec<String>,
    pub icon: Option<String>,
    pub categories: Vec<String>,
    pub mime_types: Vec<String>,
    pub terminal: bool,
    pub startup_wm_class: Option<String>,
    pub no_display: bool,
    /// Override runner executable (defaults to `poly-run-win` / `poly-run-mac`).
    pub runner_bin: Option<String>,
}

impl DesktopAppEntry {
    pub fn windows(id: impl Into<String>, name: impl Into<String>, target_path: impl Into<String>) -> Self {
        Self {
            world: AppWorld::Windows,
            id: id.into(),
            name: name.into(),
            comment: None,
            target_path: target_path.into(),
            args: Vec::new(),
            icon: None,
            categories: vec!["Utility".into()],
            mime_types: Vec::new(),
            terminal: false,
            startup_wm_class: None,
            no_display: false,
            runner_bin: None,
        }
    }

    pub fn macos(id: impl Into<String>, name: impl Into<String>, target_path: impl Into<String>) -> Self {
        Self {
            world: AppWorld::MacOs,
            id: id.into(),
            name: name.into(),
            comment: None,
            target_path: target_path.into(),
            args: Vec::new(),
            icon: None,
            categories: vec!["Utility".into()],
            mime_types: Vec::new(),
            terminal: false,
            startup_wm_class: None,
            no_display: false,
            runner_bin: None,
        }
    }

    /// Generated desktop filename (`poly-win-<slug>.desktop` or `poly-mac-<slug>.desktop`).
    pub fn desktop_filename(&self) -> String {
        let prefix = match self.world {
            AppWorld::Windows => APP_PREFIX_WIN,
            AppWorld::MacOs => APP_PREFIX_MAC,
        };
        format!("{prefix}{}.desktop", slugify(&self.id))
    }

    fn effective_runner(&self) -> &str {
        if let Some(bin) = &self.runner_bin {
            return bin.as_str();
        }
        match self.world {
            AppWorld::Windows => DEFAULT_WIN_RUNNER,
            AppWorld::MacOs => DEFAULT_MAC_RUNNER,
        }
    }
}

/// Convert an arbitrary identifier into a safe lowercase ASCII filename slug.
pub fn slugify(input: &str) -> String {
    let mut out = String::new();
    let mut last_dash = true; // suppresses leading dashes
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= MAX_SLUG_LEN {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { "app".into() } else { out }
}

/// Escape a `string` / `localestring` value per XDG Desktop Entry Specification 1.5:
/// `\`, `\n`, `\r`, `\t`, and leading space (`\s`).
pub fn escape_desktop_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for (idx, ch) in value.chars().enumerate() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ' ' if idx == 0 => out.push_str("\\s"),
            c => out.push(c),
        }
    }
    out
}

/// Escape and quote a single argument for the `Exec=` key per XDG Desktop Entry
/// Specification 1.5 ("The Exec key"):
/// - Literal `%` is doubled to `%%` so it is not treated as a field code.
/// - Arguments containing whitespace or reserved characters are double-quoted,
///   escaping `"`, `` ` ``, `$`, and `\` inside quotes.
pub fn escape_exec_arg(arg: &str) -> String {
    let percent_escaped = arg.replace('%', "%%");
    let needs_quoting = percent_escaped.is_empty()
        || percent_escaped.chars().any(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\'' | '\\' | '>' | '<' | '~' | '|' | '&' | ';' | '$' | '*' | '?' | '#' | '(' | ')' | '`'
                )
        });
    if !needs_quoting {
        return percent_escaped;
    }
    let mut out = String::with_capacity(percent_escaped.len() + 2);
    out.push('"');
    for ch in percent_escaped.chars() {
        match ch {
            '"' | '`' | '$' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Join a user home directory with `.local/share/applications/<filename>`.
pub fn desktop_entry_path(home: &str, filename: &str) -> String {
    let h = home.trim_end_matches('/');
    format!("{h}/.local/share/applications/{filename}")
}

/// Render a Windows or macOS application's `.desktop` entry.
/// Returns `(filename, contents)`.
pub fn render_app_desktop_file(entry: &DesktopAppEntry) -> (String, String) {
    let filename = entry.desktop_filename();
    let mut exec_parts = Vec::with_capacity(entry.args.len() + 2);
    exec_parts.push(escape_exec_arg(entry.effective_runner()));
    exec_parts.push(escape_exec_arg(&entry.target_path));
    for arg in &entry.args {
        exec_parts.push(escape_exec_arg(arg));
    }
    let exec_line = exec_parts.join(" ");

    let mut out = String::new();
    out.push_str("[Desktop Entry]\n");
    out.push_str("Version=1.5\n");
    out.push_str("Type=Application\n");
    out.push_str(&format!("Name={}\n", escape_desktop_string(&entry.name)));
    if let Some(comment) = &entry.comment
        && !comment.is_empty()
    {
        out.push_str(&format!("Comment={}\n", escape_desktop_string(comment)));
    }
    // Exec= undergoes two unescaping passes per XDG Desktop Entry Spec 1.5:
    // string-level unescaping first, then Exec quoting/escaping.
    out.push_str(&format!("Exec={}\n", escape_desktop_string(&exec_line)));
    if let Some(icon) = &entry.icon
        && !icon.is_empty()
    {
        out.push_str(&format!("Icon={}\n", escape_desktop_string(icon)));
    }
    out.push_str(&format!("Terminal={}\n", if entry.terminal { "true" } else { "false" }));
    if !entry.categories.is_empty() {
        let mut cats = String::new();
        for c in &entry.categories {
            if !c.is_empty() {
                cats.push_str(&escape_desktop_string(c));
                cats.push(';');
            }
        }
        if !cats.is_empty() {
            out.push_str(&format!("Categories={cats}\n"));
        }
    }
    if !entry.mime_types.is_empty() {
        let mut mimes = String::new();
        for m in &entry.mime_types {
            if !m.is_empty() {
                mimes.push_str(&escape_desktop_string(m));
                mimes.push(';');
            }
        }
        if !mimes.is_empty() {
            out.push_str(&format!("MimeType={mimes}\n"));
        }
    }
    if let Some(wm_class) = &entry.startup_wm_class
        && !wm_class.is_empty()
    {
        out.push_str(&format!("StartupWMClass={}\n", escape_desktop_string(wm_class)));
    }
    if entry.no_display {
        out.push_str("NoDisplay=true\n");
    }
    let world_label = match entry.world {
        AppWorld::Windows => "windows",
        AppWorld::MacOs => "macos",
    };
    out.push_str(&format!("X-Poly-World={world_label}\n"));
    out.push_str(&format!("X-Poly-App-Id={}\n", escape_desktop_string(&entry.id)));
    out.push_str(&format!("X-Poly-Target={}\n", escape_desktop_string(&entry.target_path)));
    (filename, out)
}

/// Render Poly's universal package opener (`poly-open.desktop`) for `.deb`, `.rpm`,
/// `.AppImage`, `.exe`, `.msi`, `.dmg`, and `.pkg` files.
/// Returns `(INSTALLER_DESKTOP_ID, contents)`.
pub fn render_installer_desktop_file(installer_bin: &str) -> (String, String) {
    let bin = if installer_bin.trim().is_empty() { DEFAULT_INSTALLER_BIN } else { installer_bin.trim() };
    let exec_line = format!("{} %U", escape_exec_arg(bin));
    let mut mime_list = String::new();
    for mime in INSTALLER_MIME_TYPES {
        mime_list.push_str(mime);
        mime_list.push(';');
    }

    let mut out = String::new();
    out.push_str("[Desktop Entry]\n");
    out.push_str("Version=1.5\n");
    out.push_str("Type=Application\n");
    out.push_str("Name=Poly Package Opener\n");
    out.push_str("Comment=Open and install .deb, .rpm, AppImage, .exe, .msi, .dmg, and .pkg packages\n");
    out.push_str(&format!("Exec={}\n", escape_desktop_string(&exec_line)));
    out.push_str("Icon=system-software-install\n");
    out.push_str("Terminal=false\n");
    out.push_str("NoDisplay=true\n");
    out.push_str("Categories=System;Utility;\n");
    out.push_str(&format!("MimeType={mime_list}\n"));
    (INSTALLER_DESKTOP_ID.to_string(), out)
}

/// Parsed representation of an XDG `mimeapps.list` file that preserves
/// unrelated sections and entries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MimeAppsList {
    sections: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

impl MimeAppsList {
    pub const SECTION_DEFAULT: &'static str = "Default Applications";
    pub const SECTION_ADDED: &'static str = "Added Associations";
    pub const SECTION_REMOVED: &'static str = "Removed Associations";

    /// Parse existing `mimeapps.list` text. Comments and blank lines are skipped.
    pub fn parse(text: &str) -> Self {
        let mut list = Self::default();
        let mut current_section: Option<String> = None;
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                let trimmed = name.trim();
                if !trimmed.is_empty() {
                    current_section = Some(trimmed.to_string());
                    list.sections.entry(trimmed.to_string()).or_default();
                }
                continue;
            }
            if let (Some(section), Some((k, v))) = (&current_section, line.split_once('=')) {
                let key = k.trim();
                if key.is_empty() {
                    continue;
                }
                let mut ids = Vec::new();
                for part in v.split(';') {
                    let id = part.trim();
                    if !id.is_empty() && !ids.iter().any(|existing: &String| existing == id) {
                        ids.push(id.to_string());
                    }
                }
                list.sections.entry(section.clone()).or_default().insert(key.to_string(), ids);
            }
        }
        list
    }

    /// Set `desktop_id` as the preferred default handler for `mime_type`
    /// while retaining any fallback handlers already listed.
    pub fn set_default(&mut self, mime_type: &str, desktop_id: &str) {
        let entry = self
            .sections
            .entry(Self::SECTION_DEFAULT.to_string())
            .or_default()
            .entry(mime_type.to_string())
            .or_default();
        entry.retain(|id| id != desktop_id);
        entry.insert(0, desktop_id.to_string());
    }

    /// Ensure `desktop_id` appears in `[Added Associations]` for `mime_type`.
    pub fn add_association(&mut self, mime_type: &str, desktop_id: &str) {
        let entry =
            self.sections.entry(Self::SECTION_ADDED.to_string()).or_default().entry(mime_type.to_string()).or_default();
        if !entry.iter().any(|id| id == desktop_id) {
            entry.push(desktop_id.to_string());
        }
    }

    /// Read the first (default) desktop ID for `mime_type`, if any.
    pub fn default_for(&self, mime_type: &str) -> Option<&str> {
        self.sections
            .get(Self::SECTION_DEFAULT)
            .and_then(|sec| sec.get(mime_type))
            .and_then(|ids| ids.first())
            .map(String::as_str)
    }

    /// Read all handlers registered in `[Added Associations]` for `mime_type`.
    pub fn added_for(&self, mime_type: &str) -> &[String] {
        self.sections.get(Self::SECTION_ADDED).and_then(|sec| sec.get(mime_type)).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Register Poly's universal package opener for every supported package MIME type.
    pub fn register_installer_mimes(&mut self, desktop_id: &str) {
        for mime in INSTALLER_MIME_TYPES {
            self.set_default(mime, desktop_id);
            self.add_association(mime, desktop_id);
            if let Some(removed) = self.sections.get_mut(Self::SECTION_REMOVED)
                && let Some(ids) = removed.get_mut(*mime)
            {
                ids.retain(|id| id != desktop_id);
                if ids.is_empty() {
                    removed.remove(*mime);
                }
            }
        }
        if let Some(removed) = self.sections.get(Self::SECTION_REMOVED)
            && removed.is_empty()
        {
            self.sections.remove(Self::SECTION_REMOVED);
        }
    }

    /// Render deterministically in canonical section order (`Default Applications`,
    /// `Added Associations`, `Removed Associations`, then any other sections alphabetically).
    pub fn render(&self) -> String {
        let mut out = String::new();
        let canonical = [Self::SECTION_DEFAULT, Self::SECTION_ADDED, Self::SECTION_REMOVED];
        let mut emitted = BTreeSet::new();

        for name in canonical {
            if let Some(entries) = self.sections.get(name) {
                render_section(&mut out, name, entries);
                emitted.insert(name);
            }
        }
        for (name, entries) in &self.sections {
            if !emitted.contains(name.as_str()) {
                render_section(&mut out, name, entries);
            }
        }
        out
    }
}

fn render_section(out: &mut String, name: &str, entries: &BTreeMap<String, Vec<String>>) {
    if entries.values().all(Vec::is_empty) {
        return;
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(&format!("[{name}]\n"));
    for (mime, ids) in entries {
        if ids.is_empty() {
            continue;
        }
        out.push_str(mime);
        out.push('=');
        for id in ids {
            out.push_str(id);
            out.push(';');
        }
        out.push('\n');
    }
}

/// One file write emitted by [`sync_launcher_files`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileWrite {
    /// Path relative to the user's home directory (e.g. `.local/share/applications/poly-win-notepad.desktop`).
    pub relative_path: String,
    pub contents: String,
}

/// Complete declarative plan to sync Windows/macOS `.desktop` files and `mimeapps.list`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LauncherSyncPlan {
    pub writes: Vec<FileWrite>,
    /// Stale `poly-win-*.desktop` / `poly-mac-*.desktop` filenames to remove from
    /// `.local/share/applications/`.
    pub removals: Vec<String>,
}

/// Build a full launcher and MIME sync plan for a user's home directory.
/// Unrelated `.desktop` files and unrelated `mimeapps.list` associations are preserved.
pub fn sync_launcher_files(
    entries: &[DesktopAppEntry],
    existing_desktop_files: &[&str],
    existing_mimeapps: &str,
    installer_bin: &str,
) -> LauncherSyncPlan {
    let mut plan = LauncherSyncPlan::default();
    let mut keep_filenames = BTreeSet::new();

    for entry in entries {
        let (filename, contents) = render_app_desktop_file(entry);
        keep_filenames.insert(filename.clone());
        plan.writes.push(FileWrite { relative_path: format!(".local/share/applications/{filename}"), contents });
    }

    let (installer_name, installer_contents) = render_installer_desktop_file(installer_bin);
    keep_filenames.insert(installer_name.clone());
    plan.writes.push(FileWrite {
        relative_path: format!(".local/share/applications/{installer_name}"),
        contents: installer_contents,
    });

    let mut mimeapps = MimeAppsList::parse(existing_mimeapps);
    mimeapps.register_installer_mimes(&installer_name);
    plan.writes.push(FileWrite { relative_path: ".config/mimeapps.list".to_string(), contents: mimeapps.render() });

    for existing in existing_desktop_files {
        let managed = (existing.starts_with(APP_PREFIX_WIN) || existing.starts_with(APP_PREFIX_MAC))
            && existing.ends_with(".desktop");
        if managed && !keep_filenames.contains(*existing) {
            plan.removals.push((*existing).to_string());
        }
    }
    plan.removals.sort();
    plan.removals.dedup();
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping_and_slugify_follow_xdg_spec() {
        assert_eq!(slugify("Notepad++ (x64)"), "notepad-x64");
        assert_eq!(slugify("../../../Evil App!"), "evil-app");
        assert_eq!(slugify("!!!"), "app");

        assert_eq!(escape_desktop_string(" Leading\tline1\nline2\\end\r"), "\\sLeading\\tline1\\nline2\\\\end\\r");

        assert_eq!(escape_exec_arg("simple"), "simple");
        assert_eq!(escape_exec_arg("100%"), "100%%");
        assert_eq!(
            escape_exec_arg("C:\\Program Files\\My App\\app.exe"),
            "\"C:\\\\Program Files\\\\My App\\\\app.exe\""
        );
        assert_eq!(escape_exec_arg("say \"$hi\" `now` 50%"), "\"say \\\"\\$hi\\\" \\`now\\` 50%%\"");
    }

    #[test]
    fn renders_windows_and_macos_desktop_entries() {
        let mut win =
            DesktopAppEntry::windows("notepad-plus-plus", "Notepad++", "C:\\Program Files\\Notepad++\\notepad++.exe");
        win.comment = Some("Fast text editor".into());
        win.args = vec!["--multiInst".into(), "My File.txt".into()];
        win.icon = Some("poly-win-notepad-plus-plus".into());
        win.categories = vec!["Development".into(), "TextEditor".into()];
        win.mime_types = vec!["text/plain".into()];
        win.startup_wm_class = Some("notepad++.exe".into());

        let (fname, text) = render_app_desktop_file(&win);
        assert_eq!(fname, "poly-win-notepad-plus-plus.desktop");
        assert!(text.contains("[Desktop Entry]\n"));
        assert!(text.contains("Name=Notepad++\n"));
        assert!(text.contains("Comment=Fast text editor\n"));
        assert!(text.contains(
            "Exec=poly-run-win \"C:\\\\\\\\Program Files\\\\\\\\Notepad++\\\\\\\\notepad++.exe\" --multiInst \"My File.txt\"\n"
        ));
        assert!(text.contains("Categories=Development;TextEditor;\n"));
        assert!(text.contains("MimeType=text/plain;\n"));
        assert!(text.contains("StartupWMClass=notepad++.exe\n"));
        assert!(text.contains("X-Poly-World=windows\n"));

        let mac = DesktopAppEntry::macos("com.example.SketchApp", "Sketch App", "/Applications/Sketch App.app");
        let (mac_file, mac_text) = render_app_desktop_file(&mac);
        assert_eq!(mac_file, "poly-mac-com-example-sketchapp.desktop");
        assert!(mac_text.contains("Exec=poly-run-mac \"/Applications/Sketch App.app\"\n"));
        assert!(mac_text.contains("X-Poly-World=macos\n"));
        assert_eq!(
            desktop_entry_path("/home/alice/", &mac_file),
            "/home/alice/.local/share/applications/poly-mac-com-example-sketchapp.desktop"
        );
    }

    #[test]
    fn installer_desktop_and_mime_lookup_cover_all_package_formats() {
        assert_eq!(mime_for_extension("foo.deb"), Some("application/vnd.debian.binary-package"));
        assert_eq!(mime_for_extension("foo.RPM"), Some("application/x-rpm"));
        assert_eq!(mime_for_extension("Tool.AppImage"), Some("application/x-iso9660-appimage"));
        assert_eq!(mime_for_extension("Setup.EXE"), Some("application/x-ms-dos-executable"));
        assert_eq!(mime_for_extension("setup.msi"), Some("application/x-msi"));
        assert_eq!(mime_for_extension("Disk.dmg"), Some("application/x-apple-diskimage"));
        assert_eq!(mime_for_extension("Install.pkg"), Some("application/x-newton-compatible-pkg"));
        assert_eq!(mime_for_extension("notes.txt"), None);

        let (name, text) = render_installer_desktop_file("/usr/bin/poly-installer-app");
        assert_eq!(name, INSTALLER_DESKTOP_ID);
        assert!(text.contains("Exec=/usr/bin/poly-installer-app %U\n"));
        for mime in INSTALLER_MIME_TYPES {
            assert!(text.contains(mime), "missing mime {mime}");
        }
    }

    #[test]
    fn mimeapps_preserves_unrelated_entries_and_registers_installer() {
        let existing = "\
[Default Applications]
text/html=chromium.desktop;
application/x-msi=old-handler.desktop;

[Added Associations]
text/plain=gedit.desktop;

[Removed Associations]
application/x-rpm=poly-open.desktop;
";
        let mut parsed = MimeAppsList::parse(existing);
        parsed.register_installer_mimes(INSTALLER_DESKTOP_ID);

        assert_eq!(parsed.default_for("text/html"), Some("chromium.desktop"));
        assert_eq!(parsed.default_for("application/x-msi"), Some("poly-open.desktop"));
        assert_eq!(parsed.default_for("application/vnd.debian.binary-package"), Some("poly-open.desktop"));
        assert!(parsed.added_for("text/plain").contains(&"gedit.desktop".to_string()));
        assert!(parsed.added_for("application/x-apple-diskimage").contains(&"poly-open.desktop".to_string()));

        let rendered = parsed.render();
        assert!(rendered.contains("text/html=chromium.desktop;\n"));
        assert!(rendered.contains("application/x-msi=poly-open.desktop;old-handler.desktop;\n"));
        assert!(!rendered.contains("[Removed Associations]"));

        // Re-parsing is idempotent.
        assert_eq!(MimeAppsList::parse(&rendered), parsed);
    }

    #[test]
    fn sync_plan_prunes_only_stale_poly_entries() {
        let apps = vec![DesktopAppEntry::windows("calc", "Calculator", "C:\\Windows\\System32\\calc.exe")];
        let existing = [
            "poly-win-calc.desktop",
            "poly-win-removed-app.desktop",
            "poly-mac-old.desktop",
            "firefox.desktop",
            "poly-open.desktop",
        ];
        let plan = sync_launcher_files(&apps, &existing, "", "poly-installer-app");
        assert_eq!(plan.removals, vec!["poly-mac-old.desktop".to_string(), "poly-win-removed-app.desktop".to_string()]);
        assert_eq!(plan.writes.len(), 3);
        assert!(plan.writes.iter().any(|w| w.relative_path == ".local/share/applications/poly-win-calc.desktop"));
        assert!(plan.writes.iter().any(|w| w.relative_path == ".local/share/applications/poly-open.desktop"));
        assert!(plan.writes.iter().any(|w| w.relative_path == ".config/mimeapps.list"));
    }
}
