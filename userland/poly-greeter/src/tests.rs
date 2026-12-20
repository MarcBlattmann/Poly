use super::*;
use alloc::string::String;
use alloc::vec::Vec;
use poly_installer::crypt::sha512_crypt;
use poly_session::config::{SYSTEM_SESSION_CONF, TicketError, UserSessionConfig};
use poly_session::prefs_sync::{
    GNOME_DCONF_KEYFILE_REL, KDE_KWINRC_REL, KDE_KXKBRC_REL, KDE_PLASMA_LOCALERC_REL, POLY_SHELL_CONF_REL,
    USER_LOCALE_CONF_REL, parse_gnome_dconf_keyfile, parse_kde_kwinrc_scale, parse_kde_kxkbrc, parse_kde_localerc,
    parse_locale_conf,
};
use poly_session::switch::{DEFAULT_SWITCH_TTL_NS, SwitchError, SwitchRequest};

const GNOME_DESKTOP: &str = "\
[Desktop Entry]
Name=GNOME
Comment=Minimal GNOME Wayland session
Exec=/usr/bin/gnome-session
TryExec=/usr/bin/gnome-session
Type=Application
DesktopNames=GNOME
";

const PLASMA_DESKTOP: &str = "\
[Desktop Entry]
Name=KDE Plasma
Comment=Minimal KDE Plasma Wayland session
Exec=/usr/bin/startplasma-wayland
TryExec=/usr/bin/startplasma-wayland
Type=Application
DesktopNames=KDE
";

fn env_get<'a>(env: &'a [(String, String)], key: &str) -> Option<&'a str> {
    env.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn fixture_backend(poly_pw: &str, alice_pw: &str) -> MemoryBackend {
    let poly_hash = sha512_crypt(poly_pw.as_bytes(), "saltsalt", Some(1_000)).unwrap();
    let alice_hash = sha512_crypt(alice_pw.as_bytes(), "aliceslt", Some(1_000)).unwrap();

    let mut backend = MemoryBackend::new();
    backend.clock_ns = 1_000_000_000;
    backend.insert_file(
        PASSWD_PATH,
        "\
root:x:0:0:root:/root:/bin/sh
daemon:x:1:1:daemon:/usr/sbin:/usr/sbin/nologin
nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin
poly:x:1000:1000:Poly User:/home/poly:/bin/bash
alice:x:1001:1001:Alice:/home/alice:/bin/bash
locked:x:1002:1002:Locked User:/home/locked:/bin/bash
",
    );
    backend.insert_file(
        SHADOW_PATH,
        alloc::format!(
            "\
root:*:20000:0:99999:7:::
poly:{poly_hash}:20000:0:99999:7:::
alice:{alice_hash}:20000:0:99999:7:::
locked:!:20000:0:99999:7:::
"
        ),
    );
    backend.insert_file(
        DEFAULT_GROUP_PATH,
        "\
root:x:0:
sudo:x:27:poly
audio:x:29:poly,alice
video:x:44:poly,alice
input:x:104:poly
render:x:105:poly
",
    );
    backend.insert_file(SYSTEM_SESSION_CONF, "default-session=poly\n");
    backend.insert_file(UserSessionConfig::path_for("alice"), "last-session=plasma\n");
    backend.insert_file(
        alloc::format!("/home/poly/{POLY_SHELL_CONF_REL}"),
        "\
theme=dark
wallpaper=alpine-peak
locale=de_CH.UTF-8
keyboard=de-ch
timezone=Europe/Zurich
scale=150
",
    );
    backend.insert_file(
        alloc::format!("/home/poly/{GNOME_DCONF_KEYFILE_REL}"),
        "[org/gnome/desktop/interface]\ncolor-scheme='prefer-dark'\n",
    );
    backend.insert_file(alloc::format!("/home/poly/{KDE_KWINRC_REL}"), "[Plugins]\nblurEnabled=true\n");
    backend.add_wayland_session("gnome.desktop", GNOME_DESKTOP);
    backend.add_wayland_session("plasma.desktop", PLASMA_DESKTOP);
    backend
}

