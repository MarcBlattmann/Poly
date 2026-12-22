//! Host-testable QuartzCore software layer tree, `CATransaction` stack,
//! `CAMetalLayer` IOSurface drawable ring, and premultiplied BGRA8 compositor.
//!
//! Designed so both `QuartzCore.framework` and Poly's Window Server can
//! composite real `CALayer` hierarchies backed by `CGImage` or `IOSurface`
//! pixel stores without any third-party dependencies or platform-specific APIs.

use crate::color::{ColorSpaceKind, Rgba, ceil_f64, clamp01, floor_f64, to_u8};
use crate::context::Image;
use crate::geom::{Point, Rect};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use poly_iosurface::{PIXEL_FORMAT_RGBA8, SurfaceStore};
use poly_libm::roots;

/// Default maximum drawable count for a `CAMetalLayer` swapchain ring.
pub const DEFAULT_METAL_DRAWABLES: usize = 3;

/// Unique identifier for a layer inside a [`LayerTree`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayerId(pub u64);

/// Backing content attached to a [`CaLayer`].
#[derive(Clone, Debug, Default)]
pub enum LayerContents {
    #[default]
    None,
    /// Raster snapshot produced by `CGBitmapContextCreateImage` / `CGImageCreate`.
    Image(Arc<Image>),
    /// Live `IOSurface` ID resolved from a [`SurfaceStore`] at composite time.
    Surface(u32),
}

/// CoreAnimation layer node with geometry, visual attributes, and hierarchy.
#[derive(Clone, Debug)]
pub struct CaLayer {
    pub id: LayerId,
    pub bounds: Rect,
    pub position: Point,
    pub anchor_point: Point,
    pub contents: LayerContents,
    /// Straight (non-premultiplied) sRGB background colour.
    pub background_color: Option<Rgba>,
    pub opacity: f32,
    pub hidden: bool,
    pub opaque: bool,
    pub masks_to_bounds: bool,
    pub corner_radius: f64,
    pub border_width: f64,
    pub contents_scale: f64,
    pub z_position: f64,
    pub needs_display: bool,
    /// Monotonically increasing generation bumped on mutation or drawable present.
    pub dirty_generation: u64,
    pub superlayer: Option<LayerId>,
    pub sublayers: Vec<LayerId>,
}

impl CaLayer {
    pub fn new(id: LayerId) -> Self {
        Self {
            id,
            bounds: Rect::ZERO,
            position: Point::ZERO,
            anchor_point: Point::new(0.5, 0.5),
            contents: LayerContents::None,
            background_color: None,
            opacity: 1.0,
            hidden: false,
            opaque: false,
            masks_to_bounds: false,
            corner_radius: 0.0,
            border_width: 0.0,
            contents_scale: 1.0,
            z_position: 0.0,
            needs_display: false,
            dirty_generation: 0,
            superlayer: None,
            sublayers: Vec::new(),
        }
    }

    /// Derived `frame` computed from `position`, `anchor_point`, and `bounds.size`.
    pub fn frame(&self) -> Rect {
        let w = self.bounds.size.width;
        let h = self.bounds.size.height;
        Rect::new(self.position.x - self.anchor_point.x * w, self.position.y - self.anchor_point.y * h, w, h)
    }

    /// Update `bounds.size` and `position` to match `frame`, preserving `anchor_point`.
    pub fn set_frame(&mut self, frame: Rect) {
        self.bounds.size = frame.size;
        self.position = Point::new(
            frame.origin.x + self.anchor_point.x * frame.size.width,
            frame.origin.y + self.anchor_point.y * frame.size.height,
        );
        self.bump_dirty();
    }

    pub fn set_needs_display(&mut self) {
        self.needs_display = true;
        self.bump_dirty();
    }

    pub fn display_if_needed(&mut self) -> bool {
        let dirty = self.needs_display;
        self.needs_display = false;
        dirty
    }

    pub fn bump_dirty(&mut self) {
        self.dirty_generation = self.dirty_generation.wrapping_add(1);
    }
}

/// One frame on the [`TransactionStack`].
#[derive(Clone, Debug)]
struct TransactionFrame {
    animation_duration: f64,
    disable_actions: bool,
    dirty_layers: Vec<LayerId>,
    values: BTreeMap<String, String>,
}

impl Default for TransactionFrame {
    fn default() -> Self {
        Self { animation_duration: 0.25, disable_actions: false, dirty_layers: Vec::new(), values: BTreeMap::new() }
    }
}

/// Nested `CATransaction` state stack with dirty-layer tracking.
#[derive(Clone, Debug)]
pub struct TransactionStack {
    frames: Vec<TransactionFrame>,
    /// Dirty layers emitted by the outermost committed transaction or `flush()`.
    committed_dirty: Vec<LayerId>,
    pub commit_count: u64,
    pub flush_count: u64,
    lock_depth: u32,
}

impl Default for TransactionStack {
    fn default() -> Self {
        Self::new()
    }
}

impl TransactionStack {
    pub fn new() -> Self {
        Self {
            frames: vec![TransactionFrame::default()],
            committed_dirty: Vec::new(),
            commit_count: 0,
            flush_count: 0,
            lock_depth: 0,
        }
    }

    pub fn depth(&self) -> usize {
        self.frames.len()
    }

    pub fn begin(&mut self) {
        let next = self
            .frames
            .last()
            .map(|f| TransactionFrame {
                animation_duration: f.animation_duration,
                disable_actions: f.disable_actions,
                dirty_layers: Vec::new(),
                values: f.values.clone(),
            })
            .unwrap_or_default();
        self.frames.push(next);
    }

    /// Record a dirty layer inside the active transaction frame.
    pub fn mark_dirty(&mut self, layer: LayerId) {
        if let Some(frame) = self.frames.last_mut()
            && !frame.dirty_layers.contains(&layer)
        {
            frame.dirty_layers.push(layer);
        }
    }

