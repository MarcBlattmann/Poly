//! Glyph bitmaps: an outline scaled to a pixel size, shifted by a
//! subpixel offset and rasterised, in grey or (hinting-free) LCD mode.

use crate::font::{Font, GlyphId, OutlineFormat};
use crate::glyf;
use crate::math::{ceil, floor};
use crate::path::{Bounds, Point};
use crate::raster::RasterBuf;
use alloc::vec;
use alloc::vec::Vec;

/// How a glyph is rendered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RenderMode {
    /// One coverage byte per pixel.
    #[default]
    Gray,
    /// Three coverage bytes per pixel, for the red, green and blue
    /// subpixels of an LCD with horizontal RGB stripes: the outline is
    /// rasterised at three times the horizontal resolution and filtered
    /// with a 5-tap triangle filter (1 2 3 2 1)/9 against colour fringes.
    Lcd,
}

impl RenderMode {
    /// Bytes per pixel.
    pub fn channels(self) -> usize {
        match self {
            RenderMode::Gray => 1,
            RenderMode::Lcd => 3,
        }
    }
}

/// A rendered glyph.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    /// Where the bitmap's left column is, in pixels right of the pen
    /// position (the glyph origin, before the subpixel offset).
    pub left: i32,
    /// Where the bitmap's top row is, in pixels below the baseline
    /// (negative: above it).
    pub top: i32,
    pub mode: RenderMode,
    /// Rows top to bottom, `width * mode.channels()` bytes each.
    pub data: Vec<u8>,
}

impl Bitmap {
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// The coverage at a pixel (the channel average in LCD mode).
    pub fn coverage(&self, x: u32, y: u32) -> u8 {
        if x >= self.width || y >= self.height {
            return 0;
        }
        let ch = self.mode.channels();
        let at = (y as usize * self.width as usize + x as usize) * ch;
        let sum: u32 = self.data[at..at + ch].iter().map(|&v| u32::from(v)).sum();
        (sum / ch as u32) as u8
    }
}

/// The largest pixel size rendered, and the largest bitmap side, so that
/// a bad request cannot allocate without bound.
pub const MAX_SIZE_PX: f32 = 2048.0;
const MAX_SIDE: f32 = 4096.0;
/// Stack-allocated accumulation buffer size (8 KiB on stack; covers up to
/// ~42×42 grayscale or ~18×36 LCD glyphs without heap allocation).
const STACK_ACC: usize = 2048;

/// Render `glyph` at `size_px` pixels per em, its origin shifted right by
/// `dx` pixels (a subpixel offset, `0.0 <= dx < 1.0`, for positioning
/// between pixels). A glyph without an outline gives an empty bitmap.
pub fn render_glyph(font: &Font<'_>, glyph: GlyphId, size_px: f32, dx: f32, mode: RenderMode) -> Bitmap {
    render_glyph_scaled(font, glyph, size_px, size_px, dx, mode)
}

