//! `AlphaBlend`'s arithmetic (`specs/windows/msimg32.dll/AlphaBlend.yaml`): the blend of one byte
//! with a constant alpha, the blend of a premultiplied pixel, the checks of the
//! `BLENDFUNCTION`, and which source column or row a destination one takes when the rectangles
//! differ in size.

/// `AC_SRC_OVER`, `AC_SRC_ALPHA` (`wingdi.h`).
pub const AC_SRC_OVER: u8 = 0;
pub const AC_SRC_ALPHA: u8 = 1;

/// A `BLENDFUNCTION` passed by value: `BlendOp`, `BlendFlags`, `SourceConstantAlpha`,
/// `AlphaFormat` in its four bytes, lowest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlendFunction {
    pub op: u8,
    pub flags: u8,
    pub constant: u8,
    pub format: u8,
}

impl BlendFunction {
    pub fn from_u32(v: u32) -> BlendFunction {
        let b = v.to_le_bytes();
        BlendFunction { op: b[0], flags: b[1], constant: b[2], format: b[3] }
    }

    /// Whether the call takes it (`errors` `blendfunction`): `AC_SRC_OVER`, the flags 0, 1, 128
    /// or 129, the format 0 or `AC_SRC_ALPHA`.
    pub fn valid(&self) -> bool {
        self.op == AC_SRC_OVER && matches!(self.flags, 0 | 1 | 128 | 129) && self.format <= AC_SRC_ALPHA
    }
}

/// Exact `(v + 127) / 255` for `v <= 65025` (`255 * 255`) using shift-add without division.
#[inline(always)]
pub(crate) fn div255(v: u32) -> u32 {
    let t = v + 128;
    (t + (t >> 8)) >> 8
}

/// `(x * y + 127) / 255` for bytes.
#[inline(always)]
fn mul(x: u32, y: u32) -> u32 {
    div255(x * y)
}

/// `constant_alpha`: byte `s` over byte `d` at constant alpha `a`.
#[inline(always)]
pub fn blend_constant(s: u8, d: u8, a: u8) -> u8 {
    let (s, d, a) = (u32::from(s), u32::from(d), u32::from(a));
    div255(s * a + d * (255 - a)) as u8
}

