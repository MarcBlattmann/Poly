//! Public `Carbon.framework` / HIToolbox key, modifier, and TIS constants
//! (`<Carbon/HIToolbox/Events.h>`, `<Carbon/HIToolbox/TextInputSources.h>`)
//! plus lightweight state helpers for Chrome's Carbon imports.

/// Virtual key codes (`<HIToolbox/Events.h>`).
pub mod key_code {
    pub const ANSI_A: u16 = 0x00;
    pub const ANSI_S: u16 = 0x01;
    pub const ANSI_D: u16 = 0x02;
    pub const ANSI_F: u16 = 0x03;
    pub const ANSI_H: u16 = 0x04;
    pub const ANSI_G: u16 = 0x05;
    pub const ANSI_Z: u16 = 0x06;
    pub const ANSI_X: u16 = 0x07;
    pub const ANSI_C: u16 = 0x08;
    pub const ANSI_V: u16 = 0x09;
    pub const ANSI_B: u16 = 0x0B;
    pub const ANSI_Q: u16 = 0x0C;
    pub const ANSI_W: u16 = 0x0D;
    pub const ANSI_E: u16 = 0x0E;
    pub const ANSI_R: u16 = 0x0F;
    pub const RETURN: u16 = 0x24;
    pub const TAB: u16 = 0x30;
    pub const SPACE: u16 = 0x31;
    pub const DELETE: u16 = 0x33;
    pub const ESCAPE: u16 = 0x35;
    pub const COMMAND: u16 = 0x37;
    pub const SHIFT: u16 = 0x38;
    pub const CAPS_LOCK: u16 = 0x39;
    pub const OPTION: u16 = 0x3A;
    pub const CONTROL: u16 = 0x3B;
    pub const LEFT_ARROW: u16 = 0x7B;
    pub const RIGHT_ARROW: u16 = 0x7C;
    pub const DOWN_ARROW: u16 = 0x7D;
    pub const UP_ARROW: u16 = 0x7E;
}

/// Carbon modifier masks (`<HIToolbox/Events.h>`).
pub mod carbon_modifiers {
    pub const CMD_KEY: u32 = 1 << 8;
    pub const SHIFT_KEY: u32 = 1 << 9;
    pub const ALPHA_LOCK: u32 = 1 << 10;
    pub const OPTION_KEY: u32 = 1 << 11;
    pub const CONTROL_KEY: u32 = 1 << 12;
    pub const RIGHT_SHIFT_KEY: u32 = 1 << 13;
    pub const RIGHT_OPTION_KEY: u32 = 1 << 14;
    pub const RIGHT_CONTROL_KEY: u32 = 1 << 15;
}

/// Text Input Sources property keys (`<HIToolbox/TextInputSources.h>`).
pub const TIS_PROPERTY_INPUT_SOURCE_ID: &str = "TISPropertyInputSourceID";
pub const TIS_PROPERTY_UNICODE_KEY_LAYOUT_DATA: &str = "TISPropertyUnicodeKeyLayoutData";

/// Standard `OSStatus` codes.
pub const NO_ERR: i32 = 0;
pub const EVENT_NOT_HANDLED_ERR: i32 = -9874;
pub const EVENT_PARAMETER_NOT_FOUND_ERR: i32 = -9870;

/// Tracks `EnableSecureEventInput` / `DisableSecureEventInput` nesting.
#[derive(Debug, Default)]
pub struct SecureEventInput {
    depth: u32,
}

impl SecureEventInput {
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
