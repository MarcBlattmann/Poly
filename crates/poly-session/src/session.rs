//! Desktop session descriptors and discovery from
//! `/usr/share/wayland-sessions/*.desktop` and `/usr/share/xsessions/*.desktop`.

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// Standard directory for Wayland session `.desktop` files.
pub const WAYLAND_SESSIONS_DIR: &str = "/usr/share/wayland-sessions";
/// Standard directory for X11 session `.desktop` files.
pub const XSESSIONS_DIR: &str = "/usr/share/xsessions";
/// Canonical ID of Poly's built-in default desktop session.
pub const POLY_SESSION_ID: &str = "poly";
/// Canonical ID of GNOME.
pub const GNOME_SESSION_ID: &str = "gnome";
/// Canonical ID of KDE Plasma.
pub const PLASMA_SESSION_ID: &str = "plasma";
/// Canonical ID of Weston.
pub const WESTON_SESSION_ID: &str = "weston";
/// Canonical ID of Sway.
pub const SWAY_SESSION_ID: &str = "sway";
/// Canonical ID of Xfce.
pub const XFCE_SESSION_ID: &str = "xfce";

/// Display server protocol used by a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SessionKind {
    Wayland,
    X11,
}

impl SessionKind {
    /// Value for `XDG_SESSION_TYPE`.
    pub const fn xdg_session_type(self) -> &'static str {
        match self {
            SessionKind::Wayland => "wayland",
            SessionKind::X11 => "x11",
        }
    }
}

/// One desktop session offered on the login screen / Settings → Desktop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionDescriptor {
    /// Short identifier (e.g. `"poly"`, `"gnome"`, `"plasma"`, `"weston"`).
    pub id: String,
    /// Human-readable display name (e.g. `"Poly Desktop"`, `"GNOME"`, `"KDE Plasma"`).
    pub name: String,
    /// Short description shown under the name.
    pub comment: String,
    /// Executable command line (`Exec=`).
    pub exec: Vec<String>,
    /// Optional executable checked for availability (`TryExec=`).
    pub try_exec: Option<String>,
    /// Entries for `XDG_CURRENT_DESKTOP` (from `DesktopNames=`, colon-joined).
    pub desktop_names: Vec<String>,
    /// Wayland or X11.
    pub kind: SessionKind,
    /// Whether this is one of Poly's known built-in choices (Poly/GNOME/Plasma).
    pub builtin: bool,
    /// Whether this session is currently installed and runnable.
    pub available: bool,
}

impl SessionDescriptor {
    /// Built-in default descriptor for Poly's native desktop.
    pub fn poly_desktop() -> SessionDescriptor {
        SessionDescriptor {
            id: String::from(POLY_SESSION_ID),
            name: String::from("Poly Desktop"),
            comment: String::from("Poly's native desktop environment"),
            exec: vec![String::from("poly-compositor")],
            try_exec: None,
            desktop_names: vec![String::from("Poly")],
            kind: SessionKind::Wayland,
            builtin: true,
            available: true,
        }
    }

    /// Built-in descriptor for GNOME (marked unavailable until discovered).
    pub fn gnome() -> SessionDescriptor {
        SessionDescriptor {
            id: String::from(GNOME_SESSION_ID),
            name: String::from("GNOME"),
            comment: String::from("GNOME Wayland session"),
            exec: vec![String::from("gnome-session")],
            try_exec: Some(String::from("gnome-session")),
            desktop_names: vec![String::from("GNOME")],
            kind: SessionKind::Wayland,
            builtin: true,
            available: false,
        }
    }

    /// Built-in descriptor for KDE Plasma (marked unavailable until discovered).
    pub fn kde_plasma() -> SessionDescriptor {
        SessionDescriptor {
            id: String::from(PLASMA_SESSION_ID),
            name: String::from("KDE Plasma"),
            comment: String::from("KDE Plasma Wayland session"),
            exec: vec![String::from("startplasma-wayland")],
            try_exec: Some(String::from("startplasma-wayland")),
            desktop_names: vec![String::from("KDE")],
            kind: SessionKind::Wayland,
            builtin: true,
            available: false,
        }
    }

    /// Value for `XDG_CURRENT_DESKTOP` (colon-separated `desktop_names`).
    pub fn current_desktop_env(&self) -> String {
        if self.desktop_names.is_empty() { self.name.clone() } else { self.desktop_names.join(":") }
    }

    /// Environment variables for launching this session cleanly, so nothing
    /// leaks from a previously active desktop environment.
    pub fn session_env(&self) -> Vec<(String, String)> {
        vec![
            (String::from("XDG_SESSION_TYPE"), String::from(self.kind.xdg_session_type())),
            (String::from("XDG_SESSION_DESKTOP"), self.id.clone()),
            (String::from("XDG_CURRENT_DESKTOP"), self.current_desktop_env()),
        ]
    }
}