/// Packed 32-bit BGRA constant-alpha blend (`s` over `d` at constant alpha `a` in `0..=255`).
/// Bit-exact to applying [`blend_constant`] to all four bytes.
#[inline(always)]
pub(crate) fn blend_const32(src: u32, dst: u32, a: u32) -> u32 {
    let inv = 255 - a;
    let rb = (src & 0x00FF_00FF) * a + (dst & 0x00FF_00FF) * inv + 0x0080_0080;
    let rb = ((rb + ((rb >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF;
    let ga = ((src >> 8) & 0x00FF_00FF) * a + ((dst >> 8) & 0x00FF_00FF) * inv + 0x0080_0080;
    let ga = (ga + ((ga >> 8) & 0x00FF_00FF)) & 0xFF00_FF00;
    rb | ga
}

/// Packed 32-bit BGRA premultiplied blend at `SourceConstantAlpha == 255`.
/// Bit-exact to [`blend_premultiplied`] including the 32-bit carry rule for non-premultiplied pixels.
#[inline(always)]
pub(crate) fn blend_premul32_opaque_a(src: u32, dst: u32) -> u32 {
    let sa = src >> 24;
    if sa == 0 {
        return dst;
    }
    if sa == 255 {
        return src;
    }
    let inv = 255 - sa;
    let rb = (dst & 0x00FF_00FF) * inv + 0x0080_0080;
    let rb = ((rb + ((rb >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF;
    let ga = ((dst >> 8) & 0x00FF_00FF) * inv + 0x0080_0080;
    let ga = (ga + ((ga >> 8) & 0x00FF_00FF)) & 0xFF00_FF00;
    src.wrapping_add(rb | ga)
}

/// Packed 32-bit BGRA premultiplied blend at constant alpha `a` (`0..=255`).
/// Bit-exact to [`blend_premultiplied`] including the 32-bit carry rule for non-premultiplied pixels.
#[inline(always)]
pub(crate) fn blend_premul32(src: u32, dst: u32, a: u32) -> u32 {
    let sa = src >> 24;
    if sa == 0 {
        return dst;
    }
    if sa == 255 {
        return blend_const32(src, dst, a);
    }
    let a2 = div255(sa * a);
    let inv = 255 - a2;
    let srb = (src & 0x00FF_00FF) * a + 0x0080_0080;
    let srb = ((srb + ((srb >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF;
    let sg = div255(((src >> 8) & 0xFF) * a) << 8;
    let src_scaled = srb | sg | (a2 << 24);
    let drb = (dst & 0x00FF_00FF) * inv + 0x0080_0080;
    let drb = ((drb + ((drb >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF;
    let dga = ((dst >> 8) & 0x00FF_00FF) * inv + 0x0080_0080;
    let dga = (dga + ((dga >> 8) & 0x00FF_00FF)) & 0xFF00_FF00;
    src_scaled.wrapping_add(drb | dga)
}

/// `premultiplied`: the colour bytes `s` (with the source alpha byte `sa`) over the destination's
/// `d` (with its alpha byte `da`), scaled by the constant alpha `a`; the colours and the alpha
/// byte of the result.
///
/// The scaled source and the scaled destination are added as one 32-bit pixel (blue, green, red,
/// alpha from the lowest byte up): a byte whose sum passes 255 keeps the low eight bits and
/// carries one into the next byte. For premultiplied pixels no sum passes 255; for a colour byte
/// above its alpha byte this gives what the sheet's `non_premultiplied` observed: a sum of 355
/// or 256 reads 100 or 1 when the byte below also passed 255 (the sum less 255), and the alpha
/// byte one more than the formula (`s = 255, sa = 1, a = 255`: alpha 2).
pub fn blend_premultiplied(s: [u8; 3], sa: u8, d: [u8; 3], da: u8, a: u8) -> ([u8; 3], u8) {
    // A pixel of alpha 0 leaves the destination alone, whatever its colour.
    if sa == 0 {
        return (d, da);
    }
    let a32 = u32::from(a);
    let a2 = if sa == 255 { a32 } else { mul(u32::from(sa), a32) };
    let mut sums = [0u32; 4];
    for i in 0..3 {
        let (sv, dv) = (u32::from(s[i]), u32::from(d[i]));
        sums[i] = if sa == 255 { (sv * a32 + dv * (255 - a32) + 127) / 255 } else { mul(sv, a32) + mul(dv, 255 - a2) };
    }
    sums[3] = a2 + mul(u32::from(da), 255 - a2);
    let mut out = [0u8; 4];
    let mut carry = 0;
    for i in 0..4 {
        let v = sums[i] + carry;
        out[i] = (v & 0xFF) as u8;
        carry = v >> 8;
    }
    ([out[0], out[1], out[2]], out[3])
}

/// `stretching`: the source column (or row) destination column `dx` takes when `sw` source
/// pixels are drawn over `dw` destination ones.
pub fn source_index(dx: u32, sw: u32, dw: u32) -> u32 {
    let k = if dw == sw || dw + 1 == sw {
        0
    } else if dw == sw + 1 {
        sw - 1
    } else {
        sw / 2
    };
    ((u64::from(dx) * u64::from(sw) + u64::from(k)) / u64::from(dw)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    #[test]
    fn constant_alpha_examples() {
        assert_eq!(blend_constant(200, 50, 0), 50);
        assert_eq!(blend_constant(200, 50, 255), 200);
        // Red 255 at 128 over black, again and again.
        let mut d = 0u8;
        let seen: Vec<u8> = (0..6)
            .map(|_| {
                d = blend_constant(255, d, 128);
                d
            })
            .collect();
        assert_eq!(seen, [128, 192, 224, 240, 248, 252]);
    }

    #[test]
    fn premultiplied_examples() {
        // Opaque source pixel: the constant-alpha rule, alpha = a + da*(255-a)/255.
        assert_eq!(blend_premultiplied([10, 20, 30], 255, [100, 100, 100], 50, 255), ([10, 20, 30], 255));
        // A transparent black pixel leaves the destination.
        assert_eq!(blend_premultiplied([0; 3], 0, [37, 37, 37], 77, 200), ([37, 37, 37], 77));
        // non_premultiplied: white of alpha 1 over 100: blue 355 keeps 99 and carries, so green
        // and red read 100 and the alpha byte 2 (one more than the formula's 1).
        assert_eq!(blend_premultiplied([255, 255, 255], 1, [100, 100, 100], 0, 255), ([99, 100, 100], 2));
        // 256 gives 1 above a byte that carried.
        assert_eq!(blend_premultiplied([2, 2, 2], 1, [255, 255, 255], 0, 255), ([0, 1, 1], 2));
        // Half-transparent white at full constant alpha over black.
        let (c, a) = blend_premultiplied([128, 128, 128], 128, [0, 0, 0], 0, 255);
        assert_eq!((c, a), ([128, 128, 128], 128));
    }

    #[test]
    fn stretching_examples() {
        let cols = |sw: u32, dw: u32| (0..dw).map(|d| source_index(d, sw, dw)).collect::<Vec<_>>();
        assert_eq!(cols(4, 8), [0, 0, 1, 1, 2, 2, 3, 3]);
        assert_eq!(cols(4, 2), [1, 3]);
        assert_eq!(cols(4, 3), [0, 1, 2]);
        assert_eq!(cols(4, 5), [0, 1, 2, 3, 3]);
        assert_eq!(cols(4, 6), [0, 1, 1, 2, 3, 3]);
        assert_eq!(cols(5, 13), [0, 0, 0, 1, 1, 2, 2, 2, 3, 3, 4, 4, 4]);
    }

    #[test]
    fn blend_function_checks() {
        assert!(BlendFunction::from_u32(0x01FF_0000).valid());
        assert!(BlendFunction::from_u32(0x0080_8100).valid());
        assert!(!BlendFunction::from_u32(0x0080_0001).valid());
        assert!(!BlendFunction::from_u32(0x0280_0000).valid());
        assert!(!BlendFunction::from_u32(0x0080_0200).valid());
    }

    #[test]
    fn div255_and_packed32_match_reference_bit_for_bit() {
        for v in 0..=65025u32 {
            assert_eq!(div255(v), (v + 127) / 255, "div255({v})");
        }
        let samples: &[u8] = &[0, 1, 2, 17, 64, 127, 128, 200, 254, 255];
        for &a in &[0u8, 1, 64, 127, 128, 200, 254, 255] {
            for &sa in samples {
                for &sb in &[0u8, 1, 128, 255] {
                    for &db in &[0u8, 100, 255] {
                        let s = [sb, sb.wrapping_add(37), sb.wrapping_mul(3)];
                        let d = [db, db.wrapping_add(19), 255 - db];
                        let da = sa.wrapping_mul(5);
                        let spx = u32::from_le_bytes([s[0], s[1], s[2], sa]);
                        let dpx = u32::from_le_bytes([d[0], d[1], d[2], da]);

                        let (pc, pa) = blend_premultiplied(s, sa, d, da, a);
                        let expected_premul = u32::from_le_bytes([pc[0], pc[1], pc[2], pa]);
                        assert_eq!(blend_premul32(spx, dpx, u32::from(a)), expected_premul);
                        if a == 255 {
                            assert_eq!(blend_premul32_opaque_a(spx, dpx), expected_premul);
                        }

                        let expected_const = u32::from_le_bytes([
                            blend_constant(s[0], d[0], a),
                            blend_constant(s[1], d[1], a),
                            blend_constant(s[2], d[2], a),
                            blend_constant(sa, da, a),
                        ]);
                        assert_eq!(blend_const32(spx, dpx, u32::from(a)), expected_const);
                    }
                }
            }
        }
    }
}
