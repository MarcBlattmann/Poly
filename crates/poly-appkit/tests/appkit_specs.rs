//! Host unit tests verifying `poly-appkit` against the committed spec sheets
//! in `specs/macos/AppKit.framework/` plus QuartzCore and Carbon basics.

use poly_appkit::appearance::{
    APPEARANCE_NAME_ACCESSIBILITY_AQUA, APPEARANCE_NAME_AQUA, APPEARANCE_NAME_DARK_AQUA, APPEARANCE_NAME_VIBRANT_DARK,
    APPEARANCE_NAME_VIBRANT_LIGHT, AppearanceStore,
};
use poly_appkit::application::{ActivationPolicy, AppEvent, Application};
use poly_appkit::carbon::{NO_ERR, SecureEventInput, carbon_modifiers, key_code};
use poly_appkit::color::{Color, ColorError, ColorSpace, ColorType, SystemColor};
use poly_appkit::event::{
    CursorKind, CursorStack, EVENT_MASK_ANY, Event, EventType, Menu, MenuItem, PASTEBOARD_TYPE_STRING, Pasteboard,
    event_mask_from_type,
};
use poly_appkit::font::{
    FONT_WEIGHT_BOLD, FONT_WEIGHT_LIGHT, Font, LABEL_FONT_SIZE, SMALL_SYSTEM_FONT_SIZE, SYSTEM_FONT_SIZE,
};
use poly_appkit::geometry::{AlignmentOptions, Point, Rect, Size, Transform3D};
use poly_appkit::quartzcore::{CA_FILTER_LINEAR, CA_FILTER_NEAREST, CA_GRAVITY_TOP_LEFT, LayerTree, TransactionStack};
use poly_appkit::screen::{CALIBRATED_RGB_COLOR_SPACE, DeviceDescription, Screen};
use poly_appkit::view::{
    AutoresizingMask, Button, ControlSize, ControlStateValue, LayerContentsRedrawPolicy, LineBreakMode, TextAlignment,
    TextDelegateEvent, TextField, ViewError, ViewTree, bezel_style,
};
use poly_appkit::window::{
    BackingStoreType, ResponderRef, Window, WindowError, WindowEvent, WindowId, WindowOrderingMode, WindowStyleMask,
    WindowTitleVisibility, content_rect_for_frame_rect, frame_rect_for_content_rect,
};

// ---------------------------------------------------------------------------
// NSAppearance (objc:NSAppearance+appearanceNamed:)
// ---------------------------------------------------------------------------

#[test]
fn appearance_singletons_unknowns_and_best_match() {
    let mut store = AppearanceStore::new();
    let aqua1 = store.appearance_named(APPEARANCE_NAME_AQUA);
    let aqua2 = store.appearance_named("NSAppearanceNameAqua");
    assert_eq!(aqua1, aqua2);
    let dark = store.appearance_named(APPEARANCE_NAME_DARK_AQUA);
    assert_ne!(aqua1, dark);
    assert_eq!(
        store.appearance_named(APPEARANCE_NAME_VIBRANT_LIGHT),
        store.appearance_named("NSAppearanceNameVibrantLight")
    );
    assert_eq!(
        store.appearance_named(APPEARANCE_NAME_VIBRANT_DARK),
        store.appearance_named("NSAppearanceNameVibrantDark")
    );
    assert_eq!(
        store.appearance_named(APPEARANCE_NAME_ACCESSIBILITY_AQUA),
        store.appearance_named("NSAppearanceNameAccessibilityAqua")
    );

    let u1 = store.appearance_named("CustomUnknownAppearance");
    let u2 = store.appearance_named("CustomUnknownAppearance");
    assert_ne!(u1, u2);
    assert_eq!(store.get(u1).unwrap().name, "CustomUnknownAppearance");
    assert!(!store.get(u1).unwrap().is_known);
    assert_eq!(store.get(u1).unwrap().best_match(&[APPEARANCE_NAME_AQUA, APPEARANCE_NAME_DARK_AQUA]), None);

    assert_eq!(
        store.get(dark).unwrap().best_match(&[APPEARANCE_NAME_AQUA, APPEARANCE_NAME_DARK_AQUA]),
        Some(APPEARANCE_NAME_DARK_AQUA)
    );
    assert_eq!(
        store.get(aqua1).unwrap().best_match(&[APPEARANCE_NAME_AQUA, APPEARANCE_NAME_DARK_AQUA]),
        Some(APPEARANCE_NAME_AQUA)
    );
    assert_eq!(store.get(aqua1).unwrap().best_match(&[APPEARANCE_NAME_DARK_AQUA]), None);
}

