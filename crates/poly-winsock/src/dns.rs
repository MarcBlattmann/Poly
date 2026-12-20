//! The stub resolver's messages (RFC 1035 section 4, RFC 3596 for
//! `AAAA`): one question per query (recursion desired) sent over UDP to
//! the configured server, and the addresses read back from the answer
//! section, following `CNAME`s within it. No TCP retry when the answer is
//! truncated (what fits in 512 bytes is used), no search domains, no
//! cache.

use alloc::string::String;
use alloc::vec::Vec;
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub const TYPE_A: u16 = 1;
pub const TYPE_CNAME: u16 = 5;
pub const TYPE_PTR: u16 = 12;
pub const TYPE_TXT: u16 = 16;
pub const TYPE_AAAA: u16 = 28;
pub const TYPE_SRV: u16 = 33;
pub const TYPE_ANY: u16 = 255;
pub const CLASS_IN: u16 = 1;

/// `DNS_RECORD` section values (`windns.h`: `DnsSectionAnswer` etc.).
pub const SECTION_ANSWER: u32 = 1;
pub const SECTION_AUTHORITY: u32 = 2;
pub const SECTION_ADDITIONAL: u32 = 3;

/// `DNS_NAME_FORMAT` (`windns.h`).
pub const DNS_NAME_DOMAIN: u32 = 0;
pub const DNS_NAME_DOMAIN_LABEL: u32 = 1;
pub const DNS_NAME_HOSTNAME_FULL: u32 = 2;
pub const DNS_NAME_HOSTNAME_LABEL: u32 = 3;
pub const DNS_NAME_WILDCARD: u32 = 4;
pub const DNS_NAME_SRV_RECORD: u32 = 5;

/// `DnsValidateName_*` return codes (`winerror.h`).
pub const DNS_ERROR_NON_RFC_NAME: u32 = 9552;
pub const DNS_ERROR_NUMERIC_NAME: u32 = 9556;
pub const DNS_ERROR_INVALID_NAME_CHAR: u32 = 9560;
pub const ERROR_INVALID_NAME: u32 = 123;

/// Decoded RDATA for the record types supported by `dnsapi.dll`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordData {
    A([u8; 4]),
    Aaaa([u8; 16]),
    Cname(String),
    Ptr(String),
    Txt(Vec<String>),
    Srv { priority: u16, weight: u16, port: u16, target: String },
}

/// One decoded DNS resource record from an answer, authority, or additional section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DnsRecord {
    pub name: String,
    pub rtype: u16,
    pub ttl: u32,
    pub section: u32,
    pub data: RecordData,
}
/// The DNS port.
pub const PORT: u16 = 53;
/// The largest UDP answer read (RFC 1035 limits plain UDP to 512 bytes;
/// more room costs nothing).
pub const MAX_UDP: usize = 1232;

/// Why a lookup gave no addresses, as `getaddrinfo` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DnsError {
    /// The name does not exist (`NXDOMAIN`), or exists without records of
    /// the type (`WSAHOST_NOT_FOUND` / `WSANO_DATA`).
    NotFound,
    NoData,
    /// A temporary failure (`SERVFAIL`, no answer): `WSATRY_AGAIN`.
    TryAgain,
    /// Any other failure: `WSANO_RECOVERY`.
    Fail,
    /// Not a valid host name.
    BadName,
}

/// What an answer gave.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    pub addrs: Vec<IpAddr>,
    /// The canonical name, if the answer had a `CNAME` for the question.
    pub canonical: Option<String>,
    /// The shortest TTL (seconds) of the matching address records.
    pub ttl: u32,
}

/// Normalize a host name for cache keys and comparisons: strip a single
/// trailing dot and fold ASCII uppercase to lowercase.
pub fn normalize_name(name: &str) -> String {
    let trimmed = name.strip_suffix('.').unwrap_or(name);
    let mut out = String::with_capacity(trimmed.len());
    for b in trimmed.bytes() {
        out.push(char::from(b.to_ascii_lowercase()));
    }
    out
}

