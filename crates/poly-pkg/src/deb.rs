//! Reading a `.deb` (deb(5), format 2.0): an ar(5) archive of
//! `debian-binary` (the format's version), `control.tar` (the package's
//! control data: `control`, the maintainer scripts, `md5sums`, `conffiles`,
//! `triggers`, ...) and `data.tar` (its files), the tars compressed with
//! gzip, xz or zstd or not at all. The installer only reads the control
//! member, which is near the start of the file: a package of hundreds of
//! megabytes is described from its first kilobytes.

use crate::control::{self, Paragraph};
use crate::{Error, ar, tar};
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// The most a control member may be, compressed and decompressed: far more
/// than any package's (Chromium's is under 100 KiB compressed).
pub const CONTROL_LIMIT: usize = 64 << 20;

/// How many bytes from the start of a `.deb` reach the control member's
/// header in every package: the archive's magic, the `debian-binary`
/// member and one more header.
pub const HEAD: usize = 512;

/// Where the control member is, from the start of the file (`head`: at
/// least [`HEAD`] bytes, or the whole file if it is shorter).
pub fn control_member(head: &[u8]) -> Result<ar::Member, Error> {
    let members = ar::members(head)?;
    if members.first().is_none_or(|m| m.name != "debian-binary") {
        return Err(Error::NotThisFormat);
    }
    let m = members.into_iter().find(|m| m.name.starts_with("control.tar")).ok_or(Error::NoControl)?;
    if m.size > CONTROL_LIMIT as u64 {
        return Err(Error::TooLarge);
    }
    Ok(m)
}

/// Decompress a member by its name's suffix (deb(5): `.gz`, `.xz`, `.zst`
/// or none).
pub fn decompress(name: &str, data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    let from = |e: poly_compress::Error| match e {
        poly_compress::Error::TooLarge => Error::TooLarge,
        poly_compress::Error::Unsupported => Error::Compression,
        poly_compress::Error::Corrupt => Error::Corrupt,
    };
    match name.rsplit_once('.').map(|(_, ext)| ext) {
        Some("tar") => Ok(data.to_vec()),
        Some("xz") => poly_compress::xz::decompress_stream(data, limit).map_err(from),
        Some("zst") => poly_compress::zstd::decompress(data, limit).map_err(from),
        Some("gz") => gunzip(data, limit),
        _ => Err(Error::Compression),
    }
}

/// A gzip file (RFC 1952): a header with optional fields, a deflate
/// stream, a CRC and the length.
fn gunzip(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    if data.len() < 18 {
        return Err(Error::Truncated);
    }
    if data[0] != 0x1f || data[1] != 0x8b || data[2] != 8 {
        return Err(Error::Corrupt);
    }
    let flags = data[3];
    let mut at = 10usize;
    if flags & 4 != 0 {
        // FEXTRA: a two-byte length, then that many bytes.
        let len = data.get(at..at + 2).ok_or(Error::Truncated)?;
        at += 2 + usize::from(u16::from_le_bytes([len[0], len[1]]));
    }
    for bit in [8, 16] {
        // FNAME, FCOMMENT: zero-terminated strings.
        if flags & bit != 0 {
            let rest = data.get(at..).ok_or(Error::Truncated)?;
            at += rest.iter().position(|&b| b == 0).ok_or(Error::Truncated)? + 1;
        }
    }
    if flags & 2 != 0 {
        at += 2; // FHCRC
    }
    let stream = data.get(at..).ok_or(Error::Truncated)?;
    match poly_png::inflate::inflate(stream, limit) {
        Ok((out, _)) => Ok(out),
        Err(poly_png::InflateError::TooLarge) => Err(Error::TooLarge),
        Err(_) => Err(Error::Corrupt),
    }
}

/// The files of a control member (`name`: the member's name, for its
/// compression): `control`, `postinst`, `md5sums`, ...
pub fn control_files(name: &str, data: &[u8]) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let archive = decompress(name, data, CONTROL_LIMIT)?;
    Ok(tar::files(&archive)?.into_iter().map(|(n, d)| (n, d.to_vec())).collect())
}

/// The control files of the whole package file `deb`.
pub fn read_control_files(deb: &[u8]) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let m = control_member(deb)?;
    control_files(&m.name, ar::data(deb, &m)?)
}