#[test]
fn appearance_inheritance_and_nested_drawing_scope() {
    let mut store = AppearanceStore::new();
    let aqua = store.appearance_named(APPEARANCE_NAME_AQUA);
    let dark = store.appearance_named(APPEARANCE_NAME_DARK_AQUA);
    assert_eq!(store.resolve_effective(None, None, None), dark); // default system dark
    assert_eq!(store.resolve_effective(None, None, Some(aqua)), aqua);
    assert_eq!(store.resolve_effective(None, Some(dark), Some(aqua)), dark);
    assert_eq!(store.resolve_effective(Some(aqua), Some(dark), Some(dark)), aqua);

    let outer = store.perform_as_current_drawing_appearance(aqua, |s| {
        assert_eq!(s.current_drawing_appearance(), aqua);
        let label_light = Color::catalog(SystemColor::Label).premultiplied_rgba8(false);
        assert_eq!(label_light, 0x0000_00D8);
        s.perform_as_current_drawing_appearance(dark, |s2| {
            assert_eq!(s2.current_drawing_appearance(), dark);
            let label_dark = Color::catalog(SystemColor::Label).premultiplied_rgba8(true);
            assert_eq!(label_dark, 0xD8D8_D8D8);
        });
        assert_eq!(s.current_drawing_appearance(), aqua);
        label_light
    });
    assert_eq!(outer, 0x0000_00D8);
    assert_eq!(store.current_drawing_appearance(), dark);
}

// ---------------------------------------------------------------------------
// NSApplication + NSApplicationDelegate
// ---------------------------------------------------------------------------

#[test]
fn application_defaults_and_activation_policy() {
    let mut app = Application::new();
    assert_eq!(app.activation_policy, ActivationPolicy::Prohibited);
    assert!(!app.is_running);
    assert!(!app.is_active);
    assert!(!app.is_hidden);
    assert!(app.windows().is_empty());
    assert_eq!(app.key_window, None);
    assert_eq!(app.main_window, None);
    assert!(!app.has_delegate);
    assert!(app.main_menu.is_none());
    assert!(app.current_event.is_none());

    assert!(!app.set_activation_policy(2)); // same
    assert!(!app.set_activation_policy(99)); // invalid
    assert!(!app.set_activation_policy(-1)); // invalid
    assert_eq!(app.activation_policy, ActivationPolicy::Prohibited);

    assert!(app.set_activation_policy(0));
    assert_eq!(app.activation_policy, ActivationPolicy::Regular);
    assert!(!app.is_active);
    assert!(app.set_activation_policy(1));
    assert_eq!(app.activation_policy, ActivationPolicy::Accessory);
    assert!(app.set_activation_policy(2));
    assert_eq!(app.activation_policy, ActivationPolicy::Prohibited);

    // windows() returns a copy snapshot.
    app.register_window(WindowId(1));
    let snap = app.windows();
    app.register_window(WindowId(2));
    assert_eq!(snap, vec![WindowId(1)]);
    assert_eq!(app.windows(), vec![WindowId(1), WindowId(2)]);
}

#[test]
fn application_finish_launching_run_stop_and_delegate_order() {
    let mut app = Application::new();
    app.has_delegate = true;
    app.finish_launching();
    assert!(!app.is_running);
    assert_eq!(
        app.lifecycle_log,
        vec![AppEvent::WillFinishLaunchingDelegate, AppEvent::WillFinishLaunchingNotification]
    );

    // Second finishLaunching repeats will, not did.
    app.finish_launching();
    assert_eq!(app.lifecycle_log.iter().filter(|e| **e == AppEvent::WillFinishLaunchingDelegate).count(), 2);
    assert_eq!(app.lifecycle_log.iter().filter(|e| **e == AppEvent::DidFinishLaunchingDelegate).count(), 0);

    // First nextEventMatchingMask delivers didFinishLaunching once.
    assert!(app.next_event_matching_mask(EVENT_MASK_ANY, true).is_none());
    assert_eq!(app.lifecycle_log.iter().filter(|e| **e == AppEvent::DidFinishLaunchingDelegate).count(), 1);
    assert_eq!(app.lifecycle_log.iter().filter(|e| **e == AppEvent::DidFinishLaunchingNotification).count(), 1);

    // Calling run after finishLaunching does not repeat launch callbacks.
    app.begin_run();
    assert!(app.is_running);
    assert_eq!(app.lifecycle_log.iter().filter(|e| **e == AppEvent::DidFinishLaunchingDelegate).count(), 1);

    // stop: sets is_running false immediately, but loop exits only after an event.
    app.stop();
    assert!(!app.is_running);
    assert!(app.stop_requested());
    assert!(!app.poll_run_step());

    let ev = Event::application_defined(Point::ZERO, 0, 1.0, 0, 7, 42, 99);
    app.post_event(ev, false);
    assert!(app.poll_run_step());
    assert!(!app.stop_requested());

    // Calling stop when not running is harmless.
    app.stop();
    assert!(!app.is_running);

    // Re-entering run does not repeat launch callbacks.
    app.begin_run();
    assert!(app.is_running);
    assert_eq!(app.lifecycle_log.iter().filter(|e| **e == AppEvent::WillFinishLaunchingDelegate).count(), 2);
    assert_eq!(app.lifecycle_log.iter().filter(|e| **e == AppEvent::DidFinishLaunchingDelegate).count(), 1);
}

