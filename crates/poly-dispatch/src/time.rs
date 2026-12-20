//! Monotonic and wall-clock deadline arithmetic (`dispatch_time`,
//! `dispatch_walltime`).
//!
//! A `dispatch_time_t` (`u64`) encodes one of four domains:
//!
//! - [`DISPATCH_TIME_NOW`] (`0`): immediate deadline.
//! - [`DISPATCH_TIME_FOREVER`] (`u64::MAX`): infinite deadline.
//! - `1 .. WALLTIME_MASK`: monotonic clock ticks (in `Timebase` units).
//! - `WALLTIME_MASK .. u64::MAX`: wall-clock timestamp with bit 63 set; the
//!   low 63 bits hold nanoseconds since the Unix epoch (`0 .. (1 << 63) - 1`).

/// Immediate deadline.
pub const DISPATCH_TIME_NOW: u64 = 0;

/// Infinite deadline (never expires).
pub const DISPATCH_TIME_FOREVER: u64 = u64::MAX;

/// Nanoseconds per second.
pub const NSEC_PER_SEC: u64 = 1_000_000_000;

/// Nanoseconds per millisecond.
pub const NSEC_PER_MSEC: u64 = 1_000_000;

/// Microseconds per second.
pub const USEC_PER_SEC: u64 = 1_000_000;

/// Nanoseconds per microsecond.
pub const NSEC_PER_USEC: u64 = 1_000;

/// Bit 63 marks a wall-clock `dispatch_time_t` (except [`DISPATCH_TIME_FOREVER`]).
pub const WALLTIME_MASK: u64 = 1 << 63;

/// Maximum representable wall-clock nanoseconds (`(1 << 63) - 2`).
///
/// `(1 << 63) - 1` combined with `WALLTIME_MASK` equals `u64::MAX`
/// ([`DISPATCH_TIME_FOREVER`]), so values at or above `(1 << 63) - 1`
/// saturate to [`DISPATCH_TIME_FOREVER`].
const WALLTIME_MAX_NS: u64 = (WALLTIME_MASK - 1) - 1;

/// Mach timebase conversion ratio: `nanoseconds = ticks * numer / denom`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timebase {
    /// Numerator of the tick-to-nanosecond ratio.
    pub numer: u32,
    /// Denominator of the tick-to-nanosecond ratio.
    pub denom: u32,
}

impl Timebase {
    /// 1:1 nanosecond timebase.
    pub const NSEC: Self = Self { numer: 1, denom: 1 };

    /// Returns `(numer, denom)` with zero components normalized to `1`.
    #[inline]
    const fn normalized(self) -> (u128, u128) {
        let numer = if self.numer == 0 { 1 } else { self.numer as u128 };
        let denom = if self.denom == 0 { 1 } else { self.denom as u128 };
        (numer, denom)
    }

    /// Converts monotonic ticks to nanoseconds, saturating at `u64::MAX`.
    pub const fn ticks_to_ns(self, ticks: u64) -> u64 {
        let (numer, denom) = self.normalized();
        let ns = (ticks as u128) * numer / denom;
        if ns > u64::MAX as u128 { u64::MAX } else { ns as u64 }
    }

    /// Converts nanoseconds to monotonic ticks, saturating at `u64::MAX`.
    pub const fn ns_to_ticks(self, ns: u64) -> u64 {
        let (numer, denom) = self.normalized();
        let ticks = (ns as u128) * denom / numer;
        if ticks > u64::MAX as u128 { u64::MAX } else { ticks as u64 }
    }
}

/// Encodes a signed nanosecond count since the Unix epoch into a wall-clock
/// `dispatch_time_t`.
///
/// Negative values clamp to epoch `0` (`WALLTIME_MASK`); values exceeding the
/// 63-bit representable range saturate to [`DISPATCH_TIME_FOREVER`].
#[inline]
fn encode_walltime(target_ns: i128) -> u64 {
    if target_ns <= 0 {
        WALLTIME_MASK
    } else if target_ns > WALLTIME_MAX_NS as i128 {
        DISPATCH_TIME_FOREVER
    } else {
        WALLTIME_MASK | (target_ns as u64)
    }
}

/// Returns `true` if `t` represents a wall-clock timestamp (bit 63 set and not
/// [`DISPATCH_TIME_FOREVER`]).
#[inline]
pub const fn is_walltime(t: u64) -> bool {
    t != DISPATCH_TIME_FOREVER && (t & WALLTIME_MASK) != 0
}

/// Extracts the wall-clock nanoseconds since the Unix epoch if `t` is a
/// wall-clock timestamp, or `None` otherwise.
#[inline]
pub const fn walltime_ns(t: u64) -> Option<u64> {
    if is_walltime(t) { Some(t & !WALLTIME_MASK) } else { None }
}

