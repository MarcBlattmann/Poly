//! Developer and CI entry point: `cargo xtask <command>`.
//!
//! Commands:
//!   start [--last | --print]
//!                       a menu in the terminal of everything below that boots or checks
//!                       (the desktop, Chromium's and the toolkits' disks, the kernel's shells,
//!                       boot test groups, CI parts) with their options; it remembers the last
//!                       choice (target/poly-start.json), so Enter runs it again; --last runs it
//!                       without the menu, --print shows the command it would run (start.rs)
//!   build [--release]   build the native programs (userland/native, native.rs) and the kernel
//!   prebuild <kernel|tools> [--list <file>]
//!                       CI's build jobs: build the kernel and native programs, or the
//!                       xtask, pipeline tool and Windows test programs, and list their
//!                       files for the artifact; the other jobs run with POLY_PREBUILT=1
//!                       to take them instead of building (prebuilt.rs, ADR 0156)
//!   run   [--release] [--gdb] [--no-disk] [--headless] [--virtio-gpu] [--memory=SIZE] [--cpus=N] [--busybox | --disk-root [--fresh-disk] | --initrd=<file> | --no-initrd] [kernel args...]
//!                       boot the kernel into its shell in QEMU (serial on stdio, Ctrl-A X quits)
//!                       with the test devices and a virtio-net NIC on QEMU's user
//!                       networking attached (--no-disk: without them),
//!                       the screen in a window when there is a desktop (--headless:
//!                       never); --gdb waits for a debugger on localhost:1234
//!                       (docs/DEBUGGING.md); the root file system is a small
//!                       initramfs with the native programs in /bin
//!                       (poly.init=/bin/native-hello runs one first; --initrd=<file>: that cpio archive instead,
//!                       --no-initrd: none; --busybox: BusyBox's image, booting into
//!                       BusyBox's init and a shell on the console, see busybox.rs;
//!                       add console=tty1 for the screen; --disk-root [--fresh-disk]: BusyBox's
//!                       init mounts the root disk (made if missing) and runs its bash, see
//!                       rootdisk.rs); --virtio-gpu: a virtio GPU instead of the
//!                       standard VGA (ADR 0102); --memory=SIZE (4G, 3072M) and --cpus=N: the
//!                       guest's RAM and virtual CPUs instead of the defaults, as on desktop,
//!                       chromium run and toolkits (resources.rs, ADR 0141)
//!   screenshot [--release] [--virtio-gpu] [--out <file>] [--wait <text>] [kernel args...]
//!                       boot headless, wait for a serial line containing <text>
//!                       (default: the self-test's verdict), save the screen to <file>
//!                       (default target/poly-screen.png; .ppm for PPM) and quit;
//!                       --virtio-gpu: the screen of a virtio GPU instead of the VGA
//!   desktop [--release] [--test-apps] [--chromium [--fresh-disk]] [--fresh-state] [--memory=SIZE] [--cpus=N] [kernel args...]
//!                       boot straight into Poly's desktop: the Wayland compositor and shell on a
//!                       virtio GPU through DRM/KMS, a virtio keyboard and tablet (desktop.rs,
//!                       ADR 0107); in QEMU's window, or on VNC port 5900 without a desktop; the settings
//!                       (keyboard shortcuts too) on target/poly-desktop-state.img, kept between runs;
//!                       --chromium: from Chromium's root disk, with Poly's apps and Chromium the
//!                       default browser (downloads its packages the first time, ADR 0147)
//!   test                host unit tests + kernel boot tests in QEMU
//!   aarch64 build|run|test [--release] [kernel args...]
//!                       the aarch64 boot stub (kernel/src/arch/aarch64, ADR 0154) on QEMU's
//!                       virt machine: build it, boot it with the serial port on the terminal,
//!                       or run its unit tests and boots (aarch64.rs)
//!   boot-tests [--list] [--shard <name>[,<name>...]]... [group...]
//!                       the boot tests alone: all, the groups named (`selftest` is
//!                       every `selftest-*`), or a CI shard's; --list lists them
//!   ci [part...]        everything CI checks: fmt, clippy, tests, coverage; or the
//!                       parts named (lint, host-tests, boot-tests, coverage,
//!                       pipeline, aarch64), as CI's parallel jobs run them
//!   ci lint --quick     fmt and clippy of only the crates with a file changed against
//!                       origin/main, and the source checks: seconds, before a commit;
//!                       the full `ci lint`, which CI runs, is the gate (quicklint.rs)
//!                       QEMU runs on KVM when /dev/kvm is usable, else on TCG;
//!                       POLY_QEMU_ACCEL=tcg|kvm|auto chooses (accel.rs);
//!                       POLY_QEMU_CPU=<model> names QEMU's CPU model
//!   symbolize [--release] [--elf <path>] [addr...]
//!                       print the kernel function at each address; with no
//!                       addresses, add symbols to the backtrace in a log on stdin
//!   coverage <args>     run the coverage tool (see tools/coverage)
//!   pipeline <args>     run the agent pipeline tool (see tools/pipeline, docs/AGENT_PIPELINE.md);
//!                       exits with the tool's own status
//!   dynamic-initramfs   build the dynamically linked test programs and an initramfs
//!                       with them and the host's ld.so and libraries (docs/DEBUGGING.md)
//!   busybox-initramfs   write the BusyBox image (BusyBox from the host or built; busybox.rs)
//!   busybox-test        only the BusyBox boot test of `test` (busybox.rs)
//!   root-disk           write the persistent root disk image target/poly-root-disk.img
//!                       (the host's bash, coreutils, Python, gcc; rootdisk.rs)
//!   root-disk-test      only the root disk boot test of `test` (rootdisk.rs)
//!   toolkits [--release] [--fresh-disk] [--memory=SIZE] [--cpus=N] [STEP...]
//!                       boot the toolkits' root disk (GTK, Qt, VLC; toolkits.rs, ADR 0120)
//!                       to the desktop and the console's bash, and run the steps
//!                       (run:LINE send:LINE expect:TEXT shot:NAME click:X,Y key:QCODE sleep:S)
//!   a64-diff [list | run [NAME...] | fuzz [--seed N] [--blocks N] [--family NAME]]
//!                       poly-a64 (the arm64 interpreter, ADR 0152) against qemu-aarch64: static
//!                       arm64 test programs (tests/a64) and generated one-instruction blocks, run
//!                       by both and compared; Linux with qemu-user, clang and lld only (elsewhere
//!                       it says so and succeeds); not part of `ci`
//!   macos fetch-chrome [x64|arm64]
//!                       download the pinned Chrome for Testing for macOS into the cache (macimports.rs)
//!   chrome-mac <fetch|stubs|disk|run>
//!                       download Chrome for Testing (mac-x64), generate x86_64 Mach-O stub frameworks,
//!                       build target/poly-chrome-mac-disk.img, and run it in QEMU (chromemac.rs)
//!   macos imports <app|zip|file|chrome-x64|chrome-arm64>... [--report <file.md>]
//!                       what a macOS app's Mach-O files link and import, by name, against the
//!                       SDK framework map in coverage/macos (ADR 0157; docs/macos/chrome-mac-imports.md)
//!   chromium lock|fetch|root [--reference]|disk
//!                       Chromium's root disk from pinned Debian packages (chromium.rs):
//!                       write the lock, download and check the packages, unpack them
//!                       (Linux), make target/poly-chromium-disk.img
//!   chromium [--release] [--fresh-disk] [--scale=N] [STEP...]
//!                       boot Chromium's disk to the desktop, steps as for toolkits (--scale=N: a HiDPI desktop)
//!   appkit [--out <dir>] [--cache-key]
//!                       build Poly's AppKit.framework (first slice), verify it, optionally copy
//!                       it into <dir>/System/Library/Frameworks (appkit.rs)
//!   quartzcore [--out <dir>] [--cache-key]
//!                       build Poly's QuartzCore.framework, verify it, optionally copy it into
//!                       <dir>/System/Library/Frameworks (quartzcore.rs)
//!   corefoundation [--out <dir>] [--cache-key]
//!                       build Poly's CoreFoundation.framework (or take it from the content-hash
//!                       cache), verify it, optionally copy it into <dir>/System/Library/Frameworks
//!                       (corefoundation.rs, ADR 0260)
//!   libsystem [--out <dir>] [--cache-key]
//!                       build Poly's libSystem.B.dylib and its sub-libraries (or take them from
//!                       the content-hash cache), verify them, optionally copy them into <dir>/usr/lib
//!                       (libsystem.rs, ADR 0258)
//!   libobjc [--out <dir>] build Poly's libobjc.A.dylib (or take it from the content-hash cache),
//!                       verify it, optionally copy it into <dir>/usr/lib (libobjc.rs, ADR 0261)
//!   ntdll [--out <file>] build our ntdll.dll (or take it from the content-hash
//!                       cache every kernel build uses) and verify its exports (ntdll.rs);
//!                       --cache-key: print the name it is cached under
//!   win32               the same for kernelbase.dll, kernel32.dll, ucrtbase.dll, msvcrt.dll and
//!                       the test programs (win32.rs)
//!   wow64               the same for the 32-bit (i686) ntdll.dll, kernelbase.dll, kernel32.dll
//!                       and the 32-bit test programs of tests/windows/wow64 (wow64.rs, ADR 0186)
//!   win fetch-7zip      download the pinned 7-Zip 7za.exe (x64) into the cache, checked (sevenzip.rs)
//!   win fetch-git       download and unpack the pinned MinGit (Git for Windows) into the cache,
//!                       checked, for the `git-win` boot test (gitwin.rs, ADR 0194)
//!   win imports <exe | 7zip> [--markdown <file>] [--check]
//!                       what a Windows program imports and what of it our DLLs lack
//!                       (winimports.rs, ADR 0087); --check fails unless every import binds
//!   win 7zip-diff [--kernel <elf>] [--build-kernel] [--target <poly.json>] [--markdown <file>]
//!                       run the 7-Zip scenario driver on Poly and compare it step by step
//!                       with its Windows recording (sevenzip.rs, ADR 0088)
//!   win 7zip-trace <stage | record <windows.json>... | diff [--kernel <elf>] [--target <poly.json>] [--markdown <file>] [--check]>
//!                       the traced scenario: the kit staged, a Windows reference recorded,
//!                       Poly compared with it call by call (sevenzip_trace.rs, ADR 0110)
//!   win-app imports --dir DIR [--markdown FILE]
//!   win-app run --dir DIR --exe REL [--mode console|desktop] [--steps ...] [--args "..."]
//!                       any unpacked Windows program: what it imports that Poly lacks; a run on
//!                       the console, or on the desktop with screenshots and input (winapps.rs)
//!   font [--check]      regenerate poly-gfx's glyph tables from the BDF fonts
//!                       in third_party/ (--check: fail if they are out of date)
//!   cursors fetch       download the pinned Bibata cursor theme into the cache (cursors.rs, ADR 0252)
//!   fonts fetch         download the pinned DejaVu fonts of the font store into the cache (fonts.rs)
//!   fonts list [pattern] [element...] | fonts match [--sort] <pattern>
//!                       fc-list / fc-match over them with Poly's fonts.conf (poly-font, ADR 0105)
//!   fonts render [--lcd] [--size <px>] [--width <px>] [--out <file.png>] <pattern> <text...>
//!                       render text in the matched font to a PNG
//!   wayland [--check]   regenerate poly-wayland's protocol modules from the Wayland
//!                       protocol XML in third_party/ (--check: fail if out of date; wayland.rs)

mod aarch64;
mod accel;
mod appkit;
mod asmlabels;
mod busybox;
mod chromecalls;
mod chromemac;
mod chrometrace;
mod chrometry;
mod chromewin;
mod chromium;
mod compositor;
mod compositor_kms;
mod conflicts;
mod console;
mod corefoundation;
mod cursors;
mod desktop;
mod drm;
mod dynamic;
mod ext2disk;
mod ext4disk;
mod font;
mod fonts;
mod foundation;
mod gitwin;
mod hostaudio;
mod hostfs;
mod hostscreen;
mod initramfs;
mod input;
mod installer;
mod installer2;
mod ktest;
mod libdispatch;
mod libobjc;
mod libsearch;
mod libsystem;
mod linuxchrome;
mod macfw;
mod macfw_av;
mod macfw_extra;
mod macfw_media;
mod macfw_net;
mod macfw_sys;
mod macho;
mod macho_a64;
mod macho_specs;
mod macimports;
mod mesa;
mod native;
mod net;
mod nls;
mod ntdll;
mod prebuilt;
mod programs;
mod progress;
mod quartzcore;
mod quicklint;
mod resources;
mod rfb;
mod rootdisk;
mod screen;
mod sevenzip;
mod sevenzip_trace;
mod sha256;
mod sound;
mod start;
mod symbols;
mod sysmsg;
mod term;
mod terminal;
mod toolkits;
mod unzip;
mod virgl;
mod wallpapers;
mod wayland;
mod win32;
mod winapp;
mod winapps;
mod winimports;
mod wintrace;
mod wow64;
mod xwayland;

use hostfs::UnixStream;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use symbols::Symbols;

type Result<T = ()> = std::result::Result<T, String>;

const BOOT_TIMEOUT: Duration = Duration::from_secs(60);

thread_local! {
    /// This thread's boot timeout ([`with_boot_timeout`]; [`BOOT_TIMEOUT`]
    /// unless a test asks for more).
    // It is `const`: clippy 1.97 still asks for it on x86_64-pc-windows-msvc.
    #[allow(clippy::missing_const_for_thread_local)]
    static THREAD_BOOT_TIMEOUT: std::cell::Cell<Duration> = const { std::cell::Cell::new(BOOT_TIMEOUT) };
}

/// How long a boot of this thread may run before it is killed.
fn boot_timeout() -> Duration {
    THREAD_BOOT_TIMEOUT.with(std::cell::Cell::get)
}

