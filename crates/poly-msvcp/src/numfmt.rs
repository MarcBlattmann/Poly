//! Host-testable number formatting (`std::num_put<char>`) and parsing (`std::num_get<char>`)
//! (`??0?$num_put@DV...@Z.yaml`, `??0?$num_get@DV...@Z.yaml`, `??0?$basic_ostream@...@Z.yaml`,
//! `??0?$basic_istream@...@Z.yaml`).

use crate::ios::{fmtflags, iostate};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Punctuation and boolean names read from `std::numpunct<char>`.
#[derive(Clone, Copy, Debug)]
pub struct Punct<'a> {
    pub decimal_point: u8,
    pub thousands_sep: u8,
    pub grouping: &'a [u8],
    pub truename: &'a [u8],
    pub falsename: &'a [u8],
}

impl Punct<'static> {
    pub const CLASSIC: Punct<'static> =
        Punct { decimal_point: b'.', thousands_sep: b',', grouping: b"", truename: b"true", falsename: b"false" };
}

/// Apply `numpunct::grouping` right-to-left to a sequence of digits `digits`.
pub fn apply_grouping(digits: &[u8], grouping: &[u8], sep: u8) -> Vec<u8> {
    if grouping.is_empty() || digits.len() <= 1 {
        return digits.to_vec();
    }
    let first = grouping[0];
    if first == 0 || first >= 127 {
        return digits.to_vec();
    }
    let mut rev = Vec::with_capacity(digits.len() + digits.len() / 2);
    let mut g_idx = 0usize;
    let mut cur_group = grouping[0] as usize;
    let mut in_group = 0usize;
    for (i, &ch) in digits.iter().rev().enumerate() {
        if in_group == cur_group && cur_group > 0 && cur_group < 127 {
            rev.push(sep);
            in_group = 0;
            if g_idx + 1 < grouping.len() {
                g_idx += 1;
                cur_group = grouping[g_idx] as usize;
            }
        }
        rev.push(ch);
        if cur_group == 0 || cur_group >= 127 {
            // Stop further grouping, copy rest as-is.
            let rem = digits.len() - 1 - i;
            for &r in digits[..rem].iter().rev() {
                rev.push(r);
            }
            break;
        }
        in_group += 1;
    }
    rev.reverse();
    rev
}

/// Pad `prefix` + `body` to `width` using `fill` and `flags & ADJUSTFIELD`.
pub fn apply_padding(prefix: &[u8], body: &[u8], flags: i32, width: i64, fill: u8) -> Vec<u8> {
    let total = prefix.len() + body.len();
    let pad = if width > 0 && (width as usize) > total { width as usize - total } else { 0 };
    let mut out = Vec::with_capacity(total + pad);
    match flags & fmtflags::ADJUSTFIELD {
        fmtflags::LEFT => {
            out.extend_from_slice(prefix);
            out.extend_from_slice(body);
            for _ in 0..pad {
                out.push(fill);
            }
        }
        fmtflags::INTERNAL => {
            out.extend_from_slice(prefix);
            for _ in 0..pad {
                out.push(fill);
            }
            out.extend_from_slice(body);
        }
        _ => {
            for _ in 0..pad {
                out.push(fill);
            }
            out.extend_from_slice(prefix);
            out.extend_from_slice(body);
        }
    }
    out
}

fn format_radix_u64(mut v: u64, radix: u64, upper: bool) -> Vec<u8> {
    if v == 0 {
        return alloc::vec![b'0'];
    }
    let alpha = if upper { b'A' } else { b'a' };
    let mut digits = Vec::with_capacity(24);
    while v > 0 {
        let d = (v % radix) as u8;
        digits.push(if d < 10 { b'0' + d } else { alpha + (d - 10) });
        v /= radix;
    }
    digits.reverse();
    digits
}

/// Format a signed integer (`long` or `long long`, where `bits` is 32 or 64 so oct/hex match
/// the unsigned width of the type).
pub fn format_signed(val: i64, bits: u32, flags: i32, width: i64, fill: u8, punct: &Punct<'_>) -> Vec<u8> {
    let base = flags & fmtflags::BASEFIELD;
    if base == fmtflags::HEX || base == fmtflags::OCT {
        let uval = if bits == 32 { (val as u32) as u64 } else { val as u64 };
        return format_unsigned(uval, flags, width, fill, punct);
    }
    let (prefix, mag): (&[u8], u64) = if val < 0 {
        (b"-", val.unsigned_abs())
    } else if flags & fmtflags::SHOWPOS != 0 {
        (b"+", val as u64)
    } else {
        (b"", val as u64)
    };
    let digits = format_radix_u64(mag, 10, false);
    let grouped = apply_grouping(&digits, punct.grouping, punct.thousands_sep);
    apply_padding(prefix, &grouped, flags, width, fill)
}

/// Format an unsigned integer (`unsigned long` or `unsigned long long`).
pub fn format_unsigned(val: u64, flags: i32, width: i64, fill: u8, punct: &Punct<'_>) -> Vec<u8> {
    let base = flags & fmtflags::BASEFIELD;
    let upper = flags & fmtflags::UPPERCASE != 0;
    let showbase = flags & fmtflags::SHOWBASE != 0;
    let (radix, prefix): (u64, &[u8]) = match base {
        fmtflags::HEX => {
            let p: &[u8] = if showbase && val != 0 { if upper { b"0X" } else { b"0x" } } else { b"" };
            (16, p)
        }
        fmtflags::OCT => {
            let p: &[u8] = if showbase && val != 0 { b"0" } else { b"" };
            (8, p)
        }
        _ => (10, b""),
    };
    let digits = format_radix_u64(val, radix, upper);
    let grouped = apply_grouping(&digits, punct.grouping, punct.thousands_sep);
    apply_padding(prefix, &grouped, flags, width, fill)
}

