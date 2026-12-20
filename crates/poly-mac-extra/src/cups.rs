//! Clean-room CUPS / IPP / HTTP / PWG state and helpers for `libcups.2.dylib`.
//!
//! References: RFC 8010/8011 (IPP/1.1), PWG 5101.1 (Media Standardized Names),
//! and public CUPS 2.x API documentation (`cups.h`, `ipp.h`, `http.h`, `pwg.h`).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

// ----- IPP status codes (RFC 8011 / `ipp.h`) -----
pub const IPP_STATUS_OK: i32 = 0x0000;
pub const IPP_STATUS_ERROR_BAD_REQUEST: i32 = 0x0400;
pub const IPP_STATUS_ERROR_NOT_FOUND: i32 = 0x0406;
pub const IPP_STATUS_ERROR_SERVICE_UNAVAILABLE: i32 = 0x0502;

// ----- IPP tag values (RFC 8010 / `ipp.h`) -----
pub const IPP_TAG_ZERO: i32 = 0x00;
pub const IPP_TAG_OPERATION: i32 = 0x01;
pub const IPP_TAG_JOB: i32 = 0x02;
pub const IPP_TAG_PRINTER: i32 = 0x04;
pub const IPP_TAG_UNSUPPORTED_GROUP: i32 = 0x05;
pub const IPP_TAG_INTEGER: i32 = 0x21;
pub const IPP_TAG_BOOLEAN: i32 = 0x22;
pub const IPP_TAG_ENUM: i32 = 0x23;
pub const IPP_TAG_STRING: i32 = 0x30;
pub const IPP_TAG_RESOLUTION: i32 = 0x32;
pub const IPP_TAG_RANGE: i32 = 0x33;
pub const IPP_TAG_BEGIN_COLLECTION: i32 = 0x34;
pub const IPP_TAG_TEXT: i32 = 0x41;
pub const IPP_TAG_NAME: i32 = 0x42;
pub const IPP_TAG_KEYWORD: i32 = 0x44;
pub const IPP_TAG_URI: i32 = 0x45;
pub const IPP_TAG_CHARSET: i32 = 0x47;
pub const IPP_TAG_LANGUAGE: i32 = 0x48;
pub const IPP_TAG_MIMETYPE: i32 = 0x49;

/// Mask applied by CUPS to strip the `IPP_TAG_COPY` bit when comparing tags.
pub const IPP_TAG_CUPS_MASK: i32 = 0x7fffffff;

/// Default CUPS daemon port (`ippPort()`).
pub const DEFAULT_IPP_PORT: i32 = 631;

/// Null-terminated static C strings returned by CUPS getters.
pub const CUPS_OK_STRING: &[u8] = b"successful-ok\0";
pub const CUPS_DEFAULT_SERVER: &[u8] = b"localhost\0";
pub const CUPS_DEFAULT_USER: &[u8] = b"nobody\0";
pub const CUPS_DEFAULT_USER_AGENT: &[u8] = b"CUPS/2.3\0";

/// Public `cups_dest_t` layout (`cups.h`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct CupsDest {
    pub name: *const u8,
    pub instance: *const u8,
    pub is_default: i32,
    pub num_options: i32,
    pub options: *const CupsOption,
}

/// Public `cups_option_t` layout (`cups.h`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct CupsOption {
    pub name: *const u8,
    pub value: *const u8,
}

/// Public `pwg_media_t` layout (`pwg.h`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PwgMedia {
    pub pwg: *const u8,
    pub legacy: *const u8,
    pub ppd: *const u8,
    pub width: i32,
    pub length: i32,
}

/// Standard PWG media entry returned by `pwgMediaForSize`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaEntry {
    pub pwg: &'static [u8],
    pub legacy: &'static [u8],
    pub ppd: &'static [u8],
    /// Width in hundredths of a millimeter (PWG units).
    pub width: i32,
    /// Length in hundredths of a millimeter (PWG units).
    pub length: i32,
}

