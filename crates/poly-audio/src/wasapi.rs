//! Host-testable WASAPI shared-mode render engine and MMDevice helpers
//! (constants and layouts from public Microsoft headers: `mmdeviceapi.h`,
//! `audioclient.h`, `audiopolicy.h`, `mmreg.h`, `ksmedia.h`, `propkey.h`,
//! `propsys.h`, `winerror.h`).
//!
//! Nothing here allocates: callers supply the backing ring slice for
//! [`WasapiEngine`], keeping the crate `#![no_std]` and safe for both the
//! bare-metal kernel and Windows user-space DLLs.
//!
//! Capabilities:
//! - `WAVEFORMATEX` / `WAVEFORMATEXTENSIBLE` parsing and validation
//!   (PCM 8/16/24/32-bit, IEEE Float32/64, channel masks for mono/stereo/
//!   quad/5.1/7.1) and `IsFormatSupported` closest-match negotiation.
//! - Per-stream master volume, mute, and per-channel volume scaling
//!   ([`StreamVolume`]) backing `ISimpleAudioVolume` and `IAudioStreamVolume`,
//!   emitting 16.16 fixed-point gains compatible with `\Device\PolyAudio`.
//! - Shared-mode ring buffer and `IAudioClient` state machine
//!   ([`WasapiEngine`]): `GetBufferSize`, `GetCurrentPadding`, `Start`,
//!   `Stop`, `Reset`, `SetEventHandle`, `IAudioRenderClient::{GetBuffer,
//!   ReleaseBuffer}` (with format-aware `AUDCLNT_BUFFERFLAGS_SILENT`, e.g.
//!   `0x80` for unsigned 8-bit PCM), `IAudioClock::{GetFrequency, GetPosition}`,
//!   `IAudioClock2::GetDevicePosition`, event wakeup signaling, and underrun
//!   accounting.
//! - Endpoint `PROPERTYKEY` metadata for `IMMDevice::OpenPropertyStore`.

use crate::nt::Ring;
use crate::{Converter, Format, MAX_CHANNELS, Sample, UNITY, apply_gain};

// ----- HRESULTs (`winerror.h`, `audioclient.h`: AUDCLNT_ERR(n) = 0x88890000 + n)

pub const S_OK: u32 = 0;
pub const S_FALSE: u32 = 1;
pub const E_NOTIMPL: u32 = 0x8000_4001;
pub const E_NOINTERFACE: u32 = 0x8000_4002;
pub const E_POINTER: u32 = 0x8000_4003;
pub const E_UNEXPECTED: u32 = 0x8000_FFFF;
pub const STG_E_ACCESSDENIED: u32 = 0x8003_0005;
pub const E_ACCESSDENIED: u32 = 0x8007_0005;
pub const E_OUTOFMEMORY: u32 = 0x8007_000E;
pub const E_INVALIDARG: u32 = 0x8007_0057;
pub const E_NOTFOUND: u32 = 0x8007_0490;

pub const AUDCLNT_E_NOT_INITIALIZED: u32 = 0x8889_0001;
pub const AUDCLNT_E_ALREADY_INITIALIZED: u32 = 0x8889_0002;
pub const AUDCLNT_E_WRONG_ENDPOINT_TYPE: u32 = 0x8889_0003;
pub const AUDCLNT_E_NOT_STOPPED: u32 = 0x8889_0005;
pub const AUDCLNT_E_BUFFER_TOO_LARGE: u32 = 0x8889_0006;
pub const AUDCLNT_E_OUT_OF_ORDER: u32 = 0x8889_0007;
pub const AUDCLNT_E_UNSUPPORTED_FORMAT: u32 = 0x8889_0008;
pub const AUDCLNT_E_INVALID_SIZE: u32 = 0x8889_0009;
pub const AUDCLNT_E_BUFFER_OPERATION_PENDING: u32 = 0x8889_000B;
pub const AUDCLNT_E_EVENTHANDLE_NOT_EXPECTED: u32 = 0x8889_0011;
pub const AUDCLNT_E_EVENTHANDLE_NOT_SET: u32 = 0x8889_0014;
pub const AUDCLNT_E_INVALID_DEVICE_PERIOD: u32 = 0x8889_0020;
pub const AUDCLNT_E_INVALID_STREAM_FLAG: u32 = 0x8889_0021;

// ----- MMDevice & WASAPI constants (`mmdeviceapi.h`, `audioclient.h`, `audiopolicy.h`)

pub const E_RENDER: u32 = 0;
pub const E_CAPTURE: u32 = 1;
pub const E_ALL: u32 = 2;

pub const DEVICE_STATE_ACTIVE: u32 = 1;
pub const STGM_READ: u32 = 0;
pub const STGM_WRITE: u32 = 1;
pub const STGM_READWRITE: u32 = 2;

pub const AUDCLNT_SHAREMODE_SHARED: u32 = 0;
pub const AUDCLNT_SHAREMODE_EXCLUSIVE: u32 = 1;

