//! `poly-compositor`: Poly's Wayland compositor (ADR 0106, 0107), a native
//! Poly program on `poly-rt` (ADR 0125): this crate is its code, built for
//! the native target by `userland/native/compositor` and tested on the
//! host. Linux apps reach it as they reach any Wayland compositor: on the
//! socket path, through the Linux personality's sockets.
//!
//! It listens on `$XDG_RUNTIME_DIR/<socket>` (`wayland-0` by default) as
//! the Wayland book's "Wayland display" describes, hands every client's
//! bytes and file descriptors to `poly-wayland`'s server, and composes the
//! scene at up to 60 frames a second (each frame answers the frame
//! callbacks committed before it, and `wp_presentation` feedback with the
//! time the frame was shown).
//!
//! Two ways to run:
//!
//! - **Off-screen** (the default): into a framebuffer in memory, which
//!   goes nowhere but a PPM file (`--dump`, else
//!   `$XDG_RUNTIME_DIR/poly-compositor.ppm`): written when a line `dump`
//!   comes in on the control pipe (`$POLY_COMPOSITOR_CONTROL`, a named pipe
//!   in the runtime directory; `SIGUSR1` before ADR 0125), with the windows
//!   and the `--probe` pixels printed, and with `--dump` when the
//!   compositor ends.
//! - **`--desktop`**: on the screen, with the keyboards and pointers of
//!   `/dev/input/event*` routed to the clients (`wl_pointer`, `wl_keyboard`
//!   with an XKB keymap of the settings' or `--keymap`'s layout), a
//!   software cursor, and Poly's shell (`poly-shell`, `desk.rs`): the ridge
//!   along the top, the launcher in the middle (closed at the start unless
//!   `--launcher` asks for it, shown again when the last window closes;
//!   typing on the empty desktop opens it with the letters typed; the
//!   Windows key or Ctrl+Space toggles it; Enter starts the app chosen
//!   with `WAYLAND_DISPLAY` set), window management (the frame's buttons,
//!   snapping, Alt+Tab, Super+arrows, Alt+F4), notifications through a
//!   session bus at `$XDG_RUNTIME_DIR/bus`, the settings window, kept in
//!   `--settings` (default `$XDG_CONFIG_HOME/poly/shell.conf`), the
//!   wallpaper, new windows centred. The control pipe still asks for the
//!   picture.
//! - **`--kms`**: on the screen without the shell (what the boot tests of
//!   the protocols use).
//!
//! On the screen means DRM/KMS when `/dev/dri/card0` (`--drm`) has a
//! connected output (ADR 0116): two dumb buffers flipped at vblank, frames
//! paced by the flips' completion (real vsync), dma-buf client buffers
//! taken (`zwp_linux_dmabuf_v1`), the scale from the screen's physical
//! size unless `--scale` or `POLY_DISPLAY_SCALE` (the kernel's
//! `poly.display.scale=`) says otherwise. Without DRM (or with
//! `--no-kms`) `--desktop` falls back to `/dev/fb0` (`--fb`, ADR 0107).
//!
//! - **`--xwayland`** (or `--xwayland-lazy`): an X display for X11 apps
//!   through the unmodified Xwayland, started with the compositor (or
//!   with the first X client), with Poly's X window manager; launched apps
//!   get `DISPLAY` (ADR 0118, `xwayland.rs`).
//! - Windows apps' top-level windows come over the desktop link from the
//!   NT personality's win32k (ADR 0128, `win32.rs`: its records as framed
//!   scene windows; the `/dev/win32k` device and its place in the poll
//!   loop come with the first Phase 7 slice).
//!
//! ```text
//! poly-compositor [--socket NAME] [--size WxH] [--scale N|PERCENT|auto] [--dump FILE] [--stats]
//!                 [--probe X,Y]... [--desktop [--fb PATH] [--keymap NAME] [--settings FILE] [--launcher]]
//!                 [--kms] [--drm PATH] [--no-kms] [--xwayland | --xwayland-lazy]
//!                 [--exec PROGRAM [ARGS...]]
//! ```
//!
//! `--exec` starts a client once the socket is up (with `WAYLAND_DISPLAY`,
//! `XDG_RUNTIME_DIR` and `POLY_COMPOSITOR_DUMP`, the dump's path, set) and
//! ends the compositor when it ends, with its exit status: how the boot
//! test runs it as Poly's first process, the client asking for a dump
//! on the control pipe while its window is up. Without `XDG_RUNTIME_DIR`
//! it uses `/run/user/<uid>`, made if missing.
//!
//! I/O is blocking and driven by `poll`: one receive per readable client,
//! a send of what the server queued. A client that stops reading could
//! stall it; non-blocking sends come with real workloads. Children (the
//! client to run, launched apps, Xwayland) are watched through their
//! process handles, polled with the rest (`os.rs`).

#![no_std]

#[macro_use]
extern crate alloc;
#[macro_use]
extern crate poly_rt;
#[cfg(test)]
extern crate std;

pub mod clipboard;
mod desk;
mod desktop;
mod desktop_job;
mod evdev;
mod fbdev;
pub mod io;
mod kms;
mod launch_timer;
pub mod macos;
mod mixer;
pub mod os;
mod session;
mod status;
pub mod win32;
mod xwayland;

/// What every module of the crate uses from `alloc`, which `std`'s
/// prelude would have given.
mod prelude {
    pub use alloc::boxed::Box;
    pub use alloc::string::{String, ToString};
    pub use alloc::vec::Vec;
}

use crate::prelude::*;
use alloc::collections::BTreeMap;
use poly_rt::fs;
use poly_rt::net::{UnixListener, UnixStream};
use poly_wayland::compose::{Framebuffer, MemoryFramebuffer, Rect, Scale};
use poly_wayland::launch;
use poly_wayland::seat::InputSource;
use poly_wayland::server::{ClientId, Config, FrameTime, OutputConfig, Server, present_flags};
use poly_wayland::wire::Fd;

/// The shortest time between two frames: 60 Hz.
const FRAME_NS: u64 = 1_000_000_000 / 60;

/// How long after a display change (ADR 0145) the screen follows it: a
/// window dragged to another size sends a change at every step, and the
/// screen takes the size it has when this has passed (then the next one
/// the same way), instead of every step.
const RESIZE_SETTLE_MS: u64 = 100;

#[derive(Debug)]
struct Options {
    socket: String,
    width: u32,
    height: u32,
    /// `None`: automatic (from the screen, or `POLY_DISPLAY_SCALE`).
    scale: Option<Scale>,
    dump: Option<String>,
    probes: Vec<(u32, u32)>,
    desktop: bool,
    fb: String,
    /// `--keymap` as given (it wins over the settings).
    keymap: Option<String>,
    settings: Option<String>,
    /// `--launcher`: the desktop starts with the launcher open (it is
    /// closed after a normal boot).
    launcher: bool,
    /// On the screen without the shell.
    kms: bool,
    drm: String,
    no_kms: bool,
    /// Print compose/present/damage summaries every few seconds.
    stats: bool,
    /// Windows apps live in output pixels at the scale's DPI (ADR 0219).
    windows_hidpi: bool,
    xwayland: Option<xwayland::Start>,
    exec: Vec<String>,
    /// `--app-user PROGRAM`: the apps of the system's desktop files start
    /// through PROGRAM, which runs them as the desktop's user (ADR 0218).
    app_user: Option<String>,
}

const USAGE: &str = "usage: poly-compositor [--socket NAME] [--size WxH] [--scale N|PERCENT|auto] [--dump FILE] [--stats] [--windows-hidpi] [--probe X,Y]... [--desktop [--fb PATH] [--keymap NAME] [--settings FILE] [--launcher]] [--kms] [--drm PATH] [--no-kms] [--xwayland | --xwayland-lazy] [--app-user PROGRAM] [--exec PROGRAM [ARGS...]]";

/// A scale given as `auto`, a factor (`2`, `1.5`) or a percentage (`150`,
/// `150%`; [`Scale::parse`]).
fn parse_scale(v: &str) -> Result<Option<Scale>, String> {
    if v == "auto" {
        return Ok(None);
    }
    Scale::parse(v).map(Some).ok_or(format!("bad scale {v}"))
}

fn pair(s: &str, sep: char) -> Option<(u32, u32)> {
    let (a, b) = s.split_once(sep)?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut o = Options {
        socket: "wayland-0".into(),
        width: 1024,
        height: 768,
        scale: None,
        dump: None,
        probes: Vec::new(),
        desktop: false,
        fb: "/dev/fb0".into(),
        keymap: None,
        settings: None,
        launcher: false,
        kms: false,
        drm: "/dev/dri/card0".into(),
        no_kms: false,
        stats: false,
        windows_hidpi: false,
        xwayland: None,
        exec: Vec::new(),
        app_user: None,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("{a} needs a value\n{USAGE}"));
        match a.as_str() {
            "--socket" => o.socket = value()?,
            "--size" => {
                let v = value()?;
                (o.width, o.height) = pair(&v, 'x').filter(|(w, h)| *w > 0 && *h > 0).ok_or(format!("bad size {v}"))?;
            }
            "--scale" => o.scale = parse_scale(&value()?)?,
            "--kms" => o.kms = true,
            "--drm" => o.drm = value()?,
            "--no-kms" => o.no_kms = true,
            "--stats" => o.stats = true,
            "--windows-hidpi" => o.windows_hidpi = true,
            "--dump" => o.dump = Some(value()?),
            "--probe" => {
                let v = value()?;
                o.probes.push(pair(&v, ',').ok_or(format!("bad probe {v}"))?);
            }
            "--desktop" => o.desktop = true,
            "--fb" => o.fb = value()?,
            "--keymap" => {
                let v = value()?;
                poly_input::layout::by_name(&v).ok_or(format!("no keyboard layout {v} (us, de-ch, de)"))?;
                o.keymap = Some(v);
            }
            "--settings" => o.settings = Some(value()?),
            "--launcher" => o.launcher = true,
            "--xwayland" => o.xwayland = Some(xwayland::Start::Now),
            "--xwayland-lazy" => o.xwayland = Some(xwayland::Start::Lazy),
            "--app-user" => o.app_user = Some(value()?),
            "--exec" => {
                o.exec = it.by_ref().cloned().collect();
                if o.exec.is_empty() {
                    return Err(format!("--exec needs a program\n{USAGE}"));
                }
            }
            "--help" | "-h" => return Err(USAGE.into()),
            _ => return Err(format!("unknown argument {a}\n{USAGE}")),
        }
    }
    Ok(o)
}

/// `$XDG_RUNTIME_DIR`, or `/run/user/<uid>` made with mode 0700.
fn runtime_dir() -> Result<String, String> {
    if let Some(dir) = poly_rt::env::var("XDG_RUNTIME_DIR") {
        return Ok(dir.into());
    }
    let dir = format!("/run/user/{}", os::getuid());
    fs::create_dir_all(&dir).map_err(|e| format!("{dir}: {e}"))?;
    let _ = fs::set_mode(&dir, 0o700);
    Ok(dir)
}

/// A connected client: its socket and what is still to be sent.
#[derive(Debug)]
struct Connection {
    stream: UnixStream,
    out: Vec<u8>,
    out_fds: Vec<Fd>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        for fd in self.out_fds.drain(..) {
            os::close(fd.0);
        }
    }
}

