//! Layer-backed `NSWindow` / `NSView` / `NSMenu` / control software frame
//! renderer built on `poly_cg::ca_layer::LayerTree` and `poly_ct` (`CtFont` /
//! `CtLine` / `CtRun`).
//!
//! Renders an `NSWindow`'s content area into a premultiplied BGRA8
//! [`BackingStore`] ready to commit over [`WindowServerBridge::commit_frame`]:
//! - Window background resolved for light or dark Aqua appearance.
//! - Per-window `NSMenu` menu bar strip pinned along the top edge of the
//!   content area under Poly's neutral title bar (ADR 0107), with real
//!   `poly-ct` measured & rasterized menu titles.
//! - Layer-backed `NSView` hierarchy from [`ViewTree`] (preserving hidden,
//!   alpha, `clips_to_bounds`, `corner_radius`, and AppKit bottom-left →
//!   top-down coordinate mapping).
//! - Core controls: `NSButton` (push/rounded/checkbox/radio), `NSTextField`
//!   (editable box or label, with placeholder fallback), `NSBox` (titled box or
//!   separator), and `NSScrollView` (clipped viewport with scrollbars).

use crate::color::{Color, ColorSpace, SystemColor};
use crate::event::Menu;
use crate::geometry::Rect;
use crate::math;
use crate::view::{
    BorderType, BoxType, BoxView, Button, ControlStateValue, GlassEffectView, ScrollView, TextAlignment, TextField,
    ViewId, ViewTree, VisualEffectView,
};
use crate::window::Window;
use crate::window_server::{BackingStore, DamageRect, PixelFormat};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use poly_cg::ca_layer::LayerTree;
use poly_cg::color::{clamp01, to_u8};
use poly_cg::glass::{GlassMaterial, apply_liquid_glass};
use poly_cg::{Image, Rect as CgRect, Rgba};
use poly_ct::{CtFont, CtLine};

/// Height in points of the in-window `NSMenu` bar strip rendered under Poly's
/// neutral window title bar (ADR 0107).
pub const IN_WINDOW_MENU_BAR_HEIGHT: f64 = 24.0;

/// Desktop or behind-window premultiplied BGRA8 backdrop sampled by
/// [`ControlKind::VisualEffect`] and [`ControlKind::GlassEffect`] views.
#[derive(Clone, Copy, Debug)]
pub struct GlassBackdrop<'a> {
    pub pixels: &'a [u32],
    pub width: usize,
    pub height: usize,
    /// Origin of the window content area inside `pixels` (in backing pixels).
    pub window_origin: (i32, i32),
}

impl<'a> GlassBackdrop<'a> {
    pub const fn new(pixels: &'a [u32], width: usize, height: usize) -> Self {
        Self { pixels, width, height, window_origin: (0, 0) }
    }

    pub const fn with_window_origin(mut self, x: i32, y: i32) -> Self {
        self.window_origin = (x, y);
        self
    }
}

/// Core control payload attached to a [`ViewId`] for frame rendering.
#[derive(Clone, Debug)]
pub enum ControlKind<'a> {
    Button(&'a Button),
    TextField(&'a TextField),
    Box(&'a BoxView),
    ScrollView(&'a ScrollView),
    Image(&'a Image),
    VisualEffect(&'a VisualEffectView),
    GlassEffect(&'a GlassEffectView),
}

/// Complete render description for one `NSWindow` content frame.
#[derive(Clone, Debug)]
pub struct WindowRenderScene<'a> {
    pub views: &'a ViewTree,
    pub root_view: Option<ViewId>,
    pub menu_bar: Option<&'a Menu>,
    pub controls: &'a [(ViewId, ControlKind<'a>)],
    pub font: Option<&'a CtFont>,
    pub dark: bool,
    pub backdrop: Option<GlassBackdrop<'a>>,
}

impl<'a> WindowRenderScene<'a> {
    pub fn new(views: &'a ViewTree, root_view: Option<ViewId>) -> Self {
        Self { views, root_view, menu_bar: None, controls: &[], font: None, dark: false, backdrop: None }
    }

    pub fn with_menu_bar(mut self, menu: &'a Menu) -> Self {
        self.menu_bar = Some(menu);
        self
    }

    pub fn with_controls(mut self, controls: &'a [(ViewId, ControlKind<'a>)]) -> Self {
        self.controls = controls;
        self
    }

    pub fn with_font(mut self, font: &'a CtFont) -> Self {
        self.font = Some(font);
        self
    }

    pub fn with_dark(mut self, dark: bool) -> Self {
        self.dark = dark;
        self
    }

    pub fn with_backdrop(mut self, backdrop: GlassBackdrop<'a>) -> Self {
        self.backdrop = Some(backdrop);
        self
    }

    fn control_for(&self, id: ViewId) -> Option<&ControlKind<'a>> {
        self.controls.iter().rev().find(|(vid, _)| *vid == id).map(|(_, kind)| kind)
    }
}

