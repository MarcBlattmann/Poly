//! High-level `CTFont`, `CTRun`, and `CTLine` layout and BGRA8 rasterization
//! helpers built on [`poly_font`] and [`poly_cg`].
//!
//! When backed by real sfnt font bytes ([`CtFont`]), lines shape glyphs via
//! [`crate::shape_run`] (with kerning and combining marks) and rasterize real
//! anti-aliased glyph outlines via [`poly_font::render_glyph`]. When no sfnt
//! font bytes are supplied (e.g. headless environments before system fonts are
//! loaded), [`CtLine`] falls back to a compact clean-room 5×7 ASCII glyph set
//! so control labels and menu titles still have measured advances and crisp
//! rasterized pixels.

use crate::{ScaledMetrics, ShapedRun, copy_family_name, path_for_glyph, scaled_metrics, shape_run};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use poly_cg::color::{clamp01, floor_f64, to_u8};
use poly_cg::{AffineTransform, Image, Path, Point, Rgba, Size};
use poly_font::{Bitmap, Font, GlyphId, RenderMode, render_glyph};

/// Owned, cloneable CoreText font handle wrapping validated sfnt bytes.
#[derive(Clone, Debug)]
pub struct CtFont {
    data: Arc<[u8]>,
    size: f64,
    metrics: ScaledMetrics,
}

impl CtFont {
    /// Create a [`CtFont`] from owned TrueType/OpenType bytes at `size` points.
    pub fn from_bytes(data: Vec<u8>, size: f64) -> Option<Self> {
        Self::from_arc(Arc::from(data), size)
    }

    /// Create a [`CtFont`] by copying borrowed TrueType/OpenType bytes.
    pub fn from_slice(data: &[u8], size: f64) -> Option<Self> {
        Self::from_arc(Arc::from(data), size)
    }

    /// Create a [`CtFont`] from shared immutable TrueType/OpenType bytes.
    pub fn from_arc(data: Arc<[u8]>, size: f64) -> Option<Self> {
        let pt_size = sanitize_size(size);
        let metrics = scaled_metrics(&data, pt_size)?;
        Some(Self { data, size: pt_size, metrics })
    }

    /// Return a clone of this font resized to `size` points without copying font bytes.
    pub fn with_size(&self, size: f64) -> Option<Self> {
        Self::from_arc(Arc::clone(&self.data), size)
    }

    #[inline]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    #[inline]
    pub fn size(&self) -> f64 {
        self.size
    }

    #[inline]
    pub fn metrics(&self) -> ScaledMetrics {
        self.metrics
    }

    pub fn family_name(&self) -> Option<String> {
        copy_family_name(&self.data)
    }

    pub fn glyph_path(&self, glyph: u16, matrix: Option<AffineTransform>) -> Option<Path> {
        path_for_glyph(&self.data, self.size, glyph, matrix)
    }

    pub fn shape_utf16(&self, text: &[u16]) -> CtRun {
        let shaped = shape_run(&self.data, self.size, text, 0);
        CtRun { shaped, font_size: self.size, fallback_chars: None }
    }

    pub fn shape_str(&self, text: &str) -> CtRun {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        self.shape_utf16(&utf16)
    }

    /// Rasterize a single glyph ID at this font's point size using
    /// [`poly_font::render_glyph`] exact signed-area coverage.
    pub fn render_glyph_bitmap(&self, glyph: u16, dx: f32) -> Option<Bitmap> {
        let parsed = Font::parse(&self.data).ok()?;
        Some(render_glyph(&parsed, GlyphId(glyph), self.size as f32, dx, RenderMode::Gray))
    }
}

/// A single positioned glyph run inside a [`CtLine`].
#[derive(Clone, Debug, PartialEq)]
pub struct CtRun {
    shaped: ShapedRun,
    font_size: f64,
    fallback_chars: Option<Vec<char>>,
}

impl CtRun {
    /// Construct a [`CtRun`] from a pre-shaped sfnt run.
    pub fn from_shaped(shaped: ShapedRun, font_size: f64) -> Self {
        Self { shaped, font_size: sanitize_size(font_size), fallback_chars: None }
    }

    #[inline]
    pub fn is_fallback(&self) -> bool {
        self.fallback_chars.is_some()
    }

