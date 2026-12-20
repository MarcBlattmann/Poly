//! AppKit accessibility string constants and C functions (176 Chrome x64
//! imports). Values and logic live in `poly_appkit::accessibility`.

use alloc::string::String;
use alloc::vec;
use core::ffi::{c_char, c_void};
use core::ptr;
use poly_appkit::accessibility::*;

use crate::{CFConstStr, Shared, __CFConstantStringClassReference, lock};

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

unsafe extern "C" {
    fn CFStringCreateWithBytes(
        alloc: *const c_void,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external_representation: u8,
    ) -> *const c_void;
    fn CFStringGetCString(the_string: *const c_void, buffer: *mut c_char, buffer_size: isize, encoding: u32) -> u8;
    fn CFStringGetLength(the_string: *const c_void) -> isize;
}

pub(crate) fn cfstring_to_rust(s: *const c_void) -> Option<String> {
    if s.is_null() {
        return None;
    }
    // SAFETY: caller passes a valid CFStringRef (or null, checked above).
    let len = unsafe { CFStringGetLength(s) };
    if len <= 0 {
        return Some(String::new());
    }
    let cap = (len as usize).saturating_mul(4).saturating_add(1).min(65536);
    let mut buf = vec![0u8; cap];
    // SAFETY: `buf` is writable for `cap` bytes.
    let ok = unsafe { CFStringGetCString(s, buf.as_mut_ptr().cast(), cap as isize, K_CF_STRING_ENCODING_UTF8) };
    if ok == 0 {
        return None;
    }
    let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    core::str::from_utf8(&buf[..nul]).ok().map(String::from)
}

pub(crate) fn rust_to_cfstring(text: &str) -> *const c_void {
    // SAFETY: `text` bytes are valid UTF-8 for the duration of the copy.
    unsafe {
        CFStringCreateWithBytes(ptr::null(), text.as_ptr(), text.len() as isize, K_CF_STRING_ENCODING_UTF8, 0)
    }
}

macro_rules! ax_str {
    ($sym:ident, $data:ident, $val:expr) => {
        static $data: CFConstStr = CFConstStr {
            isa: &raw const __CFConstantStringClassReference,
            info: 0x07C8,
            data: $val.as_ptr(),
            len: $val.len(),
        };
        #[unsafe(no_mangle)]
        pub static $sym: Shared<*const CFConstStr> = Shared(&raw const $data);
    };
}

// Functions (6)
#[unsafe(no_mangle)]
pub extern "C" fn NSAccessibilityActionDescription(action: *const c_void) -> *const c_void {
    let desc = cfstring_to_rust(action).map(|s| action_description(&s)).unwrap_or("");
    rust_to_cfstring(desc)
}

#[unsafe(no_mangle)]
pub extern "C" fn NSAccessibilityRoleDescription(role: *const c_void, subrole: *const c_void) -> *const c_void {
    let role_s = cfstring_to_rust(role).unwrap_or_default();
    let sub_s = cfstring_to_rust(subrole);
    rust_to_cfstring(role_description(&role_s, sub_s.as_deref()))
}

#[unsafe(no_mangle)]
pub extern "C" fn NSAccessibilityPostNotification(element: u64, notification: *const c_void) {
    let name = cfstring_to_rust(notification).unwrap_or_default();
    lock().ax_log.post(element, &name, false);
}

#[unsafe(no_mangle)]
pub extern "C" fn NSAccessibilityPostNotificationWithUserInfo(
    element: u64,
    notification: *const c_void,
    user_info: *const c_void,
) {
    let name = cfstring_to_rust(notification).unwrap_or_default();
    lock().ax_log.post(element, &name, !user_info.is_null());
}

#[unsafe(no_mangle)]
pub extern "C" fn NSAccessibilityUnignoredAncestor(element: u64) -> u64 {
    element
}

#[unsafe(no_mangle)]
pub extern "C" fn NSAccessibilityUnignoredChildren(original_children: *const c_void) -> *const c_void {
    original_children
}

