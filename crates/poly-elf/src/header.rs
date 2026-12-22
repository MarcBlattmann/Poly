//! The ELF file header and program header table.
//!
//! Layouts and constants are those of the System V gABI, chapters "ELF
//! Header" and "Program Header", with the numeric values from the public
//! `<elf.h>` header. `PT_GNU_STACK` is the GNU extension listed in the same
//! header.

use crate::{PAGE_SIZE, align_down};

/// `EI_CLASS` value of a 64-bit object (`<elf.h>` `ELFCLASS64`).
pub const ELFCLASS64: u8 = 2;
/// `EI_DATA` value of a little-endian object (`<elf.h>` `ELFDATA2LSB`).
pub const ELFDATA2LSB: u8 = 1;
/// The only ELF version (`<elf.h>` `EV_CURRENT`), in `EI_VERSION` and `e_version`.
pub const EV_CURRENT: u8 = 1;
/// `EI_OSABI` of a plain System V object (`<elf.h>` `ELFOSABI_SYSV`).
pub const ELFOSABI_SYSV: u8 = 0;
/// `EI_OSABI` of an object using GNU extensions such as `STT_GNU_IFUNC`
/// (`<elf.h>` `ELFOSABI_GNU`, alias `ELFOSABI_LINUX`); static glibc binaries carry it.
pub const ELFOSABI_GNU: u8 = 3;
/// `e_type` of an executable (`<elf.h>` `ET_EXEC`).
pub const ET_EXEC: u16 = 2;
/// `e_type` of a shared object, which includes position-independent executables (`<elf.h>` `ET_DYN`).
pub const ET_DYN: u16 = 3;
/// `e_machine` of x86-64 (`<elf.h>` `EM_X86_64`).
pub const EM_X86_64: u16 = 62;
/// `e_phnum` value meaning "the real count is in section header 0" (`<elf.h>` `PN_XNUM`).
pub const PN_XNUM: u16 = 0xffff;

/// Unused program header (`<elf.h>` `PT_NULL`).
pub const PT_NULL: u32 = 0;
/// Loadable segment (`<elf.h>` `PT_LOAD`).
pub const PT_LOAD: u32 = 1;
/// Dynamic linking information (`<elf.h>` `PT_DYNAMIC`).
pub const PT_DYNAMIC: u32 = 2;
/// Path of the program interpreter (`<elf.h>` `PT_INTERP`).
pub const PT_INTERP: u32 = 3;
/// Auxiliary notes (`<elf.h>` `PT_NOTE`).
pub const PT_NOTE: u32 = 4;
/// The program header table itself (`<elf.h>` `PT_PHDR`).
pub const PT_PHDR: u32 = 6;
/// Thread-local storage template (`<elf.h>` `PT_TLS`).
pub const PT_TLS: u32 = 7;
/// Stack executability (`<elf.h>` `PT_GNU_STACK`).
pub const PT_GNU_STACK: u32 = 0x6474_e551;
/// Read-only after relocation (`<elf.h>` `PT_GNU_RELRO`).
pub const PT_GNU_RELRO: u32 = 0x6474_e552;

/// Segment is executable (`<elf.h>` `PF_X`).
pub const PF_X: u32 = 1 << 0;
/// Segment is writable (`<elf.h>` `PF_W`).
pub const PF_W: u32 = 1 << 1;
/// Segment is readable (`<elf.h>` `PF_R`).
pub const PF_R: u32 = 1 << 2;

/// Size of the ELF64 file header (`Elf64_Ehdr`).
pub const EHDR_SIZE: usize = 64;
/// Size of one ELF64 program header (`Elf64_Phdr`); also the value of `AT_PHENT`.
pub const PHDR_SIZE: usize = 56;
/// Longest interpreter path accepted, terminating NUL included (`PATH_MAX`
/// from `<limits.h>`).
pub const MAX_INTERP_LEN: usize = 4096;
/// Most `PT_LOAD` segments an image may have. Linkers emit two to five; the
/// limit keeps [`LoadPlan`](crate::LoadPlan) a fixed-size value.
pub const MAX_LOAD_SEGMENTS: usize = 16;