#[test]
fn application_event_queue_order_peek_and_mask() {
    let mut app = Application::new();
    let e1 = Event::application_defined(Point::ZERO, 0, 1.0, 0, 1, 10, 0);
    let e2 = Event::application_defined(Point::ZERO, 0, 2.0, 0, 2, 20, 0);
    let e0 = Event::application_defined(Point::ZERO, 0, 0.0, 0, 0, 5, 0);
    app.post_event(e1, false);
    app.post_event(e2, false);
    app.post_event(e0, true); // atStart

    assert!(app.next_event_matching_mask(0, true).is_none());
    assert!(app.next_event_matching_mask(event_mask_from_type(EventType::KeyDown), true).is_none());

    let peek = app.next_event_matching_mask(event_mask_from_type(EventType::ApplicationDefined), false).unwrap();
    assert_eq!(peek.data1, 5);
    let take0 = app.next_event_matching_mask(EVENT_MASK_ANY, true).unwrap();
    assert_eq!(take0.data1, 5);
    let take1 = app.next_event_matching_mask(EVENT_MASK_ANY, true).unwrap();
    assert_eq!(take1.data1, 10);
    let take2 = app.next_event_matching_mask(EVENT_MASK_ANY, true).unwrap();
    assert_eq!(take2.data1, 20);
    assert!(app.next_event_matching_mask(EVENT_MASK_ANY, true).is_none());
}

// ---------------------------------------------------------------------------
// NSScreen (objc:NSScreen+@mainScreen)
// ---------------------------------------------------------------------------

#[test]
fn screen_defaults_device_description_and_constrain() {
    let s = Screen::main_default();
    assert_eq!(s.frame.origin, Point::ZERO);
    assert!(s.frame.size.width > 0.0 && s.frame.size.height > 0.0);
    assert!(s.frame.contains_rect(s.visible_frame));
    assert_eq!(s.backing_scale_factor, 2.0);
    assert!(s.maximum_frames_per_second >= 30);
    assert!(!s.localized_name.is_empty());
    assert_eq!(DeviceDescription::KEYS.len(), 6);

    let dd = s.device_description();
    assert_eq!(dd.size, s.frame.size);
    assert_eq!(dd.is_screen, "YES");
    assert_eq!(dd.resolution, Size::new(144.0, 144.0));
    assert_eq!(dd.color_space_name, CALIBRATED_RGB_COLOR_SPACE);
    assert!(dd.bits_per_sample >= 8);
    assert!(dd.screen_number > 0);

    assert_eq!(s.convert_rect_to_backing(Rect::new(1.0, 2.0, 10.0, 20.0)), Rect::new(2.0, 4.0, 20.0, 40.0));

    let low = Rect::new(50.0, -500.0, 300.0, 200.0);
    let constrained = s.constrain_frame_rect(low, WindowStyleMask::new(WindowStyleMask::TITLED));
    assert_eq!(constrained.origin.x, 50.0);
    assert!(constrained.origin.y > low.origin.y);
    assert_eq!(s.constrain_frame_rect(low, WindowStyleMask::new(WindowStyleMask::BORDERLESS)), low);
}

// ---------------------------------------------------------------------------
// NSWindow / NSPanel
// ---------------------------------------------------------------------------

