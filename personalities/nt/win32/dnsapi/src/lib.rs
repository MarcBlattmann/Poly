//! Our `dnsapi.dll` (ADR 0155): DNS queries, record parsing, name validation,
//! comparison, and buffer helpers over `poly_winsock::dns` and `ws2_32`.
//!
//! Exports: `DnsQuery_W`, `DnsQuery_A`, `DnsQuery_UTF8`, `DnsQueryEx`,
//! `DnsRecordListFree`, `DnsFree`, `DnsValidateName_W`, `DnsNameCompare_W`,
//! `DnsWriteQuestionToBuffer_W`, `DnsExtractRecordsFromMessage_W`,
//! `DnsIsZtEnabled`, `DnsFlushResolverCache`.
//!
//! Sources (clean room, `CLEAN_ROOM.md`): Microsoft Learn pages for each
//! function and structure; `windns.h`, `winerror.h`, RFC 1035, RFC 2782,
//! RFC 3596.

#![no_std]
#![allow(clippy::missing_safety_doc)]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU16, Ordering};
use poly_win32_netrt as rt;
use poly_winsock::consts::*;
use poly_winsock::dns::{self, DnsError, DnsRecord, RecordData};
use poly_winsock::{addr, resolve};

#[cfg_attr(target_arch = "x86", link(name = "ws2_32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ws2_32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn WSAStartup(version: u16, data: *mut u8) -> i32;
    fn WSACleanup() -> i32;
    fn socket(af: i32, ty: i32, protocol: i32) -> usize;
    fn closesocket(s: usize) -> i32;
    fn sendto(s: usize, buf: *const u8, len: i32, flags: i32, to: *const u8, tolen: i32) -> i32;
    fn recv(s: usize, buf: *mut u8, len: i32, flags: i32) -> i32;
    fn setsockopt(s: usize, level: i32, name: i32, value: *const u8, len: i32) -> i32;
}

const ERROR_SUCCESS: u32 = 0;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INVALID_DATA: u32 = 13;
const DNS_ERROR_RCODE_NAME_ERROR: u32 = 9003;
const DNS_ERROR_RCODE_SERVER_FAILURE: u32 = 9002;
const DNS_INFO_NO_RECORDS: u32 = 9501;

/// `DNS_FREE_TYPE` (`windns.h`).
const DNS_FREE_FLAT: u32 = 0;
const DNS_FREE_RECORD_LIST: u32 = 1;

/// `DNS_RECORD` header size (x64): `pNext`(8) + `pName`(8) + `wType`(2) + `wDataLength`(2) +
/// `Flags`(4) + `dwTtl`(4) + `dwReserved`(4) = 32 bytes.
const RECORD_HEADER: usize = 32;
/// `Flags.S.CharSet` values shifted to bits 3..5 (`windns.h`).
const CHARSET_UNICODE: u32 = 1 << 3;
const CHARSET_ANSI: u32 = 2 << 3;
const CHARSET_UTF8: u32 = 3 << 3;

/// `DNS_QUERY_OPTIONS` (`windns.h`).
const DNS_QUERY_NO_WIRE_QUERY: u32 = 0x10;
#[allow(dead_code)]
const DNS_QUERY_BYPASS_CACHE: u32 = 0x8;

/// Timeout per UDP query in milliseconds.
const DNS_TIMEOUT_MS: u32 = 2000;

static NEXT_TX_ID: AtomicU16 = AtomicU16::new(0x7100);

/// `DNS_RECORD` header layout prefix (common to A/W/UTF8).
#[repr(C)]
struct DnsRecordHeader {
    next: *mut u8,
    name: *mut u8,
    rtype: u16,
    data_len: u16,
    flags: u32,
    ttl: u32,
    reserved: u32,
}

#[derive(Clone, Copy)]
enum Width {
    Wide,
    Ansi,
}

impl Width {
    fn charset_flag(self) -> u32 {
        match self {
            Width::Wide => CHARSET_UNICODE,
            Width::Ansi => CHARSET_ANSI,
        }
    }