    #[inline]
    pub fn font_size(&self) -> f64 {
        self.font_size
    }

    #[inline]
    pub fn shaped(&self) -> &ShapedRun {
        &self.shaped
    }

    #[inline]
    pub fn glyph_count(&self) -> usize {
        self.shaped.glyphs.len()
    }

    #[inline]
    pub fn glyphs(&self) -> &[u16] {
        &self.shaped.glyphs
    }

    #[inline]
    pub fn positions(&self) -> &[Point] {
        &self.shaped.positions
    }

    #[inline]
    pub fn advances(&self) -> &[Size] {
        &self.shaped.advances
    }

    #[inline]
    pub fn string_indices(&self) -> &[usize] {
        &self.shaped.string_indices
    }

    #[inline]
    pub fn width(&self) -> f64 {
        self.shaped.width
    }

    #[inline]
    pub fn ascent(&self) -> f64 {
        self.shaped.ascent
    }

    #[inline]
    pub fn descent(&self) -> f64 {
        self.shaped.descent
    }

    #[inline]
    pub fn leading(&self) -> f64 {
        self.shaped.leading
    }

    #[inline]
    pub fn trailing_whitespace(&self) -> f64 {
        self.shaped.trailing_whitespace
    }

    /// `(width, ascent, descent, leading)` matching `CTRunGetTypographicBounds`.
    #[inline]
    pub fn typographic_bounds(&self) -> (f64, f64, f64, f64) {
        (self.shaped.width, self.shaped.ascent, self.shaped.descent, self.shaped.leading)
    }
}

/// A laid-out single line of text (`CTLine`) composed of one or more [`CtRun`]s.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CtLine {
    runs: Vec<CtRun>,
    width: f64,
    ascent: f64,
    descent: f64,
    leading: f64,
    trailing_whitespace: f64,
}

impl CtLine {
    /// Lay out UTF-8 `text` using `font` when available, or the clean-room
    /// 5×7 fallback font at `fallback_size` points when `font` is `None`.
    pub fn from_str(text: &str, font: Option<&CtFont>, fallback_size: f64) -> Self {
        let run = match font {
            Some(f) => f.shape_str(text),
            None => shape_fallback_str(text, fallback_size),
        };
        Self::from_runs(vec![run])
    }

    /// Lay out UTF-8 `text` using a concrete sfnt [`CtFont`].
    pub fn from_font_str(font: &CtFont, text: &str) -> Self {
        Self::from_str(text, Some(font), font.size())
    }

    /// Lay out UTF-16 `text` using `font` when available, or fallback metrics.
    pub fn from_utf16(text: &[u16], font: Option<&CtFont>, fallback_size: f64) -> Self {
        let run = match font {
            Some(f) => f.shape_utf16(text),
            None => {
                let s = String::from_utf16_lossy(text);
                shape_fallback_str(&s, fallback_size)
            }
        };
        Self::from_runs(vec![run])
    }

    /// Construct a [`CtLine`] from shaped runs, computing aggregate typographic bounds.
    pub fn from_runs(runs: Vec<CtRun>) -> Self {
        let mut width = 0.0;
        let mut ascent = 0.0_f64;
        let mut descent = 0.0_f64;
        let mut leading = 0.0_f64;
        let mut trailing_whitespace = 0.0;
        for r in &runs {
            width += r.width();
            ascent = ascent.max(r.ascent());
            descent = descent.max(r.descent());
            leading = leading.max(r.leading());
        }
        if let Some(last) = runs.last() {
            trailing_whitespace = last.trailing_whitespace();
        }
        Self { runs, width, ascent, descent, leading, trailing_whitespace }
    }

    #[inline]
    pub fn runs(&self) -> &[CtRun] {
        &self.runs
    }

    #[inline]
    pub fn width(&self) -> f64 {
        self.width
    }

    #[inline]
    pub fn ascent(&self) -> f64 {
        self.ascent
    }

    #[inline]
    pub fn descent(&self) -> f64 {
        self.descent
    }

    #[inline]
    pub fn leading(&self) -> f64 {
        self.leading
    }

    #[inline]
    pub fn trailing_whitespace_width(&self) -> f64 {
        self.trailing_whitespace
    }

