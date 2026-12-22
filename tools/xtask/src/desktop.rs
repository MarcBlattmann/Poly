//! Poly's desktop (ADR 0107): `cargo xtask desktop` boots straight into
//! the compositor and the shell on a virtio GPU, with a virtio keyboard
//! and tablet; boot group `desktop` does the same and drives it through
//! QMP.
//!
//! The image: `/bin/poly-compositor` (as init, `--desktop`), `notify-send`,
//! and the system fonts and wallpapers. The test apps are not in it, and the
//! shell has no entry for them: `--test-apps` adds the Wayland test clients
//! `/bin/wl-demo` and `/bin/wl-client` (native programs of
//! `userland/poly-wl-demo`, ADR 0133), the Windows GUI test program
//! (`/win/win_gui_fill.exe`, "Poly Fill", below) where it can be built, and
//! the desktop files that make them launcher entries (Poly Demo, Wayland
//! Test Client, Demo Window, Send Test Notification, Poly Fill). Only desktop
//! files tell the shell about test apps. The boot tests ask for them.
//!
//! The boot test, on QEMU's screen (`screendump` of the virtio GPU) and
//! its input (`input-send-event`, QEMU's QMP reference):
//!
//! 1. the desktop is up: the ridge (rgb(32, 32, 32) along the top), the
//!    wallpaper below it, no launcher (closed after a normal boot); typing
//!    `files` on the empty desktop opens the launcher with all five letters,
//!    and emptied it hangs from the ridge (ADR 0127);
//! 2. typing `demo` into the launcher lists the apps (the compositor logs
//!    the query); Enter starts the first, "Demo Window" (from the desktop
//!    file), whose window must appear, centred below the ridge, in its
//!    colour;
//! 3. input reaches it: a tablet move onto the window and a click (the
//!    client logs `wl_pointer` enter and the button, and swaps its colour,
//!    which the next screenshot shows), a key (it logs the keymap it
//!    mapped, keyboard enter and the key);
//! 4. dragging the title bar moves the window (its colour found at the new
//!    place);
//! 5. Q closes the client, and the launcher comes back on the empty
//!    desktop; the launcher then starts the interactive native protocol
//!    test client and checks its two-colour shared buffer;
//! 6. startup feedback (ADR 0167): a slow-starting app ("Slow Window",
//!    `wl-demo --delay`) makes the pointer on the empty desktop the busy
//!    arrow with a turning spinner (two screenshots, and the compositor
//!    logs `busy pointer on`) until its window is mapped (`busy pointer
//!    off`, the spinner gone); a second one ("Slow Activated") ends it by
//!    activating its window with the `XDG_ACTIVATION_TOKEN` the launcher
//!    gave it.
//!
//! Boot group `desktop-shell` (ADR 0117) boots the same desktop with a
//! virtio-sound card (the mixer) and an ext2 disk mounted on `/mnt` for
//! the settings (`--settings /mnt/poly/shell.conf`), and drives window
//! management, notifications and the settings ([`shell_boot_test`]); a
//! second boot from the same disk finds the settings it saved.
//!
//! Boot group `desktop-win32` (ADR 0131) boots the same desktop with a
//! Windows GUI program in the image (`tests/windows/win_gui_fill.rs`, built
//! by `pipeline win build`, behind a desktop file "Poly Fill"): typed into
//! the launcher, it creates an overlapped window and fills its client area
//! with one colour through GetDC / FillRect / ReleaseDC; through win32k's
//! desktop link (`/dev/win32k`) the window must show up on the desktop at
//! its client rectangle, framed by Poly, in that colour; a click into it
//! must turn it green and typed characters must be drawn into it, both
//! through its WM_PAINT handler ([`win32_boot_test`], ADR 0136). Skipped
//! where the Windows test programs cannot be built.
//!
//! Boot group `desktop-resize` (ADR 0145) resizes the screen while the
//! desktop runs (a VNC client's `SetDesktopSize`, which QEMU hands to the
//! virtio GPU as a resized window would be) and checks that the desktop
//! follows: the ridge, a maximized and a floating window
//! ([`resize_boot_test`]).
//!
//! Screenshots go to `$POLY_DESKTOP_SHOTS` (default `target/desktop/`) as
//! PNGs, one per step.

use super::{Boot, Result, Symbols, boot_with, has_desktop, initramfs, root, screen};

pub mod wininstaller;
use crate::hostscreen;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// The screen the desktop boots on.
pub const SIZE: (u32, u32) = (1280, 800);
/// What the compositor prints when the first frame is on the screen.
pub(crate) const READY: &str = "poly-compositor: desktop ready";
/// The demo client's colours (`poly_wl_demo::demo`) and the ridge's.
const DEMO_A: [u8; 3] = [0x2f, 0x7d, 0x6d];
const DEMO_B: [u8; 3] = [0xc0, 0x8a, 0x2e];
const RIDGE: [u8; 3] = [0x20, 0x20, 0x20];
/// The test app desktop files (with `--test-apps` only).
const DEMO_FILE: &str = "[Desktop Entry]\nType=Application\nName=Poly Demo\n\
    Comment=A Wayland window drawn by a small native client\nExec=/bin/wl-demo\nKeywords=demo;wayland;test;\n";
const DESKTOP_FILE: &str = "[Desktop Entry]\nType=Application\nName=Demo Window\n\
    Comment=The demo client, from a desktop file\nExec=/bin/wl-demo\nKeywords=demo;sample;\n";
/// Apps that start slowly, for the busy pointer (ADR 0167): one is known
/// by its process, the other activates its window with its launch's token.
const SLOW_FILE: &str = "[Desktop Entry]\nType=Application\nName=Slow Window\n\
    Comment=The demo client, ready after four seconds\nExec=/bin/wl-demo --delay 4000\nKeywords=slow;busy;\n";
const SLOW_ACTIVATED_FILE: &str = "[Desktop Entry]\nType=Application\nName=Slow Activated\n\
    Comment=The demo client, ready after three seconds, activating with its token\n\
    Exec=/bin/wl-demo --delay 3000 --activate\nKeywords=slow;busy;activation;\n";
/// The interactive launcher entry for the protocol test client.
const WL_CLIENT_FILE: &str = "[Desktop Entry]\nType=Application\nName=Wayland Test Client\n\
    Comment=An interactive native Wayland protocol test window\nExec=/bin/wl-client --interactive\nKeywords=wayland;test;client;\n";
/// A desktop file for `notify-send` (ADR 0117): the launcher sends a
/// notification through `org.freedesktop.Notifications` with it.
const NOTIFY_FILE: &str = "[Desktop Entry]\nType=Application\nName=Send Test Notification\n\
    Comment=notify-send through org.freedesktop.Notifications\n\
    Exec=/bin/notify-send -a \"Poly Test\" \"Hello from a test client\" \"Sent through org.freedesktop.Notifications on the session bus\"\n\
    Keywords=notification;test;\n";
/// Guest memory: the shadow frame buffer and the clients need more than
/// the default.
pub const MEMORY: &str = "512M";

/// The default Wayland session file path inside the image.
pub const POLY_WAYLAND_SESSION_PATH: &str = "usr/share/wayland-sessions/poly.desktop";
/// The system default session configuration path inside the image
/// (matches `poly_session::config::SYSTEM_SESSION_CONF`).
pub const SYSTEM_SESSION_CONF_PATH: &str = "etc/poly/session.conf";
/// Autostart entry launching `poly-foreign-bridged` inside foreign Wayland
/// sessions (GNOME / KDE Plasma), skipped under Poly's own desktop.
pub const FOREIGN_BRIDGE_AUTOSTART_PATH: &str = "etc/xdg/autostart/poly-foreign-bridged.desktop";
/// Desktop entry for the lean 6-step OS installer (`poly-os-installer`).
pub const OS_INSTALLER_DESKTOP_PATH: &str = "usr/share/applications/poly-os-installer.desktop";
/// First-boot marker written in live-installer images.
pub const FIRST_BOOT_CONF_PATH: &str = "etc/poly/first-boot.conf";

/// Freedesktop Wayland session entry for Poly's built-in default desktop.
pub const POLY_WAYLAND_SESSION_FILE: &str = "\
[Desktop Entry]
Type=Application
Name=Poly Desktop
Comment=Poly's native desktop environment
Exec=/bin/poly-compositor --desktop
DesktopNames=Poly
";

/// XDG autostart entry for `poly-foreign-bridged` inside foreign desktops.
pub const FOREIGN_BRIDGE_AUTOSTART_FILE: &str = "\
[Desktop Entry]
Type=Application
Name=Poly Foreign Desktop Bridge
Comment=Shows Windows and macOS windows, notifications, and tray icons in foreign Wayland sessions
Exec=/bin/poly-foreign-bridged
NotShowIn=Poly;
X-GNOME-Autostart-enabled=true
";

/// Desktop entry launching the lean 6-step OS installer in live mode.
pub const OS_INSTALLER_DESKTOP_FILE: &str = "\
[Desktop Entry]
Type=Application
Name=Install Poly
Comment=Lean 6-step OS installer for Poly
Exec=/bin/poly-os-installer
Terminal=false
Categories=System;
Keywords=install;setup;os;poly;
";

/// Build the Phase 12 session configuration and `.desktop` files placed into
/// Poly's bootable desktop image.
pub fn phase12_session_files(default_session: &str, include_installer: bool) -> Vec<(String, u16, Vec<u8>)> {
    let mut files = vec![
        (POLY_WAYLAND_SESSION_PATH.to_string(), 0o644, POLY_WAYLAND_SESSION_FILE.as_bytes().to_vec()),
        (
            SYSTEM_SESSION_CONF_PATH.to_string(),
            0o644,
            format!("# Poly system default desktop session\ndefault-session={default_session}\n").into_bytes(),
        ),
        (FOREIGN_BRIDGE_AUTOSTART_PATH.to_string(), 0o644, FOREIGN_BRIDGE_AUTOSTART_FILE.as_bytes().to_vec()),
    ];
    if include_installer {
        files.push((OS_INSTALLER_DESKTOP_PATH.to_string(), 0o644, OS_INSTALLER_DESKTOP_FILE.as_bytes().to_vec()));
        files.push((
            FIRST_BOOT_CONF_PATH.to_string(),
            0o644,
            format!(
                "# Live installer boot configuration\nmode=installer\nauto-login=false\nsession={default_session}\n"
            )
            .into_bytes(),
        ));
    }
    files
}

/// The kernel command line of a desktop boot.
pub fn append(extra: &str) -> String {
    append_mode(false, false, extra)
}

/// The kernel command line of a desktop boot with optional Phase 12
/// `--greeter` and `--installer` launch flags.
pub fn append_mode(greeter: bool, installer: bool, extra: &str) -> String {
    let mut cmd = String::from("poly.init=/bin/poly-compositor poly.init.arg=--desktop");
    if greeter {
        cmd.push_str(" poly.init.arg=--greeter");
    }
    if installer {
        cmd.push_str(" poly.init.arg=--installer");
    }
    cmd.push_str(" poly.terminal=off");
    if !extra.is_empty() {
        cmd.push(' ');
        cmd.push_str(extra);
    }
    cmd.trim_end().to_string()
}

/// The kernel command line for launching Poly in live-installer mode.
pub fn live_installer_append(extra: &str) -> String {
    append_mode(false, true, extra)
}

/// QEMU's devices for the desktop: a virtio GPU of [`SIZE`], a virtio
/// keyboard and tablet.
pub fn devices() -> Vec<String> {
    devices_sized(SIZE)
}

/// [`devices`] with a virtio GPU of `(w, h)`.
pub fn devices_sized((w, h): (u32, u32)) -> Vec<String> {
    [
        "-vga",
        "none",
        "-device",
        &format!("virtio-gpu-pci,xres={w},yres={h}"),
        "-device",
        "virtio-keyboard-pci",
        "-device",
        "virtio-tablet-pci",
    ]
    .map(String::from)
    .to_vec()
}

/// The programs in the desktop's image (`/bin/<name>`), all native
/// programs built on every host (ADR 0125, ADR 0133), Poly's own Files
/// and Terminal among them (ADR 0134).
pub const PROGRAMS: [&str; 6] =
    ["poly-compositor", "notify-send", "poly-files", "poly-terminal", "poly-installer", "poly-foreign-bridged"];

/// The programs of the test apps, in the image only with `--test-apps`.
pub const TEST_PROGRAMS: [&str; 2] = ["wl-demo", "wl-client"];

/// The programs an image carries.
fn programs(test_apps: bool) -> Vec<&'static str> {
    let tests: &[&str] = if test_apps { &TEST_PROGRAMS } else { &[] };
    PROGRAMS.iter().chain(tests).copied().collect()
}

/// Whether this checkout has the Windows GUI test program of
/// `desktop-win32` ([`WIN32_TEST`], ADR 0131).
fn has_windows_app() -> bool {
    root().join(format!("tests/windows/{WIN32_TEST}.rs")).is_file()
}

/// The name a desktop file gives its app.
fn desktop_name(file: &str) -> &str {
    file.lines().find_map(|l| l.strip_prefix("Name=")).unwrap_or("?")
}

/// Desktop entries of the test apps (not Poly Fill's, [`windows_app_files`]).
/// None is installed in an ordinary desktop image.
fn application_files(test_apps: bool) -> Vec<(String, u16, Vec<u8>)> {
    if !test_apps {
        return Vec::new();
    }
    [
        ("usr/share/applications/poly-demo.desktop", DEMO_FILE),
        ("usr/share/applications/demo-window.desktop", DESKTOP_FILE),
        ("usr/share/applications/slow-window.desktop", SLOW_FILE),
        ("usr/share/applications/slow-activated.desktop", SLOW_ACTIVATED_FILE),
        ("usr/share/applications/wayland-test-client.desktop", WL_CLIENT_FILE),
        ("usr/share/applications/notify-test.desktop", NOTIFY_FILE),
    ]
    .into_iter()
    .map(|(path, contents)| (path.to_string(), 0o644, contents.as_bytes().to_vec()))
    .collect()
}

/// Everything `--test-apps` puts on the disk of the desktop from Chromium's
/// disk (`chromium.rs`, ADR 0147), as paths below its root: removed again at
/// the next boot without `--test-apps`, because that disk is kept.
pub const TEST_ONLY_PATHS: [&str; 10] = [
    "usr/bin/wl-demo",
    "usr/bin/wl-client",
    "usr/share/applications/poly-demo.desktop",
    "usr/share/applications/demo-window.desktop",
    "usr/share/applications/slow-window.desktop",
    "usr/share/applications/slow-activated.desktop",
    "usr/share/applications/wayland-test-client.desktop",
    "usr/share/applications/notify-test.desktop",
    "usr/share/applications/poly-fill.desktop",
    "win/win_gui_fill.exe",
];

/// The test apps' files besides their programs, with `--test-apps`: the
/// desktop files and the Windows test program where it can be built.
pub fn test_app_files(test_apps: bool) -> Vec<(String, u16, Vec<u8>)> {
    let mut files = application_files(test_apps);
    files.extend(windows_app_files(test_apps));
    files
}

/// What the desktop's launcher offers beyond its real apps, for `cargo
/// xtask start`'s menu: nothing, unless the test apps are on.
pub fn launcher_apps(test_apps: bool) -> Vec<(String, String)> {
    if !test_apps {
        return Vec::new();
    }
    let mut apps: Vec<(String, String)> = [
        (DEMO_FILE, "/bin/wl-demo"),
        (WL_CLIENT_FILE, "/bin/wl-client --interactive"),
        (DESKTOP_FILE, "/bin/wl-demo"),
        (SLOW_FILE, "/bin/wl-demo --delay 4000"),
        (SLOW_ACTIVATED_FILE, "/bin/wl-demo --delay 3000 --activate"),
        (NOTIFY_FILE, "/bin/notify-send"),
    ]
    .into_iter()
    .map(|(file, what)| (desktop_name(file).to_string(), format!("{what} (desktop file)")))
    .collect();
    if has_windows_app() {
        apps.push((desktop_name(WIN32_DESKTOP_FILE).to_string(), format!("/win/{WIN32_TEST}.exe (desktop file)")));
    }
    apps
}

/// The Windows GUI test program built (on any host, [`crate::winapp`]),
/// with its desktop file; left out, saying why, where it cannot be built.
fn windows_app_files(test_apps: bool) -> Vec<(String, u16, Vec<u8>)> {
    if !test_apps || !has_windows_app() {
        return Vec::new();
    }
    match crate::winapp::build(&[WIN32_TEST]) {
        Ok(built) => built
            .into_iter()
            .flat_map(|(name, exe)| {
                [
                    (format!("win/{name}.exe"), 0o755, exe),
                    (
                        "usr/share/applications/poly-fill.desktop".to_string(),
                        0o644,
                        WIN32_DESKTOP_FILE.as_bytes().to_vec(),
                    ),
                ]
            })
            .collect(),
        Err(e) => {
            crate::progress::note(&format!("without the Windows test app {WIN32_TEST}: {e}"));
            Vec::new()
        }
    }
}

/// Build the desktop's initramfs; test fixture apps are included only when
/// requested, and the Windows app only when it can be built.
pub fn image(test_apps: bool) -> Result<PathBuf> {
    image_with_options(test_apps, false)
}

/// Build the desktop's initramfs with optional live-installer files
/// (`usr/share/applications/poly-os-installer.desktop` and
/// `etc/poly/first-boot.conf`).
pub fn image_with_options(test_apps: bool, installer: bool) -> Result<PathBuf> {
    let name = if installer { "poly-installer-initramfs.cpio" } else { "poly-desktop-initramfs.cpio" };
    build_image(name, test_apps, installer, move || windows_app_files(test_apps))
}

/// [`image`] with `extra` files (path, mode, bytes) instead of the Windows
/// app, written to `name`.
pub(crate) fn image_with(name: &str, test_apps: bool, extra: Vec<(String, u16, Vec<u8>)>) -> Result<PathBuf> {
    build_image(name, test_apps, false, move || extra)
}

