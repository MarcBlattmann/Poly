//! Unified multi-personality path and user-home mapper.
//!
//! Translates deterministically between:
//! - **Linux / Poly canonical POSIX paths**: `/home/<user>/...`, `/tmp/...`,
//!   `/mnt/<drive>/...`, `/mnt/unc/<server>/<share>/...`.
//! - **Windows Win32 / NT paths**: `C:\Users\<user>\...`, `Z:\tmp\...`,
//!   `<D>:\...`, `\\server\share\...`, verbatim `\\?\...` and `\\?\UNC\...`.
//! - **macOS Darwin paths**: `/Users/<user>/...`, `/private/tmp/...`,
//!   `/private/var/...`, `/private/etc/...`, `/Volumes/<drive>/...`,
//!   `/Volumes/unc/<server>/<share>/...`.
//!
//! Also implements RFC 8089 `file://` URI percent-encoding/decoding and
//! rejects NUL bytes, malformed percent-escapes, and path traversal escapes.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// An application personality ("world") on Poly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum World {
    /// Linux / Poly native POSIX conventions.
    Linux,
    /// Windows Win32 / NT conventions.
    Windows,
    /// macOS / Darwin conventions.
    MacOs,
}

impl World {
    /// Path separator used when formatting paths for this world.
    pub const fn separator(self) -> char {
        match self {
            World::Windows => '\\',
            World::Linux | World::MacOs => '/',
        }
    }
}

/// Errors produced when parsing, validating, or translating a path or URI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathError {
    /// The input path or URI was empty.
    Empty,
    /// The input contained a NUL byte (`\0` or `%00`).
    ContainsNul,
    /// The input contained a `..` traversal escaping above root or base.
    TraversalEscape,
    /// The path is relative where an absolute path is required.
    NotAbsolute,
    /// The user name in [`HomeConfig`] is invalid (empty, has separators or NUL).
    InvalidUserName,
    /// The input is not a valid `file://` URI.
    InvalidUri,
    /// A `%XX` percent-escape in a URI is truncated or non-hex.
    InvalidPercentEncoding,
    /// Decoded URI bytes are not valid UTF-8.
    InvalidUtf8,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathError::Empty => f.write_str("path is empty"),
            PathError::ContainsNul => f.write_str("path contains a NUL byte"),
            PathError::TraversalEscape => f.write_str("path traversal escapes root"),
            PathError::NotAbsolute => f.write_str("path is not absolute"),
            PathError::InvalidUserName => f.write_str("invalid user name"),
            PathError::InvalidUri => f.write_str("invalid file:// URI"),
            PathError::InvalidPercentEncoding => f.write_str("invalid percent encoding in URI"),
            PathError::InvalidUtf8 => f.write_str("decoded URI is not valid UTF-8"),
        }
    }
}

/// Configuration for the single shared Poly user home across all worlds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeConfig {
    /// Account name shared across `~`, `/home/<user>`, `C:\Users\<user>`, and
    /// `/Users/<user>`.
    pub user: String,
    /// Windows drive letter holding `Users\<user>` (uppercase ASCII letter,
    /// default `'C'`).
    pub windows_system_drive: char,
    /// Windows drive letter exposing the canonical POSIX root `/` (uppercase
    /// ASCII letter, default `'Z'`).
    pub windows_root_drive: char,
}

impl Default for HomeConfig {
    fn default() -> Self {
        Self::new("poly")
    }
}

impl HomeConfig {
    /// Create a home configuration for `user` with default drives (`C:` for
    /// Windows home, `Z:` for POSIX root).
    pub fn new(user: impl Into<String>) -> Self {
        Self { user: user.into(), windows_system_drive: 'C', windows_root_drive: 'Z' }
    }

    /// Validate that the configuration itself is safe and unambiguous.
    pub fn validate(&self) -> Result<(), PathError> {
        if self.user.is_empty() || self.user == "." || self.user == ".." || self.user.contains(['\0', '/', '\\']) {
            return Err(PathError::InvalidUserName);
        }
        if !self.windows_system_drive.is_ascii_alphabetic()
            || !self.windows_root_drive.is_ascii_alphabetic()
            || self.windows_system_drive.eq_ignore_ascii_case(&self.windows_root_drive)
        {
            return Err(PathError::InvalidUserName);
        }
        Ok(())
    }

