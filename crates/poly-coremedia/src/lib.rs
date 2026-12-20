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

// CMTimeRoundingMethod (CMTime.h).
pub const K_CM_TIME_ROUNDING_METHOD_ROUND_HALF_AWAY_FROM_ZERO: u32 = 1;
pub const K_CM_TIME_ROUNDING_METHOD_ROUND_TOWARD_ZERO: u32 = 2;
pub const K_CM_TIME_ROUNDING_METHOD_ROUND_TOWARD_POSITIVE_INFINITY: u32 = 3;
pub const K_CM_TIME_ROUNDING_METHOD_ROUND_TOWARD_NEGATIVE_INFINITY: u32 = 4;
pub const K_CM_TIME_ROUNDING_METHOD_QUICK_TIME: u32 = 5;
pub const K_CM_TIME_ROUNDING_METHOD_DEFAULT: u32 = K_CM_TIME_ROUNDING_METHOD_ROUND_HALF_AWAY_FROM_ZERO;

/// `CMTimeRange` (CMTimeRange.h, 48 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CMTimeRange {
    pub start: CMTime,
    pub duration: CMTime,
}

pub const K_CM_TIME_RANGE_ZERO: CMTimeRange = CMTimeRange { start: K_CM_TIME_ZERO, duration: K_CM_TIME_ZERO };
pub const K_CM_TIME_RANGE_INVALID: CMTimeRange = CMTimeRange { start: K_CM_TIME_INVALID, duration: K_CM_TIME_INVALID };

/// CoreGraphics-compatible size (`CGSize`, 16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}

