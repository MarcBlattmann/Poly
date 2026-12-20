//! Host unit tests for `poly_appkit::window_server`: wire protocol framing,
//! coordinate conversion, pixel backing-store conversion/damage, input
//! translation to `NSEvent`, and full `NSWindow` ↔ compositor lifecycle.

use poly_appkit::application::{ActivationPolicy, Application};
use poly_appkit::carbon::key_code as mac_key;
use poly_appkit::event::{EVENT_MASK_ANY, EventType, modifier_flags};
use poly_appkit::geometry::{Point, Rect, Size};
use poly_appkit::screen::Screen;
use poly_appkit::view::ViewTree;
use poly_appkit::window::{BackingStoreType, Window, WindowEvent, WindowId, WindowStyleMask};
use poly_appkit::window_server::{
    BackingStore, BridgeNotification, DamageRect, FromCompositor, PixelFormat, Record, ShmOffer, SourcePixelLayout,
    Stream, ToCompositor, Transport, VERSION, WindowServerBridge, WireError, WsCursor, appkit_content_to_poly_geometry,
    appkit_dirty_rect_to_backing, encode_all, evdev_btn, evdev_key, poly_point_to_appkit_window,
    window_uses_poly_frame,
};
use std::collections::BTreeMap;

struct MemTransport {
    sent: Vec<u8>,
    shm: BTreeMap<u32, Vec<u8>>,
    attach_count: usize,
    incoming: Vec<u8>,
}

impl MemTransport {
    fn new() -> Self {
        Self { sent: Vec::new(), shm: BTreeMap::new(), attach_count: 0, incoming: Vec::new() }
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

    fn push_incoming(&mut self, records: &[FromCompositor]) {
        self.incoming.extend_from_slice(&encode_all(records));
    }
}

impl Transport for MemTransport {
    fn send(&mut self, bytes: &[u8], shm: Option<ShmOffer<'_>>) -> bool {
        self.sent.extend_from_slice(bytes);
        if let Some(offer) = shm {
            self.shm.insert(offer.buffer, offer.bytes.to_vec());
            self.attach_count += 1;
        }
        true
    }

