//! AppKit text attribute, font trait, image, notification, print, sharing
//! service, and touch bar string constants (public Apple SDK documentation).

// Attributed string attribute names (`<AppKit/NSAttributedString.h>`)
pub const BACKGROUND_COLOR_ATTRIBUTE_NAME: &str = "NSBackgroundColor";
pub const DOCUMENT_TYPE_DOCUMENT_ATTRIBUTE: &str = "DocumentType";
pub const FONT_ATTRIBUTE_NAME: &str = "NSFont";
pub const FOREGROUND_COLOR_ATTRIBUTE_NAME: &str = "NSColor";
pub const HTML_TEXT_DOCUMENT_TYPE: &str = "NSHTML";
pub const MARKED_CLAUSE_SEGMENT_ATTRIBUTE_NAME: &str = "NSMarkedClauseSegment";
pub const PARAGRAPH_STYLE_ATTRIBUTE_NAME: &str = "NSParagraphStyle";
pub const SHADOW_ATTRIBUTE_NAME: &str = "NSShadow";
pub const STRIKETHROUGH_STYLE_ATTRIBUTE_NAME: &str = "NSStrikethrough";
pub const UNDERLINE_COLOR_ATTRIBUTE_NAME: &str = "NSUnderlineColor";
pub const UNDERLINE_STYLE_ATTRIBUTE_NAME: &str = "NSUnderline";
pub const WRITING_DIRECTION_ATTRIBUTE_NAME: &str = "NSWritingDirection";
pub const TEXT_INPUT_REPLACEMENT_RANGE_ATTRIBUTE_NAME: &str = "NSTextInputReplacementRangeAttributeName";

// Font descriptor attribute names (`<AppKit/NSFontDescriptor.h>`)
pub const FONT_NAME_ATTRIBUTE: &str = "NSFontNameAttribute";
pub const FONT_SYMBOLIC_TRAIT: &str = "NSFontSymbolicTrait";
pub const FONT_TRAITS_ATTRIBUTE: &str = "NSFontTraitsAttribute";

// Image constants (`<AppKit/NSImage.h>`)
pub const IMAGE_HINT_CTM: &str = "NSImageHintCTM";
pub const IMAGE_NAME_APPLICATION_ICON: &str = "NSApplicationIcon";
pub const IMAGE_NAME_FOLDER: &str = "NSFolder";

// Notifications
pub const PREFERRED_SCROLLER_STYLE_DID_CHANGE_NOTIFICATION: &str = "NSPreferredScrollerStyleDidChangeNotification";
pub const TEXT_INPUT_CONTEXT_KEYBOARD_SELECTION_DID_CHANGE_NOTIFICATION: &str =
    "NSTextInputContextKeyboardSelectionDidChangeNotification";
pub const WORKSPACE_ACCESSIBILITY_DISPLAY_OPTIONS_DID_CHANGE_NOTIFICATION: &str =
    "NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification";
pub const WORKSPACE_ACTIVE_SPACE_DID_CHANGE_NOTIFICATION: &str = "NSWorkspaceActiveSpaceDidChangeNotification";
pub const WORKSPACE_DID_ACTIVATE_APPLICATION_NOTIFICATION: &str = "NSWorkspaceDidActivateApplicationNotification";
pub const WORKSPACE_SCREENS_DID_SLEEP_NOTIFICATION: &str = "NSWorkspaceScreensDidSleepNotification";
pub const WORKSPACE_SCREENS_DID_WAKE_NOTIFICATION: &str = "NSWorkspaceScreensDidWakeNotification";
pub const WORKSPACE_WILL_POWER_OFF_NOTIFICATION: &str = "NSWorkspaceWillPowerOffNotification";

// Print info attribute keys (`<AppKit/NSPrintInfo.h>`)
pub const PRINT_ALL_PAGES: &str = "NSPrintAllPages";
pub const PRINT_FIRST_PAGE: &str = "NSFirstPage";
pub const PRINT_LAST_PAGE: &str = "NSLastPage";

// Sharing service names (`<AppKit/NSSharingService.h>`)
pub const SHARING_SERVICE_NAME_ADD_TO_SAFARI_READING_LIST: &str = "com.apple.share.System.add-to-safari-reading-list";
pub const SHARING_SERVICE_NAME_COMPOSE_EMAIL: &str = "com.apple.share.Mail.compose";

// Touch Bar item identifiers (`<AppKit/NSTouchBarItem.h>`)
pub const TOUCH_BAR_ITEM_IDENTIFIER_CANDIDATE_LIST: &str = "com.apple.NSTouchBarItemIdentifierCandidateList";
pub const TOUCH_BAR_ITEM_IDENTIFIER_CHARACTER_PICKER: &str = "com.apple.NSTouchBarItemIdentifierCharacterPicker";
pub const TOUCH_BAR_ITEM_IDENTIFIER_FLEXIBLE_SPACE: &str = "NSTouchBarItemIdentifierFlexibleSpace";