/// CoreGraphics-compatible rect (`CGRect`, 32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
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
        if self.timescale == 0 || other.timescale == 0 {
            return 0;
        }
        let (v1, s1) = normalize_sign(self.value, self.timescale);
        let (v2, s2) = normalize_sign(other.value, other.timescale);
        let lhs = v1 * s2;
        let rhs = v2 * s1;
        match lhs.cmp(&rhs) {
            Ordering::Less => -1,
            Ordering::Equal => 0,
            Ordering::Greater => 1,
        }
    }

    pub fn add_time(self, other: CMTime) -> CMTime {
        if !self.is_valid() || !other.is_valid() {
            return K_CM_TIME_INVALID;
        }
        if self.is_indefinite() || other.is_indefinite() {
            return K_CM_TIME_INDEFINITE;
        }
        if self.is_positive_infinity() {
            return if other.is_negative_infinity() { K_CM_TIME_INDEFINITE } else { K_CM_TIME_POSITIVE_INFINITY };
        }
        if self.is_negative_infinity() {
            return if other.is_positive_infinity() { K_CM_TIME_INDEFINITE } else { K_CM_TIME_NEGATIVE_INFINITY };
        }
        if other.is_positive_infinity() {
            return K_CM_TIME_POSITIVE_INFINITY;
        }
        if other.is_negative_infinity() {
            return K_CM_TIME_NEGATIVE_INFINITY;
        }
        if !self.is_numeric() || !other.is_numeric() {
            return K_CM_TIME_INVALID;
        }
        let (v1, s1) = normalize_sign(self.value, self.timescale);
        let (v2, s2) = normalize_sign(other.value, other.timescale);
        let epoch = self.epoch.max(other.epoch);
        let rounded = (self.flags | other.flags) & K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED;
        let (num, den) = if s1 == s2 {
            (v1 + v2, s1 as u128)
        } else {
            let u1 = s1 as u64;
            let u2 = s2 as u64;
            let g = gcd_u64(u1, u2) as u128;
            let den = (u1 as u128 / g) * (u2 as u128);
            let num = v1 * (u2 as i128 / g as i128) + v2 * (u1 as i128 / g as i128);
            (num, den)
        };
        pack_rational(num, den, epoch, rounded)
    }

    pub fn sub_time(self, other: CMTime) -> CMTime {
        if !self.is_valid() || !other.is_valid() {
            return K_CM_TIME_INVALID;
        }
        if self.is_indefinite() || other.is_indefinite() {
            return K_CM_TIME_INDEFINITE;
        }
        if other.is_positive_infinity() {
            return if self.is_positive_infinity() { K_CM_TIME_INDEFINITE } else { K_CM_TIME_NEGATIVE_INFINITY };
        }
        if other.is_negative_infinity() {
            return if self.is_negative_infinity() { K_CM_TIME_INDEFINITE } else { K_CM_TIME_POSITIVE_INFINITY };
        }
        if self.is_positive_infinity() || self.is_negative_infinity() {
            return self;
        }
        if !self.is_numeric() || !other.is_numeric() {
            return K_CM_TIME_INVALID;
        }
        let (v1, s1) = normalize_sign(self.value, self.timescale);
        let (v2, s2) = normalize_sign(other.value, other.timescale);
        let epoch = self.epoch.max(other.epoch);
        let rounded = (self.flags | other.flags) & K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED;
        let (num, den) = if s1 == s2 {
            (v1 - v2, s1 as u128)
        } else {
            let u1 = s1 as u64;
            let u2 = s2 as u64;
            let g = gcd_u64(u1, u2) as u128;
            let den = (u1 as u128 / g) * (u2 as u128);
            let num = v1 * (u2 as i128 / g as i128) - v2 * (u1 as i128 / g as i128);
            (num, den)
        };
        pack_rational(num, den, epoch, rounded)
    }

    pub fn convert_scale(self, new_timescale: CMTimeScale, method: u32) -> CMTime {
        if !self.is_valid() {
            return K_CM_TIME_INVALID;
        }
        if self.is_indefinite() || self.is_positive_infinity() || self.is_negative_infinity() {
            return self;
        }
        if new_timescale == 0 || self.timescale == 0 {
            return K_CM_TIME_INVALID;
        }
        let target = new_timescale.unsigned_abs() as i128;
        let (val, src) = normalize_sign(self.value, self.timescale);
        let val = if new_timescale < 0 { -val } else { val };
        if target == src && new_timescale > 0 {
            return CMTime { value: self.value, timescale: self.timescale, flags: self.flags, epoch: self.epoch };
        }
        let num = val.saturating_mul(target);
        let (q, rem) = div_round_i128(num, src, method);
        let rounded = if rem != 0 { K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED } else { 0 };
        let clamped_q = q.clamp(i64::MIN as i128, i64::MAX as i128) as i64;
        let ts = if new_timescale == i32::MIN { i32::MAX } else { new_timescale.abs() };
        CMTime {
            value: clamped_q,
            timescale: ts,
            flags: (self.flags & !K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED) | K_CM_TIME_FLAGS_VALID | rounded,
            epoch: self.epoch,
        }
    }

    pub fn make_with_seconds(seconds: f64, preferred_timescale: CMTimeScale) -> CMTime {
        if seconds.is_nan() {
            return K_CM_TIME_INDEFINITE;
        }
        if seconds.is_infinite() {
            return if seconds > 0.0 { K_CM_TIME_POSITIVE_INFINITY } else { K_CM_TIME_NEGATIVE_INFINITY };
        }
        if preferred_timescale == 0 {
            return K_CM_TIME_INVALID;
        }
        let ts = preferred_timescale.unsigned_abs() as f64;
        let scaled = seconds * ts;
        if scaled >= i64::MAX as f64 {
            return K_CM_TIME_POSITIVE_INFINITY;
        }
        if scaled <= i64::MIN as f64 {
            return K_CM_TIME_NEGATIVE_INFINITY;
        }
        let rounded = if scaled >= 0.0 { (scaled + 0.5) as i64 } else { (scaled - 0.5) as i64 };
        let abs_ts = if preferred_timescale == i32::MIN { i32::MAX } else { preferred_timescale.abs() };
        let val = if preferred_timescale < 0 { rounded.saturating_neg() } else { rounded };
        let is_exact = (rounded as f64 - scaled).abs() == 0.0;
        let flags = K_CM_TIME_FLAGS_VALID | if is_exact { 0 } else { K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED };
        CMTime { value: val, timescale: abs_ts, flags, epoch: 0 }
    }

    pub fn multiply(self, multiplier: i32) -> CMTime {
        if !self.is_numeric() {
            return self;
        }
        let (v, s) = normalize_sign(self.value, self.timescale);
        pack_rational(v * (multiplier as i128), s as u128, self.epoch, self.flags & K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED)
    }

    pub fn multiply_by_ratio(self, multiplier: i32, divisor: i32) -> CMTime {
        if !self.is_numeric() {
            return self;
        }
        if divisor == 0 {
            return if multiplier == 0 || self.value == 0 {
                K_CM_TIME_INDEFINITE
            } else if (self.value > 0) == (multiplier > 0) {
                K_CM_TIME_POSITIVE_INFINITY
            } else {
                K_CM_TIME_NEGATIVE_INFINITY
            };
        }
        let (v, s) = normalize_sign(self.value, self.timescale);
        let mut num = v * (multiplier as i128);
        let mut den = s * (divisor as i128);
        if den < 0 {
            num = -num;
            den = -den;
        }
        pack_rational(num, den as u128, self.epoch, self.flags & K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED)
    }

    pub fn multiply_by_float64(self, multiplier: f64) -> CMTime {
        if !self.is_valid() {
            return K_CM_TIME_INVALID;
        }
        if self.is_indefinite() || multiplier.is_nan() {
            return K_CM_TIME_INDEFINITE;
        }
        if !self.is_numeric() || multiplier.is_infinite() {
            return CMTime::make_with_seconds(self.get_seconds() * multiplier, self.timescale.max(1));
        }
        let scaled = (self.value as f64) * multiplier;
        if scaled >= i64::MAX as f64 {
            return K_CM_TIME_POSITIVE_INFINITY;
        }
        if scaled <= i64::MIN as f64 {
            return K_CM_TIME_NEGATIVE_INFINITY;
        }
        let rounded = if scaled >= 0.0 { (scaled + 0.5) as i64 } else { (scaled - 0.5) as i64 };
        let flag = if (rounded as f64 - scaled).abs() == 0.0 { 0 } else { K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED };
        CMTime {
            value: rounded,
            timescale: self.timescale,
            flags: K_CM_TIME_FLAGS_VALID | (self.flags & K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED) | flag,
            epoch: self.epoch,
        }
    }

    pub fn absolute_value(self) -> CMTime {
        if !self.is_valid() {
            return K_CM_TIME_INVALID;
        }
        if self.is_indefinite() {
            return K_CM_TIME_INDEFINITE;
        }
        if self.is_negative_infinity() {
            return K_CM_TIME_POSITIVE_INFINITY;
        }
        if self.is_positive_infinity() {
            return self;
        }
        let (v, s) = normalize_sign(self.value, self.timescale);
        CMTime {
            value: v.unsigned_abs().min(i64::MAX as u128) as i64,
            timescale: s.min(i32::MAX as i128) as i32,
            flags: self.flags,
            epoch: self.epoch,
        }
    }

    pub fn minimum(self, other: CMTime) -> CMTime {
        if !self.is_valid() || !other.is_valid() {
            return K_CM_TIME_INVALID;
        }
        if self.compare(other) <= 0 { self } else { other }
    }

    pub fn maximum(self, other: CMTime) -> CMTime {
        if !self.is_valid() || !other.is_valid() {
            return K_CM_TIME_INVALID;
        }
        if self.compare(other) >= 0 { self } else { other }
    }

    pub fn clamp_to_range(self, range: CMTimeRange) -> CMTime {
        if !self.is_valid() || !range.is_valid() {
            return K_CM_TIME_INVALID;
        }
        if self.compare(range.start) < 0 {
            return range.start;
        }
        let end = range.get_end();
        if end.is_valid() && self.compare(end) > 0 { end } else { self }
    }
}

