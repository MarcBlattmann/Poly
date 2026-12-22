//! Drawing one damaged rectangle: the desktop, then every window bottom to
//! top — its frame, then its content over it — clipped to the rectangle.

use super::busy;
use super::frame::{CORNER_RADIUS, Glyph, PhysFrame, glyph_covers};
use super::glass::{self, GlassCache};
use super::paint::{self, Radii, ShadowCache};
use super::scene::{Backdrop, Content, CursorLook, Placed, Scene, Window, WindowId};
use super::{CURSOR_SIZE, Framebuffer, Layer, Rect, SCALE_UNIT, Scale, over_opaque, with_alpha};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

const OPAQUE: u32 = 0xff00_0000;

/// Draw the physical rectangle `clip` (inside the framebuffer) of `scene`:
/// the background (or the `below` layer), the windows, the `above` layer,
/// the cursor. Just before a window whose backdrop is kept is drawn, what
/// the framebuffer holds under it is its backdrop.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    scene: &Scene,
    fb: &mut dyn Framebuffer,
    clip: Rect,
    below: Option<&dyn Layer>,
    above: Option<&dyn Layer>,
    backdrops: &mut BTreeMap<WindowId, Backdrop>,
    shadows: &mut ShadowCache,
    glass_cache: &mut GlassCache,
) {
    let s = scene.output().2;
    // The topmost window that hides all of `clip`: nothing below it is drawn there (ADR 0232).
    let hidden = scene.windows().iter().rposition(|w| hides(w, clip, s));
    if hidden.is_none() {
        match below {
            Some(layer) => layer.draw(fb, clip, s),
            None => fill(fb, clip, clip, scene.theme().background),
        }
    }
    for w in scene.windows()[hidden.unwrap_or(0)..].iter().filter(|w| w.is_visible()) {
        if scene.physical_extent(scene.drawn_extent(w)).intersect(&clip).is_empty() {
            continue;
        }
        if let Some(b) = backdrops.get_mut(&w.id()) {
            b.capture(fb, clip);
        }
        let placed = w.placed(s);
        if let Some(f) = &placed.frame {
            draw_shadow(scene, shadows, fb, clip, w, f, s);
            draw_frame(scene, fb, clip, w, f, s);
        } else if w.own_frame_shadow_radius() > 0 {
            draw_own_frame_shadow(scene, shadows, fb, clip, w, &placed, s);
        }
        if !w.glass_regions().is_empty()
            && let Some(b) = backdrops.get(&w.id())
        {
            glass::draw_window_glass(glass_cache, fb, clip, w, &placed, b, s);
        }
        draw_content(fb, clip, w, &placed, s);
    }
    if let Some(layer) = above {
        layer.draw(fb, clip, s);
    }
    if let Some((x, y)) = scene.cursor() {
        if let Some(img) = scene.cursor_image() {
            draw_xcursor(fb, s.rect(scene.cursor_rect(x, y)).intersect(&clip), s.px(x), s.px(y), img);
            return;
        }
        match scene.cursor_look() {
            CursorLook::Arrow => draw_cursor(fb, clip, x, y, s),
            CursorLook::Image { content, hx, hy } => {
                let (w, h) = content.logical_size();
                let dest = Rect::new(s.px(x - hx), s.px(y - hy), s.px(w), s.px(h));
                draw_image(fb, clip, content, dest, dest, s);
            }
            CursorLook::Busy(phase) => {
                draw_cursor(fb, clip, x, y, s);
                // Dark or light as the frame's title bar is.
                let dark = scene.theme().title_active & 0xff < 0x80;
                busy::draw(fb, clip, x, y, s, *phase, dark);
            }
            CursorLook::Named(n) => draw_named(fb, clip, x, y, s, *n),
            CursorLook::Hidden => {}
        }
    }
}

/// Whether content `c` shown over the physical rectangle `dest` is drawn pixel for pixel: one
/// buffer pixel per output pixel, in place. Its buffer scale the output's without a view, or a
/// viewport that only scales by exactly the output's scale over its buffer scale: no transform,
/// no source, a destination the buffer's size in output pixels (a client drawing for a 2x output
/// with `wp_viewporter`: a 2100x1560 buffer of scale 1 shown 1050x780 at 200%).
pub(super) fn pixel_for_pixel(c: &Content, dest: Rect, s: Scale) -> bool {
    if c.view.is_identity() {
        return s.as_120ths() == c.scale.max(1) * SCALE_UNIT;
    }
    c.view.transform == 0
        && c.view.source.is_none()
        && dest.width >= 0
        && dest.height >= 0
        && (dest.width as u32, dest.height as u32) == (c.width, c.height)
}

