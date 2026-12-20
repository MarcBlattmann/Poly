//! Pure-Rust GPT (GUID Partition Table) writer and round-trip validator.
//!
//! Implements the UEFI Specification (v2.10 §5.2 Protective MBR, §5.3 GPT):
//! - Protective MBR at LBA 0 (type `0xEE`, signature `0x55AA`)
//! - Primary GPT header at LBA 1 and partition entry array at LBA 2
//! - Backup partition entry array and backup GPT header at the last LBA
//! - Real IEEE 802.3 CRC32 (reflected polynomial `0xEDB88320`)
//! - 1 MiB alignment, 512 MiB EFI System Partition (FAT32), Linux ext4 root
//! - Works directly on any [`DiskStorage`] (real block device, file, or
//!   in-memory [`MemoryDisk`]) without allocating the full disk image in RAM.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

/// Partition alignment boundary: 1 MiB.
pub const ALIGN_BYTES: u64 = 1024 * 1024;
/// Default EFI System Partition size: 512 MiB.
pub const ESP_SIZE_BYTES: u64 = 512 * 1024 * 1024;
/// GPT signature (`"EFI PART"`).
pub const GPT_SIGNATURE: &[u8; 8] = b"EFI PART";
/// GPT revision 1.0 (`0x00010000`).
pub const GPT_REVISION: u32 = 0x0001_0000;
/// Standard GPT header size in bytes.
pub const GPT_HEADER_SIZE: u32 = 92;
/// Standard number of partition entries.
pub const GPT_ENTRY_COUNT: u32 = 128;
/// Standard size of one partition entry in bytes.
pub const GPT_ENTRY_SIZE: u32 = 128;
/// Total size of the standard partition entry array in bytes (16 KiB).
pub const GPT_ENTRY_ARRAY_BYTES: usize = (GPT_ENTRY_COUNT * GPT_ENTRY_SIZE) as usize;
/// Protective MBR partition type byte.
pub const PROTECTIVE_MBR_TYPE: u8 = 0xEE;
/// MBR boot signature.
pub const MBR_SIGNATURE: [u8; 2] = [0x55, 0xAA];

/// UEFI EFI System Partition Type GUID: `C12A7328-F81F-11D2-BA4B-00A0C93EC93B`.
pub const ESP_TYPE_GUID: Guid =
    Guid::from_fields(0xC12A_7328, 0xF81F, 0x11D2, [0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B]);

/// Linux filesystem data (ext4 root) Type GUID: `0FC63DAF-8483-4772-8E79-3D69D8477DE4`.
pub const LINUX_ROOT_TYPE_GUID: Guid =
    Guid::from_fields(0x0FC6_3DAF, 0x8483, 0x4772, [0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47, 0x7D, 0xE4]);

/// Reflected IEEE 802.3 CRC-32 lookup table (polynomial `0xEDB88320`).
const fn make_crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            bit += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

static CRC32_TABLE: [u32; 256] = make_crc32_table();

/// Compute the standard IEEE 802.3 CRC-32 checksum used by UEFI GPT headers
/// and partition entry arrays (check value for `b"123456789"` is `0xCBF43926`).
pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c = CRC32_TABLE[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

/// A 128-bit GUID stored in UEFI mixed-endian wire format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Guid {
    bytes: [u8; 16],
}

