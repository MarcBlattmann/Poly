//! Loading a program and its libraries: where each image goes, which
//! library each dependency is, what each symbol resolves to, and the
//! fixups, initializers and thread-local variables of every image.
//!
//! Files are accessed through [`File`] (random-access range reads) rather than
//! copied whole into memory: [`link`] reads only the fat/Mach-O headers, load
//! commands, and the `__LINKEDIT` export and fixup metadata, leaving segment
//! payloads (`__TEXT`, `__DATA`, `__LINKEDIT`) on disk for file-backed
//! demand-paged mappings ([`Segment::plan`]).

use crate::error::{Error, Result};
use crate::path::{self, Loader};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;
use poly_macho::{
    BIND_SPECIAL_DYLIB_FLAT_LOOKUP, BIND_SPECIAL_DYLIB_MAIN_EXECUTABLE, BIND_SPECIAL_DYLIB_SELF,
    BIND_SPECIAL_DYLIB_WEAK_LOOKUP, BIND_SYMBOL_FLAGS_NON_WEAK_DEFINITION, BIND_TYPE_POINTER, ChainedMetadata, CpuKind,
    DyldInfo, DyldInfoCommand, DylibKind, ExportKind, ExportTarget, Exports, FileType, FixupKind, Header, MachO,
    REBASE_TYPE_POINTER, S_INIT_FUNC_OFFSETS, S_MOD_INIT_FUNC_POINTERS, S_THREAD_LOCAL_REGULAR,
    S_THREAD_LOCAL_VARIABLES, S_THREAD_LOCAL_ZEROFILL, SG_READ_ONLY, SegmentInfo, StartsInSegment,
};

/// The most images one program may load.
pub const MAX_IMAGES: usize = 1024;
/// How deep re-exports may nest when looking a symbol up.
const MAX_REEXPORT_DEPTH: usize = 32;
/// Initial bytes read to detect universal vs. thin files and parse headers.
/// Always covers `poly_macho::MAX_FAT_HEADER_SIZE` (2056 bytes) and typical
/// Mach-O load commands in one read.
const PROBE_SIZE: usize = 4096;
/// Upper bound on `MACH_HEADER_64_SIZE + sizeofcmds` accepted for one image.
const MAX_HEADER_SIZE: u64 = 16 << 20;
/// Hardware page chunk size for batched fixup writes.
const WRITE_CHUNK: usize = 4096;
/// The install name of the system library, whose `_exit` ends a program
/// when its `main` returns.
pub const LIBSYSTEM: &str = "/usr/lib/libSystem.B.dylib";
/// The size of a thread-local variable descriptor: thunk, key, offset
/// (`<mach-o/loader.h>`, `S_THREAD_LOCAL_VARIABLES`).
pub const TLV_DESCRIPTOR_SIZE: u64 = 24;

/// A Mach-O file opened by a [`FileSystem`]: random-access range reads so the
/// loader never needs to buffer a 262 MiB binary on the heap.
pub trait File {
    /// Total length of the file in bytes.
    fn len(&self) -> u64;

    /// Whether the file is empty.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Read bytes starting at `offset` into `buf`. Returns how many bytes
    /// were read (`0` at or past EOF), or `None` on I/O error.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Option<usize>;

    /// Canonical path after resolving symlinks (for example, macOS `.framework`
    /// bundle symlinks), if known. Used for `@executable_path`, `@loader_path`,
    /// and deduplicating multiple symlinks to the same library.
    fn canonical_path(&self) -> Option<&str> {
        None
    }
}

fn slice_read_at(bytes: &[u8], offset: u64, buf: &mut [u8]) -> Option<usize> {
    let start = usize::try_from(offset).map_or(bytes.len(), |o| o.min(bytes.len()));
    let n = buf.len().min(bytes.len() - start);
    buf[..n].copy_from_slice(&bytes[start..start + n]);
    Some(n)
}

impl File for Vec<u8> {
    fn len(&self) -> u64 {
        self.as_slice().len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Option<usize> {
        slice_read_at(self, offset, buf)
    }
}

impl File for &[u8] {
    fn len(&self) -> u64 {
        (*self).len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Option<usize> {
        slice_read_at(self, offset, buf)
    }
}

impl File for Box<[u8]> {
    fn len(&self) -> u64 {
        self.as_ref().len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Option<usize> {
        slice_read_at(self, offset, buf)
    }
}

impl File for Arc<[u8]> {
    fn len(&self) -> u64 {
        self.as_ref().len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Option<usize> {
        slice_read_at(self, offset, buf)
    }
}

/// Where the loader opens files from.
pub trait FileSystem {
    /// The random-access file handle returned by [`open`](Self::open).
    type File: File;

    /// Open the file at `path`, or `None` if it does not exist or cannot be
    /// opened.
    fn open(&mut self, path: &str) -> Option<Self::File>;
}

/// How to place a program.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// The CPU whose slice is loaded from universal files.
    pub cpu: CpuKind,
    /// The page size mappings are made with; segments must be aligned to it.
    pub page_size: u64,
    /// Where a position-independent program's Mach-O header goes; `None`
    /// keeps its preferred address.
    pub program_base: Option<u64>,
    /// The lowest address for libraries; each goes after the previous one,
    /// with an unmapped guard page between them.
    pub library_base: u64,
}

impl Options {
    /// x86-64 with 4 KiB pages, the program at its preferred address and
    /// libraries from 32 GiB on (above the 4 GiB `__PAGEZERO` and the usual
    /// program address).
    pub const X86_64: Options =
        Options { cpu: CpuKind::X86_64, page_size: 4096, program_base: None, library_base: 0x8_0000_0000 };

    /// arm64 with Apple silicon's 16 KiB pages, the program at its preferred
    /// address and libraries from 32 GiB on: what the arm64 translator runs
    /// (ADR 0257).
    pub const ARM64: Options =
        Options { cpu: CpuKind::Arm64, page_size: 16384, program_base: None, library_base: 0x8_0000_0000 };
}

/// Memory protection of a segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prot {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

/// The file-backed prefix of a mapped segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileMapping {
    /// Page-aligned virtual address where the mapping starts.
    pub addr: u64,
    /// Page-aligned length of the file-backed mapping (`>= file_size`).
    pub len: u64,
    /// Page-aligned byte offset in the file where mapping begins.
    pub offset: u64,
    /// File offset limit (`offset + file_size`): bytes at or past this offset
    /// in the final page read as zero.
    pub limit: u64,
}

/// The zero-fill anonymous tail of a mapped segment (BSS past the last
/// file-backed page).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZeroMapping {
    /// Page-aligned virtual address where the anonymous tail starts.
    pub addr: u64,
    /// Page-aligned length of the anonymous tail.
    pub len: u64,
}

/// How one [`Segment`] maps into a process's address space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentPlan {
    /// File-backed demand-paged portion, if `file_size > 0`.
    pub file: Option<FileMapping>,
    /// Zero-fill anonymous tail past the file-backed pages, if any.
    pub zero: Option<ZeroMapping>,
    /// Protection while fixups and TLV descriptor writes run.
    pub load_prot: Prot,
    /// Final protection once fixups are complete.
    pub final_prot: Prot,
}

/// One segment of a placed image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    /// The segment name (`__TEXT`).
    pub name: String,
    /// Where it starts in memory (page aligned).
    pub addr: u64,
    /// Its size in memory, rounded up to whole pages.
    pub mem_size: u64,
    /// The offset of its bytes in the file (the whole file, a universal
    /// file's slice offset included; page aligned).
    pub file_offset: u64,
    /// How many bytes come from the file; the rest is zero.
    pub file_size: u64,
    /// The protection to run with (`initprot`).
    pub prot: Prot,
    /// `SG_READ_ONLY`: writable while fixups are applied, read-only after.
    pub read_only_after_fixups: bool,
}

