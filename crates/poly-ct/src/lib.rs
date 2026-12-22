//! Host-testable CoreText logic built on [`poly_font`] and [`poly_cg`].
//!
//! Covers the behaviour described by the 31 spec sheets in
//! `specs/macos/CoreText.framework` and the constants of `<CoreText/CTFont.h>`,
//! `<CoreText/CTFontTraits.h>`, and `<CoreText/CTRun.h>`:
//!
//! - Exact sfnt table enumeration and byte slicing (`CTFontCopyAvailableTables`,
//!   `CTFontCopyTable`).
//! - Scaled typographic metrics (`ascent`, `descent` positive downward,
//!   `leading`, `cap_height`, `x_height`, `units_per_em`, `bounding_box`,
//!   `slant_angle`, `underline_position`, `underline_thickness`, `glyph_count`).
//! - Symbolic traits (`bold`, `italic`, `monospace`).
//! - Name table lookup (`family`, `preferred family`, `full`, `display`,
//!   `PostScript`, `style`, `unique`, `version`, `copyright`).
//! - UTF-16 character-to-glyph mapping with surrogate pair decoding and
//!   kerning (`kern` / `GPOS` via `poly-font`).
//! - Glyph outlines converted to [`poly_cg::Path`].
//! - Line/run shaping with positions, advances, string indices, combining mark
//!   placement (status bit 16 = `kCTRunStatusHasNonIdentityMatrix`/non-zero
//!   offset flag observed in spec), typographic bounds, and trailing
//!   whitespace width.
//!
//! `no_std` with `alloc` so the Mach-O framework dylib reuses the exact same
//! code tested on Windows and Linux hosts.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod line;

pub use line::{CtFont, CtLine, CtRun};

use alloc::string::String;
use alloc::vec::Vec;
use poly_cg::{AffineTransform, Path, Point, Rect, Size};
use poly_font::{Font, GlyphId, Segment};

/// `CTFontSymbolicTraits` bits (`<CoreText/CTFontTraits.h>`).
pub const TRAIT_ITALIC: u32 = 1 << 0;
pub const TRAIT_BOLD: u32 = 1 << 1;
pub const TRAIT_EXPANDED: u32 = 1 << 5;
pub const TRAIT_CONDENSED: u32 = 1 << 6;
pub const TRAIT_MONOSPACE: u32 = 1 << 10;

/// OpenType `name` table IDs matching CoreText name keys.
pub const NAME_COPYRIGHT: u16 = 0;
pub const NAME_FAMILY: u16 = 1;
pub const NAME_STYLE: u16 = 2;
pub const NAME_UNIQUE: u16 = 3;
pub const NAME_FULL: u16 = 4;
pub const NAME_VERSION: u16 = 5;
pub const NAME_POSTSCRIPT: u16 = 6;
pub const NAME_TYPO_FAMILY: u16 = 16;

/// `CTRunStatus` bit observed in `CTRunGetPositions.yaml` when combining marks
/// are positioned with non-zero offsets.
pub const RUN_STATUS_NON_MONOTONIC: u32 = 16;

/// One entry in an sfnt table directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableEntry {
    pub tag: u32,
    pub offset: usize,
    pub length: usize,
}

/// Enumerate all sfnt table directory entries in sorted file order.
pub fn parse_table_directory(data: &[u8]) -> Vec<TableEntry> {
    if data.len() < 12 {
        return Vec::new();
    }
    let sfnt = u32_be(data, 0);
    let base = if sfnt == u32::from_be_bytes(*b"ttcf") {
        let Some(off) = opt_u32_be(data, 12) else {
            return Vec::new();
        };
        off as usize
    } else {
        0
    };
    let Some(num_tables) = opt_u16_be(data, base + 4) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(num_tables as usize);
    for i in 0..num_tables as usize {
        let rec = base + 12 + i * 16;
        if rec + 16 > data.len() {
            break;
        }
        let tag = u32_be(data, rec);
        let offset = u32_be(data, rec + 8) as usize;
        let length = u32_be(data, rec + 12) as usize;
        if offset.checked_add(length).is_some_and(|end| end <= data.len()) {
            out.push(TableEntry { tag, offset, length });
        }
    }
    out
}

