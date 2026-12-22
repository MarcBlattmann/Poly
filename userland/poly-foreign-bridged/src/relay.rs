//! Zero-I/O Wayland client relay for `/bin/poly-foreign-bridged`.
//!
//! Bridges live Windows (`poly_win32k::link`, `/dev/win32k`) and macOS
//! (`poly_appkit::window_server`, `$XDG_RUNTIME_DIR/poly-macos-ws`) windows
//! into a foreign Wayland compositor (`kwin_wayland`, `mutter`, `weston`,
//! `sway`, or `poly-compositor`) using standard `wl_compositor`, `wl_shm`,
//! `xdg_wm_base`, `xdg_surface`, `xdg_toplevel`, `xdg_popup`,
//! `zxdg_decoration_manager_v1`, `wl_seat` (`wl_pointer` / `wl_keyboard`),
//! and `wl_output`.
//!
//! All OS I/O (memory objects, socket sends, `/dev/win32k` `READ_BUFFER`
//! ioctl and layer mappings, macOS SHM mappings) lives behind [`RelayHost`],
//! so the entire protocol state machine is unit-tested on the host against
//! `poly_wayland::server::Server`, `poly_win32k::desktop::Desktop`, and
//! `poly_appkit::window_server::WindowServerBridge`.

use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use poly_appkit::window_server as macws;
use poly_foreign_bridge::wayland_bridge::CompositorKind;
use poly_wayland::protocol::{
    interface, wl_buffer, wl_callback, wl_compositor, wl_display, wl_keyboard, wl_output, wl_pointer, wl_registry,
    wl_seat, wl_shm, wl_shm_pool, wl_surface, xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base,
    zxdg_decoration_manager_v1, zxdg_toplevel_decoration_v1,
};
use poly_wayland::wire::{self, Arg, ArgKind, Fd, Header, Interface, Message, NewObject, ObjectId};
use poly_win32k::frame::FrameMetrics;
use poly_win32k::link::{self as win32, Record as _};

/// Maximum backing surface size accepted from a Windows or macOS client (64 MiB).
pub const MAX_SURFACE_BYTES: usize = 64 << 20;
/// Maximum pixel dimension accepted for a relayed surface.
pub const MAX_SURFACE_DIM: u32 = 16_384;
/// Default output dimensions before `wl_output.mode` reports the real size.
pub const DEFAULT_OUTPUT_WIDTH: u32 = 1280;
pub const DEFAULT_OUTPUT_HEIGHT: u32 = 800;

/// One outbound Wayland wire frame (coalesced non-fd requests, or a single
/// fd-bearing request with its attached handles).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutFrame {
    pub bytes: Vec<u8>,
    pub fds: Vec<Fd>,
}

/// Identifies which foreign world owns a Wayland surface created by [`RelayCore`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SurfaceOwner {
    Windows(win32::SurfaceId),
    MacOs { client: u32, surface: macws::SurfaceId },
}

/// Host I/O hooks implemented by the `poly-rt` runtime and by in-memory host tests.
pub trait RelayHost {
    /// Allocate a shared-memory backing buffer of `len` bytes and return
    /// `(shm_id, fd_for_wl_shm_create_pool)`.
    fn alloc_shm(&mut self, len: usize) -> Option<(u64, Fd)>;
    /// Write `data` into previously allocated `shm_id` at byte `offset`.
    fn write_shm(&mut self, shm_id: u64, offset: usize, data: &[u8]);
    /// Release `shm_id` and its mapping/handle.
    fn free_shm(&mut self, shm_id: u64);
    /// Close a file descriptor received from the Wayland compositor (e.g. keymap fd).
    fn close_fd(&mut self, fd: Fd);
    /// Copy rows `row..row+rows` of Win32 surface buffer `buffer` into `dst`
    /// (`READ_BUFFER` ioctl on `/dev/win32k`).
    fn win32_read_rows(&mut self, buffer: win32::BufferId, row: u32, rows: u32, stride: u32, dst: &mut [u8]) -> bool;
    /// Map a Win32 DXGI/DirectComposition layer buffer from `/dev/win32k`.
    fn win32_map_layer(&mut self, buffer: win32::BufferId, len: usize);
    /// Unmap a Win32 layer buffer.
    fn win32_unmap_layer(&mut self, buffer: win32::BufferId);
    /// Borrow the raw pointer and byte length of a mapped Win32 layer buffer.
    fn win32_layer_pixels(&self, buffer: win32::BufferId) -> Option<(*const u8, usize)>;
    /// Attach/map an incoming macOS client SHM handle for `(client, buffer)`.
    fn macos_attach_buffer(&mut self, _client: u32, _buffer: macws::BufferId, _shm_len: usize) {}
    /// Read the latest bytes of a connected macOS client's SHM buffer into `dst`.
    fn macos_read_buffer(&self, client: u32, buffer: macws::BufferId, dst: &mut [u8]) -> bool;
    /// Release a macOS client's mapped SHM buffer.
    fn macos_drop_buffer(&mut self, client: u32, buffer: macws::BufferId);
    /// Monotonic millisecond timestamp for input events.
    fn now_ms(&self) -> u32;
}

/// Low-level Wayland wire connection state (object table, framing, outbound frames).
#[derive(Debug)]
struct WaylandWire {
    next_id: u32,
    objects: BTreeMap<u32, &'static Interface>,
    input: Vec<u8>,
    fds: VecDeque<Fd>,
    out_frames: Vec<OutFrame>,
    protocol_error: Option<String>,
}

impl WaylandWire {
    fn new() -> Self {
        let mut objects = BTreeMap::new();
        objects.insert(ObjectId::DISPLAY.0, &wl_display::INTERFACE);
        Self {
            next_id: 2,
            objects,
            input: Vec::new(),
            fds: VecDeque::new(),
            out_frames: Vec::new(),
            protocol_error: None,
        }
    }

    fn new_id(&mut self, iface: &'static Interface) -> ObjectId {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(2);
        self.objects.insert(id, iface);
        ObjectId(id)
    }

    fn forget(&mut self, id: ObjectId) {
        self.objects.remove(&id.0);
    }

    fn send(&mut self, object: ObjectId, msg: impl Message) {
        let opcode = msg.opcode();
        let args = msg.into_args();
        let mut bytes = Vec::new();
        let mut fds = Vec::new();
        if wire::encode(&mut bytes, &mut fds, object, opcode, &args).is_err() {
            return;
        }
        if fds.is_empty()
            && let Some(last) = self.out_frames.last_mut()
            && last.fds.is_empty()
        {
            last.bytes.extend_from_slice(&bytes);
            return;
        }
        self.out_frames.push(OutFrame { bytes, fds });
    }

    fn take_frames(&mut self) -> Vec<OutFrame> {
        core::mem::take(&mut self.out_frames)
    }

    fn receive(&mut self, bytes: &[u8], fds: Vec<Fd>) -> Vec<IncomingMsg> {
        self.input.extend_from_slice(bytes);
        self.fds.extend(fds);
        let mut out = Vec::new();
        let mut at = 0;
        while let Some(h) = Header::parse(&self.input[at..]) {
            let size = usize::from(h.size);
            if size < wire::HEADER_SIZE || size % 4 != 0 {
                self.protocol_error = Some(format!("bad Wayland message size {size}"));
                self.input.clear();
                return out;
            }
            if self.input.len() - at < size {
                break;
            }
            let body = &self.input[at + wire::HEADER_SIZE..at + size];
            at += size;
            let Some(iface) = self.objects.get(&h.object.0).copied() else {
                continue;
            };
            let Some(desc) = iface.events.get(usize::from(h.opcode)) else {
                continue;
            };
            let fds_q = &mut self.fds;
            match wire::decode_args(desc, body, &mut || fds_q.pop_front()) {
                Ok(args) => {
                    for (a, d) in args.iter().zip(desc.args) {
                        if let (Arg::NewId(id), ArgKind::NewId, Some(name)) = (a, d.kind, d.interface)
                            && let Some(i) = interface(name)
                        {
                            self.objects.insert(id.0, i);
                        }
                    }
                    if desc.destructor {
                        self.objects.remove(&h.object.0);
                    }
                    out.push(IncomingMsg { object: h.object, interface: iface.name, opcode: h.opcode, args });
                }
                Err(e) => {
                    self.protocol_error = Some(format!("{}.{}: {e}", iface.name, desc.name));
                }
            }
        }
        self.input.drain(..at);
        out
    }
}

#[derive(Debug)]
struct IncomingMsg {
    object: ObjectId,
    interface: &'static str,
    opcode: u16,
    args: Vec<Arg>,
}

/// One double-buffered `wl_shm` slot backing a relayed Wayland surface.
#[derive(Debug)]
struct ShmSlot {
    shm_id: u64,
    wl_buffer: ObjectId,
    width: u32,
    height: u32,
    stride: u32,
    wl_format: u32,
    busy: bool,
    dirty_all: bool,
}

/// Active Wayland objects for one mapped Windows or macOS surface.
#[derive(Debug)]
struct BoundSurface {
    wl_surface: ObjectId,
    xdg_surface: ObjectId,
    toplevel: Option<ObjectId>,
    popup: Option<ObjectId>,
    decoration: Option<ObjectId>,
    configured: bool,
    pending_size: (i32, i32),
    slots: Vec<ShmSlot>,
    has_committed_buffer: bool,
}

type LayerPlace = (i32, i32, (u32, u32, u32, u32));

/// Layer overlay attached to a Windows surface (DXGI / DirectComposition).
#[derive(Clone, Debug, Default)]
struct Win32Layer {
    buffers: BTreeMap<win32::BufferId, (u32, u32, u32)>,
    place: Option<LayerPlace>,
    current: Option<win32::BufferId>,
}

/// Tracked state of one Windows (`win32k`) surface.
#[derive(Debug)]
struct Win32Window {
    kind: win32::SurfaceKind,
    owner: win32::SurfaceId,
    framed: bool,
    title: String,
    geometry: (i32, i32, u32, u32),
    shown: bool,
    buffer: Option<(win32::BufferId, u32, u32, u32, win32::PixelFormat)>,
    /// Latest composited pixel image (`stride * height` bytes, BGRA/BGRX).
    staging: Vec<u8>,
    layers: BTreeMap<win32::LayerId, Win32Layer>,
    pending_commit: bool,
    bound: Option<BoundSurface>,
}