// Notifications
ax_str!(NSAccessibilityAnnouncementRequestedNotification, D_AX_N01, AX_ANNOUNCEMENT_REQUESTED_NOTIFICATION);
ax_str!(NSAccessibilityApplicationActivatedNotification, D_AX_N02, AX_APPLICATION_ACTIVATED_NOTIFICATION);
ax_str!(NSAccessibilityApplicationDeactivatedNotification, D_AX_N03, AX_APPLICATION_DEACTIVATED_NOTIFICATION);
ax_str!(NSAccessibilityApplicationHiddenNotification, D_AX_N04, AX_APPLICATION_HIDDEN_NOTIFICATION);
ax_str!(NSAccessibilityApplicationShownNotification, D_AX_N05, AX_APPLICATION_SHOWN_NOTIFICATION);
ax_str!(NSAccessibilityCreatedNotification, D_AX_N06, AX_CREATED_NOTIFICATION);
ax_str!(NSAccessibilityDrawerCreatedNotification, D_AX_N07, AX_DRAWER_CREATED_NOTIFICATION);
ax_str!(NSAccessibilityFocusedUIElementChangedNotification, D_AX_N08, AX_FOCUSED_UI_ELEMENT_CHANGED_NOTIFICATION);
ax_str!(NSAccessibilityFocusedWindowChangedNotification, D_AX_N09, AX_FOCUSED_WINDOW_CHANGED_NOTIFICATION);
ax_str!(NSAccessibilityHelpTagCreatedNotification, D_AX_N10, AX_HELP_TAG_CREATED_NOTIFICATION);
ax_str!(NSAccessibilityLayoutChangedNotification, D_AX_N11, AX_LAYOUT_CHANGED_NOTIFICATION);
ax_str!(NSAccessibilityMainWindowChangedNotification, D_AX_N12, AX_MAIN_WINDOW_CHANGED_NOTIFICATION);
ax_str!(NSAccessibilityMovedNotification, D_AX_N13, AX_MOVED_NOTIFICATION);
ax_str!(NSAccessibilityResizedNotification, D_AX_N14, AX_RESIZED_NOTIFICATION);
ax_str!(NSAccessibilityRowCollapsedNotification, D_AX_N15, AX_ROW_COLLAPSED_NOTIFICATION);
ax_str!(NSAccessibilityRowCountChangedNotification, D_AX_N16, AX_ROW_COUNT_CHANGED_NOTIFICATION);
ax_str!(NSAccessibilityRowExpandedNotification, D_AX_N17, AX_ROW_EXPANDED_NOTIFICATION);
ax_str!(NSAccessibilitySelectedCellsChangedNotification, D_AX_N18, AX_SELECTED_CELLS_CHANGED_NOTIFICATION);
ax_str!(NSAccessibilitySelectedChildrenChangedNotification, D_AX_N19, AX_SELECTED_CHILDREN_CHANGED_NOTIFICATION);
ax_str!(NSAccessibilitySelectedChildrenMovedNotification, D_AX_N20, AX_SELECTED_CHILDREN_MOVED_NOTIFICATION);
ax_str!(NSAccessibilitySelectedColumnsChangedNotification, D_AX_N21, AX_SELECTED_COLUMNS_CHANGED_NOTIFICATION);
ax_str!(NSAccessibilitySelectedRowsChangedNotification, D_AX_N22, AX_SELECTED_ROWS_CHANGED_NOTIFICATION);
ax_str!(NSAccessibilitySelectedTextChangedNotification, D_AX_N23, AX_SELECTED_TEXT_CHANGED_NOTIFICATION);
ax_str!(NSAccessibilitySheetCreatedNotification, D_AX_N24, AX_SHEET_CREATED_NOTIFICATION);
ax_str!(NSAccessibilityTitleChangedNotification, D_AX_N25, AX_TITLE_CHANGED_NOTIFICATION);
ax_str!(NSAccessibilityUIElementDestroyedNotification, D_AX_N26, AX_UI_ELEMENT_DESTROYED_NOTIFICATION);
ax_str!(NSAccessibilityUnitsChangedNotification, D_AX_N27, AX_UNITS_CHANGED_NOTIFICATION);
ax_str!(NSAccessibilityValueChangedNotification, D_AX_N28, AX_VALUE_CHANGED_NOTIFICATION);
ax_str!(NSAccessibilityWindowCreatedNotification, D_AX_N29, AX_WINDOW_CREATED_NOTIFICATION);
ax_str!(NSAccessibilityWindowDeminiaturizedNotification, D_AX_N30, AX_WINDOW_DEMINIATURIZED_NOTIFICATION);
ax_str!(NSAccessibilityWindowMiniaturizedNotification, D_AX_N31, AX_WINDOW_MINIATURIZED_NOTIFICATION);
ax_str!(NSAccessibilityWindowMovedNotification, D_AX_N32, AX_WINDOW_MOVED_NOTIFICATION);
ax_str!(NSAccessibilityWindowResizedNotification, D_AX_N33, AX_WINDOW_RESIZED_NOTIFICATION);

