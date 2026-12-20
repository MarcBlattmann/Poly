//! The first functions of our `oleaut32.dll` and `user32.dll` (ADR 0087):
//! `BSTR`s and `VARIANT`s, and two string functions of `user32`, as far
//! as they can be decided without a process.
//!
//! Sources: Learn's pages of `SysAllocString`, `SysAllocStringLen`,
//! `SysFreeString`, `SysStringLen`, `VariantInit`, `VariantClear`,
//! `VariantCopy`, the "BSTR" and "VARIANT structure" pages, `CharUpperW`,
//! `CharPrevExA`; `wtypes.h` / `oaidl.h` for `VARTYPE` values and the
//! `VARIANT` layout, `winerror.h` for the `HRESULT`s. The ordinals
//! `oleaut32.dll` exports these at are export-table data (Wine's
//! `oleaut32.spec` at the coverage map's revision, ADR 0087).

/// A `BSTR` is a 4-byte length prefix (the string's length in bytes, the
/// terminator not counted), the characters, and a 2-byte NUL terminator;
/// the `BSTR` points at the first character (Learn, "BSTR").
pub const BSTR_PREFIX: usize = 4;

/// The bytes to allocate for a `BSTR` of `chars` characters (prefix,
/// characters, terminator), or `None` if its byte length does not fit the
/// 32-bit prefix.
pub fn bstr_alloc_size(chars: u32) -> Option<usize> {
    let bytes = u32::try_from(u64::from(chars) * 2).ok()?;
    Some(BSTR_PREFIX + bytes as usize + 2)
}

/// `sizeof(VARIANT)` on x64 (`oaidl.h`: `vt`, three reserved `WORD`s, and
/// a 16-byte union, the largest member being `BRECORD`'s two pointers).
pub const VARIANT_SIZE: usize = 24;
/// Where the value starts.
pub const VARIANT_VALUE: usize = 8;

/// `VARTYPE` values (`wtypes.h`).
pub const VT_EMPTY: u16 = 0;
pub const VT_NULL: u16 = 1;
pub const VT_I2: u16 = 2;
pub const VT_I4: u16 = 3;
pub const VT_R4: u16 = 4;
pub const VT_R8: u16 = 5;
pub const VT_CY: u16 = 6;
pub const VT_DATE: u16 = 7;
pub const VT_BSTR: u16 = 8;
pub const VT_DISPATCH: u16 = 9;
pub const VT_ERROR: u16 = 10;
pub const VT_BOOL: u16 = 11;
pub const VT_VARIANT: u16 = 12;
pub const VT_UNKNOWN: u16 = 13;
pub const VT_DECIMAL: u16 = 14;
pub const VT_I1: u16 = 16;
pub const VT_UI1: u16 = 17;
pub const VT_UI2: u16 = 18;
pub const VT_UI4: u16 = 19;
pub const VT_I8: u16 = 20;
pub const VT_UI8: u16 = 21;
pub const VT_INT: u16 = 22;
pub const VT_UINT: u16 = 23;
pub const VT_RECORD: u16 = 36;
pub const VT_VECTOR: u16 = 0x1000;
pub const VT_ARRAY: u16 = 0x2000;
pub const VT_BYREF: u16 = 0x4000;
pub const VT_RESERVED: u16 = 0x8000;
pub const VT_TYPEMASK: u16 = 0x0FFF;

/// `HRESULT`s (`winerror.h`).
pub const S_OK: u32 = 0;
pub const E_NOTIMPL: u32 = 0x8000_4001;
pub const E_INVALIDARG: u32 = 0x8007_0057;
pub const E_OUTOFMEMORY: u32 = 0x8007_000E;
pub const DISP_E_TYPEMISMATCH: u32 = 0x8002_0005;
pub const DISP_E_BADVARTYPE: u32 = 0x8002_0008;
pub const DISP_E_OVERFLOW: u32 = 0x8002_000A;

/// What a `VARIANT` of type `vt` holds, for `VariantClear` and
/// `VariantCopy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// A value copied by its bits (numbers, dates, booleans, `VT_EMPTY`,
    /// `VT_NULL`, `VT_DECIMAL`, and everything `VT_BYREF`: a reference the
    /// variant does not own, Learn).
    Bits,
    /// A `BSTR` it owns.
    Bstr,
    /// An interface pointer it holds a reference on (`IUnknown::AddRef`,
    /// vtable slot 1; `Release`, slot 2).
    Interface,
    /// An array or a record: Poly has no `SAFEARRAY` or `IRecordInfo` yet,
    /// so the call fails with `E_NOTIMPL` (Poly's choice; a stub, ADR 0087).
    Unsupported,
    /// Not a type a `VARIANT` may have: `DISP_E_BADVARTYPE`.
    Bad,
}