impl Guid {
    /// Construct from RFC 4122 fields (encoding data1/data2/data3 little-endian).
    pub const fn from_fields(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Self {
        let d1 = data1.to_le_bytes();
        let d2 = data2.to_le_bytes();
        let d3 = data3.to_le_bytes();
        Guid {
            bytes: [
                d1[0], d1[1], d1[2], d1[3], d2[0], d2[1], d3[0], d3[1], data4[0], data4[1], data4[2], data4[3],
                data4[4], data4[5], data4[6], data4[7],
            ],
        }
    }

    /// Construct directly from UEFI mixed-endian on-disk bytes.
    pub const fn from_bytes_le(bytes: [u8; 16]) -> Self {
        Guid { bytes }
    }

    /// Return the UEFI mixed-endian on-disk bytes.
    pub const fn to_bytes_le(self) -> [u8; 16] {
        self.bytes
    }

    /// Derive a deterministic UUIDv4-tagged GUID from a seed and tag (useful
    /// for reproducible builds and tests without requiring ambient randomness).
    pub fn deterministic(seed: &[u8], tag: u64) -> Self {
        let h1 = crc32_ieee(seed);
        let mut tagged = Vec::with_capacity(seed.len() + 8);
        tagged.extend_from_slice(seed);
        tagged.extend_from_slice(&tag.to_le_bytes());
        let h2 = crc32_ieee(&tagged);
        tagged.push(0xA5);
        let h3 = crc32_ieee(&tagged);
        tagged.push(0x5A);
        let h4 = crc32_ieee(&tagged);

        let d1 = h1;
        let d2 = (h2 & 0xFFFF) as u16;
        let d3 = (((h2 >> 16) as u16) & 0x0FFF) | 0x4000; // version 4
        let mut d4 = [0u8; 8];
        d4[..4].copy_from_slice(&h3.to_le_bytes());
        d4[4..].copy_from_slice(&h4.to_le_bytes());
        d4[0] = (d4[0] & 0x3F) | 0x80; // RFC 4122 variant 1
        Guid::from_fields(d1, d2, d3, d4)
    }

    /// Format as canonical uppercase RFC 4122 GUID string (`8-4-4-4-12`).
    pub fn to_guid_string(self) -> String {
        let d1 = u32::from_le_bytes([self.bytes[0], self.bytes[1], self.bytes[2], self.bytes[3]]);
        let d2 = u16::from_le_bytes([self.bytes[4], self.bytes[5]]);
        let d3 = u16::from_le_bytes([self.bytes[6], self.bytes[7]]);
        format!(
            "{d1:08X}-{d2:04X}-{d3:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
            self.bytes[8],
            self.bytes[9],
            self.bytes[10],
            self.bytes[11],
            self.bytes[12],
            self.bytes[13],
            self.bytes[14],
            self.bytes[15],
        )
    }

    /// Format as lowercase hyphenated PARTUUID string (for Linux `/etc/fstab` and cmdline).
    pub fn to_partuuid(self) -> String {
        let mut s = self.to_guid_string();
        s.make_ascii_lowercase();
        s
    }

    /// Parse a canonical `8-4-4-4-12` GUID string (case-insensitive).
    pub fn parse(s: &str) -> Result<Self, GptError> {
        let parts: Vec<&str> = s.split('-').collect();
        if parts.len() != 5
            || parts[0].len() != 8
            || parts[1].len() != 4
            || parts[2].len() != 4
            || parts[3].len() != 4
            || parts[4].len() != 12
        {
            return Err(GptError::InvalidGuid);
        }
        let d1 = u32::from_str_radix(parts[0], 16).map_err(|_| GptError::InvalidGuid)?;
        let d2 = u16::from_str_radix(parts[1], 16).map_err(|_| GptError::InvalidGuid)?;
        let d3 = u16::from_str_radix(parts[2], 16).map_err(|_| GptError::InvalidGuid)?;
        let d4_hi = u16::from_str_radix(parts[3], 16).map_err(|_| GptError::InvalidGuid)?;
        let d4_lo = u64::from_str_radix(parts[4], 16).map_err(|_| GptError::InvalidGuid)?;
        let mut d4 = [0u8; 8];
        d4[..2].copy_from_slice(&d4_hi.to_be_bytes());
        d4[2..].copy_from_slice(&d4_lo.to_be_bytes()[2..]);
        Ok(Guid::from_fields(d1, d2, d3, d4))
    }
}

impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_guid_string())
    }
}

/// Errors produced when planning, writing, or validating a GPT disk image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GptError {
    UnsupportedSectorSize,
    DiskTooSmall,
    InvalidGuid,
    IoError,
    InvalidMbrSignature,
    MissingProtectiveMbr,
    InvalidPrimarySignature,
    InvalidBackupSignature,
    InvalidRevision,
    InvalidHeaderSize,
    PrimaryHeaderCrcMismatch,
    BackupHeaderCrcMismatch,
    PrimaryEntriesCrcMismatch,
    BackupEntriesCrcMismatch,
    BackupEntriesMismatch,
    HeaderMismatch,
    InvalidBounds,
    UnalignedPartition,
    OverlappingPartitions,
    InvalidPartitionName,
}