/// Output of [`render_window_frame`]: premultiplied BGRA8 [`BackingStore`]
/// plus diagnostics useful for damage tracking and tests.
#[derive(Clone, Debug)]
pub struct RenderedFrame {
    pub backing: BackingStore,
    pub damage: DamageRect,
    pub layer_count: usize,
    pub text_pixels_painted: usize,
    pub menu_titles: Vec<String>,
}

/// Collect visible, non-separator top-level titles from an `NSMenu` bar.
pub fn menu_bar_titles(menu: &Menu) -> Vec<String> {
    menu.items.iter().filter(|i| !i.hidden && !i.is_separator && !i.title.is_empty()).map(|i| i.title.clone()).collect()
}

/// Convert an AppKit [`Color`] into a straight sRGB [`poly_cg::Rgba`].
pub fn color_to_cg(color: Color, dark: bool) -> Rgba {
    let srgb = color.using_color_space(ColorSpace::SRGB, dark);
    match srgb {
        Color::Rgba { r, g, b, a, .. } => Rgba::new(clamp01(r), clamp01(g), clamp01(b), clamp01(a)),
        Color::Gray { white, a } => {
            let w = clamp01(white);
            Rgba::new(w, w, w, clamp01(a))
        }
        Color::Catalog(sys) => {
            let (r, g, b, a) = sys.resolve_rgba8(dark);
            Rgba::new(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0, f64::from(a) / 255.0)
        }
    }
}

