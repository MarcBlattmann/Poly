//! Streaming / prefix parsing and windowed metadata tests: validating large
//! Mach-O files (such as a 262+ MiB Chrome framework) from only their header
//! prefix and `__LINKEDIT` tables without reading the whole file into memory.

mod support;

use poly_macho::*;
use support::*;

#[test]
fn parse_prefix_validates_large_300_mib_image_without_payload() {
    // Model a ~300 MiB dylib (similar to Google Chrome for Testing Framework):
    //   __TEXT:       262 MiB at offset 0
    //   __DATA_CONST:  16 MiB at offset 262 MiB
    //   __DATA:        14 MiB VM (4 MiB file + 10 MiB BSS) at offset 278 MiB
    //   __LINKEDIT:    18 MiB at offset 282 MiB
    const TEXT_SIZE: u64 = 262 << 20;
    const DATA_CONST_SIZE: u64 = 16 << 20;
    const DATA_FILE_SIZE: u64 = 4 << 20;
    const DATA_VM_SIZE: u64 = 14 << 20;
    const LINKEDIT_OFF: u64 = TEXT_SIZE + DATA_CONST_SIZE + DATA_FILE_SIZE; // 282 MiB
    const LINKEDIT_SIZE: u64 = 18 << 20;
    const FILE_LEN: u64 = LINKEDIT_OFF + LINKEDIT_SIZE; // 300 MiB

    let chained_off = LINKEDIT_OFF as u32;
    let chained_size = 64 * 1024u32;
    let exports_off = chained_off + chained_size;
    let exports_size = 8 * 1024u32;

    let img = Image::new(CPU_TYPE_X86_64, MH_DYLIB)
        .segment("__TEXT", 0, TEXT_SIZE, 0, TEXT_SIZE, VM_PROT_READ | VM_PROT_EXECUTE, &[])
        .segment(
            "__DATA_CONST",
            TEXT_SIZE,
            DATA_CONST_SIZE,
            TEXT_SIZE,
            DATA_CONST_SIZE,
            VM_PROT_READ | VM_PROT_WRITE,
            &[],
        )
        .segment(
            "__DATA",
            TEXT_SIZE + DATA_CONST_SIZE,
            DATA_VM_SIZE,
            TEXT_SIZE + DATA_CONST_SIZE,
            DATA_FILE_SIZE,
            VM_PROT_READ | VM_PROT_WRITE,
            &[],
        )
        .segment(
            "__LINKEDIT",
            TEXT_SIZE + DATA_CONST_SIZE + DATA_VM_SIZE,
            LINKEDIT_SIZE,
            LINKEDIT_OFF,
            LINKEDIT_SIZE,
            VM_PROT_READ,
            &[],
        )
        .dylib(LC_ID_DYLIB, "@rpath/BigFramework", 0x10000, 0x10000)
        .linkedit(LC_DYLD_CHAINED_FIXUPS, chained_off, chained_size)
        .linkedit(LC_DYLD_EXPORTS_TRIE, exports_off, exports_size);

    // Only allocate a 4 KiB header prefix (never 300 MiB!).
    let prefix = img.build(4096);
    let hdr = Header::parse(&prefix).unwrap();
    let hdr_size = hdr.header_and_commands_size().unwrap();
    assert!(hdr_size <= prefix.len() as u64);

    let m = MachO::parse_prefix(&prefix[..hdr_size as usize], FILE_LEN).unwrap();
    assert_eq!(m.file_len(), FILE_LEN);
    assert_eq!(m.segment_table().len(), 4);
    assert_eq!(m.chained_fixups_range().unwrap(), Some(u64::from(chained_off)..u64::from(chained_off + chained_size)));
    assert_eq!(m.exports_range().unwrap(), Some(u64::from(exports_off)..u64::from(exports_off + exports_size)));
    assert_eq!(m.dylib_id().unwrap().name, "@rpath/BigFramework");

    // A file length 1 byte too short for __LINKEDIT is rejected.
    assert_eq!(MachO::parse_prefix(&prefix, FILE_LEN - 1).unwrap_err(), Error::SegmentOutsideFile);
    // Prefix longer than declared file_len is rejected.
    assert_eq!(MachO::parse_prefix(&prefix, 100).unwrap_err(), Error::Truncated);
}

