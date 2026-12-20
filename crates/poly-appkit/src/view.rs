//! `NSView`, `NSControl`, `NSButton`, `NSCell`, and `NSTextField` models
//! matching the committed spec sheets in `specs/macos/AppKit.framework/`.

use crate::appearance::AppearanceId;
use crate::color::{Color, SystemColor};
use crate::font::Font;
use crate::geometry::{AlignmentOptions, Point, Rect, Size};
use crate::window::{WindowId, WindowOrderingMode};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

/// `NSAutoresizingMaskOptions` (`<AppKit/NSView.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AutoresizingMask(pub u64);

impl AutoresizingMask {
    pub const NOT_SIZABLE: u64 = 0;
    pub const MIN_X_MARGIN: u64 = 1;
    pub const WIDTH_SIZABLE: u64 = 2;
    pub const MAX_X_MARGIN: u64 = 4;
    pub const MIN_Y_MARGIN: u64 = 8;
    pub const HEIGHT_SIZABLE: u64 = 16;
    pub const MAX_Y_MARGIN: u64 = 32;

    #[inline]
    pub const fn contains(self, flag: u64) -> bool {
        (self.0 & flag) != 0
    }
}

/// `NSViewLayerContentsRedrawPolicy` (`<AppKit/NSView.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum LayerContentsRedrawPolicy {
    Never = 0,
    OnSetNeedsDisplay = 1,
    DuringViewResize = 2,
    BeforeViewResize = 3,
    Crossfade = 4,
}

/// `NSControlSize` (`<AppKit/NSCell.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u64)]
pub enum ControlSize {
    Regular = 0,
    Small = 1,
    Mini = 2,
    Large = 3,
}

/// `NSControlStateValue` (`<AppKit/NSCell.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum ControlStateValue {
    Mixed = -1,
    Off = 0,
    On = 1,
}

impl ControlStateValue {
    /// Clamps any integer state according to `objc:NSControl.performClick:`.
    /// Values other than `0`/`1` clamp to `1`, except negative values become
    /// `-1` when `allows_mixed` is true.
    pub const fn clamp(raw: i64, allows_mixed: bool) -> Self {
        if raw == 0 {
            Self::Off
        } else if raw < 0 && allows_mixed {
            Self::Mixed
        } else {
            Self::On
        }
    }
}

/// `NSBezelStyle` constants (`<AppKit/NSButtonCell.h>`).
pub mod bezel_style {
    pub const AUTOMATIC: u64 = 0;
    pub const PUSH: u64 = 1;
    pub const ROUNDED: u64 = 1;
    pub const FLEXIBLE_PUSH: u64 = 2;
    pub const REGULAR_SQUARE: u64 = 2;
    pub const DISCLOSURE: u64 = 5;
    pub const SHADOWLESS_SQUARE: u64 = 6;
    pub const CIRCULAR: u64 = 7;
    pub const TEXTURED_SQUARE: u64 = 8;
    pub const HELP_BUTTON: u64 = 9;
    pub const SMALL_SQUARE: u64 = 10;
    pub const TEXTURED_ROUNDED: u64 = 11;
    pub const ROUND_RECT: u64 = 12;
    pub const RECESSED: u64 = 13;
    pub const ROUNDED_DISCLOSURE: u64 = 14;
    pub const INLINE: u64 = 15;
}

/// `NSLineBreakMode` (`<AppKit/NSParagraphStyle.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u64)]
pub enum LineBreakMode {
    ByWordWrapping = 0,
    ByCharWrapping = 1,
    ByClipping = 2,
    ByTruncatingHead = 3,
    ByTruncatingTail = 4,
    ByTruncatingMiddle = 5,
}

/// `NSTextAlignment` (`<AppKit/NSText.h>`, x86-64 values).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u64)]
pub enum TextAlignment {
    Left = 0,
    Right = 1,
    Center = 2,
    Justified = 3,
    Natural = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ViewId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewError {
    /// Adding a view to itself or creating a cycle raises `NSInvalidArgumentException`.
    HierarchyCycle,
    NotFound,
}

/// A single `NSView` node in a [`ViewTree`].
#[derive(Debug, Clone)]
pub struct View {
    pub id: ViewId,
    pub frame: Rect,
    pub bounds: Rect,
    pub flipped: bool,
    pub hidden: bool,
    pub alpha_value: f64,
    pub autoresizing_mask: AutoresizingMask,
    pub translates_autoresizing_mask_into_constraints: bool,
    pub needs_display: bool,
    pub pending_dirty_rect: Option<Rect>,
    pub wants_layer: bool,
    pub layer_id: Option<u64>,
    pub layer_hosted: bool,
    pub overrides_draw_rect: bool,
    pub opaque: bool,
    pub clips_to_bounds: bool,
    pub background_color: Option<Color>,
    pub corner_radius: f64,
    pub accepts_first_responder: bool,
    pub tag: i64,
    pub superview: Option<ViewId>,
    pub subviews: Vec<ViewId>,
    pub window_id: Option<WindowId>,
    pub appearance_override: Option<AppearanceId>,
    /// Scale ratio cached for `setFrameSize:` (`frame.size / bounds.size`).
    bounds_scale_x: f64,
    bounds_scale_y: f64,
}

impl View {
    /// `-[NSView initWithFrame:]`. Standardizes negative sizes automatically.
    pub fn new(id: ViewId, frame: Rect) -> Self {
        let f = frame.standardize();
        Self {
            id,
            frame: f,
            bounds: Rect::new(0.0, 0.0, f.size.width, f.size.height),
            flipped: false,
            hidden: false,
            alpha_value: 1.0,
            autoresizing_mask: AutoresizingMask(0),
            translates_autoresizing_mask_into_constraints: true,
            needs_display: false,
            pending_dirty_rect: None,
            wants_layer: false,
            layer_id: None,
            layer_hosted: false,
            overrides_draw_rect: false,
            opaque: false,
            clips_to_bounds: false,
            background_color: None,
            corner_radius: 0.0,
            accepts_first_responder: false,
            tag: -1,
            superview: None,
            subviews: Vec::new(),
            window_id: None,
            appearance_override: None,
            bounds_scale_x: 1.0,
            bounds_scale_y: 1.0,
        }
    }