/// Why a file is not a loadable x86-64 executable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The file does not start with `\x7fELF`.
    NotElf,
    /// The file ends before the header, the program header table or a
    /// segment's contents.
    Truncated,
    /// Not a 64-bit object (`EI_CLASS`).
    UnsupportedClass,
    /// Not little-endian (`EI_DATA`).
    UnsupportedEncoding,
    /// `EI_VERSION` or `e_version` is not `EV_CURRENT`.
    UnsupportedVersion,
    /// `EI_OSABI` is neither System V nor GNU/Linux.
    UnsupportedOsAbi,
    /// `e_machine` is not x86-64.
    UnsupportedMachine,
    /// `e_type` is neither `ET_EXEC` nor `ET_DYN` (relocatable objects and
    /// core files do not run).
    UnsupportedType,
    /// `e_ehsize` is smaller than the ELF64 header.
    BadHeaderSize,
    /// `e_phentsize` is not the size of an ELF64 program header.
    BadPhentsize,
    /// `e_phnum` is `PN_XNUM` (the count would be in section header 0; no
    /// executable needs that many program headers).
    TooManyProgramHeaders,
    /// No `PT_LOAD` segment.
    NoLoadableSegments,
    /// More than [`MAX_LOAD_SEGMENTS`] `PT_LOAD` segments.
    TooManyLoadSegments,
    /// A segment's `p_filesz` is larger than its `p_memsz`.
    FileSizeExceedsMemSize,
    /// `p_align` is neither 0, 1 nor a power of two.
    BadAlignment,
    /// A `PT_LOAD` segment's `p_vaddr` and `p_offset` differ modulo the page
    /// size or modulo `p_align`, so it cannot be mapped page by page.
    MisalignedSegment,
    /// An address or offset computation wraps around 2^64.
    AddressOverflow,
    /// Two `PT_LOAD` segments share a page.
    SegmentsOverlap,
    /// `PT_LOAD` segments are not sorted by `p_vaddr`, as the gABI requires.
    SegmentsUnordered,
    /// A mapping would lie below the lowest user address or above the end of
    /// user space.
    OutsideUserSpace,
    /// `PT_INTERP` is empty, too long, not NUL-terminated or contains a NUL.
    BadInterp,
    /// A segment type that may occur only once occurs twice (`PT_INTERP`,
    /// `PT_PHDR`, `PT_TLS`, `PT_DYNAMIC`, `PT_GNU_STACK`).
    DuplicateSegment,
    /// `PT_TLS` has a bad alignment or its initialised part is not inside a
    /// loaded segment.
    BadTls,
    /// `PT_PHDR` does not describe the whole table inside a loaded segment.
    BadPhdr,
    /// `e_entry` is not inside a loaded segment.
    BadEntry,
    /// A program interpreter names an interpreter itself.
    NestedInterpreter,
    /// `PT_DYNAMIC` or a table it points to is malformed (`dynamic`).
    BadDynamic,
}

/// `e_type` of an image that can run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfType {
    /// `ET_EXEC`: linked at fixed addresses.
    Exec,
    /// `ET_DYN`: position independent; loaded at a chosen base (the load bias).
    Dyn,
}

/// One program header (`Elf64_Phdr`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ProgramHeader {
    pub p_type: u32,
    pub flags: u32,
    pub offset: u64,
    pub vaddr: u64,
    pub paddr: u64,
    pub filesz: u64,
    pub memsz: u64,
    pub align: u64,
}

impl ProgramHeader {
    /// Reads a program header from an exact 56-byte slice (zero bounds checks).
    #[inline]
    fn from_bytes(b: &[u8; PHDR_SIZE]) -> ProgramHeader {
        ProgramHeader {
            p_type: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            flags: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
            offset: u64::from_le_bytes([b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]]),
            vaddr: u64::from_le_bytes([b[16], b[17], b[18], b[19], b[20], b[21], b[22], b[23]]),
            paddr: u64::from_le_bytes([b[24], b[25], b[26], b[27], b[28], b[29], b[30], b[31]]),
            filesz: u64::from_le_bytes([b[32], b[33], b[34], b[35], b[36], b[37], b[38], b[39]]),
            memsz: u64::from_le_bytes([b[40], b[41], b[42], b[43], b[44], b[45], b[46], b[47]]),
            align: u64::from_le_bytes([b[48], b[49], b[50], b[51], b[52], b[53], b[54], b[55]]),
        }
    }

    /// End of the segment in memory (`p_vaddr + p_memsz`); validated not to wrap.
    pub const fn mem_end(&self) -> u64 {
        self.vaddr.wrapping_add(self.memsz)
    }

    /// Whether the memory image of this segment contains `[addr, addr + len)`.
    pub const fn contains(&self, addr: u64, len: u64) -> bool {
        match addr.checked_add(len) {
            Some(end) => addr >= self.vaddr && end <= self.mem_end(),
            None => false,
        }
    }
}

