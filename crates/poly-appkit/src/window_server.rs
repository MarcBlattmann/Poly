//! Clean-room, `#![no_std]` macOS Window Server bridge connecting `AppKit`
//! (`NSWindow` / `NSView` / `NSApplication`) to Poly's native compositor.
//!
//! Mirrors the design of `poly-win32k::link` (little-endian `kind: u16`,
//! `length: u16` framing, forward-compatible unknown-record skipping,
//! shared-memory buffers with explicit damage rectangles) while staying
//! transport-agnostic so both the Mach-O `AppKit.framework` shim and host
//! unit tests drive the exact same code.
//!
//! Architecture notes:
//! - Per ADR 0106, Poly draws one neutral server-side frame for every app.
//!   Titled macOS windows request `framed: true` and submit content-area
//!   pixels; borderless windows request `framed: false`.
//! - Per ADR 0107, macOS menu bar titles are sent per window via
//!   [`ToCompositor::SetMenuBar`] so the compositor can render them as a
//!   strip under Poly's neutral title bar (no global menu bar).
//! - AppKit uses bottom-left screen/window coordinates in points; Poly's
//!   compositor uses top-left output/surface coordinates in logical pixels.
//!   Conversion helpers live in this module.

use crate::application::{ActivationPolicy, Application};
use crate::carbon::key_code as mac_key;
use crate::event::{Event, EventType, modifier_flags};
use crate::geometry::{Point, Rect, Size};
use crate::view::{ViewId, ViewTree};
use crate::window::{Window, WindowId, WindowStyleMask};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Protocol version exchanged in [`ToCompositor::Hello`] /
/// [`FromCompositor::Welcome`].
pub const VERSION: u32 = 1;

/// Default Unix socket file name inside `$XDG_RUNTIME_DIR` (or
/// `$POLY_MACOS_WS`).
pub const DEFAULT_SOCKET_NAME: &str = "poly-macos-ws";

/// Maximum serialized record size in bytes (16-bit length header).
pub const MAX_RECORD: usize = u16::MAX as usize;

/// Maximum UTF-8 byte length of a single string field.
pub const MAX_TEXT: usize = 4096;

/// Maximum number of top-level menu titles carried by one `SetMenuBar` record.
pub const MAX_MENU_TITLES: usize = 64;

/// Maximum number of Liquid Glass backdrop regions carried by one `SetGlassRegions` record.
pub const MAX_GLASS_REGIONS: usize = 32;

/// Maximum inline byte payload carried by a single pasteboard or drag record
/// (stays under the 16-bit [`MAX_RECORD`] framing ceiling).
pub const MAX_INLINE_DATA: usize = 60_000;

/// Maximum number of format UTI names carried by one `DragEnter` record.
pub const MAX_DRAG_FORMATS: usize = 32;

/// Maximum pixel dimension accepted by a surface buffer.
pub const MAX_BUFFER_DIM: u32 = 16_384;

/// Client-assigned surface identifier (never 0).
pub type SurfaceId = u32;

/// Client-assigned backing buffer identifier (never 0).
pub type BufferId = u32;

/// Pixel layout of a committed compositor backing buffer: 32-bit top-down
/// `B, G, R, A/x` bytes in memory (little-endian `0xAARRGGBB` / `0xFFRRGGBB`),
/// matching Poly's compositor and `poly-win32k::link::PixelFormat`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// Alpha byte ignored; surface is opaque.
    Bgrx8888,
    /// Premultiplied alpha.
    Bgra8888,
}

impl PixelFormat {
    #[inline]
    pub const fn bytes_per_pixel(self) -> usize {
        4
    }

    #[inline]
    pub const fn is_opaque(self) -> bool {
        matches!(self, Self::Bgrx8888)
    }

    fn to_wire(self) -> u8 {
        match self {
            Self::Bgrx8888 => 1,
            Self::Bgra8888 => 2,
        }
    }

    fn from_wire(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Bgrx8888),
            2 => Ok(Self::Bgra8888),
            _ => Err(WireError::BadValue),
        }
    }
}

/// Source pixel layout for `CGBitmapContext` or `IOSurface` backing stores
/// converted into [`BackingStore`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourcePixelLayout {
    /// `B, G, R, A` premultiplied (`kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little`,
    /// standard `IOSurface` `'BGRA'`).
    Bgra8888Premul,
    /// `B, G, R, x` opaque (`kCGImageAlphaNoneSkipFirst | kCGBitmapByteOrder32Little`).
    Bgra8888Opaque,
    /// `R, G, B, A` premultiplied (`kCGImageAlphaPremultipliedLast`).
    Rgba8888Premul,
    /// `R, G, B, x` opaque (`kCGImageAlphaNoneSkipLast`).
    Rgba8888Opaque,
    /// `A, R, G, B` premultiplied (`kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Big`).
    Argb8888Premul,
    /// `x, R, G, B` opaque (`kCGImageAlphaNoneSkipFirst | kCGBitmapByteOrder32Big`).
    Argb8888Opaque,
}

impl SourcePixelLayout {
    /// Target compositor [`PixelFormat`] preserving opacity semantics.
    pub const fn target_format(self) -> PixelFormat {
        match self {
            Self::Bgra8888Premul | Self::Rgba8888Premul | Self::Argb8888Premul => PixelFormat::Bgra8888,
            Self::Bgra8888Opaque | Self::Rgba8888Opaque | Self::Argb8888Opaque => PixelFormat::Bgrx8888,
        }
    }
}

/// Liquid Glass backdrop material style sent over the Window Server protocol.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum WsGlassStyle {
    #[default]
    Regular = 0,
    Clear = 1,
    Titlebar = 2,
    Popover = 3,
    Sidebar = 4,
    Hud = 5,
}

impl WsGlassStyle {
    fn to_wire(self) -> u8 {
        self as u8
    }

    fn from_wire(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Regular),
            1 => Ok(Self::Clear),
            2 => Ok(Self::Titlebar),
            3 => Ok(Self::Popover),
            4 => Ok(Self::Sidebar),
            5 => Ok(Self::Hud),
            _ => Err(WireError::BadValue),
        }
    }
}

/// Corner bitmask constants for [`WsGlassRegion::corner_mask`].
pub const WS_GLASS_CORNERS_TOP: u8 = 0x03;
pub const WS_GLASS_CORNERS_ALL: u8 = 0x0F;

/// One behind-window Liquid Glass region in window-local top-down logical px.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WsGlassRegion {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub corner_radius: u16,
    pub corner_mask: u8,
    pub style: WsGlassStyle,
    pub tint_rgba: [u8; 4],
    pub blur_radius: u8,
    pub refraction_16ths: u8,
    pub specular_rim: u8,
    pub saturation_pct: u8,
    pub dark: bool,
}

impl WsGlassRegion {
    /// Construct a region with tuned macOS Tahoe defaults for `style`.
    pub const fn preset(
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        style: WsGlassStyle,
        corner_radius: u16,
        dark: bool,
    ) -> Self {
        let (tint_rgba, blur_radius, refraction_16ths, specular_rim, saturation_pct, corner_mask) = match (style, dark)
        {
            (WsGlassStyle::Regular, false) => ([246, 248, 252, 108], 18, 88, 195, 132, WS_GLASS_CORNERS_ALL),
            (WsGlassStyle::Regular, true) => ([28, 30, 38, 128], 18, 88, 135, 126, WS_GLASS_CORNERS_ALL),
            (WsGlassStyle::Clear, false) => ([250, 252, 255, 52], 12, 120, 230, 124, WS_GLASS_CORNERS_ALL),
            (WsGlassStyle::Clear, true) => ([24, 26, 32, 68], 12, 120, 165, 120, WS_GLASS_CORNERS_ALL),
            (WsGlassStyle::Titlebar, false) => ([244, 247, 252, 136], 20, 72, 185, 135, WS_GLASS_CORNERS_TOP),
            (WsGlassStyle::Titlebar, true) => ([28, 31, 38, 148], 20, 72, 130, 128, WS_GLASS_CORNERS_TOP),
            (WsGlassStyle::Popover, false) => ([248, 250, 255, 142], 20, 64, 200, 130, WS_GLASS_CORNERS_ALL),
            (WsGlassStyle::Popover, true) => ([30, 32, 40, 156], 20, 64, 140, 124, WS_GLASS_CORNERS_ALL),
            (WsGlassStyle::Sidebar, false) => ([240, 243, 249, 138], 22, 48, 150, 136, WS_GLASS_CORNERS_ALL),
            (WsGlassStyle::Sidebar, true) => ([24, 26, 32, 156], 22, 48, 110, 128, WS_GLASS_CORNERS_ALL),
            (WsGlassStyle::Hud, false) => ([244, 246, 250, 148], 18, 80, 210, 134, WS_GLASS_CORNERS_ALL),
            (WsGlassStyle::Hud, true) => ([20, 22, 28, 168], 18, 80, 150, 128, WS_GLASS_CORNERS_ALL),
        };
        Self {
            x,
            y,
            width,
            height,
            corner_radius,
            corner_mask,
            style,
            tint_rgba,
            blur_radius,
            refraction_16ths,
            specular_rim,
            saturation_pct,
            dark,
        }
    }
}

/// Cursor shapes reported by AppKit over a surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WsCursor {
    Arrow,
    IBeam,
    PointingHand,
    Crosshair,
    OpenHand,
    ClosedHand,
    ResizeLeftRight,
    ResizeUpDown,
}

impl WsCursor {
    fn to_wire(self) -> u8 {
        match self {
            Self::Arrow => 0,
            Self::IBeam => 1,
            Self::PointingHand => 2,
            Self::Crosshair => 3,
            Self::OpenHand => 4,
            Self::ClosedHand => 5,
            Self::ResizeLeftRight => 6,
            Self::ResizeUpDown => 7,
        }
    }

    fn from_wire(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Arrow),
            1 => Ok(Self::IBeam),
            2 => Ok(Self::PointingHand),
            3 => Ok(Self::Crosshair),
            4 => Ok(Self::OpenHand),
            5 => Ok(Self::ClosedHand),
            6 => Ok(Self::ResizeLeftRight),
            7 => Ok(Self::ResizeUpDown),
            _ => Err(WireError::BadValue),
        }
    }
}

