//! The audio client (`IAudioClient`, `IAudioClient2`, `IAudioClient3`) and its services
//! (`IAudioRenderClient`, `IAudioClock`, `IAudioClock2`, `IAudioSessionControl`,
//! `ISimpleAudioVolume`, `IAudioStreamVolume`), shared mode, render only.
//!
//! The rules, format negotiation, channel-mask validation, ring buffer, and per-stream
//! volume/mute scaling live in `poly_audio::wasapi` ([`WasapiEngine`]); this file is the
//! COM shell and engine thread that feeds `\Device\PolyAudio` (ADR 0244).

use crate::com::*;
use crate::endpoint::{CoTaskMemAlloc, alloc_wide};
use crate::polyaudio::{self, Handle};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::ptr::null;
use poly_audio::nt as wire;
use poly_audio::wasapi::{self as pwa, WasapiEngine, WaveFormatSpec};
use poly_com::guid::Guid;
use poly_kernelbase::wasapi::Registrations;

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CreateEventW(attributes: *const u8, manual: i32, initial: i32, name: *const u16) -> Handle;
    fn SetEvent(event: Handle) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
    fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
    fn CreateThread(
        attributes: *const u8,
        stack: usize,
        start: unsafe extern "system" fn(*mut c_void) -> u32,
        param: *mut c_void,
        flags: u32,
        tid: *mut u32,
    ) -> Handle;
    fn QueryPerformanceCounter(count: *mut i64) -> i32;
    fn QueryPerformanceFrequency(freq: *mut i64) -> i32;
}

#[cfg_attr(target_arch = "x86", link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ntdll", kind = "raw-dylib"))]
unsafe extern "system" {
    /// Poly's own service: a line in the kernel log.
    fn PolyDebugPrint(text: *const u8, length: usize) -> u32;
}

/// The stream's figures in the kernel log, at each stop and when the client goes.
fn log_stats(st: &State, why: &str) {
    let info = polyaudio::query(st.kernel);
    let text = alloc::format!(
        "mmdevapi: stream {why}: {} periods fed, {} frames of silence for the application, {} underruns ({} frames) on the device stream, {} ticks skipped (device behind), {} schedule restarts",
        st.periods_fed,
        st.app_silence,
        info.underruns,
        info.silence,
        st.skipped,
        st.restarts
    );
    // SAFETY: our text.
    unsafe { PolyDebugPrint(text.as_ptr(), text.len()) };
}

const INFINITE: u32 = 0xFFFF_FFFF;
/// An engine period, in 100 ns units (10 ms, whatever the rate).
const PERIOD_HNS: u64 = 100_000;
/// Ticks owed after a late wake-up come at least this far apart (100 ns units).
const MIN_SPACING_HNS: u64 = 60_000;
/// A wake-up later than this many periods starts the schedule again.
const MAX_OWED_PERIODS: u64 = 10;
/// The engine does not consume while the device stream holds more than this many periods.
const MAX_QUEUED_PERIODS: u32 = 4;

const SERVICE_RENDER: usize = 0;
const SERVICE_CLOCK: usize = 1;
const SERVICE_SESSION: usize = 2;
const SERVICE_VOLUME: usize = 3;
const SERVICE_STREAM_VOLUME: usize = 4;
const SERVICE_CAPTURE: usize = 5;
const SERVICE_COUNT: usize = 5;

/// Pending session notification delivered from the engine thread (never under lock).
enum SessionNote {
    State(u32),
    Volume { level: f32, mute: i32, context: Guid },
}

/// What a client and its services share.
pub struct Shared {
    state: Locked<State>,
    /// Set when the engine should look (start, stop, reset, volume, release).
    wake: Handle,
}

// SAFETY: the handle is a kernel handle, usable from any thread; the state is behind its lock.
unsafe impl Send for Shared {}
// SAFETY: as above.
unsafe impl Sync for Shared {}

struct State {
    stream: Option<WasapiEngine>,
    spec: Option<WaveFormatSpec>,
    /// The engine's PolyAudio stream and thread.
    kernel: Handle,
    engine: Handle,
    /// The client object was released: the engine ends.
    dead: bool,
    /// `GetBuffer`'s contiguous scratch buffer (address does not move while allocated).
    scratch: Vec<u8>,
    /// Backing storage for `WasapiEngine`'s ring buffer.
    ring: Vec<u8>,
    /// Reusable buffer for sending ahead to `\Device\PolyAudio`.
    send_buf: Vec<u8>,
    /// Optional stream category from `IAudioClient2::SetClientProperties`.
    category: u32,
    /// Session metadata (`IAudioSessionControl`).
    display_name: String,
    icon_path: String,
    grouping_param: Guid,
    sessions: Registrations,
    /// Session notifications to announce, oldest first.
    notes: Vec<SessionNote>,
    /// The services, made once (each holds a reference of ours).
    services: [usize; SERVICE_COUNT],
    /// Periods fed, and frames of silence put in for the application.
    periods_fed: u64,
    app_silence: u64,
    /// When the engine's next tick is due, and when it last ticked (100 ns units).
    next_tick: u64,
    last_tick: u64,
    /// Ticks that consumed nothing (the device was behind), and schedule restarts.
    skipped: u64,
    restarts: u64,
}

// SAFETY: raw handles and pointers of objects usable from any thread.
unsafe impl Send for State {}

impl Shared {
    fn new() -> Arc<Shared> {
        // SAFETY: plain event creation.
        let wake = unsafe { CreateEventW(null(), 0, 0, null()) };
        Arc::new(Shared {
            state: Locked::new(State {
                stream: None,
                spec: None,
                kernel: core::ptr::null_mut(),
                engine: core::ptr::null_mut(),
                dead: false,
                scratch: Vec::new(),
                ring: Vec::new(),
                send_buf: Vec::new(),
                category: 0,
                display_name: String::new(),
                icon_path: String::new(),
                grouping_param: GUID_NULL,
                sessions: Registrations::default(),
                notes: Vec::new(),
                services: [0; SERVICE_COUNT],
                periods_fed: 0,
                app_silence: 0,
                next_tick: 0,
                last_tick: 0,
                skipped: 0,
                restarts: 0,
            }),
            wake,
        })
    }