/// Computes a new `dispatch_time_t` offset by `delta_ns` nanoseconds from
/// `when`.
///
/// - [`DISPATCH_TIME_FOREVER`] always stays [`DISPATCH_TIME_FOREVER`].
/// - Wall-clock inputs remain in the wall-clock domain and saturate to
///   [`DISPATCH_TIME_FOREVER`] on overflow (clamping to epoch `0` on underflow).
/// - [`DISPATCH_TIME_NOW`] samples `now_ticks()`, clamped to `>= 1` and below
///   `WALLTIME_MASK`.
/// - Monotonic overflow (or reaching `WALLTIME_MASK`) saturates to
///   [`DISPATCH_TIME_FOREVER`]; underflow below `1` clamps to `1`.
pub fn dispatch_time(when: u64, delta_ns: i64, now_ticks: impl FnOnce() -> u64, tb: Timebase) -> u64 {
    if when == DISPATCH_TIME_FOREVER {
        return DISPATCH_TIME_FOREVER;
    }

    if let Some(base_wall_ns) = walltime_ns(when) {
        if delta_ns == 0 {
            return when;
        }
        let target = (base_wall_ns as i128) + (delta_ns as i128);
        return encode_walltime(target);
    }

    let base = if when == DISPATCH_TIME_NOW {
        let now = now_ticks();
        if now == 0 {
            1
        } else if now >= WALLTIME_MASK {
            WALLTIME_MASK - 1
        } else {
            now
        }
    } else {
        when
    };

    if delta_ns == 0 {
        return base;
    }

    let (numer, denom) = tb.normalized();
    let delta_ticks = (delta_ns as i128) * (denom as i128) / (numer as i128);
    let result = (base as i128) + delta_ticks;

    if result >= WALLTIME_MASK as i128 {
        DISPATCH_TIME_FOREVER
    } else if result < 1 {
        1
    } else {
        result as u64
    }
}

/// Creates a wall-clock `dispatch_time_t` from an optional `(tv_sec, tv_nsec)`
/// pair (or `now_wall_ns()` when `None`) plus `delta_ns` nanoseconds.
pub fn dispatch_walltime(when_sec_nsec: Option<(i64, i64)>, delta_ns: i64, now_wall_ns: impl FnOnce() -> i128) -> u64 {
    let base_ns: i128 = match when_sec_nsec {
        Some((sec, nsec)) => (sec as i128) * (NSEC_PER_SEC as i128) + (nsec as i128),
        None => now_wall_ns(),
    };
    let target_ns = base_ns.saturating_add(delta_ns as i128);
    encode_walltime(target_ns)
}

