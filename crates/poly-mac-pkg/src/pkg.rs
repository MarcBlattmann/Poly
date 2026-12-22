//! macOS flat `.pkg` inspector, payload decoder (gzip/PBZX/xz + `odc`/`newc`/`crc` cpio),
//! `Info.plist` metadata parser, and [`InstallPlan`] builder.
//!
//! Written strictly from public Apple flat package documentation (`PackageInfo`,
//! `Distribution`, `Info.plist`), POSIX.1-1988 `cpio(5)` (`odc` / `070707`),
//! `poly-cpio` (`newc` / `crc`), and the public PBZX chunk stream layout.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use poly_vfs::FileType;

use crate::xar::XarArchive;
use crate::xml::{self, plist_dict_str};
use crate::{Error, Limits, gzip};

/// Magic bytes of a PBZX-framed installer payload.
pub const PBZX_MAGIC: [u8; 4] = *b"pbzx";
/// Magic bytes of an `odc` (POSIX portable ASCII) cpio archive.
pub const ODC_MAGIC: &[u8; 6] = b"070707";
/// Length of an `odc` cpio entry header.
pub const ODC_HEADER_LEN: usize = 76;
/// Magic bytes of an `.xz` stream.
const XZ_MAGIC: [u8; 6] = [0xFD, b'7', b'z', b'X', b'Z', 0x00];

/// Parsed `PackageInfo` metadata for a component package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageInfo {
    pub identifier: String,
    pub version: String,
    pub install_location: String,
    pub auth: Option<String>,
    pub number_of_files: Option<u64>,
    pub install_kbytes: Option<u64>,
}

/// One component `<pkg-ref>` entry referenced by a `Distribution` XML.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComponentRef {
    pub id: String,
    pub version: Option<String>,
    /// Relative path inside the XAR container (e.g. `MyApp.pkg`), stripped of leading `#`.
    pub path: Option<String>,
    pub auth: Option<String>,
}

/// Parsed `Distribution` XML for a product archive `.pkg`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Distribution {
    pub title: Option<String>,
    pub pkg_refs: Vec<ComponentRef>,
}

/// User-facing message shown when an Apple Silicon (`arm64`-only) macOS app is
/// opened or installed on x86_64 Poly without an x86_64 slice.
pub const ARM64_ONLY_MESSAGE: &str = "ARM64-only macOS app; x86_64 or Universal binary required on x86_64 Poly";

const MH_MAGIC_64_LE: [u8; 4] = [0xCF, 0xFA, 0xED, 0xFE];
const MH_MAGIC_64_BE: [u8; 4] = [0xFE, 0xED, 0xFA, 0xCF];
const FAT_MAGIC_32: [u8; 4] = [0xCA, 0xFE, 0xBA, 0xBE];
const FAT_MAGIC_64: [u8; 4] = [0xCA, 0xFE, 0xBA, 0xBF];
const CPU_TYPE_X86_64: u32 = 0x0100_0007;
const CPU_TYPE_ARM64: u32 = 0x0100_000C;

/// Detected Mach-O CPU architecture(s) of a macOS `.app` executable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MacArch {
    /// Contains an `x86_64` thin binary (or fat archive with only `x86_64`).
    X86_64,
    /// Universal binary containing both `x86_64` and `arm64` slices.
    Universal,
    /// Apple Silicon (`arm64`-only) binary with no `x86_64` slice.
    Arm64Only,
    /// Mach-O binary for another CPU architecture (e.g. `i386` / `ppc`).
    Other,
    /// Executable was not a recognized Mach-O binary (e.g. shell script or missing).
    #[default]
    Unknown,
}

impl MacArch {
    /// Whether this binary can execute natively on x86_64 Poly.
    pub const fn supports_x86_64(self) -> bool {
        matches!(self, Self::X86_64 | Self::Universal)
    }

    /// Human-readable architecture label for installer UI.
    pub const fn label(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Universal => "Universal (x86_64 + arm64)",
            Self::Arm64Only => "arm64 (Apple Silicon only)",
            Self::Other => "unsupported Mach-O architecture",
            Self::Unknown => "unknown",
        }
    }
}