    fn encode(self, s: &str) -> Vec<u8> {
        match self {
            Width::Wide => s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect(),
            Width::Ansi => s.bytes().chain([0]).collect(),
        }
    }
}

unsafe fn cstr(p: *const u8) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let mut n = 0;
    // SAFETY: NUL-terminated byte string.
    let bytes = unsafe {
        while *p.add(n) != 0 {
            n += 1;
        }
        core::slice::from_raw_parts(p, n)
    };
    Some(String::from_utf8_lossy(bytes).into_owned())
}

/// Allocate a linked list of `DNS_RECORDW` or `DNS_RECORDA` blocks on the process heap.
/// Each block stores its own owner name and string data inline after the `Data` union so
/// `DnsRecordListFree` simply walks `pNext` and frees each block.
fn build_record_list(records: &[DnsRecord], width: Width) -> Result<*mut u8, u32> {
    let mut head: *mut u8 = core::ptr::null_mut();
    let mut tail: *mut u8 = core::ptr::null_mut();

    for rec in records {
        let name_bytes = width.encode(&rec.name);
        let (data_size, extra_strings): (usize, Vec<Vec<u8>>) = match &rec.data {
            RecordData::A(_) => (4, Vec::new()),
            RecordData::Aaaa(_) => (16, Vec::new()),
            RecordData::Cname(t) | RecordData::Ptr(t) => (8, alloc::vec![width.encode(t)]),
            RecordData::Txt(items) => {
                // `dwStringCount` (4, pad 4) + `pStringArray[items.len()]`.
                let ptr_bytes = 8 + items.len() * 8;
                let strs = items.iter().map(|s| width.encode(s)).collect();
                (ptr_bytes, strs)
            }
            RecordData::Srv { target, .. } => (16, alloc::vec![width.encode(target)]),
        };
        // Align inline string area to 8 bytes.
        let data_aligned = (data_size + 7) & !7;
        let strings_len: usize = name_bytes.len() + extra_strings.iter().map(Vec::len).sum::<usize>();
        let total = RECORD_HEADER + data_aligned + strings_len;
        let block = rt::heap_alloc(total);
        if block.is_null() {
            // SAFETY: list allocated in this function.
            unsafe { DnsRecordListFree(head, DNS_FREE_RECORD_LIST) };
            return Err(ERROR_NOT_ENOUGH_MEMORY);
        }

        // SAFETY: `block` is a fresh zeroed heap allocation of `total` bytes.
        unsafe {
            let mut str_at = block.add(RECORD_HEADER + data_aligned);
            core::ptr::copy_nonoverlapping(name_bytes.as_ptr(), str_at, name_bytes.len());
            let name_ptr = str_at;
            str_at = str_at.add(name_bytes.len());

            let flags = (rec.section & 0x3) | width.charset_flag();
            let hdr = DnsRecordHeader {
                next: core::ptr::null_mut(),
                name: name_ptr,
                rtype: rec.rtype,
                data_len: data_size as u16,
                flags,
                ttl: rec.ttl,
                reserved: 0,
            };
            core::ptr::write_unaligned(block.cast::<DnsRecordHeader>(), hdr);

            let data = block.add(RECORD_HEADER);
            match &rec.data {
                RecordData::A(ip) => {
                    core::ptr::copy_nonoverlapping(ip.as_ptr(), data, 4);
                }
                RecordData::Aaaa(ip) => {
                    core::ptr::copy_nonoverlapping(ip.as_ptr(), data, 16);
                }
                RecordData::Cname(_) | RecordData::Ptr(_) => {
                    let s = &extra_strings[0];
                    core::ptr::copy_nonoverlapping(s.as_ptr(), str_at, s.len());
                    core::ptr::write_unaligned(data.cast::<*mut u8>(), str_at);
                }
                RecordData::Txt(items) => {
                    core::ptr::write_unaligned(data.cast::<u32>(), items.len() as u32);
                    for (i, s) in extra_strings.iter().enumerate() {
                        core::ptr::copy_nonoverlapping(s.as_ptr(), str_at, s.len());
                        core::ptr::write_unaligned(data.add(8 + i * 8).cast::<*mut u8>(), str_at);
                        str_at = str_at.add(s.len());
                    }
                }
                RecordData::Srv { priority, weight, port, .. } => {
                    let s = &extra_strings[0];
                    core::ptr::copy_nonoverlapping(s.as_ptr(), str_at, s.len());
                    core::ptr::write_unaligned(data.cast::<*mut u8>(), str_at);
                    core::ptr::write_unaligned(data.add(8).cast::<u16>(), *priority);
                    core::ptr::write_unaligned(data.add(10).cast::<u16>(), *weight);
                    core::ptr::write_unaligned(data.add(12).cast::<u16>(), *port);
                }
            }

            if tail.is_null() {
                head = block;
            } else {
                core::ptr::write_unaligned(tail.cast::<*mut u8>(), block);
            }
            tail = block;
        }
    }
    Ok(head)
}