/// Send what is queued; false if the connection is broken.
fn flush(conn: &mut Connection) -> bool {
    while !conn.out.is_empty() {
        match os::send(conn.stream.handle() as os::RawFd, &conn.out, &conn.out_fds) {
            Ok(n) => {
                conn.out.drain(..n);
                let sent = conn.out_fds.len().min(os::MAX_FDS);
                for fd in conn.out_fds.drain(..sent) {
                    os::close(fd.0);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
    true
}

/// Where frames go: memory or the screen (KMS, or fbdev).
#[derive(Debug)]
enum Screen {
    Memory(MemoryFramebuffer),
    Fb(fbdev::FbFramebuffer),
    Kms(Box<kms::Kms<kms::CardFile>>),
}

impl Screen {
    fn fb(&mut self) -> &mut dyn Framebuffer {
        match self {
            Screen::Memory(m) => m,
            Screen::Fb(f) => f,
            Screen::Kms(k) => &mut **k,
        }
    }

    /// Run `f` on what is shown (for KMS the front buffer; the others are
    /// drawn in place).
    fn shown<R>(&mut self, f: impl FnOnce(&mut dyn Framebuffer) -> R) -> R {
        match self {
            Screen::Kms(k) => f(&mut k.front_view()),
            other => f(other.fb()),
        }
    }

    fn kms(&mut self) -> Option<&mut kms::Kms<kms::CardFile>> {
        match self {
            Screen::Kms(k) => Some(k),
            _ => None,
        }
    }
}

/// How many flips completed and at what rate (the boot test reads it).
fn log_flips(k: &kms::Kms<kms::CardFile>) {
    let span = k.first_flip_ns.map_or(0, |first| k.last_flip_ns - first);
    let rate = (k.flips.saturating_sub(1) * 1_000_000_000_000).checked_div(span).unwrap_or(0);
    println!(
        "poly-compositor: {} flips in {} ms ({}.{:03} per second)",
        k.flips,
        span / 1_000_000,
        rate / 1000,
        rate % 1000
    );
}

/// A framebuffer that measures the part of a frame spent presenting it.
/// Only used when `--stats` is set.
struct TimedFramebuffer<'a> {
    inner: &'a mut dyn Framebuffer,
    present_ns: &'a mut u64,
}

impl Framebuffer for TimedFramebuffer<'_> {
    fn width(&self) -> u32 {
        self.inner.width()
    }

    fn height(&self) -> u32 {
        self.inner.height()
    }

    fn row_mut(&mut self, y: u32) -> &mut [u32] {
        self.inner.row_mut(y)
    }

    fn present(&mut self, damage: &[Rect]) {
        let start = os::monotonic_ns();
        self.inner.present(damage);
        *self.present_ns = self.present_ns.saturating_add(os::monotonic_ns().saturating_sub(start));
    }
}

/// Low-overhead frame timings, reported in three-second windows.
#[derive(Default)]
struct FrameStats {
    started_ns: u64,
    frames: u64,
    compose_ns: u64,
    compose_max_ns: u64,
    present_ns: u64,
    present_max_ns: u64,
    damaged_pixels: u64,
    copied_bytes: u64,
    copied_max_bytes: u64,
    /// Time spent taking clients' pixels into the scene: Wayland commits (their buffer copies)
    /// and the desktop link's records (ADR 0224).
    take_ns: u64,
    /// A key press waiting for the next drawn frame (when it was read), and the times from key
    /// presses to the frames that followed them: what a typist waits for a glyph (ADR 0224).
    key_at: Option<u64>,
    keys: u64,
    key_ns: u64,
    key_max_ns: u64,
}

impl FrameStats {
    fn frame(
        &mut self,
        now_ns: u64,
        compose_ns: u64,
        present_ns: u64,
        damaged_pixels: u64,
        copied_bytes: u64,
        output_pixels: u64,
    ) {
        if self.started_ns == 0 {
            self.started_ns = now_ns;
        }
        self.frames += 1;
        if damaged_pixels > 0
            && let Some(at) = self.key_at.take()
        {
            let ns = now_ns.saturating_sub(at);
            self.keys += 1;
            self.key_ns = self.key_ns.saturating_add(ns);
            self.key_max_ns = self.key_max_ns.max(ns);
        }
        self.compose_ns = self.compose_ns.saturating_add(compose_ns);
        self.compose_max_ns = self.compose_max_ns.max(compose_ns);
        self.present_ns = self.present_ns.saturating_add(present_ns);
        self.present_max_ns = self.present_max_ns.max(present_ns);
        self.damaged_pixels = self.damaged_pixels.saturating_add(damaged_pixels);
        self.copied_bytes = self.copied_bytes.saturating_add(copied_bytes);
        self.copied_max_bytes = self.copied_max_bytes.max(copied_bytes);

        let elapsed_ns = now_ns.saturating_sub(self.started_ns);
        if elapsed_ns < 3_000_000_000 {
            return;
        }
        let frames = self.frames.max(1);
        let fps_milli = frames.saturating_mul(1_000_000_000_000) / elapsed_ns.max(1);
        let compose_avg_us = self.compose_ns / frames / 1_000;
        let present_avg_us = self.present_ns / frames / 1_000;
        let damage_avg = self.damaged_pixels / frames;
        let damage_avg_bytes = damage_avg.saturating_mul(core::mem::size_of::<u32>() as u64);
        let copied_avg_bytes = self.copied_bytes / frames;
        let take_avg_us = self.take_ns / frames / 1_000;
        let key_avg_us = self.key_ns.checked_div(self.keys).unwrap_or(0) / 1_000;
        let damage_pct_milli =
            self.damaged_pixels.saturating_mul(100_000) / frames.saturating_mul(output_pixels.max(1));
        println!(
            "poly-compositor: stats frames={frames} window_ms={} fps={}.{:03} compose_avg_ms={}.{:03} compose_max_ms={}.{:03} present_avg_ms={}.{:03} present_max_ms={}.{:03} copy_avg_bytes={copied_avg_bytes} copy_max_bytes={} damage_avg={damage_avg}px damage_avg_bytes={damage_avg_bytes} ({}.{:03}%) take_avg_ms={}.{:03} take_window_ms={} keys={} key_to_frame_avg_ms={}.{:03} key_to_frame_max_ms={}",
            elapsed_ns / 1_000_000,
            fps_milli / 1_000,
            fps_milli % 1_000,
            compose_avg_us / 1_000,
            compose_avg_us % 1_000,
            self.compose_max_ns / 1_000_000,
            (self.compose_max_ns / 1_000) % 1_000,
            present_avg_us / 1_000,
            present_avg_us % 1_000,
            self.present_max_ns / 1_000_000,
            (self.present_max_ns / 1_000) % 1_000,
            self.copied_max_bytes,
            damage_pct_milli / 1_000,
            damage_pct_milli % 1_000,
            take_avg_us / 1_000,
            take_avg_us % 1_000,
            self.take_ns / 1_000_000,
            self.keys,
            key_avg_us / 1_000,
            key_avg_us % 1_000,
            self.key_max_ns / 1_000_000,
        );
        *self = FrameStats { started_ns: now_ns, key_at: self.key_at, ..FrameStats::default() };
    }
}

/// The union area of the non-empty physical damage rectangles.
fn damaged_area(rects: &[Rect]) -> u64 {
    const MAX_RECTS: usize = 32;
    if rects.len() > MAX_RECTS {
        return rects
            .iter()
            .fold(0u64, |area, r| area.saturating_add((r.width.max(0) as u64) * (r.height.max(0) as u64)));
    }
    let mut ys = [0i32; MAX_RECTS * 2];
    let mut y_count = 0;
    for r in rects.iter().filter(|r| !r.is_empty()) {
        ys[y_count] = r.y;
        ys[y_count + 1] = r.bottom();
        y_count += 2;
    }
    ys[..y_count].sort_unstable();
    let mut unique_y_count = 0;
    for i in 0..y_count {
        if unique_y_count == 0 || ys[i] != ys[unique_y_count - 1] {
            ys[unique_y_count] = ys[i];
            unique_y_count += 1;
        }
    }

    let mut intervals = [(0i32, 0i32); MAX_RECTS];
    let mut area = 0u64;
    for band in ys[..unique_y_count].windows(2) {
        let (top, bottom) = (band[0], band[1]);
        if bottom <= top {
            continue;
        }
        let mut interval_count = 0;
        for r in rects.iter().filter(|r| !r.is_empty() && r.y < bottom && r.bottom() > top) {
            intervals[interval_count] = (r.x, r.right());
            interval_count += 1;
        }
        intervals[..interval_count].sort_unstable_by_key(|range| range.0);
        let mut merged: Option<(i32, i32)> = None;
        let mut row_width = 0u64;
        for &(left, right) in &intervals[..interval_count] {
            match merged {
                Some((lo, hi)) if left <= hi => merged = Some((lo, hi.max(right))),
                Some((lo, hi)) => {
                    row_width = row_width.saturating_add((i64::from(hi) - i64::from(lo)).max(0) as u64);
                    merged = Some((left, right));
                }
                None => merged = Some((left, right)),
            }
        }
        if let Some((lo, hi)) = merged {
            row_width = row_width.saturating_add((i64::from(hi) - i64::from(lo)).max(0) as u64);
        }
        let span_y = (i64::from(bottom) - i64::from(top)).max(0) as u64;
        area = area.saturating_add(row_width.saturating_mul(span_y));
    }
    area
}

/// Take the screen through KMS, if the card has an output.
fn open_kms(path: &str) -> Result<kms::Kms<kms::CardFile>, String> {
    let card = kms::CardFile::open(path).map_err(|e| format!("{path}: {e}"))?;
    kms::Kms::open(card).map_err(|e| format!("{path}: {e}"))
}

/// The scale: asked for, else `POLY_DISPLAY_SCALE`, else from the screen
/// (KMS) or 1.
fn choose_scale(asked: Option<Scale>, screen: &Screen) -> Scale {
    if let Some(s) = asked {
        return s;
    }
    if let Some(s) = poly_rt::env::var("POLY_DISPLAY_SCALE").and_then(|v| parse_scale(v).ok().flatten()) {
        return s;
    }
    match screen {
        Screen::Kms(k) => {
            let o = k.output();
            Scale::from_int(kms::auto_scale(o.size().0, o.mm.0))
        }
        _ => Scale::ONE,
    }
}

/// The screen got another size (KMS followed the display, ADR 0145): the
/// server advertises it (`wl_output` mode and geometry) and lays its windows
/// out again, and the shell lays out for the new logical size (the ridge,
/// the launcher, the wallpaper) with everything drawn again.
fn screen_resized(server: &mut Server, shell: Option<&mut poly_shell::Shell>, out: &kms::Output) {
    let (width, height) = out.size();
    let config = OutputConfig {
        width,
        height,
        refresh_mhz: out.refresh_mhz(),
        physical_mm: (out.mm.0 as i32, out.mm.1 as i32),
        ..server.output().clone()
    };
    server.set_output(config);
    let (lw, lh) = server.scene().logical_size();
    if let Some(shell) = shell {
        shell.resize(lw, lh);
    }
    server.scene_mut().damage_all();
}

/// The picture as a binary PPM (netpbm's `P6`).
fn ppm(fb: &mut dyn Framebuffer) -> Vec<u8> {
    let (w, h) = (fb.width(), fb.height());
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    for y in 0..h {
        for p in &fb.row_mut(y)[..w as usize] {
            out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
        }
    }
    out
}

/// Write the picture as a PPM: to a temporary file renamed into place, so
/// a reader never sees half of it.
fn write_dump(fb: &mut dyn Framebuffer, path: &str) {
    let tmp = format!("{path}.tmp");
    let (w, h) = (fb.width(), fb.height());
    match fs::write(&tmp, &ppm(fb)).and_then(|()| fs::rename(&tmp, path)) {
        Ok(()) => println!("poly-compositor: wrote {path} ({w}x{h})"),
        Err(e) => eprintln!("poly-compositor: {path}: {e}"),
    }
}

/// Describe the windows and the probed pixels, write the picture: what a
/// `dump` request asks for (after the caller drew what changed).
fn report(server: &Server, fb: &mut dyn Framebuffer, probes: &[(u32, u32)], path: &str) {
    for w in server.scene().windows() {
        let (x, y) = w.position();
        let (cw, ch) = w.content().logical_size();
        println!("poly-compositor: window {:?} at {x},{y} size {cw}x{ch}", w.title());
    }
    for &(x, y) in probes {
        if x < fb.width() && y < fb.height() {
            let p = fb.row_mut(y)[x as usize] & 0x00ff_ffff;
            println!("poly-compositor: pixel {x},{y} = #{p:06x}");
        } else {
            println!("poly-compositor: pixel {x},{y} is outside {}x{}", fb.width(), fb.height());
        }
    }
    write_dump(fb, path);
}

/// The compositor's `main`: its arguments from the command line; returns
/// the exit status (the `--exec` client's, or 1 on an error).
pub fn main() -> i32 {
    let args: Vec<String> = poly_rt::env::args_str().skip(1).map(String::from).collect();
    match run(&args) {
        Ok(code) => i32::from(code),
        Err(e) => {
            eprintln!("poly-compositor: {e}");
            1
        }
    }
}

/// The environment a client gets: ours, with the display's variables, the
/// session bus's address (ADR 0117), `DISPLAY=...` for the X display
/// (ADR 0118), if there are, and the control pipe.
fn client_env(socket: &str, dir: &str, dump: &str, bus: Option<&str>, display: Option<String>) -> Vec<String> {
    let ours = [
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "POLY_MACOS_WS",
        "POLY_COMPOSITOR_DUMP",
        "POLY_COMPOSITOR_CONTROL",
        "DBUS_SESSION_BUS_ADDRESS",
    ];
    let mut env: Vec<String> = poly_rt::env::vars_str()
        .filter(|(k, _)| !ours.contains(k) && (*k != "DISPLAY" || display.is_none()))
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    env.extend(display);
    env.push(format!("WAYLAND_DISPLAY={socket}"));
    env.push(format!("XDG_RUNTIME_DIR={dir}"));
    env.push(format!("POLY_MACOS_WS={}", fs::join(dir, poly_appkit::window_server::DEFAULT_SOCKET_NAME)));
    // Where a `dump` request puts the picture, and where to ask, for a
    // client that checks it.
    env.push(format!("POLY_COMPOSITOR_DUMP={dump}"));
    env.push(format!("POLY_COMPOSITOR_CONTROL={}", control_path(dir)));
    if let Some(addr) = bus {
        env.push(format!("DBUS_SESSION_BUS_ADDRESS={addr}"));
    }
    env
}

/// Friendly message displayed when launching an Apple Silicon (`arm64`-only)
/// macOS app on x86_64 Poly without an `x86_64` slice or arm64 translator runtime.
const ARM64_ONLY_MAC_MSG: &str = "ARM64-only macOS app; x86_64 or Universal binary required on x86_64 Poly";

/// Returns `true` if `bytes` is a thin `arm64` Mach-O or a Fat/Universal Mach-O
/// containing `arm64` without an `x86_64` slice.
pub(crate) fn is_arm64_only_macho(bytes: &[u8]) -> bool {
    const CPU_X86_64: u32 = 0x0100_0007;
    const CPU_ARM64: u32 = 0x0100_000C;
    if bytes.len() < 8 {
        return false;
    }
    let magic = [bytes[0], bytes[1], bytes[2], bytes[3]];
    if magic == [0xCF, 0xFA, 0xED, 0xFE] {
        return u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) == CPU_ARM64;
    }
    if magic == [0xFE, 0xED, 0xFA, 0xCF] {
        return u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) == CPU_ARM64;
    }
    let entry_size = if magic == [0xCA, 0xFE, 0xBA, 0xBE] {
        20usize
    } else if magic == [0xCA, 0xFE, 0xBA, 0xBF] {
        32usize
    } else {
        return false;
    };
    let nfat = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if nfat == 0 || nfat > 32 {
        return false;
    }
    let mut has_x86_64 = false;
    let mut has_arm64 = false;
    for i in 0..nfat {
        let off = 8 + i * entry_size;
        if off + 4 > bytes.len() {
            break;
        }
        let cpu = u32::from_be_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
        if cpu == CPU_X86_64 {
            has_x86_64 = true;
        } else if cpu == CPU_ARM64 {
            has_arm64 = true;
        }
    }
    has_arm64 && !has_x86_64
}

