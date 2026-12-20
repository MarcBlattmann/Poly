//! Host unit tests for layer-backed `NSWindow` / `NSView` / `NSMenu` / control
//! frame rendering through `poly_cg::ca_layer::LayerTree` and `poly_ct`.

use poly_appkit::color::Color;
use poly_appkit::event::{Menu, MenuItem};
use poly_appkit::geometry::{Point, Rect, Size};
use poly_appkit::render::{
    ControlKind, IN_WINDOW_MENU_BAR_HEIGHT, WindowRenderScene, menu_bar_titles, render_window_frame,
};
use poly_appkit::screen::Screen;
use poly_appkit::view::{BoxView, Button, ControlStateValue, ScrollView, TextField, ViewTree};
use poly_appkit::window::{BackingStoreType, Window, WindowId, WindowStyleMask};
use poly_appkit::window_server::{ShmOffer, Stream, ToCompositor, Transport, WindowServerBridge};
use poly_ct::CtFont;
use std::collections::BTreeMap;

struct MemTransport {
    sent: Vec<u8>,
    shm: BTreeMap<u32, Vec<u8>>,
}

impl MemTransport {
    fn new() -> Self {
        Self { sent: Vec::new(), shm: BTreeMap::new() }
    }

    fn drain_sent(&mut self) -> Vec<ToCompositor> {
        let mut s = Stream::<ToCompositor>::new();
        s.push(&core::mem::take(&mut self.sent));
        let mut out = Vec::new();
        while let Some(res) = s.next_record() {
            out.push(res.expect("valid ToCompositor record"));
        }
        out
    }
}

impl Transport for MemTransport {
    fn send(&mut self, bytes: &[u8], shm: Option<ShmOffer<'_>>) -> bool {
        self.sent.extend_from_slice(bytes);
        if let Some(offer) = shm {
            self.shm.insert(offer.buffer, offer.bytes.to_vec());
        }
        true
    }

    fn recv(&mut self, _out: &mut Vec<u8>) -> usize {
        0
    }
}

fn minimal_sfnt_with_outline() -> Vec<u8> {
    let mut tables: Vec<(&[u8; 4], Vec<u8>)> = Vec::new();

    let mut head = vec![0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    head[40..42].copy_from_slice(&600i16.to_be_bytes());
    head[42..44].copy_from_slice(&800i16.to_be_bytes());
    tables.push((b"head", head));

    let mut hhea = vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
    hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
    hhea[8..10].copy_from_slice(&100i16.to_be_bytes());
    hhea[34..36].copy_from_slice(&2u16.to_be_bytes());
    tables.push((b"hhea", hhea));

    let mut maxp = vec![0u8; 32];
    maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    maxp[4..6].copy_from_slice(&2u16.to_be_bytes());
    tables.push((b"maxp", maxp));

    let mut hmtx = Vec::new();
    for (adv, lsb) in [(500u16, 0i16), (600, 100)] {
        hmtx.extend_from_slice(&adv.to_be_bytes());
        hmtx.extend_from_slice(&lsb.to_be_bytes());
    }
    tables.push((b"hmtx", hmtx));

    let mut cmap = vec![0u8; 4 + 8 + 262];
    cmap[2..4].copy_from_slice(&1u16.to_be_bytes());
    cmap[4..6].copy_from_slice(&3u16.to_be_bytes());
    cmap[6..8].copy_from_slice(&1u16.to_be_bytes());
    cmap[8..12].copy_from_slice(&12u32.to_be_bytes());
    cmap[14..16].copy_from_slice(&262u16.to_be_bytes());
    for ch in b'A'..=b'Z' {
        cmap[18 + usize::from(ch)] = 1;
    }
    for ch in b'a'..=b'z' {
        cmap[18 + usize::from(ch)] = 1;
    }
    tables.push((b"cmap", cmap));

    let mut g1 = Vec::new();
    g1.extend_from_slice(&1i16.to_be_bytes());
    g1.extend_from_slice(&100i16.to_be_bytes());
    g1.extend_from_slice(&0i16.to_be_bytes());
    g1.extend_from_slice(&500i16.to_be_bytes());
    g1.extend_from_slice(&700i16.to_be_bytes());
    g1.extend_from_slice(&3u16.to_be_bytes());
    g1.extend_from_slice(&0u16.to_be_bytes());
    g1.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]);
    for dx in [100i16, 0, 400, 0] {
        g1.extend_from_slice(&dx.to_be_bytes());
    }
    for dy in [0i16, 700, 0, -700] {
        g1.extend_from_slice(&dy.to_be_bytes());
    }
    if g1.len() % 2 != 0 {
        g1.push(0);
    }

    let mut loca = Vec::new();
    loca.extend_from_slice(&0u16.to_be_bytes());
    loca.extend_from_slice(&0u16.to_be_bytes());
    loca.extend_from_slice(&((g1.len() / 2) as u16).to_be_bytes());
    tables.push((b"loca", loca));
    tables.push((b"glyf", g1));

    tables.sort_by_key(|(tag, _)| u32::from_be_bytes(**tag));
    let n = tables.len();
    let mut out = vec![0u8; 12 + n * 16];
    out[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    out[4..6].copy_from_slice(&(n as u16).to_be_bytes());
    for (i, (tag, body)) in tables.iter().enumerate() {
        let off = out.len();
        let rec = 12 + i * 16;
        out[rec..rec + 4].copy_from_slice(*tag);
        out[rec + 8..rec + 12].copy_from_slice(&(off as u32).to_be_bytes());
        out[rec + 12..rec + 16].copy_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(body);
    }
    out
}

