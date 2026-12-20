//! Bounded HTTP `Content-Encoding` decompression (RFC 1950 zlib, RFC 1951
//! DEFLATE, RFC 1952 gzip), clean-room with zero dependencies and no unsafe
//! code.

#![forbid(unsafe_code)]

use alloc::vec::Vec;

/// Supported HTTP `Content-Encoding` codings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentEncoding {
    Identity,
    Gzip,
    Deflate,
    Unsupported,
}

/// Parse a `Content-Encoding` header value.
pub fn detect_encoding(value: Option<&str>) -> ContentEncoding {
    let Some(v) = value else { return ContentEncoding::Identity };
    let v = v.trim();
    if v.is_empty() || v.eq_ignore_ascii_case("identity") {
        ContentEncoding::Identity
    } else if v.eq_ignore_ascii_case("gzip") || v.eq_ignore_ascii_case("x-gzip") {
        ContentEncoding::Gzip
    } else if v.eq_ignore_ascii_case("deflate") {
        ContentEncoding::Deflate
    } else {
        ContentEncoding::Unsupported
    }
}

/// Why decompression failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompressError {
    /// Input ended before the stream finished.
    Truncated,
    /// Container header or flags are invalid.
    BadHeader,
    /// Deflate stream is malformed.
    Corrupt,
    /// Adler-32, CRC-32, or ISIZE trailer mismatch.
    BadChecksum,
    /// Decoded output would exceed `max_out`.
    TooLarge,
    /// Encoding is not supported.
    Unsupported,
}

/// Decompress `src` according to `enc`, bounding output to `max_out` bytes.
pub fn decompress(enc: ContentEncoding, src: &[u8], max_out: usize) -> Result<Vec<u8>, CompressError> {
    match enc {
        ContentEncoding::Identity => {
            if src.len() > max_out {
                return Err(CompressError::TooLarge);
            }
            Ok(src.to_vec())
        }
        ContentEncoding::Gzip => gzip_decompress(src, max_out),
        ContentEncoding::Deflate => match zlib_decompress(src, max_out) {
            Ok(v) => Ok(v),
            Err(CompressError::TooLarge) => Err(CompressError::TooLarge),
            // Real servers sometimes send raw DEFLATE instead of RFC 1950 zlib.
            Err(_) => inflate(src, max_out).map(|(v, _)| v),
        },
        ContentEncoding::Unsupported => Err(CompressError::Unsupported),
    }
}

/// IEEE 802.3 CRC-32 (RFC 1952 section 8.1.1.6).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
        }
    }
    !crc
}

/// Adler-32 (RFC 1950 section 8.2).
pub fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += u32::from(x);
            b += a;
        }
        a %= MOD;
        b %= MOD;
    }
    (b << 16) | a
}

/// Decompress a gzip member (RFC 1952).
pub fn gzip_decompress(src: &[u8], max_out: usize) -> Result<Vec<u8>, CompressError> {
    if src.len() < 18 {
        return Err(CompressError::Truncated);
    }
    if src[0] != 0x1F || src[1] != 0x8B || src[2] != 0x08 {
        return Err(CompressError::BadHeader);
    }
    let flags = src[3];
    // Reserved flag bits must be zero (RFC 1952 section 2.3.1).
    if flags & 0xE0 != 0 {
        return Err(CompressError::BadHeader);
    }
    let mut pos = 10usize;
    // FEXTRA
    if flags & 0x04 != 0 {
        if pos + 2 > src.len() {
            return Err(CompressError::Truncated);
        }
        let xlen = usize::from(u16::from_le_bytes([src[pos], src[pos + 1]]));
        pos = pos.checked_add(2 + xlen).ok_or(CompressError::BadHeader)?;
        if pos > src.len() {
            return Err(CompressError::Truncated);
        }
    }
    // FNAME
    if flags & 0x08 != 0 {
        let end = src[pos..].iter().position(|&b| b == 0).ok_or(CompressError::Truncated)?;
        pos += end + 1;
    }
    // FCOMMENT
    if flags & 0x10 != 0 {
        let end = src[pos..].iter().position(|&b| b == 0).ok_or(CompressError::Truncated)?;
        pos += end + 1;
    }
    // FHCRC
    if flags & 0x02 != 0 {
        if pos + 2 > src.len() {
            return Err(CompressError::Truncated);
        }
        let want = u16::from_le_bytes([src[pos], src[pos + 1]]);
        let got = (crc32(&src[..pos]) & 0xFFFF) as u16;
        if want != got {
            return Err(CompressError::BadChecksum);
        }
        pos += 2;
    }
    let (out, used) = inflate(&src[pos..], max_out)?;
    let tail_at = pos + used;
    let tail = src.get(tail_at..tail_at + 8).ok_or(CompressError::Truncated)?;
    let want_crc = u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]);
    let want_size = u32::from_le_bytes([tail[4], tail[5], tail[6], tail[7]]);
    if crc32(&out) != want_crc || (out.len() as u32) != want_size {
        return Err(CompressError::BadChecksum);
    }
    Ok(out)
}

