use super::frame::{FrameLayout, PADDING};
use super::*;
use alloc::string::String;
use alloc::vec::Vec;

const BG: u32 = Theme::NEUTRAL.background;

/// A window of `w` × `h` pixels of `pixel` at `scale`, undecorated unless
/// asked, at (`x`, `y`).
#[allow(clippy::too_many_arguments)]
fn window(scene: &mut Scene, x: i32, y: i32, w: u32, h: u32, scale: u32, pixel: u32, decorated: bool) -> WindowId {
    let id = scene.add_window(0, decorated);
    scene.resize_content(id, w, h, scale);
    scene.content_mut(id).unwrap().pixels.fill(pixel);
    scene.set_position(id, x, y);
    id
}

/// The picture as one character per pixel, from `key`; `?` for colours not
/// in it.
fn picture(fb: &MemoryFramebuffer, key: &[(char, u32)]) -> Vec<String> {
    (0..fb.height())
        .map(|y| {
            (0..fb.width())
                .map(|x| {
                    let p = fb.pixel(x, y).unwrap();
                    key.iter().find(|(_, c)| *c == p).map_or('?', |(k, _)| *k)
                })
                .collect()
        })
        .collect()
}

#[test]
fn rectangles() {
    let a = Rect::new(0, 0, 10, 10);
    let b = Rect::new(5, 5, 10, 10);
    assert_eq!(a.intersect(&b), Rect::new(5, 5, 5, 5));
    assert_eq!(a.union(&b), Rect::new(0, 0, 15, 15));
    assert!(a.intersect(&Rect::new(20, 20, 1, 1)).is_empty());
    assert_eq!(Rect::new(1, 1, 3, 3).scale_down_out(2), Rect::new(0, 0, 2, 2));
    assert_eq!(Rect::new(1, 2, 3, 4).scale(Scale::from_int(2)), Rect::new(2, 4, 6, 8));
    assert_eq!(Rect::new(0, 0, -3, 2), Rect::new(0, 0, 0, 2));
    assert!(a.contains(9, 0) && !a.contains(10, 0));
}

/// An intersection without overlap has no width *and* no height, so a row
/// loop over it never runs (the shell's icon `draw` panicked on a result
/// with zero width and a real height).
#[test]
fn intersections_without_overlap_have_no_rows() {
    let clip = Rect::new(100, 50, 40, 30);
    let no_rows = |r: Rect| r.is_empty() && r.width == 0 && r.height == 0 && r.bottom() == r.y;
    // Fully outside, on every side, and the same rows/columns but apart.
    for other in [
        Rect::new(0, 50, 20, 30),   // left, same rows
        Rect::new(200, 50, 20, 30), // right, same rows
        Rect::new(100, 0, 40, 10),  // above, same columns
        Rect::new(100, 90, 40, 10), // below, same columns
        Rect::new(0, 0, 10, 10),    // diagonal
    ] {
        assert!(no_rows(clip.intersect(&other)), "{other:?}");
        assert!(no_rows(other.intersect(&clip)), "{other:?}");
    }
    // Touching edges share no pixel.
    for other in [
        Rect::new(60, 50, 40, 30),  // ends where clip starts (x)
        Rect::new(140, 50, 10, 30), // starts where clip ends (x)
        Rect::new(100, 20, 40, 30), // ends where clip starts (y)
        Rect::new(100, 80, 40, 10), // starts where clip ends (y)
        Rect::new(140, 80, 5, 5),   // corner to corner
    ] {
        assert!(no_rows(clip.intersect(&other)), "{other:?}");
        assert!(no_rows(other.intersect(&clip)), "{other:?}");
    }
    // An empty side, inside the other or not, gives nothing.
    for empty in
        [Rect::new(110, 55, 0, 10), Rect::new(110, 55, 10, 0), Rect::new(110, 55, 0, 0), Rect::new(0, 0, 0, 500)]
    {
        assert!(no_rows(clip.intersect(&empty)), "{empty:?}");
        assert!(no_rows(empty.intersect(&clip)), "{empty:?}");
    }
    // One pixel of overlap is kept, and so is containment.
    assert_eq!(clip.intersect(&Rect::new(139, 79, 5, 5)), Rect::new(139, 79, 1, 1));
    assert_eq!(clip.intersect(&Rect::new(0, 0, 1000, 1000)), clip);
    assert_eq!(Rect::new(i32::MIN, i32::MIN, i32::MAX, i32::MAX).intersect(&clip), Rect::new(100, 50, 0, 0));
}

#[test]
fn premultiplied_blending() {
    // Opaque replaces, fully transparent keeps.
    assert_eq!(over(0xff11_2233, 0xff44_5566), 0xff11_2233);
    assert_eq!(over(0x0000_0000, 0xff44_5566), 0xff44_5566);
    // Half-transparent black halves (rounded): 0x20 * 127 / 255 = 16.
    assert_eq!(over(0x8000_0000, 0xff20_2020), 0xff10_1010);
    // Premultiplied half red over blue.
    assert_eq!(over(0x8080_0000, 0xff00_00ff), 0xff80_007f);
    assert_eq!(with_alpha(0xff_ff_ff, 0x80), 0x8080_8080);
    assert_eq!(with_alpha(0x12_34_56, 255), 0xff12_3456);
}

/// A scene drawn pixel for pixel: two undecorated windows overlapping, the
/// upper one half transparent.
#[test]
fn composes_a_small_scene() {
    let mut scene = Scene::new(8, 6, 1);
    window(&mut scene, 1, 1, 4, 3, 1, 0xffff_0000, false);
    window(&mut scene, 3, 2, 4, 3, 1, 0x8000_0080, false);
    let mut fb = MemoryFramebuffer::new(8, 6);
    let drawn = scene.render(&mut fb);
    assert_eq!(drawn, [Rect::new(0, 0, 8, 6)]);
    // Blue at half alpha over red: (0xff * 127 + 127) / 255 = 127, plus
    // 0x80 blue; over the background 0x20 * 127 / 255 = 16 each.
    let key = [('.', BG), ('R', 0xff_00_00), ('M', 0x7f_00_80), ('b', 0x10_10_90)];
    assert_eq!(picture(&fb, &key), ["........", ".RRRR...", ".RRMMbb.", ".RRMMbb.", "...bbbb.", "........"]);
    // Nothing changed: nothing drawn.
    assert!(scene.render(&mut fb).is_empty());
}

#[test]
fn only_damage_is_drawn_and_presented() {
    let mut scene = Scene::new(16, 16, 1);
    let id = window(&mut scene, 4, 4, 8, 8, 1, 0xff00_ff00, false);
    let mut fb = MemoryFramebuffer::new(16, 16);
    scene.render(&mut fb);
    fb.take_presented();
    // Two pixels change; the client damages just them.
    let c = scene.content_mut(id).unwrap();
    c.pixels[0] = 0xff00_00ff;
    c.pixels[1] = 0xff00_00ff;
    scene.damage_content(id, Rect::new(0, 0, 2, 1));
    let drawn = scene.render(&mut fb);
    assert_eq!(drawn, [Rect::new(4, 4, 2, 1)]);
    assert_eq!(fb.take_presented(), drawn);
    assert_eq!((fb.pixel(4, 4), fb.pixel(5, 4), fb.pixel(6, 4)), (Some(0xff), Some(0xff), Some(0xff00)));
    // Moving a window damages where it was and where it is.
    scene.set_position(id, 0, 0);
    let drawn = scene.render(&mut fb);
    assert_eq!(drawn.iter().fold(Rect::default(), |a, r| a.union(r)), Rect::new(0, 0, 12, 12));
    assert_eq!((fb.pixel(0, 0), fb.pixel(11, 11)), (Some(0xff), Some(BG)));
}

