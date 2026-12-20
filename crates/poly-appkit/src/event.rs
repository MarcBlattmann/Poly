//! `NSEvent`, `NSMenu`, `NSMenuItem`, `NSPasteboard`, and `NSCursor` models.

use crate::geometry::Point;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use poly_bridge::clipboard::{ClipboardError, ClipboardFormat, ClipboardHub};
use poly_bridge::dnd::{
    DndAction, NS_DRAG_OPERATION_COPY, NS_DRAG_OPERATION_LINK, NS_DRAG_OPERATION_MOVE, NS_DRAG_OPERATION_NONE,
};
use poly_bridge::home::{HomeConfig, World};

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

/// Map an `NSPasteboard` type identifier (UTI) or wire format name to a
/// cross-world [`ClipboardFormat`].
pub fn pasteboard_type_to_format(ptype: &str) -> Option<ClipboardFormat> {
    ClipboardFormat::from_wire_name(ptype)
}

/// Map a cross-world [`ClipboardFormat`] to its macOS `NSPasteboard` UTI.
pub const fn format_to_pasteboard_type(format: ClipboardFormat) -> Option<&'static str> {
    match format {
        ClipboardFormat::MacUtf8Text => Some(PASTEBOARD_TYPE_STRING),
        ClipboardFormat::MacHtml => Some(PASTEBOARD_TYPE_HTML),
        ClipboardFormat::MacPng => Some(PASTEBOARD_TYPE_PNG),
        ClipboardFormat::MacTiff => Some(PASTEBOARD_TYPE_TIFF),
        ClipboardFormat::MacFileUrl => Some(PASTEBOARD_TYPE_FILE_URL),
        _ => None,
    }
}

/// `NSPasteboard` model backed by `poly-bridge::clipboard::ClipboardHub` so
/// macOS apps share text, HTML, PNG/TIFF/DIB images, and translated file URLs
/// seamlessly with Linux and Windows apps.
#[derive(Debug, Clone)]
pub struct Pasteboard {
    pub name: String,
    pub change_count: i64,
    data: BTreeMap<String, Vec<u8>>,
    hub: ClipboardHub,
}

impl Pasteboard {
    pub fn general() -> Self {
        Self::with_name(PASTEBOARD_NAME_GENERAL)
    }

    pub fn with_name(name: &str) -> Self {
        Self::with_name_and_home(name, HomeConfig::default())
    }

    pub fn with_name_and_home(name: &str, home: HomeConfig) -> Self {
        Self { name: String::from(name), change_count: 0, data: BTreeMap::new(), hub: ClipboardHub::new(home) }
    }

    /// Borrow the underlying cross-world [`ClipboardHub`].
    pub fn hub(&self) -> &ClipboardHub {
        &self.hub
    }

    /// Mutably borrow the underlying cross-world [`ClipboardHub`].
    pub fn hub_mut(&mut self) -> &mut ClipboardHub {
        &mut self.hub
    }

    /// Current `changeCount` (incremented on [`Self::clear_contents`] and
    /// [`Self::sync_from_hub`]).
    pub fn change_count(&self) -> i64 {
        self.change_count
    }

    pub fn clear_contents(&mut self) -> i64 {
        self.data.clear();
        self.hub.clear();
        self.change_count += 1;
        self.change_count
    }

    pub fn set_data(&mut self, bytes: Vec<u8>, ptype: &str) -> bool {
        if let Some(fmt) = pasteboard_type_to_format(ptype) {
            let _ = self.hub.add_format(fmt.world(), fmt, &bytes);
        }
        self.data.insert(String::from(ptype), bytes);
        true
    }

    pub fn data_for_type(&self, ptype: &str) -> Option<&[u8]> {
        self.data.get(ptype).map(Vec::as_slice)
    }

    /// Fetch `ptype`, falling back to lazy cross-world conversion through
    /// `poly-bridge` when the exact UTI was not stored directly.
    pub fn data_for_type_converted(&self, ptype: &str) -> Option<Vec<u8>> {
        if let Some(raw) = self.data.get(ptype) {
            return Some(raw.clone());
        }
        let fmt = pasteboard_type_to_format(ptype)?;
        self.hub.get_format(fmt).ok()
    }

    pub fn set_string(&mut self, text: &str, ptype: &str) -> bool {
        self.set_data(text.as_bytes().to_vec(), ptype)
    }

    pub fn string_for_type(&self, ptype: &str) -> Option<&str> {
        let bytes = self.data_for_type(ptype)?;
        core::str::from_utf8(bytes).ok()
    }