/// Format a `const void*` pointer as 16 uppercase hex digits (grouped if `numpunct` specifies
/// grouping, matching `num_put_numpunct.cpp`).
pub fn format_pointer(addr: usize, flags: i32, width: i64, fill: u8, punct: &Punct<'_>) -> Vec<u8> {
    let mut digits = [b'0'; 16];
    let mut v = addr as u64;
    for slot in digits.iter_mut().rev() {
        let d = (v & 0xF) as u8;
        *slot = if d < 10 { b'0' + d } else { b'A' + (d - 10) };
        v >>= 4;
    }
    let grouped = apply_grouping(&digits, punct.grouping, punct.thousands_sep);
    apply_padding(b"", &grouped, flags, width, fill)
}

/// Format a `bool` (`boolalpha` uses `punct.truename` / `punct.falsename`, else `1` / `0`).
pub fn format_bool(val: bool, flags: i32, width: i64, fill: u8, punct: &Punct<'_>) -> Vec<u8> {
    if flags & fmtflags::BOOLALPHA != 0 {
        let text = if val { punct.truename } else { punct.falsename };
        apply_padding(b"", text, flags, width, fill)
    } else {
        format_signed(i64::from(val), 32, flags, width, fill, punct)
    }
}

/// Normalize Rust's `e0` / `e-5` / `e12` exponent to MSVC's `e+00` / `e-05` / `e+12` (minimum 2
/// exponent digits with explicit sign).
fn normalize_scientific(raw: &str, upper: bool) -> String {
    let Some(e_pos) = raw.find(['e', 'E']) else {
        return String::from(raw);
    };
    let mantissa = &raw[..e_pos];
    let exp_str = &raw[e_pos + 1..];
    let (sign, digits) = if let Some(rest) = exp_str.strip_prefix('-') {
        ('-', rest)
    } else if let Some(rest) = exp_str.strip_prefix('+') {
        ('+', rest)
    } else {
        ('+', exp_str)
    };
    let e_ch = if upper { 'E' } else { 'e' };
    if digits.len() == 1 {
        format!("{mantissa}{e_ch}{sign}0{digits}")
    } else {
        format!("{mantissa}{e_ch}{sign}{digits}")
    }
}

/// Format `f64` in IEEE-754 hexfloat (`0x1.xxxxxxxxxxxxxp+e`), matching MSVC `std::hexfloat`.
fn format_hexfloat(val: f64, flags: i32, width: i64, fill: u8, punct: &Punct<'_>) -> Vec<u8> {
    let bits = val.to_bits();
    let neg = (bits >> 63) != 0;
    let exp_bits = ((bits >> 52) & 0x7FF) as i32;
    let frac = bits & 0x000F_FFFF_FFFF_FFFF;
    let upper = flags & fmtflags::UPPERCASE != 0;
    let hex_chars = if upper { b"0123456789ABCDEF" } else { b"0123456789abcdef" };

    let mut prefix = Vec::with_capacity(3);
    if neg {
        prefix.push(b'-');
    } else if flags & fmtflags::SHOWPOS != 0 {
        prefix.push(b'+');
    }
    prefix.push(b'0');
    prefix.push(if upper { b'X' } else { b'x' });

    let (lead, exp) =
        if exp_bits == 0 { if frac == 0 { (b'0', 0) } else { (b'0', -1022) } } else { (b'1', exp_bits - 1023) };

    let mut body = Vec::with_capacity(24);
    body.push(lead);
    body.push(punct.decimal_point);
    for shift in (0..13).rev() {
        let nibble = ((frac >> (shift * 4)) & 0xF) as usize;
        body.push(hex_chars[nibble]);
    }
    body.push(if upper { b'P' } else { b'p' });
    if exp >= 0 {
        body.push(b'+');
        body.extend_from_slice(format!("{exp}").as_bytes());
    } else {
        body.push(b'-');
        body.extend_from_slice(format!("{}", -exp).as_bytes());
    }
    apply_padding(&prefix, &body, flags, width, fill)
}

