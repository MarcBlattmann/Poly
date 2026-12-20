//! Clean-room CoreAudio, AudioToolbox, and AudioUnit state machines and data
//! types backing Poly's `CoreAudio.framework`, `AudioToolbox.framework`, and
//! `AudioUnit.framework`.
//!
//! References: public Apple CoreAudio / AudioToolbox / AudioUnit SDK docs
//! (`CoreAudioTypes.h`, `AudioHardware.h`, `AudioHardwareBase.h`,
//! `AudioConverter.h`, `AudioQueue.h`, `AudioFile.h`, `AudioFormat.h`,
//! `AudioComponent.h`, `AudioUnitProperties.h`).

#![no_std]

extern crate alloc;

use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec;
use alloc::vec::Vec;

pub type OSStatus = i32;
pub type AudioObjectID = u32;
pub type AudioObjectPropertySelector = u32;
pub type AudioObjectPropertyScope = u32;
pub type AudioObjectPropertyElement = u32;
pub type AudioFormatID = u32;
pub type AudioFormatFlags = u32;

// ----- Common status codes (MacTypes.h / AudioHardwareBase.h) -----
pub const NO_ERR: OSStatus = 0;
pub const PARAM_ERR: OSStatus = -50;
pub const UNIMP_ERR: OSStatus = -4;

// CoreAudio HAL status codes (four-char codes from AudioHardwareBase.h).
pub const fn fourcc(bytes: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*bytes)
}

pub const K_AUDIO_HARDWARE_NO_ERROR: OSStatus = 0;
pub const K_AUDIO_HARDWARE_UNSPECIFIED_ERROR: OSStatus = fourcc(b"what") as i32;
pub const K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR: OSStatus = fourcc(b"who?") as i32;
pub const K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR: OSStatus = fourcc(b"!siz") as i32;
pub const K_AUDIO_HARDWARE_ILLEGAL_OPERATION_ERROR: OSStatus = fourcc(b"nope") as i32;
pub const K_AUDIO_HARDWARE_BAD_OBJECT_ERROR: OSStatus = fourcc(b"!obj") as i32;
pub const K_AUDIO_HARDWARE_BAD_DEVICE_ERROR: OSStatus = fourcc(b"!dev") as i32;
pub const K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR: OSStatus = fourcc(b"unop") as i32;

// AudioToolbox status codes (AudioConverter.h / AudioFormat.h / AudioFile.h).
pub const K_AUDIO_CONVERTER_ERR_FORMAT_NOT_SUPPORTED: OSStatus = fourcc(b"fmt?") as i32;
pub const K_AUDIO_CONVERTER_ERR_OPERATION_NOT_SUPPORTED: OSStatus = 0x6f70_3f3f; // 'op??'
pub const K_AUDIO_CONVERTER_ERR_PROPERTY_NOT_SUPPORTED: OSStatus = fourcc(b"prop") as i32;
pub const K_AUDIO_CONVERTER_ERR_INVALID_INPUT_SIZE: OSStatus = fourcc(b"insz") as i32;
pub const K_AUDIO_CONVERTER_ERR_INVALID_OUTPUT_SIZE: OSStatus = fourcc(b"otsz") as i32;
pub const K_AUDIO_CONVERTER_ERR_BAD_PROPERTY_SIZE_ERROR: OSStatus = fourcc(b"!siz") as i32;
pub const K_AUDIO_CONVERTER_ERR_REQUIRES_PACKET_DESCRIPTIONS_ERROR: OSStatus = fourcc(b"!pkd") as i32;
pub const K_AUDIO_FORMAT_UNSUPPORTED_PROPERTY_ERROR: OSStatus = fourcc(b"prop") as i32;
pub const K_AUDIO_FORMAT_BAD_PROPERTY_SIZE_ERROR: OSStatus = fourcc(b"!siz") as i32;
pub const K_AUDIO_FILE_UNSUPPORTED_PROPERTY_ERROR: OSStatus = fourcc(b"pty?") as i32;
pub const K_AUDIO_FILE_INVALID_FILE_ERROR: OSStatus = fourcc(b"dta?") as i32;
pub const K_AUDIO_QUEUE_ERR_INVALID_BUFFER: OSStatus = -66687;
pub const K_AUDIO_UNIT_ERR_INVALID_PROPERTY: OSStatus = -10879;
pub const K_AUDIO_UNIT_ERR_INVALID_PARAMETER: OSStatus = -10878;
pub const K_AUDIO_UNIT_ERR_INVALID_ELEMENT: OSStatus = -10877;
pub const K_AUDIO_UNIT_ERR_NO_CONNECTION: OSStatus = -10876;
pub const K_AUDIO_UNIT_ERR_FAILED_INITIALIZATION: OSStatus = -10875;
pub const K_AUDIO_UNIT_ERR_TOO_MANY_FRAMES_TO_PROCESS: OSStatus = -10874;
pub const K_AUDIO_UNIT_ERR_INVALID_SCOPE: OSStatus = -10866;
pub const K_AUDIO_UNIT_ERR_UNINITIALIZED: OSStatus = -10867;
pub const K_AUDIO_UNIT_ERR_INVALID_PROPERTY_VALUE: OSStatus = -10851;
pub const K_AUDIO_UNIT_ERR_PROPERTY_NOT_IN_USE: OSStatus = -10850;
pub const K_AUDIO_UNIT_ERR_INITIALIZED: OSStatus = -10849;

// CoreAudio object IDs and property selectors (AudioHardware.h / AudioHardwareBase.h).
pub const K_AUDIO_OBJECT_UNKNOWN: AudioObjectID = 0;
pub const K_AUDIO_OBJECT_SYSTEM_OBJECT: AudioObjectID = 1;

/// Poly's default virtual output and input device object IDs.
pub const K_POLY_DEFAULT_OUTPUT_DEVICE_ID: AudioObjectID = 2;
pub const K_POLY_DEFAULT_INPUT_DEVICE_ID: AudioObjectID = 3;
pub const K_POLY_OUTPUT_STREAM_ID: AudioObjectID = 4;
pub const K_POLY_INPUT_STREAM_ID: AudioObjectID = 5;

pub const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: AudioObjectPropertyScope = fourcc(b"glob");
pub const K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT: AudioObjectPropertyScope = fourcc(b"inpt");
pub const K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT: AudioObjectPropertyScope = fourcc(b"outp");
pub const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: AudioObjectPropertyElement = 0;

pub const K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS: AudioObjectPropertySelector = fourcc(b"ownd");
pub const K_AUDIO_OBJECT_PROPERTY_NAME: AudioObjectPropertySelector = fourcc(b"lnam");
pub const K_AUDIO_OBJECT_PROPERTY_MANUFACTURER: AudioObjectPropertySelector = fourcc(b"lmak");

pub const K_AUDIO_HARDWARE_PROPERTY_DEVICES: AudioObjectPropertySelector = fourcc(b"dev#");
pub const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE: AudioObjectPropertySelector = fourcc(b"dIn ");
pub const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE: AudioObjectPropertySelector = fourcc(b"dOut");
pub const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_SYSTEM_OUTPUT_DEVICE: AudioObjectPropertySelector = fourcc(b"sOut");
pub const K_AUDIO_HARDWARE_PROPERTY_TRANSLATE_UID_TO_DEVICE: AudioObjectPropertySelector = fourcc(b"uidd");
pub const K_AUDIO_HARDWARE_PROPERTY_IS_INITING_OR_EXITING: AudioObjectPropertySelector = fourcc(b"inot");
pub const K_AUDIO_HARDWARE_PROPERTY_RUN_LOOP: AudioObjectPropertySelector = fourcc(b"rnlp");
pub const K_AUDIO_HARDWARE_PROPERTY_TAP_LIST: AudioObjectPropertySelector = fourcc(b"tps#");
pub const K_AUDIO_HARDWARE_PROPERTY_ALLOW_MIXING_WITH_NON_MIXABLE: AudioObjectPropertySelector = fourcc(b"mwnm");
pub const K_AUDIO_HARDWARE_PROPERTY_SERVICE_RESTARTED: AudioObjectPropertySelector = fourcc(b"srst");
pub const K_AUDIO_HARDWARE_PROPERTY_USER_SESSION_IS_ACTIVE: AudioObjectPropertySelector = fourcc(b"user");
pub const K_AUDIO_HARDWARE_PROPERTY_SLEEPING_IS_ALLOWED: AudioObjectPropertySelector = fourcc(b"slep");
pub const K_AUDIO_HARDWARE_PROPERTY_UNLOADING_IS_ALLOWED: AudioObjectPropertySelector = fourcc(b"unld");
pub const K_AUDIO_HARDWARE_PROPERTY_POWER_HINT: AudioObjectPropertySelector = fourcc(b"powh");

// AudioDevice & AudioStream property selectors (AudioHardware.h / AudioHardwareBase.h).
pub const K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE: AudioObjectPropertySelector = fourcc(b"nsrt");
pub const K_AUDIO_DEVICE_PROPERTY_AVAILABLE_NOMINAL_SAMPLE_RATES: AudioObjectPropertySelector = fourcc(b"nsr#");
pub const K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE: AudioObjectPropertySelector = fourcc(b"fsiz");
pub const K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE_RANGE: AudioObjectPropertySelector = fourcc(b"fsz#");
pub const K_AUDIO_DEVICE_PROPERTY_LATENCY: AudioObjectPropertySelector = fourcc(b"ltnc");
pub const K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET: AudioObjectPropertySelector = fourcc(b"saft");
pub const K_AUDIO_DEVICE_PROPERTY_STREAM_FORMAT: AudioObjectPropertySelector = fourcc(b"sfmt");
pub const K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION: AudioObjectPropertySelector = fourcc(b"slay");
pub const K_AUDIO_DEVICE_PROPERTY_STREAMS: AudioObjectPropertySelector = fourcc(b"stm#");
pub const K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_ALIVE: AudioObjectPropertySelector = fourcc(b"livn");
pub const K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING: AudioObjectPropertySelector = fourcc(b"goin");
pub const K_AUDIO_DEVICE_PROPERTY_TRANSPORT_TYPE: AudioObjectPropertySelector = fourcc(b"tran");
pub const K_AUDIO_DEVICE_TRANSPORT_TYPE_VIRTUAL: u32 = fourcc(b"virt");
pub const K_AUDIO_STREAM_PROPERTY_VIRTUAL_FORMAT: AudioObjectPropertySelector = fourcc(b"sfmt");
pub const K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT: AudioObjectPropertySelector = fourcc(b"pft ");

// Audio format IDs & flags (CoreAudioTypes.h).
pub const K_AUDIO_FORMAT_LINEAR_PCM: AudioFormatID = fourcc(b"lpcm");
pub const K_AUDIO_FORMAT_FLAG_IS_FLOAT: AudioFormatFlags = 1 << 0;
pub const K_AUDIO_FORMAT_FLAG_IS_BIG_ENDIAN: AudioFormatFlags = 1 << 1;
pub const K_AUDIO_FORMAT_FLAG_IS_SIGNED_INTEGER: AudioFormatFlags = 1 << 2;
pub const K_AUDIO_FORMAT_FLAG_IS_PACKED: AudioFormatFlags = 1 << 3;
pub const K_AUDIO_FORMAT_FLAG_IS_NON_INTERLEAVED: AudioFormatFlags = 1 << 5;