/// Return the raw bytes of sfnt table `tag` (big-endian 4-byte code).
pub fn copy_table(data: &[u8], tag: u32) -> Option<&[u8]> {
    parse_table_directory(data).into_iter().find(|e| e.tag == tag).map(|e| &data[e.offset..e.offset + e.length])
}

/// Scaled font metrics matching CoreText's conventions (`descent` positive).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScaledMetrics {
    pub units_per_em: u32,
    pub glyph_count: usize,
    pub ascent: f64,
    pub descent: f64,
    pub leading: f64,
    pub cap_height: f64,
    pub x_height: f64,
    pub bounding_box: Rect,
    pub slant_angle: f64,
    pub underline_position: f64,
    pub underline_thickness: f64,
    pub symbolic_traits: u32,
}

/// Compute scaled CoreText metrics for `font` at point size `size`.
pub fn scaled_metrics(data: &[u8], size: f64) -> Option<ScaledMetrics> {
    let font = Font::parse(data).ok()?;
    let upem = u32::from(font.units_per_em());
    if upem == 0 {
        return None;
    }
    let scale = size / f64::from(upem);
    let gdi = font.gdi_metrics();
    let style = font.style();
    let bbox = font.bounding_box();

    // Read OS/2 version 2+ sCapHeight and sxHeight when present.
    let (raw_x, raw_cap) = read_os2_heights(data);
    let ascent = f64::from(gdi.hhea_ascent) * scale;
    let descent = f64::from(-gdi.hhea_descent) * scale;
    let leading = f64::from(gdi.line_gap) * scale;
    let cap_height = if raw_cap > 0 { f64::from(raw_cap) * scale } else { ascent * 0.7 };
    let x_height = if raw_x > 0 { f64::from(raw_x) * scale } else { ascent * 0.5 };

    let mut traits = 0u32;
    if style.bold || style.weight_class >= 600 {
        traits |= TRAIT_BOLD;
    }
    if style.italic || style.oblique {
        traits |= TRAIT_ITALIC;
    }
    if style.monospace {
        traits |= TRAIT_MONOSPACE;
    }
    if style.width_class <= 3 && style.width_class > 0 {
        traits |= TRAIT_CONDENSED;
    } else if style.width_class >= 7 {
        traits |= TRAIT_EXPANDED;
    }

    Some(ScaledMetrics {
        units_per_em: upem,
        glyph_count: usize::from(font.num_glyphs()),
        ascent,
        descent,
        leading,
        cap_height,
        x_height,
        bounding_box: Rect::new(
            f64::from(bbox[0]) * scale,
            f64::from(bbox[1]) * scale,
            f64::from(i32::from(bbox[2]) - i32::from(bbox[0])) * scale,
            f64::from(i32::from(bbox[3]) - i32::from(bbox[1])) * scale,
        ),
        slant_angle: f64::from(style.italic_angle),
        underline_position: f64::from(gdi.underline_position) * scale,
        underline_thickness: f64::from(gdi.underline_thickness) * scale,
        symbolic_traits: traits,
    })
}

fn read_os2_heights(data: &[u8]) -> (i16, i16) {
    let Some(os2) = copy_table(data, u32::from_be_bytes(*b"OS/2")) else {
        return (0, 0);
    };
    if os2.len() < 90 {
        return (0, 0);
    }
    let version = u16::from_be_bytes([os2[0], os2[1]]);
    if version < 2 {
        return (0, 0);
    }
    let sx_height = i16::from_be_bytes([os2[86], os2[87]]);
    let s_cap_height = i16::from_be_bytes([os2[88], os2[89]]);
    (sx_height, s_cap_height)
}

