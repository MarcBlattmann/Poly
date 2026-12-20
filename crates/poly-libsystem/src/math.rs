//! Pure-Rust, `#![no_std]` implementations of the 85 `libsystem_m` math
//! symbols imported by Chrome (ADR 0258).
//!
//! No `std` float intrinsics (`f64::sin`, `f64::exp`, etc.) and no external
//! crates are used; every function is implemented with clean-room IEEE-754 bit
//! manipulation, range reduction, and polynomial / continued-fraction
//! approximations.

#![allow(clippy::excessive_precision)]

// ---------------------------------------------------------------------------
// Darwin <math.h> / <fenv.h> constants and ABI structs
// ---------------------------------------------------------------------------

/// Darwin `fpclassify` return value for NaN.
pub const FP_NAN: i32 = 1;
/// Darwin `fpclassify` return value for `±inf`.
pub const FP_INFINITE: i32 = 2;
/// Darwin `fpclassify` return value for `±0.0`.
pub const FP_ZERO: i32 = 3;
/// Darwin `fpclassify` return value for normal numbers.
pub const FP_NORMAL: i32 = 4;
/// Darwin `fpclassify` return value for subnormal numbers.
pub const FP_SUBNORMAL: i32 = 5;

/// `math_errhandling` flag indicating `errno` reporting.
pub const MATH_ERRNO: i32 = 1;
/// `math_errhandling` flag indicating floating-point exception reporting.
pub const MATH_ERREXCEPT: i32 = 2;

/// Darwin x86-64 `math_errhandling` value (`MATH_ERREXCEPT = 2`).
#[allow(non_upper_case_globals)]
pub const math_errhandling: i32 = MATH_ERREXCEPT;

/// Darwin `FP_ILOGB0` / `FP_ILOGBNAN` (`INT_MIN`).
const FP_ILOGB0: i32 = i32::MIN;
const FP_ILOGBNAN: i32 = i32::MIN;

/// Return type of Darwin's `__sincos_stret`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DoublePair {
    pub sin: f64,
    pub cos: f64,
}

/// Return type of Darwin's `__sincosf_stret`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FloatPair {
    pub sin: f32,
    pub cos: f32,
}

/// x86-64 80-bit extended-precision floating-point value (little-endian).
///
/// Layout: `sig` holds the explicit integer bit (bit 63) and 63-bit fraction;
/// `exp_sign` holds the sign bit (bit 15) and 15-bit biased exponent (bias 16383).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct F80 {
    pub sig: u64,
    pub exp_sign: u16,
}

// ---------------------------------------------------------------------------
// High-precision mathematical constants
// ---------------------------------------------------------------------------

const PI: f64 = core::f64::consts::PI;
const PIO2: f64 = core::f64::consts::FRAC_PI_2;
const PIO4: f64 = core::f64::consts::FRAC_PI_4;
const PIO6: f64 = core::f64::consts::FRAC_PI_6;
const INV_PIO2: f64 = core::f64::consts::FRAC_2_PI;

// Split pi/2 for Cody-Waite range reduction:
// PIO2_1 + PIO2_2 + PIO2_3 ≈ pi/2 to ~158 bits.
const PIO2_1: f64 = 1.57079632673412561417; // 0x3ff921fb54400000
const PIO2_2: f64 = 6.07710050630396597660e-11; // 0x3dd0b4611a600000
const PIO2_3: f64 = 2.02226624879595063154e-21; // 0x3ba3198a2e037073

const LN2: f64 = core::f64::consts::LN_2;
const LN2_HI: f64 = 0.69314718036912381649; // 0x3fe62e42fee00000
const LN2_LO: f64 = 1.90821492927058770002e-10; // 0x3dea39ef35793c76
const INV_LN2: f64 = core::f64::consts::LOG2_E;

#[allow(dead_code)]
const LN10: f64 = core::f64::consts::LN_10;
const LN10_HI: f64 = core::f64::consts::LN_10;
const LN10_LO: f64 = -2.17075622338224935080e-16;
const INV_LN10: f64 = core::f64::consts::LOG10_E;
const LOG2_10: f64 = core::f64::consts::LOG2_10;

#[allow(dead_code)]
const SQRT2_OVER_2: f64 = core::f64::consts::FRAC_1_SQRT_2;
const SQRT2: f64 = core::f64::consts::SQRT_2;
const SQRT3: f64 = 1.73205080756887729353;
const TAN_PIO12: f64 = 0.26794919243112270647; // 2 - sqrt(3)
const INV_SQRT_PI: f64 = 0.56418958354775628695;
const TWO_OVER_SQRT_PI: f64 = core::f64::consts::FRAC_2_SQRT_PI;

const SIGN_MASK_F64: u64 = 0x8000_0000_0000_0000;
const MAG_MASK_F64: u64 = 0x7fff_ffff_ffff_ffff;
const EXP_MASK_F64: u64 = 0x7ff0_0000_0000_0000;
const FRAC_MASK_F64: u64 = 0x000f_ffff_ffff_ffff;

const SIGN_MASK_F32: u32 = 0x8000_0000;
const MAG_MASK_F32: u32 = 0x7fff_ffff;
const EXP_MASK_F32: u32 = 0x7f80_0000;
const FRAC_MASK_F32: u32 = 0x007f_ffff;

// ---------------------------------------------------------------------------
// Internal bit-manipulation helpers
// ---------------------------------------------------------------------------

#[inline]
fn copysign_f64(mag: f64, sign: f64) -> f64 {
    f64::from_bits((mag.to_bits() & MAG_MASK_F64) | (sign.to_bits() & SIGN_MASK_F64))
}

#[inline]
fn copysign_f32(mag: f32, sign: f32) -> f32 {
    f32::from_bits((mag.to_bits() & MAG_MASK_F32) | (sign.to_bits() & SIGN_MASK_F32))
}

#[inline]
fn is_negative_f64(x: f64) -> bool {
    (x.to_bits() & SIGN_MASK_F64) != 0
}

#[inline]
fn trunc_f64(x: f64) -> f64 {
    let bits = x.to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i32 - 1023;
    if exp < 0 {
        return f64::from_bits(bits & SIGN_MASK_F64);
    }
    if exp >= 52 {
        return x;
    }
    let mask = !((1u64 << (52 - exp)) - 1);
    f64::from_bits(bits & mask)
}

#[inline]
fn floor_f64(x: f64) -> f64 {
    let t = trunc_f64(x);
    if x < t { t - 1.0 } else { t }
}

#[inline]
fn ceil_f64(x: f64) -> f64 {
    let t = trunc_f64(x);
    if x > t { t + 1.0 } else { t }
}

/// Round to nearest integer, ties away from zero.
#[inline]
fn round_f64(x: f64) -> f64 {
    let bits = x.to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i32 - 1023;
    if exp < 0 {
        if exp == -1 {
            // |x| >= 0.5
            return copysign_f64(1.0, x);
        }
        return f64::from_bits(bits & SIGN_MASK_F64);
    }
    if exp >= 52 {
        return x;
    }
    let frac_bits = 52 - exp;
    let half = 1u64 << (frac_bits - 1);
    let rounded = (bits + half) & !((1u64 << frac_bits) - 1);
    f64::from_bits(rounded)
}

/// Round to nearest integer, ties to even.
#[inline]
fn rint_even_f64(x: f64) -> f64 {
    let bits = x.to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i32 - 1023;
    if exp >= 52 {
        return x;
    }
    const TOINT: f64 = 4_503_599_627_370_496.0; // 2^52
    if is_negative_f64(x) {
        let r = (x - TOINT) + TOINT;
        if r == 0.0 { -0.0 } else { r }
    } else {
        let r = (x + TOINT) - TOINT;
        if r == 0.0 { 0.0 } else { r }
    }
}

/// Round `f32` to nearest integer, ties to even.
#[inline]
fn rint_even_f32(x: f32) -> f32 {
    let bits = x.to_bits();
    let exp = ((bits >> 23) & 0xff) as i32 - 127;
    if exp >= 23 {
        return x;
    }
    const TOINT: f32 = 8_388_608.0; // 2^23
    if (bits & SIGN_MASK_F32) != 0 {
        let r = (x - TOINT) + TOINT;
        if r == 0.0 { -0.0 } else { r }
    } else {
        let r = (x + TOINT) - TOINT;
        if r == 0.0 { 0.0 } else { r }
    }
}

/// Return true if finite `x` is an exact mathematical integer.
#[inline]
fn is_int_f64(x: f64) -> bool {
    x.is_finite() && trunc_f64(x) == x
}

/// Return true if finite `x` is an odd integer.
#[inline]
fn is_odd_int_f64(x: f64) -> bool {
    if !x.is_finite() {
        return false;
    }
    let bits = x.to_bits() & MAG_MASK_F64;
    let exp = (bits >> 52) as i32 - 1023;
    if exp < 0 {
        return false;
    }
    if exp > 52 {
        return false;
    }
    if exp == 0 {
        return (bits & FRAC_MASK_F64) == 0;
    }
    let frac_bits = 52 - exp;
    let frac = bits & FRAC_MASK_F64;
    // All bits below the units bit must be zero, and the units bit must be 1.
    let low_mask = (1u64 << frac_bits) - 1;
    (frac & low_mask) == 0 && (frac & (1u64 << frac_bits)) != 0
}