#[test]
fn window_frame_content_conversion_and_panels() {
    let c = Rect::new(100.0, 200.0, 300.0, 200.0);
    let borderless = WindowStyleMask::new(WindowStyleMask::BORDERLESS);
    let titled = WindowStyleMask::new(WindowStyleMask::TITLED);
    let full = WindowStyleMask::new(
        WindowStyleMask::TITLED
            | WindowStyleMask::CLOSABLE
            | WindowStyleMask::MINIATURIZABLE
            | WindowStyleMask::RESIZABLE,
    );
    let full_size = WindowStyleMask::new(WindowStyleMask::TITLED | WindowStyleMask::FULL_SIZE_CONTENT_VIEW);
    let resize_only = WindowStyleMask::new(WindowStyleMask::RESIZABLE);
    let utility = WindowStyleMask::new(WindowStyleMask::TITLED | WindowStyleMask::UTILITY_WINDOW);
    let hud = WindowStyleMask::new(WindowStyleMask::TITLED | WindowStyleMask::HUD_WINDOW);

    assert_eq!(frame_rect_for_content_rect(c, borderless), c);
    assert_eq!(frame_rect_for_content_rect(c, titled), Rect::new(100.0, 200.0, 300.0, 232.0));
    assert_eq!(frame_rect_for_content_rect(c, full), Rect::new(100.0, 200.0, 300.0, 232.0));
    assert_eq!(frame_rect_for_content_rect(c, full_size), c);
    assert_eq!(frame_rect_for_content_rect(c, resize_only), c);
    assert_eq!(frame_rect_for_content_rect(c, utility), Rect::new(100.0, 200.0, 300.0, 224.0));
    assert_eq!(frame_rect_for_content_rect(c, hud), Rect::new(100.0, 200.0, 300.0, 219.0));

    // Round-trip across negative origins and sizes.
    for mask in [borderless, titled, full, full_size, resize_only] {
        for r in [Rect::new(0.0, 0.0, 1.0, 1.0), Rect::new(-50.0, -30.0, 1000.0, 700.0)] {
            assert_eq!(content_rect_for_frame_rect(frame_rect_for_content_rect(r, mask), mask), r);
        }
    }

    // Plain NSWindow with utility mask still gets 32 pt title bar; NSPanel gets 24 pt.
    let w_util = Window::new(WindowId(1), c, utility, BackingStoreType::Buffered, false, Screen::main_default());
    assert_eq!(w_util.frame.size.height, 232.0);
    let p_util = Window::new_panel(WindowId(2), c, utility, BackingStoreType::Buffered, false, Screen::main_default());
    assert_eq!(p_util.frame.size.height, 224.0);

    // Full-size content view has contentLayoutRect 32 pt shorter.
    let w_fs = Window::new(WindowId(3), c, full_size, BackingStoreType::Buffered, true, Screen::main_default());
    assert_eq!(w_fs.content_layout_rect().size.height, 168.0);

    // setContentSize keeps top-left corner fixed.
    let mut w = Window::new(WindowId(4), c, titled, BackingStoreType::Buffered, false, Screen::main_default());
    let old_top = w.frame.max_y();
    w.set_content_size(Size::new(250.0, 150.0));
    assert_eq!(w.frame.size, Size::new(250.0, 182.0));
    assert_eq!(w.frame.max_y(), old_top);
}

#[test]
fn window_title_visibility_close_and_perform_close() {
    let screen = Screen::main_default();
    let mask = WindowStyleMask::new(WindowStyleMask::TITLED | WindowStyleMask::CLOSABLE);
    let mut w =
        Window::new(WindowId(10), Rect::new(0.0, 0.0, 300.0, 200.0), mask, BackingStoreType::Buffered, false, screen);
    assert_eq!(w.title, "");
    assert_eq!(w.title_visibility, WindowTitleVisibility::Visible);
    assert!(!w.titlebar_appears_transparent);
    assert_eq!(w.backing, BackingStoreType::Buffered);
    assert!(w.released_when_closed);
    assert_eq!(w.first_responder, ResponderRef::Window(WindowId(10)));
    assert_eq!(w.set_title(None), Err(WindowError::NilTitle));
    w.set_title(Some("Grüße 中😀")).unwrap();
    assert_eq!(w.title.encode_utf16().count(), 9);
    w.set_title_with_represented_filename("/tmp/some/other.txt");
    assert_eq!(w.represented_filename, "/tmp/some/other.txt");
    assert!(w.title.starts_with("other.txt"));

    // Prohibited policy: visible YES, key NO, main NO.
    w.make_key_and_order_front(ActivationPolicy::Prohibited);
    assert!(w.visible);
    assert!(!w.key);
    assert!(!w.main);
    assert!(w.events.is_empty());

    // performClose: vetoed keeps visible.
    assert!(!w.perform_close(|_| false));
    assert!(w.visible);
    assert_eq!(w.close_notification_count, 0);

    // performClose: allowed emits should then will.
    w.events.clear();
    assert!(w.perform_close(|_| true));
    assert!(!w.visible);
    assert_eq!(w.events, vec![WindowEvent::ShouldClose, WindowEvent::WillClose]);
    assert_eq!(w.close_notification_count, 1);

    // Closing an already closed window does not post again.
    assert!(!w.close());
    assert_eq!(w.close_notification_count, 1);

    // Non-closable window ignores performClose.
    let mut nc = Window::new(
        WindowId(11),
        Rect::new(0.0, 0.0, 100.0, 100.0),
        WindowStyleMask::new(WindowStyleMask::TITLED),
        BackingStoreType::Buffered,
        false,
        Screen::main_default(),
    );
    nc.order_front();
    assert!(!nc.perform_close(|_| true));
    assert!(nc.visible);
    assert_eq!(nc.events, vec![]);
    assert!(nc.close());
}