/// Read the preferred family name (`name` ID 16 if present, else ID 1).
pub fn copy_family_name(data: &[u8]) -> Option<String> {
    let font = Font::parse(data).ok()?;
    font.name(NAME_TYPO_FAMILY).or_else(|| font.name(NAME_FAMILY))
}

/// Read a specific `name` table entry.
pub fn copy_name(data: &[u8], name_id: u16) -> Option<String> {
    let font = Font::parse(data).ok()?;
    font.name(name_id)
}

/// One variation axis entry parsed from the OpenType `fvar` table.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VariationAxis {
    pub tag: u32,
    pub min_value: f64,
    pub default_value: f64,
    pub max_value: f64,
}

/// Parse variation axes from the OpenType `fvar` table (empty for non-variable fonts).
pub fn parse_variation_axes(data: &[u8]) -> Vec<VariationAxis> {
    let Some(fvar) = copy_table(data, u32::from_be_bytes(*b"fvar")) else {
        return Vec::new();
    };
    if fvar.len() < 16 {
        return Vec::new();
    }
    let axes_offset = u16::from_be_bytes([fvar[4], fvar[5]]) as usize;
    let axis_count = u16::from_be_bytes([fvar[8], fvar[9]]) as usize;
    let axis_size = u16::from_be_bytes([fvar[10], fvar[11]]) as usize;
    if axis_size < 20 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(axis_count);
    for i in 0..axis_count {
        let base = axes_offset + i * axis_size;
        if base + 20 > fvar.len() {
            break;
        }
        let tag = u32_be(fvar, base);
        let min_value = fixed_16_16(u32_be(fvar, base + 4));
        let default_value = fixed_16_16(u32_be(fvar, base + 8));
        let max_value = fixed_16_16(u32_be(fvar, base + 12));
        out.push(VariationAxis { tag, min_value, default_value, max_value });
    }
    out
}

fn fixed_16_16(raw: u32) -> f64 {
    f64::from(raw as i32) / 65536.0
}

/// Coalesced Unicode codepoint ranges `(start, length)` covered by the font's BMP `cmap`.
pub fn covered_bmp_ranges(data: &[u8]) -> Vec<(u32, u32)> {
    let Ok(font) = Font::parse(data) else {
        return Vec::new();
    };
    let mut ranges = Vec::new();
    let mut cur_start: Option<u32> = None;
    let mut cur_end = 0u32;
    for cp in 0u32..=0xFFFF {
        let Some(ch) = char::from_u32(cp) else {
            continue;
        };
        let mapped = font.glyph_index(ch).is_some_and(|g| g.0 != 0);
        if mapped {
            if cur_start.is_none() {
                cur_start = Some(cp);
                cur_end = cp;
            } else if cp == cur_end + 1 {
                cur_end = cp;
            } else if let Some(s) = cur_start.replace(cp) {
                ranges.push((s, cur_end - s + 1));
                cur_end = cp;
            }
        } else if let Some(s) = cur_start.take() {
            ranges.push((s, cur_end - s + 1));
        }
    }
    if let Some(s) = cur_start {
        ranges.push((s, cur_end - s + 1));
    }
    ranges
}

/// Map UTF-16 code units (handling surrogate pairs) to glyph IDs.
/// Returns `true` if every character mapped to a valid non-zero glyph.
pub fn glyphs_for_utf16(data: &[u8], chars: &[u16], out: &mut [u16]) -> bool {
    let Ok(font) = Font::parse(data) else {
        for g in out.iter_mut() {
            *g = 0;
        }
        return false;
    };
    let mut all_mapped = true;
    let mut i = 0usize;
    while i < chars.len() && i < out.len() {
        let u = chars[i];
        if (0xD800..=0xDBFF).contains(&u) && i + 1 < chars.len() && (0xDC00..=0xDFFF).contains(&chars[i + 1]) {
            let hi = u32::from(u - 0xD800);
            let lo = u32::from(chars[i + 1] - 0xDC00);
            let cp = 0x10000 + ((hi << 10) | lo);
            let ch = char::from_u32(cp).unwrap_or('\u{FFFD}');
            let gid = font.glyph_index(ch).map_or(0, |g| g.0);
            out[i] = gid;
            if i + 1 < out.len() {
                out[i + 1] = 0;
            }
            if gid == 0 {
                all_mapped = false;
            }
            i += 2;
        } else {
            let ch = char::from_u32(u32::from(u)).unwrap_or('\u{FFFD}');
            let gid = font.glyph_index(ch).map_or(0, |g| g.0);
            out[i] = gid;
            if gid == 0 {
                all_mapped = false;
            }
            i += 1;
        }
    }
    all_mapped
}