/// Inspect the leading bytes of a file to determine its Mach-O CPU architecture.
///
/// Handles thin 64-bit Mach-O (`MH_MAGIC_64`) and Universal/Fat archives
/// (`FAT_MAGIC`, `FAT_MAGIC_64`) without panicking on short or corrupt input.
pub fn inspect_macho_arch(bytes: &[u8]) -> MacArch {
    if bytes.len() < 8 {
        return MacArch::Unknown;
    }
    let magic: [u8; 4] = [bytes[0], bytes[1], bytes[2], bytes[3]];
    if magic == MH_MAGIC_64_LE {
        return match u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) {
            CPU_TYPE_X86_64 => MacArch::X86_64,
            CPU_TYPE_ARM64 => MacArch::Arm64Only,
            _ => MacArch::Other,
        };
    }
    if magic == MH_MAGIC_64_BE {
        return match u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) {
            CPU_TYPE_X86_64 => MacArch::X86_64,
            CPU_TYPE_ARM64 => MacArch::Arm64Only,
            _ => MacArch::Other,
        };
    }
    let entry_size = if magic == FAT_MAGIC_32 {
        20usize
    } else if magic == FAT_MAGIC_64 {
        32usize
    } else {
        return MacArch::Unknown;
    };
    let nfat = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    // Guard against Java `.class` files (which share `0xCAFEBABE` with large minor/major version numbers).
    if nfat == 0 || nfat > 32 {
        return MacArch::Unknown;
    }
    let mut has_x86_64 = false;
    let mut has_arm64 = false;
    let mut saw_any = false;
    for i in 0..nfat {
        let off = 8 + i * entry_size;
        if off + 4 > bytes.len() {
            break;
        }
        saw_any = true;
        let cpu = u32::from_be_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
        if cpu == CPU_TYPE_X86_64 {
            has_x86_64 = true;
        } else if cpu == CPU_TYPE_ARM64 {
            has_arm64 = true;
        }
    }
    match (has_x86_64, has_arm64, saw_any) {
        (true, true, _) => MacArch::Universal,
        (true, false, _) => MacArch::X86_64,
        (false, true, _) => MacArch::Arm64Only,
        (false, false, true) => MacArch::Other,
        (false, false, false) => MacArch::Unknown,
    }
}

/// Metadata extracted from a macOS `.app/Contents/Info.plist`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MacAppMetadata {
    pub display_name: Option<String>,
    pub bundle_name: String,
    pub identifier: String,
    pub short_version: Option<String>,
    pub bundle_version: Option<String>,
    pub executable: Option<String>,
    pub icon_file: Option<String>,
    /// Directory name of the bundle (e.g. `"Demo.app"`).
    pub bundle_dir_name: String,
    /// Detected Mach-O architecture of the bundle's primary executable.
    pub arch: MacArch,
}

impl MacAppMetadata {
    /// Human-friendly name for UI and launcher entries.
    pub fn label(&self) -> &str {
        self.display_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| (!self.bundle_name.is_empty()).then_some(self.bundle_name.as_str()))
            .unwrap_or(&self.bundle_dir_name)
    }

    /// Preferred version string (`CFBundleShortVersionString`, falling back to `CFBundleVersion`).
    pub fn version(&self) -> Option<&str> {
        self.short_version
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.bundle_version.as_deref().filter(|s| !s.is_empty()))
    }
}

/// Kind of extracted payload entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayloadKind {
    File,
    Directory,
    Symlink,
}

/// One normalized file system entry extracted from a `.pkg` `Payload` or `.dmg` volume.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayloadEntry {
    /// Clean relative path without leading `/`, `./`, or `..` components.
    pub path: String,
    pub kind: PayloadKind,
    /// POSIX mode bits (file type and permissions).
    pub mode: u32,
    /// File contents (empty for directories and symlinks).
    pub data: Vec<u8>,
    /// Symlink target (populated when `kind == PayloadKind::Symlink`).
    pub symlink_target: Option<String>,
}

