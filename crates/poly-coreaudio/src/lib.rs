//! Clean-room CoreAudio, AudioToolbox, and AudioUnit state machines and data
//! types backing Poly's `CoreAudio.framework`, `AudioToolbox.framework`, and
//! `AudioUnit.framework`.
//!
//! References: public Apple CoreAudio / AudioToolbox / AudioUnit SDK docs
//! (`CoreAudioTypes.h`, `AudioHardware.h`, `AudioConverter.h`, `AudioFile.h`,
//! `AudioFormat.h`, `AudioComponent.h`, `AudioUnitProperties.h`).

#![no_std]

extern crate alloc;

use alloc::collections::BTreeMap;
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

/// `AudioObjectPropertyAddress` (AudioObject.h).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AudioObjectPropertyAddress {
    pub selector: AudioObjectPropertySelector,
    pub scope: AudioObjectPropertyScope,
    pub element: AudioObjectPropertyElement,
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

// ----- CoreAudio HAL zero-device system object -----

/// Listener registration key for `AudioObjectAddPropertyListener{,Block}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ListenerEntry {
    pub object_id: AudioObjectID,
    pub address: AudioObjectPropertyAddress,
    pub proc_addr: usize,
    pub client_data: usize,
}

/// Pure-Rust CoreAudio HAL state representing a system with 0 hardware audio devices.
#[derive(Debug, Default)]
pub struct AudioHardwareState {
    listeners: Vec<ListenerEntry>,
    run_loop: usize,
}

impl AudioHardwareState {
    pub const fn new() -> Self {
        Self { listeners: Vec::new(), run_loop: 0 }
    }

    pub fn has_property(&self, object_id: AudioObjectID, addr: AudioObjectPropertyAddress) -> bool {
        if object_id != K_AUDIO_OBJECT_SYSTEM_OBJECT {
            return false;
        }
        matches!(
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
        )
    }

    pub fn is_property_settable(
        &self,
        object_id: AudioObjectID,
        addr: AudioObjectPropertyAddress,
    ) -> Result<bool, OSStatus> {
        if object_id != K_AUDIO_OBJECT_SYSTEM_OBJECT {
            return Err(K_AUDIO_HARDWARE_BAD_OBJECT_ERROR);
        }
        if !self.has_property(object_id, addr) {
            return Err(K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR);
        }
        Ok(matches!(
            addr.selector,
            K_AUDIO_HARDWARE_PROPERTY_RUN_LOOP
                | K_AUDIO_HARDWARE_PROPERTY_SLEEPING_IS_ALLOWED
                | K_AUDIO_HARDWARE_PROPERTY_UNLOADING_IS_ALLOWED
                | K_AUDIO_HARDWARE_PROPERTY_ALLOW_MIXING_WITH_NON_MIXABLE
                | K_AUDIO_HARDWARE_PROPERTY_POWER_HINT
        ))
    }

    pub fn property_data_size(
        &self,
        object_id: AudioObjectID,
        addr: AudioObjectPropertyAddress,
    ) -> Result<u32, OSStatus> {
        if object_id != K_AUDIO_OBJECT_SYSTEM_OBJECT {
            return Err(K_AUDIO_HARDWARE_BAD_OBJECT_ERROR);
        }
        match addr.selector {
            K_AUDIO_HARDWARE_PROPERTY_DEVICES
            | K_AUDIO_HARDWARE_PROPERTY_TAP_LIST
            | K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS => Ok(0),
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
        }
    }

    /// Reads property bytes into `out` and returns the number of bytes written.
    pub fn get_property_data(
        &self,
        object_id: AudioObjectID,
        addr: AudioObjectPropertyAddress,
        out: &mut [u8],
    ) -> Result<u32, OSStatus> {
        if object_id != K_AUDIO_OBJECT_SYSTEM_OBJECT {
            return Err(K_AUDIO_HARDWARE_BAD_OBJECT_ERROR);
        }
        let write_u32 = |val: u32, buf: &mut [u8]| -> Result<u32, OSStatus> {
            if buf.len() < 4 {
                return Err(K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR);
            }
            buf[..4].copy_from_slice(&val.to_ne_bytes());
            Ok(4)
        };
        match addr.selector {
            K_AUDIO_HARDWARE_PROPERTY_DEVICES
            | K_AUDIO_HARDWARE_PROPERTY_TAP_LIST
            | K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS => Ok(0),
            K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE
            | K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE
            | K_AUDIO_HARDWARE_PROPERTY_DEFAULT_SYSTEM_OUTPUT_DEVICE
            | K_AUDIO_HARDWARE_PROPERTY_TRANSLATE_UID_TO_DEVICE => write_u32(K_AUDIO_OBJECT_UNKNOWN, out),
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
        }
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
        if addr.selector == K_AUDIO_HARDWARE_PROPERTY_RUN_LOOP {
            let sz = core::mem::size_of::<usize>();
            if data.len() < sz {
                return K_AUDIO_HARDWARE_BAD_PROPERTY_SIZE_ERROR;
            }
            let mut bytes = [0u8; core::mem::size_of::<usize>()];
            bytes.copy_from_slice(&data[..sz]);
            self.run_loop = usize::from_ne_bytes(bytes);
        }
        K_AUDIO_HARDWARE_NO_ERROR
    }