/// Run `f` with boots of this thread allowed `timeout` instead of
/// [`BOOT_TIMEOUT`] (a test whose program runs for longer, such as a
/// benchmark under TCG).
fn with_boot_timeout<T>(timeout: Duration, f: impl FnOnce() -> T) -> T {
    let old = THREAD_BOOT_TIMEOUT.with(|t| t.replace(timeout));
    let r = f();
    THREAD_BOOT_TIMEOUT.with(|t| t.set(old));
    r
}
/// Must match `selftest::PASS_MARKER` in the kernel.
const PASS_MARKER: &str = "POLY-SELFTEST: PASS";
/// QEMU exit statuses produced by the kernel's `qemu::ExitCode`.
const QEMU_SUCCESS: i32 = 33;
const QEMU_FAILURE: i32 = 35;
/// CPUs QEMU emulates unless a boot asks for another number (`-smp`); the
/// self-test boots check that ACPI reports exactly as many and that the
/// kernel brings them all up.
const QEMU_CPUS: u32 = 2;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = accel::init() {
        eprintln!("xtask: error: {e}");
        return ExitCode::FAILURE;
    }
    let result = match args.first().map(String::as_str) {
        Some("pipeline") => return pipeline_command(&args[1..]),
        Some("start") => start::command(&args[1..]),
        Some(name) if COMMANDS.contains(&name) => dispatch(&args),
        _ => {
            eprintln!("usage: cargo xtask <start|{}|pipeline> [--release]", COMMANDS.join("|"));
            eprintln!("       cargo xtask start: a menu of what to build and boot, remembering the last choice");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask: error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The commands [`dispatch`] runs (besides `start` and `pipeline`).
const COMMANDS: &[&str] = &[
    "build",
    "aarch64",
    "prebuild",
    "run",
    "screenshot",
    "desktop",
    "test",
    "boot-tests",
    "ci",
    "symbolize",
    "coverage",
    "font",
    "cursors",
    "fonts",
    "wayland",
    "nls-tables",
    "system-messages",
    "libsystem",
    "libdispatch",
    "libobjc",
    "corefoundation",
    "foundation",
    "iosurface",
    "coregraphics",
    "coretext",
    "iokit",
    "security",
    "systemconfiguration",
    "coreservices",
    "macfw-media",
    "appkit",
    "quartzcore",
    "macfw-net",
    "macfw-av",
    "macfw-extra",
    "macfw-sys",
    "ntdll",
    "win32",
    "wow64",
    "win",
    "dynamic-initramfs",
    "busybox-initramfs",
    "busybox-test",
    "root-disk",
    "root-disk-test",
    "toolkits",
    "chromium",
    "a64-diff",
    "chrome-mac",
    "chrome-win",
    "win-app",
    "macos",
];

/// Run `cargo xtask <args>`: the same functions for the command line and
/// for `cargo xtask start`'s menu.
fn dispatch(args: &[String]) -> Result {
    let release = args.iter().any(|a| a == "--release");
    let rest = args.get(1..).unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("build") => build_kernel(release).map(|_| ()),
        Some("aarch64") => aarch64::command(rest),
        Some("prebuild") => prebuilt::command(rest),
        Some("run") => run(rest),
        Some("screenshot") => screenshot(rest),
        Some("desktop") => desktop::command(rest),
        Some("test") => test(),
        Some("ci") => ci(rest),
        Some("boot-tests") => boot_tests_command(rest),
        Some("symbolize") => symbolize(rest),
        Some("coverage") => coverage(rest),
        Some("font") => font::run(&root(), rest),
        Some("nls-tables") => nls::run(&root(), rest),
        Some("system-messages") => sysmsg::run(&root(), rest),
        Some("cursors") => cursors::command(rest),
        Some("fonts") => fonts::command(rest),
        Some("wayland") => wayland::run(&root(), rest),
        Some("libsystem") => libsystem::command(rest),
        Some("libdispatch") => libdispatch::command(rest),
        Some("libobjc") => libobjc::command(rest),
        Some("corefoundation") => corefoundation::command(rest),
        Some("foundation") => foundation::command(rest),
        Some("iosurface") => macfw::command(&macfw::IOSURFACE, rest),
        Some("coregraphics") => macfw::command(&macfw::COREGRAPHICS, rest),
        Some("coretext") => macfw::command(&macfw::CORETEXT, rest),
        Some("iokit") => macfw::command(&macfw::IOKIT, rest),
        Some("security") => macfw::command(&macfw::SECURITY, rest),
        Some("systemconfiguration") => macfw::command(&macfw::SYSTEMCONFIGURATION, rest),
        Some("coreservices") => macfw::command(&macfw::CORESERVICES, rest),
        Some("macfw-media") => macfw_media::command(rest),
        Some("appkit") => appkit::command(rest),
        Some("quartzcore") => quartzcore::command(rest),
        Some("macfw-net") => macfw_net::command(rest),
        Some("macfw-av") => macfw_av::command(rest),
        Some("macfw-extra") => macfw_extra::command(rest),
        Some("macfw-sys") => macfw_sys::command(rest),
        Some("ntdll") => ntdll::command(rest),
        Some("win32") => win32::command(rest),
        Some("wow64") => wow64::command(rest),
        Some("win") => sevenzip::command(rest),
        Some("dynamic-initramfs") => dynamic::command(),
        Some("busybox-initramfs") => busybox::command(),
        Some("busybox-test") => busybox_test(),
        Some("root-disk") => rootdisk::command(),
        Some("root-disk-test") => root_disk_test(),
        Some("toolkits") => toolkits::command(rest),
        Some("chromium") => chromium::command(rest),
        Some("a64-diff") => a64_diff(rest),
        Some("chrome-mac") => chromemac::command(rest),
        Some("chrome-win") => chromewin::command(rest),
        Some("win-app") => winapps::command(rest),
        Some("macos") => macimports::command(rest),
        other => Err(format!("no command {other:?}")),
    }
}

/// `cargo xtask a64-diff [list | run [NAME...] | fuzz [--seed N] [--blocks N] [--family NAME]]`: the
/// differential tester of poly-a64 against `qemu-aarch64` (tools/a64diff, ADR 0152). Needs Linux, qemu-user,
/// clang and lld; elsewhere it says so and succeeds. Not part of `cargo xtask ci`.
fn a64_diff(args: &[String]) -> Result {
    let args: &[String] = if args.is_empty() { &["run".to_string()] } else { args };
    step("a64-diff", cargo().current_dir(root()).args(["run", "--quiet", "--package", "a64diff", "--"]).args(args))
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf()
}

fn kernel_dir() -> PathBuf {
    root().join("kernel")
}

fn cargo() -> Command {
    Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
}

/// Run `cmd`, a build step called `name`: its output on the terminal, or
/// in a log shown by `cargo xtask start`'s progress table ([`progress`]).
fn step(name: &str, cmd: &mut Command) -> Result {
    progress::step(name, cmd)
}

/// `cargo` run inside kernel/ (so kernel/.cargo/config.toml, target and
/// flags, applies), with our `ntdll.dll` and the Win32 DLLs up to date and
/// named in the environment for the kernel's `build.rs` to embed (ADR
/// 0071). The two are made at the same time (each its own cargo build in a
/// target directory of its own, or taken from the cache).
fn kernel_cargo() -> Result<Command> {
    let (dll, win32, wow64) = thread::scope(|s| {
        let dll = s.spawn(ntdll::ensure);
        let wow64 = s.spawn(wow64::ensure);
        let win32 = win32::ensure();
        (
            dll.join().unwrap_or_else(|_| Err("building ntdll.dll panicked".into())),
            win32,
            wow64.join().unwrap_or_else(|_| Err("building the 32-bit modules panicked".into())),
        )
    });
    let (dll, win32, wow64) = (dll?, win32?, wow64?);
    let mut cmd = cargo();
    cmd.current_dir(kernel_dir())
        .env(ntdll::KERNEL_ENV, dll)
        .env(win32::KERNEL_ENV, win32)
        .env(wow64::KERNEL_ENV, wow64);
    Ok(cmd)
}

/// Builds from inside kernel/ so kernel/.cargo/config.toml (target, flags) applies.
/// The native programs (`userland/native/`, ADR 0125) are built too: they
/// ship with the kernel, on every host. The kernel does not need them, so
/// they build at the same time (their own target directory, so the two
/// cargo runs do not wait for each other's lock).
fn build_kernel(release: bool) -> Result<PathBuf> {
    // CI's boot jobs take the build job's kernel and programs (prebuilt.rs).
    if prebuilt::skip("the kernel and the native programs", &[kernel_elf(release)])? {
        native::build()?;
        return Ok(kernel_elf(release));
    }
    let (native, kernel) = thread::scope(|s| {
        let native = s.spawn(native::build);
        let kernel = build_kernel_only(release);
        (native.join().unwrap_or_else(|_| Err("building the native programs panicked".into())), kernel)
    });
    native?;
    kernel?;
    Ok(kernel_elf(release))
}

/// The kernel alone (the prebuild's `kernel` part builds the native programs
/// in a job of its own).
fn build_kernel_only(release: bool) -> Result {
    let mut cmd = kernel_cargo()?;
    cmd.arg("build");
    if release {
        cmd.arg("--release");
    }
    step("build kernel", &mut cmd)
}

/// Where `build_kernel` puts the kernel ELF.
fn kernel_elf(release: bool) -> PathBuf {
    let profile = if release { "release" } else { "debug" };
    kernel_dir().join("target/x86_64-unknown-none").join(profile).join("poly-kernel")
}

/// Guest RAM for `cargo xtask run` and most boot tests.
const DEFAULT_MEMORY: &str = "256M";

/// Kernel flag saying the test disk is attached; the kernel's block and
/// virtio-blk tests then require it (`block::TEST_DISK_FLAG`).
const TEST_DISK_FLAG: &str = "poly.test.disk";
/// Size of the test disk in 512-byte sectors (`block::TEST_DISK_SECTORS`).
const TEST_DISK_SECTORS: u32 = 2048;

/// Sector `sector` of the test disk: "POLY", the sector number (le32), then
/// bytes that depend on the sector and the position. Must match
/// `block::test_pattern` in the kernel.
fn test_disk_sector(sector: u32) -> [u8; 512] {
    let mut s = [0u8; 512];
    s[..4].copy_from_slice(b"POLY");
    s[4..8].copy_from_slice(&sector.to_le_bytes());
    for (i, b) in s.iter_mut().enumerate().skip(8) {
        *b = sector.wrapping_mul(31).wrapping_add(i as u32) as u8;
    }
    s
}

/// Write a fresh test disk image (1 MiB, raw) into the target directory and
/// return its path. Rewritten on every boot so a write test that went wrong
/// cannot leak into the next run.
fn test_disk() -> Result<PathBuf> {
    let path = root().join("target").join("poly-test-disk.img");
    let image: Vec<u8> = (0..TEST_DISK_SECTORS).flat_map(test_disk_sector).collect();
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::write(&path, image).map_err(|e| format!("{}: {e}", path.display()))?;
    // The ext2 and ext4 test disks go next to it (`qemu` attaches them
    // from there).
    ext2disk::write_next_to(&path)?;
    ext4disk::write_next_to(&path)?;
    Ok(path)
}

/// Kernel flag that starts the shell after the tests even with
/// `poly.qemu_exit` (`shell::SHELL_FLAG`).
const SHELL_FLAG: &str = "poly.shell";

/// Kernel flag saying QEMU's `edu` device is attached, a function with MSI
/// and no MSI-X; the kernel's MSI test then requires it
/// (`pci::TEST_MSI_FLAG`).
const TEST_MSI_FLAG: &str = "poly.test.msi";

/// Kernel flag saying the boot has a display, which QEMU's `q35` machine
/// always has unless told otherwise (`-vga none`); the kernel's display
/// tests then require it (`display::TEST_DISPLAY_FLAG`).
const TEST_DISPLAY_FLAG: &str = "poly.test.display";
/// The mode the kernel sets without `poly.display=` (`display::DEFAULT_MODE`).
const DEFAULT_DISPLAY: (u32, u32) = (1280, 800);
/// The mode the screenshot boot test asks for, so the command line option
/// is tested too.
const SCREENSHOT_DISPLAY: (u32, u32) = (1024, 768);

/// Kernel flag saying the boot has a virtio GPU (and no VGA); the kernel's
/// display tests then require the display to be on it
/// (`display::TEST_VIRTIO_GPU_FLAG`).
const TEST_VIRTIO_GPU_FLAG: &str = "poly.test.virtio_gpu";
/// The preferred mode the virtio-gpu boot test gives QEMU's virtio GPU
/// (`xres`, `yres`), not the kernel's default, so the kernel must have
/// taken it from `GET_DISPLAY_INFO`.
const VIRTIO_GPU_DISPLAY: (u32, u32) = (1152, 864);

/// QEMU arguments replacing the standard VGA with a virtio GPU
/// (`virtio-gpu-pci`, 2D), whose scanout prefers `size` if given (else
/// QEMU's default).
fn virtio_gpu_args(size: Option<(u32, u32)>) -> Vec<String> {
    let device = match size {
        Some((w, h)) => format!("virtio-gpu-pci,xres={w},yres={h}"),
        None => "virtio-gpu-pci".into(),
    };
    ["-vga", "none", "-device", &device].map(String::from).to_vec()
}

/// The test devices a boot gets.
#[derive(Clone, Copy, Debug)]
enum Devices<'a> {
    None,
    /// The test disk image as a modern-only virtio-blk device with MSI-X;
    /// a spare virtio-blk device on QEMU's null block driver (1 MiB of
    /// zeros), which the kernel's watchdog test breaks on purpose; and
    /// QEMU's `edu` device, for MSI.
    Test(&'a Path),
    /// The test disk image and the spare device, both without MSI-X
    /// (`vectors=0`), so they are polled.
    PolledDisk(&'a Path),
}

impl Devices<'_> {
    /// The kernel flags that say what is attached.
    fn flags(self) -> String {
        match self {
            Devices::None => String::new(),
            Devices::Test(_) => {
                format!("{TEST_DISK_FLAG} {TEST_MSI_FLAG} {TEST_DISPLAY_FLAG} {}", ext2disk::KERNEL_FLAGS)
            }
            Devices::PolledDisk(_) => format!("{TEST_DISK_FLAG} {TEST_DISPLAY_FLAG} {}", ext2disk::KERNEL_FLAGS),
        }
    }
}

/// QEMU for `kernel`, on KVM when it is usable and TCG otherwise
/// ([`accel`]: `POLY_QEMU_ACCEL`), with the serial port on `serial` (a QEMU
/// character device) and `devices` attached. The machine has QEMU's standard VGA; add
/// `-display none` for no window.
fn qemu(kernel: &Path, memory: &str, append: &str, devices: Devices<'_>, serial: &str) -> Command {
    qemu_on(kernel, memory, QEMU_CPUS, None, append, devices, serial)
}

/// [`qemu`] with `cpus` virtual CPUs. The interactive boots (`desktop`, `run`,
/// `chromium run`, `toolkits`) call this with the memory and CPUs of
/// [`resources::Resources`] (`--memory=`, `--cpus=`, ADR 0141); the boot
/// tests call [`qemu`], whose sizes are fixed. Programs run in these boots,
/// so the guest sees a real CPU (`-cpu host` on a hypervisor, `max` under
/// TCG, [`accel::program_cpu`]); the boot tests keep QEMU's default model.
fn qemu_with(kernel: &Path, memory: &str, cpus: u32, append: &str, devices: Devices<'_>, serial: &str) -> Command {
    qemu_on(kernel, memory, cpus, Some(accel::program_cpu(accel::get())), append, devices, serial)
}

/// QEMU for [`qemu`] and [`qemu_with`]: `cpu` is the CPU model when
/// `POLY_QEMU_CPU` names none (None: QEMU's default).
fn qemu_on(
    kernel: &Path,
    memory: &str,
    cpus: u32,
    cpu: Option<&str>,
    append: &str,
    devices: Devices<'_>,
    serial: &str,
) -> Command {
    let mut cmd = Command::new("qemu-system-x86_64");
    cmd.args(accel::get().qemu_args())
        .args(accel::cpu_args(std::env::var(accel::CPU_ENV).ok().as_deref(), cpu))
        .args(["-machine", "q35", "-m", memory, "-serial", serial, "-no-reboot"])
        .args(["-smp", &cpus.to_string()])
        .args(["-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"])
        .arg("-kernel")
        .arg(kernel)
        .args(["-append", append]);
    let (Devices::Test(disk) | Devices::PolledDisk(disk)) = devices else { return cmd };
    let vectors = if let Devices::PolledDisk(_) = devices { ",vectors=0" } else { "" };
    // The test disk comes first, so it is the first virtio-blk function the
    // kernel finds (`virtio0`).
    cmd.arg("-drive")
        .arg(format!("if=none,id=disk0,format=raw,file={}", disk.display()))
        .args(["-device", &format!("virtio-blk-pci,drive=disk0,disable-legacy=on{vectors}")]);
    cmd.args(["-blockdev", "driver=null-co,node-name=spare,size=1048576,read-zeroes=on"])
        .args(["-device", &format!("virtio-blk-pci,drive=spare,disable-legacy=on{vectors}")]);
    if let Devices::Test(_) = devices {
        cmd.args(["-device", "edu"]);
    }
    // The ext2 test disk (`test_disk` writes it): the third virtio-blk
    // function, `virtio2`, which the kernel mounts on /mnt.
    let ext2 = disk.with_file_name(ext2disk::FILE_NAME);
    cmd.arg("-drive")
        .arg(format!("if=none,id=ext2,format=raw,file={}", ext2.display()))
        .args(["-device", &format!("virtio-blk-pci,drive=ext2,disable-legacy=on{vectors}")]);
    // The ext4 test disk: the fourth, `virtio3`, mounted on /ext4.
    let ext4 = disk.with_file_name(ext4disk::FILE_NAME);
    cmd.arg("-drive")
        .arg(format!("if=none,id=ext4,format=raw,file={}", ext4.display()))
        .args(["-device", &format!("virtio-blk-pci,drive=ext4,disable-legacy=on{vectors}")]);
    // A slow device: QEMU's null device answering every request, flushes
    // too, after `SLOW_DISK_LATENCY` (a host whose `fdatasync` takes its
    // time): the fifth, `virtio4`, which the watchdog test drives
    // (`virtio_blk::a_slow_device_is_nudged_...`).
    cmd.args([
        "-blockdev",
        &format!("driver=null-co,node-name=slow,size=1048576,read-zeroes=on,latency-ns={SLOW_DISK_LATENCY}"),
    ])
    .args(["-device", &format!("virtio-blk-pci,drive=slow,disable-legacy=on{vectors}")]);
    cmd
}

/// How long the slow test device takes for every request, in nanoseconds: three times the
/// watchdog limit of its test (`virtio_blk::SLOW_LIMIT_NS`, 50 ms), so every request is late.
const SLOW_DISK_LATENCY: u64 = 150_000_000;

/// Whether QEMU can open a window: on macOS (Cocoa) and Windows always,
/// elsewhere when an X11 or Wayland display is set. Without one, QEMU's
/// default display (GTK or SDL) would fail to start.
fn has_desktop() -> bool {
    let set = |var: &str| std::env::var_os(var).is_some_and(|v| !v.is_empty());
    cfg!(any(target_os = "macos", windows)) || set("DISPLAY") || set("WAYLAND_DISPLAY")
}

/// `run [--release] [--gdb] [--no-disk] [--headless] [--busybox | --initrd=<file> | --no-initrd] [kernel args...]`
fn run(args: &[String]) -> Result {
    let (mut release, mut gdb, mut with_disk, mut window, mut cmdline) = (false, false, true, true, Vec::new());
    let (mut with_busybox, mut disk_root, mut fresh_disk, mut virtio_gpu) = (false, false, false, false);
    // The default initramfs: an empty path until it is written below.
    let mut initrd = Some(PathBuf::new());
    for a in args {
        match a.as_str() {
            "--release" => release = true,
            "--gdb" => gdb = true,
            "--no-disk" => with_disk = false,
            "--headless" => window = false,
            "--no-initrd" => initrd = None,
            "--busybox" => with_busybox = true,
            "--disk-root" => disk_root = true,
            "--fresh-disk" => fresh_disk = true,
            "--virtio-gpu" => virtio_gpu = true,
            // Read below by `Resources::from_args`.
            flag if resources::is_flag(flag) => {}
            flag if flag.starts_with("--initrd=") => initrd = Some(PathBuf::from(&flag["--initrd=".len()..])),
            flag if flag.starts_with("--") => return Err(format!("run: unknown option {flag}")),
            arg => cmdline.push(arg),
        }
    }
    let res = resources::Resources::from_args(args)?;
    let kernel = build_kernel(release)?;
    if disk_root {
        return run_disk_root(&kernel, fresh_disk, gdb, &cmdline, &res);
    }
    let disk = if with_disk { Some(test_disk()?) } else { None };
    let devices = disk.as_deref().map_or(Devices::None, Devices::Test);
    let flags = devices.flags();
    if !flags.is_empty() {
        cmdline.insert(0, &flags);
    }
    if with_busybox {
        let (image, binary) = busybox::write_image()?.map_err(|why| format!("--busybox: {why}"))?;
        eprintln!("==> BusyBox from {}; init is /sbin/init (exit QEMU with `poweroff`)", binary.origin);
        initrd = Some(image);
        if !cmdline.iter().any(|a| a.starts_with("poly.init=")) {
            cmdline.push(busybox::INIT_ARGS);
        }
    } else if initrd.as_deref() == Some(Path::new("")) {
        initrd = Some(native::run_image()?);
    }
    // A virtio-net device on QEMU's user networking with its addresses
    // (an earlier poly.net= on the command line wins).
    if with_disk {
        cmdline.push("poly.net=qemu");
    }
    // `mon:stdio` shares the terminal between the serial port and QEMU's
    // monitor: Ctrl-A C switches between them, Ctrl-A X quits.
    eprintln!("{}", res.describe(DEFAULT_MEMORY, QEMU_CPUS));
    let mut cmd = qemu_with(
        &kernel,
        &res.memory(DEFAULT_MEMORY),
        res.cpus_or(QEMU_CPUS),
        &cmdline.join(" "),
        devices,
        "mon:stdio",
    );
    if with_disk {
        cmd.args(net::nic_args(None, false));
    }
    if let Some(file) = &initrd {
        cmd.arg("-initrd").arg(file);
    }
    if virtio_gpu {
        cmd.args(virtio_gpu_args(None));
    }
    if window && !has_desktop() {
        eprintln!(
            "==> no desktop (DISPLAY / WAYLAND_DISPLAY unset): no window; `cargo xtask screenshot` shows the screen"
        );
        window = false;
    }
    if window {
        eprintln!(
            "==> the screen terminal (a shell on the keyboard) is in QEMU's window; serial output, the serial shell and the monitor stay in this terminal"
        );
    } else {
        cmd.args(["-display", "none"]);
    }
    if gdb {
        // -s: gdb stub on tcp::1234, -S: do not start the CPU until told to.
        cmd.args(["-s", "-S"]);
        eprintln!("==> QEMU is waiting for a debugger on localhost:1234 (see docs/DEBUGGING.md):");
        eprintln!("    gdb {} -ex 'target remote :1234' -ex 'hbreak kernel_entry' -ex continue", kernel.display());
    }
    eprintln!("==> boot (Ctrl-A X quits, Ctrl-A C toggles the QEMU monitor; `cargo xtask symbolize < log` symbolizes)");
    let _ = cmd.status().map_err(|e| format!("qemu: {e}"))?;
    Ok(())
}

/// `run --disk-root [--fresh-disk]`: BusyBox's init mounts the root disk
/// (`target/poly-root-disk.img`, made if missing or with `--fresh-disk`)
/// and runs its bash on the serial console (rootdisk.rs). No window, no
/// test devices; the network on QEMU's user networking.
fn run_disk_root(kernel: &Path, fresh: bool, gdb: bool, cmdline: &[&str], res: &resources::Resources) -> Result {
    let image = root().join("target").join(rootdisk::FILE_NAME);
    if fresh || !image.exists() {
        rootdisk::make(rootdisk::FILE_NAME)?;
    } else {
        eprintln!("==> the root disk {} is kept from before (--fresh-disk makes it again)", image.display());
    }
    let (initrd, origin) = rootdisk::write_initramfs()?.map_err(|why| format!("--disk-root: {why}"))?;
    eprintln!(
        "==> BusyBox from {origin}; its init mounts /dev/vda on /mnt/root and runs bash there (`poweroff` quits)"
    );
    let mut append = format!("{} poly.net=qemu", rootdisk::boot_args());
    for a in cmdline {
        append.push(' ');
        append.push_str(a);
    }
    eprintln!("{}", res.describe(rootdisk::MEMORY, QEMU_CPUS));
    let mut cmd =
        qemu_with(kernel, &res.memory(rootdisk::MEMORY), res.cpus_or(QEMU_CPUS), &append, Devices::None, "mon:stdio");
    cmd.args(rootdisk::drive_args(&image)).args(net::nic_args(None, false));
    cmd.arg("-initrd").arg(&initrd).args(["-display", "none"]);
    if gdb {
        cmd.args(["-s", "-S"]);
        eprintln!("==> QEMU is waiting for a debugger on localhost:1234 (see docs/DEBUGGING.md)");
    }
    let _ = cmd.status().map_err(|e| format!("qemu: {e}"))?;
    Ok(())
}

/// `cargo xtask root-disk-test`: the root disk boot test alone.
fn root_disk_test() -> Result {
    run_boot_groups(&["rootdisk".into()])
}

/// `symbolize [--release] [--elf <path>] [addr...]`
fn symbolize(args: &[String]) -> Result {
    let (mut elf, mut addrs) = (None, Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--release" => elf = elf.or(Some(kernel_elf(true))),
            "--elf" => elf = Some(PathBuf::from(it.next().ok_or("--elf needs a path")?)),
            addr => addrs.push(symbols::parse_hex(addr).ok_or_else(|| format!("not a hex address: {addr}"))?),
        }
    }
    let elf = elf.unwrap_or_else(|| kernel_elf(false));
    if !elf.exists() {
        return Err(format!("{} not found; run `cargo xtask build` first or pass --elf", elf.display()));
    }
    let syms = Symbols::from_file(&elf)?;
    let mut out = std::io::stdout().lock();
    let res = if addrs.is_empty() {
        // Serial logs can contain stray non-UTF-8 bytes; keep going.
        let mut lines = std::io::stdin().lock().split(b'\n');
        lines.try_for_each(|l| writeln!(out, "{}", syms.symbolize_line(&String::from_utf8_lossy(&l?))))
    } else {
        addrs.iter().try_for_each(|&a| writeln!(out, "{a:#018x} {}", syms.describe(a)))
    };
    res.map_err(|e| e.to_string())
}

