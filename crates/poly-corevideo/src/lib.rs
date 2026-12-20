//! Host-testable clean-room logic for Poly's `CoreVideo.framework`.
//!
//! Derived strictly from public Apple `CoreVideo` documentation, public SDK
//! header constants (`<CoreVideo/CVBase.h>`, `<CoreVideo/CVReturn.h>`,
//! `<CoreVideo/CVPixelBuffer.h>`, `<CoreVideo/CVDisplayLink.h>`,
//! `<CoreVideo/CVPixelFormatDescription.h>`), and the import name list in
//! `docs/macos/chrome-mac-imports.md`.
//!
//! `#![no_std]` with `alloc` so the Mach-O dylib shim in
//! `personalities/xnu/corevideo` runs the exact same code that host tests run
//! on Windows and Linux.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::c_void;

// ---------------------------------------------------------------------------
// Public CVReturn constants (<CoreVideo/CVReturn.h>)
// ---------------------------------------------------------------------------

pub const K_CV_RETURN_SUCCESS: i32 = 0;
pub const K_CV_RETURN_FIRST: i32 = -6660;
pub const K_CV_RETURN_ERROR: i32 = -6660;
pub const K_CV_RETURN_INVALID_ARGUMENT: i32 = -6661;
pub const K_CV_RETURN_ALLOCATION_FAILED: i32 = -6662;
pub const K_CV_RETURN_UNSUPPORTED: i32 = -6663;
pub const K_CV_RETURN_INVALID_DISPLAY: i32 = -6670;
pub const K_CV_RETURN_DISPLAY_LINK_ALREADY_RUNNING: i32 = -6671;
pub const K_CV_RETURN_DISPLAY_LINK_NOT_RUNNING: i32 = -6672;
pub const K_CV_RETURN_DISPLAY_LINK_CALLBACK_NOT_SET: i32 = -6673;
pub const K_CV_RETURN_INVALID_PIXEL_FORMAT: i32 = -6680;
pub const K_CV_RETURN_INVALID_SIZE: i32 = -6681;
pub const K_CV_RETURN_INVALID_PIXEL_BUFFER_ATTRIBUTES: i32 = -6682;
pub const K_CV_RETURN_PIXEL_BUFFER_NOT_OPENGL_COMPATIBLE: i32 = -6683;
pub const K_CV_RETURN_PIXEL_BUFFER_NOT_METAL_COMPATIBLE: i32 = -6684;
pub const K_CV_RETURN_WOULD_EXCEED_ALLOCATION_THRESHOLD: i32 = -6689;
pub const K_CV_RETURN_POOL_ALLOCATION_FAILED: i32 = -6690;
pub const K_CV_RETURN_INVALID_POOL_ATTRIBUTES: i32 = -6691;
pub const K_CV_RETURN_RETRY: i32 = -6692;

// ---------------------------------------------------------------------------
// Public CVOptionFlags / CVPixelBufferLockFlags / CVAttachmentMode
// ---------------------------------------------------------------------------

pub type CVOptionFlags = u64;
pub type CVReturn = i32;
pub type OSType = u32;

/// `kCVPixelBufferLock_ReadOnly` (`<CoreVideo/CVPixelBuffer.h>`).
pub const K_CV_PIXEL_BUFFER_LOCK_READ_ONLY: CVOptionFlags = 0x0000_0001;

/// `kCVAttachmentMode_ShouldNotPropagate` / `_ShouldPropagate` (`<CoreVideo/CVBuffer.h>`).
pub const K_CV_ATTACHMENT_MODE_SHOULD_NOT_PROPAGATE: u32 = 0;
pub const K_CV_ATTACHMENT_MODE_SHOULD_PROPAGATE: u32 = 1;

/// `kCVTimeIsIndefinite` (`<CoreVideo/CVBase.h>`).
pub const K_CV_TIME_IS_INDEFINITE: i32 = 1 << 0;

/// `CVTimeStampFlags` (`<CoreVideo/CVBase.h>`).
pub const K_CV_TIME_STAMP_VIDEO_TIME_VALID: u64 = 1 << 0;
pub const K_CV_TIME_STAMP_HOST_TIME_VALID: u64 = 1 << 1;
pub const K_CV_TIME_STAMP_SMPTE_TIME_VALID: u64 = 1 << 2;
pub const K_CV_TIME_STAMP_VIDEO_REFRESH_PERIOD_VALID: u64 = 1 << 3;
pub const K_CV_TIME_STAMP_RATE_SCALAR_VALID: u64 = 1 << 4;
pub const K_CV_TIME_STAMP_TOP_FIELD: u64 = 1 << 16;
pub const K_CV_TIME_STAMP_BOTTOM_FIELD: u64 = 1 << 17;
pub const K_CV_TIME_STAMP_VIDEO_HOST_TIME_VALID: u64 =
    K_CV_TIME_STAMP_VIDEO_TIME_VALID | K_CV_TIME_STAMP_HOST_TIME_VALID;

// ---------------------------------------------------------------------------
// FourCC helper & pixel format constants (<CoreVideo/CVPixelBuffer.h>)
// ---------------------------------------------------------------------------

#[inline]
pub const fn fourcc(s: &[u8; 4]) -> OSType {
    u32::from_be_bytes(*s)
}

pub const K_CV_PIXEL_FORMAT_TYPE_16LE555: OSType = fourcc(b"L555");
pub const K_CV_PIXEL_FORMAT_TYPE_16LE565: OSType = fourcc(b"L565");
pub const K_CV_PIXEL_FORMAT_TYPE_24RGB: OSType = 0x0000_0018;
pub const K_CV_PIXEL_FORMAT_TYPE_24BGR: OSType = fourcc(b"24BG");
pub const K_CV_PIXEL_FORMAT_TYPE_32ARGB: OSType = 0x0000_0020;
pub const K_CV_PIXEL_FORMAT_TYPE_32BGRA: OSType = fourcc(b"BGRA");
pub const K_CV_PIXEL_FORMAT_TYPE_32ABGR: OSType = fourcc(b"ABGR");
pub const K_CV_PIXEL_FORMAT_TYPE_32RGBA: OSType = fourcc(b"RGBA");
pub const K_CV_PIXEL_FORMAT_TYPE_64ARGB: OSType = fourcc(b"b64a");
pub const K_CV_PIXEL_FORMAT_TYPE_64RGBA_HALF: OSType = fourcc(b"RGhA");
pub const K_CV_PIXEL_FORMAT_TYPE_422_YP_CB_CR8: OSType = fourcc(b"2vuy");
pub const K_CV_PIXEL_FORMAT_TYPE_422_YP_CB_CR8_YUVS: OSType = fourcc(b"yuvs");
pub const K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_PLANAR: OSType = fourcc(b"y420");
pub const K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_PLANAR_FULL_RANGE: OSType = fourcc(b"f420");
pub const K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_VIDEO_RANGE: OSType = fourcc(b"420v");
pub const K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_FULL_RANGE: OSType = fourcc(b"420f");
pub const K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR10_BI_PLANAR_VIDEO_RANGE: OSType = fourcc(b"x420");
pub const K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR10_BI_PLANAR_FULL_RANGE: OSType = fourcc(b"xf20");
pub const K_CV_PIXEL_FORMAT_TYPE_444_YP_CB_CR8: OSType = fourcc(b"v308");
pub const K_CV_PIXEL_FORMAT_TYPE_ONE_COMPONENT8: OSType = fourcc(b"L008");
pub const K_CV_PIXEL_FORMAT_TYPE_ONE_COMPONENT16_HALF: OSType = fourcc(b"L00h");
pub const K_CV_PIXEL_FORMAT_TYPE_ONE_COMPONENT32_FLOAT: OSType = fourcc(b"L00f");
pub const K_CV_PIXEL_FORMAT_TYPE_TWO_COMPONENT8: OSType = fourcc(b"2C08");
pub const K_CV_PIXEL_FORMAT_TYPE_TWO_COMPONENT16_HALF: OSType = fourcc(b"2C0h");
pub const K_CV_PIXEL_FORMAT_TYPE_30RGB_LE_PACKED_WIDE_GAMUT: OSType = fourcc(b"w30r");
pub const K_CV_PIXEL_FORMAT_TYPE_ARGB2101010_LE_PACKED: OSType = fourcc(b"l10r");