/// Common standard PWG media sizes (widths/lengths in 1/100 mm, PWG 5101.1).
pub const STANDARD_MEDIA: &[MediaEntry] = &[
    MediaEntry { pwg: b"na_letter_8.5x11in\0", legacy: b"Letter\0", ppd: b"Letter\0", width: 21590, length: 27940 },
    MediaEntry { pwg: b"na_legal_8.5x14in\0", legacy: b"Legal\0", ppd: b"Legal\0", width: 21590, length: 35560 },
    MediaEntry { pwg: b"na_ledger_11x17in\0", legacy: b"Tabloid\0", ppd: b"Tabloid\0", width: 27940, length: 43180 },
    MediaEntry { pwg: b"iso_a4_210x297mm\0", legacy: b"A4\0", ppd: b"A4\0", width: 21000, length: 29700 },
    MediaEntry { pwg: b"iso_a3_297x420mm\0", legacy: b"A3\0", ppd: b"A3\0", width: 29700, length: 42000 },
    MediaEntry { pwg: b"iso_a5_148x210mm\0", legacy: b"A5\0", ppd: b"A5\0", width: 14800, length: 21000 },
    MediaEntry { pwg: b"na_index-4x6_4x6in\0", legacy: b"4x6\0", ppd: b"4x6\0", width: 10160, length: 15240 },
    MediaEntry { pwg: b"na_number-10_4.125x9.5in\0", legacy: b"Env10\0", ppd: b"Env10\0", width: 10477, length: 24130 },
];

/// Finds the closest standard PWG media size within 5 mm (500 units).
pub fn find_pwg_media(width: i32, length: i32) -> Option<&'static MediaEntry> {
    if width <= 0 || length <= 0 {
        return None;
    }
    const TOLERANCE: i32 = 500;
    STANDARD_MEDIA.iter().find(|m| (m.width - width).abs() <= TOLERANCE && (m.length - length).abs() <= TOLERANCE)
}

/// Resolution value stored inside an IPP attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IppResolution {
    pub xres: i32,
    pub yres: i32,
    pub units: i32,
}

/// Range value stored inside an IPP attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IppRange {
    pub lower: i32,
    pub upper: i32,
}

/// Strongly-typed value inside an [`IppAttribute`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IppValue {
    Boolean(bool),
    Integer(i32),
    Range(IppRange),
    Resolution(IppResolution),
    String(Vec<u8>),
    /// Opaque pointer to a nested `ipp_t` collection (0 = none).
    Collection(usize),
}

/// Single IPP attribute inside an [`IppMessage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IppAttribute {
    pub group_tag: i32,
    pub value_tag: i32,
    pub name: Vec<u8>,
    pub values: Vec<IppValue>,
}

impl IppAttribute {
    /// Returns the attribute name without trailing NUL.
    pub fn name_bytes(&self) -> &[u8] {
        let end = self.name.iter().position(|&b| b == 0).unwrap_or(self.name.len());
        &self.name[..end]
    }

    /// Number of values in this attribute.
    pub fn count(&self) -> i32 {
        self.values.len() as i32
    }

    /// Returns the integer value at `element`, or `0` if out of range / wrong kind.
    pub fn get_integer(&self, element: usize) -> i32 {
        match self.values.get(element) {
            Some(IppValue::Integer(v)) => *v,
            Some(IppValue::Boolean(b)) => i32::from(*b),
            _ => 0,
        }
    }

    /// Returns the range value at `element`, storing upper in `Option<i32>`.
    pub fn get_range(&self, element: usize) -> Option<IppRange> {
        match self.values.get(element) {
            Some(IppValue::Range(r)) => Some(*r),
            _ => None,
        }
    }

    /// Returns the resolution value at `element`.
    pub fn get_resolution(&self, element: usize) -> Option<IppResolution> {
        match self.values.get(element) {
            Some(IppValue::Resolution(r)) => Some(*r),
            _ => None,
        }
    }

