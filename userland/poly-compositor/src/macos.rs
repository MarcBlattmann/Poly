//! The compositor's end of the macOS Window Server bridge: macOS `NSWindow`
//! surfaces rendered as scene windows alongside Wayland, XWayland, and
//! Windows `win32k` surfaces.
//!
//! [`MacOsSurfaces`] is pure `#![no_std]` logic tested on the host: it turns
//! [`poly_appkit::window_server::ToCompositor`] records into [`Scene`]
//! windows under [`OWNER_TAG`] (disjoint from Wayland clients and Windows'
//! `win32::OWNER_TAG`), copies damaged `BGRA`/`BGRX` rows from shared-memory
//! backing buffers into the scene content (so the scene never reads app
//! memory while composing, ADR 0106), tracks per-window menu bar titles
//! (ADR 0107), and translates [`InternalEvent`]s back into
//! [`FromCompositor`] records for the owning client.
//!
//! [`MacOsLink`] wraps a non-blocking Unix domain socket listener on
//! `$XDG_RUNTIME_DIR/poly-macos-ws` inside the compositor's poll loop.

use crate::os;
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use poly_appkit::window_server::{
    BufferId, DEFAULT_SOCKET_NAME, FromCompositor, MAX_INLINE_DATA, PixelFormat, Stream, SurfaceId, ToCompositor,
    VERSION, WsCursor, WsGlassRegion, WsGlassStyle,
};
use poly_bridge::clipboard::{ClipboardFormat, ClipboardHub};
use poly_bridge::dnd::{DndAction, DndOffer, DndSession, DndSessionState};
use poly_bridge::home::{HomeConfig, World};
use poly_rt::fs;
use poly_rt::net::{UnixListener, UnixStream};
use poly_wayland::compose::{GlassRegion, GlassStyle, NamedCursor, Rect, Scene, WindowId};
use poly_wayland::server::{InternalEvent, Server};

/// The scene owner tag for macOS surfaces: disjoint from Wayland client IDs
/// and Windows' `win32::OWNER_TAG` (`1 << 62`).
pub const OWNER_TAG: u64 = 1 << 61;

/// Identifies one connected macOS client process.
pub type ClientId = u32;

/// Backing pixel buffers supplied to [`MacOsSurfaces::apply`].
pub trait Buffers {
    /// Returns buffer `id`'s readable base pointer and byte length.
    fn pixels(&self, client: ClientId, id: BufferId) -> Option<(*const u8, usize)>;
}

/// Clipboard event received from a connected macOS `NSPasteboard` client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MacClipEvent {
    Set { client: ClientId, format: ClipboardFormat, data: Vec<u8> },
    Clear { client: ClientId },
}

/// Side-effect returned by [`MacOsSurfaces::apply`] for the compositor loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// A new buffer `buffer` was attached for `client`.
    TakeBuffer(ClientId, BufferId),
    /// Buffer `buffer` of `client` is no longer referenced and may be unmapped.
    DropBuffer(ClientId, BufferId),
    /// Send a protocol record back to `client`.
    Send(ClientId, FromCompositor),
    /// Update the pointer cursor shape over `window`.
    Cursor(WindowId, WsCursor),
    /// A macOS client updated the shared pasteboard.
    PasteboardSet { client: ClientId, format: ClipboardFormat, data: Vec<u8> },
    /// A macOS client cleared the shared pasteboard.
    PasteboardClear { client: ClientId },
    /// A macOS client initiated a cross-world drag session.
    DragStart { client: ClientId, surface: SurfaceId, offer: DndOffer },
}

#[derive(Clone, Debug)]
struct Surface {
    window: WindowId,
    buffer: Option<(BufferId, u32, u32, u32, PixelFormat)>,
    geometry: (i32, i32, u32, u32),
    scale: u32,
    visible: bool,
    menu_titles: Vec<String>,
}

/// macOS `NSWindow` surfaces currently registered in the compositor's [`Scene`].
#[derive(Debug, Default)]
pub struct MacOsSurfaces {
    surfaces: BTreeMap<(ClientId, SurfaceId), Surface>,
    window_to_surface: BTreeMap<WindowId, (ClientId, SurfaceId)>,
    focused: Option<(ClientId, SurfaceId)>,
    translucent: core::cell::RefCell<BTreeMap<WindowId, u64>>,
    home: HomeConfig,
}

impl MacOsSurfaces {
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a surface registry using `home` for cross-world file path mapping.
    pub fn with_home(home: HomeConfig) -> Self {
        Self { home, ..Self::default() }
    }

    /// Update the shared [`HomeConfig`] used to translate dragged file URLs.
    pub fn set_home(&mut self, home: HomeConfig) {
        self.home = home;
    }

    /// Borrow the active [`HomeConfig`].
    pub fn home(&self) -> &HomeConfig {
        &self.home
    }

    /// The scene window backing `(client, surface)`, if registered.
    pub fn window(&self, client: ClientId, surface: SurfaceId) -> Option<WindowId> {
        self.surfaces.get(&(client, surface)).map(|s| s.window)
    }

    /// The `(client, surface)` owning scene window `window`, if it is a macOS window.
    pub fn owner_of(&self, window: WindowId) -> Option<(ClientId, SurfaceId)> {
        self.window_to_surface.get(&window).copied()
    }

    /// The current menu bar titles reported for `(client, surface)` (ADR 0107).
    pub fn menu_bar(&self, client: ClientId, surface: SurfaceId) -> Option<&[String]> {
        self.surfaces.get(&(client, surface)).map(|s| s.menu_titles.as_slice())
    }

    /// All scene windows owned by macOS surfaces, with their visibility state.
    pub fn all_windows(&self) -> Vec<(WindowId, bool)> {
        self.surfaces.values().map(|s| (s.window, s.visible)).collect()
    }

    /// Remove every surface belonging to a disconnected client.
    pub fn clear_client(&mut self, client: ClientId, scene: &mut Scene) -> Vec<Action> {
        let mut actions = Vec::new();
        let keys: Vec<(ClientId, SurfaceId)> =
            self.surfaces.range((client, 0)..=(client, SurfaceId::MAX)).map(|(k, _)| *k).collect();
        for key in keys {
            if let Some(s) = self.surfaces.remove(&key) {
                self.window_to_surface.remove(&s.window);
                self.translucent.borrow_mut().remove(&s.window);
                scene.remove_window(s.window);
                if self.focused == Some(key) {
                    self.focused = None;
                }
                if let Some((buf, ..)) = s.buffer {
                    actions.push(Action::DropBuffer(client, buf));
                }
            }
        }
        actions
    }