struct Boot {
    /// QEMU's exit status; `None` if it was killed (at [`BOOT_TIMEOUT`], or
    /// on purpose, e.g. once a screenshot was taken).
    status: Option<i32>,
    output: String,
    /// Whether QEMU was still running at [`BOOT_TIMEOUT`] and was killed.
    timed_out: bool,
}

impl Boot {
    /// The kernel tests' report in `log` (the boot's output, or the part
    /// of it before the shell), checked. A boot that ran into
    /// [`BOOT_TIMEOUT`] before the summary is reported as a timeout, with
    /// the last line the kernel printed; one whose QEMU exited early, as a
    /// kernel that stopped during the tests.
    fn tests(&self, log: &str) -> Result<ktest::Report> {
        let report = ktest::parse(log);
        let end = if self.timed_out {
            ktest::End::TimedOut { secs: boot_timeout().as_secs(), last_line: ktest::last_line(&self.output) }
        } else {
            ktest::End::Exited
        };
        report.check_end(end)?;
        Ok(report)
    }
}

/// Say that a boot ran into [`BOOT_TIMEOUT`] (and is being killed), with the
/// last line it printed, before whatever check then fails on it.
fn report_timeout(last_line: &str) {
    eprintln!("==> QEMU timed out after {} s (last line: {last_line:?}); killing it", boot_timeout().as_secs());
}

/// Boot headless with a timeout, echoing serial output as it arrives, with
/// symbols added to backtrace lines.
fn boot(kernel: &Path, syms: &Arc<Symbols>, memory: &str, append: &str, devices: Devices<'_>) -> Result<Boot> {
    boot_with(kernel, syms, memory, append, devices, &[], None, |_| {})
}

/// [`boot`] on a given QEMU CPU model (`-cpu`), or QEMU's default one, with
/// an initramfs (`-initrd`) or without.
#[allow(clippy::too_many_arguments)]
fn boot_on(
    cpu: Option<&str>,
    initrd: Option<&Path>,
    kernel: &Path,
    syms: &Arc<Symbols>,
    memory: &str,
    append: &str,
    devices: Devices<'_>,
) -> Result<Boot> {
    let mut args: Vec<String> = cpu.map(|c| vec!["-cpu".into(), c.into()]).unwrap_or_default();
    if let Some(file) = initrd {
        args.extend(["-initrd".into(), file.display().to_string()]);
    }
    boot_with(kernel, syms, memory, append, devices, &args, None, |_| {})
}

/// A screenshot to take during a boot: once the kernel prints a line
/// containing `marker`, the screen goes to `file` and QEMU quits. A failed
/// self-test or a panic ends the boot without one.
#[derive(Clone, Copy, Debug)]
struct Screenshot<'a> {
    marker: &'a str,
    file: &'a Path,
}

/// The kernel's verdicts that end a boot taken for a screenshot when the
/// marker has not come (the kernel does not exit QEMU in those boots).
const STOP_MARKERS: [&str; 2] = ["POLY-SELFTEST: FAIL", "KERNEL PANIC"];

/// How often a boot is retried when QEMU itself crashed before the kernel
/// touched any device ([`crashed_before_devices`]).
const QEMU_CRASH_RETRIES: usize = 2;

/// QEMU 8.2 under TCG on a loaded host sometimes dies with SIGSEGV while
/// the kernel scans PCI configuration space, before the first device line.
/// A guest cannot make the emulator take a signal (a panic or triple fault
/// ends QEMU with a status), and nothing on a disk image or the network
/// has been touched yet, so booting again is safe. QEMU killed by a
/// signal shows as no status without a timeout.
fn crashed_before_devices(b: &Boot) -> bool {
    b.status.is_none() && !b.timed_out && !b.output.lines().any(|l| l.contains("pci: 00:"))
}

/// Boot again (up to [`QEMU_CRASH_RETRIES`] times) while
/// [`crashed_before_devices`] says QEMU died early.
fn retry_qemu_crash(mut boot: impl FnMut() -> Result<Boot>) -> Result<Boot> {
    let mut attempt = 0;
    loop {
        let b = boot()?;
        if attempt == QEMU_CRASH_RETRIES || !crashed_before_devices(&b) {
            return Ok(b);
        }
        attempt += 1;
        eprintln!(
            "==> QEMU died of a signal before the kernel reached any device (an emulator crash); booting again \
             ({attempt} of {QEMU_CRASH_RETRIES})"
        );
    }
}

/// [`boot`] with more QEMU arguments and, optionally, a screenshot, calling
/// `on_line` with every line of serial output (from the thread that reads it)
/// as it arrives. A boot QEMU crashed early is retried ([`retry_qemu_crash`]).
#[allow(clippy::too_many_arguments)]
fn boot_with(
    kernel: &Path,
    syms: &Arc<Symbols>,
    memory: &str,
    append: &str,
    devices: Devices<'_>,
    qemu_args: &[String],
    shot: Option<Screenshot<'_>>,
    on_line: impl FnMut(&str) + Send + 'static,
) -> Result<Boot> {
    let on_line = Arc::new(std::sync::Mutex::new(on_line));
    retry_qemu_crash(|| {
        let f = Arc::clone(&on_line);
        let call = move |line: &str| (f.lock().unwrap_or_else(|e| e.into_inner()))(line);
        boot_with_once(kernel, syms, memory, append, devices, qemu_args, shot, call)
    })
}

/// `POLY-OUT` lines a boot echoes before it stops showing them.
const ECHOED_OUT_LINES: usize = 64;

#[allow(clippy::too_many_arguments)]
fn boot_with_once(
    kernel: &Path,
    syms: &Arc<Symbols>,
    memory: &str,
    append: &str,
    devices: Devices<'_>,
    qemu_args: &[String],
    shot: Option<Screenshot<'_>>,
    mut on_line: impl FnMut(&str) + Send + 'static,
) -> Result<Boot> {
    let socket = std::env::temp_dir().join(format!("poly-qmp-{}.sock", std::process::id()));
    let mut cmd = qemu(kernel, memory, append, devices, "stdio");
    cmd.args(["-display", "none"]).args(qemu_args);
    if shot.is_some() {
        let _ = std::fs::remove_file(&socket);
        cmd.arg("-qmp").arg(format!("unix:{},server=on,wait=off", socket.display()));
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("qemu-system-x86_64: {e} (is QEMU installed?)"))?;
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let syms = Arc::clone(syms);
    let reader = thread::spawn(move || {
        // Output files come back as many `POLY-OUT` lines (a trace of the
        // Windows API tracer is hundreds of KB): only the first are echoed.
        let mut out_lines = 0usize;
        for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
            let line = syms.symbolize_line(&line);
            if line.contains("POLY-OUT:") {
                out_lines += 1;
            }
            if out_lines <= ECHOED_OUT_LINES || !line.contains("POLY-OUT:") {
                println!("    | {line}");
            }
            on_line(&line);
            let _ = tx.send(line);
        }
        if out_lines > ECHOED_OUT_LINES {
            println!("    | ({} more POLY-OUT lines not shown)", out_lines - ECHOED_OUT_LINES);
        }
    });

    let deadline = Instant::now() + boot_timeout();
    let (mut lines, mut taken, mut timed_out) = (Vec::new(), None, false);
    let status = loop {
        for line in rx.try_iter() {
            if let Some(s) = shot.filter(|_| taken.is_none()) {
                if line.contains(s.marker) {
                    taken = Some(screen::screenshot(&socket, s.file));
                } else if STOP_MARKERS.iter().any(|m| line.contains(m)) {
                    taken = Some(Err(format!("the kernel printed \"{}\" first", line.trim())));
                    let _ = child.kill();
                }
            }
            lines.push(line);
        }
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s.code();
        }
        if Instant::now() > deadline {
            timed_out = true;
            report_timeout(lines.iter().rev().map(|l| l.trim()).find(|l| !l.is_empty()).unwrap_or_default());
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(50));
    };
    let _ = reader.join();
    lines.extend(rx.try_iter());
    if let Some(s) = shot {
        let _ = std::fs::remove_file(&socket);
        let what = format!("screenshot after \"{}\"", s.marker);
        taken.unwrap_or_else(|| Err("the kernel never printed it".into())).map_err(|e| format!("{what}: {e}"))?;
    }
    Ok(Boot { status, output: lines.join("\n"), timed_out })
}

/// The kernel's version, from `kernel/Cargo.toml`, as the boot screen shows it.
fn kernel_version() -> Result<String> {
    let path = kernel_dir().join("Cargo.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    text.lines()
        .find_map(|l| l.strip_prefix("version = \"")?.strip_suffix('"'))
        .map(String::from)
        .ok_or_else(|| format!("{}: no version", path.display()))
}

/// What the self-test prints before PASS or FAIL.
const SELFTEST_VERDICT: &str = "POLY-SELFTEST: ";

/// `screenshot [--release] [--virtio-gpu] [--out <file>] [--wait <text>] [kernel args...]`
fn screenshot(args: &[String]) -> Result {
    let (mut release, mut out, mut wait, mut cmdline) = (false, None, SELFTEST_VERDICT.to_string(), Vec::new());
    let mut qemu_args = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--release" => release = true,
            "--virtio-gpu" => qemu_args = virtio_gpu_args(None),
            "--out" => out = Some(PathBuf::from(it.next().ok_or("--out needs a file")?)),
            "--wait" => wait = it.next().ok_or("--wait needs a text")?.clone(),
            flag if flag.starts_with("--") => return Err(format!("screenshot: unknown option {flag}")),
            arg => cmdline.push(arg),
        }
    }
    let kernel = build_kernel(release)?;
    let syms = Arc::new(Symbols::from_file(&kernel)?);
    let disk = test_disk()?;
    let devices = Devices::Test(&disk);
    let flags = devices.flags();
    cmdline.insert(0, &flags);
    let out = out.unwrap_or_else(|| root().join("target").join("poly-screen.png"));
    // QEMU writes the file itself, so give it a full path.
    let out = std::path::absolute(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let shot = Screenshot { marker: &wait, file: &out };
    boot_with(&kernel, &syms, DEFAULT_MEMORY, &cmdline.join(" "), devices, &qemu_args, Some(shot), |_| {})?;
    eprintln!("==> screenshot saved to {}", out.display());
    Ok(())
}

/// Must match `keyboard::TEST_READY` in the kernel.
const KEYBOARD_READY: &str = "keyboard: ready for test input";

/// Press `keys` (QEMU key names in `sendkey` syntax, e.g. `shift-p`,
/// `alt_r-2`) on the guest's PS/2 keyboard through the human monitor on
/// the Unix socket `monitor`, one at a time.
fn send_keys(monitor: &Path, keys: &[&str]) -> Result {
    let mut sock = UnixStream::connect(monitor).map_err(|e| format!("{}: {e}", monitor.display()))?;
    // Read (and drop) the monitor's banner and echo so it never blocks.
    let mut echo = sock.try_clone().map_err(|e| e.to_string())?;
    thread::spawn(move || std::io::copy(&mut echo, &mut std::io::sink()));
    for key in keys {
        writeln!(sock, "sendkey {key}").map_err(|e| e.to_string())?;
        // sendkey holds the keys for 100 ms; let them go before the next.
        thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

/// Boot with `poly.test.keyboard=<expected>` (and `poly.keymap=<keymap>`),
/// press `keys` once the kernel waits for them, and check the kernel typed
/// `expected` with that layout.
fn keyboard_boot_test(
    kernel: &Path,
    syms: &Arc<Symbols>,
    keymap: Option<&str>,
    keys: &'static [&'static str],
    expected: &str,
) -> Result {
    let monitor = std::env::temp_dir().join(format!("poly-monitor-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&monitor);
    let qemu_args = ["-monitor".to_string(), format!("unix:{},server=on,wait=off", monitor.display())];
    let mut append = format!("poly.qemu_exit poly.test=keyboard::typed poly.test.keyboard={expected}");
    if let Some(k) = keymap {
        append.push_str(&format!(" poly.keymap={k}"));
    }
    let socket = monitor.clone();
    let mut sent = false;
    let on_line = move |line: &str| {
        if !sent && line.contains(KEYBOARD_READY) {
            sent = true;
            let socket = socket.clone();
            thread::spawn(move || {
                if let Err(e) = send_keys(&socket, keys) {
                    eprintln!("xtask: sending keys through the QEMU monitor: {e}");
                }
            });
        }
    };
    let b = boot_with(kernel, syms, DEFAULT_MEMORY, &append, Devices::None, &qemu_args, None, on_line);
    let _ = std::fs::remove_file(&monitor);
    let b = b?;
    b.tests(&b.output)?;
    let layout = keymap.unwrap_or("us");
    if !b.output.contains("keyboard: ISA IRQ 1 -> GSI ") || !b.output.contains(&format!("; layout {layout} (")) {
        return Err(format!("the keyboard was not brought up on IRQ 1 with layout {layout}"));
    }
    let typed = format!("keyboard: typed {expected:?}");
    if b.status != Some(QEMU_SUCCESS) || !b.output.lines().any(|l| l.trim_end() == typed) {
        return Err(format!(
            "keys sent through the QEMU monitor did not type {expected:?} with layout {layout} (status {:?})",
            b.status
        ));
    }
    Ok(())
}

/// Boot headless with the serial port on QEMU's stdin and stdout, and type
/// into it: for each `(expect, input)` step, wait until the output (escape
/// sequences removed) shows `expect` after what the previous step matched,
/// then write `input`. Returns when QEMU exits, with the output stripped of
/// escape sequences (or after [`BOOT_TIMEOUT`], with no status). A boot QEMU
/// crashed early is retried ([`retry_qemu_crash`]).
fn boot_typing(
    kernel: &Path,
    syms: &Arc<Symbols>,
    append: &str,
    devices: Devices<'_>,
    qemu_args: &[String],
    steps: &[(&str, &str)],
) -> Result<Boot> {
    retry_qemu_crash(|| boot_typing_once(kernel, syms, append, devices, qemu_args, steps))
}

fn boot_typing_once(
    kernel: &Path,
    syms: &Arc<Symbols>,
    append: &str,
    devices: Devices<'_>,
    qemu_args: &[String],
    steps: &[(&str, &str)],
) -> Result<Boot> {
    let mut child = qemu(kernel, DEFAULT_MEMORY, append, devices, "stdio")
        .args(["-display", "none"])
        .args(qemu_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("qemu-system-x86_64: {e} (is QEMU installed?)"))?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    // Raw bytes, not lines: the prompt has no newline after it.
    let reader = thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n @ 1..) = stdout.read(&mut buf) {
            if tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });

    let deadline = Instant::now() + BOOT_TIMEOUT;
    let (mut raw, mut printed, mut matched, mut timed_out) = (Vec::new(), 0, 0, false);
    let mut steps = steps.iter();
    let mut step = steps.next();
    let status = loop {
        if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(20)) {
            raw.extend(chunk);
            raw.extend(rx.try_iter().flatten());
        }
        // Up to the last whole character, so the text only ever grows.
        let upto = match std::str::from_utf8(&raw) {
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            _ => raw.len(),
        };
        let text = console::strip_ansi(&String::from_utf8_lossy(&raw[..upto]));
        for line in text.split_inclusive('\n').skip(printed).filter(|l| l.ends_with('\n')) {
            println!("    | {}", syms.symbolize_line(line.trim_end()));
            printed += 1;
        }
        if let Some((expect, input)) = step
            && let Some(at) = text[matched..].find(expect)
        {
            matched += at + expect.len();
            stdin.write_all(input.as_bytes()).and_then(|()| stdin.flush()).map_err(|e| format!("qemu stdin: {e}"))?;
            step = steps.next();
        }
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s.code();
        }
        if Instant::now() > deadline {
            timed_out = true;
            report_timeout(ktest::last_line(&text));
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
    };
    drop(stdin);
    let _ = reader.join();
    raw.extend(rx.try_iter().flatten());
    let rest = console::strip_ansi(&String::from_utf8_lossy(&raw));
    for line in rest.lines().skip(printed) {
        println!("    | {}", syms.symbolize_line(line));
    }
    Ok(Boot { status, output: rest, timed_out })
}