fn check_arm64_only_mac_app(program: &str) -> bool {
    // If an arm64 translator runtime is installed on this disk, let the kernel handle it.
    if fs::exists("/bin/poly-a64-runtime") || fs::exists("/usr/libexec/poly-a64-runtime") {
        return false;
    }
    let Ok(mut f) = fs::File::open(program) else { return false };
    let mut head = [0u8; 512];
    let mut got = 0usize;
    while got < head.len() {
        match poly_rt::io::Read::read(&mut f, &mut head[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(poly_rt::Error::Interrupted) => {}
            Err(_) => break,
        }
    }
    is_arm64_only_macho(&head[..got])
}

/// Start `app` as the launcher does, whoever chose it (the launcher, a
/// shortcut, Files' Applications folder): the shell's own parts open in the
/// shell, a program is spawned with its launch's token in its environment
/// (xdg-activation-v1; startup-notification's name too), and the pointer is
/// busy until it has a window (ADR 0167).
fn start_app(d: &mut desk::Desktop, server: &mut Server, env: &[String], app: &poly_shell::App) {
    if d.open_internal(app, server) {
        return;
    }
    if let Some(program) = app.argv.first()
        && check_arm64_only_mac_app(program)
    {
        eprintln!("poly-compositor: {}: {ARM64_ONLY_MAC_MSG}", app.name);
        let _ = d.shell.notify(poly_dbus::notifications::Notify {
            app_name: String::from("Poly Launcher"),
            replaces_id: 0,
            app_icon: String::new(),
            summary: format!("Cannot open {}", app.name),
            body: String::from(ARM64_ONLY_MAC_MSG),
            actions: Vec::new(),
            urgency: poly_dbus::notifications::Urgency::Normal,
            category: None,
            transient: false,
            resident: false,
            expire_timeout: 8000,
        });
        return;
    }
    let (launch, token) = server.begin_launch(&app.name);
    let mut app_env = env.to_vec();
    app_env.retain(|v| !v.starts_with("XDG_ACTIVATION_TOKEN=") && !v.starts_with("DESKTOP_STARTUP_ID="));
    app_env.push(format!("XDG_ACTIVATION_TOKEN={token}"));
    app_env.push(format!("DESKTOP_STARTUP_ID={token}"));
    // An app of the system runs as the desktop's user (ADR 0218).
    let argv = match &d.app_user {
        Some(wrapper) if desktop::runs_as_user(app) => poly_shell::apps::through(wrapper, &app.argv),
        _ => app.argv.clone(),
    };
    match os::spawn(&argv, &app_env) {
        Ok(pid) => {
            let at = d.now_ms();
            println!("poly-compositor: launched {} (pid {pid}) at {at} ms", app.name);
            d.launches.started(pid, &app.name, at);
            server.launch_pid(launch, pid);
            d.children.push((pid, app.name.clone()));
        }
        Err(e) => {
            eprintln!("poly-compositor: {}: {e}", app.argv[0]);
            server.cancel_launch(launch);
        }
    }
}

/// The control pipe in the runtime directory `dir`.
fn control_path(dir: &str) -> String {
    fs::join(dir, "poly-compositor.ctl")
}

fn run(args: &[String]) -> Result<u8, String> {
    let o = parse_args(args)?;
    let dir = runtime_dir()?;
    let path = fs::join(&dir, &o.socket);
    let _ = fs::remove_file(&path);
    let mut listener = Some(UnixListener::bind(&path).map_err(|e| format!("{path}: {e}"))?);
    let dump_path = o.dump.clone().unwrap_or_else(|| fs::join(&dir, "poly-compositor.ppm"));
    // Requests for a picture (what SIGUSR1 was on Linux). Temporarily closed
    // while a foreign desktop owns the display so `poly-installer` opens its
    // own Wayland window directly inside that desktop instead of handing off to
    // the paused `poly-compositor` FIFO.
    let mut control = Some(os::Control::open(&control_path(&dir)).map_err(|e| format!("the control pipe: {e}"))?);

    // The screen: KMS if the card has an output, else fbdev for the
    // desktop (ADR 0116).
    let on_screen = o.desktop || o.kms;
    let mut screen = if on_screen && !o.no_kms {
        match open_kms(&o.drm) {
            Ok(k) => Screen::Kms(Box::new(k)),
            Err(e) if o.desktop => {
                println!("poly-compositor: no KMS ({e}): the desktop goes through {}", o.fb);
                Screen::Fb(fbdev::FbFramebuffer::open(&o.fb).map_err(|e| format!("{}: {e}", o.fb))?)
            }
            Err(e) => return Err(e),
        }
    } else if o.desktop {
        Screen::Fb(fbdev::FbFramebuffer::open(&o.fb).map_err(|e| format!("{}: {e}", o.fb))?)
    } else {
        Screen::Memory(MemoryFramebuffer::new(o.width, o.height))
    };
    let (mut width, mut height) = (screen.fb().width(), screen.fb().height());
    let scale = choose_scale(o.scale, &screen);
    let mut host = os::UnixHost::default();
    let keymap = host.keymap.clone();
    let mut output = OutputConfig { width, height, scale, ..OutputConfig::default() };
    if let Some(k) = screen.kms() {
        let out = k.output().clone();
        output.refresh_mhz = out.refresh_mhz();
        output.physical_mm = (out.mm.0 as i32, out.mm.1 as i32);
        // Clients may share dma-bufs made on the render node.
        host.dmabuf_device = os::device_number("/dev/dri/renderD128").or_else(|| os::device_number(&o.drm));
        let r = output.refresh_mhz;
        println!(
            "poly-compositor: KMS on {}: connector {}, CRTC {}, {width}x{height} at {}.{:03} Hz, {}x{} mm, scale {scale}{}",
            o.drm,
            out.connector,
            out.crtc,
            r / 1000,
            r % 1000,
            out.mm.0,
            out.mm.1,
            if host.dmabuf_device.is_some() { ", dma-bufs taken" } else { "" }
        );
    }
    let mut server = Server::new(Config { output, ..Config::default() }, Box::new(host));
    // The pointer's pictures from the cursor theme's files (ADR 0252).
    server.scene_mut().set_cursor_theme(desktop::cursor_theme());
    // The busy pointer ends when a window of the launched app (or of a
    // process it started) shows (ADR 0167).
    server.set_pid_parent(os::parent_pid);
    // Or when the processes of a launch that Files started are gone (ADR 0234).
    server.set_pid_alive(os::alive);
    println!("poly-compositor: listening on {path} ({width}x{height}, scale {scale})");

    let mut desk = if o.desktop {
        let display = if matches!(screen, Screen::Kms(_)) { format!("{} (KMS)", o.drm) } else { o.fb.clone() };
        let opts = desk::Options {
            dir: &dir,
            fb_name: &display,
            keymap: o.keymap.as_deref(),
            scale: o.scale,
            settings: o.settings.clone(),
            launcher: o.launcher,
        };
        let mut d = desk::Desktop::new(&opts, &mut server, keymap, desktop::shell_fonts());
        d.app_user = o.app_user.clone();
        Some(d)
    } else {
        None
    };
    let bus_address = desk.as_ref().and_then(|d| d.bus.as_ref()).map(session::SessionBus::address);

    let mut xw = match o.xwayland {
        Some(start) => Some(xwayland::Xwayland::new(start)?),
        None => None,
    };
    // Windows apps' top-level windows through win32k's desktop link (ADR 0131).
    let mut winlink = if o.desktop { win32::Link::open(server.scene(), o.windows_hidpi) } else { None };
    // macOS apps' windows over the Window Server bridge socket (ADR 0265).
    let mut maclink = if o.desktop { macos::MacOsLink::bind(&dir) } else { None };
    let mut clip_bridge = clipboard::ClipboardBridge::new();
    let mut env = client_env(&o.socket, &dir, &dump_path, bus_address.as_deref(), xw.as_ref().map(|x| x.display_env()));
    // Poly's own apps follow the desktop's theme and keyboard layout from
    // the settings file (ADR 0134).
    if let Some(path) = desk.as_ref().and_then(desk::Desktop::settings_file) {
        env.retain(|v| !v.starts_with("POLY_SHELL_SETTINGS="));
        env.push(format!("POLY_SHELL_SETTINGS={path}"));
    }
    // Children that end wake the loop (their process handles are polled),
    // which reaps them at once.
    let child = if o.exec.is_empty() {
        None
    } else {
        let pid = os::spawn(&o.exec, &env).map_err(|e| format!("{}: {e}", o.exec[0]))?;
        println!("poly-compositor: started {} (pid {pid})", o.exec[0]);
        Some(pid)
    };

    let mut conns: BTreeMap<ClientId, Connection> = BTreeMap::new();
    if let Some(x) = &mut xw
        && x.wants_start()
    {
        let (id, stream) = x.start(&mut server, &env)?;
        conns.insert(id, Connection { stream, out: Vec::new(), out_fds: Vec::new() });
    }
    let mut next_frame = 0u64;
    // When the screen follows a display change (ADR 0145), if one is waiting.
    let mut resize_due: Option<u64> = None;
    let mut stats = FrameStats::default();
    let mut buf = vec![0u8; 4096];
    loop {
        // What to wait for, and how long.
        let mut fds = vec![os::PollFd::readable(listener.as_ref().map_or(-1, |l| l.handle() as os::RawFd))];
        let ids: Vec<ClientId> = conns.keys().copied().collect();
        fds.extend(ids.iter().map(|id| os::PollFd::readable(conns[id].stream.handle() as os::RawFd)));
        let input_at = fds.len();
        if let Some(d) = &desk {
            fds.extend(d.input.devices.iter().map(|dev| os::PollFd::readable(dev.fd)));
        }
        // The session bus and the mixer (ADR 0117).
        let desk_at = fds.len();
        if let Some(d) = &desk {
            fds.extend(d.poll_fds());
        }
        let desk_end = fds.len();
        // A child ended (launched apps, Xwayland, the client to run), a
        // request for a picture.
        fds.extend(os::child_poll_fds());
        let control_at = control.as_ref().map(|c| {
            let at = fds.len();
            fds.push(os::PollFd::readable(c.fd()));
            at
        });
        // The card's events: flips and display changes.
        let card_fd = screen.kms().and_then(|k| k.fd());
        let card_at = fds.len();
        if let Some(fd) = card_fd {
            fds.push(os::PollFd::readable(fd));
        }
        let flip_pending = screen.kms().is_some_and(|k| k.is_pending());
        // Xwayland's, then the link to Windows apps, then macOS apps, then async clipboard pipes.
        let x_fds = add_fds(&mut fds, xw.iter().flat_map(|x| x.poll_fds()));
        let win_fds = add_fds(&mut fds, winlink.iter().map(|l| os::PollFd::readable(l.fd())));
        let mac_fds = add_fds(&mut fds, maclink.iter().flat_map(|m| m.poll_fds()));
        let clip_fds = add_fds(&mut fds, clip_bridge.poll_fds());
        let now = os::monotonic_ns();
        let mut timeout = if server.wants_frame() && !flip_pending {
            (next_frame.saturating_sub(now) / 1_000_000) as i32
        } else if flip_pending && card_fd.is_none() {
            1
        } else if let Some(d) = &desk {
            // The clock and the status, toasts that expire, apps that ended.
            d.timeout_ms()
        } else {
            -1
        };
        // The busy pointer's spinner turns, and a launch may time out.
        if let Some(ms) = server.launch_wait_ms() {
            let ms = ms.min(i32::MAX as u64) as i32;
            timeout = if timeout < 0 { ms } else { timeout.min(ms) };
        }
        // A display change to follow wakes the loop when it has settled.
        let timeout = match resize_due {
            Some(due) => {
                let wait = due.saturating_sub(now / 1_000_000).min(i32::MAX as u64) as i32;
                if timeout < 0 { wait } else { timeout.min(wait) }
            }
            None => timeout,
        };
        os::poll(&mut fds, timeout).map_err(|e| format!("poll: {e}"))?;
        server.launch_clock(os::monotonic_ns() / 1_000_000);
        // What ended is reaped below (the desktop's apps in `sync`,
        // Xwayland in `reap`, the client to run at the end).
        let mut dump = false;
        // Apps a program asked to have started (`open <id>`, ADR 0175), and
        // package files to open the installer for (`install <path>`, ADR 0173).
        let mut asked: Vec<String> = Vec::new();
        let mut to_install: Vec<String> = Vec::new();
        let mut to_uninstall: Vec<String> = Vec::new();
        let mut rescan = false;
        if let (Some(at), Some(ctl)) = (control_at, control.as_ref())
            && fds[at].revents != 0
        {
            for line in ctl.take_lines() {
                if line.trim() == "dump" {
                    dump = true;
                } else if let Some(c) = launch::Control::parse(&line) {
                    // A program that starts apps (Files) says so.
                    match c {
                        launch::Control::Launch { token, name } => {
                            server.adopt_launch(&name, &token);
                        }
                        launch::Control::Pid { token, pid } => server.launch_pid_by_token(&token, pid),
                        launch::Control::Cancel { token } => server.cancel_launch_token(&token),
                        // Files' Applications folder: started below, where
                        // the launcher's apps are.
                        launch::Control::Open { id } => asked.push(id),
                        launch::Control::Install { path } => to_install.push(path),
                        launch::Control::Uninstall { id } => to_uninstall.push(id),
                        launch::Control::Rescan => rescan = true,
                    }
                }
            }
        }

        if fds[0].revents & os::POLLIN != 0
            && let Some(l) = listener.as_ref()
        {
            match l.accept() {
                Ok(stream) => {
                    let id = server.add_client();
                    // Which process it is, for the launch it may end.
                    if let Ok(peer) = stream.peer() {
                        server.set_client_pid(id, peer.pid);
                    }
                    conns.insert(id, Connection { stream, out: Vec::new(), out_fds: Vec::new() });
                }
                Err(e) => eprintln!("poly-compositor: accept: {e}"),
            }
        }
        let mut gone = Vec::new();
        let take_start = if o.stats { os::monotonic_ns() } else { 0 };
        for (pfd, id) in fds[1..input_at].iter().zip(&ids) {
            if pfd.revents == 0 {
                continue;
            }
            let mut received = Vec::new();
            match os::recv(pfd.fd, &mut buf, &mut received) {
                Ok(0) => gone.push(*id),
                Ok(n) => server.receive(*id, &buf[..n], received),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => gone.push(*id),
            }
        }
        if o.stats {
            stats.take_ns = stats.take_ns.saturating_add(os::monotonic_ns().saturating_sub(take_start));
        }

        // A flip completed: the frame it showed is on the screen since its
        // vblank; its frame callbacks and feedback are answered with that
        // time and sequence (vsync).
        let card_ready = card_fd.is_some() && fds[card_at].revents & os::POLLIN != 0;
        if let Some(k) = screen.kms()
            && (k.is_pending() || card_ready)
        {
            match k.dispatch() {
                Ok(Some(flip)) => {
                    let flags = present_flags::VSYNC | present_flags::HW_CLOCK | present_flags::HW_COMPLETION;
                    let time = FrameTime { monotonic_ns: flip.monotonic_ns };
                    server.frame_completed(time, Some(u64::from(flip.sequence)), flags);
                }
                Ok(None) => {}
                Err(e) => return Err(format!("{}: reading events: {e}", o.drm)),
            }
        }

        // The display changed (the window showing the screen was resized):
        // once it has settled and no flip is in flight, the screen takes the
        // connector's new preferred size (new buffers and mode set), and the
        // server and the shell lay out for it (ADR 0145).
        if let Some(k) = screen.kms() {
            if k.take_hotplug() {
                resize_due.get_or_insert(os::monotonic_ns() / 1_000_000 + RESIZE_SETTLE_MS);
            }
            if resize_due.is_some_and(|due| os::monotonic_ns() / 1_000_000 >= due) && !k.is_pending() {
                resize_due = None;
                match k.follow_display() {
                    Ok(true) => {
                        let out = k.output().clone();
                        (width, height) = out.size();
                        println!(
                            "poly-compositor: screen resized to {width}x{height} at {}.{:03} Hz",
                            out.refresh_mhz() / 1000,
                            out.refresh_mhz() % 1000
                        );
                        screen_resized(&mut server, desk.as_mut().map(|d| &mut d.shell), &out);
                    }
                    Ok(false) => {}
                    Err(e) => eprintln!("poly-compositor: following the display: {e}"),
                }
            }
        }

        // Input, then the shell.
        if let Some(d) = &mut desk {
            let (pw, ph, scale) = server.scene().output();
            let geometry = evdev::Geometry { physical: (pw as i32, ph as i32), scale };
            let ms = (os::monotonic_ns() / 1_000_000) as u32;
            for (i, pfd) in fds[input_at..desk_at].iter().enumerate() {
                if pfd.revents != 0 {
                    d.input.read(i, geometry, ms);
                }
            }
            d.polled(&fds[desk_at..desk_end]);
            while let Some(ev) = d.input.next_event() {
                if o.stats
                    && stats.key_at.is_none()
                    && matches!(ev, poly_wayland::seat::InputEvent::Key { pressed: true, .. })
                {
                    stats.key_at = Some(os::monotonic_ns());
                }
                if let Some(app) = d.route(ev, &mut server) {
                    start_app(d, &mut server, &env, &app);
                }
                if let Some(link) = &mut winlink {
                    link.sync_geometry(server.scene());
                }
                if let Some(mlink) = &mut maclink {
                    mlink.sync_geometry(server.scene());
                }
            }
            // What Files' Applications folder asked for: the same apps,
            // started the same way.
            for id in asked.drain(..) {
                match d.app_by_id(&id) {
                    Some(app) => {
                        println!("poly-compositor: asked to open {} ({id})", app.name);
                        start_app(d, &mut server, &env, &app);
                    }
                    None => eprintln!("poly-compositor: asked to open {id}: no such app"),
                }
            }
            // The installer added an app: the launcher's list is read again.
            if rescan {
                println!("poly-compositor: {} app(s) in the launcher (read again)", d.rescan_apps());
            }
            // A package file someone asked to have opened: the desktop's
            // own installer shows it (ADR 0173).
            for path in to_install.drain(..) {
                println!("poly-compositor: asked to open the installer for {path}");
                start_app(d, &mut server, &env, &poly_shell::apps::installer_entry(&path));
            }
            // An app Files' Applications folder asked to uninstall: the same
            // installer window, which says what goes and asks (ADR 0180).
            for id in to_uninstall.drain(..) {
                println!("poly-compositor: asked to uninstall {id}");
                start_app(d, &mut server, &env, &poly_shell::apps::uninstaller_entry(&id));
            }
            // The answers to consent prompts go back to win32k (ADR 0222).
            for (request, allow) in d.shell.take_consent_answers() {
                println!("poly-compositor: consent {request}: {}", if allow { "yes" } else { "no" });
                if let Some(link) = &mut winlink {
                    link.answer_consent(request, allow);
                }
            }
            d.sync(&mut server);
            if let Some(switch) = d.take_pending_switch() {
                let supervised = poly_rt::env::var("POLY_GREETER_SUPERVISED").is_some_and(|v| v == "1");
                if supervised {
                    println!(
                        "poly-compositor: supervised handoff to {} ({}); exiting for poly-greeter",
                        switch.target_id, switch.handoff_path
                    );
                    winlink.take();
                    maclink.take();
                    d.input.ungrab_all();
                    if let Some(k) = screen.kms() {
                        if k.is_pending() {
                            let _ = k.dispatch();
                        }
                        let _ = k.drop_drm_master();
                    }
                    listener.take();
                    let _ = fs::remove_file(&path);
                    return Ok(0);
                }
                // Release our Wayland listener, control FIFO, `/dev/win32k`, and
                // `poly-macos-ws` while the foreign desktop owns the display so
                // the foreign compositor binds cleanly and `/bin/poly-foreign-bridged`
                // can relay Windows and macOS windows into it.
                control.take();
                let _ = fs::remove_file("/run/user/1000/poly-compositor.ctl");
                winlink.take();
                maclink.take();
                listener.take();
                let _ = fs::remove_file(&path);
                execute_direct_switch(
                    &switch,
                    &mut screen,
                    d,
                    &mut server,
                    &dir,
                    bus_address.as_deref(),
                    xw.as_ref().map(|x| x.display_env()),
                );
                let _ = fs::remove_file(&path);
                listener =
                    UnixListener::bind(&path).inspect_err(|e| eprintln!("poly-compositor: rebind {path}: {e}")).ok();
                control = os::Control::open(&control_path(&dir))
                    .inspect_err(|e| eprintln!("poly-compositor: reopen control pipe: {e}"))
                    .ok();
                winlink = if o.desktop { win32::Link::open(server.scene(), o.windows_hidpi) } else { None };
                maclink = if o.desktop { macos::MacOsLink::bind(&dir) } else { None };
                continue;
            }
        }

        // Xwayland: a client waiting for it, its window manager, what the
        // user did to X windows.
        if let Some(x) = &mut xw {
            if let Some((id, stream)) = x.handle(&fds[x_fds], &mut server, &env) {
                conns.insert(id, Connection { stream, out: Vec::new(), out_fds: Vec::new() });
            }
            x.pump(&mut server);
            if let Some(c) = x.reap(&mut server) {
                gone.push(c);
            }
        }

        // Windows apps' windows and shared clipboard: what win32k reported.
        if let Some(l) = &mut winlink
            && fds[win_fds].iter().any(|p| p.revents != 0)
        {
            let start = if o.stats { os::monotonic_ns() } else { 0 };
            l.pump_server(&mut server);
            if o.stats {
                stats.take_ns = stats.take_ns.saturating_add(os::monotonic_ns().saturating_sub(start));
            }
        }
        // macOS apps' windows over the Window Server bridge socket (ADR 0265).
        if let Some(m) = &mut maclink {
            let start = if o.stats { os::monotonic_ns() } else { 0 };
            m.pump_server(&fds[mac_fds], &mut server);
            if o.stats {
                stats.take_ns = stats.take_ns.saturating_add(os::monotonic_ns().saturating_sub(start));
            }
        }
        // Advance async clipboard pipe transfers, then bridge any new Wayland,
        // Windows, or macOS clipboard/drag updates (before flushing Wayland client sockets).
        clip_bridge.polled(&fds[clip_fds], winlink.as_mut());
        let has_macos_clients = maclink.as_ref().is_some_and(macos::MacOsLink::has_clients);
        clip_bridge.sync_from_wayland(&mut server, winlink.as_mut(), has_macos_clients);
        if let Some(l) = &mut winlink {
            clip_bridge.sync_from_win32(&mut server, l);
        }
        if let Some(m) = &mut maclink {
            sync_macos_bridge(&mut server, m, winlink.as_mut(), &mut clip_bridge);
        }
        // A Windows program's "open" with no program of its own, or its "show in folder":
        // Files does it (ADR 0223).
        if let (Some(l), Some(d)) = (&mut winlink, &mut desk) {
            for (show, path) in l.take_shell() {
                println!("poly-compositor: a Windows program asks to {} {path}", if show { "show" } else { "open" });
                start_app(d, &mut server, &env, &poly_shell::apps::files_entry(&path, show));
            }
        }
        // Input to foreign windows goes to macOS Window Server bridge or win32k (ADR 0136, ADR 0265).
        if let Some(d) = &mut desk {
            if let Some(l) = &mut winlink {
                // Windows apps type with the desktop's keyboard layout (ADR 0209).
                l.set_layout(d.layout.name);
            }
            // Where the pointer went when it left a foreign surface.
            let (px, py) = server.pointer();
            for ev in core::mem::take(&mut d.foreign) {
                let at = match ev {
                    poly_wayland::server::InternalEvent::Leave(w) => server.scene().window(w).map_or((0, 0), |win| {
                        let (wx, wy) = win.position();
                        (px.floor() - wx, py.floor() - wy)
                    }),
                    _ => (0, 0),
                };
                if let Some(m) = &mut maclink
                    && m.input(&ev, at)
                {
                    continue;
                }
                if let Some(l) = &mut winlink {
                    l.input(&ev, at);
                }
            }
        }
        // Consent prompts Windows programs asked for (ADR 0222): the desktop shows them; without
        // a desktop nobody can answer, which is No.
        if let Some(l) = &mut winlink {
            for a in l.take_consents() {
                let win32::Action::Consent { request, pid, program, path, file } = a else { continue };
                let publisher = if file.is_empty() { None } else { publisher_of(&file) };
                println!(
                    "poly-compositor: consent prompt {request} for process {pid}: {program} ({path}), publisher {}",
                    publisher.as_deref().unwrap_or("unknown")
                );
                match &mut desk {
                    Some(d) => d.shell.ask_consent(poly_shell::consent::Prompt { request, program, publisher, path }),
                    None => l.answer_consent(request, false),
                }
            }
        }

        // A frame when one is due: with KMS whenever no flip is pending (the
        // flips pace it), else at most every 1/60 s.
        let now = os::monotonic_ns();
        let kms = matches!(screen, Screen::Kms(_));
        let due = if kms { !screen.kms().is_some_and(|k| k.is_pending()) } else { now >= next_frame };
        if server.wants_frame() && due {
            let frame_start = if o.stats { os::monotonic_ns() } else { 0 };
            let mut present_ns = 0;
            // What the scene draws again need not be brought up to date first (ADR 0232).
            let redrawn = server.scene().damage().to_vec();
            let copied_bytes = screen.kms().map_or(0, |k| k.begin_frame(&redrawn));
            let drawn = if o.stats {
                let fb = screen.fb();
                let mut timed = TimedFramebuffer { inner: fb, present_ns: &mut present_ns };
                match &desk {
                    Some(d) => server.render_with(&mut timed, Some(&d.shell.below()), Some(&d.shell.above())),
                    None => server.render(&mut timed),
                }
            } else {
                let fb = screen.fb();
                match &desk {
                    Some(d) => server.render_with(fb, Some(&d.shell.below()), Some(&d.shell.above())),
                    None => server.render(fb),
                }
            };
            let compose_ns =
                if o.stats { os::monotonic_ns().saturating_sub(frame_start).saturating_sub(present_ns) } else { 0 };
            let shown = os::monotonic_ns();
            if let Some(k) = screen.kms() {
                // Drawn frames flipped themselves (`present`); clients
                // waiting with nothing new to draw are paced by a flip too.
                if drawn.is_empty() {
                    let start = if o.stats { os::monotonic_ns() } else { 0 };
                    if let Err(e) = k.flip(&[]) {
                        eprintln!("poly-compositor: page flip: {e}");
                    }
                    if o.stats {
                        present_ns = present_ns.saturating_add(os::monotonic_ns().saturating_sub(start));
                    }
                }
                server.frame_submitted();
            } else {
                // Presented: the frame is on the screen once the device's
                // requests returned.
                server.frame_presented(FrameTime { monotonic_ns: shown });
            }
            if o.stats {
                stats.frame(
                    os::monotonic_ns(),
                    compose_ns,
                    present_ns,
                    damaged_area(&drawn),
                    copied_bytes,
                    u64::from(width) * u64::from(height),
                );
            }
            next_frame = now + FRAME_NS;
            if let Some(d) = &mut desk
                && !d.ready
            {
                d.ready = true;
                let ms = (shown - now) / 1_000_000;
                let launcher = if d.shell.launcher().is_visible() { "shown" } else { "hidden" };
                println!("poly-compositor: desktop ready (first frame drawn in {ms} ms; launcher {launcher})");
            }
        }

        // The busy pointer's launches: what began and ended, for the log.
        for event in server.take_launch_events() {
            for line in event.describe() {
                println!("poly-compositor: {line}");
            }
        }

        // Send what the server queued; cut off failed clients.
        for (id, conn) in conns.iter_mut() {
            let (bytes, out_fds) = server.take_output(*id);
            conn.out.extend_from_slice(&bytes);
            conn.out_fds.extend(out_fds);
            if !flush(conn) {
                gone.push(*id);
            }
            if let Some(why) = server.failure(*id) {
                eprintln!("poly-compositor: client {} cut off: {why}", id.0);
                gone.push(*id);
            }
        }
        gone.sort_unstable();
        gone.dedup();
        for id in gone {
            server.remove_client(id);
            conns.remove(&id);
        }
        // If a disconnecting client owned the Wayland selection, clear Windows' and macOS' clipboard too.
        let has_macos_clients = maclink.as_ref().is_some_and(macos::MacOsLink::has_clients);
        clip_bridge.sync_from_wayland(&mut server, winlink.as_mut(), has_macos_clients);
        if let Some(m) = &mut maclink {
            sync_macos_bridge(&mut server, m, winlink.as_mut(), &mut clip_bridge);
        }

        if dump {
            // Drawn in place, what changed is drawn first; with KMS the
            // picture is the buffer on the screen.
            if !kms {
                let fb = screen.fb();
                match &desk {
                    Some(d) => server.render_with(fb, Some(&d.shell.below()), Some(&d.shell.above())),
                    None => server.render(fb),
                };
            }
            screen.shown(|fb| report(&server, fb, &o.probes, &dump_path));
        }

        if let Some(status) = child.and_then(os::try_wait) {
            if o.dump.is_some() {
                if !kms {
                    server.render(screen.fb());
                }
                screen.shown(|fb| write_dump(fb, &dump_path));
            }
            if let Some(k) = screen.kms() {
                log_flips(k);
            }
            println!("poly-compositor: client exited with status {status}");
            let _ = fs::remove_file(&path);
            return Ok(status.clamp(0, 255) as u8);
        }
    }
}

/// Adds `more` to the poll set and says where it sits there, so that its
/// reader gets these descriptors and not the ones added behind them.
/// The publisher a signed Windows program names (ADR 0222): the signer of its certificate table
/// (`poly_x509::authenticode`), read from Poly's file system. `None` when it is not signed or
/// cannot be read.
fn publisher_of(file: &str) -> Option<String> {
    use poly_rt::io::Read;
    let mut f = poly_rt::fs::File::open(file).ok()?;
    poly_x509::authenticode::publisher_of(&mut |at, buf| {
        if f.seek(at as i64, poly_rt::abi::Whence::Start).is_err() {
            return 0;
        }
        f.read(buf).unwrap_or(0)
    })
}

/// Sync macOS `NSPasteboard` updates (both inbound to Wayland/Windows/siblings
/// and outbound from Wayland/Windows) and enqueue any cross-world drag sessions
/// started by macOS clients into `clip_bridge`.
fn sync_macos_bridge(
    server: &mut Server,
    maclink: &mut macos::MacOsLink,
    winlink: Option<&mut win32::Link>,
    clip_bridge: &mut clipboard::ClipboardBridge,
) {
    clip_bridge.sync_from_macos(server, maclink, winlink);
    if maclink.take_drag_cancelled() {
        clip_bridge.cancel_drag();
    }
    for offer in maclink.take_drag_starts() {
        clip_bridge.begin_drag_with_offer(offer);
    }
}

/// Execute a direct Poly -> target desktop -> Poly handoff when not supervised
/// by `poly-greeter`.
fn execute_direct_switch(
    switch: &desk::PendingSwitch,
    screen: &mut Screen,
    d: &mut desk::Desktop,
    server: &mut Server,
    runtime_dir: &str,
    _bus_address: Option<&str>,
    x_display: Option<String>,
) {
    struct LiveHooks<'a> {
        screen: &'a mut Screen,
        input: &'a mut evdev::Evdev,
    }
    impl session::HandoffHooks for LiveHooks<'_> {
        fn ungrab_input(&mut self) -> io::Result<()> {
            self.input.ungrab_all();
            Ok(())
        }
        fn regrab_input(&mut self) -> io::Result<()> {
            self.input.regrab_all();
            Ok(())
        }
        fn drop_drm_master(&mut self) -> io::Result<()> {
            if let Some(k) = self.screen.kms() {
                // Drain a pending page flip briefly before dropping master.
                for _ in 0..8 {
                    if !k.is_pending() {
                        break;
                    }
                    let _ = k.dispatch();
                }
                k.drop_drm_master()?;
            }
            Ok(())
        }
        fn acquire_drm_master(&mut self) -> io::Result<()> {
            if let Some(k) = self.screen.kms() {
                k.acquire_drm_master()?;
            }
            Ok(())
        }
        fn restore_display(&mut self) -> io::Result<()> {
            if let Some(k) = self.screen.kms() {
                k.restore_mode()?;
            }
            Ok(())
        }
    }

    struct LiveRunner {
        env: Vec<String>,
        system_bus: Option<session::SystemBus>,
    }
    impl session::DirectSwitchRunner for LiveRunner {
        fn start_bridge(&mut self) -> Option<os::Pid> {
            let candidates =
                ["/bin/poly-foreign-bridged", "/usr/bin/poly-foreign-bridged", "/usr/local/bin/poly-foreign-bridged"];
            let bin = candidates.iter().find(|p| fs::metadata(p).is_ok())?;
            let argv = vec![(*bin).to_string()];
            match os::spawn(&argv, &self.env) {
                Ok(pid) => {
                    println!("poly-compositor: started {bin} (pid {pid}) for foreign session");
                    Some(pid)
                }
                Err(e) => {
                    eprintln!("poly-compositor: failed to start {bin}: {e}");
                    None
                }
            }
        }
        fn stop_bridge(&mut self, pid: os::Pid) {
            os::terminate(pid);
            // Wait briefly so `/bin/poly-foreign-bridged` closes `/dev/win32k`
            // and unlinks `poly-macos-ws` before `poly-compositor` reopens them.
            for _ in 0..200 {
                if os::try_wait(pid).is_some() {
                    return;
                }
                let _ = poly_rt::time::sleep(core::time::Duration::from_millis(10));
            }
            let _ = poly_rt::process::Child::from_pid(pid).kill();
            let _ = os::try_wait(pid);
        }
        fn spawn_session(&mut self, target_id: &str, argv: &[String]) -> io::Result<os::Pid> {
            if argv.is_empty() {
                return Err(io::Error::other("empty session Exec command"));
            }
            // Start a real session D-Bus daemon for the foreign desktop when
            // `dbus-run-session` is installed and the Exec line doesn't already
            // wrap itself (e.g. `plasma-dbus-run-session-if-needed`).
            let launch_argv: Vec<String> =
                if !argv[0].contains("dbus-run-session") && fs::metadata("/usr/bin/dbus-run-session").is_ok() {
                    let mut wrapped = Vec::with_capacity(argv.len() + 2);
                    wrapped.push(String::from("/usr/bin/dbus-run-session"));
                    wrapped.push(String::from("--"));
                    wrapped.extend(argv.iter().cloned());
                    wrapped
                } else {
                    argv.to_vec()
                };
            let pid = os::spawn(&launch_argv, &self.env)?;
            println!("poly-compositor: switched to {target_id} (pid {pid})");
            Ok(pid)
        }
        fn wait_session(&mut self, pid: os::Pid) -> io::Result<i32> {
            if self.system_bus.is_none() {
                return os::wait(pid);
            }
            loop {
                if let Some(code) = os::try_wait(pid) {
                    return Ok(code);
                }
                if let Some(sb) = self.system_bus.as_mut() {
                    sb.service_once(20);
                }
            }
        }
    }

    let seeded = session::seed_udev_database(&d.input.devices);
    if seeded > 0 {
        println!("poly-compositor: seeded {seeded} udev db record(s) in {}", session::UDEV_DATA_DIR);
    }

    let (system_bus, session_id) =
        match session::SystemBus::open_for_session(os::getuid(), &switch.user, &switch.target_id, switch.kind) {
            Ok((sb, sid)) => {
                println!(
                    "poly-compositor: system bus (org.freedesktop.login1) listening on {} for session {sid}",
                    sb.address()
                );
                (Some(sb), sid)
            }
            Err(e) => {
                eprintln!("poly-compositor: system bus login1 unavailable: {e}");
                (None, String::from("1"))
            }
        };

    // Deliberately omit `DBUS_SESSION_BUS_ADDRESS`: while `poly-compositor` is
    // blocked inside `wait_session`, its in-process `poly-dbus` socket is not
    // polled, so pointing the target desktop back at it would deadlock startup.
    let target_env = foreign_session_env(
        switch,
        runtime_dir,
        &session_id,
        system_bus.as_ref().map(session::SystemBus::address).as_deref(),
        x_display,
    );

    let mut hooks = LiveHooks { screen, input: &mut d.input };
    let mut runner = LiveRunner { env: target_env, system_bus };
    let outcome = session::run_direct_switch(&switch.target_id, &switch.exec, &mut hooks, &mut runner);
    let _ = fs::remove_file(&switch.handoff_path);
    server.scene_mut().damage_all();

    match outcome {
        session::DirectSwitchOutcome::Returned { exit_code, .. } => {
            if exit_code == 0 {
                d.finish_switch_return(format!("Returned to Poly Desktop from {}", switch.target_name), false, server);
            } else {
                d.finish_switch_return(
                    format!("{} exited with status {exit_code} — returned to Poly Desktop", switch.target_name),
                    true,
                    server,
                );
            }
        }
        session::DirectSwitchOutcome::HandoffFailed { reason } => {
            d.finish_switch_return(format!("Cannot switch to {}: {reason}", switch.target_name), true, server);
        }
        session::DirectSwitchOutcome::SpawnFailed { reason, reclaim_error } => {
            let msg = match reclaim_error {
                Some(re) => format!("Failed to launch {}: {reason} (display restore: {re})", switch.target_name),
                None => format!("Failed to launch {}: {reason}", switch.target_name),
            };
            d.finish_switch_return(msg, true, server);
        }
        session::DirectSwitchOutcome::ReclaimFailed { exit_code, reason } => {
            eprintln!("poly-compositor: DRM/input reclaim after {} (exit {exit_code}): {reason}", switch.target_id);
            d.finish_switch_return(
                format!("Returned from {}, display restore warning: {reason}", switch.target_name),
                true,
                server,
            );
        }
    }
}

