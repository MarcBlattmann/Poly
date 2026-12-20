//! Unified cross-world file picker request, filter, and response contract.
//!
//! Normalizes Open/Save dialog requests from:
//! - **Linux XDG Desktop Portal** (`org.freedesktop.portal.FileChooser`):
//!   `Filter` rule kind `0` (glob) and `1` (MIME type).
//! - **Windows `OPENFILENAMEW` / `IFileDialog`**:
//!   UTF-16LE double-NUL filter pairs (`"Text Files\0*.txt;*.md\0All Files\0*.*\0\0"`).
//! - **macOS `NSOpenPanel` / `NSSavePanel`**:
//!   `allowedContentTypes` / Uniform Type Identifiers (e.g. `public.plain-text`,
//!   `public.png`, `com.adobe.pdf`).
//!
//! Selected paths are mapped back from Poly's canonical POSIX layout into the
//! caller's personality path format through [`HomeConfig`].

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use crate::home::{HomeConfig, PathError, World};

/// Kind of dialog requested by the calling application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerMode {
    /// Open one existing file.
    OpenFile,
    /// Open multiple existing files.
    OpenMultipleFiles,
    /// Pick an existing directory.
    SelectDirectory,
    /// Save to a new or existing file path.
    SaveFile,
}

/// XDG Desktop Portal `FileChooser` filter rule kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortalFilterKind {
    /// Glob pattern (e.g. `"*.png"`), portal code `0`.
    Glob = 0,
    /// MIME type (e.g. `"image/png"`), portal code `1`.
    MimeType = 1,
}

/// One XDG Desktop Portal filter tuple: `(label, [(kind, value), ...])`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortalFilter {
    pub label: String,
    pub rules: Vec<(PortalFilterKind, String)>,
}

/// Normalized cross-world file type filter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileFilter {
    /// Human-readable description shown in the picker dropdown.
    pub label: String,
    /// Filename glob patterns (e.g. `"*.txt"`, `"*.*"`).
    pub patterns: Vec<String>,
    /// MIME types (e.g. `"text/plain"`).
    pub mime_types: Vec<String>,
    /// Apple Uniform Type Identifiers (e.g. `"public.plain-text"`).
    pub utis: Vec<String>,
}

impl FileFilter {
    /// Construct a filter from glob patterns and populate known MIME types and UTIs.
    pub fn from_globs(label: impl Into<String>, patterns: Vec<String>) -> Self {
        let mut mime_types = Vec::new();
        let mut utis = Vec::new();
        for pat in &patterns {
            if let Some(ext) = extension_from_glob(pat)
                && let Some(info) = lookup_by_extension(&ext)
            {
                push_unique(&mut mime_types, info.mime);
                push_unique(&mut utis, info.uti);
            }
        }
        Self { label: label.into(), patterns, mime_types, utis }
    }

    /// Construct a filter from MIME types and populate known globs and UTIs.
    pub fn from_mimes(label: impl Into<String>, mime_types: Vec<String>) -> Self {
        let mut patterns = Vec::new();
        let mut utis = Vec::new();
        for mime in &mime_types {
            for info in KNOWN_TYPES {
                if info.mime.eq_ignore_ascii_case(mime) {
                    push_unique(&mut patterns, info.glob);
                    push_unique(&mut utis, info.uti);
                }
            }
        }
        Self { label: label.into(), patterns, mime_types, utis }
    }

    /// Construct a filter from macOS UTIs and populate known globs and MIME types.
    pub fn from_utis(label: impl Into<String>, utis: Vec<String>) -> Self {
        let mut patterns = Vec::new();
        let mut mime_types = Vec::new();
        for uti in &utis {
            for info in KNOWN_TYPES {
                if info.uti.eq_ignore_ascii_case(uti) {
                    push_unique(&mut patterns, info.glob);
                    push_unique(&mut mime_types, info.mime);
                }
            }
        }
        Self { label: label.into(), patterns, mime_types, utis }
    }

    /// Whether `file_name` matches any glob pattern in this filter (case-insensitive).
    pub fn matches(&self, file_name: &str) -> bool {
        if self.patterns.is_empty() {
            return true;
        }
        self.patterns.iter().any(|p| glob_matches(p, file_name))
    }

