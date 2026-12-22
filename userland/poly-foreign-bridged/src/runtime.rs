//! Native `poly-rt` runtime for `/bin/poly-foreign-bridged`.
//!
//! Runs inside a foreign Wayland desktop session (`kwin_wayland`, `mutter`,
//! `weston`, `sway`) on Poly OS:
//! 1. Guards against duplicate instances via `$XDG_RUNTIME_DIR/poly-foreign-bridged.pid`.
//! 2. Discovers and connects to the foreign compositor's Wayland socket
//!    (`$WAYLAND_DISPLAY` or `$XDG_RUNTIME_DIR/wayland-*`).
//! 3. Opens `/dev/win32k` (`poly_win32k::link`) and binds
//!    `$XDG_RUNTIME_DIR/poly-macos-ws` (`poly_appkit::window_server`).
//! 4. Multiplexes Wayland, Windows, and macOS events through [`RelayCore`]
//!    until the foreign Wayland compositor disconnects or the daemon is stopped.

use crate::daemon::{APPLICATIONS_DIR_REL, BridgeDaemon, BridgeDaemonConfig, BridgeHost, DaemonEvent};
use crate::relay::{OutFrame, RelayCore, RelayHost};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;
use poly_appkit::window_server as macws;
use poly_dbus::message::Message;
use poly_foreign_bridge::dbus_bridge::{NotificationCallback, TrayEvent};
use poly_foreign_bridge::wayland_bridge::{CompositorKind, ForeignInputEvent, WaylandCommand};
use poly_rt::abi::{Handle, PollEntry, events, open, prot};
use poly_rt::fs::{self, File};
use poly_rt::net::{UnixListener, UnixStream};
use poly_rt::{mem, poll, process, sys, time};
use poly_wayland::wire::Fd;
use poly_win32k::link::{self as win32, READ_BUFFER, ReadBuffer, layer_buffer_offset};

/// Maximum bytes transferred per `/dev/win32k` `READ_BUFFER` ioctl.
const READ_CHUNK: usize = 512 * 1024;
/// Default time to wait for a foreign compositor's Wayland socket to appear (ms).
const DEFAULT_WAIT_MS: u64 = 60_000;
/// Poll interval while waiting for the foreign Wayland socket (ms).
const SOCKET_POLL_MS: u64 = 50;
/// Maximum macOS client SHM buffer mapping accepted (64 MiB).
const MAX_MAC_SHM_LEN: usize = 64 << 20;

/// Mapped shared-memory object backing an outbound `wl_shm` pool.
struct SharedBuf {
    file: File,
    ptr: *mut u8,
    len: usize,
}

impl SharedBuf {
    fn new(len: usize) -> Option<Self> {
        let file = mem::memory_object(len as u64).ok()?;
        let ptr = mem::map_handle(file.handle(), 0, len, prot::READ | prot::WRITE, true).ok()?;
        Some(Self { file, ptr, len })
    }

    fn write(&mut self, offset: usize, data: &[u8]) {
        if offset.checked_add(data.len()).is_none_or(|e| e > self.len) {
            return;
        }
        // SAFETY: `ptr` is a writable mapping of `self.len` bytes owned by `self`,
        // and `offset..offset + data.len()` is bounds-checked above.
        unsafe {
            core::ptr::copy_nonoverlapping(data.as_ptr(), self.ptr.add(offset), data.len());
        }
    }
}

impl Drop for SharedBuf {
    fn drop(&mut self) {
        if self.len > 0 {
            // SAFETY: `ptr`/`len` came from `mem::map_handle` and no references outlive `self`.
            let _ = unsafe { mem::unmap(self.ptr, self.len) };
        }
    }
}

/// Read-only mapping of a Win32 layer buffer or macOS client SHM fd.
struct ReadOnlyMap {
    ptr: *mut u8,
    len: usize,
    fd: Option<Handle>,
}

