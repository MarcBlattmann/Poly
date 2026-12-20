//! `NSString` UTF-16 comparison (`<Foundation/NSString.h>` and `<Foundation/NSObjCRuntime.h>`).
//!
//! Unlike `CFStringCompare` (which defaults to literal UTF-16 code-unit order),
//! `NSString` comparison defaults to canonical equivalence unless
//! [`NSStringCompareOptions::LITERAL`] is set.

use core::fmt;

/// `NSComparisonResult` ordering constants.
pub const ORDERED_ASCENDING: isize = -1;
pub const ORDERED_SAME: isize = 0;
pub const ORDERED_DESCENDING: isize = 1;

/// `NSComparisonResult` namespace (`<Foundation/NSObjCRuntime.h>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NSComparisonResult;

impl NSComparisonResult {
    pub const ORDERED_ASCENDING: isize = ORDERED_ASCENDING;
    pub const ORDERED_SAME: isize = ORDERED_SAME;
    pub const ORDERED_DESCENDING: isize = ORDERED_DESCENDING;
}

/// `NSStringCompareOptions` bitflags.
pub const CASE_INSENSITIVE: usize = 1;
pub const LITERAL: usize = 2;
pub const BACKWARDS: usize = 4;
pub const ANCHORED: usize = 8;
pub const NUMERIC: usize = 64;
pub const DIACRITIC_INSENSITIVE: usize = 128;
pub const WIDTH_INSENSITIVE: usize = 256;
pub const FORCED_ORDERING: usize = 512;

/// `NSStringCompareOptions` namespace (`<Foundation/NSString.h>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NSStringCompareOptions;

impl NSStringCompareOptions {
    pub const CASE_INSENSITIVE: usize = CASE_INSENSITIVE;
    pub const LITERAL: usize = LITERAL;
    pub const BACKWARDS: usize = BACKWARDS;
    pub const ANCHORED: usize = ANCHORED;
    pub const NUMERIC: usize = NUMERIC;
    pub const DIACRITIC_INSENSITIVE: usize = DIACRITIC_INSENSITIVE;
    pub const WIDTH_INSENSITIVE: usize = WIDTH_INSENSITIVE;
    pub const FORCED_ORDERING: usize = FORCED_ORDERING;
}

/// Returned when a caller-supplied `(location, length)` UTF-16 range overflows
/// or extends past the end of the receiver string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RangeError;

impl fmt::Display for RangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UTF-16 range out of bounds")
    }
}

impl core::error::Error for RangeError {}