// AudioConverter properties (AudioConverter.h).
pub const K_AUDIO_CONVERTER_PROPERTY_CURRENT_INPUT_STREAM_DESCRIPTION: u32 = fourcc(b"acis");
pub const K_AUDIO_CONVERTER_PROPERTY_CURRENT_OUTPUT_STREAM_DESCRIPTION: u32 = fourcc(b"acos");
pub const K_AUDIO_CONVERTER_PROPERTY_SAMPLE_RATE_CONVERTER_QUALITY: u32 = fourcc(b"srcq");
pub const K_AUDIO_CONVERTER_PROPERTY_PRIME_METHOD: u32 = fourcc(b"prmm");
pub const K_AUDIO_CONVERTER_PROPERTY_PRIME_INFO: u32 = fourcc(b"prim");
pub const K_AUDIO_CONVERTER_PROPERTY_MAXIMUM_OUTPUT_PACKET_SIZE: u32 = fourcc(b"xops");
pub const K_AUDIO_CONVERTER_PROPERTY_ENCODE_BIT_RATE: u32 = fourcc(b"brat");
pub const K_AUDIO_CONVERTER_PROPERTY_CHANNEL_MAP: u32 = fourcc(b"chmp");
pub const K_AUDIO_CONVERTER_PROPERTY_COMPRESSION_MAGIC_COOKIE: u32 = fourcc(b"cmgc");
pub const K_AUDIO_CONVERTER_PROPERTY_DECOMPRESSION_MAGIC_COOKIE: u32 = fourcc(b"dmgc");

// AudioFormat properties (AudioFormat.h).
pub const K_AUDIO_FORMAT_PROPERTY_FORMAT_INFO: u32 = fourcc(b"fmti");
pub const K_AUDIO_FORMAT_PROPERTY_FORMAT_LIST: u32 = fourcc(b"flst");
pub const K_AUDIO_FORMAT_PROPERTY_FORMAT_IS_EXTERNALLY_FRAMED: u32 = fourcc(b"exfr");

// AudioUnit component types/subtypes (AUComponent.h).
pub const K_AUDIO_UNIT_TYPE_OUTPUT: u32 = fourcc(b"auou");
pub const K_AUDIO_UNIT_SUBTYPE_DEFAULT_OUTPUT: u32 = fourcc(b"def ");
pub const K_AUDIO_UNIT_SUBTYPE_HAL_OUTPUT: u32 = fourcc(b"ahal");
pub const K_AUDIO_UNIT_MANUFACTURER_APPLE: u32 = fourcc(b"appl");

// AudioUnit properties (AudioUnitProperties.h).
pub const K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT: u32 = 8;
pub const K_AUDIO_UNIT_PROPERTY_SAMPLE_RATE: u32 = 2;
pub const K_AUDIO_UNIT_PROPERTY_MAXIMUM_FRAMES_PER_SLICE: u32 = 14;
pub const K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK: u32 = 23;
pub const K_AUDIO_UNIT_PROPERTY_ELEMENT_COUNT: u32 = 11;
pub const K_AUDIO_UNIT_PROPERTY_SHOULD_ALLOCATE_BUFFER: u32 = 24;
pub const K_AUDIO_OUTPUT_UNIT_PROPERTY_ENABLE_IO: u32 = 2003;
pub const K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE: u32 = 2000;
pub const K_AUDIO_OUTPUT_UNIT_PROPERTY_SET_INPUT_CALLBACK: u32 = 2005;

/// Default canonical sample rate used by Poly's CoreAudio devices and AudioUnits.
pub const DEFAULT_SAMPLE_RATE: f64 = 48_000.0;
pub const DEFAULT_CHANNELS: u32 = 2;
pub const DEFAULT_BUFFER_FRAME_SIZE: u32 = 512;
pub const MIN_BUFFER_FRAME_SIZE: u32 = 64;
pub const MAX_BUFFER_FRAME_SIZE: u32 = 4096;
pub const DEFAULT_LATENCY_FRAMES: u32 = 128;
pub const DEFAULT_SAFETY_OFFSET_FRAMES: u32 = 64;

const NOMINAL_SAMPLE_RATES: [AudioValueRange; 3] = [
    AudioValueRange { minimum: 44_100.0, maximum: 44_100.0 },
    AudioValueRange { minimum: 48_000.0, maximum: 48_000.0 },
    AudioValueRange { minimum: 96_000.0, maximum: 96_000.0 },
];

/// `AudioObjectPropertyAddress` (AudioObject.h).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AudioObjectPropertyAddress {
    pub selector: AudioObjectPropertySelector,
    pub scope: AudioObjectPropertyScope,
    pub element: AudioObjectPropertyElement,
}

/// `AudioValueRange` (CoreAudioTypes.h, 16 bytes on all platforms).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioValueRange {
    pub minimum: f64,
    pub maximum: f64,
}

/// `AudioStreamBasicDescription` (CoreAudioTypes.h, 40 bytes on all platforms).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioStreamBasicDescription {
    pub sample_rate: f64,
    pub format_id: AudioFormatID,
    pub format_flags: AudioFormatFlags,
    pub bytes_per_packet: u32,
    pub frames_per_packet: u32,
    pub bytes_per_frame: u32,
    pub channels_per_frame: u32,
    pub bits_per_channel: u32,
    pub reserved: u32,
}

impl AudioStreamBasicDescription {
    /// Interleaved packed `Float32` linear PCM format.
    pub const fn pcm_f32_interleaved(sample_rate: f64, channels: u32) -> Self {
        let bpf = 4 * channels;
        Self {
            sample_rate,
            format_id: K_AUDIO_FORMAT_LINEAR_PCM,
            format_flags: K_AUDIO_FORMAT_FLAG_IS_FLOAT | K_AUDIO_FORMAT_FLAG_IS_PACKED,
            bytes_per_packet: bpf,
            frames_per_packet: 1,
            bytes_per_frame: bpf,
            channels_per_frame: channels,
            bits_per_channel: 32,
            reserved: 0,
        }
    }

    /// Interleaved packed signed `Int16` linear PCM format.
    pub const fn pcm_i16_interleaved(sample_rate: f64, channels: u32) -> Self {
        let bpf = 2 * channels;
        Self {
            sample_rate,
            format_id: K_AUDIO_FORMAT_LINEAR_PCM,
            format_flags: K_AUDIO_FORMAT_FLAG_IS_SIGNED_INTEGER | K_AUDIO_FORMAT_FLAG_IS_PACKED,
            bytes_per_packet: bpf,
            frames_per_packet: 1,
            bytes_per_frame: bpf,
            channels_per_frame: channels,
            bits_per_channel: 16,
            reserved: 0,
        }
    }
}

/// `AudioComponentDescription` (AudioComponent.h, 20 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioComponentDescription {
    pub component_type: u32,
    pub component_sub_type: u32,
    pub component_manufacturer: u32,
    pub component_flags: u32,
    pub component_flags_mask: u32,
}

/// `AudioConverterPrimeInfo` (AudioConverter.h, 8 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioConverterPrimeInfo {
    pub leading_frames: u32,
    pub trailing_frames: u32,
}

/// `AURenderCallbackStruct` (AudioUnitProperties.h, 16 bytes on 64-bit).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AuRenderCallback {
    pub input_proc: usize,
    pub input_proc_ref_con: usize,
}

// ----- PCM ring buffer -----

/// Single-producer / single-consumer style interleaved `f32` PCM ring buffer
/// connecting `AudioUnit` / `AudioQueue` producers to audio playback consumers.
#[derive(Clone, Debug)]
pub struct PcmRingBuffer {
    data: Vec<f32>,
    capacity_frames: usize,
    channels: usize,
    sample_rate: f64,
    read_frame: usize,
    write_frame: usize,
    len_frames: usize,
    total_written: u64,
    total_read: u64,
    underruns: u64,
    overruns: u64,
}

impl PcmRingBuffer {
    pub fn new(capacity_frames: usize, channels: u32, sample_rate: f64) -> Self {
        let ch = channels.max(1) as usize;
        let cap = capacity_frames.max(1);
        Self {
            data: vec![0.0; cap * ch],
            capacity_frames: cap,
            channels: ch,
            sample_rate,
            read_frame: 0,
            write_frame: 0,
            len_frames: 0,
            total_written: 0,
            total_read: 0,
            underruns: 0,
            overruns: 0,
        }
    }

    pub fn capacity_frames(&self) -> usize {
        self.capacity_frames
    }

    pub fn channels(&self) -> u32 {
        self.channels as u32
    }

    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    pub fn available_read_frames(&self) -> usize {
        self.len_frames
    }

    pub fn available_write_frames(&self) -> usize {
        self.capacity_frames.saturating_sub(self.len_frames)
    }

    pub fn total_frames_written(&self) -> u64 {
        self.total_written
    }

    pub fn total_frames_read(&self) -> u64 {
        self.total_read
    }

    pub fn underruns(&self) -> u64 {
        self.underruns
    }

    pub fn overruns(&self) -> u64 {
        self.overruns
    }

    pub fn clear(&mut self) {
        self.read_frame = 0;
        self.write_frame = 0;
        self.len_frames = 0;
    }

    /// Writes interleaved `f32` samples (rounded down to whole frames).
    /// Returns the number of frames written. Excess frames count as an overrun.
    pub fn write_f32(&mut self, samples: &[f32]) -> usize {
        let req_frames = samples.len() / self.channels;
        let avail = self.available_write_frames();
        let to_write = req_frames.min(avail);
        if to_write < req_frames {
            self.overruns = self.overruns.saturating_add(1);
        }
        for f in 0..to_write {
            let dst = self.write_frame * self.channels;
            let src = f * self.channels;
            self.data[dst..dst + self.channels].copy_from_slice(&samples[src..src + self.channels]);
            self.write_frame = (self.write_frame + 1) % self.capacity_frames;
        }
        self.len_frames += to_write;
        self.total_written = self.total_written.saturating_add(to_write as u64);
        to_write
    }

    /// Reads interleaved `f32` frames into `out`, returning frames read.
    pub fn read_f32(&mut self, out: &mut [f32]) -> usize {
        let req_frames = out.len() / self.channels;
        let to_read = req_frames.min(self.len_frames);
        for f in 0..to_read {
            let src = self.read_frame * self.channels;
            let dst = f * self.channels;
            out[dst..dst + self.channels].copy_from_slice(&self.data[src..src + self.channels]);
            self.read_frame = (self.read_frame + 1) % self.capacity_frames;
        }
        self.len_frames -= to_read;
        self.total_read = self.total_read.saturating_add(to_read as u64);
        to_read
    }

    /// Reads interleaved `f32` frames, zero-filling any unfilled remainder on underrun.
    /// Returns the number of non-silence frames pulled from the buffer.
    pub fn read_f32_zero_pad(&mut self, out: &mut [f32]) -> usize {
        let req_frames = out.len() / self.channels;
        let read = self.read_f32(out);
        if read < req_frames {
            self.underruns = self.underruns.saturating_add(1);
            out[read * self.channels..].fill(0.0);
        }
        read
    }
}

// ----- CoreAudio HAL state -----