#[inline]
fn rasterize_with_buf(w: usize, h: usize, mode: RenderMode, draw: impl FnOnce(&mut RasterBuf<'_>)) -> Vec<u8> {
    let rw = match mode {
        RenderMode::Gray => w,
        RenderMode::Lcd => w * 3,
    };
    let need = (rw + 2) * h;
    if need <= STACK_ACC {
        let mut stack = [0.0f32; STACK_ACC];
        let mut rb = RasterBuf::new(rw, h, &mut stack[..need]);
        draw(&mut rb);
        match mode {
            RenderMode::Gray => rb.coverage_u8(),
            RenderMode::Lcd => rb.coverage_lcd(w, h),
        }
    } else {
        let mut heap = vec![0.0f32; need];
        let mut rb = RasterBuf::new(rw, h, &mut heap);
        draw(&mut rb);
        match mode {
            RenderMode::Gray => rb.coverage_u8(),
            RenderMode::Lcd => rb.coverage_lcd(w, h),
        }
    }
}

#[inline]
fn contour_bounds(pts: &[(f32, f32, bool)], ends: &[usize]) -> Option<Bounds> {
    let mut b = Bounds::default();
    let mut first = true;
    let mut start = 0;
    for &end in ends {
        if end < start || end >= pts.len() {
            break;
        }
        let contour = &pts[start..=end];
        start = end + 1;
        if contour.len() < 2 {
            continue;
        }
        for &(x, y, _) in contour {
            if first {
                b = Bounds { x_min: x, y_min: y, x_max: x, y_max: y };
                first = false;
            } else {
                b.x_min = b.x_min.min(x);
                b.y_min = b.y_min.min(y);
                b.x_max = b.x_max.max(x);
                b.y_max = b.y_max.max(y);
            }
        }
    }
    (!first).then_some(b)
}

/// [`render_glyph`] with different horizontal and vertical sizes (pixels
/// per em): a caller that hints by fitting the x-height to whole pixels
/// scales the outline vertically by a little more or less than
/// horizontally, keeping the advances.
pub fn render_glyph_scaled(
    font: &Font<'_>,
    glyph: GlyphId,
    size_x: f32,
    size_y: f32,
    dx: f32,
    mode: RenderMode,
) -> Bitmap {
    let empty = Bitmap { mode, ..Bitmap::default() };
    let ok = |s: f32| s > 0.0 && s <= MAX_SIZE_PX;
    if !(ok(size_x) && ok(size_y)) || !dx.is_finite() {
        return empty;
    }
    let upem = f32::from(font.units_per_em());
    let (sx, sy) = (size_x / upem, size_y / upem);
    let pad = if mode == RenderMode::Lcd { 1.0 } else { 0.0 };

    // Fast zero-allocation decode + rasterize path for simple TrueType glyphs.
    if font.outline_format() == OutlineFormat::TrueType
        && glyph.0 < font.num_glyphs()
        && let Ok(opt_bm) = glyf::with_simple_points(font, glyph, |pts, ends| {
            let Some(b) = contour_bounds(pts, ends) else { return empty.clone() };
            let left = floor(b.x_min * sx + dx) - pad;
            let right = ceil(b.x_max * sx + dx) + pad;
            let top = floor(-b.y_max * sy);
            let bottom = ceil(-b.y_min * sy);
            let (w, h) = (right - left, bottom - top);
            if !(w > 0.0 && h > 0.0 && w <= MAX_SIDE && h <= MAX_SIDE) {
                return empty.clone();
            }
            let (w, h) = (w as usize, h as usize);
            let ox = dx - left;
            let data = match mode {
                RenderMode::Gray => rasterize_with_buf(w, h, mode, |rb| {
                    glyf::rasterize_contours(pts, ends, rb, |p| Point::new(p.x * sx + ox, -p.y * sy - top));
                }),
                RenderMode::Lcd => rasterize_with_buf(w, h, mode, |rb| {
                    glyf::rasterize_contours(pts, ends, rb, |p| Point::new((p.x * sx + ox) * 3.0, -p.y * sy - top));
                }),
            };
            Bitmap { width: w as u32, height: h as u32, left: left as i32, top: top as i32, mode, data }
        })
    {
        return opt_bm.unwrap_or(empty);
    }

    let Some(path) = font.outline(glyph) else { return empty };
    let Some(b) = path.bounds() else { return empty };
    let left = floor(b.x_min * sx + dx) - pad;
    let right = ceil(b.x_max * sx + dx) + pad;
    let top = floor(-b.y_max * sy);
    let bottom = ceil(-b.y_min * sy);
    let (w, h) = (right - left, bottom - top);
    if !(w > 0.0 && h > 0.0 && w <= MAX_SIDE && h <= MAX_SIDE) {
        return empty;
    }
    let (w, h) = (w as usize, h as usize);
    let ox = dx - left;
    let data = match mode {
        RenderMode::Gray => rasterize_with_buf(w, h, mode, |rb| {
            rb.path(&path, |p| Point::new(p.x * sx + ox, -p.y * sy - top));
        }),
        RenderMode::Lcd => rasterize_with_buf(w, h, mode, |rb| {
            rb.path(&path, |p| Point::new((p.x * sx + ox) * 3.0, -p.y * sy - top));
        }),
    };
    Bitmap { width: w as u32, height: h as u32, left: left as i32, top: top as i32, mode, data }
}

/// A coverage image to draw glyphs into: one byte per pixel (grey) or
/// three (LCD).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub mode: RenderMode,
    pub data: Vec<u8>,
}

impl Image {
    /// A blank image. Sides are capped at 16384 pixels.
    pub fn new(width: u32, height: u32, mode: RenderMode) -> Image {
        let (width, height) = (width.min(16384), height.min(16384));
        Image { width, height, mode, data: vec![0; width as usize * height as usize * mode.channels()] }
    }

