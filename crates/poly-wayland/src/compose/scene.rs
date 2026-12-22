//! The scene: windows in z-order with what they show, and the damage —
//! the parts of the output that must be drawn again.

use super::frame::{BORDER, FrameLayout, PhysFrame, TITLE_HEIGHT, Theme};
use super::glass::{GlassCache, GlassRegion};
use super::text::{BitmapFont, TextRenderer};
use super::{Framebuffer, Rect, Scale};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Damage beyond this many rectangles collapses into their bounding box.
const MAX_DAMAGE_RECTS: usize = 16;

/// A window of the scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowId(pub u32);

/// How a buffer maps onto its surface besides the buffer scale: the
/// buffer transform (`wl_surface.set_buffer_transform`, a
/// `wl_output.transform` the client already applied, which the compositor
/// undoes) and a viewport (`wp_viewport`: a source rectangle cropped from
/// the surface and the size it is shown at).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// `wl_output.transform`, 0 to 7: 90° steps counter-clockwise, 4 and
    /// up flipped around the vertical axis first.
    pub transform: u32,
    /// The source rectangle in surface coordinates before the viewport
    /// scales them, in 1/256 logical pixels (`wl_fixed`): x, y, width,
    /// height. `None`: all of the surface.
    pub source: Option<(i32, i32, i32, i32)>,
    /// The size shown, logical. `None`: the source's size.
    pub destination: Option<(i32, i32)>,
}

impl View {
    /// Nothing but the buffer scale.
    pub fn is_identity(&self) -> bool {
        *self == View::default()
    }

    /// The buffer pixels that show rectangle `r` of the surface (surface
    /// coordinates, as `wl_surface.damage` gives them), for a buffer of
    /// `width` × `height` pixels at buffer scale `scale`: the viewport's
    /// scaling and cropping undone, then the buffer scale, then the
    /// transform (wayland.xml and viewporter.xml: a buffer is transformed,
    /// scaled, cropped to the source and scaled to the destination, in that
    /// order). Rounded outwards and clipped to the buffer, so a rectangle
    /// larger than the surface gives all of the buffer that is shown.
    ///
    /// With a viewport the buffer scale alone is not the answer: a client
    /// drawing for a 2× output with `wp_fractional_scale_v1` attaches a
    /// buffer of scale 1 twice the destination's size, and surface
    /// rectangle 0,0 1000×600 is then all 2000×1200 buffer pixels.
    pub fn buffer_rect(&self, r: Rect, width: i32, height: i32, scale: i32) -> Rect {
        let s = i64::from(scale.max(1));
        let (tw, th) = if self.transform & 1 != 0 { (height, width) } else { (width, height) };
        if tw <= 0 || th <= 0 || r.width <= 0 || r.height <= 0 {
            return Rect::default();
        }
        let (tw, th) = (i64::from(tw), i64::from(th));
        // The source in 1/256 logical pixels, and the surface's size.
        let (sx, sy, sw, sh) = match self.source {
            Some((x, y, w, h)) => (i64::from(x), i64::from(y), i64::from(w), i64::from(h)),
            None => (0, 0, tw * 256 / s, th * 256 / s),
        };
        let (dw, dh) = match self.destination {
            Some((w, h)) => (i64::from(w), i64::from(h)),
            None => (sw >> 8, sh >> 8),
        };
        if sw <= 0 || sh <= 0 || dw <= 0 || dh <= 0 {
            return Rect::default();
        }
        // One axis: surface edges `a..b` of a surface `d` long showing
        // `len` 1/256 pixels from `from`, as pixel edges of `t` pixels.
        let axis = |a: i64, b: i64, d: i64, from: i64, len: i64, t: i64| {
            let (a, b) = (a.clamp(0, d), b.clamp(0, d));
            let den = d * 256;
            let low = ((from * d + a * len) * s).div_euclid(den);
            let high = ((from * d + b * len) * s + den - 1).div_euclid(den);
            (low.clamp(0, t), high.clamp(0, t))
        };
        let (x, y) = (i64::from(r.x), i64::from(r.y));
        let (u0, u1) = axis(x, x + i64::from(r.width), dw, sx, sw, tw);
        let (v0, v1) = axis(y, y + i64::from(r.height), dh, sy, sh, th);
        if u0 >= u1 || v0 >= v1 {
            return Rect::default();
        }
        // The transform undone: the two corner pixels, wherever they land.
        let (tw, th) = (tw as i32, th as i32);
        let (ax, ay) = buffer_point(self.transform, u0 as i32, v0 as i32, tw, th);
        let (bx, by) = buffer_point(self.transform, u1 as i32 - 1, v1 as i32 - 1, tw, th);
        Rect::from_edges(ax.min(bx), ay.min(by), ax.max(bx) + 1, ay.max(by) + 1)
    }

    /// The surface rectangle (logical pixels of the surface, before it is placed) that shows
    /// buffer rectangle `r` of a `width` × `height` buffer at buffer scale `scale`: the inverse of
    /// [`View::buffer_rect`], so a client's damage can be redrawn where it shows and not over its
    /// whole surface. The transform undone, then the buffer scale, then cropped to the source and
    /// scaled to the destination (wayland.xml, viewporter.xml). Rounded outwards; through a
    /// scaling that is not a whole number of buffer pixels per logical pixel (a fractional scale,
    /// a destination unlike the source) one logical pixel more on every side, for the filter that
    /// draws it. Clipped to the surface.
    pub fn logical_rect(&self, r: Rect, width: i32, height: i32, scale: i32) -> Rect {
        let s = i64::from(scale.max(1));
        let (tw, th) = if self.transform & 1 != 0 { (height, width) } else { (width, height) };
        let r = r.intersect(&Rect::new(0, 0, width, height));
        if tw <= 0 || th <= 0 || r.is_empty() {
            return Rect::default();
        }
        // The buffer rectangle's corners in surface orientation (the transform undone).
        let (ax, ay) = surface_point(self.transform, r.x, r.y, tw, th);
        let (bx, by) = surface_point(self.transform, r.x + r.width - 1, r.y + r.height - 1, tw, th);
        let (u0, u1) = (i64::from(ax.min(bx)), i64::from(ax.max(bx)) + 1);
        let (v0, v1) = (i64::from(ay.min(by)), i64::from(ay.max(by)) + 1);
        let (ltw, lth) = (i64::from(tw), i64::from(th));
        // The source in 1/256 logical pixels, and the destination's size.
        let (sx, sy, sw, sh) = match self.source {
            Some((x, y, w, h)) => (i64::from(x), i64::from(y), i64::from(w), i64::from(h)),
            None => (0, 0, ltw * 256 / s, lth * 256 / s),
        };
        let (dw, dh) = match self.destination {
            Some((w, h)) => (i64::from(w), i64::from(h)),
            None => (sw >> 8, sh >> 8),
        };
        if sw <= 0 || sh <= 0 || dw <= 0 || dh <= 0 {
            return Rect::default();
        }
        // One axis: buffer pixel edges `a..b` (each 256/s of a logical pixel) inside a source
        // `from` + `len` (1/256 pixels) shown `d` logical pixels long.
        let axis = |a: i64, b: i64, from: i64, len: i64, d: i64| {
            let den = len * s;
            let low = ((a * 256 - from * s) * d).div_euclid(den);
            let high = ((b * 256 - from * s) * d + den - 1).div_euclid(den);
            // Whole buffer pixels per logical pixel, or whole logical pixels per buffer pixel:
            // an exact mapping; else the filter's pixel.
            let whole = (len * s) % (d * 256) == 0 || (d * 256) % (len * s) == 0;
            let exact = whole && (from * s) % 256 == 0;
            let pad = i64::from(!exact);
            ((low - pad).clamp(0, d), (high + pad).clamp(0, d))
        };
        let (x0, x1) = axis(u0, u1, sx, sw, dw);
        let (y0, y1) = axis(v0, v1, sy, sh, dh);
        if x0 >= x1 || y0 >= y1 {
            return Rect::default();
        }
        Rect::from_edges(x0 as i32, y0 as i32, x1 as i32, y1 as i32)
    }
}