    pub fn layer_contents_redraw_policy(&self) -> LayerContentsRedrawPolicy {
        if self.overrides_draw_rect {
            LayerContentsRedrawPolicy::DuringViewResize
        } else {
            LayerContentsRedrawPolicy::OnSetNeedsDisplay
        }
    }

    pub fn wants_update_layer(&self) -> bool {
        !self.overrides_draw_rect
    }

    /// `-[NSView setFrameOrigin:]` — never modifies `bounds`.
    pub fn set_frame_origin(&mut self, origin: Point) {
        self.frame.origin = origin;
    }

    /// `-[NSView setFrameSize:]` — updates `bounds.size` preserving existing
    /// scale factor, leaving `bounds.origin` untouched.
    pub fn set_frame_size(&mut self, size: Size) -> (f64, f64) {
        let dx = size.width - self.frame.size.width;
        let dy = size.height - self.frame.size.height;
        self.frame.size = size;
        let bw = if self.bounds_scale_x > 0.0 { size.width / self.bounds_scale_x } else { size.width };
        let bh = if self.bounds_scale_y > 0.0 { size.height / self.bounds_scale_y } else { size.height };
        self.bounds.size = Size::new(bw, bh);
        (dx, dy)
    }

    /// `-[NSView setBoundsOrigin:]` — moves coordinate system without changing `frame`.
    pub fn set_bounds_origin(&mut self, origin: Point) {
        self.bounds.origin = origin;
    }

    /// `-[NSView setBoundsSize:]` — keeps `frame` unchanged and updates scale.
    pub fn set_bounds_size(&mut self, size: Size) {
        self.bounds.size = size;
        self.bounds_scale_x = if size.width != 0.0 { self.frame.size.width / size.width } else { 1.0 };
        self.bounds_scale_y = if size.height != 0.0 { self.frame.size.height / size.height } else { 1.0 };
    }

    /// `-[NSView setBounds:]`.
    pub fn set_bounds(&mut self, bounds: Rect) {
        self.set_bounds_origin(bounds.origin);
        self.set_bounds_size(bounds.size);
    }

    /// `-[NSView setNeedsDisplay:]`.
    /// Spec observation: `setNeedsDisplay:NO` after `YES` does NOT cancel a
    /// pending draw!
    pub fn set_needs_display(&mut self, flag: bool) {
        if flag {
            self.needs_display = true;
            self.pending_dirty_rect = Some(self.bounds);
        }
    }

    /// `-[NSView setNeedsDisplayInRect:]`. Clips to bounds; empty result does
    /// not schedule a draw; multiple rects union into one pending rect.
    pub fn set_needs_display_in_rect(&mut self, rect: Rect) {
        let clipped = rect.intersection(self.bounds);
        if clipped.is_empty() {
            return;
        }
        self.needs_display = true;
        self.pending_dirty_rect = Some(match self.pending_dirty_rect {
            Some(prev) => prev.union(clipped),
            None => clipped,
        });
    }

    /// `-[NSView displayIfNeeded]`. Returns the dirty rect to draw if pending,
    /// and clears `needs_display`.
    pub fn display_if_needed(&mut self) -> Option<Rect> {
        if !self.needs_display || self.hidden {
            return None;
        }
        let rect = self.pending_dirty_rect.take()?;
        self.needs_display = false;
        Some(rect)
    }

    /// `-[NSView setWantsLayer:]`.
    pub fn set_wants_layer(&mut self, wants: bool, next_layer_id: &mut u64) {
        self.wants_layer = wants;
        if wants {
            if self.layer_id.is_none() {
                *next_layer_id += 1;
                self.layer_id = Some(*next_layer_id);
                self.layer_hosted = false;
            }
        } else if !self.layer_hosted {
            self.layer_id = None;
        }
    }

    /// `-[NSView setLayer:]` (layer-hosting view: `wantsLayer` stays unchanged).
    pub fn set_hosted_layer(&mut self, layer_id: Option<u64>) {
        self.layer_id = layer_id;
        self.layer_hosted = layer_id.is_some();
    }

