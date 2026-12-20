//! Host-testable logic for Poly's `IOSurface.framework`.
//!
//! Covers the behaviour described by the 19 spec sheets in
//! `specs/macos/IOSurface.framework` and the constants of the public
//! `<IOSurface/IOSurfaceTypes.h>` and `<IOKit/IOReturn.h>` headers:
//!
//! - Property alignment and maxima (`IOSurfaceAlignProperty`,
//!   `IOSurfaceGetPropertyAlignment`, `IOSurfaceGetPropertyMaximum`).
//! - Surface and plane geometry validation and page-aligned sizing (16 KiB
//!   pages, 128-byte default row alignment, matching the Apple silicon specs).
//! - Lock state with separate read-only and read-write counters and a seed
//!   incremented only by read-write locks.
//! - Per-process use counts and `IOSurfaceIsInUse` (including live Mach port
//!   references).
//! - Process-local surface ID generation and lookup table.
//!
//! `no_std` with `alloc` so the Mach-O framework dylib uses the exact same
//! code that unit tests run on Windows and Linux hosts.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

/// Page size observed in the `specs/macos/IOSurface.framework` sheets (Apple
/// silicon kernel page size, 16 KiB).
pub const PAGE_SIZE: usize = 16_384;

/// Default row alignment for `kIOSurfaceBytesPerRow` and plane rows.
/// Always a multiple of [`MIN_BYTES_PER_ROW_ALIGNMENT`] (16 bytes).
pub const BYTES_PER_ROW_ALIGNMENT: usize = 128;

/// Minimum required row alignment for pixel buffers (BGRA8/RGBA8).
pub const MIN_BYTES_PER_ROW_ALIGNMENT: usize = 16;

/// FourCC pixel format for 32-bit BGRA (`'BGRA'`, `kCVPixelFormatType_32BGRA`).
pub const PIXEL_FORMAT_BGRA8: u32 = u32::from_be_bytes(*b"BGRA");

/// FourCC pixel format for 32-bit RGBA (`'RGBA'`, `kCVPixelFormatType_32RGBA`).
pub const PIXEL_FORMAT_RGBA8: u32 = u32::from_be_bytes(*b"RGBA");

/// Reported maximum width (`IOSurfaceGetPropertyMaximum(kIOSurfaceWidth)`).
pub const MAX_WIDTH: usize = 16_384;

/// Reported maximum height (`IOSurfaceGetPropertyMaximum(kIOSurfaceHeight)`).
pub const MAX_HEIGHT: usize = 16_384;

/// Reported maximum row stride (`IOSurfaceGetPropertyMaximum(kIOSurfaceBytesPerRow)`).
pub const MAX_BYTES_PER_ROW: usize = 32_768;

/// Conservative upper bound on a single surface allocation (1 GiB) so absurd
/// dimensions such as 100000×100000×4 fail cleanly with `None`.
pub const MAX_ALLOC_BYTES: usize = 1024 * 1024 * 1024;

/// `kIOReturnSuccess` (`<IOKit/IOReturn.h>`).
pub const IO_RETURN_SUCCESS: i32 = 0;

/// `kIOReturnBadArgument` (`<IOKit/IOReturn.h>`).
pub const IO_RETURN_BAD_ARGUMENT: i32 = 0xe000_02c2u32 as i32;

/// `kIOSurfaceLockReadOnly` (`<IOSurface/IOSurfaceTypes.h>`).
pub const LOCK_READ_ONLY: u32 = 1 << 0;

/// `kIOSurfaceLockAvoidSync` (`<IOSurface/IOSurfaceTypes.h>`).
pub const LOCK_AVOID_SYNC: u32 = 1 << 1;

/// Property names recognised by `IOSurfaceAlignProperty`,
/// `IOSurfaceGetPropertyAlignment`, and `IOSurfaceGetPropertyMaximum`.
pub const KEY_WIDTH: &str = "IOSurfaceWidth";
pub const KEY_HEIGHT: &str = "IOSurfaceHeight";
pub const KEY_BYTES_PER_ELEMENT: &str = "IOSurfaceBytesPerElement";
pub const KEY_BYTES_PER_ROW: &str = "IOSurfaceBytesPerRow";
pub const KEY_ALLOC_SIZE: &str = "IOSurfaceAllocSize";

/// Round `value` up to a multiple of `align` (which must be non-zero).
/// Returns `0` for `0` and saturates rather than wrapping on overflow.
pub fn align_up(value: usize, align: usize) -> usize {
    if value == 0 || align <= 1 {
        return value;
    }
    let rem = value % align;
    if rem == 0 { value } else { value.saturating_add(align - rem) }
}

/// `IOSurfaceGetPropertyAlignment(property)`.
pub fn property_alignment(property: &str) -> usize {
    if property == KEY_BYTES_PER_ROW { BYTES_PER_ROW_ALIGNMENT } else { 1 }
}

/// `IOSurfaceAlignProperty(property, value)`.
pub fn align_property(property: &str, value: usize) -> usize {
    align_up(value, property_alignment(property))
}

/// `IOSurfaceGetPropertyMaximum(property)`.
pub fn property_maximum(property: &str) -> usize {
    match property {
        KEY_WIDTH => MAX_WIDTH,
        KEY_HEIGHT => MAX_HEIGHT,
        KEY_BYTES_PER_ROW => MAX_BYTES_PER_ROW,
        _ => 0,
    }
}

/// Raw plane specification extracted from an entry of `kIOSurfacePlaneInfo`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlaneSpec {
    pub width: usize,
    pub height: usize,
    pub bytes_per_element: usize,
    pub element_width: Option<usize>,
    pub element_height: Option<usize>,
    pub bytes_per_row: Option<usize>,
    pub offset: Option<usize>,
    pub size: Option<usize>,
}

