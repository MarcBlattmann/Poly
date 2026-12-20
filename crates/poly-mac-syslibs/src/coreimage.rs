//! Clean-room `CoreImage.framework` (`<CoreImage/CIDetector.h>`,
//! `<CoreImage/CIImage.h>`, `<CoreImage/CIFilter.h>`, `<CoreImage/CIContext.h>`)
//! with real CPU evaluation over premultiplied BGRA8 pixel buffers.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

pub const CI_DETECTOR_ACCURACY: &str = "CIDetectorAccuracy";
pub const CI_DETECTOR_ACCURACY_HIGH: &str = "CIDetectorAccuracyHigh";
pub const CI_DETECTOR_ACCURACY_LOW: &str = "CIDetectorAccuracyLow";
pub const CI_DETECTOR_TYPE_FACE: &str = "CIDetectorTypeFace";
pub const CI_DETECTOR_TYPE_TEXT: &str = "CIDetectorTypeText";

pub const CI_FILTER_GAUSSIAN_BLUR: &str = "CIGaussianBlur";
pub const CI_FILTER_COLOR_CONTROLS: &str = "CIColorControls";
pub const CI_FILTER_SOURCE_OVER_COMPOSITING: &str = "CISourceOverCompositing";
pub const CI_FILTER_CROP: &str = "CICrop";
pub const CI_FILTER_AFFINE_TRANSFORM: &str = "CIAffineTransform";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectorConfig {
    pub detector_type: String,
    pub high_accuracy: bool,
}

impl DetectorConfig {
    pub fn new(detector_type: &str, accuracy: Option<&str>) -> Self {
        let high = matches!(accuracy, Some(CI_DETECTOR_ACCURACY_HIGH));
        Self { detector_type: String::from(detector_type), high_accuracy: high }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageExtent {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl ImageExtent {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0, width: 0.0, height: 0.0 };

    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { x, y, width, height }
    }
}

/// 2D affine matrix (`CGAffineTransform`: `x' = a*x + c*y + tx`, `y' = b*x + d*y + ty`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CiAffineTransform {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

impl Default for CiAffineTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl CiAffineTransform {
    pub const IDENTITY: Self = Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 };

    pub const fn translation(tx: f64, ty: f64) -> Self {
        Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx, ty }
    }

    pub const fn scale(sx: f64, sy: f64) -> Self {
        Self { a: sx, b: 0.0, c: 0.0, d: sy, tx: 0.0, ty: 0.0 }
    }
}

/// CPU-backed premultiplied BGRA8 image (`u32::from_le_bytes([b, g, r, a])`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiImage {
    width: usize,
    height: usize,
    pixels: Vec<u32>,
}

impl Default for CiImage {
    fn default() -> Self {
        Self::empty()
    }
}

impl CiImage {
    pub const fn empty() -> Self {
        Self { width: 0, height: 0, pixels: Vec::new() }
    }

    pub fn solid(width: usize, height: usize, bgra: u32) -> Self {
        let Some(len) = width.checked_mul(height) else {
            return Self::empty();
        };
        if len == 0 {
            return Self::empty();
        }
        Self { width, height, pixels: vec![bgra; len] }
    }

    pub fn from_bgra8_pixels(width: usize, height: usize, pixels: Vec<u32>) -> Option<Self> {
        let len = width.checked_mul(height)?;
        if pixels.len() < len {
            return None;
        }
        let mut owned = pixels;
        owned.truncate(len);
        Some(Self { width, height, pixels: owned })
    }

    pub fn from_bgra8_bytes(width: usize, height: usize, bytes_per_row: usize, data: &[u8]) -> Option<Self> {
        let row_bytes = width.checked_mul(4)?;
        if bytes_per_row < row_bytes {
            return None;
        }
        if height > 0 {
            let needed = (height - 1).checked_mul(bytes_per_row)?.checked_add(row_bytes)?;
            if data.len() < needed {
                return None;
            }
        }
        let mut pixels = Vec::with_capacity(width.checked_mul(height)?);
        for y in 0..height {
            let start = y * bytes_per_row;
            let row = &data[start..start + row_bytes];
            for px in row.chunks_exact(4) {
                pixels.push(u32::from_le_bytes([px[0], px[1], px[2], px[3]]));
            }
        }
        Some(Self { width, height, pixels })
    }