impl CMTimeRange {
    pub fn make(start: CMTime, duration: CMTime) -> Self {
        if !start.is_valid() || !duration.is_valid() {
            return K_CM_TIME_RANGE_INVALID;
        }
        Self { start, duration }
    }

    pub const fn is_valid(self) -> bool {
        self.start.is_valid() && self.duration.is_valid()
    }

    pub const fn is_indefinite(self) -> bool {
        self.start.is_indefinite() || self.duration.is_indefinite()
    }

    pub fn is_empty(self) -> bool {
        !self.is_valid() || self.duration.compare(K_CM_TIME_ZERO) == 0
    }

    pub fn get_end(self) -> CMTime {
        if !self.is_valid() {
            return K_CM_TIME_INVALID;
        }
        if self.duration.compare(K_CM_TIME_ZERO) < 0 {
            return K_CM_TIME_INVALID;
        }
        self.start.add_time(self.duration)
    }

    pub fn contains_time(self, time: CMTime) -> bool {
        if !self.is_valid() || !time.is_valid() {
            return false;
        }
        time.compare(self.start) >= 0 && time.compare(self.get_end()) < 0
    }

    pub fn equal(self, other: CMTimeRange) -> bool {
        if !self.is_valid() && !other.is_valid() {
            return true;
        }
        if !self.is_valid() || !other.is_valid() {
            return false;
        }
        self.start.compare(other.start) == 0 && self.duration.compare(other.duration) == 0
    }

