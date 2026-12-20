//! Foreign-desktop Wayland window bridge (Phase 12).
//!
//! Models a live Wayland client that exposes Windows (`win32k`) and macOS
//! (`AppKit` Window Server) windows as standard `xdg_toplevel` and `xdg_popup`
//! surfaces backed by `wl_shm` shared-memory buffers inside GNOME (`Mutter`),
//! KDE Plasma (`KWin`), or Poly's own desktop compositor.
//!
//! Key property: **live desktop switch / reconnect**. The bridge owns each
//! window's stable [`ForeignWindowId`], role, geometry, z-order, visibility,
//! and backing [`ShmBuffer`]. Calling [`WaylandBridge::detach_all`] tears down
//! only the ephemeral Wayland object bindings while keeping every window and
//! pixel buffer alive; calling [`WaylandBridge::reattach_all`] with the new
//! [`CompositorKind`] recreates `wl_surface`, `xdg_surface`, `xdg_toplevel`,
//! `xdg_popup` (ordered after their parents), `zxdg_toplevel_decoration_v1`,
//! `wl_shm` buffers, titles, geometry, z-order, and full-surface damage.
//!
//! Sources (public specifications only): Wayland core protocol (`wl_surface`,
//! `wl_shm`, `wl_pointer`, `wl_keyboard`), `xdg-shell` (`xdg_surface`,
//! `xdg_toplevel`, `xdg_popup`, `xdg_positioner`), and
//! `zxdg_decoration_manager_v1` / `zxdg_toplevel_decoration_v1`.

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// Public `wl_shm::format` constant for opaque 32-bit `XRGB8888`.
pub const WL_SHM_FORMAT_XRGB8888: u32 = 1;
/// Public `wl_shm::format` constant for premultiplied 32-bit `ARGB8888`.
pub const WL_SHM_FORMAT_ARGB8888: u32 = 0;

/// Offset added to Linux evdev keycodes by XKB / Wayland `wl_keyboard.key`.
pub const XKB_KEYCODE_OFFSET: u32 = 8;

/// Maximum pixel dimension allowed for a bridged `wl_shm` buffer.
pub const MAX_BUFFER_DIM: u32 = 16_384;

/// Maximum total byte size allowed for one bridged `wl_shm` buffer (256 MiB).
pub const MAX_BUFFER_BYTES: usize = 256 << 20;

/// Origin personality owning a bridged window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AppWorld {
    /// Windows NT (`win32k`) top-level or popup window.
    Windows,
    /// macOS XNU (`AppKit` / Quartz) window or panel/popover.
    MacOs,
}

/// Foreign or native Wayland compositor target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompositorKind {
    /// Poly's own native compositor (supports server-side decorations).
    PolyDesktop,
    /// GNOME's Mutter compositor (client-side decorations only).
    GnomeMutter,
    /// KDE Plasma's KWin compositor (supports `xdg-decoration` server-side frames).
    KdeKWin,
    /// Generic Wayland compositor (defaults to server-side negotiation fallback).
    GenericWayland,
}

impl CompositorKind {
    /// Whether this compositor offers server-side window frames via
    /// `zxdg_decoration_manager_v1`.
    pub const fn supports_server_side_decoration(self) -> bool {
        matches!(self, Self::PolyDesktop | Self::KdeKWin)
    }

    /// Preferred decoration mode when attaching a framed toplevel.
    pub const fn preferred_decoration(self, requested_framed: bool) -> DecorationMode {
        if requested_framed && self.supports_server_side_decoration() {
            DecorationMode::ServerSide
        } else {
            DecorationMode::ClientSide
        }
    }

    /// Human-readable compositor name for diagnostics and reconnect events.
    pub const fn label(self) -> &'static str {
        match self {
            Self::PolyDesktop => "poly-compositor",
            Self::GnomeMutter => "mutter",
            Self::KdeKWin => "kwin",
            Self::GenericWayland => "wayland",
        }
    }
}

/// Window frame decoration mode (`zxdg_toplevel_decoration_v1.mode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DecorationMode {
    /// The app / bridge draws the title bar and window frame (e.g. under GNOME).
    ClientSide,
    /// The compositor draws the window frame (e.g. under Poly or KDE KWin).
    ServerSide,
}

/// Supported 32-bit `wl_shm` pixel formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    /// Opaque 32-bit pixels (alpha ignored); matches `win32k` `Bgrx8888`.
    Xrgb8888,
    /// Premultiplied 32-bit alpha pixels; matches `win32k` / `AppKit` `Bgra8888`.
    Argb8888,
}

impl PixelFormat {
    /// Public `wl_shm::format` wire code.
    pub const fn wl_shm_code(self) -> u32 {
        match self {
            Self::Xrgb8888 => WL_SHM_FORMAT_XRGB8888,
            Self::Argb8888 => WL_SHM_FORMAT_ARGB8888,
        }
    }

    /// Bytes per pixel for this format.
    pub const fn bytes_per_pixel(self) -> usize {
        4
    }
}

/// Logical pixel rectangle in compositor/surface coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self { x, y, width, height }
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Right edge using saturating arithmetic.
    pub const fn right(self) -> i32 {
        self.x.saturating_add(self.width as i32)
    }

    /// Bottom edge using saturating arithmetic.
    pub const fn bottom(self) -> i32 {
        self.y.saturating_add(self.height as i32)
    }

    /// Clamp this rectangle to `[0, max_w) x [0, max_h)`. Returns `None` if empty.
    pub fn clamp_to_extent(self, max_w: u32, max_h: u32) -> Option<Self> {
        if self.is_empty() || max_w == 0 || max_h == 0 {
            return None;
        }
        let x0 = self.x.max(0) as u64;
        let y0 = self.y.max(0) as u64;
        let x1 = (self.x as i64).saturating_add(self.width as i64).max(0) as u64;
        let y1 = (self.y as i64).saturating_add(self.height as i64).max(0) as u64;
        let cx0 = x0.min(max_w as u64);
        let cy0 = y0.min(max_h as u64);
        let cx1 = x1.min(max_w as u64);
        let cy1 = y1.min(max_h as u64);
        if cx1 <= cx0 || cy1 <= cy0 {
            None
        } else {
            Some(Self { x: cx0 as i32, y: cy0 as i32, width: (cx1 - cx0) as u32, height: (cy1 - cy0) as u32 })
        }
    }
}

/// Stable identifier of a bridged window that survives compositor switches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ForeignWindowId {
    pub world: AppWorld,
    pub native_id: u64,
}

impl ForeignWindowId {
    pub const fn windows(hwnd: u64) -> Self {
        Self { world: AppWorld::Windows, native_id: hwnd }
    }

    pub const fn macos(window_id: u64) -> Self {
        Self { world: AppWorld::MacOs, native_id: window_id }
    }
}

/// Subset of `xdg_positioner::gravity` for popup placement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PopupGravity {
    TopLeft,
    Top,
    TopRight,
    Left,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

/// Wayland `xdg-shell` role metadata for a bridged foreign window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowRole {
    /// Standard top-level application window (`xdg_toplevel`).
    Toplevel {
        app_id: String,
        title: String,
        min_size: Option<(u32, u32)>,
        max_size: Option<(u32, u32)>,
        maximized: bool,
        fullscreen: bool,
        minimized: bool,
        modal: bool,
        /// Whether the foreign app wants a window frame (title bar & borders).
        decorated: bool,
    },
    /// Transient menu, tooltip, dropdown, or popover (`xdg_popup`).
    Popup { parent: ForeignWindowId, anchor: Rect, gravity: PopupGravity, grab: bool },
}

impl WindowRole {
    /// Construct a default framed top-level window role.
    pub fn toplevel(app_id: impl Into<String>, title: impl Into<String>) -> Self {
        Self::Toplevel {
            app_id: app_id.into(),
            title: title.into(),
            min_size: None,
            max_size: None,
            maximized: false,
            fullscreen: false,
            minimized: false,
            modal: false,
            decorated: true,
        }
    }

    /// Construct a popup role anchored relative to `parent`.
    pub fn popup(parent: ForeignWindowId, anchor: Rect, gravity: PopupGravity, grab: bool) -> Self {
        Self::Popup { parent, anchor, gravity, grab }
    }

