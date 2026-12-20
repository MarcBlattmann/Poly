//! Host tests: sample conversions, channel maps, resampling (by the
//! frequency and level of a converted tone), mixing and capture delivery.

use crate::convert::render;
use crate::server::{Sink, Source, deliver, mix_source};
use crate::{Converter, FULL_SCALE, Format, MAX_CHANNELS, Sample, UNITY, gain_of};
extern crate std;
use std::vec;
use std::vec::Vec;

const ALL: [Sample; 12] = [
    Sample::U8,
    Sample::S8,
    Sample::S16,
    Sample::U16,
    Sample::S24,
    Sample::U24,
    Sample::S24_3,
    Sample::U24_3,
    Sample::S32,
    Sample::U32,
    Sample::Float,
    Sample::Float64,
];

fn enc(s: Sample, v: i32) -> Vec<u8> {
    let mut b = vec![0u8; s.bytes()];
    s.encode(v, &mut b);
    b
}

#[test]
fn integer_formats_map_onto_the_internal_scale() {
    assert_eq!(Sample::S16.decode(&0x4000i16.to_le_bytes()), FULL_SCALE / 2);
    assert_eq!(Sample::S16.decode(&i16::MIN.to_le_bytes()), -FULL_SCALE);
    assert_eq!(Sample::U8.decode(&[0x80]), 0);
    assert_eq!(Sample::U8.decode(&[0]), -FULL_SCALE);
    assert_eq!(Sample::U16.decode(&0xc000u16.to_le_bytes()), FULL_SCALE / 2);
    assert_eq!(Sample::S32.decode(&(1i32 << 30).to_le_bytes()), FULL_SCALE / 2);
    assert_eq!(Sample::U32.decode(&0u32.to_le_bytes()), -FULL_SCALE);
    assert_eq!(Sample::S24.decode(&0x00c0_0000u32.to_le_bytes()), -FULL_SCALE / 2);
    assert_eq!(Sample::S24_3.decode(&[0x00, 0x00, 0x40]), FULL_SCALE / 2);
    assert_eq!(Sample::U24_3.decode(&[0x00, 0x00, 0x80]), 0);
    assert_eq!(enc(Sample::S16, FULL_SCALE / 2), 0x4000i16.to_le_bytes());
    assert_eq!(enc(Sample::U8, 0), [0x80]);
    assert_eq!(enc(Sample::S32, -FULL_SCALE), i32::MIN.to_le_bytes());
    // Out of range values are clipped.
    assert_eq!(enc(Sample::S16, 4 * FULL_SCALE), i16::MAX.to_le_bytes());
    assert_eq!(enc(Sample::S16, -4 * FULL_SCALE), i16::MIN.to_le_bytes());
    assert_eq!(enc(Sample::U8, i32::MAX), [0xff]);
    // Silence.
    assert_eq!(Sample::U8.silence()[0], 0x80);
    assert_eq!(&Sample::U16.silence()[..2], &[0x00, 0x80]);
    assert_eq!(Sample::S16.silence(), [0; 8]);
}

#[test]
fn every_format_round_trips_at_its_precision() {
    for s in ALL {
        for v in [0, 1 << 16, -(1 << 16), FULL_SCALE / 3, -FULL_SCALE / 3, FULL_SCALE - (1 << 16), -FULL_SCALE] {
            let back = s.decode(&enc(s, v));
            let step = match s.bytes() {
                1 => 1 << 16,
                2 => 1 << 8,
                _ => 1,
            };
            assert!((back - v).abs() < step, "{s:?}: {v} came back as {back}");
        }
    }
}

#[test]
fn floats_are_built_and_taken_apart_exactly() {
    let f = |v: f32| Sample::Float.decode(&v.to_le_bytes());
    assert_eq!(f(0.5), FULL_SCALE / 2);
    assert_eq!(f(-0.25), -FULL_SCALE / 4);
    assert_eq!(f(0.0), 0);
    assert_eq!(f(-0.0), 0);
    assert_eq!(f(1.0), FULL_SCALE - 1);
    assert_eq!(f(-1.0), -FULL_SCALE);
    assert_eq!(f(7.5), FULL_SCALE - 1);
    assert_eq!(f(f32::INFINITY), FULL_SCALE - 1);
    assert_eq!(f(f32::NEG_INFINITY), -FULL_SCALE);
    assert_eq!(f(f32::NAN), 0);
    assert_eq!(f(1e-30), 0);
    let d = |v: f64| Sample::Float64.decode(&v.to_le_bytes());
    assert_eq!(d(0.75), 3 * FULL_SCALE / 4);
    assert_eq!(d(-0.5), -FULL_SCALE / 2);
    for v in [1, -1, 12345, -FULL_SCALE, FULL_SCALE - 1, 1 << 20] {
        let b = enc(Sample::Float, v);
        assert_eq!(f32::from_le_bytes(b.try_into().unwrap()), v as f32 / FULL_SCALE as f32);
        let b = enc(Sample::Float64, v);
        assert_eq!(f64::from_le_bytes(b.try_into().unwrap()), v as f64 / FULL_SCALE as f64);
    }
}

fn s16_frames(frames: &[[i16; 2]]) -> Vec<u8> {
    frames.iter().flat_map(|f| f.iter().flat_map(|s| s.to_le_bytes())).collect()
}