impl Segment {
    /// Plan the file-backed and zero-fill mappings and protections for this
    /// segment using `page_size` (must be a non-zero power of two).
    ///
    /// - Read-only segments without `SG_READ_ONLY` (`__TEXT`, `__LINKEDIT`)
    ///   have `load_prot == final_prot` and need no `mprotect` after fixups.
    /// - Writable or `SG_READ_ONLY` segments (`__DATA`, `__DATA_CONST`) start
    ///   as `rw-` so fixups materialize only the pages they actually patch;
    ///   `SG_READ_ONLY` segments transition to `r--` afterwards.
    /// - Any partial final page of file bytes is truncated at `limit` so its
    ///   tail reads as zero, and any remaining pages up to `mem_size` are a
    ///   demand-zero anonymous mapping.
    pub fn plan(&self, page_size: u64) -> SegmentPlan {
        let final_prot = Prot {
            read: self.prot.read,
            write: self.prot.write && !self.read_only_after_fixups,
            execute: self.prot.execute,
        };
        let load_prot = if self.prot.write || self.read_only_after_fixups {
            Prot { read: true, write: true, execute: false }
        } else {
            final_prot
        };
        let file_bytes = self.file_size.min(self.mem_size);
        let file_mapped = if file_bytes == 0 { 0 } else { page_up(file_bytes, page_size).min(self.mem_size) };
        let file = (file_mapped > 0).then(|| FileMapping {
            addr: self.addr,
            len: file_mapped,
            offset: self.file_offset,
            limit: self.file_offset.saturating_add(file_bytes),
        });
        let zero_len = self.mem_size.saturating_sub(file_mapped);
        let zero = (zero_len > 0).then(|| ZeroMapping { addr: self.addr.saturating_add(file_mapped), len: zero_len });
        SegmentPlan { file, zero, load_prot, final_prot }
    }
}

/// The thread-local variables of an image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tlv {
    /// Where the template starts (the first thread-local data or zero fill
    /// section).
    pub template: u64,
    /// How many bytes of the template are initial values (the rest of a
    /// block is zero).
    pub init_size: u64,
    /// The size of one thread's block.
    pub size: u64,
    /// The alignment a block needs.
    pub align: u64,
    /// The address of every descriptor (`S_THREAD_LOCAL_VARIABLES`).
    pub descriptors: Vec<u64>,
}

/// The `__LINKEDIT` fixup tables kept in memory for an image (typically a few
/// KiB to ~1 MiB even for a 262 MiB framework).
#[derive(Clone, Debug)]
enum FixupMeta {
    None,
    Chained(Vec<u8>),
    Classic { command: DyldInfoCommand, rebase: Vec<u8>, bind: Vec<u8>, weak_bind: Vec<u8>, lazy_bind: Vec<u8> },
}

impl FixupMeta {
    fn heap_bytes(&self) -> usize {
        match self {
            FixupMeta::None => 0,
            FixupMeta::Chained(v) => v.len(),
            FixupMeta::Classic { rebase, bind, weak_bind, lazy_bind, .. } => {
                rebase.len() + bind.len() + weak_bind.len() + lazy_bind.len()
            }
        }
    }
}

/// A placed image: the program or a library.
#[derive(Clone, Debug)]
pub struct Image<F = Vec<u8>> {
    /// The path it was loaded from (canonicalized if the file reported one).
    pub path: String,
    /// Its install name (`LC_ID_DYLIB`), for a library.
    pub install_name: Option<String>,
    /// The backing file handle (kept for file-backed segment mappings and
    /// page-by-page fixup reads).
    pub file: F,
    /// The thin slice of `file` loaded, in bytes.
    pub slice: Range<u64>,
    /// The thin slice's Mach-O header and load commands (`32 + sizeofcmds`).
    pub headers: Vec<u8>,
    /// Where its Mach-O header is in memory.
    pub base: u64,
    /// What was added to its link-time addresses.
    pub slide: u64,
    /// Its segments, `__PAGEZERO` and empty ones left out.
    pub segments: Vec<Segment>,
    /// The image of each dependency, by library ordinal - 1 (`None`: a weak
    /// library that is not there).
    pub deps: Vec<Option<usize>>,
    /// The images it re-exports (`LC_REEXPORT_DYLIB`).
    pub reexports: Vec<usize>,
    /// Its run paths, as written.
    pub rpaths: Vec<String>,
    /// Whether it binds with the two-level namespace (`MH_TWOLEVEL`).
    pub two_level: bool,
    /// The image that loaded it first (`None` for the program).
    pub parent: Option<usize>,
    /// Its initializers, in the order to call them.
    pub initializers: Vec<u64>,
    /// Its thread-local variables.
    pub tlv: Option<Tlv>,
    /// Segment table in file order (indexed by fixup segment ordinals).
    segment_table: Vec<SegmentInfo>,
    /// Dependency install names in ordinal order (for diagnostics).
    dylib_names: Vec<String>,
    /// Whether each dependency in ordinal order is `LC_LOAD_UPWARD_DYLIB`.
    upward_deps: Vec<bool>,
    /// Export trie bytes from `__LINKEDIT` (`LC_DYLD_EXPORTS_TRIE` or
    /// `LC_DYLD_INFO`), empty if the image exports no symbols.
    exports: Vec<u8>,
    /// Chained fixups payload or classic `LC_DYLD_INFO` streams.
    fixup_meta: FixupMeta,
}

impl<F> Image<F> {
    /// The parsed thin slice header and load commands, validated against the
    /// thin slice length. Boxed so the segment table stays off small kernel
    /// stacks.
    pub fn macho(&self) -> Result<Box<MachO<'_>>> {
        let slice_len = self.slice.end - self.slice.start;
        parse_prefix_boxed(&self.headers, slice_len).map_err(|error| Error::Macho { path: self.path.clone(), error })
    }

    /// Total heap bytes held in Mach-O metadata buffers for this image
    /// (headers, export trie, and fixup tables — excluding segment payloads).
    pub fn metadata_heap_bytes(&self) -> usize {
        self.headers.len() + self.exports.len() + self.fixup_meta.heap_bytes()
    }

    /// The memory the image occupies.
    pub fn range(&self) -> Range<u64> {
        let start = self.segments.iter().map(|s| s.addr).min().unwrap_or(self.base);
        let end = self.segments.iter().map(|s| s.addr + s.mem_size).max().unwrap_or(self.base);
        start..end
    }

    fn display_name(&self) -> String {
        self.install_name.clone().unwrap_or_else(|| self.path.clone())
    }
}

/// Where a program starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// `LC_MAIN`: dyld's start code calls `main(argc, argv, envp, apple)`
    /// at `addr` and exits with its result.
    Main { addr: u64, stack_size: u64 },
    /// `LC_UNIXTHREAD`: the thread starts at `pc` with the stack pointer at
    /// `argc` (`sp`: the stack the file asks for, 0 for the default).
    Thread { pc: u64, sp: u64 },
}

/// Result of dynamically loading a library (and its transitive dependencies)
/// into an already-linked [`Program`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DlopenResult {
    /// Index of the requested image in `Program::images`.
    pub root: usize,
    /// Range of newly added images in `Program::images` (empty if already loaded).
    pub new_images: Range<usize>,
    /// Initializer addresses for the newly loaded images, in dependency order.
    pub initializers: Vec<u64>,
}

/// A linked program: every image placed, every dependency found.
#[derive(Clone, Debug)]
pub struct Program<F = Vec<u8>> {
    /// The images in load order; the program is the first.
    pub images: Vec<Image<F>>,
    /// Where it starts.
    pub entry: Entry,
    /// Whether it asks for a dynamic linker (`LC_LOAD_DYLINKER`). A program
    /// without one and with `LC_UNIXTHREAD` is static: no dyld runs.
    pub dynamic: bool,
    /// The order to run initializers in: every image after the images it
    /// depends on, the program last.
    pub init_order: Vec<usize>,
    /// Next page-aligned address available for dynamically loaded libraries.
    pub next_lib: u64,
}

/// A symbol found in an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Found {
    addr: u64,
    weak: bool,
}

/// O(log N) lookup maps for already-loaded images during [`link`].
#[derive(Default)]
struct ImageIndex {
    by_install: BTreeMap<String, usize>,
    by_path: BTreeMap<String, usize>,
}

impl ImageIndex {
    fn record<F>(&mut self, idx: usize, requested: &str, image: &Image<F>) {
        self.by_path.insert(requested.to_string(), idx);
        self.by_path.insert(image.path.clone(), idx);
        if let Some(id) = &image.install_name {
            self.by_install.entry(id.clone()).or_insert(idx);
        }
    }
}