    pub fn to_bgra8_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.pixels.len().saturating_mul(4));
        for &px in &self.pixels {
            out.extend_from_slice(&px.to_le_bytes());
        }
        out
    }

    pub const fn width(&self) -> usize {
        self.width
    }

    pub const fn height(&self) -> usize {
        self.height
    }

    pub const fn extent(&self) -> ImageExtent {
        ImageExtent { x: 0.0, y: 0.0, width: self.width as f64, height: self.height as f64 }
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    pub fn pixel(&self, x: usize, y: usize) -> Option<u32> {
        if x < self.width && y < self.height { Some(self.pixels[y * self.width + x]) } else { None }
    }

    /// Convenience helper equivalent to creating a `CiFilter` and rendering it.
    pub fn applying_filter(&self, filter: &CiFilter) -> CiImage {
        CiContext::new().apply_filter(filter, self)
    }
}

/// Supported CPU-evaluated Core Image filter operations.
#[derive(Debug, Clone, PartialEq)]
pub enum CiFilter {
    /// `CIGaussianBlur` (`inputRadius` = Gaussian sigma).
    GaussianBlur { radius: f64 },
    /// `CIColorControls` (`inputSaturation`, `inputBrightness`, `inputContrast`).
    ColorControls { saturation: f64, brightness: f64, contrast: f64 },
    /// `CISourceOverCompositing` (`inputImage` over `inputBackgroundImage`).
    SourceOverCompositing { background: CiImage },
    /// `CICrop` (`inputRectangle`).
    Crop { rect: ImageExtent },
    /// `CIAffineTransform` (`inputTransform`).
    AffineTransform { transform: CiAffineTransform },
}

impl CiFilter {
    /// Create a filter with CoreImage public default parameters by name.
    pub fn by_name(name: &str) -> Option<Self> {
        match name {
            CI_FILTER_GAUSSIAN_BLUR => Some(Self::GaussianBlur { radius: 10.0 }),
            CI_FILTER_COLOR_CONTROLS => Some(Self::ColorControls { saturation: 1.0, brightness: 0.0, contrast: 1.0 }),
            CI_FILTER_SOURCE_OVER_COMPOSITING => Some(Self::SourceOverCompositing { background: CiImage::empty() }),
            CI_FILTER_CROP => Some(Self::Crop { rect: ImageExtent::ZERO }),
            CI_FILTER_AFFINE_TRANSFORM => Some(Self::AffineTransform { transform: CiAffineTransform::IDENTITY }),
            _ => None,
        }
    }

    pub const fn name(&self) -> &'static str {
        match self {
            Self::GaussianBlur { .. } => CI_FILTER_GAUSSIAN_BLUR,
            Self::ColorControls { .. } => CI_FILTER_COLOR_CONTROLS,
            Self::SourceOverCompositing { .. } => CI_FILTER_SOURCE_OVER_COMPOSITING,
            Self::Crop { .. } => CI_FILTER_CROP,
            Self::AffineTransform { .. } => CI_FILTER_AFFINE_TRANSFORM,
        }
    }

    /// Set a scalar parameter matching `-[CIFilter setValue:forKey:]`.
    pub fn set_number(&mut self, key: &str, value: f64) -> bool {
        match (self, key) {
            (Self::GaussianBlur { radius }, "inputRadius") => {
                *radius = value.max(0.0);
                true
            }
            (Self::ColorControls { saturation, .. }, "inputSaturation") => {
                *saturation = value.max(0.0);
                true
            }
            (Self::ColorControls { brightness, .. }, "inputBrightness") => {
                *brightness = value;
                true
            }
            (Self::ColorControls { contrast, .. }, "inputContrast") => {
                *contrast = value;
                true
            }
            _ => false,
        }
    }

    pub fn set_background_image(&mut self, image: CiImage) -> bool {
        if let Self::SourceOverCompositing { background } = self {
            *background = image;
            true
        } else {
            false
        }
    }

    pub fn set_rect(&mut self, rect: ImageExtent) -> bool {
        if let Self::Crop { rect: r } = self {
            *r = rect;
            true
        } else {
            false
        }
    }

    pub fn set_transform(&mut self, transform: CiAffineTransform) -> bool {
        if let Self::AffineTransform { transform: t } = self {
            *t = transform;
            true
        } else {
            false
        }
    }
}

