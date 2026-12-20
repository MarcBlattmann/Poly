//! Deterministic PRNG-driven adversarial fuzz & robustness suite for `poly-mac-pkg`.
//!
//! Exercises XAR, XML, gzip, PBZX, CPIO, flat `.pkg` (`PkgPackage::parse`),
//! UDIF `.dmg` (`parse_koly_trailer`, `parse_mish`, `DmgArchive::parse`), and
//! HFS+ catalog B-tree walking (including cyclic leaf chains & OOM-bomb run
//! counts).

use poly_mac_pkg::{
    DmgArchive, KOLY_MAGIC, KOLY_SIZE, Limits, MISH_MAGIC, PkgPackage, XarArchive, decode_pbzx, gzip, parse_cpio,
    parse_koly_trailer, parse_mish, read_hfs_plus_entries, xml,
};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn usize(&mut self, bound: usize) -> usize {
        if bound == 0 { 0 } else { (self.next() as usize) % bound }
    }
}

fn tight_limits() -> Limits {
    Limits { max_toc_bytes: 256 * 1024, max_xml_bytes: 256 * 1024, max_payload_bytes: 256 * 1024, max_entries: 1024 }
}

fn exercise_mac_pkg(data: &[u8]) {
    let lim = tight_limits();
    let _ = XarArchive::parse_with_limits(data, &lim);
    let _ = PkgPackage::parse_with_limits(data, &lim);
    let _ = decode_pbzx(data, lim.max_payload_bytes);
    let _ = parse_cpio(data, &lim);
    let _ = gzip::decompress(data, lim.max_payload_bytes);
    let _ = parse_koly_trailer(data);
    let _ = parse_mish(data, &lim);
    let _ = DmgArchive::parse_with_limits(data, &lim);
    let _ = read_hfs_plus_entries(data, &lim);
    let _ = xml::parse(data);
}

#[test]
fn adversarial_mish_oom_and_cyclic_hfs_btree() {
    let lim = tight_limits();
    exercise_mac_pkg(&[]);
    exercise_mac_pkg(&[0xff; 512]);

    // 1. MISH header declaring run_count = u32::MAX (must not preallocate 40*u32::MAX bytes).
    let mut mish_bomb = vec![0u8; 204];
    mish_bomb[0..4].copy_from_slice(&MISH_MAGIC);
    mish_bomb[200..204].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(parse_mish(&mish_bomb, &lim).is_err());

    // 2. Koly trailer claiming huge xml_length = u64::MAX.
    let mut koly_bomb = vec![0u8; KOLY_SIZE];
    koly_bomb[0..4].copy_from_slice(&KOLY_MAGIC);
    koly_bomb[216..224].copy_from_slice(&0u64.to_be_bytes()); // xml_offset
    koly_bomb[224..232].copy_from_slice(&u64::MAX.to_be_bytes()); // xml_length
    let _ = DmgArchive::parse_with_limits(&koly_bomb, &lim);

    // 3. Crafted HFS+ volume with self-looping catalog B-tree leaf node (fLink == self).
    let mut hfs = vec![0u8; 16 * 1024];
    // Volume header at offset 1024: signature "H+"
    let vh = 1024;
    hfs[vh..vh + 2].copy_from_slice(b"H+");
    // blockSize = 4096 at +40
    hfs[vh + 40..vh + 44].copy_from_slice(&4096u32.to_be_bytes());
    // totalBlocks = 4 at +44
    hfs[vh + 44..vh + 48].copy_from_slice(&4u32.to_be_bytes());
    // catalogFile fork at +272: logicalSize = 8192, clumpSize = 0, totalBlocks = 2, extent0 = (startBlock=1, blockCount=2)
    let cf = vh + 272;
    hfs[cf..cf + 8].copy_from_slice(&8192u64.to_be_bytes());
    hfs[cf + 12..cf + 16].copy_from_slice(&2u32.to_be_bytes());
    hfs[cf + 16..cf + 20].copy_from_slice(&1u32.to_be_bytes());
    hfs[cf + 20..cf + 24].copy_from_slice(&2u32.to_be_bytes());
    // Catalog node 0 (header node) at block 1 = offset 4096:
    let n0 = 4096;
    hfs[n0 + 8] = 1; // kBTHeaderNode
    // B-tree header record at n0 + 14: firstLeafNode = 1 (at +10), nodeSize = 4096 (at +18)
    hfs[n0 + 14 + 10..n0 + 14 + 14].copy_from_slice(&1u32.to_be_bytes());
    hfs[n0 + 14 + 18..n0 + 14 + 20].copy_from_slice(&4096u16.to_be_bytes());
    // Catalog node 1 (leaf node) at block 2 = offset 8192 with fLink = 1 (CYCLE!).
    let n1 = 8192;
    hfs[n1..n1 + 4].copy_from_slice(&1u32.to_be_bytes()); // fLink = 1 -> self loop!
    hfs[n1 + 8] = 0xff; // kBTLeafNode
    // Must terminate immediately (not infinite loop!) via cycle detection.
    let res = read_hfs_plus_entries(&hfs, &lim);
    assert!(res.is_ok() || res.is_err());
}

#[test]
fn deterministic_prng_mac_pkg_fuzz() {
    let mut rng = Rng::new(0x4d41_4350_4b47_4655);

    let prefixes: [&[u8]; 6] = [b"xar!", b"pbzx", b"070707", b"070701", &[0x1f, 0x8b, 0x08], b"<?xml"];
    for i in 0..500 {
        let len = rng.usize(1024);
        let mut buf = vec![0u8; len];
        for b in &mut buf {
            *b = (rng.next() & 0xff) as u8;
        }
        let p = prefixes[i % prefixes.len()];
        if buf.len() >= p.len() {
            buf[..p.len()].copy_from_slice(p);
        }
        exercise_mac_pkg(&buf);
    }
}