    /// Home directory root path formatted for `world`.
    pub fn home_dir(&self, world: World) -> String {
        match world {
            World::Linux => format!("/home/{}", self.user),
            World::Windows => format!("{}:\\Users\\{}", self.windows_system_drive.to_ascii_uppercase(), self.user),
            World::MacOs => format!("/Users/{}", self.user),
        }
    }

    /// Expand a `~` or `~/...` shorthand into a canonical POSIX path.
    pub fn expand_tilde(&self, path: &str) -> Result<String, PathError> {
        self.validate()?;
        check_no_nul(path)?;
        let normalized = path.replace('\\', "/");
        if normalized == "~" {
            return Ok(self.home_dir(World::Linux));
        }
        if let Some(rest) = normalized.strip_prefix("~/") {
            let comps = normalize_components(rest)?;
            let mut out = self.home_dir(World::Linux);
            for c in comps {
                out.push('/');
                out.push_str(c);
            }
            return Ok(out);
        }
        Err(PathError::NotAbsolute)
    }

    /// Convert a path from `from` world into canonical Linux/Poly POSIX form.
    ///
    /// Also accepts `~` and `~/...` shorthand for any world.
    pub fn to_canonical(&self, path: &str, from: World) -> Result<String, PathError> {
        self.validate()?;
        check_no_nul(path)?;
        let trimmed = trim_line_endings(path);
        if trimmed.is_empty() {
            return Err(PathError::Empty);
        }
        if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
            return self.expand_tilde(trimmed);
        }
        match from {
            World::Linux => linux_to_canonical(trimmed),
            World::Windows => self.windows_to_canonical(trimmed),
            World::MacOs => self.macos_to_canonical(trimmed),
        }
    }

    /// Format a canonical Linux/Poly POSIX path for `target` world.
    pub fn from_canonical(&self, canonical: &str, target: World) -> Result<String, PathError> {
        self.validate()?;
        check_no_nul(canonical)?;
        let canonical = linux_to_canonical(trim_line_endings(canonical))?;
        match target {
            World::Linux => Ok(canonical),
            World::Windows => Ok(self.canonical_to_windows(&canonical)),
            World::MacOs => Ok(self.canonical_to_macos(&canonical)),
        }
    }

    /// Translate a path directly from `from` world to `to` world.
    pub fn translate(&self, path: &str, from: World, to: World) -> Result<String, PathError> {
        let canonical = self.to_canonical(path, from)?;
        self.from_canonical(&canonical, to)
    }

    /// Convert a path from `world` into an RFC 8089 `file://` URI.
    pub fn to_file_uri(&self, path: &str, from: World, target: World) -> Result<String, PathError> {
        let translated = self.translate(path, from, target)?;
        format_file_uri(&translated, target)
    }

    /// Parse an RFC 8089 `file://` URI originating from `source` world into a
    /// canonical Linux/Poly POSIX path.
    pub fn from_file_uri(&self, uri: &str, source: World) -> Result<String, PathError> {
        self.validate()?;
        check_no_nul(uri)?;
        let path = parse_file_uri(uri, source)?;
        self.to_canonical(&path, source)
    }

    /// Resolve a relative sub-path safely inside the user's home directory,
    /// rejecting absolute paths or `..` escapes out of home.
    pub fn resolve_in_home(&self, relative: &str, target: World) -> Result<String, PathError> {
        self.validate()?;
        check_no_nul(relative)?;
        let normalized = trim_line_endings(relative).replace('\\', "/");
        if normalized.starts_with('/') || starts_with_drive(&normalized) {
            return Err(PathError::TraversalEscape);
        }
        let comps = normalize_components(&normalized)?;
        let mut canonical = self.home_dir(World::Linux);
        for c in comps {
            canonical.push('/');
            canonical.push_str(c);
        }
        self.from_canonical(&canonical, target)
    }

    fn windows_to_canonical(&self, raw: &str) -> Result<String, PathError> {
        let s = raw.trim_start_matches('\u{feff}');
        // Strip Windows verbatim prefix `\\?\` or device prefix `\\.\`.
        let s = if let Some(rest) = s.strip_prefix("\\\\?\\UNC\\").or_else(|| s.strip_prefix("\\\\?\\unc\\")) {
            return unc_to_canonical(rest);
        } else if let Some(rest) = s.strip_prefix("\\\\?\\").or_else(|| s.strip_prefix("\\\\.\\")) {
            rest
        } else if let Some(rest) = s.strip_prefix("\\\\") {
            return unc_to_canonical(rest);
        } else if let Some(rest) = s.strip_prefix("//") {
            return unc_to_canonical(rest);
        } else {
            s
        };

        // Drive-letter path: `C:\...` or `C:/...` or bare `C:`.
        if starts_with_drive(s) {
            let bytes = s.as_bytes();
            let drive_upper = (bytes[0] as char).to_ascii_uppercase();
            let drive_lower = drive_upper.to_ascii_lowercase();
            let after_colon = &s[2..];
            if !after_colon.is_empty() && !after_colon.starts_with('\\') && !after_colon.starts_with('/') {
                // Drive-relative paths like `C:foo.txt` are not absolute.
                return Err(PathError::NotAbsolute);
            }
            let normalized = after_colon.replace('\\', "/");
            let comps = normalize_components(&normalized)?;

            // `Z:\...` maps directly to POSIX root `/...`.
            if drive_upper == self.windows_root_drive.to_ascii_uppercase() {
                return Ok(join_posix(&comps));
            }

            // `C:\Users\<user>[...]` maps to `/home/<user>[...]`.
            if drive_upper == self.windows_system_drive.to_ascii_uppercase()
                && comps.len() >= 2
                && comps[0].eq_ignore_ascii_case("Users")
                && comps[1].eq_ignore_ascii_case(&self.user)
            {
                let mut out = Vec::with_capacity(comps.len());
                out.push("home");
                out.push(self.user.as_str());
                out.extend_from_slice(&comps[2..]);
                return Ok(join_posix(&out));
            }

            // Any other drive path maps to `/mnt/<lower>[...]`.
            let mut out = format!("/mnt/{drive_lower}");
            for c in comps {
                out.push('/');
                out.push_str(c);
            }
            return Ok(out);
        }

        // Accept rooted slash paths for mixed Win32 callers (`/tmp/a` or `\tmp\a`).
        if s.starts_with('/') || s.starts_with('\\') {
            return linux_to_canonical(&s.replace('\\', "/"));
        }

        Err(PathError::NotAbsolute)
    }

    fn macos_to_canonical(&self, raw: &str) -> Result<String, PathError> {
        if !raw.starts_with('/') {
            return Err(PathError::NotAbsolute);
        }
        let comps = normalize_components(raw)?;

        // `/Users/<user>[...]` -> `/home/<user>[...]`
        if comps.len() >= 2 && comps[0] == "Users" && comps[1] == self.user {
            let mut out = Vec::with_capacity(comps.len());
            out.push("home");
            out.push(self.user.as_str());
            out.extend_from_slice(&comps[2..]);
            return Ok(join_posix(&out));
        }

        // `/private/{tmp,var,etc}[...]` -> `/{tmp,var,etc}[...]`
        if comps.len() >= 2 && comps[0] == "private" && matches!(comps[1], "tmp" | "var" | "etc") {
            return Ok(join_posix(&comps[1..]));
        }

        // `/Volumes/unc/<server>/<share>[...]` -> `/mnt/unc/<server>/<share>[...]`
        // `/Volumes/<name>[...]` -> `/mnt/<name>[...]`
        if !comps.is_empty() && comps[0] == "Volumes" {
            if comps.len() == 1 {
                return Ok(String::from("/mnt"));
            }
            let mut out = String::from("/mnt");
            for (idx, c) in comps[1..].iter().enumerate() {
                out.push('/');
                if idx == 0 && c.len() == 1 && c.as_bytes()[0].is_ascii_alphabetic() {
                    out.push((c.as_bytes()[0] as char).to_ascii_lowercase());
                } else {
                    out.push_str(c);
                }
            }
            return Ok(out);
        }

        Ok(join_posix(&comps))
    }

    fn canonical_to_windows(&self, canonical: &str) -> String {
        let comps = split_clean(canonical);
        let sys = self.windows_system_drive.to_ascii_uppercase();
        let root = self.windows_root_drive.to_ascii_uppercase();

        // `/home/<user>[...]` -> `C:\Users\<user>[...]`
        if comps.len() >= 2 && comps[0] == "home" && comps[1] == self.user {
            let mut out = format!("{sys}:\\Users\\{}", self.user);
            for c in &comps[2..] {
                out.push('\\');
                out.push_str(c);
            }
            return out;
        }

        // `/mnt/unc/<server>/<share>[...]` -> `\\<server>\<share>[...]`
        if comps.len() >= 4 && comps[0] == "mnt" && comps[1] == "unc" {
            let mut out = format!("\\\\{}\\{}", comps[2], comps[3]);
            for c in &comps[4..] {
                out.push('\\');
                out.push_str(c);
            }
            return out;
        }

        // `/mnt/<drive>[...]` where `<drive>` is a single ASCII letter distinct from root drive.
        if comps.len() >= 2 && comps[0] == "mnt" && comps[1].len() == 1 {
            let ch = comps[1].as_bytes()[0] as char;
            if ch.is_ascii_alphabetic() && ch.to_ascii_uppercase() != root {
                let drive = ch.to_ascii_uppercase();
                if comps.len() == 2 {
                    return format!("{drive}:\\");
                }
                let mut out = format!("{drive}:");
                for c in &comps[2..] {
                    out.push('\\');
                    out.push_str(c);
                }
                return out;
            }
        }

        // Everything else lives under `Z:\...`.
        if comps.is_empty() {
            return format!("{root}:\\");
        }
        let mut out = format!("{root}:");
        for c in comps {
            out.push('\\');
            out.push_str(c);
        }
        out
    }

    fn canonical_to_macos(&self, canonical: &str) -> String {
        let comps = split_clean(canonical);

        // `/home/<user>[...]` -> `/Users/<user>[...]`
        if comps.len() >= 2 && comps[0] == "home" && comps[1] == self.user {
            let mut out = format!("/Users/{}", self.user);
            for c in &comps[2..] {
                out.push('/');
                out.push_str(c);
            }
            return out;
        }

        // `/{tmp,var,etc}[...]` -> `/private/{tmp,var,etc}[...]`
        if !comps.is_empty() && matches!(comps[0], "tmp" | "var" | "etc") {
            let mut out = String::from("/private");
            for c in comps {
                out.push('/');
                out.push_str(c);
            }
            return out;
        }

        // `/mnt/<rest>` -> `/Volumes/<rest>`
        if !comps.is_empty() && comps[0] == "mnt" {
            let mut out = String::from("/Volumes");
            for c in &comps[1..] {
                out.push('/');
                out.push_str(c);
            }
            return out;
        }

        join_posix(&comps)
    }
}