/// How long the long line [`shell_test`] types is, in bytes.
const LONG_LINE: usize = 700;

/// Type commands into the kernel shell on the serial port and check what
/// they print; `reboot` ends the boot (QEMU runs with `-no-reboot`).
fn shell_test(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    let disk = test_disk()?;
    let devices = Devices::Test(&disk);
    let append = format!("poly.qemu_exit {SHELL_FLAG} poly.test=shell:: {}", devices.flags());
    let initrd = programs::test_initramfs()?;
    let qemu_args = ["-initrd".to_string(), initrd.display().to_string()];
    // A line far longer than the kernel's serial input ring (256 bytes),
    // typed ahead while the shell is busy with a kernel test that spins
    // for a fifth of a second at least: it must arrive whole, the UART held
    // back while the ring is full (ADR 0123). The empty step takes the
    // prompt after the test, so the next command is sent after the line's
    // prompt.
    let long_text: String =
        (0..LONG_LINE).map(|i| char::from(b"0123456789abcdefghijklmnopqrstuvwxyz"[i % 36])).collect();
    let typed_ahead = format!("test timer_ticks_at_the_expected_rate\recho {long_text}\r");
    let commands = [
        "help\r",
        "uptime\r",
        "lspci\r",
        "hlep\r",
        // Tab completes "echo"; Left moves back over the "c" to insert "b".
        "ech\t'over  serial'\r",
        "echo ac\x1b[Db\r",
        "test shell::\r",
        "ls /test\r",
        "cat /etc/motd\r",
        "run /bin/hello\r",
        typed_ahead.as_str(),
        "",
        "reboot\r",
    ];
    let steps: Vec<_> = commands.iter().map(|&c| (console::PROMPT, c)).collect();
    let b = boot_typing(kernel, syms, &append, devices, &qemu_args, &steps)?;
    let boot_log = b.output.split(console::PROMPT).next().unwrap_or_default();
    b.tests(boot_log)?;
    let ex = console::exchanges(&b.output);
    if ex.len() < commands.len() {
        return Err(format!(
            "the shell answered {} of {} command lines (status {:?})",
            ex.len(),
            commands.len(),
            b.status
        ));
    }
    let out = |i: usize| ex[i].output;
    let checks: [(&str, bool); 13] = [
        (
            "help lists the commands",
            ["uptime ", "lspci ", "reboot ", "list the commands"].iter().all(|s| out(0).contains(s)),
        ),
        ("uptime", out(1).starts_with("up ") && out(1).contains(" ticks at 1000 Hz")),
        ("lspci lists the test disk", out(2).contains(" 1af4:1042 SCSI storage") && out(2).contains(" functions\n")),
        ("an unknown command gets a suggestion", out(3) == "unknown command 'hlep'; did you mean 'help'?\n"),
        ("Tab completes over the serial line", out(4) == "over  serial\n"),
        ("cursor keys edit over the serial line", out(5) == "abc\n"),
        ("test runs the kernel tests at runtime", out(6).contains("test result: ok.") && !out(6).contains("FAILED")),
        (
            "ls lists the initramfs",
            [
                "-rw-r--r--        26 hello.txt\n",
                "lrwxrwxrwx         9 link -> hello.txt\n",
                "crw-rw-rw-      1, 5 zero-node\n",
            ]
            .iter()
            .all(|s| out(7).contains(s)),
        ),
        ("cat prints /etc/motd", out(8) == initramfs::MOTD),
        (
            "run starts /bin/hello and reports its exit",
            out(9).contains(programs::HELLO_OUTPUT) && out(9).ends_with("/bin/hello: exit status 0\n"),
        ),
        ("the tests run again", out(10).contains("test result: ok.")),
        ("a line typed ahead, longer than the serial input ring, arrives whole", out(11).trim_end() == long_text),
        ("reboot uses the ACPI reset register", out(12).contains("reboot: ACPI reset register")),
    ];
    for (what, ok) in checks {
        if !ok {
            if what.starts_with("a line typed ahead") {
                let got = out(11).trim_end();
                return Err(format!(
                    "shell over the serial port: {what} failed ({} of {LONG_LINE} bytes: {got:?})",
                    got.len()
                ));
            }
            return Err(format!("shell over the serial port: {what} failed"));
        }
    }
    // QEMU turns the reset into an exit with -no-reboot.
    if b.status != Some(0) {
        return Err(format!("reboot did not reset the machine (status {:?})", b.status));
    }
    Ok(())
}

/// Boot with the ext2 test disk mounted on /mnt, write a file there through
/// the shell, `sync` and `reboot` (which unmounts it clean); check the
/// image with `e2fsck -fn` if e2fsprogs are installed; then boot again from
/// the same image and read the file back.
fn ext2_persistence_test(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    const TEXT: &str = "persisted across boots";
    let disk = test_disk()?;
    let image = disk.with_file_name(ext2disk::FILE_NAME);
    let devices = Devices::Test(&disk);
    let append = format!("poly.qemu_exit {SHELL_FLAG} poly.test=ext2_test_disk {}", devices.flags());
    let first = [
        (console::PROMPT, format!("write /mnt/persist.txt {TEXT}\r")),
        (console::PROMPT, "sync\r".to_string()),
        (console::PROMPT, "reboot\r".to_string()),
    ];
    let steps: Vec<_> = first.iter().map(|(p, c)| (*p, c.as_str())).collect();
    let b = boot_typing(kernel, syms, &append, devices, &[], &steps)?;
    b.tests(b.output.split(console::PROMPT).next().unwrap_or_default())?;
    let ex = console::exchanges(&b.output);
    let out = |i: usize| ex.get(i).map_or("", |e| e.output);
    if ex.len() < 3 || !out(0).is_empty() || !out(1).contains("every disk synced") {
        return Err(format!("writing to the ext2 test disk failed (status {:?}): {:?}", b.status, ex));
    }
    if !out(2).contains("fs: /mnt (virtio2) unmounted clean") || b.status != Some(0) {
        return Err(format!("reboot did not unmount the ext2 test disk clean (status {:?})", b.status));
    }
    match ext2disk::e2fsck(&image)? {
        Some(_) => eprintln!("==> e2fsck -fn passes on the image after the writing boot"),
        None => eprintln!("==> e2fsck not installed; skipped checking the image"),
    }
    let second = ["cat /mnt/persist.txt\r", "mount\r", "reboot\r"];
    let steps: Vec<_> = second.iter().map(|c| (console::PROMPT, *c)).collect();
    let b = boot_typing(kernel, syms, &append, devices, &[], &steps)?;
    b.tests(b.output.split(console::PROMPT).next().unwrap_or_default())?;
    let ex = console::exchanges(&b.output);
    let out = |i: usize| ex.get(i).map_or("", |e| e.output);
    if out(0) != format!("{TEXT}\n") {
        return Err(format!("the file written in the first boot reads {:?} in the second", out(0)));
    }
    if !out(1).contains("virtio2 on /mnt type ext2 (rw)") || b.status != Some(0) {
        return Err(format!("the second boot did not mount the ext2 test disk (status {:?})", b.status));
    }
    Ok(())
}

/// The boot options that limit the CPUs: `poly.cpus=<n>` starts that many
/// (the boot CPU included) and `poly.smp=off` only the boot CPU. The SMP
/// tests run in each boot, against the CPUs that run.
fn smp_option_tests(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    for (option, cpus, online) in [("poly.cpus=2", 4, 2), ("poly.smp=off", QEMU_CPUS, 1)] {
        eprintln!("==> boot test: {option} on {cpus} CPUs runs the kernel on {online}");
        let append = format!("poly.qemu_exit poly.test=smp:: {option}");
        let args = ["-smp".to_string(), cpus.to_string()];
        let b = boot_with(kernel, syms, DEFAULT_MEMORY, &append, Devices::None, &args, None, |_| {})?;
        b.tests(&b.output)?;
        let left_out = cpus - online;
        let line = format!(
            "smp: {online} of {cpus} CPUs online (0{}), {left_out} left out by poly.smp / poly.cpus",
            if online > 1 { format!("-{}", online - 1) } else { String::new() }
        );
        if b.status != Some(QEMU_SUCCESS) || !b.output.contains(&line) {
            return Err(format!(
                "{option} on {cpus} CPUs did not run on {online} (expected \"{line}\", status {:?})",
                b.status
            ));
        }
    }
    Ok(())
}

/// `cargo xtask busybox-test`: the BusyBox boot test alone.
fn busybox_test() -> Result {
    run_boot_groups(&["busybox".into()])
}

/// A self-test boot: QEMU's RAM, the test disk polled (without MSI-X) or
/// not, a `-cpu` model (QEMU's default one if none), and the CPUs.
#[derive(Clone, Copy, Debug)]
struct SelfTest {
    memory: &'static str,
    polled: bool,
    cpu: Option<&'static str>,
    cpus: u32,
}

// 2 GiB puts RAM, and QEMU's ACPI tables, above the first GiB that the boot
// stub maps: the direct map must reach them. Every self-test boot has the
// test disk, so the block layer tests read and write it; the polled one has
// it without MSI-X, so the kernel must poll it. `max` runs on QEMU's most
// capable CPU model, whose SMEP, SMAP and XSAVE (with AVX) the default one
// lacks, so user mode is tested with and without them. All but `max` boot
// with the test initramfs (QEMU puts it at the top of RAM, so with 2 GiB
// above the first GiB); `max` has none, so the kernel must come up with an
// empty root as well. They run on 2, 4, 1 and 4 CPUs: every test passes
// with one CPU and with several.
const SELFTEST_DEFAULT: SelfTest = SelfTest { memory: DEFAULT_MEMORY, polled: false, cpu: None, cpus: QEMU_CPUS };
const SELFTEST_2G: SelfTest = SelfTest { memory: "2G", polled: false, cpu: None, cpus: 4 };
const SELFTEST_POLLED: SelfTest = SelfTest { memory: DEFAULT_MEMORY, polled: true, cpu: None, cpus: 1 };
const SELFTEST_MAX: SelfTest = SelfTest { memory: DEFAULT_MEMORY, polled: false, cpu: Some("max"), cpus: 4 };

/// One self-test boot ([`SelfTest`]): every kernel test passes, and the
/// boot log shows the CPUs, disks, display, user mode and root file system
/// set up as the configuration asks.
fn selftest_boot(kernel: &Path, syms: &Arc<Symbols>, config: SelfTest) -> Result {
    let SelfTest { memory, polled, cpu, cpus } = config;
    let how = if polled { "the test disk without MSI-X (polled)" } else { "the test devices" };
    let on = cpu.map_or(String::new(), |c| format!(" on -cpu {c}"));
    let initrd = if cpu.is_none() { Some(programs::test_initramfs()?) } else { None };
    let initrd = initrd.as_deref();
    let with = if initrd.is_some() { "the test initramfs" } else { "no initramfs" };
    eprintln!("==> boot test: self-test passes on {cpus} CPU(s) with {memory} of RAM, {how} and {with}{on}");
    let disk = test_disk()?;
    let devices = if polled { Devices::PolledDisk(&disk) } else { Devices::Test(&disk) };
    // The kernel's own NT test programs (a32test, s1test, sys32, ...) check the API as the elevated
    // administrator of ADR 0171 they were written for (HKLM, C:\Windows, Program Files); User
    // Account Control's own rules have their visible tests and host tests (ADR 0222).
    let mut append = format!("poly.qemu_exit {} poly.win.token=admin", devices.flags());
    if initrd.is_some() {
        append = format!("{append} {}", initramfs::TEST_INITRD_FLAG);
    }
    let mut args = vec!["-smp".to_string(), cpus.to_string()];
    if let Some(c) = cpu {
        args.extend(["-cpu".into(), c.into()]);
    }
    if let Some(file) = initrd {
        args.extend(["-initrd".into(), file.display().to_string()]);
    }
    let b = boot_with(kernel, syms, memory, &append, devices, &args, None, |_| {})?;
    if let Some(s) = ktest::parse(&b.output).summary {
        eprintln!("==> kernel tests: {} passed, {} failed, {} filtered out", s.passed, s.failed, s.filtered_out);
    }
    b.tests(&b.output)?;
    match b.status {
        Some(QEMU_SUCCESS) if b.output.contains(PASS_MARKER) => {}
        Some(s) => return Err(format!("self-test boot ({memory}) exited with status {s}")),
        None => return Err(format!("self-test boot ({memory}) timed out after {BOOT_TIMEOUT:?}")),
    }
    let acpi = format!("acpi: CPUs: {cpus} enabled");
    if !b.output.contains(&acpi) {
        return Err(format!("ACPI did not report the {cpus} CPUs QEMU emulates with {memory} (expected \"{acpi}\")"));
    }
    let online = format!("smp: {cpus} of {cpus} CPUs online");
    if !b.output.contains(&online) {
        return Err(format!("not all of the {cpus} CPUs came up with {memory}{on} (expected \"{online}\")"));
    }
    // The first sector of the test disk starts with "POLY", sector 0,
    // read through the block layer.
    let first_read = "block: virtio0: block 0: 50 4f 4c 59 00 00 00 00";
    if !b.output.lines().any(|l| l.contains(" 1af4:1042 ")) || !b.output.contains(first_read) {
        return Err(format!("the virtio-blk test disk was not enumerated and read with {memory}"));
    }
    if !b.output.contains("block: ram0: RAM disk") {
        return Err(format!("the RAM disk was not registered with {memory}"));
    }
    let (w, h) = DEFAULT_DISPLAY;
    let display = b.output.lines().find(|l| l.contains("display: ") && l.contains(" bytes per line;"));
    if !display.is_some_and(|l| l.contains(&format!(" {w}x{h}x32, ")) && l.contains(" write-combining;")) {
        return Err(format!("the display did not come up {w}x{h}, write-combining, with {memory}"));
    }
    // How the disk waits, as the boot log says.
    let virtio0 = b.output.lines().find(|l| l.contains("block: virtio0: virtio-blk")).unwrap_or_default();
    let mode_ok = if polled {
        b.output.contains(": no MSI-X; polling") && virtio0.ends_with("; polled")
    } else {
        b.output.contains(": request queue on MSI-X entry 0 -> vector 0x")
            && virtio0.contains("; interrupt-driven (vector 0x")
    };
    // User mode: set up (with the CPU's protections when it has them),
    // and user threads that fault are killed with a log line while the
    // kernel goes on.
    let user = b.output.lines().find(|l| l.starts_with("user: syscall/sysret on;")).unwrap_or_default();
    let protected = user.contains("SMEP: yes, SMAP: yes") && user.contains("FPU state: XSAVE");
    if user.is_empty() || (cpu == Some("max") && !protected) {
        return Err(format!("user mode was not set up as expected{on}: \"{user}\""));
    }
    if !b.output.lines().any(|l| l.starts_with("user: pid ") && l.contains(" killed: page fault (vector 14)")) {
        return Err(format!("no user thread was reported killed by a page fault{on}"));
    }
    if !mode_ok {
        let want = if polled { "polled" } else { "interrupt-driven through MSI-X" };
        return Err(format!("the test disk was not {want} with {memory}"));
    }
    // The root file system: the initramfs unpacked and its pages freed,
    // or an empty tmpfs.
    let root_ok = if initrd.is_some() {
        b.output.contains("fs: initramfs unpacked into /: ")
            && b.output
                .lines()
                .any(|l| l.starts_with("fs: initramfs: ") && l.contains(" returned to the frame allocator"))
    } else {
        b.output.contains("fs: no initramfs (no boot module); / is an empty tmpfs")
    };
    if !root_ok {
        return Err(format!("the root file system was not set up from {with} with {memory}{on}"));
    }
    Ok(())
}