    pub fn get_intersection(self, other: CMTimeRange) -> CMTimeRange {
        if !self.is_valid() || !other.is_valid() {
            return K_CM_TIME_RANGE_INVALID;
        }
        let start = self.start.maximum(other.start);
        let end = self.get_end().minimum(other.get_end());
        if end.compare(start) <= 0 {
            return CMTimeRange { start, duration: K_CM_TIME_ZERO };
        }
        CMTimeRange { start, duration: end.sub_time(start) }
    }

    pub fn get_union(self, other: CMTimeRange) -> CMTimeRange {
        if !self.is_valid() || !other.is_valid() {
            return K_CM_TIME_RANGE_INVALID;
        }
        let start = self.start.minimum(other.start);
        let end = self.get_end().maximum(other.get_end());
        CMTimeRange { start, duration: end.sub_time(start) }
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

fn normalize_sign(value: i64, timescale: i32) -> (i128, i128) {
    if timescale < 0 { (-(value as i128), -(timescale as i128)) } else { (value as i128, timescale as i128) }
}

fn div_round_i128(num: i128, den: i128, method: u32) -> (i128, i128) {
    let q = num / den;
    let r = num % den;
    if r == 0 {
        return (q, 0);
    }
    let adj = match method {
        K_CM_TIME_ROUNDING_METHOD_ROUND_TOWARD_ZERO => 0,
        K_CM_TIME_ROUNDING_METHOD_ROUND_TOWARD_POSITIVE_INFINITY => {
            if num > 0 {
                1
            } else {
                0
            }
        }
        K_CM_TIME_ROUNDING_METHOD_ROUND_TOWARD_NEGATIVE_INFINITY => {
            if num < 0 {
                -1
            } else {
                0
            }
        }
        _ => {
            // RoundHalfAwayFromZero / QuickTime / Default
            if r.unsigned_abs().saturating_mul(2) >= den.unsigned_abs() { if num > 0 { 1 } else { -1 } } else { 0 }
        }
    };
    (q + adj, r)
}

fn pack_rational(mut num: i128, mut den: u128, epoch: CMTimeEpoch, mut rounded: CMTimeFlags) -> CMTime {
    if den == 0 {
        return K_CM_TIME_INVALID;
    }
    let g = gcd_u128(num.unsigned_abs(), den);
    if g > 1 {
        num /= g as i128;
        den /= g;
    }
    while den > i32::MAX as u128 || num > i64::MAX as i128 || num < i64::MIN as i128 {
        if den <= 1 {
            break;
        }
        let next_den = den.div_ceil(2);
        let (q, rem) = div_round_i128(num, 2, K_CM_TIME_ROUNDING_METHOD_ROUND_HALF_AWAY_FROM_ZERO);
        if rem != 0 {
            rounded |= K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED;
        }
        num = q;
        den = next_den;
    }
    let den_i = den.clamp(1, i32::MAX as u128) as i32;
    let val_i = num.clamp(i64::MIN as i128, i64::MAX as i128) as i64;
    CMTime { value: val_i, timescale: den_i, flags: K_CM_TIME_FLAGS_VALID | rounded, epoch }
}

fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.max(1)
}

fn gcd_u128(mut a: u128, mut b: u128) -> u128 {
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
        let Some(new_len) = self.data.len().checked_add(len) else {
            return K_CM_BLOCK_BUFFER_BLOCK_ALLOCATION_FAILED_ERR;
        };
        self.data.resize(new_len, 0);
        self.allocated = true;
        self.contiguous = true;
        K_CM_BLOCK_BUFFER_NO_ERR
    }

    pub fn fill_bytes(&mut self, offset: usize, length: usize, fill_byte: u8) -> OSStatus {
        let actual = if length == 0 { self.data.len().saturating_sub(offset) } else { length };
        let Some(end) = offset.checked_add(actual) else {
            return K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR;
        };
        if end > self.data.len() {
            return K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR;
        }
        self.data[offset..end].fill(fill_byte);
        K_CM_BLOCK_BUFFER_NO_ERR
    }