/// Desktop launcher metadata generated for an installed `.app` bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LauncherEntry {
    pub name: String,
    pub identifier: String,
    pub bundle_path: String,
    pub exec_path: Option<String>,
    pub icon_path: Option<String>,
    pub version: Option<String>,
}

/// Complete installation plan produced by inspecting a `.pkg` or `.dmg`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallPlan {
    pub package_id: String,
    pub version: String,
    pub title: String,
    pub install_root: String,
    pub apps: Vec<MacAppMetadata>,
    pub launchers: Vec<LauncherEntry>,
    pub entries: Vec<PayloadEntry>,
}

/// Parsed macOS flat `.pkg` package (either component `.pkg` or product archive).
#[derive(Clone, Debug)]
pub struct PkgPackage {
    pub distribution: Option<Distribution>,
    pub package_infos: Vec<(String, PackageInfo)>,
    pub entries: Vec<PayloadEntry>,
    pub apps: Vec<MacAppMetadata>,
}

impl PkgPackage {
    /// Inspect and unpack a flat `.pkg` from raw bytes using default [`Limits`].
    pub fn parse(raw: &[u8]) -> Result<Self, Error> {
        Self::parse_with_limits(raw, &Limits::default())
    }

    /// Inspect and unpack a flat `.pkg` with explicit size limits.
    pub fn parse_with_limits(raw: &[u8], limits: &Limits) -> Result<Self, Error> {
        let xar = XarArchive::parse_with_limits(raw, limits)?;

        let distribution = if let Some(dist_entry) = xar.find("Distribution") {
            let xml_bytes = xar.extract(dist_entry, limits.max_xml_bytes)?;
            Some(parse_distribution(&xml_bytes)?)
        } else {
            None
        };

        let mut package_infos = Vec::new();
        let mut entries = Vec::new();

        // Collect component PackageInfo documents (root or nested `*.pkg/PackageInfo`).
        let pkg_info_entries: Vec<_> = xar
            .entries()
            .iter()
            .filter(|e| e.name == "PackageInfo" && e.kind == crate::xar::XarEntryKind::File)
            .cloned()
            .collect();

        for pi_entry in &pkg_info_entries {
            let xml_bytes = xar.extract(pi_entry, limits.max_xml_bytes)?;
            let pi = parse_package_info(&xml_bytes)?;
            let component_prefix = pi_entry.path.rfind('/').map(|idx| &pi_entry.path[..idx]).unwrap_or("");
            package_infos.push((String::from(component_prefix), pi));
        }

        // Extract every Payload stream (root `Payload` or `<component>.pkg/Payload`).
        let payload_entries: Vec<_> = xar
            .entries()
            .iter()
            .filter(|e| e.name == "Payload" && e.kind == crate::xar::XarEntryKind::File)
            .cloned()
            .collect();

        if payload_entries.is_empty() {
            return Err(Error::NotFound("flat .pkg contains no Payload entry"));
        }

        let mut remaining_payload = limits.max_payload_bytes;
        let mut remaining_entries = limits.max_entries;
        for pl_entry in &payload_entries {
            let component_prefix = pl_entry.path.rfind('/').map(|idx| &pl_entry.path[..idx]).unwrap_or("");
            let install_loc = package_infos
                .iter()
                .find(|(pfx, _)| pfx == component_prefix)
                .map(|(_, pi)| pi.install_location.as_str())
                .unwrap_or("");
            let norm_loc = normalize_install_location(install_loc);

            let sub_limits = Limits { max_payload_bytes: remaining_payload, max_entries: remaining_entries, ..*limits };
            let raw_payload = xar.extract(pl_entry, remaining_payload)?;
            let cpio_bytes = decode_payload(&raw_payload, &sub_limits)?;
            let mut parsed = parse_cpio(&cpio_bytes, &sub_limits)?;
            let payload_sum: usize = parsed.iter().map(|i| i.data.len()).sum();
            if payload_sum > remaining_payload || parsed.len() > remaining_entries {
                return Err(Error::LimitExceeded("cumulative .pkg payload limit exceeded"));
            }
            remaining_payload -= payload_sum;
            remaining_entries -= parsed.len();
            for item in &mut parsed {
                if !norm_loc.is_empty() && !is_under_applications(&item.path) {
                    item.path = format!("{norm_loc}/{}", item.path);
                }
            }
            entries.extend(parsed);
        }

        let apps = discover_apps(&entries)?;
        Ok(Self { distribution, package_infos, entries, apps })
    }

