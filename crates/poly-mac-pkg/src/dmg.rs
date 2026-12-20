//! macOS UDIF (`.dmg`) container reader and minimal read-only HFS+/HFSX
//! catalog reader for discovering and extracting `.app` bundles.
//!
//! Written strictly from public documentation:
//! - Apple UDIF `koly` 512-byte trailer layout
//! - XML plist `resource-fork` -> `blkx` array and `mish` chunk descriptors
//! - Apple Technical Note TN1150 (HFS+ / HFSX Volume Format)
//!
//! Never panics on corrupt or truncated images; all sector arithmetic and
//! slice accesses are checked and bounded by [`Limits`].

use alloc::collections::BTreeMap;
#[cfg(test)]
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::pkg::{
    InstallPlan, MacAppMetadata, PayloadEntry, PayloadKind, build_launchers, discover_apps, normalize_abs_dir,
};
use crate::xml::{self, plist_dict_get, plist_dict_str};
use crate::{Error, Limits};

/// Size of the UDIF `koly` trailer at the end of a `.dmg` file.
pub const KOLY_SIZE: usize = 512;
/// Magic signature of the UDIF trailer (`"koly"`).
pub const KOLY_MAGIC: [u8; 4] = *b"koly";
/// Magic signature of a `blkx` block descriptor (`"mish"`).
pub const MISH_MAGIC: [u8; 4] = *b"mish";
/// Header length of a `mish` descriptor before the 40-byte run table.
pub const MISH_HEADER_SIZE: usize = 204;
/// Byte length of each `mish` block run entry.
pub const MISH_RUN_SIZE: usize = 40;
/// Virtual sector size used by UDIF images.
pub const SECTOR_SIZE: usize = 512;

/// UDIF `mish` chunk entry type codes.
pub const BLKX_ZERO: u32 = 0x0000_0000;
pub const BLKX_RAW: u32 = 0x0000_0001;
pub const BLKX_IGNORE: u32 = 0x0000_0002;
pub const BLKX_ZLIB: u32 = 0x8000_0005;
pub const BLKX_BZIP2: u32 = 0x8000_0006;
pub const BLKX_COMMENT: u32 = 0x7fff_fffe;
pub const BLKX_END: u32 = 0xffff_ffff;

/// HFS+ / HFSX volume header byte offset inside a volume image.
const HFS_VOLUME_HEADER_OFFSET: usize = 1024;
const HFS_PLUS_SIG: [u8; 2] = *b"H+";
const HFSX_SIG: [u8; 2] = *b"HX";
const HFS_ROOT_FOLDER_CNID: u32 = 2;
const HFS_REC_FOLDER: u16 = 0x0001;
const HFS_REC_FILE: u16 = 0x0002;
const BT_NODE_LEAF: i8 = -1;
const BT_NODE_HEADER: i8 = 1;
const S_IFMT: u32 = 0o170000;
const S_IFLNK: u32 = 0o120000;

/// Parsed 512-byte UDIF `koly` trailer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KolyTrailer {
    pub version: u32,
    pub header_size: u32,
    pub flags: u32,
    pub running_data_fork_offset: u64,
    pub data_fork_offset: u64,
    pub data_fork_length: u64,
    pub rsrc_fork_offset: u64,
    pub rsrc_fork_length: u64,
    pub segment_number: u32,
    pub segment_count: u32,
    pub xml_offset: u64,
    pub xml_length: u64,
    pub image_variant: u32,
    pub sector_count: u64,
}

/// One 40-byte run entry inside a `mish` descriptor table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlkxRun {
    pub entry_type: u32,
    pub comment: u32,
    pub sector_start: u64,
    pub sector_count: u64,
    pub comp_offset: u64,
    pub comp_length: u64,
}

/// One parsed `blkx` partition descriptor from the UDIF XML plist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlkxPartition {
    pub name: String,
    pub id: Option<String>,
    pub cf_name: Option<String>,
    pub sector_number: u64,
    pub sector_count: u64,
    pub data_offset: u64,
    pub runs: Vec<BlkxRun>,
}

/// Parsed UDIF `.dmg` container.
#[derive(Clone, Debug)]
pub struct DmgArchive<'a> {
    raw: &'a [u8],
    pub trailer: KolyTrailer,
    pub partitions: Vec<BlkxPartition>,
}

impl<'a> DmgArchive<'a> {
    /// Parse a UDIF `.dmg` image using default [`Limits`].
    pub fn parse(raw: &'a [u8]) -> Result<Self, Error> {
        Self::parse_with_limits(raw, &Limits::default())
    }