/// Decompress a zlib stream (RFC 1950).
pub fn zlib_decompress(src: &[u8], max_out: usize) -> Result<Vec<u8>, CompressError> {
    let &[cmf, flg, ..] = src else { return Err(CompressError::Truncated) };
    if cmf & 0x0F != 8 || cmf >> 4 > 7 || !(u16::from(cmf) * 256 + u16::from(flg)).is_multiple_of(31) || flg & 0x20 != 0
    {
        return Err(CompressError::BadHeader);
    }
    let (out, used) = inflate(&src[2..], max_out)?;
    let tail = src.get(2 + used..2 + used + 4).ok_or(CompressError::Truncated)?;
    if u32::from_be_bytes([tail[0], tail[1], tail[2], tail[3]]) != adler32(&out) {
        return Err(CompressError::BadChecksum);
    }
    Ok(out)
}

// ----- RFC 1951 DEFLATE decoder -----

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    count: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Bits<'a> {
        Bits { data, pos: 0, buf: 0, count: 0 }
    }

    fn take(&mut self, n: u32) -> Result<u32, CompressError> {
        while self.count < n {
            let b = *self.data.get(self.pos).ok_or(CompressError::Truncated)?;
            self.pos += 1;
            self.buf |= u32::from(b) << self.count;
            self.count += 8;
        }
        let v = self.buf & ((1u32 << n) - 1);
        self.buf >>= n;
        self.count -= n;
        Ok(v)
    }

    fn align(&mut self) {
        self.buf = 0;
        self.count = 0;
    }

    fn rest(&self) -> &'a [u8] {
        &self.data[self.pos..]
    }
}

const MAX_BITS: usize = 15;

struct Huffman {
    count: [u16; MAX_BITS + 1],
    symbols: Vec<u16>,
}

impl Huffman {
    fn build(lengths: &[u8]) -> Result<Huffman, CompressError> {
        let mut count = [0u16; MAX_BITS + 1];
        for &l in lengths {
            if usize::from(l) > MAX_BITS {
                return Err(CompressError::Corrupt);
            }
            count[usize::from(l)] += 1;
        }
        let mut left = 1i32;
        for &c in &count[1..] {
            left = (left << 1) - i32::from(c);
            if left < 0 {
                return Err(CompressError::Corrupt);
            }
        }
        let mut offsets = [0u16; MAX_BITS + 1];
        let mut sum = 0u16;
        for l in 1..=MAX_BITS {
            offsets[l] = sum;
            sum += count[l];
        }
        let mut symbols = alloc::vec![0u16; sum as usize];
        for (sym, &l) in lengths.iter().enumerate() {
            if l != 0 {
                let idx = usize::from(offsets[usize::from(l)]);
                offsets[usize::from(l)] += 1;
                symbols[idx] = sym as u16;
            }
        }
        Ok(Huffman { count, symbols })
    }

