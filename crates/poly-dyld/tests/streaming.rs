//! Streaming / file-backed linking tests:
//! - Linking a synthetic 292 MiB framework dylib (262 MiB `__TEXT` + 16 MiB
//!   `__DATA_CONST` + 14 MiB `__DATA` with BSS tail) without reading `__TEXT`
//!   into memory.
//! - Segment mapping plans (`Segment::plan`) for partial pages, BSS tails,
//!   `SG_READ_ONLY`, `rwx`, and arm64 16 KiB segments mapped on 4 KiB pages.
//! - Verifying page-batched `apply_fixups` matches word-by-word `fixups` on
//!   all committed fixtures with far fewer writes.
//! - Bundle symlink resolution (`canonical_path`) for `@executable_path`,
//!   `@loader_path`, and library deduplication.

use poly_dyld::{File, FileMapping, FileSystem, Options, Program, Prot, Segment, SegmentPlan, ZeroMapping, link};
use poly_macho::*;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

// ---- sparse virtual file for 262+ MiB Mach-O tests ------------------------

/// A sparse virtual file of arbitrary length (e.g. 292 MiB) backed only by
/// explicitly populated regions. Optionally panics if a forbidden range (such
/// as the 262 MiB `__TEXT` payload) is ever read, proving zero whole-file
/// buffering.
#[derive(Clone)]
struct SparseFile {
    len: u64,
    regions: Vec<(u64, Vec<u8>)>,
    forbidden: Option<Range<u64>>,
    bytes_read: Arc<AtomicU64>,
    canonical: Option<String>,
}

impl SparseFile {
    fn new(len: u64) -> Self {
        SparseFile {
            len,
            regions: Vec::new(),
            forbidden: None,
            bytes_read: Arc::new(AtomicU64::new(0)),
            canonical: None,
        }
    }

    fn with_region(mut self, offset: u64, data: Vec<u8>) -> Self {
        assert!(offset + data.len() as u64 <= self.len);
        self.regions.push((offset, data));
        self
    }

    fn forbid(mut self, range: Range<u64>) -> Self {
        self.forbidden = Some(range);
        self
    }

    fn bytes_read(&self) -> u64 {
        self.bytes_read.load(Ordering::Relaxed)
    }
}

impl File for SparseFile {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Option<usize> {
        if offset >= self.len {
            return Some(0);
        }
        let n = buf.len().min((self.len - offset) as usize);
        let end = offset + n as u64;
        if let Some(f) = &self.forbidden {
            assert!(end <= f.start || offset >= f.end, "forbidden range {f:#x?} touched by read {offset:#x}..{end:#x}");
        }
        buf[..n].fill(0);
        for (ro, data) in &self.regions {
            let re = *ro + data.len() as u64;
            let lo = offset.max(*ro);
            let hi = end.min(re);
            if lo < hi {
                let dst = (lo - offset) as usize..(hi - offset) as usize;
                let src = (lo - *ro) as usize..(hi - *ro) as usize;
                buf[dst].copy_from_slice(&data[src]);
            }
        }
        self.bytes_read.fetch_add(n as u64, Ordering::Relaxed);
        Some(n)
    }

    fn canonical_path(&self) -> Option<&str> {
        self.canonical.as_deref()
    }
}

struct SparseFs(BTreeMap<String, SparseFile>);

impl FileSystem for SparseFs {
    type File = SparseFile;

    fn open(&mut self, path: &str) -> Option<SparseFile> {
        self.0.get(path).cloned()
    }
}

// ---- minimal Mach-O builders for synthetic tests --------------------------

fn pad8(v: &mut Vec<u8>) {
    while !v.len().is_multiple_of(8) {
        v.push(0);
    }
}

fn name16(s: &str) -> [u8; 16] {
    let mut n = [0u8; 16];
    n[..s.len()].copy_from_slice(s.as_bytes());
    n
}

fn uleb(mut v: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return out;
        }
        out.push(b | 0x80);
    }
}

struct HeaderBuilder {
    filetype: u32,
    flags: u32,
    cmds: Vec<u8>,
    ncmds: u32,
}

impl HeaderBuilder {
    fn new(filetype: u32, flags: u32) -> Self {
        HeaderBuilder { filetype, flags, cmds: Vec::new(), ncmds: 0 }
    }