/// State of a virtual CoreAudio output or input device.
#[derive(Clone, Copy, Debug)]
pub struct VirtualAudioDevice {
    pub id: AudioObjectID,
    pub stream_id: AudioObjectID,
    pub is_input: bool,
    pub sample_rate: f64,
    pub buffer_frame_size: u32,
    pub latency_frames: u32,
    pub safety_offset: u32,
    pub channels: u32,
    pub running: bool,
    pub io_proc_count: u32,
}

impl VirtualAudioDevice {
    pub const fn default_output() -> Self {
        Self {
            id: K_POLY_DEFAULT_OUTPUT_DEVICE_ID,
            stream_id: K_POLY_OUTPUT_STREAM_ID,
            is_input: false,
            sample_rate: DEFAULT_SAMPLE_RATE,
            buffer_frame_size: DEFAULT_BUFFER_FRAME_SIZE,
            latency_frames: DEFAULT_LATENCY_FRAMES,
            safety_offset: DEFAULT_SAFETY_OFFSET_FRAMES,
            channels: DEFAULT_CHANNELS,
            running: false,
            io_proc_count: 0,
        }
    }

    pub const fn default_input() -> Self {
        Self {
            id: K_POLY_DEFAULT_INPUT_DEVICE_ID,
            stream_id: K_POLY_INPUT_STREAM_ID,
            is_input: true,
            sample_rate: DEFAULT_SAMPLE_RATE,
            buffer_frame_size: DEFAULT_BUFFER_FRAME_SIZE,
            latency_frames: DEFAULT_LATENCY_FRAMES,
            safety_offset: DEFAULT_SAFETY_OFFSET_FRAMES,
            channels: DEFAULT_CHANNELS,
            running: false,
            io_proc_count: 0,
        }
    }

    pub const fn stream_format(&self) -> AudioStreamBasicDescription {
        AudioStreamBasicDescription::pcm_f32_interleaved(self.sample_rate, self.channels)
    }

    fn matches_scope(&self, scope: AudioObjectPropertyScope) -> bool {
        if scope == K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL {
            return true;
        }
        if self.is_input {
            scope == K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT
        } else {
            scope == K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT
        }
    }
}

/// Listener registration key for `AudioObjectAddPropertyListener{,Block}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ListenerEntry {
    pub object_id: AudioObjectID,
    pub address: AudioObjectPropertyAddress,
    pub proc_addr: usize,
    pub client_data: usize,
}

/// Pure-Rust CoreAudio HAL state.
///
/// By default (`AudioHardwareState::new()`), exposes a virtual stereo Float32
/// 48 kHz output device and input device so Chrome and macOS apps enumerate
/// realistic defaults. Use `AudioHardwareState::new_empty()` for zero-device tests.
#[derive(Debug)]
pub struct AudioHardwareState {
    has_default_devices: bool,
    output_device: VirtualAudioDevice,
    input_device: VirtualAudioDevice,
    listeners: Vec<ListenerEntry>,
    run_loop: usize,
    next_io_proc_id: usize,
}

impl Default for AudioHardwareState {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioHardwareState {
    /// Creates a HAL state exposing Poly's default virtual output and input devices.
    pub const fn new() -> Self {
        Self {
            has_default_devices: true,
            output_device: VirtualAudioDevice::default_output(),
            input_device: VirtualAudioDevice::default_input(),
            listeners: Vec::new(),
            run_loop: 0,
            next_io_proc_id: 1,
        }
    }

    /// Creates a HAL state with zero attached audio devices.
    pub const fn new_empty() -> Self {
        Self {
            has_default_devices: false,
            output_device: VirtualAudioDevice::default_output(),
            input_device: VirtualAudioDevice::default_input(),
            listeners: Vec::new(),
            run_loop: 0,
            next_io_proc_id: 1,
        }
    }

    fn device(&self, object_id: AudioObjectID) -> Option<&VirtualAudioDevice> {
        if !self.has_default_devices {
            return None;
        }
        if object_id == self.output_device.id {
            Some(&self.output_device)
        } else if object_id == self.input_device.id {
            Some(&self.input_device)
        } else {
            None
        }
    }

    fn device_mut(&mut self, object_id: AudioObjectID) -> Option<&mut VirtualAudioDevice> {
        if !self.has_default_devices {
            return None;
        }
        if object_id == self.output_device.id {
            Some(&mut self.output_device)
        } else if object_id == self.input_device.id {
            Some(&mut self.input_device)
        } else {
            None
        }
    }

    fn stream_device(&self, object_id: AudioObjectID) -> Option<&VirtualAudioDevice> {
        if !self.has_default_devices {
            return None;
        }
        if object_id == self.output_device.stream_id {
            Some(&self.output_device)
        } else if object_id == self.input_device.stream_id {
            Some(&self.input_device)
        } else {
            None
        }
    }

    fn is_known_object(&self, object_id: AudioObjectID) -> bool {
        object_id == K_AUDIO_OBJECT_SYSTEM_OBJECT
            || self.device(object_id).is_some()
            || self.stream_device(object_id).is_some()
    }

    pub fn has_property(&self, object_id: AudioObjectID, addr: AudioObjectPropertyAddress) -> bool {
        if object_id == K_AUDIO_OBJECT_SYSTEM_OBJECT {
            return matches!(
                addr.selector,
                K_AUDIO_HARDWARE_PROPERTY_DEVICES
                    | K_AUDIO_HARDWARE_PROPERTY_TAP_LIST
                    | K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS
                    | K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE
                    | K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE
                    | K_AUDIO_HARDWARE_PROPERTY_DEFAULT_SYSTEM_OUTPUT_DEVICE
                    | K_AUDIO_HARDWARE_PROPERTY_TRANSLATE_UID_TO_DEVICE
                    | K_AUDIO_HARDWARE_PROPERTY_IS_INITING_OR_EXITING
                    | K_AUDIO_HARDWARE_PROPERTY_RUN_LOOP
                    | K_AUDIO_HARDWARE_PROPERTY_USER_SESSION_IS_ACTIVE
                    | K_AUDIO_HARDWARE_PROPERTY_SLEEPING_IS_ALLOWED
                    | K_AUDIO_HARDWARE_PROPERTY_UNLOADING_IS_ALLOWED
                    | K_AUDIO_HARDWARE_PROPERTY_ALLOW_MIXING_WITH_NON_MIXABLE
                    | K_AUDIO_HARDWARE_PROPERTY_POWER_HINT
                    | K_AUDIO_HARDWARE_PROPERTY_SERVICE_RESTARTED
            );
        }
        if let Some(dev) = self.device(object_id) {
            return match addr.selector {
                K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE
                | K_AUDIO_DEVICE_PROPERTY_AVAILABLE_NOMINAL_SAMPLE_RATES
                | K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE
                | K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE_RANGE
                | K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_ALIVE
                | K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING
                | K_AUDIO_DEVICE_PROPERTY_TRANSPORT_TYPE
                | K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS => true,
                K_AUDIO_DEVICE_PROPERTY_LATENCY
                | K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET
                | K_AUDIO_DEVICE_PROPERTY_STREAM_FORMAT
                | K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION
                | K_AUDIO_DEVICE_PROPERTY_STREAMS => dev.matches_scope(addr.scope),
                _ => false,
            };
        }
        if self.stream_device(object_id).is_some() {
            return matches!(
                addr.selector,
                K_AUDIO_STREAM_PROPERTY_VIRTUAL_FORMAT | K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT
            );
        }
        false
    }

    pub fn is_property_settable(
        &self,
        object_id: AudioObjectID,
        addr: AudioObjectPropertyAddress,
    ) -> Result<bool, OSStatus> {
        if !self.is_known_object(object_id) {
            return Err(K_AUDIO_HARDWARE_BAD_OBJECT_ERROR);
        }
        if !self.has_property(object_id, addr) {
            return Err(K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR);
        }
        if object_id == K_AUDIO_OBJECT_SYSTEM_OBJECT {
            return Ok(matches!(
                addr.selector,
                K_AUDIO_HARDWARE_PROPERTY_RUN_LOOP
                    | K_AUDIO_HARDWARE_PROPERTY_SLEEPING_IS_ALLOWED
                    | K_AUDIO_HARDWARE_PROPERTY_UNLOADING_IS_ALLOWED
                    | K_AUDIO_HARDWARE_PROPERTY_ALLOW_MIXING_WITH_NON_MIXABLE
                    | K_AUDIO_HARDWARE_PROPERTY_POWER_HINT
            ));
        }
        Ok(matches!(
            addr.selector,
            K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE | K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE
        ))
    }

    pub fn property_data_size(
        &self,
        object_id: AudioObjectID,
        addr: AudioObjectPropertyAddress,
    ) -> Result<u32, OSStatus> {
        if object_id == K_AUDIO_OBJECT_SYSTEM_OBJECT {
            return match addr.selector {
                K_AUDIO_HARDWARE_PROPERTY_DEVICES | K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS => {
                    Ok(if self.has_default_devices { 8 } else { 0 })
                }
                K_AUDIO_HARDWARE_PROPERTY_TAP_LIST => Ok(0),
                K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE
                | K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE
                | K_AUDIO_HARDWARE_PROPERTY_DEFAULT_SYSTEM_OUTPUT_DEVICE
                | K_AUDIO_HARDWARE_PROPERTY_TRANSLATE_UID_TO_DEVICE
                | K_AUDIO_HARDWARE_PROPERTY_IS_INITING_OR_EXITING
                | K_AUDIO_HARDWARE_PROPERTY_USER_SESSION_IS_ACTIVE
                | K_AUDIO_HARDWARE_PROPERTY_SLEEPING_IS_ALLOWED
                | K_AUDIO_HARDWARE_PROPERTY_UNLOADING_IS_ALLOWED
                | K_AUDIO_HARDWARE_PROPERTY_ALLOW_MIXING_WITH_NON_MIXABLE
                | K_AUDIO_HARDWARE_PROPERTY_POWER_HINT
                | K_AUDIO_HARDWARE_PROPERTY_SERVICE_RESTARTED => Ok(4),
                K_AUDIO_HARDWARE_PROPERTY_RUN_LOOP => Ok(core::mem::size_of::<usize>() as u32),
                _ => Err(K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR),
            };
        }
        if let Some(dev) = self.device(object_id) {
            return match addr.selector {
                K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE => Ok(8),
                K_AUDIO_DEVICE_PROPERTY_AVAILABLE_NOMINAL_SAMPLE_RATES => {
                    Ok((NOMINAL_SAMPLE_RATES.len() * core::mem::size_of::<AudioValueRange>()) as u32)
                }
                K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE_RANGE => Ok(core::mem::size_of::<AudioValueRange>() as u32),
                K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE
                | K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_ALIVE
                | K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING
                | K_AUDIO_DEVICE_PROPERTY_TRANSPORT_TYPE => Ok(4),
                K_AUDIO_DEVICE_PROPERTY_LATENCY | K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET => {
                    if dev.matches_scope(addr.scope) { Ok(4) } else { Err(K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR) }
                }
                K_AUDIO_DEVICE_PROPERTY_STREAMS => {
                    if dev.matches_scope(addr.scope) {
                        Ok(4)
                    } else {
                        Ok(0)
                    }
                }
                K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS => Ok(4),
                K_AUDIO_DEVICE_PROPERTY_STREAM_FORMAT => {
                    if dev.matches_scope(addr.scope) {
                        Ok(core::mem::size_of::<AudioStreamBasicDescription>() as u32)
                    } else {
                        Err(K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR)
                    }
                }
                // `AudioBufferList` with 1 `AudioBuffer` entry on 64-bit:
                // mNumberBuffers(4) + pad(4) + mNumberChannels(4) + mDataByteSize(4) + mData(8) = 24.
                K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION => {
                    if dev.matches_scope(addr.scope) {
                        Ok((8 + core::mem::size_of::<usize>() + 8) as u32)
                    } else {
                        Ok(8)
                    }
                }
                _ => Err(K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR),
            };
        }
        if self.stream_device(object_id).is_some() {
            return match addr.selector {
                K_AUDIO_STREAM_PROPERTY_VIRTUAL_FORMAT | K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT => {
                    Ok(core::mem::size_of::<AudioStreamBasicDescription>() as u32)
                }
                _ => Err(K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR),
            };
        }
        Err(K_AUDIO_HARDWARE_BAD_OBJECT_ERROR)
    }