#[test]
fn channels_are_mapped() {
    let stereo = Format::new(Sample::S16, 2, 48000);
    let mono = Format::new(Sample::S16, 1, 48000);
    // Mono to stereo: both channels.
    let mut c = Converter::new(mono, stereo).unwrap();
    let mut acc = [0i32; 4];
    let input: Vec<u8> = [100i16, -200].iter().flat_map(|s| s.to_le_bytes()).collect();
    assert_eq!(c.mix(&input, &mut acc, &[]), (2, 2));
    assert_eq!(acc, [100 << 8, 100 << 8, -200 << 8, -200 << 8]);
    // Stereo to mono: the average.
    let mut c = Converter::new(stereo, mono).unwrap();
    let mut acc = [0i32; 1];
    assert_eq!(c.mix(&s16_frames(&[[100, 300]]), &mut acc, &[]), (1, 1));
    assert_eq!(acc, [200 << 8]);
    // Six channels to stereo: the first two.
    let six = Format::new(Sample::S16, 6, 48000);
    let mut c = Converter::new(six, stereo).unwrap();
    let input: Vec<u8> = [1i16, 2, 3, 4, 5, 6].iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut acc = [0i32; 2];
    c.mix(&input, &mut acc, &[]);
    assert_eq!(acc, [1 << 8, 2 << 8]);
    assert!(Converter::new(Format::new(Sample::S16, 0, 48000), stereo).is_none());
    assert!(Converter::new(Format::new(Sample::S16, 9, 48000), stereo).is_none());
    assert!(Converter::new(stereo, Format::new(Sample::S16, 2, 0)).is_none());
}

/// A sine of `hz` at `rate`, `frames` long, amplitude `amp` (of 1.0), as
/// stereo S16.
fn sine(rate: u32, hz: f64, frames: usize, amp: f64) -> Vec<u8> {
    (0..frames)
        .flat_map(|i| {
            let v = (amp * 32767.0 * (2.0 * std::f64::consts::PI * hz * i as f64 / rate as f64).sin()).round() as i16;
            [v, v].into_iter().flat_map(|s| s.to_le_bytes())
        })
        .collect()
}

/// Frequency (upward zero crossings) and RMS of channel 0 of `acc`
/// (stereo frames in the internal domain) at `rate`.
fn measure(acc: &[i32], rate: u32) -> (f64, f64) {
    let ch0: Vec<f64> = acc.chunks(2).map(|f| f[0] as f64).collect();
    let rms = (ch0.iter().map(|v| v * v).sum::<f64>() / ch0.len() as f64).sqrt();
    let mut first = None;
    let mut last = 0.0;
    let mut n = 0;
    for i in 1..ch0.len() {
        let (a, b) = (ch0[i - 1], ch0[i]);
        if a < 0.0 && b >= 0.0 {
            let t = (i - 1) as f64 + a / (a - b);
            first.get_or_insert(t);
            last = t;
            n += 1;
        }
    }
    let hz = (n - 1) as f64 * rate as f64 / (last - first.unwrap());
    (hz, rms)
}

#[test]
fn resampling_keeps_a_tone_at_its_frequency_and_level() {
    for (from, to, hz) in [(44100, 48000, 1000.0), (22050, 48000, 660.0), (48000, 44100, 440.0), (8000, 48000, 300.0)] {
        let input = sine(from, hz, from as usize, 0.5);
        let mut c = Converter::new(Format::new(Sample::S16, 2, from), Format::new(Sample::S16, 2, to)).unwrap();
        let mut acc = vec![0i32; to as usize * 2];
        // In pieces of 1000 output frames, as the server would ask.
        let mut at = 0;
        let mut made = 0;
        while made < to as usize - 1000 {
            let need = c.input_needed(1000);
            let end = (at + need * 4).min(input.len());
            let (used, m) = c.mix(&input[at..end], &mut acc[made * 2..(made + 1000) * 2], &[]);
            assert!(used <= need, "used {used} of the {need} it asked for");
            at += used * 4;
            made += m;
            assert_eq!(m, 1000, "{from} -> {to}: a full piece from enough input");
        }
        let (f, rms) = measure(&acc[..made * 2], to);
        let want_rms = 0.5 * FULL_SCALE as f64 / std::f64::consts::SQRT_2;
        assert!((f - hz).abs() < hz * 0.002, "{from} -> {to}: {f} Hz, wanted {hz}");
        assert!((rms - want_rms).abs() < want_rms * 0.02, "{from} -> {to}: rms {rms}, wanted {want_rms}");
    }
}

#[test]
fn equal_rates_pass_frames_through_without_delay() {
    let f = Format::new(Sample::S16, 2, 48000);
    let mut c = Converter::new(f, f).unwrap();
    let input = s16_frames(&[[1, 2], [3, 4], [5, 6]]);
    let mut out = [0u8; 8];
    assert_eq!(c.convert(&input, &mut out, &[]), (2, 2));
    assert_eq!(&out[..], &input[..8]);
    assert_eq!(c.input_needed(5), 5);
}

#[test]
fn a_stream_converted_in_pieces_equals_one_converted_whole() {
    let input = sine(44100, 523.0, 4410, 0.7);
    let fmt_in = Format::new(Sample::S16, 2, 44100);
    let fmt_out = Format::new(Sample::Float, 2, 48000);
    let mut whole = Converter::new(fmt_in, fmt_out).unwrap();
    let mut out_whole = vec![0u8; 4800 * 8];
    let (_, n) = whole.convert(&input, &mut out_whole, &[]);
    let mut parts = Converter::new(fmt_in, fmt_out).unwrap();
    let mut out_parts = vec![0u8; 4800 * 8];
    let (mut at, mut made) = (0, 0);
    for piece in [1usize, 7, 100, 333, 1000, 5000].iter().cycle().take(40) {
        let end = (at + piece * 4).min(input.len());
        let (u, m) = parts.convert(&input[at..end], &mut out_parts[made * 8..], &[]);
        at += u * 4;
        made += m;
    }
    assert_eq!(made, n);
    assert_eq!(out_parts[..made * 8], out_whole[..n * 8]);
    // After a reset it starts over.
    parts.reset();
    let mut again = vec![0u8; 16];
    parts.convert(&input, &mut again, &[]);
    assert_eq!(again[..], out_whole[..16]);
}