    fn recv(&mut self, out: &mut Vec<u8>) -> usize {
        let n = self.incoming.len();
        out.append(&mut self.incoming);
        n
    }
}

#[test]
fn wire_round_trip_streaming_and_unknown_kind_skip() {
    let to_records = vec![
        ToCompositor::Hello { version: VERSION, pid: 42 },
        ToCompositor::CreateSurface {
            surface: 1,
            style_mask: WindowStyleMask::TITLED | WindowStyleMask::CLOSABLE,
            scale: 2,
            framed: true,
        },
        ToCompositor::SetGeometry { surface: 1, x: -10, y: 24, width: 800, height: 600 },
        ToCompositor::SetTitle { surface: 1, title: "Poly — Grüße".into() },
        ToCompositor::SetVisible { surface: 1, visible: true },
        ToCompositor::AttachBuffer {
            surface: 1,
            buffer: 7,
            width: 1600,
            height: 1200,
            stride: 6400,
            format: PixelFormat::Bgra8888,
            shm_len: 1600 * 1200 * 4,
        },
        ToCompositor::CommitDamage { surface: 1, buffer: 7, x: 5, y: 6, width: 100, height: 50 },
        ToCompositor::SetCursor { surface: 1, cursor: WsCursor::IBeam },
        ToCompositor::SetMenuBar { surface: 1, titles: vec!["Chrome".into(), "File".into(), "Edit".into()] },
        ToCompositor::DestroySurface { surface: 1 },
    ];
    let wire = encode_all(&to_records);
    // Feed byte-by-byte to exercise streaming reassembly.
    let mut s = Stream::<ToCompositor>::new();
    let mut decoded = Vec::new();
    for b in &wire {
        s.push(core::slice::from_ref(b));
        while let Some(res) = s.next_record() {
            decoded.push(res.unwrap());
        }
    }
    assert_eq!(decoded, to_records);
    assert!(s.is_empty());

    let from_records = vec![
        FromCompositor::Welcome { version: VERSION, width: 1280, height: 800, scale: 2 },
        FromCompositor::PointerMotion { surface: 1, x: 10, y: 20, time_ms: 100 },
        FromCompositor::PointerButton {
            surface: 1,
            x: 10,
            y: 20,
            button: evdev_btn::LEFT,
            pressed: true,
            time_ms: 101,
        },
        FromCompositor::PointerLeave { surface: 1, x: 100, y: -5, time_ms: 102 },
        FromCompositor::Scroll { surface: 1, horizontal: 3, vertical: -15, time_ms: 103 },
        FromCompositor::Key { surface: 1, evdev_code: evdev_key::A, pressed: true, time_ms: 104 },
        FromCompositor::Focus { surface: 1, focused: true },
        FromCompositor::CloseRequested { surface: 1 },
        FromCompositor::Resize { surface: 1, width: 640, height: 480 },
        FromCompositor::BufferReleased { buffer: 7 },
    ];
    let mut fs = Stream::<FromCompositor>::new();
    fs.push(&encode_all(&from_records));
    // Append an unknown future record (kind 0x7FFF, length 8) followed by a valid record.
    fs.push(&[0xFF, 0x7F, 0x08, 0x00, 1, 2, 3, 4]);
    let mut tail = Vec::new();
    FromCompositor::BufferReleased { buffer: 99 }.encode(&mut tail);
    fs.push(&tail);

    for expected in &from_records {
        assert_eq!(fs.next_record(), Some(Ok(expected.clone())));
    }
    assert_eq!(fs.next_record(), Some(Err(WireError::UnknownKind(0x7FFF))));
    assert_eq!(fs.next_record(), Some(Ok(FromCompositor::BufferReleased { buffer: 99 })));
    assert_eq!(fs.next_record(), None);

    // Invalid header length (< 4).
    let mut bad = Stream::<ToCompositor>::new();
    bad.push(&[0x01, 0x00, 0x02, 0x00]);
    assert_eq!(bad.next_record(), Some(Err(WireError::BadLength)));
}

#[test]
fn coordinate_conversion_matches_appkit_and_poly_origins() {
    let screen = Screen {
        frame: Rect::new(0.0, 0.0, 1440.0, 900.0),
        visible_frame: Rect::new(0.0, 0.0, 1440.0, 876.0),
        backing_scale_factor: 2.0,
        ..Screen::main_default()
    };
    let titled = WindowStyleMask::new(WindowStyleMask::TITLED | WindowStyleMask::CLOSABLE);
    assert!(window_uses_poly_frame(titled));
    assert!(!window_uses_poly_frame(WindowStyleMask::new(WindowStyleMask::BORDERLESS)));
    assert!(!window_uses_poly_frame(WindowStyleMask::new(
        WindowStyleMask::TITLED | WindowStyleMask::FULL_SIZE_CONTENT_VIEW
    )));

    // Content rect (100, 200, 400, 300) → max_y = 500 → Poly top_y = 900 - 500 = 400.
    let w = Window::new(
        WindowId(1),
        Rect::new(100.0, 200.0, 400.0, 300.0),
        titled,
        BackingStoreType::Buffered,
        false,
        screen,
    );
    assert_eq!(appkit_content_to_poly_geometry(&w, 900.0), (100, 400, 400, 300));
    assert_eq!(poly_point_to_appkit_window(25, 40, 300.0), Point::new(25.0, 260.0));

    // AppKit dirty rect (10, 0, 50, 20) inside 300pt content at 2x → top-down y=(280..300)pt → (560..600)px.
    let dmg = appkit_dirty_rect_to_backing(Rect::new(10.0, 0.0, 50.0, 20.0), 300.0, 2.0, 800, 600);
    assert_eq!(dmg, DamageRect::new(20, 560, 100, 40));
}

#[test]
fn backing_store_converts_cg_and_iosurface_pixel_layouts() {
    let mut dst = BackingStore::new(2, 1, PixelFormat::Bgra8888).unwrap();
    // RGBA8888 premul: R=0xAA, G=0xBB, B=0xCC, A=0x80 and opaque pixel.
    let rgba = [0xAA, 0xBB, 0xCC, 0x80, 0x11, 0x22, 0x33, 0xFF];
    let d = dst.blit_from(&rgba, 8, 2, 1, SourcePixelLayout::Rgba8888Premul, DamageRect::full(2, 1));
    assert_eq!(d, DamageRect::full(2, 1));
    assert_eq!(dst.pixel(0, 0), Some(0x80AA_BBCC));
    assert_eq!(dst.pixel(1, 0), Some(0xFF11_2233));

    // ARGB8888 big-endian opaque.
    let argb = [0x00, 0x10, 0x20, 0x30, 0x00, 0x40, 0x50, 0x60];
    let mut opaque = BackingStore::new(2, 1, PixelFormat::Bgrx8888).unwrap();
    opaque.blit_from(&argb, 8, 2, 1, SourcePixelLayout::Argb8888Opaque, DamageRect::full(2, 1));
    assert_eq!(opaque.pixel(0, 0), Some(0xFF10_2030));
    assert_eq!(opaque.pixel(1, 0), Some(0xFF40_5060));

    // BGRA8888 (IOSurface) with clipped damage rect.
    let bgra = [0x33, 0x22, 0x11, 0xFF, 0x66, 0x55, 0x44, 0x80];
    let mut iso = BackingStore::new(2, 1, PixelFormat::Bgra8888).unwrap();
    let dmg = iso.blit_from(&bgra, 8, 2, 1, SourcePixelLayout::Bgra8888Premul, DamageRect::new(1, 0, 5, 5));
    assert_eq!(dmg, DamageRect::new(1, 0, 1, 1));
    assert_eq!(iso.pixel(0, 0), Some(0x0000_0000));
    assert_eq!(iso.pixel(1, 0), Some(0x8044_5566));

    // Invalid dimensions rejected cleanly.
    assert!(BackingStore::new(0, 10, PixelFormat::Bgrx8888).is_none());
    assert!(BackingStore::new(100_000, 1, PixelFormat::Bgrx8888).is_none());
}

#[test]
fn input_events_translate_to_nsevents_with_modifiers_drag_and_scroll() {
    let mut app = Application::new();
    app.set_activation_policy(ActivationPolicy::Regular as i64);
    let mut bridge = WindowServerBridge::new();
    let mut transport = MemTransport::new();
    let mut windows = BTreeMap::new();

    let screen = Screen {
        frame: Rect::new(0.0, 0.0, 800.0, 600.0),
        visible_frame: Rect::new(0.0, 0.0, 800.0, 576.0),
        backing_scale_factor: 1.0,
        ..Screen::main_default()
    };
    let w = Window::new(
        WindowId(1),
        Rect::new(0.0, 0.0, 300.0, 200.0),
        WindowStyleMask::new(WindowStyleMask::TITLED | WindowStyleMask::CLOSABLE),
        BackingStoreType::Buffered,
        false,
        screen,
    );
    let sid = bridge.create_window(&w, &mut transport);
    windows.insert(w.id, w);
    let _ = transport.drain_sent();

    transport.push_incoming(&[
        FromCompositor::Focus { surface: sid, focused: true },
        FromCompositor::PointerMotion { surface: sid, x: 10, y: 20, time_ms: 100 },
        FromCompositor::PointerButton {
            surface: sid,
            x: 10,
            y: 20,
            button: evdev_btn::LEFT,
            pressed: true,
            time_ms: 200,
        },
        FromCompositor::PointerMotion { surface: sid, x: 40, y: 50, time_ms: 300 },
        FromCompositor::PointerButton {
            surface: sid,
            x: 40,
            y: 50,
            button: evdev_btn::LEFT,
            pressed: false,
            time_ms: 400,
        },
        FromCompositor::PointerButton {
            surface: sid,
            x: 40,
            y: 50,
            button: evdev_btn::RIGHT,
            pressed: true,
            time_ms: 450,
        },
        FromCompositor::Scroll { surface: sid, horizontal: 2, vertical: -15, time_ms: 500 },
        FromCompositor::Key { surface: sid, evdev_code: evdev_key::LEFTMETA, pressed: true, time_ms: 600 },
        FromCompositor::Key { surface: sid, evdev_code: evdev_key::LEFTSHIFT, pressed: true, time_ms: 610 },
        FromCompositor::Key { surface: sid, evdev_code: evdev_key::A, pressed: true, time_ms: 620 },
        FromCompositor::Key { surface: sid, evdev_code: evdev_key::A, pressed: false, time_ms: 630 },
        FromCompositor::Key { surface: sid, evdev_code: evdev_key::ENTER, pressed: true, time_ms: 640 },
        FromCompositor::PointerLeave { surface: sid, x: 320, y: 10, time_ms: 700 },
        FromCompositor::Focus { surface: sid, focused: false },
    ]);

    let notes = bridge.poll_events(&mut app, &mut windows, &mut transport);
    assert_eq!(
        notes,
        vec![
            BridgeNotification::FocusChanged { window: WindowId(1), focused: true },
            BridgeNotification::FocusChanged { window: WindowId(1), focused: false },
        ]
    );
    let win = windows.get(&WindowId(1)).unwrap();
    assert_eq!(
        win.events,
        vec![
            WindowEvent::DidBecomeKey,
            WindowEvent::DidBecomeMain,
            WindowEvent::DidResignKey,
            WindowEvent::DidResignMain,
        ]
    );

    let mut events = Vec::new();
    while let Some(ev) = app.next_event_matching_mask(EVENT_MASK_ANY, true) {
        events.push(ev);
    }
    assert_eq!(events[0].event_type, EventType::MouseMoved);
    assert_eq!(events[0].location, Point::new(10.0, 180.0));
    assert_eq!(events[1].event_type, EventType::LeftMouseDown);
    assert_eq!(events[2].event_type, EventType::LeftMouseDragged);
    assert_eq!(events[2].location, Point::new(40.0, 150.0));
    assert_eq!(events[3].event_type, EventType::LeftMouseUp);
    assert_eq!(events[4].event_type, EventType::RightMouseDown);
    assert_eq!(events[5].event_type, EventType::ScrollWheel);
    assert_eq!((events[5].data1, events[5].data2), (-15, 2));
    assert_eq!(events[6].event_type, EventType::FlagsChanged);
    assert_ne!(events[6].modifier_flags & modifier_flags::COMMAND, 0);
    assert_eq!(events[7].event_type, EventType::FlagsChanged);
    assert_ne!(events[7].modifier_flags & (modifier_flags::COMMAND | modifier_flags::SHIFT), 0);
    assert_eq!(events[8].event_type, EventType::KeyDown);
    assert_eq!(events[8].key_code, mac_key::ANSI_A);
    assert_eq!(events[8].characters, "A");
    assert_eq!(events[9].event_type, EventType::KeyUp);
    assert_eq!(events[10].event_type, EventType::KeyDown);
    assert_eq!(events[10].key_code, mac_key::RETURN);
    assert_eq!(events[10].characters, "\r");
    assert_eq!(events[11].event_type, EventType::MouseExited);
}

#[test]
fn resize_close_and_non_closable_veto_behave_cleanly() {
    let mut app = Application::new();
    app.set_activation_policy(ActivationPolicy::Regular as i64);
    let mut bridge = WindowServerBridge::new();
    let mut transport = MemTransport::new();
    let mut windows = BTreeMap::new();
    let mut views = ViewTree::new();

    let screen = Screen {
        frame: Rect::new(0.0, 0.0, 1000.0, 800.0),
        visible_frame: Rect::new(0.0, 0.0, 1000.0, 776.0),
        backing_scale_factor: 1.0,
        ..Screen::main_default()
    };
    let mut non_closable = Window::new(
        WindowId(1),
        Rect::new(10.0, 10.0, 100.0, 80.0),
        WindowStyleMask::new(WindowStyleMask::TITLED),
        BackingStoreType::Buffered,
        false,
        screen.clone(),
    );
    non_closable.order_front();
    let s1 = bridge.create_window(&non_closable, &mut transport);
    windows.insert(non_closable.id, non_closable);

    let mut closable = Window::new(
        WindowId(2),
        Rect::new(20.0, 20.0, 120.0, 90.0),
        WindowStyleMask::new(WindowStyleMask::TITLED | WindowStyleMask::CLOSABLE),
        BackingStoreType::Buffered,
        false,
        screen,
    );
    let root = views.create_view(Rect::new(0.0, 0.0, 120.0, 90.0));
    closable.content_view_id = Some(root.0);
    closable.make_key_and_order_front(app.activation_policy);
    let s2 = bridge.create_window(&closable, &mut transport);
    windows.insert(closable.id, closable);
    let _ = transport.drain_sent();

    let backing = BackingStore::new(120, 90, PixelFormat::Bgrx8888).unwrap();
    views.get_mut(root).unwrap().set_needs_display_in_rect(Rect::new(5.0, 5.0, 10.0, 10.0));
    assert_eq!(
        bridge.display_if_needed(windows.get(&WindowId(2)).unwrap(), &mut views, root, &backing, &mut transport),
        Some(DamageRect::new(5, 75, 10, 10))
    );
    let sent = transport.drain_sent();
    assert!(matches!(sent[0], ToCompositor::AttachBuffer { surface, .. } if surface == s2));
    assert!(matches!(sent[1], ToCompositor::CommitDamage { surface, .. } if surface == s2));

    transport.push_incoming(&[
        FromCompositor::Resize { surface: s2, width: 200, height: 150 },
        FromCompositor::CloseRequested { surface: s1 },
        FromCompositor::CloseRequested { surface: s2 },
    ]);
    let notes = bridge.poll_events(&mut app, &mut windows, &mut transport);
    assert_eq!(
        notes,
        vec![
            BridgeNotification::Resized { window: WindowId(2), content_size: Size::new(200.0, 150.0) },
            BridgeNotification::CloseVetoed { window: WindowId(1) },
            BridgeNotification::Closed { window: WindowId(2) },
        ]
    );
    assert!(windows.get(&WindowId(1)).unwrap().visible);
    assert!(!windows.get(&WindowId(2)).unwrap().visible);
    assert_eq!(transport.drain_sent(), vec![ToCompositor::DestroySurface { surface: s2 }]);

    // Closing an already-closed window sends nothing extra.
    bridge.close_window(WindowId(2), &mut transport);
    assert!(transport.drain_sent().is_empty());
}