#[test]
fn damage_tracking_merges_nearby_overlaps_but_keeps_costly_gaps() {
    let mut scene = Scene::new(200, 200, 1);
    let mut fb = MemoryFramebuffer::new(200, 200);
    scene.render(&mut fb);

    scene.damage_physical(Rect::new(10, 10, 40, 40));
    scene.damage_physical(Rect::new(20, 20, 40, 40));
    assert_eq!(scene.damage(), [Rect::new(10, 10, 50, 50)]);

    scene.damage_all();
    scene.render(&mut fb);
    // The bounding box of a cross would redraw far more pixels than its two
    // arms, so the damage tracker must leave those rectangles separate.
    scene.damage_physical(Rect::new(10, 99, 100, 2));
    scene.damage_physical(Rect::new(59, 50, 2, 100));
    assert_eq!(scene.damage(), [Rect::new(10, 99, 100, 2), Rect::new(59, 50, 2, 100)]);
}

#[test]
fn hidpi_scales_logical_coordinates_and_buffers() {
    // Output scale 2: a buffer at scale 1 is doubled, one at scale 2 is
    // copied pixel for pixel; positions are logical.
    let mut scene = Scene::new(16, 8, 2);
    let lo = window(&mut scene, 0, 0, 2, 2, 1, 0, false);
    let hi = window(&mut scene, 4, 0, 4, 4, 2, 0, false);
    let c = scene.content_mut(lo).unwrap();
    c.pixels.copy_from_slice(&[0xffff_0000, 0xff00_ff00, 0xff00_00ff, 0xffff_ffff]);
    let c = scene.content_mut(hi).unwrap();
    for (i, p) in c.pixels.iter_mut().enumerate() {
        *p = 0xff00_0000 | i as u32;
    }
    let mut fb = MemoryFramebuffer::new(16, 8);
    scene.render(&mut fb);
    let row = |y: u32| (0..8).map(|x| fb.pixel(x, y).unwrap()).collect::<Vec<_>>();
    assert_eq!(row(0)[..4], [0xff0000, 0xff0000, 0x00ff00, 0x00ff00]);
    assert_eq!(row(3)[..4], [0x0000ff, 0x0000ff, 0xffffff, 0xffffff]);
    assert_eq!(fb.pixel(4, 0), Some(BG));
    assert_eq!((8..12).map(|x| fb.pixel(x, 1).unwrap()).collect::<Vec<_>>(), [4, 5, 6, 7]);
    // Content damage in buffer pixels lands on whole logical pixels.
    scene.damage_content(hi, Rect::new(1, 1, 1, 1));
    assert_eq!(scene.render(&mut fb), [Rect::new(8, 0, 2, 2)]);
}

#[test]
fn draws_the_neutral_frame_around_toplevels() {
    let theme = Theme::FLAT;
    let mut scene = Scene::new(200, 100, 1);
    scene.set_theme(theme);
    let id = window(&mut scene, 20, 40, 120, 40, 1, 0xff10_2030, true);
    scene.set_title(id, "Hi");
    scene.set_active(id, true);
    let mut fb = MemoryFramebuffer::new(200, 100);
    scene.render(&mut fb);
    let f = FrameLayout::around(Rect::new(20, 40, 120, 40));
    assert_eq!(f.outer, Rect::new(19, 15, 122, 66));
    assert_eq!(scene.frame_rect(id), Some(f.outer));
    // Border on every side, the title bar above the content; the top
    // corners are rounded (CORNER_RADIUS), the bottom ones square.
    for (x, y) in [(30, 15), (129, 15), (19, 80), (140, 80), (19, 50), (140, 50), (60, 15), (60, 80)] {
        assert_eq!(fb.pixel(x, y), Some(theme.border_active), "border at {x},{y}");
    }
    assert_eq!(fb.pixel(19, 15), Some(BG), "the top left corner is cut");
    assert_eq!(fb.pixel(140, 15), Some(BG), "the top right corner is cut");
    assert_eq!(fb.pixel(18, 50), Some(BG));
    assert_eq!(fb.pixel(100, 17), Some(theme.title_active));
    assert_eq!(fb.pixel(60, 40), Some(0x10_20_30));
    // The title in the 8x16 font, from PADDING, centred in the bar.
    let font = &poly_gfx::SPLEEN_8X16;
    let (tx, ty) = (20 + PADDING, 16 + (TITLE_HEIGHT - 16) / 2);
    for gy in 0..16 {
        for gx in 0..8 {
            let want = if font.glyph('H').is_set(gx, gy) { theme.text_active } else { theme.title_active };
            assert_eq!(fb.pixel(tx as u32 + gx, ty as u32 + gy), Some(want), "glyph pixel {gx},{gy}");
        }
    }
    // The close button: the centre of its cross is drawn, its corners not.
    let c = f.close;
    assert_eq!(c, Rect::new(140 - 4 - CLOSE_SIZE, 20, CLOSE_SIZE, CLOSE_SIZE));
    assert_eq!(fb.pixel((c.x + 7) as u32, (c.y + 7) as u32), Some(theme.text_active));
    assert_eq!(fb.pixel(c.x as u32, c.y as u32), Some(theme.title_active));
    // Inactive: other colours.
    scene.set_active(id, false);
    scene.render(&mut fb);
    assert_eq!(fb.pixel(100, 17), Some(theme.title_inactive));
    assert_eq!(fb.pixel(19, 50), Some(theme.border_inactive));
}

#[test]
fn the_frame_follows_the_window_geometry_and_the_scale() {
    let mut scene = Scene::new(400, 200, 2);
    scene.set_theme(Theme::FLAT);
    let id = window(&mut scene, 40, 40, 100, 60, 1, 0xff00_0000, true);
    // A geometry 10 pixels inside the content on each side.
    scene.set_geometry(id, Some(Rect::new(10, 10, 80, 40)));
    let f = FrameLayout::around(Rect::new(50, 50, 80, 40));
    assert_eq!(scene.frame_rect(id), Some(f.outer));
    let mut fb = MemoryFramebuffer::new(400, 200);
    scene.render(&mut fb);
    // At scale 2 the border is two physical pixels wide.
    let theme = Theme::FLAT;
    let (ox, oy) = (f.outer.x * 2, f.outer.y * 2);
    assert_eq!(fb.pixel(ox as u32, (oy + 30) as u32), Some(theme.border_inactive));
    assert_eq!(fb.pixel((ox + 1) as u32, (oy + 30) as u32), Some(theme.border_inactive));
    assert_eq!(fb.pixel((ox - 1) as u32, (oy + 30) as u32), Some(BG));
}

