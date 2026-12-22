//! Software rasterizer, graphics state stack, clip mask, images, and
//! `CGBitmapContext` matching the `specs/macos/CoreGraphics.framework` sheets.

use crate::bitmap::{ALPHA_ONLY, PixelFormat};
use crate::color::{BlendMode, ColorSpaceKind, Rgba, blend, ceil_f64, clamp01, convert_components, floor_f64, rem_f64};
use crate::geom::{AffineTransform, Point, Rect};
use crate::gradient::{DRAWS_AFTER_END, DRAWS_BEFORE_START, Gradient};
use crate::path::{LineCap, LineJoin, Path, Subpath, dash_subpaths, stroke_to_polygons};
use alloc::vec;
use alloc::vec::Vec;
use poly_libm::roots;

/// `CGInterpolationQuality`.
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InterpolationQuality {
    #[default]
    Default = 0,
    None = 1,
    Low = 2,
    High = 3,
    Medium = 4,
}

impl InterpolationQuality {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::None,
            2 => Self::Low,
            3 => Self::High,
            4 => Self::Medium,
            _ => Self::Default,
        }
    }
}

/// An owned raster image (snapshot for `CGBitmapContextCreateImage` or source
/// for `CGContextDrawImage` / `CGImageMaskCreate`).
#[derive(Clone, Debug)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub bytes_per_row: usize,
    pub format: PixelFormat,
    pub is_mask: bool,
    pub should_interpolate: bool,
    pub decode: Option<Vec<f64>>,
    pub data: Vec<u8>,
}

impl Image {
    /// Wrap a premultiplied BGRA8 little-endian byte buffer as an `Image`.
    /// Returns `None` if dimensions are zero, `bytes_per_row < width * 4`, or
    /// `data` is shorter than `bytes_per_row * height`.
    pub fn from_bgra8(width: usize, height: usize, bytes_per_row: usize, data: Vec<u8>) -> Option<Self> {
        let format = PixelFormat::validate_bitmap_context(
            width,
            height,
            8,
            bytes_per_row,
            Some(ColorSpaceKind::SRgb),
            crate::bitmap::BGRA8_PREMUL_INFO,
        )?;
        let required = bytes_per_row.checked_mul(height)?;
        if data.len() < required {
            return None;
        }
        Some(Self {
            width,
            height,
            bytes_per_row,
            format,
            is_mask: false,
            should_interpolate: false,
            decode: None,
            data,
        })
    }

    /// Snapshot this image into tightly packed little-endian BGRA8 `u32`
    /// pixels (`[b, g, r, a]`, premultiplied, in sRGB space).
    pub fn to_bgra8_u32(&self) -> Vec<u32> {
        let Some(total) = self.width.checked_mul(self.height) else {
            return Vec::new();
        };
        let mut out = vec![0u32; total];
        for y in 0..self.height {
            let dst_row = &mut out[y * self.width..(y + 1) * self.width];
            for (x, slot) in dst_row.iter_mut().enumerate() {
                let c = self.read_pixel(x, y, ColorSpaceKind::SRgb);
                *slot = u32::from_le_bytes([
                    crate::color::to_u8(c.b),
                    crate::color::to_u8(c.g),
                    crate::color::to_u8(c.r),
                    crate::color::to_u8(c.a),
                ]);
            }
        }
        out
    }

    /// Sample a pixel at integer coordinates `(x, y)` in `dst_space`.
    pub fn read_pixel(&self, x: usize, y: usize, dst_space: ColorSpaceKind) -> Rgba {
        let row_start = y * self.bytes_per_row;
        let row_end = (row_start + self.bytes_per_row).min(self.data.len());
        if row_start >= self.data.len() {
            return Rgba::TRANSPARENT;
        }
        let row = &self.data[row_start..row_end];
        if self.is_mask {
            let v = match self.format.bits_per_component {
                8 => f64::from(row.get(x).copied().unwrap_or(0)) / 255.0,
                _ => 0.0,
            };
            let (d0, d1) = match &self.decode {
                Some(d) if d.len() >= 2 => (d[0], d[1]),
                _ => (0.0, 1.0),
            };
            // In CG image masks, decoded value 0 paints fully (alpha = 1), 1 hides.
            let decoded = d0 + v * (d1 - d0);
            let alpha = clamp01(1.0 - decoded);
            return Rgba::new(0.0, 0.0, 0.0, alpha);
        }
        let raw = self.format.read_pixel(row, x);
        if let Some(src_space) = self.format.space
            && src_space != dst_space
        {
            if raw.a <= 1e-12 {
                return Rgba::TRANSPARENT;
            }
            let comps = [raw.r / raw.a, raw.g / raw.a, raw.b / raw.a, raw.a];
            return convert_components(src_space, dst_space, &comps).premultiply();
        }
        raw
    }

