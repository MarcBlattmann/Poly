//! The installer's window with a made-up system behind it: what it shows
//! for a package, the clicks and keys, the commands it runs one after the
//! other, the end.

use crate::view::{Host, InstallerApp, Pumped, SIZE, wrap};
use crate::{Request, absolute, parse_args, take_lines};
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;
use poly_app::{App, AppEvent, Cx, KeyInput, Mods, Ui};
use poly_input::key::Key;
use poly_pkg::installer::{Action, Installer, Phase, Plan, Removal, Step};
use poly_pkg::{ar, deb};
use poly_shell::draw::Text;
use poly_wayland::compose::MemoryFramebuffer;
use poly_wayland::compose::Scale;

/// The colour theme is one setting for the whole process: the tests that
/// switch it take turns, or one sees the other's colours.
static THEME: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// What the window did to the system, and what the system answers.
#[derive(Default)]
struct Fake {
    started: Vec<Vec<String>>,
    /// What the next looks at the running command give.
    script: Vec<Pumped>,
    changed: usize,
    opened: Vec<String>,
    reports: Vec<String>,
    refuse_start: bool,
    /// The AppImages whose files the window was asked to remove.
    deleted: Vec<String>,
    refuse_delete: bool,
    /// The AppImages installed (path, name) and run.
    placed: Vec<(String, String)>,
    ran: Vec<String>,
    refuse_place: bool,
    refuse_run: bool,
    /// Windows programs run and waited for, run without waiting, waits
    /// stopped; what the shortcuts gave; what an uninstall leaves.
    windows: Vec<Vec<String>>,
    programs: Vec<String>,
    stopped: usize,
    collected: Vec<(String, String, Option<String>)>,
    left: Vec<(String, String)>,
    forgot: Vec<Vec<(String, String)>>,
    /// MSI packages installed (path, name), wrapper extractions, and uninstalled (slug).
    msi_installed: Vec<(String, String)>,
    msi_wrapper_extracted: Vec<(String, String)>,
    msi_deleted: Vec<String>,
    refuse_msi_install: bool,
    refuse_msi_wrapper: bool,
    refuse_msi_delete: bool,
    /// macOS packages installed (path, name) and uninstalled (package_id, desktop_ids).
    mac_installed: Vec<(String, String)>,
    mac_deleted: Vec<(String, Vec<String>)>,
    refuse_mac_install: bool,
    refuse_mac_delete: bool,
}

struct FakeHost(Rc<RefCell<Fake>>);

impl Host for FakeHost {
    fn start(&mut self, argv: &[String]) -> Result<(), String> {
        if self.0.borrow().refuse_start {
            return Err("/usr/bin/apt-get: not found".into());
        }
        self.0.borrow_mut().started.push(argv.to_vec());
        Ok(())
    }

    fn handles(&self) -> Vec<(u32, u16)> {
        alloc::vec![(7, 1)]
    }

    fn pump(&mut self) -> Pumped {
        let mut f = self.0.borrow_mut();
        if f.script.is_empty() { Pumped::default() } else { f.script.remove(0) }
    }

    fn apps_of(&mut self, name: &str) -> Vec<(String, String, Option<String>)> {
        match name {
            "galculator" => {
                alloc::vec![("galculator.desktop".into(), "Galculator".into(), Some("galculator".into()))]
            }
            "neocalc" => {
                alloc::vec![(poly_pkg::rpm::desktop_id(name), "NeoCalc".into(), None)]
            }
            "org.example.Editor" => {
                alloc::vec![(poly_pkg::flatpak::desktop_id(name), "Example Editor".into(), None)]
            }
            other => panic!("unexpected apps_of({other})"),
        }
    }

    fn place_image(&mut self, path: &str, image: &poly_pkg::appimage::Image) -> Result<crate::view::Placed, String> {
        let mut f = self.0.borrow_mut();
        f.placed.push((path.into(), image.name.clone()));
        if f.refuse_place {
            Err("no space left".into())
        } else {
            Ok(crate::view::Placed {
                id: "poly-appimage-hello-pixels.desktop".into(),
                icon: Some("/h/icon.png".into()),
            })
        }
    }

    fn run_image(&mut self, path: &str) -> Result<(), String> {
        let mut f = self.0.borrow_mut();
        f.ran.push(path.into());
        if f.refuse_run { Err("exec format error".into()) } else { Ok(()) }
    }

    fn delete_image(&mut self, slug: &str) -> Result<(), String> {
        let mut f = self.0.borrow_mut();
        f.deleted.push(slug.into());
        if f.refuse_delete { Err("permission denied".into()) } else { Ok(()) }
    }

    fn run_windows(&mut self, argv: &[String]) -> Result<(), String> {
        self.0.borrow_mut().windows.push(argv.to_vec());
        Ok(())
    }

    fn stop_waiting(&mut self) {
        self.0.borrow_mut().stopped += 1;
    }

    fn collect_windows(&mut self) -> Vec<(String, String, Option<String>)> {
        self.0.borrow().collected.clone()
    }

    fn forget_windows(&mut self, apps: &[(String, String)]) -> Vec<(String, String)> {
        let mut f = self.0.borrow_mut();
        f.forgot.push(apps.to_vec());
        f.left.clone()
    }

    fn install_msi(
        &mut self,
        path: &str,
        msi: &poly_pkg::windows::msi::MsiInfo,
    ) -> Result<Vec<(String, String, Option<String>)>, String> {
        let mut f = self.0.borrow_mut();
        f.msi_installed.push((path.into(), msi.name.clone()));
        if f.refuse_msi_install {
            Err("corrupt cabinet".into())
        } else {
            Ok(alloc::vec![(
                "poly-windows-widget-studio.desktop".into(),
                msi.name.clone(),
                Some("/h/widget.png".into()),
            )])
        }
    }

    fn extract_msi_wrapper(
        &mut self,
        path: &str,
        msi: &poly_pkg::windows::msi::MsiInfo,
    ) -> Result<Vec<String>, String> {
        let mut f = self.0.borrow_mut();
        f.msi_wrapper_extracted.push((path.into(), msi.name.clone()));
        if f.refuse_msi_wrapper {
            Err("no space left".into())
        } else {
            Ok(alloc::vec![
                "/nt/c/Users/poly/AppData/Local/Temp/poly-msi-google-chrome/GoogleUpdateSetup.exe".into(),
                "/install".into(),
            ])
        }
    }

    fn delete_msi(&mut self, slug: &str) -> Result<(), String> {
        let mut f = self.0.borrow_mut();
        f.msi_deleted.push(slug.into());
        if f.refuse_msi_delete { Err("cannot remove file".into()) } else { Ok(()) }
    }