    /// Fetch UTF-8 string for `ptype`, falling back to lazy cross-world
    /// conversion through `poly-bridge` (e.g. `CF_UNICODETEXT`, `CF_HTML`,
    /// `text/uri-list`, or `CF_HDROP`).
    pub fn string_for_type_converted(&self, ptype: &str) -> Option<String> {
        if let Some(s) = self.string_for_type(ptype) {
            return Some(String::from(s));
        }
        let bytes = self.data_for_type_converted(ptype)?;
        String::from_utf8(bytes).ok()
    }

    /// Types declared directly on this pasteboard.
    pub fn types(&self) -> Vec<&str> {
        self.data.keys().map(String::as_str).collect()
    }

    /// All types available on this pasteboard, including macOS UTIs that can
    /// be lazily synthesized from the underlying [`ClipboardHub`].
    pub fn available_types(&self) -> Vec<&str> {
        let mut out = self.types();
        for fmt in self.hub.offered_for_world(World::MacOs) {
            if let Some(uti) = format_to_pasteboard_type(fmt)
                && !out.contains(&uti)
            {
                out.push(uti);
            }
        }
        out
    }

    /// Replace pasteboard contents from any world's encoded [`ClipboardFormat`],
    /// materializing all compatible macOS UTIs for immediate zero-copy lookup.
    pub fn set_from_format(
        &mut self,
        source_world: World,
        format: ClipboardFormat,
        bytes: &[u8],
    ) -> Result<i64, ClipboardError> {
        let mut next = ClipboardHub::new(self.hub.home().clone());
        next.set_format(source_world, format, bytes)?;
        Ok(self.sync_from_hub(&next))
    }

    /// Lazily encode the pasteboard's canonical contents into any target
    /// world's [`ClipboardFormat`].
    pub fn get_as_format(&self, format: ClipboardFormat) -> Result<Vec<u8>, ClipboardError> {
        self.hub.get_format(format)
    }

    /// Synchronize this pasteboard from a shared compositor [`ClipboardHub`],
    /// populating macOS-native UTIs (`public.utf8-plain-text`, `public.html`,
    /// `public.png`, `public.tiff`, `public.file-url`) and bumping
    /// `change_count`.
    pub fn sync_from_hub(&mut self, hub: &ClipboardHub) -> i64 {
        self.data.clear();
        self.hub = hub.clone();
        for fmt in hub.offered_for_world(World::MacOs) {
            if let (Some(uti), Ok(bytes)) = (format_to_pasteboard_type(fmt), hub.get_format(fmt)) {
                self.data.insert(String::from(uti), bytes);
            }
        }
        self.change_count += 1;
        self.change_count
    }
}

/// `NSDragOperation` constants (`<AppKit/NSDragging.h>`).
pub mod drag_operation {
    pub const NONE: u64 = super::NS_DRAG_OPERATION_NONE;
    pub const COPY: u64 = super::NS_DRAG_OPERATION_COPY;
    pub const LINK: u64 = super::NS_DRAG_OPERATION_LINK;
    pub const MOVE: u64 = super::NS_DRAG_OPERATION_MOVE;
}

/// `NSDraggingInfo` payload delivered to an `NSDraggingDestination`.
#[derive(Debug, Clone, PartialEq)]
pub struct DraggingInfo {
    pub window_number: i64,
    pub location: Point,
    pub source_operation_mask: u64,
    pub accepted_operation: u64,
    pub types: Vec<String>,
}

impl DraggingInfo {
    /// Convert this drag's native `NSDragOperation` mask into a canonical
    /// cross-world [`DndAction`].
    pub const fn source_action(&self) -> DndAction {
        DndAction::from_macos(self.source_operation_mask)
    }

