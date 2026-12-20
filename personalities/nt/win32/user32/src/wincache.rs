//! What `Window`, `Desktop` and `KeyboardState` answered, kept while the window state is
//! unchanged (ADR 0249).
//!
//! `IsWindow`, `IsZoomed`, `GetClientRect`, `MonitorFromWindow` and many more each asked the
//! kernel for the window's whole record; Chrome's UI thread does so hundreds of times while
//! switching tabs. `GetKeyState` and `GetKeyboardState` asked for the thread's whole key state;
//! Chrome asks for its modifiers many times for every key and mouse message it handles. The kernel maps a window-state page into the process on the first ask
//! (`Request::SharedPage`), whose first eight bytes are a generation it raises before every change
//! of the window manager. An answer is kept with the generation read *before* it was asked for,
//! and used again while the page shows that generation: any change since makes it ask again.
//! Answers are kept per thread, since they come in the thread's DPI units. A slot another thread
//! is using is passed by: the call then just asks the kernel.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use poly_win32k::proto::{Reply, Request};

/// The page's address: 0 not asked yet, 1 none (the kernel has no page), else the address.
static PAGE: AtomicU64 = AtomicU64::new(0);

const SLOTS: usize = 32;

/// What a kept reply answers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    Window(u64),
    Desktop,
    KeyboardState,
}

struct Entry {
    asked: Asked,
    tid: u32,
    generation: u64,
    reply: Reply,
}

struct Slot {
    busy: AtomicBool,
    entry: UnsafeCell<Option<Entry>>,
}

// SAFETY: `entry` is only touched by the thread that set `busy` (an acquire / release pair).
unsafe impl Sync for Slot {}

static CACHE: [Slot; SLOTS] = [const { Slot { busy: AtomicBool::new(false), entry: UnsafeCell::new(None) } }; SLOTS];

impl Slot {
    /// Run `f` on the entry unless another thread is in it.
    fn with<R>(&self, f: impl FnOnce(&mut Option<Entry>) -> R) -> Option<R> {
        if self.busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            return None;
        }
        // SAFETY: `busy` is ours until it is cleared below.
        let r = f(unsafe { &mut *self.entry.get() });
        self.busy.store(false, Ordering::Release);
        Some(r)
    }
}

/// The shared-page generation for `asked`, if the process has the page:
/// slot 0 = `Window` (offset 0), slot 1 = `KeyboardState` (offset 8), slot 2 = `Desktop` (offset 16).
fn generation(asked: Asked) -> Option<u64> {
    let mut page = PAGE.load(Ordering::Acquire);
    if page == 0 {
        page = match crate::call(Request::SharedPage {}) {
            // A 32-bit process cannot reach a page above its address space.
            Reply::Value { value } if value > 1 && value <= usize::MAX as u64 => value,
            _ => 1,
        };
        PAGE.store(page, Ordering::Release);
    }
    if page == 1 {
        return None;
    }
    let idx = match asked {
        Asked::Window(_) => 0usize,
        Asked::KeyboardState => 1,
        Asked::Desktop => 2,
    };
    // SAFETY: the kernel mapped the 4 KiB page there, read-only, for the life of the process;
    // its first 24 bytes are three aligned 64-bit counters `[window, key, desktop]`.
    let g = unsafe { (&*(page as *const [AtomicU64; 3]))[idx].load(Ordering::Acquire) };
    // Older kernels only populated slot 0; if slot 1/2 is still 0, fall back to slot 0.
    Some(if g != 0 {
        g
    } else {
        // SAFETY: slot 0 is always initialized to >= 1 when the page is mapped.
        unsafe { (&*(page as *const [AtomicU64; 3]))[0].load(Ordering::Acquire) }
    })
}

/// What `req` asks, if its reply can be kept: `Window` (the window's record), `Desktop` (the
/// screen, work area and DPI as the thread sees them) and `KeyboardState` (the thread's key state
/// as of the input messages it retrieved, which changes only with a change of the window manager:
/// a message retrieved, `SetKeyboardState`).
fn asked(req: &Request) -> Option<Asked> {
    match req {
        Request::Window { hwnd } => Some(Asked::Window(*hwnd)),
        Request::Desktop {} => Some(Asked::Desktop),
        Request::KeyboardState {} => Some(Asked::KeyboardState),
        _ => None,
    }
}

/// Whether `req` is answered from the cache.
pub fn cacheable(req: &Request) -> bool {
    asked(req).is_some()
}

/// The reply to `req` (one [`cacheable`] says yes to) as `fetch` gives it, from the cache while
/// the window state is unchanged.
pub fn reply(req: &Request, fetch: impl FnOnce() -> Reply) -> Reply {
    let Some(asked) = asked(req) else { return fetch() };
    let Some(generation) = generation(asked) else { return fetch() };
    // SAFETY: no preconditions.
    let tid = unsafe { crate::GetCurrentThreadId() };
    let h = match asked {
        Asked::Window(hwnd) => hwnd as usize,
        Asked::Desktop => 0,
        Asked::KeyboardState => 1,
    };
    let slot = &CACHE[(h ^ (h >> 16) ^ (tid as usize).wrapping_mul(0x9E37)) % SLOTS];
    let hit = slot.with(|e| match e {
        Some(e) if e.asked == asked && e.tid == tid && e.generation == generation => Some(e.reply.clone()),
        _ => None,
    });
    if let Some(Some(r)) = hit {
        return r;
    }
    let r = fetch();
    // Failures of the call itself (a full buffer, a refused request) are not kept.
    if !matches!(r, Reply::Error { code } if code == crate::ERROR_INVALID_PARAMETER) {
        slot.with(|e| *e = Some(Entry { asked, tid, generation, reply: r.clone() }));
    }
    r
}

/// Read a single virtual-key state byte from the cached `KeyboardState` reply without
/// cloning the 256-byte `Vec<u8>` on every `GetKeyState` hit.
pub fn key_byte(vk: usize, fetch: impl FnOnce() -> Reply) -> u8 {
    let Some(generation) = generation(Asked::KeyboardState) else {
        return match fetch() {
            Reply::Keys { keys } => keys.get(vk).copied().unwrap_or(0),
            _ => 0,
        };
    };
    // SAFETY: no preconditions.
    let tid = unsafe { crate::GetCurrentThreadId() };
    let slot = &CACHE[(1usize ^ (tid as usize).wrapping_mul(0x9E37)) % SLOTS];
    let hit = slot.with(|e| match e {
        Some(Entry { asked: Asked::KeyboardState, tid: t, generation: g, reply: Reply::Keys { keys } })
            if *t == tid && *g == generation =>
        {
            Some(keys.get(vk).copied().unwrap_or(0))
        }
        _ => None,
    });
    if let Some(Some(b)) = hit {
        return b;
    }
    let r = fetch();
    let b = match &r {
        Reply::Keys { keys } => keys.get(vk).copied().unwrap_or(0),
        _ => 0,
    };
    if !matches!(r, Reply::Error { code } if code == crate::ERROR_INVALID_PARAMETER) {
        slot.with(|e| *e = Some(Entry { asked: Asked::KeyboardState, tid, generation, reply: r }));
    }
    b
}
