//! DirectWrite text formatting, typography, line layout, hit-testing, and
//! glyph run extraction (`IDWriteTextFormat`, `IDWriteTypography`,
//! `IDWriteTextLayout`, `ComputeGlyphOrigins`), host-testable without COM.
//!
//! Written from public Microsoft Learn documentation and `dwrite.h`.

use alloc::string::String;
use alloc::vec::Vec;

use crate::face::{Cmap, FaceInfo, STYLE_NORMAL, advance};
use crate::render::floor;
use crate::sfnt::Sfnt;

// ----- Public DirectWrite enum constants (`dwrite.h`)

pub mod text_alignment {
    pub const LEADING: u32 = 0;
    pub const TRAILING: u32 = 1;
    pub const CENTER: u32 = 2;
    pub const JUSTIFIED: u32 = 3;
}

pub mod paragraph_alignment {
    pub const NEAR: u32 = 0;
    pub const FAR: u32 = 1;
    pub const CENTER: u32 = 2;
}

pub mod word_wrapping {
    pub const WRAP: u32 = 0;
    pub const NO_WRAP: u32 = 1;
    pub const EMERGENCY_BREAK: u32 = 2;
    pub const WHOLE_WORD: u32 = 3;
    pub const CHARACTER: u32 = 4;
}

pub mod reading_direction {
    pub const LEFT_TO_RIGHT: u32 = 0;
    pub const RIGHT_TO_LEFT: u32 = 1;
    pub const TOP_TO_BOTTOM: u32 = 2;
    pub const BOTTOM_TO_TOP: u32 = 3;
}

pub mod flow_direction {
    pub const TOP_TO_BOTTOM: u32 = 0;
    pub const BOTTOM_TO_TOP: u32 = 1;
    pub const LEFT_TO_RIGHT: u32 = 2;
    pub const RIGHT_TO_LEFT: u32 = 3;
}

pub mod line_spacing_method {
    pub const DEFAULT: u32 = 0;
    pub const UNIFORM: u32 = 1;
    pub const PROPORTIONAL: u32 = 2;
}

pub mod trimming_granularity {
    pub const NONE: u32 = 0;
    pub const CHARACTER: u32 = 1;
    pub const WORD: u32 = 2;
}

// ----- Typography (`DWRITE_FONT_FEATURE`)

/// `DWRITE_FONT_FEATURE` (`dwrite.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FontFeature {
    pub name_tag: u32,
    pub parameter: u32,
}

/// Stored features of an `IDWriteTypography`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Typography {
    pub features: Vec<FontFeature>,
}

impl Typography {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_feature(&mut self, feature: FontFeature) {
        self.features.push(feature);
    }

    pub fn feature_count(&self) -> u32 {
        self.features.len() as u32
    }

    pub fn feature(&self, index: u32) -> Option<FontFeature> {
        self.features.get(index as usize).copied()
    }
}

// ----- Trimming (`DWRITE_TRIMMING`)

/// `DWRITE_TRIMMING` (`dwrite.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trimming {
    pub granularity: u32,
    pub delimiter: u32,
    pub delimiter_count: u32,
}

// ----- Format properties (`IDWriteTextFormat`)

/// Properties shared by `IDWriteTextFormat` and as the base of `IDWriteTextLayout`.
#[derive(Clone, Debug)]
pub struct TextFormatData {
    pub font_family: Vec<u16>,
    pub font_weight: u32,
    pub font_style: u32,
    pub font_stretch: u32,
    pub font_size: f32,
    pub locale_name: Vec<u16>,
    pub text_alignment: u32,
    pub paragraph_alignment: u32,
    pub word_wrapping: u32,
    pub reading_direction: u32,
    pub flow_direction: u32,
    pub incremental_tab_stop: f32,
    pub trimming: Trimming,
    pub line_spacing_method: u32,
    pub line_spacing: f32,
    pub baseline: f32,
}

impl TextFormatData {
    pub fn new(
        font_family: Vec<u16>,
        font_weight: u32,
        font_style: u32,
        font_stretch: u32,
        font_size: f32,
        locale_name: Vec<u16>,
    ) -> Option<Self> {
        if font_size.is_nan()
            || font_size <= 0.0
            || !(1..=999).contains(&font_weight)
            || !(1..=9).contains(&font_stretch)
            || font_style > 2
        {
            return None;
        }
        Some(Self {
            font_family,
            font_weight,
            font_style,
            font_stretch,
            font_size,
            locale_name,
            text_alignment: text_alignment::LEADING,
            paragraph_alignment: paragraph_alignment::NEAR,
            word_wrapping: word_wrapping::WRAP,
            reading_direction: reading_direction::LEFT_TO_RIGHT,
            flow_direction: flow_direction::TOP_TO_BOTTOM,
            incremental_tab_stop: font_size * 4.0,
            trimming: Trimming::default(),
            line_spacing_method: line_spacing_method::DEFAULT,
            line_spacing: 0.0,
            baseline: 0.0,
        })
    }

    pub fn family_string(&self) -> String {
        char::decode_utf16(self.font_family.iter().copied()).map(|r| r.unwrap_or('\u{FFFD}')).collect()
    }

    pub fn set_text_alignment(&mut self, v: u32) -> bool {
        if v <= text_alignment::JUSTIFIED {
            self.text_alignment = v;
            true
        } else {
            false
        }
    }

    pub fn set_paragraph_alignment(&mut self, v: u32) -> bool {
        if v <= paragraph_alignment::CENTER {
            self.paragraph_alignment = v;
            true
        } else {
            false
        }
    }