    fn poke(&self) {
        // SAFETY: our event.
        unsafe { SetEvent(self.wake) };
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let engine = self.state.with(|st| st.engine);
        // SAFETY: our handles, unused from here on.
        unsafe {
            CloseHandle(self.wake);
            if !engine.is_null() {
                CloseHandle(engine);
            }
        }
    }
}

/// The client object's data: when it goes, the engine stops and the services are let go.
pub struct Client(Arc<Shared>);

impl Drop for Client {
    fn drop(&mut self) {
        let services = self.0.state.with(|st| {
            st.dead = true;
            core::mem::take(&mut st.services)
        });
        self.0.poke();
        for p in services {
            if p != 0 {
                // SAFETY: the reference the client held on its service.
                unsafe { release::<Arc<Shared>>(p as *mut c_void) };
            }
        }
    }
}

// ----- the client

const CLIENT_IIDS: &[Guid] = &[IID_IUNKNOWN, IID_IAUDIO_CLIENT, IID_IAUDIO_CLIENT2, IID_IAUDIO_CLIENT3];
static CLIENT_VTBL: Vtbl<21> = Vtbl([
    query::<Client> as *const c_void,
    add_ref::<Client> as *const c_void,
    release::<Client> as *const c_void,
    initialize as *const c_void,
    get_buffer_size as *const c_void,
    get_stream_latency as *const c_void,
    get_current_padding as *const c_void,
    is_format_supported as *const c_void,
    get_mix_format as *const c_void,
    get_device_period as *const c_void,
    start as *const c_void,
    stop as *const c_void,
    reset as *const c_void,
    set_event_handle as *const c_void,
    get_service as *const c_void,
    // IAudioClient2.
    is_offload_capable as *const c_void,
    set_client_properties as *const c_void,
    get_buffer_size_limits as *const c_void,
    // IAudioClient3.
    get_shared_mode_engine_period as *const c_void,
    get_current_shared_mode_engine_period as *const c_void,
    initialize_shared_audio_stream as *const c_void,
]);

/// A new client into `out` as `iid`.
///
/// # Safety
/// The caller's pointers.
pub unsafe fn new_client(iid: *const Guid, out: *mut *mut c_void) -> Hresult {
    let object = new_object(&CLIENT_VTBL, CLIENT_IIDS, Client(Shared::new()));
    // SAFETY: (caller) a fresh object.
    unsafe { hand_out::<Client>(object, iid, out) }
}

/// # Safety
/// `p` is one of our clients.
unsafe fn shared<'a>(p: *mut c_void) -> &'a Arc<Shared> {
    // SAFETY: (caller).
    unsafe { &data::<Client>(p).0 }
}

/// The caller's format: its `WAVEFORMATEX` and, for an extensible one, the extensible part.
///
/// # Safety
/// `fmt` is null or the caller's format.
unsafe fn format_bytes(fmt: *const u8) -> Option<Vec<u8>> {
    if fmt.is_null() {
        return None;
    }
    // SAFETY: (caller) at least a `WAVEFORMATEX`; its extensible part when it says it has one.
    unsafe {
        let head = core::slice::from_raw_parts(fmt, pwa::WAVEFORMATEX_SIZE);
        let tag = u16::from_le_bytes([head[0], head[1]]);
        let extra = u16::from_le_bytes([head[16], head[17]]);
        let n = if tag == pwa::WAVE_FORMAT_EXTENSIBLE && extra >= pwa::EXTENSIBLE_EXTRA_SIZE {
            pwa::EXTENSIBLE_SIZE
        } else {
            pwa::WAVEFORMATEX_SIZE
        };
        Some(core::slice::from_raw_parts(fmt, n).to_vec())
    }
}

/// A CoTaskMem copy of a 40-byte `WAVEFORMATEXTENSIBLE`.
fn alloc_format(fmt: &[u8; pwa::EXTENSIBLE_SIZE]) -> *mut u8 {
    // SAFETY: a fresh CoTaskMem block of the format's size.
    unsafe {
        let p = CoTaskMemAlloc(fmt.len());
        if !p.is_null() {
            core::ptr::copy_nonoverlapping(fmt.as_ptr(), p, fmt.len());
        }
        p
    }
}

/// A CoTaskMem copy of the mix format.
fn mix_block() -> *mut u8 {
    alloc_format(&pwa::mix_format())
}

/// Push the current master/channel/mute gain vector to `\Device\PolyAudio`.
fn apply_volume(st: &State) {
    if st.kernel.is_null() {
        return;
    }
    if let Some(s) = st.stream.as_ref() {
        let gains = s.volume.encode_gains();
        polyaudio::ioctl(st.kernel, wire::SET_GAIN, &gains, &mut []);
    }
}

/// Set the client up: the stream's state machine, ring storage, PolyAudio stream and thread.
fn setup(sh: &Arc<Shared>, spec: WaveFormatSpec, flags: u32, duration: i64) -> Hresult {
    let stream = WasapiEngine::new(spec, flags, duration);
    // The engine's PolyAudio stream holds 100 ms (ten engine periods).
    let frames = spec.format.rate / 10;
    let len = stream.ring_bytes();
    let mut scratch = Vec::new();
    if scratch.try_reserve_exact(len).is_err() {
        return E_OUTOFMEMORY;
    }
    scratch.resize(len, 0);
    let mut ring = Vec::new();
    if ring.try_reserve_exact(len).is_err() {
        return E_OUTOFMEMORY;
    }
    ring.resize(len, 0);
    let send_len = (2 * stream.period as usize).saturating_mul(spec.block_align as usize);
    let mut send_buf = Vec::new();
    if send_buf.try_reserve_exact(send_len).is_err() {
        return E_OUTOFMEMORY;
    }
    send_buf.resize(send_len, 0);
    let Some(kernel) = polyaudio::open_stream(spec.format, frames) else { return E_OUTOFMEMORY };
    let gains = stream.volume.encode_gains();
    polyaudio::ioctl(kernel, wire::SET_GAIN, &gains, &mut []);
    sh.state.with(|st| {
        st.scratch = scratch;
        st.ring = ring;
        st.send_buf = send_buf;
        st.stream = Some(stream);
        st.spec = Some(spec);
        st.kernel = kernel;
    });
    let param = Arc::into_raw(Arc::clone(sh)) as *mut c_void;
    let mut tid = 0u32;
    // SAFETY: the engine takes the reference `param` stands for.
    let thread = unsafe { CreateThread(null(), 0, engine, param, 0, &mut tid) };
    sh.state.with(|st| st.engine = thread);
    S_OK
}