    /// Reads property bytes into `out` and returns the number of bytes written.
    pub fn get_property_data(
        &self,
        object_id: AudioObjectID,
        addr: AudioObjectPropertyAddress,
        out: &mut [u8],
    ) -> Result<u32, OSStatus> {
        let write_u32 = |val: u32, buf: &mut [u8]| -> Result<u32, OSStatus> {
            if buf.len() < 4 {
                return Err(K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR);
            }
            buf[..4].copy_from_slice(&val.to_ne_bytes());
            Ok(4)
        };
        let write_f64 = |val: f64, buf: &mut [u8]| -> Result<u32, OSStatus> {
            if buf.len() < 8 {
                return Err(K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR);
            }
            buf[..8].copy_from_slice(&val.to_ne_bytes());
            Ok(8)
        };
        let write_range = |r: AudioValueRange, buf: &mut [u8]| -> Result<u32, OSStatus> {
            if buf.len() < 16 {
                return Err(K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR);
            }
            buf[..8].copy_from_slice(&r.minimum.to_ne_bytes());
            buf[8..16].copy_from_slice(&r.maximum.to_ne_bytes());
            Ok(16)
        };

        if object_id == K_AUDIO_OBJECT_SYSTEM_OBJECT {
            return match addr.selector {
                K_AUDIO_HARDWARE_PROPERTY_DEVICES | K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS => {
                    if !self.has_default_devices {
                        return Ok(0);
                    }
                    if out.len() < 8 {
                        return Err(K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR);
                    }
                    out[..4].copy_from_slice(&self.output_device.id.to_ne_bytes());
                    out[4..8].copy_from_slice(&self.input_device.id.to_ne_bytes());
                    Ok(8)
                }
                K_AUDIO_HARDWARE_PROPERTY_TAP_LIST => Ok(0),
                K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE
                | K_AUDIO_HARDWARE_PROPERTY_DEFAULT_SYSTEM_OUTPUT_DEVICE => write_u32(
                    if self.has_default_devices { self.output_device.id } else { K_AUDIO_OBJECT_UNKNOWN },
                    out,
                ),
                K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE => {
                    write_u32(if self.has_default_devices { self.input_device.id } else { K_AUDIO_OBJECT_UNKNOWN }, out)
                }
                K_AUDIO_HARDWARE_PROPERTY_TRANSLATE_UID_TO_DEVICE => write_u32(K_AUDIO_OBJECT_UNKNOWN, out),
                K_AUDIO_HARDWARE_PROPERTY_IS_INITING_OR_EXITING | K_AUDIO_HARDWARE_PROPERTY_SERVICE_RESTARTED => {
                    write_u32(0, out)
                }
                K_AUDIO_HARDWARE_PROPERTY_USER_SESSION_IS_ACTIVE
                | K_AUDIO_HARDWARE_PROPERTY_SLEEPING_IS_ALLOWED
                | K_AUDIO_HARDWARE_PROPERTY_UNLOADING_IS_ALLOWED
                | K_AUDIO_HARDWARE_PROPERTY_ALLOW_MIXING_WITH_NON_MIXABLE
                | K_AUDIO_HARDWARE_PROPERTY_POWER_HINT => write_u32(1, out),
                K_AUDIO_HARDWARE_PROPERTY_RUN_LOOP => {
                    let sz = core::mem::size_of::<usize>();
                    if out.len() < sz {
                        return Err(K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR);
                    }
                    out[..sz].copy_from_slice(&self.run_loop.to_ne_bytes());
                    Ok(sz as u32)
                }
                _ => Err(K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR),
            };
        }

        if let Some(dev) = self.device(object_id) {
            return match addr.selector {
                K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE => write_f64(dev.sample_rate, out),
                K_AUDIO_DEVICE_PROPERTY_AVAILABLE_NOMINAL_SAMPLE_RATES => {
                    let mut written = 0usize;
                    for r in NOMINAL_SAMPLE_RATES {
                        if out.len() < written + 16 {
                            break;
                        }
                        write_range(r, &mut out[written..])?;
                        written += 16;
                    }
                    if written == 0 {
                        return Err(K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR);
                    }
                    Ok(written as u32)
                }
                K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE => write_u32(dev.buffer_frame_size, out),
                K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE_RANGE => write_range(
                    AudioValueRange { minimum: MIN_BUFFER_FRAME_SIZE as f64, maximum: MAX_BUFFER_FRAME_SIZE as f64 },
                    out,
                ),
                K_AUDIO_DEVICE_PROPERTY_LATENCY => {
                    if !dev.matches_scope(addr.scope) {
                        return Err(K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR);
                    }
                    write_u32(dev.latency_frames, out)
                }
                K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET => {
                    if !dev.matches_scope(addr.scope) {
                        return Err(K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR);
                    }
                    write_u32(dev.safety_offset, out)
                }
                K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_ALIVE => write_u32(1, out),
                K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING => write_u32(u32::from(dev.running), out),
                K_AUDIO_DEVICE_PROPERTY_TRANSPORT_TYPE => write_u32(K_AUDIO_DEVICE_TRANSPORT_TYPE_VIRTUAL, out),
                K_AUDIO_DEVICE_PROPERTY_STREAMS => {
                    if !dev.matches_scope(addr.scope) {
                        return Ok(0);
                    }
                    write_u32(dev.stream_id, out)
                }
                K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS => write_u32(dev.stream_id, out),
                K_AUDIO_DEVICE_PROPERTY_STREAM_FORMAT => {
                    if !dev.matches_scope(addr.scope) {
                        return Err(K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR);
                    }
                    write_asbd(&dev.stream_format(), out).map_err(|_| K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR)
                }
                K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION => {
                    if !dev.matches_scope(addr.scope) {
                        if out.len() < 4 {
                            return Err(K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR);
                        }
                        out[..4].copy_from_slice(&0u32.to_ne_bytes());
                        return Ok(4);
                    }
                    let ptr_sz = core::mem::size_of::<usize>();
                    let needed = 8 + 8 + ptr_sz;
                    if out.len() < needed {
                        return Err(K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR);
                    }
                    out[..needed].fill(0);
                    out[..4].copy_from_slice(&1u32.to_ne_bytes()); // mNumberBuffers = 1
                    out[8..12].copy_from_slice(&dev.channels.to_ne_bytes()); // mNumberChannels
                    let byte_size = dev.buffer_frame_size * dev.channels * 4;
                    out[12..16].copy_from_slice(&byte_size.to_ne_bytes()); // mDataByteSize
                    Ok(needed as u32)
                }
                _ => Err(K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR),
            };
        }

        if let Some(dev) = self.stream_device(object_id) {
            return match addr.selector {
                K_AUDIO_STREAM_PROPERTY_VIRTUAL_FORMAT | K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT => {
                    write_asbd(&dev.stream_format(), out).map_err(|_| K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR)
                }
                _ => Err(K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR),
            };
        }

        Err(K_AUDIO_HARDWARE_BAD_OBJECT_ERROR)
    }

    pub fn set_property_data(
        &mut self,
        object_id: AudioObjectID,
        addr: AudioObjectPropertyAddress,
        data: &[u8],
    ) -> OSStatus {
        let settable = match self.is_property_settable(object_id, addr) {
            Ok(s) => s,
            Err(e) => return e,
        };
        if !settable {
            return K_AUDIO_HARDWARE_ILLEGAL_OPERATION_ERROR;
        }
        if object_id == K_AUDIO_OBJECT_SYSTEM_OBJECT {
            if addr.selector == K_AUDIO_HARDWARE_PROPERTY_RUN_LOOP {
                let sz = core::mem::size_of::<usize>();
                if data.len() < sz {
                    return K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR;
                }
                let mut bytes = [0u8; core::mem::size_of::<usize>()];
                bytes.copy_from_slice(&data[..sz]);
                self.run_loop = usize::from_ne_bytes(bytes);
            }
            return K_AUDIO_HARDWARE_NO_ERROR;
        }
        if let Some(dev) = self.device_mut(object_id) {
            match addr.selector {
                K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE => {
                    if data.len() < 8 {
                        return K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR;
                    }
                    let rate =
                        f64::from_ne_bytes([data[0], data[1], data[2], data[3], data[4], data[5], data[6], data[7]]);
                    if !NOMINAL_SAMPLE_RATES.iter().any(|r| rate >= r.minimum && rate <= r.maximum) {
                        return K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR;
                    }
                    dev.sample_rate = rate;
                    return K_AUDIO_HARDWARE_NO_ERROR;
                }
                K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE => {
                    if data.len() < 4 {
                        return K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR;
                    }
                    let frames = u32::from_ne_bytes([data[0], data[1], data[2], data[3]]);
                    dev.buffer_frame_size = frames.clamp(MIN_BUFFER_FRAME_SIZE, MAX_BUFFER_FRAME_SIZE);
                    return K_AUDIO_HARDWARE_NO_ERROR;
                }
                _ => {}
            }
        }
        K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
    }

    pub fn create_io_proc(&mut self, device_id: AudioObjectID) -> Result<usize, OSStatus> {
        let Some(dev) = self.device_mut(device_id) else {
            return Err(K_AUDIO_HARDWARE_BAD_DEVICE_ERROR);
        };
        dev.io_proc_count = dev.io_proc_count.saturating_add(1);
        let id = self.next_io_proc_id;
        self.next_io_proc_id = self.next_io_proc_id.wrapping_add(1).max(1);
        Ok(id)
    }

    pub fn destroy_io_proc(&mut self, device_id: AudioObjectID) -> OSStatus {
        let Some(dev) = self.device_mut(device_id) else {
            return NO_ERR;
        };
        dev.io_proc_count = dev.io_proc_count.saturating_sub(1);
        if dev.io_proc_count == 0 {
            dev.running = false;
        }
        NO_ERR
    }

    pub fn start_device(&mut self, device_id: AudioObjectID) -> OSStatus {
        let Some(dev) = self.device_mut(device_id) else {
            return K_AUDIO_HARDWARE_BAD_DEVICE_ERROR;
        };
        dev.running = true;
        NO_ERR
    }

    pub fn stop_device(&mut self, device_id: AudioObjectID) -> OSStatus {
        let Some(dev) = self.device_mut(device_id) else {
            return NO_ERR;
        };
        dev.running = false;
        NO_ERR
    }