    /// Apply one decoded [`ToCompositor`] record from `client` into `scene`.
    pub fn apply(
        &mut self,
        client: ClientId,
        scene: &mut Scene,
        record: &ToCompositor,
        buffers: &dyn Buffers,
    ) -> Vec<Action> {
        let mut actions = Vec::new();
        match record {
            ToCompositor::Hello { .. } => {
                let (w, h) = scene.logical_size();
                let (_, _, scale) = scene.output();
                actions.push(Action::Send(
                    client,
                    FromCompositor::Welcome {
                        version: VERSION,
                        width: w.max(0) as u32,
                        height: h.max(0) as u32,
                        scale: scale.ceil().max(1),
                    },
                ));
            }
            ToCompositor::CreateSurface { surface, style_mask, scale, framed } => {
                let key = (client, *surface);
                if let Some(old) = self.surfaces.remove(&key) {
                    self.window_to_surface.remove(&old.window);
                    self.translucent.borrow_mut().remove(&old.window);
                    scene.remove_window(old.window);
                    if let Some((buf, ..)) = old.buffer {
                        actions.push(Action::DropBuffer(client, buf));
                    }
                }
                let tag = OWNER_TAG | (u64::from(client) << 32) | u64::from(*surface);
                let window = scene.add_window(tag, *framed);
                // Titled macOS full-size-content-view windows draw their own
                // integrated titlebar/tab strip with 16pt Tahoe rounded corners
                // (measured on real macOS Chrome 157) and rely on the window
                // server for their drop shadow.
                const MACOS_TITLED_FULLSIZE: u64 = 1 | (1 << 15);
                if !*framed && (*style_mask & MACOS_TITLED_FULLSIZE) == MACOS_TITLED_FULLSIZE {
                    scene.set_own_frame_shadow(window, 16);
                }
                scene.set_hidden(window, true);
                self.surfaces.insert(
                    key,
                    Surface {
                        window,
                        buffer: None,
                        geometry: (0, 0, 0, 0),
                        scale: (*scale).max(1),
                        visible: false,
                        menu_titles: Vec::new(),
                    },
                );
                self.window_to_surface.insert(window, key);
            }
            ToCompositor::SetGeometry { surface, x, y, width, height } => {
                if let Some(s) = self.surfaces.get_mut(&(client, *surface)) {
                    s.geometry = (*x, *y, *width, *height);
                    scene.set_position(s.window, *x, *y);
                }
            }
            ToCompositor::SetTitle { surface, title } => {
                if let Some(s) = self.surfaces.get(&(client, *surface)) {
                    scene.set_title(s.window, title);
                }
            }
            ToCompositor::SetVisible { surface, visible } => {
                if let Some(s) = self.surfaces.get_mut(&(client, *surface)) {
                    s.visible = *visible;
                    scene.set_hidden(s.window, !*visible);
                }
            }
            ToCompositor::AttachBuffer { surface, buffer, width, height, stride, format, shm_len: _ } => {
                const MAX_SURFACE_BYTES: usize = 64 * 1024 * 1024;
                let valid_dims = *width > 0
                    && *height > 0
                    && *width <= 16_384
                    && *height <= 16_384
                    && (*width as usize)
                        .checked_mul(*height as usize)
                        .and_then(|p| p.checked_mul(4))
                        .is_some_and(|b| b <= MAX_SURFACE_BYTES)
                    && (*stride as usize) >= (*width as usize) * 4;
                if !valid_dims {
                    actions.push(Action::DropBuffer(client, *buffer));
                    actions.push(Action::Send(client, FromCompositor::BufferReleased { buffer: *buffer }));
                } else if let Some(s) = self.surfaces.get_mut(&(client, *surface)) {
                    if let Some((old, ..)) = s.buffer.replace((*buffer, *width, *height, *stride, *format)) {
                        actions.push(Action::DropBuffer(client, old));
                        actions.push(Action::Send(client, FromCompositor::BufferReleased { buffer: old }));
                    }
                    let scale = s.scale.max(1);
                    let fresh = scene.window(s.window).is_none_or(|w| {
                        (w.content().width, w.content().height, w.content().scale) != (*width, *height, scale)
                    });
                    scene.resize_content(s.window, *width, *height, scale);
                    scene.set_smooth(s.window, true);
                    if fresh {
                        self.translucent.borrow_mut().insert(s.window, u64::from(*width) * u64::from(*height));
                        scene.set_opaque(s.window, false);
                    }
                    actions.push(Action::TakeBuffer(client, *buffer));
                }
            }
            ToCompositor::CommitDamage { surface, buffer, x, y, width, height } => {
                if let Some(&Surface { window, buffer: Some((cur, bw, bh, stride, format)), .. }) =
                    self.surfaces.get(&(client, *surface))
                    && cur == *buffer
                    && let Some(src) = buffers.pixels(client, cur)
                {
                    blit_damage(
                        scene,
                        window,
                        &self.translucent,
                        src,
                        (bw, bh, stride, format),
                        (*x, *y, *width, *height),
                    );
                }
            }
            ToCompositor::SetCursor { surface, cursor } => {
                if let Some(w) = self.window(client, *surface) {
                    actions.push(Action::Cursor(w, *cursor));
                }
            }
            ToCompositor::SetMenuBar { surface, titles } => {
                if let Some(s) = self.surfaces.get_mut(&(client, *surface)) {
                    s.menu_titles = titles.clone();
                }
            }
            ToCompositor::DestroySurface { surface } => {
                let key = (client, *surface);
                if let Some(s) = self.surfaces.remove(&key) {
                    self.window_to_surface.remove(&s.window);
                    self.translucent.borrow_mut().remove(&s.window);
                    scene.remove_window(s.window);
                    if self.focused == Some(key) {
                        self.focused = None;
                    }
                    if let Some((buf, ..)) = s.buffer {
                        actions.push(Action::DropBuffer(client, buf));
                        actions.push(Action::Send(client, FromCompositor::BufferReleased { buffer: buf }));
                    }
                }
            }
            ToCompositor::SetPasteboard { format, data } => {
                if let Some(fmt) = ClipboardFormat::from_wire_name(format) {
                    actions.push(Action::PasteboardSet { client, format: fmt, data: data.clone() });
                }
            }
            ToCompositor::ClearPasteboard => {
                actions.push(Action::PasteboardClear { client });
            }
            ToCompositor::StartDrag { surface, actions: native_actions, format, data } => {
                if let Some(fmt) = ClipboardFormat::from_wire_name(format)
                    && let Ok(offer) = DndOffer::from_native(World::MacOs, *native_actions, fmt, data, &self.home)
                {
                    actions.push(Action::DragStart { client, surface: *surface, offer });
                }
            }
            ToCompositor::SetGlassRegions { surface, regions } => {
                if let Some(w) = self.window(client, *surface) {
                    let converted: Vec<GlassRegion> = regions.iter().map(ws_to_compose_glass).collect();
                    scene.set_glass_regions(w, converted);
                }
            }
        }
        actions
    }

    /// Notify a macOS `NSDraggingDestination` window that a cross-world drag
    /// entered at `(x, y)` with target `NSDragOperation` mask `allowed_actions`.
    pub fn handle_drag_enter(
        &self,
        window: WindowId,
        session: &mut DndSession,
        x: i32,
        y: i32,
        allowed_actions: u64,
    ) -> Option<(ClientId, FromCompositor)> {
        let (client, surface) = self.owner_of(window)?;
        session.enter_target(World::MacOs, x, y, DndAction::from_macos(allowed_actions));
        let formats = session
            .offer()
            .payload
            .offered_for_world(World::MacOs)
            .into_iter()
            .map(|f| String::from(f.wire_name()))
            .collect();
        Some((client, FromCompositor::DragEnter { surface, x, y, actions: session.target_native_action(), formats }))
    }

    /// Update pointer position and negotiated `NSDragOperation` during a hover.
    pub fn handle_drag_motion(
        &self,
        window: WindowId,
        session: &mut DndSession,
        x: i32,
        y: i32,
        allowed_actions: u64,
        preferred_action: u64,
    ) -> Option<(ClientId, FromCompositor)> {
        let (client, surface) = self.owner_of(window)?;
        session.update_motion(x, y, DndAction::from_macos(allowed_actions), DndAction::from_macos(preferred_action));
        Some((client, FromCompositor::DragMotion { surface, x, y, actions: session.target_native_action() }))
    }

    /// Notify a macOS window that an active drag left its surface.
    pub fn handle_drag_leave(&self, window: WindowId) -> Option<(ClientId, FromCompositor)> {
        let (client, surface) = self.owner_of(window)?;
        Some((client, FromCompositor::DragLeave { surface }))
    }