    /// Build a concrete [`InstallPlan`] placing `.app` bundles under `target_apps_dir`
    /// (typically `"/Applications"`).
    pub fn build_install_plan(&self, target_apps_dir: &str) -> Result<InstallPlan, Error> {
        let root = normalize_abs_dir(target_apps_dir)?;
        let primary_info = self.package_infos.first().map(|(_, p)| p);
        let package_id = primary_info
            .map(|p| p.identifier.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| self.apps.first().map(|a| a.identifier.clone()))
            .unwrap_or_else(|| String::from("org.poly.unknown-pkg"));
        let version = primary_info
            .map(|p| p.version.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| self.apps.first().and_then(|a| a.version()).map(String::from))
            .unwrap_or_else(|| String::from("0.0.0"));
        let title = self
            .distribution
            .as_ref()
            .and_then(|d| d.title.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| self.apps.first().map(|a| String::from(a.label())))
            .unwrap_or_else(|| package_id.clone());

        let mapped_entries = remap_entries_into_apps(&self.entries);
        let launchers = build_launchers(&self.apps, &root);

        Ok(InstallPlan {
            package_id,
            version,
            title,
            install_root: root,
            apps: self.apps.clone(),
            launchers,
            entries: mapped_entries,
        })
    }
}

/// Parse a `PackageInfo` XML document.
pub fn parse_package_info(xml_bytes: &[u8]) -> Result<PackageInfo, Error> {
    let root = xml::parse(xml_bytes)?;
    if root.name != "pkg-info" {
        return Err(Error::InvalidFormat("PackageInfo root element is not <pkg-info>"));
    }
    Ok(PackageInfo {
        identifier: String::from(root.attr("identifier").unwrap_or("")),
        version: String::from(root.attr("version").unwrap_or("")),
        install_location: String::from(root.attr("install-location").unwrap_or("")),
        auth: root.attr("auth").map(String::from),
        number_of_files: root.attr("numberOfFiles").and_then(|s| s.parse().ok()),
        install_kbytes: root.attr("installKBytes").and_then(|s| s.parse().ok()),
    })
}

/// Parse a `Distribution` XML document.
pub fn parse_distribution(xml_bytes: &[u8]) -> Result<Distribution, Error> {
    let root = xml::parse(xml_bytes)?;
    if root.name != "installer-gui-script" && root.name != "installer-script" {
        return Err(Error::InvalidFormat("Distribution root element is not <installer-gui-script>"));
    }
    let title = root.child_text("title").filter(|s| !s.is_empty()).map(String::from);

    let mut pkg_refs = Vec::new();
    for elem in root.children_named("pkg-ref") {
        let id = elem.attr("id").unwrap_or("").trim();
        if id.is_empty() {
            continue;
        }
        let version = elem.attr("version").map(String::from);
        let auth = elem.attr("auth").map(String::from);
        let raw_path = elem.trimmed_text();
        let path = (!raw_path.is_empty()).then(|| String::from(raw_path.trim_start_matches('#')));

        // Merge with existing entry of the same id (Distribution often splits attrs and body across two <pkg-ref> tags).
        if let Some(existing) = pkg_refs.iter_mut().find(|r: &&mut ComponentRef| r.id == id) {
            if existing.version.is_none() {
                existing.version = version;
            }
            if existing.auth.is_none() {
                existing.auth = auth;
            }
            if existing.path.is_none() {
                existing.path = path;
            }
        } else {
            pkg_refs.push(ComponentRef { id: String::from(id), version, path, auth });
        }
    }

    Ok(Distribution { title, pkg_refs })
}

