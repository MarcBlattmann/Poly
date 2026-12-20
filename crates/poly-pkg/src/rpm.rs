//! Clean-room RPM v3/v4 binary package reader and Fedora base install planner
//! (ADR 0132).
//!
//! Written strictly from the public RPM File Format description:
//! - 96-byte Lead (`0xedabeedb`, major version 3 or 4);
//! - 8-byte-aligned Signature Header (`0x8eade801` + reserved + `nindex` +
//!   `hsize` + index entries + data store, padded to an 8-byte boundary);
//! - Main Header with the same structure, holding the package's metadata tags
//!   (`RPMTAG_NAME`, `VERSION`, `RELEASE`, `SUMMARY`, `DESCRIPTION`, `SIZE`,
//!   `ARCH`, `REQUIRENAME`, and file list tags `BASENAMES`/`DIRNAMES`/
//!   `DIRINDEXES`).
//!
//! Poly does not unpack `.rpm` payloads itself: the Fedora base root's own
//! `dnf` and `rpm` install and remove packages cleanly via [`RpmInstallPlan`].

use crate::Error;
use crate::appimage;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// RPM lead magic (`ed ab ee db`).
pub const LEAD_MAGIC: [u8; 4] = [0xed, 0xab, 0xee, 0xdb];
/// Size of the fixed RPM lead in bytes.
pub const LEAD_SIZE: usize = 96;

/// RPM header structure magic (`8e ad e8`) and version (`01`).
pub const HEADER_MAGIC: [u8; 4] = [0x8e, 0xad, 0xe8, 0x01];
/// Size of the header intro (magic + reserved + nindex + hsize).
pub const HEADER_INTRO_SIZE: usize = 16;
/// Size of one header index entry (tag + type + offset + count).
pub const INDEX_ENTRY_SIZE: usize = 16;

/// Defensive limits for malformed headers.
pub const MAX_INDEX_ENTRIES: u32 = 65_536;
pub const MAX_HEADER_BYTES: usize = 64 << 20;

/// Fedora compatibility base root for `.rpm` packages (ADR 0132).
pub const FEDORA_BASE_ROOT: &str = "/var/lib/poly/bases/fedora";
/// Package manager binaries inside the Fedora base.
pub const DNF: &str = "/usr/bin/dnf";
pub const RPM: &str = "/usr/bin/rpm";

/// XDG desktop file ID prefix for launcher entries registered from `.rpm`.
pub const ID_PREFIX: &str = "poly-rpm-";
/// Desktop entry key storing the RPM package name.
pub const PACKAGE_KEY: &str = "X-Poly-Rpm-Package";
/// Desktop entry key storing the RPM `version-release`.
pub const VERSION_KEY: &str = "X-Poly-Rpm-Version";
/// Desktop entry key storing the target base root.
pub const BASE_KEY: &str = "X-Poly-Rpm-Base";

// Public RPM tag IDs.
pub const RPMTAG_NAME: u32 = 1000;
pub const RPMTAG_VERSION: u32 = 1001;
pub const RPMTAG_RELEASE: u32 = 1002;
pub const RPMTAG_SUMMARY: u32 = 1004;
pub const RPMTAG_DESCRIPTION: u32 = 1005;
pub const RPMTAG_SIZE: u32 = 1009;
pub const RPMTAG_VENDOR: u32 = 1011;
pub const RPMTAG_LICENSE: u32 = 1014;
pub const RPMTAG_PACKAGER: u32 = 1015;
pub const RPMTAG_URL: u32 = 1020;
pub const RPMTAG_ARCH: u32 = 1022;
pub const RPMTAG_REQUIRENAME: u32 = 1049;
pub const RPMTAG_DIRINDEXES: u32 = 1116;
pub const RPMTAG_BASENAMES: u32 = 1117;
pub const RPMTAG_DIRNAMES: u32 = 1118;

// Public RPM header value types.
pub const RPM_TYPE_NULL: u32 = 0;
pub const RPM_TYPE_CHAR: u32 = 1;
pub const RPM_TYPE_INT8: u32 = 2;
pub const RPM_TYPE_INT16: u32 = 3;
pub const RPM_TYPE_INT32: u32 = 4;
pub const RPM_TYPE_INT64: u32 = 5;
pub const RPM_TYPE_STRING: u32 = 6;
pub const RPM_TYPE_BIN: u32 = 7;
pub const RPM_TYPE_STRING_ARRAY: u32 = 8;
pub const RPM_TYPE_I18NSTRING: u32 = 9;