    /// Complete a cross-world drag onto a macOS window, encoding the payload
    /// in the preferred macOS UTI (`public.file-url` > `public.html` >
    /// `public.png` > `public.tiff` > `public.utf8-plain-text`).
    pub fn handle_drag_drop(&self, window: WindowId, session: &mut DndSession) -> Option<(ClientId, FromCompositor)> {
        let (client, surface) = self.owner_of(window)?;
        match session.drop() {
            DndSessionState::Dropped(action) => {
                let (x, y) = session.position();
                let preferred = [
                    ClipboardFormat::MacFileUrl,
                    ClipboardFormat::MacHtml,
                    ClipboardFormat::MacPng,
                    ClipboardFormat::MacTiff,
                    ClipboardFormat::MacUtf8Text,
                ];
                let offered = session.offer().payload.offered_for_world(World::MacOs);
                let fmt = preferred.into_iter().find(|f| offered.contains(f))?;
                let data = session.request_payload(fmt).ok()?;
                Some((
                    client,
                    FromCompositor::DragDrop {
                        surface,
                        x,
                        y,
                        action: action.to_macos(),
                        format: String::from(fmt.wire_name()),
                        data,
                    },
                ))
            }
            DndSessionState::Cancelled | DndSessionState::Active | DndSessionState::Hovering => {
                Some((client, FromCompositor::DragLeave { surface }))
            }
        }
    }

    /// Translate a compositor [`InternalEvent`] for a macOS scene window into
    /// a `(client, FromCompositor)` record. Returns `None` if the event belongs
    /// to another window source (e.g. Wayland or Windows `win32k`).
    pub fn translate_internal_event(
        &self,
        ev: &InternalEvent,
        at: (i32, i32),
        time_ms: u32,
    ) -> Option<(ClientId, FromCompositor)> {
        let window = internal_window(ev);
        let (client, surface) = self.owner_of(window)?;
        let msg = match *ev {
            InternalEvent::Motion { x, y, .. } => FromCompositor::PointerMotion { surface, x, y, time_ms },
            InternalEvent::Button { x, y, button, pressed, .. } => {
                FromCompositor::PointerButton { surface, x, y, button: button as u16, pressed, time_ms }
            }
            InternalEvent::Axis { horizontal, value, .. } => FromCompositor::Scroll {
                surface,
                horizontal: if horizontal { value } else { 0 },
                vertical: if horizontal { 0 } else { value },
                time_ms,
            },
            InternalEvent::Key { key, pressed, .. } => {
                FromCompositor::Key { surface, evdev_code: key as u16, pressed, time_ms }
            }
            InternalEvent::Leave(_) => FromCompositor::PointerLeave { surface, x: at.0, y: at.1, time_ms },
            InternalEvent::Close(_) => FromCompositor::CloseRequested { surface },
            InternalEvent::Resize { width, height, .. } | InternalEvent::Configure { width, height, .. } => {
                FromCompositor::Resize { surface, width: width.max(0) as u32, height: height.max(0) as u32 }
            }
        };
        Some((client, msg))
    }

    /// Emit focus gained/lost records when the compositor's active window changes.
    pub fn sync_focus(&mut self, active: Option<WindowId>) -> Vec<(ClientId, FromCompositor)> {
        let next = active.and_then(|w| self.owner_of(w));
        if next == self.focused {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some((client, surface)) = self.focused.take()
            && self.surfaces.contains_key(&(client, surface))
        {
            out.push((client, FromCompositor::Focus { surface, focused: false }));
        }
        if let Some((client, surface)) = next {
            self.focused = Some((client, surface));
            out.push((client, FromCompositor::Focus { surface, focused: true }));
        }
        out
    }

    /// Emit resize records for macOS windows resized inside the scene.
    pub fn sync_geometry(&mut self, scene: &Scene) -> Vec<(ClientId, FromCompositor)> {
        let mut out = Vec::new();
        for (&(client, surface), s) in &mut self.surfaces {
            let Some(win) = scene.window(s.window) else { continue };
            let (x, y) = win.position();
            let (cw, ch) = win.content().logical_size();
            let geom = (x, y, cw.max(0) as u32, ch.max(0) as u32);
            if geom != s.geometry {
                let size_changed = geom.2 != s.geometry.2 || geom.3 != s.geometry.3;
                s.geometry = geom;
                if size_changed {
                    out.push((client, FromCompositor::Resize { surface, width: geom.2, height: geom.3 }));
                }
            }
        }
        out
    }
}

fn internal_window(ev: &InternalEvent) -> WindowId {
    match *ev {
        InternalEvent::Motion { window, .. }
        | InternalEvent::Button { window, .. }
        | InternalEvent::Axis { window, .. }
        | InternalEvent::Key { window, .. }
        | InternalEvent::Resize { window, .. }
        | InternalEvent::Configure { window, .. } => window,
        InternalEvent::Leave(window) | InternalEvent::Close(window) => window,
    }
}

fn blit_damage(
    scene: &mut Scene,
    window: WindowId,
    translucent: &core::cell::RefCell<BTreeMap<WindowId, u64>>,
    src: (*const u8, usize),
    (bw, bh, stride, format): (u32, u32, u32, PixelFormat),
    (x, y, width, height): (u32, u32, u32, u32),
) {
    if scene.content_mut(window).is_none_or(|c| c.width != bw || c.height != bh) {
        return;
    }
    let x1 = x.saturating_add(width).min(bw);
    let y1 = y.saturating_add(height).min(bh);
    let (Ok(dx), Ok(dy), Ok(dw), Ok(dh)) =
        (i32::try_from(x), i32::try_from(y), i32::try_from(x1.saturating_sub(x)), i32::try_from(y1.saturating_sub(y)))
    else {
        return;
    };
    let d = Rect::new(dx, dy, dw, dh);
    if d.is_empty() {
        return;
    }
    let opaque = if format == PixelFormat::Bgrx8888 { 0xFF00_0000 } else { 0 };
    let not_opaque = |px: &[u32]| px.iter().filter(|&&p| p < 0xFF00_0000).count() as u64;
    let all_opaque = |px: &[u32]| px.iter().fold(u32::MAX, |a, &p| a & p) >= 0xFF00_0000;
    let counting = translucent.borrow().get(&window).is_some_and(|&c| c > 0);
    let mut gone = 0u64;
    let mut came = 0u64;

    let Some(content) = scene.content_mut(window) else { return };
    let cw = content.width as usize;
    let n = d.width as usize;
    let Some(row_bytes) = n.checked_mul(4) else { return };
    let (ptr, len) = src;
    let mut done = 0i32;

    for row in 0..d.height as usize {
        let Some(at) = (d.y as usize)
            .checked_add(row)
            .and_then(|r| r.checked_mul(stride as usize))
            .and_then(|o| (d.x as usize).checked_mul(4).and_then(|x4| o.checked_add(x4)))
        else {
            break;
        };
        if at.checked_add(row_bytes).is_none_or(|end| end > len) {
            break;
        }
        let Some(start) =
            (d.y as usize).checked_add(row).and_then(|r| r.checked_mul(cw)).and_then(|o| o.checked_add(d.x as usize))
        else {
            break;
        };
        let Some(out) = content.pixels.get_mut(start..start + n) else { break };
        if counting {
            gone += not_opaque(out);
        }
        // SAFETY: `at .. at + row_bytes` is checked inside `len` bytes at `ptr`,
        // which remain mapped for this call; `out` is disjoint scene memory.
        unsafe { core::ptr::copy_nonoverlapping(ptr.add(at), out.as_mut_ptr() as *mut u8, row_bytes) };
        if opaque != 0 {
            for p in out.iter_mut() {
                *p |= opaque;
            }
        } else if !all_opaque(out) {
            came += not_opaque(out);
        }
        done += 1;
    }

    if done > 0 {
        scene.damage_content(window, Rect::new(d.x, d.y, d.width, done));
    }
    if let Some(count) = translucent.borrow_mut().get_mut(&window) {
        *count = count.saturating_sub(gone).saturating_add(came);
        scene.set_opaque(window, *count == 0);
    }
}

fn ws_to_compose_glass(r: &WsGlassRegion) -> GlassRegion {
    let style = match r.style {
        WsGlassStyle::Regular => GlassStyle::Regular,
        WsGlassStyle::Clear => GlassStyle::Clear,
        WsGlassStyle::Titlebar => GlassStyle::Titlebar,
        WsGlassStyle::Popover => GlassStyle::Popover,
        WsGlassStyle::Sidebar => GlassStyle::Sidebar,
        WsGlassStyle::Hud => GlassStyle::Hud,
    };
    GlassRegion {
        rect: Rect::new(r.x, r.y, r.width as i32, r.height as i32),
        corner_radius: r.corner_radius,
        corner_mask: r.corner_mask,
        style,
        tint_rgba: r.tint_rgba,
        blur_radius: r.blur_radius,
        refraction_16ths: r.refraction_16ths,
        specular_rim: r.specular_rim,
        saturation_pct: r.saturation_pct,
        dark: r.dark,
    }
}

fn cursor_named(cursor: WsCursor) -> NamedCursor {
    match cursor {
        WsCursor::Arrow => NamedCursor::Arrow,
        WsCursor::IBeam => NamedCursor::Text,
        WsCursor::PointingHand => NamedCursor::Hand,
        WsCursor::Crosshair => NamedCursor::Crosshair,
        WsCursor::OpenHand | WsCursor::ClosedHand => NamedCursor::Move,
        WsCursor::ResizeLeftRight => NamedCursor::ResizeEW,
        WsCursor::ResizeUpDown => NamedCursor::ResizeNS,
    }
}

/// Shared-memory buffer table for connected macOS clients.
#[derive(Default)]
struct ClientBuffers(BTreeMap<(ClientId, BufferId), Box<dyn poly_wayland::server::ShmMap>>);

impl core::fmt::Debug for ClientBuffers {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ClientBuffers").field("count", &self.0.len()).finish()
    }
}

