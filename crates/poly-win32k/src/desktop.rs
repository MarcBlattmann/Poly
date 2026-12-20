//! win32k's end of the desktop link (ADR 0128, Decision 3): the surfaces of
//! top-level windows as the compositor knows them.
//!
//! win32k tells [`Desktop`] what happens to its surfaces (created, moved,
//! titled, shown, a new buffer, pixels drawn, destroyed); `Desktop` keeps
//! that state and, while a compositor is connected, turns each change into
//! a [`ToCompositor`] record for the device to hand out. When the
//! compositor (re)connects with `Hello`, `Desktop` answers `Welcome` and
//! replays every surface, so a restarted compositor shows the same
//! windows; while none is connected, windows live on unseen (headless
//! Windows apps in tests). The compositor's records come back through
//! [`Desktop::receive`]: the greeting and buffer releases are handled
//! here, everything else (input, focus, moves, the shell's requests) is
//! returned for win32k.
//!
//! Buffers: a surface has one current buffer; one it replaced stays in use
//! until the compositor reports it released (or disconnects), and then
//! [`Desktop::take_released`] names it, so the kernel can free its memory.

use crate::frame::FrameMetrics;
use crate::link::{
    BufferId, CursorShape, Edges, Error, FromCompositor, LayerId, PixelFormat, Record, Stream, SurfaceId, SurfaceKind,
    ToCompositor, VERSION, WindowState,
};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

/// A surface's current buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferInfo {
    pub id: BufferId,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: PixelFormat,
}

/// One surface as the compositor is told about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Surface {
    pub kind: SurfaceKind,
    pub owner: SurfaceId,
    pub framed: bool,
    /// On the screen: x, y, width, height (logical pixels).
    pub rect: (i32, i32, u32, u32),
    pub title: String,
    pub shown: bool,
    pub buffer: Option<BufferInfo>,
    pub state: WindowState,
    /// The process of the window's app (0: not told).
    pub pid: u32,
    /// The window's own borders around the surface that take input
    /// (`ToCompositor::Margins`): left, top, right, bottom.
    pub margins: [u16; 4],
    /// Pictures shown over the surface's own buffer (ADR 0224).
    pub layers: BTreeMap<LayerId, Layer>,
}

/// Where a layer is: (x, y) of its buffers' first pixel in the surface, and the surface rectangle
/// it is shown in (x, y, width, height).
pub type LayerPlace = (i32, i32, (u32, u32, u32, u32));

/// A layer of a surface as the compositor is told about it (ADR 0224).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layer {
    /// Its buffers: id, width, height, stride.
    pub buffers: Vec<(BufferId, u32, u32, u32)>,
    /// Where it is: (x, y) of its buffers' first pixel in the surface, and the surface rectangle
    /// it is shown in (x, y, width, height). `None` until placed.
    pub place: Option<LayerPlace>,
    /// The buffer it shows (after its first damage).
    pub current: Option<BufferId>,
}

/// The output as the compositor reported it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Output {
    pub width: u32,
    pub height: u32,
    pub scale: u32,
}

/// win32k's end of the link.
#[derive(Debug)]
pub struct Desktop {
    surfaces: BTreeMap<SurfaceId, Surface>,
    next_surface: SurfaceId,
    next_buffer: BufferId,
    connected: bool,
    frame: FrameMetrics,
    output: Option<Output>,
    layout: Option<String>,
    out: Vec<u8>,
    incoming: Stream<FromCompositor>,
    /// Replaced buffers the compositor may still read.
    retired: BTreeSet<BufferId>,
    /// Buffers nobody reads any more, for the kernel to free.
    released: Vec<BufferId>,
    /// Latest Windows-origin clipboard snapshot, replayed on compositor
    /// (re)connect when non-empty.
    clipboard: Option<crate::link::ClipPayload>,
    errors: u32,
}

impl Default for Desktop {
    fn default() -> Self {
        Desktop::new()
    }
}

