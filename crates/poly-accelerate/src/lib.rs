//! Clean-room implementations of the vDSP routines imported by Chrome for macOS
//! from `/System/Library/Frameworks/Accelerate.framework/Versions/A/Accelerate`.
//!
//! All functions operate on safe Rust slices so they are thoroughly unit-tested
//! on the host and called from the thin `Accelerate` Mach-O dylib shim.
//!
//! Reference: Apple Accelerate / vDSP public documentation.

#![no_std]

/// Strided element index helper supporting negative strides.
///
/// For a positive stride `s`, element `k` is at index `k * s`.
/// For a negative stride `s`, element `k` is at offset `k * s` relative to the
/// caller's base pointer (in slice helpers, the base starts at `end`).
#[inline]
pub fn strided_offset(base: usize, index: usize, stride: isize) -> Option<usize> {
    let delta = isize::try_from(index).ok()?.checked_mul(stride)?;
    let base_i = isize::try_from(base).ok()?;
    usize::try_from(base_i.checked_add(delta)?).ok()
}

/// Single-precision correlation or convolution:
/// `c[k] = sum_{j=0..p} a[k + j] * f[j]`.
///
/// In vDSP, a positive filter stride performs correlation and a negative stride
/// (with `f` pointing at the last element) performs convolution.
pub fn vdsp_conv_slices(a: &[f32], f: &[f32], c: &mut [f32], convolve: bool) {
    let n = c.len();
    let p = f.len();
    if n == 0 || p == 0 {
        return;
    }
    for (k, out) in c.iter_mut().enumerate() {
        let mut acc = 0.0f32;
        for j in 0..p {
            let fi = if convolve { p - 1 - j } else { j };
            let av = a.get(k + j).copied().unwrap_or(0.0);
            acc += av * f[fi];
        }
        *out = acc;
    }
}

/// Double-precision second-order recursive biquad difference equation (`vDSP_deq22D`).
///
/// Given filter coefficients `b = [b0, b1, b2, a1, a2]`, computes for `k` in `0..n`:
/// `c[k + 2] = a[k + 2]*b[0] + a[k + 1]*b[1] + a[k]*b[2] - c[k + 1]*b[3] - c[k]*b[4]`.
///
/// `a` and `c` must have length at least `n + 2`, with the two prior samples at
/// indices `0` and `1`.
pub fn vdsp_deq22d_slices(a: &[f64], b: &[f64; 5], c: &mut [f64], n: usize) {
    if n == 0 || a.len() < n + 2 || c.len() < n + 2 {
        return;
    }
    for k in 0..n {
        let y = a[k + 2] * b[0] + a[k + 1] * b[1] + a[k] * b[2] - c[k + 1] * b[3] - c[k] * b[4];
        c[k + 2] = y;
    }
}

/// Maximum magnitude value (`vDSP_maxmgv`): `max_{k} |a[k]|`.
/// Returns `None` when `a` is empty.
pub fn vdsp_maxmgv_slice(a: &[f32]) -> Option<f32> {
    let mut iter = a.iter();
    let first = iter.next()?.abs();
    let mut best = first;
    for &x in iter {
        let m = x.abs();
        if m > best {
            best = m;
        }
    }
    Some(best)
}

/// Sum of squares of vector elements (`vDSP_svesq`): `sum_{k} a[k] * a[k]`.
pub fn vdsp_svesq_slice(a: &[f32]) -> f32 {
    let mut acc = 0.0f32;
    for &x in a {
        acc += x * x;
    }
    acc
}

/// Vector add (`vDSP_vadd`): `c[k] = a[k] + b[k]`.
pub fn vdsp_vadd_slices(a: &[f32], b: &[f32], c: &mut [f32]) {
    for ((out, &av), &bv) in c.iter_mut().zip(a.iter()).zip(b.iter()) {
        *out = av + bv;
    }
}

/// Vector clip (`vDSP_vclip`): `d[k] = clamp(a[k], low, high)`.
pub fn vdsp_vclip_slices(a: &[f32], low: f32, high: f32, d: &mut [f32]) {
    for (out, &av) in d.iter_mut().zip(a.iter()) {
        *out = if av < low {
            low
        } else if av > high {
            high
        } else {
            av
        };
    }
}

/// Vector multiply (`vDSP_vmul`): `c[k] = a[k] * b[k]`.
pub fn vdsp_vmul_slices(a: &[f32], b: &[f32], c: &mut [f32]) {
    for ((out, &av), &bv) in c.iter_mut().zip(a.iter()).zip(b.iter()) {
        *out = av * bv;
    }
}

/// Vector-scalar add (`vDSP_vsadd`): `c[k] = a[k] + scalar`.
pub fn vdsp_vsadd_slices(a: &[f32], scalar: f32, c: &mut [f32]) {
    for (out, &av) in c.iter_mut().zip(a.iter()) {
        *out = av + scalar;
    }
}