unsafe extern "system" fn initialize(
    p: *mut c_void,
    mode: u32,
    flags: u32,
    duration: i64,
    _periodicity: i64,
    fmt: *const u8,
    _session: *const Guid,
) -> Hresult {
    // SAFETY: our client; the caller's format.
    let (sh, bytes) = unsafe { (shared(p), format_bytes(fmt)) };
    if sh.state.with(|st| st.stream.is_some()) {
        return hr(pwa::AUDCLNT_E_ALREADY_INITIALIZED);
    }
    match pwa::check_stream_init(mode, flags, duration, bytes.as_deref()) {
        Ok(spec) => setup(sh, spec, flags, duration),
        Err(e) => hr(e),
    }
}

unsafe extern "system" fn initialize_shared_audio_stream(
    p: *mut c_void,
    flags: u32,
    period: u32,
    fmt: *const u8,
    _session: *const Guid,
) -> Hresult {
    // SAFETY: our client; the caller's format.
    let (sh, bytes) = unsafe { (shared(p), format_bytes(fmt)) };
    if sh.state.with(|st| st.stream.is_some()) {
        return hr(pwa::AUDCLNT_E_ALREADY_INITIALIZED);
    }
    match pwa::check_stream_init(pwa::AUDCLNT_SHAREMODE_SHARED, flags, 0, bytes.as_deref()) {
        Ok(spec) if period != pwa::period_frames(spec.format.rate) => hr(pwa::AUDCLNT_E_INVALID_DEVICE_PERIOD),
        Ok(spec) => setup(sh, spec, flags, 0),
        Err(e) => hr(e),
    }
}

/// Run `f` on the initialised stream (with the state), else `AUDCLNT_E_NOT_INITIALIZED`.
fn with_stream(p: *mut c_void, f: impl FnOnce(&mut WasapiEngine, &mut State) -> Hresult) -> Hresult {
    // SAFETY: our client.
    let sh = unsafe { shared(p) };
    sh.state.with(|st| match st.stream.take() {
        None => hr(pwa::AUDCLNT_E_NOT_INITIALIZED),
        Some(mut s) => {
            let r = f(&mut s, st);
            st.stream = Some(s);
            r
        }
    })
}

unsafe extern "system" fn get_buffer_size(p: *mut c_void, out: *mut u32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    with_stream(p, |s, _| {
        // SAFETY: the caller's out parameter.
        unsafe { *out = s.buffer_size() };
        S_OK
    })
}

unsafe extern "system" fn get_stream_latency(p: *mut c_void, out: *mut i64) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    with_stream(p, |_, _| {
        // SAFETY: the caller's out parameter.
        unsafe { *out = 0 };
        S_OK
    })
}

unsafe extern "system" fn get_current_padding(p: *mut c_void, out: *mut u32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    with_stream(p, |s, _| {
        // SAFETY: the caller's out parameter.
        unsafe { *out = s.padding() };
        S_OK
    })
}

unsafe extern "system" fn is_format_supported(
    _: *mut c_void,
    mode: u32,
    fmt: *const u8,
    closest: *mut *mut u8,
) -> Hresult {
    // SAFETY: the caller's format.
    let bytes = unsafe { format_bytes(fmt) };
    if !closest.is_null() {
        // SAFETY: the caller's out parameter.
        unsafe { *closest = core::ptr::null_mut() };
    }
    let (r, match_fmt) =
        pwa::is_shared_format_supported(mode, bytes.as_deref(), !closest.is_null(), pwa::MIX_RATE, pwa::MIX_CHANNELS);
    if let Some(m) = match_fmt {
        // SAFETY: `is_shared_format_supported` only returns a closest format when `!closest.is_null()`.
        unsafe { *closest = alloc_format(&m) };
    }
    hr(r)
}

unsafe extern "system" fn get_mix_format(_: *mut c_void, out: *mut *mut u8) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    let p = mix_block();
    // SAFETY: the caller's out parameter.
    unsafe { *out = p };
    if p.is_null() { E_OUTOFMEMORY } else { S_OK }
}

unsafe extern "system" fn get_device_period(_: *mut c_void, default: *mut i64, minimum: *mut i64) -> Hresult {
    if default.is_null() && minimum.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's out parameters (each if given).
    unsafe {
        if !default.is_null() {
            *default = pwa::DEFAULT_PERIOD_HNS;
        }
        if !minimum.is_null() {
            *minimum = pwa::MINIMUM_PERIOD_HNS;
        }
    }
    S_OK
}

/// Send released frames ahead until the engine's stream holds two periods.
/// Silence goes in only when the application has nothing more and the stream would run dry.
fn send_ahead(s: &mut WasapiEngine, st: &mut State, mut queued: u32) {
    let target = 2 * s.period;
    let block = s.spec.block_align as usize;
    while queued < target {
        let want = target - queued;
        let max_bytes = want as usize * block;
        if st.send_buf.len() < max_bytes {
            st.send_buf.resize(max_bytes, 0);
        }
        let n = s.send_into(want, &st.ring, &mut st.send_buf[..max_bytes]);
        if n == 0 {
            if queued < s.period {
                let period_bytes = s.period as usize * block;
                if st.send_buf.len() < period_bytes {
                    st.send_buf.resize(period_bytes, 0);
                }
                let wrote = s.fill_silence_bytes(&mut st.send_buf[..period_bytes]);
                while queued < target {
                    polyaudio::ioctl(st.kernel, wire::WRITE, &st.send_buf[..wrote], &mut []);
                    st.app_silence += u64::from(s.period);
                    queued += s.period;
                }
            }
            return;
        }
        polyaudio::ioctl(st.kernel, wire::WRITE, &st.send_buf[..n * block], &mut []);
        queued += n as u32;
    }
}