/// Render `window` and `scene` through [`poly_cg::ca_layer::LayerTree`] and
/// [`poly_ct`] into a premultiplied BGRA8 [`BackingStore`].
pub fn render_window_frame(window: &Window, scene: &WindowRenderScene<'_>) -> Option<RenderedFrame> {
    let content = window.content_rect_for_frame_rect(window.frame);
    let scale = if window.backing_scale_factor().is_finite() && window.backing_scale_factor() > 0.0 {
        window.backing_scale_factor()
    } else {
        1.0
    };
    let content_w = math::max(0.0, content.size.width);
    let content_h = math::max(0.0, content.size.height);
    let px_w = math::ceil(content_w * scale) as usize;
    let px_h = math::ceil(content_h * scale) as usize;
    if px_w == 0 || px_h == 0 {
        return None;
    }
    let mut backing = BackingStore::new(px_w as u32, px_h as u32, PixelFormat::Bgra8888)?;

    let mut tree = LayerTree::new();
    let mut layer_count = 0usize;
    let mut text_pixels_painted = 0usize;

    // 1. Window background layer.
    let win_layer = tree.create_layer();
    layer_count += 1;
    tree.set_frame(win_layer, CgRect::new(0.0, 0.0, content_w, content_h));
    tree.set_contents_scale(win_layer, scale);
    let win_bg = if window.opaque {
        color_to_cg(Color::catalog(SystemColor::WindowBackground), scene.dark)
    } else {
        let mut c = color_to_cg(Color::catalog(SystemColor::WindowBackground), scene.dark);
        c.a = clamp01(window.alpha_value);
        c
    };
    tree.set_background_color(win_layer, Some(win_bg));
    tree.set_opacity(win_layer, clamp01(window.alpha_value) as f32);
    tree.set_masks_to_bounds(win_layer, true);

    // 2. View hierarchy (root + recursive subviews) mapped into `LayerTree`.
    if let Some(root_id) = scene.root_view {
        build_view_layer(
            &mut tree,
            win_layer,
            scene.views,
            root_id,
            None,
            (0.0, 0.0),
            scene,
            win_bg,
            scale,
            content_h,
            &mut layer_count,
            &mut text_pixels_painted,
        );
    }

    // 3. In-window NSMenu bar strip under Poly's neutral title bar (ADR 0107).
    let menu_titles = scene.menu_bar.map(menu_bar_titles).unwrap_or_default();
    if !menu_titles.is_empty() {
        let bar_h = math::min(IN_WINDOW_MENU_BAR_HEIGHT, content_h);
        if let Some((menu_img, painted)) =
            render_menu_bar_image(&menu_titles, content_w, bar_h, scale, scene.font, scene.dark)
        {
            let menu_layer = tree.create_layer();
            layer_count += 1;
            tree.set_frame(menu_layer, CgRect::new(0.0, 0.0, content_w, bar_h));
            tree.set_contents_scale(menu_layer, scale);
            tree.set_z_position(menu_layer, 1000.0);
            tree.set_contents_image(menu_layer, menu_img);
            tree.add_sublayer(win_layer, menu_layer);
            text_pixels_painted += painted;
        }
    }

    // 4. Composite `LayerTree` into premultiplied BGRA8 pixels.
    let mut pixels = vec![0u32; px_w * px_h];
    tree.composite_into_scaled(&mut pixels, px_w, px_h, None, scale);
    for (dst, &px) in backing.pixels.chunks_exact_mut(4).zip(pixels.iter()) {
        dst.copy_from_slice(&px.to_le_bytes());
    }

    let damage = DamageRect::full(px_w as u32, px_h as u32);
    Some(RenderedFrame { backing, damage, layer_count, text_pixels_painted, menu_titles })
}

#[allow(clippy::too_many_arguments)]
fn build_view_layer(
    tree: &mut LayerTree,
    parent_layer: poly_cg::ca_layer::LayerId,
    views: &ViewTree,
    view_id: ViewId,
    parent_view: Option<(bool, Rect)>,
    parent_abs_pt: (f64, f64),
    scene: &WindowRenderScene<'_>,
    win_bg: Rgba,
    scale: f64,
    root_content_h: f64,
    layer_count: &mut usize,
    text_pixels_painted: &mut usize,
) {
    let Some(view) = views.get(view_id) else { return };
    if view.hidden {
        return;
    }

    let (x, y, w, h) = match parent_view {
        None => (
            0.0,
            0.0,
            math::max(0.0, view.frame.size.width),
            math::max(0.0, view.frame.size.height.min(root_content_h)),
        ),
        Some((sup_flipped, sup_bounds)) => {
            let lx = view.frame.origin.x - sup_bounds.origin.x;
            let ly = if sup_flipped {
                view.frame.origin.y - sup_bounds.origin.y
            } else {
                sup_bounds.size.height - (view.frame.origin.y + view.frame.size.height) + sup_bounds.origin.y
            };
            (lx, ly, math::max(0.0, view.frame.size.width), math::max(0.0, view.frame.size.height))
        }
    };
    let abs_pt = (parent_abs_pt.0 + x, parent_abs_pt.1 + y);

    let layer_id = tree.create_layer();
    *layer_count += 1;
    tree.set_frame(layer_id, CgRect::new(x, y, w, h));
    tree.set_opacity(layer_id, clamp01(view.alpha_value) as f32);
    tree.set_masks_to_bounds(layer_id, view.clips_to_bounds);
    tree.set_corner_radius(layer_id, view.corner_radius);
    tree.set_contents_scale(layer_id, scale);
    if let Some(bg) = view.background_color {
        tree.set_background_color(layer_id, Some(color_to_cg(bg, scene.dark)));
    }

    if let Some(ctrl) = scene.control_for(view_id) {
        match ctrl {
            ControlKind::Button(btn) => {
                if let Some((img, painted)) = render_button_image(btn, w, h, scale, scene.font, scene.dark) {
                    tree.set_contents_image(layer_id, img);
                    *text_pixels_painted += painted;
                }
            }
            ControlKind::TextField(tf) => {
                if let Some((img, painted)) = render_text_field_image(tf, w, h, scale, scene.font, scene.dark) {
                    tree.set_contents_image(layer_id, img);
                    *text_pixels_painted += painted;
                }
            }
            ControlKind::Box(bx) => {
                if let Some((img, painted)) = render_box_image(bx, w, h, scale, scene.font, scene.dark) {
                    tree.set_contents_image(layer_id, img);
                    *text_pixels_painted += painted;
                }
            }
            ControlKind::ScrollView(sv) => {
                tree.set_masks_to_bounds(layer_id, true);
                if let Some(img) = render_scroll_view_chrome(sv, w, h, scale, scene.dark) {
                    tree.set_contents_image(layer_id, img);
                }
            }
            ControlKind::Image(img) => {
                tree.set_contents_image(layer_id, (*img).clone());
            }
            ControlKind::VisualEffect(ve) => {
                let mat = ve.to_glass_material(scene.dark, scale);
                if let Some(img) = render_glass_image(abs_pt.0, abs_pt.1, w, h, scale, &mat, scene.backdrop, win_bg) {
                    tree.set_contents_image(layer_id, img);
                }
            }
            ControlKind::GlassEffect(ge) => {
                let mat = ge.to_glass_material(scene.dark, scale);
                if let Some(img) = render_glass_image(abs_pt.0, abs_pt.1, w, h, scale, &mat, scene.backdrop, win_bg) {
                    tree.set_contents_image(layer_id, img);
                }
            }
        }
    }

    tree.add_sublayer(parent_layer, layer_id);

    for &sub in &view.subviews {
        build_view_layer(
            tree,
            layer_id,
            views,
            sub,
            Some((view.flipped, view.bounds)),
            abs_pt,
            scene,
            win_bg,
            scale,
            root_content_h,
            layer_count,
            text_pixels_painted,
        );
    }
}

