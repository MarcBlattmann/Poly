//! Fast clean-room DEFLATE (RFC 1951), zlib (RFC 1950), and gzip (RFC 1952)
//! decompressor with a 64-bit LSB bit-buffer, 9-bit primary + secondary Huffman
//! lookup tables, compile-time static fixed tables, and fast bulk match copying.

use crate::{Error, copy_match, crc32};
use alloc::vec;
use alloc::vec::Vec;

const MAX_BITS: usize = 15;
const PRIMARY_BITS: u32 = 9;
const PRIMARY_SIZE: usize = 1 << PRIMARY_BITS;
const PRIMARY_MASK: u64 = (PRIMARY_SIZE as u64) - 1;

/// Length codes 257..=285 (RFC 1951 section 3.2.5).
const LENGTH_BASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LENGTH_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];

/// Distance codes 0..=29 (RFC 1951 section 3.2.5).
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

/// Code-length alphabet order (RFC 1951 section 3.2.7).
const CLEN_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// Reverse the lowest `len` bits of `code` (MSB-first Huffman code → LSB-first table index).
#[inline(always)]
const fn reverse_bits(code: u32, len: u32) -> usize {
    (code.reverse_bits() >> (32 - len)) as usize
}

/// Compile-time fixed literal/length primary table (all codes are 7..=9 bits, so zero secondary entries).
const FIXED_LIT_PRIMARY: [u32; PRIMARY_SIZE] = {
    let mut primary = [0u32; PRIMARY_SIZE];
    // Canonical codes for fixed Huffman (RFC 1951 section 3.2.6):
    // 256..=279: 7 bits, codes 0x00..=0x17
    let mut sym = 256u32;
    while sym <= 279 {
        let code = sym - 256;
        let rev = reverse_bits(code, 7);
        let entry = sym | (7 << 16);
        let mut idx = rev;
        while idx < PRIMARY_SIZE {
            primary[idx] = entry;
            idx += 1 << 7;
        }
        sym += 1;
    }
    // 0..=143: 8 bits, codes 0x30..=0xBF
    let mut sym = 0u32;
    while sym <= 143 {
        let code = 0x30 + sym;
        let rev = reverse_bits(code, 8);
        let entry = sym | (8 << 16);
        let mut idx = rev;
        while idx < PRIMARY_SIZE {
            primary[idx] = entry;
            idx += 1 << 8;
        }
        sym += 1;
    }
    // 280..=287: 8 bits, codes 0xC0..=0xC7
    let mut sym = 280u32;
    while sym <= 287 {
        let code = 0xC0 + (sym - 280);
        let rev = reverse_bits(code, 8);
        let entry = sym | (8 << 16);
        let mut idx = rev;
        while idx < PRIMARY_SIZE {
            primary[idx] = entry;
            idx += 1 << 8;
        }
        sym += 1;
    }
    // 144..=255: 9 bits, codes 0x190..=0x1FF
    let mut sym = 144u32;
    while sym <= 255 {
        let code = 0x190 + (sym - 144);
        let rev = reverse_bits(code, 9);
        primary[rev] = sym | (9 << 16);
        sym += 1;
    }
    primary
};

/// Compile-time fixed distance primary table (all 32 codes are 5 bits).
const FIXED_DIST_PRIMARY: [u32; PRIMARY_SIZE] = {
    let mut primary = [0u32; PRIMARY_SIZE];
    let mut sym = 0u32;
    while sym < 32 {
        let rev = reverse_bits(sym, 5);
        let entry = sym | (5 << 16);
        let mut idx = rev;
        while idx < PRIMARY_SIZE {
            primary[idx] = entry;
            idx += 1 << 5;
        }
        sym += 1;
    }
    primary
};

/// 64-bit LSB-first bit reader with branchless 8-byte refill.
struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u64,
    bits: u32,
}

impl<'a> BitReader<'a> {
    #[inline]
    fn new(data: &'a [u8]) -> Self {
        let mut br = Self { data, pos: 0, buf: 0, bits: 0 };
        br.refill();
        br
    }