/// CPU Core Image evaluation context (`CIContext`).
#[derive(Debug, Clone, Copy, Default)]
pub struct CiContext;

impl CiContext {
    pub const fn new() -> Self {
        Self
    }

    /// Evaluate `filter` over `input` and return the resulting [`CiImage`].
    pub fn apply_filter(&self, filter: &CiFilter, input: &CiImage) -> CiImage {
        match filter {
            CiFilter::GaussianBlur { radius } => eval_gaussian_blur(input, *radius),
            CiFilter::ColorControls { saturation, brightness, contrast } => {
                eval_color_controls(input, *saturation, *brightness, *contrast)
            }
            CiFilter::SourceOverCompositing { background } => eval_source_over(input, background),
            CiFilter::Crop { rect } => eval_crop(input, *rect),
            CiFilter::AffineTransform { transform } => eval_affine_transform(input, *transform),
        }
    }

    /// Evaluate a sequence of filters in order.
    pub fn evaluate_chain(&self, input: &CiImage, filters: &[CiFilter]) -> CiImage {
        let mut cur = input.clone();
        for f in filters {
            cur = self.apply_filter(f, &cur);
        }
        cur
    }

    /// Render `image` into a caller-supplied premultiplied BGRA8 buffer.
    ///
    /// Copies the intersecting `(width, height)` region (zero-filling any
    /// destination pixels outside `image`'s bounds).
    pub fn render_bgra8(
        &self,
        image: &CiImage,
        dst: &mut [u8],
        width: usize,
        height: usize,
        bytes_per_row: usize,
    ) -> bool {
        let Some(row_bytes) = width.checked_mul(4) else {
            return false;
        };
        if bytes_per_row < row_bytes {
            return false;
        }
        if height > 0 {
            let Some(needed) = (height - 1).checked_mul(bytes_per_row).and_then(|n| n.checked_add(row_bytes)) else {
                return false;
            };
            if dst.len() < needed {
                return false;
            }
        }
        let copy_w = width.min(image.width);
        for y in 0..height {
            let row_start = y * bytes_per_row;
            if y < image.height {
                let src_row = y * image.width;
                for x in 0..copy_w {
                    let bytes = image.pixels[src_row + x].to_le_bytes();
                    let off = row_start + x * 4;
                    dst[off..off + 4].copy_from_slice(&bytes);
                }
                if copy_w < width {
                    dst[row_start + copy_w * 4..row_start + row_bytes].fill(0);
                }
            } else {
                dst[row_start..row_start + row_bytes].fill(0);
            }
        }
        true
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust no_std math helpers (zero external libm symbols)
// ---------------------------------------------------------------------------

#[inline]
fn clamp01(v: f64) -> f64 {
    if v < 0.0 || v.is_nan() {
        0.0
    } else if v > 1.0 {
        1.0
    } else {
        v
    }
}

#[inline]
fn floor_f64(x: f64) -> f64 {
    let i = x as i64;
    if (i as f64) > x { (i - 1) as f64 } else { i as f64 }
}

#[inline]
fn round_f64(x: f64) -> f64 {
    if x >= 0.0 { floor_f64(x + 0.5) } else { -floor_f64(-x + 0.5) }
}

#[inline]
fn sqrt_f64(x: f64) -> f64 {
    if x <= 0.0 || x.is_nan() {
        return 0.0;
    }
    let mut g = if x > 1.0 { x * 0.5 } else { 1.0 };
    for _ in 0..24 {
        let next = 0.5 * (g + x / g);
        if (next - g).abs() <= 1e-12 * next.max(1.0) {
            return next;
        }
        g = next;
    }
    g
}

#[inline]
fn to_u8(v: f64) -> u8 {
    round_f64(clamp01(v) * 255.0) as u8
}

#[inline]
fn unpack_u64(px: u32) -> [u64; 4] {
    let [b, g, r, a] = px.to_le_bytes();
    [u64::from(b), u64::from(g), u64::from(r), u64::from(a)]
}

#[inline]
fn pack_u64_div(sb: u64, sg: u64, sr: u64, sa: u64, win: u64, half: u64) -> u32 {
    let b = ((sb + half) / win).min(255) as u8;
    let g = ((sg + half) / win).min(255) as u8;
    let r = ((sr + half) / win).min(255) as u8;
    let a = ((sa + half) / win).min(255) as u8;
    u32::from_le_bytes([b, g, r, a])
}

#[inline]
fn unpack_f64(px: u32) -> [f64; 4] {
    let [b, g, r, a] = px.to_le_bytes();
    [f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0, f64::from(a) / 255.0]
}

#[inline]
fn pack_f64(rgba: [f64; 4]) -> u32 {
    u32::from_le_bytes([to_u8(rgba[2]), to_u8(rgba[1]), to_u8(rgba[0]), to_u8(rgba[3])])
}

// ---------------------------------------------------------------------------
// Filter implementations
// ---------------------------------------------------------------------------

fn eval_gaussian_blur(input: &CiImage, sigma: f64) -> CiImage {
    let w = input.width;
    let h = input.height;
    if w == 0 || h == 0 {
        return CiImage::empty();
    }
    if sigma <= 0.0 || !sigma.is_finite() || (w == 1 && h == 1) {
        return input.clone();
    }
    // 3-pass box blur radius approximating Gaussian sigma:
    // variance of 3 box passes of width (2r+1) is 3 * ((2r+1)^2 - 1) / 12 = r(r+1).
    let ideal_w = sqrt_f64(4.0 * sigma * sigma + 1.0);
    let box_r = round_f64((ideal_w - 1.0) * 0.5).max(1.0) as usize;

    let mut cur = input.pixels.clone();
    let mut tmp = vec![0u32; cur.len()];
    for _ in 0..3 {
        box_blur_h(&cur, &mut tmp, w, h, box_r);
        box_blur_v(&tmp, &mut cur, w, h, box_r);
    }
    CiImage { width: w, height: h, pixels: cur }
}

fn box_blur_h(src: &[u32], dst: &mut [u32], width: usize, height: usize, radius: usize) {
    let win = (radius as u64).saturating_mul(2).saturating_add(1);
    let half = win / 2;
    let max_x = width - 1;
    for y in 0..height {
        let row = y * width;
        let first = unpack_u64(src[row]);
        let mut sb = first[0] * (radius as u64 + 1);
        let mut sg = first[1] * (radius as u64 + 1);
        let mut sr = first[2] * (radius as u64 + 1);
        let mut sa = first[3] * (radius as u64 + 1);
        for k in 1..=radius {
            let p = unpack_u64(src[row + k.min(max_x)]);
            sb += p[0];
            sg += p[1];
            sr += p[2];
            sa += p[3];
        }
        for x in 0..width {
            dst[row + x] = pack_u64_div(sb, sg, sr, sa, win, half);
            let add_x = x.saturating_add(radius + 1).min(max_x);
            let sub_x = x.saturating_sub(radius);
            let pa = unpack_u64(src[row + add_x]);
            let ps = unpack_u64(src[row + sub_x]);
            sb = sb + pa[0] - ps[0];
            sg = sg + pa[1] - ps[1];
            sr = sr + pa[2] - ps[2];
            sa = sa + pa[3] - ps[3];
        }
    }
}

fn box_blur_v(src: &[u32], dst: &mut [u32], width: usize, height: usize, radius: usize) {
    let win = (radius as u64).saturating_mul(2).saturating_add(1);
    let half = win / 2;
    let max_y = height - 1;
    for x in 0..width {
        let first = unpack_u64(src[x]);
        let mut sb = first[0] * (radius as u64 + 1);
        let mut sg = first[1] * (radius as u64 + 1);
        let mut sr = first[2] * (radius as u64 + 1);
        let mut sa = first[3] * (radius as u64 + 1);
        for k in 1..=radius {
            let p = unpack_u64(src[k.min(max_y) * width + x]);
            sb += p[0];
            sg += p[1];
            sr += p[2];
            sa += p[3];
        }
        for y in 0..height {
            dst[y * width + x] = pack_u64_div(sb, sg, sr, sa, win, half);
            let add_y = y.saturating_add(radius + 1).min(max_y);
            let sub_y = y.saturating_sub(radius);
            let pa = unpack_u64(src[add_y * width + x]);
            let ps = unpack_u64(src[sub_y * width + x]);
            sb = sb + pa[0] - ps[0];
            sg = sg + pa[1] - ps[1];
            sr = sr + pa[2] - ps[2];
            sa = sa + pa[3] - ps[3];
        }
    }
}

fn eval_color_controls(input: &CiImage, saturation: f64, brightness: f64, contrast: f64) -> CiImage {
    let mut pixels = Vec::with_capacity(input.pixels.len());
    for &px in &input.pixels {
        let [pr, pg, pb, a] = unpack_f64(px);
        if a <= 1e-6 {
            pixels.push(0);
            continue;
        }
        // Unpremultiply -> saturation -> contrast -> brightness -> clamp -> re-premultiply.
        let mut r = clamp01(pr / a);
        let mut g = clamp01(pg / a);
        let mut b = clamp01(pb / a);

        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        r = luma + (r - luma) * saturation;
        g = luma + (g - luma) * saturation;
        b = luma + (b - luma) * saturation;

        r = (r - 0.5) * contrast + 0.5 + brightness;
        g = (g - 0.5) * contrast + 0.5 + brightness;
        b = (b - 0.5) * contrast + 0.5 + brightness;

        let out_r = clamp01(r) * a;
        let out_g = clamp01(g) * a;
        let out_b = clamp01(b) * a;
        pixels.push(pack_f64([out_r, out_g, out_b, a]));
    }
    CiImage { width: input.width, height: input.height, pixels }
}

fn eval_source_over(fg: &CiImage, bg: &CiImage) -> CiImage {
    let w = fg.width.max(bg.width);
    let h = fg.height.max(bg.height);
    if w == 0 || h == 0 {
        return CiImage::empty();
    }
    let mut pixels = vec![0u32; w * h];
    for y in 0..h {
        let dst_row = y * w;
        for x in 0..w {
            let src = fg.pixel(x, y).map(unpack_f64).unwrap_or([0.0; 4]);
            let dst = bg.pixel(x, y).map(unpack_f64).unwrap_or([0.0; 4]);
            let inv = 1.0 - clamp01(src[3]);
            let out = [
                src[0] + dst[0] * inv,
                src[1] + dst[1] * inv,
                src[2] + dst[2] * inv,
                clamp01(src[3]) + clamp01(dst[3]) * inv,
            ];
            pixels[dst_row + x] = pack_f64(out);
        }
    }
    CiImage { width: w, height: h, pixels }
}

fn eval_crop(input: &CiImage, rect: ImageExtent) -> CiImage {
    if input.width == 0 || input.height == 0 || rect.width <= 0.0 || rect.height <= 0.0 {
        return CiImage::empty();
    }
    let x0 = floor_f64(rect.x).max(0.0) as usize;
    let y0 = floor_f64(rect.y).max(0.0) as usize;
    let x1 = floor_f64(rect.x + rect.width + 0.5).max(0.0) as usize;
    let y1 = floor_f64(rect.y + rect.height + 0.5).max(0.0) as usize;
    let cx0 = x0.min(input.width);
    let cy0 = y0.min(input.height);
    let cx1 = x1.min(input.width);
    let cy1 = y1.min(input.height);
    if cx0 >= cx1 || cy0 >= cy1 {
        return CiImage::empty();
    }
    let out_w = cx1 - cx0;
    let out_h = cy1 - cy0;
    let mut pixels = Vec::with_capacity(out_w * out_h);
    for y in cy0..cy1 {
        let row = y * input.width;
        pixels.extend_from_slice(&input.pixels[row + cx0..row + cx1]);
    }
    CiImage { width: out_w, height: out_h, pixels }
}

fn eval_affine_transform(input: &CiImage, t: CiAffineTransform) -> CiImage {
    let w = input.width;
    let h = input.height;
    if w == 0 || h == 0 {
        return CiImage::empty();
    }
    let det = t.a * t.d - t.b * t.c;
    if det.abs() <= 1e-12 || !det.is_finite() {
        return CiImage::solid(w, h, 0);
    }
    let inv_det = 1.0 / det;
    let ia = t.d * inv_det;
    let ib = -t.b * inv_det;
    let ic = -t.c * inv_det;
    let id = t.a * inv_det;

    let mut pixels = vec![0u32; w * h];
    for y in 0..h {
        let dy = (y as f64 + 0.5) - t.ty;
        let row = y * w;
        for x in 0..w {
            let dx = (x as f64 + 0.5) - t.tx;
            let sx = ia * dx + ic * dy - 0.5;
            let sy = ib * dx + id * dy - 0.5;
            if sx < -0.5 || sy < -0.5 || sx > (w as f64 - 0.5) || sy > (h as f64 - 0.5) {
                continue;
            }
            pixels[row + x] = sample_bilinear_clamped(input, sx, sy);
        }
    }
    CiImage { width: w, height: h, pixels }
}

fn sample_bilinear_clamped(img: &CiImage, sx: f64, sy: f64) -> u32 {
    let max_x = (img.width - 1) as f64;
    let max_y = (img.height - 1) as f64;
    let x = sx.clamp(0.0, max_x);
    let y = sy.clamp(0.0, max_y);
    let x0 = floor_f64(x) as usize;
    let y0 = floor_f64(y) as usize;
    let x1 = (x0 + 1).min(img.width - 1);
    let y1 = (y0 + 1).min(img.height - 1);
    let fx = x - x0 as f64;
    let fy = y - y0 as f64;
    let ifx = 1.0 - fx;
    let ify = 1.0 - fy;

    let c00 = unpack_f64(img.pixels[y0 * img.width + x0]);
    let c10 = unpack_f64(img.pixels[y0 * img.width + x1]);
    let c01 = unpack_f64(img.pixels[y1 * img.width + x0]);
    let c11 = unpack_f64(img.pixels[y1 * img.width + x1]);

    let mut out = [0.0; 4];
    for i in 0..4 {
        let top = c00[i] * ifx + c10[i] * fx;
        let bot = c01[i] * ifx + c11[i] * fx;
        out[i] = top * ify + bot * fy;
    }
    pack_f64(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bgra(r: u8, g: u8, b: u8, a: u8) -> u32 {
        u32::from_le_bytes([b, g, r, a])
    }

    fn ch(px: u32) -> (u8, u8, u8, u8) {
        let [b, g, r, a] = px.to_le_bytes();
        (r, g, b, a)
    }

    #[test]
    fn detector_config_defaults_and_accuracy() {
        let d = DetectorConfig::new(CI_DETECTOR_TYPE_FACE, Some(CI_DETECTOR_ACCURACY_HIGH));
        assert_eq!(d.detector_type, "CIDetectorTypeFace");
        assert!(d.high_accuracy);
        let d2 = DetectorConfig::new(CI_DETECTOR_TYPE_TEXT, Some(CI_DETECTOR_ACCURACY_LOW));
        assert!(!d2.high_accuracy);
    }

    #[test]
    fn ci_gaussian_blur_smooths_impulse_and_preserves_solid() {
        let solid = CiImage::solid(16, 16, bgra(80, 120, 200, 255));
        let mut blur = CiFilter::by_name(CI_FILTER_GAUSSIAN_BLUR).unwrap();
        assert!(blur.set_number("inputRadius", 2.5));
        let ctx = CiContext::new();
        let out_solid = ctx.apply_filter(&blur, &solid);
        assert!(out_solid.pixels().iter().all(|&p| p == bgra(80, 120, 200, 255)));

        let mut pixels = vec![bgra(0, 0, 0, 255); 16 * 16];
        pixels[8 * 16 + 8] = bgra(255, 255, 255, 255);
        let impulse = CiImage::from_bgra8_pixels(16, 16, pixels).unwrap();
        let out = ctx.apply_filter(&blur, &impulse);
        let center = ch(out.pixel(8, 8).unwrap()).0;
        let adj = ch(out.pixel(9, 8).unwrap()).0;
        assert!(center > 0 && center < 255, "center={center}");
        assert!(adj > 0 && adj <= center, "adj={adj}, center={center}");
    }

    #[test]
    fn ci_color_controls_desaturate_and_adjust_brightness_contrast() {
        let img = CiImage::solid(4, 4, bgra(255, 0, 0, 255));
        let mut gray_filter = CiFilter::by_name(CI_FILTER_COLOR_CONTROLS).unwrap();
        assert!(gray_filter.set_number("inputSaturation", 0.0));
        let ctx = CiContext::new();
        let gray = ctx.apply_filter(&gray_filter, &img);
        let (r, g, b, a) = ch(gray.pixel(0, 0).unwrap());
        assert_eq!(r, g);
        assert_eq!(g, b);
        assert!((i16::from(r) - 54).abs() <= 1, "expected Rec.709 red luma ~54, got {r}");
        assert_eq!(a, 255);

        let mid = CiImage::solid(2, 2, bgra(128, 128, 128, 255));
        let bright =
            ctx.apply_filter(&CiFilter::ColorControls { saturation: 1.0, brightness: 0.25, contrast: 1.0 }, &mid);
        let (br, _, _, _) = ch(bright.pixel(0, 0).unwrap());
        assert!((i16::from(br) - 192).abs() <= 1, "expected brightened ~192, got {br}");

        let contrasted = ctx.apply_filter(
            &CiFilter::ColorControls { saturation: 1.0, brightness: 0.0, contrast: 2.0 },
            &CiImage::solid(2, 2, bgra(192, 64, 128, 255)),
        );
        let (cr, cg, cb, _) = ch(contrasted.pixel(0, 0).unwrap());
        assert!(cr >= 253 && cg <= 2 && (i16::from(cb) - 128).abs() <= 2, "got ({cr}, {cg}, {cb})");
    }

    #[test]
    fn ci_source_over_compositing_and_render_bgra8() {
        let bg = CiImage::solid(4, 4, bgra(0, 0, 255, 255));
        // 50% premultiplied red over opaque blue.
        let fg = CiImage::solid(2, 2, bgra(128, 0, 0, 128));
        let mut comp = CiFilter::by_name(CI_FILTER_SOURCE_OVER_COMPOSITING).unwrap();
        assert!(comp.set_background_image(bg));
        let ctx = CiContext::new();
        let out = ctx.apply_filter(&comp, &fg);

        let (r, g, b, a) = ch(out.pixel(0, 0).unwrap());
        assert!((i16::from(r) - 128).abs() <= 1 && g == 0 && (i16::from(b) - 127).abs() <= 1 && a == 255);
        // Outside fg extent keeps blue background.
        assert_eq!(out.pixel(3, 3), Some(bgra(0, 0, 255, 255)));

        let mut dst = vec![0u8; 4 * 24];
        assert!(ctx.render_bgra8(&out, &mut dst, 4, 4, 24));
        assert_eq!(&dst[3 * 24 + 3 * 4..3 * 24 + 3 * 4 + 4], &[255, 0, 0, 255]);
    }

    #[test]
    fn ci_crop_and_affine_transform_match_expected_pixels() {
        let mut pixels = vec![0u32; 4 * 4];
        for y in 0..4 {
            for x in 0..4 {
                pixels[y * 4 + x] = bgra((x * 60) as u8, (y * 60) as u8, 100, 255);
            }
        }
        let img = CiImage::from_bgra8_pixels(4, 4, pixels).unwrap();
        let ctx = CiContext::new();

        let cropped = ctx.apply_filter(&CiFilter::Crop { rect: ImageExtent::new(1.0, 2.0, 2.0, 2.0) }, &img);
        assert_eq!((cropped.width(), cropped.height()), (2, 2));
        assert_eq!(cropped.pixel(0, 0), Some(bgra(60, 120, 100, 255)));
        assert_eq!(cropped.pixel(1, 1), Some(bgra(120, 180, 100, 255)));

        let shifted =
            ctx.apply_filter(&CiFilter::AffineTransform { transform: CiAffineTransform::translation(1.0, 1.0) }, &img);
        assert_eq!(shifted.pixel(0, 0), Some(0));
        assert_eq!(shifted.pixel(1, 1), Some(bgra(0, 0, 100, 255)));
        assert_eq!(shifted.pixel(2, 3), Some(bgra(60, 120, 100, 255)));
    }
}