// ---------------------------------------------------------------------------
// Premultiplied BGRA8 software canvas helpers
// ---------------------------------------------------------------------------

struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<u32>,
}

impl Canvas {
    fn new(width: usize, height: usize) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let len = width.checked_mul(height)?;
        Some(Self { width, height, pixels: vec![0u32; len] })
    }

    #[inline]
    fn fill_all(&mut self, color: Rgba) {
        let px = pack_premul_bgra8(color);
        self.pixels.fill(px);
    }

    fn fill_rect(&mut self, x: f64, y: f64, w: f64, h: f64, color: Rgba) {
        let x0 = math::max(0.0, math::floor(x)) as usize;
        let y0 = math::max(0.0, math::floor(y)) as usize;
        let x1 = (math::ceil(x + w).max(0.0) as usize).min(self.width);
        let y1 = (math::ceil(y + h).max(0.0) as usize).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let src = color.clamp01().premultiply();
        for py in y0..y1 {
            let row = &mut self.pixels[py * self.width + x0..py * self.width + x1];
            for slot in row {
                *slot = over_premul_u32(*slot, src);
            }
        }
    }

    fn stroke_rect(&mut self, x: f64, y: f64, w: f64, h: f64, stroke_w: f64, color: Rgba) {
        let t = math::max(1.0, stroke_w);
        self.fill_rect(x, y, w, t, color);
        self.fill_rect(x, y + h - t, w, t, color);
        self.fill_rect(x, y + t, t, math::max(0.0, h - 2.0 * t), color);
        self.fill_rect(x + w - t, y + t, t, math::max(0.0, h - 2.0 * t), color);
    }

    fn draw_text(
        &mut self,
        text: &str,
        font: Option<&CtFont>,
        pt_size: f64,
        x: f64,
        baseline_y: f64,
        color: Rgba,
    ) -> usize {
        if text.is_empty() {
            return 0;
        }
        let sized = font.and_then(|f| f.with_size(pt_size));
        let f_ref = sized.as_ref().or(font);
        let line = CtLine::from_str(text, f_ref, pt_size);
        line.draw_into_bgra8(f_ref, &mut self.pixels, self.width, self.height, x, baseline_y, color)
    }

    fn measure_text(&self, text: &str, font: Option<&CtFont>, pt_size: f64) -> (f64, f64, f64) {
        let sized = font.and_then(|f| f.with_size(pt_size));
        let f_ref = sized.as_ref().or(font);
        let line = CtLine::from_str(text, f_ref, pt_size);
        let (w, asc, desc, _) = line.typographic_bounds();
        (w, asc, desc)
    }

    fn into_image(self) -> Option<Image> {
        let bpr = self.width.checked_mul(4)?;
        let mut bytes = Vec::with_capacity(bpr.checked_mul(self.height)?);
        for px in self.pixels {
            bytes.extend_from_slice(&px.to_le_bytes());
        }
        Image::from_bgra8(self.width, self.height, bpr, bytes)
    }
}