/// Why a session `.desktop` file was skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// Missing `[Desktop Entry]`, `Name`, or `Exec`.
    Incomplete,
    /// `Type` is present and not `Application`.
    NotAnApplication,
    /// `NoDisplay=true` or `Hidden=true`.
    Hidden,
    /// Unclosed quote or empty `Exec`.
    BadExec,
}

/// Parse one `.desktop` file from `wayland-sessions` or `xsessions`.
pub fn parse_session_desktop(file_name: &str, text: &str, kind: SessionKind) -> Result<SessionDescriptor, Skip> {
    let mut in_entry = false;
    let mut seen_entry = false;
    let (mut name, mut comment, mut exec, mut try_exec, mut entry_type) = (None, None, None, None, None);
    let mut desktop_names = Vec::new();
    let mut hidden = false;

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            seen_entry |= in_entry;
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim();
        // Skip localised variants such as Name[de].
        if key.contains('[') {
            continue;
        }
        let value = unescape(value.trim());
        match key {
            "Type" => entry_type = Some(value),
            "Name" => name = Some(value),
            "Comment" => comment = Some(value),
            "Exec" => exec = Some(value),
            "TryExec" => try_exec = Some(value).filter(|v| !v.is_empty()),
            "DesktopNames" => {
                desktop_names =
                    value.split(';').map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string).collect();
            }
            "NoDisplay" | "Hidden" => hidden |= value == "true",
            _ => {}
        }
    }

    if !seen_entry {
        return Err(Skip::Incomplete);
    }
    if let Some(t) = entry_type.as_deref()
        && t != "Application"
    {
        return Err(Skip::NotAnApplication);
    }
    if hidden {
        return Err(Skip::Hidden);
    }
    let (Some(name), Some(exec)) = (name, exec) else { return Err(Skip::Incomplete) };
    let argv = parse_exec(&exec).ok_or(Skip::BadExec)?;
    if argv.is_empty() {
        return Err(Skip::BadExec);
    }
    let id = normalize_session_id(file_name);
    if desktop_names.is_empty() {
        desktop_names.push(name.clone());
    }
    Ok(SessionDescriptor {
        id,
        name,
        comment: comment.unwrap_or_default(),
        exec: argv,
        try_exec,
        desktop_names,
        kind,
        builtin: false,
        available: true,
    })
}

/// Normalize a `.desktop` filename into a canonical session ID.
fn normalize_session_id(file_name: &str) -> String {
    let base = file_name.rsplit('/').next().unwrap_or(file_name);
    let stem = base.strip_suffix(".desktop").unwrap_or(base);
    match stem {
        "gnome" | "gnome-wayland" => String::from(GNOME_SESSION_ID),
        "plasma" | "plasmawayland" => String::from(PLASMA_SESSION_ID),
        "xfce" | "xfce4" => String::from(XFCE_SESSION_ID),
        other => String::from(other),
    }
}

fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn parse_exec(exec: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut quoted = false;
    let mut it = exec.chars();
    while let Some(c) = it.next() {
        match c {
            '"' => {
                quoted = !quoted;
                has = true;
            }
            '\\' if quoted => {
                if let Some(n) = it.next() {
                    cur.push(n);
                }
            }
            ' ' | '\t' if !quoted => {
                if has {
                    args.push(core::mem::take(&mut cur));
                    has = false;
                }
            }
            '%' => match it.next() {
                Some('%') => {
                    cur.push('%');
                    has = true;
                }
                Some(_) => {}
                None => {
                    cur.push('%');
                    has = true;
                }
            },
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if quoted {
        return None;
    }
    if has {
        args.push(cur);
    }
    Some(args)
}

/// Registry of known and installed desktop sessions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRegistry {
    sessions: Vec<SessionDescriptor>,
}

impl Default for SessionRegistry {
    fn default() -> Self {
        Self::with_builtins()
    }
}

impl SessionRegistry {
    /// Start with Poly Desktop (available & default), GNOME, and KDE Plasma.
    pub fn with_builtins() -> SessionRegistry {
        SessionRegistry {
            sessions: vec![
                SessionDescriptor::poly_desktop(),
                SessionDescriptor::gnome(),
                SessionDescriptor::kde_plasma(),
            ],
        }
    }

    /// Merge `.desktop` files discovered from a sessions directory.
    ///
    /// Returns the number of valid sessions loaded.
    pub fn load_entries(&mut self, kind: SessionKind, entries: &[(&str, &str)]) -> usize {
        let mut loaded = 0;
        for (file_name, text) in entries {
            let Ok(mut desc) = parse_session_desktop(file_name, text, kind) else { continue };
            loaded += 1;
            if let Some(existing) = self.sessions.iter_mut().find(|s| s.id == desc.id) {
                desc.builtin = existing.builtin;
                *existing = desc;
            } else {
                self.sessions.push(desc);
            }
        }
        loaded
    }

    /// All known sessions (including uninstalled GNOME / KDE Plasma).
    pub fn all_known(&self) -> &[SessionDescriptor] {
        &self.sessions
    }

    /// Currently installed sessions, with Poly Desktop first (default),
    /// followed by the others sorted by display name.
    pub fn available(&self) -> Vec<&SessionDescriptor> {
        let mut list: Vec<&SessionDescriptor> = self.sessions.iter().filter(|s| s.available).collect();
        list.sort_by(|a, b| {
            let a_poly = a.id == POLY_SESSION_ID;
            let b_poly = b.id == POLY_SESSION_ID;
            b_poly.cmp(&a_poly).then_with(|| a.name.cmp(&b.name))
        });
        list
    }

    /// Look up a session by ID, whether installed or not.
    pub fn get(&self, id: &str) -> Option<&SessionDescriptor> {
        self.sessions.iter().find(|s| s.id == id)
    }

    /// Resolve a requested session ID to an available session, falling back
    /// to Poly Desktop if the requested session is missing or uninstalled.
    pub fn resolve(&self, id: &str) -> &SessionDescriptor {
        self.sessions
            .iter()
            .find(|s| s.id == id && s.available)
            .or_else(|| self.sessions.iter().find(|s| s.id == POLY_SESSION_ID))
            .expect("built-in Poly Desktop session is always present")
    }

    /// Remove a discovered (non-Poly) session as if its package was uninstalled.
    /// Built-ins revert to `available = false`; third-party entries are removed.
    pub fn mark_uninstalled(&mut self, id: &str) -> bool {
        if id == POLY_SESSION_ID {
            return false;
        }
        if let Some(pos) = self.sessions.iter().position(|s| s.id == id) {
            if self.sessions[pos].builtin {
                if !self.sessions[pos].available {
                    return false;
                }
                self.sessions[pos].available = false;
            } else {
                self.sessions.remove(pos);
            }
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GNOME_DESKTOP: &str = "\
[Desktop Entry]
Name=GNOME
Name[de]=GNOME
Comment=This session logs you into GNOME
Exec=/usr/bin/gnome-session
TryExec=/usr/bin/gnome-session
Type=Application
DesktopNames=GNOME
";

    const PLASMA_DESKTOP: &str = "\
[Desktop Entry]
Exec=/usr/lib/x86_64-linux-gnu/libexec/plasma-dbus-run-session-if-needed /usr/bin/startplasma-wayland
TryExec=/usr/bin/startplasma-wayland
DesktopNames=KDE
Name=Plasma (Wayland)
Comment=Plasma by KDE
";

    const WESTON_DESKTOP: &str = "\
[Desktop Entry]
Name=Weston
Comment=The reference Wayland compositor
Exec=weston --backend=drm
Type=Application
";

    #[test]
    fn builtins_default_to_poly_desktop() {
        let reg = SessionRegistry::with_builtins();
        assert_eq!(reg.all_known().len(), 3);
        let avail = reg.available();
        assert_eq!(avail.len(), 1);
        assert_eq!(avail[0].id, "poly");
        assert_eq!(avail[0].name, "Poly Desktop");
        // Resolving an uninstalled desktop falls back to Poly.
        assert_eq!(reg.resolve("gnome").id, "poly");
        assert_eq!(reg.resolve("plasma").id, "poly");
    }

    #[test]
    fn discovers_gnome_plasma_and_custom_wayland_sessions() {
        let mut reg = SessionRegistry::with_builtins();
        let n = reg.load_entries(
            SessionKind::Wayland,
            &[
                ("gnome-wayland.desktop", GNOME_DESKTOP),
                ("plasma.desktop", PLASMA_DESKTOP),
                ("weston.desktop", WESTON_DESKTOP),
                ("hidden.desktop", "[Desktop Entry]\nName=Hidden\nExec=foo\nNoDisplay=true\n"),
            ],
        );
        assert_eq!(n, 3);
        let ids: Vec<&str> = reg.available().iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["poly", "gnome", "plasma", "weston"]);
        let gnome = reg.resolve("gnome");
        assert!(gnome.builtin && gnome.available);
        assert_eq!(
            gnome.session_env(),
            [
                ("XDG_SESSION_TYPE".into(), "wayland".into()),
                ("XDG_SESSION_DESKTOP".into(), "gnome".into()),
                ("XDG_CURRENT_DESKTOP".into(), "GNOME".into()),
            ]
        );
        let plasma = reg.resolve("plasma");
        assert!(plasma.builtin && plasma.available);
        assert_eq!(plasma.current_desktop_env(), "KDE");
        assert_eq!(plasma.exec[0], "/usr/lib/x86_64-linux-gnu/libexec/plasma-dbus-run-session-if-needed");

        // Uninstalling a built-in marks it unavailable instead of dropping it.
        assert!(reg.mark_uninstalled("gnome"));
        assert!(!reg.get("gnome").unwrap().available);
        assert_eq!(reg.resolve("gnome").id, "poly");
        // Poly itself can never be removed.
        assert!(!reg.mark_uninstalled("poly"));
        // Third-party session is removed outright.
        assert!(reg.mark_uninstalled("weston"));
        assert!(reg.get("weston").is_none());
    }
}