/// Raw surface specification extracted from the `CFDictionary` passed to
/// `IOSurfaceCreate`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SurfaceSpec {
    pub width: Option<usize>,
    pub height: Option<usize>,
    pub bytes_per_element: Option<usize>,
    pub bytes_per_row: Option<usize>,
    pub alloc_size: Option<usize>,
    pub element_width: Option<usize>,
    pub element_height: Option<usize>,
    pub pixel_format: u32,
    pub is_global: bool,
    pub planes: Option<Vec<PlaneSpec>>,
}

/// Validated layout of one plane inside a planar surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlaneLayout {
    pub width: usize,
    pub height: usize,
    pub bytes_per_element: usize,
    pub element_width: usize,
    pub element_height: usize,
    pub bytes_per_row: usize,
    pub offset: usize,
    pub size: usize,
}

/// Validated surface layout produced by [`SurfaceLayout::from_spec`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceLayout {
    pub width: usize,
    pub height: usize,
    pub bytes_per_element: usize,
    pub element_width: usize,
    pub element_height: usize,
    pub bytes_per_row: usize,
    pub alloc_size: usize,
    pub pixel_format: u32,
    pub is_global: bool,
    /// Empty for non-planar surfaces (`IOSurfaceGetPlaneCount` returns 0).
    pub planes: Vec<PlaneLayout>,
}

/// Number of elements along one axis given pixel extent and element extent.
fn element_count(extent: usize, elem: usize) -> Option<usize> {
    if extent == 0 || elem == 0 {
        return None;
    }
    Some(extent.div_ceil(elem))
}

/// Minimum bytes required to store rows of `bpr` bytes across `rows` rows,
/// where the final row only needs `min_row_bytes`.
fn required_bytes(rows: usize, bpr: usize, min_row_bytes: usize) -> Option<usize> {
    if rows == 0 {
        return None;
    }
    rows.checked_sub(1)?.checked_mul(bpr)?.checked_add(min_row_bytes)
}

fn align_up_checked(value: usize, align: usize) -> Option<usize> {
    if value == 0 || align <= 1 {
        return Some(value);
    }
    let rem = value % align;
    if rem == 0 { Some(value) } else { value.checked_add(align - rem) }
}

impl SurfaceLayout {
    /// Validate `spec` and compute row strides, plane offsets, and total
    /// allocation size. Returns `None` for any invalid or unallocatable spec.
    pub fn from_spec(spec: &SurfaceSpec) -> Option<Self> {
        let elem_w = spec.element_width.unwrap_or(1);
        let elem_h = spec.element_height.unwrap_or(1);
        if elem_w == 0 || elem_h == 0 {
            return None;
        }

        if let Some(raw_planes) = &spec.planes {
            // An empty plane array is explicitly refused by IOSurfaceCreate.
            if raw_planes.is_empty() {
                return None;
            }
            let explicit_offsets = raw_planes.iter().any(|p| p.offset.is_some());
            let mut planes = Vec::with_capacity(raw_planes.len());
            let mut cursor = 0usize;
            let mut max_end = 0usize;
            let mut p0_default_bpr = 0usize;

            for (i, rp) in raw_planes.iter().enumerate() {
                let pe_w = rp.element_width.unwrap_or(1);
                let pe_h = rp.element_height.unwrap_or(1);
                if rp.width == 0 || rp.height == 0 || rp.bytes_per_element == 0 || pe_w == 0 || pe_h == 0 {
                    return None;
                }
                let cols = element_count(rp.width, pe_w)?;
                let rows = element_count(rp.height, pe_h)?;
                let min_bpr = cols.checked_mul(rp.bytes_per_element)?;
                let default_bpr = align_up_checked(min_bpr, BYTES_PER_ROW_ALIGNMENT)?;
                if i == 0 {
                    p0_default_bpr = default_bpr;
                }
                let bpr = match rp.bytes_per_row {
                    Some(given) if given >= min_bpr => given,
                    Some(_) => return None,
                    None => default_bpr,
                };
                let min_size = required_bytes(rows, bpr, min_bpr)?;
                let full_rows = rows.checked_mul(bpr)?;
                let default_size = align_up_checked(full_rows, PAGE_SIZE)?;
                let size = match rp.size {
                    Some(given) if given >= min_size => given,
                    Some(_) => return None,
                    None if explicit_offsets => full_rows,
                    None => default_size,
                };
                let offset = match rp.offset {
                    Some(given) => given,
                    None => cursor,
                };
                let end = offset.checked_add(size)?;
                if end > max_end {
                    max_end = end;
                }
                cursor = if explicit_offsets { end } else { align_up_checked(end, PAGE_SIZE)? };
                planes.push(PlaneLayout {
                    width: rp.width,
                    height: rp.height,
                    bytes_per_element: rp.bytes_per_element,
                    element_width: pe_w,
                    element_height: pe_h,
                    bytes_per_row: bpr,
                    offset,
                    size,
                });
            }

            let min_alloc = if explicit_offsets { max_end } else { cursor };
            let default_alloc = align_up_checked(max_end, PAGE_SIZE)?;
            let alloc_size = match spec.alloc_size {
                Some(given) if given >= min_alloc => given,
                Some(_) => return None,
                None => default_alloc,
            };
            if alloc_size == 0 || alloc_size > MAX_ALLOC_BYTES {
                return None;
            }
            let p0 = planes[0];
            // Spec note (`IOSurfaceGetBytesPerRow`): for a planar surface with
            // an explicit plane 0 row stride, the top-level stride stays the
            // default aligned stride unless `kIOSurfaceBytesPerRow` is passed.
            let min_surface_bpr = element_count(p0.width, p0.element_width)?.checked_mul(p0.bytes_per_element)?;
            let bytes_per_row = match spec.bytes_per_row {
                Some(given) if given >= min_surface_bpr => given,
                Some(_) => return None,
                None => p0_default_bpr,
            };
            return Some(SurfaceLayout {
                width: p0.width,
                height: p0.height,
                bytes_per_element: p0.bytes_per_element,
                element_width: p0.element_width,
                element_height: p0.element_height,
                bytes_per_row,
                alloc_size,
                pixel_format: spec.pixel_format,
                is_global: spec.is_global,
                planes,
            });
        }

        let width = spec.width?;
        let height = spec.height?;
        let bpe = spec.bytes_per_element.unwrap_or(1);
        if width == 0 || height == 0 || bpe == 0 {
            return None;
        }
        let cols = element_count(width, elem_w)?;
        let rows = element_count(height, elem_h)?;
        let min_bpr = cols.checked_mul(bpe)?;
        let bytes_per_row = match spec.bytes_per_row {
            Some(given) if given >= min_bpr => given,
            Some(_) => return None,
            None => align_up_checked(min_bpr, BYTES_PER_ROW_ALIGNMENT)?,
        };
        let min_alloc = required_bytes(rows, bytes_per_row, min_bpr)?;
        let default_alloc = align_up_checked(rows.checked_mul(bytes_per_row)?, PAGE_SIZE)?;
        let alloc_size = match spec.alloc_size {
            Some(given) if given >= min_alloc => given,
            Some(_) => return None,
            None => default_alloc,
        };
        if alloc_size == 0 || alloc_size > MAX_ALLOC_BYTES {
            return None;
        }
        Some(SurfaceLayout {
            width,
            height,
            bytes_per_element: bpe,
            element_width: elem_w,
            element_height: elem_h,
            bytes_per_row,
            alloc_size,
            pixel_format: spec.pixel_format,
            is_global: spec.is_global,
            planes: Vec::new(),
        })
    }