/// Whether window `w` hides all of `clip`: shown, its content opaque and drawn pixel for pixel,
/// and `clip` inside the part of it that is drawn.
fn hides(w: &Window, clip: Rect, s: Scale) -> bool {
    let c = w.content();
    if !w.is_visible() || !c.opaque || !w.glass_regions().is_empty() {
        return false;
    }
    let placed = w.placed(s);
    if !pixel_for_pixel(c, placed.surface, s) {
        return false;
    }
    let shown = if w.is_decorated() { placed.bounds } else { placed.surface };
    let drawn = shown.intersect(&placed.surface);
    drawn.intersect(&clip) == clip
}

/// A theme's picture (ADR 0252) with its hot spot at physical (`x`, `y`), pixel for pixel,
/// premultiplied ARGB over the screen; only inside `area` (the damaged rectangle, clipped).
fn draw_xcursor(fb: &mut dyn Framebuffer, area: Rect, x: i32, y: i32, img: &super::XImage) {
    let (ox, oy) = (x - img.hot.0 as i32, y - img.hot.1 as i32);
    let area = area.intersect(&Rect::new(ox, oy, img.width as i32, img.height as i32));
    for py in area.y..area.bottom() {
        let row = fb.row_mut(py as u32);
        let src = &img.pixels[((py - oy) as u32 * img.width) as usize..][..img.width as usize];
        for px in area.x..area.right() {
            let p = src[(px - ox) as usize];
            let a = p >> 24;
            if a == 0 {
                continue;
            }
            let d = &mut row[px as usize];
            if a == 255 {
                *d = OPAQUE | (p & 0x00ff_ffff);
            } else {
                *d = over_opaque(p, *d);
            }
        }
    }
}

/// A named look ([`super::NamedCursor`]) with its hot spot at logical (`x`, `y`), its cells as
/// large as the scale makes a logical pixel; only the physical pixels of the rectangle the scene
/// damages for it (`Scene::cursor_rect`), as [`draw_cursor`].
fn draw_named(fb: &mut dyn Framebuffer, clip: Rect, x: i32, y: i32, s: Scale, n: super::NamedCursor) {
    let ((w, h), (hx, hy)) = (n.size(), n.hotspot());
    let (lx, ly) = (x - hx, y - hy);
    let (ox, oy) = (s.px(lx), s.px(ly));
    let area = s.rect(Rect::new(lx, ly, w, h)).intersect(&clip);
    for py in area.y..area.bottom() {
        let cy = s.to_logical(py - oy).min(h - 1);
        let row = fb.row_mut(py as u32);
        for px in area.x..area.right() {
            match n.cell(s.to_logical(px - ox).min(w - 1), cy) {
                super::cursors::BLACK => row[px as usize] = OPAQUE,
                super::cursors::WHITE => row[px as usize] = OPAQUE | 0x00ff_ffff,
                _ => {}
            }
        }
    }
}

/// The arrow: `X` outline (black), `.` fill (white), hot spot top left.
const ARROW: [&[u8; CURSOR_SIZE.0 as usize]; CURSOR_SIZE.1 as usize] = [
    b"X           ",
    b"XX          ",
    b"X.X         ",
    b"X..X        ",
    b"X...X       ",
    b"X....X      ",
    b"X.....X     ",
    b"X......X    ",
    b"X.......X   ",
    b"X........X  ",
    b"X.........X ",
    b"X......XXXXX",
    b"X...X..X    ",
    b"X..XX..X    ",
    b"X.X  X..X   ",
    b"XX   X..X   ",
    b"X     X..X  ",
    b"      X..X  ",
    b"       XX   ",
];

