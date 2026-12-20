//! Shared cross-world clipboard and drag-and-drop bridge between Wayland/Linux,
//! Windows (`win32k` over `/dev/win32k`), and macOS (`AppKit.framework` over
//! `poly-macos-ws`), backed by [`poly_bridge::clipboard::ClipboardHub`] and
//! [`poly_bridge::dnd::DndSession`].
//!
//! - **Supported formats**:
//!   - Linux Wayland: `text/plain;charset=utf-8`, `text/plain`, `UTF8_STRING`,
//!     `text/html`, `image/png`, `image/bmp`, `text/uri-list`.
//!   - Windows (`win32k`): `CF_UNICODETEXT`, `CF_TEXT`, `CF_HTML`, `CF_DIB`,
//!     `CF_DIBV5`, `CF_HDROP`.
//!   - macOS (`NSPasteboard`): `public.utf8-plain-text`, `public.html`,
//!     `public.png`, `public.tiff`, `public.file-url`.
//! - **File path translation**: all file lists (`text/uri-list`, `CF_HDROP`,
//!   `public.file-url`) are canonicalized and re-mapped through
//!   [`poly_bridge::home::HomeConfig`] automatically.
//! - **Loop prevention**: installing/clearing an external selection on `Server`
//!   never emits a `SelectionEvent`, importing bridged data into `win32k` never
//!   marks `Clipboard::bridge_dirty`, and macOS broadcasts skip the originating
//!   client. Any in-flight Wayland pipe read is cancelled when a newer
//!   selection arrives from another world.

use crate::macos::{self, MacClipEvent};
use crate::os::{self, PollFd, RawFd};
use crate::prelude::*;
use crate::win32;
use poly_bridge::clipboard::{ClipboardError, ClipboardFormat, ClipboardHub, ClipboardPayload};
use poly_bridge::dnd::{DndAction, DndOffer, DndSession, DndSessionState};
use poly_bridge::home::{HomeConfig, World};
use poly_wayland::server::{ClientId, ExternalPasteRequest, SelectionEvent, Server};
use poly_wayland::wire::{Fd, ObjectId};
use poly_win32k::dib;
use poly_win32k::link::{ClipPayload, MAX_CLIPBOARD_BYTES};

/// Standard Wayland/X11 MIME types bridged across worlds.
pub const MIME_UTF8: &str = "text/plain;charset=utf-8";
pub const MIME_TEXT_PLAIN: &str = "text/plain";
pub const MIME_UTF8_STRING: &str = "UTF8_STRING";
pub const MIME_HTML: &str = "text/html";
pub const MIME_PNG: &str = "image/png";
pub const MIME_BMP: &str = "image/bmp";
pub const MIME_URI_LIST: &str = "text/uri-list";

/// Standard macOS `NSPasteboard` UTIs bridged across worlds.
pub const UTI_UTF8: &str = "public.utf8-plain-text";
pub const UTI_HTML: &str = "public.html";
pub const UTI_PNG: &str = "public.png";
pub const UTI_TIFF: &str = "public.tiff";
pub const UTI_FILE_URL: &str = "public.file-url";

/// Maximum number of concurrent non-blocking paste writes to Wayland clients.
const MAX_PENDING_WRITES: usize = 16;

/// Image MIME format selected when reading from a Wayland client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageMime {
    Png,
    Bmp,
}

/// All bridgeable slots selected from a Wayland client's offered MIME types.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WaylandOfferSelection {
    pub text: Option<String>,
    pub html: Option<String>,
    pub image: Option<(String, ImageMime)>,
    pub uri_list: Option<String>,
}

/// MIME types offered on Wayland for a Windows clipboard snapshot.
pub fn win_to_wayland_mimes(has_text: bool, has_dib: bool) -> Vec<String> {
    let mut mimes = Vec::new();
    if has_text {
        mimes.push(String::from(MIME_UTF8));
        mimes.push(String::from(MIME_TEXT_PLAIN));
        mimes.push(String::from(MIME_UTF8_STRING));
    }
    if has_dib {
        mimes.push(String::from(MIME_PNG));
        mimes.push(String::from(MIME_BMP));
    }
    mimes
}

/// Wayland MIME types that can currently be served from `hub` (including
/// lazily converted formats such as `CF_UNICODETEXT` → UTF-8, `CF_HTML` →
/// `text/html`, `CF_DIB`/`public.tiff` → `image/png` + `image/bmp`, and
/// `CF_HDROP`/`public.file-url` → `text/uri-list`).
pub fn hub_wayland_mimes(hub: &ClipboardHub) -> Vec<String> {
    let p = hub.payload();
    let mut mimes = Vec::new();
    if p.text.is_some() {
        mimes.push(String::from(MIME_UTF8));
        mimes.push(String::from(MIME_TEXT_PLAIN));
        mimes.push(String::from(MIME_UTF8_STRING));
    }
    if p.html.is_some() {
        mimes.push(String::from(MIME_HTML));
    }
    if p.image.is_some() {
        mimes.push(String::from(MIME_PNG));
        mimes.push(String::from(MIME_BMP));
    }
    if p.files.is_some() {
        mimes.push(String::from(MIME_URI_LIST));
    }
    mimes
}

/// macOS `NSPasteboard` UTIs that can currently be served from `hub`.
pub fn hub_macos_utis(hub: &ClipboardHub) -> Vec<String> {
    hub.offered_for_world(World::MacOs).into_iter().map(|f| String::from(f.wire_name())).collect()
}