/// Where buffer pixel (`x`, `y`) of a buffer the client drew with `transform` applied is on the
/// surface (in buffer pixels, the transform undone, a `w` × `h` surface): the inverse of
/// [`buffer_point`].
pub fn surface_point(transform: u32, x: i32, y: i32, w: i32, h: i32) -> (i32, i32) {
    let (u, v) = match transform & 3 {
        0 => (x, y),
        1 => (w - 1 - y, x),
        2 => (w - 1 - x, h - 1 - y),
        _ => (y, h - 1 - x),
    };
    let u = if transform & 4 != 0 { w - 1 - u } else { u };
    (u, v)
}

/// Where surface pixel (`u`, `v`) of a `w` × `h` surface (both in buffer
/// pixels, the transform undone) is in a buffer the client drew with
/// `transform` applied (wayland.xml's `wl_output.transform`: flip around
/// the vertical axis, then turn counter-clockwise).
pub fn buffer_point(transform: u32, u: i32, v: i32, w: i32, h: i32) -> (i32, i32) {
    let u = if transform & 4 != 0 { w - 1 - u } else { u };
    match transform & 3 {
        0 => (u, v),
        1 => (v, w - 1 - u),
        2 => (w - 1 - u, h - 1 - v),
        _ => (h - 1 - v, u),
    }
}

/// What a window shows: `width` × `height` premultiplied `0xAARRGGBB`
/// pixels, row by row, drawn at `1 / scale` logical pixels each (the
/// surface's buffer scale), through its [`View`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Content {
    pub width: u32,
    pub height: u32,
    pub scale: u32,
    pub pixels: Vec<u32>,
    pub view: View,
    /// Enlarged to a larger output scale with a bilinear filter rather than
    /// nearest neighbour (a Windows app's window that draws at 100 %, ADR 0219).
    pub smooth: bool,
    /// Every pixel is opaque, as the content's owner knows (false when it does not): shown pixel
    /// for pixel, it hides what is below it, which is then not drawn (ADR 0232).
    pub opaque: bool,
}

impl Content {
    /// The buffer's size with the transform undone, in buffer pixels.
    pub fn transformed_size(&self) -> (u32, u32) {
        if self.view.transform & 1 != 0 { (self.height, self.width) } else { (self.width, self.height) }
    }

    /// The content's size in logical pixels: the viewport's destination,
    /// else its source's size, else the transformed buffer over its scale.
    pub fn logical_size(&self) -> (i32, i32) {
        if self.width == 0 || self.height == 0 {
            return (0, 0);
        }
        if let Some(d) = self.view.destination {
            return d;
        }
        if let Some((_, _, w, h)) = self.view.source {
            return (w >> 8, h >> 8);
        }
        let s = self.scale.max(1);
        let (w, h) = self.transformed_size();
        ((w / s) as i32, (h / s) as i32)
    }

    /// The buffer pixel shown at physical pixel (`x`, `y`) of a picture of
    /// the content `dw` × `dh` physical pixels large (nearest neighbour).
    pub fn sample(&self, x: i32, y: i32, dw: i32, dh: i32) -> u32 {
        let s = i64::from(self.scale.max(1));
        let (tw, th) = self.transformed_size();
        let (tw, th) = (i64::from(tw), i64::from(th));
        if tw == 0 || th == 0 {
            return 0;
        }
        // The source in 1/256 logical pixels.
        let (sx, sy, sw, sh) = match self.view.source {
            Some((x, y, w, h)) => (i64::from(x), i64::from(y), i64::from(w), i64::from(h)),
            None => (0, 0, tw * 256 / s, th * 256 / s),
        };
        let (dw, dh) = (i64::from(dw.max(1)), i64::from(dh.max(1)));
        // A client drawing for a fractional scale (a viewport, a buffer of
        // scale 1) has a buffer of the rounded size, and the rectangle it
        // is shown in is rounded by its edges: they differ by one pixel at
        // most. Map pixel to pixel then, rather than skip or repeat a column
        // in the middle of the window (ADR 0179).
        let (u, v) = if s == 1 && self.view.source.is_none() && (tw - dw).abs() <= 1 && (th - dh).abs() <= 1 {
            (i64::from(x).clamp(0, tw - 1) as i32, i64::from(y).clamp(0, th - 1) as i32)
        } else {
            // The pixel's centre in surface coordinates, then in buffer pixels.
            let su = sx + (2 * i64::from(x) + 1) * sw / (2 * dw);
            let sv = sy + (2 * i64::from(y) + 1) * sh / (2 * dh);
            ((su * s / 256).clamp(0, tw - 1) as i32, (sv * s / 256).clamp(0, th - 1) as i32)
        };
        let (bx, by) = buffer_point(self.view.transform, u, v, tw as i32, th as i32);
        let i = by as usize * self.width as usize + bx as usize;
        self.pixels.get(i).copied().unwrap_or(0)
    }
}