/// Compute advances for `glyphs` scaled to `size`. Returns total advance width.
pub fn advances_for_glyphs(data: &[u8], size: f64, glyphs: &[u16], out: Option<&mut [Size]>) -> f64 {
    let Ok(font) = Font::parse(data) else {
        return 0.0;
    };
    let upem = f64::from(font.units_per_em());
    if upem <= 0.0 {
        return 0.0;
    }
    let scale = size / upem;
    let mut total = 0.0;
    let mut out_mut = out;
    for (i, &g) in glyphs.iter().enumerate() {
        let adv = f64::from(font.advance(GlyphId(g))) * scale;
        if let Some(buf) = out_mut.as_deref_mut()
            && i < buf.len()
        {
            buf[i] = Size::new(adv, 0.0);
        }
        total += adv;
    }
    total
}

/// Compute the union bounding rect for `glyphs` at `size`.
pub fn bounding_rects_for_glyphs(data: &[u8], size: f64, glyphs: &[u16], out: Option<&mut [Rect]>) -> Rect {
    let Ok(font) = Font::parse(data) else {
        return Rect::NULL;
    };
    let upem = f64::from(font.units_per_em());
    if upem <= 0.0 {
        return Rect::NULL;
    }
    let scale = size / upem;
    let mut pen_x = 0.0;
    let mut total = Rect::NULL;
    let mut out_mut = out;
    for (i, &g) in glyphs.iter().enumerate() {
        let gid = GlyphId(g);
        let r = match font.outline(gid).and_then(|p| p.bounds()) {
            Some(b) => Rect::new(
                f64::from(b.x_min) * scale,
                f64::from(b.y_min) * scale,
                f64::from(b.x_max - b.x_min) * scale,
                f64::from(b.y_max - b.y_min) * scale,
            ),
            None => Rect::ZERO,
        };
        if let Some(buf) = out_mut.as_deref_mut()
            && i < buf.len()
        {
            buf[i] = r;
        }
        if !r.is_empty() {
            let shifted = Rect::new(r.origin.x + pen_x, r.origin.y, r.size.width, r.size.height);
            total = total.union(shifted);
        }
        pen_x += f64::from(font.advance(gid)) * scale;
    }
    if total.is_null() { Rect::ZERO } else { total }
}

/// Convert a glyph outline to a [`poly_cg::Path`] scaled to `size` and
/// optionally transformed by `matrix`.
pub fn path_for_glyph(data: &[u8], size: f64, glyph: u16, matrix: Option<AffineTransform>) -> Option<Path> {
    let font = Font::parse(data).ok()?;
    let upem = f64::from(font.units_per_em());
    if upem <= 0.0 {
        return None;
    }
    let scale = size / upem;
    let raw = font.outline(GlyphId(glyph))?;
    let t = matrix.unwrap_or(AffineTransform::IDENTITY);
    let mut out = Path::new();
    for seg in raw.segments {
        match seg {
            Segment::MoveTo(p) => {
                out.move_to(Point::new(f64::from(p.x) * scale, f64::from(p.y) * scale), Some(t));
            }
            Segment::LineTo(p) => {
                out.line_to(Point::new(f64::from(p.x) * scale, f64::from(p.y) * scale), Some(t));
            }
            Segment::QuadTo(c, p) => {
                out.quad_curve_to(
                    Point::new(f64::from(c.x) * scale, f64::from(c.y) * scale),
                    Point::new(f64::from(p.x) * scale, f64::from(p.y) * scale),
                    Some(t),
                );
            }
            Segment::CubicTo(c1, c2, p) => {
                out.curve_to(
                    Point::new(f64::from(c1.x) * scale, f64::from(c1.y) * scale),
                    Point::new(f64::from(c2.x) * scale, f64::from(c2.y) * scale),
                    Point::new(f64::from(p.x) * scale, f64::from(p.y) * scale),
                    Some(t),
                );
            }
            Segment::Close => out.close_subpath(),
        }
    }
    Some(out)
}

