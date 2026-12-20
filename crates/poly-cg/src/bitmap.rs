//! Bitmap pixel formats and packing/unpacking (`<CoreGraphics/CGImage.h>`,
//! `<CoreGraphics/CGBitmapContext.h>`).

use crate::color::{ColorSpaceKind, ColorSpaceModel, Rgba, clamp01, rgb_to_gray, to_u8, to_u16};

/// `CGImageAlphaInfo` (low 5 bits of `CGBitmapInfo`).
pub const ALPHA_MASK: u32 = 0x1f;
pub const ALPHA_NONE: u32 = 0;
pub const ALPHA_PREMULTIPLIED_LAST: u32 = 1;
pub const ALPHA_PREMULTIPLIED_FIRST: u32 = 2;
pub const ALPHA_LAST: u32 = 3;
pub const ALPHA_FIRST: u32 = 4;
pub const ALPHA_NONE_SKIP_LAST: u32 = 5;
pub const ALPHA_NONE_SKIP_FIRST: u32 = 6;
pub const ALPHA_ONLY: u32 = 7;

/// `CGBitmapInfo` float and byte-order flags.
pub const BITMAP_FLOAT_COMPONENTS: u32 = 1 << 8;
pub const BITMAP_BYTE_ORDER_MASK: u32 = 0x7000;
pub const BITMAP_BYTE_ORDER_DEFAULT: u32 = 0;
pub const BITMAP_BYTE_ORDER_16_LITTLE: u32 = 1 << 12;
pub const BITMAP_BYTE_ORDER_32_LITTLE: u32 = 2 << 12;
pub const BITMAP_BYTE_ORDER_16_BIG: u32 = 3 << 12;
pub const BITMAP_BYTE_ORDER_32_BIG: u32 = 4 << 12;

/// Canonical 32-bit premultiplied BGRA little-endian `CGBitmapInfo`
/// (`kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little`).
pub const BGRA8_PREMUL_INFO: u32 = ALPHA_PREMULTIPLIED_FIRST | BITMAP_BYTE_ORDER_32_LITTLE;

/// Validated pixel layout shared by `CGBitmapContext` and `CGImage`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelFormat {
    pub bits_per_component: usize,
    pub bits_per_pixel: usize,
    pub bitmap_info: u32,
    pub space: Option<ColorSpaceKind>,
}

impl PixelFormat {
    pub fn alpha_info(self) -> u32 {
        self.bitmap_info & ALPHA_MASK
    }

    pub fn byte_order(self) -> u32 {
        self.bitmap_info & BITMAP_BYTE_ORDER_MASK
    }

    pub fn is_float(self) -> bool {
        self.bitmap_info & BITMAP_FLOAT_COMPONENTS != 0
    }

    pub fn has_alpha(self) -> bool {
        !matches!(self.alpha_info(), ALPHA_NONE | ALPHA_NONE_SKIP_LAST | ALPHA_NONE_SKIP_FIRST)
    }

    pub fn is_premultiplied(self) -> bool {
        matches!(self.alpha_info(), ALPHA_PREMULTIPLIED_LAST | ALPHA_PREMULTIPLIED_FIRST | ALPHA_ONLY)
    }

    /// Validate parameters for `CGBitmapContextCreate` (matches the spec sheet).
    pub fn validate_bitmap_context(
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: Option<ColorSpaceKind>,
        bitmap_info: u32,
    ) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let alpha = bitmap_info & ALPHA_MASK;
        let is_float = bitmap_info & BITMAP_FLOAT_COMPONENTS != 0;