// Actions
ax_str!(NSAccessibilityCancelAction, D_AX_A01, AX_CANCEL_ACTION);
ax_str!(NSAccessibilityConfirmAction, D_AX_A02, AX_CONFIRM_ACTION);
ax_str!(NSAccessibilityDecrementAction, D_AX_A03, AX_DECREMENT_ACTION);
ax_str!(NSAccessibilityIncrementAction, D_AX_A04, AX_INCREMENT_ACTION);
ax_str!(NSAccessibilityPressAction, D_AX_A05, AX_PRESS_ACTION);
ax_str!(NSAccessibilityShowMenuAction, D_AX_A06, AX_SHOW_MENU_ACTION);

// Roles
ax_str!(NSAccessibilityButtonRole, D_AX_R01, AX_BUTTON_ROLE);
ax_str!(NSAccessibilityCellRole, D_AX_R02, AX_CELL_ROLE);
ax_str!(NSAccessibilityCheckBoxRole, D_AX_R03, AX_CHECK_BOX_ROLE);
ax_str!(NSAccessibilityColorWellRole, D_AX_R04, AX_COLOR_WELL_ROLE);
ax_str!(NSAccessibilityColumnRole, D_AX_R05, AX_COLUMN_ROLE);
ax_str!(NSAccessibilityComboBoxRole, D_AX_R06, AX_COMBO_BOX_ROLE);
ax_str!(NSAccessibilityDisclosureTriangleRole, D_AX_R07, AX_DISCLOSURE_TRIANGLE_ROLE);
ax_str!(NSAccessibilityGridRole, D_AX_R08, AX_GRID_ROLE);
ax_str!(NSAccessibilityGroupRole, D_AX_R09, AX_GROUP_ROLE);
ax_str!(NSAccessibilityHelpTagRole, D_AX_R10, AX_HELP_TAG_ROLE);
ax_str!(NSAccessibilityImageRole, D_AX_R11, AX_IMAGE_ROLE);
ax_str!(NSAccessibilityIncrementorRole, D_AX_R12, AX_INCREMENTOR_ROLE);
ax_str!(NSAccessibilityLevelIndicatorRole, D_AX_R13, AX_LEVEL_INDICATOR_ROLE);
ax_str!(NSAccessibilityLinkRole, D_AX_R14, AX_LINK_ROLE);
ax_str!(NSAccessibilityListRole, D_AX_R15, AX_LIST_ROLE);
ax_str!(NSAccessibilityMenuBarRole, D_AX_R16, AX_MENU_BAR_ROLE);
ax_str!(NSAccessibilityMenuItemRole, D_AX_R17, AX_MENU_ITEM_ROLE);
ax_str!(NSAccessibilityMenuRole, D_AX_R18, AX_MENU_ROLE);
ax_str!(NSAccessibilityOutlineRole, D_AX_R19, AX_OUTLINE_ROLE);
ax_str!(NSAccessibilityPopUpButtonRole, D_AX_R20, AX_POP_UP_BUTTON_ROLE);
ax_str!(NSAccessibilityProgressIndicatorRole, D_AX_R21, AX_PROGRESS_INDICATOR_ROLE);
ax_str!(NSAccessibilityRadioButtonRole, D_AX_R22, AX_RADIO_BUTTON_ROLE);
ax_str!(NSAccessibilityRadioGroupRole, D_AX_R23, AX_RADIO_GROUP_ROLE);
ax_str!(NSAccessibilityRowRole, D_AX_R24, AX_ROW_ROLE);
ax_str!(NSAccessibilityScrollAreaRole, D_AX_R25, AX_SCROLL_AREA_ROLE);
ax_str!(NSAccessibilityScrollBarRole, D_AX_R26, AX_SCROLL_BAR_ROLE);
ax_str!(NSAccessibilitySliderRole, D_AX_R27, AX_SLIDER_ROLE);
ax_str!(NSAccessibilitySplitterRole, D_AX_R28, AX_SPLITTER_ROLE);
ax_str!(NSAccessibilityStaticTextRole, D_AX_R29, AX_STATIC_TEXT_ROLE);
ax_str!(NSAccessibilityTabGroupRole, D_AX_R30, AX_TAB_GROUP_ROLE);
ax_str!(NSAccessibilityTableRole, D_AX_R31, AX_TABLE_ROLE);
ax_str!(NSAccessibilityTextAreaRole, D_AX_R32, AX_TEXT_AREA_ROLE);
ax_str!(NSAccessibilityTextFieldRole, D_AX_R33, AX_TEXT_FIELD_ROLE);
ax_str!(NSAccessibilityToolbarRole, D_AX_R34, AX_TOOLBAR_ROLE);