    pub const fn is_popup(&self) -> bool {
        matches!(self, Self::Popup { .. })
    }

    pub const fn parent_id(&self) -> Option<ForeignWindowId> {
        match self {
            Self::Popup { parent, .. } => Some(*parent),
            Self::Toplevel { .. } => None,
        }
    }
}

/// Backing shared-memory pixel buffer owned across desktop switches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShmBuffer {
    pub buffer_id: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: PixelFormat,
    /// Monotonically incremented each time pixel contents change.
    pub generation: u64,
    pub bytes: Vec<u8>,
}

impl ShmBuffer {
    /// Create a zero-initialized buffer after checking dimensions and size limits.
    pub fn new_zeroed(
        buffer_id: u64,
        width: u32,
        height: u32,
        format: PixelFormat,
        generation: u64,
    ) -> Result<Self, BridgeError> {
        if width == 0 || height == 0 || width > MAX_BUFFER_DIM || height > MAX_BUFFER_DIM {
            return Err(BridgeError::InvalidBuffer);
        }
        let stride = width.checked_mul(format.bytes_per_pixel() as u32).ok_or(BridgeError::InvalidBuffer)?;
        let len = (stride as usize).checked_mul(height as usize).ok_or(BridgeError::InvalidBuffer)?;
        if len > MAX_BUFFER_BYTES {
            return Err(BridgeError::InvalidBuffer);
        }
        Ok(Self { buffer_id, width, height, stride, format, generation, bytes: vec![0u8; len] })
    }

    /// Validate stride, dimensions, and backing byte slice length.
    pub fn validate(&self) -> Result<(), BridgeError> {
        if self.buffer_id == 0
            || self.width == 0
            || self.height == 0
            || self.width > MAX_BUFFER_DIM
            || self.height > MAX_BUFFER_DIM
        {
            return Err(BridgeError::InvalidBuffer);
        }
        let min_stride =
            self.width.checked_mul(self.format.bytes_per_pixel() as u32).ok_or(BridgeError::InvalidBuffer)?;
        if self.stride < min_stride {
            return Err(BridgeError::InvalidBuffer);
        }
        let required = (self.stride as usize).checked_mul(self.height as usize).ok_or(BridgeError::InvalidBuffer)?;
        if required > MAX_BUFFER_BYTES || self.bytes.len() < required {
            return Err(BridgeError::InvalidBuffer);
        }
        Ok(())
    }

    /// Full-buffer bounding rectangle.
    pub const fn full_rect(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }
}

/// Ephemeral Wayland object IDs allocated for one compositor connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaylandObjectIds {
    pub surface_id: u32,
    pub xdg_surface_id: u32,
    /// Present for `WindowRole::Toplevel`.
    pub toplevel_id: Option<u32>,
    /// Present for `WindowRole::Popup`.
    pub popup_id: Option<u32>,
    /// Present for toplevels when negotiating `zxdg_toplevel_decoration_v1`.
    pub decoration_id: Option<u32>,
    /// Present when a `ShmBuffer` has been uploaded to the current compositor.
    pub shm_pool_id: Option<u32>,
    pub wl_buffer_id: Option<u32>,
}

/// Current compositor-side `xdg_surface.configure` state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConfigureState {
    pub serial: u32,
    pub width: u32,
    pub height: u32,
    pub activated: bool,
    pub maximized: bool,
    pub fullscreen: bool,
    pub resizing: bool,
}

/// Active binding of a [`BridgeWindow`] to the current Wayland compositor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaylandBinding {
    pub ids: WaylandObjectIds,
    pub committed_generation: u64,
    pub configured_serial: u32,
    pub decoration_mode: DecorationMode,
    pub mapped: bool,
    pub focused: bool,
}

/// Complete tracked state of a bridged Windows or macOS window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BridgeWindow {
    pub id: ForeignWindowId,
    pub role: WindowRole,
    pub geometry: Rect,
    pub z_order: u32,
    pub visible: bool,
    pub buffer: Option<ShmBuffer>,
    pub pending_damage: Vec<Rect>,
    /// `Some` while connected to a compositor; `None` during `detach_all()`.
    pub binding: Option<WaylandBinding>,
}

/// Outbound Wayland client commands generated by [`WaylandBridge`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WaylandCommand {
    CreateShmPool {
        pool_id: u32,
        size_bytes: usize,
        buffer_id: u64,
    },
    CreateShmBuffer {
        pool_id: u32,
        wl_buffer_id: u32,
        width: u32,
        height: u32,
        stride: u32,
        format: PixelFormat,
    },
    CreateSurface {
        surface_id: u32,
    },
    SetBufferScale {
        surface_id: u32,
        scale: u32,
    },
    CreateXdgSurface {
        xdg_surface_id: u32,
        surface_id: u32,
    },
    CreateXdgToplevel {
        toplevel_id: u32,
        xdg_surface_id: u32,
        app_id: String,
        title: String,
        min_size: Option<(u32, u32)>,
        max_size: Option<(u32, u32)>,
    },
    CreateXdgPopup {
        popup_id: u32,
        xdg_surface_id: u32,
        parent_xdg_surface_id: u32,
        anchor: Rect,
        gravity: PopupGravity,
        grab: bool,
    },
    SetDecorationMode {
        decoration_id: u32,
        toplevel_id: u32,
        mode: DecorationMode,
    },
    SetWindowGeometry {
        xdg_surface_id: u32,
        rect: Rect,
    },
    SetTitle {
        toplevel_id: u32,
        title: String,
    },
    SetAppId {
        toplevel_id: u32,
        app_id: String,
    },
    SetToplevelState {
        toplevel_id: u32,
        maximized: bool,
        fullscreen: bool,
        minimized: bool,
    },
    AttachBuffer {
        surface_id: u32,
        wl_buffer_id: u32,
        dx: i32,
        dy: i32,
    },
    DamageBuffer {
        surface_id: u32,
        rect: Rect,
    },
    CommitSurface {
        surface_id: u32,
    },
    AckConfigure {
        xdg_surface_id: u32,
        serial: u32,
    },
    RaiseWindow {
        surface_id: u32,
        z_order: u32,
    },
    DestroyObject {
        object_id: u32,
    },
    /// Synthetic hint sent to the Windows/macOS personality after reattach so
    /// apps can refresh DPI / monitor metrics (analogous to RDP reconnect).
    NotifySessionReconnect {
        window: ForeignWindowId,
        compositor: CompositorKind,
        scale: u32,
    },
}

/// Decoded XKB keyboard modifier flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct XkbModifiers {
    pub shift: bool,
    pub caps_lock: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub num_lock: bool,
    pub logo: bool,
    pub group: u32,
}

impl XkbModifiers {
    pub const MASK_SHIFT: u32 = 1 << 0;
    pub const MASK_LOCK: u32 = 1 << 1;
    pub const MASK_CTRL: u32 = 1 << 2;
    pub const MASK_MOD1_ALT: u32 = 1 << 3;
    pub const MASK_MOD2_NUM: u32 = 1 << 4;
    pub const MASK_MOD4_LOGO: u32 = 1 << 6;

    /// Decode effective modifiers from Wayland `wl_keyboard.modifiers`.
    pub const fn from_wayland(depressed: u32, latched: u32, locked: u32, group: u32) -> Self {
        let active = depressed | latched | locked;
        Self {
            shift: active & Self::MASK_SHIFT != 0,
            caps_lock: locked & Self::MASK_LOCK != 0,
            ctrl: active & Self::MASK_CTRL != 0,
            alt: active & Self::MASK_MOD1_ALT != 0,
            num_lock: locked & Self::MASK_MOD2_NUM != 0,
            logo: active & Self::MASK_MOD4_LOGO != 0,
            group,
        }
    }
}