/// Keys pressed on the host reach the kernel through the i8042 and IRQ 1.
fn keyboard_tests(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    eprintln!("==> boot test: keys sent through the QEMU monitor type text (US layout)");
    keyboard_boot_test(kernel, syms, None, &["shift-p", "o", "l", "y", "ret"], "Poly")?;
    // QEMU names keys by their US position: "z" is the Swiss German y, "equal"
    // the ^ dead key, "bracket_left" ü, "bracket_right" the ¨ dead key.
    eprintln!("==> boot test: keys sent through the QEMU monitor type text (Swiss German: AltGr, dead keys)");
    const DE_CH_KEYS: [&str; 14] = [
        "p",
        "o",
        "l",
        "z",
        "alt_r-2",
        "equal",
        "a",
        "alt_r-equal",
        "n",
        "bracket_left",
        "shift-bracket_left",
        "bracket_right",
        "spc",
        "ret",
    ];
    keyboard_boot_test(kernel, syms, Some("de-ch"), &DE_CH_KEYS, "poly@\u{e2}\u{f1}\u{fc}\u{e8}\u{a8}")?;
    Ok(())
}

/// Expecting a device without attaching it must fail its tests, so a boot
/// that silently lost it cannot pass.
fn missing_device_tests(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    eprintln!("==> boot test: the disk tests fail when the test disk is missing");
    let only = format!("poly.qemu_exit poly.test=virtio_blk::device_found {TEST_DISK_FLAG}");
    let b = boot(kernel, syms, DEFAULT_MEMORY, &only, Devices::None)?;
    let report = ktest::parse(&b.output);
    let failed = matches!(report.failed.as_slice(), [(name, _)] if name == "virtio_blk::device_found_with_sane_bars");
    if b.status != Some(QEMU_FAILURE) || !failed {
        return Err(format!("a missing test disk was not reported as a failure (status {:?})", b.status));
    }

    // The same for the display: no VGA (`-vga none`), but the flag.
    eprintln!("==> boot test: the display tests fail when there is no display");
    let only = format!("poly.qemu_exit poly.test=display::device_found {TEST_DISPLAY_FLAG}");
    let b =
        boot_with(kernel, syms, DEFAULT_MEMORY, &only, Devices::None, &["-vga".into(), "none".into()], None, |_| {})?;
    let report = ktest::parse(&b.output);
    let failed = matches!(report.failed.as_slice(), [(name, _)] if name == "display::device_found_and_mode_set");
    if b.status != Some(QEMU_FAILURE) || !failed {
        return Err(format!("a missing display was not reported as a failure (status {:?})", b.status));
    }
    Ok(())
}

/// Faults the kernel provokes on purpose are caught and reported: page
/// faults (W^X among them) and stack overflows, with backtraces.
fn fault_tests(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    eprintln!("==> boot test: page fault is caught and reported with a backtrace");
    let b = expect_fault(kernel, syms, "poly.selftest.page_fault", "CPU exception 14 (page fault)")?;
    // Frame #0 is the faulting instruction, so it must name the function.
    match b.output.lines().find_map(symbols::parse_frame) {
        Some((0, _, sym)) if sym.starts_with("poly_kernel::selftest::trigger_page_fault+0x") => {}
        Some((_, addr, sym)) => return Err(format!("backtrace does not start in trigger_page_fault: {addr:#x} {sym}")),
        None => return Err("page fault panic printed no backtrace".into()),
    }

    // W^X. Page-fault error codes (SDM Vol. 3A §4.7): bit 0 = protection
    // violation (the page is present), bit 1 = write, bit 4 = instruction
    // fetch. Each trigger prints the address it touches first.
    eprintln!("==> boot test: writing to kernel text is a page fault");
    let b = expect_fault(kernel, syms, "poly.selftest.write_text", "CPU exception 14 (page fault), error 0x3,")?;
    let addr = announced(&b.output, "selftest: writing to kernel text at ")?;
    if !b.output.contains(&format!("cr2 {addr}")) {
        return Err(format!("write to kernel text faulted, but not at {addr}"));
    }
    for (flag, what) in [("poly.selftest.exec_stack", "the stack"), ("poly.selftest.exec_data", "kernel data")] {
        eprintln!("==> boot test: executing {what} is a page fault (no-execute)");
        let b = expect_fault(kernel, syms, flag, "CPU exception 14 (page fault), error 0x11,")?;
        let addr = announced(&b.output, &format!("selftest: executing {what} at "))?;
        if !b.output.contains(&format!("rip {addr},")) || !b.output.contains(&format!("cr2 {addr}")) {
            return Err(format!("executing {what} faulted, but not on the fetch at {addr}"));
        }
    }

    eprintln!("==> boot test: a kernel stack overflow hits the guard page and is reported");
    let b = expect_fault(kernel, syms, "poly.selftest.stack_overflow", "CPU exception 8 (double fault)")?;
    if !b.output.contains("kernel stack overflow: hit the guard page below the boot stack") {
        return Err("stack overflow was not attributed to the boot stack's guard page".into());
    }
    eprintln!("==> boot test: a kernel thread's stack overflow hits its guard and is reported with the thread's name");
    let flag = "poly.selftest.thread_stack_overflow";
    let b = expect_fault(kernel, syms, flag, "CPU exception 8 (double fault)")?;
    if !b.output.contains("kernel stack overflow in thread overflow (slot ") {
        return Err("a thread stack overflow was not attributed to the thread's guard".into());
    }
    let recursed = b
        .output
        .lines()
        .filter_map(symbols::parse_frame)
        .any(|(_, _, s)| s.starts_with("poly_kernel::selftest::recurse+"));
    if !recursed {
        return Err("the thread stack overflow's backtrace does not show the recursion".into());
    }
    Ok(())
}

/// Failing kernel tests and panics (in a test, out of memory, on kernel
/// threads, a deadlock) are reported by name and with backtraces.
fn failure_tests(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    // `selftest::fails_on_request` fails or panics when asked to.
    let only = "poly.qemu_exit poly.test=selftest::fails_on_request";
    eprintln!("==> boot test: a failing kernel test is reported by name");
    let b = boot(kernel, syms, DEFAULT_MEMORY, &format!("{only} poly.selftest.fail"), Devices::None)?;
    let report = ktest::parse(&b.output);
    let failed_alone = matches!(report.failed.as_slice(), [(name, _)] if name == "selftest::fails_on_request");
    let filtered = report.summary.is_some_and(|s| s.passed == 0 && s.filtered_out > 0);
    if b.status != Some(QEMU_FAILURE) || !failed_alone || !filtered || report.check().is_ok() {
        return Err(format!("failing kernel test was not reported as expected (status {:?})", b.status));
    }

    eprintln!("==> boot test: a panic inside a kernel test is reported with a backtrace");
    let b = boot(kernel, syms, DEFAULT_MEMORY, &format!("{only} poly.selftest.panic"), Devices::None)?;
    let no_summary = ktest::parse(&b.output).summary.is_none();
    let frames: Vec<_> = b.output.lines().filter_map(symbols::parse_frame).map(|(_, _, sym)| sym).collect();
    let in_backtrace = |f: &str| frames.iter().any(|sym| sym.starts_with(f));
    let named = in_backtrace("poly_kernel::selftest::panic_on_purpose+")
        && in_backtrace("poly_kernel::selftest::fails_on_request+");
    if b.status != Some(QEMU_FAILURE) || !no_summary || !named {
        return Err(format!("panic in a kernel test was not reported as expected (status {:?})", b.status));
    }

    // `heap::out_of_memory_on_request` asks for more than the heap can give.
    eprintln!("==> boot test: running out of heap memory panics with the size and a backtrace");
    let only = "poly.qemu_exit poly.test=heap::out_of_memory_on_request poly.selftest.oom";
    let b = boot(kernel, syms, DEFAULT_MEMORY, only, Devices::None)?;
    let reported = b
        .output
        .lines()
        .map(str::trim_end)
        .any(|l| l.starts_with("memory allocation of ") && l.ends_with(" bytes failed"));
    let named = b
        .output
        .lines()
        .filter_map(symbols::parse_frame)
        .any(|(_, _, sym)| sym.starts_with("poly_kernel::heap::allocate_too_much+"));
    if b.status != Some(QEMU_FAILURE) || !b.output.contains("KERNEL PANIC") || !reported || !named {
        return Err(format!("out-of-memory was not reported as expected (status {:?})", b.status));
    }

    // Panics on kernel threads: the backtrace must follow the thread's own
    // stack down to the thread trampoline, where every thread starts.
    let thread_panics = [
        (
            "a panic inside a kernel thread",
            "thread::panics_in_thread_on_request poly.selftest.thread_panic",
            "poly.selftest.thread_panic",
            "poly_kernel::thread::panic_in_thread+",
        ),
        (
            "a deadlock (a thread locks a mutex it holds)",
            "sync::deadlock_on_request poly.selftest.deadlock",
            "deadlock: thread ",
            "poly_kernel::sync::lock_twice+",
        ),
    ];
    for (what, args, message, function) in thread_panics {
        eprintln!("==> boot test: {what} is reported with a backtrace of the thread's stack");
        let b = boot(kernel, syms, DEFAULT_MEMORY, &format!("poly.qemu_exit poly.test={args}"), Devices::None)?;
        let frames: Vec<_> = b.output.lines().filter_map(symbols::parse_frame).map(|(_, _, sym)| sym).collect();
        let in_backtrace = |f: &str| frames.iter().any(|sym| sym.starts_with(f));
        let named = in_backtrace(function) && in_backtrace("poly_kernel::thread::thread_start+");
        let to_bottom = frames.last().is_some_and(|sym| sym.starts_with("thread_trampoline+"));
        if b.status != Some(QEMU_FAILURE) || !b.output.contains(message) || !named || !to_bottom {
            return Err(format!("{what} was not reported as expected (status {:?})", b.status));
        }
    }
    Ok(())
}