#[test]
fn hit_tests_find_the_topmost_part() {
    let mut scene = Scene::new(300, 200, 1);
    let a = window(&mut scene, 20, 40, 100, 50, 1, 0xff00_0000, true);
    let b = window(&mut scene, 60, 60, 100, 50, 1, 0xff00_0000, true);
    let fb_close = FrameLayout::around(Rect::new(60, 60, 100, 50)).close;
    assert_eq!(scene.hit_test(fb_close.x + 2, fb_close.y + 2), Hit::Close(b));
    assert_eq!(scene.hit_test(70, 45), Hit::TitleBar(b));
    assert_eq!(scene.hit_test(30, 50), Hit::Surface { window: a, x: 10, y: 10 });
    assert_eq!(scene.hit_test(70, 70), Hit::Surface { window: b, x: 10, y: 10 });
    assert_eq!(scene.hit_test(19, 50), Hit::Border(a));
    // Beyond the visible border the invisible sizing zone, as Windows' sizing border (ADR 0234):
    // border and zone are 8 logical pixels, then the desktop.
    assert_eq!(scene.hit_test(19 - RESIZE_REACH, 50), Hit::Border(a));
    assert_eq!(scene.hit_test(19 - RESIZE_REACH - 1, 50), Hit::Desktop);
    assert_eq!(scene.hit_test(5, 5), Hit::Desktop);
    scene.raise(a);
    assert_eq!(scene.hit_test(70, 70), Hit::Surface { window: a, x: 50, y: 30 });
}

#[test]
fn raising_and_removing_change_what_is_on_top() {
    let mut scene = Scene::new(10, 10, 1);
    let a = window(&mut scene, 0, 0, 5, 5, 1, 0xffff_0000, false);
    let _b = window(&mut scene, 2, 2, 5, 5, 1, 0xff00_ff00, false);
    let mut fb = MemoryFramebuffer::new(10, 10);
    scene.render(&mut fb);
    assert_eq!(fb.pixel(3, 3), Some(0x00ff00));
    scene.raise(a);
    scene.render(&mut fb);
    assert_eq!(fb.pixel(3, 3), Some(0xff0000));
    scene.remove_window(a);
    scene.render(&mut fb);
    assert_eq!((fb.pixel(3, 3), fb.pixel(0, 0)), (Some(0x00ff00), Some(BG)));
}

#[test]
fn windows_without_content_are_not_drawn() {
    let mut scene = Scene::new(64, 64, 1);
    let id = scene.add_window(7, true);
    scene.set_position(id, 10, 30);
    let mut fb = MemoryFramebuffer::new(64, 64);
    scene.render(&mut fb);
    assert!(fb.pixels().iter().all(|p| p & 0xff_ffff == BG));
    assert_eq!(scene.hit_test(12, 32), Hit::Desktop);
    assert_eq!(scene.window(id).unwrap().owner(), 7);
}

#[test]
fn new_windows_cascade() {
    let mut scene = Scene::new(400, 300, 1);
    assert_eq!(scene.place(0, 0, 100, 100, true), (32 + BORDER, 32 + TITLE_HEIGHT + BORDER));
    assert_eq!(scene.place(0, 0, 100, 100, true), (64 + BORDER, 64 + TITLE_HEIGHT + BORDER));
    // One that would not fit starts over.
    assert_eq!(scene.place(5, 5, 350, 200, false), (32 - 5, 32 - 5));
}

#[test]
fn a_ppm_holds_the_picture() {
    let mut fb = MemoryFramebuffer::new(2, 1);
    fb.row_mut(0).copy_from_slice(&[0xff11_2233, 0x44_5566]);
    assert_eq!(fb.to_ppm(), [b"P6\n2 1\n255\n".as_slice(), &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66]].concat());
}

/// A 3 × 2 picture `abc` / `def` (one colour per letter) drawn through
/// every buffer transform: what the client turned, the compositor turns
/// back (wayland.xml: transforms are counter-clockwise, flips first).
#[test]
fn buffer_transforms_are_undone() {
    let colours = [0xffff_0000, 0xff00_ff00, 0xff00_00ff, 0xffff_ff00, 0xff00_ffff, 0xffff_00ff];
    let key = [
        ('.', BG),
        ('a', 0xff0000),
        ('b', 0x00ff00),
        ('c', 0x0000ff),
        ('d', 0xffff00),
        ('e', 0x00ffff),
        ('f', 0xff00ff),
    ];
    let draw = |transform: u32| {
        let mut scene = Scene::new(4, 4, 1);
        let id = scene.add_window(0, false);
        // A buffer holding abc/def with `transform` applied.
        let (w, h) = if transform & 1 != 0 { (2, 3) } else { (3, 2) };
        scene.resize_content(id, w, h, 1);
        scene.set_view(id, View { transform, ..View::default() });
        let c = scene.content_mut(id).unwrap();
        for v in 0..2 {
            for u in 0..3 {
                let (bx, by) = buffer_point(transform, u, v, 3, 2);
                c.pixels[(by * w as i32 + bx) as usize] = colours[(v * 3 + u) as usize];
            }
        }
        let mut fb = MemoryFramebuffer::new(4, 4);
        scene.render(&mut fb);
        picture(&fb, &key)
    };
    for t in 0..8 {
        assert_eq!(draw(t), ["abc.", "def.", "....", "...."], "transform {t}");
    }
    // The 90° buffer as the client draws it: the picture turned
    // counter-clockwise (its right column on top, its left at the bottom).
    assert_eq!(buffer_point(1, 2, 0, 3, 2), (0, 0));
    assert_eq!(buffer_point(1, 0, 0, 3, 2), (0, 2));
    // Flipped: mirrored around the vertical axis.
    assert_eq!(buffer_point(4, 0, 0, 3, 2), (2, 0));
}

/// A viewport crops a source rectangle and scales it to its destination.
#[test]
fn viewports_crop_and_scale() {
    let mut scene = Scene::new(8, 4, 1);
    let id = scene.add_window(0, false);
    scene.resize_content(id, 4, 2, 1);
    let c = scene.content_mut(id).unwrap();
    c.pixels.copy_from_slice(&[
        0xffff_0000,
        0xff00_ff00,
        0xff00_00ff,
        0xffff_ffff,
        0xff00_0000,
        0xff00_ff00,
        0xff00_00ff,
        0xffff_ffff,
    ]);
    // The middle two columns of the top row, shown 4 × 2.
    scene.set_view(id, View { source: Some((256, 0, 512, 256)), destination: Some((4, 2)), ..View::default() });
    assert_eq!(scene.window(id).unwrap().surface_rect(), Rect::new(0, 0, 4, 2));
    let mut fb = MemoryFramebuffer::new(8, 4);
    scene.render(&mut fb);
    let key = [('.', BG), ('g', 0x00ff00), ('b', 0x0000ff)];
    assert_eq!(picture(&fb, &key), ["ggbb....", "ggbb....", "........", "........"]);
    // Only a destination: the whole buffer scaled down.
    scene.set_view(id, View { destination: Some((2, 1)), ..View::default() });
    scene.render(&mut fb);
    let key = [('.', BG), ('g', 0x00ff00), ('w', 0xffffff)];
    assert_eq!(picture(&fb, &key), ["gw......", "........", "........", "........"]);
}