    /// Applies autoresizing rules for a parent size delta `(dx, dy)`.
    pub fn apply_autoresizing(&mut self, dx: f64, dy: f64) {
        let m = self.autoresizing_mask;
        let flex_min_x = m.contains(AutoresizingMask::MIN_X_MARGIN);
        let flex_w = m.contains(AutoresizingMask::WIDTH_SIZABLE);
        let flex_min_y = m.contains(AutoresizingMask::MIN_Y_MARGIN);
        let flex_h = m.contains(AutoresizingMask::HEIGHT_SIZABLE);

        let x_parts = (flex_min_x as u8) + (flex_w as u8);
        if x_parts == 1 {
            if flex_min_x {
                self.frame.origin.x += dx;
            } else {
                self.frame.size.width += dx;
            }
        } else if x_parts == 2 {
            self.frame.origin.x += dx * 0.5;
            self.frame.size.width += dx * 0.5;
        }

        let y_parts = (flex_min_y as u8) + (flex_h as u8);
        if y_parts == 1 {
            if flex_min_y {
                self.frame.origin.y += dy;
            } else {
                self.frame.size.height += dy;
            }
        } else if y_parts == 2 {
            self.frame.origin.y += dy * 0.5;
            self.frame.size.height += dy * 0.5;
        }

        self.bounds.size = Size::new(
            if self.bounds_scale_x > 0.0 { self.frame.size.width / self.bounds_scale_x } else { self.frame.size.width },
            if self.bounds_scale_y > 0.0 {
                self.frame.size.height / self.bounds_scale_y
            } else {
                self.frame.size.height
            },
        );
    }

    /// Backing coordinate helpers (`convert*:toBacking`, `convert*:fromBacking`,
    /// `backingAlignedRect:options:`).
    pub fn convert_point_to_backing(&self, pt: Point, scale: f64) -> Point {
        Point::new(pt.x * scale, pt.y * scale)
    }

    pub fn convert_size_to_backing(&self, size: Size, scale: f64) -> Size {
        Size::new(size.width * scale, size.height * scale)
    }

    pub fn convert_size_from_backing(&self, size: Size, scale: f64) -> Size {
        let inv = if scale > 0.0 { 1.0 / scale } else { 1.0 };
        Size::new(size.width * inv, size.height * inv)
    }

    pub fn convert_rect_to_backing(&self, rect: Rect, scale: f64) -> Rect {
        rect.scale(scale, scale)
    }

    pub fn backing_aligned_rect(&self, rect: Rect, scale: f64, options: AlignmentOptions) -> Rect {
        rect.backing_aligned(scale, options)
    }

    /// Converts a point in `self`'s bounds space into its superview's space.
    pub fn point_to_superview(&self, pt: Point, superview_flipped: bool) -> Point {
        let sx = self.bounds_scale_x;
        let sy = self.bounds_scale_y;
        let bx = (pt.x - self.bounds.origin.x) * sx;
        let by = (pt.y - self.bounds.origin.y) * sy;
        let local_y = if self.flipped != superview_flipped { self.frame.size.height - by } else { by };
        Point::new(self.frame.origin.x + bx, self.frame.origin.y + local_y)
    }

    /// Converts a point from `self`'s superview space into `self`'s bounds space.
    pub fn point_from_superview(&self, pt: Point, superview_flipped: bool) -> Point {
        let sx = if self.bounds_scale_x != 0.0 { self.bounds_scale_x } else { 1.0 };
        let sy = if self.bounds_scale_y != 0.0 { self.bounds_scale_y } else { 1.0 };
        let rx = pt.x - self.frame.origin.x;
        let ry = pt.y - self.frame.origin.y;
        let local_y = if self.flipped != superview_flipped { self.frame.size.height - ry } else { ry };
        Point::new(rx / sx + self.bounds.origin.x, local_y / sy + self.bounds.origin.y)
    }
}

/// Arena managing an `NSView` hierarchy cleanly without raw pointer cycles.
#[derive(Debug, Default)]
pub struct ViewTree {
    next_id: u64,
    next_layer_id: u64,
    views: BTreeMap<ViewId, View>,
}

impl ViewTree {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_view(&mut self, frame: Rect) -> ViewId {
        self.next_id += 1;
        let id = ViewId(self.next_id);
        self.views.insert(id, View::new(id, frame));
        id
    }

    pub fn get(&self, id: ViewId) -> Option<&View> {
        self.views.get(&id)
    }

    pub fn get_mut(&mut self, id: ViewId) -> Option<&mut View> {
        self.views.get_mut(&id)
    }

    pub fn set_wants_layer(&mut self, id: ViewId, wants: bool) {
        let next = &mut self.next_layer_id;
        if let Some(v) = self.views.get_mut(&id) {
            v.set_wants_layer(wants, next);
        }
    }

    /// Sets a view's window recursively across its subtree.
    pub fn set_subtree_window(&mut self, root: ViewId, window_id: Option<WindowId>) {
        let mut stack = alloc::vec![root];
        while let Some(id) = stack.pop() {
            if let Some(v) = self.views.get_mut(&id) {
                v.window_id = window_id;
                stack.extend(v.subviews.iter().copied());
            }
        }
    }

    /// `-[NSView isDescendantOf:]` (true for `child == ancestor`).
    pub fn is_descendant_of(&self, child: ViewId, ancestor: ViewId) -> bool {
        let mut cur = Some(child);
        while let Some(id) = cur {
            if id == ancestor {
                return true;
            }
            cur = self.views.get(&id).and_then(|v| v.superview);
        }
        false
    }