    /// Returns the NUL-terminated string bytes at `element`, if any.
    pub fn get_string(&self, element: usize) -> Option<&[u8]> {
        match self.values.get(element) {
            Some(IppValue::String(s)) => Some(s.as_slice()),
            _ => None,
        }
    }

    /// Returns the collection handle at `element`, or `0`.
    pub fn get_collection(&self, element: usize) -> usize {
        match self.values.get(element) {
            Some(IppValue::Collection(ptr)) => *ptr,
            _ => 0,
        }
    }
}

/// Ensures a byte slice is stored with a single trailing NUL byte.
pub fn to_c_bytes(bytes: &[u8]) -> Vec<u8> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let mut out = Vec::with_capacity(end + 1);
    out.extend_from_slice(&bytes[..end]);
    out.push(0);
    out
}

/// Clean-room in-memory representation of a CUPS `ipp_t` message.
#[derive(Debug, Clone)]
pub struct IppMessage {
    pub major: u8,
    pub minor: u8,
    pub operation_or_status: i32,
    pub attributes: Vec<IppAttribute>,
    pub cursor: usize,
}

impl Default for IppMessage {
    fn default() -> Self {
        Self::new()
    }
}

impl IppMessage {
    /// Creates an empty IPP/2.0 message (`ippNew`).
    pub fn new() -> Self {
        Self { major: 2, minor: 0, operation_or_status: IPP_STATUS_OK, attributes: Vec::new(), cursor: 0 }
    }

    /// Creates a new IPP request message (`ippNewRequest`).
    pub fn new_request(op: i32) -> Self {
        let mut msg = Self::new();
        msg.operation_or_status = op;
        msg.add_string(IPP_TAG_OPERATION, IPP_TAG_CHARSET, b"attributes-charset", b"utf-8");
        msg.add_string(IPP_TAG_OPERATION, IPP_TAG_LANGUAGE, b"attributes-natural-language", b"en-us");
        msg
    }

    /// Sets IPP protocol version (`ippSetVersion`). Returns `true` for valid versions.
    pub fn set_version(&mut self, major: i32, minor: i32) -> bool {
        if !(1..=2).contains(&major) || !(0..=9).contains(&minor) {
            return false;
        }
        self.major = major as u8;
        self.minor = minor as u8;
        true
    }

    /// Returns the status code (`ippGetStatusCode`).
    pub fn status_code(&self) -> i32 {
        self.operation_or_status
    }

    fn push_attr(&mut self, group_tag: i32, value_tag: i32, name: &[u8], values: Vec<IppValue>) -> usize {
        let idx = self.attributes.len();
        self.attributes.push(IppAttribute { group_tag, value_tag, name: to_c_bytes(name), values });
        idx
    }

    pub fn add_boolean(&mut self, group_tag: i32, name: &[u8], value: bool) -> usize {
        self.push_attr(group_tag, IPP_TAG_BOOLEAN, name, vec![IppValue::Boolean(value)])
    }

    pub fn add_integer(&mut self, group_tag: i32, value_tag: i32, name: &[u8], value: i32) -> usize {
        self.push_attr(group_tag, value_tag, name, vec![IppValue::Integer(value)])
    }

    pub fn add_range(&mut self, group_tag: i32, name: &[u8], lower: i32, upper: i32) -> usize {
        self.push_attr(group_tag, IPP_TAG_RANGE, name, vec![IppValue::Range(IppRange { lower, upper })])
    }

    pub fn add_string(&mut self, group_tag: i32, value_tag: i32, name: &[u8], value: &[u8]) -> usize {
        self.push_attr(group_tag, value_tag, name, vec![IppValue::String(to_c_bytes(value))])
    }

