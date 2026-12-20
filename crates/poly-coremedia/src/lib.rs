//! Clean-room CoreMedia and VideoToolbox logic backing Poly's
//! `CoreMedia.framework` and `VideoToolbox.framework`.
//!
//! References: public Apple CoreMedia / VideoToolbox SDK documentation
//! (`CMTime.h`, `CMBlockBuffer.h`, `CMFormatDescription.h`, `CMSampleBuffer.h`,
//! `CMClock.h`, `VTDecompressionSession.h`, `VTCompressionSession.h`,
//! `VTPixelTransferSession.h`, `VTSession.h`, `VTUtilities.h`).

#![no_std]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

pub type OSStatus = i32;
pub type CMTimeValue = i64;
pub type CMTimeScale = i32;
pub type CMTimeEpoch = i64;
pub type CMTimeFlags = u32;
pub type CMMediaType = u32;
pub type FourCharCode = u32;

pub const NO_ERR: OSStatus = 0;

// CMTime flags (CMTime.h).
pub const K_CM_TIME_FLAGS_VALID: CMTimeFlags = 1 << 0;
pub const K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED: CMTimeFlags = 1 << 1;
pub const K_CM_TIME_FLAGS_POSITIVE_INFINITY: CMTimeFlags = 1 << 2;
pub const K_CM_TIME_FLAGS_NEGATIVE_INFINITY: CMTimeFlags = 1 << 3;
pub const K_CM_TIME_FLAGS_INDEFINITE: CMTimeFlags = 1 << 4;

// Media types (CMFormatDescription.h).
pub const K_CM_MEDIA_TYPE_VIDEO: CMMediaType = u32::from_be_bytes(*b"vide");
pub const K_CM_MEDIA_TYPE_AUDIO: CMMediaType = u32::from_be_bytes(*b"soun");

// Codec types (CMFormatDescription.h).
pub const K_CM_VIDEO_CODEC_TYPE_H264: FourCharCode = u32::from_be_bytes(*b"avc1");
pub const K_CM_VIDEO_CODEC_TYPE_HEVC: FourCharCode = u32::from_be_bytes(*b"hvc1");

// CMBlockBuffer errors (CMBlockBuffer.h).
pub const K_CM_BLOCK_BUFFER_NO_ERR: OSStatus = 0;
pub const K_CM_BLOCK_BUFFER_STRUCTURE_ALLOCATION_FAILED_ERR: OSStatus = -12700;
pub const K_CM_BLOCK_BUFFER_BLOCK_ALLOCATION_FAILED_ERR: OSStatus = -12701;
pub const K_CM_BLOCK_BUFFER_BAD_CUSTOM_BLOCK_SOURCE_ERR: OSStatus = -12702;
pub const K_CM_BLOCK_BUFFER_BAD_OFFSET_PARAMETER_ERR: OSStatus = -12703;
pub const K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR: OSStatus = -12704;
pub const K_CM_BLOCK_BUFFER_BAD_POINTER_PARAMETER_ERR: OSStatus = -12705;
pub const K_CM_BLOCK_BUFFER_EMPTY_BB_ERR: OSStatus = -12706;
pub const K_CM_BLOCK_BUFFER_UNALLOCATED_BLOCK_ERR: OSStatus = -12707;
pub const K_CM_BLOCK_BUFFER_INSUFFICIENT_SPACE_ERR: OSStatus = -12708;

// CMFormatDescription errors (CMFormatDescription.h).
pub const K_CM_FORMAT_DESCRIPTION_ERROR_INVALID_PARAMETER: OSStatus = -12710;
pub const K_CM_FORMAT_DESCRIPTION_ERROR_ALLOCATION_FAILED: OSStatus = -12711;

// CMSampleBuffer errors (CMSampleBuffer.h).
pub const K_CM_SAMPLE_BUFFER_ERROR_INVALID_PARAMETER: OSStatus = -12731;
pub const K_CM_SAMPLE_BUFFER_ERROR_REQUIRED_PARAMETER_MISSING: OSStatus = -12741;

