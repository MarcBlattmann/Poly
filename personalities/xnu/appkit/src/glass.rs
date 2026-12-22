//! Clean-room macOS 26 Tahoe Liquid Glass & Vibrancy views for AppKit:
//! - `NSVisualEffectView` (`material`, `blendingMode`, `state`, `isEmphasized`, `maskImage`)
//! - `NSGlassEffectView` (`style`, `cornerRadius`, `tintColor`, `contentView`)
//! - `NSGlassEffectContainerView` (`spacing`, `contentView`)
//!
//! Emits real behind-window [`WsGlassRegion`] records over `WindowServerBridge`
//! and punches transparent rounded-rect holes into the window's backing buffer
//! before subviews paint so translucent foregrounds composite cleanly over the
//! compositor's blurred & refracted Liquid Glass backdrop.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, Ordering};
use poly_appkit::geometry::{Point, Rect, Size};
use poly_appkit::window_server::{
    BackingStore, WS_GLASS_CORNERS_ALL, WS_GLASS_CORNERS_TOP, WsGlassRegion, WsGlassStyle,
};

use crate::{
    ClassObj, Entry, List, NSVIEW_CLASS, NSVIEW_META, OBJC_EMPTY_CACHE, OBJC_METACLASS_NSOBJECT, Ro, Shared,
    objc_msgSend, objc_release, objc_retain, sel_registerName, ui,
};

#[derive(Clone, Copy, Debug)]
struct VisualEffectState {
    material: i64,
    blending_mode: i64, // 0 = BehindWindow, 1 = WithinWindow
    state: i64,         // 0 = FollowsWindowActiveState, 1 = Active, 2 = Inactive
    emphasized: bool,
    mask_image: u64,
}