    fn install_mac(
        &mut self,
        path: &str,
        mac: &poly_pkg::macos::MacPackageInfo,
    ) -> Result<Vec<(String, String, Option<String>)>, String> {
        let mut f = self.0.borrow_mut();
        f.mac_installed.push((path.into(), mac.name.clone()));
        if f.refuse_mac_install {
            Err("invalid payload".into())
        } else {
            Ok(alloc::vec![(
                poly_pkg::macos::desktop_id(&mac.package_id),
                mac.name.clone(),
                Some("/Applications/HelloMac.app/Contents/Resources/hello.icns".into()),
            )])
        }
    }

    fn delete_mac(&mut self, package_id: &str, desktop_ids: &[String]) -> Result<(), String> {
        let mut f = self.0.borrow_mut();
        f.mac_deleted.push((package_id.into(), desktop_ids.to_vec()));
        if f.refuse_mac_delete { Err("receipt missing".into()) } else { Ok(()) }
    }

    fn run_program(&mut self, path: &str) -> Result<(), String> {
        self.0.borrow_mut().programs.push(path.into());
        Ok(())
    }

    fn apps_changed(&mut self) {
        self.0.borrow_mut().changed += 1;
    }

    fn open(&mut self, id: &str) {
        self.0.borrow_mut().opened.push(id.into());
    }

    fn report(&mut self, line: &str) {
        self.0.borrow_mut().reports.push(line.into());
    }
}

const CONTROL: &[u8] = b"Package: galculator\nVersion: 2.1.4-2\nArchitecture: amd64\n\
Maintainer: Debian QA Group <packages@qa.debian.org>\nInstalled-Size: 1297\n\
Depends: libc6 (>= 2.34), libgtk-3-0t64, libquadmath0\n\
Description: scientific calculator\n A GTK 3 calculator.\n";

fn app(unconfigured: usize, have_lists: bool) -> (InstallerApp, Rc<RefCell<Fake>>) {
    let deb = deb::build(&[("control", CONTROL)], &[("usr/bin/galculator", b"\x7fELF")]);
    let member = deb::control_member(&deb).unwrap();
    let control = ar::data(&deb, &member).unwrap();
    let mut model = Installer::new("/home/poly/Downloads/galculator_2.1.4-2_amd64.deb", Ok(&deb), Some(control));
    model.base_root(None, true, have_lists, unconfigured);
    let fake = Rc::new(RefCell::new(Fake::default()));
    (InstallerApp::new(model, Box::new(FakeHost(Rc::clone(&fake)))), fake)
}

fn ui() -> Ui {
    Ui { text: Text::new(None), scale: Scale::from_int(1) }
}

/// Draw the window (which lays the buttons out) and click the one for
/// `action`.
fn click(app: &mut InstallerApp, action: Action) -> Cx {
    let mut fb = MemoryFramebuffer::new(SIZE.0 as u32, SIZE.1 as u32);
    app.draw(&mut fb, &ui(), true);
    let (r, _) = app.button_rects(&ui()).into_iter().find(|(_, a)| *a == action).expect("the button is there");
    let (x, y) = (r.x + r.width / 2, r.y + r.height / 2);
    let mut cx = Cx::default();
    for pressed in [true, false] {
        let ev = AppEvent::Button { button: poly_app::BTN_LEFT, pressed, x, y, clicks: 1, mods: Mods::default() };
        app.event(ev, &mut cx);
    }
    cx
}

fn key(app: &mut InstallerApp, key: Key) -> Cx {
    let mut cx = Cx::default();
    let k = KeyInput { code: 0, key: Some(key), ch: None, mods: Mods::default(), pressed: true, repeat: false };
    app.event(AppEvent::Key(k), &mut cx);
    cx
}

fn ended(ok: bool, output: &[&str]) -> Pumped {
    Pumped {
        output: output.iter().map(ToString::to_string).collect(),
        status: Vec::new(),
        ended: Some(ok),
        waiting: None,
    }
}

#[test]
fn one_click_installs_and_the_desktop_hears_of_the_new_app() {
    let (mut app, fake) = app(0, true);
    assert_eq!(app.title(), "Install galculator");
    assert_eq!(app.model.phase, Phase::Ready);
    assert!(app.handles().is_empty(), "nothing runs before the click");
    click(&mut app, Action::Install);
    assert_eq!(app.model.phase, Phase::Working(Step::Install));
    assert_eq!(fake.borrow().started.len(), 1);
    assert_eq!(fake.borrow().started[0].last().unwrap(), "/home/poly/Downloads/galculator_2.1.4-2_amd64.deb");
    assert_eq!(app.handles(), [(7, 1)]);
    assert!(app.deadline().is_some());

    // The package tools report, then end well.
    fake.borrow_mut().script = alloc::vec![
        Pumped {
            output: alloc::vec!["Unpacking galculator (2.1.4-2) ...".into()],
            status: alloc::vec!["pmstatus:galculator:50.0:Unpacking galculator (amd64)".into()],
            ended: None,
            waiting: None,
        },
        ended(true, &["Setting up galculator (2.1.4-2) ..."]),
    ];
    let mut cx = Cx::default();
    app.ready(7, 1, &mut cx);
    assert_eq!(app.model.percent, Some(66));
    assert_eq!(fake.borrow().changed, 0);
    app.tick(&mut cx);
    assert_eq!(app.model.phase, Phase::Done);
    assert_eq!(fake.borrow().changed, 1, "the desktop reads its apps again");
    assert_eq!(
        fake.borrow().reports,
        ["running /usr/bin/apt-get install", "installed galculator 2.1.4-2: Galculator (galculator.desktop)"]
    );
    assert_eq!(app.model.message(), "Galculator is installed. It is in the launcher and in Applications.");
    assert!(app.handles().is_empty() && app.deadline().is_none());

    // Open starts the app through the desktop and the window goes.
    click(&mut app, Action::Open);
    assert_eq!(fake.borrow().opened, ["galculator.desktop"]);
}

#[test]
fn a_new_disk_runs_three_commands_in_order() {
    let (mut app, fake) = app(251, false);
    // Enter is the main button.
    key(&mut app, Key::Enter);
    assert_eq!(app.model.phase, Phase::Working(Step::Configure));
    let mut cx = Cx::default();
    for _ in 0..3 {
        fake.borrow_mut().script = alloc::vec![ended(true, &[])];
        app.tick(&mut cx);
    }
    assert_eq!(app.model.phase, Phase::Done);
    let started: Vec<String> = fake.borrow().started.iter().map(|argv| argv.join(" ")).collect();
    assert!(started[0].ends_with("dpkg --force-confdef --force-confold --configure -a"), "{}", started[0]);
    assert!(started[1].ends_with(" update"), "{}", started[1]);
    assert!(started[2].contains(" install -- /home/poly/"), "{}", started[2]);
    assert_eq!(started.len(), 3);
}