#[test]
fn fat_parse_prefix_and_select_slice_range_for_large_universal_file() {
    // 64-bit universal header describing two 300 MiB slices using only 72 bytes.
    const SLICE: u64 = 300 << 20;
    const X64_OFF: u64 = 0x4000;
    const A64_OFF: u64 = X64_OFF + SLICE;
    const TOTAL: u64 = A64_OFF + SLICE;

    let mut hdr = vec![0u8; FAT_HEADER_SIZE + 2 * FAT_ARCH_64_SIZE];
    be32(&mut hdr, 0, FAT_MAGIC_64);
    be32(&mut hdr, 4, 2);
    // Slice 0: x86_64
    be32(&mut hdr, 8, CPU_TYPE_X86_64 as u32);
    be32(&mut hdr, 12, CPU_SUBTYPE_X86_64_ALL as u32);
    be64(&mut hdr, 16, X64_OFF);
    be64(&mut hdr, 24, SLICE);
    be32(&mut hdr, 32, 14);
    // Slice 1: arm64
    be32(&mut hdr, 40, CPU_TYPE_ARM64 as u32);
    be32(&mut hdr, 44, CPU_SUBTYPE_ARM64_ALL as u32);
    be64(&mut hdr, 48, A64_OFF);
    be64(&mut hdr, 56, SLICE);
    be32(&mut hdr, 64, 14);

    assert!(hdr.len() <= MAX_FAT_HEADER_SIZE);
    let fat = Fat::parse_prefix(&hdr, TOTAL).unwrap();
    assert_eq!(fat.len(), 2);
    assert_eq!(select_slice_range(&hdr, TOTAL, CpuKind::X86_64).unwrap(), X64_OFF..X64_OFF + SLICE);
    assert_eq!(select_slice_range(&hdr, TOTAL, CpuKind::Arm64).unwrap(), A64_OFF..A64_OFF + SLICE);
    assert_eq!(select_slice_range(&hdr, TOTAL, CpuKind::Arm64e).unwrap_err(), Error::NoMatchingArch);
    assert_eq!(select_slice_range(&hdr, TOTAL - 1, CpuKind::X86_64).unwrap_err(), Error::Truncated);
}

#[test]
fn chained_metadata_and_page_fixups_match_full_file_walk() {
    for name in ["x86_64_chained.exe", "arm64_chained.exe"] {
        let bytes = fixture(name);
        let full = MachO::parse(&bytes).unwrap();
        let expected: Vec<Fixup> = full.chained_fixups().unwrap().unwrap().fixups().map(|f| f.unwrap()).collect();
        assert!(!expected.is_empty(), "{name} should have chained fixups");

        // Parse ONLY the header + load commands prefix.
        let hdr = Header::parse(&bytes).unwrap();
        let hdr_size = hdr.header_and_commands_size().unwrap() as usize;
        let streamed = MachO::parse_prefix(&bytes[..hdr_size], bytes.len() as u64).unwrap();
        let cf_range = streamed.chained_fixups_range().unwrap().unwrap();
        let payload = &bytes[cf_range.start as usize..cf_range.end as usize];
        let meta = ChainedMetadata::parse(payload).unwrap();

        let mut got = Vec::new();
        for seg_idx in 0..meta.segment_count() {
            let Some(starts) = meta.starts_in_segment(seg_idx).unwrap() else { continue };
            let seg = streamed.segment_table()[seg_idx as usize];
            let ps = u64::from(starts.page_size);
            for page in 0..starts.page_count {
                if starts.page_first_offset(page).unwrap().is_none() {
                    continue;
                }
                let page_off = (seg.fileoff + u64::from(page) * ps) as usize;
                let page_end = (page_off + ps as usize).min((seg.fileoff + seg.filesize) as usize);
                let page_bytes = &bytes[page_off..page_end];
                for f in starts.page_fixups(seg_idx as u8, seg, page, page_bytes).unwrap().unwrap() {
                    got.push(f.unwrap());
                }
            }
        }
        assert_eq!(got, expected, "{name}: page-by-page walk disagreed with full walk");
    }
}

#[test]
fn dyld_info_validate_ranges_and_from_streams_match_full_file() {
    for name in ["x86_64_classic.exe", "arm64_classic.exe"] {
        let bytes = fixture(name);
        let full = MachO::parse(&bytes).unwrap();
        let full_info = full.dyld_info().unwrap().unwrap();
        let expected_rebases: Vec<_> = full_info.rebases().map(|r| r.unwrap()).collect();
        let expected_binds: Vec<_> = full_info.binds().map(|b| b.unwrap()).collect();
        let expected_lazy: Vec<_> = full_info.lazy_binds().map(|b| b.unwrap()).collect();
        let expected_weak: Vec<_> = full_info.weak_binds().map(|b| b.unwrap()).collect();

        let hdr = Header::parse(&bytes).unwrap();
        let hdr_size = hdr.header_and_commands_size().unwrap() as usize;
        let streamed = MachO::parse_prefix(&bytes[..hdr_size], bytes.len() as u64).unwrap();
        let cmd = streamed.dyld_info_command().unwrap();
        let ranges = cmd.validate_ranges(bytes.len() as u64).unwrap();
        let slice_opt = |r: Option<core::ops::Range<u64>>| match r {
            Some(r) => &bytes[r.start as usize..r.end as usize],
            None => &[][..],
        };
        let info = DyldInfo::from_streams(
            cmd,
            slice_opt(ranges.rebase),
            slice_opt(ranges.bind),
            slice_opt(ranges.weak_bind),
            slice_opt(ranges.lazy_bind),
            streamed.segment_table(),
        );
        assert_eq!(info.rebases().map(|r| r.unwrap()).collect::<Vec<_>>(), expected_rebases);
        assert_eq!(info.binds().map(|b| b.unwrap()).collect::<Vec<_>>(), expected_binds);
        assert_eq!(info.lazy_binds().map(|b| b.unwrap()).collect::<Vec<_>>(), expected_lazy);
        assert_eq!(info.weak_binds().map(|b| b.unwrap()).collect::<Vec<_>>(), expected_weak);
    }
}
