//! The session bus the compositor hosts (ADR 0117): `poly-dbus`'s bus on a
//! Unix socket at `$XDG_RUNTIME_DIR/bus` (the address clients find in
//! `DBUS_SESSION_BUS_ADDRESS`, and where GLib looks without it), with the
//! shell's `org.freedesktop.Notifications` as a local service. Linux
//! clients (the toolkits) connect to the path through the Linux
//! personality's sockets, the same objects (ADR 0125).

use crate::io::{self, Read, Write};
use crate::os::{self, RawFd};
use crate::prelude::*;
use alloc::collections::BTreeMap;
use poly_dbus::Message;
use poly_dbus::bus::{Bus, ConnId};
use poly_rt::fs;
use poly_rt::net::{UnixListener, UnixStream};

/// The bus, its socket and its connections.
#[derive(Debug)]
pub struct SessionBus {
    listener: UnixListener,
    path: String,
    pub bus: Bus,
    conns: BTreeMap<ConnId, UnixStream>,
}

/// 16 random bytes as 32 hexadecimal digits: the bus's GUID.
fn guid() -> String {
    let mut b = [0u8; 16];
    if fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_err() {
        // A GUID only has to differ between buses; the time will do.
        let t = os::monotonic_ns() ^ u64::from(os::getpid()) << 32;
        b[..8].copy_from_slice(&t.to_le_bytes());
        b[8..].copy_from_slice(&t.rotate_left(17).to_le_bytes());
    }
    poly_dbus::auth::hex_encode(&b)
}

/// The peer's user ID from the socket, if it tells.
fn peer_uid(s: &UnixStream) -> Option<u32> {
    s.peer().ok().filter(|p| p.pid != 0).map(|p| p.uid)
}

impl SessionBus {
    /// Listen on `dir/bus`; the local services own `names`.
    pub fn open(dir: &str, names: &[&str]) -> io::Result<SessionBus> {
        let path = fs::join(dir, "bus");
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        let mut bus = Bus::new(&guid());
        for n in names {
            bus.request_local_name(n);
        }
        Ok(SessionBus { listener, path, bus, conns: BTreeMap::new() })
    }

    /// The address for `DBUS_SESSION_BUS_ADDRESS`.
    pub fn address(&self) -> String {
        format!("unix:path={}", self.path)
    }

    /// The listener's descriptor and each connection's, to poll.
    pub fn poll_fds(&self) -> Vec<(RawFd, Option<ConnId>)> {
        let mut v = vec![(self.listener.handle() as RawFd, None)];
        v.extend(self.conns.iter().map(|(id, s)| (s.handle() as RawFd, Some(*id))));
        v
    }

    /// The listener is readable: a new connection.
    pub fn accept(&mut self) {
        if let Ok(s) = self.listener.accept() {
            let id = self.bus.connect(peer_uid(&s));
            self.conns.insert(id, s);
        }
    }

    /// A connection is readable.
    pub fn readable(&mut self, id: ConnId) {
        let mut buf = [0u8; 8192];
        let n = match self.conns.get_mut(&id).map(|s| s.read(&mut buf)) {
            Some(Ok(n)) => n,
            Some(Err(io::ErrorKind::Interrupted)) => return,
            _ => 0,
        };
        if n == 0 {
            self.drop_conn(id);
        } else {
            self.bus.receive(id, &buf[..n]);
        }
    }

    fn drop_conn(&mut self, id: ConnId) {
        self.conns.remove(&id);
        self.bus.disconnect(id);
    }

    /// Method calls to the local services.
    pub fn take_local(&mut self) -> Vec<Message> {
        self.bus.take_local()
    }

    pub fn send_local(&mut self, m: Message) {
        self.bus.send_local(m);
    }

    /// Send what is queued; close failed connections.
    pub fn flush(&mut self) {
        let ids: Vec<ConnId> = self.conns.keys().copied().collect();
        for id in ids {
            let out = self.bus.take_output(id);
            let failed = self.bus.failure(id).map(String::from);
            let broken = !out.is_empty() && self.conns.get_mut(&id).is_some_and(|s| s.write_all(&out).is_err());
            if let Some(why) = &failed {
                eprintln!("poly-compositor: bus connection {} cut off: {why}", id.0);
            }
            if broken || failed.is_some() {
                self.drop_conn(id);
            }
        }
    }
}