/// Whether `t` (without flags) is a type the "VARIANT structure" page lets
/// a `VARIANT` hold by value: `VT_EMPTY` to `VT_DECIMAL` but the
/// by-reference-only `VT_VARIANT`, `VT_I1` to `VT_UINT`, and `VT_RECORD`.
fn by_value(t: u16) -> bool {
    matches!(t, 0..=11 | 13 | 14 | 16..=23 | VT_RECORD)
}

/// Classify `vt`.
pub fn held(vt: u16) -> Held {
    let t = vt & VT_TYPEMASK;
    if vt & (VT_RESERVED | VT_VECTOR) != 0 {
        return Held::Bad;
    }
    if vt & VT_BYREF != 0 {
        return if by_value(t) || t == VT_VARIANT { Held::Bits } else { Held::Bad };
    }
    if vt & VT_ARRAY != 0 {
        return if by_value(t) || t == VT_VARIANT { Held::Unsupported } else { Held::Bad };
    }
    match t {
        VT_BSTR => Held::Bstr,
        VT_DISPATCH | VT_UNKNOWN => Held::Interface,
        VT_RECORD => Held::Unsupported,
        t if by_value(t) => Held::Bits,
        _ => Held::Bad,
    }
}

/// `CharUpperW`'s argument: Learn: "If the high-order word of this
/// parameter is zero, the low-order word must contain a single character".
pub fn is_single_char(arg: usize) -> bool {
    arg >> 16 == 0
}

/// `CharPrevExA` in a single-byte code page (every code page Poly has,
/// ADR 0079: 1252, 437 and UTF-8, which has no lead bytes in Learn's
/// sense): the byte before `current`, or `start` when `current` is at or
/// before it (Learn).
pub fn char_prev(start: usize, current: usize) -> usize {
    if current <= start { start } else { current - 1 }
}

// ----- VariantChangeType conversion logic -------------------------------------------------------

/// Extract a numeric value held by a variant as `(f64, Option<exact_i128>)`.
pub fn var_number(vt: u16, bits: u64) -> Option<(f64, Option<i128>)> {
    let i = |v: i128| Some((v as f64, Some(v)));
    match vt {
        VT_I1 => i(i128::from(bits as u8 as i8)),
        VT_UI1 => i(i128::from(bits as u8)),
        VT_I2 => i(i128::from(bits as u16 as i16)),
        VT_UI2 => i(i128::from(bits as u16)),
        VT_I4 | VT_INT | VT_ERROR => i(i128::from(bits as u32 as i32)),
        VT_UI4 | VT_UINT => i(i128::from(bits as u32)),
        VT_I8 => i(i128::from(bits as i64)),
        VT_UI8 => i(i128::from(bits)),
        VT_BOOL => i(if bits as u16 == 0 { 0 } else { -1 }),
        VT_R4 => Some((f64::from(f32::from_bits(bits as u32)), None)),
        VT_R8 | VT_DATE => Some((f64::from_bits(bits), None)),
        VT_CY => Some(((bits as i64) as f64 / 10000.0, None)),
        VT_EMPTY => i(0),
        _ => None,
    }
}

fn f64_trunc(f: f64) -> f64 {
    if !f.is_finite() || f.abs() >= 4_503_599_627_370_496.0 { f } else { (f as i64) as f64 }
}

fn f64_round(f: f64) -> f64 {
    if !f.is_finite() {
        return f;
    }
    let t = f64_trunc(f);
    if (f - t).abs() >= 0.5 { t + f.signum() } else { t }
}

/// Round half to even (banker's rounding, per Microsoft Learn `VariantChangeType` docs).
pub fn round_half_to_even(f: f64) -> f64 {
    if !f.is_finite() {
        return f;
    }
    let r = f64_round(f);
    if (f - f64_trunc(f)).abs() == 0.5 && (r as i64) & 1 != 0 { r - f.signum() } else { r }
}

/// Format a numeric or boolean variant as text (plain decimal; booleans are `"True"` / `"False"`).
pub fn var_number_text(vt: u16, bits: u64) -> Option<alloc::string::String> {
    let (f, i) = var_number(vt, bits)?;
    if vt == VT_BOOL {
        return Some(alloc::string::String::from(if i == Some(0) { "False" } else { "True" }));
    }
    Some(match i {
        Some(v) => alloc::format!("{v}"),
        None => {
            if f.is_finite() && f == f64_trunc(f) && f.abs() < 1e15 {
                alloc::format!("{}", f as i64)
            } else {
                alloc::format!("{f}")
            }
        }
    })
}