/// Exact integer floor square root of a `u128`.
fn isqrt_u128(n: u128) -> u128 {
    if n < 2 {
        return n;
    }
    let mut bit = 1u128 << ((127 - n.leading_zeros()) & !1);
    let mut rem = n;
    let mut res = 0u128;
    while bit != 0 {
        if rem >= res + bit {
            rem -= res + bit;
            res = (res >> 1) + bit;
        } else {
            res >>= 1;
        }
        bit >>= 2;
    }
    res
}

/// Decompose a finite non-zero `|x|` into `(sig, exp)` such that
/// `|x| = sig * 2^exp` and `1 << 52 <= sig < 1 << 53`.
#[inline]
fn decompose_f64(x: f64) -> (u64, i32) {
    let bits = x.to_bits() & MAG_MASK_F64;
    let biased = (bits >> 52) as i32;
    let frac = bits & FRAC_MASK_F64;
    if biased == 0 {
        let shift = frac.leading_zeros() as i32 - 11;
        (frac << shift, -1022 - 52 - shift)
    } else {
        (frac | (1u64 << 52), biased - 1023 - 52)
    }
}

/// Construct a positive `f64` from `(sig, exp)` representing `sig * 2^exp`.
/// Assumes `sig == 0 || (1 << 52 <= sig < 1 << 53)`.
#[inline]
fn compose_f64(sig: u64, exp: i32) -> f64 {
    if sig == 0 {
        return 0.0;
    }
    let biased = exp + 1023 + 52;
    if biased >= 2047 {
        return f64::INFINITY;
    }
    if biased >= 1 {
        return f64::from_bits(((biased as u64) << 52) | (sig & FRAC_MASK_F64));
    }
    if biased <= -54 {
        return 0.0;
    }
    let scaled = f64::from_bits((((biased + 54) as u64) << 52) | (sig & FRAC_MASK_F64));
    scaled * f64::from_bits((1023u64 - 54) << 52)
}

// ---------------------------------------------------------------------------
// 80-bit extended precision helpers (for `powl`)
// ---------------------------------------------------------------------------

/// Convert an x86-64 80-bit extended-precision float (`F80`) to `f64`.
pub fn f80_to_f64(v: F80) -> f64 {
    let sign = ((v.exp_sign >> 15) as u64) << 63;
    let exp = (v.exp_sign & 0x7fff) as i32;
    let sig = v.sig;

    if exp == 0 && sig == 0 {
        return f64::from_bits(sign);
    }
    if exp == 0x7fff {
        let frac = sig & 0x7fff_ffff_ffff_ffff;
        if frac == 0 {
            return f64::from_bits(sign | EXP_MASK_F64);
        }
        return f64::from_bits(sign | EXP_MASK_F64 | 0x0008_0000_0000_0000 | (frac >> 11));
    }
    // Normalize pseudo-denormal / subnormal values
    let mut e = if exp == 0 { -16382 } else { exp - 16383 };
    let mut s = sig;
    if (s & 0x8000_0000_0000_0000) == 0 {
        if s == 0 {
            return f64::from_bits(sign);
        }
        let shift = s.leading_zeros() as i32;
        s <<= shift;
        e -= shift;
    }
    // Now bit 63 is the implicit 1 bit, bits 62..11 are the 52-bit f64 fraction,
    // and bits 10..0 are the rounding bits.
    let biased = e + 1023;
    if biased >= 2047 {
        return f64::from_bits(sign | EXP_MASK_F64);
    }
    if biased >= 1 {
        let mut frac = (s >> 11) & FRAC_MASK_F64;
        let rem = s & 0x7ff;
        if rem > 0x400 || (rem == 0x400 && (frac & 1) != 0) {
            frac += 1;
            if frac > FRAC_MASK_F64 {
                let next_biased = biased + 1;
                if next_biased >= 2047 {
                    return f64::from_bits(sign | EXP_MASK_F64);
                }
                return f64::from_bits(sign | ((next_biased as u64) << 52));
            }
        }
        return f64::from_bits(sign | ((biased as u64) << 52) | frac);
    }
    // Subnormal or underflow in f64
    let shift = 1 - biased;
    if shift > 64 {
        return f64::from_bits(sign);
    }
    let total_shift = 11 + shift;
    if total_shift >= 64 {
        let round_up = total_shift == 64 && (s > (1u64 << 63));
        return f64::from_bits(sign | u64::from(round_up));
    }
    let half = 1u64 << (total_shift - 1);
    let low_mask = (1u64 << total_shift) - 1;
    let rem = s & low_mask;
    let mut frac = s >> total_shift;
    if rem > half || (rem == half && (frac & 1) != 0) {
        frac += 1;
    }
    f64::from_bits(sign | frac)
}

/// Convert an `f64` to an x86-64 80-bit extended-precision float (`F80`).
pub fn f64_to_f80(v: f64) -> F80 {
    let bits = v.to_bits();
    let sign = ((bits >> 63) as u16) << 15;
    let biased = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & FRAC_MASK_F64;

    if biased == 0 {
        if frac == 0 {
            return F80 { sig: 0, exp_sign: sign };
        }
        let shift = frac.leading_zeros() as i32 - 11;
        let e = -1022 - shift;
        let sig = (frac << shift) << 11;
        return F80 { sig, exp_sign: sign | ((e + 16383) as u16) };
    }
    if biased == 0x7ff {
        if frac == 0 {
            return F80 { sig: 0x8000_0000_0000_0000, exp_sign: sign | 0x7fff };
        }
        return F80 { sig: 0xc000_0000_0000_0000 | (frac << 11), exp_sign: sign | 0x7fff };
    }
    let e = biased - 1023;
    let sig = 0x8000_0000_0000_0000 | (frac << 11);
    F80 { sig, exp_sign: sign | ((e + 16383) as u16) }
}

// ---------------------------------------------------------------------------
// Classification, environment, and NaN helpers
// ---------------------------------------------------------------------------

/// `fpclassifyf` returning Darwin `<math.h>` constants.
pub fn fpclassifyf(x: f32) -> i32 {
    let bits = x.to_bits() & MAG_MASK_F32;
    if bits == 0 {
        FP_ZERO
    } else if bits < 0x0080_0000 {
        FP_SUBNORMAL
    } else if bits < EXP_MASK_F32 {
        FP_NORMAL
    } else if bits == EXP_MASK_F32 {
        FP_INFINITE
    } else {
        FP_NAN
    }
}

/// `feclearexcept` (no-op stub returning success).
pub fn feclearexcept(_excepts: i32) -> i32 {
    0
}

/// `feraiseexcept` (no-op stub returning success).
pub fn feraiseexcept(_excepts: i32) -> i32 {
    0
}

/// `nan`: returns a quiet `f64` NaN.
///
/// # Safety
/// If `tagp` is non-null, it must point to a readable NUL-terminated string.
pub unsafe fn nan(tagp: *const u8) -> f64 {
    let _ = tagp;
    f64::NAN
}

/// `nanf`: returns a quiet `f32` NaN.
///
/// # Safety
/// If `tagp` is non-null, it must point to a readable NUL-terminated string.
pub unsafe fn nanf(tagp: *const u8) -> f32 {
    let _ = tagp;
    f32::NAN
}

// ---------------------------------------------------------------------------
// Basic operations, rounding, and IEEE-754 manipulation
// ---------------------------------------------------------------------------

/// `fabs`: absolute value of `x`.
pub fn fabs(x: f64) -> f64 {
    f64::from_bits(x.to_bits() & MAG_MASK_F64)
}

/// `sqrt`: correctly rounded IEEE-754 square root using integer `isqrt_u128`.
pub fn sqrt(x: f64) -> f64 {
    if x.is_nan() || x == 0.0 || x == f64::INFINITY {
        return x;
    }
    if x < 0.0 {
        return f64::NAN;
    }
    let (mut sig, mut exp) = decompose_f64(x);
    // Align so total exponent (exp - 52) is even: sig represents [1, 4).
    if (exp & 1) != 0 {
        sig <<= 1;
        exp -= 1;
    }
    let scaled = (sig as u128) << 54;
    let mut q = isqrt_u128(scaled);
    let rem = scaled - q * q;
    // q has 54 bits: bit 53 is integer bit, bits 52..1 fraction, bit 0 round bit.
    if (q & 1) != 0 && (rem > 0 || (q & 2) != 0) {
        q += 1;
    }
    let mut mant = (q >> 1) as u64;
    let mut out_exp = exp / 2 - 26;
    if mant >= (1u64 << 53) {
        mant >>= 1;
        out_exp += 1;
    }
    compose_f64(mant, out_exp)
}

/// `ceilf`.
pub fn ceilf(x: f32) -> f32 {
    if x.is_nan() || x.is_infinite() || x == 0.0 {
        return x;
    }
    ceil_f64(x as f64) as f32
}

/// `floorf`.
pub fn floorf(x: f32) -> f32 {
    if x.is_nan() || x.is_infinite() || x == 0.0 {
        return x;
    }
    floor_f64(x as f64) as f32
}

/// `truncf`.
pub fn truncf(x: f32) -> f32 {
    if x.is_nan() || x.is_infinite() || x == 0.0 {
        return x;
    }
    trunc_f64(x as f64) as f32
}