impl Drop for SessionBus {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Standard system D-Bus socket path consulted by `kwin_wayland`, `mutter`,
/// `libseat`, `weston`, and `systemd-logind` clients.
pub const SYSTEM_BUS_DIR: &str = "/run/dbus";
pub const SYSTEM_BUS_PATH: &str = "/run/dbus/system_bus_socket";
/// Runtime udev device database read by `libudev` and `libinput`.
pub const UDEV_DATA_DIR: &str = "/run/udev/data";

/// Format a `/run/udev/data/c13:<minor>` database record for an evdev device
/// so `libudev` marks it initialized (`I:`) and `libinput` discovers it on
/// `seat0` without a separate `systemd-udevd` daemon.
pub fn udev_db_for_input(kind: crate::evdev::Kind) -> String {
    let mut out = String::from("I:1000\nE:ID_INPUT=1\n");
    match kind {
        crate::evdev::Kind::Keyboard => {
            out.push_str("E:ID_INPUT_KEYBOARD=1\nE:ID_INPUT_KEY=1\n");
        }
        // Both relative mice and QEMU's absolute virtio-tablet (`ABS_X`/`ABS_Y` + `BTN_LEFT`)
        // map to `ID_INPUT_MOUSE=1` in libinput (matching `poly_udev::sysfs::classify_input`).
        crate::evdev::Kind::Mouse | crate::evdev::Kind::Tablet { .. } => {
            out.push_str("E:ID_INPUT_MOUSE=1\n");
        }
    }
    out.push_str("E:ID_SEAT=seat0\nG:seat\nQ:seat\n");
    out
}

/// Format a `/run/udev/data/c226:<minor>` database record for a DRM node.
pub fn udev_db_for_drm(primary: bool) -> String {
    let mut out = String::from("I:1000\nE:ID_SEAT=seat0\nE:ID_PATH=pci-0000:00:02.0\n");
    if primary {
        out.push_str("E:ID_FOR_SEAT=drm-pci-0000_00_02_0\nG:seat\nG:master-of-seat\nG:uaccess\nQ:seat\nQ:master-of-seat\nQ:uaccess\n");
    } else {
        out.push_str("G:seat\nG:uaccess\nQ:seat\nQ:uaccess\n");
    }
    out
}

/// Seed `/run/udev/data/c<major>:<minor>` for DRM (`/dev/dri/card0`,
/// `renderD128`) and every detected evdev input device so `libinput` and
/// foreign Wayland compositors (`kwin_wayland`, `mutter`, `sway`, `weston`)
/// enumerate keyboard, mouse, tablet, and GPU devices immediately.
pub fn seed_udev_database(devices: &[crate::evdev::Device]) -> usize {
    if fs::create_dir_all(UDEV_DATA_DIR).is_err() {
        return 0;
    }
    let mut written = 0usize;
    let drm_entries = [
        (format!("{UDEV_DATA_DIR}/c226:0"), udev_db_for_drm(true)),
        (format!("{UDEV_DATA_DIR}/c226:128"), udev_db_for_drm(false)),
    ];
    for (path, body) in drm_entries {
        if fs::write(&path, body.as_bytes()).is_ok() {
            written += 1;
        }
    }
    for dev in devices {
        let minor = 64u32.saturating_add(dev.index);
        let path = format!("{UDEV_DATA_DIR}/c13:{minor}");
        let body = udev_db_for_input(dev.translator.kind);
        if fs::write(&path, body.as_bytes()).is_ok() {
            written += 1;
        }
    }
    written
}

/// Map a Linux `(major, minor)` device number requested via
/// `org.freedesktop.login1.Session.TakeDevice` to its device path in `/dev`.
pub fn device_path_for(major: u32, minor: u32) -> Option<String> {
    match major {
        // DRM primary cards (226:0..63) and render nodes (226:128..191).
        226 if minor < 64 => Some(format!("/dev/dri/card{minor}")),
        226 if (128..192).contains(&minor) => Some(format!("/dev/dri/renderD{minor}")),
        // evdev input devices (13:64..).
        13 if minor >= 64 => Some(format!("/dev/input/event{}", minor - 64)),
        _ => None,
    }
}

/// Minimal system D-Bus daemon hosting `org.freedesktop.login1` with
/// `SCM_RIGHTS` file-descriptor passing (`TakeDevice`) while a foreign
/// Wayland/X11 desktop environment owns the display.
#[derive(Debug)]
pub struct SystemBus {
    listener: UnixListener,
    path: String,
    pub bus: Bus,
    pub login: poly_session::login1::LoginManager,
    conns: BTreeMap<ConnId, UnixStream>,
}

impl SystemBus {
    /// Bind `/run/dbus/system_bus_socket`, register `org.freedesktop.login1`,
    /// and activate one graphical session on `seat0`.
    pub fn open_for_session(
        uid: u32,
        user: &str,
        desktop: &str,
        kind: poly_session::SessionKind,
    ) -> io::Result<(SystemBus, String)> {
        let _ = fs::create_dir_all(SYSTEM_BUS_DIR);
        let _ = fs::remove_file(SYSTEM_BUS_PATH);
        let listener = UnixListener::bind(SYSTEM_BUS_PATH)?;
        let _ = fs::set_mode(SYSTEM_BUS_PATH, 0o666);
        let mut bus = Bus::with_unix_fd(&guid());
        bus.request_local_name(poly_session::login1::LOGIN1_NAME);
        let mut login = poly_session::login1::LoginManager::new();
        let stype = match kind {
            poly_session::SessionKind::Wayland => poly_session::login1::SessionType::Wayland,
            poly_session::SessionKind::X11 => poly_session::login1::SessionType::X11,
        };
        let (session_id, _) = login
            .create_session(uid, user, "seat0", 1, poly_session::login1::SessionClass::User, stype, desktop, 0, true)
            .map_err(|e| io::Error::other(format!("login1 create_session: {e:?}")))?;
        Ok((
            SystemBus { listener, path: String::from(SYSTEM_BUS_PATH), bus, login, conns: BTreeMap::new() },
            session_id,
        ))
    }