pub const AUDCLNT_STREAMFLAGS_CROSSPROCESS: u32 = 0x0001_0000;
pub const AUDCLNT_STREAMFLAGS_LOOPBACK: u32 = 0x0002_0000;
pub const AUDCLNT_STREAMFLAGS_EVENTCALLBACK: u32 = 0x0004_0000;
pub const AUDCLNT_STREAMFLAGS_NOPERSIST: u32 = 0x0008_0000;
pub const AUDCLNT_STREAMFLAGS_RATEADJUST: u32 = 0x0010_0000;
pub const AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY: u32 = 0x0800_0000;
pub const AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM: u32 = 0x8000_0000;

pub const AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY: u32 = 0x1;
pub const AUDCLNT_BUFFERFLAGS_SILENT: u32 = 0x2;
pub const AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR: u32 = 0x4;

pub const AUDIOCLOCK_CHARACTERISTIC_FIXED_FREQ: u32 = 1;

pub const SESSION_INACTIVE: u32 = 0;
pub const SESSION_ACTIVE: u32 = 1;

/// Default and minimum device periods in 100 ns units (10 ms / 3 ms).
pub const DEFAULT_PERIOD_HNS: i64 = 100_000;
pub const MINIMUM_PERIOD_HNS: i64 = 30_000;
/// Maximum buffer duration reported by `IAudioClient2::GetBufferSizeLimits` (2 s).
pub const MAX_BUFFER_DURATION_HNS: i64 = 20_000_000;

/// Canonical shared-mode mix format parameters.
pub const MIX_RATE: u32 = 48_000;
pub const MIX_CHANNELS: u16 = 2;

// ----- WAVEFORMATEX / WAVEFORMATEXTENSIBLE (`mmreg.h`, `ksmedia.h`)

pub const WAVE_FORMAT_PCM: u16 = 1;
pub const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
pub const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

pub const WAVEFORMATEX_SIZE: usize = 18;
pub const EXTENSIBLE_EXTRA_SIZE: u16 = 22;
pub const EXTENSIBLE_SIZE: usize = 40;

/// Tail bytes (offset 2..16) of `KSDATAFORMAT_SUBTYPE_PCM` and `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT`.
pub const SUBTYPE_TAIL: [u8; 14] = [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71];

// Speaker position bit masks (`ksmedia.h`).
pub const SPEAKER_FRONT_LEFT: u32 = 0x1;
pub const SPEAKER_FRONT_RIGHT: u32 = 0x2;
pub const SPEAKER_FRONT_CENTER: u32 = 0x4;
pub const SPEAKER_LOW_FREQUENCY: u32 = 0x8;
pub const SPEAKER_BACK_LEFT: u32 = 0x10;
pub const SPEAKER_BACK_RIGHT: u32 = 0x20;
pub const SPEAKER_SIDE_LEFT: u32 = 0x200;
pub const SPEAKER_SIDE_RIGHT: u32 = 0x400;

pub const KSAUDIO_SPEAKER_MONO: u32 = SPEAKER_FRONT_CENTER;
pub const KSAUDIO_SPEAKER_STEREO: u32 = SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT;
pub const KSAUDIO_SPEAKER_QUAD: u32 = SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT | SPEAKER_BACK_LEFT | SPEAKER_BACK_RIGHT;
pub const KSAUDIO_SPEAKER_5POINT1: u32 = SPEAKER_FRONT_LEFT
    | SPEAKER_FRONT_RIGHT
    | SPEAKER_FRONT_CENTER
    | SPEAKER_LOW_FREQUENCY
    | SPEAKER_BACK_LEFT
    | SPEAKER_BACK_RIGHT;
pub const KSAUDIO_SPEAKER_5POINT1_SURROUND: u32 = SPEAKER_FRONT_LEFT
    | SPEAKER_FRONT_RIGHT
    | SPEAKER_FRONT_CENTER
    | SPEAKER_LOW_FREQUENCY
    | SPEAKER_SIDE_LEFT
    | SPEAKER_SIDE_RIGHT;
pub const KSAUDIO_SPEAKER_7POINT1_SURROUND: u32 = KSAUDIO_SPEAKER_5POINT1 | SPEAKER_SIDE_LEFT | SPEAKER_SIDE_RIGHT;

/// Default channel mask for `channels` speakers (`ksmedia.h`).
pub const fn default_channel_mask(channels: u16) -> u32 {
    match channels {
        1 => KSAUDIO_SPEAKER_MONO,
        2 => KSAUDIO_SPEAKER_STEREO,
        4 => KSAUDIO_SPEAKER_QUAD,
        6 => KSAUDIO_SPEAKER_5POINT1_SURROUND,
        8 => KSAUDIO_SPEAKER_7POINT1_SURROUND,
        _ => 0,
    }
}

/// Whether `mask` is acceptable for `channels`: `0` (unspecified) is allowed;
/// otherwise the number of set speaker bits must match `channels`.
pub const fn is_valid_channel_mask(channels: u16, mask: u32) -> bool {
    if mask == 0 {
        return true;
    }
    mask.count_ones() == channels as u32
}

/// Parsed audio format with container width, valid bits and speaker mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaveFormatSpec {
    pub format: Format,
    /// Bytes per frame (`nChannels * (wBitsPerSample / 8)`).
    pub block_align: u32,
    pub bits_per_sample: u16,
    pub valid_bits: u16,
    pub channel_mask: u32,
    pub is_float: bool,
    pub extensible: bool,
}