#[test]
fn shadow_parser_and_sha512_verification() {
    let hash = sha512_crypt(b"correct-horse", "testsalt", Some(1_000)).unwrap();
    let shadow = alloc::format!(
        "\
# comment
root:*:20000:0:99999:7:::
locked:!$6$abc$def:20000:0:99999:7:::
empty::20000:0:99999:7:::
poly:{hash}:20000:0:99999:7:::
"
    );
    let parsed = parse_shadow(&shadow);
    assert_eq!(parsed.len(), 4);
    assert!(verify_user_password(&shadow, "poly", "correct-horse"));
    assert!(!verify_user_password(&shadow, "poly", "wrong-horse"));
    assert!(!verify_user_password(&shadow, "root", ""));
    assert!(!verify_user_password(&shadow, "locked", "anything"));
    assert!(!verify_user_password(&shadow, "empty", ""));
    assert!(!verify_user_password(&shadow, "ghost", "correct-horse"));
}

#[test]
fn interactive_login_checks_shadow_and_defaults_to_poly_desktop() {
    let mut backend = fixture_backend("poly-secret", "alice-secret");
    let mut supervisor = GreeterSupervisor::load(&backend);

    // Alpine Shell UI model defaults to Poly Desktop for the first human user.
    let vm = supervisor.form.view_model();
    assert!(vm.can_submit);
    assert_eq!(vm.theme.ridge_bg, 0x20_20_20);
    assert_eq!(vm.theme.ui_font, "Geist");
    assert_eq!(vm.selected_user_name.as_deref(), Some("poly"));
    assert_eq!(vm.selected_session_id, "poly");
    assert_eq!(vm.selected_session_name, "Poly Desktop");
    assert_eq!(vm.sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["poly", "gnome", "plasma"]);
    assert!(vm.sessions[0].is_default);

    // Switching user picker to alice restores her remembered KDE Plasma session.
    supervisor.form.apply(GreeterAction::SelectUser(1));
    assert_eq!(supervisor.form.view_model().selected_session_id, "plasma");
    supervisor.form.apply(GreeterAction::SelectUser(0));
    assert_eq!(supervisor.form.view_model().selected_session_id, "poly");

    // Wrong password fails, clears password buffer, and surfaces an error message.
    supervisor.form.apply(GreeterAction::Focus(FocusField::PasswordInput));
    for ch in "bad-pw".chars() {
        supervisor.form.apply(GreeterAction::TypeChar(ch));
    }
    assert_eq!(supervisor.form.view_model().password_len, 6);
    assert_eq!(supervisor.form.view_model().masked_password.chars().count(), 6);
    assert!(supervisor.form.apply(GreeterAction::Submit));
    assert_eq!(supervisor.submit_interactive_login(&mut backend, "2"), Err(GreeterError::InvalidCredentials));
    assert_eq!(supervisor.form.password(), "");
    assert!(supervisor.form.view_model().error.is_some());

    // Valid password logs into Poly Desktop with clean Wayland env + synced shell.conf.
    supervisor.form.set_password("poly-secret");
    let outcome = supervisor.submit_interactive_login(&mut backend, "2").unwrap();
    assert!(!outcome.via_quick_switch);
    assert_eq!(outcome.user, "poly");
    assert_eq!(outcome.launch_spec.desktop_id, "poly");
    assert_eq!(outcome.launch_spec.argv, ["poly-compositor", "--desktop"]);
    assert!(!outcome.launch_spec.skip_password_once);
    assert_eq!(env_get(&outcome.launch_spec.env, "XDG_SESSION_TYPE"), Some("wayland"));
    assert_eq!(env_get(&outcome.launch_spec.env, "XDG_CURRENT_DESKTOP"), Some("Poly"));
    assert_eq!(env_get(&outcome.launch_spec.env, "XDG_RUNTIME_DIR"), Some("/run/user/1000"));
    assert_eq!(env_get(&outcome.launch_spec.env, "DBUS_SESSION_BUS_ADDRESS"), Some("unix:path=/run/user/1000/bus"));
    assert_eq!(env_get(&outcome.launch_spec.env, "LANG"), Some("de_CH.UTF-8"));
    assert_eq!(env_get(&outcome.launch_spec.env, "TZ"), Some("Europe/Zurich"));
    assert!(!outcome.launch_spec.env.iter().any(|(k, _)| k == "KDE_FULL_SESSION" || k == "GDK_BACKEND"));
    assert_eq!(supervisor.form.password(), "");
    // Persisted last_session.
    let saved_pref = backend.read_file(&UserSessionConfig::path_for("poly")).unwrap();
    assert_eq!(UserSessionConfig::parse(&saved_pref).last_session.as_deref(), Some("poly"));
    // Text summary includes session list.
    assert!(supervisor.form.render_text_summary().contains("Poly Desktop (poly) [default]"));
}