    /// Update the accepted operation from a canonical cross-world [`DndAction`].
    pub fn set_accepted_action(&mut self, action: DndAction) {
        self.accepted_operation = action.to_macos();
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

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use poly_bridge::clipboard::{
        ImageRgba, decode_cf_dib, decode_cf_hdrop, decode_cf_html, decode_cf_unicodetext, encode_cf_hdrop,
        encode_cf_html, encode_cf_unicodetext, encode_png, encode_tiff,
    };

    #[test]
    fn pasteboard_bridges_text_html_images_and_files_with_linux_and_windows() {
        let home = HomeConfig::new("alice");
        let mut pb = Pasteboard::with_name_and_home(PASTEBOARD_NAME_GENERAL, home.clone());

        // Clear bumps change_count; set_* does not (matches AppKit NSPasteboard).
        assert_eq!(pb.change_count(), 0);
        assert_eq!(pb.clear_contents(), 1);
        assert!(pb.set_string("Hello 世界\nLine 2", PASTEBOARD_TYPE_STRING));
        assert_eq!(pb.change_count(), 1);
        assert_eq!(pb.string_for_type(PASTEBOARD_TYPE_STRING), Some("Hello 世界\nLine 2"));
        assert_eq!(pb.types(), vec![PASTEBOARD_TYPE_STRING]);

        // Read macOS pasteboard as Windows CF_UNICODETEXT and Linux UTF-8.
        let win_txt = pb.get_as_format(ClipboardFormat::WinUnicodeText).unwrap();
        assert_eq!(decode_cf_unicodetext(&win_txt).unwrap(), "Hello 世界\nLine 2");
        assert_eq!(pb.string_for_type_converted("text/plain;charset=utf-8").as_deref(), Some("Hello 世界\nLine 2"));

        // Import Windows CF_UNICODETEXT + CF_HTML into NSPasteboard.
        let mut win_hub = ClipboardHub::new(home.clone());
        win_hub
            .set_format(World::Windows, ClipboardFormat::WinUnicodeText, &encode_cf_unicodetext("Alpha\r\nBeta"))
            .unwrap();
        win_hub.add_format(World::Windows, ClipboardFormat::WinHtml, &encode_cf_html("<b>Poly</b>")).unwrap();
        let cc = pb.sync_from_hub(&win_hub);
        assert_eq!(cc, 2);
        assert_eq!(pb.string_for_type(PASTEBOARD_TYPE_STRING), Some("Alpha\nBeta"));
        assert_eq!(pb.string_for_type(PASTEBOARD_TYPE_HTML), Some("<b>Poly</b>"));
        assert_eq!(decode_cf_html(&pb.get_as_format(ClipboardFormat::WinHtml).unwrap()).unwrap(), "<b>Poly</b>");

        // PNG <-> TIFF <-> CF_DIB lazy conversion through Pasteboard.
        let img = ImageRgba::new(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 128]).unwrap();
        let png = encode_png(&img).unwrap();
        pb.clear_contents();
        assert!(pb.set_data(png.clone(), PASTEBOARD_TYPE_PNG));
        assert_eq!(pb.types(), vec![PASTEBOARD_TYPE_PNG]);
        assert!(pb.available_types().contains(&PASTEBOARD_TYPE_TIFF));
        let tiff = pb.data_for_type_converted(PASTEBOARD_TYPE_TIFF).unwrap();
        assert_eq!(tiff, encode_tiff(&img).unwrap());
        let dib = pb.data_for_type_converted("CF_DIB").unwrap();
        assert_eq!(decode_cf_dib(&dib).unwrap(), img);

        // File list round-trip: Windows CF_HDROP -> macOS public.file-url -> Linux text/uri-list.
        let canonical = vec![String::from("/home/alice/Documents/spec.pdf"), String::from("/tmp/log.txt")];
        let hdrop = encode_cf_hdrop(&canonical, &home).unwrap();
        pb.set_from_format(World::Windows, ClipboardFormat::WinHdrop, &hdrop).unwrap();
        assert_eq!(
            pb.string_for_type(PASTEBOARD_TYPE_FILE_URL),
            Some("file:///Users/alice/Documents/spec.pdf\nfile:///private/tmp/log.txt")
        );
        let uri_list = pb.string_for_type_converted("text/uri-list").unwrap();
        assert_eq!(uri_list, "file:///home/alice/Documents/spec.pdf\r\nfile:///tmp/log.txt\r\n");
        assert_eq!(decode_cf_hdrop(&pb.get_as_format(ClipboardFormat::WinHdrop).unwrap(), &home).unwrap(), canonical);
    }

    #[test]
    fn dragging_info_converts_ns_drag_operations() {
        let mut info = DraggingInfo {
            window_number: 1,
            location: Point::new(10.0, 20.0),
            source_operation_mask: drag_operation::COPY | drag_operation::MOVE,
            accepted_operation: drag_operation::NONE,
            types: vec![String::from(PASTEBOARD_TYPE_FILE_URL)],
        };
        assert_eq!(info.source_action(), DndAction::COPY.union(DndAction::MOVE));
        info.set_accepted_action(DndAction::MOVE);
        assert_eq!(info.accepted_operation, drag_operation::MOVE);
    }
}