/// Format a floating-point number (`double` or `long double`, both IEEE-754 `f64` on Windows x64).
pub fn format_float(val: f64, flags: i32, prec: i64, width: i64, fill: u8, punct: &Punct<'_>) -> Vec<u8> {
    let upper = flags & fmtflags::UPPERCASE != 0;
    let showpos = flags & fmtflags::SHOWPOS != 0;
    let showpoint = flags & fmtflags::SHOWPOINT != 0;
    let bits = val.to_bits();
    let neg = (bits >> 63) != 0;

    if val.is_nan() {
        let is_snan = (bits & 0x0008_0000_0000_0000) == 0;
        let is_ind = neg && (bits & 0x000F_FFFF_FFFF_FFFF) == 0x0008_0000_0000_0000;
        let prefix: &[u8] = if neg {
            b"-"
        } else if showpos {
            b"+"
        } else {
            b""
        };
        let body: &[u8] = match (is_ind, is_snan, upper) {
            (true, _, false) => b"nan(ind)",
            (true, _, true) => b"NAN(IND)",
            (_, true, false) => b"nan(snan)",
            (_, true, true) => b"NAN(SNAN)",
            (_, _, false) => b"nan",
            (_, _, true) => b"NAN",
        };
        return apply_padding(prefix, body, flags, width, fill);
    }

    if val.is_infinite() {
        let prefix: &[u8] = if neg {
            b"-"
        } else if showpos {
            b"+"
        } else {
            b""
        };
        let body: &[u8] = if upper { b"INF" } else { b"inf" };
        return apply_padding(prefix, body, flags, width, fill);
    }

    let floatfield = flags & fmtflags::FLOATFIELD;
    if floatfield == fmtflags::FLOATFIELD {
        return format_hexfloat(val, flags, width, fill, punct);
    }

    let prefix: &[u8] = if neg {
        b"-"
    } else if showpos {
        b"+"
    } else {
        b""
    };
    let abs_val = val.abs();
    // Negative precision means default (6) in C++ streams.
    let eff_prec: usize = if prec < 0 { 6 } else { (prec as usize).min(1000) };

    let raw = match floatfield {
        fmtflags::FIXED => {
            let mut s = format!("{abs_val:.eff_prec$}");
            if eff_prec == 0 && showpoint && !s.contains('.') {
                s.push('.');
            }
            s
        }
        fmtflags::SCIENTIFIC => {
            let raw_e = format!("{abs_val:.eff_prec$e}");
            let mut s = normalize_scientific(&raw_e, upper);
            if eff_prec == 0
                && showpoint
                && !s.contains('.')
                && let Some(ep) = s.find(['e', 'E'])
            {
                s.insert(ep, '.');
            }
            s
        }
        _ => {
            // Default %g-like format: `p = eff_prec.max(1)`.
            let p = eff_prec.max(1);
            let sig = p - 1;
            let raw_e = format!("{abs_val:.sig$e}");
            let exp: i32 = raw_e.split('e').nth(1).and_then(|e| e.parse().ok()).unwrap_or(0);
            if exp < -4 || exp >= p as i32 {
                // Scientific mode.
                let mut norm = normalize_scientific(&raw_e, upper);
                if !showpoint {
                    if let Some(ep) = norm.find(['e', 'E']) {
                        let exp_part = String::from(&norm[ep..]);
                        let mut mant = String::from(&norm[..ep]);
                        if mant.contains('.') {
                            while mant.ends_with('0') {
                                mant.pop();
                            }
                            if mant.ends_with('.') {
                                mant.pop();
                            }
                        }
                        norm = format!("{mant}{exp_part}");
                    }
                } else if !norm.contains('.')
                    && let Some(ep) = norm.find(['e', 'E'])
                {
                    norm.insert(ep, '.');
                }
                norm
            } else {
                // Fixed mode with `p - 1 - exp` fractional digits.
                let frac_digits = ((p as i32) - 1 - exp).max(0) as usize;
                let mut s = format!("{abs_val:.frac_digits$}");
                if !showpoint {
                    if s.contains('.') {
                        while s.ends_with('0') {
                            s.pop();
                        }
                        if s.ends_with('.') {
                            s.pop();
                        }
                    }
                } else if !s.contains('.') {
                    s.push('.');
                }
                s
            }
        }
    };

    // Split raw into integer digits and remainder (decimal point + fraction + exponent).
    let split_at = raw.find(['.', 'e', 'E']).unwrap_or(raw.len());
    let int_part = &raw.as_bytes()[..split_at];
    let rest = &raw.as_bytes()[split_at..];
    let mut body = apply_grouping(int_part, punct.grouping, punct.thousands_sep);
    for &b in rest {
        body.push(if b == b'.' { punct.decimal_point } else { b });
    }
    apply_padding(prefix, &body, flags, width, fill)
}

// ----- parsing (std::num_get<char>) ------------------------------------------------------------

/// Byte stream abstraction for `num_get`: works on slices in host tests and on
/// `istreambuf_iterator<char>` in `msvcp140.dll`.
pub trait CharSource {
    /// Peek current byte without advancing (`None` = EOF).
    fn peek(&mut self) -> Option<u8>;
    /// Advance by one byte.
    fn bump(&mut self);
}

/// Slice cursor for host unit tests.
#[derive(Debug)]
pub struct SliceSource<'a> {
    pub bytes: &'a [u8],
    pub pos: usize,
}

impl<'a> SliceSource<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }
}

impl CharSource for SliceSource<'_> {
    fn peek(&mut self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }
    fn bump(&mut self) {
        if self.pos < self.bytes.len() {
            self.pos += 1;
        }
    }
}

fn digit_val(b: u8, base: u32) -> Option<u32> {
    let v = match b {
        b'0'..=b'9' => u32::from(b - b'0'),
        b'a'..=b'f' => u32::from(b - b'a') + 10,
        b'A'..=b'F' => u32::from(b - b'A') + 10,
        _ => return None,
    };
    if v < base { Some(v) } else { None }
}

/// Raw parsed integer result.
struct ParsedInt {
    neg: bool,
    mag: u64,
    overflow: bool,
    has_digits: bool,
    bad_grouping: bool,
    hit_eof: bool,
}