/// Root path of the Debian stable compatibility base.
pub const DEBIAN_BASE_ROOT: &str = "/var/lib/poly/bases/debian";

/// Root path of the Ubuntu LTS compatibility base.
pub const UBUNTU_LTS_BASE_ROOT: &str = "/var/lib/poly/bases/ubuntu-lts";

/// Which `.deb` compatibility base a package should be routed into (ADR 0132).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DebBase {
    /// Standard Debian stable base (`/var/lib/poly/bases/debian`).
    #[default]
    DebianStable,
    /// Ubuntu LTS base (`/var/lib/poly/bases/ubuntu-lts`).
    UbuntuLts,
}

impl DebBase {
    /// Filesystem root for this base.
    pub fn root(self) -> &'static str {
        match self {
            DebBase::DebianStable => DEBIAN_BASE_ROOT,
            DebBase::UbuntuLts => UBUNTU_LTS_BASE_ROOT,
        }
    }

    /// Human-readable name for the installer UI.
    pub fn label(self) -> &'static str {
        match self {
            DebBase::DebianStable => "Debian stable",
            DebBase::UbuntuLts => "Ubuntu LTS",
        }
    }

    /// Short badge text for the installer confirmation view.
    pub fn badge(self) -> &'static str {
        match self {
            DebBase::DebianStable => "Debian stable",
            DebBase::UbuntuLts => "Ubuntu LTS",
        }
    }
}

/// The base-routing decision and a human-readable explanation for why it was chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebRouting {
    pub base: DebBase,
    pub reason: String,
}

impl Default for DebRouting {
    fn default() -> Self {
        DebRouting { base: DebBase::DebianStable, reason: "Compatible with the Debian stable base".to_string() }
    }
}

impl DebRouting {
    /// Filesystem root for the selected base.
    pub fn root(&self) -> &'static str {
        self.base.root()
    }
}

/// Ubuntu-specific package prefixes or exact names that do not exist in standard
/// Debian stable installations.
const UBUNTU_PACKAGE_PREFIXES: &[&str] = &["ubuntu-", "unity-", "libunity", "apport"];
const UBUNTU_PACKAGE_NAMES: &[&str] = &["libappindicator3-1", "libappindicator1", "whoopsie"];

fn contains_ascii_case(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    hb.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb))
}

/// Parse the leading `major.minor` pair from a Debian version constraint string
/// such as `2.39-0ubuntu8`, `2.38`, `2.34+deb12u1`, or `1:2.40`.
fn parse_glibc_version(ver: &str) -> Option<(u32, u32)> {
    let trimmed = ver.trim();
    let after_epoch = trimmed.split_once(':').map_or(trimmed, |(_, rest)| rest);
    let mut parts = after_epoch.split('.');
    let major_str = parts.next()?;
    let minor_raw = parts.next()?;
    let minor_digits: String = minor_raw.chars().take_while(|c| c.is_ascii_digit()).collect();
    if major_str.is_empty() || minor_digits.is_empty() {
        return None;
    }
    let major = major_str.parse::<u32>().ok()?;
    let minor = minor_digits.parse::<u32>().ok()?;
    Some((major, minor))
}

/// Check whether a dependency name is specific to Ubuntu.
fn is_ubuntu_package(name: &str) -> bool {
    let base = name.split(':').next().unwrap_or(name);
    UBUNTU_PACKAGE_NAMES.contains(&base) || UBUNTU_PACKAGE_PREFIXES.iter().any(|p| base.starts_with(p))
}

/// Check whether a Debian `lib*t64` time64 package name is present.
fn is_t64_library(name: &str) -> bool {
    let base = name.split(':').next().unwrap_or(name);
    base.starts_with("lib") && base.ends_with("t64")
}