/// Inbound Wayland events received from the foreign compositor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WaylandEvent {
    PointerEnter { surface_id: u32, serial: u32, x: i32, y: i32 },
    PointerLeave { surface_id: u32, serial: u32 },
    PointerMotion { time_ms: u32, x: i32, y: i32 },
    PointerButton { serial: u32, time_ms: u32, button: u32, pressed: bool },
    PointerAxis { time_ms: u32, horizontal: bool, delta: i32 },
    KeyboardEnter { surface_id: u32, serial: u32, keys_xkb: Vec<u32> },
    KeyboardLeave { surface_id: u32, serial: u32 },
    KeyboardKey { serial: u32, time_ms: u32, xkb_keycode: u32, pressed: bool },
    KeyboardModifiers { serial: u32, mods_depressed: u32, mods_latched: u32, mods_locked: u32, group: u32 },
    XdgConfigure { xdg_surface_id: u32, state: ConfigureState },
    XdgPopupDone { popup_id: u32 },
    XdgToplevelClose { toplevel_id: u32 },
    DecorationConfigure { decoration_id: u32, mode: DecorationMode },
}

/// Translated input/window events forwarded back to Windows (`win32k`) or macOS (`AppKit`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForeignInputEvent {
    FocusGained {
        window: ForeignWindowId,
    },
    FocusLost {
        window: ForeignWindowId,
    },
    PointerEnter {
        window: ForeignWindowId,
        x: i32,
        y: i32,
    },
    PointerLeave {
        window: ForeignWindowId,
    },
    PointerMotion {
        window: ForeignWindowId,
        time_ms: u32,
        x: i32,
        y: i32,
    },
    PointerButton {
        window: ForeignWindowId,
        time_ms: u32,
        button: u32,
        x: i32,
        y: i32,
        pressed: bool,
    },
    PointerScroll {
        window: ForeignWindowId,
        time_ms: u32,
        horizontal: bool,
        delta: i32,
    },
    Key {
        window: ForeignWindowId,
        time_ms: u32,
        evdev_keycode: u32,
        xkb_keycode: u32,
        pressed: bool,
        modifiers: XkbModifiers,
    },
    ModifiersChanged {
        window: ForeignWindowId,
        modifiers: XkbModifiers,
    },
    ResizeConfigured {
        window: ForeignWindowId,
        width: u32,
        height: u32,
        activated: bool,
        maximized: bool,
        fullscreen: bool,
        resizing: bool,
    },
    PopupDismissed {
        window: ForeignWindowId,
    },
    CloseRequested {
        window: ForeignWindowId,
    },
    DecorationChanged {
        window: ForeignWindowId,
        mode: DecorationMode,
    },
}

/// Summary counters for diagnostics and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BridgeStats {
    pub live_windows: usize,
    pub attached_windows: usize,
    pub detached_windows: usize,
    pub live_buffers: usize,
    pub switch_count: u64,
    pub commands_emitted: u64,
}

/// Errors returned by [`WaylandBridge`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BridgeError {
    WindowExists,
    WindowNotFound,
    ParentNotFound,
    InvalidBuffer,
    InvalidRoleOperation,
}

/// Stateful client bridge mapping Windows/macOS windows onto a foreign Wayland compositor.
#[derive(Debug)]
pub struct WaylandBridge {
    compositor: CompositorKind,
    scale: u32,
    connected: bool,
    next_object_id: u32,
    next_z_order: u32,
    windows: BTreeMap<ForeignWindowId, BridgeWindow>,
    surface_to_window: BTreeMap<u32, ForeignWindowId>,
    xdg_surface_to_window: BTreeMap<u32, ForeignWindowId>,
    toplevel_to_window: BTreeMap<u32, ForeignWindowId>,
    popup_to_window: BTreeMap<u32, ForeignWindowId>,
    decoration_to_window: BTreeMap<u32, ForeignWindowId>,
    pointer_focus: Option<ForeignWindowId>,
    pointer_pos: (i32, i32),
    keyboard_focus: Option<ForeignWindowId>,
    modifiers: XkbModifiers,
    switch_count: u64,
    commands_emitted: u64,
}

impl WaylandBridge {
    /// Create a new bridge connected to `compositor` at integer `scale` (clamped to `>= 1`).
    pub fn new(compositor: CompositorKind, scale: u32) -> Self {
        Self {
            compositor,
            scale: scale.max(1),
            connected: true,
            next_object_id: 2, // 1 is reserved for wl_display
            next_z_order: 1,
            windows: BTreeMap::new(),
            surface_to_window: BTreeMap::new(),
            xdg_surface_to_window: BTreeMap::new(),
            toplevel_to_window: BTreeMap::new(),
            popup_to_window: BTreeMap::new(),
            decoration_to_window: BTreeMap::new(),
            pointer_focus: None,
            pointer_pos: (0, 0),
            keyboard_focus: None,
            modifiers: XkbModifiers::default(),
            switch_count: 0,
            commands_emitted: 0,
        }
    }

    pub const fn compositor(&self) -> CompositorKind {
        self.compositor
    }

    pub const fn scale(&self) -> u32 {
        self.scale
    }

    pub const fn is_connected(&self) -> bool {
        self.connected
    }

    pub const fn pointer_focus(&self) -> Option<ForeignWindowId> {
        self.pointer_focus
    }

    pub const fn keyboard_focus(&self) -> Option<ForeignWindowId> {
        self.keyboard_focus
    }

    pub const fn modifiers(&self) -> XkbModifiers {
        self.modifiers
    }

    pub fn window(&self, id: ForeignWindowId) -> Option<&BridgeWindow> {
        self.windows.get(&id)
    }

    pub fn windows(&self) -> impl Iterator<Item = &BridgeWindow> {
        self.windows.values()
    }

    pub fn stats(&self) -> BridgeStats {
        let mut attached = 0usize;
        let mut buffers = 0usize;
        for w in self.windows.values() {
            if w.binding.is_some() {
                attached += 1;
            }
            if w.buffer.is_some() {
                buffers += 1;
            }
        }
        BridgeStats {
            live_windows: self.windows.len(),
            attached_windows: attached,
            detached_windows: self.windows.len() - attached,
            live_buffers: buffers,
            switch_count: self.switch_count,
            commands_emitted: self.commands_emitted,
        }
    }

    /// Register a new Windows or macOS window. If the bridge is currently
    /// connected and `visible` is true, immediately emits Wayland creation commands.
    pub fn register_window(
        &mut self,
        id: ForeignWindowId,
        role: WindowRole,
        geometry: Rect,
        visible: bool,
    ) -> Result<Vec<WaylandCommand>, BridgeError> {
        if self.windows.contains_key(&id) {
            return Err(BridgeError::WindowExists);
        }
        if let WindowRole::Popup { parent, .. } = &role
            && !self.windows.contains_key(parent)
        {
            return Err(BridgeError::ParentNotFound);
        }

        let z_order = self.next_z_order;
        self.next_z_order = self.next_z_order.saturating_add(1);

        let window = BridgeWindow {
            id,
            role,
            geometry,
            z_order,
            visible,
            buffer: None,
            pending_damage: Vec::new(),
            binding: None,
        };
        self.windows.insert(id, window);

        let mut cmds = Vec::new();
        if self.connected && visible {
            self.bind_window(id, &mut cmds, false);
        }
        self.record_emitted(&cmds);
        Ok(cmds)
    }

    /// Attach or replace a window's backing `wl_shm` pixel buffer and emit
    /// buffer upload + damage + commit commands if bound.
    pub fn update_buffer(
        &mut self,
        id: ForeignWindowId,
        buffer: ShmBuffer,
        damage: &[Rect],
    ) -> Result<Vec<WaylandCommand>, BridgeError> {
        buffer.validate()?;
        let full = buffer.full_rect();
        let clipped_damage = clip_damage_list(damage, buffer.width, buffer.height, full);

        let mut cmds = Vec::new();
        let Some(win) = self.windows.get_mut(&id) else {
            return Err(BridgeError::WindowNotFound);
        };
        let buf_id = buffer.buffer_id;
        let width = buffer.width;
        let height = buffer.height;
        let stride = buffer.stride;
        let format = buffer.format;
        let size_bytes = buffer.bytes.len();
        let generation = buffer.generation;
        win.buffer = Some(buffer);

        if let Some(binding) = win.binding.clone() {
            let old_pool = binding.ids.shm_pool_id;
            let old_wl_buf = binding.ids.wl_buffer_id;
            let pool_id = self.alloc_id();
            let wl_buffer_id = self.alloc_id();
            cmds.push(WaylandCommand::CreateShmPool { pool_id, size_bytes, buffer_id: buf_id });
            cmds.push(WaylandCommand::CreateShmBuffer { pool_id, wl_buffer_id, width, height, stride, format });
            cmds.push(WaylandCommand::AttachBuffer { surface_id: binding.ids.surface_id, wl_buffer_id, dx: 0, dy: 0 });
            for r in &clipped_damage {
                cmds.push(WaylandCommand::DamageBuffer { surface_id: binding.ids.surface_id, rect: *r });
            }
            cmds.push(WaylandCommand::CommitSurface { surface_id: binding.ids.surface_id });
            if let Some(old) = old_wl_buf {
                cmds.push(WaylandCommand::DestroyObject { object_id: old });
            }
            if let Some(old) = old_pool {
                cmds.push(WaylandCommand::DestroyObject { object_id: old });
            }
            if let Some(win) = self.windows.get_mut(&id)
                && let Some(b) = win.binding.as_mut()
            {
                b.ids.shm_pool_id = Some(pool_id);
                b.ids.wl_buffer_id = Some(wl_buffer_id);
                b.committed_generation = generation;
                win.pending_damage.clear();
            }
        } else if let Some(win) = self.windows.get_mut(&id) {
            win.pending_damage.extend(clipped_damage);
        }

        self.record_emitted(&cmds);
        Ok(cmds)
    }

