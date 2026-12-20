//! Host-testable DirectComposition visual tree and software compositor (`DCompDevice`,
//! `DCompTarget`, `DCompVisual`, `DCompSurface`, `DCompSwapChain`).
//!
//! Works in `#![no_std]` with `alloc` and zero third-party dependencies. Validation rules come from
//! [`crate::dcomp`]; constants and struct layouts come from public SDK headers (`dcomp.h`,
//! `dcomptypes.h`, `dxgiformat.h`, `winerror.h`).

use alloc::vec::Vec;

use crate::dcomp::{
    DCOMPOSITION_ERROR_SURFACE_NOT_BEING_RENDERED, DCOMPOSITION_ERROR_WINDOW_ALREADY_COMPOSED, check_begin_draw_rect,
    check_finite, check_surface,
};
use crate::hr::*;

/// `DXGI_ERROR_DEVICE_REMOVED` (`winerror.h`).
pub const DXGI_ERROR_DEVICE_REMOVED: HRESULT = 0x887A_0005u32 as i32;

/// Unique handle to a [`DCompTarget`] inside a [`DCompDevice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TargetId(pub u64);

/// Unique handle to a [`DCompVisual`] inside a [`DCompDevice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VisualId(pub u64);

/// Unique handle to a [`DCompSurface`] inside a [`DCompDevice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceId(pub u64);

/// Unique handle to a [`DCompSwapChain`] registered with a [`DCompDevice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SwapChainId(pub u64);

/// Subset of `DXGI_FORMAT` supported by software compositing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// `DXGI_FORMAT_B8G8R8A8_UNORM` (87).
    B8G8R8A8,
    /// `DXGI_FORMAT_R8G8B8A8_UNORM` (28).
    R8G8B8A8,
}

impl PixelFormat {
    pub fn from_dxgi(dxgi: u32) -> Option<Self> {
        match dxgi {
            87 => Some(Self::B8G8R8A8),
            28 => Some(Self::R8G8B8A8),
            _ => None,
        }
    }

    pub const fn dxgi(self) -> u32 {
        match self {
            Self::B8G8R8A8 => 87,
            Self::R8G8B8A8 => 28,
        }
    }

    pub const fn bpp(self) -> usize {
        4
    }
}

/// `DXGI_ALPHA_MODE` values accepted by DirectComposition surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaMode {
    /// `DXGI_ALPHA_MODE_UNSPECIFIED` (0) — treated as premultiplied.
    Unspecified,
    /// `DXGI_ALPHA_MODE_PREMULTIPLIED` (1).
    Premultiplied,
    /// `DXGI_ALPHA_MODE_IGNORE` (3) — alpha channel forced to 255.
    Ignore,
}

impl AlphaMode {
    pub fn from_dxgi(dxgi: u32) -> Option<Self> {
        match dxgi {
            0 => Some(Self::Unspecified),
            1 => Some(Self::Premultiplied),
            3 => Some(Self::Ignore),
            _ => None,
        }
    }

    pub const fn dxgi(self) -> u32 {
        match self {
            Self::Unspecified => 0,
            Self::Premultiplied => 1,
            Self::Ignore => 3,
        }
    }
}

/// `DCOMPOSITION_COMPOSITE_MODE` (`dcomptypes.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CompositeMode {
    #[default]
    Inherit = -1,
    SourceOver = 0,
    DestinationInvert = 1,
    MinBlend = 2,
}

impl CompositeMode {
    pub fn from_i32(v: i32) -> Option<Self> {
        match v {
            -1 => Some(Self::Inherit),
            0 => Some(Self::SourceOver),
            1 => Some(Self::DestinationInvert),
            2 => Some(Self::MinBlend),
            _ => None,
        }
    }
}

/// `DCOMPOSITION_BITMAP_INTERPOLATION_MODE` (`dcomptypes.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum InterpMode {
    #[default]
    Inherit = -1,
    Nearest = 0,
    Linear = 1,
}

impl InterpMode {
    pub fn from_i32(v: i32) -> Option<Self> {
        match v {
            -1 => Some(Self::Inherit),
            0 => Some(Self::Nearest),
            1 => Some(Self::Linear),
            _ => None,
        }
    }
}

/// Floating-point rectangle (`D2D_RECT_F`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl RectF {
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self { left, top, right, bottom }
    }

    pub const fn from_array(r: [f32; 4]) -> Self {
        Self { left: r[0], top: r[1], right: r[2], bottom: r[3] }
    }

    pub fn is_finite(self) -> bool {
        self.left.is_finite() && self.top.is_finite() && self.right.is_finite() && self.bottom.is_finite()
    }

    pub fn is_empty(self) -> bool {
        !self.is_finite() || self.right <= self.left || self.bottom <= self.top
    }

    pub fn intersect(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    /// Clip to pixel bounds `[0..fb_w) x [0..fb_h)`.
    pub fn to_pixel_rect(self, fb_w: u32, fb_h: u32) -> RectI {
        if self.is_empty() {
            return RectI::EMPTY;
        }
        let l = clamp_to_i32(floor_f32(self.left)).clamp(0, fb_w as i32);
        let t = clamp_to_i32(floor_f32(self.top)).clamp(0, fb_h as i32);
        let r = clamp_to_i32(ceil_f32(self.right)).clamp(0, fb_w as i32);
        let b = clamp_to_i32(ceil_f32(self.bottom)).clamp(0, fb_h as i32);
        if r <= l || b <= t { RectI::EMPTY } else { RectI { left: l, top: t, right: r, bottom: b } }
    }
}

