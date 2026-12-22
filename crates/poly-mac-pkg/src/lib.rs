//! Clean-room pure-Rust macOS `.pkg` and `.dmg` app inspector, extractor,
//! installer, and uninstaller for Poly's universal one-click installer.
//!
//! All parsers are written strictly from public format specifications:
//! - [`xar`]: XAR 1.x archive container (`xar!` magic, zlib XML TOC, heap bounds,
//!   gzip/identity extraction, SHA-1/MD5/SHA-256/SHA-512 checksum verification)
//! - [`pkg`]: Flat `.pkg` (`PackageInfo` & `Distribution` XML, gzip/PBZX/xz +
//!   `odc`/`newc`/`crc` cpio `Payload`, `Info.plist` metadata, [`InstallPlan`])
//! - [`dmg`]: UDIF `.dmg` container (`koly` 512-byte trailer, XML plist `blkx` /
//!   `mish` chunk runs with raw/zero/zlib decoding, minimal read-only HFS+/HFSX
//!   catalog reader for discovering `.app` bundles)
//! - [`install`]: Trait-based [`TargetFs`] install/uninstall engine with
//!   executable-mode preservation, symlinks, launcher generation, receipts, and
//!   in-memory [`MemoryFs`]
//!
//! `#![no_std]` with `alloc`, `#![forbid(unsafe_code)]`, zero third-party
//! dependencies outside Poly's workspace crates, and zero panics on corrupt input.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod dmg;
pub mod gzip;
pub mod install;
pub mod pkg;
pub mod xar;
pub mod xml;

use core::fmt;

pub use dmg::{
    BLKX_BZIP2, BLKX_COMMENT, BLKX_END, BLKX_IGNORE, BLKX_RAW, BLKX_ZERO, BLKX_ZLIB, BlkxPartition, BlkxRun,
    DmgArchive, DmgPartitionReader, KOLY_MAGIC, KOLY_SIZE, KolyTrailer, MISH_MAGIC, SECTOR_SIZE, is_hfs_plus,
    parse_koly_trailer, parse_mish, read_hfs_plus_entries,
};
pub use install::{
    DEFAULT_APPLICATIONS_DIR, DEFAULT_LAUNCHERS_DIR, DEFAULT_RECEIPTS_DIR, FsError, InstallConfig, InstallResult,
    MemoryEntry, MemoryFs, Receipt, TargetFs, UninstallReport, install_dmg, install_pkg, install_plan, uninstall,
    uninstall_by_id,
};
pub use pkg::{
    ARM64_ONLY_MESSAGE, ComponentRef, Distribution, InstallPlan, LauncherEntry, MacAppMetadata, MacArch,
    ODC_HEADER_LEN, ODC_MAGIC, PBZX_MAGIC, PackageInfo, PayloadEntry, PayloadKind, PkgPackage, decode_payload,
    decode_pbzx, inspect_macho_arch, is_cpio, parse_cpio, parse_distribution, parse_info_plist, parse_package_info,
};
pub use xar::{
    ChecksumAlgorithm, XAR_MAGIC, XAR_MIN_HEADER_SIZE, XarArchive, XarChecksum, XarDataRef, XarEncoding, XarEntry,
    XarEntryKind, XarHeader, parse_header as parse_xar_header,
};

/// Errors produced when inspecting, extracting, installing, or uninstalling a
/// macOS `.pkg` or `.dmg` package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Input ended unexpectedly or an offset/length ran out of bounds.
    Truncated(&'static str),
    /// Magic signature, header, XML, plist, or metadata is malformed.
    InvalidFormat(&'static str),
    /// Decompressed or structured stream data is corrupt.
    CorruptData(&'static str),
    /// A valid format feature is intentionally unsupported (e.g. bzip2 chunks).
    UnsupportedFormat(&'static str),
    /// A declared checksum (CRC-32, SHA-1, SHA-256, SHA-512, MD5) did not match.
    ChecksumMismatch(&'static str),
    /// A safety bound in [`Limits`] would be exceeded.
    LimitExceeded(&'static str),
    /// A required archive entry, partition, app bundle, or receipt was missing.
    NotFound(&'static str),
    /// An entry path attempted traversal (`..`) or contained illegal bytes.
    PathTraversal(&'static str),
    /// The target file system returned an error.
    Fs(FsError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated(m) => write!(f, "truncated: {m}"),
            Self::InvalidFormat(m) => write!(f, "invalid format: {m}"),
            Self::CorruptData(m) => write!(f, "corrupt data: {m}"),
            Self::UnsupportedFormat(m) => write!(f, "unsupported format: {m}"),
            Self::ChecksumMismatch(m) => write!(f, "checksum mismatch: {m}"),
            Self::LimitExceeded(m) => write!(f, "limit exceeded: {m}"),
            Self::NotFound(m) => write!(f, "not found: {m}"),
            Self::PathTraversal(m) => write!(f, "path traversal: {m}"),
            Self::Fs(e) => write!(f, "target filesystem error: {e:?}"),
        }
    }
}

/// Resource limits guarding untrusted package parsing and decompression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Maximum decompressed XAR TOC XML bytes.
    pub max_toc_bytes: usize,
    /// Maximum XML/plist metadata bytes (`PackageInfo`, `Distribution`, DMG plist).
    pub max_xml_bytes: usize,
    /// Maximum decompressed payload / virtual DMG partition bytes.
    pub max_payload_bytes: usize,
    /// Maximum archive entries / partitions / catalog records.
    pub max_entries: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_toc_bytes: 16 * 1024 * 1024,
            max_xml_bytes: 16 * 1024 * 1024,
            max_payload_bytes: 256 * 1024 * 1024,
            max_entries: 65_536,
        }
    }
}

#[cfg(test)]
mod tests;
