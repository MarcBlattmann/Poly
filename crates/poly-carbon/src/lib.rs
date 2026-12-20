//! Host-testable clean-room logic for Poly's `Carbon.framework`.
//!
//! Covers:
//! - Public `UCKeyboardLayout` binary format (`<CoreServices/UnicodeUtilities.h>`)
//!   with a clean-room US QWERTY ANSI layout table.
//! - `uc_key_translate` translating macOS virtual keycodes to UTF-16 code units.
//! - `SecureEventInput` nesting, hotkey registry, and event handler registry.
//! - Standard HIToolbox / Carbon `OSStatus` codes and TIS property constants.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

// ---------------------------------------------------------------------------
// Public Carbon / HIToolbox constants
// ---------------------------------------------------------------------------

pub const NO_ERR: i32 = 0;
pub const PARAM_ERR: i32 = -50;
pub const EVENT_PARAMETER_NOT_FOUND_ERR: i32 = -9870;
pub const EVENT_LOOP_TIMED_OUT_ERR: i32 = -9875;
pub const EVENT_NOT_HANDLED_ERR: i32 = -9874;
pub const EVENT_HOT_KEY_EXISTS_ERR: i32 = -9878;
pub const EVENT_HOT_KEY_INVALID_ERR: i32 = -9879;

pub const K_TIS_INPUT_SOURCE_ID_US: &str = "com.apple.keylayout.US";
pub const K_TIS_LOCALIZED_NAME_US: &str = "U.S.";
pub const K_TIS_CATEGORY_KEYBOARD_INPUT_SOURCE: &str = "TISCategoryKeyboardInputSource";
pub const K_TIS_TYPE_KEYBOARD_LAYOUT: &str = "TISTypeKeyboardLayout";

pub const K_TIS_PROPERTY_INPUT_SOURCE_ID: &str = "TISPropertyInputSourceID";
pub const K_TIS_PROPERTY_LOCALIZED_NAME: &str = "TISPropertyLocalizedName";
pub const K_TIS_PROPERTY_UNICODE_KEY_LAYOUT_DATA: &str = "TISPropertyUnicodeKeyLayoutData";
pub const K_TIS_PROPERTY_INPUT_SOURCE_CATEGORY: &str = "TISPropertyInputSourceCategory";
pub const K_TIS_PROPERTY_INPUT_SOURCE_TYPE: &str = "TISPropertyInputSourceType";
pub const K_TIS_PROPERTY_INPUT_SOURCE_IS_ASCII_CAPABLE: &str = "TISPropertyInputSourceIsASCIICapable";
pub const K_TIS_PROPERTY_INPUT_SOURCE_IS_ENABLE_CAPABLE: &str = "TISPropertyInputSourceIsEnableCapable";
pub const K_TIS_PROPERTY_INPUT_SOURCE_IS_SELECT_CAPABLE: &str = "TISPropertyInputSourceIsSelectCapable";
pub const K_TIS_PROPERTY_INPUT_SOURCE_LANGUAGES: &str = "TISPropertyInputSourceLanguages";

/// Carbon `modifierKeyState` bits (`(EventModifiers >> 8) & 0xFF`).
pub const K_UC_MOD_CMD: u32 = 0x01;
pub const K_UC_MOD_SHIFT: u32 = 0x02;
pub const K_UC_MOD_CAPS: u32 = 0x04;
pub const K_UC_MOD_OPTION: u32 = 0x08;
pub const K_UC_MOD_CONTROL: u32 = 0x10;

/// ANSI keyboard type returned by `LMGetKbdType` / `LMGetKbdLast`.
pub const K_KEYBOARD_TYPE_ANSI: u8 = 40;

/// `UCKeyAction` values (`<CoreServices/UnicodeUtilities.h>`).
pub const K_UC_KEY_ACTION_DOWN: u16 = 0;
pub const K_UC_KEY_ACTION_UP: u16 = 1;
pub const K_UC_KEY_ACTION_AUTO_KEY: u16 = 2;
pub const K_UC_KEY_ACTION_DISPLAY: u16 = 3;

/// `UCKeyTranslate` option bit: ignore dead-key processing.
pub const K_UC_KEY_TRANSLATE_NO_DEAD_KEYS_BIT: u32 = 0;
pub const K_UC_KEY_TRANSLATE_NO_DEAD_KEYS_MASK: u32 = 1 << K_UC_KEY_TRANSLATE_NO_DEAD_KEYS_BIT;

