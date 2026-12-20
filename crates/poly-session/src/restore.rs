//! Session restore manifest carried across desktop switches.
//!
//! Serializes and deserializes open application descriptors across quick
//! switches (`docs/desktop-sessions-plan.md` §7.2):
//! - **Linux `.desktop` apps** (desktop ID, argv, working directory)
//! - **Windows apps** using `RegisterApplicationRestart` metadata (exe path,
//!   command line, working directory, `RESTART_NO_*` flags)
//! - **Poly native apps** (app ID, argv, working directory)

use crate::session::{GNOME_SESSION_ID, PLASMA_SESSION_ID};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Current manifest format version.
pub const RESTORE_MANIFEST_VERSION: u32 = 1;
/// Relative path under `$HOME` where the restore manifest is written.
pub const RESTORE_MANIFEST_REL: &str = ".local/state/poly/session-restore.conf";

/// Windows `RegisterApplicationRestart` flags (public `winbase.h` docs).
pub const RESTART_NO_CRASH: u32 = 0x1;
pub const RESTART_NO_HANG: u32 = 0x2;
pub const RESTART_NO_PATCH: u32 = 0x4;
pub const RESTART_NO_REBOOT: u32 = 0x8;

/// Error returned when parsing a serialized [`RestoreManifest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreError {
    BadHeader,
    UnsupportedVersion(u32),
    MalformedEntry(usize),
    MissingField(&'static str),
    UnknownKind,
}

/// Application kind stored inside a [`RestoreEntry`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppKind {
    LinuxDesktop { desktop_id: String, exec_argv: Vec<String>, working_dir: Option<String> },
    WindowsRestart { exe_path: String, command_line: String, working_dir: Option<String>, flags: u32 },
    PolyNative { app_id: String, argv: Vec<String>, working_dir: Option<String> },
}

/// One open application descriptor recorded before switching desktops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreEntry {
    pub id: String,
    pub title: String,
    pub workspace: u32,
    pub kind: AppKind,
}

impl RestoreEntry {
    pub fn linux(id: &str, title: &str, desktop_id: &str, exec_argv: Vec<String>, working_dir: Option<String>) -> Self {
        RestoreEntry {
            id: id.to_string(),
            title: title.to_string(),
            workspace: 0,
            kind: AppKind::LinuxDesktop { desktop_id: desktop_id.to_string(), exec_argv, working_dir },
        }
    }

    pub fn windows_restart(
        id: &str,
        title: &str,
        exe_path: &str,
        command_line: &str,
        working_dir: Option<String>,
        flags: u32,
    ) -> Self {
        RestoreEntry {
            id: id.to_string(),
            title: title.to_string(),
            workspace: 0,
            kind: AppKind::WindowsRestart {
                exe_path: exe_path.to_string(),
                command_line: command_line.to_string(),
                working_dir,
                flags,
            },
        }
    }

    pub fn poly_native(id: &str, title: &str, app_id: &str, argv: Vec<String>, working_dir: Option<String>) -> Self {
        RestoreEntry {
            id: id.to_string(),
            title: title.to_string(),
            workspace: 0,
            kind: AppKind::PolyNative { app_id: app_id.to_string(), argv, working_dir },
        }
    }

    /// Whether this entry should be relaunched after logging out and back in.
    pub fn should_restart_after_logout(&self) -> bool {
        match &self.kind {
            AppKind::WindowsRestart { flags, .. } => (*flags & RESTART_NO_REBOOT) == 0,
            AppKind::LinuxDesktop { .. } | AppKind::PolyNative { .. } => true,
        }
    }

    /// Generate a one-shot XDG autostart `.desktop` file so GNOME or KDE Plasma
    /// can restore a Linux app on next login (`docs/desktop-sessions-plan.md` §7.2).
    pub fn to_autostart_desktop(&self, target_desktop: &str) -> Option<String> {
        let AppKind::LinuxDesktop { exec_argv, working_dir, .. } = &self.kind else {
            return None;
        };
        if exec_argv.is_empty() {
            return None;
        }
        let exec_line = exec_argv.iter().map(|a| shell_quote(a)).collect::<Vec<_>>().join(" ");
        let only_show_in = match target_desktop {
            GNOME_SESSION_ID => "GNOME;",
            PLASMA_SESSION_ID => "KDE;",
            _ => "Poly;",
        };
        let mut out = format!(
            "[Desktop Entry]\nType=Application\nName={}\nExec={exec_line}\nOnlyShowIn={only_show_in}\nX-GNOME-Autostart-enabled=true\n",
            self.title
        );
        if let Some(dir) = working_dir {
            out.push_str(&format!("Path={dir}\n"));
        }
        Some(out)
    }
}