    pub fn set_word_wrapping(&mut self, v: u32) -> bool {
        if v <= word_wrapping::CHARACTER {
            self.word_wrapping = v;
            true
        } else {
            false
        }
    }

    pub fn set_reading_direction(&mut self, v: u32) -> bool {
        if v <= reading_direction::BOTTOM_TO_TOP {
            self.reading_direction = v;
            true
        } else {
            false
        }
    }

    pub fn set_flow_direction(&mut self, v: u32) -> bool {
        if v <= flow_direction::RIGHT_TO_LEFT {
            self.flow_direction = v;
            true
        } else {
            false
        }
    }

    pub fn set_incremental_tab_stop(&mut self, v: f32) -> bool {
        if v > 0.0 && v.is_finite() {
            self.incremental_tab_stop = v;
            true
        } else {
            false
        }
    }

    pub fn set_trimming(&mut self, t: Trimming) -> bool {
        if t.granularity <= trimming_granularity::WORD {
            self.trimming = t;
            true
        } else {
            false
        }
    }

    pub fn set_line_spacing(&mut self, method: u32, line_spacing: f32, baseline: f32) -> bool {
        if method > line_spacing_method::PROPORTIONAL {
            return false;
        }
        if method != line_spacing_method::DEFAULT
            && (line_spacing.is_nan() || line_spacing <= 0.0 || !baseline.is_finite())
        {
            return false;
        }
        self.line_spacing_method = method;
        self.line_spacing = line_spacing;
        self.baseline = baseline;
        true
    }
}

// ----- Layout output structs (exact `dwrite.h` layouts)

/// `DWRITE_TEXT_RANGE` (`dwrite.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextRange {
    pub start_position: u32,
    pub length: u32,
}

impl TextRange {
    pub fn contains(&self, pos: u32) -> bool {
        let end = self.start_position.saturating_add(self.length);
        pos >= self.start_position && pos < end
    }

    pub fn end(&self) -> u32 {
        self.start_position.saturating_add(self.length)
    }
}

/// `DWRITE_TEXT_METRICS` (`dwrite.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextMetrics {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub width_including_trailing_whitespace: f32,
    pub height: f32,
    pub layout_width: f32,
    pub layout_height: f32,
    pub max_bidi_reordering_depth: u32,
    pub line_count: u32,
}

/// `DWRITE_OVERHANG_METRICS` (`dwrite.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OverhangMetrics {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// `DWRITE_LINE_METRICS` (`dwrite.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LineMetrics {
    pub length: u32,
    pub trailing_whitespace_length: u32,
    pub newline_length: u32,
    pub height: f32,
    pub baseline: f32,
    pub is_trimmed: i32,
}

/// `DWRITE_CLUSTER_METRICS` (`dwrite.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClusterMetrics {
    pub width: f32,
    pub length: u16,
    /// Bitfield in `dwrite.h`:
    /// bit 0: `canWrapLineAfter`
    /// bit 1: `isWhitespace`
    /// bit 2: `isNewline`
    /// bit 3: `isSoftHyphen`
    /// bit 4: `isRightToLeft`
    pub flags: u16,
}

impl ClusterMetrics {
    pub const CAN_WRAP_LINE_AFTER: u16 = 1 << 0;
    pub const IS_WHITESPACE: u16 = 1 << 1;
    pub const IS_NEWLINE: u16 = 1 << 2;
    pub const IS_SOFT_HYPHEN: u16 = 1 << 3;
    pub const IS_RIGHT_TO_LEFT: u16 = 1 << 4;
}

/// `DWRITE_HIT_TEST_METRICS` (`dwrite.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HitTestMetrics {
    pub text_position: u32,
    pub length: u32,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub bidi_level: u32,
    pub is_text: i32,
    pub is_trimmed: i32,
}

/// One placed glyph run produced by layout for `IDWriteTextRenderer::DrawGlyphRun`.
#[derive(Clone, Debug)]
pub struct LayoutRun {
    /// Index identifying which style/face span this run belongs to.
    pub style_id: usize,
    pub text_position: u32,
    pub text_length: u32,
    pub baseline_x: f32,
    pub baseline_y: f32,
    pub em_size: f32,
    pub glyph_indices: Vec<u16>,
    pub glyph_advances: Vec<f32>,
    pub glyph_offsets: Vec<(f32, f32)>,
    pub underline: bool,
    pub strikethrough: bool,
    pub width: f32,
    pub line_height: f32,
    pub baseline: f32,
}

/// Metrics provider for a single character/cluster during layout.
pub trait GlyphProvider {
    /// Map a Unicode code point to `(style_id, glyph_id, advance_dips, em_size, font_metrics)`.
    fn measure_char(&self, text_pos: u32, code_point: u32) -> CharMeasurement;
}

#[derive(Clone, Copy, Debug)]
pub struct CharMeasurement {
    pub style_id: usize,
    pub glyph_id: u16,
    pub advance: f32,
    pub em_size: f32,
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    pub underline: bool,
    pub strikethrough: bool,
}

/// Simple font-backed [`GlyphProvider`] using a single sfnt font.
#[derive(Debug)]
pub struct SingleFontProvider<'a> {
    pub sfnt: Sfnt<'a>,
    pub cmap: Cmap<'a>,
    pub info: &'a FaceInfo,
    pub em_size: f32,
    pub style_id: usize,
    pub underline: bool,
    pub strikethrough: bool,
}

impl<'a> SingleFontProvider<'a> {
    pub fn new(bytes: &'a [u8], face_index: u32, info: &'a FaceInfo, em_size: f32) -> Option<Self> {
        let sfnt = Sfnt::parse(bytes, face_index)?;
        let cmap = Cmap::of(&sfnt);
        Some(Self { sfnt, cmap, info, em_size, style_id: 0, underline: false, strikethrough: false })
    }
}