    pub fn address(&self) -> String {
        format!("unix:path={}", self.path)
    }

    /// Poll the system bus socket and all clients once, servicing any
    /// `org.freedesktop.login1` calls (including `TakeDevice` fd passing).
    pub fn service_once(&mut self, timeout_ms: i32) {
        let mut meta: Vec<(RawFd, Option<ConnId>)> = Vec::with_capacity(1 + self.conns.len());
        meta.push((self.listener.handle() as RawFd, None));
        for (&id, s) in &self.conns {
            meta.push((s.handle() as RawFd, Some(id)));
        }
        let mut pfds: Vec<os::PollFd> = meta.iter().map(|&(fd, _)| os::PollFd::readable(fd)).collect();
        if os::poll(&mut pfds, timeout_ms).is_err() {
            return;
        }
        for (pfd, &(_, which)) in pfds.iter().zip(meta.iter()) {
            if pfd.revents == 0 {
                continue;
            }
            match which {
                None => self.accept(),
                Some(id) => self.readable(id),
            }
        }
        self.dispatch_login1();
        self.flush();
    }

    fn accept(&mut self) {
        if let Ok(s) = self.listener.accept() {
            let (uid, pid) = match s.peer() {
                Ok(p) if p.pid != 0 => (Some(p.uid), Some(p.pid)),
                _ => (None, None),
            };
            let id = self.bus.connect_peer(uid, pid);
            self.conns.insert(id, s);
        }
    }

    fn readable(&mut self, id: ConnId) {
        let mut buf = [0u8; 8192];
        let n = match self.conns.get_mut(&id).map(|s| s.read(&mut buf)) {
            Some(Ok(n)) => n,
            Some(Err(io::ErrorKind::Interrupted)) => return,
            _ => 0,
        };
        if n == 0 {
            self.drop_conn(id);
        } else {
            self.bus.receive(id, &buf[..n]);
        }
    }

    fn drop_conn(&mut self, id: ConnId) {
        if let Some(unique) = self.bus.unique_name(id).map(String::from) {
            let (signals, _) = self.login.on_sender_disconnected(&unique);
            for sig in signals {
                self.bus.send_local(sig);
            }
        }
        self.conns.remove(&id);
        self.bus.disconnect(id);
    }

