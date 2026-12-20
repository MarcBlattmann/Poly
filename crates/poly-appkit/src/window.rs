//! `NSWindow` and `NSPanel` models (spec sheets
//! `objc:NSWindow.initWithContentRect:styleMask:backing:defer:`,
//! `objc:NSWindow+frameRectForContentRect:styleMask:`,
//! `objc:NSWindow+contentRectForFrameRect:styleMask:`,
//! `objc:NSWindow.@title`, `objc:NSWindow.@backingScaleFactor`,
//! `objc:NSWindow.makeKeyAndOrderFront:`, `objc:NSWindow.close`).

use crate::appearance::AppearanceId;
use crate::application::ActivationPolicy;
use crate::geometry::{Point, Rect, Size};
use crate::screen::Screen;
use alloc::string::String;
use alloc::vec::Vec;

/// Default title bar heights observed on macOS 27.0.
pub const TITLE_BAR_HEIGHT: f64 = 32.0;
pub const UTILITY_TITLE_BAR_HEIGHT: f64 = 24.0;
pub const HUD_TITLE_BAR_HEIGHT: f64 = 19.0;

/// `NSWindowStyleMask` (`<AppKit/NSWindow.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowStyleMask(pub u64);

impl WindowStyleMask {
    pub const BORDERLESS: u64 = 0;
    pub const TITLED: u64 = 1 << 0;
    pub const CLOSABLE: u64 = 1 << 1;
    pub const MINIATURIZABLE: u64 = 1 << 2;
    pub const RESIZABLE: u64 = 1 << 3;
    pub const UTILITY_WINDOW: u64 = 1 << 4;
    pub const DOC_MODAL_WINDOW: u64 = 1 << 6;
    pub const NONACTIVATING_PANEL: u64 = 1 << 7;
    pub const TEXTURED_BACKGROUND: u64 = 1 << 8;
    pub const UNIFIED_TITLE_AND_TOOLBAR: u64 = 1 << 12;
    pub const HUD_WINDOW: u64 = 1 << 13;
    pub const FULL_SCREEN: u64 = 1 << 14;
    pub const FULL_SIZE_CONTENT_VIEW: u64 = 1 << 15;

    #[inline]
    pub const fn new(bits: u64) -> Self {
        Self(bits)
    }

    #[inline]
    pub const fn contains(self, flag: u64) -> bool {
        (self.0 & flag) != 0
    }
}

/// `NSBackingStoreType` (`<AppKit/NSGraphics.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u64)]
pub enum BackingStoreType {
    Retained = 0,
    Nonretained = 1,
    Buffered = 2,
}

/// `NSWindowOrderingMode` (`<AppKit/NSWindow.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum WindowOrderingMode {
    Below = -1,
    Out = 0,
    Above = 1,
}

/// `NSWindowTitleVisibility` (`<AppKit/NSWindow.h>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum WindowTitleVisibility {
    Visible = 0,
    Hidden = 1,
}

/// Standard `NSWindowLevel` values.
pub const NORMAL_WINDOW_LEVEL: i64 = 0;
pub const FLOATING_WINDOW_LEVEL: i64 = 3;
pub const STATUS_WINDOW_LEVEL: i64 = 25;

/// Errors raised by `NSWindow` methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowError {
    /// `setTitle:nil` raises `NSInternalInconsistencyException` and leaves the
    /// old title untouched.
    NilTitle,
}

/// Events emitted by window lifecycle operations (for notifications/delegate).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowEvent {
    WillClose,
    ShouldClose,
    DidBecomeKey,
    DidResignKey,
    DidBecomeMain,
    DidResignMain,
}

/// `+[NSWindow frameRectForContentRect:styleMask:]` (class method).
///
/// Reflects the exact decoration rules from the spec sheet:
/// - borderless or resizable-only: 0 pt
/// - titled without full-size content view: 32 pt
/// - titled + utility bit: 24 pt
/// - titled + HUD bit: 19 pt
/// - full-size content view: 0 pt
pub fn frame_rect_for_content_rect(content_rect: Rect, style_mask: WindowStyleMask) -> Rect {
    let extra = decoration_height_for_class(style_mask);
    Rect::new(content_rect.origin.x, content_rect.origin.y, content_rect.size.width, content_rect.size.height + extra)
}