#[test]
fn gains_and_volume_values() {
    assert_eq!(gain_of(100, 100), UNITY);
    assert_eq!(gain_of(50, 100), UNITY / 2);
    assert_eq!(gain_of(0, 100), 0);
    assert_eq!(gain_of(500, 100), UNITY);
    let f = Format::new(Sample::S16, 2, 48000);
    let mut c = Converter::new(f, f).unwrap();
    let mut acc = [0i32; 2];
    c.mix(&s16_frames(&[[1000, 1000]]), &mut acc, &[UNITY / 2, 0]);
    assert_eq!(acc, [500 << 8, 0]);
    let mut out = [0u8; 4];
    render(&[FULL_SCALE / 2, FULL_SCALE / 2], 2, &[UNITY, UNITY / 4], Sample::S16, &mut out);
    assert_eq!(out, [0x00, 0x40, 0x00, 0x10]);
}

/// A client ring for the server tests.
struct Client {
    conv: Converter,
    data: Vec<u8>,
    at: usize,
    gain: u32,
    room: usize,
}

impl Source for Client {
    fn converter(&mut self) -> &mut Converter {
        &mut self.conv
    }
    fn gains(&self) -> [u32; MAX_CHANNELS] {
        [self.gain; MAX_CHANNELS]
    }
    fn peek(&mut self, buf: &mut [u8]) -> usize {
        let fb = self.conv.from().frame_bytes();
        let n = (buf.len() / fb).min((self.data.len() - self.at) / fb);
        buf[..n * fb].copy_from_slice(&self.data[self.at..self.at + n * fb]);
        n
    }
    fn consume(&mut self, frames: usize) {
        self.at += frames * self.conv.from().frame_bytes();
    }
}

impl Sink for Client {
    fn converter(&mut self) -> &mut Converter {
        &mut self.conv
    }
    fn gains(&self) -> [u32; MAX_CHANNELS] {
        [self.gain; MAX_CHANNELS]
    }
    fn room(&self) -> usize {
        self.room
    }
    fn push(&mut self, data: &[u8]) {
        self.room -= data.len() / self.conv.to().frame_bytes();
        self.data.extend_from_slice(data);
    }
}

#[test]
fn two_clients_mix_into_one_period() {
    let hw = Format::new(Sample::S16, 2, 48000);
    let a = Format::new(Sample::S16, 2, 48000);
    let b = Format::new(Sample::U8, 1, 48000);
    let mut ca = Client {
        conv: Converter::new(a, hw).unwrap(),
        data: s16_frames(&[[1000, -1000]; 480]),
        at: 0,
        gain: UNITY,
        room: 0,
    };
    // b has only 100 frames: the rest of its share is silence.
    let mut cb =
        Client { conv: Converter::new(b, hw).unwrap(), data: vec![0x90; 100], at: 0, gain: UNITY / 2, room: 0 };
    let mut acc = vec![0i32; 240 * 2];
    let mut scratch = [0u8; 64]; // smaller than a period: the server loops
    let ma = mix_source(&mut ca, &mut acc, &mut scratch);
    let mb = mix_source(&mut cb, &mut acc, &mut scratch);
    assert_eq!((ma.consumed, ma.produced), (240, 240));
    assert_eq!((mb.consumed, mb.produced), (100, 100));
    assert_eq!(ca.at, 240 * 4);
    let b_level = (0x10 << 16) / 2;
    assert_eq!(acc[0], (1000 << 8) + b_level);
    assert_eq!(acc[1], (-1000 << 8) + b_level);
    assert_eq!(acc[2 * 150], 1000 << 8);
    let mut out = vec![0u8; 240 * 4];
    render(&acc, 2, &[UNITY, UNITY], Sample::S16, &mut out);
    assert_eq!(i16::from_le_bytes([out[0], out[1]]), 1000 + 0x10 * 128);
    // A client with nothing to give.
    let mut empty = Client { conv: Converter::new(a, hw).unwrap(), data: Vec::new(), at: 0, gain: UNITY, room: 0 };
    assert_eq!(mix_source(&mut empty, &mut acc, &mut scratch), Default::default());
}

#[test]
fn captured_periods_reach_each_client_in_its_format() {
    let hw = Format::new(Sample::S16, 2, 48000);
    let captured = sine(48000, 1000.0, 960, 0.5);
    let mut mono = Client {
        conv: Converter::new(hw, Format::new(Sample::S32, 1, 48000)).unwrap(),
        data: Vec::new(),
        at: 0,
        gain: UNITY,
        room: 10_000,
    };
    let mut scratch = [0u8; 256];
    assert_eq!(deliver(&mut mono, &captured, &mut scratch), 960);
    assert_eq!(mono.data.len(), 960 * 4);
    let first = i32::from_le_bytes(mono.data[4..8].try_into().unwrap());
    assert_eq!(first, (i16::from_le_bytes([captured[4], captured[5]]) as i32) << 16);
    // A client with room for 100 frames gets 100.
    let mut small = Client { conv: Converter::new(hw, hw).unwrap(), data: Vec::new(), at: 0, gain: UNITY, room: 100 };
    assert_eq!(deliver(&mut small, &captured, &mut scratch), 100);
    assert_eq!(small.data[..], captured[..400]);
    // Resampled to 22.05 kHz: about 441 frames.
    let mut slow = Client {
        conv: Converter::new(hw, Format::new(Sample::S16, 2, 22050)).unwrap(),
        data: Vec::new(),
        at: 0,
        gain: UNITY,
        room: 10_000,
    };
    let n = deliver(&mut slow, &captured, &mut scratch);
    assert!((440..=442).contains(&n), "{n}");
}

