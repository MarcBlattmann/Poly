//! Base relocations (spec "The .reloc Section (Image Only)"): blocks of
//! 16-bit entries, each a 4-bit type and a 12-bit offset into the block's
//! 4 KiB page.

use crate::headers::{Bits, ImageInfo, OptionalHeader, Pe};
use crate::read::{put_u16, put_u32, put_u64, u16_at, u32_at, u64_at};
use crate::{Error, dir, machine, reloc_kind};

/// Size of a block header: page RVA and block size.
const BLOCK_HEADER: usize = 8;

/// One relocation: what to fix and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reloc {
    /// `IMAGE_REL_BASED_*`, see [`crate::reloc_kind`].
    pub kind: u8,
    pub rva: u32,
}

/// One block: relocations for one 4 KiB page.
#[derive(Clone, Copy, Debug)]
pub struct RelocBlock<'a> {
    pub page_rva: u32,
    entries: &'a [u8],
}

impl<'a> RelocBlock<'a> {
    pub fn len(&self) -> usize {
        self.entries.len() / 2
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn entries(&self) -> RelocEntries<'a> {
        RelocEntries { page_rva: self.page_rva, bytes: self.entries, pos: 0 }
    }
}

/// Iterator over a block's [`Reloc`]s (including `ABSOLUTE` padding).
#[derive(Clone, Debug)]
pub struct RelocEntries<'a> {
    page_rva: u32,
    bytes: &'a [u8],
    pos: usize,
}

impl Iterator for RelocEntries<'_> {
    type Item = Reloc;

    fn next(&mut self) -> Option<Reloc> {
        let e = u16_at(self.bytes, self.pos)?;
        self.pos += 2;
        Some(decode(self.page_rva, e))
    }
}

fn decode(page_rva: u32, entry: u16) -> Reloc {
    // `page_rva` is checked to leave room for the 12-bit offset.
    Reloc { kind: (entry >> 12) as u8, rva: page_rva.wrapping_add(u32::from(entry & 0xfff)) }
}

/// A block header found at `pos` in a relocation table.
struct BlockAt {
    page_rva: u32,
    entries: usize,
    count: usize,
    next: usize,
}

/// Reads the block at `pos`. `None` at the end of the table (fewer bytes
/// left than a block header, which covers padding).
fn block_at(table: &[u8], pos: usize) -> Result<Option<BlockAt>, Error> {
    if table.len().saturating_sub(pos) < BLOCK_HEADER {
        return Ok(None);
    }
    let page_rva = u32_at(table, pos).ok_or(Error::Truncated)?;
    let size = u32_at(table, pos + 4).ok_or(Error::Truncated)? as usize;
    if size < BLOCK_HEADER {
        return Err(Error::Malformed("relocation block smaller than its header"));
    }
    if size > table.len() - pos {
        return Err(Error::Truncated);
    }
    if page_rva > u32::MAX - 0xfff {
        return Err(Error::Malformed("relocation page past 4 GiB"));
    }
    Ok(Some(BlockAt { page_rva, entries: pos + BLOCK_HEADER, count: (size - BLOCK_HEADER) / 2, next: pos + size }))
}

/// Iterator over the blocks of a relocation table. It stops after the
/// first error.
#[derive(Clone, Debug)]
pub struct RelocBlocks<'a> {
    table: &'a [u8],
    pos: usize,
}

impl<'a> RelocBlocks<'a> {
    /// Iterates over a relocation table's bytes.
    pub fn new(table: &'a [u8]) -> Self {
        RelocBlocks { table, pos: 0 }
    }
}

impl<'a> Iterator for RelocBlocks<'a> {
    type Item = Result<RelocBlock<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        match block_at(self.table, self.pos) {
            Ok(Some(b)) => {
                self.pos = b.next;
                Some(Ok(RelocBlock { page_rva: b.page_rva, entries: &self.table[b.entries..b.entries + b.count * 2] }))
            }
            Ok(None) => None,
            Err(e) => {
                self.pos = self.table.len();
                Some(Err(e))
            }
        }
    }
}