fn make_window(scale: f64, width: f64, height: f64) -> Window {
    let screen = Screen {
        frame: Rect::new(0.0, 0.0, 1280.0, 800.0),
        visible_frame: Rect::new(0.0, 0.0, 1280.0, 776.0),
        backing_scale_factor: scale,
        ..Screen::main_default()
    };
    Window::new(
        WindowId(1),
        Rect::new(40.0, 100.0, width, height),
        WindowStyleMask::new(WindowStyleMask::TITLED | WindowStyleMask::CLOSABLE),
        BackingStoreType::Buffered,
        false,
        screen,
    )
}

#[test]
fn nswindow_with_menu_and_controls_renders_and_commits_bgra8() {
    let mut win = make_window(1.0, 320.0, 200.0);
    win.set_title(Some("Poly Render")).unwrap();

    let mut menu = Menu::new("Main");
    menu.add_item(MenuItem::new("App", None, ""));
    menu.add_item(MenuItem::new("File", None, ""));
    menu.add_item(MenuItem::separator());
    let mut hidden_item = MenuItem::new("Hidden", None, "");
    hidden_item.hidden = true;
    menu.add_item(hidden_item);
    menu.add_item(MenuItem::new("Edit", None, ""));
    assert_eq!(menu_bar_titles(&menu), vec!["App", "File", "Edit"]);

    let mut views = ViewTree::new();
    let root = views.create_view(Rect::new(0.0, 0.0, 320.0, 200.0));
    views.set_wants_layer(root, true);

    let box_v = views.create_view(Rect::new(16.0, 20.0, 288.0, 140.0));
    let btn_v = views.create_view(Rect::new(12.0, 16.0, 100.0, 28.0));
    let chk_v = views.create_view(Rect::new(128.0, 16.0, 120.0, 24.0));
    let tf_v = views.create_view(Rect::new(12.0, 60.0, 220.0, 26.0));
    let sv_v = views.create_view(Rect::new(12.0, 96.0, 260.0, 34.0));
    let hidden_v = views.create_view(Rect::new(0.0, 0.0, 288.0, 140.0));
    views.get_mut(hidden_v).unwrap().hidden = true;
    views.get_mut(hidden_v).unwrap().background_color = Some(Color::RED);

    views.add_subview(root, box_v).unwrap();
    views.add_subview(box_v, btn_v).unwrap();
    views.add_subview(box_v, chk_v).unwrap();
    views.add_subview(box_v, tf_v).unwrap();
    views.add_subview(box_v, sv_v).unwrap();
    views.add_subview(box_v, hidden_v).unwrap();

    let mut bx = BoxView::new(Rect::new(0.0, 0.0, 288.0, 140.0));
    bx.title = "Controls".into();

    let mut btn = Button::new(Rect::new(0.0, 0.0, 100.0, 28.0));
    btn.title = "OK".into();
    btn.highlighted = true;

    let mut chk = Button::checkbox("Enable");
    chk.state = ControlStateValue::On;

    let mut tf = TextField::text_field_with_string("Hello Poly");
    tf.frame = Rect::new(0.0, 0.0, 220.0, 26.0);

    let mut sv = ScrollView::new(Rect::new(0.0, 0.0, 260.0, 34.0));
    sv.document_size = Size::new(260.0, 200.0);
    sv.content_offset = Point::new(0.0, 50.0);

    let controls = [
        (box_v, ControlKind::Box(&bx)),
        (btn_v, ControlKind::Button(&btn)),
        (chk_v, ControlKind::Button(&chk)),
        (tf_v, ControlKind::TextField(&tf)),
        (sv_v, ControlKind::ScrollView(&sv)),
    ];

    let scene = WindowRenderScene::new(&views, Some(root)).with_menu_bar(&menu).with_controls(&controls);

    let mut bridge = WindowServerBridge::new();
    let mut transport = MemTransport::new();
    let surface = bridge.create_window(&win, &mut transport);
    let _ = transport.drain_sent();

    let (buf_id, frame) = bridge.commit_rendered_window(&win, &scene, &mut transport).unwrap();
    assert_eq!((frame.backing.width, frame.backing.height), (320, 200));
    assert!(frame.layer_count >= 7, "expected window + views + menu bar layers, got {}", frame.layer_count);
    assert!(frame.text_pixels_painted > 100, "expected real text pixels, got {}", frame.text_pixels_painted);

    // Top-down menu bar strip must be non-white and contain drawn label pixels.
    let bar_bg = frame.backing.pixel(310, 4).unwrap();
    assert_ne!(bar_bg, 0xFFFF_FFFF, "menu bar strip should tint above window background");
    let mut bar_dark_pixels = 0usize;
    for y in 0..IN_WINDOW_MENU_BAR_HEIGHT as u32 {
        for x in 0..200u32 {
            let px = frame.backing.pixel(x, y).unwrap();
            let r = (px >> 16) & 0xFF;
            if r < 180 {
                bar_dark_pixels += 1;
            }
        }
    }
    assert!(bar_dark_pixels > 20, "expected menu bar text pixels, got {bar_dark_pixels}");

    // Hidden red overlay must NOT be drawn anywhere.
    let red_px = 0xFFFF_0000;
    let has_red = (0..200u32).any(|y| (0..320u32).any(|x| frame.backing.pixel(x, y) == Some(red_px)));
    assert!(!has_red, "hidden NSView must not paint pixels");

    // Highlighted accent button interior at box (16, 20, 288, 140) -> AppKit root y = 20+16..20+44 = 36..64
    // -> top-down y = 200-64..200-36 = 136..164, x = 28..128.
    let btn_px = frame.backing.pixel(32, 150).unwrap();
    let (r, g, b) = ((btn_px >> 16) & 0xFF, (btn_px >> 8) & 0xFF, btn_px & 0xFF);
    assert!(b > 200 && g > 80 && r < 40, "expected accent-blue button pixel, got #{btn_px:08x}");

    // Wire records include SetMenuBar, AttachBuffer, and CommitDamage with matching SHM payload.
    let sent = transport.drain_sent();
    assert_eq!(sent[0], ToCompositor::SetMenuBar { surface, titles: vec!["App".into(), "File".into(), "Edit".into()] });
    assert!(
        matches!(sent[1], ToCompositor::AttachBuffer { surface: s, buffer, .. } if s == surface && buffer == buf_id)
    );
    assert!(
        matches!(sent[2], ToCompositor::CommitDamage { surface: s, buffer, .. } if s == surface && buffer == buf_id)
    );
    assert_eq!(transport.shm.get(&buf_id).unwrap().len(), 320 * 200 * 4);
}