/// A group of boot tests: its name (`cargo xtask boot-tests <name>`) and
/// what it runs, given the kernel and its symbols.
type BootGroup = (&'static str, fn(&Path, &Arc<Symbols>) -> Result);

/// Every boot test, in groups, in the order `test` runs them. CI runs them
/// in parallel jobs of a few groups each ([`CI_BOOT_SHARDS`]).
const BOOT_GROUPS: &[BootGroup] = &[
    ("selftest-default", |k, s| selftest_boot(k, s, SELFTEST_DEFAULT)),
    ("selftest-2g", |k, s| selftest_boot(k, s, SELFTEST_2G)),
    ("selftest-polled", |k, s| selftest_boot(k, s, SELFTEST_POLLED)),
    ("selftest-max", |k, s| selftest_boot(k, s, SELFTEST_MAX)),
    ("smp", smp_option_tests),
    ("keyboard", keyboard_tests),
    ("shell", |k, s| {
        eprintln!("==> boot test: the shell on the serial port answers typed commands");
        shell_test(k, s)
    }),
    // Static Linux hello worlds as the first process (poly.init).
    ("programs", programs::boot_tests),
    // Native Poly programs on poly-rt as the first process: output, heap,
    // time, files, native and Linux children (native.rs, ADR 0125).
    ("native", native::boot_test),
    // Dynamically linked glibc programs through glibc's own ld.so (dynamic.rs).
    ("dynamic", dynamic::boot_tests),
    // x86-64 Mach-O programs through Poly's own dyld: static, chained and
    // classic fixups, dylibs, TLV, initializers (macho.rs, ADR 0237).
    ("macho", macho::boot_test),
    // The Mach core's visible spec tests that run on Poly today, x86-64
    // builds, output compared with macOS's (macho.rs, ADR 0238).
    ("macho-mach", macho::mach_boot_test),
    // Every visible macOS system call test, x86-64 and arm64 (a group each),
    // compared with macOS's output; a list of passing runs is the ratchet
    // (macho_specs.rs, ADR 0246).
    ("macho-specs", macho_specs::boot_test),
    ("macho-specs-a64", macho_specs::a64_boot_test),
    // arm64 Mach-O programs on x86-64 through the translator's runtime:
    // static, universal, dynamically linked, malloc-heavy under the JIT and
    // the interpreter (macho_a64.rs, ADR 0257).
    ("macho-a64", macho_a64::boot_test),
    // An SDK-linked C program with Poly's own libSystem.B.dylib (libsystem.rs,
    // ADR 0258).
    ("libsystem", libsystem::boot_test),
    // A dynamically linked program exercising Poly's own libdispatch.dylib (GCD).
    ("libdispatch", libdispatch::boot_test),
    // An Objective-C program with Poly's own libobjc.A.dylib (libobjc.rs,
    // ADR 0261).
    ("objc", libobjc::boot_test),
    // The libobjc visible spec tests on Poly in one boot (libobjc.rs, ADR 0261).
    ("objc-spec", libobjc::spec_boot_test),
    // CoreFoundation's spec tests and a C program with Poly's own
    // CoreFoundation.framework (corefoundation.rs, ADR 0260).
    ("corefoundation", corefoundation::boot_test),
    // A dynamically linked Objective-C/Foundation smoke test with Poly's own
    // Foundation.framework.
    ("foundation", foundation::boot_test),
    // BusyBox as init, its shell typed into on the serial console (busybox.rs).
    ("busybox", busybox::boot_test),
    // bash, coreutils, Python and gcc from the persistent ext4 root disk
    // (rootdisk.rs).
    ("rootdisk", rootdisk::boot_test),
    // 7-Zip's command line on the NT personality, skipped without the
    // cached 7za.exe (sevenzip.rs, ADR 0087).
    // One boot per step: every second step in each of two groups, which CI
    // runs in two jobs (shards `sevenzip` and `sevenzip-b`).
    ("7zip", sevenzip::boot_test_a),
    ("7zip-b", sevenzip::boot_test_b),
    // Chrome for Testing's headless --dump-dom on the NT personality, skipped
    // without the cached package (chromewin.rs, ADR 0155).
    ("chrome-win", chromewin::boot_test),
    // Stage 2: the same with Chrome's sandbox on (chromewin.rs, ADR 0206, ADR 0217).
    ("chrome-win-sandbox", chromewin::sandbox_boot_test),
    // Stage 7: Chrome's defaults, the sandbox and the GPU on, its GPU process sandboxed on the
    // software D3D11 device (chromewin.rs, ADR 0216 addendum).
    ("chrome-win-defaults", chromewin::defaults_boot_test),
    // Chrome's window on the desktop with its page painted, a URL typed into the address field
    // (stage 3; chromewin.rs, ADR 0155, ADR 0214).
    ("chrome-win-window", chromewin::window_boot_test),
    // Stage 5 and the S5 window: Chrome's default GPU flags on the software D3D11 device
    // (chromewin.rs, ADR 0211).
    ("chrome-win-gpu", chromewin::gpu_boot_test),
    // The same window from what `cargo xtask start` boots as "Desktop with Chrome for Windows": its
    // disk and launcher entry (chrometry.rs, ADR 0216).
    ("chrome-try", chrometry::group_boot_test),
    // Chrome closed maximized starts again, maximized (chrometry.rs, ADR 0234).
    ("chrome-try-max", chrometry::group_boot_test_maximized),
    // Git for Windows (MinGit) and its MSYS2 sh.exe on the NT personality, one boot: sh -c,
    // git --version, init, add, commit, log; skipped without the cached MinGit (gitwin.rs,
    // ADR 0194).
    ("git-win", gitwin::boot_test),
    // The 7-Zip scenario under the Windows API tracer, each step's trace
    // compared with the committed Windows reference, required (ADR 0114:
    // TRACE_REQUIRED; sevenzip_trace.rs, ADR 0110).
    ("wintrace", wintrace::boot_test),
    // The Wayland compositor as init with a C client (compositor.rs, ADR 0106).
    ("wayland", compositor::boot_test),
    // The compositor on DRM/KMS: page flips and vsync, a subsurface, a
    // popup, a dma-buf client buffer, the clipboard between two clients,
    // checked by screenshots (compositor_kms.rs, ADR 0116).
    ("wayland-kms", compositor_kms::boot_test),
    // The desktop: the compositor on virtio-gpu through DRM/KMS with the
    // shell, driven by QMP input (desktop.rs, ADR 0107).
    ("desktop", desktop::boot_test),
    // Window management, notifications on the session bus and the settings
    // window, then the settings read back in a second boot (desktop.rs,
    // ADR 0117).
    ("desktop-shell", desktop::shell_boot_test),
    // The window showing the screen is resized: the desktop follows (the
    // display event, a DRM hotplug event, a new KMS mode, the shell and
    // windows laid out again; desktop.rs, ADR 0145).
    ("desktop-resize", desktop::resize_boot_test),
    // The display scale switched to 150 % in the settings: the shell, the
    // frames and the pointer follow the same conversion (desktop.rs, ADR 0179).
    ("desktop-scale", desktop::scale_boot_test),
    // A Windows GUI program's window on the desktop through win32k's
    // desktop link, /dev/win32k (desktop.rs, ADR 0131).
    ("desktop-win32", desktop::win32_boot_test),
    // Poly's own Files and Terminal on the desktop: a shell command typed
    // into the Terminal, its file found in Files (desktop.rs, ADR 0134).
    ("desktop-apps", desktop::apps_boot_test),
    // A Windows installer opened from Downloads by Poly's installer, run on the NT
    // personality, its shortcut a launcher entry (desktop/wininstaller.rs, ADR 0230).
    ("win-installer", desktop::wininstaller::boot_test),
    // X11 apps through Xwayland on the desktop, from the root disk
    // (xwayland.rs, ADR 0118).
    ("xwayland", xwayland::boot_test),
    // GTK 3, GTK 4 and Qt apps on the desktop from the toolkits' root disk,
    // and VLC playing a video with sound (toolkits.rs, ADR 0120).
    ("toolkits", toolkits::boot_test),
    // Chromium from pinned Debian packages, headless and on the desktop with
    // its sandbox; skipped until its packages are fetched (chromium.rs,
    // docs/chromium-linux-gaps.md).
    ("chromium", chromium::boot_test),
    // The desktop from Chromium's disk, `cargo xtask desktop --chromium`: Poly's
    // apps on it, the settings disk, Chromium the default browser; skipped
    // until the packages are fetched (chromium.rs, ADR 0147).
    ("chromium-desktop", chromium::desktop_boot_test),
    // A Debian package opened from Files and by xdg-open, installed by Poly's
    // installer with the disk's own apt and dpkg, found in the launcher and
    // started; skipped until the packages are fetched (installer.rs, ADR 0173).
    ("linux-installer", installer::boot_test),
    // The same app uninstalled from Files' Applications folder with Debian's
    // apt, and an AppImage downloaded in the guest, installed, run and
    // uninstalled; skipped until the packages are fetched (installer2.rs,
    // ADR 0180).
    ("linux-installer-2", installer2::boot_test),
    // Google Chrome for Linux from its .deb, installed by Poly's installer,
    // started as the desktop's user, a page drawn; skipped until the packages
    // and Chrome's .deb are fetched (linuxchrome.rs, ADR 0218).
    ("linux-chrome", linuxchrome::boot_test),
    // Networking: virtio-net on QEMU's user networking, against servers on
    // the host (see net.rs).
    ("net", net::boot_tests),
    // Sound: /bin/pcm-tone plays through ALSA on virtio-sound, QEMU's wav
    // backend records it, and the recording is checked (sound.rs, ADR 0104).
    ("sound", sound::boot_tests),
    ("ext2", |k, s| {
        eprintln!("==> boot test: a file written to the ext2 test disk in one boot is there in the next");
        ext2_persistence_test(k, s)
    }),
    ("ext4", ext4disk::boot_tests),
    ("missing-devices", missing_device_tests),
    // What the screen shows: a screenshot through QMP, compared pixel for
    // pixel with the boot screen poly-gfx draws for the same size, after the
    // display tests (which draw and must put the screen back).
    ("screen", screenshot_test),
    // The same on a virtio GPU instead of the VGA: the scanout's preferred
    // mode, the display tests, and a screenshot of what the device shows
    // (ADR 0102).
    ("virtio-gpu", virtio_gpu_test),
    // DRM/KMS on the virtio GPU: the kernel's DRM tests, then
    // /bin/drm-kms sets a mode, flips and draws through /dev/dri/card0,
    // checked by screenshots, and the console comes back (drm.rs, ADR 0108).
    ("drm", drm::boot_tests),
    // Unmodified Mesa on that device from the root disk: modetest lists and
    // sets a mode, kmscube renders with kms_swrast (llvmpipe) through GBM
    // and EGL, checked by screenshots (mesa.rs, ADR 0115).
    ("mesa", mesa::boot_test),
    // 3D: Mesa's virgl driver (eglinfo, kmscube with hardware GL, screenshots
    // through VNC) and Venus on a virtio GPU with virgl, skipped where the
    // host cannot run QEMU's OpenGL display (virgl.rs, ADR 0119).
    ("virgl", virgl::boot_test),
    // The screen terminal: a command typed on the keyboard runs in the shell
    // on the screen, whose output and status bar show up.
    ("terminal", |k, s| {
        eprintln!(
            "==> boot test: a command typed on the keyboard runs in the screen terminal (screenshots through QMP)"
        );
        terminal::boot_test(k, s, &kernel_version()?)
    }),
    // Input: keys, motion, the wheel and clicks from QMP through the PS/2
    // and virtio-input devices to /dev/input/event* (input.rs, ADR 0103).
    ("input", input::boot_tests),
    ("faults", fault_tests),
    ("failures", failure_tests),
];

/// The slices of the boot tests that CI's jobs run
/// (`cargo xtask boot-tests --shard <name>[,<name>...]`): every group is in
/// exactly one shard, and `.github/workflows/ci.yml` lists, per job, the
/// shards it runs (`shards:`), each at least once. The kernel and the
/// programs are built once by the `build` jobs (ADR 0156), so a job is its
/// boots plus about half a minute of setup: the shards are small so the
/// workflow can combine them into jobs of equal length as the times change
/// without moving groups (the times of a CI run on KVM are in the comments).
/// `cargo xtask ci lint` checks that the workflow runs exactly these.
const CI_BOOT_SHARDS: [(&str, &[&str]); 19] = [
    // About 40 s.
    ("selftest", &["selftest-default", "selftest-2g", "selftest-polled", "selftest-max", "smp", "keyboard", "shell"]),
    // About 170 s: Linux programs, the root disk, Mach-O programs.
    (
        "userland",
        &[
            "programs",
            "native",
            "dynamic",
            "macho",
            "macho-mach",
            "macho-a64",
            "libsystem",
            "libdispatch",
            "objc",
            "objc-spec",
            "corefoundation",
            "foundation",
            "busybox",
            "rootdisk",
            "toolkits",
            "chromium",
            "chromium-desktop",
            "linux-installer",
            "linux-installer-2",
            "linux-chrome",
        ],
    ),
    // About 6 minutes each: every macOS system call test, a boot each, one
    // shard per architecture (macho_specs.rs).
    ("macho-specs", &["macho-specs"]),
    ("macho-specs-a64", &["macho-specs-a64"]),
    // About 60 s each: 7-Zip's command line on the NT personality, one boot per
    // step, every second step in each.
    ("sevenzip", &["7zip"]),
    ("sevenzip-b", &["7zip-b", "git-win"]),
    // Chrome for Windows, each stage its own job so a flaky window check can never hide stage 1
    // (the `chrome` job of the workflow fetches the package; ADR 0214).
    ("chrome-win", &["chrome-win"]),
    ("chrome-win-sandbox", &["chrome-win-sandbox", "chrome-win-defaults"]),
    // The window checks: about 220, 170 and 190 s, a job each.
    ("chrome-win-window", &["chrome-win-window"]),
    ("chrome-try", &["chrome-try"]),
    ("chrome-try-max", &["chrome-try-max"]),
    ("chrome-win-gpu", &["chrome-win-gpu"]),
    // The traced 7-Zip scenario, one boot: about 30 s on TCG (sevenzip_trace.rs).
    ("wintrace", &["wintrace"]),
    // About 60 s: the compositor and the desktop.
    ("desktop", &["wayland", "wayland-kms", "desktop", "desktop-resize", "desktop-scale", "desktop-win32"]),
    // About 55 s: window management, notifications and the settings window.
    ("desktop-shell", &["desktop-shell"]),
    // About 85 s: Poly's own Files and Terminal on the desktop; about 40 s: a Windows installer
    // through the front door.
    ("desktop-apps", &["desktop-apps", "win-installer"]),
    // X11 apps through Xwayland and Mesa: about 85 s.
    ("x11", &["xwayland", "mesa"]),
    // About 50 s.
    (
        "devices",
        &[
            "net",
            "sound",
            "ext2",
            "ext4",
            "missing-devices",
            "screen",
            "virtio-gpu",
            "drm",
            "virgl",
            "terminal",
            "input",
        ],
    ),
    // About 30 s.
    ("faults", &["faults", "failures"]),
];

/// The groups `selectors` name, in [`BOOT_GROUPS`] order: a selector is a
/// group's name or the part of names before a `-` (`selftest` is every
/// `selftest-*` group); `=name` is that group alone (the groups of a CI
/// shard: `desktop` would also be `desktop-shell`).
fn select_boot_groups(selectors: &[String]) -> Result<Vec<BootGroup>> {
    let matches = |sel: &str, name: &str| match sel.strip_prefix('=') {
        Some(exact) => name == exact,
        None => name == sel || name.strip_prefix(sel).is_some_and(|r| r.starts_with('-')),
    };
    if let Some(bad) = selectors.iter().find(|sel| !BOOT_GROUPS.iter().any(|(n, _)| matches(sel, n))) {
        let names: Vec<_> = BOOT_GROUPS.iter().map(|(n, _)| *n).collect();
        return Err(format!("no boot test group {bad:?}; the groups are {}", names.join(", ")));
    }
    Ok(BOOT_GROUPS.iter().copied().filter(|(n, _)| selectors.iter().any(|sel| matches(sel, n))).collect())
}

/// Build the kernel and run the boot test groups `selectors` name
/// ([`select_boot_groups`]), saying how long each took.
fn run_boot_groups(selectors: &[String]) -> Result {
    let groups = select_boot_groups(selectors)?;
    let build_started = Instant::now();
    let kernel = build_kernel(false)?;
    let syms = Arc::new(Symbols::from_file(&kernel)?);
    let built = build_started.elapsed();
    let started = Instant::now();
    let mut took = Vec::new();
    for (name, run) in groups {
        eprintln!("==> boot test group {name} (QEMU on {})", accel::get().name());
        let t = Instant::now();
        let result = run(&kernel, &syms).map_err(|e| format!("boot test group {name}: {e}"));
        // The time of each group as soon as it ends, so a run that fails or
        // is cancelled still shows where the time went.
        let d = t.elapsed();
        eprintln!("==> boot test group {name} took {d:.0?}");
        took.push((name, d));
        if let Err(e) = result {
            timing_summary(selectors, built, &took, Some(name));
            return Err(e);
        }
    }
    let line: Vec<String> = took.iter().map(|(n, d)| format!("{n} {d:.0?}")).collect();
    eprintln!("==> boot tests passed in {:.0?} ({})", started.elapsed(), line.join(", "));
    timing_summary(selectors, built, &took, None);
    Ok(())
}

/// Add the build and group times to the job summary of a GitHub Actions
/// run (`$GITHUB_STEP_SUMMARY`), where the times of every job are one click
/// away; does nothing elsewhere.
fn timing_summary(
    selectors: &[String],
    built: std::time::Duration,
    took: &[(&str, std::time::Duration)],
    failed: Option<&str>,
) {
    use std::fmt::Write as _;
    use std::io::Write as _;
    let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY") else { return };
    let mut text = format!("#### Boot tests `{}` on {}\n\n", selectors.join(" "), accel::get().name());
    text.push_str("| step | time |\n|---|---|\n");
    let _ = writeln!(text, "| build the kernel and test programs | {built:.0?} |");
    for (name, d) in took {
        let _ = writeln!(text, "| {name}{} | {d:.0?} |", if failed == Some(name) { " (failed)" } else { "" });
    }
    text.push('\n');
    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(path) {
        let _ = f.write_all(text.as_bytes());
    }
}

/// The groups of the CI shard `name`.
fn shard_groups(name: &str) -> Result<&'static [&'static str]> {
    CI_BOOT_SHARDS.iter().find(|(s, _)| *s == name).map(|(_, g)| *g).ok_or_else(|| {
        let names: Vec<_> = CI_BOOT_SHARDS.iter().map(|(s, _)| *s).collect();
        format!("no CI shard {name:?}; the shards are {}", names.join(", "))
    })
}

/// `boot-tests [--list] [--shard <name>[,<name>...]]... [group...]`: every boot
/// test, or the groups named, or those of CI shards ([`CI_BOOT_SHARDS`]).
fn boot_tests_command(args: &[String]) -> Result {
    let mut selectors = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--list" => {
                for (name, _) in BOOT_GROUPS {
                    let shard = CI_BOOT_SHARDS.iter().find(|(_, g)| g.contains(name)).map_or("-", |(s, _)| s);
                    println!("{name:<18} CI shard {shard}");
                }
                return Ok(());
            }
            "--shard" => {
                for name in it.next().ok_or("--shard needs a name")?.split(',') {
                    selectors.extend(shard_groups(name.trim())?.iter().map(|g| format!("={g}")));
                }
            }
            flag if flag.starts_with("--") => return Err(format!("boot-tests: unknown option {flag}")),
            group => selectors.push(group.to_string()),
        }
    }
    prebuilt::check_stamps(&["kernel", "tools"])?;
    if selectors.is_empty() {
        return boot_tests();
    }
    run_boot_groups(&selectors)
}

/// Every boot test group.
fn boot_tests() -> Result {
    let all: Vec<String> = BOOT_GROUPS.iter().map(|(n, _)| n.to_string()).collect();
    run_boot_groups(&all)
}

/// Boot in a mode other than the default, take a screenshot once the
/// display tests have passed, and compare it with the boot screen.
fn screenshot_test(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    let (w, h) = SCREENSHOT_DISPLAY;
    eprintln!("==> boot test: the screen shows the boot screen at {w}x{h} (screenshot through QMP)");
    if cfg!(not(unix)) {
        eprintln!("==> skipped: screenshots need a Unix host");
        return Ok(());
    }
    let target = root().join("target");
    std::fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
    let file = target.join("poly-screen-test.ppm");
    // No screen terminal: it would draw over the boot screen once the
    // tests pass.
    let append = format!("poly.test=display {TEST_DISPLAY_FLAG} poly.display={w}x{h} poly.terminal=off");
    let shot = Screenshot { marker: PASS_MARKER, file: &file };
    let b = boot_with(kernel, syms, DEFAULT_MEMORY, &append, Devices::None, &[], Some(shot), |_| {})?;
    b.tests(&b.output)?;
    let got = screen::Image::read_ppm(&file)?;
    let want = screen::boot_screen(w, h, &kernel_version()?);
    screen::compare(&got, &want).map_err(|e| {
        let expected = target.join("poly-screen-expected.ppm");
        let saved =
            want.write_ppm(&expected).map_or_else(|e| e, |()| format!("expected image: {}", expected.display()));
        format!("the screenshot ({}) is not the boot screen: {e}; {saved}", file.display())
    })
}

/// Boot with a virtio GPU instead of the VGA, its scanout preferring
/// [`VIRTIO_GPU_DISPLAY`], and no `poly.display=`: the kernel must find
/// the device, take that mode from `GET_DISPLAY_INFO`, pass the display
/// tests on it (which draw and flush patterns and switch modes, and must
/// put the screen back), and show the boot screen, which a screenshot of
/// the device's scanout compares pixel for pixel.
fn virtio_gpu_test(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    let (w, h) = VIRTIO_GPU_DISPLAY;
    eprintln!(
        "==> boot test: on virtio-gpu, the scanout's preferred mode {w}x{h} shows the boot screen (screenshot through QMP)"
    );
    if cfg!(not(unix)) {
        eprintln!("==> skipped: screenshots need a Unix host");
        return Ok(());
    }
    let target = root().join("target");
    std::fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
    let file = target.join("poly-screen-virtio-gpu.ppm");
    let append = format!("poly.test=display {TEST_DISPLAY_FLAG} {TEST_VIRTIO_GPU_FLAG} poly.terminal=off");
    let shot = Screenshot { marker: PASS_MARKER, file: &file };
    let args = virtio_gpu_args(Some((w, h)));
    let b = boot_with(kernel, syms, DEFAULT_MEMORY, &append, Devices::None, &args, Some(shot), |_| {})?;
    let report = b.tests(&b.output)?;
    let ran = |name: &str| report.passed.iter().any(|t| t == name);
    for test in ["display::virtio_gpu_mode_set", "display::virtio_gpu_draws_and_flushes_a_pattern"] {
        if !ran(test) {
            return Err(format!("the kernel test {test} did not run and pass"));
        }
    }
    let shown = b
        .output
        .lines()
        .any(|l| l.contains("display: virtio-gpu ") && l.contains(&format!(" {w}x{h}x32 (Preferred size)")));
    if !shown {
        return Err(format!("the kernel did not report the virtio GPU's preferred mode {w}x{h} as the display"));
    }
    let got = screen::Image::read_ppm(&file)?;
    let want = screen::boot_screen(w, h, &kernel_version()?);
    screen::compare(&got, &want).map_err(|e| {
        let expected = target.join("poly-screen-virtio-gpu-expected.ppm");
        let saved =
            want.write_ppm(&expected).map_or_else(|e| e, |()| format!("expected image: {}", expected.display()));
        format!("the virtio-gpu screenshot ({}) is not the boot screen: {e}; {saved}", file.display())
    })
}

/// Boot with a `poly.selftest.*` flag that makes the kernel fault on purpose
/// and check that the fault was reported: a panic whose message contains
/// `report`, and QEMU's failure status.
fn expect_fault(kernel: &Path, syms: &Arc<Symbols>, flag: &str, report: &str) -> Result<Boot> {
    let b = boot(kernel, syms, DEFAULT_MEMORY, &format!("poly.qemu_exit {flag}"), Devices::None)?;
    let reported = b.output.contains("KERNEL PANIC") && b.output.contains(report);
    if b.status != Some(QEMU_FAILURE) || !reported {
        return Err(format!("{flag}: expected a panic reporting \"{report}\" (status {:?})", b.status));
    }
    Ok(b)
}

/// The rest of the first output line that starts with `prefix`: the address
/// a negative test announced before touching it.
fn announced<'a>(output: &'a str, prefix: &str) -> Result<&'a str> {
    output
        .lines()
        .find_map(|l| l.trim().strip_prefix(prefix))
        .ok_or_else(|| format!("the kernel did not print \"{prefix}<address>\""))
}

fn host_tests() -> Result {
    // poly-font's tests on the bundled fonts run when they are fetched
    // (`cargo xtask fonts fetch`) and skip, saying so, when not.
    let fonts = fonts::cached();
    let cargo_test = |extra: &[&str]| {
        let mut cmd = cargo();
        cmd.current_dir(root()).arg("test").args(extra);
        if let Some(dir) = &fonts {
            cmd.env(fonts::TEST_ENV, dir);
        }
        cmd
    };
    // Build every test once, then run poly-ext2's long ones (the journal and
    // ext4 tests: 70 s) beside the rest: cargo runs test binaries one after
    // the other, and the machine has cores to spare.
    step("build the host tests", &mut cargo_test(&["--workspace", "--no-run"]))?;
    let (ext2, rest) = thread::scope(|s| {
        let ext2 = s.spawn(|| step("host tests (poly-ext2)", &mut cargo_test(&["--package", "poly-ext2"])));
        let rest = step("host tests", &mut cargo_test(&["--workspace", "--exclude", "poly-ext2"]));
        (ext2.join().unwrap_or_else(|_| Err("the poly-ext2 tests panicked".into())), rest)
    });
    rest?;
    ext2
}