#[test]
fn nothing_closes_the_window_while_the_tools_run() {
    let (mut app, fake) = app(0, true);
    // Before: Escape and Cancel close.
    assert!(format!("{:?}", key(&mut app, Key::Escape)).contains("quit: true"));
    click(&mut app, Action::Install);
    let mut cx = Cx::default();
    app.close(&mut cx);
    assert!(format!("{cx:?}").contains("quit: false"), "the close button waits");
    assert!(format!("{:?}", key(&mut app, Key::Escape)).contains("quit: false"));
    assert!(app.button_rects(&ui()).is_empty(), "no buttons while it runs");
    // A failure: the reason, and Close.
    fake.borrow_mut().script =
        alloc::vec![ended(false, &["E: Unable to correct problems, you have held broken packages."])];
    app.tick(&mut cx);
    assert!(matches!(&app.model.phase, Phase::Failed(why) if why.contains("held broken packages")));
    // The console hears what failed, with the tools' last words.
    let reports = fake.borrow().reports.clone();
    assert!(reports.iter().any(|l| l.starts_with("failed: The app could not be installed")), "{reports:?}");
    assert!(
        reports.iter().any(|l| l == "| E: Unable to correct problems, you have held broken packages."),
        "{reports:?}"
    );
    assert_eq!(fake.borrow().changed, 0);
    app.close(&mut cx);
    assert!(format!("{cx:?}").contains("quit: true"));
}

#[test]
fn a_command_that_cannot_start_is_a_failure() {
    let (mut app, fake) = app(0, true);
    fake.borrow_mut().refuse_start = true;
    click(&mut app, Action::Install);
    assert_eq!(app.model.phase, Phase::Failed("The app could not be installed: /usr/bin/apt-get: not found.".into()));
}

#[test]
fn draws_every_state_in_both_themes() {
    let _theme = THEME.lock().unwrap_or_else(|e| e.into_inner());
    for light in [false, true] {
        poly_shell::theme::set_light(light);
        let p = poly_shell::theme::pal();
        let (mut app, fake) = app(0, true);
        let mut fb = MemoryFramebuffer::new(SIZE.0 as u32, SIZE.1 as u32);
        app.draw(&mut fb, &ui(), true);
        assert_eq!(fb.pixel(4, 4), Some(p.s0), "the ground");
        // The main button is solid.
        let (install, _) = app.button_rects(&ui()).into_iter().find(|(_, a)| *a == Action::Install).unwrap();
        assert_eq!(fb.pixel((install.x + 8) as u32, (install.y + 4) as u32), Some(p.ink_primary));
        click(&mut app, Action::Install);
        app.draw(&mut fb, &ui(), true);
        fake.borrow_mut().script = alloc::vec![ended(true, &[])];
        app.tick(&mut Cx::default());
        app.draw(&mut fb, &ui(), true);
        // The bar is full when done.
        let bar_y = SIZE.1 - crate::view::MARGIN - crate::view::BUTTON_H - 22 + 3;
        assert_eq!(fb.pixel((SIZE.0 / 2) as u32, bar_y as u32), Some(p.ink_primary));
    }
    poly_shell::theme::set_light(false);
    // A file that is no package draws too.
    let model = Installer::new("/tmp/notes.txt", Ok(b"hello"), None);
    let mut app = InstallerApp::new(model, Box::new(FakeHost(Rc::default())));
    let mut fb = MemoryFramebuffer::new(SIZE.0 as u32, SIZE.1 as u32);
    app.draw(&mut fb, &ui(), true);
    assert_eq!(app.button_rects(&ui()).len(), 1);
    assert_eq!(app.title(), "Install notes.txt");
}

#[test]
fn text_wraps_to_the_width_and_the_lines_allowed() {
    let ui = ui();
    let text = "one two three four five six seven eight nine ten eleven twelve";
    let lines = wrap(&ui, text, poly_app::ui::DENSE, 120, 3);
    assert_eq!(lines.len(), 3);
    assert!(lines.iter().all(|l| ui.measure(l, poly_app::ui::DENSE) <= 120), "{lines:?}");
    assert!(lines[0].starts_with("one"));
    assert_eq!(wrap(&ui, "short", poly_app::ui::DENSE, 400, 3), ["short"]);
    assert!(wrap(&ui, "  ", poly_app::ui::DENSE, 400, 3).is_empty());
}

#[test]
fn paths_are_made_absolute_and_output_is_cut_into_lines() {
    assert_eq!(absolute("/tmp/a.deb", Some("/home/poly")), "/tmp/a.deb");
    assert_eq!(absolute("a.deb", Some("/home/poly/Downloads/")), "/home/poly/Downloads/a.deb");
    assert_eq!(absolute("./a.deb", Some("/home/poly")), "/home/poly/a.deb");
    assert_eq!(absolute("a.deb", None), "/a.deb");
    assert_eq!(absolute("a.deb", Some("relative")), "/a.deb");

    // The desktop starts the window; everyone else names only the file.
    assert_eq!(parse_args(["/tmp/a.deb"]), Some((false, Request::Install("/tmp/a.deb"))));
    assert_eq!(parse_args(["--window", "/tmp/a.deb"]), Some((true, Request::Install("/tmp/a.deb"))));
    assert_eq!(parse_args(["file:///tmp/a%20b.deb"]), Some((false, Request::Install("/tmp/a%20b.deb"))));
    // An app to uninstall is named by its desktop file ID.
    assert_eq!(
        parse_args(["--uninstall", "galculator.desktop"]),
        Some((false, Request::Uninstall("galculator.desktop")))
    );
    let entry = poly_shell::apps::uninstaller_entry("galculator.desktop");
    assert_eq!(
        parse_args(entry.argv.iter().skip(1).map(String::as_str)),
        Some((true, Request::Uninstall("galculator.desktop")))
    );
    assert_eq!(parse_args(["--uninstall"]), None);
    assert_eq!(parse_args(["--window"]), None);
    assert_eq!(parse_args([""]), None);
    let entry = poly_shell::apps::installer_entry("/tmp/a.deb");
    assert_eq!(parse_args(entry.argv.iter().skip(1).map(String::as_str)), Some((true, Request::Install("/tmp/a.deb"))));

    let mut buf = b"Reading package lists...\r\nBuilding\rdone\n\nhalf a li".to_vec();
    assert_eq!(take_lines(&mut buf), ["Reading package lists...", "Building", "done"]);
    assert_eq!(buf, b"half a li");
    buf.extend_from_slice(b"ne\n");
    assert_eq!(take_lines(&mut buf), ["half a line"]);
    assert!(buf.is_empty());
}

/// Whether the window asked to end.
fn quit(cx: &Cx) -> bool {
    format!("{cx:?}").contains("quit: true")
}