/// The thread-local storage template (`PT_TLS`), at its link-time address.
///
/// The first `filesz` bytes at `vaddr` initialise each thread's block; the
/// rest up to `memsz` is zero. A static binary's C library reads this through
/// `AT_PHDR` itself, so the kernel only needs it for diagnostics today.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tls {
    pub vaddr: u64,
    pub filesz: u64,
    pub memsz: u64,
    pub align: u64,
}

/// A validated ELF64 x86-64 executable.
///
/// Everything [`Elf::parse`] accepted is safe to use without further checks:
/// the program header table and the contents of every `PT_LOAD` and
/// `PT_INTERP` segment lie inside the file, sizes and addresses do not wrap,
/// and the `PT_LOAD` segments are sorted and do not share pages.
#[derive(Clone, Copy, Debug)]
pub struct Elf<'a> {
    data: &'a [u8],
    elf_type: ElfType,
    os_abi: u8,
    entry: u64,
    phoff: usize,
    phnum: u16,
    load_count: usize,
    /// Cached summary across all `PT_LOAD` segments so `LoadPlan` and
    /// `Footprint` avoid re-decoding the program header table.
    max_load_align: u64,
    first_load_vaddr: u64,
    last_load_mem_end: u64,
    phdr_vaddr_cached: Option<u64>,
    interp: Option<&'a [u8]>,
    phdr: Option<ProgramHeader>,
    dynamic: Option<ProgramHeader>,
    tls: Option<Tls>,
    gnu_stack: Option<u32>,
}

