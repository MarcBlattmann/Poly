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
        let idx = self.targets.binary_search_by_key(&target.0, |t| t.id.0).map_err(|_| E_INVALIDARG)?;
        let t = &mut self.targets[idx];
        t.root = root;
        t.dirty = true;
        Ok(())
    }

    pub fn target(&self, id: TargetId) -> Option<&DCompTarget> {
        self.targets.binary_search_by_key(&id.0, |t| t.id.0).ok().map(|i| &self.targets[i])
    }

    pub fn create_visual(&mut self) -> VisualId {
        let id = VisualId(self.alloc_id());
        self.visuals.push(DCompVisual::new(id));
        id
    }

    #[inline]
    fn visual_idx(&self, id: VisualId) -> Option<usize> {
        self.visuals.binary_search_by_key(&id.0, |v| v.id.0).ok()
    }

    pub fn drop_visual(&mut self, id: VisualId) {
        // Clear parent link on removed visual's children.
        if let Some(pos) = self.visual_idx(id) {
            let children = self.visuals.remove(pos).children;
            for c in children {
                if let Some(ci) = self.visual_idx(c) {
                    self.visuals[ci].parent = None;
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
        self.visual_idx(id).map(|i| &self.visuals[i])
    }

    fn visual_mut(&mut self, id: VisualId) -> Result<&mut DCompVisual, HRESULT> {
        let idx = self.visual_idx(id).ok_or(E_INVALIDARG)?;
        Ok(&mut self.visuals[idx])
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
        self.surfaces.binary_search_by_key(&id.0, |s| s.id.0).ok().map(|i| &self.surfaces[i])
    }

    pub fn surface_mut(&mut self, id: SurfaceId) -> Option<&mut DCompSurface> {
        self.surfaces.binary_search_by_key(&id.0, |s| s.id.0).ok().map(|i| &mut self.surfaces[i])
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
        let vlen = self.visuals.len();
        let mut stack_vis = [false; 256];
        let mut heap_vis = Vec::new();
        let visited: &mut [bool] = if vlen <= stack_vis.len() {
            &mut stack_vis[..vlen]
        } else {
            heap_vis.resize(vlen, false);
            &mut heap_vis
        };
        for i in 0..self.targets.len() {
            let root = self.targets[i].root;
            let hwnd = self.targets[i].hwnd;
            self.targets[i].committed_root = root;
            self.targets[i].dirty = false;
            self.targets[i].committed = root.is_some();
            self.targets[i].bound_swap_chains.clear();
            if let Some(root_id) = root {
                committed_targets += 1;
                visited.fill(false);
                let mut target_scs = core::mem::take(&mut self.targets[i].bound_swap_chains);
                collect_swap_chains(&self.visuals, root_id, visited, &mut target_scs);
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
        let vlen = self.visuals.len();
        let mut stack_vis = [false; 256];
        let mut heap_vis = Vec::new();
        let visited: &mut [bool] = if vlen <= stack_vis.len() {
            &mut stack_vis[..vlen]
        } else {
            heap_vis.resize(vlen, false);
            &mut heap_vis
        };
        let initial_clip = RectI::new(0, 0, fb_w as i32, fb_h as i32);
        let ctx = DrawCtx {
            transform: Matrix3x2::IDENTITY,
            clip: initial_clip,
            opacity: 1.0,
            composite_mode: CompositeMode::SourceOver,
            interp_mode: InterpMode::Nearest,
        };
        self.draw_visual(root_id, ctx, &mut fb[..need], fb_w, fb_h, visited, &mut dirty);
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
        visited: &mut [bool],
        dirty: &mut RectI,
    ) {
        let Some(v_idx) = self.visual_idx(id) else {
            return;
        };
        if visited[v_idx] {
            return;
        }
        let v = &self.visuals[v_idx];
        if !v.visible {
            return;
        }
        let local_opacity = v.opacity.clamp(0.0, 1.0);
        let opacity = parent.opacity * local_opacity;
        if opacity <= 0.0 {
            return;
        }
        visited[v_idx] = true;

        // Apply visual offset and local 2D transform before parent transform.
        let local_xform = Matrix3x2::translation(v.offset_x, v.offset_y).then(parent.transform);
        let world_xform = v.transform.then(local_xform);
        let clip = match v.clip {
            None => parent.clip,
            Some(c) => {
                if !c.is_finite() || c.is_empty() {
                    visited[v_idx] = false;
                    return;
                }
                // Clip rect is in the visual's coordinate space (after offset/transform).
                let c_screen = transform_rect_bounds(world_xform, c);
                parent.clip.intersect(c_screen.to_pixel_rect(fb_w, fb_h))
            }
        };
        if clip.is_empty() {
            visited[v_idx] = false;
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
        visited[v_idx] = false;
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

fn collect_swap_chains(visuals: &[DCompVisual], id: VisualId, visited: &mut [bool], out: &mut Vec<SwapChainId>) {
    let Ok(idx) = visuals.binary_search_by_key(&id.0, |v| v.id.0) else {
        return;
    };
    if visited[idx] {
        return;
    }
    visited[idx] = true;
    let v = &visuals[idx];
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

/// Exact rounded `(c * f + 127) / 255` for two 8-bit channels packed in bits `0..8` and `16..24`.
#[inline(always)]
fn mul_div255_pair(pair: u32, factor: u32) -> u32 {
    let prod = pair * factor + 0x0080_0080;
    ((prod + ((prod >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF
}

/// Saturating add of two 8-bit channels packed in bits `0..8` and `16..24`.
#[inline(always)]
fn sat_add_pair(a: u32, b: u32) -> u32 {
    let sum = a + b;
    let carry = sum & 0x0100_0100;
    let mask = carry - (carry >> 8);
    (sum | mask) & 0x00FF_00FF
}

#[inline(always)]
fn swap_rb_u32(px: u32) -> u32 {
    (px & 0xFF00_FF00) | ((px & 0x0000_00FF) << 16) | ((px >> 16) & 0x0000_00FF)
}

#[inline(always)]
fn scale_bgra_u32(px: u32, factor: u32) -> u32 {
    let rb = mul_div255_pair(px & 0x00FF_00FF, factor);
    let ag = mul_div255_pair((px >> 8) & 0x00FF_00FF, factor);
    rb | (ag << 8)
}

/// Branchless premultiplied source-over blend of BGRA8 `src` onto BGRA8 `dst` (auto-vectorizable).
#[inline(always)]
fn blend_src_over_u32(dst: u32, src: u32) -> u32 {
    let inv_a = 255 - (src >> 24);
    let d_rb = mul_div255_pair(dst & 0x00FF_00FF, inv_a);
    let d_ag = mul_div255_pair((dst >> 8) & 0x00FF_00FF, inv_a);
    let rb = sat_add_pair(src & 0x00FF_00FF, d_rb);
    let ag = sat_add_pair((src >> 8) & 0x00FF_00FF, d_ag);
    rb | (ag << 8)
}

#[inline(always)]
fn bilerp_u32(p00: u32, p10: u32, p01: u32, p11: u32, fx: u32, fy: u32) -> u32 {
    let ifx = 256 - fx;
    let ify = 256 - fy;
    let top_rb = ((p00 & 0x00FF_00FF) * ifx + (p10 & 0x00FF_00FF) * fx + 0x0080_0080) >> 8 & 0x00FF_00FF;
    let bot_rb = ((p01 & 0x00FF_00FF) * ifx + (p11 & 0x00FF_00FF) * fx + 0x0080_0080) >> 8 & 0x00FF_00FF;
    let rb = (top_rb * ify + bot_rb * fy + 0x0080_0080) >> 8 & 0x00FF_00FF;

    let top_ag = (((p00 >> 8) & 0x00FF_00FF) * ifx + ((p10 >> 8) & 0x00FF_00FF) * fx + 0x0080_0080) >> 8 & 0x00FF_00FF;
    let bot_ag = (((p01 >> 8) & 0x00FF_00FF) * ifx + ((p11 >> 8) & 0x00FF_00FF) * fx + 0x0080_0080) >> 8 & 0x00FF_00FF;
    let ag = (top_ag * ify + bot_ag * fy + 0x0080_0080) >> 8 & 0x00FF_00FF;

    rb | (ag << 8)
}

#[inline(always)]
fn convert_src_u32(raw: u32, format: PixelFormat, alpha: AlphaMode) -> u32 {
    let bgra = match format {
        PixelFormat::B8G8R8A8 => raw,
        PixelFormat::R8G8B8A8 => swap_rb_u32(raw),
    };
    match alpha {
        AlphaMode::Ignore => bgra | 0xFF00_0000,
        AlphaMode::Unspecified | AlphaMode::Premultiplied => bgra,
    }
}

#[inline]
fn blit_row_src_over_1to1(dst_row: &mut [u8], src_row: &[u8], format: PixelFormat, alpha: AlphaMode, op_u8: u32) {
    #[cfg(target_endian = "little")]
    {
        // SAFETY: `u32` has no invalid bit patterns; `align_to` / `align_to_mut` ensure alignment.
        let ((dh, dm, dt), (sh, sm, st)) = unsafe { (dst_row.align_to_mut::<u32>(), src_row.align_to::<u32>()) };
        if dh.is_empty() && dt.is_empty() && sh.is_empty() && st.is_empty() {
            match (format, alpha, op_u8) {
                (PixelFormat::B8G8R8A8, AlphaMode::Ignore, 255) => {
                    for (d, &s) in dm.iter_mut().zip(sm) {
                        *d = s | 0xFF00_0000;
                    }
                }
                (PixelFormat::R8G8B8A8, AlphaMode::Ignore, 255) => {
                    for (d, &s) in dm.iter_mut().zip(sm) {
                        *d = swap_rb_u32(s) | 0xFF00_0000;
                    }
                }
                (PixelFormat::B8G8R8A8, AlphaMode::Premultiplied | AlphaMode::Unspecified, 255) => {
                    for (d, &s) in dm.iter_mut().zip(sm) {
                        *d = blend_src_over_u32(*d, s);
                    }
                }
                (PixelFormat::R8G8B8A8, AlphaMode::Premultiplied | AlphaMode::Unspecified, 255) => {
                    for (d, &s) in dm.iter_mut().zip(sm) {
                        *d = blend_src_over_u32(*d, swap_rb_u32(s));
                    }
                }
                (PixelFormat::B8G8R8A8, AlphaMode::Ignore, op) => {
                    let inv_a = 255 - op;
                    for (d, &s) in dm.iter_mut().zip(sm) {
                        let spx = scale_bgra_u32(s | 0xFF00_0000, op);
                        let d_rb = mul_div255_pair(*d & 0x00FF_00FF, inv_a);
                        let d_ag = mul_div255_pair((*d >> 8) & 0x00FF_00FF, inv_a);
                        *d =
                            sat_add_pair(spx & 0x00FF_00FF, d_rb) | (sat_add_pair((spx >> 8) & 0x00FF_00FF, d_ag) << 8);
                    }
                }
                (PixelFormat::B8G8R8A8, AlphaMode::Premultiplied | AlphaMode::Unspecified, op) => {
                    for (d, &s) in dm.iter_mut().zip(sm) {
                        *d = blend_src_over_u32(*d, scale_bgra_u32(s, op));
                    }
                }
                (PixelFormat::R8G8B8A8, alpha_m, op) => {
                    for (d, &s) in dm.iter_mut().zip(sm) {
                        let spx = scale_bgra_u32(convert_src_u32(s, PixelFormat::R8G8B8A8, alpha_m), op);
                        *d = blend_src_over_u32(*d, spx);
                    }
                }
            }
            return;
        }
    }
    for (d, s) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
        let raw = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
        let mut spx = convert_src_u32(raw, format, alpha);
        if op_u8 < 255 {
            spx = scale_bgra_u32(spx, op_u8);
        }
        let dpx = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
        d.copy_from_slice(&blend_src_over_u32(dpx, spx).to_le_bytes());
    }
}

const FP_SHIFT: u32 = 28;
const FP_SCALE: f64 = (1u64 << FP_SHIFT) as f64;
const FP_FRAC_MASK: i64 = (1i64 << FP_SHIFT) - 1;

#[allow(clippy::too_many_arguments)]
#[inline]
fn blit_row_scaled_nearest(
    dst_row: &mut [u8],
    src_row: &[u8],
    max_x: usize,
    sx0_fp: i64,
    step_fp: i64,
    format: PixelFormat,
    alpha: AlphaMode,
    op_u8: u32,
) {
    #[cfg(target_endian = "little")]
    {
        // SAFETY: `u32` has no invalid bit patterns; `align_to` / `align_to_mut` ensure alignment.
        let ((dh, dm, dt), (sh, sm, st)) = unsafe { (dst_row.align_to_mut::<u32>(), src_row.align_to::<u32>()) };
        if dh.is_empty() && dt.is_empty() && sh.is_empty() && st.is_empty() {
            let mut sx_fp = sx0_fp;
            for d in dm.iter_mut() {
                let ix = ((sx_fp >> FP_SHIFT).max(0) as usize).min(max_x);
                let mut spx = convert_src_u32(sm[ix], format, alpha);
                if op_u8 < 255 {
                    spx = scale_bgra_u32(spx, op_u8);
                }
                *d = blend_src_over_u32(*d, spx);
                sx_fp += step_fp;
            }
            return;
        }
    }
    let mut sx_fp = sx0_fp;
    for d in dst_row.chunks_exact_mut(4) {
        let ix = ((sx_fp >> FP_SHIFT).max(0) as usize).min(max_x);
        let o = ix * 4;
        let raw = u32::from_le_bytes([src_row[o], src_row[o + 1], src_row[o + 2], src_row[o + 3]]);
        let mut spx = convert_src_u32(raw, format, alpha);
        if op_u8 < 255 {
            spx = scale_bgra_u32(spx, op_u8);
        }
        let dpx = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
        d.copy_from_slice(&blend_src_over_u32(dpx, spx).to_le_bytes());
        sx_fp += step_fp;
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn blit_row_scaled_linear(
    dst_row: &mut [u8],
    src_row0: &[u8],
    src_row1: &[u8],
    max_x: usize,
    max_x_fp: i64,
    sx0_fp: i64,
    step_fp: i64,
    fy: u32,
    format: PixelFormat,
    alpha: AlphaMode,
    op_u8: u32,
) {
    #[cfg(target_endian = "little")]
    {
        // SAFETY: `u32` has no invalid bit patterns; `align_to` / `align_to_mut` ensure alignment.
        let ((dh, dm, dt), (s0h, s0m, s0t), (s1h, s1m, s1t)) =
            unsafe { (dst_row.align_to_mut::<u32>(), src_row0.align_to::<u32>(), src_row1.align_to::<u32>()) };
        if dh.is_empty() && dt.is_empty() && s0h.is_empty() && s0t.is_empty() && s1h.is_empty() && s1t.is_empty() {
            let mut sx_fp = sx0_fp;
            for d in dm.iter_mut() {
                let c_fp = sx_fp.clamp(0, max_x_fp);
                let x0 = (c_fp >> FP_SHIFT) as usize;
                let x1 = (x0 + 1).min(max_x);
                let fx = (((c_fp & FP_FRAC_MASK) + (1 << (FP_SHIFT - 9))) >> (FP_SHIFT - 8)) as u32;
                let interp_px = bilerp_u32(s0m[x0], s0m[x1], s1m[x0], s1m[x1], fx, fy);
                let mut spx = convert_src_u32(interp_px, format, alpha);
                if op_u8 < 255 {
                    spx = scale_bgra_u32(spx, op_u8);
                }
                *d = blend_src_over_u32(*d, spx);
                sx_fp += step_fp;
            }
            return;
        }
    }
    let mut sx_fp = sx0_fp;
    for d in dst_row.chunks_exact_mut(4) {
        let c_fp = sx_fp.clamp(0, max_x_fp);
        let x0 = (c_fp >> FP_SHIFT) as usize;
        let x1 = (x0 + 1).min(max_x);
        let fx = (((c_fp & FP_FRAC_MASK) + (1 << (FP_SHIFT - 9))) >> (FP_SHIFT - 8)) as u32;
        let o0 = x0 * 4;
        let o1 = x1 * 4;
        let p00 = convert_src_u32(
            u32::from_le_bytes([src_row0[o0], src_row0[o0 + 1], src_row0[o0 + 2], src_row0[o0 + 3]]),
            format,
            alpha,
        );
        let p10 = convert_src_u32(
            u32::from_le_bytes([src_row0[o1], src_row0[o1 + 1], src_row0[o1 + 2], src_row0[o1 + 3]]),
            format,
            alpha,
        );
        let p01 = convert_src_u32(
            u32::from_le_bytes([src_row1[o0], src_row1[o0 + 1], src_row1[o0 + 2], src_row1[o0 + 3]]),
            format,
            alpha,
        );
        let p11 = convert_src_u32(
            u32::from_le_bytes([src_row1[o1], src_row1[o1 + 1], src_row1[o1 + 2], src_row1[o1 + 3]]),
            format,
            alpha,
        );
        let mut spx = bilerp_u32(p00, p10, p01, p11, fx, fy);
        if op_u8 < 255 {
            spx = scale_bgra_u32(spx, op_u8);
        }
        let dpx = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
        d.copy_from_slice(&blend_src_over_u32(dpx, spx).to_le_bytes());
        sx_fp += step_fp;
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
    let op_u8 = to_u8(opacity) as u32;
    let sw = src.width as f32;
    let sh = src.height as f32;
    let src_stride = (src.width as usize) * 4;
    let fb_stride = (fb_w as usize) * 4;

    // Fast path: axis-aligned positive scale/translation with SourceOver.
    let axis_aligned = xform.m12.abs() < 1e-6 && xform.m21.abs() < 1e-6 && xform.m11 > 0.0 && xform.m22 > 0.0;
    if axis_aligned && matches!(mode, CompositeMode::SourceOver | CompositeMode::Inherit) {
        if op_u8 == 0 {
            return bounds;
        }
        // Restrict to pixels whose center `(x + 0.5, y + 0.5)` maps into `[0, sw) x [0, sh)`.
        let dev_l = xform.dx;
        let dev_t = xform.dy;
        let dev_r = xform.m11 * sw + xform.dx;
        let dev_b = xform.m22 * sh + xform.dy;
        let vx0 = clamp_to_i32(ceil_f32(dev_l - 0.5)).max(bounds.left);
        let vy0 = clamp_to_i32(ceil_f32(dev_t - 0.5)).max(bounds.top);
        let mut vx1 = clamp_to_i32(ceil_f32(dev_r - 0.5)).min(bounds.right);
        let mut vy1 = clamp_to_i32(ceil_f32(dev_b - 0.5)).min(bounds.bottom);
        while vx1 > vx0 && (vx1 as f32 - 0.5) >= dev_r {
            vx1 -= 1;
        }
        while vy1 > vy0 && (vy1 as f32 - 0.5) >= dev_b {
            vy1 -= 1;
        }
        if vx1 <= vx0 || vy1 <= vy0 {
            return bounds;
        }

        // Ultra-fast 1:1 unscaled translation (nearest or exact-integer linear).
        let is_unit_scale = (xform.m11 - 1.0).abs() < 1e-6 && (xform.m22 - 1.0).abs() < 1e-6;
        let exact_int_offset =
            (xform.dx - floor_f32(xform.dx)).abs() < 1e-4 && (xform.dy - floor_f32(xform.dy)).abs() < 1e-4;
        if is_unit_scale && (interp != InterpMode::Linear || exact_int_offset) {
            let sx0 = ((vx0 as f32 + 0.5 - xform.dx) as i32).clamp(0, src.width as i32 - 1) as usize;
            let sy0 = ((vy0 as f32 + 0.5 - xform.dy) as i32).clamp(0, src.height as i32 - 1) as usize;
            let span_px = ((vx1 - vx0) as usize).min(src.width as usize - sx0);
            let rows = ((vy1 - vy0) as usize).min(src.height as usize - sy0);
            let span_bytes = span_px * 4;
            let dx_bytes = (vx0 as usize) * 4;
            let sx_bytes = sx0 * 4;
            for r in 0..rows {
                let s_off = (sy0 + r) * src_stride + sx_bytes;
                let d_off = (vy0 as usize + r) * fb_stride + dx_bytes;
                blit_row_src_over_1to1(
                    &mut fb[d_off..d_off + span_bytes],
                    &src.data[s_off..s_off + span_bytes],
                    src.format,
                    src.alpha,
                    op_u8,
                );
            }
            return bounds;
        }

        // Axis-aligned scaled nearest or linear using 28-bit fixed-point X stepping.
        let step_x = f64::from(inv.m11);
        let step_y = f64::from(inv.m22);
        let span_bytes = ((vx1 - vx0) as usize) * 4;
        let dx_bytes = (vx0 as usize) * 4;
        let max_x = (src.width - 1) as usize;
        let max_y = (src.height - 1) as usize;
        let step_fp = (step_x * FP_SCALE + 0.5) as i64;
        match interp {
            InterpMode::Nearest | InterpMode::Inherit => {
                let sx_start = (f64::from(vx0) + 0.5) * f64::from(inv.m11) + f64::from(inv.dx);
                let mut sy = (f64::from(vy0) + 0.5) * f64::from(inv.m22) + f64::from(inv.dy);
                let sx0_fp = (sx_start * FP_SCALE + 0.5) as i64;
                for y in vy0..vy1 {
                    let iy = (sy.max(0.0) as u32).min(src.height - 1) as usize;
                    let s_off = iy * src_stride;
                    let d_off = (y as usize) * fb_stride + dx_bytes;
                    blit_row_scaled_nearest(
                        &mut fb[d_off..d_off + span_bytes],
                        &src.data[s_off..s_off + src_stride],
                        max_x,
                        sx0_fp,
                        step_fp,
                        src.format,
                        src.alpha,
                        op_u8,
                    );
                    sy += step_y;
                }
            }
            InterpMode::Linear => {
                let sx_start = (f64::from(vx0) + 0.5) * f64::from(inv.m11) + f64::from(inv.dx) - 0.5;
                let mut sy = (f64::from(vy0) + 0.5) * f64::from(inv.m22) + f64::from(inv.dy) - 0.5;
                let sx0_fp = (sx_start * FP_SCALE + 0.5) as i64;
                let max_x_fp = (max_x as i64) << FP_SHIFT;
                let max_yf = max_y as f64;
                for y in vy0..vy1 {
                    let cy = sy.clamp(0.0, max_yf);
                    let y0 = cy as usize;
                    let y1 = (y0 + 1).min(max_y);
                    let fy = ((cy - y0 as f64) * 256.0 + 0.5) as u32;
                    let r0_off = y0 * src_stride;
                    let r1_off = y1 * src_stride;
                    let d_off = (y as usize) * fb_stride + dx_bytes;
                    blit_row_scaled_linear(
                        &mut fb[d_off..d_off + span_bytes],
                        &src.data[r0_off..r0_off + src_stride],
                        &src.data[r1_off..r1_off + src_stride],
                        max_x,
                        max_x_fp,
                        sx0_fp,
                        step_fp,
                        fy,
                        src.format,
                        src.alpha,
                        op_u8,
                    );
                    sy += step_y;
                }
            }
        }
        return bounds;
    }

    // General fallback (rotation/skew/reflection or DestinationInvert/MinBlend) with incremental stepping.
    for y in bounds.top..bounds.bottom {
        let dy = y as f32 + 0.5;
        let mut sx = (bounds.left as f32 + 0.5) * inv.m11 + dy * inv.m21 + inv.dx;
        let mut sy = (bounds.left as f32 + 0.5) * inv.m12 + dy * inv.m22 + inv.dy;
        let row_off = (y as usize) * fb_stride;
        for x in bounds.left..bounds.right {
            if sx >= 0.0 && sy >= 0.0 && sx < sw && sy < sh {
                let sample = match interp {
                    InterpMode::Linear => sample_bilinear(src, sx - 0.5, sy - 0.5),
                    InterpMode::Nearest | InterpMode::Inherit => {
                        let ix = (sx as u32).min(src.width - 1);
                        let iy = (sy as u32).min(src.height - 1);
                        src.read_bgra_f32(ix, iy)
                    }
                };
                let s = [sample[0] * opacity, sample[1] * opacity, sample[2] * opacity, sample[3] * opacity];
                let dst_off = row_off + (x as usize) * 4;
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
            sx += inv.m11;
            sy += inv.m12;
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

    #[test]
    fn fast_blit_paths_match_float_reference() {
        let mut src_data = vec![0u8; 8 * 8 * 4];
        for y in 0..8usize {
            for x in 0..8usize {
                let o = (y * 8 + x) * 4;
                let a = if (x + y) % 3 == 0 { 255u8 } else { 180u8 };
                src_data[o] = ((x * 20) as u8).min(a);
                src_data[o + 1] = ((y * 20) as u8).min(a);
                src_data[o + 2] = (((x + y) * 12) as u8).min(a);
                src_data[o + 3] = a;
            }
        }
        let cases = [
            (
                PixelFormat::B8G8R8A8,
                AlphaMode::Premultiplied,
                Matrix3x2::translation(2.0, 3.0),
                1.0,
                InterpMode::Nearest,
            ),
            (PixelFormat::R8G8B8A8, AlphaMode::Ignore, Matrix3x2::translation(1.0, 2.0), 0.65, InterpMode::Nearest),
            (
                PixelFormat::B8G8R8A8,
                AlphaMode::Premultiplied,
                Matrix3x2::scale(1.75, 1.5).then(Matrix3x2::translation(1.0, 1.0)),
                0.8,
                InterpMode::Nearest,
            ),
            (
                PixelFormat::R8G8B8A8,
                AlphaMode::Ignore,
                Matrix3x2::scale(2.0, 2.0).then(Matrix3x2::translation(0.0, 0.0)),
                0.75,
                InterpMode::Linear,
            ),
        ];
        let clip = RectI::new(0, 0, 16, 16);
        for (fmt, alpha, xform, op, interp) in cases {
            let pb = PixelBuffer { width: 8, height: 8, format: fmt, alpha, data: &src_data };
            let mut fb_fast = solid_bgra(16, 16, [40, 80, 120, 255]);
            let mut fb_ref = fb_fast.clone();
            blit_transformed(&pb, xform, clip, op, CompositeMode::SourceOver, interp, &mut fb_fast, 16, 16);

            let inv = xform.inverse().unwrap();
            for y in 0..16i32 {
                for x in 0..16i32 {
                    let (sx, sy) = inv.transform_point(x as f32 + 0.5, y as f32 + 0.5);
                    if sx < 0.0 || sy < 0.0 || sx >= 8.0 || sy >= 8.0 {
                        continue;
                    }
                    let sample = match interp {
                        InterpMode::Linear => sample_bilinear(&pb, sx - 0.5, sy - 0.5),
                        InterpMode::Nearest | InterpMode::Inherit => {
                            pb.read_bgra_f32((sx as u32).min(7), (sy as u32).min(7))
                        }
                    };
                    let s = [sample[0] * op, sample[1] * op, sample[2] * op, sample[3] * op];
                    let o = ((y * 16 + x) * 4) as usize;
                    let inv_a = 1.0 - s[3];
                    for ch in 0..4 {
                        let d = fb_ref[o + ch] as f32 / 255.0;
                        fb_ref[o + ch] = to_u8((s[ch] + d * inv_a).clamp(0.0, 1.0));
                    }
                }
            }
            for i in 0..fb_fast.len() {
                assert!(
                    (i32::from(fb_fast[i]) - i32::from(fb_ref[i])).abs() <= 2,
                    "mismatch at byte {i} ({fmt:?}, {alpha:?}, {interp:?}): fast={} ref={}",
                    fb_fast[i],
                    fb_ref[i]
                );
            }
        }
    }
}