#[derive(Debug, Default)]
struct StagedBuffers(BTreeMap<(ClientId, BufferId), Vec<u8>>);

impl Buffers for StagedBuffers {
    fn pixels(&self, client: ClientId, id: BufferId) -> Option<(*const u8, usize)> {
        self.0.get(&(client, id)).map(|v| (v.as_ptr(), v.len()))
    }
}

#[derive(Debug)]
struct MacClient {
    stream: UnixStream,
    incoming: Stream<ToCompositor>,
    pending_fds: Vec<poly_wayland::wire::Fd>,
}

impl Drop for MacClient {
    fn drop(&mut self) {
        for fd in self.pending_fds.drain(..) {
            os::close(fd.0);
        }
    }
}

/// Unix-socket listener bridging macOS `AppKit.framework` clients into
/// `poly-compositor`.
#[derive(Debug)]
pub struct MacOsLink {
    path: String,
    listener: UnixListener,
    next_client: ClientId,
    clients: BTreeMap<ClientId, MacClient>,
    surfaces: MacOsSurfaces,
    mappings: ClientBuffers,
    staged: StagedBuffers,
    clip_events: Vec<MacClipEvent>,
    drag_starts: Vec<(ClientId, DndOffer)>,
    drag_owner: Option<ClientId>,
    drag_cancelled: bool,
    read_buf: Vec<u8>,
}

impl MacOsLink {
    /// Bind `$dir/poly-macos-ws`. Returns `None` (and logs) on failure so the
    /// compositor still runs cleanly without macOS support.
    pub fn bind(dir: &str) -> Option<Self> {
        let path = fs::join(dir, DEFAULT_SOCKET_NAME);
        let _ = fs::remove_file(&path);
        match UnixListener::bind(&path) {
            Ok(listener) => {
                println!("poly-compositor: macOS Window Server bridge on {path}");
                Some(Self {
                    path,
                    listener,
                    next_client: 1,
                    clients: BTreeMap::new(),
                    surfaces: MacOsSurfaces::new(),
                    mappings: ClientBuffers::default(),
                    staged: StagedBuffers::default(),
                    clip_events: Vec::new(),
                    drag_starts: Vec::new(),
                    drag_owner: None,
                    drag_cancelled: false,
                    read_buf: vec![0u8; 16 * 1024],
                })
            }
            Err(e) => {
                println!("poly-compositor: no macOS Window Server bridge ({path}: {e})");
                None
            }
        }
    }

    /// The poll descriptors: listener first, then each connected client.
    pub fn poll_fds(&self) -> Vec<os::PollFd> {
        let mut fds = Vec::with_capacity(1 + self.clients.len());
        fds.push(os::PollFd::readable(self.listener.handle() as os::RawFd));
        for c in self.clients.values() {
            fds.push(os::PollFd::readable(c.stream.handle() as os::RawFd));
        }
        fds
    }

    /// Whether at least one macOS client is currently connected.
    pub fn has_clients(&self) -> bool {
        !self.clients.is_empty()
    }

    /// The surfaces managed by this bridge.
    pub fn surfaces(&self) -> &MacOsSurfaces {
        &self.surfaces
    }

    /// Process ready descriptors from [`Self::poll_fds`] and sync with `server`.
    pub fn pump_server(&mut self, fds: &[os::PollFd], server: &mut Server) {
        if fds.first().is_some_and(|p| p.revents & os::POLLIN != 0)
            && let Ok(stream) = self.listener.accept()
        {
            let id = self.next_client;
            self.next_client = self.next_client.wrapping_add(1).max(1);
            self.clients.insert(id, MacClient { stream, incoming: Stream::new(), pending_fds: Vec::new() });
        }

        let client_ids: Vec<ClientId> = self.clients.keys().copied().collect();
        let mut disconnected = Vec::new();
        let before: Vec<WindowId> = self.surfaces.all_windows().into_iter().map(|(w, _)| w).collect();
        let mut outgoing: Vec<(ClientId, FromCompositor)> = Vec::new();
        let mut cursors: Vec<(WindowId, WsCursor)> = Vec::new();

        for (idx, client_id) in client_ids.iter().enumerate() {
            let ready = fds.get(idx + 1).is_some_and(|p| p.revents != 0);
            if !ready {
                continue;
            }
            let Some(client) = self.clients.get_mut(client_id) else { continue };
            let mut recvd_fds = Vec::new();
            match os::recv(client.stream.handle() as os::RawFd, &mut self.read_buf, &mut recvd_fds) {
                Ok(0) => {
                    disconnected.push(*client_id);
                    continue;
                }
                Ok(n) => {
                    client.incoming.push(&self.read_buf[..n]);
                    client.pending_fds.extend(recvd_fds);
                }
                Err(e) if e.kind() == crate::io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    disconnected.push(*client_id);
                    continue;
                }
            }

            while let Some(rec) = client.incoming.next_record() {
                let Ok(rec) = rec else { continue };
                if let ToCompositor::AttachBuffer { buffer, shm_len, .. } = &rec
                    && let Some(fd) = client.pending_fds.first().copied()
                {
                    const MAX_SHM_LEN: usize = 64 << 20;
                    client.pending_fds.remove(0);
                    let len = *shm_len as usize;
                    if len == 0 || len > MAX_SHM_LEN {
                        os::close(fd.0);
                    } else {
                        let mut host = os::UnixHost::default();
                        use poly_wayland::server::Host;
                        // Note: `UnixHost::map_shm` closes `fd.0` on failure, so we must not close it again.
                        if let Some(map) = host.map_shm(fd, len) {
                            self.mappings.0.insert((*client_id, *buffer), map);
                            self.staged.0.insert((*client_id, *buffer), vec![0u8; len]);
                        }
                    }
                }
                if let ToCompositor::CommitDamage { buffer, .. } = &rec
                    && let (Some(map), Some(dst)) =
                        (self.mappings.0.get(&(*client_id, *buffer)), self.staged.0.get_mut(&(*client_id, *buffer)))
                {
                    let _ = map.read(0, dst);
                }
                for act in self.surfaces.apply(*client_id, server.scene_mut(), &rec, &self.staged) {
                    match act {
                        Action::TakeBuffer(_, _) => {}
                        Action::DropBuffer(cid, bid) => {
                            self.mappings.0.remove(&(cid, bid));
                            self.staged.0.remove(&(cid, bid));
                        }
                        Action::Send(cid, msg) => outgoing.push((cid, msg)),
                        Action::Cursor(w, cur) => cursors.push((w, cur)),
                        Action::PasteboardSet { client: cid, format, data } => {
                            self.clip_events.push(MacClipEvent::Set { client: cid, format, data });
                        }
                        Action::PasteboardClear { client: cid } => {
                            self.clip_events.push(MacClipEvent::Clear { client: cid });
                        }
                        Action::DragStart { client: cid, offer, .. } => {
                            self.drag_starts.push((cid, offer));
                        }
                    }
                }
            }
        }