    /// `(width, ascent, descent, leading)` matching `CTLineGetTypographicBounds`.
    #[inline]
    pub fn typographic_bounds(&self) -> (f64, f64, f64, f64) {
        (self.width, self.ascent, self.descent, self.leading)
    }

    /// Rasterize this line into a tightly packed premultiplied BGRA8 `u32`
    /// framebuffer (`u32::from_le_bytes([b, g, r, a])`) with text origin at
    /// `(origin_x, baseline_y)` in top-down pixel coordinates.
    ///
    /// Returns the number of pixels touched with non-zero glyph coverage.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_into_bgra8(
        &self,
        font: Option<&CtFont>,
        dst: &mut [u32],
        fb_width: usize,
        fb_height: usize,
        origin_x: f64,
        baseline_y: f64,
        color: Rgba,
    ) -> usize {
        if fb_width == 0 || fb_height == 0 || dst.len() < fb_width.saturating_mul(fb_height) {
            return 0;
        }
        let straight = color.clamp01();
        if straight.a <= 0.0 {
            return 0;
        }
        let mut pen_x = origin_x;
        let mut painted = 0usize;

        for run in &self.runs {
            if let Some(chars) = &run.fallback_chars {
                painted += draw_fallback_run(run, chars, dst, fb_width, fb_height, pen_x, baseline_y, straight);
            } else if let Some(ct_font) = font
                && let Ok(parsed) = Font::parse(ct_font.data())
            {
                let size_px = run.font_size as f32;
                for (&gid, &pos) in run.shaped.glyphs.iter().zip(run.shaped.positions.iter()) {
                    let gx = pen_x + pos.x;
                    let gy = baseline_y - pos.y;
                    let ix = floor_f64(gx);
                    let dx = (gx - ix).clamp(0.0, 0.9999) as f32;
                    let bmp = render_glyph(&parsed, GlyphId(gid), size_px, dx, RenderMode::Gray);
                    if bmp.is_empty() {
                        continue;
                    }
                    let start_x = ix as i32 + bmp.left;
                    let start_y = floor_f64(gy) as i32 + bmp.top;
                    painted += blit_gray_bitmap(&bmp, dst, fb_width, fb_height, start_x, start_y, straight);
                }
            }
            pen_x += run.width();
        }
        painted
    }

    /// Render this line into a new premultiplied BGRA8 [`poly_cg::Image`] of
    /// size `(width, height)` with text origin at `(origin_x, baseline_y)`.
    pub fn render_to_image(
        &self,
        font: Option<&CtFont>,
        width: usize,
        height: usize,
        origin_x: f64,
        baseline_y: f64,
        color: Rgba,
    ) -> Option<Image> {
        if width == 0 || height == 0 {
            return None;
        }
        let total = width.checked_mul(height)?;
        let mut pixels = vec![0u32; total];
        self.draw_into_bgra8(font, &mut pixels, width, height, origin_x, baseline_y, color);
        let bpr = width.checked_mul(4)?;
        let mut bytes = Vec::with_capacity(bpr.checked_mul(height)?);
        for px in pixels {
            bytes.extend_from_slice(&px.to_le_bytes());
        }
        Image::from_bgra8(width, height, bpr, bytes)
    }
}

fn sanitize_size(size: f64) -> f64 {
    if size.is_finite() && size > 0.0 { size } else { 13.0 }
}

fn blit_gray_bitmap(
    bmp: &Bitmap,
    dst: &mut [u32],
    fb_width: usize,
    fb_height: usize,
    start_x: i32,
    start_y: i32,
    color: Rgba,
) -> usize {
    let mut painted = 0usize;
    for row in 0..bmp.height as i32 {
        let dy = start_y + row;
        if dy < 0 || dy >= fb_height as i32 {
            continue;
        }
        let row_off = (dy as usize) * fb_width;
        for col in 0..bmp.width as i32 {
            let dx = start_x + col;
            if dx < 0 || dx >= fb_width as i32 {
                continue;
            }
            let cov = bmp.coverage(col as u32, row as u32);
            if cov == 0 {
                continue;
            }
            let slot = &mut dst[row_off + dx as usize];
            *slot = blend_coverage_over(*slot, color, f64::from(cov) / 255.0);
            painted += 1;
        }
    }
    painted
}