/// `roundf` (halfway away from zero).
pub fn roundf(x: f32) -> f32 {
    if x.is_nan() || x.is_infinite() || x == 0.0 {
        return x;
    }
    round_f64(x as f64) as f32
}

/// `nearbyintf` (round to nearest, ties to even).
pub fn nearbyintf(x: f32) -> f32 {
    if x.is_nan() || x.is_infinite() || x == 0.0 {
        return x;
    }
    rint_even_f32(x)
}

/// `llround` (halfway away from zero, saturating to `i64` bounds).
pub fn llround(x: f64) -> i64 {
    if x.is_nan() {
        return 0;
    }
    let r = round_f64(x);
    if r >= 9_223_372_036_854_775_808.0 {
        i64::MAX
    } else if r <= -9_223_372_036_854_775_808.0 {
        i64::MIN
    } else {
        r as i64
    }
}

/// `llroundf`.
pub fn llroundf(x: f32) -> i64 {
    llround(x as f64)
}

/// `lround` (LP64 Darwin `long` is 64-bit).
pub fn lround(x: f64) -> i64 {
    llround(x)
}

/// `lroundf`.
pub fn lroundf(x: f32) -> i64 {
    llround(x as f64)
}

/// `frexp`.
///
/// # Safety
/// `exp` must be a valid, aligned pointer to writable `i32`.
pub unsafe fn frexp(x: f64, exp: *mut i32) -> f64 {
    if x == 0.0 || !x.is_finite() {
        if !exp.is_null() {
            // SAFETY: caller guarantees `exp` is valid when non-null.
            unsafe { *exp = 0 };
        }
        return x;
    }
    let sign = x.to_bits() & SIGN_MASK_F64;
    let mut y = fabs(x);
    let mut e = 0i32;
    let mut bits = y.to_bits();
    if (bits >> 52) == 0 {
        y *= f64::from_bits((1023u64 + 54) << 52);
        bits = y.to_bits();
        e = -54;
    }
    e += ((bits >> 52) & 0x7ff) as i32 - 1022;
    if !exp.is_null() {
        // SAFETY: caller guarantees `exp` is valid when non-null.
        unsafe { *exp = e };
    }
    f64::from_bits(sign | (1022u64 << 52) | (bits & FRAC_MASK_F64))
}

/// `frexpf`.
///
/// # Safety
/// `exp` must be a valid, aligned pointer to writable `i32`.
pub unsafe fn frexpf(x: f32, exp: *mut i32) -> f32 {
    if x == 0.0 || !x.is_finite() {
        if !exp.is_null() {
            // SAFETY: caller guarantees `exp` is valid when non-null.
            unsafe { *exp = 0 };
        }
        return x;
    }
    // SAFETY: caller guarantees `exp` is valid when non-null.
    unsafe { frexp(x as f64, exp) as f32 }
}

/// `ldexp`.
pub fn ldexp(x: f64, exp: i32) -> f64 {
    if x == 0.0 || !x.is_finite() || exp == 0 {
        return x;
    }
    let sign = x.to_bits() & SIGN_MASK_F64;
    let mut y = fabs(x);
    let mut e = exp;
    let mut biased = ((y.to_bits() >> 52) & 0x7ff) as i32;
    if biased == 0 {
        y *= f64::from_bits((1023u64 + 54) << 52);
        biased = ((y.to_bits() >> 52) & 0x7ff) as i32;
        if e < i32::MIN + 54 {
            return f64::from_bits(sign);
        }
        e -= 54;
    }
    if e > 3000 {
        return f64::from_bits(sign | EXP_MASK_F64);
    }
    if e < -3000 {
        return f64::from_bits(sign);
    }
    let new_biased = biased + e;
    if new_biased >= 2047 {
        return f64::from_bits(sign | EXP_MASK_F64);
    }
    if new_biased >= 1 {
        return f64::from_bits(sign | ((new_biased as u64) << 52) | (y.to_bits() & FRAC_MASK_F64));
    }
    if new_biased <= -54 {
        return f64::from_bits(sign);
    }
    let scaled = f64::from_bits(sign | (((new_biased + 54) as u64) << 52) | (y.to_bits() & FRAC_MASK_F64));
    scaled * f64::from_bits((1023u64 - 54) << 52)
}

/// `ldexpf`.
pub fn ldexpf(x: f32, exp: i32) -> f32 {
    if x == 0.0 || !x.is_finite() || exp == 0 {
        return x;
    }
    ldexp(x as f64, exp) as f32
}

/// `ilogbf`.
pub fn ilogbf(x: f32) -> i32 {
    let bits = x.to_bits() & MAG_MASK_F32;
    if bits == 0 {
        return FP_ILOGB0;
    }
    if bits == EXP_MASK_F32 {
        return i32::MAX;
    }
    if bits > EXP_MASK_F32 {
        return FP_ILOGBNAN;
    }
    let biased = (bits >> 23) as i32;
    if biased == 0 {
        let frac = bits & FRAC_MASK_F32;
        let shift = frac.leading_zeros() as i32 - 8;
        -126 - shift
    } else {
        biased - 127
    }
}

/// `modf`.
///
/// # Safety
/// `iptr` must be a valid, aligned pointer to writable `f64`.
pub unsafe fn modf(x: f64, iptr: *mut f64) -> f64 {
    if x.is_nan() {
        if !iptr.is_null() {
            // SAFETY: caller guarantees `iptr` is valid when non-null.
            unsafe { *iptr = x };
        }
        return x;
    }
    if x.is_infinite() {
        if !iptr.is_null() {
            // SAFETY: caller guarantees `iptr` is valid when non-null.
            unsafe { *iptr = x };
        }
        return copysign_f64(0.0, x);
    }
    let int_part = trunc_f64(x);
    if !iptr.is_null() {
        // SAFETY: caller guarantees `iptr` is valid when non-null.
        unsafe { *iptr = int_part };
    }
    if x == int_part { copysign_f64(0.0, x) } else { x - int_part }
}

/// `modff`.
///
/// # Safety
/// `iptr` must be a valid, aligned pointer to writable `f32`.
pub unsafe fn modff(x: f32, iptr: *mut f32) -> f32 {
    if x.is_nan() {
        if !iptr.is_null() {
            // SAFETY: caller guarantees `iptr` is valid when non-null.
            unsafe { *iptr = x };
        }
        return x;
    }
    if x.is_infinite() {
        if !iptr.is_null() {
            // SAFETY: caller guarantees `iptr` is valid when non-null.
            unsafe { *iptr = x };
        }
        return copysign_f32(0.0, x);
    }
    let int_part = trunc_f64(x as f64) as f32;
    if !iptr.is_null() {
        // SAFETY: caller guarantees `iptr` is valid when non-null.
        unsafe { *iptr = int_part };
    }
    if x == int_part { copysign_f32(0.0, x) } else { x - int_part }
}

/// `nextafter`.
pub fn nextafter(x: f64, y: f64) -> f64 {
    if x.is_nan() || y.is_nan() {
        return x + y;
    }
    if x == y {
        return y;
    }
    if x == 0.0 {
        return copysign_f64(f64::from_bits(1), y);
    }
    let bits = x.to_bits();
    let away = (x > 0.0) == (y > x);
    if away { f64::from_bits(bits + 1) } else { f64::from_bits(bits - 1) }
}

/// `nextafterf`.
pub fn nextafterf(x: f32, y: f32) -> f32 {
    if x.is_nan() || y.is_nan() {
        return x + y;
    }
    if x == y {
        return y;
    }
    if x == 0.0 {
        return copysign_f32(f32::from_bits(1), y);
    }
    let bits = x.to_bits();
    let away = (x > 0.0) == (y > x);
    if away { f32::from_bits(bits + 1) } else { f32::from_bits(bits - 1) }
}

// ---------------------------------------------------------------------------
// Remainder and fused multiply-add
// ---------------------------------------------------------------------------

/// Bit-by-bit exact reduction returning `(remainder_mag, quotient_is_odd)`.
fn rem_core_f64(ax: f64, ay: f64) -> (f64, bool) {
    let (mut mx, mut ex) = decompose_f64(ax);
    let (my, ey) = decompose_f64(ay);
    while ex > ey {
        if mx >= my {
            mx -= my;
        }
        mx <<= 1;
        ex -= 1;
    }
    let mut q_odd = false;
    if mx >= my {
        mx -= my;
        q_odd = true;
    }
    if mx == 0 {
        return (0.0, q_odd);
    }
    let shift = mx.leading_zeros() as i32 - 11;
    mx <<= shift;
    ex -= shift;
    (compose_f64(mx, ex), q_odd)
}

/// `fmod`.
pub fn fmod(x: f64, y: f64) -> f64 {
    if x.is_nan() || y.is_nan() {
        return x + y;
    }
    if x.is_infinite() || y == 0.0 {
        return f64::NAN;
    }
    if y.is_infinite() {
        return x;
    }
    let ax = fabs(x);
    let ay = fabs(y);
    if ax < ay {
        return x;
    }
    if ax == ay {
        return copysign_f64(0.0, x);
    }
    let (r, _) = rem_core_f64(ax, ay);
    copysign_f64(r, x)
}

/// `fmodf`.
pub fn fmodf(x: f32, y: f32) -> f32 {
    if x.is_nan() || y.is_nan() {
        return x + y;
    }
    fmod(x as f64, y as f64) as f32
}