    /// Extract a sub-image matching `CGImageCreateWithImageInRect`.
    pub fn crop(&self, rect: Rect) -> Option<Image> {
        let bounds = Rect::new(0.0, 0.0, self.width as f64, self.height as f64);
        let inter = bounds.intersection(rect.standardize());
        if inter.is_null() || inter.is_empty() {
            return None;
        }
        let x0 = floor_f64(inter.origin.x).max(0.0) as usize;
        let y0 = floor_f64(inter.origin.y).max(0.0) as usize;
        let x1 = (ceil_f64(inter.origin.x + inter.size.width).max(0.0) as usize).min(self.width);
        let y1 = (ceil_f64(inter.origin.y + inter.size.height).max(0.0) as usize).min(self.height);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let nw = x1 - x0;
        let nh = y1 - y0;
        let bpp = self.format.bytes_per_pixel().max(1);
        let nbpr = nw * bpp;
        let mut out = vec![0u8; nbpr * nh];
        for row in 0..nh {
            let src_off = (y0 + row) * self.bytes_per_row + x0 * bpp;
            let dst_off = row * nbpr;
            let copy_len = nbpr.min(self.data.len().saturating_sub(src_off));
            if copy_len > 0 {
                out[dst_off..dst_off + copy_len].copy_from_slice(&self.data[src_off..src_off + copy_len]);
            }
        }
        Some(Image {
            width: nw,
            height: nh,
            bytes_per_row: nbpr,
            format: self.format,
            is_mask: self.is_mask,
            should_interpolate: self.should_interpolate,
            decode: self.decode.clone(),
            data: out,
        })
    }
}

/// Graphics state saved/restored by `CGContextSaveGState` / `RestoreGState`.
#[derive(Clone, Debug)]
pub struct GState {
    pub ctm: AffineTransform,
    /// Non-premultiplied fill colour in destination space.
    pub fill_color: Rgba,
    /// Non-premultiplied stroke colour in destination space.
    pub stroke_color: Rgba,
    pub alpha: f64,
    pub blend_mode: BlendMode,
    pub line_width: f64,
    pub line_cap: LineCap,
    pub line_join: LineJoin,
    pub miter_limit: f64,
    pub dash_phase: f64,
    pub dash_pattern: Vec<f64>,
    pub should_antialias: bool,
    pub interpolation_quality: InterpolationQuality,
    /// Device-space coverage mask (`width * height` values in `0.0..=1.0`).
    /// `None` means unclipped (full bitmap).
    pub clip_mask: Option<Vec<f64>>,
    /// Device-space clip bounding box (in y-up user-equivalent device space).
    pub clip_box: Rect,
}

impl GState {
    pub fn default_for(width: usize, height: usize) -> Self {
        Self {
            ctm: AffineTransform::IDENTITY,
            fill_color: Rgba::BLACK,
            stroke_color: Rgba::BLACK,
            alpha: 1.0,
            blend_mode: BlendMode::Normal,
            line_width: 1.0,
            line_cap: LineCap::Butt,
            line_join: LineJoin::Miter,
            miter_limit: 10.0,
            dash_phase: 0.0,
            dash_pattern: Vec::new(),
            should_antialias: true,
            interpolation_quality: InterpolationQuality::Default,
            clip_mask: None,
            clip_box: Rect::new(0.0, 0.0, width as f64, height as f64),
        }
    }
}

/// Software bitmap drawing context state.
#[derive(Clone, Debug)]
pub struct ContextState {
    pub width: usize,
    pub height: usize,
    pub bytes_per_row: usize,
    pub format: PixelFormat,
    pub state: GState,
    pub stack: Vec<GState>,
    pub path: Path,
}

impl ContextState {
    pub fn new(width: usize, height: usize, bytes_per_row: usize, format: PixelFormat) -> Self {
        Self {
            width,
            height,
            bytes_per_row,
            format,
            state: GState::default_for(width, height),
            stack: Vec::new(),
            path: Path::new(),
        }
    }

    /// Convenience constructor for a premultiplied BGRA8 little-endian sRGB
    /// bitmap context (matching `IOSurface` / Window Server framebuffers).
    pub fn new_bgra8(width: usize, height: usize, bytes_per_row: usize) -> Option<Self> {
        let format = PixelFormat::validate_bitmap_context(
            width,
            height,
            8,
            bytes_per_row,
            Some(ColorSpaceKind::SRgb),
            crate::bitmap::BGRA8_PREMUL_INFO,
        )?;
        Some(Self::new(width, height, bytes_per_row, format))
    }

    /// Snapshot a backing pixel buffer into an owned [`Image`].
    pub fn create_image(&self, buf: &[u8]) -> Image {
        let len = self.bytes_per_row.saturating_mul(self.height).min(buf.len());
        Image {
            width: self.width,
            height: self.height,
            bytes_per_row: self.bytes_per_row,
            format: self.format,
            is_mask: false,
            should_interpolate: false,
            decode: None,
            data: buf[..len].to_vec(),
        }
    }

    pub fn dst_space(&self) -> ColorSpaceKind {
        self.format.space.unwrap_or(ColorSpaceKind::SRgb)
    }

    /// Transform from user space (y-up) to buffer device space (row 0 at top, y-down).
    pub fn user_to_device(&self) -> AffineTransform {
        let flip = AffineTransform::new(1.0, 0.0, 0.0, -1.0, 0.0, self.height as f64);
        self.state.ctm.concat(flip)
    }

    pub fn save_gstate(&mut self) {
        self.stack.push(self.state.clone());
    }

