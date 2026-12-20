//! End-to-end host integration tests for `poly-greeter`:
//! - session discovery (Poly default, GNOME, KDE Plasma)
//! - last-choice persistence across supervisor reload
//! - quick-switch handoff sequence: drop master -> ungrab input ->
//!   spawn foreign session + `poly-foreign-bridged` -> exit ->
//!   stop bridge -> reacquire master -> regrab input.

use poly_greeter::{
    GreeterAction, GreeterBackend, GreeterSupervisor, MemoryBackend, PASSWD_PATH, SHADOW_PATH, SWITCH_TOKEN_PATH,
    SessionHandoffHooks, execute_session_handoff,
};
use poly_installer::crypt::sha512_crypt;
use poly_session::config::{SYSTEM_SESSION_CONF, UserSessionConfig};
use poly_session::prefs_sync::POLY_SHELL_CONF_REL;
use poly_session::switch::{LaunchSpec, SwitchRequest};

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

#[derive(Default)]
struct RecordingHandoffHooks {
    events: Vec<String>,
}

impl SessionHandoffHooks for RecordingHandoffHooks {
    fn drop_drm_master(&mut self) -> Result<(), String> {
        self.events.push(String::from("drop_drm_master"));
        Ok(())
    }

    fn ungrab_input(&mut self) -> Result<(), String> {
        self.events.push(String::from("ungrab_input"));
        Ok(())
    }

    fn spawn_session(&mut self, spec: &LaunchSpec) -> Result<(), String> {
        self.events.push(format!("spawn_session:{}", spec.desktop_id));
        Ok(())
    }

    fn spawn_bridge(&mut self, desktop_id: &str, home: &str) -> Result<(), String> {
        self.events.push(format!("spawn_bridge:{desktop_id}:{home}"));
        Ok(())
    }

    fn wait_session_exit(&mut self) -> Result<(), String> {
        self.events.push(String::from("wait_session_exit"));
        Ok(())
    }

    fn stop_bridge(&mut self) -> Result<(), String> {
        self.events.push(String::from("stop_bridge"));
        Ok(())
    }

    fn acquire_drm_master(&mut self) -> Result<(), String> {
        self.events.push(String::from("acquire_drm_master"));
        Ok(())
    }

    fn regrab_input(&mut self) -> Result<(), String> {
        self.events.push(String::from("regrab_input"));
        Ok(())
    }
}

fn setup_backend() -> MemoryBackend {
    let hash = sha512_crypt(b"poly-pass-123", "e2esalt1", Some(1_000)).unwrap();
    let mut backend = MemoryBackend::new();
    backend.clock_ns = 10_000_000_000;
    backend.insert_file(PASSWD_PATH, "root:x:0:0:root:/root:/bin/sh\npoly:x:1000:1000:Poly:/home/poly:/bin/bash\n");
    backend.insert_file(SHADOW_PATH, format!("root:*:20000:0:99999:7:::\npoly:{hash}:20000:0:99999:7:::\n"));
    backend.insert_file(SYSTEM_SESSION_CONF, "default-session=poly\n");
    backend.insert_file(
        format!("/home/poly/{POLY_SHELL_CONF_REL}"),
        "locale=en_US.UTF-8\nkeyboard=us\ntimezone=UTC\nscale=100\n",
    );
    backend.add_wayland_session("poly.desktop", POLY_DESKTOP);
    backend.add_wayland_session("gnome.desktop", GNOME_DESKTOP);
    backend.add_wayland_session("plasma.desktop", PLASMA_DESKTOP);
    backend
}

#[test]
fn greeter_discovers_sessions_persists_last_choice_and_runs_full_handoff_sequence() {
    let mut backend = setup_backend();
    let mut supervisor = GreeterSupervisor::load(&backend);

    // 1. Session discovery lists Poly Desktop first (default), then GNOME and KDE Plasma.
    let vm = supervisor.form.view_model();
    let ids: Vec<&str> = vm.sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["poly", "gnome", "plasma"]);
    assert!(vm.sessions[0].is_default);
    assert_eq!(vm.selected_session_id, "poly");

    // 2. Interactive login into Poly Desktop succeeds without starting poly-foreign-bridged.
    supervisor.form.set_password("poly-pass-123");
    let poly_outcome = supervisor.submit_interactive_login(&mut backend, "1").unwrap();
    let mut hooks = RecordingHandoffHooks::default();
    let poly_report = execute_session_handoff(&poly_outcome, &mut hooks).unwrap();
    assert!(!poly_report.foreign_session);
    assert!(!poly_report.bridge_started);
    assert_eq!(
        hooks.events,
        [
            "drop_drm_master",
            "ungrab_input",
            "spawn_session:poly",
            "wait_session_exit",
            "acquire_drm_master",
            "regrab_input",
        ]
    );

    // 3. Quick-switch Poly -> GNOME spawns foreign session + poly-foreign-bridged,
    //    stops the bridge on logout, and reacquires DRM master + input grab.
    let req = SwitchRequest::new(1000, 1000, "poly", "/home/poly", "poly", "gnome", true, backend.clock_ns, "sw-gnome");
    backend.insert_file(SWITCH_TOKEN_PATH, req.to_text());
    backend.clock_ns += 1_000_000_000;
    let gnome_outcome = supervisor.try_quick_switch(&mut backend, Some("sw-gnome"), "2").unwrap().unwrap();
    assert!(gnome_outcome.via_quick_switch);
    assert!(backend.read_file(SWITCH_TOKEN_PATH).is_none());

    hooks.events.clear();
    let gnome_report = execute_session_handoff(&gnome_outcome, &mut hooks).unwrap();
    assert!(gnome_report.foreign_session);
    assert!(gnome_report.bridge_started);
    assert!(gnome_report.drm_reacquired);
    assert!(gnome_report.input_regrabbed);
    assert_eq!(
        hooks.events,
        [
            "drop_drm_master",
            "ungrab_input",
            "spawn_session:gnome",
            "spawn_bridge:gnome:/home/poly",
            "wait_session_exit",
            "stop_bridge",
            "acquire_drm_master",
            "regrab_input",
        ]
    );

    // 4. Reloading supervisor remembers GNOME as poly's last choice.
    let reloaded = GreeterSupervisor::load(&backend);
    assert_eq!(reloaded.form.view_model().selected_session_id, "gnome");
    let pref = backend.read_file(&UserSessionConfig::path_for("poly")).unwrap();
    assert_eq!(UserSessionConfig::parse(&pref).last_session.as_deref(), Some("gnome"));

    // 5. Switch to KDE Plasma via UI dropdown and verify persistence + bridge handoff.
    let mut plasma_sup = reloaded;
    plasma_sup.form.apply(GreeterAction::SelectSession("plasma".into()));
    plasma_sup.form.set_password("poly-pass-123");
    let plasma_outcome = plasma_sup.submit_interactive_login(&mut backend, "3").unwrap();
    hooks.events.clear();
    let plasma_report = execute_session_handoff(&plasma_outcome, &mut hooks).unwrap();
    assert!(plasma_report.foreign_session);
    assert!(plasma_report.bridge_started);
    assert_eq!(
        hooks.events,
        [
            "drop_drm_master",
            "ungrab_input",
            "spawn_session:plasma",
            "spawn_bridge:plasma:/home/poly",
            "wait_session_exit",
            "stop_bridge",
            "acquire_drm_master",
            "regrab_input",
        ]
    );

    let reloaded_again = GreeterSupervisor::load(&backend);
    assert_eq!(reloaded_again.form.view_model().selected_session_id, "plasma");
}