// ---------------------------------------------------------------------------
// NSView, NSControl, NSButton, NSTextField
// ---------------------------------------------------------------------------

#[test]
fn view_init_hierarchy_frame_bounds_and_autoresizing() {
    let mut tree = ViewTree::new();
    let root = tree.create_view(Rect::new(5.0, 7.0, -10.0, -20.0));
    let rv = tree.get(root).unwrap();
    assert_eq!(rv.frame, Rect::new(-5.0, -13.0, 10.0, 20.0));
    assert_eq!(rv.bounds, Rect::new(0.0, 0.0, 10.0, 20.0));
    assert!(!rv.flipped);
    assert_eq!(rv.tag, -1);
    assert_eq!(tree.view_with_tag(root, -1), Some(root));
    assert_eq!(rv.layer_contents_redraw_policy(), LayerContentsRedrawPolicy::OnSetNeedsDisplay);
    assert!(rv.wants_update_layer());

    assert_eq!(tree.add_subview(root, root), Err(ViewError::HierarchyCycle));

    let a = tree.create_view(Rect::new(0.0, 0.0, 200.0, 100.0));
    let b = tree.create_view(Rect::new(10.0, 10.0, 50.0, 30.0));
    let c = tree.create_view(Rect::new(20.0, 20.0, 50.0, 30.0));
    tree.add_subview(a, b).unwrap();
    tree.add_subview_positioned(a, c, WindowOrderingMode::Below, Some(b)).unwrap();
    assert_eq!(tree.get(a).unwrap().subviews, vec![c, b]);
    assert!(tree.is_descendant_of(b, a));
    assert!(tree.is_descendant_of(b, b));
    assert_eq!(tree.ancestor_shared_with(b, c), Some(a));

    // Frame/bounds scaling invariant.
    tree.get_mut(a).unwrap().set_bounds_size(Size::new(100.0, 50.0));
    tree.get_mut(a).unwrap().set_frame_size(Size::new(400.0, 200.0));
    assert_eq!(tree.get(a).unwrap().bounds.size, Size::new(200.0, 100.0));

    // Autoresizing mask propagation.
    let parent = tree.create_view(Rect::new(0.0, 0.0, 100.0, 100.0));
    let grow = tree.create_view(Rect::new(10.0, 10.0, 20.0, 20.0));
    tree.get_mut(grow).unwrap().autoresizing_mask =
        AutoresizingMask(AutoresizingMask::WIDTH_SIZABLE | AutoresizingMask::HEIGHT_SIZABLE);
    let shift = tree.create_view(Rect::new(10.0, 10.0, 20.0, 20.0));
    tree.get_mut(shift).unwrap().autoresizing_mask =
        AutoresizingMask(AutoresizingMask::MIN_X_MARGIN | AutoresizingMask::MIN_Y_MARGIN);
    let split = tree.create_view(Rect::new(10.0, 10.0, 20.0, 20.0));
    tree.get_mut(split).unwrap().autoresizing_mask =
        AutoresizingMask(AutoresizingMask::MIN_X_MARGIN | AutoresizingMask::WIDTH_SIZABLE);
    tree.add_subview(parent, grow).unwrap();
    tree.add_subview(parent, shift).unwrap();
    tree.add_subview(parent, split).unwrap();

    tree.resize_view(parent, Size::new(120.0, 140.0));
    assert_eq!(tree.get(grow).unwrap().frame.size, Size::new(40.0, 60.0));
    assert_eq!(tree.get(shift).unwrap().frame.origin, Point::new(30.0, 50.0));
    assert_eq!(tree.get(split).unwrap().frame.origin.x, 20.0);
    assert_eq!(tree.get(split).unwrap().frame.size.width, 30.0);
}