#[test]
fn locked_account_is_rejected_even_with_empty_password() {
    let mut backend = fixture_backend("poly-secret", "alice-secret");
    let mut supervisor = GreeterSupervisor::load(&backend);
    supervisor.form.apply(GreeterAction::SelectUser(2));
    assert_eq!(supervisor.form.view_model().selected_user_name.as_deref(), Some("locked"));
    supervisor.form.set_password("");
    assert_eq!(supervisor.submit_interactive_login(&mut backend, "9"), Err(GreeterError::InvalidCredentials));
}

#[test]
fn quick_switch_bypasses_password_once_syncs_gnome_and_rejects_reuse_or_expiry() {
    let mut backend = fixture_backend("poly-secret", "alice-secret");
    let req = SwitchRequest::new(1000, 1000, "poly", "/home/poly", "poly", "gnome", true, backend.clock_ns, "tok-once");
    backend.insert_file(SWITCH_TOKEN_PATH, req.to_text());

    let mut supervisor = GreeterSupervisor::load(&backend);
    backend.clock_ns += 5_000_000_000; // 5 s later, well inside 30 s TTL.

    let outcome = supervisor.try_quick_switch(&mut backend, Some("tok-once"), "5").unwrap().unwrap();
    assert!(outcome.via_quick_switch);
    assert_eq!(outcome.user, "poly");
    assert_eq!(outcome.launch_spec.desktop_id, "gnome");
    assert_eq!(outcome.launch_spec.argv, ["/usr/bin/gnome-session"]);
    assert!(outcome.launch_spec.skip_password_once);
    assert!(outcome.launch_spec.preserve_windows_apps);
    assert_eq!(outcome.launch_spec.teardown_from_session.as_deref(), Some("poly"));
    assert_eq!(env_get(&outcome.launch_spec.env, "XDG_SESSION_TYPE"), Some("wayland"));
    assert_eq!(env_get(&outcome.launch_spec.env, "XDG_CURRENT_DESKTOP"), Some("GNOME"));
    assert_eq!(env_get(&outcome.launch_spec.env, "XDG_RUNTIME_DIR"), Some("/run/user/1000"));
    assert_eq!(env_get(&outcome.launch_spec.env, "DBUS_SESSION_BUS_ADDRESS"), Some("unix:path=/run/user/1000/bus"));
    assert_eq!(env_get(&outcome.launch_spec.env, "GDK_BACKEND"), Some("wayland,x11"));
    assert_eq!(env_get(&outcome.launch_spec.env, "LANG"), Some("de_CH.UTF-8"));
    assert_eq!(env_get(&outcome.launch_spec.env, "TZ"), Some("Europe/Zurich"));

    // One-shot token file was removed.
    assert!(backend.read_file(SWITCH_TOKEN_PATH).is_none());

    // Shared preferences synced to GNOME while preserving theme.
    let dconf = backend.read_file(&alloc::format!("/home/poly/{GNOME_DCONF_KEYFILE_REL}")).unwrap();
    assert!(dconf.contains("color-scheme='prefer-dark'"));
    let parsed_dconf = parse_gnome_dconf_keyfile(&dconf);
    assert_eq!(parsed_dconf.locale, "de_CH.UTF-8");
    assert_eq!(parsed_dconf.keyboard_layout, "de-ch");
    assert_eq!(parsed_dconf.scale_percent, 150);
    let locale_conf = backend.read_file(&alloc::format!("/home/poly/{USER_LOCALE_CONF_REL}")).unwrap();
    assert_eq!(parse_locale_conf(&locale_conf).as_deref(), Some("de_CH.UTF-8"));

    // Replaying the same token (even if re-written to disk) is strictly rejected!
    backend.insert_file(SWITCH_TOKEN_PATH, req.to_text());
    assert_eq!(
        supervisor.try_quick_switch(&mut backend, Some("tok-once"), "6"),
        Err(GreeterError::SwitchRejected(SwitchError::Ticket(TicketError::AlreadyConsumed)))
    );
    assert!(backend.read_file(SWITCH_TOKEN_PATH).is_none());

    // An expired token is rejected and purged immediately.
    let expired =
        SwitchRequest::new(1000, 1000, "poly", "/home/poly", "gnome", "plasma", true, backend.clock_ns, "tok-old");
    backend.insert_file(SWITCH_TOKEN_PATH, expired.to_text());
    backend.clock_ns += DEFAULT_SWITCH_TTL_NS + 1;
    assert_eq!(
        supervisor.try_quick_switch(&mut backend, Some("tok-old"), "7"),
        Err(GreeterError::SwitchRejected(SwitchError::Ticket(TicketError::Expired)))
    );
    assert!(backend.read_file(SWITCH_TOKEN_PATH).is_none());

    // Wrong candidate token is rejected without consuming valid token.
    let wrong =
        SwitchRequest::new(1000, 1000, "poly", "/home/poly", "gnome", "plasma", true, backend.clock_ns, "tok-fresh");
    backend.insert_file(SWITCH_TOKEN_PATH, wrong.to_text());
    assert_eq!(
        supervisor.try_quick_switch(&mut backend, Some("bad-guess"), "8"),
        Err(GreeterError::SwitchRejected(SwitchError::Ticket(TicketError::InvalidToken)))
    );
    assert!(backend.read_file(SWITCH_TOKEN_PATH).is_some());
}