/// Integer pixel rectangle (half-open `[left, right) x [top, bottom)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RectI {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectI {
    pub const EMPTY: Self = Self { left: 0, top: 0, right: 0, bottom: 0 };

    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { left, top, right, bottom }
    }

    pub const fn is_empty(self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    pub fn intersect(self, other: Self) -> Self {
        let r = Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        if r.is_empty() { Self::EMPTY } else { r }
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

/// 2D affine matrix (`D2D_MATRIX_3X2_F`), row-vector convention:
/// `x' = m11 * x + m21 * y + dx`, `y' = m12 * x + m22 * y + dy`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix3x2 {
    pub m11: f32,
    pub m12: f32,
    pub m21: f32,
    pub m22: f32,
    pub dx: f32,
    pub dy: f32,
}

impl Default for Matrix3x2 {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Matrix3x2 {
    pub const IDENTITY: Self = Self { m11: 1.0, m12: 0.0, m21: 0.0, m22: 1.0, dx: 0.0, dy: 0.0 };

    pub const fn from_array(m: [f32; 6]) -> Self {
        Self { m11: m[0], m12: m[1], m21: m[2], m22: m[3], dx: m[4], dy: m[5] }
    }

    pub const fn to_array(self) -> [f32; 6] {
        [self.m11, self.m12, self.m21, self.m22, self.dx, self.dy]
    }

    pub const fn translation(tx: f32, ty: f32) -> Self {
        Self { m11: 1.0, m12: 0.0, m21: 0.0, m22: 1.0, dx: tx, dy: ty }
    }

    pub const fn scale(sx: f32, sy: f32) -> Self {
        Self { m11: sx, m12: 0.0, m21: 0.0, m22: sy, dx: 0.0, dy: 0.0 }
    }

    pub fn is_finite(self) -> bool {
        self.m11.is_finite()
            && self.m12.is_finite()
            && self.m21.is_finite()
            && self.m22.is_finite()
            && self.dx.is_finite()
            && self.dy.is_finite()
    }

    /// Compose `self` followed by `next` (`p -> p * self * next`).
    pub fn then(self, next: Self) -> Self {
        Self {
            m11: self.m11 * next.m11 + self.m12 * next.m21,
            m12: self.m11 * next.m12 + self.m12 * next.m22,
            m21: self.m21 * next.m11 + self.m22 * next.m21,
            m22: self.m21 * next.m12 + self.m22 * next.m22,
            dx: self.dx * next.m11 + self.dy * next.m21 + next.dx,
            dy: self.dx * next.m12 + self.dy * next.m22 + next.dy,
        }
    }

    pub fn determinant(self) -> f32 {
        self.m11 * self.m22 - self.m12 * self.m21
    }

    pub fn inverse(self) -> Option<Self> {
        if !self.is_finite() {
            return None;
        }
        let det = self.determinant();
        if !det.is_finite() || det.abs() < 1e-8 {
            return None;
        }
        let inv = 1.0 / det;
        let m11 = self.m22 * inv;
        let m12 = -self.m12 * inv;
        let m21 = -self.m21 * inv;
        let m22 = self.m11 * inv;
        let dx = -(self.dx * m11 + self.dy * m21);
        let dy = -(self.dx * m12 + self.dy * m22);
        let out = Self { m11, m12, m21, m22, dx, dy };
        out.is_finite().then_some(out)
    }

    pub fn transform_point(self, x: f32, y: f32) -> (f32, f32) {
        (self.m11 * x + self.m21 * y + self.dx, self.m12 * x + self.m22 * y + self.dy)
    }

    /// Axis-aligned bounding box of transforming `[0, w] x [0, h]`.
    pub fn transform_bounds(self, w: f32, h: f32) -> RectF {
        let p0 = self.transform_point(0.0, 0.0);
        let p1 = self.transform_point(w, 0.0);
        let p2 = self.transform_point(0.0, h);
        let p3 = self.transform_point(w, h);
        RectF {
            left: p0.0.min(p1.0).min(p2.0).min(p3.0),
            top: p0.1.min(p1.1).min(p2.1).min(p3.1),
            right: p0.0.max(p1.0).max(p2.0).max(p3.0),
            bottom: p0.1.max(p1.1).max(p2.1).max(p3.1),
        }
    }
}

/// Content attached to a [`DCompVisual`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DCompContent {
    #[default]
    None,
    Surface(SurfaceId),
    SwapChain(SwapChainId),
}

/// `DCOMPOSITION_FRAME_STATISTICS` (`dcomptypes.h`, 40 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DCompFrameStats {
    pub last_frame_time: i64,
    pub current_composition_rate_num: u32,
    pub current_composition_rate_den: u32,
    pub current_time: i64,
    pub time_frequency: i64,
    pub next_estimated_frame_time: i64,
}

const _: () = assert!(core::mem::size_of::<DCompFrameStats>() == 40);

impl DCompFrameStats {
    pub fn compute(now_qpc: i64, freq_qpc: i64, last_time: i64, refresh_hz: u32) -> Self {
        let freq = if freq_qpc > 0 { freq_qpc } else { 10_000_000 };
        let hz = refresh_hz.max(1);
        let current = last_time.max(now_qpc);
        let step = (freq / i64::from(hz)).max(1);
        Self {
            last_frame_time: current,
            current_composition_rate_num: hz,
            current_composition_rate_den: 1,
            current_time: current,
            time_frequency: freq,
            next_estimated_frame_time: current.saturating_add(step),
        }
    }

    pub fn to_bytes(self) -> [u8; 40] {
        let mut b = [0u8; 40];
        b[0..8].copy_from_slice(&self.last_frame_time.to_le_bytes());
        b[8..12].copy_from_slice(&self.current_composition_rate_num.to_le_bytes());
        b[12..16].copy_from_slice(&self.current_composition_rate_den.to_le_bytes());
        b[16..24].copy_from_slice(&self.current_time.to_le_bytes());
        b[24..32].copy_from_slice(&self.time_frequency.to_le_bytes());
        b[32..40].copy_from_slice(&self.next_estimated_frame_time.to_le_bytes());
        b
    }
}

/// A DirectComposition surface (`IDCompositionSurface` / `IDCompositionVirtualSurface`).
#[derive(Clone, Debug)]
pub struct DCompSurface {
    pub id: SurfaceId,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub alpha: u32,
    pub virt: bool,
    pub huge: bool,
    pub drawing: bool,
    pub drawn_full: bool,
    pub dirty: bool,
    /// Optional software pixel buffer (4 bytes per pixel, only allocated when pixels are written).
    pub pixels: Vec<u8>,
}

impl DCompSurface {
    pub fn begin_draw(&mut self, rect: Option<[i32; 4]>) -> Result<(), HRESULT> {
        check_begin_draw_rect(rect, self.width, self.height, self.drawn_full)?;
        if rect.is_none() {
            self.drawn_full = true;
        }
        self.drawing = true;
        Ok(())
    }

    pub fn end_draw(&mut self) -> Result<(), HRESULT> {
        if !self.drawing {
            return Err(DCOMPOSITION_ERROR_SURFACE_NOT_BEING_RENDERED);
        }
        self.drawing = false;
        self.dirty = true;
        Ok(())
    }

    pub fn resize(&mut self, w: u32, h: u32) -> Result<bool, HRESULT> {
        if !self.virt {
            return Err(E_INVALIDARG);
        }
        let huge = check_surface(w, h, self.format, self.alpha, true, true)?;
        self.width = w;
        self.height = h;
        self.huge |= huge;
        self.drawn_full = false;
        self.dirty = true;
        if !self.pixels.is_empty() {
            let need = (w as usize).saturating_mul(h as usize).saturating_mul(4);
            if need <= (16usize << 20) {
                self.pixels.resize(need, 0);
            } else {
                self.pixels.clear();
            }
        }
        Ok(huge)
    }

    /// Write packed 4-bpp pixels into `rect` (or the whole surface when `rect` is `None`).
    pub fn write_pixels(&mut self, rect: Option<RectI>, src: &[u8]) -> Result<(), HRESULT> {
        let Some(fmt) = PixelFormat::from_dxgi(self.format) else {
            return Err(E_INVALIDARG);
        };
        let bpp = fmt.bpp();
        let w = self.width as usize;
        let h = self.height as usize;
        let dst_rect = match rect {
            None => RectI::new(0, 0, self.width as i32, self.height as i32),
            Some(r) => r.intersect(RectI::new(0, 0, self.width as i32, self.height as i32)),
        };
        if dst_rect.is_empty() {
            return Ok(());
        }
        let rw = (dst_rect.right - dst_rect.left) as usize;
        let rh = (dst_rect.bottom - dst_rect.top) as usize;
        if src.len() < rw.saturating_mul(rh).saturating_mul(bpp) {
            return Err(E_INVALIDARG);
        }
        let need = w.saturating_mul(h).saturating_mul(bpp);
        if self.pixels.len() != need {
            self.pixels.clear();
            self.pixels.resize(need, 0);
        }
        let row_bytes = rw * bpp;
        for row in 0..rh {
            let dy = dst_rect.top as usize + row;
            let dst_off = (dy * w + dst_rect.left as usize) * bpp;
            let src_off = row * row_bytes;
            self.pixels[dst_off..dst_off + row_bytes].copy_from_slice(&src[src_off..src_off + row_bytes]);
        }
        if rect.is_none() {
            self.drawn_full = true;
        }
        self.dirty = true;
        Ok(())
    }