    fn dispatch_login1(&mut self) {
        let calls = self.bus.take_local();
        for call in calls {
            let uid = call.sender.as_deref().and_then(|s| self.bus.peer_uid_of(s)).unwrap_or(0);
            let (reply, signals, actions) = self.login.handle_call(&call, uid);
            let open_dev = actions.iter().find_map(|a| match a {
                poly_session::login1::LoginAction::OpenDevice { major, minor, .. } => Some((*major, *minor)),
                _ => None,
            });
            if let Some((major, minor)) = open_dev {
                // Real `systemd-logind` opens every `TakeDevice` fd with
                // `O_RDWR | O_NONBLOCK`; a blocking DRM fd causes `drmHandleEvent`
                // loops in `kwin_wayland` to stall on the second read.
                match device_path_for(major, minor)
                    .and_then(|path| os::open_device(&path, true, true).ok().map(|fd| (path, fd)))
                {
                    Some((path, fd)) => {
                        println!("poly-compositor: login1 TakeDevice({major}:{minor}) -> {path} (fd {fd})");
                        self.bus.send_local_with_fds(reply, vec![fd as u32]);
                    }
                    None => {
                        eprintln!("poly-compositor: login1 TakeDevice({major}:{minor}) failed");
                        let err = Message::error(
                            &call,
                            "org.freedesktop.DBus.Error.Failed",
                            &format!("cannot open device {major}:{minor}"),
                        );
                        self.bus.send_local(err);
                    }
                }
            } else if call.wants_reply() {
                self.bus.send_local(reply);
            }
            for sig in signals {
                self.bus.send_local(sig);
            }
        }
    }

    fn flush(&mut self) {
        let ids: Vec<ConnId> = self.conns.keys().copied().collect();
        for id in ids {
            let frames = self.bus.take_output_frames(id);
            let failed = self.bus.failure(id).map(String::from);
            let mut broken = false;
            for (bytes, fds) in frames {
                if !broken && let Some(s) = self.conns.get_mut(&id) {
                    if fds.is_empty() {
                        if s.write_all(&bytes).is_err() {
                            broken = true;
                        }
                    } else {
                        match s.send_with_handles(&bytes, &fds) {
                            Ok(n) if n < bytes.len() => {
                                if s.write_all(&bytes[n..]).is_err() {
                                    broken = true;
                                }
                            }
                            Ok(_) => {}
                            Err(_) => broken = true,
                        }
                    }
                }
                for fd in fds {
                    os::close(fd as RawFd);
                }
            }
            if let Some(why) = &failed {
                eprintln!("poly-compositor: system bus connection {} cut off: {why}", id.0);
            }
            if broken || failed.is_some() {
                self.drop_conn(id);
            }
        }
    }
}

impl Drop for SystemBus {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Argument passed to Linux `EVIOCGRAB` to release an exclusive input grab.
#[allow(dead_code)]
pub const EVIOCGRAB_RELEASE: u64 = 0;
/// Argument passed to Linux `EVIOCGRAB` to acquire an exclusive input grab.
#[allow(dead_code)]
pub const EVIOCGRAB_ACQUIRE: u64 = 1;

/// Current phase of [`SessionHandoff`].
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandoffState {
    /// Poly (`poly-compositor` or `poly-greeter`) holds DRM master and input grabs.
    Active,
    /// DRM master and input grabs were released for a running foreign session.
    HandedOff { target_desktop: String, bridge_active: bool },
    /// A hand-off or reclaim step failed and left the session needing recovery.
    Failed { reason: String },
}

/// Error returned by [`SessionHandoff`] transitions.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandoffError {
    /// The requested transition is invalid from the current [`HandoffState`].
    InvalidState(String),
    /// Releasing evdev grabs (`EVIOCGRAB(0)`) failed.
    InputUngrab(String),
    /// Reacquiring evdev grabs (`EVIOCGRAB(1)`) failed.
    InputRegrab(String),
    /// Dropping DRM master (`DRM_IOCTL_DROP_MASTER`) failed.
    DrmMasterDrop(String),
    /// Reacquiring DRM master (`DRM_IOCTL_SET_MASTER`) failed.
    DrmMasterAcquire(String),
    /// Restoring the CRTC mode/framebuffer after reacquiring master failed.
    DisplayRestore(String),
}

/// Device hooks invoked by [`SessionHandoff`] when switching between Poly and a
/// foreign Wayland session (GNOME / KDE Plasma) without rebooting.
///
/// Production callers implement `drop_drm_master` / `acquire_drm_master` /
/// `restore_display` via [`crate::kms::Kms`] and `ungrab_input` / `regrab_input`
/// via `EVIOCGRAB` (`0` to release, `1` to acquire) on open evdev handles.
#[allow(dead_code)]
pub trait HandoffHooks {
    /// Release exclusive evdev grabs (`EVIOCGRAB` with value `0`).
    fn ungrab_input(&mut self) -> io::Result<()>;
    /// Reacquire exclusive evdev grabs (`EVIOCGRAB` with value `1`).
    fn regrab_input(&mut self) -> io::Result<()>;
    /// Drop DRM master (`DRM_IOCTL_DROP_MASTER`).
    fn drop_drm_master(&mut self) -> io::Result<()>;
    /// Reacquire DRM master (`DRM_IOCTL_SET_MASTER`).
    fn acquire_drm_master(&mut self) -> io::Result<()>;
    /// Restore scanout mode and front framebuffer after reacquiring master.
    fn restore_display(&mut self) -> io::Result<()>;
}

/// Observable step emitted by [`SessionHandoff`], useful for diagnostics and tests.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandoffStep {
    InputUngrabbed,
    DrmMasterDropped,
    HandedOff { target_desktop: String, bridge_active: bool },
    DrmMasterAcquired,
    DisplayRestored,
    InputRegrabbed,
    ReturnedToActive,
}

