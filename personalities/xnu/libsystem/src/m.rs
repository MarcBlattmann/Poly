//! libsystem_m: thin Mach-O C ABI wrappers over `poly_libsystem::math`
//! (all 85 math symbols imported by Chrome for macOS).

use poly_libsystem::math::{self, DoublePair, F80, FloatPair};

#[unsafe(no_mangle)]
extern "C" fn __math_errhandling() -> i32 {
    math::math_errhandling
}

#[unsafe(no_mangle)]
extern "C" fn __fpclassifyf(x: f32) -> i32 {
    math::fpclassifyf(x)
}

#[unsafe(no_mangle)]
extern "C" fn __exp10(x: f64) -> f64 {
    math::exp10(x)
}

#[unsafe(no_mangle)]
extern "C" fn __exp10f(x: f32) -> f32 {
    math::exp10f(x)
}

#[unsafe(no_mangle)]
extern "C" fn __sincos_stret(x: f64) -> DoublePair {
    math::sincos_stret(x)
}

#[unsafe(no_mangle)]
extern "C" fn __sincosf_stret(x: f32) -> FloatPair {
    math::sincosf_stret(x)
}

#[unsafe(no_mangle)]
extern "C" fn feclearexcept(excepts: i32) -> i32 {
    math::feclearexcept(excepts)
}

#[unsafe(no_mangle)]
extern "C" fn feraiseexcept(excepts: i32) -> i32 {
    math::feraiseexcept(excepts)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn nan(tagp: *const u8) -> f64 {
    // SAFETY: caller passes a NUL-terminated string or null.
    unsafe { math::nan(tagp) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn nanf(tagp: *const u8) -> f32 {
    // SAFETY: caller passes a NUL-terminated string or null.
    unsafe { math::nanf(tagp) }
}

macro_rules! fn1_f64 {
    ($($name:ident),* $(,)?) => {
        $(
            #[unsafe(no_mangle)]
            extern "C" fn $name(x: f64) -> f64 {
                math::$name(x)
            }
        )*
    };
}

macro_rules! fn1_f32 {
    ($($name:ident),* $(,)?) => {
        $(
            #[unsafe(no_mangle)]
            extern "C" fn $name(x: f32) -> f32 {
                math::$name(x)
            }
        )*
    };
}

macro_rules! fn2_f64 {
    ($($name:ident),* $(,)?) => {
        $(
            #[unsafe(no_mangle)]
            extern "C" fn $name(x: f64, y: f64) -> f64 {
                math::$name(x, y)
            }
        )*
    };
}

macro_rules! fn2_f32 {
    ($($name:ident),* $(,)?) => {
        $(
            #[unsafe(no_mangle)]
            extern "C" fn $name(x: f32, y: f32) -> f32 {
                math::$name(x, y)
            }
        )*
    };
}

fn1_f64!(
    acos, acosh, asin, asinh, atan, atanh, cbrt, cos, cosh, erf, exp, exp2, expm1, fabs, log, log10, log1p, log2, sin,
    sinh, sqrt, tan, tanh,
);

fn1_f32!(
    acosf, acoshf, asinf, asinhf, atanf, atanhf, cbrtf, ceilf, cosf, coshf, erfcf, erff, exp2f, expf, expm1f, floorf,
    log10f, log1pf, log2f, logf, nearbyintf, roundf, sinf, sinhf, tanf, tanhf, truncf,
);

fn2_f64!(atan2, fmod, hypot, nextafter, pow, remainder);
fn2_f32!(atan2f, fmodf, hypotf, nextafterf, powf);

#[unsafe(no_mangle)]
extern "C" fn fma(x: f64, y: f64, z: f64) -> f64 {
    math::fma(x, y, z)
}

#[unsafe(no_mangle)]
extern "C" fn fmaf(x: f32, y: f32, z: f32) -> f32 {
    math::fmaf(x, y, z)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn frexp(x: f64, exp: *mut i32) -> f64 {
    // SAFETY: caller provides writable `exp`.
    unsafe { math::frexp(x, exp) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn frexpf(x: f32, exp: *mut i32) -> f32 {
    // SAFETY: caller provides writable `exp`.
    unsafe { math::frexpf(x, exp) }
}

#[unsafe(no_mangle)]
extern "C" fn ilogbf(x: f32) -> i32 {
    math::ilogbf(x)
}

#[unsafe(no_mangle)]
extern "C" fn ldexp(x: f64, exp: i32) -> f64 {
    math::ldexp(x, exp)
}

#[unsafe(no_mangle)]
extern "C" fn ldexpf(x: f32, exp: i32) -> f32 {
    math::ldexpf(x, exp)
}

#[unsafe(no_mangle)]
extern "C" fn llround(x: f64) -> i64 {
    math::llround(x)
}

#[unsafe(no_mangle)]
extern "C" fn llroundf(x: f32) -> i64 {
    math::llroundf(x)
}

#[unsafe(no_mangle)]
extern "C" fn lround(x: f64) -> i64 {
    math::lround(x)
}

#[unsafe(no_mangle)]
extern "C" fn lroundf(x: f32) -> i64 {
    math::lroundf(x)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn modf(x: f64, iptr: *mut f64) -> f64 {
    // SAFETY: caller provides writable `iptr`.
    unsafe { math::modf(x, iptr) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn modff(x: f32, iptr: *mut f32) -> f32 {
    // SAFETY: caller provides writable `iptr`.
    unsafe { math::modff(x, iptr) }
}

/// Helper invoked by the x87 `powl` trampoline below.
#[unsafe(no_mangle)]
unsafe extern "C" fn poly_powl_impl(xp: *const u8, yp: *const u8, out: *mut u8) {
    // SAFETY: caller passes pointers to 10-byte x87 extended floats.
    unsafe {
        let x = F80 { sig: (xp as *const u64).read_unaligned(), exp_sign: (xp.add(8) as *const u16).read_unaligned() };
        let y = F80 { sig: (yp as *const u64).read_unaligned(), exp_sign: (yp.add(8) as *const u16).read_unaligned() };
        let r = math::powl(x, y);
        (out as *mut u64).write_unaligned(r.sig);
        (out.add(8) as *mut u16).write_unaligned(r.exp_sign);
    }
}

// x86-64 System V ABI: `long double powl(long double x, long double y)`
// passes x at `[rsp+8]`, y at `[rsp+24]`, and returns in `st(0)`.
core::arch::global_asm!(
    ".globl _powl",
    ".p2align 4",
    "_powl:",
    "    sub rsp, 24",
    "    lea rdi, [rsp + 32]",
    "    lea rsi, [rsp + 48]",
    "    mov rdx, rsp",
    "    call _poly_powl_impl",
    "    fld tbyte ptr [rsp]",
    "    add rsp, 24",
    "    ret",
);