/// Open the program at `path` and every library it needs, place them, and
/// work out their initializers and thread-local variables without buffering
/// full segment payloads on the heap. Nothing is written: [`Program::fixups`]
/// and [`Program::apply_fixups`] say what to write once the segments are
/// mapped.
pub fn link<FS: FileSystem + ?Sized>(fs: &mut FS, path: &str, opts: &Options) -> Result<Program<FS::File>> {
    let file = fs.open(path).ok_or_else(|| Error::LibraryNotFound { name: path.to_string(), from: "exec".into() })?;
    let exe_path = file.canonical_path().map(path::normalize).unwrap_or_else(|| path::normalize(path));
    let mut images = Vec::new();
    let mut index = ImageIndex::default();
    let program = open_image(&exe_path, file, None, opts)?;
    {
        let m = program.macho()?;
        if m.header().file_type() != FileType::Execute {
            return Err(Error::WrongFileType { path: exe_path });
        }
    }
    index.record(0, path, &program);
    images.push(program);
    place_program(&mut images[0], opts)?;
    let mut next_lib = page_up(opts.library_base, opts.page_size);

    // Breadth first: each image's dependencies in load command order.
    let mut i = 0;
    while i < images.len() {
        let names: Vec<(String, DylibKind)> = {
            let m = images[i].macho()?;
            m.dylibs().map(|d| (d.name.to_string(), d.kind)).collect()
        };
        let mut deps = Vec::with_capacity(names.len());
        let mut reexports = Vec::new();
        for (name, kind) in names {
            let found = find_library(fs, &mut images, &mut index, i, &name, opts, &mut next_lib)?;
            match found {
                Some(t) => {
                    if kind == DylibKind::Reexport {
                        reexports.push(t);
                    }
                }
                None if kind == DylibKind::Weak => {}
                None => {
                    return Err(Error::LibraryNotFound { name, from: images[i].path.clone() });
                }
            }
            deps.push(found);
        }
        images[i].deps = deps;
        images[i].reexports = reexports;
        i += 1;
    }
    check_overlaps(&images)?;

    let (entry, dynamic) = {
        let m = images[0].macho()?;
        let e = m
            .entry()
            .map_err(|error| Error::Macho { path: images[0].path.clone(), error })?
            .ok_or_else(|| Error::NoEntry { path: images[0].path.clone() })?;
        let slide = images[0].slide;
        let entry = match e {
            poly_macho::Entry::Main { entryoff, stacksize, .. } => {
                Entry::Main { addr: images[0].base.wrapping_add(entryoff), stack_size: stacksize }
            }
            poly_macho::Entry::UnixThread { pc, sp } => {
                Entry::Thread { pc: pc.wrapping_add(slide), sp: if sp == 0 { 0 } else { sp.wrapping_add(slide) } }
            }
        };
        (entry, m.dylinker().is_some())
    };
    let init_order = init_order(&images);
    let mut program = Program { images, entry, dynamic, init_order, next_lib };
    for i in 0..program.images.len() {
        program.images[i].tlv = tlv_of(&program.images[i])?;
    }
    for i in 0..program.images.len() {
        program.images[i].initializers = program.initializers_of(i)?;
    }
    Ok(program)
}

/// Read only the header, load commands, and `__LINKEDIT` export/fixup tables
/// of one image (its CPU slice), not yet placed.
#[inline(never)]
fn open_image<F: File>(path: &str, file: F, parent: Option<usize>, opts: &Options) -> Result<Image<F>> {
    let macho_err = |error| Error::Macho { path: path.to_string(), error };
    let io_err = || Error::Io { path: path.to_string() };
    let file_len = file.len();
    let probe_len = usize::try_from(file_len).unwrap_or(PROBE_SIZE).min(PROBE_SIZE);
    let probe = read_exact(&file, 0, probe_len).ok_or_else(io_err)?;
    let slice = poly_macho::select_slice_range(&probe, file_len, opts.cpu).map_err(|e| match e {
        poly_macho::Error::NoMatchingArch => Error::WrongCpu { path: path.to_string() },
        e => macho_err(e),
    })?;
    let slice_len = slice.end - slice.start;

    // Header + load commands at the start of the thin slice.
    let mut headers = if slice.start == 0 {
        let mut h = probe;
        let cap = usize::try_from(slice_len).unwrap_or(h.len()).min(h.len());
        h.truncate(cap);
        h
    } else {
        let first_len = usize::try_from(slice_len).unwrap_or(PROBE_SIZE).min(PROBE_SIZE);
        read_exact(&file, slice.start, first_len).ok_or_else(io_err)?
    };
    let hdr = Header::parse(&headers).map_err(macho_err)?;
    let need = hdr.header_and_commands_size().ok_or_else(|| macho_err(poly_macho::Error::Truncated))?;
    if need > slice_len {
        return Err(macho_err(poly_macho::Error::Truncated));
    }
    if need > MAX_HEADER_SIZE {
        return Err(Error::BadLayout { path: path.to_string(), why: "load commands exceed limit" });
    }
    let need_usize = usize::try_from(need).map_err(|_| macho_err(poly_macho::Error::Truncated))?;
    if headers.len() >= need_usize {
        headers.truncate(need_usize);
    } else {
        let have = headers.len();
        headers.try_reserve_exact(need_usize - have).map_err(|_| io_err())?;
        headers.resize(need_usize, 0);
        let rest_off = slice.start.checked_add(have as u64).ok_or_else(io_err)?;
        if !read_exact_into(&file, rest_off, &mut headers[have..]) {
            return Err(io_err());
        }
    }

    let (
        two_level,
        install_name,
        rpaths,
        segment_table,
        dylib_names,
        upward_deps,
        exports_range,
        chained_range,
        dyld_cmd,
    ) = {
        let m = parse_prefix_boxed(&headers, slice_len).map_err(macho_err)?;
        let two_level = m.header().is_two_level();
        let install_name = m.dylib_id().map(|d| d.name.to_string());
        let rpaths = m.rpaths().map(ToString::to_string).collect();
        let segment_table = m.segment_table().to_vec();
        let mut dylib_names = Vec::new();
        let mut upward_deps = Vec::new();
        for d in m.dylibs() {
            dylib_names.push(d.name.to_string());
            upward_deps.push(d.kind == DylibKind::Upward);
        }
        let exports_range = m.exports_range().map_err(macho_err)?;
        let chained_range = m.chained_fixups_range().map_err(macho_err)?;
        let dyld_cmd = m.dyld_info_command();
        (
            two_level,
            install_name,
            rpaths,
            segment_table,
            dylib_names,
            upward_deps,
            exports_range,
            chained_range,
            dyld_cmd,
        )
    };

    let read_range = |r: Range<u64>| -> Result<Vec<u8>> {
        let len = usize::try_from(r.end - r.start).map_err(|_| io_err())?;
        let off = slice.start.checked_add(r.start).ok_or_else(io_err)?;
        read_exact(&file, off, len).ok_or_else(io_err)
    };
    let exports = match exports_range {
        Some(r) if !r.is_empty() => read_range(r)?,
        _ => Vec::new(),
    };
    let fixup_meta = if let Some(r) = chained_range {
        FixupMeta::Chained(read_range(r)?)
    } else if let Some(cmd) = dyld_cmd {
        let ranges = cmd.validate_ranges(slice_len).map_err(macho_err)?;
        let read_opt = |opt: Option<Range<u64>>| -> Result<Vec<u8>> {
            match opt {
                Some(r) => read_range(r),
                None => Ok(Vec::new()),
            }
        };
        FixupMeta::Classic {
            command: cmd,
            rebase: read_opt(ranges.rebase)?,
            bind: read_opt(ranges.bind)?,
            weak_bind: read_opt(ranges.weak_bind)?,
            lazy_bind: read_opt(ranges.lazy_bind)?,
        }
    } else {
        FixupMeta::None
    };

    Ok(Image {
        path: path.to_string(),
        install_name,
        file,
        slice,
        headers,
        base: 0,
        slide: 0,
        segments: Vec::new(),
        deps: Vec::new(),
        reexports: Vec::new(),
        rpaths,
        two_level,
        parent,
        initializers: Vec::new(),
        tlv: None,
        segment_table,
        dylib_names,
        upward_deps,
        exports,
        fixup_meta,
    })
}

fn page_up(x: u64, page: u64) -> u64 {
    x.checked_add(page - 1).map_or(!(page - 1), |v| v & !(page - 1))
}

