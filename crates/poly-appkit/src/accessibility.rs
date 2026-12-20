//! Clean-room `NSAccessibility` constants, role/action descriptions, and
//! notification recording (`<AppKit/NSAccessibilityConstants.h>` /
//! `<AppKit/NSAccessibility.h>`).

use alloc::string::String;
use alloc::vec::Vec;

// Notifications
pub const AX_ANNOUNCEMENT_REQUESTED_NOTIFICATION: &str = "AXAnnouncementRequested";
pub const AX_APPLICATION_ACTIVATED_NOTIFICATION: &str = "AXApplicationActivated";
pub const AX_APPLICATION_DEACTIVATED_NOTIFICATION: &str = "AXApplicationDeactivated";
pub const AX_APPLICATION_HIDDEN_NOTIFICATION: &str = "AXApplicationHidden";
pub const AX_APPLICATION_SHOWN_NOTIFICATION: &str = "AXApplicationShown";
pub const AX_CREATED_NOTIFICATION: &str = "AXCreated";
pub const AX_DRAWER_CREATED_NOTIFICATION: &str = "AXDrawerCreated";
pub const AX_FOCUSED_UI_ELEMENT_CHANGED_NOTIFICATION: &str = "AXFocusedUIElementChanged";
pub const AX_FOCUSED_WINDOW_CHANGED_NOTIFICATION: &str = "AXFocusedWindowChanged";
pub const AX_HELP_TAG_CREATED_NOTIFICATION: &str = "AXHelpTagCreated";
pub const AX_LAYOUT_CHANGED_NOTIFICATION: &str = "AXLayoutChanged";
pub const AX_MAIN_WINDOW_CHANGED_NOTIFICATION: &str = "AXMainWindowChanged";
pub const AX_MOVED_NOTIFICATION: &str = "AXMoved";
pub const AX_RESIZED_NOTIFICATION: &str = "AXResized";
pub const AX_ROW_COLLAPSED_NOTIFICATION: &str = "AXRowCollapsed";
pub const AX_ROW_COUNT_CHANGED_NOTIFICATION: &str = "AXRowCountChanged";
pub const AX_ROW_EXPANDED_NOTIFICATION: &str = "AXRowExpanded";
pub const AX_SELECTED_CELLS_CHANGED_NOTIFICATION: &str = "AXSelectedCellsChanged";
pub const AX_SELECTED_CHILDREN_CHANGED_NOTIFICATION: &str = "AXSelectedChildrenChanged";
pub const AX_SELECTED_CHILDREN_MOVED_NOTIFICATION: &str = "AXSelectedChildrenMoved";
pub const AX_SELECTED_COLUMNS_CHANGED_NOTIFICATION: &str = "AXSelectedColumnsChanged";
pub const AX_SELECTED_ROWS_CHANGED_NOTIFICATION: &str = "AXSelectedRowsChanged";
pub const AX_SELECTED_TEXT_CHANGED_NOTIFICATION: &str = "AXSelectedTextChanged";
pub const AX_SHEET_CREATED_NOTIFICATION: &str = "AXSheetCreated";
pub const AX_TITLE_CHANGED_NOTIFICATION: &str = "AXTitleChanged";
pub const AX_UI_ELEMENT_DESTROYED_NOTIFICATION: &str = "AXUIElementDestroyed";
pub const AX_UNITS_CHANGED_NOTIFICATION: &str = "AXUnitsChanged";
pub const AX_VALUE_CHANGED_NOTIFICATION: &str = "AXValueChanged";
pub const AX_WINDOW_CREATED_NOTIFICATION: &str = "AXWindowCreated";
pub const AX_WINDOW_DEMINIATURIZED_NOTIFICATION: &str = "AXWindowDeminiaturized";
pub const AX_WINDOW_MINIATURIZED_NOTIFICATION: &str = "AXWindowMiniaturized";
pub const AX_WINDOW_MOVED_NOTIFICATION: &str = "AXWindowMoved";
pub const AX_WINDOW_RESIZED_NOTIFICATION: &str = "AXWindowResized";

// Actions
pub const AX_CANCEL_ACTION: &str = "AXCancel";
pub const AX_CONFIRM_ACTION: &str = "AXConfirm";
pub const AX_DECREMENT_ACTION: &str = "AXDecrement";
pub const AX_INCREMENT_ACTION: &str = "AXIncrement";
pub const AX_PRESS_ACTION: &str = "AXPress";
pub const AX_SHOW_MENU_ACTION: &str = "AXShowMenu";