    /// Convert to an XDG Desktop Portal [`PortalFilter`].
    pub fn to_portal(&self) -> PortalFilter {
        let mut rules = Vec::with_capacity(self.patterns.len() + self.mime_types.len());
        for p in &self.patterns {
            rules.push((PortalFilterKind::Glob, p.clone()));
        }
        for m in &self.mime_types {
            rules.push((PortalFilterKind::MimeType, m.clone()));
        }
        PortalFilter { label: self.label.clone(), rules }
    }

    /// First non-wildcard extension implied by this filter (e.g. `"txt"`).
    pub fn default_extension(&self) -> Option<String> {
        self.patterns.iter().find_map(|p| extension_from_glob(p))
    }
}

/// Unified file picker request handed to Poly's native file chooser UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerRequest {
    /// World of the calling app (used to format the returned paths).
    pub caller_world: World,
    /// Open / multi-open / folder / save mode.
    pub mode: PickerMode,
    /// Dialog title shown by Poly's picker window.
    pub title: String,
    /// Optional starting directory in canonical POSIX form.
    pub initial_dir: Option<String>,
    /// Optional pre-filled file name (typically for Save dialogs).
    pub default_name: Option<String>,
    /// Optional default extension appended on Save when no extension is typed.
    pub default_extension: Option<String>,
    /// Available file filters.
    pub filters: Vec<FileFilter>,
    /// Zero-based index into `filters` initially active.
    pub active_filter: usize,
}

/// Parameters extracted from a Windows `OPENFILENAMEW` / `IFileDialog` request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Win32PickerSpec<'a> {
    pub mode: PickerMode,
    pub title: &'a str,
    pub initial_dir: Option<&'a str>,
    pub default_name: Option<&'a str>,
    pub default_ext: Option<&'a str>,
    /// Double-NUL-terminated UTF-16LE filter list (`lpstrFilter`).
    pub raw_filter_utf16: &'a [u16],
    /// One-based index into the filter list (`nFilterIndex`).
    pub filter_index_1based: usize,
}

impl PickerRequest {
    /// Build a unified request from a Linux XDG Desktop Portal `FileChooser` call.
    pub fn from_portal(
        mode: PickerMode,
        title: impl Into<String>,
        current_folder: Option<&str>,
        current_name: Option<&str>,
        filters: &[PortalFilter],
        home: &HomeConfig,
    ) -> Result<Self, PathError> {
        let initial_dir = match current_folder {
            Some(dir) if !dir.is_empty() => Some(home.to_canonical(dir, World::Linux)?),
            _ => None,
        };
        let converted: Vec<FileFilter> = filters
            .iter()
            .map(|pf| {
                let mut f = FileFilter {
                    label: pf.label.clone(),
                    patterns: Vec::new(),
                    mime_types: Vec::new(),
                    utis: Vec::new(),
                };
                for (kind, val) in &pf.rules {
                    match kind {
                        PortalFilterKind::Glob => {
                            if !f.patterns.contains(val) {
                                f.patterns.push(val.clone());
                            }
                            if let Some(ext) = extension_from_glob(val)
                                && let Some(info) = lookup_by_extension(&ext)
                            {
                                push_unique(&mut f.mime_types, info.mime);
                                push_unique(&mut f.utis, info.uti);
                            }
                        }
                        PortalFilterKind::MimeType => {
                            if !f.mime_types.contains(val) {
                                f.mime_types.push(val.clone());
                            }
                            for info in KNOWN_TYPES {
                                if info.mime.eq_ignore_ascii_case(val) {
                                    push_unique(&mut f.patterns, info.glob);
                                    push_unique(&mut f.utis, info.uti);
                                }
                            }
                        }
                    }
                }
                f
            })
            .collect();

        Ok(Self {
            caller_world: World::Linux,
            mode,
            title: title.into(),
            initial_dir,
            default_name: current_name.map(String::from),
            default_extension: converted.first().and_then(FileFilter::default_extension),
            filters: converted,
            active_filter: 0,
        })
    }