impl ReadOnlyMap {
    fn map_device(fd: Handle, offset: u64, len: usize) -> Option<Self> {
        let ptr = mem::map_handle(fd, offset, len, prot::READ, true).ok()?;
        Some(Self { ptr, len, fd: None })
    }

    fn map_owned(fd: Handle, len: usize) -> Option<Self> {
        match mem::map_handle(fd, 0, len, prot::READ, true) {
            Ok(ptr) => Some(Self { ptr, len, fd: Some(fd) }),
            Err(_) => {
                let _ = sys::close(fd);
                None
            }
        }
    }

    fn copy_to(&self, dst: &mut [u8]) -> bool {
        if self.len > dst.len() {
            return false;
        }
        // SAFETY: `ptr` is a valid read-only mapping of `self.len` bytes and `dst` is disjoint.
        unsafe {
            core::ptr::copy_nonoverlapping(self.ptr, dst.as_mut_ptr(), self.len);
        }
        true
    }
}

impl Drop for ReadOnlyMap {
    fn drop(&mut self) {
        if self.len > 0 {
            // SAFETY: `ptr`/`len` came from `mem::map_handle` and are unreferenced after drop.
            let _ = unsafe { mem::unmap(self.ptr, self.len) };
        }
        if let Some(fd) = self.fd {
            let _ = sys::close(fd);
        }
    }
}

struct NativeRelayHost {
    next_shm_id: u64,
    shms: BTreeMap<u64, SharedBuf>,
    win32_fd: Option<Handle>,
    win32_layers: BTreeMap<win32::BufferId, ReadOnlyMap>,
    macos_maps: BTreeMap<(u32, macws::BufferId), ReadOnlyMap>,
    macos_pending_fds: BTreeMap<u32, alloc::collections::VecDeque<Handle>>,
}

impl NativeRelayHost {
    fn new(win32_fd: Option<Handle>) -> Self {
        Self {
            next_shm_id: 1,
            shms: BTreeMap::new(),
            win32_fd,
            win32_layers: BTreeMap::new(),
            macos_maps: BTreeMap::new(),
            macos_pending_fds: BTreeMap::new(),
        }
    }

    fn queue_macos_fds(&mut self, client: u32, fds: Vec<Handle>) {
        if !fds.is_empty() {
            self.macos_pending_fds.entry(client).or_default().extend(fds);
        }
    }

    fn drop_macos_client(&mut self, client: u32) {
        self.macos_maps.retain(|&(c, _), _| c != client);
        if let Some(q) = self.macos_pending_fds.remove(&client) {
            for fd in q {
                let _ = sys::close(fd);
            }
        }
    }
}

impl Drop for NativeRelayHost {
    fn drop(&mut self) {
        for (_, q) in core::mem::take(&mut self.macos_pending_fds) {
            for fd in q {
                let _ = sys::close(fd);
            }
        }
    }
}

impl RelayHost for NativeRelayHost {
    fn alloc_shm(&mut self, len: usize) -> Option<(u64, Fd)> {
        let buf = SharedBuf::new(len)?;
        let fd = Fd(buf.file.handle() as i32);
        let id = self.next_shm_id;
        self.next_shm_id = self.next_shm_id.saturating_add(1);
        self.shms.insert(id, buf);
        Some((id, fd))
    }

    fn write_shm(&mut self, shm_id: u64, offset: usize, data: &[u8]) {
        if let Some(buf) = self.shms.get_mut(&shm_id) {
            buf.write(offset, data);
        }
    }

    fn free_shm(&mut self, shm_id: u64) {
        self.shms.remove(&shm_id);
    }

    fn close_fd(&mut self, fd: Fd) {
        let _ = sys::close(fd.0 as Handle);
    }