/// Inspect a package's `Control` paragraph (`Version`, `Maintainer`,
/// `Original-Maintainer`, `Pre-Depends`, `Depends`) and choose whether it
/// belongs in Poly's Debian stable base or Ubuntu LTS base.
pub fn classify_base(p: &Paragraph) -> DebRouting {
    let version = p.get("Version").unwrap_or("").trim();
    if contains_ascii_case(version, "ubuntu") {
        return DebRouting {
            base: DebBase::UbuntuLts,
            reason: alloc::format!("Version '{version}' is built for Ubuntu"),
        };
    }

    for field in ["Maintainer", "Original-Maintainer"] {
        let val = p.get(field).unwrap_or("").trim();
        if contains_ascii_case(val, "ubuntu") {
            return DebRouting {
                base: DebBase::UbuntuLts,
                reason: alloc::format!("{field} identifies Ubuntu ({val})"),
            };
        }
    }

    let explicitly_debian = contains_ascii_case(version, "+deb")
        || contains_ascii_case(version, "~deb")
        || contains_ascii_case(p.get("Maintainer").unwrap_or(""), "debian");

    let mut t64_hit: Option<String> = None;
    let mut glibc_hit: Option<(u32, u32)> = None;

    for field in ["Pre-Depends", "Depends"] {
        let folded = p.folded(field).unwrap_or_default();
        for group in folded.split(',') {
            for alt in group.split('|') {
                let item = alt.trim();
                if item.is_empty() {
                    continue;
                }
                let pkg = item.split([' ', '(', '[', '<']).next().unwrap_or("");
                if is_ubuntu_package(pkg) {
                    return DebRouting {
                        base: DebBase::UbuntuLts,
                        reason: alloc::format!("{field} requires Ubuntu package '{pkg}'"),
                    };
                }
                if let Some(rest) = item.split_once('(').and_then(|(_, r)| r.split_once(')').map(|(c, _)| c)) {
                    let constraint = rest.trim();
                    if contains_ascii_case(constraint, "ubuntu") {
                        return DebRouting {
                            base: DebBase::UbuntuLts,
                            reason: alloc::format!("{field} pins Ubuntu version of '{pkg}' ({constraint})"),
                        };
                    }
                    let base_pkg = pkg.split(':').next().unwrap_or(pkg);
                    if base_pkg == "libc6"
                        && let Some(ver_str) = constraint.strip_prefix(">=").or_else(|| constraint.strip_prefix(">>"))
                        && let Some(ver) = parse_glibc_version(ver_str)
                    {
                        glibc_hit = match glibc_hit {
                            Some(prev) if prev >= ver => Some(prev),
                            _ => Some(ver),
                        };
                    }
                }
                if t64_hit.is_none() && is_t64_library(pkg) {
                    t64_hit = Some(pkg.split(':').next().unwrap_or(pkg).to_string());
                }
            }
        }
    }

    if !explicitly_debian {
        if let Some((maj, min)) = glibc_hit
            && (maj > 2 || (maj == 2 && min >= 38))
        {
            return DebRouting {
                base: DebBase::UbuntuLts,
                reason: alloc::format!("Requires glibc >= {maj}.{min} without Debian metadata; routing to Ubuntu LTS"),
            };
        }
        if let Some(lib) = t64_hit {
            return DebRouting {
                base: DebBase::UbuntuLts,
                reason: alloc::format!(
                    "Depends on time64 library '{lib}' without Debian metadata; routing to Ubuntu LTS"
                ),
            };
        }
    }

    DebRouting::default()
}

/// What a package says about itself (its `control` file, deb-control(5)).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    /// `Package`: the package's name.
    pub name: String,
    pub version: String,
    /// `Architecture`: `amd64`, `all`, ...
    pub architecture: String,
    /// The first line of `Description`.
    pub summary: String,
    /// The rest of `Description`, paragraphs separated by empty lines.
    pub description: String,
    pub maintainer: String,
    pub homepage: String,
    pub section: String,
    /// `Installed-Size`: what it takes on disk, in KiB.
    pub installed_kib: Option<u64>,
    /// The packages it needs (`Pre-Depends` and `Depends`: the first
    /// alternative of each).
    pub depends: Vec<String>,
    /// Chosen compatibility base (Debian stable or Ubuntu LTS) and why.
    pub routing: DebRouting,
}

impl Info {
    /// Read a `control` file.
    pub fn parse(control: &str) -> Result<Info, Error> {
        let p = control::first(control).ok_or(Error::NoControl)?;
        Info::from_paragraph(&p)
    }