/// Parse an `Info.plist` XML document into [`MacAppMetadata`].
pub fn parse_info_plist(plist_bytes: &[u8], bundle_dir_name: &str) -> Result<MacAppMetadata, Error> {
    let value = xml::safe_parse_plist(plist_bytes)?;
    let display_name = plist_dict_str(&value, "CFBundleDisplayName").map(String::from);
    let raw_name = plist_dict_str(&value, "CFBundleName").map(String::from);
    let identifier = plist_dict_str(&value, "CFBundleIdentifier")
        .map(String::from)
        .ok_or(Error::InvalidFormat("Info.plist missing CFBundleIdentifier"))?;
    let short_version = plist_dict_str(&value, "CFBundleShortVersionString").map(String::from);
    let bundle_version = plist_dict_str(&value, "CFBundleVersion").map(String::from);
    let executable = plist_dict_str(&value, "CFBundleExecutable").map(String::from);
    let icon_file = plist_dict_str(&value, "CFBundleIconFile").map(String::from);

    let fallback_name = bundle_dir_name.strip_suffix(".app").unwrap_or(bundle_dir_name);
    let bundle_name = raw_name.or_else(|| display_name.clone()).unwrap_or_else(|| String::from(fallback_name));

    Ok(MacAppMetadata {
        display_name,
        bundle_name,
        identifier,
        short_version,
        bundle_version,
        executable,
        icon_file,
        bundle_dir_name: String::from(bundle_dir_name),
        arch: MacArch::Unknown,
    })
}

/// Decode a `.pkg` `Payload` stream:
/// - PBZX (`pbzx`) wrapping raw or xz-compressed cpio chunks
/// - gzip (`1f 8b`) wrapping cpio
/// - xz (`fd 37 7a 58 5a 00`) wrapping cpio
/// - raw cpio (`070707` / `070701` / `070702`)
pub fn decode_payload(raw: &[u8], limits: &Limits) -> Result<Vec<u8>, Error> {
    if raw.starts_with(&PBZX_MAGIC) {
        return decode_pbzx(raw, limits.max_payload_bytes);
    }
    if gzip::is_gzip(raw) {
        return gzip::decompress(raw, limits.max_payload_bytes);
    }
    if raw.starts_with(&XZ_MAGIC) {
        return poly_compress::xz::decompress_stream(raw, limits.max_payload_bytes).map_err(|e| match e {
            poly_compress::Error::TooLarge => Error::LimitExceeded("xz payload exceeds limit"),
            poly_compress::Error::Corrupt => Error::CorruptData("corrupt xz payload"),
            poly_compress::Error::Unsupported => Error::UnsupportedFormat("unsupported xz payload"),
        });
    }
    if is_cpio(raw) {
        if raw.len() > limits.max_payload_bytes {
            return Err(Error::LimitExceeded("raw cpio payload exceeds limit"));
        }
        return Ok(raw.to_vec());
    }
    Err(Error::UnsupportedFormat("unrecognized .pkg Payload format"))
}