    fn win32_read_rows(&mut self, buffer: win32::BufferId, row: u32, rows: u32, stride: u32, dst: &mut [u8]) -> bool {
        let Some(fd) = self.win32_fd else { return false };
        let per = (READ_CHUNK / (stride as usize).max(1)).max(1) as u32;
        let mut cur = 0u32;
        while cur < rows {
            let n = per.min(rows - cur);
            let Some(off) = (cur as usize).checked_mul(stride as usize) else { return false };
            let Some(bytes) = (n as usize).checked_mul(stride as usize) else { return false };
            if off.checked_add(bytes).is_none_or(|e| e > dst.len()) {
                return false;
            }
            let arg = ReadBuffer { buffer, row: row + cur, rows: n, dst: dst[off..].as_mut_ptr() as u64 }.to_bytes();
            // SAFETY: `READ_BUFFER` reads `ReadBuffer` from `arg` and writes `n * stride` bytes into `dst[off..]`,
            // which is bounds-checked above.
            if unsafe { poly_rt::io::control(fd, READ_BUFFER, arg.as_ptr() as u64) }.is_err() {
                return false;
            }
            cur += n;
        }
        true
    }

    fn win32_map_layer(&mut self, buffer: win32::BufferId, len: usize) {
        let Some(fd) = self.win32_fd else { return };
        if let Some(map) = ReadOnlyMap::map_device(fd, layer_buffer_offset(buffer), len) {
            self.win32_layers.insert(buffer, map);
        }
    }

    fn win32_unmap_layer(&mut self, buffer: win32::BufferId) {
        self.win32_layers.remove(&buffer);
    }

    fn win32_layer_pixels(&self, buffer: win32::BufferId) -> Option<(*const u8, usize)> {
        self.win32_layers.get(&buffer).map(|m| (m.ptr as *const u8, m.len))
    }

    fn macos_attach_buffer(&mut self, client: u32, buffer: macws::BufferId, shm_len: usize) {
        let Some(fd) = self.macos_pending_fds.get_mut(&client).and_then(|q| q.pop_front()) else {
            return;
        };
        if shm_len == 0 || shm_len > MAX_MAC_SHM_LEN {
            let _ = sys::close(fd);
            return;
        }
        if let Some(map) = ReadOnlyMap::map_owned(fd, shm_len) {
            self.macos_maps.insert((client, buffer), map);
        }
    }

    fn macos_read_buffer(&self, client: u32, buffer: macws::BufferId, dst: &mut [u8]) -> bool {
        self.macos_maps.get(&(client, buffer)).is_some_and(|m| m.copy_to(dst))
    }

    fn macos_drop_buffer(&mut self, client: u32, buffer: macws::BufferId) {
        self.macos_maps.remove(&(client, buffer));
    }

    fn now_ms(&self) -> u32 {
        (time::Instant::now().as_nanos() / 1_000_000) as u32
    }
}

/// Minimal `poly-rt` filesystem [`BridgeHost`] for startup XDG launcher sync.
struct RtSyncHost;

impl BridgeHost for RtSyncHost {
    fn list_desktop_files(&self, home: &str) -> Vec<String> {
        let dir = fs::join(home, APPLICATIONS_DIR_REL);
        let Ok(entries) = fs::read_dir(&dir) else { return Vec::new() };
        let mut names: Vec<String> = entries.into_iter().map(|e| e.name).filter(|n| n.ends_with(".desktop")).collect();
        names.sort();
        names
    }

    fn read_home_file(&self, home: &str, rel_path: &str) -> Option<String> {
        fs::read_to_string(&fs::join(home, rel_path)).ok()
    }

    fn write_home_file(&mut self, home: &str, rel_path: &str, contents: &str) -> Result<(), String> {
        let path = fs::join(home, rel_path);
        if let Some((parent, _)) = path.rsplit_once('/')
            && !parent.is_empty()
        {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&path, contents.as_bytes()).map_err(|e| format!("{path}: {e}"))
    }

    fn remove_desktop_file(&mut self, home: &str, filename: &str) -> Result<(), String> {
        let path = fs::join(&fs::join(home, APPLICATIONS_DIR_REL), filename);
        let _ = fs::remove_file(&path);
        Ok(())
    }

