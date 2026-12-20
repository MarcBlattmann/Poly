//! Clean state models for `IOHIDManager`, `IOHIDDevice`, `IOHIDElement`, and
//! `IOHIDValue`.

use crate::error::{IO_OBJECT_NULL, IoService};

/// `kIOHIDAccessTypeGranted`.
pub const kIOHIDAccessTypeGranted: u32 = 0;

/// Access status returned by `IOHIDCheckAccess`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum HidAccessType {
    Granted = 0,
    Denied = 1,
    Unknown = 2,
}

/// Returns the default HID access type (`Granted`).
pub fn check_access() -> u32 {
    HidAccessType::Granted as u32
}

/// Model of an `IOHIDManager` instance.
#[derive(Debug, Default)]
pub struct HidManagerState {
    pub opened: bool,
    pub scheduled: bool,
}

/// Model of an `IOHIDDevice` instance.
#[derive(Debug)]
pub struct HidDeviceState {
    pub service: IoService,
    pub opened: bool,
    pub scheduled: bool,
}

impl HidDeviceState {
    pub fn new(service: IoService) -> Self {
        Self { service, opened: false, scheduled: false }
    }
}

impl Default for HidDeviceState {
    fn default() -> Self {
        Self::new(IO_OBJECT_NULL)
    }
}

/// Model of an `IOHIDElement` instance.
#[derive(Debug, Default)]
pub struct HidElementState {
    pub element_type: u32,
    pub usage_page: u32,
    pub usage: u32,
    pub report_id: u32,
    pub report_size: u32,
    pub logical_min: isize,
    pub logical_max: isize,
}

/// Model of an `IOHIDValue` instance.
#[derive(Debug, Default)]
pub struct HidValueState {
    pub integer_value: isize,
    pub bytes: [u8; 8],
    pub length: isize,
}