/// What the pointer looks like ([`Scene::set_cursor_look`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CursorLook {
    /// Poly's arrow.
    #[default]
    Arrow,
    /// A client's cursor surface (`wl_pointer.set_cursor`): its content,
    /// with the hot spot at (`hx`, `hy`) logical pixels into it.
    Image { content: Content, hx: i32, hy: i32 },
    /// No cursor (`set_cursor` with no surface).
    Hidden,
    /// The arrow with a spinner: an app is starting (ADR 0167). The number
    /// is the spinner's picture, `0..BUSY_PHASES`.
    Busy(u8),
    /// A named look of Poly's own (ADR 0234): the hand, the I-beam, the resize arrows. Never
    /// [`NamedCursor::Arrow`] or [`NamedCursor::Progress`] (those are `Arrow` and `Busy`).
    Named(super::NamedCursor),
}

/// The composed picture of what lies behind a window (the layers below it
/// and the windows under it, without the window itself): what a material
/// like Liquid Glass samples and blurs. Physical pixels of [`Backdrop::rect`],
/// rows of `xrgb8888`, kept up to date as frames are drawn: the renderer
/// draws each damaged rectangle bottom to top, so just before it draws the
/// window the framebuffer holds exactly what is behind it there, and that
/// part is copied. Nothing is drawn twice for it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Backdrop {
    rect: Rect,
    pixels: Vec<u32>,
    /// What changed since [`Scene::take_backdrop_damage`], physical.
    damage: Vec<Rect>,
    /// Bumped whenever the captured pixels or backdrop geometry change.
    generation: u64,
}

impl Backdrop {
    /// Where the picture is on the output, physical: the window's extent
    /// (frame included), cut to the output.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// Monotonic generation counter incremented when captured pixels change.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Rows of [`Backdrop::rect`]'s width, `xrgb8888`.
    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    /// The pixel at output position (`x`, `y`), physical, as `0xRRGGBB`.
    pub fn pixel(&self, x: i32, y: i32) -> Option<u32> {
        if !self.rect.contains(x, y) {
            return None;
        }
        let i = (y - self.rect.y) as usize * self.rect.width as usize + (x - self.rect.x) as usize;
        Some(self.pixels[i] & 0x00ff_ffff)
    }

    /// Take over the part `clip` (inside `rect`) of what `fb` holds.
    pub(crate) fn capture(&mut self, fb: &mut dyn Framebuffer, clip: Rect) {
        let r = clip.intersect(&self.rect);
        if r.is_empty() {
            return;
        }
        let w = self.rect.width as usize;
        let mut changed = false;
        for y in r.y..r.bottom() {
            let src = &fb.row_mut(y as u32)[r.x as usize..r.right() as usize];
            let at = (y - self.rect.y) as usize * w + (r.x - self.rect.x) as usize;
            let dst = &mut self.pixels[at..at + r.width as usize];
            if dst != src {
                dst.copy_from_slice(src);
                changed = true;
            }
        }
        if changed {
            self.generation = self.generation.wrapping_add(1).max(1);
        }
        add_damage(&mut self.damage, r);
    }

    /// Follow the window to `rect`: a new, black picture if it moved or
    /// changed size (the scene damaged all of it then, so the frame being
    /// drawn fills it in).
    pub(crate) fn follow(&mut self, rect: Rect) {
        if rect != self.rect {
            self.rect = rect;
            self.pixels = vec![0xff00_0000; rect.width.max(0) as usize * rect.height.max(0) as usize];
            self.damage.clear();
            self.generation = self.generation.wrapping_add(1).max(1);
        }
    }
}

/// Add `r` to a damage list: dropped if covered, covering ones replaced,
/// the bounding box past [`MAX_DAMAGE_RECTS`].
fn add_damage(list: &mut Vec<Rect>, mut r: Rect) {
    if r.is_empty() {
        return;
    }
    let area = |r: Rect| u64::from(r.width.max(0) as u32) * u64::from(r.height.max(0) as u32);
    let economical_union = |a: Rect, b: Rect| {
        let union = a.union(&b);
        let exact = area(a).saturating_add(area(b)).saturating_sub(area(a.intersect(&b)));
        area(union) <= exact.saturating_add(exact / 8)
    };

    let mut i = 0;
    while i < list.len() {
        let existing = list[i];
        if existing.intersect(&r) == r {
            return;
        }
        if r.intersect(&existing) == existing || economical_union(existing, r) {
            r = r.union(&existing);
            list.swap_remove(i);
            // The enlarged rectangle may now cheaply absorb an earlier one.
            i = 0;
        } else {
            i += 1;
        }
    }
    list.push(r);
    if list.len() > MAX_DAMAGE_RECTS {
        let all = list.iter().fold(Rect::default(), |a, d| a.union(d));
        *list = vec![all];
    }
}

/// A window: a surface's content at a position, maybe in a frame.
#[derive(Clone, Debug)]
pub struct Window {
    id: WindowId,
    /// What the server knows the window as.
    owner: u64,
    /// The content's top-left corner, logical.
    x: i32,
    y: i32,
    content: Content,
    decorated: bool,
    title: String,
    active: bool,
    /// The visible bounds inside the content (xdg window geometry).
    geometry: Option<Rect>,
    /// The window it is part of (a subsurface's parent, a popup's): it
    /// moves and is raised with it.
    parent: Option<WindowId>,
    /// Minimized: kept, not drawn (ADR 0117).
    hidden: bool,
    /// Maximized or tiled: the frame shows a restore button.
    maximized: bool,
    /// Corner radius (logical px) for a compositor-drawn drop shadow under an
    /// unframed client-drawn window (e.g. macOS `FULL_SIZE_CONTENT_VIEW`). `0`
    /// disables the shadow.
    own_frame_shadow_radius: u32,
    /// Per-window behind-window Liquid Glass backdrop regions (logical px).
    glass_regions: Vec<GlassRegion>,
}

impl Window {
    /// Minimized (not drawn, not hit).
    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// Maximized or tiled (the frame's middle button restores).
    pub fn is_maximized(&self) -> bool {
        self.maximized
    }

    /// Logical corner radius for an unframed window's compositor shadow (`0` = none).
    pub fn own_frame_shadow_radius(&self) -> u32 {
        self.own_frame_shadow_radius
    }

    /// Behind-window Liquid Glass regions active on this window.
    pub fn glass_regions(&self) -> &[GlassRegion] {
        &self.glass_regions
    }

    pub fn id(&self) -> WindowId {
        self.id
    }

    pub fn owner(&self) -> u64 {
        self.owner
    }

    pub fn position(&self) -> (i32, i32) {
        (self.x, self.y)
    }

