//! Host-testable shell operations logic for `shell32.dll`:
//!
//! - `DROPFILES` / `DragQueryFileW` / `DragQueryPoint` (`shlobj_core.h`, `shellapi.h`)
//! - `SHFileOperationW` parsing, wildcard matching, path resolution & guards (`shellapi.h`)
//! - `Shell_NotifyIconW` notification area icon state table (`shellapi.h`)
//! - `ExtractIconExW` index/query parsing (`shellapi.h`)
//! - `ShellExecuteW` / `ShellExecuteExW` URL scheme detection
//!
//! Sources (clean room, CLEAN_ROOM.md): Microsoft Learn public documentation
//! and public SDK headers (`shellapi.h`, `shlobj_core.h`, `winerror.h`).

use alloc::vec::Vec;

// ----- DROPFILES / DragQueryFileW / DragQueryPoint -----------------------------------------------

/// Size of the `DROPFILES` header (`shlobj_core.h`): `pFiles` (u32), `pt` (2 * i32),
/// `fNC` (i32), `fWide` (i32).
pub const DROPFILES_HEADER_SIZE: usize = 20;
/// Sentinel `iFile` index passed to `DragQueryFileW` to query the number of dropped files.
pub const DRAG_QUERY_COUNT: u32 = 0xFFFF_FFFF;

/// Parsed contents of a `DROPFILES` memory block (`HDROP`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropFiles {
    pub pt_x: i32,
    pub pt_y: i32,
    pub non_client: bool,
    pub files: Vec<Vec<u16>>,
}

