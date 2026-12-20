//! Cross-world drag-and-drop session negotiation and payload translation.
//!
//! Translates action bitmasks across:
//! - Wayland `wl_data_device_manager::dnd_action` (`COPY = 1`, `MOVE = 2`, `ASK = 4`)
//! - Win32 `DROPEFFECT_*` (`oleidl.h`: `COPY = 1`, `MOVE = 2`, `LINK = 4`)
//! - macOS `NSDragOperation` (`AppKit`: `COPY = 1`, `LINK = 2`, `MOVE = 16`)
//!
//! Inline text/HTML/image payloads are converted via [`ClipboardPayload`]
//! (`clipboard.rs`), and dragged file paths are mapped through [`HomeConfig`]
//! (`home.rs`) into the drop target's personality format.

use alloc::string::String;
use alloc::vec::Vec;

use crate::clipboard::{ClipboardError, ClipboardFormat, ClipboardPayload};
use crate::home::{HomeConfig, PathError, World};

// Wayland `wl_data_device_manager.dnd_action` bits.
pub const WL_DND_ACTION_NONE: u32 = 0;
pub const WL_DND_ACTION_COPY: u32 = 1 << 0;
pub const WL_DND_ACTION_MOVE: u32 = 1 << 1;
pub const WL_DND_ACTION_ASK: u32 = 1 << 2;

// Win32 `DROPEFFECT_*` flags (`oleidl.h`).
pub const DROPEFFECT_NONE: u32 = 0;
pub const DROPEFFECT_COPY: u32 = 1;
pub const DROPEFFECT_MOVE: u32 = 2;
pub const DROPEFFECT_LINK: u32 = 4;

// macOS `NSDragOperation` bitmask (`NSDragging.h`).
pub const NS_DRAG_OPERATION_NONE: u64 = 0;
pub const NS_DRAG_OPERATION_COPY: u64 = 1;
pub const NS_DRAG_OPERATION_LINK: u64 = 2;
pub const NS_DRAG_OPERATION_MOVE: u64 = 16;

/// Canonical drag-and-drop action bitset (usable as either a single chosen
/// action or a mask of allowed actions).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DndAction(u8);

impl DndAction {
    pub const NONE: Self = Self(0);
    pub const COPY: Self = Self(1 << 0);
    pub const MOVE: Self = Self(1 << 1);
    pub const LINK: Self = Self(1 << 2);

