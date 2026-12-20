use super::*;
use alloc::vec;
use alloc::vec::Vec;
use poly_dbus::message::Message;
use poly_dbus::notifications;
use poly_foreign_bridge::dbus_bridge::{ForeignNotification, NotificationCallback, StatusNotifierWatcher, TrayItem};
use poly_foreign_bridge::launcher_sync::{DesktopAppEntry, INSTALLER_DESKTOP_ID, MimeAppsList};
use poly_foreign_bridge::wayland_bridge::{
    CompositorKind, DecorationMode, ForeignWindowId, PixelFormat, PopupGravity, Rect, ShmBuffer, WaylandCommand,
    WaylandEvent, WindowRole,
};
use poly_session::session::SessionRegistry;
use poly_session::switch::{SwitchCoordinator, SwitchRequest};

fn sample_apps() -> Vec<DesktopAppEntry> {
    vec![
        DesktopAppEntry::windows("notepadpp", "Notepad++", "C:\\Program Files\\Notepad++\\notepad++.exe"),
        DesktopAppEntry::macos("com.example.Notes", "Mac Notes", "/Applications/Notes.app"),
    ]
}

fn sample_config() -> BridgeDaemonConfig {
    let mut cfg = BridgeDaemonConfig::new("/home/poly", "poly");
    cfg.apps = sample_apps();
    cfg.initial_scale_percent = 100;
    cfg
}

#[test]
fn compositor_mapping_and_scale_conversion() {
    assert_eq!(compositor_for_desktop("poly"), CompositorKind::PolyDesktop);
    assert_eq!(compositor_for_desktop("gnome"), CompositorKind::GnomeMutter);
    assert_eq!(compositor_for_desktop("plasma"), CompositorKind::KdeKWin);
    assert_eq!(compositor_for_desktop("weston"), CompositorKind::GenericWayland);

    assert_eq!(integer_buffer_scale(100), 1);
    assert_eq!(integer_buffer_scale(125), 1);
    assert_eq!(integer_buffer_scale(150), 2);
    assert_eq!(integer_buffer_scale(200), 2);
    assert_eq!(integer_buffer_scale(0), 1);
}

#[test]
fn startup_syncs_windows_macos_launchers_mimeapps_and_prunes_stale() {
    let mut host = MemoryBridgeHost::new();
    host.insert_home_file("/home/poly", ".local/share/applications/poly-win-stale.desktop", "[Desktop Entry]\n");
    host.insert_home_file("/home/poly", ".local/share/applications/poly-mac-old.desktop", "[Desktop Entry]\n");
    host.insert_home_file("/home/poly", ".local/share/applications/firefox.desktop", "[Desktop Entry]\n");
    host.insert_home_file("/home/poly", MIMEAPPS_REL, "[Default Applications]\ntext/html=firefox.desktop;\n");

    let mut daemon = BridgeDaemon::new(sample_config());
    let res = daemon.dispatch(DaemonEvent::Startup, &mut host);
    let plan = res.sync_plan.unwrap();

    assert_eq!(plan.removals, vec!["poly-mac-old.desktop", "poly-win-stale.desktop"]);
    assert_eq!(host.removed_desktops, vec!["poly-mac-old.desktop", "poly-win-stale.desktop"]);
    // Non-Poly desktop entry preserved.
    assert!(host.read_file("/home/poly", ".local/share/applications/firefox.desktop").is_some());
    // Windows + macOS + universal installer entries created.
    let win_desktop = host.read_file("/home/poly", ".local/share/applications/poly-win-notepadpp.desktop").unwrap();
    assert!(win_desktop.contains("Name=Notepad++\n"));
    assert!(win_desktop.contains("X-Poly-World=windows\n"));
    let mac_desktop =
        host.read_file("/home/poly", ".local/share/applications/poly-mac-com-example-notes.desktop").unwrap();
    assert!(mac_desktop.contains("Name=Mac Notes\n"));
    assert!(mac_desktop.contains("X-Poly-World=macos\n"));
    assert!(
        host.read_file("/home/poly", &alloc::format!(".local/share/applications/{INSTALLER_DESKTOP_ID}")).is_some()
    );

    // mimeapps.list preserves unrelated text/html association and registers package MIME types.
    let mimeapps = MimeAppsList::parse(host.read_file("/home/poly", MIMEAPPS_REL).unwrap());
    assert_eq!(mimeapps.default_for("text/html"), Some("firefox.desktop"));
    assert_eq!(mimeapps.default_for("application/vnd.debian.binary-package"), Some(INSTALLER_DESKTOP_ID));
    assert_eq!(mimeapps.default_for("application/x-msi"), Some(INSTALLER_DESKTOP_ID));
    assert_eq!(mimeapps.default_for("application/x-apple-diskimage"), Some(INSTALLER_DESKTOP_ID));
}