/// Format an already-world-native absolute path as an RFC 8089 `file://` URI.
pub fn format_file_uri(path: &str, world: World) -> Result<String, PathError> {
    check_no_nul(path)?;
    if path.is_empty() {
        return Err(PathError::Empty);
    }
    match world {
        World::Windows => {
            // UNC: `\\server\share\rest` -> `file://server/share/rest`
            let rest = path
                .strip_prefix("\\\\?\\UNC\\")
                .or_else(|| path.strip_prefix("\\\\?\\unc\\"))
                .or_else(|| path.strip_prefix("\\\\"));
            if let Some(unc) = rest {
                let normalized = unc.replace('\\', "/");
                let mut out = String::from("file://");
                let mut parts = normalized.split('/').filter(|p| !p.is_empty());
                if let Some(host) = parts.next() {
                    encode_uri_segment(&mut out, host);
                    for seg in parts {
                        out.push('/');
                        encode_uri_segment(&mut out, seg);
                    }
                    return Ok(out);
                }
                return Err(PathError::InvalidUri);
            }

            let stripped = path.strip_prefix("\\\\?\\").or_else(|| path.strip_prefix("\\\\.\\")).unwrap_or(path);
            if !starts_with_drive(stripped) {
                return Err(PathError::NotAbsolute);
            }
            let drive = (stripped.as_bytes()[0] as char).to_ascii_uppercase();
            let after = stripped[2..].replace('\\', "/");
            let mut out = format!("file:///{drive}:");
            let segs: Vec<&str> = after.split('/').filter(|s| !s.is_empty()).collect();
            if segs.is_empty() {
                out.push('/');
            } else {
                for seg in segs {
                    out.push('/');
                    encode_uri_segment(&mut out, seg);
                }
            }
            Ok(out)
        }
        World::Linux | World::MacOs => {
            if !path.starts_with('/') {
                return Err(PathError::NotAbsolute);
            }
            let mut out = String::from("file://");
            let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
            if segs.is_empty() {
                out.push('/');
            } else {
                for seg in segs {
                    out.push('/');
                    encode_uri_segment(&mut out, seg);
                }
            }
            Ok(out)
        }
    }
}