/// One engine tick: released frames are sent ahead before consuming the period so audio is never
/// skipped when `sent < period`, and the client's event is set.
fn tick(s: &mut WasapiEngine, st: &mut State) -> Option<usize> {
    let queued = polyaudio::query(st.kernel).queued;
    let mut event = None;
    if queued <= MAX_QUEUED_PERIODS * s.period {
        send_ahead(s, st, queued);
        s.consume(u64::from(s.period));
        st.periods_fed += 1;
        if s.should_signal_event() {
            event = s.event_handle;
        }
    } else {
        st.skipped += 1;
    }
    send_ahead(s, st, polyaudio::query(st.kernel).queued);
    event
}

unsafe extern "system" fn start(p: *mut c_void) -> Hresult {
    let mut event = None;
    let r = with_stream(p, |s, st| {
        if let Err(e) = s.start() {
            return hr(e);
        }
        // Send ahead BEFORE consuming the initial period so the first period's audio is written
        // to `\Device\PolyAudio` rather than skipped.
        send_ahead(s, st, polyaudio::query(st.kernel).queued);
        s.consume(u64::from(s.period));
        st.periods_fed += 1;
        if s.should_signal_event() {
            event = s.event_handle;
        }
        st.last_tick = qpc_hns();
        st.next_tick = st.last_tick + PERIOD_HNS;
        polyaudio::ioctl(st.kernel, wire::START, &[], &mut []);
        st.notes.push(SessionNote::State(pwa::SESSION_ACTIVE));
        S_OK
    });
    if r == S_OK {
        // SAFETY: our client holds a running reference until `Stop`.
        unsafe { add_ref::<Client>(p) };
        if let Some(e) = event {
            // SAFETY: the application's event.
            unsafe { SetEvent(e as Handle) };
        }
        // SAFETY: our client.
        unsafe { shared(p) }.poke();
    }
    r
}

unsafe extern "system" fn stop(p: *mut c_void) -> Hresult {
    let r = with_stream(p, |s, st| {
        let r = s.stop();
        if r == pwa::S_OK {
            polyaudio::ioctl(st.kernel, wire::STOP, &[], &mut []);
            st.notes.push(SessionNote::State(pwa::SESSION_INACTIVE));
            log_stats(st, "stopped");
        }
        hr(r)
    });
    // SAFETY: our client.
    unsafe { shared(p) }.poke();
    if r == S_OK {
        // SAFETY: the running stream's reference (`start`).
        unsafe { release::<Client>(p) };
    }
    r
}

unsafe extern "system" fn reset(p: *mut c_void) -> Hresult {
    with_stream(p, |s, st| {
        if let Err(e) = s.reset() {
            return hr(e);
        }
        polyaudio::ioctl(st.kernel, wire::RESET, &[], &mut []);
        S_OK
    })
}

unsafe extern "system" fn set_event_handle(p: *mut c_void, event: Handle) -> Hresult {
    with_stream(p, |s, _| match s.set_event_handle(event as usize) {
        Ok(()) => S_OK,
        Err(e) => hr(e),
    })
}

unsafe extern "system" fn get_service(p: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's pointers.
    unsafe {
        *out = core::ptr::null_mut();
        if iid.is_null() {
            return E_POINTER;
        }
    }
    // SAFETY: checked non-null above.
    let want = unsafe { iid.read_unaligned() };
    let index = match want {
        w if w == IID_IAUDIO_RENDER_CLIENT => SERVICE_RENDER,
        w if w == IID_IAUDIO_CLOCK => SERVICE_CLOCK,
        w if w == IID_IAUDIO_SESSION_CONTROL => SERVICE_SESSION,
        w if w == IID_ISIMPLE_AUDIO_VOLUME => SERVICE_VOLUME,
        w if w == IID_IAUDIO_STREAM_VOLUME => SERVICE_STREAM_VOLUME,
        w if w == IID_IAUDIO_CAPTURE_CLIENT => SERVICE_CAPTURE,
        _ => return E_NOINTERFACE,
    };
    // SAFETY: our client.
    let sh = unsafe { shared(p) };
    let object = sh.state.with(|st| {
        if st.stream.is_none() {
            return Err(hr(pwa::AUDCLNT_E_NOT_INITIALIZED));
        }
        if index == SERVICE_CAPTURE {
            return Err(hr(pwa::AUDCLNT_E_WRONG_ENDPOINT_TYPE));
        }
        if st.services[index] == 0 {
            st.services[index] = new_service(index, Arc::clone(sh)) as usize;
        }
        Ok(st.services[index] as *mut c_void)
    });
    match object {
        // SAFETY: our service object (the client's reference keeps it).
        Ok(o) => unsafe { service_query(index, o, iid, out) },
        Err(e) => e,
    }
}

// ----- IAudioClient2

#[repr(C)]
struct AudioClientProperties {
    cb_size: u32,
    is_offload: i32,
    category: u32,
}

unsafe extern "system" fn is_offload_capable(_: *mut c_void, _category: u32, capable: *mut i32) -> Hresult {
    if capable.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's out parameter.
    unsafe { *capable = 0 };
    S_OK
}

unsafe extern "system" fn set_client_properties(p: *mut c_void, props: *const AudioClientProperties) -> Hresult {
    if props.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's `AudioClientProperties`.
    let (cb_size, category) = unsafe { ((*props).cb_size, (*props).category) };
    if cb_size < core::mem::size_of::<AudioClientProperties>() as u32 {
        return E_INVALIDARG;
    }
    // SAFETY: our client.
    unsafe { shared(p) }.state.with(|st| st.category = category);
    S_OK
}