impl WaveFormatSpec {
    /// Whether the mixer consumes this format natively without conversion.
    pub const fn is_native(&self, mix_rate: u32, mix_channels: u16) -> bool {
        self.format.rate == mix_rate
            && self.format.channels as u16 == mix_channels
            && matches!(self.format.sample, Sample::S16 | Sample::S24_3 | Sample::S32 | Sample::Float)
    }

    /// Silence pattern for one sample in this format.
    pub fn silence_sample(&self) -> [u8; 8] {
        self.format.sample.silence()
    }
}

fn read_u16_le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn read_u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// Encode a canonical 40-byte `WAVEFORMATEXTENSIBLE`.
pub fn encode_extensible(rate: u32, channels: u16, bits: u16, float: bool, channel_mask: u32) -> [u8; EXTENSIBLE_SIZE] {
    let block = channels * (bits / 8);
    let subtype = if float { WAVE_FORMAT_IEEE_FLOAT } else { WAVE_FORMAT_PCM };
    let mut b = [0u8; EXTENSIBLE_SIZE];
    b[0..2].copy_from_slice(&WAVE_FORMAT_EXTENSIBLE.to_le_bytes());
    b[2..4].copy_from_slice(&channels.to_le_bytes());
    b[4..8].copy_from_slice(&rate.to_le_bytes());
    b[8..12].copy_from_slice(&(rate.saturating_mul(u32::from(block))).to_le_bytes());
    b[12..14].copy_from_slice(&block.to_le_bytes());
    b[14..16].copy_from_slice(&bits.to_le_bytes());
    b[16..18].copy_from_slice(&EXTENSIBLE_EXTRA_SIZE.to_le_bytes());
    b[18..20].copy_from_slice(&bits.to_le_bytes());
    b[20..24].copy_from_slice(&channel_mask.to_le_bytes());
    b[24..26].copy_from_slice(&subtype.to_le_bytes());
    b[26..40].copy_from_slice(&SUBTYPE_TAIL);
    b
}

/// Canonical 40-byte mix format: 48 kHz, stereo, 32-bit IEEE float, mask `0x3`.
pub fn mix_format() -> [u8; EXTENSIBLE_SIZE] {
    encode_extensible(MIX_RATE, MIX_CHANNELS, 32, true, KSAUDIO_SPEAKER_STEREO)
}

/// Parse a `WAVEFORMATEX` (18 bytes) or `WAVEFORMATEXTENSIBLE` (40 bytes).
///
/// Returns:
/// - `Err(E_POINTER)` if `bytes.len() < WAVEFORMATEX_SIZE`.
/// - `Err(E_INVALIDARG)` if `WAVE_FORMAT_EXTENSIBLE` has `cbSize < 22`, too few bytes,
///   or `wValidBitsPerSample > wBitsPerSample`.
/// - `Ok(None)` if the format tag, subtype GUID, sample width, channel count or rate
///   is unsupported.
/// - `Ok(Some(spec))` for a valid PCM or IEEE float format.
pub fn parse_wave_format(bytes: &[u8]) -> Result<Option<WaveFormatSpec>, u32> {
    if bytes.len() < WAVEFORMATEX_SIZE {
        return Err(E_POINTER);
    }
    let tag = read_u16_le(bytes, 0);
    let channels = read_u16_le(bytes, 2);
    let rate = read_u32_le(bytes, 4);
    let bits = read_u16_le(bytes, 14);
    let (is_float, valid_bits, channel_mask, extensible) = match tag {
        WAVE_FORMAT_PCM => (false, bits, default_channel_mask(channels), false),
        WAVE_FORMAT_IEEE_FLOAT => (true, bits, default_channel_mask(channels), false),
        WAVE_FORMAT_EXTENSIBLE => {
            if read_u16_le(bytes, 16) < EXTENSIBLE_EXTRA_SIZE || bytes.len() < EXTENSIBLE_SIZE {
                return Err(E_INVALIDARG);
            }
            if bytes[26..40] != SUBTYPE_TAIL {
                return Ok(None);
            }
            let float = match read_u16_le(bytes, 24) {
                WAVE_FORMAT_PCM => false,
                WAVE_FORMAT_IEEE_FLOAT => true,
                _ => return Ok(None),
            };
            let raw_valid = read_u16_le(bytes, 18);
            let valid = if raw_valid == 0 { bits } else { raw_valid };
            if valid > bits {
                return Err(E_INVALIDARG);
            }
            let mask = read_u32_le(bytes, 20);
            if !is_valid_channel_mask(channels, mask) {
                return Ok(None);
            }
            (float, valid, mask, true)
        }
        _ => return Ok(None),
    };
    let sample = match (is_float, bits, valid_bits) {
        (true, 32, 32) => Sample::Float,
        (true, 64, 64) => Sample::Float64,
        (false, 8, 8) => Sample::U8,
        (false, 16, 16) => Sample::S16,
        (false, 24, 24) => Sample::S24_3,
        // 24-bit in 32-bit container (MSB-aligned in Windows WAVEFORMATEXTENSIBLE)
        (false, 32, 24) | (false, 32, 32) => Sample::S32,
        _ => return Ok(None),
    };
    if channels == 0 || channels as usize > MAX_CHANNELS || rate == 0 {
        return Ok(None);
    }
    let format = Format::new(sample, channels as u8, rate);
    let block_align = u32::from(channels) * u32::from(bits / 8);
    Ok(Some(WaveFormatSpec {
        format,
        block_align,
        bits_per_sample: bits,
        valid_bits,
        channel_mask,
        is_float,
        extensible,
    }))
}