/// Clean DRM-master and input-grab hand-off state machine used when switching
/// from Poly Desktop / `poly-greeter` to a foreign desktop (GNOME, KDE Plasma)
/// and back on logout without rebooting.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct SessionHandoff {
    state: HandoffState,
    drm_master_held: bool,
    input_grabbed: bool,
    history: Vec<HandoffStep>,
}

impl Default for SessionHandoff {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(dead_code)]
impl SessionHandoff {
    /// Start in [`HandoffState::Active`] with DRM master and input grabs held.
    pub fn new() -> Self {
        Self { state: HandoffState::Active, drm_master_held: true, input_grabbed: true, history: Vec::new() }
    }

    pub fn state(&self) -> &HandoffState {
        &self.state
    }

    pub fn is_active(&self) -> bool {
        matches!(self.state, HandoffState::Active)
    }

    pub fn is_handed_off(&self) -> bool {
        matches!(self.state, HandoffState::HandedOff { .. })
    }

    pub fn drm_master_held(&self) -> bool {
        self.drm_master_held
    }

    pub fn input_grabbed(&self) -> bool {
        self.input_grabbed
    }

    pub fn history(&self) -> &[HandoffStep] {
        &self.history
    }

    /// Hand off input and DRM master to `target_desktop`.
    ///
    /// Order: ungrab input (`EVIOCGRAB(0)`) -> drop DRM master
    /// (`DRM_IOCTL_DROP_MASTER`). If dropping DRM master fails, input grabs are
    /// best-effort restored so the active session does not lose keyboard/mouse.
    pub fn begin_handoff(
        &mut self,
        hooks: &mut dyn HandoffHooks,
        target_desktop: &str,
        bridge_active: bool,
    ) -> Result<(), HandoffError> {
        if !matches!(self.state, HandoffState::Active) {
            return Err(HandoffError::InvalidState(alloc::format!("cannot hand off from {:?}", self.state)));
        }
        hooks.ungrab_input().map_err(|e| HandoffError::InputUngrab(e.to_string()))?;
        self.input_grabbed = false;
        self.history.push(HandoffStep::InputUngrabbed);

        if let Err(err) = hooks.drop_drm_master() {
            // Roll back input grab so the current desktop stays usable.
            if hooks.regrab_input().is_ok() {
                self.input_grabbed = true;
                self.history.push(HandoffStep::InputRegrabbed);
            }
            return Err(HandoffError::DrmMasterDrop(err.to_string()));
        }
        self.drm_master_held = false;
        self.history.push(HandoffStep::DrmMasterDropped);

        let target = String::from(target_desktop);
        self.state = HandoffState::HandedOff { target_desktop: target.clone(), bridge_active };
        self.history.push(HandoffStep::HandedOff { target_desktop: target, bridge_active });
        Ok(())
    }