        let bpp = if alpha == ALPHA_ONLY {
            if space.is_some() {
                return None;
            }
            if !matches!(bits_per_component, 8 | 16 | 32) {
                return None;
            }
            bits_per_component
        } else {
            let sp = space?;
            match sp.model() {
                ColorSpaceModel::Monochrome => match (bits_per_component, alpha, is_float) {
                    (8, ALPHA_NONE, false) => 8,
                    (
                        8,
                        ALPHA_PREMULTIPLIED_LAST
                        | ALPHA_PREMULTIPLIED_FIRST
                        | ALPHA_NONE_SKIP_LAST
                        | ALPHA_NONE_SKIP_FIRST,
                        false,
                    ) => 16,
                    (16, ALPHA_NONE, false) => 16,
                    (16, ALPHA_PREMULTIPLIED_LAST | ALPHA_PREMULTIPLIED_FIRST, false) => 32,
                    (32, ALPHA_NONE, true) => 32,
                    _ => return None,
                },
                ColorSpaceModel::Rgb => match (bits_per_component, alpha, is_float) {
                    (5, ALPHA_NONE_SKIP_FIRST, false) => 16,
                    (
                        8,
                        ALPHA_PREMULTIPLIED_LAST
                        | ALPHA_PREMULTIPLIED_FIRST
                        | ALPHA_NONE_SKIP_LAST
                        | ALPHA_NONE_SKIP_FIRST,
                        false,
                    ) => 32,
                    (
                        16,
                        ALPHA_PREMULTIPLIED_LAST
                        | ALPHA_PREMULTIPLIED_FIRST
                        | ALPHA_NONE_SKIP_LAST
                        | ALPHA_NONE_SKIP_FIRST,
                        false,
                    ) => 64,
                    (
                        16,
                        ALPHA_PREMULTIPLIED_LAST
                        | ALPHA_PREMULTIPLIED_FIRST
                        | ALPHA_NONE_SKIP_LAST
                        | ALPHA_NONE_SKIP_FIRST,
                        true,
                    ) => 64,
                    (
                        32,
                        ALPHA_PREMULTIPLIED_LAST
                        | ALPHA_PREMULTIPLIED_FIRST
                        | ALPHA_NONE_SKIP_LAST
                        | ALPHA_NONE_SKIP_FIRST,
                        true,
                    ) => 128,
                    _ => return None,
                },
                ColorSpaceModel::Cmyk => match (bits_per_component, alpha, is_float) {
                    (8, ALPHA_NONE, false) => 32,
                    (16, ALPHA_NONE, false) => 64,
                    (32, ALPHA_NONE, true) => 128,
                    _ => return None,
                },
                _ => return None,
            }
        };