/// The software cursor with its hot spot at logical (`x`, `y`): the arrow's
/// pixels are as large as the scale makes a logical pixel.
pub(super) fn draw_cursor(fb: &mut dyn Framebuffer, clip: Rect, x: i32, y: i32, s: Scale) {
    let (ox, oy) = (s.px(x), s.px(y));
    // Exactly the physical pixels of the logical rectangle the scene damages
    // for the cursor (`Scene::cursor_rect`, rounded by `Scale::rect`, inside
    // its `rect_out`): a pixel beyond it would stay on the screen when the
    // cursor moves away.
    let area = s.rect(Rect::new(x, y, CURSOR_SIZE.0, CURSOR_SIZE.1)).intersect(&clip);
    for py in area.y..area.bottom() {
        let row = fb.row_mut(py as u32);
        let line = ARROW[(s.to_logical(py - oy) as usize).min(ARROW.len() - 1)];
        for px in area.x..area.right() {
            match line[(s.to_logical(px - ox) as usize).min(line.len() - 1)] {
                b'X' => row[px as usize] = OPAQUE,
                b'.' => row[px as usize] = OPAQUE | 0x00ff_ffff,
                _ => {}
            }
        }
    }
}

/// Fill the part of `r` inside `clip` with the opaque colour `rgb`.
fn fill(fb: &mut dyn Framebuffer, clip: Rect, r: Rect, rgb: u32) {
    let r = r.intersect(&clip);
    if r.is_empty() {
        return;
    }
    for y in r.y..r.bottom() {
        fb.row_mut(y as u32)[r.x as usize..r.right() as usize].fill(rgb | OPAQUE);
    }
}

fn draw_frame(scene: &Scene, fb: &mut dyn Framebuffer, clip: Rect, w: &Window, f: &PhysFrame, s: Scale) {
    let theme = scene.theme();
    let (title_bg, text, border) = if w.is_active() {
        (theme.title_active, theme.text_active, theme.border_active)
    } else {
        (theme.title_inactive, theme.text_inactive, theme.border_inactive)
    };
    // The top: border and title bar with rounded corners; then the border's
    // sides and bottom along the content.
    let r = (CORNER_RADIUS * s) as f32;
    paint::fill_rounded(fb, clip, f.top, Radii::top(r), border, 255);
    paint::fill_rounded(fb, clip, f.title, Radii::top(r - f.border as f32), title_bg, 255);
    for strip in f.strips {
        let from = strip.y.max(f.top.bottom());
        fill(fb, clip, Rect::new(strip.x, from, strip.width, strip.bottom() - from), border);
    }
    draw_title(scene, fb, clip, f, w.title(), text, s);
    // The buttons: glyphs in the title text's colour, lines as thick as the
    // border's logical pixel.
    let line = s.line(1);
    let middle = if w.is_maximized() { Glyph::Restore } else { Glyph::Maximize };
    for (b, glyph) in [(f.close, Glyph::Close), (f.maximize, middle), (f.minimize, Glyph::Minimize)] {
        let area = b.intersect(&clip);
        for y in area.y..area.bottom() {
            let row = fb.row_mut(y as u32);
            for x in area.x..area.right() {
                if glyph_covers(glyph, x - b.x, y - b.y, b.width, line) {
                    row[x as usize] = text | OPAQUE;
                }
            }
        }
    }
}

/// The frame's soft shadow (the theme's, for an active or inactive
/// window), not under the frame itself and not over the rows a shell
/// keeps for itself (its strip is under the windows).
fn draw_shadow(
    scene: &Scene,
    shadows: &mut ShadowCache,
    fb: &mut dyn Framebuffer,
    clip: Rect,
    w: &Window,
    f: &PhysFrame,
    s: Scale,
) {
    let Some(shadow) = scene.theme().shadow(w.is_active()) else { return };
    let top = s.px(scene.reserved_top());
    let clip = clip.intersect(&Rect::new(clip.x, top, clip.width, (clip.bottom() - top).max(0)));
    let outer = f.outer;
    let r = s.px(CORNER_RADIUS);
    let occluder = Rect::new(outer.x, outer.y + r, outer.width, outer.height - r);
    shadow.scaled(s).draw_cached(shadows, fb, clip, outer, Radii::top(r as f32), occluder);
}

/// Soft drop shadow under an unframed client-drawn window (such as macOS
/// `NSWindowStyleMaskFullSizeContentView`), rounded on all four corners.
fn draw_own_frame_shadow(
    scene: &Scene,
    shadows: &mut ShadowCache,
    fb: &mut dyn Framebuffer,
    clip: Rect,
    w: &Window,
    placed: &Placed,
    s: Scale,
) {
    let Some(shadow) = scene.theme().shadow(w.is_active()) else { return };
    let top = s.px(scene.reserved_top());
    let clip = clip.intersect(&Rect::new(clip.x, top, clip.width, (clip.bottom() - top).max(0)));
    let outer = placed.surface;
    if outer.is_empty() {
        return;
    }
    let r = s.px(w.own_frame_shadow_radius() as i32).min(outer.width / 2).min(outer.height / 2);
    let occluder = Rect::new(outer.x + r, outer.y + r, (outer.width - 2 * r).max(0), (outer.height - 2 * r).max(0));
    shadow.scaled(s).draw_cached(shadows, fb, clip, outer, Radii::all(r as f32), occluder);
}

