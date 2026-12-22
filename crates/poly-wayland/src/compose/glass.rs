//! Fast CPU 1:1 Optical Liquid Glass backdrop renderer for Poly's software compositor.
//!
//! Clean-room implementation calibrated to `docs/macos-liquid-glass-spec.md`:
//! - **Crystal-clear optical interior**: crisp low-sigma blur (`σ ≈ 3–6 pt`) on
//!   `Clear` and `Regular` glass (2× downsample for high-frequency clarity, 4×
//!   for wide legacy `NSVisualEffectView` materials), with reusable scratch
//!   buffers and zero hot-loop allocations.
//! - **3D convex bevel Snell refraction**: continuous analytical rounded-rect
//!   SDF + outward normal with measured convex dome bend (`12–15 pt` peak
//!   inward displacement across a `14–18 pt` curved bevel) + subtle `2%`
//!   interior lens magnification.
//! - **Per-channel RGB chromatic dispersion**: separate `R / G / B` refractive
//!   offsets (`Δ_R < Δ_G < Δ_B`) sampled bilinearly from the sharp backdrop in
//!   the curved bevel for physical prismatic edge caustics.
//! - **Vibrancy saturation + luminance-adaptive glass tint**: preserves
//!   `80–90%` chroma on vivid backdrops instead of washing out into milky frost.
//! - **Dual-corner 45° Fresnel specular rim + inner bevel caustic + outer 1 px
//!   cut-glass hairline + floating Gaussian elevation drop shadow**.
//! - **Per-region cache** keyed by `(window, region_index, backdrop_generation,
//!   ext_rect, phys_rect, params)` so stationary backdrops cost one row blit.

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
    /// Straight sRGB glass veil tint `[r, g, b, a]` blended over the refracted backdrop.
    pub tint_rgba: [u8; 4],
    /// Optical blur radius in logical pixels (`4` Clear, `7` Regular, `11–14` legacy vibrancy).
    pub blur_radius: u8,
    /// Peak bevel Snell refraction displacement in 1/16 logical pixels (e.g. `208` = `13.0 px`).
    pub refraction_16ths: u8,
    /// Specular rim highlight intensity `0..=255` (`0` = disabled).
    pub specular_rim: u8,
    /// Vibrancy saturation percentage (`100` = neutral, `160` = `1.60×`).
    pub saturation_pct: u8,
    /// `true` for dark-appearance glass, `false` for light appearance.
    pub dark: bool,
}