    /// Record a damaged rectangle on a window's surface and commit if bound.
    pub fn add_damage(&mut self, id: ForeignWindowId, rect: Rect) -> Result<Vec<WaylandCommand>, BridgeError> {
        let mut cmds = Vec::new();
        let win = self.windows.get_mut(&id).ok_or(BridgeError::WindowNotFound)?;
        let clipped = match &win.buffer {
            Some(buf) => rect.clamp_to_extent(buf.width, buf.height),
            None if !rect.is_empty() => Some(rect),
            None => None,
        };
        if let Some(r) = clipped {
            if let Some(binding) = &win.binding {
                cmds.push(WaylandCommand::DamageBuffer { surface_id: binding.ids.surface_id, rect: r });
                cmds.push(WaylandCommand::CommitSurface { surface_id: binding.ids.surface_id });
            } else {
                win.pending_damage.push(r);
            }
        }
        self.record_emitted(&cmds);
        Ok(cmds)
    }

    /// Update a toplevel window's title.
    pub fn set_title(&mut self, id: ForeignWindowId, title: &str) -> Result<Vec<WaylandCommand>, BridgeError> {
        let mut cmds = Vec::new();
        let win = self.windows.get_mut(&id).ok_or(BridgeError::WindowNotFound)?;
        match &mut win.role {
            WindowRole::Toplevel { title: cur, .. } => {
                *cur = title.to_string();
                if let Some(binding) = &win.binding
                    && let Some(toplevel_id) = binding.ids.toplevel_id
                {
                    cmds.push(WaylandCommand::SetTitle { toplevel_id, title: title.to_string() });
                }
            }
            WindowRole::Popup { .. } => return Err(BridgeError::InvalidRoleOperation),
        }
        self.record_emitted(&cmds);
        Ok(cmds)
    }

    /// Update a window's logical geometry and emit `xdg_surface.set_window_geometry` if bound.
    pub fn set_geometry(&mut self, id: ForeignWindowId, geometry: Rect) -> Result<Vec<WaylandCommand>, BridgeError> {
        let mut cmds = Vec::new();
        let win = self.windows.get_mut(&id).ok_or(BridgeError::WindowNotFound)?;
        win.geometry = geometry;
        if let Some(binding) = &win.binding {
            cmds.push(WaylandCommand::SetWindowGeometry { xdg_surface_id: binding.ids.xdg_surface_id, rect: geometry });
            cmds.push(WaylandCommand::CommitSurface { surface_id: binding.ids.surface_id });
        }
        self.record_emitted(&cmds);
        Ok(cmds)
    }

    /// Raise a window to the top of the z-order stack.
    pub fn raise_window(&mut self, id: ForeignWindowId) -> Result<Vec<WaylandCommand>, BridgeError> {
        if !self.windows.contains_key(&id) {
            return Err(BridgeError::WindowNotFound);
        }
        let z = self.next_z_order;
        self.next_z_order = self.next_z_order.saturating_add(1);
        let mut cmds = Vec::new();
        if let Some(win) = self.windows.get_mut(&id) {
            win.z_order = z;
            if let Some(binding) = &win.binding {
                cmds.push(WaylandCommand::RaiseWindow { surface_id: binding.ids.surface_id, z_order: z });
            }
        }
        self.record_emitted(&cmds);
        Ok(cmds)
    }

    /// Show or hide a window while preserving its backing buffer.
    pub fn set_visible(&mut self, id: ForeignWindowId, visible: bool) -> Result<Vec<WaylandCommand>, BridgeError> {
        let (was_visible, was_bound) = {
            let win = self.windows.get(&id).ok_or(BridgeError::WindowNotFound)?;
            (win.visible, win.binding.is_some())
        };
        if was_visible == visible {
            return Ok(Vec::new());
        }
        if let Some(win) = self.windows.get_mut(&id) {
            win.visible = visible;
        }
        let mut cmds = Vec::new();
        if self.connected {
            if visible && !was_bound {
                self.bind_window(id, &mut cmds, false);
            } else if !visible && was_bound {
                let children = self.collect_descendants(id);
                for child in children.into_iter().rev() {
                    self.unbind_window(child, &mut cmds, false);
                }
                self.unbind_window(id, &mut cmds, false);
            }
        }
        self.record_emitted(&cmds);
        Ok(cmds)
    }

    /// Destroy a window and any popups parented to it.
    pub fn destroy_window(&mut self, id: ForeignWindowId) -> Result<Vec<WaylandCommand>, BridgeError> {
        if !self.windows.contains_key(&id) {
            return Err(BridgeError::WindowNotFound);
        }
        let mut to_remove = self.collect_descendants(id);
        to_remove.push(id);
        // Remove deepest popups first so compositor sees child destruction before parent.
        let mut cmds = Vec::new();
        for wid in to_remove {
            self.unbind_window(wid, &mut cmds, false);
            self.windows.remove(&wid);
            if self.pointer_focus == Some(wid) {
                self.pointer_focus = None;
            }
            if self.keyboard_focus == Some(wid) {
                self.keyboard_focus = None;
            }
        }
        self.record_emitted(&cmds);
        Ok(cmds)
    }

    /// Suspend every Wayland surface binding for a live desktop switch while
    /// preserving all window records, IDs, geometry, z-order, titles, and
    /// backing `ShmBuffer` pixel data.
    pub fn detach_all(&mut self) -> Vec<WaylandCommand> {
        let mut cmds = Vec::new();
        // Destroy popups before toplevels (reverse depth, descending z-order).
        let mut order: Vec<(usize, u32, ForeignWindowId)> =
            self.windows.values().map(|w| (self.popup_depth(w.id), w.z_order, w.id)).collect();
        order.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

        for (_, _, wid) in order {
            self.unbind_window(wid, &mut cmds, true);
        }

        self.surface_to_window.clear();
        self.xdg_surface_to_window.clear();
        self.toplevel_to_window.clear();
        self.popup_to_window.clear();
        self.decoration_to_window.clear();
        self.pointer_focus = None;
        self.keyboard_focus = None;
        self.modifiers = XkbModifiers::default();
        self.connected = false;
        self.record_emitted(&cmds);
        cmds
    }

    /// Recreate all visible Windows and macOS surfaces on `new_compositor`,
    /// preserving titles, geometry, z-order, popup parenting, and backing
    /// `wl_shm` pixel buffers, and queueing full damage + session reconnect hints.
    pub fn reattach_all(&mut self, new_compositor: CompositorKind, new_scale: u32) -> Vec<WaylandCommand> {
        if self.connected {
            let mut cmds = self.detach_all();
            cmds.extend(self.reattach_inner(new_compositor, new_scale));
            return cmds;
        }
        self.reattach_inner(new_compositor, new_scale)
    }