// VideoToolbox errors (VTErrors.h).
pub const K_VT_PROPERTY_NOT_SUPPORTED_ERR: OSStatus = -12900;
pub const K_VT_PROPERTY_READ_ONLY_ERR: OSStatus = -12901;
pub const K_VT_PARAMETER_ERR: OSStatus = -12902;
pub const K_VT_INVALID_SESSION_ERR: OSStatus = -12903;
pub const K_VT_VIDEO_DECODER_NOT_AVAILABLE_NOW_ERR: OSStatus = -12910;
pub const K_VT_VIDEO_DECODER_UNSUPPORTED_DATA_FORMAT_ERR: OSStatus = -12911;
pub const K_VT_VIDEO_DECODER_MALFUNCTION_ERR: OSStatus = -12912;
pub const K_VT_VIDEO_ENCODER_NOT_AVAILABLE_NOW_ERR: OSStatus = -12915;
pub const K_VT_CODEC_NOT_AVAILABLE_ERR: OSStatus = -12913;
pub const K_VT_PIXEL_TRANSFER_NOT_SUPPORTED_ERR: OSStatus = -12914;

/// `CMTime` (CMTime.h, 24 bytes on x86_64 and arm64).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CMTime {
    pub value: CMTimeValue,
    pub timescale: CMTimeScale,
    pub flags: CMTimeFlags,
    pub epoch: CMTimeEpoch,
}

pub const K_CM_TIME_ZERO: CMTime = CMTime { value: 0, timescale: 1, flags: K_CM_TIME_FLAGS_VALID, epoch: 0 };

pub const K_CM_TIME_INVALID: CMTime = CMTime { value: 0, timescale: 0, flags: 0, epoch: 0 };

pub const K_CM_TIME_INDEFINITE: CMTime =
    CMTime { value: 0, timescale: 0, flags: K_CM_TIME_FLAGS_VALID | K_CM_TIME_FLAGS_INDEFINITE, epoch: 0 };

pub const K_CM_TIME_POSITIVE_INFINITY: CMTime =
    CMTime { value: 0, timescale: 0, flags: K_CM_TIME_FLAGS_VALID | K_CM_TIME_FLAGS_POSITIVE_INFINITY, epoch: 0 };

pub const K_CM_TIME_NEGATIVE_INFINITY: CMTime =
    CMTime { value: 0, timescale: 0, flags: K_CM_TIME_FLAGS_VALID | K_CM_TIME_FLAGS_NEGATIVE_INFINITY, epoch: 0 };

/// `CMVideoDimensions` (CMFormatDescription.h).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CMVideoDimensions {
    pub width: i32,
    pub height: i32,
}

/// `CMSampleTimingInfo` (CMSampleBuffer.h).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CMSampleTimingInfo {
    pub duration: CMTime,
    pub presentation_time_stamp: CMTime,
    pub decode_time_stamp: CMTime,
}

impl Default for CMSampleTimingInfo {
    fn default() -> Self {
        Self {
            duration: K_CM_TIME_INVALID,
            presentation_time_stamp: K_CM_TIME_INVALID,
            decode_time_stamp: K_CM_TIME_INVALID,
        }
    }
}

/// `AudioStreamBasicDescription` subset (40 bytes) for CoreMedia audio formats.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioStreamBasicDescription {
    pub sample_rate: f64,
    pub format_id: u32,
    pub format_flags: u32,
    pub bytes_per_packet: u32,
    pub frames_per_packet: u32,
    pub bytes_per_frame: u32,
    pub channels_per_frame: u32,
    pub bits_per_channel: u32,
    pub reserved: u32,
}

impl CMTime {
    #[inline]
    pub const fn make(value: CMTimeValue, timescale: CMTimeScale) -> Self {
        if timescale == 0 {
            return K_CM_TIME_INVALID;
        }
        if timescale < 0 {
            return Self {
                value: value.wrapping_neg(),
                timescale: timescale.wrapping_neg(),
                flags: K_CM_TIME_FLAGS_VALID,
                epoch: 0,
            };
        }
        Self { value, timescale, flags: K_CM_TIME_FLAGS_VALID, epoch: 0 }
    }

    #[inline]
    pub const fn is_valid(self) -> bool {
        (self.flags & K_CM_TIME_FLAGS_VALID) != 0
    }

    #[inline]
    pub const fn is_indefinite(self) -> bool {
        self.is_valid() && (self.flags & K_CM_TIME_FLAGS_INDEFINITE) != 0
    }

    #[inline]
    pub const fn is_positive_infinity(self) -> bool {
        self.is_valid() && (self.flags & K_CM_TIME_FLAGS_POSITIVE_INFINITY) != 0
    }

    #[inline]
    pub const fn is_negative_infinity(self) -> bool {
        self.is_valid() && (self.flags & K_CM_TIME_FLAGS_NEGATIVE_INFINITY) != 0
    }