/// Parse an RFC 8089 `file://` URI into a world-native path string.
pub fn parse_file_uri(uri: &str, world: World) -> Result<String, PathError> {
    check_no_nul(uri)?;
    let trimmed = trim_line_endings(uri);
    if trimmed.len() < 7 || !trimmed[..7].eq_ignore_ascii_case("file://") {
        return Err(PathError::InvalidUri);
    }
    let after_scheme = &trimmed[7..];
    let (authority, raw_path) = match after_scheme.find('/') {
        Some(idx) => (&after_scheme[..idx], &after_scheme[idx..]),
        None => (after_scheme, ""),
    };

    let decoded_path = percent_decode(raw_path)?;
    check_no_nul(&decoded_path)?;

    if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
        let host = percent_decode(authority)?;
        check_no_nul(&host)?;
        // Reject authority tricks that inject separators.
        if host.contains(['/', '\\']) {
            return Err(PathError::InvalidUri);
        }
        match world {
            World::Windows => {
                let win_tail = decoded_path.replace('/', "\\");
                return Ok(format!("\\\\{host}{win_tail}"));
            }
            World::Linux => return Ok(format!("/mnt/unc/{host}{decoded_path}")),
            World::MacOs => return Ok(format!("/Volumes/unc/{host}{decoded_path}")),
        }
    }

    if decoded_path.is_empty() {
        return Err(PathError::InvalidUri);
    }

    match world {
        World::Windows => {
            // Standard `file:///C:/Users/...` (leading slash before drive letter).
            let p = decoded_path.strip_prefix('/').unwrap_or(&decoded_path);
            if starts_with_drive(p) { Ok(p.replace('/', "\\")) } else { Ok(decoded_path.replace('/', "\\")) }
        }
        World::Linux | World::MacOs => {
            if decoded_path.starts_with('/') {
                Ok(decoded_path)
            } else {
                Err(PathError::InvalidUri)
            }
        }
    }
}