/// Conservative allocation cap (1 GiB) to reject absurd dimensions cleanly.
pub const MAX_BUFFER_BYTES: usize = 1024 * 1024 * 1024;
/// Default row alignment for freshly allocated pixel buffers.
pub const DEFAULT_ROW_ALIGNMENT: usize = 64;

// ---------------------------------------------------------------------------
// CVTime, CVSMPTETime, CVTimeStamp (<CoreVideo/CVBase.h>)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CVTime {
    pub time_value: i64,
    pub time_scale: i32,
    pub flags: i32,
}

impl CVTime {
    pub const ZERO: Self = Self { time_value: 0, time_scale: 0, flags: 0 };
    pub const INDEFINITE: Self = Self { time_value: 0, time_scale: 0, flags: K_CV_TIME_IS_INDEFINITE };

    pub const fn new(time_value: i64, time_scale: i32) -> Self {
        Self { time_value, time_scale, flags: 0 }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CVSMPTETime {
    pub subframes: i16,
    pub subframe_divisor: i16,
    pub counter: u32,
    pub smpte_type: u32,
    pub flags: u32,
    pub hours: i16,
    pub minutes: i16,
    pub seconds: i16,
    pub frames: i16,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CVTimeStamp {
    pub version: u32,
    pub video_time_scale: i32,
    pub video_time: i64,
    pub host_time: u64,
    pub rate_scalar: f64,
    pub video_refresh_period: i64,
    pub smpte_time: CVSMPTETime,
    pub flags: u64,
    pub reserved: u64,
}

/// CoreGraphics-compatible rectangle used by `CVImageBufferGetCleanRect`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// CoreGraphics-compatible size used by `CVImageBufferGetEncodedSize` /
/// `CVImageBufferGetDisplaySize`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}

/// Padding pixels around the active image rectangle (`CVPixelBufferGetExtendedPixels`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExtendedPixels {
    pub left: usize,
    pub right: usize,
    pub top: usize,
    pub bottom: usize,
}

/// `kCVPixelBufferPoolFlushExcessBuffers` (`<CoreVideo/CVPixelBufferPool.h>`).
pub const K_CV_PIXEL_BUFFER_POOL_FLUSH_EXCESS_BUFFERS: CVOptionFlags = 1;

/// All pixel format types described by [`describe_pixel_format`].
pub const ALL_PIXEL_FORMAT_TYPES: &[OSType] = &[
    K_CV_PIXEL_FORMAT_TYPE_16LE555,
    K_CV_PIXEL_FORMAT_TYPE_16LE565,
    K_CV_PIXEL_FORMAT_TYPE_24RGB,
    K_CV_PIXEL_FORMAT_TYPE_24BGR,
    K_CV_PIXEL_FORMAT_TYPE_32ARGB,
    K_CV_PIXEL_FORMAT_TYPE_32BGRA,
    K_CV_PIXEL_FORMAT_TYPE_32ABGR,
    K_CV_PIXEL_FORMAT_TYPE_32RGBA,
    K_CV_PIXEL_FORMAT_TYPE_64ARGB,
    K_CV_PIXEL_FORMAT_TYPE_64RGBA_HALF,
    K_CV_PIXEL_FORMAT_TYPE_422_YP_CB_CR8,
    K_CV_PIXEL_FORMAT_TYPE_422_YP_CB_CR8_YUVS,
    K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_PLANAR,
    K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_PLANAR_FULL_RANGE,
    K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_VIDEO_RANGE,
    K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_FULL_RANGE,
    K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR10_BI_PLANAR_VIDEO_RANGE,
    K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR10_BI_PLANAR_FULL_RANGE,
    K_CV_PIXEL_FORMAT_TYPE_444_YP_CB_CR8,
    K_CV_PIXEL_FORMAT_TYPE_ONE_COMPONENT8,
    K_CV_PIXEL_FORMAT_TYPE_ONE_COMPONENT16_HALF,
    K_CV_PIXEL_FORMAT_TYPE_ONE_COMPONENT32_FLOAT,
    K_CV_PIXEL_FORMAT_TYPE_TWO_COMPONENT8,
    K_CV_PIXEL_FORMAT_TYPE_TWO_COMPONENT16_HALF,
    K_CV_PIXEL_FORMAT_TYPE_30RGB_LE_PACKED_WIDE_GAMUT,
    K_CV_PIXEL_FORMAT_TYPE_ARGB2101010_LE_PACKED,
];

// ---------------------------------------------------------------------------
// Pixel format descriptions & layout math
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelFormatDesc {
    pub format: OSType,
    pub full_range: bool,
    pub planar: bool,
    pub plane_count: usize,
    pub bits_per_block: u32,
    pub block_width: u32,
    pub block_height: u32,
}

/// Describe a CoreVideo pixel format type.
pub fn describe_pixel_format(format: OSType) -> Option<PixelFormatDesc> {
    let d = match format {
        K_CV_PIXEL_FORMAT_TYPE_32BGRA
        | K_CV_PIXEL_FORMAT_TYPE_32ARGB
        | K_CV_PIXEL_FORMAT_TYPE_32RGBA
        | K_CV_PIXEL_FORMAT_TYPE_32ABGR
        | K_CV_PIXEL_FORMAT_TYPE_30RGB_LE_PACKED_WIDE_GAMUT
        | K_CV_PIXEL_FORMAT_TYPE_ARGB2101010_LE_PACKED
        | K_CV_PIXEL_FORMAT_TYPE_ONE_COMPONENT32_FLOAT
        | K_CV_PIXEL_FORMAT_TYPE_TWO_COMPONENT16_HALF => PixelFormatDesc {
            format,
            full_range: true,
            planar: false,
            plane_count: 1,
            bits_per_block: 32,
            block_width: 1,
            block_height: 1,
        },
        K_CV_PIXEL_FORMAT_TYPE_64ARGB | K_CV_PIXEL_FORMAT_TYPE_64RGBA_HALF => PixelFormatDesc {
            format,
            full_range: true,
            planar: false,
            plane_count: 1,
            bits_per_block: 64,
            block_width: 1,
            block_height: 1,
        },
        K_CV_PIXEL_FORMAT_TYPE_24RGB | K_CV_PIXEL_FORMAT_TYPE_24BGR | K_CV_PIXEL_FORMAT_TYPE_444_YP_CB_CR8 => {
            PixelFormatDesc {
                format,
                full_range: true,
                planar: false,
                plane_count: 1,
                bits_per_block: 24,
                block_width: 1,
                block_height: 1,
            }
        }
        K_CV_PIXEL_FORMAT_TYPE_16LE555
        | K_CV_PIXEL_FORMAT_TYPE_16LE565
        | K_CV_PIXEL_FORMAT_TYPE_ONE_COMPONENT16_HALF
        | K_CV_PIXEL_FORMAT_TYPE_TWO_COMPONENT8 => PixelFormatDesc {
            format,
            full_range: true,
            planar: false,
            plane_count: 1,
            bits_per_block: 16,
            block_width: 1,
            block_height: 1,
        },
        K_CV_PIXEL_FORMAT_TYPE_422_YP_CB_CR8 | K_CV_PIXEL_FORMAT_TYPE_422_YP_CB_CR8_YUVS => PixelFormatDesc {
            format,
            full_range: false,
            planar: false,
            plane_count: 1,
            bits_per_block: 32,
            block_width: 2,
            block_height: 1,
        },
        K_CV_PIXEL_FORMAT_TYPE_ONE_COMPONENT8 => PixelFormatDesc {
            format,
            full_range: true,
            planar: false,
            plane_count: 1,
            bits_per_block: 8,
            block_width: 1,
            block_height: 1,
        },
        K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_VIDEO_RANGE => PixelFormatDesc {
            format,
            full_range: false,
            planar: true,
            plane_count: 2,
            bits_per_block: 8,
            block_width: 1,
            block_height: 1,
        },
        K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_FULL_RANGE => PixelFormatDesc {
            format,
            full_range: true,
            planar: true,
            plane_count: 2,
            bits_per_block: 8,
            block_width: 1,
            block_height: 1,
        },
        K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR10_BI_PLANAR_VIDEO_RANGE => PixelFormatDesc {
            format,
            full_range: false,
            planar: true,
            plane_count: 2,
            bits_per_block: 16,
            block_width: 1,
            block_height: 1,
        },
        K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR10_BI_PLANAR_FULL_RANGE => PixelFormatDesc {
            format,
            full_range: true,
            planar: true,
            plane_count: 2,
            bits_per_block: 16,
            block_width: 1,
            block_height: 1,
        },
        K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_PLANAR => PixelFormatDesc {
            format,
            full_range: false,
            planar: true,
            plane_count: 3,
            bits_per_block: 8,
            block_width: 1,
            block_height: 1,
        },
        K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_PLANAR_FULL_RANGE => PixelFormatDesc {
            format,
            full_range: true,
            planar: true,
            plane_count: 3,
            bits_per_block: 8,
            block_width: 1,
            block_height: 1,
        },
        _ => return None,
    };
    Some(d)
}

/// Whether `pixel_format` is a compressed format supported on this platform.
/// Poly has no proprietary hardware decoders, so this always returns `false`.
pub const fn is_compressed_pixel_format_available(_format: OSType) -> bool {
    false
}

/// Round `value` up to a multiple of `align`.
#[inline]
pub const fn align_up(value: usize, align: usize) -> usize {
    if value == 0 || align <= 1 {
        return value;
    }
    let rem = value % align;
    if rem == 0 { value } else { value.saturating_add(align - rem) }
}

/// Geometry of a single plane in a `CVPixelBuffer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaneLayout {
    pub width: usize,
    pub height: usize,
    pub bytes_per_row: usize,
    pub offset: usize,
    pub size: usize,
}

/// Complete layout for a single-plane or planar pixel buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufferLayout {
    pub width: usize,
    pub height: usize,
    pub pixel_format: OSType,
    pub bytes_per_row: usize,
    pub data_size: usize,
    pub planes: Vec<PlaneLayout>,
}

