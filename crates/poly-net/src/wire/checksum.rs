//! The Internet checksum (RFC 1071): the ones' complement of the ones'
//! complement sum of 16-bit big-endian words, an odd last byte padded with
//! zero. TCP, UDP and ICMPv6 add a pseudo-header (RFC 9293 3.1, RFC 768,
//! RFC 8200 8.1).

use core::net::{Ipv4Addr, Ipv6Addr};

/// A running sum. Adding never overflows for anything shorter than 2^48 bytes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sum(u64);

impl Sum {
    /// Add `data` as big-endian 16-bit words using a 64-bit word-folded SWAR loop.
    /// `data` must start on an even offset of the checksummed region, which holds for
    /// every use here (headers have even lengths), except for the final odd byte.
    #[inline]
    pub fn add_bytes(mut self, data: &[u8]) -> Sum {
        // Ones' complement addition is associative and byte-swap commutes with it
        // (multiplying by 256 mod 65535 is a ring automorphism). Summing native-endian
        // u64 words in u128 accumulators avoids per-word byte swaps and folds once.
        let mut acc0 = 0u128;
        let mut acc1 = 0u128;
        let mut chunks32 = data.chunks_exact(32);
        for c in &mut chunks32 {
            let w0 = u64::from_ne_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
            let w1 = u64::from_ne_bytes([c[8], c[9], c[10], c[11], c[12], c[13], c[14], c[15]]);
            let w2 = u64::from_ne_bytes([c[16], c[17], c[18], c[19], c[20], c[21], c[22], c[23]]);
            let w3 = u64::from_ne_bytes([c[24], c[25], c[26], c[27], c[28], c[29], c[30], c[31]]);
            acc0 += u128::from(w0) + u128::from(w1);
            acc1 += u128::from(w2) + u128::from(w3);
        }
        let mut acc = acc0 + acc1;
        let mut chunks8 = chunks32.remainder().chunks_exact(8);
        for c in &mut chunks8 {
            let w = u64::from_ne_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
            acc += u128::from(w);
        }
        let mut chunks2 = chunks8.remainder().chunks_exact(2);
        for c in &mut chunks2 {
            acc += u128::from(u16::from_ne_bytes([c[0], c[1]]));
        }
        if let [last] = chunks2.remainder() {
            #[cfg(target_endian = "little")]
            {
                acc += u128::from(*last);
            }
            #[cfg(target_endian = "big")]
            {
                acc += u128::from(*last) << 8;
            }
        }
        // Fold 128 → 64 → 32 → 16 bits in native byte order, then convert to big-endian word.
        let mut s = (acc & 0xFFFF_FFFF_FFFF_FFFF) + (acc >> 64);
        s = (s & 0xFFFF_FFFF) + (s >> 32);
        s = (s & 0xFFFF) + (s >> 16);
        let folded = ((s & 0xFFFF) + (s >> 16)) as u16;
        self.0 += u64::from(u16::from_be(folded));
        self
    }

    /// Add one 16-bit word.
    pub fn add16(mut self, v: u16) -> Sum {
        self.0 += u64::from(v);
        self
    }

    /// Add one 32-bit value as two words.
    pub fn add32(self, v: u32) -> Sum {
        self.add16((v >> 16) as u16).add16(v as u16)
    }

    /// The folded ones' complement sum.
    pub fn fold(self) -> u16 {
        let mut s = self.0;
        while s > 0xffff {
            s = (s & 0xffff) + (s >> 16);
        }
        s as u16
    }

    /// The checksum to put in a header: the complement of the folded sum.
    pub fn finish(self) -> u16 {
        !self.fold()
    }
}

/// Checksum of `data` alone (IPv4 header, ICMPv4).
pub fn checksum(data: &[u8]) -> u16 {
    Sum::default().add_bytes(data).finish()
}

/// True if `data`, checksum field included, sums to all ones.
pub fn verify(data: &[u8]) -> bool {
    Sum::default().add_bytes(data).fold() == 0xffff
}

/// The IPv4 pseudo-header for TCP and UDP (RFC 9293 3.1, RFC 768).
pub fn pseudo_v4(src: Ipv4Addr, dst: Ipv4Addr, protocol: u8, len: usize) -> Sum {
    Sum::default().add_bytes(&src.octets()).add_bytes(&dst.octets()).add16(u16::from(protocol)).add16(len as u16)
}

/// The IPv6 pseudo-header (RFC 8200 8.1); `len` is the upper-layer length.
pub fn pseudo_v6(src: Ipv6Addr, dst: Ipv6Addr, next_header: u8, len: usize) -> Sum {
    Sum::default().add_bytes(&src.octets()).add_bytes(&dst.octets()).add32(len as u32).add16(u16::from(next_header))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc1071_example() {
        // RFC 1071 section 3: the words 0x0001 0xf203 0xf4f5 0xf6f7 sum to 0xddf2.
        let data = [0x00, 0x01, 0xf2, 0x03, 0xf4, 0xf5, 0xf6, 0xf7];
        assert_eq!(Sum::default().add_bytes(&data).fold(), 0xddf2);
        assert_eq!(checksum(&data), !0xddf2);
    }

    #[test]
    fn odd_length_pads_with_zero() {
        assert_eq!(Sum::default().add_bytes(&[0x12, 0x34, 0x56]).fold(), 0x1234 + 0x5600);
    }

    #[test]
    fn verify_accepts_own_checksum() {
        let mut data = [0x45, 0x00, 0x00, 0x1c, 0x12, 0x34, 0x00, 0x00, 0x40, 0x11, 0, 0, 10, 0, 0, 1, 10, 0, 0, 2];
        let c = checksum(&data);
        data[10..12].copy_from_slice(&c.to_be_bytes());
        assert!(verify(&data));
        data[3] ^= 1;
        assert!(!verify(&data));
    }

    #[test]
    fn large_inputs_do_not_overflow() {
        let data = [0xffu8; 200_000];
        assert_eq!(Sum::default().add_bytes(&data).fold(), 0xffff);
    }

    #[test]
    fn swar_matches_reference_across_all_lengths_and_alignments() {
        let mut buf = [0u8; 256];
        for (i, b) in buf.iter_mut().enumerate() {
            *b = ((i * 73 + 19) & 0xff) as u8;
        }
        let ref_fold = |data: &[u8]| -> u16 {
            let mut s = 0u64;
            let mut chunks = data.chunks_exact(2);
            for c in &mut chunks {
                s += u64::from(u16::from_be_bytes([c[0], c[1]]));
            }
            if let [last] = chunks.remainder() {
                s += u64::from(*last) << 8;
            }
            while s > 0xffff {
                s = (s & 0xffff) + (s >> 16);
            }
            s as u16
        };
        for start in 0..8 {
            for len in 0..=130 {
                let slice = &buf[start..start + len];
                assert_eq!(
                    Sum::default().add_bytes(slice).fold(),
                    ref_fold(slice),
                    "mismatch at start={start}, len={len}"
                );
            }
        }
    }
}