    /// Build a unified request from a Windows `OPENFILENAMEW` / `IFileDialog` call.
    pub fn from_win32(spec: &Win32PickerSpec<'_>, home: &HomeConfig) -> Result<Self, PathError> {
        let initial = match spec.initial_dir {
            Some(dir) if !dir.is_empty() => Some(home.to_canonical(dir, World::Windows)?),
            _ => None,
        };
        let filters = parse_win32_filter(spec.raw_filter_utf16);
        let active_filter = spec.filter_index_1based.saturating_sub(1).min(filters.len().saturating_sub(1));
        let ext = spec
            .default_ext
            .map(|e| e.trim_start_matches('.').to_string())
            .filter(|e| !e.is_empty())
            .or_else(|| filters.get(active_filter).and_then(FileFilter::default_extension));

        Ok(Self {
            caller_world: World::Windows,
            mode: spec.mode,
            title: spec.title.to_string(),
            initial_dir: initial,
            default_name: spec.default_name.map(String::from),
            default_extension: ext,
            filters,
            active_filter,
        })
    }

    /// Build a unified request from a macOS `NSOpenPanel` / `NSSavePanel` call.
    pub fn from_macos(
        mode: PickerMode,
        title: impl Into<String>,
        directory_url: Option<&str>,
        name_field: Option<&str>,
        allowed_utis: &[&str],
        home: &HomeConfig,
    ) -> Result<Self, PathError> {
        let initial_dir = match directory_url {
            Some(dir) if !dir.is_empty() => {
                if dir.len() >= 7 && dir[..7].eq_ignore_ascii_case("file://") {
                    Some(home.from_file_uri(dir, World::MacOs)?)
                } else {
                    Some(home.to_canonical(dir, World::MacOs)?)
                }
            }
            _ => None,
        };
        let filters = if allowed_utis.is_empty() {
            Vec::new()
        } else {
            let utis = allowed_utis.iter().map(|s| (*s).to_string()).collect();
            vec![FileFilter::from_utis("Allowed Files", utis)]
        };
        let default_extension = filters.first().and_then(FileFilter::default_extension);

        Ok(Self {
            caller_world: World::MacOs,
            mode,
            title: title.into(),
            initial_dir,
            default_name: name_field.map(String::from),
            default_extension,
            filters,
            active_filter: 0,
        })
    }

    /// Export this request's filters as XDG Desktop Portal filter tuples.
    pub fn to_portal_filters(&self) -> Vec<PortalFilter> {
        self.filters.iter().map(FileFilter::to_portal).collect()
    }

    /// Export this request's filters as a Windows `OPENFILENAMEW.lpstrFilter`
    /// UTF-16 double-NUL buffer.
    pub fn to_win32_filter(&self) -> Vec<u16> {
        format_win32_filter(&self.filters)
    }

    /// Export the union of UTIs across this request's filters for macOS
    /// `allowedContentTypes`.
    pub fn to_macos_utis(&self) -> Vec<String> {
        let mut out = Vec::new();
        for f in &self.filters {
            for u in &f.utis {
                push_unique(&mut out, u);
            }
        }
        out
    }

    /// Test whether a candidate filename matches the currently active filter
    /// (or any filter when `filters` is empty).
    pub fn matches_active_filter(&self, file_name: &str) -> bool {
        match self.filters.get(self.active_filter) {
            Some(f) => f.matches(file_name),
            None => true,
        }
    }
}

/// Outcome selected by the user in Poly's unified file picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerResult {
    /// User cancelled the dialog.
    Cancelled,
    /// User confirmed one or more paths (canonical POSIX form).
    Selected(Vec<String>),
}

/// Mapped response returned to the calling application in its native path format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerResponse {
    /// User cancelled the dialog.
    Cancelled,
    /// Selected paths formatted for the caller's [`World`].
    Selected {
        world: World,
        paths: Vec<String>,
        /// Also provided as RFC 8089 `file://` URIs (used by Portal and macOS panels).
        uris: Vec<String>,
    },
}

impl PickerResponse {
    /// Translate a canonical [`PickerResult`] back into the calling app's world
    /// conventions, enforcing path safety checks and optional Save default extension.
    pub fn from_result(request: &PickerRequest, result: &PickerResult, home: &HomeConfig) -> Result<Self, PathError> {
        match result {
            PickerResult::Cancelled => Ok(Self::Cancelled),
            PickerResult::Selected(raw_paths) => {
                let mut paths = Vec::with_capacity(raw_paths.len());
                let mut uris = Vec::with_capacity(raw_paths.len());
                for p in raw_paths {
                    let mut canonical = home.to_canonical(p, World::Linux)?;
                    if request.mode == PickerMode::SaveFile
                        && let Some(ext) = request.default_extension.as_deref()
                        && !has_extension(&canonical)
                        && !ext.is_empty()
                    {
                        canonical.push('.');
                        canonical.push_str(ext);
                    }
                    let native = home.from_canonical(&canonical, request.caller_world)?;
                    let uri = home.to_file_uri(&canonical, World::Linux, request.caller_world)?;
                    paths.push(native);
                    uris.push(uri);
                }
                Ok(Self::Selected { world: request.caller_world, paths, uris })
            }
        }
    }
}