/// Complete session restore manifest written prior to switching desktops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreManifest {
    pub version: u32,
    pub user: String,
    pub from_desktop: String,
    pub target_desktop: String,
    pub timestamp_ns: u64,
    /// When true, Windows apps stayed live in win32k and should not be restarted.
    pub preserved_live_windows: bool,
    pub entries: Vec<RestoreEntry>,
}

impl RestoreManifest {
    pub fn new(user: &str, from_desktop: &str, target_desktop: &str, timestamp_ns: u64) -> RestoreManifest {
        RestoreManifest {
            version: RESTORE_MANIFEST_VERSION,
            user: user.to_string(),
            from_desktop: from_desktop.to_string(),
            target_desktop: target_desktop.to_string(),
            timestamp_ns,
            preserved_live_windows: false,
            entries: Vec::new(),
        }
    }

    pub fn manifest_path_for(home: &str) -> String {
        format!("{}/{RESTORE_MANIFEST_REL}", home.trim_end_matches('/'))
    }

    pub fn add(&mut self, entry: RestoreEntry) {
        self.entries.push(entry);
    }

    /// Entries that need to be relaunched in the target desktop session.
    pub fn entries_to_restart(&self) -> Vec<&RestoreEntry> {
        self.entries
            .iter()
            .filter(|e| {
                if self.preserved_live_windows && matches!(e.kind, AppKind::WindowsRestart { .. }) {
                    return false;
                }
                e.should_restart_after_logout()
            })
            .collect()
    }

    /// Serialize to an escape-safe sectioned `key=value` document.
    pub fn to_text(&self) -> String {
        let mut out = format!(
            "[Manifest]\nversion={}\nuser={}\nfrom_desktop={}\ntarget_desktop={}\ntimestamp_ns={}\npreserved_live_windows={}\n",
            self.version,
            escape(&self.user),
            escape(&self.from_desktop),
            escape(&self.target_desktop),
            self.timestamp_ns,
            self.preserved_live_windows
        );
        for entry in &self.entries {
            out.push_str("\n[Entry]\n");
            out.push_str(&format!("id={}\n", escape(&entry.id)));
            out.push_str(&format!("title={}\n", escape(&entry.title)));
            out.push_str(&format!("workspace={}\n", entry.workspace));
            match &entry.kind {
                AppKind::LinuxDesktop { desktop_id, exec_argv, working_dir } => {
                    out.push_str("kind=linux\n");
                    out.push_str(&format!("desktop_id={}\n", escape(desktop_id)));
                    out.push_str(&format!("argv={}\n", encode_argv(exec_argv)));
                    if let Some(dir) = working_dir {
                        out.push_str(&format!("working_dir={}\n", escape(dir)));
                    }
                }
                AppKind::WindowsRestart { exe_path, command_line, working_dir, flags } => {
                    out.push_str("kind=windows\n");
                    out.push_str(&format!("exe_path={}\n", escape(exe_path)));
                    out.push_str(&format!("command_line={}\n", escape(command_line)));
                    out.push_str(&format!("flags={flags}\n"));
                    if let Some(dir) = working_dir {
                        out.push_str(&format!("working_dir={}\n", escape(dir)));
                    }
                }
                AppKind::PolyNative { app_id, argv, working_dir } => {
                    out.push_str("kind=poly\n");
                    out.push_str(&format!("app_id={}\n", escape(app_id)));
                    out.push_str(&format!("argv={}\n", encode_argv(argv)));
                    if let Some(dir) = working_dir {
                        out.push_str(&format!("working_dir={}\n", escape(dir)));
                    }
                }
            }
        }
        out
    }