    fn emit_wayland_commands(&mut self, _cmds: &[WaylandCommand]) {}
    fn emit_dbus_messages(&mut self, _msgs: &[Message]) {}
    fn deliver_input_event(&mut self, _event: &ForeignInputEvent) {}
    fn deliver_notification_callback(&mut self, _cb: &NotificationCallback) {}
    fn deliver_tray_event(&mut self, _event: &TrayEvent) {}
}

struct MacClientConn {
    stream: UnixStream,
}

struct RuntimeOpts {
    runtime_dir: String,
    socket: Option<String>,
    desktop: String,
    wait_ms: u64,
    sync_launchers: bool,
}

fn parse_opts() -> RuntimeOpts {
    let mut runtime_dir = poly_rt::env::var("XDG_RUNTIME_DIR")
        .map(String::from)
        .unwrap_or_else(|| format!("/run/user/{}", process::uid()));
    let mut socket = poly_rt::env::var("WAYLAND_DISPLAY").filter(|s| !s.is_empty()).map(String::from);
    let mut desktop = poly_rt::env::var("XDG_SESSION_DESKTOP")
        .or_else(|| poly_rt::env::var("XDG_CURRENT_DESKTOP"))
        .unwrap_or("wayland")
        .to_string();
    let mut wait_ms = DEFAULT_WAIT_MS;
    let mut sync_launchers = true;

    let mut args = poly_rt::env::args_str().skip(1);
    while let Some(arg) = args.next() {
        match arg {
            "--socket" => {
                if let Some(v) = args.next() {
                    socket = Some(v.to_string());
                }
            }
            "--runtime-dir" => {
                if let Some(v) = args.next() {
                    runtime_dir = v.to_string();
                }
            }
            "--desktop" => {
                if let Some(v) = args.next() {
                    desktop = v.to_string();
                }
            }
            "--wait-ms" => {
                if let Some(v) = args.next().and_then(|s| s.parse::<u64>().ok()) {
                    wait_ms = v;
                }
            }
            "--no-sync" => sync_launchers = false,
            _ => {}
        }
    }
    RuntimeOpts { runtime_dir, socket, desktop, wait_ms, sync_launchers }
}

fn detect_compositor_kind(desktop: &str) -> CompositorKind {
    let lower = desktop.to_ascii_lowercase();
    if lower.contains("kde") || lower.contains("plasma") || lower.contains("kwin") {
        CompositorKind::KdeKWin
    } else if lower.contains("gnome") || lower.contains("mutter") {
        CompositorKind::GnomeMutter
    } else if lower.contains("poly") {
        CompositorKind::PolyDesktop
    } else {
        CompositorKind::GenericWayland
    }
}

/// Guard against running two `poly-foreign-bridged` instances in the same session
/// (e.g. spawned by both `poly-compositor` and KDE/GNOME XDG autostart).
struct PidGuard {
    path: String,
}

impl PidGuard {
    fn acquire(runtime_dir: &str) -> Option<Self> {
        let _ = fs::create_dir_all(runtime_dir);
        let path = fs::join(runtime_dir, "poly-foreign-bridged.pid");
        let self_pid = process::id();
        if let Ok(text) = fs::read_to_string(&path)
            && let Ok(old_pid) = text.trim().parse::<u32>()
            && old_pid != self_pid
            && process::alive(old_pid)
        {
            let comm = fs::read_to_string(&format!("/proc/{old_pid}/comm")).unwrap_or_default();
            if comm.contains("poly-foreign") {
                poly_rt::println!("poly-foreign-bridged: already running (pid {old_pid}); exiting");
                return None;
            }
        }
        let _ = fs::write(&path, format!("{self_pid}\n").as_bytes());
        Some(Self { path })
    }
}