    #[inline]
    pub const fn is_numeric(self) -> bool {
        self.is_valid()
            && !self.is_indefinite()
            && !self.is_positive_infinity()
            && !self.is_negative_infinity()
            && self.timescale != 0
    }

    pub fn get_seconds(self) -> f64 {
        if !self.is_valid() {
            return f64::NAN;
        }
        if self.is_indefinite() {
            return f64::NAN;
        }
        if self.is_positive_infinity() {
            return f64::INFINITY;
        }
        if self.is_negative_infinity() {
            return f64::NEG_INFINITY;
        }
        if self.timescale == 0 {
            return f64::NAN;
        }
        self.value as f64 / self.timescale as f64
    }

    pub fn compare(self, other: CMTime) -> i32 {
        if !self.is_valid() || !other.is_valid() {
            return 0;
        }
        if self.is_indefinite() || other.is_indefinite() {
            return 0;
        }
        if self.epoch != other.epoch {
            return match self.epoch.cmp(&other.epoch) {
                Ordering::Less => -1,
                Ordering::Greater => 1,
                Ordering::Equal => 0,
            };
        }
        if self.is_positive_infinity() {
            return if other.is_positive_infinity() { 0 } else { 1 };
        }
        if other.is_positive_infinity() {
            return -1;
        }
        if self.is_negative_infinity() {
            return if other.is_negative_infinity() { 0 } else { -1 };
        }
        if other.is_negative_infinity() {
            return 1;
        }
        let lhs = (self.value as i128) * (other.timescale as i128);
        let rhs = (other.value as i128) * (self.timescale as i128);
        match lhs.cmp(&rhs) {
            Ordering::Less => -1,
            Ordering::Equal => 0,
            Ordering::Greater => 1,
        }
    }

    pub fn add_time(self, other: CMTime) -> CMTime {
        if !self.is_numeric() || !other.is_numeric() {
            return K_CM_TIME_INVALID;
        }
        if self.timescale == other.timescale {
            return CMTime {
                value: self.value.saturating_add(other.value),
                timescale: self.timescale,
                flags: K_CM_TIME_FLAGS_VALID,
                epoch: self.epoch.max(other.epoch),
            };
        }
        let g = gcd_u64(self.timescale.unsigned_abs() as u64, other.timescale.unsigned_abs() as u64);
        let s1 = (other.timescale.unsigned_abs() as u64 / g) as i128;
        let s2 = (self.timescale.unsigned_abs() as u64 / g) as i128;
        let num = (self.value as i128) * s1 + (other.value as i128) * s2;
        let den = (self.timescale.unsigned_abs() as u64) / g * (other.timescale.unsigned_abs() as u64);
        let den_i = den.min(i32::MAX as u64) as i32;
        let val_i = num.clamp(i64::MIN as i128, i64::MAX as i128) as i64;
        CMTime { value: val_i, timescale: den_i, flags: K_CM_TIME_FLAGS_VALID, epoch: self.epoch.max(other.epoch) }
    }

    pub fn sub_time(self, other: CMTime) -> CMTime {
        if !other.is_numeric() {
            return K_CM_TIME_INVALID;
        }
        let neg = CMTime { value: other.value.wrapping_neg(), ..other };
        self.add_time(neg)
    }
}

impl core::ops::Add for CMTime {
    type Output = CMTime;
    fn add(self, rhs: CMTime) -> CMTime {
        self.add_time(rhs)
    }
}

impl core::ops::Sub for CMTime {
    type Output = CMTime;
    fn sub(self, rhs: CMTime) -> CMTime {
        self.sub_time(rhs)
    }
}

fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.max(1)
}

// ----- CMBlockBuffer state -----

/// Pure-Rust backing store for `CMBlockBuffer`.
#[derive(Debug, Default)]
pub struct BlockBufferState {
    data: Vec<u8>,
    allocated: bool,
    contiguous: bool,
}

impl BlockBufferState {
    pub fn empty(capacity: usize) -> Self {
        Self { data: Vec::with_capacity(capacity), allocated: false, contiguous: true }
    }

    pub fn with_data(bytes: Vec<u8>) -> Self {
        Self { data: bytes, allocated: true, contiguous: true }
    }

    pub fn ensure_memory(&mut self) -> OSStatus {
        self.allocated = true;
        K_CM_BLOCK_BUFFER_NO_ERR
    }