        for cid in disconnected {
            self.clients.remove(&cid);
            self.drag_starts.retain(|(c, _)| *c != cid);
            if self.drag_owner == Some(cid) {
                self.drag_owner = None;
                self.drag_cancelled = true;
            }
            for act in self.surfaces.clear_client(cid, server.scene_mut()) {
                if let Action::DropBuffer(c, b) = act {
                    self.mappings.0.remove(&(c, b));
                    self.staged.0.remove(&(c, b));
                }
            }
            // Also drop any orphan SHM mappings/staging buffers belonging to this client
            // that were never attached to a valid surface.
            self.mappings.0.retain(|&(c, _), _| c != cid);
            self.staged.0.retain(|&(c, _), _| c != cid);
        }

        let after = self.surfaces.all_windows();
        for &(w, visible) in &after {
            if visible && !server.is_internal(w) {
                server.adopt_internal_window(w, "macos", true);
            }
        }
        for w in before {
            if !after.iter().any(|(aw, _)| *aw == w) {
                server.release_internal_window(w);
            }
        }
        for (w, cur) in cursors {
            server.set_internal_cursor(w, Some(cursor_named(cur)));
        }

        outgoing.extend(self.surfaces.sync_focus(server.active_window()));
        self.send_all(outgoing);
    }

    /// Forward an internal event to its owning macOS client if it belongs to one.
    pub fn input(&mut self, ev: &InternalEvent, at: (i32, i32)) -> bool {
        let time_ms = (os::monotonic_ns() / 1_000_000) as u32;
        let Some((cid, msg)) = self.surfaces.translate_internal_event(ev, at, time_ms) else {
            return false;
        };
        self.send_all(vec![(cid, msg)]);
        true
    }

    /// Emit resize records for macOS windows resized by the compositor.
    pub fn sync_geometry(&mut self, scene: &Scene) {
        let msgs = self.surfaces.sync_geometry(scene);
        self.send_all(msgs);
    }

    /// Drain pending `NSPasteboard` updates sent by connected macOS clients.
    pub fn take_clipboard_events(&mut self) -> Vec<MacClipEvent> {
        core::mem::take(&mut self.clip_events)
    }

    /// Whether the macOS client owning the active drag disconnected.
    pub fn take_drag_cancelled(&mut self) -> bool {
        core::mem::take(&mut self.drag_cancelled)
    }

    /// Drain pending cross-world drag sessions started by macOS clients.
    pub fn take_drag_starts(&mut self) -> Vec<DndOffer> {
        let mut out = Vec::with_capacity(self.drag_starts.len());
        for (cid, offer) in core::mem::take(&mut self.drag_starts) {
            self.drag_owner = Some(cid);
            out.push(offer);
        }
        out
    }

    /// Broadcast all macOS-compatible formats from `hub` to connected macOS
    /// clients (skipping `skip_client` to avoid echoing back to the sender).
    pub fn broadcast_clipboard(&mut self, hub: &ClipboardHub, skip_client: Option<ClientId>) {
        let formats = hub.offered_for_world(World::MacOs);
        if formats.is_empty() {
            self.clear_clipboard(skip_client);
            return;
        }
        let targets: Vec<ClientId> = self.clients.keys().copied().filter(|c| Some(*c) != skip_client).collect();
        if targets.is_empty() {
            return;
        }
        let mut msgs = Vec::new();
        for fmt in formats {
            if let Ok(data) = hub.get_format(fmt)
                && data.len() <= MAX_INLINE_DATA
            {
                let name = String::from(fmt.wire_name());
                for &cid in &targets {
                    msgs.push((cid, FromCompositor::PasteboardUpdated { format: name.clone(), data: data.clone() }));
                }
            }
        }
        self.send_all(msgs);
    }

    /// Clear `NSPasteboard` on connected macOS clients (except `skip_client`).
    pub fn clear_clipboard(&mut self, skip_client: Option<ClientId>) {
        let msgs: Vec<(ClientId, FromCompositor)> = self
            .clients
            .keys()
            .copied()
            .filter(|c| Some(*c) != skip_client)
            .map(|cid| (cid, FromCompositor::PasteboardCleared))
            .collect();
        self.send_all(msgs);
    }

    /// Deliver a cross-world drag-enter event to a macOS target window.
    pub fn deliver_drag_enter(
        &mut self,
        window: WindowId,
        session: &mut DndSession,
        x: i32,
        y: i32,
        allowed_actions: u64,
    ) -> bool {
        let Some(msg) = self.surfaces.handle_drag_enter(window, session, x, y, allowed_actions) else {
            return false;
        };
        self.send_all(vec![msg]);
        true
    }

    /// Deliver a cross-world drag-motion event to a macOS target window.
    pub fn deliver_drag_motion(
        &mut self,
        window: WindowId,
        session: &mut DndSession,
        x: i32,
        y: i32,
        allowed_actions: u64,
        preferred_action: u64,
    ) -> bool {
        let Some(msg) = self.surfaces.handle_drag_motion(window, session, x, y, allowed_actions, preferred_action)
        else {
            return false;
        };
        self.send_all(vec![msg]);
        true
    }

    /// Deliver a cross-world drag-leave event to a macOS target window.
    pub fn deliver_drag_leave(&mut self, window: WindowId) -> bool {
        let Some(msg) = self.surfaces.handle_drag_leave(window) else {
            return false;
        };
        self.send_all(vec![msg]);
        true
    }

    /// Deliver a cross-world drag drop payload to a macOS target window.
    pub fn deliver_drag_drop(&mut self, window: WindowId, session: &mut DndSession) -> bool {
        let Some(msg) = self.surfaces.handle_drag_drop(window, session) else {
            return false;
        };
        self.send_all(vec![msg]);
        true
    }

    fn send_all(&mut self, msgs: Vec<(ClientId, FromCompositor)>) {
        use poly_appkit::window_server::Record;
        for (cid, msg) in msgs {
            let Some(client) = self.clients.get_mut(&cid) else { continue };
            let mut bytes = Vec::new();
            msg.encode(&mut bytes);
            if let Err(e) = os::write(client.stream.handle() as os::RawFd, &bytes) {
                eprintln!("poly-compositor: {}: {e}", self.path);
            }
        }
    }
}

impl Drop for MacOsLink {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use alloc::collections::BTreeMap;
    use alloc::string::ToString;
    use poly_appkit::application::{ActivationPolicy, Application};
    use poly_appkit::event::{EVENT_MASK_ANY, EventType, modifier_flags};
    use poly_appkit::geometry::Rect as AppRect;
    use poly_appkit::screen::Screen;
    use poly_appkit::view::ViewTree;
    use poly_appkit::window::{BackingStoreType, Window, WindowId as AppWindowId, WindowStyleMask};
    use poly_appkit::window_server::{
        BackingStore, BridgeNotification, DamageRect, ShmOffer, SourcePixelLayout, Transport, WindowServerBridge,
        evdev_btn, evdev_key,
    };
    use poly_wayland::compose::{MemoryFramebuffer, TITLE_HEIGHT};
    use poly_wayland::seat::InputEvent;
    use poly_wayland::server::{Config, OutputConfig};