impl GlyphProvider for SingleFontProvider<'_> {
    fn measure_char(&self, _text_pos: u32, code_point: u32) -> CharMeasurement {
        let upem = f32::from(self.info.metrics.design_units_per_em.max(1));
        let scale = self.em_size / upem;
        let glyph_id = self.cmap.glyph(code_point);
        let adv = if code_point == b'\r' as u32 || code_point == b'\n' as u32 {
            0.0
        } else {
            f32::from(advance(&self.sfnt, glyph_id)) * scale
        };
        CharMeasurement {
            style_id: self.style_id,
            glyph_id,
            advance: adv,
            em_size: self.em_size,
            ascent: f32::from(self.info.metrics.ascent) * scale,
            descent: f32::from(self.info.metrics.descent) * scale,
            line_gap: f32::from(self.info.metrics.line_gap) * scale,
            underline: self.underline,
            strikethrough: self.strikethrough,
        }
    }
}

/// Fallback provider when no font is available (predictable monospace metrics).
#[derive(Clone, Copy, Debug)]
pub struct FallbackProvider {
    pub em_size: f32,
}

impl GlyphProvider for FallbackProvider {
    fn measure_char(&self, _text_pos: u32, code_point: u32) -> CharMeasurement {
        let adv = if code_point == b'\r' as u32 || code_point == b'\n' as u32 { 0.0 } else { self.em_size * 0.6 };
        CharMeasurement {
            style_id: 0,
            glyph_id: if code_point < 0x10000 { code_point as u16 } else { 0 },
            advance: adv,
            em_size: self.em_size,
            ascent: self.em_size * 0.8,
            descent: self.em_size * 0.2,
            line_gap: self.em_size * 0.1,
            underline: false,
            strikethrough: false,
        }
    }
}

// ----- Computed layout result

#[derive(Clone, Debug)]
struct ClusterInfo {
    text_pos: u32,
    utf16_len: u16,
    code_point: u32,
    is_whitespace: bool,
    is_newline: bool,
    is_soft_hyphen: bool,
    can_wrap_after: bool,
    meas: CharMeasurement,
}

#[derive(Clone, Debug)]
struct LineSpan {
    cluster_start: usize,
    cluster_end: usize,
    text_start: u32,
    text_len: u32,
    trailing_ws_len: u32,
    newline_len: u32,
    width: f32,
    width_with_trailing: f32,
    height: f32,
    baseline: f32,
    top: f32,
    left: f32,
}

type ClusterPos = (usize, u32, u16, f32, f32, f32, f32, bool);

/// Result of laying out UTF-16 text within `(max_width, max_height)`.
#[derive(Clone, Debug)]
pub struct LayoutResult {
    pub text_len: u32,
    pub metrics: TextMetrics,
    pub overhangs: OverhangMetrics,
    pub lines: Vec<LineMetrics>,
    pub clusters: Vec<ClusterMetrics>,
    pub runs: Vec<LayoutRun>,
    cluster_pos: Vec<ClusterPos>, // (line, pos, len, left, top, width, height, is_newline)
    line_bounds: Vec<(f32, f32, f32, f32, u32, u32)>, // (left, top, width, height, text_start, text_len)
}

fn is_whitespace_cp(cp: u32) -> bool {
    matches!(cp, 0x09 | 0x0B | 0x0C | 0x20 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000)
}

fn decode_clusters(text: &[u16], provider: &dyn GlyphProvider) -> Vec<ClusterInfo> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < text.len() {
        let pos = i as u32;
        let u = text[i];
        // Handle CRLF as a single newline cluster of length 2.
        if u == 0x000D && i + 1 < text.len() && text[i + 1] == 0x000A {
            let meas = provider.measure_char(pos, 0x000A);
            out.push(ClusterInfo {
                text_pos: pos,
                utf16_len: 2,
                code_point: 0x000A,
                is_whitespace: false,
                is_newline: true,
                is_soft_hyphen: false,
                can_wrap_after: false,
                meas,
            });
            i += 2;
            continue;
        }
        let (cp, len) = if (0xD800..=0xDBFF).contains(&u) && i + 1 < text.len() {
            let lo = text[i + 1];
            if (0xDC00..=0xDFFF).contains(&lo) {
                (0x10000 + ((u32::from(u) - 0xD800) << 10) + (u32::from(lo) - 0xDC00), 2)
            } else {
                (u32::from(u), 1)
            }
        } else {
            (u32::from(u), 1)
        };
        let is_nl = cp == 0x000A || cp == 0x000D || cp == 0x2028 || cp == 0x2029;
        let is_ws = !is_nl && is_whitespace_cp(cp);
        let is_sh = cp == 0x00AD;
        let can_wrap = is_ws || is_sh || cp == b'-' as u32 || cp == b'/' as u32;
        let meas = provider.measure_char(pos, cp);
        out.push(ClusterInfo {
            text_pos: pos,
            utf16_len: len as u16,
            code_point: cp,
            is_whitespace: is_ws,
            is_newline: is_nl,
            is_soft_hyphen: is_sh,
            can_wrap_after: can_wrap,
            meas,
        });
        i += len;
    }
    out
}

