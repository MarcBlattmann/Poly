//! The software compositor: a [`Scene`] of windows (positions, z-order,
//! the output's scale, Poly's neutral frame around toplevels) composed into
//! any [`Framebuffer`], redrawing only what changed.
//!
//! Pixels inside are `0xAARRGGBB` words with premultiplied alpha, the
//! layout of `wl_shm`'s `argb8888` (wayland.xml: "For all wl_shm formats
//! and unless specified in another protocol extension, pre-multiplied alpha
//! is used for pixel values"); a framebuffer holds `xrgb8888`, the format
//! virtio-gpu's `B8G8R8X8` resources and Linux's `XRGB8888` name too.
//!
//! Coordinates are logical (what clients and the frame are laid out in)
//! until rendering, which converts them by the output's [`Scale`] (HiDPI,
//! 100 % to 800 %, fractions included; ADR 0179): a window whose buffer
//! matches the output's pixels is copied pixel for pixel, others are scaled
//! (bilinear when shrunk, nearest neighbour otherwise).

mod busy;
mod cursors;
mod frame;
pub mod glass;
pub mod paint;
mod render;
mod scale;
mod scene;
mod text;
pub mod xcursor;

pub use cursors::NamedCursor;
pub use frame::{BORDER, BUTTON_GAP, CLOSE_SIZE, CORNER_RADIUS, RESIZE_REACH, TITLE_HEIGHT, Theme};
pub use glass::{
    CORNER_BOTTOM_LEFT, CORNER_BOTTOM_RIGHT, CORNER_TOP_LEFT, CORNER_TOP_RIGHT, CORNERS_ALL, CORNERS_TOP, GlassCache,
    GlassRegion, GlassStyle,
};
pub use scale::{Scale, UNIT as SCALE_UNIT};
pub use scene::{
    BUSY_PHASES, BUSY_SIZE, Backdrop, CURSOR_SIZE, Content, CursorLook, Hit, Placement, Scene, View, Window, WindowId,
    buffer_point, surface_point,
};
pub use text::{BitmapFont, TextRenderer};
pub use xcursor::{CursorTheme, XCursor, XImage};

use alloc::vec;
use alloc::vec::Vec;

/// A rectangle: top-left corner and size (never negative).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect { x, y, width: if width < 0 { 0 } else { width }, height: if height < 0 { 0 } else { height } }
    }

    pub const fn is_empty(&self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    /// One past the rightmost column.
    pub const fn right(&self) -> i32 {
        self.x.saturating_add(self.width)
    }

    /// One past the bottom row.
    pub const fn bottom(&self) -> i32 {
        self.y.saturating_add(self.height)
    }

    fn from_edges(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect::new(left, top, right.saturating_sub(left), bottom.saturating_sub(top))
    }

    /// The part both cover. When they do not overlap (one of them empty,
    /// apart, or only touching), both sides of the result are zero: a
    /// rectangle with no width but a real height would still run a row loop
    /// over `y..bottom()`, with column offsets outside either input.
    pub fn intersect(&self, o: &Rect) -> Rect {
        let r = Rect::from_edges(
            self.x.max(o.x),
            self.y.max(o.y),
            self.right().min(o.right()),
            self.bottom().min(o.bottom()),
        );
        if self.is_empty() || o.is_empty() || r.is_empty() {
            return Rect::new(r.x, r.y, 0, 0);
        }
        r
    }

    /// The smallest rectangle covering both (an empty one counts for nothing).
    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        Rect::from_edges(self.x.min(o.x), self.y.min(o.y), self.right().max(o.right()), self.bottom().max(o.bottom()))
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn translate(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x.saturating_add(dx), self.y.saturating_add(dy), self.width, self.height)
    }

    /// Logical to physical pixels by the edges ([`Scale::rect`]).
    pub fn scale(&self, s: Scale) -> Rect {
        s.rect(*self)
    }

    /// Divided by the whole buffer scale `s`, rounded outwards (buffer
    /// pixels to logical ones).
    pub fn scale_down_out(&self, s: i32) -> Rect {
        if s <= 1 {
            return *self;
        }
        Rect::from_edges(
            self.x.div_euclid(s),
            self.y.div_euclid(s),
            self.right().saturating_add(s - 1).div_euclid(s),
            self.bottom().saturating_add(s - 1).div_euclid(s),
        )
    }
}

/// Where composed frames go: rows of `xrgb8888` pixels. The kernel's
/// display (virtio-gpu's scanout resource, a boot framebuffer) and the
/// off-screen [`MemoryFramebuffer`] implement it.
pub trait Framebuffer {
    fn width(&self) -> u32;
    fn height(&self) -> u32;
    /// Row `y` (below [`Framebuffer::height`]): at least
    /// [`Framebuffer::width`] pixels.
    fn row_mut(&mut self, y: u32) -> &mut [u32];
    /// The rectangles drawn since the last call are complete: show them
    /// (virtio-gpu: transfer to the host and flush). Nothing by default.
    fn present(&mut self, _damage: &[Rect]) {}
}

