//! Host UI tests driving the 6-step `SetupWizardApp` over `MemoryFramebuffer`.

use crate::view::{Host, InstallState, SIZE, SetupWizardApp, TextField};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use poly_app::{App, AppEvent, Cx, KeyInput, Mods, Ui};
use poly_input::key::Key;
use poly_installer::{
    BlockDeviceInfo, BrowserChoice, DesktopChoice, InstallLogEntry, InstallPlan, InstallReport, InstallRunner,
    InstallerStep, MemoryBackend,
};
use poly_shell::draw::Fonts;
use poly_wayland::compose::{MemoryFramebuffer, Scale};

struct FakeHost {
    disks: Vec<BlockDeviceInfo>,
    rebooted: bool,
    ran_plan: bool,
}

impl FakeHost {
    fn new() -> Self {
        FakeHost {
            disks: vec![BlockDeviceInfo {
                path: String::from("/dev/nvme0n1"),
                model: String::from("Poly Test SSD"),
                size_bytes: 32 * 1024 * 1024 * 1024,
                sector_size: 512,
                removable: false,
                is_install_medium: false,
            }],
            rebooted: false,
            ran_plan: false,
        }
    }
}

impl Host for FakeHost {
    fn enumerate_disks(&mut self) -> Vec<BlockDeviceInfo> {
        self.disks.clone()
    }

    fn execute_install(
        &mut self,
        plan: &InstallPlan,
        on_progress: &mut dyn FnMut(&InstallLogEntry),
    ) -> Result<InstallReport, String> {
        self.ran_plan = true;
        let mut backend = MemoryBackend::new(plan.gpt.total_bytes);
        InstallRunner::execute(plan, &mut backend, |e| on_progress(e)).map_err(|e| alloc::format!("{e}"))
    }

    fn reboot(&mut self) {
        self.rebooted = true;
    }
}

fn empty_ui() -> Ui {
    Ui::new(Fonts { sans: None, medium: None, semibold: None, display: None, mono: None, display_bold: None })
}

fn key_ev(key: Key, ch: Option<char>) -> AppEvent {
    AppEvent::Key(KeyInput { code: 0, key: Some(key), ch, pressed: true, repeat: false, mods: Mods::default() })
}

#[test]
fn wizard_ui_draws_and_completes_all_six_steps() {
    let mut app = SetupWizardApp::new(Box::new(FakeHost::new()));
    let ui = empty_ui();
    let mut fb = MemoryFramebuffer::new(SIZE.0 as u32, SIZE.1 as u32);
    let mut cx = Cx::default();

    app.event(AppEvent::Resized { width: SIZE.0, height: SIZE.1, scale: Scale::ONE }, &mut cx);
    app.draw(&mut fb, &ui, true);
    assert_eq!(app.wizard.step, InstallerStep::LanguageKeyboard);

    // Step 1 -> Step 2 (Disk)
    app.event(key_ev(Key::Enter, None), &mut cx);
    app.draw(&mut fb, &ui, true);
    assert_eq!(app.wizard.step, InstallerStep::Disk);

    // Without wipe confirmation, Next shows error and stays on Disk.
    app.event(key_ev(Key::Enter, None), &mut cx);
    assert_eq!(app.wizard.step, InstallerStep::Disk);
    assert!(app.error.is_some());

    app.wizard.wipe_confirmed = true;
    app.event(key_ev(Key::Enter, None), &mut cx);
    app.draw(&mut fb, &ui, true);
    assert_eq!(app.wizard.step, InstallerStep::UserAccount);

    // Type username via keyboard events.
    assert_eq!(app.focused, Some(TextField::Username));
    for ch in "alice".chars() {
        app.event(key_ev(Key::A, Some(ch)), &mut cx);
    }
    assert_eq!(app.wizard.user.username, "alice");
    app.wizard.user.full_name = String::from("Alice Doe");
    app.wizard.user.password = String::from("SecurePass1!");
    app.wizard.user.password_confirm = String::from("SecurePass1!");

    // Step 3 -> Step 4 (Desktop)
    app.event(key_ev(Key::Enter, None), &mut cx);
    app.draw(&mut fb, &ui, true);
    assert_eq!(app.wizard.step, InstallerStep::Desktop);
    assert_eq!(app.wizard.primary_desktop, DesktopChoice::Poly);
    app.wizard.toggle_desktop(DesktopChoice::Gnome);

    // Step 4 -> Step 5 (Browser)
    app.event(key_ev(Key::Enter, None), &mut cx);
    app.draw(&mut fb, &ui, true);
    assert_eq!(app.wizard.step, InstallerStep::Browser);
    assert_eq!(app.wizard.browser, BrowserChoice::Chromium);

    // Step 5 -> Step 6 (Finish) -> Run install
    app.event(key_ev(Key::Enter, None), &mut cx);
    app.draw(&mut fb, &ui, true);
    assert_eq!(app.wizard.step, InstallerStep::Finish);

    app.event(key_ev(Key::Enter, None), &mut cx);
    app.draw(&mut fb, &ui, true);
    assert_eq!(app.state, InstallState::Done { reboot_ready: true });
    assert_eq!(app.progress_pct, 100);
    assert!(!app.log.is_empty());
}