/// Whether `data` contains a mapping for Unicode scalar value `cp`.
pub fn has_codepoint(data: &[u8], cp: u32) -> bool {
    let Ok(font) = Font::parse(data) else {
        return false;
    };
    char::from_u32(cp).is_some_and(|ch| font.has_char(ch))
}

/// Shaped result of a single font run inside a `CTLine`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapedRun {
    pub glyphs: Vec<u16>,
    pub positions: Vec<Point>,
    pub advances: Vec<Size>,
    pub string_indices: Vec<usize>,
    pub width: f64,
    pub trailing_whitespace: f64,
    pub ascent: f64,
    pub descent: f64,
    pub leading: f64,
    pub status: u32,
}

/// Shape UTF-16 text with a single font, applying kerning and basic combining
/// mark positioning (U+0300..=U+036F).
pub fn shape_run(data: &[u8], size: f64, text: &[u16], base_index: usize) -> ShapedRun {
    let Ok(font) = Font::parse(data) else {
        return ShapedRun::default();
    };
    let Some(metrics) = scaled_metrics(data, size) else {
        return ShapedRun::default();
    };
    let scale = size / f64::from(metrics.units_per_em);
    let mut run =
        ShapedRun { ascent: metrics.ascent, descent: metrics.descent, leading: metrics.leading, ..Default::default() };

    let mut i = 0usize;
    let mut pen_x = 0.0;
    let mut prev_glyph: Option<GlyphId> = None;

    while i < text.len() {
        let (ch, consumed) = decode_utf16_at(text, i);
        let gid = font.glyph_index(ch).unwrap_or(GlyphId(0));
        let is_mark = is_combining_mark(ch);
        let adv = f64::from(font.advance(gid)) * scale;

        if is_mark && !run.glyphs.is_empty() {
            // Place combining mark above previous glyph without expanding line width.
            let last = run.glyphs.len() - 1;
            let prev_adv = run.advances[last].width;
            let mark_x = run.positions[last].x + (prev_adv - adv) * 0.5;
            let mark_y = metrics.x_height;
            run.advances[last] = Size::new(mark_x - run.positions[last].x, 0.0);
            run.glyphs.push(gid.0);
            run.positions.push(Point::new(mark_x, mark_y));
            run.advances.push(Size::new(adv, 0.0));
            run.string_indices.push(base_index + i);
            run.status |= RUN_STATUS_NON_MONOTONIC;
            prev_glyph = Some(gid);
            i += consumed;
            continue;
        }

        if let Some(prev) = prev_glyph {
            let kern = f64::from(font.kerning(prev, gid)) * scale;
            if kern != 0.0
                && let Some(last_adv) = run.advances.last_mut()
            {
                last_adv.width += kern;
                pen_x += kern;
            }
        }

        run.glyphs.push(gid.0);
        run.positions.push(Point::new(pen_x, 0.0));
        run.advances.push(Size::new(adv, 0.0));
        run.string_indices.push(base_index + i);
        pen_x += adv;
        prev_glyph = Some(gid);
        i += consumed;
    }

    run.width = pen_x;
    // Compute trailing whitespace width.
    let mut tw = 0.0;
    for (&idx, adv) in run.string_indices.iter().rev().zip(run.advances.iter().rev()) {
        let local = idx.saturating_sub(base_index);
        if local < text.len() && text[local] == u16::from(b' ') {
            tw += adv.width;
        } else {
            break;
        }
    }
    run.trailing_whitespace = tw;
    run
}