impl Drop for PidGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Scan `runtime_dir` for a foreign Wayland display socket (`wayland-0`, `wayland-1`, ...).
fn discover_wayland_socket(runtime_dir: &str, explicit: Option<&str>) -> Option<String> {
    if let Some(name) = explicit {
        let path = if name.starts_with('/') { name.to_string() } else { fs::join(runtime_dir, name) };
        if fs::metadata(&path).is_ok() {
            return Some(path);
        }
        return None;
    }
    let Ok(entries) = fs::read_dir(runtime_dir) else { return None };
    let mut candidates: Vec<String> =
        entries.into_iter().map(|e| e.name).filter(|n| n.starts_with("wayland-") && !n.ends_with(".lock")).collect();
    candidates.sort();
    candidates.into_iter().next().map(|n| fs::join(runtime_dir, &n))
}

fn connect_wayland_with_wait(runtime_dir: &str, explicit: Option<&str>, wait_ms: u64) -> Option<(UnixStream, String)> {
    let start = time::Instant::now().as_nanos();
    let deadline_ns = start.saturating_add(wait_ms.saturating_mul(1_000_000));
    let mut logged_wait = false;
    loop {
        if let Some(path) = discover_wayland_socket(runtime_dir, explicit)
            && let Ok(stream) = UnixStream::connect(&path)
        {
            return Some((stream, path));
        }
        if time::Instant::now().as_nanos() >= deadline_ns {
            return None;
        }
        if !logged_wait {
            poly_rt::println!("poly-foreign-bridged: waiting for Wayland display in {runtime_dir}");
            logged_wait = true;
        }
        let _ = time::sleep(Duration::from_millis(SOCKET_POLL_MS));
    }
}

fn flush_wayland(stream: &UnixStream, frames: Vec<OutFrame>) -> bool {
    for frame in frames {
        let mut at = 0usize;
        let mut fds: Vec<Handle> = frame.fds.iter().map(|f| f.0 as Handle).collect();
        while at < frame.bytes.len() {
            match stream.send_with_handles(&frame.bytes[at..], &fds) {
                Ok(0) => return false,
                Ok(n) => {
                    at += n;
                    fds.clear();
                }
                Err(poly_rt::Error::Interrupted) => {}
                Err(_) => return false,
            }
        }
    }
    true
}

fn write_all_handle(handle: Handle, mut bytes: &[u8]) -> bool {
    while !bytes.is_empty() {
        match sys::write(handle, bytes) {
            Ok(0) => return false,
            Ok(n) => bytes = &bytes[n..],
            Err(poly_rt::Error::Interrupted) => {}
            Err(_) => return false,
        }
    }
    true
}