    /// From a control paragraph (a `control` file's, or one of dpkg's
    /// status database).
    pub fn from_paragraph(p: &Paragraph) -> Result<Info, Error> {
        let get = |k: &str| p.get(k).unwrap_or("").to_string();
        let name = get("Package");
        if name.is_empty() {
            return Err(Error::NoControl);
        }
        let (summary, description) = control::description(p.get("Description").unwrap_or(""));
        let mut depends = Vec::new();
        for field in ["Pre-Depends", "Depends"] {
            for d in control::relation_names(&p.folded(field).unwrap_or_default()) {
                if !depends.contains(&d) {
                    depends.push(d);
                }
            }
        }
        let routing = classify_base(p);
        Ok(Info {
            name,
            version: get("Version"),
            architecture: get("Architecture"),
            summary,
            description,
            maintainer: get("Maintainer"),
            homepage: get("Homepage"),
            section: get("Section"),
            installed_kib: p.get("Installed-Size").and_then(|s| s.trim().parse().ok()),
            depends,
            routing,
        })
    }

    /// The selected `.deb` compatibility base.
    pub fn base(&self) -> DebBase {
        self.routing.base
    }

    /// Root path of the selected `.deb` compatibility base.
    pub fn base_root(&self) -> &'static str {
        self.routing.root()
    }

    /// The maintainer without the e-mail address (`Name <address>`).
    pub fn publisher(&self) -> &str {
        self.maintainer.split('<').next().unwrap_or("").trim()
    }
}

/// Read what the whole package file `deb` says about itself.
pub fn read_info(deb: &[u8]) -> Result<Info, Error> {
    let files = read_control_files(deb)?;
    let (_, control) = files.iter().find(|(n, _)| n == "control").ok_or(Error::NoControl)?;
    Info::parse(core::str::from_utf8(control).map_err(|_| Error::Corrupt)?)
}

/// A size in KiB as people read it: `812 KB`, `1.3 MB`, `2.1 GB`.
pub fn human_kib(kib: u64) -> String {
    if kib < 1024 {
        return alloc::format!("{kib} KB");
    }
    let kib128 = u128::from(kib);
    let (value, unit) =
        if kib < 1024 * 1024 { (kib128 * 10 / 1024, "MB") } else { (kib128 * 10 / (1024 * 1024), "GB") };
    alloc::format!("{}.{} {unit}", value / 10, value % 10)
}