/// Parse a Windows `OPENFILENAMEW.lpstrFilter` UTF-16 buffer into [`FileFilter`] entries.
///
/// Format: pairs of NUL-terminated strings `(description, "*.txt;*.md")`,
/// terminated by a final NUL (`\0\0`).
pub fn parse_win32_filter(raw: &[u16]) -> Vec<FileFilter> {
    let mut out = Vec::new();
    let mut parts = raw.split(|&c| c == 0);
    while let (Some(desc_u16), Some(pat_u16)) = (parts.next(), parts.next()) {
        if desc_u16.is_empty() || pat_u16.is_empty() {
            break;
        }
        let desc = String::from_utf16_lossy(desc_u16);
        let pat_str = String::from_utf16_lossy(pat_u16);
        let patterns: Vec<String> =
            pat_str.split(';').map(|s| s.trim()).filter(|s| !s.is_empty()).map(String::from).collect();
        if !patterns.is_empty() {
            out.push(FileFilter::from_globs(desc, patterns));
        }
    }
    out
}

/// Format [`FileFilter`] entries into a Windows `OPENFILENAMEW.lpstrFilter`
/// double-NUL-terminated UTF-16 buffer.
pub fn format_win32_filter(filters: &[FileFilter]) -> Vec<u16> {
    let mut out = Vec::new();
    for f in filters {
        if f.patterns.is_empty() {
            continue;
        }
        out.extend(f.label.encode_utf16());
        out.push(0);
        let joined = f.patterns.join(";");
        out.extend(joined.encode_utf16());
        out.push(0);
    }
    out.push(0);
    out
}

/// Case-insensitive wildcard match supporting `*` and `?`.
/// Matches Win32/POSIX file dialog semantics (`*.*` matches names with or without a dot).
pub fn glob_matches(pattern: &str, name: &str) -> bool {
    if pattern == "*.*" || pattern == "*" {
        return true;
    }
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    let (mut pi, mut ni) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ni = 0usize;

    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || eq_ignore_case(p[pi], n[ni])) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ni = ni;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ni += 1;
            ni = star_ni;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

// ---------------------------------------------------------------------------
// Extension <-> MIME <-> UTI mapping table
// ---------------------------------------------------------------------------

struct KnownType {
    ext: &'static str,
    glob: &'static str,
    mime: &'static str,
    uti: &'static str,
}

