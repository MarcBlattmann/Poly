//! XAR (eXtensible ARchive) reader for macOS flat `.pkg` containers.
//!
//! Written strictly from the public XAR 1.x format specification:
//! - 28-byte (minimum) big-endian header starting with `xar!` (`0x78617221`)
//! - zlib-compressed XML Table of Contents (`toc`) immediately after header
//! - data heap starting at `header_size + toc_length_compressed`, with member
//!   `<data><offset>` values relative to the heap start
//!
//! Supports `application/octet-stream` (uncompressed) and `application/x-gzip`
//! (RFC 1952 gzip) member encodings, nested `<file>` directory hierarchies,
//! mode/uid/gid/symlink metadata, and SHA-1 / MD5 / SHA-256 / SHA-512 checksum
//! verification via `poly-crypto`. Never panics on corrupt or truncated input.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use poly_crypto::HashAlg;

use crate::xml::{self, Element};
use crate::{Error, Limits, gzip};

/// XAR archive magic bytes (`0x78617221`, `"xar!"`).
pub const XAR_MAGIC: [u8; 4] = *b"xar!";
/// Minimum XAR header size in bytes.
pub const XAR_MIN_HEADER_SIZE: usize = 28;

/// Checksum algorithm identifiers defined by the XAR header specification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChecksumAlgorithm {
    None,
    Sha1,
    Md5,
    Sha256,
    Sha512,
    Unknown(u32),
}

impl ChecksumAlgorithm {
    pub fn from_header_id(id: u32) -> Self {
        match id {
            0 => Self::None,
            1 => Self::Sha1,
            2 => Self::Md5,
            3 => Self::Sha256,
            4 => Self::Sha512,
            other => Self::Unknown(other),
        }
    }

    pub fn from_style(style: &str) -> Option<Self> {
        if style.eq_ignore_ascii_case("none") {
            Some(Self::None)
        } else if style.eq_ignore_ascii_case("sha1") || style.eq_ignore_ascii_case("sha-1") {
            Some(Self::Sha1)
        } else if style.eq_ignore_ascii_case("md5") {
            Some(Self::Md5)
        } else if style.eq_ignore_ascii_case("sha256") || style.eq_ignore_ascii_case("sha-256") {
            Some(Self::Sha256)
        } else if style.eq_ignore_ascii_case("sha512") || style.eq_ignore_ascii_case("sha-512") {
            Some(Self::Sha512)
        } else {
            None
        }
    }

    fn to_hash_alg(self) -> Option<HashAlg> {
        match self {
            Self::Sha1 => Some(HashAlg::Sha1),
            Self::Md5 => Some(HashAlg::Md5),
            Self::Sha256 => Some(HashAlg::Sha256),
            Self::Sha512 => Some(HashAlg::Sha512),
            Self::None | Self::Unknown(_) => None,
        }
    }
}

/// Parsed XAR fixed header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XarHeader {
    pub header_size: u16,
    pub version: u16,
    pub toc_length_compressed: u64,
    pub toc_length_uncompressed: u64,
    pub cksum_alg: ChecksumAlgorithm,
}

/// Kind of entry in the XAR Table of Contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XarEntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

/// Data encoding inside the XAR heap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XarEncoding {
    /// `application/octet-stream` (stored verbatim).
    Identity,
    /// `application/x-gzip` (RFC 1952 gzip).
    Gzip,
    /// `application/x-bzip2` (recognized but unsupported).
    Bzip2,
    /// Any other MIME encoding string.
    Other(String),
}

/// Checksum descriptor attached to a XAR member data fork or TOC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XarChecksum {
    pub algorithm: ChecksumAlgorithm,
    pub digest_hex: String,
}

/// Data fork descriptor for a regular XAR file entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XarDataRef {
    /// Byte offset relative to the start of the XAR heap.
    pub offset: u64,
    /// Stored (possibly compressed) byte length in the heap.
    pub length: u64,
    /// Uncompressed logical byte length.
    pub size: u64,
    pub encoding: XarEncoding,
    pub archived_checksum: Option<XarChecksum>,
    pub extracted_checksum: Option<XarChecksum>,
}

/// One parsed entry from the XAR Table of Contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XarEntry {
    /// Logical slash-separated path inside the archive (e.g. `MyApp.pkg/Payload`).
    pub path: String,
    /// Base filename.
    pub name: String,
    pub kind: XarEntryKind,
    /// POSIX file mode bits (parsed from octal).
    pub mode: u32,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub symlink_target: Option<String>,
    pub data: Option<XarDataRef>,
}

