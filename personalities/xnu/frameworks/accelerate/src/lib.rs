//! Poly's own `Accelerate.framework`: thin Mach-O dylib shim over
//! `poly-accelerate`, exporting all 12 vDSP symbols imported by Chrome for macOS.

#![no_std]
#![allow(non_snake_case, non_camel_case_types, clippy::not_unsafe_ptr_arg_deref)]

use core::ffi::c_void;
use poly_accelerate::{vdsp_conv_indexed, vdsp_deq22d_indexed, zvmul_element};

unsafe extern "C" {
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    let msg = b"Accelerate[poly]: internal error\n";
    // SAFETY: valid static stderr message followed by abort.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

#[repr(C)]
pub struct DSPSplitComplex {
    pub realp: *mut f32,
    pub imagp: *mut f32,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vDSP_conv(
    a: *const f32,
    ia: isize,
    f: *const f32,
    if_: isize,
    c: *mut f32,
    ic: isize,
    n: usize,
    p: usize,
) {
    if a.is_null() || f.is_null() || c.is_null() || n == 0 || p == 0 {
        return;
    }
    vdsp_conv_indexed(
        n,
        p,
        // SAFETY: caller guarantees `a` spans `(n + p - 1)` elements at stride `ia`.
        |idx| unsafe { *a.offset(idx as isize * ia) },
        // SAFETY: caller guarantees `f` spans `p` elements at stride `if_`
        // (for negative `if_`, `f` points at the last element).
        |idx| unsafe { *f.offset(idx as isize * if_) },
        // SAFETY: caller guarantees `c` spans `n` writable elements at stride `ic`.
        |idx, val| unsafe { *c.offset(idx as isize * ic) = val },
    );
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vDSP_deq22D(
    a: *const f64,
    ia: isize,
    b: *const f64,
    c: *mut f64,
    ic: isize,
    n: usize,
) {
    if a.is_null() || b.is_null() || c.is_null() || n == 0 {
        return;
    }
    // SAFETY: caller guarantees `b` points to 5 valid `f64` filter coefficients,
    // and `c` holds the 2 initial output samples at indices 0 and 1.
    let (coeffs, y0, y1) = unsafe { ([*b, *b.add(1), *b.add(2), *b.add(3), *b.add(4)], *c, *c.offset(ic)) };
    vdsp_deq22d_indexed(
        n,
        coeffs,
        // SAFETY: caller guarantees `a` spans `n + 2` elements at stride `ia`.
        |idx| unsafe { *a.offset(idx as isize * ia) },
        y0,
        y1,
        // SAFETY: caller guarantees `c` spans `n + 2` writable elements at stride `ic`.
        |idx, val| unsafe { *c.offset(idx as isize * ic) = val },
    );
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vDSP_maxmgv(a: *const f32, ia: isize, c: *mut f32, n: usize) {
    if a.is_null() || c.is_null() || n == 0 {
        return;
    }
    // SAFETY: caller guarantees `a` spans `n` elements at stride `ia`.
    let mut best = unsafe { (*a).abs() };
    for k in 1..n {
        // SAFETY: `k < n` is within caller's strided vector.
        let m = unsafe { (*a.offset(k as isize * ia)).abs() };
        if m > best {
            best = m;
        }
    }
    // SAFETY: caller guarantees `c` is a valid writable `f32` pointer.
    unsafe { *c = best };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vDSP_svesq(a: *const f32, ia: isize, c: *mut f32, n: usize) {
    if c.is_null() {
        return;
    }
    if a.is_null() || n == 0 {
        // SAFETY: caller guarantees `c` is a valid writable `f32` pointer.
        unsafe { *c = 0.0 };
        return;
    }
    let mut acc = 0.0f32;
    for k in 0..n {
        // SAFETY: caller guarantees `a` spans `n` elements at stride `ia`.
        let x = unsafe { *a.offset(k as isize * ia) };
        acc += x * x;
    }
    // SAFETY: caller guarantees `c` is a valid writable `f32` pointer.
    unsafe { *c = acc };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vDSP_vadd(
    a: *const f32,
    ia: isize,
    b: *const f32,
    ib: isize,
    c: *mut f32,
    ic: isize,
    n: usize,
) {
    if a.is_null() || b.is_null() || c.is_null() {
        return;
    }
    for k in 0..n {
        let ki = k as isize;
        // SAFETY: caller guarantees strided vectors of length `n`.
        unsafe {
            *c.offset(ki * ic) = *a.offset(ki * ia) + *b.offset(ki * ib);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vDSP_vclip(
    a: *const f32,
    ia: isize,
    b: *const f32,
    c: *const f32,
    d: *mut f32,
    id: isize,
    n: usize,
) {
    if a.is_null() || b.is_null() || c.is_null() || d.is_null() {
        return;
    }
    // SAFETY: `b` and `c` point to scalar lower and upper bounds.
    let (low, high) = unsafe { (*b, *c) };
    for k in 0..n {
        let ki = k as isize;
        // SAFETY: caller guarantees strided vectors `a` and `d` of length `n`.
        let av = unsafe { *a.offset(ki * ia) };
        let clipped = if av < low {
            low
        } else if av > high {
            high
        } else {
            av
        };
        // SAFETY: `d` is writable for `n` strided elements.
        unsafe { *d.offset(ki * id) = clipped };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vDSP_vmul(
    a: *const f32,
    ia: isize,
    b: *const f32,
    ib: isize,
    c: *mut f32,
    ic: isize,
    n: usize,
) {
    if a.is_null() || b.is_null() || c.is_null() {
        return;
    }
    for k in 0..n {
        let ki = k as isize;
        // SAFETY: caller guarantees strided vectors of length `n`.
        unsafe {
            *c.offset(ki * ic) = *a.offset(ki * ia) * *b.offset(ki * ib);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vDSP_vsadd(
    a: *const f32,
    ia: isize,
    b: *const f32,
    c: *mut f32,
    ic: isize,
    n: usize,
) {
    if a.is_null() || b.is_null() || c.is_null() {
        return;
    }
    // SAFETY: `b` points to a scalar `f32`.
    let scalar = unsafe { *b };
    for k in 0..n {
        let ki = k as isize;
        // SAFETY: caller guarantees strided vectors of length `n`.
        unsafe {
            *c.offset(ki * ic) = *a.offset(ki * ia) + scalar;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vDSP_vsma(
    a: *const f32,
    ia: isize,
    b: *const f32,
    c: *const f32,
    ic: isize,
    d: *mut f32,
    id: isize,
    n: usize,
) {
    if a.is_null() || b.is_null() || c.is_null() || d.is_null() {
        return;
    }
    // SAFETY: `b` points to a scalar `f32`.
    let scalar = unsafe { *b };
    for k in 0..n {
        let ki = k as isize;
        // SAFETY: caller guarantees strided vectors of length `n`.
        unsafe {
            *d.offset(ki * id) = *a.offset(ki * ia) * scalar + *c.offset(ki * ic);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vDSP_vsmul(
    a: *const f32,
    ia: isize,
    b: *const f32,
    c: *mut f32,
    ic: isize,
    n: usize,
) {
    if a.is_null() || b.is_null() || c.is_null() {
        return;
    }
    // SAFETY: `b` points to a scalar `f32`.
    let scalar = unsafe { *b };
    for k in 0..n {
        let ki = k as isize;
        // SAFETY: caller guarantees strided vectors of length `n`.
        unsafe {
            *c.offset(ki * ic) = *a.offset(ki * ia) * scalar;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vDSP_vsub(
    b: *const f32,
    ib: isize,
    a: *const f32,
    ia: isize,
    c: *mut f32,
    ic: isize,
    n: usize,
) {
    if a.is_null() || b.is_null() || c.is_null() {
        return;
    }
    for k in 0..n {
        let ki = k as isize;
        // SAFETY: caller guarantees strided vectors of length `n`.
        // Apple vDSP_vsub computes C = A - B (second vector minus first).
        unsafe {
            *c.offset(ki * ic) = *a.offset(ki * ia) - *b.offset(ki * ib);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vDSP_zvmul(
    a: *const DSPSplitComplex,
    ia: isize,
    b: *const DSPSplitComplex,
    ib: isize,
    c: *const DSPSplitComplex,
    ic: isize,
    n: usize,
    conjugate: i32,
) {
    if a.is_null() || b.is_null() || c.is_null() {
        return;
    }
    // SAFETY: caller provides valid DSPSplitComplex structs with non-null planes.
    let (a, b, c) = unsafe { (&*a, &*b, &*c) };
    if a.realp.is_null()
        || a.imagp.is_null()
        || b.realp.is_null()
        || b.imagp.is_null()
        || c.realp.is_null()
        || c.imagp.is_null()
    {
        return;
    }
    let conjugate_a = conjugate < 0;
    for k in 0..n {
        let ki = k as isize;
        // SAFETY: read both inputs before writing outputs so in-place aliasing works.
        unsafe {
            let (re, im) = zvmul_element(
                *a.realp.offset(ki * ia),
                *a.imagp.offset(ki * ia),
                *b.realp.offset(ki * ib),
                *b.imagp.offset(ki * ib),
                conjugate_a,
            );
            *c.realp.offset(ki * ic) = re;
            *c.imagp.offset(ki * ic) = im;
        }
    }
}