/// `remainder` (IEEE-754 remainder, quotient rounded to nearest even).
pub fn remainder(x: f64, y: f64) -> f64 {
    if x.is_nan() || y.is_nan() {
        return x + y;
    }
    if x.is_infinite() || y == 0.0 {
        return f64::NAN;
    }
    if y.is_infinite() {
        return x;
    }
    let ax = fabs(x);
    let ay = fabs(y);
    let (mut r, q_odd) = if ax < ay { (ax, false) } else { rem_core_f64(ax, ay) };
    let half_y = ay * 0.5;
    if r > half_y || (r == half_y && q_odd) {
        r -= ay;
    }
    if is_negative_f64(x) { -r } else { r }
}

/// Exact fused multiply-add for `f64` using `u128` product and alignment.
pub fn fma(x: f64, y: f64, z: f64) -> f64 {
    if x.is_nan() || y.is_nan() || z.is_nan() {
        return x * y + z;
    }
    let p_sign = is_negative_f64(x) ^ is_negative_f64(y);
    let z_sign = is_negative_f64(z);
    if !x.is_finite() || !y.is_finite() {
        if x == 0.0 || y == 0.0 {
            return f64::NAN;
        }
        let inf_p = if p_sign { f64::NEG_INFINITY } else { f64::INFINITY };
        return inf_p + z;
    }
    if !z.is_finite() {
        return z;
    }
    if x == 0.0 || y == 0.0 {
        return z;
    }
    if z == 0.0 {
        return x * y;
    }

    let (mx, ex) = decompose_f64(x);
    let (my, ey) = decompose_f64(y);
    let (mz, ez) = decompose_f64(z);

    // Exact product p = mx * my * 2^(ex + ey), with 104 <= msb(p) <= 105.
    let mut p = (mx as u128) * (my as u128);
    let mut ep = ex + ey;
    // Normalize p to have msb at bit 105 (so we have exact integer tracking).
    if p < (1u128 << 105) {
        p <<= 1;
        ep -= 1;
    }
    // Wait: value is p * 2^ep where 2^105 <= p < 2^106.
    // Normalize z to have msb at bit 105 as well.
    let z_mag = (mz as u128) << 53;
    let ez_norm = ez - 53;

    // Order operands so (a_mag, a_exp, a_sign) >= (b_mag, b_exp, b_sign) in magnitude.
    let (a_mag, a_exp, a_sign, b_mag, b_exp, b_sign) = if ep > ez_norm || (ep == ez_norm && p >= z_mag) {
        (p, ep, p_sign, z_mag, ez_norm, z_sign)
    } else {
        (z_mag, ez_norm, z_sign, p, ep, p_sign)
    };

    let diff = a_exp - b_exp;
    let (mag, mut exp, res_sign) = if a_sign == b_sign {
        let mut sticky = 0u128;
        let b_shifted = if diff >= 120 {
            sticky = 1;
            0
        } else if diff > 0 {
            let mask = (1u128 << diff) - 1;
            if (b_mag & mask) != 0 {
                sticky = 1;
            }
            b_mag >> diff
        } else {
            b_mag
        };
        // Shift left by 1 to make room for sticky bit at LSB and avoid carry loss.
        let sum = ((a_mag + b_shifted) << 1) | sticky;
        (sum, a_exp - 1, a_sign)
    } else {
        if diff == 0 && a_mag == b_mag {
            return 0.0; // IEEE-754 exact cancellation yields +0.0
        }
        let mut sticky = 0u128;
        let b_shifted = if diff >= 120 {
            sticky = 1;
            0
        } else if diff > 0 {
            let mask = (1u128 << diff) - 1;
            if (b_mag & mask) != 0 {
                sticky = 1;
            }
            b_mag >> diff
        } else {
            b_mag
        };
        let mut d = (a_mag << 1) - (b_shifted << 1);
        d -= sticky;
        (d, a_exp - 1, a_sign)
    };

    if mag == 0 {
        return 0.0;
    }

    // Normalize mag so we know its highest set bit position.
    let top_bit = 127 - mag.leading_zeros() as i32;
    let e_unbiased = top_bit + exp;
    // Target exponent for bit 52 (normal minimum is -1022).
    let shift = if e_unbiased < -1022 {
        // Subnormal result: LSB represents 2^-1074.
        -1074 - exp
    } else {
        top_bit - 52
    };

    let mut mant: u64;
    if shift <= 0 {
        mant = (mag << (-shift)) as u64;
        exp += shift;
    } else if shift >= 128 {
        return if res_sign { -0.0 } else { 0.0 };
    } else {
        let half = 1u128 << (shift - 1);
        let mask = (1u128 << shift) - 1;
        let rem = mag & mask;
        mant = (mag >> shift) as u64;
        if rem > half || (rem == half && (mant & 1) != 0) {
            mant += 1;
        }
        exp += shift;
    }

    if e_unbiased < -1022 {
        if mant >= (1u64 << 52) {
            // Rounded up to smallest normal.
            let res = f64::from_bits(1u64 << 52);
            return if res_sign { -res } else { res };
        }
        let res = f64::from_bits(mant);
        return if res_sign { -res } else { res };
    }
    if mant >= (1u64 << 53) {
        mant >>= 1;
        exp += 1;
    }
    let res = compose_f64(mant, exp);
    if res_sign { -res } else { res }
}

/// Exact fused multiply-add for `f32`.
pub fn fmaf(x: f32, y: f32, z: f32) -> f32 {
    if x.is_nan() || y.is_nan() || z.is_nan() {
        return x * y + z;
    }
    let xd = x as f64;
    let yd = y as f64;
    let zd = z as f64;
    if !x.is_finite() || !y.is_finite() {
        return (xd * yd + zd) as f32;
    }
    if !z.is_finite() {
        return z;
    }
    // Use exact f64 FMA so even double-rounding edge cases are exact for f32.
    let exact = fma(xd, yd, zd);
    exact as f32
}

// ---------------------------------------------------------------------------
// Exponential and logarithmic functions
// ---------------------------------------------------------------------------

/// `exp(r) - 1` for `|r| <= ln(2)/2 ≈ 0.3466` via degree-16 Taylor series.
#[inline]
fn expm1_kernel(r: f64) -> f64 {
    let mut t = 1.0;
    t = 1.0 + r * t * (1.0 / 16.0);
    t = 1.0 + r * t * (1.0 / 15.0);
    t = 1.0 + r * t * (1.0 / 14.0);
    t = 1.0 + r * t * (1.0 / 13.0);
    t = 1.0 + r * t * (1.0 / 12.0);
    t = 1.0 + r * t * (1.0 / 11.0);
    t = 1.0 + r * t * (1.0 / 10.0);
    t = 1.0 + r * t * (1.0 / 9.0);
    t = 1.0 + r * t * (1.0 / 8.0);
    t = 1.0 + r * t * (1.0 / 7.0);
    t = 1.0 + r * t * (1.0 / 6.0);
    t = 1.0 + r * t * (1.0 / 5.0);
    t = 1.0 + r * t * (1.0 / 4.0);
    t = 1.0 + r * t * (1.0 / 3.0);
    r + (r * r) * (0.5 * t)
}

/// `exp`.
pub fn exp(x: f64) -> f64 {
    if x.is_nan() || x == f64::INFINITY {
        return x;
    }
    if x == f64::NEG_INFINITY {
        return 0.0;
    }
    if x > 709.782712893384 {
        return f64::INFINITY;
    }
    if x < -745.1332191019412 {
        return 0.0;
    }
    if fabs(x) <= 0.5 * LN2 {
        return 1.0 + expm1_kernel(x);
    }
    let kf = rint_even_f64(x * INV_LN2);
    let k = kf as i32;
    let r = (x - kf * LN2_HI) - kf * LN2_LO;
    ldexp(1.0 + expm1_kernel(r), k)
}

/// `expf`.
pub fn expf(x: f32) -> f32 {
    exp(x as f64) as f32
}

/// `expm1`.
pub fn expm1(x: f64) -> f64 {
    if x.is_nan() || x == 0.0 || x == f64::INFINITY {
        return x;
    }
    if x == f64::NEG_INFINITY {
        return -1.0;
    }
    if x > 709.782712893384 {
        return f64::INFINITY;
    }
    if x < -37.5 {
        return -1.0;
    }
    if fabs(x) <= 0.5 * LN2 {
        return expm1_kernel(x);
    }
    let kf = rint_even_f64(x * INV_LN2);
    let k = kf as i32;
    let r = (x - kf * LN2_HI) - kf * LN2_LO;
    let p = expm1_kernel(r);
    if k > 53 {
        return ldexp(1.0 + p, k);
    }
    if k < -53 {
        return ldexp(1.0 + p, k) - 1.0;
    }
    let twok = ldexp(1.0, k);
    (twok - 1.0) + p * twok
}

/// `expm1f`.
pub fn expm1f(x: f32) -> f32 {
    expm1(x as f64) as f32
}

/// `exp2`.
pub fn exp2(x: f64) -> f64 {
    if x.is_nan() || x == f64::INFINITY {
        return x;
    }
    if x == f64::NEG_INFINITY {
        return 0.0;
    }
    if x > 1024.0 {
        return f64::INFINITY;
    }
    if x < -1075.0 {
        return 0.0;
    }
    if is_int_f64(x) {
        return ldexp(1.0, x as i32);
    }
    let kf = rint_even_f64(x);
    let k = kf as i32;
    let r = x - kf;
    let t = r * LN2_HI + r * LN2_LO;
    ldexp(1.0 + expm1_kernel(t), k)
}