/// Give `image` the slide `slide` and work out its segments.
fn place<F>(image: &mut Image<F>, slide: u64, opts: &Options) -> Result<()> {
    let bad = |why| Error::BadLayout { path: image.path.clone(), why };
    let m = image.macho()?;
    let base = m.header_segment().ok_or_else(|| bad("no segment maps the Mach-O header"))?.vmaddr;
    let mut segments = Vec::new();
    for s in m.segment_table() {
        if s.is_pagezero() || s.vmsize == 0 {
            continue;
        }
        let addr = s.vmaddr.wrapping_add(slide);
        let file_offset = s.fileoff.checked_add(image.slice.start).ok_or_else(|| bad("a segment file offset wraps"))?;
        if !addr.is_multiple_of(opts.page_size) || (s.filesize != 0 && !file_offset.is_multiple_of(opts.page_size)) {
            return Err(bad("a segment is not page aligned"));
        }
        let mem_size = page_up(s.vmsize, opts.page_size);
        if addr.checked_add(mem_size).is_none_or(|end| end > 1 << 47) {
            return Err(bad("a segment does not fit the user address space"));
        }
        let name = core::str::from_utf8(s.name()).unwrap_or("?").to_string();
        segments.push(Segment {
            name,
            addr,
            mem_size,
            file_offset,
            file_size: s.filesize,
            prot: Prot { read: s.initprot.read(), write: s.initprot.write(), execute: s.initprot.execute() },
            read_only_after_fixups: s.flags & SG_READ_ONLY != 0,
        });
    }
    drop(m);
    image.base = base.wrapping_add(slide);
    image.slide = slide;
    image.segments = segments;
    Ok(())
}

/// Place the program: at its preferred address, or at `program_base` if it
/// is position independent and the options ask.
fn place_program<F>(image: &mut Image<F>, opts: &Options) -> Result<()> {
    let (pie, preferred) = {
        let m = image.macho()?;
        let s = m.summary().map_err(|error| Error::Macho { path: image.path.clone(), error })?;
        (s.is_pie, s.base_address)
    };
    let slide = match opts.program_base {
        Some(b) if pie => b.wrapping_sub(preferred),
        _ => 0,
    };
    place(image, slide, opts)
}

/// Place a library at `*next` and move `*next` past it and a guard page.
fn place_library<F>(image: &mut Image<F>, opts: &Options, next: &mut u64) -> Result<()> {
    let low = {
        let m = image.macho()?;
        m.vm_range().ok_or(Error::BadLayout { path: image.path.clone(), why: "no segment has memory" })?
    };
    let slide = next.wrapping_sub(low.start);
    place(image, slide, opts)?;
    let end = image.range().end;
    *next = page_up(end, opts.page_size) + opts.page_size;
    Ok(())
}