    /// Ensure at least 56 bits are buffered whenever at least 8 bytes remain in `data`.
    #[inline(always)]
    fn refill(&mut self) {
        if self.pos + 8 <= self.data.len() {
            // SAFETY: `self.pos + 8 <= self.data.len()`.
            let word = unsafe { (self.data.as_ptr().add(self.pos) as *const u64).read_unaligned() }.to_le();
            self.buf |= word << self.bits;
            self.pos += ((63 - self.bits) >> 3) as usize;
            self.bits |= 56;
        } else {
            self.refill_slow();
        }
    }

    #[cold]
    fn refill_slow(&mut self) {
        while self.bits <= 56 && self.pos < self.data.len() {
            self.buf |= u64::from(self.data[self.pos]) << self.bits;
            self.pos += 1;
            self.bits += 8;
        }
    }

    #[inline(always)]
    fn take(&mut self, n: u32) -> Result<u32, Error> {
        if n == 0 {
            return Ok(0);
        }
        if self.bits < n {
            self.refill();
            if self.bits < n {
                return Err(Error::Corrupt);
            }
        }
        let v = (self.buf & ((1u64 << n) - 1)) as u32;
        self.buf >>= n;
        self.bits -= n;
        Ok(v)
    }

    /// Drop any remaining bits in the current byte and rewind pre-buffered whole bytes.
    #[inline]
    fn align_to_byte(&mut self) {
        let drop = self.bits & 7;
        self.buf >>= drop;
        self.bits -= drop;
        let buffered_bytes = (self.bits >> 3) as usize;
        self.pos -= buffered_bytes;
        self.buf = 0;
        self.bits = 0;
    }

    /// Exact number of input bytes consumed by the stream (including the final partial byte).
    #[inline]
    fn bytes_consumed(&self) -> usize {
        self.pos - (self.bits >> 3) as usize
    }
}

/// Two-level Huffman lookup table:
/// - Direct entry (bit 31 == 0): `symbol (bits 0..15) | (bit_len << 16)` (0 means invalid).
/// - Subtable pointer (bit 31 == 1): `(1 << 31) | (sub_bits << 24) | sub_offset`.
///
/// The primary table lives on the heap (`Vec<u32>`) so inflating inside the
/// kernel never puts multiple 2 KiB tables on a 16 KiB kernel thread stack.
struct HuffmanTable {
    primary: Vec<u32>,
    secondary: Vec<u32>,
}

