//! Host-testable `winmm` timer device capabilities (`timeapi.h` / `mmsystem.h`)
//! and a lightweight `waveOut` state machine for testing the
//! `waveOutOpen -> PrepareHeader -> Write -> GetPosition -> Reset -> Close`
//! lifecycle without allocating.

use crate::wasapi::{WaveFormatSpec, parse_wave_format};
use crate::{UNITY, gain_of};

/// `TIMERR_NOERROR` (`mmsystem.h`: `TIMERR_BASE` 96 + 0).
pub const TIMERR_NOERROR: u32 = 0;
/// `TIMERR_NOCANDO` (`mmsystem.h`: `TIMERR_BASE` 96 + 1).
pub const TIMERR_NOCANDO: u32 = 97;

/// Minimum and maximum timer resolution supported by Poly's clock (ms).
pub const TIME_PERIOD_MIN_MS: u32 = 1;
pub const TIME_PERIOD_MAX_MS: u32 = 1_000_000;

/// `TIMECAPS` (`timeapi.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeCaps {
    pub period_min: u32,
    pub period_max: u32,
}

pub const TIMECAPS_SIZE: u32 = core::mem::size_of::<TimeCaps>() as u32;

/// Validate `timeGetDevCaps(ptc, cbtc)` and return the device's `TIMECAPS`.
pub fn time_dev_caps(size: u32) -> Result<TimeCaps, u32> {
    if size < TIMECAPS_SIZE {
        return Err(TIMERR_NOCANDO);
    }
    Ok(TimeCaps { period_min: TIME_PERIOD_MIN_MS, period_max: TIME_PERIOD_MAX_MS })
}

// ----- waveOut lifecycle constants (`mmsystem.h`, `mmeapi.h`)

pub const MMSYSERR_NOERROR: u32 = 0;
pub const MMSYSERR_BADDEVICEID: u32 = 2;
pub const MMSYSERR_INVALHANDLE: u32 = 5;
pub const MMSYSERR_INVALPARAM: u32 = 11;
pub const WAVERR_BADFORMAT: u32 = 32;
pub const WAVERR_STILLPLAYING: u32 = 33;
pub const WAVERR_UNPREPARED: u32 = 34;

pub const WHDR_DONE: u32 = 0x1;
pub const WHDR_PREPARED: u32 = 0x2;
pub const WHDR_BEGINLOOP: u32 = 0x4;
pub const WHDR_ENDLOOP: u32 = 0x8;
pub const WHDR_INQUEUE: u32 = 0x10;
pub const WHDR_VALID: u32 = 0x1F;

pub const TIME_SAMPLES: u32 = 0x2;
pub const TIME_BYTES: u32 = 0x4;

/// Packed stereo 16-bit `winmm` volume (`0xRRRR_LLLL`) to left/right 16.16 gains.
pub fn volume_to_gains(volume: u32) -> (u32, u32) {
    let left = volume as u16;
    let right = (volume >> 16) as u16;
    (gain_of(u32::from(left), 0xFFFF), gain_of(u32::from(right), 0xFFFF))
}

/// A queued header record inside [`WaveOutSession`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Slot {
    id: usize,
    len: u32,
    end_bytes: u64,
    used: bool,
}

/// Fixed-capacity, allocation-free `waveOut` lifecycle state machine.
#[derive(Debug)]
pub struct WaveOutSession<const N: usize> {
    open: bool,
    spec: Option<WaveFormatSpec>,
    paused: bool,
    volume: u32,
    written_bytes: u64,
    played_bytes: u64,
    slots: [Slot; N],
}