impl BufferLayout {
    /// Compute the default aligned layout for a freshly allocated buffer.
    pub fn allocate(width: usize, height: usize, pixel_format: OSType) -> Result<Self, CVReturn> {
        if width == 0 || height == 0 {
            return Err(K_CV_RETURN_INVALID_SIZE);
        }
        let desc = describe_pixel_format(pixel_format).unwrap_or(PixelFormatDesc {
            format: pixel_format,
            full_range: true,
            planar: false,
            plane_count: 1,
            bits_per_block: 32,
            block_width: 1,
            block_height: 1,
        });

        if !desc.planar {
            let blocks = width.div_ceil(desc.block_width as usize);
            let min_row = blocks.checked_mul((desc.bits_per_block / 8) as usize).ok_or(K_CV_RETURN_INVALID_SIZE)?;
            let bpr = align_up(min_row, DEFAULT_ROW_ALIGNMENT);
            let size = bpr.checked_mul(height).ok_or(K_CV_RETURN_ALLOCATION_FAILED)?;
            if size > MAX_BUFFER_BYTES {
                return Err(K_CV_RETURN_ALLOCATION_FAILED);
            }
            return Ok(Self { width, height, pixel_format, bytes_per_row: bpr, data_size: size, planes: Vec::new() });
        }

        let elem_bytes = (desc.bits_per_block / 8) as usize;
        let mut planes = Vec::with_capacity(desc.plane_count);
        let mut offset = 0usize;

        if desc.plane_count == 2 {
            // Plane 0: Y (full resolution)
            let y_bpr = align_up(width.checked_mul(elem_bytes).ok_or(K_CV_RETURN_INVALID_SIZE)?, DEFAULT_ROW_ALIGNMENT);
            let y_size = y_bpr.checked_mul(height).ok_or(K_CV_RETURN_ALLOCATION_FAILED)?;
            planes.push(PlaneLayout { width, height, bytes_per_row: y_bpr, offset, size: y_size });
            offset = offset.checked_add(y_size).ok_or(K_CV_RETURN_ALLOCATION_FAILED)?;

            // Plane 1: interleaved CbCr (half width, half height, 2 components)
            let cw = width.div_ceil(2);
            let ch = height.div_ceil(2);
            let c_bpr = align_up(
                cw.checked_mul(elem_bytes.saturating_mul(2)).ok_or(K_CV_RETURN_INVALID_SIZE)?,
                DEFAULT_ROW_ALIGNMENT,
            );
            let c_size = c_bpr.checked_mul(ch).ok_or(K_CV_RETURN_ALLOCATION_FAILED)?;
            planes.push(PlaneLayout { width: cw, height: ch, bytes_per_row: c_bpr, offset, size: c_size });
            offset = offset.checked_add(c_size).ok_or(K_CV_RETURN_ALLOCATION_FAILED)?;
        } else {
            // 3-plane 4:2:0 (Y, Cb, Cr)
            let y_bpr = align_up(width.checked_mul(elem_bytes).ok_or(K_CV_RETURN_INVALID_SIZE)?, DEFAULT_ROW_ALIGNMENT);
            let y_size = y_bpr.checked_mul(height).ok_or(K_CV_RETURN_ALLOCATION_FAILED)?;
            planes.push(PlaneLayout { width, height, bytes_per_row: y_bpr, offset, size: y_size });
            offset = offset.checked_add(y_size).ok_or(K_CV_RETURN_ALLOCATION_FAILED)?;

            let cw = width.div_ceil(2);
            let ch = height.div_ceil(2);
            let c_bpr = align_up(cw.checked_mul(elem_bytes).ok_or(K_CV_RETURN_INVALID_SIZE)?, DEFAULT_ROW_ALIGNMENT);
            let c_size = c_bpr.checked_mul(ch).ok_or(K_CV_RETURN_ALLOCATION_FAILED)?;
            for _ in 0..2 {
                planes.push(PlaneLayout { width: cw, height: ch, bytes_per_row: c_bpr, offset, size: c_size });
                offset = offset.checked_add(c_size).ok_or(K_CV_RETURN_ALLOCATION_FAILED)?;
            }
        }

        if offset > MAX_BUFFER_BYTES {
            return Err(K_CV_RETURN_ALLOCATION_FAILED);
        }
        let bpr = planes.first().map_or(0, |p| p.bytes_per_row);
        Ok(Self { width, height, pixel_format, bytes_per_row: bpr, data_size: offset, planes })
    }

    /// Layout for a caller-owned single-plane buffer (`CVPixelBufferCreateWithBytes`).
    pub fn from_bytes(
        width: usize,
        height: usize,
        pixel_format: OSType,
        bytes_per_row: usize,
    ) -> Result<Self, CVReturn> {
        if width == 0 || height == 0 {
            return Err(K_CV_RETURN_INVALID_SIZE);
        }
        if bytes_per_row == 0 {
            return Err(K_CV_RETURN_INVALID_ARGUMENT);
        }
        let data_size = bytes_per_row.checked_mul(height).ok_or(K_CV_RETURN_INVALID_SIZE)?;
        Ok(Self { width, height, pixel_format, bytes_per_row, data_size, planes: Vec::new() })
    }