fn foreign_session_env(
    switch: &desk::PendingSwitch,
    runtime_dir: &str,
    session_id: &str,
    system_bus_address: Option<&str>,
    x_display: Option<String>,
) -> Vec<String> {
    let mut target_env = vec![
        format!("XDG_RUNTIME_DIR={runtime_dir}"),
        format!("HOME={}", switch.home),
        format!("USER={}", switch.user),
        format!("LOGNAME={}", switch.user),
        String::from("SHELL=/bin/bash"),
        format!("XDG_SESSION_ID={session_id}"),
        format!("XDG_SESSION_TYPE={}", switch.kind.xdg_session_type()),
        format!("XDG_SESSION_DESKTOP={}", switch.target_id),
        format!("XDG_CURRENT_DESKTOP={}", switch.desktop_names),
        String::from("XDG_SEAT=seat0"),
        String::from("XDG_VTNR=1"),
        String::from("LANG=C.UTF-8"),
        String::from("LC_ALL=C.UTF-8"),
        String::from("PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"),
        String::from("TERM=xterm-256color"),
        // Software-rendering hints for foreign compositors on Poly's DRM virtio-gpu.
        // Omit `KWIN_COMPOSE=Q`: KWin 6's deprecated QPainter backend leaves software-cursor
        // trails across swapchain buffers; `LIBGL_ALWAYS_SOFTWARE=1` uses Mesa's `llvmpipe`
        // (`kms_swrast`) OpenGL/GBM backend (with automatic fallback if EGL is absent).
        String::from("LIBGL_ALWAYS_SOFTWARE=1"),
        String::from("QT_QUICK_BACKEND=software"),
        String::from("KWIN_DRM_NO_AMS=1"),
        String::from("KWIN_FORCE_SW_CURSOR=1"),
        String::from("KWIN_USE_BUFFER_AGE=0"),
        String::from("KWIN_DRM_NO_DIRECT_SCANOUT=1"),
        String::from("KWIN_DRM_USE_MODIFIERS=0"),
        String::from("WLR_RENDERER=pixman"),
        String::from("WLR_NO_HARDWARE_CURSORS=1"),
        String::from("GSK_RENDERER=cairo"),
        String::from("MUTTER_DEBUG_FORCE_KMS_MODE=simple"),
    ];
    if let Some(addr) = system_bus_address {
        target_env.push(format!("DBUS_SYSTEM_BUS_ADDRESS={addr}"));
    }
    if let Some(disp) = x_display
        && switch.kind == poly_session::SessionKind::X11
    {
        target_env.push(disp);
    }
    target_env
}