fn dns_error_to_win32(e: DnsError) -> u32 {
    match e {
        DnsError::NotFound => DNS_ERROR_RCODE_NAME_ERROR,
        DnsError::NoData => DNS_INFO_NO_RECORDS,
        DnsError::TryAgain => DNS_ERROR_RCODE_SERVER_FAILURE,
        DnsError::BadName => dns::ERROR_INVALID_NAME,
        DnsError::Fail => ERROR_INVALID_DATA,
    }
}

/// Handle numeric IP literals and `localhost` without network I/O.
fn local_records(name: &str, qtype: u16) -> Option<Vec<DnsRecord>> {
    if let Some((ip, _)) = resolve::numeric_host(name) {
        let mut out = Vec::new();
        match (ip, qtype) {
            (core::net::IpAddr::V4(v), dns::TYPE_A | dns::TYPE_ANY) => out.push(DnsRecord {
                name: String::from(name),
                rtype: dns::TYPE_A,
                ttl: 1200,
                section: dns::SECTION_ANSWER,
                data: RecordData::A(v.octets()),
            }),
            (core::net::IpAddr::V6(v), dns::TYPE_AAAA | dns::TYPE_ANY) => out.push(DnsRecord {
                name: String::from(name),
                rtype: dns::TYPE_AAAA,
                ttl: 1200,
                section: dns::SECTION_ANSWER,
                data: RecordData::Aaaa(v.octets()),
            }),
            _ => {}
        }
        return Some(out);
    }
    if resolve::is_local_name(name, &rt::host_name()) {
        let mut out = Vec::new();
        if matches!(qtype, dns::TYPE_A | dns::TYPE_ANY) {
            out.push(DnsRecord {
                name: String::from(name),
                rtype: dns::TYPE_A,
                ttl: 1200,
                section: dns::SECTION_ANSWER,
                data: RecordData::A([127, 0, 0, 1]),
            });
        }
        if matches!(qtype, dns::TYPE_AAAA | dns::TYPE_ANY) {
            let mut lo = [0u8; 16];
            lo[15] = 1;
            out.push(DnsRecord {
                name: String::from(name),
                rtype: dns::TYPE_AAAA,
                ttl: 1200,
                section: dns::SECTION_ANSWER,
                data: RecordData::Aaaa(lo),
            });
        }
        return Some(out);
    }
    None
}