fn default_line_metrics(format: &TextFormatData, clusters: &[ClusterInfo]) -> (f32, f32) {
    let (mut max_asc, mut max_desc, mut max_gap) = (0.0f32, 0.0f32, 0.0f32);
    for c in clusters {
        if c.meas.ascent > max_asc {
            max_asc = c.meas.ascent;
        }
        if c.meas.descent > max_desc {
            max_desc = c.meas.descent;
        }
        if c.meas.line_gap > max_gap {
            max_gap = c.meas.line_gap;
        }
    }
    if max_asc + max_desc <= 0.0 {
        max_asc = format.font_size * 0.8;
        max_desc = format.font_size * 0.2;
        max_gap = format.font_size * 0.1;
    }
    let natural_h = max_asc + max_desc + max_gap.max(0.0);
    match format.line_spacing_method {
        line_spacing_method::UNIFORM => (format.line_spacing, format.baseline),
        line_spacing_method::PROPORTIONAL => (natural_h * format.line_spacing, max_asc * format.baseline),
        _ => (natural_h, max_asc),
    }
}

/// Lay out UTF-16 `text` using `format`, `(max_width, max_height)` and `provider`.
pub fn layout_text(
    text: &[u16],
    format: &TextFormatData,
    max_width: f32,
    max_height: f32,
    provider: &dyn GlyphProvider,
) -> LayoutResult {
    let clusters = decode_clusters(text, provider);
    let cluster_metrics: Vec<ClusterMetrics> = clusters
        .iter()
        .map(|c| {
            let mut flags = 0u16;
            if c.can_wrap_after {
                flags |= ClusterMetrics::CAN_WRAP_LINE_AFTER;
            }
            if c.is_whitespace {
                flags |= ClusterMetrics::IS_WHITESPACE;
            }
            if c.is_newline {
                flags |= ClusterMetrics::IS_NEWLINE;
            }
            if c.is_soft_hyphen {
                flags |= ClusterMetrics::IS_SOFT_HYPHEN;
            }
            ClusterMetrics { width: c.meas.advance, length: c.utf16_len, flags }
        })
        .collect();

    let wrapping = format.word_wrapping != word_wrapping::NO_WRAP && max_width.is_finite();
    let allow_char_break =
        matches!(format.word_wrapping, word_wrapping::WRAP | word_wrapping::EMERGENCY_BREAK | word_wrapping::CHARACTER);
    let char_break_only = format.word_wrapping == word_wrapping::CHARACTER;

    // 1. Break clusters into lines.
    let mut raw_lines: Vec<(usize, usize)> = Vec::new();
    let mut line_start = 0usize;
    let mut line_w = 0.0f32;
    let mut last_break: Option<usize> = None;
    let mut i = 0usize;
    while i < clusters.len() {
        let c = &clusters[i];
        if c.is_newline {
            raw_lines.push((line_start, i + 1));
            i += 1;
            line_start = i;
            line_w = 0.0;
            last_break = None;
            continue;
        }
        let adv = if c.code_point == 0x09 {
            let tab = format.incremental_tab_stop.max(1.0);
            let next = floor(line_w / tab) * tab + tab;
            next - line_w
        } else {
            c.meas.advance
        };
        if wrapping && !c.is_whitespace && line_w + adv > max_width && i > line_start {
            if !char_break_only && let Some(brk) = last_break {
                raw_lines.push((line_start, brk));
                i = brk;
                line_start = i;
                line_w = 0.0;
                last_break = None;
                continue;
            } else if allow_char_break {
                raw_lines.push((line_start, i));
                line_start = i;
                line_w = 0.0;
                last_break = None;
                continue;
            }
        }
        line_w += adv;
        if c.can_wrap_after {
            last_break = Some(i + 1);
        }
        i += 1;
    }
    // Always emit the final line (empty text still has 1 line in DirectWrite).
    if line_start < clusters.len() || raw_lines.is_empty() || clusters.last().is_some_and(|c| c.is_newline) {
        raw_lines.push((line_start, clusters.len()));
    }

    // 2. Measure each line.
    let empty_meas = provider.measure_char(0, b' ' as u32);
    let mut spans: Vec<LineSpan> = Vec::with_capacity(raw_lines.len());
    let mut total_h = 0.0f32;
    for (s, e) in raw_lines {
        let slice = &clusters[s..e];
        let (lh, base) = if slice.is_empty() {
            let (mut a, mut d, mut g) = (empty_meas.ascent, empty_meas.descent, empty_meas.line_gap);
            if a + d <= 0.0 {
                a = format.font_size * 0.8;
                d = format.font_size * 0.2;
                g = format.font_size * 0.1;
            }
            match format.line_spacing_method {
                line_spacing_method::UNIFORM => (format.line_spacing, format.baseline),
                line_spacing_method::PROPORTIONAL => ((a + d + g.max(0.0)) * format.line_spacing, a * format.baseline),
                _ => (a + d + g.max(0.0), a),
            }
        } else {
            default_line_metrics(format, slice)
        };

        let text_start = if s < clusters.len() { clusters[s].text_pos } else { text.len() as u32 };
        let text_len: u32 = slice.iter().map(|c| u32::from(c.utf16_len)).sum();
        let newline_len: u32 = slice.iter().rev().take_while(|c| c.is_newline).map(|c| u32::from(c.utf16_len)).sum();
        let trailing_ws_len: u32 = slice
            .iter()
            .rev()
            .skip_while(|c| c.is_newline)
            .take_while(|c| c.is_whitespace)
            .map(|c| u32::from(c.utf16_len))
            .sum();

        // Widths: with and without trailing whitespace/newline.
        let mut w_all = 0.0f32;
        let mut w_trim = 0.0f32;
        let mut non_ws_end = slice.len();
        while non_ws_end > 0 && (slice[non_ws_end - 1].is_newline || slice[non_ws_end - 1].is_whitespace) {
            non_ws_end -= 1;
        }
        for (idx, c) in slice.iter().enumerate() {
            if c.is_newline {
                continue;
            }
            let adv = if c.code_point == 0x09 {
                let tab = format.incremental_tab_stop.max(1.0);
                let next = floor(w_all / tab) * tab + tab;
                next - w_all
            } else {
                c.meas.advance
            };
            w_all += adv;
            if idx < non_ws_end {
                w_trim = w_all;
            }
        }

        spans.push(LineSpan {
            cluster_start: s,
            cluster_end: e,
            text_start,
            text_len,
            trailing_ws_len,
            newline_len,
            width: w_trim,
            width_with_trailing: w_all,
            height: lh,
            baseline: base,
            top: total_h,
            left: 0.0,
        });
        total_h += lh;
    }

    // 3. Apply paragraph alignment (vertical) and text alignment (horizontal).
    let top_offset = if max_height.is_finite() {
        match format.paragraph_alignment {
            paragraph_alignment::FAR => max_height - total_h,
            paragraph_alignment::CENTER => (max_height - total_h) * 0.5,
            _ => 0.0,
        }
    } else {
        0.0
    };
    let mut min_left = f32::INFINITY;
    let mut max_width_used = 0.0f32;
    let mut max_width_trailing = 0.0f32;

    for sp in &mut spans {
        sp.top += top_offset;
        sp.left = if max_width.is_finite() {
            match format.text_alignment {
                text_alignment::TRAILING => max_width - sp.width,
                text_alignment::CENTER => (max_width - sp.width) * 0.5,
                _ => 0.0,
            }
        } else {
            0.0
        };
        if sp.left < min_left {
            min_left = sp.left;
        }
        if sp.width > max_width_used {
            max_width_used = sp.width;
        }
        if sp.width_with_trailing > max_width_trailing {
            max_width_trailing = sp.width_with_trailing;
        }
    }
    if !min_left.is_finite() {
        min_left = 0.0;
    }

    // 4. Build line metrics, hit-test tables, and glyph runs.
    let mut line_metrics = Vec::with_capacity(spans.len());
    let mut line_bounds = Vec::with_capacity(spans.len());
    let mut cluster_pos = Vec::with_capacity(clusters.len());
    let mut runs: Vec<LayoutRun> = Vec::new();

    for (line_idx, sp) in spans.iter().enumerate() {
        line_metrics.push(LineMetrics {
            length: sp.text_len,
            trailing_whitespace_length: sp.trailing_ws_len,
            newline_length: sp.newline_len,
            height: sp.height,
            baseline: sp.baseline,
            is_trimmed: 0,
        });
        line_bounds.push((sp.left, sp.top, sp.width, sp.height, sp.text_start, sp.text_len));

        let mut pen_x = sp.left;
        let baseline_y = sp.top + sp.baseline;
        let mut cur_run: Option<LayoutRun> = None;

        for c in &clusters[sp.cluster_start..sp.cluster_end] {
            let adv = if c.is_newline {
                0.0
            } else if c.code_point == 0x09 {
                let tab = format.incremental_tab_stop.max(1.0);
                let rel = pen_x - sp.left;
                let next = floor(rel / tab) * tab + tab;
                next - rel
            } else {
                c.meas.advance
            };
            cluster_pos.push((line_idx, c.text_pos, c.utf16_len, pen_x, sp.top, adv, sp.height, c.is_newline));

            if !c.is_newline {
                let can_merge = cur_run.as_ref().is_some_and(|r| {
                    r.style_id == c.meas.style_id
                        && (r.em_size - c.meas.em_size).abs() < 1e-4
                        && r.underline == c.meas.underline
                        && r.strikethrough == c.meas.strikethrough
                });
                if !can_merge {
                    if let Some(prev) = cur_run.take() {
                        runs.push(prev);
                    }
                    cur_run = Some(LayoutRun {
                        style_id: c.meas.style_id,
                        text_position: c.text_pos,
                        text_length: 0,
                        baseline_x: pen_x,
                        baseline_y,
                        em_size: c.meas.em_size,
                        glyph_indices: Vec::new(),
                        glyph_advances: Vec::new(),
                        glyph_offsets: Vec::new(),
                        underline: c.meas.underline,
                        strikethrough: c.meas.strikethrough,
                        width: 0.0,
                        line_height: sp.height,
                        baseline: sp.baseline,
                    });
                }
                if let Some(r) = cur_run.as_mut() {
                    r.text_length += u32::from(c.utf16_len);
                    r.glyph_indices.push(c.meas.glyph_id);
                    r.glyph_advances.push(adv);
                    r.glyph_offsets.push((0.0, 0.0));
                    r.width += adv;
                }
            }
            pen_x += adv;
        }
        if let Some(r) = cur_run {
            runs.push(r);
        }
    }

    let left_overhang = if min_left < 0.0 { -min_left } else { 0.0 };
    let top_overhang = if top_offset < 0.0 { -top_offset } else { 0.0 };
    let right_overhang = if max_width.is_finite() { (min_left + max_width_used - max_width).max(0.0) } else { 0.0 };
    let bottom_overhang = if max_height.is_finite() { (top_offset + total_h - max_height).max(0.0) } else { 0.0 };

    let metrics = TextMetrics {
        left: min_left,
        top: top_offset,
        width: max_width_used,
        width_including_trailing_whitespace: max_width_trailing,
        height: total_h,
        layout_width: max_width,
        layout_height: max_height,
        max_bidi_reordering_depth: 1,
        line_count: spans.len() as u32,
    };

    let overhangs =
        OverhangMetrics { left: left_overhang, top: top_overhang, right: right_overhang, bottom: bottom_overhang };

    LayoutResult {
        text_len: text.len() as u32,
        metrics,
        overhangs,
        lines: line_metrics,
        clusters: cluster_metrics,
        runs,
        cluster_pos,
        line_bounds,
    }
}