impl GptError {
    /// Human-readable description of the error.
    pub const fn message(self) -> &'static str {
        match self {
            GptError::UnsupportedSectorSize => "Sector size must be 512 or 4096 bytes.",
            GptError::DiskTooSmall => "Disk is too small for a 512 MiB ESP and ext4 root partition.",
            GptError::InvalidGuid => "Invalid GUID format.",
            GptError::IoError => "Disk read or write failed.",
            GptError::InvalidMbrSignature => "Protective MBR signature 0x55AA is missing.",
            GptError::MissingProtectiveMbr => "Protective MBR entry (type 0xEE) is missing or invalid.",
            GptError::InvalidPrimarySignature => "Primary GPT signature \"EFI PART\" is missing.",
            GptError::InvalidBackupSignature => "Backup GPT signature \"EFI PART\" is missing.",
            GptError::InvalidRevision => "Unsupported GPT header revision.",
            GptError::InvalidHeaderSize => "Invalid GPT header size.",
            GptError::PrimaryHeaderCrcMismatch => "Primary GPT header CRC32 does not match.",
            GptError::BackupHeaderCrcMismatch => "Backup GPT header CRC32 does not match.",
            GptError::PrimaryEntriesCrcMismatch => "Primary GPT partition entries CRC32 does not match.",
            GptError::BackupEntriesCrcMismatch => "Backup GPT partition entries CRC32 does not match.",
            GptError::BackupEntriesMismatch => "Backup GPT partition entry array differs from primary.",
            GptError::HeaderMismatch => "Primary and backup GPT headers disagree on disk geometry or GUID.",
            GptError::InvalidBounds => "GPT header or partition LBA bounds are out of range.",
            GptError::UnalignedPartition => "GPT partition start LBA is not 1 MiB aligned.",
            GptError::OverlappingPartitions => "GPT partitions overlap.",
            GptError::InvalidPartitionName => "GPT partition name is not valid UTF-16LE.",
        }
    }
}

impl fmt::Display for GptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

/// Abstract read/write byte storage for a disk (real block device, file, or memory).
pub trait DiskStorage {
    /// Read `buf.len()` bytes starting at byte `offset`.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), GptError>;
    /// Write `data` starting at byte `offset`.
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), GptError>;
    /// Total disk capacity in bytes.
    fn size_bytes(&self) -> u64;
}

/// Sparse in-memory disk backed by 4 KiB pages, allowing full 8+ GiB GPT
/// layouts to be written and round-trip verified in a few KiB of RAM.
#[derive(Clone, Debug)]
pub struct MemoryDisk {
    size_bytes: u64,
    pages: BTreeMap<u64, [u8; 4096]>,
}

impl MemoryDisk {
    /// Create a zero-initialized sparse disk of `size_bytes`.
    pub fn new(size_bytes: u64) -> Self {
        MemoryDisk { size_bytes, pages: BTreeMap::new() }
    }

    /// Number of 4 KiB pages currently materialized in memory.
    pub fn allocated_pages(&self) -> usize {
        self.pages.len()
    }
}