fn uninstall_app(plan: Result<Plan, String>) -> (InstallerApp, Rc<RefCell<Fake>>) {
    let model = Installer::for_removal("galculator.desktop", plan);
    let fake = Rc::new(RefCell::new(Fake::default()));
    (InstallerApp::new(model, Box::new(FakeHost(Rc::clone(&fake)))), fake)
}

fn galculator_plan() -> Plan {
    let info = poly_pkg::deb::Info::parse(std::str::from_utf8(CONTROL).unwrap()).unwrap();
    Plan {
        app: "Galculator".into(),
        removal: Removal::Package,
        package: Some(info),
        apps: alloc::vec![("galculator.desktop".into(), "Galculator".into())],
    }
}

#[test]
fn a_click_on_uninstall_removes_the_package_then_what_only_it_needed() {
    let (mut app, fake) = uninstall_app(Ok(galculator_plan()));
    assert_eq!(app.title(), "Uninstall Galculator");
    assert_eq!(app.model.phase, Phase::Ready);
    app.set_app_icon(Some("galculator".into()));
    assert!(app.handles().is_empty(), "nothing runs before the click");
    assert!(fake.borrow().started.is_empty());
    click(&mut app, Action::Uninstall);
    assert_eq!(app.model.phase, Phase::Working(Step::Remove));
    assert_eq!(&fake.borrow().started[0][fake.borrow().started[0].len() - 3..], ["remove", "--", "galculator"]);
    // The first command ends well: the second starts.
    fake.borrow_mut().script = alloc::vec![ended(true, &["Removing galculator (2.1.4-2) ..."])];
    let mut cx = Cx::default();
    app.tick(&mut cx);
    assert_eq!(app.model.phase, Phase::Working(Step::Autoremove));
    assert_eq!(fake.borrow().started[1].last().unwrap(), "autoremove");
    assert_eq!(fake.borrow().changed, 0, "the desktop hears when it is all over");
    fake.borrow_mut().script = alloc::vec![ended(true, &["Removing libquadmath0:amd64 (14.2.0-19) ..."])];
    app.tick(&mut cx);
    assert_eq!(app.model.phase, Phase::Done);
    assert_eq!(fake.borrow().changed, 1, "the desktop reads its apps again: the launcher entry is gone");
    assert_eq!(
        fake.borrow().reports,
        [
            "running /usr/bin/apt-get remove",
            "running /usr/bin/apt-get autoremove",
            "uninstalled Galculator: Galculator (galculator.desktop)"
        ]
    );
    assert_eq!(app.model.buttons(), [("Close", Action::Close)]);
    assert!(app.handles().is_empty() && app.deadline().is_none());
}

#[test]
fn cancel_and_escape_leave_the_app_alone() {
    let (mut app, fake) = uninstall_app(Ok(galculator_plan()));
    let cx = click(&mut app, Action::Close);
    assert!(quit(&cx));
    assert!(fake.borrow().started.is_empty() && fake.borrow().changed == 0);
    let (mut app, fake) = uninstall_app(Ok(galculator_plan()));
    assert!(quit(&key(&mut app, Key::Escape)));
    assert!(fake.borrow().started.is_empty());
    // A running removal cannot be closed.
    let (mut app, _) = uninstall_app(Ok(galculator_plan()));
    click(&mut app, Action::Uninstall);
    assert!(!quit(&key(&mut app, Key::Escape)));
}

#[test]
fn an_app_that_must_stay_says_why_and_offers_close() {
    let (mut app, fake) = uninstall_app(Err("chromium is part of Poly's base system.".into()));
    assert_eq!(app.model.buttons(), [("Close", Action::Close)]);
    let mut fb = MemoryFramebuffer::new(SIZE.0 as u32, SIZE.1 as u32);
    app.draw(&mut fb, &ui(), true);
    assert!(quit(&click(&mut app, Action::Close)));
    assert!(fake.borrow().started.is_empty());
}

#[test]
fn an_appimage_is_removed_by_the_window_itself_on_the_next_look() {
    let plan = Plan {
        app: "Hello Pixels".into(),
        removal: Removal::Image { slug: "hello-pixels".into(), size: 5_000_000 },
        package: None,
        apps: alloc::vec![("poly-appimage-hello-pixels.desktop".into(), "Hello Pixels".into())],
    };
    let (mut app, fake) = uninstall_app(Ok(plan));
    click(&mut app, Action::Uninstall);
    // No command: the window shows "Removing" first, then does it.
    assert_eq!(app.model.phase, Phase::Working(Step::Delete));
    assert!(fake.borrow().started.is_empty() && fake.borrow().deleted.is_empty());
    assert!(app.deadline().is_some());
    let mut cx = Cx::default();
    app.tick(&mut cx);
    assert_eq!(fake.borrow().deleted, ["hello-pixels"]);
    assert_eq!(app.model.phase, Phase::Done);
    assert_eq!(fake.borrow().changed, 1);

    // A refusal of the disk is the window's failure.
    let plan = Plan {
        app: "X".into(),
        removal: Removal::Image { slug: "x".into(), size: 1 },
        package: None,
        apps: Vec::new(),
    };
    let (mut app, fake) = uninstall_app(Ok(plan));
    fake.borrow_mut().refuse_delete = true;
    click(&mut app, Action::Uninstall);
    app.tick(&mut cx);
    assert_eq!(app.model.phase, Phase::Failed("The app's files could not be removed: permission denied.".into()));
    assert_eq!(fake.borrow().changed, 0);
}

#[test]
fn the_uninstall_button_is_the_danger_one_in_both_themes() {
    let _theme = THEME.lock().unwrap_or_else(|e| e.into_inner());
    for light in [false, true] {
        poly_shell::theme::set_light(light);
        let p = poly_shell::theme::pal();
        let (mut app, _) = uninstall_app(Ok(galculator_plan()));
        let mut fb = MemoryFramebuffer::new(SIZE.0 as u32, SIZE.1 as u32);
        app.draw(&mut fb, &ui(), true);
        let (r, _) = app.button_rects(&ui()).into_iter().find(|(_, a)| *a == Action::Uninstall).unwrap();
        // The button's corner-free edge, inside its box: the danger colour.
        assert_eq!(fb.pixel((r.x + 6) as u32, (r.y + r.height / 2) as u32), Some(p.danger));
        let (cancel, _) = app.button_rects(&ui()).into_iter().find(|(_, a)| *a == Action::Close).unwrap();
        assert_ne!(fb.pixel((cancel.x + 6) as u32, (cancel.y + cancel.height / 2) as u32), Some(p.danger));
    }
    poly_shell::theme::set_light(false);
}