    /// Deserialize a manifest from text produced by [`RestoreManifest::to_text`].
    pub fn parse(text: &str) -> Result<RestoreManifest, RestoreError> {
        let mut header_seen = false;
        let mut section = "";
        let mut version = None;
        let mut user = None;
        let mut from_desktop = None;
        let mut target_desktop = None;
        let mut timestamp_ns = None;
        let mut preserved_live_windows = false;
        let mut raw_entries: Vec<BTreeMap<String, String>> = Vec::new();

        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if trimmed == "[Manifest]" {
                header_seen = true;
                section = "Manifest";
                continue;
            }
            if trimmed == "[Entry]" {
                section = "Entry";
                raw_entries.push(BTreeMap::new());
                continue;
            }
            let Some((k, v)) = trimmed.split_once('=') else { return Err(RestoreError::BadHeader) };
            let k = k.trim();
            let v = v.trim();
            match section {
                "Manifest" => match k {
                    "version" => version = Some(v.parse().map_err(|_| RestoreError::BadHeader)?),
                    "user" => user = Some(unescape(v)),
                    "from_desktop" => from_desktop = Some(unescape(v)),
                    "target_desktop" => target_desktop = Some(unescape(v)),
                    "timestamp_ns" => timestamp_ns = Some(v.parse().map_err(|_| RestoreError::BadHeader)?),
                    "preserved_live_windows" => preserved_live_windows = v == "true",
                    _ => {}
                },
                "Entry" => {
                    if let Some(map) = raw_entries.last_mut() {
                        map.insert(k.to_string(), v.to_string());
                    }
                }
                _ => return Err(RestoreError::BadHeader),
            }
        }

        if !header_seen {
            return Err(RestoreError::BadHeader);
        }
        let version = version.ok_or(RestoreError::MissingField("version"))?;
        if version != RESTORE_MANIFEST_VERSION {
            return Err(RestoreError::UnsupportedVersion(version));
        }

        let mut entries = Vec::with_capacity(raw_entries.len());
        for (idx, map) in raw_entries.into_iter().enumerate() {
            entries.push(parse_entry(idx, &map)?);
        }

        Ok(RestoreManifest {
            version,
            user: user.ok_or(RestoreError::MissingField("user"))?,
            from_desktop: from_desktop.ok_or(RestoreError::MissingField("from_desktop"))?,
            target_desktop: target_desktop.ok_or(RestoreError::MissingField("target_desktop"))?,
            timestamp_ns: timestamp_ns.ok_or(RestoreError::MissingField("timestamp_ns"))?,
            preserved_live_windows,
            entries,
        })
    }
}

fn parse_entry(idx: usize, map: &BTreeMap<String, String>) -> Result<RestoreEntry, RestoreError> {
    let id = map.get("id").map(|s| unescape(s)).ok_or(RestoreError::MalformedEntry(idx))?;
    let title = map.get("title").map(|s| unescape(s)).ok_or(RestoreError::MalformedEntry(idx))?;
    let workspace = map
        .get("workspace")
        .map(|s| s.parse::<u32>())
        .transpose()
        .map_err(|_| RestoreError::MalformedEntry(idx))?
        .unwrap_or(0);
    let working_dir = map.get("working_dir").map(|s| unescape(s));
    let kind_str = map.get("kind").map(String::as_str).ok_or(RestoreError::MalformedEntry(idx))?;
    let kind = match kind_str {
        "linux" => AppKind::LinuxDesktop {
            desktop_id: map.get("desktop_id").map(|s| unescape(s)).ok_or(RestoreError::MalformedEntry(idx))?,
            exec_argv: map.get("argv").map(|s| decode_argv(s)).unwrap_or_default(),
            working_dir,
        },
        "windows" => AppKind::WindowsRestart {
            exe_path: map.get("exe_path").map(|s| unescape(s)).ok_or(RestoreError::MalformedEntry(idx))?,
            command_line: map.get("command_line").map(|s| unescape(s)).unwrap_or_default(),
            working_dir,
            flags: map
                .get("flags")
                .map(|s| s.parse::<u32>())
                .transpose()
                .map_err(|_| RestoreError::MalformedEntry(idx))?
                .unwrap_or(0),
        },
        "poly" => AppKind::PolyNative {
            app_id: map.get("app_id").map(|s| unescape(s)).ok_or(RestoreError::MalformedEntry(idx))?,
            argv: map.get("argv").map(|s| decode_argv(s)).unwrap_or_default(),
            working_dir,
        },
        _ => return Err(RestoreError::UnknownKind),
    };
    Ok(RestoreEntry { id, title, workspace, kind })
}

/// In-memory registry tracking Windows `RegisterApplicationRestart` registrations by PID.
#[derive(Clone, Debug, Default)]
pub struct WindowsRestartRegistry {
    records: BTreeMap<u32, RestoreEntry>,
}