impl DiskStorage for MemoryDisk {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), GptError> {
        let end = offset.checked_add(buf.len() as u64).ok_or(GptError::IoError)?;
        if end > self.size_bytes {
            return Err(GptError::IoError);
        }
        let mut remaining = buf.len();
        let mut cur_off = offset;
        let mut dst_pos = 0;
        while remaining > 0 {
            let page_idx = cur_off / 4096;
            let page_off = (cur_off % 4096) as usize;
            let chunk = remaining.min(4096 - page_off);
            if let Some(page) = self.pages.get(&page_idx) {
                buf[dst_pos..dst_pos + chunk].copy_from_slice(&page[page_off..page_off + chunk]);
            } else {
                buf[dst_pos..dst_pos + chunk].fill(0);
            }
            cur_off += chunk as u64;
            dst_pos += chunk;
            remaining -= chunk;
        }
        Ok(())
    }

    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), GptError> {
        let end = offset.checked_add(data.len() as u64).ok_or(GptError::IoError)?;
        if end > self.size_bytes {
            return Err(GptError::IoError);
        }
        let mut remaining = data.len();
        let mut cur_off = offset;
        let mut src_pos = 0;
        while remaining > 0 {
            let page_idx = cur_off / 4096;
            let page_off = (cur_off % 4096) as usize;
            let chunk = remaining.min(4096 - page_off);
            let page = self.pages.entry(page_idx).or_insert([0u8; 4096]);
            page[page_off..page_off + chunk].copy_from_slice(&data[src_pos..src_pos + chunk]);
            cur_off += chunk as u64;
            src_pos += chunk;
            remaining -= chunk;
        }
        Ok(())
    }

    fn size_bytes(&self) -> u64 {
        self.size_bytes
    }
}

/// Also allow writing/validating directly on a plain dense `Vec<u8>` buffer.
impl DiskStorage for Vec<u8> {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), GptError> {
        let start = usize::try_from(offset).map_err(|_| GptError::IoError)?;
        let end = start.checked_add(buf.len()).ok_or(GptError::IoError)?;
        if end > self.len() {
            return Err(GptError::IoError);
        }
        buf.copy_from_slice(&self[start..end]);
        Ok(())
    }

    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), GptError> {
        let start = usize::try_from(offset).map_err(|_| GptError::IoError)?;
        let end = start.checked_add(data.len()).ok_or(GptError::IoError)?;
        if end > self.len() {
            return Err(GptError::IoError);
        }
        self[start..end].copy_from_slice(data);
        Ok(())
    }

    fn size_bytes(&self) -> u64 {
        self.len() as u64
    }
}

/// One planned GPT partition entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartitionSpec {
    pub type_guid: Guid,
    pub unique_guid: Guid,
    pub first_lba: u64,
    pub last_lba: u64,
    pub attributes: u64,
    pub name: String,
}

impl PartitionSpec {
    /// Number of sectors occupied by this partition (inclusive bounds).
    pub const fn sector_count(&self) -> u64 {
        self.last_lba - self.first_lba + 1
    }

    /// Size of this partition in bytes.
    pub const fn size_bytes(&self, sector_size: u32) -> u64 {
        self.sector_count() * sector_size as u64
    }
}

/// Complete planned GPT layout for a Poly installation disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GptLayout {
    pub total_bytes: u64,
    pub sector_size: u32,
    pub total_lbas: u64,
    pub disk_guid: Guid,
    pub first_usable_lba: u64,
    pub last_usable_lba: u64,
    pub primary_entries_lba: u64,
    pub backup_entries_lba: u64,
    pub backup_header_lba: u64,
    pub esp: PartitionSpec,
    pub root: PartitionSpec,
}