// ----- `\Device\PolyAudio` (ADR 0244)

mod nt {
    use crate::nt::*;
    use crate::{Format, MAX_CHANNELS, Sample};

    #[test]
    fn the_ring_takes_what_fits_and_wraps() {
        let mut r = Ring::new(8);
        assert_eq!(r.write(5), Spans { first: (0, 5), second: (0, 0) });
        assert_eq!((r.queued(), r.room()), (5, 3));
        // Only the room is taken.
        assert_eq!(r.write(10).frames(), 3);
        assert_eq!(r.write(1).frames(), 0);
        assert_eq!(r.peek(6), Spans { first: (0, 6), second: (0, 0) });
        r.consume(6);
        assert_eq!((r.taken(), r.played(), r.queued()), (6, 0, 2));
        // The device plays what the mixer took, no more.
        r.heard(4);
        assert_eq!(r.played(), 4);
        r.heard(100);
        assert_eq!(r.played(), 6);
        // The next write goes round the end.
        assert_eq!(r.write(5), Spans { first: (0, 5), second: (0, 0) });
        assert_eq!(r.peek(7), Spans { first: (6, 2), second: (0, 5) });
        // More than queued cannot be used.
        r.consume(100);
        assert_eq!((r.taken(), r.queued(), r.room()), (13, 0, 8));
        let s = r.write(8);
        assert_eq!(s, Spans { first: (5, 3), second: (0, 5) });
    }

    #[test]
    fn a_dry_spell_is_one_underrun_and_its_silence_counts() {
        let mut r = Ring::new(16);
        // Not running: nothing counts.
        r.ran_short(10);
        assert_eq!(r.info().underruns, 0);
        r.start();
        r.write(4);
        r.consume(4);
        r.heard(4);
        r.ran_short(6);
        r.ran_short(10);
        let i = r.info();
        assert_eq!((i.underruns, i.silence, i.played), (1, 16, 4));
        // Frames again end the spell; the next one counts anew.
        r.write(2);
        r.consume(2);
        r.ran_short(8);
        assert_eq!(r.info().underruns, 2);
        // A reset zeroes the counters but the underruns, and stops.
        r.reset();
        let i = r.info();
        assert_eq!((i.written, i.played, i.silence, i.underruns, i.running, i.queued), (0, 0, 0, 2, false, 0));
        assert_eq!(i.buffer_frames, 16);
    }

    #[test]
    fn the_buffers_round_trip() {
        let d = DeviceInfo { format: Format::new(Sample::S16, 2, 48_000), period_frames: 480, periods: 4 };
        assert_eq!(DeviceInfo::decode(&d.encode()), Some(d));
        let s = StreamInfo {
            written: 1 << 40,
            played: 77,
            silence: 3,
            underruns: 2,
            running: true,
            buffer_frames: 9600,
            queued: 12,
            device_rate: 48_000,
            device_period_frames: 480,
            device_periods: 4,
        };
        assert_eq!(StreamInfo::decode(&s.encode()), Some(s));
        assert_eq!(StreamInfo::decode(&[0; 8]), None);
        for (i, &x) in SAMPLES.iter().enumerate() {
            assert_eq!((sample_code(x), sample_of(i as u32)), (i as u32, Some(x)));
        }
        assert_eq!(sample_of(SAMPLES.len() as u32), None);
    }

    #[test]
    fn only_a_usable_open_request_decodes() {
        let ok = OpenReq { format: Format::new(Sample::Float, 2, 44_100), buffer_frames: 4410 };
        assert_eq!(OpenReq::decode(&ok.encode()), Some(ok));
        let bad = |f: Format, n: u32| OpenReq::decode(&OpenReq { format: f, buffer_frames: n }.encode());
        assert_eq!(bad(Format::new(Sample::S16, 0, 48_000), 10), None);
        assert_eq!(bad(Format::new(Sample::S16, MAX_CHANNELS as u8 + 1, 48_000), 10), None);
        assert_eq!(bad(Format::new(Sample::S16, 2, 0), 10), None);
        assert_eq!(bad(Format::new(Sample::S16, 2, 48_000), 0), None);
        let too_big = (MAX_BUFFER_BYTES / 4 + 1) as u32;
        assert_eq!(bad(Format::new(Sample::S16, 2, 48_000), too_big), None);
        let mut unknown = ok.encode();
        unknown[0] = 99;
        assert_eq!(OpenReq::decode(&unknown), None);
        assert_eq!(OpenReq::decode(&ok.encode()[..12]), None);
    }

    #[test]
    fn gains_spread_to_every_channel() {
        let one = 0x8000u32.to_le_bytes();
        assert_eq!(gains_of(&one), Some([0x8000; MAX_CHANNELS]));
        let mut two = [0u8; 8];
        two[..4].copy_from_slice(&1u32.to_le_bytes());
        two[4..].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(gains_of(&two), Some([1, 2, 2, 2, 2, 2, 2, 2]));
        assert_eq!(gains_of(&[]), None);
        assert_eq!(gains_of(&[0; 3]), None);
        assert_eq!(gains_of(&[0; 4 * (MAX_CHANNELS + 1)]), None);
    }

    #[test]
    fn the_codes_are_sound_device_codes() {
        assert_eq!(DEVICE, 0x001d_2003);
        assert_eq!(WAIT >> 16, FILE_DEVICE_SOUND);
        assert_eq!(WAIT & 3, METHOD_NEITHER);
    }
}

// ----- WASAPI shared-mode engine & MMDevice helpers

mod wasapi {
    use super::std::vec;
    use super::std::vec::Vec;
    use crate::wasapi::*;
    use crate::{Converter, FULL_SCALE, Format, MAX_CHANNELS, Sample, UNITY};