    pub fn copy_data_bytes(&self, offset: usize, dst: &mut [u8]) -> OSStatus {
        if offset > self.data.len() {
            return K_CM_BLOCK_BUFFER_BAD_OFFSET_PARAMETER_ERR;
        }
        let Some(end) = offset.checked_add(dst.len()) else {
            return K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR;
        };
        if end > self.data.len() {
            return K_CM_BLOCK_BUFFER_BAD_LENGTH_PARAMETER_ERR;
        }
        dst.copy_from_slice(&self.data[offset..end]);
        K_CM_BLOCK_BUFFER_NO_ERR
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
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

    pub fn equal(&self, other: &Self) -> bool {
        self.media_type == other.media_type
            && self.media_sub_type == other.media_sub_type
            && self.dimensions == other.dimensions
            && self.audio_asbd == other.audio_asbd
            && self.nal_unit_header_length == other.nal_unit_header_length
            && self.parameter_sets == other.parameter_sets
    }

    pub fn clean_aperture(&self) -> CGRect {
        CGRect {
            x: 0.0,
            y: 0.0,
            width: self.dimensions.width.max(0) as f64,
            height: self.dimensions.height.max(0) as f64,
        }
    }

    pub fn presentation_dimensions(&self) -> CGSize {
        CGSize { width: self.dimensions.width.max(0) as f64, height: self.dimensions.height.max(0) as f64 }
    }
}

/// Pure-Rust backing store for `CMSampleBuffer` timing, sizes, readiness, and validity.
#[derive(Clone, Debug)]
pub struct SampleBufferState {
    pub num_samples: isize,
    pub timing_entries: Vec<CMSampleTimingInfo>,
    pub sample_sizes: Vec<usize>,
    pub data_ready: bool,
    pub valid: bool,
    pub output_pts_override: Option<CMTime>,
    pub output_duration_override: Option<CMTime>,
}

impl SampleBufferState {
    pub fn new(
        num_samples: isize,
        timing_entries: Vec<CMSampleTimingInfo>,
        sample_sizes: Vec<usize>,
        data_ready: bool,
    ) -> Self {
        Self {
            num_samples,
            timing_entries,
            sample_sizes,
            data_ready,
            valid: true,
            output_pts_override: None,
            output_duration_override: None,
        }
    }

    pub fn presentation_time_stamp(&self) -> CMTime {
        if !self.valid {
            return K_CM_TIME_INVALID;
        }
        self.timing_entries.first().map_or(K_CM_TIME_INVALID, |t| t.presentation_time_stamp)
    }

    pub fn output_presentation_time_stamp(&self) -> CMTime {
        if !self.valid {
            return K_CM_TIME_INVALID;
        }
        self.output_pts_override.unwrap_or_else(|| self.presentation_time_stamp())
    }

    pub fn set_output_presentation_time_stamp(&mut self, pts: CMTime) -> OSStatus {
        if !self.valid {
            return K_CM_SAMPLE_BUFFER_ERROR_INVALID_PARAMETER;
        }
        self.output_pts_override = Some(pts);
        NO_ERR
    }

    pub fn decode_time_stamp(&self) -> CMTime {
        if !self.valid {
            return K_CM_TIME_INVALID;
        }
        self.timing_entries.first().map_or(K_CM_TIME_INVALID, |t| t.decode_time_stamp)
    }

    pub fn duration(&self) -> CMTime {
        if !self.valid {
            return K_CM_TIME_INVALID;
        }
        if self.timing_entries.len() == 1 {
            return self.timing_entries[0].duration;
        }
        let mut total = K_CM_TIME_ZERO;
        let mut any_valid = false;
        for t in &self.timing_entries {
            if t.duration.is_valid() {
                total = total.add_time(t.duration);
                any_valid = true;
            }
        }
        if any_valid { total } else { K_CM_TIME_INVALID }
    }

    pub fn output_duration(&self) -> CMTime {
        if !self.valid {
            return K_CM_TIME_INVALID;
        }
        self.output_duration_override.unwrap_or_else(|| self.duration())
    }

    pub fn sample_timing_info(&self, index: usize) -> Result<CMSampleTimingInfo, OSStatus> {
        if !self.valid {
            return Err(K_CM_SAMPLE_BUFFER_ERROR_INVALID_PARAMETER);
        }
        if self.timing_entries.len() == 1 && (index as isize) < self.num_samples {
            return Ok(self.timing_entries[0]);
        }
        self.timing_entries.get(index).copied().ok_or(K_CM_SAMPLE_BUFFER_ERROR_INVALID_PARAMETER)
    }

    pub fn sample_size(&self, index: usize) -> usize {
        if !self.valid {
            return 0;
        }
        if self.sample_sizes.len() == 1 && (index as isize) < self.num_samples {
            return self.sample_sizes[0];
        }
        self.sample_sizes.get(index).copied().unwrap_or(0)
    }