    /// Parse a UDIF `.dmg` image with explicit size limits.
    pub fn parse_with_limits(raw: &'a [u8], limits: &Limits) -> Result<Self, Error> {
        let trailer = parse_koly_trailer(raw)?;
        let xml_off =
            usize::try_from(trailer.xml_offset).map_err(|_| Error::LimitExceeded("DMG xml_offset overflow"))?;
        let xml_len =
            usize::try_from(trailer.xml_length).map_err(|_| Error::LimitExceeded("DMG xml_length overflow"))?;
        if xml_len > limits.max_xml_bytes {
            return Err(Error::LimitExceeded("DMG XML plist exceeds limit"));
        }
        let xml_end = xml_off.checked_add(xml_len).ok_or(Error::Truncated("DMG XML offset overflow"))?;
        let xml_bytes = raw.get(xml_off..xml_end).ok_or(Error::Truncated("DMG XML plist truncated"))?;

        let plist = xml::safe_parse_plist(xml_bytes)?;
        let mut partitions = Vec::new();
        if let Some(rsrc) = plist_dict_get(&plist, "resource-fork")
            && let Some(poly_cf::plist::Value::Array(blkx_items)) = plist_dict_get(rsrc, "blkx")
        {
            for item in blkx_items {
                if partitions.len() >= limits.max_entries {
                    return Err(Error::LimitExceeded("DMG partition count limit exceeded"));
                }
                let name = String::from(plist_dict_str(item, "Name").unwrap_or(""));
                let id = plist_dict_str(item, "ID").map(String::from);
                let cf_name = plist_dict_str(item, "CFName").map(String::from);
                let Some(poly_cf::plist::Value::Data(mish_bytes)) = plist_dict_get(item, "Data") else {
                    continue;
                };
                let (sector_number, sector_count, data_offset, runs) = parse_mish(mish_bytes, limits)?;
                partitions.push(BlkxPartition { name, id, cf_name, sector_number, sector_count, data_offset, runs });
            }
        }

        Ok(Self { raw, trailer, partitions })
    }

    /// Return a virtual sector reader over the partition at `index`.
    pub fn partition_reader(&self, index: usize) -> Result<DmgPartitionReader<'a>, Error> {
        let part = self.partitions.get(index).ok_or(Error::NotFound("DMG partition index out of range"))?;
        Ok(DmgPartitionReader {
            raw: self.raw,
            data_fork_offset: self.trailer.data_fork_offset,
            data_fork_length: self.trailer.data_fork_length,
            partition: part.clone(),
        })
    }

    /// Pick the most likely HFS+/HFSX partition index, if present.
    pub fn find_hfs_partition_index(&self) -> Option<usize> {
        self.partitions
            .iter()
            .position(|p| p.name.contains("Apple_HFS") || p.name.contains("HFS+"))
            .or_else(|| (self.partitions.len() == 1).then_some(0))
    }

    /// Inspect all `.app` bundles contained in the `.dmg`'s HFS+/HFSX volume
    /// and return extracted entries + metadata.
    pub fn read_apps(&self, limits: &Limits) -> Result<(Vec<MacAppMetadata>, Vec<PayloadEntry>), Error> {
        let candidates: Vec<usize> = if let Some(idx) = self.find_hfs_partition_index() {
            let mut v = vec![idx];
            for i in 0..self.partitions.len() {
                if i != idx {
                    v.push(i);
                }
            }
            v
        } else {
            return Err(Error::NotFound("DMG contains no blkx partitions"));
        };

        let mut last_err = Error::NotFound("no HFS+ volume found in DMG");
        let mut remaining_budget = limits.max_payload_bytes;
        for idx in candidates {
            let reader = self.partition_reader(idx)?;
            // Probe sector 2 (byte offset 1024) first so non-HFS+ partitions never allocate 256 MiB.
            if reader.partition().sector_count < 3 {
                continue;
            }
            let probe = match reader.read_sectors(2, 1, remaining_budget) {
                Ok(b) => b,
                Err(e) => {
                    last_err = e;
                    continue;
                }
            };
            if probe.get(..2).is_none_or(|sig| sig != HFS_PLUS_SIG && sig != HFSX_SIG) {
                continue;
            }
            let volume_bytes = match reader.read_all(remaining_budget) {
                Ok(b) => b,
                Err(e) => {
                    last_err = e;
                    continue;
                }
            };
            remaining_budget = remaining_budget.saturating_sub(volume_bytes.len());
            if is_hfs_plus(&volume_bytes) {
                let entries = read_hfs_plus_entries(&volume_bytes, limits)?;
                let apps = discover_apps(&entries)?;
                return Ok((apps, entries));
            }
        }
        Err(last_err)
    }

    /// Build a complete [`InstallPlan`] from the `.dmg` targeting `target_apps_dir`.
    pub fn build_install_plan(&self, target_apps_dir: &str, limits: &Limits) -> Result<InstallPlan, Error> {
        let root = normalize_abs_dir(target_apps_dir)?;
        let (apps, entries) = self.read_apps(limits)?;
        if apps.is_empty() {
            return Err(Error::NotFound("DMG volume contains no .app bundle"));
        }
        let primary = &apps[0];
        let package_id = primary.identifier.clone();
        let version = primary.version().map(String::from).unwrap_or_else(|| String::from("0.0.0"));
        let title = String::from(primary.label());
        let launchers = build_launchers(&apps, &root);

        Ok(InstallPlan { package_id, version, title, install_root: root, apps, launchers, entries })
    }
}

/// Block reader reconstructing virtual 512-byte sectors for one UDIF `blkx` partition.
#[derive(Clone, Debug)]
pub struct DmgPartitionReader<'a> {
    raw: &'a [u8],
    data_fork_offset: u64,
    data_fork_length: u64,
    partition: BlkxPartition,
}