/// The title, from the left of the text area, vertically centred, cut off
/// where the area ends, drawn at the scale's own size.
fn draw_title(scene: &Scene, fb: &mut dyn Framebuffer, clip: Rect, f: &PhysFrame, title: &str, rgb: u32, s: Scale) {
    let font = scene.text();
    let h = font.line_height_at(s) as i32;
    let area = f.text.intersect(&clip);
    if area.is_empty() {
        return;
    }
    let top = f.text.y + (f.text.height - h) / 2;
    let mut pen = f.text.x;
    for c in title.chars() {
        let adv = font.advance_at(c, s) as i32;
        if pen >= f.text.right() {
            break;
        }
        let cell = Rect::new(pen, top, adv, h).intersect(&area);
        for y in cell.y..cell.bottom() {
            let gy = (y - top) as u32;
            let row = fb.row_mut(y as u32);
            for x in cell.x..cell.right() {
                let cov = font.coverage_at(c, (x - pen) as u32, gy, s);
                if cov != 0 {
                    let px = &mut row[x as usize];
                    *px = over_opaque(with_alpha(rgb, cov), *px);
                }
            }
        }
        pen += adv;
    }
}

/// The content, scaled from its buffer to the output's pixels, blended over
/// what is below. In a frame, only its visible bounds are drawn (xdg-shell
/// lets compositors clip to the window geometry): what a client draws
/// outside them would be under the frame.
fn draw_content(fb: &mut dyn Framebuffer, clip: Rect, w: &Window, placed: &Placed, s: Scale) {
    let shown = if w.is_decorated() { placed.bounds } else { placed.surface };
    draw_image(fb, clip, w.content(), placed.surface, shown, s);
}