    pub fn add_listener(&mut self, entry: ListenerEntry) -> OSStatus {
        if !self.is_known_object(entry.object_id) {
            return K_AUDIO_HARDWARE_BAD_OBJECT_ERROR;
        }
        if !self.listeners.contains(&entry) {
            self.listeners.push(entry);
        }
        K_AUDIO_HARDWARE_NO_ERROR
    }

    pub fn remove_listener(&mut self, entry: ListenerEntry) -> OSStatus {
        if !self.is_known_object(entry.object_id) {
            return K_AUDIO_HARDWARE_BAD_OBJECT_ERROR;
        }
        self.listeners.retain(|e| e != &entry);
        K_AUDIO_HARDWARE_NO_ERROR
    }

    pub fn listener_count(&self) -> usize {
        self.listeners.len()
    }
}

// ----- AudioToolbox: PCM AudioConverter -----

/// Stateful linear-PCM `AudioConverter` instance.
#[derive(Debug)]
pub struct AudioConverterState {
    pub input: AudioStreamBasicDescription,
    pub output: AudioStreamBasicDescription,
    pub sample_rate_quality: u32,
    pub prime_method: u32,
    pub encode_bit_rate: u32,
    pub magic_cookie: Vec<u8>,
    pub channel_map: Vec<i32>,
}

impl AudioConverterState {
    pub fn new(input: AudioStreamBasicDescription, output: AudioStreamBasicDescription) -> Result<Self, OSStatus> {
        if input.format_id != K_AUDIO_FORMAT_LINEAR_PCM || output.format_id != K_AUDIO_FORMAT_LINEAR_PCM {
            return Err(K_AUDIO_CONVERTER_ERR_FORMAT_NOT_SUPPORTED);
        }
        if input.channels_per_frame == 0 || output.channels_per_frame == 0 {
            return Err(PARAM_ERR);
        }
        if input.sample_rate <= 0.0 || output.sample_rate <= 0.0 {
            return Err(PARAM_ERR);
        }
        Ok(Self {
            input,
            output,
            sample_rate_quality: 0x7f, // kAudioConverterQuality_Max
            prime_method: 2,           // kConverterPrimeMethod_None
            encode_bit_rate: 0,
            magic_cookie: Vec::new(),
            channel_map: Vec::new(),
        })
    }

    pub fn reset(&mut self) -> OSStatus {
        NO_ERR
    }

    pub fn property_info(&self, property_id: u32) -> Result<(u32, bool), OSStatus> {
        let asbd_sz = core::mem::size_of::<AudioStreamBasicDescription>() as u32;
        match property_id {
            K_AUDIO_CONVERTER_PROPERTY_CURRENT_INPUT_STREAM_DESCRIPTION
            | K_AUDIO_CONVERTER_PROPERTY_CURRENT_OUTPUT_STREAM_DESCRIPTION => Ok((asbd_sz, false)),
            K_AUDIO_CONVERTER_PROPERTY_SAMPLE_RATE_CONVERTER_QUALITY
            | K_AUDIO_CONVERTER_PROPERTY_PRIME_METHOD
            | K_AUDIO_CONVERTER_PROPERTY_ENCODE_BIT_RATE => Ok((4, true)),
            K_AUDIO_CONVERTER_PROPERTY_PRIME_INFO => {
                Ok((core::mem::size_of::<AudioConverterPrimeInfo>() as u32, false))
            }
            K_AUDIO_CONVERTER_PROPERTY_MAXIMUM_OUTPUT_PACKET_SIZE => Ok((4, false)),
            K_AUDIO_CONVERTER_PROPERTY_COMPRESSION_MAGIC_COOKIE
            | K_AUDIO_CONVERTER_PROPERTY_DECOMPRESSION_MAGIC_COOKIE => Ok((self.magic_cookie.len() as u32, true)),
            K_AUDIO_CONVERTER_PROPERTY_CHANNEL_MAP => Ok(((self.output.channels_per_frame as usize * 4) as u32, true)),
            _ => Err(K_AUDIO_CONVERTER_ERR_PROPERTY_NOT_SUPPORTED),
        }
    }

    pub fn get_property(&self, property_id: u32, out: &mut [u8]) -> Result<u32, OSStatus> {
        match property_id {
            K_AUDIO_CONVERTER_PROPERTY_CURRENT_INPUT_STREAM_DESCRIPTION => write_asbd(&self.input, out),
            K_AUDIO_CONVERTER_PROPERTY_CURRENT_OUTPUT_STREAM_DESCRIPTION => write_asbd(&self.output, out),
            K_AUDIO_CONVERTER_PROPERTY_SAMPLE_RATE_CONVERTER_QUALITY => write_u32_ne(self.sample_rate_quality, out),
            K_AUDIO_CONVERTER_PROPERTY_PRIME_METHOD => write_u32_ne(self.prime_method, out),
            K_AUDIO_CONVERTER_PROPERTY_ENCODE_BIT_RATE => write_u32_ne(self.encode_bit_rate, out),
            K_AUDIO_CONVERTER_PROPERTY_PRIME_INFO => {
                if out.len() < 8 {
                    return Err(K_AUDIO_CONVERTER_ERR_BAD_PROPERTY_SIZE_ERROR);
                }
                out[..8].fill(0);
                Ok(8)
            }
            K_AUDIO_CONVERTER_PROPERTY_MAXIMUM_OUTPUT_PACKET_SIZE => {
                write_u32_ne(self.output.bytes_per_packet.max(4), out)
            }
            K_AUDIO_CONVERTER_PROPERTY_COMPRESSION_MAGIC_COOKIE
            | K_AUDIO_CONVERTER_PROPERTY_DECOMPRESSION_MAGIC_COOKIE => {
                if out.len() < self.magic_cookie.len() {
                    return Err(K_AUDIO_CONVERTER_ERR_BAD_PROPERTY_SIZE_ERROR);
                }
                out[..self.magic_cookie.len()].copy_from_slice(&self.magic_cookie);
                Ok(self.magic_cookie.len() as u32)
            }
            K_AUDIO_CONVERTER_PROPERTY_CHANNEL_MAP => {
                let needed = self.channel_map.len() * 4;
                if out.len() < needed {
                    return Err(K_AUDIO_CONVERTER_ERR_BAD_PROPERTY_SIZE_ERROR);
                }
                for (i, &c) in self.channel_map.iter().enumerate() {
                    out[i * 4..(i + 1) * 4].copy_from_slice(&c.to_ne_bytes());
                }
                Ok(needed as u32)
            }
            _ => Err(K_AUDIO_CONVERTER_ERR_PROPERTY_NOT_SUPPORTED),
        }
    }

    pub fn set_property(&mut self, property_id: u32, data: &[u8]) -> OSStatus {
        match property_id {
            K_AUDIO_CONVERTER_PROPERTY_SAMPLE_RATE_CONVERTER_QUALITY => {
                if data.len() < 4 {
                    return K_AUDIO_CONVERTER_ERR_BAD_PROPERTY_SIZE_ERROR;
                }
                self.sample_rate_quality = u32::from_ne_bytes([data[0], data[1], data[2], data[3]]);
                NO_ERR
            }
            K_AUDIO_CONVERTER_PROPERTY_PRIME_METHOD => {
                if data.len() < 4 {
                    return K_AUDIO_CONVERTER_ERR_BAD_PROPERTY_SIZE_ERROR;
                }
                self.prime_method = u32::from_ne_bytes([data[0], data[1], data[2], data[3]]);
                NO_ERR
            }
            K_AUDIO_CONVERTER_PROPERTY_ENCODE_BIT_RATE => {
                if data.len() < 4 {
                    return K_AUDIO_CONVERTER_ERR_BAD_PROPERTY_SIZE_ERROR;
                }
                self.encode_bit_rate = u32::from_ne_bytes([data[0], data[1], data[2], data[3]]);
                NO_ERR
            }
            K_AUDIO_CONVERTER_PROPERTY_COMPRESSION_MAGIC_COOKIE
            | K_AUDIO_CONVERTER_PROPERTY_DECOMPRESSION_MAGIC_COOKIE => {
                self.magic_cookie = data.to_vec();
                NO_ERR
            }
            K_AUDIO_CONVERTER_PROPERTY_CHANNEL_MAP => {
                if !data.len().is_multiple_of(4) {
                    return K_AUDIO_CONVERTER_ERR_BAD_PROPERTY_SIZE_ERROR;
                }
                self.channel_map = data.chunks_exact(4).map(|c| i32::from_ne_bytes([c[0], c[1], c[2], c[3]])).collect();
                NO_ERR
            }
            _ => K_AUDIO_CONVERTER_ERR_PROPERTY_NOT_SUPPORTED,
        }
    }

    /// Converts interleaved PCM sample bytes from `input_bytes` into `output_bytes`,
    /// handling `Float32` ↔ `Int16` (and `Float64`, `Int32`, `Int8`/`UInt8`),
    /// endianness, channel map, stereo → mono downmix, and mono → stereo upmix.
    /// Returns `(frames_consumed, frames_written)`.
    pub fn convert_pcm(&self, input_bytes: &[u8], output_bytes: &mut [u8]) -> (usize, usize) {
        let in_bpf = self.input.bytes_per_frame as usize;
        let out_bpf = self.output.bytes_per_frame as usize;
        if in_bpf == 0 || out_bpf == 0 {
            return (0, 0);
        }
        let in_frames = input_bytes.len() / in_bpf;
        let out_frames = output_bytes.len() / out_bpf;
        let frames = in_frames.min(out_frames);
        if self.input == self.output && self.channel_map.is_empty() {
            let nbytes = frames * out_bpf;
            output_bytes[..nbytes].copy_from_slice(&input_bytes[..nbytes]);
            return (frames, frames);
        }
        let in_ch = self.input.channels_per_frame as usize;
        let out_ch = self.output.channels_per_frame as usize;
        let in_bps = (self.input.bits_per_channel / 8) as usize;
        let out_bps = (self.output.bits_per_channel / 8) as usize;
        let use_map = self.channel_map.len() == out_ch;

        for f in 0..frames {
            for ch in 0..out_ch {
                let sample = if use_map {
                    let mapped = self.channel_map[ch];
                    if mapped < 0 || (mapped as usize) >= in_ch {
                        0.0
                    } else {
                        let s_off = f * in_bpf + (mapped as usize) * in_bps;
                        read_sample_f32(&input_bytes[s_off..], &self.input)
                    }
                } else if out_ch == 1 && in_ch > 1 {
                    let mut sum = 0.0f32;
                    for sc in 0..in_ch {
                        let s_off = f * in_bpf + sc * in_bps;
                        sum += read_sample_f32(&input_bytes[s_off..], &self.input);
                    }
                    sum / (in_ch as f32)
                } else {
                    let src_ch = if in_ch == 1 { 0 } else { ch.min(in_ch.saturating_sub(1)) };
                    let s_off = f * in_bpf + src_ch * in_bps;
                    read_sample_f32(&input_bytes[s_off..], &self.input)
                };
                let d_off = f * out_bpf + ch * out_bps;
                write_sample_f32(sample, &mut output_bytes[d_off..], &self.output);
            }
        }
        (frames, frames)
    }
}

fn read_sample_f32(bytes: &[u8], fmt: &AudioStreamBasicDescription) -> f32 {
    let is_float = (fmt.format_flags & K_AUDIO_FORMAT_FLAG_IS_FLOAT) != 0;
    let is_signed = (fmt.format_flags & K_AUDIO_FORMAT_FLAG_IS_SIGNED_INTEGER) != 0;
    let is_be = (fmt.format_flags & K_AUDIO_FORMAT_FLAG_IS_BIG_ENDIAN) != 0;
    match (is_float, fmt.bits_per_channel) {
        (true, 32) if bytes.len() >= 4 => {
            let b = [bytes[0], bytes[1], bytes[2], bytes[3]];
            if is_be { f32::from_be_bytes(b) } else { f32::from_le_bytes(b) }
        }
        (true, 64) if bytes.len() >= 8 => {
            let b = [bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7]];
            (if is_be { f64::from_be_bytes(b) } else { f64::from_le_bytes(b) }) as f32
        }
        (false, 16) if is_signed && bytes.len() >= 2 => {
            let b = [bytes[0], bytes[1]];
            let v = if is_be { i16::from_be_bytes(b) } else { i16::from_le_bytes(b) };
            (v as f32 / 32768.0).clamp(-1.0, 1.0)
        }
        (false, 32) if is_signed && bytes.len() >= 4 => {
            let b = [bytes[0], bytes[1], bytes[2], bytes[3]];
            let v = if is_be { i32::from_be_bytes(b) } else { i32::from_le_bytes(b) };
            (v as f32 / 2_147_483_648.0).clamp(-1.0, 1.0)
        }
        (false, 8) if !bytes.is_empty() => {
            if is_signed {
                (bytes[0] as i8) as f32 / 128.0
            } else {
                (bytes[0] as f32 - 128.0) / 128.0
            }
        }
        _ => 0.0,
    }
}