    /// Combine two action masks.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Intersect two action masks.
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Whether `self` contains all bits in `flag`.
    pub const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) == flag.0
    }

    /// Whether no actions are set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Raw canonical bitmask.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Convert from Wayland `wl_data_device_manager.dnd_action` bitmask.
    ///
    /// Wayland defines `COPY`, `MOVE`, and `ASK` (no separate `LINK` bit).
    /// `ASK` allows all three canonical actions for interactive choice.
    pub const fn from_wayland(mask: u32) -> Self {
        let mut bits = 0u8;
        if (mask & WL_DND_ACTION_COPY) != 0 {
            bits |= Self::COPY.0;
        }
        if (mask & WL_DND_ACTION_MOVE) != 0 {
            bits |= Self::MOVE.0;
        }
        if (mask & WL_DND_ACTION_ASK) != 0 {
            bits |= Self::COPY.0 | Self::MOVE.0 | Self::LINK.0;
        }
        Self(bits)
    }

    /// Convert to Wayland `wl_data_device_manager.dnd_action` bitmask.
    ///
    /// Because Wayland has no native `LINK` bit, a `LINK`-only mask degrades
    /// to `ASK` so the user/compositor can resolve the intent explicitly.
    pub const fn to_wayland(self) -> u32 {
        let mut out = WL_DND_ACTION_NONE;
        if self.contains(Self::COPY) {
            out |= WL_DND_ACTION_COPY;
        }
        if self.contains(Self::MOVE) {
            out |= WL_DND_ACTION_MOVE;
        }
        if self.contains(Self::LINK) && out == WL_DND_ACTION_NONE {
            out = WL_DND_ACTION_ASK;
        }
        out
    }

    /// Convert from Win32 `DROPEFFECT_*` bitmask.
    pub const fn from_win32(mask: u32) -> Self {
        let mut bits = 0u8;
        if (mask & DROPEFFECT_COPY) != 0 {
            bits |= Self::COPY.0;
        }
        if (mask & DROPEFFECT_MOVE) != 0 {
            bits |= Self::MOVE.0;
        }
        if (mask & DROPEFFECT_LINK) != 0 {
            bits |= Self::LINK.0;
        }
        Self(bits)
    }

    /// Convert to Win32 `DROPEFFECT_*` bitmask.
    pub const fn to_win32(self) -> u32 {
        let mut out = DROPEFFECT_NONE;
        if self.contains(Self::COPY) {
            out |= DROPEFFECT_COPY;
        }
        if self.contains(Self::MOVE) {
            out |= DROPEFFECT_MOVE;
        }
        if self.contains(Self::LINK) {
            out |= DROPEFFECT_LINK;
        }
        out
    }

    /// Convert from macOS `NSDragOperation` bitmask.
    pub const fn from_macos(mask: u64) -> Self {
        let mut bits = 0u8;
        if (mask & NS_DRAG_OPERATION_COPY) != 0 {
            bits |= Self::COPY.0;
        }
        if (mask & NS_DRAG_OPERATION_MOVE) != 0 {
            bits |= Self::MOVE.0;
        }
        if (mask & NS_DRAG_OPERATION_LINK) != 0 {
            bits |= Self::LINK.0;
        }
        Self(bits)
    }

    /// Convert to macOS `NSDragOperation` bitmask.
    pub const fn to_macos(self) -> u64 {
        let mut out = NS_DRAG_OPERATION_NONE;
        if self.contains(Self::COPY) {
            out |= NS_DRAG_OPERATION_COPY;
        }
        if self.contains(Self::MOVE) {
            out |= NS_DRAG_OPERATION_MOVE;
        }
        if self.contains(Self::LINK) {
            out |= NS_DRAG_OPERATION_LINK;
        }
        out
    }

    /// Decode a native action mask according to `world`.
    pub const fn from_world_mask(world: World, mask: u64) -> Self {
        match world {
            World::Linux => Self::from_wayland(mask as u32),
            World::Windows => Self::from_win32(mask as u32),
            World::MacOs => Self::from_macos(mask),
        }
    }

    /// Encode this action mask according to `world`.
    pub const fn to_world_mask(self, world: World) -> u64 {
        match world {
            World::Linux => self.to_wayland() as u64,
            World::Windows => self.to_win32() as u64,
            World::MacOs => self.to_macos(),
        }
    }

    /// Pick a single negotiated action from the intersection of `source_allowed`,
    /// `target_allowed`, and an optional `preferred` action.
    ///
    /// Preference order when `preferred` is absent or unavailable:
    /// `COPY` > `MOVE` > `LINK`.
    pub const fn negotiate(source_allowed: Self, target_allowed: Self, preferred: Self) -> Self {
        let common = source_allowed.intersection(target_allowed);
        if common.is_empty() {
            return Self::NONE;
        }
        let pref = common.intersection(preferred);
        if pref.contains(Self::COPY) {
            Self::COPY
        } else if pref.contains(Self::MOVE) {
            Self::MOVE
        } else if pref.contains(Self::LINK) {
            Self::LINK
        } else if common.contains(Self::COPY) {
            Self::COPY
        } else if common.contains(Self::MOVE) {
            Self::MOVE
        } else {
            Self::LINK
        }
    }
}

/// Lifecycle state of a cross-world drag-and-drop session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DndSessionState {
    /// Drag started by source, waiting for a target window.
    Active,
    /// Pointer is hovering over a target window.
    Hovering,
    /// Drop completed with a negotiated action.
    Dropped(DndAction),
    /// Drag was cancelled or dropped with no compatible action.
    Cancelled,
}

/// Offer presented by the source application at the start of a drag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DndOffer {
    pub source_world: World,
    pub allowed_actions: DndAction,
    pub preferred_action: DndAction,
    pub payload: ClipboardPayload,
}

impl DndOffer {
    /// Build an offer from a source world's raw native payload format and
    /// native action bitmask.
    pub fn from_native(
        source_world: World,
        native_action_mask: u64,
        format: ClipboardFormat,
        bytes: &[u8],
        home: &HomeConfig,
    ) -> Result<Self, ClipboardError> {
        let mut payload = ClipboardPayload::default();
        payload.insert_format(format, bytes, home)?;
        let allowed = DndAction::from_world_mask(source_world, native_action_mask);
        Ok(Self { source_world, allowed_actions: allowed, preferred_action: DndAction::COPY, payload })
    }

    /// Formats available to any target world (including lazily converted ones).
    pub fn offered_formats(&self) -> Vec<ClipboardFormat> {
        self.payload.offered_formats()
    }
}

/// Active cross-world drag-and-drop session coordinating source and target.
#[derive(Clone, Debug)]
pub struct DndSession {
    home: HomeConfig,
    offer: DndOffer,
    target_world: Option<World>,
    target_actions: DndAction,
    accepted_format: Option<ClipboardFormat>,
    negotiated_action: DndAction,
    position: (i32, i32),
    state: DndSessionState,
}