unsafe extern "system" fn get_buffer_size_limits(
    _: *mut c_void,
    fmt: *const u8,
    event_driven: i32,
    min_hns: *mut i64,
    max_hns: *mut i64,
) -> Hresult {
    if min_hns.is_null() || max_hns.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's format pointer.
    let Some(bytes) = (unsafe { format_bytes(fmt) }) else { return E_POINTER };
    match pwa::buffer_size_limits_hns(&bytes, event_driven != 0) {
        Ok((min, max)) => {
            // SAFETY: the caller's out parameters.
            unsafe {
                *min_hns = min;
                *max_hns = max;
            }
            S_OK
        }
        Err(e) => hr(e),
    }
}

// ----- IAudioClient3

unsafe extern "system" fn get_shared_mode_engine_period(
    _: *mut c_void,
    fmt: *const u8,
    default: *mut u32,
    fundamental: *mut u32,
    minimum: *mut u32,
    maximum: *mut u32,
) -> Hresult {
    if fmt.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: the caller's format: its rate is at bytes 4..8.
    let rate = unsafe { (fmt.add(4) as *const u32).read_unaligned() };
    let period = pwa::period_frames(rate);
    for out in [default, fundamental, minimum, maximum] {
        if !out.is_null() {
            // SAFETY: the caller's out parameters.
            unsafe { *out = period };
        }
    }
    S_OK
}

unsafe extern "system" fn get_current_shared_mode_engine_period(
    _: *mut c_void,
    fmt: *mut *mut u8,
    period: *mut u32,
) -> Hresult {
    if fmt.is_null() || period.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's out parameters.
    unsafe {
        *fmt = mix_block();
        *period = pwa::period_frames(pwa::MIX_RATE);
    }
    S_OK
}

// ----- the services

const RENDER_IIDS: &[Guid] = &[IID_IUNKNOWN, IID_IAUDIO_RENDER_CLIENT];
static RENDER_VTBL: Vtbl<5> = Vtbl([
    query::<Arc<Shared>> as *const c_void,
    add_ref::<Arc<Shared>> as *const c_void,
    release::<Arc<Shared>> as *const c_void,
    render_get_buffer as *const c_void,
    render_release_buffer as *const c_void,
]);

const CLOCK_IIDS: &[Guid] = &[IID_IUNKNOWN, IID_IAUDIO_CLOCK];
static CLOCK_VTBL: Vtbl<6> = Vtbl([
    clock_query as *const c_void,
    add_ref::<Arc<Shared>> as *const c_void,
    release::<Arc<Shared>> as *const c_void,
    clock_frequency as *const c_void,
    clock_position as *const c_void,
    clock_characteristics as *const c_void,
]);

/// `IAudioClock2` tear-off on the clock (slot 3 `GetDevicePosition`).
struct Clock2 {
    clock: *mut c_void,
}

impl Drop for Clock2 {
    fn drop(&mut self) {
        // SAFETY: the reference on the clock this tear-off held.
        unsafe { release::<Arc<Shared>>(self.clock) };
    }
}

const CLOCK2_IIDS: &[Guid] = &[IID_IAUDIO_CLOCK2];
static CLOCK2_VTBL: Vtbl<4> = Vtbl([
    clock2_query as *const c_void,
    add_ref::<Clock2> as *const c_void,
    release::<Clock2> as *const c_void,
    clock2_device_position as *const c_void,
]);