impl WindowsRestartRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &mut self,
        pid: u32,
        title: &str,
        exe_path: &str,
        command_line: &str,
        working_dir: Option<String>,
        flags: u32,
    ) {
        let entry =
            RestoreEntry::windows_restart(&format!("win-{pid}"), title, exe_path, command_line, working_dir, flags);
        self.records.insert(pid, entry);
    }

    pub fn unregister(&mut self, pid: u32) -> bool {
        self.records.remove(&pid).is_some()
    }

    pub fn export_entries(&self) -> Vec<RestoreEntry> {
        self.records.values().cloned().collect()
    }
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('u') => {
                // Unit-separator escape used by argv encoding.
                out.push('\x1f');
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn encode_argv(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            let mut out = String::with_capacity(arg.len());
            for c in arg.chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    '\x1f' => out.push_str("\\u"),
                    other => out.push(other),
                }
            }
            out
        })
        .collect::<Vec<_>>()
        .join("\x1f")
}

fn decode_argv(encoded: &str) -> Vec<String> {
    if encoded.is_empty() {
        return Vec::new();
    }
    encoded.split('\x1f').map(unescape).collect()
}

fn shell_quote(arg: &str) -> String {
    if arg.contains(' ') || arg.contains('"') || arg.contains('\t') {
        let escaped = arg.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        arg.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn manifest_round_trips_linux_windows_and_poly_apps() {
        let mut m = RestoreManifest::new("poly", "poly", "gnome", 123_456);
        m.add(RestoreEntry::linux(
            "lin-1",
            "Chromium",
            "chromium.desktop",
            vec!["/usr/bin/chromium".into(), "--restore-last-session".into(), "--flag=a b".into()],
            Some("/home/poly".into()),
        ));
        m.add(RestoreEntry::windows_restart(
            "win-42",
            "Notepad++",
            r"C:\Program Files\Notepad++\notepad++.exe",
            r#"-multiInst "C:\Users\poly\notes\todo.txt""#,
            Some(r"C:\Users\poly\notes".into()),
            RESTART_NO_CRASH,
        ));
        m.add(RestoreEntry::windows_restart(
            "win-99",
            "Transient Tool",
            r"C:\Tools\temp.exe",
            "--once",
            None,
            RESTART_NO_REBOOT,
        ));
        m.add(RestoreEntry::poly_native(
            "poly-1",
            "Terminal",
            "poly.terminal",
            vec!["/bin/poly-terminal".into(), "--cwd=/home/poly/src".into()],
            Some("/home/poly/src".into()),
        ));

        let text = m.to_text();
        let parsed = RestoreManifest::parse(&text).unwrap();
        assert_eq!(parsed, m);

        // RESTART_NO_REBOOT is filtered out.
        let restart_ids: Vec<&str> = parsed.entries_to_restart().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(restart_ids, ["lin-1", "win-42", "poly-1"]);

        // When live carry-over is active, Windows apps stay running and are skipped from restart list.
        let mut live = parsed.clone();
        live.preserved_live_windows = true;
        let live_ids: Vec<&str> = live.entries_to_restart().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(live_ids, ["lin-1", "poly-1"]);
    }

    #[test]
    fn autostart_desktop_and_windows_registry_work() {
        let mut win_reg = WindowsRestartRegistry::new();
        win_reg.register(77, "Editor", r"C:\Apps\ed.exe", "doc.txt", Some(r"C:\Docs".into()), 0);
        assert_eq!(win_reg.export_entries().len(), 1);
        assert!(win_reg.unregister(77));
        assert!(win_reg.export_entries().is_empty());

        let linux = RestoreEntry::linux(
            "lin-1",
            "Files",
            "nautilus.desktop",
            vec!["/usr/bin/nautilus".into(), "/home/poly/My Docs".into()],
            Some("/home/poly".into()),
        );
        let desktop = linux.to_autostart_desktop("gnome").unwrap();
        assert!(desktop.contains("OnlyShowIn=GNOME;\n"));
        assert!(desktop.contains("Exec=/usr/bin/nautilus \"/home/poly/My Docs\"\n"));
        assert!(desktop.contains("Path=/home/poly\n"));
        assert!(
            RestoreEntry::poly_native("p1", "Files", "poly.files", vec![], None)
                .to_autostart_desktop("gnome")
                .is_none()
        );
    }

    #[test]
    fn parse_rejects_bad_headers_and_versions() {
        assert_eq!(RestoreManifest::parse("garbage"), Err(RestoreError::BadHeader));
        assert_eq!(
            RestoreManifest::parse(
                "[Manifest]\nversion=99\nuser=a\nfrom_desktop=poly\ntarget_desktop=gnome\ntimestamp_ns=0\n"
            ),
            Err(RestoreError::UnsupportedVersion(99))
        );
    }
}