/// Content `c` shown over the physical rectangle `dest`, only the part in
/// `shown` and `clip`, blended over what is below: pixel for pixel when its
/// buffer is the output's pixels (no transform or viewport, a buffer scale
/// the output's), by nearest neighbour when the scale is a whole number
/// but another, and smoothed (bilinear) for a client that draws at another
/// fraction (a buffer scale of 2 on a 150 % output is shrunk, ADR 0179).
fn draw_image(fb: &mut dyn Framebuffer, clip: Rect, c: &Content, dest: Rect, shown: Rect, s: Scale) {
    let area = shown.intersect(&clip).intersect(&dest);
    if area.is_empty() {
        return;
    }
    if pixel_for_pixel(c, dest, s) {
        // One buffer pixel per output pixel: rows copied (opaque runs whole), as a buffer of the
        // output's scale is, whether or not a viewport says so.
        let width = c.width as usize;
        for y in area.y..area.bottom() {
            let sy = (y - dest.y) as usize;
            let x0 = (area.x - dest.x) as usize;
            let src = &c.pixels[sy * width + x0..sy * width + x0 + area.width as usize];
            let row = fb.row_mut(y as u32);
            over_row(&mut row[area.x as usize..area.right() as usize], src);
        }
        return;
    }
    if !c.view.is_identity() {
        let cs = i64::from(c.scale.max(1));
        let (tw_u, th_u) = c.transformed_size();
        let (tw, th) = (i64::from(tw_u), i64::from(th_u));
        if tw == 0 || th == 0 {
            return;
        }
        let (sx, sy, sw, sh) = match c.view.source {
            Some((x, y, w, h)) => (i64::from(x), i64::from(y), i64::from(w), i64::from(h)),
            None => (0, 0, tw * 256 / cs, th * 256 / cs),
        };
        let (dw, dh) = (i64::from(dest.width.max(1)), i64::from(dest.height.max(1)));
        let one_to_one = cs == 1 && c.view.source.is_none() && (tw - dw).abs() <= 1 && (th - dh).abs() <= 1;
        let width = c.width as usize;
        if c.view.transform == 0 {
            let mut ux: Vec<usize> = Vec::with_capacity(area.width as usize);
            for x in area.x..area.right() {
                let lx = i64::from(x - dest.x);
                let u = if one_to_one {
                    lx.clamp(0, tw - 1) as usize
                } else {
                    let su = sx + (2 * lx + 1) * sw / (2 * dw);
                    (su * cs / 256).clamp(0, tw - 1) as usize
                };
                ux.push(u);
            }
            for y in area.y..area.bottom() {
                let ly = i64::from(y - dest.y);
                let v = if one_to_one {
                    ly.clamp(0, th - 1) as usize
                } else {
                    let sv = sy + (2 * ly + 1) * sh / (2 * dh);
                    (sv * cs / 256).clamp(0, th - 1) as usize
                };
                let src_row = &c.pixels[v * width..(v + 1) * width];
                let dst_row = &mut fb.row_mut(y as u32)[area.x as usize..area.right() as usize];
                for (dst, &u) in dst_row.iter_mut().zip(&ux) {
                    let p = src_row[u];
                    *dst = over_opaque(p, *dst);
                }
            }
        } else {
            for y in area.y..area.bottom() {
                let row = fb.row_mut(y as u32);
                for x in area.x..area.right() {
                    let p = c.sample(x - dest.x, y - dest.y, dest.width, dest.height);
                    let dst = &mut row[x as usize];
                    *dst = over_opaque(p, *dst);
                }
            }
        }
        return;
    }
    let bs = c.scale.max(1) as i32;
    let width = c.width as usize;
    if s.as_120ths() == bs as u32 * SCALE_UNIT {
        for y in area.y..area.bottom() {
            let sy = (y - dest.y) as usize;
            let x0 = (area.x - dest.x) as usize;
            let src = &c.pixels[sy * width + x0..sy * width + x0 + area.width as usize];
            let row = fb.row_mut(y as u32);
            over_row(&mut row[area.x as usize..area.right() as usize], src);
        }
    } else if c.smooth && bs == 1 && s.as_120ths() == 2 * SCALE_UNIT {
        draw_double(fb, c, dest, area);
    } else if c.smooth && s.as_120ths() > bs as u32 * SCALE_UNIT {
        draw_smooth(fb, c, dest, area, bs, s);
    } else if s.is_integer() && bs == 1 {
        // A buffer of scale 1 at a whole output scale (a Windows app's window at 200%): each
        // buffer pixel is `si` output pixels wide, and a row the same opaque buffer row gave is
        // copied rather than drawn again.
        let si = s.ceil() as i32;
        let x0 = area.x - dest.x;
        let mut last_sy: i32 = -1;
        let mut line: Vec<u32> = Vec::new();
        for y in area.y..area.bottom() {
            let sy = (y - dest.y) / si;
            if last_sy == sy {
                fb.row_mut(y as u32)[area.x as usize..area.right() as usize].copy_from_slice(&line);
                continue;
            }
            let src = &c.pixels[sy as usize * width..(sy as usize + 1) * width];
            let row = &mut fb.row_mut(y as u32)[area.x as usize..area.right() as usize];
            let mut opaque = true;
            let (mut sx, mut k) = ((x0 / si) as usize, x0 % si);
            for dst in row.iter_mut() {
                let p = src[sx];
                opaque &= p >= 0xff00_0000;
                *dst = over_opaque(p, *dst);
                k += 1;
                if k == si {
                    (sx, k) = (sx + 1, 0);
                }
            }
            if opaque {
                line.clear();
                line.extend_from_slice(row);
                last_sy = sy;
            } else {
                last_sy = -1;
            }
        }
    } else if s.is_integer() {
        let si = s.ceil() as i32;
        for y in area.y..area.bottom() {
            let sy = ((y - dest.y) * bs / si) as usize;
            let src = &c.pixels[sy * width..(sy + 1) * width];
            let row = fb.row_mut(y as u32);
            for x in area.x..area.right() {
                let p = src[((x - dest.x) * bs / si) as usize];
                let dst = &mut row[x as usize];
                *dst = over_opaque(p, *dst);
            }
        }
    } else {
        draw_smooth(fb, c, dest, area, bs, s);
    }
}