/// `exp2f`.
pub fn exp2f(x: f32) -> f32 {
    exp2(x as f64) as f32
}

/// `exp10`.
pub fn exp10(x: f64) -> f64 {
    if x.is_nan() || x == f64::INFINITY {
        return x;
    }
    if x == f64::NEG_INFINITY {
        return 0.0;
    }
    if x > 308.25471555991675 {
        return f64::INFINITY;
    }
    if x < -324.0 {
        return 0.0;
    }
    if is_int_f64(x) && (0.0..=22.0).contains(&x) {
        let mut res = 1.0;
        let n = x as u32;
        for _ in 0..n {
            res *= 10.0;
        }
        return res;
    }
    let kf = rint_even_f64(x * LOG2_10);
    let k = kf as i32;
    let r = ((x * LN10_HI) - kf * LN2_HI) + ((x * LN10_LO) - kf * LN2_LO);
    ldexp(1.0 + expm1_kernel(r), k)
}

/// `exp10f`.
pub fn exp10f(x: f32) -> f32 {
    exp10(x as f64) as f32
}

/// `ln(1 + f)` for `|f|` near zero via `s = f / (2 + f)` series.
#[inline]
fn log1p_kernel(f: f64) -> f64 {
    let s = f / (2.0 + f);
    let z = s * s;
    let mut t = 1.0 / 17.0;
    t = 1.0 / 15.0 + z * t;
    t = 1.0 / 13.0 + z * t;
    t = 1.0 / 11.0 + z * t;
    t = 1.0 / 9.0 + z * t;
    t = 1.0 / 7.0 + z * t;
    t = 1.0 / 5.0 + z * t;
    t = 1.0 / 3.0 + z * t;
    t = 1.0 + z * t;
    2.0 * s * t
}