impl GptLayout {
    /// Plan Poly's standard GPT layout:
    /// - Protective MBR at LBA 0
    /// - 1 MiB aligned 512 MiB EFI System Partition (`EFI System`)
    /// - 1 MiB aligned Linux ext4 root partition (`Poly Root`) filling the disk
    pub fn plan_poly(
        total_bytes: u64,
        sector_size: u32,
        disk_guid: Guid,
        esp_guid: Guid,
        root_guid: Guid,
    ) -> Result<Self, GptError> {
        if !matches!(sector_size, 512 | 4096) {
            return Err(GptError::UnsupportedSectorSize);
        }
        let sec = sector_size as u64;
        let total_lbas = total_bytes / sec;
        let entry_sectors = (GPT_ENTRY_ARRAY_BYTES as u64).div_ceil(sec);
        let align_lbas = ALIGN_BYTES / sec;
        let esp_lbas = ESP_SIZE_BYTES / sec;

        // LBA 0: protective MBR
        // LBA 1: primary GPT header
        // LBA 2..2+entry_sectors: primary entries
        // last_lba - entry_sectors .. last_lba: backup entries
        // last_lba: backup header
        let primary_entries_lba = 2;
        let first_usable_lba = primary_entries_lba + entry_sectors;
        if total_lbas <= first_usable_lba + entry_sectors + 2 {
            return Err(GptError::DiskTooSmall);
        }
        let backup_header_lba = total_lbas - 1;
        let backup_entries_lba = backup_header_lba - entry_sectors;
        let last_usable_lba = backup_entries_lba - 1;

        let esp_first = align_lbas.max(first_usable_lba.next_multiple_of(align_lbas));
        let esp_last = esp_first.checked_add(esp_lbas - 1).ok_or(GptError::DiskTooSmall)?;
        let root_first = (esp_last + 1).next_multiple_of(align_lbas);
        // Reserve trailing slack down to a 1 MiB boundary when space permits.
        let usable_end_exclusive = last_usable_lba + 1;
        let aligned_end_exclusive = (usable_end_exclusive / align_lbas) * align_lbas;
        let root_end_exclusive =
            if aligned_end_exclusive > root_first { aligned_end_exclusive } else { usable_end_exclusive };
        if root_end_exclusive <= root_first || esp_last > last_usable_lba {
            return Err(GptError::DiskTooSmall);
        }
        let root_last = root_end_exclusive - 1;
        // Require at least 512 MiB for the root partition even in minimal synthetic GPT tests.
        if (root_last - root_first + 1) * sec < ESP_SIZE_BYTES {
            return Err(GptError::DiskTooSmall);
        }

        Ok(GptLayout {
            total_bytes,
            sector_size,
            total_lbas,
            disk_guid,
            first_usable_lba,
            last_usable_lba,
            primary_entries_lba,
            backup_entries_lba,
            backup_header_lba,
            esp: PartitionSpec {
                type_guid: ESP_TYPE_GUID,
                unique_guid: esp_guid,
                first_lba: esp_first,
                last_lba: esp_last,
                attributes: 0,
                name: String::from("EFI System"),
            },
            root: PartitionSpec {
                type_guid: LINUX_ROOT_TYPE_GUID,
                unique_guid: root_guid,
                first_lba: root_first,
                last_lba: root_last,
                attributes: 0,
                name: String::from("Poly Root"),
            },
        })
    }

    /// Encode the protective MBR sector (LBA 0).
    pub fn build_protective_mbr(&self) -> Vec<u8> {
        let mut mbr = vec![0u8; self.sector_size as usize];
        let entry = &mut mbr[446..462];
        entry[0] = 0x00; // non-bootable
        entry[1..4].copy_from_slice(&[0x00, 0x02, 0x00]); // start CHS (LBA 1)
        entry[4] = PROTECTIVE_MBR_TYPE;
        entry[5..8].copy_from_slice(&[0xFF, 0xFF, 0xFF]); // end CHS
        entry[8..12].copy_from_slice(&1u32.to_le_bytes()); // start LBA 1
        let span = self.total_lbas.saturating_sub(1).min(u32::MAX as u64) as u32;
        entry[12..16].copy_from_slice(&span.to_le_bytes());
        mbr[510..512].copy_from_slice(&MBR_SIGNATURE);
        mbr
    }

    /// Encode the 16 KiB partition entry array (entries 0 = ESP, 1 = Root).
    pub fn build_partition_entries(&self) -> Vec<u8> {
        let mut array = vec![0u8; GPT_ENTRY_ARRAY_BYTES];
        encode_entry(&mut array[0..128], &self.esp);
        encode_entry(&mut array[128..256], &self.root);
        array
    }