/// `src` over `dst`, pixel for pixel, made opaque: runs of opaque source pixels are copied whole
/// (one `memcpy` each, ADR 0232), the others blended. A window whose buffer has alpha (a
/// premultiplied DirectComposition swap chain, a Wayland `argb8888` buffer) is mostly opaque, and
/// blending every pixel of it cost most of a whole-window frame.
pub(super) fn over_row(dst: &mut [u32], src: &[u32]) {
    let n = dst.len().min(src.len());
    let mut i = 0;
    while i < n {
        let start = i;
        while i < n && src[i] >= 0xff00_0000 {
            i += 1;
        }
        if i > start {
            dst[start..i].copy_from_slice(&src[start..i]);
        }
        while i < n && src[i] < 0xff00_0000 {
            let p = src[i];
            if p == 0 {
                dst[i] |= OPAQUE;
            } else {
                dst[i] = over_opaque(p, dst[i]);
            }
            i += 1;
        }
    }
}

/// `(3 a + b) / 4` in each of the four 8-bit channels, rounded.
#[inline(always)]
fn mix31(a: u32, b: u32) -> u32 {
    const LO: u32 = 0x00ff_00ff;
    let lo = ((a & LO) * 3 + (b & LO) + 0x0002_0002) >> 2 & LO;
    let hi = (((a >> 8) & LO) * 3 + ((b >> 8) & LO) + 0x0002_0002) >> 2 & LO;
    lo | hi << 8
}

/// Linear interpolation `(a * (256 - w) + b * w) >> 8` on all 4 channels in parallel.
#[inline(always)]
fn lerp_px(a: u32, b: u32, w: u32) -> u32 {
    const LO: u32 = 0x00ff_00ff;
    let w0 = 256 - w;
    let lo = (((a & LO) * w0 + (b & LO) * w) >> 8) & LO;
    let hi = ((((a >> 8) & LO) * w0 + ((b >> 8) & LO) * w) >> 8) & LO;
    lo | (hi << 8)
}

/// [`draw_image`] smoothed for a scale-1 buffer at exactly 200 % (ADR 0219): the bilinear filter
/// of [`draw_smooth`] at that ratio puts every output pixel a quarter of a buffer pixel from its
/// nearest buffer pixel, so it is three quarters of that pixel and one quarter of the next one
/// towards it, in each direction (edges repeat their pixel).
fn draw_double(fb: &mut dyn Framebuffer, c: &Content, dest: Rect, area: Rect) {
    let (w, h) = (c.width as i32, c.height as i32);
    if w == 0 || h == 0 {
        return;
    }
    let (x0, n) = (area.x - dest.x, area.width as usize);
    let widen = |k: i32, out: &mut Vec<u32>| {
        let src = &c.pixels[(k * w) as usize..((k + 1) * w) as usize];
        let at = |i: i32| src[i.clamp(0, w - 1) as usize];
        let (first, last) = (x0 >> 1, (x0 + n as i32 - 1) >> 1);
        out.clear();
        out.reserve(n);
        let mut prev = at(first - 1);
        let mut here = at(first);
        let skip_first = (x0 & 1) != 0;
        for i in first..=last {
            let next = at(i + 1);
            if !(skip_first && i == first) {
                out.push(mix31(here, prev));
            }
            if out.len() < n {
                out.push(mix31(here, next));
            }
            (prev, here) = (here, next);
        }
    };
    let mut kept: [(i32, Vec<u32>); 3] = [(-1, Vec::new()), (-1, Vec::new()), (-1, Vec::new())];
    let slot = |k: i32, kept: &mut [(i32, Vec<u32>); 3]| -> usize {
        if let Some(i) = kept.iter().position(|e| e.0 == k) {
            return i;
        }
        let i = (0..3).min_by_key(|&i| kept[i].0).unwrap_or(0);
        widen(k, &mut kept[i].1);
        kept[i].0 = k;
        i
    };
    let mut line: Vec<u32> = alloc::vec![0; n];
    for y in area.y..area.bottom() {
        let o = y - dest.y;
        let near = (o / 2).min(h - 1);
        let other = if o % 2 == 0 { (near - 1).max(0) } else { (near + 1).min(h - 1) };
        let (a, b) = (slot(near, &mut kept), slot(other, &mut kept));
        let mut alpha = 0xff00_0000;
        for ((m, &p), &q) in line.iter_mut().zip(&kept[a].1).zip(&kept[b].1) {
            *m = mix31(p, q);
            alpha &= *m;
        }
        let row = &mut fb.row_mut(y as u32)[area.x as usize..area.right() as usize];
        if alpha == 0xff00_0000 {
            row.copy_from_slice(&line);
        } else {
            over_row(row, &line);
        }
    }
}