/// Buffer rectangles lead back to the surface rectangles that show them (the
/// damage of a client behind a viewport redrawn where it shows).
#[test]
fn buffer_rectangles_map_back_to_where_they_show() {
    // A 2x output the fractional-scale way: a 2000x1200 buffer of scale 1 shown 1000x600.
    let hidpi = View { destination: Some((1000, 600)), ..View::default() };
    assert_eq!(hidpi.logical_rect(Rect::new(20, 40, 60, 80), 2000, 1200, 1), Rect::new(10, 20, 30, 40));
    // Odd edges round outwards.
    assert_eq!(hidpi.logical_rect(Rect::new(21, 41, 1, 1), 2000, 1200, 1), Rect::new(10, 20, 1, 1));
    // Everything, and more than everything: the whole surface.
    assert_eq!(hidpi.logical_rect(Rect::new(0, 0, 2000, 1200), 2000, 1200, 1), Rect::new(0, 0, 1000, 600));
    assert_eq!(hidpi.logical_rect(Rect::new(-9, -9, 9999, 9999), 2000, 1200, 1), Rect::new(0, 0, 1000, 600));
    assert!(hidpi.logical_rect(Rect::new(5, 5, 0, 3), 2000, 1200, 1).is_empty());
    // Scaled by 1.5 (not whole pixels): a pixel more on every side, clipped.
    let frac = View { destination: Some((4, 2)), ..View::default() };
    assert_eq!(frac.logical_rect(Rect::new(2, 0, 1, 1), 6, 3, 1), Rect::new(0, 0, 3, 2));
    // A source crop: the buffer's middle shown over the whole destination.
    let crop = View { source: Some((256, 0, 512, 256)), destination: Some((4, 2)), ..View::default() };
    assert_eq!(crop.logical_rect(Rect::new(1, 0, 1, 1), 4, 2, 1), Rect::new(0, 0, 2, 2));
    // Outside the source: nothing shows it.
    assert!(crop.logical_rect(Rect::new(3, 0, 1, 1), 4, 2, 1).is_empty());
    // Buffer scale 2 with a transform, no viewport: the inverse of buffer_rect, pixel by pixel.
    for transform in 0..8 {
        let view = View { transform, ..View::default() };
        let (tw, th) = if transform & 1 != 0 { (4, 6) } else { (6, 4) };
        for v in 0..th / 2 {
            for u in 0..tw / 2 {
                let b = view.buffer_rect(Rect::new(u, v, 1, 1), 6, 4, 2);
                assert_eq!(view.logical_rect(b, 6, 4, 2), Rect::new(u, v, 1, 1), "{transform}");
                for (x, y) in [(b.x, b.y), (b.x + b.width - 1, b.y + b.height - 1)] {
                    let (su, sv) = surface_point(transform, x, y, tw, th);
                    assert_eq!(buffer_point(transform, su, sv, tw, th), (x, y), "{transform}");
                }
            }
        }
    }
}

/// A client behind a viewport that damages a few buffer pixels damages the
/// screen there, not its whole window.
#[test]
fn damage_behind_a_viewport_stays_small() {
    let mut scene = Scene::new(1000, 700, 1);
    let w = scene.add_window(1, false);
    scene.set_content(
        w,
        Content {
            width: 400,
            height: 300,
            scale: 1,
            pixels: alloc::vec![0xff00_0000; 400 * 300],
            view: View { destination: Some((200, 150)), ..View::default() },
            smooth: false,
            opaque: true,
        },
    );
    scene.set_position(w, 100, 50);
    let mut fb = MemoryFramebuffer::new(1000, 700);
    scene.render(&mut fb);
    assert!(!scene.has_damage());
    scene.damage_content(w, Rect::new(40, 20, 8, 6));
    assert_eq!(scene.damage(), [Rect::new(120, 60, 4, 3)]);
}

/// Surface rectangles (`wl_surface.damage`) lead to the buffer pixels
/// behind them through the viewport, the buffer scale and the transform.
#[test]
fn surface_rectangles_map_to_buffer_pixels() {
    let plain = View::default();
    // The buffer scale alone.
    assert_eq!(plain.buffer_rect(Rect::new(1, 2, 3, 4), 40, 20, 2), Rect::new(2, 4, 6, 8));
    assert_eq!(plain.buffer_rect(Rect::new(1, 2, 3, 4), 40, 20, 1), Rect::new(1, 2, 3, 4));
    // Larger than the surface (how clients say "everything"), partly or
    // wholly outside it, empty.
    assert_eq!(plain.buffer_rect(Rect::new(0, 0, i32::MAX, i32::MAX), 40, 20, 2), Rect::new(0, 0, 40, 20));
    assert_eq!(plain.buffer_rect(Rect::new(-5, -5, 10, 10), 40, 20, 2), Rect::new(0, 0, 10, 10));
    assert!(plain.buffer_rect(Rect::new(30, 0, 5, 5), 40, 20, 2).is_empty());
    assert!(plain.buffer_rect(Rect::new(3, 3, 0, 5), 40, 20, 2).is_empty());
    // A 2x output the fractional-scale way: a 2000x1200 buffer of scale 1
    // shown 1000x600. The whole surface is the whole buffer, not its
    // top-left quarter.
    let hidpi = View { destination: Some((1000, 600)), ..View::default() };
    assert_eq!(hidpi.buffer_rect(Rect::new(0, 0, 1000, 600), 2000, 1200, 1), Rect::new(0, 0, 2000, 1200));
    assert_eq!(hidpi.buffer_rect(Rect::new(10, 20, 30, 40), 2000, 1200, 1), Rect::new(20, 40, 60, 80));
    // Scaled by 1.5: rounded outwards.
    let frac = View { destination: Some((4, 2)), ..View::default() };
    assert_eq!(frac.buffer_rect(Rect::new(1, 0, 1, 1), 6, 3, 1), Rect::new(1, 0, 2, 2));
    // A source: the middle two columns of the top row of a 4x2 buffer.
    let crop = View { source: Some((256, 0, 512, 256)), destination: Some((4, 2)), ..View::default() };
    assert_eq!(crop.buffer_rect(Rect::new(0, 0, 4, 2), 4, 2, 1), Rect::new(1, 0, 2, 1));
    assert_eq!(crop.buffer_rect(Rect::new(2, 0, 2, 2), 4, 2, 1), Rect::new(2, 0, 1, 1));
    // Every transform: a surface pixel is the buffer pixel `buffer_point`
    // names, and the whole surface the whole 3x2 buffer.
    for transform in 0..8 {
        let view = View { transform, ..View::default() };
        let (tw, th) = if transform & 1 != 0 { (2, 3) } else { (3, 2) };
        for v in 0..th {
            for u in 0..tw {
                let (bx, by) = buffer_point(transform, u, v, tw, th);
                assert_eq!(view.buffer_rect(Rect::new(u, v, 1, 1), 3, 2, 1), Rect::new(bx, by, 1, 1), "{transform}");
            }
        }
        assert_eq!(view.buffer_rect(Rect::new(0, 0, tw, th), 3, 2, 1), Rect::new(0, 0, 3, 2), "{transform}");
    }
}