#[test]
fn interactive_plasma_login_syncs_kde_prefs_and_sets_plasma_env() {
    let mut backend = fixture_backend("poly-secret", "alice-secret");
    let mut supervisor = GreeterSupervisor::load(&backend);

    // Choose KDE Plasma through the dropdown UI actions.
    assert!(!supervisor.form.apply(GreeterAction::ToggleSessionMenu));
    assert!(supervisor.form.view_model().session_menu_open);
    assert!(!supervisor.form.apply(GreeterAction::SelectSession("plasma".into())));
    assert!(!supervisor.form.view_model().session_menu_open);
    assert_eq!(supervisor.form.view_model().selected_session_name, "KDE Plasma");

    supervisor.form.set_password("poly-secret");
    let outcome = supervisor.submit_interactive_login(&mut backend, "4").unwrap();
    assert_eq!(outcome.launch_spec.desktop_id, "plasma");
    assert_eq!(outcome.launch_spec.argv, ["/usr/bin/startplasma-wayland"]);
    assert_eq!(env_get(&outcome.launch_spec.env, "XDG_SESSION_TYPE"), Some("wayland"));
    assert_eq!(env_get(&outcome.launch_spec.env, "XDG_CURRENT_DESKTOP"), Some("KDE"));
    assert_eq!(env_get(&outcome.launch_spec.env, "KDE_FULL_SESSION"), Some("true"));
    assert_eq!(env_get(&outcome.launch_spec.env, "KDE_SESSION_VERSION"), Some("6"));
    assert_eq!(env_get(&outcome.launch_spec.env, "QT_QPA_PLATFORM"), Some("wayland;xcb"));
    assert_eq!(env_get(&outcome.launch_spec.env, "XDG_RUNTIME_DIR"), Some("/run/user/1000"));
    assert_eq!(env_get(&outcome.launch_spec.env, "DBUS_SESSION_BUS_ADDRESS"), Some("unix:path=/run/user/1000/bus"));
    assert_eq!(env_get(&outcome.launch_spec.env, "LANG"), Some("de_CH.UTF-8"));
    assert_eq!(env_get(&outcome.launch_spec.env, "TZ"), Some("Europe/Zurich"));

    // KDE config files updated while preserving unrelated KWin plugins.
    let kxkb = backend.read_file(&alloc::format!("/home/poly/{KDE_KXKBRC_REL}")).unwrap();
    assert_eq!(parse_kde_kxkbrc(&kxkb), Some(("ch".into(), "".into())));
    let localerc = backend.read_file(&alloc::format!("/home/poly/{KDE_PLASMA_LOCALERC_REL}")).unwrap();
    assert_eq!(parse_kde_localerc(&localerc).as_deref(), Some("de_CH.UTF-8"));
    let kwinrc = backend.read_file(&alloc::format!("/home/poly/{KDE_KWINRC_REL}")).unwrap();
    assert!(kwinrc.contains("blurEnabled=true"));
    assert_eq!(parse_kde_kwinrc_scale(&kwinrc), Some(150));
}