impl Desktop {
    pub fn new() -> Desktop {
        Desktop {
            surfaces: BTreeMap::new(),
            next_surface: 1,
            next_buffer: 1,
            connected: false,
            frame: FrameMetrics::POLY,
            output: None,
            layout: None,
            out: Vec::new(),
            incoming: Stream::new(),
            retired: BTreeSet::new(),
            released: Vec::new(),
            clipboard: None,
            errors: 0,
        }
    }

    /// Whether a compositor has greeted us.
    pub fn is_connected(&self) -> bool {
        self.connected
    }

    /// Poly's frame (the compositor's numbers once it greeted us).
    pub fn frame(&self) -> FrameMetrics {
        self.frame
    }

    /// The output, once a compositor reported it.
    pub fn output(&self) -> Option<Output> {
        self.output
    }

    /// The keyboard layout the shell's settings name, once known.
    pub fn layout(&self) -> Option<&str> {
        self.layout.as_deref()
    }

    /// Records the compositor sent that were malformed.
    pub fn errors(&self) -> u32 {
        self.errors
    }

    pub fn surface(&self, id: SurfaceId) -> Option<&Surface> {
        self.surfaces.get(&id)
    }

    pub fn surfaces(&self) -> impl Iterator<Item = (SurfaceId, &Surface)> {
        self.surfaces.iter().map(|(&id, s)| (id, s))
    }

    fn send(&mut self, r: ToCompositor) {
        if self.connected {
            r.encode(&mut self.out);
        }
    }

    /// A top-level window got a surface (hidden, empty, untitled).
    pub fn create(&mut self, kind: SurfaceKind, owner: SurfaceId, framed: bool) -> SurfaceId {
        let id = self.next_surface;
        self.next_surface += 1;
        let framed = framed && kind == SurfaceKind::TopLevel;
        let owner = if self.surfaces.contains_key(&owner) { owner } else { 0 };
        self.surfaces.insert(
            id,
            Surface {
                kind,
                owner,
                framed,
                rect: (0, 0, 0, 0),
                title: String::new(),
                shown: false,
                buffer: None,
                state: WindowState::Normal,
                pid: 0,
                margins: [0; 4],
                layers: BTreeMap::new(),
            },
        );
        self.send(ToCompositor::Create { surface: id, kind, owner, framed });
        id
    }

    fn with(&mut self, id: SurfaceId, f: impl FnOnce(&mut Surface) -> Option<ToCompositor>) -> bool {
        let Some(s) = self.surfaces.get_mut(&id) else { return false };
        if let Some(r) = f(s) {
            self.send(r);
        }
        true
    }

    /// The surface's rectangle on the screen changed.
    pub fn set_geometry(&mut self, id: SurfaceId, x: i32, y: i32, width: u32, height: u32) -> bool {
        self.with(id, |s| {
            (s.rect != (x, y, width, height)).then(|| {
                s.rect = (x, y, width, height);
                ToCompositor::Geometry { surface: id, x, y, width, height }
            })
        })
    }

    /// The process whose window the surface is; the compositor uses it to
    /// end the busy pointer of the app it launched (ADR 0167).
    pub fn set_process(&mut self, id: SurfaceId, pid: u32) -> bool {
        self.with(id, |s| {
            (pid != 0 && s.pid != pid).then(|| {
                s.pid = pid;
                ToCompositor::Process { surface: id, pid }
            })
        })
    }

    /// The window's own borders around the surface (left, top, right, bottom) that take input.
    pub fn set_margins(&mut self, id: SurfaceId, margins: [u16; 4]) -> bool {
        self.with(id, |s| {
            (s.margins != margins).then(|| {
                s.margins = margins;
                let [left, top, right, bottom] = margins;
                ToCompositor::Margins { surface: id, left, top, right, bottom }
            })
        })
    }

    pub fn set_title(&mut self, id: SurfaceId, text: &str) -> bool {
        self.with(id, |s| {
            (s.title != text).then(|| {
                s.title = String::from(text);
                ToCompositor::Title { surface: id, text: String::from(text) }
            })
        })
    }