/// The desktop's initramfs with the files `extra` gives, written to `name`.
fn build_image(
    name: &str,
    test_apps: bool,
    installer: bool,
    extra: impl FnOnce() -> Vec<(String, u16, Vec<u8>)> + Send,
) -> Result<PathBuf> {
    // Every program is a native program, built on any host (ADR 0125;
    // the Wayland test clients since ADR 0133). The files are gathered
    // while they build.
    let (built, files, extra) = thread::scope(|s| {
        let files = s
            .spawn(|| crate::progress::task("desktop files (fonts, wallpapers)", || image_files(test_apps, installer)));
        let extra = s.spawn(extra);
        let built = crate::native::build();
        let files = files.join().unwrap_or_else(|_| Err("gathering the desktop's files panicked".into()));
        (built, files, extra.join().unwrap_or_default())
    });
    let (built, mut tree) = (built?, files?);
    tree.files.extend(extra);
    let programs: Vec<(&str, &[u8])> = programs(test_apps)
        .into_iter()
        .map(|name| {
            let elf = built.iter().find(|(n, _)| n == name).map(|(_, e)| e.as_slice());
            elf.map(|e| (name, e)).ok_or_else(|| format!("no native program {name}"))
        })
        .collect::<Result<_>>()?;
    crate::progress::task("desktop image (initramfs)", || {
        initramfs::write(&root(), name, &initramfs::programs_image_with(&programs, &tree))
    })
}

/// The desktop image's files besides the programs: the desktop files, the
/// fonts, the wallpapers, and Phase 12 Wayland session configuration.
pub(crate) fn image_files(test_apps: bool, installer: bool) -> Result<initramfs::Tree> {
    let mut tree = initramfs::Tree::default();
    tree.files.extend(application_files(test_apps));
    // Phase 12 session discovery & foreign-desktop bridge autostart.
    tree.files.extend(phase12_session_files("poly", installer));
    // Poly's installer opens package files and Windows programs (ADR 0173,
    // 0230): Files finds it by its desktop file.
    tree.files.push((
        format!("usr/share/applications/{}", poly_shell::apps::INSTALLER_ID),
        0o644,
        poly_shell::apps::installer_desktop_file().into_bytes(),
    ));
    // The font store (ADR 0105): the shell uses DejaVu Sans, Windows
    // programs' logical fonts map onto all twelve files (ADR 0142; their
    // gdi32 looks in `C:\Windows\Fonts` and then here).
    let fonts = crate::fonts::cache_dir();
    let mut found = 0;
    for (name, _, _) in crate::fonts::FILES {
        if let Ok(data) = std::fs::read(fonts.join(name)) {
            tree.files.push((format!("{}/{name}", crate::fonts::STORE_DIR), 0o644, data));
            found += 1;
        }
    }
    if found == 0 {
        crate::progress::note("no DejaVu fonts (`cargo xtask fonts fetch`): the shell will use the bitmap font")
    }
    // Alpine Shell's wallpapers and fonts (ADR 0127).
    for (path, data) in crate::wallpapers::tree()? {
        tree.files.push((path, 0o644, data));
    }
    let shell_fonts = crate::fonts::shell_tree();
    if shell_fonts.is_empty() {
        crate::progress::note("no shell fonts (`cargo xtask fonts fetch`): the shell draws in DejaVu Sans");
    }
    for (path, data) in shell_fonts {
        tree.files.push((path, 0o644, data));
    }
    // Alpine Shell's pointer: the Bibata theme's files (ADR 0252).
    let cursors = crate::cursors::tree();
    if cursors.is_empty() {
        crate::progress::note("no cursor theme (`cargo xtask cursors fetch`): the compositor draws its own pointer");
    }
    for (path, data) in cursors {
        tree.files.push((path, 0o644, data));
    }
    // BusyBox, when there is one (a shell for the Terminal, ADR 0134):
    // `/bin/busybox` and its applets, a home and a `/tmp`.
    match crate::busybox::obtain()? {
        Ok(bb) => {
            tree.files.push(("bin/busybox".into(), 0o755, bb.elf));
            for (dir, applets) in initramfs::BUSYBOX_APPLETS {
                for applet in *applets {
                    tree.symlinks.push((format!("{dir}/{applet}"), "/bin/busybox".into()));
                }
            }
        }
        Err(why) => {
            crate::progress::note(&format!("no BusyBox in the desktop image, so the Terminal has no shell: {why}"))
        }
    }
    tree.files.push(("root/.profile".into(), 0o644, b"export PS1='\\w \\$ '\n".to_vec()));
    tree.files.push(("tmp/.keep".into(), 0o644, Vec::new()));
    Ok(tree)
}

/// The settings disk `cargo xtask desktop` keeps between runs (ext2,
/// mounted on `/mnt`; the settings, keyboard shortcuts included, in
/// `/mnt/poly/shell.conf`).
pub const STATE_FILE: &str = "poly-desktop-state.img";

/// Size of the persistent desktop state disk (`64 MiB`): large enough to hold
/// desktop settings plus Poly's NT `C:` (`System32` + `SysWOW64` + stub DLLs +
/// registry hives) in initramfs-only desktop boots without hitting `ENOSPC`.
pub const STATE_DISK_BYTES: usize = 64 << 20;

/// Build a fresh desktop state disk image ([`STATE_DISK_BYTES`]).
pub fn state_disk_image() -> Result<Vec<u8>> {
    crate::ext2disk::state_image(STATE_DISK_BYTES, None)
}

/// Ensure `state` exists and is at least [`STATE_DISK_BYTES`]. An undersized
/// legacy state disk (e.g. an old 8 MiB `poly-desktop-state.img`) is migrated
/// in place while preserving `/poly/shell.conf`.
pub fn ensure_state_disk(state: &Path, fresh: bool) -> Result {
    if fresh || !state.exists() {
        let disk = state_disk_image()?;
        std::fs::write(state, disk).map_err(|e| format!("{}: {e}", state.display()))?;
        crate::progress::note(&format!("a new settings disk {} ({} MiB)", state.display(), STATE_DISK_BYTES >> 20));
        return Ok(());
    }
    let current_len = std::fs::metadata(state).map_err(|e| format!("{}: {e}", state.display()))?.len();
    if current_len < STATE_DISK_BYTES as u64 {
        let old = std::fs::read(state).map_err(|e| format!("{}: {e}", state.display()))?;
        let saved_conf = crate::ext2disk::read_shell_conf(&old);
        let disk = crate::ext2disk::state_image(STATE_DISK_BYTES, saved_conf.as_deref())?;
        let tmp = state.with_extension("img.tmp");
        std::fs::write(&tmp, disk).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, state).map_err(|e| format!("{}: {e}", state.display()))?;
        crate::progress::note(&format!(
            "enlarged settings disk {} from {} MiB to {} MiB{}",
            state.display(),
            current_len >> 20,
            STATE_DISK_BYTES >> 20,
            if saved_conf.is_some() { " (settings preserved)" } else { "" },
        ));
    } else {
        crate::progress::note(&format!(
            "the settings disk {} is kept from before (--fresh-state starts again)",
            state.display()
        ));
    }
    Ok(())
}

/// `cargo xtask desktop [--release] [--chromium] [--fresh-state] [--fresh-disk] [--size=WxH]
/// [--scale=N] [--memory=SIZE] [--cpus=N] [--qmp-port=PORT] [kernel args...]`: boot into the desktop in a QEMU window
/// (no window without a desktop: then a VNC display on port 5900). The
/// settings live on a small disk, `target/poly-desktop-state.img`, so they
/// survive from one run to the next (`--fresh-state` starts again with the
/// defaults).
///
/// The screen is [`SIZE`] times the host's display scale, with Poly's own
/// scale (`poly.display.scale=`) set to it, so text and icons are drawn
/// sharp at the host's pixel density instead of stretched by the host; a
/// smaller scale (or screen) where that would not fit the host's main
/// screen ([`hostscreen::fit`]). `--scale=N` and `--size=WxH` override them.
/// A scale other than 1 is given to the compositor as `--scale`, so it wins
/// over the scale in the saved settings.
///
/// `--memory=SIZE` and `--cpus=N` give the guest more (or less) than the
/// default [`MEMORY`] and `QEMU_CPUS` (ADR 0141); the desktop boot tests keep
/// their own sizes.
///
/// `--chromium` boots the same desktop from Chromium's root disk instead of
/// the small initramfs (ADR 0147): Poly's apps, wallpapers, fonts and
/// settings as usual, and Chromium in the launcher as the default browser.
/// Its packages are downloaded the first time (about 230 MB) and its disk
/// image (1.3 GB) made, then kept: it holds Chromium's profile, so
/// `--fresh-disk` starts it again. The default memory and CPUs are
/// Chromium's ([`crate::chromium::MEMORY`]); the window takes about a
/// minute to open. `--fresh-state`, `--test-apps`, `--scale`, `--size`,
/// `--memory`, `--cpus` and the kernel arguments apply as without it.
///
/// `--compositor-stats` has the compositor log its frame times every three seconds (`--stats`:
/// frames, composing, presenting, taking clients' pixels, key press to frame), on Chromium's disk
/// too, whose compositor takes its arguments from a file.
///
/// The guest has a sound card played through the host's speakers (`hostaudio`): virtio-sound
/// (else Intel HDA) on `dsound` (Windows), `pa` (Linux) or `coreaudio` (macOS). `--no-sound` leaves
/// it out; `--record-sound=FILE` (or `--record-sound FILE`) writes what the guest played to a WAV
/// file instead. A host whose audio cannot start still boots, with a card that plays into nothing.
///
/// `--build-only` builds everything and stops before the boot.
pub fn command(args: &[String]) -> Result {
    let ready = prepare(args)?;
    if args.iter().any(|a| a == "--build-only") {
        eprintln!("==> built: {}, {}, {}", ready.kernel.display(), ready.image.display(), ready.state.display());
        return Ok(());
    }
    boot(ready)
}

/// What [`prepare`] made for [`boot`].
#[derive(Debug)]
pub struct Prepared {
    kernel: PathBuf,
    /// The initramfs: the desktop's own, or with `--chromium` the one that
    /// switches to Chromium's disk.
    image: PathBuf,
    /// Chromium's disk (`--chromium`), or Chrome for Windows's (`--chrome-win`).
    chromium_disk: Option<PathBuf>,
    /// `--chrome-win`: the disk is Chrome for Windows's (`chrometry.rs`), not Chromium's.
    chrome_win: bool,
    /// `--greeter`: boot with the Phase 12 greeter / session chooser flag.
    greeter: bool,
    /// `--installer`: boot into the Phase 12 live OS installer launch path.
    installer: bool,
    state: PathBuf,
    size: (u32, u32),
    /// The compositor's scale as it takes it (`1`, `1.25`, `1.5`, `2`).
    scale: String,
    /// Whether `--scale` was given.
    asked: bool,
    host: Option<hostscreen::Screen>,
    qmp_port: Option<u16>,
    extra: Vec<String>,
    /// `--memory=` and `--cpus=` (ADR 0141).
    resources: crate::resources::Resources,
    /// The sound card and where it plays (`None`: `--no-sound`).
    sound: Option<crate::hostaudio::Plan>,
}

/// The options of [`command`] read, and everything built for the boot: the
/// kernel (with the native programs), the image and the settings disk, at
/// the same time (`cargo xtask start` shows them as a table, [`crate::progress`]).
pub fn prepare(args: &[String]) -> Result<Prepared> {
    let release = args.iter().any(|a| a == "--release");
    let fresh = args.iter().any(|a| a == "--fresh-state");
    let qmp_port = parse_qmp_port(args)?;
    let test_apps = args.iter().any(|a| a == "--test-apps");
    let greeter = args.iter().any(|a| a == "--greeter");
    let installer = args.iter().any(|a| a == "--installer");
    let chromium = args.iter().any(|a| a == "--chromium");
    let chrome_win = args.iter().any(|a| a == "--chrome-win");
    let fresh_disk = args.iter().any(|a| a == "--fresh-disk");
    if chromium && chrome_win {
        return Err("--chromium and --chrome-win are two different disks: choose one".into());
    }
    if fresh_disk && !chromium && !chrome_win {
        return Err("--fresh-disk is for --chromium's or --chrome-win's disk (the desktop's own image is made afresh every time)".into());
    }
    let value = |name: &str| args.iter().find_map(|a| a.strip_prefix(name)).map(str::to_string);
    // The scale asked for, in percent (ADR 0179: fractions too).
    let asked = match value("--scale=") {
        Some(v) => Some(parse_scale_percent(&v).ok_or(format!("--scale={v}: expected 1 to 4, such as 2, 1.5 or 150"))?),
        None => None,
    };
    let resources = crate::resources::Resources::from_args(args)?;
    let host = hostscreen::main_screen();
    // (size, scale) for the host's main screen.
    let fitted = host.map(|h| hostscreen::fit(SIZE, h, WINDOW_TITLE));
    let percent = asked.or(fitted.map(|f| f.1 * 100)).unwrap_or(100);
    let size = match value("--size=") {
        Some(v) => parse_size(&v).ok_or(format!("--size={v}: expected WxH, such as 2560x1600"))?,
        None => match fitted {
            Some((size, s)) if asked.is_none() || asked == Some(s * 100) => size,
            _ => (SIZE.0 * percent / 100, SIZE.1 * percent / 100),
        },
    };
    let scale = scale_text(percent);
    let mut extra: Vec<String> = args
        .iter()
        .enumerate()
        .filter(|&(i, a)| !a.starts_with("--") && !crate::hostaudio::is_record_file(args, i))
        .map(|(_, a)| a.clone())
        .collect();
    let sound = crate::hostaudio::for_desktop("qemu-system-x86_64", args)?;
    // `--compositor-stats`: the compositor reports frame, copy and key-to-frame times (ADR 0224).
    let stats = args.iter().any(|a| a == "--compositor-stats");
    if stats && !chromium {
        extra.push("poly.init.arg=--stats".to_string());
    }
    // And the kernel what showing the frames costs (ADR 0243).
    if stats {
        extra.push("poly.drm.stats".to_string());
    }
    let state = root().join("target").join(STATE_FILE);
    // What the compositor is asked on Chromium's disk, where its first
    // program is not its own (`poly-desktop` reads them from a file).
    let mut compositor_args = vec!["--settings".to_string(), CHROMIUM_SETTINGS.to_string()];
    if greeter {
        compositor_args.push("--greeter".to_string());
    }
    if installer {
        compositor_args.push("--installer".to_string());
    }
    if asked.is_some() || percent != 100 {
        compositor_args.extend(["--scale".to_string(), scale.to_string()]);
    }
    if stats {
        compositor_args.push("--stats".to_string());
    }
    let (kernel, image, disk) = thread::scope(|s| {
        let kernel = s.spawn(|| super::build_kernel(release));
        let disk = s.spawn(|| ensure_state_disk(&state, fresh));
        let image = if chrome_win {
            crate::chrometry::parts(fresh_disk).map(|p| (p.initrd, Some(p.disk)))
        } else if chromium {
            let files = crate::chromium::PolyFiles { test_apps, compositor_args, test_page: None };
            crate::chromium::apply_disk_size(args)
                .and_then(|()| crate::chromium::desktop_parts(&files, fresh_disk))
                .map(|p| (p.initrd, Some(p.disk)))
        } else {
            image_with_options(test_apps, installer).map(|i| (i, None))
        };
        let kernel = kernel.join().unwrap_or_else(|_| Err("building the kernel panicked".into()));
        (kernel, image, disk.join().unwrap_or_else(|_| Err("making the settings disk panicked".into())))
    });
    let (kernel, (image, chromium_disk)) = (kernel?, image?);
    disk?;
    Ok(Prepared {
        kernel,
        image,
        chromium_disk,
        chrome_win,
        greeter,
        installer,
        state,
        size,
        scale,
        asked: asked.is_some(),
        host,
        qmp_port,
        extra,
        resources,
        sound,
    })
}