    fn buffer_view(&self) -> Option<PixelBuffer<'_>> {
        let format = PixelFormat::from_dxgi(self.format)?;
        let alpha = AlphaMode::from_dxgi(self.alpha)?;
        let need = (self.width as usize).checked_mul(self.height as usize)?.checked_mul(4)?;
        if self.pixels.len() < need || self.width == 0 || self.height == 0 {
            return None;
        }
        Some(PixelBuffer { width: self.width, height: self.height, format, alpha, data: &self.pixels[..need] })
    }
}

/// Software-accessible front buffer of a DXGI composition swap chain.
#[derive(Clone, Debug)]
pub struct DCompSwapChain {
    pub id: SwapChainId,
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub alpha: AlphaMode,
    pub present_count: u64,
    pub dirty: bool,
    pub pixels: Vec<u8>,
}

impl DCompSwapChain {
    pub fn buffer_view(&self) -> Option<PixelBuffer<'_>> {
        let need = (self.width as usize).checked_mul(self.height as usize)?.checked_mul(4)?;
        if self.pixels.len() < need || self.width == 0 || self.height == 0 {
            return None;
        }
        Some(PixelBuffer {
            width: self.width,
            height: self.height,
            format: self.format,
            alpha: self.alpha,
            data: &self.pixels[..need],
        })
    }
}

/// A node in a DirectComposition visual tree.
#[derive(Clone, Debug)]
pub struct DCompVisual {
    pub id: VisualId,
    pub offset_x: f32,
    pub offset_y: f32,
    pub offset_z: f32,
    pub opacity: f32,
    pub visible: bool,
    pub transform: Matrix3x2,
    pub clip: Option<RectF>,
    pub composite_mode: CompositeMode,
    pub interp_mode: InterpMode,
    pub content: DCompContent,
    pub parent: Option<VisualId>,
    pub children: Vec<VisualId>,
    pub dirty: bool,
}

impl DCompVisual {
    fn new(id: VisualId) -> Self {
        Self {
            id,
            offset_x: 0.0,
            offset_y: 0.0,
            offset_z: 0.0,
            opacity: 1.0,
            visible: true,
            transform: Matrix3x2::IDENTITY,
            clip: None,
            composite_mode: CompositeMode::Inherit,
            interp_mode: InterpMode::Inherit,
            content: DCompContent::None,
            parent: None,
            children: Vec::new(),
            dirty: true,
        }
    }
}

/// A DirectComposition HWND target (`IDCompositionTarget`).
#[derive(Clone, Debug)]
pub struct DCompTarget {
    pub id: TargetId,
    pub hwnd: usize,
    pub topmost: bool,
    pub root: Option<VisualId>,
    pub committed_root: Option<VisualId>,
    pub dirty: bool,
    pub committed: bool,
    pub bound_swap_chains: Vec<SwapChainId>,
}

/// Result of [`DCompDevice::commit`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommitReport {
    pub commit_id: u64,
    pub committed_targets: usize,
    /// `(hwnd, swap_chain_id)` pairs in z-order across all targets.
    pub bound_swap_chains: Vec<(usize, SwapChainId)>,
}

/// Host-testable DirectComposition device owning targets, visuals, surfaces, and swap chains.
#[derive(Debug, Default)]
pub struct DCompDevice {
    next_id: u64,
    poisoned: bool,
    removed: bool,
    commit_id: u64,
    completed_commit: u64,
    last_frame_time: i64,
    refresh_hz: u32,
    targets: Vec<DCompTarget>,
    visuals: Vec<DCompVisual>,
    surfaces: Vec<DCompSurface>,
    swap_chains: Vec<DCompSwapChain>,
}