fn check_no_nul(s: &str) -> Result<(), PathError> {
    if s.contains('\0') {
        return Err(PathError::ContainsNul);
    }
    Ok(())
}

fn trim_line_endings(s: &str) -> &str {
    s.trim_end_matches(['\r', '\n'])
}

fn starts_with_drive(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn linux_to_canonical(raw: &str) -> Result<String, PathError> {
    if !raw.starts_with('/') {
        return Err(PathError::NotAbsolute);
    }
    let comps = normalize_components(raw)?;
    Ok(join_posix(&comps))
}

fn unc_to_canonical(rest: &str) -> Result<String, PathError> {
    let normalized = rest.replace('\\', "/");
    let comps = normalize_components(&normalized)?;
    if comps.len() < 2 {
        return Err(PathError::NotAbsolute);
    }
    let mut out = format!("/mnt/unc/{}/{}", comps[0], comps[1]);
    for c in &comps[2..] {
        out.push('/');
        out.push_str(c);
    }
    Ok(out)
}

/// Normalize slash-separated path components, resolving `.` and `..`.
/// Returns [`PathError::TraversalEscape`] if `..` climbs above root.
fn normalize_components(path: &str) -> Result<Vec<&str>, PathError> {
    let mut out = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => continue,
            ".." => {
                if out.pop().is_none() {
                    return Err(PathError::TraversalEscape);
                }
            }
            seg => out.push(seg),
        }
    }
    Ok(out)
}

fn split_clean(path: &str) -> Vec<&str> {
    path.split('/').filter(|s| !s.is_empty()).collect()
}

fn join_posix(comps: &[&str]) -> String {
    if comps.is_empty() {
        return String::from("/");
    }
    let mut out = String::new();
    for c in comps {
        out.push('/');
        out.push_str(c);
    }
    out
}

