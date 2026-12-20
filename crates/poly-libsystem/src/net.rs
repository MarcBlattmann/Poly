//! Network address conversion (`inet_ntop`, `inet_pton`) and `gai_strerror`
//! for Darwin (`<sys/socket.h>`, `<netdb.h>`).

/// IPv4 address family (`AF_INET`, Darwin `<sys/socket.h>`).
pub const AF_INET: i32 = 2;

/// IPv6 address family (`AF_INET6`, Darwin `<sys/socket.h>`).
pub const AF_INET6: i32 = 30;

/// Unspecified IPv6 address (`::`).
pub const IN6ADDR_ANY: [u8; 16] = [0; 16];

/// Loopback IPv6 address (`::1`).
pub const IN6ADDR_LOOPBACK: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];

// Darwin <netdb.h> getaddrinfo error codes.
pub const EAI_ADDRFAMILY: i32 = 1;
pub const EAI_AGAIN: i32 = 2;
pub const EAI_BADFLAGS: i32 = 3;
pub const EAI_FAIL: i32 = 4;
pub const EAI_FAMILY: i32 = 5;
pub const EAI_MEMORY: i32 = 6;
pub const EAI_NODATA: i32 = 7;
pub const EAI_NONAME: i32 = 8;
pub const EAI_SERVICE: i32 = 9;
pub const EAI_SOCKTYPE: i32 = 10;
pub const EAI_SYSTEM: i32 = 11;
pub const EAI_BADHINTS: i32 = 12;
pub const EAI_PROTOCOL: i32 = 13;
pub const EAI_OVERFLOW: i32 = 14;

/// Returns a static NUL-terminated C string describing a `getaddrinfo` error
/// code (Darwin `<netdb.h>`).
pub fn gai_strerror(ecode: i32) -> *const u8 {
    let s: &'static [u8] = match ecode {
        EAI_ADDRFAMILY => b"Address family for hostname not supported\0",
        EAI_AGAIN => b"Temporary failure in name resolution\0",
        EAI_BADFLAGS => b"Invalid value for ai_flags\0",
        EAI_FAIL => b"Non-recoverable failure in name resolution\0",
        EAI_FAMILY => b"ai_family not supported\0",
        EAI_MEMORY => b"Memory allocation failure\0",
        EAI_NODATA => b"No address associated with hostname\0",
        EAI_NONAME => b"nodename nor servname provided, or not known\0",
        EAI_SERVICE => b"servname not supported for ai_socktype\0",
        EAI_SOCKTYPE => b"ai_socktype not supported\0",
        EAI_SYSTEM => b"System error\0",
        EAI_BADHINTS => b"Invalid value for hints\0",
        EAI_PROTOCOL => b"Resolved protocol is unknown\0",
        EAI_OVERFLOW => b"Argument buffer overflow\0",
        _ => b"Unknown error\0",
    };
    s.as_ptr()
}

fn push_byte(buf: &mut [u8], pos: &mut usize, b: u8) -> bool {
    if *pos >= buf.len() {
        return false;
    }
    buf[*pos] = b;
    *pos += 1;
    true
}

fn format_dec_u8(buf: &mut [u8], pos: &mut usize, v: u8) -> bool {
    if v >= 100 {
        push_byte(buf, pos, b'0' + (v / 100))
            && push_byte(buf, pos, b'0' + ((v / 10) % 10))
            && push_byte(buf, pos, b'0' + (v % 10))
    } else if v >= 10 {
        push_byte(buf, pos, b'0' + (v / 10)) && push_byte(buf, pos, b'0' + (v % 10))
    } else {
        push_byte(buf, pos, b'0' + v)
    }
}

fn format_hex_u16(buf: &mut [u8], pos: &mut usize, v: u16) -> bool {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut started = false;
    for shift in (0..=12).rev().step_by(4) {
        let digit = ((v >> shift) & 0xf) as usize;
        if digit != 0 || started || shift == 0 {
            started = true;
            if !push_byte(buf, pos, HEX[digit]) {
                return false;
            }
        }
    }
    true
}