    pub fn plane_count(&self) -> usize {
        self.planes.len()
    }

    pub fn width_of_plane(&self, index: usize) -> usize {
        if self.planes.is_empty() {
            if index == 0 { self.width } else { 0 }
        } else {
            self.planes.get(index).map_or(0, |p| p.width)
        }
    }

    pub fn height_of_plane(&self, index: usize) -> usize {
        if self.planes.is_empty() {
            if index == 0 { self.height } else { 0 }
        } else {
            self.planes.get(index).map_or(0, |p| p.height)
        }
    }

    pub fn bytes_per_element_of_plane(&self, index: usize) -> usize {
        if self.planes.is_empty() {
            if index == 0 { self.bytes_per_element } else { 0 }
        } else {
            self.planes.get(index).map_or(0, |p| p.bytes_per_element)
        }
    }

    pub fn bytes_per_row_of_plane(&self, index: usize) -> usize {
        if self.planes.is_empty() {
            if index == 0 { self.bytes_per_row } else { 0 }
        } else {
            self.planes.get(index).map_or(0, |p| p.bytes_per_row)
        }
    }

    pub fn offset_of_plane(&self, index: usize) -> Option<usize> {
        if self.planes.is_empty() {
            if index == 0 { Some(0) } else { None }
        } else {
            self.planes.get(index).map(|p| p.offset)
        }
    }

    pub fn element_width_of_plane(&self, index: usize) -> usize {
        if self.planes.is_empty() {
            if index == 0 { self.element_width } else { 0 }
        } else {
            self.planes.get(index).map_or(0, |p| p.element_width)
        }
    }

    pub fn element_height_of_plane(&self, index: usize) -> usize {
        if self.planes.is_empty() {
            if index == 0 { self.element_height } else { 0 }
        } else {
            self.planes.get(index).map_or(0, |p| p.element_height)
        }
    }
}

/// Mutable lock, seed, and use-count state of a surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SurfaceState {
    pub seed: u32,
    pub ro_locks: u32,
    pub rw_locks: u32,
    pub use_count: u32,
    pub port_refs: u32,
}

impl SurfaceState {
    pub const fn new() -> Self {
        Self { seed: 0, ro_locks: 0, rw_locks: 0, use_count: 0, port_refs: 0 }
    }

    /// Acquire a read-only or read-write lock. Returns `(io_return, seed)`.
    pub fn lock(&mut self, options: u32) -> (i32, u32) {
        if options & LOCK_READ_ONLY != 0 {
            self.ro_locks = self.ro_locks.saturating_add(1);
        } else {
            self.rw_locks = self.rw_locks.saturating_add(1);
            self.seed = self.seed.wrapping_add(1);
        }
        (IO_RETURN_SUCCESS, self.seed)
    }

    /// Release a read-only or read-write lock. Returns `(io_return, seed)`.
    pub fn unlock(&mut self, options: u32) -> (i32, u32) {
        let counter = if options & LOCK_READ_ONLY != 0 { &mut self.ro_locks } else { &mut self.rw_locks };
        if *counter == 0 {
            return (IO_RETURN_BAD_ARGUMENT, self.seed);
        }
        *counter -= 1;
        (IO_RETURN_SUCCESS, self.seed)
    }

    pub fn increment_use_count(&mut self) {
        self.use_count = self.use_count.saturating_add(1);
    }

    pub fn decrement_use_count(&mut self) {
        self.use_count = self.use_count.saturating_sub(1);
    }

    pub fn add_port_ref(&mut self) {
        self.port_refs = self.port_refs.saturating_add(1);
    }

    pub fn remove_port_ref(&mut self) {
        self.port_refs = self.port_refs.saturating_sub(1);
    }