// Roles
pub const AX_BUTTON_ROLE: &str = "AXButton";
pub const AX_CELL_ROLE: &str = "AXCell";
pub const AX_CHECK_BOX_ROLE: &str = "AXCheckBox";
pub const AX_COLOR_WELL_ROLE: &str = "AXColorWell";
pub const AX_COLUMN_ROLE: &str = "AXColumn";
pub const AX_COMBO_BOX_ROLE: &str = "AXComboBox";
pub const AX_DISCLOSURE_TRIANGLE_ROLE: &str = "AXDisclosureTriangle";
pub const AX_GRID_ROLE: &str = "AXGrid";
pub const AX_GROUP_ROLE: &str = "AXGroup";
pub const AX_HELP_TAG_ROLE: &str = "AXHelpTag";
pub const AX_IMAGE_ROLE: &str = "AXImage";
pub const AX_INCREMENTOR_ROLE: &str = "AXIncrementor";
pub const AX_LEVEL_INDICATOR_ROLE: &str = "AXLevelIndicator";
pub const AX_LINK_ROLE: &str = "AXLink";
pub const AX_LIST_ROLE: &str = "AXList";
pub const AX_MENU_BAR_ROLE: &str = "AXMenuBar";
pub const AX_MENU_ITEM_ROLE: &str = "AXMenuItem";
pub const AX_MENU_ROLE: &str = "AXMenu";
pub const AX_OUTLINE_ROLE: &str = "AXOutline";
pub const AX_POP_UP_BUTTON_ROLE: &str = "AXPopUpButton";
pub const AX_PROGRESS_INDICATOR_ROLE: &str = "AXProgressIndicator";
pub const AX_RADIO_BUTTON_ROLE: &str = "AXRadioButton";
pub const AX_RADIO_GROUP_ROLE: &str = "AXRadioGroup";
pub const AX_ROW_ROLE: &str = "AXRow";
pub const AX_SCROLL_AREA_ROLE: &str = "AXScrollArea";
pub const AX_SCROLL_BAR_ROLE: &str = "AXScrollBar";
pub const AX_SLIDER_ROLE: &str = "AXSlider";
pub const AX_SPLITTER_ROLE: &str = "AXSplitter";
pub const AX_STATIC_TEXT_ROLE: &str = "AXStaticText";
pub const AX_TAB_GROUP_ROLE: &str = "AXTabGroup";
pub const AX_TABLE_ROLE: &str = "AXTable";
pub const AX_TEXT_AREA_ROLE: &str = "AXTextArea";
pub const AX_TEXT_FIELD_ROLE: &str = "AXTextField";
pub const AX_TOOLBAR_ROLE: &str = "AXToolbar";

// Subroles
pub const AX_CONTENT_LIST_SUBROLE: &str = "AXContentList";
pub const AX_DEFINITION_LIST_SUBROLE: &str = "AXDefinitionList";
pub const AX_OUTLINE_ROW_SUBROLE: &str = "AXOutlineRow";
pub const AX_SECURE_TEXT_FIELD_SUBROLE: &str = "AXSecureTextField";
pub const AX_TAB_BUTTON_SUBROLE: &str = "AXTabButton";