impl<'a> Elf<'a> {
    /// Validates `data`, the whole executable file.
    pub fn parse(data: &'a [u8]) -> Result<Elf<'a>, Error> {
        Elf::parse_prefix(data, data.len() as u64)
    }

    /// Validates an executable file of `file_len` bytes from `head`, its
    /// first bytes: the header, the program header table and the
    /// `PT_INTERP` path must lie in `head` ([`Error::Truncated`] if not:
    /// read more), the `PT_LOAD` segments' contents only inside the file.
    /// What a loader needs, without reading the whole file;
    /// [`data`](Self::data) is then `head`.
    pub fn parse_prefix(data: &'a [u8], file_len: u64) -> Result<Elf<'a>, Error> {
        if data.len() as u64 > file_len {
            return Err(Error::Truncated);
        }
        if data.get(..4) != Some(b"\x7fELF") {
            return Err(Error::NotElf);
        }
        let ehdr: &[u8; EHDR_SIZE] = data.get(..EHDR_SIZE).and_then(|s| s.try_into().ok()).ok_or(Error::Truncated)?;
        // e_ident (gABI "ELF Identification").
        if ehdr[4] != ELFCLASS64 {
            return Err(Error::UnsupportedClass);
        }
        if ehdr[5] != ELFDATA2LSB {
            return Err(Error::UnsupportedEncoding);
        }
        if ehdr[6] != EV_CURRENT {
            return Err(Error::UnsupportedVersion);
        }
        let os_abi = ehdr[7];
        if os_abi != ELFOSABI_SYSV && os_abi != ELFOSABI_GNU {
            return Err(Error::UnsupportedOsAbi);
        }
        let elf_type = match u16::from_le_bytes([ehdr[16], ehdr[17]]) {
            ET_EXEC => ElfType::Exec,
            ET_DYN => ElfType::Dyn,
            _ => return Err(Error::UnsupportedType),
        };
        if u16::from_le_bytes([ehdr[18], ehdr[19]]) != EM_X86_64 {
            return Err(Error::UnsupportedMachine);
        }
        if u32::from_le_bytes([ehdr[20], ehdr[21], ehdr[22], ehdr[23]]) != u32::from(EV_CURRENT) {
            return Err(Error::UnsupportedVersion);
        }
        let entry =
            u64::from_le_bytes([ehdr[24], ehdr[25], ehdr[26], ehdr[27], ehdr[28], ehdr[29], ehdr[30], ehdr[31]]);
        let phoff =
            u64::from_le_bytes([ehdr[32], ehdr[33], ehdr[34], ehdr[35], ehdr[36], ehdr[37], ehdr[38], ehdr[39]]);
        if usize::from(u16::from_le_bytes([ehdr[52], ehdr[53]])) < EHDR_SIZE {
            return Err(Error::BadHeaderSize);
        }
        if usize::from(u16::from_le_bytes([ehdr[54], ehdr[55]])) != PHDR_SIZE {
            return Err(Error::BadPhentsize);
        }
        let phnum = u16::from_le_bytes([ehdr[56], ehdr[57]]);
        if phnum == PN_XNUM {
            return Err(Error::TooManyProgramHeaders);
        }
        // The table must lie inside the file.
        let phoff = usize::try_from(phoff).map_err(|_| Error::Truncated)?;
        let table_len = usize::from(phnum) * PHDR_SIZE;
        let table_end = phoff.checked_add(table_len).ok_or(Error::Truncated)?;
        if table_end > data.len() {
            return Err(Error::Truncated);
        }

        let mut elf = Elf {
            data,
            elf_type,
            os_abi,
            entry,
            phoff,
            phnum,
            load_count: 0,
            max_load_align: PAGE_SIZE,
            first_load_vaddr: 0,
            last_load_mem_end: 0,
            phdr_vaddr_cached: None,
            interp: None,
            phdr: None,
            dynamic: None,
            tls: None,
            gnu_stack: None,
        };
        let mut prev_load: Option<ProgramHeader> = None;
        let mut entry_ok = false;
        let mut phdr_in_mem = false;
        let mut table_vaddr: Option<u64> = None;
        let table_start_u64 = phoff as u64;
        let table_len_u64 = table_len as u64;
        let table_end_u64 = table_start_u64.checked_add(table_len_u64);
        for ph in elf.program_headers() {
            match ph.p_type {
                PT_LOAD => {
                    check_load(file_len, &ph, prev_load.as_ref())?;
                    elf.load_count += 1;
                    if elf.load_count > MAX_LOAD_SEGMENTS {
                        return Err(Error::TooManyLoadSegments);
                    }
                    if ph.align > elf.max_load_align {
                        elf.max_load_align = ph.align;
                    }
                    if !entry_ok && ph.contains(entry, 1) {
                        entry_ok = true;
                    }
                    if !phdr_in_mem
                        && let Some(p) = elf.phdr
                        && ph.contains(p.vaddr, table_len_u64)
                    {
                        phdr_in_mem = true;
                    }
                    if table_vaddr.is_none()
                        && let Some(end) = table_end_u64
                        && table_start_u64 >= ph.offset
                        && end <= ph.offset.saturating_add(ph.filesz)
                    {
                        table_vaddr = Some(ph.vaddr + (table_start_u64 - ph.offset));
                    }
                    if ph.memsz != 0 {
                        if prev_load.is_none() {
                            elf.first_load_vaddr = ph.vaddr;
                        }
                        elf.last_load_mem_end = ph.mem_end();
                        prev_load = Some(ph);
                    }
                }
                PT_INTERP => set_once(&mut elf.interp, interp_path(data, &ph)?)?,
                PT_PHDR => set_once(&mut elf.phdr, ph)?,
                PT_DYNAMIC => set_once(&mut elf.dynamic, ph)?,
                PT_TLS => {
                    if !valid_align(ph.align) {
                        return Err(Error::BadTls);
                    }
                    if ph.filesz > ph.memsz {
                        return Err(Error::FileSizeExceedsMemSize);
                    }
                    let tls = Tls { vaddr: ph.vaddr, filesz: ph.filesz, memsz: ph.memsz, align: ph.align };
                    set_once(&mut elf.tls, tls)?;
                }
                PT_GNU_STACK => set_once(&mut elf.gnu_stack, ph.flags)?,
                _ => {}
            }
        }
        if prev_load.is_none() {
            return Err(Error::NoLoadableSegments);
        }
        if !entry_ok {
            return Err(Error::BadEntry);
        }
        if let Some(phdr) = elf.phdr {
            if phdr.memsz < table_len_u64 || (!phdr_in_mem && !elf.in_memory(phdr.vaddr, table_len_u64)) {
                return Err(Error::BadPhdr);
            }
            elf.phdr_vaddr_cached = Some(phdr.vaddr);
        } else {
            elf.phdr_vaddr_cached = table_vaddr;
        }
        if let Some(tls) = elf.tls
            && tls.filesz != 0
            && !elf.in_file_image(tls.vaddr, tls.filesz)
        {
            return Err(Error::BadTls);
        }
        Ok(elf)
    }

    /// The whole file.
    pub const fn data(&self) -> &'a [u8] {
        self.data
    }

    /// `ET_EXEC` or `ET_DYN`.
    pub const fn elf_type(&self) -> ElfType {
        self.elf_type
    }

    /// `EI_OSABI`: [`ELFOSABI_SYSV`] or [`ELFOSABI_GNU`].
    pub const fn os_abi(&self) -> u8 {
        self.os_abi
    }

    /// `e_entry`, at its link-time address (add the load bias for `ET_DYN`).
    pub const fn entry(&self) -> u64 {
        self.entry
    }

    /// Number of program headers (`e_phnum`, the value of `AT_PHNUM`).
    pub const fn phnum(&self) -> u16 {
        self.phnum
    }

    /// Number of `PT_LOAD` program headers.
    pub const fn load_count(&self) -> usize {
        self.load_count
    }

    /// The raw program header table, for a loader that has to place a copy
    /// of it in memory (see [`LoadPlan::phdr`](crate::LoadPlan::phdr)).
    pub fn program_header_table(&self) -> &'a [u8] {
        let len = usize::from(self.phnum) * PHDR_SIZE;
        self.data.get(self.phoff..self.phoff + len).unwrap_or(&[])
    }