fn scan_integer(src: &mut dyn CharSource, flags: i32, punct: &Punct<'_>, force_hex: bool) -> ParsedInt {
    let mut neg = false;
    let mut has_sign = false;
    if let Some(c) = src.peek() {
        if c == b'-' {
            neg = true;
            has_sign = true;
            src.bump();
        } else if c == b'+' {
            has_sign = true;
            src.bump();
        }
    }
    let _ = has_sign;

    let basefield = flags & fmtflags::BASEFIELD;
    let mut base: u32 = if force_hex {
        16
    } else {
        match basefield {
            fmtflags::DEC => 10,
            fmtflags::OCT => 8,
            fmtflags::HEX => 16,
            _ => 0, // auto-detect
        }
    };

    let use_grouping = !punct.grouping.is_empty() && punct.grouping[0] != 0 && punct.grouping[0] < 127;
    let mut has_digits = false;
    let mut mag: u64 = 0;
    let mut overflow = false;
    let mut groups: Vec<usize> = Vec::new();
    let mut cur_group_len = 0usize;
    let mut bad_grouping = false;

    // Handle leading `0` / `0x` / `0X`.
    if base == 0 || base == 16 {
        if src.peek() == Some(b'0') {
            src.bump();
            if matches!(src.peek(), Some(b'x' | b'X')) {
                src.bump();
                base = 16;
                // Note: `0x` alone without following hex digits is NOT a valid number!
            } else {
                has_digits = true;
                cur_group_len = 1;
                if base == 0 {
                    base = 8;
                }
            }
        } else if base == 0 {
            base = 10;
        }
    }

    loop {
        match src.peek() {
            Some(c) if digit_val(c, base).is_some() => {
                let d = digit_val(c, base).unwrap();
                src.bump();
                has_digits = true;
                cur_group_len += 1;
                if !overflow {
                    match mag.checked_mul(u64::from(base)).and_then(|v| v.checked_add(u64::from(d))) {
                        Some(v) => mag = v,
                        None => overflow = true,
                    }
                }
            }
            Some(c) if use_grouping && c == punct.thousands_sep => {
                if cur_group_len == 0 {
                    bad_grouping = true;
                }
                groups.push(cur_group_len);
                cur_group_len = 0;
                src.bump();
            }
            Some(_) => break,
            None => {
                if !groups.is_empty() {
                    groups.push(cur_group_len);
                }
                return ParsedInt {
                    neg,
                    mag,
                    overflow,
                    has_digits,
                    bad_grouping: bad_grouping || !check_groups(&groups, punct.grouping),
                    hit_eof: true,
                };
            }
        }
    }
    if !groups.is_empty() {
        groups.push(cur_group_len);
    }
    ParsedInt {
        neg,
        mag,
        overflow,
        has_digits,
        bad_grouping: bad_grouping || !check_groups(&groups, punct.grouping),
        hit_eof: false,
    }
}

fn check_groups(groups: &[usize], spec: &[u8]) -> bool {
    if groups.is_empty() || spec.is_empty() {
        return true;
    }
    // Check right-to-left: all groups except leftmost must match spec exactly; leftmost must be <= spec and > 0.
    let mut s_idx = 0usize;
    for (rev_i, &len) in groups.iter().rev().enumerate() {
        let want = spec[s_idx] as usize;
        if want == 0 || want >= 127 {
            break;
        }
        let is_leftmost = rev_i + 1 == groups.len();
        if is_leftmost {
            if len == 0 || len > want {
                return false;
            }
        } else if len != want {
            return false;
        }
        if s_idx + 1 < spec.len() {
            s_idx += 1;
        }
    }
    true
}

/// Parse a signed integer in range `[min, max]`, updating `err` (`iostate`) and returning the
/// value to store (`0` on invalid syntax, clamped `min`/`max` on overflow).
pub fn parse_signed(src: &mut dyn CharSource, flags: i32, punct: &Punct<'_>, min: i64, max: i64, err: &mut i32) -> i64 {
    let p = scan_integer(src, flags, punct, false);
    if p.hit_eof {
        *err |= iostate::EOFBIT;
    }
    if !p.has_digits {
        *err |= iostate::FAILBIT;
        return 0;
    }
    if p.bad_grouping {
        *err |= iostate::FAILBIT;
    }
    if p.overflow {
        *err |= iostate::FAILBIT;
        return if p.neg { min } else { max };
    }
    if p.neg {
        let min_abs = min.unsigned_abs();
        if p.mag > min_abs {
            *err |= iostate::FAILBIT;
            min
        } else if p.mag == min_abs {
            min
        } else {
            -(p.mag as i64)
        }
    } else if p.mag > max as u64 {
        *err |= iostate::FAILBIT;
        max
    } else {
        p.mag as i64
    }
}

/// Parse an unsigned integer in range `[0, max]`, accepting leading `-` (negated modulo type
/// width, e.g. `-1` -> `max`, matching `istream_extract_numbers.cpp`).
pub fn parse_unsigned(
    src: &mut dyn CharSource,
    flags: i32,
    punct: &Punct<'_>,
    max: u64,
    err: &mut i32,
    force_hex: bool,
) -> u64 {
    let p = scan_integer(src, flags, punct, force_hex);
    if p.hit_eof {
        *err |= iostate::EOFBIT;
    }
    if !p.has_digits {
        *err |= iostate::FAILBIT;
        return 0;
    }
    if p.bad_grouping {
        *err |= iostate::FAILBIT;
    }
    if p.overflow || p.mag > max {
        *err |= iostate::FAILBIT;
        return max;
    }
    if p.neg { p.mag.wrapping_neg() & max } else { p.mag }
}