/// Negotiate the closest shared-mode format to return via `IsFormatSupported`.
///
/// Always returns the engine's canonical shared-mode mix format (`mix_rate`,
/// `mix_channels`, 32-bit IEEE float, `WAVEFORMATEXTENSIBLE`).
pub fn closest_match_format(mix_rate: u32, mix_channels: u16) -> [u8; EXTENSIBLE_SIZE] {
    encode_extensible(mix_rate, mix_channels, 32, true, default_channel_mask(mix_channels))
}

/// `IAudioClient::IsFormatSupported` in shared mode.
///
/// Returns `(hresult, Some(closest_format))` when returning `S_FALSE`, or
/// `(hresult, None)` otherwise.
pub fn is_shared_format_supported(
    mode: u32,
    bytes: Option<&[u8]>,
    has_closest_out: bool,
    mix_rate: u32,
    mix_channels: u16,
) -> (u32, Option<[u8; EXTENSIBLE_SIZE]>) {
    let Some(bytes) = bytes else { return (E_POINTER, None) };
    if mode != AUDCLNT_SHAREMODE_SHARED {
        return (AUDCLNT_E_UNSUPPORTED_FORMAT, None);
    }
    match parse_wave_format(bytes) {
        Err(e) => (e, None),
        Ok(Some(spec)) if spec.is_native(mix_rate, mix_channels) => (S_OK, None),
        Ok(Some(_)) if !has_closest_out => (E_POINTER, None),
        Ok(Some(_)) => (S_FALSE, Some(closest_match_format(mix_rate, mix_channels))),
        Ok(None) => (AUDCLNT_E_UNSUPPORTED_FORMAT, None),
    }
}

/// Validate `IAudioClient::Initialize` stream flags.
pub fn check_stream_flags(flags: u32) -> Result<(), u32> {
    if flags & 0x20 != 0 {
        return Err(E_INVALIDARG);
    }
    if flags & 0xFFFF != 0 {
        return Err(AUDCLNT_E_INVALID_STREAM_FLAG);
    }
    Ok(())
}

/// Frames per 10 ms engine period at `rate`.
pub const fn period_frames(rate: u32) -> u32 {
    let p = rate / 100;
    if p == 0 { 1 } else { p }
}

/// Buffer size in frames for a requested duration in 100 ns units.
/// At least `2 * period_frames(rate) + 96` (1056 frames at 48 kHz).
pub fn buffer_frames(rate: u32, duration_hns: i64) -> u32 {
    let least = 2 * period_frames(rate) + 96;
    let asked = (duration_hns.max(0) as u128 * u128::from(rate) / 10_000_000) as u64;
    asked.clamp(u64::from(least), u64::from(u32::MAX)) as u32
}

/// Validate `IAudioClient::Initialize` arguments.
///
/// Native formats (`mix_rate`, `mix_channels`, PCM16/24/32 or Float32) are
/// accepted directly. When `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM` is set, any
/// valid PCM or IEEE float format (1..=8 channels, including mono, stereo,
/// quad, 5.1 and 7.1) is accepted.
pub fn check_stream_init(
    mode: u32,
    flags: u32,
    duration_hns: i64,
    bytes: Option<&[u8]>,
) -> Result<WaveFormatSpec, u32> {
    if mode > AUDCLNT_SHAREMODE_EXCLUSIVE {
        return Err(E_INVALIDARG);
    }
    check_stream_flags(flags)?;
    let bytes = bytes.ok_or(E_POINTER)?;
    if duration_hns < 0 {
        return Err(E_INVALIDARG);
    }
    if mode == AUDCLNT_SHAREMODE_EXCLUSIVE {
        return Err(AUDCLNT_E_UNSUPPORTED_FORMAT);
    }
    let spec = parse_wave_format(bytes)?.ok_or(AUDCLNT_E_UNSUPPORTED_FORMAT)?;
    if spec.is_native(MIX_RATE, MIX_CHANNELS) || (flags & AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM != 0) {
        Ok(spec)
    } else {
        Err(AUDCLNT_E_UNSUPPORTED_FORMAT)
    }
}

/// Minimum and maximum buffer duration limits in 100 ns units for
/// `IAudioClient2::GetBufferSizeLimits`.
pub fn buffer_size_limits_hns(bytes: &[u8], _event_driven: bool) -> Result<(i64, i64), u32> {
    let _spec = parse_wave_format(bytes)?.ok_or(AUDCLNT_E_UNSUPPORTED_FORMAT)?;
    Ok((MINIMUM_PERIOD_HNS, MAX_BUFFER_DURATION_HNS))
}

// ----- volume & mute (`ISimpleAudioVolume` / `IAudioStreamVolume`)

/// Validate a linear WASAPI volume scalar (`0.0..=1.0`, not NaN).
pub fn validate_volume(level: f32) -> Result<f32, u32> {
    if level.is_nan() || !(0.0..=1.0).contains(&level) {
        return Err(E_INVALIDARG);
    }
    Ok(level)
}