fn image_app() -> (InstallerApp, Rc<RefCell<Fake>>) {
    let image = poly_pkg::appimage::Image {
        name: "Hello Pixels".into(),
        summary: "Draws a few pixels".into(),
        version: "1.2.3".into(),
        desktop: String::new(),
        icon: None,
        size: 5_000_000,
    };
    let model = Installer::for_image("/home/poly/Downloads/Hello.AppImage", Ok(image));
    let fake = Rc::new(RefCell::new(Fake::default()));
    (InstallerApp::new(model, Box::new(FakeHost(Rc::clone(&fake)))), fake)
}

#[test]
fn an_appimage_asks_run_or_install_and_installs_on_the_next_look() {
    let (mut app, fake) = image_app();
    assert_eq!(app.title(), "Install Hello Pixels");
    assert_eq!(app.button_rects(&ui()).len(), 3);
    click(&mut app, Action::Install);
    // The window shows "Installing" first; the copy is the next look's.
    assert_eq!(app.model.phase, Phase::Working(Step::Place));
    assert!(fake.borrow().placed.is_empty() && fake.borrow().started.is_empty());
    assert!(app.deadline().is_some());
    let mut cx = Cx::default();
    app.tick(&mut cx);
    assert_eq!(fake.borrow().placed, [("/home/poly/Downloads/Hello.AppImage".to_string(), "Hello Pixels".to_string())]);
    assert_eq!(app.model.phase, Phase::Done);
    assert_eq!(fake.borrow().changed, 1, "the launcher has it at once");
    assert_eq!(
        fake.borrow().reports,
        ["installed Hello Pixels 1.2.3: Hello Pixels (poly-appimage-hello-pixels.desktop)"]
    );
    assert_eq!(app.model.buttons(), [("Close", Action::Close), ("Open", Action::Open)]);
    let mut fb = MemoryFramebuffer::new(SIZE.0 as u32, SIZE.1 as u32);
    app.draw(&mut fb, &ui(), true);
    click(&mut app, Action::Open);
    assert_eq!(fake.borrow().opened, ["poly-appimage-hello-pixels.desktop"]);
}

#[test]
fn run_starts_the_appimage_where_it_is_and_installs_nothing() {
    let (mut app, fake) = image_app();
    let cx = click(&mut app, Action::Run);
    assert_eq!(fake.borrow().ran, ["/home/poly/Downloads/Hello.AppImage"]);
    assert!(quit(&cx));
    assert!(fake.borrow().placed.is_empty() && fake.borrow().changed == 0);
    // An AppImage that cannot start is the window's failure.
    let (mut app, fake) = image_app();
    fake.borrow_mut().refuse_run = true;
    let cx = click(&mut app, Action::Run);
    assert!(!quit(&cx));
    assert_eq!(app.model.phase, Phase::Failed("Hello Pixels could not be started: exec format error.".into()));
}

#[test]
fn an_appimage_that_cannot_be_copied_says_why() {
    let (mut app, fake) = image_app();
    fake.borrow_mut().refuse_place = true;
    click(&mut app, Action::Install);
    app.tick(&mut Cx::default());
    assert_eq!(app.model.phase, Phase::Failed("The app could not be installed: no space left.".into()));
    assert_eq!(fake.borrow().changed, 0);
    assert!(fake.borrow().reports.iter().any(|l| l.starts_with("failed: ")));
}

fn windows_app(installer: bool) -> (InstallerApp, Rc<RefCell<Fake>>) {
    let program = poly_pkg::windows::program::Program {
        name: "Poly Test App".into(),
        description: "Installs Poly Test App".into(),
        company: "Poly".into(),
        version: "1.0.0.0".into(),
        size: 40_000,
        bits: 64,
        gui: false,
        installer,
        signed: false,
        publisher: None,
        icon: None,
    };
    let model = Installer::for_windows("/root/Downloads/poly-test-setup.exe", Ok(program));
    let fake = Rc::new(RefCell::new(Fake::default()));
    (InstallerApp::new(model, Box::new(FakeHost(Rc::clone(&fake)))), fake)
}

#[test]
fn a_windows_installer_runs_with_its_windows_and_its_shortcuts_become_apps() {
    let (mut app, fake) = windows_app(true);
    assert_eq!(app.title(), "Install Poly Test App");
    click(&mut app, Action::Install);
    // The window shows that it runs first, then starts it.
    assert_eq!(app.model.phase, Phase::Working(Step::Program));
    assert!(fake.borrow().windows.is_empty());
    let mut cx = Cx::default();
    app.tick(&mut cx);
    assert_eq!(fake.borrow().windows, [["/root/Downloads/poly-test-setup.exe"]]);
    assert!(fake.borrow().reports.contains(&"running /root/Downloads/poly-test-setup.exe".to_string()));
    // It ends, a program it started still runs: the window says so and
    // offers to stop waiting.
    fake.borrow_mut().script.push(Pumped { waiting: Some(1), ..Pumped::default() });
    app.tick(&mut cx);
    assert_eq!(app.model.waiting, Some(1));
    assert_eq!(app.model.buttons(), [("Stop waiting", Action::Finish)]);
    click(&mut app, Action::Finish);
    assert_eq!(fake.borrow().stopped, 1);
    // Then the host says it ended: the shortcuts are read.
    fake.borrow_mut().collected =
        alloc::vec![("poly-windows-poly-test-app.desktop".into(), "Poly Test App".into(), Some("/h/i.png".into()))];
    fake.borrow_mut().script.push(Pumped { ended: Some(true), ..Pumped::default() });
    app.tick(&mut cx);
    assert_eq!(app.model.phase, Phase::Done);
    assert_eq!(fake.borrow().changed, 1);
    assert!(
        fake.borrow().reports.contains(
            &"installed Poly Test App 1.0.0.0: Poly Test App (poly-windows-poly-test-app.desktop)".to_string()
        ),
        "{:?}",
        fake.borrow().reports
    );
    // Open asks the desktop for the new entry.
    click(&mut app, Action::Open);
    assert_eq!(fake.borrow().opened, ["poly-windows-poly-test-app.desktop"]);
}

#[test]
fn a_plain_windows_program_is_run_and_the_window_closes() {
    let (mut app, fake) = windows_app(false);
    let cx = click(&mut app, Action::Run);
    assert!(quit(&cx));
    assert_eq!(fake.borrow().programs, ["/root/Downloads/poly-test-setup.exe"]);
    assert!(fake.borrow().windows.is_empty());
}