fn format_ipv4(src: &[u8; 4], dst: &mut [u8]) -> Option<usize> {
    let mut tmp = [0u8; 16];
    let mut pos = 0;
    for (i, &b) in src.iter().enumerate() {
        if i > 0 && !push_byte(&mut tmp, &mut pos, b'.') {
            return None;
        }
        if !format_dec_u8(&mut tmp, &mut pos, b) {
            return None;
        }
    }
    if pos + 1 > dst.len() {
        return None;
    }
    dst[..pos].copy_from_slice(&tmp[..pos]);
    dst[pos] = 0;
    Some(pos)
}

fn format_ipv6(src: &[u8; 16], dst: &mut [u8]) -> Option<usize> {
    let mut words = [0u16; 8];
    for (i, w) in words.iter_mut().enumerate() {
        *w = u16::from_be_bytes([src[2 * i], src[2 * i + 1]]);
    }

    let is_v4_mapped =
        words[0] == 0 && words[1] == 0 && words[2] == 0 && words[3] == 0 && words[4] == 0 && words[5] == 0xffff;

    // Longest run of consecutive zero words (length >= 2); leftmost wins ties.
    let limit = if is_v4_mapped { 6 } else { 8 };
    let mut best_start = 0usize;
    let mut best_len = 0usize;
    let mut i = 0usize;
    while i < limit {
        if words[i] == 0 {
            let start = i;
            while i < limit && words[i] == 0 {
                i += 1;
            }
            let run_len = i - start;
            if run_len >= 2 && run_len > best_len {
                best_start = start;
                best_len = run_len;
            }
        } else {
            i += 1;
        }
    }

    let mut tmp = [0u8; 46];
    let mut pos = 0;
    let mut idx = 0usize;
    while idx < limit {
        if best_len >= 2 && idx == best_start {
            if !push_byte(&mut tmp, &mut pos, b':') || !push_byte(&mut tmp, &mut pos, b':') {
                return None;
            }
            idx += best_len;
            continue;
        }
        if idx > 0 && !(best_len >= 2 && idx == best_start + best_len) && !push_byte(&mut tmp, &mut pos, b':') {
            return None;
        }
        if !format_hex_u16(&mut tmp, &mut pos, words[idx]) {
            return None;
        }
        idx += 1;
    }

    if is_v4_mapped {
        if !push_byte(&mut tmp, &mut pos, b':') {
            return None;
        }
        for j in 0..4 {
            if j > 0 && !push_byte(&mut tmp, &mut pos, b'.') {
                return None;
            }
            if !format_dec_u8(&mut tmp, &mut pos, src[12 + j]) {
                return None;
            }
        }
    }

    if pos + 1 > dst.len() {
        return None;
    }
    dst[..pos].copy_from_slice(&tmp[..pos]);
    dst[pos] = 0;
    Some(pos)
}

/// Formats an IPv4 or IPv6 binary address into `dst` (including trailing NUL).
/// Returns the string length excluding the trailing NUL on success.
pub fn inet_ntop_buf(af: i32, src: &[u8], dst: &mut [u8]) -> Option<usize> {
    match af {
        AF_INET => {
            let addr: &[u8; 4] = src.try_into().ok()?;
            format_ipv4(addr, dst)
        }
        AF_INET6 => {
            let addr: &[u8; 16] = src.try_into().ok()?;
            format_ipv6(addr, dst)
        }
        _ => None,
    }
}

/// Darwin `inet_ntop`. Returns `dst` on success or null on error.
///
/// # Safety
/// If non-null, `src` must be readable for 4 bytes (`AF_INET`) or 16 bytes
/// (`AF_INET6`), and `dst` must be writable for `size` bytes.
pub unsafe fn inet_ntop(af: i32, src: *const u8, dst: *mut u8, size: u32) -> *const u8 {
    if src.is_null() || dst.is_null() {
        return core::ptr::null();
    }
    let src_len = match af {
        AF_INET => 4,
        AF_INET6 => 16,
        _ => return core::ptr::null(),
    };
    // SAFETY: caller guarantees `src` is readable for `src_len` bytes.
    let src_slice = unsafe { core::slice::from_raw_parts(src, src_len) };
    // SAFETY: caller guarantees `dst` is writable for `size` bytes.
    let dst_slice = unsafe { core::slice::from_raw_parts_mut(dst, size as usize) };
    if inet_ntop_buf(af, src_slice, dst_slice).is_some() { dst as *const u8 } else { core::ptr::null() }
}