impl HuffmanTable {
    fn from_lengths(lengths: &[u8]) -> Result<Self, Error> {
        let mut count = [0u16; MAX_BITS + 1];
        let mut max_len = 0usize;
        for &l in lengths {
            let l = usize::from(l);
            if l > MAX_BITS {
                return Err(Error::Corrupt);
            }
            if l > 0 {
                count[l] += 1;
                if l > max_len {
                    max_len = l;
                }
            }
        }
        if max_len == 0 {
            return Ok(Self { primary: vec![0u32; PRIMARY_SIZE], secondary: Vec::new() });
        }
        // Reject over-subscribed code length sets (RFC 1951 section 3.2.2).
        let mut left: i32 = 1;
        for &c in &count[1..=max_len] {
            left = (left << 1) - i32::from(c);
            if left < 0 {
                return Err(Error::Corrupt);
            }
        }
        let mut next_code = [0u32; MAX_BITS + 1];
        let mut code = 0u32;
        for bits in 1..=max_len {
            code = (code + u32::from(count[bits - 1])) << 1;
            next_code[bits] = code;
        }

        // First pass: fill primary entries (len <= PRIMARY_BITS) and record max length per overflow root prefix.
        let mut primary = vec![0u32; PRIMARY_SIZE];
        let mut sub_max = vec![0u8; PRIMARY_SIZE];
        let mut codes = vec![0u32; lengths.len()];
        let mut has_secondary = false;
        for (sym, &l) in lengths.iter().enumerate() {
            if l == 0 {
                continue;
            }
            let len = usize::from(l);
            let c = next_code[len];
            next_code[len] += 1;
            codes[sym] = c;
            if len <= PRIMARY_BITS as usize {
                let rev = reverse_bits(c, l as u32);
                let step = 1usize << len;
                let entry = (sym as u32) | ((l as u32) << 16);
                let mut idx = rev;
                while idx < PRIMARY_SIZE {
                    primary[idx] = entry;
                    idx += step;
                }
            } else {
                has_secondary = true;
                let rev_prefix = reverse_bits(c >> (len - PRIMARY_BITS as usize), PRIMARY_BITS);
                if l > sub_max[rev_prefix] {
                    sub_max[rev_prefix] = l;
                }
            }
        }

        let mut secondary = Vec::new();
        if has_secondary {
            // Allocate subtables for each overflowing primary prefix.
            let mut total_sub = 0usize;
            for &m in &sub_max {
                if m > PRIMARY_BITS as u8 {
                    total_sub += 1usize << (m - PRIMARY_BITS as u8);
                }
            }
            secondary = vec![0u32; total_sub];
            let mut sub_off = 0usize;
            for (p, &m) in sub_max.iter().enumerate() {
                if m > PRIMARY_BITS as u8 {
                    let sub_bits = u32::from(m - PRIMARY_BITS as u8);
                    primary[p] = (1u32 << 31) | (sub_bits << 24) | (sub_off as u32);
                    sub_off += 1usize << sub_bits;
                }
            }
            // Populate secondary subtables.
            for (sym, &l) in lengths.iter().enumerate() {
                if l <= PRIMARY_BITS as u8 {
                    continue;
                }
                let len = u32::from(l);
                let c = codes[sym];
                let rev = reverse_bits(c, len);
                let p = rev & (PRIMARY_SIZE - 1);
                let ptr = primary[p];
                let sub_bits = (ptr >> 24) & 0x3F;
                let base = (ptr & 0x00FF_FFFF) as usize;
                let sub_size = 1usize << sub_bits;
                let suffix = rev >> PRIMARY_BITS;
                let step = 1usize << (len - PRIMARY_BITS);
                let entry = (sym as u32) | (len << 16);
                let mut idx = suffix;
                while idx < sub_size {
                    secondary[base + idx] = entry;
                    idx += step;
                }
            }
        }
        Ok(Self { primary, secondary })
    }

    #[inline(always)]
    fn decode(&self, br: &mut BitReader<'_>) -> Result<u16, Error> {
        decode_tables(&self.primary, &self.secondary, br)
    }
}

#[inline(always)]
fn decode_tables(primary: &[u32], secondary: &[u32], br: &mut BitReader<'_>) -> Result<u16, Error> {
    let entry = primary[(br.buf & PRIMARY_MASK) as usize];
    if (entry as i32) >= 0 {
        let nbits = entry >> 16;
        if nbits == 0 || br.bits < nbits {
            return Err(Error::Corrupt);
        }
        br.buf >>= nbits;
        br.bits -= nbits;
        return Ok((entry & 0xFFFF) as u16);
    }
    if br.bits < PRIMARY_BITS {
        return Err(Error::Corrupt);
    }
    let sub_bits = (entry >> 24) & 0x3F;
    let sub_off = (entry & 0x00FF_FFFF) as usize;
    let idx = ((br.buf >> PRIMARY_BITS) & ((1u64 << sub_bits) - 1)) as usize;
    let sub = secondary[sub_off + idx];
    let total_bits = sub >> 16;
    if total_bits == 0 || br.bits < total_bits {
        return Err(Error::Corrupt);
    }
    br.buf >>= total_bits;
    br.bits -= total_bits;
    Ok((sub & 0xFFFF) as u16)
}

