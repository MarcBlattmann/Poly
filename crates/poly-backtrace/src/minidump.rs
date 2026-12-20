//! Clean-room Windows minidump (`MDMP`) writer (`minidumpapiset.h`; Microsoft
//! Learn, "Minidump Format" / `MiniDumpWriteDump`).
//!
//! Produces a self-contained, spec-compliant minidump containing:
//! - `MINIDUMP_HEADER` (`MDMP` signature, version `0xA793`, stream directory RVA)
//! - `MINIDUMP_DIRECTORY` entries
//! - `SystemInfoStream` (7): architecture, OS version (10.0.26200 NT Workstation)
//! - `ModuleListStream` (4): base, size, checksum, timestamp, `MINIDUMP_STRING`
//!   name, and `VS_FIXEDFILEINFO` signature
//! - `ThreadListStream` (3): optional thread list (may be empty)
//! - `ExceptionStream` (6): optional exception record when crash info is passed
//! - `MiscInfoStream` (15): process ID (`MINIDUMP_MISC1_PROCESS_ID`)
//!
//! All integers are explicitly encoded little-endian so output is identical on
//! every host architecture and has zero uninitialized padding.

use alloc::vec;
use alloc::vec::Vec;

/// `MINIDUMP_SIGNATURE` (`"MDMP"` in little-endian ASCII, `minidumpapiset.h`).
pub const MINIDUMP_SIGNATURE: u32 = 0x504D_444D;
/// `MINIDUMP_VERSION` (`minidumpapiset.h`).
pub const MINIDUMP_VERSION: u32 = 0x0000_A793;

/// `MINIDUMP_STREAM_TYPE` values (`minidumpapiset.h`).
pub mod stream_type {
    pub const UNUSED: u32 = 0;
    pub const THREAD_LIST: u32 = 3;
    pub const MODULE_LIST: u32 = 4;
    pub const MEMORY_LIST: u32 = 5;
    pub const EXCEPTION: u32 = 6;
    pub const SYSTEM_INFO: u32 = 7;
    pub const MISC_INFO: u32 = 15;
}

/// `PROCESSOR_ARCHITECTURE_*` (`winnt.h`).
pub mod arch {
    pub const INTEL: u16 = 0;
    pub const AMD64: u16 = 9;
    pub const ARM64: u16 = 12;
}

/// `VER_NT_WORKSTATION` / `VER_PLATFORM_WIN32_NT` / `VER_SUITE_SINGLEUSERTS` (`winnt.h`).
const VER_NT_WORKSTATION: u8 = 1;
const VER_PLATFORM_WIN32_NT: u32 = 2;
const VER_SUITE_SINGLEUSERTS: u16 = 0x0100;
/// `MINIDUMP_MISC1_PROCESS_ID` (`minidumpapiset.h`).
const MINIDUMP_MISC1_PROCESS_ID: u32 = 0x0000_0001;
/// `VS_FFI_SIGNATURE` / `VS_FFI_STRUCVERSION` (`verrsrc.h`).
const VS_FFI_SIGNATURE: u32 = 0xFEEF_04BD;
const VS_FFI_STRUCVERSION: u32 = 0x0001_0000;

const HEADER_SIZE: usize = 32;
const DIRECTORY_ENTRY_SIZE: usize = 12;
const SYSTEM_INFO_SIZE: usize = 56;
const MODULE_ENTRY_SIZE: usize = 108;
const THREAD_ENTRY_SIZE: usize = 48;
const EXCEPTION_STREAM_SIZE: usize = 168;
const MISC_INFO_SIZE: usize = 24;

/// A module entry recorded in `ModuleListStream`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleRecord {
    pub base: u64,
    pub size: u32,
    pub checksum: u32,
    pub timestamp: u32,
    /// Full path or module name as UTF-16 code units (without trailing NUL).
    pub name_utf16: Vec<u16>,
    /// Optional `(file_version_ms, file_version_ls)` for `VS_FIXEDFILEINFO`.
    pub version: Option<(u32, u32)>,
}

/// A minimal thread entry recorded in `ThreadListStream`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThreadRecord {
    pub thread_id: u32,
    pub suspend_count: u32,
    pub priority_class: u32,
    pub priority: u32,
    pub teb: u64,
    pub stack_start: u64,
    pub stack_size: u32,
}

/// Exception information recorded in `ExceptionStream` (when present).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExceptionInfo {
    pub thread_id: u32,
    pub exception_code: u32,
    pub exception_flags: u32,
    pub exception_record: u64,
    pub exception_address: u64,
    pub parameters: Vec<u64>,
}

