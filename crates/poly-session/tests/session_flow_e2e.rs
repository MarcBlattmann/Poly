//! End-to-end host integration test for `poly-session`:
//! probes `/usr/share/wayland-sessions/*.desktop` (Poly default, GNOME, Plasma),
//! verifies chooser last-choice persistence, and drives a full quick-switch
//! cycle through `SwitchCoordinator`.

use poly_session::catalog::{probe_catalog, registry_from_catalog, validate_session_desktop};
use poly_session::chooser::{ChooserState, UserAccount};
use poly_session::config::{SystemSessionConfig, UserSessionConfig};
use poly_session::session::SessionKind;
use poly_session::switch::{SwitchCoordinator, SwitchPhase, SwitchRequest, SwitchStep};

const POLY_DESKTOP: &str = "\
[Desktop Entry]
Type=Application
Name=Poly Desktop
Comment=Poly's native desktop environment
Exec=/bin/poly-compositor --desktop
DesktopNames=Poly
";

const GNOME_DESKTOP: &str = "\
[Desktop Entry]
Type=Application
Name=GNOME
Comment=Minimal GNOME Wayland session
Exec=/usr/bin/gnome-session
TryExec=/usr/bin/gnome-session
DesktopNames=GNOME
";

const PLASMA_DESKTOP: &str = "\
[Desktop Entry]
Type=Application
Name=KDE Plasma
Comment=Minimal KDE Plasma Wayland session
Exec=/usr/bin/startplasma-wayland
TryExec=/usr/bin/startplasma-wayland
DesktopNames=KDE
";

#[test]
fn catalog_discovery_chooser_persistence_and_switch_cycle_end_to_end() {
    let entries =
        [("poly.desktop", POLY_DESKTOP), ("gnome.desktop", GNOME_DESKTOP), ("plasma.desktop", PLASMA_DESKTOP)];
    for (file, content) in entries {
        validate_session_desktop(file, content, SessionKind::Wayland).unwrap();
    }

    let statuses = probe_catalog(&entries);
    assert_eq!(statuses.len(), 6);
    assert!(statuses[..3].iter().all(|s| s.state.is_usable()));
    assert!(statuses[3..].iter().all(|s| s.state == poly_session::catalog::DesktopState::NotInstalled));

    let reg = registry_from_catalog(&entries);
    let sys_cfg = SystemSessionConfig::parse("default-session=poly\n");
    let mut user_prefs = UserSessionConfig::parse("");
    let user = UserAccount {
        name: String::from("poly"),
        uid: 1000,
        gid: 1000,
        home: String::from("/home/poly"),
        prefs: user_prefs.clone(),
    };
    let mut chooser = ChooserState::new(reg.clone(), sys_cfg, vec![user]);
    assert_eq!(chooser.selected_session_id, "poly");

    chooser.select_session("plasma");
    user_prefs.record_login(&chooser.selected_session_id);
    let round_tripped = UserSessionConfig::parse(&user_prefs.to_text());
    assert_eq!(round_tripped.last_session.as_deref(), Some("plasma"));

    let mut coord = SwitchCoordinator::new();
    let req = SwitchRequest::new(1000, 1000, "poly", "/home/poly", "poly", "plasma", true, 5_000, "tok-plasma");
    let begin = coord.begin(req, &reg, vec![], false).unwrap();
    assert!(begin.iter().any(|s| matches!(s, SwitchStep::WriteHandoffToken { mode: 0o600, .. })));
    let (spec, finish) = coord.complete_handoff(6_000, "tok-plasma", &reg, "10").unwrap();
    assert_eq!(coord.phase(), SwitchPhase::Complete);
    assert_eq!(spec.desktop_id, "plasma");
    assert!(finish.iter().any(|s| matches!(s, SwitchStep::ReleaseDrmMaster { seat, vtnr: 1 } if seat == "seat0")));
    assert!(finish.iter().any(|s| matches!(s, SwitchStep::RemoveHandoffToken { .. })));
    assert!(finish.iter().any(|s| matches!(s, SwitchStep::SpawnSession(_))));
}