/// `UCKeyboardLayout` format tags (`kUCKeyLayoutHeaderFormat`).
pub const K_UC_KEY_LAYOUT_HEADER_FORMAT: u16 = 0x0001;
pub const K_UC_KEY_MODIFIERS_TO_TABLE_NUM_FORMAT: u16 = 0x0001;
pub const K_UC_KEY_TO_CHAR_TABLE_INDEX_FORMAT: u16 = 0x0001;

// ---------------------------------------------------------------------------
// US QWERTY keycode tables (base, shift, caps, option, shift+option, control)
// ---------------------------------------------------------------------------

const TABLE_SIZE: usize = 128;
const TABLE_COUNT: usize = 6;
const MOD_MAP_COUNT: usize = 32;

/// Exact byte length of [`build_us_keyboard_layout`].
pub const US_KEYBOARD_LAYOUT_BYTE_LEN: usize =
    12 + 28 + (8 + MOD_MAP_COUNT) + (8 + TABLE_COUNT * 4) + TABLE_COUNT * TABLE_SIZE * 2;

pub const fn us_qwerty_tables() -> ([u16; TABLE_SIZE], [u16; TABLE_SIZE]) {
    let mut base = [0u16; TABLE_SIZE];
    let mut shift = [0u16; TABLE_SIZE];

    // Row 1 (letters and punctuation) from <HIToolbox/Events.h>
    let pairs: &[(usize, char, char)] = &[
        (0x00, 'a', 'A'),
        (0x01, 's', 'S'),
        (0x02, 'd', 'D'),
        (0x03, 'f', 'F'),
        (0x04, 'h', 'H'),
        (0x05, 'g', 'G'),
        (0x06, 'z', 'Z'),
        (0x07, 'x', 'X'),
        (0x08, 'c', 'C'),
        (0x09, 'v', 'V'),
        (0x0B, 'b', 'B'),
        (0x0C, 'q', 'Q'),
        (0x0D, 'w', 'W'),
        (0x0E, 'e', 'E'),
        (0x0F, 'r', 'R'),
        (0x10, 'y', 'Y'),
        (0x11, 't', 'T'),
        (0x12, '1', '!'),
        (0x13, '2', '@'),
        (0x14, '3', '#'),
        (0x15, '4', '$'),
        (0x16, '6', '^'),
        (0x17, '5', '%'),
        (0x18, '=', '+'),
        (0x19, '9', '('),
        (0x1A, '7', '&'),
        (0x1B, '-', '_'),
        (0x1C, '8', '*'),
        (0x1D, '0', ')'),
        (0x1E, ']', '}'),
        (0x1F, 'o', 'O'),
        (0x20, 'u', 'U'),
        (0x21, '[', '{'),
        (0x22, 'i', 'I'),
        (0x23, 'p', 'P'),
        (0x24, '\r', '\r'),
        (0x25, 'l', 'L'),
        (0x26, 'j', 'J'),
        (0x27, '\'', '"'),
        (0x28, 'k', 'K'),
        (0x29, ';', ':'),
        (0x2A, '\\', '|'),
        (0x2B, ',', '<'),
        (0x2C, '/', '?'),
        (0x2D, 'n', 'N'),
        (0x2E, 'm', 'M'),
        (0x2F, '.', '>'),
        (0x30, '\t', '\t'),
        (0x31, ' ', ' '),
        (0x32, '`', '~'),
        (0x33, '\x08', '\x08'), // Delete / Backspace
        (0x35, '\x1B', '\x1B'), // Escape
        (0x4C, '\r', '\r'),     // Keypad Enter
        (0x75, '\x7F', '\x7F'), // Forward Delete
        (0x7B, '\u{001C}', '\u{001C}'),
        (0x7C, '\u{001D}', '\u{001D}'),
        (0x7D, '\u{001F}', '\u{001F}'),
        (0x7E, '\u{001E}', '\u{001E}'),
    ];

    let mut i = 0;
    while i < pairs.len() {
        let (code, b, s) = pairs[i];
        base[code] = b as u16;
        shift[code] = s as u16;
        i += 1;
    }
    (base, shift)
}