    pub fn append_bytes(&mut self, bytes: &[u8]) -> OSStatus {
        self.data.extend_from_slice(bytes);
        self.allocated = true;
        self.contiguous = true;
        K_CM_BLOCK_BUFFER_NO_ERR
    }

    pub fn append_zeros(&mut self, len: usize) -> OSStatus {
        self.data.resize(self.data.len() + len, 0);
        self.allocated = true;
        self.contiguous = true;
        K_CM_BLOCK_BUFFER_NO_ERR
    }

    pub fn replace_bytes(&mut self, offset: usize, src: &[u8]) -> OSStatus {
        let Some(end) = offset.checked_add(src.len()) else {
            return K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR;
        };
        if end > self.data.len() {
            return K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR;
        }
        self.data[offset..end].copy_from_slice(src);
        K_CM_BLOCK_BUFFER_NO_ERR
    }

    pub fn data_len(&self) -> usize {
        self.data.len()
    }

    pub fn is_range_contiguous(&self, offset: usize, length: usize) -> bool {
        let end = offset.saturating_add(length);
        self.contiguous && end <= self.data.len()
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.data
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.data
    }

    pub fn clone_range(&self, offset: usize, length: usize) -> Result<Vec<u8>, OSStatus> {
        if offset > self.data.len() {
            return Err(K_CM_BLOCK_BUFFER_BAD_OFFSET_PARAMETER_ERR);
        }
        let actual = if length == 0 { self.data.len() - offset } else { length };
        let Some(end) = offset.checked_add(actual) else {
            return Err(K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR);
        };
        if end > self.data.len() {
            return Err(K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR);
        }
        Ok(self.data[offset..end].to_vec())
    }
}

// ----- CMFormatDescription state -----

/// Pure-Rust backing store for `CMFormatDescription` (audio or video).
#[derive(Clone, Debug)]
pub struct FormatDescriptionState {
    pub media_type: CMMediaType,
    pub media_sub_type: FourCharCode,
    pub dimensions: CMVideoDimensions,
    pub audio_asbd: Option<AudioStreamBasicDescription>,
    pub nal_unit_header_length: i32,
    pub parameter_sets: Vec<Vec<u8>>,
    pub extensions_ptr: usize,
}

impl FormatDescriptionState {
    pub fn video(codec_type: FourCharCode, width: i32, height: i32, extensions_ptr: usize) -> Self {
        Self {
            media_type: K_CM_MEDIA_TYPE_VIDEO,
            media_sub_type: codec_type,
            dimensions: CMVideoDimensions { width, height },
            audio_asbd: None,
            nal_unit_header_length: 0,
            parameter_sets: Vec::new(),
            extensions_ptr,
        }
    }

    pub fn video_with_parameter_sets(
        codec_type: FourCharCode,
        nal_unit_header_length: i32,
        parameter_sets: Vec<Vec<u8>>,
    ) -> Self {
        Self {
            media_type: K_CM_MEDIA_TYPE_VIDEO,
            media_sub_type: codec_type,
            dimensions: CMVideoDimensions { width: 0, height: 0 },
            audio_asbd: None,
            nal_unit_header_length,
            parameter_sets,
            extensions_ptr: 0,
        }
    }

    pub fn audio(asbd: AudioStreamBasicDescription, extensions_ptr: usize) -> Self {
        Self {
            media_type: K_CM_MEDIA_TYPE_AUDIO,
            media_sub_type: asbd.format_id,
            dimensions: CMVideoDimensions { width: 0, height: 0 },
            audio_asbd: Some(asbd),
            nal_unit_header_length: 0,
            parameter_sets: Vec::new(),
            extensions_ptr,
        }
    }

    pub fn parameter_set_count(&self) -> usize {
        self.parameter_sets.len()
    }

    pub fn parameter_set(&self, index: usize) -> Option<&[u8]> {
        self.parameter_sets.get(index).map(Vec::as_slice)
    }
}

/// Pure-Rust property store for VideoToolbox sessions.
#[derive(Debug, Default)]
pub struct VTSessionProps {
    props: BTreeMap<usize, usize>,
    invalidated: bool,
}

impl VTSessionProps {
    pub fn new() -> Self {
        Self { props: BTreeMap::new(), invalidated: false }
    }

    pub fn set(&mut self, key_ptr: usize, val_ptr: usize) -> OSStatus {
        if self.invalidated {
            return K_VT_INVALID_SESSION_ERR;
        }
        if val_ptr == 0 {
            self.props.remove(&key_ptr);
        } else {
            self.props.insert(key_ptr, val_ptr);
        }
        NO_ERR
    }