/// Convert a linear volume scalar `0.0..=1.0` to 16.16 fixed-point gain (`0..=UNITY`).
pub fn linear_to_gain(level: f32) -> u32 {
    if level.is_nan() || level <= 0.0 {
        return 0;
    }
    if level >= 1.0 {
        return UNITY;
    }
    // Round to nearest fixed-point step without pulling in libm.
    ((level * UNITY as f32) + 0.5) as u32
}

/// Per-stream master volume, mute flag, and per-channel volumes backing
/// `ISimpleAudioVolume` and `IAudioStreamVolume`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StreamVolume {
    master: f32,
    mute: bool,
    channels: usize,
    channel_levels: [f32; MAX_CHANNELS],
}

impl StreamVolume {
    /// New volume state for `channels` channels (clamped to `1..=MAX_CHANNELS`),
    /// initialized to unity (1.0) and unmuted.
    pub const fn new(channels: u8) -> StreamVolume {
        let ch = if channels == 0 {
            1
        } else if channels as usize > MAX_CHANNELS {
            MAX_CHANNELS
        } else {
            channels as usize
        };
        StreamVolume { master: 1.0, mute: false, channels: ch, channel_levels: [1.0; MAX_CHANNELS] }
    }

    pub const fn channel_count(&self) -> u32 {
        self.channels as u32
    }

    pub const fn master_volume(&self) -> f32 {
        self.master
    }

    pub fn set_master_volume(&mut self, level: f32) -> Result<(), u32> {
        self.master = validate_volume(level)?;
        Ok(())
    }

    pub const fn mute(&self) -> bool {
        self.mute
    }

    pub fn set_mute(&mut self, mute: bool) {
        self.mute = mute;
    }

    pub fn channel_volume(&self, index: u32) -> Result<f32, u32> {
        let i = index as usize;
        if i >= self.channels {
            return Err(E_INVALIDARG);
        }
        Ok(self.channel_levels[i])
    }

    pub fn set_channel_volume(&mut self, index: u32, level: f32) -> Result<(), u32> {
        let i = index as usize;
        if i >= self.channels {
            return Err(E_INVALIDARG);
        }
        self.channel_levels[i] = validate_volume(level)?;
        Ok(())
    }

    pub fn set_all_volumes(&mut self, levels: &[f32]) -> Result<(), u32> {
        if levels.len() != self.channels {
            return Err(E_INVALIDARG);
        }
        for &l in levels {
            validate_volume(l)?;
        }
        for (dst, &src) in self.channel_levels.iter_mut().zip(levels.iter()) {
            *dst = src;
        }
        Ok(())
    }

    pub fn all_volumes(&self, out: &mut [f32]) -> Result<(), u32> {
        if out.len() != self.channels {
            return Err(E_INVALIDARG);
        }
        out.copy_from_slice(&self.channel_levels[..self.channels]);
        Ok(())
    }

    /// Effective 16.16 fixed-point gains per channel (`master * channel[c]`,
    /// or `0` when muted). Channels beyond `self.channels` repeat the master
    /// gain (or 0 when muted).
    pub fn effective_gains(&self) -> [u32; MAX_CHANNELS] {
        if self.mute {
            return [0; MAX_CHANNELS];
        }
        let mut out = [linear_to_gain(self.master); MAX_CHANNELS];
        for (i, slot) in out.iter_mut().take(self.channels).enumerate() {
            *slot = linear_to_gain(self.master * self.channel_levels[i]);
        }
        out
    }

    /// Scale one internal-domain sample for `channel` by this volume state.
    pub fn scale_sample(&self, sample: i32, channel: usize) -> i32 {
        let gains = self.effective_gains();
        let g = gains.get(channel).copied().unwrap_or(0);
        apply_gain(sample, g)
    }

    /// Encode the effective gains for `\Device\PolyAudio` `SET_GAIN`.
    pub fn encode_gains(&self) -> [u8; MAX_CHANNELS * 4] {
        let gains = self.effective_gains();
        let mut b = [0u8; MAX_CHANNELS * 4];
        for (i, &g) in gains.iter().enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&g.to_le_bytes());
        }
        b
    }
}

/// Convert, resample and mix `input` into `acc`, applying `volume`'s gains.
pub fn convert_and_scale(conv: &mut Converter, input: &[u8], acc: &mut [i32], volume: &StreamVolume) -> (usize, usize) {
    let gains = volume.effective_gains();
    conv.mix(input, acc, &gains)
}

// ----- shared-mode ring buffer & IAudioClient state machine

/// Host-testable WASAPI shared-mode render state machine operating on a
/// caller-owned ring buffer slice (`buffer_frames * block_align` bytes).
#[derive(Clone, Copy, Debug)]
pub struct WasapiEngine {
    pub spec: WaveFormatSpec,
    pub period: u32,
    pub event_flag: bool,
    pub event_handle: Option<usize>,
    ring: Ring,
    /// Frames at the front of the ring already sent ahead to the backend.
    sent: u32,
    /// Outstanding `GetBuffer` frame count.
    outstanding: Option<u32>,
    /// Per-stream volume and mute control.
    pub volume: StreamVolume,
}