/// Boot what [`prepare`] made, in QEMU's window.
pub fn boot(p: Prepared) -> Result {
    let Prepared {
        kernel,
        image,
        chromium_disk,
        chrome_win,
        greeter,
        installer,
        state,
        size,
        scale,
        asked,
        host,
        qmp_port,
        extra,
        resources,
        sound,
    } = p;
    // The compositor's `--scale` wins over the saved settings' scale (which
    // a run at another scale may have saved): asked for, or the host's when
    // that is not 1. At scale 1 the settings choose, as before.
    let force =
        if asked || scale != "1" { format!("poly.init.arg=--scale poly.init.arg={scale}") } else { String::new() };
    // From Chromium's disk the first program is the initramfs's shell, which
    // switches to the disk (`poly-desktop` there starts the compositor, with
    // the arguments `prepare` wrote for it); the settings disk is the second
    // virtio-blk disk, bound into the root disk (ADR 0147).
    let (memory, cpus, append) = match &chromium_disk {
        // Chrome for Windows: the desktop's own initramfs (with the launcher entry) and the disk the
        // NT personality keeps `C:` on, mounted beside the settings disk (`chrometry.rs`). Windows
        // apps live in output pixels at the scale's DPI, so Chrome (per-monitor DPI aware) draws
        // at 200 % itself instead of being enlarged (ADR 0219).
        Some(_) if chrome_win => (
            crate::chrometry::MEMORY,
            crate::chrometry::CPUS,
            append_mode(
                greeter,
                installer,
                format!(
                    "poly.mount={} poly.init.arg=--settings poly.init.arg=/mnt/poly/shell.conf console=ttyS0 poly.net=qemu poly.display.scale={scale} {force} poly.init.arg=--windows-hidpi {}",
                    crate::chrometry::mounts(true),
                    extra.join(" ")
                )
                .trim_end(),
            ),
        ),
        Some(_) => (
            crate::chromium::MEMORY,
            crate::chromium::CPUS.unwrap_or(crate::QEMU_CPUS),
            format!(
                "{} console=ttyS0 poly.terminal=off poly.net=qemu poly.mount=virtio1:/settings poly.display.scale={scale} {}",
                crate::chromium::INIT_ARGS,
                extra.join(" ")
            )
            .trim_end()
            .to_string(),
        ),
        None => (
            MEMORY,
            crate::QEMU_CPUS,
            if installer && !greeter {
                live_installer_append(
                    format!("{SETTINGS_ARGS} poly.display.scale={scale} {force} {}", extra.join(" ")).trim_end(),
                )
            } else {
                append_mode(
                    greeter,
                    installer,
                    format!("{SETTINGS_ARGS} poly.display.scale={scale} {force} {}", extra.join(" ")).trim_end(),
                )
            },
        ),
    };
    let mut cmd = crate::qemu_with(
        &kernel,
        &resources.memory(memory),
        resources.cpus_or(cpus),
        &append,
        super::Devices::None,
        "mon:stdio",
    );
    eprintln!("{}", resources.describe(memory, cpus));
    if let Some(port) = qmp_port {
        cmd.arg("-qmp").arg(format!("tcp:127.0.0.1:{port},server,nowait"));
    }
    if let Some(disk) = &chromium_disk {
        cmd.args(super::rootdisk::drive_args(disk));
    }
    cmd.arg("-initrd").arg(&image).args(devices_sized(size)).args(state_drive(&state));
    match &sound {
        Some(plan) => {
            cmd.args(plan.qemu_args());
            eprintln!("==> {}", plan.describe());
        }
        None => eprintln!("==> no sound card (--no-sound)"),
    }
    if chrome_win {
        cmd.args(crate::net::nic_args(None, false));
        eprintln!(
            "==> Chrome for Windows: open the launcher (the Windows key or Ctrl+Space), choose \"{}\"; its window takes about a minute to open",
            crate::chrometry::ENTRY_NAME
        );
    } else if chromium_disk.is_some() {
        cmd.args(crate::net::nic_args(None, false));
        eprintln!(
            "==> Chromium's window takes about a minute to open (more without a hypervisor); the launcher lists it as Chromium"
        );
    }
    if greeter {
        eprintln!("==> greeter mode (--greeter): /usr/share/wayland-sessions/poly.desktop & /etc/poly/session.conf");
    }
    if installer {
        eprintln!("==> live installer mode (--installer): launching with poly-os-installer.desktop");
    }
    eprintln!("==> screen {}x{} at scale {scale} (--size=WxH, --scale=N)", size.0, size.1);
    // A QMP socket to drive the desktop from outside (scripted checks on a
    // host without Unix sockets): `POLY_QEMU_QMP=tcp:127.0.0.1:4444`.
    if let Some(qmp) = std::env::var("POLY_QEMU_QMP").ok().filter(|q| !q.is_empty()) {
        cmd.args(["-qmp", &format!("{qmp},server=on,wait=off")]);
        eprintln!("==> QMP on {qmp} (POLY_QEMU_QMP)");
    }
    let sdl = window_display(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("qemu: {e}"))?;
    if let (true, Some(h)) = (sdl, host) {
        hostscreen::place_window(child.id(), size, h);
    }
    let _ = child.wait().map_err(|e| format!("qemu: {e}"))?;
    Ok(())
}

/// An optional loopback QMP TCP port for interactive desktop measurements.
fn parse_qmp_port(args: &[String]) -> Result<Option<u16>> {
    let Some(value) = args.iter().find_map(|a| a.strip_prefix("--qmp-port=")) else { return Ok(None) };
    let port = value
        .parse::<u16>()
        .ok()
        .filter(|p| *p != 0)
        .ok_or_else(|| format!("--qmp-port={value}: expected a TCP port from 1 to 65535"))?;
    Ok(Some(port))
}

/// The height of QEMU's window title bar, in logical pixels (room left
/// for it when the window is fitted to the screen).
const WINDOW_TITLE: u32 = 32;

/// A scale as `--scale=` gives it: a factor from 1 to 4 (`2`, `1.5`, `1.25`)
/// or a percentage from 100 to 400 (`150`, `150%`), as a percentage.
fn parse_scale_percent(v: &str) -> Option<u32> {
    let v = v.trim();
    let (digits, percent) = v.strip_suffix('%').map_or((v, false), |d| (d.trim(), true));
    let p = if let Some((whole, frac)) = digits.split_once('.') {
        if percent
            || frac.is_empty()
            || frac.len() > 2
            || !whole.chars().chain(frac.chars()).all(|c| c.is_ascii_digit())
        {
            return None;
        }
        let f: u32 = frac.parse().ok()?;
        whole.parse::<u32>().ok()? * 100 + if frac.len() == 1 { f * 10 } else { f }
    } else {
        let n: u32 = digits.parse().ok()?;
        if percent || n >= 100 { n } else { n * 100 }
    };
    (100..=400).contains(&p).then_some(p)
}

/// A percentage as the compositor reads it: `1`, `1.5`, `1.25`.
fn scale_text(percent: u32) -> String {
    match (percent / 100, percent % 100) {
        (w, 0) => format!("{w}"),
        (w, f) if f % 10 == 0 => format!("{w}.{}", f / 10),
        (w, f) => format!("{w}.{f:02}"),
    }
}

/// `WxH` as a screen size (each side 320 to 8192).
fn parse_size(v: &str) -> Option<(u32, u32)> {
    let (w, h) = v.split_once(['x', 'X'])?;
    let side = |s: &str| s.parse::<u32>().ok().filter(|n| (320..=8192).contains(n));
    Some((side(w)?, side(h)?))
}

/// The QEMU window an interactive desktop boot shows on (`POLY_QEMU_DISPLAY`
/// overrides it; VNC on port 5900 without a desktop); whether it is SDL's.
/// On Windows that is SDL, marked DPI-aware so Windows does not stretch it:
/// QEMU's GTK window there tells the guest its size in scaled units (a
/// 1280x800 screen became 640x480, stretched back up).
pub fn window_display(cmd: &mut std::process::Command) -> bool {
    if let Some(display) = std::env::var("POLY_QEMU_DISPLAY").ok().filter(|d| !d.is_empty()) {
        cmd.args(["-display", &display]);
        eprintln!("==> QEMU display {display} (POLY_QEMU_DISPLAY)");
        return display.starts_with("sdl");
    } else if cfg!(windows) {
        cmd.args(["-display", "sdl"]).env("SDL_WINDOWS_DPI_AWARENESS", "permonitorv2");
        eprintln!("==> the desktop is in QEMU's window; the Windows key or Ctrl+Space toggles the launcher");
        return true;
    } else if has_desktop() {
        eprintln!("==> the desktop is in QEMU's window; the Windows key or Ctrl+Space toggles the launcher");
    } else {
        cmd.args(["-display", "vnc=0.0.0.0:0"]);
        eprintln!("==> no desktop here: the screen is on VNC, port 5900 (Ctrl-A X quits)");
    }
    false
}

/// Where the screenshots go.
fn shots_dir() -> PathBuf {
    std::env::var_os("POLY_DESKTOP_SHOTS").map_or_else(|| root().join("target").join("desktop"), PathBuf::from)
}

/// The serial lines so far, shared with the thread that drives QEMU.
type Lines = Arc<Mutex<Vec<String>>>;