/// Vector-scalar multiply and vector add (`vDSP_vsma`): `d[k] = a[k] * scalar + c[k]`.
pub fn vdsp_vsma_slices(a: &[f32], scalar: f32, c: &[f32], d: &mut [f32]) {
    for ((out, &av), &cv) in d.iter_mut().zip(a.iter()).zip(c.iter()) {
        *out = av * scalar + cv;
    }
}

/// Vector-scalar multiply (`vDSP_vsmul`): `c[k] = a[k] * scalar`.
pub fn vdsp_vsmul_slices(a: &[f32], scalar: f32, c: &mut [f32]) {
    for (out, &av) in c.iter_mut().zip(a.iter()) {
        *out = av * scalar;
    }
}

/// Vector subtract (`vDSP_vsub`): `c[k] = a[k] - b[k]`.
///
/// Note: in Apple's C ABI, `vDSP_vsub(B, IB, A, IA, C, IC, N)` takes `B` first
/// and computes `A - B`.
pub fn vdsp_vsub_slices(b: &[f32], a: &[f32], c: &mut [f32]) {
    for ((out, &bv), &av) in c.iter_mut().zip(b.iter()).zip(a.iter()) {
        *out = av - bv;
    }
}

/// Single-element split-complex multiply (`vDSP_zvmul` kernel).
///
/// When `conjugate_a` is true (`conjugate == -1` in vDSP), multiplies `conj(a) * b`.
/// Otherwise (`conjugate == 1`), multiplies `a * b`.
#[inline]
pub fn zvmul_element(ar: f32, ai: f32, br: f32, bi: f32, conjugate_a: bool) -> (f32, f32) {
    let ai_eff = if conjugate_a { -ai } else { ai };
    (ar * br - ai_eff * bi, ar * bi + ai_eff * br)
}

/// Split-complex vector multiply (`vDSP_zvmul`).
pub fn vdsp_zvmul_slices(
    ar: &[f32],
    ai: &[f32],
    br: &[f32],
    bi: &[f32],
    cr: &mut [f32],
    ci: &mut [f32],
    conjugate: i32,
) {
    let conjugate_a = conjugate < 0;
    let n = ar.len().min(ai.len()).min(br.len()).min(bi.len()).min(cr.len()).min(ci.len());
    for k in 0..n {
        let (re, im) = zvmul_element(ar[k], ai[k], br[k], bi[k], conjugate_a);
        cr[k] = re;
        ci[k] = im;
    }
}

/// Stride-aware correlation/convolution kernel using caller-supplied element access closures.
/// Keeps all indexing arithmetic in safe Rust while allowing the C shim to support
/// arbitrary positive/negative strides without extra allocations.
pub fn vdsp_conv_indexed(
    n: usize,
    p: usize,
    mut get_a: impl FnMut(usize) -> f32,
    mut get_f: impl FnMut(usize) -> f32,
    mut set_c: impl FnMut(usize, f32),
) {
    for k in 0..n {
        let mut acc = 0.0f32;
        for j in 0..p {
            acc += get_a(k + j) * get_f(j);
        }
        set_c(k, acc);
    }
}