    /// `-[NSView ancestorSharedWithView:]`.
    pub fn ancestor_shared_with(&self, a: ViewId, b: ViewId) -> Option<ViewId> {
        let mut cur = Some(a);
        while let Some(id) = cur {
            if self.is_descendant_of(b, id) {
                return Some(id);
            }
            cur = self.views.get(&id).and_then(|v| v.superview);
        }
        None
    }

    /// `-[NSView addSubview:]`.
    pub fn add_subview(&mut self, parent: ViewId, child: ViewId) -> Result<(), ViewError> {
        self.add_subview_positioned(parent, child, WindowOrderingMode::Above, None)
    }

    /// `-[NSView addSubview:positioned:relativeTo:]`.
    pub fn add_subview_positioned(
        &mut self,
        parent: ViewId,
        child: ViewId,
        place: WindowOrderingMode,
        other: Option<ViewId>,
    ) -> Result<(), ViewError> {
        if !self.views.contains_key(&parent) || !self.views.contains_key(&child) {
            return Err(ViewError::NotFound);
        }
        if parent == child || self.is_descendant_of(parent, child) {
            return Err(ViewError::HierarchyCycle);
        }
        self.remove_from_superview(child);
        let parent_win = self.views.get(&parent).and_then(|v| v.window_id);
        if let Some(p) = self.views.get_mut(&parent) {
            match (place, other) {
                (WindowOrderingMode::Below, Some(rel)) => {
                    let idx = p.subviews.iter().position(|&s| s == rel).unwrap_or(0);
                    p.subviews.insert(idx, child);
                }
                (WindowOrderingMode::Above, Some(rel)) => {
                    if let Some(idx) = p.subviews.iter().position(|&s| s == rel) {
                        p.subviews.insert(idx + 1, child);
                    } else {
                        p.subviews.push(child);
                    }
                }
                _ => p.subviews.push(child),
            }
        }
        if let Some(c) = self.views.get_mut(&child) {
            c.superview = Some(parent);
        }
        self.set_subtree_window(child, parent_win);
        Ok(())
    }

    /// `-[NSView removeFromSuperview]`.
    pub fn remove_from_superview(&mut self, child: ViewId) {
        let old_parent = self.views.get_mut(&child).and_then(|v| v.superview.take());
        if let Some(p_id) = old_parent
            && let Some(p) = self.views.get_mut(&p_id)
        {
            p.subviews.retain(|&s| s != child);
        }
        self.set_subtree_window(child, None);
    }

    /// Resizes a view and propagates autoresizing masks to its direct subviews.
    pub fn resize_view(&mut self, id: ViewId, new_size: Size) {
        let (dx, dy, children) = {
            let Some(v) = self.views.get_mut(&id) else {
                return;
            };
            let (dx, dy) = v.set_frame_size(new_size);
            (dx, dy, v.subviews.clone())
        };
        for child in children {
            if let Some(cv) = self.views.get_mut(&child) {
                cv.apply_autoresizing(dx, dy);
            }
        }
    }

    /// `-[NSView viewWithTag:]` (checks self first, then subviews).
    pub fn view_with_tag(&self, root: ViewId, tag: i64) -> Option<ViewId> {
        let v = self.views.get(&root)?;
        if v.tag == tag {
            return Some(root);
        }
        for &sub in &v.subviews {
            if let Some(found) = self.view_with_tag(sub, tag) {
                return Some(found);
            }
        }
        None
    }

    /// Converts a point from `from` view's coordinate space to `to` view's space
    /// (or window content coordinates when `to` is `None`).
    pub fn convert_point(&self, pt: Point, from: ViewId, to: Option<ViewId>) -> Point {
        let Some(to_id) = to else {
            // Walk up to the root (window coordinates are unflipped bottom-left).
            let mut cur_pt = pt;
            let mut cur_id = from;
            while let Some(v) = self.views.get(&cur_id) {
                let sup_flipped = v.superview.and_then(|s| self.views.get(&s)).is_some_and(|s| s.flipped);
                if v.superview.is_none() {
                    if v.flipped {
                        cur_pt.y = v.frame.size.height - cur_pt.y;
                    }
                    break;
                }
                cur_pt = v.point_to_superview(cur_pt, sup_flipped);
                cur_id = v.superview.unwrap();
            }
            return cur_pt;
        };

        let Some(common) = self.ancestor_shared_with(from, to_id) else {
            // Spec quirk: no common ancestor still flips y across flippedness.
            let from_v = &self.views[&from];
            let to_v = &self.views[&to_id];
            let y = if from_v.flipped != to_v.flipped { from_v.frame.size.height - pt.y } else { pt.y };
            return Point::new(pt.x, y);
        };

        let mut p = pt;
        let mut cur = from;
        while cur != common {
            let v = &self.views[&cur];
            let sup = v.superview.unwrap();
            let sup_flipped = self.views[&sup].flipped;
            p = v.point_to_superview(p, sup_flipped);
            cur = sup;
        }
        let mut path_down = Vec::new();
        let mut d = to_id;
        while d != common {
            path_down.push(d);
            d = self.views[&d].superview.unwrap();
        }
        for id in path_down.into_iter().rev() {
            let v = &self.views[&id];
            let sup_flipped = self.views[&v.superview.unwrap()].flipped;
            p = v.point_from_superview(p, sup_flipped);
        }
        p
    }