/// Build `(caps, option, shift_option, control)` tables for US QWERTY.
pub const fn us_qwerty_extended_tables() -> ([u16; TABLE_SIZE], [u16; TABLE_SIZE], [u16; TABLE_SIZE], [u16; TABLE_SIZE])
{
    let (base, shift) = us_qwerty_tables();
    let mut caps = base;
    let mut opt = [0u16; TABLE_SIZE];
    let mut shift_opt = [0u16; TABLE_SIZE];
    let mut ctrl = [0u16; TABLE_SIZE];

    // CapsLock affects ASCII letters only.
    let mut k = 0;
    while k < TABLE_SIZE {
        let ch = base[k];
        if ch >= b'a' as u16 && ch <= b'z' as u16 {
            caps[k] = shift[k];
            ctrl[k] = ch - b'a' as u16 + 1;
        }
        k += 1;
    }
    // Additional control mappings.
    ctrl[0x21] = 0x1B; // Ctrl+[
    ctrl[0x2A] = 0x1C; // Ctrl+\
    ctrl[0x1E] = 0x1D; // Ctrl+]
    ctrl[0x16] = 0x1E; // Ctrl+6
    ctrl[0x1B] = 0x1F; // Ctrl+-
    ctrl[0x24] = b'\r' as u16;
    ctrl[0x30] = b'\t' as u16;
    ctrl[0x33] = 0x08;
    ctrl[0x35] = 0x1B;
    ctrl[0x31] = 0x20; // Keep space readable unless explicitly nulled.

    // Standard macOS US Option / Shift+Option character pairs (public layout).
    let opt_pairs: &[(usize, char, char)] = &[
        (0x00, '\u{00E5}', '\u{00C5}'), // a -> å / Å
        (0x01, '\u{00DF}', '\u{00CD}'), // s -> ß / Í
        (0x02, '\u{2202}', '\u{00CE}'), // d -> ∂ / Î
        (0x03, '\u{0192}', '\u{00CF}'), // f -> ƒ / Ï
        (0x04, '\u{02D9}', '\u{00D3}'), // h -> ˙ / Ó
        (0x05, '\u{00A9}', '\u{02DD}'), // g -> © / ˝
        (0x06, '\u{03A9}', '\u{00B8}'), // z -> Ω / ¸
        (0x07, '\u{2248}', '\u{02DB}'), // x -> ≈ / ˛
        (0x08, '\u{00E7}', '\u{00C7}'), // c -> ç / Ç
        (0x09, '\u{221A}', '\u{25CA}'), // v -> √ / ◊
        (0x0B, '\u{222B}', '\u{0131}'), // b -> ∫ / ı
        (0x0C, '\u{0153}', '\u{0152}'), // q -> œ / Œ
        (0x0D, '\u{2211}', '\u{201E}'), // w -> ∑ / „
        (0x0E, '\u{00B4}', '\u{00B4}'), // e -> ´ (dead acute)
        (0x0F, '\u{00AE}', '\u{2030}'), // r -> ® / ‰
        (0x10, '\u{00A5}', '\u{00C1}'), // y -> ¥ / Á
        (0x11, '\u{2020}', '\u{02C7}'), // t -> † / ˇ
        (0x12, '\u{00A1}', '\u{2044}'), // 1 -> ¡ / ⁄
        (0x13, '\u{2122}', '\u{20AC}'), // 2 -> ™ / €
        (0x14, '\u{00A3}', '\u{2039}'), // 3 -> £ / ‹
        (0x15, '\u{00A2}', '\u{203A}'), // 4 -> ¢ / ›
        (0x16, '\u{00A7}', '\u{FB02}'), // 6 -> § / ﬂ
        (0x17, '\u{221E}', '\u{FB01}'), // 5 -> ∞ / ﬁ
        (0x18, '\u{2260}', '\u{00B1}'), // = -> ≠ / ±
        (0x19, '\u{00AA}', '\u{00B7}'), // 9 -> ª / ·
        (0x1A, '\u{00B6}', '\u{2021}'), // 7 -> ¶ / ‡
        (0x1B, '\u{2013}', '\u{2014}'), // - -> – / —
        (0x1C, '\u{2022}', '\u{00B0}'), // 8 -> • / °
        (0x1D, '\u{00BA}', '\u{201A}'), // 0 -> º / ‚
        (0x1E, '\u{2018}', '\u{2019}'), // ] -> ‘ / ’
        (0x1F, '\u{00F8}', '\u{00D8}'), // o -> ø / Ø
        (0x20, '\u{00A8}', '\u{00A8}'), // u -> ¨ (dead diaeresis)
        (0x21, '\u{201C}', '\u{201D}'), // [ -> “ / ”
        (0x22, '\u{02C6}', '\u{02C6}'), // i -> ˆ (dead circumflex)
        (0x23, '\u{03C0}', '\u{220F}'), // p -> π / ∏
        (0x25, '\u{00AC}', '\u{00D2}'), // l -> ¬ / Ò
        (0x26, '\u{2206}', '\u{00D4}'), // j -> ∆ / Ô
        (0x27, '\u{00E6}', '\u{00C6}'), // ' -> æ / Æ
        (0x28, '\u{02DA}', '\u{0000}'), // k -> ˚ / (no PUA logo)
        (0x29, '\u{2026}', '\u{00DA}'), // ; -> … / Ú
        (0x2A, '\u{00AB}', '\u{00BB}'), // \ -> « / »
        (0x2B, '\u{2264}', '\u{00AF}'), // , -> ≤ / ¯
        (0x2C, '\u{00F7}', '\u{00BF}'), // / -> ÷ / ¿
        (0x2D, '\u{02DC}', '\u{02DC}'), // n -> ˜ (dead tilde)
        (0x2E, '\u{00B5}', '\u{00C2}'), // m -> µ / Â
        (0x2F, '\u{2265}', '\u{02D8}'), // . -> ≥ / ˘
        (0x31, '\u{00A0}', '\u{00A0}'), // space -> NBSP
        (0x32, '`', '`'),               // ` -> ` (dead grave)
    ];

    let mut j = 0;
    while j < opt_pairs.len() {
        let (code, o, so) = opt_pairs[j];
        opt[code] = o as u16;
        shift_opt[code] = so as u16;
        j += 1;
    }

    (caps, opt, shift_opt, ctrl)
}