#[inline]
fn pack_premul_bgra8(c: Rgba) -> u32 {
    let p = c.clamp01().premultiply();
    u32::from_le_bytes([to_u8(p.b), to_u8(p.g), to_u8(p.r), to_u8(p.a)])
}

#[inline]
fn over_premul_u32(dst_px: u32, src: Rgba) -> u32 {
    let sa = clamp01(src.a);
    let inv = 1.0 - sa;
    let [db, dg, dr, da] = dst_px.to_le_bytes();
    let r = src.r + (f64::from(dr) / 255.0) * inv;
    let g = src.g + (f64::from(dg) / 255.0) * inv;
    let b = src.b + (f64::from(db) / 255.0) * inv;
    let a = sa + (f64::from(da) / 255.0) * inv;
    u32::from_le_bytes([to_u8(b), to_u8(g), to_u8(r), to_u8(a)])
}

fn render_menu_bar_image(
    titles: &[String],
    w_pt: f64,
    h_pt: f64,
    scale: f64,
    font: Option<&CtFont>,
    dark: bool,
) -> Option<(Image, usize)> {
    let px_w = math::ceil(w_pt * scale) as usize;
    let px_h = math::ceil(h_pt * scale) as usize;
    let mut canvas = Canvas::new(px_w, px_h)?;

    let bg = if dark { Rgba::new(0.16, 0.16, 0.17, 1.0) } else { Rgba::new(0.95, 0.95, 0.96, 1.0) };
    let sep = if dark { Rgba::new(1.0, 1.0, 1.0, 0.14) } else { Rgba::new(0.0, 0.0, 0.0, 0.14) };
    let text_color = color_to_cg(Color::catalog(SystemColor::Label), dark);

    canvas.fill_all(bg);
    canvas.fill_rect(0.0, (px_h as f64) - scale, px_w as f64, scale, sep);

    let pt_size = 13.0 * scale;
    let mut cursor_x = 12.0 * scale;
    let gap = 16.0 * scale;
    let mut painted = 0usize;
    for title in titles {
        let (tw, asc, desc) = canvas.measure_text(title, font, pt_size);
        if cursor_x >= px_w as f64 {
            break;
        }
        let baseline = ((px_h as f64) + asc - desc) * 0.5;
        painted += canvas.draw_text(title, font, pt_size, cursor_x, baseline, text_color);
        cursor_x += tw + gap;
    }

    Some((canvas.into_image()?, painted))
}