#[test]
fn view_flipped_needs_display_layers_and_backing_align() {
    let mut tree = ViewTree::new();
    let root = tree.create_view(Rect::new(0.0, 0.0, 100.0, 80.0));
    let v_flip = tree.create_view(Rect::new(0.0, 0.0, 100.0, 80.0));
    let v_unflip = tree.create_view(Rect::new(0.0, 0.0, 100.0, 80.0));
    tree.get_mut(v_flip).unwrap().flipped = true;
    tree.add_subview(root, v_flip).unwrap();
    tree.add_subview(root, v_unflip).unwrap();

    assert_eq!(
        tree.convert_rect(Rect::new(10.0, 10.0, 20.0, 20.0), v_flip, Some(v_unflip)),
        Rect::new(10.0, 50.0, 20.0, 20.0)
    );

    // Unrelated views: convertRect does NOT flip y (spec quirk).
    let orphan_flip = tree.create_view(Rect::new(0.0, 0.0, 100.0, 80.0));
    let orphan_unflip = tree.create_view(Rect::new(0.0, 0.0, 100.0, 80.0));
    tree.get_mut(orphan_flip).unwrap().flipped = true;
    assert_eq!(tree.convert_rect(Rect::new(10.0, 10.0, 20.0, 20.0), orphan_flip, Some(orphan_unflip)).origin.y, 10.0);

    // Backing alignment outward at scale 2.
    let aligned = tree.get(root).unwrap().backing_aligned_rect(
        Rect::new(0.25, 0.25, 10.1, 10.1),
        2.0,
        AlignmentOptions::ALL_EDGES_OUTWARD,
    );
    assert_eq!(aligned.origin.x, 0.0);
    assert_eq!(aligned.size.width, 10.5);

    // NeedsDisplay rules.
    let v = tree.get_mut(v_unflip).unwrap();
    v.set_needs_display_in_rect(Rect::new(10.0, 10.0, 20.0, 20.0));
    v.set_needs_display_in_rect(Rect::new(50.0, 30.0, 10.0, 10.0));
    v.set_needs_display(false); // must NOT cancel!
    assert!(v.needs_display);
    assert_eq!(v.display_if_needed(), Some(Rect::new(10.0, 10.0, 50.0, 30.0)));
    assert_eq!(v.display_if_needed(), None);

    // Out-of-bounds dirty rect does not schedule draw.
    v.set_needs_display_in_rect(Rect::new(500.0, 500.0, 10.0, 10.0));
    assert!(!v.needs_display);

    // Draw order: root, then reverse subviews order.
    let sub1 = tree.create_view(Rect::new(0.0, 0.0, 10.0, 10.0));
    let sub2 = tree.create_view(Rect::new(0.0, 0.0, 10.0, 10.0));
    let child_of_sub2 = tree.create_view(Rect::new(0.0, 0.0, 5.0, 5.0));
    let hidden = tree.create_view(Rect::new(0.0, 0.0, 5.0, 5.0));
    tree.get_mut(hidden).unwrap().hidden = true;
    let p = tree.create_view(Rect::new(0.0, 0.0, 100.0, 100.0));
    tree.add_subview(p, sub1).unwrap();
    tree.add_subview(p, hidden).unwrap();
    tree.add_subview(p, sub2).unwrap();
    tree.add_subview(sub2, child_of_sub2).unwrap();
    assert_eq!(tree.draw_order(p), vec![p, sub2, child_of_sub2, sub1]);

    // Layer-backing vs layer-hosting.
    tree.set_wants_layer(p, true);
    assert!(tree.get(p).unwrap().layer_id.is_some());
    tree.set_wants_layer(p, false);
    assert!(tree.get(p).unwrap().layer_id.is_none());

    tree.get_mut(p).unwrap().set_hosted_layer(Some(999));
    assert!(!tree.get(p).unwrap().wants_layer);
    tree.set_wants_layer(p, true);
    assert_eq!(tree.get(p).unwrap().layer_id, Some(999));
    tree.set_wants_layer(p, false);
    assert_eq!(tree.get(p).unwrap().layer_id, Some(999));
}