impl DmgPartitionReader<'_> {
    pub fn partition(&self) -> &BlkxPartition {
        &self.partition
    }

    /// Total virtual byte length of this partition (`sector_count * 512`).
    pub fn byte_len(&self) -> Option<u64> {
        self.partition.sector_count.checked_mul(SECTOR_SIZE as u64)
    }

    /// Reconstruct the entire partition into a byte vector bounded by `max_bytes`.
    pub fn read_all(&self, max_bytes: usize) -> Result<Vec<u8>, Error> {
        let total = self.byte_len().ok_or(Error::LimitExceeded("DMG partition byte size overflow"))?;
        let total_usize = usize::try_from(total).map_err(|_| Error::LimitExceeded("DMG partition too large"))?;
        if total_usize > max_bytes {
            return Err(Error::LimitExceeded("DMG partition exceeds output limit"));
        }
        self.read_sectors(0, self.partition.sector_count, max_bytes)
    }

    /// Reconstruct `count` virtual 512-byte sectors starting at `start_sector`.
    pub fn read_sectors(&self, start_sector: u64, count: u64, max_bytes: usize) -> Result<Vec<u8>, Error> {
        let end_sector = start_sector.checked_add(count).ok_or(Error::LimitExceeded("DMG sector range overflow"))?;
        if end_sector > self.partition.sector_count {
            return Err(Error::Truncated("DMG sector read past end of partition"));
        }
        let out_len_u64 =
            count.checked_mul(SECTOR_SIZE as u64).ok_or(Error::LimitExceeded("DMG sector read size overflow"))?;
        let out_len = usize::try_from(out_len_u64).map_err(|_| Error::LimitExceeded("DMG sector read too large"))?;
        if out_len > max_bytes {
            return Err(Error::LimitExceeded("DMG sector read exceeds limit"));
        }

        let mut out = vec![0u8; out_len];
        for run in &self.partition.runs {
            match run.entry_type {
                BLKX_END => break,
                BLKX_COMMENT | BLKX_ZERO | BLKX_IGNORE => continue,
                BLKX_RAW | BLKX_ZLIB | BLKX_BZIP2 => {}
                _ => return Err(Error::UnsupportedFormat("unknown UDIF blkx run type")),
            }

            let run_end = run
                .sector_start
                .checked_add(run.sector_count)
                .ok_or(Error::CorruptData("DMG run sector range overflow"))?;
            let overlap_start = start_sector.max(run.sector_start);
            let overlap_end = end_sector.min(run_end);
            if overlap_start >= overlap_end {
                continue;
            }

            let decoded = self.decode_run(run, max_bytes)?;
            let expected_run_bytes = usize::try_from(
                run.sector_count
                    .checked_mul(SECTOR_SIZE as u64)
                    .ok_or(Error::LimitExceeded("DMG run byte size overflow"))?,
            )
            .map_err(|_| Error::LimitExceeded("DMG run byte size overflow"))?;
            if decoded.len() < expected_run_bytes {
                return Err(Error::CorruptData("DMG run decoded shorter than declared sector_count"));
            }

            let src_start = usize::try_from((overlap_start - run.sector_start) * SECTOR_SIZE as u64)
                .map_err(|_| Error::LimitExceeded("DMG run slice overflow"))?;
            let copy_len = usize::try_from((overlap_end - overlap_start) * SECTOR_SIZE as u64)
                .map_err(|_| Error::LimitExceeded("DMG copy length overflow"))?;
            let dst_start = usize::try_from((overlap_start - start_sector) * SECTOR_SIZE as u64)
                .map_err(|_| Error::LimitExceeded("DMG dest offset overflow"))?;

            let src = decoded
                .get(src_start..src_start.checked_add(copy_len).ok_or(Error::CorruptData("DMG src end overflow"))?)
                .ok_or(Error::CorruptData("DMG run source slice out of bounds"))?;
            let dst = out
                .get_mut(dst_start..dst_start.checked_add(copy_len).ok_or(Error::CorruptData("DMG dst end overflow"))?)
                .ok_or(Error::CorruptData("DMG run dest slice out of bounds"))?;
            dst.copy_from_slice(src);
        }

        Ok(out)
    }

    fn decode_run(&self, run: &BlkxRun, max_bytes: usize) -> Result<Vec<u8>, Error> {
        let base_off = self
            .data_fork_offset
            .checked_add(self.partition.data_offset)
            .and_then(|o| o.checked_add(run.comp_offset))
            .ok_or(Error::Truncated("DMG run offset overflow"))?;
        let end_off = base_off.checked_add(run.comp_length).ok_or(Error::Truncated("DMG run end overflow"))?;
        if self.data_fork_length > 0 {
            let fork_end = self
                .data_fork_offset
                .checked_add(self.data_fork_length)
                .ok_or(Error::Truncated("DMG data fork overflow"))?;
            if end_off > fork_end {
                return Err(Error::Truncated("DMG run extends past data_fork_length"));
            }
        }
        let s = usize::try_from(base_off).map_err(|_| Error::LimitExceeded("DMG run offset overflow"))?;
        let e = usize::try_from(end_off).map_err(|_| Error::LimitExceeded("DMG run end overflow"))?;
        let slice = self.raw.get(s..e).ok_or(Error::Truncated("DMG run bytes truncated"))?;

        let expected = usize::try_from(
            run.sector_count
                .checked_mul(SECTOR_SIZE as u64)
                .ok_or(Error::LimitExceeded("DMG run decoded size overflow"))?,
        )
        .map_err(|_| Error::LimitExceeded("DMG run decoded size overflow"))?;
        let limit = expected.max(SECTOR_SIZE).min(max_bytes);
        if expected > max_bytes {
            return Err(Error::LimitExceeded("DMG run exceeds output limit"));
        }

        match run.entry_type {
            BLKX_RAW => Ok(slice.to_vec()),
            BLKX_ZLIB => poly_compress::zlib(slice, limit).map_err(|err| match err {
                poly_compress::Error::TooLarge => Error::LimitExceeded("DMG zlib chunk exceeds limit"),
                poly_compress::Error::Corrupt => Error::CorruptData("corrupt DMG zlib chunk"),
                poly_compress::Error::Unsupported => Error::UnsupportedFormat("unsupported DMG zlib chunk"),
            }),
            BLKX_BZIP2 => Err(Error::UnsupportedFormat("DMG bzip2 chunks are not supported")),
            _ => Err(Error::UnsupportedFormat("unsupported DMG chunk type")),
        }
    }
}