    /// Commit the current transaction. Nested commits merge their dirty layers
    /// into the enclosing frame; the outermost commit publishes them into
    /// [`Self::take_committed_dirty`].
    pub fn commit(&mut self) -> Vec<LayerId> {
        self.commit_count = self.commit_count.wrapping_add(1);
        if self.frames.len() > 1 {
            let child = self.frames.pop().unwrap_or_default();
            if let Some(parent) = self.frames.last_mut() {
                for id in child.dirty_layers {
                    if !parent.dirty_layers.contains(&id) {
                        parent.dirty_layers.push(id);
                    }
                }
            }
            Vec::new()
        } else {
            let dirty = core::mem::take(&mut self.frames[0].dirty_layers);
            for &id in &dirty {
                if !self.committed_dirty.contains(&id) {
                    self.committed_dirty.push(id);
                }
            }
            dirty
        }
    }

    /// Flush all pending dirty layers from the current transaction stack.
    pub fn flush(&mut self) -> Vec<LayerId> {
        self.flush_count = self.flush_count.wrapping_add(1);
        let mut flushed = Vec::new();
        for frame in &mut self.frames {
            for id in frame.dirty_layers.drain(..) {
                if !self.committed_dirty.contains(&id) {
                    self.committed_dirty.push(id);
                }
                if !flushed.contains(&id) {
                    flushed.push(id);
                }
            }
        }
        flushed
    }

    /// Read the layers that have been committed/flushed and are awaiting composite.
    pub fn committed_dirty(&self) -> &[LayerId] {
        &self.committed_dirty
    }

    /// Drain the committed dirty list (called after compositing a frame).
    pub fn take_committed_dirty(&mut self) -> Vec<LayerId> {
        core::mem::take(&mut self.committed_dirty)
    }

    pub fn lock(&mut self) {
        self.lock_depth = self.lock_depth.saturating_add(1);
    }

    pub fn unlock(&mut self) {
        self.lock_depth = self.lock_depth.saturating_sub(1);
    }

    pub fn lock_depth(&self) -> u32 {
        self.lock_depth
    }

    pub fn animation_duration(&self) -> f64 {
        self.frames.last().map_or(0.25, |f| f.animation_duration)
    }

    pub fn set_animation_duration(&mut self, duration: f64) {
        if let Some(f) = self.frames.last_mut() {
            f.animation_duration = duration;
        }
    }

    pub fn disable_actions(&self) -> bool {
        self.frames.last().is_some_and(|f| f.disable_actions)
    }

    pub fn set_disable_actions(&mut self, disable: bool) {
        if let Some(f) = self.frames.last_mut() {
            f.disable_actions = disable;
        }
    }

    pub fn set_value(&mut self, key: &str, value: &str) {
        if let Some(f) = self.frames.last_mut() {
            f.values.insert(String::from(key), String::from(value));
        }
    }

    pub fn value_for_key(&self, key: &str) -> Option<&str> {
        self.frames.last()?.values.get(key).map(String::as_str)
    }
}

/// One drawable acquired from a `CAMetalLayer` ring, backed by an `IOSurface`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MetalDrawable {
    pub layer_id: LayerId,
    pub surface_id: u32,
    pub width: usize,
    pub height: usize,
    pub presented: bool,
}

impl MetalDrawable {
    /// Mark this drawable presented and commit its backing `IOSurface` onto its
    /// owning `CAMetalLayer` inside `tree`.
    pub fn present(&mut self, tree: &mut LayerTree) -> bool {
        if self.presented {
            return false;
        }
        if tree.present_drawable(self.layer_id, self.surface_id) {
            self.presented = true;
            true
        } else {
            false
        }
    }
}

/// Ring-buffer state for a `CAMetalLayer` attached to a [`LayerTree`].
#[derive(Clone, Debug)]
pub struct MetalLayerState {
    pub layer_id: LayerId,
    pub drawable_size: (usize, usize),
    pub max_drawables: usize,
    pub pixel_format: u32,
    pub framebuffer_only: bool,
    pub presents_with_transaction: bool,
    pub ring: Vec<u32>,
    pub next_index: usize,
    pub last_presented: Option<u32>,
    pub present_count: u64,
}

/// Manages a hierarchy of [`CaLayer`]s, a [`TransactionStack`], optional
/// `CAMetalLayer` drawable rings, and a premultiplied BGRA8 software compositor.
#[derive(Debug, Default)]
pub struct LayerTree {
    next_id: u64,
    layers: BTreeMap<LayerId, CaLayer>,
    metal_layers: BTreeMap<LayerId, MetalLayerState>,
    pub transactions: TransactionStack,
    pub committed_generation: u64,
}

impl LayerTree {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_layer(&mut self) -> LayerId {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = LayerId(self.next_id);
        self.layers.insert(id, CaLayer::new(id));
        id
    }

    pub fn get(&self, id: LayerId) -> Option<&CaLayer> {
        self.layers.get(&id)
    }

    /// Mutable access to a layer (does not automatically mark the transaction
    /// dirty; call [`Self::mark_dirty`] or use the typed setters when tracking
    /// transactions).
    pub fn get_mut(&mut self, id: LayerId) -> Option<&mut CaLayer> {
        self.layers.get_mut(&id)
    }

    pub fn remove_layer(&mut self, id: LayerId) {
        self.remove_from_superlayer(id);
        if let Some(layer) = self.layers.remove(&id) {
            for child in layer.sublayers {
                if let Some(c) = self.layers.get_mut(&child) {
                    c.superlayer = None;
                }
            }
        }
        self.metal_layers.remove(&id);
    }

    pub fn add_sublayer(&mut self, parent: LayerId, child: LayerId) {
        if parent == child || !self.layers.contains_key(&parent) || !self.layers.contains_key(&child) {
            return;
        }
        // Prevent creating a cycle where `child` is already an ancestor of `parent`.
        let mut cur = Some(parent);
        while let Some(node) = cur {
            if node == child {
                return;
            }
            cur = self.layers.get(&node).and_then(|l| l.superlayer);
        }
        self.remove_from_superlayer(child);
        if let Some(p) = self.layers.get_mut(&parent) {
            p.sublayers.push(child);
            p.bump_dirty();
        }
        if let Some(c) = self.layers.get_mut(&child) {
            c.superlayer = Some(parent);
            c.bump_dirty();
        }
        self.transactions.mark_dirty(parent);
        self.transactions.mark_dirty(child);
    }

    pub fn remove_from_superlayer(&mut self, child: LayerId) {
        let old = self.layers.get_mut(&child).and_then(|c| c.superlayer.take());
        if let Some(p_id) = old {
            if let Some(p) = self.layers.get_mut(&p_id) {
                p.sublayers.retain(|&s| s != child);
                p.bump_dirty();
            }
            self.transactions.mark_dirty(p_id);
        }
    }