impl<'a> Pe<'a> {
    /// The base relocation blocks, if the image has a relocation directory.
    pub fn relocations(&self) -> Result<Option<RelocBlocks<'a>>, Error> {
        let Some(d) = self.info().directory(dir::BASERELOC).filter(|d| d.size != 0) else { return Ok(None) };
        Ok(Some(RelocBlocks::new(self.view.slice(d.virtual_address, d.size as usize)?)))
    }
}

/// What [`relocate`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelocStats {
    /// Fix-ups written.
    pub applied: usize,
    /// `ABSOLUTE` entries (padding) skipped.
    pub skipped: usize,
}

/// Bytes a relocation of `kind` changes, if this machine uses it.
fn width(machine: u16, kind: u8) -> Option<usize> {
    match (machine, kind) {
        (_, reloc_kind::ABSOLUTE) => Some(0),
        (machine::AMD64 | machine::ARM64 | machine::I386, reloc_kind::HIGHLOW) => Some(4),
        (machine::AMD64 | machine::ARM64, reloc_kind::DIR64) => Some(8),
        (machine::I386, reloc_kind::HIGH | reloc_kind::LOW | reloc_kind::HIGHADJ) => Some(2),
        _ => None,
    }
}

/// Moves a mapped image from its header's `ImageBase` to `new_base`: adds
/// the difference to every location the relocation table names and stores
/// `new_base` in the header's `ImageBase`, so a later
/// [`Pe::parse_mapped`] of the image sees the new base.
///
/// `image` is laid out in memory (see [`crate::LoadPlan::map_into`]); the
/// relocation table is read from it. Supported types: `ABSOLUTE` (skipped),
/// `HIGHLOW` and `DIR64` for x64 and ARM64, and `ABSOLUTE`, `HIGH`, `LOW`,
/// `HIGHLOW` and `HIGHADJ` for x86. `HIGHADJ` takes two slots (spec: "The
/// low 16 bits of the 32-bit value are stored in the 16-bit word that
/// follows this base relocation"): the 32-bit value made of the field and
/// that word gets the difference, and the field its new high half, so a
/// carry out of the low half reaches it. Any other type fails the call with
/// [`Error::UnsupportedRelocation`] before anything is written: the table
/// is checked in full first. Additions wrap, as on the hardware.
pub fn relocate(image: &mut [u8], info: &ImageInfo, new_base: u64) -> Result<RelocStats, Error> {
    let delta = new_base.wrapping_sub(info.image_base());
    if delta == 0 {
        return Ok(RelocStats::default());
    }
    if info.relocs_stripped() {
        return Err(Error::RelocsStripped);
    }
    let machine = info.machine();
    if !matches!(machine, machine::AMD64 | machine::ARM64 | machine::I386) {
        return Err(Error::UnsupportedMachine(machine));
    }
    if info.bits() == Bits::Pe32 && new_base > u64::from(u32::MAX) {
        return Err(Error::BadVa(new_base));
    }
    let base_field = (info.nt_offset as usize)
        .checked_add(4 + crate::headers::FileHeader::SIZE + OptionalHeader::image_base_offset(info.bits()))
        .ok_or(Error::Truncated)?;
    let base_width = info.bits().pointer_size();
    if base_field.checked_add(base_width).is_none_or(|e| e > image.len()) {
        return Err(Error::Truncated);
    }

    let mut stats = RelocStats::default();
    if let Some(d) = info.directory(dir::BASERELOC).filter(|d| d.size != 0) {
        let start = d.virtual_address as usize;
        let end = start.checked_add(d.size as usize).ok_or(Error::BadRva(d.virtual_address))?;
        if end > image.len() {
            return Err(Error::BadRva(d.virtual_address));
        }
        // Pass 1: every entry is a type we apply, inside the image, and a
        // HIGHADJ has its second slot. Also detect whether any fix-up overlaps
        // the relocation table itself (virtually never in real PEs).
        let mut overlaps_table = false;
        let is_64 = matches!(machine, machine::AMD64 | machine::ARM64);
        for block in RelocBlocks::new(&image[start..end]) {
            let block = block?;
            let page = block.page_rva as usize;
            let block_fits = is_64 && page.saturating_add(0x1008) <= image.len();
            let page_touches_table = page.saturating_add(0x1008) > start && page < end;
            if block_fits && !page_touches_table {
                for chunk in block.entries.chunks_exact(2) {
                    let entry = u16::from_le_bytes([chunk[0], chunk[1]]);
                    let kind = (entry >> 12) as u8;
                    if !matches!(kind, reloc_kind::DIR64 | reloc_kind::ABSOLUTE | reloc_kind::HIGHLOW) {
                        let r = decode(block.page_rva, entry);
                        return Err(Error::UnsupportedRelocation { kind: r.kind, rva: r.rva });
                    }
                }
            } else {
                let mut entries = block.entries();
                while let Some(r) = entries.next() {
                    let w = check(image.len(), machine, r)?;
                    if w > 0 {
                        let at = r.rva as usize;
                        if at + w > start && at < end {
                            overlaps_table = true;
                        }
                    }
                    if r.kind == reloc_kind::HIGHADJ && entries.next().is_none() {
                        return Err(Error::Malformed("HIGHADJ without its low half"));
                    }
                }
            }
        }
        // Pass 2: apply. When no relocation modifies the relocation table itself
        // (verified in Pass 1), apply AMD64/ARM64 blocks directly using split
        // slices without per-entry bounds/type re-validation.
        if !overlaps_table && is_64 {
            let mut pos = start;
            while pos + BLOCK_HEADER <= end {
                let page_rva = u32::from_le_bytes([image[pos], image[pos + 1], image[pos + 2], image[pos + 3]]);
                let size =
                    u32::from_le_bytes([image[pos + 4], image[pos + 5], image[pos + 6], image[pos + 7]]) as usize;
                let entries_start = pos + BLOCK_HEADER;
                let entries_end = entries_start + ((size - BLOCK_HEADER) / 2) * 2;
                let page = page_rva as usize;
                if page.saturating_add(0x1008) <= start {
                    let (before, table_part) = image.split_at_mut(start);
                    let page_slice = &mut before[page..page + 0x1008];
                    let rel_entries = &table_part[entries_start - start..entries_end - start];
                    apply_block64(page_slice, rel_entries, delta, &mut stats);
                } else if page >= end && page.saturating_add(0x1008) <= image.len() {
                    let (table_part, after) = image.split_at_mut(end);
                    let rel_entries = &table_part[entries_start..entries_end];
                    let page_slice = &mut after[page - end..page - end + 0x1008];
                    apply_block64(page_slice, rel_entries, delta, &mut stats);
                } else {
                    let mut off = entries_start;
                    while off < entries_end {
                        let entry = u16::from_le_bytes([image[off], image[off + 1]]);
                        off += 2;
                        let kind = (entry >> 12) as u8;
                        let at = page + (entry & 0xfff) as usize;
                        match kind {
                            reloc_kind::DIR64 => {
                                let v = u64::from_le_bytes(image[at..at + 8].try_into().expect("8"));
                                image[at..at + 8].copy_from_slice(&v.wrapping_add(delta).to_le_bytes());
                                stats.applied += 1;
                            }
                            reloc_kind::HIGHLOW => {
                                let v = u32::from_le_bytes(image[at..at + 4].try_into().expect("4"));
                                image[at..at + 4].copy_from_slice(&v.wrapping_add(delta as u32).to_le_bytes());
                                stats.applied += 1;
                            }
                            _ => stats.skipped += 1,
                        }
                    }
                }
                pos += size;
            }
        } else {
            let mut pos = start;
            while let Some(b) = block_at(&image[..end], pos)? {
                let mut i = 0;
                while i < b.count {
                    let entry = u16_at(image, b.entries + 2 * i).ok_or(Error::Truncated)?;
                    i += 1;
                    let r = decode(b.page_rva, entry);
                    let at = r.rva as usize;
                    let ok = match (check(image.len(), machine, r)?, r.kind) {
                        (0, _) => {
                            stats.skipped += 1;
                            continue;
                        }
                        (_, reloc_kind::HIGHADJ) => {
                            let low = u16_at(image, b.entries + 2 * i)
                                .ok_or(Error::Malformed("HIGHADJ without its low half"))?;
                            i += 1;
                            u16_at(image, at).and_then(|high| {
                                let full = (u32::from(high) << 16 | u32::from(low)).wrapping_add(delta as u32);
                                put_u16(image, at, (full >> 16) as u16)
                            })
                        }
                        (_, reloc_kind::DIR64) => {
                            u64_at(image, at).and_then(|v| put_u64(image, at, v.wrapping_add(delta)))
                        }
                        (_, reloc_kind::HIGHLOW) => {
                            u32_at(image, at).and_then(|v| put_u32(image, at, v.wrapping_add(delta as u32)))
                        }
                        (_, reloc_kind::HIGH) => {
                            u16_at(image, at).and_then(|v| put_u16(image, at, v.wrapping_add((delta >> 16) as u16)))
                        }
                        _ => u16_at(image, at).and_then(|v| put_u16(image, at, v.wrapping_add(delta as u16))),
                    };
                    ok.ok_or(Error::BadRva(r.rva))?;
                    stats.applied += 1;
                }
                pos = b.next;
            }
        }
    }

    let stored = match info.bits() {
        Bits::Pe32Plus => put_u64(image, base_field, new_base),
        Bits::Pe32 => put_u32(image, base_field, new_base as u32),
    };
    stored.ok_or(Error::Truncated)?;
    Ok(stats)
}

