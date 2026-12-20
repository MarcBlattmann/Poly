//! `NSEvent`, `NSMenu`, `NSMenuItem`, `NSPasteboard`, and `NSCursor` models.

use crate::geometry::Point;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

/// `NSEventType` (`<AppKit/NSEvent.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u64)]
pub enum EventType {
    LeftMouseDown = 1,
    LeftMouseUp = 2,
    RightMouseDown = 3,
    RightMouseUp = 4,
    MouseMoved = 5,
    LeftMouseDragged = 6,
    RightMouseDragged = 7,
    MouseEntered = 8,
    MouseExited = 9,
    KeyDown = 10,
    KeyUp = 11,
    FlagsChanged = 12,
    AppKitDefined = 13,
    SystemDefined = 14,
    ApplicationDefined = 15,
    Periodic = 16,
    CursorUpdate = 17,
    ScrollWheel = 22,
    OtherMouseDown = 25,
    OtherMouseUp = 26,
    OtherMouseDragged = 27,
}

/// `NSEventMask` (`1 << event_type`, `NSEventMaskAny = u64::MAX`).
pub const EVENT_MASK_ANY: u64 = u64::MAX;

#[inline]
pub const fn event_mask_from_type(ty: EventType) -> u64 {
    1u64 << (ty as u64)
}

/// `NSEventModifierFlags` (`<AppKit/NSEvent.h>`).
pub mod modifier_flags {
    pub const CAPS_LOCK: u64 = 1 << 16;
    pub const SHIFT: u64 = 1 << 17;
    pub const CONTROL: u64 = 1 << 18;
    pub const OPTION: u64 = 1 << 19;
    pub const COMMAND: u64 = 1 << 20;
    pub const NUMERIC_PAD: u64 = 1 << 21;
    pub const HELP: u64 = 1 << 22;
    pub const FUNCTION: u64 = 1 << 23;
}

/// `NSEvent` value object.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub event_type: EventType,
    pub location: Point,
    pub modifier_flags: u64,
    pub timestamp: f64,
    pub window_number: i64,
    pub subtype: i16,
    pub data1: i64,
    pub data2: i64,
    pub key_code: u16,
    pub characters: String,
}

impl Event {
    /// `+[NSEvent otherEventWithType:NSEventTypeApplicationDefined ...]`.
    pub fn application_defined(
        location: Point,
        modifier_flags: u64,
        timestamp: f64,
        window_number: i64,
        subtype: i16,
        data1: i64,
        data2: i64,
    ) -> Self {
        Self {
            event_type: EventType::ApplicationDefined,
            location,
            modifier_flags,
            timestamp,
            window_number,
            subtype,
            data1,
            data2,
            key_code: 0,
            characters: String::new(),
        }
    }

    pub fn key_event(
        ty: EventType,
        key_code: u16,
        characters: &str,
        modifier_flags: u64,
        window_number: i64,
        timestamp: f64,
    ) -> Self {
        Self {
            event_type: ty,
            location: Point::ZERO,
            modifier_flags,
            timestamp,
            window_number,
            subtype: 0,
            data1: 0,
            data2: 0,
            key_code,
            characters: String::from(characters),
        }
    }

    #[inline]
    pub fn matches_mask(&self, mask: u64) -> bool {
        (mask & event_mask_from_type(self.event_type)) != 0
    }
}

/// `NSMenuItem` model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    pub title: String,
    pub key_equivalent: String,
    pub key_equivalent_modifier_mask: u64,
    pub action: Option<String>,
    pub tag: i64,
    pub state: i64,
    pub enabled: bool,
    pub hidden: bool,
    pub is_separator: bool,
    pub submenu: Option<Menu>,
}

impl MenuItem {
    pub fn new(title: &str, action: Option<&str>, key_equivalent: &str) -> Self {
        Self {
            title: String::from(title),
            key_equivalent: String::from(key_equivalent),
            key_equivalent_modifier_mask: modifier_flags::COMMAND,
            action: action.map(String::from),
            tag: 0,
            state: 0,
            enabled: true,
            hidden: false,
            is_separator: false,
            submenu: None,
        }
    }

    pub fn separator() -> Self {
        Self {
            title: String::new(),
            key_equivalent: String::new(),
            key_equivalent_modifier_mask: 0,
            action: None,
            tag: 0,
            state: 0,
            enabled: false,
            hidden: false,
            is_separator: true,
            submenu: None,
        }
    }
}

/// `NSMenu` model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    pub title: String,
    pub autoenables_items: bool,
    pub items: Vec<MenuItem>,
}