#[test]
fn button_and_textfield_specs() {
    let mut b = Button::with_title("OK", true, Some("clicked:"));
    assert_eq!(b.bezel_style, bezel_style::AUTOMATIC);
    assert_eq!(b.state, ControlStateValue::Off);
    assert_eq!(b.control_size, ControlSize::Regular);
    assert_eq!(b.alignment, TextAlignment::Center);
    assert_eq!(b.tag, -1);
    assert_eq!(b.perform_click(), Some("clicked:".into()));
    assert_eq!(b.state, ControlStateValue::On);
    assert!(!b.highlighted);

    b.enabled = false;
    assert_eq!(b.perform_click(), None);
    assert_eq!(b.state, ControlStateValue::On);
    assert!(b.send_action_to(Some("clicked:"), true));

    b.set_state_raw(7);
    assert_eq!(b.state, ControlStateValue::On);
    b.set_state_raw(-3);
    assert_eq!(b.state, ControlStateValue::On);
    b.allows_mixed_state = true;
    b.set_state_raw(-3);
    assert_eq!(b.state, ControlStateValue::Mixed);

    assert_eq!(b.send_action_on(1), 4);
    assert_eq!(b.send_action_mask, 1);

    let mut tf = TextField::new(Rect::new(0.0, 0.0, 120.0, 24.0));
    assert_eq!(tf.line_break_mode, LineBreakMode::ByWordWrapping);
    assert!(tf.editable && tf.selectable && tf.enabled && tf.accepts_first_responder());

    tf.set_editable(false);
    assert!(!tf.editable && !tf.selectable && tf.enabled && !tf.accepts_first_responder());
    tf.set_editable(true);
    assert!(tf.editable && tf.selectable && tf.enabled && tf.accepts_first_responder());
    tf.set_selectable(false);
    assert!(!tf.editable && !tf.selectable);
    tf.set_selectable(true);
    assert!(!tf.editable && tf.selectable && !tf.accepts_first_responder());

    let mut num = TextField::text_field_with_string("3.9xyz");
    assert_eq!(num.int_value(), 3);
    assert!((num.double_value() - 3.9).abs() < 1e-9);
    num.string_value = "1e3".into();
    assert!((num.double_value() - 1000.0).abs() < 1e-9);
    num.string_value = "  12".into();
    assert_eq!(num.integer_value(), 12);
    num.string_value = "abc".into();
    assert_eq!(num.int_value(), 0);
    num.set_int_value(7);
    assert_eq!(num.string_value, "7");
    num.set_double_value(2.5);
    assert_eq!(num.string_value, "2.5");
    num.set_integer_value(-300);
    assert_eq!(num.string_value, "-300");

    assert!(num.begin_focus());
    assert!(num.delegate_events.is_empty());
    num.insert_text("X");
    num.insert_text("XY");
    num.end_editing();
    assert_eq!(
        num.delegate_events,
        vec![
            TextDelegateEvent::ShouldBegin,
            TextDelegateEvent::DidBegin,
            TextDelegateEvent::DidChange,
            TextDelegateEvent::DidChange,
            TextDelegateEvent::ShouldEnd,
            TextDelegateEvent::DidEnd,
        ]
    );
}

// ---------------------------------------------------------------------------
// NSColor & NSFont
// ---------------------------------------------------------------------------

#[test]
fn color_and_font_specs() {
    let c = Color::srgb(1.0, 0.5, 0.25, 0.75);
    assert_eq!(c.color_type(), ColorType::ComponentBased);
    assert_eq!(c.number_of_components(), Some(4));
    assert_eq!(c.red_component(), Ok(1.0));
    assert_eq!(c.green_component(), Ok(0.5));
    assert_eq!(c.blue_component(), Ok(0.25));
    assert_eq!(c.alpha_component(), Ok(0.75));

    let unclamped = Color::srgb(-0.5, 2.0, 0.0, 1.0);
    assert_eq!(unclamped.red_component(), Ok(-0.5));
    assert_eq!(unclamped.green_component(), Ok(2.0));

    let (_, sat, bri, alp) = Color::RED.hsb().unwrap();
    assert!((sat - 1.0).abs() < 1e-9 && (bri - 1.0).abs() < 1e-9 && (alp - 1.0).abs() < 1e-9);

    assert_eq!(Color::BLACK, Color::white(0.0, 1.0));
    assert_eq!(Color::CLEAR.alpha_component(), Ok(0.0));
    assert_eq!(Color::RED.with_alpha(0.5).alpha_component(), Ok(0.5));

    let generic = c.using_color_space(ColorSpace::GenericRGB, false);
    let back = generic.using_color_space(ColorSpace::SRGB, false);
    assert!((back.green_component().unwrap() - 0.5).abs() < 0.01);

    let label = Color::catalog(SystemColor::Label);
    assert_eq!(label.color_type(), ColorType::Catalog);
    assert_eq!(label.catalog_name_component(), Some("System"));
    assert_eq!(label.color_name_component(), Some("labelColor"));
    assert_eq!(label.red_component(), Err(ColorError::InvalidArgumentCatalogColor));
    assert_eq!(label.premultiplied_rgba8(false), 0x0000_00D8);
    assert_eq!(label.premultiplied_rgba8(true), 0xD8D8_D8D8);
    assert_eq!(SystemColor::ControlAccent.resolve_rgba8(false), SystemColor::ControlAccent.resolve_rgba8(true));

    assert_eq!(SYSTEM_FONT_SIZE, 13.0);
    assert_eq!(SMALL_SYSTEM_FONT_SIZE, 11.0);
    assert_eq!(LABEL_FONT_SIZE, 10.0);
    let sys13 = Font::system_font(0.0);
    assert_eq!(sys13.font_name, ".AppleSystemUIFont");
    assert_eq!(sys13.point_size, 13.0);
    assert!(sys13.is_equal(&Font::system_font(13.0)));
    assert_eq!(Font::bold_system_font(13.0).font_name, ".AppleSystemUIFontBold");
    assert_eq!(Font::system_font_with_weight(13.0, FONT_WEIGHT_LIGHT).font_name, ".AppleSystemUIFontLight");
    assert_eq!(Font::system_font_with_weight(13.0, FONT_WEIGHT_BOLD).font_name, ".AppleSystemUIFontBold");
    assert!(Font::monospaced_system_font(13.0, 0.0).fixed_pitch);
    assert!(
        sys13.ascender() > sys13.cap_height()
            && sys13.cap_height() > sys13.x_height()
            && sys13.x_height() > 0.0
            && sys13.descender() < 0.0
    );
    assert!((Font::system_font(26.0).ascender() - 2.0 * sys13.ascender()).abs() < 1e-9);
    assert!((sys13.measure_text_width("HH") - 2.0 * sys13.advance_for_char('H')).abs() < 1e-9);
}