    fn reattach_inner(&mut self, new_compositor: CompositorKind, new_scale: u32) -> Vec<WaylandCommand> {
        self.compositor = new_compositor;
        self.scale = new_scale.max(1);
        self.connected = true;
        self.next_object_id = 2;
        self.switch_count = self.switch_count.saturating_add(1);

        // Attach toplevels first in ascending z-order, then popups by nesting depth.
        let mut order: Vec<(usize, u32, ForeignWindowId)> =
            self.windows.values().filter(|w| w.visible).map(|w| (self.popup_depth(w.id), w.z_order, w.id)).collect();
        order.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        let mut cmds = Vec::new();
        for (_, _, wid) in order {
            self.bind_window(wid, &mut cmds, true);
        }
        self.record_emitted(&cmds);
        cmds
    }

    /// Translate an inbound Wayland compositor event into an abstract
    /// [`ForeignInputEvent`] plus any automatic protocol replies (such as
    /// `xdg_surface.ack_configure`).
    pub fn handle_event(&mut self, event: WaylandEvent) -> (Option<ForeignInputEvent>, Vec<WaylandCommand>) {
        let mut cmds = Vec::new();
        let translated = match event {
            WaylandEvent::PointerEnter { surface_id, serial: _, x, y } => {
                let win = self.surface_to_window.get(&surface_id).copied();
                self.pointer_focus = win;
                self.pointer_pos = (x, y);
                win.map(|window| ForeignInputEvent::PointerEnter { window, x, y })
            }
            WaylandEvent::PointerLeave { surface_id, serial: _ } => {
                let win = self.surface_to_window.get(&surface_id).copied();
                if self.pointer_focus == win {
                    self.pointer_focus = None;
                }
                win.map(|window| ForeignInputEvent::PointerLeave { window })
            }
            WaylandEvent::PointerMotion { time_ms, x, y } => {
                self.pointer_pos = (x, y);
                self.pointer_focus.map(|window| ForeignInputEvent::PointerMotion { window, time_ms, x, y })
            }
            WaylandEvent::PointerButton { serial: _, time_ms, button, pressed } => {
                let (x, y) = self.pointer_pos;
                self.pointer_focus.map(|window| ForeignInputEvent::PointerButton {
                    window,
                    time_ms,
                    button,
                    x,
                    y,
                    pressed,
                })
            }
            WaylandEvent::PointerAxis { time_ms, horizontal, delta } => {
                self.pointer_focus.map(|window| ForeignInputEvent::PointerScroll { window, time_ms, horizontal, delta })
            }
            WaylandEvent::KeyboardEnter { surface_id, serial: _, keys_xkb: _ } => {
                let win = self.surface_to_window.get(&surface_id).copied();
                if let Some(prev) = self.keyboard_focus
                    && let Some(pw) = self.windows.get_mut(&prev)
                    && let Some(b) = pw.binding.as_mut()
                {
                    b.focused = false;
                }
                self.keyboard_focus = win;
                if let Some(w) = win
                    && let Some(bw) = self.windows.get_mut(&w)
                    && let Some(b) = bw.binding.as_mut()
                {
                    b.focused = true;
                }
                win.map(|window| ForeignInputEvent::FocusGained { window })
            }
            WaylandEvent::KeyboardLeave { surface_id, serial: _ } => {
                let win = self.surface_to_window.get(&surface_id).copied();
                if let Some(w) = win
                    && let Some(bw) = self.windows.get_mut(&w)
                    && let Some(b) = bw.binding.as_mut()
                {
                    b.focused = false;
                }
                if self.keyboard_focus == win {
                    self.keyboard_focus = None;
                }
                win.map(|window| ForeignInputEvent::FocusLost { window })
            }
            WaylandEvent::KeyboardKey { serial: _, time_ms, xkb_keycode, pressed } => {
                let evdev_keycode = xkb_keycode.saturating_sub(XKB_KEYCODE_OFFSET);
                let modifiers = self.modifiers;
                self.keyboard_focus.map(|window| ForeignInputEvent::Key {
                    window,
                    time_ms,
                    evdev_keycode,
                    xkb_keycode,
                    pressed,
                    modifiers,
                })
            }
            WaylandEvent::KeyboardModifiers { serial: _, mods_depressed, mods_latched, mods_locked, group } => {
                self.modifiers = XkbModifiers::from_wayland(mods_depressed, mods_latched, mods_locked, group);
                let modifiers = self.modifiers;
                self.keyboard_focus.map(|window| ForeignInputEvent::ModifiersChanged { window, modifiers })
            }
            WaylandEvent::XdgConfigure { xdg_surface_id, state } => {
                let Some(window) = self.xdg_surface_to_window.get(&xdg_surface_id).copied() else {
                    return (None, cmds);
                };
                if let Some(bw) = self.windows.get_mut(&window) {
                    if state.width > 0 {
                        bw.geometry.width = state.width;
                    }
                    if state.height > 0 {
                        bw.geometry.height = state.height;
                    }
                    if let WindowRole::Toplevel { maximized, fullscreen, .. } = &mut bw.role {
                        *maximized = state.maximized;
                        *fullscreen = state.fullscreen;
                    }
                    if let Some(b) = bw.binding.as_mut() {
                        b.configured_serial = state.serial;
                        b.mapped = true;
                        b.focused = state.activated;
                    }
                }
                cmds.push(WaylandCommand::AckConfigure { xdg_surface_id, serial: state.serial });
                Some(ForeignInputEvent::ResizeConfigured {
                    window,
                    width: state.width,
                    height: state.height,
                    activated: state.activated,
                    maximized: state.maximized,
                    fullscreen: state.fullscreen,
                    resizing: state.resizing,
                })
            }
            WaylandEvent::XdgPopupDone { popup_id } => {
                let win = self.popup_to_window.get(&popup_id).copied();
                win.map(|window| ForeignInputEvent::PopupDismissed { window })
            }
            WaylandEvent::XdgToplevelClose { toplevel_id } => {
                let win = self.toplevel_to_window.get(&toplevel_id).copied();
                win.map(|window| ForeignInputEvent::CloseRequested { window })
            }
            WaylandEvent::DecorationConfigure { decoration_id, mode } => {
                let Some(window) = self.decoration_to_window.get(&decoration_id).copied() else {
                    return (None, cmds);
                };
                if let Some(bw) = self.windows.get_mut(&window)
                    && let Some(b) = bw.binding.as_mut()
                {
                    b.decoration_mode = mode;
                }
                Some(ForeignInputEvent::DecorationChanged { window, mode })
            }
        };
        self.record_emitted(&cmds);
        (translated, cmds)
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_object_id;
        self.next_object_id = self.next_object_id.saturating_add(1);
        id
    }

    fn record_emitted(&mut self, cmds: &[WaylandCommand]) {
        self.commands_emitted = self.commands_emitted.saturating_add(cmds.len() as u64);
    }

    fn popup_depth(&self, mut id: ForeignWindowId) -> usize {
        let mut depth = 0usize;
        let max_hops = self.windows.len();
        while depth <= max_hops {
            let Some(win) = self.windows.get(&id) else {
                break;
            };
            let Some(parent) = win.role.parent_id() else {
                break;
            };
            depth += 1;
            id = parent;
        }
        depth
    }

    fn collect_descendants(&self, root: ForeignWindowId) -> Vec<ForeignWindowId> {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(cur) = stack.pop() {
            for win in self.windows.values() {
                if win.role.parent_id() == Some(cur) && !out.contains(&win.id) {
                    out.push(win.id);
                    stack.push(win.id);
                }
            }
        }
        // Reverse so deepest popups come first.
        out.reverse();
        out
    }