    /// Layout for a caller-owned planar buffer (`CVPixelBufferCreateWithPlanarBytes`).
    pub fn from_planar_bytes(
        width: usize,
        height: usize,
        pixel_format: OSType,
        data_size: usize,
        widths: &[usize],
        heights: &[usize],
        bytes_per_row: &[usize],
    ) -> Result<Self, CVReturn> {
        if width == 0 || height == 0 {
            return Err(K_CV_RETURN_INVALID_SIZE);
        }
        let n = widths.len();
        if n == 0 || heights.len() != n || bytes_per_row.len() != n {
            return Err(K_CV_RETURN_INVALID_ARGUMENT);
        }
        let mut planes = Vec::with_capacity(n);
        let mut total = 0usize;
        for i in 0..n {
            let size = bytes_per_row[i].checked_mul(heights[i]).ok_or(K_CV_RETURN_INVALID_SIZE)?;
            planes.push(PlaneLayout {
                width: widths[i],
                height: heights[i],
                bytes_per_row: bytes_per_row[i],
                offset: total,
                size,
            });
            total = total.checked_add(size).ok_or(K_CV_RETURN_INVALID_SIZE)?;
        }
        let effective_size = if data_size > 0 { data_size } else { total };
        let bpr0 = planes[0].bytes_per_row;
        Ok(Self { width, height, pixel_format, bytes_per_row: bpr0, data_size: effective_size, planes })
    }

    pub fn is_planar(&self) -> bool {
        !self.planes.is_empty()
    }

    pub fn plane_count(&self) -> usize {
        self.planes.len()
    }

    pub fn bytes_per_row_of_plane(&self, index: usize) -> usize {
        if self.planes.is_empty() {
            if index == 0 { self.bytes_per_row } else { 0 }
        } else {
            self.planes.get(index).map_or(0, |p| p.bytes_per_row)
        }
    }

    pub fn height_of_plane(&self, index: usize) -> usize {
        if self.planes.is_empty() {
            if index == 0 { self.height } else { 0 }
        } else {
            self.planes.get(index).map_or(0, |p| p.height)
        }
    }

    pub fn width_of_plane(&self, index: usize) -> usize {
        if self.planes.is_empty() {
            if index == 0 { self.width } else { 0 }
        } else {
            self.planes.get(index).map_or(0, |p| p.width)
        }
    }

    pub fn clean_rect(&self) -> CGRect {
        CGRect { x: 0.0, y: 0.0, width: self.width as f64, height: self.height as f64 }
    }

    pub fn encoded_size(&self) -> CGSize {
        CGSize { width: self.width as f64, height: self.height as f64 }
    }

    pub fn display_size(&self) -> CGSize {
        CGSize { width: self.width as f64, height: self.height as f64 }
    }

    /// Compute horizontal/vertical padding pixels implied by the aligned row stride.
    pub fn extended_pixels(&self) -> ExtendedPixels {
        let Some(desc) = describe_pixel_format(self.pixel_format) else {
            return ExtendedPixels::default();
        };
        if self.planes.is_empty() {
            let block_bytes = (desc.bits_per_block / 8) as usize;
            if block_bytes == 0 {
                return ExtendedPixels::default();
            }
            let min_row = self.width.div_ceil(desc.block_width as usize).saturating_mul(block_bytes);
            let extra_bytes = self.bytes_per_row.saturating_sub(min_row);
            let right = (extra_bytes / block_bytes).saturating_mul(desc.block_width as usize);
            ExtendedPixels { left: 0, right, top: 0, bottom: 0 }
        } else {
            let p0 = self.planes[0];
            let elem_bytes = (desc.bits_per_block / 8).max(1) as usize;
            let min_row = self.width.saturating_mul(elem_bytes);
            let right = p0.bytes_per_row.saturating_sub(min_row) / elem_bytes;
            let bottom = p0.height.saturating_sub(self.height);
            ExtendedPixels { left: 0, right, top: 0, bottom }
        }
    }
}

// ---------------------------------------------------------------------------
// Lock state
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LockState {
    read_locks: u32,
    write_locks: u32,
}

impl LockState {
    pub const fn new() -> Self {
        Self { read_locks: 0, write_locks: 0 }
    }

    pub fn lock(&mut self, flags: CVOptionFlags) -> CVReturn {
        if flags & K_CV_PIXEL_BUFFER_LOCK_READ_ONLY != 0 {
            self.read_locks = self.read_locks.saturating_add(1);
        } else {
            self.write_locks = self.write_locks.saturating_add(1);
        }
        K_CV_RETURN_SUCCESS
    }

    pub fn unlock(&mut self, flags: CVOptionFlags) -> CVReturn {
        if flags & K_CV_PIXEL_BUFFER_LOCK_READ_ONLY != 0 {
            if self.read_locks == 0 {
                return K_CV_RETURN_INVALID_ARGUMENT;
            }
            self.read_locks -= 1;
        } else {
            if self.write_locks == 0 {
                return K_CV_RETURN_INVALID_ARGUMENT;
            }
            self.write_locks -= 1;
        }
        K_CV_RETURN_SUCCESS
    }

    pub fn is_locked(&self) -> bool {
        self.read_locks > 0 || self.write_locks > 0
    }

    pub fn total_locks(&self) -> u32 {
        self.read_locks.saturating_add(self.write_locks)
    }
}

// ---------------------------------------------------------------------------
// Host-testable PixelBuffer model (attachments stored generically as String keys)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Attachment<V> {
    pub value: V,
    pub mode: u32,
}

#[derive(Clone, Debug, Default)]
pub struct AttachmentMap<V> {
    entries: BTreeMap<String, Attachment<V>>,
}

impl<V: Clone> AttachmentMap<V> {
    pub fn new() -> Self {
        Self { entries: BTreeMap::new() }
    }

    pub fn set(&mut self, key: String, value: V, mode: u32) {
        self.entries.insert(key, Attachment { value, mode });
    }

    pub fn get(&self, key: &str) -> Option<(V, u32)> {
        self.entries.get(key).map(|a| (a.value.clone(), a.mode))
    }