        let min_bpr = width.checked_mul(bpp)?.div_ceil(8);
        if bytes_per_row < min_bpr {
            return None;
        }
        Some(Self { bits_per_component, bits_per_pixel: bpp, bitmap_info, space })
    }

    pub fn bytes_per_pixel(self) -> usize {
        self.bits_per_pixel / 8
    }

    /// Read a premultiplied `Rgba` pixel from `row` at column `x`.
    pub fn read_pixel(self, row: &[u8], x: usize) -> Rgba {
        let bpp = self.bytes_per_pixel();
        let at = x * bpp;
        if at + bpp > row.len() {
            return Rgba::TRANSPARENT;
        }
        let px = &row[at..at + bpp];
        let alpha = self.alpha_info();
        let order = self.byte_order();

        if alpha == ALPHA_ONLY {
            let a = match self.bits_per_component {
                8 => f64::from(px[0]) / 255.0,
                16 => f64::from(read_u16(px, order == BITMAP_BYTE_ORDER_16_LITTLE)) / 65535.0,
                32 => f64::from(read_f32(px, order == BITMAP_BYTE_ORDER_32_LITTLE)),
                _ => 0.0,
            };
            return Rgba::new(0.0, 0.0, 0.0, clamp01(a));
        }

        let model = self.space.map_or(ColorSpaceModel::Rgb, ColorSpaceKind::model);
        match (model, self.bits_per_component, self.is_float()) {
            (ColorSpaceModel::Monochrome, 8, false) if bpp == 1 => {
                let g = f64::from(px[0]) / 255.0;
                Rgba::new(g, g, g, 1.0)
            }
            (ColorSpaceModel::Monochrome, 8, false) => {
                let (g, a) = if matches!(alpha, ALPHA_PREMULTIPLIED_FIRST | ALPHA_FIRST | ALPHA_NONE_SKIP_FIRST) {
                    (px[1], if alpha == ALPHA_NONE_SKIP_FIRST { 255 } else { px[0] })
                } else {
                    (px[0], if alpha == ALPHA_NONE_SKIP_LAST { 255 } else { px[1] })
                };
                read_gray_alpha(f64::from(g) / 255.0, f64::from(a) / 255.0, alpha)
            }
            (ColorSpaceModel::Monochrome, 16, false) if bpp == 2 => {
                let g = f64::from(read_u16(px, order == BITMAP_BYTE_ORDER_16_LITTLE)) / 65535.0;
                Rgba::new(g, g, g, 1.0)
            }
            (ColorSpaceModel::Rgb, 5, false) => {
                let little = order == BITMAP_BYTE_ORDER_16_LITTLE;
                let v = read_u16(px, little);
                let r = f64::from((v >> 10) & 0x1f) / 31.0;
                let g = f64::from((v >> 5) & 0x1f) / 31.0;
                let b = f64::from(v & 0x1f) / 31.0;
                Rgba::new(r, g, b, 1.0)
            }
            (ColorSpaceModel::Rgb, 8, false) => {
                let (r, g, b, a) = unpack_rgba8(px, alpha, order);
                let (rf, gf, bf, af) =
                    (f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0, f64::from(a) / 255.0);
                if matches!(alpha, ALPHA_LAST | ALPHA_FIRST) {
                    Rgba::new(rf * af, gf * af, bf * af, af)
                } else if matches!(alpha, ALPHA_NONE | ALPHA_NONE_SKIP_LAST | ALPHA_NONE_SKIP_FIRST) {
                    Rgba::new(rf, gf, bf, 1.0)
                } else {
                    Rgba::new(rf, gf, bf, af)
                }
            }
            (ColorSpaceModel::Rgb, 16, false) => {
                let little = order == BITMAP_BYTE_ORDER_16_LITTLE;
                let w = [
                    f64::from(read_u16(&px[0..2], little)) / 65535.0,
                    f64::from(read_u16(&px[2..4], little)) / 65535.0,
                    f64::from(read_u16(&px[4..6], little)) / 65535.0,
                    f64::from(read_u16(&px[6..8], little)) / 65535.0,
                ];
                unpack_f64_quad(w, alpha)
            }
            (ColorSpaceModel::Rgb, 16, true) => {
                let little = order == BITMAP_BYTE_ORDER_16_LITTLE;
                let w = [
                    f16_to_f64(read_u16(&px[0..2], little)),
                    f16_to_f64(read_u16(&px[2..4], little)),
                    f16_to_f64(read_u16(&px[4..6], little)),
                    f16_to_f64(read_u16(&px[6..8], little)),
                ];
                unpack_f64_quad(w, alpha)
            }
            (ColorSpaceModel::Rgb, 32, true) => {
                let little = order == BITMAP_BYTE_ORDER_32_LITTLE;
                let w = [
                    f64::from(read_f32(&px[0..4], little)),
                    f64::from(read_f32(&px[4..8], little)),
                    f64::from(read_f32(&px[8..12], little)),
                    f64::from(read_f32(&px[12..16], little)),
                ];
                unpack_f64_quad(w, alpha)
            }
            (ColorSpaceModel::Cmyk, 8, false) => {
                let (c, m, y, k) = (
                    f64::from(px[0]) / 255.0,
                    f64::from(px[1]) / 255.0,
                    f64::from(px[2]) / 255.0,
                    f64::from(px[3]) / 255.0,
                );
                Rgba::new((1.0 - c) * (1.0 - k), (1.0 - m) * (1.0 - k), (1.0 - y) * (1.0 - k), 1.0)
            }
            _ => Rgba::TRANSPARENT,
        }
    }

    /// Write a premultiplied `Rgba` pixel to `row` at column `x`.
    pub fn write_pixel(self, row: &mut [u8], x: usize, color: Rgba) {
        let bpp = self.bytes_per_pixel();
        let at = x * bpp;
        if at + bpp > row.len() {
            return;
        }
        let px = &mut row[at..at + bpp];
        let alpha = self.alpha_info();
        let order = self.byte_order();

        if alpha == ALPHA_ONLY {
            match self.bits_per_component {
                8 => px[0] = to_u8(color.a),
                16 => write_u16(px, to_u16(color.a), order == BITMAP_BYTE_ORDER_16_LITTLE),
                32 => write_f32(px, clamp01(color.a) as f32, order == BITMAP_BYTE_ORDER_32_LITTLE),
                _ => {}
            }
            return;
        }

        let model = self.space.map_or(ColorSpaceModel::Rgb, ColorSpaceKind::model);
        match (model, self.bits_per_component, self.is_float()) {
            (ColorSpaceModel::Monochrome, 8, false) if bpp == 1 => {
                px[0] = to_u8(rgb_to_gray(color.r, color.g, color.b));
            }
            (ColorSpaceModel::Monochrome, 8, false) => {
                let g = to_u8(rgb_to_gray_premul(color));
                let a = to_u8(color.a);
                if matches!(alpha, ALPHA_PREMULTIPLIED_FIRST | ALPHA_NONE_SKIP_FIRST) {
                    px[0] = a;
                    px[1] = g;
                } else {
                    px[0] = g;
                    px[1] = a;
                }
            }
            (ColorSpaceModel::Monochrome, 16, false) if bpp == 2 => {
                let g = to_u16(rgb_to_gray(color.r, color.g, color.b));
                write_u16(px, g, order == BITMAP_BYTE_ORDER_16_LITTLE);
            }
            (ColorSpaceModel::Rgb, 5, false) => {
                let r = (clamp01(color.r) * 31.0 + 0.5) as u16;
                let g = (clamp01(color.g) * 31.0 + 0.5) as u16;
                let b = (clamp01(color.b) * 31.0 + 0.5) as u16;
                let v = (r << 10) | (g << 5) | b;
                write_u16(px, v, order == BITMAP_BYTE_ORDER_16_LITTLE);
            }
            (ColorSpaceModel::Rgb, 8, false) => {
                let r = to_u8(color.r);
                let g = to_u8(color.g);
                let b = to_u8(color.b);
                let a = to_u8(color.a);
                pack_rgba8(px, r, g, b, a, alpha, order);
            }
            (ColorSpaceModel::Rgb, 16, false) => {
                let little = order == BITMAP_BYTE_ORDER_16_LITTLE;
                let (r, g, b, a) = (to_u16(color.r), to_u16(color.g), to_u16(color.b), to_u16(color.a));
                let first = matches!(alpha, ALPHA_PREMULTIPLIED_FIRST | ALPHA_NONE_SKIP_FIRST);
                if first {
                    write_u16(&mut px[0..2], a, little);
                    write_u16(&mut px[2..4], r, little);
                    write_u16(&mut px[4..6], g, little);
                    write_u16(&mut px[6..8], b, little);
                } else {
                    write_u16(&mut px[0..2], r, little);
                    write_u16(&mut px[2..4], g, little);
                    write_u16(&mut px[4..6], b, little);
                    write_u16(&mut px[6..8], a, little);
                }
            }
            (ColorSpaceModel::Rgb, 16, true) => {
                let little = order == BITMAP_BYTE_ORDER_16_LITTLE;
                let (r, g, b, a) = (f64_to_f16(color.r), f64_to_f16(color.g), f64_to_f16(color.b), f64_to_f16(color.a));
                let first = matches!(alpha, ALPHA_PREMULTIPLIED_FIRST | ALPHA_NONE_SKIP_FIRST);
                if first {
                    write_u16(&mut px[0..2], a, little);
                    write_u16(&mut px[2..4], r, little);
                    write_u16(&mut px[4..6], g, little);
                    write_u16(&mut px[6..8], b, little);
                } else {
                    write_u16(&mut px[0..2], r, little);
                    write_u16(&mut px[2..4], g, little);
                    write_u16(&mut px[4..6], b, little);
                    write_u16(&mut px[6..8], a, little);
                }
            }
            (ColorSpaceModel::Rgb, 32, true) => {
                let little = order == BITMAP_BYTE_ORDER_32_LITTLE;
                let first = matches!(alpha, ALPHA_PREMULTIPLIED_FIRST | ALPHA_NONE_SKIP_FIRST);
                if first {
                    write_f32(&mut px[0..4], color.a as f32, little);
                    write_f32(&mut px[4..8], color.r as f32, little);
                    write_f32(&mut px[8..12], color.g as f32, little);
                    write_f32(&mut px[12..16], color.b as f32, little);
                } else {
                    write_f32(&mut px[0..4], color.r as f32, little);
                    write_f32(&mut px[4..8], color.g as f32, little);
                    write_f32(&mut px[8..12], color.b as f32, little);
                    write_f32(&mut px[12..16], color.a as f32, little);
                }
            }
            (ColorSpaceModel::Cmyk, 8, false) => {
                let r = clamp01(color.r);
                let g = clamp01(color.g);
                let b = clamp01(color.b);
                let k = 1.0 - r.max(g).max(b);
                let denom = 1.0 - k;
                let (c, m, y) = if denom <= 1e-12 {
                    (0.0, 0.0, 0.0)
                } else {
                    ((1.0 - r - k) / denom, (1.0 - g - k) / denom, (1.0 - b - k) / denom)
                };
                px[0] = to_u8(c);
                px[1] = to_u8(m);
                px[2] = to_u8(y);
                px[3] = to_u8(k);
            }
            _ => {}
        }
    }
}