/// Parsed, borrow-backed XAR archive ready for inspection and safe extraction.
#[derive(Clone, Debug)]
pub struct XarArchive<'a> {
    raw: &'a [u8],
    header: XarHeader,
    heap_offset: usize,
    toc_xml: Vec<u8>,
    entries: Vec<XarEntry>,
}

impl<'a> XarArchive<'a> {
    /// Parse a XAR archive from raw bytes using default [`Limits`].
    pub fn parse(raw: &'a [u8]) -> Result<Self, Error> {
        Self::parse_with_limits(raw, &Limits::default())
    }

    /// Parse a XAR archive with explicit size/depth limits.
    pub fn parse_with_limits(raw: &'a [u8], limits: &Limits) -> Result<Self, Error> {
        let header = parse_header(raw)?;
        let header_size = header.header_size as usize;
        if header_size < XAR_MIN_HEADER_SIZE {
            return Err(Error::InvalidFormat("XAR header_size smaller than 28 bytes"));
        }
        let toc_len = usize::try_from(header.toc_length_compressed)
            .map_err(|_| Error::LimitExceeded("XAR compressed TOC length overflow"))?;
        let heap_offset = header_size.checked_add(toc_len).ok_or(Error::Truncated("XAR TOC offset overflow"))?;
        let toc_compressed =
            raw.get(header_size..heap_offset).ok_or(Error::Truncated("XAR compressed TOC truncated"))?;

        let toc_limit = if header.toc_length_uncompressed > 0 {
            let declared = usize::try_from(header.toc_length_uncompressed)
                .map_err(|_| Error::LimitExceeded("XAR uncompressed TOC length overflow"))?;
            if declared > limits.max_toc_bytes {
                return Err(Error::LimitExceeded("XAR TOC exceeds limit"));
            }
            declared
        } else {
            limits.max_toc_bytes
        };

        let toc_xml = poly_compress::zlib(toc_compressed, toc_limit).map_err(|e| match e {
            poly_compress::Error::TooLarge => Error::LimitExceeded("XAR TOC exceeds limit"),
            poly_compress::Error::Corrupt => Error::CorruptData("corrupt XAR zlib TOC"),
            poly_compress::Error::Unsupported => Error::UnsupportedFormat("unsupported XAR TOC compression"),
        })?;

        if header.toc_length_uncompressed > 0 && toc_xml.len() as u64 != header.toc_length_uncompressed {
            return Err(Error::CorruptData("XAR TOC uncompressed size mismatch"));
        }

        let doc = xml::parse(&toc_xml)?;
        if doc.name != "xar" {
            return Err(Error::InvalidFormat("XAR TOC root element is not <xar>"));
        }
        let toc_elem = doc.child("toc").ok_or(Error::InvalidFormat("XAR TOC missing <toc> element"))?;

        // Verify TOC checksum when declared in <toc><checksum>.
        if let Some(ck) = toc_elem.child("checksum") {
            let style = ck.attr("style").unwrap_or("");
            let alg = ChecksumAlgorithm::from_style(style).unwrap_or(header.cksum_alg);
            if let (Some(hash_alg), Some(off_s), Some(size_s)) =
                (alg.to_hash_alg(), ck.child_text("offset"), ck.child_text("size"))
            {
                let off = off_s.parse::<u64>().map_err(|_| Error::InvalidFormat("invalid XAR checksum offset"))?;
                let size = size_s.parse::<u64>().map_err(|_| Error::InvalidFormat("invalid XAR checksum size"))?;
                let abs_off = heap_offset
                    .checked_add(usize::try_from(off).map_err(|_| Error::Truncated("XAR checksum offset overflow"))?)
                    .ok_or(Error::Truncated("XAR checksum offset overflow"))?;
                let size_usize = usize::try_from(size).map_err(|_| Error::Truncated("XAR checksum size overflow"))?;
                let stored = raw
                    .get(
                        abs_off
                            ..abs_off.checked_add(size_usize).ok_or(Error::Truncated("XAR checksum end overflow"))?,
                    )
                    .ok_or(Error::Truncated("XAR checksum truncated"))?;
                let computed = poly_crypto::digest(hash_alg, toc_compressed);
                if stored.len() == computed.len() && stored != computed.as_slice() {
                    return Err(Error::ChecksumMismatch("XAR TOC checksum mismatch"));
                }
            }
        }

        let mut entries = Vec::new();
        for child in toc_elem.children_named("file") {
            collect_file_entry(child, "", &mut entries, 0, limits.max_entries)?;
        }

        Ok(Self { raw, header, heap_offset, toc_xml, entries })
    }

    pub fn header(&self) -> &XarHeader {
        &self.header
    }

    /// Raw decompressed XML Table of Contents bytes.
    pub fn toc_xml(&self) -> &[u8] {
        &self.toc_xml
    }