fn parse_ipv4(src: &[u8]) -> Option<[u8; 4]> {
    if src.is_empty() {
        return None;
    }
    let mut out = [0u8; 4];
    let mut octet_idx = 0usize;
    let mut i = 0usize;
    while octet_idx < 4 {
        let start = i;
        let mut val: u16 = 0;
        while i < src.len() && src[i].is_ascii_digit() {
            val = val * 10 + u16::from(src[i] - b'0');
            if val > 255 {
                return None;
            }
            i += 1;
        }
        let digit_len = i - start;
        if digit_len == 0 || digit_len > 3 {
            return None;
        }
        // Reject leading zeros like "00" or "01".
        if digit_len > 1 && src[start] == b'0' {
            return None;
        }
        out[octet_idx] = val as u8;
        octet_idx += 1;
        if octet_idx < 4 {
            if i >= src.len() || src[i] != b'.' {
                return None;
            }
            i += 1;
        }
    }
    if i != src.len() {
        return None;
    }
    Some(out)
}

fn hex_val(b: u8) -> Option<u16> {
    match b {
        b'0'..=b'9' => Some(u16::from(b - b'0')),
        b'a'..=b'f' => Some(u16::from(b - b'a' + 10)),
        b'A'..=b'F' => Some(u16::from(b - b'A' + 10)),
        _ => None,
    }
}

fn parse_ipv6(src: &[u8]) -> Option<[u8; 16]> {
    if src.is_empty() {
        return None;
    }
    let mut words = [0u16; 8];
    let mut nwords = 0usize;
    let mut compress_at: Option<usize> = None;
    let mut i = 0usize;

    // Leading `::`
    if src.len() >= 2 && src[0] == b':' && src[1] == b':' {
        compress_at = Some(0);
        i = 2;
        if i == src.len() {
            return Some([0; 16]);
        }
    } else if src[0] == b':' {
        return None;
    }

    while i < src.len() {
        if nwords >= 8 {
            return None;
        }
        let group_start = i;
        let mut val: u16 = 0;
        let mut digits = 0usize;
        while i < src.len() {
            if let Some(d) = hex_val(src[i]) {
                if digits >= 4 {
                    return None;
                }
                val = (val << 4) | d;
                digits += 1;
                i += 1;
            } else {
                break;
            }
        }

        // Trailing embedded IPv4 address (e.g. `::ffff:192.0.2.1`).
        if i < src.len() && src[i] == b'.' {
            if nwords > 6 {
                return None;
            }
            let v4 = parse_ipv4(&src[group_start..])?;
            words[nwords] = u16::from_be_bytes([v4[0], v4[1]]);
            words[nwords + 1] = u16::from_be_bytes([v4[2], v4[3]]);
            nwords += 2;
            break;
        }

        if digits == 0 {
            return None;
        }
        words[nwords] = val;
        nwords += 1;

        if i == src.len() {
            break;
        }
        if src[i] != b':' {
            return None;
        }
        i += 1;
        if i == src.len() {
            // Trailing single colon is invalid.
            return None;
        }
        if src[i] == b':' {
            if compress_at.is_some() {
                return None;
            }
            compress_at = Some(nwords);
            i += 1;
            if i == src.len() {
                break;
            }
        }
    }

    if let Some(pos) = compress_at {
        // `::` must compress at least one zero group.
        if nwords >= 8 {
            return None;
        }
        let tail_len = nwords - pos;
        let zeros = 8 - nwords;
        let mut expanded = [0u16; 8];
        expanded[..pos].copy_from_slice(&words[..pos]);
        expanded[pos + zeros..8].copy_from_slice(&words[pos..pos + tail_len]);
        words = expanded;
    } else if nwords != 8 {
        return None;
    }

    let mut out = [0u8; 16];
    for (k, w) in words.iter().enumerate() {
        let bytes = w.to_be_bytes();
        out[2 * k] = bytes[0];
        out[2 * k + 1] = bytes[1];
    }
    Some(out)
}

