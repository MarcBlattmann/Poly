//! Deterministic PRNG-driven adversarial fuzz & robustness suite for `poly-pe`.
//!
//! Exercises `Pe::parse`, `Pe::parse_mapped`, `CoffObject::parse`, `load_plan`,
//! `imports`, `exports`, `relocs`, `resources`, `debug`, `exception`, `tls`,
//! `load_config`, `Forwarder::parse`, and `handler_is_safe` against empty,
//! truncated, `u32::MAX`/`u64::MAX` OOM-bomb, and mutated inputs.

use poly_pe::{
    CoffObject, Forwarder, Pe, ResourceDirectory, bind_delay_imports, bind_imports, handler_is_safe, relocate,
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

    fn fill(&mut self, buf: &mut [u8]) {
        for b in buf.iter_mut() {
            *b = (self.next() & 0xff) as u8;
        }
    }
}

/// Minimal valid PE32+ image seed (512 bytes) for mutation fuzzing.
fn minimal_pe64() -> Vec<u8> {
    let mut img = vec![0u8; 512];
    img[0..2].copy_from_slice(b"MZ");
    // e_lfanew = 0x80
    img[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    img[0x80..0x84].copy_from_slice(b"PE\0\0");
    // COFF header (20 bytes at 0x84): AMD64, 1 section, opt_size = 240, executable
    img[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
    img[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
    img[0x94..0x96].copy_from_slice(&240u16.to_le_bytes());
    img[0x96..0x98].copy_from_slice(&0x0022u16.to_le_bytes());
    // Optional header PE32+ at 0x98
    img[0x98..0x9a].copy_from_slice(&0x020bu16.to_le_bytes());
    // AddressOfEntryPoint = 0x1000
    img[0xa8..0xac].copy_from_slice(&0x1000u32.to_le_bytes());
    // ImageBase = 0x14000_0000
    img[0xb0..0xb8].copy_from_slice(&0x0000_0001_4000_0000u64.to_le_bytes());
    // SectionAlignment = 0x1000, FileAlignment = 0x200
    img[0xb8..0xbc].copy_from_slice(&0x1000u32.to_le_bytes());
    img[0xbc..0xc0].copy_from_slice(&0x0200u32.to_le_bytes());
    // SizeOfImage = 0x2000, SizeOfHeaders = 0x200
    img[0xd0..0xd4].copy_from_slice(&0x2000u32.to_le_bytes());
    img[0xd4..0xd8].copy_from_slice(&0x0200u32.to_le_bytes());
    // NumberOfRvaAndSizes = 16
    img[0x104..0x108].copy_from_slice(&16u32.to_le_bytes());
    // Section header at 0x98 + 240 = 0x188 (40 bytes)
    img[0x188..0x18e].copy_from_slice(b".text\0");
    // VirtualSize = 0x100, VirtualAddress = 0x1000, SizeOfRawData = 0x0, PointerToRawData = 0x200
    img[0x190..0x194].copy_from_slice(&0x100u32.to_le_bytes());
    img[0x194..0x198].copy_from_slice(&0x1000u32.to_le_bytes());
    img[0x198..0x19c].copy_from_slice(&0u32.to_le_bytes());
    img[0x19c..0x1a0].copy_from_slice(&0x200u32.to_le_bytes());
    img[0x1ac..0x1b0].copy_from_slice(&0x6000_0020u32.to_le_bytes());
    img
}

fn exercise_pe(data: &[u8]) {
    let _ = CoffObject::parse(data);
    let _ = Forwarder::parse(data);

    for parsed in [Pe::parse(data), Pe::parse_mapped(data)] {
        let Ok(pe) = parsed else { continue };
        let _ = pe.file_header();
        let _ = pe.optional_header();
        let _ = pe.sections().iter().count();
        if let Ok(plan) = pe.load_plan() {
            let _ = plan.regions().take(128).count();
            let img_size = pe.optional_header().size_of_image;
            if img_size <= 256 * 1024 {
                let mut mapped = vec![0u8; img_size as usize];
                if plan.map_into(&mut mapped).is_ok() {
                    let info = *pe.info();
                    let _ = relocate(&mut mapped, &info, info.image_base().wrapping_add(0x10000));
                    let _ = bind_imports(&mut mapped, &info, |_| Ok::<u64, ()>(0x7fff_0000));
                    let _ = bind_delay_imports(&mut mapped, &info, |_| Ok::<u64, ()>(0x7fff_0000));
                    let _ = handler_is_safe(&mapped, 0x1000, 0x1000);
                }
            }
        }
        if let Ok(Some(exp)) = pe.exports() {
            let _ = exp.functions().take(256).count();
            let _ = exp.names().take(256).count();
            let _ = exp.by_name(b"Main");
            let _ = exp.by_ordinal(1);
        }
        if let Ok(Some(imps)) = pe.imports() {
            for desc in imps.take(64).flatten() {
                if let Ok(entries) = desc.entries() {
                    let _ = entries.take(128).count();
                }
            }
        }
        if let Ok(Some(delay)) = pe.delay_imports() {
            let _ = delay.take(64).count();
        }
        if let Ok(Some(bound)) = pe.bound_imports() {
            let _ = bound.take(64).count();
        }
        if let Ok(Some(relocs)) = pe.relocations() {
            for blk in relocs.take(64).flatten() {
                let _ = blk.entries().take(128).count();
            }
        }
        if let Ok(Some(res)) = pe.resources() {
            let _ = res.walk(|_, _| {});
        }
        if let Ok(Some(dbg)) = pe.debug_entries() {
            for entry in dbg.take(32) {
                let _ = pe.codeview(&entry);
            }
        }
        if let Ok(Some(fns)) = pe.runtime_functions() {
            for rf in fns.iter().take(64) {
                let _ = pe.unwind_info(&rf);
            }
        }
        let _ = pe.tls();
        let _ = pe.load_config();
    }

    // Also probe raw ResourceDirectory on arbitrary bytes.
    if let Ok(dir) = ResourceDirectory::from_tree(data) {
        let _ = dir.walk(|_, _| {});
    }
}

#[test]
fn adversarial_edge_cases_and_oom_bombs() {
    exercise_pe(&[]);
    exercise_pe(&[0]);
    exercise_pe(b"MZ");
    exercise_pe(&vec![0xff; 1024]);
    exercise_pe(&vec![0x00; 1024]);

    // Crafted e_lfanew = u32::MAX, SizeOfImage = u32::MAX, NumberOfSections = u16::MAX.
    let mut bomb = minimal_pe64();
    bomb[0x3c..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
    exercise_pe(&bomb);

    let mut bomb2 = minimal_pe64();
    bomb2[0x86..0x88].copy_from_slice(&u16::MAX.to_le_bytes());
    bomb2[0xd0..0xd4].copy_from_slice(&u32::MAX.to_le_bytes());
    bomb2[0x190..0x194].copy_from_slice(&u32::MAX.to_le_bytes());
    bomb2[0x198..0x19c].copy_from_slice(&u32::MAX.to_le_bytes());
    exercise_pe(&bomb2);

    // Cyclic self-referential ResourceDirectory (subdir offset 0 | 0x8000_0000).
    let mut cyclic_res = vec![0u8; 32];
    // NumberOfIdEntries = 2 at offset 14
    cyclic_res[14..16].copy_from_slice(&2u16.to_le_bytes());
    // Entry 0: id=1, offset=0x8000_0000 (points back to root)
    cyclic_res[16..20].copy_from_slice(&1u32.to_le_bytes());
    cyclic_res[20..24].copy_from_slice(&0x8000_0000u32.to_le_bytes());
    // Entry 1: id=2, offset=0x8000_0000
    cyclic_res[24..28].copy_from_slice(&2u32.to_le_bytes());
    cyclic_res[28..32].copy_from_slice(&0x8000_0000u32.to_le_bytes());
    if let Ok(dir) = ResourceDirectory::from_tree(&cyclic_res) {
        let res = dir.walk(|_, _| {});
        assert!(res.is_err());
    }
}

#[test]
fn deterministic_prng_pe_fuzz() {
    let mut rng = Rng::new(0x5045_5f46_555a_5a31);
    let seed = minimal_pe64();
    assert!(Pe::parse(&seed).is_ok());

    // Every prefix truncation of a valid PE.
    for len in 0..=seed.len() {
        exercise_pe(&seed[..len]);
    }

    // 400 mutated valid PEs + 200 pure random blobs.
    for i in 0..400 {
        let mut buf = seed.clone();
        if i % 5 == 0 {
            let new_len = rng.usize(seed.len() + 256);
            buf.resize(new_len, 0);
        }
        let mutations = 1 + rng.usize(16);
        for _ in 0..mutations {
            if buf.is_empty() {
                break;
            }
            let pos = rng.usize(buf.len());
            match rng.usize(4) {
                0 => buf[pos] ^= 1u8 << rng.usize(8),
                1 => buf[pos] = 0xff,
                2 => buf[pos] = 0x00,
                _ => buf[pos] = (rng.next() & 0xff) as u8,
            }
        }
        exercise_pe(&buf);
    }

    for _ in 0..200 {
        let len = rng.usize(1024);
        let mut buf = vec![0u8; len];
        rng.fill(&mut buf);
        exercise_pe(&buf);
    }
}