// Subroles
ax_str!(NSAccessibilityContentListSubrole, D_AX_S01, AX_CONTENT_LIST_SUBROLE);
ax_str!(NSAccessibilityDefinitionListSubrole, D_AX_S02, AX_DEFINITION_LIST_SUBROLE);
ax_str!(NSAccessibilityOutlineRowSubrole, D_AX_S03, AX_OUTLINE_ROW_SUBROLE);
ax_str!(NSAccessibilitySecureTextFieldSubrole, D_AX_S04, AX_SECURE_TEXT_FIELD_SUBROLE);
ax_str!(NSAccessibilityTabButtonSubrole, D_AX_S05, AX_TAB_BUTTON_SUBROLE);

// Attributes
ax_str!(NSAccessibilityChildrenAttribute, D_AX_AT01, AX_CHILDREN_ATTRIBUTE);
ax_str!(NSAccessibilityChildrenInNavigationOrderAttribute, D_AX_AT02, AX_CHILDREN_IN_NAVIGATION_ORDER_ATTRIBUTE);
ax_str!(NSAccessibilityColumnCountAttribute, D_AX_AT03, AX_COLUMN_COUNT_ATTRIBUTE);
ax_str!(NSAccessibilityColumnHeaderUIElementsAttribute, D_AX_AT04, AX_COLUMN_HEADER_UI_ELEMENTS_ATTRIBUTE);
ax_str!(NSAccessibilityColumnIndexRangeAttribute, D_AX_AT05, AX_COLUMN_INDEX_RANGE_ATTRIBUTE);
ax_str!(NSAccessibilityColumnsAttribute, D_AX_AT06, AX_COLUMNS_ATTRIBUTE);
ax_str!(NSAccessibilityContentsAttribute, D_AX_AT07, AX_CONTENTS_ATTRIBUTE);
ax_str!(NSAccessibilityDescriptionAttribute, D_AX_AT08, AX_DESCRIPTION_ATTRIBUTE);
ax_str!(NSAccessibilityDisclosedByRowAttribute, D_AX_AT09, AX_DISCLOSED_BY_ROW_ATTRIBUTE);
ax_str!(NSAccessibilityDisclosedRowsAttribute, D_AX_AT10, AX_DISCLOSED_ROWS_ATTRIBUTE);
ax_str!(NSAccessibilityDisclosingAttribute, D_AX_AT11, AX_DISCLOSING_ATTRIBUTE);
ax_str!(NSAccessibilityDisclosureLevelAttribute, D_AX_AT12, AX_DISCLOSURE_LEVEL_ATTRIBUTE);
ax_str!(NSAccessibilityEnabledAttribute, D_AX_AT13, AX_ENABLED_ATTRIBUTE);
ax_str!(NSAccessibilityExpandedAttribute, D_AX_AT14, AX_EXPANDED_ATTRIBUTE);
ax_str!(NSAccessibilityFocusedAttribute, D_AX_AT15, AX_FOCUSED_ATTRIBUTE);
ax_str!(NSAccessibilityHeaderAttribute, D_AX_AT16, AX_HEADER_ATTRIBUTE);
ax_str!(NSAccessibilityHelpAttribute, D_AX_AT17, AX_HELP_ATTRIBUTE);
ax_str!(NSAccessibilityHorizontalScrollBarAttribute, D_AX_AT18, AX_HORIZONTAL_SCROLL_BAR_ATTRIBUTE);
ax_str!(NSAccessibilityIdentifierAttribute, D_AX_AT19, AX_IDENTIFIER_ATTRIBUTE);
ax_str!(NSAccessibilityIndexAttribute, D_AX_AT20, AX_INDEX_ATTRIBUTE);
ax_str!(NSAccessibilityInsertionPointLineNumberAttribute, D_AX_AT21, AX_INSERTION_POINT_LINE_NUMBER_ATTRIBUTE);
ax_str!(NSAccessibilityLinkedUIElementsAttribute, D_AX_AT22, AX_LINKED_UI_ELEMENTS_ATTRIBUTE);
ax_str!(NSAccessibilityMaxValueAttribute, D_AX_AT23, AX_MAX_VALUE_ATTRIBUTE);
ax_str!(NSAccessibilityMinValueAttribute, D_AX_AT24, AX_MIN_VALUE_ATTRIBUTE);
ax_str!(NSAccessibilityNumberOfCharactersAttribute, D_AX_AT25, AX_NUMBER_OF_CHARACTERS_ATTRIBUTE);
ax_str!(NSAccessibilityOrientationAttribute, D_AX_AT26, AX_ORIENTATION_ATTRIBUTE);
ax_str!(NSAccessibilityParentAttribute, D_AX_AT27, AX_PARENT_ATTRIBUTE);
ax_str!(NSAccessibilityPlaceholderValueAttribute, D_AX_AT28, AX_PLACEHOLDER_VALUE_ATTRIBUTE);
ax_str!(NSAccessibilityPositionAttribute, D_AX_AT29, AX_POSITION_ATTRIBUTE);
ax_str!(NSAccessibilityRequiredAttribute, D_AX_AT30, AX_REQUIRED_ATTRIBUTE);
ax_str!(NSAccessibilityRoleAttribute, D_AX_AT31, AX_ROLE_ATTRIBUTE);
ax_str!(NSAccessibilityRoleDescriptionAttribute, D_AX_AT32, AX_ROLE_DESCRIPTION_ATTRIBUTE);
ax_str!(NSAccessibilityRowCountAttribute, D_AX_AT33, AX_ROW_COUNT_ATTRIBUTE);
ax_str!(NSAccessibilityRowHeaderUIElementsAttribute, D_AX_AT34, AX_ROW_HEADER_UI_ELEMENTS_ATTRIBUTE);
ax_str!(NSAccessibilityRowIndexRangeAttribute, D_AX_AT35, AX_ROW_INDEX_RANGE_ATTRIBUTE);
ax_str!(NSAccessibilityRowsAttribute, D_AX_AT36, AX_ROWS_ATTRIBUTE);
ax_str!(NSAccessibilitySelectedAttribute, D_AX_AT37, AX_SELECTED_ATTRIBUTE);
ax_str!(NSAccessibilitySelectedChildrenAttribute, D_AX_AT38, AX_SELECTED_CHILDREN_ATTRIBUTE);
ax_str!(NSAccessibilitySelectedRowsAttribute, D_AX_AT39, AX_SELECTED_ROWS_ATTRIBUTE);
ax_str!(NSAccessibilitySelectedTextAttribute, D_AX_AT40, AX_SELECTED_TEXT_ATTRIBUTE);
ax_str!(NSAccessibilitySelectedTextRangeAttribute, D_AX_AT41, AX_SELECTED_TEXT_RANGE_ATTRIBUTE);
ax_str!(NSAccessibilitySizeAttribute, D_AX_AT42, AX_SIZE_ATTRIBUTE);
ax_str!(NSAccessibilitySortDirectionAttribute, D_AX_AT43, AX_SORT_DIRECTION_ATTRIBUTE);
ax_str!(NSAccessibilitySplittersAttribute, D_AX_AT44, AX_SPLITTERS_ATTRIBUTE);
ax_str!(NSAccessibilitySubroleAttribute, D_AX_AT45, AX_SUBROLE_ATTRIBUTE);
ax_str!(NSAccessibilityTabsAttribute, D_AX_AT46, AX_TABS_ATTRIBUTE);
ax_str!(NSAccessibilityTitleAttribute, D_AX_AT47, AX_TITLE_ATTRIBUTE);
ax_str!(NSAccessibilityTitleUIElementAttribute, D_AX_AT48, AX_TITLE_UI_ELEMENT_ATTRIBUTE);
ax_str!(NSAccessibilityToolbarButtonAttribute, D_AX_AT49, AX_TOOLBAR_BUTTON_ATTRIBUTE);
ax_str!(NSAccessibilityTopLevelUIElementAttribute, D_AX_AT50, AX_TOP_LEVEL_UI_ELEMENT_ATTRIBUTE);
ax_str!(NSAccessibilityURLAttribute, D_AX_AT51, AX_URL_ATTRIBUTE);
ax_str!(NSAccessibilityValueAttribute, D_AX_AT52, AX_VALUE_ATTRIBUTE);
ax_str!(NSAccessibilityValueDescriptionAttribute, D_AX_AT53, AX_VALUE_DESCRIPTION_ATTRIBUTE);
ax_str!(NSAccessibilityVerticalScrollBarAttribute, D_AX_AT54, AX_VERTICAL_SCROLL_BAR_ATTRIBUTE);
ax_str!(NSAccessibilityVisibleCellsAttribute, D_AX_AT55, AX_VISIBLE_CELLS_ATTRIBUTE);
ax_str!(NSAccessibilityVisibleCharacterRangeAttribute, D_AX_AT56, AX_VISIBLE_CHARACTER_RANGE_ATTRIBUTE);
ax_str!(NSAccessibilityVisibleChildrenAttribute, D_AX_AT57, AX_VISIBLE_CHILDREN_ATTRIBUTE);
ax_str!(NSAccessibilityVisibleColumnsAttribute, D_AX_AT58, AX_VISIBLE_COLUMNS_ATTRIBUTE);
ax_str!(NSAccessibilityVisibleRowsAttribute, D_AX_AT59, AX_VISIBLE_ROWS_ATTRIBUTE);
ax_str!(NSAccessibilityWindowAttribute, D_AX_AT60, AX_WINDOW_ATTRIBUTE);
ax_str!(NSAccessibilityZoomButtonAttribute, D_AX_AT61, AX_ZOOM_BUTTON_ATTRIBUTE);