// Attributes
pub const AX_CHILDREN_ATTRIBUTE: &str = "AXChildren";
pub const AX_CHILDREN_IN_NAVIGATION_ORDER_ATTRIBUTE: &str = "AXChildrenInNavigationOrder";
pub const AX_COLUMN_COUNT_ATTRIBUTE: &str = "AXColumnCount";
pub const AX_COLUMN_HEADER_UI_ELEMENTS_ATTRIBUTE: &str = "AXColumnHeaderUIElements";
pub const AX_COLUMN_INDEX_RANGE_ATTRIBUTE: &str = "AXColumnIndexRange";
pub const AX_COLUMNS_ATTRIBUTE: &str = "AXColumns";
pub const AX_CONTENTS_ATTRIBUTE: &str = "AXContents";
pub const AX_DESCRIPTION_ATTRIBUTE: &str = "AXDescription";
pub const AX_DISCLOSED_BY_ROW_ATTRIBUTE: &str = "AXDisclosedByRow";
pub const AX_DISCLOSED_ROWS_ATTRIBUTE: &str = "AXDisclosedRows";
pub const AX_DISCLOSING_ATTRIBUTE: &str = "AXDisclosing";
pub const AX_DISCLOSURE_LEVEL_ATTRIBUTE: &str = "AXDisclosureLevel";
pub const AX_ENABLED_ATTRIBUTE: &str = "AXEnabled";
pub const AX_EXPANDED_ATTRIBUTE: &str = "AXExpanded";
pub const AX_FOCUSED_ATTRIBUTE: &str = "AXFocused";
pub const AX_HEADER_ATTRIBUTE: &str = "AXHeader";
pub const AX_HELP_ATTRIBUTE: &str = "AXHelp";
pub const AX_HORIZONTAL_SCROLL_BAR_ATTRIBUTE: &str = "AXHorizontalScrollBar";
pub const AX_IDENTIFIER_ATTRIBUTE: &str = "AXIdentifier";
pub const AX_INDEX_ATTRIBUTE: &str = "AXIndex";
pub const AX_INSERTION_POINT_LINE_NUMBER_ATTRIBUTE: &str = "AXInsertionPointLineNumber";
pub const AX_LINKED_UI_ELEMENTS_ATTRIBUTE: &str = "AXLinkedUIElements";
pub const AX_MAX_VALUE_ATTRIBUTE: &str = "AXMaxValue";
pub const AX_MIN_VALUE_ATTRIBUTE: &str = "AXMinValue";
pub const AX_NUMBER_OF_CHARACTERS_ATTRIBUTE: &str = "AXNumberOfCharacters";
pub const AX_ORIENTATION_ATTRIBUTE: &str = "AXOrientation";
pub const AX_PARENT_ATTRIBUTE: &str = "AXParent";
pub const AX_PLACEHOLDER_VALUE_ATTRIBUTE: &str = "AXPlaceholderValue";
pub const AX_POSITION_ATTRIBUTE: &str = "AXPosition";
pub const AX_REQUIRED_ATTRIBUTE: &str = "AXRequired";
pub const AX_ROLE_ATTRIBUTE: &str = "AXRole";
pub const AX_ROLE_DESCRIPTION_ATTRIBUTE: &str = "AXRoleDescription";
pub const AX_ROW_COUNT_ATTRIBUTE: &str = "AXRowCount";
pub const AX_ROW_HEADER_UI_ELEMENTS_ATTRIBUTE: &str = "AXRowHeaderUIElements";
pub const AX_ROW_INDEX_RANGE_ATTRIBUTE: &str = "AXRowIndexRange";
pub const AX_ROWS_ATTRIBUTE: &str = "AXRows";
pub const AX_SELECTED_ATTRIBUTE: &str = "AXSelected";
pub const AX_SELECTED_CHILDREN_ATTRIBUTE: &str = "AXSelectedChildren";
pub const AX_SELECTED_ROWS_ATTRIBUTE: &str = "AXSelectedRows";
pub const AX_SELECTED_TEXT_ATTRIBUTE: &str = "AXSelectedText";
pub const AX_SELECTED_TEXT_RANGE_ATTRIBUTE: &str = "AXSelectedTextRange";
pub const AX_SIZE_ATTRIBUTE: &str = "AXSize";
pub const AX_SORT_DIRECTION_ATTRIBUTE: &str = "AXSortDirection";
pub const AX_SPLITTERS_ATTRIBUTE: &str = "AXSplitters";
pub const AX_SUBROLE_ATTRIBUTE: &str = "AXSubrole";
pub const AX_TABS_ATTRIBUTE: &str = "AXTabs";
pub const AX_TITLE_ATTRIBUTE: &str = "AXTitle";
pub const AX_TITLE_UI_ELEMENT_ATTRIBUTE: &str = "AXTitleUIElement";
pub const AX_TOOLBAR_BUTTON_ATTRIBUTE: &str = "AXToolbarButton";
pub const AX_TOP_LEVEL_UI_ELEMENT_ATTRIBUTE: &str = "AXTopLevelUIElement";
pub const AX_URL_ATTRIBUTE: &str = "AXURL";
pub const AX_VALUE_ATTRIBUTE: &str = "AXValue";
pub const AX_VALUE_DESCRIPTION_ATTRIBUTE: &str = "AXValueDescription";
pub const AX_VERTICAL_SCROLL_BAR_ATTRIBUTE: &str = "AXVerticalScrollBar";
pub const AX_VISIBLE_CELLS_ATTRIBUTE: &str = "AXVisibleCells";
pub const AX_VISIBLE_CHARACTER_RANGE_ATTRIBUTE: &str = "AXVisibleCharacterRange";
pub const AX_VISIBLE_CHILDREN_ATTRIBUTE: &str = "AXVisibleChildren";
pub const AX_VISIBLE_COLUMNS_ATTRIBUTE: &str = "AXVisibleColumns";
pub const AX_VISIBLE_ROWS_ATTRIBUTE: &str = "AXVisibleRows";
pub const AX_WINDOW_ATTRIBUTE: &str = "AXWindow";
pub const AX_ZOOM_BUTTON_ATTRIBUTE: &str = "AXZoomButton";