    struct TestBuffers(BTreeMap<(ClientId, BufferId), Vec<u8>>);
    impl Buffers for TestBuffers {
        fn pixels(&self, client: ClientId, id: BufferId) -> Option<(*const u8, usize)> {
            self.0.get(&(client, id)).map(|v| (v.as_ptr(), v.len()))
        }
    }

    struct MemTransport {
        to_comp: Vec<u8>,
        to_app: Vec<u8>,
        shm: BTreeMap<BufferId, Vec<u8>>,
    }

    impl MemTransport {
        fn new() -> Self {
            Self { to_comp: Vec::new(), to_app: Vec::new(), shm: BTreeMap::new() }
        }
    }

    impl Transport for MemTransport {
        fn send(&mut self, bytes: &[u8], shm: Option<ShmOffer<'_>>) -> bool {
            self.to_comp.extend_from_slice(bytes);
            if let Some(offer) = shm {
                self.shm.insert(offer.buffer, offer.bytes.to_vec());
            }
            true
        }

        fn recv(&mut self, out: &mut Vec<u8>) -> usize {
            let n = self.to_app.len();
            out.append(&mut self.to_app);
            n
        }
    }

    fn pump_to_compositor(
        cid: ClientId,
        t: &mut MemTransport,
        mac: &mut MacOsSurfaces,
        scene: &mut Scene,
        bufs: &mut TestBuffers,
    ) -> Vec<Action> {
        let mut s = Stream::<ToCompositor>::new();
        s.push(&core::mem::take(&mut t.to_comp));
        let mut actions = Vec::new();
        while let Some(rec) = s.next_record() {
            let rec = rec.unwrap();
            if let ToCompositor::AttachBuffer { buffer, .. } | ToCompositor::CommitDamage { buffer, .. } = &rec
                && let Some(bytes) = t.shm.get(buffer)
            {
                bufs.0.insert((cid, *buffer), bytes.clone());
            }
            let acts = mac.apply(cid, scene, &rec, bufs);
            for a in &acts {
                match a {
                    Action::Send(target, msg) if *target == cid => {
                        use poly_appkit::window_server::Record;
                        msg.encode(&mut t.to_app);
                    }
                    Action::DropBuffer(c, b) => {
                        bufs.0.remove(&(*c, *b));
                    }
                    _ => {}
                }
            }
            actions.extend(acts);
        }
        actions
    }

    #[test]
    fn owner_tags_are_disjoint_from_windows_and_wayland() {
        assert_ne!(OWNER_TAG, crate::win32::OWNER_TAG);
        assert_eq!(OWNER_TAG & crate::win32::OWNER_TAG, 0);
    }

    #[test]
    fn full_nswindow_round_trip_through_compositor_and_input() {
        let host = os::UnixHost::default();
        let output = OutputConfig { width: 800, height: 600, ..OutputConfig::default() };
        let mut server = Server::new(Config { output, ..Config::default() }, Box::new(host));
        let mut mac = MacOsSurfaces::new();
        let mut bufs = TestBuffers(BTreeMap::new());
        let mut transport = MemTransport::new();

        // AppKit side.
        let mut app = Application::new();
        app.set_activation_policy(ActivationPolicy::Regular as i64);
        let mut bridge = WindowServerBridge::new();
        let mut windows = BTreeMap::new();
        let mut views = ViewTree::new();

        bridge.connect(1234, &mut transport);
        pump_to_compositor(1, &mut transport, &mut mac, server.scene_mut(), &mut bufs);
        let notes = bridge.poll_events(&mut app, &mut windows, &mut transport);
        assert_eq!(notes, vec![BridgeNotification::Connected { width: 800, height: 600, scale: 1 }]);

        // Create a titled, closable NSWindow (200x120 content at AppKit origin (100, 200)).
        let screen = Screen {
            frame: AppRect::new(0.0, 0.0, 800.0, 600.0),
            visible_frame: AppRect::new(0.0, 0.0, 800.0, 576.0),
            backing_scale_factor: 1.0,
            ..Screen::main_default()
        };
        let mask = WindowStyleMask::new(WindowStyleMask::TITLED | WindowStyleMask::CLOSABLE);
        let mut win = Window::new(
            AppWindowId(1),
            AppRect::new(100.0, 200.0, 200.0, 120.0),
            mask,
            BackingStoreType::Buffered,
            false,
            screen,
        );
        win.set_title(Some("Cocoa Demo")).unwrap();
        let root_view = views.create_view(AppRect::new(0.0, 0.0, 200.0, 120.0));
        win.content_view_id = Some(root_view.0);
        let surface = bridge.create_window(&win, &mut transport);
        win.make_key_and_order_front(app.activation_policy);
        bridge.set_visible(&win, true, &mut transport);
        bridge.set_menu_bar(win.id, vec!["App".into(), "File".into(), "Edit".into()], &mut transport);
        windows.insert(win.id, win);

        pump_to_compositor(1, &mut transport, &mut mac, server.scene_mut(), &mut bufs);
        let scene_win = mac.window(1, surface).unwrap();
        assert_eq!(mac.menu_bar(1, surface), Some(&["App".to_string(), "File".to_string(), "Edit".to_string()][..]));
        {
            let sw = server.scene().window(scene_win).unwrap();
            assert!(!sw.is_hidden());
            assert!(!sw.is_visible(), "visible only after first committed buffer");
            assert!(sw.is_decorated());
            assert_eq!(sw.title(), "Cocoa Demo");
            assert_eq!(sw.owner() & OWNER_TAG, OWNER_TAG);
            // AppKit content max_y = 200 + 120 = 320 → Poly top_y = 600 - 320 = 280.
            assert_eq!(sw.position(), (100, 280));
        }

        // Paint an opaque blue background via RGBA CGBitmapContext layout, then a red rect.
        let mut cg_src = vec![0u8; 200 * 120 * 4];
        for px in cg_src.chunks_exact_mut(4) {
            px.copy_from_slice(&[0x10, 0x40, 0xE0, 0xFF]); // R, G, B, A
        }
        let mut backing = BackingStore::new(200, 120, SourcePixelLayout::Rgba8888Premul.target_format()).unwrap();
        backing.blit_from(&cg_src, 200 * 4, 200, 120, SourcePixelLayout::Rgba8888Premul, DamageRect::full(200, 120));
        views.get_mut(root_view).unwrap().set_needs_display(true);
        let flushed = bridge.display_if_needed(
            windows.get(&AppWindowId(1)).unwrap(),
            &mut views,
            root_view,
            &backing,
            &mut transport,
        );
        assert_eq!(flushed, Some(DamageRect::full(200, 120)));

        pump_to_compositor(1, &mut transport, &mut mac, server.scene_mut(), &mut bufs);
        assert!(server.scene().window(scene_win).unwrap().is_visible());
        server.adopt_internal_window(scene_win, "macos", true);

        let mut fb = MemoryFramebuffer::new(800, 600);
        server.render(&mut fb);
        assert_eq!(fb.pixel(110, 290), Some(0x10_40_E0));
        // Neutral title bar sits above the content area (ADR 0106).
        assert_ne!(fb.pixel(110, 280 - TITLE_HEIGHT as u32 / 2), Some(0x10_40_E0));

        // Partial damage update: red square at AppKit bottom-left (0, 0, 20, 20) → top-down y = 100..120.
        for y in 100..120u32 {
            for x in 0..20u32 {
                backing.put_pixel(x, y, 0xFFFF_0000);
            }
        }
        views.get_mut(root_view).unwrap().set_needs_display_in_rect(AppRect::new(0.0, 0.0, 20.0, 20.0));
        let partial = bridge.display_if_needed(
            windows.get(&AppWindowId(1)).unwrap(),
            &mut views,
            root_view,
            &backing,
            &mut transport,
        );
        assert_eq!(partial, Some(DamageRect::new(0, 100, 20, 20)));
        pump_to_compositor(1, &mut transport, &mut mac, server.scene_mut(), &mut bufs);
        server.render(&mut fb);
        assert_eq!(fb.pixel(105, 390), Some(0xFF_00_00));
        assert_eq!(fb.pixel(150, 390), Some(0x10_40_E0));

        // Inject real compositor input (focus sync, pointer move, left press/release, key).
        for (cid, msg) in mac.sync_focus(server.active_window()) {
            assert_eq!(cid, 1);
            use poly_appkit::window_server::Record;
            msg.encode(&mut transport.to_app);
        }
        server.handle_input(InputEvent::PointerMotionAbsolute {
            time: 10,
            x: poly_wayland::wire::Fixed::from_int(120),
            y: poly_wayland::wire::Fixed::from_int(300),
        });
        server.handle_input(InputEvent::PointerButton { time: 20, button: u32::from(evdev_btn::LEFT), pressed: true });
        server.handle_input(InputEvent::PointerButton { time: 30, button: u32::from(evdev_btn::LEFT), pressed: false });
        server.handle_input(InputEvent::Key { time: 40, key: u32::from(evdev_key::LEFTSHIFT), pressed: true });
        server.handle_input(InputEvent::Key { time: 50, key: u32::from(evdev_key::A), pressed: true });
        server.handle_input(InputEvent::Key { time: 60, key: u32::from(evdev_key::A), pressed: false });

        for ev in server.take_internal_events() {
            if let Some((cid, msg)) = mac.translate_internal_event(&ev, (20, 20), 100) {
                assert_eq!(cid, 1);
                use poly_appkit::window_server::Record;
                msg.encode(&mut transport.to_app);
            }
        }
        let notes = bridge.poll_events(&mut app, &mut windows, &mut transport);
        assert!(notes.contains(&BridgeNotification::FocusChanged { window: AppWindowId(1), focused: true }));

        let mut received = Vec::new();
        while let Some(ev) = app.next_event_matching_mask(EVENT_MASK_ANY, true) {
            received.push(ev);
        }
        assert!(received.iter().any(|e| e.event_type == EventType::LeftMouseDown && e.location.x == 20.0));
        assert!(received.iter().any(|e| e.event_type == EventType::LeftMouseUp && e.location.y == 100.0));
        assert!(
            received
                .iter()
                .any(|e| e.event_type == EventType::FlagsChanged && e.modifier_flags & modifier_flags::SHIFT != 0)
        );
        assert!(received.iter().any(|e| e.event_type == EventType::KeyDown && e.characters == "A"));
        assert!(received.iter().any(|e| e.event_type == EventType::KeyUp && e.characters == "A"));

        // Close requested from compositor closes NSWindow and removes scene window.
        server.request_close(scene_win);
        for ev in server.take_internal_events() {
            if let Some((cid, msg)) = mac.translate_internal_event(&ev, (0, 0), 200) {
                assert_eq!(cid, 1);
                use poly_appkit::window_server::Record;
                msg.encode(&mut transport.to_app);
            }
        }
        let notes = bridge.poll_events(&mut app, &mut windows, &mut transport);
        assert_eq!(notes, vec![BridgeNotification::Closed { window: AppWindowId(1) }]);
        assert!(!windows.get(&AppWindowId(1)).unwrap().visible);
        let actions = pump_to_compositor(1, &mut transport, &mut mac, server.scene_mut(), &mut bufs);
        assert!(server.scene().window(scene_win).is_none());
        assert!(actions.iter().any(|a| matches!(a, Action::DropBuffer(1, _))));
    }