fn write_sample_f32(sample: f32, out: &mut [u8], fmt: &AudioStreamBasicDescription) {
    let clamped = sample.clamp(-1.0, 1.0);
    let is_float = (fmt.format_flags & K_AUDIO_FORMAT_FLAG_IS_FLOAT) != 0;
    let is_signed = (fmt.format_flags & K_AUDIO_FORMAT_FLAG_IS_SIGNED_INTEGER) != 0;
    let is_be = (fmt.format_flags & K_AUDIO_FORMAT_FLAG_IS_BIG_ENDIAN) != 0;
    match (is_float, fmt.bits_per_channel) {
        (true, 32) if out.len() >= 4 => {
            out[..4].copy_from_slice(&if is_be { sample.to_be_bytes() } else { sample.to_le_bytes() });
        }
        (true, 64) if out.len() >= 8 => {
            let d = sample as f64;
            out[..8].copy_from_slice(&if is_be { d.to_be_bytes() } else { d.to_le_bytes() });
        }
        (false, 16) if is_signed && out.len() >= 2 => {
            let v = (clamped * 32767.0) as i16;
            out[..2].copy_from_slice(&if is_be { v.to_be_bytes() } else { v.to_le_bytes() });
        }
        (false, 32) if is_signed && out.len() >= 4 => {
            let v = (clamped * 2_147_483_647.0) as i32;
            out[..4].copy_from_slice(&if is_be { v.to_be_bytes() } else { v.to_le_bytes() });
        }
        (false, 8) if !out.is_empty() => {
            out[0] = if is_signed { (clamped * 127.0) as i8 as u8 } else { (clamped * 127.0 + 128.0) as u8 };
        }
        _ => {}
    }
}

fn write_u32_ne(v: u32, out: &mut [u8]) -> Result<u32, OSStatus> {
    if out.len() < 4 {
        return Err(K_AUDIO_CONVERTER_ERR_BAD_PROPERTY_SIZE_ERROR);
    }
    out[..4].copy_from_slice(&v.to_ne_bytes());
    Ok(4)
}

fn write_asbd(asbd: &AudioStreamBasicDescription, out: &mut [u8]) -> Result<u32, OSStatus> {
    let sz = core::mem::size_of::<AudioStreamBasicDescription>();
    if out.len() < sz {
        return Err(K_AUDIO_CONVERTER_ERR_BAD_PROPERTY_SIZE_ERROR);
    }
    out[..8].copy_from_slice(&asbd.sample_rate.to_ne_bytes());
    out[8..12].copy_from_slice(&asbd.format_id.to_ne_bytes());
    out[12..16].copy_from_slice(&asbd.format_flags.to_ne_bytes());
    out[16..20].copy_from_slice(&asbd.bytes_per_packet.to_ne_bytes());
    out[20..24].copy_from_slice(&asbd.frames_per_packet.to_ne_bytes());
    out[24..28].copy_from_slice(&asbd.bytes_per_frame.to_ne_bytes());
    out[28..32].copy_from_slice(&asbd.channels_per_frame.to_ne_bytes());
    out[32..36].copy_from_slice(&asbd.bits_per_channel.to_ne_bytes());
    out[36..40].copy_from_slice(&asbd.reserved.to_ne_bytes());
    Ok(sz as u32)
}

fn read_asbd(bytes: &[u8]) -> Option<AudioStreamBasicDescription> {
    if bytes.len() < core::mem::size_of::<AudioStreamBasicDescription>() {
        return None;
    }
    Some(AudioStreamBasicDescription {
        sample_rate: f64::from_ne_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]),
        format_id: u32::from_ne_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
        format_flags: u32::from_ne_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
        bytes_per_packet: u32::from_ne_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]),
        frames_per_packet: u32::from_ne_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]),
        bytes_per_frame: u32::from_ne_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]),
        channels_per_frame: u32::from_ne_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]),
        bits_per_channel: u32::from_ne_bytes([bytes[32], bytes[33], bytes[34], bytes[35]]),
        reserved: u32::from_ne_bytes([bytes[36], bytes[37], bytes[38], bytes[39]]),
    })
}

// ----- AudioToolbox: AudioQueue playback state -----

/// Output `AudioQueue` state converting enqueued PCM buffers into a canonical
/// stereo `f32` ring buffer.
#[derive(Debug)]
pub struct AudioQueueState {
    pub format: AudioStreamBasicDescription,
    pub running: bool,
    pub paused: bool,
    pub flushed: bool,
    pub ring_buffer: PcmRingBuffer,
    converter: AudioConverterState,
    enqueued_count: u64,
    next_buf_id: usize,
    buffers: BTreeMap<usize, usize>,
    pending_order: VecDeque<usize>,
}

impl AudioQueueState {
    pub fn new(format: AudioStreamBasicDescription) -> Result<Self, OSStatus> {
        let out_fmt = AudioStreamBasicDescription::pcm_f32_interleaved(format.sample_rate, DEFAULT_CHANNELS);
        let converter = AudioConverterState::new(format, out_fmt)?;
        Ok(Self {
            format,
            running: false,
            paused: false,
            flushed: false,
            ring_buffer: PcmRingBuffer::new(8192, DEFAULT_CHANNELS, format.sample_rate),
            converter,
            enqueued_count: 0,
            next_buf_id: 1,
            buffers: BTreeMap::new(),
            pending_order: VecDeque::new(),
        })
    }

    pub fn start(&mut self) -> OSStatus {
        self.running = true;
        self.paused = false;
        self.flushed = false;
        NO_ERR
    }

    pub fn stop(&mut self, immediate: bool) -> OSStatus {
        self.running = false;
        self.paused = false;
        if immediate {
            self.ring_buffer.clear();
            self.pending_order.clear();
        }
        NO_ERR
    }

    pub fn pause(&mut self) -> OSStatus {
        if self.running {
            self.paused = true;
        }
        NO_ERR
    }

    pub fn flush(&mut self) -> OSStatus {
        self.flushed = true;
        NO_ERR
    }

    pub fn reset(&mut self) -> OSStatus {
        self.ring_buffer.clear();
        self.pending_order.clear();
        self.paused = false;
        self.flushed = false;
        NO_ERR
    }

    pub fn allocate_buffer(&mut self, capacity: usize) -> usize {
        let id = self.next_buf_id;
        self.next_buf_id = self.next_buf_id.wrapping_add(1).max(1);
        self.buffers.insert(id, capacity);
        id
    }

    pub fn free_buffer(&mut self, id: usize) -> OSStatus {
        if self.buffers.remove(&id).is_none() {
            return K_AUDIO_QUEUE_ERR_INVALID_BUFFER;
        }
        self.pending_order.retain(|&b| b != id);
        NO_ERR
    }

    /// Converts `bytes` from the queue's source PCM format into stereo `f32`
    /// and pushes frames into `ring_buffer`. Returns frames written.
    pub fn enqueue_bytes(&mut self, buf_id: usize, bytes: &[u8]) -> Result<usize, OSStatus> {
        if buf_id != 0 && !self.buffers.contains_key(&buf_id) {
            return Err(K_AUDIO_QUEUE_ERR_INVALID_BUFFER);
        }
        let in_bpf = self.format.bytes_per_frame as usize;
        if in_bpf == 0 {
            return Err(PARAM_ERR);
        }
        let frames = bytes.len() / in_bpf;
        if frames == 0 {
            return Ok(0);
        }
        let out_bytes_len = frames * (DEFAULT_CHANNELS as usize) * 4;
        let mut tmp_bytes = vec![0u8; out_bytes_len];
        let (_consumed, written_frames) = self.converter.convert_pcm(bytes, &mut tmp_bytes);
        let mut samples = Vec::with_capacity(written_frames * DEFAULT_CHANNELS as usize);
        for chunk in tmp_bytes[..written_frames * DEFAULT_CHANNELS as usize * 4].chunks_exact(4) {
            samples.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        let pushed = self.ring_buffer.write_f32(&samples);
        self.enqueued_count = self.enqueued_count.saturating_add(1);
        if buf_id != 0 {
            self.pending_order.push_back(buf_id);
        }
        Ok(pushed)
    }

    pub fn enqueued_buffer_count(&self) -> u64 {
        self.enqueued_count
    }
}

// ----- AudioToolbox: AudioFile state -----

#[derive(Debug)]
pub struct AudioFileState {
    pub file_type: u32,
    pub format: AudioStreamBasicDescription,
    pub properties: BTreeMap<u32, Vec<u8>>,
    pub packets_written: u64,
    pub bytes_written: u64,
}

impl AudioFileState {
    pub fn new(file_type: u32, format: AudioStreamBasicDescription) -> Self {
        Self { file_type, format, properties: BTreeMap::new(), packets_written: 0, bytes_written: 0 }
    }

    pub fn set_property(&mut self, id: u32, data: &[u8]) -> OSStatus {
        self.properties.insert(id, data.to_vec());
        NO_ERR
    }

    pub fn record_write(&mut self, packets: u32, bytes: usize) {
        self.packets_written = self.packets_written.saturating_add(packets as u64);
        self.bytes_written = self.bytes_written.saturating_add(bytes as u64);
    }
}

// ----- AudioUnit state -----

#[derive(Debug)]
pub struct AudioUnitState {
    pub desc: AudioComponentDescription,
    pub initialized: bool,
    pub running: bool,
    pub max_frames_per_slice: u32,
    pub sample_rate: f64,
    pub current_device: AudioObjectID,
    pub render_callback: Option<AuRenderCallback>,
    pub input_callback: Option<AuRenderCallback>,
    pub ring_buffer: PcmRingBuffer,
    pub stream_formats: BTreeMap<(u32, u32), AudioStreamBasicDescription>,
    pub raw_props: BTreeMap<(u32, u32, u32), Vec<u8>>,
}

impl AudioUnitState {
    pub fn new(desc: AudioComponentDescription) -> Self {
        Self {
            desc,
            initialized: false,
            running: false,
            max_frames_per_slice: 1156,
            sample_rate: DEFAULT_SAMPLE_RATE,
            current_device: K_POLY_DEFAULT_OUTPUT_DEVICE_ID,
            render_callback: None,
            input_callback: None,
            ring_buffer: PcmRingBuffer::new(4096, DEFAULT_CHANNELS, DEFAULT_SAMPLE_RATE),
            stream_formats: BTreeMap::new(),
            raw_props: BTreeMap::new(),
        }
    }

