//! Fast CPU Liquid Glass backdrop renderer for Poly's software compositor.
//!
//! Renders per-window behind-window Liquid Glass regions (`GlassRegion`) from
//! the live [`Backdrop`] captured immediately beneath the window (wallpaper +
//! lower windows):
//! - **1/4-res multi-pass separable box blur** (smooth C² Gaussian look, fast
//!   on CPU in QEMU, with reusable scratch buffers and zero hot-loop
//!   allocations).
//! - **Analytical rounded-rect SDF + edge lens refraction** bending the
//!   underlying backdrop within the outer glass bevel.
//! - **Adaptive saturation boost + luminance-aware frost tint** + vertical
//!   depth sheen.
//! - **Crisp Fresnel specular glass rim** (anti-aliased luminous top-left
//!   catchlight + subtle bottom-right bounce rim + outer hairline contrast).
//! - **Per-region cache** keyed by `(window, region_index, backdrop_generation,
//!   phys_rect, params)` so stationary backdrops cost a single row blit.

use super::paint::{Radii, sqrt};
use super::scene::{Backdrop, Placed, Window, WindowId};
use super::{Framebuffer, Rect, Scale, div255_round, over_opaque};
use alloc::vec::Vec;

/// Corner-rounding bitmask constants for [`GlassRegion::corner_mask`].
pub const CORNER_TOP_LEFT: u8 = 1 << 0;
pub const CORNER_TOP_RIGHT: u8 = 1 << 1;
pub const CORNER_BOTTOM_RIGHT: u8 = 1 << 2;
pub const CORNER_BOTTOM_LEFT: u8 = 1 << 3;
pub const CORNERS_TOP: u8 = CORNER_TOP_LEFT | CORNER_TOP_RIGHT;
pub const CORNERS_ALL: u8 = CORNER_TOP_LEFT | CORNER_TOP_RIGHT | CORNER_BOTTOM_RIGHT | CORNER_BOTTOM_LEFT;

/// Liquid Glass material style preset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum GlassStyle {
    #[default]
    Regular = 0,
    Clear = 1,
    Titlebar = 2,
    Popover = 3,
    Sidebar = 4,
    Hud = 5,
}

/// One behind-window Liquid Glass region in window-local logical coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlassRegion {
    /// Region rectangle relative to the window's content origin, in logical px.
    pub rect: Rect,
    /// Corner radius in logical pixels.
    pub corner_radius: u16,
    /// Bitmask of rounded corners (`CORNERS_ALL`, `CORNERS_TOP`, etc.).
    pub corner_mask: u8,
    /// Material preset.
    pub style: GlassStyle,
    /// Straight sRGB frost tint `[r, g, b, a]` blended over the blurred backdrop.
    pub tint_rgba: [u8; 4],
    /// Gaussian blur radius in logical pixels (typical: 10..24).
    pub blur_radius: u8,
    /// Edge lens refraction displacement in 1/16 logical pixels (e.g. 64 = 4.0px).
    pub refraction_16ths: u8,
    /// Specular rim highlight intensity `0..=255` (`0` = disabled).
    pub specular_rim: u8,
    /// Vibrancy saturation percentage (`100` = neutral, `125` = 1.25×).
    pub saturation_pct: u8,
    /// `true` for dark-appearance glass, `false` for light appearance.
    pub dark: bool,
}