    fn pcm_wfx(tag: u16, ch: u16, rate: u32, bits: u16) -> Vec<u8> {
        let block = ch * (bits / 8);
        let mut b = vec![0u8; WAVEFORMATEX_SIZE];
        b[0..2].copy_from_slice(&tag.to_le_bytes());
        b[2..4].copy_from_slice(&ch.to_le_bytes());
        b[4..8].copy_from_slice(&rate.to_le_bytes());
        b[8..12].copy_from_slice(&(rate * u32::from(block)).to_le_bytes());
        b[12..14].copy_from_slice(&block.to_le_bytes());
        b[14..16].copy_from_slice(&bits.to_le_bytes());
        b
    }

    #[test]
    fn extensible_channel_masks_and_validation() {
        // Mono, stereo, quad, 5.1, 7.1 and mask=0 are accepted.
        for (ch, mask) in [
            (1, KSAUDIO_SPEAKER_MONO),
            (2, KSAUDIO_SPEAKER_STEREO),
            (4, KSAUDIO_SPEAKER_QUAD),
            (6, KSAUDIO_SPEAKER_5POINT1),
            (6, KSAUDIO_SPEAKER_5POINT1_SURROUND),
            (8, KSAUDIO_SPEAKER_7POINT1_SURROUND),
            (6, 0),
        ] {
            let fmt = encode_extensible(48_000, ch, 32, true, mask);
            let spec = parse_wave_format(&fmt).unwrap().unwrap();
            assert_eq!(spec.format.channels, ch as u8);
            assert_eq!(spec.channel_mask, mask);
            assert!(spec.extensible);
        }
        // Mismatched speaker mask bit count is rejected.
        let bad_mask = encode_extensible(48_000, 6, 32, true, KSAUDIO_SPEAKER_STEREO);
        assert_eq!(parse_wave_format(&bad_mask), Ok(None));
        // 24-bit in 32-bit container (valid_bits = 24) parses cleanly as S32.
        let mut p24_in_32 = encode_extensible(48_000, 2, 32, false, KSAUDIO_SPEAKER_STEREO);
        p24_in_32[18..20].copy_from_slice(&24u16.to_le_bytes());
        let spec = parse_wave_format(&p24_in_32).unwrap().unwrap();
        assert_eq!((spec.format.sample, spec.valid_bits, spec.block_align), (Sample::S32, 24, 8));
        // valid_bits > bits_per_sample is E_INVALIDARG.
        let mut bad_valid = p24_in_32;
        bad_valid[18..20].copy_from_slice(&40u16.to_le_bytes());
        assert_eq!(parse_wave_format(&bad_valid), Err(E_INVALIDARG));
        // cbSize < 22 is E_INVALIDARG.
        let mut bad_cb = mix_format();
        bad_cb[16..18].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(parse_wave_format(&bad_cb), Err(E_INVALIDARG));
        // Unknown subtype GUID returns Ok(None).
        let mut bad_sub = mix_format();
        bad_sub[30] ^= 0xFF;
        assert_eq!(parse_wave_format(&bad_sub), Ok(None));
        // Short buffer returns E_POINTER.
        assert_eq!(parse_wave_format(&[0; 8]), Err(E_POINTER));
    }

    #[test]
    fn is_format_supported_and_closest_match_negotiation() {
        let mix = mix_format();
        assert_eq!(is_shared_format_supported(AUDCLNT_SHAREMODE_SHARED, Some(&mix), true, 48_000, 2), (S_OK, None));
        assert_eq!(
            is_shared_format_supported(AUDCLNT_SHAREMODE_SHARED, Some(&pcm_wfx(1, 2, 48_000, 16)), true, 48_000, 2),
            (S_OK, None)
        );
        assert_eq!(
            is_shared_format_supported(AUDCLNT_SHAREMODE_SHARED, Some(&pcm_wfx(1, 2, 48_000, 24)), true, 48_000, 2),
            (S_OK, None)
        );
        assert_eq!(
            is_shared_format_supported(AUDCLNT_SHAREMODE_SHARED, Some(&pcm_wfx(1, 2, 48_000, 32)), true, 48_000, 2),
            (S_OK, None)
        );
        // Non-native PCM/Float returns S_FALSE with canonical closest match.
        let (hr, closest) =
            is_shared_format_supported(AUDCLNT_SHAREMODE_SHARED, Some(&pcm_wfx(3, 2, 44_100, 32)), true, 48_000, 2);
        assert_eq!(hr, S_FALSE);
        assert_eq!(closest, Some(mix));
        let (hr, closest) = is_shared_format_supported(
            AUDCLNT_SHAREMODE_SHARED,
            Some(&encode_extensible(48_000, 6, 32, true, KSAUDIO_SPEAKER_5POINT1)),
            true,
            48_000,
            2,
        );
        assert_eq!((hr, closest), (S_FALSE, Some(mix)));
        // Missing closest pointer for non-native format is E_POINTER.
        assert_eq!(
            is_shared_format_supported(AUDCLNT_SHAREMODE_SHARED, Some(&pcm_wfx(1, 1, 44_100, 16)), false, 48_000, 2),
            (E_POINTER, None)
        );
        // Exclusive mode is unsupported.
        assert_eq!(
            is_shared_format_supported(AUDCLNT_SHAREMODE_EXCLUSIVE, Some(&mix), true, 48_000, 2),
            (AUDCLNT_E_UNSUPPORTED_FORMAT, None)
        );
        // AUTOCONVERTPCM accepts 5.1 and 44.1 kHz formats.
        let f51 = encode_extensible(44_100, 6, 32, true, KSAUDIO_SPEAKER_5POINT1);
        assert!(check_stream_init(0, 0, 0, Some(&f51)).is_err());
        let spec51 = check_stream_init(0, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, 0, Some(&f51)).unwrap();
        assert_eq!((spec51.format.channels, spec51.format.rate, spec51.block_align), (6, 44_100, 24));
        // Buffer size limits.
        assert_eq!(buffer_size_limits_hns(&mix, true), Ok((MINIMUM_PERIOD_HNS, MAX_BUFFER_DURATION_HNS)));
    }