    fn cmd(mut self, cmd: u32, body: &[u8]) -> Self {
        let mut c = Vec::new();
        c.extend_from_slice(&cmd.to_le_bytes());
        c.extend_from_slice(&0u32.to_le_bytes());
        c.extend_from_slice(body);
        pad8(&mut c);
        let len = c.len() as u32;
        c[4..8].copy_from_slice(&len.to_le_bytes());
        self.cmds.extend_from_slice(&c);
        self.ncmds += 1;
        self
    }

    #[allow(clippy::too_many_arguments)]
    fn segment(self, name: &str, vmaddr: u64, vmsize: u64, fileoff: u64, filesize: u64, prot: u32, flags: u32) -> Self {
        let mut b = Vec::new();
        b.extend_from_slice(&name16(name));
        b.extend_from_slice(&vmaddr.to_le_bytes());
        b.extend_from_slice(&vmsize.to_le_bytes());
        b.extend_from_slice(&fileoff.to_le_bytes());
        b.extend_from_slice(&filesize.to_le_bytes());
        b.extend_from_slice(&prot.to_le_bytes());
        b.extend_from_slice(&prot.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes()); // nsects
        b.extend_from_slice(&flags.to_le_bytes());
        self.cmd(LC_SEGMENT_64, &b)
    }

    fn dylib(self, cmd: u32, name: &str) -> Self {
        let mut b = Vec::new();
        b.extend_from_slice(&24u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&0x10000u32.to_le_bytes());
        b.extend_from_slice(&0x10000u32.to_le_bytes());
        b.extend_from_slice(name.as_bytes());
        b.push(0);
        self.cmd(cmd, &b)
    }

    fn dylinker(self, path: &str) -> Self {
        let mut b = Vec::new();
        b.extend_from_slice(&12u32.to_le_bytes());
        b.extend_from_slice(path.as_bytes());
        b.push(0);
        self.cmd(LC_LOAD_DYLINKER, &b)
    }

    fn main_cmd(self, entryoff: u64) -> Self {
        let mut b = Vec::new();
        b.extend_from_slice(&entryoff.to_le_bytes());
        b.extend_from_slice(&0u64.to_le_bytes());
        self.cmd(LC_MAIN, &b)
    }

    fn linkedit(self, cmd: u32, off: u32, size: u32) -> Self {
        let mut b = Vec::new();
        b.extend_from_slice(&off.to_le_bytes());
        b.extend_from_slice(&size.to_le_bytes());
        self.cmd(cmd, &b)
    }