impl GlassRegion {
    /// Build a glass region with tuned macOS Tahoe Liquid Glass defaults for `style`.
    pub const fn preset(rect: Rect, style: GlassStyle, corner_radius: u16, dark: bool) -> Self {
        let (tint_rgba, blur_radius, refraction_16ths, specular_rim, saturation_pct, corner_mask) = match (style, dark)
        {
            (GlassStyle::Regular, false) => ([246, 248, 252, 108], 18, 88, 195, 132, CORNERS_ALL),
            (GlassStyle::Regular, true) => ([28, 30, 38, 128], 18, 88, 135, 126, CORNERS_ALL),
            (GlassStyle::Clear, false) => ([250, 252, 255, 52], 12, 120, 230, 124, CORNERS_ALL),
            (GlassStyle::Clear, true) => ([24, 26, 32, 68], 12, 120, 165, 120, CORNERS_ALL),
            (GlassStyle::Titlebar, false) => ([244, 247, 252, 136], 20, 72, 185, 135, CORNERS_TOP),
            (GlassStyle::Titlebar, true) => ([28, 31, 38, 148], 20, 72, 130, 128, CORNERS_TOP),
            (GlassStyle::Popover, false) => ([248, 250, 255, 142], 20, 64, 200, 130, CORNERS_ALL),
            (GlassStyle::Popover, true) => ([30, 32, 40, 156], 20, 64, 140, 124, CORNERS_ALL),
            (GlassStyle::Sidebar, false) => ([240, 243, 249, 138], 22, 48, 150, 136, CORNERS_ALL),
            (GlassStyle::Sidebar, true) => ([24, 26, 32, 156], 22, 48, 110, 128, CORNERS_ALL),
            (GlassStyle::Hud, false) => ([244, 246, 250, 148], 18, 80, 210, 134, CORNERS_ALL),
            (GlassStyle::Hud, true) => ([20, 22, 28, 168], 18, 80, 150, 128, CORNERS_ALL),
        };
        Self {
            rect,
            corner_radius,
            corner_mask,
            style,
            tint_rgba,
            blur_radius,
            refraction_16ths,
            specular_rim,
            saturation_pct,
            dark,
        }
    }