/// [`draw_image`] for a buffer that is not a whole number of buffer pixels
/// per output pixel: each output pixel takes the four buffer pixels around
/// its centre, weighted by distance (premultiplied channels, so edges stay
/// clean).
///
/// Exploits separability of bilinear filtering: horizontal interpolation is
/// computed once per distinct source row and kept in a 2-row cache, while the
/// vertical blend runs over two contiguous slices (with a direct-write fast
/// path whenever both source rows are fully opaque).
fn draw_smooth(fb: &mut dyn Framebuffer, c: &Content, dest: Rect, area: Rect, bs: i32, s: Scale) {
    let (w, h) = (i64::from(c.width), i64::from(c.height));
    if w == 0 || h == 0 {
        return;
    }
    let step = ((i64::from(bs) * i64::from(SCALE_UNIT)) << 16) / i64::from(s.as_120ths());
    let at = |o: i32| (i64::from(o) * step + step / 2 - 0x8000).max(0);
    let pick = |f: i64, len: i64| {
        let i = (f >> 16).min(len - 1);
        (i, (i + 1).min(len - 1), ((f & 0xffff) >> 8) as u32)
    };

    let n = area.width as usize;
    let mut xs: Vec<(usize, usize, u32)> = Vec::with_capacity(n);
    for x in area.x..area.right() {
        let (x0, x1, wx) = pick(at(x - dest.x), w);
        xs.push((x0 as usize, x1 as usize, wx));
    }

    let stride = c.width as usize;
    let mut hcache: [(i64, Vec<u32>, bool); 2] = [(-1, Vec::new(), false), (-1, Vec::new(), false)];
    let fill_hrow = |sy: i64, buf: &mut Vec<u32>| -> bool {
        let src = &c.pixels[(sy as usize) * stride..(sy as usize + 1) * stride];
        buf.clear();
        buf.reserve(n);
        let mut alpha = 0xff00_0000u32;
        for &(x0, x1, wx) in &xs {
            let p = lerp_px(src[x0], src[x1], wx);
            alpha &= p;
            buf.push(p);
        }
        alpha == 0xff00_0000
    };
    let get_hrow = |sy: i64, keep: i64, cache: &mut [(i64, Vec<u32>, bool); 2]| -> usize {
        if cache[0].0 == sy {
            return 0;
        }
        if cache[1].0 == sy {
            return 1;
        }
        let slot = if cache[0].0 == keep { 1 } else { 0 };
        cache[slot].2 = fill_hrow(sy, &mut cache[slot].1);
        cache[slot].0 = sy;
        slot
    };

    for y in area.y..area.bottom() {
        let (y0, y1, wy) = pick(at(y - dest.y), h);
        let s0 = get_hrow(y0, y1, &mut hcache);
        let s1 = get_hrow(y1, y0, &mut hcache);
        let row = &mut fb.row_mut(y as u32)[area.x as usize..area.right() as usize];
        let all_opaque = hcache[s0].2 && hcache[s1].2;
        let top = &hcache[s0].1;
        let bot = &hcache[s1].1;
        if all_opaque {
            if wy == 0 || s0 == s1 {
                row.copy_from_slice(top);
            } else {
                for ((dst, &t), &b) in row.iter_mut().zip(top).zip(bot) {
                    *dst = lerp_px(t, b, wy) | OPAQUE;
                }
            }
        } else if wy == 0 || s0 == s1 {
            over_row(row, top);
        } else {
            for ((dst, &t), &b) in row.iter_mut().zip(top).zip(bot) {
                let p = lerp_px(t, b, wy);
                *dst = over_opaque(p, *dst);
            }
        }
    }
}

/// The bilinear mix of four premultiplied pixels (top left, top right,
/// bottom left, bottom right); `wx` and `wy` are 0 to 255, the weights of
/// the right and bottom ones.
#[cfg(test)]
pub(super) fn blend4(p00: u32, p10: u32, p01: u32, p11: u32, wx: u32, wy: u32) -> u32 {
    lerp_px(lerp_px(p00, p10, wx), lerp_px(p01, p11, wx), wy)
}

#[cfg(test)]
mod tests {
    use super::super::over;
    use super::*;
    use alloc::vec;