/// Pick the preferred text MIME type and/or image MIME type from what a
/// Wayland client offered.
pub fn pick_wayland_mimes(offered: &[String]) -> (Option<String>, Option<(String, ImageMime)>) {
    let sel = pick_wayland_offer(offered);
    (sel.text, sel.image)
}

/// Pick the best text, HTML, image, and URI-list MIME types offered by a
/// Wayland client.
pub fn pick_wayland_offer(offered: &[String]) -> WaylandOfferSelection {
    let has = |want: &str| offered.iter().any(|m| m == want);
    let text = [MIME_UTF8, MIME_UTF8_STRING, MIME_TEXT_PLAIN].into_iter().find(|m| has(m)).map(String::from);
    let html = has(MIME_HTML).then(|| String::from(MIME_HTML));
    let image = if has(MIME_PNG) {
        Some((String::from(MIME_PNG), ImageMime::Png))
    } else if has(MIME_BMP) {
        Some((String::from(MIME_BMP), ImageMime::Bmp))
    } else {
        None
    };
    let uri_list = has(MIME_URI_LIST).then(|| String::from(MIME_URI_LIST));
    WaylandOfferSelection { text, html, image, uri_list }
}

/// Materialize the bytes to send a Wayland client requesting `mime` from
/// bridged Windows clipboard data (`text` UTF-8 and/or `dib` packed `CF_DIB`).
pub fn render_external_paste(mime: &str, text: Option<&[u8]>, dib_bytes: Option<&[u8]>) -> Option<Vec<u8>> {
    match mime {
        MIME_UTF8 | MIME_TEXT_PLAIN | MIME_UTF8_STRING => text.map(|b| b.to_vec()),
        MIME_BMP => dib_bytes.and_then(dib::to_bmp),
        MIME_PNG => dib_bytes.and_then(dib::to_png),
        _ => None,
    }
}

/// Materialize the bytes to send a client requesting `mime` (or wire format
/// name) from the shared [`ClipboardHub`].
pub fn render_hub_paste(hub: &ClipboardHub, mime: &str) -> Option<Vec<u8>> {
    match mime {
        MIME_UTF8 | MIME_TEXT_PLAIN | MIME_UTF8_STRING => hub.get_format(ClipboardFormat::LinuxUtf8Text).ok(),
        MIME_HTML => hub.get_format(ClipboardFormat::LinuxHtml).ok(),
        MIME_PNG => hub.get_format(ClipboardFormat::LinuxPng).ok(),
        MIME_BMP => hub.get_format(ClipboardFormat::WinDib).ok().and_then(|d| dib::to_bmp(&d)),
        MIME_URI_LIST => hub.get_format(ClipboardFormat::LinuxUriList).ok(),
        other => ClipboardFormat::from_wire_name(other).and_then(|f| hub.get_format(f).ok()),
    }
}

/// Convert raw image bytes read from a Wayland client into a packed `CF_DIB`.
pub fn convert_wayland_image(kind: ImageMime, bytes: &[u8]) -> Option<Vec<u8>> {
    match kind {
        ImageMime::Png => dib::from_png(bytes),
        ImageMime::Bmp => dib::from_bmp(bytes),
    }
}

/// Translated payload delivered when a cross-world drag-and-drop finishes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveredDrop {
    pub target_world: World,
    pub action: DndAction,
    pub native_action: u64,
    pub position: (i32, i32),
    pub format: ClipboardFormat,
    pub payload: Vec<u8>,
    pub translated_files: Vec<String>,
}