    fn bind_window(&mut self, id: ForeignWindowId, cmds: &mut Vec<WaylandCommand>, is_reconnect: bool) {
        let Some(snapshot) = self.windows.get(&id).cloned() else {
            return;
        };
        if snapshot.binding.is_some() {
            return;
        }

        // Popups require a currently bound parent xdg_surface.
        let parent_xdg_surface_id = match &snapshot.role {
            WindowRole::Popup { parent, .. } => {
                let Some(parent_win) = self.windows.get(parent) else {
                    return;
                };
                let Some(parent_binding) = &parent_win.binding else {
                    return;
                };
                Some(parent_binding.ids.xdg_surface_id)
            }
            WindowRole::Toplevel { .. } => None,
        };

        let surface_id = self.alloc_id();
        let xdg_surface_id = self.alloc_id();
        cmds.push(WaylandCommand::CreateSurface { surface_id });
        if self.scale > 1 {
            cmds.push(WaylandCommand::SetBufferScale { surface_id, scale: self.scale });
        }
        cmds.push(WaylandCommand::CreateXdgSurface { xdg_surface_id, surface_id });

        let (toplevel_id, popup_id, decoration_id, decoration_mode) = match &snapshot.role {
            WindowRole::Toplevel {
                app_id,
                title,
                min_size,
                max_size,
                maximized,
                fullscreen,
                minimized,
                decorated,
                ..
            } => {
                let tl_id = self.alloc_id();
                cmds.push(WaylandCommand::CreateXdgToplevel {
                    toplevel_id: tl_id,
                    xdg_surface_id,
                    app_id: app_id.clone(),
                    title: title.clone(),
                    min_size: *min_size,
                    max_size: *max_size,
                });
                let mode = self.compositor.preferred_decoration(*decorated);
                let dec_id = if *decorated {
                    let did = self.alloc_id();
                    cmds.push(WaylandCommand::SetDecorationMode { decoration_id: did, toplevel_id: tl_id, mode });
                    Some(did)
                } else {
                    None
                };
                if *maximized || *fullscreen || *minimized {
                    cmds.push(WaylandCommand::SetToplevelState {
                        toplevel_id: tl_id,
                        maximized: *maximized,
                        fullscreen: *fullscreen,
                        minimized: *minimized,
                    });
                }
                (Some(tl_id), None, dec_id, mode)
            }
            WindowRole::Popup { anchor, gravity, grab, .. } => {
                let p_id = self.alloc_id();
                cmds.push(WaylandCommand::CreateXdgPopup {
                    popup_id: p_id,
                    xdg_surface_id,
                    parent_xdg_surface_id: parent_xdg_surface_id.unwrap_or(0),
                    anchor: *anchor,
                    gravity: *gravity,
                    grab: *grab,
                });
                (None, Some(p_id), None, DecorationMode::ClientSide)
            }
        };

        if !snapshot.geometry.is_empty() {
            cmds.push(WaylandCommand::SetWindowGeometry { xdg_surface_id, rect: snapshot.geometry });
        }

        let mut shm_pool_id = None;
        let mut wl_buffer_id = None;
        let mut committed_generation = 0;

        if let Some(buf) = &snapshot.buffer {
            let pid = self.alloc_id();
            let bid = self.alloc_id();
            cmds.push(WaylandCommand::CreateShmPool {
                pool_id: pid,
                size_bytes: buf.bytes.len(),
                buffer_id: buf.buffer_id,
            });
            cmds.push(WaylandCommand::CreateShmBuffer {
                pool_id: pid,
                wl_buffer_id: bid,
                width: buf.width,
                height: buf.height,
                stride: buf.stride,
                format: buf.format,
            });
            cmds.push(WaylandCommand::AttachBuffer { surface_id, wl_buffer_id: bid, dx: 0, dy: 0 });
            let damage = if is_reconnect || snapshot.pending_damage.is_empty() {
                vec![buf.full_rect()]
            } else {
                clip_damage_list(&snapshot.pending_damage, buf.width, buf.height, buf.full_rect())
            };
            for r in damage {
                cmds.push(WaylandCommand::DamageBuffer { surface_id, rect: r });
            }
            shm_pool_id = Some(pid);
            wl_buffer_id = Some(bid);
            committed_generation = buf.generation;
        }

        cmds.push(WaylandCommand::RaiseWindow { surface_id, z_order: snapshot.z_order });
        cmds.push(WaylandCommand::CommitSurface { surface_id });

        if is_reconnect {
            cmds.push(WaylandCommand::NotifySessionReconnect {
                window: id,
                compositor: self.compositor,
                scale: self.scale,
            });
        }

        self.surface_to_window.insert(surface_id, id);
        self.xdg_surface_to_window.insert(xdg_surface_id, id);
        if let Some(tl) = toplevel_id {
            self.toplevel_to_window.insert(tl, id);
        }
        if let Some(p) = popup_id {
            self.popup_to_window.insert(p, id);
        }
        if let Some(d) = decoration_id {
            self.decoration_to_window.insert(d, id);
        }

        if let Some(win) = self.windows.get_mut(&id) {
            win.pending_damage.clear();
            win.binding = Some(WaylandBinding {
                ids: WaylandObjectIds {
                    surface_id,
                    xdg_surface_id,
                    toplevel_id,
                    popup_id,
                    decoration_id,
                    shm_pool_id,
                    wl_buffer_id,
                },
                committed_generation,
                configured_serial: 0,
                decoration_mode,
                mapped: snapshot.buffer.is_some(),
                focused: false,
            });
        }
    }

    fn unbind_window(&mut self, id: ForeignWindowId, cmds: &mut Vec<WaylandCommand>, queue_full_damage: bool) {
        let Some(win) = self.windows.get_mut(&id) else {
            return;
        };
        let Some(binding) = win.binding.take() else {
            return;
        };
        if queue_full_damage && let Some(buf) = &win.buffer {
            win.pending_damage.clear();
            win.pending_damage.push(buf.full_rect());
        }

        let ids = binding.ids;
        self.surface_to_window.remove(&ids.surface_id);
        self.xdg_surface_to_window.remove(&ids.xdg_surface_id);
        if let Some(tl) = ids.toplevel_id {
            self.toplevel_to_window.remove(&tl);
            cmds.push(WaylandCommand::DestroyObject { object_id: tl });
        }
        if let Some(p) = ids.popup_id {
            self.popup_to_window.remove(&p);
            cmds.push(WaylandCommand::DestroyObject { object_id: p });
        }
        if let Some(d) = ids.decoration_id {
            self.decoration_to_window.remove(&d);
            cmds.push(WaylandCommand::DestroyObject { object_id: d });
        }
        cmds.push(WaylandCommand::DestroyObject { object_id: ids.xdg_surface_id });
        cmds.push(WaylandCommand::DestroyObject { object_id: ids.surface_id });
        if let Some(b) = ids.wl_buffer_id {
            cmds.push(WaylandCommand::DestroyObject { object_id: b });
        }
        if let Some(p) = ids.shm_pool_id {
            cmds.push(WaylandCommand::DestroyObject { object_id: p });
        }
    }
}