    pub fn restore_gstate(&mut self) {
        if let Some(prev) = self.stack.pop() {
            self.state = prev;
        }
    }

    pub fn set_alpha(&mut self, alpha: f64) {
        self.state.alpha = clamp01(alpha);
    }

    pub fn set_fill_color(&mut self, space: ColorSpaceKind, comps: &[f64]) {
        self.state.fill_color = convert_components(space, self.dst_space(), comps);
    }

    pub fn set_stroke_color(&mut self, space: ColorSpaceKind, comps: &[f64]) {
        self.state.stroke_color = convert_components(space, self.dst_space(), comps);
    }

    pub fn set_line_dash(&mut self, phase: f64, pattern: &[f64]) {
        self.state.dash_phase = phase;
        self.state.dash_pattern.clear();
        if !pattern.is_empty() && pattern.iter().all(|&l| l >= 0.0 && l.is_finite()) && pattern.iter().any(|&l| l > 0.0)
        {
            self.state.dash_pattern.extend_from_slice(pattern);
        }
    }

    fn effective_fill(&self) -> Rgba {
        let c = self.state.fill_color.clamp01();
        Rgba::new(c.r, c.g, c.b, c.a * self.state.alpha).premultiply()
    }

    fn effective_stroke(&self) -> Rgba {
        let c = self.state.stroke_color.clamp01();
        Rgba::new(c.r, c.g, c.b, c.a * self.state.alpha).premultiply()
    }

    fn clip_at(&self, x: usize, y: usize) -> f64 {
        match &self.state.clip_mask {
            Some(mask) => mask[y * self.width + x],
            None => 1.0,
        }
    }

    fn ensure_clip_mask(&mut self) -> &mut Vec<f64> {
        let len = self.width * self.height;
        self.state.clip_mask.get_or_insert_with(|| vec![1.0; len])
    }

    /// Intersect the clip mask with `rect` (in user space).
    pub fn clip_to_rect(&mut self, rect: Rect) {
        if rect.is_null() || rect.is_empty() {
            let mask = self.ensure_clip_mask();
            mask.fill(0.0);
            self.state.clip_box = Rect::ZERO;
            return;
        }
        let mut p = Path::new();
        p.add_rect(rect, None);
        let dev_path = p.transformed(self.user_to_device());
        let cov = rasterize_path(&dev_path, self.width, self.height, false, self.state.should_antialias);
        let mask = self.ensure_clip_mask();
        for (m, c) in mask.iter_mut().zip(cov.iter()) {
            *m *= *c;
        }
        // Track clip bounding box in user-aligned coordinates (y-up).
        let dev_box = rect.apply(self.state.ctm);
        let inter = self.state.clip_box.intersection(dev_box);
        self.state.clip_box = if inter.is_null() { Rect::ZERO } else { inter };
    }

    /// Intersect the clip mask with the current path and clear the path.
    pub fn clip(&mut self, eo_fill: bool) {
        let dev_path = self.path.transformed(self.user_to_device());
        self.path.clear();
        let cov = rasterize_path(&dev_path, self.width, self.height, eo_fill, self.state.should_antialias);
        let mask = self.ensure_clip_mask();
        for (m, c) in mask.iter_mut().zip(cov.iter()) {
            *m *= *c;
        }
    }

    /// Intersect the clip mask with `image` mapped into `rect`.
    pub fn clip_to_mask(&mut self, rect: Rect, image: &Image) {
        let r = rect.standardize();
        if r.is_empty() || image.width == 0 || image.height == 0 {
            self.ensure_clip_mask().fill(0.0);
            return;
        }
        let inv = self.user_to_device().invert();
        let dst_space = self.dst_space();
        let (w, h) = (self.width, self.height);
        let len = w * h;
        let mut mask = self.state.clip_mask.take().unwrap_or_else(|| vec![1.0; len]);
        for y in 0..h {
            for x in 0..w {
                let u = Point::new(x as f64 + 0.5, y as f64 + 0.5).apply(inv);
                if u.x >= r.origin.x
                    && u.x < r.origin.x + r.size.width
                    && u.y >= r.origin.y
                    && u.y < r.origin.y + r.size.height
                {
                    let sx = (u.x - r.origin.x) / r.size.width * image.width as f64;
                    let sy = (1.0 - (u.y - r.origin.y) / r.size.height) * image.height as f64;
                    let ix = (floor_f64(sx) as isize).clamp(0, image.width as isize - 1) as usize;
                    let iy = (floor_f64(sy) as isize).clamp(0, image.height as isize - 1) as usize;
                    let a = image.read_pixel(ix, iy, dst_space).a;
                    mask[y * w + x] *= clamp01(a);
                } else {
                    mask[y * w + x] = 0.0;
                }
            }
        }
        self.state.clip_mask = Some(mask);
    }

    pub fn fill_rect(&self, buf: &mut [u8], rect: Rect) {
        if rect.is_null() || rect.is_empty() {
            return;
        }
        if rect.is_infinite() {
            let src = self.effective_fill();
            self.composite_uniform(buf, src);
            return;
        }
        let mut p = Path::new();
        p.add_rect(rect, None);
        self.fill_any_path(buf, &p, false);
    }