/// Integer pixel damage rectangle in top-down buffer coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DamageRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl DamageRect {
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self { x, y, width, height }
    }

    pub const fn full(width: u32, height: u32) -> Self {
        Self { x: 0, y: 0, width, height }
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Clamp to `[0..buf_w, 0..buf_h]`.
    pub fn clamp(self, buf_w: u32, buf_h: u32) -> Self {
        let x0 = self.x.min(buf_w);
        let y0 = self.y.min(buf_h);
        let x1 = self.x.saturating_add(self.width).min(buf_w);
        let y1 = self.y.saturating_add(self.height).min(buf_h);
        Self { x: x0, y: y0, width: x1.saturating_sub(x0), height: y1.saturating_sub(y0) }
    }

    /// Bounding box union of two rectangles.
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.x.saturating_add(self.width).max(other.x.saturating_add(other.width));
        let y1 = self.y.saturating_add(self.height).max(other.y.saturating_add(other.height));
        Self { x: x0, y: y0, width: x1.saturating_sub(x0), height: y1.saturating_sub(y0) }
    }
}

/// Top-down 32-bit `BGRA`/`BGRX` backing buffer owned by an `NSWindow` and
/// shared with the compositor via [`Transport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackingStore {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: PixelFormat,
    pub pixels: Vec<u8>,
}

impl BackingStore {
    /// Allocate a zero-filled backing store for `(width, height)` pixels.
    /// Returns `None` if dimensions are zero, exceed [`MAX_BUFFER_DIM`], or
    /// overflow `usize`.
    pub fn new(width: u32, height: u32, format: PixelFormat) -> Option<Self> {
        if width == 0 || height == 0 || width > MAX_BUFFER_DIM || height > MAX_BUFFER_DIM {
            return None;
        }
        let stride = width.checked_mul(4)?;
        let len = (stride as usize).checked_mul(height as usize)?;
        Some(Self { width, height, stride, format, pixels: vec![0u8; len] })
    }

    /// Fill the entire backing store with a single `0xAARRGGBB` pixel (stored
    /// as `[B, G, R, A]` bytes).
    pub fn clear(&mut self, argb: u32) {
        let px = argb.to_le_bytes();
        for chunk in self.pixels.chunks_exact_mut(4) {
            chunk.copy_from_slice(&px);
        }
    }

    /// Write a single `0xAARRGGBB` pixel at top-down coordinates `(x, y)`.
    pub fn put_pixel(&mut self, x: u32, y: u32, argb: u32) {
        if x >= self.width || y >= self.height {
            return;
        }
        let at = (y as usize) * (self.stride as usize) + (x as usize) * 4;
        if at + 4 <= self.pixels.len() {
            let mut b = argb.to_le_bytes();
            if self.format.is_opaque() {
                b[3] = 0xFF;
            }
            self.pixels[at..at + 4].copy_from_slice(&b);
        }
    }

    /// Read a pixel as little-endian `0xAARRGGBB` at `(x, y)`.
    pub fn pixel(&self, x: u32, y: u32) -> Option<u32> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let at = (y as usize) * (self.stride as usize) + (x as usize) * 4;
        let b: [u8; 4] = self.pixels.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_le_bytes(b))
    }

    /// Copy and convert a rectangular region from a `CGBitmapContext` or
    /// `IOSurface` pixel buffer into this backing store. Returns the clamped
    /// damage rectangle that was updated.
    #[allow(clippy::too_many_arguments)]
    pub fn blit_from(
        &mut self,
        src: &[u8],
        src_stride: u32,
        src_width: u32,
        src_height: u32,
        layout: SourcePixelLayout,
        region: DamageRect,
    ) -> DamageRect {
        let clamped = region.clamp(self.width.min(src_width), self.height.min(src_height));
        if clamped.is_empty() {
            return DamageRect::default();
        }
        let opaque = self.format.is_opaque();
        let src_stride = src_stride as usize;
        let dst_stride = self.stride as usize;
        let mut written_rows = 0u32;

        for row in 0..clamped.height {
            let y = (clamped.y + row) as usize;
            let s_off = y.saturating_mul(src_stride).saturating_add((clamped.x as usize).saturating_mul(4));
            let s_len = (clamped.width as usize).saturating_mul(4);
            if s_off.checked_add(s_len).is_none_or(|end| end > src.len()) {
                break;
            }
            let d_off = y.saturating_mul(dst_stride).saturating_add((clamped.x as usize).saturating_mul(4));
            if d_off.checked_add(s_len).is_none_or(|end| end > self.pixels.len()) {
                break;
            }
            let s_row = &src[s_off..s_off + s_len];
            let d_row = &mut self.pixels[d_off..d_off + s_len];
            match layout {
                SourcePixelLayout::Bgra8888Premul | SourcePixelLayout::Bgra8888Opaque => {
                    d_row.copy_from_slice(s_row);
                    if opaque || matches!(layout, SourcePixelLayout::Bgra8888Opaque) {
                        for px in d_row.chunks_exact_mut(4) {
                            px[3] = 0xFF;
                        }
                    }
                }
                SourcePixelLayout::Rgba8888Premul | SourcePixelLayout::Rgba8888Opaque => {
                    let force_opaque = opaque || matches!(layout, SourcePixelLayout::Rgba8888Opaque);
                    for (sp, dp) in s_row.chunks_exact(4).zip(d_row.chunks_exact_mut(4)) {
                        dp[0] = sp[2]; // B
                        dp[1] = sp[1]; // G
                        dp[2] = sp[0]; // R
                        dp[3] = if force_opaque { 0xFF } else { sp[3] };
                    }
                }
                SourcePixelLayout::Argb8888Premul | SourcePixelLayout::Argb8888Opaque => {
                    let force_opaque = opaque || matches!(layout, SourcePixelLayout::Argb8888Opaque);
                    for (sp, dp) in s_row.chunks_exact(4).zip(d_row.chunks_exact_mut(4)) {
                        dp[0] = sp[3]; // B
                        dp[1] = sp[2]; // G
                        dp[2] = sp[1]; // R
                        dp[3] = if force_opaque { 0xFF } else { sp[0] };
                    }
                }
            }
            written_rows += 1;
        }
        DamageRect::new(clamped.x, clamped.y, clamped.width, written_rows)
    }

    pub fn byte_len(&self) -> usize {
        self.pixels.len()
    }
}

/// Shared-memory buffer offer passed alongside [`ToCompositor::AttachBuffer`].
#[derive(Clone, Debug)]
pub struct ShmOffer<'a> {
    pub buffer: BufferId,
    pub bytes: &'a [u8],
}

/// Out-of-band transport between [`WindowServerBridge`] and the compositor.
///
/// The Mach-O `AppKit.framework` shim plugs in a Unix-socket transport once
/// BSD socket syscalls land in `libSystem`; host tests plug in an in-memory
/// transport.
pub trait Transport {
    /// Send encoded [`ToCompositor`] bytes and an optional shared-memory
    /// buffer payload corresponding to an [`ToCompositor::AttachBuffer`]
    /// record in `bytes`.
    fn send(&mut self, bytes: &[u8], shm: Option<ShmOffer<'_>>) -> bool;

    /// Receive encoded [`FromCompositor`] bytes from the compositor into `out`.
    /// Returns the number of bytes appended.
    fn recv(&mut self, out: &mut Vec<u8>) -> usize;
}

/// No-op transport used when no compositor socket is attached (headless or
/// pre-connection runs).
#[derive(Clone, Copy, Debug, Default)]
pub struct NullTransport;

impl Transport for NullTransport {
    fn send(&mut self, _bytes: &[u8], _shm: Option<ShmOffer<'_>>) -> bool {
        false
    }

    fn recv(&mut self, _out: &mut Vec<u8>) -> usize {
        0
    }
}

// ---------------------------------------------------------------------------
// Wire protocol (little-endian: kind u16, length u16, payload...)
// ---------------------------------------------------------------------------

/// AppKit client → Poly compositor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToCompositor {
    Hello {
        version: u32,
        pid: u32,
    },
    CreateSurface {
        surface: SurfaceId,
        style_mask: u64,
        scale: u32,
        framed: bool,
    },
    SetGeometry {
        surface: SurfaceId,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
    SetTitle {
        surface: SurfaceId,
        title: String,
    },
    SetVisible {
        surface: SurfaceId,
        visible: bool,
    },
    AttachBuffer {
        surface: SurfaceId,
        buffer: BufferId,
        width: u32,
        height: u32,
        stride: u32,
        format: PixelFormat,
        shm_len: u32,
    },
    CommitDamage {
        surface: SurfaceId,
        buffer: BufferId,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    SetCursor {
        surface: SurfaceId,
        cursor: WsCursor,
    },
    SetMenuBar {
        surface: SurfaceId,
        titles: Vec<String>,
    },
    DestroySurface {
        surface: SurfaceId,
    },
    SetPasteboard {
        format: String,
        data: Vec<u8>,
    },
    ClearPasteboard,
    StartDrag {
        surface: SurfaceId,
        actions: u64,
        format: String,
        data: Vec<u8>,
    },
    SetGlassRegions {
        surface: SurfaceId,
        regions: Vec<WsGlassRegion>,
    },
}

/// Poly compositor → AppKit client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FromCompositor {
    Welcome { version: u32, width: u32, height: u32, scale: u32 },
    PointerMotion { surface: SurfaceId, x: i32, y: i32, time_ms: u32 },
    PointerButton { surface: SurfaceId, x: i32, y: i32, button: u16, pressed: bool, time_ms: u32 },
    PointerLeave { surface: SurfaceId, x: i32, y: i32, time_ms: u32 },
    Scroll { surface: SurfaceId, horizontal: i32, vertical: i32, time_ms: u32 },
    Key { surface: SurfaceId, evdev_code: u16, pressed: bool, time_ms: u32 },
    Focus { surface: SurfaceId, focused: bool },
    CloseRequested { surface: SurfaceId },
    Resize { surface: SurfaceId, width: u32, height: u32 },
    BufferReleased { buffer: BufferId },
    PasteboardUpdated { format: String, data: Vec<u8> },
    PasteboardCleared,
    DragEnter { surface: SurfaceId, x: i32, y: i32, actions: u64, formats: Vec<String> },
    DragMotion { surface: SurfaceId, x: i32, y: i32, actions: u64 },
    DragLeave { surface: SurfaceId },
    DragDrop { surface: SurfaceId, x: i32, y: i32, action: u64, format: String, data: Vec<u8> },
}

/// Why wire bytes failed to decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireError {
    /// Forward-compatible unknown record kind (skipped cleanly by [`Stream`]).
    UnknownKind(u16),
    /// Truncated header or body shorter than required.
    BadLength,
    /// Invalid enum discriminant, boolean byte, or UTF-8 string.
    BadValue,
}