/// Parsed RPM lead fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RpmLead {
    pub major: u8,
    pub minor: u8,
    pub pkg_type: u16,
    pub arch_num: u16,
    pub name: String,
    pub os_num: u16,
    pub signature_type: u16,
}

/// Metadata extracted from an `.rpm` package's main header.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RpmInfo {
    pub name: String,
    pub version: String,
    pub release: String,
    pub arch: String,
    pub summary: String,
    pub description: String,
    pub vendor: String,
    pub packager: String,
    pub url: String,
    pub license: String,
    /// Installed payload size in bytes (`RPMTAG_SIZE`).
    pub size_bytes: Option<u64>,
    /// Required capabilities/packages (`RPMTAG_REQUIRENAME`).
    pub requires: Vec<String>,
    /// Reconstructed full paths (`DIRNAMES[DIRINDEXES[i]] + BASENAMES[i]`).
    pub files: Vec<String>,
    /// Source archive size in bytes if known.
    pub archive_size: u64,
}

impl RpmInfo {
    /// Combined `version-release` string when `release` is present.
    pub fn full_version(&self) -> String {
        if self.release.is_empty() {
            self.version.clone()
        } else if self.version.is_empty() {
            self.release.clone()
        } else {
            format!("{}-{}", self.version, self.release)
        }
    }

    /// Publisher name without e-mail address (`Vendor`, else `Packager`).
    pub fn publisher(&self) -> &str {
        let raw = if !self.vendor.is_empty() { self.vendor.as_str() } else { self.packager.as_str() };
        raw.split('<').next().unwrap_or("").trim()
    }

    /// Full paths of `.desktop` launcher files declared in the package.
    pub fn desktop_files(&self) -> Vec<String> {
        self.files
            .iter()
            .filter(|p| {
                p.ends_with(".desktop")
                    && (p.starts_with("/usr/share/applications/") || p.starts_with("/usr/local/share/applications/"))
            })
            .cloned()
            .collect()
    }
}

/// Install/uninstall command plan targeting Poly's Fedora base root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RpmInstallPlan {
    pub package: RpmInfo,
    pub base_root: String,
    pub install_cmd: Vec<String>,
    pub uninstall_cmd: Vec<String>,
    pub desktop_files: Vec<String>,
}

/// Build the `dnf install -y -- <path>` command vector.
pub fn install_command(path: &str) -> Vec<String> {
    alloc::vec![DNF.to_string(), "install".to_string(), "-y".to_string(), "--".to_string(), path.to_string()]
}

/// Build the `rpm -e -- <name>` command vector.
pub fn uninstall_command(name: &str) -> Vec<String> {
    alloc::vec![RPM.to_string(), "-e".to_string(), "--".to_string(), name.to_string()]
}

/// Whether `name` is a safe RPM package name (no slashes, whitespace, or leading `-`).
pub fn is_package_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+'))
}

/// Build an [`RpmInstallPlan`] for installing `info` from `path` into the
/// Fedora base root.
pub fn plan_install(path: &str, info: RpmInfo) -> RpmInstallPlan {
    let desktop_files = info.desktop_files();
    let install_cmd = install_command(path);
    let uninstall_cmd = uninstall_command(&info.name);
    RpmInstallPlan { package: info, base_root: FEDORA_BASE_ROOT.to_string(), install_cmd, uninstall_cmd, desktop_files }
}

/// Whether `id` is a desktop file ID registered by Poly for an RPM package.
pub fn is_rpm_id(id: &str) -> bool {
    id.strip_prefix(ID_PREFIX).and_then(|s| s.strip_suffix(".desktop")).is_some_and(appimage::is_slug)
}

/// The XDG desktop file ID for an RPM package name.
pub fn desktop_id(name: &str) -> String {
    format!("{ID_PREFIX}{}.desktop", appimage::slug(name))
}

/// Read a key from the `[Desktop Entry]` group of a desktop file.
pub fn desktop_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    appimage::desktop_keys(text).into_iter().find(|(k, _)| *k == key).map(|(_, v)| v)
}

fn single_line(s: &str) -> String {
    s.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect()
}