/// Parse a decimal number string (optional sign, fractional part, and scientific exponent)
/// preserving exact `i128` precision for pure integers (`VT_I8` / `VT_UI8`).
pub fn parse_var_number(s: &str) -> Option<(f64, Option<i128>)> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    // Try exact signed/unsigned integer first so large I8/UI8 strings never lose precision in f64.
    if !t.contains(['.', 'e', 'E'])
        && let Ok(v) = t.parse::<i128>()
    {
        return Some((v as f64, Some(v)));
    }
    let (neg, rest) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let (mantissa, exp_str) = match rest.find(['e', 'E']) {
        Some(idx) => (&rest[..idx], Some(&rest[idx + 1..])),
        None => (rest, None),
    };
    let (ip, fp) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if (ip.is_empty() && fp.is_empty())
        || !ip.bytes().all(|c| c.is_ascii_digit())
        || !fp.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let mut v = 0f64;
    for c in ip.bytes() {
        v = v * 10.0 + f64::from(c - b'0');
    }
    let mut scale = 0.1;
    for c in fp.bytes() {
        v += f64::from(c - b'0') * scale;
        scale /= 10.0;
    }
    if let Some(es) = exp_str {
        if es.is_empty() {
            return None;
        }
        let exp: i32 = es.parse().ok()?;
        let factor = if exp >= 0 {
            let mut p = 1.0f64;
            for _ in 0..exp.min(400) {
                p *= 10.0;
            }
            p
        } else {
            let mut p = 1.0f64;
            for _ in 0..(-exp).min(400) {
                p /= 10.0;
            }
            p
        };
        v *= factor;
    }
    if neg {
        v = -v;
    }
    if !v.is_finite() {
        return None;
    }
    Some((v, None))
}

/// Convert a parsed/extracted number `(f, exact_int)` to target variant type `to`.
pub fn to_var_number(to: u16, f: f64, i: Option<i128>) -> Result<u64, u32> {
    let int = |lo: i128, hi: i128| -> Result<i128, u32> {
        let v = match i {
            Some(exact) => exact,
            None => {
                if !f.is_finite() {
                    return Err(DISP_E_OVERFLOW);
                }
                let rounded = round_half_to_even(f);
                if !(-1.7e38..=1.7e38).contains(&rounded) {
                    return Err(DISP_E_OVERFLOW);
                }
                rounded as i128
            }
        };
        if v < lo || v > hi { Err(DISP_E_OVERFLOW) } else { Ok(v) }
    };
    Ok(match to {
        VT_I1 => int(-128, 127)? as i8 as u8 as u64,
        VT_UI1 => int(0, 255)? as u64,
        VT_I2 => int(-32768, 32767)? as i16 as u16 as u64,
        VT_UI2 => int(0, 65535)? as u64,
        VT_I4 | VT_INT => int(i128::from(i32::MIN), i128::from(i32::MAX))? as i32 as u32 as u64,
        VT_UI4 | VT_UINT => int(0, i128::from(u32::MAX))? as u64,
        VT_I8 => int(i128::from(i64::MIN), i128::from(i64::MAX))? as i64 as u64,
        VT_UI8 => int(0, i128::from(u64::MAX))? as u64,
        VT_R4 => u64::from((f as f32).to_bits()),
        VT_R8 | VT_DATE => f.to_bits(),
        VT_CY => ((f * 10000.0) as i64) as u64,
        VT_BOOL => {
            if f != 0.0 {
                0xFFFF
            } else {
                0
            }
        }
        _ => return Err(DISP_E_TYPEMISMATCH),
    })
}

