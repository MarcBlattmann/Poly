//! Fast checksums for compressed streams:
//! - Slicing-by-8 IEEE 802.3 CRC-32 (RFC 1952 gzip, ZIP, PNG)
//! - Unrolled Adler-32 (RFC 1950 zlib)

const POLY: u32 = 0xEDB8_8320;

/// Compile-time slicing-by-8 CRC-32 lookup tables (8 KiB total).
const TABLES: [[u32; 256]; 8] = {
    let mut tables = [[0u32; 256]; 8];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { POLY ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        tables[0][i] = c;
        i += 1;
    }
    let mut t = 1usize;
    while t < 8 {
        let mut i = 0usize;
        while i < 256 {
            let prev = tables[t - 1][i];
            tables[t][i] = (prev >> 8) ^ tables[0][(prev & 0xFF) as usize];
            i += 1;
        }
        t += 1;
    }
    tables
};

/// Update a running IEEE 802.3 CRC-32 with `data` using slicing-by-8.
#[inline]
pub fn crc32_update(crc: u32, data: &[u8]) -> u32 {
    let mut c = !crc;
    let mut chunks = data.chunks_exact(8);
    for chunk in &mut chunks {
        let lo = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) ^ c;
        let hi = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        c = TABLES[7][(lo & 0xFF) as usize]
            ^ TABLES[6][((lo >> 8) & 0xFF) as usize]
            ^ TABLES[5][((lo >> 16) & 0xFF) as usize]
            ^ TABLES[4][(lo >> 24) as usize]
            ^ TABLES[3][(hi & 0xFF) as usize]
            ^ TABLES[2][((hi >> 8) & 0xFF) as usize]
            ^ TABLES[1][((hi >> 16) & 0xFF) as usize]
            ^ TABLES[0][(hi >> 24) as usize];
    }
    for &b in chunks.remainder() {
        c = TABLES[0][((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

/// Compute the IEEE 802.3 CRC-32 of `data` (RFC 1952).
#[inline]
pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0, data)
}

/// Compute the Adler-32 checksum of `data` (RFC 1950 section 8.2) with 16-byte unrolling.
#[inline]
pub fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let (mut a, mut b) = (1u32, 0u32);
    // 5552 bytes is the largest chunk guaranteed not to overflow u32 `b` before modulo.
    for block in data.chunks(5552) {
        let mut chunks = block.chunks_exact(16);
        for c in &mut chunks {
            a += u32::from(c[0]);
            b += a;
            a += u32::from(c[1]);
            b += a;
            a += u32::from(c[2]);
            b += a;
            a += u32::from(c[3]);
            b += a;
            a += u32::from(c[4]);
            b += a;
            a += u32::from(c[5]);
            b += a;
            a += u32::from(c[6]);
            b += a;
            a += u32::from(c[7]);
            b += a;
            a += u32::from(c[8]);
            b += a;
            a += u32::from(c[9]);
            b += a;
            a += u32::from(c[10]);
            b += a;
            a += u32::from(c[11]);
            b += a;
            a += u32::from(c[12]);
            b += a;
            a += u32::from(c[13]);
            b += a;
            a += u32::from(c[14]);
            b += a;
            a += u32::from(c[15]);
            b += a;
        }
        for &x in chunks.remainder() {
            a += u32::from(x);
            b += a;
        }
        a %= MOD;
        b %= MOD;
    }
    (b << 16) | a
}