/// `+[NSWindow contentRectForFrameRect:styleMask:]` (class method).
pub fn content_rect_for_frame_rect(frame_rect: Rect, style_mask: WindowStyleMask) -> Rect {
    let extra = decoration_height_for_class(style_mask);
    Rect::new(frame_rect.origin.x, frame_rect.origin.y, frame_rect.size.width, frame_rect.size.height - extra)
}

fn decoration_height_for_class(style_mask: WindowStyleMask) -> f64 {
    if !style_mask.contains(WindowStyleMask::TITLED) || style_mask.contains(WindowStyleMask::FULL_SIZE_CONTENT_VIEW) {
        return 0.0;
    }
    if style_mask.contains(WindowStyleMask::HUD_WINDOW) {
        HUD_TITLE_BAR_HEIGHT
    } else if style_mask.contains(WindowStyleMask::UTILITY_WINDOW) {
        UTILITY_TITLE_BAR_HEIGHT
    } else {
        TITLE_BAR_HEIGHT
    }
}

/// Decoration height for an `NSWindow` instance (observed: even with
/// `UtilityWindow` or `HUDWindow` bits, a plain `NSWindow` uses 32 pt; an
/// `NSPanel` uses 24 pt / 19 pt).
fn decoration_height_for_instance(style_mask: WindowStyleMask, is_panel: bool) -> f64 {
    if is_panel {
        return decoration_height_for_class(style_mask);
    }
    if !style_mask.contains(WindowStyleMask::TITLED) || style_mask.contains(WindowStyleMask::FULL_SIZE_CONTENT_VIEW) {
        0.0
    } else {
        TITLE_BAR_HEIGHT
    }
}

/// Unique identifier for a window within a host/runtime window table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowId(pub i64);

/// First-responder token: either the window itself or a view id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponderRef {
    Window(WindowId),
    View(u64),
    FieldEditor { field_view_id: u64 },
}

#[derive(Debug, Clone)]
pub struct Window {
    pub id: WindowId,
    pub is_panel: bool,
    pub frame: Rect,
    pub style_mask: WindowStyleMask,
    pub backing: BackingStoreType,
    pub deferred: bool,
    pub title: String,
    pub title_visibility: WindowTitleVisibility,
    pub titlebar_appears_transparent: bool,
    pub represented_filename: String,
    pub visible: bool,
    pub key: bool,
    pub main: bool,
    pub miniaturized: bool,
    pub alpha_value: f64,
    pub opaque: bool,
    pub level: i64,
    pub min_size: Size,
    pub max_size: Size,
    pub released_when_closed: bool,
    pub has_toolbar: bool,
    pub has_delegate: bool,
    pub appearance_override: Option<AppearanceId>,
    pub screen: Screen,
    pub content_view_id: Option<u64>,
    pub first_responder: ResponderRef,
    pub close_notification_count: usize,
    pub events: Vec<WindowEvent>,
}

impl Window {
    /// `-[NSWindow initWithContentRect:styleMask:backing:defer:]`.
    pub fn new(
        id: WindowId,
        content_rect: Rect,
        style_mask: WindowStyleMask,
        backing: BackingStoreType,
        defer: bool,
        screen: Screen,
    ) -> Self {
        Self::new_inner(id, false, content_rect, style_mask, backing, defer, screen)
    }

    /// `-[NSPanel initWithContentRect:styleMask:backing:defer:]`.
    pub fn new_panel(
        id: WindowId,
        content_rect: Rect,
        style_mask: WindowStyleMask,
        backing: BackingStoreType,
        defer: bool,
        screen: Screen,
    ) -> Self {
        Self::new_inner(id, true, content_rect, style_mask, backing, defer, screen)
    }