    pub fn set_frame(&mut self, id: LayerId, frame: Rect) {
        if let Some(l) = self.layers.get_mut(&id) {
            l.set_frame(frame);
            self.transactions.mark_dirty(id);
        }
    }

    pub fn set_background_color(&mut self, id: LayerId, color: Option<Rgba>) {
        if let Some(l) = self.layers.get_mut(&id) {
            l.background_color = color;
            l.bump_dirty();
            self.transactions.mark_dirty(id);
        }
    }

    pub fn set_contents_image(&mut self, id: LayerId, image: Image) {
        if let Some(l) = self.layers.get_mut(&id) {
            l.contents = LayerContents::Image(Arc::new(image));
            l.bump_dirty();
            self.transactions.mark_dirty(id);
        }
    }

    pub fn set_contents_surface(&mut self, id: LayerId, surface_id: u32) {
        if let Some(l) = self.layers.get_mut(&id) {
            l.contents = LayerContents::Surface(surface_id);
            l.bump_dirty();
            self.transactions.mark_dirty(id);
        }
    }

    pub fn set_opacity(&mut self, id: LayerId, opacity: f32) {
        if let Some(l) = self.layers.get_mut(&id) {
            l.opacity = opacity;
            l.bump_dirty();
            self.transactions.mark_dirty(id);
        }
    }

    pub fn set_hidden(&mut self, id: LayerId, hidden: bool) {
        if let Some(l) = self.layers.get_mut(&id) {
            l.hidden = hidden;
            l.bump_dirty();
            self.transactions.mark_dirty(id);
        }
    }

    pub fn set_masks_to_bounds(&mut self, id: LayerId, masks: bool) {
        if let Some(l) = self.layers.get_mut(&id) {
            l.masks_to_bounds = masks;
            l.bump_dirty();
            self.transactions.mark_dirty(id);
        }
    }

    pub fn set_corner_radius(&mut self, id: LayerId, radius: f64) {
        if let Some(l) = self.layers.get_mut(&id) {
            l.corner_radius = radius.max(0.0);
            l.bump_dirty();
            self.transactions.mark_dirty(id);
        }
    }

    pub fn set_contents_scale(&mut self, id: LayerId, scale: f64) {
        if let Some(l) = self.layers.get_mut(&id) {
            l.contents_scale = if scale > 0.0 && scale.is_finite() { scale } else { 1.0 };
            l.bump_dirty();
            self.transactions.mark_dirty(id);
        }
    }

    pub fn set_z_position(&mut self, id: LayerId, z: f64) {
        if let Some(l) = self.layers.get_mut(&id) {
            l.z_position = z;
            l.bump_dirty();
            self.transactions.mark_dirty(id);
        }
    }

    pub fn mark_dirty(&mut self, id: LayerId) {
        if let Some(l) = self.layers.get_mut(&id) {
            l.bump_dirty();
            self.transactions.mark_dirty(id);
        }
    }

    pub fn begin_transaction(&mut self) {
        self.transactions.begin();
    }

    pub fn commit_transaction(&mut self) -> Vec<LayerId> {
        let committed = self.transactions.commit();
        if self.transactions.depth() == 1 && !committed.is_empty() {
            self.committed_generation = self.committed_generation.wrapping_add(1);
        }
        committed
    }

    pub fn flush_transactions(&mut self) -> Vec<LayerId> {
        let flushed = self.transactions.flush();
        if !flushed.is_empty() {
            self.committed_generation = self.committed_generation.wrapping_add(1);
        }
        flushed
    }

    /// Create a `CAMetalLayer`-backed layer with an `IOSurface` swapchain ring.
    pub fn create_metal_layer(&mut self, width: usize, height: usize, surfaces: &mut SurfaceStore) -> Option<LayerId> {
        let id = self.create_layer();
        self.set_frame(id, Rect::new(0.0, 0.0, width as f64, height as f64));
        if !self.configure_metal_layer(id, width, height, surfaces) {
            self.remove_layer(id);
            return None;
        }
        Some(id)
    }

    /// Register or resize `layer_id` as a `CAMetalLayer` backed by BGRA8
    /// `IOSurface`s in `surfaces`.
    pub fn configure_metal_layer(
        &mut self,
        layer_id: LayerId,
        width: usize,
        height: usize,
        surfaces: &mut SurfaceStore,
    ) -> bool {
        if !self.layers.contains_key(&layer_id) {
            return false;
        }
        let max_drawables = self.metal_layers.get(&layer_id).map_or(DEFAULT_METAL_DRAWABLES, |m| m.max_drawables);
        if let Some(old) = self.metal_layers.remove(&layer_id) {
            for sid in old.ring {
                surfaces.remove(sid);
            }
        }
        let mut ring = Vec::new();
        if width > 0 && height > 0 {
            ring.reserve(max_drawables);
            for _ in 0..max_drawables {
                let Some(sid) = surfaces.create_bgra8(width, height) else {
                    for id in ring {
                        surfaces.remove(id);
                    }
                    return false;
                };
                ring.push(sid);
            }
        }
        self.metal_layers.insert(
            layer_id,
            MetalLayerState {
                layer_id,
                drawable_size: (width, height),
                max_drawables,
                pixel_format: 80, // MTLPixelFormatBGRA8Unorm
                framebuffer_only: true,
                presents_with_transaction: false,
                ring,
                next_index: 0,
                last_presented: None,
                present_count: 0,
            },
        );
        true
    }

    pub fn metal_state(&self, layer_id: LayerId) -> Option<&MetalLayerState> {
        self.metal_layers.get(&layer_id)
    }

    pub fn metal_state_mut(&mut self, layer_id: LayerId) -> Option<&mut MetalLayerState> {
        self.metal_layers.get_mut(&layer_id)
    }