    /// Encode a GPT header sector (either primary or backup).
    pub fn build_header(&self, entries_crc32: u32, backup: bool) -> Vec<u8> {
        let mut sector = vec![0u8; self.sector_size as usize];
        let (my_lba, alt_lba, entries_lba) = if backup {
            (self.backup_header_lba, 1u64, self.backup_entries_lba)
        } else {
            (1u64, self.backup_header_lba, self.primary_entries_lba)
        };
        sector[0..8].copy_from_slice(GPT_SIGNATURE);
        sector[8..12].copy_from_slice(&GPT_REVISION.to_le_bytes());
        sector[12..16].copy_from_slice(&GPT_HEADER_SIZE.to_le_bytes());
        // [16..20] header CRC32 stays 0 while hashing
        sector[24..32].copy_from_slice(&my_lba.to_le_bytes());
        sector[32..40].copy_from_slice(&alt_lba.to_le_bytes());
        sector[40..48].copy_from_slice(&self.first_usable_lba.to_le_bytes());
        sector[48..56].copy_from_slice(&self.last_usable_lba.to_le_bytes());
        sector[56..72].copy_from_slice(&self.disk_guid.to_bytes_le());
        sector[72..80].copy_from_slice(&entries_lba.to_le_bytes());
        sector[80..84].copy_from_slice(&GPT_ENTRY_COUNT.to_le_bytes());
        sector[84..88].copy_from_slice(&GPT_ENTRY_SIZE.to_le_bytes());
        sector[88..92].copy_from_slice(&entries_crc32.to_le_bytes());
        let header_crc = crc32_ieee(&sector[0..GPT_HEADER_SIZE as usize]);
        sector[16..20].copy_from_slice(&header_crc.to_le_bytes());
        sector
    }

    /// Write protective MBR, primary header/entries, and backup entries/header to `storage`.
    pub fn write_to<D: DiskStorage>(&self, storage: &mut D) -> Result<(), GptError> {
        if storage.size_bytes() < self.total_bytes {
            return Err(GptError::DiskTooSmall);
        }
        let sec = self.sector_size as u64;
        let mbr = self.build_protective_mbr();
        let entries = self.build_partition_entries();
        let entries_crc = crc32_ieee(&entries);
        let primary_hdr = self.build_header(entries_crc, false);
        let backup_hdr = self.build_header(entries_crc, true);

        storage.write_at(0, &mbr)?;
        storage.write_at(sec, &primary_hdr)?;
        storage.write_at(self.primary_entries_lba * sec, &entries)?;
        storage.write_at(self.backup_entries_lba * sec, &entries)?;
        storage.write_at(self.backup_header_lba * sec, &backup_hdr)?;
        Ok(())
    }
}

/// Decoded GPT partition entry returned by [`validate_gpt`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedPartition {
    pub index: u32,
    pub type_guid: Guid,
    pub unique_guid: Guid,
    pub first_lba: u64,
    pub last_lba: u64,
    pub attributes: u64,
    pub name: String,
}

/// Verified GPT metadata returned by [`validate_gpt`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedGpt {
    pub sector_size: u32,
    pub total_lbas: u64,
    pub disk_guid: Guid,
    pub first_usable_lba: u64,
    pub last_usable_lba: u64,
    pub primary_header_crc32: u32,
    pub backup_header_crc32: u32,
    pub entries_crc32: u32,
    pub partitions: Vec<ParsedPartition>,
}