    /// Converts a rectangle from `from` view's space to `to` view's space.
    ///
    /// Preserves the spec quirk: converting a rectangle between views with NO
    /// common superview does NOT flip `y`.
    pub fn convert_rect(&self, rect: Rect, from: ViewId, to: Option<ViewId>) -> Rect {
        if let Some(to_id) = to
            && self.ancestor_shared_with(from, to_id).is_none()
        {
            return rect;
        }
        let p1 = self.convert_point(rect.origin, from, to);
        let p2 = self.convert_point(Point::new(rect.max_x(), rect.max_y()), from, to);
        let r = Rect::new(p1.x, p1.y, p2.x - p1.x, p2.y - p1.y);
        r.standardize()
    }

    /// Layer-backed draw traversal order matching `objc:NSView.drawRect:`:
    /// root first, then visible subviews in reverse `subviews` order, each
    /// child subtree immediately after its parent.
    pub fn draw_order(&self, root: ViewId) -> Vec<ViewId> {
        let mut order = Vec::new();
        self.collect_draw_order(root, &mut order);
        order
    }

    fn collect_draw_order(&self, id: ViewId, out: &mut Vec<ViewId>) {
        let Some(v) = self.views.get(&id) else {
            return;
        };
        if v.hidden {
            return;
        }
        out.push(id);
        for &sub in v.subviews.iter().rev() {
            self.collect_draw_order(sub, out);
        }
    }
}

/// `NSButton` state model (spec sheets `objc:NSButton.@title`,
/// `objc:NSButton.@bezelStyle`, `objc:NSControl.sizeToFit`,
/// `objc:NSControl.performClick:`).
#[derive(Debug, Clone)]
pub struct Button {
    pub frame: Rect,
    pub title: String,
    pub alternate_title: String,
    pub bezel_style: u64,
    pub bordered: bool,
    pub enabled: bool,
    pub highlighted: bool,
    pub transparent: bool,
    pub allows_mixed_state: bool,
    pub state: ControlStateValue,
    pub control_size: ControlSize,
    pub alignment: TextAlignment,
    pub font: Font,
    pub continuous: bool,
    pub tag: i64,
    pub key_equivalent: String,
    pub target_alive: bool,
    pub action_name: Option<String>,
    pub send_action_mask: u64,
    pub is_checkbox: bool,
    pub is_radio: bool,
}

impl Button {
    /// `-[NSButton initWithFrame:]` defaults.
    pub fn new(frame: Rect) -> Self {
        Self {
            frame: frame.standardize(),
            title: String::from("Button"),
            alternate_title: String::new(),
            bezel_style: bezel_style::AUTOMATIC,
            bordered: true,
            enabled: true,
            highlighted: false,
            transparent: false,
            allows_mixed_state: false,
            state: ControlStateValue::Off,
            control_size: ControlSize::Regular,
            alignment: TextAlignment::Center,
            font: Font::system_font(13.0),
            continuous: false,
            tag: -1,
            key_equivalent: String::new(),
            target_alive: false,
            action_name: None,
            send_action_mask: 4, // mouse up default
            is_checkbox: false,
            is_radio: false,
        }
    }

    pub fn with_title(title: &str, has_target: bool, action: Option<&str>) -> Self {
        let mut b = Self::new(Rect::ZERO);
        b.title = String::from(title);
        b.target_alive = has_target;
        b.action_name = action.map(String::from);
        b.size_to_fit();
        b
    }

    pub fn checkbox(title: &str) -> Self {
        let mut b = Self::with_title(title, false, None);
        b.bezel_style = bezel_style::REGULAR_SQUARE;
        b.is_checkbox = true;
        b.size_to_fit();
        b
    }

    pub fn radio_button(title: &str) -> Self {
        let mut b = Self::with_title(title, false, None);
        b.is_radio = true;
        b.size_to_fit();
        b
    }

    pub fn set_state_raw(&mut self, raw: i64) {
        self.state = ControlStateValue::clamp(raw, self.allows_mixed_state);
    }

    /// `-[NSControl sendActionOn:]` returns previous mask and stores `mask`.
    pub fn send_action_on(&mut self, mask: u64) -> u64 {
        let prev = self.send_action_mask;
        self.send_action_mask = mask;
        prev
    }

    /// `-[NSControl performClick:]`.
    /// Returns `Some(action)` if an action was dispatched to a live target.
    pub fn perform_click(&mut self) -> Option<String> {
        if !self.enabled {
            return None;
        }
        self.state = match self.state {
            ControlStateValue::Off => ControlStateValue::On,
            ControlStateValue::On => ControlStateValue::Off,
            ControlStateValue::Mixed => ControlStateValue::On,
        };
        self.highlighted = false;
        if self.target_alive { self.action_name.clone() } else { None }
    }

    /// `-[NSControl sendAction:to:]` works even when disabled.
    pub fn send_action_to(&self, action: Option<&str>, target_alive: bool) -> bool {
        target_alive && action.is_some()
    }