    /// Ensure `layer_id` has Metal state attached (defaulting to `layer.bounds.size`).
    pub fn ensure_metal_layer(&mut self, layer_id: LayerId) {
        if self.metal_layers.contains_key(&layer_id) || !self.layers.contains_key(&layer_id) {
            return;
        }
        let sz = self
            .layers
            .get(&layer_id)
            .map_or((0, 0), |l| (l.bounds.size.width.max(0.0) as usize, l.bounds.size.height.max(0.0) as usize));
        self.metal_layers.insert(
            layer_id,
            MetalLayerState {
                layer_id,
                drawable_size: sz,
                max_drawables: DEFAULT_METAL_DRAWABLES,
                pixel_format: 80,
                framebuffer_only: true,
                presents_with_transaction: false,
                ring: Vec::new(),
                next_index: 0,
                last_presented: None,
                present_count: 0,
            },
        );
    }

    /// Acquire the next `IOSurface`-backed drawable from `layer_id`'s ring.
    pub fn next_drawable(&mut self, layer_id: LayerId, surfaces: &mut SurfaceStore) -> Option<MetalDrawable> {
        self.ensure_metal_layer(layer_id);
        let state = self.metal_layers.get_mut(&layer_id)?;
        let (w, h) = state.drawable_size;
        if w == 0 || h == 0 {
            return None;
        }
        if state.ring.is_empty() {
            let count = state.max_drawables.max(1);
            for _ in 0..count {
                let sid = surfaces.create_bgra8(w, h)?;
                state.ring.push(sid);
            }
            state.next_index = 0;
        }
        let idx = state.next_index % state.ring.len();
        state.next_index = (idx + 1) % state.ring.len();
        let surface_id = state.ring[idx];
        Some(MetalDrawable { layer_id, surface_id, width: w, height: h, presented: false })
    }

    /// Commit `surface_id` onto `layer_id` and bump its dirty generation.
    pub fn present_drawable(&mut self, layer_id: LayerId, surface_id: u32) -> bool {
        let Some(state) = self.metal_layers.get_mut(&layer_id) else {
            return false;
        };
        if !state.ring.contains(&surface_id) {
            return false;
        }
        state.last_presented = Some(surface_id);
        state.present_count = state.present_count.wrapping_add(1);
        if let Some(layer) = self.layers.get_mut(&layer_id) {
            layer.contents = LayerContents::Surface(surface_id);
            layer.bump_dirty();
            self.transactions.mark_dirty(layer_id);
            true
        } else {
            false
        }
    }

    /// Root layers (`superlayer.is_none()`), stably sorted by `(z_position, id)`.
    pub fn root_layers(&self) -> Vec<LayerId> {
        let mut roots: Vec<LayerId> = self.layers.values().filter(|l| l.superlayer.is_none()).map(|l| l.id).collect();
        roots.sort_by(|a, b| {
            let za = self.layers.get(a).map_or(0.0, |l| sanitize_z(l.z_position));
            let zb = self.layers.get(b).map_or(0.0, |l| sanitize_z(l.z_position));
            za.total_cmp(&zb).then_with(|| a.cmp(b))
        });
        roots
    }

    /// Composite the full layer hierarchy into a tightly packed `width * height`
    /// premultiplied BGRA8 framebuffer (`u32::from_le_bytes([b, g, r, a])`).
    ///
    /// Layers whose contents reference an `IOSurface` ID are skipped unless a
    /// [`SurfaceStore`] is supplied via [`Self::composite_into_with_surfaces`].
    pub fn composite_into(&self, dst: &mut [u32], width: usize, height: usize) {
        self.composite_inner(dst, width, height, None, 1.0);
    }

    /// Composite the full layer hierarchy resolving `IOSurface` contents from `surfaces`.
    pub fn composite_into_with_surfaces(&self, dst: &mut [u32], width: usize, height: usize, surfaces: &SurfaceStore) {
        self.composite_inner(dst, width, height, Some(surfaces), 1.0);
    }

    /// Composite the full layer hierarchy at display scale `fb_scale` (e.g. `2.0`
    /// for HiDPI/Retina backing buffers), resolving `IOSurface` contents from `surfaces`.
    pub fn composite_into_scaled(
        &self,
        dst: &mut [u32],
        width: usize,
        height: usize,
        surfaces: Option<&SurfaceStore>,
        fb_scale: f64,
    ) {
        let scale = if fb_scale > 0.0 && fb_scale.is_finite() { fb_scale } else { 1.0 };
        self.composite_inner(dst, width, height, surfaces, scale);
    }

    /// Composite a single subtree rooted at `root_id` at display scale `fb_scale`
    /// onto `dst` (alpha-blending over existing pixels in `dst`).
    pub fn composite_subtree_scaled(
        &self,
        root_id: LayerId,
        dst: &mut [u32],
        width: usize,
        height: usize,
        surfaces: Option<&SurfaceStore>,
        fb_scale: f64,
    ) {
        if width == 0 || height == 0 || dst.len() < width.saturating_mul(height) {
            return;
        }
        let scale = if fb_scale > 0.0 && fb_scale.is_finite() { fb_scale } else { 1.0 };
        let fb_clip = Rect::new(0.0, 0.0, width as f64, height as f64);
        let root_clips: Vec<RoundedClip> = Vec::new();
        self.composite_layer(root_id, Point::ZERO, 1.0, fb_clip, &root_clips, dst, width, height, surfaces, scale);
    }

