//! The desktop (ADR 0107, ADR 0117): the shell, the input devices and what
//! goes with them — input routed between the shell and the clients, window
//! management (the switcher, snapping, Super+arrows, Alt+F4), the settings
//! window, the notifications on the session bus, the ridge's status
//! (network, volume, local time) and the settings file.

use crate::desktop;
use crate::desktop_job::{self, DesktopJob, JobKind};
use crate::mixer::Mixer;
use crate::prelude::*;
use crate::session::SessionBus;
use crate::{evdev, os, status};
use alloc::collections::BTreeSet;
use poly_dbus::notifications::{self as dn, Request};
use poly_input::layout::Layout;
use poly_rt::fs;
use poly_shell::settings::{Change, Settings};
use poly_shell::settings_ui::{Page, SystemInfo};
use poly_shell::shortcuts::Hit;
use poly_shell::switcher::{Entry, Mru, thumbnail};
use poly_shell::wm::{self, Action, Placed, Zone};
use poly_shell::{Key, Press, Shell, apps};
use poly_wayland::compose::{MemoryFramebuffer, Placement, Rect, Scale, Theme, WindowId};
use poly_wayland::seat::{BTN_LEFT, InputEvent, InputSource};
use poly_wayland::server::{InternalEvent, OutputConfig, Server};
use poly_wayland::wire::Fixed;

/// A prepared desktop quick-switch waiting for the compositor main loop to
/// either hand off via `poly-greeter` or perform a direct DRM/input switch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingSwitch {
    pub target_id: String,
    pub target_name: String,
    pub exec: Vec<String>,
    pub kind: poly_session::SessionKind,
    pub desktop_names: String,
    pub handoff_path: String,
    pub uid: u32,
    pub gid: u32,
    pub user: String,
    pub home: String,
}

/// The settings window, drawn by the shell.
#[derive(Debug)]
struct SettingsWin {
    id: WindowId,
    size: (i32, i32),
}

/// What the desktop needs from the command line.
#[derive(Debug)]
pub struct Options<'a> {
    pub dir: &'a str,
    pub fb_name: &'a str,
    pub keymap: Option<&'a str>,
    pub scale: Option<Scale>,
    pub settings: Option<String>,
    /// The session asks for the launcher open at the start (`--launcher`).
    pub launcher: bool,
}

/// The desktop.
#[derive(Debug)]
pub struct Desktop {
    pub shell: Shell,
    pub input: evdev::Evdev,
    shortcuts: desktop::Shortcuts,
    pub layout: &'static Layout,
    keymap: os::SharedKeymap,
    dir: String,
    /// A left press the shell took: its release is the shell's too.
    shell_button: bool,
    /// Apps started from the launcher, not reaped yet.
    pub children: Vec<(os::Pid, String)>,
    /// Launches that have not shown a window yet (ADR 0148).
    pub launches: crate::launch_timer::LaunchTimer,
    /// Windows seen, to log new ones and to bring the launcher back when
    /// the last one goes.
    windows: BTreeSet<u32>,
    /// The open windows the launcher lists (ID, title, app ID).
    window_list: Vec<(u32, String, String)>,
    pub ready: bool,
    mru: Mru,
    last_active: Option<WindowId>,
    /// Where the window being dragged would snap.
    snap: Option<Zone>,
    settings_path: Option<String>,
    settings_win: Option<SettingsWin>,
    pub info: SystemInfo,
    /// In-flight async `apt-get` desktop install/remove job.
    desktop_job: Option<DesktopJob>,
    /// True when the settings window needs a redraw on the next `sync`.
    settings_dirty: bool,
    /// Queued session switch ready for the compositor main loop.
    pending_switch: Option<PendingSwitch>,
    mixer: Option<Mixer>,
    pub bus: Option<SessionBus>,
    next_status_ms: u64,
    /// Internal events of windows the desktop does not draw (Windows apps'
    /// surfaces, ADR 0136), for their owner.
    pub foreign: Vec<InternalEvent>,
    /// The program that runs an app as the desktop's user (`--app-user`,
    /// ADR 0218), for the apps that run so
    /// ([`poly_shell::apps::runs_as_user`]).
    pub app_user: Option<String>,
    /// Since when an empty desktop waits for a running app's next window
    /// before it shows the launcher ([`desktop::launcher_reopen`]).
    launcher_wait: Option<u64>,
}

/// Seconds on the wall clock.
pub fn realtime_secs() -> i64 {
    os::realtime_secs()
}

fn now_ms() -> u64 {
    os::monotonic_ns() / 1_000_000
}

/// Where the settings live: `$XDG_CONFIG_HOME/poly/shell.conf`, else
/// `$HOME/.config/poly/shell.conf`, else `/root/.config/...` for root.
pub fn settings_path() -> String {
    let base = poly_rt::env::var("XDG_CONFIG_HOME").map(String::from).unwrap_or_else(|| {
        let home = poly_rt::env::var("HOME").unwrap_or("/root");
        fs::join(home, ".config")
    });
    fs::join(&fs::join(&base, "poly"), "shell.conf")
}