/// Send one DNS UDP query to configured DNS servers and parse matching records.
fn wire_query(name: &str, qtype: u16) -> Result<Vec<DnsRecord>, u32> {
    let servers = rt::dns_servers();
    if servers.is_empty() {
        return Err(DNS_ERROR_RCODE_SERVER_FAILURE);
    }
    let mut wsadata = [0u8; WSADATA_SIZE];
    // SAFETY: local WSADATA buffer.
    let started = unsafe { WSAStartup(0x0202, wsadata.as_mut_ptr()) } == 0;
    let id = NEXT_TX_ID.fetch_add(1, Ordering::Relaxed);
    let q = dns::query(id, name, qtype).map_err(dns_error_to_win32)?;
    let mut last_err = DNS_ERROR_RCODE_SERVER_FAILURE;

    for server in servers {
        // SAFETY: Winsock socket creation.
        let s = unsafe { socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP) };
        if s == INVALID_SOCKET {
            continue;
        }
        let timeout = DNS_TIMEOUT_MS.to_le_bytes();
        // SAFETY: local timeout value.
        unsafe { setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, timeout.as_ptr(), 4) };
        let (to, tolen) = addr::encode(&core::net::SocketAddr::new(core::net::IpAddr::from(server), dns::PORT));
        // SAFETY: local buffers.
        let sent = unsafe { sendto(s, q.as_ptr(), q.len() as i32, 0, to.as_ptr(), tolen as i32) };
        if sent < 0 {
            // SAFETY: closing our socket.
            unsafe { closesocket(s) };
            continue;
        }
        let mut buf = [0u8; dns::MAX_UDP];
        // SAFETY: local receive buffer.
        let n = unsafe { recv(s, buf.as_mut_ptr(), buf.len() as i32, 0) };
        // SAFETY: closing our socket.
        unsafe { closesocket(s) };
        if n < 0 {
            continue;
        }
        let pkt = &buf[..n as usize];
        if dns::reply_id(pkt) != Some(id) {
            continue;
        }
        match dns::parse_records(pkt, qtype) {
            Ok(recs) => {
                if started {
                    // SAFETY: balances our WSAStartup above.
                    unsafe { WSACleanup() };
                }
                return if recs.is_empty() { Err(DNS_INFO_NO_RECORDS) } else { Ok(recs) };
            }
            Err(e) => {
                last_err = dns_error_to_win32(e);
                if e == DnsError::NotFound {
                    break;
                }
            }
        }
    }
    if started {
        // SAFETY: balances our WSAStartup above.
        unsafe { WSACleanup() };
    }
    Err(last_err)
}

fn do_query(name: &str, qtype: u16, options: u32, width: Width, out_results: *mut *mut u8) -> u32 {
    if out_results.is_null() {
        return ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    unsafe { out_results.write(core::ptr::null_mut()) };
    if name.is_empty() {
        return ERROR_INVALID_PARAMETER;
    }
    let recs = if let Some(local) = local_records(name, qtype) {
        if local.is_empty() {
            return DNS_INFO_NO_RECORDS;
        }
        local
    } else if options & DNS_QUERY_NO_WIRE_QUERY != 0 {
        return DNS_INFO_NO_RECORDS;
    } else {
        match wire_query(name, qtype) {
            Ok(r) => r,
            Err(e) => return e,
        }
    };
    match build_record_list(&recs, width) {
        Ok(list) => {
            // SAFETY: checked non-null.
            unsafe { out_results.write(list) };
            ERROR_SUCCESS
        }
        Err(e) => e,
    }
}

/// `DnsQuery_W(pszName, wType, Options, pExtra, ppQueryResults, pReserved)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DnsQuery_W(
    name: *const u16,
    qtype: u16,
    options: u32,
    _extra: *mut u8,
    out_results: *mut *mut u8,
    _reserved: *mut *mut u8,
) -> u32 {
    // SAFETY: NUL-terminated UTF-16 string.
    let Some(name) = (unsafe { rt::wstr(name) }) else { return ERROR_INVALID_PARAMETER };
    do_query(&name, qtype, options, Width::Wide, out_results)
}

/// `DnsQuery_A(pszName, wType, Options, pExtra, ppQueryResults, pReserved)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DnsQuery_A(
    name: *const u8,
    qtype: u16,
    options: u32,
    _extra: *mut u8,
    out_results: *mut *mut u8,
    _reserved: *mut *mut u8,
) -> u32 {
    // SAFETY: NUL-terminated ANSI string.
    let Some(name) = (unsafe { cstr(name) }) else { return ERROR_INVALID_PARAMETER };
    do_query(&name, qtype, options, Width::Ansi, out_results)
}