/// Compose a dead-key accent code point with a base character.
pub const fn compose_dead_key(dead: u32, ch: u16) -> Option<u16> {
    let out = match (dead, ch) {
        // Acute ´
        (0x00B4, 0x0061) => 0x00E1, // á
        (0x00B4, 0x0041) => 0x00C1, // Á
        (0x00B4, 0x0065) => 0x00E9, // é
        (0x00B4, 0x0045) => 0x00C9, // É
        (0x00B4, 0x0069) => 0x00ED, // í
        (0x00B4, 0x0049) => 0x00CD, // Í
        (0x00B4, 0x006F) => 0x00F3, // ó
        (0x00B4, 0x004F) => 0x00D3, // Ó
        (0x00B4, 0x0075) => 0x00FA, // ú
        (0x00B4, 0x0055) => 0x00DA, // Ú
        // Grave `
        (0x0060, 0x0061) => 0x00E0, // à
        (0x0060, 0x0041) => 0x00C0, // À
        (0x0060, 0x0065) => 0x00E8, // è
        (0x0060, 0x0045) => 0x00C8, // È
        (0x0060, 0x0069) => 0x00EC, // ì
        (0x0060, 0x0049) => 0x00CC, // Ì
        (0x0060, 0x006F) => 0x00F2, // ò
        (0x0060, 0x004F) => 0x00D2, // Ò
        (0x0060, 0x0075) => 0x00F9, // ù
        (0x0060, 0x0055) => 0x00D9, // Ù
        // Diaeresis ¨
        (0x00A8, 0x0061) => 0x00E4, // ä
        (0x00A8, 0x0041) => 0x00C4, // Ä
        (0x00A8, 0x0065) => 0x00EB, // ë
        (0x00A8, 0x0045) => 0x00CB, // Ë
        (0x00A8, 0x0069) => 0x00EF, // ï
        (0x00A8, 0x0049) => 0x00CF, // Ï
        (0x00A8, 0x006F) => 0x00F6, // ö
        (0x00A8, 0x004F) => 0x00D6, // Ö
        (0x00A8, 0x0075) => 0x00FC, // ü
        (0x00A8, 0x0055) => 0x00DC, // Ü
        // Circumflex ˆ
        (0x02C6, 0x0061) => 0x00E2, // â
        (0x02C6, 0x0041) => 0x00C2, // Â
        (0x02C6, 0x0065) => 0x00EA, // ê
        (0x02C6, 0x0045) => 0x00CA, // Ê
        (0x02C6, 0x0069) => 0x00EE, // î
        (0x02C6, 0x0049) => 0x00CE, // Î
        (0x02C6, 0x006F) => 0x00F4, // ô
        (0x02C6, 0x004F) => 0x00D4, // Ô
        (0x02C6, 0x0075) => 0x00FB, // û
        (0x02C6, 0x0055) => 0x00DB, // Û
        // Tilde ˜
        (0x02DC, 0x0061) => 0x00E3, // ã
        (0x02DC, 0x0041) => 0x00C3, // Ã
        (0x02DC, 0x006E) => 0x00F1, // ñ
        (0x02DC, 0x004E) => 0x00D1, // Ñ
        (0x02DC, 0x006F) => 0x00F5, // õ
        (0x02DC, 0x004F) => 0x00D5, // Õ
        _ => return None,
    };
    Some(out)
}

