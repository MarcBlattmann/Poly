//! Floating-point parsing for `strtod`, `strtof`, and `atof` (C11 7.22.1.3).

/// Exact powers of 10 representable without rounding in IEEE-754 `f64`.
const POW10_EXACT: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20,
    1e21, 1e22,
];

#[inline]
const fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

#[inline]
const fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Parses a NUL-terminated string as `f64`, returning `(value, bytes_used, erange)`.
///
/// If no subject sequence is found, returns `(0.0, 0, false)`.
///
/// # Safety
/// `s` must point to a NUL-terminated byte string.
pub unsafe fn parse_f64(s: *const u8) -> (f64, usize, bool) {
    let mut len = 0;
    // SAFETY: caller guarantees `s` is NUL-terminated.
    while unsafe { *s.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `s` has `len` valid bytes before the terminating NUL.
    let bytes = unsafe { core::slice::from_raw_parts(s, len) };
    parse_f64_bytes(bytes)
}

/// Parses a NUL-terminated string as `f32`, returning `(value, bytes_used, erange)`.
///
/// # Safety
/// `s` must point to a NUL-terminated byte string.
pub unsafe fn parse_f32(s: *const u8) -> (f32, usize, bool) {
    // SAFETY: caller guarantees `s` is NUL-terminated.
    let (v, used, mut erange) = unsafe { parse_f64(s) };
    if used == 0 {
        return (0.0, 0, false);
    }
    let f = v as f32;
    if (v.is_finite() && f.is_infinite()) || (v != 0.0 && f == 0.0) {
        erange = true;
    }
    (f, used, erange)
}

/// `atof`: equivalent to `parse_f64(s).0`.
///
/// # Safety
/// `s` must point to a NUL-terminated byte string.
pub unsafe fn atof(s: *const u8) -> f64 {
    // SAFETY: caller guarantees `s` is NUL-terminated.
    unsafe { parse_f64(s).0 }
}

/// Parses a byte slice as `f64`, returning `(value, bytes_used, erange)`.
pub fn parse_f64_bytes(s: &[u8]) -> (f64, usize, bool) {
    let mut i = 0;
    while i < s.len() && is_space(s[i]) {
        i += 1;
    }
    if i >= s.len() {
        return (0.0, 0, false);
    }

    let neg = match s[i] {
        b'-' => {
            i += 1;
            true
        }
        b'+' => {
            i += 1;
            false
        }
        _ => false,
    };

    if i >= s.len() {
        return (0.0, 0, false);
    }

    // Check inf / infinity.
    if starts_with_ignore_case(&s[i..], b"inf") {
        let mut end = i + 3;
        if starts_with_ignore_case(&s[end..], b"inity") {
            end += 5;
        }
        let val = if neg { f64::NEG_INFINITY } else { f64::INFINITY };
        return (val, end, false);
    }

    // Check nan / nan(n-char-sequence).
    if starts_with_ignore_case(&s[i..], b"nan") {
        let mut end = i + 3;
        if end < s.len() && s[end] == b'(' {
            let mut j = end + 1;
            let mut valid = true;
            while j < s.len() && s[j] != b')' {
                let c = s[j];
                if !(c.is_ascii_alphanumeric() || c == b'_') {
                    valid = false;
                    break;
                }
                j += 1;
            }
            if valid && j < s.len() && s[j] == b')' {
                end = j + 1;
            }
        }
        let val = if neg { -f64::NAN } else { f64::NAN };
        return (val, end, false);
    }

    // Check hexadecimal floating-point literal (0x...p...).
    if s[i] == b'0' && i + 1 < s.len() && matches!(s[i + 1], b'x' | b'X') {
        if let Some((val, end, erange)) = parse_hex_float(s, i + 2, neg) {
            return (val, end, erange);
        }
        // Fallback: the leading '0' itself is a valid decimal float.
        return (if neg { -0.0 } else { 0.0 }, i + 1, false);
    }

    parse_dec_float(s, i, neg)
}

fn starts_with_ignore_case(s: &[u8], prefix: &[u8]) -> bool {
    if s.len() < prefix.len() {
        return false;
    }
    s[..prefix.len()].iter().zip(prefix.iter()).all(|(a, b)| a.to_ascii_lowercase() == *b)
}

fn parse_dec_float(s: &[u8], start: usize, neg: bool) -> (f64, usize, bool) {
    let mut i = start;
    let mut mant: u128 = 0;
    let mut digits = 0usize;
    let mut sig_digits = 0usize;
    let mut dec_exp: i64 = 0;
    let mut truncated_nonzero = false;

    while i < s.len() && s[i].is_ascii_digit() {
        let d = u128::from(s[i] - b'0');
        digits += 1;
        if sig_digits == 0 && d == 0 {
            // Leading zero.
        } else if sig_digits < 38 {
            mant = mant * 10 + d;
            sig_digits += 1;
        } else {
            dec_exp += 1;
            if d != 0 {
                truncated_nonzero = true;
            }
        }
        i += 1;
    }

    if i < s.len() && s[i] == b'.' {
        i += 1;
        while i < s.len() && s[i].is_ascii_digit() {
            let d = u128::from(s[i] - b'0');
            digits += 1;
            if sig_digits == 0 && d == 0 {
                dec_exp -= 1;
            } else if sig_digits < 38 {
                mant = mant * 10 + d;
                sig_digits += 1;
                dec_exp -= 1;
            } else if d != 0 {
                truncated_nonzero = true;
            }
            i += 1;
        }
    }

    if digits == 0 {
        return (0.0, 0, false);
    }

    // Optional decimal exponent.
    let exp_start = i;
    if i < s.len() && matches!(s[i], b'e' | b'E') {
        let mut j = i + 1;
        let exp_neg = if j < s.len() {
            match s[j] {
                b'-' => {
                    j += 1;
                    true
                }
                b'+' => {
                    j += 1;
                    false
                }
                _ => false,
            }
        } else {
            false
        };
        let mut exp_digits = 0usize;
        let mut exp_val: i64 = 0;
        while j < s.len() && s[j].is_ascii_digit() {
            exp_digits += 1;
            if exp_val < 1_000_000 {
                exp_val = exp_val * 10 + i64::from(s[j] - b'0');
            }
            j += 1;
        }
        if exp_digits > 0 {
            dec_exp = if exp_neg { dec_exp.saturating_sub(exp_val) } else { dec_exp.saturating_add(exp_val) };
            i = j;
        } else {
            i = exp_start;
        }
    }

    if mant == 0 && !truncated_nonzero {
        return (if neg { -0.0 } else { 0.0 }, i, false);
    }

    // Effective magnitude is approximately 10^(dec_exp + sig_digits - 1).
    let sci_exp = dec_exp.saturating_add(sig_digits as i64 - 1);
    if sci_exp > 309 {
        let val = if neg { f64::NEG_INFINITY } else { f64::INFINITY };
        return (val, i, true);
    }
    if sci_exp < -326 {
        return (if neg { -0.0 } else { 0.0 }, i, true);
    }

    let (mut val, erange) = scale_dec_to_f64(mant, dec_exp);
    if neg {
        val = -val;
    }
    (val, i, erange)
}

fn scale_dec_to_f64(mant: u128, dec_exp: i64) -> (f64, bool) {
    let mut val = mant as f64;
    if dec_exp == 0 {
        return (val, false);
    }
    if dec_exp > 0 {
        let mut rem = dec_exp as u32;
        if rem <= 22 {
            val *= POW10_EXACT[rem as usize];
        } else {
            // Split to avoid premature overflow of the multiplier.
            let step = pow10_pos(rem.min(308));
            val *= step;
            rem -= rem.min(308);
            if rem > 0 {
                val *= pow10_pos(rem);
            }
        }
        if val.is_infinite() {
            return (f64::INFINITY, true);
        }
        (val, false)
    } else {
        let mut rem = (-dec_exp) as u32;
        if rem <= 22 {
            val /= POW10_EXACT[rem as usize];
        } else {
            // Divide in chunks of <= 308 so the divisor itself never overflows to inf.
            while rem > 0 {
                let chunk = rem.min(308);
                val /= pow10_pos(chunk);
                rem -= chunk;
            }
        }
        if val == 0.0 {
            return (0.0, true);
        }
        (val, false)
    }
}

fn pow10_pos(mut exp: u32) -> f64 {
    let mut result = 1.0_f64;
    let mut base = 10.0_f64;
    while exp > 0 {
        if exp & 1 != 0 {
            result *= base;
        }
        exp >>= 1;
        if exp > 0 {
            base *= base;
        }
    }
    result
}

fn parse_hex_float(s: &[u8], start: usize, neg: bool) -> Option<(f64, usize, bool)> {
    let mut i = start;
    let mut mant: u64 = 0;
    let mut bits_used = 0usize;
    let mut sticky = false;
    let mut digits = 0usize;
    let mut bin_exp: i64 = 0;

    while i < s.len() {
        let Some(d) = hex_digit(s[i]) else {
            break;
        };
        digits += 1;
        if bits_used == 0 && d == 0 {
            // Leading zero.
        } else if bits_used < 56 {
            mant = (mant << 4) | u64::from(d);
            bits_used += 4;
        } else {
            bin_exp += 4;
            if d != 0 {
                sticky = true;
            }
        }
        i += 1;
    }

    if i < s.len() && s[i] == b'.' {
        i += 1;
        while i < s.len() {
            let Some(d) = hex_digit(s[i]) else {
                break;
            };
            digits += 1;
            if bits_used == 0 && d == 0 {
                bin_exp -= 4;
            } else if bits_used < 56 {
                mant = (mant << 4) | u64::from(d);
                bits_used += 4;
                bin_exp -= 4;
            } else if d != 0 {
                sticky = true;
            }
            i += 1;
        }
    }

    if digits == 0 {
        return None;
    }

    // Optional binary exponent (p/P).
    let exp_start = i;
    if i < s.len() && matches!(s[i], b'p' | b'P') {
        let mut j = i + 1;
        let exp_neg = if j < s.len() {
            match s[j] {
                b'-' => {
                    j += 1;
                    true
                }
                b'+' => {
                    j += 1;
                    false
                }
                _ => false,
            }
        } else {
            false
        };
        let mut exp_digits = 0usize;
        let mut exp_val: i64 = 0;
        while j < s.len() && s[j].is_ascii_digit() {
            exp_digits += 1;
            if exp_val < 1_000_000 {
                exp_val = exp_val * 10 + i64::from(s[j] - b'0');
            }
            j += 1;
        }
        if exp_digits > 0 {
            bin_exp = if exp_neg { bin_exp.saturating_sub(exp_val) } else { bin_exp.saturating_add(exp_val) };
            i = j;
        } else {
            i = exp_start;
        }
    }

    if mant == 0 && !sticky {
        return Some((if neg { -0.0 } else { 0.0 }, i, false));
    }

    // Normalize `mant` so its highest set bit is at bit 52 (53-bit significand).
    let msb = 63 - mant.leading_zeros() as i64;
    let mut exp2 = bin_exp.saturating_add(msb);
    let mut sig = mant;
    if msb > 52 {
        let shift = (msb - 52) as u32;
        let mask = (1u64 << shift) - 1;
        let dropped = sig & mask;
        let half = 1u64 << (shift - 1);
        sig >>= shift;
        if dropped > half || (dropped == half && (sticky || (sig & 1) != 0)) {
            sig += 1;
            if sig == (1u64 << 53) {
                sig >>= 1;
                exp2 += 1;
            }
        }
    } else if msb < 52 {
        sig <<= (52 - msb) as u32;
    }

    let sign = if neg { 1u64 << 63 } else { 0 };
    if exp2 > 1023 {
        return Some((f64::from_bits(sign | 0x7ff0_0000_0000_0000), i, true));
    }
    if exp2 >= -1022 {
        let biased = (exp2 + 1023) as u64;
        let bits = sign | (biased << 52) | (sig & 0x000f_ffff_ffff_ffff);
        return Some((f64::from_bits(bits), i, false));
    }

    // Subnormal range: shift right by (-1022 - exp2).
    let shift = (-1022 - exp2) as u64;
    if shift > 53 {
        return Some((f64::from_bits(sign), i, true));
    }
    let shift_u32 = shift as u32;
    let mask = (1u64 << shift_u32) - 1;
    let dropped = sig & mask;
    let half = 1u64 << (shift_u32 - 1);
    let mut sub = sig >> shift_u32;
    if dropped > half || (dropped == half && (sticky || (sub & 1) != 0)) {
        sub += 1;
    }
    let erange = sub == 0;
    Some((f64::from_bits(sign | sub), i, erange))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &[u8]) -> (f64, usize, bool) {
        // SAFETY: all test slices are NUL-terminated.
        unsafe { parse_f64(s.as_ptr()) }
    }

    #[test]
    fn basic_decimal_and_whitespace() {
        let (v, used, erange) = parse(b"   -123.456xyz\0");
        assert!((v + 123.456).abs() < 1e-12);
        assert_eq!(used, 11);
        assert!(!erange);

        let (v, used, erange) = parse(b"+0.5e2\0");
        assert_eq!(v, 50.0);
        assert_eq!(used, 6);
        assert!(!erange);

        let (v, used, erange) = parse(b"abc\0");
        assert_eq!(v, 0.0);
        assert_eq!(used, 0);
        assert!(!erange);
    }

    #[test]
    fn inf_and_nan() {
        let (v, used, erange) = parse(b"inf\0");
        assert!(v.is_infinite() && v.is_sign_positive());
        assert_eq!(used, 3);
        assert!(!erange);

        let (v, used, erange) = parse(b"-INFINITY!\0");
        assert!(v.is_infinite() && v.is_sign_negative());
        assert_eq!(used, 9);
        assert!(!erange);

        let (v, used, erange) = parse(b"NaN(abc)\0");
        assert!(v.is_nan());
        assert_eq!(used, 8);
        assert!(!erange);
    }

    #[test]
    fn hex_floats() {
        let (v, used, erange) = parse(b"0x1.8p1\0");
        assert_eq!(v, 3.0);
        assert_eq!(used, 7);
        assert!(!erange);

        let (v, used, erange) = parse(b"-0x1p-2\0");
        assert_eq!(v, -0.25);
        assert_eq!(used, 7);
        assert!(!erange);

        let (v, _, erange) = parse(b"0x1p2000\0");
        assert!(v.is_infinite() && v.is_sign_positive());
        assert!(erange);

        let (v, _, erange) = parse(b"-0x1p-2000\0");
        assert!(v == 0.0 && v.is_sign_negative());
        assert!(erange);
    }

    #[test]
    fn decimal_overflow_and_underflow() {
        let (v, _, erange) = parse(b"1e400\0");
        assert!(v.is_infinite() && v.is_sign_positive());
        assert!(erange);

        let (v, _, erange) = parse(b"-1e400\0");
        assert!(v.is_infinite() && v.is_sign_negative());
        assert!(erange);

        let (v, _, erange) = parse(b"1e-400\0");
        assert!(v == 0.0 && v.is_sign_positive());
        assert!(erange);
    }

    #[test]
    fn parse_f32_and_atof() {
        // SAFETY: test slice is NUL-terminated.
        let (f, used, erange) = unsafe { parse_f32(c"1e50".as_ptr().cast()) };
        assert!(f.is_infinite());
        assert_eq!(used, 4);
        assert!(erange);

        // SAFETY: test slice is NUL-terminated.
        let v = unsafe { atof(c"3.5".as_ptr().cast()) };
        assert_eq!(v, 3.5);
    }
}