    /// All program headers, in file order.
    #[inline]
    pub fn program_headers(&self) -> ProgramHeaders<'a> {
        ProgramHeaders { chunks: self.program_header_table().chunks_exact(PHDR_SIZE) }
    }

    /// Cached maximum alignment across all `PT_LOAD` segments (at least `PAGE_SIZE`).
    #[inline]
    pub(crate) const fn max_load_align(&self) -> u64 {
        self.max_load_align
    }

    /// Cached link-time `p_vaddr` of the first non-empty `PT_LOAD` segment.
    #[inline]
    pub(crate) const fn first_load_vaddr(&self) -> u64 {
        self.first_load_vaddr
    }

    /// Cached link-time `mem_end` of the last non-empty `PT_LOAD` segment.
    #[inline]
    pub(crate) const fn last_load_mem_end(&self) -> u64 {
        self.last_load_mem_end
    }

    /// The `PT_LOAD` program headers, in file (and address) order.
    pub fn load_segments(&self) -> impl Iterator<Item = ProgramHeader> + use<'a> {
        self.program_headers().filter(|ph| ph.p_type == PT_LOAD)
    }

    /// The interpreter path from `PT_INTERP`, without its NUL; `None` for a
    /// static executable.
    pub const fn interp(&self) -> Option<&'a [u8]> {
        self.interp
    }

    /// Whether the image runs without a program interpreter.
    pub const fn is_static(&self) -> bool {
        self.interp.is_none()
    }

    /// The `PT_PHDR` program header, if any.
    pub const fn phdr_segment(&self) -> Option<ProgramHeader> {
        self.phdr
    }

    /// The `PT_DYNAMIC` program header, if any. A static-PIE has one (its
    /// startup code relocates itself from it); a classic static executable
    /// does not.
    pub const fn dynamic(&self) -> Option<ProgramHeader> {
        self.dynamic
    }

    /// The `PT_TLS` template, if any.
    pub const fn tls(&self) -> Option<Tls> {
        self.tls
    }

    /// `p_flags` of `PT_GNU_STACK`, if present.
    pub const fn gnu_stack(&self) -> Option<u32> {
        self.gnu_stack
    }

    /// Link-time address of the program header table in the memory image:
    /// `PT_PHDR`'s address if present, else found through the `PT_LOAD`
    /// segment whose file contents include the table (static executables
    /// usually have no `PT_PHDR`, but their first segment starts at file
    /// offset 0 and so maps the table). `None` if no segment maps it.
    #[inline]
    pub fn phdr_vaddr(&self) -> Option<u64> {
        self.phdr_vaddr_cached
    }

    /// Whether `[addr, addr + len)` lies inside one segment's memory image.
    fn in_memory(&self, addr: u64, len: u64) -> bool {
        self.load_segments().any(|ph| ph.contains(addr, len))
    }

    /// Whether `[addr, addr + len)` lies inside one segment's file-backed part.
    fn in_file_image(&self, addr: u64, len: u64) -> bool {
        self.load_segments().any(|ph| {
            let file_part = ProgramHeader { memsz: ph.filesz, ..ph };
            file_part.contains(addr, len)
        })
    }
}