/// A typed record in either direction.
pub trait Record: Sized {
    fn encode(&self, out: &mut Vec<u8>);
    fn decode_body(kind: u16, body: &mut Body<'_>) -> Result<Self, WireError>;
}

/// Cursor over a decoded record payload.
#[derive(Debug)]
pub struct Body<'a> {
    bytes: &'a [u8],
}

impl<'a> Body<'a> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], WireError> {
        let (head, rest) = self.bytes.split_first_chunk::<N>().ok_or(WireError::BadLength)?;
        self.bytes = rest;
        Ok(*head)
    }

    fn u8(&mut self) -> Result<u8, WireError> {
        Ok(self.take::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16, WireError> {
        Ok(u16::from_le_bytes(self.take()?))
    }

    fn u32(&mut self) -> Result<u32, WireError> {
        Ok(u32::from_le_bytes(self.take()?))
    }

    fn i32(&mut self) -> Result<i32, WireError> {
        Ok(i32::from_le_bytes(self.take()?))
    }

    fn u64(&mut self) -> Result<u64, WireError> {
        Ok(u64::from_le_bytes(self.take()?))
    }

    fn bool(&mut self) -> Result<bool, WireError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(WireError::BadValue),
        }
    }

    fn string(&mut self) -> Result<String, WireError> {
        let n = usize::from(self.u16()?);
        if self.bytes.len() < n {
            return Err(WireError::BadLength);
        }
        let (s, rest) = self.bytes.split_at(n);
        self.bytes = rest;
        core::str::from_utf8(s).map(String::from).map_err(|_| WireError::BadValue)
    }

    fn blob(&mut self) -> Result<Vec<u8>, WireError> {
        let n = usize::from(self.u16()?);
        if n > MAX_INLINE_DATA || self.bytes.len() < n {
            return Err(WireError::BadLength);
        }
        let (b, rest) = self.bytes.split_at(n);
        self.bytes = rest;
        Ok(b.to_vec())
    }
}

struct Out<'a> {
    out: &'a mut Vec<u8>,
    start: usize,
}

impl<'a> Out<'a> {
    fn new(out: &'a mut Vec<u8>, kind: u16) -> Self {
        let start = out.len();
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        Self { out, start }
    }

    fn u8(self, v: u8) -> Self {
        self.out.push(v);
        self
    }

    fn u16(self, v: u16) -> Self {
        self.out.extend_from_slice(&v.to_le_bytes());
        self
    }

    fn u32(self, v: u32) -> Self {
        self.out.extend_from_slice(&v.to_le_bytes());
        self
    }

    fn i32(self, v: i32) -> Self {
        self.out.extend_from_slice(&v.to_le_bytes());
        self
    }

    fn u64(self, v: u64) -> Self {
        self.out.extend_from_slice(&v.to_le_bytes());
        self
    }

    fn bool(self, v: bool) -> Self {
        self.u8(u8::from(v))
    }

    fn string(self, s: &str) -> Self {
        let s = cut_utf8(s, MAX_TEXT);
        self.u16(s.len() as u16).bytes(s.as_bytes())
    }

    fn blob(self, b: &[u8]) -> Self {
        let len = b.len().min(MAX_INLINE_DATA);
        self.u16(len as u16).bytes(&b[..len])
    }

    fn bytes(self, b: &[u8]) -> Self {
        self.out.extend_from_slice(b);
        self
    }

    fn done(self) {
        let len = (self.out.len() - self.start).min(MAX_RECORD) as u16;
        self.out[self.start + 2..self.start + 4].copy_from_slice(&len.to_le_bytes());
    }
}

fn cut_utf8(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

mod kind {
    // Client → compositor
    pub const HELLO: u16 = 0x0001;
    pub const CREATE_SURFACE: u16 = 0x0002;
    pub const SET_GEOMETRY: u16 = 0x0003;
    pub const SET_TITLE: u16 = 0x0004;
    pub const SET_VISIBLE: u16 = 0x0005;
    pub const ATTACH_BUFFER: u16 = 0x0006;
    pub const COMMIT_DAMAGE: u16 = 0x0007;
    pub const SET_CURSOR: u16 = 0x0008;
    pub const SET_MENU_BAR: u16 = 0x0009;
    pub const DESTROY_SURFACE: u16 = 0x000A;
    pub const SET_PASTEBOARD: u16 = 0x000B;
    pub const CLEAR_PASTEBOARD: u16 = 0x000C;
    pub const START_DRAG: u16 = 0x000D;
    pub const SET_GLASS_REGIONS: u16 = 0x000E;

    // Compositor → client
    pub const WELCOME: u16 = 0x8001;
    pub const POINTER_MOTION: u16 = 0x8002;
    pub const POINTER_BUTTON: u16 = 0x8003;
    pub const POINTER_LEAVE: u16 = 0x8004;
    pub const SCROLL: u16 = 0x8005;
    pub const KEY: u16 = 0x8006;
    pub const FOCUS: u16 = 0x8007;
    pub const CLOSE_REQUESTED: u16 = 0x8008;
    pub const RESIZE: u16 = 0x8009;
    pub const BUFFER_RELEASED: u16 = 0x800A;
    pub const PASTEBOARD_UPDATED: u16 = 0x800B;
    pub const PASTEBOARD_CLEARED: u16 = 0x800C;
    pub const DRAG_ENTER: u16 = 0x800D;
    pub const DRAG_MOTION: u16 = 0x800E;
    pub const DRAG_LEAVE: u16 = 0x800F;
    pub const DRAG_DROP: u16 = 0x8010;
}

impl Record for ToCompositor {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Hello { version, pid } => Out::new(out, kind::HELLO).u32(*version).u32(*pid).done(),
            Self::CreateSurface { surface, style_mask, scale, framed } => {
                Out::new(out, kind::CREATE_SURFACE).u32(*surface).u64(*style_mask).u32(*scale).bool(*framed).done()
            }
            Self::SetGeometry { surface, x, y, width, height } => {
                Out::new(out, kind::SET_GEOMETRY).u32(*surface).i32(*x).i32(*y).u32(*width).u32(*height).done()
            }
            Self::SetTitle { surface, title } => Out::new(out, kind::SET_TITLE).u32(*surface).string(title).done(),
            Self::SetVisible { surface, visible } => {
                Out::new(out, kind::SET_VISIBLE).u32(*surface).bool(*visible).done()
            }
            Self::AttachBuffer { surface, buffer, width, height, stride, format, shm_len } => {
                Out::new(out, kind::ATTACH_BUFFER)
                    .u32(*surface)
                    .u32(*buffer)
                    .u32(*width)
                    .u32(*height)
                    .u32(*stride)
                    .u8(format.to_wire())
                    .u32(*shm_len)
                    .done()
            }
            Self::CommitDamage { surface, buffer, x, y, width, height } => Out::new(out, kind::COMMIT_DAMAGE)
                .u32(*surface)
                .u32(*buffer)
                .u32(*x)
                .u32(*y)
                .u32(*width)
                .u32(*height)
                .done(),
            Self::SetCursor { surface, cursor } => {
                Out::new(out, kind::SET_CURSOR).u32(*surface).u8(cursor.to_wire()).done()
            }
            Self::SetMenuBar { surface, titles } => {
                let count = titles.len().min(MAX_MENU_TITLES);
                let mut o = Out::new(out, kind::SET_MENU_BAR).u32(*surface).u16(count as u16);
                let mut used = 4 + 4 + 2;
                for title in titles.iter().take(count) {
                    let s = cut_utf8(title, MAX_TEXT);
                    if used + 2 + s.len() > MAX_RECORD {
                        break;
                    }
                    o = o.u16(s.len() as u16).bytes(s.as_bytes());
                    used += 2 + s.len();
                }
                o.done();
            }
            Self::DestroySurface { surface } => Out::new(out, kind::DESTROY_SURFACE).u32(*surface).done(),
            Self::SetPasteboard { format, data } => {
                Out::new(out, kind::SET_PASTEBOARD).string(format).blob(data).done()
            }
            Self::ClearPasteboard => Out::new(out, kind::CLEAR_PASTEBOARD).done(),
            Self::StartDrag { surface, actions, format, data } => {
                Out::new(out, kind::START_DRAG).u32(*surface).u64(*actions).string(format).blob(data).done()
            }
            Self::SetGlassRegions { surface, regions } => {
                let count = regions.len().min(MAX_GLASS_REGIONS);
                let mut o = Out::new(out, kind::SET_GLASS_REGIONS).u32(*surface).u16(count as u16);
                for r in regions.iter().take(count) {
                    o = o
                        .i32(r.x)
                        .i32(r.y)
                        .u32(r.width)
                        .u32(r.height)
                        .u16(r.corner_radius)
                        .u8(r.corner_mask)
                        .u8(r.style.to_wire())
                        .bytes(&r.tint_rgba)
                        .u8(r.blur_radius)
                        .u8(r.refraction_16ths)
                        .u8(r.specular_rim)
                        .u8(r.saturation_pct)
                        .bool(r.dark);
                }
                o.done();
            }
        }
    }

    fn decode_body(k: u16, b: &mut Body<'_>) -> Result<Self, WireError> {
        Ok(match k {
            kind::HELLO => Self::Hello { version: b.u32()?, pid: b.u32()? },
            kind::CREATE_SURFACE => {
                Self::CreateSurface { surface: b.u32()?, style_mask: b.u64()?, scale: b.u32()?, framed: b.bool()? }
            }
            kind::SET_GEOMETRY => {
                Self::SetGeometry { surface: b.u32()?, x: b.i32()?, y: b.i32()?, width: b.u32()?, height: b.u32()? }
            }
            kind::SET_TITLE => Self::SetTitle { surface: b.u32()?, title: b.string()? },
            kind::SET_VISIBLE => Self::SetVisible { surface: b.u32()?, visible: b.bool()? },
            kind::ATTACH_BUFFER => Self::AttachBuffer {
                surface: b.u32()?,
                buffer: b.u32()?,
                width: b.u32()?,
                height: b.u32()?,
                stride: b.u32()?,
                format: PixelFormat::from_wire(b.u8()?)?,
                shm_len: b.u32()?,
            },
            kind::COMMIT_DAMAGE => Self::CommitDamage {
                surface: b.u32()?,
                buffer: b.u32()?,
                x: b.u32()?,
                y: b.u32()?,
                width: b.u32()?,
                height: b.u32()?,
            },
            kind::SET_CURSOR => Self::SetCursor { surface: b.u32()?, cursor: WsCursor::from_wire(b.u8()?)? },
            kind::SET_MENU_BAR => {
                let surface = b.u32()?;
                let count = usize::from(b.u16()?);
                if count > MAX_MENU_TITLES {
                    return Err(WireError::BadValue);
                }
                let mut titles = Vec::with_capacity(count);
                for _ in 0..count {
                    titles.push(b.string()?);
                }
                Self::SetMenuBar { surface, titles }
            }
            kind::DESTROY_SURFACE => Self::DestroySurface { surface: b.u32()? },
            kind::SET_PASTEBOARD => Self::SetPasteboard { format: b.string()?, data: b.blob()? },
            kind::CLEAR_PASTEBOARD => Self::ClearPasteboard,
            kind::START_DRAG => {
                Self::StartDrag { surface: b.u32()?, actions: b.u64()?, format: b.string()?, data: b.blob()? }
            }
            kind::SET_GLASS_REGIONS => {
                let surface = b.u32()?;
                let count = usize::from(b.u16()?);
                if count > MAX_GLASS_REGIONS {
                    return Err(WireError::BadValue);
                }
                let mut regions = Vec::with_capacity(count);
                for _ in 0..count {
                    let x = b.i32()?;
                    let y = b.i32()?;
                    let width = b.u32()?;
                    let height = b.u32()?;
                    let corner_radius = b.u16()?;
                    let corner_mask = b.u8()?;
                    let style = WsGlassStyle::from_wire(b.u8()?)?;
                    let tint_rgba = b.take::<4>()?;
                    let blur_radius = b.u8()?;
                    let refraction_16ths = b.u8()?;
                    let specular_rim = b.u8()?;
                    let saturation_pct = b.u8()?;
                    let dark = b.bool()?;
                    regions.push(WsGlassRegion {
                        x,
                        y,
                        width,
                        height,
                        corner_radius,
                        corner_mask,
                        style,
                        tint_rgba,
                        blur_radius,
                        refraction_16ths,
                        specular_rim,
                        saturation_pct,
                        dark,
                    });
                }
                Self::SetGlassRegions { surface, regions }
            }
            other => return Err(WireError::UnknownKind(other)),
        })
    }
}