// Parameterized attributes
ax_str!(
    NSAccessibilityAttributedStringForRangeParameterizedAttribute,
    D_AX_P01,
    AX_ATTRIBUTED_STRING_FOR_RANGE_PARAMETERIZED_ATTRIBUTE
);
ax_str!(NSAccessibilityBoundsForRangeParameterizedAttribute, D_AX_P02, AX_BOUNDS_FOR_RANGE_PARAMETERIZED_ATTRIBUTE);
ax_str!(
    NSAccessibilityCellForColumnAndRowParameterizedAttribute,
    D_AX_P03,
    AX_CELL_FOR_COLUMN_AND_ROW_PARAMETERIZED_ATTRIBUTE
);
ax_str!(NSAccessibilityLineForIndexParameterizedAttribute, D_AX_P04, AX_LINE_FOR_INDEX_PARAMETERIZED_ATTRIBUTE);
ax_str!(NSAccessibilityRTFForRangeParameterizedAttribute, D_AX_P05, AX_RTF_FOR_RANGE_PARAMETERIZED_ATTRIBUTE);
ax_str!(NSAccessibilityRangeForIndexParameterizedAttribute, D_AX_P06, AX_RANGE_FOR_INDEX_PARAMETERIZED_ATTRIBUTE);
ax_str!(NSAccessibilityRangeForLineParameterizedAttribute, D_AX_P07, AX_RANGE_FOR_LINE_PARAMETERIZED_ATTRIBUTE);
ax_str!(NSAccessibilityRangeForPositionParameterizedAttribute, D_AX_P08, AX_RANGE_FOR_POSITION_PARAMETERIZED_ATTRIBUTE);
ax_str!(NSAccessibilityStringForRangeParameterizedAttribute, D_AX_P09, AX_STRING_FOR_RANGE_PARAMETERIZED_ATTRIBUTE);
ax_str!(
    NSAccessibilityStyleRangeForIndexParameterizedAttribute,
    D_AX_P10,
    AX_STYLE_RANGE_FOR_INDEX_PARAMETERIZED_ATTRIBUTE
);