#[inline]
fn blend_coverage_over(dst_px: u32, straight: Rgba, coverage: f64) -> u32 {
    let sa = clamp01(straight.a * coverage);
    if sa <= 0.0 {
        return dst_px;
    }
    let [db, dg, dr, da] = dst_px.to_le_bytes();
    let inv = 1.0 - sa;
    let r = straight.r * sa + (f64::from(dr) / 255.0) * inv;
    let g = straight.g * sa + (f64::from(dg) / 255.0) * inv;
    let b = straight.b * sa + (f64::from(db) / 255.0) * inv;
    let a = sa + (f64::from(da) / 255.0) * inv;
    u32::from_le_bytes([to_u8(b), to_u8(g), to_u8(r), to_u8(a)])
}

// ---------------------------------------------------------------------------
// Clean-room 5x7 fallback glyph shaping & rasterization (no external font)
// ---------------------------------------------------------------------------

fn fallback_scale(size: f64) -> f64 {
    sanitize_size(size) / 9.0
}

fn shape_fallback_str(text: &str, size: f64) -> CtRun {
    let pt_size = sanitize_size(size);
    let cell = fallback_scale(pt_size);
    let advance_w = 6.0 * cell;
    let ascent = 7.0 * cell;
    let descent = 2.0 * cell;
    let leading = 1.0 * cell;

    let mut shaped = ShapedRun { ascent, descent, leading, ..Default::default() };
    let mut chars = Vec::new();
    let mut pen_x = 0.0;
    let mut utf16_idx = 0usize;

    for ch in text.chars() {
        let w = match ch {
            'i' | 'l' | '!' | '.' | ',' | ':' | ';' | '\'' | '|' => 4.0 * cell,
            ' ' => 4.0 * cell,
            _ => advance_w,
        };
        shaped.glyphs.push(u16::from(ch as u8));
        shaped.positions.push(Point::new(pen_x, 0.0));
        shaped.advances.push(Size::new(w, 0.0));
        shaped.string_indices.push(utf16_idx);
        chars.push(ch);
        pen_x += w;
        utf16_idx += ch.len_utf16();
    }
    shaped.width = pen_x;
    let mut tw = 0.0;
    for (&ch, adv) in chars.iter().rev().zip(shaped.advances.iter().rev()) {
        if ch == ' ' {
            tw += adv.width;
        } else {
            break;
        }
    }
    shaped.trailing_whitespace = tw;
    CtRun { shaped, font_size: pt_size, fallback_chars: Some(chars) }
}

#[allow(clippy::too_many_arguments)]
fn draw_fallback_run(
    run: &CtRun,
    chars: &[char],
    dst: &mut [u32],
    fb_width: usize,
    fb_height: usize,
    origin_x: f64,
    baseline_y: f64,
    color: Rgba,
) -> usize {
    let cell = floor_f64(fallback_scale(run.font_size) + 0.5).max(1.0) as i32;
    let mut painted = 0usize;
    for (&ch, &pos) in chars.iter().zip(run.shaped.positions.iter()) {
        let Some(rows) = glyph_5x7(ch) else { continue };
        let gx = floor_f64(origin_x + pos.x + 0.5) as i32;
        let gy = floor_f64(baseline_y - pos.y + 0.5) as i32 - 7 * cell;
        for (ry, &bits) in rows.iter().enumerate() {
            if bits == 0 {
                continue;
            }
            for rx in 0..5 {
                if (bits & (1u8 << (4 - rx))) == 0 {
                    continue;
                }
                for sy in 0..cell {
                    let dy = gy + (ry as i32) * cell + sy;
                    if dy < 0 || dy >= fb_height as i32 {
                        continue;
                    }
                    let row_off = (dy as usize) * fb_width;
                    for sx in 0..cell {
                        let dx = gx + rx * cell + sx;
                        if dx < 0 || dx >= fb_width as i32 {
                            continue;
                        }
                        let slot = &mut dst[row_off + dx as usize];
                        *slot = blend_coverage_over(*slot, color, 1.0);
                        painted += 1;
                    }
                }
            }
        }
    }
    painted
}