/// A window part of another (a subsurface, a popup) moves and is raised
/// with it, and can be stacked below it.
#[test]
fn families_move_and_stack_together() {
    let mut scene = Scene::new(20, 10, 1);
    let a = window(&mut scene, 0, 0, 6, 6, 1, 0xffff_0000, false);
    let b = window(&mut scene, 4, 2, 6, 6, 1, 0xff00_ff00, false);
    let child = window(&mut scene, 2, 2, 2, 2, 1, 0xff00_00ff, false);
    scene.set_parent(child, Some(a));
    scene.place_above(child, a);
    assert_eq!(scene.family(a), [a, child]);
    assert_eq!(scene.root(child), a);
    // Raising the parent brings the child along.
    scene.raise(a);
    let order: Vec<WindowId> = scene.windows().iter().map(|w| w.id()).collect();
    assert_eq!(order, [b, a, child]);
    scene.set_position(a, 10, 0);
    assert_eq!(scene.window(child).unwrap().position(), (12, 2));
    // Below its parent: hidden behind it.
    scene.restack_below(child, a);
    let order: Vec<WindowId> = scene.windows().iter().map(|w| w.id()).collect();
    assert_eq!(order, [b, child, a]);
    let mut fb = MemoryFramebuffer::new(20, 10);
    scene.render(&mut fb);
    assert_eq!(fb.pixel(12, 2), Some(0xff0000));
    scene.restack_above(child, a);
    scene.render(&mut fb);
    assert_eq!(fb.pixel(12, 2), Some(0x0000ff));
    // No cycles.
    scene.set_parent(a, Some(child));
    assert_eq!(scene.window(a).unwrap().parent(), None);
    scene.remove_window(a);
    assert_eq!(scene.window(child).unwrap().parent(), None);
}

/// A client's cursor image replaces the arrow, with its hot spot.
#[test]
fn cursor_images_and_hidden_cursors() {
    let mut scene = Scene::new(10, 10, 1);
    scene.set_cursor(Some((5, 5)));
    let content = Content { width: 2, height: 2, scale: 1, pixels: alloc::vec![0xff12_3456; 4], ..Content::default() };
    scene.set_cursor_look(CursorLook::Image { content, hx: 1, hy: 1 });
    let mut fb = MemoryFramebuffer::new(10, 10);
    scene.render(&mut fb);
    assert_eq!((fb.pixel(4, 4), fb.pixel(5, 5), fb.pixel(6, 6)), (Some(0x123456), Some(0x123456), Some(BG)));
    scene.set_cursor_look(CursorLook::Hidden);
    scene.render(&mut fb);
    assert_eq!(fb.pixel(4, 4), Some(BG));
    assert_eq!(scene.cursor_rect(5, 5), Rect::default());
}

/// A named look is drawn at the scale with its hot spot at the pointer, and leaves nothing
/// behind when the pointer moves on (ADR 0234).
#[test]
fn named_cursors_are_drawn_scaled_around_their_hot_spot() {
    let mut scene = Scene::new(40, 40, 2);
    scene.set_cursor(Some((10, 10)));
    scene.set_cursor_look(CursorLook::Named(NamedCursor::ResizeEW));
    // Hot spot (9, 4): the picture's top left is at logical (1, 6), physical (2, 12).
    assert_eq!(scene.cursor_rect(10, 10), Rect::new(1, 6, 19, 9));
    let mut fb = MemoryFramebuffer::new(40, 40);
    scene.render(&mut fb);
    // The left tip (cell 0,4) is black, two physical pixels wide; the cell after it white.
    assert_eq!((fb.pixel(2, 20), fb.pixel(3, 21)), (Some(0x000000), Some(0x000000)));
    assert_eq!(fb.pixel(4, 20), Some(0xffffff));
    assert_eq!(fb.pixel(2, 12), Some(BG), "clear cells show what is below");
    scene.set_cursor(Some((15, 15)));
    scene.render(&mut fb);
    assert_eq!(fb.pixel(2, 20), Some(BG));
}

/// A cursor theme's picture (ADR 0252) replaces Poly's own at the output's scale: its pixels
/// blended at the hot spot, inside the rectangle the scene damages; the busy arrow steps through
/// the animation's frames; without a picture for a look, Poly's own is drawn.
#[test]
fn a_cursor_theme_draws_its_pictures() {
    use super::xcursor::{CursorTheme, XCursor, XImage};
    let img = |nominal: u32, side: u32, hot: (u32, u32), argb: u32| XImage {
        nominal,
        width: side,
        height: side,
        hot,
        delay: 40,
        pixels: alloc::vec![argb; (side * side) as usize],
    };
    let mut theme = CursorTheme::default();
    theme.insert(
        NamedCursor::Hand,
        XCursor { images: alloc::vec![img(24, 24, (10, 1), 0xff00_ff00), img(48, 48, (21, 3), 0x8000_0080)] },
    );
    theme.insert(
        NamedCursor::Progress,
        XCursor { images: alloc::vec![img(48, 4, (0, 0), 0xff11_1111), img(48, 4, (0, 0), 0xff22_2222)] },
    );
    let mut scene = Scene::new(80, 80, 2);
    scene.set_cursor_theme(Some(alloc::sync::Arc::new(theme)));
    scene.set_cursor(Some((20, 20)));
    scene.set_cursor_look(CursorLook::Named(NamedCursor::Hand));
    // At 200 % the 48-pixel picture, its hot spot (21, 3) at physical (40, 40).
    assert_eq!(scene.cursor_image().map(|i| i.nominal), Some(48));
    let r = scene.cursor_rect(20, 20);
    assert!(r.x * 2 <= 40 - 21 && r.y * 2 <= 40 - 3 && r.right() * 2 >= 40 - 21 + 48, "{r:?}");
    let mut fb = MemoryFramebuffer::new(80, 80);
    scene.render(&mut fb);
    // Half-transparent blue (premultiplied 0x80) over the background.
    let px = fb.pixel(19, 37).unwrap();
    assert_eq!(px & 0xff, (0x80 + ((BG & 0xff) * 127 + 127) / 255).min(255), "{px:06x}");
    assert_eq!(fb.pixel(18, 37), Some(BG), "left of the picture");
    // The busy arrow: frame by phase.
    scene.set_cursor_look(CursorLook::Busy(0));
    scene.render(&mut fb);
    assert_eq!(fb.pixel(40, 40), Some(0x111111));
    scene.set_cursor_look(CursorLook::Busy(BUSY_PHASES - 1));
    scene.render(&mut fb);
    assert_eq!(fb.pixel(40, 40), Some(0x222222));
    // No picture for the I-beam: Poly's own, as before.
    scene.set_cursor_look(CursorLook::Named(NamedCursor::Text));
    assert_eq!(scene.cursor_image(), None);
    assert_eq!(scene.cursor_rect(20, 20).width, NamedCursor::Text.size().0);
    // Without the theme, Poly's arrow again.
    scene.set_cursor_look(CursorLook::Arrow);
    scene.set_cursor_theme(None);
    assert_eq!(scene.cursor_rect(20, 20), Rect::new(20, 20, CURSOR_SIZE.0, CURSOR_SIZE.1));
}