/// Build a valid little-endian `UCKeyboardLayout` byte blob for US QWERTY.
///
/// Layout:
/// - `0..12`: `UCKeyboardLayout` header (`keyboardTypeCount = 1`)
/// - `12..40`: `UCKeyboardTypeHeader` (28 bytes)
/// - `40..80`: `UCKeyModifiersToTableNum` (32 modifier states: cmd/shift/caps/option/ctrl)
/// - `80..112`: `UCKeyToCharTableIndex` (6 tables of 128 UTF-16 entries each)
/// - `112..`: tables 0=base, 1=shift, 2=caps, 3=option, 4=shift+option, 5=control
pub fn build_us_keyboard_layout() -> Vec<u8> {
    let mod_offset: u32 = 40;
    let idx_offset: u32 = mod_offset + 8 + (MOD_MAP_COUNT as u32);
    let tables_start: u32 = idx_offset + 8 + (TABLE_COUNT as u32) * 4;
    let table_bytes = (TABLE_SIZE as u32) * 2;
    let total = (tables_start + (TABLE_COUNT as u32) * table_bytes) as usize;
    let mut out = vec![0u8; total];

    // UCKeyboardLayout header
    out[0..2].copy_from_slice(&K_UC_KEY_LAYOUT_HEADER_FORMAT.to_le_bytes());
    out[2..4].copy_from_slice(&0u16.to_le_bytes()); // keyLayoutDataVersion
    out[4..8].copy_from_slice(&0u32.to_le_bytes()); // keyLayoutFeatureInfoOffset
    out[8..12].copy_from_slice(&1u32.to_le_bytes()); // keyboardTypeCount

    // UCKeyboardTypeHeader (covering all keyboard types 0..=255)
    out[12..16].copy_from_slice(&0u32.to_le_bytes());
    out[16..20].copy_from_slice(&255u32.to_le_bytes());
    out[20..24].copy_from_slice(&mod_offset.to_le_bytes());
    out[24..28].copy_from_slice(&idx_offset.to_le_bytes());
    out[28..32].copy_from_slice(&0u32.to_le_bytes()); // keyStateRecordsIndexOffset
    out[32..36].copy_from_slice(&0u32.to_le_bytes()); // keyStateTerminatorsOffset
    out[36..40].copy_from_slice(&0u32.to_le_bytes()); // keySequenceDataIndexOffset

    // UCKeyModifiersToTableNum (default=0, modifiersCount=32)
    let mo = mod_offset as usize;
    out[mo..mo + 2].copy_from_slice(&K_UC_KEY_MODIFIERS_TO_TABLE_NUM_FORMAT.to_le_bytes());
    out[mo + 2..mo + 4].copy_from_slice(&0u16.to_le_bytes());
    out[mo + 4..mo + 8].copy_from_slice(&(MOD_MAP_COUNT as u32).to_le_bytes());
    for m in 0..MOD_MAP_COUNT {
        let bits = m as u32;
        let tbl = if (bits & K_UC_MOD_CONTROL) != 0 {
            5u8
        } else if (bits & K_UC_MOD_OPTION) != 0 && (bits & K_UC_MOD_SHIFT) != 0 {
            4u8
        } else if (bits & K_UC_MOD_OPTION) != 0 {
            3u8
        } else if (bits & K_UC_MOD_SHIFT) != 0 {
            1u8
        } else if (bits & K_UC_MOD_CAPS) != 0 {
            2u8
        } else {
            0u8
        };
        out[mo + 8 + m] = tbl;
    }

    // UCKeyToCharTableIndex
    let io = idx_offset as usize;
    out[io..io + 2].copy_from_slice(&K_UC_KEY_TO_CHAR_TABLE_INDEX_FORMAT.to_le_bytes());
    out[io + 2..io + 4].copy_from_slice(&(TABLE_SIZE as u16).to_le_bytes());
    out[io + 4..io + 8].copy_from_slice(&(TABLE_COUNT as u32).to_le_bytes());

    let (base, shift) = us_qwerty_tables();
    let (caps, opt, shift_opt, ctrl) = us_qwerty_extended_tables();
    let tables = [base, shift, caps, opt, shift_opt, ctrl];
    for (ti, tbl) in tables.iter().enumerate() {
        let t_off = tables_start + (ti as u32) * table_bytes;
        out[io + 8 + ti * 4..io + 12 + ti * 4].copy_from_slice(&t_off.to_le_bytes());
        for (i, &ch) in tbl.iter().enumerate() {
            let p = (t_off as usize) + i * 2;
            out[p..p + 2].copy_from_slice(&ch.to_le_bytes());
        }
    }
    out
}