    pub fn add_strings(&mut self, group_tag: i32, value_tag: i32, name: &[u8], values: &[&[u8]]) -> usize {
        let vals = values.iter().map(|v| IppValue::String(to_c_bytes(v))).collect();
        self.push_attr(group_tag, value_tag, name, vals)
    }

    pub fn add_collection(&mut self, group_tag: i32, name: &[u8], value: usize) -> usize {
        self.push_attr(group_tag, IPP_TAG_BEGIN_COLLECTION, name, vec![IppValue::Collection(value)])
    }

    pub fn add_collections(&mut self, group_tag: i32, name: &[u8], values: &[usize]) -> usize {
        let vals = values.iter().map(|&v| IppValue::Collection(v)).collect();
        self.push_attr(group_tag, IPP_TAG_BEGIN_COLLECTION, name, vals)
    }

    /// Finds an attribute by name and optional type/group tag (`ippFindAttribute`).
    pub fn find_attribute(&mut self, name: &[u8], value_tag: i32) -> Option<usize> {
        let target = to_c_bytes(name);
        let want_tag = value_tag & IPP_TAG_CUPS_MASK;
        for (i, attr) in self.attributes.iter().enumerate() {
            if attr.name == target && (want_tag == IPP_TAG_ZERO || attr.value_tag == want_tag) {
                self.cursor = i;
                return Some(i);
            }
        }
        None
    }

    /// Resets the cursor and returns the first attribute index (`ippFirstAttribute`).
    pub fn first_attribute(&mut self) -> Option<usize> {
        if self.attributes.is_empty() {
            None
        } else {
            self.cursor = 0;
            Some(0)
        }
    }

    /// Advances the cursor and returns the next attribute index (`ippNextAttribute`).
    pub fn next_attribute(&mut self) -> Option<usize> {
        if self.cursor + 1 < self.attributes.len() {
            self.cursor += 1;
            Some(self.cursor)
        } else {
            None
        }
    }

    /// Removes the attribute at index `idx` (`ippDeleteAttribute`).
    pub fn delete_attribute(&mut self, idx: usize) -> bool {
        if idx >= self.attributes.len() {
            return false;
        }
        self.attributes.remove(idx);
        if self.cursor >= self.attributes.len() {
            self.cursor = self.attributes.len().saturating_sub(1);
        }
        true
    }

    /// Copies an attribute from `src` into `self`.
    pub fn copy_attribute(&mut self, attr: &IppAttribute) -> usize {
        let idx = self.attributes.len();
        self.attributes.push(attr.clone());
        idx
    }

    /// Basic structural validation (`ippValidateAttributes`).
    pub fn validate_attributes(&self) -> bool {
        self.attributes.iter().all(|a| !a.name_bytes().is_empty())
    }
}

/// Global CUPS client state (last error, server name, user name).
#[derive(Debug, Clone)]
pub struct CupsState {
    pub last_error: i32,
    pub last_error_msg: String,
}

impl Default for CupsState {
    fn default() -> Self {
        Self::new()
    }
}

impl CupsState {
    pub const fn new() -> Self {
        Self { last_error: IPP_STATUS_OK, last_error_msg: String::new() }
    }

    pub fn set_ok(&mut self) {
        self.last_error = IPP_STATUS_OK;
        self.last_error_msg.clear();
    }

    pub fn set_unavailable(&mut self) {
        self.last_error = IPP_STATUS_ERROR_SERVICE_UNAVAILABLE;
    }

    pub fn last_error_cstr(&self) -> &'static [u8] {
        match self.last_error {
            IPP_STATUS_OK => CUPS_OK_STRING,
            IPP_STATUS_ERROR_BAD_REQUEST => b"client-error-bad-request\0",
            IPP_STATUS_ERROR_NOT_FOUND => b"client-error-not-found\0",
            IPP_STATUS_ERROR_SERVICE_UNAVAILABLE => b"server-error-service-unavailable\0",
            _ => b"unknown-error\0",
        }
    }
}