impl DndSession {
    /// Begin a new drag-and-drop session from `offer`.
    pub fn begin(home: HomeConfig, offer: DndOffer) -> Self {
        Self {
            home,
            offer,
            target_world: None,
            target_actions: DndAction::NONE,
            accepted_format: None,
            negotiated_action: DndAction::NONE,
            position: (0, 0),
            state: DndSessionState::Active,
        }
    }

    /// Current session state.
    pub fn state(&self) -> DndSessionState {
        self.state
    }

    /// Current pointer position in compositor coordinates.
    pub fn position(&self) -> (i32, i32) {
        self.position
    }

    /// Current target world, if the pointer is inside one.
    pub fn target_world(&self) -> Option<World> {
        self.target_world
    }

    /// Currently negotiated drop action.
    pub fn negotiated_action(&self) -> DndAction {
        self.negotiated_action
    }

    /// Currently negotiated action encoded in the target world's native bitmask.
    pub fn target_native_action(&self) -> u64 {
        match self.target_world {
            Some(world) => self.negotiated_action.to_world_mask(world),
            None => 0,
        }
    }

    /// Borrow the underlying offer.
    pub fn offer(&self) -> &DndOffer {
        &self.offer
    }

    /// Notify that the drag entered a target window of `world` at `(x, y)`.
    pub fn enter_target(&mut self, world: World, x: i32, y: i32, target_actions: DndAction) {
        if matches!(self.state, DndSessionState::Dropped(_) | DndSessionState::Cancelled) {
            return;
        }
        self.target_world = Some(world);
        self.position = (x, y);
        self.target_actions = target_actions;
        self.negotiated_action =
            DndAction::negotiate(self.offer.allowed_actions, self.target_actions, self.offer.preferred_action);
        self.accepted_format = None;
        self.state = DndSessionState::Hovering;
    }

    /// Update pointer position and target's allowed actions (e.g. modifier key change).
    pub fn update_motion(&mut self, x: i32, y: i32, target_actions: DndAction, preferred: DndAction) {
        if self.state != DndSessionState::Hovering {
            return;
        }
        self.position = (x, y);
        self.target_actions = target_actions;
        let pref = if preferred.is_empty() { self.offer.preferred_action } else { preferred };
        self.negotiated_action = DndAction::negotiate(self.offer.allowed_actions, self.target_actions, pref);
    }

    /// Select the format the target wishes to accept on drop.
    pub fn accept_format(&mut self, format: ClipboardFormat) -> bool {
        if self.state != DndSessionState::Hovering {
            return false;
        }
        if self.offer.offered_formats().contains(&format) {
            self.accepted_format = Some(format);
            true
        } else {
            false
        }
    }

    /// Complete the drag by dropping onto the current target.
    pub fn drop(&mut self) -> DndSessionState {
        if self.state != DndSessionState::Hovering || self.negotiated_action.is_empty() {
            self.state = DndSessionState::Cancelled;
        } else {
            self.state = DndSessionState::Dropped(self.negotiated_action);
        }
        self.state
    }

    /// Cancel the drag session.
    pub fn cancel(&mut self) {
        self.state = DndSessionState::Cancelled;
        self.negotiated_action = DndAction::NONE;
    }

    /// Materialize the dragged payload in `target_format` (converted via `clipboard.rs`).
    pub fn request_payload(&self, target_format: ClipboardFormat) -> Result<Vec<u8>, ClipboardError> {
        self.offer.payload.encode(target_format, &self.home)
    }

    /// Materialize the format accepted by the target via [`Self::accept_format`].
    pub fn take_accepted_payload(&self) -> Result<Vec<u8>, ClipboardError> {
        let fmt = self.accepted_format.ok_or(ClipboardError::FormatUnavailable)?;
        self.request_payload(fmt)
    }