impl LayoutResult {
    /// `IDWriteTextLayout::DetermineMinWidth`: width of the widest unbreakable word.
    pub fn min_width(&self) -> f32 {
        let mut max_word = 0.0f32;
        let mut cur = 0.0f32;
        for c in &self.clusters {
            if c.flags & (ClusterMetrics::IS_WHITESPACE | ClusterMetrics::IS_NEWLINE) != 0 {
                if cur > max_word {
                    max_word = cur;
                }
                cur = 0.0;
            } else {
                cur += c.width;
                if c.flags & ClusterMetrics::CAN_WRAP_LINE_AFTER != 0 {
                    if cur > max_word {
                        max_word = cur;
                    }
                    cur = 0.0;
                }
            }
        }
        if cur > max_word { cur } else { max_word }
    }

    /// `IDWriteTextLayout::HitTestPoint`.
    pub fn hit_test_point(&self, px: f32, py: f32) -> (bool, bool, HitTestMetrics) {
        if self.line_bounds.is_empty() {
            return (
                false,
                false,
                HitTestMetrics {
                    text_position: 0,
                    length: 1,
                    left: self.metrics.left,
                    top: self.metrics.top,
                    width: 0.0,
                    height: self.metrics.height,
                    bidi_level: 0,
                    is_text: 0,
                    is_trimmed: 0,
                },
            );
        }

        // Find the line whose vertical span contains `py`, or clamp to nearest.
        let mut line_idx = 0usize;
        for (i, &(_, top, _, h, _, _)) in self.line_bounds.iter().enumerate() {
            if py < top {
                line_idx = i;
                break;
            }
            line_idx = i;
            if py < top + h {
                break;
            }
        }
        let (ll, lt, lw, lh, lstart, _) = self.line_bounds[line_idx];
        let in_y = py >= lt && py < lt + lh;
        let in_x = px >= ll && px <= ll + lw;

        let line_clusters: Vec<_> = self.cluster_pos.iter().filter(|c| c.0 == line_idx && !c.7).copied().collect();
        if line_clusters.is_empty() {
            return (
                false,
                false,
                HitTestMetrics {
                    text_position: lstart,
                    length: 1,
                    left: ll,
                    top: lt,
                    width: 0.0,
                    height: lh,
                    bidi_level: 0,
                    is_text: 0,
                    is_trimmed: 0,
                },
            );
        }

        // Check before first cluster.
        let first = line_clusters[0];
        if px < first.3 {
            return (
                false,
                false,
                HitTestMetrics {
                    text_position: first.1,
                    length: u32::from(first.2),
                    left: first.3,
                    top: first.4,
                    width: first.5,
                    height: first.6,
                    bidi_level: 0,
                    is_text: 1,
                    is_trimmed: 0,
                },
            );
        }

        // Find the cluster containing `px`.
        for c in &line_clusters {
            if px >= c.3 && px < c.3 + c.5 {
                let trailing = px >= c.3 + c.5 * 0.5;
                return (
                    trailing,
                    in_y && in_x,
                    HitTestMetrics {
                        text_position: c.1,
                        length: u32::from(c.2),
                        left: c.3,
                        top: c.4,
                        width: c.5,
                        height: c.6,
                        bidi_level: 0,
                        is_text: 1,
                        is_trimmed: 0,
                    },
                );
            }
        }

        // Past the end of the line.
        let last = *line_clusters.last().unwrap();
        (
            true,
            false,
            HitTestMetrics {
                text_position: last.1,
                length: u32::from(last.2),
                left: last.3,
                top: last.4,
                width: last.5,
                height: last.6,
                bidi_level: 0,
                is_text: 1,
                is_trimmed: 0,
            },
        )
    }