/// Write `text` to `path`: a temporary file, synced, renamed into place.
fn save_file(path: &str, text: &str) -> poly_rt::Result<()> {
    if let Some((dir, _)) = path.rsplit_once('/')
        && !dir.is_empty()
    {
        fs::create_dir_all(dir)?;
    }
    let tmp = format!("{path}.tmp");
    let f = fs::File::create(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    fs::rename(&tmp, path)?;
    // The rename too must reach the disk before anyone pulls the plug.
    poly_rt::sys::sync();
    Ok(())
}

impl Desktop {
    /// The desktop on `server`'s output: the shell with the apps and the
    /// font, the input devices, the settings read and applied, the mixer,
    /// the session bus.
    pub fn new(
        o: &Options<'_>,
        server: &mut Server,
        keymap: os::SharedKeymap,
        fonts: poly_shell::draw::Fonts,
    ) -> Desktop {
        let (lw, lh) = server.scene().logical_size();
        let apps = desktop::installed_apps();
        let title_font = fonts.sans;
        let mut shell = Shell::new(lw, lh, apps, poly_shell::draw::Text::with_fonts(fonts));
        if o.launcher {
            shell.show_launcher_at_start();
        }
        desktop::load_wallpapers(&mut shell);
        shell.set_icon_files(Box::new(desktop::DiskIcons));
        if let Some(f) = title_font {
            // Window titles in the shell's font, 12 pixels as Windows 11's.
            server.scene_mut().set_text(Box::new(poly_shell::draw::TitleFont::new(f, 12.0, 16)));
        }
        // The settings: read, the command line's choices first.
        let settings_path = o.settings.clone().unwrap_or_else(settings_path);
        let (mut settings, saved) = match fs::read_to_string(&settings_path) {
            Ok(text) => {
                println!("poly-compositor: settings read from {settings_path}");
                (Settings::parse(&text), true)
            }
            Err(_) => (Settings::default(), false),
        };
        if let Some(k) = o.keymap {
            settings.keyboard = k.into();
        }
        if let Some(s) = o.scale {
            settings.scale = s;
        }
        let layout = poly_input::layout::by_name(&settings.keyboard).unwrap_or(&poly_input::layout::US);
        match desktop::keymap_file(o.dir, layout) {
            Ok(k) => keymap.set(Some(k)),
            Err(e) => eprintln!("poly-compositor: keymap: {e}"),
        }
        let mixer = match Mixer::open("/dev/snd/controlC0") {
            Ok(m) => {
                if saved {
                    // The volume saved last time.
                    if let Err(e) = m.set_volume(settings.volume).and_then(|()| m.set_muted(settings.muted).or(Ok(())))
                    {
                        eprintln!("poly-compositor: the mixer: {e}");
                    }
                } else if let Ok((v, muted)) = m.read() {
                    // Nothing saved yet: the card's own volume stays.
                    (settings.volume, settings.muted) = (v, muted);
                }
                Some(m)
            }
            Err(e) => {
                println!("poly-compositor: no mixer ({e}): the ridge shows no volume");
                None
            }
        };
        let bus = match SessionBus::open(o.dir, &[dn::NAME]) {
            Ok(b) => {
                println!("poly-compositor: session bus on {} ({} served)", b.address(), dn::NAME);
                Some(b)
            }
            Err(e) => {
                eprintln!("poly-compositor: no session bus: {e}");
                None
            }
        };
        if settings.scale != server.output().scale {
            let out = OutputConfig { scale: settings.scale, ..server.output().clone() };
            server.set_output(out);
            let (lw, lh) = server.scene().logical_size();
            shell.resize(lw, lh);
        }
        let (w, h) = (server.output().width, server.output().height);
        if let Some((rw, rh)) = settings.resolution
            && (rw, rh) != (w, h)
        {
            println!(
                "poly-compositor: resolution {rw}x{rh} asked for; {} stays at {w}x{h} (modes come with KMS)",
                o.fb_name
            );
        }
        shell.set_settings(settings);
        if shell.settings().theme == "light" {
            server.scene_mut().set_theme(Theme::LIGHT);
        }
        let input = evdev::Evdev::open_all();
        let names: Vec<String> =
            input.devices.iter().map(|d| format!("{} ({:?})", d.name, d.translator.kind)).collect();
        println!(
            "poly-compositor: desktop on {} ({w}x{h}, scale {}), keymap {}, {} input device(s): {}",
            o.fb_name,
            server.output().scale,
            layout.name,
            names.len(),
            names.join(", ")
        );
        println!("poly-compositor: {} app(s) in the launcher", shell.apps().len());
        server.set_seat_capabilities(input.capabilities());
        server.scene_mut().set_placement(Placement::Centered);
        server.scene_mut().set_reserved_top(shell.reserved_top());
        let (lw, lh) = server.scene().logical_size();
        // The middle of the screen until the pointer moves.
        server.handle_input(InputEvent::PointerMotionAbsolute {
            time: 0,
            x: Fixed::from_int(lw / 2),
            y: Fixed::from_int(lh / 2),
        });
        server.set_cursor_visible(true);
        server.scene_mut().damage_all();
        let mut d = Desktop {
            app_user: None,
            launcher_wait: None,
            shell,
            input,
            shortcuts: desktop::Shortcuts::default(),
            layout,
            keymap,
            dir: o.dir.to_string(),
            shell_button: false,
            children: Vec::new(),
            launches: Default::default(),
            windows: BTreeSet::new(),
            window_list: Vec::new(),
            ready: false,
            mru: Mru::default(),
            last_active: None,
            snap: None,
            settings_path: Some(settings_path),
            settings_win: None,
            info: SystemInfo::default(),
            desktop_job: None,
            settings_dirty: false,
            pending_switch: None,
            mixer,
            bus,
            next_status_ms: 0,
            foreign: Vec::new(),
        };
        d.info = d.system_info(server);
        d.shell.set_sound_card(d.info.sound.clone());
        d
    }

    /// What the About page shows.
    fn system_info(&self, server: &Server) -> SystemInfo {
        let (sys, release, version, machine) = status::uname();
        let cpu = fs::read_to_string("/proc/cpuinfo").map(|t| status::cpu_model(&t)).unwrap_or_default();
        let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let (memory_kib, memory_available_kib) = (status::mem_total_kib(&meminfo), status::mem_available_kib(&meminfo));
        let o = server.output();
        SystemInfo {
            os: format!("Poly {}", env!("CARGO_PKG_VERSION")),
            kernel: format!("{sys} {release} {version}").trim().to_string(),
            machine,
            cpu,
            memory_kib,
            memory_available_kib,
            display: (o.width, o.height),
            modes: vec![(o.width, o.height)],
            sound: self.mixer.as_ref().map(|m| if m.card.is_empty() { "sound card 0".into() } else { m.card.clone() }),
            network: status::describe(self.shell.network()),
            session_bus: self.bus.as_ref().map_or_else(|| "none".into(), SessionBus::address),
            desktop: Self::probe_desktops(),
        }
    }

    fn read_session_entries() -> Vec<(String, String)> {
        let mut owned: Vec<(String, String)> = Vec::new();
        let wayland_files = [
            "gnome.desktop",
            "gnome-wayland.desktop",
            "plasma.desktop",
            "plasmawayland.desktop",
            "weston.desktop",
            "sway.desktop",
        ];
        for name in wayland_files {
            let path = format!("{}/{name}", poly_session::WAYLAND_SESSIONS_DIR);
            if let Ok(text) = fs::read_to_string(&path) {
                owned.push((String::from(name), text));
            }
        }
        let x11_files = ["xfce.desktop", "xfce4.desktop"];
        for name in x11_files {
            let path = format!("{}/{name}", poly_session::XSESSIONS_DIR);
            if let Ok(text) = fs::read_to_string(&path) {
                owned.push((format!("xsessions/{name}"), text));
            }
        }
        owned
    }

    fn probe_desktops() -> poly_shell::settings_ui::DesktopSettingsState {
        let owned = Self::read_session_entries();
        let refs: Vec<(&str, &str)> = owned.iter().map(|(n, t)| (n.as_str(), t.as_str())).collect();
        poly_shell::settings_ui::DesktopSettingsState::with_probed_sessions(poly_session::POLY_SESSION_ID, &refs)
    }

    fn refresh_desktops(&mut self) {
        let owned = Self::read_session_entries();
        let refs: Vec<(&str, &str)> = owned.iter().map(|(n, t)| (n.as_str(), t.as_str())).collect();
        self.info.desktop.refresh_from_probed(&refs);
    }

    /// Take a queued desktop session switch for the main loop to execute.
    pub fn take_pending_switch(&mut self) -> Option<PendingSwitch> {
        self.pending_switch.take()
    }

    /// Record the outcome of a direct session switch and redraw Settings.
    pub fn finish_switch_return(&mut self, msg: String, is_error: bool, server: &mut Server) {
        self.info.desktop.set_active(poly_session::POLY_SESSION_ID);
        self.info.desktop.pending_switch = None;
        self.info.desktop.set_status(msg, is_error);
        self.draw_settings(server);
    }

    /// An input event: window management keys, the launcher's hotkeys and
    /// keys, the shell's presses, the rest to the server. Returns an app
    /// to start.
    pub fn route(&mut self, ev: InputEvent, server: &mut Server) -> Option<poly_shell::App> {
        // A consent prompt (ADR 0222) takes every key and click: no app sees them while it
        // shows, so only the person at the real keyboard and pointer answers it.
        if self.shell.consent_open() && self.consent_input(&ev, server) {
            return None;
        }
        match ev {
            InputEvent::Key { key, pressed, .. } => {
                // A shortcut being recorded takes every key first (and the
                // releases of the keys it took), ADR 0129.
                if let Some(k) = u16::try_from(key).ok().and_then(poly_input::keycode::key)
                    && let Some((redraw, change)) = self.shell.shortcut_key(k, pressed, self.layout)
                {
                    match change {
                        Some(c) => self.apply_change(c, server),
                        None if redraw => self.draw_settings(server),
                        None => {}
                    }
                    return None;
                }
                let (depressed, _) = server.modifiers();
                let hit = self.shortcuts.key(
                    self.shell.shortcuts(),
                    key,
                    pressed,
                    depressed,
                    self.layout,
                    self.shell.switcher_open(),
                );
                let is_modifier = matches!(key, 29 | 97 | 42 | 54 | 56 | 100 | 125 | 126);
                match hit {
                    Some(Hit::Launcher) => {
                        // A tapped modifier's release reaches the clients
                        // (they saw it go down); a combination is the shell's.
                        if is_modifier {
                            server.handle_input(ev);
                        }
                        self.shell.toggle_launcher();
                        let shown = self.shell.launcher().is_visible();
                        println!("poly-compositor: launcher {}", if shown { "shown" } else { "hidden" });
                        return None;
                    }
                    Some(h @ (Hit::Files | Hit::Terminal)) => {
                        // Poly's own apps (ADR 0134): started as the
                        // launcher starts them.
                        if !pressed {
                            server.handle_input(ev);
                        }
                        let program = if h == Hit::Files { apps::FILES } else { apps::TERMINAL };
                        return apps::builtins()
                            .into_iter()
                            .find(|a| a.argv.first().map(String::as_str) == Some(program));
                    }
                    Some(h) => {
                        // Releasing a modifier reaches the clients (the
                        // modifier goes); the rest is the compositor's.
                        if !pressed {
                            server.handle_input(ev);
                        }
                        self.wm_key(h, server);
                        return None;
                    }
                    None => {}
                }
                // Escape closes the notification history (the clients do
                // not see it).
                if pressed && self.shell.history_open() && key == 1 {
                    self.shell.overlay_key(Key::Escape);
                    return None;
                }
                // Typing on the empty desktop opens the launcher with what was
                // typed: the first letter is its query's first, not lost.
                if pressed
                    && !self.shell.launcher().is_visible()
                    && !server.scene().windows().iter().any(|w| w.is_visible())
                {
                    let (depressed, locked) = server.modifiers();
                    if let Some(Key::Char(c)) = desktop::launcher_key(key, depressed, locked, self.layout) {
                        self.shell.type_on_desktop(c);
                        println!("poly-compositor: launcher shown (typed on the desktop)");
                        println!("poly-compositor: launcher query {:?}", self.shell.launcher().query());
                        return None;
                    }
                }
                server.handle_input(ev);
                if pressed && self.shell.launcher().is_visible() {
                    let (depressed, locked) = server.modifiers();
                    if let Some(k) = desktop::launcher_key(key, depressed, locked, self.layout) {
                        let before = self.shell.launcher().query().to_string();
                        let app = self.shell.key(k);
                        if self.shell.launcher().query() != before {
                            println!("poly-compositor: launcher query {:?}", self.shell.launcher().query());
                        }
                        return app;
                    }
                }
                None
            }
            InputEvent::PointerButton { button: BTN_LEFT, pressed, .. } => {
                let (x, y) = server.pointer();
                if pressed {
                    match self.shell.press(x.floor(), y.floor()) {
                        Press::Taken => {
                            self.shell_button = true;
                            return None;
                        }
                        Press::Launch(app) => {
                            self.shell_button = true;
                            return Some(app);
                        }
                        Press::Switch(w) => {
                            self.shell_button = true;
                            self.switch_to(w, server);
                            return None;
                        }
                        Press::Settings(page) => {
                            self.shell_button = true;
                            self.open_settings(page, server);
                            return None;
                        }
                        Press::Power(poly_shell::Power::LogOut) => {
                            self.shell_button = true;
                            self.log_out(server);
                            return None;
                        }
                        Press::Power(action) => {
                            self.shell_button = true;
                            desktop::power(action);
                            return None;
                        }
                        Press::NotMine => {}
                    }
                } else if core::mem::take(&mut self.shell_button) {
                    self.shell.release();
                    return None;
                }
                let moving = server.moving_window();
                server.handle_input(ev);
                if !pressed
                    && let Some(w) = moving
                    && server.moving_window().is_none()
                {
                    // A drag ended: snap where the preview showed.
                    if let Some(zone) = self.snap.take() {
                        self.place(w, zone, server);
                    }
                    self.shell.set_snap_preview(None);
                }
                None
            }
            InputEvent::PointerMotion { .. } | InputEvent::PointerMotionAbsolute { .. } => {
                server.handle_input(ev);
                let (x, y) = server.pointer();
                let (x, y) = (x.floor(), y.floor());
                // While a window is dragged the ridge's panels stay shut.
                if server.moving_window().is_none() {
                    self.shell.pointer_motion(x, y);
                }
                if server.moving_window().is_some() {
                    let work = server.scene().work_area();
                    self.snap = if self.shell.settings().snaps().1 { wm::zone_at(x, y, work) } else { None };
                    self.shell.set_snap_preview(self.snap.map(|z| wm::zone_rect(z, work)));
                } else if self.snap.take().is_some() {
                    self.shell.set_snap_preview(None);
                }
                None
            }
            _ => {
                server.handle_input(ev);
                None
            }
        }
    }

    /// Input while a consent prompt shows: keys and buttons are the prompt's (true: taken), the
    /// pointer moves as ever.
    fn consent_input(&mut self, ev: &InputEvent, server: &mut Server) -> bool {
        use poly_shell::consent::PromptKey;
        match *ev {
            InputEvent::Key { key, pressed, .. } => {
                if pressed {
                    let k = match key {
                        28 | 96 => Some(PromptKey::Enter),
                        1 => Some(PromptKey::Escape),
                        15 | 103 | 105 | 106 | 108 => Some(PromptKey::Toggle),
                        _ => None,
                    };
                    if let Some(k) = k {
                        self.shell.consent_key(k);
                    }
                }
                true
            }
            InputEvent::PointerButton { button, pressed, .. } => {
                if pressed && button == BTN_LEFT {
                    let (x, y) = server.pointer();
                    self.shell.consent_press(x.floor(), y.floor());
                }
                true
            }
            InputEvent::PointerAxis { .. } => true,
            _ => false,
        }
    }

    /// Snap window `w` to `zone`.
    fn place(&mut self, w: WindowId, zone: Zone, server: &mut Server) {
        let work = server.scene().work_area();
        let r = wm::zone_rect(zone, work);
        if zone == Zone::Full {
            server.set_maximized(w, true);
        } else {
            server.tile_window(w, r);
        }
        println!("poly-compositor: window {} snapped {zone:?} to {},{} {}x{}", w.0, r.x, r.y, r.width, r.height);
    }

    /// Switch to window `w`: shown if minimized, raised, focused.
    fn switch_to(&mut self, w: WindowId, server: &mut Server) {
        server.activate_window(w);
        let title = server.scene().window(w).map(|win| win.title().to_string()).unwrap_or_default();
        println!("poly-compositor: switched to {title:?}");
    }

    /// The switcher's entries: the managed windows, most recently used
    /// first, with thumbnails.
    fn switcher_entries(&mut self, server: &Server) -> Vec<Entry> {
        let infos = server.managed_windows();
        let ids: Vec<WindowId> = infos.iter().rev().map(|i| i.window).collect();
        let order = self.mru.order(&ids);
        order
            .into_iter()
            .filter_map(|id| {
                let info = infos.iter().find(|i| i.window == id)?;
                let content = server.scene().window(id)?.content();
                Some(Entry {
                    window: id,
                    title: info.title.clone(),
                    app_id: info.app_id.clone(),
                    minimized: info.minimized,
                    thumb: thumbnail(content, 200, 124, 0x20_20_20),
                })
            })
            .collect()
    }

    fn wm_key(&mut self, action: Hit, server: &mut Server) {
        match action {
            Hit::Launcher => self.shell.toggle_launcher(),
            Hit::SwitchStart { backward } => {
                let entries = self.switcher_entries(server);
                if !entries.is_empty() {
                    let names: Vec<&str> = entries.iter().map(|e| e.title.as_str()).collect();
                    println!("poly-compositor: switcher open: {names:?}");
                    self.shell.open_switcher(entries, backward);
                }
            }
            Hit::SwitchStep { forward } => self.shell.switcher_step(forward),
            Hit::SwitchCommit => {
                if let Some(w) = self.shell.switcher_commit() {
                    self.switch_to(w, server);
                }
            }
            Hit::SwitchCancel => self.shell.switcher_cancel(),
            Hit::Close => {
                if let Some(w) = server.active_window() {
                    server.request_close(w);
                }
            }
            Hit::Place(_) if !self.shell.settings().snaps().0 => {}
            Hit::Place(arrow) => {
                let Some(w) = server.active_window() else { return };
                let Some(info) = server.managed_windows().into_iter().find(|i| i.window == w) else { return };
                let work = server.scene().work_area();
                let placed = match (info.maximized, info.tiled.and_then(|t| wm::zone_of(t, work))) {
                    (true, _) => Placed::Maximized,
                    (_, Some(z)) => Placed::Tiled(z),
                    _ => Placed::Floating,
                };
                match wm::arrow(placed, arrow) {
                    Action::Tile(z) => self.place(w, z, server),
                    Action::Maximize => server.set_maximized(w, true),
                    Action::Restore => server.restore_window(w),
                    Action::Minimize => server.minimize_window(w),
                }
            }
            Hit::Settings => self.open_settings(Page::Home, server),
            Hit::Notifications => self.shell.toggle_history(),
            // Started by `route`, which returns them as apps.
            Hit::Files | Hit::Terminal => {}
        }
    }

    /// The system menu's Log Out: the session ends without a login screen
    /// (Poly has none): every app is asked to close and then stopped, the
    /// settings window closes, and the desktop is empty again with the
    /// launcher on it.
    fn log_out(&mut self, server: &mut Server) {
        if let Some(win) = self.settings_win.take() {
            server.remove_internal_window(win.id);
            self.shell.settings_window.recorder.stop();
        }
        println!("poly-compositor: log out: closing {} window(s)", server.managed_windows().len());
        for w in server.managed_windows() {
            server.request_close(w.window);
        }
        for (pid, _) in &self.children {
            os::terminate(*pid);
        }
        self.shell.close_panel();
    }

    /// Where the settings are kept, if they are.
    pub fn settings_file(&self) -> Option<&str> {
        self.settings_path.as_deref()
    }

    /// The installed app with this ID, for a program that asks to have it
    /// started (Files' Applications folder, ADR 0175). An ID the shell does
    /// not know is an app installed since the desktop started: the apps
    /// are read again, so the launcher has it from then on too.
    pub fn app_by_id(&mut self, id: &str) -> Option<poly_shell::App> {
        if self.shell.app_by_id(id).is_none() {
            self.shell.set_catalog(desktop::installed_apps());
        }
        self.shell.app_by_id(id).cloned()
    }

    /// Read the installed apps again (the installer added one, ADR 0173):
    /// the launcher offers them from now on. Returns how many there are.
    pub fn rescan_apps(&mut self) -> usize {
        let apps = desktop::installed_apps();
        let count = apps.len();
        self.shell.set_catalog(apps);
        count
    }

    /// An app the launcher started that is the shell's own.
    pub fn open_internal(&mut self, app: &poly_shell::App, server: &mut Server) -> bool {
        match app.internal() {
            _ if app.window().is_some() => {
                if let Some(id) = app.window() {
                    self.switch_to(WindowId(id), server);
                }
            }
            Some(poly_shell::apps::SETTINGS) => self.open_settings(Page::Home, server),
            Some(poly_shell::apps::NOTIFICATIONS) => self.shell.toggle_history(),
            Some(_) => {}
            None => return false,
        }
        true
    }

    // -----------------------------------------------------------------
    // The settings window.

    fn open_settings(&mut self, page: Page, server: &mut Server) {
        self.shell.settings_window.open_at(page);
        match &self.settings_win {
            Some(w) => {
                let id = w.id;
                server.activate_window(id);
            }
            None => {
                use poly_shell::theme::settings as t;
                let (lw, lh) = server.scene().logical_size();
                let size = (t::WIDTH.min(lw.saturating_sub(40)).max(1), t::HEIGHT.min(lh.saturating_sub(80)).max(1));
                let id = server.add_internal_window("Settings", "poly.settings", size.0, size.1);
                self.settings_win = Some(SettingsWin { id, size });
                println!("poly-compositor: settings window opened");
            }
        }
        self.draw_settings(server);
    }

    fn draw_settings(&mut self, server: &mut Server) {
        let Some(w) = &self.settings_win else { return };
        let s = server.output().scale;
        let (lw, lh) = w.size;
        let (bw, bh) = s.buffer_size(lw, lh);
        if bw <= 0 || bh <= 0 {
            return;
        }
        let mut fb = MemoryFramebuffer::new(bw as u32, bh as u32);
        self.shell.draw_settings(&mut fb, lw, lh, s, &self.info, realtime_secs());
        server.set_internal_pixels(w.id, fb.width_px(), fb.height_px(), fb.pixels(), None);
    }

    /// Events of the internal windows.
    fn internal_events(&mut self, server: &mut Server) {
        for ev in server.take_internal_events() {
            let mine = self.settings_win.as_ref().is_some_and(|w| Some(w.id) == internal_window(&ev));
            if !mine {
                self.foreign.push(ev);
                continue;
            }
            let Some(win) = &self.settings_win else { continue };
            let (id, (w, h)) = (win.id, win.size);
            let utc = realtime_secs();
            let (redraw, change) = match ev {
                InternalEvent::Motion { window, x, y } if window == id => {
                    self.shell.settings_motion(x, y, w, h, &self.info, utc)
                }
                InternalEvent::Leave(window) if window == id => (self.shell.settings_window.leave(), None),
                InternalEvent::Button { window, x, y, button: BTN_LEFT, pressed } if window == id => {
                    self.shell.settings_button(x, y, pressed, w, h, &self.info, utc)
                }
                InternalEvent::Key { window, key, pressed: true } if window == id => {
                    // Typing searches the settings, Up and Down step pages.
                    let (depressed, locked) = server.modifiers();
                    match desktop::launcher_key(key, depressed, locked, self.layout) {
                        Some(k) => (self.shell.settings_key(k), None),
                        None => (false, None),
                    }
                }
                InternalEvent::Resize { window, width, height } if window == id => {
                    if let Some(sw) = &mut self.settings_win {
                        sw.size = (width, height);
                    }
                    (true, None)
                }
                InternalEvent::Close(window) if window == id => {
                    server.remove_internal_window(id);
                    // A shortcut being recorded stops with the window.
                    self.shell.settings_window.recorder.stop();
                    self.settings_win = None;
                    println!("poly-compositor: settings window closed");
                    continue;
                }
                _ => (false, None),
            };
            if let Some(c) = change {
                self.apply_change(c, server);
            } else if redraw {
                self.draw_settings(server);
            }
        }
    }

    /// Apply a settings change: the shell's part, then the system's
    /// (keymap, mixer, output), save the file, draw the window again.
    fn apply_change(&mut self, change: Change, server: &mut Server) {
        match &change {
            Change::SwitchDesktop(target) => {
                self.handle_switch_desktop(target, server);
                self.draw_settings(server);
                return;
            }
            Change::InstallDesktop(target) => {
                self.start_desktop_job(target, JobKind::Install);
                self.draw_settings(server);
                return;
            }
            Change::RemoveDesktop(target) => {
                self.start_desktop_job(target, JobKind::Remove);
                self.draw_settings(server);
                return;
            }
            Change::CancelDesktopJob(target) => {
                self.cancel_desktop_job(target);
                self.draw_settings(server);
                return;
            }
            _ => {}
        }
        if !self.shell.apply(&change) {
            self.draw_settings(server);
            return;
        }
        match &change {
            Change::SwitchDesktop(_)
            | Change::InstallDesktop(_)
            | Change::RemoveDesktop(_)
            | Change::CancelDesktopJob(_) => {}
            // The window manager reads these from the settings when it acts.
            Change::Tiling(_) | Change::SnapKeys(_) | Change::SnapDrag(_) => {}
            Change::Theme(t) => {
                let theme = if t == "light" { Theme::LIGHT } else { Theme::NEUTRAL };
                server.scene_mut().set_theme(theme);
                server.scene_mut().damage_all();
            }
            Change::Keyboard(name) => {
                if let Some(layout) = poly_input::layout::by_name(name) {
                    match desktop::keymap_file(&self.dir, layout) {
                        Ok(k) => {
                            if let Some((old, _)) = self.keymap.replace(Some(k)) {
                                os::close(old);
                            }
                            server.keymap_changed();
                            self.layout = layout;
                            println!("poly-compositor: keymap {}", layout.name);
                        }
                        Err(e) => eprintln!("poly-compositor: keymap: {e}"),
                    }
                }
            }
            Change::Volume(v) => {
                if let Some(m) = &self.mixer {
                    match m.set_volume(*v) {
                        Ok(()) => println!("poly-compositor: volume {v}"),
                        Err(e) => eprintln!("poly-compositor: the mixer: {e}"),
                    }
                }
                self.read_mixer();
            }
            Change::Muted(muted) => {
                if let Some(m) = &self.mixer {
                    let _ = m.set_muted(*muted);
                    println!("poly-compositor: {}", if *muted { "muted" } else { "unmuted" });
                }
                self.read_mixer();
            }
            Change::Scale(s) => {
                let out = OutputConfig { scale: *s, ..server.output().clone() };
                server.set_output(out);
                let (lw, lh) = server.scene().logical_size();
                self.shell.resize(lw, lh);
                // The settings window fits the new logical screen (a 720
                // pixel tall window does not fit 533 logical rows).
                if let Some(sw) = &mut self.settings_win {
                    use poly_shell::theme::settings as t;
                    let size = (t::WIDTH.min(lw - 40), t::HEIGHT.min(lh - 80));
                    if server.resize_internal_window(sw.id, size.0, size.1) {
                        sw.size = size;
                    }
                }
                server.scene_mut().damage_all();
                println!("poly-compositor: scale {s}");
            }
            Change::Resolution(w, h) => {
                let o = server.output();
                if (o.width, o.height) != (*w, *h) {
                    println!("poly-compositor: resolution {w}x{h} saved; it applies when the display can change modes");
                }
            }
            Change::Wallpaper(w) => println!("poly-compositor: wallpaper {w}"),
            Change::Shortcut(a, c) => println!("poly-compositor: shortcut {} is {}", a.id(), c.to_text()),
            Change::ResetShortcut(a) => println!("poly-compositor: shortcut {} back to its default", a.id()),
            Change::ResetShortcuts => println!("poly-compositor: every shortcut back to its default"),
            Change::TimeZone(z) => {
                let t = realtime_secs();
                self.shell.set_time(t, self.shell.local_offset(t));
                println!("poly-compositor: time zone {z}");
            }
        }
        self.save_settings();
        self.draw_settings(server);
    }

    fn start_desktop_job(&mut self, target: &str, kind: JobKind) {
        if self.desktop_job.is_some() {
            self.info.desktop.set_status(String::from("Another desktop operation is already running"), true);
            return;
        }
        let Some(row) = self.info.desktop.row(target) else {
            self.info.desktop.set_status(format!("Unknown desktop {target}"), true);
            return;
        };
        let fallback_state = row.state;
        let desktop_name = row.name.clone();
        let plan = match self.info.desktop.plan_package_action(target, kind == JobKind::Install) {
            Ok(p) => p,
            Err(err) => {
                self.info.desktop.fail_job(target, &format!("Cannot start operation: {err:?}"), fallback_state);
                return;
            }
        };
        // Check for apt-get on disk before spawning so minimal initramfs images
        // report an actionable message instead of an opaque spawn error.
        if fs::metadata(desktop_job::APT_GET).is_err() {
            self.info.desktop.fail_job(
                target,
                "apt-get not available on this image (boot with Debian root disk: xtask desktop --chromium)",
                fallback_state,
            );
            return;
        }
        let (read_fd, write_fd) = match os::pipe() {
            Ok(p) => p,
            Err(e) => {
                self.info.desktop.fail_job(target, &format!("Cannot create output pipe: {e}"), fallback_state);
                return;
            }
        };
        let _ = os::set_nonblocking(read_fd, true);
        let argv = desktop_job::build_apt_command(&plan, kind);
        let env = desktop_job::apt_env();
        println!("poly-compositor: desktop {:?} command: {}", kind, argv.join(" "));
        let pid = match os::spawn_piped(&argv, &env, write_fd, write_fd) {
            Ok(pid) => {
                os::close(write_fd);
                pid
            }
            Err(e) => {
                os::close(write_fd);
                os::close(read_fd);
                self.info.desktop.fail_job(target, &format!("Failed to start apt-get: {e}"), fallback_state);
                return;
            }
        };
        let stage = match kind {
            JobKind::Install => {
                if plan.offline_ready {
                    "Installing from offline cache…"
                } else {
                    "Starting package update…"
                }
            }
            JobKind::Remove => "Removing packages…",
        };
        match kind {
            JobKind::Install => self.info.desktop.begin_install(target, stage),
            JobKind::Remove => self.info.desktop.begin_remove(target, stage),
        }
        self.desktop_job = Some(DesktopJob {
            desktop_id: target.to_string(),
            desktop_name,
            kind,
            fallback_state,
            pid,
            pipe_fd: read_fd,
            buf: Vec::new(),
            percent: 0,
            stage: stage.to_string(),
            tracker: desktop_job::AptProgressTracker::new(kind),
            last_error: None,
            cancelled: false,
            pipe_eof: false,
        });
    }

    fn cancel_desktop_job(&mut self, target: &str) {
        let Some(job) = &mut self.desktop_job else { return };
        if job.desktop_id != target {
            return;
        }
        job.cancelled = true;
        job.stage = String::from("Cancelling…");
        os::terminate(job.pid);
        self.info.desktop.update_job_progress(target, None, "Cancelling…");
    }

    fn drain_desktop_job_pipe(&mut self) {
        let Some(job) = &mut self.desktop_job else { return };
        if job.pipe_fd < 0 || job.pipe_eof {
            return;
        }
        let mut chunk = [0u8; 4096];
        let mut updated = false;
        loop {
            match os::read_nonblock(job.pipe_fd, &mut chunk) {
                Ok(Some(0)) => {
                    job.pipe_eof = true;
                    break;
                }
                Ok(Some(n)) => {
                    job.buf.extend_from_slice(&chunk[..n]);
                    if n < chunk.len() {
                        break;
                    }
                }
                Ok(None) | Err(_) => break,
            }
        }
        for line in desktop_job::take_lines(&mut job.buf) {
            println!("poly-compositor: apt: {line}");
            if let Some(progress) = job.tracker.feed(&line) {
                if let Some(err) = progress.error {
                    job.last_error = Some(err);
                }
                if let Some(pct) = progress.percent {
                    job.percent = pct;
                    updated = true;
                }
                if let Some(stage) = progress.stage {
                    job.stage = stage;
                    updated = true;
                }
            }
        }
        if updated && !job.cancelled {
            let (id, pct, stage) = (job.desktop_id.clone(), job.percent, job.stage.clone());
            self.info.desktop.update_job_progress(&id, Some(pct), &stage);
            self.settings_dirty = true;
        }
    }

    fn reap_desktop_job(&mut self) {
        let Some(pid) = self.desktop_job.as_ref().map(|j| j.pid) else { return };
        let Some(status) = os::try_wait(pid) else { return };
        // Drain final buffered output before finalizing.
        self.drain_desktop_job_pipe();
        let Some(mut job) = self.desktop_job.take() else { return };
        // Parse any trailing unterminated line (e.g. final error message without '\n').
        if !job.buf.is_empty() {
            let tail = String::from_utf8_lossy(&job.buf).trim().to_string();
            if !tail.is_empty() {
                println!("poly-compositor: apt: {tail}");
                if let Some(progress) = job.tracker.feed(&tail)
                    && let Some(err) = progress.error
                {
                    job.last_error = Some(err);
                }
            }
        }
        if job.cancelled {
            self.refresh_desktops();
            self.info.desktop.set_status(format!("Cancelled {} operation", job.desktop_name), false);
            self.settings_dirty = true;
            return;
        }
        if status == 0 {
            // Flush newly installed/removed packages and session files to disk immediately.
            poly_rt::sys::sync();
            self.refresh_desktops();
            match job.kind {
                JobKind::Install => {
                    let usable = self.info.desktop.row(&job.desktop_id).is_some_and(|r| r.is_usable());
                    if usable {
                        self.info
                            .desktop
                            .set_status(format!("{} installed — click Switch now to launch", job.desktop_name), false);
                    } else {
                        self.info.desktop.set_status(
                            format!("{} packages installed, but no valid session entry was found", job.desktop_name),
                            true,
                        );
                    }
                }
                JobKind::Remove => {
                    self.info.desktop.set_status(format!("{} removed", job.desktop_name), false);
                }
            }
        } else {
            let msg = desktop_job::classify_apt_error(status, job.last_error.as_deref(), job.kind);
            self.info.desktop.fail_job(&job.desktop_id, &msg, job.fallback_state);
        }
        self.settings_dirty = true;
    }

    fn handle_switch_desktop(&mut self, target: &str, server: &mut Server) {
        let uid = os::getuid();
        let gid = uid;
        let home = poly_rt::env::var("HOME")
            .map(String::from)
            .unwrap_or_else(|| if uid == 0 { "/root".into() } else { "/home/poly".into() });
        let user = poly_rt::env::var("USER")
            .map(String::from)
            .unwrap_or_else(|| if uid == 0 { "root".into() } else { "poly".into() });
        let now_ns = os::monotonic_ns();
        let token = format!("sw-{uid}-{now_ns:x}");
        let req = match self.info.desktop.request_switch_now(uid, gid, &user, &home, target, now_ns, &token) {
            Ok(r) => r,
            Err(err) => {
                self.info.desktop.set_status(format!("Cannot switch to {target}: {err:?}"), true);
                return;
            }
        };
        let prefs = poly_session::SharedUserPrefs::from_poly_shell_conf(&self.shell.settings().to_text());
        let sync_plan = poly_session::build_sync_plan(target, &home, &prefs, &[]);
        for file in &sync_plan.files {
            if let Err(e) = save_file(&file.path, &file.content) {
                eprintln!("poly-compositor: prefs sync {}: {e}", file.path);
            }
        }
        // Build registry from real .desktop files on disk (falling back to UI rows for tests).
        let owned = Self::read_session_entries();
        let reg = if owned.is_empty() {
            self.info.desktop.to_registry()
        } else {
            let refs: Vec<(&str, &str)> = owned.iter().map(|(n, t)| (n.as_str(), t.as_str())).collect();
            poly_session::catalog::registry_from_catalog(&refs)
        };
        let Some(desc) = reg.get(target).filter(|s| s.available) else {
            self.info.desktop.pending_switch = None;
            self.info.desktop.set_status(format!("Cannot switch to {target}: session entry not found"), true);
            return;
        };
        let mut handoff_path = req.handoff_path();
        let mut coord = poly_session::SwitchCoordinator::new();
        let open_ids: Vec<String> = server.managed_windows().iter().map(|w| w.app_id.clone()).collect();
        if let Ok(steps) = coord.begin(req, &reg, open_ids, false) {
            for step in steps {
                if let poly_session::SwitchStep::WriteHandoffToken { path, contents, .. } = step {
                    let _ = save_file(&path, &contents);
                    handoff_path = path;
                }
            }
        }
        poly_rt::sys::sync();
        self.pending_switch = Some(PendingSwitch {
            target_id: desc.id.clone(),
            target_name: desc.name.clone(),
            exec: desc.exec.clone(),
            kind: desc.kind,
            desktop_names: desc.current_desktop_env(),
            handoff_path,
            uid,
            gid,
            user,
            home,
        });
        println!("poly-compositor: quick-switch to {target} queued ({})", desc.exec.join(" "));
    }

    fn save_settings(&self) {
        let Some(path) = &self.settings_path else { return };
        match save_file(path, &self.shell.settings().to_text()) {
            Ok(()) => println!("poly-compositor: settings saved to {path}"),
            Err(e) => eprintln!("poly-compositor: {path}: {e}"),
        }
    }

    fn read_mixer(&mut self) {
        let v = self.mixer.as_ref().and_then(|m| m.read().ok());
        self.shell.set_volume(v);
    }

    // -----------------------------------------------------------------
    // Notifications on the bus.

    /// The descriptors to poll: the bus's, the mixer's, and any active
    /// desktop install/remove output pipe.
    pub fn poll_fds(&self) -> Vec<os::PollFd> {
        let mut v: Vec<os::PollFd> = Vec::new();
        if let Some(b) = &self.bus {
            v.extend(b.poll_fds().into_iter().map(|(fd, _)| os::PollFd::readable(fd)));
        }
        if let Some(m) = &self.mixer {
            v.push(os::PollFd::readable(m.fd()));
        }
        if let Some(job) = &self.desktop_job
            && job.pipe_fd >= 0
            && !job.pipe_eof
        {
            v.push(os::PollFd::readable(job.pipe_fd));
        }
        v
    }

    /// The polled descriptors of [`Desktop::poll_fds`] came back.
    pub fn polled(&mut self, fds: &[os::PollFd]) {
        let mut i = 0;
        if let Some(b) = &mut self.bus {
            let list = b.poll_fds();
            for (fd, conn) in list {
                let ready = fds.get(i).is_some_and(|p| p.fd == fd && p.revents != 0);
                i += 1;
                match (ready, conn) {
                    (true, None) => b.accept(),
                    (true, Some(id)) => b.readable(id),
                    _ => {}
                }
            }
        }
        if let Some(m) = &self.mixer {
            let ready = fds.get(i).is_some_and(|p| p.fd == m.fd() && p.revents != 0);
            i += 1;
            if ready && m.drain_events() {
                self.read_mixer();
                if self.settings_win.is_some()
                    && let Some((v, muted)) = self.shell.volume()
                {
                    // Another program changed it: the settings follow.
                    self.shell.apply(&Change::Volume(v));
                    self.shell.apply(&Change::Muted(muted));
                }
            }
        }
        if let Some(job) = &self.desktop_job
            && job.pipe_fd >= 0
            && !job.pipe_eof
            && fds.get(i).is_some_and(|p| p.fd == job.pipe_fd && p.revents != 0)
        {
            self.drain_desktop_job_pipe();
        }
        self.serve_notifications();
    }

    /// Method calls to `org.freedesktop.Notifications`, and the signals
    /// that are due.
    fn serve_notifications(&mut self) {
        let Some(bus) = &mut self.bus else { return };
        for call in bus.take_local() {
            let reply = match dn::parse(&call) {
                Ok(Request::Notify(n)) => {
                    let (app, summary) = (n.app_name.clone(), n.summary.clone());
                    let id = self.shell.notify(n);
                    println!("poly-compositor: notification {id} from {app}: {summary:?}");
                    dn::notify_reply(&call, id)
                }
                Ok(Request::Close(id)) => {
                    self.shell.close_notification(id, dn::reason::CLOSED);
                    poly_dbus::Message::method_return(&call, vec![])
                }
                Ok(Request::GetCapabilities) => dn::capabilities_reply(&call, &["body", "actions", "persistence"]),
                Ok(Request::GetServerInformation) => {
                    dn::server_information_reply(&call, "Poly Shell", "Poly", env!("CARGO_PKG_VERSION"))
                }
                Ok(Request::Introspect) => dn::introspect_reply(&call),
                Ok(Request::Ping) => poly_dbus::Message::method_return(&call, vec![]),
                Err(e) => *e,
            };
            if call.wants_reply() {
                bus.send_local(reply);
            }
        }
        for (id, reason) in self.shell.take_closed_notifications() {
            bus.send_local(dn::closed_signal(id, reason));
        }
        for (id, key) in self.shell.take_invoked_actions() {
            println!("poly-compositor: notification {id} action {key:?}");
            bus.send_local(dn::action_signal(id, &key));
        }
        bus.flush();
    }

    /// After events and requests: internal windows' events, the shell's
    /// damage to the scene, the keyboard to the launcher while it shows,
    /// the launcher back on an empty desktop, the status, new windows
    /// logged.
    /// The monotonic clock in milliseconds (the launch timer's).
    pub fn now_ms(&self) -> u64 {
        now_ms()
    }

    pub fn sync(&mut self, server: &mut Server) {
        self.internal_events(server);
        self.reap_desktop_job();
        if core::mem::take(&mut self.settings_dirty) {
            self.draw_settings(server);
        }
        let mut app_exited = false;
        self.children.retain(|(pid, name)| match os::try_wait(*pid) {
            Some(status) => {
                println!("poly-compositor: {name} (pid {pid}) exited with status {status}");
                self.launches.ended(*pid);
                // Before a window: the launch's busy pointer ends if it failed.
                server.launch_exited(*pid, status);
                app_exited = true;
                false
            }
            None => true,
        });
        let now: BTreeSet<u32> = server.scene().windows().iter().filter(|w| w.is_visible()).map(|w| w.id().0).collect();
        for w in server.scene().windows().iter().filter(|w| w.is_visible() && !self.windows.contains(&w.id().0)) {
            let (x, y) = w.position();
            let (cw, ch) = w.content().logical_size();
            println!("poly-compositor: window {:?} shown at {x},{y} size {cw}x{ch}", w.title());
            // Who draws its frame (ADR 0183): Poly, or the app itself.
            let frame = if w.is_decorated() { "poly" } else { "own" };
            println!("poly-compositor: window {:?} frame: {frame}", w.title());
            if let Some((name, ms)) = self.launches.window_shown(now_ms()) {
                println!("poly-compositor: launch-to-window {name}: {ms} ms");
            }
        }
        let (show, waiting) = desktop::launcher_reopen(
            self.shell.launcher().is_visible(),
            !now.is_empty(),
            !self.windows.is_empty() && now.is_empty(),
            app_exited,
            !self.children.is_empty(),
            self.launcher_wait,
            now_ms(),
        );
        self.launcher_wait = waiting;
        if show {
            self.shell.show_launcher_unasked();
            println!("poly-compositor: launcher shown");
        }
        self.windows = now;
        // Where the windows are: the ridge's edge shows over them.
        let cover: Vec<Rect> = server
            .scene()
            .windows()
            .iter()
            .filter(|w| w.is_visible())
            .map(|w| server.scene().frame_rect(w.id()).unwrap_or(w.bounds()))
            .collect();
        self.shell.set_window_cover(&cover);
        // The launcher lists the open windows (Alpine Shell's "Windows").
        let list: Vec<(u32, String, String)> =
            server.managed_windows().iter().map(|i| (i.window.0, i.title.clone(), i.app_id.clone())).collect();
        if list != self.window_list {
            self.shell.set_windows(&list);
            self.window_list = list;
        }
        let active = server.active_window();
        if active != self.last_active {
            if let Some(w) = active {
                self.mru.touch(w);
            }
            self.last_active = active;
        }
        let t = realtime_secs();
        if self.shell.set_time(t, self.shell.local_offset(t)) && self.settings_win.is_some() {
            self.draw_settings(server);
        }
        let ms = now_ms();
        self.shell.set_now_ms(ms);
        if ms >= self.next_status_ms {
            self.next_status_ms = ms + 2000;
            let net = status::network(&status::interfaces());
            if self.shell.set_network(net) {
                println!("poly-compositor: network {}", status::describe(self.shell.network()));
                self.info.network = status::describe(self.shell.network());
            }
            if self.shell.volume().is_none() {
                self.read_mixer();
            }
        }
        self.serve_notifications();
        // The volume slider and the mute button of the control centre.
        for c in self.shell.take_changes() {
            self.apply_change(c, server);
        }
        for r in self.shell.take_damage() {
            server.scene_mut().damage_logical(r);
        }
        server.set_keyboard_suspended(self.shell.launcher().is_visible());
    }

    /// How long the main loop may sleep: the next toast's expiry or the
    /// clock and status (half a second at most).
    pub fn timeout_ms(&self) -> i32 {
        let next = self.shell.next_notification_deadline().map_or(500, |d| d.saturating_sub(now_ms()).min(500));
        next as i32
    }
}

/// A [`MemoryFramebuffer`]'s size (the trait's names, without importing
/// it everywhere).
trait Size {
    fn width_px(&self) -> u32;
    fn height_px(&self) -> u32;
}

impl Size for MemoryFramebuffer {
    fn width_px(&self) -> u32 {
        poly_wayland::compose::Framebuffer::width(self)
    }

    fn height_px(&self) -> u32 {
        poly_wayland::compose::Framebuffer::height(self)
    }
}

/// The window an internal event is about.
fn internal_window(ev: &InternalEvent) -> Option<WindowId> {
    Some(match *ev {
        InternalEvent::Motion { window, .. }
        | InternalEvent::Button { window, .. }
        | InternalEvent::Axis { window, .. }
        | InternalEvent::Key { window, .. }
        | InternalEvent::Resize { window, .. }
        | InternalEvent::Configure { window, .. } => window,
        InternalEvent::Leave(window) | InternalEvent::Close(window) => window,
    })
}