/// Decode a PBZX chunk container (magic `"pbzx"`, `u64` BE flags/chunk_size,
/// then `(u64 BE chunk_flags, u64 BE chunk_len, bytes[chunk_len])` frames).
pub fn decode_pbzx(data: &[u8], max_out: usize) -> Result<Vec<u8>, Error> {
    if data.len() < 12 || !data.starts_with(&PBZX_MAGIC) {
        return Err(Error::InvalidFormat("bad PBZX header"));
    }
    let mut pos = 12usize; // 4-byte magic + 8-byte global flags/chunk size
    let mut out = Vec::new();

    while pos < data.len() {
        let hdr = data
            .get(pos..pos.checked_add(16).ok_or(Error::Truncated("PBZX chunk header overflow"))?)
            .ok_or(Error::Truncated("truncated PBZX chunk header"))?;
        let flags = u64::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3], hdr[4], hdr[5], hdr[6], hdr[7]]);
        let len_u64 = u64::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11], hdr[12], hdr[13], hdr[14], hdr[15]]);
        let len = usize::try_from(len_u64).map_err(|_| Error::LimitExceeded("PBZX chunk length overflow"))?;
        pos += 16;
        let end = pos.checked_add(len).ok_or(Error::Truncated("PBZX chunk end overflow"))?;
        let chunk = data.get(pos..end).ok_or(Error::Truncated("truncated PBZX chunk data"))?;
        pos = end;

        let remaining = max_out.checked_sub(out.len()).ok_or(Error::LimitExceeded("PBZX output limit exceeded"))?;
        if chunk.starts_with(&XZ_MAGIC) {
            let decoded = poly_compress::xz::decompress_stream(chunk, remaining).map_err(|e| match e {
                poly_compress::Error::TooLarge => Error::LimitExceeded("PBZX xz chunk exceeds limit"),
                poly_compress::Error::Corrupt => Error::CorruptData("corrupt PBZX xz chunk"),
                poly_compress::Error::Unsupported => Error::UnsupportedFormat("unsupported PBZX xz chunk"),
            })?;
            out.extend_from_slice(&decoded);
        } else {
            if chunk.len() > remaining {
                return Err(Error::LimitExceeded("PBZX raw chunk exceeds limit"));
            }
            out.extend_from_slice(chunk);
        }

        // High bit (1 << 24) indicates more chunks follow in standard PBZX streams.
        if flags & (1 << 24) == 0 && pos >= data.len() {
            break;
        }
    }

    Ok(out)
}

/// Returns `true` if `data` starts with a supported cpio magic (`070707`, `070701`, or `070702`).
pub fn is_cpio(data: &[u8]) -> bool {
    data.starts_with(ODC_MAGIC) || data.starts_with(poly_cpio::NEWC_MAGIC) || data.starts_with(poly_cpio::CRC_MAGIC)
}

/// Parse an `odc` (`070707`), `newc` (`070701`), or `crc` (`070702`) cpio stream.
pub fn parse_cpio(data: &[u8], limits: &Limits) -> Result<Vec<PayloadEntry>, Error> {
    if data.starts_with(ODC_MAGIC) {
        return parse_odc_cpio(data, limits);
    }
    if data.starts_with(poly_cpio::NEWC_MAGIC) || data.starts_with(poly_cpio::CRC_MAGIC) {
        let mut out = Vec::new();
        for item in poly_cpio::entries(data) {
            let entry = item.map_err(|_| Error::CorruptData("corrupt newc/crc cpio payload"))?;
            if out.len() >= limits.max_entries {
                return Err(Error::LimitExceeded("cpio entry count limit exceeded"));
            }
            let raw_name =
                core::str::from_utf8(entry.name).map_err(|_| Error::InvalidFormat("non-UTF-8 cpio entry name"))?;
            let Some(path) = sanitize_rel_path(raw_name)? else {
                continue;
            };
            push_cpio_entry(&mut out, path, entry.header.mode, entry.data)?;
        }
        return Ok(out);
    }
    Err(Error::InvalidFormat("unsupported cpio archive magic"))
}