const KNOWN_TYPES: &[KnownType] = &[
    KnownType { ext: "txt", glob: "*.txt", mime: "text/plain", uti: "public.plain-text" },
    KnownType { ext: "md", glob: "*.md", mime: "text/markdown", uti: "net.daringfireball.markdown" },
    KnownType { ext: "csv", glob: "*.csv", mime: "text/csv", uti: "public.comma-separated-values-text" },
    KnownType { ext: "json", glob: "*.json", mime: "application/json", uti: "public.json" },
    KnownType { ext: "xml", glob: "*.xml", mime: "application/xml", uti: "public.xml" },
    KnownType { ext: "html", glob: "*.html", mime: "text/html", uti: "public.html" },
    KnownType { ext: "css", glob: "*.css", mime: "text/css", uti: "public.css" },
    KnownType { ext: "js", glob: "*.js", mime: "text/javascript", uti: "com.netscape.javascript-source" },
    KnownType { ext: "rs", glob: "*.rs", mime: "text/rust", uti: "public.source-code" },
    KnownType { ext: "c", glob: "*.c", mime: "text/x-c", uti: "public.c-source" },
    KnownType { ext: "h", glob: "*.h", mime: "text/x-chdr", uti: "public.c-header" },
    KnownType { ext: "pdf", glob: "*.pdf", mime: "application/pdf", uti: "com.adobe.pdf" },
    KnownType { ext: "rtf", glob: "*.rtf", mime: "application/rtf", uti: "public.rtf" },
    KnownType { ext: "png", glob: "*.png", mime: "image/png", uti: "public.png" },
    KnownType { ext: "jpg", glob: "*.jpg", mime: "image/jpeg", uti: "public.jpeg" },
    KnownType { ext: "jpeg", glob: "*.jpeg", mime: "image/jpeg", uti: "public.jpeg" },
    KnownType { ext: "gif", glob: "*.gif", mime: "image/gif", uti: "com.compuserve.gif" },
    KnownType { ext: "bmp", glob: "*.bmp", mime: "image/bmp", uti: "com.microsoft.bmp" },
    KnownType { ext: "tif", glob: "*.tif", mime: "image/tiff", uti: "public.tiff" },
    KnownType { ext: "tiff", glob: "*.tiff", mime: "image/tiff", uti: "public.tiff" },
    KnownType { ext: "svg", glob: "*.svg", mime: "image/svg+xml", uti: "public.svg-image" },
    KnownType { ext: "webp", glob: "*.webp", mime: "image/webp", uti: "org.webmproject.webp" },
    KnownType { ext: "zip", glob: "*.zip", mime: "application/zip", uti: "public.zip-archive" },
    KnownType { ext: "tar", glob: "*.tar", mime: "application/x-tar", uti: "public.tar-archive" },
    KnownType { ext: "gz", glob: "*.gz", mime: "application/gzip", uti: "org.gnu.gnu-zip-archive" },
    KnownType { ext: "mp3", glob: "*.mp3", mime: "audio/mpeg", uti: "public.mp3" },
    KnownType { ext: "wav", glob: "*.wav", mime: "audio/wav", uti: "com.microsoft.waveform-audio" },
    KnownType { ext: "mp4", glob: "*.mp4", mime: "video/mp4", uti: "public.mpeg-4" },
    KnownType { ext: "mov", glob: "*.mov", mime: "video/quicktime", uti: "com.apple.quicktime-movie" },
    KnownType {
        ext: "exe",
        glob: "*.exe",
        mime: "application/vnd.microsoft.portable-executable",
        uti: "com.microsoft.windows-executable",
    },
    KnownType { ext: "dmg", glob: "*.dmg", mime: "application/x-apple-diskimage", uti: "com.apple.disk-image-udif" },
    KnownType {
        ext: "deb",
        glob: "*.deb",
        mime: "application/vnd.debian.binary-package",
        uti: "org.debian.deb-archive",
    },
    KnownType { ext: "rpm", glob: "*.rpm", mime: "application/x-rpm", uti: "org.rpm.package" },
];

fn lookup_by_extension(ext: &str) -> Option<&'static KnownType> {
    KNOWN_TYPES.iter().find(|t| t.ext.eq_ignore_ascii_case(ext))
}