fn read_dynamic_tables(br: &mut BitReader<'_>) -> Result<(HuffmanTable, HuffmanTable), Error> {
    let hlit = br.take(5)? as usize + 257;
    let hdist = br.take(5)? as usize + 1;
    let hclen = br.take(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        return Err(Error::Corrupt);
    }
    let mut clen = [0u8; 19];
    for &slot in CLEN_ORDER.iter().take(hclen) {
        clen[slot] = br.take(3)? as u8;
    }
    let clen_table = HuffmanTable::from_lengths(&clen)?;
    let mut lengths = [0u8; 286 + 30];
    let total = hlit + hdist;
    let mut i = 0;
    while i < total {
        br.refill();
        let sym = clen_table.decode(br)?;
        let (value, repeat) = match sym {
            0..=15 => (sym as u8, 1),
            16 => {
                let prev = if i == 0 { return Err(Error::Corrupt) } else { lengths[i - 1] };
                (prev, 3 + br.take(2)? as usize)
            }
            17 => (0, 3 + br.take(3)? as usize),
            _ => (0, 11 + br.take(7)? as usize),
        };
        if i + repeat > total {
            return Err(Error::Corrupt);
        }
        lengths[i..i + repeat].fill(value);
        i += repeat;
    }
    if lengths[256] == 0 {
        return Err(Error::Corrupt);
    }
    Ok((HuffmanTable::from_lengths(&lengths[..hlit])?, HuffmanTable::from_lengths(&lengths[hlit..total])?))
}

fn inflate_block(
    br: &mut BitReader<'_>,
    lit_primary: &[u32],
    lit_secondary: &[u32],
    dist_primary: &[u32],
    dist_secondary: &[u32],
    out: &mut Vec<u8>,
    max_out: usize,
) -> Result<(), Error> {
    loop {
        br.refill();
        let mut sym = decode_tables(lit_primary, lit_secondary, br)?;
        // Tight literal fast loop: decode multiple literals per 64-bit refill.
        if sym < 256 {
            loop {
                if out.len() >= max_out {
                    return Err(Error::TooLarge);
                }
                out.push(sym as u8);
                if br.bits < 15 {
                    break;
                }
                let entry = lit_primary[(br.buf & PRIMARY_MASK) as usize];
                if (entry as i32) >= 0 {
                    let nbits = entry >> 16;
                    let s = (entry & 0xFFFF) as u16;
                    if nbits != 0 && s < 256 {
                        br.buf >>= nbits;
                        br.bits -= nbits;
                        sym = s;
                        continue;
                    }
                }
                sym = decode_tables(lit_primary, lit_secondary, br)?;
                if sym >= 256 {
                    // Handle EOB or match directly below.
                    break;
                }
            }
            if sym < 256 {
                continue;
            }
        }
        if sym == 256 {
            return Ok(());
        }
        if sym > 285 {
            return Err(Error::Corrupt);
        }
        let li = usize::from(sym - 257);
        let len_extra = u32::from(LENGTH_EXTRA[li]);
        if br.bits < len_extra {
            br.refill();
            if br.bits < len_extra {
                return Err(Error::Corrupt);
            }
        }
        let len = usize::from(LENGTH_BASE[li]) + ((br.buf & ((1u64 << len_extra) - 1)) as usize);
        br.buf >>= len_extra;
        br.bits -= len_extra;

        if br.bits < 28 {
            br.refill();
        }
        let d = decode_tables(dist_primary, dist_secondary, br)?;
        if d >= 30 {
            return Err(Error::Corrupt);
        }
        let di = usize::from(d);
        let dist_extra = u32::from(DIST_EXTRA[di]);
        if br.bits < dist_extra {
            br.refill();
            if br.bits < dist_extra {
                return Err(Error::Corrupt);
            }
        }
        let distance = usize::from(DIST_BASE[di]) + ((br.buf & ((1u64 << dist_extra) - 1)) as usize);
        br.buf >>= dist_extra;
        br.bits -= dist_extra;

        if distance > out.len() {
            return Err(Error::Corrupt);
        }
        if out.len() + len > max_out {
            return Err(Error::TooLarge);
        }
        copy_match(out, distance, len);
    }
}