    pub fn content(&self) -> &Content {
        &self.content
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn is_decorated(&self) -> bool {
        self.decorated
    }

    /// The window this one is part of, if any ([`Scene::set_parent`]).
    pub fn parent(&self) -> Option<WindowId> {
        self.parent
    }

    /// A window without content is not drawn, frame included; nor is a
    /// minimized one.
    pub fn is_visible(&self) -> bool {
        let (w, h) = self.content.logical_size();
        w > 0 && h > 0 && !self.hidden
    }

    /// The content's rectangle, logical.
    pub fn surface_rect(&self) -> Rect {
        let (w, h) = self.content.logical_size();
        Rect::new(self.x, self.y, w, h)
    }

    /// The visible bounds, logical: the geometry (clamped to the content)
    /// or all of the content.
    pub fn bounds(&self) -> Rect {
        let surface = self.surface_rect();
        match self.geometry {
            Some(g) => {
                let g = g.translate(self.x, self.y).intersect(&surface);
                if g.is_empty() { surface } else { g }
            }
            None => surface,
        }
    }

    pub(crate) fn frame(&self) -> Option<FrameLayout> {
        self.decorated.then(|| FrameLayout::around(self.bounds()))
    }

    /// Where the window is drawn on an output of scale `s`, in physical
    /// pixels (ADR 0179): the visible bounds' corner is the converted
    /// logical one and their size the converted logical size (what a client
    /// drawing at that scale made its buffer), the surface is placed by its
    /// distance from the bounds and the frame is laid out around them with
    /// the same border and title bar wherever the window is. At a whole
    /// scale this is every logical coordinate times the scale.
    pub(crate) fn placed(&self, s: Scale) -> Placed {
        let (surface, bounds) = (self.surface_rect(), self.bounds());
        let b = Rect::new(s.px(bounds.x), s.px(bounds.y), s.px(bounds.width), s.px(bounds.height));
        let sf = Rect::new(
            b.x - s.px(bounds.x - surface.x),
            b.y - s.px(bounds.y - surface.y),
            s.px(surface.width),
            s.px(surface.height),
        );
        Placed { surface: sf, bounds: b, frame: self.frame().map(|f| f.physical(b, s)) }
    }

    /// Everything the window draws on, logical.
    pub fn extent(&self) -> Rect {
        if !self.is_visible() {
            return Rect::default();
        }
        let surface = self.surface_rect();
        match self.frame() {
            Some(f) => surface.union(&f.outer),
            None => surface,
        }
    }
}

/// A window in physical pixels ([`Window::placed`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Placed {
    /// The content's rectangle.
    pub surface: Rect,
    /// The visible bounds.
    pub bounds: Rect,
    pub frame: Option<PhysFrame>,
}

/// What is at a point of the output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// No window.
    Desktop,
    /// A window's content, at (`x`, `y`) in its surface's coordinates.
    Surface {
        window: WindowId,
        x: i32,
        y: i32,
    },
    TitleBar(WindowId),
    Close(WindowId),
    Border(WindowId),
    /// The title bar's maximize (or restore) button.
    Maximize(WindowId),
    /// The title bar's minimize button.
    Minimize(WindowId),
}

/// Where new toplevels go ([`Scene::place`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Placement {
    /// From the work area's top left, each new window a step further.
    #[default]
    Cascade,
    /// The first window centred in the work area, the next ones a step
    /// down and right of the centre (the shell's choice, ADR 0107).
    Centered,
}

/// The software cursor's side, logical (the arrow fits in it).
pub const CURSOR_SIZE: (i32, i32) = (12, 19);
/// The busy pointer's size, logical: the arrow and its spinner at the
/// lower right ([`CursorLook::Busy`]).
pub const BUSY_SIZE: (i32, i32) = (27, 28);
/// How many pictures the spinner turns through.
pub const BUSY_PHASES: u8 = 16;

/// Windows bottom to top on one output.
#[derive(Debug)]
pub struct Scene {
    /// The output in physical pixels, and its scale.
    width: u32,
    height: u32,
    scale: Scale,
    windows: Vec<Window>,
    /// Physical pixels to draw again.
    damage: Vec<Rect>,
    theme: Theme,
    text: Box<dyn TextRenderer>,
    next_id: u32,
    placed: u32,
    placement: Placement,
    /// Logical rows at the top kept free of windows (the shell's ridge).
    reserved_top: i32,
    /// The software cursor's hot spot, logical, if it is shown.
    cursor: Option<(i32, i32)>,
    cursor_look: CursorLook,
    /// The cursor theme's pictures (ADR 0252); without them Poly's own.
    cursor_theme: Option<alloc::sync::Arc<super::CursorTheme>>,
    /// The windows whose backdrop is kept ([`Scene::set_backdrop`]).
    backdrops: BTreeMap<WindowId, Backdrop>,
    /// Windows that explicitly requested [`Scene::set_backdrop`] (independent of glass regions).
    explicit_backdrops: Vec<WindowId>,
    /// The windows' blurred shadows, kept from one frame to the next.
    shadows: super::paint::ShadowCache,
    /// Cached rendered Liquid Glass backdrop regions.
    glass: GlassCache,
    /// Cached logical shadow padding `(left, top, right, bottom)` for `self.theme`,
    /// avoiding repeated `gauss_boxes()` / `sqrt()` calls in `drawn_extent()`.
    shadow_pad: (i32, i32, i32, i32),
}

fn theme_shadow_pad(theme: &Theme) -> (i32, i32, i32, i32) {
    let e = theme.shadow_extent(Rect::new(0, 0, 1, 1));
    (e.x, e.y, e.right() - 1, e.bottom() - 1)
}

impl Scene {
    /// An empty scene on an output of `width` × `height` physical pixels at
    /// `scale` (a whole factor or a [`Scale`]), titles in the 8×16 Spleen font.
    pub fn new(width: u32, height: u32, scale: impl Into<Scale>) -> Scene {
        Scene::with_text(width, height, scale, Box::new(BitmapFont(&poly_gfx::SPLEEN_8X16)))
    }

    pub fn with_text(width: u32, height: u32, scale: impl Into<Scale>, text: Box<dyn TextRenderer>) -> Scene {
        let mut s = Scene {
            width,
            height,
            scale: scale.into(),
            windows: Vec::new(),
            damage: Vec::new(),
            theme: Theme::NEUTRAL,
            text,
            next_id: 1,
            placed: 0,
            placement: Placement::Cascade,
            reserved_top: 0,
            cursor: None,
            cursor_look: CursorLook::Arrow,
            cursor_theme: None,
            backdrops: BTreeMap::new(),
            explicit_backdrops: Vec::new(),
            shadows: super::paint::ShadowCache::new(),
            glass: GlassCache::new(),
            shadow_pad: theme_shadow_pad(&Theme::NEUTRAL),
        };
        s.damage_all();
        s
    }

    pub fn set_placement(&mut self, p: Placement) {
        self.placement = p;
    }

    /// Keep the top `rows` logical rows free of new, maximized and dragged
    /// windows (a shell's strip along the top).
    pub fn set_reserved_top(&mut self, rows: i32) {
        self.reserved_top = rows.max(0);
    }