fn rgb_to_gray_premul(c: Rgba) -> f64 {
    if c.a <= 1e-12 {
        return 0.0;
    }
    let g = rgb_to_gray(c.r / c.a, c.g / c.a, c.b / c.a);
    g * c.a
}

fn read_gray_alpha(g: f64, a: f64, alpha: u32) -> Rgba {
    if matches!(alpha, ALPHA_LAST | ALPHA_FIRST) {
        Rgba::new(g * a, g * a, g * a, a)
    } else if matches!(alpha, ALPHA_NONE | ALPHA_NONE_SKIP_LAST | ALPHA_NONE_SKIP_FIRST) {
        Rgba::new(g, g, g, 1.0)
    } else {
        Rgba::new(g, g, g, a)
    }
}

fn unpack_rgba8(px: &[u8], alpha: u32, order: u32) -> (u8, u8, u8, u8) {
    let little = order == BITMAP_BYTE_ORDER_32_LITTLE;
    let first = matches!(alpha, ALPHA_PREMULTIPLIED_FIRST | ALPHA_FIRST | ALPHA_NONE_SKIP_FIRST);
    match (first, little) {
        (false, false) => (px[0], px[1], px[2], px[3]), // RGBA
        (true, false) => (px[1], px[2], px[3], px[0]),  // ARGB
        (true, true) => (px[2], px[1], px[0], px[3]),   // BGRA
        (false, true) => (px[3], px[2], px[1], px[0]),  // ABGR
    }
}