/// Wait until a line containing `text` came (`timeout`); returns it.
fn wait_line(lines: &Lines, text: &str, timeout: Duration) -> std::result::Result<String, String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(l) = lines.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|l| l.contains(text)) {
            return Ok(l.clone());
        }
        if Instant::now() > deadline {
            return Err(format!("no line {text:?} within {} s", timeout.as_secs()));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn key(qcode: &str, down: bool) -> String {
    format!(r#"{{"type": "key", "data": {{"down": {down}, "key": {{"type": "qcode", "data": "{qcode}"}}}}}}"#)
}

fn button(down: bool) -> String {
    format!(r#"{{"type": "btn", "data": {{"down": {down}, "button": "left"}}}}"#)
}

/// A tablet position for logical pixel (`x`, `y`) of the screen: the
/// compositor scales 0..0x7fff onto 0..size-1.
fn abs(x: i32, y: i32) -> Vec<String> {
    abs_in(SIZE, x, y)
}

/// [`abs`] on a screen of another size.
fn abs_in(size: (u32, u32), x: i32, y: i32) -> Vec<String> {
    let (w, h) = (i64::from(size.0) - 1, i64::from(size.1) - 1);
    let ax = (i64::from(x) * 0x7fff + w - 1) / w;
    let ay = (i64::from(y) * 0x7fff + h - 1) / h;
    vec![
        format!(r#"{{"type": "abs", "data": {{"axis": "x", "value": {ax}}}}}"#),
        format!(r#"{{"type": "abs", "data": {{"axis": "y", "value": {ay}}}}}"#),
    ]
}

/// The driver: QMP commands and the checks between them.
struct Driver {
    qmp: screen::Qmp,
    lines: Lines,
    shots: PathBuf,
    step: u32,
}

impl Driver {
    fn send(&mut self, events: &[String]) -> std::result::Result<(), String> {
        self.qmp.execute("input-send-event", &format!(r#"{{"events": [{}]}}"#, events.join(", ")))?;
        thread::sleep(Duration::from_millis(120));
        Ok(())
    }

    fn type_text(&mut self, keys: &[&str]) -> std::result::Result<(), String> {
        for k in keys {
            self.send(&[key(k, true)])?;
            self.send(&[key(k, false)])?;
        }
        Ok(())
    }

    /// A screenshot named for the step, read back.
    fn shot(&mut self, what: &str) -> std::result::Result<screen::Image, String> {
        self.step += 1;
        let png = self.shots.join(format!("desktop-{}-{what}.png", self.step));
        let ppm = self.shots.join(format!("desktop-{}-{what}.ppm", self.step));
        self.qmp.screendump(&png)?;
        self.qmp.screendump(&ppm)?;
        let img = screen::Image::read_ppm(&ppm)?;
        let _ = std::fs::remove_file(&ppm);
        eprintln!("==> screenshot {}", png.display());
        Ok(img)
    }

    /// [`Driver::shot`] again, up to `secs`, until `ok` holds of the picture:
    /// a client redraws at its own pace (slowly on QEMU's emulator), so a
    /// fixed sleep before one screenshot is a guess. Returns the last one.
    fn shot_until(
        &mut self,
        what: &str,
        secs: u64,
        ok: impl Fn(&screen::Image) -> bool,
    ) -> std::result::Result<screen::Image, String> {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            let img = self.shot(what)?;
            if ok(&img) || Instant::now() > deadline {
                return Ok(img);
            }
            thread::sleep(Duration::from_millis(1000));
        }
    }

    fn wait(&self, text: &str, secs: u64) -> std::result::Result<String, String> {
        wait_line(&self.lines, text, Duration::from_secs(secs))
    }
}

/// The window's position and size from the compositor's line
/// `window "Poly Demo" shown at X,Y size WxH`.
fn window_place(line: &str) -> Option<(i32, i32, i32, i32)> {
    let rest = line.split(" shown at ").nth(1)?;
    let (pos, size) = rest.split_once(" size ")?;
    let (x, y) = pos.split_once(',')?;
    let (w, h) = size.trim().split_once('x')?;
    Some((x.parse().ok()?, y.parse().ok()?, w.parse().ok()?, h.parse().ok()?))
}

fn expect(what: &str, ok: bool) -> std::result::Result<(), String> {
    if ok { Ok(()) } else { Err(format!("the desktop boot test: {what}")) }
}

/// Every step of the test (see the module documentation).
fn drive(socket: &Path, lines: Lines) -> std::result::Result<(), String> {
    let shots = shots_dir();
    std::fs::create_dir_all(&shots).map_err(|e| format!("{}: {e}", shots.display()))?;
    let qmp = screen::Qmp::connect(socket, Duration::from_secs(20))?;
    let mut d = Driver { qmp, lines, shots, step: 0 };
    thread::sleep(Duration::from_millis(500));

    // 1. The ridge, and no launcher: it is closed after a normal boot
    // (chrome-qa-3 item 6; a session asks for it with `--launcher`).
    let img = d.shot("desktop-at-start")?;
    expect("the screen is 1280x800", (img.width, img.height) == SIZE)?;
    expect("the ridge runs along the top", img.pixel(640, 6) == RIDGE && img.pixel(640, 20) == RIDGE)?;
    expect("the wallpaper is below the ridge", img.pixel(100, 26) != RIDGE && img.pixel(100, 700) != RIDGE)?;
    expect("no launcher after the boot", img.pixel(900, 40) != RIDGE && img.pixel(581, 64) != RIDGE)?;
    expect("the compositor says so", d.wait("desktop ready", 1)?.contains("launcher hidden"))?;

    // Typing on the empty desktop opens the launcher with what was typed:
    // the first letter is the query's first, none is lost.
    // Poly's own apps have their own icons (ADR 0146): the Files row's icon
    // box (x 296..324, y 114..142) shows the artwork's blue tile, not the
    // launcher's glyph. At its bottom, clear of the white folder.
    d.type_text(&["f", "i", "l", "e", "s"])?;
    d.wait("launcher query \"files\"", 30)?;
    expect("the first letter opened the launcher", d.wait("launcher query \"f\"", 1).is_ok())?;
    thread::sleep(Duration::from_millis(800));
    let img = d.shot("typed-on-desktop")?;
    let tile = img.pixel(310, 140);
    expect("Files shows its own icon (a blue tile)", tile[2] >= 0xc0 && tile[2] > tile[0] + 0x40)?;
    d.type_text(&["backspace"; 5])?;
    d.wait("launcher query \"\"", 30)?;
    thread::sleep(Duration::from_millis(800));

    // The launcher hangs from the ridge (Alpine Shell's look, ADR 0127):
    // nothing typed, its search row only, 720 wide, x 280..1000, y 24..72,
    // in the ridge's colour.
    let img = d.shot("launcher")?;
    expect("the launcher hangs from the ridge", img.pixel(900, 40) == RIDGE && img.pixel(581, 64) == RIDGE)?;
    expect("not outside the launcher", img.pixel(200, 40) != RIDGE && img.pixel(640, 90) != RIDGE)?;

    // 2. Type, list, launch.
    d.type_text(&["d", "e", "m", "o"])?;
    d.wait("launcher query \"demo\"", 30)?;
    thread::sleep(Duration::from_millis(800));
    let img = d.shot("typed")?;
    // Rows: the first, selected, is lighter than the panel.
    let row = img.pixel(640, 72 + 1 + 28 + 10);
    expect("the launcher lists apps (a selected row)", row != RIDGE && row[0] > RIDGE[0])?;
    d.type_text(&["ret"])?;
    d.wait("poly-compositor: launched Demo Window", 30)?;
    let line = d.wait("window \"Poly Demo\" shown at", 90)?;
    let (x, y, w, _h) = window_place(&line).ok_or_else(|| format!("unreadable window line {line:?}"))?;
    expect("the window is centred below the ridge", (x + w / 2 - 640).abs() <= 2 && y > 24)?;
    thread::sleep(Duration::from_millis(1500));
    let img = d.shot("window")?;
    let inside = (x as u32 + 20, y as u32 + 20);
    expect("the client's window is on the screen", img.pixel(inside.0, inside.1) == DEMO_A)?;
    expect("the launcher is gone", img.pixel(900, 40) != RIDGE)?;

    // 3. Pointer and keyboard reach the client.
    let mut ev = abs(x + w / 2, y + 30);
    d.send(&ev)?;
    d.send(&[button(true)])?;
    d.send(&[button(false)])?;
    d.type_text(&["a"])?;
    for line in [
        "wl-demo: keymap format 1 size",
        "wl-demo: keyboard enter",
        "wl-demo: pointer enter",
        "wl-demo: button 272 pressed",
        "wl-demo: key 30 pressed",
    ] {
        d.wait(line, 30)?;
    }
    expect("the keymap the client mapped is an XKB keymap", d.wait("wl-demo: keymap format 1", 1)?.contains("xkb ok"))?;
    thread::sleep(Duration::from_millis(1500));
    let img = d.shot("clicked")?;
    expect("the click recoloured the window", img.pixel(inside.0, inside.1) == DEMO_B)?;

    // 4. Drag the title bar (12 pixels above the content) by (100, 60).
    ev = abs(x + 40, y - 12);
    d.send(&ev)?;
    d.send(&[button(true)])?;
    for i in 1..=4 {
        d.send(&abs(x + 40 + 25 * i, y - 12 + 15 * i))?;
    }
    d.send(&[button(false)])?;
    thread::sleep(Duration::from_millis(1500));
    let img = d.shot("moved")?;
    let moved = (inside.0 + 100, inside.1 + 60);
    expect("the window moved with the drag", img.pixel(moved.0, moved.1) == DEMO_B)?;

    // 5. Q closes it; the launcher returns on the empty desktop.
    d.send(&abs(x + 100 + w / 2, y + 60 + 30))?;
    d.type_text(&["q"])?;
    d.wait("wl-demo: closed", 30)?;
    thread::sleep(Duration::from_millis(1500));
    let img = d.shot("empty-again")?;
    expect("the launcher is back on the empty desktop", img.pixel(900, 40) == RIDGE)?;

    startup_feedback(&mut d)?;

    // The built-in entry is a distinct launcher path from "Demo Window";
    // it must also draw, move, and close.
    d.wait(LAUNCHER_SHOWN, 30)?;
    let shown_before = count(&d.lines, "window \"Poly Demo\" shown at");
    d.type_text(&["p", "o", "l", "y", "spc", "d", "e", "m", "o"])?;
    d.wait("launcher query \"poly demo\"", 30)?;
    d.type_text(&["ret"])?;
    d.wait("poly-compositor: launched Poly Demo", 30)?;
    let line = wait_nth_line(&d.lines, "window \"Poly Demo\" shown at", shown_before + 1, 90)?;
    let (px, py, pw, _) = window_place(&line).ok_or_else(|| format!("unreadable window line {line:?}"))?;
    thread::sleep(Duration::from_millis(1200));
    let img = d.shot("poly-demo")?;
    expect("the built-in Poly Demo draws", img.pixel((px + 20) as u32, (py + 20) as u32) == DEMO_A)?;
    d.send(&abs(px + 40, py - 12))?;
    d.send(&[button(true)])?;
    for i in 1..=4 {
        d.send(&abs(px + 40 + 25 * i, py - 12 + 15 * i))?;
    }
    d.send(&[button(false)])?;
    thread::sleep(Duration::from_millis(1200));
    let img = d.shot("poly-demo-moved")?;
    expect("the built-in Poly Demo moves", img.pixel((px + 100 + 20) as u32, (py + 60 + 20) as u32) == DEMO_A)?;
    let closed = count(&d.lines, "wl-demo: closed");
    d.send(&abs(px + 100 + pw / 2, py + 60 + 30))?;
    d.type_text(&["q"])?;
    wait_nth(&d.lines, "wl-demo: closed", closed + 1, 30)?;
    wait_nth(&d.lines, "Poly Demo (pid", 2, 30)?;
    d.wait(LAUNCHER_SHOWN, 30)?;

    // The native protocol test is also an interactive launcher app: it must
    // pass its checks, keep the shared buffer visible, and respond to close.
    d.type_text(&["w", "a", "y", "l", "a", "n", "d", "spc", "t", "e", "s", "t", "spc", "c", "l", "i", "e", "n", "t"])?;
    d.wait("launcher query \"wayland test client\"", 30)?;
    d.type_text(&["ret"])?;
    d.wait("poly-compositor: launched Wayland Test Client", 30)?;
    let client_line = d.wait("window \"wl-client\" shown at", 30)?;
    let (cx, cy, cw, ch) =
        window_place(&client_line).ok_or_else(|| format!("unreadable window line {client_line:?}"))?;
    expect("the interactive protocol-test window is 64x48", (cw, ch) == (64, 48))?;
    d.wait("wl-client: ok", 30)?;
    thread::sleep(Duration::from_millis(500));
    let img = d.shot("wl-client")?;
    expect(
        "the protocol-test window's left half is drawn",
        img.pixel((cx + 5) as u32, (cy + 5) as u32) == [0x20, 0x60, 0xc0],
    )?;
    expect(
        "the protocol-test window's right half is drawn",
        img.pixel((cx + 40) as u32, (cy + 5) as u32) == [0xe0, 0x70, 0x20],
    )?;
    // The window is 64 wide: its title bar is mostly buttons, so grab the
    // few pixels left of them.
    d.send(&abs(cx + 3, cy - 12))?;
    d.send(&[button(true)])?;
    for i in 1..=4 {
        d.send(&abs(cx + 3 + 15 * i, cy - 12 + 10 * i))?;
    }
    d.send(&[button(false)])?;
    // The pointer off the window, so the theme's larger pointer (ADR 0252) covers no pixel looked at.
    d.send(&abs(cx + 63 + 200, cy + 28 + 200))?;
    thread::sleep(Duration::from_millis(1000));
    let img = d.shot("wl-client-moved")?;
    expect(
        "the protocol-test buffer moves with its frame",
        img.pixel((cx + 60 + 5) as u32, (cy + 40 + 5) as u32) == [0x20, 0x60, 0xc0],
    )?;
    chord(&mut d, &["alt", "f4"])?;
    d.wait("wl-client: closed", 30)?;
    wait_nth(&d.lines, "Wayland Test Client (pid", 2, 30)?;
    d.qmp.quit();
    Ok(())
}

/// Where the busy pointer is held in [`startup_feedback`]: the desktop,
/// clear of the window that appears in the middle.
const BUSY_AT: (i32, i32) = (900, 600);

/// How many pixels of the busy pointer's spinner area differ between two screenshots: to the
/// arrow's lower right for Poly's own (ADR 0167), the ring below the arrow for the cursor
/// theme's (`themed`, ADR 0252).
fn spinner_diff(a: &screen::Image, b: &screen::Image, themed: bool) -> usize {
    let (xs, ys) = if themed { (-2..14, 8..22) } else { (10..27, 8..28) };
    let mut n = 0;
    for y in BUSY_AT.1 + ys.start..BUSY_AT.1 + ys.end {
        for x in BUSY_AT.0 + xs.start..BUSY_AT.0 + xs.end {
            n += usize::from(a.pixel(x as u32, y as u32) != b.pixel(x as u32, y as u32));
        }
    }
    n
}

/// Step 6: startup feedback (ADR 0167). A slow app is started from the
/// launcher; until its window is mapped the pointer over the empty desktop
/// is the arrow with a turning spinner, and the compositor says so.
fn startup_feedback(d: &mut Driver) -> std::result::Result<(), String> {
    let off = count(&d.lines, "busy pointer off");
    let shown_before = count(&d.lines, "window \"Poly Demo\" shown at");
    let launcher_before = count(&d.lines, LAUNCHER_SHOWN);
    d.wait(LAUNCHER_SHOWN, 30)?;
    d.type_text(&["s", "l", "o", "w", "spc", "w", "i", "n", "d", "o", "w"])?;
    d.wait("launcher query \"slow window\"", 30)?;
    d.type_text(&["ret"])?;
    d.wait("poly-compositor: launched Slow Window", 30)?;
    wait_nth(&d.lines, "busy pointer on: launching Slow Window", 1, 30)?;
    // The pointer on the empty desktop, away from where the window will be.
    d.send(&abs(BUSY_AT.0, BUSY_AT.1))?;
    let busy_a = d.shot("busy-pointer")?;
    thread::sleep(Duration::from_millis(250));
    let busy_b = d.shot("busy-pointer-later")?;
    expect("the app has no window yet (the pointer is still busy)", count(&d.lines, "busy pointer off") == off)?;
    // The arrow is there (its white inside; the cursor theme's is a light grey, ADR 0252) ...
    let themed = count(&d.lines, "poly-compositor: cursor theme ") > 0;
    let tip = (BUSY_AT.0 as u32 + 2, BUSY_AT.1 as u32 + 4);
    let light = |img: &screen::Image| {
        let p = img.pixel(tip.0, tip.1);
        if themed { p.iter().all(|&c| c >= 0xe0) } else { p == [0xff, 0xff, 0xff] }
    };
    expect("the busy pointer is the arrow", light(&busy_a))?;
    // ... and its spinner turns (the pictures differ where it is).
    let turned = spinner_diff(&busy_a, &busy_b, themed);
    expect(&format!("the spinner turns ({turned} pixels differ)"), turned >= 4)?;
    // The window maps: the busy pointer ends, by the process (not a token).
    let line = d.wait("launch Slow Window:", 90)?;
    expect(&format!("the launch ended by its window ({line})"), line.contains("window mapped by pid"))?;
    wait_nth(&d.lines, "busy pointer off", off + 1, 30)?;
    let line = wait_nth_line(&d.lines, "window \"Poly Demo\" shown at", shown_before + 1, 90)?;
    let (x, y, w, _h) = window_place(&line).ok_or_else(|| format!("unreadable window line {line:?}"))?;
    expect("the window is clear of the busy pointer", x + w + 40 < BUSY_AT.0 || y + 300 < BUSY_AT.1)?;
    thread::sleep(Duration::from_millis(800));
    let normal = d.shot("normal-pointer")?;
    expect("the arrow stays", light(&normal))?;
    let gone = spinner_diff(&busy_a, &normal, themed);
    expect(&format!("the spinner is gone ({gone} pixels differ)"), gone >= 4)?;
    let calm = spinner_diff(&normal, &d.shot("normal-pointer-later")?, themed);
    expect(&format!("nothing turns any more ({calm} pixels differ)"), calm == 0)?;
    let closed = count(&d.lines, "wl-demo: closed");
    d.send(&abs(x + w / 2, y + 30))?;
    d.type_text(&["q"])?;
    wait_nth(&d.lines, "wl-demo: closed", closed + 1, 30)?;
    wait_nth(&d.lines, "Slow Window (pid", 1, 30)?;
    wait_nth(&d.lines, LAUNCHER_SHOWN, launcher_before + 1, 30)?;

    // The token path: the app activates its window with the token it was
    // launched with, which ends the wait.
    let off = count(&d.lines, "busy pointer off");
    let shown_before = count(&d.lines, "window \"Poly Demo\" shown at");
    d.type_text(&["s", "l", "o", "w", "spc", "a", "c", "t", "i", "v", "a", "t", "e", "d"])?;
    d.wait("launcher query \"slow activated\"", 30)?;
    d.type_text(&["ret"])?;
    wait_nth(&d.lines, "busy pointer on: launching Slow Activated", 1, 30)?;
    d.wait("wl-demo: activating with token poly-activation-", 90)?;
    let line = d.wait("launch Slow Activated:", 90)?;
    expect(&format!("the launch ended by its token ({line})"), line.contains("activated by its token"))?;
    expect("the busy pointer ended", count(&d.lines, "busy pointer off") == off + 1)?;
    let line = wait_nth_line(&d.lines, "window \"Poly Demo\" shown at", shown_before + 1, 90)?;
    let (x, y, w, _h) = window_place(&line).ok_or_else(|| format!("unreadable window line {line:?}"))?;
    thread::sleep(Duration::from_millis(800));
    let closed = count(&d.lines, "wl-demo: closed");
    d.send(&abs(x + w / 2, y + 30))?;
    d.type_text(&["q"])?;
    wait_nth(&d.lines, "wl-demo: closed", closed + 1, 30)?;
    wait_nth(&d.lines, "Slow Activated (pid", 1, 30)?;
    thread::sleep(Duration::from_millis(1000));
    Ok(())
}

/// A left click at logical (`x`, `y`).
fn click(d: &mut Driver, x: i32, y: i32) -> std::result::Result<(), String> {
    d.send(&abs(x, y))?;
    d.send(&[button(true)])?;
    d.send(&[button(false)])
}

/// Keys pressed together (in order) and released (in reverse).
fn chord(d: &mut Driver, keys: &[&str]) -> std::result::Result<(), String> {
    for k in keys {
        d.send(&[key(k, true)])?;
    }
    for k in keys.iter().rev() {
        d.send(&[key(k, false)])?;
    }
    Ok(())
}

/// The window's place from the newest line `window "TITLE" shown at`.
fn shown(d: &Driver, title: &str, secs: u64) -> std::result::Result<(i32, i32, i32, i32), String> {
    let line = d.wait(&format!("window \"{title}\" shown at"), secs)?;
    window_place(&line).ok_or_else(|| format!("unreadable window line {line:?}"))
}

/// What the compositor prints when a shortcut shows or hides the launcher.
const LAUNCHER_SHOWN: &str = "poly-compositor: launcher shown";
const LAUNCHER_HIDDEN: &str = "poly-compositor: launcher hidden";

/// How many lines so far contain `text`.
fn count(lines: &Lines, text: &str) -> usize {
    lines.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|l| l.contains(text)).count()
}

/// Wait for the `n`th line containing `text`.
fn wait_nth(lines: &Lines, text: &str, n: usize, secs: u64) -> std::result::Result<(), String> {
    wait_nth_line(lines, text, n, secs).map(|_| ())
}

/// Wait for and return the `n`th line containing `text`.
fn wait_nth_line(lines: &Lines, text: &str, n: usize, secs: u64) -> std::result::Result<String, String> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let lines = lines.lock().unwrap_or_else(|e| e.into_inner());
        let matching: Vec<String> = lines.iter().filter(|l| l.contains(text)).cloned().collect();
        if let Some(line) = matching.get(n.saturating_sub(1)) {
            return Ok(line.clone());
        }
        if Instant::now() > deadline {
            return Err(format!("{} of {n} lines {text:?} within {secs} s", matching.len()));
        }
        drop(lines);
        thread::sleep(Duration::from_millis(100));
    }
}

/// The work area's frame for a 1280×800 screen with the 24-pixel ridge:
/// what a maximized demo window's buffer is (less the frame).
const MAXIMIZED: &str = "wl-demo: size 1278x750";
/// The left or right half (Alpine's 8-pixel gap), less the frame.
const HALF: &str = "wl-demo: size 630x742";

/// Every step of the shell's boot test (see [`shell_boot_test`]).
fn drive_shell(socket: &Path, lines: Lines, sound: bool) -> std::result::Result<(), String> {
    let shots = shots_dir();
    std::fs::create_dir_all(&shots).map_err(|e| format!("{}: {e}", shots.display()))?;
    let qmp = screen::Qmp::connect(socket, Duration::from_secs(20))?;
    let mut d = Driver { qmp, lines: Arc::clone(&lines), shots, step: 100 };
    thread::sleep(Duration::from_millis(500));
    d.wait("session bus on unix:path=", 1)?;

    // The owner's way to start an app (ADR 0234): the Windows key, then the name, then Enter. After
    // a normal boot the launcher is closed (chrome-qa-3 item 6): the key opens it, the name typed
    // next goes into it, Enter starts the app below.
    let shown_before = count(&lines, LAUNCHER_SHOWN);
    d.type_text(&["meta_l"])?;
    wait_nth(&lines, LAUNCHER_SHOWN, shown_before + 1, 30)?;
    thread::sleep(Duration::from_millis(1000));
    expect("the Windows key opens the launcher at the start", d.shot("windows-key-at-start")?.pixel(900, 40) == RIDGE)?;

    // A no-window app must return to the launcher after its child exits.
    let launchers_shown = count(&lines, LAUNCHER_SHOWN);
    d.type_text(&["s", "e", "n", "d"])?;
    d.wait("launcher query \"send\"", 30)?;
    d.type_text(&["ret"])?;
    d.wait("notification 1 from Poly Test: \"Hello from a test client\"", 60)?;
    let exit = d.wait("exited with status", 60)?;
    expect("notify-send exited 0", exit.contains("Send Test Notification") && exit.contains("status 0"))?;
    wait_nth(&lines, LAUNCHER_SHOWN, launchers_shown + 1, 30)?;
    thread::sleep(Duration::from_millis(1000));
    let img = d.shot("notification-return")?;
    expect("the launcher returned after notify-send", img.pixel(900, 40) == RIDGE)?;
    // Shown again by the desktop: the Windows key keeps it this time too (ADR 0234).
    let hidden_before = count(&lines, LAUNCHER_HIDDEN);
    d.type_text(&["meta_l"])?;
    thread::sleep(Duration::from_millis(1000));
    expect(
        "the Windows key keeps the launcher the desktop showed again",
        count(&lines, LAUNCHER_HIDDEN) == hidden_before,
    )?;

    // 1. The demo window, maximized with the frame's middle button.
    d.type_text(&["d", "e", "m", "o"])?;
    d.wait("launcher query \"demo\"", 30)?;
    d.type_text(&["ret"])?;
    let (x, y, w, _h) = shown(&d, "Poly Demo", 90)?;
    thread::sleep(Duration::from_millis(1000));
    let max_button = (x + w - 4 - 8 - 22, y - 12);
    click(&mut d, max_button.0, max_button.1)?;
    d.wait(MAXIMIZED, 30)?;
    thread::sleep(Duration::from_millis(1500));
    let filled = |img: &screen::Image| img.pixel(40, 60) == DEMO_A && img.pixel(1240, 760) == DEMO_A;
    let img = d.shot_until("maximized", 30, filled)?;
    expect("the maximized window fills the work area", filled(&img))?;
    expect("the ridge stays above it", img.pixel(640, 6) == RIDGE)?;

    // 2. A double click on the title bar restores it.
    d.send(&abs(400, 24 + 12))?;
    d.send(&[button(true)])?;
    d.send(&[button(false)])?;
    d.send(&[button(true)])?;
    d.send(&[button(false)])?;
    d.wait("wl-demo: size 360x240", 30)?;
    thread::sleep(Duration::from_millis(1500));
    let img = d.shot("restored")?;
    expect("restored: the wallpaper shows again", img.pixel(40, 60) != DEMO_A)?;

    // 3. Super+Left tiles it to the left half.
    chord(&mut d, &["meta_l", "left"])?;
    d.wait("snapped Left to 4,28 632x768", 30)?;
    d.wait(HALF, 30)?;
    thread::sleep(Duration::from_millis(1500));
    let img = d.shot("tiled-left")?;
    expect("the left half", img.pixel(300, 700) == DEMO_A && img.pixel(1000, 700) != DEMO_A)?;
    let wallpaper = img.pixel(1000, 600);

    // 4. Dragged by its title bar to the right edge: the preview, then the
    // right half.
    d.send(&abs(300, 28 + 1 + 12))?;
    d.send(&[button(true)])?;
    for i in 1..=8 {
        d.send(&abs(300 + 122 * i, 41 + 45 * i))?;
    }
    d.send(&abs(1279, 400))?;
    thread::sleep(Duration::from_millis(1200));
    let img = d.shot("snap-preview")?;
    expect("the snap preview over the right half", img.pixel(1000, 600) != wallpaper)?;
    d.send(&[button(false)])?;
    d.wait("snapped Right to 644,28 632x768", 30)?;
    wait_nth(&lines, HALF, 2, 30)?;
    thread::sleep(Duration::from_millis(1500));
    let img = d.shot("tiled-right")?;
    expect("the right half", img.pixel(1000, 700) == DEMO_A && img.pixel(300, 700) != DEMO_A)?;

    // 5. A notification from a test client through the session bus, with
    // windows open (the second one: the first came at the start).
    chord(&mut d, &["ctrl", "spc"])?;
    d.type_text(&["s", "e", "n", "d"])?;
    wait_nth(&lines, "launcher query \"send\"", 2, 30)?;
    d.type_text(&["ret"])?;
    d.wait("notification 2 from Poly Test: \"Hello from a test client\"", 60)?;
    thread::sleep(Duration::from_millis(1500));
    let img = d.shot("notification")?;
    expect("the toast in the top right corner", img.pixel(1280 - 8 - 60, 24 + 8 + 40) == RIDGE)?;

    // 6. The settings window: the volume and the keyboard layout.
    chord(&mut d, &["meta_l", "i"])?;
    d.wait("settings window opened", 30)?;
    let (sx, sy, sw, sh) = shown(&d, "Settings", 30)?;
    expect("the settings window is 900x720", (sw, sh) == (900, 720))?;
    click(&mut d, sx + 400, sy + 339)?; // Home's card to Sound (ADR 0127: Alpine's current settings)
    thread::sleep(Duration::from_millis(1000));
    click(&mut d, sx + 691, sy + 178)?; // 30 % of the volume slider
    d.wait("settings saved to /mnt/poly/shell.conf", 30)?;
    if sound {
        d.wait("poly-compositor: volume 30", 30)?;
    }
    thread::sleep(Duration::from_millis(1500));
    d.shot("settings-sound")?;
    click(&mut d, sx + 100, sy + 138)?; // Keyboard in the Devices pages
    thread::sleep(Duration::from_millis(1000));
    click(&mut d, sx + 500, sy + 221)?; // German (Switzerland)
    d.wait("poly-compositor: keymap de-ch", 30)?;
    // The demo client got the new keymap.
    wait_nth(&lines, "wl-demo: keymap format 1", 2, 30)?;
    thread::sleep(Duration::from_millis(1500));
    d.shot("settings-keyboard")?;

    // 7. Keyboard shortcuts (ADR 0129): the Search hotkey rebound to
    // Ctrl+Alt+K in the settings with the pointer and keys; the new
    // combination opens and closes the launcher, the Windows key no longer
    // does; Restore all defaults brings the Windows key back.
    d.type_text(&["up", "up", "up"])?; // Keyboard -> Sound -> Displays -> Keyboard shortcuts
    thread::sleep(Duration::from_millis(800));
    click(&mut d, sx + 858, sy + 178)?; // the Search hotkey's Set
    thread::sleep(Duration::from_millis(800));
    d.shot("shortcut-recording")?;
    chord(&mut d, &["ctrl", "alt", "k"])?;
    d.wait("shortcut launcher is Ctrl+Alt+K", 30)?;
    thread::sleep(Duration::from_millis(1000));
    d.shot("shortcut-changed")?;
    let (shown, hidden) = (count(&lines, LAUNCHER_SHOWN), count(&lines, LAUNCHER_HIDDEN));
    d.type_text(&["meta_l"])?;
    thread::sleep(Duration::from_millis(1500));
    expect("the Windows key no longer toggles the launcher", count(&lines, LAUNCHER_SHOWN) == shown)?;
    chord(&mut d, &["ctrl", "alt", "k"])?;
    wait_nth(&lines, LAUNCHER_SHOWN, shown + 1, 30)?;
    thread::sleep(Duration::from_millis(1500));
    let img = d.shot("shortcut-launcher")?;
    expect("Ctrl+Alt+K opened the launcher", img.pixel(900, 40) == RIDGE)?;
    chord(&mut d, &["ctrl", "alt", "k"])?;
    wait_nth(&lines, LAUNCHER_HIDDEN, hidden + 1, 30)?;
    thread::sleep(Duration::from_millis(1000));
    click(&mut d, sx + 872, sy + 77)?; // Restore all defaults
    d.wait("every shortcut back to its default", 30)?;
    d.type_text(&["meta_l"])?;
    wait_nth(&lines, LAUNCHER_SHOWN, shown + 2, 30)?;
    d.type_text(&["meta_l"])?;
    wait_nth(&lines, LAUNCHER_HIDDEN, hidden + 2, 30)?;
    thread::sleep(Duration::from_millis(1000));

    // 8. Alt+Tab: the switcher over the windows; releasing Alt switches
    // back to the demo.
    d.send(&[key("alt", true)])?;
    d.send(&[key("tab", true)])?;
    d.send(&[key("tab", false)])?;
    d.wait("switcher open: [\"Settings\", \"Poly Demo\"]", 30)?;
    thread::sleep(Duration::from_millis(1500));
    let img = d.shot("switcher")?;
    expect("the switcher hangs from the ridge", img.pixel(640, 30) == RIDGE)?;
    d.send(&[key("alt", false)])?;
    d.wait("switched to \"Poly Demo\"", 30)?;

    // 9. Minimized with the frame's button, back with Alt+Tab.
    let min_button = (645 + 630 - 4 - 8 - 44, 53 - 12);
    click(&mut d, min_button.0, min_button.1)?;
    thread::sleep(Duration::from_millis(4000));
    let img = d.shot("minimized")?;
    expect("minimized: the right half shows no demo", img.pixel(1000, 700) != DEMO_A)?;
    d.send(&[key("alt", true)])?;
    d.send(&[key("tab", true)])?;
    d.send(&[key("tab", false)])?;
    d.send(&[key("alt", false)])?;
    wait_nth(&lines, "switched to \"Poly Demo\"", 2, 30)?;
    thread::sleep(Duration::from_millis(3000));
    let img = d.shot("unminimized")?;
    expect("back from the switcher", img.pixel(1000, 700) == DEMO_A)?;

    // 10. Alt+F4 closes it.
    chord(&mut d, &["alt", "f4"])?;
    d.wait("wl-demo: closed", 30)?;
    thread::sleep(Duration::from_millis(1000));
    d.qmp.quit();
    Ok(())
}

/// QEMU's devices for the shell's boot: the desktop's, a virtio-sound card
/// if QEMU has one, and the settings disk (the first virtio-blk device,
/// mounted on `/mnt`).
fn shell_devices(state: &Path, sound: bool) -> Vec<String> {
    let mut v = devices();
    if sound {
        v.extend(["-device", "virtio-sound-pci,audiodev=snd0", "-audiodev", "none,id=snd0"].map(String::from));
    }
    v.extend(state_drive(state));
    v
}

/// The settings disk as the first virtio-blk device.
pub(crate) fn state_drive(state: &Path) -> Vec<String> {
    vec![
        "-drive".to_string(),
        format!("if=none,id=state,format=raw,file={}", state.display()),
        "-device".to_string(),
        "virtio-blk-pci,drive=state,disable-legacy=on".to_string(),
    ]
}

/// The kernel's arguments for the settings disk: mounted on `/mnt`, the
/// compositor's settings file on it.
/// Where the settings file is on Chromium's disk: the settings disk, bound
/// into it at `/settings` (`chromium::overlay_script`).
const CHROMIUM_SETTINGS: &str = "/settings/poly/shell.conf";

const SETTINGS_ARGS: &str = "poly.mount=virtio0:/mnt poly.init.arg=--settings poly.init.arg=/mnt/poly/shell.conf";

/// The kernel command line of the shell's boots.
fn shell_append() -> String {
    append(SETTINGS_ARGS)
}

/// One boot of the shell test with `drive` run once the desktop is up.
fn shell_boot(
    kernel: &Path,
    syms: &Arc<Symbols>,
    image: &Path,
    state: &Path,
    sound: bool,
    drive: fn(&Path, Lines, bool) -> std::result::Result<(), String>,
) -> Result<(Boot, Option<std::result::Result<(), String>>)> {
    let socket = std::env::temp_dir().join(format!("poly-shell-qmp-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let mut qemu_args = vec![
        "-initrd".to_string(),
        image.display().to_string(),
        "-qmp".to_string(),
        format!("unix:{},server=on,wait=off", socket.display()),
    ];
    qemu_args.extend(shell_devices(state, sound));
    let lines: Lines = Arc::default();
    let result: Arc<Mutex<Option<std::result::Result<(), String>>>> = Arc::default();
    let (seen, outcome, path) = (Arc::clone(&lines), Arc::clone(&result), socket.clone());
    let mut started = false;
    let on_line = move |line: &str| {
        seen.lock().unwrap_or_else(|e| e.into_inner()).push(line.to_string());
        if !started && line.contains(READY) {
            started = true;
            let (lines, outcome, path) = (Arc::clone(&seen), Arc::clone(&outcome), path.clone());
            thread::spawn(move || {
                let r = drive(&path, lines, sound);
                *outcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            });
        }
    };
    let b: Result<Boot> = super::with_boot_timeout(Duration::from_secs(600), || {
        boot_with(kernel, syms, MEMORY, &shell_append(), super::Devices::None, &qemu_args, None, on_line)
    });
    let _ = std::fs::remove_file(&socket);
    let b = b?;
    let r = result.lock().unwrap_or_else(|e| e.into_inner()).take();
    Ok((b, r))
}

/// The second boot: up, then quit.
fn just_up(socket: &Path, _lines: Lines, _sound: bool) -> std::result::Result<(), String> {
    let mut qmp = screen::Qmp::connect(socket, Duration::from_secs(20))?;
    thread::sleep(Duration::from_millis(500));
    qmp.quit();
    Ok(())
}

/// Boot group `desktop-shell` (ADR 0117): window management (the frame's
/// maximize and minimize buttons, a double click on the title, Super+Left,
/// dragging to the right edge with the snap preview, Alt+Tab with the
/// switcher, Alt+F4), a notification sent by `notify-send` through
/// `org.freedesktop.Notifications` on the session bus, the settings
/// window changing the volume (through the mixer) and the keyboard layout
/// (the client gets the new keymap), and a keyboard shortcut rebound,
/// used and reset (ADR 0129); screenshots of each. A second boot
/// from the same disk reads the settings the first saved.
pub fn shell_boot_test(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    if cfg!(not(unix)) {
        eprintln!("==> skipped: the desktop shell boot test needs a Unix host (QMP)");
        return Ok(());
    }
    let image = image(true)?;
    let state = root().join("target").join("poly-shell-state.img");
    std::fs::write(&state, state_disk_image()?).map_err(|e| format!("{}: {e}", state.display()))?;
    let sound = crate::sound::qemu_has_virtio_sound();
    eprintln!(
        "==> boot test: the desktop shell (window management, notifications on the session bus, settings{})",
        if sound { ", the mixer on virtio-sound" } else { "; no virtio-sound in this QEMU" }
    );
    let (b, r) = shell_boot(kernel, syms, &image, &state, sound, drive_shell)?;
    for l in
        b.output.lines().filter(|l| l.contains("poly-compositor:") && (l.contains("cut off") || l.contains(": No ")))
    {
        eprintln!("    {l}");
    }
    match r {
        Some(Ok(())) => {}
        Some(Err(e)) => return Err(e),
        None if !b.output.contains(READY) => {
            return Err(format!("the desktop never came up (QEMU status {:?}, timed out: {})", b.status, b.timed_out));
        }
        None => return Err("the desktop shell boot test did not finish".into()),
    }
    eprintln!("==> boot test: the settings saved in the first boot are read in the second");
    let (b, r) = shell_boot(kernel, syms, &image, &state, sound, just_up)?;
    if let Some(Err(e)) = r {
        return Err(e);
    }
    expect("the second boot read the settings", b.output.contains("settings read from /mnt/poly/shell.conf"))?;
    expect("with the layout chosen in the first", b.output.contains("keymap de-ch"))?;
    Ok(())
}

/// The boot test.
pub fn boot_test(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    if cfg!(not(unix)) {
        eprintln!("==> skipped: the desktop boot test needs a Unix host (QMP)");
        return Ok(());
    }
    let image = image(true)?;
    eprintln!(
        "==> boot test: the desktop on virtio-gpu through DRM/KMS (ridge, launcher, typing, a client launched, \
         pointer and keyboard routed, a window dragged)"
    );
    let socket = std::env::temp_dir().join(format!("poly-desktop-qmp-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let mut qemu_args = vec![
        "-initrd".to_string(),
        image.display().to_string(),
        "-qmp".to_string(),
        format!("unix:{},server=on,wait=off", socket.display()),
    ];
    qemu_args.extend(devices());
    let lines: Lines = Arc::default();
    let result: Arc<Mutex<Option<std::result::Result<(), String>>>> = Arc::default();
    let (seen, outcome, path) = (Arc::clone(&lines), Arc::clone(&result), socket.clone());
    let mut started = false;
    let on_line = move |line: &str| {
        seen.lock().unwrap_or_else(|e| e.into_inner()).push(line.to_string());
        if !started && line.contains(READY) {
            started = true;
            let (lines, outcome, path) = (Arc::clone(&seen), Arc::clone(&outcome), path.clone());
            thread::spawn(move || {
                let r = drive(&path, lines);
                *outcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            });
        }
    };
    let b: Result<Boot> = super::with_boot_timeout(Duration::from_secs(420), || {
        boot_with(kernel, syms, MEMORY, &append(""), super::Devices::None, &qemu_args, None, on_line)
    });
    let _ = std::fs::remove_file(&socket);
    let b = b?;
    for l in b.output.lines().filter(|l| l.contains("poly-compositor:") && l.contains("cut off")) {
        eprintln!("    {l}");
    }
    match result.lock().unwrap_or_else(|e| e.into_inner()).take() {
        Some(Ok(())) => Ok(()),
        Some(Err(e)) => Err(e),
        None if !b.output.contains(READY) => {
            Err(format!("the desktop never came up (QEMU status {:?}, timed out: {})", b.status, b.timed_out))
        }
        None => Err("the desktop boot test did not finish".into()),
    }
}

/// Boot group `desktop-resize` (ADR 0145): the window showing the screen is
/// resized while the desktop runs, and the desktop follows. A VNC client
/// (QEMU's VNC server hands `SetDesktopSize` to the display device as the
/// size to take, as a window resize does) asks for other sizes; the virtio
/// GPU raises its display event, the kernel tells the compositor (a DRM
/// hotplug event), the compositor sets the new mode, and the shell, the
/// wallpaper and the windows lay out again:
///
/// 1. a maximized demo window fills the work area of a smaller screen
///    (1100x700), then of a larger one (1500x900), the ridge across the
///    whole width each time;
/// 2. restored, a floating window on a screen smaller than its place is
///    shifted onto the screen (700x500);
/// 3. a burst of sizes in a row ends on the last, and a sliver of a window
///    (320x240) gets the smallest screen (640x400).
///
/// A real window resize cannot be automated on this host's CI; the chain
/// from the device's event onward is what runs (a real SDL window resize
/// was tried by hand, see the ADR).
pub fn resize_boot_test(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    if cfg!(not(unix)) {
        eprintln!("==> skipped: the desktop-resize boot test needs a Unix host (QMP, a VNC socket)");
        return Ok(());
    }
    let image = image(true)?;
    eprintln!("==> boot test: the desktop follows the display's size (maximized and floating windows, the ridge)");
    let pid = std::process::id();
    let socket = std::env::temp_dir().join(format!("poly-resize-qmp-{pid}.sock"));
    let vnc = std::env::temp_dir().join(format!("poly-resize-vnc-{pid}.sock"));
    let _ = std::fs::remove_file(&socket);
    let _ = std::fs::remove_file(&vnc);
    let mut qemu_args = vec![
        "-initrd".to_string(),
        image.display().to_string(),
        "-qmp".to_string(),
        format!("unix:{},server=on,wait=off", socket.display()),
        "-vnc".to_string(),
        format!("unix:{}", vnc.display()),
    ];
    qemu_args.extend(devices());
    let lines: Lines = Arc::default();
    let result: Arc<Mutex<Option<std::result::Result<(), String>>>> = Arc::default();
    let (seen, outcome, (path, vnc_path)) = (Arc::clone(&lines), Arc::clone(&result), (socket.clone(), vnc.clone()));
    let mut started = false;
    let on_line = move |line: &str| {
        seen.lock().unwrap_or_else(|e| e.into_inner()).push(line.to_string());
        if !started && line.contains(READY) {
            started = true;
            let (lines, outcome, path, vnc_path) =
                (Arc::clone(&seen), Arc::clone(&outcome), path.clone(), vnc_path.clone());
            thread::spawn(move || {
                let r = drive_resize(&path, &vnc_path, lines);
                *outcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            });
        }
    };
    let b: Result<Boot> = super::with_boot_timeout(Duration::from_secs(420), || {
        boot_with(kernel, syms, MEMORY, &append(""), super::Devices::None, &qemu_args, None, on_line)
    });
    let _ = std::fs::remove_file(&socket);
    let _ = std::fs::remove_file(&vnc);
    let b = b?;
    match result.lock().unwrap_or_else(|e| e.into_inner()).take() {
        Some(Ok(())) => Ok(()),
        Some(Err(e)) => Err(e),
        None if !b.output.contains(READY) => {
            Err(format!("the desktop never came up (QEMU status {:?}, timed out: {})", b.status, b.timed_out))
        }
        None => Err("the desktop-resize boot test did not finish".into()),
    }
}

/// Boot group `desktop-scale` (ADR 0179): the display scale is switched to
/// 150 % in the settings while a window is open, and the desktop follows:
///
/// 1. the settings' Displays page offers 150 % and clicking it sets it
///    (`poly-compositor: scale 150%`), the screen staying 1280x800 physical
///    pixels and becoming 853x533 logical ones;
/// 2. the demo window's frame has the same border (2 pixels, one logical
///    pixel rounded) and title bar (36 pixels, 24 logical) as it is placed
///    anywhere, and its content starts right inside them, in one colour (no
///    blur at the edge);
/// 3. the shell's ridge is 36 pixels high with a sharp lower edge;
/// 4. a click at the physical place of the frame's maximize button reaches
///    it (the pointer, the drawing and the hit-testing use one conversion),
///    and the maximized window fills the work area.
pub fn scale_boot_test(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    if cfg!(not(unix)) {
        eprintln!("==> skipped: the desktop-scale boot test needs a Unix host (QMP)");
        return Ok(());
    }
    let image = image(true)?;
    eprintln!("==> boot test: the display scale switched to 150 % in the settings (shell, frames, pointer)");
    let socket = std::env::temp_dir().join(format!("poly-scale-qmp-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let mut qemu_args = vec![
        "-initrd".to_string(),
        image.display().to_string(),
        "-qmp".to_string(),
        format!("unix:{},server=on,wait=off", socket.display()),
    ];
    qemu_args.extend(devices());
    let lines: Lines = Arc::default();
    let result: Arc<Mutex<Option<std::result::Result<(), String>>>> = Arc::default();
    let (seen, outcome, path) = (Arc::clone(&lines), Arc::clone(&result), socket.clone());
    let mut started = false;
    let on_line = move |line: &str| {
        seen.lock().unwrap_or_else(|e| e.into_inner()).push(line.to_string());
        if !started && line.contains(READY) {
            started = true;
            let (lines, outcome, path) = (Arc::clone(&seen), Arc::clone(&outcome), path.clone());
            thread::spawn(move || {
                let r = drive_scale(&path, lines);
                *outcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            });
        }
    };
    let b: Result<Boot> = super::with_boot_timeout(Duration::from_secs(420), || {
        boot_with(kernel, syms, MEMORY, &append(""), super::Devices::None, &qemu_args, None, on_line)
    });
    let _ = std::fs::remove_file(&socket);
    let b = b?;
    match result.lock().unwrap_or_else(|e| e.into_inner()).take() {
        Some(Ok(())) => Ok(()),
        Some(Err(e)) => Err(e),
        None if !b.output.contains(READY) => {
            Err(format!("the desktop never came up (QEMU status {:?}, timed out: {})", b.status, b.timed_out))
        }
        None => Err("the desktop-scale boot test did not finish".into()),
    }
}

/// A logical length at 150 % in physical pixels (halves up, as
/// `Scale::px` rounds).
fn at_150(v: i32) -> i32 {
    (3 * v + 1).div_euclid(2)
}

/// The steps of `desktop-scale`.
fn drive_scale(socket: &Path, lines: Lines) -> std::result::Result<(), String> {
    let shots = shots_dir();
    std::fs::create_dir_all(&shots).map_err(|e| format!("{}: {e}", shots.display()))?;
    let qmp = screen::Qmp::connect(socket, Duration::from_secs(20))?;
    let mut d = Driver { qmp, lines, shots, step: 600 };
    let r = scale_steps(&mut d);
    if r.is_err() {
        // Do not leave QEMU running until the group's timeout.
        d.qmp.quit();
    }
    r
}

fn scale_steps(d: &mut Driver) -> std::result::Result<(), String> {
    thread::sleep(Duration::from_millis(500));
    let img = d.shot("scale-100")?;
    expect("the screen starts at 1280x800", (img.width, img.height) == SIZE)?;

    // The demo window, then the settings on its Displays page.
    d.type_text(&["d", "e", "m", "o"])?;
    d.wait("launcher query \"demo\"", 30)?;
    d.type_text(&["ret"])?;
    let (x, y, w, h) = shown(d, "Poly Demo", 90)?;
    thread::sleep(Duration::from_millis(1000));
    chord(d, &["meta_l", "i"])?;
    d.wait("settings window opened", 30)?;
    let (sx, sy, _, _) = shown(d, "Settings", 30)?;
    thread::sleep(Duration::from_millis(800));
    click(d, sx + 562, sy + 291)?; // Home's Displays card
    thread::sleep(Duration::from_millis(1000));
    d.shot("scale-displays-page")?;
    click(d, sx + 721, sy + 236)?; // 150 %
    d.wait("poly-compositor: scale 150%", 30)?;
    thread::sleep(Duration::from_millis(2000));
    d.shot("scale-150-settings")?;

    // The settings away; the demo window is what is left.
    chord(d, &["alt", "f4"])?;
    d.wait("settings window closed", 30)?;
    thread::sleep(Duration::from_millis(1500));
    // Its frame at 150 %: a 2 pixel border to the left of the content and a
    // 36 pixel title bar above it, whichever colours (active or not).
    let borders: [[u8; 3]; 2] = [[0x3b, 0x3b, 0x39], [0x2e, 0x2e, 0x2d]];
    let titles: [[u8; 3]; 2] = [[0x1a, 0x1a, 0x19], [0x24, 0x24, 0x23]];
    // The logical screen is 853x533: a window that reached below it was
    // shifted up until its frame (the border below included) is on it.
    let y = y.min(533 - 1 - h);
    let (cx, cy) = (at_150(x) as u32, at_150(y) as u32);
    // A row in the demo's top band (its middle has a stripe of another colour).
    let mid = cy + 20;
    let framed = |img: &screen::Image| {
        let left = |i: u32| img.pixel(cx - i, mid);
        let top = |i: u32| img.pixel(cx + 40, cy - i);
        img.pixel(cx, mid) == DEMO_A
            && borders.contains(&left(1))
            && borders.contains(&left(2))
            && !borders.contains(&left(3))
            && titles.contains(&top(1))
            && titles.contains(&top(36))
            && borders.contains(&top(37))
            && borders.contains(&top(38))
            && !borders.contains(&top(39))
    };
    let img = d.shot_until("scale-150-demo", 30, framed)?;
    let probe: Vec<_> = (1..=3).map(|i| img.pixel(cx - i, mid)).collect();
    let above: Vec<_> = [1, 36, 37, 38, 39].iter().map(|&i| img.pixel(cx + 40, cy - i)).collect();
    expect(
        &format!(
            "the demo window's frame at 150 % (content at {cx},{cy}, a 2 pixel border and a 36 pixel title bar):              content {:?}, left of it {probe:?}, above {above:?}",
            img.pixel(cx, mid)
        ),
        framed(&img),
    )?;
    // Nothing between the border and the content (no blurred seam), nor along
    // the content's right edge: only the content colour, then the border.
    let right = cx + at_150(w) as u32;
    expect(
        "the content's right edge is sharp",
        img.pixel(right - 1, mid) == DEMO_A && borders.contains(&img.pixel(right, mid)),
    )?;
    // The ridge: 36 pixels, one sharp lower edge (the wallpaper under it
    // differs from its colour).
    expect("the ridge is 36 pixels high", img.pixel(10, 35) == RIDGE && img.pixel(1270, 35) == RIDGE)?;
    expect("and ends there", img.pixel(1270, 36) != RIDGE && img.pixel(1270, 37) != RIDGE)?;

    // The pointer: the maximize button is hit where it is drawn (physical
    // pixels), 42 logical pixels left of the content's right edge.
    let (bx, by) = (at_150(x + w - 34), at_150(y - 12));
    d.send(&abs_in(SIZE, bx, by))?;
    d.send(&[button(true)])?;
    d.send(&[button(false)])?;
    // Logical 853x533: the work area less the frame and its border.
    d.wait("wl-demo: size 851x", 30)?;
    thread::sleep(Duration::from_millis(1500));
    let filled = |img: &screen::Image| img.pixel(60, 120) == DEMO_A && img.pixel(1200, 760) == DEMO_A;
    let img = d.shot_until("scale-150-maximized", 30, filled)?;
    expect("the maximized window fills the work area at 150 %", filled(&img))?;
    expect("the ridge stays above it", img.pixel(640, 10) == RIDGE)?;
    d.qmp.quit();
    Ok(())
}

/// Ask the display for a screen of `w` x `h` (the request only).
#[cfg(unix)]
fn ask_size(vnc: &Path, w: u32, h: u32) -> std::result::Result<(), String> {
    crate::rfb::request_size_at(vnc, w as u16, h as u16).map(|_| ())
}

#[cfg(not(unix))]
fn ask_size(_: &Path, _: u32, _: u32) -> std::result::Result<(), String> {
    Err("a VNC socket needs a Unix host".into())
}

/// Ask for a screen of `w` x `h` and wait until the compositor has it.
#[cfg(unix)]
fn resize_to(d: &Driver, vnc: &Path, w: u32, h: u32) -> std::result::Result<(), String> {
    let seen = count(&d.lines, "poly-compositor: screen resized to");
    ask_size(vnc, w, h)?;
    let line = wait_nth_line(&d.lines, "poly-compositor: screen resized to", seen + 1, 60)?;
    expect(
        &format!("the screen resized to {w}x{h} (the compositor says {line:?})"),
        line.contains(&format!("screen resized to {w}x{h} ")),
    )
}

#[cfg(not(unix))]
fn resize_to(_: &Driver, _: &Path, _: u32, _: u32) -> std::result::Result<(), String> {
    Err("a VNC socket needs a Unix host".into())
}

/// The steps of `desktop-resize`.
fn drive_resize(socket: &Path, vnc: &Path, lines: Lines) -> std::result::Result<(), String> {
    let shots = shots_dir();
    std::fs::create_dir_all(&shots).map_err(|e| format!("{}: {e}", shots.display()))?;
    let qmp = screen::Qmp::connect(socket, Duration::from_secs(20))?;
    let mut d = Driver { qmp, lines, shots, step: 300 };
    thread::sleep(Duration::from_millis(500));
    let img = d.shot("start")?;
    expect("the screen starts at 1280x800", (img.width, img.height) == SIZE)?;

    // The demo window, maximized with the frame's middle button.
    d.type_text(&["d", "e", "m", "o"])?;
    d.wait("launcher query \"demo\"", 30)?;
    d.type_text(&["ret"])?;
    let (x, y, w, h) = shown(&d, "Poly Demo", 90)?;
    thread::sleep(Duration::from_millis(1000));
    click(&mut d, x + w - 4 - 8 - 22, y - 12)?;
    d.wait(MAXIMIZED, 30)?;

    // A smaller screen: the maximized window is configured for its work
    // area (the ridge's 24 rows and the frame less), and the ridge spans it.
    let (sw, sh) = (1100u32, 700u32);
    resize_to(&d, vnc, sw, sh)?;
    d.wait(&format!("wl-demo: size {}x{}", sw - 2, sh - 50), 30)?;
    let filled = |img: &screen::Image| {
        (img.width, img.height) == (sw, sh) && img.pixel(40, 60) == DEMO_A && img.pixel(sw - 40, sh - 40) == DEMO_A
    };
    let img = d.shot_until("smaller", 30, filled)?;
    expect(&format!("the screen is {sw}x{sh}"), (img.width, img.height) == (sw, sh))?;
    expect("the maximized window fills the smaller work area", filled(&img))?;
    expect("the ridge spans the new width", img.pixel(sw - 10, 6) == RIDGE && img.pixel(10, 6) == RIDGE)?;

    // A larger one.
    let (lw, lh) = (1500u32, 900u32);
    resize_to(&d, vnc, lw, lh)?;
    d.wait(&format!("wl-demo: size {}x{}", lw - 2, lh - 50), 30)?;
    let filled = |img: &screen::Image| {
        (img.width, img.height) == (lw, lh) && img.pixel(40, 60) == DEMO_A && img.pixel(lw - 40, lh - 40) == DEMO_A
    };
    let img = d.shot_until("larger", 30, filled)?;
    expect("the maximized window fills the larger work area", filled(&img))?;
    expect("the ridge spans the new width again", img.pixel(lw - 10, 6) == RIDGE)?;

    // The pointer is routed by the new size: a double click on the title
    // restores the window (its title bar is at the top of the work area).
    let before = count(&d.lines, "wl-demo: size 360x240");
    d.send(&abs_in((lw, lh), 400, 24 + 12))?;
    for down in [true, false, true, false] {
        d.send(&[button(down)])?;
    }
    wait_nth(&d.lines, "wl-demo: size 360x240", before + 1, 30)?;

    // A screen smaller than the place the window goes back to: it is
    // shifted onto the screen, at its own size.
    let (tw, th) = (700u32, 500u32);
    resize_to(&d, vnc, tw, th)?;
    let (nx, ny) = (tw as i32 - (w + 1), th as i32 - (h + 1));
    let on_screen = |img: &screen::Image| {
        (img.width, img.height) == (tw, th) && img.pixel((nx + 20) as u32, (ny + 20) as u32) == DEMO_A
    };
    let img = d.shot_until("shifted", 30, on_screen)?;
    expect(
        &format!("the floating window ({w}x{h}) was shifted onto the {tw}x{th} screen, to {nx},{ny}"),
        on_screen(&img),
    )?;

    // A window dragged over many sizes: the requests come far faster than the
    // compositor follows (it takes the size that is there once things have
    // settled), and it ends on the last one, still drawing.
    let before = count(&d.lines, "poly-compositor: screen resized to");
    let burst = [(900u32, 600u32), (960, 640), (1024, 680), (1100, 720), (1180, 760), (1280, 800)];
    for &(w, h) in &burst {
        ask_size(vnc, w, h)?;
    }
    wait_nth(&d.lines, "poly-compositor: screen resized to 1280x800 ", 1, 60)?;
    let followed = count(&d.lines, "poly-compositor: screen resized to") - before;
    expect(
        &format!("a burst of {} sizes took {followed} mode sets", burst.len()),
        (1..=burst.len()).contains(&followed),
    )?;
    let img = d.shot_until("burst", 30, |img: &screen::Image| {
        (img.width, img.height) == SIZE && img.pixel(SIZE.0 - 10, 6) == RIDGE
    })?;
    expect("the screen is 1280x800 after the burst", (img.width, img.height) == SIZE)?;

    // A sliver of a window: the screen keeps to the smallest size.
    ask_size(vnc, 320, 240)?;
    wait_nth(&d.lines, "poly-compositor: screen resized to 640x400 ", 1, 60)?;
    let img = d.shot_until("smallest", 30, |img: &screen::Image| {
        (img.width, img.height) == (640, 400) && img.pixel(630, 6) == RIDGE
    })?;
    expect("the screen stops at 640x400 with the ridge across it", (img.width, img.height) == (640, 400))?;
    d.qmp.quit();
    Ok(())
}

/// The Windows GUI program of `desktop-win32` (`tests/windows/<name>.rs`).
pub(crate) const WIN32_TEST: &str = "win_gui_fill";
/// Where `pipeline win build` puts it.
const WIN32_BIN: &str = "target/pipeline/windows/desktop-bin";
/// Its desktop file.
const WIN32_DESKTOP_FILE: &str = "[Desktop Entry]\nType=Application\nName=Poly Fill\n\
    Comment=A Windows GUI program that fills its window\nExec=/win/win_gui_fill.exe\nKeywords=fill;windows;\n";
/// The colour it fills its client area with (`FILL`, RGB).
const WIN32_FILL: [u8; 3] = [0x8a, 0x47, 0xc0];
/// Its fill after a left click (`CLICKED`, RGB).
const WIN32_CLICKED: [u8; 3] = [0x22, 0xaa, 0x44];
/// Its client rectangle: the window at (40, 400), 400 x 300, less
/// Windows' non-client frame of an overlapped window (8, 31, 8, 8).
const WIN32_CLIENT: (i32, i32, i32, i32) = (48, 431, 384, 261);

/// Every step of `desktop-win32` (see the module documentation).
fn drive_win32(socket: &Path, lines: Lines) -> std::result::Result<(), String> {
    let shots = shots_dir();
    std::fs::create_dir_all(&shots).map_err(|e| format!("{}: {e}", shots.display()))?;
    let qmp = screen::Qmp::connect(socket, Duration::from_secs(20))?;
    let mut d = Driver { qmp, lines, shots, step: 200 };
    thread::sleep(Duration::from_millis(500));
    d.wait("poly-compositor: desktop link to Windows apps on /dev/win32k", 1)?;
    let before = d.shot("win32-before")?;

    // Typed into the launcher, the program starts and shows its window.
    d.type_text(&["f", "i", "l", "l"])?;
    d.wait("launcher query \"fill\"", 30)?;
    thread::sleep(Duration::from_millis(800));
    d.type_text(&["ret"])?;
    d.wait("poly-compositor: launched Poly Fill", 30)?;
    let (x, y, w, h) = shown(&d, "Poly Fill", 180)?;
    expect(
        &format!("the window is at its client rectangle {WIN32_CLIENT:?} (got {:?})", (x, y, w, h)),
        (x, y, w, h) == WIN32_CLIENT,
    )?;
    // The busy pointer of its launch ended by the window of its process
    // (win32k's link tells the compositor the process, ADR 0167), not by
    // the timeout.
    let line = d.wait("launch Poly Fill:", 60)?;
    expect(&format!("the Windows app's launch ended by its window ({line})"), line.contains("window mapped by pid"))?;
    // The fill comes with the first commit; give the frame time.
    thread::sleep(Duration::from_millis(3000));
    let img = d.shot("win32-window")?;
    let at = |dx: i32, dy: i32| img.pixel((x + dx) as u32, (y + dy) as u32);
    for (dx, dy) in [(1, 1), (w / 2, h / 2), (w - 2, h - 2), (1, h - 2), (w - 2, 1)] {
        expect(&format!("the client area is filled at +{dx},+{dy} (got {:?})", at(dx, dy)), at(dx, dy) == WIN32_FILL)?;
    }
    expect("nothing filled outside the client area", at(w + 6, h / 2) != WIN32_FILL && at(w / 2, h + 6) != WIN32_FILL)?;
    // The program draws white text in logical fonts (CreateFontW, ADR 0142)
    // below its typed characters. With the DejaVu fonts in the image these
    // are outlines in grey scale: white pixels and pixels between the fill
    // and white; without, the bitmap faces' white pixels only.
    let (mut white, mut mixed) = (0, 0);
    for py in 40..130 {
        for px in 10..240 {
            let p = at(px, py);
            if p == [255, 255, 255] {
                white += 1;
            } else if p != WIN32_FILL && (0..3).all(|c| p[c] >= WIN32_FILL[c]) {
                mixed += 1;
            }
        }
    }
    expect(&format!("the client area shows text ({white} white pixels)"), white > 100)?;
    if crate::fonts::cached().is_some() {
        expect(&format!("the text is antialiased ({mixed} pixels between the fill and white)"), mixed > 100)?;
    }
    // Poly's frame: the title bar above the client area is drawn (not the
    // wallpaper of before, not the fill).
    let title = ((x + w / 2) as u32, (y - 12) as u32);
    expect(
        "Poly's title bar is above the client area",
        img.pixel(title.0, title.1) != before.pixel(title.0, title.1) && img.pixel(title.0, title.1) != WIN32_FILL,
    )?;

    // Input through the desktop link (ADR 0136): a click reaches the
    // window (WM_LBUTTONDOWN), which repaints green through WM_PAINT.
    let (cx, cy) = (x + w / 2, y + h / 2);
    d.send(&abs(cx, cy))?;
    d.send(&[button(true)])?;
    d.send(&[button(false)])?;
    thread::sleep(Duration::from_millis(3000));
    let img = d.shot("win32-clicked")?;
    // Away from the pointer drawn at (cx, cy).
    let center = img.pixel((cx + 60) as u32, (cy + 40) as u32);
    expect(&format!("the click turned the window green (got {center:?})"), center == WIN32_CLICKED)?;
    // Typed keys reach it as WM_KEYDOWN / WM_CHAR: it draws them, black on
    // white, at its client area's top left.
    d.type_text(&["p", "o", "l", "y"])?;
    thread::sleep(Duration::from_millis(3000));
    let img = d.shot("win32-typed")?;
    let mut black = 0;
    for py in (y + 10)..(y + 26) {
        for px in (x + 10)..(x + 60) {
            if img.pixel(px as u32, py as u32) == [0, 0, 0] {
                black += 1;
            }
        }
    }
    expect(&format!("the typed characters are drawn ({black} black pixels)"), black > 20)?;
    expect("the rest stays green", img.pixel((cx + 60) as u32, (cy + 40) as u32) == WIN32_CLICKED)?;

    // Drag Poly's frame. The compositor must send Configure back over
    // /dev/win32k, not leave GetWindowRect at the program's old position.
    d.send(&abs(x + 120, y - 16))?;
    d.send(&[button(true)])?;
    for i in 1..=4 {
        d.send(&abs(x + 120 + 25 * i, y - 16 + 15 * i))?;
    }
    d.send(&[button(false)])?;
    thread::sleep(Duration::from_millis(1200));
    let img = d.shot("win32-moved")?;
    let moved = ((x + 100 + w / 2) as u32, (y + 60 + h / 2) as u32);
    // (green: the click above repainted it)
    expect("the Windows client area moves with Poly's frame", img.pixel(moved.0, moved.1) == WIN32_CLICKED)?;
    // The old top-left corner: the moved window (100 right, 60 down) no
    // longer covers it.
    expect("the old client position is cleared", img.pixel((x + 10) as u32, (y + 10) as u32) != WIN32_CLICKED)?;

    // The frame's close button sends WM_CLOSE to the Windows app through
    // the desktop link; its message loop destroys the window and exits.
    click(&mut d, x + 100 + w - 12, y + 60 - 13)?;
    wait_nth(&d.lines, "Poly Fill (pid", 2, 30)?;
    thread::sleep(Duration::from_millis(500));
    let img = d.shot("win32-closed")?;
    expect("the launcher returns after the Windows window closes", img.pixel(900, 40) == RIDGE)?;
    d.qmp.quit();
    Ok(())
}

/// The prebuild's part: build the Windows GUI test program of
/// `desktop-win32`; the files it made.
pub fn prebuild_windows_app() -> Result<Vec<PathBuf>> {
    let built = crate::sevenzip::pipeline(&["win", "build", "--tests", WIN32_TEST, "--out", WIN32_BIN])?;
    if !built.success() {
        return Err(format!("building {WIN32_TEST}.exe failed ({built})"));
    }
    Ok(crate::prebuilt::dir_files(&root().join(WIN32_BIN)))
}

/// Boot group `desktop-win32`: a Windows GUI program's window on Poly's
/// desktop through win32k's desktop link (ADR 0131).
pub fn win32_boot_test(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    if cfg!(not(unix)) {
        eprintln!("==> skipped: the desktop-win32 boot test needs a Unix host (QMP)");
        return Ok(());
    }
    let built = if crate::prebuilt::skip(
        "the desktop's Windows test program",
        &[root().join(WIN32_BIN).join(format!("{WIN32_TEST}.exe"))],
    )? {
        Ok(std::process::ExitStatus::default())
    } else {
        crate::sevenzip::pipeline(&["win", "build", "--tests", WIN32_TEST, "--out", WIN32_BIN])
    };
    match built {
        Ok(s) if s.success() => {}
        Ok(s) => {
            eprintln!("==> skipped: the desktop-win32 boot test: building {WIN32_TEST}.exe failed ({s})");
            return Ok(());
        }
        Err(e) => {
            eprintln!("==> skipped: the desktop-win32 boot test: {e}");
            return Ok(());
        }
    }
    let exe_path = root().join(WIN32_BIN).join(format!("{WIN32_TEST}.exe"));
    let exe = std::fs::read(&exe_path).map_err(|e| format!("{}: {e}", exe_path.display()))?;
    let extra = vec![
        (format!("win/{WIN32_TEST}.exe"), 0o755, exe),
        ("usr/share/applications/poly-fill.desktop".to_string(), 0o644, WIN32_DESKTOP_FILE.as_bytes().to_vec()),
    ];
    let image = image_with("poly-desktop-win32-initramfs.cpio", true, extra)?;
    eprintln!(
        "==> boot test: a Windows GUI program on the desktop through /dev/win32k (launched, filled, moved, closed)"
    );
    let socket = std::env::temp_dir().join(format!("poly-desktop-win32-qmp-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let mut qemu_args = vec![
        "-initrd".to_string(),
        image.display().to_string(),
        "-qmp".to_string(),
        format!("unix:{},server=on,wait=off", socket.display()),
    ];
    qemu_args.extend(devices());
    let lines: Lines = Arc::default();
    let result: Arc<Mutex<Option<std::result::Result<(), String>>>> = Arc::default();
    let (seen, outcome, path) = (Arc::clone(&lines), Arc::clone(&result), socket.clone());
    let mut started = false;
    let on_line = move |line: &str| {
        seen.lock().unwrap_or_else(|e| e.into_inner()).push(line.to_string());
        if !started && line.contains(READY) {
            started = true;
            let (lines, outcome, path) = (Arc::clone(&seen), Arc::clone(&outcome), path.clone());
            thread::spawn(move || {
                let r = drive_win32(&path, lines);
                *outcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            });
        }
    };
    let b: Result<Boot> = super::with_boot_timeout(Duration::from_secs(420), || {
        boot_with(kernel, syms, MEMORY, &append(""), super::Devices::None, &qemu_args, None, on_line)
    });
    let _ = std::fs::remove_file(&socket);
    let b = b?;
    match result.lock().unwrap_or_else(|e| e.into_inner()).take() {
        Some(Ok(())) => Ok(()),
        Some(Err(e)) => {
            for l in b.output.lines().filter(|l| l.contains("win32k") || l.contains("nt:") || l.contains("Poly Fill")) {
                eprintln!("    {l}");
            }
            Err(e)
        }
        None if !b.output.contains(READY) => {
            Err(format!("the desktop never came up (QEMU status {:?}, timed out: {})", b.status, b.timed_out))
        }
        None => Err("the desktop-win32 boot test did not finish".into()),
    }
}

/// The qcode (and whether Shift is held) that types `c` on the US layout.
fn qcode(c: char) -> Option<(String, bool)> {
    let plain = |s: &str| Some((s.to_string(), false));
    let shifted = |s: &str| Some((s.to_string(), true));
    match c {
        'a'..='z' | '0'..='9' => plain(&c.to_string()),
        'A'..='Z' => shifted(&c.to_ascii_lowercase().to_string()),
        ' ' => plain("spc"),
        '\n' => plain("ret"),
        '/' => plain("slash"),
        '.' => plain("dot"),
        '-' => plain("minus"),
        ';' => plain("semicolon"),
        '\'' => plain("apostrophe"),
        '\\' => plain("backslash"),
        ']' => plain("bracket_right"),
        '[' => plain("bracket_left"),
        '=' => plain("equal"),
        '>' => shifted("dot"),
        '<' => shifted("comma"),
        '|' => shifted("backslash"),
        '_' => shifted("minus"),
        '$' => shifted("4"),
        _ => None,
    }
}

/// Type `s` (US layout) as key presses.
fn type_str(d: &mut Driver, s: &str) -> std::result::Result<(), String> {
    for c in s.chars() {
        let (q, shift) = qcode(c).ok_or_else(|| format!("no key for {c:?}"))?;
        if shift {
            chord(d, &["shift", &q])?;
        } else {
            d.type_text(&[&q])?;
        }
    }
    Ok(())
}

/// Boot group `desktop-apps` (ADR 0134): Poly's own Terminal and Files.
/// Terminal from the launcher runs BusyBox's shell on a pseudo-terminal;
/// `echo hi > /tmp/x` is typed, and the file's contents come back through
/// the terminal. Files from the launcher goes to `/tmp` (Ctrl+L) and lists
/// `x`. Ctrl+Alt+T opens another Terminal, where `echo` and `ls` are typed
/// and their output is captured; Super+E opens Files again. Screenshots of
/// each step.
///
/// Files' Applications folder (ADR 0175): typed into the path bar, it
/// lists every installed app (Files, Settings and Terminal at least), in
/// the grid and the list; Terminal opened from it is started by the
/// compositor as from the launcher (a new shell on a pseudo-terminal), and
/// Settings, which no program could start, opens its window.
///
/// `POLY_DESKTOP_APPS_THEME=light` boots the desktop in the light theme
/// (its settings file in the image), for pictures of both themes: the
/// same steps, Files' colours checked against the light tokens.
pub fn apps_boot_test(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    if cfg!(not(unix)) {
        eprintln!("==> skipped: the desktop apps boot test needs a Unix host (QMP)");
        return Ok(());
    }
    if let Err(why) = crate::busybox::obtain()? {
        eprintln!("==> skipped: the desktop apps boot test needs BusyBox for the Terminal's shell: {why}");
        return Ok(());
    }
    let light = apps_light_theme();
    let image = if light {
        // The shell's settings where it looks without `--settings`.
        let settings = ("root/.config/poly/shell.conf".to_string(), 0o644, b"theme=light\n".to_vec());
        image_with("poly-desktop-light-initramfs.cpio", false, vec![settings])?
    } else {
        image(false)?
    };
    eprintln!("==> boot test: Poly's Files and Terminal (launched, a shell command typed, its file listed)");
    let socket = std::env::temp_dir().join(format!("poly-apps-qmp-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let mut qemu_args = vec![
        "-initrd".to_string(),
        image.display().to_string(),
        "-qmp".to_string(),
        format!("unix:{},server=on,wait=off", socket.display()),
    ];
    qemu_args.extend(devices());
    let lines: Lines = Arc::default();
    let result: Arc<Mutex<Option<std::result::Result<(), String>>>> = Arc::default();
    let (seen, outcome, path) = (Arc::clone(&lines), Arc::clone(&result), socket.clone());
    let mut started = false;
    let on_line = move |line: &str| {
        seen.lock().unwrap_or_else(|e| e.into_inner()).push(line.to_string());
        if !started && line.contains(READY) {
            started = true;
            let (lines, outcome, path) = (Arc::clone(&seen), Arc::clone(&outcome), path.clone());
            thread::spawn(move || {
                let r = drive_apps(&path, lines, light);
                *outcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            });
        }
    };
    let b: Result<Boot> = super::with_boot_timeout(Duration::from_secs(600), || {
        boot_with(kernel, syms, MEMORY, &append(""), super::Devices::None, &qemu_args, None, on_line)
    });
    let _ = std::fs::remove_file(&socket);
    let b = b?;
    for l in b.output.lines().filter(|l| l.contains("poly-files:") || l.contains("poly-terminal:")) {
        eprintln!("    {l}");
    }
    let r = result.lock().unwrap_or_else(|e| e.into_inner()).take();
    match r {
        Some(Ok(())) => {
            eprintln!("    ok: Terminal ran a command in BusyBox's shell; Files listed its file");
            eprintln!(
                "    ok: Files' Applications folder lists the installed apps and starts them as the launcher does"
            );
            Ok(())
        }
        Some(Err(e)) => Err(e),
        None if !b.output.contains(READY) => {
            Err(format!("the desktop never came up (QEMU status {:?}, timed out: {})", b.status, b.timed_out))
        }
        None => Err("the desktop apps boot test did not finish".into()),
    }
}

/// The lines of text in a rectangle of a screenshot: for each run of rows
/// that hold ink (a pixel that differs from `ground` by more than 24 in some
/// channel; rows less than 2 apart are one line), its first and last row and
/// the first and last column of ink. A Terminal's page has one run per line.
fn text_lines(img: &screen::Image, area: (u32, u32, u32, u32), ground: [u8; 3]) -> Vec<(u32, u32, u32, u32)> {
    let (x0, y0, x1, y1) = area;
    let (x1, y1) = (x1.min(img.width), y1.min(img.height));
    let ink = |x: u32, y: u32| img.pixel(x, y).iter().zip(ground).any(|(a, b)| a.abs_diff(b) > 24);
    let mut lines: Vec<(u32, u32, u32, u32)> = Vec::new();
    for y in y0..y1 {
        let cols: Vec<u32> = (x0..x1).filter(|&x| ink(x, y)).collect();
        let (Some(&first), Some(&last)) = (cols.first(), cols.last()) else { continue };
        match lines.last_mut() {
            Some(l) if y <= l.1 + 2 => {
                l.1 = y;
                l.2 = l.2.min(first);
                l.3 = l.3.max(last);
            }
            _ => lines.push((y, y, first, last)),
        }
    }
    lines
}

/// The steps of `desktop-apps`.
/// Whether the desktop apps test runs in the light theme
/// (`POLY_DESKTOP_APPS_THEME=light`).
fn apps_light_theme() -> bool {
    std::env::var("POLY_DESKTOP_APPS_THEME").is_ok_and(|t| t == "light")
}

/// The names in Files' line `poly-files: FOLDER (N items): NAMES`.
fn listed_names(line: &str) -> Vec<&str> {
    line.rsplit_once(" items): ").map_or(Vec::new(), |(_, names)| names.split(' ').collect())
}

/// In the focused Files window: go to the Applications folder by its name
/// in the path bar, and return what it lists.
fn go_to_applications(d: &mut Driver) -> std::result::Result<String, String> {
    let before = count(&d.lines, "poly-files: applications: (");
    chord(d, &["ctrl", "l"])?;
    thread::sleep(Duration::from_secs(2));
    type_str(d, "applications")?;
    thread::sleep(Duration::from_secs(2));
    d.type_text(&["ret"])?;
    wait_nth_line(&d.lines, "poly-files: applications: (", before + 1, 60)
}

fn drive_apps(socket: &Path, lines: Lines, light: bool) -> std::result::Result<(), String> {
    // Alpine's surfaces 0 and 1 in the theme the desktop was booted in.
    let (ground, surface) =
        if light { ([0xd6, 0xd6, 0xd6], [0xee, 0xee, 0xee]) } else { ([0x1a, 0x1a, 0x19], [0x21, 0x21, 0x20]) };
    let shots = shots_dir();
    std::fs::create_dir_all(&shots).map_err(|e| format!("{}: {e}", shots.display()))?;
    let qmp = screen::Qmp::connect(socket, Duration::from_secs(20))?;
    let mut d = Driver { qmp, lines, shots, step: 100 };
    thread::sleep(Duration::from_millis(500));

    // 1. Terminal from the launcher.
    type_str(&mut d, "terminal")?;
    d.wait("launcher query \"terminal\"", 30)?;
    thread::sleep(Duration::from_millis(500));
    d.type_text(&["ret"])?;
    d.wait("poly-compositor: launched Terminal", 30)?;
    let (tx, ty, tw, th) = shown(&d, "Terminal", 90)?;
    let shell = d.wait("poly-terminal: ", 30)?;
    expect("the terminal started a shell on a pseudo-terminal", shell.contains(" on /dev/pts/"))?;
    // The shell starts at the window's size, not at a placeholder that the
    // first layout then changes: a resized shell redraws its prompt, and
    // the prompt shows twice.
    expect(
        &format!("the shell started on a pty of the window's size, not 80x24 ({shell:?})"),
        shell.ends_with(')') && !shell.ends_with("(80x24)"),
    )?;
    // The prompt.
    thread::sleep(Duration::from_secs(4));
    expect(
        "the shell was not resized while it printed its prompt (the prompt would show twice)",
        count(&d.lines, "poly-terminal-pty: resized") == 0,
    )?;
    let img = d.shot("terminal")?;
    // The prompt shows once: a shell that redraws it (a resize after it
    // started) leaves a second short line `~ #` under the first. The lines
    // of the page are the banner (long) and the prompt (short, with the
    // cursor); a short line is narrower than 120 pixels and starts at the page's
    // left edge (the mouse pointer on the screenshot is not a line).
    let lines = text_lines(
        &img,
        (tx as u32 + 4, ty as u32 + 48, (tx + tw) as u32 - 4, (ty + th) as u32 - 4),
        [0x21, 0x21, 0x20],
    );
    let prompts = lines.iter().filter(|l| l.3 - l.2 < 120 && l.2 < tx as u32 + 40).count();
    expect(
        &format!("the Terminal shows one prompt, not a redrawn second one ({prompts} short lines in {lines:?})"),
        light || prompts == 1,
    )?;
    // The header on the ground, the screen on the page (dark theme).
    let page = img.pixel((tx + tw / 2) as u32, (ty + th - 6) as u32);
    expect("the terminal's page is Alpine's surface 1", light || page == [0x21, 0x21, 0x20])?;
    expect(
        "the terminal's header is the ground",
        light || img.pixel((tx + 200) as u32, (ty + 20) as u32) == [0x1a, 0x1a, 0x19],
    )?;

    // 2. A command, and its output read back through the terminal.
    type_str(&mut d, "echo hi > /tmp/x\n")?;
    thread::sleep(Duration::from_secs(2));
    type_str(&mut d, "printf '\\033]0;'; head -c 2 /tmp/x; printf '\\007'\n")?;
    let title = d.wait("poly-terminal: title ", 60)?;
    expect(
        &format!("the shell wrote hi into /tmp/x and the terminal read it ({title:?})"),
        title.ends_with("title hi"),
    )?;
    type_str(&mut d, "ls -l /tmp\n")?;
    thread::sleep(Duration::from_secs(3));
    d.shot("terminal-command")?;

    // 3. Files from the launcher, at /tmp.
    chord(&mut d, &["ctrl", "spc"])?;
    d.wait(LAUNCHER_SHOWN, 30)?;
    type_str(&mut d, "files")?;
    d.wait("launcher query \"files\"", 30)?;
    thread::sleep(Duration::from_millis(500));
    d.type_text(&["ret"])?;
    d.wait("poly-compositor: launched Files", 30)?;
    let (fx, fy, fw, fh) = shown(&d, "Files", 90)?;
    thread::sleep(Duration::from_secs(3));
    d.shot("files-home")?;
    // A click into its page gives it the keyboard.
    click(&mut d, fx + fw / 2, fy + fh / 2)?;
    thread::sleep(Duration::from_secs(2));
    chord(&mut d, &["ctrl", "l"])?;
    thread::sleep(Duration::from_secs(3));
    d.shot("files-path")?;
    type_str(&mut d, "/tmp")?;
    thread::sleep(Duration::from_secs(2));
    d.shot("files-path-typed")?;
    d.type_text(&["ret"])?;
    let listing = d.wait("poly-files: /tmp (", 60)?;
    expect(
        &format!("Files lists the terminal's file /tmp/x ({listing:?})"),
        listing.split(": ").nth(2).is_some_and(|names| names.split(' ').any(|n| n == "x")),
    )?;
    thread::sleep(Duration::from_secs(3));
    let img = d.shot("files-tmp")?;
    expect("the Files sidebar is the ground", img.pixel((fx + 100) as u32, (fy + fh - 20) as u32) == ground)?;
    expect("the Files page is surface 1", img.pixel((fx + fw - 40) as u32, (fy + fh / 2) as u32) == surface)?;
    // Grid view (Ctrl+2), for the picture.
    chord(&mut d, &["ctrl", "2"])?;
    thread::sleep(Duration::from_secs(2));
    d.shot("files-grid")?;

    // 3b. The Applications folder (ADR 0175): every installed app, the
    // launcher's own list, as tiles and as rows.
    let listing = go_to_applications(&mut d)?;
    let apps = listed_names(&listing);
    expect(
        &format!("Applications lists Files, Settings and Terminal ({listing:?})"),
        ["Files", "Settings", "Terminal"].iter().all(|a| apps.contains(a)),
    )?;
    thread::sleep(Duration::from_secs(3));
    let img = d.shot("files-applications-grid")?;
    expect("Applications is drawn on the page", img.pixel((fx + fw - 40) as u32, (fy + fh / 2) as u32) == surface)?;
    chord(&mut d, &["ctrl", "1"])?;
    thread::sleep(Duration::from_secs(2));
    d.shot("files-applications-list")?;
    // Terminal, found by typing its name, opened with Enter: the
    // compositor starts it, as from the launcher.
    let terminals = count(&d.lines, "poly-compositor: launched Terminal");
    let shells = count(&d.lines, " on /dev/pts/");
    type_str(&mut d, "te")?;
    thread::sleep(Duration::from_secs(2));
    d.shot("files-applications-selected")?;
    d.type_text(&["ret"])?;
    d.wait("poly-files: opened app Terminal (poly:Terminal)", 30)?;
    d.wait("poly-compositor: asked to open Terminal (poly:Terminal)", 30)?;
    wait_nth(&d.lines, "poly-compositor: launched Terminal", terminals + 1, 30)?;
    wait_nth(&d.lines, " on /dev/pts/", shells + 1, 60)?;
    expect(
        "Files started no program itself: the desktop did",
        count(&d.lines, "poly-files: opened /bin/poly-terminal") == 0,
    )?;
    thread::sleep(Duration::from_secs(3));
    d.shot("files-applications-opened-terminal")?;

    // 4. Ctrl+Alt+T opens a new terminal; type commands and check their output.
    let terminals = count(&d.lines, "poly-compositor: launched Terminal");
    let terminal_starts = count(&d.lines, " on /dev/pts/");
    chord(&mut d, &["ctrl", "alt", "t"])?;
    wait_nth(&d.lines, "poly-compositor: launched Terminal", terminals + 1, 30)?;
    wait_nth(&d.lines, " on /dev/pts/", terminal_starts + 1, 30)?;
    thread::sleep(Duration::from_secs(4));
    expect(
        "the second terminal's shell was not resized after it started either",
        count(&d.lines, "poly-terminal-pty: resized") == 0,
    )?;
    type_str(&mut d, "echo shortcut; ls -l /tmp; printf '\\033]0;'; ls -1 /tmp | tr -d '\\n'; printf '\\007'\n")?;
    let title = d.wait("poly-terminal: title x", 60)?;
    expect("the shortcut terminal ran ls and received its output", title.ends_with("title x"))?;
    thread::sleep(Duration::from_secs(2));
    d.shot("terminal-shortcut-output")?;

    // Super+E opens Files again.
    let files = count(&d.lines, "poly-compositor: launched Files");
    let file_windows = count(&d.lines, "window \"Files\" shown at");
    chord(&mut d, &["meta_l", "e"])?;
    wait_nth(&d.lines, "poly-compositor: launched Files", files + 1, 30)?;
    let second = wait_nth_line(&d.lines, "window \"Files\" shown at", file_windows + 1, 90)?;
    thread::sleep(Duration::from_secs(4));
    d.shot("shortcuts")?;

    // 5. In that Files window: Settings from Applications. It is the
    // shell's own window, which only the desktop can open.
    let (sx, sy, sw, sh) = window_place(&second).ok_or_else(|| format!("unreadable window line {second:?}"))?;
    click(&mut d, sx + sw / 2, sy + sh - 60)?;
    thread::sleep(Duration::from_secs(2));
    let listing = go_to_applications(&mut d)?;
    expect(&format!("Applications again ({listing:?})"), listed_names(&listing).contains(&"Settings"))?;
    type_str(&mut d, "se")?;
    thread::sleep(Duration::from_secs(2));
    d.type_text(&["ret"])?;
    d.wait("poly-compositor: asked to open Settings (poly:Settings)", 30)?;
    d.wait("poly-compositor: settings window opened", 30)?;
    thread::sleep(Duration::from_secs(3));
    d.shot("files-applications-opened-settings")?;
    d.qmp.quit();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_optional_loopback_qmp_port() {
        assert_eq!(parse_qmp_port(&[]).unwrap(), None);
        assert_eq!(parse_qmp_port(&["--qmp-port=4444".into()]).unwrap(), Some(4444));
        assert!(parse_qmp_port(&["--qmp-port=0".into()]).is_err());
        assert!(parse_qmp_port(&["--qmp-port=nope".into()]).is_err());
    }

    #[test]
    fn scales_are_factors_or_percentages() {
        for (text, percent) in [
            ("1", 100),
            ("2", 200),
            ("4", 400),
            ("1.5", 150),
            ("1.25", 125),
            ("1.75", 175),
            ("150", 150),
            ("125%", 125),
            ("2.0", 200),
        ] {
            assert_eq!(parse_scale_percent(text), Some(percent), "{text}");
        }
        for bad in ["", "0", "5", "99", "401", "1.", "1.234", "1.5%", "x", "-1"] {
            assert_eq!(parse_scale_percent(bad), None, "{bad:?}");
        }
        // What the compositor and the kernel's argument take back.
        assert_eq!([100, 125, 150, 175, 200].map(scale_text), ["1", "1.25", "1.5", "1.75", "2"]);
    }

    #[test]
    fn test_apps_are_absent_from_a_normal_image() {
        // Not hidden, absent: no test program, no test desktop file, so the
        // shell has nothing to list.
        assert_eq!(
            programs(false),
            ["poly-compositor", "notify-send", "poly-files", "poly-terminal", "poly-installer", "poly-foreign-bridged"]
        );
        assert!(application_files(false).is_empty());
        assert!(windows_app_files(false).is_empty());
        assert!(launcher_apps(false).is_empty());
        for test in TEST_PROGRAMS {
            assert!(!programs(false).contains(&test), "{test} is in a normal image");
        }
    }

    /// The desktop from Chromium's disk keeps its disk between boots: every
    /// file `--test-apps` puts on it is one the next boot removes (ADR 0147).
    #[test]
    fn everything_test_apps_add_to_a_kept_disk_is_removed_again() {
        let mut added: Vec<String> = TEST_PROGRAMS.iter().map(|p| format!("usr/bin/{p}")).collect();
        added.extend(application_files(true).into_iter().map(|(path, _, _)| path));
        added.push("usr/share/applications/poly-fill.desktop".to_string());
        added.push(format!("win/{WIN32_TEST}.exe"));
        for path in &added {
            assert!(TEST_ONLY_PATHS.contains(&path.as_str()), "{path} stays on a kept disk");
        }
        assert_eq!(TEST_ONLY_PATHS.len(), added.len());
        // And none of them is a path the plain desktop's apps use.
        for p in PROGRAMS {
            assert!(!TEST_ONLY_PATHS.contains(&format!("usr/bin/{p}").as_str()), "{p}");
        }
    }

    #[test]
    fn fresh_disk_is_chromiums() {
        let e = prepare(&["--fresh-disk".to_string()]).unwrap_err();
        assert!(e.contains("--chromium"), "{e}");
    }

    #[test]
    fn test_apps_come_with_their_programs_and_desktop_files() {
        let programs = programs(true);
        for test in TEST_PROGRAMS {
            assert!(programs.contains(&test), "{test} missing with --test-apps");
        }
        let files = application_files(true);
        let names: Vec<&str> = files
            .iter()
            .map(|(_, _, bytes)| {
                std::str::from_utf8(bytes).unwrap().lines().find_map(|line| line.strip_prefix("Name=")).unwrap()
            })
            .collect();
        assert_eq!(
            names,
            [
                "Poly Demo",
                "Demo Window",
                "Slow Window",
                "Slow Activated",
                "Wayland Test Client",
                "Send Test Notification"
            ]
        );
        let wl_client = files.iter().find(|(path, ..)| path.ends_with("wayland-test-client.desktop")).unwrap();
        assert!(String::from_utf8_lossy(&wl_client.2).contains("Exec=/bin/wl-client --interactive"));

        let apps = launcher_apps(true);
        for name in ["Poly Demo", "Wayland Test Client", "Demo Window", "Send Test Notification"] {
            assert!(apps.iter().any(|(app, _)| app == name), "{name} is not in the test launcher");
        }
    }

    #[test]
    fn the_kernel_command_line_has_no_test_flag() {
        // The compositor is the same program either way: the image decides.
        assert_eq!(append(""), "poly.init=/bin/poly-compositor poly.init.arg=--desktop poly.terminal=off");
    }

    #[test]
    fn finds_the_lines_of_text_in_a_screenshot() {
        let (w, h) = (40u32, 30u32);
        let mut rgb = vec![0x21u8; (w * h * 3) as usize];
        let mut ink = |x0: u32, x1: u32, y0: u32, y1: u32| {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let i = ((y * w + x) * 3) as usize;
                    rgb[i..i + 3].copy_from_slice(&[0xe0, 0xe0, 0xe0]);
                }
            }
        };
        // A wide line with a gap of one row in its glyphs, then a short one.
        ink(2, 30, 4, 6);
        ink(2, 20, 8, 10);
        ink(2, 8, 20, 25);
        let img = screen::Image { width: w, height: h, rgb };
        assert_eq!(text_lines(&img, (0, 0, w, h), [0x21; 3]), [(4, 10, 2, 30), (20, 25, 2, 8)]);
        // Only the area asked for.
        assert_eq!(text_lines(&img, (0, 12, w, h), [0x21; 3]), [(20, 25, 2, 8)]);
    }

    #[test]
    fn reads_the_names_files_lists() {
        assert_eq!(
            listed_names("[ 1.2] poly-files: applications: (4 items): Files Notifications Settings Terminal"),
            ["Files", "Notifications", "Settings", "Terminal"]
        );
        assert_eq!(listed_names("poly-files: /tmp (1 items): x"), ["x"]);
        assert!(listed_names("poly-files: 3 apps open files").is_empty());
    }

    #[test]
    fn reads_the_window_line() {
        let l = "    | poly-compositor: window \"Poly Demo\" shown at 460,302 size 360x240";
        assert_eq!(window_place(l), Some((460, 302, 360, 240)));
        assert_eq!(window_place("poly-compositor: window \"x\" shown at a,b size 1x1"), None);
    }

    #[test]
    fn tablet_positions_round_trip() {
        // The compositor maps v to v * 1279 / 0x7fff (rounded down).
        for x in [0, 1, 640, 1279] {
            let e = abs(x, 0);
            let v: i64 = e[0].split("\"value\": ").nth(1).unwrap().trim_end_matches("}}").parse().unwrap();
            assert_eq!(v * 1279 / 0x7fff, i64::from(x), "{x}");
        }
    }

    #[test]
    fn phase12_session_layout_includes_poly_desktop_config_and_bridge_autostart() {
        let base = phase12_session_files("poly", false);
        let poly = base.iter().find(|(p, ..)| p == POLY_WAYLAND_SESSION_PATH).expect("poly.desktop");
        let poly_text = std::str::from_utf8(&poly.2).unwrap();
        assert_eq!(poly.1, 0o644);
        assert!(poly_text.contains("[Desktop Entry]"));
        assert!(poly_text.contains("Type=Application"));
        assert!(poly_text.contains("Name=Poly Desktop"));
        assert!(poly_text.contains("Exec=/bin/poly-compositor --desktop"));
        assert!(poly_text.contains("DesktopNames=Poly"));

        let conf = base.iter().find(|(p, ..)| p == SYSTEM_SESSION_CONF_PATH).expect("session.conf");
        assert_eq!(std::str::from_utf8(&conf.2).unwrap().lines().last(), Some("default-session=poly"));

        let bridge = base.iter().find(|(p, ..)| p == FOREIGN_BRIDGE_AUTOSTART_PATH).expect("bridge autostart");
        let bridge_text = std::str::from_utf8(&bridge.2).unwrap();
        assert!(bridge_text.contains("Exec=/bin/poly-foreign-bridged"));
        assert!(bridge_text.contains("NotShowIn=Poly;"));

        assert!(!base.iter().any(|(p, ..)| p == OS_INSTALLER_DESKTOP_PATH));
        assert!(!base.iter().any(|(p, ..)| p == FIRST_BOOT_CONF_PATH));

        let live = phase12_session_files("gnome", true);
        let live_conf = live.iter().find(|(p, ..)| p == SYSTEM_SESSION_CONF_PATH).unwrap();
        assert!(std::str::from_utf8(&live_conf.2).unwrap().contains("default-session=gnome"));
        let inst = live.iter().find(|(p, ..)| p == OS_INSTALLER_DESKTOP_PATH).expect("poly-os-installer.desktop");
        assert!(std::str::from_utf8(&inst.2).unwrap().contains("Exec=/bin/poly-os-installer"));
        let fb = live.iter().find(|(p, ..)| p == FIRST_BOOT_CONF_PATH).expect("first-boot.conf");
        let fb_text = std::str::from_utf8(&fb.2).unwrap();
        assert!(fb_text.contains("mode=installer"));
        assert!(fb_text.contains("auto-login=false"));
    }

    #[test]
    fn phase12_boot_flags_compose_without_changing_default_append() {
        assert_eq!(append(""), "poly.init=/bin/poly-compositor poly.init.arg=--desktop poly.terminal=off");
        assert_eq!(
            append_mode(true, false, ""),
            "poly.init=/bin/poly-compositor poly.init.arg=--desktop poly.init.arg=--greeter poly.terminal=off"
        );
        assert_eq!(
            live_installer_append("poly.net=qemu"),
            "poly.init=/bin/poly-compositor poly.init.arg=--desktop poly.init.arg=--installer poly.terminal=off poly.net=qemu"
        );
        assert_eq!(
            append_mode(true, true, ""),
            "poly.init=/bin/poly-compositor poly.init.arg=--desktop poly.init.arg=--greeter poly.init.arg=--installer poly.terminal=off"
        );
        assert_eq!(
            crate::native::phase12_staged_paths(),
            ["bin/poly-greeter", "bin/poly-os-installer", "bin/poly-foreign-bridged"]
        );
    }

    #[test]
    fn state_disk_migrates_legacy_8mib_image_and_stages_nt_without_enospc() {
        use poly_block::RamDisk;
        use poly_ext2::{DeviceIo, Ext2, MountOptions};
        use poly_vfs::{Clock, DeviceId, FileSystem, FileType, NewNode, Timespec};

        struct ZeroClock;
        impl Clock for ZeroClock {
            fn now(&self) -> Timespec {
                Timespec::new(1_700_000_000, 0)
            }
        }

        let dir = std::env::temp_dir().join(format!("poly-xtask-state-disk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(STATE_FILE);

        // Simulate a legacy 8 MiB poly-desktop-state.img with saved user settings.
        let conf = b"theme=dark\nkeymap=de-ch\nscale=1.5\n";
        let legacy = crate::ext2disk::state_image(8 << 20, Some(conf)).unwrap();
        assert_eq!(legacy.len(), 8 << 20);
        std::fs::write(&path, &legacy).unwrap();

        // ensure_state_disk grows it to STATE_DISK_BYTES (64 MiB) and preserves shell.conf.
        ensure_state_disk(&path, false).unwrap();
        let mut migrated = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(migrated.len(), STATE_DISK_BYTES);
        assert_eq!(crate::ext2disk::read_shell_conf(&migrated).as_deref(), Some(&conf[..]));

        // Staging 25 MiB of simulated System32 + SysWOW64 DLLs into /poly/nt/c must never hit ENOSPC.
        let disk = RamDisk::new(&mut migrated, 512).unwrap();
        let io = DeviceIo::new(disk);
        let fs = Ext2::mount(&io, Arc::new(ZeroClock), MountOptions::default()).unwrap();
        let poly = fs.lookup(fs.root(), b"poly").unwrap();
        let nt = fs.mkdir(poly, b"nt", 0o755, 0, 0).unwrap();
        let c = fs.mkdir(nt, b"c", 0o755, 0, 0).unwrap();
        let win = fs.mkdir(c, b"Windows", 0o755, 0, 0).unwrap();
        let sys32 = fs.mkdir(win, b"System32", 0o755, 0, 0).unwrap();
        let wow64 = fs.mkdir(win, b"SysWOW64", 0o755, 0, 0).unwrap();
        let reg = NewNode { kind: FileType::Regular, perm: 0o644, uid: 0, gid: 0, rdev: DeviceId::new(0, 0) };
        let payload = vec![0x5Au8; 1 << 20];
        for i in 0..15 {
            let f = fs.create(sys32, format!("sys{i}.dll").as_bytes(), &reg).unwrap();
            fs.write(f, 0, &payload).unwrap();
        }
        for i in 0..10 {
            let f = fs.create(wow64, format!("wow{i}.dll").as_bytes(), &reg).unwrap();
            fs.write(f, 0, &payload).unwrap();
        }
        fs.unmount().unwrap();
    }
}