    pub fn reserved_top(&self) -> i32 {
        self.reserved_top
    }

    /// Where windows go, logical: the output less the reserved rows.
    pub fn work_area(&self) -> Rect {
        let (w, h) = self.logical_size();
        let top = self.reserved_top.min(h);
        Rect::new(0, top, w, h - top)
    }

    /// The rectangle the cursor covers with its hot spot at (`x`, `y`),
    /// logical.
    pub fn cursor_rect(&self, x: i32, y: i32) -> Rect {
        if let Some(img) = self.cursor_image() {
            return super::xcursor::logical_rect(img, x, y, self.scale);
        }
        match &self.cursor_look {
            CursorLook::Arrow => Rect::new(x, y, CURSOR_SIZE.0, CURSOR_SIZE.1),
            CursorLook::Image { content, hx, hy } => {
                let (w, h) = content.logical_size();
                Rect::new(x - hx, y - hy, w, h)
            }
            CursorLook::Busy(_) => Rect::new(x, y, BUSY_SIZE.0, BUSY_SIZE.1),
            CursorLook::Named(n) => {
                let ((w, h), (hx, hy)) = (n.size(), n.hotspot());
                Rect::new(x - hx, y - hy, w, h)
            }
            CursorLook::Hidden => Rect::default(),
        }
    }

    /// Show the software cursor with its hot spot at (`x`, `y`), logical, or
    /// hide it (`None`).
    pub fn set_cursor(&mut self, at: Option<(i32, i32)>) {
        if at == self.cursor {
            return;
        }
        if let Some((x, y)) = self.cursor {
            self.damage_logical(self.cursor_rect(x, y));
        }
        self.cursor = at;
        if let Some((x, y)) = at {
            self.damage_logical(self.cursor_rect(x, y));
        }
    }

    pub fn cursor(&self) -> Option<(i32, i32)> {
        self.cursor
    }

    /// What the cursor looks like from now on: the arrow, a client's
    /// image, or nothing.
    pub fn set_cursor_look(&mut self, look: CursorLook) {
        if look == self.cursor_look {
            return;
        }
        if let Some((x, y)) = self.cursor {
            self.damage_logical(self.cursor_rect(x, y));
        }
        self.cursor_look = look;
        if let Some((x, y)) = self.cursor {
            self.damage_logical(self.cursor_rect(x, y));
        }
    }

    pub fn cursor_look(&self) -> &CursorLook {
        &self.cursor_look
    }

    /// Draw the arrow, the busy arrow and the named looks from `theme`'s pictures where it has
    /// one (ADR 0252); `None`: Poly's own pictures.
    pub fn set_cursor_theme(&mut self, theme: Option<alloc::sync::Arc<super::CursorTheme>>) {
        if let Some((x, y)) = self.cursor {
            self.damage_logical(self.cursor_rect(x, y));
        }
        self.cursor_theme = theme;
        if let Some((x, y)) = self.cursor {
            self.damage_logical(self.cursor_rect(x, y));
        }
    }

    /// The theme's picture of the current look at this output's scale, if it has one: the
    /// arrow's, the busy arrow's frame for its phase, a named look's.
    pub fn cursor_image(&self) -> Option<&super::XImage> {
        let theme = self.cursor_theme.as_deref()?;
        let s = self.scale;
        match self.cursor_look {
            CursorLook::Arrow => theme.image(super::NamedCursor::Arrow, s, 0),
            CursorLook::Busy(phase) => {
                let n = theme.frame_count(super::NamedCursor::Progress, s);
                theme.image(super::NamedCursor::Progress, s, phase as usize * n / BUSY_PHASES.max(1) as usize)
            }
            CursorLook::Named(n) => theme.image(n, s, 0),
            CursorLook::Image { .. } | CursorLook::Hidden => None,
        }
    }