fn render_button_image(
    btn: &Button,
    w_pt: f64,
    h_pt: f64,
    scale: f64,
    font: Option<&CtFont>,
    dark: bool,
) -> Option<(Image, usize)> {
    if btn.transparent {
        return None;
    }
    let px_w = math::ceil(w_pt * scale) as usize;
    let px_h = math::ceil(h_pt * scale) as usize;
    let mut canvas = Canvas::new(px_w, px_h)?;

    let text_color = if btn.enabled {
        if btn.highlighted && !btn.is_checkbox && !btn.is_radio {
            Rgba::new(1.0, 1.0, 1.0, 1.0)
        } else {
            color_to_cg(Color::catalog(SystemColor::ControlText), dark)
        }
    } else {
        color_to_cg(Color::catalog(SystemColor::DisabledControlText), dark)
    };
    let border_color = if dark { Rgba::new(1.0, 1.0, 1.0, 0.25) } else { Rgba::new(0.0, 0.0, 0.0, 0.22) };
    let accent = color_to_cg(Color::catalog(SystemColor::ControlAccent), dark);
    let pt_size = btn.font.point_size * scale;

    let mut painted = 0usize;
    if btn.is_checkbox || btn.is_radio {
        let box_s = math::min(14.0 * scale, (px_h as f64) - 2.0 * scale);
        let bx = 2.0 * scale;
        let by = ((px_h as f64) - box_s) * 0.5;
        let fill = if btn.state != ControlStateValue::Off {
            accent
        } else {
            color_to_cg(Color::catalog(SystemColor::ControlBackground), dark)
        };
        canvas.fill_rect(bx, by, box_s, box_s, fill);
        canvas.stroke_rect(bx, by, box_s, box_s, scale, border_color);
        if btn.state == ControlStateValue::On {
            let inset = 3.0 * scale;
            canvas.fill_rect(
                bx + inset,
                by + inset,
                math::max(1.0, box_s - 2.0 * inset),
                math::max(1.0, box_s - 2.0 * inset),
                Rgba::new(1.0, 1.0, 1.0, 1.0),
            );
        }
        let (_, asc, desc) = canvas.measure_text(&btn.title, font, pt_size);
        let baseline = ((px_h as f64) + asc - desc) * 0.5;
        painted += canvas.draw_text(&btn.title, font, pt_size, bx + box_s + 6.0 * scale, baseline, text_color);
    } else {
        if btn.bordered {
            let bg = if btn.highlighted || btn.state == ControlStateValue::On {
                accent
            } else if dark {
                Rgba::new(0.26, 0.26, 0.28, 1.0)
            } else {
                Rgba::new(0.92, 0.92, 0.94, 1.0)
            };
            canvas.fill_all(bg);
            canvas.stroke_rect(0.0, 0.0, px_w as f64, px_h as f64, scale, border_color);
        }
        let (tw, asc, desc) = canvas.measure_text(&btn.title, font, pt_size);
        let tx = match btn.alignment {
            TextAlignment::Left | TextAlignment::Natural => 6.0 * scale,
            TextAlignment::Right => math::max(2.0 * scale, (px_w as f64) - tw - 6.0 * scale),
            TextAlignment::Center | TextAlignment::Justified => math::max(2.0 * scale, ((px_w as f64) - tw) * 0.5),
        };
        let baseline = ((px_h as f64) + asc - desc) * 0.5;
        painted += canvas.draw_text(&btn.title, font, pt_size, tx, baseline, text_color);
    }

    Some((canvas.into_image()?, painted))
}

fn render_text_field_image(
    tf: &TextField,
    w_pt: f64,
    h_pt: f64,
    scale: f64,
    font: Option<&CtFont>,
    dark: bool,
) -> Option<(Image, usize)> {
    let px_w = math::ceil(w_pt * scale) as usize;
    let px_h = math::ceil(h_pt * scale) as usize;
    let mut canvas = Canvas::new(px_w, px_h)?;

    if tf.draws_background {
        canvas.fill_all(color_to_cg(tf.background_color, dark));
    }
    if tf.bezeled || tf.bordered {
        let border = if dark { Rgba::new(1.0, 1.0, 1.0, 0.28) } else { Rgba::new(0.0, 0.0, 0.0, 0.26) };
        canvas.stroke_rect(0.0, 0.0, px_w as f64, px_h as f64, scale, border);
    }

    let (text, color) = if !tf.string_value.is_empty() {
        let c = if tf.enabled {
            color_to_cg(tf.text_color, dark)
        } else {
            color_to_cg(Color::catalog(SystemColor::DisabledControlText), dark)
        };
        (tf.string_value.as_str(), c)
    } else if let Some(ph) = tf.placeholder_string.as_deref() {
        (ph, color_to_cg(Color::catalog(SystemColor::PlaceholderText), dark))
    } else {
        ("", color_to_cg(tf.text_color, dark))
    };

    let pt_size = tf.font.point_size * scale;
    let (tw, asc, desc) = canvas.measure_text(text, font, pt_size);
    let pad = if tf.bezeled || tf.bordered { 6.0 * scale } else { 2.0 * scale };
    let tx = match tf.alignment {
        TextAlignment::Right => math::max(pad, (px_w as f64) - tw - pad),
        TextAlignment::Center => math::max(pad, ((px_w as f64) - tw) * 0.5),
        TextAlignment::Left | TextAlignment::Justified | TextAlignment::Natural => pad,
    };
    let baseline = ((px_h as f64) + asc - desc) * 0.5;
    let painted = canvas.draw_text(text, font, pt_size, tx, baseline, color);

    Some((canvas.into_image()?, painted))
}