/// Read and strictly verify the protective MBR, primary GPT header + entries,
/// and backup GPT header + entries from `storage`.
pub fn validate_gpt<D: DiskStorage>(storage: &D, total_bytes: u64, sector_size: u32) -> Result<ParsedGpt, GptError> {
    if !matches!(sector_size, 512 | 4096) {
        return Err(GptError::UnsupportedSectorSize);
    }
    let sec = sector_size as u64;
    let total_lbas = total_bytes / sec;
    let entry_sectors = (GPT_ENTRY_ARRAY_BYTES as u64).div_ceil(sec);
    if total_lbas < 2 + entry_sectors * 2 + 1 {
        return Err(GptError::DiskTooSmall);
    }

    // 1. Protective MBR.
    let mut mbr = vec![0u8; sector_size as usize];
    storage.read_at(0, &mut mbr)?;
    if mbr[510..512] != MBR_SIGNATURE {
        return Err(GptError::InvalidMbrSignature);
    }
    let mbr_type = mbr[446 + 4];
    let mbr_start = u32::from_le_bytes([mbr[454], mbr[455], mbr[456], mbr[457]]);
    let mbr_len = u32::from_le_bytes([mbr[458], mbr[459], mbr[460], mbr[461]]);
    if mbr_type != PROTECTIVE_MBR_TYPE || mbr_start != 1 || mbr_len == 0 {
        return Err(GptError::MissingProtectiveMbr);
    }

    // 2. Primary and backup headers.
    let mut pri_sec = vec![0u8; sector_size as usize];
    let mut bak_sec = vec![0u8; sector_size as usize];
    storage.read_at(sec, &mut pri_sec)?;
    storage.read_at((total_lbas - 1) * sec, &mut bak_sec)?;

    let pri = parse_header(&pri_sec, false)?;
    let bak = parse_header(&bak_sec, true)?;

    if pri.my_lba != 1 || bak.my_lba != total_lbas - 1 || pri.alt_lba != bak.my_lba || bak.alt_lba != pri.my_lba {
        return Err(GptError::HeaderMismatch);
    }
    if pri.disk_guid != bak.disk_guid
        || pri.first_usable_lba != bak.first_usable_lba
        || pri.last_usable_lba != bak.last_usable_lba
        || pri.entry_count != bak.entry_count
        || pri.entry_size != bak.entry_size
        || pri.entries_crc32 != bak.entries_crc32
    {
        return Err(GptError::HeaderMismatch);
    }
    if pri.entry_count != GPT_ENTRY_COUNT || pri.entry_size != GPT_ENTRY_SIZE {
        return Err(GptError::InvalidHeaderSize);
    }
    if pri.first_usable_lba > pri.last_usable_lba || pri.last_usable_lba >= total_lbas {
        return Err(GptError::InvalidBounds);
    }

    // 3. Primary and backup partition entry arrays.
    let mut pri_entries = vec![0u8; GPT_ENTRY_ARRAY_BYTES];
    let mut bak_entries = vec![0u8; GPT_ENTRY_ARRAY_BYTES];
    storage.read_at(pri.entries_lba * sec, &mut pri_entries)?;
    storage.read_at(bak.entries_lba * sec, &mut bak_entries)?;

    let pri_crc = crc32_ieee(&pri_entries);
    if pri_crc != pri.entries_crc32 {
        return Err(GptError::PrimaryEntriesCrcMismatch);
    }
    let bak_crc = crc32_ieee(&bak_entries);
    if bak_crc != bak.entries_crc32 {
        return Err(GptError::BackupEntriesCrcMismatch);
    }
    if pri_entries != bak_entries {
        return Err(GptError::BackupEntriesMismatch);
    }

    // 4. Decode non-empty partition entries and check alignment & non-overlap.
    let align_lbas = ALIGN_BYTES / sec;
    let mut partitions = Vec::new();
    for i in 0..GPT_ENTRY_COUNT {
        let base = (i * GPT_ENTRY_SIZE) as usize;
        let entry = &pri_entries[base..base + GPT_ENTRY_SIZE as usize];
        let mut type_bytes = [0u8; 16];
        type_bytes.copy_from_slice(&entry[0..16]);
        if type_bytes == [0u8; 16] {
            continue;
        }
        let mut unique_bytes = [0u8; 16];
        unique_bytes.copy_from_slice(&entry[16..32]);
        let first_lba = u64::from_le_bytes(entry[32..40].try_into().unwrap());
        let last_lba = u64::from_le_bytes(entry[40..48].try_into().unwrap());
        let attributes = u64::from_le_bytes(entry[48..56].try_into().unwrap());
        if first_lba < pri.first_usable_lba || last_lba > pri.last_usable_lba || first_lba > last_lba {
            return Err(GptError::InvalidBounds);
        }
        if first_lba % align_lbas != 0 {
            return Err(GptError::UnalignedPartition);
        }
        let name = decode_utf16le_name(&entry[56..128])?;
        partitions.push(ParsedPartition {
            index: i + 1,
            type_guid: Guid::from_bytes_le(type_bytes),
            unique_guid: Guid::from_bytes_le(unique_bytes),
            first_lba,
            last_lba,
            attributes,
            name,
        });
    }

    // Overlap check (sorted copy by first_lba).
    let mut spans: Vec<(u64, u64)> = partitions.iter().map(|p| (p.first_lba, p.last_lba)).collect();
    spans.sort_unstable();
    for w in spans.windows(2) {
        if w[0].1 >= w[1].0 {
            return Err(GptError::OverlappingPartitions);
        }
    }

    Ok(ParsedGpt {
        sector_size,
        total_lbas,
        disk_guid: pri.disk_guid,
        first_usable_lba: pri.first_usable_lba,
        last_usable_lba: pri.last_usable_lba,
        primary_header_crc32: pri.header_crc32,
        backup_header_crc32: bak.header_crc32,
        entries_crc32: pri.entries_crc32,
        partitions,
    })
}