impl Record for FromCompositor {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Welcome { version, width, height, scale } => {
                Out::new(out, kind::WELCOME).u32(*version).u32(*width).u32(*height).u32(*scale).done()
            }
            Self::PointerMotion { surface, x, y, time_ms } => {
                Out::new(out, kind::POINTER_MOTION).u32(*surface).i32(*x).i32(*y).u32(*time_ms).done()
            }
            Self::PointerButton { surface, x, y, button, pressed, time_ms } => Out::new(out, kind::POINTER_BUTTON)
                .u32(*surface)
                .i32(*x)
                .i32(*y)
                .u16(*button)
                .bool(*pressed)
                .u32(*time_ms)
                .done(),
            Self::PointerLeave { surface, x, y, time_ms } => {
                Out::new(out, kind::POINTER_LEAVE).u32(*surface).i32(*x).i32(*y).u32(*time_ms).done()
            }
            Self::Scroll { surface, horizontal, vertical, time_ms } => {
                Out::new(out, kind::SCROLL).u32(*surface).i32(*horizontal).i32(*vertical).u32(*time_ms).done()
            }
            Self::Key { surface, evdev_code, pressed, time_ms } => {
                Out::new(out, kind::KEY).u32(*surface).u16(*evdev_code).bool(*pressed).u32(*time_ms).done()
            }
            Self::Focus { surface, focused } => Out::new(out, kind::FOCUS).u32(*surface).bool(*focused).done(),
            Self::CloseRequested { surface } => Out::new(out, kind::CLOSE_REQUESTED).u32(*surface).done(),
            Self::Resize { surface, width, height } => {
                Out::new(out, kind::RESIZE).u32(*surface).u32(*width).u32(*height).done()
            }
            Self::BufferReleased { buffer } => Out::new(out, kind::BUFFER_RELEASED).u32(*buffer).done(),
            Self::PasteboardUpdated { format, data } => {
                Out::new(out, kind::PASTEBOARD_UPDATED).string(format).blob(data).done()
            }
            Self::PasteboardCleared => Out::new(out, kind::PASTEBOARD_CLEARED).done(),
            Self::DragEnter { surface, x, y, actions, formats } => {
                let count = formats.len().min(MAX_DRAG_FORMATS);
                let mut o =
                    Out::new(out, kind::DRAG_ENTER).u32(*surface).i32(*x).i32(*y).u64(*actions).u16(count as u16);
                let mut used = 4 + 4 + 4 + 4 + 8 + 2;
                for fmt in formats.iter().take(count) {
                    let s = cut_utf8(fmt, MAX_TEXT);
                    if used + 2 + s.len() > MAX_RECORD {
                        break;
                    }
                    o = o.u16(s.len() as u16).bytes(s.as_bytes());
                    used += 2 + s.len();
                }
                o.done();
            }
            Self::DragMotion { surface, x, y, actions } => {
                Out::new(out, kind::DRAG_MOTION).u32(*surface).i32(*x).i32(*y).u64(*actions).done()
            }
            Self::DragLeave { surface } => Out::new(out, kind::DRAG_LEAVE).u32(*surface).done(),
            Self::DragDrop { surface, x, y, action, format, data } => Out::new(out, kind::DRAG_DROP)
                .u32(*surface)
                .i32(*x)
                .i32(*y)
                .u64(*action)
                .string(format)
                .blob(data)
                .done(),
        }
    }

    fn decode_body(k: u16, b: &mut Body<'_>) -> Result<Self, WireError> {
        Ok(match k {
            kind::WELCOME => Self::Welcome { version: b.u32()?, width: b.u32()?, height: b.u32()?, scale: b.u32()? },
            kind::POINTER_MOTION => {
                Self::PointerMotion { surface: b.u32()?, x: b.i32()?, y: b.i32()?, time_ms: b.u32()? }
            }
            kind::POINTER_BUTTON => Self::PointerButton {
                surface: b.u32()?,
                x: b.i32()?,
                y: b.i32()?,
                button: b.u16()?,
                pressed: b.bool()?,
                time_ms: b.u32()?,
            },
            kind::POINTER_LEAVE => {
                Self::PointerLeave { surface: b.u32()?, x: b.i32()?, y: b.i32()?, time_ms: b.u32()? }
            }
            kind::SCROLL => {
                Self::Scroll { surface: b.u32()?, horizontal: b.i32()?, vertical: b.i32()?, time_ms: b.u32()? }
            }
            kind::KEY => Self::Key { surface: b.u32()?, evdev_code: b.u16()?, pressed: b.bool()?, time_ms: b.u32()? },
            kind::FOCUS => Self::Focus { surface: b.u32()?, focused: b.bool()? },
            kind::CLOSE_REQUESTED => Self::CloseRequested { surface: b.u32()? },
            kind::RESIZE => Self::Resize { surface: b.u32()?, width: b.u32()?, height: b.u32()? },
            kind::BUFFER_RELEASED => Self::BufferReleased { buffer: b.u32()? },
            kind::PASTEBOARD_UPDATED => Self::PasteboardUpdated { format: b.string()?, data: b.blob()? },
            kind::PASTEBOARD_CLEARED => Self::PasteboardCleared,
            kind::DRAG_ENTER => {
                let surface = b.u32()?;
                let x = b.i32()?;
                let y = b.i32()?;
                let actions = b.u64()?;
                let count = usize::from(b.u16()?);
                if count > MAX_DRAG_FORMATS {
                    return Err(WireError::BadValue);
                }
                let mut formats = Vec::with_capacity(count);
                for _ in 0..count {
                    formats.push(b.string()?);
                }
                Self::DragEnter { surface, x, y, actions, formats }
            }
            kind::DRAG_MOTION => Self::DragMotion { surface: b.u32()?, x: b.i32()?, y: b.i32()?, actions: b.u64()? },
            kind::DRAG_LEAVE => Self::DragLeave { surface: b.u32()? },
            kind::DRAG_DROP => Self::DragDrop {
                surface: b.u32()?,
                x: b.i32()?,
                y: b.i32()?,
                action: b.u64()?,
                format: b.string()?,
                data: b.blob()?,
            },
            other => return Err(WireError::UnknownKind(other)),
        })
    }
}

/// Encode a slice of records into a byte vector.
pub fn encode_all<R: Record>(records: &[R]) -> Vec<u8> {
    let mut out = Vec::new();
    for r in records {
        r.encode(&mut out);
    }
    out
}

/// Streaming byte decoder for framed records.
#[derive(Debug)]
pub struct Stream<R> {
    buf: Vec<u8>,
    _marker: core::marker::PhantomData<R>,
}

impl<R> Default for Stream<R> {
    fn default() -> Self {
        Self { buf: Vec::new(), _marker: core::marker::PhantomData }
    }
}