impl Menu {
    pub fn new(title: &str) -> Self {
        Self { title: String::from(title), autoenables_items: true, items: Vec::new() }
    }

    pub fn add_item(&mut self, item: MenuItem) {
        self.items.push(item);
    }

    pub fn insert_item(&mut self, item: MenuItem, index: usize) {
        let idx = index.min(self.items.len());
        self.items.insert(idx, item);
    }

    pub fn remove_item_at(&mut self, index: usize) -> Option<MenuItem> {
        if index < self.items.len() { Some(self.items.remove(index)) } else { None }
    }

    pub fn item_with_title(&self, title: &str) -> Option<&MenuItem> {
        self.items.iter().find(|i| i.title == title)
    }

    pub fn item_with_tag(&self, tag: i64) -> Option<&MenuItem> {
        self.items.iter().find(|i| i.tag == tag)
    }
}

/// Standard `NSPasteboard` names and type identifiers.
pub const PASTEBOARD_NAME_GENERAL: &str = "Apple CFPasteboard general";
pub const PASTEBOARD_NAME_DRAG: &str = "Apple CFPasteboard drag";
pub const PASTEBOARD_NAME_FIND: &str = "Apple CFPasteboard find";

pub const PASTEBOARD_TYPE_STRING: &str = "public.utf8-plain-text";
pub const PASTEBOARD_TYPE_HTML: &str = "public.html";
pub const PASTEBOARD_TYPE_RTF: &str = "public.rtf";
pub const PASTEBOARD_TYPE_PNG: &str = "public.png";
pub const PASTEBOARD_TYPE_TIFF: &str = "public.tiff";
pub const PASTEBOARD_TYPE_URL: &str = "public.url";
pub const PASTEBOARD_TYPE_FILE_URL: &str = "public.file-url";

/// `NSPasteboard` model.
#[derive(Debug, Clone)]
pub struct Pasteboard {
    pub name: String,
    pub change_count: i64,
    data: BTreeMap<String, Vec<u8>>,
}

impl Pasteboard {
    pub fn general() -> Self {
        Self::with_name(PASTEBOARD_NAME_GENERAL)
    }

    pub fn with_name(name: &str) -> Self {
        Self { name: String::from(name), change_count: 0, data: BTreeMap::new() }
    }

    pub fn clear_contents(&mut self) -> i64 {
        self.data.clear();
        self.change_count += 1;
        self.change_count
    }

    pub fn set_data(&mut self, bytes: Vec<u8>, ptype: &str) -> bool {
        self.data.insert(String::from(ptype), bytes);
        true
    }

    pub fn data_for_type(&self, ptype: &str) -> Option<&[u8]> {
        self.data.get(ptype).map(Vec::as_slice)
    }

    pub fn set_string(&mut self, text: &str, ptype: &str) -> bool {
        self.set_data(text.as_bytes().to_vec(), ptype)
    }

    pub fn string_for_type(&self, ptype: &str) -> Option<&str> {
        let bytes = self.data_for_type(ptype)?;
        core::str::from_utf8(bytes).ok()
    }

    pub fn types(&self) -> Vec<&str> {
        self.data.keys().map(String::as_str).collect()
    }
}

/// Standard `NSCursor` kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorKind {
    Arrow,
    IBeam,
    PointingHand,
    Crosshair,
    OpenHand,
    ClosedHand,
    ResizeLeftRight,
    ResizeUpDown,
}

/// `NSCursor` stack and visibility state.
#[derive(Debug, Clone)]
pub struct CursorStack {
    stack: Vec<CursorKind>,
    hide_count: u32,
}

impl Default for CursorStack {
    fn default() -> Self {
        Self { stack: alloc::vec![CursorKind::Arrow], hide_count: 0 }
    }
}

impl CursorStack {
    pub fn current(&self) -> CursorKind {
        self.stack.last().copied().unwrap_or(CursorKind::Arrow)
    }

    pub fn set(&mut self, kind: CursorKind) {
        if let Some(top) = self.stack.last_mut() {
            *top = kind;
        } else {
            self.stack.push(kind);
        }
    }

    pub fn push(&mut self, kind: CursorKind) {
        self.stack.push(kind);
    }

    pub fn pop(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        }
    }

    pub fn hide(&mut self) {
        self.hide_count = self.hide_count.saturating_add(1);
    }

    pub fn unhide(&mut self) {
        self.hide_count = self.hide_count.saturating_sub(1);
    }

    pub fn is_hidden(&self) -> bool {
        self.hide_count > 0
    }
}