    pub fn clear_rect(&self, buf: &mut [u8], rect: Rect) {
        if rect.is_null() || rect.is_empty() {
            return;
        }
        let cov = if rect.is_infinite() {
            vec![1.0; self.width * self.height]
        } else {
            let mut p = Path::new();
            p.add_rect(rect, None);
            let dev = p.transformed(self.user_to_device());
            rasterize_path(&dev, self.width, self.height, false, self.state.should_antialias)
        };
        for y in 0..self.height {
            let row_start = y * self.bytes_per_row;
            let row = &mut buf[row_start..row_start + self.bytes_per_row];
            for x in 0..self.width {
                let c = cov[y * self.width + x] * self.clip_at(x, y);
                if c <= 0.0 {
                    continue;
                }
                let dst = self.format.read_pixel(row, x);
                let out = dst.scale(1.0 - c);
                self.format.write_pixel(row, x, out);
            }
        }
    }

    pub fn fill_ellipse_in_rect(&self, buf: &mut [u8], rect: Rect) {
        let mut p = Path::new();
        p.add_ellipse_in_rect(rect, None);
        self.fill_any_path(buf, &p, false);
    }

    pub fn fill_path(&mut self, buf: &mut [u8], eo_fill: bool) {
        let p = core::mem::take(&mut self.path);
        self.fill_any_path(buf, &p, eo_fill);
    }

    pub fn stroke_path(&mut self, buf: &mut [u8]) {
        let p = core::mem::take(&mut self.path);
        self.stroke_any_path(buf, &p, self.state.line_width);
    }

    pub fn stroke_rect(&self, buf: &mut [u8], rect: Rect, width: f64) {
        let mut p = Path::new();
        p.add_rect(rect, None);
        self.stroke_any_path(buf, &p, width);
    }

    pub fn fill_any_path(&self, buf: &mut [u8], path: &Path, eo_fill: bool) {
        if path.is_empty() {
            return;
        }
        let dev = path.transformed(self.user_to_device());
        let cov = rasterize_path(&dev, self.width, self.height, eo_fill, self.state.should_antialias);
        let src = self.effective_fill();
        self.composite_coverage(buf, &cov, src);
    }

    pub fn stroke_any_path(&self, buf: &mut [u8], path: &Path, line_width: f64) {
        if path.is_empty() || line_width <= 0.0 {
            return;
        }
        let mut subpaths = path.flatten(0.1);
        if !self.state.dash_pattern.is_empty() {
            subpaths = dash_subpaths(&subpaths, self.state.dash_phase, &self.state.dash_pattern);
        }
        let polys = stroke_to_polygons(
            &subpaths,
            line_width,
            self.state.line_cap,
            self.state.line_join,
            self.state.miter_limit,
        );
        if polys.is_empty() {
            return;
        }
        let u2d = self.user_to_device();
        let dev_polys: Vec<Subpath> = polys
            .into_iter()
            .map(|sp| Subpath { points: sp.points.into_iter().map(|pt| pt.apply(u2d)).collect(), closed: true })
            .collect();
        let cov = rasterize_subpaths(&dev_polys, self.width, self.height, false, self.state.should_antialias);
        let src = self.effective_stroke();
        self.composite_coverage(buf, &cov, src);
    }

    fn composite_uniform(&self, buf: &mut [u8], src: Rgba) {
        for y in 0..self.height {
            let row_start = y * self.bytes_per_row;
            let row = &mut buf[row_start..row_start + self.bytes_per_row];
            for x in 0..self.width {
                let c = self.clip_at(x, y);
                if c <= 0.0 {
                    continue;
                }
                let dst = self.format.read_pixel(row, x);
                let out = blend_with_coverage(src, dst, self.state.blend_mode, c);
                self.format.write_pixel(row, x, out);
            }
        }
    }

    fn composite_coverage(&self, buf: &mut [u8], cov: &[f64], src: Rgba) {
        for y in 0..self.height {
            let row_start = y * self.bytes_per_row;
            let row = &mut buf[row_start..row_start + self.bytes_per_row];
            for x in 0..self.width {
                let c = cov[y * self.width + x] * self.clip_at(x, y);
                if c <= 0.0 {
                    continue;
                }
                let dst = self.format.read_pixel(row, x);
                let out = blend_with_coverage(src, dst, self.state.blend_mode, c);
                self.format.write_pixel(row, x, out);
            }
        }
    }