#[test]
fn a_windows_app_is_uninstalled_by_its_uninstaller_and_its_entries_go() {
    let plan = Plan {
        app: "Poly Test App".into(),
        removal: Removal::Windows {
            command: alloc::vec!["/nt/c/Program Files/Poly Test App/uninstall.exe".into(), "/S".into()],
            publisher: "Poly".into(),
            version: "1.0".into(),
        },
        package: None,
        apps: alloc::vec![("poly-windows-poly-test-app.desktop".into(), "Poly Test App".into())],
    };
    let (mut app, fake) = uninstall_app(Ok(plan.clone()));
    click(&mut app, Action::Uninstall);
    let mut cx = Cx::default();
    app.tick(&mut cx);
    assert_eq!(fake.borrow().windows, [["/nt/c/Program Files/Poly Test App/uninstall.exe", "/S"]]);
    fake.borrow_mut().script.push(Pumped { ended: Some(true), ..Pumped::default() });
    app.tick(&mut cx);
    assert_eq!(app.model.phase, Phase::Done);
    assert_eq!(fake.borrow().forgot, core::slice::from_ref(&plan.apps));
    assert_eq!(fake.borrow().changed, 1);
    // The app still there: the window says so.
    let (mut app, fake) = uninstall_app(Ok(plan.clone()));
    fake.borrow_mut().left = plan.apps.clone();
    click(&mut app, Action::Uninstall);
    app.tick(&mut cx);
    fake.borrow_mut().script.push(Pumped { ended: Some(false), ..Pumped::default() });
    app.tick(&mut cx);
    assert!(matches!(&app.model.phase, Phase::Failed(why) if why.contains("still installed")));
}

fn msi_app() -> (InstallerApp, Rc<RefCell<Fake>>) {
    let info = poly_pkg::windows::msi::MsiInfo {
        name: "Widget Studio".into(),
        version: "2.4.0".into(),
        manufacturer: "Widget Corp".into(),
        summary: "Design widgets".into(),
        product_code: "{11111111-2222-3333-4444-555555555555}".into(),
        upgrade_code: "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}".into(),
        size: 120_000,
        installed_size: 450_000,
        file_count: 3,
        bits: Some(64),
        icon: None,
        payload: poly_pkg::windows::msi::MsiPayload::Files,
    };
    let model = Installer::for_msi("/home/poly/Downloads/widget.msi", Ok(info));
    let fake = Rc::new(RefCell::new(Fake::default()));
    (InstallerApp::new(model, Box::new(FakeHost(Rc::clone(&fake)))), fake)
}

#[test]
fn an_msi_package_installs_on_click_and_notifies_the_desktop() {
    let (mut app, fake) = msi_app();
    assert_eq!(app.title(), "Install Widget Studio");
    assert_eq!(app.model.buttons(), [("Cancel", Action::Close), ("Install", Action::Install)]);
    click(&mut app, Action::Install);
    assert_eq!(app.model.phase, Phase::Working(Step::Place));
    assert!(fake.borrow().msi_installed.is_empty());
    let mut cx = Cx::default();
    app.tick(&mut cx);
    assert_eq!(
        fake.borrow().msi_installed,
        [("/home/poly/Downloads/widget.msi".to_string(), "Widget Studio".to_string())]
    );
    assert_eq!(app.model.phase, Phase::Done);
    assert_eq!(fake.borrow().changed, 1);
    assert_eq!(
        fake.borrow().reports,
        ["installed Widget Studio 2.4.0: Widget Studio (poly-windows-widget-studio.desktop)"]
    );
    assert_eq!(app.model.buttons(), [("Close", Action::Close), ("Open", Action::Open)]);
    click(&mut app, Action::Open);
    assert_eq!(fake.borrow().opened, ["poly-windows-widget-studio.desktop"]);

    // Extraction failure is reported cleanly.
    let (mut app, fake) = msi_app();
    fake.borrow_mut().refuse_msi_install = true;
    click(&mut app, Action::Install);
    app.tick(&mut Cx::default());
    assert_eq!(app.model.phase, Phase::Failed("The app could not be installed: corrupt cabinet.".into()));
    assert_eq!(fake.borrow().changed, 0);
}

#[test]
fn a_wrapper_msi_extracts_and_runs_embedded_exe_and_empty_msi_is_refused() {
    let info = poly_pkg::windows::msi::MsiInfo {
        name: "Google Chrome".into(),
        version: "159.0.8154.113".into(),
        manufacturer: "Google LLC".into(),
        size: 120_000_000,
        installed_size: 118_000_000,
        bits: Some(64),
        payload: poly_pkg::windows::msi::MsiPayload::WrapperExe(poly_pkg::windows::msi::MsiWrapperExe {
            stream: "GoogleUpdateSetup.exe".into(),
            file_name: "GoogleUpdateSetup.exe".into(),
            arguments: "/install".into(),
            size: 118_000_000,
        }),
        ..poly_pkg::windows::msi::MsiInfo::default()
    };
    let model = Installer::for_msi("/home/poly/Downloads/googlechromestandaloneenterprise64.msi", Ok(info.clone()));
    let fake = Rc::new(RefCell::new(Fake::default()));
    fake.borrow_mut().collected = alloc::vec![(
        "poly-windows-google-chrome.desktop".into(),
        "Google Chrome".into(),
        Some("/h/chrome.png".into()),
    )];
    let mut app = InstallerApp::new(model, Box::new(FakeHost(Rc::clone(&fake))));
    assert_eq!(app.model.phase, Phase::Ready);
    click(&mut app, Action::Install);
    assert_eq!(app.model.phase, Phase::Working(Step::Program));
    let mut cx = Cx::default();
    app.tick(&mut cx);
    assert_eq!(
        fake.borrow().msi_wrapper_extracted,
        [("/home/poly/Downloads/googlechromestandaloneenterprise64.msi".into(), "Google Chrome".into())]
    );
    assert_eq!(
        fake.borrow().windows,
        [alloc::vec![
            "/nt/c/Users/poly/AppData/Local/Temp/poly-msi-google-chrome/GoogleUpdateSetup.exe".to_string(),
            "/install".to_string(),
        ]]
    );
    fake.borrow_mut().script = alloc::vec![ended(true, &[])];
    app.tick(&mut cx);
    assert_eq!(app.model.phase, Phase::Done);
    assert_eq!(fake.borrow().changed, 1);
    assert_eq!(app.model.buttons(), [("Close", Action::Close), ("Open", Action::Open)]);

    // Wrapper extraction failure reports cleanly.
    let model_fail = Installer::for_msi("/home/poly/Downloads/chrome.msi", Ok(info));
    let fake_fail = Rc::new(RefCell::new(Fake::default()));
    fake_fail.borrow_mut().refuse_msi_wrapper = true;
    let mut app_fail = InstallerApp::new(model_fail, Box::new(FakeHost(Rc::clone(&fake_fail))));
    click(&mut app_fail, Action::Install);
    app_fail.tick(&mut Cx::default());
    assert_eq!(
        app_fail.model.phase,
        Phase::Failed("The embedded installer could not be extracted: no space left.".into())
    );

    // Empty MSI without runnable payload is refused immediately.
    let empty_info = poly_pkg::windows::msi::MsiInfo {
        name: "Empty Wrapper".into(),
        payload: poly_pkg::windows::msi::MsiPayload::Empty { custom_action_count: 1 },
        ..poly_pkg::windows::msi::MsiInfo::default()
    };
    let empty_model = Installer::for_msi("/home/poly/Downloads/empty.msi", Ok(empty_info));
    assert!(matches!(&empty_model.phase, Phase::Refused(why) if why.contains("custom installer action")));
}