impl WasapiEngine {
    /// Create a new engine for a validated `spec`, stream `flags`, and
    /// requested `duration_hns` (100 ns units).
    pub fn new(spec: WaveFormatSpec, flags: u32, duration_hns: i64) -> WasapiEngine {
        let cap = buffer_frames(spec.format.rate, duration_hns);
        WasapiEngine {
            spec,
            period: period_frames(spec.format.rate),
            event_flag: flags & AUDCLNT_STREAMFLAGS_EVENTCALLBACK != 0,
            event_handle: None,
            ring: Ring::new(cap),
            sent: 0,
            outstanding: None,
            volume: StreamVolume::new(spec.format.channels),
        }
    }

    /// Required byte length of the caller-provided ring buffer slice.
    pub fn ring_bytes(&self) -> usize {
        self.ring.capacity() as usize * self.spec.block_align as usize
    }

    /// `IAudioClient::GetBufferSize` (frames).
    pub fn buffer_size(&self) -> u32 {
        self.ring.capacity()
    }

    /// `IAudioClient::GetCurrentPadding` (frames written and not yet consumed).
    pub fn padding(&self) -> u32 {
        self.ring.queued()
    }

    /// Free frames available for `GetBuffer`.
    pub fn free_frames(&self) -> u32 {
        self.ring.room()
    }

    /// Whether the stream is currently running.
    pub fn running(&self) -> bool {
        self.ring.running()
    }

    /// Frames released and not yet sent ahead to the backend.
    pub fn unsent_frames(&self) -> u32 {
        self.padding().saturating_sub(self.sent)
    }

    /// Silence frames accumulated while running without data.
    pub fn silence_frames(&self) -> u64 {
        self.ring.info().silence
    }

    /// Underrun count recorded while running without data.
    pub fn underruns(&self) -> u32 {
        self.ring.info().underruns
    }

    /// `IAudioRenderClient::GetBuffer(frames)`.
    ///
    /// Returns `Ok(true)` if the caller should hand out a writable buffer of
    /// `frames * block_align` bytes, or `Ok(false)` when `frames == 0`.
    pub fn get_buffer(&mut self, frames: u32) -> Result<bool, u32> {
        if self.outstanding.is_some() {
            return Err(AUDCLNT_E_OUT_OF_ORDER);
        }
        if frames == 0 {
            return Ok(false);
        }
        if frames > self.free_frames() {
            return Err(AUDCLNT_E_BUFFER_TOO_LARGE);
        }
        self.outstanding = Some(frames);
        Ok(true)
    }

    /// Fill `frames` frames in `ring` at `spans` with format-accurate silence.
    fn write_silence(&self, ring: &mut [u8], spans: crate::nt::Spans) {
        let fb = self.spec.block_align as usize;
        let ss = self.spec.format.sample.bytes();
        let ch = self.spec.format.channels as usize;
        let sil = self.spec.silence_sample();
        for (start, len) in [spans.first, spans.second] {
            if len == 0 {
                continue;
            }
            let base = start as usize * fb;
            let dst = &mut ring[base..base + len as usize * fb];
            if sil[..ss].iter().all(|&b| b == 0) {
                dst.fill(0);
            } else {
                for frame in dst.chunks_exact_mut(fb) {
                    for c in 0..ch {
                        frame[c * ss..(c + 1) * ss].copy_from_slice(&sil[..ss]);
                    }
                }
            }
        }
    }

    /// `IAudioRenderClient::ReleaseBuffer(frames, flags)`.
    ///
    /// Writes `frames` from `src` (or format-aware silence when
    /// `AUDCLNT_BUFFERFLAGS_SILENT` is set or `src` is shorter than needed)
    /// into the caller-owned `ring` slice.
    pub fn release_buffer(&mut self, frames: u32, flags: u32, src: &[u8], ring: &mut [u8]) -> Result<(), u32> {
        if frames == 0 {
            self.outstanding = None;
            return Ok(());
        }
        if flags & !AUDCLNT_BUFFERFLAGS_SILENT != 0 {
            return Err(E_INVALIDARG);
        }
        let asked = self.outstanding.ok_or(AUDCLNT_E_OUT_OF_ORDER)?;
        if frames > asked {
            return Err(AUDCLNT_E_INVALID_SIZE);
        }
        let fb = self.spec.block_align as usize;
        let bytes = frames as usize * fb;
        if ring.len() < self.ring_bytes() {
            return Err(E_INVALIDARG);
        }
        let spans = self.ring.write(frames);
        if flags & AUDCLNT_BUFFERFLAGS_SILENT != 0 || src.len() < bytes {
            self.write_silence(ring, spans);
        } else {
            let first_bytes = spans.first.1 as usize * fb;
            let f0 = spans.first.0 as usize * fb;
            ring[f0..f0 + first_bytes].copy_from_slice(&src[..first_bytes]);
            if spans.second.1 > 0 {
                let s0 = spans.second.0 as usize * fb;
                let second_bytes = spans.second.1 as usize * fb;
                ring[s0..s0 + second_bytes].copy_from_slice(&src[first_bytes..first_bytes + second_bytes]);
            }
        }
        self.outstanding = None;
        Ok(())
    }

