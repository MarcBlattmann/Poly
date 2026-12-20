//! Basic US-QWERTY `UCKeyTranslate` virtual keycode to UTF-16 translation.

/// `noErr` (0).
pub const NO_ERR: i32 = 0;

/// Carbon `shiftKey` shifted into `modifierKeyState` (`0x0200 >> 8 = 0x02`).
pub const MOD_SHIFT_KEY: u32 = 0x02;
/// Carbon `alphaLock` (CapsLock) shifted into `modifierKeyState` (`0x0400 >> 8 = 0x04`).
pub const MOD_ALPHA_LOCK: u32 = 0x04;
/// Carbon `controlKey` shifted into `modifierKeyState` (`0x1000 >> 8 = 0x10`).
pub const MOD_CONTROL_KEY: u32 = 0x10;

/// Maps a macOS US-QWERTY virtual keycode (`kVK_ANSI_*` and control keys) to
/// its unshifted and shifted ASCII/Unicode character.
#[must_use]
pub const fn us_qwerty_char(virtual_key_code: u16, shift: bool, caps_lock: bool) -> Option<char> {
    let letter = match virtual_key_code {
        0x00 => Some('a'),
        0x0B => Some('b'),
        0x08 => Some('c'),
        0x02 => Some('d'),
        0x0E => Some('e'),
        0x03 => Some('f'),
        0x05 => Some('g'),
        0x04 => Some('h'),
        0x22 => Some('i'),
        0x26 => Some('j'),
        0x28 => Some('k'),
        0x25 => Some('l'),
        0x2E => Some('m'),
        0x2D => Some('n'),
        0x1F => Some('o'),
        0x23 => Some('p'),
        0x0C => Some('q'),
        0x0F => Some('r'),
        0x01 => Some('s'),
        0x11 => Some('t'),
        0x20 => Some('u'),
        0x09 => Some('v'),
        0x0D => Some('w'),
        0x07 => Some('x'),
        0x10 => Some('y'),
        0x06 => Some('z'),
        _ => None,
    };
    if let Some(ch) = letter {
        let upper = shift ^ caps_lock;
        return Some(if upper { ch.to_ascii_uppercase() } else { ch });
    }

    let ch = match virtual_key_code {
        // Digits row
        0x1D => {
            if shift {
                ')'
            } else {
                '0'
            }
        }
        0x12 => {
            if shift {
                '!'
            } else {
                '1'
            }
        }
        0x13 => {
            if shift {
                '@'
            } else {
                '2'
            }
        }
        0x14 => {
            if shift {
                '#'
            } else {
                '3'
            }
        }
        0x15 => {
            if shift {
                '$'
            } else {
                '4'
            }
        }
        0x17 => {
            if shift {
                '%'
            } else {
                '5'
            }
        }
        0x16 => {
            if shift {
                '^'
            } else {
                '6'
            }
        }
        0x1A => {
            if shift {
                '&'
            } else {
                '7'
            }
        }
        0x1C => {
            if shift {
                '*'
            } else {
                '8'
            }
        }
        0x19 => {
            if shift {
                '('
            } else {
                '9'
            }
        }
        // Punctuation
        0x1B => {
            if shift {
                '_'
            } else {
                '-'
            }
        }
        0x18 => {
            if shift {
                '+'
            } else {
                '='
            }
        }
        0x21 => {
            if shift {
                '{'
            } else {
                '['
            }
        }
        0x1E => {
            if shift {
                '}'
            } else {
                ']'
            }
        }
        0x2A => {
            if shift {
                '|'
            } else {
                '\\'
            }
        }
        0x29 => {
            if shift {
                ':'
            } else {
                ';'
            }
        }
        0x27 => {
            if shift {
                '"'
            } else {
                '\''
            }
        }
        0x2B => {
            if shift {
                '<'
            } else {
                ','
            }
        }
        0x2F => {
            if shift {
                '>'
            } else {
                '.'
            }
        }
        0x2C => {
            if shift {
                '?'
            } else {
                '/'
            }
        }
        0x32 => {
            if shift {
                '~'
            } else {
                '`'
            }
        }
        // Editing / whitespace keys
        0x24 => '\r',   // Return
        0x4C => '\x03', // Keypad Enter
        0x30 => '\t',   // Tab
        0x31 => ' ',    // Space
        0x33 => '\x08', // Delete (Backspace)
        0x35 => '\x1B', // Escape
        _ => return None,
    };
    Some(ch)
}

/// Translates `virtual_key_code` and Carbon `modifier_key_state` into UTF-16
/// code units written to `out`.
///
/// Returns `(written_units, new_dead_key_state)`.
pub fn translate_key(virtual_key_code: u16, modifier_key_state: u32, out: &mut [u16]) -> (usize, u32) {
    let shift = (modifier_key_state & MOD_SHIFT_KEY) != 0;
    let caps = (modifier_key_state & MOD_ALPHA_LOCK) != 0;
    let Some(ch) = us_qwerty_char(virtual_key_code, shift, caps) else {
        return (0, 0);
    };
    let mut buf = [0u16; 2];
    let encoded = ch.encode_utf16(&mut buf);
    let count = encoded.len().min(out.len());
    out[..count].copy_from_slice(&encoded[..count]);
    (count, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_letters_with_shift_and_caps() {
        let mut out = [0u16; 4];
        assert_eq!(translate_key(0x00, 0, &mut out), (1, 0));
        assert_eq!(out[0], b'a' as u16);

        assert_eq!(translate_key(0x00, MOD_SHIFT_KEY, &mut out), (1, 0));
        assert_eq!(out[0], b'A' as u16);

        assert_eq!(translate_key(0x00, MOD_ALPHA_LOCK, &mut out), (1, 0));
        assert_eq!(out[0], b'A' as u16);

        assert_eq!(translate_key(0x00, MOD_SHIFT_KEY | MOD_ALPHA_LOCK, &mut out), (1, 0));
        assert_eq!(out[0], b'a' as u16);
    }

    #[test]
    fn translates_digits_punctuation_and_controls() {
        let mut out = [0u16; 4];
        assert_eq!(translate_key(0x12, 0, &mut out), (1, 0));
        assert_eq!(out[0], b'1' as u16);
        assert_eq!(translate_key(0x12, MOD_SHIFT_KEY, &mut out), (1, 0));
        assert_eq!(out[0], b'!' as u16);

        // CapsLock should not affect digits/punctuation
        assert_eq!(translate_key(0x12, MOD_ALPHA_LOCK, &mut out), (1, 0));
        assert_eq!(out[0], b'1' as u16);

        assert_eq!(translate_key(0x24, 0, &mut out), (1, 0));
        assert_eq!(out[0], b'\r' as u16);
        assert_eq!(translate_key(0x30, 0, &mut out), (1, 0));
        assert_eq!(out[0], b'\t' as u16);
        assert_eq!(translate_key(0x31, 0, &mut out), (1, 0));
        assert_eq!(out[0], b' ' as u16);
        assert_eq!(translate_key(0x33, 0, &mut out), (1, 0));
        assert_eq!(out[0], 0x0008);
    }
}