/// `log` (natural logarithm).
pub fn log(x: f64) -> f64 {
    if x.is_nan() || x == f64::INFINITY {
        return x;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if x < 0.0 {
        return f64::NAN;
    }
    if x == 1.0 {
        return 0.0;
    }
    let (sig, exp) = decompose_f64(x);
    // Represent x as m * 2^k with m in [1, 2).
    let mut k = exp + 52;
    let mut m = f64::from_bits((1023u64 << 52) | (sig & FRAC_MASK_F64));
    if m > SQRT2 {
        m *= 0.5;
        k += 1;
    }
    let kf = k as f64;
    let lm = log1p_kernel(m - 1.0);
    kf * LN2_HI + (kf * LN2_LO + lm)
}

/// `logf`.
pub fn logf(x: f32) -> f32 {
    log(x as f64) as f32
}

/// `log1p`.
pub fn log1p(x: f64) -> f64 {
    if x.is_nan() || x == 0.0 || x == f64::INFINITY {
        return x;
    }
    if x == -1.0 {
        return f64::NEG_INFINITY;
    }
    if x < -1.0 {
        return f64::NAN;
    }
    if fabs(x) <= 0.2928932188134525 {
        return log1p_kernel(x);
    }
    let u = 1.0 + x;
    let corr = (x - (u - 1.0)) / u;
    log(u) + corr
}

/// `log1pf`.
pub fn log1pf(x: f32) -> f32 {
    log1p(x as f64) as f32
}

/// `log2`.
pub fn log2(x: f64) -> f64 {
    if x.is_nan() || x == f64::INFINITY {
        return x;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if x < 0.0 {
        return f64::NAN;
    }
    let (sig, exp) = decompose_f64(x);
    if sig == (1u64 << 52) {
        return (exp + 52) as f64;
    }
    let mut k = exp + 52;
    let mut m = f64::from_bits((1023u64 << 52) | (sig & FRAC_MASK_F64));
    if m > SQRT2 {
        m *= 0.5;
        k += 1;
    }
    k as f64 + log1p_kernel(m - 1.0) * INV_LN2
}

/// `log2f`.
pub fn log2f(x: f32) -> f32 {
    log2(x as f64) as f32
}

/// `log10`.
pub fn log10(x: f64) -> f64 {
    if x.is_nan() || x == f64::INFINITY {
        return x;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if x < 0.0 {
        return f64::NAN;
    }
    if x == 1.0 {
        return 0.0;
    }
    log(x) * INV_LN10
}

/// `log10f`.
pub fn log10f(x: f32) -> f32 {
    log10(x as f64) as f32
}

// ---------------------------------------------------------------------------
// Trigonometric functions
// ---------------------------------------------------------------------------

/// `sin(r)` for `|r| <= pi/4` via degree-19 Taylor series.
#[inline]
fn sin_kernel(r: f64) -> f64 {
    let z = r * r;
    let mut t = 1.0 - z / (18.0 * 19.0);
    t = 1.0 - z * t / (16.0 * 17.0);
    t = 1.0 - z * t / (14.0 * 15.0);
    t = 1.0 - z * t / (12.0 * 13.0);
    t = 1.0 - z * t / (10.0 * 11.0);
    t = 1.0 - z * t / (8.0 * 9.0);
    t = 1.0 - z * t / (6.0 * 7.0);
    t = 1.0 - z * t / (4.0 * 5.0);
    t = 1.0 - z * t / (2.0 * 3.0);
    r * t
}

/// `cos(r)` for `|r| <= pi/4` via degree-18 Taylor series.
#[inline]
fn cos_kernel(r: f64) -> f64 {
    let z = r * r;
    let mut t = 1.0 - z / (17.0 * 18.0);
    t = 1.0 - z * t / (15.0 * 16.0);
    t = 1.0 - z * t / (13.0 * 14.0);
    t = 1.0 - z * t / (11.0 * 12.0);
    t = 1.0 - z * t / (9.0 * 10.0);
    t = 1.0 - z * t / (7.0 * 8.0);
    t = 1.0 - z * t / (5.0 * 6.0);
    t = 1.0 - z * t / (3.0 * 4.0);
    1.0 - z * t * 0.5
}

/// Cody-Waite range reduction modulo `pi/2`. Returns `(r, quadrant & 3)`.
#[inline]
fn rem_pio2(x: f64) -> (f64, i32) {
    if fabs(x) <= PIO4 {
        return (x, 0);
    }
    let kf = rint_even_f64(x * INV_PIO2);
    let q = (kf as i64) & 3;
    let r = ((x - kf * PIO2_1) - kf * PIO2_2) - kf * PIO2_3;
    (r, q as i32)
}

/// `sincos_stret`: computes both `sin(x)` and `cos(x)` in a single pass.
pub fn sincos_stret(x: f64) -> DoublePair {
    if !x.is_finite() {
        return DoublePair { sin: f64::NAN, cos: f64::NAN };
    }
    if x == 0.0 {
        return DoublePair { sin: x, cos: 1.0 };
    }
    let (r, q) = rem_pio2(x);
    let s = sin_kernel(r);
    let c = cos_kernel(r);
    match q & 3 {
        0 => DoublePair { sin: s, cos: c },
        1 => DoublePair { sin: c, cos: -s },
        2 => DoublePair { sin: -s, cos: -c },
        _ => DoublePair { sin: -c, cos: s },
    }
}

/// `sincosf_stret`.
pub fn sincosf_stret(x: f32) -> FloatPair {
    let p = sincos_stret(x as f64);
    FloatPair { sin: p.sin as f32, cos: p.cos as f32 }
}

/// `sin`.
pub fn sin(x: f64) -> f64 {
    sincos_stret(x).sin
}

/// `sinf`.
pub fn sinf(x: f32) -> f32 {
    sincos_stret(x as f64).sin as f32
}

/// `cos`.
pub fn cos(x: f64) -> f64 {
    sincos_stret(x).cos
}

/// `cosf`.
pub fn cosf(x: f32) -> f32 {
    sincos_stret(x as f64).cos as f32
}

/// `tan`.
pub fn tan(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    if x == 0.0 {
        return x;
    }
    let p = sincos_stret(x);
    p.sin / p.cos
}

/// `tanf`.
pub fn tanf(x: f32) -> f32 {
    if !x.is_finite() {
        return f32::NAN;
    }
    if x == 0.0 {
        return x;
    }
    tan(x as f64) as f32
}

// ---------------------------------------------------------------------------
// Inverse trigonometric functions
// ---------------------------------------------------------------------------

/// `atan(t)` for `0 <= t <= tan(pi/12) ≈ 0.268` via degree-29 Taylor series.
#[inline]
fn atan_kernel(t: f64) -> f64 {
    let z = t * t;
    let mut p = 1.0 / 29.0;
    p = 1.0 / 27.0 - z * p;
    p = 1.0 / 25.0 - z * p;
    p = 1.0 / 23.0 - z * p;
    p = 1.0 / 21.0 - z * p;
    p = 1.0 / 19.0 - z * p;
    p = 1.0 / 17.0 - z * p;
    p = 1.0 / 15.0 - z * p;
    p = 1.0 / 13.0 - z * p;
    p = 1.0 / 11.0 - z * p;
    p = 1.0 / 9.0 - z * p;
    p = 1.0 / 7.0 - z * p;
    p = 1.0 / 5.0 - z * p;
    p = 1.0 / 3.0 - z * p;
    t - t * z * p
}

/// `atan`.
pub fn atan(x: f64) -> f64 {
    if x.is_nan() || x == 0.0 {
        return x;
    }
    if x.is_infinite() {
        return copysign_f64(PIO2, x);
    }
    let a = fabs(x);
    let (mut t, invert) = if a > 1.0 { (1.0 / a, true) } else { (a, false) };
    let shifted = if t > TAN_PIO12 {
        t = (t * SQRT3 - 1.0) / (SQRT3 + t);
        true
    } else {
        false
    };
    let mut res = atan_kernel(t);
    if shifted {
        res += PIO6;
    }
    if invert {
        res = PIO2 - res;
    }
    copysign_f64(res, x)
}

/// `atanf`.
pub fn atanf(x: f32) -> f32 {
    if x.is_nan() || x == 0.0 {
        return x;
    }
    atan(x as f64) as f32
}

/// `atan2`.
pub fn atan2(y: f64, x: f64) -> f64 {
    if x.is_nan() || y.is_nan() {
        return x + y;
    }
    if y == 0.0 {
        return if is_negative_f64(x) { copysign_f64(PI, y) } else { y };
    }
    if x == 0.0 {
        return copysign_f64(PIO2, y);
    }
    if x.is_infinite() {
        if y.is_infinite() {
            let v = if x < 0.0 { 3.0 * PIO4 } else { PIO4 };
            return copysign_f64(v, y);
        }
        return if x < 0.0 { copysign_f64(PI, y) } else { copysign_f64(0.0, y) };
    }
    if y.is_infinite() {
        return copysign_f64(PIO2, y);
    }
    let r = atan(fabs(y / x));
    if x > 0.0 { copysign_f64(r, y) } else { copysign_f64(PI - r, y) }
}

/// `atan2f`.
pub fn atan2f(y: f32, x: f32) -> f32 {
    if x.is_nan() || y.is_nan() {
        return x + y;
    }
    atan2(y as f64, x as f64) as f32
}

/// `asin`.
pub fn asin(x: f64) -> f64 {
    if x.is_nan() || x == 0.0 {
        return x;
    }
    let a = fabs(x);
    if a > 1.0 {
        return f64::NAN;
    }
    if a == 1.0 {
        return copysign_f64(PIO2, x);
    }
    let res = atan(a / sqrt((1.0 - a) * (1.0 + a)));
    copysign_f64(res, x)
}

/// `asinf`.
pub fn asinf(x: f32) -> f32 {
    if x.is_nan() || x == 0.0 {
        return x;
    }
    asin(x as f64) as f32
}

/// `acos`.
pub fn acos(x: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    if !(-1.0..=1.0).contains(&x) {
        return f64::NAN;
    }
    if x == 1.0 {
        return 0.0;
    }
    if x == -1.0 {
        return PI;
    }
    2.0 * atan(sqrt((1.0 - x) / (1.0 + x)))
}

/// `acosf`.
pub fn acosf(x: f32) -> f32 {
    if x.is_nan() {
        return x;
    }
    acos(x as f64) as f32
}

// ---------------------------------------------------------------------------
// Hyperbolic and inverse hyperbolic functions
// ---------------------------------------------------------------------------

/// `sinh`.
pub fn sinh(x: f64) -> f64 {
    if x.is_nan() || x == 0.0 || x.is_infinite() {
        return x;
    }
    let a = fabs(x);
    if a < 1.0 {
        let t = expm1(a);
        return copysign_f64(0.5 * (t + t / (1.0 + t)), x);
    }
    if a <= 709.782712893384 {
        return copysign_f64(0.5 * (exp(a) - exp(-a)), x);
    }
    if a <= 710.4758600739439 {
        let h = exp(0.5 * a);
        return copysign_f64(0.5 * h * h, x);
    }
    copysign_f64(f64::INFINITY, x)
}

/// `sinhf`.
pub fn sinhf(x: f32) -> f32 {
    sinh(x as f64) as f32
}

/// `cosh`.
pub fn cosh(x: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    let a = fabs(x);
    if a == f64::INFINITY {
        return f64::INFINITY;
    }
    if a <= 709.782712893384 {
        let e = exp(a);
        return 0.5 * (e + 1.0 / e);
    }
    if a <= 710.4758600739439 {
        let h = exp(0.5 * a);
        return 0.5 * h * h;
    }
    f64::INFINITY
}

/// `coshf`.
pub fn coshf(x: f32) -> f32 {
    cosh(x as f64) as f32
}

/// `tanh`.
pub fn tanh(x: f64) -> f64 {
    if x.is_nan() || x == 0.0 {
        return x;
    }
    let a = fabs(x);
    if a >= 22.0 {
        return copysign_f64(1.0, x);
    }
    if a < 1.0 {
        let t = expm1(-2.0 * a);
        return copysign_f64(-t / (2.0 + t), x);
    }
    let e = exp(-2.0 * a);
    copysign_f64((1.0 - e) / (1.0 + e), x)
}

/// `tanhf`.
pub fn tanhf(x: f32) -> f32 {
    tanh(x as f64) as f32
}

/// `asinh`.
pub fn asinh(x: f64) -> f64 {
    if x.is_nan() || x == 0.0 || x.is_infinite() {
        return x;
    }
    let a = fabs(x);
    let res = if a < 1e-8 {
        a
    } else if a < 1.0 {
        log1p(a + a * a / (1.0 + sqrt(1.0 + a * a)))
    } else if a <= 1e150 {
        log(a + sqrt(a * a + 1.0))
    } else {
        log(a) + LN2
    };
    copysign_f64(res, x)
}

/// `asinhf`.
pub fn asinhf(x: f32) -> f32 {
    asinh(x as f64) as f32
}

/// `acosh`.
pub fn acosh(x: f64) -> f64 {
    if x.is_nan() || x == f64::INFINITY {
        return x;
    }
    if x < 1.0 {
        return f64::NAN;
    }
    if x == 1.0 {
        return 0.0;
    }
    if x < 2.0 {
        let t = x - 1.0;
        log1p(t + sqrt(t * (x + 1.0)))
    } else if x <= 1e150 {
        log(x + sqrt(x * x - 1.0))
    } else {
        log(x) + LN2
    }
}

/// `acoshf`.
pub fn acoshf(x: f32) -> f32 {
    acosh(x as f64) as f32
}

/// `atanh`.
pub fn atanh(x: f64) -> f64 {
    if x.is_nan() || x == 0.0 {
        return x;
    }
    let a = fabs(x);
    if a > 1.0 {
        return f64::NAN;
    }
    if a == 1.0 {
        return copysign_f64(f64::INFINITY, x);
    }
    copysign_f64(0.5 * log1p(2.0 * a / (1.0 - a)), x)
}

/// `atanhf`.
pub fn atanhf(x: f32) -> f32 {
    atanh(x as f64) as f32
}

// ---------------------------------------------------------------------------
// Roots, hypotenuse, and power functions
// ---------------------------------------------------------------------------

/// `cbrt` using exponent reduction + Halley's cubic-convergence iteration.
pub fn cbrt(x: f64) -> f64 {
    if x.is_nan() || x == 0.0 || x.is_infinite() {
        return x;
    }
    let a = fabs(x);
    let (sig, exp) = decompose_f64(a);
    let mut e = exp + 52;
    let mut m = f64::from_bits((1023u64 << 52) | (sig & FRAC_MASK_F64));
    // Make e divisible by 3 while keeping m in [1, 8).
    let rem = e.rem_euclid(3);
    if rem == 1 {
        m *= 2.0;
        e -= 1;
    } else if rem == 2 {
        m *= 4.0;
        e -= 2;
    }
    // Initial approximation using IEEE-754 exponent/mantissa division by 3.
    let mut y = f64::from_bits(m.to_bits() / 3 + 0x2a9f_7893_0000_0000);
    // Four Halley iterations give full 53-bit precision from any initial guess.
    for _ in 0..4 {
        let y3 = y * y * y;
        y = y * (y3 + 2.0 * m) / (2.0 * y3 + m);
    }
    copysign_f64(ldexp(y, e / 3), x)
}

/// `cbrtf`.
pub fn cbrtf(x: f32) -> f32 {
    cbrt(x as f64) as f32
}

/// `hypot` with overflow/underflow-safe scaling.
pub fn hypot(x: f64, y: f64) -> f64 {
    if x.is_infinite() || y.is_infinite() {
        return f64::INFINITY;
    }
    if x.is_nan() || y.is_nan() {
        return x + y;
    }
    let mut a = fabs(x);
    let mut b = fabs(y);
    if a < b {
        core::mem::swap(&mut a, &mut b);
    }
    if a == 0.0 {
        return 0.0;
    }
    let r = b / a;
    a * sqrt(1.0 + r * r)
}

/// `hypotf`.
pub fn hypotf(x: f32, y: f32) -> f32 {
    if x.is_infinite() || y.is_infinite() {
        return f32::INFINITY;
    }
    if x.is_nan() || y.is_nan() {
        return x + y;
    }
    let a = fabs(x as f64);
    let b = fabs(y as f64);
    sqrt(a * a + b * b) as f32
}

/// Integer exponentiation by squaring for exact small integer exponents.
fn pow_int_f64(mut base: f64, mut exp: u32) -> f64 {
    let mut res = 1.0;
    while exp > 0 {
        if (exp & 1) != 0 {
            res *= base;
        }
        exp >>= 1;
        if exp > 0 {
            base *= base;
        }
    }
    res
}

/// `pow` (IEEE-754 / C11 special cases + integer fast path).
pub fn pow(x: f64, y: f64) -> f64 {
    if y == 0.0 || x == 1.0 {
        return 1.0;
    }
    if x.is_nan() || y.is_nan() {
        return x + y;
    }
    let y_is_int = is_int_f64(y);
    let y_is_odd = y_is_int && is_odd_int_f64(y);

    if y.is_infinite() {
        let ax = fabs(x);
        if ax == 1.0 {
            return 1.0;
        }
        return if (ax < 1.0) == (y > 0.0) { 0.0 } else { f64::INFINITY };
    }
    if x == 0.0 {
        let mag = if y < 0.0 { f64::INFINITY } else { 0.0 };
        return if y_is_odd { copysign_f64(mag, x) } else { mag };
    }
    if x.is_infinite() {
        let mag = if y < 0.0 { 0.0 } else { f64::INFINITY };
        return if x < 0.0 && y_is_odd { -mag } else { mag };
    }

    let neg_x = x < 0.0;
    if neg_x && !y_is_int {
        return f64::NAN;
    }
    let ax = fabs(x);
    let mag = if y_is_int && fabs(y) <= 1024.0 {
        let p = pow_int_f64(ax, fabs(y) as u32);
        if y < 0.0 { 1.0 / p } else { p }
    } else {
        exp(y * log(ax))
    };
    if neg_x && y_is_odd { -mag } else { mag }
}

/// `powf`.
pub fn powf(x: f32, y: f32) -> f32 {
    pow(x as f64, y as f64) as f32
}

/// `powl` for x86-64 80-bit extended precision (`F80`).
pub fn powl(x: F80, y: F80) -> F80 {
    f64_to_f80(pow(f80_to_f64(x), f80_to_f64(y)))
}

// ---------------------------------------------------------------------------
// Error functions
// ---------------------------------------------------------------------------

/// Taylor series for `erf(x)` accurate to `< 1e-15` for `|x| <= 2.5`.
fn erf_series(x: f64) -> f64 {
    let x2 = x * x;
    let mut term = x;
    let mut sum = x;
    for n in 1..64 {
        term *= -x2 / (n as f64);
        let add = term / (2 * n + 1) as f64;
        sum += add;
        if fabs(add) <= fabs(sum) * 1e-16 {
            break;
        }
    }
    TWO_OVER_SQRT_PI * sum
}

/// Continued fraction for `erfc(x)` for `x > 2.0`.
fn erfc_cf(x: f64) -> f64 {
    // erfc(x) = exp(-x^2)/sqrt(pi) * 1/(x + (1/2)/(x + 1/(x + (3/2)/(x + ...))))
    let mut cf = 0.0;
    for k in (1..=60).rev() {
        let a = 0.5 * (k as f64);
        cf = a / (x + cf);
    }
    (exp(-x * x) * INV_SQRT_PI) / (x + cf)
}

/// `erf`.
pub fn erf(x: f64) -> f64 {
    if x.is_nan() || x == 0.0 {
        return x;
    }
    if x.is_infinite() {
        return copysign_f64(1.0, x);
    }
    let a = fabs(x);
    let res = if a <= 2.5 {
        erf_series(a)
    } else if a <= 6.0 {
        1.0 - erfc_cf(a)
    } else {
        1.0
    };
    copysign_f64(res, x)
}

/// `erff`.
pub fn erff(x: f32) -> f32 {
    erf(x as f64) as f32
}

/// `erfcf`.
pub fn erfcf(x: f32) -> f32 {
    if x.is_nan() {
        return x;
    }
    let xd = x as f64;
    if xd < -6.0 {
        return 2.0;
    }
    if xd > 10.5 {
        return 0.0;
    }
    let res = if xd < 0.0 {
        1.0 - erf(xd)
    } else if xd <= 2.5 {
        1.0 - erf_series(xd)
    } else {
        erfc_cf(xd)
    };
    res as f32
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: f64, b: f64, tol: f64) -> bool {
        if a.is_nan() && b.is_nan() {
            return true;
        }
        let diff = fabs(a - b);
        diff <= tol || diff <= tol * fabs(b)
    }

    fn approx_eq_f32(a: f32, b: f32, tol: f32) -> bool {
        approx_eq(a as f64, b as f64, tol as f64)
    }

    #[test]
    fn constants_and_classify() {
        assert_eq!(math_errhandling, 2);
        assert_eq!(fpclassifyf(f32::NAN), FP_NAN);
        assert_eq!(fpclassifyf(f32::INFINITY), FP_INFINITE);
        assert_eq!(fpclassifyf(f32::NEG_INFINITY), FP_INFINITE);
        assert_eq!(fpclassifyf(0.0), FP_ZERO);
        assert_eq!(fpclassifyf(-0.0), FP_ZERO);
        assert_eq!(fpclassifyf(1.0), FP_NORMAL);
        assert_eq!(fpclassifyf(f32::from_bits(1)), FP_SUBNORMAL);
        assert_eq!(feclearexcept(0x3f), 0);
        assert_eq!(feraiseexcept(0), 0);
        // SAFETY: literal NUL-terminated byte string.
        assert!(unsafe { nan(c"".as_ptr().cast()) }.is_nan());
        // SAFETY: literal NUL-terminated byte string.
        assert!(unsafe { nanf(c"".as_ptr().cast()) }.is_nan());
    }

    #[test]
    fn basic_and_rounding() {
        assert_eq!(fabs(-3.5), 3.5);
        assert_eq!(fabs(-0.0).to_bits(), 0);
        assert!(fabs(f64::NAN).is_nan());

        assert_eq!(ceilf(1.2), 2.0);
        assert_eq!(ceilf(-1.2), -1.0);
        assert_eq!(floorf(1.8), 1.0);
        assert_eq!(floorf(-1.2), -2.0);
        assert_eq!(truncf(1.8), 1.0);
        assert_eq!(truncf(-1.8), -1.0);
        assert_eq!(roundf(2.5), 3.0);
        assert_eq!(roundf(-2.5), -3.0);
        assert_eq!(nearbyintf(2.5), 2.0);
        assert_eq!(nearbyintf(3.5), 4.0);
        assert_eq!(lround(2.5), 3);
        assert_eq!(llround(-2.5), -3);
        assert_eq!(lroundf(3.6), 4);
        assert_eq!(llroundf(-3.6), -4);
        assert_eq!(llround(1e30), i64::MAX);
        assert_eq!(llround(-1e30), i64::MIN);
    }

    #[test]
    fn sqrt_accuracy_and_specials() {
        assert!(sqrt(f64::NAN).is_nan());
        assert!(sqrt(-1.0).is_nan());
        assert_eq!(sqrt(0.0).to_bits(), 0.0f64.to_bits());
        assert_eq!(sqrt(-0.0).to_bits(), (-0.0f64).to_bits());
        assert_eq!(sqrt(f64::INFINITY), f64::INFINITY);
        assert_eq!(sqrt(4.0), 2.0);
        assert!(approx_eq(sqrt(2.0), SQRT2, 1e-15));
        assert!(approx_eq(sqrt(3.0), SQRT3, 1e-15));
        // Subnormal
        let sub = f64::from_bits(1);
        assert!(approx_eq(sqrt(sub) * sqrt(sub), sub, 1e-15));
    }

    #[test]
    fn frexp_ldexp_modf_ilogb_nextafter() {
        let mut e = 0i32;
        // SAFETY: `&mut e` is a valid stack pointer.
        let m = unsafe { frexp(12.0, &mut e) };
        assert_eq!((m, e), (0.75, 4));
        assert_eq!(ldexp(m, e), 12.0);
        // SAFETY: `&mut e` is a valid stack pointer.
        let mf = unsafe { frexpf(0.25, &mut e) };
        assert_eq!((mf, e), (0.5, -1));
        assert_eq!(ldexpf(mf, e), 0.25);

        let mut ip = 0.0f64;
        // SAFETY: `&mut ip` is a valid stack pointer.
        let fp = unsafe { modf(-3.25, &mut ip) };
        assert_eq!(ip, -3.0);
        assert_eq!(fp, -0.25);

        let mut ipf = 0.0f32;
        // SAFETY: `&mut ipf` is a valid stack pointer.
        let fpf = unsafe { modff(2.75, &mut ipf) };
        assert_eq!(ipf, 2.0);
        assert_eq!(fpf, 0.75);

        assert_eq!(ilogbf(1.0), 0);
        assert_eq!(ilogbf(8.0), 3);
        assert_eq!(ilogbf(0.25), -2);
        assert_eq!(ilogbf(0.0), FP_ILOGB0);
        assert_eq!(ilogbf(f32::INFINITY), i32::MAX);
        assert_eq!(ilogbf(f32::NAN), FP_ILOGBNAN);

        assert!(nextafter(1.0, 2.0) > 1.0);
        assert!(nextafter(1.0, 0.0) < 1.0);
        assert_eq!(nextafter(0.0, 1.0).to_bits(), 1);
        assert_eq!(nextafterf(0.0, -1.0).to_bits(), 0x8000_0001);
        assert_eq!(nextafter(-0.0, 0.0).to_bits(), 0);
    }

    #[test]
    fn fmod_remainder_fma() {
        assert!(approx_eq(fmod(5.3, 2.0), 1.3, 1e-14));
        assert!(approx_eq(fmod(-5.3, 2.0), -1.3, 1e-14));
        assert!(fmod(1.0, 0.0).is_nan());
        assert!(fmod(f64::INFINITY, 2.0).is_nan());
        assert_eq!(fmod(1.5, f64::INFINITY), 1.5);

        assert!(approx_eq(remainder(5.3, 2.0), -0.7, 1e-14));
        assert_eq!(remainder(5.0, 2.0), 1.0);
        assert_eq!(remainder(3.0, 2.0), -1.0);
        assert_eq!(remainder(7.0, 2.0), -1.0);

        assert_eq!(fma(2.0, 3.0, 4.0), 10.0);
        // Exact binary cancellation test: (1 + 2^-30)^2 - (1 + 2^-29) == 2^-60.
        let a = 1.0 + ldexp(1.0, -30);
        assert_eq!(fma(a, a, -(1.0 + ldexp(1.0, -29))), ldexp(1.0, -60));
        assert!(fma(f64::INFINITY, 0.0, 1.0).is_nan());
        assert_eq!(fmaf(2.0, 3.0, -1.0), 5.0);
    }

    #[test]
    fn exp_and_log_families() {
        for &x in &[-10.0, -2.5, -0.5, -1e-6, 0.0, 1e-6, 0.5, 2.5, 10.0] {
            assert!(approx_eq(log(exp(x)), x, 1e-12), "log(exp({x}))");
            assert!(approx_eq(log2(exp2(x)), x, 1e-12), "log2(exp2({x}))");
            assert!(approx_eq(log10(exp10(x)), x, 1e-12), "log10(exp10({x}))");
            assert!(approx_eq(log1p(expm1(x)), x, 1e-12), "log1p(expm1({x}))");
        }
        assert!(approx_eq(exp(1.0), core::f64::consts::E, 1e-14));
        assert_eq!(exp2(10.0), 1024.0);
        assert_eq!(exp10(6.0), 1_000_000.0);
        assert_eq!(log(0.0), f64::NEG_INFINITY);
        assert!(log(-1.0).is_nan());
        assert_eq!(log1p(-1.0), f64::NEG_INFINITY);
        assert!(approx_eq(log1p(1e-12), 1e-12, 1e-22));
        assert!(approx_eq(expm1(1e-12), 1e-12, 1e-22));

        assert!(approx_eq_f32(expf(1.0), core::f32::consts::E, 1e-6));
        assert!(approx_eq_f32(exp2f(3.0), 8.0, 1e-6));
        assert!(approx_eq_f32(exp10f(2.0), 100.0, 1e-5));
        assert!(approx_eq_f32(expm1f(0.1), 0.10517092, 1e-6));
        assert!(approx_eq_f32(logf(core::f32::consts::E), 1.0, 1e-6));
        assert!(approx_eq_f32(log2f(8.0), 3.0, 1e-6));
        assert!(approx_eq_f32(log10f(1000.0), 3.0, 1e-6));
        assert!(approx_eq_f32(log1pf(0.1), 0.09531018, 1e-6));
    }

    #[test]
    fn trig_and_inverse_trig() {
        for &x in &[-10.0, -3.0, -1.0, -0.3, 0.0, 0.3, 1.0, 3.0, 10.0] {
            let p = sincos_stret(x);
            assert!(approx_eq(p.sin, sin(x), 1e-15));
            assert!(approx_eq(p.cos, cos(x), 1e-15));
            assert!(approx_eq(p.sin * p.sin + p.cos * p.cos, 1.0, 1e-14));
            assert!(approx_eq(tan(x), p.sin / p.cos, 1e-14));
        }
        assert!(approx_eq(sin(PIO2), 1.0, 1e-14));
        assert!(approx_eq(cos(PI), -1.0, 1e-14));
        assert!(approx_eq(tan(PIO4), 1.0, 1e-14));

        for &x in &[-1.0, -0.7, -0.2, 0.0, 0.2, 0.7, 1.0] {
            assert!(approx_eq(sin(asin(x)), x, 1e-13));
            assert!(approx_eq(cos(acos(x)), x, 1e-13));
        }
        for &x in &[-100.0, -2.0, -0.5, 0.0, 0.5, 2.0, 100.0] {
            assert!(approx_eq(tan(atan(x)), x, 1e-12));
        }
        assert!(approx_eq(atan2(1.0, 1.0), PIO4, 1e-14));
        assert!(approx_eq(atan2(-1.0, -1.0), -3.0 * PIO4, 1e-14));
        assert!(approx_eq(atan2(0.0, -1.0), PI, 1e-14));
        assert!(asin(1.1).is_nan());
        assert!(acos(-1.1).is_nan());

        let pf = sincosf_stret(0.5);
        assert!(approx_eq_f32(pf.sin, sinf(0.5), 1e-6));
        assert!(approx_eq_f32(pf.cos, cosf(0.5), 1e-6));
        assert!(approx_eq_f32(tanf(0.5), pf.sin / pf.cos, 1e-6));
        assert!(approx_eq_f32(asinf(0.5), PIO6 as f32, 1e-6));
        assert!(approx_eq_f32(acosf(0.5), (PI / 3.0) as f32, 1e-6));
        assert!(approx_eq_f32(atanf(1.0), PIO4 as f32, 1e-6));
        assert!(approx_eq_f32(atan2f(1.0, 0.0), PIO2 as f32, 1e-6));
    }

    #[test]
    fn hyperbolic_functions() {
        for &x in &[-5.0, -1.0, -0.1, 0.0, 0.1, 1.0, 5.0] {
            let s = sinh(x);
            let c = cosh(x);
            // At x = 5, cosh(5)^2 ≈ 5500, so f64 cancellation is O(c^2 * eps).
            assert!(approx_eq(c * c - s * s, 1.0, 1e-10));
            assert!(approx_eq(tanh(x), s / c, 1e-13));
            assert!(approx_eq(asinh(s), x, 1e-12));
            assert!(approx_eq(acosh(c), fabs(x), 1e-12));
            assert!(approx_eq(atanh(tanh(x)), x, 1e-12));
        }
        assert!(acosh(0.5).is_nan());
        assert!(atanh(1.1).is_nan());
        assert_eq!(atanh(1.0), f64::INFINITY);

        assert!(approx_eq_f32(sinhf(1.0), 1.1752012, 1e-6));
        assert!(approx_eq_f32(coshf(1.0), 1.5430806, 1e-6));
        assert!(approx_eq_f32(tanhf(1.0), 0.7615942, 1e-6));
        assert!(approx_eq_f32(asinhf(1.0), 0.8813736, 1e-6));
        assert!(approx_eq_f32(acoshf(2.0), 1.3169579, 1e-6));
        assert!(approx_eq_f32(atanhf(0.5), 0.54930615, 1e-6));
    }

    #[test]
    fn cbrt_hypot_pow_erf() {
        assert!(approx_eq(cbrt(27.0), 3.0, 1e-14));
        assert!(approx_eq(cbrt(-8.0), -2.0, 1e-14));
        assert!(approx_eq_f32(cbrtf(125.0), 5.0, 1e-6));

        assert_eq!(hypot(3.0, 4.0), 5.0);
        assert_eq!(hypotf(3.0, 4.0), 5.0);
        assert_eq!(hypot(f64::INFINITY, f64::NAN), f64::INFINITY);
        assert!(approx_eq(hypot(3e200, 4e200), 5e200, 1e-14));

        assert_eq!(pow(2.0, 10.0), 1024.0);
        assert_eq!(pow(-2.0, 3.0), -8.0);
        assert_eq!(pow(-2.0, 2.0), 4.0);
        assert!(pow(-2.0, 0.5).is_nan());
        assert_eq!(pow(f64::NAN, 0.0), 1.0);
        assert_eq!(pow(1.0, f64::NAN), 1.0);
        assert!(approx_eq(pow(2.0, 0.5), SQRT2, 1e-14));
        assert!(approx_eq_f32(powf(9.0, 0.5), 3.0, 1e-6));

        let p = powl(f64_to_f80(2.0), f64_to_f80(10.0));
        assert_eq!(f80_to_f64(p), 1024.0);
        assert_eq!(f80_to_f64(f64_to_f80(-0.0)).to_bits(), (-0.0f64).to_bits());
        assert!(f80_to_f64(f64_to_f80(f64::NAN)).is_nan());
        assert_eq!(f80_to_f64(f64_to_f80(f64::INFINITY)), f64::INFINITY);

        assert_eq!(erf(0.0), 0.0);
        assert!(approx_eq(erf(1.0), 0.8427007929497149, 1e-13));
        assert!(approx_eq(erf(-1.0), -0.8427007929497149, 1e-13));
        assert!(approx_eq(erf(3.0), 0.9999779095030014, 1e-13));
        assert!(approx_eq_f32(erff(1.0), 0.8427008, 1e-6));
        assert!(approx_eq_f32(erfcf(1.0), 0.1572992, 1e-6));
        assert!(approx_eq_f32(erfcf(3.0), 2.2090497e-5, 1e-5));
    }
}
