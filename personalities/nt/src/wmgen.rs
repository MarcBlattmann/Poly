//! The window manager behind split generations (ADR 0249).
//!
//! `user32` keeps what `Window`, `KeyboardState` and `Desktop` answered and uses them again while
//! the corresponding counter in the shared window-state page has not moved:
//! - [`GEN_WINDOW`] (offset 0): window records (rects, styles, hierarchy, text, class, DPI)
//! - [`GEN_KEY`] (offset 8): thread/synchronous keyboard state (input retrieval, `SetKeyboardState`, `AttachInput`)
//! - [`GEN_DESKTOP`] (offset 16): screen, work area, and display DPI
//!
//! Splitting the counters ensures message-queue traffic (`Peek`, `Post`, `QueueStatus`, timers)
//! never invalidates cached window or desktop records, and window mutations never drop cached
//! keyboard state.

use poly_win32k::wm::Wm;

/// Window records changed (shared page offset 0).
pub const GEN_WINDOW: u8 = 1 << 0;
/// Synchronous/thread keyboard state changed (shared page offset 8).
pub const GEN_KEY: u8 = 1 << 1;
/// Desktop metrics / display / DPI changed (shared page offset 16).
pub const GEN_DESKTOP: u8 = 1 << 2;
/// All three generations.
pub const GEN_ALL: u8 = GEN_WINDOW | GEN_KEY | GEN_DESKTOP;

/// The window manager and the hook that announces its changes.
pub struct Tracked {
    wm: Wm,
    changed: fn(u8),
}

fn nothing(_: u8) {}

impl Tracked {
    pub fn new(wm: Wm) -> Tracked {
        Tracked { wm, changed: nothing }
    }

    /// What runs before every change (the kernel raises the masked window-state generations).
    pub fn set_hook(&mut self, changed: fn(u8)) {
        self.changed = changed;
    }

    /// The window manager, to change it: raises all three generations first.
    pub fn mutate(&mut self) -> &mut Wm {
        (self.changed)(GEN_ALL);
        &mut self.wm
    }

    /// The window manager, to change only the domains in `mask` (`GEN_*`).
    /// Raises the masked generations first (and none when `mask == 0`, e.g. pure
    /// queue/timer operations that affect no cached `Window`, `KeyboardState`, or `Desktop` reply).
    pub fn mutate_mask(&mut self, mask: u8) -> &mut Wm {
        if mask != 0 {
            (self.changed)(mask);
        }
        &mut self.wm
    }
}

impl Default for Tracked {
    fn default() -> Tracked {
        Tracked::new(Wm::default())
    }
}

impl core::ops::Deref for Tracked {
    type Target = Wm;

    fn deref(&self) -> &Wm {
        &self.wm
    }
}

impl core::fmt::Debug for Tracked {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Tracked").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::sync::atomic::{AtomicU64, Ordering};

    static WINDOW_BUMPS: AtomicU64 = AtomicU64::new(0);
    static KEY_BUMPS: AtomicU64 = AtomicU64::new(0);
    static DESKTOP_BUMPS: AtomicU64 = AtomicU64::new(0);

    fn bump(mask: u8) {
        if mask & GEN_WINDOW != 0 {
            WINDOW_BUMPS.fetch_add(1, Ordering::SeqCst);
        }
        if mask & GEN_KEY != 0 {
            KEY_BUMPS.fetch_add(1, Ordering::SeqCst);
        }
        if mask & GEN_DESKTOP != 0 {
            DESKTOP_BUMPS.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_change_raises_the_generation_first_and_a_read_does_not() {
        let mut t = Tracked::default();
        t.set_hook(bump);
        let (w0, k0, d0) = (
            WINDOW_BUMPS.load(Ordering::SeqCst),
            KEY_BUMPS.load(Ordering::SeqCst),
            DESKTOP_BUMPS.load(Ordering::SeqCst),
        );
        let _ = t.info(0x10010);
        let _ = t.is_window(0x10010);
        assert_eq!(WINDOW_BUMPS.load(Ordering::SeqCst), w0, "reads");
        let _ = t.mutate_mask(0);
        assert_eq!(
            (
                WINDOW_BUMPS.load(Ordering::SeqCst),
                KEY_BUMPS.load(Ordering::SeqCst),
                DESKTOP_BUMPS.load(Ordering::SeqCst)
            ),
            (w0, k0, d0),
            "mask 0 bumps nothing"
        );
        let _ = t.mutate_mask(GEN_KEY);
        assert_eq!(
            (
                WINDOW_BUMPS.load(Ordering::SeqCst),
                KEY_BUMPS.load(Ordering::SeqCst),
                DESKTOP_BUMPS.load(Ordering::SeqCst)
            ),
            (w0, k0 + 1, d0),
            "GEN_KEY bumps only key generation"
        );
        let _ = t.mutate();
        assert_eq!(
            (
                WINDOW_BUMPS.load(Ordering::SeqCst),
                KEY_BUMPS.load(Ordering::SeqCst),
                DESKTOP_BUMPS.load(Ordering::SeqCst)
            ),
            (w0 + 1, k0 + 2, d0 + 1),
            "mutate bumps all"
        );
    }
}