    /// `IDWriteTextLayout::HitTestTextPosition`.
    pub fn hit_test_text_position(&self, text_position: u32, is_trailing_hit: bool) -> (f32, f32, HitTestMetrics) {
        // Find matching cluster.
        for c in &self.cluster_pos {
            let end = c.1 + u32::from(c.2);
            if text_position >= c.1 && text_position < end {
                let x = if is_trailing_hit { c.3 + c.5 } else { c.3 };
                return (
                    x,
                    c.4,
                    HitTestMetrics {
                        text_position: c.1,
                        length: u32::from(c.2),
                        left: c.3,
                        top: c.4,
                        width: c.5,
                        height: c.6,
                        bidi_level: 0,
                        is_text: i32::from(!c.7),
                        is_trimmed: 0,
                    },
                );
            }
        }
        // End of text or empty text.
        if let Some(last) = self.cluster_pos.last() {
            let x = last.3 + last.5;
            return (
                x,
                last.4,
                HitTestMetrics {
                    text_position: self.text_len,
                    length: 1,
                    left: x,
                    top: last.4,
                    width: 0.0,
                    height: last.6,
                    bidi_level: 0,
                    is_text: 0,
                    is_trimmed: 0,
                },
            );
        }
        (
            self.metrics.left,
            self.metrics.top,
            HitTestMetrics {
                text_position: 0,
                length: 1,
                left: self.metrics.left,
                top: self.metrics.top,
                width: 0.0,
                height: self.metrics.height,
                bidi_level: 0,
                is_text: 0,
                is_trimmed: 0,
            },
        )
    }

