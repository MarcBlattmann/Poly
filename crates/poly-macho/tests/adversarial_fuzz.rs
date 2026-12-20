//! Deterministic PRNG-driven adversarial fuzz & robustness suite for `poly-macho`.
//!
//! Covers thin Mach-O, universal FAT/FAT64, load commands, segments, symtab,
//! export tries (including cyclic tries), classic dyld fixup opcodes, and
//! chained fixups against truncated, OOM-bomb, and mutated inputs.

use poly_macho::{CpuKind, Exports, Fat, Header, MachO, select_slice};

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

fn minimal_macho64() -> Vec<u8> {
    let mut b = vec![0u8; 256];
    // MH_MAGIC_64 = 0xfeedfacf
    b[0..4].copy_from_slice(&0xfeed_facfu32.to_le_bytes());
    // CPU_TYPE_ARM64 = 0x0100_000c
    b[4..8].copy_from_slice(&0x0100_000cu32.to_le_bytes());
    // MH_EXECUTE = 2
    b[12..16].copy_from_slice(&2u32.to_le_bytes());
    // ncmds = 1, sizeofcmds = 72
    b[16..20].copy_from_slice(&1u32.to_le_bytes());
    b[20..24].copy_from_slice(&72u32.to_le_bytes());
    // LC_SEGMENT_64 = 0x19 at offset 32
    b[32..36].copy_from_slice(&0x19u32.to_le_bytes());
    b[36..40].copy_from_slice(&72u32.to_le_bytes());
    b[40..46].copy_from_slice(b"__TEXT");
    // vmaddr = 0x1_0000_0000, vmsize = 0x4000, fileoff = 0, filesize = 256
    b[56..64].copy_from_slice(&0x0000_0001_0000_0000u64.to_le_bytes());
    b[64..72].copy_from_slice(&0x4000u64.to_le_bytes());
    b[72..80].copy_from_slice(&0u64.to_le_bytes());
    b[80..88].copy_from_slice(&256u64.to_le_bytes());
    b
}

fn exercise_macho(data: &[u8]) {
    let _ = Header::parse(data);
    let _ = select_slice(data, CpuKind::Arm64);
    let _ = select_slice(data, CpuKind::X86_64);
    if let Ok(fat) = Fat::parse(data) {
        for arch in fat.arches().take(32) {
            let _ = fat.slice(&arch);
        }
    }
    if let Ok(m) = MachO::parse(data) {
        let _ = m.summary();
        let _ = m.commands().take(128).count();
        let _ = m.dylibs().take(64).count();
        let _ = m.segment_table().len();
        if let Ok(Some(st)) = m.symtab() {
            let _ = st.iter().take(128).count();
        }
        if let Ok(Some(exp)) = m.exports() {
            let _ = exp.lookup(b"_main");
            let mut seen = 0usize;
            let _ = exp.walk(|_, _| {
                seen += 1;
                if seen >= 128 { core::ops::ControlFlow::Break(()) } else { core::ops::ControlFlow::Continue(()) }
            });
        }
        if let Ok(Some(di)) = m.dyld_info() {
            let _ = di.rebases().take(256).count();
            let _ = di.binds().take(256).count();
            let _ = di.weak_binds().take(256).count();
            let _ = di.lazy_binds().take(256).count();
        }
        if let Ok(Some(cf)) = m.chained_fixups() {
            let _ = cf.imports().take(256).count();
            let _ = cf.fixups().take(256).count();
        }
    }
    // Exercise standalone export trie directly on raw bytes.
    let exp = Exports::new(data);
    let _ = exp.lookup(b"_start");
    let mut seen = 0usize;
    let _ = exp.walk(|_, _| {
        seen += 1;
        if seen >= 128 { core::ops::ControlFlow::Break(()) } else { core::ops::ControlFlow::Continue(()) }
    });
}

#[test]
fn adversarial_macho_oom_and_cyclic_tries() {
    exercise_macho(&[]);
    exercise_macho(&[0xff; 64]);
    exercise_macho(&[0x00; 64]);

    // FAT64 header with nfat_arch = u32::MAX (OOM bomb).
    let mut fat_bomb = vec![0u8; 32];
    fat_bomb[0..4].copy_from_slice(&0xcafe_babfu32.to_be_bytes());
    fat_bomb[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
    exercise_macho(&fat_bomb);

    // Cyclic export trie: node 0 has 0 terminal size, 1 child edge "a\0" -> offset 0 (self-loop).
    let cyclic_trie = [0u8, 1, b'a', 0, 0];
    let exp = Exports::new(&cyclic_trie);
    assert!(exp.lookup(b"aaaa").is_err() || exp.lookup(b"aaaa").ok().flatten().is_none());
    let mut seen = 0usize;
    let _ = exp.walk(|_, _| {
        seen += 1;
        if seen >= 256 { core::ops::ControlFlow::Break(()) } else { core::ops::ControlFlow::Continue(()) }
    });

    // Mach-O with ncmds = u32::MAX and sizeofcmds = u32::MAX.
    let mut bomb = minimal_macho64();
    bomb[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    bomb[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
    exercise_macho(&bomb);
}

#[test]
fn deterministic_prng_macho_fuzz() {
    let mut rng = Rng::new(0x4d41_4348_4f5f_4655);
    let seed = minimal_macho64();
    assert!(MachO::parse(&seed).is_ok());

    for len in 0..=seed.len() {
        exercise_macho(&seed[..len]);
    }

    for i in 0..400 {
        let mut buf = seed.clone();
        if i % 4 == 0 {
            buf.resize(rng.usize(512), 0);
        }
        for _ in 0..(1 + rng.usize(12)) {
            if buf.is_empty() {
                break;
            }
            let p = rng.usize(buf.len());
            buf[p] = (rng.next() & 0xff) as u8;
        }
        exercise_macho(&buf);
    }

    for _ in 0..200 {
        let mut buf = vec![0u8; rng.usize(512)];
        for b in &mut buf {
            *b = (rng.next() & 0xff) as u8;
        }
        exercise_macho(&buf);
    }
}