// ---------------------------------------------------------------------------
// Menu, Pasteboard, Cursor, QuartzCore, Carbon
// ---------------------------------------------------------------------------

#[test]
fn menu_pasteboard_cursor_quartzcore_and_carbon() {
    let mut menu = Menu::new("File");
    let mut item = MenuItem::new("Open", Some("openDocument:"), "o");
    item.tag = 42;
    menu.add_item(item);
    menu.add_item(MenuItem::separator());
    assert_eq!(menu.item_with_title("Open").unwrap().key_equivalent, "o");
    assert_eq!(menu.item_with_tag(42).unwrap().title, "Open");
    assert!(menu.items[1].is_separator);

    let mut pb = Pasteboard::general();
    let cc = pb.clear_contents();
    assert_eq!(cc, 1);
    assert!(pb.set_string("hello", PASTEBOARD_TYPE_STRING));
    assert_eq!(pb.string_for_type(PASTEBOARD_TYPE_STRING), Some("hello"));
    assert_eq!(pb.types(), vec![PASTEBOARD_TYPE_STRING]);

    let mut cursors = CursorStack::default();
    assert_eq!(cursors.current(), CursorKind::Arrow);
    cursors.push(CursorKind::IBeam);
    assert_eq!(cursors.current(), CursorKind::IBeam);
    cursors.pop();
    assert_eq!(cursors.current(), CursorKind::Arrow);
    cursors.hide();
    assert!(cursors.is_hidden());
    cursors.unhide();
    assert!(!cursors.is_hidden());

    let mut lt = LayerTree::new();
    let root = lt.create_layer();
    let child = lt.create_layer();
    lt.add_sublayer(root, child);
    lt.get_mut(child).unwrap().set_frame(Rect::new(10.0, 20.0, 100.0, 50.0));
    assert_eq!(lt.get(child).unwrap().frame(), Rect::new(10.0, 20.0, 100.0, 50.0));
    assert_eq!(lt.get(child).unwrap().minification_filter, CA_FILTER_LINEAR);
    lt.get_mut(child).unwrap().minification_filter = CA_FILTER_NEAREST.into();
    lt.get_mut(child).unwrap().contents_gravity = CA_GRAVITY_TOP_LEFT.into();
    assert!(Transform3D::IDENTITY.is_identity());
    let t = Transform3D::make_translation(5.0, -3.0, 2.0);
    assert_eq!((t.m41, t.m42, t.m43), (5.0, -3.0, 2.0));

    let mut tx = TransactionStack::new();
    assert!((tx.animation_duration() - 0.25).abs() < 1e-9);
    tx.begin();
    tx.set_disable_actions(true);
    tx.set_animation_duration(0.0);
    assert!(tx.disable_actions());
    tx.commit();
    assert!(!tx.disable_actions());
    assert_eq!(tx.commit_count, 1);

    let mut sec = SecureEventInput::default();
    assert!(!sec.is_enabled());
    assert_eq!(sec.enable(), NO_ERR);
    assert!(sec.is_enabled());
    assert_eq!(sec.disable(), NO_ERR);
    assert!(!sec.is_enabled());
    assert_eq!(key_code::RETURN, 0x24);
    assert_eq!(carbon_modifiers::CMD_KEY, 1 << 8);
}