    pub fn has(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    pub fn remove(&mut self, key: &str) -> Option<Attachment<V>> {
        self.entries.remove(key)
    }

    pub fn remove_all(&mut self) {
        self.entries.clear();
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Attachment<V>)> {
        self.entries.iter()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Pure-Rust pixel buffer used for unit testing layout, reads/writes, locks,
/// and attachments on the host.
#[derive(Clone, Debug)]
pub struct PixelBuffer {
    pub layout: BufferLayout,
    pub lock_state: LockState,
    pub data: Vec<u8>,
    pub attachments: AttachmentMap<Vec<u8>>,
}

impl PixelBuffer {
    pub fn create(width: usize, height: usize, pixel_format: OSType) -> Result<Self, CVReturn> {
        let layout = BufferLayout::allocate(width, height, pixel_format)?;
        let size = layout.data_size;
        Ok(Self { layout, lock_state: LockState::new(), data: vec![0u8; size], attachments: AttachmentMap::new() })
    }

    pub fn lock(&mut self, flags: CVOptionFlags) -> CVReturn {
        self.lock_state.lock(flags)
    }

    pub fn unlock(&mut self, flags: CVOptionFlags) -> CVReturn {
        self.lock_state.unlock(flags)
    }

    pub fn base_address_locked(&self) -> Option<&[u8]> {
        if self.lock_state.is_locked() && !self.layout.is_planar() { Some(&self.data) } else { None }
    }

    pub fn base_address_mut_locked(&mut self) -> Option<&mut [u8]> {
        if self.lock_state.is_locked() && !self.layout.is_planar() { Some(&mut self.data) } else { None }
    }

    pub fn plane_slice(&self, index: usize) -> Option<&[u8]> {
        let p = self.layout.planes.get(index)?;
        self.data.get(p.offset..p.offset + p.size)
    }

    pub fn plane_slice_mut(&mut self, index: usize) -> Option<&mut [u8]> {
        let p = self.layout.planes.get(index)?;
        self.data.get_mut(p.offset..p.offset + p.size)
    }

    /// Write one pixel in a `kCVPixelFormatType_32BGRA` buffer.
    pub fn write_bgra_pixel(&mut self, x: usize, y: usize, b: u8, g: u8, r: u8, a: u8) -> bool {
        if self.layout.pixel_format != K_CV_PIXEL_FORMAT_TYPE_32BGRA
            || x >= self.layout.width
            || y >= self.layout.height
        {
            return false;
        }
        let off = y * self.layout.bytes_per_row + x * 4;
        if off + 4 > self.data.len() {
            return false;
        }
        self.data[off..off + 4].copy_from_slice(&[b, g, r, a]);
        true
    }

    /// Read one `[B, G, R, A]` pixel from a `kCVPixelFormatType_32BGRA` buffer.
    pub fn read_bgra_pixel(&self, x: usize, y: usize) -> Option<[u8; 4]> {
        if self.layout.pixel_format != K_CV_PIXEL_FORMAT_TYPE_32BGRA
            || x >= self.layout.width
            || y >= self.layout.height
        {
            return None;
        }
        let off = y * self.layout.bytes_per_row + x * 4;
        let px = self.data.get(off..off + 4)?;
        Some([px[0], px[1], px[2], px[3]])
    }

    /// Fill every visible pixel in a `kCVPixelFormatType_32BGRA` buffer.
    pub fn fill_bgra(&mut self, b: u8, g: u8, r: u8, a: u8) -> bool {
        if self.layout.pixel_format != K_CV_PIXEL_FORMAT_TYPE_32BGRA {
            return false;
        }
        let px = [b, g, r, a];
        for y in 0..self.layout.height {
            let row_start = y * self.layout.bytes_per_row;
            for x in 0..self.layout.width {
                let off = row_start + x * 4;
                self.data[off..off + 4].copy_from_slice(&px);
            }
        }
        true
    }

    /// Write one `(Y, Cb, Cr)` sample into an NV12 (`420v` / `420f`) buffer.
    pub fn write_nv12_pixel(&mut self, x: usize, y: usize, luma: u8, cb: u8, cr: u8) -> bool {
        if !matches!(
            self.layout.pixel_format,
            K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_VIDEO_RANGE
                | K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_FULL_RANGE
        ) || x >= self.layout.width
            || y >= self.layout.height
            || self.layout.planes.len() != 2
        {
            return false;
        }
        let y_plane = self.layout.planes[0];
        let uv_plane = self.layout.planes[1];
        let y_off = y_plane.offset + y * y_plane.bytes_per_row + x;
        let uv_off = uv_plane.offset + (y / 2) * uv_plane.bytes_per_row + (x / 2) * 2;
        if y_off >= self.data.len() || uv_off + 2 > self.data.len() {
            return false;
        }
        self.data[y_off] = luma;
        self.data[uv_off] = cb;
        self.data[uv_off + 1] = cr;
        true
    }

    /// Read one `(Y, Cb, Cr)` sample from an NV12 (`420v` / `420f`) buffer.
    pub fn read_nv12_pixel(&self, x: usize, y: usize) -> Option<[u8; 3]> {
        if !matches!(
            self.layout.pixel_format,
            K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_VIDEO_RANGE
                | K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_FULL_RANGE
        ) || x >= self.layout.width
            || y >= self.layout.height
            || self.layout.planes.len() != 2
        {
            return None;
        }
        let y_plane = self.layout.planes[0];
        let uv_plane = self.layout.planes[1];
        let y_val = *self.data.get(y_plane.offset + y * y_plane.bytes_per_row + x)?;
        let uv_off = uv_plane.offset + (y / 2) * uv_plane.bytes_per_row + (x / 2) * 2;
        let cb = *self.data.get(uv_off)?;
        let cr = *self.data.get(uv_off + 1)?;
        Some([y_val, cb, cr])
    }

    /// Duplicate right-edge pixels into row alignment padding (`CVPixelBufferFillExtendedPixels`).
    pub fn fill_extended_pixels(&mut self) -> CVReturn {
        let Some(desc) = describe_pixel_format(self.layout.pixel_format) else {
            return K_CV_RETURN_SUCCESS;
        };
        if !desc.planar {
            let block_bytes = (desc.bits_per_block / 8) as usize;
            if block_bytes == 0 {
                return K_CV_RETURN_SUCCESS;
            }
            let active_bytes = self.layout.width.div_ceil(desc.block_width as usize).saturating_mul(block_bytes);
            fill_row_padding(&mut self.data, self.layout.height, self.layout.bytes_per_row, active_bytes, block_bytes);
        } else {
            let elem_bytes = (desc.bits_per_block / 8).max(1) as usize;
            for (idx, p) in self.layout.planes.iter().enumerate() {
                let comp = if self.layout.planes.len() == 2 && idx == 1 { elem_bytes * 2 } else { elem_bytes };
                let active_bytes = p.width.saturating_mul(comp);
                if let Some(slice) = self.data.get_mut(p.offset..p.offset + p.size) {
                    fill_row_padding(slice, p.height, p.bytes_per_row, active_bytes, comp);
                }
            }
        }
        K_CV_RETURN_SUCCESS
    }

    /// Clean-room BT.601 conversion from BGRA8 to NV12 (`420v` video range or `420f` full range).
    pub fn bgra_to_nv12(&self, full_range: bool) -> Result<Self, CVReturn> {
        if self.layout.pixel_format != K_CV_PIXEL_FORMAT_TYPE_32BGRA {
            return Err(K_CV_RETURN_INVALID_PIXEL_FORMAT);
        }
        let fmt = if full_range {
            K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_FULL_RANGE
        } else {
            K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_VIDEO_RANGE
        };
        let mut dst = Self::create(self.layout.width, self.layout.height, fmt)?;
        let y_plane = dst.layout.planes[0];
        let uv_plane = dst.layout.planes[1];

        for y in 0..self.layout.height {
            for x in 0..self.layout.width {
                let Some([b, g, r, _]) = self.read_bgra_pixel(x, y) else {
                    continue;
                };
                let (rf, gf, bf) = (r as i32, g as i32, b as i32);
                let luma = if full_range {
                    ((77 * rf + 150 * gf + 29 * bf + 128) >> 8).clamp(0, 255) as u8
                } else {
                    (((66 * rf + 129 * gf + 25 * bf + 128) >> 8) + 16).clamp(16, 235) as u8
                };
                dst.data[y_plane.offset + y * y_plane.bytes_per_row + x] = luma;
            }
        }
        let cw = uv_plane.width;
        let ch = uv_plane.height;
        for cy in 0..ch {
            for cx in 0..cw {
                let mut r_sum = 0i32;
                let mut g_sum = 0i32;
                let mut b_sum = 0i32;
                let mut count = 0i32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let sx = cx * 2 + dx;
                        let sy = cy * 2 + dy;
                        if let Some([b, g, r, _]) = self.read_bgra_pixel(sx, sy) {
                            r_sum += r as i32;
                            g_sum += g as i32;
                            b_sum += b as i32;
                            count += 1;
                        }
                    }
                }
                if count == 0 {
                    continue;
                }
                let (rf, gf, bf) = (r_sum / count, g_sum / count, b_sum / count);
                let (cb, cr) = if full_range {
                    (
                        (((-43 * rf - 85 * gf + 128 * bf + 128) >> 8) + 128).clamp(0, 255) as u8,
                        (((128 * rf - 107 * gf - 21 * bf + 128) >> 8) + 128).clamp(0, 255) as u8,
                    )
                } else {
                    (
                        (((-38 * rf - 74 * gf + 112 * bf + 128) >> 8) + 128).clamp(16, 240) as u8,
                        (((112 * rf - 94 * gf - 18 * bf + 128) >> 8) + 128).clamp(16, 240) as u8,
                    )
                };
                let off = uv_plane.offset + cy * uv_plane.bytes_per_row + cx * 2;
                dst.data[off] = cb;
                dst.data[off + 1] = cr;
            }
        }
        Ok(dst)
    }

    /// Clean-room BT.601 conversion from NV12 (`420v` / `420f`) to BGRA8.
    pub fn nv12_to_bgra(&self) -> Result<Self, CVReturn> {
        let full_range = match self.layout.pixel_format {
            K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_FULL_RANGE => true,
            K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_VIDEO_RANGE => false,
            _ => return Err(K_CV_RETURN_INVALID_PIXEL_FORMAT),
        };
        let mut dst = Self::create(self.layout.width, self.layout.height, K_CV_PIXEL_FORMAT_TYPE_32BGRA)?;
        for y in 0..self.layout.height {
            for x in 0..self.layout.width {
                let Some([luma, cb, cr]) = self.read_nv12_pixel(x, y) else {
                    continue;
                };
                let (r, g, b) = if full_range {
                    let yf = luma as i32;
                    let cbf = cb as i32 - 128;
                    let crf = cr as i32 - 128;
                    (
                        (yf + ((359 * crf + 128) >> 8)).clamp(0, 255) as u8,
                        (yf - ((88 * cbf + 183 * crf + 128) >> 8)).clamp(0, 255) as u8,
                        (yf + ((454 * cbf + 128) >> 8)).clamp(0, 255) as u8,
                    )
                } else {
                    let c = (luma as i32 - 16).max(0) * 298;
                    let d = cb as i32 - 128;
                    let e = cr as i32 - 128;
                    (
                        ((c + 409 * e + 128) >> 8).clamp(0, 255) as u8,
                        ((c - 100 * d - 208 * e + 128) >> 8).clamp(0, 255) as u8,
                        ((c + 516 * d + 128) >> 8).clamp(0, 255) as u8,
                    )
                };
                dst.write_bgra_pixel(x, y, b, g, r, 255);
            }
        }
        Ok(dst)
    }
}

fn fill_row_padding(buf: &mut [u8], height: usize, bytes_per_row: usize, active_bytes: usize, pixel_bytes: usize) {
    if pixel_bytes == 0 || active_bytes == 0 || bytes_per_row <= active_bytes {
        return;
    }
    for y in 0..height {
        let row = y * bytes_per_row;
        if row + bytes_per_row > buf.len() || active_bytes < pixel_bytes {
            break;
        }
        let edge_start = row + active_bytes - pixel_bytes;
        let mut off = row + active_bytes;
        while off + pixel_bytes <= row + bytes_per_row {
            for i in 0..pixel_bytes {
                buf[off + i] = buf[edge_start + i];
            }
            off += pixel_bytes;
        }
    }
}

// ---------------------------------------------------------------------------
// PixelBufferPool configuration & accounting
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolConfig {
    pub width: usize,
    pub height: usize,
    pub pixel_format: OSType,
    pub min_buffer_count: usize,
    pub allocation_threshold: Option<usize>,
}

impl PoolConfig {
    pub const fn new(width: usize, height: usize, pixel_format: OSType) -> Self {
        Self { width, height, pixel_format, min_buffer_count: 0, allocation_threshold: None }
    }