fn preferred_drop_format(offer: &DndOffer, target_world: World) -> Option<ClipboardFormat> {
    let preferred: &[ClipboardFormat] = match target_world {
        World::Linux => &[
            ClipboardFormat::LinuxUriList,
            ClipboardFormat::LinuxHtml,
            ClipboardFormat::LinuxPng,
            ClipboardFormat::LinuxUtf8Text,
        ],
        World::Windows => &[
            ClipboardFormat::WinHdrop,
            ClipboardFormat::WinHtml,
            ClipboardFormat::WinDib,
            ClipboardFormat::WinUnicodeText,
        ],
        World::MacOs => &[
            ClipboardFormat::MacFileUrl,
            ClipboardFormat::MacHtml,
            ClipboardFormat::MacPng,
            ClipboardFormat::MacTiff,
            ClipboardFormat::MacUtf8Text,
        ],
    };
    let offered = offer.payload.offered_for_world(target_world);
    preferred.iter().copied().find(|f| offered.contains(f))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadKind {
    Text,
    Html,
    Image(ImageMime),
    UriList,
}

#[derive(Debug)]
struct PendingRead {
    fd: RawFd,
    kind: ReadKind,
    buf: Vec<u8>,
    done: bool,
    failed: bool,
}

#[derive(Debug)]
struct PendingWrite {
    fd: RawFd,
    data: Vec<u8>,
    offset: usize,
}

/// Bidirectional cross-world clipboard and drag-and-drop bridge owned by the
/// compositor loop.
#[derive(Debug)]
pub struct ClipboardBridge {
    /// Canonical cross-world clipboard hub (UTF-8/UTF-16, HTML, PNG/DIB/TIFF,
    /// and translated file lists).
    hub: ClipboardHub,
    /// Active external selection ID installed on `poly_wayland::Server` (for
    /// Windows or macOS → Wayland).
    external_id: Option<u64>,
    /// Monotonic sequence counter for outbound clipboard updates to `win32k`.
    out_seq: u32,
    /// Set when a Wayland or Windows update should be broadcast to macOS clients.
    macos_dirty: bool,
    /// Non-blocking pipe reads currently pulling data from the active Wayland
    /// selection owner (empty when idle).
    reads: Vec<PendingRead>,
    /// Non-blocking pipe writes delivering cross-world clipboard data to
    /// Wayland clients that requested a paste.
    writes: Vec<PendingWrite>,
    /// Active cross-world drag-and-drop session, if any.
    drag: Option<DndSession>,
    /// Format explicitly accepted by the current drag target, if any.
    accepted_drag_format: Option<ClipboardFormat>,
}

impl Default for ClipboardBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardBridge {
    /// Create a bridge using the default shared home (`HomeConfig::default()`).
    pub fn new() -> ClipboardBridge {
        Self::with_home(HomeConfig::default())
    }

    /// Create a bridge using `home` for cross-world file path translation.
    pub fn with_home(home: HomeConfig) -> ClipboardBridge {
        ClipboardBridge {
            hub: ClipboardHub::new(home),
            external_id: None,
            out_seq: 0,
            macos_dirty: false,
            reads: Vec::new(),
            writes: Vec::new(),
            drag: None,
            accepted_drag_format: None,
        }
    }

    /// Borrow the underlying [`ClipboardHub`].
    pub fn hub(&self) -> &ClipboardHub {
        &self.hub
    }

    /// Mutably borrow the underlying [`ClipboardHub`].
    pub fn hub_mut(&mut self) -> &mut ClipboardHub {
        &mut self.hub
    }

    /// Borrow the active [`HomeConfig`] used for path translation.
    pub fn home(&self) -> &HomeConfig {
        self.hub.home()
    }

    /// Lazily convert and return the shared clipboard in `format`.
    pub fn get_format(&self, format: ClipboardFormat) -> Result<Vec<u8>, ClipboardError> {
        self.hub.get_format(format)
    }

    /// All formats currently offered across Linux, Windows, and macOS.
    pub fn offered_formats(&self) -> Vec<ClipboardFormat> {
        self.hub.offered_formats()
    }

    /// Wayland MIME types currently offered from the shared clipboard hub.
    pub fn offered_wayland_mimes(&self) -> Vec<String> {
        hub_wayland_mimes(&self.hub)
    }

    /// macOS `NSPasteboard` UTIs currently offered from the shared clipboard hub.
    pub fn offered_macos_utis(&self) -> Vec<String> {
        hub_macos_utis(&self.hub)
    }

    /// Take and clear the flag indicating macOS clients need the latest hub state.
    pub fn take_macos_dirty(&mut self) -> bool {
        core::mem::take(&mut self.macos_dirty)
    }

    fn next_seq(&mut self) -> u32 {
        self.out_seq = self.out_seq.wrapping_add(1).max(1);
        self.out_seq
    }

    /// Close and discard any in-flight reads from an earlier Wayland selection.
    fn cancel_reads(&mut self) {
        for r in self.reads.drain(..) {
            if !r.done {
                os::close(r.fd);
            }
        }
    }

    fn install_external_selection(&mut self, server: &mut Server) {
        let mimes = hub_wayland_mimes(&self.hub);
        if mimes.is_empty() {
            self.external_id = None;
            server.clear_external_selection();
        } else {
            self.external_id = Some(server.set_external_selection(mimes));
        }
    }

    /// Apply one Windows clipboard snapshot from `/dev/win32k` to the shared
    /// [`ClipboardHub`] and Wayland server.
    pub fn apply_win32_payload(&mut self, server: &mut Server, payload: ClipPayload) {
        // Windows took clipboard ownership: cancel any stale Wayland read.
        self.cancel_reads();
        let mut next = ClipboardPayload::default();
        if let Some(text) = payload.text.as_deref() {
            let _ = next.insert_format(ClipboardFormat::LinuxUtf8Text, text, self.hub.home());
        }
        if let Some(dib_bytes) = payload.dib.as_deref() {
            let _ = next.insert_format(ClipboardFormat::WinDib, dib_bytes, self.hub.home());
        }
        if next.is_empty() {
            self.hub.clear();
            self.external_id = None;
            server.clear_external_selection();
        } else {
            self.hub.set_payload(World::Windows, next);
            self.install_external_selection(server);
        }
        self.macos_dirty = true;
    }

    /// Apply an encoded Windows clipboard format (`CF_UNICODETEXT`, `CF_TEXT`,
    /// `CF_HTML`, `CF_DIB`, `CF_DIBV5`, `CF_HDROP`) directly into the shared
    /// [`ClipboardHub`] and expose it to Wayland and macOS.
    pub fn apply_win32_format(
        &mut self,
        server: &mut Server,
        format: ClipboardFormat,
        bytes: &[u8],
    ) -> Result<u64, ClipboardError> {
        self.cancel_reads();
        let generation = self.hub.set_format(World::Windows, format, bytes)?;
        self.install_external_selection(server);
        self.macos_dirty = true;
        Ok(generation)
    }

    /// Apply an encoded Wayland/Linux clipboard format directly into the shared
    /// [`ClipboardHub`] and forward to `win32k` if connected.
    pub fn apply_wayland_format(
        &mut self,
        format: ClipboardFormat,
        bytes: &[u8],
        link: Option<&mut win32::Link>,
    ) -> Result<u64, ClipboardError> {
        self.cancel_reads();
        self.external_id = None;
        let generation = self.hub.set_format(World::Linux, format, bytes)?;
        self.macos_dirty = true;
        if let Some(link) = link {
            let seq = self.next_seq();
            link.send_clipboard_from_hub(seq, &self.hub);
        }
        Ok(generation)
    }

    /// Apply an encoded macOS `NSPasteboard` format (`public.utf8-plain-text`,
    /// `public.html`, `public.png`, `public.tiff`, `public.file-url`) into the
    /// shared [`ClipboardHub`], exposing it to Wayland and Windows.
    pub fn apply_macos_format(
        &mut self,
        server: &mut Server,
        format: ClipboardFormat,
        bytes: &[u8],
        winlink: Option<&mut win32::Link>,
    ) -> Result<u64, ClipboardError> {
        self.cancel_reads();
        let generation = self.hub.set_format(World::MacOs, format, bytes)?;
        self.install_external_selection(server);
        self.macos_dirty = false;
        if let Some(link) = winlink {
            let seq = self.next_seq();
            link.send_clipboard_from_hub(seq, &self.hub);
        }
        Ok(generation)
    }

    /// Clear the shared clipboard on behalf of a macOS client.
    pub fn clear_from_macos(&mut self, server: &mut Server, winlink: Option<&mut win32::Link>) {
        self.cancel_reads();
        self.hub.clear();
        self.external_id = None;
        server.clear_external_selection();
        self.macos_dirty = false;
        if let Some(link) = winlink {
            let seq = self.next_seq();
            link.send_clipboard(seq, None, None);
        }
    }

    /// Drain completed Windows clipboard snapshots from `link` and expose the
    /// latest one as the Wayland selection.
    pub fn sync_from_win32(&mut self, server: &mut Server, link: &mut win32::Link) {
        let mut updates = link.take_clipboard();
        if let Some(latest) = updates.pop() {
            self.apply_win32_payload(server, latest);
        }
    }

    /// Drain macOS `NSPasteboard` updates from `maclink` (applying them to the
    /// hub, Wayland, Windows, and sibling macOS clients), and broadcast any
    /// pending Wayland/Windows updates out to connected macOS clients.
    pub fn sync_from_macos(
        &mut self,
        server: &mut Server,
        maclink: &mut macos::MacOsLink,
        mut winlink: Option<&mut win32::Link>,
    ) {
        let events = maclink.take_clipboard_events();
        for ev in events {
            match ev {
                MacClipEvent::Set { client, format, data } => {
                    if self.apply_macos_format(server, format, &data, winlink.as_deref_mut()).is_ok() {
                        maclink.broadcast_clipboard(&self.hub, Some(client));
                    }
                }
                MacClipEvent::Clear { client } => {
                    self.clear_from_macos(server, winlink.as_deref_mut());
                    maclink.clear_clipboard(Some(client));
                }
            }
        }
        if self.take_macos_dirty() {
            maclink.broadcast_clipboard(&self.hub, None);
        }
    }

    /// Drain Wayland selection changes and external paste requests from
    /// `server`. Must be called before flushing client sockets so queued
    /// `wl_data_source.send` events reach the client on the same loop tick.
    ///
    /// When neither `link` (Windows) nor any macOS client (`has_macos`) is
    /// connected, we avoid issuing an unsolicited `wl_data_source.send` to
    /// Wayland clients so Wayland-only sessions only request clipboard data
    /// when a client actually pastes.
    pub fn sync_from_wayland(&mut self, server: &mut Server, link: Option<&mut win32::Link>, has_macos: bool) {
        // 1. Handle Wayland client paste requests targeting our external selection.
        for req in server.take_external_paste_requests() {
            self.handle_paste_request(req);
        }

        // 2. Handle Wayland client selection changes (only the latest matters).
        let mut events = server.take_selection_events();
        let Some(latest) = events.pop() else { return };
        // A Wayland client took/cleared selection: clear our external mirror.
        self.external_id = None;
        self.cancel_reads();

        match latest {
            SelectionEvent::Cleared => {
                self.hub.clear();
                self.macos_dirty = true;
                if let Some(link) = link {
                    let seq = self.next_seq();
                    link.send_clipboard(seq, None, None);
                }
            }
            SelectionEvent::ClientSelection { client, source, mime_types } => {
                if link.is_some() || has_macos {
                    self.start_wayland_read(server, link, client, source, &mime_types);
                }
            }
        }
    }

    fn handle_paste_request(&mut self, req: ExternalPasteRequest) {
        if Some(req.id) != self.external_id || self.writes.len() >= MAX_PENDING_WRITES {
            os::close(req.fd.0);
            return;
        }
        let Some(data) = render_hub_paste(&self.hub, &req.mime_type) else {
            os::close(req.fd.0);
            return;
        };
        let fd = req.fd.0;
        let _ = os::set_nonblocking(fd, true);
        let mut offset = 0;
        while offset < data.len() {
            match os::write_nonblock(fd, &data[offset..]) {
                Ok(Some(0)) | Err(_) => {
                    os::close(fd);
                    return;
                }
                Ok(Some(n)) => offset += n,
                Ok(None) => {
                    self.writes.push(PendingWrite { fd, data, offset });
                    return;
                }
            }
        }
        os::close(fd);
    }

    fn start_wayland_read(
        &mut self,
        server: &mut Server,
        link: Option<&mut win32::Link>,
        client: ClientId,
        source: ObjectId,
        mime_types: &[String],
    ) {
        let sel = pick_wayland_offer(mime_types);
        if sel.text.is_none() && sel.html.is_none() && sel.image.is_none() && sel.uri_list.is_none() {
            self.hub.clear();
            self.macos_dirty = true;
            if let Some(link) = link {
                let seq = self.next_seq();
                link.send_clipboard(seq, None, None);
            }
            return;
        }
        let mut started = Vec::new();
        if let Some(mime) = sel.text
            && let Some(r) = open_read_pipe(server, client, source, mime, ReadKind::Text)
        {
            started.push(r);
        }
        if let Some(mime) = sel.html
            && let Some(r) = open_read_pipe(server, client, source, mime, ReadKind::Html)
        {
            started.push(r);
        }
        if let Some((mime, img_kind)) = sel.image
            && let Some(r) = open_read_pipe(server, client, source, mime, ReadKind::Image(img_kind))
        {
            started.push(r);
        }
        if let Some(mime) = sel.uri_list
            && let Some(r) = open_read_pipe(server, client, source, mime, ReadKind::UriList)
        {
            started.push(r);
        }
        if started.is_empty() {
            self.hub.clear();
            self.macos_dirty = true;
            if let Some(link) = link {
                let seq = self.next_seq();
                link.send_clipboard(seq, None, None);
            }
        } else {
            self.reads = started;
        }
    }

    /// Pipe descriptors to include in the compositor's `poll` call.
    pub fn poll_fds(&self) -> Vec<PollFd> {
        let mut out = Vec::with_capacity(self.reads.len() + self.writes.len());
        for r in &self.reads {
            out.push(if r.done { PollFd::readable(-1) } else { PollFd::readable(r.fd) });
        }
        for w in &self.writes {
            out.push(PollFd::writable(w.fd));
        }
        out
    }

    /// Advance non-blocking pipe reads and writes after `poll`.
    pub fn polled(&mut self, fds: &[PollFd], link: Option<&mut win32::Link>) {
        let read_count = self.reads.len();
        let mut chunk = [0u8; 8192];
        for (i, r) in self.reads.iter_mut().enumerate() {
            if r.done {
                continue;
            }
            let Some(pfd) = fds.get(i) else { continue };
            if pfd.revents == 0 {
                continue;
            }
            loop {
                match os::read_nonblock(r.fd, &mut chunk) {
                    Ok(Some(0)) => {
                        os::close(r.fd);
                        r.done = true;
                        break;
                    }
                    Ok(Some(n)) => {
                        if r.buf.len().saturating_add(n) > MAX_CLIPBOARD_BYTES {
                            os::close(r.fd);
                            r.buf.clear();
                            r.failed = true;
                            r.done = true;
                            break;
                        }
                        r.buf.extend_from_slice(&chunk[..n]);
                    }
                    Ok(None) => break,
                    Err(_) => {
                        os::close(r.fd);
                        r.buf.clear();
                        r.failed = true;
                        r.done = true;
                        break;
                    }
                }
            }
        }
        if !self.reads.is_empty() && self.reads.iter().all(|r| r.done) {
            let finished = core::mem::take(&mut self.reads);
            let mut next = ClipboardPayload::default();
            for r in finished {
                if r.failed {
                    continue;
                }
                match r.kind {
                    ReadKind::Text => {
                        let _ = next.insert_format(ClipboardFormat::LinuxUtf8Text, &r.buf, self.hub.home());
                    }
                    ReadKind::Html => {
                        let _ = next.insert_format(ClipboardFormat::LinuxHtml, &r.buf, self.hub.home());
                    }
                    ReadKind::Image(ImageMime::Png) => {
                        let _ = next.insert_format(ClipboardFormat::LinuxPng, &r.buf, self.hub.home());
                    }
                    ReadKind::Image(ImageMime::Bmp) => {
                        if let Some(dib_bytes) = convert_wayland_image(ImageMime::Bmp, &r.buf) {
                            let _ = next.insert_format(ClipboardFormat::WinDib, &dib_bytes, self.hub.home());
                        }
                    }
                    ReadKind::UriList => {
                        let _ = next.insert_format(ClipboardFormat::LinuxUriList, &r.buf, self.hub.home());
                    }
                }
            }
            if next.is_empty() {
                self.hub.clear();
            } else {
                self.hub.set_payload(World::Linux, next);
            }
            self.macos_dirty = true;
            if let Some(link) = link {
                let seq = self.next_seq();
                link.send_clipboard_from_hub(seq, &self.hub);
            }
        }

        // Advance pending paste writes to Wayland clients.
        let mut idx = 0;
        let mut poll_i = read_count;
        while idx < self.writes.len() {
            let ready = fds.get(poll_i).is_some_and(|p| p.revents != 0);
            poll_i += 1;
            if !ready {
                idx += 1;
                continue;
            }
            let mut finished = false;
            {
                let w = &mut self.writes[idx];
                while w.offset < w.data.len() {
                    match os::write_nonblock(w.fd, &w.data[w.offset..]) {
                        Ok(Some(0)) | Err(_) => {
                            finished = true;
                            break;
                        }
                        Ok(Some(n)) => w.offset += n,
                        Ok(None) => break,
                    }
                }
                if w.offset >= w.data.len() {
                    finished = true;
                }
            }
            if finished {
                let w = self.writes.remove(idx);
                os::close(w.fd);
            } else {
                idx += 1;
            }
        }
    }

    // -----------------------------------------------------------------------
    // Cross-world drag-and-drop session management (`poly-bridge::dnd`)
    // -----------------------------------------------------------------------

    /// Start a cross-world drag session from a source world's raw payload and
    /// native action bitmask (`wl_data_device_manager.dnd_action`, Win32
    /// `DROPEFFECT_*`, or macOS `NSDragOperation`).
    pub fn begin_drag(
        &mut self,
        source_world: World,
        native_actions: u64,
        format: ClipboardFormat,
        bytes: &[u8],
    ) -> Result<(), ClipboardError> {
        let offer = DndOffer::from_native(source_world, native_actions, format, bytes, self.hub.home())?;
        self.begin_drag_with_offer(offer);
        Ok(())
    }

    /// Start a cross-world drag session from an already-parsed [`DndOffer`].
    pub fn begin_drag_with_offer(&mut self, offer: DndOffer) {
        self.drag = Some(DndSession::begin(self.hub.home().clone(), offer));
        self.accepted_drag_format = None;
    }

    /// Borrow the active drag session, if one is in progress.
    pub fn active_drag(&self) -> Option<&DndSession> {
        self.drag.as_ref()
    }

    /// Mutably borrow the active drag session, if one is in progress.
    pub fn active_drag_mut(&mut self) -> Option<&mut DndSession> {
        self.drag.as_mut()
    }

    /// Notify the active drag session that the pointer entered a target window
    /// of `target_world`, returning the negotiated native action mask.
    pub fn enter_drag_target(
        &mut self,
        target_world: World,
        x: i32,
        y: i32,
        native_target_actions: u64,
    ) -> Option<u64> {
        let session = self.drag.as_mut()?;
        session.enter_target(target_world, x, y, DndAction::from_world_mask(target_world, native_target_actions));
        Some(session.target_native_action())
    }

    /// Update pointer position and allowed/preferred actions during a drag.
    pub fn update_drag_motion(
        &mut self,
        x: i32,
        y: i32,
        native_target_actions: u64,
        native_preferred: u64,
    ) -> Option<u64> {
        let session = self.drag.as_mut()?;
        let world = session.target_world()?;
        session.update_motion(
            x,
            y,
            DndAction::from_world_mask(world, native_target_actions),
            DndAction::from_world_mask(world, native_preferred),
        );
        Some(session.target_native_action())
    }

    /// Record the target's preferred [`ClipboardFormat`] for drop delivery.
    pub fn accept_drag_format(&mut self, format: ClipboardFormat) -> bool {
        let accepted = self.drag.as_mut().is_some_and(|s| s.accept_format(format));
        if accepted {
            self.accepted_drag_format = Some(format);
        }
        accepted
    }

    /// Finalize the active drag session and return the translated drop payload
    /// for the target world, or `None` if cancelled or no compatible action.
    pub fn finish_drag_drop(&mut self) -> Option<DeliveredDrop> {
        let mut session = self.drag.take()?;
        let accepted_fmt = self.accepted_drag_format.take();
        let target_world = session.target_world()?;
        let DndSessionState::Dropped(action) = session.drop() else {
            return None;
        };
        let (format, payload) = match (accepted_fmt, session.take_accepted_payload()) {
            (Some(fmt), Ok(bytes)) => (fmt, bytes),
            _ => {
                let fmt = preferred_drop_format(session.offer(), target_world)?;
                let bytes = session.request_payload(fmt).ok()?;
                (fmt, bytes)
            }
        };
        let translated_files = session.translated_files(target_world).unwrap_or_default();
        Some(DeliveredDrop {
            target_world,
            action,
            native_action: action.to_world_mask(target_world),
            position: session.position(),
            format,
            payload,
            translated_files,
        })
    }

    /// Cancel the active drag session, if any.
    pub fn cancel_drag(&mut self) {
        self.accepted_drag_format = None;
        if let Some(mut session) = self.drag.take() {
            session.cancel();
        }
    }
}

impl Drop for ClipboardBridge {
    fn drop(&mut self) {
        self.cancel_reads();
        for w in self.writes.drain(..) {
            os::close(w.fd);
        }
    }
}

fn open_read_pipe(
    server: &mut Server,
    client: ClientId,
    source: ObjectId,
    mime: String,
    kind: ReadKind,
) -> Option<PendingRead> {
    let (r, w) = os::pipe().ok()?;
    let _ = os::set_nonblocking(r, true);
    if !server.request_client_selection(client, source, mime, Fd(w)) {
        os::close(r);
        return None;
    }
    Some(PendingRead { fd: r, kind, buf: Vec::new(), done: false, failed: false })
}

#[cfg(test)]
mod tests {
    use super::*;
    use poly_bridge::clipboard::{
        decode_cf_dib, decode_cf_hdrop, decode_cf_html, decode_cf_unicodetext, encode_cf_hdrop, encode_cf_html,
        encode_cf_unicodetext, encode_png, encode_tiff,
    };
    use poly_bridge::dnd::{
        DROPEFFECT_COPY, DROPEFFECT_MOVE, NS_DRAG_OPERATION_COPY, NS_DRAG_OPERATION_MOVE, WL_DND_ACTION_COPY,
        WL_DND_ACTION_MOVE,
    };
    use poly_wayland::server::{Config, OutputConfig};
    use poly_win32k::clip::{self, CF_DIB, CF_UNICODETEXT, ClipOp, ClipRes, Clipboard};

    fn test_server() -> Server {
        let output = OutputConfig { width: 800, height: 600, ..OutputConfig::default() };
        Server::new(Config { output, ..Config::default() }, Box::new(os::UnixHost::default()))
    }

    #[test]
    fn mime_negotiation_prefers_utf8_and_png() {
        assert_eq!(win_to_wayland_mimes(true, false), vec!["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"]);
        assert_eq!(win_to_wayland_mimes(false, true), vec!["image/png", "image/bmp"]);
        assert_eq!(
            win_to_wayland_mimes(true, true),
            vec!["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "image/png", "image/bmp"]
        );
        assert!(win_to_wayland_mimes(false, false).is_empty());

        let mimes: Vec<String> = [
            "text/plain",
            "UTF8_STRING",
            "text/plain;charset=utf-8",
            "text/html",
            "image/bmp",
            "image/png",
            "text/uri-list",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let (t, i) = pick_wayland_mimes(&mimes);
        assert_eq!(t.as_deref(), Some(MIME_UTF8));
        assert_eq!(i, Some((String::from(MIME_PNG), ImageMime::Png)));
        let offer = pick_wayland_offer(&mimes);
        assert_eq!(offer.html.as_deref(), Some(MIME_HTML));
        assert_eq!(offer.uri_list.as_deref(), Some(MIME_URI_LIST));

        let fallback: Vec<String> = ["text/plain", "image/bmp"].into_iter().map(String::from).collect();
        let (t, i) = pick_wayland_mimes(&fallback);
        assert_eq!(t.as_deref(), Some(MIME_TEXT_PLAIN));
        assert_eq!(i, Some((String::from(MIME_BMP), ImageMime::Bmp)));

        let unknown: Vec<String> = ["application/x-custom"].into_iter().map(String::from).collect();
        assert_eq!(pick_wayland_mimes(&unknown), (None, None));
    }

    #[test]
    fn paste_rendering_and_image_conversion_round_trip() {
        let px = [0x10u8, 0x20, 0x30, 0xFF, 0x40, 0x50, 0x60, 0xFF];
        let dib = dib::make32(2, 1, &px);
        let text = "Hello 🌍\nWorld".as_bytes();

        for m in [MIME_UTF8, MIME_TEXT_PLAIN, MIME_UTF8_STRING] {
            assert_eq!(render_external_paste(m, Some(text), Some(&dib)).as_deref(), Some(text));
        }
        let bmp = render_external_paste(MIME_BMP, Some(text), Some(&dib)).unwrap();
        let back_from_bmp = convert_wayland_image(ImageMime::Bmp, &bmp).unwrap();
        assert_eq!(back_from_bmp, dib);

        let png = render_external_paste(MIME_PNG, Some(text), Some(&dib)).unwrap();
        let back_from_png = convert_wayland_image(ImageMime::Png, &png).unwrap();
        let (w, h, back_px) = dib::to_bgra(&back_from_png).unwrap();
        assert_eq!((w, h, back_px.as_slice()), (2, 1, &px[..]));

        assert!(render_external_paste("application/octet-stream", Some(text), Some(&dib)).is_none());
    }

    #[test]
    fn win32_to_wayland_and_clear_produce_no_feedback_loop() {
        let mut server = test_server();
        let mut bridge = ClipboardBridge::new();

        let mut win_clip = Clipboard::new();
        let mut notify = false;
        assert_eq!(win_clip.run(1, 1, ClipOp::Open { hwnd: 0x10 }, &mut notify), ClipRes::Ok {});
        win_clip.run(1, 1, ClipOp::Empty {}, &mut notify);
        let dib = dib::make32(1, 1, &[1, 2, 3, 255]);
        win_clip.run(
            1,
            1,
            ClipOp::Set { format: CF_UNICODETEXT, handle: 1, data: Some(clip::from_utf8(b"bridge\ntest")) },
            &mut notify,
        );
        win_clip.run(1, 1, ClipOp::Set { format: CF_DIB, handle: 2, data: Some(dib.clone()) }, &mut notify);
        win_clip.run(1, 1, ClipOp::Close {}, &mut notify);
        assert!(win_clip.take_bridge_dirty());
        let snap = win_clip.export_bridge();

        bridge.apply_win32_payload(
            &mut server,
            ClipPayload { seq: snap.seq, text: snap.text.clone(), dib: snap.dib.clone() },
        );
        assert!(bridge.external_id.is_some());
        assert!(bridge.take_macos_dirty());
        assert!(server.take_selection_events().is_empty(), "installing Windows selection must not echo to Wayland");

        bridge.apply_win32_payload(&mut server, ClipPayload { seq: snap.seq + 1, text: None, dib: None });
        assert!(bridge.external_id.is_none());
        assert!(server.take_selection_events().is_empty(), "clearing Windows selection must not echo to Wayland");
    }

    #[test]
    fn cross_world_clipboard_hub_round_trips_text_html_images_and_files() {
        let home = HomeConfig::new("alice");
        let mut server = test_server();
        let mut bridge = ClipboardBridge::with_home(home.clone());

        // 1. UTF-8/UTF-16 text: Linux -> Windows -> macOS
        bridge.apply_wayland_format(ClipboardFormat::LinuxUtf8Text, "Café 日本語\nLine 2".as_bytes(), None).unwrap();
        let win_txt = bridge.get_format(ClipboardFormat::WinUnicodeText).unwrap();
        assert_eq!(decode_cf_unicodetext(&win_txt).unwrap(), "Café 日本語\nLine 2");
        let mac_txt = render_hub_paste(bridge.hub(), UTI_UTF8).unwrap();
        assert_eq!(core::str::from_utf8(&mac_txt).unwrap(), "Café 日本語\nLine 2");

        // 2. HTML: Windows CF_HTML -> Linux text/html -> macOS public.html
        let cf_html = encode_cf_html("<p>Cross-world <b>Poly</b></p>");
        bridge.apply_win32_format(&mut server, ClipboardFormat::WinHtml, &cf_html).unwrap();
        assert!(bridge.offered_wayland_mimes().contains(&String::from(MIME_HTML)));
        assert!(bridge.offered_macos_utis().contains(&String::from(UTI_HTML)));
        let linux_html = render_hub_paste(bridge.hub(), MIME_HTML).unwrap();
        assert_eq!(core::str::from_utf8(&linux_html).unwrap(), "<p>Cross-world <b>Poly</b></p>");
        let mac_html = bridge.get_format(ClipboardFormat::MacHtml).unwrap();
        assert_eq!(
            decode_cf_html(&bridge.get_format(ClipboardFormat::WinHtml).unwrap()).unwrap(),
            "<p>Cross-world <b>Poly</b></p>"
        );
        assert_eq!(core::str::from_utf8(&mac_html).unwrap(), "<p>Cross-world <b>Poly</b></p>");

        // 3. Images: macOS TIFF -> Linux PNG/BMP -> Windows CF_DIB
        let img =
            poly_bridge::clipboard::ImageRgba::new(2, 1, vec![0xE0, 0x20, 0x40, 0xFF, 0x10, 0xA0, 0xC0, 0xFF]).unwrap();
        let tiff = encode_tiff(&img).unwrap();
        bridge.apply_macos_format(&mut server, ClipboardFormat::MacTiff, &tiff, None).unwrap();
        let png = render_hub_paste(bridge.hub(), MIME_PNG).unwrap();
        assert_eq!(png, encode_png(&img).unwrap());
        let bmp = render_hub_paste(bridge.hub(), MIME_BMP).unwrap();
        assert!(bmp.starts_with(b"BM"));
        let dib_bytes = bridge.get_format(ClipboardFormat::WinDib).unwrap();
        assert_eq!(decode_cf_dib(&dib_bytes).unwrap(), img);

        // 4. File lists with HomeConfig path translation: CF_HDROP -> text/uri-list -> public.file-url
        let canonical = vec![String::from("/home/alice/Documents/notes 1.txt"), String::from("/tmp/out.bin")];
        let hdrop = encode_cf_hdrop(&canonical, &home).unwrap();
        bridge.apply_win32_format(&mut server, ClipboardFormat::WinHdrop, &hdrop).unwrap();
        let wl_uris = String::from_utf8(render_hub_paste(bridge.hub(), MIME_URI_LIST).unwrap()).unwrap();
        assert_eq!(wl_uris, "file:///home/alice/Documents/notes%201.txt\r\nfile:///tmp/out.bin\r\n");
        let mac_urls = String::from_utf8(render_hub_paste(bridge.hub(), UTI_FILE_URL).unwrap()).unwrap();
        assert_eq!(mac_urls, "file:///Users/alice/Documents/notes%201.txt\nfile:///private/tmp/out.bin");

        // Round-trip back from macOS public.file-url -> Windows CF_HDROP
        bridge.apply_macos_format(&mut server, ClipboardFormat::MacFileUrl, mac_urls.as_bytes(), None).unwrap();
        let hdrop_back = bridge.get_format(ClipboardFormat::WinHdrop).unwrap();
        assert_eq!(decode_cf_hdrop(&hdrop_back, &home).unwrap(), canonical);
    }

    #[test]
    fn cross_world_drag_and_drop_translates_files_text_and_actions() {
        let home = HomeConfig::new("alice");
        let mut bridge = ClipboardBridge::with_home(home.clone());

        // Linux text/uri-list -> Windows CF_HDROP
        let uri_list = b"file:///home/alice/Downloads/archive.zip\r\nfile:///tmp/readme.md\r\n";
        bridge
            .begin_drag(
                World::Linux,
                u64::from(WL_DND_ACTION_COPY | WL_DND_ACTION_MOVE),
                ClipboardFormat::LinuxUriList,
                uri_list,
            )
            .unwrap();
        let negotiated = bridge.enter_drag_target(World::Windows, 40, 50, u64::from(DROPEFFECT_MOVE));
        assert_eq!(negotiated, Some(u64::from(DROPEFFECT_MOVE)));
        assert!(bridge.accept_drag_format(ClipboardFormat::WinHdrop));
        let dropped = bridge.finish_drag_drop().unwrap();
        assert_eq!(dropped.target_world, World::Windows);
        assert_eq!(dropped.action, DndAction::MOVE);
        assert_eq!(dropped.native_action, u64::from(DROPEFFECT_MOVE));
        assert_eq!(dropped.format, ClipboardFormat::WinHdrop);
        assert_eq!(dropped.translated_files, vec![r"C:\Users\alice\Downloads\archive.zip", r"Z:\tmp\readme.md"]);
        assert_eq!(
            decode_cf_hdrop(&dropped.payload, &home).unwrap(),
            vec!["/home/alice/Downloads/archive.zip", "/tmp/readme.md"]
        );

        // Windows CF_UNICODETEXT -> macOS public.utf8-plain-text
        let win_text = encode_cf_unicodetext("dragged\r\nfrom win32");
        bridge
            .begin_drag(World::Windows, u64::from(DROPEFFECT_COPY), ClipboardFormat::WinUnicodeText, &win_text)
            .unwrap();
        let mac_action =
            bridge.enter_drag_target(World::MacOs, 12, 34, NS_DRAG_OPERATION_COPY | NS_DRAG_OPERATION_MOVE);
        assert_eq!(mac_action, Some(NS_DRAG_OPERATION_COPY));
        let mac_drop = bridge.finish_drag_drop().unwrap();
        assert_eq!(mac_drop.format, ClipboardFormat::MacUtf8Text);
        assert_eq!(core::str::from_utf8(&mac_drop.payload).unwrap(), "dragged\nfrom win32");
    }
}