struct RawHeader {
    header_crc32: u32,
    my_lba: u64,
    alt_lba: u64,
    first_usable_lba: u64,
    last_usable_lba: u64,
    disk_guid: Guid,
    entries_lba: u64,
    entry_count: u32,
    entry_size: u32,
    entries_crc32: u32,
}

fn parse_header(sector: &[u8], backup: bool) -> Result<RawHeader, GptError> {
    if sector.len() < GPT_HEADER_SIZE as usize {
        return Err(GptError::InvalidHeaderSize);
    }
    if &sector[0..8] != GPT_SIGNATURE {
        return Err(if backup { GptError::InvalidBackupSignature } else { GptError::InvalidPrimarySignature });
    }
    let revision = u32::from_le_bytes(sector[8..12].try_into().unwrap());
    if revision != GPT_REVISION {
        return Err(GptError::InvalidRevision);
    }
    let header_size = u32::from_le_bytes(sector[12..16].try_into().unwrap());
    if header_size != GPT_HEADER_SIZE {
        return Err(GptError::InvalidHeaderSize);
    }
    let stored_crc = u32::from_le_bytes(sector[16..20].try_into().unwrap());
    let mut tmp = [0u8; GPT_HEADER_SIZE as usize];
    tmp.copy_from_slice(&sector[0..GPT_HEADER_SIZE as usize]);
    tmp[16..20].fill(0);
    let computed_crc = crc32_ieee(&tmp);
    if computed_crc != stored_crc {
        return Err(if backup { GptError::BackupHeaderCrcMismatch } else { GptError::PrimaryHeaderCrcMismatch });
    }
    let mut disk_guid = [0u8; 16];
    disk_guid.copy_from_slice(&sector[56..72]);
    Ok(RawHeader {
        header_crc32: stored_crc,
        my_lba: u64::from_le_bytes(sector[24..32].try_into().unwrap()),
        alt_lba: u64::from_le_bytes(sector[32..40].try_into().unwrap()),
        first_usable_lba: u64::from_le_bytes(sector[40..48].try_into().unwrap()),
        last_usable_lba: u64::from_le_bytes(sector[48..56].try_into().unwrap()),
        disk_guid: Guid::from_bytes_le(disk_guid),
        entries_lba: u64::from_le_bytes(sector[72..80].try_into().unwrap()),
        entry_count: u32::from_le_bytes(sector[80..84].try_into().unwrap()),
        entry_size: u32::from_le_bytes(sector[84..88].try_into().unwrap()),
        entries_crc32: u32::from_le_bytes(sector[88..92].try_into().unwrap()),
    })
}

fn encode_entry(buf: &mut [u8], spec: &PartitionSpec) {
    buf[0..16].copy_from_slice(&spec.type_guid.to_bytes_le());
    buf[16..32].copy_from_slice(&spec.unique_guid.to_bytes_le());
    buf[32..40].copy_from_slice(&spec.first_lba.to_le_bytes());
    buf[40..48].copy_from_slice(&spec.last_lba.to_le_bytes());
    buf[48..56].copy_from_slice(&spec.attributes.to_le_bytes());
    let mut pos = 56;
    for unit in spec.name.encode_utf16() {
        if pos + 2 > 128 {
            break;
        }
        buf[pos..pos + 2].copy_from_slice(&unit.to_le_bytes());
        pos += 2;
    }
}

fn decode_utf16le_name(buf: &[u8]) -> Result<String, GptError> {
    let mut units = Vec::with_capacity(buf.len() / 2);
    for chunk in buf.chunks_exact(2) {
        let u = u16::from_le_bytes([chunk[0], chunk[1]]);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    String::from_utf16(&units).map_err(|_| GptError::InvalidPartitionName)
}