    #[test]
    fn ring_buffer_wrap_silent_flag_u8_and_underruns() {
        let spec = parse_wave_format(&mix_format()).unwrap().unwrap();
        let mut eng = WasapiEngine::new(spec, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 0);
        let mut ring = vec![0xAAu8; eng.ring_bytes()];
        assert_eq!(eng.buffer_size(), 1056);
        assert_eq!(eng.padding(), 0);
        assert_eq!(eng.free_frames(), 1056);

        // Ordering & error checks.
        assert_eq!(eng.release_buffer(10, 0, &[], &mut ring), Err(AUDCLNT_E_OUT_OF_ORDER));
        assert_eq!(eng.get_buffer(200), Ok(true));
        assert_eq!(eng.get_buffer(10), Err(AUDCLNT_E_OUT_OF_ORDER));
        assert_eq!(eng.release_buffer(201, 0, &[], &mut ring), Err(AUDCLNT_E_INVALID_SIZE));
        assert_eq!(eng.release_buffer(100, AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, &[], &mut ring), Err(E_INVALIDARG));
        assert_eq!(eng.reset(), Err(AUDCLNT_E_BUFFER_OPERATION_PENDING));

        // Silent release fills zeros and increases padding.
        assert_eq!(eng.release_buffer(200, AUDCLNT_BUFFERFLAGS_SILENT, &[], &mut ring), Ok(()));
        assert_eq!(eng.padding(), 200);
        assert!(ring[..200 * 8].iter().all(|&b| b == 0));

        // Fill remaining buffer with marker pattern.
        assert_eq!(eng.get_buffer(856), Ok(true));
        let src = vec![0x42u8; 856 * 8];
        assert_eq!(eng.release_buffer(856, 0, &src, &mut ring), Ok(()));
        assert_eq!(eng.padding(), 1056);
        assert_eq!(eng.get_buffer(1), Err(AUDCLNT_E_BUFFER_TOO_LARGE));

        // Send ahead without changing padding.
        let mut dst = vec![0u8; 600 * 8];
        assert_eq!(eng.send_into(600, &ring, &mut dst), 600);
        assert_eq!(dst[0], 0);
        assert_eq!(dst[200 * 8], 0x42);
        assert_eq!((eng.padding(), eng.unsent_frames()), (1056, 456));

        // Event callback gating and start/stop/reset.
        assert_eq!(eng.start(), Err(AUDCLNT_E_EVENTHANDLE_NOT_SET));
        assert_eq!(eng.set_event_handle(0x1234), Ok(()));
        assert!(!eng.should_signal_event());
        assert_eq!(eng.start(), Ok(()));
        assert!(eng.should_signal_event());
        assert_eq!(eng.clock_frequency(), 48_000 * 8);
        assert_eq!(eng.clock_position_bytes(), 0);

        // Consume first 480 frames -> clock advances monotonically.
        assert_eq!(eng.consume(480), 480);
        assert_eq!(eng.clock_position_bytes(), 480 * 8);
        assert_eq!(eng.device_position_frames(), 480);
        assert_eq!(eng.padding(), 576);

        // Wrap around the ring end.
        assert_eq!(eng.get_buffer(400), Ok(true));
        let wrap_src = vec![0x7Eu8; 400 * 8];
        assert_eq!(eng.release_buffer(400, 0, &wrap_src, &mut ring), Ok(()));
        assert_eq!(eng.padding(), 976);
        let mut dst2 = vec![0u8; 1000 * 8];
        assert_eq!(eng.send_into(1000, &ring, &mut dst2), 856);
        assert_eq!(dst2[0], 0x42);
        assert_eq!(dst2[456 * 8], 0x7E);

        // Drain past queued -> counts silence and underrun.
        assert_eq!(eng.consume(1200), 976);
        assert_eq!(eng.padding(), 0);
        assert_eq!(eng.underruns(), 1);
        assert_eq!(eng.silence_frames(), 224);
        assert_eq!(eng.clock_position_bytes(), 1456 * 8);

        // Stop freezes; reset zeroes clock & padding while keeping underrun history.
        assert_eq!(eng.stop(), S_OK);
        assert_eq!(eng.stop(), S_FALSE);
        assert!(!eng.should_signal_event());
        assert_eq!(eng.reset(), Ok(()));
        assert_eq!((eng.padding(), eng.clock_position_bytes(), eng.underruns()), (0, 0, 1));

        // Unsigned 8-bit PCM silence must be 0x80, not 0x00.
        let u8_spec = parse_wave_format(&pcm_wfx(WAVE_FORMAT_PCM, 1, 48_000, 8)).unwrap().unwrap();
        let mut u8_eng = WasapiEngine::new(u8_spec, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, 0);
        let mut u8_ring = vec![0u8; u8_eng.ring_bytes()];
        assert_eq!(u8_eng.get_buffer(16), Ok(true));
        assert_eq!(u8_eng.release_buffer(16, AUDCLNT_BUFFERFLAGS_SILENT, &[], &mut u8_ring), Ok(()));
        assert!(u8_ring[..16].iter().all(|&b| b == 0x80));
        let mut u8_sil = [0u8; 8];
        assert_eq!(u8_eng.fill_silence_bytes(&mut u8_sil), 8);
        assert!(u8_sil.iter().all(|&b| b == 0x80));
    }