/// Parse the 512-byte UDIF `koly` trailer at the end of `raw`.
pub fn parse_koly_trailer(raw: &[u8]) -> Result<KolyTrailer, Error> {
    if raw.len() < KOLY_SIZE {
        return Err(Error::Truncated("DMG file shorter than 512-byte koly trailer"));
    }
    let t = &raw[raw.len() - KOLY_SIZE..];
    if t[0..4] != KOLY_MAGIC {
        return Err(Error::InvalidFormat("missing UDIF 'koly' trailer signature"));
    }
    let header_size = read_be_u32(t, 8)?;
    if header_size != KOLY_SIZE as u32 {
        return Err(Error::InvalidFormat("unexpected UDIF koly header_size"));
    }
    Ok(KolyTrailer {
        version: read_be_u32(t, 4)?,
        header_size,
        flags: read_be_u32(t, 12)?,
        running_data_fork_offset: read_be_u64(t, 16)?,
        data_fork_offset: read_be_u64(t, 24)?,
        data_fork_length: read_be_u64(t, 32)?,
        rsrc_fork_offset: read_be_u64(t, 40)?,
        rsrc_fork_length: read_be_u64(t, 48)?,
        segment_number: read_be_u32(t, 56)?,
        segment_count: read_be_u32(t, 60)?,
        xml_offset: read_be_u64(t, 216)?,
        xml_length: read_be_u64(t, 224)?,
        image_variant: read_be_u32(t, 488)?,
        sector_count: read_be_u64(t, 492)?,
    })
}

/// Parse a `mish` block descriptor (`(sector_number, sector_count, data_offset, runs)`).
pub fn parse_mish(data: &[u8], limits: &Limits) -> Result<(u64, u64, u64, Vec<BlkxRun>), Error> {
    if data.len() < MISH_HEADER_SIZE {
        return Err(Error::Truncated("UDIF mish descriptor truncated"));
    }
    if data[0..4] != MISH_MAGIC {
        return Err(Error::InvalidFormat("bad UDIF mish signature"));
    }
    let sector_number = read_be_u64(data, 8)?;
    let sector_count = read_be_u64(data, 16)?;
    let data_offset = read_be_u64(data, 24)?;
    let run_count = read_be_u32(data, 200)? as usize;
    if run_count > limits.max_entries {
        return Err(Error::LimitExceeded("UDIF mish run count exceeds limit"));
    }
    let table_bytes = run_count.checked_mul(MISH_RUN_SIZE).ok_or(Error::LimitExceeded("mish run table overflow"))?;
    if MISH_HEADER_SIZE.checked_add(table_bytes).is_none_or(|end| end > data.len()) {
        return Err(Error::Truncated("UDIF mish run table truncated"));
    }

    let mut runs = Vec::with_capacity(run_count.min(1024));
    for i in 0..run_count {
        let off = MISH_HEADER_SIZE
            .checked_add(i.checked_mul(MISH_RUN_SIZE).ok_or(Error::LimitExceeded("mish run offset overflow"))?)
            .ok_or(Error::LimitExceeded("mish run offset overflow"))?;
        let chunk = data.get(off..off + MISH_RUN_SIZE).ok_or(Error::Truncated("UDIF mish run table truncated"))?;
        runs.push(BlkxRun {
            entry_type: read_be_u32(chunk, 0)?,
            comment: read_be_u32(chunk, 4)?,
            sector_start: read_be_u64(chunk, 8)?,
            sector_count: read_be_u64(chunk, 16)?,
            comp_offset: read_be_u64(chunk, 24)?,
            comp_length: read_be_u64(chunk, 32)?,
        });
    }

    Ok((sector_number, sector_count, data_offset, runs))
}

/// Returns `true` if `volume` contains an HFS+ (`H+`) or HFSX (`HX`) header at byte 1024.
pub fn is_hfs_plus(volume: &[u8]) -> bool {
    volume
        .get(HFS_VOLUME_HEADER_OFFSET..HFS_VOLUME_HEADER_OFFSET + 2)
        .is_some_and(|sig| sig == HFS_PLUS_SIG || sig == HFSX_SIG)
}

#[derive(Clone, Copy, Debug)]
struct HfsExtent {
    start_block: u32,
    block_count: u32,
}

#[derive(Clone, Debug)]
struct HfsNode {
    parent_id: u32,
    name: String,
    is_dir: bool,
    mode: u32,
    logical_size: u64,
    extents: [HfsExtent; 8],
}