/// Parse a POSIX.1-1988 portable ASCII (`odc` / `070707`) cpio archive.
fn parse_odc_cpio(data: &[u8], limits: &Limits) -> Result<Vec<PayloadEntry>, Error> {
    let mut pos = 0usize;
    let mut out = Vec::new();

    while pos < data.len() {
        // Skip trailing NUL padding between/after archives.
        if data[pos] == 0 {
            while pos < data.len() && data[pos] == 0 {
                pos += 1;
            }
            if pos >= data.len() {
                break;
            }
        }

        let hdr_end = pos.checked_add(ODC_HEADER_LEN).ok_or(Error::Truncated("odc header overflow"))?;
        let hdr = data.get(pos..hdr_end).ok_or(Error::Truncated("truncated odc cpio header"))?;
        if &hdr[0..6] != ODC_MAGIC {
            return Err(Error::InvalidFormat("bad odc cpio magic"));
        }
        let mode = parse_octal(&hdr[18..24])? as u32;
        let namesize =
            usize::try_from(parse_octal(&hdr[59..65])?).map_err(|_| Error::LimitExceeded("odc namesize overflow"))?;
        let filesize =
            usize::try_from(parse_octal(&hdr[65..76])?).map_err(|_| Error::LimitExceeded("odc filesize overflow"))?;

        if namesize == 0 {
            return Err(Error::InvalidFormat("empty odc cpio namesize"));
        }
        let name_end = hdr_end.checked_add(namesize).ok_or(Error::Truncated("odc name overflow"))?;
        let name_bytes = data.get(hdr_end..name_end).ok_or(Error::Truncated("truncated odc cpio name"))?;
        if name_bytes.last() != Some(&0) {
            return Err(Error::InvalidFormat("unterminated odc cpio name"));
        }
        let name_no_nul = &name_bytes[..namesize - 1];
        let body_end = name_end.checked_add(filesize).ok_or(Error::Truncated("odc body overflow"))?;
        let body = data.get(name_end..body_end).ok_or(Error::Truncated("truncated odc cpio body"))?;
        pos = body_end;

        if name_no_nul == poly_cpio::TRAILER {
            break;
        }
        if out.len() >= limits.max_entries {
            return Err(Error::LimitExceeded("cpio entry count limit exceeded"));
        }
        let raw_name =
            core::str::from_utf8(name_no_nul).map_err(|_| Error::InvalidFormat("non-UTF-8 odc cpio entry name"))?;
        let Some(path) = sanitize_rel_path(raw_name)? else {
            continue;
        };
        push_cpio_entry(&mut out, path, mode, body)?;
    }

    Ok(out)
}

fn push_cpio_entry(out: &mut Vec<PayloadEntry>, path: String, mode: u32, data: &[u8]) -> Result<(), Error> {
    let ftype = FileType::from_mode(mode);
    match ftype {
        Some(FileType::Directory) => {
            out.push(PayloadEntry { path, kind: PayloadKind::Directory, mode, data: Vec::new(), symlink_target: None })
        }
        Some(FileType::Symlink) => {
            let target =
                core::str::from_utf8(data).map_err(|_| Error::InvalidFormat("non-UTF-8 symlink target in cpio"))?;
            out.push(PayloadEntry {
                path,
                kind: PayloadKind::Symlink,
                mode,
                data: Vec::new(),
                symlink_target: Some(String::from(target)),
            });
        }
        Some(FileType::Regular) | None => {
            out.push(PayloadEntry { path, kind: PayloadKind::File, mode, data: data.to_vec(), symlink_target: None })
        }
        _ => {}
    }
    Ok(())
}

fn parse_octal(field: &[u8]) -> Result<u64, Error> {
    let mut val = 0u64;
    for &b in field {
        if !(b'0'..=b'7').contains(&b) {
            return Err(Error::InvalidFormat("invalid octal digit in odc cpio header"));
        }
        val = val
            .checked_mul(8)
            .and_then(|v| v.checked_add(u64::from(b - b'0')))
            .ok_or(Error::LimitExceeded("octal value overflow in odc header"))?;
    }
    Ok(val)
}

/// Sanitize a relative archive path, returning `Ok(None)` for `.` / empty root
/// and rejecting `..` path traversal or NUL bytes.
pub(crate) fn sanitize_rel_path(raw: &str) -> Result<Option<String>, Error> {
    if raw.contains('\0') {
        return Err(Error::PathTraversal("path contains NUL byte"));
    }
    let mut parts = Vec::new();
    for seg in raw.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(Error::PathTraversal("path traversal component '..' rejected"));
        }
        parts.push(seg);
    }
    if parts.is_empty() { Ok(None) } else { Ok(Some(parts.join("/"))) }
}

