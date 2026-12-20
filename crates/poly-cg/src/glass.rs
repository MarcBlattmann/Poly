//! Host-testable Liquid Glass materials engine (`NSVisualEffectView` /
//! `NSGlassEffectView` backdrop sampling, separable 3-pass box blur, rounded
//! capsule SDF masking, edge-weighted lens refraction, vibrancy tinting, and
//! Fresnel specular rim highlight).
//!
//! Operates on tightly packed premultiplied BGRA8 buffers
//! (`u32::from_le_bytes([b, g, r, a])`), matching [`crate::ca_layer`] and
//! `poly-appkit`.

use crate::color::{Rgba, ceil_f64, clamp01, floor_f64, to_u8};
use crate::geom::Rect;
use alloc::vec;
use alloc::vec::Vec;
use poly_libm::roots;

/// Named Liquid Glass material presets matching macOS vibrancy / glass styles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GlassVariant {
    /// Standard translucent frosted glass surface.
    #[default]
    Regular,
    /// High-transparency clear glass with crisp specular rim and stronger lens bend.
    Clear,
    /// Subtle, deeper-blur sidebar backing material.
    Sidebar,
    /// Compact high-contrast HUD / overlay capsule material.
    Hud,
    /// Elevated popover / menu glass surface.
    Popover,
}

/// Complete material parameters driving [`apply_liquid_glass`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassMaterial {
    pub variant: GlassVariant,
    pub dark: bool,
    /// Box-blur radius in pixels (3 separable passes approximate a Gaussian blur).
    pub blur_radius: usize,
    /// Peak refraction displacement in pixels along the rounded-rect edge normal.
    pub refraction_strength: f64,
    /// Rounded-rectangle / capsule corner radius in pixels.
    pub corner_radius: f64,
    /// Straight (non-premultiplied) sRGB tint colour blended over the blurred backdrop.
    pub tint_rgba: Rgba,
    /// Intensity of the top-left Fresnel specular rim highlight (`0.0..=1.0`).
    pub rim_opacity: f64,
    /// Vibrancy saturation multiplier applied to the sampled backdrop (`1.0` = neutral).
    pub saturation: f64,
}

impl Default for GlassMaterial {
    fn default() -> Self {
        Self::regular(false)
    }
}

impl GlassMaterial {
    /// Build the default parameters for `variant` in light (`dark = false`) or
    /// dark (`dark = true`) appearance.
    pub fn from_variant(variant: GlassVariant, dark: bool) -> Self {
        match (variant, dark) {
            (GlassVariant::Regular, false) => Self {
                variant,
                dark,
                blur_radius: 10,
                refraction_strength: 3.0,
                corner_radius: 12.0,
                tint_rgba: Rgba::new(0.96, 0.97, 0.99, 0.34),
                rim_opacity: 0.55,
                saturation: 1.22,
            },
            (GlassVariant::Regular, true) => Self {
                variant,
                dark,
                blur_radius: 10,
                refraction_strength: 3.0,
                corner_radius: 12.0,
                tint_rgba: Rgba::new(0.11, 0.12, 0.15, 0.42),
                rim_opacity: 0.38,
                saturation: 1.18,
            },
            (GlassVariant::Clear, false) => Self {
                variant,
                dark,
                blur_radius: 4,
                refraction_strength: 5.0,
                corner_radius: 16.0,
                tint_rgba: Rgba::new(0.98, 0.99, 1.0, 0.14),
                rim_opacity: 0.72,
                saturation: 1.15,
            },
            (GlassVariant::Clear, true) => Self {
                variant,
                dark,
                blur_radius: 4,
                refraction_strength: 5.0,
                corner_radius: 16.0,
                tint_rgba: Rgba::new(0.09, 0.10, 0.12, 0.18),
                rim_opacity: 0.52,
                saturation: 1.12,
            },
            (GlassVariant::Sidebar, false) => Self {
                variant,
                dark,
                blur_radius: 14,
                refraction_strength: 1.5,
                corner_radius: 10.0,
                tint_rgba: Rgba::new(0.94, 0.95, 0.97, 0.46),
                rim_opacity: 0.42,
                saturation: 1.28,
            },
            (GlassVariant::Sidebar, true) => Self {
                variant,
                dark,
                blur_radius: 14,
                refraction_strength: 1.5,
                corner_radius: 10.0,
                tint_rgba: Rgba::new(0.10, 0.11, 0.13, 0.54),
                rim_opacity: 0.28,
                saturation: 1.24,
            },
            (GlassVariant::Hud, false) => Self {
                variant,
                dark,
                blur_radius: 12,
                refraction_strength: 3.5,
                corner_radius: 18.0,
                tint_rgba: Rgba::new(0.95, 0.96, 0.98, 0.52),
                rim_opacity: 0.65,
                saturation: 1.32,
            },
            (GlassVariant::Hud, true) => Self {
                variant,
                dark,
                blur_radius: 12,
                refraction_strength: 3.5,
                corner_radius: 18.0,
                tint_rgba: Rgba::new(0.08, 0.09, 0.11, 0.62),
                rim_opacity: 0.48,
                saturation: 1.28,
            },
            (GlassVariant::Popover, false) => Self {
                variant,
                dark,
                blur_radius: 12,
                refraction_strength: 2.5,
                corner_radius: 12.0,
                tint_rgba: Rgba::new(0.97, 0.98, 1.0, 0.48),
                rim_opacity: 0.60,
                saturation: 1.25,
            },
            (GlassVariant::Popover, true) => Self {
                variant,
                dark,
                blur_radius: 12,
                refraction_strength: 2.5,
                corner_radius: 12.0,
                tint_rgba: Rgba::new(0.12, 0.13, 0.16, 0.56),
                rim_opacity: 0.44,
                saturation: 1.22,
            },
        }
    }