fn test() -> Result {
    host_tests()?;
    boot_tests()
}

/// `ci lint --quick`: only what changed against `origin/main` (quicklint.rs).
static LINT_QUICK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Formatting, clippy and the source checks; with `--quick`, of the
/// crates that have a file changed against `origin/main` (the full lint,
/// which CI runs, is the gate: ADR 0174).
fn lint() -> Result {
    if !LINT_QUICK.load(std::sync::atomic::Ordering::Relaxed) {
        lint_units(&quicklint::Plan::everything())?;
        return source_checks(None);
    }
    let changed = quicklint::changed(&root())?;
    let plan = match quicklint::plan(&changed, &quicklint::members(&root())?) {
        Ok(plan) => plan,
        Err(why) => {
            eprintln!("==> lint --quick: {why}: the full lint");
            lint_units(&quicklint::Plan::everything())?;
            return source_checks(None);
        }
    };
    eprintln!(
        "==> lint --quick: {} files changed against origin/main; checking {} (not what depends on them: CI runs the full lint)",
        changed.len(),
        plan.describe()
    );
    lint_units(&plan)?;
    source_checks(Some(&changed))
}

/// The longest rustfmt command line [`fmt_all_chunked`] makes: Windows allows
/// 32767 characters in all.
const FMT_ARGS_MAX: usize = 16_000;

/// `cargo fmt --all --check --manifest-path <manifest>`: rustfmt over the root
/// file of every target of every local package (the workspace's members and
/// the path dependencies they reach), grouped by edition. cargo fmt hands them
/// all to one rustfmt, a command line longer than Windows takes for the win32
/// workspace (os error 206); here each rustfmt gets at most [`FMT_ARGS_MAX`]
/// characters of them.
fn fmt_all_chunked(name: &str, manifest: &Path) -> Result {
    let out = cargo()
        .args(["metadata", "--format-version", "1", "--manifest-path"])
        .arg(manifest)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo metadata --manifest-path {}: {}", manifest.display(), out.status));
    }
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("cargo metadata: {e}"))?;
    let chunks = fmt_chunks(&meta, FMT_ARGS_MAX)?;
    for (i, (edition, files)) in chunks.iter().enumerate() {
        let label = if chunks.len() == 1 { name.to_string() } else { format!("{name} {}/{}", i + 1, chunks.len()) };
        step(&label, Command::new("rustfmt").current_dir(root()).args(["--check", "--edition", edition]).args(files))?;
    }
    Ok(())
}

/// The root files of the local packages in `cargo metadata` output, as
/// (edition, files) groups of at most `max` characters of file names each,
/// in a stable order.
fn fmt_chunks(meta: &serde_json::Value, max: usize) -> Result<Vec<(String, Vec<String>)>> {
    let mut by_edition: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
        std::collections::BTreeMap::new();
    for p in meta["packages"].as_array().ok_or("cargo metadata: no packages")? {
        if !p["source"].is_null() {
            continue;
        }
        for t in p["targets"].as_array().into_iter().flatten() {
            let (Some(src), Some(edition)) = (t["src_path"].as_str(), t["edition"].as_str()) else {
                return Err(format!("cargo metadata: a target of {} without src_path or edition", p["name"]));
            };
            by_edition.entry(edition.to_string()).or_default().insert(src.to_string());
        }
    }
    let mut out = Vec::new();
    for (edition, files) in by_edition {
        let mut chunk: Vec<String> = Vec::new();
        let mut len = 0;
        for f in files {
            if !chunk.is_empty() && len + f.len() + 1 > max {
                out.push((edition.clone(), std::mem::take(&mut chunk)));
                len = 0;
            }
            len += f.len() + 1;
            chunk.push(f);
        }
        if !chunk.is_empty() {
            out.push((edition, chunk));
        }
    }
    Ok(out)
}

/// rustfmt's checks of `plan`, one after the other.
fn fmt_checks(plan: &quicklint::Plan) -> Result {
    if plan.all_host {
        step("fmt (host)", cargo().current_dir(root()).args(["fmt", "--all", "--check"]))?;
    } else if !plan.packages.is_empty() {
        let mut cmd = cargo();
        cmd.current_dir(root()).args(["fmt", "--check"]);
        for package in &plan.packages {
            cmd.args(["--package", package]);
        }
        step("fmt (changed host packages)", &mut cmd)?;
    }
    if plan.kernel {
        step("fmt (kernel)", cargo().current_dir(kernel_dir()).args(["fmt", "--check"]))?;
    }
    if plan.ntdll {
        step(
            "fmt (ntdll)",
            cargo().args(["fmt", "--check", "--manifest-path"]).arg(root().join("personalities/nt/ntdll/Cargo.toml")),
        )?;
    }
    if plan.libsystem {
        step(
            "fmt (libsystem)",
            cargo()
                .args(["fmt", "--check", "--manifest-path"])
                .arg(root().join("personalities/xnu/libsystem/Cargo.toml")),
        )?;
    }
    if plan.libdispatch {
        step(
            "fmt (libdispatch)",
            cargo()
                .args(["fmt", "--check", "--manifest-path"])
                .arg(root().join("personalities/xnu/libdispatch/Cargo.toml")),
        )?;
    }
    if plan.libobjc {
        step(
            "fmt (libobjc)",
            cargo()
                .args(["fmt", "--check", "--manifest-path"])
                .arg(root().join("personalities/xnu/libobjc/Cargo.toml")),
        )?;
    }
    if plan.corefoundation {
        step(
            "fmt (corefoundation)",
            cargo()
                .args(["fmt", "--check", "--manifest-path"])
                .arg(root().join("personalities/xnu/corefoundation/Cargo.toml")),
        )?;
    }
    if plan.foundation {
        step(
            "fmt (foundation)",
            cargo()
                .args(["fmt", "--check", "--manifest-path"])
                .arg(root().join("personalities/xnu/foundation/Cargo.toml")),
        )?;
    }
    for (on, fw) in [
        (plan.iosurface, &macfw::IOSURFACE),
        (plan.coregraphics, &macfw::COREGRAPHICS),
        (plan.coretext, &macfw::CORETEXT),
        (plan.iokit, &macfw::IOKIT),
        (plan.security, &macfw::SECURITY),
        (plan.systemconfiguration, &macfw::SYSTEMCONFIGURATION),
        (plan.coreservices, &macfw::CORESERVICES),
    ] {
        if on {
            step(
                &format!("fmt ({})", fw.name),
                cargo().args(["fmt", "--check", "--manifest-path"]).arg(root().join(fw.crate_dir).join("Cargo.toml")),
            )?;
        }
    }
    if plan.appkit {
        step(
            "fmt (appkit)",
            cargo().args(["fmt", "--check", "--manifest-path"]).arg(root().join("personalities/xnu/appkit/Cargo.toml")),
        )?;
    }
    if plan.quartzcore {
        step(
            "fmt (quartzcore)",
            cargo()
                .args(["fmt", "--check", "--manifest-path"])
                .arg(root().join("personalities/xnu/quartzcore/Cargo.toml")),
        )?;
    }
    if plan.win32 {
        fmt_all_chunked("fmt (win32)", &root().join("personalities/nt/win32/Cargo.toml"))?;
    }
    if plan.wintrace {
        // The Windows API tracer's DLL sources (no manifest of their own: the
        // kit's generated workspace builds them, wintrace.rs).
        step(
            "fmt (wintrace)",
            Command::new("rustfmt").args(["--check", "--edition", "2024"]).args(
                [
                    "tools/wintrace/polytrace/src/lib.rs",
                    "tools/wintrace/polytrace/build.rs",
                    "tools/wintrace/polytrace-sync/src/lib.rs",
                    "tools/wintrace/polytrace-sync/build.rs",
                    "tools/wintrace/polytrace-sync/src/dump.rs",
                    "tools/wintrace/polytrace-agg/src/lib.rs",
                    "tools/wintrace/polytrace-agg/build.rs",
                    "tools/wintrace/proxy/common.rs",
                    "tools/wintrace/proxy/common_agg.rs",
                ]
                .map(|f| root().join(f)),
            ),
        )?;
    }
    Ok(())
}

/// Formatting and clippy of the units of `plan`.
fn lint_units(plan: &quicklint::Plan) -> Result {
    // rustfmt (one process per workspace, a single thread each: 15 s for the
    // host workspace) and the clippy runs that build apart (host and Windows
    // xtask share `target/`, the kernel has its own, the native programs
    // theirs) run side by side: the lint takes as long as the longest of them.
    let (fmt, host, kernel, native) = thread::scope(|s| {
        let fmt = s.spawn(|| fmt_checks(plan));
        let host = s.spawn(|| -> Result {
            if plan.all_host {
                step(
                    "clippy (host)",
                    cargo().current_dir(root()).args([
                        "clippy",
                        "--workspace",
                        "--all-targets",
                        "--",
                        "-D",
                        "warnings",
                    ]),
                )?;
            } else if !plan.packages.is_empty() {
                let mut cmd = cargo();
                cmd.current_dir(root()).arg("clippy");
                for package in &plan.packages {
                    cmd.args(["--package", package]);
                }
                step("clippy (changed host packages)", cmd.args(["--all-targets", "--", "-D", "warnings"]))?;
            }
            // xtask itself on Windows, so building and booting work on a Windows
            // host too (hostfs.rs has the stand-ins for what needs Linux).
            if plan.xtask_windows {
                step(
                    "clippy (xtask for Windows)",
                    cargo().current_dir(root()).args([
                        "clippy",
                        "--package",
                        "xtask",
                        "--all-targets",
                        "--target",
                        "x86_64-pc-windows-msvc",
                        "--",
                        "-D",
                        "warnings",
                    ]),
                )?;
            }
            // The pipeline tool (`cargo xtask pipeline ...`) too: what needs Linux
            // (the tracer, the diff runner's reference runs, the app trees) is
            // behind `cfg(unix)` and reports that at run time (ADR 0124).
            if plan.pipeline_windows {
                step(
                    "clippy (pipeline for Windows)",
                    cargo().current_dir(root()).args([
                        "clippy",
                        "--package",
                        "poly-pipeline",
                        "--all-targets",
                        "--target",
                        "x86_64-pc-windows-msvc",
                        "--",
                        "-D",
                        "warnings",
                    ]),
                )?;
            }
            Ok(())
        });
        let kernel = s.spawn(|| -> Result {
            if !plan.kernel {
                return Ok(());
            }
            step("clippy (kernel)", kernel_cargo()?.args(["clippy", "--", "-D", "warnings"]))
        });
        // The native programs and poly-rt for the native target (ADR 0125).
        let native = if plan.native { native::lint() } else { Ok(()) };
        let join = |h: thread::ScopedJoinHandle<'_, Result>| h.join().unwrap_or_else(|_| Err("a lint panicked".into()));
        (join(fmt), join(host), join(kernel), native)
    });
    fmt?;
    host?;
    kernel?;
    native?;
    // The aarch64 boot stub: its own package (ADR 0154).
    if plan.aarch64 {
        aarch64::lint()?;
    }
    // Poly's libSystem, for its Darwin target (ADR 0258).
    if plan.libsystem {
        libsystem::lint()?;
    }
    // Poly's libdispatch, for its Darwin target.
    if plan.libdispatch {
        libdispatch::lint()?;
    }
    // Poly's libobjc, for its Darwin target (ADR 0261).
    if plan.libobjc {
        libobjc::lint()?;
    }
    // Poly's CoreFoundation, for its Darwin target (ADR 0260).
    if plan.corefoundation {
        corefoundation::lint()?;
    }
    // Poly's Foundation, for its Darwin target.
    if plan.foundation {
        foundation::lint()?;
    }
    for (on, fw) in [
        (plan.iosurface, &macfw::IOSURFACE),
        (plan.coregraphics, &macfw::COREGRAPHICS),
        (plan.coretext, &macfw::CORETEXT),
        (plan.iokit, &macfw::IOKIT),
        (plan.security, &macfw::SECURITY),
        (plan.systemconfiguration, &macfw::SYSTEMCONFIGURATION),
        (plan.coreservices, &macfw::CORESERVICES),
    ] {
        if on {
            macfw::lint(fw)?;
        }
    }
    // Poly's AppKit and QuartzCore, for their Darwin target.
    if plan.appkit {
        appkit::lint()?;
    }
    if plan.quartzcore {
        quartzcore::lint()?;
    }
    Ok(())
}

/// The checks of the sources that are not rustfmt's or clippy's; the
/// conflict markers in the `changed` files only, or in every tracked file.
fn source_checks(changed: Option<&[String]>) -> Result {
    eprintln!("==> font tables");
    font::run(&root(), &["--check".into()])?;
    eprintln!("==> Wayland protocol modules");
    wayland::run(&root(), &["--check".into()])?;
    eprintln!("==> global_asm! labels");
    asmlabels::check(&kernel_dir().join("src"))?;
    eprintln!("==> 32-bit forms of the Win32 modules' raw-dylib links");
    wow64::check_links(&root())?;
    eprintln!("==> merge conflict markers");
    conflicts::check(&root(), changed)?;
    eprintln!("==> the CI workflow runs every part and boot test shard");
    check_workflow(&root().join(WORKFLOW))
}

/// The boot tests a second time on QEMU's emulator, when the first ran on
/// a hypervisor: the self-test boots, so code paths only TCG takes (and TCG's own
/// quirks) stay tested. A separate xtask, since the accelerator is chosen
/// once per process.
fn tcg_boot_tests() -> Result {
    if accel::get() == accel::Accel::Tcg {
        return Ok(());
    }
    let xtask = std::env::current_exe().map_err(|e| format!("the xtask binary: {e}"))?;
    let mut cmd = Command::new(xtask);
    cmd.args(["boot-tests", "--shard", TCG_SHARD]).env(accel::ENV, "tcg");
    step(&format!("boot tests on TCG (shard {TCG_SHARD})"), &mut cmd)
}

/// The boot test shard CI also runs on TCG ([`tcg_boot_tests`]).
const TCG_SHARD: &str = "selftest";

/// The coverage map's checks. The README's progress section, the progress
/// graphics and the ADR index are not checked against `coverage/` and the
/// roadmap any more: `main` regenerates them after every merge, and a pull
/// request must not change them (ADR 0213). `POLY_PR_BASE` names the commit
/// the change is compared with (CI sets it to the pull request's base);
/// without it, the merge base with `origin/main`, where there is one.
fn coverage_checks() -> Result {
    coverage(&["check".into()])?;
    let mut args = vec!["generated-check".to_string()];
    if let Some(base) = std::env::var("POLY_PR_BASE").ok().filter(|b| !b.is_empty()) {
        args.extend(["--base".into(), base]);
    }
    coverage(&args)
}

/// The slices CI runs Linux `polycheck` in, one job each (`cargo xtask ci
/// pipeline --shard I/N`, I from 1 to N): a slice of the corpus in each, and
/// selfcheck in the first.
const PIPELINE_SHARDS: usize = 4;

/// The slices CI runs `win polycheck` in, one job each (`cargo xtask ci
/// pipeline --shard win-I/N`): the green Windows entries' tests whose name
/// hashes to slice I (ADR 0156, addendum). `cargo xtask ci lint` checks that
/// the workflow runs every slice of both.
const WIN_PIPELINE_SHARDS: usize = 4;

/// A slice of the pipeline checks (`ci pipeline --shard`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PipelineSlice {
    /// `I/N`: slice I of N of Linux `polycheck` (and selfcheck in slice 1).
    Linux(usize, usize),
    /// `win-I/N`: slice I of N of `win polycheck`.
    Windows(usize, usize),
}