impl DCompDevice {
    pub fn new() -> Self {
        Self { next_id: 1, refresh_hz: 60, ..Self::default() }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    pub fn is_removed(&self) -> bool {
        self.removed
    }

    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    pub fn mark_poisoned(&mut self) {
        self.poisoned = true;
    }

    pub fn commit_count(&self) -> u64 {
        self.commit_id
    }

    pub fn completed_commit(&self) -> u64 {
        self.completed_commit
    }

    pub fn set_refresh_hz(&mut self, hz: u32) {
        self.refresh_hz = hz.max(1);
    }

    pub fn has_active_target(&self, hwnd: usize) -> bool {
        self.targets.iter().any(|t| t.committed && (hwnd == 0 || t.hwnd == hwnd))
    }

    pub fn create_target(&mut self, hwnd: usize, topmost: bool) -> Result<TargetId, HRESULT> {
        if self.targets.iter().any(|t| t.hwnd == hwnd && t.topmost == topmost) {
            return Err(DCOMPOSITION_ERROR_WINDOW_ALREADY_COMPOSED);
        }
        let id = TargetId(self.alloc_id());
        self.targets.push(DCompTarget {
            id,
            hwnd,
            topmost,
            root: None,
            committed_root: None,
            dirty: true,
            committed: false,
            bound_swap_chains: Vec::new(),
        });
        Ok(id)
    }

    pub fn drop_target(&mut self, id: TargetId) {
        self.targets.retain(|t| t.id != id);
    }

    pub fn set_root(&mut self, target: TargetId, root: Option<VisualId>) -> Result<(), HRESULT> {
        let Some(t) = self.targets.iter_mut().find(|t| t.id == target) else {
            return Err(E_INVALIDARG);
        };
        t.root = root;
        t.dirty = true;
        Ok(())
    }

    pub fn target(&self, id: TargetId) -> Option<&DCompTarget> {
        self.targets.iter().find(|t| t.id == id)
    }

    pub fn create_visual(&mut self) -> VisualId {
        let id = VisualId(self.alloc_id());
        self.visuals.push(DCompVisual::new(id));
        id
    }

    pub fn drop_visual(&mut self, id: VisualId) {
        // Clear parent link on removed visual's children.
        if let Some(pos) = self.visuals.iter().position(|v| v.id == id) {
            let children = self.visuals.remove(pos).children;
            for c in children {
                if let Some(cv) = self.visuals.iter_mut().find(|v| v.id == c) {
                    cv.parent = None;
                }
            }
        }
        for v in &mut self.visuals {
            v.children.retain(|&c| c != id);
        }
        for t in &mut self.targets {
            if t.root == Some(id) {
                t.root = None;
                t.dirty = true;
            }
            if t.committed_root == Some(id) {
                t.committed_root = None;
            }
        }
    }

    pub fn visual(&self, id: VisualId) -> Option<&DCompVisual> {
        self.visuals.iter().find(|v| v.id == id)
    }

    fn visual_mut(&mut self, id: VisualId) -> Result<&mut DCompVisual, HRESULT> {
        self.visuals.iter_mut().find(|v| v.id == id).ok_or(E_INVALIDARG)
    }

    pub fn set_offset_x(&mut self, id: VisualId, value: f32) -> Result<(), HRESULT> {
        check_finite(value)?;
        let v = self.visual_mut(id)?;
        v.offset_x = value;
        v.dirty = true;
        Ok(())
    }

    pub fn set_offset_y(&mut self, id: VisualId, value: f32) -> Result<(), HRESULT> {
        check_finite(value)?;
        let v = self.visual_mut(id)?;
        v.offset_y = value;
        v.dirty = true;
        Ok(())
    }

    pub fn set_offset_z(&mut self, id: VisualId, value: f32) -> Result<(), HRESULT> {
        check_finite(value)?;
        let v = self.visual_mut(id)?;
        v.offset_z = value;
        v.dirty = true;
        Ok(())
    }

    /// Note: Windows does not range-check opacity (only rejects NaN/Inf); compositing clamps to
    /// `0.0..=1.0`.
    pub fn set_opacity(&mut self, id: VisualId, value: f32) -> Result<(), HRESULT> {
        check_finite(value)?;
        let v = self.visual_mut(id)?;
        v.opacity = value;
        v.dirty = true;
        Ok(())
    }

    pub fn set_visible(&mut self, id: VisualId, visible: bool) -> Result<(), HRESULT> {
        let v = self.visual_mut(id)?;
        v.visible = visible;
        v.dirty = true;
        Ok(())
    }

    /// Note: Windows accepts any 2D matrix here (including singular or non-finite values);
    /// compositing skips invalid matrices safely.
    pub fn set_transform(&mut self, id: VisualId, matrix: Matrix3x2) -> Result<(), HRESULT> {
        let v = self.visual_mut(id)?;
        v.transform = matrix;
        v.dirty = true;
        Ok(())
    }

    /// Note: Windows accepts any clip rectangle here; compositing clamps/handles empty or
    /// non-finite clips safely.
    pub fn set_clip(&mut self, id: VisualId, clip: Option<RectF>) -> Result<(), HRESULT> {
        let v = self.visual_mut(id)?;
        v.clip = clip;
        v.dirty = true;
        Ok(())
    }

    pub fn set_composite_mode(&mut self, id: VisualId, mode: CompositeMode) -> Result<(), HRESULT> {
        let v = self.visual_mut(id)?;
        v.composite_mode = mode;
        v.dirty = true;
        Ok(())
    }

    pub fn set_interp_mode(&mut self, id: VisualId, mode: InterpMode) -> Result<(), HRESULT> {
        let v = self.visual_mut(id)?;
        v.interp_mode = mode;
        v.dirty = true;
        Ok(())
    }

    pub fn set_content(&mut self, id: VisualId, content: DCompContent) -> Result<(), HRESULT> {
        let v = self.visual_mut(id)?;
        v.content = content;
        v.dirty = true;
        Ok(())
    }

    /// Insert `child` into `parent`'s child list following DirectComposition's single-parent rule.
    pub fn add_visual(
        &mut self,
        parent: VisualId,
        child: VisualId,
        insert_above: bool,
        reference: Option<VisualId>,
    ) -> Result<(), HRESULT> {
        let child_has_parent = self.visual(child).ok_or(E_INVALIDARG)?.parent.is_some();
        if child_has_parent {
            return Err(E_INVALIDARG);
        }
        let parent_idx = self.visuals.iter().position(|v| v.id == parent).ok_or(E_INVALIDARG)?;
        let insert_at = match reference {
            None => {
                if insert_above {
                    self.visuals[parent_idx].children.len()
                } else {
                    0
                }
            }
            Some(ref_id) => {
                let Some(pos) = self.visuals[parent_idx].children.iter().position(|&c| c == ref_id) else {
                    return Err(E_INVALIDARG);
                };
                if insert_above { pos + 1 } else { pos }
            }
        };
        self.visuals[parent_idx].children.insert(insert_at, child);
        self.visuals[parent_idx].dirty = true;
        if let Some(cv) = self.visuals.iter_mut().find(|v| v.id == child) {
            cv.parent = Some(parent);
            cv.dirty = true;
        }
        Ok(())
    }

    pub fn remove_visual(&mut self, parent: VisualId, child: VisualId) -> Result<(), HRESULT> {
        let parent_idx = self.visuals.iter().position(|v| v.id == parent).ok_or(E_INVALIDARG)?;
        let Some(pos) = self.visuals[parent_idx].children.iter().position(|&c| c == child) else {
            return Err(E_INVALIDARG);
        };
        self.visuals[parent_idx].children.remove(pos);
        self.visuals[parent_idx].dirty = true;
        if let Some(cv) = self.visuals.iter_mut().find(|v| v.id == child) {
            cv.parent = None;
        }
        Ok(())
    }

    pub fn remove_all_visuals(&mut self, parent: VisualId) -> Result<(), HRESULT> {
        let parent_idx = self.visuals.iter().position(|v| v.id == parent).ok_or(E_INVALIDARG)?;
        let children = core::mem::take(&mut self.visuals[parent_idx].children);
        self.visuals[parent_idx].dirty = true;
        for c in children {
            if let Some(cv) = self.visuals.iter_mut().find(|v| v.id == c) {
                cv.parent = None;
            }
        }
        Ok(())
    }

    pub fn create_surface(
        &mut self,
        width: u32,
        height: u32,
        format: u32,
        alpha: u32,
        desktop: bool,
        virt: bool,
    ) -> Result<SurfaceId, HRESULT> {
        let huge = check_surface(width, height, format, alpha, desktop, virt)?;
        let id = SurfaceId(self.alloc_id());
        self.surfaces.push(DCompSurface {
            id,
            width,
            height,
            format,
            alpha,
            virt,
            huge,
            drawing: false,
            drawn_full: false,
            dirty: true,
            pixels: Vec::new(),
        });
        Ok(id)
    }

    pub fn drop_surface(&mut self, id: SurfaceId) {
        self.surfaces.retain(|s| s.id != id);
    }

    pub fn surface(&self, id: SurfaceId) -> Option<&DCompSurface> {
        self.surfaces.iter().find(|s| s.id == id)
    }

    pub fn surface_mut(&mut self, id: SurfaceId) -> Option<&mut DCompSurface> {
        self.surfaces.iter_mut().find(|s| s.id == id)
    }

    pub fn begin_draw_surface(&mut self, id: SurfaceId, rect: Option<[i32; 4]>) -> Result<(), HRESULT> {
        let (huge, res) = {
            let s = self.surface_mut(id).ok_or(E_INVALIDARG)?;
            let r = s.begin_draw(rect);
            (s.huge, r)
        };
        res?;
        if huge {
            self.poisoned = true;
        }
        Ok(())
    }

    pub fn end_draw_surface(&mut self, id: SurfaceId) -> Result<(), HRESULT> {
        self.surface_mut(id).ok_or(E_INVALIDARG)?.end_draw()
    }

    pub fn resize_virtual_surface(&mut self, id: SurfaceId, w: u32, h: u32) -> Result<(), HRESULT> {
        let huge = self.surface_mut(id).ok_or(E_INVALIDARG)?.resize(w, h)?;
        if huge {
            self.poisoned = true;
        }
        Ok(())
    }

    /// Register or replace a DXGI composition swap chain's front buffer.
    pub fn register_swap_chain(
        &mut self,
        id: SwapChainId,
        width: u32,
        height: u32,
        format: PixelFormat,
        alpha: AlphaMode,
        pixels: Vec<u8>,
    ) -> Result<(), HRESULT> {
        let need = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4)).ok_or(E_INVALIDARG)?;
        if pixels.len() < need {
            return Err(E_INVALIDARG);
        }
        if let Some(sc) = self.swap_chains.iter_mut().find(|s| s.id == id) {
            sc.width = width;
            sc.height = height;
            sc.format = format;
            sc.alpha = alpha;
            sc.pixels = pixels;
            sc.present_count = sc.present_count.saturating_add(1);
            sc.dirty = true;
        } else {
            self.swap_chains.push(DCompSwapChain {
                id,
                width,
                height,
                format,
                alpha,
                present_count: 1,
                dirty: true,
                pixels,
            });
        }
        Ok(())
    }

    /// Present a new frame into an already-registered swap chain.
    pub fn present_swap_chain(&mut self, id: SwapChainId, pixels: &[u8]) -> Result<u64, HRESULT> {
        let Some(sc) = self.swap_chains.iter_mut().find(|s| s.id == id) else {
            return Err(E_INVALIDARG);
        };
        let need = (sc.width as usize).saturating_mul(sc.height as usize).saturating_mul(4);
        if pixels.len() < need {
            return Err(E_INVALIDARG);
        }
        sc.pixels.resize(need, 0);
        sc.pixels.copy_from_slice(&pixels[..need]);
        sc.present_count = sc.present_count.saturating_add(1);
        sc.dirty = true;
        Ok(sc.present_count)
    }

    /// Whether any target, visual, surface, or swap chain has uncommitted changes.
    pub fn is_dirty(&self) -> bool {
        self.targets.iter().any(|t| t.dirty)
            || self.visuals.iter().any(|v| v.dirty)
            || self.surfaces.iter().any(|s| s.dirty)
            || self.swap_chains.iter().any(|sc| sc.dirty)
    }

    /// Commit pending tree changes across all targets (cycle-safe) and return bound swap chains.
    pub fn commit(&mut self) -> Result<CommitReport, HRESULT> {
        if self.poisoned {
            self.removed = true;
            return Err(DXGI_ERROR_DEVICE_REMOVED);
        }
        self.commit_id = self.commit_id.saturating_add(1);
        let mut bound_swap_chains = Vec::new();
        let mut committed_targets = 0usize;
        let mut visited = Vec::new();
        for i in 0..self.targets.len() {
            let root = self.targets[i].root;
            let hwnd = self.targets[i].hwnd;
            self.targets[i].committed_root = root;
            self.targets[i].dirty = false;
            self.targets[i].committed = root.is_some();
            self.targets[i].bound_swap_chains.clear();
            if let Some(root_id) = root {
                committed_targets += 1;
                visited.clear();
                let mut target_scs = Vec::new();
                collect_swap_chains(&self.visuals, root_id, &mut visited, &mut target_scs);
                for &sc_id in &target_scs {
                    bound_swap_chains.push((hwnd, sc_id));
                }
                self.targets[i].bound_swap_chains = target_scs;
            }
        }
        for v in &mut self.visuals {
            v.dirty = false;
        }
        for s in &mut self.surfaces {
            s.dirty = false;
        }
        for sc in &mut self.swap_chains {
            sc.dirty = false;
        }
        Ok(CommitReport { commit_id: self.commit_id, committed_targets, bound_swap_chains })
    }

    /// Mark all commits up to the current commit completed.
    pub fn wait_for_commit_completion(&mut self) -> u64 {
        self.completed_commit = self.commit_id;
        self.completed_commit
    }

    /// Return monotonic frame statistics matching `DCOMPOSITION_FRAME_STATISTICS`.
    pub fn frame_statistics(&mut self, now_qpc: i64, freq_qpc: i64) -> DCompFrameStats {
        let stats = DCompFrameStats::compute(now_qpc, freq_qpc, self.last_frame_time, self.refresh_hz);
        self.last_frame_time = stats.current_time;
        stats
    }

    /// Composite a target's committed visual tree onto a premultiplied BGRA8 framebuffer, clearing
    /// `fb` first. Returns the bounding dirty pixel rectangle touched by visible content.
    pub fn composite_target(
        &self,
        target: TargetId,
        fb: &mut [u8],
        fb_w: u32,
        fb_h: u32,
    ) -> Result<Option<RectI>, HRESULT> {
        let need = (fb_w as usize).checked_mul(fb_h as usize).and_then(|n| n.checked_mul(4)).ok_or(E_INVALIDARG)?;
        if fb.len() < need {
            return Err(E_INVALIDARG);
        }
        fb[..need].fill(0);
        self.composite_target_over(target, &mut fb[..need], fb_w, fb_h)
    }

    /// Composite a target's committed visual tree on top of the existing premultiplied BGRA8
    /// framebuffer `fb`. Returns the bounding dirty pixel rectangle touched by visible content.
    pub fn composite_target_over(
        &self,
        target: TargetId,
        fb: &mut [u8],
        fb_w: u32,
        fb_h: u32,
    ) -> Result<Option<RectI>, HRESULT> {
        let t = self.target(target).ok_or(E_INVALIDARG)?;
        let need = (fb_w as usize).checked_mul(fb_h as usize).and_then(|n| n.checked_mul(4)).ok_or(E_INVALIDARG)?;
        if fb.len() < need {
            return Err(E_INVALIDARG);
        }
        let Some(root_id) = t.committed_root else {
            return Ok(None);
        };
        let mut dirty = RectI::EMPTY;
        let mut visited = Vec::new();
        let initial_clip = RectI::new(0, 0, fb_w as i32, fb_h as i32);
        let ctx = DrawCtx {
            transform: Matrix3x2::IDENTITY,
            clip: initial_clip,
            opacity: 1.0,
            composite_mode: CompositeMode::SourceOver,
            interp_mode: InterpMode::Nearest,
        };
        self.draw_visual(root_id, ctx, &mut fb[..need], fb_w, fb_h, &mut visited, &mut dirty);
        Ok((!dirty.is_empty()).then_some(dirty))
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_visual(
        &self,
        id: VisualId,
        parent: DrawCtx,
        fb: &mut [u8],
        fb_w: u32,
        fb_h: u32,
        visited: &mut Vec<VisualId>,
        dirty: &mut RectI,
    ) {
        if visited.contains(&id) {
            return;
        }
        let Some(v) = self.visual(id) else {
            return;
        };
        if !v.visible {
            return;
        }
        let local_opacity = v.opacity.clamp(0.0, 1.0);
        let opacity = parent.opacity * local_opacity;
        if opacity <= 0.0 {
            return;
        }
        visited.push(id);

        // Apply visual offset and local 2D transform before parent transform.
        let local_xform = Matrix3x2::translation(v.offset_x, v.offset_y).then(parent.transform);
        let world_xform = v.transform.then(local_xform);
        let clip = match v.clip {
            None => parent.clip,
            Some(c) => {
                if !c.is_finite() || c.is_empty() {
                    visited.pop();
                    return;
                }
                // Clip rect is in the visual's coordinate space (after offset/transform).
                let c_screen = transform_rect_bounds(world_xform, c);
                parent.clip.intersect(c_screen.to_pixel_rect(fb_w, fb_h))
            }
        };
        if clip.is_empty() {
            visited.pop();
            return;
        }

        let composite_mode = match v.composite_mode {
            CompositeMode::Inherit => parent.composite_mode,
            m => m,
        };
        let interp_mode = match v.interp_mode {
            InterpMode::Inherit => parent.interp_mode,
            m => m,
        };

        let buf = match v.content {
            DCompContent::None => None,
            DCompContent::Surface(sid) => self.surface(sid).and_then(DCompSurface::buffer_view),
            DCompContent::SwapChain(scid) => {
                self.swap_chains.iter().find(|s| s.id == scid).and_then(|s| s.buffer_view())
            }
        };
        if let Some(src) = buf {
            let drawn = blit_transformed(&src, world_xform, clip, opacity, composite_mode, interp_mode, fb, fb_w, fb_h);
            *dirty = dirty.union(drawn);
        }

        let child_ctx = DrawCtx { transform: world_xform, clip, opacity, composite_mode, interp_mode };
        for &child in &v.children {
            self.draw_visual(child, child_ctx, fb, fb_w, fb_h, visited, dirty);
        }
        visited.pop();
    }
}