    fn decode(&self, bits: &mut Bits<'_>) -> Result<u16, CompressError> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0usize;
        for len in 1..=MAX_BITS {
            code |= bits.take(1)? as i32;
            let count = i32::from(self.count[len]);
            if code - count < first {
                return Ok(self.symbols[index + (code - first) as usize]);
            }
            index += count as usize;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(CompressError::Corrupt)
    }
}

fn fixed_codes() -> (Huffman, Huffman) {
    let mut lit = [0u8; 288];
    lit[..144].fill(8);
    lit[144..256].fill(9);
    lit[256..280].fill(7);
    lit[280..288].fill(8);
    let dist = [5u8; 32];
    // Fixed RFC 1951 tables are always valid.
    (Huffman::build(&lit).unwrap(), Huffman::build(&dist).unwrap())
}

fn dynamic_codes(bits: &mut Bits<'_>) -> Result<(Huffman, Huffman), CompressError> {
    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    let nlit = bits.take(5)? as usize + 257;
    let ndist = bits.take(5)? as usize + 1;
    let ncode = bits.take(4)? as usize + 4;
    if nlit > 286 || ndist > 30 {
        return Err(CompressError::Corrupt);
    }
    let mut cl_lens = [0u8; 19];
    for &i in &ORDER[..ncode] {
        cl_lens[i] = bits.take(3)? as u8;
    }
    let cl_huff = Huffman::build(&cl_lens)?;
    let total = nlit + ndist;
    let mut lens = alloc::vec![0u8; total];
    let mut i = 0;
    while i < total {
        let sym = cl_huff.decode(bits)?;
        match sym {
            0..=15 => {
                lens[i] = sym as u8;
                i += 1;
            }
            16 => {
                if i == 0 {
                    return Err(CompressError::Corrupt);
                }
                let prev = lens[i - 1];
                let rep = bits.take(2)? as usize + 3;
                if i + rep > total {
                    return Err(CompressError::Corrupt);
                }
                lens[i..i + rep].fill(prev);
                i += rep;
            }
            17 => {
                let rep = bits.take(3)? as usize + 3;
                if i + rep > total {
                    return Err(CompressError::Corrupt);
                }
                i += rep;
            }
            18 => {
                let rep = bits.take(7)? as usize + 11;
                if i + rep > total {
                    return Err(CompressError::Corrupt);
                }
                i += rep;
            }
            _ => return Err(CompressError::Corrupt),
        }
    }
    if lens[256] == 0 {
        return Err(CompressError::Corrupt);
    }
    let lit = Huffman::build(&lens[..nlit])?;
    let dist = Huffman::build(&lens[nlit..])?;
    Ok((lit, dist))
}

const LEN_BASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

fn inflate_block(
    bits: &mut Bits<'_>,
    lit: &Huffman,
    dist: &Huffman,
    out: &mut Vec<u8>,
    max_out: usize,
) -> Result<(), CompressError> {
    loop {
        let sym = lit.decode(bits)?;
        if sym < 256 {
            if out.len() >= max_out {
                return Err(CompressError::TooLarge);
            }
            out.push(sym as u8);
        } else if sym == 256 {
            return Ok(());
        } else {
            let lidx = usize::from(sym) - 257;
            if lidx >= LEN_BASE.len() {
                return Err(CompressError::Corrupt);
            }
            let length = usize::from(LEN_BASE[lidx]) + bits.take(u32::from(LEN_EXTRA[lidx]))? as usize;
            let dsym = usize::from(dist.decode(bits)?);
            if dsym >= DIST_BASE.len() {
                return Err(CompressError::Corrupt);
            }
            let distance = usize::from(DIST_BASE[dsym]) + bits.take(u32::from(DIST_EXTRA[dsym]))? as usize;
            if distance == 0 || distance > out.len() {
                return Err(CompressError::Corrupt);
            }
            if out.len().saturating_add(length) > max_out {
                return Err(CompressError::TooLarge);
            }
            for _ in 0..length {
                let b = out[out.len() - distance];
                out.push(b);
            }
        }
    }
}

/// Decompress raw DEFLATE (RFC 1951), returning `(output, bytes_consumed)`.
pub fn inflate(src: &[u8], max_out: usize) -> Result<(Vec<u8>, usize), CompressError> {
    let mut bits = Bits::new(src);
    let mut out = Vec::new();
    let mut fixed = None;
    loop {
        let last = bits.take(1)? != 0;
        match bits.take(2)? {
            0 => {
                bits.align();
                let rest = bits.rest();
                let header = rest.get(..4).ok_or(CompressError::Truncated)?;
                let len = usize::from(u16::from_le_bytes([header[0], header[1]]));
                let nlen = u16::from_le_bytes([header[2], header[3]]);
                if nlen != !(len as u16) {
                    return Err(CompressError::Corrupt);
                }
                let body = rest.get(4..4 + len).ok_or(CompressError::Truncated)?;
                if out.len().saturating_add(len) > max_out {
                    return Err(CompressError::TooLarge);
                }
                out.extend_from_slice(body);
                bits.pos += 4 + len;
            }
            1 => {
                let (lit, dist) = fixed.get_or_insert_with(fixed_codes);
                inflate_block(&mut bits, lit, dist, &mut out, max_out)?;
            }
            2 => {
                let (lit, dist) = dynamic_codes(&mut bits)?;
                inflate_block(&mut bits, &lit, &dist, &mut out, max_out)?;
            }
            _ => return Err(CompressError::Corrupt),
        }
        if last {
            break;
        }
    }
    Ok((out, bits.pos))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
    }