/// Tracked state of one macOS (`AppKit` Window Server) surface.
#[derive(Debug)]
struct MacOsWindow {
    framed: bool,
    title: String,
    geometry: (i32, i32, u32, u32),
    scale: u32,
    visible: bool,
    buffer: Option<(macws::BufferId, u32, u32, u32, macws::PixelFormat)>,
    staging: Vec<u8>,
    pending_commit: bool,
    bound: Option<BoundSurface>,
}

/// Handshake phase with the foreign Wayland compositor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandshakePhase {
    /// Waiting for `wl_registry` globals + first `wl_display.sync`.
    Discovery,
    /// Globals bound; waiting for second `wl_display.sync` (`wl_output` / `wl_seat`).
    Binding,
    /// Ready to relay Windows and macOS windows.
    Ready,
}

/// Core Wayland <-> Win32 / macOS relay engine.
#[derive(Debug)]
pub struct RelayCore {
    compositor_kind: CompositorKind,
    wire: WaylandWire,
    phase: HandshakePhase,
    registry: ObjectId,
    sync_cb: Option<ObjectId>,
    globals: Vec<(u32, String, u32)>,
    wl_compositor: Option<ObjectId>,
    wl_shm: Option<ObjectId>,
    xdg_wm_base: Option<ObjectId>,
    decoration_manager: Option<ObjectId>,
    wl_seat: Option<ObjectId>,
    wl_pointer: Option<ObjectId>,
    wl_keyboard: Option<ObjectId>,
    wl_output: Option<ObjectId>,
    output_width: u32,
    output_height: u32,
    output_scale: u32,
    /// Last button press serial (for `xdg_toplevel.move` / `xdg_toplevel.resize`).
    last_button_serial: u32,
    /// Current pointer focus and surface-local logical coordinates.
    pointer_focus: Option<SurfaceOwner>,
    pointer_pos: (i32, i32),
    /// Current keyboard focus.
    keyboard_focus: Option<SurfaceOwner>,
    /// Windows surfaces keyed by `win32::SurfaceId`.
    win32_windows: BTreeMap<win32::SurfaceId, Win32Window>,
    win32_stream: win32::Stream<win32::ToCompositor>,
    win32_out: Vec<u8>,
    /// macOS surfaces keyed by `(client_id, surface_id)`.
    macos_windows: BTreeMap<(u32, macws::SurfaceId), MacOsWindow>,
    macos_streams: BTreeMap<u32, macws::Stream<macws::ToCompositor>>,
    macos_out: BTreeMap<u32, Vec<u8>>,
    /// Reverse object-ID maps for inbound Wayland events.
    surface_to_owner: BTreeMap<ObjectId, SurfaceOwner>,
    xdg_surface_to_owner: BTreeMap<ObjectId, SurfaceOwner>,
    toplevel_to_owner: BTreeMap<ObjectId, SurfaceOwner>,
    popup_to_owner: BTreeMap<ObjectId, SurfaceOwner>,
    buffer_to_owner: BTreeMap<ObjectId, SurfaceOwner>,
}

impl RelayCore {
    /// Start a new relay session and queue the initial `wl_display.get_registry` + `sync`.
    pub fn new(compositor_kind: CompositorKind) -> Self {
        let mut wire = WaylandWire::new();
        let registry = wire.new_id(&wl_registry::INTERFACE);
        wire.send(ObjectId::DISPLAY, wl_display::Request::GetRegistry { registry });
        let sync_cb = wire.new_id(&wl_callback::INTERFACE);
        wire.send(ObjectId::DISPLAY, wl_display::Request::Sync { callback: sync_cb });
        Self {
            compositor_kind,
            wire,
            phase: HandshakePhase::Discovery,
            registry,
            sync_cb: Some(sync_cb),
            globals: Vec::new(),
            wl_compositor: None,
            wl_shm: None,
            xdg_wm_base: None,
            decoration_manager: None,
            wl_seat: None,
            wl_pointer: None,
            wl_keyboard: None,
            wl_output: None,
            output_width: DEFAULT_OUTPUT_WIDTH,
            output_height: DEFAULT_OUTPUT_HEIGHT,
            output_scale: 1,
            last_button_serial: 0,
            pointer_focus: None,
            pointer_pos: (0, 0),
            keyboard_focus: None,
            win32_windows: BTreeMap::new(),
            win32_stream: win32::Stream::new(),
            win32_out: Vec::new(),
            macos_windows: BTreeMap::new(),
            macos_streams: BTreeMap::new(),
            macos_out: BTreeMap::new(),
            surface_to_owner: BTreeMap::new(),
            xdg_surface_to_owner: BTreeMap::new(),
            toplevel_to_owner: BTreeMap::new(),
            popup_to_owner: BTreeMap::new(),
            buffer_to_owner: BTreeMap::new(),
        }
    }

    pub const fn phase(&self) -> HandshakePhase {
        self.phase
    }

    pub const fn is_ready(&self) -> bool {
        matches!(self.phase, HandshakePhase::Ready)
    }

    pub fn protocol_error(&self) -> Option<&str> {
        self.wire.protocol_error.as_deref()
    }

    pub const fn output_size(&self) -> (u32, u32, u32) {
        (self.output_width, self.output_height, self.output_scale)
    }

    pub fn has_required_globals(&self) -> bool {
        self.wl_compositor.is_some() && self.wl_shm.is_some() && self.xdg_wm_base.is_some()
    }

    pub fn win32_window_count(&self) -> usize {
        self.win32_windows.len()
    }

    pub fn macos_window_count(&self) -> usize {
        self.macos_windows.len()
    }

    /// Encode the initial `/dev/win32k` greeting matching the foreign compositor's output.
    pub fn encode_win32_hello(&self) -> Vec<u8> {
        let mut out = Vec::new();
        win32::FromCompositor::Hello {
            version: win32::VERSION,
            width: self.output_width,
            height: self.output_height,
            scale: self.output_scale.max(1),
            frame: FrameMetrics::POLY,
        }
        .encode(&mut out);
        out
    }

    /// Drain outbound Wayland wire frames to send to the foreign compositor.
    pub fn take_wayland_frames(&mut self) -> Vec<OutFrame> {
        self.wire.take_frames()
    }