    pub fn is_in_use(&self) -> bool {
        self.use_count > 0 || self.port_refs > 0
    }
}

/// Process-local surface ID generator and lookup map.
#[derive(Debug)]
pub struct IdRegistry<T> {
    next_id: u32,
    entries: BTreeMap<u32, T>,
}

impl<T> Default for IdRegistry<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> IdRegistry<T> {
    pub const fn new() -> Self {
        Self { next_id: 1, entries: BTreeMap::new() }
    }

    pub fn insert(&mut self, value: T) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.entries.insert(id, value);
        id
    }

    pub fn get(&self, id: u32) -> Option<&T> {
        if id == 0 { None } else { self.entries.get(&id) }
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut T> {
        if id == 0 { None } else { self.entries.get_mut(&id) }
    }

    pub fn remove(&mut self, id: u32) -> Option<T> {
        self.entries.remove(&id)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Axis-aligned pixel rectangle used to track dirty regions on an IOSurface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirtyRect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl DirtyRect {
    pub const fn new(x: usize, y: usize, width: usize, height: usize) -> Self {
        Self { x, y, width, height }
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Bounding rectangle containing both `self` and `other`.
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

    /// Clamp `self` to `[0, max_w) x [0, max_h)`.
    pub fn clamp(self, max_w: usize, max_h: usize) -> Option<Self> {
        if self.is_empty() || self.x >= max_w || self.y >= max_h {
            return None;
        }
        let w = self.width.min(max_w - self.x);
        let h = self.height.min(max_h - self.y);
        (w > 0 && h > 0).then_some(Self { x: self.x, y: self.y, width: w, height: h })
    }
}

/// Host-testable pixel-backed IOSurface buffer with lock/seed/use-count state,
/// dirty-rect tracking, and BGRA8 snapshot readback for compositing.
#[derive(Clone, Debug)]
pub struct SurfaceBuffer {
    pub id: u32,
    pub layout: SurfaceLayout,
    pub state: SurfaceState,
    data: Vec<u8>,
    dirty: Option<DirtyRect>,
}

impl SurfaceBuffer {
    /// Allocate a zero-filled surface buffer matching `spec`.
    pub fn new(id: u32, spec: &SurfaceSpec) -> Option<Self> {
        let layout = SurfaceLayout::from_spec(spec)?;
        let data = zero_buffer(layout.alloc_size);
        Some(Self { id, layout, state: SurfaceState::new(), data, dirty: None })
    }

    /// Allocate a zero-filled 32-bit BGRA8 surface buffer (`bytes_per_row`
    /// is 128-byte aligned, which is also 16-byte aligned).
    pub fn new_bgra8(id: u32, width: usize, height: usize) -> Option<Self> {
        Self::new(
            id,
            &SurfaceSpec {
                width: Some(width),
                height: Some(height),
                bytes_per_element: Some(4),
                pixel_format: PIXEL_FORMAT_BGRA8,
                ..Default::default()
            },
        )
    }

    /// Allocate a zero-filled 32-bit RGBA8 surface buffer (`bytes_per_row`
    /// is 128-byte aligned, which is also 16-byte aligned).
    pub fn new_rgba8(id: u32, width: usize, height: usize) -> Option<Self> {
        Self::new(
            id,
            &SurfaceSpec {
                width: Some(width),
                height: Some(height),
                bytes_per_element: Some(4),
                pixel_format: PIXEL_FORMAT_RGBA8,
                ..Default::default()
            },
        )
    }

    pub fn width(&self) -> usize {
        self.layout.width
    }

    pub fn height(&self) -> usize {
        self.layout.height
    }

    pub fn bytes_per_row(&self) -> usize {
        self.layout.bytes_per_row
    }

    pub fn bytes_per_element(&self) -> usize {
        self.layout.bytes_per_element
    }

    pub fn pixel_format(&self) -> u32 {
        self.layout.pixel_format
    }

    pub fn seed(&self) -> u32 {
        self.state.seed
    }

    pub fn use_count(&self) -> u32 {
        self.state.use_count
    }

    pub fn is_in_use(&self) -> bool {
        self.state.is_in_use()
    }

    pub fn increment_use_count(&mut self) {
        self.state.increment_use_count();
    }

    pub fn decrement_use_count(&mut self) {
        self.state.decrement_use_count();
    }

    pub fn lock(&mut self, options: u32) -> (i32, u32) {
        self.state.lock(options)
    }

    /// Unlock the surface. A successful read-write unlock marks the full
    /// surface dirty so downstream compositors know the backing pixels changed.
    pub fn unlock(&mut self, options: u32) -> (i32, u32) {
        let (rc, seed) = self.state.unlock(options);
        if rc == IO_RETURN_SUCCESS && options & LOCK_READ_ONLY == 0 {
            self.mark_all_dirty();
        }
        (rc, seed)
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn data_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }

    /// Mark a sub-rectangle dirty (clamped to surface bounds).
    pub fn mark_dirty(&mut self, rect: DirtyRect) {
        if let Some(clamped) = rect.clamp(self.layout.width, self.layout.height) {
            self.dirty = Some(match self.dirty {
                Some(prev) => prev.union(clamped),
                None => clamped,
            });
        }
    }

    pub fn mark_all_dirty(&mut self) {
        if self.layout.width > 0 && self.layout.height > 0 {
            self.dirty = Some(DirtyRect::new(0, 0, self.layout.width, self.layout.height));
        }
    }

    pub fn dirty_rect(&self) -> Option<DirtyRect> {
        self.dirty
    }

    pub fn take_dirty_rect(&mut self) -> Option<DirtyRect> {
        self.dirty.take()
    }

    pub fn clear_dirty(&mut self) {
        self.dirty = None;
    }

    /// Write a single pixel in little-endian BGRA8 (`[b, g, r, a]`) format,
    /// swizzling automatically when the surface uses `PIXEL_FORMAT_RGBA8`.
    pub fn write_pixel_bgra(&mut self, x: usize, y: usize, bgra: u32) -> bool {
        if x >= self.layout.width || y >= self.layout.height || self.layout.bytes_per_element != 4 {
            return false;
        }
        let off = y.saturating_mul(self.layout.bytes_per_row).saturating_add(x.saturating_mul(4));
        if off.saturating_add(4) > self.data.len() {
            return false;
        }
        let [b, g, r, a] = bgra.to_le_bytes();
        if self.layout.pixel_format == PIXEL_FORMAT_RGBA8 {
            self.data[off..off + 4].copy_from_slice(&[r, g, b, a]);
        } else {
            self.data[off..off + 4].copy_from_slice(&[b, g, r, a]);
        }
        self.mark_dirty(DirtyRect::new(x, y, 1, 1));
        true
    }

    /// Read a single pixel as little-endian BGRA8 (`0xAARRGGBB` / `[b, g, r, a]`).
    pub fn read_pixel_bgra(&self, x: usize, y: usize) -> Option<u32> {
        if x >= self.layout.width || y >= self.layout.height {
            return None;
        }
        let bpe = self.layout.bytes_per_element;
        let off = y.saturating_mul(self.layout.bytes_per_row).saturating_add(x.saturating_mul(bpe));
        match bpe {
            4 if off.saturating_add(4) <= self.data.len() => {
                let p = &self.data[off..off + 4];
                if self.layout.pixel_format == PIXEL_FORMAT_RGBA8 {
                    Some(u32::from_le_bytes([p[2], p[1], p[0], p[3]]))
                } else {
                    Some(u32::from_le_bytes([p[0], p[1], p[2], p[3]]))
                }
            }
            1 if off < self.data.len() => {
                let g = self.data[off];
                Some(u32::from_le_bytes([g, g, g, 0xff]))
            }
            _ => None,
        }
    }

    /// Copy and convert the surface contents into a tightly packed
    /// `width * height` slice of little-endian BGRA8 `u32` pixels (`[b, g, r, a]`).
    pub fn snapshot_bgra(&self) -> Vec<u32> {
        let w = self.layout.width;
        let h = self.layout.height;
        let bpr = self.layout.bytes_per_row;
        let bpe = self.layout.bytes_per_element;
        let Some(total) = w.checked_mul(h) else {
            return Vec::new();
        };
        let mut out = vec![0u32; total];
        match bpe {
            4 => {
                let is_rgba = self.layout.pixel_format == PIXEL_FORMAT_RGBA8;
                for y in 0..h {
                    let row_off = y * bpr;
                    let dst_row = &mut out[y * w..(y + 1) * w];
                    for (x, slot) in dst_row.iter_mut().enumerate() {
                        let off = row_off + x * 4;
                        if off + 4 <= self.data.len() {
                            let p = &self.data[off..off + 4];
                            *slot = if is_rgba {
                                u32::from_le_bytes([p[2], p[1], p[0], p[3]])
                            } else {
                                u32::from_le_bytes([p[0], p[1], p[2], p[3]])
                            };
                        }
                    }
                }
            }
            1 => {
                for y in 0..h {
                    let row_off = y * bpr;
                    let dst_row = &mut out[y * w..(y + 1) * w];
                    for (x, slot) in dst_row.iter_mut().enumerate() {
                        if let Some(&g) = self.data.get(row_off + x) {
                            *slot = u32::from_le_bytes([g, g, g, 0xff]);
                        }
                    }
                }
            }
            _ => return Vec::new(),
        }
        out
    }

    /// Fill the entire visible surface with a single little-endian BGRA8 color
    /// and mark the full surface dirty.
    pub fn fill_bgra(&mut self, bgra: u32) {
        if self.layout.bytes_per_element != 4 {
            return;
        }
        let [b, g, r, a] = bgra.to_le_bytes();
        let px = if self.layout.pixel_format == PIXEL_FORMAT_RGBA8 { [r, g, b, a] } else { [b, g, r, a] };
        let w = self.layout.width;
        let h = self.layout.height;
        let bpr = self.layout.bytes_per_row;
        for y in 0..h {
            let row_off = y * bpr;
            for x in 0..w {
                let off = row_off + x * 4;
                if off + 4 <= self.data.len() {
                    self.data[off..off + 4].copy_from_slice(&px);
                }
            }
        }
        self.mark_all_dirty();
    }
}

/// Process-local store of live [`SurfaceBuffer`] objects keyed by surface ID.
#[derive(Debug, Default)]
pub struct SurfaceStore {
    registry: IdRegistry<SurfaceBuffer>,
}

impl SurfaceStore {
    pub const fn new() -> Self {
        Self { registry: IdRegistry::new() }
    }

    pub fn create(&mut self, spec: &SurfaceSpec) -> Option<u32> {
        let layout = SurfaceLayout::from_spec(spec)?;
        let data = zero_buffer(layout.alloc_size);
        let id = self.registry.insert(SurfaceBuffer { id: 0, layout, state: SurfaceState::new(), data, dirty: None });
        if let Some(buf) = self.registry.get_mut(id) {
            buf.id = id;
        }
        Some(id)
    }

    pub fn create_bgra8(&mut self, width: usize, height: usize) -> Option<u32> {
        self.create(&SurfaceSpec {
            width: Some(width),
            height: Some(height),
            bytes_per_element: Some(4),
            pixel_format: PIXEL_FORMAT_BGRA8,
            ..Default::default()
        })
    }

    pub fn create_rgba8(&mut self, width: usize, height: usize) -> Option<u32> {
        self.create(&SurfaceSpec {
            width: Some(width),
            height: Some(height),
            bytes_per_element: Some(4),
            pixel_format: PIXEL_FORMAT_RGBA8,
            ..Default::default()
        })
    }

    pub fn get(&self, id: u32) -> Option<&SurfaceBuffer> {
        self.registry.get(id)
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut SurfaceBuffer> {
        self.registry.get_mut(id)
    }

    pub fn remove(&mut self, id: u32) -> Option<SurfaceBuffer> {
        self.registry.remove(id)
    }

    pub fn snapshot_bgra(&self, id: u32) -> Option<Vec<u32>> {
        Some(self.registry.get(id)?.snapshot_bgra())
    }

    pub fn len(&self) -> usize {
        self.registry.len()
    }

    pub fn is_empty(&self) -> bool {
        self.registry.is_empty()
    }
}

/// Allocate a zero-filled byte buffer of `size` bytes (used by host tests).
pub fn zero_buffer(size: usize) -> Vec<u8> {
    vec![0u8; size]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn align_property_and_maxima_match_spec() {
        assert_eq!(align_property(KEY_BYTES_PER_ROW, 0), 0);
        assert_eq!(align_property(KEY_BYTES_PER_ROW, 1), 128);
        assert_eq!(align_property(KEY_BYTES_PER_ROW, 100), 128);
        assert_eq!(align_property(KEY_BYTES_PER_ROW, 128), 128);
        assert_eq!(align_property(KEY_BYTES_PER_ROW, 129), 256);
        assert_eq!(align_property(KEY_BYTES_PER_ROW, 401), 512);
        assert_eq!(property_alignment(KEY_BYTES_PER_ROW), 128);

        for k in [KEY_WIDTH, KEY_HEIGHT, KEY_BYTES_PER_ELEMENT, KEY_ALLOC_SIZE, "UnknownKey"] {
            assert_eq!(align_property(k, 16_385), 16_385);
            assert_eq!(property_alignment(k), 1);
        }

        assert_eq!(property_maximum(KEY_WIDTH), 16_384);
        assert_eq!(property_maximum(KEY_HEIGHT), 16_384);
        assert_eq!(property_maximum(KEY_BYTES_PER_ROW), 32_768);
        assert_eq!(property_maximum(KEY_ALLOC_SIZE), 0);
        assert_eq!(property_maximum(KEY_BYTES_PER_ELEMENT), 0);
        assert_eq!(property_maximum("UnknownKey"), 0);
    }

    #[test]
    fn bytes_per_row_and_alloc_size_match_spec_table() {
        let bpr_cases = [
            (1, 4, 128),
            (32, 4, 128),
            (33, 4, 256),
            (64, 4, 256),
            (65, 4, 384),
            (100, 4, 512),
            (1000, 4, 4096),
            (1920, 4, 7680),
            (100, 1, 128),
            (100, 2, 256),
            (100, 3, 384),
            (100, 8, 896),
            (100, 16, 1664),
        ];
        for (w, bpe, want) in bpr_cases {
            let layout = SurfaceLayout::from_spec(&SurfaceSpec {
                width: Some(w),
                height: Some(10),
                bytes_per_element: Some(bpe),
                ..Default::default()
            })
            .unwrap();
            assert_eq!(layout.bytes_per_row, want, "w={w} bpe={bpe}");
        }

        let alloc_cases = [
            (1, 10, 16_384),
            (100, 1, 16_384),
            (100, 10, 16_384),
            (100, 100, 65_536),
            (100, 1000, 524_288),
            (100, 4096, 2_097_152),
            (1000, 10, 49_152),
            (1920, 10, 81_920),
            (4000, 10, 163_840),
        ];
        for (w, h, want) in alloc_cases {
            let layout = SurfaceLayout::from_spec(&SurfaceSpec {
                width: Some(w),
                height: Some(h),
                bytes_per_element: Some(4),
                ..Default::default()
            })
            .unwrap();
            assert_eq!(layout.alloc_size, want, "w={w} h={h}");
            assert_eq!(layout.plane_count(), 0);
            assert_eq!(layout.width_of_plane(0), w);
            assert_eq!(layout.height_of_plane(0), h);
            assert_eq!(layout.width_of_plane(1), 0);
            assert_eq!(layout.offset_of_plane(0), Some(0));
            assert_eq!(layout.offset_of_plane(1), None);
        }
    }

    #[test]
    fn explicit_overrides_and_element_size() {
        for bpr in [400, 401, 1000, 5000] {
            let l = SurfaceLayout::from_spec(&SurfaceSpec {
                width: Some(100),
                height: Some(50),
                bytes_per_element: Some(4),
                bytes_per_row: Some(bpr),
                ..Default::default()
            })
            .unwrap();
            assert_eq!(l.bytes_per_row, bpr);
            assert!(l.alloc_size >= bpr * 49 + 400);
        }

        let bpr5000 = SurfaceLayout::from_spec(&SurfaceSpec {
            width: Some(100),
            height: Some(50),
            bytes_per_element: Some(4),
            bytes_per_row: Some(5000),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(bpr5000.alloc_size, 262_144);

        let exact = SurfaceLayout::from_spec(&SurfaceSpec {
            width: Some(100),
            height: Some(50),
            bytes_per_element: Some(4),
            alloc_size: Some(1_000_000),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(exact.alloc_size, 1_000_000);

        let exact_min = SurfaceLayout::from_spec(&SurfaceSpec {
            width: Some(100),
            height: Some(50),
            bytes_per_element: Some(4),
            alloc_size: Some(25_600),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(exact_min.alloc_size, 25_600);

        let too_small = SurfaceLayout::from_spec(&SurfaceSpec {
            width: Some(100),
            height: Some(50),
            bytes_per_element: Some(4),
            alloc_size: Some(20_000),
            ..Default::default()
        });
        assert!(too_small.is_none());

        let elem = SurfaceLayout::from_spec(&SurfaceSpec {
            width: Some(100),
            height: Some(50),
            bytes_per_element: Some(4),
            element_width: Some(2),
            element_height: Some(2),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(elem.element_width, 2);
        assert_eq!(elem.element_height, 2);
        assert_eq!(elem.bytes_per_row, 256);

        // Maxima are NOT enforced by IOSurfaceCreate.
        let wide = SurfaceLayout::from_spec(&SurfaceSpec {
            width: Some(65_536),
            height: Some(1),
            bytes_per_element: Some(4),
            ..Default::default()
        });
        assert!(wide.is_some());
    }

    #[test]
    fn planar_nv12_and_explicit_offsets() {
        let nv12 = SurfaceLayout::from_spec(&SurfaceSpec {
            pixel_format: u32::from_be_bytes(*b"420v"),
            planes: Some(vec![
                PlaneSpec { width: 100, height: 50, bytes_per_element: 1, ..Default::default() },
                PlaneSpec { width: 50, height: 25, bytes_per_element: 2, ..Default::default() },
            ]),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(nv12.plane_count(), 2);
        assert_eq!(nv12.width, 100);
        assert_eq!(nv12.height, 50);
        assert_eq!(nv12.bytes_per_element, 1);
        assert_eq!(nv12.bytes_per_row, 128);
        assert_eq!(nv12.bytes_per_row_of_plane(0), 128);
        assert_eq!(nv12.bytes_per_row_of_plane(1), 128);
        assert_eq!(nv12.offset_of_plane(0), Some(0));
        assert_eq!(nv12.offset_of_plane(1), Some(16_384));
        assert_eq!(nv12.alloc_size, 32_768);
        assert_eq!(nv12.width_of_plane(2), 0);

        let explicit = SurfaceLayout::from_spec(&SurfaceSpec {
            pixel_format: u32::from_be_bytes(*b"420v"),
            alloc_size: Some(16_384),
            planes: Some(vec![
                PlaneSpec { width: 100, height: 50, bytes_per_element: 1, offset: Some(0), ..Default::default() },
                PlaneSpec { width: 50, height: 25, bytes_per_element: 2, offset: Some(6400), ..Default::default() },
            ]),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(explicit.alloc_size, 16_384);
        assert_eq!(explicit.offset_of_plane(0), Some(0));
        assert_eq!(explicit.offset_of_plane(1), Some(6400));

        // Explicit plane 0 row stride reports 400 for plane 0 and 128 top-level.
        let p_bpr = SurfaceLayout::from_spec(&SurfaceSpec {
            planes: Some(vec![PlaneSpec {
                width: 100,
                height: 50,
                bytes_per_element: 1,
                bytes_per_row: Some(400),
                ..Default::default()
            }]),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(p_bpr.bytes_per_row, 128);
        assert_eq!(p_bpr.bytes_per_row_of_plane(0), 400);
    }

    #[test]
    fn invalid_specs_rejected() {
        assert!(SurfaceLayout::from_spec(&SurfaceSpec::default()).is_none());
        assert!(
            SurfaceLayout::from_spec(&SurfaceSpec { width: Some(0), height: Some(10), ..Default::default() }).is_none()
        );
        assert!(
            SurfaceLayout::from_spec(&SurfaceSpec {
                width: Some(10),
                height: Some(10),
                bytes_per_element: Some(0),
                ..Default::default()
            })
            .is_none()
        );
        assert!(
            SurfaceLayout::from_spec(&SurfaceSpec {
                width: Some(100_000),
                height: Some(100_000),
                bytes_per_element: Some(4),
                ..Default::default()
            })
            .is_none()
        );
        assert!(SurfaceLayout::from_spec(&SurfaceSpec { planes: Some(Vec::new()), ..Default::default() }).is_none());
    }

    #[test]
    fn lock_seed_and_use_count_semantics() {
        let mut s = SurfaceState::new();
        assert_eq!(s.seed, 0);
        assert!(!s.is_in_use());

        // Read-only lock keeps seed at 0.
        assert_eq!(s.lock(LOCK_READ_ONLY), (IO_RETURN_SUCCESS, 0));
        // Mismatched unlock fails and leaves lock held.
        assert_eq!(s.unlock(0), (IO_RETURN_BAD_ARGUMENT, 0));
        assert_eq!(s.ro_locks, 1);

        // Read-write lock increments seed even while RO lock is held.
        assert_eq!(s.lock(0), (IO_RETURN_SUCCESS, 1));
        assert_eq!(s.lock(LOCK_AVOID_SYNC), (IO_RETURN_SUCCESS, 2));
        assert_eq!(s.unlock(LOCK_READ_ONLY | LOCK_AVOID_SYNC), (IO_RETURN_SUCCESS, 2));
        assert_eq!(s.unlock(LOCK_READ_ONLY), (IO_RETURN_BAD_ARGUMENT, 2));
        assert_eq!(s.unlock(0), (IO_RETURN_SUCCESS, 2));
        assert_eq!(s.unlock(0), (IO_RETURN_SUCCESS, 2));
        assert_eq!(s.unlock(0), (IO_RETURN_BAD_ARGUMENT, 2));
        assert!(!s.is_in_use());

        s.increment_use_count();
        assert!(s.is_in_use());
        s.decrement_use_count();
        assert!(!s.is_in_use());
        s.decrement_use_count();
        assert_eq!(s.use_count, 0);

        s.add_port_ref();
        assert!(s.is_in_use());
        s.remove_port_ref();
        assert!(!s.is_in_use());
    }

    #[test]
    fn registry_generates_nonzero_unique_ids() {
        let mut reg = IdRegistry::new();
        let a = reg.insert("a");
        let b = reg.insert("b");
        assert_ne!(a, 0);
        assert_ne!(b, 0);
        assert_ne!(a, b);
        assert_eq!(reg.get(0), None);
        assert_eq!(reg.get(a), Some(&"a"));
        assert_eq!(reg.get_mut(a).map(|s| *s = "updated"), Some(()));
        assert_eq!(reg.get(a), Some(&"updated"));
        assert_eq!(reg.remove(a), Some("updated"));
        assert_eq!(reg.get(a), None);
    }

    #[test]
    fn surface_buffer_bgra8_alignment_lock_seed_and_readback() {
        let mut buf = SurfaceBuffer::new_bgra8(7, 5, 4).unwrap();
        assert_eq!(buf.width(), 5);
        assert_eq!(buf.height(), 4);
        assert_eq!(buf.bytes_per_element(), 4);
        assert_eq!(buf.pixel_format(), PIXEL_FORMAT_BGRA8);
        assert_eq!(buf.bytes_per_row() % MIN_BYTES_PER_ROW_ALIGNMENT, 0);
        assert_eq!(buf.bytes_per_row(), BYTES_PER_ROW_ALIGNMENT);
        assert!(buf.data().len() >= buf.height() * buf.bytes_per_row());
        assert_eq!(buf.seed(), 0);

        // Read-only lock does not bump seed or mark dirty.
        assert_eq!(buf.lock(LOCK_READ_ONLY), (IO_RETURN_SUCCESS, 0));
        assert_eq!(buf.unlock(LOCK_READ_ONLY), (IO_RETURN_SUCCESS, 0));
        assert_eq!(buf.seed(), 0);
        assert_eq!(buf.dirty_rect(), None);

        // Read-write lock bumps seed and unlock marks surface dirty.
        assert_eq!(buf.lock(0), (IO_RETURN_SUCCESS, 1));
        let red_bgra = u32::from_le_bytes([0x00, 0x00, 0xff, 0xff]);
        let blue_semi = u32::from_le_bytes([0x80, 0x00, 0x00, 0x80]);
        assert!(buf.write_pixel_bgra(0, 0, red_bgra));
        assert!(buf.write_pixel_bgra(4, 3, blue_semi));
        assert!(!buf.write_pixel_bgra(5, 0, red_bgra));
        assert_eq!(buf.read_pixel_bgra(0, 0), Some(red_bgra));
        assert_eq!(buf.read_pixel_bgra(4, 3), Some(blue_semi));
        assert_eq!(buf.read_pixel_bgra(5, 3), None);
        assert_eq!(buf.unlock(0), (IO_RETURN_SUCCESS, 1));
        assert_eq!(buf.dirty_rect(), Some(DirtyRect::new(0, 0, 5, 4)));

        let snap = buf.snapshot_bgra();
        assert_eq!(snap.len(), 20);
        assert_eq!(snap[0], red_bgra);
        assert_eq!(snap[3 * 5 + 4], blue_semi);
        assert_eq!(snap[1], 0);
        assert_eq!(buf.take_dirty_rect(), Some(DirtyRect::new(0, 0, 5, 4)));
        assert_eq!(buf.dirty_rect(), None);
    }

    #[test]
    fn surface_buffer_rgba8_swizzles_to_bgra_snapshot() {
        let mut buf = SurfaceBuffer::new_rgba8(1, 3, 2).unwrap();
        assert_eq!(buf.pixel_format(), PIXEL_FORMAT_RGBA8);
        assert_eq!(buf.bytes_per_row() % MIN_BYTES_PER_ROW_ALIGNMENT, 0);
        // Write BGRA (B=0x11, G=0x22, R=0x33, A=0xff); stored as RGBA in memory.
        let bgra = u32::from_le_bytes([0x11, 0x22, 0x33, 0xff]);
        assert!(buf.write_pixel_bgra(1, 1, bgra));
        let off = buf.bytes_per_row() + 4;
        assert_eq!(&buf.data()[off..off + 4], &[0x33, 0x22, 0x11, 0xff]);
        assert_eq!(buf.read_pixel_bgra(1, 1), Some(bgra));
        let snap = buf.snapshot_bgra();
        assert_eq!(snap[3 + 1], bgra);
    }

    #[test]
    fn surface_buffer_dirty_rect_union_and_store() {
        let mut store = SurfaceStore::new();
        let id = store.create_bgra8(8, 8).unwrap();
        let id2 = store.create_rgba8(4, 4).unwrap();
        assert_ne!(id, id2);
        assert_eq!(store.len(), 2);

        let s = store.get_mut(id).unwrap();
        s.mark_dirty(DirtyRect::new(1, 2, 2, 2));
        s.mark_dirty(DirtyRect::new(4, 1, 10, 4));
        assert_eq!(s.dirty_rect(), Some(DirtyRect::new(1, 1, 7, 4)));
        s.increment_use_count();
        assert!(s.is_in_use());
        s.decrement_use_count();
        assert!(!s.is_in_use());

        let cyan = u32::from_le_bytes([0xff, 0xff, 0x00, 0xff]);
        s.fill_bgra(cyan);
        let snap = store.snapshot_bgra(id).unwrap();
        assert_eq!(snap.len(), 64);
        assert!(snap.iter().all(|&p| p == cyan));

        assert!(store.remove(id2).is_some());
        assert_eq!(store.len(), 1);
        assert!(store.snapshot_bgra(id2).is_none());
    }
}