    /// Reclaim DRM master, restore scanout, and regrab input after a foreign
    /// session exits back to `poly-greeter`.
    ///
    /// Order: acquire DRM master (`DRM_IOCTL_SET_MASTER`) -> restore display ->
    /// regrab input (`EVIOCGRAB(1)`).
    pub fn complete_foreign_session(&mut self, hooks: &mut dyn HandoffHooks) -> Result<(), HandoffError> {
        if !matches!(self.state, HandoffState::HandedOff { .. } | HandoffState::Failed { .. }) {
            return Err(HandoffError::InvalidState(alloc::format!("cannot reclaim from {:?}", self.state)));
        }
        if !self.drm_master_held {
            if let Err(err) = hooks.acquire_drm_master() {
                let reason = alloc::format!("acquire DRM master failed: {err}");
                self.state = HandoffState::Failed { reason: reason.clone() };
                return Err(HandoffError::DrmMasterAcquire(reason));
            }
            self.drm_master_held = true;
            self.history.push(HandoffStep::DrmMasterAcquired);
        }

        if let Err(err) = hooks.restore_display() {
            let reason = alloc::format!("restore display failed: {err}");
            self.state = HandoffState::Failed { reason: reason.clone() };
            return Err(HandoffError::DisplayRestore(reason));
        }
        self.history.push(HandoffStep::DisplayRestored);

        if !self.input_grabbed {
            if let Err(err) = hooks.regrab_input() {
                let reason = alloc::format!("regrab input failed: {err}");
                self.state = HandoffState::Failed { reason: reason.clone() };
                return Err(HandoffError::InputRegrab(reason));
            }
            self.input_grabbed = true;
            self.history.push(HandoffStep::InputRegrabbed);
        }

        self.state = HandoffState::Active;
        self.history.push(HandoffStep::ReturnedToActive);
        Ok(())
    }
}

/// Runtime hooks for executing a direct in-place desktop session switch
/// (when `poly-compositor` is not supervised by `poly-greeter`).
pub trait DirectSwitchRunner {
    /// Spawn `poly-foreign-bridged` if available; returns `Some(pid)` if started.
    fn start_bridge(&mut self) -> Option<os::Pid>;
    /// Stop the previously started `poly-foreign-bridged` process.
    fn stop_bridge(&mut self, pid: os::Pid);
    /// Spawn the target desktop session process.
    fn spawn_session(&mut self, target_id: &str, argv: &[String]) -> io::Result<os::Pid>;
    /// Wait for the spawned target desktop session process to exit and reap it.
    fn wait_session(&mut self, pid: os::Pid) -> io::Result<i32>;
}

/// Outcome of a direct desktop session handoff cycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectSwitchOutcome {
    /// Target desktop ran and exited cleanly; DRM master and input were reclaimed.
    Returned { exit_code: i32, bridge_used: bool },
    /// Handing off DRM master or input failed before launching the target desktop.
    HandoffFailed { reason: String },
    /// Spawning the target desktop failed; DRM master and input were reclaimed.
    SpawnFailed { reason: String, reclaim_error: Option<String> },
    /// Target desktop exited, but reclaiming DRM master/display/input failed.
    ReclaimFailed { exit_code: i32, reason: String },
}