fn read_u16(buf: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(buf.get(off..off + 2)?.try_into().ok()?))
}

fn read_u32(buf: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(buf.get(off..off + 4)?.try_into().ok()?))
}

fn is_dead_key_code(virtual_key_code: u16, modifier_key_state: u32) -> Option<u32> {
    let opt = (modifier_key_state & K_UC_MOD_OPTION) != 0;
    let ctrl = (modifier_key_state & K_UC_MOD_CONTROL) != 0;
    if !opt || ctrl {
        return None;
    }
    match virtual_key_code {
        0x0E => Some(0x00B4), // Option+e -> acute
        0x20 => Some(0x00A8), // Option+u -> diaeresis
        0x22 => Some(0x02C6), // Option+i -> circumflex
        0x2D => Some(0x02DC), // Option+n -> tilde
        0x32 => Some(0x0060), // Option+` -> grave
        _ => None,
    }
}

/// Clean-room implementation of `UCKeyTranslate`.
///
/// Parses the public `UCKeyboardLayout` header at `layout` and writes UTF-16
/// code units for `virtual_key_code` + `modifier_key_state` into `out_buf`.
/// Supports unshifted, Shift, CapsLock (letters only), Option, Shift+Option,
/// Control, and common dead-key accent compositions.
#[allow(clippy::too_many_arguments)]
pub fn uc_key_translate(
    layout: &[u8],
    virtual_key_code: u16,
    _key_action: u16,
    modifier_key_state: u32,
    keyboard_type: u32,
    key_translate_options: u32,
    dead_key_state: &mut u32,
    out_buf: &mut [u16],
) -> Result<usize, i32> {
    let prev_dead = *dead_key_state;
    *dead_key_state = 0;
    let format = read_u16(layout, 0).ok_or(PARAM_ERR)?;
    if format != K_UC_KEY_LAYOUT_HEADER_FORMAT {
        return Err(PARAM_ERR);
    }
    let type_count = read_u32(layout, 8).ok_or(PARAM_ERR)? as usize;
    if type_count == 0 {
        return Err(PARAM_ERR);
    }

    let mut chosen = None;
    for i in 0..type_count {
        let base = 12 + i * 28;
        let first = read_u32(layout, base).ok_or(PARAM_ERR)?;
        let last = read_u32(layout, base + 4).ok_or(PARAM_ERR)?;
        if keyboard_type >= first && keyboard_type <= last {
            chosen = Some(base);
            break;
        }
    }
    let header_off = chosen.unwrap_or(12);
    let mod_off = read_u32(layout, header_off + 8).ok_or(PARAM_ERR)? as usize;
    let idx_off = read_u32(layout, header_off + 12).ok_or(PARAM_ERR)? as usize;

    let default_table = read_u16(layout, mod_off + 2).ok_or(PARAM_ERR)? as usize;
    let mod_count = read_u32(layout, mod_off + 4).ok_or(PARAM_ERR)? as usize;
    let mod_idx = (modifier_key_state & 0xFF) as usize;
    let table_num =
        if mod_idx < mod_count { *layout.get(mod_off + 8 + mod_idx).ok_or(PARAM_ERR)? as usize } else { default_table };

    let table_size = read_u16(layout, idx_off + 2).ok_or(PARAM_ERR)? as usize;
    let table_count = read_u32(layout, idx_off + 4).ok_or(PARAM_ERR)? as usize;
    if table_num >= table_count || (virtual_key_code as usize) >= table_size {
        return Ok(0);
    }
    let no_dead = (key_translate_options & K_UC_KEY_TRANSLATE_NO_DEAD_KEYS_MASK) != 0;
    if !no_dead
        && prev_dead == 0
        && let Some(dead_accent) = is_dead_key_code(virtual_key_code, modifier_key_state)
    {
        *dead_key_state = dead_accent;
        return Ok(0);
    }
    let table_off = read_u32(layout, idx_off + 8 + table_num * 4).ok_or(PARAM_ERR)? as usize;
    let ch = read_u16(layout, table_off + (virtual_key_code as usize) * 2).ok_or(PARAM_ERR)?;
    if ch == 0 || ch == 0xFFFF {
        return Ok(0);
    }
    if out_buf.is_empty() {
        return Ok(0);
    }
    if !no_dead && prev_dead != 0 {
        if let Some(composed) = compose_dead_key(prev_dead, ch) {
            out_buf[0] = composed;
            return Ok(1);
        }
        if ch == b' ' as u16 {
            out_buf[0] = prev_dead as u16;
            return Ok(1);
        }
        if out_buf.len() >= 2 {
            out_buf[0] = prev_dead as u16;
            out_buf[1] = ch;
            return Ok(2);
        }
    }
    out_buf[0] = ch;
    Ok(1)
}

