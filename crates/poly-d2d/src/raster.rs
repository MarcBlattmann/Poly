//! Software CPU BGRA8 Direct2D render target (`ID2D1RenderTarget`).

use alloc::vec;
use alloc::vec::Vec;

use crate::bitmap::{AlphaMode, Bitmap, InterpolationMode};
use crate::brush::{Brush, ExtendMode, GradientStops};
use crate::geometry::{FillMode, Geometry};
use crate::math::{
    ColorF, Ellipse, Matrix3x2F, Point2F, RectF, RectU, RoundedRect, SizeF, SizeU, blend_premul_bgra8,
    blend_premul_u32, blend_premul_u32_branchless, blend_premul_u32_hoisted, ceil_f32, clamp01, div255, float_to_u8,
    floor_f32, mul_div255_pair, premul_f32_to_bgra_u32, scale_bgra_u32,
};
use crate::stroke::{StrokeStyle, expand_stroke};

/// `D2D1_ANTIALIAS_MODE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AntialiasMode {
    PerPrimitive = 0,
    Aliased = 1,
}

impl AntialiasMode {
    pub fn from_u32(v: u32) -> Self {
        if v == 1 { Self::Aliased } else { Self::PerPrimitive }
    }
}

/// `D2D1_TEXT_ANTIALIAS_MODE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAntialiasMode {
    Default = 0,
    ClearType = 1,
    Grayscale = 2,
    Aliased = 3,
}

impl TextAntialiasMode {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::ClearType,
            2 => Self::Grayscale,
            3 => Self::Aliased,
            _ => Self::Default,
        }
    }
}