/// Apply one validated AMD64/ARM64 relocation block to a 4104-byte (`0x1008`) page slice.
#[inline]
fn apply_block64(page_slice: &mut [u8], entries: &[u8], delta: u64, stats: &mut RelocStats) {
    let mut applied = 0usize;
    let mut skipped = 0usize;
    for chunk in entries.chunks_exact(2) {
        let entry = u16::from_le_bytes([chunk[0], chunk[1]]);
        let kind = (entry >> 12) as u8;
        let off = (entry & 0xfff) as usize;
        if kind == reloc_kind::DIR64 {
            let slot = &mut page_slice[off..off + 8];
            let v = u64::from_le_bytes([slot[0], slot[1], slot[2], slot[3], slot[4], slot[5], slot[6], slot[7]]);
            slot.copy_from_slice(&v.wrapping_add(delta).to_le_bytes());
            applied += 1;
        } else if kind == reloc_kind::ABSOLUTE {
            skipped += 1;
        } else {
            let slot = &mut page_slice[off..off + 4];
            let v = u32::from_le_bytes([slot[0], slot[1], slot[2], slot[3]]);
            slot.copy_from_slice(&v.wrapping_add(delta as u32).to_le_bytes());
            applied += 1;
        }
    }
    stats.applied += applied;
    stats.skipped += skipped;
}

/// Checks one relocation and returns how many bytes it changes.
fn check(image_len: usize, machine: u16, r: Reloc) -> Result<usize, Error> {
    let w = width(machine, r.kind).ok_or(Error::UnsupportedRelocation { kind: r.kind, rva: r.rva })?;
    if w > 0 && (r.rva as usize).checked_add(w).is_none_or(|e| e > image_len) {
        return Err(Error::BadRva(r.rva));
    }
    Ok(w)
}