impl GlassRegion {
    /// Build a glass region with measured 1:1 macOS Liquid Glass defaults
    /// (`docs/macos-liquid-glass-spec.md` §8).
    pub const fn preset(rect: Rect, style: GlassStyle, corner_radius: u16, dark: bool) -> Self {
        let (tint_rgba, blur_radius, refraction_16ths, specular_rim, saturation_pct, corner_mask) = match (style, dark)
        {
            (GlassStyle::Regular, false) => ([248, 250, 255, 58], 7, 208, 235, 160, CORNERS_ALL),
            (GlassStyle::Regular, true) => ([24, 28, 38, 86], 7, 208, 180, 148, CORNERS_ALL),
            (GlassStyle::Clear, false) => ([252, 254, 255, 22], 4, 240, 245, 145, CORNERS_ALL),
            (GlassStyle::Clear, true) => ([20, 24, 34, 38], 4, 240, 195, 138, CORNERS_ALL),
            (GlassStyle::Titlebar, false) => ([244, 247, 252, 118], 12, 128, 175, 140, CORNERS_TOP),
            (GlassStyle::Titlebar, true) => ([26, 30, 38, 134], 12, 128, 130, 132, CORNERS_TOP),
            (GlassStyle::Popover, false) => ([248, 250, 255, 96], 11, 160, 215, 148, CORNERS_ALL),
            (GlassStyle::Popover, true) => ([28, 32, 42, 118], 11, 160, 160, 138, CORNERS_ALL),
            (GlassStyle::Sidebar, false) => ([242, 245, 251, 108], 14, 128, 185, 142, CORNERS_ALL),
            (GlassStyle::Sidebar, true) => ([22, 26, 34, 136], 14, 128, 135, 134, CORNERS_ALL),
            (GlassStyle::Hud, false) => ([246, 248, 254, 84], 9, 192, 225, 152, CORNERS_ALL),
            (GlassStyle::Hud, true) => ([18, 22, 30, 112], 9, 192, 170, 142, CORNERS_ALL),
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

    /// Whether this glass style casts a soft floating elevation drop shadow
    /// outside its rounded boundary (floating capsules, cards, popovers, HUDs).
    const fn has_floating_shadow(&self) -> bool {
        matches!(self.style, GlassStyle::Regular | GlassStyle::Clear | GlassStyle::Popover | GlassStyle::Hud)
            && self.corner_mask == CORNERS_ALL
    }

    /// Relative spectral dispersion factor `k_disp` (`Δ_R = (1 - k)Δ`, `Δ_B = (1 + k)Δ`).
    const fn dispersion_factor(&self) -> f32 {
        match self.style {
            GlassStyle::Clear => 0.14,
            GlassStyle::Regular => 0.11,
            GlassStyle::Hud => 0.10,
            GlassStyle::Popover => 0.08,
            GlassStyle::Sidebar => 0.07,
            GlassStyle::Titlebar => 0.06,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GlassCacheKey {
    window: WindowId,
    region_idx: usize,
    backdrop_gen: u64,
    ext_rect: Rect,
    phys_rect: Rect,
    region: GlassRegion,
    scale_120ths: u32,
}

#[derive(Debug)]
struct GlassCacheEntry {
    key: GlassCacheKey,
    /// Premultiplied `0xAARRGGBB` pixels of `ext_rect` (glass + optional floating shadow).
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
    const MAX_ENTRIES: usize = 24;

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
        // Expand floating glass render bounds for the soft elevation drop shadow,
        // clamped inside `shown` so window damage bounds stay exact.
        let ext_rect = if region.has_floating_shadow() {
            let px_x = scale.px(14);
            let px_top = scale.px(10);
            let px_bot = scale.px(18);
            Rect::new(
                phys_rect.x - px_x,
                phys_rect.y - px_top,
                phys_rect.width + 2 * px_x,
                phys_rect.height + px_top + px_bot,
            )
            .intersect(&shown)
        } else {
            phys_rect
        };
        let visible = ext_rect.intersect(&clip_area);
        if visible.is_empty() {
            continue;
        }
        let key = GlassCacheKey {
            window: w.id(),
            region_idx: idx,
            backdrop_gen: bgen,
            ext_rect,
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
            render_glass_region(cache, backdrop, ext_rect, phys_rect, region, scale, &mut buf);
            cache.rendered += 1;
            cache.entries.push(GlassCacheEntry { key, pixels: buf });
            cache.entries.len() - 1
        };

        let pixels = &cache.entries[entry_idx].pixels;
        let ew = ext_rect.width as usize;
        if pixels.len() < ew * ext_rect.height as usize {
            continue;
        }
        for y in visible.y..visible.bottom() {
            let sy = (y - ext_rect.y) as usize;
            let sx0 = (visible.x - ext_rect.x) as usize;
            let len = visible.width as usize;
            let src = &pixels[sy * ew + sx0..sy * ew + sx0 + len];
            let dst = &mut fb.row_mut(y as u32)[visible.x as usize..visible.right() as usize];
            super::render::over_row(dst, src);
        }
    }
}

/// Evaluate analytical rounded-rectangle signed distance `dist` and outward
/// unit normal `(nx, ny)` relative to `(hw, hh)` and per-corner `radii`.
#[inline]
fn rounded_rect_sdf(dx: f32, dy: f32, hw: f32, hh: f32, radii: Radii) -> (f32, f32, f32) {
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
    if qx > 0.0 && qy > 0.0 {
        let len = sqrt(qx * qx + qy * qy).max(1e-6);
        let inv_l = 1.0 / len;
        let sx = if dx < 0.0 { -1.0 } else { 1.0 };
        let sy = if dy < 0.0 { -1.0 } else { 1.0 };
        (len - r, sx * qx * inv_l, sy * qy * inv_l)
    } else if qx > qy {
        (qx - r, if dx < 0.0 { -1.0 } else { 1.0 }, 0.0)
    } else {
        (qy - r, 0.0, if dy < 0.0 { -1.0 } else { 1.0 })
    }
}

/// Render a standalone [`GlassRegion`] (plus its optional floating elevation
/// shadow in `ext_rect`) over `backdrop` into `out` (premultiplied `0xAARRGGBB`,
/// `ext_rect.width * ext_rect.height`).
fn render_glass_region(
    cache: &mut GlassCache,
    backdrop: &Backdrop,
    ext_rect: Rect,
    phys_rect: Rect,
    region: &GlassRegion,
    scale: Scale,
    out: &mut Vec<u32>,
) {
    let ew = ext_rect.width.max(0) as usize;
    let eh = ext_rect.height.max(0) as usize;
    let total = ew.saturating_mul(eh);
    out.clear();
    if total == 0 {
        return;
    }
    out.resize(total, 0);

    let rw = phys_rect.width.max(0) as usize;
    let rh = phys_rect.height.max(0) as usize;
    if rw == 0 || rh == 0 {
        return;
    }

    let brect = backdrop.rect();
    let bpixels = backdrop.pixels();
    let bw = brect.width.max(0) as usize;
    let bh = brect.height.max(0) as usize;
    if brect.is_empty() || bpixels.len() < bw.saturating_mul(bh) {
        return;
    }

    let f_scale = scale.factor();
    let blur_px = (f32::from(region.blur_radius) * f_scale).max(0.0);
    let refr_px = (f32::from(region.refraction_16ths) * (1.0 / 16.0) * f_scale).max(0.0);
    let radii = region.radii_px(scale);

    // 2× downsample for crisp Liquid Glass (`blur_radius <= 8 pt`), 4× for wider
    // legacy vibrancy blurs (`blur_radius >= 10 pt`), or 1× for very small/zero blur.
    let ds: i32 = if rw >= 24 && rh >= 24 && blur_px >= 10.0 * f_scale {
        4
    } else if rw >= 12 && rh >= 12 && blur_px >= 2.0 {
        2
    } else {
        1
    };

    let pad = ((blur_px * 1.8 + refr_px) as i32 + ds * 2).min(64);
    let roi = Rect::new(phys_rect.x - pad, phys_rect.y - pad, phys_rect.width + 2 * pad, phys_rect.height + 2 * pad);
    let ds_w = ((roi.width + ds - 1) / ds).max(1) as usize;
    let ds_h = ((roi.height + ds - 1) / ds).max(1) as usize;
    let ds_len = ds_w * ds_h;

    cache.ds_a.resize(ds_len, 0);
    cache.ds_b.resize(ds_len, 0);
    cache.col_sums.resize(ds_w, [0, 0, 0]);

    // 1. Box-average downsample `roi` from `backdrop` (clamped at backdrop edges).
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
    //    For 3 box passes of radius r, Gaussian sigma ≈ sqrt(3 * (2r+1)^2 / 12) ≈ r + 0.5 in ds units.
    let ds_radius = if blur_px >= 1.0 { ((blur_px / (ds as f32 * 1.45)) + 0.35) as usize } else { 0 };
    if ds_radius > 0 && ds_w > 1 && ds_h > 1 {
        for _ in 0..3 {
            box_blur_h_xrgb(&cache.ds_a, &mut cache.ds_b, ds_w, ds_h, ds_radius);
            box_blur_v_xrgb(&cache.ds_b, &mut cache.ds_a, ds_w, ds_h, ds_radius, &mut cache.col_sums);
        }
    }

    // 3. Single-pass 1:1 optical Liquid Glass shading + floating elevation drop shadow.
    let blurred = &cache.ds_a[..ds_len];
    let hw = rw as f32 * 0.5;
    let hh = rh as f32 * 0.5;
    let max_r = radii.top_left.max(radii.top_right).max(radii.bottom_right).max(radii.bottom_left);
    let min_dim = (rw.min(rh) as f32).max(1.0);
    // Measured macOS convex bevel width: ~14..18 pt on r=26..28 cards/capsules.
    let bevel_w = (max_r * 0.68).clamp(12.0 * f_scale, (22.0 * f_scale).min((min_dim * 0.45).max(12.0 * f_scale)));
    let inv_bevel = 1.0 / bevel_w.max(1.0);
    let rim_w = (3.0 * f_scale).clamp(2.2, 5.0);
    let inv_rim = 1.0 / rim_w;
    let inv_ds = 1.0 / (ds as f32);
    let inv_h = 1.0 / (rh as f32).max(1.0);

    let base_tint_r = u32::from(region.tint_rgba[0]);
    let base_tint_g = u32::from(region.tint_rgba[1]);
    let base_tint_b = u32::from(region.tint_rgba[2]);
    let base_tint_a = i32::from(region.tint_rgba[3]);
    let sat_pct = i32::from(region.saturation_pct);
    let rim_strength = f32::from(region.specular_rim) * (1.0 / 255.0);
    let disp_k = region.dispersion_factor();
    let is_clear = matches!(region.style, GlassStyle::Clear);
    let is_regular = matches!(region.style, GlassStyle::Regular);
    let is_liquid_lens = is_clear || is_regular || matches!(region.style, GlassStyle::Hud);
    let dark = region.dark;
    let floating_shadow = region.has_floating_shadow();

    // Floating elevation shadow constants (calibrated to measured macOS alert sheet shadow).
    let sh_dy = 4.0 * f_scale;
    let sh_sigma = 9.5 * f_scale;
    let inv_sh_2sig2 = 1.0 / (2.0 * sh_sigma * sh_sigma);
    let sh_peak_a = if dark { 72.0f32 } else { 44.0f32 };

    // Primary top-left key light `(-1/sqrt(2), -1/sqrt(2))` and opposite bottom-right bounce.
    const L1X: f32 = -0.707_106_77;
    const L1Y: f32 = -0.707_106_77;

    let ext_ox = (ext_rect.x - phys_rect.x) as f32;
    let ext_oy = (ext_rect.y - phys_rect.y) as f32;
    let roi_ox = (phys_rect.x - roi.x) as f32;
    let roi_oy = (phys_rect.y - roi.y) as f32;
    let bd_ox = (phys_rect.x - bx_min) as f32;
    let bd_oy = (phys_rect.y - by_min) as f32;

    for ey in 0..eh {
        let ly = ey as f32 + ext_oy + 0.5;
        let dy = ly - hh;
        let v_frac = (ly * inv_h).clamp(0.0, 1.0);
        // Subtle convex slab top-to-bottom internal sheen.
        let sheen = if dark { (5.0 * (1.0 - v_frac) - 2.0) as i32 } else { (9.0 * (1.0 - v_frac) - 3.0) as i32 };
        let row_off = ey * ew;

        for ex in 0..ew {
            let lx = ex as f32 + ext_ox + 0.5;
            let dx = lx - hw;

            let (dist, nx, ny) = rounded_rect_sdf(dx, dy, hw, hh, radii);
            let cov = (0.5 - dist).clamp(0.0, 1.0);

            if cov <= 0.0 {
                // Outside the glass silhouette: evaluate soft floating elevation drop shadow.
                if floating_shadow {
                    let (sdist, _, _) = rounded_rect_sdf(dx, dy - sh_dy, hw, hh, radii);
                    if sdist > -2.0 * f_scale && sdist < sh_sigma * 2.4 {
                        let d_pos = sdist.max(0.0);
                        // Fast rational Gaussian approximation: 1 / (1 + x + 0.48*x^2)^2 ≈ exp(-x)
                        let x = d_pos * d_pos * inv_sh_2sig2;
                        let denom = 1.0 + x + 0.48 * x * x;
                        let falloff = 1.0 / (denom * denom);
                        let sa = (sh_peak_a * falloff + 0.5) as u32;
                        if sa > 0 {
                            // Pure premultiplied black shadow: rgb = 0, a = sa.
                            out[row_off + ex] = sa << 24;
                        }
                    }
                }
                continue;
            }

            // Subtle convex slab interior lens magnification (~2% pull toward center)
            // on Clear/Regular/HUD Liquid Glass.
            let (mag_x, mag_y) = if is_liquid_lens && refr_px >= 4.0 { (dx * 0.02, dy * 0.02) } else { (0.0, 0.0) };

            // 3D convex bevel Snell refraction curve: `Δ(t) = refr_px * (0.35 t² + 0.65 t³)`.
            let mut bevel_t = 0.0f32;
            let mut disp = 0.0f32;
            if refr_px > 0.0 && dist > -bevel_w {
                bevel_t = ((bevel_w + dist) * inv_bevel).clamp(0.0, 1.0);
                let t2 = bevel_t * bevel_t;
                disp = refr_px * (0.35 * t2 + 0.65 * t2 * bevel_t);
            }

            let base_x = lx - mag_x;
            let base_y = ly - mag_y;

            // Per-channel RGB chromatic dispersion along the outward normal `(nx, ny)` in the bevel.
            let (mut r_ch, mut g_ch, mut b_ch) = if disp > 0.35 && disp_k > 0.0 {
                let disp_r = disp * (1.0 - disp_k);
                let disp_g = disp;
                let disp_b = disp * (1.0 + disp_k);

                let rx_l = base_x - nx * disp_r;
                let ry_l = base_y - ny * disp_r;
                let gx_l = base_x - nx * disp_g;
                let gy_l = base_y - ny * disp_g;
                let bx_l = base_x - nx * disp_b;
                let by_l = base_y - ny * disp_b;

                let br = sample_bilinear_ch(
                    blurred,
                    ds_w,
                    ds_h,
                    (rx_l + roi_ox) * inv_ds - 0.5,
                    (ry_l + roi_oy) * inv_ds - 0.5,
                    16,
                );
                let bg = sample_bilinear_ch(
                    blurred,
                    ds_w,
                    ds_h,
                    (gx_l + roi_ox) * inv_ds - 0.5,
                    (gy_l + roi_oy) * inv_ds - 0.5,
                    8,
                );
                let bb = sample_bilinear_ch(
                    blurred,
                    ds_w,
                    ds_h,
                    (bx_l + roi_ox) * inv_ds - 0.5,
                    (by_l + roi_oy) * inv_ds - 0.5,
                    0,
                );

                // In the curved bevel rim, blend crisp full-resolution refracted & dispersed samples
                // so straight lines, ribbons, and edges visibly bend and prismatically shimmer!
                let crisp_max = if is_clear {
                    0.85
                } else if is_regular {
                    0.68
                } else {
                    0.32
                };
                let crisp_w = (bevel_t * bevel_t * crisp_max).clamp(0.0, 0.90);
                if crisp_w > 0.02 {
                    let sr = sample_bilinear_ch(bpixels, bw, bh, rx_l + bd_ox - 0.5, ry_l + bd_oy - 0.5, 16);
                    let sg = sample_bilinear_ch(bpixels, bw, bh, gx_l + bd_ox - 0.5, gy_l + bd_oy - 0.5, 8);
                    let sb = sample_bilinear_ch(bpixels, bw, bh, bx_l + bd_ox - 0.5, by_l + bd_oy - 0.5, 0);
                    let w_u = (crisp_w * 255.0) as u32;
                    let inv_u = 255 - w_u;
                    (
                        div255_round(br * inv_u + sr * w_u),
                        div255_round(bg * inv_u + sg * w_u),
                        div255_round(bb * inv_u + sb * w_u),
                    )
                } else {
                    (br, bg, bb)
                }
            } else {
                let gx_l = base_x - nx * disp;
                let gy_l = base_y - ny * disp;
                let (br, bg, bb) = sample_bilinear_xrgb(
                    blurred,
                    ds_w,
                    ds_h,
                    (gx_l + roi_ox) * inv_ds - 0.5,
                    (gy_l + roi_oy) * inv_ds - 0.5,
                );
                // Even in the flat interior of Clear glass, preserve subtle crystal-clear optical sharpness.
                if is_clear && blur_px > 0.0 {
                    let (sr, sg, sb) = sample_bilinear_xrgb(bpixels, bw, bh, gx_l + bd_ox - 0.5, gy_l + bd_oy - 0.5);
                    let w_u: u32 = 84; // ~33% sharp optical core
                    let inv_u = 255 - w_u;
                    (
                        div255_round(br * inv_u + sr * w_u),
                        div255_round(bg * inv_u + sg * w_u),
                        div255_round(bb * inv_u + sb * w_u),
                    )
                } else {
                    (br, bg, bb)
                }
            };

            // Vibrancy saturation boost around Rec.709 luminance (measured 78–94% chroma retention).
            let luma = ((54 * r_ch + 183 * g_ch + 19 * b_ch) >> 8) as i32;
            if sat_pct != 100 {
                r_ch = (luma + ((r_ch as i32 - luma) * sat_pct) / 100).clamp(0, 255) as u32;
                g_ch = (luma + ((g_ch as i32 - luma) * sat_pct) / 100).clamp(0, 255) as u32;
                b_ch = (luma + ((b_ch as i32 - luma) * sat_pct) / 100).clamp(0, 255) as u32;
            }

            // Luminance-aware adaptive glass tint: gentle adaptive lift over extreme-contrast
            // backdrops while keeping midtones crystal-clear and vibrant.
            let adaptive_delta = if dark {
                if luma > 155 { (luma - 155) / 4 } else { 0 }
            } else if luma < 70 {
                (70 - luma) / 5
            } else {
                0
            };
            let eff_tint_a = (base_tint_a + adaptive_delta).clamp(0, 240) as u32;
            if eff_tint_a > 0 {
                let inv_a = 255 - eff_tint_a;
                r_ch = div255_round(r_ch * inv_a + base_tint_r * eff_tint_a);
                g_ch = div255_round(g_ch * inv_a + base_tint_g * eff_tint_a);
                b_ch = div255_round(b_ch * inv_a + base_tint_b * eff_tint_a);
            }

            // Inner convex bevel caustic glow (total-internal-reflection brightening near rim)
            // plus subtle vertical slab sheen.
            let caustic = if bevel_t > 0.25 && rim_strength > 0.0 {
                let ct = (bevel_t - 0.25) * (1.0 / 0.75);
                let peak = if is_clear {
                    20.0
                } else if is_regular {
                    13.0
                } else {
                    6.0
                };
                let scale_dark = if dark { 0.65 } else { 1.0 };
                (ct * ct * peak * scale_dark * rim_strength) as i32
            } else {
                0
            };
            let lift = sheen + caustic;
            if lift != 0 {
                r_ch = (r_ch as i32 + lift).clamp(0, 255) as u32;
                g_ch = (g_ch as i32 + lift).clamp(0, 255) as u32;
                b_ch = (b_ch as i32 + lift).clamp(0, 255) as u32;
            }

            // Physical dual-corner 45° Fresnel specular rim + razor outer contrast hairline.
            if rim_strength > 0.0 && dist > -rim_w {
                let edge_t = ((rim_w + dist) * inv_rim).clamp(0.0, 1.0);
                let dot1 = (nx * L1X + ny * L1Y).max(0.0);
                let dot2 = (-(nx * L1X + ny * L1Y)).max(0.0);
                // 45° corners have |dot| = 1.0 vs 0.707 on straight edges -> sharp corner catchlights!
                let lobe1 = dot1 * sqrt(dot1);
                let lobe2 = dot2 * dot2;
                let directional = 0.16 + 0.86 * lobe1 + 0.56 * lobe2;
                let spec_a = (rim_strength * edge_t * edge_t * directional * 255.0).clamp(0.0, 255.0) as u32;
                if spec_a > 0 {
                    let inv_s = 255 - spec_a;
                    r_ch = div255_round(r_ch * inv_s + 255 * spec_a);
                    g_ch = div255_round(g_ch * inv_s + 255 * spec_a);
                    b_ch = div255_round(b_ch * inv_s + 255 * spec_a);
                }
                // Crisp outer 1 px cut-glass contrast edge only on non-catchlight sides so the
                // 45° top-left and bottom-right Fresnel specular catchlights stay pure and luminous.
                if dist >= -0.85 && dot1 < 0.55 && dot2 < 0.75 {
                    let hair_a: u32 = if dark { 24 } else { 32 };
                    let inv_h_a = 255 - hair_a;
                    r_ch = div255_round(r_ch * inv_h_a);
                    g_ch = div255_round(g_ch * inv_h_a);
                    b_ch = div255_round(b_ch * inv_h_a);
                }
            }

            if cov >= 0.999 {
                out[row_off + ex] = 0xff00_0000 | (r_ch << 16) | (g_ch << 8) | b_ch;
            } else {
                let a = (cov * 255.0 + 0.5) as u32;
                let pr = div255_round(r_ch * a);
                let pg = div255_round(g_ch * a);
                let pb = div255_round(b_ch * a);
                let glass_px = (a << 24) | (pr << 16) | (pg << 8) | pb;
                if floating_shadow {
                    // Composite AA glass edge over its underlying elevation shadow cleanly.
                    let (sdist, _, _) = rounded_rect_sdf(dx, dy - sh_dy, hw, hh, radii);
                    let d_pos = sdist.max(0.0);
                    let x = d_pos * d_pos * inv_sh_2sig2;
                    let denom = 1.0 + x + 0.48 * x * x;
                    let sa = (sh_peak_a / (denom * denom) + 0.5) as u32;
                    if sa > 0 {
                        let out_a = a + div255_round(sa * (255 - a));
                        out[row_off + ex] = (out_a << 24) | (pr << 16) | (pg << 8) | pb;
                    } else {
                        out[row_off + ex] = glass_px;
                    }
                } else {
                    out[row_off + ex] = glass_px;
                }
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
fn sample_bilinear_ch(buf: &[u32], w: usize, h: usize, x: f32, y: f32, shift: u32) -> u32 {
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

    let c00 = (buf[y0 * w + x0] >> shift) & 0xff;
    let c10 = (buf[y0 * w + x1] >> shift) & 0xff;
    let c01 = (buf[y1 * w + x0] >> shift) & 0xff;
    let c11 = (buf[y1 * w + x1] >> shift) & 0xff;
    let top = (c00 * ix + c10 * fx) >> 8;
    let bot = (c01 * ix + c11 * fx) >> 8;
    (top * iy + bot * fy) >> 8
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
                    let px = if (x / 12) % 2 == 0 { 0xff_f03020 } else { 0xff_1040e0 };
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

    struct WhiteLayer;
    impl Layer for WhiteLayer {
        fn draw(&self, fb: &mut dyn Framebuffer, clip: Rect, _scale: Scale) {
            for y in clip.y..clip.bottom() {
                fb.row_mut(y as u32)[clip.x as usize..clip.right() as usize].fill(0xff_f0f2f6);
            }
        }
    }

    /// Sharp vertical black/white step edges placed to hit both left and right glass bevels.
    struct StepEdgeLayer {
        edge_x: i32,
    }
    impl Layer for StepEdgeLayer {
        fn draw(&self, fb: &mut dyn Framebuffer, clip: Rect, _scale: Scale) {
            for y in clip.y..clip.bottom() {
                let row = fb.row_mut(y as u32);
                for x in clip.x..clip.right() {
                    row[x as usize] = if x < self.edge_x { 0xff_000000 } else { 0xff_ffffff };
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
    fn glass_region_optical_clarity_vibrancy_and_cache() {
        let mut scene = Scene::new(200, 140, 1);
        let win = scene.add_window(1, false);
        scene.set_position(win, 20, 20);
        scene.set_content(
            win,
            Content { width: 160, height: 100, scale: 1, pixels: vec![0; 160 * 100], ..Content::default() },
        );
        // Clear Liquid Glass inset inside the transparent window so shadow + clarity both render.
        scene.set_glass_regions(
            win,
            vec![GlassRegion::preset(Rect::new(16, 12, 128, 72), GlassStyle::Clear, 22, false)],
        );

        let mut fb = MemoryFramebuffer::new(200, 140);
        scene.render_with(&mut fb, Some(&StripesLayer), None);

        // Outside the window: crisp unmodified stripes.
        assert_eq!(fb.pixel(2, 10).unwrap(), 0xf0_3020);
        assert_eq!(fb.pixel(14, 10).unwrap(), 0x10_40e0);

        // Inside Clear Liquid Glass: underlying 12px red vs blue stripes remain vividly
        // distinguishable (NOT washed out into flat milky frost!).
        let red_stripe = fb.pixel(20 + 60, 20 + 48).unwrap(); // x=80 -> 80/12=6 (even -> red)
        let blue_stripe = fb.pixel(20 + 72, 20 + 48).unwrap(); // x=92 -> 92/12=7 (odd -> blue)
        let red_r = (red_stripe >> 16) & 0xff;
        let red_b = red_stripe & 0xff;
        let blue_r = (blue_stripe >> 16) & 0xff;
        let blue_b = blue_stripe & 0xff;
        assert!(
            red_r > red_b + 50 && blue_b > blue_r + 50,
            "Clear Liquid Glass must preserve vivid optical clarity: red={red_stripe:#x} blue={blue_stripe:#x}"
        );

        // Moving cursor over the glass window must NOT re-render the glass cache.
        let renders_after_first = scene.glass_cache_renders();
        assert_eq!(renders_after_first, 1);
        scene.set_cursor(Some((60, 60)));
        scene.render_with(&mut fb, Some(&StripesLayer), None);
        scene.set_cursor(Some((90, 65)));
        scene.render_with(&mut fb, Some(&StripesLayer), None);
        assert_eq!(scene.glass_cache_renders(), renders_after_first, "cursor motion should hit glass cache");
    }

    #[test]
    fn glass_region_snell_refraction_and_chromatic_dispersion() {
        let mut scene = Scene::new(200, 140, 1);
        let win = scene.add_window(1, false);
        scene.set_position(win, 20, 20);
        scene.set_content(
            win,
            Content { width: 160, height: 100, scale: 1, pixels: vec![0; 160 * 100], ..Content::default() },
        );

        let mut no_refr = GlassRegion::preset(Rect::new(0, 0, 160, 100), GlassStyle::Clear, 24, true);
        no_refr.blur_radius = 0;
        no_refr.tint_rgba = [0, 0, 0, 0];
        no_refr.specular_rim = 0;
        no_refr.saturation_pct = 100;
        no_refr.refraction_16ths = 0;

        let mut fb_no = MemoryFramebuffer::new(200, 140);
        scene.set_glass_regions(win, vec![no_refr]);
        scene.render_with(&mut fb_no, Some(&GradientLayer), None);

        let mut with_refr = no_refr;
        with_refr.refraction_16ths = 240; // 15.0 px peak Snell refraction
        let mut fb_yes = MemoryFramebuffer::new(200, 140);
        scene.set_glass_regions(win, vec![with_refr]);
        scene.render_with(&mut fb_yes, Some(&GradientLayer), None);

        // Near left bevel edge (x=21, y=70): strong inward refraction samples further right -> higher red.
        let r_no = (fb_no.pixel(21, 70).unwrap() >> 16) & 0xff;
        let r_yes = (fb_yes.pixel(21, 70).unwrap() >> 16) & 0xff;
        assert!(r_yes >= r_no + 12, "expected strong Snell bevel bend: r_no={r_no}, r_yes={r_yes}");

        // Verify true per-channel RGB chromatic dispersion on a sharp black/white step edge
        // sitting 8px inside the left bevel (`x = 20 + 8 = 28`).
        let mut disp_reg = GlassRegion::preset(Rect::new(0, 0, 160, 100), GlassStyle::Clear, 24, false);
        disp_reg.tint_rgba = [255, 255, 255, 0];
        disp_reg.specular_rim = 0;
        disp_reg.saturation_pct = 100;
        scene.set_glass_regions(win, vec![disp_reg]);

        let mut fb_disp = MemoryFramebuffer::new(200, 140);
        scene.render_with(&mut fb_disp, Some(&StepEdgeLayer { edge_x: 34 }), None);

        // Scan across the left bevel (`x = 21..36`, `y = 70`) for genuine R != B chromatic separation
        // on an otherwise pure grayscale (R == G == B) black/white backdrop!
        let max_rb_diff = (21..36)
            .map(|x| {
                let px = fb_disp.pixel(x, 70).unwrap();
                let r = (px >> 16) & 0xff;
                let b = px & 0xff;
                r.abs_diff(b)
            })
            .max()
            .unwrap_or(0);
        assert!(
            max_rb_diff >= 12,
            "expected physical RGB chromatic dispersion at bevel over B/W step, max |R-B|={max_rb_diff}"
        );
    }

    #[test]
    fn glass_region_dual_corner_fresnel_rim_and_floating_shadow() {
        let mut scene = Scene::new(200, 160, 1);
        let win = scene.add_window(1, false);
        scene.set_position(win, 10, 10);
        scene.set_content(
            win,
            Content { width: 180, height: 140, scale: 1, pixels: vec![0; 180 * 140], ..Content::default() },
        );

        // Floating glass card inset at (24, 24, 120, 80, r=24) inside transparent window.
        let mut reg = GlassRegion::preset(Rect::new(24, 24, 120, 80), GlassStyle::Regular, 24, true);
        reg.blur_radius = 0;
        reg.refraction_16ths = 0;
        reg.tint_rgba = [20, 24, 34, 150];
        reg.specular_rim = 240;
        scene.set_glass_regions(win, vec![reg]);

        let mut fb_dark = MemoryFramebuffer::new(200, 160);
        scene.render_with(&mut fb_dark, None, None);

        // Top-left 45-degree corner arc pixel vs straight top edge vs interior:
        // Card spans (34..154, 34..114), radius 24 -> TL arc center (58, 58), 45° rim at (41, 41);
        // BR arc center (130, 90), 45° rim at (146, 106).
        let tl_corner = luma(fb_dark.pixel(41, 41).unwrap());
        let top_mid = luma(fb_dark.pixel(94, 34).unwrap());
        let interior = luma(fb_dark.pixel(94, 74).unwrap());
        let br_corner = luma(fb_dark.pixel(146, 106).unwrap());
        assert!(
            tl_corner > top_mid && top_mid > interior + 20,
            "45° TL Fresnel corner should peak above straight edge & interior: tl={tl_corner} top={top_mid} int={interior}"
        );
        assert!(
            br_corner > interior + 20,
            "45° BR bounce Fresnel catchlight should gleam above interior: br={br_corner} int={interior}"
        );

        // Now render over bright uniform white background to verify floating elevation drop shadow
        // outside the bottom edge of the floating glass card (`y = 10 + 24 + 80 = 114`).
        scene.damage_all();
        let mut fb_light = MemoryFramebuffer::new(200, 160);
        scene.render_with(&mut fb_light, Some(&WhiteLayer), None);
        let far_bg = luma(fb_light.pixel(94, 145).unwrap());
        let below_card = luma(fb_light.pixel(94, 118).unwrap());
        assert!(
            below_card + 10 < far_bg,
            "floating glass capsule should cast a soft drop shadow below bottom edge: below={below_card}, bg={far_bg}"
        );
    }
}