    /// Like [`set_title`](Self::set_title), comparing directly against a UTF-16 slice so unchanged
    /// titles allocate nothing during `Surfaces::sync`.
    pub fn set_title_utf16(&mut self, id: SurfaceId, utf16: &[u16]) -> bool {
        self.with(id, |s| {
            let same = if s.title.is_ascii() && utf16.len() == s.title.len() {
                s.title.as_bytes().iter().zip(utf16).all(|(&b, &u)| u16::from(b) == u)
            } else {
                let mut chars = s.title.chars();
                let mut decoded =
                    char::decode_utf16(utf16.iter().copied()).map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER));
                loop {
                    match (chars.next(), decoded.next()) {
                        (Some(a), Some(b)) if a == b => {}
                        (None, None) => break true,
                        _ => break false,
                    }
                }
            };
            (!same).then(|| {
                let text = String::from_utf16_lossy(utf16);
                s.title = text.clone();
                ToCompositor::Title { surface: id, text }
            })
        })
    }

    pub fn set_visible(&mut self, id: SurfaceId, shown: bool) -> bool {
        self.with(id, |s| {
            (s.shown != shown).then(|| {
                s.shown = shown;
                ToCompositor::Visible { surface: id, shown }
            })
        })
    }

    pub fn set_state(&mut self, id: SurfaceId, state: WindowState) -> bool {
        self.with(id, |s| {
            (s.state != state).then(|| {
                s.state = state;
                ToCompositor::State { surface: id, state }
            })
        })
    }

    /// A new buffer for the surface; the one it replaces is retired until
    /// the compositor releases it. `None` for an unknown surface.
    pub fn attach_buffer(
        &mut self,
        id: SurfaceId,
        width: u32,
        height: u32,
        stride: u32,
        format: PixelFormat,
    ) -> Option<BufferId> {
        if !self.surfaces.contains_key(&id) {
            return None;
        }
        let buffer = self.next_buffer;
        self.next_buffer += 1;
        let info = BufferInfo { id: buffer, width, height, stride, format };
        let old = self.surfaces.get_mut(&id)?.buffer.replace(info);
        if let Some(old) = old {
            self.retire(old.id);
        }
        self.send(ToCompositor::Buffer { surface: id, buffer, width, height, stride, format });
        Some(buffer)
    }

    fn retire(&mut self, buffer: BufferId) {
        if self.connected {
            self.retired.insert(buffer);
        } else {
            self.released.push(buffer);
        }
    }

    /// Pixels of the current buffer changed (clipped to it; nothing is sent
    /// for an empty rectangle or a surface without a buffer).
    pub fn damage(&mut self, id: SurfaceId, x: u32, y: u32, width: u32, height: u32) -> bool {
        self.with(id, |s| {
            let b = s.buffer?;
            let (x, y) = (x.min(b.width), y.min(b.height));
            let width = width.min(b.width - x);
            let height = height.min(b.height - y);
            (width > 0 && height > 0).then_some(ToCompositor::Damage { surface: id, x, y, width, height })
        })
    }

    /// The app asks to be the foreground window.
    pub fn request_activate(&mut self, id: SurfaceId) -> bool {
        self.with(id, |_| Some(ToCompositor::Activate { surface: id }))
    }

    pub fn set_cursor(&mut self, id: SurfaceId, shape: CursorShape) -> bool {
        self.with(id, |_| Some(ToCompositor::Cursor { surface: id, shape }))
    }

    pub fn begin_move(&mut self, id: SurfaceId) -> bool {
        self.with(id, |_| Some(ToCompositor::BeginMove { surface: id }))
    }

    pub fn begin_resize(&mut self, id: SurfaceId, edges: Edges) -> bool {
        self.with(id, |_| Some(ToCompositor::BeginResize { surface: id, edges }))
    }

    /// A new buffer for layer `layer` of the surface (made with the layer if it is new): memory of
    /// the app's that the compositor maps (ADR 0224). `None` for an unknown surface.
    /// Whether `id` is currently a live desktop surface.
    pub fn has_surface(&self, id: SurfaceId) -> bool {
        self.surfaces.contains_key(&id)
    }

    pub fn layer_buffer(
        &mut self,
        id: SurfaceId,
        layer: LayerId,
        width: u32,
        height: u32,
        stride: u32,
    ) -> Option<BufferId> {
        let s = self.surfaces.get_mut(&id)?;
        let buffer = self.next_buffer;
        self.next_buffer += 1;
        s.layers.entry(layer).or_default().buffers.push((buffer, width, height, stride));
        self.send(ToCompositor::LayerBuffer { surface: id, layer, buffer, width, height, stride });
        Some(buffer)
    }

    /// Where the layer is shown: its buffers' first pixel at (`x`, `y`) of the surface, inside the
    /// surface rectangle `clip`. Sent only when it changes.
    pub fn place_layer(&mut self, id: SurfaceId, layer: LayerId, x: i32, y: i32, clip: (u32, u32, u32, u32)) -> bool {
        let Some(l) = self.surfaces.get_mut(&id).and_then(|s| s.layers.get_mut(&layer)) else { return false };
        if l.place != Some((x, y, clip)) {
            l.place = Some((x, y, clip));
            self.send(ToCompositor::LayerPlace { surface: id, layer, x, y, clip });
        }
        true
    }

    /// The layer shows `buffer` now; `(x, y, width, height)` of it changed (clipped to the
    /// buffer; an empty rectangle only switches buffers).
    pub fn damage_layer(&mut self, id: SurfaceId, layer: LayerId, buffer: BufferId, r: (u32, u32, u32, u32)) -> bool {
        let Some(l) = self.surfaces.get_mut(&id).and_then(|s| s.layers.get_mut(&layer)) else { return false };
        let Some(&(_, bw, bh, _)) = l.buffers.iter().find(|b| b.0 == buffer) else { return false };
        l.current = Some(buffer);
        let (x, y) = (r.0.min(bw), r.1.min(bh));
        let (width, height) = (r.2.min(bw - x), r.3.min(bh - y));
        self.send(ToCompositor::LayerDamage { surface: id, layer, buffer, x, y, width, height });
        true
    }

    /// The layer's buffer `buffer` goes.
    pub fn drop_layer_buffer(&mut self, id: SurfaceId, layer: LayerId, buffer: BufferId) -> bool {
        let Some(l) = self.surfaces.get_mut(&id).and_then(|s| s.layers.get_mut(&layer)) else { return false };
        let before = l.buffers.len();
        l.buffers.retain(|b| b.0 != buffer);
        if l.buffers.len() == before {
            return false;
        }
        if l.current == Some(buffer) {
            l.current = None;
        }
        self.send(ToCompositor::LayerDrop { surface: id, layer, buffer });
        true
    }

    /// The layer goes with its buffers.
    pub fn remove_layer(&mut self, id: SurfaceId, layer: LayerId) -> bool {
        let Some(s) = self.surfaces.get_mut(&id) else { return false };
        if s.layers.remove(&layer).is_none() {
            return false;
        }
        self.send(ToCompositor::LayerGone { surface: id, layer });
        true
    }

    /// The surface is gone; its buffers go once the compositor lets go of
    /// them (at once without a compositor). Surfaces it owned lose their
    /// owner.
    pub fn destroy(&mut self, id: SurfaceId) -> bool {
        let Some(s) = self.surfaces.remove(&id) else { return false };
        if let Some(b) = s.buffer {
            self.retire(b.id);
        }
        for other in self.surfaces.values_mut() {
            if other.owner == id {
                other.owner = 0;
            }
        }
        self.send(ToCompositor::Destroy { surface: id });
        true
    }

    /// Ask the compositor for the user's consent (ADR 0222, [`ToCompositor::Consent`]). False
    /// when no compositor is connected: then nobody can answer.
    pub fn ask_consent(&mut self, request: u32, pid: u32, program: &str, path: &str, file: &str) -> bool {
        if !self.connected {
            return false;
        }
        self.send(ToCompositor::Consent {
            request,
            pid,
            program: String::from(program),
            path: String::from(path),
            file: String::from(file),
        });
        true
    }

    /// A Windows program's request to open `path` (a path of Poly's file system) with the
    /// desktop's program for it, or to show it selected in Files (ADR 0223). `false` without a
    /// compositor: nobody could do it.
    pub fn shell(&mut self, show: bool, path: &str) -> bool {
        if !self.connected {
            return false;
        }
        self.send(ToCompositor::Shell { show, path: String::from(path) });
        true
    }

    /// Publish a Windows-origin clipboard update to the compositor (and keep
    /// non-empty data for replay on compositor reconnect).
    pub fn set_clipboard(&mut self, seq: u32, text: Option<Vec<u8>>, dib: Option<Vec<u8>>) {
        if self.connected {
            crate::link::encode_to_compositor_clip(&mut self.out, seq, text.as_deref(), dib.as_deref());
        }
        if text.is_some() || dib.is_some() {
            self.clipboard = Some(crate::link::ClipPayload { seq, text, dib });
        } else {
            self.clipboard = None;
        }
    }

    /// Forget any cached Windows-origin clipboard replay (called when the
    /// desktop/Wayland side becomes the clipboard owner).
    pub fn clear_replayed_clipboard(&mut self) {
        self.clipboard = None;
    }

    /// Whether any bytes wait for the compositor's next `read`.
    pub fn has_output(&self) -> bool {
        !self.out.is_empty()
    }

    /// The bytes to hand to the compositor's next `read`.
    pub fn take_output(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.out)
    }

    /// Buffers nobody reads any more.
    pub fn take_released(&mut self) -> Vec<BufferId> {
        core::mem::take(&mut self.released)
    }

    /// The compositor closed the device: forget the connection (and what
    /// it had not read yet); retired buffers are free.
    pub fn disconnect(&mut self) {
        self.connected = false;
        self.out.clear();
        self.incoming = Stream::new();
        let retired = core::mem::take(&mut self.retired);
        self.released.extend(retired);
    }

    /// Bytes the compositor wrote. Returns what is for win32k: input,
    /// focus, moves, the shell's requests, output and layout changes (also
    /// kept here). A record of a newer link version that this side does not
    /// know is skipped; malformed ones are counted.
    pub fn receive(&mut self, bytes: &[u8]) -> Vec<FromCompositor> {
        self.incoming.push(bytes);
        let mut events = Vec::new();
        while let Some(r) = self.incoming.next_record() {
            match r {
                Ok(FromCompositor::Hello { version: _, width, height, scale, frame }) => {
                    self.output = Some(Output { width, height, scale });
                    self.frame = frame;
                    self.welcome();
                }
                Ok(_) if !self.connected => self.errors += 1,
                Ok(FromCompositor::Released { buffer }) => {
                    if self.retired.remove(&buffer) {
                        self.released.push(buffer);
                    }
                }
                Ok(r) => {
                    match &r {
                        FromCompositor::Output { width, height, scale } => {
                            self.output = Some(Output { width: *width, height: *height, scale: *scale });
                        }
                        FromCompositor::Layout { name } => self.layout = Some(name.clone()),
                        FromCompositor::Configure { surface, x, y, width, height } => {
                            if let Some(s) = self.surfaces.get_mut(surface) {
                                s.rect = (*x, *y, *width, *height);
                            }
                        }
                        _ => {}
                    }
                    events.push(r);
                }
                Err(Error::UnknownKind(_)) => {}
                Err(_) => self.errors += 1,
            }
        }
        events
    }

    /// `Welcome`, then every surface as it is now. Replaced buffers of an
    /// earlier connection are free: the new compositor never saw them.
    fn welcome(&mut self) {
        self.connected = true;
        self.out.clear();
        let retired = core::mem::take(&mut self.retired);
        self.released.extend(retired);
        let mut out = Vec::new();
        ToCompositor::Welcome { version: VERSION }.encode(&mut out);
        for (&id, s) in &self.surfaces {
            let mut put = |r: ToCompositor| r.encode(&mut out);
            put(ToCompositor::Create { surface: id, kind: s.kind, owner: s.owner, framed: s.framed });
            if s.pid != 0 {
                put(ToCompositor::Process { surface: id, pid: s.pid });
            }
            if s.margins != [0; 4] {
                let [left, top, right, bottom] = s.margins;
                put(ToCompositor::Margins { surface: id, left, top, right, bottom });
            }
            let (x, y, width, height) = s.rect;
            put(ToCompositor::Geometry { surface: id, x, y, width, height });
            if !s.title.is_empty() {
                put(ToCompositor::Title { surface: id, text: s.title.clone() });
            }
            if s.state != WindowState::Normal {
                put(ToCompositor::State { surface: id, state: s.state });
            }
            if let Some(b) = s.buffer {
                put(ToCompositor::Buffer {
                    surface: id,
                    buffer: b.id,
                    width: b.width,
                    height: b.height,
                    stride: b.stride,
                    format: b.format,
                });
                if b.width > 0 && b.height > 0 {
                    put(ToCompositor::Damage { surface: id, x: 0, y: 0, width: b.width, height: b.height });
                }
            }
            for (&layer, l) in &s.layers {
                for &(buffer, width, height, stride) in &l.buffers {
                    put(ToCompositor::LayerBuffer { surface: id, layer, buffer, width, height, stride });
                }
                if let Some((x, y, clip)) = l.place {
                    put(ToCompositor::LayerPlace { surface: id, layer, x, y, clip });
                }
                if let Some(&(buffer, width, height, _)) = l.buffers.iter().find(|b| Some(b.0) == l.current) {
                    put(ToCompositor::LayerDamage { surface: id, layer, buffer, x: 0, y: 0, width, height });
                }
            }
            if s.shown {
                put(ToCompositor::Visible { surface: id, shown: true });
            }
        }
        if let Some(clip) = &self.clipboard {
            crate::link::encode_to_compositor_clip(&mut out, clip.seq, clip.text.as_deref(), clip.dib.as_deref());
        }
        self.out = out;
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::link::{Request, encode_all};
    use alloc::vec;

    fn hello() -> Vec<u8> {
        encode_all(&[FromCompositor::Hello {
            version: VERSION,
            width: 1280,
            height: 800,
            scale: 1,
            frame: FrameMetrics::POLY,
        }])
    }

    fn records(bytes: &[u8]) -> Vec<ToCompositor> {
        let mut s = Stream::<ToCompositor>::new();
        s.push(bytes);
        s.map(Result::unwrap).collect()
    }

    #[test]
    fn shell_requests_go_to_a_connected_compositor_and_are_not_replayed() {
        let mut d = Desktop::new();
        assert!(!d.shell(true, "/nt/c/Users/poly/Downloads/a.zip"));
        assert!(d.receive(&hello()).is_empty());
        d.take_output();
        assert!(d.shell(true, "/nt/c/Users/poly/Downloads/a.zip"));
        assert!(d.shell(false, "/nt/c/Users/poly/Downloads/b.pdf"));
        assert_eq!(
            records(&d.take_output()),
            vec![
                ToCompositor::Shell { show: true, path: String::from("/nt/c/Users/poly/Downloads/a.zip") },
                ToCompositor::Shell { show: false, path: String::from("/nt/c/Users/poly/Downloads/b.pdf") },
            ]
        );
        d.disconnect();
        assert!(d.receive(&hello()).is_empty());
        assert_eq!(records(&d.take_output()), vec![ToCompositor::Welcome { version: VERSION }]);
    }

    #[test]
    fn a_window_becomes_a_surface_of_the_compositor() {
        let mut d = Desktop::new();
        assert!(d.receive(&hello()).is_empty());
        assert!(d.is_connected());
        assert_eq!(records(&d.take_output()), vec![ToCompositor::Welcome { version: VERSION }]);

        let s = d.create(SurfaceKind::TopLevel, 0, true);
        d.set_geometry(s, 100, 125, 320, 200);
        d.set_title(s, "Hello");
        let b = d.attach_buffer(s, 320, 200, 1280, PixelFormat::Xrgb8888).unwrap();
        d.damage(s, 0, 0, 320, 200);
        d.set_visible(s, true);
        // Repeating a state sends nothing.
        d.set_visible(s, true);
        d.set_title(s, "Hello");
        // Damage is clipped to the buffer.
        d.damage(s, 300, 190, 100, 100);
        d.damage(s, 400, 0, 10, 10);
        d.destroy(s);
        assert_eq!(
            records(&d.take_output()),
            vec![
                ToCompositor::Create { surface: s, kind: SurfaceKind::TopLevel, owner: 0, framed: true },
                ToCompositor::Geometry { surface: s, x: 100, y: 125, width: 320, height: 200 },
                ToCompositor::Title { surface: s, text: String::from("Hello") },
                ToCompositor::Buffer {
                    surface: s,
                    buffer: b,
                    width: 320,
                    height: 200,
                    stride: 1280,
                    format: PixelFormat::Xrgb8888
                },
                ToCompositor::Damage { surface: s, x: 0, y: 0, width: 320, height: 200 },
                ToCompositor::Visible { surface: s, shown: true },
                ToCompositor::Damage { surface: s, x: 300, y: 190, width: 20, height: 10 },
                ToCompositor::Destroy { surface: s },
            ]
        );
        // The destroyed surface's buffer waits for the compositor.
        assert!(d.take_released().is_empty());
        d.receive(&encode_all(&[FromCompositor::Released { buffer: b }]));
        assert_eq!(d.take_released(), vec![b]);
    }

    #[test]
    fn popups_are_never_framed_and_owners_must_exist() {
        let mut d = Desktop::new();
        let top = d.create(SurfaceKind::TopLevel, 0, true);
        let menu = d.create(SurfaceKind::Popup, top, true);
        let stray = d.create(SurfaceKind::Popup, 99, false);
        assert!(!d.surface(menu).unwrap().framed);
        assert_eq!(d.surface(menu).unwrap().owner, top);
        assert_eq!(d.surface(stray).unwrap().owner, 0);
        d.destroy(top);
        assert_eq!(d.surface(menu).unwrap().owner, 0);
    }

    #[test]
    fn headless_until_a_compositor_greets_then_everything_is_replayed() {
        let mut d = Desktop::new();
        let s = d.create(SurfaceKind::TopLevel, 0, true);
        d.set_geometry(s, 10, 35, 100, 50);
        d.set_title(s, "Headless");
        let b1 = d.attach_buffer(s, 100, 50, 400, PixelFormat::Xrgb8888).unwrap();
        let b2 = d.attach_buffer(s, 100, 50, 400, PixelFormat::Xrgb8888).unwrap();
        d.set_visible(s, true);
        let hidden = d.create(SurfaceKind::Popup, s, false);
        // Nothing goes out without a compositor; a replaced buffer is free at once.
        assert!(d.take_output().is_empty());
        assert_eq!(d.take_released(), vec![b1]);
        // Input before the greeting is an error, not an event.
        assert!(d.receive(&encode_all(&[FromCompositor::Focus { surface: s }])).is_empty());
        assert_eq!(d.errors(), 1);

        d.receive(&hello());
        assert_eq!(
            records(&d.take_output()),
            vec![
                ToCompositor::Welcome { version: VERSION },
                ToCompositor::Create { surface: s, kind: SurfaceKind::TopLevel, owner: 0, framed: true },
                ToCompositor::Geometry { surface: s, x: 10, y: 35, width: 100, height: 50 },
                ToCompositor::Title { surface: s, text: String::from("Headless") },
                ToCompositor::Buffer {
                    surface: s,
                    buffer: b2,
                    width: 100,
                    height: 50,
                    stride: 400,
                    format: PixelFormat::Xrgb8888
                },
                ToCompositor::Damage { surface: s, x: 0, y: 0, width: 100, height: 50 },
                ToCompositor::Visible { surface: s, shown: true },
                ToCompositor::Create { surface: hidden, kind: SurfaceKind::Popup, owner: s, framed: false },
                ToCompositor::Geometry { surface: hidden, x: 0, y: 0, width: 0, height: 0 },
            ]
        );

        // A buffer replaced while connected is retired until released; a
        // compositor that goes away frees it, and a new one is replayed to.
        let b3 = d.attach_buffer(s, 120, 60, 480, PixelFormat::Argb8888).unwrap();
        d.take_output();
        assert!(d.take_released().is_empty());
        d.disconnect();
        assert_eq!(d.take_released(), vec![b2]);
        d.set_title(s, "Renamed");
        assert!(d.take_output().is_empty());
        d.receive(&hello());
        let replay = records(&d.take_output());
        assert!(replay.contains(&ToCompositor::Title { surface: s, text: String::from("Renamed") }));
        assert!(replay.iter().any(|r| matches!(r, ToCompositor::Buffer { buffer, .. } if *buffer == b3)));
    }

    #[test]
    fn the_process_of_a_window_is_told_once_and_replayed() {
        let mut d = Desktop::new();
        d.receive(&hello());
        d.take_output();
        let s = d.create(SurfaceKind::TopLevel, 0, true);
        // Unknown (0) says nothing; a process is told once.
        d.set_process(s, 0);
        d.set_process(s, 31);
        d.set_process(s, 31);
        assert_eq!(
            records(&d.take_output()),
            vec![
                ToCompositor::Create { surface: s, kind: SurfaceKind::TopLevel, owner: 0, framed: true },
                ToCompositor::Process { surface: s, pid: 31 },
            ]
        );
        d.disconnect();
        d.receive(&hello());
        assert!(records(&d.take_output()).contains(&ToCompositor::Process { surface: s, pid: 31 }));
    }

    #[test]
    fn the_compositors_records_reach_win32k() {
        let mut d = Desktop::new();
        let s = d.create(SurfaceKind::TopLevel, 0, true);
        let mut bytes = hello();
        bytes.extend(encode_all(&[
            FromCompositor::Configure { surface: s, x: 0, y: 25, width: 1280, height: 775 },
            FromCompositor::Pointer { surface: s, x: 5, y: -10, time: 1 },
            FromCompositor::Request { surface: s, request: Request::Close },
            FromCompositor::Layout { name: String::from("de") },
            FromCompositor::Output { width: 1920, height: 1080, scale: 2 },
        ]));
        // In two pieces, split inside a record.
        let (a, b) = bytes.split_at(bytes.len() - 7);
        let mut events = d.receive(a);
        events.extend(d.receive(b));
        assert_eq!(events.len(), 5);
        assert_eq!(d.surface(s).unwrap().rect, (0, 25, 1280, 775));
        assert_eq!(d.layout(), Some("de"));
        assert_eq!(d.output(), Some(Output { width: 1920, height: 1080, scale: 2 }));
        assert_eq!(events[2], FromCompositor::Request { surface: s, request: Request::Close });
        assert_eq!(d.frame(), FrameMetrics::POLY);
        assert_eq!(d.errors(), 0);
    }

    #[test]
    fn set_title_utf16_skips_unchanged_and_emits_on_change() {
        let mut d = Desktop::new();
        d.receive(&hello());
        let s = d.create(SurfaceKind::TopLevel, 0, true);
        d.take_output();
        let ascii: Vec<u16> = "Hello World".encode_utf16().collect();
        d.set_title_utf16(s, &ascii);
        assert_eq!(
            records(&d.take_output()),
            vec![ToCompositor::Title { surface: s, text: String::from("Hello World") }]
        );
        // Repeating the same ASCII title emits nothing.
        d.set_title_utf16(s, &ascii);
        assert!(d.take_output().is_empty());
        // Non-ASCII title emits once, then stays silent when repeated.
        let uni: Vec<u16> = "Übersicht — Poly".encode_utf16().collect();
        d.set_title_utf16(s, &uni);
        assert_eq!(
            records(&d.take_output()),
            vec![ToCompositor::Title { surface: s, text: String::from("Übersicht — Poly") }]
        );
        d.set_title_utf16(s, &uni);
        assert!(d.take_output().is_empty());
    }
}