    /// Add a glyph's coverage with its pen position at `(x, y)` (the
    /// baseline), saturating; clipped to the image. A grey glyph in an LCD
    /// image covers all three subpixels; an LCD glyph in a grey image
    /// adds its channel average.
    pub fn draw(&mut self, glyph: &Bitmap, x: i32, y: i32) {
        if glyph.width == 0 || glyph.height == 0 || self.width == 0 || self.height == 0 {
            return;
        }
        let dst_x0 = x.saturating_add(glyph.left);
        let dst_y0 = y.saturating_add(glyph.top);
        let gw = glyph.width as i32;
        let gh = glyph.height as i32;
        let iw = self.width as i32;
        let ih = self.height as i32;

        let gx_start = dst_x0.saturating_neg().max(0);
        let gy_start = dst_y0.saturating_neg().max(0);
        let gx_end = gw.min(iw.saturating_sub(dst_x0));
        let gy_end = gh.min(ih.saturating_sub(dst_y0));
        if gx_start >= gx_end || gy_start >= gy_end {
            return;
        }

        let span = (gx_end - gx_start) as usize;
        let g_stride = glyph.width as usize;
        let i_stride = self.width as usize;
        let ix0 = (dst_x0 + gx_start) as usize;
        let gx0 = gx_start as usize;

        match (glyph.mode, self.mode) {
            (RenderMode::Gray, RenderMode::Gray) => {
                for gy in gy_start..gy_end {
                    let s_off = gy as usize * g_stride + gx0;
                    let d_off = (dst_y0 + gy) as usize * i_stride + ix0;
                    let src = &glyph.data[s_off..s_off + span];
                    let dst = &mut self.data[d_off..d_off + span];
                    for (d, &s) in dst.iter_mut().zip(src) {
                        *d = d.saturating_add(s);
                    }
                }
            }
            (RenderMode::Lcd, RenderMode::Lcd) => {
                let bytes = span * 3;
                for gy in gy_start..gy_end {
                    let s_off = (gy as usize * g_stride + gx0) * 3;
                    let d_off = ((dst_y0 + gy) as usize * i_stride + ix0) * 3;
                    let src = &glyph.data[s_off..s_off + bytes];
                    let dst = &mut self.data[d_off..d_off + bytes];
                    for (d, &s) in dst.iter_mut().zip(src) {
                        *d = d.saturating_add(s);
                    }
                }
            }
            (RenderMode::Gray, RenderMode::Lcd) => {
                for gy in gy_start..gy_end {
                    let s_off = gy as usize * g_stride + gx0;
                    let d_off = ((dst_y0 + gy) as usize * i_stride + ix0) * 3;
                    let src = &glyph.data[s_off..s_off + span];
                    let dst = &mut self.data[d_off..d_off + span * 3];
                    for (d, &s) in dst.chunks_exact_mut(3).zip(src) {
                        d[0] = d[0].saturating_add(s);
                        d[1] = d[1].saturating_add(s);
                        d[2] = d[2].saturating_add(s);
                    }
                }
            }
            (RenderMode::Lcd, RenderMode::Gray) => {
                for gy in gy_start..gy_end {
                    let s_off = (gy as usize * g_stride + gx0) * 3;
                    let d_off = (dst_y0 + gy) as usize * i_stride + ix0;
                    let src = &glyph.data[s_off..s_off + span * 3];
                    let dst = &mut self.data[d_off..d_off + span];
                    for (d, s) in dst.iter_mut().zip(src.chunks_exact(3)) {
                        let avg = ((u32::from(s[0]) + u32::from(s[1]) + u32::from(s[2])) / 3) as u8;
                        *d = d.saturating_add(avg);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testfont;

    #[test]
    fn a_taller_vertical_size_stretches_only_vertically() {
        let data = testfont::build();
        let font = Font::parse(&data).unwrap();
        let even = render_glyph(&font, GlyphId(1), 20.0, 0.0, RenderMode::Gray);
        let tall = render_glyph_scaled(&font, GlyphId(1), 20.0, 30.0, 0.0, RenderMode::Gray);
        assert_eq!(tall.width, even.width);
        assert!(tall.height > even.height);
        assert!(render_glyph_scaled(&font, GlyphId(1), 20.0, 0.0, 0.0, RenderMode::Gray).is_empty());
    }

    #[test]
    fn bitmaps_are_placed_around_the_origin() {
        let data = testfont::build();
        let font = Font::parse(&data).unwrap();
        // 'A' spans x 50..550, y 0..700 of 1000 units: at 20 px that is
        // x 1..11, y -14..0.
        let a = render_glyph(&font, GlyphId(1), 20.0, 0.0, RenderMode::Gray);
        assert_eq!((a.left, a.top, a.width, a.height), (1, -14, 10, 14));
        assert_eq!(a.data.len(), 140);
        // The bottom row's ends are inside the triangle's feet.
        assert!(a.coverage(0, 13) > 100);
        assert!(a.coverage(9, 13) > 100);
        assert_eq!(a.coverage(0, 0), 0);
        // A half-pixel shift moves the box.
        let s = render_glyph(&font, GlyphId(1), 20.0, 0.5, RenderMode::Gray);
        assert_eq!((s.left, s.width), (1, 11));
        assert_ne!(s.data, a.data);
        // LCD: a pixel of padding each side, three bytes per pixel.
        let l = render_glyph(&font, GlyphId(1), 20.0, 0.0, RenderMode::Lcd);
        assert_eq!((l.left, l.width, l.height), (0, 12, 14));
        assert_eq!(l.data.len(), 12 * 14 * 3);
        // Nothing to draw, or nonsense sizes: empty.
        assert!(render_glyph(&font, GlyphId(4), 20.0, 0.0, RenderMode::Gray).is_empty());
        assert!(render_glyph(&font, GlyphId(1), 0.0, 0.0, RenderMode::Gray).is_empty());
        assert!(render_glyph(&font, GlyphId(1), f32::NAN, 0.0, RenderMode::Gray).is_empty());
        assert!(render_glyph(&font, GlyphId(1), 1e9, 0.0, RenderMode::Gray).is_empty());
    }

    #[test]
    fn coverage_matches_the_outline_area() {
        let data = testfont::build();
        let font = Font::parse(&data).unwrap();
        // 'A' is a triangle (base 500, height 700) less a hole (base 200,
        // height 300): 145000 square units; at 100 px per 1000 units that
        // is 1450 pixels of coverage.
        let a = render_glyph(&font, GlyphId(1), 100.0, 0.0, RenderMode::Gray);
        let area: f32 = a.data.iter().map(|&v| f32::from(v) / 255.0).sum();
        assert!((area - 1450.0).abs() < 2.0, "{area}");
        // The LCD filter keeps the total (its padding holds the spread).
        let l = render_glyph(&font, GlyphId(1), 100.0, 0.0, RenderMode::Lcd);
        let area: f32 = l.data.iter().map(|&v| f32::from(v) / 255.0).sum::<f32>() / 3.0;
        assert!((area - 1450.0).abs() < 3.0, "{area}");
    }

    #[test]
    fn images_add_glyphs_and_clip() {
        let g = Bitmap { width: 2, height: 1, left: 0, top: -1, mode: RenderMode::Gray, data: alloc::vec![200, 100] };
        let mut img = Image::new(3, 2, RenderMode::Gray);
        img.draw(&g, 0, 1);
        img.draw(&g, 1, 1);
        assert_eq!(img.data, [200, 255, 100, 0, 0, 0]);
        img.draw(&g, -5, 1);
        img.draw(&g, 2, 10);
        assert_eq!(img.data, [200, 255, 100, 0, 0, 0]);
        let mut rgb = Image::new(1, 1, RenderMode::Lcd);
        rgb.draw(&g, 0, 1);
        assert_eq!(rgb.data, [200, 200, 200]);
    }

    #[test]
    fn fast_simple_glyph_path_matches_outline_rasterizer() {
        let data = testfont::build();
        let font = Font::parse(&data).unwrap();
        for gid in [GlyphId(1), GlyphId(2), GlyphId(3)] {
            for mode in [RenderMode::Gray, RenderMode::Lcd] {
                for &dx in &[0.0f32, 0.25, 0.5, 0.75] {
                    let fast = render_glyph(&font, gid, 24.0, dx, mode);
                    let path = font.outline(gid).unwrap();
                    let b = path.bounds().unwrap();
                    let s = 24.0 / f32::from(font.units_per_em());
                    let pad = if mode == RenderMode::Lcd { 1.0 } else { 0.0 };
                    let left = floor(b.x_min * s + dx) - pad;
                    let right = ceil(b.x_max * s + dx) + pad;
                    let top = floor(-b.y_max * s);
                    let bottom = ceil(-b.y_min * s);
                    let (w, h) = ((right - left) as usize, (bottom - top) as usize);
                    assert_eq!((fast.width as usize, fast.height as usize), (w, h));
                    assert_eq!((fast.left, fast.top), (left as i32, top as i32));
                    let ox = dx - left;
                    let ref_data = match mode {
                        RenderMode::Gray => {
                            let mut r = crate::raster::Rasterizer::new(w, h);
                            r.path(&path, |p| Point::new(p.x * s + ox, -p.y * s - top));
                            r.coverage()
                        }
                        RenderMode::Lcd => {
                            let mut acc = vec![0.0f32; (w * 3 + 2) * h];
                            let mut rb = RasterBuf::new(w * 3, h, &mut acc);
                            rb.path(&path, |p| Point::new((p.x * s + ox) * 3.0, -p.y * s - top));
                            rb.coverage_lcd(w, h)
                        }
                    };
                    assert_eq!(fast.data, ref_data, "mismatch for {gid:?} {mode:?} dx={dx}");
                }
            }
        }
    }
}