/// Compares `a` (or its subrange `range`) against `b` under `NSStringCompareOptions`.
///
/// Unless [`LITERAL`] is set in `options`, canonical equivalence
/// (`poly_cf::compare::NONLITERAL`) is enabled so precomposed and canonically
/// decomposed sequences (such as `"é"` and `"e\u{0301}"`) compare equal.
///
/// # Errors
///
/// Returns [`Err(RangeError)`] if `range` is `Some((loc, len))` and
/// `loc + len` overflows `usize` or exceeds `a.len()`.
pub fn compare_utf16(a: &[u16], b: &[u16], options: usize, range: Option<(usize, usize)>) -> Result<isize, RangeError> {
    let lhs = match range {
        Some((loc, len)) => {
            let end = loc.checked_add(len).filter(|&end| end <= a.len()).ok_or(RangeError)?;
            &a[loc..end]
        }
        None => a,
    };

    let mut cf_opts: u64 = 0;
    if options & LITERAL == 0 {
        cf_opts |= poly_cf::compare::NONLITERAL;
    }
    if options & CASE_INSENSITIVE != 0 {
        cf_opts |= poly_cf::compare::CASE_INSENSITIVE;
    }
    if options & BACKWARDS != 0 {
        cf_opts |= poly_cf::compare::BACKWARDS;
    }
    if options & ANCHORED != 0 {
        cf_opts |= poly_cf::compare::ANCHORED;
    }
    if options & NUMERIC != 0 {
        cf_opts |= poly_cf::compare::NUMERICALLY;
    }
    if options & DIACRITIC_INSENSITIVE != 0 {
        cf_opts |= poly_cf::compare::DIACRITIC_INSENSITIVE;
    }
    if options & WIDTH_INSENSITIVE != 0 {
        cf_opts |= poly_cf::compare::WIDTH_INSENSITIVE;
    }
    if options & FORCED_ORDERING != 0 {
        cf_opts |= poly_cf::compare::FORCED_ORDERING;
    }

    let cmp = poly_cf::compare::compare(lhs, b, cf_opts);
    Ok(if cmp < 0 {
        ORDERED_ASCENDING
    } else if cmp > 0 {
        ORDERED_DESCENDING
    } else {
        ORDERED_SAME
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    fn u16s(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn canonical_equivalence_vs_literal() {
        let precomposed = u16s("\u{00E9}");
        let decomposed = u16s("e\u{0301}");

        assert_eq!(compare_utf16(&precomposed, &decomposed, 0, None), Ok(ORDERED_SAME));
        assert_eq!(
            compare_utf16(&precomposed, &decomposed, NSStringCompareOptions::LITERAL, None),
            Ok(ORDERED_DESCENDING)
        );
    }

    #[test]
    fn options_propagation() {
        assert_eq!(compare_utf16(&u16s("Hello"), &u16s("hello"), CASE_INSENSITIVE, None), Ok(ORDERED_SAME));
        assert_eq!(compare_utf16(&u16s("file2"), &u16s("file10"), NUMERIC, None), Ok(ORDERED_ASCENDING));
        assert_eq!(compare_utf16(&u16s("file2"), &u16s("file10"), 0, None), Ok(ORDERED_DESCENDING));
        assert_eq!(compare_utf16(&u16s("résumé"), &u16s("resume"), DIACRITIC_INSENSITIVE, None), Ok(ORDERED_SAME));
        assert_eq!(compare_utf16(&u16s("\u{FF21}"), &u16s("A"), WIDTH_INSENSITIVE, None), Ok(ORDERED_SAME));
        assert_eq!(
            compare_utf16(&u16s("a"), &u16s("A"), CASE_INSENSITIVE | FORCED_ORDERING, None),
            Ok(ORDERED_DESCENDING)
        );
    }

    #[test]
    fn range_validation_and_slicing() {
        let hay = u16s("prefix_hello_suffix");
        let target = u16s("HELLO");

        assert_eq!(compare_utf16(&hay, &target, CASE_INSENSITIVE, Some((7, 5))), Ok(ORDERED_SAME));
        assert_eq!(compare_utf16(&hay, &u16s(""), 0, Some((hay.len(), 0))), Ok(ORDERED_SAME));
        assert_eq!(compare_utf16(&hay, &target, 0, Some((hay.len(), 1))), Err(RangeError));
        assert_eq!(compare_utf16(&hay, &target, 0, Some((usize::MAX, 1))), Err(RangeError));
        assert_eq!(compare_utf16(&hay, &target, 0, Some((0, hay.len() + 1))), Err(RangeError));
    }

    #[test]
    fn constants_match_apple_abi() {
        assert_eq!(NSComparisonResult::ORDERED_ASCENDING, -1);
        assert_eq!(NSComparisonResult::ORDERED_SAME, 0);
        assert_eq!(NSComparisonResult::ORDERED_DESCENDING, 1);
        assert_eq!(NSStringCompareOptions::CASE_INSENSITIVE, 1);
        assert_eq!(NSStringCompareOptions::LITERAL, 2);
        assert_eq!(NSStringCompareOptions::BACKWARDS, 4);
        assert_eq!(NSStringCompareOptions::ANCHORED, 8);
        assert_eq!(NSStringCompareOptions::NUMERIC, 64);
        assert_eq!(NSStringCompareOptions::DIACRITIC_INSENSITIVE, 128);
        assert_eq!(NSStringCompareOptions::WIDTH_INSENSITIVE, 256);
    }
}