impl<const N: usize> Default for WaveOutSession<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> WaveOutSession<N> {
    pub const fn new() -> Self {
        WaveOutSession {
            open: false,
            spec: None,
            paused: false,
            volume: 0xFFFF_FFFF,
            written_bytes: 0,
            played_bytes: 0,
            slots: [Slot { id: 0, len: 0, end_bytes: 0, used: false }; N],
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn spec(&self) -> Option<WaveFormatSpec> {
        self.spec
    }

    pub fn queued_count(&self) -> usize {
        self.slots.iter().filter(|s| s.used).count()
    }

    /// Open the session with a `WAVEFORMATEX` / `WAVEFORMATEXTENSIBLE`.
    pub fn open(&mut self, fmt: &[u8]) -> Result<WaveFormatSpec, u32> {
        let spec = match parse_wave_format(fmt) {
            Ok(Some(s)) if (1..=2).contains(&s.format.channels) => s,
            Ok(_) => return Err(WAVERR_BADFORMAT),
            Err(_) => return Err(MMSYSERR_INVALPARAM),
        };
        self.open = true;
        self.spec = Some(spec);
        self.paused = false;
        self.written_bytes = 0;
        self.played_bytes = 0;
        self.slots = [Slot::default(); N];
        Ok(spec)
    }

    /// `waveOutPrepareHeader` flag transition.
    pub fn prepare_header(&self, flags: u32) -> Result<u32, u32> {
        if !self.open {
            return Err(MMSYSERR_INVALHANDLE);
        }
        if flags & !WHDR_VALID != 0 {
            return Err(MMSYSERR_INVALPARAM);
        }
        if flags & WHDR_PREPARED != 0 {
            return Ok(flags);
        }
        Ok((flags & (WHDR_BEGINLOOP | WHDR_ENDLOOP)) | WHDR_PREPARED)
    }

    /// `waveOutUnprepareHeader` flag transition.
    pub fn unprepare_header(&self, flags: u32) -> Result<u32, u32> {
        if flags & !WHDR_VALID != 0 {
            return Err(MMSYSERR_INVALPARAM);
        }
        if flags & WHDR_PREPARED == 0 {
            return Ok(flags);
        }
        if !self.open {
            return Err(MMSYSERR_INVALHANDLE);
        }
        if flags & WHDR_INQUEUE != 0 {
            return Err(WAVERR_STILLPLAYING);
        }
        Ok(flags & !WHDR_PREPARED)
    }

    /// Queue a prepared header (`waveOutWrite`). Returns updated header flags.
    pub fn write(&mut self, id: usize, len: u32, flags: u32) -> Result<u32, u32> {
        if !self.open {
            return Err(MMSYSERR_INVALHANDLE);
        }
        if flags & WHDR_PREPARED == 0 {
            return Err(WAVERR_UNPREPARED);
        }
        if flags & WHDR_INQUEUE != 0 {
            return Err(WAVERR_STILLPLAYING);
        }
        let Some(slot) = self.slots.iter_mut().find(|s| !s.used) else {
            return Err(WAVERR_STILLPLAYING);
        };
        self.written_bytes += u64::from(len);
        *slot = Slot { id, len, end_bytes: self.written_bytes, used: true };
        Ok((flags & !WHDR_DONE) | WHDR_INQUEUE)
    }

    /// Advance simulated playback by `frames` frames (when not paused).
    /// Writes completed header IDs into `done` and returns how many completed.
    pub fn advance(&mut self, frames: u64, done: &mut [usize]) -> usize {
        if !self.open || self.paused {
            return 0;
        }
        let Some(spec) = self.spec else { return 0 };
        let add = frames.saturating_mul(u64::from(spec.block_align));
        self.played_bytes = self.played_bytes.saturating_add(add).min(self.written_bytes);
        let mut count = 0;
        loop {
            let next = self
                .slots
                .iter()
                .enumerate()
                .filter(|(_, s)| s.used && self.played_bytes >= s.end_bytes)
                .min_by_key(|(_, s)| s.end_bytes)
                .map(|(i, s)| (i, s.id));
            let Some((i, id)) = next else { break };
            if count < done.len() {
                done[count] = id;
                count += 1;
            }
            self.slots[i] = Slot::default();
        }
        count
    }

    pub fn pause(&mut self) -> u32 {
        if !self.open {
            return MMSYSERR_INVALHANDLE;
        }
        self.paused = true;
        MMSYSERR_NOERROR
    }

    pub fn restart(&mut self) -> u32 {
        if !self.open {
            return MMSYSERR_INVALHANDLE;
        }
        self.paused = false;
        MMSYSERR_NOERROR
    }

    /// `waveOutGetPosition`: answers `TIME_SAMPLES` or falls back to `TIME_BYTES`.
    pub fn get_position(&self, requested_type: u32) -> Result<(u32, u32), u32> {
        if !self.open {
            return Err(MMSYSERR_INVALHANDLE);
        }
        let block = self.spec.map_or(1, |s| s.block_align.max(1));
        if requested_type == TIME_SAMPLES {
            Ok((TIME_SAMPLES, (self.played_bytes / u64::from(block)) as u32))
        } else {
            Ok((TIME_BYTES, self.played_bytes as u32))
        }
    }

    pub fn get_volume(&self) -> u32 {
        self.volume
    }

    pub fn set_volume(&mut self, volume: u32) {
        self.volume = volume;
    }

    pub fn gains(&self) -> (u32, u32) {
        if self.volume == 0xFFFF_FFFF { (UNITY, UNITY) } else { volume_to_gains(self.volume) }
    }

    /// `waveOutReset`: drops queued headers (writing their IDs into `returned`),
    /// clears pause and resets position counters to 0.
    pub fn reset(&mut self, returned: &mut [usize]) -> Result<usize, u32> {
        if !self.open {
            return Err(MMSYSERR_INVALHANDLE);
        }
        let mut count = 0;
        loop {
            let next = self
                .slots
                .iter()
                .enumerate()
                .filter(|(_, s)| s.used)
                .min_by_key(|(_, s)| s.end_bytes)
                .map(|(i, s)| (i, s.id));
            let Some((i, id)) = next else { break };
            if count < returned.len() {
                returned[count] = id;
                count += 1;
            }
            self.slots[i] = Slot::default();
        }
        self.paused = false;
        self.written_bytes = 0;
        self.played_bytes = 0;
        Ok(count)
    }

    /// `waveOutClose`: refuses with `WAVERR_STILLPLAYING` while headers remain queued.
    pub fn close(&mut self) -> u32 {
        if !self.open {
            return MMSYSERR_INVALHANDLE;
        }
        if self.queued_count() > 0 {
            return WAVERR_STILLPLAYING;
        }
        self.open = false;
        self.spec = None;
        self.paused = false;
        MMSYSERR_NOERROR
    }
}