    #[test]
    fn volume_mute_and_convert_and_scale() {
        let mut vol = StreamVolume::new(2);
        assert_eq!(vol.channel_count(), 2);
        assert_eq!(vol.master_volume(), 1.0);
        assert!(!vol.mute());
        assert_eq!(vol.set_master_volume(-0.1), Err(E_INVALIDARG));
        assert_eq!(vol.set_master_volume(1.1), Err(E_INVALIDARG));
        assert_eq!(vol.set_master_volume(f32::NAN), Err(E_INVALIDARG));
        assert_eq!(vol.set_channel_volume(2, 0.5), Err(E_INVALIDARG));

        vol.set_master_volume(0.5).unwrap();
        vol.set_all_volumes(&[1.0, 0.5]).unwrap();
        let gains = vol.effective_gains();
        assert_eq!(gains[0], UNITY / 2);
        assert_eq!(gains[1], UNITY / 4);
        assert_eq!(vol.scale_sample(FULL_SCALE / 2, 0), FULL_SCALE / 4);
        assert_eq!(vol.scale_sample(FULL_SCALE / 2, 1), FULL_SCALE / 8);

        // Encoding produces MAX_CHANNELS u32 little-endian values.
        let enc = vol.encode_gains();
        assert_eq!(enc.len(), MAX_CHANNELS * 4);
        assert_eq!(u32::from_le_bytes(enc[0..4].try_into().unwrap()), UNITY / 2);
        assert_eq!(u32::from_le_bytes(enc[4..8].try_into().unwrap()), UNITY / 4);

        // Convert + scale a stereo float32 frame at 48 kHz.
        let fmt = Format::new(Sample::Float, 2, 48_000);
        let mut conv = Converter::new(fmt, fmt).unwrap();
        let mut input = [0u8; 8];
        input[0..4].copy_from_slice(&0.5f32.to_le_bytes());
        input[4..8].copy_from_slice(&(-0.5f32).to_le_bytes());
        let mut acc = [0i32; 2];
        assert_eq!(convert_and_scale(&mut conv, &input, &mut acc, &vol), (1, 1));
        assert_eq!(acc[0], FULL_SCALE / 4);
        assert_eq!(acc[1], -FULL_SCALE / 8);

        // Mute zeroes all effective gains while keeping master/channel levels.
        vol.set_mute(true);
        assert_eq!(vol.effective_gains(), [0; MAX_CHANNELS]);
        assert_eq!(vol.master_volume(), 0.5);
        let mut out = [0.0f32; 2];
        vol.all_volumes(&mut out).unwrap();
        assert_eq!(out, [1.0, 0.5]);
    }

    #[test]
    fn endpoint_property_store_metadata() {
        assert_eq!(PROPERTY_KEYS.len(), 6);
        assert_eq!(property_at(0), Some(PKEY_DEVICE_FRIENDLY_NAME));
        assert_eq!(property_at(6), None);
        assert_eq!(property_value(&PKEY_DEVICE_FRIENDLY_NAME), Some(EndpointProperty::WideString(FRIENDLY_NAME)));
        assert_eq!(
            property_value(&PKEY_DEVICE_INTERFACE_FRIENDLY_NAME),
            Some(EndpointProperty::WideString(INTERFACE_FRIENDLY_NAME))
        );
        assert_eq!(property_value(&PKEY_DEVICE_DESC), Some(EndpointProperty::WideString(DEVICE_DESC)));
        assert_eq!(property_value(&PKEY_AUDIO_ENGINE_DEVICE_FORMAT), Some(EndpointProperty::MixFormat));
        assert_eq!(property_value(&PKEY_AUDIO_ENGINE_OEM_FORMAT), Some(EndpointProperty::MixFormat));
        assert_eq!(property_value(&PKEY_AUDIO_ENDPOINT_FORM_FACTOR), Some(EndpointProperty::U32(FORM_FACTOR_SPEAKERS)));
    }
}

// ----- winmm timeGetDevCaps & waveOut lifecycle

mod waveout {
    use crate::UNITY;
    use crate::wasapi::KSAUDIO_SPEAKER_STEREO;
    use crate::wasapi::encode_extensible;
    use crate::waveout::*;

    #[test]
    fn time_dev_caps_validates_size() {
        assert_eq!(time_dev_caps(0), Err(TIMERR_NOCANDO));
        assert_eq!(time_dev_caps(TIMECAPS_SIZE - 1), Err(TIMERR_NOCANDO));
        assert_eq!(
            time_dev_caps(TIMECAPS_SIZE),
            Ok(TimeCaps { period_min: TIME_PERIOD_MIN_MS, period_max: TIME_PERIOD_MAX_MS })
        );
    }