fn pack_rgba8(px: &mut [u8], r: u8, g: u8, b: u8, a: u8, alpha: u32, order: u32) {
    let little = order == BITMAP_BYTE_ORDER_32_LITTLE;
    let first = matches!(alpha, ALPHA_PREMULTIPLIED_FIRST | ALPHA_NONE_SKIP_FIRST);
    match (first, little) {
        (false, false) => {
            px[0] = r;
            px[1] = g;
            px[2] = b;
            px[3] = a;
        }
        (true, false) => {
            px[0] = a;
            px[1] = r;
            px[2] = g;
            px[3] = b;
        }
        (true, true) => {
            px[0] = b;
            px[1] = g;
            px[2] = r;
            px[3] = a;
        }
        (false, true) => {
            px[0] = a;
            px[1] = b;
            px[2] = g;
            px[3] = r;
        }
    }
}

fn unpack_f64_quad(w: [f64; 4], alpha: u32) -> Rgba {
    let first = matches!(alpha, ALPHA_PREMULTIPLIED_FIRST | ALPHA_FIRST | ALPHA_NONE_SKIP_FIRST);
    let (r, g, b, a) = if first { (w[1], w[2], w[3], w[0]) } else { (w[0], w[1], w[2], w[3]) };
    if matches!(alpha, ALPHA_LAST | ALPHA_FIRST) {
        Rgba::new(r * a, g * a, b * a, a)
    } else if matches!(alpha, ALPHA_NONE | ALPHA_NONE_SKIP_LAST | ALPHA_NONE_SKIP_FIRST) {
        Rgba::new(r, g, b, 1.0)
    } else {
        Rgba::new(r, g, b, a)
    }
}

#[inline]
fn read_u16(b: &[u8], little: bool) -> u16 {
    if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) }
}

#[inline]
fn write_u16(b: &mut [u8], v: u16, little: bool) {
    let bytes = if little { v.to_le_bytes() } else { v.to_be_bytes() };
    b[0] = bytes[0];
    b[1] = bytes[1];
}

#[inline]
fn read_f32(b: &[u8], little: bool) -> f32 {
    let arr = [b[0], b[1], b[2], b[3]];
    f32::from_bits(if little { u32::from_le_bytes(arr) } else { u32::from_be_bytes(arr) })
}

#[inline]
fn write_f32(b: &mut [u8], v: f32, little: bool) {
    let bytes = if little { v.to_bits().to_le_bytes() } else { v.to_bits().to_be_bytes() };
    b[..4].copy_from_slice(&bytes);
}

