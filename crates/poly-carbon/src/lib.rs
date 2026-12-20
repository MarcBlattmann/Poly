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
pub const K_TIS_PROPERTY_INPUT_SOURCE_ID: &str = "TISPropertyInputSourceID";
pub const K_TIS_PROPERTY_UNICODE_KEY_LAYOUT_DATA: &str = "TISPropertyUnicodeKeyLayoutData";

/// ANSI keyboard type returned by `LMGetKbdType` / `LMGetKbdLast`.
pub const K_KEYBOARD_TYPE_ANSI: u8 = 40;

/// `UCKeyAction` values (`<CoreServices/UnicodeUtilities.h>`).
pub const K_UC_KEY_ACTION_DOWN: u16 = 0;
pub const K_UC_KEY_ACTION_UP: u16 = 1;
pub const K_UC_KEY_ACTION_AUTO_KEY: u16 = 2;
pub const K_UC_KEY_ACTION_DISPLAY: u16 = 3;

/// `UCKeyTranslate` option bit: ignore dead-key processing.
pub const K_UC_KEY_TRANSLATE_NO_DEAD_KEYS_BIT: u32 = 0;

/// `UCKeyboardLayout` format tag (`kUCKeyLayoutHeaderFormat`).
pub const K_UC_KEY_LAYOUT_HEADER_FORMAT: u16 = 0x0001;
pub const K_UC_KEY_MODIFIERS_TO_TABLE_NUM_FORMAT: u16 = 0x0001;
pub const K_UC_KEY_TO_CHAR_TABLE_INDEX_FORMAT: u16 = 0x0001;

// ---------------------------------------------------------------------------
// US QWERTY keycode -> (unshifted, shifted) UTF-16 table
// ---------------------------------------------------------------------------

const TABLE_SIZE: usize = 128;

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

/// Build a valid little-endian `UCKeyboardLayout` byte blob for US QWERTY.
///
/// Layout:
/// - 0..12: `UCKeyboardLayout` header (`keyboardTypeCount = 1`)
/// - 12..40: `UCKeyboardTypeHeader` (28 bytes)
/// - 40..56: `UCKeyModifiersToTableNum` (8 modifier states: unshifted, shift, caps)
/// - 56..72: `UCKeyToCharTableIndex` (2 tables of 128 UTF-16 entries each)
/// - 72..328: table 0 (unshifted)
/// - 328..584: table 1 (shifted)
pub fn build_us_keyboard_layout() -> Vec<u8> {
    let mod_offset: u32 = 40;
    let idx_offset: u32 = 56;
    let t0_offset: u32 = 72;
    let t1_offset: u32 = t0_offset + (TABLE_SIZE as u32) * 2;
    let total = (t1_offset as usize) + TABLE_SIZE * 2;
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

    // UCKeyModifiersToTableNum (default=0, modifiersCount=8)
    // Shift is modifier bit 1 (0x02), CapsLock is bit 2 (0x04).
    let mo = mod_offset as usize;
    out[mo..mo + 2].copy_from_slice(&K_UC_KEY_MODIFIERS_TO_TABLE_NUM_FORMAT.to_le_bytes());
    out[mo + 2..mo + 4].copy_from_slice(&0u16.to_le_bytes());
    out[mo + 4..mo + 8].copy_from_slice(&8u32.to_le_bytes());
    let table_map: [u8; 8] = [0, 0, 1, 1, 1, 1, 0, 0];
    out[mo + 8..mo + 16].copy_from_slice(&table_map);

    // UCKeyToCharTableIndex
    let io = idx_offset as usize;
    out[io..io + 2].copy_from_slice(&K_UC_KEY_TO_CHAR_TABLE_INDEX_FORMAT.to_le_bytes());
    out[io + 2..io + 4].copy_from_slice(&(TABLE_SIZE as u16).to_le_bytes());
    out[io + 4..io + 8].copy_from_slice(&2u32.to_le_bytes());
    out[io + 8..io + 12].copy_from_slice(&t0_offset.to_le_bytes());
    out[io + 12..io + 16].copy_from_slice(&t1_offset.to_le_bytes());

    let (base, shift) = us_qwerty_tables();
    for (i, &ch) in base.iter().enumerate() {
        let p = (t0_offset as usize) + i * 2;
        out[p..p + 2].copy_from_slice(&ch.to_le_bytes());
    }
    for (i, &ch) in shift.iter().enumerate() {
        let p = (t1_offset as usize) + i * 2;
        out[p..p + 2].copy_from_slice(&ch.to_le_bytes());
    }
    out
}

fn read_u16(buf: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(buf.get(off..off + 2)?.try_into().ok()?))
}

fn read_u32(buf: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(buf.get(off..off + 4)?.try_into().ok()?))
}

/// Clean-room implementation of `UCKeyTranslate`.
///
/// Parses the public `UCKeyboardLayout` header at `layout` and writes UTF-16
/// code units for `virtual_key_code` + `modifier_key_state` into `out_buf`.
/// Returns `Ok(written_len)` or `Err(OSStatus)`.
#[allow(clippy::too_many_arguments)]
pub fn uc_key_translate(
    layout: &[u8],
    virtual_key_code: u16,
    _key_action: u16,
    modifier_key_state: u32,
    keyboard_type: u32,
    _key_translate_options: u32,
    dead_key_state: &mut u32,
    out_buf: &mut [u16],
) -> Result<usize, i32> {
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
    let table_off = read_u32(layout, idx_off + 8 + table_num * 4).ok_or(PARAM_ERR)? as usize;
    let ch = read_u16(layout, table_off + (virtual_key_code as usize) * 2).ok_or(PARAM_ERR)?;
    if ch == 0 || ch == 0xFFFF {
        return Ok(0);
    }
    if out_buf.is_empty() {
        return Ok(0);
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
}