    /// Drain outbound bytes to write to `/dev/win32k`.
    pub fn take_win32_output(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.win32_out)
    }

    /// Drain outbound bytes for each connected macOS Window Server client.
    pub fn take_macos_outputs(&mut self) -> Vec<(u32, Vec<u8>)> {
        let mut out = Vec::new();
        for (&cid, bytes) in &mut self.macos_out {
            if !bytes.is_empty() {
                out.push((cid, core::mem::take(bytes)));
            }
        }
        self.macos_out.retain(|_, v| !v.is_empty());
        out
    }

    /// Process raw bytes and file descriptors received from the foreign Wayland compositor.
    pub fn receive_wayland(&mut self, bytes: &[u8], fds: Vec<Fd>, host: &mut dyn RelayHost) {
        let msgs = self.wire.receive(bytes, fds);
        for msg in msgs {
            self.handle_wayland_msg(msg, host);
        }
    }

    /// Process raw bytes read from `/dev/win32k`.
    pub fn receive_win32(&mut self, bytes: &[u8], host: &mut dyn RelayHost) {
        self.win32_stream.push(bytes);
        while let Some(rec) = self.win32_stream.next_record() {
            if let Ok(rec) = rec {
                self.handle_win32_record(rec, host);
            }
        }
    }

    /// Process raw bytes read from a connected macOS client `client`.
    pub fn receive_macos(&mut self, client: u32, bytes: &[u8], host: &mut dyn RelayHost) {
        let stream = self.macos_streams.entry(client).or_default();
        stream.push(bytes);
        let mut records = Vec::new();
        while let Some(rec) = stream.next_record() {
            if let Ok(rec) = rec {
                records.push(rec);
            }
        }
        for rec in records {
            self.handle_macos_record(client, rec, host);
        }
    }

    /// Clean up all surfaces belonging to a disconnected macOS client.
    pub fn disconnect_macos_client(&mut self, client: u32, host: &mut dyn RelayHost) {
        self.macos_streams.remove(&client);
        self.macos_out.remove(&client);
        let keys: Vec<(u32, macws::SurfaceId)> =
            self.macos_windows.range((client, 0)..=(client, macws::SurfaceId::MAX)).map(|(k, _)| *k).collect();
        for key in keys {
            if let Some(mut win) = self.macos_windows.remove(&key) {
                self.unbind_surface(&mut win.bound, SurfaceOwner::MacOs { client: key.0, surface: key.1 }, host);
                if let Some((buf, ..)) = win.buffer.take() {
                    host.macos_drop_buffer(client, buf);
                }
            }
        }
    }

    /// Tear down all active Wayland bindings and free host SHM slots before shutdown.
    pub fn shutdown(&mut self, host: &mut dyn RelayHost) {
        let win_ids: Vec<win32::SurfaceId> = self.win32_windows.keys().copied().collect();
        for sid in win_ids {
            if let Some(mut w) = self.win32_windows.remove(&sid) {
                self.unbind_surface(&mut w.bound, SurfaceOwner::Windows(sid), host);
                for layer in w.layers.into_values() {
                    for buf in layer.buffers.into_keys() {
                        host.win32_unmap_layer(buf);
                    }
                }
            }
        }
        let mac_ids: Vec<(u32, macws::SurfaceId)> = self.macos_windows.keys().copied().collect();
        for key in mac_ids {
            if let Some(mut w) = self.macos_windows.remove(&key) {
                self.unbind_surface(&mut w.bound, SurfaceOwner::MacOs { client: key.0, surface: key.1 }, host);
                if let Some((buf, ..)) = w.buffer.take() {
                    host.macos_drop_buffer(key.0, buf);
                }
            }
        }
    }

    // ---- Wayland inbound dispatch ------------------------------------------

    fn handle_wayland_msg(&mut self, msg: IncomingMsg, host: &mut dyn RelayHost) {
        match msg.interface {
            "wl_display" => {
                if let Ok(ev) = wl_display::Event::from_args(msg.opcode, msg.args) {
                    match ev {
                        wl_display::Event::Error { object_id, code, message } => {
                            self.wire.protocol_error =
                                Some(format!("wl_display error on obj {} code {code}: {message}", object_id.0));
                        }
                        wl_display::Event::DeleteId { id } => {
                            self.wire.objects.remove(&id);
                        }
                    }
                }
            }
            "wl_registry" if msg.object == self.registry => {
                if let Ok(wl_registry::Event::Global { name, interface, version }) =
                    wl_registry::Event::from_args(msg.opcode, msg.args)
                {
                    self.globals.push((name, interface, version));
                }
            }
            "wl_callback" if self.sync_cb == Some(msg.object) => {
                self.sync_cb = None;
                match self.phase {
                    HandshakePhase::Discovery => {
                        self.bind_globals();
                        let cb = self.wire.new_id(&wl_callback::INTERFACE);
                        self.wire.send(ObjectId::DISPLAY, wl_display::Request::Sync { callback: cb });
                        self.sync_cb = Some(cb);
                        self.phase = HandshakePhase::Binding;
                    }
                    HandshakePhase::Binding => {
                        self.phase = HandshakePhase::Ready;
                    }
                    HandshakePhase::Ready => {}
                }
            }
            "wl_output" if self.wl_output == Some(msg.object) => {
                if let Ok(ev) = wl_output::Event::from_args(msg.opcode, msg.args) {
                    match ev {
                        wl_output::Event::Mode { flags, width, height, .. } => {
                            // WL_OUTPUT_MODE_CURRENT = 0x1
                            if (flags & 1 != 0 || self.output_width == DEFAULT_OUTPUT_WIDTH) && width > 0 && height > 0
                            {
                                self.output_width = width as u32;
                                self.output_height = height as u32;
                            }
                        }
                        wl_output::Event::Scale { factor } if factor > 0 => {
                            self.output_scale = factor as u32;
                        }
                        _ => {}
                    }
                }
            }
            "wl_seat" if self.wl_seat == Some(msg.object) => {
                if let Ok(wl_seat::Event::Capabilities { capabilities }) =
                    wl_seat::Event::from_args(msg.opcode, msg.args)
                {
                    // WL_SEAT_CAPABILITY_POINTER = 1, KEYBOARD = 2
                    if capabilities & 1 != 0 && self.wl_pointer.is_none() {
                        let ptr = self.wire.new_id(&wl_pointer::INTERFACE);
                        self.wire.send(msg.object, wl_seat::Request::GetPointer { id: ptr });
                        self.wl_pointer = Some(ptr);
                    }
                    if capabilities & 2 != 0 && self.wl_keyboard.is_none() {
                        let kbd = self.wire.new_id(&wl_keyboard::INTERFACE);
                        self.wire.send(msg.object, wl_seat::Request::GetKeyboard { id: kbd });
                        self.wl_keyboard = Some(kbd);
                    }
                }
            }
            "xdg_wm_base" if self.xdg_wm_base == Some(msg.object) => {
                if let Ok(xdg_wm_base::Event::Ping { serial }) = xdg_wm_base::Event::from_args(msg.opcode, msg.args) {
                    self.wire.send(msg.object, xdg_wm_base::Request::Pong { serial });
                }
            }
            "xdg_toplevel" => {
                if let Ok(ev) = xdg_toplevel::Event::from_args(msg.opcode, msg.args)
                    && let Some(&owner) = self.toplevel_to_owner.get(&msg.object)
                {
                    match ev {
                        xdg_toplevel::Event::Configure { width, height, .. } => {
                            if let Some(bound) = self.bound_mut(owner) {
                                bound.pending_size = (width, height);
                            }
                        }
                        xdg_toplevel::Event::Close => match owner {
                            SurfaceOwner::Windows(surface) => {
                                self.send_win32(win32::FromCompositor::Request {
                                    surface,
                                    request: win32::Request::Close,
                                });
                            }
                            SurfaceOwner::MacOs { client, surface } => {
                                self.send_macos(client, macws::FromCompositor::CloseRequested { surface });
                            }
                        },
                        _ => {}
                    }
                }
            }
            "xdg_popup" => {
                if let Ok(xdg_popup::Event::PopupDone) = xdg_popup::Event::from_args(msg.opcode, msg.args)
                    && let Some(&owner) = self.popup_to_owner.get(&msg.object)
                {
                    match owner {
                        SurfaceOwner::Windows(surface) => {
                            self.send_win32(win32::FromCompositor::Request { surface, request: win32::Request::Close });
                        }
                        SurfaceOwner::MacOs { client, surface } => {
                            self.send_macos(client, macws::FromCompositor::CloseRequested { surface });
                        }
                    }
                }
            }
            "xdg_surface" => {
                if let Ok(xdg_surface::Event::Configure { serial }) =
                    xdg_surface::Event::from_args(msg.opcode, msg.args)
                    && let Some(&owner) = self.xdg_surface_to_owner.get(&msg.object)
                {
                    self.wire.send(msg.object, xdg_surface::Request::AckConfigure { serial });
                    let (pending_w, pending_h) = if let Some(bound) = self.bound_mut(owner) {
                        bound.configured = true;
                        bound.pending_size
                    } else {
                        (0, 0)
                    };
                    if pending_w > 0 && pending_h > 0 {
                        match owner {
                            SurfaceOwner::Windows(surface) => {
                                if let Some(w) = self.win32_windows.get(&surface) {
                                    let (x, y, cur_w, cur_h) = w.geometry;
                                    if (pending_w as u32, pending_h as u32) != (cur_w, cur_h) {
                                        self.send_win32(win32::FromCompositor::Configure {
                                            surface,
                                            x,
                                            y,
                                            width: pending_w as u32,
                                            height: pending_h as u32,
                                        });
                                    }
                                }
                            }
                            SurfaceOwner::MacOs { client, surface } => {
                                if let Some(w) = self.macos_windows.get(&(client, surface))
                                    && (pending_w as u32, pending_h as u32) != (w.geometry.2, w.geometry.3)
                                {
                                    self.send_macos(
                                        client,
                                        macws::FromCompositor::Resize {
                                            surface,
                                            width: pending_w as u32,
                                            height: pending_h as u32,
                                        },
                                    );
                                }
                            }
                        }
                    }
                    // Now that xdg_surface is configured, flush any staged pixels!
                    self.present_if_ready(owner, None, host);
                }
            }
            "wl_buffer" => {
                if let Ok(wl_buffer::Event::Release) = wl_buffer::Event::from_args(msg.opcode, msg.args)
                    && let Some(&owner) = self.buffer_to_owner.get(&msg.object)
                    && let Some(bound) = self.bound_mut(owner)
                {
                    for slot in &mut bound.slots {
                        if slot.wl_buffer == msg.object {
                            slot.busy = false;
                        }
                    }
                }
            }
            "wl_pointer" if self.wl_pointer == Some(msg.object) => {
                if let Ok(ev) = wl_pointer::Event::from_args(msg.opcode, msg.args) {
                    self.handle_pointer_event(ev, host.now_ms());
                }
            }
            "wl_keyboard" if self.wl_keyboard == Some(msg.object) => {
                if let Ok(ev) = wl_keyboard::Event::from_args(msg.opcode, msg.args) {
                    self.handle_keyboard_event(ev, host);
                }
            }
            _ => {}
        }
    }

    fn bind_globals(&mut self) {
        let globals = self.globals.clone();
        for (name, iface, version) in globals {
            match iface.as_str() {
                "wl_compositor" if self.wl_compositor.is_none() => {
                    let id = self.bind_global(name, "wl_compositor", version.min(4), &wl_compositor::INTERFACE);
                    self.wl_compositor = Some(id);
                }
                "wl_shm" if self.wl_shm.is_none() => {
                    let id = self.bind_global(name, "wl_shm", version.min(1), &wl_shm::INTERFACE);
                    self.wl_shm = Some(id);
                }
                "xdg_wm_base" if self.xdg_wm_base.is_none() => {
                    let id = self.bind_global(name, "xdg_wm_base", version.min(2), &xdg_wm_base::INTERFACE);
                    self.xdg_wm_base = Some(id);
                }
                "zxdg_decoration_manager_v1" if self.decoration_manager.is_none() => {
                    let id = self.bind_global(
                        name,
                        "zxdg_decoration_manager_v1",
                        version.min(1),
                        &zxdg_decoration_manager_v1::INTERFACE,
                    );
                    self.decoration_manager = Some(id);
                }
                "wl_seat" if self.wl_seat.is_none() => {
                    let id = self.bind_global(name, "wl_seat", version.min(5), &wl_seat::INTERFACE);
                    self.wl_seat = Some(id);
                }
                "wl_output" if self.wl_output.is_none() => {
                    let id = self.bind_global(name, "wl_output", version.min(2), &wl_output::INTERFACE);
                    self.wl_output = Some(id);
                }
                _ => {}
            }
        }
    }

    fn bind_global(&mut self, name: u32, iface_name: &str, version: u32, iface: &'static Interface) -> ObjectId {
        let id = self.wire.new_id(iface);
        self.wire.send(
            self.registry,
            wl_registry::Request::Bind { name, id: NewObject { interface: iface_name.to_string(), version, id } },
        );
        id
    }

    fn handle_pointer_event(&mut self, ev: wl_pointer::Event, now_ms: u32) {
        match ev {
            wl_pointer::Event::Enter { surface, surface_x, surface_y, .. } => {
                let x = surface_x.0 >> 8;
                let y = surface_y.0 >> 8;
                self.pointer_pos = (x, y);
                let owner = self.surface_to_owner.get(&surface).copied();
                self.pointer_focus = owner;
                if let Some(o) = owner {
                    match o {
                        SurfaceOwner::Windows(s) => {
                            self.send_win32(win32::FromCompositor::Pointer { surface: s, x, y, time: now_ms });
                        }
                        SurfaceOwner::MacOs { client, surface: s } => {
                            self.send_macos(
                                client,
                                macws::FromCompositor::PointerMotion { surface: s, x, y, time_ms: now_ms },
                            );
                        }
                    }
                }
            }
            wl_pointer::Event::Leave { surface, .. } => {
                let owner = self.surface_to_owner.get(&surface).copied();
                let (x, y) = self.pointer_pos;
                if self.pointer_focus == owner {
                    self.pointer_focus = None;
                }
                if let Some(o) = owner {
                    match o {
                        SurfaceOwner::Windows(s) => {
                            self.send_win32(win32::FromCompositor::Leave { surface: s, x, y });
                        }
                        SurfaceOwner::MacOs { client, surface: s } => {
                            self.send_macos(
                                client,
                                macws::FromCompositor::PointerLeave { surface: s, x, y, time_ms: now_ms },
                            );
                        }
                    }
                }
            }
            wl_pointer::Event::Motion { time, surface_x, surface_y } => {
                let x = surface_x.0 >> 8;
                let y = surface_y.0 >> 8;
                self.pointer_pos = (x, y);
                if let Some(o) = self.pointer_focus {
                    match o {
                        SurfaceOwner::Windows(s) => {
                            self.send_win32(win32::FromCompositor::Pointer { surface: s, x, y, time });
                        }
                        SurfaceOwner::MacOs { client, surface: s } => {
                            self.send_macos(
                                client,
                                macws::FromCompositor::PointerMotion { surface: s, x, y, time_ms: time },
                            );
                        }
                    }
                }
            }
            wl_pointer::Event::Button { serial, time, button, state } => {
                let pressed = state != 0;
                if pressed {
                    self.last_button_serial = serial;
                }
                let (x, y) = self.pointer_pos;
                if let Some(o) = self.pointer_focus {
                    match o {
                        SurfaceOwner::Windows(s) => {
                            self.send_win32(win32::FromCompositor::Pointer { surface: s, x, y, time });
                            self.send_win32(win32::FromCompositor::Button {
                                surface: s,
                                button: button as u16,
                                pressed,
                                time,
                            });
                        }
                        SurfaceOwner::MacOs { client, surface: s } => {
                            self.send_macos(
                                client,
                                macws::FromCompositor::PointerButton {
                                    surface: s,
                                    x,
                                    y,
                                    button: button as u16,
                                    pressed,
                                    time_ms: time,
                                },
                            );
                        }
                    }
                }
            }
            wl_pointer::Event::Axis { time, axis, value } => {
                let horizontal = axis == 1;
                let px = value.0 >> 8;
                if let Some(o) = self.pointer_focus {
                    match o {
                        SurfaceOwner::Windows(s) => {
                            let notches = if horizontal { px * 120 / 15 } else { -px * 120 / 15 };
                            self.send_win32(win32::FromCompositor::Axis {
                                surface: s,
                                vertical: if horizontal { 0 } else { notches },
                                horizontal: if horizontal { notches } else { 0 },
                                time,
                            });
                        }
                        SurfaceOwner::MacOs { client, surface: s } => {
                            self.send_macos(
                                client,
                                macws::FromCompositor::Scroll {
                                    surface: s,
                                    horizontal: if horizontal { px } else { 0 },
                                    vertical: if horizontal { 0 } else { px },
                                    time_ms: time,
                                },
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_keyboard_event(&mut self, ev: wl_keyboard::Event, host: &mut dyn RelayHost) {
        match ev {
            wl_keyboard::Event::Keymap { fd, .. } => {
                host.close_fd(fd);
            }
            wl_keyboard::Event::Enter { surface, .. } => {
                let prev = self.keyboard_focus;
                let owner = self.surface_to_owner.get(&surface).copied();
                self.keyboard_focus = owner;
                if let Some(SurfaceOwner::MacOs { client, surface: s }) = prev
                    && prev != owner
                {
                    self.send_macos(client, macws::FromCompositor::Focus { surface: s, focused: false });
                }
                match owner {
                    Some(SurfaceOwner::Windows(s)) => {
                        self.send_win32(win32::FromCompositor::Focus { surface: s });
                    }
                    Some(SurfaceOwner::MacOs { client, surface: s }) => {
                        if matches!(prev, Some(SurfaceOwner::Windows(_))) {
                            self.send_win32(win32::FromCompositor::Focus { surface: 0 });
                        }
                        self.send_macos(client, macws::FromCompositor::Focus { surface: s, focused: true });
                    }
                    None => {}
                }
            }
            wl_keyboard::Event::Leave { surface, .. } => {
                let owner = self.surface_to_owner.get(&surface).copied();
                if self.keyboard_focus == owner {
                    self.keyboard_focus = None;
                }
                match owner {
                    Some(SurfaceOwner::Windows(_)) => {
                        self.send_win32(win32::FromCompositor::Focus { surface: 0 });
                    }
                    Some(SurfaceOwner::MacOs { client, surface: s }) => {
                        self.send_macos(client, macws::FromCompositor::Focus { surface: s, focused: false });
                    }
                    None => {}
                }
            }
            wl_keyboard::Event::Key { time, key, state, .. } => {
                let pressed = state != 0;
                if let Some(o) = self.keyboard_focus {
                    match o {
                        SurfaceOwner::Windows(_) => {
                            self.send_win32(win32::FromCompositor::Key { code: key as u16, pressed, time });
                        }
                        SurfaceOwner::MacOs { client, surface: s } => {
                            self.send_macos(
                                client,
                                macws::FromCompositor::Key {
                                    surface: s,
                                    evdev_code: key as u16,
                                    pressed,
                                    time_ms: time,
                                },
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // ---- Win32 inbound dispatch (/dev/win32k) ------------------------------

    fn handle_win32_record(&mut self, record: win32::ToCompositor, host: &mut dyn RelayHost) {
        match record {
            win32::ToCompositor::Welcome { .. } => {
                // Reconnection replay: clear old tracked Win32 surfaces cleanly.
                let ids: Vec<win32::SurfaceId> = self.win32_windows.keys().copied().collect();
                for sid in ids {
                    if let Some(mut w) = self.win32_windows.remove(&sid) {
                        self.unbind_surface(&mut w.bound, SurfaceOwner::Windows(sid), host);
                        for layer in w.layers.into_values() {
                            for buf in layer.buffers.into_keys() {
                                host.win32_unmap_layer(buf);
                            }
                        }
                    }
                }
            }
            win32::ToCompositor::Create { surface, kind, owner, framed } => {
                if let Some(mut old) = self.win32_windows.remove(&surface) {
                    self.unbind_surface(&mut old.bound, SurfaceOwner::Windows(surface), host);
                }
                self.win32_windows.insert(
                    surface,
                    Win32Window {
                        kind,
                        owner,
                        framed: framed && kind == win32::SurfaceKind::TopLevel,
                        title: String::from("Windows App"),
                        geometry: (0, 0, 0, 0),
                        shown: false,
                        buffer: None,
                        staging: Vec::new(),
                        layers: BTreeMap::new(),
                        pending_commit: false,
                        bound: None,
                    },
                );
            }
            win32::ToCompositor::Geometry { surface, x, y, width, height } => {
                if let Some(w) = self.win32_windows.get_mut(&surface) {
                    w.geometry = (x, y, width, height);
                }
            }
            win32::ToCompositor::Title { surface, text } => {
                let toplevel_id = if let Some(w) = self.win32_windows.get_mut(&surface) {
                    w.title = text.clone();
                    w.bound.as_ref().and_then(|b| b.toplevel)
                } else {
                    None
                };
                if let Some(tl) = toplevel_id {
                    self.wire.send(tl, xdg_toplevel::Request::SetTitle { title: text });
                }
            }
            win32::ToCompositor::Visible { surface, shown } => {
                let was_shown = self.win32_windows.get(&surface).map(|w| w.shown).unwrap_or(false);
                if let Some(w) = self.win32_windows.get_mut(&surface) {
                    w.shown = shown;
                }
                if shown && !was_shown {
                    self.bind_win32_window(surface);
                } else if !shown
                    && was_shown
                    && let Some(bound) = self.win32_windows.get_mut(&surface).and_then(|w| w.bound.take())
                {
                    let mut opt = Some(bound);
                    self.unbind_surface(&mut opt, SurfaceOwner::Windows(surface), host);
                }
            }
            win32::ToCompositor::Buffer { surface, buffer, width, height, stride, format } => {
                let valid = width > 0
                    && height > 0
                    && width <= MAX_SURFACE_DIM
                    && height <= MAX_SURFACE_DIM
                    && (stride as usize) >= (width as usize) * 4
                    && (stride as usize).checked_mul(height as usize).is_some_and(|l| l <= MAX_SURFACE_BYTES);
                if !valid {
                    self.send_win32(win32::FromCompositor::Released { buffer });
                    return;
                }
                let len = (stride as usize) * (height as usize);
                let old_buf = if let Some(w) = self.win32_windows.get_mut(&surface) {
                    let old = w.buffer.replace((buffer, width, height, stride, format)).map(|(b, ..)| b);
                    w.staging = vec![0u8; len];
                    w.pending_commit = true;
                    Some(old)
                } else {
                    None
                };
                match old_buf {
                    Some(Some(old)) => self.send_win32(win32::FromCompositor::Released { buffer: old }),
                    Some(None) => {}
                    None => self.send_win32(win32::FromCompositor::Released { buffer }),
                }
            }
            win32::ToCompositor::Damage { surface, x, y, width, height } => {
                let Some((buf, bw, bh, stride, fmt)) = self.win32_windows.get(&surface).and_then(|w| w.buffer) else {
                    return;
                };
                let end_y = y.saturating_add(height).min(bh);
                let rows = end_y.saturating_sub(y);
                if rows == 0 {
                    return;
                }
                if let Some(w) = self.win32_windows.get_mut(&surface) {
                    let row_off = (y as usize).saturating_mul(stride as usize);
                    let byte_len = (rows as usize).saturating_mul(stride as usize);
                    if row_off.checked_add(byte_len).is_some_and(|e| e <= w.staging.len()) {
                        let _ = host.win32_read_rows(buf, y, rows, stride, &mut w.staging[row_off..row_off + byte_len]);
                        if fmt == win32::PixelFormat::Xrgb8888 {
                            force_opaque_rows(&mut w.staging[row_off..row_off + byte_len]);
                        }
                        composite_win32_layers(w, (x, y, width.min(bw), rows), host);
                        w.pending_commit = true;
                    }
                }
                self.present_if_ready(SurfaceOwner::Windows(surface), Some((x, y, width.min(bw), rows)), host);
            }
            win32::ToCompositor::LayerBuffer { surface, layer, buffer, width, height, stride } => {
                if let Some(w) = self.win32_windows.get_mut(&surface)
                    && let Some(len) =
                        (stride as usize).checked_mul(height as usize).filter(|&l| l > 0 && l <= MAX_SURFACE_BYTES)
                {
                    host.win32_map_layer(buffer, len);
                    w.layers.entry(layer).or_default().buffers.insert(buffer, (width, height, stride));
                }
            }
            win32::ToCompositor::LayerPlace { surface, layer, x, y, clip } => {
                if let Some(w) = self.win32_windows.get_mut(&surface)
                    && let Some(l) = w.layers.get_mut(&layer)
                {
                    l.place = Some((x, y, clip));
                }
            }
            win32::ToCompositor::LayerDamage { surface, layer, buffer, x, y, width, height } => {
                let damage_rect = if let Some(w) = self.win32_windows.get_mut(&surface) {
                    if let Some(l) = w.layers.get_mut(&layer)
                        && l.buffers.contains_key(&buffer)
                    {
                        l.current = Some(buffer);
                        if let Some((lx, ly, clip)) = l.place {
                            let rx = (lx.saturating_add(x as i32)).max(0) as u32;
                            let ry = (ly.saturating_add(y as i32)).max(0) as u32;
                            let rect = (rx, ry, width.min(clip.2), height.min(clip.3));
                            composite_win32_layers(w, rect, host);
                            w.pending_commit = true;
                            Some(rect)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(rect) = damage_rect {
                    self.present_if_ready(SurfaceOwner::Windows(surface), Some(rect), host);
                }
            }
            win32::ToCompositor::LayerDrop { surface, layer, buffer } => {
                if let Some(w) = self.win32_windows.get_mut(&surface)
                    && let Some(l) = w.layers.get_mut(&layer)
                    && l.buffers.remove(&buffer).is_some()
                {
                    if l.current == Some(buffer) {
                        l.current = None;
                    }
                    host.win32_unmap_layer(buffer);
                }
            }
            win32::ToCompositor::LayerGone { surface, layer } => {
                if let Some(w) = self.win32_windows.get_mut(&surface)
                    && let Some(l) = w.layers.remove(&layer)
                {
                    for buf in l.buffers.into_keys() {
                        host.win32_unmap_layer(buf);
                    }
                }
            }
            win32::ToCompositor::BeginMove { surface } => {
                if let (Some(seat), Some(tl)) = (
                    self.wl_seat,
                    self.win32_windows.get(&surface).and_then(|w| w.bound.as_ref()).and_then(|b| b.toplevel),
                ) {
                    self.wire.send(tl, xdg_toplevel::Request::Move { seat, serial: self.last_button_serial });
                }
            }
            win32::ToCompositor::BeginResize { surface, edges } => {
                if let (Some(seat), Some(tl)) = (
                    self.wl_seat,
                    self.win32_windows.get(&surface).and_then(|w| w.bound.as_ref()).and_then(|b| b.toplevel),
                ) {
                    self.wire.send(
                        tl,
                        xdg_toplevel::Request::Resize {
                            seat,
                            serial: self.last_button_serial,
                            edges: resize_edges_bits(edges),
                        },
                    );
                }
            }
            win32::ToCompositor::State { surface, state } => {
                if let Some(tl) =
                    self.win32_windows.get(&surface).and_then(|w| w.bound.as_ref()).and_then(|b| b.toplevel)
                {
                    match state {
                        win32::WindowState::Maximized => self.wire.send(tl, xdg_toplevel::Request::SetMaximized),
                        win32::WindowState::Minimized => self.wire.send(tl, xdg_toplevel::Request::SetMinimized),
                        win32::WindowState::Normal => self.wire.send(tl, xdg_toplevel::Request::UnsetMaximized),
                    }
                }
            }
            win32::ToCompositor::Consent { request, .. } => {
                // In a foreign DE without Poly's consent dialog, answer cleanly so the app never stalls.
                self.send_win32(win32::FromCompositor::Consent { request, allow: false });
            }
            win32::ToCompositor::Destroy { surface } => {
                if let Some(mut w) = self.win32_windows.remove(&surface) {
                    self.unbind_surface(&mut w.bound, SurfaceOwner::Windows(surface), host);
                    for layer in w.layers.into_values() {
                        for buf in layer.buffers.into_keys() {
                            host.win32_unmap_layer(buf);
                        }
                    }
                    if let Some((buf, ..)) = w.buffer.take() {
                        self.send_win32(win32::FromCompositor::Released { buffer: buf });
                    }
                }
            }
            _ => {}
        }
    }

    // ---- macOS inbound dispatch ($XDG_RUNTIME_DIR/poly-macos-ws) -----------

    fn handle_macos_record(&mut self, client: u32, record: macws::ToCompositor, host: &mut dyn RelayHost) {
        match record {
            macws::ToCompositor::Hello { .. } => {
                self.send_macos(
                    client,
                    macws::FromCompositor::Welcome {
                        version: macws::VERSION,
                        width: self.output_width,
                        height: self.output_height,
                        scale: self.output_scale.max(1),
                    },
                );
            }
            macws::ToCompositor::CreateSurface { surface, scale, framed, .. } => {
                let key = (client, surface);
                if let Some(mut old) = self.macos_windows.remove(&key) {
                    self.unbind_surface(&mut old.bound, SurfaceOwner::MacOs { client, surface }, host);
                    if let Some((buf, ..)) = old.buffer.take() {
                        host.macos_drop_buffer(client, buf);
                    }
                }
                self.macos_windows.insert(
                    key,
                    MacOsWindow {
                        framed,
                        title: String::from("macOS App"),
                        geometry: (0, 0, 0, 0),
                        scale: scale.max(1),
                        visible: false,
                        buffer: None,
                        staging: Vec::new(),
                        pending_commit: false,
                        bound: None,
                    },
                );
            }
            macws::ToCompositor::SetGeometry { surface, x, y, width, height } => {
                if let Some(w) = self.macos_windows.get_mut(&(client, surface)) {
                    w.geometry = (x, y, width, height);
                }
            }
            macws::ToCompositor::SetTitle { surface, title } => {
                let toplevel_id = if let Some(w) = self.macos_windows.get_mut(&(client, surface)) {
                    w.title = title.clone();
                    w.bound.as_ref().and_then(|b| b.toplevel)
                } else {
                    None
                };
                if let Some(tl) = toplevel_id {
                    self.wire.send(tl, xdg_toplevel::Request::SetTitle { title });
                }
            }
            macws::ToCompositor::SetVisible { surface, visible } => {
                let was_visible = self.macos_windows.get(&(client, surface)).map(|w| w.visible).unwrap_or(false);
                if let Some(w) = self.macos_windows.get_mut(&(client, surface)) {
                    w.visible = visible;
                }
                if visible && !was_visible {
                    self.bind_macos_window(client, surface);
                } else if !visible
                    && was_visible
                    && let Some(bound) = self.macos_windows.get_mut(&(client, surface)).and_then(|w| w.bound.take())
                {
                    let mut opt = Some(bound);
                    self.unbind_surface(&mut opt, SurfaceOwner::MacOs { client, surface }, host);
                }
            }
            macws::ToCompositor::AttachBuffer { surface, buffer, width, height, stride, format, shm_len } => {
                host.macos_attach_buffer(client, buffer, shm_len as usize);
                let valid = width > 0
                    && height > 0
                    && width <= MAX_SURFACE_DIM
                    && height <= MAX_SURFACE_DIM
                    && (stride as usize) >= (width as usize) * 4
                    && (stride as usize).checked_mul(height as usize).is_some_and(|l| l <= MAX_SURFACE_BYTES);
                if !valid {
                    host.macos_drop_buffer(client, buffer);
                    self.send_macos(client, macws::FromCompositor::BufferReleased { buffer });
                    return;
                }
                let len = (stride as usize) * (height as usize);
                let old_buf = if let Some(w) = self.macos_windows.get_mut(&(client, surface)) {
                    let old = w.buffer.replace((buffer, width, height, stride, format)).map(|(b, ..)| b);
                    w.staging = vec![0u8; len];
                    w.pending_commit = true;
                    Some(old)
                } else {
                    None
                };
                match old_buf {
                    Some(Some(old)) => {
                        host.macos_drop_buffer(client, old);
                        self.send_macos(client, macws::FromCompositor::BufferReleased { buffer: old });
                    }
                    Some(None) => {}
                    None => {
                        host.macos_drop_buffer(client, buffer);
                        self.send_macos(client, macws::FromCompositor::BufferReleased { buffer });
                    }
                }
            }
            macws::ToCompositor::CommitDamage { surface, buffer, x, y, width, height } => {
                let info = self.macos_windows.get(&(client, surface)).and_then(|w| w.buffer);
                let Some((cur, bw, bh, _stride, fmt)) = info else {
                    return;
                };
                if cur != buffer {
                    return;
                }
                if let Some(w) = self.macos_windows.get_mut(&(client, surface))
                    && host.macos_read_buffer(client, buffer, &mut w.staging)
                {
                    if fmt == macws::PixelFormat::Bgrx8888 {
                        force_opaque_rows(&mut w.staging);
                    }
                    w.pending_commit = true;
                }
                self.present_if_ready(
                    SurfaceOwner::MacOs { client, surface },
                    Some((x, y, width.min(bw), height.min(bh))),
                    host,
                );
            }
            macws::ToCompositor::DestroySurface { surface } => {
                if let Some(mut w) = self.macos_windows.remove(&(client, surface)) {
                    self.unbind_surface(&mut w.bound, SurfaceOwner::MacOs { client, surface }, host);
                    if let Some((buf, ..)) = w.buffer.take() {
                        host.macos_drop_buffer(client, buf);
                        self.send_macos(client, macws::FromCompositor::BufferReleased { buffer: buf });
                    }
                }
            }
            _ => {}
        }
    }

    // ---- Wayland surface creation & buffer presentation --------------------

    fn bind_win32_window(&mut self, surface: win32::SurfaceId) {
        let (Some(comp), Some(wm_base)) = (self.wl_compositor, self.xdg_wm_base) else {
            return;
        };
        let Some((kind, owner_sid, framed, title, geom)) = self
            .win32_windows
            .get(&surface)
            .filter(|w| w.bound.is_none())
            .map(|w| (w.kind, w.owner, w.framed, w.title.clone(), w.geometry))
        else {
            return;
        };

        let parent_xdg = if kind == win32::SurfaceKind::Popup && owner_sid != 0 {
            self.win32_windows.get(&owner_sid).and_then(|p| p.bound.as_ref().map(|b| (b.xdg_surface, p.geometry)))
        } else {
            None
        };

        let wl_surface = self.wire.new_id(&wl_surface::INTERFACE);
        self.wire.send(comp, wl_compositor::Request::CreateSurface { id: wl_surface });
        let xdg_surface = self.wire.new_id(&xdg_surface::INTERFACE);
        self.wire.send(wm_base, xdg_wm_base::Request::GetXdgSurface { id: xdg_surface, surface: wl_surface });

        let (toplevel, popup, decoration) = if let Some((p_xdg, p_geom)) = parent_xdg {
            let pos = self.wire.new_id(&xdg_positioner::INTERFACE);
            self.wire.send(wm_base, xdg_wm_base::Request::CreatePositioner { id: pos });
            let pw = geom.2.max(1) as i32;
            let ph = geom.3.max(1) as i32;
            self.wire.send(pos, xdg_positioner::Request::SetSize { width: pw, height: ph });
            let ax = geom.0.saturating_sub(p_geom.0);
            let ay = geom.1.saturating_sub(p_geom.1);
            self.wire.send(pos, xdg_positioner::Request::SetAnchorRect { x: ax, y: ay, width: 1, height: 1 });
            // Anchor::TOP_LEFT = 5, Gravity::BOTTOM_RIGHT = 8
            self.wire.send(pos, xdg_positioner::Request::SetAnchor { anchor: 5 });
            self.wire.send(pos, xdg_positioner::Request::SetGravity { gravity: 8 });
            let pop = self.wire.new_id(&xdg_popup::INTERFACE);
            self.wire
                .send(xdg_surface, xdg_surface::Request::GetPopup { id: pop, parent: Some(p_xdg), positioner: pos });
            self.wire.send(pos, xdg_positioner::Request::Destroy);
            self.wire.forget(pos);
            (None, Some(pop), None)
        } else {
            let tl = self.wire.new_id(&xdg_toplevel::INTERFACE);
            self.wire.send(xdg_surface, xdg_surface::Request::GetToplevel { id: tl });
            self.wire.send(tl, xdg_toplevel::Request::SetTitle { title });
            self.wire.send(tl, xdg_toplevel::Request::SetAppId { app_id: format!("poly.win32.{surface}") });
            let dec = self.attach_decoration(tl, framed);
            (Some(tl), None, dec)
        };

        // Initial bufferless commit: xdg-shell requires waiting for configure before attach.
        self.wire.send(wl_surface, wl_surface::Request::Commit);

        let owner = SurfaceOwner::Windows(surface);
        self.surface_to_owner.insert(wl_surface, owner);
        self.xdg_surface_to_owner.insert(xdg_surface, owner);
        if let Some(tl) = toplevel {
            self.toplevel_to_owner.insert(tl, owner);
        }
        if let Some(pop) = popup {
            self.popup_to_owner.insert(pop, owner);
        }
        if let Some(w) = self.win32_windows.get_mut(&surface) {
            w.bound = Some(BoundSurface {
                wl_surface,
                xdg_surface,
                toplevel,
                popup,
                decoration,
                configured: false,
                pending_size: (0, 0),
                slots: Vec::new(),
                has_committed_buffer: false,
            });
        }
    }

    fn bind_macos_window(&mut self, client: u32, surface: macws::SurfaceId) {
        let (Some(comp), Some(wm_base)) = (self.wl_compositor, self.xdg_wm_base) else {
            return;
        };
        let Some((framed, title, scale)) = self
            .macos_windows
            .get(&(client, surface))
            .filter(|w| w.bound.is_none())
            .map(|w| (w.framed, w.title.clone(), w.scale))
        else {
            return;
        };

        let wl_surface = self.wire.new_id(&wl_surface::INTERFACE);
        self.wire.send(comp, wl_compositor::Request::CreateSurface { id: wl_surface });
        if scale > 1 {
            self.wire.send(wl_surface, wl_surface::Request::SetBufferScale { scale: scale as i32 });
        }
        let xdg_surface = self.wire.new_id(&xdg_surface::INTERFACE);
        self.wire.send(wm_base, xdg_wm_base::Request::GetXdgSurface { id: xdg_surface, surface: wl_surface });
        let tl = self.wire.new_id(&xdg_toplevel::INTERFACE);
        self.wire.send(xdg_surface, xdg_surface::Request::GetToplevel { id: tl });
        self.wire.send(tl, xdg_toplevel::Request::SetTitle { title });
        self.wire.send(tl, xdg_toplevel::Request::SetAppId { app_id: format!("poly.macos.{client}.{surface}") });
        let dec = self.attach_decoration(tl, framed);
        self.wire.send(wl_surface, wl_surface::Request::Commit);

        let owner = SurfaceOwner::MacOs { client, surface };
        self.surface_to_owner.insert(wl_surface, owner);
        self.xdg_surface_to_owner.insert(xdg_surface, owner);
        self.toplevel_to_owner.insert(tl, owner);
        if let Some(w) = self.macos_windows.get_mut(&(client, surface)) {
            w.bound = Some(BoundSurface {
                wl_surface,
                xdg_surface,
                toplevel: Some(tl),
                popup: None,
                decoration: dec,
                configured: false,
                pending_size: (0, 0),
                slots: Vec::new(),
                has_committed_buffer: false,
            });
        }
    }

    fn attach_decoration(&mut self, toplevel: ObjectId, framed: bool) -> Option<ObjectId> {
        let mgr = self.decoration_manager?;
        let dec = self.wire.new_id(&zxdg_toplevel_decoration_v1::INTERFACE);
        self.wire.send(mgr, zxdg_decoration_manager_v1::Request::GetToplevelDecoration { id: dec, toplevel });
        let mode = if framed && self.compositor_kind != CompositorKind::GnomeMutter {
            zxdg_toplevel_decoration_v1::Mode::SERVER_SIDE.0
        } else {
            zxdg_toplevel_decoration_v1::Mode::CLIENT_SIDE.0
        };
        self.wire.send(dec, zxdg_toplevel_decoration_v1::Request::SetMode { mode });
        Some(dec)
    }

    fn unbind_surface(&mut self, bound_opt: &mut Option<BoundSurface>, owner: SurfaceOwner, host: &mut dyn RelayHost) {
        let Some(bound) = bound_opt.take() else {
            return;
        };
        if self.pointer_focus == Some(owner) {
            self.pointer_focus = None;
        }
        if self.keyboard_focus == Some(owner) {
            self.keyboard_focus = None;
        }
        self.surface_to_owner.remove(&bound.wl_surface);
        self.xdg_surface_to_owner.remove(&bound.xdg_surface);
        if let Some(dec) = bound.decoration {
            self.wire.send(dec, zxdg_toplevel_decoration_v1::Request::Destroy);
            self.wire.forget(dec);
        }
        if let Some(tl) = bound.toplevel {
            self.toplevel_to_owner.remove(&tl);
            self.wire.send(tl, xdg_toplevel::Request::Destroy);
            self.wire.forget(tl);
        }
        if let Some(pop) = bound.popup {
            self.popup_to_owner.remove(&pop);
            self.wire.send(pop, xdg_popup::Request::Destroy);
            self.wire.forget(pop);
        }
        self.wire.send(bound.xdg_surface, xdg_surface::Request::Destroy);
        self.wire.forget(bound.xdg_surface);
        self.wire.send(bound.wl_surface, wl_surface::Request::Destroy);
        self.wire.forget(bound.wl_surface);
        for slot in bound.slots {
            self.buffer_to_owner.remove(&slot.wl_buffer);
            self.wire.send(slot.wl_buffer, wl_buffer::Request::Destroy);
            self.wire.forget(slot.wl_buffer);
            host.free_shm(slot.shm_id);
        }
    }

    fn present_if_ready(
        &mut self,
        owner: SurfaceOwner,
        damage: Option<(u32, u32, u32, u32)>,
        host: &mut dyn RelayHost,
    ) {
        let Some(shm_global) = self.wl_shm else {
            return;
        };
        let (width, height, stride, wl_format, staging_len) = match owner {
            SurfaceOwner::Windows(s) => {
                let Some(w) = self.win32_windows.get(&s) else { return };
                if !w.shown || !w.pending_commit || w.staging.is_empty() {
                    return;
                }
                let Some((_, bw, bh, st, fmt)) = w.buffer else { return };
                if !w.bound.as_ref().is_some_and(|b| b.configured) {
                    return;
                }
                let wf = match fmt {
                    win32::PixelFormat::Xrgb8888 => wl_shm::Format::XRGB8888.0,
                    win32::PixelFormat::Argb8888 => wl_shm::Format::ARGB8888.0,
                };
                (bw, bh, st, wf, w.staging.len())
            }
            SurfaceOwner::MacOs { client, surface } => {
                let Some(w) = self.macos_windows.get(&(client, surface)) else { return };
                if !w.visible || !w.pending_commit || w.staging.is_empty() {
                    return;
                }
                let Some((_, bw, bh, st, fmt)) = w.buffer else { return };
                if !w.bound.as_ref().is_some_and(|b| b.configured) {
                    return;
                }
                let wf = match fmt {
                    macws::PixelFormat::Bgrx8888 => wl_shm::Format::XRGB8888.0,
                    macws::PixelFormat::Bgra8888 => wl_shm::Format::ARGB8888.0,
                };
                (bw, bh, st, wf, w.staging.len())
            }
        };

        // Drop slots whose dimensions/format no longer match.
        let mut stale_slots = Vec::new();
        if let Some(bound) = self.bound_mut(owner) {
            let mut kept = Vec::new();
            for s in bound.slots.drain(..) {
                if s.width == width && s.height == height && s.stride == stride && s.wl_format == wl_format {
                    kept.push(s);
                } else {
                    stale_slots.push(s);
                }
            }
            bound.slots = kept;
        }
        for s in stale_slots {
            self.buffer_to_owner.remove(&s.wl_buffer);
            self.wire.send(s.wl_buffer, wl_buffer::Request::Destroy);
            self.wire.forget(s.wl_buffer);
            host.free_shm(s.shm_id);
        }

        // Choose a free slot or allocate up to 2 double-buffered slots.
        let chosen_idx = {
            let Some(bound) = self.bound_mut(owner) else { return };
            if let Some(i) = bound.slots.iter().position(|s| !s.busy) {
                Some(i)
            } else if bound.slots.len() < 2 {
                None
            } else {
                Some(0)
            }
        };

        let slot_idx = match chosen_idx {
            Some(i) => i,
            None => {
                let Some((shm_id, fd)) = host.alloc_shm(staging_len) else {
                    return;
                };
                let pool = self.wire.new_id(&wl_shm_pool::INTERFACE);
                self.wire.send(shm_global, wl_shm::Request::CreatePool { id: pool, fd, size: staging_len as i32 });
                let wl_buffer = self.wire.new_id(&wl_buffer::INTERFACE);
                self.wire.send(
                    pool,
                    wl_shm_pool::Request::CreateBuffer {
                        id: wl_buffer,
                        offset: 0,
                        width: width as i32,
                        height: height as i32,
                        stride: stride as i32,
                        format: wl_format,
                    },
                );
                self.wire.send(pool, wl_shm_pool::Request::Destroy);
                self.wire.forget(pool);
                self.buffer_to_owner.insert(wl_buffer, owner);
                let Some(bound) = self.bound_mut(owner) else { return };
                bound.slots.push(ShmSlot {
                    shm_id,
                    wl_buffer,
                    width,
                    height,
                    stride,
                    wl_format,
                    busy: false,
                    dirty_all: true,
                });
                bound.slots.len() - 1
            }
        };

        // Mark sibling slots dirty_all so partial updates don't leave them stale,
        // then copy the full staging image into the chosen slot.
        let (wl_surface, wl_buffer, shm_id, full_damage) = {
            let Some(bound) = self.bound_mut(owner) else { return };
            for (i, s) in bound.slots.iter_mut().enumerate() {
                if i != slot_idx {
                    s.dirty_all = true;
                }
            }
            let first = !bound.has_committed_buffer;
            let slot = &mut bound.slots[slot_idx];
            let full = first || slot.dirty_all || damage.is_none();
            slot.dirty_all = false;
            slot.busy = true;
            bound.has_committed_buffer = true;
            (bound.wl_surface, slot.wl_buffer, slot.shm_id, full)
        };

        match owner {
            SurfaceOwner::Windows(s) => {
                if let Some(w) = self.win32_windows.get_mut(&s) {
                    host.write_shm(shm_id, 0, &w.staging);
                    w.pending_commit = false;
                }
            }
            SurfaceOwner::MacOs { client, surface } => {
                if let Some(w) = self.macos_windows.get_mut(&(client, surface)) {
                    host.write_shm(shm_id, 0, &w.staging);
                    w.pending_commit = false;
                }
            }
        }

        let (dx, dy, dw, dh) =
            if full_damage { (0, 0, width, height) } else { damage.unwrap_or((0, 0, width, height)) };
        self.wire.send(wl_surface, wl_surface::Request::Attach { buffer: Some(wl_buffer), x: 0, y: 0 });
        self.wire.send(
            wl_surface,
            wl_surface::Request::DamageBuffer { x: dx as i32, y: dy as i32, width: dw as i32, height: dh as i32 },
        );
        self.wire.send(wl_surface, wl_surface::Request::Commit);
    }

    fn bound_mut(&mut self, owner: SurfaceOwner) -> Option<&mut BoundSurface> {
        match owner {
            SurfaceOwner::Windows(s) => self.win32_windows.get_mut(&s).and_then(|w| w.bound.as_mut()),
            SurfaceOwner::MacOs { client, surface } => {
                self.macos_windows.get_mut(&(client, surface)).and_then(|w| w.bound.as_mut())
            }
        }
    }

    fn send_win32(&mut self, rec: win32::FromCompositor) {
        rec.encode(&mut self.win32_out);
    }

    fn send_macos(&mut self, client: u32, rec: macws::FromCompositor) {
        use macws::Record as _;
        let out = self.macos_out.entry(client).or_default();
        rec.encode(out);
    }
}

fn force_opaque_rows(bytes: &mut [u8]) {
    for px in bytes.chunks_exact_mut(4) {
        px[3] = 0xFF;
    }
}

fn resize_edges_bits(e: win32::Edges) -> u32 {
    let mut bits = 0;
    for (edge, bit) in
        [(win32::Edges::TOP, 1), (win32::Edges::BOTTOM, 2), (win32::Edges::LEFT, 4), (win32::Edges::RIGHT, 8)]
    {
        if e.contains(edge) {
            bits |= bit;
        }
    }
    bits
}

fn composite_win32_layers(w: &mut Win32Window, damage: (u32, u32, u32, u32), host: &dyn RelayHost) {
    let Some((_, bw, bh, dst_stride, fmt)) = w.buffer else { return };
    if w.layers.is_empty() {
        return;
    }
    let opaque = fmt == win32::PixelFormat::Xrgb8888;
    let d_x0 = damage.0 as i32;
    let d_y0 = damage.1 as i32;
    let d_x1 = damage.0.saturating_add(damage.2).min(bw) as i32;
    let d_y1 = damage.1.saturating_add(damage.3).min(bh) as i32;
    if d_x1 <= d_x0 || d_y1 <= d_y0 {
        return;
    }

    for layer in w.layers.values() {
        let (Some((lx, ly, clip)), Some(buf_id)) = (layer.place, layer.current) else { continue };
        let Some(&(lw, lh, src_stride)) = layer.buffers.get(&buf_id) else { continue };
        let Some((src_ptr, src_len)) = host.win32_layer_pixels(buf_id) else { continue };
        let c_x0 = clip.0 as i32;
        let c_y0 = clip.1 as i32;
        let c_x1 = clip.0.saturating_add(clip.2) as i32;
        let c_y1 = clip.1.saturating_add(clip.3) as i32;
        let x0 = d_x0.max(c_x0).max(lx).max(0);
        let y0 = d_y0.max(c_y0).max(ly).max(0);
        let x1 = d_x1.min(c_x1).min(lx.saturating_add(lw as i32)).min(bw as i32);
        let y1 = d_y1.min(c_y1).min(ly.saturating_add(lh as i32)).min(bh as i32);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let row_bytes = ((x1 - x0) as usize).saturating_mul(4);
        let sx = (x0 - lx) as usize;
        let sy = (y0 - ly) as usize;
        for row in 0..(y1 - y0) as usize {
            let Some(src_off) = sy
                .checked_add(row)
                .and_then(|r| r.checked_mul(src_stride as usize))
                .and_then(|o| o.checked_add(sx * 4))
            else {
                break;
            };
            if src_off.checked_add(row_bytes).is_none_or(|e| e > src_len) {
                break;
            }
            let Some(dst_off) = (y0 as usize)
                .checked_add(row)
                .and_then(|r| r.checked_mul(dst_stride as usize))
                .and_then(|o| o.checked_add((x0 as usize) * 4))
            else {
                break;
            };
            if dst_off.checked_add(row_bytes).is_none_or(|e| e > w.staging.len()) {
                break;
            }
            // SAFETY: `src_off..src_off + row_bytes` is bounds-checked within `src_len` bytes of the
            // live mapped layer view, and `w.staging` is owned disjoint heap memory.
            unsafe {
                core::ptr::copy_nonoverlapping(src_ptr.add(src_off), w.staging.as_mut_ptr().add(dst_off), row_bytes);
            }
            if opaque {
                force_opaque_rows(&mut w.staging[dst_off..dst_off + row_bytes]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use alloc::boxed::Box;
    use alloc::rc::Rc;
    use core::cell::RefCell;
    use poly_appkit::application::{ActivationPolicy, Application};
    use poly_appkit::geometry::Rect as AppRect;
    use poly_appkit::screen::Screen;
    use poly_appkit::window::{BackingStoreType, Window, WindowId as AppWindowId, WindowStyleMask};
    use poly_appkit::window_server::{BackingStore, DamageRect, ShmOffer, Transport, WindowServerBridge};
    use poly_wayland::compose::MemoryFramebuffer;
    use poly_wayland::seat::{Capabilities, InputEvent};
    use poly_wayland::server::{ClientId, Config, Host, OutputConfig, Server, ShmMap};
    use poly_wayland::wire::Fixed;
    use poly_win32k::desktop::Desktop;

    struct SharedStore(Rc<RefCell<BTreeMap<i32, Vec<u8>>>>);

    struct MemMap {
        fd: i32,
        store: Rc<RefCell<BTreeMap<i32, Vec<u8>>>>,
    }

    impl ShmMap for MemMap {
        fn len(&self) -> usize {
            self.store.borrow().get(&self.fd).map_or(0, Vec::len)
        }
        fn resize(&mut self, size: usize) -> bool {
            if let Some(v) = self.store.borrow_mut().get_mut(&self.fd) {
                v.resize(size, 0);
                true
            } else {
                false
            }
        }
        fn read(&self, offset: usize, dst: &mut [u8]) -> bool {
            let map = self.store.borrow();
            let Some(v) = map.get(&self.fd) else { return false };
            if offset.checked_add(dst.len()).is_none_or(|e| e > v.len()) {
                return false;
            }
            dst.copy_from_slice(&v[offset..offset + dst.len()]);
            true
        }
    }

    struct TestServerHost {
        store: Rc<RefCell<BTreeMap<i32, Vec<u8>>>>,
    }

    impl Host for TestServerHost {
        fn map_shm(&mut self, fd: Fd, _size: usize) -> Option<Box<dyn ShmMap>> {
            Some(Box::new(MemMap { fd: fd.0, store: Rc::clone(&self.store) }))
        }
        fn close_fd(&mut self, _fd: Fd) {}
    }

    struct TestRelayHost {
        store: Rc<RefCell<BTreeMap<i32, Vec<u8>>>>,
        next_fd: i32,
        win32_bufs: BTreeMap<win32::BufferId, Vec<u8>>,
        macos_bufs: BTreeMap<(u32, macws::BufferId), Vec<u8>>,
        closed_fds: Vec<i32>,
    }

    impl TestRelayHost {
        fn new(store: Rc<RefCell<BTreeMap<i32, Vec<u8>>>>) -> Self {
            Self {
                store,
                next_fd: 100,
                win32_bufs: BTreeMap::new(),
                macos_bufs: BTreeMap::new(),
                closed_fds: Vec::new(),
            }
        }
    }

    impl RelayHost for TestRelayHost {
        fn alloc_shm(&mut self, len: usize) -> Option<(u64, Fd)> {
            let fd = self.next_fd;
            self.next_fd += 1;
            self.store.borrow_mut().insert(fd, vec![0u8; len]);
            Some((fd as u64, Fd(fd)))
        }
        fn write_shm(&mut self, shm_id: u64, offset: usize, data: &[u8]) {
            if let Some(v) = self.store.borrow_mut().get_mut(&(shm_id as i32)) {
                v[offset..offset + data.len()].copy_from_slice(data);
            }
        }
        fn free_shm(&mut self, shm_id: u64) {
            self.store.borrow_mut().remove(&(shm_id as i32));
        }
        fn close_fd(&mut self, fd: Fd) {
            self.closed_fds.push(fd.0);
        }
        fn win32_read_rows(
            &mut self,
            buffer: win32::BufferId,
            row: u32,
            rows: u32,
            stride: u32,
            dst: &mut [u8],
        ) -> bool {
            let Some(src) = self.win32_bufs.get(&buffer) else { return false };
            let off = (row as usize) * (stride as usize);
            let len = (rows as usize) * (stride as usize);
            if off + len > src.len() || len > dst.len() {
                return false;
            }
            dst[..len].copy_from_slice(&src[off..off + len]);
            true
        }
        fn win32_map_layer(&mut self, _buffer: win32::BufferId, _len: usize) {}
        fn win32_unmap_layer(&mut self, _buffer: win32::BufferId) {}
        fn win32_layer_pixels(&self, _buffer: win32::BufferId) -> Option<(*const u8, usize)> {
            None
        }
        fn macos_read_buffer(&self, client: u32, buffer: macws::BufferId, dst: &mut [u8]) -> bool {
            let Some(src) = self.macos_bufs.get(&(client, buffer)) else { return false };
            if src.len() > dst.len() {
                return false;
            }
            dst[..src.len()].copy_from_slice(src);
            true
        }
        fn macos_drop_buffer(&mut self, client: u32, buffer: macws::BufferId) {
            self.macos_bufs.remove(&(client, buffer));
        }
        fn now_ms(&self) -> u32 {
            1000
        }
    }

    fn pump_wayland(relay: &mut RelayCore, server: &mut Server, cid: ClientId, host: &mut TestRelayHost) {
        for _ in 0..8 {
            let frames = relay.take_wayland_frames();
            let mut moved = !frames.is_empty();
            for f in frames {
                server.receive(cid, &f.bytes, f.fds);
            }
            let (out, fds) = server.take_output(cid);
            if !out.is_empty() || !fds.is_empty() {
                moved = true;
                relay.receive_wayland(&out, fds, host);
            }
            if !moved {
                break;
            }
        }
    }

    #[test]
    fn relays_win32_window_pixels_and_input_through_real_wayland_server() {
        let store = SharedStore(Rc::new(RefCell::new(BTreeMap::new())));
        let mut server = Server::new(
            Config { output: OutputConfig { width: 800, height: 600, ..OutputConfig::default() }, ..Config::default() },
            Box::new(TestServerHost { store: Rc::clone(&store.0) }),
        );
        server.set_seat_capabilities(Capabilities::POINTER.union(Capabilities::KEYBOARD));
        let cid = server.add_client();
        let mut host = TestRelayHost::new(Rc::clone(&store.0));
        let mut relay = RelayCore::new(CompositorKind::KdeKWin);

        pump_wayland(&mut relay, &mut server, cid, &mut host);
        assert!(relay.is_ready(), "handshake must finish");
        assert!(relay.has_required_globals());
        assert_eq!(relay.protocol_error(), None);
        assert_eq!(relay.output_size(), (800, 600, 1));

        // Greet win32k and create a solid teal Windows window (200x120).
        let mut desktop = Desktop::new();
        desktop.receive(&relay.encode_win32_hello());
        let s = desktop.create(win32::SurfaceKind::TopLevel, 0, true);
        desktop.set_title(s, "Poly Fill");
        desktop.set_geometry(s, 40, 60, 200, 120);
        let buf = desktop.attach_buffer(s, 200, 120, 200 * 4, win32::PixelFormat::Xrgb8888).unwrap();
        let mut pixels = vec![0u8; 200 * 120 * 4];
        for px in pixels.chunks_exact_mut(4) {
            px.copy_from_slice(&[0x6d, 0x7d, 0x2f, 0x00]); // BGRX -> #2f7d6d
        }
        host.win32_bufs.insert(buf, pixels);
        desktop.damage(s, 0, 0, 200, 120);
        desktop.set_visible(s, true);

        relay.receive_win32(&desktop.take_output(), &mut host);
        pump_wayland(&mut relay, &mut server, cid, &mut host);
        assert_eq!(relay.protocol_error(), None);

        // Render compositor scene and verify the relayed Win32 window's pixels appear!
        let mut fb = MemoryFramebuffer::new(800, 600);
        server.render(&mut fb);
        let win = server.scene().windows().first().expect("relayed xdg_toplevel window");
        assert_eq!(win.title(), "Poly Fill");
        let (wx, wy) = win.position();
        let px = fb.pixel((wx + 50) as u32, (wy + 40) as u32).unwrap() & 0x00FF_FFFF;
        assert_eq!(px, 0x2f7d6d, "relayed Win32 fill colour must render in foreign compositor");

        // Send pointer click + keyboard press from the Wayland compositor into the window.
        let _ = relay.take_win32_output();
        server.handle_input(InputEvent::PointerMotionAbsolute {
            time: 10,
            x: Fixed::from_int(wx + 25),
            y: Fixed::from_int(wy + 30),
        });
        server.handle_input(InputEvent::PointerButton { time: 11, button: 0x110, pressed: true });
        server.handle_input(InputEvent::Key { time: 12, key: 30, pressed: true }); // KEY_A
        pump_wayland(&mut relay, &mut server, cid, &mut host);

        let win32_back = relay.take_win32_output();
        let mut back_stream = win32::Stream::<win32::FromCompositor>::new();
        back_stream.push(&win32_back);
        let recs: Vec<win32::FromCompositor> = back_stream.map(|r| r.unwrap()).collect();
        assert!(
            recs.iter().any(|r| matches!(r, win32::FromCompositor::Button { surface, button: 0x110, pressed: true, .. } if *surface == s)),
            "pointer click must reach win32k: {recs:?}"
        );
        assert!(
            recs.iter().any(|r| matches!(r, win32::FromCompositor::Key { code: 30, pressed: true, .. })),
            "key press must reach win32k: {recs:?}"
        );

        // Shutdown cleans up all windows without protocol errors.
        relay.shutdown(&mut host);
        pump_wayland(&mut relay, &mut server, cid, &mut host);
        assert_eq!(relay.protocol_error(), None);
        assert_eq!(server.scene().windows().len(), 0);
    }

    #[test]
    fn relays_macos_window_pixels_and_input_through_real_wayland_server() {
        struct MemTransport {
            to_comp: Vec<u8>,
            to_app: Vec<u8>,
            shm: BTreeMap<macws::BufferId, Vec<u8>>,
        }
        impl Transport for MemTransport {
            fn send(&mut self, bytes: &[u8], shm: Option<ShmOffer<'_>>) -> bool {
                self.to_comp.extend_from_slice(bytes);
                if let Some(o) = shm {
                    self.shm.insert(o.buffer, o.bytes.to_vec());
                }
                true
            }
            fn recv(&mut self, out: &mut Vec<u8>) -> usize {
                let n = self.to_app.len();
                out.append(&mut self.to_app);
                n
            }
        }

        let store = SharedStore(Rc::new(RefCell::new(BTreeMap::new())));
        let mut server = Server::new(
            Config { output: OutputConfig { width: 800, height: 600, ..OutputConfig::default() }, ..Config::default() },
            Box::new(TestServerHost { store: Rc::clone(&store.0) }),
        );
        server.set_seat_capabilities(Capabilities::POINTER.union(Capabilities::KEYBOARD));
        let cid = server.add_client();
        let mut host = TestRelayHost::new(Rc::clone(&store.0));
        let mut relay = RelayCore::new(CompositorKind::KdeKWin);
        pump_wayland(&mut relay, &mut server, cid, &mut host);
        assert!(relay.is_ready());

        // AppKit side connects to the relay over the macOS Window Server protocol.
        let mut app = Application::new();
        app.set_activation_policy(ActivationPolicy::Regular as i64);
        let mut bridge = WindowServerBridge::new();
        let mut windows = BTreeMap::new();
        let mut t = MemTransport { to_comp: Vec::new(), to_app: Vec::new(), shm: BTreeMap::new() };

        bridge.connect(555, &mut t);
        relay.receive_macos(1, &core::mem::take(&mut t.to_comp), &mut host);
        for (c, b) in relay.take_macos_outputs() {
            if c == 1 {
                t.to_app.extend_from_slice(&b);
            }
        }
        let notes = bridge.poll_events(&mut app, &mut windows, &mut t);
        assert!(
            notes.iter().any(|n| matches!(n, macws::BridgeNotification::Connected { width: 800, height: 600, .. }))
        );

        let screen = Screen {
            frame: AppRect::new(0.0, 0.0, 800.0, 600.0),
            visible_frame: AppRect::new(0.0, 0.0, 800.0, 576.0),
            backing_scale_factor: 1.0,
            ..Screen::main_default()
        };
        let mut win = Window::new(
            AppWindowId(1),
            AppRect::new(60.0, 140.0, 180.0, 100.0),
            WindowStyleMask::new(WindowStyleMask::TITLED | WindowStyleMask::CLOSABLE),
            BackingStoreType::Buffered,
            false,
            screen,
        );
        win.set_title(Some("Cocoa Live")).unwrap();
        let _surf = bridge.create_window(&win, &mut t);
        bridge.set_visible(&win, true, &mut t);
        let mut bs = BackingStore::new(180, 100, macws::PixelFormat::Bgrx8888).unwrap();
        bs.clear(0xFF_C0_8A_2E); // amber #c08a2e
        let buf_id = bridge.commit_frame(&win, &bs, Some(DamageRect::full(180, 100)), &mut t).unwrap();
        if let Some(bytes) = t.shm.get(&buf_id) {
            host.macos_bufs.insert((1, buf_id), bytes.clone());
        }
        windows.insert(win.id, win);

        relay.receive_macos(1, &core::mem::take(&mut t.to_comp), &mut host);
        pump_wayland(&mut relay, &mut server, cid, &mut host);
        assert_eq!(relay.protocol_error(), None);

        let mut fb = MemoryFramebuffer::new(800, 600);
        server.render(&mut fb);
        let sw = server.scene().windows().first().expect("relayed macOS xdg_toplevel window");
        assert_eq!(sw.title(), "Cocoa Live");
        let (wx, wy) = sw.position();
        let px = fb.pixel((wx + 30) as u32, (wy + 30) as u32).unwrap() & 0x00FF_FFFF;
        assert_eq!(px, 0xc08a2e, "relayed macOS fill colour must render in foreign compositor");

        // Click + key from foreign compositor reach AppKit.
        server.handle_input(InputEvent::PointerMotionAbsolute {
            time: 20,
            x: Fixed::from_int(wx + 20),
            y: Fixed::from_int(wy + 20),
        });
        server.handle_input(InputEvent::PointerButton { time: 21, button: 0x110, pressed: true });
        server.handle_input(InputEvent::Key { time: 22, key: 16, pressed: true }); // KEY_Q
        pump_wayland(&mut relay, &mut server, cid, &mut host);

        let mut got_mac = Vec::new();
        for (c, b) in relay.take_macos_outputs() {
            if c == 1 {
                got_mac.extend_from_slice(&b);
            }
        }
        let mut mstream = macws::Stream::<macws::FromCompositor>::new();
        mstream.push(&got_mac);
        let mut mrecs = Vec::new();
        while let Some(r) = mstream.next_record() {
            mrecs.push(r.unwrap());
        }
        assert!(
            mrecs
                .iter()
                .any(|r| matches!(r, macws::FromCompositor::PointerButton { button: 0x110, pressed: true, .. }))
        );
        assert!(mrecs.iter().any(|r| matches!(r, macws::FromCompositor::Key { evdev_code: 16, pressed: true, .. })));

        relay.shutdown(&mut host);
        pump_wayland(&mut relay, &mut server, cid, &mut host);
        assert_eq!(relay.protocol_error(), None);
    }
}