// Text attributes
ax_str!(NSAccessibilityBackgroundColorTextAttribute, D_AX_T01, AX_BACKGROUND_COLOR_TEXT_ATTRIBUTE);
ax_str!(NSAccessibilityFontTextAttribute, D_AX_T02, AX_FONT_TEXT_ATTRIBUTE);
ax_str!(NSAccessibilityForegroundColorTextAttribute, D_AX_T03, AX_FOREGROUND_COLOR_TEXT_ATTRIBUTE);
ax_str!(NSAccessibilityMarkedMisspelledTextAttribute, D_AX_T04, AX_MARKED_MISSPELLED_TEXT_ATTRIBUTE);
ax_str!(NSAccessibilityStrikethroughTextAttribute, D_AX_T05, AX_STRIKETHROUGH_TEXT_ATTRIBUTE);
ax_str!(NSAccessibilityUnderlineTextAttribute, D_AX_T06, AX_UNDERLINE_TEXT_ATTRIBUTE);

// Keys & values
ax_str!(NSAccessibilityAnnouncementKey, D_AX_K01, AX_ANNOUNCEMENT_KEY);
ax_str!(NSAccessibilityPriorityKey, D_AX_K02, AX_PRIORITY_KEY);
ax_str!(NSAccessibilityFontSizeKey, D_AX_K03, AX_FONT_SIZE_KEY);
ax_str!(NSAccessibilitySearchCurrentElementKey, D_AX_K04, AX_SEARCH_CURRENT_ELEMENT_KEY);
ax_str!(NSAccessibilitySearchDirectionKey, D_AX_K05, AX_SEARCH_DIRECTION_KEY);
ax_str!(NSAccessibilitySearchDirectionNext, D_AX_K06, AX_SEARCH_DIRECTION_NEXT);
ax_str!(NSAccessibilitySearchDirectionPrevious, D_AX_K07, AX_SEARCH_DIRECTION_PREVIOUS);
ax_str!(NSAccessibilitySearchIdentifiersKey, D_AX_K08, AX_SEARCH_IDENTIFIERS_KEY);
ax_str!(NSAccessibilitySearchResultsLimitKey, D_AX_K09, AX_SEARCH_RESULTS_LIMIT_KEY);
ax_str!(NSAccessibilitySearchTextKey, D_AX_K10, AX_SEARCH_TEXT_KEY);
ax_str!(NSAccessibilityAscendingSortDirectionValue, D_AX_V01, AX_ASCENDING_SORT_DIRECTION_VALUE);
ax_str!(NSAccessibilityDescendingSortDirectionValue, D_AX_V02, AX_DESCENDING_SORT_DIRECTION_VALUE);
ax_str!(NSAccessibilityUnknownSortDirectionValue, D_AX_V03, AX_UNKNOWN_SORT_DIRECTION_VALUE);
ax_str!(NSAccessibilityHorizontalOrientationValue, D_AX_V04, AX_HORIZONTAL_ORIENTATION_VALUE);
ax_str!(NSAccessibilityVerticalOrientationValue, D_AX_V05, AX_VERTICAL_ORIENTATION_VALUE);