    /// Draw titles with `text` from now on (an outline font, ADR 0107).
    pub fn set_text(&mut self, text: Box<dyn TextRenderer>) {
        self.text = text;
        self.damage_all();
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.shadow_pad = theme_shadow_pad(&theme);
        self.theme = theme;
        self.damage_all();
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub(crate) fn text(&self) -> &dyn TextRenderer {
        &*self.text
    }

    /// The output: physical width and height, and scale.
    pub fn output(&self) -> (u32, u32, Scale) {
        (self.width, self.height, self.scale)
    }

    /// The output's scale.
    pub fn scale(&self) -> Scale {
        self.scale
    }

    /// The output's size in logical pixels ([`Scale::output_size`]).
    pub fn logical_size(&self) -> (i32, i32) {
        self.scale.output_size(self.width, self.height)
    }

    pub fn set_output(&mut self, width: u32, height: u32, scale: impl Into<Scale>) {
        (self.width, self.height, self.scale) = (width, height, scale.into());
        self.damage_all();
    }

    pub fn windows(&self) -> &[Window] {
        &self.windows
    }

    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    fn index(&self, id: WindowId) -> Option<usize> {
        self.windows.iter().position(|w| w.id == id)
    }

    /// Mark the whole output for drawing.
    pub fn damage_all(&mut self) {
        self.damage = vec![Rect::new(0, 0, self.width as i32, self.height as i32)];
    }

    pub fn has_damage(&self) -> bool {
        !self.damage.is_empty()
    }

    /// The physical rectangles waiting to be drawn.
    pub fn damage(&self) -> &[Rect] {
        &self.damage
    }

    /// Mark `r` (logical) for drawing.
    pub fn damage_logical(&mut self, r: Rect) {
        self.damage_physical(self.physical_extent(r));
    }

    /// The physical pixels logical rectangle `r` may touch: its edges
    /// rounded outwards, and at a fraction two pixels more on each side,
    /// since a window's frame and content are laid out from their own
    /// rounded corners ([`Window::placed`]).
    pub fn physical_extent(&self, r: Rect) -> Rect {
        let e = self.scale.rect_out(r);
        if self.scale.is_integer() || e.is_empty() {
            return e;
        }
        Rect::new(e.x - 2, e.y - 2, e.width + 4, e.height + 4)
    }

    /// Mark `r` (physical) for drawing.
    pub fn damage_physical(&mut self, r: Rect) {
        let r = r.intersect(&Rect::new(0, 0, self.width as i32, self.height as i32));
        add_damage(&mut self.damage, r);
    }

    fn damage_window(&mut self, i: usize) {
        let e = self.drawn_extent(&self.windows[i]);
        self.damage_logical(e);
    }

    /// Everything drawing window `w` touches, logical: its extent and its
    /// frame's (or own-frame) shadow.
    pub fn drawn_extent(&self, w: &Window) -> Rect {
        let e = w.extent();
        if e.is_empty() {
            return e;
        }
        let shadow_box = match w.frame() {
            Some(f) => Some(f.outer),
            None if w.own_frame_shadow_radius > 0 => Some(e),
            None => None,
        };
        match shadow_box {
            Some(b) => {
                let (pl, pt, pr, pb) = self.shadow_pad;
                let shadow = Rect::from_edges(b.x + pl, b.y + pt, b.right() + pr, b.bottom() + pb);
                e.union(&shadow)
            }
            None => e,
        }
    }

    /// A new window on top of the others, without content (so not shown
    /// yet), decorated or not; `owner` is the caller's name for it.
    pub fn add_window(&mut self, owner: u64, decorated: bool) -> WindowId {
        let id = WindowId(self.next_id);
        self.next_id += 1;
        self.windows.push(Window {
            id,
            owner,
            x: 0,
            y: 0,
            content: Content { scale: 1, ..Content::default() },
            decorated,
            title: String::new(),
            active: false,
            geometry: None,
            parent: None,
            hidden: false,
            maximized: false,
            own_frame_shadow_radius: 0,
            glass_regions: Vec::new(),
        });
        id
    }

    /// Draw a compositor drop shadow under an unframed window using logical
    /// corner `radius` (`0` disables the shadow).
    pub fn set_own_frame_shadow(&mut self, id: WindowId, radius: u32) {
        if self.window(id).is_some_and(|w| w.own_frame_shadow_radius != radius) {
            self.update(id, |w| w.own_frame_shadow_radius = radius);
        }
    }

    /// Set behind-window Liquid Glass regions for window `id`. Automatically
    /// enables live backdrop capture while at least one glass region is active.
    pub fn set_glass_regions(&mut self, id: WindowId, regions: Vec<GlassRegion>) {
        let Some(i) = self.index(id) else { return };
        if self.windows[i].glass_regions == regions {
            return;
        }
        let has_glass = !regions.is_empty();
        self.damage_window(i);
        self.windows[i].glass_regions = regions;
        self.glass.clear_window(id);
        if has_glass {
            self.backdrops.entry(id).or_default();
        } else if !self.explicit_backdrops.contains(&id) {
            self.backdrops.remove(&id);
        }
        self.damage_window(i);
    }

    /// Number of Liquid Glass blur/shading renders performed (cache misses).
    pub fn glass_cache_renders(&self) -> u64 {
        self.glass.rendered
    }

    /// Minimize a window (`true`: not drawn, not hit) or show it again.
    pub fn set_hidden(&mut self, id: WindowId, hidden: bool) {
        if let Some(i) = self.index(id)
            && self.windows[i].hidden != hidden
        {
            // Damage while visible: before hiding, after showing.
            self.damage_window(i);
            self.windows[i].hidden = hidden;
            self.damage_window(i);
        }
    }

    /// Show the frame's restore button instead of maximize, or not.
    pub fn set_maximized(&mut self, id: WindowId, maximized: bool) {
        if self.window(id).is_some_and(|w| w.maximized != maximized) {
            self.update(id, |w| w.maximized = maximized);
        }
    }

    /// Put a window at the bottom (under every other).
    pub fn lower(&mut self, id: WindowId) {
        if let Some(i) = self.index(id)
            && i != 0
        {
            let w = self.windows.remove(i);
            self.windows.insert(0, w);
            self.damage_window(0);
        }
    }

    /// Take a window away; the windows that were part of it are on their
    /// own from now on (their owner removes them too).
    pub fn remove_window(&mut self, id: WindowId) {
        if let Some(i) = self.index(id) {
            self.damage_window(i);
            self.windows.remove(i);
            for w in self.windows.iter_mut().filter(|w| w.parent == Some(id)) {
                w.parent = None;
            }
            self.backdrops.remove(&id);
            self.explicit_backdrops.retain(|&w| w != id);
            self.glass.clear_window(id);
        }
    }

    /// Make `id` part of `parent` (a subsurface of its parent surface, a
    /// popup of its parent): it moves with it and is raised with it.
    /// Nothing if that would make a cycle.
    pub fn set_parent(&mut self, id: WindowId, parent: Option<WindowId>) {
        if let Some(p) = parent
            && (p == id || self.ancestors(p).contains(&id))
        {
            return;
        }
        if let Some(i) = self.index(id) {
            self.windows[i].parent = parent;
        }
    }

    /// The windows `id` is part of, nearest first.
    fn ancestors(&self, id: WindowId) -> Vec<WindowId> {
        let mut out = Vec::new();
        let mut at = self.window(id).and_then(|w| w.parent);
        while let Some(p) = at {
            if out.contains(&p) {
                break;
            }
            out.push(p);
            at = self.window(p).and_then(|w| w.parent);
        }
        out
    }

    /// The window `id` is ultimately part of (itself if none).
    pub fn root(&self, id: WindowId) -> WindowId {
        self.ancestors(id).last().copied().unwrap_or(id)
    }

    /// `id` and every window part of it, bottom to top.
    pub fn family(&self, id: WindowId) -> Vec<WindowId> {
        if !self.windows.iter().any(|w| w.parent.is_some()) {
            return if self.window(id).is_some() { alloc::vec![id] } else { Vec::new() };
        }
        self.windows.iter().filter(|w| w.id == id || self.ancestors(w.id).contains(&id)).map(|w| w.id).collect()
    }

    /// Move a window's content to (`x`, `y`), logical; the windows part of
    /// it move along.
    pub fn set_position(&mut self, id: WindowId, x: i32, y: i32) {
        let Some(w) = self.window(id) else { return };
        let (dx, dy) = (x - w.x, y - w.y);
        if (dx, dy) == (0, 0) {
            return;
        }
        for member in self.family(id) {
            if let Some(i) = self.index(member) {
                self.damage_window(i);
                self.windows[i].x += dx;
                self.windows[i].y += dy;
                self.damage_window(i);
            }
        }
    }

    /// Take `id`'s family out of the stack and put it back at the index
    /// `at` picks among what is left, in its order.
    fn move_family(&mut self, id: WindowId, at: impl FnOnce(&[Window]) -> usize) {
        let members = self.family(id);
        let mut moved = Vec::new();
        for m in &members {
            if let Some(i) = self.index(*m) {
                moved.push(self.windows.remove(i));
            }
        }
        let at = at(&self.windows).min(self.windows.len());
        for (k, w) in moved.into_iter().enumerate() {
            self.windows.insert(at + k, w);
        }
        for m in members {
            if let Some(i) = self.index(m) {
                self.damage_window(i);
            }
        }
    }

    /// Put a window on top, with the windows part of it.
    pub fn raise(&mut self, id: WindowId) {
        let family = self.family(id);
        let n = self.windows.len();
        let on_top = self.windows[n.saturating_sub(family.len())..].iter().map(|w| w.id).eq(family.iter().copied());
        if family.is_empty() || on_top {
            return;
        }
        self.move_family(id, |rest| rest.len());
    }

    /// Put `id` (with the windows part of it) on top of `parent` and
    /// everything part of `parent` (popups, dialogs).
    pub fn place_above(&mut self, id: WindowId, parent: WindowId) {
        if self.index(id).is_none() || self.index(parent).is_none() || self.family(id).contains(&parent) {
            return;
        }
        let family = self.family(parent);
        self.move_family(id, |rest| {
            rest.iter().rposition(|w| family.contains(&w.id) && w.id != id).map_or(rest.len(), |i| i + 1)
        });
    }

    /// Put `id` (with its family) directly above `sibling`
    /// (`wl_subsurface.place_above`): right above its parent's own surface
    /// if `sibling` is its parent, else above `sibling`'s whole family.
    pub fn restack_above(&mut self, id: WindowId, sibling: WindowId) {
        if self.index(sibling).is_none() || self.family(id).contains(&sibling) {
            return;
        }
        let own = self.window(id).and_then(|w| w.parent) == Some(sibling);
        let family = if own { vec![sibling] } else { self.family(sibling) };
        self.move_family(id, |rest| rest.iter().rposition(|w| family.contains(&w.id)).map_or(rest.len(), |i| i + 1));
    }

    /// Put `id` (with its family) directly below `sibling`
    /// (`wl_subsurface.place_below`): right below its parent's own surface
    /// if `sibling` is its parent, else below `sibling`'s whole family.
    pub fn restack_below(&mut self, id: WindowId, sibling: WindowId) {
        if self.index(sibling).is_none() || self.family(id).contains(&sibling) {
            return;
        }
        let own = self.window(id).and_then(|w| w.parent) == Some(sibling);
        let family = if own { vec![sibling] } else { self.family(sibling) };
        self.move_family(id, |rest| rest.iter().position(|w| family.contains(&w.id)).unwrap_or(0));
    }

    fn update(&mut self, id: WindowId, f: impl FnOnce(&mut Window)) {
        if let Some(i) = self.index(id) {
            self.damage_window(i);
            f(&mut self.windows[i]);
            self.damage_window(i);
        }
    }

    pub fn set_decorated(&mut self, id: WindowId, decorated: bool) {
        if self.window(id).is_some_and(|w| w.decorated != decorated) {
            self.update(id, |w| w.decorated = decorated);
        }
    }

    pub fn set_title(&mut self, id: WindowId, title: &str) {
        if self.window(id).is_some_and(|w| w.title != title) {
            self.update(id, |w| w.title = title.into());
        }
    }

    pub fn set_active(&mut self, id: WindowId, active: bool) {
        if self.window(id).is_some_and(|w| w.active != active) {
            self.update(id, |w| w.active = active);
        }
    }

    /// The visible bounds inside the content, logical, relative to the
    /// content (`None`: all of it).
    pub fn set_geometry(&mut self, id: WindowId, geometry: Option<Rect>) {
        if self.window(id).is_some_and(|w| w.geometry != geometry) {
            self.update(id, |w| w.geometry = geometry);
        }
    }

    /// Give a window content of `width` × `height` pixels at `scale`,
    /// cleared to transparent, all of it damaged; nothing if it already has
    /// that size.
    pub fn resize_content(&mut self, id: WindowId, width: u32, height: u32, scale: u32) {
        let Some(w) = self.window(id) else { return };
        let c = &w.content;
        if (c.width, c.height, c.scale) == (width, height, scale.max(1)) {
            return;
        }
        self.update(id, |w| {
            let len = width as usize * height as usize;
            w.content.width = width;
            w.content.height = height;
            w.content.scale = scale.max(1);
            w.content.pixels.clear();
            w.content.pixels.resize(len, 0);
            w.content.opaque = false;
        });
    }

    /// Whether every pixel of window `id`'s content is opaque ([`Content::opaque`]).
    pub fn set_opaque(&mut self, id: WindowId, opaque: bool) {
        if let Some(c) = self.content_mut(id) {
            c.opaque = opaque;
        }
    }

    /// Enlarge window `id`'s content smoothly (bilinear) when the output's
    /// scale is larger than its buffer's (ADR 0219).
    pub fn set_smooth(&mut self, id: WindowId, smooth: bool) {
        if self.window(id).is_some_and(|w| w.content.smooth != smooth) {
            self.update(id, |w| w.content.smooth = smooth);
        }
    }

    /// Replace a window's content (all of it damaged).
    pub fn set_content(&mut self, id: WindowId, content: Content) {
        self.update(id, |w| w.content = content);
    }

    /// Show a window's content through `view` (buffer transform, viewport).
    pub fn set_view(&mut self, id: WindowId, view: View) {
        if self.window(id).is_some_and(|w| w.content.view != view) {
            self.update(id, |w| w.content.view = view);
        }
    }

    /// The content to write new pixels into; say which with
    /// [`Scene::damage_content`].
    pub fn content_mut(&mut self, id: WindowId) -> Option<&mut Content> {
        let i = self.index(id)?;
        Some(&mut self.windows[i].content)
    }

    /// Mark `r`, in the window's buffer pixels, as changed.
    pub fn damage_content(&mut self, id: WindowId, r: Rect) {
        let Some(w) = self.window(id) else { return };
        let c = &w.content;
        let r = r.intersect(&Rect::new(0, 0, c.width as i32, c.height as i32));
        if r.is_empty() {
            return;
        }
        if !c.view.is_identity() {
            // Through a transform or a viewport: where it shows (a client drawing for a 2x
            // output with a viewport damages a few pixels per key, not its whole surface).
            let logical = c.view.logical_rect(r, c.width as i32, c.height as i32, c.scale as i32);
            if !logical.is_empty() {
                self.damage_logical(logical.translate(w.x, w.y));
            }
            return;
        }
        let logical = r.scale_down_out(c.scale as i32).translate(w.x, w.y);
        self.damage_logical(logical);
    }

    /// Keep the picture of what lies behind window `id` up to date (or
    /// stop): see [`Backdrop`]. Starting fills it in with the next frame.
    pub fn set_backdrop(&mut self, id: WindowId, keep: bool) {
        if !keep {
            self.explicit_backdrops.retain(|&w| w != id);
            if self.window(id).is_none_or(|w| w.glass_regions.is_empty()) {
                self.backdrops.remove(&id);
            }
            return;
        }
        if self.index(id).is_none() {
            return;
        }
        if !self.explicit_backdrops.contains(&id) {
            self.explicit_backdrops.push(id);
        }
        if self.backdrops.contains_key(&id) {
            return;
        }
        self.backdrops.insert(id, Backdrop::default());
        if let Some(i) = self.index(id) {
            self.damage_window(i);
        }
    }

    /// The picture behind window `id`, if it is kept.
    pub fn backdrop(&self, id: WindowId) -> Option<&Backdrop> {
        self.backdrops.get(&id)
    }

    /// The parts of window `id`'s backdrop drawn again since the last call
    /// (physical, inside [`Backdrop::rect`]): what a blur must redo.
    pub fn take_backdrop_damage(&mut self, id: WindowId) -> Vec<Rect> {
        self.backdrops.get_mut(&id).map(|b| core::mem::take(&mut b.damage)).unwrap_or_default()
    }

    /// The frame's outer rectangle of a decorated window, logical.
    pub fn frame_rect(&self, id: WindowId) -> Option<Rect> {
        self.window(id)?.frame().map(|f| f.outer)
    }

    /// What is at the logical point (`x`, `y`), topmost first.
    pub fn hit_test(&self, x: i32, y: i32) -> Hit {
        self.hit_test_where(x, y, |_, _, _| true)
    }

    /// [`Scene::hit_test`] over the windows `accept` takes (the server
    /// skips surfaces whose input region leaves the point out).
    pub fn hit_test_where(&self, x: i32, y: i32, accept: impl Fn(&Window, i32, i32) -> bool) -> Hit {
        for w in self.windows.iter().rev().filter(|w| w.is_visible()) {
            // Framed content is drawn only inside its bounds.
            let surface = if w.decorated { w.bounds() } else { w.surface_rect() };
            if let Some(f) = w.frame() {
                if f.close.contains(x, y) {
                    return Hit::Close(w.id);
                }
                if f.maximize.contains(x, y) {
                    return Hit::Maximize(w.id);
                }
                if f.minimize.contains(x, y) {
                    return Hit::Minimize(w.id);
                }
                if f.title.contains(x, y) {
                    return Hit::TitleBar(w.id);
                }
            }
            if surface.contains(x, y) && accept(w, x - w.x, y - w.y) {
                return Hit::Surface { window: w.id, x: x - w.x, y: y - w.y };
            }
            if w.frame().is_some_and(|f| f.outer.contains(x, y)) {
                return Hit::Border(w.id);
            }
            // The invisible sizing zone beyond the border (not over the title bar's top:
            // there it is the border above).
            if let Some(f) = w.frame() {
                let reach = super::frame::RESIZE_REACH;
                let o = f.outer;
                let zone = Rect::new(o.x - reach, o.y - reach, o.width + 2 * reach, o.height + 2 * reach);
                if zone.contains(x, y) {
                    return Hit::Border(w.id);
                }
            }
        }
        Hit::Desktop
    }

    /// Where to put a new window whose visible bounds are `width` ×
    /// `height` logical pixels at `(gx, gy)` in its surface, so that its
    /// frame starts on the output: cascading from the top left, each new
    /// window a step further, back to the start when one would leave the
    /// output. Returns the content's position.
    pub fn place(&mut self, gx: i32, gy: i32, width: i32, height: i32, decorated: bool) -> (i32, i32) {
        const START: i32 = 32;
        const STEP: i32 = 32;
        let area = self.work_area();
        let (left, top) = if decorated { (BORDER, TITLE_HEIGHT + BORDER) } else { (0, 0) };
        // The frame's outer size.
        let (fw, fh) = (width + 2 * left, height + top + if decorated { BORDER } else { 0 });
        let origin = match self.placement {
            Placement::Cascade => (area.x + START, area.y + START),
            Placement::Centered => (area.x + ((area.width - fw) / 2).max(0), area.y + ((area.height - fh) / 2).max(0)),
        };
        let mut k = self.placed as i32;
        let at = |k: i32| (origin.0 + STEP * k, origin.1 + STEP * k);
        let (mut fx, mut fy) = at(k);
        if k > 0 && (fx + fw > area.right() || fy + fh > area.bottom()) {
            k = 0;
            (fx, fy) = at(0);
        }
        self.placed = k as u32 + 1;
        (fx + left - gx, fy + top - gy)
    }

    /// Draw what changed into `fb` and present it; returns the rectangles
    /// drawn (physical). A framebuffer of another size than the output's
    /// gets the whole picture, clipped to the smaller of the two.
    pub fn render(&mut self, fb: &mut dyn Framebuffer) -> Vec<Rect> {
        self.render_with(fb, None, None)
    }

    /// [`Scene::render`] with a layer drawn instead of the plain background
    /// (`below`: a wallpaper, a shell's strip) and one over the windows
    /// (`above`: a launcher); the cursor goes on top of everything.
    pub fn render_with(
        &mut self,
        fb: &mut dyn Framebuffer,
        below: Option<&dyn super::Layer>,
        above: Option<&dyn super::Layer>,
    ) -> Vec<Rect> {
        let damage = self.draw_damage(fb, below, above, &[]);
        if !damage.is_empty() {
            fb.present(&damage);
        }
        damage
    }

    /// Draw the damage, plus `extra` (physical rectangles a framebuffer
    /// with several buffers must bring up to date), into `fb` without
    /// presenting it; returns what was drawn, `extra` included.
    pub fn draw_damage(
        &mut self,
        fb: &mut dyn Framebuffer,
        below: Option<&dyn super::Layer>,
        above: Option<&dyn super::Layer>,
        extra: &[Rect],
    ) -> Vec<Rect> {
        if (fb.width(), fb.height()) != (self.width, self.height) {
            self.damage_all();
        }
        let screen = Rect::new(0, 0, fb.width().min(self.width) as i32, fb.height().min(self.height) as i32);
        let mut all = core::mem::take(&mut self.damage);
        for r in extra {
            add_damage(&mut all, *r);
        }
        let damage: Vec<Rect> = all.iter().map(|d| d.intersect(&screen)).filter(|d| !d.is_empty()).collect();
        let mut backdrops = core::mem::take(&mut self.backdrops);
        let mut shadows = core::mem::take(&mut self.shadows);
        let mut glass = core::mem::take(&mut self.glass);
        let s = self.scale;
        for (id, b) in backdrops.iter_mut() {
            let extent = self.window(*id).map_or(Rect::default(), |w| s.rect(w.extent()).intersect(&screen));
            b.follow(extent);
        }
        for r in &damage {
            super::render::draw(self, fb, *r, below, above, &mut backdrops, &mut shadows, &mut glass);
        }
        self.backdrops = backdrops;
        self.shadows = shadows;
        self.glass = glass;
        damage
    }
}