    /// Copy up to `max_frames` released-but-unsent frames from `ring` into
    /// `dst` without advancing padding. Returns the number of frames copied.
    pub fn send_into(&mut self, max_frames: u32, ring: &[u8], dst: &mut [u8]) -> usize {
        let fb = self.spec.block_align as usize;
        if fb == 0 || ring.len() < self.ring_bytes() {
            return 0;
        }
        let cap = self.ring.capacity() as usize;
        let avail = self.unsent_frames();
        let n = max_frames.min(avail).min((dst.len() / fb) as u32);
        if n == 0 {
            return 0;
        }
        let start_frame = ((self.ring.taken() + u64::from(self.sent)) % cap as u64) as usize;
        let first = (n as usize).min(cap - start_frame);
        let first_bytes = first * fb;
        dst[..first_bytes].copy_from_slice(&ring[start_frame * fb..start_frame * fb + first_bytes]);
        let second = n as usize - first;
        if second > 0 {
            let second_bytes = second * fb;
            dst[first_bytes..first_bytes + second_bytes].copy_from_slice(&ring[..second_bytes]);
        }
        self.sent += n;
        n as usize
    }

    /// Consume up to `frames` from the ring buffer and advance the clock.
    /// If the stream is running and had fewer than `frames` queued, the
    /// shortfall is counted as silence / underrun.
    ///
    /// Returns the number of queued frames actually consumed.
    pub fn consume(&mut self, frames: u64) -> u32 {
        let queued = u64::from(self.padding());
        let n = frames.min(queued) as u32;
        if n > 0 {
            self.ring.consume(n);
            self.ring.heard(u64::from(n));
            self.sent = self.sent.saturating_sub(n);
        }
        if frames > queued {
            let short = (frames - queued).min(u64::from(u32::MAX)) as u32;
            self.ring.ran_short(short);
        }
        n
    }

    /// `IAudioClient::Start`.
    pub fn start(&mut self) -> Result<(), u32> {
        if self.ring.running() {
            return Err(AUDCLNT_E_NOT_STOPPED);
        }
        if self.event_flag && self.event_handle.is_none() {
            return Err(AUDCLNT_E_EVENTHANDLE_NOT_SET);
        }
        self.ring.start();
        Ok(())
    }

    /// `IAudioClient::Stop`: returns `S_FALSE` when already stopped.
    pub fn stop(&mut self) -> u32 {
        if !self.ring.running() {
            return S_FALSE;
        }
        self.ring.stop();
        S_OK
    }

    /// `IAudioClient::Reset`: clears the buffer and zeroes the clock.
    pub fn reset(&mut self) -> Result<(), u32> {
        if self.ring.running() {
            return Err(AUDCLNT_E_NOT_STOPPED);
        }
        if self.outstanding.is_some() {
            return Err(AUDCLNT_E_BUFFER_OPERATION_PENDING);
        }
        self.ring.reset();
        self.sent = 0;
        Ok(())
    }

    /// `IAudioClient::SetEventHandle`.
    pub fn set_event_handle(&mut self, handle: usize) -> Result<(), u32> {
        if !self.event_flag {
            return Err(AUDCLNT_E_EVENTHANDLE_NOT_EXPECTED);
        }
        if handle == 0 {
            return Err(E_INVALIDARG);
        }
        if self.event_handle.is_some() {
            return Err(E_UNEXPECTED);
        }
        self.event_handle = Some(handle);
        Ok(())
    }

    /// Whether the engine should signal the registered callback event on tick.
    pub fn should_signal_event(&self) -> bool {
        self.ring.running() && self.event_flag && self.event_handle.is_some()
    }

    /// `IAudioClock::GetFrequency`: stream byte rate (`rate * block_align`).
    pub fn clock_frequency(&self) -> u64 {
        u64::from(self.spec.format.rate) * u64::from(self.spec.block_align)
    }

    /// `IAudioClock::GetPosition`: monotonic bytes consumed since open/reset.
    pub fn clock_position_bytes(&self) -> u64 {
        self.ring.taken() * u64::from(self.spec.block_align)
    }

    /// `IAudioClock2::GetDevicePosition`: monotonic frames consumed since open/reset.
    pub fn device_position_frames(&self) -> u64 {
        self.ring.taken()
    }

    /// Write one period of format-accurate silence into `dst`.
    /// Returns the number of bytes written.
    pub fn fill_silence_bytes(&self, dst: &mut [u8]) -> usize {
        let fb = self.spec.block_align as usize;
        let ss = self.spec.format.sample.bytes();
        let ch = self.spec.format.channels as usize;
        let sil = self.spec.silence_sample();
        let frames = dst.len() / fb;
        let bytes = frames * fb;
        if sil[..ss].iter().all(|&b| b == 0) {
            dst[..bytes].fill(0);
        } else {
            for frame in dst[..bytes].chunks_exact_mut(fb) {
                for c in 0..ch {
                    frame[c * ss..(c + 1) * ss].copy_from_slice(&sil[..ss]);
                }
            }
        }
        bytes
    }
}

// ----- endpoint property store metadata (`mmdeviceapi.h`, `functiondiscoverykeys_devpkey.h`, `propkey.h`)