/// `DnsQuery_UTF8(pszName, wType, Options, pExtra, ppQueryResults, pReserved)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DnsQuery_UTF8(
    name: *const u8,
    qtype: u16,
    options: u32,
    _extra: *mut u8,
    out_results: *mut *mut u8,
    _reserved: *mut *mut u8,
) -> u32 {
    // SAFETY: NUL-terminated UTF-8 string.
    let Some(name) = (unsafe { cstr(name) }) else { return ERROR_INVALID_PARAMETER };
    let r = do_query(&name, qtype, options, Width::Ansi, out_results);
    if r == ERROR_SUCCESS {
        // SAFETY: `out_results` is valid and non-null on success.
        let mut p = unsafe { *out_results };
        while !p.is_null() {
            // SAFETY: nodes allocated by `build_record_list`.
            unsafe {
                let flags = core::ptr::read_unaligned(p.add(20).cast::<u32>());
                let updated = (flags & !(0x3 << 3)) | CHARSET_UTF8;
                core::ptr::write_unaligned(p.add(20).cast::<u32>(), updated);
                p = core::ptr::read_unaligned(p.cast::<*mut u8>());
            }
        }
    }
    r
}

/// `DnsQueryEx(pQueryRequest, pQueryResults, pCancelHandle)` (x64 `windns.h`):
/// `DNS_QUERY_REQUEST`: `Version` (4) @ 0, `QueryName` (8) @ 8, `QueryType` (2) @ 16,
/// `QueryOptions` (8) @ 24.
/// `DNS_QUERY_RESULT`: `Version` (4) @ 0, `QueryStatus` (4) @ 4, `QueryOptions` (8) @ 8,
/// `pQueryRecords` (8) @ 16.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DnsQueryEx(req: *const u8, res: *mut u8, _cancel: *mut u8) -> u32 {
    if req.is_null() || res.is_null() {
        return ERROR_INVALID_PARAMETER;
    }
    // SAFETY: caller's `DNS_QUERY_REQUEST` and `DNS_QUERY_RESULT`.
    let (name_ptr, qtype, options) = unsafe {
        (
            core::ptr::read_unaligned(req.add(8).cast::<*const u16>()),
            core::ptr::read_unaligned(req.add(16).cast::<u16>()),
            core::ptr::read_unaligned(req.add(24).cast::<u64>()) as u32,
        )
    };
    let mut records: *mut u8 = core::ptr::null_mut();
    // SAFETY: `name_ptr` is the caller's UTF-16 query name.
    let status = match unsafe { rt::wstr(name_ptr) } {
        Some(n) => do_query(&n, qtype, options, Width::Wide, &mut records),
        None => ERROR_INVALID_PARAMETER,
    };
    // SAFETY: caller's `DNS_QUERY_RESULT`.
    unsafe {
        core::ptr::write_unaligned(res.add(4).cast::<u32>(), status);
        core::ptr::write_unaligned(res.add(16).cast::<*mut u8>(), records);
    }
    status
}

/// `DnsRecordListFree(pRecordList, FreeType)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DnsRecordListFree(mut list: *mut u8, free_type: u32) {
    if free_type == DNS_FREE_FLAT {
        // SAFETY: flat heap allocation.
        unsafe { rt::heap_free(list) };
        return;
    }
    while !list.is_null() {
        // SAFETY: each node is a heap block created by `build_record_list`.
        unsafe {
            let next = core::ptr::read_unaligned(list.cast::<*mut u8>());
            rt::heap_free(list);
            list = next;
        }
    }
}

/// `DnsFree(pData, FreeType)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DnsFree(data: *mut u8, free_type: u32) {
    // SAFETY: forwards to `DnsRecordListFree` which handles both flat and record-list frees.
    unsafe { DnsRecordListFree(data, free_type) };
}