/// Decode a raw DEFLATE stream (RFC 1951), returning `(output, bytes_consumed)`.
pub fn inflate_raw(data: &[u8], max_out: usize) -> Result<(Vec<u8>, usize), Error> {
    let mut br = BitReader::new(data);
    let mut out = Vec::with_capacity(data.len().saturating_mul(3).min(max_out).min(1 << 20));
    loop {
        let last = br.take(1)? == 1;
        match br.take(2)? {
            0 => {
                br.align_to_byte();
                let header = data.get(br.pos..br.pos + 4).ok_or(Error::Corrupt)?;
                let len = usize::from(u16::from_le_bytes([header[0], header[1]]));
                let nlen = u16::from_le_bytes([header[2], header[3]]);
                if nlen != !(len as u16) {
                    return Err(Error::Corrupt);
                }
                let body = data.get(br.pos + 4..br.pos + 4 + len).ok_or(Error::Corrupt)?;
                if out.len() + len > max_out {
                    return Err(Error::TooLarge);
                }
                out.extend_from_slice(body);
                br.pos += 4 + len;
                br.refill();
            }
            1 => {
                inflate_block(&mut br, &FIXED_LIT_PRIMARY, &[], &FIXED_DIST_PRIMARY, &[], &mut out, max_out)?;
            }
            2 => {
                let (lit, dist) = read_dynamic_tables(&mut br)?;
                inflate_block(
                    &mut br,
                    &lit.primary,
                    &lit.secondary,
                    &dist.primary,
                    &dist.secondary,
                    &mut out,
                    max_out,
                )?;
            }
            _ => return Err(Error::Corrupt),
        }
        if last {
            break;
        }
    }
    Ok((out, br.bytes_consumed()))
}

/// Decode a zlib stream (RFC 1950): 2-byte header, DEFLATE payload, big-endian Adler-32 trailer.
pub fn zlib_decompress(data: &[u8], max_out: usize) -> Result<Vec<u8>, Error> {
    let &[cmf, flg, ..] = data else { return Err(Error::Corrupt) };
    if cmf & 0x0f != 8 || cmf >> 4 > 7 || (u16::from(cmf) * 256 + u16::from(flg)) % 31 != 0 || flg & 0x20 != 0 {
        return Err(Error::Corrupt);
    }
    let (out, used) = inflate_raw(&data[2..], max_out)?;
    let tail = data.get(2 + used..2 + used + 4).ok_or(Error::Corrupt)?;
    if u32::from_be_bytes([tail[0], tail[1], tail[2], tail[3]]) != crc32::adler32(&out) {
        return Err(Error::Corrupt);
    }
    Ok(out)
}

/// Decode a gzip stream (RFC 1952): header, DEFLATE payload, CRC-32 and ISIZE trailer.
pub fn gzip_decompress(data: &[u8], max_out: usize) -> Result<Vec<u8>, Error> {
    if data.len() < 18 || data[0] != 0x1F || data[1] != 0x8B || data[2] != 8 {
        return Err(Error::Corrupt);
    }
    let flg = data[3];
    if flg & 0xE0 != 0 {
        return Err(Error::Corrupt);
    }
    let mut pos = 10usize;
    if flg & 0x04 != 0 {
        // FEXTRA
        let xlen_bytes = data.get(pos..pos + 2).ok_or(Error::Corrupt)?;
        let xlen = usize::from(u16::from_le_bytes([xlen_bytes[0], xlen_bytes[1]]));
        pos = pos.checked_add(2 + xlen).ok_or(Error::Corrupt)?;
        if pos > data.len() {
            return Err(Error::Corrupt);
        }
    }
    if flg & 0x08 != 0 {
        // FNAME (NUL-terminated)
        let nul = data[pos..].iter().position(|&b| b == 0).ok_or(Error::Corrupt)?;
        pos += nul + 1;
    }
    if flg & 0x10 != 0 {
        // FCOMMENT (NUL-terminated)
        let nul = data[pos..].iter().position(|&b| b == 0).ok_or(Error::Corrupt)?;
        pos += nul + 1;
    }
    if flg & 0x02 != 0 {
        // FHCRC
        pos = pos.checked_add(2).ok_or(Error::Corrupt)?;
        if pos > data.len() {
            return Err(Error::Corrupt);
        }
    }
    let (out, used) = inflate_raw(&data[pos..], max_out)?;
    let tail = data.get(pos + used..pos + used + 8).ok_or(Error::Corrupt)?;
    let want_crc = u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]);
    let want_isize = u32::from_le_bytes([tail[4], tail[5], tail[6], tail[7]]);
    if crc32::crc32(&out) != want_crc || (out.len() as u32) != want_isize {
        return Err(Error::Corrupt);
    }
    Ok(out)
}