/// Stride-aware `vDSP_deq22D` kernel.
pub fn vdsp_deq22d_indexed(
    n: usize,
    b: [f64; 5],
    mut get_a: impl FnMut(usize) -> f64,
    mut y_m2: f64,
    mut y_m1: f64,
    mut set_c: impl FnMut(usize, f64),
) {
    if n == 0 {
        return;
    }
    let mut a_m2 = get_a(0);
    let mut a_m1 = get_a(1);
    for k in 0..n {
        let a_0 = get_a(k + 2);
        let y_0 = a_0 * b[0] + a_m1 * b[1] + a_m2 * b[2] - y_m1 * b[3] - y_m2 * b[4];
        set_c(k + 2, y_0);
        a_m2 = a_m1;
        a_m1 = a_0;
        y_m2 = y_m1;
        y_m1 = y_0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, eps: f32) {
        assert!((a - b).abs() <= eps, "expected {b}, got {a} (diff {})", (a - b).abs());
    }

    fn approx_d(a: f64, b: f64, eps: f64) {
        assert!((a - b).abs() <= eps, "expected {b}, got {a} (diff {})", (a - b).abs());
    }

    #[test]
    fn vadd_vsub_vmul() {
        let a = [1.0, 2.0, 3.0, 4.0];
        let b = [10.0, 20.0, 30.0, 40.0];
        let mut c = [0.0; 4];

        vdsp_vadd_slices(&a, &b, &mut c);
        assert_eq!(c, [11.0, 22.0, 33.0, 44.0]);

        // vDSP_vsub(b, a) = a - b.
        vdsp_vsub_slices(&b, &a, &mut c);
        assert_eq!(c, [-9.0, -18.0, -27.0, -36.0]);

        vdsp_vmul_slices(&a, &b, &mut c);
        assert_eq!(c, [10.0, 40.0, 90.0, 160.0]);
    }

    #[test]
    fn scalar_ops_and_clip() {
        let a = [-5.0, 0.0, 2.5, 10.0];
        let c_in = [1.0, 2.0, 3.0, 4.0];
        let mut out = [0.0; 4];

        vdsp_vsadd_slices(&a, 2.0, &mut out);
        assert_eq!(out, [-3.0, 2.0, 4.5, 12.0]);

        vdsp_vsmul_slices(&a, 3.0, &mut out);
        assert_eq!(out, [-15.0, 0.0, 7.5, 30.0]);

        vdsp_vsma_slices(&a, 2.0, &c_in, &mut out);
        assert_eq!(out, [-9.0, 2.0, 8.0, 24.0]);

        vdsp_vclip_slices(&a, -1.0, 4.0, &mut out);
        assert_eq!(out, [-1.0, 0.0, 2.5, 4.0]);
    }

    #[test]
    fn maxmgv_and_svesq() {
        assert_eq!(vdsp_maxmgv_slice(&[]), None);
        assert_eq!(vdsp_maxmgv_slice(&[-7.5, 2.0, 6.25, -1.0]), Some(7.5));
        assert_eq!(vdsp_maxmgv_slice(&[0.0, -0.0]), Some(0.0));

        approx(vdsp_svesq_slice(&[]), 0.0, 1e-6);
        approx(vdsp_svesq_slice(&[3.0, -4.0, 5.0]), 50.0, 1e-6);
    }

    #[test]
    fn conv_correlation_and_convolution() {
        let a = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let f = [1.0, 0.5, -1.0];
        let mut out = [0.0; 4];

        // Correlation: out[k] = a[k]*1 + a[k+1]*0.5 - a[k+2]*1
        vdsp_conv_slices(&a, &f, &mut out, false);
        approx(out[0], 1.0 + 1.0 - 3.0, 1e-6);
        approx(out[1], 2.0 + 1.5 - 4.0, 1e-6);
        approx(out[2], 3.0 + 2.0 - 5.0, 1e-6);
        approx(out[3], 4.0 + 2.5 - 6.0, 1e-6);

        // Convolution: out[k] = a[k]*(-1) + a[k+1]*0.5 + a[k+2]*1
        vdsp_conv_slices(&a, &f, &mut out, true);
        approx(out[0], -1.0 + 1.0 + 3.0, 1e-6);
        approx(out[1], -2.0 + 1.5 + 4.0, 1e-6);
        approx(out[2], -3.0 + 2.0 + 5.0, 1e-6);
        approx(out[3], -4.0 + 2.5 + 6.0, 1e-6);
    }

    #[test]
    fn deq22d_matches_difference_equation() {
        let a = [0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
        let b = [0.5, 0.25, 0.125, -0.5, 0.25];
        let mut c = [0.0; 6];
        vdsp_deq22d_slices(&a, &b, &mut c, 4);
        // k=0: y[2] = 1*0.5 = 0.5
        // k=1: y[3] = 0 + 1*0.25 - 0.5*(-0.5) = 0.5
        // k=2: y[4] = 0 + 0 + 1*0.125 - 0.5*(-0.5) - 0.5*0.25 = 0.25
        // k=3: y[5] = -0.25*(-0.5) - 0.5*0.25 = 0.0
        approx_d(c[2], 0.5, 1e-12);
        approx_d(c[3], 0.5, 1e-12);
        approx_d(c[4], 0.25, 1e-12);
        approx_d(c[5], 0.0, 1e-12);

        // Check indexed kernel matches slice kernel.
        let mut c2 = [0.0; 6];
        vdsp_deq22d_indexed(4, b, |i| a[i], c2[0], c2[1], |i, v| c2[i] = v);
        assert_eq!(c, c2);
    }

    #[test]
    fn zvmul_normal_and_conjugate() {
        let ar = [1.0, 3.0];
        let ai = [2.0, -4.0];
        let br = [5.0, 2.0];
        let bi = [6.0, 7.0];
        let mut cr = [0.0; 2];
        let mut ci = [0.0; 2];

        // (1+2i)(5+6i) = (5-12) + (6+10)i = -7 + 16i
        // (3-4i)(2+7i) = (6+28) + (21-8)i = 34 + 13i
        vdsp_zvmul_slices(&ar, &ai, &br, &bi, &mut cr, &mut ci, 1);
        approx(cr[0], -7.0, 1e-6);
        approx(ci[0], 16.0, 1e-6);
        approx(cr[1], 34.0, 1e-6);
        approx(ci[1], 13.0, 1e-6);

        // conj(1+2i)(5+6i) = (1-2i)(5+6i) = (5+12) + (6-10)i = 17 - 4i
        // conj(3-4i)(2+7i) = (3+4i)(2+7i) = (6-28) + (21+8)i = -22 + 29i
        vdsp_zvmul_slices(&ar, &ai, &br, &bi, &mut cr, &mut ci, -1);
        approx(cr[0], 17.0, 1e-6);
        approx(ci[0], -4.0, 1e-6);
        approx(cr[1], -22.0, 1e-6);
        approx(ci[1], 29.0, 1e-6);
    }
}
