//! The two checksums ext4 and its journal use, from their public
//! definitions.
//!
//! - **CRC-32C** (Castagnoli): the reflected polynomial `0x82F63B78`, as in
//!   RFC 3720 (iSCSI), appendix B.4. ext4's `metadata_csum` and jbd2's
//!   checksum v2/v3 chain it: each checksum starts from a seed and runs over
//!   several pieces, with no final inversion ([`crc32c`] returns the raw
//!   register). The standard CRC-32C of some bytes is `!crc32c(!0, bytes)`.
//! - **CRC-16** (the "ANSI"/IBM polynomial `0x8005`, reflected `0xA001`),
//!   which `uninit_bg` (`gdt_csum`) volumes use for group descriptors.

const fn table32_slicing4() -> [[u32; 256]; 4] {
    let mut t = [[0u32; 256]; 4];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0x82F6_3B78 } else { c >> 1 };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut s = 1;
    while s < 4 {
        let mut j = 0;
        while j < 256 {
            let prev = t[s - 1][j];
            t[s][j] = (prev >> 8) ^ t[0][(prev & 0xff) as usize];
            j += 1;
        }
        s += 1;
    }
    t
}

const fn table16() -> [u16; 256] {
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u16;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xA001 } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static CRC32C: [[u32; 256]; 4] = table32_slicing4();
static CRC16: [u16; 256] = table16();

/// CRC-32C over `data`, continuing from `seed` (no final inversion).
pub fn crc32c(seed: u32, data: &[u8]) -> u32 {
    let mut c = seed;
    let mut chunks = data.chunks_exact(4);
    for ch in &mut chunks {
        let word = c ^ u32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]);
        c = CRC32C[3][(word & 0xff) as usize]
            ^ CRC32C[2][((word >> 8) & 0xff) as usize]
            ^ CRC32C[1][((word >> 16) & 0xff) as usize]
            ^ CRC32C[0][(word >> 24) as usize];
    }
    for &b in chunks.remainder() {
        c = CRC32C[0][((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    c
}

/// CRC-16 (reflected 0xA001) over `data`, continuing from `seed`.
pub fn crc16(seed: u16, data: &[u8]) -> u16 {
    let mut c = seed;
    for &b in data {
        c = CRC16[((c ^ b as u16) & 0xff) as usize] ^ (c >> 8);
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_values() {
        // The published check values of the two algorithms ("123456789").
        assert_eq!(!crc32c(!0, b"123456789"), 0xE306_9283);
        assert_eq!(crc16(0, b"123456789"), 0xBB3D);
        // Chaining is the same as one run.
        assert_eq!(crc32c(crc32c(!0, b"1234"), b"56789"), crc32c(!0, b"123456789"));
        // RFC 3720 B.4: 32 bytes of zeros.
        assert_eq!(!crc32c(!0, &[0u8; 32]), 0x8A91_36AA);
    }
}