/// The picture behind a window: what is under it, without it, kept up to
/// date with damage as things below it change, and left alone by changes
/// elsewhere (ADR 0116; Liquid Glass samples it later).
#[test]
fn backdrops_hold_what_is_behind_a_window() {
    let mut scene = Scene::new(20, 10, 1);
    let below = window(&mut scene, 0, 0, 8, 8, 1, 0xffff_0000, false);
    let far = window(&mut scene, 14, 0, 4, 4, 1, 0xff00_00ff, false);
    let glass = window(&mut scene, 4, 2, 6, 6, 1, 0x8000_0000, false);
    scene.set_backdrop(glass, true);
    let mut fb = MemoryFramebuffer::new(20, 10);
    scene.render(&mut fb);
    let b = scene.backdrop(glass).unwrap();
    assert_eq!(b.rect(), Rect::new(4, 2, 6, 6));
    // Red where the window below is, the background beside it; not the
    // half-transparent black of the window itself.
    assert_eq!((b.pixel(5, 3), b.pixel(9, 3)), (Some(0xff0000), Some(BG)));
    assert_ne!(fb.pixel(5, 3), Some(0xff0000), "the screen shows the glass over it");
    assert_eq!(scene.take_backdrop_damage(glass), [Rect::new(4, 2, 6, 6)]);
    // A change far away: no backdrop damage.
    scene.content_mut(far).unwrap().pixels.fill(0xff00_ff00);
    scene.damage_content(far, Rect::new(0, 0, 4, 4));
    scene.render(&mut fb);
    assert!(scene.take_backdrop_damage(glass).is_empty());
    // A change below: that part is drawn again.
    scene.content_mut(below).unwrap().pixels.fill(0xff00_ff00);
    scene.damage_content(below, Rect::new(5, 3, 2, 2));
    scene.render(&mut fb);
    assert_eq!(scene.take_backdrop_damage(glass), [Rect::new(5, 3, 2, 2)]);
    assert_eq!(scene.backdrop(glass).unwrap().pixel(5, 3), Some(0x00ff00));
    // Moving the window takes the picture along.
    scene.set_position(glass, 10, 2);
    scene.render(&mut fb);
    let b = scene.backdrop(glass).unwrap();
    assert_eq!(b.rect(), Rect::new(10, 2, 6, 6));
    assert_eq!((b.pixel(15, 3), b.pixel(10, 9)), (Some(0x00ff00), None));
    // HiDPI: physical pixels.
    let mut scene = Scene::new(20, 20, 2);
    window(&mut scene, 0, 0, 10, 10, 1, 0xffff_0000, false);
    let glass = window(&mut scene, 2, 2, 4, 4, 1, 0x0000_0000, false);
    scene.set_backdrop(glass, true);
    let mut fb = MemoryFramebuffer::new(20, 20);
    scene.render(&mut fb);
    assert_eq!(scene.backdrop(glass).unwrap().rect(), Rect::new(4, 4, 8, 8));
    assert_eq!(scene.backdrop(glass).unwrap().pixel(5, 5), Some(0xff0000));
    scene.set_backdrop(glass, false);
    assert!(scene.backdrop(glass).is_none());
}

#[test]
fn framed_windows_cast_a_soft_shadow_that_is_damaged_with_them() {
    let mut scene = Scene::new(300, 200, 1);
    let id = window(&mut scene, 100, 60, 100, 60, 1, 0xff10_2030, true);
    scene.set_active(id, true);
    let mut fb = MemoryFramebuffer::new(300, 200);
    scene.render(&mut fb);
    let outer = scene.frame_rect(id).unwrap();
    // Below the window the desktop is darker than far away, most just
    // under it, fading out.
    let near = fb.pixel(150, (outer.bottom() + 4) as u32).unwrap() & 0xff;
    let farther = fb.pixel(150, (outer.bottom() + 24) as u32).unwrap() & 0xff;
    let far = fb.pixel(5, 5).unwrap() & 0xff;
    assert!(near < farther && farther <= far, "{near} {farther} {far}");
    assert_eq!(far, BG & 0xff);
    // The window's own pixels are untouched by it.
    assert_eq!(fb.pixel(150, 90), Some(0x10_20_30));
    // Moving the window damages where its shadow was and is.
    scene.set_position(id, 20, 60);
    let shadow = scene.theme().shadow_extent(outer);
    assert!(scene.damage().iter().any(|d| d.right() >= shadow.right() && d.bottom() >= shadow.bottom()));
    scene.render(&mut fb);
    assert_eq!(fb.pixel(260, (outer.bottom() + 4) as u32).map(|p| p & 0xff), Some(BG & 0xff), "the old shadow is gone");
}

#[test]
fn own_frame_shadow_darkens_around_unframed_window_and_damages_with_it() {
    let mut scene = Scene::new(300, 200, 1);
    let id = window(&mut scene, 100, 60, 100, 60, 1, 0xff10_2030, false);
    scene.set_own_frame_shadow(id, 10);
    scene.set_active(id, true);
    let mut fb = MemoryFramebuffer::new(300, 200);
    scene.render(&mut fb);
    let outer = Rect::new(100, 60, 100, 60);
    let near = fb.pixel(150, (outer.bottom() + 4) as u32).unwrap() & 0xff;
    let farther = fb.pixel(150, (outer.bottom() + 24) as u32).unwrap() & 0xff;
    let far = fb.pixel(5, 5).unwrap() & 0xff;
    assert!(near < farther && farther <= far, "{near} {farther} {far}");
    assert_eq!(far, BG & 0xff);
    assert_eq!(fb.pixel(150, 90), Some(0x10_20_30));
    scene.set_position(id, 20, 60);
    scene.render(&mut fb);
    assert_eq!(fb.pixel(150, (outer.bottom() + 4) as u32).map(|p| p & 0xff), Some(BG & 0xff));
}

#[test]
fn shadows_stay_off_the_rows_a_shell_keeps() {
    let mut scene = Scene::new(300, 200, 1);
    scene.set_reserved_top(24);
    let id = window(&mut scene, 50, 50, 100, 60, 1, 0xff10_2030, true);
    scene.set_active(id, true);
    let mut fb = MemoryFramebuffer::new(300, 200);
    scene.render(&mut fb);
    assert!((0..300).all(|x| fb.pixel(x, 23) == Some(BG)), "the reserved rows keep the background");
    assert_ne!(fb.pixel(100, 30), Some(BG), "below them the shadow shows");
}

// ---------------------------------------------------------------------------
// Fractional scales (ADR 0179).

/// A client drawing for a fractional scale: a buffer of scale 1 of the
/// rounded size, shown at the logical size through a viewport.
fn fractional_window(scene: &mut Scene, x: i32, y: i32, lw: i32, lh: i32, pixel: u32, decorated: bool) -> WindowId {
    let s = scene.scale();
    let (bw, bh) = s.buffer_size(lw, lh);
    let id = window(scene, x, y, bw as u32, bh as u32, 1, pixel, decorated);
    scene.set_view(id, View { destination: Some((lw, lh)), ..View::default() });
    id
}

/// How many pixels along row `y` from `x0` are `colour`.
fn run(fb: &MemoryFramebuffer, y: u32, x0: u32, colour: u32) -> u32 {
    (x0..fb.width()).take_while(|&x| fb.pixel(x, y) == Some(colour)).count() as u32
}

#[test]
fn a_frame_keeps_its_border_and_title_bar_wherever_it_is() {
    let mut scene = Scene::new(400, 300, Scale::from_percent(150));
    scene.set_theme(Theme::FLAT);
    let border = Theme::FLAT.border_active;
    let id = fractional_window(&mut scene, 40, 60, 100, 60, 0xff_20_40_60, true);
    scene.set_active(id, true);
    let mut widths = Vec::new();
    for x in 40..46 {
        for y in 60..64 {
            scene.set_position(id, x, y);
            let mut fb = MemoryFramebuffer::new(400, 300);
            scene.render(&mut fb);
            let r = scene.window(id).unwrap().placed(scene.scale());
            let f = r.frame.unwrap();
            // The border: 2 pixels (1 logical pixel at 150 %, rounded), on
            // the left of the content, in the middle of its height.
            let mid = (r.bounds.y + r.bounds.height / 2) as u32;
            let left = (r.bounds.x - f.outer.x) as u32;
            assert_eq!(run(&fb, mid, f.outer.x as u32, border), left, "left border at {x},{y}");
            assert_eq!(left, 2);
            // The content starts right after it, and the title bar is 36 high.
            assert_eq!(fb.pixel(r.bounds.x as u32, mid), Some(0x20_40_60));
            assert_eq!(r.bounds.y - f.title.y, 36);
            widths.push((f.outer.width, f.outer.height));
        }
    }
    // The frame is the content's size plus the same border everywhere.
    assert!(widths.iter().all(|&w| w == widths[0]), "{widths:?}");
    assert_eq!(widths[0], (150 + 4, 90 + 36 + 4));
}

