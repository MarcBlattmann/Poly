//! Software CPU BGRA8 Direct2D render target (`ID2D1RenderTarget`).

use alloc::vec;
use alloc::vec::Vec;

use crate::bitmap::{AlphaMode, Bitmap, InterpolationMode};
use crate::brush::Brush;
use crate::geometry::{FillMode, Geometry};
use crate::math::{
    ColorF, Ellipse, Matrix3x2F, Point2F, RectF, RectU, RoundedRect, SizeF, SizeU, blend_premul_bgra8, ceil_f32,
    clamp01, float_to_u8, floor_f32,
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
        let clip = self.active_clip();
        if clip.is_empty() {
            return;
        }
        if clip.left == 0 && clip.top == 0 && clip.right == self.width as i32 && clip.bottom == self.height as i32 {
            for px in self.pixels.chunks_exact_mut(4) {
                px.copy_from_slice(&bgra);
            }
        } else {
            for y in clip.top..clip.bottom {
                let row = (y as usize) * self.stride;
                for x in clip.left..clip.right {
                    let off = row + (x as usize) * 4;
                    self.pixels[off..off + 4].copy_from_slice(&bgra);
                }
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
        let aliased = self.antialias_mode == AntialiasMode::Aliased;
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
            x1: f32,
            y1: f32,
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
                if (a.y - b.y).abs() <= 1e-6 {
                    continue;
                }
                if a.y < b.y {
                    edges.push(Edge { x0: a.x, y0: a.y, x1: b.x, y1: b.y, dir: 1 });
                } else {
                    edges.push(Edge { x0: b.x, y0: b.y, x1: a.x, y1: a.y, dir: -1 });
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
        let samples: usize = if self.antialias_mode == AntialiasMode::Aliased { 1 } else { 4 };
        let inv_s = 1.0 / samples as f32;
        let row_w = (x1 - x0) as usize;
        let mut cov_row = vec![0.0f32; row_w];
        let mut xs: Vec<(f32, i32)> = Vec::new();
        let mut spans: Vec<(f32, f32)> = Vec::new();

        for y in y0..y1 {
            cov_row.fill(0.0);
            for s in 0..samples {
                let sy = y as f32 + (s as f32 + 0.5) * inv_s;
                xs.clear();
                for e in &edges {
                    if e.y0 <= sy && sy < e.y1 {
                        let x = e.x0 + (sy - e.y0) * (e.x1 - e.x0) / (e.y1 - e.y0);
                        xs.push((x, e.dir));
                    }
                }
                if xs.is_empty() {
                    continue;
                }
                xs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(core::cmp::Ordering::Equal));
                spans.clear();
                match fill_mode {
                    FillMode::Alternate => {
                        let mut inside = false;
                        let mut start = 0.0f32;
                        for &(x, _) in &xs {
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
                        for &(x, d) in &xs {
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
                for &(sa, sb) in &spans {
                    if sb <= sa {
                        continue;
                    }
                    if samples == 1 {
                        let px0 = (floor_f32(sa - 0.5) as i32 + 1).max(x0);
                        let px1 = (ceil_f32(sb - 0.5) as i32 - 1).min(x1 - 1);
                        for px in px0..=px1 {
                            cov_row[(px - x0) as usize] = 1.0;
                        }
                    } else {
                        let px0 = (floor_f32(sa) as i32).max(x0);
                        let px1 = (ceil_f32(sb) as i32).min(x1);
                        for px in px0..px1 {
                            let fx0 = sa.max(px as f32);
                            let fx1 = sb.min((px + 1) as f32);
                            let c = (fx1 - fx0).max(0.0);
                            cov_row[(px - x0) as usize] += c * inv_s;
                        }
                    }
                }
            }
            for (i, &c) in cov_row.iter().enumerate() {
                if c <= 0.0 {
                    continue;
                }
                let px = x0 + i as i32;
                let cov = clamp01(c) * op;
                let col = brush.sample_premul(px as f32 + 0.5, y as f32 + 0.5);
                self.blend_pixel(px, y, col[0] * cov, col[1] * cov, col[2] * cov, col[3] * cov);
            }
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

        for y in y0..y1 {
            for x in x0..x1 {
                let u = inv.transform_point(Point2F::new(x as f32 + 0.5, y as f32 + 0.5));
                if u.x < dst.left || u.x >= dst.right || u.y < dst.top || u.y >= dst.bottom {
                    continue;
                }
                let bx = sx_base + (u.x - dst.left) * sx_scale;
                let by = sy_base + (u.y - dst.top) * sy_scale;
                let s = bitmap.sample_premul(bx, by, interpolation);
                self.blend_pixel(x, y, s[0] * op, s[1] * op, s[2] * op, s[3] * op);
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
        for row in 0..height as i32 {
            let py = top + row;
            if py < clip.top || py >= clip.bottom {
                continue;
            }
            for col in 0..width as i32 {
                let px = left + col;
                if px < clip.left || px >= clip.right {
                    continue;
                }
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
