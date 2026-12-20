//! Miscellaneous CarbonCore helpers (`CSCopyMachineName`, `Gestalt`).

/// `gestaltUndefSelectorErr` (-5551).
pub const GESTALT_UNDEF_SELECTOR_ERR: i16 = -5551;

/// Machine name returned by `CSCopyMachineName`.
#[must_use]
pub const fn machine_name() -> &'static str {
    "Poly Virtual Mac"
}

/// Evaluates a `Gestalt` 4-byte selector (`OSType`).
///
/// Returns `None` when the selector is unknown (`gestaltUndefSelectorErr`).
#[must_use]
pub const fn gestalt(selector: u32) -> Option<i32> {
    match &selector.to_be_bytes() {
        b"sys1" => Some(13),
        b"sys2" => Some(0),
        b"sys3" => Some(0),
        b"sysv" => Some(0x1099),
        b"ram " | b"lram" => Some(0x4000_0000),
        b"cput" | b"proc" => Some(1),
        _ => None,
    }
}

/// Evaluates a `Gestalt` selector given as a 4-byte ASCII slice.
#[must_use]
pub const fn gestalt_bytes(selector: &[u8; 4]) -> Option<i32> {
    gestalt(u32::from_be_bytes(*selector))
}

/// Clean-room IEEE-754 `log2(x)` for `no_std` environments.
///
/// Uses exponent extraction plus an atanh-series expansion on `m in [1/sqrt(2), sqrt(2)]`
/// for full `f64` precision without third-party crates.
#[must_use]
pub fn log2(x: f64) -> f64 {
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if x.is_infinite() {
        return f64::INFINITY;
    }
    if x == 1.0 {
        return 0.0;
    }
    let mut bits = x.to_bits();
    let mut exp = ((bits >> 52) & 0x7ff) as i32 - 1023;
    if exp == -1023 {
        // Subnormal: normalize by multiplying by 2^54.
        let scaled = x * (1u64 << 54) as f64;
        bits = scaled.to_bits();
        exp = ((bits >> 52) & 0x7ff) as i32 - 1023 - 54;
    }
    let mant_bits = (bits & 0x000f_ffff_ffff_ffff) | 0x3ff0_0000_0000_0000;
    let mut m = f64::from_bits(mant_bits);
    // Reduce m into [sqrt(0.5), sqrt(2)] so |t| <= 0.1716.
    if m > core::f64::consts::SQRT_2 {
        m *= 0.5;
        exp += 1;
    }
    let t = (m - 1.0) / (m + 1.0);
    let t2 = t * t;
    // ln(m) = 2 * t * (1 + t^2/3 + t^4/5 + ... + t^18/19)
    let mut pow = t2;
    let mut sum = 1.0;
    for k in [3.0, 5.0, 7.0, 9.0, 11.0, 13.0, 15.0, 17.0, 19.0] {
        sum += pow / k;
        pow *= t2;
    }
    let ln_m = 2.0 * t * sum;
    exp as f64 + ln_m * core::f64::consts::LOG2_E
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_name_is_non_empty() {
        assert_eq!(machine_name(), "Poly Virtual Mac");
    }

    #[test]
    fn gestalt_selectors() {
        assert_eq!(gestalt_bytes(b"sys1"), Some(13));
        assert_eq!(gestalt_bytes(b"sys2"), Some(0));
        assert_eq!(gestalt_bytes(b"sys3"), Some(0));
        assert_eq!(gestalt_bytes(b"ram "), Some(0x4000_0000));
        assert_eq!(gestalt_bytes(b"zzzz"), None);
    }

    #[test]
    fn log2_special_and_values() {
        assert!(log2(-1.0).is_nan());
        assert!(log2(f64::NAN).is_nan());
        assert_eq!(log2(0.0), f64::NEG_INFINITY);
        assert_eq!(log2(f64::INFINITY), f64::INFINITY);
        assert_eq!(log2(1.0), 0.0);
        for &(x, want) in &[(2.0, 1.0), (8.0, 3.0), (0.5, -1.0), (1024.0, 10.0), (3.0, 1.584_962_500_721_156)] {
            assert!((log2(x) - want).abs() < 1e-12, "log2({x}) = {}, want {want}", log2(x));
        }
        let sub = f64::from_bits(1);
        assert!((log2(sub) - (-1074.0)).abs() < 1e-9);
    }
}