/// Parse a `DROPFILES` block (Unicode or ANSI cp1252) into its drop point and file paths.
pub fn parse_dropfiles(bytes: &[u8]) -> Option<DropFiles> {
    if bytes.len() < DROPFILES_HEADER_SIZE {
        return None;
    }
    let p_files = u32::from_le_bytes(bytes[0..4].try_into().ok()?) as usize;
    let pt_x = i32::from_le_bytes(bytes[4..8].try_into().ok()?);
    let pt_y = i32::from_le_bytes(bytes[8..12].try_into().ok()?);
    let f_nc = i32::from_le_bytes(bytes[12..16].try_into().ok()?) != 0;
    let f_wide = i32::from_le_bytes(bytes[16..20].try_into().ok()?) != 0;
    if p_files < DROPFILES_HEADER_SIZE || p_files > bytes.len() {
        return None;
    }
    let list = &bytes[p_files..];
    let mut files = Vec::new();
    if f_wide {
        let mut units = Vec::with_capacity(list.len() / 2);
        for chunk in list.chunks_exact(2) {
            units.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        files = parse_multi_sz(&units);
    } else {
        let mut off = 0;
        while off < list.len() {
            let end = list[off..].iter().position(|&b| b == 0).unwrap_or(list.len() - off);
            if end == 0 {
                break;
            }
            let wide: Vec<u16> = crate::text::from_ansi(&list[off..off + end]);
            files.push(wide);
            off += end + 1;
        }
    }
    Some(DropFiles { pt_x, pt_y, non_client: f_nc, files })
}

/// Build a Unicode `DROPFILES` memory block (useful for tests and drag sources).
pub fn build_dropfiles_wide(pt_x: i32, pt_y: i32, non_client: bool, files: &[&[u16]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(DROPFILES_HEADER_SIZE + 2);
    out.extend_from_slice(&(DROPFILES_HEADER_SIZE as u32).to_le_bytes());
    out.extend_from_slice(&pt_x.to_le_bytes());
    out.extend_from_slice(&pt_y.to_le_bytes());
    out.extend_from_slice(&(i32::from(non_client)).to_le_bytes());
    out.extend_from_slice(&1i32.to_le_bytes()); // fWide = TRUE
    for f in files {
        for &c in *f {
            out.extend_from_slice(&c.to_le_bytes());
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// Implement `DragQueryFileW` semantics over a raw `DROPFILES` buffer.
///
/// - When `index == 0xFFFF_FFFF`, returns the count of dropped files.
/// - When `out` is `None` or empty, returns the required character count (excluding NUL).
/// - Otherwise copies up to `out.len() - 1` characters, NUL-terminates, and returns the count copied.
pub fn drag_query_file(bytes: &[u8], index: u32, out: Option<&mut [u16]>) -> u32 {
    let Some(df) = parse_dropfiles(bytes) else { return 0 };
    if index == DRAG_QUERY_COUNT {
        return df.files.len() as u32;
    }
    let Some(file) = df.files.get(index as usize) else { return 0 };
    match out {
        None | Some([]) => file.len() as u32,
        Some(buf) => {
            let n = file.len().min(buf.len() - 1);
            buf[..n].copy_from_slice(&file[..n]);
            buf[n] = 0;
            n as u32
        }
    }
}

/// Implement `DragQueryPoint` semantics: `(x, y, in_client_area)`.
pub fn drag_query_point(bytes: &[u8]) -> Option<(i32, i32, bool)> {
    let df = parse_dropfiles(bytes)?;
    Some((df.pt_x, df.pt_y, !df.non_client))
}

// ----- SHFileOperationW helpers (`shellapi.h`) ---------------------------------------------------

pub const FO_MOVE: u32 = 1;
pub const FO_COPY: u32 = 2;
pub const FO_DELETE: u32 = 3;
pub const FO_RENAME: u32 = 4;

pub const FOF_MULTIDESTFILES: u16 = 0x0001;
pub const FOF_CONFIRMMOUSE: u16 = 0x0002;
pub const FOF_SILENT: u16 = 0x0004;
pub const FOF_RENAMEONCOLLISION: u16 = 0x0008;
pub const FOF_NOCONFIRMATION: u16 = 0x0010;
pub const FOF_WANTMAPPINGHANDLE: u16 = 0x0020;
pub const FOF_ALLOWUNDO: u16 = 0x0040;
pub const FOF_FILESONLY: u16 = 0x0080;
pub const FOF_SIMPLEPROGRESS: u16 = 0x0100;
pub const FOF_NOCONFIRMMKDIR: u16 = 0x0200;
pub const FOF_NOERRORUI: u16 = 0x0400;
pub const FOF_NOCOPYSECURITYATTRIBS: u16 = 0x0800;
pub const FOF_NORECURSION: u16 = 0x1000;
pub const FOF_NO_CONNECTED_ELEMENTS: u16 = 0x2000;
pub const FOF_WANTNUKEWARNING: u16 = 0x4000;

/// Legacy `SHFileOperation` error codes (`shellapi.h`).
pub const DE_SAMEFILE: i32 = 0x71;
pub const DE_MANYSRC1DEST: i32 = 0x72;
pub const DE_DIFFDIR: i32 = 0x73;
pub const DE_ROOTDIR: i32 = 0x74;
pub const DE_OPCANCELLED: i32 = 0x75;
pub const DE_DESTSUBTREE: i32 = 0x76;
pub const DE_ACCESSDENIEDSRC: i32 = 0x78;
pub const DE_PATHTOODEEP: i32 = 0x79;
pub const DE_MANYDEST: i32 = 0x7A;
pub const DE_INVALIDFILES: i32 = 0x7C;
pub const DE_DESTSAMETREE: i32 = 0x7D;
pub const DE_FLDDESTISFILE: i32 = 0x7E;
pub const DE_FILEDESTISFLD: i32 = 0x80;
pub const DE_FILENAMETOOLONG: i32 = 0x81;
pub const DE_INVALIDDIR: i32 = 0x84;

/// Parse a double-NUL-terminated UTF-16 string list (`pFrom` / `pTo` / `DROPFILES`).
/// Stops at the first empty string (double NUL) or end of slice.
pub fn parse_multi_sz(units: &[u16]) -> Vec<Vec<u16>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < units.len() {
        let len = units[i..].iter().position(|&c| c == 0).unwrap_or(units.len() - i);
        if len == 0 {
            break;
        }
        out.push(units[i..i + len].to_vec());
        i += len + 1;
    }
    out
}

/// Whether `path` contains DOS wildcard characters (`*` or `?`).
pub fn has_wildcard(path: &[u16]) -> bool {
    path.iter().any(|&c| c == u16::from(b'*') || c == u16::from(b'?'))
}

fn ascii_lower(c: u16) -> u16 {
    if (u16::from(b'A')..=u16::from(b'Z')).contains(&c) { c + 32 } else { c }
}

/// Case-insensitive (ASCII) wildcard match supporting `*` and `?`.
/// Following Win32 shell conventions, `*.*` matches any filename including those without a dot.
pub fn wildcard_match(pattern: &[u16], name: &[u16]) -> bool {
    if pattern == [u16::from(b'*')] || pattern == [u16::from(b'*'), u16::from(b'.'), u16::from(b'*')] {
        return true;
    }
    let (mut pi, mut ni) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ni: usize = 0;
    while ni < name.len() {
        if pi < pattern.len() && (pattern[pi] == u16::from(b'?') || ascii_lower(pattern[pi]) == ascii_lower(name[ni])) {
            pi += 1;
            ni += 1;
        } else if pi < pattern.len() && pattern[pi] == u16::from(b'*') {
            star_pi = Some(pi);
            pi += 1;
            star_ni = ni;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ni += 1;
            ni = star_ni;
        } else {
            return false;
        }
    }
    while pi < pattern.len() && pattern[pi] == u16::from(b'*') {
        pi += 1;
    }
    pi == pattern.len()
}

/// Remove trailing backslashes/slashes except for drive roots like `C:\`.
pub fn strip_trailing_slash(path: &[u16]) -> Vec<u16> {
    let mut p = path.to_vec();
    while p.len() > 1 && (p.last() == Some(&u16::from(b'\\')) || p.last() == Some(&u16::from(b'/'))) {
        if p.len() == 3 && p[1] == u16::from(b':') {
            break;
        }
        p.pop();
    }
    p
}

/// Whether `path` is a drive root such as `C:\` or `C:`.
pub fn is_root_dir(path: &[u16]) -> bool {
    let p = strip_trailing_slash(path);
    let is_alpha =
        |c: u16| (u16::from(b'a')..=u16::from(b'z')).contains(&c) || (u16::from(b'A')..=u16::from(b'Z')).contains(&c);
    (p.len() == 2 && is_alpha(p[0]) && p[1] == u16::from(b':'))
        || (p.len() == 3 && is_alpha(p[0]) && p[1] == u16::from(b':') && p[2] == u16::from(b'\\'))
}

/// Whether `child` is the same directory as `parent` or inside it (ASCII case-insensitive).
pub fn is_subtree(parent: &[u16], child: &[u16]) -> bool {
    let p = strip_trailing_slash(parent);
    let c = strip_trailing_slash(child);
    if p.is_empty() || c.len() < p.len() {
        return false;
    }
    let eq_prefix = p.iter().zip(&c).all(|(&a, &b)| {
        let norm = |x: u16| if x == u16::from(b'/') { u16::from(b'\\') } else { ascii_lower(x) };
        norm(a) == norm(b)
    });
    if !eq_prefix {
        return false;
    }
    c.len() == p.len()
        || p.last() == Some(&u16::from(b'\\'))
        || c[p.len()] == u16::from(b'\\')
        || c[p.len()] == u16::from(b'/')
}

/// Split a path with a wildcard filename into `(directory, pattern)`.
pub fn split_dir_and_pattern(path: &[u16]) -> (Vec<u16>, Vec<u16>) {
    match path.iter().rposition(|&c| c == u16::from(b'\\') || c == u16::from(b'/')) {
        Some(idx) => {
            let dir = if idx == 2 && path[1] == u16::from(b':') {
                path[..=idx].to_vec()
            } else if idx == 0 {
                path[..=0].to_vec()
            } else {
                path[..idx].to_vec()
            };
            (dir, path[idx + 1..].to_vec())
        }
        None => (alloc::vec![u16::from(b'.')], path.to_vec()),
    }
}

/// Extract the final path component (file or directory name).
pub fn base_name(path: &[u16]) -> &[u16] {
    let trimmed = match path.iter().rposition(|&c| c != u16::from(b'\\') && c != u16::from(b'/')) {
        Some(end) => &path[..=end],
        None => return path,
    };
    match trimmed.iter().rposition(|&c| c == u16::from(b'\\') || c == u16::from(b'/')) {
        Some(idx) => &trimmed[idx + 1..],
        None => trimmed,
    }
}

/// Join `dir` and `name` with a single backslash.
pub fn join_path(dir: &[u16], name: &[u16]) -> Vec<u16> {
    let mut out = dir.to_vec();
    if !out.is_empty() && out.last() != Some(&u16::from(b'\\')) && out.last() != Some(&u16::from(b'/')) {
        out.push(u16::from(b'\\'));
    }
    out.extend_from_slice(name);
    out
}

/// Resolve the destination file/directory path for a copy/move/rename operation.
pub fn resolve_dest(src: &[u16], dst: &[u16], dst_is_dir: bool) -> Vec<u16> {
    let dst_clean = strip_trailing_slash(dst);
    if dst_is_dir { join_path(&dst_clean, base_name(src)) } else { dst_clean }
}

/// Validate `FO_RENAME` source/dest constraints: single source and single destination.
pub fn validate_rename(srcs: &[Vec<u16>], dsts: &[Vec<u16>]) -> Result<(), i32> {
    if srcs.is_empty() || dsts.is_empty() {
        return Err(DE_INVALIDFILES);
    }
    if srcs.len() > 1 {
        return Err(DE_MANYSRC1DEST);
    }
    if dsts.len() > 1 {
        return Err(DE_MANYDEST);
    }
    if is_root_dir(&srcs[0]) {
        return Err(DE_ROOTDIR);
    }
    Ok(())
}

// ----- ExtractIconExW helpers --------------------------------------------------------------------

/// What an `ExtractIconExW` call requests based on `nIconIndex` and output arrays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconQuery {
    /// Count total icons in the file (`nIconIndex == -1` with null output buffers).
    Count,
    /// Extract icon(s) starting at 0-based ordinal index.
    ByIndex(u32),
    /// Extract icon by positive resource ID (`nIconIndex < 0` with non-null output buffer).
    ByResourceId(u32),
}

/// Classify `ExtractIconExW(lpszFile, nIconIndex, phiconLarge, phiconSmall, nIcons)`.
pub fn parse_icon_query(index: i32, has_large: bool, has_small: bool) -> IconQuery {
    if index == -1 && !has_large && !has_small {
        IconQuery::Count
    } else if index >= 0 {
        IconQuery::ByIndex(index as u32)
    } else {
        IconQuery::ByResourceId(index.unsigned_abs())
    }
}

// ----- Shell_NotifyIconW (`shellapi.h`) ----------------------------------------------------------

pub const NIM_ADD: u32 = 0x0;
pub const NIM_MODIFY: u32 = 0x1;
pub const NIM_DELETE: u32 = 0x2;
pub const NIM_SETFOCUS: u32 = 0x3;
pub const NIM_SETVERSION: u32 = 0x4;

pub const NIF_MESSAGE: u32 = 0x01;
pub const NIF_ICON: u32 = 0x02;
pub const NIF_TIP: u32 = 0x04;
pub const NIF_STATE: u32 = 0x08;
pub const NIF_INFO: u32 = 0x10;
pub const NIF_GUID: u32 = 0x20;
pub const NIF_REALTIME: u32 = 0x40;
pub const NIF_SHOWTIP: u32 = 0x80;

pub const NOTIFYICON_VERSION: u32 = 3;
pub const NOTIFYICON_VERSION_4: u32 = 4;

/// Whether `cbSize` matches any valid version (V1/V2/V3/V4) of `NOTIFYICONDATAW`.
pub fn valid_notify_icon_size(cb_size: u32, ptr_size: usize) -> bool {
    if ptr_size == 8 {
        // V1: 168, V2: 952, V3: 968, V4: 976 (x64 alignment).
        matches!(cb_size, 168 | 952 | 968 | 976)
    } else {
        // V1: 152, V2: 936, V3: 952, V4: 956 (x86 alignment).
        matches!(cb_size, 152 | 936 | 952 | 956)
    }
}

/// One registered notification-area (system tray) icon.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NotifyIconEntry {
    pub hwnd: usize,
    pub id: u32,
    pub callback_message: u32,
    pub icon: usize,
    pub tip: Vec<u16>,
    pub state: u32,
    pub version: u32,
    pub info: Vec<u16>,
    pub info_title: Vec<u16>,
    pub info_flags: u32,
    pub guid: Option<[u8; 16]>,
}

/// Update fields carried by `NIM_ADD` / `NIM_MODIFY` / `NIM_SETVERSION`.
#[derive(Clone, Debug, Default)]
pub struct NotifyIconUpdate {
    pub hwnd: usize,
    pub id: u32,
    pub flags: u32,
    pub callback_message: u32,
    pub icon: usize,
    pub tip: Vec<u16>,
    pub state: u32,
    pub state_mask: u32,
    pub info: Vec<u16>,
    pub info_title: Vec<u16>,
    pub info_flags: u32,
    pub version: u32,
    pub guid: [u8; 16],
}

fn apply_update(entry: &mut NotifyIconEntry, u: &NotifyIconUpdate) {
    if u.flags & NIF_MESSAGE != 0 {
        entry.callback_message = u.callback_message;
    }
    if u.flags & NIF_ICON != 0 {
        entry.icon = u.icon;
    }
    if u.flags & NIF_TIP != 0 {
        entry.tip = u.tip.clone();
    }
    if u.flags & NIF_STATE != 0 {
        entry.state = (entry.state & !u.state_mask) | (u.state & u.state_mask);
    }
    if u.flags & NIF_INFO != 0 {
        entry.info = u.info.clone();
        entry.info_title = u.info_title.clone();
        entry.info_flags = u.info_flags;
    }
    if u.flags & NIF_GUID != 0 {
        entry.guid = Some(u.guid);
    }
}

/// In-process table of tray icons registered via `Shell_NotifyIconW`.
#[derive(Clone, Debug, Default)]
pub struct NotifyIconTable {
    entries: Vec<NotifyIconEntry>,
    focused: Option<(usize, u32)>,
}

impl NotifyIconTable {
    pub const fn new() -> Self {
        Self { entries: Vec::new(), focused: None }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, hwnd: usize, id: u32) -> Option<&NotifyIconEntry> {
        self.entries.iter().find(|e| e.hwnd == hwnd && e.id == id)
    }

    pub fn focused(&self) -> Option<(usize, u32)> {
        self.focused
    }

    /// Execute a `NIM_*` message; returns `true` on success (matching `BOOL` return).
    pub fn apply(&mut self, msg: u32, u: &NotifyIconUpdate) -> bool {
        let key_idx = self.entries.iter().position(|e| {
            if u.flags & NIF_GUID != 0 && e.guid.is_some() {
                e.guid == Some(u.guid)
            } else {
                e.hwnd == u.hwnd && e.id == u.id
            }
        });
        match msg {
            NIM_ADD => {
                if key_idx.is_some() {
                    return false;
                }
                let mut entry = NotifyIconEntry { hwnd: u.hwnd, id: u.id, ..NotifyIconEntry::default() };
                apply_update(&mut entry, u);
                self.entries.push(entry);
                true
            }
            NIM_MODIFY => {
                let Some(idx) = key_idx else { return false };
                apply_update(&mut self.entries[idx], u);
                true
            }
            NIM_DELETE => {
                let Some(idx) = key_idx else { return false };
                let removed = self.entries.remove(idx);
                if self.focused == Some((removed.hwnd, removed.id)) {
                    self.focused = None;
                }
                true
            }
            NIM_SETFOCUS => {
                let Some(idx) = key_idx else { return false };
                let e = &self.entries[idx];
                self.focused = Some((e.hwnd, e.id));
                true
            }
            NIM_SETVERSION => {
                if u.version != 0 && u.version != NOTIFYICON_VERSION && u.version != NOTIFYICON_VERSION_4 {
                    return false;
                }
                let Some(idx) = key_idx else { return false };
                self.entries[idx].version = u.version;
                true
            }
            _ => false,
        }
    }
}

// ----- URL scheme detection for ShellExecute -----------------------------------------------------

/// If `text` starts with a URL scheme (`scheme:...`, RFC 3986 with length >= 2 so drive
/// letters like `C:\` are not mistaken for schemes), return the lowercase scheme.
pub fn url_scheme(text: &[u16]) -> Option<Vec<u16>> {
    let colon = text.iter().position(|&c| c == u16::from(b':'))?;
    if colon < 2 {
        return None;
    }
    let first = text[0];
    let is_alpha =
        |c: u16| (u16::from(b'a')..=u16::from(b'z')).contains(&c) || (u16::from(b'A')..=u16::from(b'Z')).contains(&c);
    if !is_alpha(first) {
        return None;
    }
    let mut scheme = Vec::with_capacity(colon);
    for &c in &text[..colon] {
        let valid = is_alpha(c)
            || (u16::from(b'0')..=u16::from(b'9')).contains(&c)
            || c == u16::from(b'+')
            || c == u16::from(b'-')
            || c == u16::from(b'.');
        if !valid {
            return None;
        }
        scheme.push(ascii_lower(c));
    }
    Some(scheme)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::String;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn s(u: &[u16]) -> String {
        String::from_utf16(u).unwrap()
    }

    #[test]
    fn dropfiles_wide_count_query_truncation_and_point() {
        let f1 = w("C:\\docs\\alpha.txt");
        let f2 = w("C:\\docs\\beta.7z");
        let raw = build_dropfiles_wide(42, 99, false, &[&f1, &f2]);

        assert_eq!(drag_query_file(&raw, DRAG_QUERY_COUNT, None), 2);
        assert_eq!(drag_query_file(&raw, 0, None), f1.len() as u32);
        assert_eq!(drag_query_file(&raw, 1, None), f2.len() as u32);
        assert_eq!(drag_query_file(&raw, 2, None), 0);

        let mut buf = [0u16; 64];
        let n = drag_query_file(&raw, 0, Some(&mut buf));
        assert_eq!(n, f1.len() as u32);
        assert_eq!(s(&buf[..n as usize]), "C:\\docs\\alpha.txt");
        assert_eq!(buf[n as usize], 0);

        let mut small = [0u16; 8];
        let n2 = drag_query_file(&raw, 1, Some(&mut small));
        assert_eq!(n2, 7);
        assert_eq!(s(&small[..7]), "C:\\docs");
        assert_eq!(small[7], 0);

        assert_eq!(drag_query_point(&raw), Some((42, 99, true)));
    }

    #[test]
    fn dropfiles_ansi_and_invalid_blocks() {
        let mut raw = Vec::new();
        raw.extend_from_slice(&(DROPFILES_HEADER_SIZE as u32).to_le_bytes());
        raw.extend_from_slice(&(-10i32).to_le_bytes());
        raw.extend_from_slice(&5i32.to_le_bytes());
        raw.extend_from_slice(&1i32.to_le_bytes()); // fNC = TRUE (non-client)
        raw.extend_from_slice(&0i32.to_le_bytes()); // fWide = FALSE (ANSI)
        raw.extend_from_slice(b"C:\\a.txt\0C:\\b.log\0\0");

        assert_eq!(drag_query_file(&raw, DRAG_QUERY_COUNT, None), 2);
        assert_eq!(drag_query_point(&raw), Some((-10, 5, false)));
        let mut buf = [0u16; 32];
        let n = drag_query_file(&raw, 1, Some(&mut buf));
        assert_eq!(s(&buf[..n as usize]), "C:\\b.log");

        // Truncated header and invalid offset.
        assert_eq!(drag_query_file(&[0u8; 8], DRAG_QUERY_COUNT, None), 0);
        let mut bad = raw.clone();
        bad[0..4].copy_from_slice(&999u32.to_le_bytes());
        assert_eq!(parse_dropfiles(&bad), None);
    }

    #[test]
    fn file_operation_helpers_and_wildcards() {
        let list = w("C:\\src\\a.txt\0C:\\src\\b.txt\0\0ignored\0");
        let parsed = parse_multi_sz(&list);
        assert_eq!(parsed.len(), 2);
        assert_eq!(s(&parsed[0]), "C:\\src\\a.txt");
        assert_eq!(s(&parsed[1]), "C:\\src\\b.txt");

        assert!(has_wildcard(&w("C:\\dir\\*.txt")));
        assert!(has_wildcard(&w("file?.bin")));
        assert!(!has_wildcard(&w("C:\\dir\\file.txt")));

        assert!(wildcard_match(&w("*.*"), &w("README")));
        assert!(wildcard_match(&w("*.TXT"), &w("notes.txt")));
        assert!(!wildcard_match(&w("*.log"), &w("notes.txt")));
        assert!(wildcard_match(&w("a?c.*"), &w("ABC.7z")));

        assert!(is_root_dir(&w("C:\\")));
        assert!(is_root_dir(&w("D:")));
        assert!(!is_root_dir(&w("C:\\tmp")));

        assert!(is_subtree(&w("C:\\dir"), &w("C:\\DIR\\sub")));
        assert!(is_subtree(&w("C:\\dir\\"), &w("C:\\dir")));
        assert!(!is_subtree(&w("C:\\dir"), &w("C:\\dir2")));

        let (d, p) = split_dir_and_pattern(&w("C:\\src\\*.rs"));
        assert_eq!(s(&d), "C:\\src");
        assert_eq!(s(&p), "*.rs");
        let (rd, rp) = split_dir_and_pattern(&w("C:\\*.txt"));
        assert_eq!(s(&rd), "C:\\");
        assert_eq!(s(&rp), "*.txt");

        assert_eq!(s(&resolve_dest(&w("C:\\src\\a.txt"), &w("C:\\dst\\"), true)), "C:\\dst\\a.txt");
        assert_eq!(s(&resolve_dest(&w("C:\\src\\a.txt"), &w("C:\\dst\\b.txt"), false)), "C:\\dst\\b.txt");

        assert_eq!(validate_rename(&[w("C:\\a")], &[w("C:\\b")]), Ok(()));
        assert_eq!(validate_rename(&[w("C:\\a"), w("C:\\b")], &[w("C:\\c")]), Err(DE_MANYSRC1DEST));
        assert_eq!(validate_rename(&[w("C:\\")], &[w("D:\\")]), Err(DE_ROOTDIR));
    }

    #[test]
    fn notify_icon_table_lifecycle() {
        let mut table = NotifyIconTable::new();
        assert!(valid_notify_icon_size(976, 8));
        assert!(valid_notify_icon_size(956, 4));
        assert!(!valid_notify_icon_size(12, 8));

        let add = NotifyIconUpdate {
            hwnd: 0x100,
            id: 7,
            flags: NIF_MESSAGE | NIF_TIP | NIF_ICON,
            callback_message: 0x8001,
            icon: 0xABCD,
            tip: w("Poly Tray"),
            ..NotifyIconUpdate::default()
        };
        assert!(table.apply(NIM_ADD, &add));
        assert!(!table.apply(NIM_ADD, &add)); // duplicate fails
        assert_eq!(table.len(), 1);
        assert_eq!(s(&table.get(0x100, 7).unwrap().tip), "Poly Tray");

        let modify = NotifyIconUpdate {
            hwnd: 0x100,
            id: 7,
            flags: NIF_TIP | NIF_STATE,
            tip: w("Updated"),
            state: 1,
            state_mask: 1,
            ..NotifyIconUpdate::default()
        };
        assert!(table.apply(NIM_MODIFY, &modify));
        let entry = table.get(0x100, 7).unwrap();
        assert_eq!(s(&entry.tip), "Updated");
        assert_eq!(entry.callback_message, 0x8001);
        assert_eq!(entry.state, 1);

        let ver = NotifyIconUpdate { hwnd: 0x100, id: 7, version: NOTIFYICON_VERSION_4, ..NotifyIconUpdate::default() };
        assert!(table.apply(NIM_SETVERSION, &ver));
        assert_eq!(table.get(0x100, 7).unwrap().version, NOTIFYICON_VERSION_4);
        assert!(table.apply(NIM_SETFOCUS, &ver));
        assert_eq!(table.focused(), Some((0x100, 7)));

        assert!(table.apply(NIM_DELETE, &ver));
        assert!(table.is_empty());
        assert_eq!(table.focused(), None);
        assert!(!table.apply(NIM_MODIFY, &modify));
    }

    #[test]
    fn icon_queries_and_url_schemes() {
        assert_eq!(parse_icon_query(-1, false, false), IconQuery::Count);
        assert_eq!(parse_icon_query(-1, true, false), IconQuery::ByResourceId(1));
        assert_eq!(parse_icon_query(-101, true, false), IconQuery::ByResourceId(101));
        assert_eq!(parse_icon_query(0, true, true), IconQuery::ByIndex(0));

        assert_eq!(url_scheme(&w("https://example.com")).map(|v| s(&v)).as_deref(), Some("https"));
        assert_eq!(url_scheme(&w("MAILTO:user@example.com")).map(|v| s(&v)).as_deref(), Some("mailto"));
        assert_eq!(url_scheme(&w("file:///C:/a.txt")).map(|v| s(&v)).as_deref(), Some("file"));
        assert_eq!(url_scheme(&w("C:\\Windows\\notepad.exe")), None);
        assert_eq!(url_scheme(&w("relative\\file.txt")), None);
    }
}
