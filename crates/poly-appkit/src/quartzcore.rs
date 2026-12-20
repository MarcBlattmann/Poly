//! `QuartzCore` (`CALayer` hierarchy/property model and `CATransaction` stack).
//!
//! Covers the public surface imported by Chrome (`docs/macos/chrome-mac-imports.md`):
//! `CALayer`, `CATransaction`, `CATransform3DIdentity`,
//! `CATransform3DMakeTranslation`, filter/gravity/transaction constants.

use crate::color::Color;
use crate::geometry::{Point, Rect, Transform3D};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

pub const CA_FILTER_LINEAR: &str = "linear";
pub const CA_FILTER_NEAREST: &str = "nearest";
pub const CA_GRAVITY_TOP_LEFT: &str = "topLeft";
pub const CA_GRAVITY_RESIZE: &str = "resize";
pub const CA_TRANSACTION_DISABLE_ACTIONS: &str = "disableActions";
pub const CA_DYNAMIC_RANGE_STANDARD: &str = "standard";
pub const CA_DYNAMIC_RANGE_HIGH: &str = "high";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayerId(pub u64);

#[derive(Debug, Clone)]
pub struct Layer {
    pub id: LayerId,
    pub bounds: Rect,
    pub position: Point,
    pub anchor_point: Point,
    pub transform: Transform3D,
    pub hidden: bool,
    pub opacity: f32,
    pub opaque: bool,
    pub corner_radius: f64,
    pub border_width: f64,
    pub masks_to_bounds: bool,
    pub contents_scale: f64,
    pub contents_gravity: String,
    pub minification_filter: String,
    pub magnification_filter: String,
    pub background_color: Option<Color>,
    pub needs_display: bool,
    pub superlayer: Option<LayerId>,
    pub sublayers: Vec<LayerId>,
}

impl Layer {
    pub fn new(id: LayerId) -> Self {
        Self {
            id,
            bounds: Rect::ZERO,
            position: Point::ZERO,
            anchor_point: Point::new(0.5, 0.5),
            transform: Transform3D::IDENTITY,
            hidden: false,
            opacity: 1.0,
            opaque: false,
            corner_radius: 0.0,
            border_width: 0.0,
            masks_to_bounds: false,
            contents_scale: 1.0,
            contents_gravity: String::from(CA_GRAVITY_RESIZE),
            minification_filter: String::from(CA_FILTER_LINEAR),
            magnification_filter: String::from(CA_FILTER_LINEAR),
            background_color: None,
            needs_display: false,
            superlayer: None,
            sublayers: Vec::new(),
        }
    }

    /// Derived `frame` computed from `position`, `anchor_point`, and `bounds`.
    pub fn frame(&self) -> Rect {
        let w = self.bounds.size.width;
        let h = self.bounds.size.height;
        Rect::new(self.position.x - self.anchor_point.x * w, self.position.y - self.anchor_point.y * h, w, h)
    }

    /// `setFrame:` updates `position` and `bounds.size` preserving `anchor_point`.
    pub fn set_frame(&mut self, frame: Rect) {
        self.bounds.size = frame.size;
        self.position = Point::new(
            frame.origin.x + self.anchor_point.x * frame.size.width,
            frame.origin.y + self.anchor_point.y * frame.size.height,
        );
    }

    pub fn set_needs_display(&mut self) {
        self.needs_display = true;
    }

    pub fn display_if_needed(&mut self) -> bool {
        let dirty = self.needs_display;
        self.needs_display = false;
        dirty
    }
}

/// Manages a tree of `CALayer` objects safely by id.
#[derive(Debug, Default)]
pub struct LayerTree {
    next_id: u64,
    layers: BTreeMap<LayerId, Layer>,
}

impl LayerTree {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_layer(&mut self) -> LayerId {
        self.next_id += 1;
        let id = LayerId(self.next_id);
        self.layers.insert(id, Layer::new(id));
        id
    }

    pub fn get(&self, id: LayerId) -> Option<&Layer> {
        self.layers.get(&id)
    }

    pub fn get_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        self.layers.get_mut(&id)
    }

    pub fn add_sublayer(&mut self, parent: LayerId, child: LayerId) {
        if parent == child || !self.layers.contains_key(&parent) || !self.layers.contains_key(&child) {
            return;
        }
        self.remove_from_superlayer(child);
        if let Some(p) = self.layers.get_mut(&parent) {
            p.sublayers.push(child);
        }
        if let Some(c) = self.layers.get_mut(&child) {
            c.superlayer = Some(parent);
        }
    }

    pub fn remove_from_superlayer(&mut self, child: LayerId) {
        let old = self.layers.get_mut(&child).and_then(|c| c.superlayer.take());
        if let Some(p_id) = old
            && let Some(p) = self.layers.get_mut(&p_id)
        {
            p.sublayers.retain(|&s| s != child);
        }
    }
}

/// One frame in the `CATransaction` stack.
#[derive(Debug, Clone)]
struct TransactionFrame {
    animation_duration: f64,
    disable_actions: bool,
    values: BTreeMap<String, String>,
}

impl Default for TransactionFrame {
    fn default() -> Self {
        Self { animation_duration: 0.25, disable_actions: false, values: BTreeMap::new() }
    }
}

/// `CATransaction` class state stack.
#[derive(Debug)]
pub struct TransactionStack {
    frames: Vec<TransactionFrame>,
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
        Self { frames: alloc::vec![TransactionFrame::default()], commit_count: 0, flush_count: 0, lock_depth: 0 }
    }

    pub fn depth(&self) -> usize {
        self.frames.len()
    }

    pub fn begin(&mut self) {
        let next = self.frames.last().cloned().unwrap_or_default();
        self.frames.push(next);
    }

    pub fn commit(&mut self) {
        if self.frames.len() > 1 {
            self.frames.pop();
        }
        self.commit_count += 1;
    }

    pub fn flush(&mut self) {
        self.flush_count += 1;
    }

    pub fn lock(&mut self) {
        self.lock_depth += 1;
    }

    pub fn unlock(&mut self) {
        self.lock_depth = self.lock_depth.saturating_sub(1);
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