    fn build(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(MACH_HEADER_64_SIZE + self.cmds.len());
        out.extend_from_slice(&MH_MAGIC_64.to_le_bytes());
        out.extend_from_slice(&(CPU_TYPE_X86_64 as u32).to_le_bytes());
        out.extend_from_slice(&(CPU_SUBTYPE_X86_64_ALL as u32).to_le_bytes());
        out.extend_from_slice(&self.filetype.to_le_bytes());
        out.extend_from_slice(&self.ncmds.to_le_bytes());
        out.extend_from_slice(&(self.cmds.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.flags.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&self.cmds);
        out
    }
}

/// Build a single-symbol export trie exporting `name` at `offset`.
fn single_export_trie(name: &str, offset: u64) -> Vec<u8> {
    let mut term = Vec::new();
    term.extend_from_slice(&uleb(EXPORT_SYMBOL_FLAGS_KIND_REGULAR));
    term.extend_from_slice(&uleb(offset));

    // Root node: terminal size = 0, 1 edge (name\0 + child_off)
    // Compute child offset with fixed layout:
    let mut root_prefix = vec![0u8, 1u8];
    root_prefix.extend_from_slice(name.as_bytes());
    root_prefix.push(0);
    // Estimate child_off (single-byte uleb since name is short)
    let child_off = root_prefix.len() + 1;
    assert!(child_off < 128);
    root_prefix.push(child_off as u8);

    // Child node: terminal size, term bytes, 0 edges
    let mut out = root_prefix;
    out.extend_from_slice(&uleb(term.len() as u64));
    out.extend_from_slice(&term);
    out.push(0);
    out
}

/// Encode a `DYLD_CHAINED_PTR_64_OFFSET` rebase slot.
fn ptr64_rebase(target_off: u64, next_strides: u64) -> u64 {
    (target_off & ((1u64 << 36) - 1)) | ((next_strides & 0xfff) << 51)
}

/// Encode a `DYLD_CHAINED_PTR_64_OFFSET` bind slot.
fn ptr64_bind(ordinal: u32, addend: u8, next_strides: u64) -> u64 {
    u64::from(ordinal & 0xff_ffff) | (u64::from(addend) << 24) | ((next_strides & 0xfff) << 51) | (1u64 << 63)
}

/// Build a `LC_DYLD_CHAINED_FIXUPS` payload for 4 segments (`__TEXT`,
/// `__DATA_CONST`, `__DATA`, `__LINKEDIT`) with per-page starts on
/// `__DATA_CONST` (seg 1) and `__DATA` (seg 2).
fn build_chained_payload(
    seg1_offset: u64,
    seg1_starts: &[u16],
    seg2_offset: u64,
    seg2_starts: &[u16],
    imports: &[(u8, bool, &str)],
) -> Vec<u8> {
    let mut payload = vec![0u8; 28]; // header placeholder
    let starts_offset = payload.len() as u32;
    // dyld_chained_starts_in_image: seg_count = 4, 4 x u32 offsets
    payload.extend_from_slice(&4u32.to_le_bytes());
    let seg_offs_pos = payload.len();
    payload.extend_from_slice(&[0u8; 16]);

    let emit_seg = |payload: &mut Vec<u8>, seg_off: u64, starts: &[u16]| -> u32 {
        let rel = payload.len() as u32 - starts_offset;
        let size = (22 + starts.len() * 2) as u32;
        payload.extend_from_slice(&size.to_le_bytes());
        payload.extend_from_slice(&0x1000u16.to_le_bytes()); // 4 KiB pages
        payload.extend_from_slice(&DYLD_CHAINED_PTR_64_OFFSET.to_le_bytes());
        payload.extend_from_slice(&seg_off.to_le_bytes());
        payload.extend_from_slice(&0u32.to_le_bytes()); // max_valid_pointer
        payload.extend_from_slice(&(starts.len() as u16).to_le_bytes());
        for &s in starts {
            payload.extend_from_slice(&s.to_le_bytes());
        }
        while !payload.len().is_multiple_of(4) {
            payload.push(0);
        }
        rel
    };

    let rel1 = emit_seg(&mut payload, seg1_offset, seg1_starts);
    let rel2 = emit_seg(&mut payload, seg2_offset, seg2_starts);
    payload[seg_offs_pos + 4..seg_offs_pos + 8].copy_from_slice(&rel1.to_le_bytes());
    payload[seg_offs_pos + 8..seg_offs_pos + 12].copy_from_slice(&rel2.to_le_bytes());

    let imports_offset = payload.len() as u32;
    let mut syms = vec![0u8]; // offset 0 empty
    for &(ord, weak, name) in imports {
        let name_off = syms.len() as u32;
        syms.extend_from_slice(name.as_bytes());
        syms.push(0);
        let word: u32 = u32::from(ord) | (u32::from(weak) << 8) | (name_off << 9);
        payload.extend_from_slice(&word.to_le_bytes());
    }
    let symbols_offset = payload.len() as u32;
    payload.extend_from_slice(&syms);

    // Fill header.
    let hdr = [
        0u32, // fixups_version
        starts_offset,
        imports_offset,
        symbols_offset,
        imports.len() as u32,
        DYLD_CHAINED_IMPORT,
        0u32, // symbols_format
    ];
    for (i, v) in hdr.into_iter().enumerate() {
        payload[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    payload
}

#[test]
fn large_262_mib_framework_loads_without_reading_text_payload() {
    // Construct a 292 MiB framework dylib modeled on Google Chrome for Testing:
    //   __TEXT:       262 MiB at 0..262 MiB (FORBIDDEN to read past first 4 KiB!)
    //   __DATA_CONST:  16 MiB at 262..278 MiB (SG_READ_ONLY, 4096 pages, only 2 pages have fixups)
    //   __DATA:        14 MiB VM (4 MiB file + 10 MiB BSS) at 278..282 MiB (1024 file pages, only 1 page has fixups)
    //   __LINKEDIT:     1 MiB at 282..283 MiB
    const TEXT_SIZE: u64 = 262 << 20;
    const DATA_CONST_SIZE: u64 = 16 << 20;
    const DATA_FILE_SIZE: u64 = 4 << 20;
    const DATA_VM_SIZE: u64 = 14 << 20;
    const LINKEDIT_OFF: u64 = TEXT_SIZE + DATA_CONST_SIZE + DATA_FILE_SIZE; // 282 MiB
    const LINKEDIT_SIZE: u64 = 1 << 20;
    const FRAMEWORK_LEN: u64 = LINKEDIT_OFF + LINKEDIT_SIZE; // 283 MiB

    // __DATA_CONST: 4096 pages, fixups only on page 0 and page 4095.
    let mut dc_starts = vec![DYLD_CHAINED_PTR_START_NONE; (DATA_CONST_SIZE / 4096) as usize];
    dc_starts[0] = 0;
    dc_starts[4095] = 16;

    // __DATA: 1024 file pages, fixup only on page 500.
    let mut data_starts = vec![DYLD_CHAINED_PTR_START_NONE; (DATA_FILE_SIZE / 4096) as usize];
    data_starts[500] = 8;

    let chained_payload = build_chained_payload(
        TEXT_SIZE,
        &dc_starts,
        TEXT_SIZE + DATA_CONST_SIZE,
        &data_starts,
        &[(1, false, "_sys_fn"), (1, true, "_missing_weak")],
    );
    let export_trie = single_export_trie("_ChromeMain", 0x1234_5000);

    let chained_off = LINKEDIT_OFF as u32;
    let chained_size = chained_payload.len() as u32;
    let exports_off = (LINKEDIT_OFF as u32 + chained_size + 15) & !15;
    let exports_size = export_trie.len() as u32;

    let fw_headers = HeaderBuilder::new(MH_DYLIB, MH_TWOLEVEL | MH_DYLDLINK)
        .segment("__TEXT", 0, TEXT_SIZE, 0, TEXT_SIZE, VM_PROT_READ | VM_PROT_EXECUTE, 0)
        .segment(
            "__DATA_CONST",
            TEXT_SIZE,
            DATA_CONST_SIZE,
            TEXT_SIZE,
            DATA_CONST_SIZE,
            VM_PROT_READ | VM_PROT_WRITE,
            SG_READ_ONLY,
        )
        .segment(
            "__DATA",
            TEXT_SIZE + DATA_CONST_SIZE,
            DATA_VM_SIZE,
            TEXT_SIZE + DATA_CONST_SIZE,
            DATA_FILE_SIZE,
            VM_PROT_READ | VM_PROT_WRITE,
            0,
        )
        .segment(
            "__LINKEDIT",
            TEXT_SIZE + DATA_CONST_SIZE + DATA_VM_SIZE,
            LINKEDIT_SIZE,
            LINKEDIT_OFF,
            LINKEDIT_SIZE,
            VM_PROT_READ,
            0,
        )
        .dylib(LC_ID_DYLIB, "@executable_path/../Frameworks/BigChrome.framework/Versions/A/BigChrome")
        .dylib(LC_LOAD_DYLIB, "/usr/lib/libSystem.B.dylib")
        .linkedit(LC_DYLD_CHAINED_FIXUPS, chained_off, chained_size)
        .linkedit(LC_DYLD_EXPORTS_TRIE, exports_off, exports_size)
        .build();

    // Populate ONLY the 3 pages that actually have chained fixups!
    // __DATA_CONST page 0: slot 0 = bind(0: _sys_fn, addend=4, next=2 strides=8B), slot 8 = bind(1: _missing_weak, next=0)
    let mut dc_page0 = vec![0u8; 4096];
    dc_page0[0..8].copy_from_slice(&ptr64_bind(0, 4, 2).to_le_bytes());
    dc_page0[8..16].copy_from_slice(&ptr64_bind(1, 0, 0).to_le_bytes());
    // __DATA_CONST page 4095: slot 16 = rebase(0x2000, next=0)
    let mut dc_page_last = vec![0u8; 4096];
    dc_page_last[16..24].copy_from_slice(&ptr64_rebase(0x2000, 0).to_le_bytes());
    // __DATA page 500: slot 8 = rebase(0x1234_5000, next=0)
    let mut data_page500 = vec![0u8; 4096];
    data_page500[8..16].copy_from_slice(&ptr64_rebase(0x1234_5000, 0).to_le_bytes());

    let framework = SparseFile::new(FRAMEWORK_LEN)
        .with_region(0, fw_headers)
        .with_region(TEXT_SIZE, dc_page0)
        .with_region(TEXT_SIZE + 4095 * 4096, dc_page_last)
        .with_region(TEXT_SIZE + DATA_CONST_SIZE + 500 * 4096, data_page500)
        .with_region(u64::from(chained_off), chained_payload)
        .with_region(u64::from(exports_off), export_trie)
        // Reading ANY byte of the 262 MiB __TEXT payload past page 0 panics!
        .forbid(4096..TEXT_SIZE);

    // Small libSystem exporting _sys_fn at 0x200.
    let sys_exports = single_export_trie("_sys_fn", 0x200);
    let sys_hdr = HeaderBuilder::new(MH_DYLIB, MH_TWOLEVEL | MH_DYLDLINK)
        .segment("__TEXT", 0, 4096, 0, 4096, VM_PROT_READ | VM_PROT_EXECUTE, 0)
        .segment("__LINKEDIT", 4096, 4096, 4096, 4096, VM_PROT_READ, 0)
        .dylib(LC_ID_DYLIB, "/usr/lib/libSystem.B.dylib")
        .linkedit(LC_DYLD_EXPORTS_TRIE, 4096, sys_exports.len() as u32)
        .build();
    let libsystem = SparseFile::new(8192).with_region(0, sys_hdr).with_region(4096, sys_exports);

    // Small main executable linking BigChrome via @executable_path.
    let exe_hdr = HeaderBuilder::new(MH_EXECUTE, MH_TWOLEVEL | MH_DYLDLINK | MH_PIE)
        .segment("__PAGEZERO", 0, 0x1_0000_0000, 0, 0, 0, 0)
        .segment("__TEXT", 0x1_0000_0000, 4096, 0, 4096, VM_PROT_READ | VM_PROT_EXECUTE, 0)
        .dylinker("/usr/lib/dyld")
        .dylib(LC_LOAD_DYLIB, "@executable_path/../Frameworks/BigChrome.framework/Versions/A/BigChrome")
        .main_cmd(0x400)
        .build();
    let exe = SparseFile::new(4096).with_region(0, exe_hdr);

    let mut fs = SparseFs(BTreeMap::new());
    fs.0.insert("/Applications/App.app/Contents/MacOS/App".into(), exe);
    fs.0.insert("/Applications/App.app/Contents/Frameworks/BigChrome.framework/Versions/A/BigChrome".into(), framework);
    fs.0.insert("/usr/lib/libSystem.B.dylib".into(), libsystem);

    let program = link(&mut fs, "/Applications/App.app/Contents/MacOS/App", &Options::X86_64).unwrap();
    assert_eq!(program.images.len(), 3);
    let fw = &program.images[1];
    let sys = &program.images[2];

    // Heap metadata footprint for the 283 MiB framework is tiny (< 32 KiB!).
    assert!(fw.metadata_heap_bytes() < 32 * 1024, "metadata heap too large: {} bytes", fw.metadata_heap_bytes());
    // Lookup exported symbol from the 283 MiB framework.
    assert_eq!(program.lookup(1, b"_ChromeMain").unwrap(), Some(fw.base + 0x1234_5000));

    // Verify segment plans!
    let text_plan = fw.segments[0].plan(4096);
    assert_eq!(
        text_plan,
        SegmentPlan {
            file: Some(FileMapping { addr: fw.base, len: TEXT_SIZE, offset: 0, limit: TEXT_SIZE }),
            zero: None,
            load_prot: Prot { read: true, write: false, execute: true },
            final_prot: Prot { read: true, write: false, execute: true },
        }
    );
    let dc_plan = fw.segments[1].plan(4096);
    assert_eq!(dc_plan.load_prot, Prot { read: true, write: true, execute: false });
    assert_eq!(dc_plan.final_prot, Prot { read: true, write: false, execute: false });
    assert_eq!(dc_plan.zero, None);

    let data_plan = fw.segments[2].plan(4096);
    assert_eq!(
        data_plan.file,
        Some(FileMapping {
            addr: fw.base + TEXT_SIZE + DATA_CONST_SIZE,
            len: DATA_FILE_SIZE,
            offset: TEXT_SIZE + DATA_CONST_SIZE,
            limit: TEXT_SIZE + DATA_CONST_SIZE + DATA_FILE_SIZE,
        })
    );
    assert_eq!(
        data_plan.zero,
        Some(ZeroMapping { addr: fw.base + TEXT_SIZE + DATA_CONST_SIZE + DATA_FILE_SIZE, len: 10 << 20 })
    );
    assert_eq!(data_plan.load_prot, data_plan.final_prot);

    // Apply fixups with batched writes: should emit EXACTLY 3 page writes!
    let mut batched_writes: Vec<(u64, Vec<u8>)> = Vec::new();
    program.apply_fixups(&mut |addr, bytes| batched_writes.push((addr, bytes.to_vec()))).unwrap();
    assert_eq!(batched_writes.len(), 3, "only the 3 pages with fixups should be written");

    let read_u64_from_writes = |addr: u64| -> u64 {
        for (base, bytes) in &batched_writes {
            if addr >= *base && addr + 8 <= *base + bytes.len() as u64 {
                let off = (addr - *base) as usize;
                return u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
            }
        }
        panic!("address {addr:#x} not written");
    };
    assert_eq!(read_u64_from_writes(fw.base + TEXT_SIZE), sys.base + 0x200 + 4);
    assert_eq!(read_u64_from_writes(fw.base + TEXT_SIZE + 8), 0);
    assert_eq!(read_u64_from_writes(fw.base + TEXT_SIZE + 4095 * 4096 + 16), fw.base + 0x2000);
    assert_eq!(read_u64_from_writes(fw.base + TEXT_SIZE + DATA_CONST_SIZE + 500 * 4096 + 8), fw.base + 0x1234_5000);

    // Total bytes read from the 283 MiB framework across link() + apply_fixups():
    // header (<= 4 KiB) + chained payload (~11 KiB) + export trie (~20 B) + 3 dirty pages (12 KiB) < 32 KiB!
    assert!(fw.file.bytes_read() < 32 * 1024, "read too much of 283 MiB file: {} bytes", fw.file.bytes_read());
}

#[test]
fn segment_plan_handles_partial_pages_bss_and_arm64_guests() {
    // 1. Partial final file page + BSS tail.
    let seg = Segment {
        name: "__DATA".into(),
        addr: 0x10_0000,
        mem_size: 0x5000,
        file_offset: 0x2000,
        file_size: 0x1500,
        prot: Prot { read: true, write: true, execute: false },
        read_only_after_fixups: false,
    };
    assert_eq!(
        seg.plan(4096),
        SegmentPlan {
            file: Some(FileMapping { addr: 0x10_0000, len: 0x2000, offset: 0x2000, limit: 0x3500 }),
            zero: Some(ZeroMapping { addr: 0x10_2000, len: 0x3000 }),
            load_prot: Prot { read: true, write: true, execute: false },
            final_prot: Prot { read: true, write: true, execute: false },
        }
    );

    // 2. Pure zero-fill segment (file_size == 0).
    let zero_seg = Segment {
        name: "__BSS".into(),
        addr: 0x20_0000,
        mem_size: 0x4000,
        file_offset: 0,
        file_size: 0,
        prot: Prot { read: true, write: true, execute: false },
        read_only_after_fixups: false,
    };
    assert_eq!(
        zero_seg.plan(4096),
        SegmentPlan {
            file: None,
            zero: Some(ZeroMapping { addr: 0x20_0000, len: 0x4000 }),
            load_prot: Prot { read: true, write: true, execute: false },
            final_prot: Prot { read: true, write: true, execute: false },
        }
    );

    // 3. RWX segment: rw- during fixups, rwx after.
    let rwx_seg = Segment {
        name: "__JIT".into(),
        addr: 0x30_0000,
        mem_size: 0x1000,
        file_offset: 0x4000,
        file_size: 0x1000,
        prot: Prot { read: true, write: true, execute: true },
        read_only_after_fixups: false,
    };
    let rwx_plan = rwx_seg.plan(4096);
    assert_eq!(rwx_plan.load_prot, Prot { read: true, write: true, execute: false });
    assert_eq!(rwx_plan.final_prot, Prot { read: true, write: true, execute: true });

    // 4. Arm64 16 KiB segment planned on 4 KiB kernel pages: file_size = 4096,
    //    mem_size = 16384 -> 4 KiB file-backed + 12 KiB demand-zero tail.
    let a64_seg = Segment {
        name: "__TEXT".into(),
        addr: 0x1_0000_0000,
        mem_size: 16384,
        file_offset: 0,
        file_size: 4096,
        prot: Prot { read: true, write: false, execute: true },
        read_only_after_fixups: false,
    };
    assert_eq!(
        a64_seg.plan(4096),
        SegmentPlan {
            file: Some(FileMapping { addr: 0x1_0000_0000, len: 4096, offset: 0, limit: 4096 }),
            zero: Some(ZeroMapping { addr: 0x1_0000_1000, len: 12288 }),
            load_prot: Prot { read: true, write: false, execute: true },
            final_prot: Prot { read: true, write: false, execute: true },
        }
    );
}

#[test]
fn apply_fixups_matches_word_fixups_on_all_fixtures() {
    fn fixture_bytes(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }
    struct MemFs(BTreeMap<String, Vec<u8>>);
    impl FileSystem for MemFs {
        type File = Vec<u8>;
        fn open(&mut self, path: &str) -> Option<Vec<u8>> {
            self.0.get(path).cloned()
        }
    }
    fn init_mem(p: &Program<Vec<u8>>) -> BTreeMap<u64, u8> {
        let mut m = BTreeMap::new();
        for im in &p.images {
            for s in &im.segments {
                for k in 0..s.mem_size {
                    let b = if k < s.file_size { im.file[(s.file_offset + k) as usize] } else { 0 };
                    m.insert(s.addr + k, b);
                }
            }
        }
        m
    }

    let cases = [
        ("hello_x64", "libgreet_x64.dylib", "libSystem_x64.dylib", Options::X86_64),
        (
            "hello_x64",
            "libgreet_x64.dylib",
            "libSystem_x64.dylib",
            Options { program_base: Some(0x2_0000_0000), ..Options::X86_64 },
        ),
        ("helloc_x64", "libgreetc_x64.dylib", "libSystemc_x64.dylib", Options::X86_64),
        ("hello_a64", "libgreet_a64.dylib", "libSystem_a64.dylib", Options::ARM64),
    ];

    for (exe, lib, sys, opts) in cases {
        let lib_name = if lib.contains("greetc") { "libgreetc.dylib" } else { "libgreet.dylib" };
        let mut fs = MemFs(BTreeMap::new());
        fs.0.insert("/bin/prog".into(), fixture_bytes(exe));
        fs.0.insert(format!("/usr/lib/poly-dyld-test/{lib_name}"), fixture_bytes(lib));
        fs.0.insert("/usr/lib/libSystem.B.dylib".into(), fixture_bytes(sys));

        let p = link(&mut fs, "/bin/prog", &opts).unwrap();
        let mut word_mem = init_mem(&p);
        let mut word_calls = 0usize;
        p.fixups(&mut |addr, val| {
            word_calls += 1;
            for (k, b) in val.to_le_bytes().into_iter().enumerate() {
                *word_mem.get_mut(&(addr + k as u64)).unwrap() = b;
            }
        })
        .unwrap();

        let mut batch_mem = init_mem(&p);
        let mut batch_calls = 0usize;
        p.apply_fixups(&mut |addr, bytes| {
            batch_calls += 1;
            for (k, &b) in bytes.iter().enumerate() {
                *batch_mem.get_mut(&(addr + k as u64)).unwrap() = b;
            }
        })
        .unwrap();

        assert_eq!(batch_mem, word_mem, "{exe}: batched apply_fixups diverged from fixups");
        assert!(batch_calls <= word_calls, "{exe}: batched writes ({batch_calls}) > word writes ({word_calls})");
    }
}

#[test]
fn bundle_symlinks_resolve_executable_path_loader_path_and_deduplicate() {
    // /bin/chrome-mac -> /Applications/App.app/Contents/MacOS/App
    // App loads:
    //   1) @executable_path/../Frameworks/Foo.framework/Foo
    //        (symlink -> .../Foo.framework/Versions/A/Foo)
    //   2) @executable_path/../Frameworks/Foo.framework/Versions/Current/Foo
    //        (second symlink to the SAME .../Foo.framework/Versions/A/Foo)
    // Foo loads:
    //   @loader_path/Libraries/libbar.dylib
    //        (must resolve relative to Versions/A/, NOT Foo.framework/!)
    let bar_hdr = HeaderBuilder::new(MH_DYLIB, MH_TWOLEVEL | MH_DYLDLINK)
        .segment("__TEXT", 0, 4096, 0, 4096, VM_PROT_READ | VM_PROT_EXECUTE, 0)
        .dylib(LC_ID_DYLIB, "@loader_path/Libraries/libbar.dylib")
        .build();
    let bar = SparseFile::new(4096).with_region(0, bar_hdr);

    let foo_hdr = HeaderBuilder::new(MH_DYLIB, MH_TWOLEVEL | MH_DYLDLINK)
        .segment("__TEXT", 0, 4096, 0, 4096, VM_PROT_READ | VM_PROT_EXECUTE, 0)
        // Intentionally omit LC_ID_DYLIB so deduplication relies on canonical_path!
        .dylib(LC_LOAD_DYLIB, "@loader_path/Libraries/libbar.dylib")
        .build();
    let foo_real = "/Applications/App.app/Contents/Frameworks/Foo.framework/Versions/A/Foo";
    let mut foo_link1 = SparseFile::new(4096).with_region(0, foo_hdr.clone());
    foo_link1.canonical = Some(foo_real.into());
    let mut foo_link2 = SparseFile::new(4096).with_region(0, foo_hdr);
    foo_link2.canonical = Some(foo_real.into());

    let exe_hdr = HeaderBuilder::new(MH_EXECUTE, MH_TWOLEVEL | MH_DYLDLINK | MH_PIE)
        .segment("__PAGEZERO", 0, 0x1_0000_0000, 0, 0, 0, 0)
        .segment("__TEXT", 0x1_0000_0000, 4096, 0, 4096, VM_PROT_READ | VM_PROT_EXECUTE, 0)
        .dylinker("/usr/lib/dyld")
        .dylib(LC_LOAD_DYLIB, "@executable_path/../Frameworks/Foo.framework/Foo")
        .dylib(LC_LOAD_DYLIB, "@executable_path/../Frameworks/Foo.framework/Versions/Current/Foo")
        .main_cmd(0x400)
        .build();
    let mut exe = SparseFile::new(4096).with_region(0, exe_hdr);
    exe.canonical = Some("/Applications/App.app/Contents/MacOS/App".into());

    let mut fs = SparseFs(BTreeMap::new());
    fs.0.insert("/bin/chrome-mac".into(), exe);
    fs.0.insert("/Applications/App.app/Contents/Frameworks/Foo.framework/Foo".into(), foo_link1);
    fs.0.insert("/Applications/App.app/Contents/Frameworks/Foo.framework/Versions/Current/Foo".into(), foo_link2);
    fs.0.insert(
        "/Applications/App.app/Contents/Frameworks/Foo.framework/Versions/A/Libraries/libbar.dylib".into(),
        bar,
    );

    let p = link(&mut fs, "/bin/chrome-mac", &Options::X86_64).unwrap();
    // Executable + Foo (deduplicated!) + libbar = 3 images, not 4.
    assert_eq!(p.images.len(), 3);
    assert_eq!(p.images[0].path, "/Applications/App.app/Contents/MacOS/App");
    assert_eq!(p.images[1].path, foo_real);
    assert_eq!(
        p.images[2].path,
        "/Applications/App.app/Contents/Frameworks/Foo.framework/Versions/A/Libraries/libbar.dylib"
    );
    // Both dependencies of the executable point to the SAME Foo image.
    assert_eq!(p.images[0].deps, [Some(1), Some(1)]);
}