/// Clean-room 5×7 dot-matrix glyphs (5 columns wide, bit 4 = leftmost pixel).
fn glyph_5x7(ch: char) -> Option<[u8; 7]> {
    let c = match ch {
        'a'..='z' => ch,
        'A'..='Z' => ch,
        '0'..='9' => ch,
        ' ' => return Some([0; 7]),
        '.' | ',' | ':' | ';' | '!' | '?' | '-' | '+' | '=' | '_' | '/' | '\\' | '(' | ')' | '[' | ']' | '\'' | '"'
        | '<' | '>' | '@' | '#' | '$' | '%' | '&' | '*' => ch,
        _ => '?',
    };
    Some(match c {
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        'a' => [0b00000, 0b00000, 0b01110, 0b00001, 0b01111, 0b10001, 0b01111],
        'b' => [0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b11110],
        'c' => [0b00000, 0b00000, 0b01110, 0b10001, 0b10000, 0b10001, 0b01110],
        'd' => [0b00001, 0b00001, 0b01111, 0b10001, 0b10001, 0b10001, 0b01111],
        'e' => [0b00000, 0b00000, 0b01110, 0b10001, 0b11111, 0b10000, 0b01110],
        'f' => [0b00110, 0b01001, 0b01000, 0b11100, 0b01000, 0b01000, 0b01000],
        'g' => [0b00000, 0b01111, 0b10001, 0b01111, 0b00001, 0b10001, 0b01110],
        'h' => [0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b10001],
        'i' => [0b00100, 0b00000, 0b01100, 0b00100, 0b00100, 0b00100, 0b01110],
        'j' => [0b00010, 0b00000, 0b00110, 0b00010, 0b00010, 0b10010, 0b01100],
        'k' => [0b10000, 0b10000, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010],
        'l' => [0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'm' => [0b00000, 0b00000, 0b11010, 0b10101, 0b10101, 0b10001, 0b10001],
        'n' => [0b00000, 0b00000, 0b11110, 0b10001, 0b10001, 0b10001, 0b10001],
        'o' => [0b00000, 0b00000, 0b01110, 0b10001, 0b10001, 0b10001, 0b01110],
        'p' => [0b00000, 0b11110, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'q' => [0b00000, 0b01111, 0b10001, 0b01111, 0b00001, 0b00001, 0b00001],
        'r' => [0b00000, 0b00000, 0b10110, 0b11001, 0b10000, 0b10000, 0b10000],
        's' => [0b00000, 0b00000, 0b01111, 0b10000, 0b01110, 0b00001, 0b11110],
        't' => [0b01000, 0b01000, 0b11100, 0b01000, 0b01000, 0b01001, 0b00110],
        'u' => [0b00000, 0b00000, 0b10001, 0b10001, 0b10001, 0b10011, 0b01101],
        'v' => [0b00000, 0b00000, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'w' => [0b00000, 0b00000, 0b10001, 0b10001, 0b10101, 0b10101, 0b01010],
        'x' => [0b00000, 0b00000, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001],
        'y' => [0b00000, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        'z' => [0b00000, 0b00000, 0b11111, 0b00010, 0b00100, 0b01000, 0b11111],
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100],
        ',' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100, 0b01000],
        ':' => [0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000],
        ';' => [0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b01000],
        '!' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100],
        '?' => [0b01110, 0b10001, 0b00001, 0b00110, 0b00100, 0b00000, 0b00100],
        '-' => [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000],
        '+' => [0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000],
        '=' => [0b00000, 0b00000, 0b11111, 0b00000, 0b11111, 0b00000, 0b00000],
        '_' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b11111],
        '/' => [0b00001, 0b00010, 0b00100, 0b00100, 0b01000, 0b10000, 0b00000],
        '\\' => [0b10000, 0b01000, 0b00100, 0b00100, 0b00010, 0b00001, 0b00000],
        '(' => [0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010],
        ')' => [0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000],
        '[' => [0b01110, 0b01000, 0b01000, 0b01000, 0b01000, 0b01000, 0b01110],
        ']' => [0b01110, 0b00010, 0b00010, 0b00010, 0b00010, 0b00010, 0b01110],
        '\'' => [0b00100, 0b00100, 0b01000, 0b00000, 0b00000, 0b00000, 0b00000],
        '"' => [0b01010, 0b01010, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000],
        '<' => [0b00010, 0b00100, 0b01000, 0b10000, 0b01000, 0b00100, 0b00010],
        '>' => [0b01000, 0b00100, 0b00010, 0b00001, 0b00010, 0b00100, 0b01000],
        '@' => [0b01110, 0b10001, 0b10111, 0b10101, 0b10111, 0b10000, 0b01110],
        '#' => [0b01010, 0b11111, 0b01010, 0b01010, 0b11111, 0b01010, 0b00000],
        '$' => [0b00100, 0b01111, 0b10100, 0b01110, 0b00101, 0b11110, 0b00100],
        '%' => [0b11001, 0b11010, 0b00100, 0b00100, 0b01011, 0b10011, 0b00000],
        '&' => [0b01100, 0b10010, 0b10100, 0b01000, 0b10101, 0b10010, 0b01101],
        '*' => [0b00000, 0b10101, 0b01110, 0b11111, 0b01110, 0b10101, 0b00000],
        _ => [0b01110, 0b10001, 0b00001, 0b00110, 0b00100, 0b00000, 0b00100],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal sfnt font with a real rectangular outline on glyph 1 ('A').
    fn outline_test_font() -> Vec<u8> {
        let mut tables: Vec<(&[u8; 4], Vec<u8>)> = Vec::new();

        // head (54 bytes), indexToLocFormat = 0 (short loca)
        let mut head = vec![0u8; 54];
        head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        head[36..38].copy_from_slice(&0i16.to_be_bytes());
        head[38..40].copy_from_slice(&(-200i16).to_be_bytes());
        head[40..42].copy_from_slice(&600i16.to_be_bytes());
        head[42..44].copy_from_slice(&800i16.to_be_bytes());
        head[50..52].copy_from_slice(&0i16.to_be_bytes());
        tables.push((b"head", head));

        // hhea: asc 800, desc -200, gap 100, numHMetrics 2
        let mut hhea = vec![0u8; 36];
        hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
        hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
        hhea[8..10].copy_from_slice(&100i16.to_be_bytes());
        hhea[34..36].copy_from_slice(&2u16.to_be_bytes());
        tables.push((b"hhea", hhea));

        // maxp v1.0: 2 glyphs
        let mut maxp = vec![0u8; 32];
        maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        maxp[4..6].copy_from_slice(&2u16.to_be_bytes());
        tables.push((b"maxp", maxp));

        // hmtx: gid 0 = 500, gid 1 ('A') = 600
        let mut hmtx = Vec::new();
        for (adv, lsb) in [(500u16, 0i16), (600, 100)] {
            hmtx.extend_from_slice(&adv.to_be_bytes());
            hmtx.extend_from_slice(&lsb.to_be_bytes());
        }
        tables.push((b"hmtx", hmtx));

        // cmap format 0: 'A' (65) -> 1
        let mut cmap = vec![0u8; 4 + 8 + 262];
        cmap[2..4].copy_from_slice(&1u16.to_be_bytes());
        cmap[4..6].copy_from_slice(&3u16.to_be_bytes());
        cmap[6..8].copy_from_slice(&1u16.to_be_bytes());
        cmap[8..12].copy_from_slice(&12u32.to_be_bytes());
        cmap[14..16].copy_from_slice(&262u16.to_be_bytes());
        cmap[18 + 65] = 1;
        tables.push((b"cmap", cmap));

        // glyf: gid 0 empty, gid 1 is a filled rectangle (100,0)-(500,700)
        let mut g1 = Vec::new();
        g1.extend_from_slice(&1i16.to_be_bytes()); // numberOfContours = 1
        g1.extend_from_slice(&100i16.to_be_bytes()); // xMin
        g1.extend_from_slice(&0i16.to_be_bytes()); // yMin
        g1.extend_from_slice(&500i16.to_be_bytes()); // xMax
        g1.extend_from_slice(&700i16.to_be_bytes()); // yMax
        g1.extend_from_slice(&3u16.to_be_bytes()); // endPtsOfContours[0] = 3
        g1.extend_from_slice(&0u16.to_be_bytes()); // instructionLength = 0
        g1.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]); // flags: all on-curve, 16-bit deltas
        // dx deltas: +100, 0, +400, 0 (closed CW rectangle)
        for dx in [100i16, 0, 400, 0] {
            g1.extend_from_slice(&dx.to_be_bytes());
        }
        // dy deltas: 0, +700, 0, -700
        for dy in [0i16, 700, 0, -700] {
            g1.extend_from_slice(&dy.to_be_bytes());
        }
        if g1.len() % 2 != 0 {
            g1.push(0);
        }

        // short loca (offsets divided by 2)
        let mut loca = Vec::new();
        loca.extend_from_slice(&0u16.to_be_bytes());
        loca.extend_from_slice(&0u16.to_be_bytes());
        loca.extend_from_slice(&((g1.len() / 2) as u16).to_be_bytes());
        tables.push((b"loca", loca));
        tables.push((b"glyf", g1));

        tables.sort_by_key(|(tag, _)| u32::from_be_bytes(**tag));
        let n = tables.len();
        let mut out = vec![0u8; 12 + n * 16];
        out[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        out[4..6].copy_from_slice(&(n as u16).to_be_bytes());
        for (i, (tag, body)) in tables.iter().enumerate() {
            let off = out.len();
            let rec = 12 + i * 16;
            out[rec..rec + 4].copy_from_slice(*tag);
            out[rec + 8..rec + 12].copy_from_slice(&(off as u32).to_be_bytes());
            out[rec + 12..rec + 16].copy_from_slice(&(body.len() as u32).to_be_bytes());
            out.extend_from_slice(body);
        }
        out
    }

    #[test]
    fn ct_font_line_and_run_measure_and_rasterize_real_sfnt_outline() {
        let font = CtFont::from_bytes(outline_test_font(), 20.0).unwrap();
        let line = CtLine::from_font_str(&font, "AA");
        assert_eq!(line.runs().len(), 1);
        let run = &line.runs()[0];
        assert!(!run.is_fallback());
        assert_eq!(run.glyph_count(), 2);
        assert_eq!(run.glyphs(), &[1, 1]);
        let (w, asc, desc, lead) = line.typographic_bounds();
        assert!((w - 24.0).abs() < 1e-9, "expected 2 * 600/1000 * 20 = 24, got {w}");
        assert!((asc - 16.0).abs() < 1e-9);
        assert!((desc - 4.0).abs() < 1e-9);
        assert!((lead - 2.0).abs() < 1e-9);

        let mut fb = vec![0u32; 40 * 30];
        let painted = line.draw_into_bgra8(Some(&font), &mut fb, 40, 30, 2.0, 20.0, Rgba::new(1.0, 0.0, 0.0, 1.0));
        assert!(painted > 20, "expected real sfnt glyph pixels, got {painted}");
        // Verify interior of first glyph ('A' rect at x=2+2..2+10, y=6..20) is opaque red BGRA8.
        let red_px = u32::from_le_bytes([0, 0, 255, 255]);
        assert_eq!(fb[12 * 40 + 6], red_px);
        // Outside glyphs stays transparent.
        assert_eq!(fb[0], 0);
        // Image wrapper succeeds with premultiplied BGRA8 bytes.
        let img = line.render_to_image(Some(&font), 40, 30, 2.0, 20.0, Rgba::new(0.0, 0.0, 0.0, 1.0)).unwrap();
        assert_eq!((img.width, img.height), (40, 30));
        assert!(img.data.iter().any(|&b| b != 0));
    }

    #[test]
    fn ct_line_fallback_measures_and_rasterizes_ascii_labels() {
        let line = CtLine::from_str("File ", None, 13.0);
        let (w, asc, desc, _) = line.typographic_bounds();
        assert!(w > 0.0 && asc > 0.0 && desc > 0.0);
        assert!(line.trailing_whitespace_width() > 0.0);
        assert_eq!(line.runs().len(), 1);
        assert!(line.runs()[0].is_fallback());

        let mut fb = vec![0u32; 80 * 24];
        let painted = line.draw_into_bgra8(None, &mut fb, 80, 24, 4.0, 16.0, Rgba::new(0.0, 0.0, 0.0, 1.0));
        assert!(painted > 20, "expected crisp fallback glyph pixels, got {painted}");
        assert!(fb.iter().any(|&p| p == u32::from_le_bytes([0, 0, 0, 255])));
    }
}