/// Computes the remaining nanoseconds until `deadline`, relative to `now_ticks`
/// (for monotonic deadlines) or `now_wall_ns` (for wall-clock deadlines).
///
/// - Returns `None` for [`DISPATCH_TIME_FOREVER`].
/// - Returns `Some(0)` for [`DISPATCH_TIME_NOW`] or an already-expired deadline.
/// - Returns `Some(ns)` otherwise.
pub fn remaining_ns(deadline: u64, now_ticks: u64, now_wall_ns: u64, tb: Timebase) -> Option<u64> {
    if deadline == DISPATCH_TIME_FOREVER {
        return None;
    }
    if deadline == DISPATCH_TIME_NOW {
        return Some(0);
    }
    if let Some(target_wall_ns) = walltime_ns(deadline) {
        return Some(target_wall_ns.saturating_sub(now_wall_ns));
    }
    if deadline <= now_ticks {
        return Some(0);
    }
    Some(tb.ticks_to_ns(deadline - now_ticks))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_spec() {
        assert_eq!(DISPATCH_TIME_NOW, 0);
        assert_eq!(DISPATCH_TIME_FOREVER, u64::MAX);
        assert_eq!(NSEC_PER_SEC, 1_000_000_000);
        assert_eq!(NSEC_PER_MSEC, 1_000_000);
        assert_eq!(USEC_PER_SEC, 1_000_000);
        assert_eq!(WALLTIME_MASK, 1 << 63);
    }

    #[test]
    fn forever_is_absorbing() {
        let tb = Timebase::NSEC;
        assert_eq!(dispatch_time(DISPATCH_TIME_FOREVER, 0, || panic!("should not sample"), tb), DISPATCH_TIME_FOREVER);
        assert_eq!(
            dispatch_time(DISPATCH_TIME_FOREVER, 1_000, || panic!("should not sample"), tb),
            DISPATCH_TIME_FOREVER
        );
        assert_eq!(
            dispatch_time(DISPATCH_TIME_FOREVER, -1_000, || panic!("should not sample"), tb),
            DISPATCH_TIME_FOREVER
        );
        assert!(!is_walltime(DISPATCH_TIME_FOREVER));
        assert_eq!(walltime_ns(DISPATCH_TIME_FOREVER), None);
        assert_eq!(remaining_ns(DISPATCH_TIME_FOREVER, 100, 100, tb), None);
    }

    #[test]
    fn monotonic_now_clamps_zero_and_adds_delta() {
        let tb = Timebase::NSEC;
        assert_eq!(dispatch_time(DISPATCH_TIME_NOW, 0, || 0, tb), 1);
        assert_eq!(dispatch_time(DISPATCH_TIME_NOW, 0, || 500, tb), 500);
        assert_eq!(dispatch_time(DISPATCH_TIME_NOW, 250, || 500, tb), 750);
        assert_eq!(dispatch_time(DISPATCH_TIME_NOW, -200, || 500, tb), 300);
        assert_eq!(dispatch_time(DISPATCH_TIME_NOW, -1000, || 500, tb), 1);
        assert_eq!(dispatch_time(DISPATCH_TIME_NOW, i64::MIN, || 500, tb), 1);
    }

    #[test]
    fn monotonic_with_non_unit_timebase() {
        // Apple Silicon 24 MHz clock: 125 / 3 ns per tick -> 3 / 125 ticks per ns.
        let tb = Timebase { numer: 125, denom: 3 };
        // 1_000_000_000 ns = 24_000_000 ticks.
        let t = dispatch_time(1_000, NSEC_PER_SEC as i64, || unreachable!(), tb);
        assert_eq!(t, 24_001_000);
        assert!(!is_walltime(t));
        assert_eq!(remaining_ns(t, 1_000, 0, tb), Some(NSEC_PER_SEC));
        assert_eq!(remaining_ns(t, 24_001_000, 0, tb), Some(0));
        assert_eq!(remaining_ns(t, 30_000_000, 0, tb), Some(0));
    }

    #[test]
    fn monotonic_overflow_saturates_to_forever() {
        let tb = Timebase::NSEC;
        assert_eq!(dispatch_time(DISPATCH_TIME_NOW, i64::MAX, || 10, tb), DISPATCH_TIME_FOREVER);
        assert_eq!(dispatch_time(WALLTIME_MASK - 5, 5, || unreachable!(), tb), DISPATCH_TIME_FOREVER);
        assert_eq!(dispatch_time(WALLTIME_MASK - 5, 4, || unreachable!(), tb), WALLTIME_MASK - 1);
        assert!(!is_walltime(WALLTIME_MASK - 1));
    }

    #[test]
    fn monotonic_does_not_call_now_when_base_given() {
        let tb = Timebase::NSEC;
        assert_eq!(dispatch_time(1234, 0, || panic!("unexpected"), tb), 1234);
        assert_eq!(dispatch_time(1234, 66, || panic!("unexpected"), tb), 1300);
    }

    #[test]
    fn walltime_creation_and_offset() {
        let tb = Timebase::NSEC;
        let w = dispatch_walltime(Some((1_700_000_000, 500)), 250, || unreachable!());
        assert!(is_walltime(w));
        assert_eq!(walltime_ns(w), Some(1_700_000_000 * NSEC_PER_SEC + 750));

        // Adjusting walltime via dispatch_time stays in walltime domain.
        let w2 = dispatch_time(w, 1_000, || panic!("should not sample mono"), tb);
        assert!(is_walltime(w2));
        assert_eq!(walltime_ns(w2), Some(1_700_000_000 * NSEC_PER_SEC + 1_750));

        // Negative adjustment.
        let w3 = dispatch_time(w2, -1_750, || panic!("should not sample mono"), tb);
        assert_eq!(walltime_ns(w3), Some(1_700_000_000 * NSEC_PER_SEC));

        // Remaining ns uses wall clock, ignoring monotonic clock.
        let rem = remaining_ns(w2, 999_999_999, 1_700_000_000 * NSEC_PER_SEC + 1_000, tb);
        assert_eq!(rem, Some(750));
        let rem_expired = remaining_ns(w2, 0, 1_700_000_000 * NSEC_PER_SEC + 2_000, tb);
        assert_eq!(rem_expired, Some(0));
    }

    #[test]
    fn walltime_from_now_and_bounds() {
        let tb = Timebase::NSEC;
        let w = dispatch_walltime(None, 5_000, || 10_000);
        assert!(is_walltime(w));
        assert_eq!(walltime_ns(w), Some(15_000));

        // Underflow clamps to epoch 0 (still walltime, not 0/NOW).
        let under = dispatch_walltime(None, -50_000, || 10_000);
        assert!(is_walltime(under));
        assert_eq!(walltime_ns(under), Some(0));
        assert_eq!(remaining_ns(under, 0, 1, tb), Some(0));

        // Overflow saturates to FOREVER.
        let over = dispatch_walltime(Some((i64::MAX, 0)), 0, || unreachable!());
        assert_eq!(over, DISPATCH_TIME_FOREVER);
        assert!(!is_walltime(over));

        let near_max = WALLTIME_MASK | WALLTIME_MAX_NS;
        assert!(is_walltime(near_max));
        assert_eq!(dispatch_time(near_max, 1, || unreachable!(), tb), DISPATCH_TIME_FOREVER);
    }

    #[test]
    fn remaining_ns_now_and_zero_timebase_safety() {
        let bad_tb = Timebase { numer: 0, denom: 0 };
        assert_eq!(remaining_ns(DISPATCH_TIME_NOW, 100, 100, bad_tb), Some(0));
        assert_eq!(dispatch_time(100, 50, || unreachable!(), bad_tb), 150);
        assert_eq!(remaining_ns(150, 100, 0, bad_tb), Some(50));
    }
}