fn add_fds(fds: &mut Vec<os::PollFd>, more: impl IntoIterator<Item = os::PollFd>) -> core::ops::Range<usize> {
    let at = fds.len();
    fds.extend(more);
    at..fds.len()
}

/// A rectangle of the whole output, for tests.
#[cfg(test)]
fn whole(w: u32, h: u32) -> poly_wayland::compose::Rect {
    poly_wayland::compose::Rect::new(0, 0, w as i32, h as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn parses_its_arguments() {
        let o = parse_args(&args("--size 640x480 --scale 2 --probe 1,2 --probe 3,4 --exec /bin/c -x")).unwrap();
        assert_eq!((o.width, o.height, o.scale), (640, 480, Some(Scale::from_int(2))));
        assert_eq!(o.probes, [(1, 2), (3, 4)]);
        let k = parse_args(&args("--kms --drm /dev/dri/card1 --scale auto")).unwrap();
        assert_eq!((k.kms, k.drm.as_str(), k.scale), (true, "/dev/dri/card1", None));
        assert!(parse_args(&args("--no-kms")).unwrap().no_kms);
        assert_eq!(o.exec, ["/bin/c", "-x"]);
        assert_eq!(o.socket, "wayland-0");
        assert!(!o.desktop);
        assert!(!o.stats);
        let measured = parse_args(&args("--stats")).unwrap();
        assert!(measured.stats);
        let o = parse_args(&args("--desktop --fb /dev/fb1 --keymap de-ch")).unwrap();
        assert!(o.desktop);
        assert_eq!((o.fb.as_str(), o.keymap.as_deref()), ("/dev/fb1", Some("de-ch")));
        let o = parse_args(&args("--desktop --settings /tmp/s.conf --scale 2")).unwrap();
        assert_eq!((o.settings, o.scale, o.keymap), (Some("/tmp/s.conf".into()), Some(Scale::from_int(2)), None));
        assert!(!o.launcher, "the launcher is closed after a normal boot");
        assert!(parse_args(&args("--desktop --launcher")).unwrap().launcher);
        let f = parse_args(&args("--scale 1.5")).unwrap();
        assert_eq!(f.scale.map(Scale::percent), Some(150));
        assert_eq!(parse_args(&args("--scale 175")).unwrap().scale.map(Scale::percent), Some(175));
        assert!(parse_args(&args("--scale 1.3x")).is_err());
        assert!(parse_args(&args("--keymap xx")).is_err());
        assert!(parse_args(&args("--size 0x4")).is_err());
        assert!(parse_args(&args("--scale 9")).is_err());
        assert!(parse_args(&args("--exec")).is_err());
        assert!(parse_args(&args("--what")).is_err());
    }

    #[test]
    fn damaged_area_counts_overlap_once() {
        assert_eq!(damaged_area(&[Rect::new(0, 0, 4, 4), Rect::new(2, 2, 4, 4)]), 28);
        assert_eq!(damaged_area(&[Rect::new(0, 0, 0, 5), Rect::new(1, 1, 2, 3)]), 6);
    }

    /// What a client is given: the display's variables and the control
    /// pipe, and the compositor's own ones not passed on twice.
    #[test]
    fn a_client_environment() {
        let env = client_env("wayland-0", "/run/user/0", "/run/user/0/p.ppm", Some("unix:path=/b"), None);
        assert!(env.contains(&"WAYLAND_DISPLAY=wayland-0".to_string()));
        assert!(env.contains(&"POLY_MACOS_WS=/run/user/0/poly-macos-ws".to_string()));
        assert!(env.contains(&"POLY_COMPOSITOR_CONTROL=/run/user/0/poly-compositor.ctl".to_string()));
        assert!(env.contains(&"DBUS_SESSION_BUS_ADDRESS=unix:path=/b".to_string()));
        assert_eq!(env.iter().filter(|v| v.starts_with("WAYLAND_DISPLAY=")).count(), 1);
    }

    #[test]
    fn arm64_only_macho_detector_accepts_x86_64_and_universal() {
        let arm64 = [0xCF, 0xFA, 0xED, 0xFE, 0x0C, 0x00, 0x00, 0x01];
        let x86 = [0xCF, 0xFA, 0xED, 0xFE, 0x07, 0x00, 0x00, 0x01];
        assert!(is_arm64_only_macho(&arm64));
        assert!(!is_arm64_only_macho(&x86));
        assert!(!is_arm64_only_macho(b"\x7fELF\x02\x01\x01\x00"));
        let mut universal = Vec::new();
        universal.extend_from_slice(&[0xCA, 0xFE, 0xBA, 0xBE]);
        universal.extend_from_slice(&2u32.to_be_bytes());
        universal.extend_from_slice(&0x0100_000Cu32.to_be_bytes());
        universal.extend_from_slice(&[0u8; 16]);
        universal.extend_from_slice(&0x0100_0007u32.to_be_bytes());
        universal.extend_from_slice(&[0u8; 16]);
        assert!(!is_arm64_only_macho(&universal));
    }

    /// The screen's size changes (ADR 0145): the server's output, the
    /// scene, the shell's layout and the next picture all follow.
    #[test]
    fn a_resized_screen_lays_the_desktop_out_again() {
        let host = os::UnixHost::default();
        let output = OutputConfig { width: 800, height: 600, ..OutputConfig::default() };
        let mut server = Server::new(Config { output, ..Config::default() }, Box::new(host));
        let mut shell =
            poly_shell::Shell::new(800, 600, poly_shell::apps::builtins(), poly_shell::draw::Text::new(None));
        let mode = poly_drm::uapi::ModeInfo { hdisplay: 1313, vdisplay: 877, vrefresh: 60, ..Default::default() };
        let out = kms::Output { connector: 1, crtc: 2, mode, mm: (347, 231) };
        let mut fb = MemoryFramebuffer::new(800, 600);
        server.render_with(&mut fb, Some(&shell.below()), Some(&shell.above()));
        screen_resized(&mut server, Some(&mut shell), &out);
        let o = server.output();
        assert_eq!((o.width, o.height, o.refresh_mhz, o.physical_mm), (1313, 877, 60_000, (347, 231)));
        assert_eq!(server.scene().logical_size(), (1313, 877));
        // The ridge spans the new width and the whole screen is drawn again.
        let mut fb = MemoryFramebuffer::new(1313, 877);
        let drawn = server.render_with(&mut fb, Some(&shell.below()), Some(&shell.above()));
        assert_eq!(drawn, [whole(1313, 877)]);
        assert_eq!(fb.pixel(1300, 5), Some(0x20_20_20), "the ridge reaches the new right edge");
        assert_eq!(shell.ridge_rect().width, 1313);
    }

    /// The desktop's layers through the scene into memory: the ridge, the
    /// launcher, the cursor; the picture as a PPM.
    #[test]
    fn the_desktop_composes() {
        let host = os::UnixHost::default();
        let output = OutputConfig { width: 800, height: 600, ..OutputConfig::default() };
        let mut server = Server::new(Config { output, ..Config::default() }, Box::new(host));
        let shell = poly_shell::Shell::new(800, 600, poly_shell::apps::builtins(), poly_shell::draw::Text::new(None));
        server.set_cursor_visible(true);
        let mut fb = MemoryFramebuffer::new(800, 600);
        let drawn = server.render_with(&mut fb, Some(&shell.below()), Some(&shell.above()));
        assert_eq!(drawn, [whole(800, 600)]);
        assert_eq!(fb.pixel(400, 5), Some(0x20_20_20), "the ridge");
        let p = ppm(&mut fb);
        assert!(p.starts_with(b"P6\n800 600\n255\n"));
        assert_eq!(p.len(), 15 + 800 * 600 * 3);
    }

    /// The link to Windows apps sits behind Xwayland's listeners in the poll
    /// set: its news is not an X client's connection (`--xwayland-lazy`).
    #[test]
    fn each_part_of_the_poll_set_ends_where_the_next_begins() {
        let mut fds = vec![os::PollFd::readable(3)];
        let x = add_fds(&mut fds, [os::PollFd::readable(10), os::PollFd::readable(11)]);
        let none = add_fds(&mut fds, None);
        let win = add_fds(&mut fds, [os::PollFd::readable(20)]);
        assert_eq!((x.clone(), none.clone(), win.clone()), (1..3, 3..3, 3..4));
        fds[win.start].revents = os::POLLIN;
        assert!(fds[x].iter().all(|p| p.revents == 0));
        assert!(fds[none].is_empty());
        assert!(fds[win].iter().any(|p| p.revents != 0));
    }

    /// End-to-end macOS AppKit `LayerTree` + `poly-ct` frame render committed
    /// through `WindowServerBridge::commit_rendered_window` into `MacOsSurfaces`
    /// and composed by `poly-compositor`, plus macOS -> Linux/Windows
    /// clipboard and drag sync through `ClipboardBridge`.
    #[test]
    fn macos_rendered_window_and_clipboard_bridge_end_to_end() {
        use poly_appkit::application::{ActivationPolicy, Application};
        use poly_appkit::event::{
            Menu, MenuItem, PASTEBOARD_TYPE_FILE_URL, PASTEBOARD_TYPE_HTML, PASTEBOARD_TYPE_STRING,
        };
        use poly_appkit::geometry::Rect as AppRect;
        use poly_appkit::render::{ControlKind, WindowRenderScene};
        use poly_appkit::screen::Screen;
        use poly_appkit::view::{Button, TextField, ViewTree};
        use poly_appkit::window::{BackingStoreType, Window, WindowId as AppWindowId, WindowStyleMask};
        use poly_appkit::window_server::{BufferId, ShmOffer, Stream, ToCompositor, Transport, WindowServerBridge};
        use poly_bridge::clipboard::{ClipboardFormat, decode_cf_hdrop, decode_cf_html, decode_cf_unicodetext};
        use poly_bridge::dnd::{DROPEFFECT_COPY, NS_DRAG_OPERATION_COPY};
        use poly_bridge::home::World;
        use poly_wayland::compose::TITLE_HEIGHT;

        struct TestBuffers(BTreeMap<(macos::ClientId, BufferId), Vec<u8>>);
        impl macos::Buffers for TestBuffers {
            fn pixels(&self, client: macos::ClientId, id: BufferId) -> Option<(*const u8, usize)> {
                self.0.get(&(client, id)).map(|v| (v.as_ptr(), v.len()))
            }
        }
        struct MemTransport {
            to_comp: Vec<u8>,
            shm: BTreeMap<BufferId, Vec<u8>>,
        }
        impl Transport for MemTransport {
            fn send(&mut self, bytes: &[u8], shm: Option<ShmOffer<'_>>) -> bool {
                self.to_comp.extend_from_slice(bytes);
                if let Some(offer) = shm {
                    self.shm.insert(offer.buffer, offer.bytes.to_vec());
                }
                true
            }
            fn recv(&mut self, _out: &mut Vec<u8>) -> usize {
                0
            }
        }

        let host = os::UnixHost::default();
        let output = OutputConfig { width: 800, height: 600, ..OutputConfig::default() };
        let mut server = Server::new(Config { output, ..Config::default() }, Box::new(host));
        let mut mac = macos::MacOsSurfaces::new();
        let mut clip_bridge = clipboard::ClipboardBridge::new();
        let mut bufs = TestBuffers(BTreeMap::new());
        let mut transport = MemTransport { to_comp: Vec::new(), shm: BTreeMap::new() };

        let mut app = Application::new();
        app.set_activation_policy(ActivationPolicy::Regular as i64);
        let mut bridge = WindowServerBridge::new();
        bridge.output_width = 800;
        bridge.output_height = 600;

        let screen = Screen {
            frame: AppRect::new(0.0, 0.0, 800.0, 600.0),
            visible_frame: AppRect::new(0.0, 0.0, 800.0, 576.0),
            backing_scale_factor: 1.0,
            ..Screen::main_default()
        };
        let mut win = Window::new(
            AppWindowId(1),
            AppRect::new(80.0, 200.0, 260.0, 140.0),
            WindowStyleMask::new(WindowStyleMask::TITLED | WindowStyleMask::CLOSABLE),
            BackingStoreType::Buffered,
            false,
            screen,
        );
        win.set_title(Some("AppKit Live")).unwrap();
        let surface = bridge.create_window(&win, &mut transport);
        win.make_key_and_order_front(app.activation_policy);
        bridge.set_visible(&win, true, &mut transport);

        let mut menu = Menu::new("Main");
        menu.add_item(MenuItem::new("Demo", None, ""));
        menu.add_item(MenuItem::new("File", None, ""));

        let mut views = ViewTree::new();
        let root = views.create_view(AppRect::new(0.0, 0.0, 260.0, 140.0));
        let btn_v = views.create_view(AppRect::new(16.0, 20.0, 96.0, 28.0));
        let tf_v = views.create_view(AppRect::new(16.0, 64.0, 200.0, 24.0));
        views.add_subview(root, btn_v).unwrap();
        views.add_subview(root, tf_v).unwrap();

        let mut btn = Button::new(AppRect::new(0.0, 0.0, 96.0, 28.0));
        btn.title = "Save".into();
        btn.highlighted = true;
        let mut tf = TextField::text_field_with_string("Ready");
        tf.frame = AppRect::new(0.0, 0.0, 200.0, 24.0);
        let controls = [(btn_v, ControlKind::Button(&btn)), (tf_v, ControlKind::TextField(&tf))];
        let scene = WindowRenderScene::new(&views, Some(root)).with_menu_bar(&menu).with_controls(&controls);

        let (_buf_id, rendered) = bridge.commit_rendered_window(&win, &scene, &mut transport).unwrap();
        assert!(rendered.text_pixels_painted > 50);

        // Publish macOS clipboard text first, then verify HTML separately
        // (each `SetPasteboard` replaces the hub payload), plus a drag of a file URL.
        bridge.set_pasteboard(PASTEBOARD_TYPE_STRING, b"hello from macOS", &mut transport);
        bridge.start_drag(
            win.id,
            NS_DRAG_OPERATION_COPY,
            PASTEBOARD_TYPE_FILE_URL,
            b"file:///Users/poly/Documents/hello.txt",
            &mut transport,
        );

        let mut stream = Stream::<ToCompositor>::new();
        stream.push(&core::mem::take(&mut transport.to_comp));
        while let Some(Ok(rec)) = stream.next_record() {
            if let ToCompositor::AttachBuffer { buffer, .. } | ToCompositor::CommitDamage { buffer, .. } = &rec
                && let Some(bytes) = transport.shm.get(buffer)
            {
                bufs.0.insert((1, *buffer), bytes.clone());
            }
            for act in mac.apply(1, server.scene_mut(), &rec, &bufs) {
                match act {
                    macos::Action::PasteboardSet { format, data, .. } => {
                        clip_bridge.apply_macos_format(&mut server, format, &data, None).unwrap();
                    }
                    macos::Action::PasteboardClear { .. } => {
                        clip_bridge.clear_from_macos(&mut server, None);
                    }
                    macos::Action::DragStart { offer, .. } => {
                        clip_bridge.begin_drag_with_offer(offer);
                    }
                    macos::Action::DropBuffer(c, b) => {
                        bufs.0.remove(&(c, b));
                    }
                    _ => {}
                }
            }
        }

        // Verify window frame + menu bar composed cleanly into compositor framebuffer.
        let scene_win = mac.window(1, surface).unwrap();
        assert_eq!(mac.menu_bar(1, surface), Some(&["Demo".to_string(), "File".to_string()][..]));
        server.adopt_internal_window(scene_win, "macos", true);
        let mut fb = MemoryFramebuffer::new(800, 600);
        server.render(&mut fb);
        // Content origin is x=80, top_y = 600 - (200 + 140) = 260.
        // Highlighted button sits at AppKit y = 20..48 -> top-down local y = 92..120 -> screen y = 352..380.
        let btn_px = fb.pixel(80 + 22, 260 + 106).unwrap() & 0x00FF_FFFF;
        let (r, g, b) = ((btn_px >> 16) & 0xFF, (btn_px >> 8) & 0xFF, btn_px & 0xFF);
        assert!(b > 200 && g > 80 && r < 40, "expected rendered accent button in compositor fb, got #{btn_px:06x}");
        // In-window menu bar strip sits at screen y = 260..284 (below neutral title bar).
        let menu_bg = fb.pixel(80 + 240, 264).unwrap() & 0x00FF_FFFF;
        assert_ne!(menu_bg, 0xFF_FF_FF, "in-window menu bar strip must render below title bar");
        assert!(fb.pixel(80 + 20, 260 - TITLE_HEIGHT as u32 / 2).is_some());

        // Verify macOS -> Linux & Windows text clipboard conversion.
        let wl_txt = clipboard::render_hub_paste(clip_bridge.hub(), clipboard::MIME_UTF8).unwrap();
        assert_eq!(wl_txt, b"hello from macOS");
        let win_txt = clip_bridge.get_format(ClipboardFormat::WinUnicodeText).unwrap();
        assert_eq!(decode_cf_unicodetext(&win_txt).unwrap(), "hello from macOS");

        // Verify macOS -> Linux & Windows HTML clipboard conversion.
        bridge.set_pasteboard(PASTEBOARD_TYPE_HTML, b"<i>mac</i>", &mut transport);
        let mut html_stream = Stream::<ToCompositor>::new();
        html_stream.push(&core::mem::take(&mut transport.to_comp));
        while let Some(Ok(rec)) = html_stream.next_record() {
            for act in mac.apply(1, server.scene_mut(), &rec, &bufs) {
                if let macos::Action::PasteboardSet { format, data, .. } = act {
                    clip_bridge.apply_macos_format(&mut server, format, &data, None).unwrap();
                }
            }
        }
        let wl_html = clipboard::render_hub_paste(clip_bridge.hub(), clipboard::MIME_HTML).unwrap();
        assert_eq!(wl_html, b"<i>mac</i>");
        let win_html = clip_bridge.get_format(ClipboardFormat::WinHtml).unwrap();
        assert_eq!(decode_cf_html(&win_html).unwrap(), "<i>mac</i>");

        // Verify macOS -> Windows drag delivery translates file URL to CF_HDROP.
        assert_eq!(
            clip_bridge.enter_drag_target(World::Windows, 10, 20, u64::from(DROPEFFECT_COPY)),
            Some(u64::from(DROPEFFECT_COPY))
        );
        let dropped = clip_bridge.finish_drag_drop().unwrap();
        assert_eq!(dropped.format, ClipboardFormat::WinHdrop);
        assert_eq!(
            decode_cf_hdrop(&dropped.payload, clip_bridge.home()).unwrap(),
            vec!["/home/poly/Documents/hello.txt"]
        );

        // Clearing pasteboard from macOS clears both Linux and Windows representations.
        clip_bridge.clear_from_macos(&mut server, None);
        assert!(clip_bridge.offered_wayland_mimes().is_empty());
        assert!(clip_bridge.offered_macos_utis().is_empty());
    }

    #[test]
    fn damaged_area_extreme_rects_and_drag_cancel_churn() {
        use poly_bridge::clipboard::ClipboardFormat;
        use poly_bridge::dnd::NS_DRAG_OPERATION_COPY;
        use poly_bridge::home::{HomeConfig, World};

        // Must never overflow i32 when intersecting extreme coordinates.
        let huge = [
            poly_wayland::compose::Rect::new(i32::MIN, i32::MIN, i32::MAX, i32::MAX),
            poly_wayland::compose::Rect::new(i32::MAX - 5, i32::MAX - 5, 100, 100),
            poly_wayland::compose::Rect::new(-10, -10, 0, 0),
        ];
        let _ = damaged_area(&huge);

        // 200 begin_drag -> cancel_drag cycles must leave zero dangling drag state.
        let mut bridge = clipboard::ClipboardBridge::with_home(HomeConfig::new("poly"));
        for _ in 0..200 {
            bridge.begin_drag(World::MacOs, NS_DRAG_OPERATION_COPY, ClipboardFormat::MacUtf8Text, b"drag").unwrap();
            assert!(bridge.active_drag().is_some());
            bridge.cancel_drag();
            assert!(bridge.active_drag().is_none());
        }
    }

    #[test]
    fn foreign_session_env_sets_shell_and_omits_paused_session_bus() {
        let sw = desk::PendingSwitch {
            target_id: "plasma".into(),
            target_name: "KDE Plasma".into(),
            exec: vec!["/usr/bin/startplasma-wayland".into()],
            kind: poly_session::SessionKind::Wayland,
            desktop_names: "KDE".into(),
            handoff_path: "/run/user/0/handoff".into(),
            uid: 0,
            gid: 0,
            user: "root".into(),
            home: "/root".into(),
        };
        let env = foreign_session_env(&sw, "/run/user/0", "1", Some("unix:path=/run/dbus/system_bus_socket"), None);
        assert!(env.contains(&String::from("SHELL=/bin/bash")));
        assert!(env.contains(&String::from("XDG_CURRENT_DESKTOP=KDE")));
        assert!(env.contains(&String::from("DBUS_SYSTEM_BUS_ADDRESS=unix:path=/run/dbus/system_bus_socket")));
        assert!(!env.iter().any(|e| e.starts_with("DBUS_SESSION_BUS_ADDRESS=")));
    }
}