impl Default for VisualEffectState {
    fn default() -> Self {
        Self {
            material: 12, // NSVisualEffectMaterialWindowBackground
            blending_mode: 0,
            state: 0,
            emphasized: false,
            mask_image: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct GlassViewState {
    style: i64, // 0 = Regular, 1 = Clear, 2 = Sidebar, 3 = Hud, 4 = Popover
    corner_radius: f64,
    tint_color: u64,
    content_view: u64,
}

impl Default for GlassViewState {
    fn default() -> Self {
        // Measured macOS 27.2.1 `NSGlassEffectView` defaults (`style = 0`, `cornerRadius = 8.0`).
        Self { style: 0, corner_radius: 8.0, tint_color: 0, content_view: 0 }
    }
}

#[derive(Clone, Copy, Debug)]
struct GlassContainerState {
    spacing: f64,
    content_view: u64,
}

impl Default for GlassContainerState {
    fn default() -> Self {
        // Measured macOS 27.2.1 `NSGlassEffectContainerView` default (`spacing = 0.0`).
        Self { spacing: 0.0, content_view: 0 }
    }
}

struct GlassStore {
    visual_effects: BTreeMap<u64, VisualEffectState>,
    glass_views: BTreeMap<u64, GlassViewState>,
    glass_containers: BTreeMap<u64, GlassContainerState>,
}

impl GlassStore {
    const fn new() -> Self {
        Self { visual_effects: BTreeMap::new(), glass_views: BTreeMap::new(), glass_containers: BTreeMap::new() }
    }
}

struct GlassCell(core::cell::UnsafeCell<Option<GlassStore>>);
// SAFETY: serialized by `GLASS_LOCK`.
unsafe impl Sync for GlassCell {}

static GLASS_LOCK: AtomicBool = AtomicBool::new(false);
static GLASS_STORE: GlassCell = GlassCell(core::cell::UnsafeCell::new(None));

struct GlassGuard;
impl Drop for GlassGuard {
    fn drop(&mut self) {
        GLASS_LOCK.store(false, Ordering::Release);
    }
}
impl core::ops::Deref for GlassGuard {
    type Target = GlassStore;
    fn deref(&self) -> &Self::Target {
        // SAFETY: guarded by `GLASS_LOCK`.
        unsafe { (*GLASS_STORE.0.get()).as_ref().unwrap_unchecked() }
    }
}
impl core::ops::DerefMut for GlassGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: guarded by `GLASS_LOCK`.
        unsafe { (*GLASS_STORE.0.get()).as_mut().unwrap_unchecked() }
    }
}

fn glock() -> GlassGuard {
    while GLASS_LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: exclusive under `GLASS_LOCK`.
    unsafe {
        let slot = &mut *GLASS_STORE.0.get();
        if slot.is_none() {
            *slot = Some(GlassStore::new());
        }
    }
    GlassGuard
}

/// Whether `view_obj` is a registered behind-window glass/vibrancy view.
pub(crate) fn is_behind_window_glass_view(view_obj: u64) -> bool {
    let g = glock();
    if g.glass_views.contains_key(&view_obj) {
        return true;
    }
    if let Some(ve) = g.visual_effects.get(&view_obj) {
        return ve.blending_mode == 0;
    }
    false
}

/// Punch a transparent rounded-rect hole into `backing` (in top-down physical
/// pixels) for a behind-window glass view so compositor Liquid Glass shines
/// through cleanly underneath the view's subviews.
pub(crate) fn punch_glass_hole(backing: &mut BackingStore, r: &WsGlassRegion, scale: f64) {
    let s = scale.clamp(1.0, 4.0);
    let x0 = ((f64::from(r.x) * s).max(0.0) as usize).min(backing.width as usize);
    let y0 = ((f64::from(r.y) * s).max(0.0) as usize).min(backing.height as usize);
    let x1 = ((f64::from(r.x + r.width as i32) * s).max(0.0) as usize).min(backing.width as usize);
    let y1 = ((f64::from(r.y + r.height as i32) * s).max(0.0) as usize).min(backing.height as usize);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let w = (x1 - x0) as f64;
    let h = (y1 - y0) as f64;
    let hw = w * 0.5;
    let hh = h * 0.5;
    let rad = (f64::from(r.corner_radius) * s).min(hw).min(hh);
    let stride = backing.stride as usize;

    for py in y0..y1 {
        let dy = (py - y0) as f64 + 0.5 - hh;
        let row = py * stride;
        for px in x0..x1 {
            let dx = (px - x0) as f64 + 0.5 - hw;
            let corner_r = match (dx < 0.0, dy < 0.0) {
                (true, true) if (r.corner_mask & 1) != 0 => rad,
                (false, true) if (r.corner_mask & 2) != 0 => rad,
                (false, false) if (r.corner_mask & 4) != 0 => rad,
                (true, false) if (r.corner_mask & 8) != 0 => rad,
                _ => 0.0,
            };
            let qx = dx.abs() - (hw - corner_r);
            let qy = dy.abs() - (hh - corner_r);
            let ox = qx.max(0.0);
            let oy = qy.max(0.0);
            let dist = crate::sqrt_f64(ox * ox + oy * oy) + qx.max(qy).min(0.0) - corner_r;
            if dist <= -0.5 {
                let off = row + px * 4;
                backing.pixels[off..off + 4].copy_from_slice(&[0, 0, 0, 0]);
            } else if dist < 0.5 {
                let keep = (dist + 0.5).clamp(0.0, 1.0);
                let off = row + px * 4;
                for ch in &mut backing.pixels[off..off + 4] {
                    *ch = (f64::from(*ch) * keep + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

fn material_to_glass_style(material: i64) -> (WsGlassStyle, u16, u8) {
    match material {
        3 | 10 => (WsGlassStyle::Titlebar, 16, WS_GLASS_CORNERS_TOP), // Titlebar, HeaderView
        5 | 6 | 17 => (WsGlassStyle::Popover, 14, WS_GLASS_CORNERS_ALL), // Menu, Popover, ToolTip
        7 => (WsGlassStyle::Sidebar, 16, 0x09),                       // Sidebar (flush right seam: TL + BL rounded)
        13 => (WsGlassStyle::Hud, 18, WS_GLASS_CORNERS_ALL),          // HudWindow
        _ => (WsGlassStyle::Regular, 16, WS_GLASS_CORNERS_ALL),       // WindowBackground, UnderWindowBackground, etc.
    }
}

fn glass_style_from_raw(raw: i64) -> WsGlassStyle {
    match raw {
        1 => WsGlassStyle::Clear,
        2 => WsGlassStyle::Sidebar,
        3 => WsGlassStyle::Hud,
        4 => WsGlassStyle::Popover,
        _ => WsGlassStyle::Regular,
    }
}

/// Query a view's `CALayer` (if any) to see if it is an active `CABackdropLayer`.
fn layer_is_active_backdrop(layer: u64) -> bool {
    if layer == 0 {
        return false;
    }
    // SAFETY: checks `respondsToSelector:` before sending `polyIsActiveBackdrop`.
    unsafe {
        let sel_check = sel_registerName(c"polyIsActiveBackdrop".as_ptr().cast());
        let sel_resp = sel_registerName(c"respondsToSelector:".as_ptr().cast());
        let f_resp: extern "C" fn(u64, u64, u64) -> i8 = core::mem::transmute(objc_msgSend as *const ());
        if f_resp(layer, sel_resp, sel_check) == 0 {
            return false;
        }
        let f_get: extern "C" fn(u64, u64) -> i8 = core::mem::transmute(objc_msgSend as *const ());
        f_get(layer, sel_check) != 0
    }
}

/// Walk `root_view`'s visible hierarchy and collect behind-window Liquid Glass
/// regions in top-down window-local logical coordinates.
pub(crate) fn collect_window_glass_regions(
    root_view: u64,
    content_size: Size,
    active: bool,
    dark: bool,
) -> Vec<WsGlassRegion> {
    let mut out = Vec::new();
    if root_view == 0 {
        return out;
    }
    collect_recursive(root_view, Point::ZERO, content_size.height, active, dark, 0, &mut out);
    out
}

fn collect_recursive(
    view_obj: u64,
    parent_bl_origin: Point,
    content_h: f64,
    active: bool,
    dark: bool,
    depth: usize,
    out: &mut Vec<WsGlassRegion>,
) {
    if view_obj == 0 || depth >= 32 || out.len() >= 32 {
        return;
    }
    if crate::view_is_hidden(view_obj, 0) != 0 {
        return;
    }
    let frame = crate::view_frame(view_obj, 0);
    let abs_bl = if depth == 0 {
        Point::ZERO
    } else {
        Point::new(parent_bl_origin.x + frame.origin.x, parent_bl_origin.y + frame.origin.y)
    };
    let w = frame.size.width.max(0.0);
    let h = frame.size.height.max(0.0);

    if w >= 4.0 && h >= 4.0 {
        // Convert AppKit bottom-left origin `(abs_bl.x, abs_bl.y, w, h)` to top-down logical coordinates.
        let top_y = (content_h - (abs_bl.y + h)).max(0.0);
        let rx = abs_bl.x as i32;
        let ry = top_y as i32;
        let rw = (w + 0.5) as u32;
        let rh = (h + 0.5) as u32;

        let (gv_opt, ve_opt) = {
            let g = glock();
            (g.glass_views.get(&view_obj).copied(), g.visual_effects.get(&view_obj).copied())
        };

        if let Some(gv) = gv_opt {
            let style = glass_style_from_raw(gv.style);
            let cr = gv.corner_radius.clamp(0.0, 200.0) as u16;
            let mut reg = WsGlassRegion::preset(rx, ry, rw, rh, style, cr, dark);
            if gv.tint_color != 0 {
                let (tr, tg, tb, ta) = crate::color::color_rgba_of(gv.tint_color);
                reg.tint_rgba = [
                    (tr.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                    (tg.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                    (tb.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                    (ta.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                ];
            }
            out.push(reg);
        } else if let Some(ve) = ve_opt {
            if ve.blending_mode == 0 {
                let eff_active = match ve.state {
                    1 => true,
                    2 => false,
                    _ => active,
                };
                let (style, cr, mask) = material_to_glass_style(ve.material);
                let mut reg = WsGlassRegion::preset(rx, ry, rw, rh, style, cr, dark);
                reg.corner_mask = mask;
                if !eff_active {
                    reg.tint_rgba[3] = reg.tint_rgba[3].saturating_add(45).min(235);
                    reg.saturation_pct = 100;
                } else if ve.emphasized {
                    reg.saturation_pct = reg.saturation_pct.saturating_add(12).min(165);
                }
                out.push(reg);
            }
        } else {
            let layer = ui::view_layer_opt(view_obj);
            if layer_is_active_backdrop(layer) {
                let reg = WsGlassRegion::preset(rx, ry, rw, rh, WsGlassStyle::Regular, 14, dark);
                out.push(reg);
            }
        }
    }

    for sub in ui::view_subviews_vec(view_obj) {
        collect_recursive(sub, abs_bl, content_h, active, dark, depth + 1, out);
    }
}

// ---------------------------------------------------------------------------
// NSVisualEffectView methods
// ---------------------------------------------------------------------------

extern "C" fn ve_init(this: u64, cmd: u64) -> u64 {
    ve_init_with_frame(this, cmd, Rect::ZERO)
}

extern "C" fn ve_init_with_frame(this: u64, cmd: u64, frame: Rect) -> u64 {
    let obj = crate::view_init_with_frame(this, cmd, frame);
    if obj != 0 {
        glock().visual_effects.entry(obj).or_default();
    }
    obj
}

extern "C" fn ve_material(this: u64, _cmd: u64) -> i64 {
    glock().visual_effects.get(&this).map_or(12, |s| s.material)
}

extern "C" fn ve_set_material(this: u64, _cmd: u64, mat: i64) {
    glock().visual_effects.entry(this).or_default().material = mat;
}

extern "C" fn ve_blending_mode(this: u64, _cmd: u64) -> i64 {
    glock().visual_effects.get(&this).map_or(0, |s| s.blending_mode)
}

extern "C" fn ve_set_blending_mode(this: u64, _cmd: u64, mode: i64) {
    glock().visual_effects.entry(this).or_default().blending_mode = mode;
}

extern "C" fn ve_state(this: u64, _cmd: u64) -> i64 {
    glock().visual_effects.get(&this).map_or(0, |s| s.state)
}

extern "C" fn ve_set_state(this: u64, _cmd: u64, state: i64) {
    glock().visual_effects.entry(this).or_default().state = state;
}

extern "C" fn ve_is_emphasized(this: u64, _cmd: u64) -> i8 {
    i8::from(glock().visual_effects.get(&this).is_some_and(|s| s.emphasized))
}

extern "C" fn ve_set_emphasized(this: u64, _cmd: u64, emp: i8) {
    glock().visual_effects.entry(this).or_default().emphasized = emp != 0;
}

extern "C" fn ve_mask_image(this: u64, _cmd: u64) -> u64 {
    glock().visual_effects.get(&this).map_or(0, |s| s.mask_image)
}

extern "C" fn ve_set_mask_image(this: u64, _cmd: u64, img: u64) {
    if img != 0 {
        // SAFETY: retain strong mask image property.
        unsafe { objc_retain(img) };
    }
    let old = {
        let mut g = glock();
        let entry = g.visual_effects.entry(this).or_default();
        let prev = entry.mask_image;
        entry.mask_image = img;
        prev
    };
    if old != 0 {
        // SAFETY: release previously stored mask image.
        unsafe { objc_release(old) };
    }
}

extern "C" fn ve_interior_bg_style(_this: u64, _cmd: u64) -> i64 {
    0 // NSBackgroundStyleNormal (light Aqua)
}

extern "C" fn glass_is_opaque(_this: u64, _cmd: u64) -> i8 {
    0
}

extern "C" fn glass_draw_rect(_this: u64, _cmd: u64, _rect: Rect) {}

// ---------------------------------------------------------------------------
// NSGlassEffectView methods (macOS 26 Tahoe)
// ---------------------------------------------------------------------------

extern "C" fn gv_init(this: u64, cmd: u64) -> u64 {
    gv_init_with_frame(this, cmd, Rect::ZERO)
}

extern "C" fn gv_init_with_frame(this: u64, cmd: u64, frame: Rect) -> u64 {
    let obj = crate::view_init_with_frame(this, cmd, frame);
    if obj != 0 {
        glock().glass_views.entry(obj).or_default();
    }
    obj
}

extern "C" fn gv_style(this: u64, _cmd: u64) -> i64 {
    glock().glass_views.get(&this).map_or(0, |s| s.style)
}

extern "C" fn gv_set_style(this: u64, _cmd: u64, style: i64) {
    glock().glass_views.entry(this).or_default().style = style;
}

extern "C" fn gv_corner_radius(this: u64, _cmd: u64) -> f64 {
    glock().glass_views.get(&this).map_or(8.0, |s| s.corner_radius)
}

extern "C" fn gv_set_corner_radius(this: u64, _cmd: u64, radius: f64) {
    glock().glass_views.entry(this).or_default().corner_radius = radius.max(0.0);
}

extern "C" fn gv_tint_color(this: u64, _cmd: u64) -> u64 {
    glock().glass_views.get(&this).map_or(0, |s| s.tint_color)
}

extern "C" fn gv_set_tint_color(this: u64, _cmd: u64, color: u64) {
    if color != 0 {
        // SAFETY: retain strong NSColor property.
        unsafe { objc_retain(color) };
    }
    let old = {
        let mut g = glock();
        let entry = g.glass_views.entry(this).or_default();
        let prev = entry.tint_color;
        entry.tint_color = color;
        prev
    };
    if old != 0 {
        // SAFETY: release previous tint color.
        unsafe { objc_release(old) };
    }
}

fn install_content_view(host: u64, old: u64, new_cv: u64) {
    if old == new_cv {
        return;
    }
    if old != 0 {
        // SAFETY: detach previous contentView subview.
        unsafe { objc_msgSend(old, sel_registerName(c"removeFromSuperview".as_ptr().cast())) };
        // SAFETY: balance stored retain.
        unsafe { objc_release(old) };
    }
    if new_cv != 0 {
        // SAFETY: retain new contentView and add it as a subview sized to `host.bounds`.
        unsafe {
            objc_retain(new_cv);
            let f = crate::view_frame(host, 0);
            if f.size.width > 0.0 || f.size.height > 0.0 {
                let sel_sf = sel_registerName(c"setFrame:".as_ptr().cast());
                let f_sf: extern "C" fn(u64, u64, Rect) = core::mem::transmute(objc_msgSend as *const ());
                f_sf(new_cv, sel_sf, Rect::new(0.0, 0.0, f.size.width, f.size.height));
            }
            let sel_add = sel_registerName(c"addSubview:".as_ptr().cast());
            let f_add: extern "C" fn(u64, u64, u64) = core::mem::transmute(objc_msgSend as *const ());
            f_add(host, sel_add, new_cv);
        }
    }
}

extern "C" fn gv_content_view(this: u64, _cmd: u64) -> u64 {
    glock().glass_views.get(&this).map_or(0, |s| s.content_view)
}

extern "C" fn gv_set_content_view(this: u64, _cmd: u64, cv: u64) {
    let old = {
        let mut g = glock();
        let entry = g.glass_views.entry(this).or_default();
        let prev = entry.content_view;
        entry.content_view = cv;
        prev
    };
    install_content_view(this, old, cv);
}

// ---------------------------------------------------------------------------
// NSGlassEffectContainerView methods (macOS 26 Tahoe)
// ---------------------------------------------------------------------------

extern "C" fn gc_init(this: u64, cmd: u64) -> u64 {
    gc_init_with_frame(this, cmd, Rect::ZERO)
}

extern "C" fn gc_init_with_frame(this: u64, cmd: u64, frame: Rect) -> u64 {
    let obj = crate::view_init_with_frame(this, cmd, frame);
    if obj != 0 {
        glock().glass_containers.entry(obj).or_default();
    }
    obj
}

extern "C" fn gc_spacing(this: u64, _cmd: u64) -> f64 {
    glock().glass_containers.get(&this).map_or(0.0, |s| s.spacing)
}

extern "C" fn gc_set_spacing(this: u64, _cmd: u64, spacing: f64) {
    glock().glass_containers.entry(this).or_default().spacing = spacing.max(0.0);
}

extern "C" fn gc_content_view(this: u64, _cmd: u64) -> u64 {
    glock().glass_containers.get(&this).map_or(0, |s| s.content_view)
}

extern "C" fn gc_set_content_view(this: u64, _cmd: u64, cv: u64) {
    let old = {
        let mut g = glock();
        let entry = g.glass_containers.entry(this).or_default();
        let prev = entry.content_view;
        entry.content_view = cv;
        prev
    };
    install_content_view(this, old, cv);
}

// ---------------------------------------------------------------------------
// Method tables & NSGlassEffectContainerView class definition
// ---------------------------------------------------------------------------

macro_rules! m {
    ($name:literal, $types:literal, $f:expr) => {
        Entry { name: concat!($name, "\0").as_ptr(), types: concat!($types, "\0").as_ptr(), imp: $f as *const () }
    };
}

pub(crate) static NSVISUALEFFECTVIEW_INST_METHODS: Shared<List<15>> = Shared(List {
    entsize: 24,
    count: 15,
    entries: [
        m!("init", "@16@0:8", ve_init),
        m!("initWithFrame:", "@48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", ve_init_with_frame),
        m!("material", "q16@0:8", ve_material),
        m!("setMaterial:", "v24@0:8q16", ve_set_material),
        m!("blendingMode", "q16@0:8", ve_blending_mode),
        m!("setBlendingMode:", "v24@0:8q16", ve_set_blending_mode),
        m!("state", "q16@0:8", ve_state),
        m!("setState:", "v24@0:8q16", ve_set_state),
        m!("isEmphasized", "c16@0:8", ve_is_emphasized),
        m!("setEmphasized:", "v20@0:8c16", ve_set_emphasized),
        m!("maskImage", "@16@0:8", ve_mask_image),
        m!("setMaskImage:", "v24@0:8@16", ve_set_mask_image),
        m!("interiorBackgroundStyle", "q16@0:8", ve_interior_bg_style),
        m!("isOpaque", "c16@0:8", glass_is_opaque),
        m!("drawRect:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", glass_draw_rect),
    ],
});

pub(crate) static NSGLASSEFFECTVIEW_INST_METHODS: Shared<List<12>> = Shared(List {
    entsize: 24,
    count: 12,
    entries: [
        m!("init", "@16@0:8", gv_init),
        m!("initWithFrame:", "@48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", gv_init_with_frame),
        m!("style", "q16@0:8", gv_style),
        m!("setStyle:", "v24@0:8q16", gv_set_style),
        m!("cornerRadius", "d16@0:8", gv_corner_radius),
        m!("setCornerRadius:", "v24@0:8d16", gv_set_corner_radius),
        m!("tintColor", "@16@0:8", gv_tint_color),
        m!("setTintColor:", "v24@0:8@16", gv_set_tint_color),
        m!("contentView", "@16@0:8", gv_content_view),
        m!("setContentView:", "v24@0:8@16", gv_set_content_view),
        m!("isOpaque", "c16@0:8", glass_is_opaque),
        m!("drawRect:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", glass_draw_rect),
    ],
});

static NSGLASSEFFECTCONTAINERVIEW_INST_METHODS: Shared<List<8>> = Shared(List {
    entsize: 24,
    count: 8,
    entries: [
        m!("init", "@16@0:8", gc_init),
        m!("initWithFrame:", "@48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", gc_init_with_frame),
        m!("spacing", "d16@0:8", gc_spacing),
        m!("setSpacing:", "v24@0:8d16", gc_set_spacing),
        m!("contentView", "@16@0:8", gc_content_view),
        m!("setContentView:", "v24@0:8@16", gc_set_content_view),
        m!("isOpaque", "c16@0:8", glass_is_opaque),
        m!("drawRect:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", glass_draw_rect),
    ],
});

static NSGLASSEFFECTCONTAINERVIEW_RO: Shared<Ro> = Shared(Ro {
    flags: 0,
    instance_start: 8,
    instance_size: 8,
    reserved: 0,
    ivar_layout: 0,
    name: c"NSGlassEffectContainerView".as_ptr().cast(),
    methods: &raw const NSGLASSEFFECTCONTAINERVIEW_INST_METHODS.0 as *const u8,
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});

static NSGLASSEFFECTCONTAINERVIEW_META_RO: Shared<Ro> = Shared(Ro {
    flags: 1,
    instance_start: 40,
    instance_size: 40,
    reserved: 0,
    ivar_layout: 0,
    name: c"NSGlassEffectContainerView".as_ptr().cast(),
    methods: core::ptr::null(),
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});

static NSGLASSEFFECTCONTAINERVIEW_META: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const OBJC_METACLASS_NSOBJECT,
    superclass: &raw const NSVIEW_META.0,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const NSGLASSEFFECTCONTAINERVIEW_META_RO.0,
});

pub(crate) static NSGLASSEFFECTCONTAINERVIEW_CLASS: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const NSGLASSEFFECTCONTAINERVIEW_META.0,
    superclass: &raw const NSVIEW_CLASS.0,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const NSGLASSEFFECTCONTAINERVIEW_RO.0,
});

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static GLASS_EXTRA_CLASSES: Shared<[*const ClassObj; 1]> = Shared([&raw const NSGLASSEFFECTCONTAINERVIEW_CLASS.0]);

/// Keep `c_void` used without warnings if needed.
#[allow(dead_code)]
fn _unused(_: *const c_void) {}