/// Parse a `bool` (`boolalpha` matches `punct.truename`/`punct.falsename`, else numeric 0/1;
/// values > 1 or < 0 store `true` and set `failbit`).
pub fn parse_bool(src: &mut dyn CharSource, flags: i32, punct: &Punct<'_>, err: &mut i32) -> bool {
    if flags & fmtflags::BOOLALPHA == 0 {
        let v = parse_signed(src, flags, punct, i32::MIN as i64, i32::MAX as i64, err);
        if v == 0 {
            return false;
        }
        if v == 1 {
            return true;
        }
        *err |= iostate::FAILBIT;
        return true;
    }
    // `boolalpha`: match `truename` and `falsename` character by character.
    let tn = punct.truename;
    let fn_ = punct.falsename;
    let mut t_ok = true;
    let mut f_ok = true;
    let mut pos = 0usize;
    loop {
        let t_done = t_ok && pos == tn.len();
        let f_done = f_ok && pos == fn_.len();
        // If one matched completely and the other cannot continue, we're done.
        if t_done && (!f_ok || f_done) {
            return true;
        }
        if f_done && !t_ok {
            return false;
        }
        let Some(c) = src.peek() else {
            *err |= iostate::EOFBIT;
            if t_done {
                return true;
            }
            if f_done {
                return false;
            }
            *err |= iostate::FAILBIT;
            return false;
        };
        let next_t = t_ok && pos < tn.len() && tn[pos] == c;
        let next_f = f_ok && pos < fn_.len() && fn_[pos] == c;
        if !next_t && !next_f {
            if t_done {
                return true;
            }
            if f_done {
                return false;
            }
            *err |= iostate::FAILBIT;
            return false;
        }
        src.bump();
        t_ok = next_t;
        f_ok = next_f;
        pos += 1;
    }
}

/// Parse a floating-point number (`double`), supporting decimal and `0x...` hex floats,
/// rejecting `"inf"` / `"nan"` and incomplete exponents (`"1e"`, `"1e+"`), and clamping
/// overflow (`"1e999"`) to `±Inf` with `failbit` (matching `istream_extract_numbers.cpp`).
pub fn parse_float(src: &mut dyn CharSource, _flags: i32, punct: &Punct<'_>, err: &mut i32) -> f64 {
    let mut buf = Vec::with_capacity(64);
    let mut neg = false;

    if let Some(c) = src.peek() {
        if c == b'-' {
            neg = true;
            buf.push(b'-');
            src.bump();
        } else if c == b'+' {
            buf.push(b'+');
            src.bump();
        }
    }

    let use_grouping = !punct.grouping.is_empty() && punct.grouping[0] != 0 && punct.grouping[0] < 127;
    let mut is_hex = false;
    let mut has_digits = false;

    // Check for `0x` / `0X` hex float prefix.
    if src.peek() == Some(b'0') {
        src.bump();
        if matches!(src.peek(), Some(b'x' | b'X')) {
            src.bump();
            is_hex = true;
        } else {
            buf.push(b'0');
            has_digits = true;
        }
    }

    if is_hex {
        return parse_hex_float(src, neg, punct, err);
    }

    // Integer part digits.
    let mut groups: Vec<usize> = Vec::new();
    let mut cur_group = usize::from(has_digits);
    let mut bad_grouping = false;
    loop {
        match src.peek() {
            Some(c) if c.is_ascii_digit() => {
                buf.push(c);
                has_digits = true;
                cur_group += 1;
                src.bump();
            }
            Some(c) if use_grouping && c == punct.thousands_sep => {
                if cur_group == 0 {
                    bad_grouping = true;
                }
                groups.push(cur_group);
                cur_group = 0;
                src.bump();
            }
            Some(_) => break,
            None => {
                *err |= iostate::EOFBIT;
                break;
            }
        }
    }
    if !groups.is_empty() {
        groups.push(cur_group);
        if bad_grouping || !check_groups(&groups, punct.grouping) {
            *err |= iostate::FAILBIT;
        }
    }

    // Decimal point and fractional digits.
    if src.peek() == Some(punct.decimal_point) {
        buf.push(b'.');
        src.bump();
        loop {
            match src.peek() {
                Some(c) if c.is_ascii_digit() => {
                    buf.push(c);
                    has_digits = true;
                    src.bump();
                }
                Some(_) => break,
                None => {
                    *err |= iostate::EOFBIT;
                    break;
                }
            }
        }
    }

    if !has_digits {
        *err |= iostate::FAILBIT;
        return 0.0;
    }

    // Optional exponent (`e` / `E`).
    if matches!(src.peek(), Some(b'e' | b'E')) {
        buf.push(b'e');
        src.bump();
        if let Some(c) = src.peek()
            && (c == b'+' || c == b'-')
        {
            buf.push(c);
            src.bump();
        }
        let mut has_exp_digits = false;
        loop {
            match src.peek() {
                Some(c) if c.is_ascii_digit() => {
                    buf.push(c);
                    has_exp_digits = true;
                    src.bump();
                }
                Some(_) => break,
                None => {
                    *err |= iostate::EOFBIT;
                    break;
                }
            }
        }
        if !has_exp_digits {
            *err |= iostate::FAILBIT;
            return 0.0;
        }
    }

    // Parse the normalized ASCII decimal float via Rust's exact IEEE-754 parser.
    let Ok(s) = core::str::from_utf8(&buf) else {
        *err |= iostate::FAILBIT;
        return 0.0;
    };
    match s.parse::<f64>() {
        Ok(v) => {
            if v.is_infinite() {
                *err |= iostate::FAILBIT;
            }
            v
        }
        Err(_) => {
            *err |= iostate::FAILBIT;
            0.0
        }
    }
}