impl PipelineSlice {
    /// `I/N` or `win-I/N`, with 1 <= I <= N.
    fn parse(text: &str) -> std::result::Result<Self, String> {
        let bad = || format!("ci: --shard {text}: expected I/N or win-I/N with 1 <= I <= N, like 2/4 or win-1/4");
        let (windows, rest) = match text.strip_prefix("win-") {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (i, n) = rest.split_once('/').ok_or_else(bad)?;
        let (i, n): (usize, usize) = (i.parse().map_err(|_| bad())?, n.parse().map_err(|_| bad())?);
        if i == 0 || i > n {
            return Err(bad());
        }
        Ok(if windows { Self::Windows(i, n) } else { Self::Linux(i, n) })
    }

    /// Every slice the workflow's pipeline matrix runs, in its order.
    fn all() -> Vec<String> {
        (1..=PIPELINE_SHARDS)
            .map(|i| format!("{i}/{PIPELINE_SHARDS}"))
            .chain((1..=WIN_PIPELINE_SHARDS).map(|i| format!("win-{i}/{WIN_PIPELINE_SHARDS}")))
            .collect()
    }
}

/// The slice of the pipeline checks to run (`ci pipeline --shard`); unset:
/// all of them.
static PIPELINE_SHARD: std::sync::OnceLock<PipelineSlice> = std::sync::OnceLock::new();

/// The agent pipeline's checks against the reference OS (or one slice of
/// them, [`PIPELINE_SHARD`]).
fn pipeline_checks() -> Result {
    prebuilt::check_stamps(&["kernel", "tools"])?;
    let shard = PIPELINE_SHARD.get().copied();
    let linux = match shard {
        None => Some(None),
        Some(PipelineSlice::Linux(i, n)) => Some(Some((i, n))),
        Some(PipelineSlice::Windows(..)) => None,
    };
    if let Some(slice) = linux {
        if slice.is_none_or(|(i, _)| i == 1) {
            // The test corpus on Linux against itself: the tracer and the
            // diff runner must find no differences. Takes a few seconds;
            // skips itself without a C compiler or where ptrace is not
            // permitted.
            pipeline(&["selfcheck".into()])?;
        }
        // The corpus and the visible spec tests of every green coverage
        // entry on Poly against Linux (one QEMU boot per test, several at a
        // time): the tests of tests/linux/poly-pass.txt and of the green
        // entries must pass. Skips itself like selfcheck, and without QEMU.
        let mut polycheck = vec!["polycheck".to_string()];
        if let Some((i, n)) = slice {
            polycheck.extend(["--shard".to_string(), format!("{i}/{n}")]);
        }
        pipeline(&polycheck)?;
    }
    let windows = match shard {
        None => Some(None),
        Some(PipelineSlice::Windows(i, n)) => Some(Some((i, n))),
        Some(PipelineSlice::Linux(..)) => None,
    };
    if let Some(slice) = windows {
        // The visible tests of every green Windows entry on Poly against
        // their recorded Windows results (ADR 0099). Skips itself without
        // QEMU, and without clang++/lld-link for C++ tests built here.
        let mut win = vec!["win".to_string(), "polycheck".to_string()];
        if let Some((i, n)) = slice {
            win.extend(["--shard".to_string(), format!("{i}/{n}")]);
        }
        pipeline(&win)?;
    }
    Ok(())
}

/// A part of CI: its name (`cargo xtask ci <name>`) and what it runs.
type CiPart = (&'static str, fn() -> Result);

/// The parts of `cargo xtask ci`, in the order it runs them. CI on GitHub
/// runs each as a job of its own (`cargo xtask ci <part>`), and the boot
/// tests as one job per shard ([`CI_BOOT_SHARDS`], `boot-tests --shard`)
/// plus the TCG run ([`tcg_boot_tests`]).
const CI_PARTS: [CiPart; 6] = [
    ("lint", lint),
    ("host-tests", host_tests),
    ("boot-tests", || boot_tests().and_then(|()| tcg_boot_tests())),
    ("coverage", coverage_checks),
    ("pipeline", pipeline_checks),
    ("aarch64", aarch64::ci),
];

/// The GitHub Actions workflow that runs CI.
const WORKFLOW: &str = ".github/workflows/ci.yml";

/// Check that the workflow at `path` runs every part of `cargo xtask ci`
/// (but the boot tests, which run by shard), the boot test shards of
/// [`CI_BOOT_SHARDS`] (the `shards:` of the matrix entries that start with
/// `- boot:`, each shard in at least one entry on the default accelerator,
/// the entry with `accel: tcg` running exactly [`TCG_SHARD`]), and every
/// slice of the pipeline checks (a line `slice: [1/3, 2/3, ...]`).
fn check_workflow(path: &Path) -> Result {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    workflow_problems(&text).map_err(|p| format!("{}: {}", path.display(), p.join("; ")))
}

/// The matrix entries of the boot job and of the `chrome` job (`- chrome: <name>`, ADR 0214):
/// `(accelerator, shards)`.
fn workflow_boot_entries(text: &str) -> Vec<(String, Vec<String>)> {
    let mut entries: Vec<(String, Vec<String>)> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with("- boot:") || line.starts_with("- chrome:") {
            entries.push(("auto".into(), Vec::new()));
        } else if let Some(entry) = entries.last_mut() {
            if let Some(list) = line.strip_prefix("shards:") {
                entry.1 = list.split(',').map(|s| s.trim().trim_matches('"').to_string()).collect();
            } else if let Some(accel) = line.strip_prefix("accel:") {
                entry.0 = accel.trim().to_string();
            }
        }
    }
    entries
}

fn workflow_problems(text: &str) -> std::result::Result<(), Vec<String>> {
    let mut problems = Vec::new();
    for (part, _) in CI_PARTS.iter().filter(|(p, _)| *p != "boot-tests") {
        if !text.contains(&format!("xtask ci {part}")) {
            problems.push(format!("no job runs `xtask ci {part}`"));
        }
    }
    let entries = workflow_boot_entries(text);
    if entries.is_empty() {
        problems.push("no boot test matrix entry `- boot: <name>` with `shards:`".into());
    }
    let mut listed: Vec<&str> =
        entries.iter().filter(|(a, _)| a != "tcg").flat_map(|(_, s)| s.iter().map(String::as_str)).collect();
    listed.sort_unstable();
    let mut want: Vec<&str> = CI_BOOT_SHARDS.iter().map(|(s, _)| *s).collect();
    want.sort_unstable();
    if listed != want {
        problems.push(format!("the boot test matrix runs shards {listed:?}, xtask has {want:?} (each exactly once)"));
    }
    if !entries.iter().any(|(a, s)| a == "tcg" && s == &[TCG_SHARD]) {
        problems.push(format!("the matrix does not run shard {TCG_SHARD} alone with `accel: tcg`"));
    }
    if !text.contains("boot-tests --shard ${{ matrix.shards }}") {
        problems.push("no job runs `boot-tests --shard ${{ matrix.shards }}`".into());
    }
    let slices = text.lines().map(str::trim).find_map(|l| l.strip_prefix("slice: [")?.strip_suffix(']'));
    let want_slices = PipelineSlice::all();
    match slices {
        None => problems.push("no pipeline matrix line `slice: [...]`".into()),
        Some(list) => {
            let listed: Vec<&str> = list.split(',').map(str::trim).collect();
            if listed != want_slices {
                problems.push(format!("the pipeline matrix lists slices {listed:?}, xtask has {want_slices:?}"));
            }
        }
    }
    if !text.contains("ci pipeline --shard ${{ matrix.slice }}") {
        problems.push("no job runs `ci pipeline --shard ${{ matrix.slice }}`".into());
    }
    // The build jobs make what the others take (ADR 0156).
    if !text.contains("part: [kernel, tools]") || !text.contains("cargo xtask prebuild ${{ matrix.part }}") {
        problems.push("no `build` job runs `cargo xtask prebuild ${{ matrix.part }}` for part: [kernel, tools]".into());
    }
    if text.matches("POLY_PREBUILT: 1").count() < 2 || text.matches("./.github/actions/prebuilt").count() < 2 {
        problems.push("the boot and pipeline jobs must unpack the build jobs' files and set POLY_PREBUILT: 1".into());
    }
    // The 7zip boot test's binary is fetched and cached by version (ADR 0087).
    if !text.contains("cargo xtask win fetch-7zip") || !text.contains(&format!("key: 7zip-{}", sevenzip::VERSION)) {
        problems.push(format!("no job fetches 7-Zip {} into a cache keyed 7zip-{0}", sevenzip::VERSION));
    }
    // Chrome for Windows runs in its own job, with the package fetched and cached by version, and a
    // missing package is a failure there, not a skip (ADR 0214).
    if !text.contains("xtask chrome-win fetch") || !text.contains(&format!("key: chrome-win-{}", chromewin::VERSION)) {
        problems.push(format!("no job fetches Chrome {} into a cache keyed chrome-win-{0}", chromewin::VERSION));
    }
    if !text.contains("POLY_CHROME_REQUIRED: 1") {
        problems
            .push("the `chrome` job must set POLY_CHROME_REQUIRED: 1 (a missing Chrome is not a skip in CI)".into());
    }
    if !text.lines().any(|l| l.trim().starts_with("needs: [changes, lint") && l.contains("chrome")) {
        problems.push("the `ci` job does not need the `chrome` job".into());
    }
    if problems.is_empty() { Ok(()) } else { Err(problems) }
}

/// `ci [part...] [--shard I/N]`: every part of CI ([`CI_PARTS`]), or the
/// ones named; with `--shard`, only slice I of N of the pipeline part
/// ([`PIPELINE_SHARD`]), the slices the workflow runs in parallel. `ci lint
/// --quick` lints only what changed against `origin/main` ([`lint`]).
fn ci(args: &[String]) -> Result {
    let mut parts: Vec<&String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--quick" {
            LINT_QUICK.store(true, std::sync::atomic::Ordering::Relaxed);
        } else if a == "--shard" {
            let text = it.next().ok_or("ci: --shard needs I/N or win-I/N")?;
            PIPELINE_SHARD.set(PipelineSlice::parse(text)?).map_err(|_| "ci: --shard twice".to_string())?;
        } else {
            parts.push(a);
        }
    }
    let names: Vec<&str> = CI_PARTS.iter().map(|(n, _)| *n).collect();
    if let Some(bad) = parts.iter().find(|a| !names.contains(&a.as_str())) {
        return Err(format!("ci: no part {bad:?}; the parts are {}", names.join(", ")));
    }
    if PIPELINE_SHARD.get().is_some() && !parts.iter().any(|a| a.as_str() == "pipeline") {
        return Err("ci: --shard slices the pipeline part: name it (`ci pipeline --shard 1/4`)".into());
    }
    if LINT_QUICK.load(std::sync::atomic::Ordering::Relaxed) && (parts.len() != 1 || parts[0] != "lint") {
        return Err("ci: --quick is the lint's: `ci lint --quick`".into());
    }
    let started = Instant::now();
    let mut took = Vec::new();
    for (name, run) in CI_PARTS.iter().filter(|(n, _)| parts.is_empty() || parts.iter().any(|a| a.as_str() == *n)) {
        let t = Instant::now();
        run().map_err(|e| format!("ci {name}: {e}"))?;
        took.push(format!("{name} {:.0?}", t.elapsed()));
    }
    eprintln!("==> ci passed in {:.0?} ({})", started.elapsed(), took.join(", "));
    Ok(())
}

fn pipeline(args: &[String]) -> Result {
    let mut cmd = prebuilt::pipeline_tool();
    cmd.args(args);
    // The commands that build the kernel (`--build-kernel`, or a missing
    // one) build it as `kernel_cargo` does, with our ntdll.dll: the same
    // kernel as the boot tests', so neither build undoes the other. (With
    // a prebuilt kernel nothing is built.)
    let first_two: Vec<&str> = args.iter().take(2).map(String::as_str).collect();
    if !prebuilt::active()
        && (matches!(first_two.first(), Some(&("polycheck" | "diff" | "polyrun"))) || first_two == ["win", "polycheck"])
    {
        cmd.env(ntdll::KERNEL_ENV, ntdll::ensure()?);
        cmd.env(win32::KERNEL_ENV, win32::ensure()?);
        cmd.env(wow64::KERNEL_ENV, wow64::ensure()?);
    }
    step("pipeline", &mut cmd)
}

/// `cargo xtask pipeline ...` exits with the tool's own status: callers
/// act on it (`diff` exits 1 when a test fails).
fn pipeline_command(args: &[String]) -> ExitCode {
    let status = prebuilt::pipeline_tool().args(args).status();
    match status {
        Ok(s) => exit_code(s.code()),
        Err(e) => {
            eprintln!("xtask: error: pipeline: {e}");
            ExitCode::FAILURE
        }
    }
}

/// A child's exit status as ours (killed by a signal: failure).
fn exit_code(code: Option<i32>) -> ExitCode {
    code.and_then(|c| u8::try_from(c).ok()).map_or(ExitCode::FAILURE, ExitCode::from)
}

fn coverage(args: &[String]) -> Result {
    step(
        "coverage",
        cargo().current_dir(root()).args(["run", "--quiet", "--package", "poly-coverage", "--"]).args(args),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boot(status: Option<i32>, timed_out: bool, output: &str) -> Boot {
        Boot { status, output: output.into(), timed_out }
    }

    #[test]
    fn fmt_chunks_take_local_packages_by_edition_within_the_limit() {
        let meta = serde_json::json!({ "packages": [
            { "name": "a", "source": null, "targets": [
                { "src_path": "/w/a/src/lib.rs", "edition": "2024" },
                { "src_path": "/w/a/build.rs", "edition": "2024" } ] },
            { "name": "b", "source": null, "targets": [ { "src_path": "/w/b/src/main.rs", "edition": "2021" } ] },
            { "name": "reg", "source": "registry+https://github.com/rust-lang/crates.io-index",
              "targets": [ { "src_path": "/r/reg/src/lib.rs", "edition": "2021" } ] },
            { "name": "c", "source": null, "targets": [ { "src_path": "/w/c/src/lib.rs", "edition": "2024" } ] }
        ]});
        let all = fmt_chunks(&meta, 10_000).unwrap();
        assert_eq!(
            all,
            [
                ("2021".to_string(), vec!["/w/b/src/main.rs".to_string()]),
                ("2024".to_string(), vec!["/w/a/build.rs".into(), "/w/a/src/lib.rs".into(), "/w/c/src/lib.rs".into()]),
            ]
        );
        // 14 + 16 characters (with the spaces) fit in 32; the third 2024 file starts a chunk.
        let small = fmt_chunks(&meta, 32).unwrap();
        let files: Vec<usize> = small.iter().map(|(_, f)| f.len()).collect();
        assert_eq!(files, [1, 2, 1]);
        let flat: Vec<&String> = small.iter().flat_map(|(_, f)| f).collect();
        assert_eq!(flat.len(), 4);
    }

    /// Only an emulator crash before any device line is retried: not a
    /// timeout, not an exit status, not a crash after devices were set up.
    #[test]
    fn retries_only_early_qemu_crashes() {
        let early = "smp: 2 of 2 CPUs online (0-1)\npci: segment 0 buses 00-ff: ECAM at 0xb0000000";
        assert!(crashed_before_devices(&boot(None, false, early)));
        assert!(!crashed_before_devices(&boot(None, true, early)));
        assert!(!crashed_before_devices(&boot(Some(33), false, early)));
        let late = format!("{early}\npci: 00:00.0 8086:29c0 class 06.00.00");
        assert!(!crashed_before_devices(&boot(None, false, &late)));

        let mut boots = 0;
        let b = retry_qemu_crash(|| {
            boots += 1;
            Ok(boot(if boots < 2 { None } else { Some(33) }, false, early))
        })
        .unwrap();
        assert_eq!((boots, b.status), (2, Some(33)));
        let mut boots = 0;
        let b = retry_qemu_crash(|| {
            boots += 1;
            Ok(boot(None, false, early))
        })
        .unwrap();
        assert_eq!((boots, b.status), (1 + QEMU_CRASH_RETRIES, None));
    }

    /// CI runs every boot test group exactly once, in some shard, and the
    /// shards are named once each.
    #[test]
    fn every_boot_group_is_in_one_ci_shard() {
        for (name, _) in BOOT_GROUPS {
            let n = CI_BOOT_SHARDS.iter().filter(|(_, g)| g.contains(name)).count();
            assert_eq!(n, 1, "boot test group {name} is in {n} CI shards");
        }
        for (shard, groups) in CI_BOOT_SHARDS {
            assert_eq!(CI_BOOT_SHARDS.iter().filter(|(s, _)| *s == shard).count(), 1, "{shard}");
            for g in groups {
                assert!(BOOT_GROUPS.iter().any(|(n, _)| n == g), "shard {shard} names no group {g}");
            }
        }
        assert!(shard_groups(TCG_SHARD).is_ok());
        let mut names: Vec<_> = BOOT_GROUPS.iter().map(|(n, _)| *n).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), BOOT_GROUPS.len(), "boot test group names repeat");
    }

    #[test]
    fn selects_boot_groups_by_name_or_prefix() {
        let names = |sel: &[&str]| -> Vec<&str> {
            let sel: Vec<String> = sel.iter().map(|s| s.to_string()).collect();
            select_boot_groups(&sel).unwrap().iter().map(|(n, _)| *n).collect()
        };
        assert_eq!(names(&["selftest"]), ["selftest-default", "selftest-2g", "selftest-polled", "selftest-max"]);
        // In BOOT_GROUPS order, whatever order they were asked for in.
        assert_eq!(names(&["shell", "selftest-max", "smp"]), ["selftest-max", "smp", "shell"]);
        // `=name` is that group and no other with the name as a prefix.
        assert_eq!(names(&["=desktop"]), ["desktop"]);
        assert_eq!(
            names(&["desktop"]),
            ["desktop", "desktop-shell", "desktop-resize", "desktop-scale", "desktop-win32", "desktop-apps"]
        );
        assert!(select_boot_groups(&["self".into()]).is_err());
        assert!(select_boot_groups(&["nope".into()]).is_err());
    }

    /// The workflow in the repository runs every part and shard
    /// (`cargo xtask lint` checks it too); a matrix that lost a shard does not.
    #[test]
    fn the_ci_workflow_runs_every_part_and_shard() {
        let text = std::fs::read_to_string(root().join(WORKFLOW)).unwrap();
        workflow_problems(&text).unwrap();
        let lost = text.replacen(",faults", "", 1);
        assert_ne!(lost, text, "the workflow lists the faults shard after another in an entry");
        assert!(workflow_problems(&lost).unwrap_err()[0].contains("the boot test matrix runs shards"));
        let no_lint = text.replace("cargo xtask ci lint", "cargo xtask lint");
        assert!(workflow_problems(&no_lint).unwrap_err()[0].contains("ci lint"));
        let lost_win = text.replacen(", win-4/4", "", 1);
        assert_ne!(lost_win, text, "the pipeline matrix lists win-4/4 after another slice");
        assert!(workflow_problems(&lost_win).unwrap_err()[0].contains("the pipeline matrix lists slices"));
    }

    #[test]
    fn pipeline_slices() {
        assert_eq!(PipelineSlice::parse("2/4"), Ok(PipelineSlice::Linux(2, 4)));
        assert_eq!(PipelineSlice::parse("win-1/4"), Ok(PipelineSlice::Windows(1, 4)));
        for bad in ["extras", "0/4", "5/4", "win-0/4", "win-", "win-2", "w-1/4", "1/", "/4"] {
            assert!(PipelineSlice::parse(bad).is_err(), "{bad}");
        }
        let all = PipelineSlice::all();
        assert_eq!(all.len(), PIPELINE_SHARDS + WIN_PIPELINE_SHARDS);
        assert!(all.iter().all(|s| PipelineSlice::parse(s).is_ok()), "{all:?}");
    }
}