/// Convert IEEE 754 binary64 to binary16 (round to nearest, ties to even).
pub fn f64_to_f16(v: f64) -> u16 {
    let f = v as f32;
    let bits = f.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mant = bits & 0x007f_ffff;
    if exp <= 0 {
        if exp < -10 {
            return sign;
        }
        let m = (mant | 0x0080_0000) >> (1 - exp);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    if exp >= 31 {
        return sign | 0x7c00 | if mant != 0 { 0x0200 } else { 0 };
    }
    sign | ((exp as u16) << 10) | ((mant + 0x1000) >> 13) as u16
}

/// Convert IEEE 754 binary16 to binary64.
pub fn f16_to_f64(h: u16) -> f64 {
    let sign = u32::from((h >> 15) & 1) << 31;
    let exp = u32::from((h >> 10) & 0x1f);
    let mant = u32::from(h & 0x03ff);
    let bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e = -14i32;
            while m & 0x0400 == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03ff;
            sign | (((e + 127) as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | 0x7f80_0000 | (mant << 13)
    } else {
        sign | ((exp + 112) << 23) | (mant << 13)
    };
    f64::from(f32::from_bits(bits))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn pixel_formats_match_spec_bytes() {
        let c = Rgba::new(1.0, 0.5, 0.25, 0.5).premultiply();
        let cases = [
            (ALPHA_PREMULTIPLIED_LAST, 8, 4, vec![0x80, 0x40, 0x20, 0x80]),
            (ALPHA_PREMULTIPLIED_FIRST, 8, 4, vec![0x80, 0x80, 0x40, 0x20]),
            (ALPHA_PREMULTIPLIED_FIRST | BITMAP_BYTE_ORDER_32_LITTLE, 8, 4, vec![0x20, 0x40, 0x80, 0x80]),
            (ALPHA_PREMULTIPLIED_LAST | BITMAP_BYTE_ORDER_32_LITTLE, 8, 4, vec![0x80, 0x20, 0x40, 0x80]),
            (ALPHA_NONE_SKIP_LAST, 8, 4, vec![0x80, 0x40, 0x20, 0x80]),
            (ALPHA_NONE_SKIP_FIRST, 8, 4, vec![0x80, 0x80, 0x40, 0x20]),
            (ALPHA_PREMULTIPLIED_LAST, 16, 8, vec![0x80, 0x00, 0x40, 0x00, 0x20, 0x00, 0x80, 0x00]),
            (
                ALPHA_PREMULTIPLIED_LAST | BITMAP_FLOAT_COMPONENTS,
                32,
                16,
                vec![0x3f, 0x00, 0x00, 0x00, 0x3e, 0x80, 0x00, 0x00, 0x3e, 0x00, 0x00, 0x00, 0x3f, 0x00, 0x00, 0x00],
            ),
            (
                ALPHA_PREMULTIPLIED_LAST | BITMAP_FLOAT_COMPONENTS | BITMAP_BYTE_ORDER_16_LITTLE,
                16,
                8,
                vec![0x00, 0x38, 0x00, 0x34, 0x00, 0x30, 0x00, 0x38],
            ),
        ];
        for (info, bpc, bpr, want) in cases {
            let fmt = PixelFormat::validate_bitmap_context(1, 1, bpc, bpr, Some(ColorSpaceKind::SRgb), info).unwrap();
            let mut buf = vec![0u8; bpr];
            fmt.write_pixel(&mut buf, 0, c);
            assert_eq!(buf, want, "info=0x{info:x} bpc={bpc}");
        }

        // Alpha-only format accepts NULL colour space.
        let alpha_fmt = PixelFormat::validate_bitmap_context(1, 1, 8, 1, None, ALPHA_ONLY).unwrap();
        let mut abuf = [0u8; 1];
        alpha_fmt.write_pixel(&mut abuf, 0, c);
        assert_eq!(abuf, [0x80]);

        // Rejected formats.
        assert!(PixelFormat::validate_bitmap_context(1, 1, 8, 4, Some(ColorSpaceKind::SRgb), ALPHA_LAST).is_none());
        assert!(PixelFormat::validate_bitmap_context(1, 1, 8, 4, Some(ColorSpaceKind::SRgb), ALPHA_NONE).is_none());
        assert!(
            PixelFormat::validate_bitmap_context(1, 1, 4, 2, Some(ColorSpaceKind::SRgb), ALPHA_PREMULTIPLIED_LAST)
                .is_none()
        );
        assert!(
            PixelFormat::validate_bitmap_context(2, 1, 8, 7, Some(ColorSpaceKind::SRgb), ALPHA_PREMULTIPLIED_LAST)
                .is_none()
        );
        assert!(
            PixelFormat::validate_bitmap_context(0, 1, 8, 4, Some(ColorSpaceKind::SRgb), ALPHA_PREMULTIPLIED_LAST)
                .is_none()
        );
        assert!(PixelFormat::validate_bitmap_context(1, 1, 8, 4, None, ALPHA_PREMULTIPLIED_LAST).is_none());
        assert!(PixelFormat::validate_bitmap_context(1, 1, 8, 1, Some(ColorSpaceKind::SRgb), ALPHA_ONLY).is_none());
    }
}