    pub fn can_allocate(&self, active_count: usize, threshold_override: Option<usize>) -> bool {
        match threshold_override.or(self.allocation_threshold) {
            Some(limit) => active_count < limit,
            None => true,
        }
    }
}

/// Host-testable `CVPixelBufferPool` with free-list recycling and threshold accounting.
#[derive(Debug)]
pub struct PixelBufferPoolState {
    pub config: PoolConfig,
    free_list: Vec<PixelBuffer>,
    pub active_count: usize,
    pub total_allocated: u64,
    pub total_reused: u64,
}

impl PixelBufferPoolState {
    pub fn new(config: PoolConfig) -> Self {
        Self { config, free_list: Vec::new(), active_count: 0, total_allocated: 0, total_reused: 0 }
    }

    pub fn acquire(&mut self, threshold_override: Option<usize>) -> Result<PixelBuffer, CVReturn> {
        if !self.config.can_allocate(self.active_count, threshold_override) {
            return Err(K_CV_RETURN_WOULD_EXCEED_ALLOCATION_THRESHOLD);
        }
        if let Some(mut recycled) = self.free_list.pop() {
            recycled.attachments.remove_all();
            self.active_count = self.active_count.saturating_add(1);
            self.total_reused = self.total_reused.saturating_add(1);
            return Ok(recycled);
        }
        let pb = PixelBuffer::create(self.config.width.max(1), self.config.height.max(1), self.config.pixel_format)?;
        self.active_count = self.active_count.saturating_add(1);
        self.total_allocated = self.total_allocated.saturating_add(1);
        Ok(pb)
    }

    pub fn recycle(&mut self, mut pb: PixelBuffer) {
        self.active_count = self.active_count.saturating_sub(1);
        if pb.layout.width == self.config.width.max(1)
            && pb.layout.height == self.config.height.max(1)
            && pb.layout.pixel_format == self.config.pixel_format
            && !pb.lock_state.is_locked()
        {
            pb.attachments.remove_all();
            self.free_list.push(pb);
        }
    }

    pub fn free_count(&self) -> usize {
        self.free_list.len()
    }

    pub fn flush(&mut self, options: CVOptionFlags) {
        if options & K_CV_PIXEL_BUFFER_POOL_FLUSH_EXCESS_BUFFERS != 0 {
            let keep = self.config.min_buffer_count;
            if self.free_list.len() > keep {
                self.free_list.truncate(keep);
            }
        } else {
            self.free_list.clear();
        }
    }
}

// ---------------------------------------------------------------------------
// CVDisplayLink state (60 Hz pacing)
// ---------------------------------------------------------------------------

pub type DisplayLinkOutputCallback = extern "C" fn(
    display_link: *const c_void,
    in_now: *const CVTimeStamp,
    in_output_time: *const CVTimeStamp,
    flags_in: CVOptionFlags,
    flags_out: *mut CVOptionFlags,
    display_link_context: *mut c_void,
) -> CVReturn;

#[derive(Clone, Copy, Debug)]
pub struct DisplayLinkState {
    pub display_id: u32,
    pub running: bool,
    pub refresh_hz: i32,
    pub callback: Option<DisplayLinkOutputCallback>,
    pub context: *mut c_void,
    pub start_ns: Option<u64>,
    pub last_tick_ns: Option<u64>,
    pub frame_count: u64,
    pub dropped_frames: u64,
}

impl DisplayLinkState {
    pub const fn new(display_id: u32) -> Self {
        Self {
            display_id,
            running: false,
            refresh_hz: 60,
            callback: None,
            context: core::ptr::null_mut(),
            start_ns: None,
            last_tick_ns: None,
            frame_count: 0,
            dropped_frames: 0,
        }
    }

    pub const fn host_clock_frequency() -> f64 {
        1_000_000_000.0
    }

    pub const fn host_clock_minimum_time_delta() -> u32 {
        1
    }

    pub fn period_ns(&self) -> u64 {
        let hz = if self.refresh_hz > 0 { self.refresh_hz as u64 } else { 60 };
        1_000_000_000u64 / hz
    }

    pub fn actual_refresh_period_seconds(&self) -> f64 {
        if self.refresh_hz <= 0 { 0.0 } else { 1.0 / (self.refresh_hz as f64) }
    }

    pub fn set_current_display(&mut self, display_id: u32, refresh_hz: i32) -> CVReturn {
        if display_id == 0 {
            return K_CV_RETURN_INVALID_DISPLAY;
        }
        if refresh_hz <= 0 {
            return K_CV_RETURN_INVALID_ARGUMENT;
        }
        self.display_id = display_id;
        self.refresh_hz = refresh_hz;
        K_CV_RETURN_SUCCESS
    }

    pub fn set_output_callback(&mut self, cb: Option<DisplayLinkOutputCallback>, ctx: *mut c_void) -> CVReturn {
        if self.running {
            return K_CV_RETURN_DISPLAY_LINK_ALREADY_RUNNING;
        }
        self.callback = cb;
        self.context = ctx;
        K_CV_RETURN_SUCCESS
    }

    pub fn start(&mut self) -> CVReturn {
        self.start_at(0)
    }

    pub fn start_at(&mut self, now_ns: u64) -> CVReturn {
        if self.callback.is_none() {
            return K_CV_RETURN_DISPLAY_LINK_CALLBACK_NOT_SET;
        }
        if self.running {
            return K_CV_RETURN_DISPLAY_LINK_ALREADY_RUNNING;
        }
        self.running = true;
        self.start_ns = Some(now_ns);
        self.last_tick_ns = None;
        self.frame_count = 0;
        self.dropped_frames = 0;
        K_CV_RETURN_SUCCESS
    }

    pub fn stop(&mut self) -> CVReturn {
        if !self.running {
            return K_CV_RETURN_DISPLAY_LINK_NOT_RUNNING;
        }
        self.running = false;
        K_CV_RETURN_SUCCESS
    }