unsafe extern "system" fn clock_query(p: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hresult {
    // SAFETY: the caller's pointers; `p` is our clock.
    unsafe {
        if !out.is_null() && !iid.is_null() && iid.read_unaligned() == IID_IAUDIO_CLOCK2 {
            add_ref::<Arc<Shared>>(p);
            *out = new_object(&CLOCK2_VTBL, CLOCK2_IIDS, Clock2 { clock: p });
            return S_OK;
        }
        query::<Arc<Shared>>(p, iid, out)
    }
}

unsafe extern "system" fn clock2_query(p: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hresult {
    // SAFETY: the caller's pointers; `p` is our tear-off.
    unsafe {
        if !out.is_null() && !iid.is_null() && iid.read_unaligned() == IID_IAUDIO_CLOCK2 {
            return query::<Clock2>(p, iid, out);
        }
        clock_query(data::<Clock2>(p).clock, iid, out)
    }
}

unsafe extern "system" fn clock2_device_position(p: *mut c_void, position: *mut u64, qpc: *mut u64) -> Hresult {
    if position.is_null() {
        return E_POINTER;
    }
    // SAFETY: our tear-off; its clock's data is the client's.
    let sh = unsafe { service_shared(data::<Clock2>(p).clock) };
    let frames = sh.state.with(|st| st.stream.as_ref().map_or(0, WasapiEngine::device_position_frames));
    // SAFETY: the caller's out parameters.
    unsafe {
        *position = frames;
        if !qpc.is_null() {
            *qpc = qpc_hns();
        }
    }
    S_OK
}

const SESSION_IIDS: &[Guid] = &[IID_IUNKNOWN, IID_IAUDIO_SESSION_CONTROL];
static SESSION_VTBL: Vtbl<12> = Vtbl([
    query::<Arc<Shared>> as *const c_void,
    add_ref::<Arc<Shared>> as *const c_void,
    release::<Arc<Shared>> as *const c_void,
    session_state as *const c_void,
    session_get_display_name as *const c_void,
    session_set_display_name as *const c_void,
    session_get_icon_path as *const c_void,
    session_set_icon_path as *const c_void,
    session_get_grouping_param as *const c_void,
    session_set_grouping_param as *const c_void,
    session_register as *const c_void,
    session_unregister as *const c_void,
]);

const VOLUME_IIDS: &[Guid] = &[IID_IUNKNOWN, IID_ISIMPLE_AUDIO_VOLUME];
static VOLUME_VTBL: Vtbl<7> = Vtbl([
    query::<Arc<Shared>> as *const c_void,
    add_ref::<Arc<Shared>> as *const c_void,
    release::<Arc<Shared>> as *const c_void,
    volume_set_master as *const c_void,
    volume_get_master as *const c_void,
    volume_set_mute as *const c_void,
    volume_get_mute as *const c_void,
]);

const STREAM_VOLUME_IIDS: &[Guid] = &[IID_IUNKNOWN, IID_IAUDIO_STREAM_VOLUME];
static STREAM_VOLUME_VTBL: Vtbl<8> = Vtbl([
    query::<Arc<Shared>> as *const c_void,
    add_ref::<Arc<Shared>> as *const c_void,
    release::<Arc<Shared>> as *const c_void,
    stream_volume_channel_count as *const c_void,
    stream_volume_set_channel as *const c_void,
    stream_volume_get_channel as *const c_void,
    stream_volume_set_all as *const c_void,
    stream_volume_get_all as *const c_void,
]);

fn new_service(index: usize, sh: Arc<Shared>) -> *mut c_void {
    match index {
        SERVICE_RENDER => new_object(&RENDER_VTBL, RENDER_IIDS, sh),
        SERVICE_CLOCK => new_object(&CLOCK_VTBL, CLOCK_IIDS, sh),
        SERVICE_SESSION => new_object(&SESSION_VTBL, SESSION_IIDS, sh),
        SERVICE_VOLUME => new_object(&VOLUME_VTBL, VOLUME_IIDS, sh),
        _ => new_object(&STREAM_VOLUME_VTBL, STREAM_VOLUME_IIDS, sh),
    }
}

/// # Safety
/// `o` is our service object of kind `index`; the caller's pointers.
unsafe fn service_query(index: usize, o: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hresult {
    // SAFETY: (caller) every service's data is an `Arc<Shared>`; index 1 is the clock.
    unsafe { if index == SERVICE_CLOCK { clock_query(o, iid, out) } else { query::<Arc<Shared>>(o, iid, out) } }
}

/// # Safety
/// `p` is one of our service objects.
unsafe fn service_shared<'a>(p: *mut c_void) -> &'a Arc<Shared> {
    // SAFETY: (caller).
    unsafe { data::<Arc<Shared>>(p) }
}

// ----- IAudioRenderClient

unsafe extern "system" fn render_get_buffer(p: *mut c_void, frames: u32, out: *mut *mut u8) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's out parameter; our service.
    unsafe { *out = core::ptr::null_mut() };
    let sh = unsafe { service_shared(p) };
    sh.state.with(|st| {
        let Some(s) = st.stream.as_mut() else { return hr(pwa::AUDCLNT_E_NOT_INITIALIZED) };
        match s.get_buffer(frames) {
            Ok(true) => {
                // SAFETY: the caller's out parameter; scratch holds the whole buffer.
                unsafe { *out = st.scratch.as_mut_ptr() };
                S_OK
            }
            Ok(false) => S_OK,
            Err(e) => hr(e),
        }
    })
}

unsafe extern "system" fn render_release_buffer(p: *mut c_void, frames: u32, flags: u32) -> Hresult {
    // SAFETY: our service.
    let sh = unsafe { service_shared(p) };
    sh.state.with(|st| {
        let State { stream, scratch, ring, .. } = st;
        let Some(s) = stream.as_mut() else { return hr(pwa::AUDCLNT_E_NOT_INITIALIZED) };
        match s.release_buffer(frames, flags, scratch, ring) {
            Ok(()) => S_OK,
            Err(e) => hr(e),
        }
    })
}

// ----- IAudioClock

unsafe extern "system" fn clock_frequency(p: *mut c_void, out: *mut u64) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: our service.
    let sh = unsafe { service_shared(p) };
    let f = sh.state.with(|st| st.stream.as_ref().map_or(0, WasapiEngine::clock_frequency));
    // SAFETY: the caller's out parameter.
    unsafe { *out = f };
    S_OK
}

/// The performance counter in 100 ns units.
fn qpc_hns() -> u64 {
    let (mut c, mut f) = (0i64, 0i64);
    // SAFETY: locals.
    unsafe {
        QueryPerformanceCounter(&mut c);
        QueryPerformanceFrequency(&mut f);
    }
    if f <= 0 { 0 } else { (c as i128 * 10_000_000 / f as i128) as u64 }
}

unsafe extern "system" fn clock_position(p: *mut c_void, position: *mut u64, qpc: *mut u64) -> Hresult {
    if position.is_null() {
        return E_POINTER;
    }
    // SAFETY: our service.
    let sh = unsafe { service_shared(p) };
    let pos = sh.state.with(|st| st.stream.as_ref().map_or(0, WasapiEngine::clock_position_bytes));
    // SAFETY: the caller's out parameters.
    unsafe {
        *position = pos;
        if !qpc.is_null() {
            *qpc = qpc_hns();
        }
    }
    S_OK
}

unsafe extern "system" fn clock_characteristics(_: *mut c_void, out: *mut u32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's out parameter.
    unsafe { *out = pwa::AUDIOCLOCK_CHARACTERISTIC_FIXED_FREQ };
    S_OK
}

// ----- IAudioSessionControl

/// Read a NUL-terminated UTF-16 string from the caller into a `String`.
///
/// # Safety
/// `p` is null or a NUL-terminated UTF-16 string.
unsafe fn read_wide(p: *const u16) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let mut n = 0usize;
    // SAFETY: (caller) bounded scan of NUL-terminated UTF-16 string.
    unsafe {
        while *p.add(n) != 0 && n < 1024 {
            n += 1;
        }
        let slice = core::slice::from_raw_parts(p, n);
        Some(String::from_utf16_lossy(slice))
    }
}

unsafe extern "system" fn session_state(p: *mut c_void, out: *mut u32) -> Hresult {
    if out.is_null() {
        return hr(poly_kernelbase::wasapi::RPC_X_NULL_REF_POINTER);
    }
    // SAFETY: our service.
    let sh = unsafe { service_shared(p) };
    let running = sh.state.with(|st| st.stream.as_ref().is_some_and(WasapiEngine::running));
    // SAFETY: the caller's out parameter.
    unsafe { *out = if running { pwa::SESSION_ACTIVE } else { pwa::SESSION_INACTIVE } };
    S_OK
}