// Parameterized attributes
pub const AX_ATTRIBUTED_STRING_FOR_RANGE_PARAMETERIZED_ATTRIBUTE: &str = "AXAttributedStringForRange";
pub const AX_BOUNDS_FOR_RANGE_PARAMETERIZED_ATTRIBUTE: &str = "AXBoundsForRange";
pub const AX_CELL_FOR_COLUMN_AND_ROW_PARAMETERIZED_ATTRIBUTE: &str = "AXCellForColumnAndRow";
pub const AX_LINE_FOR_INDEX_PARAMETERIZED_ATTRIBUTE: &str = "AXLineForIndex";
pub const AX_RTF_FOR_RANGE_PARAMETERIZED_ATTRIBUTE: &str = "AXRTFForRange";
pub const AX_RANGE_FOR_INDEX_PARAMETERIZED_ATTRIBUTE: &str = "AXRangeForIndex";
pub const AX_RANGE_FOR_LINE_PARAMETERIZED_ATTRIBUTE: &str = "AXRangeForLine";
pub const AX_RANGE_FOR_POSITION_PARAMETERIZED_ATTRIBUTE: &str = "AXRangeForPosition";
pub const AX_STRING_FOR_RANGE_PARAMETERIZED_ATTRIBUTE: &str = "AXStringForRange";
pub const AX_STYLE_RANGE_FOR_INDEX_PARAMETERIZED_ATTRIBUTE: &str = "AXStyleRangeForIndex";

// Text attributes
pub const AX_BACKGROUND_COLOR_TEXT_ATTRIBUTE: &str = "AXBackgroundColor";
pub const AX_FONT_TEXT_ATTRIBUTE: &str = "AXFont";
pub const AX_FOREGROUND_COLOR_TEXT_ATTRIBUTE: &str = "AXForegroundColor";
pub const AX_MARKED_MISSPELLED_TEXT_ATTRIBUTE: &str = "AXMarkedMisspelled";
pub const AX_STRIKETHROUGH_TEXT_ATTRIBUTE: &str = "AXStrikethrough";
pub const AX_UNDERLINE_TEXT_ATTRIBUTE: &str = "AXUnderline";

// Keys & values
pub const AX_ANNOUNCEMENT_KEY: &str = "AXAnnouncementKey";
pub const AX_PRIORITY_KEY: &str = "AXPriorityKey";
pub const AX_FONT_SIZE_KEY: &str = "AXFontSize";
pub const AX_SEARCH_CURRENT_ELEMENT_KEY: &str = "AXSearchCurrentElementKey";
pub const AX_SEARCH_DIRECTION_KEY: &str = "AXSearchDirectionKey";
pub const AX_SEARCH_DIRECTION_NEXT: &str = "AXDirectionNext";
pub const AX_SEARCH_DIRECTION_PREVIOUS: &str = "AXDirectionPrevious";
pub const AX_SEARCH_IDENTIFIERS_KEY: &str = "AXSearchIdentifiersKey";
pub const AX_SEARCH_RESULTS_LIMIT_KEY: &str = "AXSearchResultsLimitKey";
pub const AX_SEARCH_TEXT_KEY: &str = "AXSearchTextKey";
pub const AX_ASCENDING_SORT_DIRECTION_VALUE: &str = "AXAscendingSortDirection";
pub const AX_DESCENDING_SORT_DIRECTION_VALUE: &str = "AXDescendingSortDirection";
pub const AX_UNKNOWN_SORT_DIRECTION_VALUE: &str = "AXUnknownSortDirection";
pub const AX_HORIZONTAL_ORIENTATION_VALUE: &str = "AXHorizontalOrientation";
pub const AX_VERTICAL_ORIENTATION_VALUE: &str = "AXVerticalOrientation";

/// Clean-room equivalent of `NSAccessibilityActionDescription`.
pub fn action_description(action: &str) -> &'static str {
    match action {
        AX_PRESS_ACTION => "press",
        AX_INCREMENT_ACTION => "increment",
        AX_DECREMENT_ACTION => "decrement",
        AX_CONFIRM_ACTION => "confirm",
        AX_CANCEL_ACTION => "cancel",
        AX_SHOW_MENU_ACTION => "show menu",
        _ => "",
    }
}