/// Convert a string to a target numeric/bool variant type (used by `VariantChangeType`).
pub fn parse_bstr_to_number(s: &str, to: u16) -> Result<u64, u32> {
    let trimmed = s.trim();
    if to == VT_BOOL {
        if trimmed.eq_ignore_ascii_case("true") {
            return Ok(0xFFFF);
        }
        if trimmed.eq_ignore_ascii_case("false") {
            return Ok(0);
        }
    }
    let (f, i) = parse_var_number(trimmed).ok_or(DISP_E_TYPEMISMATCH)?;
    to_var_number(to, f, i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bstr_sizes() {
        assert_eq!(bstr_alloc_size(0), Some(6));
        assert_eq!(bstr_alloc_size(5), Some(4 + 10 + 2));
        assert_eq!(bstr_alloc_size(0x7FFF_FFFF), Some(4 + 0xFFFF_FFFE + 2));
        assert_eq!(bstr_alloc_size(0x8000_0000), None);
    }

    #[test]
    fn variant_types() {
        assert_eq!(held(VT_EMPTY), Held::Bits);
        assert_eq!(held(3), Held::Bits, "VT_I4");
        assert_eq!(held(VT_DECIMAL), Held::Bits);
        assert_eq!(held(VT_BSTR), Held::Bstr);
        assert_eq!(held(VT_UNKNOWN), Held::Interface);
        assert_eq!(held(VT_DISPATCH), Held::Interface);
        assert_eq!(held(VT_BSTR | VT_BYREF), Held::Bits);
        assert_eq!(held(VT_UNKNOWN | VT_BYREF), Held::Bits, "Learn: a reference is not released");
        assert_eq!(held(VT_VARIANT | VT_BYREF), Held::Bits);
        assert_eq!(held(VT_VARIANT), Held::Bad);
        assert_eq!(held(VT_BSTR | VT_ARRAY), Held::Unsupported);
        assert_eq!(held(VT_RECORD), Held::Unsupported);
        assert_eq!(held(15), Held::Bad);
        assert_eq!(held(64), Held::Bad, "VT_FILETIME is not a VARIANT type");
        assert_eq!(held(3 | VT_VECTOR), Held::Bad);
        assert_eq!(held(3 | VT_RESERVED), Held::Bad);
    }

    #[test]
    fn variant_conversions_bstr_i4_i8_r8_bool() {
        // I4 <-> BSTR
        assert_eq!(var_number_text(VT_I4, (-42i32) as u32 as u64).as_deref(), Some("-42"));
        assert_eq!(parse_bstr_to_number("  -42 ", VT_I4), Ok((-42i32) as u32 as u64));
        assert_eq!(parse_bstr_to_number("2147483648", VT_I4), Err(DISP_E_OVERFLOW));

        // Exact I8 / UI8 beyond f64 precision (2^53 + 1 = 9007199254740993)
        let exact_i8: i64 = 9_007_199_254_740_993;
        assert_eq!(parse_bstr_to_number("9007199254740993", VT_I8), Ok(exact_i8 as u64));
        assert_eq!(var_number_text(VT_I8, exact_i8 as u64).as_deref(), Some("9007199254740993"));
        assert_eq!(parse_bstr_to_number("18446744073709551615", VT_UI8), Ok(u64::MAX));
        assert_eq!(parse_bstr_to_number("18446744073709551616", VT_UI8), Err(DISP_E_OVERFLOW));

        // R8 scientific notation & banker's rounding
        let r8 = f64::from_bits(parse_bstr_to_number("1.25e2", VT_R8).unwrap());
        assert!((r8 - 125.0).abs() < 1e-9);
        assert_eq!(to_var_number(VT_I4, 2.5, None), Ok(2));
        assert_eq!(to_var_number(VT_I4, 3.5, None), Ok(4));
        assert_eq!(to_var_number(VT_I4, f64::NAN, None), Err(DISP_E_OVERFLOW));
        assert_eq!(var_number_text(VT_R8, f64::INFINITY.to_bits()).as_deref(), Some("inf"));

        // BOOL <-> BSTR / I4
        assert_eq!(var_number_text(VT_BOOL, 0xFFFF).as_deref(), Some("True"));
        assert_eq!(var_number_text(VT_BOOL, 0).as_deref(), Some("False"));
        assert_eq!(parse_bstr_to_number("true", VT_BOOL), Ok(0xFFFF));
        assert_eq!(parse_bstr_to_number("FALSE", VT_BOOL), Ok(0));
        assert_eq!(parse_bstr_to_number("notabool", VT_BOOL), Err(DISP_E_TYPEMISMATCH));
        assert_eq!(to_var_number(VT_BOOL, 5.0, Some(5)), Ok(0xFFFF));
        assert_eq!(to_var_number(VT_BOOL, 0.0, Some(0)), Ok(0));
    }

    #[test]
    fn user32_strings() {
        assert!(is_single_char(0x61));
        assert!(is_single_char(0xFFFF));
        assert!(!is_single_char(0x1_0000));
        assert_eq!(char_prev(100, 105), 104);
        assert_eq!(char_prev(100, 100), 100);
        assert_eq!(char_prev(100, 90), 100);
    }
}