    /// ADR 0232: copying opaque runs gives what blending every pixel gave.
    #[test]
    fn a_row_over_copies_opaque_runs_and_blends_the_rest() {
        let src = [0xff11_2233, 0xff44_5566, 0x8040_4040, 0x0000_0000, 0xff77_8899, 0x2010_1010, 0xffaa_bbcc];
        let below = [0x0010_2030, 0x00ff_ffff, 0x0080_8080, 0x0012_3456, 0x0000_0000, 0x00ff_0000, 0x0001_0101];
        let mut fast = below;
        over_row(&mut fast, &src);
        let slow: Vec<u32> = src.iter().zip(below).map(|(&p, d)| over(p, d) | OPAQUE).collect();
        assert_eq!(fast.to_vec(), slow);
        // A shorter source leaves the rest of the row.
        let mut row = vec![7u32; 4];
        over_row(&mut row, &[0xff00_0001]);
        assert_eq!(row, vec![0xff00_0001, 7, 7, 7]);
    }

    /// SWAR division-free `over`, `over_opaque`, `with_alpha`, `paint::mix`, and `blend4`
    /// match the reference scalar `/ 255` and channel-wise formulas bit-for-bit.
    #[test]
    fn swar_blending_and_blend4_match_reference_bit_for_bit() {
        let ref_over = |src: u32, dst: u32| -> u32 {
            let a = src >> 24;
            if a == 0xff {
                return src;
            }
            if src == 0 {
                return dst;
            }
            let inv = 255 - a;
            let ch = |sh: u32| {
                let s = (src >> sh) & 0xff;
                let d = (dst >> sh) & 0xff;
                (s + (d * inv + 127) / 255).min(255) << sh
            };
            ch(24) | ch(16) | ch(8) | ch(0)
        };
        let ref_with_alpha = |rgb: u32, alpha: u8| -> u32 {
            let a = u32::from(alpha);
            let ch = |sh: u32| ((((rgb >> sh) & 0xff) * a + 127) / 255) << sh;
            (a << 24) | ch(16) | ch(8) | ch(0)
        };
        let ref_mix = |dst: u32, src: u32, a: u32| -> u32 {
            if a >= 255 {
                return src | 0xff00_0000;
            }
            if a == 0 {
                return dst | 0xff00_0000;
            }
            let ch = |sh: u32| ((((src >> sh) & 0xff) * a + ((dst >> sh) & 0xff) * (255 - a) + 127) / 255) << sh;
            0xff00_0000 | ch(16) | ch(8) | ch(0)
        };
        let ref_blend4 = |p00: u32, p10: u32, p01: u32, p11: u32, wx: u32, wy: u32| -> u32 {
            let lerp = |a: u32, b: u32, w: u32| (a * (256 - w) + b * w) >> 8;
            let ch = |sh: u32| {
                let c = |p: u32| (p >> sh) & 0xff;
                lerp(lerp(c(p00), c(p10), wx), lerp(c(p01), c(p11), wx), wy) << sh
            };
            ch(24) | ch(16) | ch(8) | ch(0)
        };

        let mut x = 0x1234_5678_9abc_def0u64;
        let mut next = || -> u32 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u32
        };
        // Exhaustive check on edge / saturation inputs + 4096 pseudo-random cases.
        let edges = [0x0000_0000, 0x00ff_ffff, 0x01ff_ffff, 0x7f7f_7f7f, 0x80ff_00ff, 0xfeff_ffff, 0xffff_ffff];
        for &s in &edges {
            for &d in &edges {
                let want = ref_over(s, d);
                assert_eq!(over(s, d), want);
                assert_eq!(over_opaque(s, d), want | OPAQUE);
            }
        }
        for _ in 0..4096 {
            let (s, d, p01, p11) = (next(), next(), next(), next());
            let want = ref_over(s, d);
            assert_eq!(over(s, d), want);
            assert_eq!(over_opaque(s, d), want | OPAQUE);
            let a = (next() & 0xff) as u8;
            assert_eq!(with_alpha(s & 0x00ff_ffff, a), ref_with_alpha(s & 0x00ff_ffff, a));
            assert_eq!(paint::mix(d, s & 0x00ff_ffff, u32::from(a)), ref_mix(d, s & 0x00ff_ffff, u32::from(a)));
            let (wx, wy) = (next() & 0xff, next() & 0xff);
            assert_eq!(blend4(s, d, p01, p11, wx, wy), ref_blend4(s, d, p01, p11, wx, wy));
        }
    }
}