/// `DnsValidateName_W(pszName, Format)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DnsValidateName_W(name: *const u16, format: u32) -> u32 {
    // SAFETY: NUL-terminated UTF-16 string.
    let Some(s) = (unsafe { rt::wstr(name) }) else { return dns::ERROR_INVALID_NAME };
    dns::validate_dns_name(&s, format)
}

/// `DnsNameCompare_W(pName1, pName2)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DnsNameCompare_W(name1: *const u16, name2: *const u16) -> i32 {
    // SAFETY: NUL-terminated UTF-16 strings.
    let (a, b) = unsafe { (rt::wstr(name1), rt::wstr(name2)) };
    match (a, b) {
        (Some(a), Some(b)) => i32::from(dns::compare_dns_names(&a, &b)),
        _ => 0,
    }
}

/// `DnsWriteQuestionToBuffer_W(pDnsBuffer, pdwBufferSize, pszName, wType, Xid, fRecursionDesired)`:
/// `DNS_MESSAGE_BUFFER` starts with the 12-byte DNS header followed by `MessageBody`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DnsWriteQuestionToBuffer_W(
    msg_buf: *mut u8,
    buf_size: *mut u32,
    name: *const u16,
    qtype: u16,
    xid: u16,
    recursion_desired: i32,
) -> i32 {
    if buf_size.is_null() {
        return 0;
    }
    // SAFETY: NUL-terminated UTF-16 string.
    let Some(name) = (unsafe { rt::wstr(name) }) else { return 0 };
    let Ok(mut pkt) = dns::query(xid, &name, qtype) else { return 0 };
    if recursion_desired == 0 && pkt.len() >= 3 {
        pkt[2] &= !0x01;
    }
    let need = pkt.len() as u32;
    // SAFETY: checked non-null.
    let cap = unsafe { buf_size.read() };
    // SAFETY: checked non-null.
    unsafe { buf_size.write(need) };
    if msg_buf.is_null() || cap < need {
        rt::set_error(122); // ERROR_INSUFFICIENT_BUFFER
        return 0;
    }
    // SAFETY: `msg_buf` holds at least `pkt.len()` bytes.
    unsafe { core::ptr::copy_nonoverlapping(pkt.as_ptr(), msg_buf, pkt.len()) };
    1
}

/// `DnsExtractRecordsFromMessage_W(pDnsBuffer, wMessageLength, ppRecord)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DnsExtractRecordsFromMessage_W(
    msg_buf: *const u8,
    msg_len: u16,
    out_records: *mut *mut u8,
) -> u32 {
    if msg_buf.is_null() || out_records.is_null() {
        return ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    unsafe { out_records.write(core::ptr::null_mut()) };
    // SAFETY: caller provides `msg_len` bytes.
    let msg = unsafe { core::slice::from_raw_parts(msg_buf, usize::from(msg_len)) };
    let recs = match dns::parse_records(msg, dns::TYPE_ANY) {
        Ok(r) => r,
        Err(e) => return dns_error_to_win32(e),
    };
    if recs.is_empty() {
        return DNS_INFO_NO_RECORDS;
    }
    match build_record_list(&recs, Width::Wide) {
        Ok(list) => {
            // SAFETY: checked non-null.
            unsafe { out_records.write(list) };
            ERROR_SUCCESS
        }
        Err(e) => e,
    }
}

/// `DnsIsZtEnabled()`: `BOOL`, zero trust DNS is not enabled.
#[unsafe(no_mangle)]
pub extern "system" fn DnsIsZtEnabled() -> i32 {
    0
}

/// `DnsFlushResolverCache()`: `BOOL`; Poly's resolver keeps no cache.
#[unsafe(no_mangle)]
pub extern "system" fn DnsFlushResolverCache() -> i32 {
    1
}

/// The entry point (`DllMain`): nothing to set up.
#[unsafe(no_mangle)]
pub extern "system" fn dnsapi_main(_module: *mut u8, _reason: u32, _reserved: *mut u8) -> i32 {
    1
}

mod apps;