/// Iterator over a validated program header table.
#[derive(Clone, Debug)]
pub struct ProgramHeaders<'a> {
    chunks: core::slice::ChunksExact<'a, u8>,
}

impl Iterator for ProgramHeaders<'_> {
    type Item = ProgramHeader;

    #[inline]
    fn next(&mut self) -> Option<ProgramHeader> {
        let chunk = self.chunks.next()?;
        let arr: &[u8; PHDR_SIZE] = chunk.try_into().ok()?;
        Some(ProgramHeader::from_bytes(arr))
    }
}

/// Records a segment that may occur only once.
fn set_once<T>(slot: &mut Option<T>, value: T) -> Result<(), Error> {
    match slot.replace(value) {
        Some(_) => Err(Error::DuplicateSegment),
        None => Ok(()),
    }
}

/// gABI: "Values 0 and 1 mean no alignment is required. Otherwise, p_align
/// should be a positive, integral power of 2."
const fn valid_align(align: u64) -> bool {
    align <= 1 || align.is_power_of_two()
}

/// Validates one `PT_LOAD` segment against the file and the previous one.
fn check_load(file_len: u64, ph: &ProgramHeader, prev: Option<&ProgramHeader>) -> Result<(), Error> {
    if ph.filesz > ph.memsz {
        return Err(Error::FileSizeExceedsMemSize);
    }
    if !valid_align(ph.align) {
        return Err(Error::BadAlignment);
    }
    // gABI: "p_vaddr should equal p_offset, modulo p_align". Both PAGE_SIZE
    // and valid p_align (> 1) are powers of two, so a single bitmask checks both.
    let mask = ph.align.max(PAGE_SIZE) - 1;
    if ((ph.vaddr ^ ph.offset) & mask) != 0 {
        return Err(Error::MisalignedSegment);
    }
    let file_end = ph.offset.checked_add(ph.filesz).ok_or(Error::AddressOverflow)?;
    if file_end > file_len {
        return Err(Error::Truncated);
    }
    // The end must leave room for rounding up to a page.
    let mem_end = ph.vaddr.checked_add(ph.memsz).ok_or(Error::AddressOverflow)?;
    crate::align_up(mem_end, PAGE_SIZE).ok_or(Error::AddressOverflow)?;
    if ph.memsz == 0 {
        return Ok(());
    }
    if let Some(prev) = prev {
        // gABI: "Loadable segment entries in the program header table appear
        // in ascending order, sorted on the p_vaddr member."
        if ph.vaddr < prev.vaddr {
            return Err(Error::SegmentsUnordered);
        }
        // Pages carry one protection each, so segments must not share one.
        // The previous end was checked to round up without overflow.
        if align_down(ph.vaddr, PAGE_SIZE) < crate::align_up(prev.mem_end(), PAGE_SIZE).unwrap_or(u64::MAX) {
            return Err(Error::SegmentsOverlap);
        }
    }
    Ok(())
}

/// Extracts and validates the interpreter path of `PT_INTERP`.
fn interp_path<'a>(data: &'a [u8], ph: &ProgramHeader) -> Result<&'a [u8], Error> {
    let start = usize::try_from(ph.offset).map_err(|_| Error::Truncated)?;
    let len = usize::try_from(ph.filesz).map_err(|_| Error::BadInterp)?;
    if !(2..=MAX_INTERP_LEN).contains(&len) {
        return Err(Error::BadInterp);
    }
    let bytes = data.get(start..start.checked_add(len).ok_or(Error::Truncated)?).ok_or(Error::Truncated)?;
    let (last, path) = bytes.split_last().ok_or(Error::BadInterp)?;
    if *last != 0 || path.contains(&0) {
        return Err(Error::BadInterp);
    }
    Ok(path)
}

pub(crate) fn u64_at(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(off..off.checked_add(8)?)?.try_into().ok()?))
}