    fn new_inner(
        id: WindowId,
        is_panel: bool,
        content_rect: Rect,
        style_mask: WindowStyleMask,
        backing: BackingStoreType,
        defer: bool,
        screen: Screen,
    ) -> Self {
        let extra = decoration_height_for_instance(style_mask, is_panel);
        let frame = Rect::new(
            content_rect.origin.x,
            content_rect.origin.y,
            content_rect.size.width,
            content_rect.size.height + extra,
        );
        let min_size = if style_mask.contains(WindowStyleMask::TITLED) {
            Size::new(0.0, extra.max(TITLE_BAR_HEIGHT))
        } else {
            Size::ZERO
        };
        Self {
            id,
            is_panel,
            frame,
            style_mask,
            backing,
            deferred: defer,
            title: String::new(),
            title_visibility: WindowTitleVisibility::Visible,
            titlebar_appears_transparent: false,
            represented_filename: String::new(),
            visible: false,
            key: false,
            main: false,
            miniaturized: false,
            alpha_value: 1.0,
            opaque: true,
            level: NORMAL_WINDOW_LEVEL,
            min_size,
            max_size: Size::new(10_000.0, 10_000.0),
            released_when_closed: true,
            has_toolbar: false,
            has_delegate: false,
            appearance_override: None,
            screen,
            content_view_id: None,
            first_responder: ResponderRef::Window(id),
            close_notification_count: 0,
            events: Vec::new(),
        }
    }

    /// `-[NSWindow windowNumber]` (always positive).
    #[inline]
    pub fn window_number(&self) -> i64 {
        self.id.0
    }

    /// `-[NSWindow backingScaleFactor]`.
    #[inline]
    pub fn backing_scale_factor(&self) -> f64 {
        self.screen.backing_scale_factor
    }

    /// `-[NSWindow canBecomeKeyWindow]`.
    #[inline]
    pub fn can_become_key_window(&self) -> bool {
        self.style_mask.contains(WindowStyleMask::TITLED) || self.style_mask.contains(WindowStyleMask::RESIZABLE)
    }

    /// `-[NSWindow canBecomeMainWindow]` (for prohibited policy/default tests).
    #[inline]
    pub fn can_become_main_window(&self, policy: ActivationPolicy) -> bool {
        if policy == ActivationPolicy::Prohibited {
            return false;
        }
        self.style_mask.contains(WindowStyleMask::TITLED) && !self.is_panel
    }

    /// `-[NSWindow frameRectForContentRect:]`.
    pub fn frame_rect_for_content_rect(&self, content_rect: Rect) -> Rect {
        let extra = decoration_height_for_instance(self.style_mask, self.is_panel);
        Rect::new(
            content_rect.origin.x,
            content_rect.origin.y,
            content_rect.size.width,
            content_rect.size.height + extra,
        )
    }

    /// `-[NSWindow contentRectForFrameRect:]`.
    pub fn content_rect_for_frame_rect(&self, frame_rect: Rect) -> Rect {
        let extra = decoration_height_for_instance(self.style_mask, self.is_panel);
        Rect::new(frame_rect.origin.x, frame_rect.origin.y, frame_rect.size.width, frame_rect.size.height - extra)
    }

    /// `-[NSWindow contentLayoutRect]` in content view coordinates.
    pub fn content_layout_rect(&self) -> Rect {
        let cr = self.content_rect_for_frame_rect(self.frame);
        let inset_top = if self.style_mask.contains(WindowStyleMask::TITLED)
            && self.style_mask.contains(WindowStyleMask::FULL_SIZE_CONTENT_VIEW)
        {
            TITLE_BAR_HEIGHT
        } else {
            0.0
        };
        Rect::new(0.0, 0.0, cr.size.width, (cr.size.height - inset_top).max(0.0))
    }

    /// `-[NSWindow setFrameOrigin:]`.
    pub fn set_frame_origin(&mut self, origin: Point) {
        self.frame.origin = origin;
    }

    /// `-[NSWindow setFrame:display:]`.
    pub fn set_frame(&mut self, frame: Rect) {
        self.frame = frame;
    }

    /// `-[NSWindow setContentSize:]`. Keeps the top-left corner fixed by
    /// shifting `frame.origin.y` by the height delta.
    pub fn set_content_size(&mut self, size: Size) {
        let old_top = self.frame.max_y();
        let extra = decoration_height_for_instance(self.style_mask, self.is_panel);
        let new_h = size.height + extra;
        self.frame.size = Size::new(size.width, new_h);
        self.frame.origin.y = old_top - new_h;
    }