    /// Intrinsic content size (mirrors the spec relationships across styles
    /// and control sizes).
    pub fn intrinsic_content_size(&self) -> Size {
        if self.is_checkbox || self.is_radio {
            return Size::new(self.font.measure_text_width(&self.title) + 22.0, 16.0);
        }
        if !self.bordered {
            return Size::new(self.font.measure_text_width(&self.title) + 4.0, 16.0);
        }
        if self.bezel_style == bezel_style::DISCLOSURE {
            return Size::new(13.0, 13.0);
        }
        if self.bezel_style == bezel_style::HELP_BUTTON || self.bezel_style == bezel_style::ROUNDED_DISCLOSURE {
            return Size::new(24.0, 24.0);
        }
        let (pad_x, height) = match self.control_size {
            ControlSize::Mini => (8.0, 16.0),
            ControlSize::Small => (16.0, 20.0),
            ControlSize::Regular => (24.0, 24.0),
            ControlSize::Large => (28.0, 28.0),
        };
        Size::new(self.font.measure_text_width(&self.title) + pad_x, height)
    }

    /// `-[NSView fittingSize]` — width rounded up to whole points.
    pub fn fitting_size(&self) -> Size {
        let s = self.intrinsic_content_size();
        Size::new(crate::math::ceil(s.width), s.height)
    }

    /// `-[NSControl sizeToFit]` — keeps origin fixed.
    pub fn size_to_fit(&mut self) {
        self.frame.size = self.intrinsic_content_size();
    }
}

/// Delegate callbacks emitted during `NSTextField` editing sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextDelegateEvent {
    ShouldBegin,
    DidBegin,
    DidChange,
    ShouldEnd,
    DidEnd,
}

/// `NSTextField` model (spec sheets `objc:NSControl.initWithFrame:`,
/// `objc:NSControl.@stringValue`, `objc:NSTextField.@editable`).
#[derive(Debug, Clone)]
pub struct TextField {
    pub frame: Rect,
    pub string_value: String,
    pub placeholder_string: Option<String>,
    pub editable: bool,
    pub selectable: bool,
    pub enabled: bool,
    pub bezeled: bool,
    pub bordered: bool,
    pub draws_background: bool,
    pub tag: i64,
    pub continuous: bool,
    pub font: Font,
    pub text_color: Color,
    pub background_color: Color,
    pub line_break_mode: LineBreakMode,
    pub alignment: TextAlignment,
    pub is_editing: bool,
    pub has_typed_in_session: bool,
    pub delegate_events: Vec<TextDelegateEvent>,
}

impl TextField {
    /// `-[NSTextField initWithFrame:]`.
    pub fn new(frame: Rect) -> Self {
        Self {
            frame: frame.standardize(),
            string_value: String::new(),
            placeholder_string: None,
            editable: true,
            selectable: true,
            enabled: true,
            bezeled: true,
            bordered: false,
            draws_background: true,
            tag: 0,
            continuous: false,
            font: Font::system_font(13.0),
            text_color: Color::catalog(SystemColor::ControlText),
            background_color: Color::catalog(SystemColor::TextBackground),
            line_break_mode: LineBreakMode::ByWordWrapping,
            alignment: TextAlignment::Left,
            is_editing: false,
            has_typed_in_session: false,
            delegate_events: Vec::new(),
        }
    }

    /// `+[NSTextField labelWithString:]`.
    pub fn label_with_string(text: &str) -> Self {
        let font = Font::system_font(13.0);
        let width = font.measure_text_width(text) + 4.0;
        let lines = text.lines().count().max(1) as f64;
        Self {
            frame: Rect::new(0.0, 0.0, width, 16.0 * lines),
            string_value: String::from(text),
            placeholder_string: None,
            editable: false,
            selectable: false,
            enabled: true,
            bezeled: false,
            bordered: false,
            draws_background: false,
            tag: 0,
            continuous: false,
            font,
            text_color: Color::catalog(SystemColor::Label),
            background_color: Color::CLEAR,
            line_break_mode: LineBreakMode::ByClipping,
            alignment: TextAlignment::Natural,
            is_editing: false,
            has_typed_in_session: false,
            delegate_events: Vec::new(),
        }
    }

    /// `+[NSTextField wrappingLabelWithString:]`.
    pub fn wrapping_label_with_string(text: &str) -> Self {
        let mut lbl = Self::label_with_string(text);
        lbl.selectable = true;
        lbl.line_break_mode = LineBreakMode::ByWordWrapping;
        lbl
    }

    /// `+[NSTextField textFieldWithString:]`.
    pub fn text_field_with_string(text: &str) -> Self {
        let font = Font::system_font(13.0);
        let width = font.measure_text_width(text) + 12.0;
        let mut tf = Self::new(Rect::new(0.0, 0.0, width, 24.0));
        tf.string_value = String::from(text);
        tf.line_break_mode = LineBreakMode::ByClipping;
        tf
    }

    /// `setEditable:` coupled state rule from spec sheet.
    pub fn set_editable(&mut self, editable: bool) {
        self.editable = editable;
        self.selectable = editable;
    }