impl<R: Record> Stream<R> {
    pub const fn new() -> Self {
        Self { buf: Vec::new(), _marker: core::marker::PhantomData }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    pub fn next_record(&mut self) -> Option<Result<R, WireError>> {
        if self.buf.len() < 4 {
            return None;
        }
        let kind = u16::from_le_bytes([self.buf[0], self.buf[1]]);
        let len = usize::from(u16::from_le_bytes([self.buf[2], self.buf[3]]));
        if len < 4 {
            self.buf.drain(..4);
            return Some(Err(WireError::BadLength));
        }
        if self.buf.len() < len {
            return None;
        }
        let res = {
            let mut body = Body { bytes: &self.buf[4..len] };
            R::decode_body(kind, &mut body)
        };
        self.buf.drain(..len);
        Some(res)
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Coordinate conversion (AppKit bottom-left points ↔ Poly top-left logical px)
// ---------------------------------------------------------------------------

/// Whether an `NSWindow` requests Poly's neutral server-side frame (ADR 0106).
#[inline]
pub const fn window_uses_poly_frame(style_mask: WindowStyleMask) -> bool {
    style_mask.contains(WindowStyleMask::TITLED) && !style_mask.contains(WindowStyleMask::FULL_SIZE_CONTENT_VIEW)
}

/// Convert an `NSWindow`'s content rectangle from AppKit bottom-left screen
/// coordinates into Poly's top-left logical coordinates.
pub fn appkit_content_to_poly_geometry(window: &Window, screen_height: f64) -> (i32, i32, u32, u32) {
    let content = window.content_rect_for_frame_rect(window.frame);
    let top_y = screen_height - content.max_y();
    (
        crate::math::round(content.origin.x) as i32,
        crate::math::round(top_y) as i32,
        crate::math::round(content.size.width.max(0.0)) as u32,
        crate::math::round(content.size.height.max(0.0)) as u32,
    )
}

/// Convert a compositor top-left surface-local pointer position into AppKit
/// bottom-left window coordinates.
#[inline]
pub fn poly_point_to_appkit_window(x: i32, y: i32, content_height: f64) -> Point {
    Point::new(f64::from(x), content_height - f64::from(y))
}

/// Convert an AppKit bottom-left dirty rect inside a view/content rect of
/// `content_height` points into top-down backing pixel [`DamageRect`].
pub fn appkit_dirty_rect_to_backing(rect: Rect, content_height: f64, scale: f64, buf_w: u32, buf_h: u32) -> DamageRect {
    let r = rect.standardize();
    if r.is_empty() {
        return DamageRect::default();
    }
    let s = if scale > 0.0 { scale } else { 1.0 };
    let top = content_height - r.max_y();
    let x0 = crate::math::floor(r.origin.x * s).max(0.0) as u32;
    let y0 = crate::math::floor(top * s).max(0.0) as u32;
    let x1 = crate::math::ceil(r.max_x() * s).max(0.0) as u32;
    let y1 = crate::math::ceil((top + r.size.height) * s).max(0.0) as u32;
    DamageRect::new(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)).clamp(buf_w, buf_h)
}

// ---------------------------------------------------------------------------
// evdev → macOS HIToolbox key codes & NSEvent translation
// ---------------------------------------------------------------------------

/// Linux evdev mouse button constants (`<linux/input-event-codes.h>`).
pub mod evdev_btn {
    pub const LEFT: u16 = 0x110;
    pub const RIGHT: u16 = 0x111;
    pub const MIDDLE: u16 = 0x112;
}

/// Linux evdev key code subset used for translating compositor key events
/// (`<linux/input-event-codes.h>`).
pub mod evdev_key {
    pub const ESC: u16 = 1;
    pub const N1: u16 = 2;
    pub const N2: u16 = 3;
    pub const N3: u16 = 4;
    pub const N4: u16 = 5;
    pub const N5: u16 = 6;
    pub const N6: u16 = 7;
    pub const N7: u16 = 8;
    pub const N8: u16 = 9;
    pub const N9: u16 = 10;
    pub const N0: u16 = 11;
    pub const MINUS: u16 = 12;
    pub const EQUAL: u16 = 13;
    pub const BACKSPACE: u16 = 14;
    pub const TAB: u16 = 15;
    pub const Q: u16 = 16;
    pub const W: u16 = 17;
    pub const E: u16 = 18;
    pub const R: u16 = 19;
    pub const T: u16 = 20;
    pub const Y: u16 = 21;
    pub const U: u16 = 22;
    pub const I: u16 = 23;
    pub const O: u16 = 24;
    pub const P: u16 = 25;
    pub const LEFTBRACE: u16 = 26;
    pub const RIGHTBRACE: u16 = 27;
    pub const ENTER: u16 = 28;
    pub const LEFTCTRL: u16 = 29;
    pub const A: u16 = 30;
    pub const S: u16 = 31;
    pub const D: u16 = 32;
    pub const F: u16 = 33;
    pub const G: u16 = 34;
    pub const H: u16 = 35;
    pub const J: u16 = 36;
    pub const K: u16 = 37;
    pub const L: u16 = 38;
    pub const SEMICOLON: u16 = 39;
    pub const APOSTROPHE: u16 = 40;
    pub const GRAVE: u16 = 41;
    pub const LEFTSHIFT: u16 = 42;
    pub const BACKSLASH: u16 = 43;
    pub const Z: u16 = 44;
    pub const X: u16 = 45;
    pub const C: u16 = 46;
    pub const V: u16 = 47;
    pub const B: u16 = 48;
    pub const N: u16 = 49;
    pub const M: u16 = 50;
    pub const COMMA: u16 = 51;
    pub const DOT: u16 = 52;
    pub const SLASH: u16 = 53;
    pub const RIGHTSHIFT: u16 = 54;
    pub const LEFTALT: u16 = 56;
    pub const SPACE: u16 = 57;
    pub const CAPSLOCK: u16 = 58;
    pub const RIGHTCTRL: u16 = 97;
    pub const RIGHTALT: u16 = 100;
    pub const UP: u16 = 103;
    pub const LEFT: u16 = 105;
    pub const RIGHT: u16 = 106;
    pub const DOWN: u16 = 108;
    pub const LEFTMETA: u16 = 125;
    pub const RIGHTMETA: u16 = 126;
}

/// Map an evdev key code to a macOS HIToolbox virtual key code and optional
/// unshifted/shifted US-ASCII characters.
pub fn evdev_to_mac_key(code: u16) -> (u16, Option<(char, char)>) {
    match code {
        evdev_key::A => (mac_key::ANSI_A, Some(('a', 'A'))),
        evdev_key::S => (mac_key::ANSI_S, Some(('s', 'S'))),
        evdev_key::D => (mac_key::ANSI_D, Some(('d', 'D'))),
        evdev_key::F => (mac_key::ANSI_F, Some(('f', 'F'))),
        evdev_key::H => (mac_key::ANSI_H, Some(('h', 'H'))),
        evdev_key::G => (mac_key::ANSI_G, Some(('g', 'G'))),
        evdev_key::Z => (mac_key::ANSI_Z, Some(('z', 'Z'))),
        evdev_key::X => (mac_key::ANSI_X, Some(('x', 'X'))),
        evdev_key::C => (mac_key::ANSI_C, Some(('c', 'C'))),
        evdev_key::V => (mac_key::ANSI_V, Some(('v', 'V'))),
        evdev_key::B => (mac_key::ANSI_B, Some(('b', 'B'))),
        evdev_key::Q => (mac_key::ANSI_Q, Some(('q', 'Q'))),
        evdev_key::W => (mac_key::ANSI_W, Some(('w', 'W'))),
        evdev_key::E => (mac_key::ANSI_E, Some(('e', 'E'))),
        evdev_key::R => (mac_key::ANSI_R, Some(('r', 'R'))),
        evdev_key::Y => (0x10, Some(('y', 'Y'))),
        evdev_key::T => (0x11, Some(('t', 'T'))),
        evdev_key::N1 => (0x12, Some(('1', '!'))),
        evdev_key::N2 => (0x13, Some(('2', '@'))),
        evdev_key::N3 => (0x14, Some(('3', '#'))),
        evdev_key::N4 => (0x15, Some(('4', '$'))),
        evdev_key::N6 => (0x16, Some(('6', '^'))),
        evdev_key::N5 => (0x17, Some(('5', '%'))),
        evdev_key::EQUAL => (0x18, Some(('=', '+'))),
        evdev_key::N9 => (0x19, Some(('9', '('))),
        evdev_key::N7 => (0x1A, Some(('7', '&'))),
        evdev_key::MINUS => (0x1B, Some(('-', '_'))),
        evdev_key::N8 => (0x1C, Some(('8', '*'))),
        evdev_key::N0 => (0x1D, Some(('0', ')'))),
        evdev_key::RIGHTBRACE => (0x1E, Some((']', '}'))),
        evdev_key::O => (0x1F, Some(('o', 'O'))),
        evdev_key::U => (0x20, Some(('u', 'U'))),
        evdev_key::LEFTBRACE => (0x21, Some(('[', '{'))),
        evdev_key::I => (0x22, Some(('i', 'I'))),
        evdev_key::P => (0x23, Some(('p', 'P'))),
        evdev_key::ENTER => (mac_key::RETURN, Some(('\r', '\r'))),
        evdev_key::L => (0x25, Some(('l', 'L'))),
        evdev_key::J => (0x26, Some(('j', 'J'))),
        evdev_key::APOSTROPHE => (0x27, Some(('\'', '"'))),
        evdev_key::K => (0x28, Some(('k', 'K'))),
        evdev_key::SEMICOLON => (0x29, Some((';', ':'))),
        evdev_key::BACKSLASH => (0x2A, Some(('\\', '|'))),
        evdev_key::COMMA => (0x2B, Some((',', '<'))),
        evdev_key::SLASH => (0x2C, Some(('/', '?'))),
        evdev_key::N => (0x2D, Some(('n', 'N'))),
        evdev_key::M => (0x2E, Some(('m', 'M'))),
        evdev_key::DOT => (0x2F, Some(('.', '>'))),
        evdev_key::TAB => (mac_key::TAB, Some(('\t', '\t'))),
        evdev_key::SPACE => (mac_key::SPACE, Some((' ', ' '))),
        evdev_key::GRAVE => (0x32, Some(('`', '~'))),
        evdev_key::BACKSPACE => (mac_key::DELETE, Some(('\x7f', '\x7f'))),
        evdev_key::ESC => (mac_key::ESCAPE, Some(('\x1b', '\x1b'))),
        evdev_key::LEFTMETA | evdev_key::RIGHTMETA => (mac_key::COMMAND, None),
        evdev_key::LEFTSHIFT | evdev_key::RIGHTSHIFT => (mac_key::SHIFT, None),
        evdev_key::CAPSLOCK => (mac_key::CAPS_LOCK, None),
        evdev_key::LEFTALT | evdev_key::RIGHTALT => (mac_key::OPTION, None),
        evdev_key::LEFTCTRL | evdev_key::RIGHTCTRL => (mac_key::CONTROL, None),
        evdev_key::LEFT => (mac_key::LEFT_ARROW, None),
        evdev_key::RIGHT => (mac_key::RIGHT_ARROW, None),
        evdev_key::DOWN => (mac_key::DOWN_ARROW, None),
        evdev_key::UP => (mac_key::UP_ARROW, None),
        other => (other, None),
    }
}

/// Tracks modifier flags and pressed mouse buttons while translating
/// compositor events into `NSEvent`s.
#[derive(Clone, Debug, Default)]
pub struct InputState {
    pub modifiers: u64,
    left_down: bool,
    right_down: bool,
    other_down: bool,
    last_pointer: Point,
}

impl InputState {
    pub fn new() -> Self {
        Self::default()
    }

    fn update_modifier(&mut self, evdev_code: u16, pressed: bool) -> bool {
        let bit = match evdev_code {
            evdev_key::LEFTSHIFT | evdev_key::RIGHTSHIFT => modifier_flags::SHIFT,
            evdev_key::LEFTCTRL | evdev_key::RIGHTCTRL => modifier_flags::CONTROL,
            evdev_key::LEFTALT | evdev_key::RIGHTALT => modifier_flags::OPTION,
            evdev_key::LEFTMETA | evdev_key::RIGHTMETA => modifier_flags::COMMAND,
            evdev_key::CAPSLOCK => {
                if pressed {
                    self.modifiers ^= modifier_flags::CAPS_LOCK;
                }
                return true;
            }
            _ => return false,
        };
        if pressed {
            self.modifiers |= bit;
        } else {
            self.modifiers &= !bit;
        }
        true
    }

    fn translate_key(&mut self, evdev_code: u16, pressed: bool, window_number: i64, time_ms: u32) -> Event {
        let is_mod = self.update_modifier(evdev_code, pressed);
        let (vk, chars) = evdev_to_mac_key(evdev_code);
        let timestamp = f64::from(time_ms) / 1000.0;
        if is_mod {
            let mut ev = Event::key_event(EventType::FlagsChanged, vk, "", self.modifiers, window_number, timestamp);
            ev.location = self.last_pointer;
            return ev;
        }
        let mut s = String::new();
        if let Some((lower, upper)) = chars {
            let shifted = (self.modifiers & modifier_flags::SHIFT) != 0;
            let caps = (self.modifiers & modifier_flags::CAPS_LOCK) != 0;
            let ch = if lower.is_ascii_alphabetic() {
                if shifted ^ caps { upper } else { lower }
            } else if shifted {
                upper
            } else {
                lower
            };
            s.push(ch);
        }
        let ty = if pressed { EventType::KeyDown } else { EventType::KeyUp };
        let mut ev = Event::key_event(ty, vk, &s, self.modifiers, window_number, timestamp);
        ev.location = self.last_pointer;
        ev
    }

    fn translate_motion(&mut self, x: i32, y: i32, content_h: f64, window_number: i64, time_ms: u32) -> Event {
        let loc = poly_point_to_appkit_window(x, y, content_h);
        self.last_pointer = loc;
        let ty = if self.left_down {
            EventType::LeftMouseDragged
        } else if self.right_down {
            EventType::RightMouseDragged
        } else if self.other_down {
            EventType::OtherMouseDragged
        } else {
            EventType::MouseMoved
        };
        Event {
            event_type: ty,
            location: loc,
            modifier_flags: self.modifiers,
            timestamp: f64::from(time_ms) / 1000.0,
            window_number,
            subtype: 0,
            data1: 0,
            data2: 0,
            key_code: 0,
            characters: String::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn translate_button(
        &mut self,
        x: i32,
        y: i32,
        button: u16,
        pressed: bool,
        content_h: f64,
        window_number: i64,
        time_ms: u32,
    ) -> Event {
        let loc = poly_point_to_appkit_window(x, y, content_h);
        self.last_pointer = loc;
        let ty = match button {
            evdev_btn::LEFT => {
                self.left_down = pressed;
                if pressed { EventType::LeftMouseDown } else { EventType::LeftMouseUp }
            }
            evdev_btn::RIGHT => {
                self.right_down = pressed;
                if pressed { EventType::RightMouseDown } else { EventType::RightMouseUp }
            }
            _ => {
                self.other_down = pressed;
                if pressed { EventType::OtherMouseDown } else { EventType::OtherMouseUp }
            }
        };
        Event {
            event_type: ty,
            location: loc,
            modifier_flags: self.modifiers,
            timestamp: f64::from(time_ms) / 1000.0,
            window_number,
            subtype: 0,
            data1: i64::from(button),
            data2: 0,
            key_code: 0,
            characters: String::new(),
        }
    }

    fn translate_leave(&mut self, x: i32, y: i32, content_h: f64, window_number: i64, time_ms: u32) -> Event {
        let loc = poly_point_to_appkit_window(x, y, content_h);
        self.last_pointer = loc;
        Event {
            event_type: EventType::MouseExited,
            location: loc,
            modifier_flags: self.modifiers,
            timestamp: f64::from(time_ms) / 1000.0,
            window_number,
            subtype: 0,
            data1: 0,
            data2: 0,
            key_code: 0,
            characters: String::new(),
        }
    }

    fn translate_scroll(&self, horizontal: i32, vertical: i32, window_number: i64, time_ms: u32) -> Event {
        Event {
            event_type: EventType::ScrollWheel,
            location: self.last_pointer,
            modifier_flags: self.modifiers,
            timestamp: f64::from(time_ms) / 1000.0,
            window_number,
            subtype: 0,
            data1: i64::from(vertical),
            data2: i64::from(horizontal),
            key_code: 0,
            characters: String::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// AppKit-side WindowServerBridge
// ---------------------------------------------------------------------------

/// High-level notifications surfaced from [`WindowServerBridge::poll_events`]
/// for the `NSApplication` / `NSWindowDelegate` layer.
#[derive(Clone, Debug, PartialEq)]
pub enum BridgeNotification {
    Connected { width: u32, height: u32, scale: u32 },
    FocusChanged { window: WindowId, focused: bool },
    Resized { window: WindowId, content_size: Size },
    Closed { window: WindowId },
    CloseVetoed { window: WindowId },
    BufferReleased { buffer: BufferId },
    PasteboardUpdated { format: String, data: Vec<u8> },
    PasteboardCleared,
    DragEnter { window: WindowId, x: i32, y: i32, actions: u64, formats: Vec<String> },
    DragMotion { window: WindowId, x: i32, y: i32, actions: u64 },
    DragLeave { window: WindowId },
    DragDrop { window: WindowId, x: i32, y: i32, action: u64, format: String, data: Vec<u8> },
}

#[derive(Clone, Debug)]
struct SurfaceEntry {
    surface: SurfaceId,
    active_buffer: Option<(BufferId, u32, u32, u32, PixelFormat)>,
    last_geometry: (i32, i32, u32, u32),
    last_visible: bool,
    last_glass_regions: Vec<WsGlassRegion>,
}

/// Client-side bridge translating `NSWindow` / `NSView` / `NSApplication`
/// operations into Poly compositor records and translating compositor events
/// back into `NSEvent`s.
#[derive(Debug)]
pub struct WindowServerBridge {
    next_surface: SurfaceId,
    next_buffer: BufferId,
    win_to_surface: BTreeMap<WindowId, SurfaceEntry>,
    surface_to_win: BTreeMap<SurfaceId, WindowId>,
    incoming: Stream<FromCompositor>,
    input: InputState,
    pub output_width: u32,
    pub output_height: u32,
    pub output_scale: u32,
    greeted: bool,
}

impl Default for WindowServerBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowServerBridge {
    pub fn new() -> Self {
        Self {
            next_surface: 1,
            next_buffer: 1,
            win_to_surface: BTreeMap::new(),
            surface_to_win: BTreeMap::new(),
            incoming: Stream::new(),
            input: InputState::new(),
            output_width: 1512,
            output_height: 982,
            output_scale: 1,
            greeted: false,
        }
    }

    /// Send the initial [`ToCompositor::Hello`] greeting once.
    pub fn connect(&mut self, pid: u32, transport: &mut impl Transport) {
        if self.greeted {
            return;
        }
        self.greeted = true;
        send_record(transport, &ToCompositor::Hello { version: VERSION, pid }, None);
    }

    /// Surface id mapped to `window`, if registered.
    pub fn surface_for(&self, window: WindowId) -> Option<SurfaceId> {
        self.win_to_surface.get(&window).map(|e| e.surface)
    }

    /// Window id mapped to `surface`, if registered.
    pub fn window_for(&self, surface: SurfaceId) -> Option<WindowId> {
        self.surface_to_win.get(&surface).copied()
    }

    /// Current modifier flags tracked from keyboard events.
    pub fn modifiers(&self) -> u64 {
        self.input.modifiers
    }

    /// Register a newly initialized `NSWindow` with the compositor.
    pub fn create_window(&mut self, window: &Window, transport: &mut impl Transport) -> SurfaceId {
        if let Some(existing) = self.win_to_surface.get(&window.id) {
            return existing.surface;
        }
        let surface = self.next_surface;
        self.next_surface = self.next_surface.wrapping_add(1).max(1);
        let framed = window_uses_poly_frame(window.style_mask);
        let scale = crate::math::round(window.backing_scale_factor()).max(1.0) as u32;
        let geom = appkit_content_to_poly_geometry(window, f64::from(self.output_height));

        self.win_to_surface.insert(
            window.id,
            SurfaceEntry {
                surface,
                active_buffer: None,
                last_geometry: geom,
                last_visible: false,
                last_glass_regions: Vec::new(),
            },
        );
        self.surface_to_win.insert(surface, window.id);

        let mut out = Vec::new();
        ToCompositor::CreateSurface { surface, style_mask: window.style_mask.0, scale, framed }.encode(&mut out);
        ToCompositor::SetGeometry { surface, x: geom.0, y: geom.1, width: geom.2, height: geom.3 }.encode(&mut out);
        if !window.title.is_empty() {
            ToCompositor::SetTitle { surface, title: window.title.clone() }.encode(&mut out);
        }
        transport.send(&out, None);
        surface
    }

    /// Send a window's updated title to the compositor.
    pub fn update_title(&mut self, window: &Window, transport: &mut impl Transport) {
        let Some(entry) = self.win_to_surface.get(&window.id) else {
            return;
        };
        send_record(transport, &ToCompositor::SetTitle { surface: entry.surface, title: window.title.clone() }, None);
    }

    /// Send a window's updated content geometry if it changed.
    pub fn update_geometry(&mut self, window: &Window, transport: &mut impl Transport) {
        let geom = appkit_content_to_poly_geometry(window, f64::from(self.output_height));
        let Some(entry) = self.win_to_surface.get_mut(&window.id) else {
            return;
        };
        if entry.last_geometry == geom {
            return;
        }
        entry.last_geometry = geom;
        send_record(
            transport,
            &ToCompositor::SetGeometry { surface: entry.surface, x: geom.0, y: geom.1, width: geom.2, height: geom.3 },
            None,
        );
    }

    /// Show or hide a window surface on the compositor.
    pub fn set_visible(&mut self, window: &Window, visible: bool, transport: &mut impl Transport) {
        let Some(entry) = self.win_to_surface.get_mut(&window.id) else {
            return;
        };
        if entry.last_visible == visible {
            return;
        }
        entry.last_visible = visible;
        send_record(transport, &ToCompositor::SetVisible { surface: entry.surface, visible }, None);
    }

    /// Update per-window menu bar titles (drawn under Poly's neutral title
    /// bar per ADR 0107).
    pub fn set_menu_bar(&mut self, window_id: WindowId, titles: Vec<String>, transport: &mut impl Transport) {
        let Some(entry) = self.win_to_surface.get(&window_id) else {
            return;
        };
        send_record(transport, &ToCompositor::SetMenuBar { surface: entry.surface, titles }, None);
    }

    /// Update cursor shape over `window_id`.
    pub fn set_cursor(&mut self, window_id: WindowId, cursor: WsCursor, transport: &mut impl Transport) {
        let Some(entry) = self.win_to_surface.get(&window_id) else {
            return;
        };
        send_record(transport, &ToCompositor::SetCursor { surface: entry.surface, cursor }, None);
    }

    /// Update per-window behind-window Liquid Glass regions if changed.
    pub fn set_glass_regions(
        &mut self,
        window_id: WindowId,
        regions: &[WsGlassRegion],
        transport: &mut impl Transport,
    ) {
        let Some(entry) = self.win_to_surface.get_mut(&window_id) else {
            return;
        };
        let clamped: Vec<WsGlassRegion> = regions.iter().take(MAX_GLASS_REGIONS).copied().collect();
        if entry.last_glass_regions == clamped {
            return;
        }
        entry.last_glass_regions = clamped.clone();
        send_record(transport, &ToCompositor::SetGlassRegions { surface: entry.surface, regions: clamped }, None);
    }

    /// Publish an `NSPasteboard` update in UTI `format` to the compositor's
    /// shared cross-world clipboard hub.
    pub fn set_pasteboard(&self, format: &str, data: &[u8], transport: &mut impl Transport) {
        if data.len() > MAX_INLINE_DATA {
            return;
        }
        send_record(
            transport,
            &ToCompositor::SetPasteboard { format: String::from(format), data: data.to_vec() },
            None,
        );
    }

    /// Notify the compositor that the general `NSPasteboard` was cleared.
    pub fn clear_pasteboard(&self, transport: &mut impl Transport) {
        send_record(transport, &ToCompositor::ClearPasteboard, None);
    }

    /// Initiate a cross-world drag session from `window_id` with native
    /// `NSDragOperation` mask `actions` and payload bytes in UTI `format`.
    pub fn start_drag(
        &self,
        window_id: WindowId,
        actions: u64,
        format: &str,
        data: &[u8],
        transport: &mut impl Transport,
    ) {
        let Some(entry) = self.win_to_surface.get(&window_id) else {
            return;
        };
        if data.len() > MAX_INLINE_DATA {
            return;
        }
        send_record(
            transport,
            &ToCompositor::StartDrag {
                surface: entry.surface,
                actions,
                format: String::from(format),
                data: data.to_vec(),
            },
            None,
        );
    }

    /// Commit a rendered `backing` frame (or partial `damage` rect) to the
    /// compositor. Alias for [`Self::flush_window`].
    pub fn commit_frame(
        &mut self,
        window: &Window,
        backing: &BackingStore,
        damage: Option<DamageRect>,
        transport: &mut impl Transport,
    ) -> Option<BufferId> {
        self.flush_window(window, backing, damage, transport)
    }

    /// Render `window` and `scene` through `poly_cg::ca_layer::LayerTree` and
    /// `poly_ct`, sync its in-window menu bar titles (ADR 0107), and commit the
    /// resulting premultiplied BGRA8 framebuffer to the compositor.
    pub fn commit_rendered_window(
        &mut self,
        window: &Window,
        scene: &crate::render::WindowRenderScene<'_>,
        transport: &mut impl Transport,
    ) -> Option<(BufferId, crate::render::RenderedFrame)> {
        let frame = crate::render::render_window_frame(window, scene)?;
        if !frame.menu_titles.is_empty() {
            self.set_menu_bar(window.id, frame.menu_titles.clone(), transport);
        }
        let buf = self.commit_frame(window, &frame.backing, Some(frame.damage), transport)?;
        Some((buf, frame))
    }

    /// Commit `backing` pixels (or just `damage`) to the compositor.
    /// Attaches a new shared-memory buffer if none is attached or if the
    /// dimensions/stride/format changed.
    pub fn flush_window(
        &mut self,
        window: &Window,
        backing: &BackingStore,
        damage: Option<DamageRect>,
        transport: &mut impl Transport,
    ) -> Option<BufferId> {
        let rect = damage
            .unwrap_or_else(|| DamageRect::full(backing.width, backing.height))
            .clamp(backing.width, backing.height);
        if rect.is_empty() {
            return None;
        }
        let next_buf_id = &mut self.next_buffer;
        let entry = self.win_to_surface.get_mut(&window.id)?;
        let need_attach = match entry.active_buffer {
            Some((_, w, h, s, f)) => {
                w != backing.width || h != backing.height || s != backing.stride || f != backing.format
            }
            None => true,
        };
        let buffer = if need_attach {
            let id = *next_buf_id;
            *next_buf_id = next_buf_id.wrapping_add(1).max(1);
            let mut bytes = Vec::new();
            ToCompositor::AttachBuffer {
                surface: entry.surface,
                buffer: id,
                width: backing.width,
                height: backing.height,
                stride: backing.stride,
                format: backing.format,
                shm_len: backing.pixels.len() as u32,
            }
            .encode(&mut bytes);
            transport.send(&bytes, Some(ShmOffer { buffer: id, bytes: &backing.pixels }));
            entry.active_buffer = Some((id, backing.width, backing.height, backing.stride, backing.format));
            id
        } else {
            entry.active_buffer?.0
        };

        let mut bytes = Vec::new();
        let dmg = if need_attach { DamageRect::full(backing.width, backing.height) } else { rect };
        ToCompositor::CommitDamage {
            surface: entry.surface,
            buffer,
            x: dmg.x,
            y: dmg.y,
            width: dmg.width,
            height: dmg.height,
        }
        .encode(&mut bytes);
        transport.send(&bytes, Some(ShmOffer { buffer, bytes: &backing.pixels }));
        Some(buffer)
    }

    /// Run `displayIfNeeded` over `root_view`'s subtree, union dirty rects,
    /// and flush the combined backing damage to the compositor.
    pub fn display_if_needed(
        &mut self,
        window: &Window,
        views: &mut ViewTree,
        root_view: ViewId,
        backing: &BackingStore,
        transport: &mut impl Transport,
    ) -> Option<DamageRect> {
        let content_h = window.content_rect_for_frame_rect(window.frame).size.height;
        let scale = window.backing_scale_factor();
        let mut combined = DamageRect::default();
        for view_id in views.draw_order(root_view) {
            let dirty = views.get_mut(view_id).and_then(|v| v.display_if_needed());
            if let Some(local_rect) = dirty {
                let win_rect =
                    if view_id == root_view { local_rect } else { views.convert_rect(local_rect, view_id, None) };
                let px = appkit_dirty_rect_to_backing(win_rect, content_h, scale, backing.width, backing.height);
                combined = combined.union(px);
            }
        }
        if combined.is_empty() {
            return None;
        }
        self.flush_window(window, backing, Some(combined), transport)?;
        Some(combined)
    }

    /// Destroy the compositor surface associated with `window_id`.
    pub fn close_window(&mut self, window_id: WindowId, transport: &mut impl Transport) {
        let Some(entry) = self.win_to_surface.remove(&window_id) else {
            return;
        };
        self.surface_to_win.remove(&entry.surface);
        send_record(transport, &ToCompositor::DestroySurface { surface: entry.surface }, None);
    }

    /// Drain incoming [`FromCompositor`] records from `transport`, translate
    /// input into `NSEvent`s queued on `app`, and apply focus/resize/close
    /// transitions to `windows`.
    pub fn poll_events(
        &mut self,
        app: &mut Application,
        windows: &mut BTreeMap<WindowId, Window>,
        transport: &mut impl Transport,
    ) -> Vec<BridgeNotification> {
        let mut rx = Vec::new();
        transport.recv(&mut rx);
        if !rx.is_empty() {
            self.incoming.push(&rx);
        }

        let mut notes = Vec::new();
        while let Some(rec) = self.incoming.next_record() {
            let Ok(rec) = rec else { continue };
            match rec {
                FromCompositor::Welcome { version: _, width, height, scale } => {
                    self.output_width = width;
                    self.output_height = height;
                    self.output_scale = scale.max(1);
                    notes.push(BridgeNotification::Connected { width, height, scale: self.output_scale });
                }
                FromCompositor::PointerMotion { surface, x, y, time_ms } => {
                    if let Some((win_id, content_h)) = self.lookup_window_height(surface, windows) {
                        let ev = self.input.translate_motion(x, y, content_h, win_id.0, time_ms);
                        app.post_event(ev, false);
                    }
                }
                FromCompositor::PointerButton { surface, x, y, button, pressed, time_ms } => {
                    if let Some((win_id, content_h)) = self.lookup_window_height(surface, windows) {
                        let ev = self.input.translate_button(x, y, button, pressed, content_h, win_id.0, time_ms);
                        app.post_event(ev, false);
                    }
                }
                FromCompositor::PointerLeave { surface, x, y, time_ms } => {
                    if let Some((win_id, content_h)) = self.lookup_window_height(surface, windows) {
                        let ev = self.input.translate_leave(x, y, content_h, win_id.0, time_ms);
                        app.post_event(ev, false);
                    }
                }
                FromCompositor::Scroll { surface, horizontal, vertical, time_ms } => {
                    if let Some(win_id) = self.window_for(surface) {
                        let ev = self.input.translate_scroll(horizontal, vertical, win_id.0, time_ms);
                        app.post_event(ev, false);
                    }
                }
                FromCompositor::Key { surface, evdev_code, pressed, time_ms } => {
                    let win_id = self.window_for(surface).or(app.key_window).unwrap_or(WindowId(0));
                    let ev = self.input.translate_key(evdev_code, pressed, win_id.0, time_ms);
                    app.post_event(ev, false);
                }
                FromCompositor::Focus { surface, focused } => {
                    if let Some(win_id) = self.window_for(surface)
                        && let Some(win) = windows.get_mut(&win_id)
                    {
                        if focused {
                            if app.activation_policy != ActivationPolicy::Prohibited && win.can_become_key_window() {
                                if !win.key {
                                    win.key = true;
                                    win.events.push(crate::window::WindowEvent::DidBecomeKey);
                                }
                                app.key_window = Some(win_id);
                                if win.can_become_main_window(app.activation_policy) {
                                    if !win.main {
                                        win.main = true;
                                        win.events.push(crate::window::WindowEvent::DidBecomeMain);
                                    }
                                    app.main_window = Some(win_id);
                                }
                                app.is_active = true;
                            }
                        } else {
                            if win.key {
                                win.key = false;
                                win.events.push(crate::window::WindowEvent::DidResignKey);
                            }
                            if app.key_window == Some(win_id) {
                                app.key_window = None;
                            }
                            if win.main {
                                win.main = false;
                                win.events.push(crate::window::WindowEvent::DidResignMain);
                            }
                            if app.main_window == Some(win_id) {
                                app.main_window = None;
                            }
                        }
                        notes.push(BridgeNotification::FocusChanged { window: win_id, focused });
                    }
                }
                FromCompositor::CloseRequested { surface } => {
                    if let Some(win_id) = self.window_for(surface)
                        && let Some(win) = windows.get_mut(&win_id)
                    {
                        if win.perform_close(|_| true) {
                            if app.key_window == Some(win_id) {
                                app.key_window = None;
                            }
                            if app.main_window == Some(win_id) {
                                app.main_window = None;
                            }
                            self.close_window(win_id, transport);
                            notes.push(BridgeNotification::Closed { window: win_id });
                        } else {
                            notes.push(BridgeNotification::CloseVetoed { window: win_id });
                        }
                    }
                }
                FromCompositor::Resize { surface, width, height } => {
                    if let Some(win_id) = self.window_for(surface)
                        && let Some(win) = windows.get_mut(&win_id)
                    {
                        let new_size = Size::new(f64::from(width), f64::from(height));
                        win.set_content_size(new_size);
                        let geom = appkit_content_to_poly_geometry(win, f64::from(self.output_height));
                        if let Some(entry) = self.win_to_surface.get_mut(&win_id) {
                            entry.last_geometry = geom;
                        }
                        notes.push(BridgeNotification::Resized { window: win_id, content_size: new_size });
                    }
                }
                FromCompositor::BufferReleased { buffer } => {
                    notes.push(BridgeNotification::BufferReleased { buffer });
                }
                FromCompositor::PasteboardUpdated { format, data } => {
                    notes.push(BridgeNotification::PasteboardUpdated { format, data });
                }
                FromCompositor::PasteboardCleared => {
                    notes.push(BridgeNotification::PasteboardCleared);
                }
                FromCompositor::DragEnter { surface, x, y, actions, formats } => {
                    if let Some(window) = self.window_for(surface) {
                        notes.push(BridgeNotification::DragEnter { window, x, y, actions, formats });
                    }
                }
                FromCompositor::DragMotion { surface, x, y, actions } => {
                    if let Some(window) = self.window_for(surface) {
                        notes.push(BridgeNotification::DragMotion { window, x, y, actions });
                    }
                }
                FromCompositor::DragLeave { surface } => {
                    if let Some(window) = self.window_for(surface) {
                        notes.push(BridgeNotification::DragLeave { window });
                    }
                }
                FromCompositor::DragDrop { surface, x, y, action, format, data } => {
                    if let Some(window) = self.window_for(surface) {
                        notes.push(BridgeNotification::DragDrop { window, x, y, action, format, data });
                    }
                }
            }
        }
        notes
    }

    fn lookup_window_height(
        &self,
        surface: SurfaceId,
        windows: &BTreeMap<WindowId, Window>,
    ) -> Option<(WindowId, f64)> {
        let win_id = self.window_for(surface)?;
        let win = windows.get(&win_id)?;
        Some((win_id, win.content_rect_for_frame_rect(win.frame).size.height))
    }
}

fn send_record(transport: &mut impl Transport, rec: &ToCompositor, shm: Option<ShmOffer<'_>>) {
    let mut bytes = Vec::new();
    rec.encode(&mut bytes);
    transport.send(&bytes, shm);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::PASTEBOARD_TYPE_FILE_URL;
    use crate::geometry::Rect as AppRect;
    use crate::screen::Screen;
    use crate::window::{BackingStoreType, Window, WindowId, WindowStyleMask};

    struct Loopback {
        to_comp: Vec<u8>,
        to_app: Vec<u8>,
    }

    impl Transport for Loopback {
        fn send(&mut self, bytes: &[u8], _shm: Option<ShmOffer<'_>>) -> bool {
            self.to_comp.extend_from_slice(bytes);
            true
        }

        fn recv(&mut self, out: &mut Vec<u8>) -> usize {
            let n = self.to_app.len();
            out.append(&mut self.to_app);
            n
        }
    }

    #[test]
    fn pasteboard_and_drag_wire_records_round_trip() {
        let mut bridge = WindowServerBridge::new();
        let mut app = Application::new();
        let mut windows = BTreeMap::new();
        let mut transport = Loopback { to_comp: Vec::new(), to_app: Vec::new() };

        let screen = Screen {
            frame: AppRect::new(0.0, 0.0, 800.0, 600.0),
            visible_frame: AppRect::new(0.0, 0.0, 800.0, 576.0),
            backing_scale_factor: 1.0,
            ..Screen::main_default()
        };
        let win = Window::new(
            WindowId(1),
            AppRect::new(0.0, 0.0, 200.0, 100.0),
            WindowStyleMask::new(WindowStyleMask::TITLED),
            BackingStoreType::Buffered,
            false,
            screen,
        );
        let sid = bridge.create_window(&win, &mut transport);
        windows.insert(win.id, win);
        transport.to_comp.clear();

        bridge.set_pasteboard(PASTEBOARD_TYPE_FILE_URL, b"file:///Users/alice/a.txt", &mut transport);
        bridge.clear_pasteboard(&mut transport);
        bridge.start_drag(WindowId(1), 1, PASTEBOARD_TYPE_FILE_URL, b"file:///Users/alice/b.txt", &mut transport);

        let mut to_stream = Stream::<ToCompositor>::new();
        to_stream.push(&transport.to_comp);
        assert_eq!(
            to_stream.next_record(),
            Some(Ok(ToCompositor::SetPasteboard {
                format: String::from(PASTEBOARD_TYPE_FILE_URL),
                data: b"file:///Users/alice/a.txt".to_vec(),
            }))
        );
        assert_eq!(to_stream.next_record(), Some(Ok(ToCompositor::ClearPasteboard)));
        assert_eq!(
            to_stream.next_record(),
            Some(Ok(ToCompositor::StartDrag {
                surface: sid,
                actions: 1,
                format: String::from(PASTEBOARD_TYPE_FILE_URL),
                data: b"file:///Users/alice/b.txt".to_vec(),
            }))
        );

        transport.to_app = encode_all(&[
            FromCompositor::PasteboardUpdated {
                format: String::from(PASTEBOARD_TYPE_FILE_URL),
                data: b"file:///Users/alice/c.txt".to_vec(),
            },
            FromCompositor::PasteboardCleared,
            FromCompositor::DragEnter {
                surface: sid,
                x: 5,
                y: 6,
                actions: 1,
                formats: vec![String::from(PASTEBOARD_TYPE_FILE_URL)],
            },
            FromCompositor::DragMotion { surface: sid, x: 7, y: 8, actions: 16 },
            FromCompositor::DragDrop {
                surface: sid,
                x: 7,
                y: 8,
                action: 16,
                format: String::from(PASTEBOARD_TYPE_FILE_URL),
                data: b"file:///Users/alice/d.txt".to_vec(),
            },
            FromCompositor::DragLeave { surface: sid },
        ]);

        let notes = bridge.poll_events(&mut app, &mut windows, &mut transport);
        assert_eq!(
            notes,
            vec![
                BridgeNotification::PasteboardUpdated {
                    format: String::from(PASTEBOARD_TYPE_FILE_URL),
                    data: b"file:///Users/alice/c.txt".to_vec(),
                },
                BridgeNotification::PasteboardCleared,
                BridgeNotification::DragEnter {
                    window: WindowId(1),
                    x: 5,
                    y: 6,
                    actions: 1,
                    formats: vec![String::from(PASTEBOARD_TYPE_FILE_URL)],
                },
                BridgeNotification::DragMotion { window: WindowId(1), x: 7, y: 8, actions: 16 },
                BridgeNotification::DragDrop {
                    window: WindowId(1),
                    x: 7,
                    y: 8,
                    action: 16,
                    format: String::from(PASTEBOARD_TYPE_FILE_URL),
                    data: b"file:///Users/alice/d.txt".to_vec(),
                },
                BridgeNotification::DragLeave { window: WindowId(1) },
            ]
        );
    }

    #[test]
    fn glass_regions_wire_round_trip_and_dedup() {
        let screen = Screen::main_default();
        let mut transport = Loopback { to_comp: Vec::new(), to_app: Vec::new() };
        let mut bridge = WindowServerBridge::new();
        let win = Window::new(
            WindowId(1),
            AppRect::new(0.0, 0.0, 400.0, 300.0),
            WindowStyleMask::new(WindowStyleMask::TITLED | WindowStyleMask::FULL_SIZE_CONTENT_VIEW),
            BackingStoreType::Buffered,
            false,
            screen,
        );
        let sid = bridge.create_window(&win, &mut transport);
        transport.to_comp.clear();

        let regions = vec![
            WsGlassRegion::preset(0, 0, 400, 40, WsGlassStyle::Titlebar, 14, false),
            WsGlassRegion::preset(16, 60, 180, 120, WsGlassStyle::Clear, 16, true),
        ];
        bridge.set_glass_regions(WindowId(1), &regions, &mut transport);
        let sent_len = transport.to_comp.len();
        assert!(sent_len > 0);
        // Identical regions are deduplicated (no duplicate wire traffic).
        bridge.set_glass_regions(WindowId(1), &regions, &mut transport);
        assert_eq!(transport.to_comp.len(), sent_len);

        let mut stream = Stream::<ToCompositor>::new();
        stream.push(&transport.to_comp);
        assert_eq!(stream.next_record(), Some(Ok(ToCompositor::SetGlassRegions { surface: sid, regions })));
        assert_eq!(stream.next_record(), None);
    }
}