    /// Byte offset where the XAR data heap begins.
    pub fn heap_offset(&self) -> usize {
        self.heap_offset
    }

    /// All parsed entries in depth-first TOC order.
    pub fn entries(&self) -> &[XarEntry] {
        &self.entries
    }

    /// Find an entry by exact logical path (e.g. `"PackageInfo"` or `"App.pkg/Payload"`).
    pub fn find(&self, path: &str) -> Option<&XarEntry> {
        let needle = path.trim_start_matches('/');
        self.entries.iter().find(|e| e.path == needle)
    }

    /// Extract and decode a regular file entry's bytes, verifying checksums when present.
    pub fn extract(&self, entry: &XarEntry, max_out: usize) -> Result<Vec<u8>, Error> {
        if entry.kind != XarEntryKind::File {
            return Err(Error::InvalidFormat("cannot extract non-file XAR entry"));
        }
        let data_ref = entry.data.as_ref().ok_or(Error::InvalidFormat("XAR file entry missing <data>"))?;
        self.extract_data_ref(data_ref, max_out)
    }

    /// Convenience helper to locate and extract a file entry by path.
    pub fn extract_path(&self, path: &str, max_out: usize) -> Result<Vec<u8>, Error> {
        let entry = self.find(path).ok_or(Error::NotFound("XAR entry not found"))?;
        self.extract(entry, max_out)
    }

    /// Slice the raw (possibly compressed) bytes from the XAR heap with full bounds checks.
    pub fn raw_slice(&self, data_ref: &XarDataRef) -> Result<&'a [u8], Error> {
        let rel_off =
            usize::try_from(data_ref.offset).map_err(|_| Error::LimitExceeded("XAR member offset overflow"))?;
        let len = usize::try_from(data_ref.length).map_err(|_| Error::LimitExceeded("XAR member length overflow"))?;
        let start = self.heap_offset.checked_add(rel_off).ok_or(Error::Truncated("XAR member start overflow"))?;
        let end = start.checked_add(len).ok_or(Error::Truncated("XAR member end overflow"))?;
        self.raw.get(start..end).ok_or(Error::Truncated("XAR member data truncated"))
    }

    fn extract_data_ref(&self, data_ref: &XarDataRef, max_out: usize) -> Result<Vec<u8>, Error> {
        if data_ref.size > max_out as u64 {
            return Err(Error::LimitExceeded("XAR member uncompressed size exceeds limit"));
        }
        let archived = self.raw_slice(data_ref)?;
        verify_checksum(archived, data_ref.archived_checksum.as_ref(), "XAR archived checksum mismatch")?;

        let decoded = match &data_ref.encoding {
            XarEncoding::Identity => {
                if archived.len() > max_out {
                    return Err(Error::LimitExceeded("XAR member exceeds limit"));
                }
                archived.to_vec()
            }
            XarEncoding::Gzip => gzip::decompress(archived, max_out)?,
            XarEncoding::Bzip2 => return Err(Error::UnsupportedFormat("XAR bzip2 encoding is not supported")),
            XarEncoding::Other(_) => {
                // Fallback: if bytes look like gzip, reject unknown explicit encodings cleanly.
                return Err(Error::UnsupportedFormat("unsupported XAR member encoding"));
            }
        };

        verify_checksum(&decoded, data_ref.extracted_checksum.as_ref(), "XAR extracted checksum mismatch")?;
        if data_ref.size > 0 && decoded.len() as u64 != data_ref.size {
            return Err(Error::CorruptData("XAR member extracted size mismatch"));
        }
        Ok(decoded)
    }
}

/// Parse just the 28-byte fixed XAR header.
pub fn parse_header(raw: &[u8]) -> Result<XarHeader, Error> {
    let hdr = raw.get(..XAR_MIN_HEADER_SIZE).ok_or(Error::Truncated("XAR header truncated"))?;
    if hdr[0..4] != XAR_MAGIC {
        return Err(Error::InvalidFormat("bad XAR magic"));
    }
    let header_size = u16::from_be_bytes([hdr[4], hdr[5]]);
    let version = u16::from_be_bytes([hdr[6], hdr[7]]);
    let toc_length_compressed =
        u64::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11], hdr[12], hdr[13], hdr[14], hdr[15]]);
    let toc_length_uncompressed =
        u64::from_be_bytes([hdr[16], hdr[17], hdr[18], hdr[19], hdr[20], hdr[21], hdr[22], hdr[23]]);
    let cksum_alg = ChecksumAlgorithm::from_header_id(u32::from_be_bytes([hdr[24], hdr[25], hdr[26], hdr[27]]));

    if header_size < XAR_MIN_HEADER_SIZE as u16 {
        return Err(Error::InvalidFormat("invalid XAR header_size"));
    }
    if version > 1 {
        return Err(Error::UnsupportedFormat("unsupported XAR version"));
    }

    Ok(XarHeader { header_size, version, toc_length_compressed, toc_length_uncompressed, cksum_alg })
}