#[test]
fn a_fractional_buffer_is_copied_pixel_for_pixel() {
    // Two halves of different colours: every pixel is one of the two (no
    // blur at the seam) and the seam is where the buffer's is.
    let mut scene = Scene::new(300, 200, Scale::from_percent(150));
    scene.set_theme(Theme::FLAT);
    let id = fractional_window(&mut scene, 11, 7, 101, 51, 0xff_aa_00_00, false);
    let (bw, bh) = scene.scale().buffer_size(101, 51);
    let c = scene.content_mut(id).unwrap();
    for y in 0..bh as usize {
        for x in (bw as usize / 2)..bw as usize {
            c.pixels[y * bw as usize + x] = 0xff_00_00_bb;
        }
    }
    let mut fb = MemoryFramebuffer::new(300, 200);
    scene.render(&mut fb);
    let s = scene.window(id).unwrap().placed(scene.scale()).surface;
    assert_eq!((s.width, s.height), (bw, bh));
    for y in s.y..s.bottom() {
        for x in s.x..s.right() {
            let want = if x - s.x >= bw / 2 { 0x00_00_bb } else { 0xaa_00_00 };
            assert_eq!(fb.pixel(x as u32, y as u32), Some(want), "{x},{y}");
        }
    }
    assert_eq!(fb.pixel(s.right() as u32, s.y as u32), Some(Theme::FLAT.background));
}

#[test]
fn a_whole_scale_buffer_on_a_fractional_output_is_shrunk_smoothly() {
    // A client that knows only whole scales draws at 2 for a 150 % output:
    // a flat colour stays that colour, a seam between two is blended.
    let mut scene = Scene::new(300, 200, Scale::from_percent(150));
    scene.set_theme(Theme::FLAT);
    let id = window(&mut scene, 0, 0, 200, 100, 2, 0xff_80_80_80, false);
    let c = scene.content_mut(id).unwrap();
    for y in 0..100 {
        for x in 100..200 {
            c.pixels[y * 200 + x] = 0xff_ff_ff_ff;
        }
    }
    let mut fb = MemoryFramebuffer::new(300, 200);
    scene.render(&mut fb);
    // The window is 100x50 logical = 150x75 physical.
    assert_eq!(fb.pixel(10, 10), Some(0x80_80_80));
    assert_eq!(fb.pixel(140, 10), Some(0xff_ff_ff));
    let seam = fb.pixel(75, 10).unwrap() & 0xff;
    assert!((0x80..=0xff).contains(&seam));
    assert_eq!(fb.pixel(150, 10), Some(Theme::FLAT.background));
    // Shrinking never leaves the window's edge unpainted.
    assert_ne!(fb.pixel(149, 74), Some(Theme::FLAT.background));
}

#[test]
fn damage_at_a_fraction_redraws_everything_a_move_touches() {
    for percent in [125, 150, 175] {
        let scale = Scale::from_percent(percent);
        let mut scene = Scene::new(500, 400, scale);
        let a = fractional_window(&mut scene, 10, 10, 90, 70, 0xff_30_90_30, true);
        let b = fractional_window(&mut scene, 50, 40, 61, 33, 0xff_90_30_30, true);
        let mut fb = MemoryFramebuffer::new(500, 400);
        scene.render(&mut fb);
        for step in 0..9 {
            scene.set_position(b, 50 + step * 3 + 1, 40 + step * 5 + 1);
            scene.set_position(a, 10 + step, 10 + step * 2);
            scene.render(&mut fb);
            // What was drawn piece by piece is what a fresh scene draws.
            let mut fresh = Scene::new(500, 400, scale);
            let a2 = fractional_window(&mut fresh, 10 + step, 10 + step * 2, 90, 70, 0xff_30_90_30, true);
            let b2 = fractional_window(&mut fresh, 50 + step * 3 + 1, 40 + step * 5 + 1, 61, 33, 0xff_90_30_30, true);
            let _ = (a2, b2);
            let mut whole = MemoryFramebuffer::new(500, 400);
            fresh.render(&mut whole);
            assert_eq!(fb.pixels(), whole.pixels(), "{percent} %, step {step}");
        }
    }
}

#[test]
fn the_cursor_and_pointer_follow_the_same_conversion() {
    let mut scene = Scene::new(300, 200, Scale::from_percent(150));
    scene.set_cursor(Some((10, 10)));
    let mut fb = MemoryFramebuffer::new(300, 200);
    scene.render(&mut fb);
    // The hot spot is the arrow's tip: logical (10, 10) is physical (15, 15).
    assert_eq!(fb.pixel(15, 15), Some(0x000000));
    assert_ne!(fb.pixel(14, 14), Some(0x000000));
    assert_eq!(scene.logical_size(), (200, 133));
}

/// The arrow leaves nothing behind where it was: after it moves over a
/// window, drawing only the damage gives the same picture as drawing
/// everything (the owner's "pixels left behind the cursor", at 200%).
#[test]
fn the_arrow_leaves_no_pixels_behind_when_it_moves() {
    for scale in ["1", "1.25", "1.5", "2", "3"] {
        let s = Scale::parse(scale).unwrap();
        let (w, h) = (80u32, 60u32);
        let (pw, ph) = (s.px(w as i32) as u32, s.px(h as i32) as u32);
        let mut scene = Scene::new(pw, ph, s);
        window(&mut scene, 4, 4, 70, 50, 1, 0xff33_6699, false);
        let mut fb = MemoryFramebuffer::new(pw, ph);
        scene.render(&mut fb);
        for (i, at) in [(10, 10), (13, 11), (30, 25), (31, 40), (5, 5), (60, 44)].into_iter().enumerate() {
            scene.set_cursor(Some(at));
            scene.render(&mut fb);
            let mut full = MemoryFramebuffer::new(pw, ph);
            scene.damage_all();
            scene.render(&mut full);
            for y in 0..ph {
                for x in 0..pw {
                    assert_eq!(fb.pixel(x, y), full.pixel(x, y), "scale {scale}, move {i} to {at:?}: pixel ({x}, {y})");
                }
            }
        }
    }
}