/// Parses an IPv4 or IPv6 presentation string into `dst`.
/// Returns `1` on success, `0` on invalid syntax, or `-1` on unsupported `af`.
pub fn inet_pton_slice(af: i32, src: &[u8], dst: &mut [u8]) -> i32 {
    match af {
        AF_INET => {
            if dst.len() < 4 {
                return 0;
            }
            match parse_ipv4(src) {
                Some(addr) => {
                    dst[..4].copy_from_slice(&addr);
                    1
                }
                None => 0,
            }
        }
        AF_INET6 => {
            if dst.len() < 16 {
                return 0;
            }
            match parse_ipv6(src) {
                Some(addr) => {
                    dst[..16].copy_from_slice(&addr);
                    1
                }
                None => 0,
            }
        }
        _ => -1,
    }
}

/// Darwin `inet_pton`. Returns `1` on success, `0` on invalid input, or `-1`
/// for an unsupported address family.
///
/// # Safety
/// If non-null, `src` must be a valid NUL-terminated C string, and `dst` must
/// be writable for 4 bytes (`AF_INET`) or 16 bytes (`AF_INET6`).
pub unsafe fn inet_pton(af: i32, src: *const u8, dst: *mut u8) -> i32 {
    if src.is_null() || dst.is_null() {
        return 0;
    }
    let dst_len = match af {
        AF_INET => 4,
        AF_INET6 => 16,
        _ => return -1,
    };
    let mut len = 0usize;
    // SAFETY: caller guarantees `src` is a NUL-terminated C string.
    while unsafe { *src.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `len` stops at the NUL terminator, so `src..src+len` is readable.
    let src_slice = unsafe { core::slice::from_raw_parts(src, len) };
    // SAFETY: caller guarantees `dst` is writable for `dst_len` bytes.
    let dst_slice = unsafe { core::slice::from_raw_parts_mut(dst, dst_len) };
    inet_pton_slice(af, src_slice, dst_slice)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cstr_bytes(p: *const u8) -> &'static [u8] {
        assert!(!p.is_null());
        let mut len = 0;
        // SAFETY: `gai_strerror` returns static NUL-terminated strings.
        while unsafe { *p.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `p` points to `len` readable bytes.
        unsafe { core::slice::from_raw_parts(p, len) }
    }

    fn ntop(af: i32, addr: &[u8]) -> [u8; 46] {
        let mut buf = [0u8; 46];
        let n = inet_ntop_buf(af, addr, &mut buf).expect("inet_ntop_buf failed");
        assert_eq!(buf[n], 0);
        buf
    }

    #[test]
    fn constants_and_gai_strerror() {
        assert_eq!(AF_INET, 2);
        assert_eq!(AF_INET6, 30);
        assert_eq!(IN6ADDR_ANY, [0u8; 16]);
        assert_eq!(IN6ADDR_LOOPBACK[15], 1);
        for code in 1..=14 {
            assert!(!cstr_bytes(gai_strerror(code)).is_empty());
        }
        assert_eq!(cstr_bytes(gai_strerror(EAI_NONAME)), b"nodename nor servname provided, or not known");
        assert_eq!(cstr_bytes(gai_strerror(999)), b"Unknown error");
    }

    #[test]
    fn ipv4_pton_and_ntop() {
        let mut dst = [0u8; 4];
        assert_eq!(inet_pton_slice(AF_INET, b"127.0.0.1", &mut dst), 1);
        assert_eq!(dst, [127, 0, 0, 1]);
        let mut s = [0u8; 16];
        let n = inet_ntop_buf(AF_INET, &dst, &mut s).unwrap();
        assert_eq!(&s[..n], b"127.0.0.1");

        assert_eq!(inet_pton_slice(AF_INET, b"0.0.0.0", &mut dst), 1);
        assert_eq!(dst, [0, 0, 0, 0]);
        assert_eq!(inet_pton_slice(AF_INET, b"255.255.255.255", &mut dst), 1);
        assert_eq!(dst, [255, 255, 255, 255]);

        // Strict rejections: leading zeros, overflow, bad syntax.
        assert_eq!(inet_pton_slice(AF_INET, b"01.2.3.4", &mut dst), 0);
        assert_eq!(inet_pton_slice(AF_INET, b"1.00.3.4", &mut dst), 0);
        assert_eq!(inet_pton_slice(AF_INET, b"256.0.0.1", &mut dst), 0);
        assert_eq!(inet_pton_slice(AF_INET, b"1.2.3", &mut dst), 0);
        assert_eq!(inet_pton_slice(AF_INET, b"1.2.3.4.5", &mut dst), 0);
        assert_eq!(inet_pton_slice(AF_INET, b"1.2.3.4 ", &mut dst), 0);
        assert_eq!(inet_pton_slice(99, b"1.2.3.4", &mut dst), -1);

        // Buffer too small.
        let mut tiny = [0u8; 4];
        assert_eq!(inet_ntop_buf(AF_INET, &[127, 0, 0, 1], &mut tiny), None);
    }

    #[test]
    fn ipv6_pton_and_ntop_rfc5952() {
        let mut dst = [0u8; 16];

        assert_eq!(inet_pton_slice(AF_INET6, b"::", &mut dst), 1);
        assert_eq!(dst, IN6ADDR_ANY);
        let b = ntop(AF_INET6, &dst);
        assert_eq!(&b[..2], b"::");

        assert_eq!(inet_pton_slice(AF_INET6, b"::1", &mut dst), 1);
        assert_eq!(dst, IN6ADDR_LOOPBACK);
        let b = ntop(AF_INET6, &dst);
        assert_eq!(&b[..3], b"::1");

        // RFC 5952: longest run wins, leftmost on tie, single zero not compressed.
        assert_eq!(inet_pton_slice(AF_INET6, b"2001:0db8:0:0:1:0:0:1", &mut dst), 1);
        let mut s = [0u8; 46];
        let n = inet_ntop_buf(AF_INET6, &dst, &mut s).unwrap();
        assert_eq!(&s[..n], b"2001:db8::1:0:0:1");

        assert_eq!(inet_pton_slice(AF_INET6, b"2001:db8:0:1:1:1:1:1", &mut dst), 1);
        let n = inet_ntop_buf(AF_INET6, &dst, &mut s).unwrap();
        assert_eq!(&s[..n], b"2001:db8:0:1:1:1:1:1");

        // IPv4-mapped IPv6.
        assert_eq!(inet_pton_slice(AF_INET6, b"::ffff:192.0.2.1", &mut dst), 1);
        assert_eq!(&dst[12..16], &[192, 0, 2, 1]);
        let n = inet_ntop_buf(AF_INET6, &dst, &mut s).unwrap();
        assert_eq!(&s[..n], b"::ffff:192.0.2.1");

        // Rejections.
        assert_eq!(inet_pton_slice(AF_INET6, b":::", &mut dst), 0);
        assert_eq!(inet_pton_slice(AF_INET6, b"1::2::3", &mut dst), 0);
        assert_eq!(inet_pton_slice(AF_INET6, b"1:2:3:4:5:6:7:8::", &mut dst), 0);
        assert_eq!(inet_pton_slice(AF_INET6, b"12345::1", &mut dst), 0);
        assert_eq!(inet_pton_slice(AF_INET6, b":1:2:3", &mut dst), 0);
        assert_eq!(inet_pton_slice(AF_INET6, b"1:2:3:", &mut dst), 0);
    }
}