fn collect_file_entry(
    elem: &Element,
    parent_path: &str,
    out: &mut Vec<XarEntry>,
    depth: usize,
    max_entries: usize,
) -> Result<(), Error> {
    if depth > xml::MAX_XML_DEPTH {
        return Err(Error::LimitExceeded("XAR directory nesting limit exceeded"));
    }
    if out.len() >= max_entries {
        return Err(Error::LimitExceeded("XAR entry count limit exceeded"));
    }
    let name = elem.child_text("name").unwrap_or("").trim();
    if name.is_empty() {
        return Err(Error::InvalidFormat("XAR <file> entry missing <name>"));
    }
    let path = if parent_path.is_empty() { String::from(name) } else { format!("{parent_path}/{name}") };

    let kind = match elem.child_text("type").unwrap_or("file") {
        "file" => XarEntryKind::File,
        "directory" => XarEntryKind::Directory,
        "symlink" => XarEntryKind::Symlink,
        _ => XarEntryKind::Other,
    };

    let mode = elem.child_text("mode").and_then(|s| u32::from_str_radix(s.trim(), 8).ok()).unwrap_or(match kind {
        XarEntryKind::Directory => 0o040755,
        XarEntryKind::Symlink => 0o120777,
        _ => 0o100644,
    });
    let uid = elem.child_text("uid").and_then(|s| s.parse::<u32>().ok());
    let gid = elem.child_text("gid").and_then(|s| s.parse::<u32>().ok());
    let symlink_target = elem.child_text("link").filter(|s| !s.is_empty()).map(String::from);

    let data = if let Some(data_elem) = elem.child("data") { Some(parse_data_ref(data_elem)?) } else { None };

    out.push(XarEntry { path: path.clone(), name: String::from(name), kind, mode, uid, gid, symlink_target, data });

    for child in elem.children_named("file") {
        collect_file_entry(child, &path, out, depth + 1, max_entries)?;
    }
    Ok(())
}

fn parse_data_ref(data_elem: &Element) -> Result<XarDataRef, Error> {
    let offset = data_elem
        .child_text("offset")
        .unwrap_or("0")
        .parse::<u64>()
        .map_err(|_| Error::InvalidFormat("invalid XAR <offset>"))?;
    let length = data_elem
        .child_text("length")
        .unwrap_or("0")
        .parse::<u64>()
        .map_err(|_| Error::InvalidFormat("invalid XAR <length>"))?;
    let size = data_elem
        .child_text("size")
        .unwrap_or("0")
        .parse::<u64>()
        .map_err(|_| Error::InvalidFormat("invalid XAR <size>"))?;
    let encoding = match data_elem.child("encoding").and_then(|e| e.attr("style")) {
        None | Some("application/octet-stream") | Some("") => XarEncoding::Identity,
        Some("application/x-gzip") => XarEncoding::Gzip,
        Some("application/x-bzip2") => XarEncoding::Bzip2,
        Some(other) => XarEncoding::Other(String::from(other)),
    };
    let archived_checksum = parse_checksum_elem(data_elem.child("archived-checksum"));
    let extracted_checksum = parse_checksum_elem(data_elem.child("extracted-checksum"));
    Ok(XarDataRef { offset, length, size, encoding, archived_checksum, extracted_checksum })
}

fn parse_checksum_elem(elem: Option<&Element>) -> Option<XarChecksum> {
    let e = elem?;
    let style = e.attr("style")?;
    let alg = ChecksumAlgorithm::from_style(style)?;
    let hex = e.trimmed_text();
    if hex.is_empty() || matches!(alg, ChecksumAlgorithm::None) {
        return None;
    }
    Some(XarChecksum { algorithm: alg, digest_hex: String::from(hex) })
}

fn verify_checksum(data: &[u8], expected: Option<&XarChecksum>, err_msg: &'static str) -> Result<(), Error> {
    let Some(ck) = expected else {
        return Ok(());
    };
    let Some(hash_alg) = ck.algorithm.to_hash_alg() else {
        return Ok(());
    };
    let Some(expected_bytes) = decode_hex(&ck.digest_hex) else {
        return Err(Error::InvalidFormat("invalid hex digest in XAR checksum"));
    };
    let actual = poly_crypto::digest(hash_alg, data);
    if actual != expected_bytes {
        return Err(Error::ChecksumMismatch(err_msg));
    }
    Ok(())
}

fn decode_hex(s: &str) -> Option<Vec<u8>> {
    let bytes = s.trim().as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