/// Native entry point called by `/bin/poly-foreign-bridged`.
pub fn main() -> i32 {
    let opts = parse_opts();
    let Some(_guard) = PidGuard::acquire(&opts.runtime_dir) else {
        return 0;
    };

    if opts.sync_launchers
        && let Some(home) = poly_rt::env::var("HOME")
        && !home.is_empty()
    {
        let cfg = BridgeDaemonConfig::new(home, &opts.desktop);
        let mut daemon = BridgeDaemon::new(cfg);
        let mut sync_host = RtSyncHost;
        let _ = daemon.dispatch(DaemonEvent::Startup, &mut sync_host);
    }

    let Some((wl_stream, wl_path)) = connect_wayland_with_wait(&opts.runtime_dir, opts.socket.as_deref(), opts.wait_ms)
    else {
        poly_rt::eprintln!("poly-foreign-bridged: timed out waiting for Wayland socket in {}", opts.runtime_dir);
        return 1;
    };
    poly_rt::println!("poly-foreign-bridged: connected to Wayland compositor at {wl_path}");

    let comp_kind = detect_compositor_kind(&opts.desktop);
    let mut relay = RelayCore::new(comp_kind);
    let mut host = NativeRelayHost::new(None);
    let mut buf = vec![0u8; 16 * 1024];

    // Complete Wayland registry discovery + global binding roundtrips before opening `/dev/win32k`.
    if !flush_wayland(&wl_stream, relay.take_wayland_frames()) {
        poly_rt::eprintln!("poly-foreign-bridged: Wayland send failed during handshake");
        return 1;
    }
    while !relay.is_ready() {
        let mut got_fds = Vec::new();
        match wl_stream.recv_with_handles(&mut buf, &mut got_fds) {
            Ok(0) => {
                poly_rt::eprintln!("poly-foreign-bridged: Wayland compositor closed during handshake");
                return 1;
            }
            Ok(n) => {
                let fds = got_fds.into_iter().map(|h| Fd(h as i32)).collect();
                relay.receive_wayland(&buf[..n], fds, &mut host);
                if !flush_wayland(&wl_stream, relay.take_wayland_frames()) {
                    return 1;
                }
                if let Some(err) = relay.protocol_error() {
                    poly_rt::eprintln!("poly-foreign-bridged: Wayland handshake error: {err}");
                    return 1;
                }
            }
            Err(poly_rt::Error::Interrupted) => {}
            Err(e) => {
                poly_rt::eprintln!("poly-foreign-bridged: Wayland recv failed: {e}");
                return 1;
            }
        }
    }

    if !relay.has_required_globals() {
        poly_rt::eprintln!(
            "poly-foreign-bridged: compositor missing required globals (wl_compositor/wl_shm/xdg_wm_base)"
        );
        return 1;
    }

    let (ow, oh, oscale) = relay.output_size();
    poly_rt::println!("poly-foreign-bridged: Wayland ready ({ow}x{oh} scale {oscale})");

    // Open `/dev/win32k` and send our greeting so win32k replays existing Windows surfaces.
    let win32_file = match File::open_with(win32::DEVICE, open::READ | open::WRITE | open::NONBLOCK, 0) {
        Ok(f) => {
            let hello = relay.encode_win32_hello();
            if write_all_handle(f.handle(), &hello) {
                poly_rt::println!("poly-foreign-bridged: listening on {} ({ow}x{oh})", win32::DEVICE);
                host.win32_fd = Some(f.handle());
                Some(f)
            } else {
                poly_rt::eprintln!("poly-foreign-bridged: failed to greet {}", win32::DEVICE);
                None
            }
        }
        Err(e) => {
            poly_rt::println!("poly-foreign-bridged: {} unavailable ({e})", win32::DEVICE);
            None
        }
    };

    // Bind `$XDG_RUNTIME_DIR/poly-macos-ws` for macOS AppKit clients.
    let mac_path = fs::join(&opts.runtime_dir, macws::DEFAULT_SOCKET_NAME);
    let _ = fs::remove_file(&mac_path);
    let mac_listener = match UnixListener::bind(&mac_path) {
        Ok(l) => {
            let _ = fs::set_mode(&mac_path, 0o666);
            poly_rt::println!("poly-foreign-bridged: listening on {mac_path}");
            Some(l)
        }
        Err(e) => {
            poly_rt::println!("poly-foreign-bridged: macOS Window Server bridge unavailable ({mac_path}: {e})");
            None
        }
    };

    let mut mac_clients: BTreeMap<u32, MacClientConn> = BTreeMap::new();
    let mut next_mac_id: u32 = 1;

    // Main event loop: multiplex Wayland, `/dev/win32k`, and `poly-macos-ws`.
    loop {
        let mut pfds = Vec::new();
        let wl_idx = pfds.len();
        pfds.push(PollEntry { handle: wl_stream.handle(), events: events::READABLE, revents: 0 });
        let win_idx = win32_file.as_ref().map(|f| {
            let i = pfds.len();
            pfds.push(PollEntry { handle: f.handle(), events: events::READABLE, revents: 0 });
            i
        });
        let mac_listen_idx = mac_listener.as_ref().map(|l| {
            let i = pfds.len();
            pfds.push(PollEntry { handle: l.handle(), events: events::READABLE, revents: 0 });
            i
        });
        let mac_ids: Vec<u32> = mac_clients.keys().copied().collect();
        let mac_base = pfds.len();
        for &cid in &mac_ids {
            pfds.push(PollEntry { handle: mac_clients[&cid].stream.handle(), events: events::READABLE, revents: 0 });
        }

        match poll::poll(&mut pfds, Some(Duration::from_millis(500))) {
            Ok(_) => {}
            Err(poly_rt::Error::Interrupted) => continue,
            Err(_) => break,
        }

        // 1. Wayland compositor events.
        if pfds[wl_idx].revents != 0 {
            let mut got_fds = Vec::new();
            match wl_stream.recv_with_handles(&mut buf, &mut got_fds) {
                Ok(0) => {
                    poly_rt::println!("poly-foreign-bridged: foreign Wayland compositor disconnected");
                    break;
                }
                Ok(n) => {
                    let fds = got_fds.into_iter().map(|h| Fd(h as i32)).collect();
                    relay.receive_wayland(&buf[..n], fds, &mut host);
                }
                Err(poly_rt::Error::Interrupted | poly_rt::Error::WouldBlock) => {}
                Err(_) => break,
            }
        }

        // 2. `/dev/win32k` records (Windows apps).
        if let (Some(idx), Some(wf)) = (win_idx, win32_file.as_ref())
            && pfds[idx].revents != 0
        {
            loop {
                match sys::read(wf.handle(), &mut buf) {
                    Ok(0) | Err(poly_rt::Error::WouldBlock) => break,
                    Ok(n) => relay.receive_win32(&buf[..n], &mut host),
                    Err(poly_rt::Error::Interrupted) => continue,
                    Err(_) => break,
                }
            }
        }

        // 3. New macOS client connections.
        if let (Some(idx), Some(listener)) = (mac_listen_idx, mac_listener.as_ref())
            && pfds[idx].revents & events::READABLE != 0
            && let Ok(stream) = listener.accept()
        {
            let cid = next_mac_id;
            next_mac_id = next_mac_id.wrapping_add(1).max(1);
            mac_clients.insert(cid, MacClientConn { stream });
        }

        // 4. Existing macOS client records + SCM_RIGHTS SHM handles.
        let mut mac_gone = Vec::new();
        for (i, &cid) in mac_ids.iter().enumerate() {
            if pfds[mac_base + i].revents == 0 {
                continue;
            }
            let Some(conn) = mac_clients.get_mut(&cid) else { continue };
            let mut got_fds = Vec::new();
            match conn.stream.recv_with_handles(&mut buf, &mut got_fds) {
                Ok(0) => {
                    mac_gone.push(cid);
                    continue;
                }
                Ok(n) => {
                    host.queue_macos_fds(cid, got_fds);
                    relay.receive_macos(cid, &buf[..n], &mut host);
                }
                Err(poly_rt::Error::Interrupted | poly_rt::Error::WouldBlock) => {}
                Err(_) => mac_gone.push(cid),
            }
        }
        for cid in mac_gone {
            mac_clients.remove(&cid);
            relay.disconnect_macos_client(cid, &mut host);
            host.drop_macos_client(cid);
        }

        // 5. Flush outbound Wayland requests, Win32 input/releases, and macOS events.
        if !flush_wayland(&wl_stream, relay.take_wayland_frames()) {
            break;
        }
        if let Some(err) = relay.protocol_error() {
            poly_rt::eprintln!("poly-foreign-bridged: Wayland protocol error: {err}");
            break;
        }
        let win_out = relay.take_win32_output();
        if !win_out.is_empty()
            && let Some(wf) = win32_file.as_ref()
        {
            let _ = write_all_handle(wf.handle(), &win_out);
        }
        for (cid, bytes) in relay.take_macos_outputs() {
            if let Some(conn) = mac_clients.get(&cid) {
                let _ = write_all_handle(conn.stream.handle(), &bytes);
            }
        }
    }

    relay.shutdown(&mut host);
    let _ = flush_wayland(&wl_stream, relay.take_wayland_frames());
    if mac_listener.is_some() {
        let _ = fs::remove_file(&mac_path);
    }
    poly_rt::println!("poly-foreign-bridged: exited cleanly");
    0
}
