//! Clean-room, `#![no_std]` (with `alloc`) state and geometry models for
//! Poly's macOS `AppKit.framework`, `QuartzCore.framework`, and `Carbon.framework`
//! first slice.
//!
//! Inputs: the committed spec sheets and visible tests in
//! `specs/macos/AppKit.framework/`, public Apple developer documentation, and
//! public SDK header constants/export names (`docs/macos/chrome-mac-imports.md`).
//!
//! Everything here is host-testable on Windows and Linux without hardware or a
//! Darwin runtime. The Mach-O dylib shims in `personalities/xnu/appkit` and
//! `personalities/xnu/quartzcore` wrap these types thinly.

#![no_std]

extern crate alloc;

pub mod accessibility;
pub mod appearance;
pub mod application;
pub mod carbon;
pub mod color;
pub mod event;
pub mod font;
pub mod geometry;
pub mod kill_ring;
pub mod quartzcore;
pub mod render;
pub mod screen;
pub mod text_attrs;
pub mod view;
pub mod window;
pub mod window_server;

/// Small `no_std` floating-point helpers (avoids pulling in `std` or `libm`).
pub(crate) mod math {
    #[inline]
    pub fn abs(x: f64) -> f64 {
        f64::from_bits(x.to_bits() & 0x7fff_ffff_ffff_ffff)
    }

    #[inline]
    pub fn floor(x: f64) -> f64 {
        if x.is_nan() || x.is_infinite() || abs(x) >= 4_503_599_627_370_496.0 {
            return x;
        }
        let i = x as i64;
        let f = i as f64;
        if f > x { f - 1.0 } else { f }
    }

    #[inline]
    pub fn ceil(x: f64) -> f64 {
        if x.is_nan() || x.is_infinite() || abs(x) >= 4_503_599_627_370_496.0 {
            return x;
        }
        let i = x as i64;
        let f = i as f64;
        if f < x { f + 1.0 } else { f }
    }

    #[inline]
    pub fn round(x: f64) -> f64 {
        if x.is_nan() || x.is_infinite() || abs(x) >= 4_503_599_627_370_496.0 {
            return x;
        }
        if x >= 0.0 { floor(x + 0.5) } else { ceil(x - 0.5) }
    }

    #[inline]
    pub fn min(a: f64, b: f64) -> f64 {
        if a < b { a } else { b }
    }

    #[inline]
    pub fn max(a: f64, b: f64) -> f64 {
        if a > b { a } else { b }
    }

    #[inline]
    pub fn clamp(x: f64, lo: f64, hi: f64) -> f64 {
        max(lo, min(x, hi))
    }

    /// Natural log via range reduction and atanh series, accurate for color
    /// gamma conversions on `x > 0`.
    pub fn ln(x: f64) -> f64 {
        if x <= 0.0 || x.is_nan() {
            return f64::NAN;
        }
        if x.is_infinite() {
            return f64::INFINITY;
        }
        let mut m = x;
        let mut exp: i32 = 0;
        while m >= 2.0 {
            m *= 0.5;
            exp += 1;
        }
        while m < 1.0 {
            m *= 2.0;
            exp -= 1;
        }
        let t = (m - 1.0) / (m + 1.0);
        let t2 = t * t;
        let mut term = t;
        let mut sum = t;
        for k in 1..20 {
            term *= t2;
            sum += term / (2 * k + 1) as f64;
        }
        2.0 * sum + (exp as f64) * core::f64::consts::LN_2
    }

    /// Exponential via range reduction and Taylor series.
    pub fn exp(x: f64) -> f64 {
        if x.is_nan() {
            return f64::NAN;
        }
        if x > 709.0 {
            return f64::INFINITY;
        }
        if x < -745.0 {
            return 0.0;
        }
        let k = round(x / core::f64::consts::LN_2) as i32;
        let r = x - (k as f64) * core::f64::consts::LN_2;
        let mut term = 1.0;
        let mut sum = 1.0;
        for n in 1..24 {
            term *= r / (n as f64);
            sum += term;
        }
        let mut res = sum;
        if k > 0 {
            for _ in 0..k {
                res *= 2.0;
            }
        } else {
            for _ in 0..(-k) {
                res *= 0.5;
            }
        }
        res
    }

    /// `base^power` for non-negative `base`.
    #[inline]
    pub fn powf(base: f64, power: f64) -> f64 {
        if base == 0.0 {
            return if power > 0.0 { 0.0 } else { f64::NAN };
        }
        if base == 1.0 || power == 0.0 {
            return 1.0;
        }
        exp(power * ln(base))
    }
}