    /// Translate the dragged file list into native paths for `target_world`.
    pub fn translated_files(&self, target_world: World) -> Result<Vec<String>, PathError> {
        let Some(files) = self.offer.payload.files.as_deref() else {
            return Ok(Vec::new());
        };
        let mut out = Vec::with_capacity(files.len());
        for f in files {
            out.push(self.home.from_canonical(f, target_world)?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::{decode_cf_hdrop, decode_cf_unicodetext, encode_cf_hdrop};
    use alloc::vec;

    fn home() -> HomeConfig {
        HomeConfig::new("alice")
    }

    #[test]
    fn action_bitmask_conversions_across_all_worlds() {
        // Wayland COPY|MOVE -> Win32 DROPEFFECT_COPY|MOVE -> macOS COPY|MOVE.
        let wl = DndAction::from_wayland(WL_DND_ACTION_COPY | WL_DND_ACTION_MOVE);
        assert_eq!(wl.to_win32(), DROPEFFECT_COPY | DROPEFFECT_MOVE);
        assert_eq!(wl.to_macos(), NS_DRAG_OPERATION_COPY | NS_DRAG_OPERATION_MOVE);

        // macOS LINK -> Win32 LINK -> Wayland ASK (no native link bit).
        let link = DndAction::from_macos(NS_DRAG_OPERATION_LINK);
        assert_eq!(link.to_win32(), DROPEFFECT_LINK);
        assert_eq!(link.to_wayland(), WL_DND_ACTION_ASK);

        // Round-trip from Win32 all flags.
        let win = DndAction::from_win32(DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK);
        assert_eq!(win.to_macos(), NS_DRAG_OPERATION_COPY | NS_DRAG_OPERATION_MOVE | NS_DRAG_OPERATION_LINK);

        // Negotiation prefers preferred if in common set, otherwise COPY > MOVE > LINK.
        assert_eq!(
            DndAction::negotiate(
                DndAction::COPY.union(DndAction::MOVE),
                DndAction::COPY.union(DndAction::MOVE),
                DndAction::MOVE
            ),
            DndAction::MOVE
        );
        assert_eq!(
            DndAction::negotiate(
                DndAction::COPY.union(DndAction::LINK),
                DndAction::MOVE.union(DndAction::LINK),
                DndAction::COPY
            ),
            DndAction::LINK
        );
        assert_eq!(DndAction::negotiate(DndAction::MOVE, DndAction::COPY, DndAction::NONE), DndAction::NONE);
    }

    #[test]
    fn drag_files_windows_to_macos_and_linux() {
        let h = home();
        let canonical = vec![String::from("/home/alice/Desktop/photo.png"), String::from("/tmp/notes.txt")];
        let hdrop = encode_cf_hdrop(&canonical, &h).unwrap();
        let offer = DndOffer::from_native(
            World::Windows,
            (DROPEFFECT_COPY | DROPEFFECT_MOVE) as u64,
            ClipboardFormat::WinHdrop,
            &hdrop,
            &h,
        )
        .unwrap();

        let mut session = DndSession::begin(h.clone(), offer);
        session.enter_target(
            World::MacOs,
            120,
            240,
            DndAction::from_macos(NS_DRAG_OPERATION_MOVE | NS_DRAG_OPERATION_LINK),
        );
        assert_eq!(session.negotiated_action(), DndAction::MOVE);
        assert_eq!(session.target_native_action(), NS_DRAG_OPERATION_MOVE);
        assert!(session.accept_format(ClipboardFormat::MacFileUrl));
        assert_eq!(session.drop(), DndSessionState::Dropped(DndAction::MOVE));

        let mac_urls = String::from_utf8(session.take_accepted_payload().unwrap()).unwrap();
        assert_eq!(mac_urls, "file:///Users/alice/Desktop/photo.png\nfile:///private/tmp/notes.txt");
        assert_eq!(
            session.translated_files(World::MacOs).unwrap(),
            vec!["/Users/alice/Desktop/photo.png", "/private/tmp/notes.txt"]
        );
        assert_eq!(
            session.translated_files(World::Windows).unwrap(),
            vec![r"C:\Users\alice\Desktop\photo.png", r"Z:\tmp\notes.txt"]
        );
        assert_eq!(
            decode_cf_hdrop(&session.request_payload(ClipboardFormat::WinHdrop).unwrap(), &h).unwrap(),
            canonical
        );
    }

    #[test]
    fn drag_text_linux_to_windows_and_cancel_when_incompatible() {
        let h = home();
        let offer = DndOffer::from_native(
            World::Linux,
            WL_DND_ACTION_COPY as u64,
            ClipboardFormat::LinuxUtf8Text,
            b"dragged\ntext",
            &h,
        )
        .unwrap();
        let mut session = DndSession::begin(h, offer);
        session.enter_target(World::Windows, 10, 20, DndAction::from_win32(DROPEFFECT_COPY));
        assert_eq!(session.target_native_action(), DROPEFFECT_COPY as u64);
        assert!(session.accept_format(ClipboardFormat::WinUnicodeText));
        assert_eq!(session.drop(), DndSessionState::Dropped(DndAction::COPY));
        let win_txt = decode_cf_unicodetext(&session.take_accepted_payload().unwrap()).unwrap();
        assert_eq!(win_txt, "dragged\ntext");

        // Incompatible action cancels drop cleanly.
        let offer2 = DndOffer::from_native(
            World::Linux,
            WL_DND_ACTION_MOVE as u64,
            ClipboardFormat::LinuxUtf8Text,
            b"nope",
            &home(),
        )
        .unwrap();
        let mut s2 = DndSession::begin(home(), offer2);
        s2.enter_target(World::Windows, 0, 0, DndAction::from_win32(DROPEFFECT_COPY));
        assert_eq!(s2.drop(), DndSessionState::Cancelled);
    }
}