    pub fn regular(dark: bool) -> Self {
        Self::from_variant(GlassVariant::Regular, dark)
    }

    pub fn clear(dark: bool) -> Self {
        Self::from_variant(GlassVariant::Clear, dark)
    }

    pub fn sidebar(dark: bool) -> Self {
        Self::from_variant(GlassVariant::Sidebar, dark)
    }

    pub fn hud(dark: bool) -> Self {
        Self::from_variant(GlassVariant::Hud, dark)
    }

    pub fn popover(dark: bool) -> Self {
        Self::from_variant(GlassVariant::Popover, dark)
    }

    pub fn with_blur_radius(mut self, radius: usize) -> Self {
        self.blur_radius = radius;
        self
    }

    pub fn with_refraction_strength(mut self, strength: f64) -> Self {
        self.refraction_strength = strength.max(0.0);
        self
    }

    pub fn with_corner_radius(mut self, radius: f64) -> Self {
        self.corner_radius = radius.max(0.0);
        self
    }

    pub fn with_tint(mut self, tint_rgba: Rgba) -> Self {
        self.tint_rgba = tint_rgba;
        self
    }

    pub fn with_rim_opacity(mut self, rim_opacity: f64) -> Self {
        self.rim_opacity = clamp01(rim_opacity);
        self
    }

    pub fn with_saturation(mut self, saturation: f64) -> Self {
        self.saturation = saturation.max(0.0);
        self
    }
}