fn extension_from_glob(pattern: &str) -> Option<String> {
    let dot = pattern.rfind('.')?;
    let ext = &pattern[dot + 1..];
    if ext.is_empty() || ext.contains(['*', '?']) {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

fn has_extension(path: &str) -> bool {
    let base = path.rsplit('/').next().unwrap_or(path);
    match base.rfind('.') {
        Some(idx) => idx > 0 && idx + 1 < base.len(),
        None => false,
    }
}

fn push_unique(vec: &mut Vec<String>, item: &str) {
    if !vec.iter().any(|existing| existing == item) {
        vec.push(item.to_string());
    }
}

fn eq_ignore_case(a: char, b: char) -> bool {
    a.eq_ignore_ascii_case(&b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> HomeConfig {
        HomeConfig::new("alice")
    }

    #[test]
    fn win32_filter_round_trip_and_translation() {
        let raw: Vec<u16> = "Text Files\0*.txt;*.md\0Images\0*.png;*.jpg\0All Files\0*.*\0\0".encode_utf16().collect();
        let req = PickerRequest::from_win32(
            &Win32PickerSpec {
                mode: PickerMode::OpenMultipleFiles,
                title: "Open Document",
                initial_dir: Some(r"C:\Users\alice\Documents"),
                default_name: None,
                default_ext: None,
                raw_filter_utf16: &raw,
                filter_index_1based: 1,
            },
            &home(),
        )
        .unwrap();

        assert_eq!(req.initial_dir.as_deref(), Some("/home/alice/Documents"));
        assert_eq!(req.filters.len(), 3);
        assert_eq!(req.default_extension.as_deref(), Some("txt"));
        assert!(req.matches_active_filter("README.MD"));
        assert!(!req.matches_active_filter("photo.png"));

        // Export to Portal and macOS UTIs.
        let portal = req.to_portal_filters();
        assert_eq!(portal[0].label, "Text Files");
        assert!(portal[0].rules.contains(&(PortalFilterKind::Glob, String::from("*.txt"))));
        assert!(portal[0].rules.contains(&(PortalFilterKind::MimeType, String::from("text/plain"))));

        let utis = req.to_macos_utis();
        assert!(utis.contains(&String::from("public.plain-text")));
        assert!(utis.contains(&String::from("public.png")));
        assert!(utis.contains(&String::from("public.jpeg")));

        // Round-trip back to Win32 UTF-16 double-NUL format.
        assert_eq!(req.to_win32_filter(), raw);

        // Map selected canonical paths back to Windows format + file URIs.
        let resp = PickerResponse::from_result(
            &req,
            &PickerResult::Selected(vec![
                String::from("/home/alice/Documents/notes.md"),
                String::from("/tmp/draft.txt"),
            ]),
            &home(),
        )
        .unwrap();
        assert_eq!(
            resp,
            PickerResponse::Selected {
                world: World::Windows,
                paths: vec![String::from(r"C:\Users\alice\Documents\notes.md"), String::from(r"Z:\tmp\draft.txt"),],
                uris: vec![
                    String::from("file:///C:/Users/alice/Documents/notes.md"),
                    String::from("file:///Z:/tmp/draft.txt"),
                ],
            }
        );
    }

    #[test]
    fn portal_request_and_save_default_extension() {
        let filters = vec![PortalFilter {
            label: String::from("Portable Document"),
            rules: vec![(PortalFilterKind::MimeType, String::from("application/pdf"))],
        }];
        let req = PickerRequest::from_portal(
            PickerMode::SaveFile,
            "Export PDF",
            Some("/home/alice/Desktop"),
            Some("report"),
            &filters,
            &home(),
        )
        .unwrap();

        assert_eq!(req.default_extension.as_deref(), Some("pdf"));
        assert!(req.matches_active_filter("annual.PDF"));
        assert!(!req.matches_active_filter("annual.txt"));

        let resp = PickerResponse::from_result(
            &req,
            &PickerResult::Selected(vec![String::from("/home/alice/Desktop/report")]),
            &home(),
        )
        .unwrap();
        assert_eq!(
            resp,
            PickerResponse::Selected {
                world: World::Linux,
                paths: vec![String::from("/home/alice/Desktop/report.pdf")],
                uris: vec![String::from("file:///home/alice/Desktop/report.pdf")],
            }
        );
    }

    #[test]
    fn macos_panel_utis_and_result_mapping() {
        let req = PickerRequest::from_macos(
            PickerMode::OpenFile,
            "Choose Image",
            Some("file:///Users/alice/Pictures"),
            None,
            &["public.png", "public.tiff"],
            &home(),
        )
        .unwrap();

        assert_eq!(req.initial_dir.as_deref(), Some("/home/alice/Pictures"));
        assert!(req.matches_active_filter("shot.png"));
        assert!(req.matches_active_filter("scan.TIFF"));
        assert!(!req.matches_active_filter("notes.txt"));

        let resp = PickerResponse::from_result(
            &req,
            &PickerResult::Selected(vec![String::from("/home/alice/Pictures/shot.png")]),
            &home(),
        )
        .unwrap();
        assert_eq!(
            resp,
            PickerResponse::Selected {
                world: World::MacOs,
                paths: vec![String::from("/Users/alice/Pictures/shot.png")],
                uris: vec![String::from("file:///Users/alice/Pictures/shot.png")],
            }
        );

        assert_eq!(
            PickerResponse::from_result(&req, &PickerResult::Cancelled, &home()).unwrap(),
            PickerResponse::Cancelled
        );
    }

    #[test]
    fn glob_wildcard_edge_cases() {
        assert!(glob_matches("*.*", "Makefile"));
        assert!(glob_matches("*.*", "a.b"));
        assert!(glob_matches("*.rs", "main.RS"));
        assert!(glob_matches("doc-?.txt", "DOC-1.txt"));
        assert!(!glob_matches("doc-?.txt", "doc-12.txt"));
        assert!(glob_matches("img*final.png", "img_v2_final.png"));
    }
}