#[test]
fn live_desktop_switch_detaches_reattaches_windows_buffers_and_tray() {
    let mut host = MemoryBridgeHost::new();
    let mut daemon = BridgeDaemon::new(sample_config());
    let win_id = ForeignWindowId::windows(0x101);
    let mac_id = ForeignWindowId::macos(0x202);
    let popup_id = ForeignWindowId::windows(0x102);

    // Register a Windows toplevel + popup + macOS toplevel with backing SHM buffers.
    daemon.dispatch(
        DaemonEvent::RegisterWindow {
            id: win_id,
            role: WindowRole::toplevel("notepadpp.exe", "Untitled - Notepad++"),
            geometry: Rect::new(10, 20, 800, 600),
            visible: true,
        },
        &mut host,
    );
    let mut win_buf = ShmBuffer::new_zeroed(1, 800, 600, PixelFormat::Xrgb8888, 1).unwrap();
    win_buf.bytes[0] = 0xAA;
    daemon.dispatch(
        DaemonEvent::UpdateBuffer { id: win_id, buffer: win_buf, damage: vec![Rect::new(0, 0, 800, 600)] },
        &mut host,
    );
    daemon.dispatch(
        DaemonEvent::RegisterWindow {
            id: popup_id,
            role: WindowRole::popup(win_id, Rect::new(50, 50, 120, 40), PopupGravity::BottomRight, true),
            geometry: Rect::new(50, 50, 120, 40),
            visible: true,
        },
        &mut host,
    );
    daemon.dispatch(
        DaemonEvent::RegisterWindow {
            id: mac_id,
            role: WindowRole::toplevel("com.example.Notes", "Notes"),
            geometry: Rect::new(100, 80, 640, 480),
            visible: true,
        },
        &mut host,
    );
    daemon.dispatch(
        DaemonEvent::RegisterTrayItem(TrayItem::from_windows(0x101, 1, "Sync Agent", "folder-sync")),
        &mut host,
    );

    assert_eq!(daemon.stats().live_windows, 3);
    assert_eq!(daemon.stats().attached_windows, 3);
    assert_eq!(daemon.wayland.compositor(), CompositorKind::PolyDesktop);

    // Switch Poly Desktop -> GNOME Mutter (CSD, scale 200%).
    let to_gnome = SwitchRequest::new(1000, 1000, "poly", "/home/poly", "poly", "gnome", true, 1_000, "tok-1");
    let gnome_res = daemon.dispatch(DaemonEvent::DesktopSwitch { request: to_gnome, scale_percent: 200 }, &mut host);
    let gnome_report = gnome_res.reconnect_report.unwrap();
    assert_eq!(gnome_report.from_compositor, CompositorKind::PolyDesktop);
    assert_eq!(gnome_report.to_compositor, CompositorKind::GnomeMutter);
    assert!(gnome_report.preserved_windows);
    assert_eq!(gnome_report.scale, 2);
    assert_eq!(gnome_report.tray_items_reregistered, 1);
    assert!(gnome_report.detach_commands > 0);
    assert!(gnome_report.reattach_commands > 0);

    // Backing buffers and all 3 windows survive the switch intact.
    assert_eq!(daemon.stats().live_windows, 3);
    assert_eq!(daemon.stats().attached_windows, 3);
    assert_eq!(daemon.stats().switch_count, 1);
    assert_eq!(daemon.wayland.window(win_id).unwrap().buffer.as_ref().unwrap().bytes[0], 0xAA);
    // Mutter uses client-side decorations.
    assert_eq!(
        daemon.wayland.window(win_id).unwrap().binding.as_ref().unwrap().decoration_mode,
        DecorationMode::ClientSide
    );
    assert!(gnome_res.wayland_commands.iter().any(|c| matches!(
        c,
        WaylandCommand::NotifySessionReconnect { window, compositor: CompositorKind::GnomeMutter, scale: 2 }
            if *window == win_id
    )));
    // Tray item re-registered on GNOME watcher.
    assert_eq!(gnome_res.dbus_outbound.len(), 1);
    let mut watcher = StatusNotifierWatcher::new();
    let (_, sigs) = watcher.handle_call(&gnome_res.dbus_outbound[0]);
    assert_eq!(sigs.len(), 1);

    // Switch GNOME Mutter -> KDE KWin (SSD, scale 100%).
    let to_plasma = SwitchRequest::new(1000, 1000, "poly", "/home/poly", "gnome", "plasma", true, 2_000, "tok-2");
    let plasma_res = daemon.dispatch(DaemonEvent::DesktopSwitch { request: to_plasma, scale_percent: 100 }, &mut host);
    let plasma_report = plasma_res.reconnect_report.unwrap();
    assert_eq!(plasma_report.to_compositor, CompositorKind::KdeKWin);
    assert_eq!(plasma_report.scale, 1);
    assert_eq!(
        daemon.wayland.window(mac_id).unwrap().binding.as_ref().unwrap().decoration_mode,
        DecorationMode::ServerSide
    );
    assert_eq!(daemon.reconnect_history.len(), 2);
}