fn render_box_image(
    bx: &BoxView,
    w_pt: f64,
    h_pt: f64,
    scale: f64,
    font: Option<&CtFont>,
    dark: bool,
) -> Option<(Image, usize)> {
    let px_w = math::ceil(w_pt * scale) as usize;
    let px_h = math::ceil(h_pt * scale) as usize;
    let mut canvas = Canvas::new(px_w, px_h)?;

    let border = color_to_cg(bx.border_color, dark);
    let mut painted = 0usize;
    if bx.box_type == BoxType::Separator {
        let mid_y = (px_h as f64) * 0.5;
        canvas.fill_rect(0.0, mid_y, px_w as f64, math::max(1.0, bx.border_width * scale), border);
        return Some((canvas.into_image()?, 0));
    }
    if !bx.transparent {
        canvas.fill_all(color_to_cg(bx.fill_color, dark));
    }
    if bx.border_width > 0.0 {
        canvas.stroke_rect(0.0, 0.0, px_w as f64, px_h as f64, bx.border_width * scale, border);
    }
    if !bx.title.is_empty() {
        let pt_size = bx.title_font.point_size * scale;
        let (_, asc, _) = canvas.measure_text(&bx.title, font, pt_size);
        let title_color = color_to_cg(Color::catalog(SystemColor::Label), dark);
        painted += canvas.draw_text(&bx.title, font, pt_size, 8.0 * scale, asc + 3.0 * scale, title_color);
    }
    Some((canvas.into_image()?, painted))
}

fn render_scroll_view_chrome(sv: &ScrollView, w_pt: f64, h_pt: f64, scale: f64, dark: bool) -> Option<Image> {
    let px_w = math::ceil(w_pt * scale) as usize;
    let px_h = math::ceil(h_pt * scale) as usize;
    let mut canvas = Canvas::new(px_w, px_h)?;

    if sv.draws_background {
        canvas.fill_all(color_to_cg(sv.background_color, dark));
    }
    if sv.border_type != BorderType::None {
        let border = if dark { Rgba::new(1.0, 1.0, 1.0, 0.20) } else { Rgba::new(0.0, 0.0, 0.0, 0.20) };
        canvas.stroke_rect(0.0, 0.0, px_w as f64, px_h as f64, scale, border);
    }
    let track = if dark { Rgba::new(1.0, 1.0, 1.0, 0.08) } else { Rgba::new(0.0, 0.0, 0.0, 0.06) };
    let thumb = if dark { Rgba::new(1.0, 1.0, 1.0, 0.35) } else { Rgba::new(0.0, 0.0, 0.0, 0.32) };
    let bar_w = 8.0 * scale;
    let offset = sv.clamped_offset();

    if sv.has_vertical_scroller && px_w as f64 > bar_w * 2.0 {
        let vx = (px_w as f64) - bar_w;
        canvas.fill_rect(vx, 0.0, bar_w, px_h as f64, track);
        let ratio = if sv.document_size.height > 0.0 { clamp01(h_pt / sv.document_size.height) } else { 1.0 };
        let thumb_h = math::max(12.0 * scale, (px_h as f64) * ratio);
        let max_scroll = math::max(1.0, sv.document_size.height - h_pt);
        let thumb_y = ((px_h as f64) - thumb_h) * clamp01(offset.y / max_scroll);
        canvas.fill_rect(
            vx + 2.0 * scale,
            thumb_y + scale,
            math::max(2.0, bar_w - 4.0 * scale),
            math::max(4.0, thumb_h - 2.0 * scale),
            thumb,
        );
    }
    if sv.has_horizontal_scroller && px_h as f64 > bar_w * 2.0 {
        let hy = (px_h as f64) - bar_w;
        canvas.fill_rect(0.0, hy, px_w as f64, bar_w, track);
        let ratio = if sv.document_size.width > 0.0 { clamp01(w_pt / sv.document_size.width) } else { 1.0 };
        let thumb_w = math::max(12.0 * scale, (px_w as f64) * ratio);
        let max_scroll = math::max(1.0, sv.document_size.width - w_pt);
        let thumb_x = ((px_w as f64) - thumb_w) * clamp01(offset.x / max_scroll);
        canvas.fill_rect(
            thumb_x + scale,
            hy + 2.0 * scale,
            math::max(4.0, thumb_w - 2.0 * scale),
            math::max(2.0, bar_w - 4.0 * scale),
            thumb,
        );
    }
    canvas.into_image()
}