    pub fn initialize(&mut self) -> OSStatus {
        self.initialized = true;
        NO_ERR
    }

    pub fn uninitialize(&mut self) -> OSStatus {
        self.running = false;
        self.initialized = false;
        NO_ERR
    }

    pub fn start(&mut self) -> OSStatus {
        if !self.initialized {
            return K_AUDIO_UNIT_ERR_UNINITIALIZED;
        }
        self.running = true;
        NO_ERR
    }

    pub fn stop(&mut self) -> OSStatus {
        self.running = false;
        NO_ERR
    }

    pub fn reset(&mut self) -> OSStatus {
        self.ring_buffer.clear();
        NO_ERR
    }

    pub fn push_render_frames_f32(&mut self, samples: &[f32]) -> usize {
        self.ring_buffer.write_f32(samples)
    }

    /// Pulls interleaved `f32` PCM bytes from the unit's ring buffer into `out_bytes`,
    /// zero-filling any shortfall on underrun.
    pub fn pull_render_bytes_f32(&mut self, out_bytes: &mut [u8]) -> usize {
        let ch = self.ring_buffer.channels() as usize;
        let frames = out_bytes.len() / (ch * 4);
        let mut samples = vec![0.0f32; frames * ch];
        let pulled = self.ring_buffer.read_f32_zero_pad(&mut samples);
        for (i, &s) in samples.iter().enumerate() {
            out_bytes[i * 4..(i + 1) * 4].copy_from_slice(&s.to_ne_bytes());
        }
        pulled
    }

    pub fn set_property(&mut self, id: u32, scope: u32, element: u32, data: &[u8]) -> OSStatus {
        match id {
            K_AUDIO_UNIT_PROPERTY_MAXIMUM_FRAMES_PER_SLICE if data.len() >= 4 => {
                self.max_frames_per_slice = u32::from_ne_bytes([data[0], data[1], data[2], data[3]]);
            }
            K_AUDIO_UNIT_PROPERTY_SAMPLE_RATE if data.len() >= 8 => {
                self.sample_rate =
                    f64::from_ne_bytes([data[0], data[1], data[2], data[3], data[4], data[5], data[6], data[7]]);
            }
            K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE if data.len() >= 4 => {
                self.current_device = u32::from_ne_bytes([data[0], data[1], data[2], data[3]]);
            }
            K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT => {
                if let Some(asbd) = read_asbd(data) {
                    self.stream_formats.insert((scope, element), asbd);
                    if asbd.sample_rate > 0.0 {
                        self.sample_rate = asbd.sample_rate;
                    }
                }
            }
            K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK => {
                let sz = core::mem::size_of::<usize>();
                if data.len() >= sz * 2 {
                    let mut p = [0u8; core::mem::size_of::<usize>()];
                    let mut r = [0u8; core::mem::size_of::<usize>()];
                    p.copy_from_slice(&data[..sz]);
                    r.copy_from_slice(&data[sz..sz * 2]);
                    let proc_addr = usize::from_ne_bytes(p);
                    let ref_con = usize::from_ne_bytes(r);
                    self.render_callback = if proc_addr == 0 {
                        None
                    } else {
                        Some(AuRenderCallback { input_proc: proc_addr, input_proc_ref_con: ref_con })
                    };
                }
            }
            K_AUDIO_OUTPUT_UNIT_PROPERTY_SET_INPUT_CALLBACK => {
                let sz = core::mem::size_of::<usize>();
                if data.len() >= sz * 2 {
                    let mut p = [0u8; core::mem::size_of::<usize>()];
                    let mut r = [0u8; core::mem::size_of::<usize>()];
                    p.copy_from_slice(&data[..sz]);
                    r.copy_from_slice(&data[sz..sz * 2]);
                    let proc_addr = usize::from_ne_bytes(p);
                    let ref_con = usize::from_ne_bytes(r);
                    self.input_callback = if proc_addr == 0 {
                        None
                    } else {
                        Some(AuRenderCallback { input_proc: proc_addr, input_proc_ref_con: ref_con })
                    };
                }
            }
            _ => {}
        }
        self.raw_props.insert((id, scope, element), data.to_vec());
        NO_ERR
    }

    pub fn get_property_info(&self, id: u32, scope: u32, element: u32) -> Result<(u32, bool), OSStatus> {
        if let Some(buf) = self.raw_props.get(&(id, scope, element)) {
            return Ok((buf.len() as u32, true));
        }
        match id {
            K_AUDIO_UNIT_PROPERTY_MAXIMUM_FRAMES_PER_SLICE
            | K_AUDIO_UNIT_PROPERTY_ELEMENT_COUNT
            | K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE
            | K_AUDIO_OUTPUT_UNIT_PROPERTY_ENABLE_IO
            | K_AUDIO_UNIT_PROPERTY_SHOULD_ALLOCATE_BUFFER => Ok((4, true)),
            K_AUDIO_UNIT_PROPERTY_SAMPLE_RATE => Ok((8, true)),
            K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT => {
                Ok((core::mem::size_of::<AudioStreamBasicDescription>() as u32, true))
            }
            K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK | K_AUDIO_OUTPUT_UNIT_PROPERTY_SET_INPUT_CALLBACK => {
                Ok((core::mem::size_of::<AuRenderCallback>() as u32, true))
            }
            _ => Err(K_AUDIO_UNIT_ERR_INVALID_PROPERTY),
        }
    }