    #[test]
    fn windows_and_macos_surfaces_coexist_without_cross_routing() {
        let mut scene = Scene::new(800, 600, 1);
        let mut win32 = crate::win32::WindowsSurfaces::new();
        let mut mac = MacOsSurfaces::new();
        let bufs = TestBuffers(BTreeMap::new());
        let win_bufs = crate::win32::Copies::default();

        // Add one Windows surface.
        win32.apply(
            &mut scene,
            &poly_win32k::link::ToCompositor::Create {
                surface: 1,
                kind: poly_win32k::link::SurfaceKind::TopLevel,
                owner: 0,
                framed: true,
            },
            &win_bufs,
        );
        let w_win = win32.window(1).unwrap();

        // Add one macOS surface.
        mac.apply(
            1,
            &mut scene,
            &ToCompositor::CreateSurface { surface: 1, style_mask: 1, scale: 1, framed: true },
            &bufs,
        );
        let w_mac = mac.window(1, 1).unwrap();
        assert_ne!(w_win, w_mac);

        let ev_win = InternalEvent::Close(w_win);
        let ev_mac = InternalEvent::Close(w_mac);
        assert!(mac.translate_internal_event(&ev_win, (0, 0), 1).is_none());
        assert_eq!(
            mac.translate_internal_event(&ev_mac, (0, 0), 1),
            Some((1, FromCompositor::CloseRequested { surface: 1 }))
        );
    }

    #[test]
    fn disconnecting_one_client_leaves_other_clients_windows() {
        let mut scene = Scene::new(800, 600, 1);
        let mut mac = MacOsSurfaces::new();
        let bufs = TestBuffers(BTreeMap::new());

        mac.apply(
            1,
            &mut scene,
            &ToCompositor::CreateSurface { surface: 1, style_mask: 1, scale: 1, framed: true },
            &bufs,
        );
        mac.apply(
            2,
            &mut scene,
            &ToCompositor::CreateSurface { surface: 1, style_mask: 1, scale: 1, framed: true },
            &bufs,
        );
        let w1 = mac.window(1, 1).unwrap();
        let w2 = mac.window(2, 1).unwrap();
        mac.clear_client(1, &mut scene);
        assert!(scene.window(w1).is_none());
        assert!(scene.window(w2).is_some());
    }