/// Parameters controlling [`build_minidump`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MinidumpOptions {
    pub process_id: u32,
    pub timestamp: u32,
    pub dump_type: u64,
    pub processor_arch: u16,
    pub processor_count: u8,
    pub os_major: u32,
    pub os_minor: u32,
    pub os_build: u32,
    pub modules: Vec<ModuleRecord>,
    pub threads: Vec<ThreadRecord>,
    pub exception: Option<ExceptionInfo>,
}

impl Default for MinidumpOptions {
    fn default() -> Self {
        Self {
            process_id: 0,
            timestamp: 0,
            dump_type: 0,
            processor_arch: arch::AMD64,
            processor_count: 1,
            os_major: 10,
            os_minor: 0,
            os_build: 26200,
            modules: Vec::new(),
            threads: Vec::new(),
            exception: None,
        }
    }
}

fn push_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn push_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn write_u32(out: &mut [u8], at: usize, v: u32) {
    out[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn pad4(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

/// Append a `MINIDUMP_STRING` (`u32` byte length excluding NUL, UTF-16LE chars, trailing NUL)
/// and return its RVA (byte offset from start of file).
fn push_minidump_string(out: &mut Vec<u8>, units: &[u16]) -> u32 {
    pad4(out);
    let rva = out.len() as u32;
    let byte_len = units.len().saturating_mul(2) as u32;
    push_u32(out, byte_len);
    for &u in units {
        push_u16(out, u);
    }
    push_u16(out, 0);
    rva
}

/// Serialize a valid Windows minidump (`MDMP`) byte vector.
pub fn build_minidump(opts: &MinidumpOptions) -> Vec<u8> {
    let mut stream_count = 4usize; // SystemInfo, ModuleList, ThreadList, MiscInfo
    if opts.exception.is_some() {
        stream_count += 1;
    }

    let dir_rva = HEADER_SIZE as u32;
    let mut out = Vec::with_capacity(HEADER_SIZE + stream_count * DIRECTORY_ENTRY_SIZE + 512);

    // Reserve MINIDUMP_HEADER (32 bytes).
    push_u32(&mut out, MINIDUMP_SIGNATURE);
    push_u32(&mut out, MINIDUMP_VERSION);
    push_u32(&mut out, stream_count as u32);
    push_u32(&mut out, dir_rva);
    push_u32(&mut out, 0); // CheckSum
    push_u32(&mut out, opts.timestamp);
    push_u64(&mut out, opts.dump_type);
    debug_assert_eq!(out.len(), HEADER_SIZE);

    // Reserve MINIDUMP_DIRECTORY slots.
    let dir_start = out.len();
    out.resize(dir_start + stream_count * DIRECTORY_ENTRY_SIZE, 0);
    let mut dir_index = 0usize;
    let mut record_stream = |buf: &mut [u8], kind: u32, rva: u32, size: u32| {
        let off = dir_start + dir_index * DIRECTORY_ENTRY_SIZE;
        write_u32(buf, off, kind);
        write_u32(buf, off + 4, size);
        write_u32(buf, off + 8, rva);
        dir_index += 1;
    };

    // --- SystemInfoStream (7) ---
    let csd_rva = push_minidump_string(&mut out, &[]);
    pad4(&mut out);
    let sys_rva = out.len() as u32;
    push_u16(&mut out, opts.processor_arch);
    push_u16(&mut out, 6); // ProcessorLevel
    push_u16(&mut out, 0); // ProcessorRevision
    out.push(opts.processor_count.max(1));
    out.push(VER_NT_WORKSTATION);
    push_u32(&mut out, opts.os_major);
    push_u32(&mut out, opts.os_minor);
    push_u32(&mut out, opts.os_build);
    push_u32(&mut out, VER_PLATFORM_WIN32_NT);
    push_u32(&mut out, csd_rva);
    push_u16(&mut out, VER_SUITE_SINGLEUSERTS);
    push_u16(&mut out, 0); // Reserved2
    out.extend_from_slice(&[0u8; 24]); // CPU_INFORMATION
    debug_assert_eq!(out.len() - sys_rva as usize, SYSTEM_INFO_SIZE);
    record_stream(&mut out, stream_type::SYSTEM_INFO, sys_rva, SYSTEM_INFO_SIZE as u32);

    // --- ModuleListStream (4) ---
    let mut name_rvas = Vec::with_capacity(opts.modules.len());
    for m in &opts.modules {
        name_rvas.push(push_minidump_string(&mut out, &m.name_utf16));
    }
    pad4(&mut out);
    let mod_rva = out.len() as u32;
    push_u32(&mut out, opts.modules.len() as u32);
    for (m, name_rva) in opts.modules.iter().zip(name_rvas) {
        let entry_start = out.len();
        push_u64(&mut out, m.base);
        push_u32(&mut out, m.size);
        push_u32(&mut out, m.checksum);
        push_u32(&mut out, m.timestamp);
        push_u32(&mut out, name_rva);
        // VS_FIXEDFILEINFO (52 bytes).
        let (ver_ms, ver_ls) = m.version.unwrap_or((0, 0));
        push_u32(&mut out, VS_FFI_SIGNATURE);
        push_u32(&mut out, VS_FFI_STRUCVERSION);
        push_u32(&mut out, ver_ms);
        push_u32(&mut out, ver_ls);
        push_u32(&mut out, ver_ms);
        push_u32(&mut out, ver_ls);
        push_u32(&mut out, 0); // dwFileFlagsMask
        push_u32(&mut out, 0); // dwFileFlags
        push_u32(&mut out, 0x0004_0004); // VOS_NT_WINDOWS32
        push_u32(&mut out, 0); // dwFileType
        push_u32(&mut out, 0); // dwFileSubtype
        push_u32(&mut out, 0); // dwFileDateMS
        push_u32(&mut out, 0); // dwFileDateLS
        // CvRecord (8 bytes), MiscRecord (8 bytes), Reserved0, Reserved1.
        push_u64(&mut out, 0);
        push_u64(&mut out, 0);
        push_u64(&mut out, 0);
        push_u64(&mut out, 0);
        debug_assert_eq!(out.len() - entry_start, MODULE_ENTRY_SIZE);
    }
    let mod_size = (out.len() - mod_rva as usize) as u32;
    record_stream(&mut out, stream_type::MODULE_LIST, mod_rva, mod_size);

    // --- ThreadListStream (3) ---
    pad4(&mut out);
    let thr_rva = out.len() as u32;
    push_u32(&mut out, opts.threads.len() as u32);
    for t in &opts.threads {
        let entry_start = out.len();
        push_u32(&mut out, t.thread_id);
        push_u32(&mut out, t.suspend_count);
        push_u32(&mut out, t.priority_class);
        push_u32(&mut out, t.priority);
        push_u64(&mut out, t.teb);
        // MINIDUMP_MEMORY_DESCRIPTOR Stack: StartOfMemoryRange (u64) + Location (DataSize u32, Rva u32).
        push_u64(&mut out, t.stack_start);
        push_u32(&mut out, t.stack_size);
        push_u32(&mut out, 0);
        // ThreadContext MINIDUMP_LOCATION_DESCRIPTOR (DataSize u32, Rva u32).
        push_u32(&mut out, 0);
        push_u32(&mut out, 0);
        debug_assert_eq!(out.len() - entry_start, THREAD_ENTRY_SIZE);
    }
    let thr_size = (out.len() - thr_rva as usize) as u32;
    record_stream(&mut out, stream_type::THREAD_LIST, thr_rva, thr_size);

    // --- ExceptionStream (6, optional) ---
    if let Some(ex) = &opts.exception {
        pad4(&mut out);
        let ex_rva = out.len() as u32;
        push_u32(&mut out, ex.thread_id);
        push_u32(&mut out, 0); // __alignment
        // MINIDUMP_EXCEPTION (152 bytes).
        let rec_start = out.len();
        push_u32(&mut out, ex.exception_code);
        push_u32(&mut out, ex.exception_flags);
        push_u64(&mut out, ex.exception_record);
        push_u64(&mut out, ex.exception_address);
        let num_params = ex.parameters.len().min(15);
        push_u32(&mut out, num_params as u32);
        push_u32(&mut out, 0); // __unusedAlignment
        let mut params = vec![0u64; 15];
        for (i, &p) in ex.parameters.iter().take(15).enumerate() {
            params[i] = p;
        }
        for p in params {
            push_u64(&mut out, p);
        }
        debug_assert_eq!(out.len() - rec_start, 152);
        // ThreadContext descriptor (empty).
        push_u32(&mut out, 0);
        push_u32(&mut out, 0);
        debug_assert_eq!(out.len() - ex_rva as usize, EXCEPTION_STREAM_SIZE);
        record_stream(&mut out, stream_type::EXCEPTION, ex_rva, EXCEPTION_STREAM_SIZE as u32);
    }

    // --- MiscInfoStream (15) ---
    pad4(&mut out);
    let misc_rva = out.len() as u32;
    push_u32(&mut out, MISC_INFO_SIZE as u32);
    push_u32(&mut out, MINIDUMP_MISC1_PROCESS_ID);
    push_u32(&mut out, opts.process_id);
    push_u32(&mut out, 0); // ProcessCreateTime
    push_u32(&mut out, 0); // ProcessUserTime
    push_u32(&mut out, 0); // ProcessKernelTime
    debug_assert_eq!(out.len() - misc_rva as usize, MISC_INFO_SIZE);
    record_stream(&mut out, stream_type::MISC_INFO, misc_rva, MISC_INFO_SIZE as u32);

    out
}

/// Parsed view of a minidump header, useful for validation and tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParsedHeader {
    pub signature: u32,
    pub version: u32,
    pub stream_count: u32,
    pub directory_rva: u32,
    pub timestamp: u32,
    pub flags: u64,
}

/// Parse a `MINIDUMP_HEADER` from the beginning of `bytes`.
pub fn parse_header(bytes: &[u8]) -> Option<ParsedHeader> {
    if bytes.len() < HEADER_SIZE {
        return None;
    }
    let u32_at = |o: usize| -> Option<u32> { Some(u32::from_le_bytes(bytes[o..o + 4].try_into().ok()?)) };
    let u64_at = |o: usize| -> Option<u64> { Some(u64::from_le_bytes(bytes[o..o + 8].try_into().ok()?)) };
    Some(ParsedHeader {
        signature: u32_at(0)?,
        version: u32_at(4)?,
        stream_count: u32_at(8)?,
        directory_rva: u32_at(12)?,
        timestamp: u32_at(20)?,
        flags: u64_at(24)?,
    })
}

/// Look up a stream directory entry `(rva, size)` by `stream_type`.
pub fn find_stream(bytes: &[u8], kind: u32) -> Option<(u32, u32)> {
    let hdr = parse_header(bytes)?;
    if hdr.signature != MINIDUMP_SIGNATURE {
        return None;
    }
    let start = hdr.directory_rva as usize;
    for i in 0..hdr.stream_count as usize {
        let off = start.checked_add(i.checked_mul(DIRECTORY_ENTRY_SIZE)?)?;
        let end = off.checked_add(DIRECTORY_ENTRY_SIZE)?;
        if end > bytes.len() {
            return None;
        }
        let t = u32::from_le_bytes(bytes[off..off + 4].try_into().ok()?);
        let size = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().ok()?);
        let rva = u32::from_le_bytes(bytes[off + 8..off + 12].try_into().ok()?);
        if t == kind {
            let s_end = (rva as usize).checked_add(size as usize)?;
            if s_end > bytes.len() {
                return None;
            }
            return Some((rva, size));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn rd_u16(b: &[u8], at: usize) -> u16 {
        u16::from_le_bytes(b[at..at + 2].try_into().unwrap())
    }

    fn rd_u32(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    fn rd_u64(b: &[u8], at: usize) -> u64 {
        u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
    }

    #[test]
    fn builds_valid_mdmp_with_system_module_thread_misc_and_exception_streams() {
        let opts = MinidumpOptions {
            process_id: 4242,
            timestamp: 1_700_000_000,
            dump_type: 0x0000_0002,
            processor_arch: arch::AMD64,
            processor_count: 8,
            os_major: 10,
            os_minor: 0,
            os_build: 26200,
            modules: alloc::vec![ModuleRecord {
                base: 0x0000_7FF6_0000_0000,
                size: 0x0010_0000,
                checksum: 0x1234,
                timestamp: 99,
                name_utf16: utf16("C:\\app\\chrome.exe"),
                version: Some((0x0085_0000, 0x0001_0002)),
            }],
            threads: alloc::vec![ThreadRecord {
                thread_id: 101,
                suspend_count: 0,
                priority_class: 0x20,
                priority: 8,
                teb: 0x7000,
                stack_start: 0x8000,
                stack_size: 0x1000,
            }],
            exception: Some(ExceptionInfo {
                thread_id: 101,
                exception_code: 0xC000_0005,
                exception_flags: 0,
                exception_record: 0,
                exception_address: 0x0000_7FF6_0000_1234,
                parameters: alloc::vec![0, 0xDEAD_BEEF],
            }),
        };

        let dump = build_minidump(&opts);
        let hdr = parse_header(&dump).unwrap();
        assert_eq!(&dump[..4], b"MDMP");
        assert_eq!(hdr.signature, MINIDUMP_SIGNATURE);
        assert_eq!(hdr.version & 0xFFFF, MINIDUMP_VERSION);
        assert_eq!(hdr.stream_count, 5);
        assert_eq!(hdr.directory_rva, 32);
        assert_eq!(hdr.timestamp, 1_700_000_000);
        assert_eq!(hdr.flags, 2);

        // SystemInfoStream
        let (rva, size) = find_stream(&dump, stream_type::SYSTEM_INFO).unwrap();
        assert_eq!(size, SYSTEM_INFO_SIZE as u32);
        let s = rva as usize;
        assert_eq!(rd_u16(&dump, s), arch::AMD64);
        assert_eq!(dump[s + 6], 8);
        assert_eq!(dump[s + 7], VER_NT_WORKSTATION);
        assert_eq!(rd_u32(&dump, s + 8), 10);
        assert_eq!(rd_u32(&dump, s + 12), 0);
        assert_eq!(rd_u32(&dump, s + 16), 26200);
        assert_eq!(rd_u32(&dump, s + 20), VER_PLATFORM_WIN32_NT);

        // ModuleListStream
        let (rva, size) = find_stream(&dump, stream_type::MODULE_LIST).unwrap();
        assert_eq!(size, (4 + MODULE_ENTRY_SIZE) as u32);
        let m = rva as usize;
        assert_eq!(rd_u32(&dump, m), 1);
        assert_eq!(rd_u64(&dump, m + 4), 0x0000_7FF6_0000_0000);
        assert_eq!(rd_u32(&dump, m + 12), 0x0010_0000);
        assert_eq!(rd_u32(&dump, m + 16), 0x1234);
        assert_eq!(rd_u32(&dump, m + 20), 99);
        let name_rva = rd_u32(&dump, m + 24) as usize;
        let name_bytes = rd_u32(&dump, name_rva) as usize;
        let expected_name = utf16("C:\\app\\chrome.exe");
        assert_eq!(name_bytes, expected_name.len() * 2);
        let decoded: Vec<u16> = (0..expected_name.len()).map(|i| rd_u16(&dump, name_rva + 4 + i * 2)).collect();
        assert_eq!(decoded, expected_name);
        // VS_FIXEDFILEINFO signature at entry offset 24.
        assert_eq!(rd_u32(&dump, m + 4 + 24), VS_FFI_SIGNATURE);
        assert_eq!(rd_u32(&dump, m + 4 + 32), 0x0085_0000);
        assert_eq!(rd_u32(&dump, m + 4 + 36), 0x0001_0002);

        // ThreadListStream
        let (rva, size) = find_stream(&dump, stream_type::THREAD_LIST).unwrap();
        assert_eq!(size, (4 + THREAD_ENTRY_SIZE) as u32);
        assert_eq!(rd_u32(&dump, rva as usize), 1);
        assert_eq!(rd_u32(&dump, rva as usize + 4), 101);

        // ExceptionStream
        let (rva, size) = find_stream(&dump, stream_type::EXCEPTION).unwrap();
        assert_eq!(size, EXCEPTION_STREAM_SIZE as u32);
        let e = rva as usize;
        assert_eq!(rd_u32(&dump, e), 101);
        assert_eq!(rd_u32(&dump, e + 8), 0xC000_0005);
        assert_eq!(rd_u64(&dump, e + 24), 0x0000_7FF6_0000_1234);
        assert_eq!(rd_u32(&dump, e + 32), 2);
        assert_eq!(rd_u64(&dump, e + 48), 0xDEAD_BEEF);

        // MiscInfoStream
        let (rva, size) = find_stream(&dump, stream_type::MISC_INFO).unwrap();
        assert_eq!(size, MISC_INFO_SIZE as u32);
        assert_eq!(rd_u32(&dump, rva as usize), MISC_INFO_SIZE as u32);
        assert_eq!(rd_u32(&dump, rva as usize + 4), MINIDUMP_MISC1_PROCESS_ID);
        assert_eq!(rd_u32(&dump, rva as usize + 8), 4242);
    }

    #[test]
    fn minimal_minidump_without_exception_or_modules_is_valid() {
        let dump = build_minidump(&MinidumpOptions { process_id: 7, ..Default::default() });
        let hdr = parse_header(&dump).unwrap();
        assert_eq!(hdr.signature, MINIDUMP_SIGNATURE);
        assert_eq!(hdr.stream_count, 4);
        assert!(find_stream(&dump, stream_type::SYSTEM_INFO).is_some());
        assert!(find_stream(&dump, stream_type::MODULE_LIST).is_some());
        assert!(find_stream(&dump, stream_type::THREAD_LIST).is_some());
        assert!(find_stream(&dump, stream_type::MISC_INFO).is_some());
        assert!(find_stream(&dump, stream_type::EXCEPTION).is_none());
    }
}