unsafe extern "system" fn session_get_display_name(p: *mut c_void, out: *mut *mut u16) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: our service.
    let name = unsafe { service_shared(p) }.state.with(|st| alloc_wide(&st.display_name));
    // SAFETY: the caller's out parameter.
    unsafe { *out = name };
    if name.is_null() { E_OUTOFMEMORY } else { S_OK }
}

unsafe extern "system" fn session_set_display_name(p: *mut c_void, value: *const u16, _ctx: *const Guid) -> Hresult {
    // SAFETY: the caller's wide string.
    let Some(name) = (unsafe { read_wide(value) }) else { return E_POINTER };
    // SAFETY: our service.
    unsafe { service_shared(p) }.state.with(|st| st.display_name = name);
    S_OK
}

unsafe extern "system" fn session_get_icon_path(p: *mut c_void, out: *mut *mut u16) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: our service.
    let path = unsafe { service_shared(p) }.state.with(|st| alloc_wide(&st.icon_path));
    // SAFETY: the caller's out parameter.
    unsafe { *out = path };
    if path.is_null() { E_OUTOFMEMORY } else { S_OK }
}

unsafe extern "system" fn session_set_icon_path(p: *mut c_void, value: *const u16, _ctx: *const Guid) -> Hresult {
    // SAFETY: the caller's wide string.
    let Some(path) = (unsafe { read_wide(value) }) else { return E_POINTER };
    // SAFETY: our service.
    unsafe { service_shared(p) }.state.with(|st| st.icon_path = path);
    S_OK
}

unsafe extern "system" fn session_get_grouping_param(p: *mut c_void, out: *mut Guid) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: our service.
    let g = unsafe { service_shared(p) }.state.with(|st| st.grouping_param);
    // SAFETY: the caller's out parameter.
    unsafe { out.write_unaligned(g) };
    S_OK
}

unsafe extern "system" fn session_set_grouping_param(p: *mut c_void, value: *const Guid, _ctx: *const Guid) -> Hresult {
    if value.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's GUID pointer and our service.
    let g = unsafe { value.read_unaligned() };
    // SAFETY: our service.
    unsafe { service_shared(p) }.state.with(|st| st.grouping_param = g);
    S_OK
}

unsafe extern "system" fn session_register(p: *mut c_void, events: *mut c_void) -> Hresult {
    // SAFETY: our service.
    let sh = unsafe { service_shared(p) };
    let r = sh.state.with(|st| st.sessions.register(events as usize));
    if r == pwa::S_OK {
        // SAFETY: the caller's object; each registration holds a reference.
        unsafe { foreign_add_ref(events) };
    }
    hr(r)
}

unsafe extern "system" fn session_unregister(p: *mut c_void, events: *mut c_void) -> Hresult {
    // SAFETY: our service.
    let sh = unsafe { service_shared(p) };
    match sh.state.with(|st| st.sessions.unregister(events as usize)) {
        Ok(_) => {
            // SAFETY: the reference of that registration.
            unsafe { foreign_release(events) };
            S_OK
        }
        Err(e) => hr(e),
    }
}

// ----- ISimpleAudioVolume

unsafe extern "system" fn volume_set_master(p: *mut c_void, level: f32, ctx: *const Guid) -> Hresult {
    // SAFETY: the caller's optional GUID pointer.
    let context = if ctx.is_null() { GUID_NULL } else { unsafe { ctx.read_unaligned() } };
    // SAFETY: our service.
    let sh = unsafe { service_shared(p) };
    let r = sh.state.with(|st| {
        let Some(s) = st.stream.as_mut() else { return hr(pwa::AUDCLNT_E_NOT_INITIALIZED) };
        if let Err(e) = s.volume.set_master_volume(level) {
            return hr(e);
        }
        let mute = i32::from(s.volume.mute());
        apply_volume(st);
        st.notes.push(SessionNote::Volume { level, mute, context });
        S_OK
    });
    if r == S_OK {
        sh.poke();
    }
    r
}

unsafe extern "system" fn volume_get_master(p: *mut c_void, out: *mut f32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: our service.
    let level = unsafe { service_shared(p) }.state.with(|st| st.stream.as_ref().map(|s| s.volume.master_volume()));
    let Some(level) = level else { return hr(pwa::AUDCLNT_E_NOT_INITIALIZED) };
    // SAFETY: the caller's out parameter.
    unsafe { *out = level };
    S_OK
}

unsafe extern "system" fn volume_set_mute(p: *mut c_void, mute: i32, ctx: *const Guid) -> Hresult {
    // SAFETY: the caller's optional GUID pointer.
    let context = if ctx.is_null() { GUID_NULL } else { unsafe { ctx.read_unaligned() } };
    // SAFETY: our service.
    let sh = unsafe { service_shared(p) };
    let r = sh.state.with(|st| {
        let Some(s) = st.stream.as_mut() else { return hr(pwa::AUDCLNT_E_NOT_INITIALIZED) };
        let muted = mute != 0;
        s.volume.set_mute(muted);
        let level = s.volume.master_volume();
        apply_volume(st);
        st.notes.push(SessionNote::Volume { level, mute: i32::from(muted), context });
        S_OK
    });
    if r == S_OK {
        sh.poke();
    }
    r
}

unsafe extern "system" fn volume_get_mute(p: *mut c_void, out: *mut i32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: our service.
    let muted = unsafe { service_shared(p) }.state.with(|st| st.stream.as_ref().map(|s| i32::from(s.volume.mute())));
    let Some(muted) = muted else { return hr(pwa::AUDCLNT_E_NOT_INITIALIZED) };
    // SAFETY: the caller's out parameter.
    unsafe { *out = muted };
    S_OK
}

// ----- IAudioStreamVolume

unsafe extern "system" fn stream_volume_channel_count(p: *mut c_void, out: *mut u32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: our service.
    let count = unsafe { service_shared(p) }.state.with(|st| st.stream.as_ref().map(|s| s.volume.channel_count()));
    let Some(count) = count else { return hr(pwa::AUDCLNT_E_NOT_INITIALIZED) };
    // SAFETY: the caller's out parameter.
    unsafe { *out = count };
    S_OK
}