/// Whether `name` is syntactically valid for a DNS query (RFC 1035 2.3.4:
/// non-empty after stripping an optional trailing dot, at most 253 bytes,
/// every label 1..=63 bytes, and no ASCII spaces or control characters).
pub fn is_valid_name(name: &str) -> bool {
    let name = name.strip_suffix('.').unwrap_or(name);
    if name.is_empty() || name.len() > 253 {
        return false;
    }
    name.split('.')
        .all(|label| !label.is_empty() && label.len() <= 63 && !label.bytes().any(|b| b <= b' ' || b == 0x7f))
}

/// Whether a name without a DNS answer triggers Windows' local-network
/// fallback (LLMNR / mDNS / NetBIOS) when `AI_DNS_ONLY` is not set:
/// valid single-label names (no dot at all, such as `wpad` or
/// `polytest-<hex>`) and valid names under `.local` (with or without a
/// trailing dot).
pub fn needs_local_fallback(name: &str) -> bool {
    if !is_valid_name(name) {
        return false;
    }
    if !name.contains('.') {
        return true;
    }
    let trimmed = name.strip_suffix('.').unwrap_or(name);
    match trimmed.rsplit_once('.') {
        Some((prefix, last)) => !prefix.is_empty() && last.eq_ignore_ascii_case("local"),
        None => false,
    }
}

/// The 16-bit DNS transaction id of a reply packet, if it is at least 2 bytes.
pub fn reply_id(msg: &[u8]) -> Option<u16> {
    msg.get(0..2).map(|x| u16::from_be_bytes([x[0], x[1]]))
}

/// Write `name` as labels (a trailing dot is allowed). Each label is
/// 1..=63 bytes, the whole name at most 253 characters (RFC 1035 2.3.4).
pub fn encode_name(name: &str, out: &mut Vec<u8>) -> Result<(), DnsError> {
    if !is_valid_name(name) {
        return Err(DnsError::BadName);
    }
    let name = name.strip_suffix('.').unwrap_or(name);
    for label in name.split('.') {
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    Ok(())
}

/// A query for `name`'s records of type `qtype`, with id `id`.
pub fn query(id: u16, name: &str, qtype: u16) -> Result<Vec<u8>, DnsError> {
    let mut q = Vec::with_capacity(12 + name.len() + 6);
    q.extend_from_slice(&id.to_be_bytes());
    // QR 0, opcode 0, RD 1.
    q.extend_from_slice(&[0x01, 0x00]);
    q.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]);
    encode_name(name, &mut q)?;
    q.extend_from_slice(&qtype.to_be_bytes());
    q.extend_from_slice(&CLASS_IN.to_be_bytes());
    Ok(q)
}

fn u16_at(b: &[u8], at: usize) -> Result<u16, DnsError> {
    b.get(at..at + 2).map(|x| u16::from_be_bytes([x[0], x[1]])).ok_or(DnsError::Fail)
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, DnsError> {
    b.get(at..at + 4).map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]])).ok_or(DnsError::Fail)
}

/// Read the name at `at` (following compression pointers); returns it
/// (lower case, without the trailing dot) and the offset after it in the
/// record.
fn read_name(msg: &[u8], mut at: usize) -> Result<(String, usize), DnsError> {
    let mut name = String::new();
    let mut end = None;
    let mut jumps = 0;
    loop {
        let len = *msg.get(at).ok_or(DnsError::Fail)? as usize;
        if len & 0xc0 == 0xc0 {
            let ptr = (u16_at(msg, at)? & 0x3fff) as usize;
            end.get_or_insert(at + 2);
            jumps += 1;
            if jumps > 32 {
                return Err(DnsError::Fail);
            }
            at = ptr;
            continue;
        }
        if len & 0xc0 != 0 {
            return Err(DnsError::Fail);
        }
        if len == 0 {
            return Ok((name, end.unwrap_or(at + 1)));
        }
        let label = msg.get(at + 1..at + 1 + len).ok_or(DnsError::Fail)?;
        if !name.is_empty() {
            name.push('.');
        }
        for &b in label {
            name.push(char::from(b.to_ascii_lowercase()));
        }
        if name.len() > 255 {
            return Err(DnsError::Fail);
        }
        at += 1 + len;
    }
}

