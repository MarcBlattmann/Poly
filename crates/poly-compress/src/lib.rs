//! Decompressors for compressed blocks (squashfs, ADR 0168): zlib, LZ4
//! blocks, LZO1X, xz (LZMA2) and zstd. Each takes one compressed block and
//! the most it may expand to (`max_out`), and returns the decoded bytes;
//! a stream that would expand further, or is malformed, is an [`Error`].
//!
//! Written from the formats' public descriptions (RFC 1950/1951, the LZ4
//! block format description, the LZO1X stream layout, the xz file format
//! and LZMA's published algorithm, RFC 8878). Safe Rust, no allocation
//! beyond the output and the decoders' own tables.
#![no_std]
extern crate alloc;

pub mod crc32;
pub mod inflate;
pub mod lz4;
pub mod lzma;
pub mod lzo;
pub mod xz;
pub mod zstd;

use alloc::vec::Vec;

/// Why a block was not decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The input ended early, a code is invalid or a match reaches before
    /// the start of the data.
    Corrupt,
    /// The output would exceed the limit.
    TooLarge,
    /// A valid stream using a feature this decoder does not have.
    Unsupported,
}

/// Fast LZ77 match copy from `out.len() - dist` to the end of `out`.
///
/// Handles both non-overlapping (`dist >= len`) and overlapping (`dist < len`) matches
/// in a single `reserve` + `set_len` with 8-byte word copies and `write_bytes` RLE.
#[inline]
pub(crate) fn copy_match(out: &mut Vec<u8>, dist: usize, len: usize) {
    debug_assert!(dist >= 1 && dist <= out.len());
    if len == 0 {
        return;
    }
    let cur = out.len();
    out.reserve(len);
    // SAFETY: `out.reserve(len)` guarantees at least `cur + len` bytes of capacity,
    // and `1 <= dist <= cur` guarantees `cur - dist` is in bounds of initialized bytes.
    unsafe {
        let base = out.as_mut_ptr();
        let src = base.add(cur - dist);
        let dst = base.add(cur);
        if dist >= len {
            core::ptr::copy_nonoverlapping(src, dst, len);
        } else if dist == 1 {
            core::ptr::write_bytes(dst, *src, len);
        } else if dist >= 8 {
            // Each 8-byte read lies strictly before the 8-byte write because `dist >= 8`.
            let mut copied = 0usize;
            while copied + 8 <= len {
                let w = (src.add(copied) as *const u64).read_unaligned();
                (dst.add(copied) as *mut u64).write_unaligned(w);
                copied += 8;
            }
            while copied < len {
                *dst.add(copied) = *src.add(copied);
                copied += 1;
            }
        } else {
            // Small overlapping distance (`2 <= dist < 8`): copy until at least `step` bytes
            // (a multiple of `dist` >= 8) have been written, then copy 8 bytes at a time
            // from `dst + copied - step` (non-overlapping with `dst + copied`).
            let step = dist * 8usize.div_ceil(dist);
            let mut copied = 0usize;
            while copied < step && copied < len {
                *dst.add(copied) = *src.add(copied);
                copied += 1;
            }
            if copied + 8 <= len {
                let pat_src = dst.add(copied - step);
                let mut off = 0usize;
                while copied + 8 <= len {
                    let w = (pat_src.add(off) as *const u64).read_unaligned();
                    (dst.add(copied) as *mut u64).write_unaligned(w);
                    copied += 8;
                    off += 8;
                }
            }
            while copied < len {
                *dst.add(copied) = *src.add(copied);
                copied += 1;
            }
        }
        out.set_len(cur + len);
    }
}

/// A zlib stream (RFC 1950).
pub fn zlib(src: &[u8], max_out: usize) -> Result<Vec<u8>, Error> {
    inflate::zlib_decompress(src, max_out)
}

/// A gzip stream (RFC 1952).
pub fn gzip(src: &[u8], max_out: usize) -> Result<Vec<u8>, Error> {
    inflate::gzip_decompress(src, max_out)
}

/// A raw DEFLATE stream (RFC 1951), returning `(output, bytes_consumed)`.
pub fn inflate_raw(src: &[u8], max_out: usize) -> Result<(Vec<u8>, usize), Error> {
    inflate::inflate_raw(src, max_out)
}

/// IEEE 802.3 CRC-32 (RFC 1952) computed with slicing-by-8.
#[inline]
pub fn crc32(data: &[u8]) -> u32 {
    crc32::crc32(data)
}

/// Adler-32 checksum (RFC 1950).
#[inline]
pub fn adler32(data: &[u8]) -> u32 {
    crc32::adler32(data)
}

#[cfg(test)]
mod tests;