    pub fn total_sample_size(&self) -> usize {
        if !self.valid {
            return 0;
        }
        if self.sample_sizes.len() == 1 && self.num_samples > 0 {
            return self.sample_sizes[0].saturating_mul(self.num_samples as usize);
        }
        self.sample_sizes.iter().copied().fold(0usize, usize::saturating_add)
    }

    pub fn make_data_ready(&mut self) -> OSStatus {
        if !self.valid {
            return K_CM_SAMPLE_BUFFER_ERROR_INVALID_PARAMETER;
        }
        self.data_ready = true;
        NO_ERR
    }

    pub fn invalidate(&mut self) -> OSStatus {
        self.valid = false;
        self.data_ready = false;
        NO_ERR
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

/// Lifecycle state for a `VTDecompressionSession`.
#[derive(Debug)]
pub struct VTDecompressionSessionState {
    pub props: VTSessionProps,
    pub codec_type: FourCharCode,
    pub dimensions: CMVideoDimensions,
    pub frames_submitted: u64,
    pub frames_completed: u64,
    pub pending_frames: u64,
    pub delayed_frames_flushed: u64,
}

impl VTDecompressionSessionState {
    pub fn new(codec_type: FourCharCode, dimensions: CMVideoDimensions) -> Self {
        Self {
            props: VTSessionProps::new(),
            codec_type,
            dimensions,
            frames_submitted: 0,
            frames_completed: 0,
            pending_frames: 0,
            delayed_frames_flushed: 0,
        }
    }

    pub fn can_accept(&self, desc: &FormatDescriptionState) -> bool {
        !self.props.is_invalidated()
            && desc.media_type == K_CM_MEDIA_TYPE_VIDEO
            && desc.media_sub_type == self.codec_type
            && desc.dimensions == self.dimensions
    }

    pub fn submit_frame(&mut self) -> OSStatus {
        if self.props.is_invalidated() {
            return K_VT_INVALID_SESSION_ERR;
        }
        self.frames_submitted = self.frames_submitted.saturating_add(1);
        self.pending_frames = self.pending_frames.saturating_add(1);
        NO_ERR
    }

    pub fn finish_delayed_frames(&mut self) -> OSStatus {
        if self.props.is_invalidated() {
            return K_VT_INVALID_SESSION_ERR;
        }
        self.delayed_frames_flushed = self.delayed_frames_flushed.saturating_add(self.pending_frames);
        self.frames_completed = self.frames_completed.saturating_add(self.pending_frames);
        self.pending_frames = 0;
        NO_ERR
    }

    pub fn wait_for_async_frames(&mut self) -> OSStatus {
        self.finish_delayed_frames()
    }

    pub fn invalidate(&mut self) {
        self.pending_frames = 0;
        self.props.invalidate();
    }
}

/// Lifecycle state for a `VTCompressionSession`.
#[derive(Debug)]
pub struct VTCompressionSessionState {
    pub props: VTSessionProps,
    pub width: i32,
    pub height: i32,
    pub codec_type: FourCharCode,
    pub prepared: bool,
    pub frames_submitted: u64,
    pub frames_completed: u64,
    pub pending_pts: Vec<CMTime>,
}

impl VTCompressionSessionState {
    pub fn create(width: i32, height: i32, codec_type: FourCharCode) -> Result<Self, OSStatus> {
        if width <= 0 || height <= 0 {
            return Err(K_VT_PARAMETER_ERR);
        }
        Ok(Self {
            props: VTSessionProps::new(),
            width,
            height,
            codec_type,
            prepared: false,
            frames_submitted: 0,
            frames_completed: 0,
            pending_pts: Vec::new(),
        })
    }

    pub fn prepare_to_encode(&mut self) -> OSStatus {
        if self.props.is_invalidated() {
            return K_VT_INVALID_SESSION_ERR;
        }
        self.prepared = true;
        NO_ERR
    }

    pub fn submit_frame(&mut self, pts: CMTime) -> OSStatus {
        if self.props.is_invalidated() {
            return K_VT_INVALID_SESSION_ERR;
        }
        self.prepared = true;
        self.frames_submitted = self.frames_submitted.saturating_add(1);
        self.pending_pts.push(pts);
        NO_ERR
    }

    pub fn complete_frames(&mut self, until_pts: CMTime) -> OSStatus {
        if self.props.is_invalidated() {
            return K_VT_INVALID_SESSION_ERR;
        }
        if !until_pts.is_numeric() {
            self.frames_completed = self.frames_completed.saturating_add(self.pending_pts.len() as u64);
            self.pending_pts.clear();
            return NO_ERR;
        }
        let mut remaining = Vec::new();
        for pts in self.pending_pts.drain(..) {
            if !pts.is_numeric() || pts.compare(until_pts) <= 0 {
                self.frames_completed = self.frames_completed.saturating_add(1);
            } else {
                remaining.push(pts);
            }
        }
        self.pending_pts = remaining;
        NO_ERR
    }

    pub fn invalidate(&mut self) {
        self.pending_pts.clear();
        self.prepared = false;
        self.props.invalidate();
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

    #[test]
    fn cmtime_convert_scale_infinities_and_ranges() {
        let t = CMTime::make(1, 3);
        let c = t.convert_scale(90000, K_CM_TIME_ROUNDING_METHOD_DEFAULT);
        assert_eq!(c.value, 30000);
        assert_eq!(c.timescale, 90000);
        assert_eq!(c.flags & K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED, 0);

        let r = CMTime::make(1, 3).convert_scale(10, K_CM_TIME_ROUNDING_METHOD_ROUND_TOWARD_ZERO);
        assert_eq!(r.value, 3);
        assert_ne!(r.flags & K_CM_TIME_FLAGS_HAS_BEEN_ROUNDED, 0);
        let up = CMTime::make(1, 3).convert_scale(10, K_CM_TIME_ROUNDING_METHOD_ROUND_TOWARD_POSITIVE_INFINITY);
        assert_eq!(up.value, 4);

        let from_sec = CMTime::make_with_seconds(2.5, 600);
        assert_eq!(from_sec.value, 1500);
        assert_eq!(from_sec.timescale, 600);
        assert!(CMTime::make_with_seconds(f64::NAN, 600).is_indefinite());
        assert!(CMTime::make_with_seconds(f64::INFINITY, 600).is_positive_infinity());

        // Infinity arithmetic & i64::MIN safety
        assert!(K_CM_TIME_POSITIVE_INFINITY.add_time(CMTime::make(1, 1)).is_positive_infinity());
        assert!(K_CM_TIME_POSITIVE_INFINITY.add_time(K_CM_TIME_NEGATIVE_INFINITY).is_indefinite());
        assert!(K_CM_TIME_NEGATIVE_INFINITY.sub_time(K_CM_TIME_NEGATIVE_INFINITY).is_indefinite());
        let min_t = CMTime::make(i64::MIN, 1);
        assert!(CMTime::make(0, 1).sub_time(min_t).is_valid());

        assert_eq!(CMTime::make(1, 2).multiply(3).get_seconds(), 1.5);
        assert!((CMTime::make(1, 1).multiply_by_ratio(3, 4).get_seconds() - 0.75).abs() < 1e-12);
        assert_eq!(CMTime::make(-5, 2).absolute_value().get_seconds(), 2.5);
        assert_eq!(CMTime::make(1, 2).minimum(CMTime::make(2, 2)), CMTime::make(1, 2));
        assert_eq!(CMTime::make(1, 2).maximum(CMTime::make(2, 2)), CMTime::make(2, 2));

        let r1 = CMTimeRange::make(CMTime::make(0, 10), CMTime::make(10, 10));
        let r2 = CMTimeRange::make(CMTime::make(5, 10), CMTime::make(10, 10));
        assert!(r1.contains_time(CMTime::make(5, 10)));
        assert!(!r1.contains_time(CMTime::make(10, 10)));
        let inter = r1.get_intersection(r2);
        assert_eq!(inter.start.compare(CMTime::make(5, 10)), 0);
        assert_eq!(inter.duration.compare(CMTime::make(5, 10)), 0);
        let uni = r1.get_union(r2);
        assert_eq!(uni.start.compare(CMTime::make(0, 10)), 0);
        assert_eq!(uni.duration.compare(CMTime::make(15, 10)), 0);
        assert_eq!(CMTime::make(20, 10).clamp_to_range(r1).compare(CMTime::make(10, 10)), 0);
    }

    #[test]
    fn block_buffer_fill_copy_and_sample_buffer_lifecycle() {
        let mut bb = BlockBufferState::empty(8);
        assert!(bb.is_empty());
        assert_eq!(bb.append_zeros(8), K_CM_BLOCK_BUFFER_NO_ERR);
        assert_eq!(bb.fill_bytes(2, 4, 0xAB), K_CM_BLOCK_BUFFER_NO_ERR);
        let mut out = [0u8; 4];
        assert_eq!(bb.copy_data_bytes(2, &mut out), K_CM_BLOCK_BUFFER_NO_ERR);
        assert_eq!(out, [0xAB; 4]);
        assert_eq!(bb.append_zeros(usize::MAX), K_CM_BLOCK_BUFFER_BLOCK_ALLOCATION_FAILED_ERR);

        let timing = CMSampleTimingInfo {
            duration: CMTime::make(1, 30),
            presentation_time_stamp: CMTime::make(2, 30),
            decode_time_stamp: CMTime::make(1, 30),
        };
        let mut sb = SampleBufferState::new(3, vec![timing], vec![512], false);
        assert!(!sb.data_ready);
        assert_eq!(sb.make_data_ready(), NO_ERR);
        assert!(sb.data_ready);
        assert_eq!(sb.duration(), CMTime::make(1, 30));
        assert_eq!(sb.decode_time_stamp(), CMTime::make(1, 30));
        assert_eq!(sb.total_sample_size(), 1536);
        assert_eq!(sb.sample_size(2), 512);
        assert_eq!(sb.set_output_presentation_time_stamp(CMTime::make(5, 30)), NO_ERR);
        assert_eq!(sb.output_presentation_time_stamp(), CMTime::make(5, 30));
        assert_eq!(sb.invalidate(), NO_ERR);
        assert!(!sb.valid);
        assert_eq!(sb.total_sample_size(), 0);
        assert_eq!(sb.presentation_time_stamp(), K_CM_TIME_INVALID);
    }

    #[test]
    fn vt_decompression_and_compression_session_lifecycle() {
        let fd = FormatDescriptionState::video(K_CM_VIDEO_CODEC_TYPE_H264, 1920, 1080, 0);
        let fd2 = FormatDescriptionState::video(K_CM_VIDEO_CODEC_TYPE_H264, 1920, 1080, 0);
        let fd_hevc = FormatDescriptionState::video(K_CM_VIDEO_CODEC_TYPE_HEVC, 1920, 1080, 0);
        assert!(fd.equal(&fd2));
        assert!(!fd.equal(&fd_hevc));
        assert_eq!(fd.presentation_dimensions(), CGSize { width: 1920.0, height: 1080.0 });

        let mut dec = VTDecompressionSessionState::new(
            K_CM_VIDEO_CODEC_TYPE_H264,
            CMVideoDimensions { width: 1920, height: 1080 },
        );
        assert!(dec.can_accept(&fd));
        assert!(!dec.can_accept(&fd_hevc));
        assert_eq!(dec.submit_frame(), NO_ERR);
        assert_eq!(dec.submit_frame(), NO_ERR);
        assert_eq!(dec.pending_frames, 2);
        assert_eq!(dec.wait_for_async_frames(), NO_ERR);
        assert_eq!(dec.pending_frames, 0);
        assert_eq!(dec.frames_completed, 2);
        assert_eq!(dec.delayed_frames_flushed, 2);
        dec.invalidate();
        assert!(!dec.can_accept(&fd));
        assert_eq!(dec.submit_frame(), K_VT_INVALID_SESSION_ERR);

        assert_eq!(
            VTCompressionSessionState::create(0, 1080, K_CM_VIDEO_CODEC_TYPE_H264).unwrap_err(),
            K_VT_PARAMETER_ERR
        );
        let mut enc = VTCompressionSessionState::create(1280, 720, K_CM_VIDEO_CODEC_TYPE_H264).unwrap();
        assert_eq!(enc.prepare_to_encode(), NO_ERR);
        assert!(enc.prepared);
        assert_eq!(enc.submit_frame(CMTime::make(0, 30)), NO_ERR);
        assert_eq!(enc.submit_frame(CMTime::make(1, 30)), NO_ERR);
        assert_eq!(enc.submit_frame(CMTime::make(2, 30)), NO_ERR);
        assert_eq!(enc.complete_frames(CMTime::make(1, 30)), NO_ERR);
        assert_eq!(enc.frames_completed, 2);
        assert_eq!(enc.pending_pts.len(), 1);
        assert_eq!(enc.complete_frames(K_CM_TIME_INVALID), NO_ERR);
        assert_eq!(enc.frames_completed, 3);
        enc.invalidate();
        assert_eq!(enc.prepare_to_encode(), K_VT_INVALID_SESSION_ERR);
    }
}