fn same_name(a: &str, b: &str) -> bool {
    a.strip_suffix('.').unwrap_or(a).eq_ignore_ascii_case(b.strip_suffix('.').unwrap_or(b))
}

/// Read the answer to query `id` for `name`'s `qtype` records.
pub fn parse(msg: &[u8], id: u16, name: &str, qtype: u16) -> Result<Answer, DnsError> {
    if msg.len() < 12 || u16_at(msg, 0)? != id {
        return Err(DnsError::Fail);
    }
    let flags = u16_at(msg, 2)?;
    if flags & 0x8000 == 0 {
        return Err(DnsError::Fail);
    }
    match flags & 0xf {
        0 => {}
        2 => return Err(DnsError::TryAgain),
        3 => return Err(DnsError::NotFound),
        _ => return Err(DnsError::Fail),
    }
    let qd = u16_at(msg, 4)?;
    let an = u16_at(msg, 6)?;
    let mut at = 12;
    for _ in 0..qd {
        let (_, next) = read_name(msg, at)?;
        at = next + 4;
    }
    let mut want = String::from(name.strip_suffix('.').unwrap_or(name));
    let mut answer = Answer::default();
    let mut min_ttl: Option<u32> = None;
    for _ in 0..an {
        let (owner, next) = read_name(msg, at)?;
        let ty = u16_at(msg, next)?;
        let class = u16_at(msg, next + 2)?;
        let ttl = u32_at(msg, next + 4)?;
        let rdlen = u16_at(msg, next + 8)? as usize;
        let rdata = next + 10;
        let data = msg.get(rdata..rdata + rdlen).ok_or(DnsError::Fail)?;
        at = rdata + rdlen;
        if class != CLASS_IN || !same_name(&owner, &want) {
            continue;
        }
        match ty {
            TYPE_CNAME => {
                let (target, _) = read_name(msg, rdata)?;
                answer.canonical = Some(target.clone());
                want = target;
            }
            TYPE_A if qtype == TYPE_A && rdlen == 4 => {
                answer.addrs.push(IpAddr::V4(Ipv4Addr::new(data[0], data[1], data[2], data[3])));
                min_ttl = Some(min_ttl.map_or(ttl, |m| m.min(ttl)));
            }
            TYPE_AAAA if qtype == TYPE_AAAA && rdlen == 16 => {
                let mut a = [0u8; 16];
                a.copy_from_slice(data);
                answer.addrs.push(IpAddr::V6(Ipv6Addr::from(a)));
                min_ttl = Some(min_ttl.map_or(ttl, |m| m.min(ttl)));
            }
            _ => {}
        }
    }
    if answer.addrs.is_empty() {
        return Err(DnsError::NoData);
    }
    answer.ttl = min_ttl.unwrap_or(0);
    Ok(answer)
}

/// Compare two DNS names as `DnsNameCompare_W` does (ASCII case-insensitive,
/// ignoring a single trailing dot).
pub fn compare_dns_names(a: &str, b: &str) -> bool {
    same_name(a, b)
}