#[test]
fn routes_switch_coordinator_steps_and_dbus_notifications() {
    let mut reg = SessionRegistry::with_builtins();
    reg.load_entries(
        poly_session::session::SessionKind::Wayland,
        &[("gnome.desktop", "[Desktop Entry]\nName=GNOME\nExec=/usr/bin/gnome-session\nDesktopNames=GNOME\n")],
    );

    let mut coord = SwitchCoordinator::new();
    let req = SwitchRequest::new(1000, 1000, "poly", "/home/poly", "poly", "gnome", true, 50_000, "sw-tok");
    let begin_steps = coord.begin(req, &reg, vec![], false).unwrap();
    let (_spec, finish_steps) = coord.complete_handoff(51_000, "sw-tok", &reg, "3").unwrap();

    let mut all_steps = begin_steps;
    all_steps.extend(finish_steps);

    let mut host = MemoryBridgeHost::new();
    let mut daemon = BridgeDaemon::new(sample_config());
    let win_id = ForeignWindowId::windows(7);

    let processed = daemon.run_loop(
        [
            DaemonEvent::RegisterWindow {
                id: win_id,
                role: WindowRole::toplevel("calc.exe", "Calculator"),
                geometry: Rect::new(0, 0, 320, 480),
                visible: true,
            },
            DaemonEvent::SwitchSteps { steps: all_steps, scale_percent: 150 },
            DaemonEvent::SendNotification {
                notification: ForeignNotification::windows_toast("Outlook", "Hi", "Message"),
                replace_bridge_id: None,
            },
            DaemonEvent::WaylandInbound(WaylandEvent::XdgToplevelClose {
                toplevel_id: daemon.stats().attached_windows as u32,
            }),
            DaemonEvent::Shutdown,
        ],
        &mut host,
    );

    assert_eq!(processed, 5);
    assert!(!daemon.is_running());
    assert_eq!(daemon.active_desktop(), "gnome");
    assert_eq!(daemon.wayland.compositor(), CompositorKind::GnomeMutter);
    assert_eq!(daemon.wayland.scale(), 2);
    assert_eq!(daemon.reconnect_history.len(), 1);

    // Notification message emitted on D-Bus and reply produces Shown callback.
    let notify_call = host.dbus_messages.iter().find(|m| m.member.as_deref() == Some("Notify")).unwrap().clone();
    let reply = notifications::notify_reply(&notify_call, 99);
    let cb_res = daemon.dispatch(DaemonEvent::DbusInbound(reply), &mut host);
    assert_eq!(cb_res.notification_callback, Some(NotificationCallback::Shown { bridge_id: 1, server_id: 99 }));
    assert_eq!(host.notification_callbacks.len(), 1);
}

#[test]
fn non_preserving_switch_destroys_windows_and_tray_calls_deliver_events() {
    use poly_dbus::wire::Value;
    use poly_foreign_bridge::dbus_bridge::{SNI_ITEM_INTERFACE, SNI_ITEM_PATH, TrayEvent};

    let mut host = MemoryBridgeHost::new();
    let mut daemon = BridgeDaemon::new(sample_config());
    let win_id = ForeignWindowId::windows(0x42);

    daemon.dispatch(
        DaemonEvent::RegisterWindow {
            id: win_id,
            role: WindowRole::toplevel("app.exe", "App"),
            geometry: Rect::new(0, 0, 200, 100),
            visible: true,
        },
        &mut host,
    );
    let item = TrayItem::from_macos(9, "Menu Bar App", "star");
    let item_id = item.id.clone();
    daemon.dispatch(DaemonEvent::RegisterTrayItem(item), &mut host);

    let activate_call = Message::method_call(
        None,
        SNI_ITEM_PATH,
        Some(SNI_ITEM_INTERFACE),
        "Activate",
        vec![Value::Int32(12), Value::Int32(24)],
    );
    let tray_res = daemon.dispatch(DaemonEvent::TrayItemCall { id: item_id.clone(), call: activate_call }, &mut host);
    assert!(matches!(tray_res.tray_event, Some(TrayEvent::Activated { ref id, x: 12, y: 24, .. }) if id == &item_id));
    assert_eq!(host.tray_events.len(), 1);

    let drop_switch = SwitchRequest::new(1000, 1000, "poly", "/home/poly", "poly", "gnome", false, 1_000, "tok-drop");
    let res = daemon.dispatch(DaemonEvent::DesktopSwitch { request: drop_switch, scale_percent: 100 }, &mut host);
    assert!(!res.reconnect_report.unwrap().preserved_windows);
    assert_eq!(daemon.stats().live_windows, 0);
}