#[test]
fn an_msi_app_is_uninstalled_by_deleting_its_manifest_files() {
    let plan = Plan {
        app: "Widget Studio".into(),
        removal: Removal::Msi {
            slug: "widget-studio".into(),
            publisher: "Widget Corp".into(),
            version: "2.4.0".into(),
            size: 450_000,
        },
        package: None,
        apps: alloc::vec![("poly-windows-widget-studio.desktop".into(), "Widget Studio".into())],
    };
    let (mut app, fake) = uninstall_app(Ok(plan.clone()));
    assert_eq!(app.title(), "Uninstall Widget Studio");
    click(&mut app, Action::Uninstall);
    assert_eq!(app.model.phase, Phase::Working(Step::Delete));
    let mut cx = Cx::default();
    app.tick(&mut cx);
    assert_eq!(fake.borrow().msi_deleted, ["widget-studio"]);
    assert_eq!(app.model.phase, Phase::Done);
    assert_eq!(fake.borrow().changed, 1);

    // Uninstall failure.
    let (mut app, fake) = uninstall_app(Ok(plan));
    fake.borrow_mut().refuse_msi_delete = true;
    click(&mut app, Action::Uninstall);
    app.tick(&mut cx);
    assert_eq!(app.model.phase, Phase::Failed("The app's files could not be removed: cannot remove file.".into()));
    assert_eq!(fake.borrow().changed, 0);
}

fn mac_app(kind: poly_pkg::macos::MacKind) -> (InstallerApp, Rc<RefCell<Fake>>) {
    let info = poly_pkg::macos::MacPackageInfo {
        kind,
        name: "Hello Mac".into(),
        version: "2.1.0".into(),
        bundle_id: "com.example.hello".into(),
        package_id: "com.example.hello".into(),
        bundle_name: "HelloMac.app".into(),
        summary: "Installs HelloMac.app into /Applications".into(),
        size: 120_000,
        installed_size: 450_000,
        app_count: 1,
        executable: Some("HelloMac".into()),
        icon_file: Some("hello.icns".into()),
        arch: poly_pkg::macos::MacArch::X86_64,
    };
    let path = match kind {
        poly_pkg::macos::MacKind::Pkg => "/home/poly/Downloads/HelloMac.pkg",
        poly_pkg::macos::MacKind::Dmg => "/home/poly/Downloads/HelloMac.dmg",
    };
    let model = Installer::for_mac(path, Ok(info));
    let fake = Rc::new(RefCell::new(Fake::default()));
    (InstallerApp::new(model, Box::new(FakeHost(Rc::clone(&fake)))), fake)
}

#[test]
fn a_macos_pkg_or_dmg_installs_on_click_and_notifies_the_desktop() {
    for (kind, path) in [
        (poly_pkg::macos::MacKind::Pkg, "/home/poly/Downloads/HelloMac.pkg"),
        (poly_pkg::macos::MacKind::Dmg, "/home/poly/Downloads/HelloMac.dmg"),
    ] {
        let (mut app, fake) = mac_app(kind);
        assert_eq!(app.title(), "Install Hello Mac");
        assert_eq!(app.model.buttons(), [("Cancel", Action::Close), ("Install", Action::Install)]);
        click(&mut app, Action::Install);
        assert_eq!(app.model.phase, Phase::Working(Step::Place));
        assert!(fake.borrow().mac_installed.is_empty());
        let mut cx = Cx::default();
        app.tick(&mut cx);
        assert_eq!(fake.borrow().mac_installed, [(path.to_string(), "Hello Mac".to_string())]);
        assert_eq!(app.model.phase, Phase::Done);
        assert_eq!(fake.borrow().changed, 1);
        assert_eq!(
            fake.borrow().reports,
            ["installed Hello Mac 2.1.0: Hello Mac (poly-macos-com-example-hello.desktop)"]
        );
        assert_eq!(app.model.buttons(), [("Close", Action::Close), ("Open", Action::Open)]);
        click(&mut app, Action::Open);
        assert_eq!(fake.borrow().opened, ["poly-macos-com-example-hello.desktop"]);
    }

    // Install failure is reported cleanly.
    let (mut app, fake) = mac_app(poly_pkg::macos::MacKind::Pkg);
    fake.borrow_mut().refuse_mac_install = true;
    click(&mut app, Action::Install);
    app.tick(&mut Cx::default());
    assert_eq!(app.model.phase, Phase::Failed("The app could not be installed: invalid payload.".into()));
    assert_eq!(fake.borrow().changed, 0);
}

#[test]
fn a_macos_app_is_uninstalled_via_receipt_and_desktop_entry() {
    let id = "poly-macos-com-example-hello.desktop".to_string();
    let plan = Plan {
        app: "Hello Mac".into(),
        removal: Removal::Mac {
            package_id: "com.example.hello".into(),
            kind: poly_pkg::macos::MacKind::Pkg,
            version: "2.1.0".into(),
            size: 450_000,
        },
        package: None,
        apps: alloc::vec![(id.clone(), "Hello Mac".into())],
    };
    let (mut app, fake) = uninstall_app(Ok(plan.clone()));
    assert_eq!(app.title(), "Uninstall Hello Mac");
    click(&mut app, Action::Uninstall);
    assert_eq!(app.model.phase, Phase::Working(Step::Delete));
    let mut cx = Cx::default();
    app.tick(&mut cx);
    assert_eq!(fake.borrow().mac_deleted, [("com.example.hello".to_string(), alloc::vec![id.clone()])]);
    assert_eq!(app.model.phase, Phase::Done);
    assert_eq!(fake.borrow().changed, 1);

    // Uninstall failure.
    let (mut app, fake) = uninstall_app(Ok(plan));
    fake.borrow_mut().refuse_mac_delete = true;
    click(&mut app, Action::Uninstall);
    app.tick(&mut cx);
    assert_eq!(app.model.phase, Phase::Failed("The app's files could not be removed: receipt missing.".into()));
    assert_eq!(fake.borrow().changed, 0);
}