    /// `IDWriteTextLayout::HitTestTextRange`.
    pub fn hit_test_text_range(&self, start: u32, length: u32, origin_x: f32, origin_y: f32) -> Vec<HitTestMetrics> {
        if length == 0 {
            return Vec::new();
        }
        let end = start.saturating_add(length);
        let mut out = Vec::new();
        for (line_idx, &(_, lt, _, lh, _, _)) in self.line_bounds.iter().enumerate() {
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut first_pos = 0u32;
            let mut last_end = 0u32;
            let mut found = false;
            for c in self.cluster_pos.iter().filter(|c| c.0 == line_idx) {
                let c_end = c.1 + u32::from(c.2);
                if c.1 < end && c_end > start {
                    if !found {
                        first_pos = c.1.max(start);
                        found = true;
                    }
                    last_end = c_end.min(end);
                    min_x = min_x.min(c.3);
                    max_x = max_x.max(c.3 + c.5);
                }
            }
            if found {
                out.push(HitTestMetrics {
                    text_position: first_pos,
                    length: last_end.saturating_sub(first_pos),
                    left: origin_x + min_x,
                    top: origin_y + lt,
                    width: (max_x - min_x).max(0.0),
                    height: lh,
                    bidi_level: 0,
                    is_text: 1,
                    is_trimmed: 0,
                });
            }
        }
        out
    }
}

/// Compute glyph origins for `IDWriteFactory4::ComputeGlyphOrigins`.
pub fn compute_glyph_origins(
    baseline_origin: (f32, f32),
    advances: Option<&[f32]>,
    offsets: Option<&[(f32, f32)]>,
    count: usize,
    rtl: bool,
) -> Vec<(f32, f32)> {
    let mut out = Vec::with_capacity(count);
    let mut pen = baseline_origin.0;
    let base_y = baseline_origin.1;
    for i in 0..count {
        let adv = advances.and_then(|a| a.get(i)).copied().unwrap_or(0.0);
        let (ox, oy) = offsets.and_then(|o| o.get(i)).copied().unwrap_or((0.0, 0.0));
        let x = if rtl { pen - adv - ox } else { pen + ox };
        out.push((x, base_y - oy));
        pen = if rtl { pen - adv } else { pen + adv };
    }
    out
}