/// Clean-room equivalent of `NSAccessibilityRoleDescription`.
pub fn role_description(role: &str, subrole: Option<&str>) -> &'static str {
    if let Some(sub) = subrole {
        match sub {
            AX_SECURE_TEXT_FIELD_SUBROLE => return "secure text field",
            AX_TAB_BUTTON_SUBROLE => return "tab",
            AX_OUTLINE_ROW_SUBROLE => return "outline row",
            AX_CONTENT_LIST_SUBROLE => return "content list",
            AX_DEFINITION_LIST_SUBROLE => return "definition list",
            _ => {}
        }
    }
    match role {
        AX_BUTTON_ROLE => "button",
        AX_CELL_ROLE => "cell",
        AX_CHECK_BOX_ROLE => "checkbox",
        AX_COLOR_WELL_ROLE => "color well",
        AX_COLUMN_ROLE => "column",
        AX_COMBO_BOX_ROLE => "combo box",
        AX_DISCLOSURE_TRIANGLE_ROLE => "disclosure triangle",
        AX_GRID_ROLE => "grid",
        AX_GROUP_ROLE => "group",
        AX_HELP_TAG_ROLE => "help tag",
        AX_IMAGE_ROLE => "image",
        AX_INCREMENTOR_ROLE => "stepper",
        AX_LEVEL_INDICATOR_ROLE => "level indicator",
        AX_LINK_ROLE => "link",
        AX_LIST_ROLE => "list",
        AX_MENU_BAR_ROLE => "menu bar",
        AX_MENU_ITEM_ROLE => "menu item",
        AX_MENU_ROLE => "menu",
        AX_OUTLINE_ROLE => "outline",
        AX_POP_UP_BUTTON_ROLE => "pop up button",
        AX_PROGRESS_INDICATOR_ROLE => "progress indicator",
        AX_RADIO_BUTTON_ROLE => "radio button",
        AX_RADIO_GROUP_ROLE => "radio group",
        AX_ROW_ROLE => "row",
        AX_SCROLL_AREA_ROLE => "scroll area",
        AX_SCROLL_BAR_ROLE => "scroll bar",
        AX_SLIDER_ROLE => "slider",
        AX_SPLITTER_ROLE => "splitter",
        AX_STATIC_TEXT_ROLE => "text",
        AX_TAB_GROUP_ROLE => "tab group",
        AX_TABLE_ROLE => "table",
        AX_TEXT_AREA_ROLE => "text entry area",
        AX_TEXT_FIELD_ROLE => "text field",
        AX_TOOLBAR_ROLE => "toolbar",
        _ => "unknown",
    }
}

/// Recorded accessibility notification event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostedNotification {
    pub element: u64,
    pub notification: String,
    pub has_user_info: bool,
}

/// Bounded log of posted accessibility notifications for assistive-technology
/// dispatch and testing.
#[derive(Debug, Default)]
pub struct AccessibilityLog {
    events: Vec<PostedNotification>,
    total_posted: u64,
}

impl AccessibilityLog {
    pub const MAX_RETAINED: usize = 64;

    pub const fn new() -> Self {
        Self { events: Vec::new(), total_posted: 0 }
    }

    pub fn post(&mut self, element: u64, notification: &str, has_user_info: bool) {
        self.total_posted += 1;
        if self.events.len() >= Self::MAX_RETAINED {
            self.events.remove(0);
        }
        self.events.push(PostedNotification { element, notification: String::from(notification), has_user_info });
    }

    pub fn total_posted(&self) -> u64 {
        self.total_posted
    }

    pub fn events(&self) -> &[PostedNotification] {
        &self.events
    }

    pub fn clear(&mut self) {
        self.events.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions_match_roles_and_actions() {
        assert_eq!(action_description(AX_PRESS_ACTION), "press");
        assert_eq!(action_description(AX_SHOW_MENU_ACTION), "show menu");
        assert_eq!(action_description("AXUnknown"), "");
        assert_eq!(role_description(AX_BUTTON_ROLE, None), "button");
        assert_eq!(role_description(AX_TEXT_FIELD_ROLE, Some(AX_SECURE_TEXT_FIELD_SUBROLE)), "secure text field");
        assert_eq!(role_description("AXFutureRole", None), "unknown");
    }

    #[test]
    fn log_caps_retained_events() {
        let mut log = AccessibilityLog::new();
        for i in 0..80 {
            log.post(i, AX_VALUE_CHANGED_NOTIFICATION, i % 2 == 0);
        }
        assert_eq!(log.total_posted(), 80);
        assert_eq!(log.events().len(), AccessibilityLog::MAX_RETAINED);
        assert_eq!(log.events()[0].element, 16);
    }
}