fn clip_damage_list(damage: &[Rect], width: u32, height: u32, fallback: Rect) -> Vec<Rect> {
    if damage.is_empty() {
        return vec![fallback];
    }
    let mut out = Vec::new();
    for r in damage {
        if let Some(clipped) = r.clamp_to_extent(width, height) {
            out.push(clipped);
        }
    }
    if out.is_empty() {
        out.push(fallback);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_buffer(buffer_id: u64, w: u32, h: u32, fill: u8, generation: u64) -> ShmBuffer {
        let mut buf = ShmBuffer::new_zeroed(buffer_id, w, h, PixelFormat::Argb8888, generation).unwrap();
        buf.bytes.fill(fill);
        buf
    }

    #[test]
    fn attach_toplevel_buffer_and_damage_gnome_vs_kwin() {
        let mut gnome = WaylandBridge::new(CompositorKind::GnomeMutter, 2);
        let id = ForeignWindowId::windows(0x1001);
        let cmds = gnome
            .register_window(
                id,
                WindowRole::toplevel("notepad.exe", "Untitled - Notepad"),
                Rect::new(0, 0, 800, 600),
                true,
            )
            .unwrap();

        assert!(cmds.iter().any(|c| matches!(c, WaylandCommand::SetBufferScale { scale: 2, .. })));
        assert!(
            cmds.iter()
                .any(|c| matches!(c, WaylandCommand::SetDecorationMode { mode: DecorationMode::ClientSide, .. }))
        );
        assert!(cmds.iter().any(|c| matches!(
            c,
            WaylandCommand::CreateXdgToplevel { title, app_id, .. }
                if title == "Untitled - Notepad" && app_id == "notepad.exe"
        )));

        let buf = test_buffer(42, 800, 600, 0xAB, 1);
        let buf_cmds = gnome.update_buffer(id, buf, &[Rect::new(-10, 5, 100, 50)]).unwrap();
        assert!(buf_cmds.iter().any(|c| matches!(c, WaylandCommand::CreateShmPool { buffer_id: 42, .. })));
        assert!(buf_cmds.iter().any(|c| matches!(
            c,
            WaylandCommand::DamageBuffer { rect, .. } if *rect == Rect::new(0, 5, 90, 50)
        )));
        assert!(buf_cmds.iter().any(|c| matches!(c, WaylandCommand::CommitSurface { .. })));

        // KWin uses server-side decoration by default.
        let mut kwin = WaylandBridge::new(CompositorKind::KdeKWin, 1);
        let mac_id = ForeignWindowId::macos(7);
        let kcmds = kwin
            .register_window(
                mac_id,
                WindowRole::toplevel("com.apple.TextEdit", "Notes"),
                Rect::new(0, 0, 640, 480),
                true,
            )
            .unwrap();
        assert!(
            kcmds
                .iter()
                .any(|c| matches!(c, WaylandCommand::SetDecorationMode { mode: DecorationMode::ServerSide, .. }))
        );
    }

    #[test]
    fn popup_attaches_with_parent_xdg_surface_and_dismisses() {
        let mut bridge = WaylandBridge::new(CompositorKind::KdeKWin, 1);
        let parent = ForeignWindowId::windows(0x200);
        let popup = ForeignWindowId::windows(0x201);

        // Missing parent fails cleanly.
        assert_eq!(
            bridge.register_window(
                popup,
                WindowRole::popup(parent, Rect::new(10, 20, 120, 24), PopupGravity::BottomLeft, true),
                Rect::new(0, 0, 180, 200),
                true,
            ),
            Err(BridgeError::ParentNotFound)
        );

        bridge
            .register_window(parent, WindowRole::toplevel("app.exe", "Main"), Rect::new(0, 0, 800, 600), true)
            .unwrap();
        let parent_xdg = bridge.window(parent).unwrap().binding.as_ref().unwrap().ids.xdg_surface_id;
        let cmds = bridge
            .register_window(
                popup,
                WindowRole::popup(parent, Rect::new(10, 20, 120, 24), PopupGravity::BottomLeft, true),
                Rect::new(0, 0, 180, 200),
                true,
            )
            .unwrap();

        let popup_id = bridge.window(popup).unwrap().binding.as_ref().unwrap().ids.popup_id.unwrap();
        assert!(cmds.iter().any(|c| matches!(
            c,
            WaylandCommand::CreateXdgPopup { parent_xdg_surface_id, grab: true, .. }
                if *parent_xdg_surface_id == parent_xdg
        )));

        let (ev, _) = bridge.handle_event(WaylandEvent::XdgPopupDone { popup_id });
        assert_eq!(ev, Some(ForeignInputEvent::PopupDismissed { window: popup }));

        // Destroying parent cascades to child popup cleanly.
        let destroy_cmds = bridge.destroy_window(parent).unwrap();
        assert_eq!(bridge.stats().live_windows, 0);
        let popup_destroy_pos = destroy_cmds
            .iter()
            .position(|c| matches!(c, WaylandCommand::DestroyObject { object_id } if *object_id == popup_id))
            .unwrap();
        let parent_destroy_pos = destroy_cmds
            .iter()
            .position(|c| matches!(c, WaylandCommand::DestroyObject { object_id } if *object_id == parent_xdg))
            .unwrap();
        assert!(popup_destroy_pos < parent_destroy_pos);
    }

    #[test]
    fn live_desktop_switch_preserves_windows_buffers_zorder_and_popups() {
        let mut bridge = WaylandBridge::new(CompositorKind::PolyDesktop, 1);
        let win_a = ForeignWindowId::windows(0xA);
        let win_b = ForeignWindowId::macos(0xB);
        let menu_a = ForeignWindowId::windows(0xA1);

        bridge
            .register_window(win_a, WindowRole::toplevel("chrome.exe", "Tab 1"), Rect::new(0, 0, 1024, 768), true)
            .unwrap();
        bridge
            .register_window(win_b, WindowRole::toplevel("com.example.App", "Editor"), Rect::new(0, 0, 900, 600), true)
            .unwrap();
        bridge
            .register_window(
                menu_a,
                WindowRole::popup(win_a, Rect::new(50, 30, 80, 20), PopupGravity::Bottom, true),
                Rect::new(0, 0, 200, 150),
                true,
            )
            .unwrap();

        bridge.update_buffer(win_a, test_buffer(101, 64, 64, 0x11, 3), &[]).unwrap();
        bridge.update_buffer(win_b, test_buffer(202, 32, 32, 0x22, 5), &[]).unwrap();
        bridge.raise_window(win_a).unwrap();
        let z_a = bridge.window(win_a).unwrap().z_order;
        let z_b = bridge.window(win_b).unwrap().z_order;
        assert!(z_a > z_b);

        // Detach for live switch: Poly Desktop -> GNOME Mutter.
        let detach_cmds = bridge.detach_all();
        assert!(!bridge.is_connected());
        assert!(!detach_cmds.is_empty());
        let stats = bridge.stats();
        assert_eq!(stats.live_windows, 3);
        assert_eq!(stats.attached_windows, 0);
        assert_eq!(stats.detached_windows, 3);
        assert_eq!(stats.live_buffers, 2);
        // Pixel bytes are still intact in memory.
        assert_eq!(bridge.window(win_a).unwrap().buffer.as_ref().unwrap().bytes[0], 0x11);
        assert_eq!(bridge.window(win_b).unwrap().buffer.as_ref().unwrap().bytes[0], 0x22);

        // Reattach to GNOME Mutter at 2x scale.
        let reattach_cmds = bridge.reattach_all(CompositorKind::GnomeMutter, 2);
        assert!(bridge.is_connected());
        assert_eq!(bridge.compositor(), CompositorKind::GnomeMutter);
        assert_eq!(bridge.scale(), 2);
        assert_eq!(bridge.stats().attached_windows, 3);
        assert_eq!(bridge.stats().switch_count, 1);

        // Both backing buffers were re-uploaded with full damage and reconnect hints.
        assert!(reattach_cmds.iter().any(|c| matches!(c, WaylandCommand::CreateShmPool { buffer_id: 101, .. })));
        assert!(reattach_cmds.iter().any(|c| matches!(c, WaylandCommand::CreateShmPool { buffer_id: 202, .. })));
        assert!(
            reattach_cmds
                .iter()
                .any(|c| matches!(c, WaylandCommand::SetDecorationMode { mode: DecorationMode::ClientSide, .. }))
        );
        assert!(reattach_cmds.iter().any(|c| matches!(
            c,
            WaylandCommand::NotifySessionReconnect { window, compositor: CompositorKind::GnomeMutter, scale: 2 }
                if *window == win_a
        )));

        // Popup was created strictly after its parent xdg_surface.
        let parent_xdg = bridge.window(win_a).unwrap().binding.as_ref().unwrap().ids.xdg_surface_id;
        let create_parent_pos = reattach_cmds
            .iter()
            .position(|c| matches!(c, WaylandCommand::CreateXdgSurface { xdg_surface_id, .. } if *xdg_surface_id == parent_xdg))
            .unwrap();
        let create_popup_pos = reattach_cmds
            .iter()
            .position(|c| matches!(c, WaylandCommand::CreateXdgPopup { parent_xdg_surface_id, .. } if *parent_xdg_surface_id == parent_xdg))
            .unwrap();
        assert!(create_parent_pos < create_popup_pos);

        // Reattach again: GNOME -> KDE Plasma.
        let _ = bridge.detach_all();
        let kwin_cmds = bridge.reattach_all(CompositorKind::KdeKWin, 1);
        assert_eq!(bridge.stats().switch_count, 2);
        assert!(
            kwin_cmds
                .iter()
                .any(|c| matches!(c, WaylandCommand::SetDecorationMode { mode: DecorationMode::ServerSide, .. }))
        );
        // z-order preserved across switches.
        assert!(bridge.window(win_a).unwrap().z_order > bridge.window(win_b).unwrap().z_order);
        assert_eq!(bridge.window(win_a).unwrap().buffer.as_ref().unwrap().bytes[0], 0x11);
    }

    #[test]
    fn input_focus_xkb_modifiers_configure_and_close_translation() {
        let mut bridge = WaylandBridge::new(CompositorKind::KdeKWin, 1);
        let id = ForeignWindowId::windows(0x99);
        bridge
            .register_window(id, WindowRole::toplevel("calc.exe", "Calculator"), Rect::new(0, 0, 320, 480), true)
            .unwrap();
        let ids = bridge.window(id).unwrap().binding.as_ref().unwrap().ids;

        let (ev, _) =
            bridge.handle_event(WaylandEvent::PointerEnter { surface_id: ids.surface_id, serial: 1, x: 40, y: 80 });
        assert_eq!(ev, Some(ForeignInputEvent::PointerEnter { window: id, x: 40, y: 80 }));

        let (ev, _) = bridge.handle_event(WaylandEvent::PointerMotion { time_ms: 10, x: 45, y: 85 });
        assert_eq!(ev, Some(ForeignInputEvent::PointerMotion { window: id, time_ms: 10, x: 45, y: 85 }));

        let (ev, _) =
            bridge.handle_event(WaylandEvent::PointerButton { serial: 2, time_ms: 12, button: 0x110, pressed: true });
        assert_eq!(
            ev,
            Some(ForeignInputEvent::PointerButton {
                window: id,
                time_ms: 12,
                button: 0x110,
                x: 45,
                y: 85,
                pressed: true
            })
        );

        let (ev, _) = bridge.handle_event(WaylandEvent::PointerAxis { time_ms: 15, horizontal: false, delta: -120 });
        assert_eq!(
            ev,
            Some(ForeignInputEvent::PointerScroll { window: id, time_ms: 15, horizontal: false, delta: -120 })
        );

        let (ev, _) = bridge.handle_event(WaylandEvent::KeyboardEnter {
            surface_id: ids.surface_id,
            serial: 3,
            keys_xkb: vec![],
        });
        assert_eq!(ev, Some(ForeignInputEvent::FocusGained { window: id }));
        assert!(bridge.window(id).unwrap().binding.as_ref().unwrap().focused);

        let (ev, _) = bridge.handle_event(WaylandEvent::KeyboardModifiers {
            serial: 4,
            mods_depressed: XkbModifiers::MASK_CTRL | XkbModifiers::MASK_SHIFT,
            mods_latched: 0,
            mods_locked: XkbModifiers::MASK_LOCK,
            group: 1,
        });
        let expected_mods = XkbModifiers {
            shift: true,
            caps_lock: true,
            ctrl: true,
            alt: false,
            num_lock: false,
            logo: false,
            group: 1,
        };
        assert_eq!(ev, Some(ForeignInputEvent::ModifiersChanged { window: id, modifiers: expected_mods }));

        // XKB keycode 38 ('a') == evdev 30 + 8.
        let (ev, _) =
            bridge.handle_event(WaylandEvent::KeyboardKey { serial: 5, time_ms: 20, xkb_keycode: 38, pressed: true });
        assert_eq!(
            ev,
            Some(ForeignInputEvent::Key {
                window: id,
                time_ms: 20,
                evdev_keycode: 30,
                xkb_keycode: 38,
                pressed: true,
                modifiers: expected_mods,
            })
        );

        let (ev, cmds) = bridge.handle_event(WaylandEvent::XdgConfigure {
            xdg_surface_id: ids.xdg_surface_id,
            state: ConfigureState {
                serial: 77,
                width: 640,
                height: 720,
                activated: true,
                maximized: true,
                fullscreen: false,
                resizing: false,
            },
        });
        assert_eq!(
            ev,
            Some(ForeignInputEvent::ResizeConfigured {
                window: id,
                width: 640,
                height: 720,
                activated: true,
                maximized: true,
                fullscreen: false,
                resizing: false,
            })
        );
        assert_eq!(cmds, vec![WaylandCommand::AckConfigure { xdg_surface_id: ids.xdg_surface_id, serial: 77 }]);
        assert_eq!(bridge.window(id).unwrap().geometry.width, 640);
        assert_eq!(bridge.window(id).unwrap().geometry.height, 720);

        let (ev, _) = bridge.handle_event(WaylandEvent::XdgToplevelClose { toplevel_id: ids.toplevel_id.unwrap() });
        assert_eq!(ev, Some(ForeignInputEvent::CloseRequested { window: id }));

        let (ev, _) = bridge.handle_event(WaylandEvent::DecorationConfigure {
            decoration_id: ids.decoration_id.unwrap(),
            mode: DecorationMode::ClientSide,
        });
        assert_eq!(ev, Some(ForeignInputEvent::DecorationChanged { window: id, mode: DecorationMode::ClientSide }));
        assert_eq!(bridge.window(id).unwrap().binding.as_ref().unwrap().decoration_mode, DecorationMode::ClientSide);
    }

    #[test]
    fn buffer_validation_rejects_bad_dimensions_and_short_stride() {
        assert_eq!(ShmBuffer::new_zeroed(1, 0, 10, PixelFormat::Xrgb8888, 1), Err(BridgeError::InvalidBuffer));
        assert_eq!(
            ShmBuffer::new_zeroed(1, MAX_BUFFER_DIM + 1, 1, PixelFormat::Xrgb8888, 1),
            Err(BridgeError::InvalidBuffer)
        );
        let bad = ShmBuffer {
            buffer_id: 1,
            width: 10,
            height: 10,
            stride: 8, // too small for 10 * 4 bytes
            format: PixelFormat::Argb8888,
            generation: 1,
            bytes: vec![0; 400],
        };
        assert_eq!(bad.validate(), Err(BridgeError::InvalidBuffer));
    }

    #[test]
    fn hidden_window_stays_hidden_across_switch_and_reattaches_when_shown() {
        let mut bridge = WaylandBridge::new(CompositorKind::PolyDesktop, 1);
        let id = ForeignWindowId::windows(0x55);
        bridge
            .register_window(id, WindowRole::toplevel("bg.exe", "Background"), Rect::new(0, 0, 400, 300), true)
            .unwrap();
        bridge.update_buffer(id, test_buffer(55, 40, 30, 0x77, 2), &[]).unwrap();

        let hide_cmds = bridge.set_visible(id, false).unwrap();
        assert!(!hide_cmds.is_empty());
        assert!(bridge.window(id).unwrap().binding.is_none());

        // Switching desktops while hidden does not create a surface for it.
        let _ = bridge.detach_all();
        let reattach = bridge.reattach_all(CompositorKind::GnomeMutter, 1);
        assert!(!reattach.iter().any(|c| matches!(c, WaylandCommand::CreateXdgToplevel { .. })));
        assert_eq!(bridge.stats().live_windows, 1);
        assert_eq!(bridge.stats().attached_windows, 0);

        // Showing it again re-binds with its preserved pixel buffer.
        let show_cmds = bridge.set_visible(id, true).unwrap();
        assert!(show_cmds.iter().any(|c| matches!(c, WaylandCommand::CreateShmPool { buffer_id: 55, .. })));
        assert_eq!(bridge.stats().attached_windows, 1);
    }

    #[test]
    fn set_title_and_popup_rejection_and_focus_loss() {
        let mut bridge = WaylandBridge::new(CompositorKind::GnomeMutter, 1);
        let win = ForeignWindowId::macos(11);
        let pop = ForeignWindowId::macos(12);
        bridge.register_window(win, WindowRole::toplevel("app", "Old"), Rect::new(0, 0, 500, 400), true).unwrap();
        bridge
            .register_window(
                pop,
                WindowRole::popup(win, Rect::new(0, 0, 10, 10), PopupGravity::BottomRight, false),
                Rect::new(0, 0, 100, 80),
                true,
            )
            .unwrap();

        let title_cmds = bridge.set_title(win, "New").unwrap();
        assert!(title_cmds.iter().any(|c| matches!(c, WaylandCommand::SetTitle { title, .. } if title == "New")));
        assert_eq!(bridge.set_title(pop, "Bad"), Err(BridgeError::InvalidRoleOperation));

        let sid = bridge.window(win).unwrap().binding.as_ref().unwrap().ids.surface_id;
        let _ = bridge.handle_event(WaylandEvent::KeyboardEnter { surface_id: sid, serial: 1, keys_xkb: vec![] });
        let (ev, _) = bridge.handle_event(WaylandEvent::KeyboardLeave { surface_id: sid, serial: 2 });
        assert_eq!(ev, Some(ForeignInputEvent::FocusLost { window: win }));
        assert_eq!(bridge.keyboard_focus(), None);
    }
}