/// Signed distance from point `(cx, cy)` to a rounded rectangle (`< 0` inside,
/// `0` on the boundary, `> 0` outside).
///
/// Setting `corner_radius >= 0.5 * min(width, height)` yields an exact capsule
/// (stadium) SDF.
#[inline]
pub fn rounded_rect_sdf(cx: f64, cy: f64, rect: Rect, corner_radius: f64) -> f64 {
    let hw = rect.size.width * 0.5;
    let hh = rect.size.height * 0.5;
    let r = corner_radius.clamp(0.0, hw.min(hh));
    let mid_x = rect.origin.x + hw;
    let mid_y = rect.origin.y + hh;
    let qx = (cx - mid_x).abs() - (hw - r);
    let qy = (cy - mid_y).abs() - (hh - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    roots::sqrt(ox * ox + oy * oy) + qx.max(qy).min(0.0) - r
}

/// Smooth outward unit normal `(nx, ny)` of [`rounded_rect_sdf`] at `(cx, cy)`.
#[inline]
pub fn rounded_rect_normal(cx: f64, cy: f64, rect: Rect, corner_radius: f64) -> (f64, f64) {
    let eps = 0.5;
    let dx = rounded_rect_sdf(cx + eps, cy, rect, corner_radius) - rounded_rect_sdf(cx - eps, cy, rect, corner_radius);
    let dy = rounded_rect_sdf(cx, cy + eps, rect, corner_radius) - rounded_rect_sdf(cx, cy - eps, rect, corner_radius);
    let len = roots::sqrt(dx * dx + dy * dy);
    if len <= 1e-9 { (0.0, 0.0) } else { (dx / len, dy / len) }
}

/// Perform a separable 3-pass box blur over a tightly packed premultiplied
/// BGRA8 buffer using sliding-window sums in `O(width * height)` time
/// independent of `radius`.
pub fn separable_box_blur_bgra8(src: &[u32], width: usize, height: usize, radius: usize) -> Vec<u32> {
    let Some(len) = width.checked_mul(height) else {
        return Vec::new();
    };
    if len == 0 || src.len() < len {
        return Vec::new();
    }
    if radius == 0 || (width == 1 && height == 1) {
        return src[..len].to_vec();
    }

    let mut cur = src[..len].to_vec();
    let mut tmp = vec![0u32; len];

    for _ in 0..3 {
        box_blur_horizontal(&cur, &mut tmp, width, height, radius);
        box_blur_vertical(&tmp, &mut cur, width, height, radius);
    }
    cur
}

fn box_blur_horizontal(src: &[u32], dst: &mut [u32], width: usize, height: usize, radius: usize) {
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

fn box_blur_vertical(src: &[u32], dst: &mut [u32], width: usize, height: usize, radius: usize) {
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

/// Composite a Liquid Glass surface occupying `rect` over `out`, sampling and
/// blurring `backdrop` in a tight region of interest around `rect`.
///
/// Pixels outside the rounded-rectangle SDF mask in `out` are left untouched,
/// allowing callers to initialize `out` from `backdrop` or layer multiple glass
/// regions cleanly. Both buffers are tightly packed premultiplied BGRA8
/// (`width * height` elements).
pub fn apply_liquid_glass(
    backdrop: &[u32],
    width: usize,
    height: usize,
    rect: Rect,
    material: &GlassMaterial,
    out: &mut [u32],
) {
    let Some(len) = width.checked_mul(height) else {
        return;
    };
    if len == 0 || backdrop.len() < len || out.len() < len {
        return;
    }
    let fb_bounds = Rect::new(0.0, 0.0, width as f64, height as f64);
    let draw = rect.intersection(fb_bounds);
    if draw.is_null() || draw.is_empty() || rect.size.width <= 0.0 || rect.size.height <= 0.0 {
        return;
    }

    let x0 = (floor_f64(draw.origin.x).max(0.0) as usize).min(width);
    let y0 = (floor_f64(draw.origin.y).max(0.0) as usize).min(height);
    let x1 = (ceil_f64(draw.origin.x + draw.size.width).max(0.0) as usize).min(width);
    let y1 = (ceil_f64(draw.origin.y + draw.size.height).max(0.0) as usize).min(height);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    // Expand blur ROI enough for accurate edge-clamped 3-pass blur and refraction sampling.
    let refr_pad = ceil_f64(material.refraction_strength.max(0.0)) as usize;
    let margin = material.blur_radius.saturating_mul(3).saturating_add(refr_pad).saturating_add(2);
    let roi_x0 = x0.saturating_sub(margin);
    let roi_y0 = y0.saturating_sub(margin);
    let roi_x1 = x1.saturating_add(margin).min(width);
    let roi_y1 = y1.saturating_add(margin).min(height);
    let roi_w = roi_x1 - roi_x0;
    let roi_h = roi_y1 - roi_y0;

    let mut roi_buf = Vec::with_capacity(roi_w * roi_h);
    for y in roi_y0..roi_y1 {
        let start = y * width + roi_x0;
        roi_buf.extend_from_slice(&backdrop[start..start + roi_w]);
    }
    let blurred = separable_box_blur_bgra8(&roi_buf, roi_w, roi_h, material.blur_radius);
    if blurred.len() < roi_w * roi_h {
        return;
    }

    let min_dim = rect.size.width.min(rect.size.height);
    let bevel_width = (material.corner_radius.max(8.0) * 0.65).clamp(2.0, (min_dim * 0.45).max(2.0));
    let rim_width = (min_dim * 0.08).clamp(1.5, 2.5);
    let tint_premul = material.tint_rgba.clamp01().premultiply();
    let refr_strength = material.refraction_strength.max(0.0);
    let rim_opacity = clamp01(material.rim_opacity);
    let sat = material.saturation.max(0.0);
    // Unit light vector pointing toward the top-left corner.
    let lx = -core::f64::consts::FRAC_1_SQRT_2;
    let ly = -core::f64::consts::FRAC_1_SQRT_2;

    for py in y0..y1 {
        let cy = py as f64 + 0.5;
        let row_off = py * width;
        for px in x0..x1 {
            let cx = px as f64 + 0.5;
            let dist = rounded_rect_sdf(cx, cy, rect, material.corner_radius);
            let coverage = clamp01(0.5 - dist);
            if coverage <= 0.0 {
                continue;
            }

            let (nx, ny) = rounded_rect_normal(cx, cy, rect, material.corner_radius);

            // Edge-weighted lens refraction displacing samples inward near the curved perimeter.
            let bevel_t = clamp01(1.0 + dist / bevel_width);
            let disp = bevel_t * bevel_t * refr_strength;
            let sx = (cx - nx * disp) - roi_x0 as f64 - 0.5;
            let sy = (cy - ny * disp) - roi_y0 as f64 - 0.5;
            let mut glass = sample_bilinear_bgra8(&blurred, roi_w, roi_h, sx, sy);

            // Subtle vibrancy saturation adjustment on straight RGB.
            if (sat - 1.0).abs() > 1e-4 && glass.a > 1e-6 {
                let r = glass.r / glass.a;
                let g = glass.g / glass.a;
                let b = glass.b / glass.a;
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                glass.r = clamp01(luma + (r - luma) * sat) * glass.a;
                glass.g = clamp01(luma + (g - luma) * sat) * glass.a;
                glass.b = clamp01(luma + (b - luma) * sat) * glass.a;
            }

            // Porter-Duff source-over tint blend.
            glass = over_premul(tint_premul, glass);

            // Top-left Fresnel specular rim highlight with subtle bounce on opposite rim.
            if rim_opacity > 0.0 {
                let edge_t = clamp01(1.0 + dist / rim_width);
                if edge_t > 0.0 {
                    let ndotl = (nx * lx + ny * ly).max(0.0);
                    let grazing = edge_t * edge_t;
                    let rim_alpha = clamp01(rim_opacity * grazing * (0.18 + 0.82 * ndotl));
                    let spec = Rgba::new(rim_alpha, rim_alpha, rim_alpha, rim_alpha);
                    glass = over_premul(spec, glass);
                }
            }

            let dst = unpack_bgra8(out[row_off + px]);
            let blended = over_premul(glass.scale(coverage), dst);
            out[row_off + px] = pack_bgra8(blended);
        }
    }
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
fn unpack_bgra8(px: u32) -> Rgba {
    let [b, g, r, a] = px.to_le_bytes();
    Rgba::new(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0, f64::from(a) / 255.0)
}

#[inline]
fn pack_bgra8(c: Rgba) -> u32 {
    u32::from_le_bytes([to_u8(c.b), to_u8(c.g), to_u8(c.r), to_u8(c.a)])
}

#[inline]
fn over_premul(src: Rgba, dst: Rgba) -> Rgba {
    let sa = clamp01(src.a);
    let inv = 1.0 - sa;
    Rgba::new(src.r + dst.r * inv, src.g + dst.g * inv, src.b + dst.b * inv, sa + clamp01(dst.a) * inv)
}

fn sample_bilinear_bgra8(buf: &[u32], width: usize, height: usize, sx: f64, sy: f64) -> Rgba {
    let x = sx.clamp(0.0, (width.saturating_sub(1)) as f64);
    let y = sy.clamp(0.0, (height.saturating_sub(1)) as f64);
    let x0 = floor_f64(x) as usize;
    let y0 = floor_f64(y) as usize;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let fx = x - x0 as f64;
    let fy = y - y0 as f64;

    let c00 = unpack_bgra8(buf[y0 * width + x0]);
    let c10 = unpack_bgra8(buf[y0 * width + x1]);
    let c01 = unpack_bgra8(buf[y1 * width + x0]);
    let c11 = unpack_bgra8(buf[y1 * width + x1]);

    let top = lerp_rgba(c00, c10, fx);
    let bot = lerp_rgba(c01, c11, fx);
    lerp_rgba(top, bot, fy)
}

#[inline]
fn lerp_rgba(a: Rgba, b: Rgba, t: f64) -> Rgba {
    let inv = 1.0 - t;
    Rgba::new(a.r * inv + b.r * t, a.g * inv + b.g * t, a.b * inv + b.b * t, a.a * inv + b.a * t)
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

    fn luma(px: u32) -> f64 {
        let (r, g, b, _) = ch(px);
        0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)
    }

    #[test]
    fn separable_box_blur_preserves_solid_and_smooths_impulse() {
        let w = 24;
        let h = 24;
        let solid = vec![bgra(42, 137, 211, 255); w * h];
        let blurred_solid = separable_box_blur_bgra8(&solid, w, h, 5);
        assert!(blurred_solid.iter().all(|&p| p == bgra(42, 137, 211, 255)));

        let mut impulse = vec![bgra(0, 0, 0, 255); w * h];
        impulse[12 * w + 12] = bgra(255, 255, 255, 255);
        let blurred = separable_box_blur_bgra8(&impulse, w, h, 3);
        let center = ch(blurred[12 * w + 12]).0;
        let near = ch(blurred[12 * w + 13]).0;
        let far = ch(blurred[12 * w + 18]).0;
        assert!(center > 0 && center < 255, "center should spread energy: {center}");
        assert!(near > 0 && near <= center, "neighbor should receive energy: near={near}, center={center}");
        assert!(far < near, "distant pixel should be darker: far={far}, near={near}");
    }

    #[test]
    fn rounded_rect_sdf_and_normal_match_capsule_geometry() {
        let rect = Rect::new(10.0, 10.0, 40.0, 20.0);
        // Capsule: corner_radius = 10.0 (half height).
        assert!(rounded_rect_sdf(30.0, 20.0, rect, 10.0) < -9.0);
        assert!(rounded_rect_sdf(10.0, 10.0, rect, 10.0) > 0.0);
        let (nx, ny) = rounded_rect_normal(10.0, 20.0, rect, 10.0);
        assert!(nx < -0.9 && ny.abs() < 0.1, "left edge normal=({nx}, {ny})");
        let (nx_tr, ny_tr) = rounded_rect_normal(48.0, 12.0, rect, 10.0);
        assert!(nx_tr > 0.5 && ny_tr < -0.5, "top-right normal=({nx_tr}, {ny_tr})");
    }

    #[test]
    fn liquid_glass_blurs_backdrop_and_masks_rounded_corners() {
        let w = 64;
        let h = 64;
        // High-contrast vertical stripes behind the glass.
        let mut backdrop = vec![0u32; w * h];
        for y in 0..h {
            for x in 0..w {
                backdrop[y * w + x] = if (x / 2) % 2 == 0 { bgra(240, 240, 240, 255) } else { bgra(20, 20, 20, 255) };
            }
        }
        let mut out = backdrop.clone();
        let rect = Rect::new(8.0, 8.0, 48.0, 48.0);
        let mat = GlassMaterial::regular(false)
            .with_blur_radius(6)
            .with_refraction_strength(0.0)
            .with_corner_radius(16.0)
            .with_tint(Rgba::TRANSPARENT)
            .with_rim_opacity(0.0)
            .with_saturation(1.0);
        apply_liquid_glass(&backdrop, w, h, rect, &mat, &mut out);

        // Outside the rounded corner (8, 8) remains untouched from backdrop.
        assert_eq!(out[8 * w + 8], backdrop[8 * w + 8]);
        assert_eq!(out[0], backdrop[0]);

        // Inside glass center, stripe contrast is strongly reduced compared to backdrop.
        let bg_diff = (luma(backdrop[32 * w + 32]) - luma(backdrop[32 * w + 34])).abs();
        let glass_diff = (luma(out[32 * w + 32]) - luma(out[32 * w + 34])).abs();
        assert!(glass_diff < bg_diff * 0.25, "expected blur smoothing: bg_diff={bg_diff}, glass_diff={glass_diff}");
    }

    #[test]
    fn liquid_glass_edge_refraction_displaces_samples() {
        let w = 64;
        let h = 64;
        // Horizontal color split at x = 32? Better: gradient in X with sharp edge at x = 10
        // so inward displacement along left edge samples significantly different red/blue.
        let mut backdrop = vec![0u32; w * h];
        for y in 0..h {
            for x in 0..w {
                let r = ((x * 255) / (w - 1)) as u8;
                let b = 255 - r;
                backdrop[y * w + x] = bgra(r, 40, b, 255);
            }
        }
        let rect = Rect::new(8.0, 8.0, 48.0, 48.0);
        let base = GlassMaterial::clear(false)
            .with_blur_radius(0)
            .with_corner_radius(12.0)
            .with_tint(Rgba::TRANSPARENT)
            .with_rim_opacity(0.0)
            .with_saturation(1.0);

        let mut no_refr = backdrop.clone();
        apply_liquid_glass(&backdrop, w, h, rect, &base.with_refraction_strength(0.0), &mut no_refr);

        let mut with_refr = backdrop.clone();
        apply_liquid_glass(&backdrop, w, h, rect, &base.with_refraction_strength(8.0), &mut with_refr);

        // Near the left edge (px=9, py=32), outward normal is (-1, 0), so inward displacement
        // samples further right (+x), increasing red.
        let r_no = ch(no_refr[32 * w + 9]).0;
        let r_yes = ch(with_refr[32 * w + 9]).0;
        assert!(r_yes > r_no + 15, "expected inward refraction shift: r_no={r_no}, r_yes={r_yes}");

        // Deep interior (px=32, py=32) has zero refraction displacement.
        assert_eq!(with_refr[32 * w + 32], no_refr[32 * w + 32]);
    }

    #[test]
    fn liquid_glass_fresnel_rim_highlights_top_left_stronger_than_bottom_right() {
        let w = 48;
        let h = 48;
        let backdrop = vec![bgra(40, 45, 55, 255); w * h];
        let rect = Rect::new(8.0, 8.0, 32.0, 32.0);
        let mat = GlassMaterial::clear(true)
            .with_blur_radius(0)
            .with_refraction_strength(0.0)
            .with_corner_radius(8.0)
            .with_tint(Rgba::TRANSPARENT)
            .with_rim_opacity(0.8)
            .with_saturation(1.0);
        let mut out = backdrop.clone();
        apply_liquid_glass(&backdrop, w, h, rect, &mat, &mut out);

        let top_left = luma(out[8 * w + 24]); // top edge
        let bottom_right = luma(out[39 * w + 24]); // bottom edge
        let interior = luma(out[24 * w + 24]);
        assert!(top_left > interior + 40.0, "expected bright top rim: top={top_left}, interior={interior}");
        assert!(top_left > bottom_right + 20.0, "top-left should beat bottom rim: top={top_left}, bot={bottom_right}");
    }

    #[test]
    fn liquid_glass_light_vs_dark_tinting_differs_in_luminance() {
        let w = 40;
        let h = 40;
        let backdrop = vec![bgra(120, 128, 136, 255); w * h];
        let rect = Rect::new(4.0, 4.0, 32.0, 32.0);

        let mut light_out = backdrop.clone();
        apply_liquid_glass(&backdrop, w, h, rect, &GlassMaterial::regular(false), &mut light_out);

        let mut dark_out = backdrop.clone();
        apply_liquid_glass(&backdrop, w, h, rect, &GlassMaterial::regular(true), &mut dark_out);

        let l_light = luma(light_out[20 * w + 20]);
        let l_dark = luma(dark_out[20 * w + 20]);
        let l_bg = luma(backdrop[20 * w + 20]);
        assert!(l_light > l_bg + 20.0, "light glass should brighten backdrop: {l_light} vs {l_bg}");
        assert!(l_dark < l_bg - 20.0, "dark glass should darken backdrop: {l_dark} vs {l_bg}");
    }
}
