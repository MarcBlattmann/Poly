//! RFC 1952 gzip decompression using `poly-png`'s raw DEFLATE inflater and
//! ISO 3309 CRC-32.
//!
//! Written strictly from RFC 1952 ("GZIP file format specification version 4.3").
//! Supports multi-member concatenated gzip streams and enforces `max_out`.

use alloc::vec::Vec;

use crate::Error;

/// First two magic bytes of every gzip member (RFC 1952 §2.3.1).
pub const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

const CM_DEFLATE: u8 = 8;
const FHCRC: u8 = 1 << 1;
const FEXTRA: u8 = 1 << 2;
const FNAME: u8 = 1 << 3;
const FCOMMENT: u8 = 1 << 4;
const RESERVED_FLAGS: u8 = 0b1110_0000;

/// Returns `true` if `data` starts with the RFC 1952 gzip magic.
pub fn is_gzip(data: &[u8]) -> bool {
    data.len() >= 2 && data[0] == GZIP_MAGIC[0] && data[1] == GZIP_MAGIC[1]
}

/// Decompress one or more concatenated RFC 1952 gzip members, capping total
/// output at `max_out` bytes.
pub fn decompress(data: &[u8], max_out: usize) -> Result<Vec<u8>, Error> {
    if data.is_empty() {
        return Err(Error::Truncated("empty gzip stream"));
    }
    let mut out = Vec::new();
    let mut pos = 0usize;

    while pos < data.len() {
        let header_start = pos;
        let hdr = data
            .get(pos..pos.checked_add(10).ok_or(Error::Truncated("gzip header overflow"))?)
            .ok_or(Error::Truncated("truncated gzip header"))?;
        if hdr[0] != GZIP_MAGIC[0] || hdr[1] != GZIP_MAGIC[1] {
            return Err(Error::InvalidFormat("bad gzip magic"));
        }
        if hdr[2] != CM_DEFLATE {
            return Err(Error::UnsupportedFormat("unsupported gzip compression method"));
        }
        let flg = hdr[3];
        if flg & RESERVED_FLAGS != 0 {
            return Err(Error::InvalidFormat("reserved gzip header flags set"));
        }
        pos += 10;

        if flg & FEXTRA != 0 {
            let xlen_bytes = data
                .get(pos..pos.checked_add(2).ok_or(Error::Truncated("gzip FEXTRA overflow"))?)
                .ok_or(Error::Truncated("truncated gzip FEXTRA length"))?;
            let xlen = u16::from_le_bytes([xlen_bytes[0], xlen_bytes[1]]) as usize;
            pos = pos.checked_add(2).and_then(|p| p.checked_add(xlen)).ok_or(Error::Truncated("gzip FEXTRA bounds"))?;
            if pos > data.len() {
                return Err(Error::Truncated("truncated gzip FEXTRA data"));
            }
        }

        if flg & FNAME != 0 {
            let nul = data
                .get(pos..)
                .ok_or(Error::Truncated("truncated gzip FNAME"))?
                .iter()
                .position(|&b| b == 0)
                .ok_or(Error::Truncated("unterminated gzip FNAME"))?;
            pos += nul + 1;
        }

        if flg & FCOMMENT != 0 {
            let nul = data
                .get(pos..)
                .ok_or(Error::Truncated("truncated gzip FCOMMENT"))?
                .iter()
                .position(|&b| b == 0)
                .ok_or(Error::Truncated("unterminated gzip FCOMMENT"))?;
            pos += nul + 1;
        }

        if flg & FHCRC != 0 {
            let crc_bytes = data
                .get(pos..pos.checked_add(2).ok_or(Error::Truncated("gzip FHCRC overflow"))?)
                .ok_or(Error::Truncated("truncated gzip FHCRC"))?;
            let expected = u16::from_le_bytes([crc_bytes[0], crc_bytes[1]]);
            let actual = (poly_png::crc32(&[&data[header_start..pos]]) & 0xffff) as u16;
            if actual != expected {
                return Err(Error::ChecksumMismatch("gzip header CRC-16 mismatch"));
            }
            pos += 2;
        }

        let remaining_budget =
            max_out.checked_sub(out.len()).ok_or(Error::LimitExceeded("gzip output limit exceeded"))?;
        let deflated = data.get(pos..).ok_or(Error::Truncated("missing gzip deflate stream"))?;
        let (member_out, used) = poly_png::inflate::inflate(deflated, remaining_budget).map_err(|e| match e {
            poly_png::InflateError::TooLarge => Error::LimitExceeded("gzip output limit exceeded"),
            poly_png::InflateError::Truncated => Error::Truncated("truncated gzip deflate stream"),
            _ => Error::CorruptData("corrupt gzip deflate stream"),
        })?;
        pos = pos.checked_add(used).ok_or(Error::Truncated("gzip trailer overflow"))?;

        let trailer = data
            .get(pos..pos.checked_add(8).ok_or(Error::Truncated("gzip trailer overflow"))?)
            .ok_or(Error::Truncated("truncated gzip trailer"))?;
        let expected_crc = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
        let expected_isize = u32::from_le_bytes([trailer[4], trailer[5], trailer[6], trailer[7]]);
        let actual_crc = poly_png::crc32(&[&member_out]);
        if actual_crc != expected_crc {
            return Err(Error::ChecksumMismatch("gzip CRC-32 mismatch"));
        }
        let actual_isize = (member_out.len() as u64 & 0xffff_ffff) as u32;
        if actual_isize != expected_isize {
            return Err(Error::ChecksumMismatch("gzip ISIZE mismatch"));
        }
        pos += 8;
        out.extend_from_slice(&member_out);
    }

    Ok(out)
}

/// Build valid stored-block RFC 1951 / 1950 / 1952 streams for unit tests.
#[cfg(test)]
pub(crate) mod test_codec {
    use alloc::vec::Vec;

    /// Encode raw bytes as uncompressed (BTYPE=00) RFC 1951 DEFLATE blocks.
    pub fn deflate_stored(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        if data.is_empty() {
            out.push(0x01); // BFINAL=1, BTYPE=00
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(!0u16).to_le_bytes());
            return out;
        }
        let chunk_count = data.len().div_ceil(0xffff);
        for (idx, chunk) in data.chunks(0xffff).enumerate() {
            let bfinal = u8::from(idx + 1 == chunk_count);
            let len = chunk.len() as u16;
            out.push(bfinal);
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(chunk);
        }
        out
    }

    /// Encode raw bytes as a valid RFC 1950 zlib stream (stored DEFLATE).
    pub fn zlib_compress_stored(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() + 16);
        out.extend_from_slice(&[0x78, 0x01]);
        out.extend_from_slice(&deflate_stored(data));
        out.extend_from_slice(&poly_png::inflate::adler32(data).to_be_bytes());
        out
    }

    /// Encode raw bytes as a valid RFC 1952 gzip stream (stored DEFLATE).
    pub fn gzip_compress_stored(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() + 24);
        out.extend_from_slice(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0x03]);
        out.extend_from_slice(&deflate_stored(data));
        out.extend_from_slice(&poly_png::crc32(&[data]).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out
    }
}
