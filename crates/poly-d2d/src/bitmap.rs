//! Direct2D BGRA8 bitmap storage and sampling.

use alloc::vec;
use alloc::vec::Vec;

use crate::math::{RectU, SizeF, SizeU};

/// `D2D1_ALPHA_MODE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaMode {
    Unknown = 0,
    Premultiplied = 1,
    Straight = 2,
    Ignore = 3,
}

impl AlphaMode {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Premultiplied,
            2 => Self::Straight,
            3 => Self::Ignore,
            _ => Self::Unknown,
        }
    }
}

/// `D2D1_BITMAP_INTERPOLATION_MODE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterpolationMode {
    NearestNeighbor = 0,
    Linear = 1,
}

/// In-memory BGRA8 bitmap.
#[derive(Clone, Debug)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub dpi_x: f32,
    pub dpi_y: f32,
    pub alpha_mode: AlphaMode,
    /// Tightly packed BGRA8 rows (`width * height * 4` bytes).
    pub pixels: Vec<u8>,
}

impl Bitmap {
    pub fn new(width: u32, height: u32, dpi_x: f32, dpi_y: f32, alpha_mode: AlphaMode) -> Self {
        let len = (width as usize).saturating_mul(height as usize).saturating_mul(4);
        Self {
            width,
            height,
            dpi_x: if dpi_x > 0.0 { dpi_x } else { 96.0 },
            dpi_y: if dpi_y > 0.0 { dpi_y } else { 96.0 },
            alpha_mode,
            pixels: vec![0u8; len],
        }
    }

    pub fn from_memory(
        width: u32,
        height: u32,
        src: &[u8],
        pitch: usize,
        dpi_x: f32,
        dpi_y: f32,
        alpha_mode: AlphaMode,
    ) -> Self {
        let mut bmp = Self::new(width, height, dpi_x, dpi_y, alpha_mode);
        bmp.copy_from_memory(None, src, pitch);
        bmp
    }

    pub fn pixel_size(&self) -> SizeU {
        SizeU::new(self.width, self.height)
    }

    pub fn size(&self) -> SizeF {
        SizeF::new(self.width as f32 * 96.0 / self.dpi_x, self.height as f32 * 96.0 / self.dpi_y)
    }

    pub fn copy_from_memory(&mut self, dst_rect: Option<RectU>, src: &[u8], pitch: usize) {
        let r = dst_rect.unwrap_or(RectU::new(0, 0, self.width, self.height));
        let x0 = r.left.min(self.width);
        let y0 = r.top.min(self.height);
        let x1 = r.right.min(self.width);
        let y1 = r.bottom.min(self.height);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let copy_bytes = ((x1 - x0) as usize) * 4;
        for row in 0..(y1 - y0) as usize {
            let src_off = row.saturating_mul(pitch);
            let dst_off = ((y0 as usize + row) * self.width as usize + x0 as usize) * 4;
            if src_off + copy_bytes <= src.len() && dst_off + copy_bytes <= self.pixels.len() {
                self.pixels[dst_off..dst_off + copy_bytes].copy_from_slice(&src[src_off..src_off + copy_bytes]);
            }
        }
    }

    pub fn copy_from_bitmap(&mut self, dst_point: (u32, u32), src: &Bitmap, src_rect: Option<RectU>) {
        let sr = src_rect.unwrap_or(RectU::new(0, 0, src.width, src.height));
        let sx0 = sr.left.min(src.width);
        let sy0 = sr.top.min(src.height);
        let sx1 = sr.right.min(src.width);
        let sy1 = sr.bottom.min(src.height);
        if sx1 <= sx0 || sy1 <= sy0 {
            return;
        }
        let w = (sx1 - sx0).min(self.width.saturating_sub(dst_point.0));
        let h = (sy1 - sy0).min(self.height.saturating_sub(dst_point.1));
        if w == 0 || h == 0 {
            return;
        }
        let row_bytes = (w as usize) * 4;
        for row in 0..h as usize {
            let s_off = ((sy0 as usize + row) * src.width as usize + sx0 as usize) * 4;
            let d_off = ((dst_point.1 as usize + row) * self.width as usize + dst_point.0 as usize) * 4;
            if s_off + row_bytes <= src.pixels.len() && d_off + row_bytes <= self.pixels.len() {
                self.pixels[d_off..d_off + row_bytes].copy_from_slice(&src.pixels[s_off..s_off + row_bytes]);
            }
        }
    }

    /// Sample a pixel as premultiplied RGBA floats `[r, g, b, a]`.
    pub fn sample_premul(&self, x: f32, y: f32, mode: InterpolationMode) -> [f32; 4] {
        if self.width == 0 || self.height == 0 {
            return [0.0; 4];
        }
        match mode {
            InterpolationMode::NearestNeighbor => {
                let ix = (x as i32).clamp(0, self.width as i32 - 1) as usize;
                let iy = (y as i32).clamp(0, self.height as i32 - 1) as usize;
                self.pixel_premul(ix, iy)
            }
            InterpolationMode::Linear => {
                let cx = x.clamp(0.0, (self.width - 1) as f32);
                let cy = y.clamp(0.0, (self.height - 1) as f32);
                let x0 = cx as usize;
                let y0 = cy as usize;
                let x1 = (x0 + 1).min(self.width as usize - 1);
                let y1 = (y0 + 1).min(self.height as usize - 1);
                let fx = cx - x0 as f32;
                let fy = cy - y0 as f32;
                let p00 = self.pixel_premul(x0, y0);
                let p10 = self.pixel_premul(x1, y0);
                let p01 = self.pixel_premul(x0, y1);
                let p11 = self.pixel_premul(x1, y1);
                let mut out = [0.0f32; 4];
                for i in 0..4 {
                    let top = p00[i] * (1.0 - fx) + p10[i] * fx;
                    let bot = p01[i] * (1.0 - fx) + p11[i] * fx;
                    out[i] = top * (1.0 - fy) + bot * fy;
                }
                out
            }
        }
    }

    #[inline]
    fn pixel_premul(&self, x: usize, y: usize) -> [f32; 4] {
        let off = (y * self.width as usize + x) * 4;
        let b = f32::from(self.pixels[off]) / 255.0;
        let g = f32::from(self.pixels[off + 1]) / 255.0;
        let r = f32::from(self.pixels[off + 2]) / 255.0;
        let a = f32::from(self.pixels[off + 3]) / 255.0;
        match self.alpha_mode {
            AlphaMode::Ignore => [r, g, b, 1.0],
            AlphaMode::Straight => [r * a, g * a, b * a, a],
            AlphaMode::Premultiplied | AlphaMode::Unknown => [r, g, b, a],
        }
    }
}