/// Windows `PROPERTYKEY` (`wtypes.h`): 16-byte GUID (`fmtid`) + 4-byte `pid`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PropertyKey {
    pub fmtid: [u8; 16],
    pub pid: u32,
}

const fn guid_bytes(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
    let a = d1.to_le_bytes();
    let b = d2.to_le_bytes();
    let c = d3.to_le_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4], d4[5], d4[6], d4[7]]
}

/// `PKEY_Device_FriendlyName`: `{a45c254e-df1c-4efd-8020-67d146a850e0}`, 14.
pub const PKEY_DEVICE_FRIENDLY_NAME: PropertyKey = PropertyKey {
    fmtid: guid_bytes(0xA45C_254E, 0xDF1C, 0x4EFD, [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0]),
    pid: 14,
};

/// `PKEY_DeviceInterface_FriendlyName`: `{026e516e-b814-414b-83cd-856d6fef4822}`, 2.
pub const PKEY_DEVICE_INTERFACE_FRIENDLY_NAME: PropertyKey = PropertyKey {
    fmtid: guid_bytes(0x026E_516E, 0xB814, 0x414B, [0x83, 0xCD, 0x85, 0x6D, 0x6F, 0xEF, 0x48, 0x22]),
    pid: 2,
};

/// `PKEY_Device_DeviceDesc`: `{a45c254e-df1c-4efd-8020-67d146a850e0}`, 2.
pub const PKEY_DEVICE_DESC: PropertyKey = PropertyKey {
    fmtid: guid_bytes(0xA45C_254E, 0xDF1C, 0x4EFD, [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0]),
    pid: 2,
};

/// `PKEY_AudioEngine_DeviceFormat`: `{f19f064d-082c-4e27-bc73-6882a1bb8e4c}`, 0.
pub const PKEY_AUDIO_ENGINE_DEVICE_FORMAT: PropertyKey = PropertyKey {
    fmtid: guid_bytes(0xF19F_064D, 0x082C, 0x4E27, [0xBC, 0x73, 0x68, 0x82, 0xA1, 0xBB, 0x8E, 0x4C]),
    pid: 0,
};

/// `PKEY_AudioEngine_OEMFormat`: `{e4870e26-3cc5-4cd2-ba46-ca0a9a70ed04}`, 3.
pub const PKEY_AUDIO_ENGINE_OEM_FORMAT: PropertyKey = PropertyKey {
    fmtid: guid_bytes(0xE487_0E26, 0x3CC5, 0x4CD2, [0xBA, 0x46, 0xCA, 0x0A, 0x9A, 0x70, 0xED, 0x04]),
    pid: 3,
};

/// `PKEY_AudioEndpoint_FormFactor`: `{1da5d803-d492-4edd-8c23-e0c0ffee7f0e}`, 0.
pub const PKEY_AUDIO_ENDPOINT_FORM_FACTOR: PropertyKey = PropertyKey {
    fmtid: guid_bytes(0x1DA5_D803, 0xD492, 0x4EDD, [0x8C, 0x23, 0xE0, 0xC0, 0xFF, 0xEE, 0x7F, 0x0E]),
    pid: 0,
};

/// Default render endpoint display metadata.
pub const FRIENDLY_NAME: &str = "Speakers (Poly Audio)";
pub const INTERFACE_FRIENDLY_NAME: &str = "Poly Audio";
pub const DEVICE_DESC: &str = "Speakers";
/// `EndpointFormFactor::Speakers` (`mmdeviceapi.h`).
pub const FORM_FACTOR_SPEAKERS: u32 = 1;

pub const PROPERTY_KEYS: [PropertyKey; 6] = [
    PKEY_DEVICE_FRIENDLY_NAME,
    PKEY_DEVICE_INTERFACE_FRIENDLY_NAME,
    PKEY_DEVICE_DESC,
    PKEY_AUDIO_ENGINE_DEVICE_FORMAT,
    PKEY_AUDIO_ENGINE_OEM_FORMAT,
    PKEY_AUDIO_ENDPOINT_FORM_FACTOR,
];

/// Return the endpoint `PROPERTYKEY` at index `i`.
pub fn property_at(i: u32) -> Option<PropertyKey> {
    PROPERTY_KEYS.get(i as usize).copied()
}

/// Logical value of a render endpoint property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndpointProperty {
    WideString(&'static str),
    U32(u32),
    MixFormat,
}

/// Look up the value of a render endpoint property by `key`.
pub fn property_value(key: &PropertyKey) -> Option<EndpointProperty> {
    match *key {
        PKEY_DEVICE_FRIENDLY_NAME => Some(EndpointProperty::WideString(FRIENDLY_NAME)),
        PKEY_DEVICE_INTERFACE_FRIENDLY_NAME => Some(EndpointProperty::WideString(INTERFACE_FRIENDLY_NAME)),
        PKEY_DEVICE_DESC => Some(EndpointProperty::WideString(DEVICE_DESC)),
        PKEY_AUDIO_ENGINE_DEVICE_FORMAT | PKEY_AUDIO_ENGINE_OEM_FORMAT => Some(EndpointProperty::MixFormat),
        PKEY_AUDIO_ENDPOINT_FORM_FACTOR => Some(EndpointProperty::U32(FORM_FACTOR_SPEAKERS)),
        _ => None,
    }
}