    pub fn get(&self, key_ptr: usize) -> Result<usize, OSStatus> {
        if self.invalidated {
            return Err(K_VT_INVALID_SESSION_ERR);
        }
        self.props.get(&key_ptr).copied().ok_or(K_VT_PROPERTY_NOT_SUPPORTED_ERR)
    }

    pub fn invalidate(&mut self) {
        self.invalidated = true;
    }

    pub fn is_invalidated(&self) -> bool {
        self.invalidated
    }

    pub fn iter(&self) -> impl Iterator<Item = (&usize, &usize)> {
        self.props.iter()
    }
}

/// Helper to create a zeroed buffer of `n` bytes (for tests and shims).
pub fn zero_bytes(n: usize) -> Vec<u8> {
    vec![0u8; n]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmtime_arithmetic_and_compare() {
        let t1 = CMTime::make(3000, 600);
        let t2 = CMTime::make(10, 2);
        assert_eq!(t1.get_seconds(), 5.0);
        assert_eq!(t2.get_seconds(), 5.0);
        assert_eq!(t1.compare(t2), 0);

        let sum = CMTime::make(1, 3) + CMTime::make(1, 6);
        assert!((sum.get_seconds() - 0.5).abs() < 1e-12);

        let diff = CMTime::make(3, 4) - CMTime::make(1, 4);
        assert!((diff.get_seconds() - 0.5).abs() < 1e-12);

        assert_eq!(K_CM_TIME_ZERO.get_seconds(), 0.0);
        assert!(K_CM_TIME_INVALID.get_seconds().is_nan());
        assert!(K_CM_TIME_INDEFINITE.get_seconds().is_nan());
        assert_eq!(CMTime::make(10, 0), K_CM_TIME_INVALID);
        assert_eq!(CMTime::make(10, -2), CMTime::make(-10, 2));
        assert_eq!(K_CM_TIME_NEGATIVE_INFINITY.compare(K_CM_TIME_ZERO), -1);
        assert_eq!(K_CM_TIME_POSITIVE_INFINITY.compare(K_CM_TIME_ZERO), 1);
    }

    #[test]
    fn block_buffer_lifecycle() {
        let mut bb = BlockBufferState::empty(16);
        assert_eq!(bb.data_len(), 0);
        assert_eq!(bb.append_bytes(b"hello world"), K_CM_BLOCK_BUFFER_NO_ERR);
        assert_eq!(bb.data_len(), 11);
        assert!(bb.is_range_contiguous(0, 11));
        assert_eq!(bb.replace_bytes(6, b"poly!"), K_CM_BLOCK_BUFFER_NO_ERR);
        assert_eq!(bb.as_slice(), b"hello poly!");
        assert_eq!(bb.clone_range(6, 5), Ok(b"poly!".to_vec()));
        assert_eq!(bb.replace_bytes(10, b"too long"), K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR);
    }

    #[test]
    fn format_description_h264_parameter_sets() {
        let fd = FormatDescriptionState::video_with_parameter_sets(
            K_CM_VIDEO_CODEC_TYPE_H264,
            4,
            vec![vec![0x67, 0x42], vec![0x68, 0xce]],
        );
        assert_eq!(fd.media_type, K_CM_MEDIA_TYPE_VIDEO);
        assert_eq!(fd.media_sub_type, K_CM_VIDEO_CODEC_TYPE_H264);
        assert_eq!(fd.parameter_set_count(), 2);
        assert_eq!(fd.parameter_set(0), Some(&[0x67, 0x42][..]));
        assert_eq!(fd.parameter_set(1), Some(&[0x68, 0xce][..]));
        assert_eq!(fd.parameter_set(2), None);
    }

    #[test]
    fn vt_session_props_and_invalidation() {
        let mut p = VTSessionProps::new();
        assert_eq!(p.set(1, 42), NO_ERR);
        assert_eq!(p.get(1), Ok(42));
        assert_eq!(p.get(2), Err(K_VT_PROPERTY_NOT_SUPPORTED_ERR));
        p.invalidate();
        assert!(p.is_invalidated());
        assert_eq!(p.set(1, 99), K_VT_INVALID_SESSION_ERR);
        assert_eq!(p.get(1), Err(K_VT_INVALID_SESSION_ERR));
    }
}