#[allow(clippy::too_many_arguments)]
fn render_glass_image(
    abs_x_pt: f64,
    abs_y_pt: f64,
    w_pt: f64,
    h_pt: f64,
    scale: f64,
    material: &GlassMaterial,
    backdrop: Option<GlassBackdrop<'_>>,
    fallback_bg: Rgba,
) -> Option<Image> {
    let px_w = math::ceil(w_pt * scale) as usize;
    let px_h = math::ceil(h_pt * scale) as usize;
    if px_w == 0 || px_h == 0 {
        return None;
    }

    let len = px_w.checked_mul(px_h)?;
    let mut patch = Vec::with_capacity(len);
    let mut out = vec![0u32; len];

    if let Some(bg) = backdrop
        && bg.width > 0
        && bg.height > 0
        && bg.pixels.len() >= bg.width.saturating_mul(bg.height)
    {
        let origin_x = bg.window_origin.0 as f64 + abs_x_pt * scale;
        let origin_y = bg.window_origin.1 as f64 + abs_y_pt * scale;
        let margin = material.blur_radius.saturating_mul(3) as isize
            + math::ceil(math::max(0.0, material.refraction_strength)) as isize
            + 2;
        let pad_w = px_w.checked_add((margin as usize).saturating_mul(2))?;
        let pad_h = px_h.checked_add((margin as usize).saturating_mul(2))?;
        let pad_len = pad_w.checked_mul(pad_h)?;
        let mut pad_bg = Vec::with_capacity(pad_len);
        let max_bx = (bg.width - 1) as isize;
        let max_by = (bg.height - 1) as isize;
        let base_x = math::floor(origin_x) as isize - margin;
        let base_y = math::floor(origin_y) as isize - margin;
        for ly in 0..pad_h {
            let sy = (base_y + ly as isize).clamp(0, max_by) as usize;
            let row = sy * bg.width;
            for lx in 0..pad_w {
                let sx = (base_x + lx as isize).clamp(0, max_bx) as usize;
                pad_bg.push(bg.pixels[row + sx]);
            }
        }
        let mut pad_out = vec![0u32; pad_len];
        let local_rect = CgRect::new(margin as f64, margin as f64, px_w as f64, px_h as f64);
        apply_liquid_glass(&pad_bg, pad_w, pad_h, local_rect, material, &mut pad_out);
        for ly in 0..px_h {
            let src_start = (ly + margin as usize) * pad_w + margin as usize;
            let dst_start = ly * px_w;
            out[dst_start..dst_start + px_w].copy_from_slice(&pad_out[src_start..src_start + px_w]);
        }
    } else {
        patch.resize(len, pack_premul_bgra8(fallback_bg));
        let local_rect = CgRect::new(0.0, 0.0, px_w as f64, px_h as f64);
        apply_liquid_glass(&patch, px_w, px_h, local_rect, material, &mut out);
    }

    let canvas = Canvas { width: px_w, height: px_h, pixels: out };
    canvas.into_image()
}