    pub const fn nominal_refresh_period(&self) -> CVTime {
        if self.refresh_hz <= 0 { CVTime::INDEFINITE } else { CVTime::new(1, self.refresh_hz) }
    }

    /// Next vsync boundary strictly after `now_ns` relative to `start_ns`.
    pub fn next_vsync_ns(&self, now_ns: u64) -> u64 {
        let period = self.period_ns().max(1);
        let origin = self.start_ns.unwrap_or(0);
        if now_ns <= origin {
            return origin.saturating_add(period);
        }
        let elapsed = now_ns - origin;
        let next_idx = (elapsed / period).saturating_add(1);
        origin.saturating_add(next_idx.saturating_mul(period))
    }

    /// Compute `(in_now, in_output_time)` timestamps paced to the refresh period.
    pub fn output_timestamps(&self, now_ns: u64) -> (CVTimeStamp, CVTimeStamp) {
        let now_ts = self.timestamp_from_ns(now_ns);
        let out_ns = self.next_vsync_ns(now_ns);
        let out_ts = self.timestamp_from_ns(out_ns);
        (now_ts, out_ts)
    }

    /// Invoke the registered display-link callback for `now_ns` and advance pacing state.
    pub fn fire_tick(&mut self, display_link: *const c_void, now_ns: u64) -> Result<CVOptionFlags, CVReturn> {
        if !self.running {
            return Err(K_CV_RETURN_DISPLAY_LINK_NOT_RUNNING);
        }
        let Some(cb) = self.callback else {
            return Err(K_CV_RETURN_DISPLAY_LINK_CALLBACK_NOT_SET);
        };
        let period = self.period_ns().max(1);
        if let Some(prev) = self.last_tick_ns {
            let delta = now_ns.saturating_sub(prev);
            if delta >= period.saturating_mul(2) {
                self.dropped_frames = self.dropped_frames.saturating_add((delta / period).saturating_sub(1));
            }
        }
        let (now_ts, out_ts) = self.output_timestamps(now_ns);
        let mut flags_out: CVOptionFlags = 0;
        let rc = cb(display_link, &now_ts, &out_ts, 0, &mut flags_out, self.context);
        self.last_tick_ns = Some(now_ns);
        self.frame_count = self.frame_count.saturating_add(1);
        if rc == K_CV_RETURN_SUCCESS { Ok(flags_out) } else { Err(rc) }
    }

    /// Synthesize a `CVTimeStamp` from a monotonic host timestamp in nanoseconds.
    pub fn timestamp_from_ns(&self, host_ns: u64) -> CVTimeStamp {
        let hz = if self.refresh_hz > 0 { self.refresh_hz as i64 } else { 60 };
        let scale: i64 = 1_000_000_000;
        let period = scale / hz;
        CVTimeStamp {
            version: 0,
            video_time_scale: scale as i32,
            video_time: host_ns as i64,
            host_time: host_ns,
            rate_scalar: 1.0,
            video_refresh_period: period,
            smpte_time: CVSMPTETime::default(),
            flags: K_CV_TIME_STAMP_VIDEO_HOST_TIME_VALID
                | K_CV_TIME_STAMP_VIDEO_REFRESH_PERIOD_VALID
                | K_CV_TIME_STAMP_RATE_SCALAR_VALID,
            reserved: 0,
        }
    }
}

// ---------------------------------------------------------------------------
// CVMetalTextureCache graceful stub state
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MetalTextureCacheState {
    pub flush_count: u64,
}

impl MetalTextureCacheState {
    pub const fn new() -> Self {
        Self { flush_count: 0 }
    }

    pub fn flush(&mut self) {
        self.flush_count = self.flush_count.saturating_add(1);
    }