/// A minimal `.deb` with `control` and other control files, uncompressed
/// (deb(5) allows it): for tests and fixtures.
pub fn build(control_files: &[(&str, &[u8])], data_files: &[(&str, &[u8])]) -> Vec<u8> {
    let control = tar::build(control_files);
    let data = tar::build(data_files);
    ar::build(&[("debian-binary", b"2.0\n"), ("control.tar", &control), ("data.tar", &data)])
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTROL: &[u8] = b"Package: hello-gui\nVersion: 1.2-3\nArchitecture: amd64\n\
Maintainer: Jane Doe <jane@example.org>\nInstalled-Size: 2048\n\
Pre-Depends: libc6 (>= 2.34)\nDepends: libgtk-3-0t64 | libgtk-3-0, libc6, hello-data (= 1.2-3)\n\
Section: utils\nHomepage: https://example.org/hello\n\
Description: says hello in a window\n A small program.\n";

    #[test]
    fn a_package_describes_itself() {
        let deb = build(&[("control", CONTROL), ("postinst", b"#!/bin/sh\n")], &[("usr/bin/hello", b"\x7fELF")]);
        let info = read_info(&deb).unwrap();
        assert_eq!(info.name, "hello-gui");
        assert_eq!(info.version, "1.2-3");
        assert_eq!(info.architecture, "amd64");
        assert_eq!(info.summary, "says hello in a window");
        assert_eq!(info.description, "A small program.");
        assert_eq!(info.publisher(), "Jane Doe");
        assert_eq!(info.installed_kib, Some(2048));
        assert_eq!(info.depends, ["libc6", "libgtk-3-0t64", "hello-data"]);
        let files = read_control_files(&deb).unwrap();
        assert_eq!(files.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["control", "postinst"]);
    }

    #[test]
    fn the_control_member_is_found_from_the_files_start() {
        let deb = build(&[("control", CONTROL)], &[("usr/share/big", &[0u8; 100_000])]);
        let m = control_member(&deb[..HEAD]).unwrap();
        assert_eq!((m.name.as_str(), m.offset), ("control.tar", 132));
        let files = control_files(&m.name, &deb[m.offset as usize..(m.offset + m.size) as usize]).unwrap();
        assert_eq!(Info::parse(core::str::from_utf8(&files[0].1).unwrap()).unwrap().name, "hello-gui");
    }

    #[test]
    fn what_is_wrong_with_a_file_is_said() {
        assert_eq!(read_info(b"not a package at all"), Err(Error::NotThisFormat));
        assert_eq!(read_info(&ar::build(&[("lib.o", b"12")])), Err(Error::NotThisFormat));
        assert_eq!(read_info(&ar::build(&[("debian-binary", b"2.0\n")])), Err(Error::NoControl));
        let deb = build(&[("control", CONTROL)], &[]);
        assert_eq!(read_info(&deb[..400]), Err(Error::Truncated));
        let no_name = build(&[("control", b"Version: 1\n")], &[]);
        assert_eq!(read_info(&no_name), Err(Error::NoControl));
        let unknown = ar::build(&[("debian-binary", b"2.0\n"), ("control.tar.bz2", b"BZh9")]);
        assert_eq!(read_info(&unknown), Err(Error::Compression));
        let bad = ar::build(&[("debian-binary", b"2.0\n"), ("control.tar.xz", &[0u8; 64])]);
        assert_eq!(read_info(&bad), Err(Error::Corrupt));
    }

    /// A `control.tar` of `control` ("Package: tiny\nVersion: 1\n") and an
    /// `md5sums` of 2 KiB, compressed by gzip(1) and by xz(1) with
    /// `--block-size=600` (18 blocks).
    const GZ: &[u8] = include_bytes!("../testdata/control.tar.gz");
    const XZ: &[u8] = include_bytes!("../testdata/control.tar.xz");

    /// A zstd frame (RFC 8878) holding `data` in raw blocks: the magic, a
    /// frame header with the content size in two bytes, the blocks.
    fn zstd_raw(data: &[u8]) -> Vec<u8> {
        assert!((256..65536 + 256).contains(&data.len()));
        let mut out = alloc::vec![0x28, 0xb5, 0x2f, 0xfd, 0x60];
        out.extend_from_slice(&((data.len() - 256) as u16).to_le_bytes());
        let mut chunks = data.chunks(4096).peekable();
        while let Some(c) = chunks.next() {
            let header = ((c.len() as u32) << 3) | u32::from(chunks.peek().is_none());
            out.extend_from_slice(&header.to_le_bytes()[..3]);
            out.extend_from_slice(c);
        }
        out
    }

    #[test]
    fn every_compression_dpkg_writes_is_read() {
        let zst = zstd_raw(&tar::build(&[("control", b"Package: tiny\nVersion: 1\n")]));
        for (name, data) in [("control.tar.gz", GZ), ("control.tar.xz", XZ), ("control.tar.zst", zst.as_slice())] {
            let deb = ar::build(&[("debian-binary", b"2.0\n"), (name, data), ("data.tar", b"")]);
            let info = read_info(&deb).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!((info.name.as_str(), info.version.as_str()), ("tiny", "1"), "{name}");
        }
    }

    #[test]
    fn sizes_read_as_people_write_them() {
        assert_eq!(human_kib(812), "812 KB");
        assert_eq!(human_kib(1297), "1.2 MB");
        assert_eq!(human_kib(1024 * 1024 * 2 + 150_000), "2.1 GB");
    }

    #[test]
    fn debian_packages_route_to_debian_stable_base() {
        let ctrl = "Package: galculator\nVersion: 2.1.4-2+deb13u1\nArchitecture: amd64\n\
Maintainer: Debian QA Group <packages@qa.debian.org>\n\
Depends: libc6 (>= 2.34), libgtk-3-0t64 (>= 3.21.5)\n";
        let info = Info::parse(ctrl).unwrap();
        assert_eq!(info.base(), DebBase::DebianStable);
        assert_eq!(info.base_root(), DEBIAN_BASE_ROOT);
        assert_eq!(DEBIAN_BASE_ROOT, "/var/lib/poly/bases/debian");
        assert!(!info.routing.reason.is_empty());

        // Plain Debian package without +deb suffix and older glibc stays Debian.
        let ctrl2 = "Package: hello\nVersion: 2.10-3\nArchitecture: amd64\n\
Maintainer: Example <ex@example.org>\n\
Depends: libc6 (>= 2.34)\n";
        assert_eq!(Info::parse(ctrl2).unwrap().base(), DebBase::DebianStable);

        // Debian package explicitly targeting trixie glibc 2.41 with Debian maintainer.
        let ctrl3 = "Package: deb-app\nVersion: 1.0-1\nArchitecture: amd64\n\
Maintainer: Debian Rust Maintainers <pkg-rust-maintainers@alioth-lists.debian.net>\n\
Depends: libc6 (>= 2.41)\n";
        assert_eq!(Info::parse(ctrl3).unwrap().base(), DebBase::DebianStable);
    }

    #[test]
    fn ubuntu_packages_route_to_ubuntu_lts_base() {
        // 1. Version containing ubuntu.
        let v = Info::parse("Package: foo\nVersion: 1.2-3ubuntu1\nArchitecture: amd64\n").unwrap();
        assert_eq!(v.base(), DebBase::UbuntuLts);
        assert_eq!(v.base_root(), "/var/lib/poly/bases/ubuntu-lts");
        assert!(v.routing.reason.contains("ubuntu"), "{}", v.routing.reason);

        // 2. Maintainer referencing Ubuntu.
        let m = Info::parse(
            "Package: bar\nVersion: 1.0-1\nMaintainer: Ubuntu Developers <ubuntu-devel-discuss@lists.ubuntu.com>\n",
        )
        .unwrap();
        assert_eq!(m.base(), DebBase::UbuntuLts);
        assert!(m.routing.reason.contains("Ubuntu"), "{}", m.routing.reason);

        // 3. Versioned dependency pinned to Ubuntu.
        let dep_ver = Info::parse("Package: baz\nVersion: 1.0\nPre-Depends: libc6 (>= 2.39-0ubuntu8.3)\n").unwrap();
        assert_eq!(dep_ver.base(), DebBase::UbuntuLts);
        assert!(dep_ver.routing.reason.contains("ubuntu"), "{}", dep_ver.routing.reason);

        // 4. Ubuntu-specific package dependency.
        let u_pkg = Info::parse("Package: qux\nVersion: 1.0\nDepends: libc6, ubuntu-minimal\n").unwrap();
        assert_eq!(u_pkg.base(), DebBase::UbuntuLts);
        assert!(u_pkg.routing.reason.contains("ubuntu-minimal"), "{}", u_pkg.routing.reason);

        // 5. Third-party package with glibc >= 2.38 and no Debian metadata.
        let glibc = Info::parse(
            "Package: thirdparty\nVersion: 2.0\nMaintainer: Acme Corp <hi@acme.example>\nDepends: libc6 (>= 2.39)\n",
        )
        .unwrap();
        assert_eq!(glibc.base(), DebBase::UbuntuLts);
        assert!(glibc.routing.reason.contains("2.39"), "{}", glibc.routing.reason);

        // 6. Third-party package with lib*t64 and no Debian metadata.
        let t64 = Info::parse(
            "Package: t64app\nVersion: 1.0\nMaintainer: Acme Corp <hi@acme.example>\nDepends: libgtk-3-0t64\n",
        )
        .unwrap();
        assert_eq!(t64.base(), DebBase::UbuntuLts);
        assert!(t64.routing.reason.contains("libgtk-3-0t64"), "{}", t64.routing.reason);
    }

    #[test]
    fn glibc_version_parser_handles_epochs_and_revisions() {
        assert_eq!(parse_glibc_version("2.39-0ubuntu8.3"), Some((2, 39)));
        assert_eq!(parse_glibc_version("2.34+deb12u1"), Some((2, 34)));
        assert_eq!(parse_glibc_version("1:2.40"), Some((2, 40)));
        assert_eq!(parse_glibc_version("2.38"), Some((2, 38)));
        assert_eq!(parse_glibc_version("invalid"), None);
    }
}