/// RFC 3986 unreserved + sub-delims kept unencoded inside path segments.
fn is_uri_segment_safe(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'-' | b'.' | b'_' | b'~' | b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b'=' | b'@'
        )
}

fn encode_uri_segment(out: &mut String, seg: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &b in seg.as_bytes() {
        if is_uri_segment_safe(b) {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(input: &str) -> Result<String, PathError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(PathError::InvalidPercentEncoding);
            }
            let hi = hex_val(bytes[i + 1]).ok_or(PathError::InvalidPercentEncoding)?;
            let lo = hex_val(bytes[i + 2]).ok_or(PathError::InvalidPercentEncoding)?;
            let val = (hi << 4) | lo;
            if val == 0 {
                return Err(PathError::ContainsNul);
            }
            out.push(val);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| PathError::InvalidUtf8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> HomeConfig {
        HomeConfig::new("alice")
    }

    #[test]
    fn home_round_trip_all_three_worlds() {
        let c = cfg();
        let linux = "/home/alice/Documents/report.pdf";
        let win = c.translate(linux, World::Linux, World::Windows).unwrap();
        let mac = c.translate(linux, World::Linux, World::MacOs).unwrap();

        assert_eq!(win, r"C:\Users\alice\Documents\report.pdf");
        assert_eq!(mac, "/Users/alice/Documents/report.pdf");

        assert_eq!(c.translate(&win, World::Windows, World::Linux).unwrap(), linux);
        assert_eq!(c.translate(&win, World::Windows, World::MacOs).unwrap(), mac);
        assert_eq!(c.translate(&mac, World::MacOs, World::Linux).unwrap(), linux);
        assert_eq!(c.translate(&mac, World::MacOs, World::Windows).unwrap(), win);
    }

    #[test]
    fn home_root_and_tilde() {
        let c = cfg();
        assert_eq!(c.expand_tilde("~").unwrap(), "/home/alice");
        assert_eq!(c.expand_tilde("~/Downloads/a.zip").unwrap(), "/home/alice/Downloads/a.zip");
        assert_eq!(c.translate("~", World::Linux, World::Windows).unwrap(), r"C:\Users\alice");
        assert_eq!(c.translate("~", World::Linux, World::MacOs).unwrap(), "/Users/alice");
        assert_eq!(
            c.translate(r"c:\users\ALICE\Desktop", World::Windows, World::Linux).unwrap(),
            "/home/alice/Desktop"
        );
    }

    #[test]
    fn tmp_var_etc_and_drives_round_trip() {
        let c = cfg();
        assert_eq!(c.translate("/tmp/foo", World::Linux, World::Windows).unwrap(), r"Z:\tmp\foo");
        assert_eq!(c.translate("/tmp/foo", World::Linux, World::MacOs).unwrap(), "/private/tmp/foo");
        assert_eq!(c.translate("/private/tmp/foo", World::MacOs, World::Linux).unwrap(), "/tmp/foo");
        assert_eq!(c.translate(r"Z:\tmp\foo", World::Windows, World::MacOs).unwrap(), "/private/tmp/foo");

        assert_eq!(c.translate("/etc/hosts", World::Linux, World::MacOs).unwrap(), "/private/etc/hosts");
        assert_eq!(c.translate("/private/var/log/x", World::MacOs, World::Linux).unwrap(), "/var/log/x");

        assert_eq!(c.translate("/mnt/d/Code/main.rs", World::Linux, World::Windows).unwrap(), r"D:\Code\main.rs");
        assert_eq!(c.translate(r"D:\Code\main.rs", World::Windows, World::Linux).unwrap(), "/mnt/d/Code/main.rs");
        assert_eq!(c.translate(r"D:\Code\main.rs", World::Windows, World::MacOs).unwrap(), "/Volumes/d/Code/main.rs");
        assert_eq!(c.translate("/Volumes/d/Code/main.rs", World::MacOs, World::Windows).unwrap(), r"D:\Code\main.rs");

        assert_eq!(
            c.translate(r"C:\Program Files\App\app.exe", World::Windows, World::Linux).unwrap(),
            "/mnt/c/Program Files/App/app.exe"
        );
        assert_eq!(
            c.translate("/mnt/c/Program Files/App/app.exe", World::Linux, World::Windows).unwrap(),
            r"C:\Program Files\App\app.exe"
        );
    }

    #[test]
    fn verbatim_and_unc_paths() {
        let c = cfg();
        assert_eq!(
            c.translate(r"\\?\C:\Users\alice\notes.txt", World::Windows, World::Linux).unwrap(),
            "/home/alice/notes.txt"
        );
        assert_eq!(
            c.translate(r"\\?\UNC\fileserver\shared\deck.pptx", World::Windows, World::Linux).unwrap(),
            "/mnt/unc/fileserver/shared/deck.pptx"
        );
        assert_eq!(
            c.translate(r"\\fileserver\shared\deck.pptx", World::Windows, World::MacOs).unwrap(),
            "/Volumes/unc/fileserver/shared/deck.pptx"
        );
        assert_eq!(
            c.translate("/mnt/unc/fileserver/shared/deck.pptx", World::Linux, World::Windows).unwrap(),
            r"\\fileserver\shared\deck.pptx"
        );
    }

    #[test]
    fn file_uri_special_chars_and_unicode() {
        let c = cfg();
        let src = "/home/alice/My Docs/résumé #1 (final)?.pdf";
        let lin_uri = c.to_file_uri(src, World::Linux, World::Linux).unwrap();
        let win_uri = c.to_file_uri(src, World::Linux, World::Windows).unwrap();
        let mac_uri = c.to_file_uri(src, World::Linux, World::MacOs).unwrap();

        assert_eq!(lin_uri, "file:///home/alice/My%20Docs/r%C3%A9sum%C3%A9%20%231%20(final)%3F.pdf");
        assert_eq!(win_uri, "file:///C:/Users/alice/My%20Docs/r%C3%A9sum%C3%A9%20%231%20(final)%3F.pdf");
        assert_eq!(mac_uri, "file:///Users/alice/My%20Docs/r%C3%A9sum%C3%A9%20%231%20(final)%3F.pdf");

        assert_eq!(c.from_file_uri(&lin_uri, World::Linux).unwrap(), src);
        assert_eq!(c.from_file_uri(&win_uri, World::Windows).unwrap(), src);
        assert_eq!(c.from_file_uri(&mac_uri, World::MacOs).unwrap(), src);

        let unc_uri = c.to_file_uri(r"\\srv\share\a b.txt", World::Windows, World::Windows).unwrap();
        assert_eq!(unc_uri, "file://srv/share/a%20b.txt");
        assert_eq!(c.from_file_uri(&unc_uri, World::Windows).unwrap(), "/mnt/unc/srv/share/a b.txt");
    }

    #[test]
    fn security_checks_reject_nul_and_traversal() {
        let c = cfg();
        assert_eq!(c.to_canonical("/home/alice/a\0b", World::Linux), Err(PathError::ContainsNul));
        assert_eq!(c.from_file_uri("file:///tmp/bad%00name", World::Linux), Err(PathError::ContainsNul));
        assert_eq!(c.to_canonical("/home/alice/../../../etc/passwd", World::Linux), Err(PathError::TraversalEscape));
        assert_eq!(c.to_canonical(r"C:\..\..\Windows\System32", World::Windows), Err(PathError::TraversalEscape));
        assert_eq!(c.resolve_in_home("../bob/secret", World::Linux), Err(PathError::TraversalEscape));
        assert_eq!(c.resolve_in_home("/etc/shadow", World::Linux), Err(PathError::TraversalEscape));
        assert_eq!(
            c.resolve_in_home("Documents/notes.md", World::Windows).unwrap(),
            r"C:\Users\alice\Documents\notes.md"
        );
        assert_eq!(c.from_file_uri("file:///tmp/%ZZ", World::Linux), Err(PathError::InvalidPercentEncoding));
        assert_eq!(c.from_file_uri("http://example.com/a", World::Linux), Err(PathError::InvalidUri));
    }

    #[test]
    fn rejects_relative_and_invalid_user() {
        let c = cfg();
        assert_eq!(c.to_canonical("relative/path.txt", World::Linux), Err(PathError::NotAbsolute));
        assert_eq!(c.to_canonical("C:relative.txt", World::Windows), Err(PathError::NotAbsolute));
        assert_eq!(HomeConfig::new("a/b").validate(), Err(PathError::InvalidUserName));
        assert_eq!(HomeConfig::new("").validate(), Err(PathError::InvalidUserName));
    }
}