    /// `setSelectable:` coupled state rule from spec sheet.
    pub fn set_selectable(&mut self, selectable: bool) {
        self.selectable = selectable;
        if !selectable {
            self.editable = false;
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// `acceptsFirstResponder` is YES iff editable AND enabled.
    pub fn accepts_first_responder(&self) -> bool {
        self.editable && self.enabled
    }

    /// Numeric parsing (`intValue`, `integerValue`, `doubleValue`, `floatValue`).
    pub fn double_value(&self) -> f64 {
        let s = self.string_value.trim_start();
        let bytes = s.as_bytes();
        let mut end = 0;
        if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
            end += 1;
        }
        let mut saw_digit = false;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            saw_digit = true;
            end += 1;
        }
        if end < bytes.len() && bytes[end] == b'.' {
            end += 1;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                saw_digit = true;
                end += 1;
            }
        }
        if saw_digit && end < bytes.len() && (bytes[end] == b'e' || bytes[end] == b'E') {
            let mut exp_end = end + 1;
            if exp_end < bytes.len() && (bytes[exp_end] == b'+' || bytes[exp_end] == b'-') {
                exp_end += 1;
            }
            let mut exp_digits = false;
            while exp_end < bytes.len() && bytes[exp_end].is_ascii_digit() {
                exp_digits = true;
                exp_end += 1;
            }
            if exp_digits {
                end = exp_end;
            }
        }
        if !saw_digit {
            return 0.0;
        }
        s[..end].parse::<f64>().unwrap_or(0.0)
    }

    pub fn int_value(&self) -> i32 {
        self.double_value() as i32
    }

    pub fn integer_value(&self) -> i64 {
        self.double_value() as i64
    }

    pub fn float_value(&self) -> f32 {
        self.double_value() as f32
    }

    pub fn set_int_value(&mut self, v: i32) {
        self.string_value = alloc::format!("{v}");
    }

    pub fn set_integer_value(&mut self, v: i64) {
        self.string_value = alloc::format!("{v}");
    }

    pub fn set_double_value(&mut self, v: f64) {
        self.string_value = alloc::format!("{v}");
    }

    pub fn set_float_value(&mut self, v: f32) {
        self.string_value = alloc::format!("{v}");
    }

    /// Starts field-editor session (focusing emits no delegate events).
    pub fn begin_focus(&mut self) -> bool {
        if !self.accepts_first_responder() {
            return false;
        }
        self.is_editing = true;
        self.has_typed_in_session = false;
        true
    }

    /// Simulates `insertText:` on the field editor.
    pub fn insert_text(&mut self, text: &str) {
        if !self.is_editing {
            return;
        }
        if !self.has_typed_in_session {
            self.has_typed_in_session = true;
            self.delegate_events.push(TextDelegateEvent::ShouldBegin);
            self.delegate_events.push(TextDelegateEvent::DidBegin);
        }
        self.string_value = String::from(text);
        self.delegate_events.push(TextDelegateEvent::DidChange);
    }

    /// Ends editing (`makeFirstResponder:nil` or `endEditingFor:`).
    pub fn end_editing(&mut self) {
        if !self.is_editing {
            return;
        }
        if self.has_typed_in_session {
            self.delegate_events.push(TextDelegateEvent::ShouldEnd);
        }
        self.delegate_events.push(TextDelegateEvent::DidEnd);
        self.is_editing = false;
        self.has_typed_in_session = false;
    }
}

/// `NSBoxType` (`<AppKit/NSBox.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u64)]
pub enum BoxType {
    Primary = 0,
    Separator = 2,
    Custom = 4,
}

/// `NSBox` model (titled container box or horizontal/vertical separator rule).
#[derive(Debug, Clone)]
pub struct BoxView {
    pub frame: Rect,
    pub title: String,
    pub box_type: BoxType,
    pub border_width: f64,
    pub corner_radius: f64,
    pub fill_color: Color,
    pub border_color: Color,
    pub title_font: Font,
    pub transparent: bool,
}

impl BoxView {
    pub fn new(frame: Rect) -> Self {
        Self {
            frame: frame.standardize(),
            title: String::new(),
            box_type: BoxType::Primary,
            border_width: 1.0,
            corner_radius: 4.0,
            fill_color: Color::catalog(SystemColor::ControlBackground),
            border_color: Color::catalog(SystemColor::Separator),
            title_font: Font::system_font(11.0),
            transparent: false,
        }
    }

    pub fn separator(frame: Rect) -> Self {
        Self {
            box_type: BoxType::Separator,
            border_width: 1.0,
            corner_radius: 0.0,
            transparent: true,
            ..Self::new(frame)
        }
    }

    pub fn custom(frame: Rect, fill_color: Color, border_color: Color, corner_radius: f64) -> Self {
        Self { box_type: BoxType::Custom, fill_color, border_color, corner_radius, ..Self::new(frame) }
    }
}

/// `NSBorderType` (`<AppKit/NSView.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u64)]
pub enum BorderType {
    None = 0,
    Line = 1,
    Bezel = 2,
    Groove = 3,
}

/// `NSScrollView` model (clipped viewport with document offset and scrollbars).
#[derive(Debug, Clone)]
pub struct ScrollView {
    pub frame: Rect,
    pub document_size: Size,
    pub content_offset: Point,
    pub has_vertical_scroller: bool,
    pub has_horizontal_scroller: bool,
    pub draws_background: bool,
    pub background_color: Color,
    pub border_type: BorderType,
}