/// Validate a DNS name according to `DNS_NAME_FORMAT` (`windns.h`), returning
/// `0` (`ERROR_SUCCESS`), `ERROR_INVALID_NAME` (123), `DNS_ERROR_INVALID_NAME_CHAR`
/// (9560), `DNS_ERROR_NUMERIC_NAME` (9556), or `DNS_ERROR_NON_RFC_NAME` (9552).
pub fn validate_dns_name(name: &str, format: u32) -> u32 {
    if name.is_empty() || name == "." {
        return ERROR_INVALID_NAME;
    }
    let trimmed = name.strip_suffix('.').unwrap_or(name);
    if trimmed.is_empty() || trimmed.len() > 253 {
        return ERROR_INVALID_NAME;
    }
    let labels: Vec<&str> = trimmed.split('.').collect();
    let is_single_label = matches!(format, DNS_NAME_DOMAIN_LABEL | DNS_NAME_HOSTNAME_LABEL);
    if is_single_label && labels.len() != 1 {
        return ERROR_INVALID_NAME;
    }
    let is_hostname = matches!(format, DNS_NAME_HOSTNAME_FULL | DNS_NAME_HOSTNAME_LABEL);
    let mut non_rfc = false;
    let mut all_numeric = true;
    for (idx, label) in labels.iter().enumerate() {
        if label.is_empty() || label.len() > 63 {
            return ERROR_INVALID_NAME;
        }
        if *label == "*" {
            if format == DNS_NAME_WILDCARD && idx == 0 {
                all_numeric = false;
                continue;
            }
            return DNS_ERROR_INVALID_NAME_CHAR;
        }
        if !label.bytes().all(|b| b.is_ascii_digit()) {
            all_numeric = false;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return DNS_ERROR_INVALID_NAME_CHAR;
        }
        for b in label.bytes() {
            if b.is_ascii_alphanumeric() || b == b'-' {
                continue;
            }
            if b == b'_' {
                if format == DNS_NAME_SRV_RECORD && idx < 2 {
                    continue;
                }
                non_rfc = true;
                continue;
            }
            if b <= b' ' || b == 0x7f || matches!(b, b'\\' | b'/' | b':' | b'*' | b'?' | b'"' | b'<' | b'>' | b'|') {
                return DNS_ERROR_INVALID_NAME_CHAR;
            }
            non_rfc = true;
        }
    }
    if is_hostname && all_numeric {
        return DNS_ERROR_NUMERIC_NAME;
    }
    if non_rfc {
        return DNS_ERROR_NON_RFC_NAME;
    }
    0
}

/// Parse TXT RDATA (one or more length-prefixed character strings, RFC 1035 3.3.14).
pub fn parse_txt_rdata(data: &[u8]) -> Result<Vec<String>, DnsError> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let len = data[at] as usize;
        let end = at + 1 + len;
        let s = data.get(at + 1..end).ok_or(DnsError::Fail)?;
        out.push(String::from_utf8_lossy(s).into_owned());
        at = end;
    }
    Ok(out)
}

/// Parse SRV RDATA (RFC 2782: priority, weight, port, uncompressed/compressed target name).
pub fn parse_srv_rdata(msg: &[u8], rdata: usize, rdlen: usize) -> Result<RecordData, DnsError> {
    if rdlen < 7 {
        return Err(DnsError::Fail);
    }
    let priority = u16_at(msg, rdata)?;
    let weight = u16_at(msg, rdata + 2)?;
    let port = u16_at(msg, rdata + 4)?;
    let (target, _) = read_name(msg, rdata + 6)?;
    Ok(RecordData::Srv { priority, weight, port, target })
}