    /// `-[NSWindow setTitle:]`. Copies string; `None` returns `WindowError::NilTitle`
    /// and preserves the existing title.
    pub fn set_title(&mut self, title: Option<&str>) -> Result<(), WindowError> {
        let Some(t) = title else {
            return Err(WindowError::NilTitle);
        };
        self.title.clear();
        self.title.push_str(t);
        Ok(())
    }

    /// `-[NSWindow setRepresentedFilename:]` (does not alter title or frame).
    pub fn set_represented_filename(&mut self, path: &str) {
        self.represented_filename.clear();
        self.represented_filename.push_str(path);
    }

    /// `-[NSWindow setTitleWithRepresentedFilename:]`.
    pub fn set_title_with_represented_filename(&mut self, path: &str) {
        self.set_represented_filename(path);
        let trimmed = path.trim_end_matches('/');
        if let Some(pos) = trimmed.rfind('/') {
            let last = &trimmed[pos + 1..];
            let dir = if pos == 0 { "/" } else { &trimmed[..pos] };
            self.title = alloc::format!("{last}  —  {dir}");
        } else {
            self.title = String::from(path);
        }
    }

    /// `-[NSWindow makeKeyAndOrderFront:]`.
    /// Under `ActivationPolicy::Prohibited` the window becomes visible, never
    /// key and never main (no key/main notifications).
    pub fn make_key_and_order_front(&mut self, policy: ActivationPolicy) {
        self.visible = true;
        if policy != ActivationPolicy::Prohibited && self.can_become_key_window() {
            if !self.key {
                self.key = true;
                self.events.push(WindowEvent::DidBecomeKey);
            }
            if self.can_become_main_window(policy) && !self.main {
                self.main = true;
                self.events.push(WindowEvent::DidBecomeMain);
            }
        }
    }

    pub fn order_front(&mut self) {
        self.visible = true;
    }

    pub fn order_back(&mut self) {
        self.visible = true;
    }

    pub fn order_front_regardless(&mut self) {
        self.visible = true;
    }

    pub fn order_out(&mut self) {
        self.visible = false;
        self.key = false;
        self.main = false;
    }

    pub fn order_window(&mut self, mode: WindowOrderingMode) {
        match mode {
            WindowOrderingMode::Out => self.order_out(),
            WindowOrderingMode::Above | WindowOrderingMode::Below => self.visible = true,
        }
    }

    /// `-[NSWindow close]`. Idempotent: closing an already-hidden window does
    /// not post `NSWindowWillCloseNotification` a second time, and never calls
    /// `windowShouldClose:`.
    pub fn close(&mut self) -> bool {
        if !self.visible {
            return false;
        }
        self.visible = false;
        self.key = false;
        self.main = false;
        self.close_notification_count += 1;
        self.events.push(WindowEvent::WillClose);
        true
    }

    /// `-[NSWindow performClose:]`.
    /// Does nothing if not closable; otherwise asks `should_close` first and
    /// closes only if it returns `true`.
    pub fn perform_close<F>(&mut self, should_close: F) -> bool
    where
        F: FnOnce(&Window) -> bool,
    {
        if !self.style_mask.contains(WindowStyleMask::CLOSABLE) {
            return false;
        }
        self.events.push(WindowEvent::ShouldClose);
        if !should_close(self) {
            return false;
        }
        self.close()
    }

    /// `-[NSWindow makeFirstResponder:]` for a responder accepting focus.
    pub fn make_first_responder(&mut self, responder: Option<ResponderRef>, accepts: bool) -> bool {
        let Some(r) = responder else {
            self.first_responder = ResponderRef::Window(self.id);
            return true;
        };
        if !accepts {
            // Spec: makeFirstResponder: of a label returns YES while keeping
            // the existing window first responder.
            return true;
        }
        self.first_responder = r;
        true
    }

    pub fn end_editing(&mut self) {
        if matches!(self.first_responder, ResponderRef::FieldEditor { .. }) {
            self.first_responder = ResponderRef::Window(self.id);
        }
    }
}