    fn radii_px(&self, scale: Scale) -> Radii {
        let r = scale.px(i32::from(self.corner_radius)) as f32;
        Radii {
            top_left: if (self.corner_mask & CORNER_TOP_LEFT) != 0 { r } else { 0.0 },
            top_right: if (self.corner_mask & CORNER_TOP_RIGHT) != 0 { r } else { 0.0 },
            bottom_right: if (self.corner_mask & CORNER_BOTTOM_RIGHT) != 0 { r } else { 0.0 },
            bottom_left: if (self.corner_mask & CORNER_BOTTOM_LEFT) != 0 { r } else { 0.0 },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GlassCacheKey {
    window: WindowId,
    region_idx: usize,
    backdrop_gen: u64,
    phys_rect: Rect,
    region: GlassRegion,
    scale_120ths: u32,
}

#[derive(Debug)]
struct GlassCacheEntry {
    key: GlassCacheKey,
    /// Premultiplied `0xAARRGGBB` pixels of `phys_rect`.
    pixels: Vec<u32>,
}

/// Reusable scratch buffers and LRU cache for rendered Liquid Glass regions.
#[derive(Debug, Default)]
pub struct GlassCache {
    entries: Vec<GlassCacheEntry>,
    /// Reusable downsampled blur ping-pong buffers (avoids per-frame allocs).
    ds_a: Vec<u32>,
    ds_b: Vec<u32>,
    /// Reusable vertical sliding-window column accumulators `[r, g, b]` per column.
    col_sums: Vec<[u32; 3]>,
    /// Number of cache misses (glass surfaces re-rendered), for tests/telemetry.
    pub rendered: u64,
}

impl GlassCache {
    const MAX_ENTRIES: usize = 16;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear_window(&mut self, id: WindowId) {
        self.entries.retain(|e| e.key.window != id);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Composite every [`GlassRegion`] on `w` inside `clip` using the live
/// [`Backdrop`] pixels behind `w`.
pub(super) fn draw_window_glass(
    cache: &mut GlassCache,
    fb: &mut dyn Framebuffer,
    clip: Rect,
    w: &Window,
    placed: &Placed,
    backdrop: &Backdrop,
    scale: Scale,
) {
    let screen = Rect::new(0, 0, fb.width() as i32, fb.height() as i32);
    let shown = if w.is_decorated() { placed.bounds } else { placed.surface };
    let origin = placed.surface;
    let clip_area = clip.intersect(&shown).intersect(&screen);
    if clip_area.is_empty() {
        return;
    }

    let bgen = backdrop.generation();
    for (idx, region) in w.glass_regions().iter().enumerate() {
        if region.rect.is_empty() {
            continue;
        }
        let phys_rect = Rect::new(
            origin.x + scale.px(region.rect.x),
            origin.y + scale.px(region.rect.y),
            scale.px(region.rect.width),
            scale.px(region.rect.height),
        );
        let visible = phys_rect.intersect(&clip_area);
        if visible.is_empty() {
            continue;
        }
        let key = GlassCacheKey {
            window: w.id(),
            region_idx: idx,
            backdrop_gen: bgen,
            phys_rect,
            region: *region,
            scale_120ths: scale.as_120ths(),
        };

        let entry_idx = if let Some(pos) = cache.entries.iter().position(|e| e.key == key) {
            pos
        } else {
            // Reuse the pixel Vec of a previous entry for the same `(window, idx)` or evicted LRU.
            let mut buf = if let Some(old_pos) =
                cache.entries.iter().position(|e| e.key.window == w.id() && e.key.region_idx == idx)
            {
                cache.entries.remove(old_pos).pixels
            } else if cache.entries.len() >= GlassCache::MAX_ENTRIES {
                cache.entries.remove(0).pixels
            } else {
                Vec::new()
            };
            render_glass_region(cache, backdrop, phys_rect, region, scale, &mut buf);
            cache.rendered += 1;
            cache.entries.push(GlassCacheEntry { key, pixels: buf });
            cache.entries.len() - 1
        };

        let pixels = &cache.entries[entry_idx].pixels;
        let rw = phys_rect.width as usize;
        if pixels.len() < rw * phys_rect.height as usize {
            continue;
        }
        for y in visible.y..visible.bottom() {
            let sy = (y - phys_rect.y) as usize;
            let sx0 = (visible.x - phys_rect.x) as usize;
            let len = visible.width as usize;
            let src = &pixels[sy * rw + sx0..sy * rw + sx0 + len];
            let dst = &mut fb.row_mut(y as u32)[visible.x as usize..visible.right() as usize];
            super::render::over_row(dst, src);
        }
    }
}

/// Render a standalone [`GlassRegion`] over `backdrop` into `out` (premultiplied
/// `0xAARRGGBB`, `phys_rect.width * phys_rect.height`), using 1/4-res separable
/// blur, bevel refraction, vibrancy saturation, adaptive tint, and Fresnel rim.
fn render_glass_region(
    cache: &mut GlassCache,
    backdrop: &Backdrop,
    phys_rect: Rect,
    region: &GlassRegion,
    scale: Scale,
    out: &mut Vec<u32>,
) {
    let rw = phys_rect.width.max(0) as usize;
    let rh = phys_rect.height.max(0) as usize;
    let total = rw.saturating_mul(rh);
    out.clear();
    if total == 0 {
        return;
    }
    out.resize(total, 0);

    let brect = backdrop.rect();
    let bpixels = backdrop.pixels();
    if brect.is_empty() || bpixels.len() < (brect.width as usize).saturating_mul(brect.height as usize) {
        return;
    }

    let f_scale = scale.factor();
    let blur_px = (f32::from(region.blur_radius) * f_scale).max(0.0);
    let refr_px = (f32::from(region.refraction_16ths) * (1.0 / 16.0) * f_scale).max(0.0);
    let radii = region.radii_px(scale);

    // Choose 4x downsample for standard regions (fast CPU Gaussian), or 2x for tiny strips.
    let ds: i32 = if rw >= 24 && rh >= 24 && blur_px >= 6.0 {
        4
    } else if rw >= 8 && rh >= 8 && blur_px >= 2.0 {
        2
    } else {
        1
    };

    let pad = ((blur_px * 1.5 + refr_px) as i32 + ds * 2).min(64);
    let roi = Rect::new(phys_rect.x - pad, phys_rect.y - pad, phys_rect.width + 2 * pad, phys_rect.height + 2 * pad);
    let ds_w = ((roi.width + ds - 1) / ds).max(1) as usize;
    let ds_h = ((roi.height + ds - 1) / ds).max(1) as usize;
    let ds_len = ds_w * ds_h;

    cache.ds_a.resize(ds_len, 0);
    cache.ds_b.resize(ds_len, 0);
    cache.col_sums.resize(ds_w, [0, 0, 0]);

    // 1. Box-average downsample `roi` from `backdrop` (clamped at backdrop edges).
    let bw = brect.width as usize;
    let bx_min = brect.x;
    let by_min = brect.y;
    let bx_max = brect.right() - 1;
    let by_max = brect.bottom() - 1;
    let ds_area = (ds * ds) as u32;
    let ds_half = ds_area / 2;

    for dy in 0..ds_h {
        let wy0 = roi.y + (dy as i32) * ds;
        let out_row = &mut cache.ds_a[dy * ds_w..(dy + 1) * ds_w];
        for (dx, slot) in out_row.iter_mut().enumerate() {
            let wx0 = roi.x + (dx as i32) * ds;
            if ds == 1 {
                let cx = wx0.clamp(bx_min, bx_max) - bx_min;
                let cy = wy0.clamp(by_min, by_max) - by_min;
                *slot = bpixels[cy as usize * bw + cx as usize] | 0xff00_0000;
            } else {
                let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
                for oy in 0..ds {
                    let cy = (wy0 + oy).clamp(by_min, by_max) - by_min;
                    let row_off = cy as usize * bw;
                    for ox in 0..ds {
                        let cx = (wx0 + ox).clamp(bx_min, bx_max) - bx_min;
                        let p = bpixels[row_off + cx as usize];
                        sr += (p >> 16) & 0xff;
                        sg += (p >> 8) & 0xff;
                        sb += p & 0xff;
                    }
                }
                let r = (sr + ds_half) / ds_area;
                let g = (sg + ds_half) / ds_area;
                let b = (sb + ds_half) / ds_area;
                *slot = 0xff00_0000 | (r << 16) | (g << 8) | b;
            }
        }
    }

    // 2. 3-pass separable sliding-window box blur on the downsampled grid.
    let ds_radius = ((blur_px / (ds as f32 * 1.4)) + 0.5) as usize;
    if ds_radius > 0 && ds_w > 1 && ds_h > 1 {
        for _ in 0..3 {
            box_blur_h_xrgb(&cache.ds_a, &mut cache.ds_b, ds_w, ds_h, ds_radius);
            box_blur_v_xrgb(&cache.ds_b, &mut cache.ds_a, ds_w, ds_h, ds_radius, &mut cache.col_sums);
        }
    }

    // 3. Per-pixel Liquid Glass shading: SDF + bevel refraction + vibrancy + tint + specular rim.
    let blurred = &cache.ds_a[..ds_len];
    let hw = rw as f32 * 0.5;
    let hh = rh as f32 * 0.5;
    let max_r = radii.top_left.max(radii.top_right).max(radii.bottom_right).max(radii.bottom_left);
    let min_dim = (rw.min(rh) as f32).max(1.0);
    let bevel_w = (max_r * 0.85).clamp(7.0 * f_scale, (min_dim * 0.42).max(7.0 * f_scale));
    let inv_bevel = 1.0 / bevel_w.max(1.0);
    let rim_w = (2.1 * f_scale).clamp(1.5, 3.5);
    let inv_rim = 1.0 / rim_w;
    let inv_ds = 1.0 / (ds as f32);
    let inv_h = 1.0 / (rh as f32).max(1.0);

    let base_tint_r = u32::from(region.tint_rgba[0]);
    let base_tint_g = u32::from(region.tint_rgba[1]);
    let base_tint_b = u32::from(region.tint_rgba[2]);
    let base_tint_a = i32::from(region.tint_rgba[3]);
    let sat_pct = i32::from(region.saturation_pct);
    let rim_strength = f32::from(region.specular_rim) * (1.0 / 255.0);
    let is_clear = matches!(region.style, GlassStyle::Clear);
    let dark = region.dark;

    // Top-left directional light vector `(-1/sqrt(2), -1/sqrt(2))`.
    const LX: f32 = -0.707_106_77;
    const LY: f32 = -0.707_106_77;

    let roi_ox = (phys_rect.x - roi.x) as f32;
    let roi_oy = (phys_rect.y - roi.y) as f32;

    for py in 0..rh {
        let ly = py as f32 + 0.5;
        let dy = ly - hh;
        let v_frac = py as f32 * inv_h;
        // Subtle convex top-to-bottom glass depth sheen (+10 at top -> -4 at bottom in light mode).
        let sheen = if dark { (6.0 * (1.0 - v_frac) - 2.0) as i32 } else { (11.0 * (1.0 - v_frac) - 3.0) as i32 };
        let row_off = py * rw;

        for px in 0..rw {
            let lx = px as f32 + 0.5;
            let dx = lx - hw;

            // Exact analytical rounded-rect SDF and outward unit normal.
            let r = match (dx < 0.0, dy < 0.0) {
                (true, true) => radii.top_left,
                (false, true) => radii.top_right,
                (false, false) => radii.bottom_right,
                (true, false) => radii.bottom_left,
            }
            .min(hw)
            .min(hh);
            let ax = if dx < 0.0 { -dx } else { dx };
            let ay = if dy < 0.0 { -dy } else { dy };
            let qx = ax - (hw - r);
            let qy = ay - (hh - r);
            let (dist, nx, ny) = if qx > 0.0 && qy > 0.0 {
                let len = sqrt(qx * qx + qy * qy).max(1e-6);
                let inv_l = 1.0 / len;
                let sx = if dx < 0.0 { -1.0 } else { 1.0 };
                let sy = if dy < 0.0 { -1.0 } else { 1.0 };
                (len - r, sx * qx * inv_l, sy * qy * inv_l)
            } else if qx > qy {
                (qx - r, if dx < 0.0 { -1.0 } else { 1.0 }, 0.0)
            } else {
                (qy - r, 0.0, if dy < 0.0 { -1.0 } else { 1.0 })
            };

            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov <= 0.0 {
                out[row_off + px] = 0;
                continue;
            }

            // Edge lens refraction: smoothly bends samples inward near the curved glass bevel.
            let mut sx = lx + roi_ox;
            let mut sy = ly + roi_oy;
            let mut bevel_t = 0.0f32;
            if refr_px > 0.0 && dist > -bevel_w {
                bevel_t = ((bevel_w + dist) * inv_bevel).clamp(0.0, 1.0);
                let disp = bevel_t * bevel_t * refr_px;
                sx -= nx * disp;
                sy -= ny * disp;
            }

            // Bilinear sample from the downsampled blurred backdrop.
            let (mut r_ch, mut g_ch, mut b_ch) =
                sample_bilinear_xrgb(blurred, ds_w, ds_h, sx * inv_ds - 0.5, sy * inv_ds - 0.5);

            // On the outer bevel rim of Clear/Regular glass, mix a tiny touch of refracted sharp
            // backdrop so the optical edge distortion visibly catches details behind the glass.
            if bevel_t > 0.35 && refr_px >= 2.0 {
                let crisp_w = if is_clear { (bevel_t - 0.35) * 0.45 } else { (bevel_t - 0.35) * 0.18 };
                let bx = (phys_rect.x + (sx - roi_ox) as i32).clamp(bx_min, bx_max) - bx_min;
                let by = (phys_rect.y + (sy - roi_oy) as i32).clamp(by_min, by_max) - by_min;
                let sharp = bpixels[by as usize * bw + bx as usize];
                let w_u = (crisp_w * 255.0) as u32;
                let inv_u = 255 - w_u;
                r_ch = div255_round(r_ch * inv_u + ((sharp >> 16) & 0xff) * w_u);
                g_ch = div255_round(g_ch * inv_u + ((sharp >> 8) & 0xff) * w_u);
                b_ch = div255_round(b_ch * inv_u + (sharp & 0xff) * w_u);
            }

            // Vibrancy saturation boost around Rec.709 luminance.
            let luma = ((54 * r_ch + 183 * g_ch + 19 * b_ch) >> 8) as i32;
            if sat_pct != 100 {
                r_ch = (luma + ((r_ch as i32 - luma) * sat_pct) / 100).clamp(0, 255) as u32;
                g_ch = (luma + ((g_ch as i32 - luma) * sat_pct) / 100).clamp(0, 255) as u32;
                b_ch = (luma + ((b_ch as i32 - luma) * sat_pct) / 100).clamp(0, 255) as u32;
            }

            // Luminance-aware adaptive frost tint: gently increase frost over extreme-contrast backdrops.
            let adaptive_delta = if dark {
                if luma > 160 { (luma - 160) / 5 } else { 0 }
            } else if luma < 90 {
                (90 - luma) / 5
            } else {
                0
            };
            let eff_tint_a = (base_tint_a + adaptive_delta).clamp(0, 245) as u32;
            if eff_tint_a > 0 {
                let inv_a = 255 - eff_tint_a;
                r_ch = div255_round(r_ch * inv_a + base_tint_r * eff_tint_a);
                g_ch = div255_round(g_ch * inv_a + base_tint_g * eff_tint_a);
                b_ch = div255_round(b_ch * inv_a + base_tint_b * eff_tint_a);
            }

            // Inner vertical glass sheen.
            r_ch = (r_ch as i32 + sheen).clamp(0, 255) as u32;
            g_ch = (g_ch as i32 + sheen).clamp(0, 255) as u32;
            b_ch = (b_ch as i32 + sheen).clamp(0, 255) as u32;

            // Crisp Fresnel specular rim highlight (luminous top-left catchlight + subtle bottom-right bounce).
            if rim_strength > 0.0 && dist > -rim_w {
                let edge_t = ((rim_w + dist) * inv_rim).clamp(0.0, 1.0);
                let ndotl = (nx * LX + ny * LY).max(0.0);
                let bounce = (-(nx * LX + ny * LY)).max(0.0);
                let directional = 0.24 + 0.88 * ndotl + 0.24 * bounce;
                let spec_a = (rim_strength * edge_t * edge_t * directional * 255.0).clamp(0.0, 255.0) as u32;
                if spec_a > 0 {
                    let inv_s = 255 - spec_a;
                    r_ch = div255_round(r_ch * inv_s + 255 * spec_a);
                    g_ch = div255_round(g_ch * inv_s + 255 * spec_a);
                    b_ch = div255_round(b_ch * inv_s + 255 * spec_a);
                }
                // Delicate outer contrast hairline only on the shadow side so the top-left
                // Liquid Glass catchlight stays pure and luminous.
                if dist >= -0.95 && ndotl < 0.25 {
                    let hair_a: u32 = if dark { 16 } else { 14 };
                    let inv_h_a = 255 - hair_a;
                    r_ch = div255_round(r_ch * inv_h_a);
                    g_ch = div255_round(g_ch * inv_h_a);
                    b_ch = div255_round(b_ch * inv_h_a);
                }
            }

            if cov >= 0.999 {
                out[row_off + px] = 0xff00_0000 | (r_ch << 16) | (g_ch << 8) | b_ch;
            } else {
                let a = (cov * 255.0 + 0.5) as u32;
                let pr = div255_round(r_ch * a);
                let pg = div255_round(g_ch * a);
                let pb = div255_round(b_ch * a);
                out[row_off + px] = (a << 24) | (pr << 16) | (pg << 8) | pb;
            }
        }
    }
}

/// Horizontal sliding-window box blur with edge clamping (`O(w * h)`).
fn box_blur_h_xrgb(src: &[u32], dst: &mut [u32], w: usize, h: usize, r: usize) {
    let win = (2 * r + 1) as u32;
    let half = win / 2;
    let max_x = w - 1;
    for y in 0..h {
        let row = y * w;
        let p0 = src[row];
        let mut sr = ((p0 >> 16) & 0xff) * (r as u32 + 1);
        let mut sg = ((p0 >> 8) & 0xff) * (r as u32 + 1);
        let mut sb = (p0 & 0xff) * (r as u32 + 1);
        for k in 1..=r {
            let p = src[row + k.min(max_x)];
            sr += (p >> 16) & 0xff;
            sg += (p >> 8) & 0xff;
            sb += p & 0xff;
        }
        for x in 0..w {
            let rv = (sr + half) / win;
            let gv = (sg + half) / win;
            let bv = (sb + half) / win;
            dst[row + x] = 0xff00_0000 | (rv << 16) | (gv << 8) | bv;
            let add = src[row + (x + r + 1).min(max_x)];
            let sub = src[row + x.saturating_sub(r)];
            sr = sr + ((add >> 16) & 0xff) - ((sub >> 16) & 0xff);
            sg = sg + ((add >> 8) & 0xff) - ((sub >> 8) & 0xff);
            sb = sb + (add & 0xff) - (sub & 0xff);
        }
    }
}

/// Vertical sliding-window box blur with edge clamping, iterating row-major for cache locality.
fn box_blur_v_xrgb(src: &[u32], dst: &mut [u32], w: usize, h: usize, r: usize, sums: &mut [[u32; 3]]) {
    let win = (2 * r + 1) as u32;
    let half = win / 2;
    let max_y = h - 1;
    let sums = &mut sums[..w];
    let first = &src[..w];
    let init_mul = r as u32 + 1;
    for (s, &p) in sums.iter_mut().zip(first) {
        s[0] = ((p >> 16) & 0xff) * init_mul;
        s[1] = ((p >> 8) & 0xff) * init_mul;
        s[2] = (p & 0xff) * init_mul;
    }
    for k in 1..=r {
        let row = &src[k.min(max_y) * w..(k.min(max_y) + 1) * w];
        for (s, &p) in sums.iter_mut().zip(row) {
            s[0] += (p >> 16) & 0xff;
            s[1] += (p >> 8) & 0xff;
            s[2] += p & 0xff;
        }
    }
    for y in 0..h {
        let out = &mut dst[y * w..(y + 1) * w];
        let add_row = &src[(y + r + 1).min(max_y) * w..((y + r + 1).min(max_y) + 1) * w];
        let sub_row = &src[y.saturating_sub(r) * w..(y.saturating_sub(r) + 1) * w];
        for (((d, s), &pa), &ps) in out.iter_mut().zip(sums.iter_mut()).zip(add_row).zip(sub_row) {
            let rv = (s[0] + half) / win;
            let gv = (s[1] + half) / win;
            let bv = (s[2] + half) / win;
            *d = 0xff00_0000 | (rv << 16) | (gv << 8) | bv;
            s[0] = s[0] + ((pa >> 16) & 0xff) - ((ps >> 16) & 0xff);
            s[1] = s[1] + ((pa >> 8) & 0xff) - ((ps >> 8) & 0xff);
            s[2] = s[2] + (pa & 0xff) - (ps & 0xff);
        }
    }
}

#[inline]
fn sample_bilinear_xrgb(buf: &[u32], w: usize, h: usize, x: f32, y: f32) -> (u32, u32, u32) {
    let cx = x.clamp(0.0, (w - 1) as f32);
    let cy = y.clamp(0.0, (h - 1) as f32);
    let x0 = cx as usize;
    let y0 = cy as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = ((cx - x0 as f32) * 256.0) as u32;
    let fy = ((cy - y0 as f32) * 256.0) as u32;
    let ix = 256 - fx;
    let iy = 256 - fy;

    let p00 = buf[y0 * w + x0];
    let p10 = buf[y0 * w + x1];
    let p01 = buf[y1 * w + x0];
    let p11 = buf[y1 * w + x1];

    let bilerp = |sh: u32| -> u32 {
        let c00 = (p00 >> sh) & 0xff;
        let c10 = (p10 >> sh) & 0xff;
        let c01 = (p01 >> sh) & 0xff;
        let c11 = (p11 >> sh) & 0xff;
        let top = (c00 * ix + c10 * fx) >> 8;
        let bot = (c01 * ix + c11 * fx) >> 8;
        (top * iy + bot * fy) >> 8
    };
    (bilerp(16), bilerp(8), bilerp(0))
}

/// Composite helper exposed for tests to verify opaque blending equivalence.
#[allow(dead_code)]
fn _ensure_used(a: u32, b: u32) -> u32 {
    over_opaque(a, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::{Content, Layer, MemoryFramebuffer, Scene};
    use alloc::vec;

    struct StripesLayer;
    impl Layer for StripesLayer {
        fn draw(&self, fb: &mut dyn Framebuffer, clip: Rect, _scale: Scale) {
            for y in clip.y..clip.bottom() {
                let row = fb.row_mut(y as u32);
                for x in clip.x..clip.right() {
                    let px = if (x / 4) % 2 == 0 { 0xff_f03020 } else { 0xff_1040e0 };
                    row[x as usize] = px;
                }
            }
        }
    }

    struct GradientLayer;
    impl Layer for GradientLayer {
        fn draw(&self, fb: &mut dyn Framebuffer, clip: Rect, _scale: Scale) {
            let w = fb.width().max(1) as i32;
            for y in clip.y..clip.bottom() {
                let row = fb.row_mut(y as u32);
                for x in clip.x..clip.right() {
                    let r = ((x * 255) / w).clamp(0, 255) as u32;
                    let b = 255 - r;
                    row[x as usize] = 0xff00_0000 | (r << 16) | (40 << 8) | b;
                }
            }
        }
    }

    fn luma(rgb: u32) -> u32 {
        let r = (rgb >> 16) & 0xff;
        let g = (rgb >> 8) & 0xff;
        let b = rgb & 0xff;
        (54 * r + 183 * g + 19 * b) >> 8
    }

    #[test]
    fn glass_region_blurs_live_backdrop_and_caches_unchanged_frames() {
        let mut scene = Scene::new(160, 120, 1);
        let win = scene.add_window(1, false);
        scene.set_position(win, 20, 20);
        // Transparent window content so the compositor's Liquid Glass backdrop shows cleanly.
        scene.set_content(
            win,
            Content { width: 120, height: 80, scale: 1, pixels: vec![0; 120 * 80], ..Content::default() },
        );
        scene.set_glass_regions(
            win,
            vec![GlassRegion::preset(Rect::new(0, 0, 120, 80), GlassStyle::Regular, 14, false)],
        );

        let mut fb = MemoryFramebuffer::new(160, 120);
        scene.render_with(&mut fb, Some(&StripesLayer), None);

        // Outside the window: crisp unmodified stripes (high contrast between x=0 and x=4).
        let out_a = fb.pixel(0, 10).unwrap();
        let out_b = fb.pixel(4, 10).unwrap();
        assert_eq!(out_a, 0xf0_3020);
        assert_eq!(out_b, 0x10_40e0);

        // Rounded corner outside SDF (20, 20) stays unmodified stripe pixel (`20/4 = 5` odd).
        assert_eq!(fb.pixel(20, 20).unwrap(), 0x10_40e0);

        // Inside glass center: stripes are smoothly blurred + frosted so neighboring columns are close.
        let in_a = fb.pixel(60, 60).unwrap();
        let in_b = fb.pixel(64, 60).unwrap();
        let diff_r = ((in_a >> 16) & 0xff).abs_diff((in_b >> 16) & 0xff);
        assert!(diff_r < 25, "expected blurred stripes inside glass, got in_a={in_a:#x} in_b={in_b:#x}");
        assert!(luma(in_a) > 110, "expected light frost tint lift, luma={}", luma(in_a));

        // Moving cursor over the glass window must NOT re-render the glass cache (backdrop unchanged).
        let renders_after_first = scene.glass_cache_renders();
        assert_eq!(renders_after_first, 1);
        scene.set_cursor(Some((50, 50)));
        scene.render_with(&mut fb, Some(&StripesLayer), None);
        scene.set_cursor(Some((70, 55)));
        scene.render_with(&mut fb, Some(&StripesLayer), None);
        assert_eq!(scene.glass_cache_renders(), renders_after_first, "cursor motion should hit glass cache");
    }

    #[test]
    fn glass_region_edge_refraction_and_specular_rim() {
        let mut scene = Scene::new(160, 120, 1);
        let win = scene.add_window(1, false);
        scene.set_position(win, 20, 20);
        scene.set_content(
            win,
            Content { width: 120, height: 80, scale: 1, pixels: vec![0; 120 * 80], ..Content::default() },
        );

        let mut no_refr = GlassRegion::preset(Rect::new(0, 0, 120, 80), GlassStyle::Clear, 12, true);
        no_refr.blur_radius = 0;
        no_refr.tint_rgba = [0, 0, 0, 0];
        no_refr.specular_rim = 0;
        no_refr.saturation_pct = 100;
        no_refr.refraction_16ths = 0;

        let mut fb_no = MemoryFramebuffer::new(160, 120);
        scene.set_glass_regions(win, vec![no_refr]);
        scene.render_with(&mut fb_no, Some(&GradientLayer), None);

        let mut with_refr = no_refr;
        with_refr.refraction_16ths = 160; // 10.0px inward lens displacement
        let mut fb_yes = MemoryFramebuffer::new(160, 120);
        scene.set_glass_regions(win, vec![with_refr]);
        scene.render_with(&mut fb_yes, Some(&GradientLayer), None);

        // Near left edge of glass (x=21, y=60): inward displacement samples further right -> higher red.
        let r_no = (fb_no.pixel(21, 60).unwrap() >> 16) & 0xff;
        let r_yes = (fb_yes.pixel(21, 60).unwrap() >> 16) & 0xff;
        assert!(r_yes >= r_no + 8, "expected inward refraction shift: r_no={r_no}, r_yes={r_yes}");

        // Now test Fresnel specular rim: top edge brighter than interior & bottom edge.
        let mut rim_region = GlassRegion::preset(Rect::new(0, 0, 120, 80), GlassStyle::Clear, 12, true);
        rim_region.blur_radius = 0;
        rim_region.refraction_16ths = 0;
        rim_region.tint_rgba = [20, 20, 28, 120];
        rim_region.specular_rim = 220;
        scene.set_glass_regions(win, vec![rim_region]);
        let mut fb_rim = MemoryFramebuffer::new(160, 120);
        scene.render_with(&mut fb_rim, None, None);

        let top_rim = luma(fb_rim.pixel(80, 20).unwrap());
        let interior = luma(fb_rim.pixel(80, 60).unwrap());
        let bot_rim = luma(fb_rim.pixel(80, 99).unwrap());
        assert!(top_rim > interior + 25, "top specular rim should shine: top={top_rim}, interior={interior}");
        assert!(top_rim > bot_rim + 15, "top-left catchlight should exceed bottom rim: top={top_rim}, bot={bot_rim}");
    }
}