fn decode_utf16_at(text: &[u16], i: usize) -> (char, usize) {
    let u = text[i];
    if (0xD800..=0xDBFF).contains(&u) && i + 1 < text.len() && (0xDC00..=0xDFFF).contains(&text[i + 1]) {
        let hi = u32::from(u - 0xD800);
        let lo = u32::from(text[i + 1] - 0xDC00);
        let cp = 0x10000 + ((hi << 10) | lo);
        (char::from_u32(cp).unwrap_or('\u{FFFD}'), 2)
    } else {
        (char::from_u32(u32::from(u)).unwrap_or('\u{FFFD}'), 1)
    }
}

fn is_combining_mark(ch: char) -> bool {
    matches!(ch as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

#[inline]
fn opt_u16_be(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

#[inline]
fn opt_u32_be(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([*b.get(at)?, *b.get(at + 1)?, *b.get(at + 2)?, *b.get(at + 3)?]))
}

#[inline]
fn u32_be(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// Build a minimal valid sfnt font matching the key metrics of the specs.
    fn minimal_test_font() -> Vec<u8> {
        let mut tables: Vec<(&[u8; 4], Vec<u8>)> = Vec::new();

        // head (54 bytes)
        let mut head = vec![0u8; 54];
        head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        head[36..38].copy_from_slice(&0i16.to_be_bytes());
        head[38..40].copy_from_slice(&(-200i16).to_be_bytes());
        head[40..42].copy_from_slice(&600i16.to_be_bytes());
        head[42..44].copy_from_slice(&800i16.to_be_bytes());
        tables.push((b"head", head));

        // hhea (36 bytes): asc 800, desc -200, gap 100, numHMetrics 3
        let mut hhea = vec![0u8; 36];
        hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
        hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
        hhea[8..10].copy_from_slice(&100i16.to_be_bytes());
        hhea[34..36].copy_from_slice(&3u16.to_be_bytes());
        tables.push((b"hhea", hhea));

        // maxp (6 bytes v0.5): 3 glyphs
        let mut maxp = vec![0u8; 6];
        maxp[0..4].copy_from_slice(&0x0000_5000u32.to_be_bytes());
        maxp[4..6].copy_from_slice(&3u16.to_be_bytes());
        tables.push((b"maxp", maxp));

        // hmtx: glyph 0 = 500, glyph 1 ('A') = 600, glyph 2 ('B') = 500
        let mut hmtx = Vec::new();
        for (adv, lsb) in [(500u16, 0i16), (600, 100), (500, 100)] {
            hmtx.extend_from_slice(&adv.to_be_bytes());
            hmtx.extend_from_slice(&lsb.to_be_bytes());
        }
        tables.push((b"hmtx", hmtx));

        // cmap format 0: map 'A' (65) -> 1, 'B' (66) -> 2
        let mut cmap = vec![0u8; 4 + 8 + 262];
        cmap[2..4].copy_from_slice(&1u16.to_be_bytes());
        cmap[4..6].copy_from_slice(&3u16.to_be_bytes());
        cmap[6..8].copy_from_slice(&1u16.to_be_bytes());
        cmap[8..12].copy_from_slice(&12u32.to_be_bytes());
        cmap[12..14].copy_from_slice(&0u16.to_be_bytes());
        cmap[14..16].copy_from_slice(&262u16.to_be_bytes());
        cmap[18 + 65] = 1;
        cmap[18 + 66] = 2;
        tables.push((b"cmap", cmap));

        // OS/2 v2 (96 bytes): sxHeight 500, sCapHeight 700
        let mut os2 = vec![0u8; 96];
        os2[0..2].copy_from_slice(&2u16.to_be_bytes());
        os2[4..6].copy_from_slice(&400u16.to_be_bytes());
        os2[6..8].copy_from_slice(&5u16.to_be_bytes());
        os2[86..88].copy_from_slice(&500i16.to_be_bytes());
        os2[88..90].copy_from_slice(&700i16.to_be_bytes());
        tables.push((b"OS/2", os2));

        // Sort tables by tag.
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
    fn table_directory_and_metrics_match_expectations() {
        let data = minimal_test_font();
        let tables = parse_table_directory(&data);
        assert_eq!(tables.len(), 6);
        let head = copy_table(&data, u32::from_be_bytes(*b"head")).unwrap();
        assert_eq!(head.len(), 54);
        assert!(copy_table(&data, u32::from_be_bytes(*b"GPOS")).is_none());

        let m = scaled_metrics(&data, 100.0).unwrap();
        assert_eq!(m.units_per_em, 1000);
        assert_eq!(m.glyph_count, 3);
        assert!((m.ascent - 80.0).abs() < 1e-9);
        assert!((m.descent - 20.0).abs() < 1e-9);
        assert!((m.leading - 10.0).abs() < 1e-9);
        assert!((m.cap_height - 70.0).abs() < 1e-9);
        assert!((m.x_height - 50.0).abs() < 1e-9);
    }

    #[test]
    fn glyph_mapping_and_run_shaping() {
        let data = minimal_test_font();
        let ab = [u16::from(b'A'), u16::from(b'B')];
        let mut gids = [0u16; 2];
        assert!(glyphs_for_utf16(&data, &ab, &mut gids));
        assert_eq!(gids, [1, 2]);
        assert!(has_codepoint(&data, u32::from(b'A')));
        assert!(!has_codepoint(&data, u32::from(b'z')));

        let run = shape_run(&data, 100.0, &ab, 0);
        assert_eq!(run.glyphs, vec![1, 2]);
        assert_eq!(run.positions, vec![Point::new(0.0, 0.0), Point::new(60.0, 0.0)]);
        assert_eq!(run.advances, vec![Size::new(60.0, 0.0), Size::new(50.0, 0.0)]);
        assert!((run.width - 110.0).abs() < 1e-9);
        assert!((run.ascent - 80.0).abs() < 1e-9);
        assert!((run.descent - 20.0).abs() < 1e-9);
        assert!((run.leading - 10.0).abs() < 1e-9);
    }

    #[test]
    fn variation_axes_and_bmp_ranges() {
        let data = minimal_test_font();
        assert!(parse_variation_axes(&data).is_empty());
        let ranges = covered_bmp_ranges(&data);
        assert_eq!(ranges, vec![(u32::from(b'A'), 2)]);

        // Construct a minimal fvar table with one 'wght' axis [100, 400, 900].
        let mut fvar = vec![0u8; 16 + 20];
        fvar[4..6].copy_from_slice(&16u16.to_be_bytes());
        fvar[8..10].copy_from_slice(&1u16.to_be_bytes());
        fvar[10..12].copy_from_slice(&20u16.to_be_bytes());
        fvar[16..20].copy_from_slice(b"wght");
        fvar[20..24].copy_from_slice(&(100i32 << 16).to_be_bytes());
        fvar[24..28].copy_from_slice(&(400i32 << 16).to_be_bytes());
        fvar[28..32].copy_from_slice(&(900i32 << 16).to_be_bytes());
        let mut sfnt = vec![0u8; 12 + 16];
        sfnt[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        sfnt[4..6].copy_from_slice(&1u16.to_be_bytes());
        sfnt[12..16].copy_from_slice(b"fvar");
        sfnt[20..24].copy_from_slice(&28u32.to_be_bytes());
        sfnt[24..28].copy_from_slice(&(fvar.len() as u32).to_be_bytes());
        sfnt.extend_from_slice(&fvar);
        let axes = parse_variation_axes(&sfnt);
        assert_eq!(axes.len(), 1);
        assert_eq!(axes[0].tag, u32::from_be_bytes(*b"wght"));
        assert!((axes[0].min_value - 100.0).abs() < 1e-6);
        assert!((axes[0].default_value - 400.0).abs() < 1e-6);
        assert!((axes[0].max_value - 900.0).abs() < 1e-6);
    }
}