    /// Draw `image` into `rect` (user space) with resampling matching the
    /// context's interpolation quality.
    pub fn draw_image(&self, buf: &mut [u8], rect: Rect, image: &Image) {
        let r = rect.standardize();
        if r.is_empty() || image.width == 0 || image.height == 0 {
            return;
        }
        let mut p = Path::new();
        p.add_rect(r, None);
        let dev = p.transformed(self.user_to_device());
        let cov = rasterize_path(&dev, self.width, self.height, false, self.state.should_antialias);
        let inv = self.user_to_device().invert();
        let dst_space = self.dst_space();
        let alpha = self.state.alpha;
        let q = self.state.interpolation_quality;

        for y in 0..self.height {
            let row_start = y * self.bytes_per_row;
            let row = &mut buf[row_start..row_start + self.bytes_per_row];
            for x in 0..self.width {
                let c = cov[y * self.width + x] * self.clip_at(x, y);
                if c <= 0.0 {
                    continue;
                }
                let u = Point::new(x as f64 + 0.5, y as f64 + 0.5).apply(inv);
                let fx = ((u.x - r.origin.x) / r.size.width).clamp(0.0, 1.0);
                let fy = (1.0 - (u.y - r.origin.y) / r.size.height).clamp(0.0, 1.0);
                let sampled = match q {
                    InterpolationQuality::None => {
                        let ix = ((fx * image.width as f64) as usize).min(image.width - 1);
                        let iy = ((fy * image.height as f64) as usize).min(image.height - 1);
                        image.read_pixel(ix, iy, dst_space)
                    }
                    _ => sample_bilinear(image, fx, fy, dst_space),
                };
                let src = sampled.scale(alpha);
                let dst = self.format.read_pixel(row, x);
                let out = blend_with_coverage(src, dst, self.state.blend_mode, c);
                self.format.write_pixel(row, x, out);
            }
        }
    }