    pub const fn create_texture_status(&self) -> CVReturn {
        K_CV_RETURN_PIXEL_BUFFER_NOT_METAL_COMPATIBLE
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_buffer_layout_and_alignment() {
        let layout = BufferLayout::allocate(10, 4, K_CV_PIXEL_FORMAT_TYPE_32BGRA).unwrap();
        assert_eq!(layout.width, 10);
        assert_eq!(layout.height, 4);
        assert!(!layout.is_planar());
        assert_eq!(layout.plane_count(), 0);
        assert_eq!(layout.bytes_per_row, 64);
        assert_eq!(layout.data_size, 256);
        assert_eq!(layout.clean_rect(), CGRect { x: 0.0, y: 0.0, width: 10.0, height: 4.0 });
    }

    #[test]
    fn nv12_biplanar_layout_and_slices() {
        let mut pb = PixelBuffer::create(16, 8, K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_BI_PLANAR_VIDEO_RANGE).unwrap();
        assert!(pb.layout.is_planar());
        assert_eq!(pb.layout.plane_count(), 2);
        assert_eq!(pb.layout.width_of_plane(0), 16);
        assert_eq!(pb.layout.height_of_plane(0), 8);
        assert_eq!(pb.layout.width_of_plane(1), 8);
        assert_eq!(pb.layout.height_of_plane(1), 4);
        pb.plane_slice_mut(0).unwrap()[0] = 0xAA;
        pb.plane_slice_mut(1).unwrap()[0] = 0x55;
        assert_eq!(pb.plane_slice(0).unwrap()[0], 0xAA);
        assert_eq!(pb.plane_slice(1).unwrap()[0], 0x55);
    }

    #[test]
    fn triplanar_420_layout() {
        let layout = BufferLayout::allocate(64, 32, K_CV_PIXEL_FORMAT_TYPE_420_YP_CB_CR8_PLANAR).unwrap();
        assert!(layout.is_planar());
        assert_eq!(layout.plane_count(), 3);
        assert_eq!(layout.bytes_per_row_of_plane(0), 64);
        assert_eq!(layout.bytes_per_row_of_plane(1), 64);
        assert_eq!(layout.bytes_per_row_of_plane(2), 64);
        assert_eq!(layout.data_size, 64 * 32 + 64 * 16 * 2);
    }

    #[test]
    fn lock_state_tracks_read_and_write() {
        let mut lock = LockState::new();
        assert!(!lock.is_locked());
        assert_eq!(lock.unlock(0), K_CV_RETURN_INVALID_ARGUMENT);
        assert_eq!(lock.lock(K_CV_PIXEL_BUFFER_LOCK_READ_ONLY), K_CV_RETURN_SUCCESS);
        assert_eq!(lock.lock(0), K_CV_RETURN_SUCCESS);
        assert_eq!(lock.total_locks(), 2);
        assert_eq!(lock.unlock(K_CV_PIXEL_BUFFER_LOCK_READ_ONLY), K_CV_RETURN_SUCCESS);
        assert!(lock.is_locked());
        assert_eq!(lock.unlock(0), K_CV_RETURN_SUCCESS);
        assert!(!lock.is_locked());
    }

    #[test]
    fn attachments_round_trip() {
        let mut map = AttachmentMap::new();
        assert!(!map.has("gamma"));
        map.set(String::from("gamma"), vec![1u8, 2], K_CV_ATTACHMENT_MODE_SHOULD_PROPAGATE);
        assert!(map.has("gamma"));
        let (v, mode) = map.get("gamma").unwrap();
        assert_eq!(v, vec![1u8, 2]);
        assert_eq!(mode, K_CV_ATTACHMENT_MODE_SHOULD_PROPAGATE);
        assert!(map.remove("gamma").is_some());
        assert!(map.is_empty());
    }

    #[test]
    fn pool_threshold_enforced() {
        let cfg = PoolConfig {
            width: 32,
            height: 32,
            pixel_format: K_CV_PIXEL_FORMAT_TYPE_32BGRA,
            min_buffer_count: 1,
            allocation_threshold: Some(2),
        };
        assert!(cfg.can_allocate(0, None));
        assert!(cfg.can_allocate(1, None));
        assert!(!cfg.can_allocate(2, None));
        assert!(cfg.can_allocate(2, Some(3)));
    }

    extern "C" fn dummy_cb(
        _: *const c_void,
        _: *const CVTimeStamp,
        _: *const CVTimeStamp,
        _: CVOptionFlags,
        _: *mut CVOptionFlags,
        _: *mut c_void,
    ) -> CVReturn {
        K_CV_RETURN_SUCCESS
    }

    #[test]
    fn display_link_lifecycle_and_timestamps() {
        let mut dl = DisplayLinkState::new(1);
        assert_eq!(dl.start(), K_CV_RETURN_DISPLAY_LINK_CALLBACK_NOT_SET);
        assert_eq!(dl.set_output_callback(Some(dummy_cb), core::ptr::null_mut()), K_CV_RETURN_SUCCESS);
        assert_eq!(dl.start(), K_CV_RETURN_SUCCESS);
        assert!(dl.running);
        assert_eq!(dl.start(), K_CV_RETURN_DISPLAY_LINK_ALREADY_RUNNING);
        let period = dl.nominal_refresh_period();
        assert_eq!(period, CVTime::new(1, 60));
        let ts = dl.timestamp_from_ns(16_666_666);
        assert_eq!(ts.host_time, 16_666_666);
        assert_eq!(ts.video_time_scale, 1_000_000_000);
        assert_ne!(ts.flags & K_CV_TIME_STAMP_HOST_TIME_VALID, 0);
        assert_eq!(dl.stop(), K_CV_RETURN_SUCCESS);
        assert_eq!(dl.stop(), K_CV_RETURN_DISPLAY_LINK_NOT_RUNNING);
    }

    #[test]
    fn compressed_and_metal_stubs() {
        assert!(!is_compressed_pixel_format_available(fourcc(b"avc1")));
        let mut cache = MetalTextureCacheState::new();
        cache.flush();
        assert_eq!(cache.flush_count, 1);
        assert_eq!(cache.create_texture_status(), K_CV_RETURN_PIXEL_BUFFER_NOT_METAL_COMPATIBLE);
    }

    #[test]
    fn bgra_pixel_backing_and_lock_gating() {
        let mut pb = PixelBuffer::create(10, 4, K_CV_PIXEL_FORMAT_TYPE_32BGRA).unwrap();
        assert!(pb.base_address_locked().is_none());
        assert_eq!(pb.lock(0), K_CV_RETURN_SUCCESS);
        assert!(pb.base_address_locked().is_some());
        assert!(pb.base_address_mut_locked().is_some());
        assert!(pb.write_bgra_pixel(9, 3, 10, 20, 30, 255));
        assert!(!pb.write_bgra_pixel(10, 3, 10, 20, 30, 255));
        assert_eq!(pb.read_bgra_pixel(9, 3), Some([10, 20, 30, 255]));
        let ext = pb.layout.extended_pixels();
        assert_eq!(ext.right, 6); // 64 - 40 = 24 bytes = 6 BGRA pixels
        assert_eq!(pb.fill_extended_pixels(), K_CV_RETURN_SUCCESS);
        let row3_end = 3 * pb.layout.bytes_per_row + 10 * 4;
        assert_eq!(&pb.data[row3_end..row3_end + 4], &[10, 20, 30, 255]);
        assert_eq!(pb.unlock(0), K_CV_RETURN_SUCCESS);
        assert!(pb.base_address_locked().is_none());
    }

    #[test]
    fn bgra_nv12_round_trip_full_and_video_range() {
        let mut src = PixelBuffer::create(8, 8, K_CV_PIXEL_FORMAT_TYPE_32BGRA).unwrap();
        assert!(src.fill_bgra(40, 180, 220, 255));
        for full in [false, true] {
            let nv12 = src.bgra_to_nv12(full).unwrap();
            assert!(nv12.layout.is_planar());
            assert_eq!(nv12.layout.plane_count(), 2);
            let back = nv12.nv12_to_bgra().unwrap();
            let [b, g, r, a] = back.read_bgra_pixel(4, 4).unwrap();
            assert_eq!(a, 255);
            assert!((b as i32 - 40).abs() <= 6, "blue drift {b}");
            assert!((g as i32 - 180).abs() <= 6, "green drift {g}");
            assert!((r as i32 - 220).abs() <= 6, "red drift {r}");
        }
        assert_eq!(src.nv12_to_bgra().unwrap_err(), K_CV_RETURN_INVALID_PIXEL_FORMAT);
    }

    #[test]
    fn pool_recycling_and_excess_flush() {
        let cfg = PoolConfig {
            width: 16,
            height: 16,
            pixel_format: K_CV_PIXEL_FORMAT_TYPE_32BGRA,
            min_buffer_count: 1,
            allocation_threshold: Some(2),
        };
        let mut pool = PixelBufferPoolState::new(cfg);
        let mut pb1 = pool.acquire(None).unwrap();
        let pb2 = pool.acquire(None).unwrap();
        assert_eq!(pool.acquire(None).unwrap_err(), K_CV_RETURN_WOULD_EXCEED_ALLOCATION_THRESHOLD);
        pb1.attachments.set(String::from("tag"), vec![1], 0);
        pool.recycle(pb1);
        pool.recycle(pb2);
        assert_eq!(pool.free_count(), 2);
        pool.flush(K_CV_PIXEL_BUFFER_POOL_FLUSH_EXCESS_BUFFERS);
        assert_eq!(pool.free_count(), 1);
        let reused = pool.acquire(None).unwrap();
        assert!(reused.attachments.is_empty());
        assert_eq!(pool.total_allocated, 2);
        assert_eq!(pool.total_reused, 1);
        pool.recycle(reused);
        pool.flush(0);
        assert_eq!(pool.free_count(), 0);
    }

    extern "C" fn counting_cb(
        _: *const c_void,
        in_now: *const CVTimeStamp,
        in_out: *const CVTimeStamp,
        _: CVOptionFlags,
        flags_out: *mut CVOptionFlags,
        ctx: *mut c_void,
    ) -> CVReturn {
        // SAFETY: test passes valid pointers to stack variables.
        unsafe {
            assert!((*in_out).host_time > (*in_now).host_time);
            if !ctx.is_null() {
                *(ctx as *mut u64) += 1;
            }
            if !flags_out.is_null() {
                *flags_out = 0x42;
            }
        }
        K_CV_RETURN_SUCCESS
    }

    #[test]
    fn display_link_60hz_pacing_and_drop_tracking() {
        let mut calls = 0u64;
        let mut dl = DisplayLinkState::new(1);
        assert_eq!(dl.period_ns(), 16_666_666);
        assert!((dl.actual_refresh_period_seconds() - 1.0 / 60.0).abs() < 1e-9);
        assert_eq!(DisplayLinkState::host_clock_frequency(), 1_000_000_000.0);
        assert_eq!(DisplayLinkState::host_clock_minimum_time_delta(), 1);
        assert_eq!(dl.set_output_callback(Some(counting_cb), (&raw mut calls).cast()), K_CV_RETURN_SUCCESS);
        assert_eq!(dl.start_at(1_000_000_000), K_CV_RETURN_SUCCESS);

        let p = dl.period_ns();
        assert_eq!(dl.fire_tick(core::ptr::null(), 1_000_000_000), Ok(0x42));
        assert_eq!(dl.fire_tick(core::ptr::null(), 1_000_000_000 + p), Ok(0x42));
        assert_eq!(dl.dropped_frames, 0);
        // Simulate jumping 3 refresh periods ahead -> 2 dropped frames.
        assert_eq!(dl.fire_tick(core::ptr::null(), 1_000_000_000 + p * 4), Ok(0x42));
        assert_eq!(dl.dropped_frames, 2);
        assert_eq!(dl.frame_count, 3);
        assert_eq!(calls, 3);
        assert_eq!(dl.next_vsync_ns(1_000_000_000 + p * 4 + 100), 1_000_000_000 + p * 5);
        assert_eq!(dl.stop(), K_CV_RETURN_SUCCESS);
        assert_eq!(dl.fire_tick(core::ptr::null(), 1_000_000_000 + p * 5), Err(K_CV_RETURN_DISPLAY_LINK_NOT_RUNNING));
    }
}