/// A scale-1 buffer at 200% (a Windows app's window): every buffer pixel is
/// a 2x2 block, opaque rows and half-transparent rows alike, as blending
/// each output pixel on its own gives.
#[test]
fn a_scale_one_buffer_doubles_at_two_hundred_percent() {
    let mut scene = Scene::new(40, 30, 2);
    let below = window(&mut scene, 0, 0, 20, 15, 1, 0xff00_8000, false);
    let id = window(&mut scene, 2, 3, 6, 4, 1, 0xff11_2233, false);
    {
        let c = scene.content_mut(id).unwrap();
        for (i, p) in c.pixels.iter_mut().enumerate() {
            let (x, y) = (i % 6, i / 6);
            *p = if y == 2 { 0x8040_0000 } else { 0xff00_0000 | ((x as u32 * 16) << 8) | y as u32 };
        }
    }
    let _ = below;
    let mut fb = MemoryFramebuffer::new(40, 30);
    scene.render(&mut fb);
    for py in 6..14u32 {
        for px in 4..16u32 {
            let (x, y) = ((px - 4) / 2, (py - 6) / 2);
            let src = if y == 2 { 0x8040_0000 } else { 0xff00_0000 | ((x * 16) << 8) | y };
            let want = over(src, 0xff00_8000) & 0x00ff_ffff;
            assert_eq!(fb.pixel(px, py), Some(want), "({px}, {py})");
        }
    }
}

/// A Windows window's buffer enlarged to 200 % smoothly (ADR 0219): each output pixel is the
/// bilinear mix of the four buffer pixels around its centre (three quarters towards the nearest,
/// edges repeated), to within rounding; not 2x2 blocks.
#[test]
fn a_smooth_buffer_at_two_hundred_percent_is_bilinear() {
    let (bw, bh) = (7usize, 5usize);
    let mut scene = Scene::new(40, 30, 2);
    let id = window(&mut scene, 3, 2, bw as u32, bh as u32, 1, 0, false);
    scene.set_smooth(id, true);
    let px = |x: usize, y: usize| -> u32 {
        0xff00_0000
            | (((x as u32 * 37) & 0xff) << 16)
            | (((y as u32 * 61) & 0xff) << 8)
            | (((x * y) as u32 * 13) & 0xff)
    };
    for y in 0..bh {
        for x in 0..bw {
            scene.content_mut(id).unwrap().pixels[y * bw + x] = px(x, y);
        }
    }
    let mut fb = MemoryFramebuffer::new(40, 30);
    scene.render(&mut fb);
    let ch = |v: u32, s: u32| f64::from((v >> s) & 0xff);
    for oy in 0..2 * bh {
        for ox in 0..2 * bw {
            // The output pixel's centre in buffer pixels, less half a pixel.
            let fx = (ox as f64 + 0.5) / 2.0 - 0.5;
            let fy = (oy as f64 + 0.5) / 2.0 - 0.5;
            let (x0, y0) = (fx.floor(), fy.floor());
            let (wx, wy) = (fx - x0, fy - y0);
            let at =
                |x: f64, y: f64| px(x.clamp(0.0, bw as f64 - 1.0) as usize, y.clamp(0.0, bh as f64 - 1.0) as usize);
            let got = fb.pixel(6 + ox as u32, 4 + oy as u32).unwrap();
            for s in [0, 8, 16] {
                let want = ch(at(x0, y0), s) * (1.0 - wx) * (1.0 - wy)
                    + ch(at(x0 + 1.0, y0), s) * wx * (1.0 - wy)
                    + ch(at(x0, y0 + 1.0), s) * (1.0 - wx) * wy
                    + ch(at(x0 + 1.0, y0 + 1.0), s) * wx * wy;
                assert!((ch(got, s) - want).abs() <= 1.5, "({ox}, {oy}) channel {s}: {} vs {want}", ch(got, s));
            }
        }
    }
    // Not blocks: two output pixels of one buffer pixel differ where the picture changes.
    assert_ne!(fb.pixel(6 + 4, 4 + 4), fb.pixel(6 + 5, 4 + 4));
}

/// ADR 0232: where a window whose content is known to be opaque covers the damage, nothing below
/// it is drawn. Shown here with a content that claims to be opaque but is not: its transparent
/// pixels then show what the framebuffer held, not the background or the window below.
#[test]
fn an_opaque_window_hides_what_is_below_it() {
    let mut scene = Scene::new(20, 10, 1);
    window(&mut scene, 0, 0, 20, 10, 1, 0xffff_0000, false);
    let top = window(&mut scene, 2, 2, 6, 6, 1, 0x0000_0000, false);
    let mut fb = MemoryFramebuffer::new(20, 10);
    scene.render(&mut fb);
    assert_eq!(fb.pixel(4, 4), Some(0xff0000), "not opaque: the window below shows through");
    // Paint a mark under the top window, then damage only inside it.
    for y in 2..8 {
        fb.row_mut(y)[2..8].fill(0x00_1234);
    }
    scene.set_opaque(top, true);
    scene.damage_physical(Rect::new(3, 3, 2, 2));
    scene.render(&mut fb);
    let p = fb.pixel(3, 3).unwrap() & 0xff_ffff;
    assert_eq!(p, 0x00_1234, "below was not drawn");
    // Damage reaching past it draws below as usual.
    scene.damage_physical(Rect::new(0, 0, 20, 10));
    scene.render(&mut fb);
    assert_eq!(fb.pixel(3, 3).unwrap() & 0xff_ffff, 0xff0000);
}

/// A client drawing for a 2x output through a viewport (a buffer of scale 1 twice its
/// destination, Chromium on Wayland) is drawn pixel for pixel, and, opaque, hides what is below.
#[test]
fn a_viewport_at_the_outputs_scale_is_drawn_pixel_for_pixel() {
    let s = Scale::from_int(2);
    let hidpi = View { destination: Some((3, 2)), ..View::default() };
    let mut c =
        Content { width: 6, height: 4, scale: 1, pixels: alloc::vec![0; 24], view: hidpi, smooth: false, opaque: true };
    assert!(super::render::pixel_for_pixel(&c, Rect::new(0, 0, 6, 4), s));
    // Not when the destination is not the buffer in output pixels, a source crops, or it turns.
    assert!(!super::render::pixel_for_pixel(&c, Rect::new(0, 0, 4, 2), s));
    c.view.transform = 1;
    assert!(!super::render::pixel_for_pixel(&c, Rect::new(0, 0, 6, 4), s));
    c.view = View { source: Some((0, 0, 256 * 3, 256 * 2)), destination: Some((3, 2)), ..View::default() };
    assert!(!super::render::pixel_for_pixel(&c, Rect::new(0, 0, 6, 4), s));

    // Drawn: every buffer pixel at its own output pixel; the red window below is not drawn under it.
    let mut scene = Scene::new(8, 6, 2);
    window(&mut scene, 0, 0, 4, 3, 1, 0xffff_0000, false);
    let top = scene.add_window(2, false);
    let mut pixels = alloc::vec![0xff00_ff00; 24];
    pixels[0] = 0xff00_00ff;
    pixels[23] = 0xffff_ffff;
    scene.set_content(top, Content { width: 6, height: 4, scale: 1, pixels, view: hidpi, smooth: false, opaque: true });
    let mut fb = MemoryFramebuffer::new(8, 6);
    scene.render(&mut fb);
    assert_eq!(fb.pixel(0, 0).map(|p| p & 0xff_ffff), Some(0x00_00ff));
    assert_eq!(fb.pixel(1, 0).map(|p| p & 0xff_ffff), Some(0x00_ff00));
    assert_eq!(fb.pixel(5, 3).map(|p| p & 0xff_ffff), Some(0xff_ffff));
    assert_eq!(fb.pixel(6, 0).map(|p| p & 0xff_ffff), Some(0xff_0000), "the window below shows beside it");
}