    pub fn add_listener(&mut self, entry: ListenerEntry) -> OSStatus {
        if entry.object_id != K_AUDIO_OBJECT_SYSTEM_OBJECT {
            return K_AUDIO_HARDWARE_BAD_OBJECT_ERROR;
        }
        if !self.listeners.contains(&entry) {
            self.listeners.push(entry);
        }
        K_AUDIO_HARDWARE_NO_ERROR
    }

    pub fn remove_listener(&mut self, entry: ListenerEntry) -> OSStatus {
        if entry.object_id != K_AUDIO_OBJECT_SYSTEM_OBJECT {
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
            K_AUDIO_CONVERTER_PROPERTY_SAMPLE_RATE_CONVERTER_QUALITY => write_u32_le(self.sample_rate_quality, out),
            K_AUDIO_CONVERTER_PROPERTY_PRIME_METHOD => write_u32_le(self.prime_method, out),
            K_AUDIO_CONVERTER_PROPERTY_ENCODE_BIT_RATE => write_u32_le(self.encode_bit_rate, out),
            K_AUDIO_CONVERTER_PROPERTY_PRIME_INFO => {
                if out.len() < 8 {
                    return Err(K_AUDIO_CONVERTER_ERR_BAD_PROPERTY_SIZE_ERROR);
                }
                out[..8].fill(0);
                Ok(8)
            }
            K_AUDIO_CONVERTER_PROPERTY_MAXIMUM_OUTPUT_PACKET_SIZE => {
                write_u32_le(self.output.bytes_per_packet.max(4), out)
            }
            K_AUDIO_CONVERTER_PROPERTY_COMPRESSION_MAGIC_COOKIE
            | K_AUDIO_CONVERTER_PROPERTY_DECOMPRESSION_MAGIC_COOKIE => {
                if out.len() < self.magic_cookie.len() {
                    return Err(K_AUDIO_CONVERTER_ERR_BAD_PROPERTY_SIZE_ERROR);
                }
                out[..self.magic_cookie.len()].copy_from_slice(&self.magic_cookie);
                Ok(self.magic_cookie.len() as u32)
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
    /// returning `(frames_consumed, frames_written)`.
    pub fn convert_pcm(&self, input_bytes: &[u8], output_bytes: &mut [u8]) -> (usize, usize) {
        let in_bpf = self.input.bytes_per_frame as usize;
        let out_bpf = self.output.bytes_per_frame as usize;
        if in_bpf == 0 || out_bpf == 0 {
            return (0, 0);
        }
        let in_frames = input_bytes.len() / in_bpf;
        let out_frames = output_bytes.len() / out_bpf;
        let frames = in_frames.min(out_frames);
        if self.input == self.output {
            let nbytes = frames * out_bpf;
            output_bytes[..nbytes].copy_from_slice(&input_bytes[..nbytes]);
            return (frames, frames);
        }
        let in_ch = self.input.channels_per_frame as usize;
        let out_ch = self.output.channels_per_frame as usize;
        let in_bps = (self.input.bits_per_channel / 8) as usize;
        let out_bps = (self.output.bits_per_channel / 8) as usize;
        for f in 0..frames {
            for ch in 0..out_ch {
                let src_ch = ch.min(in_ch.saturating_sub(1));
                let s_off = f * in_bpf + src_ch * in_bps;
                let sample = read_sample_f32(&input_bytes[s_off..], &self.input);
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
    match (is_float, fmt.bits_per_channel) {
        (true, 32) if bytes.len() >= 4 => f32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        (true, 64) if bytes.len() >= 8 => {
            f64::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7]]) as f32
        }
        (false, 16) if is_signed && bytes.len() >= 2 => i16::from_ne_bytes([bytes[0], bytes[1]]) as f32 / 32768.0,
        (false, 32) if is_signed && bytes.len() >= 4 => {
            i32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f32 / 2_147_483_648.0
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
    match (is_float, fmt.bits_per_channel) {
        (true, 32) if out.len() >= 4 => out[..4].copy_from_slice(&sample.to_ne_bytes()),
        (true, 64) if out.len() >= 8 => out[..8].copy_from_slice(&(sample as f64).to_ne_bytes()),
        (false, 16) if is_signed && out.len() >= 2 => {
            let v = (clamped * 32767.0) as i16;
            out[..2].copy_from_slice(&v.to_ne_bytes());
        }
        (false, 32) if is_signed && out.len() >= 4 => {
            let v = (clamped * 2_147_483_647.0) as i32;
            out[..4].copy_from_slice(&v.to_ne_bytes());
        }
        (false, 8) if !out.is_empty() => {
            out[0] = if is_signed { (clamped * 127.0) as i8 as u8 } else { (clamped * 127.0 + 128.0) as u8 };
        }
        _ => {}
    }
}

fn write_u32_le(v: u32, out: &mut [u8]) -> Result<u32, OSStatus> {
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
        NO_ERR
    }

    pub fn set_property(&mut self, id: u32, scope: u32, element: u32, data: &[u8]) -> OSStatus {
        if id == K_AUDIO_UNIT_PROPERTY_MAXIMUM_FRAMES_PER_SLICE && data.len() >= 4 {
            self.max_frames_per_slice = u32::from_ne_bytes([data[0], data[1], data[2], data[3]]);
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
            K_AUDIO_UNIT_PROPERTY_MAXIMUM_FRAMES_PER_SLICE => write_u32_le(self.max_frames_per_slice, out),
            K_AUDIO_UNIT_PROPERTY_ELEMENT_COUNT => write_u32_le(2, out),
            K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE => write_u32_le(K_AUDIO_OBJECT_UNKNOWN, out),
            K_AUDIO_UNIT_PROPERTY_SAMPLE_RATE => {
                if out.len() < 8 {
                    return Err(PARAM_ERR);
                }
                out[..8].copy_from_slice(&48_000.0f64.to_ne_bytes());
                Ok(8)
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
        AudioStreamBasicDescription {
            sample_rate: rate,
            format_id: K_AUDIO_FORMAT_LINEAR_PCM,
            format_flags: K_AUDIO_FORMAT_FLAG_IS_FLOAT | K_AUDIO_FORMAT_FLAG_IS_PACKED,
            bytes_per_packet: 4 * ch,
            frames_per_packet: 1,
            bytes_per_frame: 4 * ch,
            channels_per_frame: ch,
            bits_per_channel: 32,
            reserved: 0,
        }
    }

    fn pcm_i16(rate: f64, ch: u32) -> AudioStreamBasicDescription {
        AudioStreamBasicDescription {
            sample_rate: rate,
            format_id: K_AUDIO_FORMAT_LINEAR_PCM,
            format_flags: K_AUDIO_FORMAT_FLAG_IS_SIGNED_INTEGER | K_AUDIO_FORMAT_FLAG_IS_PACKED,
            bytes_per_packet: 2 * ch,
            frames_per_packet: 1,
            bytes_per_frame: 2 * ch,
            channels_per_frame: ch,
            bits_per_channel: 16,
            reserved: 0,
        }
    }

    #[test]
    fn hal_reports_zero_devices_cleanly() {
        let mut hal = AudioHardwareState::new();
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
    fn converter_f32_to_i16_and_properties() {
        let inp = pcm_f32(48_000.0, 2);
        let out = pcm_i16(48_000.0, 2);
        let mut conv = AudioConverterState::new(inp, out).unwrap();
        let src_samples = [0.0f32, 0.5f32, -0.5f32, 1.0f32];
        let mut src_bytes = [0u8; 16];
        for (i, s) in src_samples.iter().enumerate() {
            src_bytes[i * 4..(i + 1) * 4].copy_from_slice(&s.to_ne_bytes());
        }
        let mut dst_bytes = [0u8; 8];
        let (consumed, written) = conv.convert_pcm(&src_bytes, &mut dst_bytes);
        assert_eq!((consumed, written), (2, 2));
        let s0 = i16::from_ne_bytes([dst_bytes[0], dst_bytes[1]]);
        let s1 = i16::from_ne_bytes([dst_bytes[2], dst_bytes[3]]);
        let s2 = i16::from_ne_bytes([dst_bytes[4], dst_bytes[5]]);
        let s3 = i16::from_ne_bytes([dst_bytes[6], dst_bytes[7]]);
        assert_eq!(s0, 0);
        assert!((s1 - 16383).abs() <= 1);
        assert!((s2 + 16383).abs() <= 1);
        assert_eq!(s3, 32767);

        let mut q = [0u8; 4];
        assert_eq!(
            conv.set_property(K_AUDIO_CONVERTER_PROPERTY_SAMPLE_RATE_CONVERTER_QUALITY, &64u32.to_ne_bytes()),
            NO_ERR
        );
        assert_eq!(conv.get_property(K_AUDIO_CONVERTER_PROPERTY_SAMPLE_RATE_CONVERTER_QUALITY, &mut q), Ok(4));
        assert_eq!(u32::from_ne_bytes(q), 64);
    }

    #[test]
    fn audio_unit_lifecycle() {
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
