//! End-to-end host integration test verifying `poly-foreign-bridged` preserves
//! Windows/macOS windows and tray icons across Poly -> GNOME -> KDE Plasma -> Poly
//! switches driven by `poly_session::switch::SwitchCoordinator`.

use poly_foreign_bridge::dbus_bridge::TrayItem;
use poly_foreign_bridge::launcher_sync::DesktopAppEntry;
use poly_foreign_bridge::wayland_bridge::{CompositorKind, DecorationMode, ForeignWindowId, Rect, WindowRole};
use poly_foreign_bridged::{BridgeDaemon, BridgeDaemonConfig, DaemonEvent, MemoryBridgeHost};
use poly_session::session::{SessionKind, SessionRegistry};
use poly_session::switch::{SwitchCoordinator, SwitchRequest};

#[test]
fn foreign_bridge_survives_full_round_trip_poly_gnome_plasma_poly() {
    let mut reg = SessionRegistry::with_builtins();
    reg.load_entries(
        SessionKind::Wayland,
        &[
            ("gnome.desktop", "[Desktop Entry]\nName=GNOME\nExec=/usr/bin/gnome-session\nDesktopNames=GNOME\n"),
            (
                "plasma.desktop",
                "[Desktop Entry]\nName=KDE Plasma\nExec=/usr/bin/startplasma-wayland\nDesktopNames=KDE\n",
            ),
        ],
    );

    let mut cfg = BridgeDaemonConfig::new("/home/poly", "poly");
    cfg.apps = vec![DesktopAppEntry::windows("editor", "Poly Editor", "C:\\Apps\\editor.exe")];
    let mut daemon = BridgeDaemon::new(cfg);
    let mut host = MemoryBridgeHost::new();
    let mut coord = SwitchCoordinator::new();

    daemon.dispatch(DaemonEvent::Startup, &mut host);
    let win = ForeignWindowId::windows(0x501);
    daemon.dispatch(
        DaemonEvent::RegisterWindow {
            id: win,
            role: WindowRole::toplevel("editor.exe", "Draft.txt"),
            geometry: Rect::new(0, 0, 900, 600),
            visible: true,
        },
        &mut host,
    );
    daemon.dispatch(DaemonEvent::RegisterTrayItem(TrayItem::from_windows(0x501, 1, "Editor Tray", "edit")), &mut host);

    // Helper running a full SwitchCoordinator handoff into BridgeDaemon.
    let hops = [("poly", "gnome", "t1", 150u32), ("gnome", "plasma", "t2", 100u32), ("plasma", "poly", "t3", 100u32)];
    for (idx, (from, to, tok, scale)) in hops.into_iter().enumerate() {
        let ts = 10_000 + (idx as u64) * 5_000;
        let req = SwitchRequest::new(1000, 1000, "poly", "/home/poly", from, to, true, ts, tok);
        let mut steps = coord.begin(req, &reg, vec![], false).unwrap();
        let (_spec, end_steps) = coord.complete_handoff(ts + 500, tok, &reg, &format!("{}", idx + 2)).unwrap();
        steps.extend(end_steps);
        let res = daemon.dispatch(DaemonEvent::SwitchSteps { steps, scale_percent: scale }, &mut host);
        let report = res.reconnect_report.expect("reconnect report");
        assert_eq!(report.from_desktop, from);
        assert_eq!(report.to_desktop, to);
        assert!(report.preserved_windows);
        assert_eq!(report.tray_items_reregistered, 1);
    }

    assert_eq!(daemon.active_desktop(), "poly");
    assert_eq!(daemon.wayland.compositor(), CompositorKind::PolyDesktop);
    assert_eq!(daemon.stats().live_windows, 1);
    assert_eq!(daemon.stats().switch_count, 3);
    assert_eq!(daemon.reconnect_history[0].to_compositor, CompositorKind::GnomeMutter);
    assert_eq!(daemon.reconnect_history[1].to_compositor, CompositorKind::KdeKWin);
    assert_eq!(
        daemon.wayland.window(win).unwrap().binding.as_ref().unwrap().decoration_mode,
        DecorationMode::ServerSide
    );
}