#[derive(Clone, Copy)]
struct DrawCtx {
    transform: Matrix3x2,
    clip: RectI,
    opacity: f32,
    composite_mode: CompositeMode,
    interp_mode: InterpMode,
}

/// Borrowed view over a 4-bpp image buffer.
#[derive(Clone, Copy, Debug)]
pub struct PixelBuffer<'a> {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub alpha: AlphaMode,
    pub data: &'a [u8],
}

impl PixelBuffer<'_> {
    /// Read pixel `(x, y)` normalized to premultiplied `[b, g, r, a]` floats in `0.0..=1.0`.
    fn read_bgra_f32(&self, x: u32, y: u32) -> [f32; 4] {
        let off = (y as usize * self.width as usize + x as usize) * 4;
        let (b, g, r, a) = match self.format {
            PixelFormat::B8G8R8A8 => (self.data[off], self.data[off + 1], self.data[off + 2], self.data[off + 3]),
            PixelFormat::R8G8B8A8 => (self.data[off + 2], self.data[off + 1], self.data[off], self.data[off + 3]),
        };
        let a = match self.alpha {
            AlphaMode::Ignore => 255,
            AlphaMode::Unspecified | AlphaMode::Premultiplied => a,
        };
        [b as f32 / 255.0, g as f32 / 255.0, r as f32 / 255.0, a as f32 / 255.0]
    }
}