/// The image for the library `name` that image `from` loads: one already
/// loaded (same path, canonical symlink target, or install name), or a new
/// one opened from `fs`. `Ok(None)`: not found.
fn find_library<FS: FileSystem + ?Sized>(
    fs: &mut FS,
    images: &mut Vec<Image<FS::File>>,
    index: &mut ImageIndex,
    from: usize,
    name: &str,
    opts: &Options,
    next: &mut u64,
) -> Result<Option<usize>> {
    find_library_inner(fs, images, index, from, name, opts, next, false)
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn find_library_inner<FS: FileSystem + ?Sized>(
    fs: &mut FS,
    images: &mut Vec<Image<FS::File>>,
    index: &mut ImageIndex,
    from: usize,
    name: &str,
    opts: &Options,
    next: &mut u64,
    allow_bundle: bool,
) -> Result<Option<usize>> {
    if let Some(&i) = index.by_install.get(name) {
        return Ok(Some(i));
    }
    let executable = images[0].path.clone();
    let mut candidates = {
        let mut chain_ix = Vec::new();
        let mut at = Some(from);
        while let Some(i) = at {
            if chain_ix.contains(&i) {
                break;
            }
            chain_ix.push(i);
            at = images[i].parent;
        }
        let chain: Vec<Loader<'_>> =
            chain_ix.iter().map(|&i| Loader { path: &images[i].path, rpaths: &images[i].rpaths }).collect();
        path::candidates(name, &executable, &chain)
    };
    if allow_bundle && !name.starts_with('/') && !name.starts_with('@') {
        let usr_lib = alloc::format!("/usr/lib/{name}");
        if !candidates.contains(&usr_lib) {
            candidates.push(usr_lib);
        }
    }
    for cand in candidates {
        if let Some(&i) = index.by_path.get(&cand) {
            return Ok(Some(i));
        }
        let Some(file) = fs.open(&cand) else { continue };
        let resolved = file.canonical_path().map(path::normalize).unwrap_or_else(|| cand.clone());
        // Another symlink pointing to an already-loaded library reuses it
        // without re-reading its headers.
        if let Some(&i) = index.by_path.get(&resolved) {
            index.by_path.insert(cand, i);
            return Ok(Some(i));
        }
        if images.len() >= MAX_IMAGES {
            return Err(Error::TooManyImages);
        }
        let mut image = open_image(&resolved, file, Some(from), opts)?;
        // The same library under another path (a link) is the same image.
        if let Some(id) = &image.install_name
            && let Some(&i) = index.by_install.get(id)
        {
            index.by_path.insert(cand, i);
            index.by_path.insert(resolved, i);
            return Ok(Some(i));
        }
        {
            let m = image.macho()?;
            let ft = m.header().file_type();
            let ok = ft == FileType::Dylib || (allow_bundle && ft == FileType::Bundle);
            if !ok {
                return Err(Error::WrongFileType { path: resolved });
            }
        }
        place_library(&mut image, opts, next)?;
        let idx = images.len();
        index.record(idx, &cand, &image);
        images.push(image);
        return Ok(Some(idx));
    }
    Ok(None)
}

/// Check that no two segments across all images overlap in memory, in
/// O(S log S) time.
fn check_overlaps<F>(images: &[Image<F>]) -> Result<()> {
    let mut ranges: Vec<(u64, u64, &str)> = Vec::new();
    for im in images {
        for s in &im.segments {
            ranges.push((s.addr, s.addr + s.mem_size, &im.path));
        }
    }
    ranges.sort_unstable_by_key(|&(start, _, _)| start);
    for pair in ranges.windows(2) {
        let (_, a_end, _) = pair[0];
        let (b_start, _, b_path) = pair[1];
        if b_start < a_end {
            return Err(Error::BadLayout { path: b_path.to_string(), why: "overlaps another image" });
        }
    }
    Ok(())
}

/// Dependencies before dependents (upward ones aside), the program last.
fn init_order<F>(images: &[Image<F>]) -> Vec<usize> {
    init_order_range(images, 0)
}

/// Dependencies before dependents for images `start..images.len()`, starting
/// from `start` (marking images `< start` as already initialized).
fn init_order_range<F>(images: &[Image<F>], start: usize) -> Vec<usize> {
    if start >= images.len() {
        return Vec::new();
    }
    let mut order = Vec::with_capacity(images.len() - start);
    let mut seen = alloc::vec![false; images.len()];
    for s in seen.iter_mut().take(start) {
        *s = true;
    }
    // Iterative post-order walk: (image, next dependency to visit).
    let mut stack: Vec<(usize, usize)> = alloc::vec![(start, 0)];
    seen[start] = true;
    while let Some(&mut (i, ref mut k)) = stack.last_mut() {
        if let Some(dep) = images[i].deps.get(*k).copied() {
            let up = images[i].upward_deps.get(*k).copied().unwrap_or(false);
            *k += 1;
            if let Some(d) = dep
                && !up
                && !seen[d]
            {
                seen[d] = true;
                stack.push((d, 0));
            }
        } else {
            order.push(i);
            stack.pop();
        }
    }
    // Images reached only through upward links still get initialized.
    for (i, s) in seen.iter().enumerate().skip(start) {
        if !s {
            order.insert(order.len().saturating_sub(1), i);
        }
    }
    order
}

/// The thread-local variables of `image`, if it has any.
fn tlv_of<F>(image: &Image<F>) -> Result<Option<Tlv>> {
    let m = image.macho()?;
    let mut descriptors = Vec::new();
    let mut template: Option<Range<u64>> = None;
    let mut init_end = 0;
    let mut align = 1u64;
    for seg in m.segments() {
        for s in seg.sections() {
            let addr = s.addr.wrapping_add(image.slide);
            match s.section_type() {
                S_THREAD_LOCAL_VARIABLES => {
                    let n = s.size / TLV_DESCRIPTOR_SIZE;
                    descriptors.extend((0..n).map(|k| addr + k * TLV_DESCRIPTOR_SIZE));
                }
                t @ (S_THREAD_LOCAL_REGULAR | S_THREAD_LOCAL_ZEROFILL) => {
                    let r = addr..addr + s.size;
                    template = Some(match template {
                        None => r.clone(),
                        Some(t) => t.start.min(r.start)..t.end.max(r.end),
                    });
                    if t == S_THREAD_LOCAL_REGULAR {
                        init_end = init_end.max(r.end);
                    }
                    align = align.max(1u64 << s.align.min(12));
                }
                _ => {}
            }
        }
    }
    if descriptors.is_empty() {
        return Ok(None);
    }
    let t = template.unwrap_or(0..0);
    Ok(Some(Tlv {
        template: t.start,
        init_size: init_end.saturating_sub(t.start),
        size: t.end - t.start,
        align,
        descriptors,
    }))
}

impl<F> Program<F> {
    /// The image whose install name is `name`.
    pub fn image_named(&self, name: &str) -> Option<usize> {
        self.images.iter().position(|im| im.install_name.as_deref() == Some(name))
    }

    /// The address of the exported symbol `name` (with its leading
    /// underscore) of image `image`, re-exports followed.
    pub fn lookup(&self, image: usize, name: &[u8]) -> Result<Option<u64>> {
        Ok(self.find(image, name, 0)?.map(|f| f.addr))
    }

    /// The function `_exit` of libSystem, which ends the program when `main`
    /// returns; `None` if there is no libSystem or it has none.
    pub fn exit_function(&self) -> Result<Option<u64>> {
        match self.image_named(LIBSYSTEM) {
            Some(i) => self.lookup(i, b"_exit"),
            None => Ok(None),
        }
    }

    fn find(&self, image: usize, name: &[u8], depth: usize) -> Result<Option<Found>> {
        let im = &self.images[image];
        if depth > MAX_REEXPORT_DEPTH {
            return Err(Error::Unsupported { path: im.path.clone(), why: "re-exports nest too deep (a loop?)" });
        }
        let merr = |error| Error::Macho { path: im.path.clone(), error };
        if !im.exports.is_empty()
            && let Some(e) = Exports::new(&im.exports).lookup(name).map_err(merr)?
        {
            let weak = e.is_weak_definition();
            return match e.target {
                ExportTarget::Address(off) => {
                    let addr = if e.kind() == ExportKind::Absolute { off } else { im.base.wrapping_add(off) };
                    Ok(Some(Found { addr, weak }))
                }
                // The stub calls the resolver's choice once it is bound;
                // Poly binds the stub itself (its lazy pointer starts at
                // the resolver's helper).
                ExportTarget::StubAndResolver { stub, .. } => {
                    Ok(Some(Found { addr: im.base.wrapping_add(stub), weak }))
                }
                ExportTarget::Reexport { ordinal, name: other } => {
                    let dep = usize::try_from(ordinal).ok().and_then(|o| o.checked_sub(1));
                    match dep.and_then(|d| im.deps.get(d).copied().flatten()) {
                        Some(t) => self.find(t, if other.is_empty() { name } else { other }, depth + 1),
                        None => Ok(None),
                    }
                }
            };
        }
        for &r in &im.reexports {
            if let Some(f) = self.find(r, name, depth + 1)? {
                return Ok(Some(f));
            }
        }
        Ok(None)
    }

    /// The first definition of `name` in load order, a strong one before a
    /// weak one (weak coalescing and flat lookups).
    fn find_flat(&self, name: &[u8], prefer_strong: bool) -> Result<Option<Found>> {
        let mut weak = None;
        for i in 0..self.images.len() {
            if let Some(f) = self.find(i, name, 0)? {
                if !prefer_strong || !f.weak {
                    return Ok(Some(f));
                }
                weak.get_or_insert(f);
            }
        }
        Ok(weak)
    }

    /// What image `image`'s import of `name` from library `ordinal` binds
    /// to: `Ok(None)` if a weak import is missing.
    fn resolve(&self, image: usize, ordinal: i32, name: &[u8], weak_import: bool) -> Result<Option<u64>> {
        let im = &self.images[image];
        let two_level = im.two_level;
        let expected = || -> String {
            match ordinal {
                BIND_SPECIAL_DYLIB_SELF => im.display_name(),
                BIND_SPECIAL_DYLIB_MAIN_EXECUTABLE => self.images[0].path.clone(),
                o if o > 0 => im.dylib_names.get(o as usize - 1).cloned().unwrap_or_else(|| "?".into()),
                _ => "flat namespace".into(),
            }
        };
        let found = if !two_level || ordinal == BIND_SPECIAL_DYLIB_FLAT_LOOKUP {
            self.find_flat(name, false)?
        } else {
            match ordinal {
                BIND_SPECIAL_DYLIB_SELF => self.find(image, name, 0)?,
                BIND_SPECIAL_DYLIB_MAIN_EXECUTABLE => self.find(0, name, 0)?,
                BIND_SPECIAL_DYLIB_WEAK_LOOKUP => self.find_flat(name, true)?,
                o if o > 0 => match im.deps.get(o as usize - 1) {
                    Some(Some(t)) => self.find(*t, name, 0)?,
                    Some(None) => None,
                    None => {
                        return Err(Error::Unsupported {
                            path: im.path.clone(),
                            why: "a bind names a library ordinal the image does not have",
                        });
                    }
                },
                _ => {
                    return Err(Error::Unsupported {
                        path: im.path.clone(),
                        why: "an unknown special library ordinal",
                    });
                }
            }
        };
        match found {
            Some(f) => Ok(Some(f.addr)),
            // Never called once binds are eager: only there for the linker.
            None if weak_import || name == b"dyld_stub_binder" => Ok(None),
            None => Err(Error::SymbolNotFound {
                symbol: String::from_utf8_lossy(name).into_owned(),
                from: im.path.clone(),
                expected_in: expected(),
            }),
        }
    }

    /// Every initializer of every image, in the order to call them.
    pub fn initializers(&self) -> Vec<u64> {
        self.init_order.iter().flat_map(|&i| self.images[i].initializers.iter().copied()).collect()
    }

    /// The writes that hand image `image`'s thread-local descriptors to
    /// Poly: each descriptor's thunk becomes `thunk` and its key `block`,
    /// the address of this thread's copy of the template (its offset word
    /// stays). The thunk returns key + offset.
    pub fn tlv_writes(&self, image: usize, block: u64, thunk: u64, write: &mut dyn FnMut(u64, u64)) {
        if let Some(t) = &self.images[image].tlv {
            for &d in &t.descriptors {
                write(d, thunk);
                write(d + 8, block);
            }
        }
    }
}

impl<F: File> Program<F> {
    /// Every pointer the images need written once their segments are
    /// mapped: `write(address, value)` for each rebase and bind (lazy
    /// binds included: Poly binds everything at load). Thread-local
    /// descriptors' thunks are left to [`tlv_writes`](Self::tlv_writes).
    pub fn fixups(&self, write: &mut dyn FnMut(u64, u64)) -> Result<()> {
        for i in 0..self.images.len() {
            self.fixups_of(i, write)?;
        }
        Ok(())
    }

    /// [`fixups`](Self::fixups) of one image.
    pub fn fixups_of(&self, image: usize, write: &mut dyn FnMut(u64, u64)) -> Result<()> {
        let im = &self.images[image];
        let merr = |error| Error::Macho { path: im.path.clone(), error };
        let skip: BTreeSet<u64> = im.tlv.iter().flat_map(|t| t.descriptors.iter().copied()).collect();
        match &im.fixup_meta {
            FixupMeta::None => Ok(()),
            FixupMeta::Chained(payload) => {
                let meta = ChainedMetadata::parse(payload).map_err(merr)?;
                let mut imports: Vec<Option<Option<u64>>> = alloc::vec![None; meta.import_count() as usize];
                let mut page_buf = Vec::new();
                for seg_idx in 0..meta.segment_count() {
                    let Some(starts) = meta.starts_in_segment(seg_idx).map_err(merr)? else { continue };
                    let _ = starts.stride().map_err(merr)?;
                    let seg =
                        *im.segment_table.get(seg_idx as usize).ok_or(merr(poly_macho::Error::BadSegmentIndex))?;
                    let seg_u8 = u8::try_from(seg_idx).map_err(|_| merr(poly_macho::Error::BadSegmentIndex))?;
                    let page_size = usize::from(starts.page_size);
                    if page_buf.len() < page_size {
                        page_buf.resize(page_size, 0);
                    }
                    for page in 0..starts.page_count {
                        if starts.page_first_offset(page).map_err(merr)?.is_none() {
                            continue;
                        }
                        let valid = read_segment_page(im, seg, page, page_size, &mut page_buf[..page_size])?;
                        self.walk_chained_page(
                            image,
                            &meta,
                            &mut imports,
                            &skip,
                            &starts,
                            seg_u8,
                            seg,
                            page,
                            &page_buf[..valid],
                            &mut |_, addr, value| write(addr, value),
                        )?;
                    }
                }
                Ok(())
            }
            FixupMeta::Classic { command, rebase, bind, weak_bind, lazy_bind } => {
                self.walk_classic(image, *command, rebase, bind, weak_bind, lazy_bind, &skip, write)
            }
        }
    }

    /// Dynamically load `path` (a dylib or bundle) and any not-yet-loaded
    /// transitive dependencies into this program.
    ///
    /// If the image is already loaded (by install name, path, or canonical
    /// symlink target), returns its existing index with an empty `new_images`
    /// range and no initializers. On error, rolls back all newly added images
    /// and restores `next_lib`.
    pub fn dlopen<FS: FileSystem<File = F> + ?Sized>(
        &mut self,
        fs: &mut FS,
        path: &str,
        opts: &Options,
    ) -> Result<DlopenResult> {
        let start = self.images.len();
        let old_next = self.next_lib;
        let res = self.dlopen_inner(fs, path, opts, start);
        if res.is_err() {
            self.images.truncate(start);
            self.next_lib = old_next;
        }
        res
    }

    fn dlopen_inner<FS: FileSystem<File = F> + ?Sized>(
        &mut self,
        fs: &mut FS,
        path: &str,
        opts: &Options,
        start: usize,
    ) -> Result<DlopenResult> {
        let mut index = ImageIndex::default();
        for (idx, im) in self.images.iter().enumerate() {
            index.record(idx, &im.path, im);
        }
        let root = find_library_inner(fs, &mut self.images, &mut index, 0, path, opts, &mut self.next_lib, true)?
            .ok_or_else(|| Error::LibraryNotFound { name: path.to_string(), from: "dlopen".into() })?;
        if root < start {
            return Ok(DlopenResult { root, new_images: start..start, initializers: Vec::new() });
        }

        let mut i = start;
        while i < self.images.len() {
            let names: Vec<(String, DylibKind)> = {
                let m = self.images[i].macho()?;
                m.dylibs().map(|d| (d.name.to_string(), d.kind)).collect()
            };
            let mut deps = Vec::with_capacity(names.len());
            let mut reexports = Vec::new();
            for (name, kind) in names {
                let found = find_library(fs, &mut self.images, &mut index, i, &name, opts, &mut self.next_lib)?;
                match found {
                    Some(t) => {
                        if kind == DylibKind::Reexport {
                            reexports.push(t);
                        }
                    }
                    None if kind == DylibKind::Weak => {}
                    None => {
                        return Err(Error::LibraryNotFound { name, from: self.images[i].path.clone() });
                    }
                }
                deps.push(found);
            }
            self.images[i].deps = deps;
            self.images[i].reexports = reexports;
            i += 1;
        }
        check_overlaps(&self.images)?;

        let end = self.images.len();
        for idx in start..end {
            self.images[idx].tlv = tlv_of(&self.images[idx])?;
        }
        for idx in start..end {
            self.images[idx].initializers = self.initializers_of(idx)?;
        }
        let order = init_order_range(&self.images, start);
        let initializers = order.iter().flat_map(|&idx| self.images[idx].initializers.iter().copied()).collect();
        self.init_order.extend_from_slice(&order);
        Ok(DlopenResult { root, new_images: start..end, initializers })
    }

    /// Apply every fixup across all images using batched byte writes
    /// `write_bytes(address, bytes)`.
    ///
    /// For chained fixups, each page that contains at least one fixup is read
    /// once from its backing file, patched in a single reusable page buffer,
    /// and written in at most one call per dirty 4 KiB chunk (avoiding one
    /// kernel memory lock acquisition per pointer across hundreds of thousands
    /// of fixups). Untouched pages are never read or written.
    pub fn apply_fixups(&self, write_bytes: &mut dyn FnMut(u64, &[u8])) -> Result<()> {
        self.apply_fixups_range(0..self.images.len(), write_bytes)
    }

    /// Apply every fixup for images in `range`.
    pub fn apply_fixups_range(&self, range: Range<usize>, write_bytes: &mut dyn FnMut(u64, &[u8])) -> Result<()> {
        for i in range {
            self.apply_fixups_of(i, write_bytes)?;
        }
        Ok(())
    }

    /// [`apply_fixups`](Self::apply_fixups) of one image.
    pub fn apply_fixups_of(&self, image: usize, write_bytes: &mut dyn FnMut(u64, &[u8])) -> Result<()> {
        let im = &self.images[image];
        let merr = |error| Error::Macho { path: im.path.clone(), error };
        let skip: BTreeSet<u64> = im.tlv.iter().flat_map(|t| t.descriptors.iter().copied()).collect();
        match &im.fixup_meta {
            FixupMeta::None => Ok(()),
            FixupMeta::Chained(payload) => {
                let meta = ChainedMetadata::parse(payload).map_err(merr)?;
                let mut imports: Vec<Option<Option<u64>>> = alloc::vec![None; meta.import_count() as usize];
                let mut page_buf = Vec::new();
                let mut patches: Vec<(usize, u64)> = Vec::new();
                for seg_idx in 0..meta.segment_count() {
                    let Some(starts) = meta.starts_in_segment(seg_idx).map_err(merr)? else { continue };
                    let _ = starts.stride().map_err(merr)?;
                    let seg =
                        *im.segment_table.get(seg_idx as usize).ok_or(merr(poly_macho::Error::BadSegmentIndex))?;
                    let seg_u8 = u8::try_from(seg_idx).map_err(|_| merr(poly_macho::Error::BadSegmentIndex))?;
                    let page_size = usize::from(starts.page_size);
                    if page_buf.len() < page_size {
                        page_buf.resize(page_size, 0);
                    }
                    let matches_seg = im.base.wrapping_add(starts.segment_offset) == seg.vmaddr.wrapping_add(im.slide);
                    for page in 0..starts.page_count {
                        if starts.page_first_offset(page).map_err(merr)?.is_none() {
                            continue;
                        }
                        let valid = read_segment_page(im, seg, page, page_size, &mut page_buf[..page_size])?;
                        if matches_seg {
                            patches.clear();
                            self.walk_chained_page(
                                image,
                                &meta,
                                &mut imports,
                                &skip,
                                &starts,
                                seg_u8,
                                seg,
                                page,
                                &page_buf[..valid],
                                &mut |slot_off, _, value| patches.push((slot_off, value)),
                            )?;
                            if patches.is_empty() {
                                continue;
                            }
                            let mut dirty_chunks = 0u32;
                            for &(off, val) in &patches {
                                page_buf[off..off + 8].copy_from_slice(&val.to_le_bytes());
                                dirty_chunks |= 1u32 << (off / WRITE_CHUNK);
                                dirty_chunks |= 1u32 << ((off + 7) / WRITE_CHUNK);
                            }
                            let page_vm =
                                seg.vmaddr.wrapping_add(im.slide).wrapping_add(u64::from(page) * page_size as u64);
                            let mut chunk_off = 0usize;
                            let mut bit = 0u32;
                            while chunk_off < valid {
                                let chunk_end = (chunk_off + WRITE_CHUNK).min(valid);
                                if dirty_chunks & (1u32 << bit) != 0 {
                                    write_bytes(
                                        page_vm.wrapping_add(chunk_off as u64),
                                        &page_buf[chunk_off..chunk_end],
                                    );
                                }
                                chunk_off = chunk_end;
                                bit += 1;
                            }
                        } else {
                            self.walk_chained_page(
                                image,
                                &meta,
                                &mut imports,
                                &skip,
                                &starts,
                                seg_u8,
                                seg,
                                page,
                                &page_buf[..valid],
                                &mut |_, addr, value| write_bytes(addr, &value.to_le_bytes()),
                            )?;
                        }
                    }
                }
                Ok(())
            }
            FixupMeta::Classic { command, rebase, bind, weak_bind, lazy_bind } => {
                self.walk_classic(image, *command, rebase, bind, weak_bind, lazy_bind, &skip, &mut |addr, val| {
                    write_bytes(addr, &val.to_le_bytes());
                })
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_chained_page(
        &self,
        image: usize,
        meta: &ChainedMetadata<'_>,
        imports: &mut [Option<Option<u64>>],
        skip: &BTreeSet<u64>,
        starts: &StartsInSegment<'_>,
        seg_idx: u8,
        seg: SegmentInfo,
        page: u16,
        page_bytes: &[u8],
        on_fixup: &mut dyn FnMut(usize, u64, u64),
    ) -> Result<()> {
        let im = &self.images[image];
        let merr = |error| Error::Macho { path: im.path.clone(), error };
        let page_base = seg.fileoff.wrapping_add(u64::from(page) * u64::from(starts.page_size));
        let Some(iter) = starts.page_fixups(seg_idx, seg, page, page_bytes).map_err(merr)? else {
            return Ok(());
        };
        for f in iter {
            let f = f.map_err(merr)?;
            let addr = im.base.wrapping_add(f.vm_offset);
            let slot_off = (f.file_offset - page_base) as usize;
            match f.kind {
                FixupKind::Rebase(r) => {
                    if skip.contains(&addr) {
                        continue;
                    }
                    let target = if r.target_is_vmaddr {
                        r.target.wrapping_add(im.slide)
                    } else {
                        im.base.wrapping_add(r.target)
                    };
                    on_fixup(slot_off, addr, target | (u64::from(r.high8) << 56));
                }
                FixupKind::Bind(b) => {
                    let ix = b.ordinal as usize;
                    let imp = meta.import(b.ordinal).map_err(merr)?;
                    let slot = imports.get_mut(ix).ok_or(Error::Unsupported {
                        path: im.path.clone(),
                        why: "a bind names an import out of range",
                    })?;
                    let resolved = match slot {
                        Some(v) => *v,
                        None => {
                            if skip.contains(&addr) {
                                continue;
                            }
                            let v = self.resolve(image, imp.lib_ordinal, imp.name, imp.weak_import)?;
                            *slot = Some(v);
                            v
                        }
                    };
                    if skip.contains(&addr) {
                        continue;
                    }
                    let value = match resolved {
                        Some(a) => a.wrapping_add(imp.addend as u64).wrapping_add(b.addend as u64),
                        None => 0,
                    };
                    on_fixup(slot_off, addr, value);
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_classic(
        &self,
        image: usize,
        command: DyldInfoCommand,
        rebase: &[u8],
        bind: &[u8],
        weak_bind: &[u8],
        lazy_bind: &[u8],
        skip: &BTreeSet<u64>,
        write: &mut dyn FnMut(u64, u64),
    ) -> Result<()> {
        let im = &self.images[image];
        let merr = |error| Error::Macho { path: im.path.clone(), error };
        let unsupported = |why| Error::Unsupported { path: im.path.clone(), why };
        let info = DyldInfo::from_streams(command, rebase, bind, weak_bind, lazy_bind, &im.segment_table);
        let mut reader = PageReader::new(&im.file, im.slice.clone());
        for r in info.rebases() {
            let r = r.map_err(merr)?;
            if r.kind != REBASE_TYPE_POINTER {
                return Err(unsupported("a 32-bit text rebase (only pointer rebases are supported)"));
            }
            let addr = r.address.wrapping_add(im.slide);
            if skip.contains(&addr) {
                continue;
            }
            let seg = im.segment_table.get(r.segment as usize).ok_or(unsupported("a rebase in a missing segment"))?;
            let off = seg.fileoff + r.segment_offset;
            let raw = reader.read_u64(off).ok_or(unsupported("a rebase outside the file"))?;
            write(addr, raw.wrapping_add(im.slide));
        }
        let mut bind_cache: BTreeMap<(i32, &[u8], bool), Option<u64>> = BTreeMap::new();
        let lazy = info.lazy_binds().map(|b| (b, true));
        for (b, is_lazy) in info.binds().map(|b| (b, false)).chain(lazy) {
            let b = b.map_err(merr)?;
            // A lazy stream sets no type: its entries are pointers.
            if !is_lazy && b.kind != BIND_TYPE_POINTER {
                return Err(unsupported("a 32-bit text bind (only pointer binds are supported)"));
            }
            let addr = b.address.wrapping_add(im.slide);
            if skip.contains(&addr) {
                continue;
            }
            let key = (b.ordinal, b.symbol, b.is_weak_import());
            let resolved = match bind_cache.get(&key) {
                Some(&v) => v,
                None => {
                    let v = self.resolve(image, b.ordinal, b.symbol, b.is_weak_import())?;
                    bind_cache.insert(key, v);
                    v
                }
            };
            let value = match resolved {
                Some(a) => a.wrapping_add(b.addend as u64),
                None => 0,
            };
            write(addr, value);
        }
        // Weak definitions: every use goes to the first definition in load
        // order (a strong one if there is one).
        let mut weak_cache: BTreeMap<&[u8], Option<u64>> = BTreeMap::new();
        for b in info.weak_binds() {
            let b = b.map_err(merr)?;
            if b.flags & BIND_SYMBOL_FLAGS_NON_WEAK_DEFINITION != 0 {
                continue;
            }
            let addr = b.address.wrapping_add(im.slide);
            if skip.contains(&addr) {
                continue;
            }
            let resolved = match weak_cache.get(b.symbol) {
                Some(&v) => v,
                None => {
                    let v = self.find_flat(b.symbol, true)?.map(|f| f.addr);
                    weak_cache.insert(b.symbol, v);
                    v
                }
            };
            if let Some(a) = resolved {
                write(addr, a.wrapping_add(b.addend as u64));
            }
        }
        Ok(())
    }

    /// Image `image`'s initializers: the pointers of its
    /// `S_MOD_INIT_FUNC_POINTERS` sections (as its fixups leave them) and
    /// the offsets of its `S_INIT_FUNC_OFFSETS` sections, in section order.
    ///
    /// For `S_MOD_INIT_FUNC_POINTERS` under chained fixups, only the page(s)
    /// overlapping the initializer section are read and walked — never the
    /// entire image.
    fn initializers_of(&self, image: usize) -> Result<Vec<u64>> {
        let im = &self.images[image];
        let m = im.macho()?;
        let mut reader = PageReader::new(&im.file, im.slice.clone());
        let mut slots = Vec::new();
        let mut out = Vec::new();
        for seg in m.segments() {
            for s in seg.sections() {
                let file = u64::from(s.offset);
                match s.section_type() {
                    S_MOD_INIT_FUNC_POINTERS => {
                        for k in 0..s.size / 8 {
                            let raw = reader.read_u64(file + k * 8).unwrap_or(0);
                            slots.push((out.len(), s.addr.wrapping_add(im.slide) + k * 8));
                            out.push(raw);
                        }
                    }
                    S_INIT_FUNC_OFFSETS => {
                        for k in 0..s.size / 4 {
                            let off = reader.read_u32(file + k * 4).unwrap_or(0);
                            out.push(im.base.wrapping_add(u64::from(off)));
                        }
                    }
                    _ => {}
                }
            }
        }
        drop(m);
        if slots.is_empty() {
            return Ok(out);
        }
        let want: BTreeMap<u64, usize> = slots.iter().map(|&(i, a)| (a, i)).collect();
        let merr = |error| Error::Macho { path: im.path.clone(), error };
        let skip: BTreeSet<u64> = im.tlv.iter().flat_map(|t| t.descriptors.iter().copied()).collect();
        match &im.fixup_meta {
            FixupMeta::None => {}
            FixupMeta::Chained(payload) => {
                let meta = ChainedMetadata::parse(payload).map_err(merr)?;
                let mut imports: Vec<Option<Option<u64>>> = alloc::vec![None; meta.import_count() as usize];
                let mut page_buf = Vec::new();
                for seg_idx in 0..meta.segment_count() {
                    let Some(starts) = meta.starts_in_segment(seg_idx).map_err(merr)? else { continue };
                    let _ = starts.stride().map_err(merr)?;
                    let seg =
                        *im.segment_table.get(seg_idx as usize).ok_or(merr(poly_macho::Error::BadSegmentIndex))?;
                    let seg_u8 = u8::try_from(seg_idx).map_err(|_| merr(poly_macho::Error::BadSegmentIndex))?;
                    let page_size = u64::from(starts.page_size);
                    let seg_base_va = im.base.wrapping_add(starts.segment_offset);
                    let seg_span = u64::from(starts.page_count).saturating_mul(page_size);
                    let mut target_pages = BTreeSet::new();
                    for &addr in want.keys() {
                        let rel = addr.wrapping_sub(seg_base_va);
                        if rel < seg_span {
                            target_pages.insert((rel / page_size) as u16);
                        }
                    }
                    if target_pages.is_empty() {
                        continue;
                    }
                    let ps_usize = usize::from(starts.page_size);
                    if page_buf.len() < ps_usize {
                        page_buf.resize(ps_usize, 0);
                    }
                    for page in target_pages {
                        if starts.page_first_offset(page).map_err(merr)?.is_none() {
                            continue;
                        }
                        let valid = read_segment_page(im, seg, page, ps_usize, &mut page_buf[..ps_usize])?;
                        self.walk_chained_page(
                            image,
                            &meta,
                            &mut imports,
                            &skip,
                            &starts,
                            seg_u8,
                            seg,
                            page,
                            &page_buf[..valid],
                            &mut |_, addr, value| {
                                if let Some(&idx) = want.get(&addr) {
                                    out[idx] = value;
                                }
                            },
                        )?;
                    }
                }
            }
            FixupMeta::Classic { command, rebase, bind, weak_bind, lazy_bind } => {
                let unsupported = |why| Error::Unsupported { path: im.path.clone(), why };
                let info = DyldInfo::from_streams(*command, rebase, bind, weak_bind, lazy_bind, &im.segment_table);
                for r in info.rebases() {
                    let r = r.map_err(merr)?;
                    if r.kind != REBASE_TYPE_POINTER {
                        return Err(unsupported("a 32-bit text rebase (only pointer rebases are supported)"));
                    }
                    let addr = r.address.wrapping_add(im.slide);
                    if let Some(&idx) = want.get(&addr) {
                        let seg = im
                            .segment_table
                            .get(r.segment as usize)
                            .ok_or(unsupported("a rebase in a missing segment"))?;
                        let off = seg.fileoff + r.segment_offset;
                        let raw = reader.read_u64(off).ok_or(unsupported("a rebase outside the file"))?;
                        out[idx] = raw.wrapping_add(im.slide);
                    }
                }
                let lazy = info.lazy_binds().map(|b| (b, true));
                for (b, is_lazy) in info.binds().map(|b| (b, false)).chain(lazy) {
                    let b = b.map_err(merr)?;
                    if !is_lazy && b.kind != BIND_TYPE_POINTER {
                        return Err(unsupported("a 32-bit text bind (only pointer binds are supported)"));
                    }
                    let addr = b.address.wrapping_add(im.slide);
                    if let Some(&idx) = want.get(&addr)
                        && !skip.contains(&addr)
                    {
                        let value = match self.resolve(image, b.ordinal, b.symbol, b.is_weak_import())? {
                            Some(a) => a.wrapping_add(b.addend as u64),
                            None => 0,
                        };
                        out[idx] = value;
                    }
                }
                for b in info.weak_binds() {
                    let b = b.map_err(merr)?;
                    if b.flags & BIND_SYMBOL_FLAGS_NON_WEAK_DEFINITION != 0 {
                        continue;
                    }
                    let addr = b.address.wrapping_add(im.slide);
                    if let Some(&idx) = want.get(&addr)
                        && !skip.contains(&addr)
                        && let Some(f) = self.find_flat(b.symbol, true)?
                    {
                        out[idx] = f.addr.wrapping_add(b.addend as u64);
                    }
                }
            }
        }
        Ok(out)
    }
}

/// Read the valid file bytes of `page` of segment `seg` into `buf`.
/// Returns how many bytes of `seg` lie inside that page (may be less than
/// `page_size` on the segment's final page, or 0 if `page` is past `filesize`).
fn read_segment_page<F: File>(
    im: &Image<F>,
    seg: SegmentInfo,
    page: u16,
    page_size: usize,
    buf: &mut [u8],
) -> Result<usize> {
    let page_in_seg = u64::from(page) * page_size as u64;
    let valid = seg.filesize.saturating_sub(page_in_seg).min(page_size as u64) as usize;
    if valid == 0 {
        return Ok(0);
    }
    let off = im
        .slice
        .start
        .checked_add(seg.fileoff)
        .and_then(|o| o.checked_add(page_in_seg))
        .ok_or_else(|| Error::Macho { path: im.path.clone(), error: poly_macho::Error::ChainEscapesPage })?;
    if !read_exact_into(&im.file, off, &mut buf[..valid]) {
        return Err(Error::Io { path: im.path.clone() });
    }
    if valid < buf.len() {
        buf[valid..].fill(0);
    }
    Ok(valid)
}

/// [`MachO::parse_prefix_into`] directly into a heap-allocated box so `MachO`
/// never occupies a 16 KiB kernel stack frame.
#[inline(never)]
fn parse_prefix_boxed(prefix: &[u8], file_len: u64) -> poly_macho::Result<Box<MachO<'_>>> {
    let mut slot = Box::<MachO<'_>>::new_uninit();
    MachO::parse_prefix_into(prefix, file_len, &mut slot)?;
    // SAFETY: `parse_prefix_into` initialized every field of `MachO` before returning `Ok`.
    Ok(unsafe { slot.assume_init() })
}

fn read_exact_into<F: File>(file: &F, offset: u64, buf: &mut [u8]) -> bool {
    let mut done = 0;
    while done < buf.len() {
        let Some(at) = offset.checked_add(done as u64) else {
            return false;
        };
        match file.read_at(at, &mut buf[done..]) {
            Some(0) | None => return false,
            Some(n) => done += n,
        }
    }
    true
}

fn read_exact<F: File>(file: &F, offset: u64, len: usize) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(len).ok()?;
    buf.resize(len, 0);
    if !read_exact_into(file, offset, &mut buf) {
        return None;
    }
    Some(buf)
}

/// A 4 KiB single-page read cache (boxed off the kernel stack) for small
/// sequential or clustered reads inside a thin slice (classic rebases and
/// initializer tables).
struct PageReader<'a, F: File> {
    file: &'a F,
    slice_start: u64,
    slice_len: u64,
    cached_page: Option<u64>,
    cached_len: usize,
    buf: Box<[u8; 4096]>,
}

impl<'a, F: File> PageReader<'a, F> {
    fn new(file: &'a F, slice: Range<u64>) -> Self {
        let slice_len = slice.end - slice.start;
        PageReader {
            file,
            slice_start: slice.start,
            slice_len,
            cached_page: None,
            cached_len: 0,
            buf: Box::new([0u8; 4096]),
        }
    }

    fn read_bytes(&mut self, slice_off: u64, out: &mut [u8]) -> bool {
        let Some(end) = slice_off.checked_add(out.len() as u64) else {
            return false;
        };
        if end > self.slice_len {
            return false;
        }
        let page = slice_off & !4095;
        let in_page = (slice_off - page) as usize;
        if in_page + out.len() <= 4096 {
            if self.cached_page != Some(page) {
                let want = (self.slice_len - page).min(4096) as usize;
                let Some(abs) = self.slice_start.checked_add(page) else {
                    return false;
                };
                if !read_exact_into(self.file, abs, &mut self.buf[..want]) {
                    self.cached_page = None;
                    return false;
                }
                self.cached_page = Some(page);
                self.cached_len = want;
            }
            if in_page + out.len() > self.cached_len {
                return false;
            }
            out.copy_from_slice(&self.buf[in_page..in_page + out.len()]);
            true
        } else {
            let Some(abs) = self.slice_start.checked_add(slice_off) else {
                return false;
            };
            read_exact_into(self.file, abs, out)
        }
    }

    fn read_u64(&mut self, slice_off: u64) -> Option<u64> {
        let mut b = [0u8; 8];
        self.read_bytes(slice_off, &mut b).then(|| u64::from_le_bytes(b))
    }

    fn read_u32(&mut self, slice_off: u64) -> Option<u32> {
        let mut b = [0u8; 4];
        self.read_bytes(slice_off, &mut b).then(|| u32::from_le_bytes(b))
    }
}