    #[test]
    fn waveout_lifecycle_open_prepare_write_position_reset_close() {
        let mut s = WaveOutSession::<4>::new();
        assert!(!s.is_open());
        assert_eq!(s.close(), MMSYSERR_INVALHANDLE);

        // Open with 48 kHz stereo PCM16 (4 bytes/frame).
        let fmt = encode_extensible(48_000, 2, 16, false, KSAUDIO_SPEAKER_STEREO);
        let spec = s.open(&fmt).unwrap();
        assert_eq!(spec.block_align, 4);
        assert!(s.is_open());

        // Prepare / Write ordering.
        assert_eq!(s.write(1, 400, 0), Err(WAVERR_UNPREPARED));
        let f1 = s.prepare_header(0).unwrap();
        assert_eq!(f1, WHDR_PREPARED);
        let f1 = s.write(1, 400, f1).unwrap();
        assert_eq!(f1, WHDR_PREPARED | WHDR_INQUEUE);
        assert_eq!(s.write(1, 400, f1), Err(WAVERR_STILLPLAYING));
        assert_eq!(s.unprepare_header(f1), Err(WAVERR_STILLPLAYING));
        assert_eq!(s.close(), WAVERR_STILLPLAYING);

        let f2 = s.prepare_header(0).unwrap();
        let _f2 = s.write(2, 800, f2).unwrap();
        assert_eq!(s.queued_count(), 2);

        // Advance half of first header: nothing done yet, position updates.
        let mut done = [0usize; 4];
        assert_eq!(s.advance(50, &mut done), 0);
        assert_eq!(s.get_position(TIME_SAMPLES), Ok((TIME_SAMPLES, 50)));
        assert_eq!(s.get_position(TIME_BYTES), Ok((TIME_BYTES, 200)));
        // Unknown time format falls back to TIME_BYTES.
        assert_eq!(s.get_position(0x99), Ok((TIME_BYTES, 200)));

        // Pause freezes position.
        assert_eq!(s.pause(), MMSYSERR_NOERROR);
        assert_eq!(s.advance(100, &mut done), 0);
        assert_eq!(s.get_position(TIME_BYTES), Ok((TIME_BYTES, 200)));
        assert_eq!(s.restart(), MMSYSERR_NOERROR);

        // Finish first header.
        assert_eq!(s.advance(50, &mut done), 1);
        assert_eq!(done[0], 1);
        assert_eq!(s.get_position(TIME_SAMPLES), Ok((TIME_SAMPLES, 100)));
        assert_eq!(s.queued_count(), 1);

        // Volume packing and gains.
        assert_eq!(s.get_volume(), 0xFFFF_FFFF);
        assert_eq!(s.gains(), (UNITY, UNITY));
        s.set_volume(0x8000_0000);
        let (l, r) = s.gains();
        assert_eq!(l, 0);
        assert!((r as i32 - (UNITY / 2) as i32).abs() <= 1);

        // Reset returns remaining queued header and zeroes position.
        let mut returned = [0usize; 4];
        assert_eq!(s.reset(&mut returned), Ok(1));
        assert_eq!(returned[0], 2);
        assert_eq!(s.get_position(TIME_BYTES), Ok((TIME_BYTES, 0)));
        assert_eq!(s.queued_count(), 0);

        // Unprepare and close cleanly.
        assert_eq!(s.unprepare_header(WHDR_PREPARED | WHDR_DONE), Ok(WHDR_DONE));
        assert_eq!(s.close(), MMSYSERR_NOERROR);
        assert!(!s.is_open());
    }

    #[test]
    fn wasapi_start_send_ahead_before_consume_preserves_first_period() {
        use super::std::vec;
        use crate::wasapi::*;
        use crate::{Converter, FULL_SCALE, Format, Sample};

        // 48 kHz stereo float32 (8 bytes/frame, 480 frames/period).
        let spec = parse_wave_format(&mix_format()).unwrap().unwrap();
        let mut eng = WasapiEngine::new(spec, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 0);
        let mut ring = vec![0u8; eng.ring_bytes()];
        let period = eng.period as usize;
        assert_eq!(period, 480);

        // Fill initial buffer: period 0 with marker 0.5, period 1 with marker -0.25.
        assert_eq!(eng.get_buffer(1056), Ok(true));
        let mut src = vec![0u8; 1056 * 8];
        for f in 0..period {
            src[f * 8..f * 8 + 4].copy_from_slice(&0.5f32.to_le_bytes());
            src[f * 8 + 4..f * 8 + 8].copy_from_slice(&0.5f32.to_le_bytes());
        }
        for f in period..1056 {
            src[f * 8..f * 8 + 4].copy_from_slice(&(-0.25f32).to_le_bytes());
            src[f * 8 + 4..f * 8 + 8].copy_from_slice(&(-0.25f32).to_le_bytes());
        }
        eng.release_buffer(1056, 0, &src, &mut ring).unwrap();
        eng.set_event_handle(0x100).unwrap();
        eng.start().unwrap();

        // Send ahead 2 periods BEFORE consuming the first period (matching mmdevapi::client::start).
        let mut sent = vec![0u8; 2 * period * 8];
        assert_eq!(eng.send_into(2 * eng.period, &ring, &mut sent), 2 * period);
        assert_eq!(eng.consume(u64::from(eng.period)), eng.period);
        assert_eq!(eng.padding(), 576);
        assert_eq!(eng.unsent_frames(), 96);
        assert_eq!(eng.clock_position_bytes(), (period * 8) as u64);
        assert_eq!(eng.device_position_frames(), period as u64);

        // Verify the very first sample sent is from period 0 (+0.5), NOT period 1 (-0.25).
        assert_eq!(f32::from_le_bytes(sent[0..4].try_into().unwrap()), 0.5);
        assert_eq!(f32::from_le_bytes(sent[period * 8..period * 8 + 4].try_into().unwrap()), -0.25);

        // Scale the sent period through StreamVolume and verify clock + gain interaction.
        eng.volume.set_master_volume(0.5).unwrap();
        eng.volume.set_channel_volume(1, 0.5).unwrap();
        let fmt = Format::new(Sample::Float, 2, 48_000);
        let mut conv = Converter::new(fmt, fmt).unwrap();
        let mut acc = [0i32; 2];
        assert_eq!(convert_and_scale(&mut conv, &sent[0..8], &mut acc, &eng.volume), (1, 1));
        assert_eq!(acc[0], FULL_SCALE / 4);
        assert_eq!(acc[1], FULL_SCALE / 8);

        // Muting zeroes output while preserving stored levels and clock progression.
        eng.volume.set_mute(true);
        let mut muted_acc = [0i32; 2];
        conv.mix(&sent[0..8], &mut muted_acc, &eng.volume.effective_gains());
        assert_eq!(muted_acc, [0, 0]);
        assert_eq!(eng.volume.master_volume(), 0.5);
        assert_eq!(eng.clock_frequency(), 48_000 * 8);
    }
}