    fn composite_inner(
        &self,
        dst: &mut [u32],
        width: usize,
        height: usize,
        surfaces: Option<&SurfaceStore>,
        fb_scale: f64,
    ) {
        if width == 0 || height == 0 || dst.len() < width.saturating_mul(height) {
            return;
        }
        let fb_clip = Rect::new(0.0, 0.0, width as f64, height as f64);
        let root_clips: Vec<RoundedClip> = Vec::new();
        for root_id in self.root_layers() {
            self.composite_layer(
                root_id,
                Point::ZERO,
                1.0,
                fb_clip,
                &root_clips,
                dst,
                width,
                height,
                surfaces,
                fb_scale,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn composite_layer(
        &self,
        id: LayerId,
        parent_origin_pt: Point,
        parent_opacity: f64,
        parent_clip_px: Rect,
        rounded_clips: &[RoundedClip],
        dst: &mut [u32],
        fb_width: usize,
        fb_height: usize,
        surfaces: Option<&SurfaceStore>,
        fb_scale: f64,
    ) {
        let Some(layer) = self.layers.get(&id) else {
            return;
        };
        if layer.hidden {
            return;
        }
        let eff_opacity = clamp01(parent_opacity * f64::from(layer.opacity));
        if eff_opacity <= 0.0 {
            return;
        }

        let frame = layer.frame();
        let origin_pt = Point::new(parent_origin_pt.x + frame.origin.x, parent_origin_pt.y + frame.origin.y);
        let size_pt = frame.size;
        let rect_px = Rect::new(
            origin_pt.x * fb_scale,
            origin_pt.y * fb_scale,
            size_pt.width * fb_scale,
            size_pt.height * fb_scale,
        );
        let draw_rect_px = parent_clip_px.intersection(rect_px);

        let has_radius = layer.corner_radius > 0.0 && size_pt.width > 0.0 && size_pt.height > 0.0;
        let radius_px = if has_radius {
            (layer.corner_radius * fb_scale).min(0.5 * rect_px.size.width.min(rect_px.size.height))
        } else {
            0.0
        };
        let self_rounded = has_radius.then_some(RoundedClip { rect_px, radius_px });

        // Draw this layer's background_color and contents within `draw_rect_px`.
        if !draw_rect_px.is_null() && !draw_rect_px.is_empty() && rect_px.size.width > 0.0 && rect_px.size.height > 0.0
        {
            let x0 = (floor_f64(draw_rect_px.origin.x).max(0.0) as usize).min(fb_width);
            let y0 = (floor_f64(draw_rect_px.origin.y).max(0.0) as usize).min(fb_height);
            let x1 = (ceil_f64(draw_rect_px.origin.x + draw_rect_px.size.width).max(0.0) as usize).min(fb_width);
            let y1 = (ceil_f64(draw_rect_px.origin.y + draw_rect_px.size.height).max(0.0) as usize).min(fb_height);

            let bg_premul = layer.background_color.map(|c| c.clamp01().premultiply());
            let surface = match &layer.contents {
                LayerContents::Surface(sid) => surfaces.and_then(|s| s.get(*sid)),
                _ => None,
            };
            let image = match &layer.contents {
                LayerContents::Image(img) => Some(img.as_ref()),
                _ => None,
            };

            let c_scale =
                if layer.contents_scale > 0.0 && layer.contents_scale.is_finite() { layer.contents_scale } else { 1.0 };

            if bg_premul.is_some() || image.is_some() || surface.is_some() {
                for py in y0..y1 {
                    let cy = py as f64 + 0.5;
                    let local_pt_y = cy / fb_scale - origin_pt.y;
                    let row_off = py * fb_width;
                    for px in x0..x1 {
                        let cx = px as f64 + 0.5;
                        // Check parent rounded clips.
                        let mut mask = eff_opacity;
                        for rc in rounded_clips {
                            mask *= rc.coverage(cx, cy);
                            if mask <= 0.0 {
                                break;
                            }
                        }
                        if mask <= 0.0 {
                            continue;
                        }
                        if let Some(rc) = self_rounded {
                            mask *= rc.coverage(cx, cy);
                            if mask <= 0.0 {
                                continue;
                            }
                        }
                        let local_pt_x = cx / fb_scale - origin_pt.x;
                        let mut dst_px = unpack_bgra8(dst[row_off + px]);

                        if let Some(bg) = bg_premul {
                            dst_px = over_premul(bg.scale(mask), dst_px);
                        }
                        if let Some(img) = image
                            && let Some(src) =
                                sample_image_scaled(img, local_pt_x, local_pt_y, size_pt.width, size_pt.height, c_scale)
                        {
                            dst_px = over_premul(src.scale(mask), dst_px);
                        }
                        if let Some(surf) = surface
                            && let Some(src) = sample_surface_scaled(
                                surf,
                                local_pt_x,
                                local_pt_y,
                                size_pt.width,
                                size_pt.height,
                                c_scale,
                            )
                        {
                            dst_px = over_premul(src.scale(mask), dst_px);
                        }
                        dst[row_off + px] = pack_bgra8(dst_px);
                    }
                }
            }
        }

        if layer.sublayers.is_empty() {
            return;
        }

        let child_clip_px = if layer.masks_to_bounds { draw_rect_px } else { parent_clip_px };
        if layer.masks_to_bounds && (child_clip_px.is_null() || child_clip_px.is_empty()) {
            return;
        }

        let mut next_rounded;
        let child_rounded: &[RoundedClip] = if layer.masks_to_bounds
            && let Some(rc) = self_rounded
        {
            next_rounded = rounded_clips.to_vec();
            next_rounded.push(rc);
            &next_rounded
        } else {
            rounded_clips
        };

        let child_origin_pt = Point::new(origin_pt.x - layer.bounds.origin.x, origin_pt.y - layer.bounds.origin.y);
        let mut sorted: Vec<LayerId> = layer.sublayers.clone();
        sorted.sort_by(|a, b| {
            let za = self.layers.get(a).map_or(0.0, |l| sanitize_z(l.z_position));
            let zb = self.layers.get(b).map_or(0.0, |l| sanitize_z(l.z_position));
            za.total_cmp(&zb)
        });
        for child_id in sorted {
            self.composite_layer(
                child_id,
                child_origin_pt,
                eff_opacity,
                child_clip_px,
                child_rounded,
                dst,
                fb_width,
                fb_height,
                surfaces,
                fb_scale,
            );
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct RoundedClip {
    rect_px: Rect,
    radius_px: f64,
}

impl RoundedClip {
    /// Analytic signed-distance coverage in `0.0..=1.0` for pixel center `(cx, cy)`.
    #[inline]
    fn coverage(self, cx: f64, cy: f64) -> f64 {
        let hw = self.rect_px.size.width * 0.5;
        let hh = self.rect_px.size.height * 0.5;
        let r = self.radius_px.clamp(0.0, hw.min(hh));
        let mid_x = self.rect_px.origin.x + hw;
        let mid_y = self.rect_px.origin.y + hh;
        let qx = (cx - mid_x).abs() - (hw - r);
        let qy = (cy - mid_y).abs() - (hh - r);
        let ox = qx.max(0.0);
        let oy = qy.max(0.0);
        let d = roots::sqrt(ox * ox + oy * oy) + qx.max(qy).min(0.0) - r;
        clamp01(0.5 - d)
    }
}

#[inline]
fn sanitize_z(z: f64) -> f64 {
    if z.is_nan() { 0.0 } else { z }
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

fn sample_coords(
    local_pt_x: f64,
    local_pt_y: f64,
    bounds_w: f64,
    bounds_h: f64,
    src_w: usize,
    src_h: usize,
    contents_scale: f64,
) -> Option<(usize, usize)> {
    if src_w == 0 || src_h == 0 || bounds_w <= 0.0 || bounds_h <= 0.0 {
        return None;
    }
    let (sx, sy) = if (contents_scale - 1.0).abs() > 1e-6 {
        (local_pt_x * contents_scale, local_pt_y * contents_scale)
    } else {
        (local_pt_x / bounds_w * src_w as f64, local_pt_y / bounds_h * src_h as f64)
    };
    if sx < 0.0 || sy < 0.0 || sx >= src_w as f64 || sy >= src_h as f64 {
        return None;
    }
    let ix = (floor_f64(sx) as usize).min(src_w - 1);
    let iy = (floor_f64(sy) as usize).min(src_h - 1);
    Some((ix, iy))
}

fn sample_image_scaled(
    img: &Image,
    local_pt_x: f64,
    local_pt_y: f64,
    bounds_w: f64,
    bounds_h: f64,
    contents_scale: f64,
) -> Option<Rgba> {
    let (ix, iy) = sample_coords(local_pt_x, local_pt_y, bounds_w, bounds_h, img.width, img.height, contents_scale)?;
    Some(img.read_pixel(ix, iy, ColorSpaceKind::SRgb))
}

fn sample_surface_scaled(
    surf: &poly_iosurface::SurfaceBuffer,
    local_pt_x: f64,
    local_pt_y: f64,
    bounds_w: f64,
    bounds_h: f64,
    contents_scale: f64,
) -> Option<Rgba> {
    let (ix, iy) =
        sample_coords(local_pt_x, local_pt_y, bounds_w, bounds_h, surf.width(), surf.height(), contents_scale)?;
    let bpe = surf.bytes_per_element();
    let off = iy.saturating_mul(surf.bytes_per_row()).saturating_add(ix.saturating_mul(bpe));
    let data = surf.data();
    match bpe {
        4 if off.saturating_add(4) <= data.len() => {
            let p = &data[off..off + 4];
            let (r, g, b, a) = if surf.pixel_format() == PIXEL_FORMAT_RGBA8 {
                (p[0], p[1], p[2], p[3])
            } else {
                (p[2], p[1], p[0], p[3])
            };
            Some(Rgba::new(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0, f64::from(a) / 255.0))
        }
        1 if off < data.len() => {
            let g = f64::from(data[off]) / 255.0;
            Some(Rgba::new(g, g, g, 1.0))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::ContextState;
    use crate::geom::Size;

    fn bgra(r: u8, g: u8, b: u8, a: u8) -> u32 {
        u32::from_le_bytes([b, g, r, a])
    }

    fn ch(px: u32) -> (u8, u8, u8, u8) {
        let [b, g, r, a] = px.to_le_bytes();
        (r, g, b, a)
    }

    #[test]
    fn layer_frame_bounds_position_anchor_roundtrip() {
        let mut tree = LayerTree::new();
        let id = tree.create_layer();
        tree.set_frame(id, Rect::new(10.0, 20.0, 100.0, 40.0));
        let l = tree.get(id).unwrap();
        assert_eq!(l.bounds.size, Size::new(100.0, 40.0));
        assert_eq!(l.position, Point::new(60.0, 40.0));
        assert_eq!(l.frame(), Rect::new(10.0, 20.0, 100.0, 40.0));

        tree.get_mut(id).unwrap().anchor_point = Point::new(0.0, 0.0);
        tree.set_frame(id, Rect::new(5.0, 8.0, 50.0, 30.0));
        let l = tree.get(id).unwrap();
        assert_eq!(l.position, Point::new(5.0, 8.0));
        assert_eq!(l.frame(), Rect::new(5.0, 8.0, 50.0, 30.0));
    }

    #[test]
    fn layer_z_position_sorting_and_hidden() {
        let mut tree = LayerTree::new();
        let root = tree.create_layer();
        tree.set_frame(root, Rect::new(0.0, 0.0, 4.0, 4.0));
        tree.set_background_color(root, Some(Rgba::new(0.0, 0.0, 0.0, 1.0)));

        let front = tree.create_layer();
        tree.set_frame(front, Rect::new(0.0, 0.0, 4.0, 4.0));
        tree.set_background_color(front, Some(Rgba::new(1.0, 0.0, 0.0, 1.0)));
        tree.set_z_position(front, 10.0);

        let back = tree.create_layer();
        tree.set_frame(back, Rect::new(0.0, 0.0, 4.0, 4.0));
        tree.set_background_color(back, Some(Rgba::new(0.0, 0.0, 1.0, 1.0)));
        tree.set_z_position(back, -5.0);

        let hidden = tree.create_layer();
        tree.set_frame(hidden, Rect::new(0.0, 0.0, 4.0, 4.0));
        tree.set_background_color(hidden, Some(Rgba::new(0.0, 1.0, 0.0, 1.0)));
        tree.set_z_position(hidden, 20.0);
        tree.set_hidden(hidden, true);

        // Add front before back; z_position must still place front on top.
        tree.add_sublayer(root, front);
        tree.add_sublayer(root, back);
        tree.add_sublayer(root, hidden);

        let mut fb = vec![0u32; 16];
        tree.composite_into(&mut fb, 4, 4);
        assert!(fb.iter().all(|&p| p == bgra(255, 0, 0, 255)));

        // Hiding front reveals back (blue).
        tree.set_hidden(front, true);
        let mut fb2 = vec![0u32; 16];
        tree.composite_into(&mut fb2, 4, 4);
        assert!(fb2.iter().all(|&p| p == bgra(0, 0, 255, 255)));
    }

    #[test]
    fn layer_premultiplied_bgra8_alpha_and_opacity_blending() {
        let mut tree = LayerTree::new();
        let bg = tree.create_layer();
        tree.set_frame(bg, Rect::new(0.0, 0.0, 4.0, 4.0));
        tree.set_background_color(bg, Some(Rgba::new(0.0, 0.0, 1.0, 1.0)));

        let fg = tree.create_layer();
        tree.set_frame(fg, Rect::new(1.0, 1.0, 2.0, 2.0));
        tree.set_background_color(fg, Some(Rgba::new(1.0, 0.0, 0.0, 1.0)));
        tree.set_opacity(fg, 0.5);
        tree.add_sublayer(bg, fg);

        let mut fb = vec![0u32; 16];
        tree.composite_into(&mut fb, 4, 4);
        // Outside fg: pure blue.
        assert_eq!(fb[0], bgra(0, 0, 255, 255));
        // Inside fg: 50% red over 100% blue -> (128, 0, 128, 255).
        let (r, g, b, a) = ch(fb[4 + 1]);
        assert!((i16::from(r) - 128).abs() <= 1, "r={r}");
        assert_eq!(g, 0);
        assert!((i16::from(b) - 128).abs() <= 1, "b={b}");
        assert_eq!(a, 255);
    }

    #[test]
    fn layer_masks_to_bounds_clips_sublayers() {
        let mut tree = LayerTree::new();
        let parent = tree.create_layer();
        tree.set_frame(parent, Rect::new(2.0, 2.0, 4.0, 4.0));
        tree.set_background_color(parent, Some(Rgba::new(0.0, 0.0, 0.0, 1.0)));
        tree.set_masks_to_bounds(parent, true);

        let child = tree.create_layer();
        tree.set_frame(child, Rect::new(-2.0, -2.0, 8.0, 8.0));
        tree.set_background_color(child, Some(Rgba::new(0.0, 1.0, 0.0, 1.0)));
        tree.add_sublayer(parent, child);

        let mut fb = vec![0u32; 8 * 8];
        tree.composite_into(&mut fb, 8, 8);
        // Clipped outside [2..6, 2..6].
        assert_eq!(fb[0], 0);
        assert_eq!(fb[8 + 3], 0);
        assert_eq!(fb[6 * 8 + 3], 0);
        assert_eq!(fb[3 * 8 + 1], 0);
        assert_eq!(fb[3 * 8 + 6], 0);
        // Visible inside [2..6, 2..6].
        assert_eq!(fb[2 * 8 + 2], bgra(0, 255, 0, 255));
        assert_eq!(fb[5 * 8 + 5], bgra(0, 255, 0, 255));

        // Disabling masks_to_bounds lets child spill across full 8x8.
        tree.set_masks_to_bounds(parent, false);
        let mut fb2 = vec![0u32; 8 * 8];
        tree.composite_into(&mut fb2, 8, 8);
        assert_eq!(fb2[0], bgra(0, 255, 0, 255));
        assert_eq!(fb2[7 * 8 + 7], bgra(0, 255, 0, 255));
    }

    #[test]
    fn layer_rounded_corner_clipping_and_contents_scale() {
        let mut tree = LayerTree::new();
        let rounded = tree.create_layer();
        tree.set_frame(rounded, Rect::new(0.0, 0.0, 16.0, 16.0));
        tree.set_background_color(rounded, Some(Rgba::new(1.0, 1.0, 1.0, 1.0)));
        tree.set_corner_radius(rounded, 6.0);
        tree.set_masks_to_bounds(rounded, true);

        let mut fb = vec![0u32; 16 * 16];
        tree.composite_into(&mut fb, 16, 16);
        // Corner pixel (0, 0) clipped out; center pixel (8, 8) fully opaque.
        assert_eq!(ch(fb[0]).3, 0);
        assert_eq!(ch(fb[15 * 16 + 15]).3, 0);
        assert_eq!(fb[8 * 16 + 8], bgra(255, 255, 255, 255));

        // Verify contentsScale = 2.0 maps physical pixels directly without stretching.
        let mut tree2 = LayerTree::new();
        let l = tree2.create_layer();
        tree2.set_frame(l, Rect::new(0.0, 0.0, 4.0, 4.0));
        tree2.set_contents_scale(l, 2.0);
        // 4x4 image at contentsScale 2.0 covers only 2x2 points.
        let mut bytes = Vec::with_capacity(4 * 4 * 4);
        for y in 0..4 {
            for x in 0..4 {
                bytes.extend_from_slice(&[if x < 2 { 0 } else { 255 }, if y < 2 { 0 } else { 255 }, 255, 255]);
            }
        }
        let img = Image::from_bgra8(4, 4, 16, bytes).unwrap();
        tree2.set_contents_image(l, img);
        let mut fb2 = vec![0u32; 16];
        tree2.composite_into(&mut fb2, 4, 4);
        // Point (0.5, 0.5) -> img (1, 1); point (1.5, 1.5) -> img (3, 3); point (2.5, 0.5) -> out of bounds (transparent).
        assert_eq!(fb2[0], bgra(255, 0, 0, 255));
        assert_eq!(fb2[4 + 1], bgra(255, 255, 255, 255));
        assert_eq!(fb2[2], 0);
        assert_eq!(fb2[2 * 4], 0);
    }

    #[test]
    fn nested_catransaction_commit_merges_dirty_layers() {
        let mut tree = LayerTree::new();
        let a = tree.create_layer();
        let b = tree.create_layer();

        tree.begin_transaction();
        tree.transactions.set_animation_duration(0.5);
        tree.set_opacity(a, 0.8);

        tree.begin_transaction();
        tree.transactions.set_animation_duration(0.1);
        tree.transactions.set_disable_actions(true);
        tree.set_frame(b, Rect::new(0.0, 0.0, 10.0, 10.0));
        assert_eq!(tree.transactions.depth(), 3);
        assert!(tree.transactions.disable_actions());
        assert!(tree.commit_transaction().is_empty());
        // Restored outer transaction settings, nothing published yet.
        assert_eq!(tree.transactions.depth(), 2);
        assert!((tree.transactions.animation_duration() - 0.5).abs() < 1e-12);
        assert!(!tree.transactions.disable_actions());
        assert!(tree.transactions.committed_dirty().is_empty());

        // Still nested relative to implicit root transaction (depth 1).
        assert!(tree.commit_transaction().is_empty());
        assert_eq!(tree.transactions.depth(), 1);
        // Outermost implicit commit publishes both dirty layers.
        let dirty = tree.commit_transaction();
        assert!(dirty.contains(&a));
        assert!(dirty.contains(&b));
        assert_eq!(tree.committed_generation, 1);
        let taken = tree.transactions.take_committed_dirty();
        assert!(taken.contains(&a) && taken.contains(&b));
        assert!(tree.transactions.committed_dirty().is_empty());

        tree.set_hidden(a, true);
        let flushed = tree.flush_transactions();
        assert_eq!(flushed, vec![a]);
    }

    #[test]
    fn metal_layer_next_drawable_and_present_pixels() {
        let mut surfaces = SurfaceStore::new();
        let mut tree = LayerTree::new();
        let metal = tree.create_metal_layer(4, 4, &mut surfaces).unwrap();
        assert_eq!(tree.metal_state(metal).unwrap().ring.len(), DEFAULT_METAL_DRAWABLES);

        let mut d1 = tree.next_drawable(metal, &mut surfaces).unwrap();
        let mut d2 = tree.next_drawable(metal, &mut surfaces).unwrap();
        let d3 = tree.next_drawable(metal, &mut surfaces).unwrap();
        let d4 = tree.next_drawable(metal, &mut surfaces).unwrap();
        assert_ne!(d1.surface_id, d2.surface_id);
        assert_ne!(d2.surface_id, d3.surface_id);
        // Wraps around ring.
        assert_eq!(d1.surface_id, d4.surface_id);

        let green = bgra(0, 200, 50, 255);
        surfaces.get_mut(d1.surface_id).unwrap().fill_bgra(green);
        let gen_before = tree.get(metal).unwrap().dirty_generation;
        assert!(d1.present(&mut tree));
        assert!(!d1.present(&mut tree));
        assert!(tree.get(metal).unwrap().dirty_generation > gen_before);

        let mut fb = vec![0u32; 16];
        tree.composite_into_with_surfaces(&mut fb, 4, 4, &surfaces);
        assert!(fb.iter().all(|&p| p == green));

        // Present next drawable with a different color.
        let amber = bgra(255, 180, 0, 255);
        surfaces.get_mut(d2.surface_id).unwrap().fill_bgra(amber);
        assert!(d2.present(&mut tree));
        assert_eq!(tree.metal_state(metal).unwrap().present_count, 2);

        let mut fb2 = vec![0u32; 16];
        tree.composite_into_with_surfaces(&mut fb2, 4, 4, &surfaces);
        assert!(fb2.iter().all(|&p| p == amber));
    }

    #[test]
    fn cg_bitmap_context_to_cgimage_to_calayer_composite_bgra8() {
        // Use a 128-byte aligned row stride (matching IOSurface buffers).
        let bpr = 128;
        let mut buf = vec![0u8; 8 * bpr];
        let mut ctx = ContextState::new_bgra8(8, 8, bpr).unwrap();

        ctx.save_gstate();
        ctx.clip_to_rect(Rect::new(1.0, 1.0, 6.0, 6.0));
        ctx.set_fill_color(ColorSpaceKind::SRgb, &[1.0, 0.25, 0.5, 1.0]);
        ctx.fill_rect(&mut buf, Rect::new(0.0, 0.0, 8.0, 8.0));
        ctx.restore_gstate();

        // Clipped corner untouched; interior painted in premul BGRA8.
        assert_eq!(&buf[0..4], &[0, 0, 0, 0]);
        assert_eq!(&buf[2 * bpr + 2 * 4..2 * bpr + 2 * 4 + 4], &[0x80, 0x40, 0xff, 0xff]);

        // After restore, clipping is lifted so bottom-left (device row 7, col 0) draws green.
        ctx.set_fill_color(ColorSpaceKind::SRgb, &[0.0, 1.0, 0.0, 1.0]);
        ctx.fill_rect(&mut buf, Rect::new(0.0, 0.0, 2.0, 2.0));
        assert_eq!(&buf[7 * bpr..7 * bpr + 4], &[0x00, 0xff, 0x00, 0xff]);

        // Clear a 1x1 pixel at device row 7, col 1 (user x=1, y=0).
        ctx.clear_rect(&mut buf, Rect::new(1.0, 0.0, 1.0, 1.0));
        assert_eq!(&buf[7 * bpr + 4..7 * bpr + 8], &[0, 0, 0, 0]);

        // Snapshot into CGImage -> draw into a second BGRA8 context -> snapshot -> CALayer composite.
        let src_img = ctx.create_image(&buf);
        let mut dst_buf = vec![0u8; 8 * bpr];
        let dst_ctx = ContextState::new_bgra8(8, 8, bpr).unwrap();
        dst_ctx.draw_image(&mut dst_buf, Rect::new(0.0, 0.0, 8.0, 8.0), &src_img);
        let layer_img = dst_ctx.create_image(&dst_buf);

        let mut tree = LayerTree::new();
        let bg = tree.create_layer();
        tree.set_frame(bg, Rect::new(0.0, 0.0, 8.0, 8.0));
        tree.set_background_color(bg, Some(Rgba::new(0.0, 0.0, 0.0, 1.0)));

        let content = tree.create_layer();
        tree.set_frame(content, Rect::new(0.0, 0.0, 8.0, 8.0));
        tree.set_contents_image(content, layer_img);
        tree.add_sublayer(bg, content);

        let mut fb = vec![0u32; 8 * 8];
        tree.composite_into(&mut fb, 8, 8);

        // Corner shows opaque black background from `bg`.
        assert_eq!(fb[0], bgra(0, 0, 0, 255));
        // Interior shows the drawn CGImage pixel.
        assert_eq!(fb[2 * 8 + 2], bgra(0xff, 0x40, 0x80, 0xff));
        // Bottom-left shows green drawn after RestoreGState.
        assert_eq!(fb[7 * 8], bgra(0x00, 0xff, 0x00, 0xff));
        // Cleared pixel reveals opaque black background underneath.
        assert_eq!(fb[7 * 8 + 1], bgra(0, 0, 0, 255));
    }

    #[test]
    fn add_sublayer_rejects_cycles() {
        let mut tree = LayerTree::new();
        let a = tree.create_layer();
        let b = tree.create_layer();
        tree.add_sublayer(a, b);
        tree.add_sublayer(b, a);
        assert_eq!(tree.get(b).unwrap().superlayer, Some(a));
        assert_eq!(tree.get(a).unwrap().superlayer, None);
    }
}