#[test]
fn six_step_installer_dry_run_produces_complete_target_filesystem_plan() {
    use poly_installer::{InstallerWizard, validate_gpt, verify_sha512_crypt};

    let disk = BlockDeviceInfo {
        path: String::from("/dev/nvme0n1"),
        model: String::from("Poly NVMe DryRun"),
        size_bytes: 32 * 1024 * 1024 * 1024,
        sector_size: 512,
        removable: false,
        is_install_medium: false,
    };
    let mut wizard = InstallerWizard::with_devices(vec![disk]);

    // Step 1: Language & keyboard
    wizard.set_locale("de_CH.UTF-8").unwrap();
    wizard.set_keyboard("de-ch").unwrap();
    wizard.timezone = String::from("Europe/Zurich");
    wizard.next().unwrap();

    // Step 2: Disk
    wizard.select_disk(0).unwrap();
    wizard.wipe_confirmed = true;
    wizard.next().unwrap();

    // Step 3: User & password
    wizard.user.username = String::from("marc");
    wizard.user.full_name = String::from("Marc Blattmann");
    wizard.user.password = String::from("StrongPass#2026");
    wizard.user.password_confirm = String::from("StrongPass#2026");
    wizard.user.hostname = String::from("poly-workstation");
    wizard.next().unwrap();

    // Step 4: Desktop (keep Poly default, install GNOME & KDE Plasma side-by-side)
    wizard.toggle_desktop(DesktopChoice::Gnome);
    wizard.toggle_desktop(DesktopChoice::Plasma);
    wizard.set_primary_desktop(DesktopChoice::Plasma);
    wizard.next().unwrap();

    // Step 5: Browser
    wizard.browser = BrowserChoice::Firefox;
    wizard.next().unwrap();
    assert_eq!(wizard.step, InstallerStep::Finish);

    // Step 6: Execute dry-run plan against MemoryBackend + populate wayland-sessions
    let plan = InstallPlan::from_wizard_default(&wizard, "PolyDryRunSalt01").unwrap();
    let mut backend = MemoryBackend::new(plan.gpt.total_bytes);
    let mut events = Vec::new();
    let report = InstallRunner::execute(&plan, &mut backend, |e| events.push(e.clone())).unwrap();
    crate::ensure_wayland_session_entries(&plan, &mut backend).unwrap();

    // GPT + ESP + ext4 verified
    let parsed_gpt =
        validate_gpt(&backend.disk, plan.gpt.total_bytes, 512).expect("valid protective MBR + primary/backup GPT");
    assert_eq!(parsed_gpt.partitions.len(), 2);
    assert_eq!(backend.formats.len(), 2);
    assert_eq!(backend.formats[0].kind, "fat32");
    assert_eq!(backend.formats[0].label, "POLY_EFI");
    assert_eq!(backend.formats[1].kind, "ext4");
    assert_eq!(backend.formats[1].label, "POLY_ROOT");

    // Chosen default desktop + user shadow + fstab + mimeapps
    assert!(backend.read_text("/etc/poly/session.conf").unwrap().contains("default-session=plasma"));
    assert!(backend.read_text("/var/lib/poly/users/marc.conf").unwrap().contains("last-session=plasma"));
    let fstab = backend.read_text("/etc/fstab").unwrap();
    assert!(fstab.contains("/boot/efi"));
    assert!(fstab.contains("vfat"));
    assert!(fstab.contains("ext4"));

    let shadow = backend.read_text("/etc/shadow").unwrap();
    let marc_hash = shadow
        .lines()
        .find_map(|l| l.strip_prefix("marc:"))
        .and_then(|rest| rest.split(':').next())
        .expect("marc shadow entry");
    assert!(marc_hash.starts_with("$6$"));
    assert!(verify_sha512_crypt(b"StrongPass#2026", marc_hash));
    assert!(!verify_sha512_crypt(b"wrong-password", marc_hash));

    assert!(backend.read_text("/etc/xdg/mimeapps.list").unwrap().contains("firefox"));

    // /usr/share/wayland-sessions entries present for Poly, GNOME, and Plasma
    assert!(backend.read_text("/usr/share/wayland-sessions/poly.desktop").unwrap().contains("DesktopNames=Poly"));
    assert!(backend.read_text("/usr/share/wayland-sessions/gnome.desktop").unwrap().contains("DesktopNames=GNOME"));
    assert!(backend.read_text("/usr/share/wayland-sessions/plasma.desktop").unwrap().contains("DesktopNames=KDE"));

    assert!(report.reboot_ready);
    assert!(backend.synced);
    assert!(events.iter().any(|e| e.progress_pct == 100));
}