#[test]
fn ubuntu_deb_renders_badge_and_routes_to_ubuntu_lts_base() {
    let _theme = THEME.lock().unwrap_or_else(|e| e.into_inner());
    let ctrl = b"Package: ubuntu-app\nVersion: 3.1-0ubuntu1\nArchitecture: amd64\n\
Maintainer: Ubuntu Developers <ubuntu-devel-discuss@lists.ubuntu.com>\n\
Depends: libc6 (>= 2.39)\nDescription: Ubuntu demo app\n Built for Ubuntu LTS.\n";
    let pkg = deb::build(&[("control", ctrl)], &[]);
    let member = deb::control_member(&pkg).unwrap();
    let control = ar::data(&pkg, &member).unwrap();
    let mut model = Installer::new("/home/poly/Downloads/ubuntu-app.deb", Ok(&pkg), Some(control));
    model.base_root(None, true, true, 0);
    assert_eq!(model.base_badge(), Some("Ubuntu LTS"));
    assert!(model.facts().contains(&("Base", "Ubuntu LTS (/var/lib/poly/bases/ubuntu-lts)".to_string())));

    let mut app = InstallerApp::new(model, Box::new(FakeHost(Rc::default())));
    let mut fb = MemoryFramebuffer::new(SIZE.0 as u32, SIZE.1 as u32);
    poly_shell::theme::set_light(false);
    app.draw(&mut fb, &ui(), true);
    let p = poly_shell::theme::pal();
    // Right edge of the header pill badge is drawn with p.s2 background.
    assert_eq!(fb.pixel((SIZE.0 - crate::view::MARGIN - 8) as u32, 42), Some(p.s2));
}

#[test]
fn rpm_package_installs_via_dnf_and_uninstalls_via_rpm() {
    let info = poly_pkg::rpm::read_info(&poly_pkg::rpm::build(
        3,
        "neocalc-1.4.2-1.fc41",
        &[],
        &[
            (poly_pkg::rpm::RPMTAG_NAME, poly_pkg::rpm::TagValue::String("neocalc")),
            (poly_pkg::rpm::RPMTAG_VERSION, poly_pkg::rpm::TagValue::String("1.4.2")),
            (poly_pkg::rpm::RPMTAG_RELEASE, poly_pkg::rpm::TagValue::String("1.fc41")),
            (poly_pkg::rpm::RPMTAG_SUMMARY, poly_pkg::rpm::TagValue::I18nString("Scientific calculator")),
            (poly_pkg::rpm::RPMTAG_ARCH, poly_pkg::rpm::TagValue::String("x86_64")),
        ],
    ))
    .unwrap();
    let model = Installer::for_rpm("/home/poly/Downloads/neocalc.rpm", Ok(info));
    let fake = Rc::new(RefCell::new(Fake::default()));
    let mut app = InstallerApp::new(model, Box::new(FakeHost(Rc::clone(&fake))));
    assert_eq!(app.title(), "Install neocalc");
    assert_eq!(app.model.base_badge(), Some("Fedora base"));
    click(&mut app, Action::Install);
    assert_eq!(app.model.phase, Phase::Working(Step::Install));
    assert_eq!(fake.borrow().started[0], ["/usr/bin/dnf", "install", "-y", "--", "/home/poly/Downloads/neocalc.rpm"]);
    fake.borrow_mut().script.push(ended(true, &["Complete!"]));
    app.tick(&mut Cx::default());
    assert_eq!(app.model.phase, Phase::Done);
    assert_eq!(fake.borrow().changed, 1);

    let id = poly_pkg::rpm::desktop_id("neocalc");
    let plan = Plan {
        app: "NeoCalc".into(),
        removal: Removal::Rpm {
            name: "neocalc".into(),
            version: "1.4.2-1.fc41".into(),
            base_root: poly_pkg::rpm::FEDORA_BASE_ROOT.into(),
        },
        package: None,
        apps: alloc::vec![(id.clone(), "NeoCalc".into())],
    };
    let (mut rem, fake) = uninstall_app(Ok(plan));
    click(&mut rem, Action::Uninstall);
    assert_eq!(fake.borrow().started[0], ["/usr/bin/rpm", "-e", "--", "neocalc"]);
    fake.borrow_mut().script.push(ended(true, &[]));
    rem.tick(&mut Cx::default());
    assert_eq!(rem.model.phase, Phase::Done);
    assert_eq!(fake.borrow().changed, 1);
}

#[test]
fn flatpakref_adds_flathub_then_installs_and_uninstalls() {
    let ref_text = "\
[Flatpak Ref]
Title=Example Editor
Name=org.example.Editor
Branch=stable
RuntimeRepo=https://dl.flathub.org/repo/flathub.flatpakrepo
SuggestRemoteName=flathub
Comment=Fast editor
";
    let info = poly_pkg::flatpak::inspect(ref_text.as_bytes()).unwrap();
    let model = Installer::for_flatpak("/home/poly/Downloads/editor.flatpakref", Ok(info));
    let fake = Rc::new(RefCell::new(Fake::default()));
    let mut app = InstallerApp::new(model, Box::new(FakeHost(Rc::clone(&fake))));
    assert_eq!(app.title(), "Install Example Editor");
    assert_eq!(app.model.base_badge(), Some("Flatpak sandbox"));
    click(&mut app, Action::Install);
    assert_eq!(app.model.phase, Phase::Working(Step::RemoteAdd));
    assert_eq!(
        fake.borrow().started[0],
        ["/usr/bin/flatpak", "remote-add", "--if-not-exists", "flathub", poly_pkg::flatpak::FLATHUB_REPO_URL,]
    );
    fake.borrow_mut().script.push(ended(true, &[]));
    app.tick(&mut Cx::default());
    assert_eq!(app.model.phase, Phase::Working(Step::Install));
    assert_eq!(
        fake.borrow().started[1],
        ["/usr/bin/flatpak", "install", "-y", "--from", "/home/poly/Downloads/editor.flatpakref"]
    );
    fake.borrow_mut().script.push(ended(true, &[]));
    app.tick(&mut Cx::default());
    assert_eq!(app.model.phase, Phase::Done);
    assert_eq!(fake.borrow().changed, 1);
    assert!(fake.borrow().reports.iter().any(|r| r.contains("running /usr/bin/flatpak remote-add")));

    let id = poly_pkg::flatpak::desktop_id("org.example.Editor");
    let plan = Plan {
        app: "Example Editor".into(),
        removal: Removal::Flatpak {
            app_id: "org.example.Editor".into(),
            remote: "flathub".into(),
            branch: "stable".into(),
        },
        package: None,
        apps: alloc::vec![(id, "Example Editor".into())],
    };
    let (mut rem, fake) = uninstall_app(Ok(plan));
    click(&mut rem, Action::Uninstall);
    assert_eq!(fake.borrow().started[0], ["/usr/bin/flatpak", "uninstall", "-y", "org.example.Editor"]);
    fake.borrow_mut().script.push(ended(true, &[]));
    rem.tick(&mut Cx::default());
    assert_eq!(rem.model.phase, Phase::Done);
    assert_eq!(fake.borrow().changed, 1);
}