/// Integer pixel clip rectangle `[left, top, right, bottom)` in device space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ClipRect {
    pub fn empty() -> Self {
        Self { left: 0, top: 0, right: 0, bottom: 0 }
    }

    pub fn is_empty(self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    pub fn intersect(self, other: Self) -> Self {
        let left = self.left.max(other.left);
        let top = self.top.max(other.top);
        let right = self.right.min(other.right);
        let bottom = self.bottom.min(other.bottom);
        if right <= left || bottom <= top { Self::empty() } else { Self { left, top, right, bottom } }
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

#[derive(Clone, Debug)]
struct LayerFrame {
    clip: ClipRect,
    opacity: f32,
}

/// Fill a tightly-packed BGRA8 byte slice (length a multiple of 4) with a solid `u32` pixel.
#[inline]
fn fill_u32_span(dst: &mut [u8], px: u32) {
    #[cfg(target_endian = "little")]
    {
        // SAFETY: `u32` has no invalid bit patterns; `align_to_mut` handles any unaligned prefix/suffix.
        let (head, mid, tail) = unsafe { dst.align_to_mut::<u32>() };
        if head.is_empty() && tail.is_empty() {
            mid.fill(px);
            return;
        }
    }
    let bytes = px.to_le_bytes();
    for chunk in dst.chunks_exact_mut(4) {
        chunk.copy_from_slice(&bytes);
    }
}

/// SWAR premultiplied source-over blend of a constant valid premultiplied `src_px` across a BGRA8 span.
#[inline]
fn blend_solid_span(dst: &mut [u8], src_px: u32) {
    let sa = src_px >> 24;
    if sa == 0 {
        return;
    }
    if sa == 255 {
        fill_u32_span(dst, src_px);
        return;
    }
    let src_rb = src_px & 0x00FF_00FF;
    let src_ag = (src_px >> 8) & 0x00FF_00FF;
    let inv_a = 255 - sa;
    #[cfg(target_endian = "little")]
    {
        // SAFETY: `u32` has no invalid bit patterns; `align_to_mut` guarantees proper alignment for `mid`.
        let (head, mid, tail) = unsafe { dst.align_to_mut::<u32>() };
        if head.is_empty() && tail.is_empty() {
            for px in mid.iter_mut() {
                *px = blend_premul_u32_hoisted(*px, src_rb, src_ag, inv_a);
            }
            return;
        }
    }
    for chunk in dst.chunks_exact_mut(4) {
        let d = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let out = blend_premul_u32_hoisted(d, src_rb, src_ag, inv_a);
        chunk.copy_from_slice(&out.to_le_bytes());
    }
}

/// Precomputed linear gradient sampler using a 512-entry BGRA8 LUT when stops
/// are not sharper than the LUT resolution.
const GRAD_LUT_LEN: usize = 512;

struct LinearGradFast {
    lut: [u32; GRAD_LUT_LEN],
    extend: ExtendMode,
    dt_dx: f32,
    dt_dy: f32,
    t0: f32,
}

impl LinearGradFast {
    fn build(
        start: Point2F,
        end: Point2F,
        stops: &GradientStops,
        opacity: f32,
        inv_transform: Matrix3x2F,
        layer_op: f32,
    ) -> Option<Self> {
        // Fall back if adjacent stops are extremely close (hard step narrower than LUT).
        for w in stops.stops.windows(2) {
            let span = w[1].position - w[0].position;
            if span > 1e-6 && span < (2.0 / GRAD_LUT_LEN as f32) {
                return None;
            }
        }
        let dx = end.x - start.x;
        let dy = end.y - start.y;
        let len_sq = dx * dx + dy * dy;
        let (dt_dx, dt_dy, t0) = if len_sq <= 1e-10 {
            (0.0, 0.0, 0.0)
        } else {
            let inv_len_sq = 1.0 / len_sq;
            let dt_dx = (inv_transform.m11 * dx + inv_transform.m12 * dy) * inv_len_sq;
            let dt_dy = (inv_transform.m21 * dx + inv_transform.m22 * dy) * inv_len_sq;
            let t0 = ((inv_transform.dx - start.x) * dx + (inv_transform.dy - start.y) * dy) * inv_len_sq;
            (dt_dx, dt_dy, t0)
        };
        let eff_op = clamp01(opacity) * clamp01(layer_op);
        let mut lut = [0u32; GRAD_LUT_LEN];
        let inv_max = 1.0 / (GRAD_LUT_LEN - 1) as f32;
        for (i, slot) in lut.iter_mut().enumerate() {
            let u = i as f32 * inv_max;
            let c = stops.sample(u).with_opacity(eff_op);
            *slot = premul_f32_to_bgra_u32([c.r * c.a, c.g * c.a, c.b * c.a, c.a]);
        }
        Some(Self { lut, extend: stops.extend_mode, dt_dx, dt_dy, t0 })
    }

    #[inline(always)]
    fn sample_t(&self, t: f32) -> u32 {
        let u = self.extend.apply(t);
        let idx = ((u * (GRAD_LUT_LEN - 1) as f32 + 0.5) as usize).min(GRAD_LUT_LEN - 1);
        self.lut[idx]
    }

    #[inline]
    fn blend_span(&self, dst: &mut [u8], x0: i32, y: i32) {
        let t_start = self.t0 + (x0 as f32 + 0.5) * self.dt_dx + (y as f32 + 0.5) * self.dt_dy;
        let dt = self.dt_dx;
        if self.extend == ExtendMode::Clamp && t_start.abs() < 16384.0 && dt.abs() < 16384.0 {
            // Fixed-point 16.16 stepping in LUT index space `[0, GRAD_LUT_LEN - 1]`.
            let scale = (GRAD_LUT_LEN - 1) as f32 * 65536.0;
            let mut idx_fp = (t_start * scale + 32768.0) as i64;
            let step_fp = (dt * scale) as i64;
            let max_idx = (GRAD_LUT_LEN - 1) as i64;
            #[cfg(target_endian = "little")]
            {
                // SAFETY: `u32` has no invalid bit patterns; `align_to_mut` guarantees alignment.
                let (head, mid, tail) = unsafe { dst.align_to_mut::<u32>() };
                if head.is_empty() && tail.is_empty() {
                    for px in mid.iter_mut() {
                        let idx = (idx_fp >> 16).clamp(0, max_idx) as usize;
                        *px = blend_premul_u32_branchless(*px, self.lut[idx]);
                        idx_fp += step_fp;
                    }
                    return;
                }
            }
            for chunk in dst.chunks_exact_mut(4) {
                let idx = (idx_fp >> 16).clamp(0, max_idx) as usize;
                let src = self.lut[idx];
                let sa = src >> 24;
                if sa == 255 {
                    chunk.copy_from_slice(&src.to_le_bytes());
                } else if sa != 0 {
                    let d = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    chunk.copy_from_slice(&blend_premul_u32(d, src).to_le_bytes());
                }
                idx_fp += step_fp;
            }
            return;
        }
        let mut t = t_start;
        for chunk in dst.chunks_exact_mut(4) {
            let src = self.sample_t(t);
            let sa = src >> 24;
            if sa == 255 {
                chunk.copy_from_slice(&src.to_le_bytes());
            } else if sa != 0 {
                let d = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                chunk.copy_from_slice(&blend_premul_u32(d, src).to_le_bytes());
            }
            t += dt;
        }
    }
}

/// Convert a source BGRA8 pixel to premultiplied BGRA8 `u32` according to `alpha_mode`.
#[inline(always)]
fn src_pixel_to_premul_u32(raw: u32, alpha_mode: AlphaMode) -> u32 {
    match alpha_mode {
        AlphaMode::Ignore => raw | 0xFF00_0000,
        AlphaMode::Premultiplied | AlphaMode::Unknown => raw,
        AlphaMode::Straight => {
            let a = raw >> 24;
            if a == 255 {
                raw
            } else if a == 0 {
                0
            } else {
                let rb = mul_div255_pair(raw & 0x00FF_00FF, a);
                let g = div255(((raw >> 8) & 0xFF) * a);
                rb | (g << 8) | (a << 24)
            }
        }
    }
}

/// Integer SWAR bilinear filter of four premultiplied BGRA8 pixels (`fx`, `fy` in `0..=256`).
#[inline(always)]
fn bilerp_u32(p00: u32, p10: u32, p01: u32, p11: u32, fx: u32, fy: u32) -> u32 {
    let ifx = 256 - fx;
    let ify = 256 - fy;
    let top_rb = ((p00 & 0x00FF_00FF) * ifx + (p10 & 0x00FF_00FF) * fx + 0x0080_0080) >> 8 & 0x00FF_00FF;
    let bot_rb = ((p01 & 0x00FF_00FF) * ifx + (p11 & 0x00FF_00FF) * fx + 0x0080_0080) >> 8 & 0x00FF_00FF;
    let rb = (top_rb * ify + bot_rb * fy + 0x0080_0080) >> 8 & 0x00FF_00FF;

    let top_ag = (((p00 >> 8) & 0x00FF_00FF) * ifx + ((p10 >> 8) & 0x00FF_00FF) * fx + 0x0080_0080) >> 8 & 0x00FF_00FF;
    let bot_ag = (((p01 >> 8) & 0x00FF_00FF) * ifx + ((p11 >> 8) & 0x00FF_00FF) * fx + 0x0080_0080) >> 8 & 0x00FF_00FF;
    let ag = (top_ag * ify + bot_ag * fy + 0x0080_0080) >> 8 & 0x00FF_00FF;

    rb | (ag << 8)
}

/// Host-testable CPU software rasterizer backed by a tightly-packed BGRA8 surface.
#[derive(Clone, Debug)]
pub struct RenderTarget {
    pub width: u32,
    pub height: u32,
    /// Stride in bytes (`width * 4`).
    pub stride: usize,
    pub pixels: Vec<u8>,
    pub dpi_x: f32,
    pub dpi_y: f32,
    pub alpha_mode: AlphaMode,
    pub transform: Matrix3x2F,
    pub antialias_mode: AntialiasMode,
    pub text_antialias_mode: TextAntialiasMode,
    pub drawing: bool,
    clip_stack: Vec<ClipRect>,
    layer_stack: Vec<LayerFrame>,
    /// Optional per-frame error tag reported by `end_draw`.
    pub last_error: Option<i32>,
}

impl RenderTarget {
    pub fn new(width: u32, height: u32, dpi_x: f32, dpi_y: f32, alpha_mode: AlphaMode) -> Self {
        let stride = (width as usize).saturating_mul(4);
        let len = stride.saturating_mul(height as usize);
        Self {
            width,
            height,
            stride,
            pixels: vec![0u8; len],
            dpi_x: if dpi_x > 0.0 { dpi_x } else { 96.0 },
            dpi_y: if dpi_y > 0.0 { dpi_y } else { 96.0 },
            alpha_mode,
            transform: Matrix3x2F::IDENTITY,
            antialias_mode: AntialiasMode::PerPrimitive,
            text_antialias_mode: TextAntialiasMode::Default,
            drawing: false,
            clip_stack: Vec::new(),
            layer_stack: Vec::new(),
            last_error: None,
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.stride = (width as usize).saturating_mul(4);
        self.pixels.resize(self.stride.saturating_mul(height as usize), 0);
        self.clip_stack.clear();
        self.layer_stack.clear();
    }

    pub fn pixel_size(&self) -> SizeU {
        SizeU::new(self.width, self.height)
    }

    pub fn size(&self) -> SizeF {
        SizeF::new(self.width as f32 * 96.0 / self.dpi_x, self.height as f32 * 96.0 / self.dpi_y)
    }

    pub fn set_dpi(&mut self, dpi_x: f32, dpi_y: f32) {
        self.dpi_x = if dpi_x > 0.0 { dpi_x } else { 96.0 };
        self.dpi_y = if dpi_y > 0.0 { dpi_y } else { 96.0 };
    }

    /// Transform from user DIPs to device pixels.
    fn device_transform(&self) -> Matrix3x2F {
        let sx = self.dpi_x / 96.0;
        let sy = self.dpi_y / 96.0;
        if (sx - 1.0).abs() < 1e-5 && (sy - 1.0).abs() < 1e-5 {
            self.transform
        } else {
            self.transform.multiply(Matrix3x2F::scale(sx, sy, Point2F::new(0.0, 0.0)))
        }
    }

    fn effective_opacity(&self) -> f32 {
        self.layer_stack.iter().fold(1.0f32, |acc, l| acc * l.opacity)
    }

    pub fn active_clip(&self) -> ClipRect {
        let mut clip = ClipRect { left: 0, top: 0, right: self.width as i32, bottom: self.height as i32 };
        for c in &self.clip_stack {
            clip = clip.intersect(*c);
        }
        for l in &self.layer_stack {
            clip = clip.intersect(l.clip);
        }
        clip
    }

    pub fn begin_draw(&mut self) {
        self.drawing = true;
        self.last_error = None;
    }

    pub fn end_draw(&mut self) -> Result<(), i32> {
        self.drawing = false;
        match self.last_error.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    pub fn set_transform(&mut self, m: Matrix3x2F) {
        self.transform = m;
    }

    pub fn get_transform(&self) -> Matrix3x2F {
        self.transform
    }

    pub fn push_axis_aligned_clip(&mut self, rect: RectF, _antialias_mode: AntialiasMode) {
        let bounds = self.device_transform().transform_rect_bounds(rect);
        let clip = ClipRect {
            left: floor_f32(bounds.left) as i32,
            top: floor_f32(bounds.top) as i32,
            right: ceil_f32(bounds.right) as i32,
            bottom: ceil_f32(bounds.bottom) as i32,
        };
        let cur = self.active_clip();
        self.clip_stack.push(cur.intersect(clip));
    }

    pub fn pop_axis_aligned_clip(&mut self) {
        self.clip_stack.pop();
    }

    pub fn push_layer(&mut self, content_bounds: RectF, opacity: f32) {
        let bounds = self.device_transform().transform_rect_bounds(content_bounds);
        let clip = ClipRect {
            left: floor_f32(bounds.left) as i32,
            top: floor_f32(bounds.top) as i32,
            right: ceil_f32(bounds.right) as i32,
            bottom: ceil_f32(bounds.bottom) as i32,
        };
        self.layer_stack.push(LayerFrame { clip: self.active_clip().intersect(clip), opacity: clamp01(opacity) });
    }

    pub fn pop_layer(&mut self) {
        self.layer_stack.pop();
    }

    /// Read a pixel as BGRA8 `[b, g, r, a]`.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let off = (y as usize) * self.stride + (x as usize) * 4;
        [self.pixels[off], self.pixels[off + 1], self.pixels[off + 2], self.pixels[off + 3]]
    }

    #[inline]
    fn blend_pixel(&mut self, x: i32, y: i32, src_r: f32, src_g: f32, src_b: f32, src_a: f32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let off = (y as usize) * self.stride + (x as usize) * 4;
        let dst = &mut self.pixels[off..off + 4];
        let mut p = [dst[0], dst[1], dst[2], dst[3]];
        blend_premul_bgra8(&mut p, src_r, src_g, src_b, src_a);
        dst.copy_from_slice(&p);
    }

    #[inline(always)]
    fn blend_pixel_u32_unchecked(&mut self, x: i32, y: i32, src_px: u32) {
        let off = (y as usize) * self.stride + (x as usize) * 4;
        let dst = &mut self.pixels[off..off + 4];
        let d = u32::from_le_bytes([dst[0], dst[1], dst[2], dst[3]]);
        let out = blend_premul_u32(d, src_px);
        dst.copy_from_slice(&out.to_le_bytes());
    }

    /// `ID2D1RenderTarget::Clear`.
    pub fn clear(&mut self, color: ColorF) {
        let bgra = match self.alpha_mode {
            AlphaMode::Ignore => {
                let mut c = color.to_straight_bgra8();
                c[3] = 255;
                c
            }
            _ => color.to_premul_bgra8(),
        };
        let px = u32::from_le_bytes(bgra);
        let clip = self.active_clip();
        if clip.is_empty() {
            return;
        }
        if clip.left == 0 && clip.top == 0 && clip.right == self.width as i32 && clip.bottom == self.height as i32 {
            fill_u32_span(&mut self.pixels, px);
        } else {
            let x_start = clip.left as usize * 4;
            let x_end = clip.right as usize * 4;
            for y in clip.top..clip.bottom {
                let row = (y as usize) * self.stride;
                fill_u32_span(&mut self.pixels[row + x_start..row + x_end], px);
            }
        }
    }

    /// `ID2D1RenderTarget::FillRectangle`.
    pub fn fill_rectangle(&mut self, rect: RectF, brush: &Brush) {
        let r = rect.normalized();
        if r.is_empty() {
            return;
        }
        let dt = self.device_transform();
        if dt.is_axis_aligned() {
            let b = dt.transform_rect_bounds(r);
            self.fill_axis_aligned_rect(b, brush);
        } else {
            self.fill_geometry(&Geometry::Rectangle(r), brush);
        }
    }

    fn fill_axis_aligned_rect(&mut self, b: RectF, brush: &Brush) {
        let clip = self.active_clip();
        if clip.is_empty() {
            return;
        }
        let x0 = (floor_f32(b.left) as i32).max(clip.left);
        let y0 = (floor_f32(b.top) as i32).max(clip.top);
        let x1 = (ceil_f32(b.right) as i32).min(clip.right);
        let y1 = (ceil_f32(b.bottom) as i32).min(clip.bottom);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let op = self.effective_opacity();
        if op <= 0.0 {
            return;
        }
        let aliased = self.antialias_mode == AntialiasMode::Aliased;

        // Fast path: Solid brush (SWAR span fill / opaque fill).
        if let Brush::Solid { color, opacity } = brush {
            let c = color.with_opacity(*opacity * op);
            let solid_px = premul_f32_to_bgra_u32([c.r * c.a, c.g * c.a, c.b * c.a, c.a]);
            if (solid_px >> 24) == 0 {
                return;
            }
            let (ix0, ix1) = if aliased {
                (x0, x1)
            } else {
                let l = (ceil_f32(b.left) as i32).clamp(x0, x1);
                let r = (floor_f32(b.right) as i32).clamp(l, x1);
                (l, r)
            };
            let left_cov = if ix0 > x0 { clamp01(b.right.min((x0 + 1) as f32) - b.left.max(x0 as f32)) } else { 0.0 };
            let right_cov = if x1 > ix1 && (x1 - 1) > x0 {
                clamp01(b.right.min(x1 as f32) - b.left.max((x1 - 1) as f32))
            } else {
                0.0
            };
            let stride = self.stride;
            for y in y0..y1 {
                let cy = if aliased { 1.0 } else { clamp01(b.bottom.min((y + 1) as f32) - b.top.max(y as f32)) };
                if cy <= 0.0 {
                    continue;
                }
                let row_px = if cy >= 1.0 - 1e-6 {
                    solid_px
                } else {
                    let cy_u8 = u32::from(float_to_u8(cy));
                    scale_bgra_u32(solid_px, cy_u8)
                };
                if ix0 > x0 {
                    let cov_u8 = u32::from(float_to_u8(left_cov * cy));
                    if cov_u8 > 0 {
                        self.blend_pixel_u32_unchecked(x0, y, scale_bgra_u32(solid_px, cov_u8));
                    }
                }
                if ix1 > ix0 {
                    let row = (y as usize) * stride;
                    let start = row + (ix0 as usize) * 4;
                    let end = row + (ix1 as usize) * 4;
                    blend_solid_span(&mut self.pixels[start..end], row_px);
                }
                if x1 > ix1 && (x1 - 1) > x0 {
                    let cov_u8 = u32::from(float_to_u8(right_cov * cy));
                    if cov_u8 > 0 {
                        self.blend_pixel_u32_unchecked(x1 - 1, y, scale_bgra_u32(solid_px, cov_u8));
                    }
                }
            }
            return;
        }

        // Fast path: LinearGradient brush (precomputed scanline stepping + 512-entry LUT + SWAR).
        if let Brush::LinearGradient { start, end, stops, opacity, inv_transform } = brush
            && let Some(grad) = LinearGradFast::build(*start, *end, stops, *opacity, *inv_transform, op)
        {
            let (ix0, ix1) = if aliased {
                (x0, x1)
            } else {
                let l = (ceil_f32(b.left) as i32).clamp(x0, x1);
                let r = (floor_f32(b.right) as i32).clamp(l, x1);
                (l, r)
            };
            let stride = self.stride;
            for y in y0..y1 {
                let cy = if aliased { 1.0 } else { clamp01(b.bottom.min((y + 1) as f32) - b.top.max(y as f32)) };
                if cy <= 0.0 {
                    continue;
                }
                if cy >= 1.0 - 1e-6 && ix1 > ix0 {
                    if ix0 > x0 {
                        let cx = clamp01(b.right.min((x0 + 1) as f32) - b.left.max(x0 as f32));
                        let cov_u8 = u32::from(float_to_u8(cx));
                        let t = grad.t0 + (x0 as f32 + 0.5) * grad.dt_dx + (y as f32 + 0.5) * grad.dt_dy;
                        self.blend_pixel_u32_unchecked(x0, y, scale_bgra_u32(grad.sample_t(t), cov_u8));
                    }
                    let row = (y as usize) * stride;
                    grad.blend_span(&mut self.pixels[row + (ix0 as usize) * 4..row + (ix1 as usize) * 4], ix0, y);
                    if x1 > ix1 && (x1 - 1) > x0 {
                        let rx = x1 - 1;
                        let cx = clamp01(b.right.min(x1 as f32) - b.left.max(rx as f32));
                        let cov_u8 = u32::from(float_to_u8(cx));
                        let t = grad.t0 + (rx as f32 + 0.5) * grad.dt_dx + (y as f32 + 0.5) * grad.dt_dy;
                        self.blend_pixel_u32_unchecked(rx, y, scale_bgra_u32(grad.sample_t(t), cov_u8));
                    }
                } else {
                    let mut t = grad.t0 + (x0 as f32 + 0.5) * grad.dt_dx + (y as f32 + 0.5) * grad.dt_dy;
                    for x in x0..x1 {
                        let cx =
                            if aliased { 1.0 } else { clamp01(b.right.min((x + 1) as f32) - b.left.max(x as f32)) };
                        let cov_u8 = u32::from(float_to_u8(cx * cy));
                        if cov_u8 > 0 {
                            self.blend_pixel_u32_unchecked(x, y, scale_bgra_u32(grad.sample_t(t), cov_u8));
                        }
                        t += grad.dt_dx;
                    }
                }
            }
            return;
        }

        // General brush fallback (radial gradient, bitmap brush).
        for y in y0..y1 {
            let cy = if aliased {
                1.0
            } else {
                let fy0 = b.top.max(y as f32);
                let fy1 = b.bottom.min((y + 1) as f32);
                clamp01(fy1 - fy0)
            };
            if cy <= 0.0 {
                continue;
            }
            for x in x0..x1 {
                let cx = if aliased {
                    1.0
                } else {
                    let fx0 = b.left.max(x as f32);
                    let fx1 = b.right.min((x + 1) as f32);
                    clamp01(fx1 - fx0)
                };
                let cov = cx * cy * op;
                if cov <= 0.0 {
                    continue;
                }
                let s = brush.sample_premul(x as f32 + 0.5, y as f32 + 0.5);
                self.blend_pixel(x, y, s[0] * cov, s[1] * cov, s[2] * cov, s[3] * cov);
            }
        }
    }

    /// `ID2D1RenderTarget::DrawRectangle`.
    pub fn draw_rectangle(&mut self, rect: RectF, brush: &Brush, stroke_width: f32, style: Option<&StrokeStyle>) {
        self.draw_geometry(&Geometry::Rectangle(rect), brush, stroke_width, style);
    }

    /// `ID2D1RenderTarget::FillRoundedRectangle`.
    pub fn fill_rounded_rectangle(&mut self, rrect: RoundedRect, brush: &Brush) {
        self.fill_geometry(&Geometry::RoundedRectangle(rrect), brush);
    }

    /// `ID2D1RenderTarget::DrawRoundedRectangle`.
    pub fn draw_rounded_rectangle(
        &mut self,
        rrect: RoundedRect,
        brush: &Brush,
        stroke_width: f32,
        style: Option<&StrokeStyle>,
    ) {
        self.draw_geometry(&Geometry::RoundedRectangle(rrect), brush, stroke_width, style);
    }

    /// `ID2D1RenderTarget::FillEllipse`.
    pub fn fill_ellipse(&mut self, ellipse: Ellipse, brush: &Brush) {
        self.fill_geometry(&Geometry::Ellipse(ellipse), brush);
    }

    /// `ID2D1RenderTarget::DrawEllipse`.
    pub fn draw_ellipse(&mut self, ellipse: Ellipse, brush: &Brush, stroke_width: f32, style: Option<&StrokeStyle>) {
        self.draw_geometry(&Geometry::Ellipse(ellipse), brush, stroke_width, style);
    }

    /// `ID2D1RenderTarget::DrawLine`.
    pub fn draw_line(
        &mut self,
        p0: Point2F,
        p1: Point2F,
        brush: &Brush,
        stroke_width: f32,
        style: Option<&StrokeStyle>,
    ) {
        if stroke_width.is_nan() || stroke_width <= 0.0 {
            return;
        }
        let dt = self.device_transform();
        let pts = [dt.transform_point(p0), dt.transform_point(p1)];
        let scaled_w = stroke_width * dt.average_scale().max(1e-3);
        let st = style.cloned().unwrap_or_default();
        let contours = expand_stroke(&pts, false, scaled_w, &st);
        self.rasterize_contours(&contours, FillMode::Winding, brush);
    }

    /// `ID2D1RenderTarget::FillGeometry`.
    pub fn fill_geometry(&mut self, geom: &Geometry, brush: &Brush) {
        let dt = self.device_transform();
        let polys = geom.flatten(dt, 0.25);
        let contours: Vec<Vec<Point2F>> =
            polys.into_iter().filter(|p| p.filled && p.points.len() >= 3).map(|p| p.points).collect();
        self.rasterize_contours(&contours, geom.fill_mode(), brush);
    }

    /// `ID2D1RenderTarget::DrawGeometry`.
    pub fn draw_geometry(&mut self, geom: &Geometry, brush: &Brush, stroke_width: f32, style: Option<&StrokeStyle>) {
        if stroke_width.is_nan() || stroke_width <= 0.0 {
            return;
        }
        let dt = self.device_transform();
        let polys = geom.flatten(dt, 0.25);
        let scaled_w = stroke_width * dt.average_scale().max(1e-3);
        let st = style.cloned().unwrap_or_default();
        let mut contours = Vec::new();
        for pl in &polys {
            contours.extend(expand_stroke(&pl.points, pl.closed, scaled_w, &st));
        }
        self.rasterize_contours(&contours, FillMode::Winding, brush);
    }

    /// Scanline rasterizer supporting both even-odd (`Alternate`) and non-zero
    /// (`Winding`) fill rules, with 4-row vertical supersampling in
    /// `PerPrimitive` mode.
    fn rasterize_contours(&mut self, contours: &[Vec<Point2F>], fill_mode: FillMode, brush: &Brush) {
        let clip = self.active_clip();
        if clip.is_empty() || contours.is_empty() {
            return;
        }
        #[derive(Clone, Copy)]
        struct Edge {
            x0: f32,
            y0: f32,
            y1: f32,
            dx_dy: f32,
            dir: i32,
        }
        let mut edges = Vec::new();
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        for c in contours {
            if c.len() < 3 {
                continue;
            }
            for i in 0..c.len() {
                let a = c[i];
                let b = c[(i + 1) % c.len()];
                min_x = min_x.min(a.x);
                max_x = max_x.max(a.x);
                min_y = min_y.min(a.y);
                max_y = max_y.max(a.y);
                let dy = b.y - a.y;
                if dy.abs() <= 1e-6 {
                    continue;
                }
                if a.y < b.y {
                    edges.push(Edge { x0: a.x, y0: a.y, y1: b.y, dx_dy: (b.x - a.x) / dy, dir: 1 });
                } else {
                    edges.push(Edge { x0: b.x, y0: b.y, y1: a.y, dx_dy: (a.x - b.x) / (-dy), dir: -1 });
                }
            }
        }
        if edges.is_empty() {
            return;
        }
        let y0 = (floor_f32(min_y) as i32).max(clip.top);
        let y1 = (ceil_f32(max_y) as i32).min(clip.bottom);
        let x0 = (floor_f32(min_x) as i32).max(clip.left);
        let x1 = (ceil_f32(max_x) as i32).min(clip.right);
        if y1 <= y0 || x1 <= x0 {
            return;
        }

        let op = self.effective_opacity();
        if op <= 0.0 {
            return;
        }
        let solid_px: Option<u32> = match brush {
            Brush::Solid { color, opacity } => {
                let c = color.with_opacity(*opacity * op);
                let px = premul_f32_to_bgra_u32([c.r * c.a, c.g * c.a, c.b * c.a, c.a]);
                if (px >> 24) == 0 {
                    return;
                }
                Some(px)
            }
            _ => None,
        };
        let grad_fast: Option<LinearGradFast> = match brush {
            Brush::LinearGradient { start, end, stops, opacity, inv_transform } => {
                LinearGradFast::build(*start, *end, stops, *opacity, *inv_transform, op)
            }
            _ => None,
        };

        // Sort edges by y0 so we maintain a tight active-edge set per scanline.
        edges.sort_by(|a, b| a.y0.partial_cmp(&b.y0).unwrap_or(core::cmp::Ordering::Equal));

        let samples: usize = if self.antialias_mode == AntialiasMode::Aliased { 1 } else { 4 };
        let inv_s = 1.0 / samples as f32;
        let row_w = (x1 - x0) as usize;
        let mut cov_row = vec![0.0f32; row_w];
        let mut xs: Vec<(f32, i32)> = Vec::new();
        let mut spans: Vec<(f32, f32)> = Vec::new();
        let mut active: Vec<Edge> = Vec::new();
        let mut edge_cursor = 0usize;
        let stride = self.stride;

        for y in y0..y1 {
            let yf = y as f32;
            let yf_next = (y + 1) as f32;
            // Remove edges that ended at or before this row.
            active.retain(|e| e.y1 > yf);
            // Add edges starting before the end of this row.
            while edge_cursor < edges.len() && edges[edge_cursor].y0 < yf_next {
                let e = edges[edge_cursor];
                if e.y1 > yf {
                    active.push(e);
                }
                edge_cursor += 1;
            }
            if active.is_empty() {
                continue;
            }

            // Fast path: all active edges span the entire row vertically with dx_dy == 0
            // (e.g., middle section of rounded rectangles and boxes): all 4 sub-samples
            // are identical, so compute spans once and blend directly without cov_row.
            let all_vertical_full = active.iter().all(|e| e.y0 <= yf && e.y1 >= yf_next && e.dx_dy.abs() < 1e-6);
            if all_vertical_full {
                xs.clear();
                for e in &active {
                    xs.push((e.x0, e.dir));
                }
                xs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(core::cmp::Ordering::Equal));
                collect_spans(&xs, fill_mode, &mut spans);
                let row_off = (y as usize) * stride;
                for &(sa, sb) in &spans {
                    if sb <= sa {
                        continue;
                    }
                    if samples == 1 {
                        let px0 = (floor_f32(sa - 0.5) as i32 + 1).max(x0);
                        let px1 = (ceil_f32(sb - 0.5) as i32).min(x1);
                        if px1 > px0 {
                            self.blend_full_span(row_off, y, px0, px1, solid_px, grad_fast.as_ref(), brush, op);
                        }
                    } else {
                        let px0 = (floor_f32(sa) as i32).max(x0);
                        let px1 = (ceil_f32(sb) as i32).min(x1);
                        if px1 <= px0 {
                            continue;
                        }
                        let full0 = (ceil_f32(sa) as i32).clamp(px0, px1);
                        let full1 = (floor_f32(sb) as i32).clamp(full0, px1);
                        if full0 > px0 {
                            let cov = clamp01(sb.min((px0 + 1) as f32) - sa.max(px0 as f32));
                            self.blend_cov_pixel(px0, y, cov, solid_px, grad_fast.as_ref(), brush, op);
                        }
                        if full1 > full0 {
                            self.blend_full_span(row_off, y, full0, full1, solid_px, grad_fast.as_ref(), brush, op);
                        }
                        if px1 > full1 && (px1 - 1) > px0 {
                            let rx = px1 - 1;
                            let cov = clamp01(sb.min(px1 as f32) - sa.max(rx as f32));
                            self.blend_cov_pixel(rx, y, cov, solid_px, grad_fast.as_ref(), brush, op);
                        }
                    }
                }
                continue;
            }

            cov_row.fill(0.0);
            for s in 0..samples {
                let sy = yf + (s as f32 + 0.5) * inv_s;
                xs.clear();
                for e in &active {
                    if e.y0 <= sy && sy < e.y1 {
                        xs.push((e.x0 + (sy - e.y0) * e.dx_dy, e.dir));
                    }
                }
                if xs.is_empty() {
                    continue;
                }
                xs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(core::cmp::Ordering::Equal));
                collect_spans(&xs, fill_mode, &mut spans);
                for &(sa, sb) in &spans {
                    if sb <= sa {
                        continue;
                    }
                    if samples == 1 {
                        let px0 = (floor_f32(sa - 0.5) as i32 + 1).max(x0);
                        let px1 = (ceil_f32(sb - 0.5) as i32).min(x1);
                        if px1 > px0 {
                            cov_row[(px0 - x0) as usize..(px1 - x0) as usize].fill(1.0);
                        }
                    } else {
                        let px0 = (floor_f32(sa) as i32).max(x0);
                        let px1 = (ceil_f32(sb) as i32).min(x1);
                        if px1 <= px0 {
                            continue;
                        }
                        let full0 = (ceil_f32(sa) as i32).clamp(px0, px1);
                        let full1 = (floor_f32(sb) as i32).clamp(full0, px1);
                        if full0 > px0 {
                            let c = (sb.min((px0 + 1) as f32) - sa.max(px0 as f32)).max(0.0);
                            cov_row[(px0 - x0) as usize] += c * inv_s;
                        }
                        if full1 > full0 {
                            for cell in &mut cov_row[(full0 - x0) as usize..(full1 - x0) as usize] {
                                *cell += inv_s;
                            }
                        }
                        if px1 > full1 && (px1 - 1) > px0 {
                            let rx = px1 - 1;
                            let c = (sb.min(px1 as f32) - sa.max(rx as f32)).max(0.0);
                            cov_row[(rx - x0) as usize] += c * inv_s;
                        }
                    }
                }
            }

            // Flush cov_row, coalescing contiguous full-coverage runs for fast SWAR fills.
            let row_off = (y as usize) * stride;
            let mut i = 0usize;
            while i < row_w {
                let c = cov_row[i];
                if c <= 0.0 {
                    i += 1;
                    continue;
                }
                if c >= 1.0 - 1e-6 {
                    let run_start = i;
                    i += 1;
                    while i < row_w && cov_row[i] >= 1.0 - 1e-6 {
                        i += 1;
                    }
                    self.blend_full_span(
                        row_off,
                        y,
                        x0 + run_start as i32,
                        x0 + i as i32,
                        solid_px,
                        grad_fast.as_ref(),
                        brush,
                        op,
                    );
                } else {
                    self.blend_cov_pixel(x0 + i as i32, y, c, solid_px, grad_fast.as_ref(), brush, op);
                    i += 1;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn blend_full_span(
        &mut self,
        row_off: usize,
        y: i32,
        px0: i32,
        px1: i32,
        solid_px: Option<u32>,
        grad_fast: Option<&LinearGradFast>,
        brush: &Brush,
        op: f32,
    ) {
        if let Some(px) = solid_px {
            let start = row_off + (px0 as usize) * 4;
            let end = row_off + (px1 as usize) * 4;
            blend_solid_span(&mut self.pixels[start..end], px);
        } else if let Some(grad) = grad_fast {
            let start = row_off + (px0 as usize) * 4;
            let end = row_off + (px1 as usize) * 4;
            grad.blend_span(&mut self.pixels[start..end], px0, y);
        } else {
            for px in px0..px1 {
                let col = brush.sample_premul(px as f32 + 0.5, y as f32 + 0.5);
                self.blend_pixel(px, y, col[0] * op, col[1] * op, col[2] * op, col[3] * op);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn blend_cov_pixel(
        &mut self,
        px: i32,
        y: i32,
        cov: f32,
        solid_px: Option<u32>,
        grad_fast: Option<&LinearGradFast>,
        brush: &Brush,
        op: f32,
    ) {
        if let Some(s_px) = solid_px {
            let cov_u8 = u32::from(float_to_u8(cov));
            if cov_u8 > 0 {
                self.blend_pixel_u32_unchecked(px, y, scale_bgra_u32(s_px, cov_u8));
            }
        } else if let Some(grad) = grad_fast {
            let cov_u8 = u32::from(float_to_u8(cov));
            if cov_u8 > 0 {
                let t = grad.t0 + (px as f32 + 0.5) * grad.dt_dx + (y as f32 + 0.5) * grad.dt_dy;
                self.blend_pixel_u32_unchecked(px, y, scale_bgra_u32(grad.sample_t(t), cov_u8));
            }
        } else {
            let c = clamp01(cov) * op;
            let col = brush.sample_premul(px as f32 + 0.5, y as f32 + 0.5);
            self.blend_pixel(px, y, col[0] * c, col[1] * c, col[2] * c, col[3] * c);
        }
    }

    /// `ID2D1RenderTarget::DrawBitmap`.
    pub fn draw_bitmap(
        &mut self,
        bitmap: &Bitmap,
        dst_rect: Option<RectF>,
        opacity: f32,
        interpolation: InterpolationMode,
        src_rect: Option<RectF>,
    ) {
        if bitmap.width == 0 || bitmap.height == 0 {
            return;
        }
        let op = clamp01(opacity) * self.effective_opacity();
        if op <= 0.0 {
            return;
        }
        let sz = bitmap.size();
        let dst = dst_rect.unwrap_or(RectF::new(0.0, 0.0, sz.width, sz.height)).normalized();
        let src = src_rect.unwrap_or(RectF::new(0.0, 0.0, sz.width, sz.height)).normalized();
        if dst.is_empty() || src.is_empty() {
            return;
        }
        let dt = self.device_transform();
        let Some(inv) = dt.invert() else { return };
        let bounds = dt.transform_rect_bounds(dst);
        let clip = self.active_clip();
        let x0 = (floor_f32(bounds.left) as i32).max(clip.left);
        let y0 = (floor_f32(bounds.top) as i32).max(clip.top);
        let x1 = (ceil_f32(bounds.right) as i32).min(clip.right);
        let y1 = (ceil_f32(bounds.bottom) as i32).min(clip.bottom);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let sx_scale = src.width() / dst.width() * (bitmap.dpi_x / 96.0);
        let sy_scale = src.height() / dst.height() * (bitmap.dpi_y / 96.0);
        let sx_base = src.left * (bitmap.dpi_x / 96.0);
        let sy_base = src.top * (bitmap.dpi_y / 96.0);
        let op_u8 = u32::from(float_to_u8(op));
        if op_u8 == 0 {
            return;
        }

        // Fast path: axis-aligned positive scale/translation (no rotation/skew/flip).
        if dt.is_axis_aligned() && dt.m11 > 0.0 && dt.m22 > 0.0 {
            // Restrict to device pixels whose center maps inside `[dst.left, dst.right) x [dst.top, dst.bottom)`.
            let dev_left = dst.left * dt.m11 + dt.dx;
            let dev_right = dst.right * dt.m11 + dt.dx;
            let dev_top = dst.top * dt.m22 + dt.dy;
            let dev_bottom = dst.bottom * dt.m22 + dt.dy;
            // Pixel x is valid iff x + 0.5 >= dev_left && x + 0.5 < dev_right.
            let vx0 = (ceil_f32(dev_left - 0.5) as i32).max(x0);
            let vy0 = (ceil_f32(dev_top - 0.5) as i32).max(y0);
            let mut vx1 = (ceil_f32(dev_right - 0.5) as i32).min(x1);
            let mut vy1 = (ceil_f32(dev_bottom - 0.5) as i32).min(y1);
            while vx1 > vx0 && (vx1 as f32 - 0.5) >= dev_right {
                vx1 -= 1;
            }
            while vy1 > vy0 && (vy1 as f32 - 0.5) >= dev_bottom {
                vy1 -= 1;
            }
            if vx1 <= vx0 || vy1 <= vy0 {
                return;
            }

            let step_x = inv.m11 * sx_scale;
            let step_y = inv.m22 * sy_scale;
            let bx_start = sx_base + ((vx0 as f32 + 0.5) * inv.m11 + inv.dx - dst.left) * sx_scale;
            let by_start = sy_base + ((vy0 as f32 + 0.5) * inv.m22 + inv.dy - dst.top) * sy_scale;
            let bw = bitmap.width as usize;
            let bh = bitmap.height as usize;
            let bw_i = bitmap.width as i32;
            let bh_i = bitmap.height as i32;
            let stride = self.stride;
            let alpha_mode = bitmap.alpha_mode;

            match interpolation {
                InterpolationMode::NearestNeighbor => {
                    // Ultra-fast 1:1 unscaled integer-stepped blit.
                    let is_1to1 = (step_x - 1.0).abs() < 1e-5
                        && (step_y - 1.0).abs() < 1e-5
                        && bx_start >= 0.0
                        && by_start >= 0.0
                        && (bx_start as i32) + (vx1 - vx0) <= bw_i
                        && (by_start as i32) + (vy1 - vy0) <= bh_i;
                    if is_1to1 {
                        let sx0 = bx_start as usize;
                        let sy0 = by_start as usize;
                        let span_px = (vx1 - vx0) as usize;
                        let span_bytes = span_px * 4;
                        let dx_byte = (vx0 as usize) * 4;
                        for row_i in 0..(vy1 - vy0) as usize {
                            let s_off = ((sy0 + row_i) * bw + sx0) * 4;
                            let d_off = (vy0 as usize + row_i) * stride + dx_byte;
                            let src_row = &bitmap.pixels[s_off..s_off + span_bytes];
                            let dst_row = &mut self.pixels[d_off..d_off + span_bytes];
                            blit_row_1to1(dst_row, src_row, alpha_mode, op_u8);
                        }
                        return;
                    }

                    // General axis-aligned scaled nearest-neighbor with 28-bit fixed-point X stepping.
                    const FP_SHIFT: u32 = 28;
                    const FP_SCALE: f64 = (1u64 << FP_SHIFT) as f64;
                    let max_x = bw_i - 1;
                    let max_y = bh_i - 1;
                    let span_px = (vx1 - vx0) as usize;
                    let dx_byte = (vx0 as usize) * 4;
                    let step_fp = (f64::from(step_x) * FP_SCALE + 0.5) as i64;
                    let bx0_fp = (f64::from(bx_start) * FP_SCALE + 0.5) as i64;
                    let mut by = f64::from(by_start);
                    for y in vy0..vy1 {
                        let iy = (by as i32).clamp(0, max_y) as usize;
                        let src_row_off = iy * bw * 4;
                        let d_off = (y as usize) * stride + dx_byte;
                        let dst_row = &mut self.pixels[d_off..d_off + span_px * 4];
                        let mut bx_fp = bx0_fp;
                        for chunk in dst_row.chunks_exact_mut(4) {
                            let ix = ((bx_fp >> FP_SHIFT) as i32).clamp(0, max_x) as usize;
                            let s_at = src_row_off + ix * 4;
                            let raw = u32::from_le_bytes([
                                bitmap.pixels[s_at],
                                bitmap.pixels[s_at + 1],
                                bitmap.pixels[s_at + 2],
                                bitmap.pixels[s_at + 3],
                            ]);
                            let mut spx = src_pixel_to_premul_u32(raw, alpha_mode);
                            if op_u8 < 255 {
                                spx = scale_bgra_u32(spx, op_u8);
                            }
                            let sa = spx >> 24;
                            if sa == 255 {
                                chunk.copy_from_slice(&spx.to_le_bytes());
                            } else if sa != 0 {
                                let d = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                                chunk.copy_from_slice(&blend_premul_u32(d, spx).to_le_bytes());
                            }
                            bx_fp += step_fp;
                        }
                        by += f64::from(step_y);
                    }
                    return;
                }
                InterpolationMode::Linear => {
                    const FP_SHIFT: u32 = 28;
                    const FP_SCALE: f64 = (1u64 << FP_SHIFT) as f64;
                    let max_x = bw - 1;
                    let max_y = bh - 1;
                    let max_x_fp = (max_x as i64) << FP_SHIFT;
                    let max_yf = max_y as f64;
                    let span_px = (vx1 - vx0) as usize;
                    let dx_byte = (vx0 as usize) * 4;
                    let step_fp = (f64::from(step_x) * FP_SCALE + 0.5) as i64;
                    let bx0_fp = (f64::from(bx_start) * FP_SCALE + 0.5) as i64;
                    let mut by = f64::from(by_start);
                    for y in vy0..vy1 {
                        let cy = by.clamp(0.0, max_yf);
                        let sy0 = cy as usize;
                        let sy1 = (sy0 + 1).min(max_y);
                        let fy = ((cy - sy0 as f64) * 256.0 + 0.5) as u32;
                        let row0_off = sy0 * bw * 4;
                        let row1_off = sy1 * bw * 4;
                        let src_row0 = &bitmap.pixels[row0_off..row0_off + bw * 4];
                        let src_row1 = &bitmap.pixels[row1_off..row1_off + bw * 4];
                        let d_off = (y as usize) * stride + dx_byte;
                        let dst_row = &mut self.pixels[d_off..d_off + span_px * 4];
                        blit_row_linear_fp(
                            dst_row, src_row0, src_row1, max_x, max_x_fp, bx0_fp, step_fp, fy, alpha_mode, op_u8,
                        );
                        by += f64::from(step_y);
                    }
                    return;
                }
            }
        }

        // General affine fallback (rotation / skew / reflection) with incremental stepping.
        for y in y0..y1 {
            let yf = y as f32 + 0.5;
            let mut ux = (x0 as f32 + 0.5) * inv.m11 + yf * inv.m21 + inv.dx;
            let mut uy = (x0 as f32 + 0.5) * inv.m12 + yf * inv.m22 + inv.dy;
            for x in x0..x1 {
                if ux >= dst.left && ux < dst.right && uy >= dst.top && uy < dst.bottom {
                    let bx = sx_base + (ux - dst.left) * sx_scale;
                    let by = sy_base + (uy - dst.top) * sy_scale;
                    let s = bitmap.sample_premul(bx, by, interpolation);
                    self.blend_pixel(x, y, s[0] * op, s[1] * op, s[2] * op, s[3] * op);
                }
                ux += inv.m11;
                uy += inv.m12;
            }
        }
    }

    /// Blend a DirectWrite alpha texture onto the BGRA8 surface at device-space
    /// `(left, top)` with size `(width, height)`.
    ///
    /// - `cleartype == false`: 1 byte per pixel (grayscale/aliased alpha).
    /// - `cleartype == true`: 3 bytes per pixel (`RGB` subpixel coverages).
    #[allow(clippy::too_many_arguments)]
    pub fn blend_alpha_mask(
        &mut self,
        left: i32,
        top: i32,
        width: u32,
        height: u32,
        mask: &[u8],
        cleartype: bool,
        brush: &Brush,
    ) {
        let clip = self.active_clip();
        if clip.is_empty() || width == 0 || height == 0 {
            return;
        }
        let bpp = if cleartype { 3usize } else { 1usize };
        let op = self.effective_opacity();
        if op <= 0.0 {
            return;
        }
        let w_i = width as i32;
        let h_i = height as i32;
        let row_start = (clip.top - top).max(0);
        let row_end = (clip.bottom - top).min(h_i);
        let col_start = (clip.left - left).max(0);
        let col_end = (clip.right - left).min(w_i);
        if row_start >= row_end || col_start >= col_end {
            return;
        }

        // Fast path: Solid brush (SWAR integer grayscale & ClearType blending).
        if let Brush::Solid { color, opacity } = brush {
            let c = color.with_opacity(*opacity * op);
            let eff_a = u32::from(float_to_u8(c.a));
            if eff_a == 0 {
                return;
            }
            let stride = self.stride;
            let mw = width as usize;
            if !cleartype {
                let solid_px = premul_f32_to_bgra_u32([c.r * c.a, c.g * c.a, c.b * c.a, c.a]);
                let solid_opaque = (solid_px >> 24) == 255;
                let solid_bytes = solid_px.to_le_bytes();
                for row in row_start..row_end {
                    let py = (top + row) as usize;
                    let m_row = (row as usize) * mw;
                    let d_row = py * stride;
                    for col in col_start..col_end {
                        let m_off = m_row + col as usize;
                        if m_off >= mask.len() {
                            break;
                        }
                        let m = u32::from(mask[m_off]);
                        if m == 0 {
                            continue;
                        }
                        let d_off = d_row + ((left + col) as usize) * 4;
                        if m == 255 && solid_opaque {
                            self.pixels[d_off..d_off + 4].copy_from_slice(&solid_bytes);
                        } else {
                            let spx = if m == 255 { solid_px } else { scale_bgra_u32(solid_px, m) };
                            let d = u32::from_le_bytes([
                                self.pixels[d_off],
                                self.pixels[d_off + 1],
                                self.pixels[d_off + 2],
                                self.pixels[d_off + 3],
                            ]);
                            let out = blend_premul_u32(d, spx);
                            self.pixels[d_off..d_off + 4].copy_from_slice(&out.to_le_bytes());
                        }
                    }
                }
            } else {
                let sb = u32::from(float_to_u8(c.b));
                let sg = u32::from(float_to_u8(c.g));
                let sr = u32::from(float_to_u8(c.r));
                for row in row_start..row_end {
                    let py = (top + row) as usize;
                    let m_row = (row as usize) * mw;
                    let d_row = py * stride;
                    for col in col_start..col_end {
                        let m_off = (m_row + col as usize) * 3;
                        if m_off + 3 > mask.len() {
                            break;
                        }
                        let mr = u32::from(mask[m_off]);
                        let mg = u32::from(mask[m_off + 1]);
                        let mb = u32::from(mask[m_off + 2]);
                        if (mr | mg | mb) == 0 {
                            continue;
                        }
                        let (ar, ag, ab) = if eff_a == 255 {
                            (mr, mg, mb)
                        } else {
                            (div255(mr * eff_a), div255(mg * eff_a), div255(mb * eff_a))
                        };
                        let d_off = d_row + ((left + col) as usize) * 4;
                        let db = u32::from(self.pixels[d_off]);
                        let dg = u32::from(self.pixels[d_off + 1]);
                        let dr = u32::from(self.pixels[d_off + 2]);
                        let da = u32::from(self.pixels[d_off + 3]);
                        let a_max = ar.max(ag).max(ab);
                        self.pixels[d_off] = div255(sb * ab + db * (255 - ab)) as u8;
                        self.pixels[d_off + 1] = div255(sg * ag + dg * (255 - ag)) as u8;
                        self.pixels[d_off + 2] = div255(sr * ar + dr * (255 - ar)) as u8;
                        self.pixels[d_off + 3] = (a_max + div255(da * (255 - a_max))).min(255) as u8;
                    }
                }
            }
            return;
        }

        // General brush fallback.
        for row in row_start..row_end {
            let py = top + row;
            for col in col_start..col_end {
                let px = left + col;
                let m_off = (row as usize * width as usize + col as usize) * bpp;
                if m_off + bpp > mask.len() {
                    continue;
                }
                let s = brush.sample_premul(px as f32 + 0.5, py as f32 + 0.5);
                if !cleartype {
                    let a = (f32::from(mask[m_off]) / 255.0) * op;
                    if a > 0.0 {
                        self.blend_pixel(px, py, s[0] * a, s[1] * a, s[2] * a, s[3] * a);
                    }
                } else {
                    let ar = (f32::from(mask[m_off]) / 255.0) * op * s[3];
                    let ag = (f32::from(mask[m_off + 1]) / 255.0) * op * s[3];
                    let ab = (f32::from(mask[m_off + 2]) / 255.0) * op * s[3];
                    if ar > 0.0 || ag > 0.0 || ab > 0.0 {
                        let sr = if s[3] > 0.0 { s[0] / s[3] } else { 0.0 };
                        let sg = if s[3] > 0.0 { s[1] / s[3] } else { 0.0 };
                        let sb = if s[3] > 0.0 { s[2] / s[3] } else { 0.0 };
                        let off = (py as usize) * self.stride + (px as usize) * 4;
                        let db = f32::from(self.pixels[off]) / 255.0;
                        let dg = f32::from(self.pixels[off + 1]) / 255.0;
                        let dr = f32::from(self.pixels[off + 2]) / 255.0;
                        let da = f32::from(self.pixels[off + 3]) / 255.0;
                        let a_max = ar.max(ag).max(ab);
                        self.pixels[off] = float_to_u8(sb * ab + db * (1.0 - ab));
                        self.pixels[off + 1] = float_to_u8(sg * ag + dg * (1.0 - ag));
                        self.pixels[off + 2] = float_to_u8(sr * ar + dr * (1.0 - ar));
                        self.pixels[off + 3] = float_to_u8(a_max + da * (1.0 - a_max));
                    }
                }
            }
        }
    }

    /// Copy the BGRA8 surface into a destination buffer with `dst_stride`.
    pub fn copy_to(&self, dst: &mut [u8], dst_stride: usize, rect: Option<RectU>) {
        let r = rect.unwrap_or(RectU::new(0, 0, self.width, self.height));
        let x0 = r.left.min(self.width);
        let y0 = r.top.min(self.height);
        let x1 = r.right.min(self.width);
        let y1 = r.bottom.min(self.height);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let n = ((x1 - x0) as usize) * 4;
        for row in 0..(y1 - y0) as usize {
            let s_off = (y0 as usize + row) * self.stride + (x0 as usize) * 4;
            let d_off = row * dst_stride;
            if s_off + n <= self.pixels.len() && d_off + n <= dst.len() {
                dst[d_off..d_off + n].copy_from_slice(&self.pixels[s_off..s_off + n]);
            }
        }
    }
}

#[inline]
fn collect_spans(xs: &[(f32, i32)], fill_mode: FillMode, spans: &mut Vec<(f32, f32)>) {
    spans.clear();
    match fill_mode {
        FillMode::Alternate => {
            let mut inside = false;
            let mut start = 0.0f32;
            for &(x, _) in xs {
                if !inside {
                    start = x;
                    inside = true;
                } else {
                    spans.push((start, x));
                    inside = false;
                }
            }
        }
        FillMode::Winding => {
            let mut wind = 0i32;
            let mut start = 0.0f32;
            for &(x, d) in xs {
                let prev = wind;
                wind += d;
                if prev == 0 && wind != 0 {
                    start = x;
                } else if prev != 0 && wind == 0 {
                    spans.push((start, x));
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn blit_row_linear_fp(
    dst_row: &mut [u8],
    src_row0: &[u8],
    src_row1: &[u8],
    max_x: usize,
    max_x_fp: i64,
    bx0_fp: i64,
    step_fp: i64,
    fy: u32,
    alpha_mode: AlphaMode,
    op_u8: u32,
) {
    const FP_SHIFT: u32 = 28;
    const FP_FRAC_MASK: i64 = (1i64 << FP_SHIFT) - 1;
    #[cfg(target_endian = "little")]
    {
        // SAFETY: `u32` has no invalid bit patterns; `align_to` / `align_to_mut` guarantee alignment.
        let ((dh, dm, dt), (s0h, s0m, s0t), (s1h, s1m, s1t)) =
            unsafe { (dst_row.align_to_mut::<u32>(), src_row0.align_to::<u32>(), src_row1.align_to::<u32>()) };
        if dh.is_empty()
            && dt.is_empty()
            && s0h.is_empty()
            && s0t.is_empty()
            && s1h.is_empty()
            && s1t.is_empty()
            && matches!(alpha_mode, AlphaMode::Premultiplied | AlphaMode::Unknown | AlphaMode::Ignore)
        {
            let force_opaque = alpha_mode == AlphaMode::Ignore;
            let mut bx_fp = bx0_fp;
            for dst_px in dm.iter_mut() {
                let c_fp = bx_fp.clamp(0, max_x_fp);
                let sx0 = (c_fp >> FP_SHIFT) as usize;
                let sx1 = (sx0 + 1).min(max_x);
                let fx = (((c_fp & FP_FRAC_MASK) + (1 << (FP_SHIFT - 9))) >> (FP_SHIFT - 8)) as u32;
                let mut spx = bilerp_u32(s0m[sx0], s0m[sx1], s1m[sx0], s1m[sx1], fx, fy);
                if force_opaque {
                    spx |= 0xFF00_0000;
                }
                if op_u8 < 255 {
                    spx = scale_bgra_u32(spx, op_u8);
                }
                *dst_px = blend_premul_u32_branchless(*dst_px, spx);
                bx_fp += step_fp;
            }
            return;
        }
    }
    let mut bx_fp = bx0_fp;
    for chunk in dst_row.chunks_exact_mut(4) {
        let c_fp = bx_fp.clamp(0, max_x_fp);
        let sx0 = (c_fp >> FP_SHIFT) as usize;
        let sx1 = (sx0 + 1).min(max_x);
        let fx = (((c_fp & FP_FRAC_MASK) + (1 << (FP_SHIFT - 9))) >> (FP_SHIFT - 8)) as u32;
        let o0 = sx0 * 4;
        let o1 = sx1 * 4;
        let p00 = src_pixel_to_premul_u32(
            u32::from_le_bytes([src_row0[o0], src_row0[o0 + 1], src_row0[o0 + 2], src_row0[o0 + 3]]),
            alpha_mode,
        );
        let p10 = src_pixel_to_premul_u32(
            u32::from_le_bytes([src_row0[o1], src_row0[o1 + 1], src_row0[o1 + 2], src_row0[o1 + 3]]),
            alpha_mode,
        );
        let p01 = src_pixel_to_premul_u32(
            u32::from_le_bytes([src_row1[o0], src_row1[o0 + 1], src_row1[o0 + 2], src_row1[o0 + 3]]),
            alpha_mode,
        );
        let p11 = src_pixel_to_premul_u32(
            u32::from_le_bytes([src_row1[o1], src_row1[o1 + 1], src_row1[o1 + 2], src_row1[o1 + 3]]),
            alpha_mode,
        );
        let mut spx = bilerp_u32(p00, p10, p01, p11, fx, fy);
        if op_u8 < 255 {
            spx = scale_bgra_u32(spx, op_u8);
        }
        let sa = spx >> 24;
        if sa == 255 {
            chunk.copy_from_slice(&spx.to_le_bytes());
        } else if sa != 0 {
            let d = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            chunk.copy_from_slice(&blend_premul_u32(d, spx).to_le_bytes());
        }
        bx_fp += step_fp;
    }
}

#[inline]
fn blit_row_1to1(dst_row: &mut [u8], src_row: &[u8], alpha_mode: AlphaMode, op_u8: u32) {
    #[cfg(target_endian = "little")]
    {
        // SAFETY: `u32` has no invalid bit patterns; `align_to` / `align_to_mut` guarantee alignment.
        let ((dh, dm, dt), (sh, sm, st)) = unsafe { (dst_row.align_to_mut::<u32>(), src_row.align_to::<u32>()) };
        if dh.is_empty() && dt.is_empty() && sh.is_empty() && st.is_empty() {
            match (alpha_mode, op_u8) {
                (AlphaMode::Ignore, 255) => {
                    for (d, &s) in dm.iter_mut().zip(sm) {
                        *d = s | 0xFF00_0000;
                    }
                    return;
                }
                (AlphaMode::Premultiplied | AlphaMode::Unknown, 255) => {
                    for (d, &s) in dm.iter_mut().zip(sm) {
                        *d = blend_premul_u32_branchless(*d, s);
                    }
                    return;
                }
                _ => {}
            }
        }
    }
    match (alpha_mode, op_u8) {
        (AlphaMode::Ignore, 255) => {
            for (d, s) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                d[0] = s[0];
                d[1] = s[1];
                d[2] = s[2];
                d[3] = 255;
            }
        }
        (AlphaMode::Premultiplied | AlphaMode::Unknown, 255) => {
            for (d, s) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                let spx = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                let sa = spx >> 24;
                if sa == 255 {
                    d.copy_from_slice(s);
                } else if sa != 0 {
                    let dpx = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
                    d.copy_from_slice(&blend_premul_u32(dpx, spx).to_le_bytes());
                }
            }
        }
        _ => {
            for (d, s) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                let raw = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                let mut spx = src_pixel_to_premul_u32(raw, alpha_mode);
                if op_u8 < 255 {
                    spx = scale_bgra_u32(spx, op_u8);
                }
                let sa = spx >> 24;
                if sa == 255 {
                    d.copy_from_slice(&spx.to_le_bytes());
                } else if sa != 0 {
                    let dpx = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
                    d.copy_from_slice(&blend_premul_u32(dpx, spx).to_le_bytes());
                }
            }
        }
    }
}