    pub fn draw_linear_gradient(&self, buf: &mut [u8], grad: &Gradient, start: Point, end: Point, options: u32) {
        let dx = end.x - start.x;
        let dy = end.y - start.y;
        let len_sq = dx * dx + dy * dy;
        if len_sq <= 1e-18 {
            return;
        }
        let inv = self.user_to_device().invert();
        let dst_space = self.dst_space();
        let alpha = self.state.alpha;
        let before = options & DRAWS_BEFORE_START != 0;
        let after = options & DRAWS_AFTER_END != 0;

        for y in 0..self.height {
            let row_start = y * self.bytes_per_row;
            let row = &mut buf[row_start..row_start + self.bytes_per_row];
            for x in 0..self.width {
                let c = self.clip_at(x, y);
                if c <= 0.0 {
                    continue;
                }
                let u = Point::new(x as f64 + 0.5, y as f64 + 0.5).apply(inv);
                let t = ((u.x - start.x) * dx + (u.y - start.y) * dy) / len_sq;
                if (t < 0.0 && !before) || (t > 1.0 && !after) {
                    continue;
                }
                let src = grad.sample(t.clamp(0.0, 1.0), dst_space).scale(alpha);
                let dst = self.format.read_pixel(row, x);
                let out = blend_with_coverage(src, dst, self.state.blend_mode, c);
                self.format.write_pixel(row, x, out);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_radial_gradient(
        &self,
        buf: &mut [u8],
        grad: &Gradient,
        start_center: Point,
        start_radius: f64,
        end_center: Point,
        end_radius: f64,
        options: u32,
    ) {
        let inv = self.user_to_device().invert();
        let dst_space = self.dst_space();
        let alpha = self.state.alpha;
        let before = options & DRAWS_BEFORE_START != 0;
        let after = options & DRAWS_AFTER_END != 0;

        let cx = end_center.x - start_center.x;
        let cy = end_center.y - start_center.y;
        let dr = end_radius - start_radius;
        let qa = cx * cx + cy * cy - dr * dr;

        for y in 0..self.height {
            let row_start = y * self.bytes_per_row;
            let row = &mut buf[row_start..row_start + self.bytes_per_row];
            for x in 0..self.width {
                let c = self.clip_at(x, y);
                if c <= 0.0 {
                    continue;
                }
                let u = Point::new(x as f64 + 0.5, y as f64 + 0.5).apply(inv);
                let px = u.x - start_center.x;
                let py = u.y - start_center.y;
                let t = solve_radial_t(px, py, cx, cy, start_radius, dr, qa);
                let Some(t) = t else {
                    continue;
                };
                if (t < 0.0 && !before) || (t > 1.0 && !after) {
                    continue;
                }
                let src = grad.sample(t.clamp(0.0, 1.0), dst_space).scale(alpha);
                let dst = self.format.read_pixel(row, x);
                let out = blend_with_coverage(src, dst, self.state.blend_mode, c);
                self.format.write_pixel(row, x, out);
            }
        }
    }
}

fn solve_radial_t(px: f64, py: f64, cx: f64, cy: f64, r0: f64, dr: f64, qa: f64) -> Option<f64> {
    let qb = -2.0 * (px * cx + py * cy + r0 * dr);
    let qc = px * px + py * py - r0 * r0;
    if qa.abs() <= 1e-12 {
        if qb.abs() <= 1e-12 {
            return None;
        }
        let t = -qc / qb;
        return (r0 + t * dr >= 0.0).then_some(t);
    }
    let disc = qb * qb - 4.0 * qa * qc;
    if disc < 0.0 {
        return None;
    }
    let sd = roots::sqrt(disc);
    let t0 = (-qb - sd) / (2.0 * qa);
    let t1 = (-qb + sd) / (2.0 * qa);
    let hi = t0.max(t1);
    let lo = t0.min(t1);
    if r0 + hi * dr >= 0.0 {
        Some(hi)
    } else if r0 + lo * dr >= 0.0 {
        Some(lo)
    } else {
        None
    }
}

fn sample_bilinear(image: &Image, fx: f64, fy: f64, dst_space: ColorSpaceKind) -> Rgba {
    let gx = fx * image.width as f64 - 0.5;
    let gy = fy * image.height as f64 - 0.5;
    let x0 = floor_f64(gx);
    let y0 = floor_f64(gy);
    let tx = (gx - x0).clamp(0.0, 1.0);
    let ty = (gy - y0).clamp(0.0, 1.0);
    let ix0 = (x0 as isize).clamp(0, image.width as isize - 1) as usize;
    let iy0 = (y0 as isize).clamp(0, image.height as isize - 1) as usize;
    let ix1 = (ix0 + 1).min(image.width - 1);
    let iy1 = (iy0 + 1).min(image.height - 1);
    let c00 = image.read_pixel(ix0, iy0, dst_space);
    let c10 = image.read_pixel(ix1, iy0, dst_space);
    let c01 = image.read_pixel(ix0, iy1, dst_space);
    let c11 = image.read_pixel(ix1, iy1, dst_space);
    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;
    Rgba::new(
        c00.r * w00 + c10.r * w10 + c01.r * w01 + c11.r * w11,
        c00.g * w00 + c10.g * w10 + c01.g * w01 + c11.g * w11,
        c00.b * w00 + c10.b * w10 + c01.b * w01 + c11.b * w11,
        c00.a * w00 + c10.a * w10 + c01.a * w01 + c11.a * w11,
    )
}

#[inline]
fn blend_with_coverage(src: Rgba, dst: Rgba, mode: BlendMode, cov: f64) -> Rgba {
    let blended = blend(src, dst, mode);
    if cov >= 1.0 {
        blended
    } else {
        Rgba::new(
            dst.r + (blended.r - dst.r) * cov,
            dst.g + (blended.g - dst.g) * cov,
            dst.b + (blended.b - dst.b) * cov,
            dst.a + (blended.a - dst.a) * cov,
        )
    }
}

/// Quantise raw area coverage `c` using the CoreGraphics rule observed in the
/// spec sheets (`A = floor(256c + 0.5)`; opaque alpha is `A - 1` for `A >= 1`).
#[inline]
fn quantise_coverage(c: f64, antialias: bool) -> f64 {
    let aq = floor_f64(256.0 * clamp01(c) + 0.5);
    if aq < 1.0 {
        0.0
    } else if antialias {
        (aq - 1.0) / 255.0
    } else {
        1.0
    }
}

/// Rasterize a path (already transformed to device space) into a `width * height`
/// coverage buffer.
pub fn rasterize_path(path: &Path, width: usize, height: usize, eo_fill: bool, antialias: bool) -> Vec<f64> {
    let subpaths = path.flatten(0.1);
    rasterize_subpaths(&subpaths, width, height, eo_fill, antialias)
}

/// Exact analytic signed-area scanline rasterizer for flattened subpaths.
pub fn rasterize_subpaths(
    subpaths: &[Subpath],
    width: usize,
    height: usize,
    eo_fill: bool,
    antialias: bool,
) -> Vec<f64> {
    let mut out = vec![0.0; width * height];
    if width == 0 || height == 0 || subpaths.is_empty() {
        return out;
    }

    // Collect directed edges (always closed for fill).
    let mut edges: Vec<(f64, f64, f64, f64)> = Vec::new();
    for sp in subpaths {
        let n = sp.points.len();
        if n < 2 {
            continue;
        }
        for i in 0..n {
            let a = sp.points[i];
            let b = sp.points[(i + 1) % n];
            if (b.y - a.y).abs() > 1e-12 {
                edges.push((a.x, a.y, b.x, b.y));
            }
        }
    }
    if edges.is_empty() {
        return out;
    }

    let mut cover = vec![0.0; width];
    let mut area = vec![0.0; width];
    let h_f = height as f64;
    let w_f = width as f64;

    for y in 0..height {
        let y0 = y as f64;
        let y1 = y0 + 1.0;
        let mut touched = false;
        cover.fill(0.0);
        area.fill(0.0);

        for &(x0, ey0, x1, ey1) in &edges {
            if !x0.is_finite() || !ey0.is_finite() || !x1.is_finite() || !ey1.is_finite() {
                continue;
            }
            let (mut ax, mut ay, mut bx, mut by, dir) =
                if ey0 <= ey1 { (x0, ey0, x1, ey1, 1.0) } else { (x1, ey1, x0, ey0, -1.0) };
            if by <= y0 || ay >= y1 {
                continue;
            }
            touched = true;
            // Clip vertically to [y0, y1].
            if ay < y0 {
                let t = (y0 - ay) / (by - ay);
                ax += (bx - ax) * t;
                ay = y0;
            }
            if by > y1 {
                let t = (y1 - ay) / (by - ay);
                bx = ax + (bx - ax) * t;
                by = y1;
            }
            let dy_full = (by - ay) * dir;
            if dy_full == 0.0 {
                continue;
            }
            // Split horizontally across pixel cell boundaries.
            let (sx, sy, ex, ey, sdir) = if ax <= bx { (ax, ay, bx, by, dir) } else { (bx, by, ax, ay, -dir) };
            let dx = ex - sx;
            if dx <= 1e-12 {
                if sx < 0.0 {
                    cover[0] += dy_full;
                    area[0] += dy_full;
                } else if sx < w_f {
                    let u = floor_f64(sx) as usize;
                    if u < width {
                        cover[u] += dy_full;
                        area[u] += dy_full * (1.0 - (sx - u as f64));
                    }
                }
                continue;
            }
            let mut cx = sx;
            let mut cy = sy;
            if cx < 0.0 {
                let next_x = 0.0_f64.min(ex);
                let next_y = cy + (ey - cy) * ((next_x - cx) / (ex - cx));
                let dy = (next_y - cy) * sdir;
                cover[0] += dy;
                area[0] += dy;
                cx = next_x;
                cy = next_y;
            }
            let end_x = ex.min(w_f);
            while cx < end_x - 1e-12 {
                let cell = floor_f64(cx);
                let next_x = (cell + 1.0).min(end_x);
                if next_x <= cx {
                    break;
                }
                let next_y = cy + (ey - cy) * ((next_x - cx) / (ex - cx));
                let dy = (next_y - cy) * sdir;
                let u = cell as usize;
                if u < width {
                    let mid_x = 0.5 * (cx + next_x);
                    cover[u] += dy;
                    area[u] += dy * (1.0 - (mid_x - cell));
                }
                cx = next_x;
                cy = next_y;
            }
        }
        if !touched || y0 >= h_f || w_f <= 0.0 {
            continue;
        }
        let mut running = 0.0;
        let row = &mut out[y * width..(y + 1) * width];
        for x in 0..width {
            let w = running + area[x];
            let raw = if eo_fill {
                let m = rem_f64(w.abs(), 2.0);
                if m > 1.0 { 2.0 - m } else { m }
            } else {
                w.abs().min(1.0)
            };
            row[x] = quantise_coverage(raw, antialias);
            running += cover[x];
        }
    }
    let _ = ALPHA_ONLY;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitmap::ALPHA_PREMULTIPLIED_LAST;

    #[test]
    fn fill_rect_subpixel_coverage_matches_spec() {
        let fmt =
            PixelFormat::validate_bitmap_context(16, 1, 8, 64, Some(ColorSpaceKind::SRgb), ALPHA_PREMULTIPLIED_LAST)
                .unwrap();
        // Width k/16 gives alpha 16k - 1 (0f, 1f, 2f, ..., ef, ff).
        for k in 1..=16 {
            let mut buf = vec![0u8; 64];
            let mut ctx = ContextState::new(16, 1, 64, fmt);
            ctx.set_fill_color(ColorSpaceKind::SRgb, &[0.0, 0.0, 0.0, 1.0]);
            ctx.fill_rect(&mut buf, Rect::new(0.0, 0.0, k as f64 / 16.0, 1.0));
            assert_eq!(buf[3], (16 * k - 1) as u8, "k={k}");
        }

        // 0.5 x 0.5 square in a pixel gives alpha 0x3f.
        let mut buf = vec![0u8; 64];
        let mut ctx = ContextState::new(16, 1, 64, fmt);
        ctx.set_fill_color(ColorSpaceKind::SRgb, &[0.0, 0.0, 0.0, 1.0]);
        ctx.fill_rect(&mut buf, Rect::new(0.0, 0.0, 0.5, 0.5));
        assert_eq!(buf[3], 0x3f);

        // 1.5 x 1.5 rect at (0.25, 0.25) gives alpha 0x8f on all 4 pixels.
        let mut buf4 = vec![0u8; 16 * 2 * 4];
        let mut ctx4 = ContextState::new(4, 2, 16, fmt);
        ctx4.set_fill_color(ColorSpaceKind::SRgb, &[0.0, 0.0, 0.0, 1.0]);
        ctx4.fill_rect(&mut buf4, Rect::new(0.25, 0.25, 1.5, 1.5));
        assert_eq!(buf4[3], 0x8f);
        assert_eq!(buf4[7], 0x8f);
        assert_eq!(buf4[16 + 3], 0x8f);
        assert_eq!(buf4[16 + 7], 0x8f);
    }

    #[test]
    fn fill_rect_padding_untouched_and_clear_ignores_blend() {
        let fmt =
            PixelFormat::validate_bitmap_context(2, 2, 8, 12, Some(ColorSpaceKind::SRgb), ALPHA_PREMULTIPLIED_LAST)
                .unwrap();
        let mut buf = vec![0xaa; 24];
        let mut ctx = ContextState::new(2, 2, 12, fmt);
        ctx.set_fill_color(ColorSpaceKind::SRgb, &[1.0, 0.5, 0.25, 1.0]);
        ctx.fill_rect(&mut buf, Rect::new(0.0, 0.0, 2.0, 2.0));
        assert_eq!(&buf[0..4], &[0xff, 0x80, 0x40, 0xff]);
        assert_eq!(&buf[8..12], &[0xaa, 0xaa, 0xaa, 0xaa]);
        assert_eq!(&buf[20..24], &[0xaa, 0xaa, 0xaa, 0xaa]);

        ctx.state.blend_mode = BlendMode::Multiply;
        ctx.clear_rect(&mut buf, Rect::new(0.0, 0.0, 1.0, 2.0));
        assert_eq!(&buf[0..4], &[0, 0, 0, 0]);
        assert_eq!(ctx.state.blend_mode, BlendMode::Multiply);
    }

    #[test]
    fn gstate_save_restore_and_user_to_device() {
        let fmt =
            PixelFormat::validate_bitmap_context(8, 8, 8, 32, Some(ColorSpaceKind::SRgb), ALPHA_PREMULTIPLIED_LAST)
                .unwrap();
        let mut ctx = ContextState::new(8, 8, 32, fmt);
        ctx.state.ctm = ctx.state.ctm.translate(3.0, 2.0).scale(2.0, 2.0);
        let u2d = ctx.user_to_device();
        assert_eq!(u2d, AffineTransform::new(2.0, 0.0, 0.0, -2.0, 3.0, 6.0));
        assert_eq!(Point::new(1.0, 1.0).apply(u2d), Point::new(5.0, 4.0));
        assert_eq!(Point::new(9.0, 4.0).apply(u2d.invert()), Point::new(3.0, 1.0));

        ctx.save_gstate();
        ctx.state.alpha = 0.25;
        ctx.state.blend_mode = BlendMode::Multiply;
        ctx.restore_gstate();
        assert_eq!(ctx.state.alpha, 1.0);
        assert_eq!(ctx.state.blend_mode, BlendMode::Normal);
    }

    #[test]
    fn stroke_horizontal_lines_match_spec() {
        let fmt =
            PixelFormat::validate_bitmap_context(6, 6, 8, 24, Some(ColorSpaceKind::SRgb), ALPHA_PREMULTIPLIED_LAST)
                .unwrap();
        let mut buf = vec![0u8; 6 * 24];
        let mut ctx = ContextState::new(6, 6, 24, fmt);
        ctx.state.line_width = 1.0;
        ctx.path.move_to(Point::new(0.0, 2.5), None);
        ctx.path.line_to(Point::new(6.0, 2.5), None);
        ctx.stroke_path(&mut buf);
        // y=2.5 in y-up height=6 is device row 3 (y in [3,4]).
        assert_eq!(buf[3 * 24 + 3], 0xff);
        assert_eq!(buf[2 * 24 + 3], 0x00);
        assert_eq!(buf[4 * 24 + 3], 0x00);
    }

    #[test]
    fn eo_fill_nested_squares_leaves_hole() {
        let fmt =
            PixelFormat::validate_bitmap_context(8, 8, 8, 32, Some(ColorSpaceKind::SRgb), ALPHA_PREMULTIPLIED_LAST)
                .unwrap();
        let mut buf = vec![0u8; 8 * 32];
        let mut ctx = ContextState::new(8, 8, 32, fmt);
        ctx.path.add_rect(Rect::new(1.0, 1.0, 6.0, 6.0), None);
        ctx.path.add_rect(Rect::new(3.0, 3.0, 2.0, 2.0), None);
        ctx.fill_path(&mut buf, true);
        assert_eq!(buf[2 * 32 + 2 * 4 + 3], 0xff);
        assert_eq!(buf[4 * 32 + 4 * 4 + 3], 0x00);
    }

    #[test]
    fn linear_gradient_red_to_blue_and_extend_flags() {
        let fmt =
            PixelFormat::validate_bitmap_context(17, 1, 8, 68, Some(ColorSpaceKind::SRgb), ALPHA_PREMULTIPLIED_LAST)
                .unwrap();
        let grad = Gradient::from_components(ColorSpaceKind::SRgb, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0], None, 2)
            .unwrap();
        let mut buf = vec![0u8; 68];
        let ctx = ContextState::new(17, 1, 68, fmt);
        ctx.draw_linear_gradient(&mut buf, &grad, Point::new(0.0, 0.0), Point::new(17.0, 0.0), 0);
        // Pixel 0 centre is x=0.5 => t=0.5/17: r=round(255*16.5/17)=248, b=8.
        assert_eq!(&buf[0..4], &[0xf8, 0x00, 0x08, 0xff]);
        assert_eq!(&buf[8 * 4..9 * 4], &[0x80, 0x00, 0x80, 0xff]);
        assert_eq!(&buf[16 * 4..17 * 4], &[0x08, 0x00, 0xf8, 0xff]);

        let mut buf2 = vec![0u8; 68];
        ctx.draw_linear_gradient(&mut buf2, &grad, Point::new(4.0, 0.0), Point::new(8.0, 0.0), 0);
        assert_eq!(buf2[3], 0);
        assert_eq!(buf2[10 * 4 + 3], 0);

        let mut buf3 = vec![0u8; 68];
        ctx.draw_linear_gradient(
            &mut buf3,
            &grad,
            Point::new(4.0, 0.0),
            Point::new(8.0, 0.0),
            DRAWS_BEFORE_START | DRAWS_AFTER_END,
        );
        assert_eq!(&buf3[0..4], &[0xff, 0x00, 0x00, 0xff]);
        assert_eq!(&buf3[16 * 4..17 * 4], &[0x00, 0x00, 0xff, 0xff]);
    }
}