/// Parse all supported resource records (`A`, `AAAA`, `CNAME`, `PTR`, `TXT`, `SRV`)
/// from a DNS message's answer, authority, and additional sections. If `filter_type`
/// is non-zero and not `TYPE_ANY`, only matching records (plus `CNAME` records) are kept.
pub fn parse_records(msg: &[u8], filter_type: u16) -> Result<Vec<DnsRecord>, DnsError> {
    if msg.len() < 12 {
        return Err(DnsError::Fail);
    }
    let flags = u16_at(msg, 2)?;
    match flags & 0xf {
        0 => {}
        2 => return Err(DnsError::TryAgain),
        3 => return Err(DnsError::NotFound),
        _ => return Err(DnsError::Fail),
    }
    let qd = u16_at(msg, 4)?;
    let an = u16_at(msg, 6)?;
    let ns = u16_at(msg, 8)?;
    let ar = u16_at(msg, 10)?;
    let mut at = 12;
    for _ in 0..qd {
        let (_, next) = read_name(msg, at)?;
        at = next + 4;
    }
    let mut records = Vec::new();
    for (count, section) in [(an, SECTION_ANSWER), (ns, SECTION_AUTHORITY), (ar, SECTION_ADDITIONAL)] {
        for _ in 0..count {
            let (owner, next) = read_name(msg, at)?;
            let ty = u16_at(msg, next)?;
            let class = u16_at(msg, next + 2)?;
            let ttl = u32_at(msg, next + 4)?;
            let rdlen = u16_at(msg, next + 8)? as usize;
            let rdata = next + 10;
            let data = msg.get(rdata..rdata + rdlen).ok_or(DnsError::Fail)?;
            at = rdata + rdlen;
            if class != CLASS_IN {
                continue;
            }
            if filter_type != 0 && filter_type != TYPE_ANY && ty != filter_type && ty != TYPE_CNAME {
                continue;
            }
            let decoded = match ty {
                TYPE_A if rdlen == 4 => RecordData::A([data[0], data[1], data[2], data[3]]),
                TYPE_AAAA if rdlen == 16 => {
                    let mut a = [0u8; 16];
                    a.copy_from_slice(data);
                    RecordData::Aaaa(a)
                }
                TYPE_CNAME => {
                    let (target, _) = read_name(msg, rdata)?;
                    RecordData::Cname(target)
                }
                TYPE_PTR => {
                    let (target, _) = read_name(msg, rdata)?;
                    RecordData::Ptr(target)
                }
                TYPE_TXT => RecordData::Txt(parse_txt_rdata(data)?),
                TYPE_SRV => parse_srv_rdata(msg, rdata, rdlen)?,
                _ => continue,
            };
            records.push(DnsRecord { name: owner, rtype: ty, ttl, section, data: decoded });
        }
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer as a server would write it, with a compressed CNAME.
    fn reply(id: u16, rcode: u8) -> Vec<u8> {
        let mut m = Vec::new();
        m.extend_from_slice(&id.to_be_bytes());
        m.extend_from_slice(&[0x81, 0x80 | rcode]);
        m.extend_from_slice(&[0, 1, 0, 3, 0, 0, 0, 0]);
        // Question: www.example.com A IN at offset 12.
        encode_name("www.example.com", &mut m).unwrap();
        m.extend_from_slice(&[0, 1, 0, 1]);
        // www.example.com CNAME web.example.com (pointer to "example.com" at 16).
        m.extend_from_slice(&[0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 6, 3, b'w', b'e', b'b', 0xc0, 16]);
        let web = m.len() - 6;
        // web.example.com A 93.184.216.34 (pointer to "web..." in the CNAME's data).
        m.extend_from_slice(&[0xc0, web as u8, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 93, 184, 216, 34]);
        // An unrelated record is skipped.
        m.extend_from_slice(&[0xc0, 16, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 1, 1, 1, 1]);
        m
    }

    #[test]
    fn query_bytes() {
        let q = query(0xbeef, "a.bc", TYPE_AAAA).unwrap();
        assert_eq!(q, [0xbe, 0xef, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, b'a', 2, b'b', b'c', 0, 0, 28, 0, 1]);
        assert_eq!(query(1, "x.", TYPE_A).unwrap().len(), 12 + 3 + 4);
        assert_eq!(query(1, "", TYPE_A), Err(DnsError::BadName));
        assert_eq!(query(1, "a..b", TYPE_A), Err(DnsError::BadName));
        let long = "a".repeat(64);
        assert_eq!(query(1, &long, TYPE_A), Err(DnsError::BadName));
        assert_eq!(query(1, "has space", TYPE_A), Err(DnsError::BadName));
    }

    #[test]
    fn answers() {
        let a = parse(&reply(7, 0), 7, "WWW.example.com.", TYPE_A).unwrap();
        assert_eq!(a.addrs, [IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))]);
        assert_eq!(a.canonical.as_deref(), Some("web.example.com"));
        assert_eq!(a.ttl, 60);
        assert_eq!(reply_id(&reply(7, 0)), Some(7));
        assert_eq!(reply_id(&[1]), None);
        assert_eq!(parse(&reply(7, 0), 8, "www.example.com", TYPE_A), Err(DnsError::Fail));
        assert_eq!(parse(&reply(7, 3), 7, "www.example.com", TYPE_A), Err(DnsError::NotFound));
        assert_eq!(parse(&reply(7, 2), 7, "www.example.com", TYPE_A), Err(DnsError::TryAgain));
        assert_eq!(parse(&reply(7, 0), 7, "www.example.com", TYPE_AAAA), Err(DnsError::NoData));
        let r = reply(7, 0);
        assert_eq!(parse(&r[..r.len() - 3], 7, "www.example.com", TYPE_A), Err(DnsError::Fail));
        // A query is not an answer.
        let q = query(7, "www.example.com", TYPE_A).unwrap();
        assert_eq!(parse(&q, 7, "www.example.com", TYPE_A), Err(DnsError::Fail));
    }

    #[test]
    fn local_fallback_and_normalization() {
        assert_eq!(normalize_name("PolyTest.INVALID."), "polytest.invalid");
        assert_eq!(normalize_name("WPAD"), "wpad");
        // Single-label names and .local names trigger local-network fallback when AI_DNS_ONLY is absent.
        assert!(needs_local_fallback("wpad"));
        assert!(needs_local_fallback("polytest-0123456789abcdef"));
        assert!(needs_local_fallback("polytest-x.local"));
        assert!(needs_local_fallback("polytest-x.LOCAL."));
        assert!(needs_local_fallback("a.b.local"));
        // Fully qualified names, .invalid, .test, .localhost, .localdomain, and trailing-dot single labels do not.
        assert!(!needs_local_fallback("wpad."));
        assert!(!needs_local_fallback("polytest-x.invalid"));
        assert!(!needs_local_fallback("polytest-x.invalid."));
        assert!(!needs_local_fallback("polytest-x.test"));
        assert!(!needs_local_fallback("polytest.localhost"));
        assert!(!needs_local_fallback("localhost.localdomain"));
        assert!(!needs_local_fallback(""));
        assert!(!needs_local_fallback("."));
        assert!(!needs_local_fallback(".local"));
        assert!(!needs_local_fallback("bad name"));
        assert!(!needs_local_fallback(&"a".repeat(64)));
    }

    #[test]
    fn odd_name_validation() {
        let label63 = alloc::format!("{}.invalid", "a".repeat(63));
        let label64 = alloc::format!("{}.invalid", "a".repeat(64));
        assert!(encode_name(&label63, &mut Vec::new()).is_ok());
        assert_eq!(encode_name(&label64, &mut Vec::new()), Err(DnsError::BadName));
        assert_eq!(encode_name("poly test.invalid", &mut Vec::new()), Err(DnsError::BadName));
        assert_eq!(encode_name(".", &mut Vec::new()), Err(DnsError::BadName));
        assert!(encode_name("_polytest-x.invalid", &mut Vec::new()).is_ok());
        assert!(encode_name("polytest-x.test", &mut Vec::new()).is_ok());
    }

    #[test]
    fn pointer_loops_end() {
        let mut m = reply(1, 0);
        // Make the first answer's owner point at itself.
        let first = 12 + 17 + 4;
        m[first] = 0xc0;
        m[first + 1] = first as u8;
        assert_eq!(parse(&m, 1, "www.example.com", TYPE_A), Err(DnsError::Fail));
    }

    #[test]
    fn parse_records_handles_a_aaaa_cname_txt_srv_ptr() {
        let mut m = Vec::new();
        // Header: id 42, response, 1 question, 6 answers.
        m.extend_from_slice(&42u16.to_be_bytes());
        m.extend_from_slice(&[0x81, 0x80]);
        m.extend_from_slice(&[0, 1, 0, 6, 0, 0, 0, 0]);
        // Question: example.com ANY IN.
        encode_name("example.com", &mut m).unwrap();
        m.extend_from_slice(&TYPE_ANY.to_be_bytes());
        m.extend_from_slice(&CLASS_IN.to_be_bytes());
        let push_rr = |buf: &mut Vec<u8>, name: &str, ty: u16, ttl: u32, rdata: &[u8]| {
            encode_name(name, buf).unwrap();
            buf.extend_from_slice(&ty.to_be_bytes());
            buf.extend_from_slice(&CLASS_IN.to_be_bytes());
            buf.extend_from_slice(&ttl.to_be_bytes());
            buf.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
            buf.extend_from_slice(rdata);
        };
        // A
        push_rr(&mut m, "example.com", TYPE_A, 120, &[93, 184, 216, 34]);
        // AAAA
        let mut v6 = [0u8; 16];
        v6[0] = 0x26;
        v6[1] = 0x06;
        v6[15] = 1;
        push_rr(&mut m, "example.com", TYPE_AAAA, 300, &v6);
        // CNAME
        let mut cname_rd = Vec::new();
        encode_name("target.example.com", &mut cname_rd).unwrap();
        push_rr(&mut m, "alias.example.com", TYPE_CNAME, 60, &cname_rd);
        // PTR
        let mut ptr_rd = Vec::new();
        encode_name("dns.google", &mut ptr_rd).unwrap();
        push_rr(&mut m, "8.8.8.8.in-addr.arpa", TYPE_PTR, 600, &ptr_rd);
        // TXT (two character strings)
        let mut txt_rd = Vec::new();
        txt_rd.push(5);
        txt_rd.extend_from_slice(b"v=spf");
        txt_rd.push(4);
        txt_rd.extend_from_slice(b"ok=1");
        push_rr(&mut m, "example.com", TYPE_TXT, 90, &txt_rd);
        // SRV
        let mut srv_rd = Vec::new();
        srv_rd.extend_from_slice(&10u16.to_be_bytes());
        srv_rd.extend_from_slice(&20u16.to_be_bytes());
        srv_rd.extend_from_slice(&443u16.to_be_bytes());
        encode_name("svc.example.com", &mut srv_rd).unwrap();
        push_rr(&mut m, "_https._tcp.example.com", TYPE_SRV, 45, &srv_rd);

        let all = parse_records(&m, TYPE_ANY).unwrap();
        assert_eq!(all.len(), 6);
        assert_eq!(all[0].data, RecordData::A([93, 184, 216, 34]));
        assert_eq!(all[0].ttl, 120);
        assert_eq!(all[0].section, SECTION_ANSWER);
        assert_eq!(all[1].data, RecordData::Aaaa(v6));
        assert_eq!(all[2].data, RecordData::Cname(String::from("target.example.com")));
        assert_eq!(all[3].data, RecordData::Ptr(String::from("dns.google")));
        assert_eq!(all[4].data, RecordData::Txt(alloc::vec![String::from("v=spf"), String::from("ok=1")]));
        assert_eq!(
            all[5].data,
            RecordData::Srv { priority: 10, weight: 20, port: 443, target: String::from("svc.example.com") }
        );
        // Filtering for TXT keeps TXT plus CNAME.
        let txt_only = parse_records(&m, TYPE_TXT).unwrap();
        assert_eq!(txt_only.len(), 2);
        assert_eq!(txt_only[0].rtype, TYPE_CNAME);
        assert_eq!(txt_only[1].rtype, TYPE_TXT);
    }

    #[test]
    fn name_validation_and_comparison() {
        assert!(compare_dns_names("Example.COM.", "example.com"));
        assert!(!compare_dns_names("a.example.com", "b.example.com"));
        assert_eq!(validate_dns_name("example.com", DNS_NAME_DOMAIN), 0);
        assert_eq!(validate_dns_name("example.com.", DNS_NAME_HOSTNAME_FULL), 0);
        assert_eq!(validate_dns_name("", DNS_NAME_DOMAIN), ERROR_INVALID_NAME);
        assert_eq!(validate_dns_name(".", DNS_NAME_DOMAIN), ERROR_INVALID_NAME);
        assert_eq!(validate_dns_name("a.b", DNS_NAME_DOMAIN_LABEL), ERROR_INVALID_NAME);
        assert_eq!(validate_dns_name("host", DNS_NAME_HOSTNAME_LABEL), 0);
        assert_eq!(validate_dns_name("127.0.0.1", DNS_NAME_HOSTNAME_FULL), DNS_ERROR_NUMERIC_NAME);
        assert_eq!(validate_dns_name("bad name.com", DNS_NAME_DOMAIN), DNS_ERROR_INVALID_NAME_CHAR);
        assert_eq!(validate_dns_name("-bad.com", DNS_NAME_DOMAIN), DNS_ERROR_INVALID_NAME_CHAR);
        assert_eq!(validate_dns_name("_svc._tcp.example.com", DNS_NAME_SRV_RECORD), 0);
        assert_eq!(validate_dns_name("_nonrfc.example.com", DNS_NAME_DOMAIN), DNS_ERROR_NON_RFC_NAME);
        assert_eq!(validate_dns_name("*.example.com", DNS_NAME_WILDCARD), 0);
        assert_eq!(validate_dns_name("*.example.com", DNS_NAME_DOMAIN), DNS_ERROR_INVALID_NAME_CHAR);
    }
}