unsafe extern "system" fn stream_volume_set_channel(p: *mut c_void, index: u32, level: f32) -> Hresult {
    // SAFETY: our service.
    let sh = unsafe { service_shared(p) };
    sh.state.with(|st| {
        let Some(s) = st.stream.as_mut() else { return hr(pwa::AUDCLNT_E_NOT_INITIALIZED) };
        if let Err(e) = s.volume.set_channel_volume(index, level) {
            return hr(e);
        }
        apply_volume(st);
        S_OK
    })
}

unsafe extern "system" fn stream_volume_get_channel(p: *mut c_void, index: u32, out: *mut f32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: our service.
    let r = unsafe { service_shared(p) }.state.with(|st| {
        let Some(s) = st.stream.as_ref() else { return Err(pwa::AUDCLNT_E_NOT_INITIALIZED) };
        s.volume.channel_volume(index)
    });
    match r {
        Ok(level) => {
            // SAFETY: the caller's out parameter.
            unsafe { *out = level };
            S_OK
        }
        Err(e) => hr(e),
    }
}

unsafe extern "system" fn stream_volume_set_all(p: *mut c_void, count: u32, levels: *const f32) -> Hresult {
    if levels.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's array of `count` floats.
    let slice = unsafe { core::slice::from_raw_parts(levels, count as usize) };
    // SAFETY: our service.
    let sh = unsafe { service_shared(p) };
    sh.state.with(|st| {
        let Some(s) = st.stream.as_mut() else { return hr(pwa::AUDCLNT_E_NOT_INITIALIZED) };
        if let Err(e) = s.volume.set_all_volumes(slice) {
            return hr(e);
        }
        apply_volume(st);
        S_OK
    })
}

unsafe extern "system" fn stream_volume_get_all(p: *mut c_void, count: u32, out: *mut f32) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: the caller's output slice of `count` floats.
    let slice = unsafe { core::slice::from_raw_parts_mut(out, count as usize) };
    // SAFETY: our service.
    let sh = unsafe { service_shared(p) };
    sh.state.with(|st| {
        let Some(s) = st.stream.as_ref() else { return hr(pwa::AUDCLNT_E_NOT_INITIALIZED) };
        match s.volume.all_volumes(slice) {
            Ok(()) => S_OK,
            Err(e) => hr(e),
        }
    })
}

// ----- the engine

/// `IAudioSessionEvents::OnSimpleVolumeChanged` (slot 5).
///
/// # Safety
/// `sink` is a live `IAudioSessionEvents` we hold a reference to.
unsafe fn on_simple_volume_changed(sink: *mut c_void, level: f32, mute: i32, context: &Guid) {
    // SAFETY: (caller).
    unsafe {
        let vtbl = *(sink as *const *const usize);
        let f: unsafe extern "system" fn(*mut c_void, f32, i32, *const Guid) -> Hresult =
            core::mem::transmute(*vtbl.add(5));
        f(sink, level, mute, context);
    }
}

/// `IAudioSessionEvents::OnStateChanged` (slot 8).
///
/// # Safety
/// `sink` is a live `IAudioSessionEvents` we hold a reference to.
unsafe fn on_state_changed(sink: *mut c_void, state: u32) {
    // SAFETY: (caller).
    unsafe {
        let vtbl = *(sink as *const *const usize);
        let f: unsafe extern "system" fn(*mut c_void, u32) -> Hresult = core::mem::transmute(*vtbl.add(8));
        f(sink, state);
    }
}

unsafe extern "system" fn engine(param: *mut c_void) -> u32 {
    // SAFETY: the reference `setup` made for the engine.
    let sh: Arc<Shared> = unsafe { Arc::from_raw(param as *const Shared) };
    loop {
        let mut notes: Vec<(usize, SessionNote)> = Vec::new();
        let mut event = None;
        let step = sh.state.with(|st| {
            if st.dead {
                return None;
            }
            for note in core::mem::take(&mut st.notes) {
                for &sink in &st.sessions.list {
                    // SAFETY: a registered sink; a reference for the call.
                    unsafe { foreign_add_ref(sink as *mut c_void) };
                    let copy = match note {
                        SessionNote::State(s) => SessionNote::State(s),
                        SessionNote::Volume { level, mute, context } => SessionNote::Volume { level, mute, context },
                    };
                    notes.push((sink, copy));
                }
            }
            let mut stream = st.stream.take()?;
            let running = stream.running();
            let mut wait_ms = INFINITE;
            if running {
                let now = qpc_hns();
                if now >= st.next_tick && now >= st.last_tick + MIN_SPACING_HNS {
                    if now - st.next_tick > MAX_OWED_PERIODS * PERIOD_HNS {
                        st.next_tick = now;
                        st.restarts += 1;
                    }
                    st.next_tick += PERIOD_HNS;
                    st.last_tick = now;
                    event = tick(&mut stream, st);
                }
                let due = st.next_tick.max(st.last_tick + MIN_SPACING_HNS);
                wait_ms = (due.saturating_sub(qpc_hns()) / 10_000 + 1) as u32;
            }
            st.stream = Some(stream);
            Some(wait_ms)
        });
        for (sink, note) in notes {
            // SAFETY: the reference taken above.
            unsafe {
                match note {
                    SessionNote::State(state) => on_state_changed(sink as *mut c_void, state),
                    SessionNote::Volume { level, mute, context } => {
                        on_simple_volume_changed(sink as *mut c_void, level, mute, &context);
                    }
                }
                foreign_release(sink as *mut c_void);
            }
        }
        if let Some(e) = event {
            // SAFETY: the application's event.
            unsafe { SetEvent(e as Handle) };
        }
        let Some(wait_ms) = step else { break };
        // SAFETY: our event.
        unsafe { WaitForSingleObject(sh.wake, wait_ms) };
    }
    let kernel = sh.state.with(|st| {
        if st.periods_fed > 0 {
            log_stats(st, "released");
        }
        st.kernel
    });
    // SAFETY: our handle.
    unsafe { polyaudio::NtClose(kernel) };
    0
}