    fn make_gzip_stored(
        payload: &[u8],
        extra: Option<&[u8]>,
        name: Option<&[u8]>,
        comment: Option<&[u8]>,
        hcrc: bool,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        let mut flags = 0u8;
        if extra.is_some() {
            flags |= 0x04;
        }
        if name.is_some() {
            flags |= 0x08;
        }
        if comment.is_some() {
            flags |= 0x10;
        }
        if hcrc {
            flags |= 0x02;
        }
        out.extend_from_slice(&[0x1F, 0x8B, 0x08, flags, 0, 0, 0, 0, 0, 0xFF]);
        if let Some(ex) = extra {
            out.extend_from_slice(&(ex.len() as u16).to_le_bytes());
            out.extend_from_slice(ex);
        }
        if let Some(n) = name {
            out.extend_from_slice(n);
            out.push(0);
        }
        if let Some(c) = comment {
            out.extend_from_slice(c);
            out.push(0);
        }
        if hcrc {
            let h = (crc32(&out) & 0xFFFF) as u16;
            out.extend_from_slice(&h.to_le_bytes());
        }
        // Single stored DEFLATE block (BFINAL=1, BTYPE=00).
        out.push(1);
        let len = payload.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(payload);
        out.extend_from_slice(&crc32(payload).to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out
    }

    #[test]
    fn detect_encodings() {
        assert_eq!(detect_encoding(None), ContentEncoding::Identity);
        assert_eq!(detect_encoding(Some("identity")), ContentEncoding::Identity);
        assert_eq!(detect_encoding(Some("GZIP")), ContentEncoding::Gzip);
        assert_eq!(detect_encoding(Some(" x-gzip ")), ContentEncoding::Gzip);
        assert_eq!(detect_encoding(Some("Deflate")), ContentEncoding::Deflate);
        assert_eq!(detect_encoding(Some("br")), ContentEncoding::Unsupported);
    }

    #[test]
    fn crc32_and_adler32_vectors() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(adler32(b""), 1);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn gzip_round_trip_and_errors() {
        let payload = b"Hello, Poly HTTP gzip world!";
        let gz = make_gzip_stored(payload, Some(b"ex"), Some(b"test.txt"), Some(b"hi"), true);
        assert_eq!(decompress(ContentEncoding::Gzip, &gz, 1024).unwrap(), payload);
        assert_eq!(decompress(ContentEncoding::Gzip, &gz, 5), Err(CompressError::TooLarge));
        let mut bad_crc = gz.clone();
        let n = bad_crc.len();
        bad_crc[n - 8] ^= 1;
        assert_eq!(decompress(ContentEncoding::Gzip, &bad_crc, 1024), Err(CompressError::BadChecksum));
        let mut bad_size = gz.clone();
        bad_size[n - 1] ^= 1;
        assert_eq!(decompress(ContentEncoding::Gzip, &bad_size, 1024), Err(CompressError::BadChecksum));
        let mut bad_hdr = gz.clone();
        bad_hdr[3] |= 0x20;
        assert_eq!(decompress(ContentEncoding::Gzip, &bad_hdr, 1024), Err(CompressError::BadHeader));
        assert_eq!(decompress(ContentEncoding::Gzip, &gz[..10], 1024), Err(CompressError::Truncated));
        // Header CRC check failure.
        let mut bad_hcrc = gz.clone();
        let hcrc_pos = 10 + 2 + 2 + 9 + 3;
        bad_hcrc[hcrc_pos] ^= 1;
        assert_eq!(decompress(ContentEncoding::Gzip, &bad_hcrc, 1024), Err(CompressError::BadChecksum));
    }

    #[test]
    fn zlib_and_raw_deflate() {
        // RFC 1950 zlib stream for 1000 * 'a' (overlapping distance-1 match).
        let rle = unhex("78014b1c05a360140c7b0000f9d87af8");
        assert_eq!(decompress(ContentEncoding::Deflate, &rle, 1000).unwrap(), alloc::vec![b'a'; 1000]);
        assert_eq!(decompress(ContentEncoding::Deflate, &rle, 999), Err(CompressError::TooLarge));
        // Raw DEFLATE fallback (strip 2-byte zlib header and 4-byte Adler-32 trailer).
        let raw = &rle[2..rle.len() - 4];
        assert_eq!(decompress(ContentEncoding::Deflate, raw, 1000).unwrap(), alloc::vec![b'a'; 1000]);
        // Direct zlib checksum mismatch fails.
        let mut bad = rle.clone();
        let l = bad.len();
        bad[l - 1] ^= 1;
        assert_eq!(zlib_decompress(&bad, 1000), Err(CompressError::BadChecksum));
    }

    #[test]
    fn stored_and_corrupt_deflate() {
        let raw = [0, 2, 0, 0xFD, 0xFF, b'a', b'b', 1, 1, 0, 0xFE, 0xFF, b'c'];
        let (out, used) = inflate(&raw, 10).unwrap();
        assert_eq!((out.as_slice(), used), (&b"abc"[..], raw.len()));
        assert_eq!(inflate(&[1, 2, 0, 0xFD, 0xFE, b'a', b'b'], 10), Err(CompressError::Corrupt));
        assert_eq!(inflate(&[0b0000_0111], 10), Err(CompressError::Corrupt));
        assert_eq!(decompress(ContentEncoding::Unsupported, b"x", 10), Err(CompressError::Unsupported));
        assert_eq!(decompress(ContentEncoding::Identity, b"hi", 10).unwrap(), b"hi");
    }
}
