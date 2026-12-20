//! Miscellaneous CarbonCore helpers (`CSCopyMachineName`, `Gestalt`).

/// `gestaltUndefSelectorErr` (-5551).
pub const GESTALT_UNDEF_SELECTOR_ERR: i16 = -5551;

/// Machine name returned by `CSCopyMachineName`.
#[must_use]
pub const fn machine_name() -> &'static str {
    "Poly Virtual Mac"
}

/// Evaluates a `Gestalt` 4-byte selector (`OSType`).
///
/// Returns `None` when the selector is unknown (`gestaltUndefSelectorErr`).
#[must_use]
pub const fn gestalt(selector: u32) -> Option<i32> {
    match &selector.to_be_bytes() {
        b"sys1" => Some(13),
        b"sys2" => Some(0),
        b"sys3" => Some(0),
        b"sysv" => Some(0x1099),
        b"ram " | b"lram" => Some(0x4000_0000),
        b"cput" | b"proc" => Some(1),
        _ => None,
    }
}

/// Evaluates a `Gestalt` selector given as a 4-byte ASCII slice.
#[must_use]
pub const fn gestalt_bytes(selector: &[u8; 4]) -> Option<i32> {
    gestalt(u32::from_be_bytes(*selector))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_name_is_non_empty() {
        assert_eq!(machine_name(), "Poly Virtual Mac");
    }

    #[test]
    fn gestalt_selectors() {
        assert_eq!(gestalt_bytes(b"sys1"), Some(13));
        assert_eq!(gestalt_bytes(b"sys2"), Some(0));
        assert_eq!(gestalt_bytes(b"sys3"), Some(0));
        assert_eq!(gestalt_bytes(b"ram "), Some(0x4000_0000));
        assert_eq!(gestalt_bytes(b"zzzz"), None);
    }
}