/// Something drawn with the windows that is not a client's: a wallpaper and
/// a shell's strip below them, a launcher above them
/// ([`Scene::render_with`]). A layer that changes says where through
/// [`Scene::damage_logical`].
pub trait Layer {
    /// Draw the part of the layer inside `clip` (physical pixels, inside
    /// the framebuffer) for an output of scale `scale`. A layer below the
    /// windows must cover all of `clip`.
    fn draw(&self, fb: &mut dyn Framebuffer, clip: Rect, scale: Scale);
}

/// A framebuffer in memory: the compositor's off-screen target until the
/// display driver's interface is there, and what the tests render into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryFramebuffer {
    width: u32,
    height: u32,
    pixels: Vec<u32>,
    /// Every rectangle presented, for tests and statistics.
    presented: Vec<Rect>,
}

impl MemoryFramebuffer {
    pub fn new(width: u32, height: u32) -> MemoryFramebuffer {
        MemoryFramebuffer { width, height, pixels: vec![0; width as usize * height as usize], presented: Vec::new() }
    }

    /// The pixel at (`x`, `y`) as `0xRRGGBB`.
    pub fn pixel(&self, x: u32, y: u32) -> Option<u32> {
        if x >= self.width || y >= self.height {
            return None;
        }
        Some(self.pixels[(y * self.width + x) as usize] & 0x00ff_ffff)
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    /// The rectangles presented since the last call.
    pub fn take_presented(&mut self) -> Vec<Rect> {
        core::mem::take(&mut self.presented)
    }

    /// The picture as a binary PPM (`P6`, netpbm's portable pixmap).
    pub fn to_ppm(&self) -> Vec<u8> {
        let mut out = alloc::format!("P6\n{} {}\n255\n", self.width, self.height).into_bytes();
        out.reserve(self.pixels.len() * 3);
        for p in &self.pixels {
            out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
        }
        out
    }
}

impl Framebuffer for MemoryFramebuffer {
    fn width(&self) -> u32 {
        self.width
    }

    fn height(&self) -> u32 {
        self.height
    }

    fn row_mut(&mut self, y: u32) -> &mut [u32] {
        let w = self.width as usize;
        let start = y as usize * w;
        &mut self.pixels[start..start + w]
    }

    fn present(&mut self, damage: &[Rect]) {
        self.presented.extend_from_slice(damage);
    }
}

/// Exact `(x + 127) / 255` for `0 <= x <= 65025` (no integer division).
#[inline(always)]
pub(crate) const fn div255_round(x: u32) -> u32 {
    let t = x + 128;
    (t + (t >> 8)) >> 8
}

/// Exact `(x + 127) / 255` simultaneously on two 16-bit lanes packed in `0x00ff_00ff` positions.
#[inline(always)]
pub(crate) const fn div255_round_pair(x: u32) -> u32 {
    let t = x + 0x0080_0080;
    ((t + ((t >> 8) & 0x00ff_00ff)) >> 8) & 0x00ff_00ff
}

/// `src` (premultiplied) over `dst`: `src + dst * (1 - alpha)`, per channel,
/// rounded to the nearest value. The result is opaque if `dst` was.
#[inline]
pub fn over(src: u32, dst: u32) -> u32 {
    let a = src >> 24;
    if a == 0xff {
        return src;
    }
    if src == 0 {
        return dst;
    }
    let inv = 255 - a;
    let d_rb = div255_round_pair((dst & 0x00ff_00ff) * inv);
    let s_rb = (src & 0x00ff_00ff) + d_rb;
    let rb = (s_rb | (((s_rb >> 8) & 0x0001_0001) * 0xff)) & 0x00ff_00ff;

    let d_ag = div255_round_pair(((dst >> 8) & 0x00ff_00ff) * inv);
    let s_ag = ((src >> 8) & 0x00ff_00ff) + d_ag;
    let ag = (s_ag | (((s_ag >> 8) & 0x0001_0001) * 0xff)) & 0x00ff_00ff;

    rb | (ag << 8)
}

/// `over(src, dst) | 0xff00_0000`, skipping the alpha channel arithmetic.
#[inline(always)]
pub(crate) fn over_opaque(src: u32, dst: u32) -> u32 {
    let a = src >> 24;
    if a == 0xff {
        return src;
    }
    if src == 0 {
        return dst | 0xff00_0000;
    }
    let inv = 255 - a;
    let d_rb = div255_round_pair((dst & 0x00ff_00ff) * inv);
    let s_rb = (src & 0x00ff_00ff) + d_rb;
    let rb = (s_rb | (((s_rb >> 8) & 0x0001_0001) * 0xff)) & 0x00ff_00ff;

    let d_g = div255_round(((dst >> 8) & 0xff) * inv);
    let g = (((src >> 8) & 0xff) + d_g).min(255) << 8;

    0xff00_0000 | rb | g
}

/// The opaque colour `rgb` with coverage `alpha`, premultiplied.
#[inline]
pub fn with_alpha(rgb: u32, alpha: u8) -> u32 {
    let a = u32::from(alpha);
    let rb = div255_round_pair((rgb & 0x00ff_00ff) * a);
    let g = div255_round(((rgb >> 8) & 0xff) * a) << 8;
    (a << 24) | rb | g
}

#[cfg(test)]
mod tests;