/// Format an XDG `.desktop` launcher entry for an installed RPM package.
pub fn desktop_file(info: &RpmInfo, exec_path: &str) -> String {
    let mut out = String::from("[Desktop Entry]\nType=Application\n");
    out.push_str(&format!("Name={}\n", single_line(&info.name)));
    if !info.summary.is_empty() {
        out.push_str(&format!("Comment={}\n", single_line(&info.summary)));
    }
    out.push_str(&format!("Exec={}\n", single_line(exec_path)));
    out.push_str("Categories=Utility;\n");
    out.push_str(&format!("{PACKAGE_KEY}={}\n", single_line(&info.name)));
    let ver = info.full_version();
    if !ver.is_empty() {
        out.push_str(&format!("{VERSION_KEY}={}\n", single_line(&ver)));
    }
    out.push_str(&format!("{BASE_KEY}={FEDORA_BASE_ROOT}\n"));
    out
}

fn be_u16(b: &[u8], at: usize) -> Result<u16, Error> {
    let s = b.get(at..at.checked_add(2).ok_or(Error::Corrupt)?).ok_or(Error::Truncated)?;
    Ok(u16::from_be_bytes([s[0], s[1]]))
}

fn be_u32(b: &[u8], at: usize) -> Result<u32, Error> {
    let s = b.get(at..at.checked_add(4).ok_or(Error::Corrupt)?).ok_or(Error::Truncated)?;
    Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn c_str(data: &[u8], offset: usize) -> Result<&str, Error> {
    let rest = data.get(offset..).ok_or(Error::Corrupt)?;
    let end = rest.iter().position(|&b| b == 0).ok_or(Error::Corrupt)?;
    core::str::from_utf8(&rest[..end]).map_err(|_| Error::Corrupt)
}

fn read_string_array(data: &[u8], offset: usize, count: usize) -> Result<Vec<String>, Error> {
    let mut out = Vec::with_capacity(count.min(1024));
    let mut pos = offset;
    for _ in 0..count {
        let rest = data.get(pos..).ok_or(Error::Corrupt)?;
        let end = rest.iter().position(|&b| b == 0).ok_or(Error::Corrupt)?;
        let s = core::str::from_utf8(&rest[..end]).map_err(|_| Error::Corrupt)?;
        out.push(s.to_string());
        pos = pos.checked_add(end + 1).ok_or(Error::Corrupt)?;
    }
    Ok(out)
}

fn read_u32_array(data: &[u8], offset: usize, count: usize) -> Result<Vec<u32>, Error> {
    let byte_len = count.checked_mul(4).ok_or(Error::TooLarge)?;
    let end = offset.checked_add(byte_len).ok_or(Error::Corrupt)?;
    let slice = data.get(offset..end).ok_or(Error::Corrupt)?;
    let mut out = Vec::with_capacity(count.min(1024));
    for chunk in slice.chunks_exact(4) {
        out.push(u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Ok(out)
}

/// One parsed RPM header index entry.
#[derive(Clone, Copy, Debug)]
struct IndexEntry {
    tag: u32,
    kind: u32,
    offset: u32,
    count: u32,
}

/// One parsed RPM header section (signature or main header).
struct HeaderSection<'a> {
    entries: Vec<IndexEntry>,
    store: &'a [u8],
    /// Byte offset right after this header (unpadded).
    end: usize,
}

/// Parse the 96-byte RPM v3/v4 lead.
pub fn parse_lead(bytes: &[u8]) -> Result<RpmLead, Error> {
    if bytes.len() < 4 {
        return Err(Error::Truncated);
    }
    if bytes[0..4] != LEAD_MAGIC {
        return Err(Error::NotThisFormat);
    }
    if bytes.len() < LEAD_SIZE {
        return Err(Error::Truncated);
    }
    let major = bytes[4];
    if !matches!(major, 3 | 4) {
        return Err(Error::NotThisFormat);
    }
    let minor = bytes[5];
    let pkg_type = be_u16(bytes, 6)?;
    let arch_num = be_u16(bytes, 8)?;
    let name_bytes = &bytes[10..76];
    let name_end = name_bytes.iter().position(|&b| b == 0).unwrap_or(name_bytes.len());
    let name = String::from_utf8_lossy(&name_bytes[..name_end]).into_owned();
    let os_num = be_u16(bytes, 76)?;
    let signature_type = be_u16(bytes, 78)?;
    Ok(RpmLead { major, minor, pkg_type, arch_num, name, os_num, signature_type })
}

fn parse_header(bytes: &[u8], start: usize) -> Result<HeaderSection<'_>, Error> {
    let intro_end = start.checked_add(HEADER_INTRO_SIZE).ok_or(Error::Corrupt)?;
    let intro = bytes.get(start..intro_end).ok_or(Error::Truncated)?;
    if intro[0..4] != HEADER_MAGIC {
        return Err(Error::Corrupt);
    }
    let nindex = be_u32(intro, 8)?;
    let hsize = be_u32(intro, 12)?;
    if nindex > MAX_INDEX_ENTRIES {
        return Err(Error::TooLarge);
    }
    let index_bytes = (nindex as usize).checked_mul(INDEX_ENTRY_SIZE).ok_or(Error::TooLarge)?;
    let store_bytes = hsize as usize;
    let total_body = index_bytes.checked_add(store_bytes).ok_or(Error::TooLarge)?;
    if HEADER_INTRO_SIZE.saturating_add(total_body) > MAX_HEADER_BYTES {
        return Err(Error::TooLarge);
    }
    let store_start = intro_end.checked_add(index_bytes).ok_or(Error::Corrupt)?;
    let end = store_start.checked_add(store_bytes).ok_or(Error::Corrupt)?;
    if bytes.len() < end {
        return Err(Error::Truncated);
    }

    let mut entries = Vec::with_capacity((nindex as usize).min(256));
    for i in 0..nindex as usize {
        let at = intro_end + i * INDEX_ENTRY_SIZE;
        entries.push(IndexEntry {
            tag: be_u32(bytes, at)?,
            kind: be_u32(bytes, at + 4)?,
            offset: be_u32(bytes, at + 8)?,
            count: be_u32(bytes, at + 12)?,
        });
    }
    Ok(HeaderSection { entries, store: &bytes[store_start..end], end })
}

/// Round `offset` relative to `base` up to an 8-byte boundary.
fn align_8_from(base: usize, offset: usize) -> Result<usize, Error> {
    let len = offset.checked_sub(base).ok_or(Error::Corrupt)?;
    let rem = len % 8;
    if rem == 0 { Ok(offset) } else { offset.checked_add(8 - rem).ok_or(Error::Corrupt) }
}

/// Parse an `.rpm` binary file's lead, signature header, and main header into
/// [`RpmInfo`]. Safe against truncated, corrupt, and overflowing inputs.
pub fn read_info(bytes: &[u8]) -> Result<RpmInfo, Error> {
    let _lead = parse_lead(bytes)?;
    let sig = parse_header(bytes, LEAD_SIZE)?;
    let main_start = align_8_from(LEAD_SIZE, sig.end)?;
    let main = parse_header(bytes, main_start)?;

    let mut info = RpmInfo { archive_size: bytes.len() as u64, ..RpmInfo::default() };
    let mut basenames: Vec<String> = Vec::new();
    let mut dirnames: Vec<String> = Vec::new();
    let mut dirindexes: Vec<u32> = Vec::new();

    for entry in &main.entries {
        let off = entry.offset as usize;
        match entry.tag {
            RPMTAG_NAME => {
                if matches!(entry.kind, RPM_TYPE_STRING | RPM_TYPE_I18NSTRING) {
                    info.name = c_str(main.store, off)?.to_string();
                }
            }
            RPMTAG_VERSION => {
                if entry.kind == RPM_TYPE_STRING {
                    info.version = c_str(main.store, off)?.to_string();
                }
            }
            RPMTAG_RELEASE => {
                if entry.kind == RPM_TYPE_STRING {
                    info.release = c_str(main.store, off)?.to_string();
                }
            }
            RPMTAG_SUMMARY => {
                if matches!(entry.kind, RPM_TYPE_STRING | RPM_TYPE_I18NSTRING) {
                    info.summary = c_str(main.store, off)?.to_string();
                }
            }
            RPMTAG_DESCRIPTION => {
                if matches!(entry.kind, RPM_TYPE_STRING | RPM_TYPE_I18NSTRING) {
                    info.description = c_str(main.store, off)?.to_string();
                }
            }
            RPMTAG_SIZE => {
                if entry.kind == RPM_TYPE_INT32 && entry.count >= 1 {
                    info.size_bytes = Some(u64::from(be_u32(main.store, off)?));
                }
            }
            RPMTAG_VENDOR => {
                if entry.kind == RPM_TYPE_STRING {
                    info.vendor = c_str(main.store, off)?.to_string();
                }
            }
            RPMTAG_PACKAGER => {
                if entry.kind == RPM_TYPE_STRING {
                    info.packager = c_str(main.store, off)?.to_string();
                }
            }
            RPMTAG_LICENSE => {
                if entry.kind == RPM_TYPE_STRING {
                    info.license = c_str(main.store, off)?.to_string();
                }
            }
            RPMTAG_URL => {
                if entry.kind == RPM_TYPE_STRING {
                    info.url = c_str(main.store, off)?.to_string();
                }
            }
            RPMTAG_ARCH => {
                if entry.kind == RPM_TYPE_STRING {
                    info.arch = c_str(main.store, off)?.to_string();
                }
            }
            RPMTAG_REQUIRENAME => {
                if matches!(entry.kind, RPM_TYPE_STRING_ARRAY | RPM_TYPE_STRING) {
                    let count = if entry.kind == RPM_TYPE_STRING { 1 } else { entry.count as usize };
                    info.requires = read_string_array(main.store, off, count)?;
                }
            }
            RPMTAG_BASENAMES => {
                if entry.kind == RPM_TYPE_STRING_ARRAY {
                    basenames = read_string_array(main.store, off, entry.count as usize)?;
                }
            }
            RPMTAG_DIRNAMES => {
                if entry.kind == RPM_TYPE_STRING_ARRAY {
                    dirnames = read_string_array(main.store, off, entry.count as usize)?;
                }
            }
            RPMTAG_DIRINDEXES if entry.kind == RPM_TYPE_INT32 => {
                dirindexes = read_u32_array(main.store, off, entry.count as usize)?;
            }
            _ => {}
        }
    }

    if info.name.is_empty() {
        return Err(Error::NoControl);
    }

    if !basenames.is_empty() && basenames.len() == dirindexes.len() {
        const MAX_PATHS_BYTES: usize = 16 << 20;
        let mut total_bytes = 0usize;
        info.files.reserve(basenames.len().min(1024));
        for (base, &idx) in basenames.iter().zip(&dirindexes) {
            let dir = dirnames.get(idx as usize).ok_or(Error::Corrupt)?;
            let add = dir.len().saturating_add(base.len());
            total_bytes = total_bytes.saturating_add(add);
            if total_bytes > MAX_PATHS_BYTES {
                return Err(Error::Corrupt);
            }
            info.files.push(format!("{dir}{base}"));
        }
    }

    Ok(info)
}

/// Tag value builder for constructing synthetic RPM headers in tests.
#[derive(Clone, Debug)]
pub enum TagValue<'a> {
    Int32(&'a [u32]),
    String(&'a str),
    I18nString(&'a str),
    StringArray(&'a [&'a str]),
}

fn encode_header(tags: &[(u32, TagValue<'_>)]) -> Vec<u8> {
    let mut index = Vec::with_capacity(tags.len() * INDEX_ENTRY_SIZE);
    let mut store = Vec::new();
    for (tag, val) in tags {
        let (kind, count, offset) = match val {
            TagValue::Int32(values) => {
                let rem = store.len() % 4;
                if rem != 0 {
                    store.resize(store.len() + (4 - rem), 0);
                }
                let off = store.len() as u32;
                for v in *values {
                    store.extend_from_slice(&v.to_be_bytes());
                }
                (RPM_TYPE_INT32, values.len() as u32, off)
            }
            TagValue::String(s) => {
                let off = store.len() as u32;
                store.extend_from_slice(s.as_bytes());
                store.push(0);
                (RPM_TYPE_STRING, 1, off)
            }
            TagValue::I18nString(s) => {
                let off = store.len() as u32;
                store.extend_from_slice(s.as_bytes());
                store.push(0);
                (RPM_TYPE_I18NSTRING, 1, off)
            }
            TagValue::StringArray(items) => {
                let off = store.len() as u32;
                for s in *items {
                    store.extend_from_slice(s.as_bytes());
                    store.push(0);
                }
                (RPM_TYPE_STRING_ARRAY, items.len() as u32, off)
            }
        };
        index.extend_from_slice(&tag.to_be_bytes());
        index.extend_from_slice(&kind.to_be_bytes());
        index.extend_from_slice(&offset.to_be_bytes());
        index.extend_from_slice(&count.to_be_bytes());
    }

    let mut out = Vec::with_capacity(HEADER_INTRO_SIZE + index.len() + store.len());
    out.extend_from_slice(&HEADER_MAGIC);
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(tags.len() as u32).to_be_bytes());
    out.extend_from_slice(&(store.len() as u32).to_be_bytes());
    out.extend_from_slice(&index);
    out.extend_from_slice(&store);
    out
}

/// Build a valid synthetic RPM binary package (lead + 8-byte aligned signature
/// header + main header) for tests and fixtures.
pub fn build(
    major: u8,
    lead_name: &str,
    sig_tags: &[(u32, TagValue<'_>)],
    main_tags: &[(u32, TagValue<'_>)],
) -> Vec<u8> {
    let mut out = alloc::vec![0u8; LEAD_SIZE];
    out[0..4].copy_from_slice(&LEAD_MAGIC);
    out[4] = major;
    out[5] = 0;
    out[6..8].copy_from_slice(&0u16.to_be_bytes()); // binary RPM
    out[8..10].copy_from_slice(&1u16.to_be_bytes()); // x86_64
    let name_bytes = lead_name.as_bytes();
    let copy_len = name_bytes.len().min(65);
    out[10..10 + copy_len].copy_from_slice(&name_bytes[..copy_len]);
    out[76..78].copy_from_slice(&1u16.to_be_bytes()); // Linux
    out[78..80].copy_from_slice(&5u16.to_be_bytes()); // RPMSIGTYPE_HEADERSIG

    let sig = encode_header(sig_tags);
    let sig_len = sig.len();
    out.extend_from_slice(&sig);
    let rem = sig_len % 8;
    if rem != 0 {
        out.resize(out.len() + (8 - rem), 0);
    }

    let main = encode_header(main_tags);
    out.extend_from_slice(&main);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rpm(major: u8) -> Vec<u8> {
        let size = [2_048_000u32];
        let requires = ["glibc >= 2.38", "gtk3", "libwayland-client"];
        let dirindexes = [0u32, 1u32, 1u32];
        let basenames = ["neocalc", "neocalc.desktop", "neocalc-cli.desktop"];
        let dirnames = ["/usr/bin/", "/usr/share/applications/"];
        build(
            major,
            "neocalc-1.4.2-1.fc41",
            // Intentionally odd-sized store so 8-byte signature padding is exercised.
            &[(269, TagValue::String("sig"))],
            &[
                (RPMTAG_NAME, TagValue::String("neocalc")),
                (RPMTAG_VERSION, TagValue::String("1.4.2")),
                (RPMTAG_RELEASE, TagValue::String("1.fc41")),
                (RPMTAG_SUMMARY, TagValue::I18nString("Scientific calculator")),
                (RPMTAG_DESCRIPTION, TagValue::I18nString("Fast calculator for Fedora.")),
                (RPMTAG_SIZE, TagValue::Int32(&size)),
                (RPMTAG_VENDOR, TagValue::String("Fedora Project <releng@fedoraproject.org>")),
                (RPMTAG_LICENSE, TagValue::String("MIT")),
                (RPMTAG_URL, TagValue::String("https://example.org/neocalc")),
                (RPMTAG_ARCH, TagValue::String("x86_64")),
                (RPMTAG_REQUIRENAME, TagValue::StringArray(&requires)),
                (RPMTAG_DIRINDEXES, TagValue::Int32(&dirindexes)),
                (RPMTAG_BASENAMES, TagValue::StringArray(&basenames)),
                (RPMTAG_DIRNAMES, TagValue::StringArray(&dirnames)),
            ],
        )
    }

    #[test]
    fn parses_rpm_v3_and_v4_headers_and_file_list() {
        for major in [3u8, 4u8] {
            let bytes = sample_rpm(major);
            let lead = parse_lead(&bytes).unwrap();
            assert_eq!(lead.major, major);
            assert_eq!(lead.name, "neocalc-1.4.2-1.fc41");

            let info = read_info(&bytes).unwrap();
            assert_eq!(info.name, "neocalc");
            assert_eq!(info.version, "1.4.2");
            assert_eq!(info.release, "1.fc41");
            assert_eq!(info.full_version(), "1.4.2-1.fc41");
            assert_eq!(info.arch, "x86_64");
            assert_eq!(info.summary, "Scientific calculator");
            assert_eq!(info.description, "Fast calculator for Fedora.");
            assert_eq!(info.publisher(), "Fedora Project");
            assert_eq!(info.license, "MIT");
            assert_eq!(info.url, "https://example.org/neocalc");
            assert_eq!(info.size_bytes, Some(2_048_000));
            assert_eq!(info.requires, ["glibc >= 2.38", "gtk3", "libwayland-client"]);
            assert_eq!(
                info.files,
                [
                    "/usr/bin/neocalc",
                    "/usr/share/applications/neocalc.desktop",
                    "/usr/share/applications/neocalc-cli.desktop",
                ]
            );
            assert_eq!(
                info.desktop_files(),
                ["/usr/share/applications/neocalc.desktop", "/usr/share/applications/neocalc-cli.desktop"]
            );
        }
    }

    #[test]
    fn builds_fedora_install_plan_and_desktop_entry() {
        let info = read_info(&sample_rpm(3)).unwrap();
        let plan = plan_install("/home/poly/Downloads/neocalc.rpm", info.clone());
        assert_eq!(plan.base_root, "/var/lib/poly/bases/fedora");
        assert_eq!(plan.install_cmd, ["/usr/bin/dnf", "install", "-y", "--", "/home/poly/Downloads/neocalc.rpm"]);
        assert_eq!(plan.uninstall_cmd, ["/usr/bin/rpm", "-e", "--", "neocalc"]);
        assert_eq!(plan.desktop_files.len(), 2);

        let id = desktop_id("neocalc");
        assert!(is_rpm_id(&id));
        assert!(!is_rpm_id("poly-rpm-..bad.desktop"));
        let entry = desktop_file(&info, "/usr/bin/neocalc");
        assert_eq!(desktop_value(&entry, "Name"), Some("neocalc"));
        assert_eq!(desktop_value(&entry, PACKAGE_KEY), Some("neocalc"));
        assert_eq!(desktop_value(&entry, VERSION_KEY), Some("1.4.2-1.fc41"));
        assert_eq!(desktop_value(&entry, BASE_KEY), Some(FEDORA_BASE_ROOT));
    }

    #[test]
    fn rejects_invalid_truncated_and_corrupt_rpms() {
        assert_eq!(read_info(b"not an rpm"), Err(Error::NotThisFormat));
        assert_eq!(read_info(&[0xed, 0xab]), Err(Error::Truncated));

        let mut bad_major = sample_rpm(3);
        bad_major[4] = 9;
        assert_eq!(read_info(&bad_major), Err(Error::NotThisFormat));

        let full = sample_rpm(3);
        assert_eq!(read_info(&full[..LEAD_SIZE + 8]), Err(Error::Truncated));
        assert_eq!(read_info(&full[..full.len() - 4]), Err(Error::Truncated));

        // Corrupt signature header magic.
        let mut bad_sig = sample_rpm(3);
        bad_sig[LEAD_SIZE] = 0x00;
        assert_eq!(read_info(&bad_sig), Err(Error::Corrupt));

        // Out-of-bounds dirindex.
        let bad_idx = build(
            3,
            "bad",
            &[],
            &[
                (RPMTAG_NAME, TagValue::String("bad")),
                (RPMTAG_DIRINDEXES, TagValue::Int32(&[99])),
                (RPMTAG_BASENAMES, TagValue::StringArray(&["bin"])),
                (RPMTAG_DIRNAMES, TagValue::StringArray(&["/usr/bin/"])),
            ],
        );
        assert_eq!(read_info(&bad_idx), Err(Error::Corrupt));

        // Missing RPMTAG_NAME.
        let no_name = build(3, "noname", &[], &[(RPMTAG_VERSION, TagValue::String("1.0"))]);
        assert_eq!(read_info(&no_name), Err(Error::NoControl));

        // Package name safety check.
        assert!(is_package_name("neocalc"));
        assert!(is_package_name("libstdc++-devel"));
        assert!(!is_package_name(""));
        assert!(!is_package_name("-rf"));
        assert!(!is_package_name("foo/bar"));
    }
}