    #[test]
    fn pasteboard_and_drag_drop_bridge_across_macos_linux_and_windows() {
        use poly_bridge::clipboard::{decode_cf_hdrop, encode_cf_hdrop};
        use poly_bridge::dnd::{DROPEFFECT_COPY, DROPEFFECT_MOVE, NS_DRAG_OPERATION_COPY, NS_DRAG_OPERATION_MOVE};

        let home = HomeConfig::new("alice");
        let mut scene = Scene::new(800, 600, 1);
        let mut mac = MacOsSurfaces::with_home(home.clone());
        let bufs = TestBuffers(BTreeMap::new());

        mac.apply(
            1,
            &mut scene,
            &ToCompositor::CreateSurface { surface: 7, style_mask: 1, scale: 1, framed: true },
            &bufs,
        );
        let w_mac = mac.window(1, 7).unwrap();

        // Client publishes NSPasteboard UTF-8 text and clears it.
        let acts = mac.apply(
            1,
            &mut scene,
            &ToCompositor::SetPasteboard { format: String::from("public.utf8-plain-text"), data: b"from mac".to_vec() },
            &bufs,
        );
        assert_eq!(
            acts,
            vec![Action::PasteboardSet { client: 1, format: ClipboardFormat::MacUtf8Text, data: b"from mac".to_vec() }]
        );
        let clears = mac.apply(1, &mut scene, &ToCompositor::ClearPasteboard, &bufs);
        assert_eq!(clears, vec![Action::PasteboardClear { client: 1 }]);

        // Client starts a drag of a macOS file URL.
        let drag_acts = mac.apply(
            1,
            &mut scene,
            &ToCompositor::StartDrag {
                surface: 7,
                actions: NS_DRAG_OPERATION_COPY | NS_DRAG_OPERATION_MOVE,
                format: String::from("public.file-url"),
                data: b"file:///Users/alice/Documents/deck.key".to_vec(),
            },
            &bufs,
        );
        let Action::DragStart { client: 1, surface: 7, offer } = &drag_acts[0] else {
            panic!("expected DragStart, got {drag_acts:?}");
        };
        assert_eq!(offer.payload.files.as_deref(), Some(&[String::from("/home/alice/Documents/deck.key")][..]));
        assert_eq!(offer.allowed_actions, DndAction::COPY.union(DndAction::MOVE));

        // Windows CF_HDROP drag dropped onto the macOS window.
        let hdrop =
            encode_cf_hdrop(&[String::from("/home/alice/Pictures/a.png"), String::from("/tmp/b.txt")], &home).unwrap();
        let win_offer = DndOffer::from_native(
            World::Windows,
            u64::from(DROPEFFECT_COPY | DROPEFFECT_MOVE),
            ClipboardFormat::WinHdrop,
            &hdrop,
            &home,
        )
        .unwrap();
        let mut session = DndSession::begin(home.clone(), win_offer);

        let (cid, enter) = mac
            .handle_drag_enter(w_mac, &mut session, 30, 40, NS_DRAG_OPERATION_MOVE | NS_DRAG_OPERATION_COPY)
            .unwrap();
        assert_eq!(cid, 1);
        assert_eq!(
            enter,
            FromCompositor::DragEnter {
                surface: 7,
                x: 30,
                y: 40,
                actions: NS_DRAG_OPERATION_COPY,
                formats: vec![String::from("public.file-url")],
            }
        );

        let (_, motion) = mac
            .handle_drag_motion(w_mac, &mut session, 35, 45, NS_DRAG_OPERATION_MOVE, NS_DRAG_OPERATION_MOVE)
            .unwrap();
        assert_eq!(motion, FromCompositor::DragMotion { surface: 7, x: 35, y: 45, actions: NS_DRAG_OPERATION_MOVE });

        let (_, drop_msg) = mac.handle_drag_drop(w_mac, &mut session).unwrap();
        assert_eq!(
            drop_msg,
            FromCompositor::DragDrop {
                surface: 7,
                x: 35,
                y: 45,
                action: NS_DRAG_OPERATION_MOVE,
                format: String::from("public.file-url"),
                data: b"file:///Users/alice/Pictures/a.png\nfile:///private/tmp/b.txt".to_vec(),
            }
        );

        // Round-trip verification of decoded Windows payload.
        assert_eq!(decode_cf_hdrop(&hdrop, &home).unwrap(), vec!["/home/alice/Pictures/a.png", "/tmp/b.txt"]);

        // Leave event works cleanly.
        assert_eq!(mac.handle_drag_leave(w_mac), Some((1, FromCompositor::DragLeave { surface: 7 })));
        assert!(mac.handle_drag_leave(WindowId(999)).is_none());
    }

    #[test]
    fn client_disconnect_reclamation_stress_zero_leaks() {
        let mut scene = Scene::new(1280, 800, 1);
        let mut mac = MacOsSurfaces::new();

        for cycle in 1..=200u32 {
            let mut bufs = TestBuffers(BTreeMap::new());
            let bid: BufferId = cycle;
            bufs.0.insert((cycle, bid), vec![0x99; 32 * 32 * 4]);
            mac.apply(
                cycle,
                &mut scene,
                &ToCompositor::CreateSurface { surface: 1, style_mask: 1, scale: 1, framed: true },
                &bufs,
            );
            mac.apply(
                cycle,
                &mut scene,
                &ToCompositor::SetGeometry { surface: 1, x: 10, y: 10, width: 32, height: 32 },
                &bufs,
            );
            mac.apply(cycle, &mut scene, &ToCompositor::SetVisible { surface: 1, visible: true }, &bufs);
            mac.apply(
                cycle,
                &mut scene,
                &ToCompositor::AttachBuffer {
                    surface: 1,
                    buffer: bid,
                    width: 32,
                    height: 32,
                    stride: 32 * 4,
                    format: PixelFormat::Bgra8888,
                    shm_len: 32 * 32 * 4,
                },
                &bufs,
            );
            mac.apply(
                cycle,
                &mut scene,
                &ToCompositor::CommitDamage { surface: 1, buffer: bid, x: 0, y: 0, width: 32, height: 32 },
                &bufs,
            );
            assert!(mac.window(cycle, 1).is_some());

            // Simulate abrupt client disconnect: every surface and buffer must be reclaimed.
            let drop_acts = mac.clear_client(cycle, &mut scene);
            assert!(drop_acts.iter().any(|a| matches!(a, Action::DropBuffer(c, b) if *c == cycle && *b == bid)));
            assert!(mac.window(cycle, 1).is_none());
            assert!(mac.all_windows().is_empty());
            assert_eq!(scene.windows().len(), 0);
        }
    }

    #[test]
    fn blit_damage_overflow_inputs_do_not_panic() {
        let mut scene = Scene::new(640, 480, 1);
        let mut mac = MacOsSurfaces::new();
        let mut bufs = TestBuffers(BTreeMap::new());
        bufs.0.insert((1, 1), vec![0xffu8; 4 * 4 * 4]);
        mac.apply(
            1,
            &mut scene,
            &ToCompositor::CreateSurface { surface: 1, style_mask: 1, scale: 1, framed: true },
            &bufs,
        );
        mac.apply(
            1,
            &mut scene,
            &ToCompositor::AttachBuffer {
                surface: 1,
                buffer: 1,
                width: 4,
                height: 4,
                stride: 16,
                format: PixelFormat::Bgra8888,
                shm_len: 64,
            },
            &bufs,
        );
        let win = mac.window(1, 1).unwrap();
        let translucent = core::cell::RefCell::new(BTreeMap::new());
        let src = (bufs.0[&(1, 1)].as_ptr(), bufs.0[&(1, 1)].len());

        blit_damage(
            &mut scene,
            win,
            &translucent,
            src,
            (4, 4, u32::MAX, PixelFormat::Bgra8888),
            (0, 0, u32::MAX, u32::MAX),
        );
        blit_damage(&mut scene, win, &translucent, src, (4, 4, 16, PixelFormat::Bgra8888), (u32::MAX, u32::MAX, 4, 4));
        blit_damage(&mut scene, win, &translucent, src, (4, 4, 16, PixelFormat::Bgra8888), (0, 0, 0, 0));
        blit_damage(&mut scene, win, &translucent, src, (0, 0, 0, PixelFormat::Bgrx8888), (0, 0, 4, 4));
        // Adversarial AttachBuffer with u32::MAX dims must be rejected without RawVec capacity overflow.
        let acts = mac.apply(
            1,
            &mut scene,
            &ToCompositor::AttachBuffer {
                surface: 1,
                buffer: 99,
                width: u32::MAX,
                height: u32::MAX,
                stride: u32::MAX,
                format: PixelFormat::Bgra8888,
                shm_len: u32::MAX,
            },
            &bufs,
        );
        assert!(acts.iter().any(|a| matches!(a, Action::DropBuffer(1, 99))));
        mac.clear_client(1, &mut scene);
    }

    #[test]
    fn set_glass_regions_updates_scene_window() {
        let mut scene = Scene::new(640, 480, 1);
        let mut mac = MacOsSurfaces::new();
        let bufs = TestBuffers(BTreeMap::new());
        mac.apply(
            1,
            &mut scene,
            &ToCompositor::CreateSurface { surface: 1, style_mask: 1 | (1 << 15), scale: 1, framed: false },
            &bufs,
        );
        let win = mac.window(1, 1).unwrap();
        assert_eq!(scene.window(win).unwrap().own_frame_shadow_radius(), 16);
        assert!(scene.window(win).unwrap().glass_regions().is_empty());

        let region = WsGlassRegion::preset(0, 0, 400, 40, WsGlassStyle::Titlebar, 14, false);
        mac.apply(1, &mut scene, &ToCompositor::SetGlassRegions { surface: 1, regions: vec![region] }, &bufs);
        let got = scene.window(win).unwrap().glass_regions();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].rect, Rect::new(0, 0, 400, 40));
        assert_eq!(got[0].style, GlassStyle::Titlebar);
        assert_eq!(got[0].corner_radius, 14);
        assert!(scene.backdrop(win).is_some());
    }
}