pub(crate) fn normalize_abs_dir(path: &str) -> Result<String, Error> {
    if path.contains('\0') {
        return Err(Error::PathTraversal("target path contains NUL byte"));
    }
    let mut parts = Vec::new();
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(Error::PathTraversal("target path contains '..'"));
        }
        parts.push(seg);
    }
    if parts.is_empty() { Ok(String::from("/")) } else { Ok(format!("/{}", parts.join("/"))) }
}

fn normalize_install_location(loc: &str) -> String {
    let trimmed = loc.trim().trim_matches('/');
    if trimmed.is_empty() || trimmed == "." { String::new() } else { String::from(trimmed) }
}

fn is_under_applications(path: &str) -> bool {
    path == "Applications" || path.starts_with("Applications/")
}

/// Scan payload entries for `.app/Contents/Info.plist` and parse their metadata
/// along with the Mach-O architecture of each bundle's primary executable.
pub(crate) fn discover_apps(entries: &[PayloadEntry]) -> Result<Vec<MacAppMetadata>, Error> {
    let mut apps = Vec::new();
    for entry in entries {
        if entry.kind != PayloadKind::File {
            continue;
        }
        if let Some(bundle_root) = entry.path.strip_suffix("/Contents/Info.plist") {
            let bundle_dir_name = bundle_root.rsplit('/').next().unwrap_or(bundle_root);
            if bundle_dir_name.ends_with(".app") {
                let mut meta = parse_info_plist(&entry.data, bundle_dir_name)?;
                let exact_exe = meta
                    .executable
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|exe| format!("{bundle_root}/Contents/MacOS/{exe}"));
                let macos_prefix = format!("{bundle_root}/Contents/MacOS/");
                let arch = exact_exe
                    .as_deref()
                    .and_then(|p| entries.iter().find(|e| e.kind == PayloadKind::File && e.path == p))
                    .map(|e| inspect_macho_arch(&e.data))
                    .unwrap_or_else(|| {
                        entries
                            .iter()
                            .filter(|e| e.kind == PayloadKind::File && e.path.starts_with(&macos_prefix))
                            .map(|e| inspect_macho_arch(&e.data))
                            .find(|&a| a != MacArch::Unknown)
                            .unwrap_or(MacArch::Unknown)
                    });
                meta.arch = arch;
                apps.push(meta);
            }
        }
    }
    Ok(apps)
}

/// Strip a leading `Applications/` prefix when remapping into `install_root`
/// (which defaults to `/Applications`).
pub(crate) fn remap_entries_into_apps(entries: &[PayloadEntry]) -> Vec<PayloadEntry> {
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let mapped = if entry.path == "Applications" {
            continue;
        } else if let Some(rest) = entry.path.strip_prefix("Applications/") {
            String::from(rest)
        } else {
            entry.path.clone()
        };
        out.push(PayloadEntry {
            path: mapped,
            kind: entry.kind,
            mode: entry.mode,
            data: entry.data.clone(),
            symlink_target: entry.symlink_target.clone(),
        });
    }
    out
}

/// Build desktop launcher entries for discovered `.app` bundles.
pub(crate) fn build_launchers(apps: &[MacAppMetadata], install_root: &str) -> Vec<LauncherEntry> {
    let root = install_root.trim_end_matches('/');
    apps.iter()
        .map(|app| {
            let bundle_path = format!("{root}/{}", app.bundle_dir_name);
            let exec_path = app
                .executable
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|exe| format!("{bundle_path}/Contents/MacOS/{exe}"));
            let icon_path = app.icon_file.as_deref().filter(|s| !s.is_empty()).map(|icon| {
                if icon.contains('.') {
                    format!("{bundle_path}/Contents/Resources/{icon}")
                } else {
                    format!("{bundle_path}/Contents/Resources/{icon}.icns")
                }
            });
            LauncherEntry {
                name: String::from(app.label()),
                identifier: app.identifier.clone(),
                bundle_path,
                exec_path,
                icon_path,
                version: app.version().map(String::from),
            }
        })
        .collect()
}