#[test]
fn render_window_frame_supports_real_ctfont_hidpi_and_dark_mode() {
    let win = make_window(2.0, 160.0, 80.0);
    let mut views = ViewTree::new();
    let root = views.create_view(Rect::new(0.0, 0.0, 160.0, 80.0));
    let lbl_v = views.create_view(Rect::new(8.0, 16.0, 144.0, 32.0));
    views.add_subview(root, lbl_v).unwrap();

    let lbl = TextField::label_with_string("Hello");
    let controls = [(lbl_v, ControlKind::TextField(&lbl))];
    let font = CtFont::from_bytes(minimal_sfnt_with_outline(), 13.0).unwrap();

    let scene = WindowRenderScene::new(&views, Some(root)).with_controls(&controls).with_font(&font).with_dark(true);

    let frame = render_window_frame(&win, &scene).unwrap();
    assert_eq!((frame.backing.width, frame.backing.height), (320, 160), "2x HiDPI backing size");
    assert!(frame.text_pixels_painted > 100, "expected real sfnt glyph pixels painted");

    // Dark Aqua window background pixel at corner.
    let bg = frame.backing.pixel(4, 4).unwrap();
    assert_eq!(bg, 0xFF1E_1E1E, "expected dark Aqua window background");
}

#[test]
fn render_window_frame_composites_glass_and_visual_effect_views_over_backdrop() {
    use poly_appkit::render::GlassBackdrop;
    use poly_appkit::view::{GlassEffectStyle, GlassEffectView, VisualEffectMaterial, VisualEffectView};

    let w = 160usize;
    let h = 100usize;
    // Vivid striped backdrop so glass blur, tinting, and rounded masking are unmistakably visible.
    let mut backdrop = vec![0u32; w * h];
    for y in 0..h {
        for x in 0..w {
            backdrop[y * w + x] = if (x / 2) % 2 == 0 {
                u32::from_le_bytes([40, 200, 250, 255]) // warm orange-amber BGRA
            } else {
                u32::from_le_bytes([220, 40, 20, 255]) // deep blue BGRA
            };
        }
    }

    let win = make_window(1.0, w as f64, h as f64);
    let mut views = ViewTree::new();
    let root = views.create_view(Rect::new(0.0, 0.0, w as f64, h as f64));

    let sidebar_v = views.create_view(Rect::new(8.0, 12.0, 60.0, 76.0));
    views.add_subview(root, sidebar_v).unwrap();
    let sidebar = VisualEffectView::new(Rect::new(8.0, 12.0, 60.0, 76.0), VisualEffectMaterial::Sidebar);

    let glass_v = views.create_view(Rect::new(84.0, 12.0, 68.0, 76.0));
    views.add_subview(root, glass_v).unwrap();
    let glass = GlassEffectView::new(Rect::new(84.0, 12.0, 68.0, 76.0), GlassEffectStyle::Clear);

    let label_v = views.create_view(Rect::new(8.0, 24.0, 52.0, 24.0));
    views.add_subview(glass_v, label_v).unwrap();
    let label = TextField::label_with_string("Glass");

    let font = CtFont::from_bytes(minimal_sfnt_with_outline(), 13.0).unwrap();
    let controls = [
        (sidebar_v, ControlKind::VisualEffect(&sidebar)),
        (glass_v, ControlKind::GlassEffect(&glass)),
        (label_v, ControlKind::TextField(&label)),
    ];

    let light_scene = WindowRenderScene::new(&views, Some(root))
        .with_controls(&controls)
        .with_font(&font)
        .with_dark(false)
        .with_backdrop(GlassBackdrop::new(&backdrop, w, h));
    let light_frame = render_window_frame(&win, &light_scene).unwrap();
    assert!(light_frame.text_pixels_painted > 0, "expected label painted on top of glass view");

    let dark_scene = WindowRenderScene::new(&views, Some(root))
        .with_controls(&controls)
        .with_font(&font)
        .with_dark(true)
        .with_backdrop(GlassBackdrop::new(&backdrop, w, h));
    let dark_frame = render_window_frame(&win, &dark_scene).unwrap();

    let luma = |argb: u32| -> f64 {
        let r = ((argb >> 16) & 0xFF) as f64;
        let g = ((argb >> 8) & 0xFF) as f64;
        let b = (argb & 0xFF) as f64;
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };

    // Light sidebar glass must be brighter than dark sidebar glass.
    let light_sidebar = luma(light_frame.backing.pixel(38, 50).unwrap());
    let dark_sidebar = luma(dark_frame.backing.pixel(38, 50).unwrap());
    assert!(
        light_sidebar > dark_sidebar + 40.0,
        "expected light glass brighter than dark glass: light={light_sidebar}, dark={dark_sidebar}"
    );

    // Rounded corner of glass view reveals window background (not glass fill).
    let win_bg_dark = dark_frame.backing.pixel(2, 2).unwrap();
    let glass_corner_dark = dark_frame.backing.pixel(84, 12).unwrap();
    assert_eq!(glass_corner_dark, win_bg_dark, "expected rounded corner masked to window background");

    // Glass interior blends backdrop stripes (not identical to flat window background).
    let glass_center_dark = dark_frame.backing.pixel(118, 50).unwrap();
    assert_ne!(glass_center_dark, win_bg_dark, "expected backdrop sampled through glass view");
}