#[test]
fn quick_switch_missing_file_returns_none_and_malformed_is_purged() {
    let mut backend = fixture_backend("poly-secret", "alice-secret");
    let mut supervisor = GreeterSupervisor::load(&backend);
    assert_eq!(supervisor.try_quick_switch(&mut backend, None, "1"), Ok(None));

    backend.insert_file(SWITCH_TOKEN_PATH, "not-a-valid-handoff-file\n");
    assert_eq!(
        supervisor.try_quick_switch(&mut backend, None, "1"),
        Err(GreeterError::SwitchRejected(SwitchError::Malformed))
    );
    assert!(backend.read_file(SWITCH_TOKEN_PATH).is_none());
}

#[test]
fn login_sets_non_root_uid_gid_groups_cross_world_profiles_and_locale_env() {
    let mut backend = fixture_backend("poly-secret", "alice-secret");
    let mut supervisor = GreeterSupervisor::load(&backend);
    supervisor.form.set_password("poly-secret");
    let outcome = supervisor.submit_interactive_login(&mut backend, "9").unwrap();

    assert_eq!(outcome.uid, 1000);
    assert_eq!(outcome.gid, 1000);
    assert_eq!(outcome.launch_spec.uid, 1000);
    assert_eq!(outcome.launch_spec.gid, 1000);
    assert!(outcome.supplementary_gids.contains(&27));
    assert!(outcome.supplementary_gids.contains(&44));
    assert!(outcome.supplementary_gids.contains(&104));
    assert!(outcome.supplementary_gids.contains(&105));
    assert_eq!(outcome.launch_spec.supplementary_gids, outcome.supplementary_gids);
    assert_eq!(outcome.windows_profile, "C:\\Users\\poly");
    assert_eq!(outcome.macos_home, "/Users/poly");

    assert_eq!(env_get(&outcome.launch_spec.env, "USERNAME"), Some("poly"));
    assert_eq!(env_get(&outcome.launch_spec.env, "USERPROFILE"), Some("C:\\Users\\poly"));
    assert_eq!(env_get(&outcome.launch_spec.env, "MACOS_HOME"), Some("/Users/poly"));
    assert_eq!(env_get(&outcome.launch_spec.env, "LANG"), Some("de_CH.UTF-8"));
    assert_eq!(env_get(&outcome.launch_spec.env, "LC_ALL"), Some("de_CH.UTF-8"));
    assert_eq!(env_get(&outcome.launch_spec.env, "XKB_DEFAULT_LAYOUT"), Some("ch"));
    assert_eq!(env_get(&outcome.launch_spec.env, "TZ"), Some("Europe/Zurich"));
}