#[allow(dead_code)]
const _: u32 = STYLE_NORMAL;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::face::FaceInfo;
    use crate::testfont;
    use alloc::vec;

    fn utf16_of(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn typography_round_trip() {
        let mut t = Typography::new();
        assert_eq!(t.feature_count(), 0);
        assert!(t.feature(0).is_none());
        let f1 = FontFeature { name_tag: u32::from_le_bytes(*b"liga"), parameter: 1 };
        let f2 = FontFeature { name_tag: u32::from_le_bytes(*b"kern"), parameter: 0 };
        t.add_feature(f1);
        t.add_feature(f2);
        assert_eq!(t.feature_count(), 2);
        assert_eq!(t.feature(0), Some(f1));
        assert_eq!(t.feature(1), Some(f2));
        assert_eq!(t.feature(2), None);
    }

    #[test]
    fn text_format_validation() {
        assert!(TextFormatData::new(utf16_of("Arial"), 400, 0, 5, 0.0, utf16_of("en-us")).is_none());
        assert!(TextFormatData::new(utf16_of("Arial"), 400, 0, 5, -12.0, utf16_of("en-us")).is_none());
        assert!(TextFormatData::new(utf16_of("Arial"), 0, 0, 5, 12.0, utf16_of("en-us")).is_none());
        assert!(TextFormatData::new(utf16_of("Arial"), 1000, 0, 5, 12.0, utf16_of("en-us")).is_none());
        assert!(TextFormatData::new(utf16_of("Arial"), 400, 3, 5, 12.0, utf16_of("en-us")).is_none());
        assert!(TextFormatData::new(utf16_of("Arial"), 400, 0, 10, 12.0, utf16_of("en-us")).is_none());
        let mut fmt = TextFormatData::new(utf16_of("Arial"), 400, 0, 5, 16.0, utf16_of("en-us")).unwrap();
        assert!(fmt.set_text_alignment(text_alignment::CENTER));
        assert!(!fmt.set_text_alignment(99));
        assert!(fmt.set_paragraph_alignment(paragraph_alignment::FAR));
        assert!(!fmt.set_paragraph_alignment(99));
        assert!(fmt.set_word_wrapping(word_wrapping::NO_WRAP));
        assert!(!fmt.set_word_wrapping(99));
        assert!(fmt.set_line_spacing(line_spacing_method::UNIFORM, 20.0, 16.0));
        assert!(!fmt.set_line_spacing(line_spacing_method::UNIFORM, -1.0, 16.0));
    }

    #[test]
    fn wrapping_and_newlines_with_fallback() {
        let fmt = TextFormatData::new(utf16_of("Mono"), 400, 0, 5, 10.0, utf16_of("en-us")).unwrap();
        let prov = FallbackProvider { em_size: 10.0 }; // 6.0 DIPs per char
        // "Hello world\nNext"
        let text = utf16_of("Hello world\nNext");
        // Width 40 fits "Hello " (36), wraps "world" (30), newline, "Next" (24).
        let res = layout_text(&text, &fmt, 40.0, 200.0, &prov);
        assert_eq!(res.metrics.line_count, 3);
        assert_eq!(res.lines[0].length, 6); // "Hello "
        assert_eq!(res.lines[0].trailing_whitespace_length, 1);
        assert_eq!(res.lines[1].length, 6); // "world\n"
        assert_eq!(res.lines[1].newline_length, 1);
        assert_eq!(res.lines[2].length, 4); // "Next"
        assert_eq!(res.lines[2].newline_length, 0);
        assert!((res.metrics.width - 30.0).abs() < 1e-3);
        assert!((res.metrics.width_including_trailing_whitespace - 36.0).abs() < 1e-3);
        assert!(res.min_width() >= 30.0);
        // Single trailing word with no whitespace.
        let single = layout_text(&utf16_of("WideWord"), &fmt, 200.0, 100.0, &prov);
        assert!((single.min_width() - 48.0).abs() < 1e-3);
    }

    #[test]
    fn crlf_and_no_wrap() {
        let mut fmt = TextFormatData::new(utf16_of("Mono"), 400, 0, 5, 10.0, utf16_of("en-us")).unwrap();
        fmt.set_word_wrapping(word_wrapping::NO_WRAP);
        let prov = FallbackProvider { em_size: 10.0 };
        let text = utf16_of("One Two Three\r\nFour");
        let res = layout_text(&text, &fmt, 20.0, 100.0, &prov);
        assert_eq!(res.metrics.line_count, 2);
        assert_eq!(res.lines[0].newline_length, 2);
        assert!((res.lines[0].height - 11.0).abs() < 1e-3);
        assert_eq!(res.runs.len(), 2);
        assert_eq!(res.runs[0].text_length, 13);
        assert_eq!(res.runs[1].text_length, 4);
    }

    #[test]
    fn hit_testing_point_and_position() {
        let fmt = TextFormatData::new(utf16_of("Mono"), 400, 0, 5, 10.0, utf16_of("en-us")).unwrap();
        let prov = FallbackProvider { em_size: 10.0 }; // 6 DIPs/char, 11 DIPs/line
        let text = utf16_of("ABCD\nEFGH");
        let res = layout_text(&text, &fmt, 100.0, 100.0, &prov);

        // Middle-leading of 'B' (x=7, y=5)
        let (trailing, inside, m) = res.hit_test_point(7.0, 5.0);
        assert!(inside);
        assert!(!trailing);
        assert_eq!(m.text_position, 1);

        // Middle-trailing of 'B' (x=11, y=5)
        let (trailing, inside, m) = res.hit_test_point(11.0, 5.0);
        assert!(inside);
        assert!(trailing);
        assert_eq!(m.text_position, 1);

        // Line 2 'G' (pos = 7, x = 12..18, y = 11..22)
        let (trailing, inside, m) = res.hit_test_point(13.0, 15.0);
        assert!(inside);
        assert!(!trailing);
        assert_eq!(m.text_position, 7);

        let (x, y, hm) = res.hit_test_text_position(7, false);
        assert!((x - 12.0).abs() < 1e-3);
        assert!((y - 11.0).abs() < 1e-3);
        assert_eq!(hm.text_position, 7);

        let (x_trail, _, _) = res.hit_test_text_position(7, true);
        assert!((x_trail - 18.0).abs() < 1e-3);

        // Range across both lines.
        let rects = res.hit_test_text_range(2, 5, 10.0, 20.0);
        assert_eq!(rects.len(), 2);
        assert_eq!(rects[0].text_position, 2);
        assert_eq!(rects[1].text_position, 5);
        assert!((rects[0].top - 20.0).abs() < 1e-3);
        assert!((rects[1].top - 31.0).abs() < 1e-3);
    }

    #[test]
    fn alignment_center_and_far() {
        let mut fmt = TextFormatData::new(utf16_of("Mono"), 400, 0, 5, 10.0, utf16_of("en-us")).unwrap();
        fmt.set_text_alignment(text_alignment::CENTER);
        fmt.set_paragraph_alignment(paragraph_alignment::CENTER);
        let prov = FallbackProvider { em_size: 10.0 };
        let res = layout_text(&utf16_of("AB"), &fmt, 100.0, 51.0, &prov);
        // Width 12 centered in 100 -> left = 44. Height 11 centered in 51 -> top = 20.
        assert!((res.metrics.left - 44.0).abs() < 1e-3);
        assert!((res.metrics.top - 20.0).abs() < 1e-3);
        assert!((res.runs[0].baseline_x - 44.0).abs() < 1e-3);
    }

    #[test]
    fn single_font_provider_produces_real_glyph_indices() {
        let bytes = testfont::build(&testfont::Spec::default());
        let info = FaceInfo::parse(&bytes, 0).expect("parse test font");
        let prov = SingleFontProvider::new(&bytes, 0, &info, 20.0).expect("provider");
        let fmt = TextFormatData::new(utf16_of("Test"), 400, 0, 5, 20.0, utf16_of("en-us")).unwrap();
        let text = utf16_of("AO");
        let res = layout_text(&text, &fmt, 200.0, 100.0, &prov);
        assert_eq!(res.runs.len(), 1);
        assert_eq!(res.runs[0].glyph_indices.len(), 2);
        assert_ne!(res.runs[0].glyph_indices[0], 0);
        assert!(res.runs[0].glyph_advances[0] > 0.0);
        assert!(res.metrics.height > 0.0);
    }

    #[test]
    fn compute_glyph_origins_ltr_and_rtl() {
        let ltr = compute_glyph_origins((10.0, 20.0), Some(&[5.0, 7.0]), None, 2, false);
        assert_eq!(ltr, vec![(10.0, 20.0), (15.0, 20.0)]);
        let rtl = compute_glyph_origins((100.0, 20.0), Some(&[5.0, 7.0]), Some(&[(1.0, 2.0), (0.0, 0.0)]), 2, true);
        assert_eq!(rtl, vec![(94.0, 18.0), (88.0, 20.0)]);
    }
}