/// Parse a hexadecimal floating-point literal after `0x` / `0X` (e.g. `0x10`, `0x1.8p+1`).
fn parse_hex_float(src: &mut dyn CharSource, neg: bool, punct: &Punct<'_>, err: &mut i32) -> f64 {
    let mut val: f64 = 0.0;
    let mut has_digits = false;
    loop {
        match src.peek() {
            Some(c) if digit_val(c, 16).is_some() => {
                let d = digit_val(c, 16).unwrap() as f64;
                val = val * 16.0 + d;
                has_digits = true;
                src.bump();
            }
            Some(_) => break,
            None => {
                *err |= iostate::EOFBIT;
                break;
            }
        }
    }
    if src.peek() == Some(punct.decimal_point) {
        src.bump();
        let mut scale = 1.0 / 16.0;
        loop {
            match src.peek() {
                Some(c) if digit_val(c, 16).is_some() => {
                    let d = digit_val(c, 16).unwrap() as f64;
                    val += d * scale;
                    scale /= 16.0;
                    has_digits = true;
                    src.bump();
                }
                Some(_) => break,
                None => {
                    *err |= iostate::EOFBIT;
                    break;
                }
            }
        }
    }
    if !has_digits {
        *err |= iostate::FAILBIT;
        return 0.0;
    }
    if matches!(src.peek(), Some(b'p' | b'P')) {
        src.bump();
        let mut exp_neg = false;
        if let Some(c) = src.peek() {
            if c == b'-' {
                exp_neg = true;
                src.bump();
            } else if c == b'+' {
                src.bump();
            }
        }
        let mut exp: i32 = 0;
        let mut has_exp = false;
        loop {
            match src.peek() {
                Some(c) if c.is_ascii_digit() => {
                    exp = exp.saturating_mul(10).saturating_add(i32::from(c - b'0'));
                    has_exp = true;
                    src.bump();
                }
                Some(_) => break,
                None => {
                    *err |= iostate::EOFBIT;
                    break;
                }
            }
        }
        if !has_exp {
            *err |= iostate::FAILBIT;
            return 0.0;
        }
        let signed_exp = if exp_neg { -exp } else { exp };
        // Scale by 2^signed_exp.
        if signed_exp > 0 {
            for _ in 0..signed_exp.min(2048) {
                val *= 2.0;
            }
        } else {
            for _ in 0..(-signed_exp).min(2048) {
                val *= 0.5;
            }
        }
    }
    if val.is_infinite() {
        *err |= iostate::FAILBIT;
    }
    if neg { -val } else { val }
}