// ---------------------------------------------------------------------------
// HIToolbox state (secure input, hotkeys, event handlers)
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct SecureEventInput {
    depth: u32,
}

impl SecureEventInput {
    pub const fn new() -> Self {
        Self { depth: 0 }
    }

    pub fn enable(&mut self) -> i32 {
        self.depth = self.depth.saturating_add(1);
        NO_ERR
    }

    pub fn disable(&mut self) -> i32 {
        if self.depth > 0 {
            self.depth -= 1;
        }
        NO_ERR
    }

    pub fn is_enabled(&self) -> bool {
        self.depth > 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotKeyEntry {
    pub id: u32,
    pub key_code: u32,
    pub modifiers: u32,
    pub signature: u32,
}

#[derive(Debug, Default)]
pub struct HotKeyRegistry {
    next_id: u32,
    entries: BTreeMap<u32, HotKeyEntry>,
}

impl HotKeyRegistry {
    pub const fn new() -> Self {
        Self { next_id: 1, entries: BTreeMap::new() }
    }

    pub fn register(&mut self, key_code: u32, modifiers: u32, signature: u32, hotkey_id: u32) -> Result<u32, i32> {
        if self.entries.values().any(|e| e.key_code == key_code && e.modifiers == modifiers) {
            return Err(EVENT_HOT_KEY_EXISTS_ERR);
        }
        let handle = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.entries.insert(handle, HotKeyEntry { id: hotkey_id, key_code, modifiers, signature });
        Ok(handle)
    }

    pub fn unregister(&mut self, handle: u32) -> i32 {
        if self.entries.remove(&handle).is_some() { NO_ERR } else { EVENT_HOT_KEY_INVALID_ERR }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn us_keyboard_layout_translates_ascii_and_shift() {
        let layout = build_us_keyboard_layout();
        let mut dead = 0u32;
        let mut out = [0u16; 4];

        // 'a' unshifted
        let n = uc_key_translate(
            &layout,
            0x00,
            K_UC_KEY_ACTION_DOWN,
            0,
            K_KEYBOARD_TYPE_ANSI as u32,
            0,
            &mut dead,
            &mut out,
        )
        .unwrap();
        assert_eq!(&out[..n], &[b'a' as u16]);

        // 'A' shifted (modifierKeyState = 0x02)
        let n = uc_key_translate(
            &layout,
            0x00,
            K_UC_KEY_ACTION_DOWN,
            0x02,
            K_KEYBOARD_TYPE_ANSI as u32,
            0,
            &mut dead,
            &mut out,
        )
        .unwrap();
        assert_eq!(&out[..n], &[b'A' as u16]);

        // '1' and '!'
        let n = uc_key_translate(
            &layout,
            0x12,
            K_UC_KEY_ACTION_DOWN,
            0,
            K_KEYBOARD_TYPE_ANSI as u32,
            0,
            &mut dead,
            &mut out,
        )
        .unwrap();
        assert_eq!(&out[..n], &[b'1' as u16]);
        let n = uc_key_translate(
            &layout,
            0x12,
            K_UC_KEY_ACTION_DOWN,
            0x02,
            K_KEYBOARD_TYPE_ANSI as u32,
            0,
            &mut dead,
            &mut out,
        )
        .unwrap();
        assert_eq!(&out[..n], &[b'!' as u16]);

        // Space and Return
        let n = uc_key_translate(
            &layout,
            0x31,
            K_UC_KEY_ACTION_DOWN,
            0,
            K_KEYBOARD_TYPE_ANSI as u32,
            0,
            &mut dead,
            &mut out,
        )
        .unwrap();
        assert_eq!(&out[..n], &[b' ' as u16]);
        let n = uc_key_translate(
            &layout,
            0x24,
            K_UC_KEY_ACTION_DOWN,
            0,
            K_KEYBOARD_TYPE_ANSI as u32,
            0,
            &mut dead,
            &mut out,
        )
        .unwrap();
        assert_eq!(&out[..n], &[b'\r' as u16]);
    }

    #[test]
    fn secure_input_and_hotkey_registry() {
        let mut secure = SecureEventInput::new();
        assert!(!secure.is_enabled());
        assert_eq!(secure.enable(), NO_ERR);
        assert_eq!(secure.enable(), NO_ERR);
        assert!(secure.is_enabled());
        assert_eq!(secure.disable(), NO_ERR);
        assert!(secure.is_enabled());
        assert_eq!(secure.disable(), NO_ERR);
        assert!(!secure.is_enabled());

        let mut hk = HotKeyRegistry::new();
        let h = hk.register(0x00, 0x0100, 0x504F_4C59, 1).unwrap();
        assert_eq!(hk.register(0x00, 0x0100, 0x504F_4C59, 2), Err(EVENT_HOT_KEY_EXISTS_ERR));
        assert_eq!(hk.len(), 1);
        assert_eq!(hk.unregister(h), NO_ERR);
        assert_eq!(hk.unregister(h), EVENT_HOT_KEY_INVALID_ERR);
        assert!(hk.is_empty());
    }

    #[test]
    fn uc_key_translate_caps_option_ctrl_and_dead_keys() {
        let layout = build_us_keyboard_layout();
        assert_eq!(layout.len(), US_KEYBOARD_LAYOUT_BYTE_LEN);
        let mut dead = 0u32;
        let mut out = [0u16; 4];

        // CapsLock turns 'a' -> 'A' but keeps '1' -> '1'
        let n =
            uc_key_translate(&layout, 0x00, K_UC_KEY_ACTION_DOWN, K_UC_MOD_CAPS, 40, 0, &mut dead, &mut out).unwrap();
        assert_eq!(&out[..n], &[b'A' as u16]);
        let n =
            uc_key_translate(&layout, 0x12, K_UC_KEY_ACTION_DOWN, K_UC_MOD_CAPS, 40, 0, &mut dead, &mut out).unwrap();
        assert_eq!(&out[..n], &[b'1' as u16]);

        // Option+a -> å, Shift+Option+a -> Å, Option+p -> π, Option+2 -> ™
        let n =
            uc_key_translate(&layout, 0x00, K_UC_KEY_ACTION_DOWN, K_UC_MOD_OPTION, 40, 0, &mut dead, &mut out).unwrap();
        assert_eq!(&out[..n], &['å' as u16]);
        let n = uc_key_translate(
            &layout,
            0x00,
            K_UC_KEY_ACTION_DOWN,
            K_UC_MOD_OPTION | K_UC_MOD_SHIFT,
            40,
            0,
            &mut dead,
            &mut out,
        )
        .unwrap();
        assert_eq!(&out[..n], &['Å' as u16]);
        let n =
            uc_key_translate(&layout, 0x23, K_UC_KEY_ACTION_DOWN, K_UC_MOD_OPTION, 40, 0, &mut dead, &mut out).unwrap();
        assert_eq!(&out[..n], &['π' as u16]);
        let n =
            uc_key_translate(&layout, 0x13, K_UC_KEY_ACTION_DOWN, K_UC_MOD_OPTION, 40, 0, &mut dead, &mut out).unwrap();
        assert_eq!(&out[..n], &['™' as u16]);

        // Ctrl+C -> 0x03
        let n = uc_key_translate(&layout, 0x08, K_UC_KEY_ACTION_DOWN, K_UC_MOD_CONTROL, 40, 0, &mut dead, &mut out)
            .unwrap();
        assert_eq!(&out[..n], &[0x03]);

        // Dead key Option+e followed by 'e' -> 'é'
        let n =
            uc_key_translate(&layout, 0x0E, K_UC_KEY_ACTION_DOWN, K_UC_MOD_OPTION, 40, 0, &mut dead, &mut out).unwrap();
        assert_eq!(n, 0);
        assert_eq!(dead, 0x00B4);
        let n = uc_key_translate(&layout, 0x0E, K_UC_KEY_ACTION_DOWN, 0, 40, 0, &mut dead, &mut out).unwrap();
        assert_eq!(&out[..n], &['é' as u16]);
        assert_eq!(dead, 0);

        // NoDeadKeys option emits acute accent immediately
        let n = uc_key_translate(
            &layout,
            0x0E,
            K_UC_KEY_ACTION_DOWN,
            K_UC_MOD_OPTION,
            40,
            K_UC_KEY_TRANSLATE_NO_DEAD_KEYS_MASK,
            &mut dead,
            &mut out,
        )
        .unwrap();
        assert_eq!(&out[..n], &[0x00B4]);
        assert_eq!(dead, 0);
    }
}