/// Execute a direct Poly -> foreign desktop -> Poly handoff cycle using
/// [`SessionHandoff`], guaranteeing bridge cleanup and DRM/input reclaim on
/// every failure path after master drop.
pub fn run_direct_switch(
    target_id: &str,
    argv: &[String],
    hooks: &mut dyn HandoffHooks,
    runner: &mut dyn DirectSwitchRunner,
) -> DirectSwitchOutcome {
    let mut handoff = SessionHandoff::new();
    let bridge_pid = runner.start_bridge();
    if let Err(err) = handoff.begin_handoff(hooks, target_id, bridge_pid.is_some()) {
        if let Some(pid) = bridge_pid {
            runner.stop_bridge(pid);
        }
        return DirectSwitchOutcome::HandoffFailed { reason: format!("{err:?}") };
    }
    let session_pid = match runner.spawn_session(target_id, argv) {
        Ok(pid) => pid,
        Err(err) => {
            if let Some(pid) = bridge_pid {
                runner.stop_bridge(pid);
            }
            let reclaim_error = handoff.complete_foreign_session(hooks).err().map(|e| format!("{e:?}"));
            return DirectSwitchOutcome::SpawnFailed { reason: err.to_string(), reclaim_error };
        }
    };
    let exit_code = runner.wait_session(session_pid).unwrap_or(1);
    if let Some(pid) = bridge_pid {
        runner.stop_bridge(pid);
    }
    match handoff.complete_foreign_session(hooks) {
        Ok(()) => DirectSwitchOutcome::Returned { exit_code, bridge_used: bridge_pid.is_some() },
        Err(err) => DirectSwitchOutcome::ReclaimFailed { exit_code, reason: format!("{err:?}") },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeHooks {
        ops: Vec<&'static str>,
        fail_drop_master: bool,
        fail_acquire_master: bool,
    }

    impl FakeHooks {
        fn new() -> Self {
            Self { ops: Vec::new(), fail_drop_master: false, fail_acquire_master: false }
        }
    }

    impl HandoffHooks for FakeHooks {
        fn ungrab_input(&mut self) -> io::Result<()> {
            self.ops.push("ungrab_input");
            Ok(())
        }

        fn regrab_input(&mut self) -> io::Result<()> {
            self.ops.push("regrab_input");
            Ok(())
        }

        fn drop_drm_master(&mut self) -> io::Result<()> {
            if self.fail_drop_master {
                return Err(io::Error::new(io::ErrorKind::WouldBlock, "flip pending"));
            }
            self.ops.push("drop_drm_master");
            Ok(())
        }

        fn acquire_drm_master(&mut self) -> io::Result<()> {
            if self.fail_acquire_master {
                return Err(io::Error::new(io::ErrorKind::Busy, "busy"));
            }
            self.ops.push("acquire_drm_master");
            Ok(())
        }

        fn restore_display(&mut self) -> io::Result<()> {
            self.ops.push("restore_display");
            Ok(())
        }
    }

    #[test]
    fn handoff_round_trips_poly_to_gnome_and_back() {
        let mut handoff = SessionHandoff::new();
        let mut hooks = FakeHooks::new();

        assert!(handoff.is_active());
        assert!(handoff.drm_master_held());
        assert!(handoff.input_grabbed());

        handoff.begin_handoff(&mut hooks, "gnome", true).expect("handoff to gnome");
        assert!(handoff.is_handed_off());
        assert!(!handoff.drm_master_held());
        assert!(!handoff.input_grabbed());
        assert_eq!(
            handoff.state(),
            &HandoffState::HandedOff { target_desktop: String::from("gnome"), bridge_active: true }
        );
        assert!(handoff.begin_handoff(&mut hooks, "plasma", true).is_err());

        handoff.complete_foreign_session(&mut hooks).expect("reclaim on logout");
        assert!(handoff.is_active());
        assert!(handoff.drm_master_held());
        assert!(handoff.input_grabbed());
        assert_eq!(
            hooks.ops,
            ["ungrab_input", "drop_drm_master", "acquire_drm_master", "restore_display", "regrab_input"]
        );
    }

    #[test]
    fn failed_drop_rolls_back_input_grab_and_failed_acquire_retries_cleanly() {
        let mut handoff = SessionHandoff::new();
        let mut hooks = FakeHooks::new();
        hooks.fail_drop_master = true;

        let err = handoff.begin_handoff(&mut hooks, "plasma", true).unwrap_err();
        assert!(matches!(err, HandoffError::DrmMasterDrop(_)));
        assert!(handoff.is_active());
        assert!(handoff.drm_master_held());
        assert!(handoff.input_grabbed());
        assert_eq!(hooks.ops, ["ungrab_input", "regrab_input"]);

        // Now allow drop, fail acquire once, then recover.
        hooks.ops.clear();
        hooks.fail_drop_master = false;
        hooks.fail_acquire_master = true;
        handoff.begin_handoff(&mut hooks, "plasma", true).unwrap();
        assert!(matches!(handoff.complete_foreign_session(&mut hooks), Err(HandoffError::DrmMasterAcquire(_))));
        assert!(matches!(handoff.state(), HandoffState::Failed { .. }));
        assert!(!handoff.drm_master_held());

        hooks.fail_acquire_master = false;
        handoff.complete_foreign_session(&mut hooks).expect("retry reclaim succeeds");
        assert!(handoff.is_active());
        assert!(handoff.drm_master_held());
        assert!(handoff.input_grabbed());
    }

    struct FakeRunner {
        ops: Vec<&'static str>,
        has_bridge: bool,
        fail_spawn: bool,
        exit_code: i32,
    }

    impl DirectSwitchRunner for FakeRunner {
        fn start_bridge(&mut self) -> Option<os::Pid> {
            if self.has_bridge {
                self.ops.push("start_bridge");
                Some(42)
            } else {
                None
            }
        }
        fn stop_bridge(&mut self, pid: os::Pid) {
            assert_eq!(pid, 42);
            self.ops.push("stop_bridge");
        }
        fn spawn_session(&mut self, _target_id: &str, _argv: &[String]) -> io::Result<os::Pid> {
            if self.fail_spawn {
                self.ops.push("spawn_fail");
                return Err(io::Error::new(io::ErrorKind::NotFound, "weston not found"));
            }
            self.ops.push("spawn_session");
            Ok(99)
        }
        fn wait_session(&mut self, pid: os::Pid) -> io::Result<i32> {
            assert_eq!(pid, 99);
            self.ops.push("wait_session");
            Ok(self.exit_code)
        }
    }

    #[test]
    fn direct_switch_happy_path_and_spawn_failure_rollback() {
        let argv = vec![String::from("/usr/bin/weston")];
        let mut hooks = FakeHooks::new();
        let mut runner = FakeRunner { ops: Vec::new(), has_bridge: true, fail_spawn: false, exit_code: 0 };
        let out = run_direct_switch("weston", &argv, &mut hooks, &mut runner);
        assert_eq!(out, DirectSwitchOutcome::Returned { exit_code: 0, bridge_used: true });
        assert_eq!(
            hooks.ops,
            ["ungrab_input", "drop_drm_master", "acquire_drm_master", "restore_display", "regrab_input"]
        );
        assert_eq!(runner.ops, ["start_bridge", "spawn_session", "wait_session", "stop_bridge"]);

        // Spawn failure stops bridge and reclaims DRM master + display + input.
        let mut hooks = FakeHooks::new();
        let mut runner = FakeRunner { ops: Vec::new(), has_bridge: true, fail_spawn: true, exit_code: 0 };
        let out = run_direct_switch("weston", &argv, &mut hooks, &mut runner);
        assert_eq!(
            out,
            DirectSwitchOutcome::SpawnFailed { reason: String::from("weston not found"), reclaim_error: None }
        );
        assert_eq!(
            hooks.ops,
            ["ungrab_input", "drop_drm_master", "acquire_drm_master", "restore_display", "regrab_input"]
        );
        assert_eq!(runner.ops, ["start_bridge", "spawn_fail", "stop_bridge"]);

        // Drop-master failure stops bridge, rolls back input grab, and never spawns DE.
        let mut hooks = FakeHooks::new();
        hooks.fail_drop_master = true;
        let mut runner = FakeRunner { ops: Vec::new(), has_bridge: true, fail_spawn: false, exit_code: 0 };
        let out = run_direct_switch("weston", &argv, &mut hooks, &mut runner);
        assert!(matches!(out, DirectSwitchOutcome::HandoffFailed { .. }));
        assert_eq!(hooks.ops, ["ungrab_input", "regrab_input"]);
        assert_eq!(runner.ops, ["start_bridge", "stop_bridge"]);
    }

    #[test]
    fn udev_db_records_tag_input_and_drm_devices_for_libinput() {
        let kb = udev_db_for_input(crate::evdev::Kind::Keyboard);
        assert!(kb.contains("I:1000\n"));
        assert!(kb.contains("E:ID_INPUT=1\n"));
        assert!(kb.contains("E:ID_INPUT_KEYBOARD=1\n"));
        assert!(kb.contains("E:ID_SEAT=seat0\n"));
        assert!(kb.contains("G:seat\n"));

        let tablet = udev_db_for_input(crate::evdev::Kind::Tablet { x: (0, 32767), y: (0, 32767) });
        assert!(tablet.contains("E:ID_INPUT=1\n"));
        assert!(tablet.contains("E:ID_INPUT_MOUSE=1\n"));
        assert!(!tablet.contains("ID_INPUT_KEYBOARD"));

        let card = udev_db_for_drm(true);
        assert!(card.contains("I:1000\n"));
        assert!(card.contains("E:ID_SEAT=seat0\n"));
        assert!(card.contains("G:master-of-seat\n"));
    }
}