/// Read all files, directories, and symlinks from a minimal HFS+/HFSX volume image.
pub fn read_hfs_plus_entries(volume: &[u8], limits: &Limits) -> Result<Vec<PayloadEntry>, Error> {
    let hdr = volume
        .get(HFS_VOLUME_HEADER_OFFSET..HFS_VOLUME_HEADER_OFFSET + 512)
        .ok_or(Error::Truncated("HFS+ volume header truncated"))?;
    if !(hdr[0..2] == HFS_PLUS_SIG || hdr[0..2] == HFSX_SIG) {
        return Err(Error::InvalidFormat("not an HFS+ or HFSX volume"));
    }
    let block_size = read_be_u32(hdr, 40)? as usize;
    if block_size < 512 || !block_size.is_power_of_two() {
        return Err(Error::InvalidFormat("invalid HFS+ allocation block size"));
    }
    let (catalog_size, catalog_extents) = read_fork_data(hdr, 272)?;
    let catalog_bytes = read_fork_bytes(volume, block_size, catalog_size, &catalog_extents, limits.max_payload_bytes)?;

    // Parse Catalog B-Tree header node (node 0).
    let node0 = catalog_bytes.get(..14).ok_or(Error::Truncated("HFS+ catalog header node truncated"))?;
    if node0[8] as i8 != BT_NODE_HEADER {
        return Err(Error::InvalidFormat("HFS+ catalog node 0 is not a header node"));
    }
    let header_rec = catalog_bytes.get(14..34).ok_or(Error::Truncated("HFS+ BTHeaderRec truncated"))?;
    let mut node_id = read_be_u32(header_rec, 10)?; // firstLeafNode at 24..28 in node => 10..14 in header_rec
    let node_size = read_be_u16(header_rec, 18)? as usize; // nodeSize at 32..34 in node => 18..20 in header_rec
    if node_size < 512 || !node_size.is_power_of_two() {
        return Err(Error::InvalidFormat("invalid HFS+ B-tree node_size"));
    }

    let mut nodes: BTreeMap<u32, HfsNode> = BTreeMap::new();
    let mut visited: alloc::collections::BTreeSet<u32> = alloc::collections::BTreeSet::new();
    while node_id != 0 {
        if visited.len() >= limits.max_entries {
            return Err(Error::LimitExceeded("HFS+ catalog B-tree node limit exceeded"));
        }
        if !visited.insert(node_id) {
            return Err(Error::CorruptData("cycle detected in HFS+ catalog leaf chain"));
        }
        let node_off =
            (node_id as usize).checked_mul(node_size).ok_or(Error::Truncated("HFS+ node offset overflow"))?;
        let node = catalog_bytes
            .get(node_off..node_off.checked_add(node_size).ok_or(Error::Truncated("HFS+ node end overflow"))?)
            .ok_or(Error::Truncated("HFS+ catalog node truncated"))?;

        let next_leaf = read_be_u32(node, 0)?;
        let kind = node[8] as i8;
        let num_records = read_be_u16(node, 10)? as usize;
        if kind == BT_NODE_LEAF {
            for r in 0..num_records {
                if nodes.len() >= limits.max_entries {
                    return Err(Error::LimitExceeded("HFS+ catalog entry count limit exceeded"));
                }
                let off_pos = node_size
                    .checked_sub(2 * (r + 1))
                    .ok_or(Error::CorruptData("HFS+ record offset table overflow"))?;
                let rec_off = read_be_u16(node, off_pos)? as usize;
                let rec_end_pos = node_size
                    .checked_sub(2 * (r + 2))
                    .ok_or(Error::CorruptData("HFS+ record offset table overflow"))?;
                let rec_end = read_be_u16(node, rec_end_pos)? as usize;
                if rec_off < 14 || rec_end < rec_off || rec_end > node_size {
                    return Err(Error::CorruptData("HFS+ leaf record bounds invalid"));
                }
                let rec = &node[rec_off..rec_end];
                if let Some((cnid, hfs_node)) = parse_catalog_leaf_record(rec)? {
                    nodes.insert(cnid, hfs_node);
                }
            }
        }
        node_id = next_leaf;
    }

    // Reconstruct paths from root folder CNID = 2 with a cumulative payload budget.
    let mut entries = Vec::new();
    let mut remaining_payload = limits.max_payload_bytes;
    for (&cnid, node) in &nodes {
        if cnid == HFS_ROOT_FOLDER_CNID || node.name.is_empty() {
            continue;
        }
        let Some(path) = build_hfs_path(cnid, &nodes) else {
            continue;
        };
        let is_symlink = !node.is_dir && (node.mode & S_IFMT) == S_IFLNK;
        if node.is_dir {
            entries.push(PayloadEntry {
                path,
                kind: PayloadKind::Directory,
                mode: if node.mode == 0 { 0o040755 } else { node.mode },
                data: Vec::new(),
                symlink_target: None,
            });
        } else if is_symlink {
            let target_bytes =
                read_fork_bytes(volume, block_size, node.logical_size, &node.extents, 4096.min(remaining_payload))?;
            remaining_payload = remaining_payload.saturating_sub(target_bytes.len());
            let target = String::from(
                core::str::from_utf8(&target_bytes)
                    .map_err(|_| Error::InvalidFormat("non-UTF-8 HFS+ symlink target"))?,
            );
            entries.push(PayloadEntry {
                path,
                kind: PayloadKind::Symlink,
                mode: node.mode,
                data: Vec::new(),
                symlink_target: Some(target),
            });
        } else {
            let data = read_fork_bytes(volume, block_size, node.logical_size, &node.extents, remaining_payload)?;
            remaining_payload = remaining_payload.saturating_sub(data.len());
            entries.push(PayloadEntry {
                path,
                kind: PayloadKind::File,
                mode: if node.mode == 0 { 0o100644 } else { node.mode },
                data,
                symlink_target: None,
            });
        }
    }

    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

fn parse_catalog_leaf_record(rec: &[u8]) -> Result<Option<(u32, HfsNode)>, Error> {
    if rec.len() < 8 {
        return Err(Error::Truncated("HFS+ catalog record too short"));
    }
    let key_len = read_be_u16(rec, 0)? as usize;
    let data_off = 2usize.checked_add(key_len).ok_or(Error::CorruptData("HFS+ key length overflow"))?;
    let data_off = if data_off % 2 == 1 { data_off + 1 } else { data_off };
    if data_off + 2 > rec.len() || key_len < 6 {
        return Err(Error::Truncated("HFS+ catalog key/data truncated"));
    }
    let parent_id = read_be_u32(rec, 2)?;
    let name_units = read_be_u16(rec, 6)? as usize;
    let name_bytes_end = 8usize
        .checked_add(name_units.checked_mul(2).ok_or(Error::CorruptData("HFS+ name length overflow"))?)
        .ok_or(Error::CorruptData("HFS+ name length overflow"))?;
    if name_bytes_end > 2 + key_len {
        return Err(Error::CorruptData("HFS+ name exceeds key_length"));
    }
    let name = decode_utf16_be(&rec[8..name_bytes_end])?;

    let body = &rec[data_off..];
    let rec_type = read_be_u16(body, 0)?;
    match rec_type {
        HFS_REC_FOLDER => {
            if body.len() < 88 {
                return Err(Error::Truncated("HFS+ folder record truncated"));
            }
            let cnid = read_be_u32(body, 8)?;
            let mode = read_be_u16(body, 42)? as u32;
            Ok(Some((
                cnid,
                HfsNode {
                    parent_id,
                    name,
                    is_dir: true,
                    mode,
                    logical_size: 0,
                    extents: [HfsExtent { start_block: 0, block_count: 0 }; 8],
                },
            )))
        }
        HFS_REC_FILE => {
            if body.len() < 168 {
                return Err(Error::Truncated("HFS+ file record truncated"));
            }
            let cnid = read_be_u32(body, 8)?;
            let mode = read_be_u16(body, 42)? as u32;
            let (logical_size, extents) = read_fork_data(body, 88)?;
            Ok(Some((cnid, HfsNode { parent_id, name, is_dir: false, mode, logical_size, extents })))
        }
        _ => Ok(None),
    }
}

fn build_hfs_path(cnid: u32, nodes: &BTreeMap<u32, HfsNode>) -> Option<String> {
    let mut parts = Vec::new();
    let mut cur = cnid;
    let mut hops = 0usize;
    while cur != HFS_ROOT_FOLDER_CNID {
        if hops >= xml::MAX_XML_DEPTH {
            return None;
        }
        hops += 1;
        let node = nodes.get(&cur)?;
        if node.name.is_empty() || node.name == ".." || node.name.contains('/') || node.name.contains('\0') {
            return None;
        }
        parts.push(node.name.as_str());
        cur = node.parent_id;
        if cur == 1 {
            // Parent of root (CNID 1).
            return None;
        }
    }
    parts.reverse();
    Some(parts.join("/"))
}

fn read_fork_data(buf: &[u8], offset: usize) -> Result<(u64, [HfsExtent; 8]), Error> {
    let fork = buf.get(offset..offset + 80).ok_or(Error::Truncated("HFS+ fork data truncated"))?;
    let logical_size = read_be_u64(fork, 0)?;
    let mut extents = [HfsExtent { start_block: 0, block_count: 0 }; 8];
    for (i, ext) in extents.iter_mut().enumerate() {
        let base = 16 + i * 8;
        ext.start_block = read_be_u32(fork, base)?;
        ext.block_count = read_be_u32(fork, base + 4)?;
    }
    Ok((logical_size, extents))
}

fn read_fork_bytes(
    volume: &[u8],
    block_size: usize,
    logical_size: u64,
    extents: &[HfsExtent; 8],
    max_bytes: usize,
) -> Result<Vec<u8>, Error> {
    let want = usize::try_from(logical_size).map_err(|_| Error::LimitExceeded("HFS+ fork size overflow"))?;
    if want > max_bytes {
        return Err(Error::LimitExceeded("HFS+ fork exceeds output limit"));
    }
    let mut out = Vec::with_capacity(want.min(volume.len()).min(64 * 1024));
    for ext in extents {
        if ext.block_count == 0 || out.len() >= want {
            break;
        }
        let byte_start =
            (ext.start_block as usize).checked_mul(block_size).ok_or(Error::Truncated("HFS+ extent start overflow"))?;
        let ext_len = (ext.block_count as usize)
            .checked_mul(block_size)
            .ok_or(Error::Truncated("HFS+ extent length overflow"))?;
        let byte_end = byte_start.checked_add(ext_len).ok_or(Error::Truncated("HFS+ extent end overflow"))?;
        let chunk = volume.get(byte_start..byte_end).ok_or(Error::Truncated("HFS+ extent truncated"))?;
        let take = (want - out.len()).min(chunk.len());
        out.extend_from_slice(&chunk[..take]);
    }
    if out.len() < want {
        return Err(Error::Truncated("HFS+ fork extents shorter than logical_size"));
    }
    Ok(out)
}

fn decode_utf16_be(bytes: &[u8]) -> Result<String, Error> {
    if !bytes.len().is_multiple_of(2) {
        return Err(Error::InvalidFormat("odd UTF-16BE string length in HFS+"));
    }
    let iter = bytes.chunks_exact(2).map(|p| u16::from_be_bytes([p[0], p[1]]));
    char::decode_utf16(iter)
        .collect::<Result<String, _>>()
        .map_err(|_| Error::InvalidFormat("invalid UTF-16BE code unit in HFS+"))
}

fn read_be_u16(buf: &[u8], off: usize) -> Result<u16, Error> {
    let b = buf.get(off..off + 2).ok_or(Error::Truncated("truncated u16"))?;
    Ok(u16::from_be_bytes([b[0], b[1]]))
}

fn read_be_u32(buf: &[u8], off: usize) -> Result<u32, Error> {
    let b = buf.get(off..off + 4).ok_or(Error::Truncated("truncated u32"))?;
    Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_be_u64(buf: &[u8], off: usize) -> Result<u64, Error> {
    let b = buf.get(off..off + 8).ok_or(Error::Truncated("truncated u64"))?;
    Ok(u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
}

/// Format a minimal valid HFS+ volume image containing `entries` (for host unit tests).
#[cfg(test)]
pub(crate) fn build_test_hfs_plus_volume(entries: &[PayloadEntry]) -> Vec<u8> {
    let block_size = 512usize;
    let node_size = 512usize;

    // Assign CNIDs starting at 16 (root is CNID 2).
    let mut next_cnid = 16u32;
    let mut dir_cnids: BTreeMap<String, u32> = BTreeMap::new();
    dir_cnids.insert(String::new(), HFS_ROOT_FOLDER_CNID);

    // Ensure all parent directories exist and have CNIDs.
    let mut all_dirs: Vec<(u32, u32, String, u32)> = Vec::new();
    let mut all_files: Vec<(u32, u32, String, u32, Vec<u8>)> = Vec::new();

    for entry in entries {
        let mut parent = String::new();
        let parts: Vec<&str> = entry.path.split('/').filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            continue;
        }
        let dir_depth = if entry.kind == PayloadKind::Directory { parts.len() } else { parts.len() - 1 };
        for (i, &seg) in parts.iter().take(dir_depth).enumerate() {
            let full = if parent.is_empty() { String::from(seg) } else { format!("{parent}/{seg}") };
            if !dir_cnids.contains_key(&full) {
                let p_cnid = *dir_cnids.get(&parent).unwrap();
                let cnid = next_cnid;
                next_cnid += 1;
                let mode =
                    if entry.kind == PayloadKind::Directory && i + 1 == parts.len() { entry.mode } else { 0o040755 };
                dir_cnids.insert(full.clone(), cnid);
                all_dirs.push((cnid, p_cnid, String::from(seg), mode));
            }
            parent = full;
        }
        if entry.kind != PayloadKind::Directory {
            let p_cnid = *dir_cnids.get(&parent).unwrap();
            let cnid = next_cnid;
            next_cnid += 1;
            let name = String::from(*parts.last().unwrap());
            let (mode, data) = match entry.kind {
                PayloadKind::Symlink => {
                    (S_IFLNK | (entry.mode & 0o7777), entry.symlink_target.as_deref().unwrap_or("").as_bytes().to_vec())
                }
                PayloadKind::File => (entry.mode, entry.data.clone()),
                PayloadKind::Directory => unreachable!(),
            };
            all_files.push((cnid, p_cnid, name, mode, data));
        }
    }

    // Reserve blocks: 0..2 boot, 2 volume header, 3.. catalog nodes, then file data.
    let mut leaf_records: Vec<Vec<u8>> = Vec::new();
    for (cnid, parent_id, name, mode) in &all_dirs {
        leaf_records.push(encode_folder_record(*parent_id, name, *cnid, *mode));
    }

    // Lay out leaf records into 512-byte nodes, packing as many as fit.
    let mut leaf_nodes: Vec<Vec<u8>> = Vec::new();
    let mut cur_node: Vec<Vec<u8>> = Vec::new();
    let mut cur_used = 14 + 2; // descriptor + sentinel offset

    let mut pending_file_records: Vec<(u32, u32, String, u32, Vec<u8>)> = all_files;
    // First reserve a generous file data start block after worst-case catalog size.
    let est_leaf_nodes = (all_dirs.len() + pending_file_records.len()).max(1);
    let catalog_start_block = 4u32;
    let catalog_node_count = 1 + est_leaf_nodes; // node 0 header + leaves
    let mut next_data_block = catalog_start_block + catalog_node_count as u32;
    let mut file_blobs: Vec<(u32, Vec<u8>)> = Vec::new();

    for (cnid, parent_id, name, mode, data) in pending_file_records.drain(..) {
        let block_count = if data.is_empty() { 0 } else { data.len().div_ceil(block_size) as u32 };
        let start_block = next_data_block;
        if block_count > 0 {
            file_blobs.push((start_block, data.clone()));
            next_data_block += block_count;
        }
        leaf_records.push(encode_file_record(
            parent_id,
            &name,
            cnid,
            mode,
            data.len() as u64,
            start_block,
            block_count,
        ));
    }

    for rec in leaf_records {
        let need = rec.len() + 2;
        if !cur_node.is_empty() && cur_used + need > node_size {
            leaf_nodes.push(encode_leaf_node(&cur_node, node_size, (leaf_nodes.len() + 2) as u32));
            cur_node.clear();
            cur_used = 14 + 2;
        }
        cur_used += need;
        cur_node.push(rec);
    }
    leaf_nodes.push(encode_leaf_node(&cur_node, node_size, 0));
    assert!(leaf_nodes.len() < catalog_node_count);

    let total_blocks = next_data_block + 2;
    let mut vol = vec![0u8; total_blocks as usize * block_size];

    // Write HFS+ Volume Header at offset 1024 (block 2).
    let vh = &mut vol[HFS_VOLUME_HEADER_OFFSET..HFS_VOLUME_HEADER_OFFSET + 512];
    vh[0..2].copy_from_slice(&HFS_PLUS_SIG);
    vh[2..4].copy_from_slice(&4u16.to_be_bytes());
    vh[40..44].copy_from_slice(&(block_size as u32).to_be_bytes());
    vh[44..48].copy_from_slice(&total_blocks.to_be_bytes());
    let cat_bytes_len = (catalog_node_count * node_size) as u64;
    vh[272..280].copy_from_slice(&cat_bytes_len.to_be_bytes());
    vh[284..288].copy_from_slice(&(catalog_node_count as u32).to_be_bytes());
    vh[288..292].copy_from_slice(&catalog_start_block.to_be_bytes());
    vh[292..296].copy_from_slice(&(catalog_node_count as u32).to_be_bytes());

    // Write Catalog B-tree header node (node 0).
    let cat_off = catalog_start_block as usize * block_size;
    let n0 = &mut vol[cat_off..cat_off + node_size];
    n0[8] = BT_NODE_HEADER as u8;
    n0[10..12].copy_from_slice(&1u16.to_be_bytes());
    n0[24..28].copy_from_slice(&1u32.to_be_bytes()); // firstLeafNode = 1
    n0[32..34].copy_from_slice(&(node_size as u16).to_be_bytes());

    // Write leaf nodes starting at node 1.
    for (i, leaf) in leaf_nodes.iter().enumerate() {
        let off = cat_off + (i + 1) * node_size;
        vol[off..off + node_size].copy_from_slice(leaf);
    }

    // Write file blobs.
    for (start_block, data) in file_blobs {
        let off = start_block as usize * block_size;
        vol[off..off + data.len()].copy_from_slice(&data);
    }

    vol
}

#[cfg(test)]
fn encode_hfs_key(parent_id: u32, name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let key_len = 4 + 2 + units.len() * 2;
    let mut k = Vec::with_capacity(2 + key_len);
    k.extend_from_slice(&(key_len as u16).to_be_bytes());
    k.extend_from_slice(&parent_id.to_be_bytes());
    k.extend_from_slice(&(units.len() as u16).to_be_bytes());
    for u in units {
        k.extend_from_slice(&u.to_be_bytes());
    }
    k
}

#[cfg(test)]
fn encode_folder_record(parent_id: u32, name: &str, cnid: u32, mode: u32) -> Vec<u8> {
    let mut r = encode_hfs_key(parent_id, name);
    let mut body = [0u8; 88];
    body[0..2].copy_from_slice(&HFS_REC_FOLDER.to_be_bytes());
    body[8..12].copy_from_slice(&cnid.to_be_bytes());
    body[42..44].copy_from_slice(&(mode as u16).to_be_bytes());
    r.extend_from_slice(&body);
    r
}

#[cfg(test)]
fn encode_file_record(
    parent_id: u32,
    name: &str,
    cnid: u32,
    mode: u32,
    logical_size: u64,
    start_block: u32,
    block_count: u32,
) -> Vec<u8> {
    let mut r = encode_hfs_key(parent_id, name);
    let mut body = [0u8; 248];
    body[0..2].copy_from_slice(&HFS_REC_FILE.to_be_bytes());
    body[8..12].copy_from_slice(&cnid.to_be_bytes());
    body[42..44].copy_from_slice(&(mode as u16).to_be_bytes());
    body[88..96].copy_from_slice(&logical_size.to_be_bytes());
    body[100..104].copy_from_slice(&block_count.to_be_bytes());
    body[104..108].copy_from_slice(&start_block.to_be_bytes());
    body[108..112].copy_from_slice(&block_count.to_be_bytes());
    r.extend_from_slice(&body);
    r
}

#[cfg(test)]
fn encode_leaf_node(records: &[Vec<u8>], node_size: usize, next_leaf: u32) -> Vec<u8> {
    let mut node = vec![0u8; node_size];
    node[0..4].copy_from_slice(&next_leaf.to_be_bytes());
    node[8] = BT_NODE_LEAF as u8;
    node[10..12].copy_from_slice(&(records.len() as u16).to_be_bytes());
    let mut cursor = 14usize;
    for (i, rec) in records.iter().enumerate() {
        let off_pos = node_size - 2 * (i + 1);
        node[off_pos..off_pos + 2].copy_from_slice(&(cursor as u16).to_be_bytes());
        node[cursor..cursor + rec.len()].copy_from_slice(rec);
        cursor += rec.len();
    }
    let sentinel_pos = node_size - 2 * (records.len() + 1);
    node[sentinel_pos..sentinel_pos + 2].copy_from_slice(&(cursor as u16).to_be_bytes());
    node
}