impl ScrollView {
    pub fn new(frame: Rect) -> Self {
        let f = frame.standardize();
        Self {
            frame: f,
            document_size: f.size,
            content_offset: Point::ZERO,
            has_vertical_scroller: true,
            has_horizontal_scroller: false,
            draws_background: true,
            background_color: Color::catalog(SystemColor::TextBackground),
            border_type: BorderType::Bezel,
        }
    }

    /// Clamped scroll offset within `[0, max(0, document_size - frame.size)]`.
    pub fn clamped_offset(&self) -> Point {
        let max_x = crate::math::max(0.0, self.document_size.width - self.frame.size.width);
        let max_y = crate::math::max(0.0, self.document_size.height - self.frame.size.height);
        Point::new(
            crate::math::clamp(self.content_offset.x, 0.0, max_x),
            crate::math::clamp(self.content_offset.y, 0.0, max_y),
        )
    }
}

/// `NSVisualEffectMaterial` subset (`<AppKit/NSVisualEffectView.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i64)]
pub enum VisualEffectMaterial {
    #[default]
    WindowBackground = 12,
    Sidebar = 7,
    Popover = 6,
    HudWindow = 13,
    UnderWindowBackground = 21,
}

/// `NSVisualEffectBlendingMode` (`<AppKit/NSVisualEffectView.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i64)]
pub enum VisualEffectBlendingMode {
    #[default]
    BehindWindow = 0,
    WithinWindow = 1,
}

/// `NSVisualEffectView` model backed by `poly_cg::glass::GlassMaterial`.
#[derive(Debug, Clone)]
pub struct VisualEffectView {
    pub frame: Rect,
    pub material: VisualEffectMaterial,
    pub blending_mode: VisualEffectBlendingMode,
    pub emphasized: bool,
    pub active: bool,
    pub corner_radius: f64,
}

impl VisualEffectView {
    pub fn new(frame: Rect, material: VisualEffectMaterial) -> Self {
        Self {
            frame: frame.standardize(),
            material,
            blending_mode: VisualEffectBlendingMode::BehindWindow,
            emphasized: false,
            active: true,
            corner_radius: 10.0,
        }
    }

    pub fn to_glass_material(&self, dark: bool, scale: f64) -> poly_cg::glass::GlassMaterial {
        use poly_cg::glass::GlassMaterial;
        let mut mat = match self.material {
            VisualEffectMaterial::Sidebar => GlassMaterial::sidebar(dark),
            VisualEffectMaterial::Popover => GlassMaterial::popover(dark),
            VisualEffectMaterial::HudWindow => GlassMaterial::hud(dark),
            VisualEffectMaterial::WindowBackground | VisualEffectMaterial::UnderWindowBackground => {
                GlassMaterial::regular(dark)
            }
        };
        mat.corner_radius = self.corner_radius.max(0.0) * scale;
        mat.blur_radius = crate::math::round(mat.blur_radius as f64 * scale).max(0.0) as usize;
        mat.refraction_strength *= scale;
        if !self.active {
            mat.tint_rgba.a = (mat.tint_rgba.a + 0.18).min(0.92);
            mat.saturation = 1.0;
        } else if self.emphasized {
            mat.saturation = (mat.saturation + 0.1).min(1.5);
        }
        mat
    }
}

/// `NSGlassEffectViewStyle` (macOS Liquid Glass surface style).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i64)]
pub enum GlassEffectStyle {
    #[default]
    Regular = 0,
    Clear = 1,
    Sidebar = 2,
    Hud = 3,
    Popover = 4,
}

/// `NSGlassEffectView` model backed by `poly_cg::glass::GlassMaterial`.
#[derive(Debug, Clone)]
pub struct GlassEffectView {
    pub frame: Rect,
    pub style: GlassEffectStyle,
    pub corner_radius: f64,
    pub tint_color: Option<Color>,
    pub blur_radius_override: Option<usize>,
    pub refraction_strength_override: Option<f64>,
}

impl GlassEffectView {
    pub fn new(frame: Rect, style: GlassEffectStyle) -> Self {
        Self {
            frame: frame.standardize(),
            style,
            corner_radius: 14.0,
            tint_color: None,
            blur_radius_override: None,
            refraction_strength_override: None,
        }
    }

    pub fn to_glass_material(&self, dark: bool, scale: f64) -> poly_cg::glass::GlassMaterial {
        use poly_cg::glass::GlassMaterial;
        let mut mat = match self.style {
            GlassEffectStyle::Regular => GlassMaterial::regular(dark),
            GlassEffectStyle::Clear => GlassMaterial::clear(dark),
            GlassEffectStyle::Sidebar => GlassMaterial::sidebar(dark),
            GlassEffectStyle::Hud => GlassMaterial::hud(dark),
            GlassEffectStyle::Popover => GlassMaterial::popover(dark),
        };
        mat.corner_radius = self.corner_radius.max(0.0) * scale;
        let base_blur = self.blur_radius_override.unwrap_or(mat.blur_radius);
        mat.blur_radius = crate::math::round(base_blur as f64 * scale).max(0.0) as usize;
        let base_refr = self.refraction_strength_override.unwrap_or(mat.refraction_strength);
        mat.refraction_strength = base_refr * scale;
        if let Some(tint) = self.tint_color {
            mat.tint_rgba = crate::render::color_to_cg(tint, dark);
        }
        mat
    }
}