fn collect_swap_chains(visuals: &[DCompVisual], id: VisualId, visited: &mut Vec<VisualId>, out: &mut Vec<SwapChainId>) {
    if visited.contains(&id) {
        return;
    }
    visited.push(id);
    let Some(v) = visuals.iter().find(|v| v.id == id) else {
        return;
    };
    if let DCompContent::SwapChain(sc_id) = v.content
        && !out.contains(&sc_id)
    {
        out.push(sc_id);
    }
    for &c in &v.children {
        collect_swap_chains(visuals, c, visited, out);
    }
}

fn transform_rect_bounds(m: Matrix3x2, r: RectF) -> RectF {
    let p0 = m.transform_point(r.left, r.top);
    let p1 = m.transform_point(r.right, r.top);
    let p2 = m.transform_point(r.left, r.bottom);
    let p3 = m.transform_point(r.right, r.bottom);
    RectF {
        left: p0.0.min(p1.0).min(p2.0).min(p3.0),
        top: p0.1.min(p1.1).min(p2.1).min(p3.1),
        right: p0.0.max(p1.0).max(p2.0).max(p3.0),
        bottom: p0.1.max(p1.1).max(p2.1).max(p3.1),
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_transformed(
    src: &PixelBuffer<'_>,
    xform: Matrix3x2,
    clip: RectI,
    opacity: f32,
    mode: CompositeMode,
    interp: InterpMode,
    fb: &mut [u8],
    fb_w: u32,
    fb_h: u32,
) -> RectI {
    let Some(inv) = xform.inverse() else {
        return RectI::EMPTY;
    };
    let bounds = xform.transform_bounds(src.width as f32, src.height as f32).to_pixel_rect(fb_w, fb_h).intersect(clip);
    if bounds.is_empty() {
        return RectI::EMPTY;
    }
    let sw = src.width as f32;
    let sh = src.height as f32;
    for y in bounds.top..bounds.bottom {
        let dy = y as f32 + 0.5;
        for x in bounds.left..bounds.right {
            let dx = x as f32 + 0.5;
            let (sx, sy) = inv.transform_point(dx, dy);
            if sx < 0.0 || sy < 0.0 || sx >= sw || sy >= sh {
                continue;
            }
            let sample = match interp {
                InterpMode::Linear => sample_bilinear(src, sx - 0.5, sy - 0.5),
                InterpMode::Nearest | InterpMode::Inherit => {
                    let ix = (sx as u32).min(src.width - 1);
                    let iy = (sy as u32).min(src.height - 1);
                    src.read_bgra_f32(ix, iy)
                }
            };
            let s = [sample[0] * opacity, sample[1] * opacity, sample[2] * opacity, sample[3] * opacity];
            let dst_off = (y as usize * fb_w as usize + x as usize) * 4;
            let d = [
                fb[dst_off] as f32 / 255.0,
                fb[dst_off + 1] as f32 / 255.0,
                fb[dst_off + 2] as f32 / 255.0,
                fb[dst_off + 3] as f32 / 255.0,
            ];
            let out = match mode {
                CompositeMode::DestinationInvert => [
                    (d[0] * (1.0 - s[3]) + (1.0 - d[0]) * s[3]).clamp(0.0, 1.0),
                    (d[1] * (1.0 - s[3]) + (1.0 - d[1]) * s[3]).clamp(0.0, 1.0),
                    (d[2] * (1.0 - s[3]) + (1.0 - d[2]) * s[3]).clamp(0.0, 1.0),
                    (d[3] + s[3] * (1.0 - d[3])).clamp(0.0, 1.0),
                ],
                CompositeMode::MinBlend => [
                    d[0].min(s[0] + d[0] * (1.0 - s[3])).clamp(0.0, 1.0),
                    d[1].min(s[1] + d[1] * (1.0 - s[3])).clamp(0.0, 1.0),
                    d[2].min(s[2] + d[2] * (1.0 - s[3])).clamp(0.0, 1.0),
                    (s[3] + d[3] * (1.0 - s[3])).clamp(0.0, 1.0),
                ],
                CompositeMode::SourceOver | CompositeMode::Inherit => {
                    let inv_a = 1.0 - s[3];
                    [
                        (s[0] + d[0] * inv_a).clamp(0.0, 1.0),
                        (s[1] + d[1] * inv_a).clamp(0.0, 1.0),
                        (s[2] + d[2] * inv_a).clamp(0.0, 1.0),
                        (s[3] + d[3] * inv_a).clamp(0.0, 1.0),
                    ]
                }
            };
            fb[dst_off] = to_u8(out[0]);
            fb[dst_off + 1] = to_u8(out[1]);
            fb[dst_off + 2] = to_u8(out[2]);
            fb[dst_off + 3] = to_u8(out[3]);
        }
    }
    bounds
}

fn sample_bilinear(src: &PixelBuffer<'_>, x: f32, y: f32) -> [f32; 4] {
    let max_x = (src.width - 1) as f32;
    let max_y = (src.height - 1) as f32;
    let cx = x.clamp(0.0, max_x);
    let cy = y.clamp(0.0, max_y);
    let x0 = floor_f32(cx) as u32;
    let y0 = floor_f32(cy) as u32;
    let x1 = (x0 + 1).min(src.width - 1);
    let y1 = (y0 + 1).min(src.height - 1);
    let fx = cx - x0 as f32;
    let fy = cy - y0 as f32;
    let p00 = src.read_bgra_f32(x0, y0);
    let p10 = src.read_bgra_f32(x1, y0);
    let p01 = src.read_bgra_f32(x0, y1);
    let p11 = src.read_bgra_f32(x1, y1);
    let mut out = [0.0f32; 4];
    for i in 0..4 {
        let top = p00[i] + (p10[i] - p00[i]) * fx;
        let bot = p01[i] + (p11[i] - p01[i]) * fx;
        out[i] = top + (bot - top) * fy;
    }
    out
}

#[inline]
fn to_u8(v: f32) -> u8 {
    ((v.clamp(0.0, 1.0) * 255.0) + 0.5) as u8
}

#[inline]
fn floor_f32(v: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    if v >= i32::MAX as f32 {
        return i32::MAX as f32;
    }
    if v <= i32::MIN as f32 {
        return i32::MIN as f32;
    }
    let i = v as i32;
    let f = i as f32;
    if f > v { (i - 1) as f32 } else { f }
}

#[inline]
fn ceil_f32(v: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    if v >= i32::MAX as f32 {
        return i32::MAX as f32;
    }
    if v <= i32::MIN as f32 {
        return i32::MIN as f32;
    }
    let i = v as i32;
    let f = i as f32;
    if f < v { (i + 1) as f32 } else { f }
}

#[inline]
fn clamp_to_i32(v: f32) -> i32 {
    if v >= i32::MAX as f32 {
        i32::MAX
    } else if v <= i32::MIN as f32 {
        i32::MIN
    } else {
        v as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn solid_bgra(w: u32, h: u32, bgra: [u8; 4]) -> Vec<u8> {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            out.extend_from_slice(&bgra);
        }
        out
    }

    fn px(fb: &[u8], fb_w: u32, x: u32, y: u32) -> [u8; 4] {
        let o = ((y * fb_w + x) * 4) as usize;
        [fb[o], fb[o + 1], fb[o + 2], fb[o + 3]]
    }

    #[test]
    fn visual_tree_ordering_single_parent_and_cycle_safety() {
        let mut dev = DCompDevice::new();
        let root = dev.create_visual();
        let a = dev.create_visual();
        let b = dev.create_visual();
        let c = dev.create_visual();

        // Add a (above), b (below a), c (above b, before a).
        dev.add_visual(root, a, true, None).unwrap();
        dev.add_visual(root, b, false, None).unwrap();
        dev.add_visual(root, c, true, Some(b)).unwrap();
        assert_eq!(dev.visual(root).unwrap().children, vec![b, c, a]);

        // Single-parent rule prevents attaching `a` twice.
        assert_eq!(dev.add_visual(b, a, true, None), Err(E_INVALIDARG));
        // Invalid reference visual rejected.
        let orphan = dev.create_visual();
        assert_eq!(dev.add_visual(root, orphan, true, Some(orphan)), Err(E_INVALIDARG));

        // Remove and re-attach.
        dev.remove_visual(root, c).unwrap();
        assert_eq!(dev.visual(root).unwrap().children, vec![b, a]);
        assert!(dev.visual(c).unwrap().parent.is_none());
        dev.add_visual(b, c, true, None).unwrap();

        // Create a cycle (root -> b -> ... and c -> root): Commit and composite must terminate.
        let t = dev.create_target(0x100, true).unwrap();
        dev.set_root(t, Some(root)).unwrap();
        dev.add_visual(c, root, true, None).unwrap();
        let report = dev.commit().unwrap();
        assert_eq!(report.committed_targets, 1);
        let mut fb = vec![0u8; 8 * 8 * 4];
        assert_eq!(dev.composite_target(t, &mut fb, 8, 8), Ok(None));

        // Remove all clears parent pointers.
        dev.remove_all_visuals(root).unwrap();
        assert!(dev.visual(b).unwrap().parent.is_none());
        assert!(dev.visual(a).unwrap().parent.is_none());
    }

    #[test]
    fn commit_dirty_tracking_wait_and_poisoned_device_removed() {
        let mut dev = DCompDevice::new();
        let t = dev.create_target(0x200, true).unwrap();
        assert!(dev.is_dirty());
        assert!(!dev.has_active_target(0x200));

        // Duplicate (hwnd, topmost) rejected; different topmost allowed.
        assert_eq!(dev.create_target(0x200, true), Err(DCOMPOSITION_ERROR_WINDOW_ALREADY_COMPOSED));
        let _t_back = dev.create_target(0x200, false).unwrap();

        let v = dev.create_visual();
        dev.set_root(t, Some(v)).unwrap();
        let r1 = dev.commit().unwrap();
        assert_eq!(r1.commit_id, 1);
        assert!(!dev.is_dirty());
        assert!(dev.has_active_target(0x200));
        assert_eq!(dev.completed_commit(), 0);
        assert_eq!(dev.wait_for_commit_completion(), 1);

        dev.set_offset_x(v, 10.0).unwrap();
        assert!(dev.is_dirty());
        let r2 = dev.commit().unwrap();
        assert_eq!(r2.commit_id, 2);
        assert!(!dev.is_dirty());

        // Huge virtual surface poisons Commit after BeginDraw.
        let huge = dev.create_surface(100_000, 100_000, 87, 1, true, true).unwrap();
        let small = dev.create_surface(16, 16, 87, 1, true, false).unwrap();
        assert_eq!(dev.end_draw_surface(small), Err(DCOMPOSITION_ERROR_SURFACE_NOT_BEING_RENDERED));
        dev.begin_draw_surface(huge, None).unwrap();
        dev.end_draw_surface(huge).unwrap();
        assert_eq!(dev.commit(), Err(DXGI_ERROR_DEVICE_REMOVED));
        assert!(dev.is_removed());
    }

    #[test]
    fn composite_offsets_opacity_clips_and_visibility() {
        let mut dev = DCompDevice::new();
        let t = dev.create_target(0x300, true).unwrap();
        let root = dev.create_visual();
        let bg = dev.create_visual();
        let fg = dev.create_visual();
        let hidden = dev.create_visual();

        // Red opaque 8x8 surface at (0,0).
        let s_bg = dev.create_surface(8, 8, 87, 1, true, false).unwrap();
        dev.surface_mut(s_bg).unwrap().write_pixels(None, &solid_bgra(8, 8, [0, 0, 255, 255])).unwrap();
        dev.set_content(bg, DCompContent::Surface(s_bg)).unwrap();

        // Blue opaque 4x4 surface offset by (2, 2), clipped to (3, 3, 6, 5) relative to visual, opacity 0.5.
        let s_fg = dev.create_surface(4, 4, 87, 1, true, false).unwrap();
        dev.surface_mut(s_fg).unwrap().write_pixels(None, &solid_bgra(4, 4, [255, 0, 0, 255])).unwrap();
        dev.set_content(fg, DCompContent::Surface(s_fg)).unwrap();
        dev.set_offset_x(fg, 2.0).unwrap();
        dev.set_offset_y(fg, 2.0).unwrap();
        dev.set_opacity(fg, 0.5).unwrap();
        dev.set_clip(fg, Some(RectF::new(1.0, 1.0, 3.0, 3.0))).unwrap();

        // Hidden green visual covering everything should not draw.
        let s_hid = dev.create_surface(8, 8, 87, 1, true, false).unwrap();
        dev.surface_mut(s_hid).unwrap().write_pixels(None, &solid_bgra(8, 8, [0, 255, 0, 255])).unwrap();
        dev.set_content(hidden, DCompContent::Surface(s_hid)).unwrap();
        dev.set_visible(hidden, false).unwrap();

        dev.add_visual(root, bg, true, None).unwrap();
        dev.add_visual(root, fg, true, None).unwrap();
        dev.add_visual(root, hidden, true, None).unwrap();
        dev.set_root(t, Some(root)).unwrap();
        dev.commit().unwrap();

        let mut fb = vec![0u8; 8 * 8 * 4];
        let dirty = dev.composite_target(t, &mut fb, 8, 8).unwrap().unwrap();
        assert_eq!(dirty, RectI::new(0, 0, 8, 8));

        // Outside clip: pure red.
        assert_eq!(px(&fb, 8, 0, 0), [0, 0, 255, 255]);
        assert_eq!(px(&fb, 8, 2, 2), [0, 0, 255, 255]);
        // Inside clip (screen (3..5, 3..5)): 50% blue over red -> B=128, G=0, R=128, A=255.
        let blended = px(&fb, 8, 3, 3);
        assert_eq!(blended[3], 255);
        assert!((blended[0] as i32 - 128).abs() <= 1, "blended={blended:?}");
        assert!((blended[2] as i32 - 128).abs() <= 1, "blended={blended:?}");
        assert_eq!(blended[1], 0);
        // Outside visual clip on the right (5, 3): pure red.
        assert_eq!(px(&fb, 8, 5, 3), [0, 0, 255, 255]);

        // Unclamped opacity (> 1.0) clamps to 1.0; negative clamps to 0.0.
        dev.set_opacity(fg, 100.0).unwrap();
        dev.commit().unwrap();
        dev.composite_target(t, &mut fb, 8, 8).unwrap();
        assert_eq!(px(&fb, 8, 3, 3), [255, 0, 0, 255]);

        dev.set_opacity(fg, -5.0).unwrap();
        dev.commit().unwrap();
        dev.composite_target(t, &mut fb, 8, 8).unwrap();
        assert_eq!(px(&fb, 8, 3, 3), [0, 0, 255, 255]);
    }

    #[test]
    fn composite_transform_matrix_and_singular_safe_skip() {
        let mut dev = DCompDevice::new();
        let t = dev.create_target(0x400, true).unwrap();
        let v = dev.create_visual();
        let s = dev.create_surface(2, 2, 28, 3, true, false).unwrap(); // R8G8B8A8, IGNORE alpha
        // Top-left red, top-right green, bottom-left blue, bottom-right white (in RGBA).
        let img = [255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 255, 255, 255, 0];
        dev.surface_mut(s).unwrap().write_pixels(None, &img).unwrap();
        dev.set_content(v, DCompContent::Surface(s)).unwrap();
        dev.set_transform(v, Matrix3x2::scale(2.0, 2.0)).unwrap();
        dev.set_root(t, Some(v)).unwrap();
        dev.commit().unwrap();

        let mut fb = vec![0u8; 4 * 4 * 4];
        dev.composite_target(t, &mut fb, 4, 4).unwrap();
        // Output is BGRA8 premultiplied with ignored source alpha forced to 255.
        assert_eq!(px(&fb, 4, 0, 0), [0, 0, 255, 255]);
        assert_eq!(px(&fb, 4, 1, 1), [0, 0, 255, 255]);
        assert_eq!(px(&fb, 4, 2, 0), [0, 255, 0, 255]);
        assert_eq!(px(&fb, 4, 0, 2), [255, 0, 0, 255]);
        assert_eq!(px(&fb, 4, 3, 3), [255, 255, 255, 255]);

        // Bilinear mode produces intermediate gradient pixels.
        dev.set_interp_mode(v, InterpMode::Linear).unwrap();
        dev.commit().unwrap();
        dev.composite_target(t, &mut fb, 4, 4).unwrap();
        let mid = px(&fb, 4, 1, 0);
        assert!(mid[1] > 0 && mid[2] > 0, "expected blended R+G at (1,0), got {mid:?}");

        // Singular matrix is accepted by SetTransform and skipped cleanly during compositing.
        dev.set_transform(v, Matrix3x2::from_array([0.0; 6])).unwrap();
        dev.commit().unwrap();
        assert_eq!(dev.composite_target(t, &mut fb, 4, 4), Ok(None));
    }

    #[test]
    fn composite_modes_dest_invert_and_min_blend() {
        let mut dev = DCompDevice::new();
        let t = dev.create_target(0x500, true).unwrap();
        let root = dev.create_visual();
        let bg = dev.create_visual();
        let ov = dev.create_visual();

        let s_bg = dev.create_surface(2, 2, 87, 1, true, false).unwrap();
        dev.surface_mut(s_bg).unwrap().write_pixels(None, &solid_bgra(2, 2, [200, 100, 50, 255])).unwrap();
        dev.set_content(bg, DCompContent::Surface(s_bg)).unwrap();

        let s_ov = dev.create_surface(2, 2, 87, 1, true, false).unwrap();
        dev.surface_mut(s_ov).unwrap().write_pixels(None, &solid_bgra(2, 2, [100, 150, 25, 255])).unwrap();
        dev.set_content(ov, DCompContent::Surface(s_ov)).unwrap();
        dev.set_composite_mode(ov, CompositeMode::DestinationInvert).unwrap();

        dev.add_visual(root, bg, true, None).unwrap();
        dev.add_visual(root, ov, true, None).unwrap();
        dev.set_root(t, Some(root)).unwrap();
        dev.commit().unwrap();

        let mut fb = vec![0u8; 2 * 2 * 4];
        dev.composite_target(t, &mut fb, 2, 2).unwrap();
        assert_eq!(px(&fb, 2, 0, 0), [55, 155, 205, 255]);

        dev.set_composite_mode(ov, CompositeMode::MinBlend).unwrap();
        dev.commit().unwrap();
        dev.composite_target(t, &mut fb, 2, 2).unwrap();
        assert_eq!(px(&fb, 2, 0, 0), [100, 100, 25, 255]);
    }

    #[test]
    fn swap_chain_presentation_through_dcomp_target() {
        let mut dev = DCompDevice::new();
        let t = dev.create_target(0x600, true).unwrap();
        let root = dev.create_visual();
        let sc_id = SwapChainId(42);

        dev.register_swap_chain(
            sc_id,
            4,
            4,
            PixelFormat::B8G8R8A8,
            AlphaMode::Premultiplied,
            solid_bgra(4, 4, [10, 20, 30, 255]),
        )
        .unwrap();
        dev.set_content(root, DCompContent::SwapChain(sc_id)).unwrap();
        dev.set_root(t, Some(root)).unwrap();

        let report = dev.commit().unwrap();
        assert_eq!(report.bound_swap_chains, vec![(0x600, sc_id)]);

        let mut fb = vec![0u8; 4 * 4 * 4];
        dev.composite_target(t, &mut fb, 4, 4).unwrap();
        assert_eq!(px(&fb, 4, 2, 2), [10, 20, 30, 255]);

        // Present frame 2 into the bound swap chain; next composite picks up the new pixels.
        assert_eq!(dev.present_swap_chain(sc_id, &solid_bgra(4, 4, [200, 180, 160, 255])), Ok(2));
        assert!(dev.is_dirty());
        dev.commit().unwrap();
        dev.composite_target(t, &mut fb, 4, 4).unwrap();
        assert_eq!(px(&fb, 4, 2, 2), [200, 180, 160, 255]);
    }

    #[test]
    fn frame_statistics_are_monotonic_and_40_bytes() {
        let mut dev = DCompDevice::new();
        let s1 = dev.frame_statistics(1000, 10_000_000);
        let s2 = dev.frame_statistics(500, 10_000_000);
        assert_eq!(s1.to_bytes().len(), 40);
        assert!(s2.current_time >= s1.current_time);
        assert_eq!(s1.time_frequency, 10_000_000);
        assert_eq!((s1.current_composition_rate_num, s1.current_composition_rate_den), (60, 1));
        assert!(s1.next_estimated_frame_time > s1.current_time);
    }
}