/// Format an `f64` down to `f32` for `num_get::do_get(..., float&)`, setting `failbit` on
/// overflow to infinity.
pub fn narrow_to_f32(v: f64, err: &mut i32) -> f32 {
    let f = v as f32;
    if f.is_infinite() && !v.is_infinite() {
        *err |= iostate::FAILBIT;
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(bytes: Vec<u8>) -> String {
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn integer_formatting_cases() {
        let c = &Punct::CLASSIC;
        let def = fmtflags::DEFAULT;
        assert_eq!(s(format_signed(0, 32, def, 0, b' ', c)), "0");
        assert_eq!(s(format_signed(-123, 32, def, 0, b' ', c)), "-123");
        assert_eq!(s(format_signed(i64::MIN, 64, def, 0, b' ', c)), "-9223372036854775808");
        assert_eq!(s(format_unsigned(u64::MAX, def, 0, b' ', c)), "18446744073709551615");
        assert_eq!(s(format_signed(255, 32, fmtflags::HEX, 0, b' ', c)), "ff");
        assert_eq!(s(format_signed(255, 32, fmtflags::HEX | fmtflags::UPPERCASE, 0, b' ', c)), "FF");
        assert_eq!(s(format_signed(255, 32, fmtflags::HEX | fmtflags::SHOWBASE, 0, b' ', c)), "0xff");
        assert_eq!(
            s(format_signed(255, 32, fmtflags::HEX | fmtflags::SHOWBASE | fmtflags::UPPERCASE, 0, b' ', c)),
            "0XFF"
        );
        assert_eq!(s(format_signed(0, 32, fmtflags::HEX | fmtflags::SHOWBASE, 0, b' ', c)), "0");
        assert_eq!(s(format_signed(8, 32, fmtflags::OCT | fmtflags::SHOWBASE, 0, b' ', c)), "010");
        assert_eq!(s(format_signed(0, 32, fmtflags::OCT | fmtflags::SHOWBASE, 0, b' ', c)), "0");
        assert_eq!(s(format_signed(-1, 32, fmtflags::HEX, 0, b' ', c)), "ffffffff");
        assert_eq!(s(format_signed(-1, 64, fmtflags::HEX, 0, b' ', c)), "ffffffffffffffff");
        assert_eq!(s(format_signed(-1, 32, fmtflags::OCT, 0, b' ', c)), "37777777777");
        assert_eq!(s(format_signed(5, 32, def | fmtflags::SHOWPOS, 0, b' ', c)), "+5");
        assert_eq!(s(format_signed(0, 32, def | fmtflags::SHOWPOS, 0, b' ', c)), "+0");
        assert_eq!(s(format_signed(255, 32, fmtflags::HEX | fmtflags::SHOWPOS, 0, b' ', c)), "ff");
        assert_eq!(s(format_signed(42, 32, def, 6, b' ', c)), "    42");
        assert_eq!(s(format_signed(42, 32, def | fmtflags::LEFT, 6, b' ', c)), "42    ");
        assert_eq!(s(format_signed(-42, 32, def | fmtflags::INTERNAL, 6, b' ', c)), "-   42");
        assert_eq!(
            s(format_signed(255, 32, fmtflags::HEX | fmtflags::SHOWBASE | fmtflags::INTERNAL, 8, b' ', c)),
            "0x    ff"
        );
        assert_eq!(s(format_signed(-7, 32, def, 6, b'*', c)), "****-7");
        assert_eq!(s(format_pointer(0x1234, def, 0, b' ', c)), "0000000000001234");
        assert_eq!(s(format_pointer(0xAB, def, 18, b' ', c)), "  00000000000000AB");
    }

    #[test]
    fn grouping_and_numpunct_cases() {
        let p3 =
            Punct { decimal_point: b'.', thousands_sep: b',', grouping: b"\x03", truename: b"yes", falsename: b"no" };
        assert_eq!(s(format_signed(1_234_567, 32, fmtflags::DEFAULT, 0, b' ', &p3)), "1,234,567");
        assert_eq!(s(format_signed(-1_234_567, 32, fmtflags::DEFAULT, 0, b' ', &p3)), "-1,234,567");
        assert_eq!(s(format_signed(123, 32, fmtflags::DEFAULT, 0, b' ', &p3)), "123");
        assert_eq!(s(format_signed(0x123456, 32, fmtflags::HEX, 0, b' ', &p3)), "123,456");
        assert_eq!(s(format_unsigned(u64::MAX, fmtflags::DEFAULT, 0, b' ', &p3)), "18,446,744,073,709,551,615");
        assert_eq!(s(format_float(1_234_567.5, fmtflags::FIXED, 6, 0, b' ', &p3)), "1,234,567.500000");
        assert_eq!(s(format_float(1_234.5, fmtflags::DEFAULT, 6, 0, b' ', &p3)), "1,234.5");
        assert_eq!(s(format_bool(true, fmtflags::BOOLALPHA, 0, b' ', &p3)), "yes");
        assert_eq!(s(format_bool(false, fmtflags::BOOLALPHA, 0, b' ', &p3)), "no");
        assert_eq!(s(format_signed(1_234_567, 32, fmtflags::DEFAULT, 12, b' ', &p3)), "   1,234,567");
        assert_eq!(s(format_pointer(0x1234_5678, fmtflags::DEFAULT, 0, b' ', &p3)), "0,000,000,012,345,678");

        let p23 = Punct {
            decimal_point: b',',
            thousands_sep: b'.',
            grouping: b"\x02\x03",
            truename: b"ja",
            falsename: b"nein",
        };
        assert_eq!(s(format_float(1.5, fmtflags::DEFAULT, 6, 0, b' ', &p23)), "1,5");
        assert_eq!(s(format_signed(123_456_789, 32, fmtflags::DEFAULT, 0, b' ', &p23)), "1.234.567.89");
        assert_eq!(s(format_float(1234.567, fmtflags::FIXED, 2, 0, b' ', &p23)), "12.34,57");
        assert_eq!(s(format_float(1.5, fmtflags::SCIENTIFIC, 6, 0, b' ', &p23)), "1,500000e+00");

        let p_max =
            Punct { decimal_point: b'.', thousands_sep: b'\'', grouping: b"\x7f", truename: b"t", falsename: b"f" };
        assert_eq!(s(format_signed(12_345_678, 32, fmtflags::DEFAULT, 0, b' ', &p_max)), "12345678");
        let p1 = Punct { decimal_point: b'.', thousands_sep: b'_', grouping: b"\x01", truename: b"t", falsename: b"f" };
        assert_eq!(s(format_signed(12345, 32, fmtflags::DEFAULT, 0, b' ', &p1)), "1_2_3_4_5");
    }

    #[test]
    fn float_formatting_cases() {
        let c = &Punct::CLASSIC;
        let def = fmtflags::DEFAULT;
        assert_eq!(s(format_float(1.5, def, 6, 0, b' ', c)), "1.5");
        assert_eq!(s(format_float(1e6, def, 6, 0, b' ', c)), "1e+06");
        assert_eq!(s(format_float(1_234_567.0, def, 6, 0, b' ', c)), "1.23457e+06");
        assert_eq!(s(format_float(1e-5, def, 6, 0, b' ', c)), "1e-05");
        assert_eq!(s(format_float(1.5, fmtflags::FIXED, 6, 0, b' ', c)), "1.500000");
        assert_eq!(s(format_float(1.5, fmtflags::SCIENTIFIC, 6, 0, b' ', c)), "1.500000e+00");
        assert_eq!(s(format_float(1.5, fmtflags::SCIENTIFIC | fmtflags::UPPERCASE, 6, 0, b' ', c)), "1.500000E+00");
        assert_eq!(s(format_float(1.0, fmtflags::FLOATFIELD, 6, 0, b' ', c)), "0x1.0000000000000p+0");
        assert_eq!(s(format_float(1.0, def | fmtflags::SHOWPOINT, 6, 0, b' ', c)), "1.00000");
        assert_eq!(s(format_float(0.1, def, 17, 0, b' ', c)), "0.10000000000000001");
        assert_eq!(s(format_float(f64::INFINITY, def, 6, 0, b' ', c)), "inf");
        assert_eq!(s(format_float(f64::NEG_INFINITY, def, 6, 0, b' ', c)), "-inf");
        assert_eq!(s(format_float(f64::INFINITY, def | fmtflags::UPPERCASE, 6, 0, b' ', c)), "INF");
        assert_eq!(s(format_float(f64::from_bits(0xFFF8_0000_0000_0000), def, 6, 0, b' ', c)), "-nan(ind)");
        assert_eq!(s(format_float(f64::from_bits(0x7FF0_0000_0000_0001), def, 6, 0, b' ', c)), "nan(snan)");
        assert_eq!(s(format_float(f64::from_bits(0x7FF8_0000_0000_0000), def, 6, 0, b' ', c)), "nan");
    }

    #[test]
    fn integer_and_float_parsing_cases() {
        let c = &Punct::CLASSIC;
        let def = fmtflags::DEFAULT;

        let mut err = 0;
        let mut src = SliceSource::new(b"42");
        assert_eq!(parse_signed(&mut src, def, c, i32::MIN as i64, i32::MAX as i64, &mut err), 42);
        assert_eq!(err, iostate::EOFBIT);

        err = 0;
        let mut src = SliceSource::new(b"2147483648 ");
        assert_eq!(parse_signed(&mut src, def, c, i32::MIN as i64, i32::MAX as i64, &mut err), i32::MAX as i64);
        assert_eq!(err, iostate::FAILBIT);

        err = 0;
        let mut src = SliceSource::new(b"-2147483649 ");
        assert_eq!(parse_signed(&mut src, def, c, i32::MIN as i64, i32::MAX as i64, &mut err), i32::MIN as i64);
        assert_eq!(err, iostate::FAILBIT);

        err = 0;
        let mut src = SliceSource::new(b"-1 ");
        assert_eq!(parse_unsigned(&mut src, def, c, u32::MAX as u64, &mut err, false), u32::MAX as u64);
        assert_eq!(err, 0);

        err = 0;
        let mut src = SliceSource::new(b"08 ");
        assert_eq!(parse_signed(&mut src, 0, c, i32::MIN as i64, i32::MAX as i64, &mut err), 0);
        assert_eq!(err, 0);
        assert_eq!(src.peek(), Some(b'8'));

        err = 0;
        let mut src = SliceSource::new(b"0x ");
        assert_eq!(parse_signed(&mut src, fmtflags::HEX, c, i32::MIN as i64, i32::MAX as i64, &mut err), 0);
        assert_eq!(err, iostate::FAILBIT);

        err = 0;
        let mut src = SliceSource::new(b"1,234");
        assert_eq!(parse_signed(&mut src, def, c, i32::MIN as i64, i32::MAX as i64, &mut err), 1);
        assert_eq!(err, 0);
        assert_eq!(src.peek(), Some(b','));

        err = 0;
        let mut src = SliceSource::new(b"2 ");
        assert!(parse_bool(&mut src, def, c, &mut err));
        assert_eq!(err, iostate::FAILBIT);

        err = 0;
        let mut src = SliceSource::new(b"tru ");
        assert!(!parse_bool(&mut src, fmtflags::BOOLALPHA, c, &mut err));
        assert_eq!(err, iostate::FAILBIT);

        err = 0;
        let mut src = SliceSource::new(b"false ");
        assert!(!parse_bool(&mut src, fmtflags::BOOLALPHA, c, &mut err));
        assert_eq!(err, 0);

        // Floats
        for (input, want, want_err) in [
            (b"3.25 ".as_slice(), 3.25_f64, 0),
            (b"-2.5e2 ", -250.0, 0),
            (b".5 ", 0.5, 0),
            (b"5. ", 5.0, 0),
            (b"0x10 ", 16.0, 0),
            (b"1e ", 0.0, iostate::FAILBIT),
            (b"1e+ ", 0.0, iostate::FAILBIT),
            (b"inf ", 0.0, iostate::FAILBIT),
            (b"nan ", 0.0, iostate::FAILBIT),
            (b"1e999 ", f64::INFINITY, iostate::FAILBIT),
        ] {
            let mut e = 0;
            let mut s = SliceSource::new(input);
            let v = parse_float(&mut s, def, c, &mut e);
            assert_eq!(v.to_bits(), want.to_bits(), "input {:?}", core::str::from_utf8(input));
            assert_eq!(e, want_err, "err for {:?}", core::str::from_utf8(input));
        }
    }
}