    pub fn get_property(&self, id: u32, scope: u32, element: u32, out: &mut [u8]) -> Result<u32, OSStatus> {
        if let Some(buf) = self.raw_props.get(&(id, scope, element)) {
            if out.len() < buf.len() {
                return Err(PARAM_ERR);
            }
            out[..buf.len()].copy_from_slice(buf);
            return Ok(buf.len() as u32);
        }
        match id {
            K_AUDIO_UNIT_PROPERTY_MAXIMUM_FRAMES_PER_SLICE => write_u32_ne(self.max_frames_per_slice, out),
            K_AUDIO_UNIT_PROPERTY_ELEMENT_COUNT => write_u32_ne(2, out),
            K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE => write_u32_ne(self.current_device, out),
            K_AUDIO_UNIT_PROPERTY_SAMPLE_RATE => {
                if out.len() < 8 {
                    return Err(PARAM_ERR);
                }
                out[..8].copy_from_slice(&self.sample_rate.to_ne_bytes());
                Ok(8)
            }
            K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT => {
                let fmt = self.stream_formats.get(&(scope, element)).copied().unwrap_or_else(|| {
                    AudioStreamBasicDescription::pcm_f32_interleaved(self.sample_rate, DEFAULT_CHANNELS)
                });
                write_asbd(&fmt, out)
            }
            _ => Err(K_AUDIO_UNIT_ERR_INVALID_PROPERTY),
        }
    }
}

/// Fill `AudioFormatGetPropertyInfo` results for supported format property IDs.
pub fn audio_format_property_info(property_id: u32, specifier_len: usize) -> Result<u32, OSStatus> {
    let asbd_sz = core::mem::size_of::<AudioStreamBasicDescription>() as u32;
    match property_id {
        K_AUDIO_FORMAT_PROPERTY_FORMAT_INFO => {
            if specifier_len < asbd_sz as usize {
                Err(K_AUDIO_FORMAT_BAD_PROPERTY_SIZE_ERROR)
            } else {
                Ok(asbd_sz)
            }
        }
        K_AUDIO_FORMAT_PROPERTY_FORMAT_IS_EXTERNALLY_FRAMED => Ok(4),
        _ => Err(K_AUDIO_FORMAT_UNSUPPORTED_PROPERTY_ERROR),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm_f32(rate: f64, ch: u32) -> AudioStreamBasicDescription {
        AudioStreamBasicDescription::pcm_f32_interleaved(rate, ch)
    }

    fn pcm_i16(rate: f64, ch: u32) -> AudioStreamBasicDescription {
        AudioStreamBasicDescription::pcm_i16_interleaved(rate, ch)
    }

    #[test]
    fn hal_reports_zero_devices_in_empty_mode() {
        let mut hal = AudioHardwareState::new_empty();
        let devices = AudioObjectPropertyAddress {
            selector: K_AUDIO_HARDWARE_PROPERTY_DEVICES,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        assert!(hal.has_property(K_AUDIO_OBJECT_SYSTEM_OBJECT, devices));
        assert_eq!(hal.is_property_settable(K_AUDIO_OBJECT_SYSTEM_OBJECT, devices), Ok(false));
        assert_eq!(hal.property_data_size(K_AUDIO_OBJECT_SYSTEM_OBJECT, devices), Ok(0));
        assert_eq!(hal.get_property_data(K_AUDIO_OBJECT_SYSTEM_OBJECT, devices, &mut []), Ok(0));

        let def_out = AudioObjectPropertyAddress {
            selector: K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut buf = [0xffu8; 4];
        assert_eq!(hal.get_property_data(K_AUDIO_OBJECT_SYSTEM_OBJECT, def_out, &mut buf), Ok(4));
        assert_eq!(u32::from_ne_bytes(buf), K_AUDIO_OBJECT_UNKNOWN);

        let entry = ListenerEntry {
            object_id: K_AUDIO_OBJECT_SYSTEM_OBJECT,
            address: devices,
            proc_addr: 0x1234,
            client_data: 0x5678,
        };
        assert_eq!(hal.add_listener(entry), K_AUDIO_HARDWARE_NO_ERROR);
        assert_eq!(hal.listener_count(), 1);
        assert_eq!(hal.remove_listener(entry), K_AUDIO_HARDWARE_NO_ERROR);
        assert_eq!(hal.listener_count(), 0);
    }

    #[test]
    fn hal_enumerates_default_output_and_input_devices() {
        let mut hal = AudioHardwareState::new();
        let addr = |selector, scope| AudioObjectPropertyAddress {
            selector,
            scope,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };

        let devices_addr = addr(K_AUDIO_HARDWARE_PROPERTY_DEVICES, K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL);
        assert_eq!(hal.property_data_size(K_AUDIO_OBJECT_SYSTEM_OBJECT, devices_addr), Ok(8));
        let mut dev_bytes = [0u8; 8];
        assert_eq!(hal.get_property_data(K_AUDIO_OBJECT_SYSTEM_OBJECT, devices_addr, &mut dev_bytes), Ok(8));
        let out_id = u32::from_ne_bytes(dev_bytes[..4].try_into().unwrap());
        let in_id = u32::from_ne_bytes(dev_bytes[4..8].try_into().unwrap());
        assert_eq!(out_id, K_POLY_DEFAULT_OUTPUT_DEVICE_ID);
        assert_eq!(in_id, K_POLY_DEFAULT_INPUT_DEVICE_ID);

        let mut u32_buf = [0u8; 4];
        assert_eq!(
            hal.get_property_data(
                K_AUDIO_OBJECT_SYSTEM_OBJECT,
                addr(K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE, K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL),
                &mut u32_buf
            ),
            Ok(4)
        );
        assert_eq!(u32::from_ne_bytes(u32_buf), K_POLY_DEFAULT_OUTPUT_DEVICE_ID);

        assert_eq!(
            hal.get_property_data(
                K_AUDIO_OBJECT_SYSTEM_OBJECT,
                addr(K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE, K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL),
                &mut u32_buf
            ),
            Ok(4)
        );
        assert_eq!(u32::from_ne_bytes(u32_buf), K_POLY_DEFAULT_INPUT_DEVICE_ID);

        let mut f64_buf = [0u8; 8];
        let sr_addr = addr(K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE, K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT);
        assert_eq!(hal.get_property_data(out_id, sr_addr, &mut f64_buf), Ok(8));
        assert_eq!(f64::from_ne_bytes(f64_buf), 48_000.0);
        assert_eq!(hal.set_property_data(out_id, sr_addr, &96_000.0f64.to_ne_bytes()), NO_ERR);
        assert_eq!(hal.get_property_data(out_id, sr_addr, &mut f64_buf), Ok(8));
        assert_eq!(f64::from_ne_bytes(f64_buf), 96_000.0);
        assert_eq!(
            hal.set_property_data(out_id, sr_addr, &12_345.0f64.to_ne_bytes()),
            K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR
        );

        let mut ranges = [0u8; 48];
        let avail_addr =
            addr(K_AUDIO_DEVICE_PROPERTY_AVAILABLE_NOMINAL_SAMPLE_RATES, K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL);
        assert_eq!(hal.property_data_size(out_id, avail_addr), Ok(48));
        assert_eq!(hal.get_property_data(out_id, avail_addr, &mut ranges), Ok(48));

        let mut asbd_buf = [0u8; 40];
        let fmt_addr = addr(K_AUDIO_DEVICE_PROPERTY_STREAM_FORMAT, K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT);
        assert_eq!(hal.get_property_data(out_id, fmt_addr, &mut asbd_buf), Ok(40));
        let asbd = read_asbd(&asbd_buf).unwrap();
        assert_eq!(asbd.sample_rate, 96_000.0);
        assert_eq!(asbd.channels_per_frame, 2);
        assert_eq!(asbd.bits_per_channel, 32);
        assert_eq!(asbd.format_id, K_AUDIO_FORMAT_LINEAR_PCM);

        let bfs_addr = addr(K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE, K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL);
        assert_eq!(hal.get_property_data(out_id, bfs_addr, &mut u32_buf), Ok(4));
        assert_eq!(u32::from_ne_bytes(u32_buf), 512);
        assert_eq!(hal.set_property_data(out_id, bfs_addr, &256u32.to_ne_bytes()), NO_ERR);
        assert_eq!(hal.get_property_data(out_id, bfs_addr, &mut u32_buf), Ok(4));
        assert_eq!(u32::from_ne_bytes(u32_buf), 256);

        let lat_addr = addr(K_AUDIO_DEVICE_PROPERTY_LATENCY, K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT);
        assert_eq!(hal.get_property_data(out_id, lat_addr, &mut u32_buf), Ok(4));
        assert_eq!(u32::from_ne_bytes(u32_buf), DEFAULT_LATENCY_FRAMES);

        let _proc = hal.create_io_proc(out_id).unwrap();
        assert_eq!(hal.start_device(out_id), NO_ERR);
        let run_addr = addr(K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING, K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL);
        assert_eq!(hal.get_property_data(out_id, run_addr, &mut u32_buf), Ok(4));
        assert_eq!(u32::from_ne_bytes(u32_buf), 1);
        assert_eq!(hal.destroy_io_proc(out_id), NO_ERR);
        assert_eq!(hal.get_property_data(out_id, run_addr, &mut u32_buf), Ok(4));
        assert_eq!(u32::from_ne_bytes(u32_buf), 0);
    }

    #[test]
    fn converter_f32_to_i16_and_i16_to_f32_and_channel_mixing() {
        let inp = pcm_f32(48_000.0, 2);
        let out = pcm_i16(48_000.0, 2);
        let mut conv = AudioConverterState::new(inp, out).unwrap();
        let src_samples = [0.0f32, 0.5f32, -0.5f32, 1.0f32];
        let mut src_bytes = [0u8; 16];
        for (i, s) in src_samples.iter().enumerate() {
            src_bytes[i * 4..(i + 1) * 4].copy_from_slice(&s.to_le_bytes());
        }
        let mut dst_bytes = [0u8; 8];
        let (consumed, written) = conv.convert_pcm(&src_bytes, &mut dst_bytes);
        assert_eq!((consumed, written), (2, 2));
        let s0 = i16::from_le_bytes([dst_bytes[0], dst_bytes[1]]);
        let s1 = i16::from_le_bytes([dst_bytes[2], dst_bytes[3]]);
        let s2 = i16::from_le_bytes([dst_bytes[4], dst_bytes[5]]);
        let s3 = i16::from_le_bytes([dst_bytes[6], dst_bytes[7]]);
        assert_eq!(s0, 0);
        assert!((s1 - 16383).abs() <= 1);
        assert!((s2 + 16383).abs() <= 1);
        assert_eq!(s3, 32767);

        // Int16 -> Float32 stereo -> mono average
        let down = AudioConverterState::new(pcm_i16(48_000.0, 2), pcm_f32(48_000.0, 1)).unwrap();
        let stereo_i16 = [16384i16, -16384i16, 16384i16, 16384i16];
        let mut in_raw = [0u8; 8];
        for (i, s) in stereo_i16.iter().enumerate() {
            in_raw[i * 2..(i + 1) * 2].copy_from_slice(&s.to_le_bytes());
        }
        let mut mono_out = [0u8; 8];
        assert_eq!(down.convert_pcm(&in_raw, &mut mono_out), (2, 2));
        let m0 = f32::from_le_bytes(mono_out[0..4].try_into().unwrap());
        let m1 = f32::from_le_bytes(mono_out[4..8].try_into().unwrap());
        assert!(m0.abs() < 0.001);
        assert!((m1 - 0.5).abs() < 0.001);

        // Mono -> stereo upmix
        let up = AudioConverterState::new(pcm_f32(48_000.0, 1), pcm_i16(48_000.0, 2)).unwrap();
        let mut st_out = [0u8; 8];
        assert_eq!(up.convert_pcm(&mono_out, &mut st_out), (2, 2));
        let l1 = i16::from_le_bytes([st_out[4], st_out[5]]);
        let r1 = i16::from_le_bytes([st_out[6], st_out[7]]);
        assert_eq!(l1, r1);
        assert!((l1 - 16383).abs() <= 16);

        let mut q = [0u8; 4];
        assert_eq!(
            conv.set_property(K_AUDIO_CONVERTER_PROPERTY_SAMPLE_RATE_CONVERTER_QUALITY, &64u32.to_ne_bytes()),
            NO_ERR
        );
        assert_eq!(conv.get_property(K_AUDIO_CONVERTER_PROPERTY_SAMPLE_RATE_CONVERTER_QUALITY, &mut q), Ok(4));
        assert_eq!(u32::from_ne_bytes(q), 64);
    }

    #[test]
    fn audio_queue_converts_and_feeds_ring_buffer() {
        let mut q = AudioQueueState::new(pcm_i16(48_000.0, 1)).unwrap();
        let buf_id = q.allocate_buffer(8);
        assert_eq!(q.start(), NO_ERR);
        let mono_i16 = [16384i16, 0i16];
        let mut bytes = [0u8; 4];
        bytes[..2].copy_from_slice(&mono_i16[0].to_le_bytes());
        bytes[2..4].copy_from_slice(&mono_i16[1].to_le_bytes());
        assert_eq!(q.enqueue_bytes(buf_id, &bytes), Ok(2));
        assert_eq!(q.ring_buffer.available_read_frames(), 2);
        let mut out = [0.0f32; 6];
        assert_eq!(q.ring_buffer.read_f32_zero_pad(&mut out), 2);
        assert!((out[0] - 0.5).abs() < 0.001);
        assert!((out[1] - 0.5).abs() < 0.001);
        assert_eq!(out[2], 0.0);
        assert_eq!(out[4], 0.0);
        assert_eq!(q.ring_buffer.underruns(), 1);
        assert_eq!(q.free_buffer(buf_id), NO_ERR);
        assert_eq!(q.free_buffer(buf_id), K_AUDIO_QUEUE_ERR_INVALID_BUFFER);
        assert_eq!(q.stop(true), NO_ERR);
    }

    #[test]
    fn audio_unit_lifecycle_and_ring_buffer_render() {
        let mut au = AudioUnitState::new(AudioComponentDescription::default());
        assert_eq!(au.start(), K_AUDIO_UNIT_ERR_UNINITIALIZED);
        assert_eq!(au.initialize(), NO_ERR);
        assert_eq!(au.start(), NO_ERR);
        assert!(au.running);
        assert_eq!(
            au.set_property(K_AUDIO_UNIT_PROPERTY_MAXIMUM_FRAMES_PER_SLICE, 0, 0, &512u32.to_ne_bytes()),
            NO_ERR
        );
        let mut buf = [0u8; 4];
        assert_eq!(au.get_property(K_AUDIO_UNIT_PROPERTY_MAXIMUM_FRAMES_PER_SLICE, 0, 0, &mut buf), Ok(4));
        assert_eq!(u32::from_ne_bytes(buf), 512);

        let cb = AuRenderCallback { input_proc: 0xdead_beef, input_proc_ref_con: 0x1234 };
        let mut cb_bytes = [0u8; core::mem::size_of::<usize>() * 2];
        let sz = core::mem::size_of::<usize>();
        cb_bytes[..sz].copy_from_slice(&cb.input_proc.to_ne_bytes());
        cb_bytes[sz..].copy_from_slice(&cb.input_proc_ref_con.to_ne_bytes());
        assert_eq!(au.set_property(K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK, 0, 0, &cb_bytes), NO_ERR);
        assert_eq!(au.render_callback, Some(cb));

        assert_eq!(au.push_render_frames_f32(&[0.25, -0.25, 0.5, -0.5]), 2);
        let mut render_bytes = [0u8; 24];
        assert_eq!(au.pull_render_bytes_f32(&mut render_bytes), 2);
        assert_eq!(f32::from_ne_bytes(render_bytes[0..4].try_into().unwrap()), 0.25);
        assert_eq!(f32::from_ne_bytes(render_bytes[12..16].try_into().unwrap()), -0.5);
        assert_eq!(f32::from_ne_bytes(render_bytes[16..20].try_into().unwrap()), 0.0);

        assert_eq!(au.stop(), NO_ERR);
        assert_eq!(au.uninitialize(), NO_ERR);
        assert!(!au.initialized);
    }

    #[test]
    fn converter_rejects_compressed_codec() {
        let mut bad = pcm_f32(48_000.0, 2);
        bad.format_id = fourcc(b"aac ");
        assert_eq!(
            AudioConverterState::new(bad, pcm_f32(48_000.0, 2)).unwrap_err(),
            K_AUDIO_CONVERTER_ERR_FORMAT_NOT_SUPPORTED
        );
    }
}
