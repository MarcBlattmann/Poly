//! Remaining AppKit Objective-C classes, metaclasses, string constants,
//! kill-ring functions, and `NSPerformService` imported by Chrome for macOS.

use core::ffi::c_void;
use core::ptr;
use poly_appkit::text_attrs::*;

use crate::ax::{cfstring_to_rust, rust_to_cfstring};
use crate::{
    __CFConstantStringClassReference, CFConstStr, ClassObj, NSBUTTON_CLASS, NSBUTTON_META, NSVIEW_CLASS, NSVIEW_META,
    NSVIEWCONTROLLER_CLASS, NSVIEWCONTROLLER_META, OBJC_CLASS_NSOBJECT, OBJC_EMPTY_CACHE, OBJC_METACLASS_NSOBJECT, Ro,
    Shared, alloc_obj, lock, objc_msgSend, sel_registerName,
};

macro_rules! cfstr {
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

// Text attributes, font traits, image names, notifications, print keys,
// sharing services, and touch bar identifiers (35 constants).
cfstr!(NSBackgroundColorAttributeName, D_TA_BG, BACKGROUND_COLOR_ATTRIBUTE_NAME);
cfstr!(NSDocumentTypeDocumentAttribute, D_TA_DOCTYPE, DOCUMENT_TYPE_DOCUMENT_ATTRIBUTE);
cfstr!(NSFontAttributeName, D_TA_FONT, FONT_ATTRIBUTE_NAME);
cfstr!(NSFontNameAttribute, D_TA_FONTNAME, FONT_NAME_ATTRIBUTE);
cfstr!(NSFontSymbolicTrait, D_TA_SYMTRAIT, FONT_SYMBOLIC_TRAIT);
cfstr!(NSFontTraitsAttribute, D_TA_TRAITS, FONT_TRAITS_ATTRIBUTE);
cfstr!(NSForegroundColorAttributeName, D_TA_FG, FOREGROUND_COLOR_ATTRIBUTE_NAME);
cfstr!(NSHTMLTextDocumentType, D_TA_HTML, HTML_TEXT_DOCUMENT_TYPE);
cfstr!(NSMarkedClauseSegmentAttributeName, D_TA_CLAUSE, MARKED_CLAUSE_SEGMENT_ATTRIBUTE_NAME);
cfstr!(NSParagraphStyleAttributeName, D_TA_PSTYLE, PARAGRAPH_STYLE_ATTRIBUTE_NAME);
cfstr!(NSShadowAttributeName, D_TA_SHADOW, SHADOW_ATTRIBUTE_NAME);
cfstr!(NSStrikethroughStyleAttributeName, D_TA_STRIKE, STRIKETHROUGH_STYLE_ATTRIBUTE_NAME);
cfstr!(NSTextInputReplacementRangeAttributeName, D_TA_REPRANGE, TEXT_INPUT_REPLACEMENT_RANGE_ATTRIBUTE_NAME);
cfstr!(NSUnderlineColorAttributeName, D_TA_UCOLOR, UNDERLINE_COLOR_ATTRIBUTE_NAME);
cfstr!(NSUnderlineStyleAttributeName, D_TA_USTYLE, UNDERLINE_STYLE_ATTRIBUTE_NAME);
cfstr!(NSWritingDirectionAttributeName, D_TA_WRITEDIR, WRITING_DIRECTION_ATTRIBUTE_NAME);

cfstr!(NSImageHintCTM, D_IMG_CTM, IMAGE_HINT_CTM);
cfstr!(NSImageNameApplicationIcon, D_IMG_APPICON, IMAGE_NAME_APPLICATION_ICON);
cfstr!(NSImageNameFolder, D_IMG_FOLDER, IMAGE_NAME_FOLDER);

cfstr!(NSPreferredScrollerStyleDidChangeNotification, D_N_SCROLLER, PREFERRED_SCROLLER_STYLE_DID_CHANGE_NOTIFICATION);
cfstr!(
    NSTextInputContextKeyboardSelectionDidChangeNotification,
    D_N_KBSEL,
    TEXT_INPUT_CONTEXT_KEYBOARD_SELECTION_DID_CHANGE_NOTIFICATION
);
cfstr!(
    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
    D_N_WS_AXDISP,
    WORKSPACE_ACCESSIBILITY_DISPLAY_OPTIONS_DID_CHANGE_NOTIFICATION
);
cfstr!(NSWorkspaceActiveSpaceDidChangeNotification, D_N_WS_SPACE, WORKSPACE_ACTIVE_SPACE_DID_CHANGE_NOTIFICATION);
cfstr!(NSWorkspaceDidActivateApplicationNotification, D_N_WS_ACTAPP, WORKSPACE_DID_ACTIVATE_APPLICATION_NOTIFICATION);
cfstr!(NSWorkspaceScreensDidSleepNotification, D_N_WS_SLEEP, WORKSPACE_SCREENS_DID_SLEEP_NOTIFICATION);
cfstr!(NSWorkspaceScreensDidWakeNotification, D_N_WS_WAKE, WORKSPACE_SCREENS_DID_WAKE_NOTIFICATION);
cfstr!(NSWorkspaceWillPowerOffNotification, D_N_WS_PWROFF, WORKSPACE_WILL_POWER_OFF_NOTIFICATION);

cfstr!(NSPrintAllPages, D_PR_ALL, PRINT_ALL_PAGES);
cfstr!(NSPrintFirstPage, D_PR_FIRST, PRINT_FIRST_PAGE);
cfstr!(NSPrintLastPage, D_PR_LAST, PRINT_LAST_PAGE);

cfstr!(NSSharingServiceNameAddToSafariReadingList, D_SS_RLIST, SHARING_SERVICE_NAME_ADD_TO_SAFARI_READING_LIST);
cfstr!(NSSharingServiceNameComposeEmail, D_SS_EMAIL, SHARING_SERVICE_NAME_COMPOSE_EMAIL);

cfstr!(NSTouchBarItemIdentifierCandidateList, D_TB_CAND, TOUCH_BAR_ITEM_IDENTIFIER_CANDIDATE_LIST);
cfstr!(NSTouchBarItemIdentifierCharacterPicker, D_TB_CHAR, TOUCH_BAR_ITEM_IDENTIFIER_CHARACTER_PICKER);
cfstr!(NSTouchBarItemIdentifierFlexibleSpace, D_TB_FLEX, TOUCH_BAR_ITEM_IDENTIFIER_FLEXIBLE_SPACE);

// Kill ring API (5 private AppKit functions imported by Chrome)
#[unsafe(no_mangle)]
pub extern "C" fn _NSInitializeKillRing() {
    lock().kill_ring.initialize();
}

#[unsafe(no_mangle)]
pub extern "C" fn _NSNewKillRingSequence() {
    lock().kill_ring.new_sequence();
}

#[unsafe(no_mangle)]
pub extern "C" fn _NSAppendToKillRing(string: *const c_void) {
    if let Some(s) = cfstring_to_rust(string) {
        lock().kill_ring.append(&s);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _NSSetKillRingToYankedState() {
    lock().kill_ring.set_yanked_state();
}

#[unsafe(no_mangle)]
pub extern "C" fn _NSYankFromKillRing() -> *const c_void {
    let mut st = lock();
    match st.kill_ring.yank() {
        Some(text) => rust_to_cfstring(text),
        None => ptr::null(),
    }
}

// Services API
#[unsafe(no_mangle)]
pub extern "C" fn NSPerformService(_item_name: *const c_void, _pboard: *const c_void) -> i8 {
    0
}

// Objective-C classes & method lists
#[repr(C)]
struct Entry {
    name: *const u8,
    types: *const u8,
    imp: *const (),
}

#[repr(C)]
struct List<const N: usize> {
    entsize: u32,
    count: u32,
    entries: [Entry; N],
}

macro_rules! m {
    ($name:literal, $types:literal, $f:expr) => {
        Entry { name: concat!($name, "\0").as_ptr(), types: concat!($types, "\0").as_ptr(), imp: $f as *const () }
    };
}

macro_rules! define_extra_class {
    ($name:literal, $cls_sym:ident, $meta_sym:ident, $cls_ro:ident, $meta_ro:ident,
     $super_cls:expr, $super_meta:expr, $inst_methods:expr, $cls_methods:expr) => {
        static $cls_ro: Shared<Ro> = Shared(Ro {
            flags: 0x0080_0000, // RO_POLY_STUB
            instance_start: 8,
            instance_size: 8,
            reserved: 0,
            ivar_layout: 0,
            name: concat!($name, "\0").as_ptr(),
            methods: $inst_methods,
            protocols: 0,
            ivars: 0,
            weak_ivar_layout: 0,
            properties: 0,
        });
        static $meta_ro: Shared<Ro> = Shared(Ro {
            flags: 0x0080_0001, // RO_META | RO_POLY_STUB
            instance_start: 40,
            instance_size: 40,
            reserved: 0,
            ivar_layout: 0,
            name: concat!($name, "\0").as_ptr(),
            methods: $cls_methods,
            protocols: 0,
            ivars: 0,
            weak_ivar_layout: 0,
            properties: 0,
        });
        #[unsafe(export_name = concat!("OBJC_METACLASS_$_", $name))]
        pub static $meta_sym: Shared<ClassObj> = Shared(ClassObj {
            isa: &raw const OBJC_METACLASS_NSOBJECT,
            superclass: $super_meta,
            cache: &raw const OBJC_EMPTY_CACHE,
            vtable: 0,
            data: &raw const $meta_ro.0,
        });
        #[unsafe(export_name = concat!("OBJC_CLASS_$_", $name))]
        pub static $cls_sym: Shared<ClassObj> = Shared(ClassObj {
            isa: &raw const $meta_sym.0,
            superclass: $super_cls,
            cache: &raw const OBJC_EMPTY_CACHE,
            vtable: 0,
            data: &raw const $cls_ro.0,
        });
    };
}

macro_rules! stub_extra {
    ($name:literal, $cls_sym:ident, $meta_sym:ident, $cls_ro:ident, $meta_ro:ident, $super_cls:expr, $super_meta:expr) => {
        define_extra_class!(
            $name,
            $cls_sym,
            $meta_sym,
            $cls_ro,
            $meta_ro,
            $super_cls,
            $super_meta,
            ptr::null(),
            ptr::null()
        );
    };
}

// NSStatusBar / NSPrintInfo / NSParagraphStyle / NSTextInputContext / NSSpellChecker minimal methods
extern "C" fn status_bar_system(_cls: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    if st.status_bar_obj == 0 {
        st.status_bar_obj = alloc_obj(&NSSTATUSBAR_CLASS.0);
    }
    st.status_bar_obj
}
extern "C" fn status_bar_thickness(_this: u64, _cmd: u64) -> f64 {
    22.0
}
extern "C" fn status_bar_item_with_len(_this: u64, _cmd: u64, _len: f64) -> u64 {
    let obj = alloc_obj(&NSSTATUSITEM_CLASS.0);
    // SAFETY: convenience method returns autoreleased NSStatusItem.
    unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
}
extern "C" fn status_item_button(_this: u64, _cmd: u64) -> u64 {
    let obj = alloc_obj(&NSSTATUSBARBUTTON_CLASS.0);
    // SAFETY: autorelease NSStatusBarButton.
    unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
}
extern "C" fn print_info_shared(_cls: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    if st.print_info_obj == 0 {
        st.print_info_obj = alloc_obj(&NSPRINTINFO_CLASS.0);
    }
    st.print_info_obj
}
extern "C" fn paragraph_style_default(_cls: u64, _cmd: u64) -> u64 {
    alloc_obj(&NSPARAGRAPHSTYLE_CLASS.0)
}
extern "C" fn spell_checker_shared(_cls: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    if st.spell_checker_obj == 0 {
        st.spell_checker_obj = alloc_obj(&NSSPELLCHECKER_CLASS.0);
    }
    st.spell_checker_obj
}
extern "C" fn text_input_current(_cls: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    if st.text_input_context_obj == 0 {
        st.text_input_context_obj = alloc_obj(&NSTEXTINPUTCONTEXT_CLASS.0);
    }
    st.text_input_context_obj
}
extern "C" fn sharing_service_named(_cls: u64, _cmd: u64, _name: u64) -> u64 {
    alloc_obj(&NSSHARINGSERVICE_CLASS.0)
}
extern "C" fn ax_remote_token(_cls: u64, _cmd: u64, elem: u64) -> u64 {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&0x504f_4c59_4158_544bu64.to_le_bytes()); // "POLYAXTK"
    bytes[8..16].copy_from_slice(&elem.to_le_bytes());
    // SAFETY: construct an autoreleased 16-byte NSData token via `+[NSData dataWithBytes:length:]`.
    unsafe {
        let data_cls = crate::objc_getClass(c"NSData".as_ptr().cast());
        if data_cls == 0 {
            return 0;
        }
        let f: unsafe extern "C" fn(u64, u64, *const u8, usize) -> u64 =
            core::mem::transmute(objc_msgSend as *const ());
        f(data_cls, sel_registerName(c"dataWithBytes:length:".as_ptr().cast()), bytes.as_ptr(), bytes.len())
    }
}
extern "C" fn ax_register_pid(_cls: u64, _cmd: u64, _pid: i32) {}
extern "C" fn ax_is_remote(_cls: u64, _cmd: u64) -> i8 {
    0
}
extern "C" fn ax_init_token(this: u64, _cmd: u64, _token: u64) -> u64 {
    this
}

static NSAXREMOTEUI_CLS_M: Shared<List<3>> = Shared(List {
    entsize: 24,
    count: 3,
    entries: [
        m!("remoteTokenForLocalUIElement:", "@24@0:8@16", ax_remote_token),
        m!("registerRemoteUIProcessIdentifier:", "v20@0:8i16", ax_register_pid),
        m!("isRemoteUIApp", "c16@0:8", ax_is_remote),
    ],
});
static NSAXREMOTEUI_INST_M: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("initWithRemoteToken:", "@24@0:8@16", ax_init_token)] });

extern "C" fn bezier_path_new(_cls: u64, _cmd: u64) -> u64 {
    alloc_obj(&NSBEZIERPATH_CLASS.0)
}

static NSSTATUSBAR_CLS_M: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("systemStatusBar", "@16@0:8", status_bar_system)] });
static NSSTATUSBAR_INST_M: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [
        m!("thickness", "d16@0:8", status_bar_thickness),
        m!("statusItemWithLength:", "@24@0:8d16", status_bar_item_with_len),
    ],
});
static NSSTATUSITEM_INST_M: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("button", "@16@0:8", status_item_button)] });
static NSPRINTINFO_CLS_M: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("sharedPrintInfo", "@16@0:8", print_info_shared)] });
static NSPSTYLE_CLS_M: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("defaultParagraphStyle", "@16@0:8", paragraph_style_default)] });
static NSSPELL_CLS_M: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("sharedSpellChecker", "@16@0:8", spell_checker_shared)] });
static NSTIC_CLS_M: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("currentInputContext", "@16@0:8", text_input_current)] });
static NSSHARING_CLS_M: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("sharingServiceNamed:", "@24@0:8@16", sharing_service_named)] });
static NSBEZIER_CLS_M: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("bezierPath", "@16@0:8", bezier_path_new)] });

// 30 additional Chrome-imported AppKit classes (5 also export metaclass symbols).
stub_extra!(
    "NSAccessibilityCustomAction",
    NSAXCUSTOMACTION_CLASS,
    NSAXCUSTOMACTION_META,
    NSAXCUSTOMACTION_RO,
    NSAXCUSTOMACTION_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_extra!(
    "NSAccessibilityElement",
    NSAXELEMENT_CLASS,
    NSAXELEMENT_META,
    NSAXELEMENT_RO,
    NSAXELEMENT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
define_extra_class!(
    "NSAccessibilityRemoteUIElement",
    NSAXREMOTEUI_CLASS,
    NSAXREMOTEUI_META,
    NSAXREMOTEUI_RO,
    NSAXREMOTEUI_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const NSAXREMOTEUI_INST_M.0 as *const u8,
    &raw const NSAXREMOTEUI_CLS_M.0 as *const u8
);
define_extra_class!(
    "NSBezierPath",
    NSBEZIERPATH_CLASS,
    NSBEZIERPATH_META,
    NSBEZIERPATH_RO,
    NSBEZIERPATH_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    ptr::null(),
    &raw const NSBEZIER_CLS_M.0 as *const u8
);
stub_extra!(
    "NSCandidateListTouchBarItem",
    NSCANDIDATETB_CLASS,
    NSCANDIDATETB_META,
    NSCANDIDATETB_RO,
    NSCANDIDATETB_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_extra!(
    "NSColorSampler",
    NSCOLORSAMPLER_CLASS,
    NSCOLORSAMPLER_META,
    NSCOLORSAMPLER_RO,
    NSCOLORSAMPLER_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_extra!(
    "NSCustomTouchBarItem",
    NSCUSTOMTB_CLASS,
    NSCUSTOMTB_META,
    NSCUSTOMTB_RO,
    NSCUSTOMTB_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_extra!(
    "NSDraggingItem",
    NSDRAGGINGITEM_CLASS,
    NSDRAGGINGITEM_META,
    NSDRAGGINGITEM_RO,
    NSDRAGGINGITEM_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
define_extra_class!(
    "NSGlassEffectView",
    NSGLASSEFFECTVIEW_CLASS,
    NSGLASSEFFECTVIEW_META,
    NSGLASSEFFECTVIEW_RO,
    NSGLASSEFFECTVIEW_META_RO,
    &raw const NSVIEW_CLASS.0,
    &raw const NSVIEW_META.0,
    &raw const crate::glass::NSGLASSEFFECTVIEW_INST_METHODS.0 as *const u8,
    ptr::null()
);
stub_extra!(
    "NSGroupTouchBarItem",
    NSGROUPTB_CLASS,
    NSGROUPTB_META,
    NSGROUPTB_RO,
    NSGROUPTB_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
define_extra_class!(
    "NSParagraphStyle",
    NSPARAGRAPHSTYLE_CLASS,
    NSPARAGRAPHSTYLE_META,
    NSPARAGRAPHSTYLE_RO,
    NSPARAGRAPHSTYLE_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    ptr::null(),
    &raw const NSPSTYLE_CLS_M.0 as *const u8
);
stub_extra!(
    "NSMutableParagraphStyle",
    NSMUTPSTYLE_CLASS,
    NSMUTPSTYLE_META,
    NSMUTPSTYLE_RO,
    NSMUTPSTYLE_META_RO,
    &raw const NSPARAGRAPHSTYLE_CLASS.0,
    &raw const NSPARAGRAPHSTYLE_META.0
);
stub_extra!(
    "NSNextStepFrame",
    NSNEXTSTEPFRAME_CLASS,
    NSNEXTSTEPFRAME_META,
    NSNEXTSTEPFRAME_RO,
    NSNEXTSTEPFRAME_META_RO,
    &raw const NSVIEW_CLASS.0,
    &raw const NSVIEW_META.0
);
stub_extra!(
    "NSThemeFrame",
    NSTHEMEFRAME_CLASS,
    NSTHEMEFRAME_META,
    NSTHEMEFRAME_RO,
    NSTHEMEFRAME_META_RO,
    &raw const NSVIEW_CLASS.0,
    &raw const NSVIEW_META.0
);
stub_extra!(
    "_NSThemeWidget",
    NSTHEMEWIDGET_CLASS,
    NSTHEMEWIDGET_META,
    NSTHEMEWIDGET_RO,
    NSTHEMEWIDGET_META_RO,
    &raw const NSBUTTON_CLASS.0,
    &raw const NSBUTTON_META.0
);
stub_extra!(
    "NSPreviewRepresentingActivityItem",
    NSPREVIEWITEM_CLASS,
    NSPREVIEWITEM_META,
    NSPREVIEWITEM_RO,
    NSPREVIEWITEM_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
define_extra_class!(
    "NSPrintInfo",
    NSPRINTINFO_CLASS,
    NSPRINTINFO_META,
    NSPRINTINFO_RO,
    NSPRINTINFO_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    ptr::null(),
    &raw const NSPRINTINFO_CLS_M.0 as *const u8
);
stub_extra!(
    "NSPrintPanel",
    NSPRINTPANEL_CLASS,
    NSPRINTPANEL_META,
    NSPRINTPANEL_RO,
    NSPRINTPANEL_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_extra!(
    "NSShadow",
    NSSHADOW_CLASS,
    NSSHADOW_META,
    NSSHADOW_RO,
    NSSHADOW_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
define_extra_class!(
    "NSSharingService",
    NSSHARINGSERVICE_CLASS,
    NSSHARINGSERVICE_META,
    NSSHARINGSERVICE_RO,
    NSSHARINGSERVICE_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    ptr::null(),
    &raw const NSSHARING_CLS_M.0 as *const u8
);
stub_extra!(
    "NSSharingServicePicker",
    NSSHARINGPICKER_CLASS,
    NSSHARINGPICKER_META,
    NSSHARINGPICKER_RO,
    NSSHARINGPICKER_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_extra!(
    "NSSpeechSynthesizer",
    NSSPEECHSYNTH_CLASS,
    NSSPEECHSYNTH_META,
    NSSPEECHSYNTH_RO,
    NSSPEECHSYNTH_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
define_extra_class!(
    "NSSpellChecker",
    NSSPELLCHECKER_CLASS,
    NSSPELLCHECKER_META,
    NSSPELLCHECKER_RO,
    NSSPELLCHECKER_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    ptr::null(),
    &raw const NSSPELL_CLS_M.0 as *const u8
);
define_extra_class!(
    "NSStatusBar",
    NSSTATUSBAR_CLASS,
    NSSTATUSBAR_META,
    NSSTATUSBAR_RO,
    NSSTATUSBAR_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const NSSTATUSBAR_INST_M.0 as *const u8,
    &raw const NSSTATUSBAR_CLS_M.0 as *const u8
);
stub_extra!(
    "NSStatusBarButton",
    NSSTATUSBARBUTTON_CLASS,
    NSSTATUSBARBUTTON_META,
    NSSTATUSBARBUTTON_RO,
    NSSTATUSBARBUTTON_META_RO,
    &raw const NSBUTTON_CLASS.0,
    &raw const NSBUTTON_META.0
);
stub_extra!(
    "NSTextAttachment",
    NSTEXTATTACHMENT_CLASS,
    NSTEXTATTACHMENT_META,
    NSTEXTATTACHMENT_RO,
    NSTEXTATTACHMENT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
define_extra_class!(
    "NSTextInputContext",
    NSTEXTINPUTCONTEXT_CLASS,
    NSTEXTINPUTCONTEXT_META,
    NSTEXTINPUTCONTEXT_RO,
    NSTEXTINPUTCONTEXT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    ptr::null(),
    &raw const NSTIC_CLS_M.0 as *const u8
);
stub_extra!(
    "NSTitlebarAccessoryViewController",
    NSTITLEBARVC_CLASS,
    NSTITLEBARVC_META,
    NSTITLEBARVC_RO,
    NSTITLEBARVC_META_RO,
    &raw const NSVIEWCONTROLLER_CLASS.0,
    &raw const NSVIEWCONTROLLER_META.0
);
stub_extra!(
    "NSTouchBar",
    NSTOUCHBAR_CLASS,
    NSTOUCHBAR_META,
    NSTOUCHBAR_RO,
    NSTOUCHBAR_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_extra!(
    "NSWorkspaceOpenConfiguration",
    NSWSOPENCONFIG_CLASS,
    NSWSOPENCONFIG_META,
    NSWSOPENCONFIG_RO,
    NSWSOPENCONFIG_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);

extern "C" fn service_entry_ret_nil(_this: u64, _cmd: u64) -> u64 {
    0
}

static NSSERVICEENTRY_INST_M: Shared<List<3>> = Shared(List {
    entsize: 24,
    count: 3,
    entries: [
        m!("bundleIdentifier", "@16@0:8", service_entry_ret_nil),
        m!("invokeWithPasteboard:", "c24@0:8@16", service_entry_ret_nil),
        m!("internalRunService:flags:cancelledHint:", "c36@0:8@16Q24^c32", service_entry_ret_nil),
    ],
});

static NSSERVICEENTRY_RO: Shared<Ro> = Shared(Ro {
    flags: 0,
    instance_start: 8,
    instance_size: 8,
    reserved: 0,
    ivar_layout: 0,
    name: c"_NSServiceEntry".as_ptr().cast(),
    methods: &raw const NSSERVICEENTRY_INST_M.0 as *const u8,
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});

static NSSERVICEENTRY_META_RO: Shared<Ro> = Shared(Ro {
    flags: 1,
    instance_start: 40,
    instance_size: 40,
    reserved: 0,
    ivar_layout: 0,
    name: c"_NSServiceEntry".as_ptr().cast(),
    methods: ptr::null(),
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});

static NSSERVICEENTRY_META: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const OBJC_METACLASS_NSOBJECT,
    superclass: &raw const OBJC_METACLASS_NSOBJECT,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const NSSERVICEENTRY_META_RO.0,
});

static NSSERVICEENTRY_CLASS: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const NSSERVICEENTRY_META.0,
    superclass: &raw const OBJC_CLASS_NSOBJECT,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const NSSERVICEENTRY_RO.0,
});

static NSSERVICESMENUUPDATER_INST_M: Shared<List<3>> = Shared(List {
    entsize: 24,
    count: 3,
    entries: [
        m!("populateMenu:withServiceEntries:forDisplay:", "v36@0:8@16@24c32", service_entry_ret_nil),
        m!("updateMenu:withEvent:withFlags:", "v40@0:8@16@24Q32", service_entry_ret_nil),
        m!("insertServicesIntoMenu:withKeyEquivalent:forDisplay:", "v36@0:8@16@24c32", service_entry_ret_nil),
    ],
});

static NSSERVICESMENUUPDATER_RO: Shared<Ro> = Shared(Ro {
    flags: 0,
    instance_start: 8,
    instance_size: 8,
    reserved: 0,
    ivar_layout: 0,
    name: c"_NSServicesMenuUpdater".as_ptr().cast(),
    methods: &raw const NSSERVICESMENUUPDATER_INST_M.0 as *const u8,
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});

static NSSERVICESMENUUPDATER_META_RO: Shared<Ro> = Shared(Ro {
    flags: 1,
    instance_start: 40,
    instance_size: 40,
    reserved: 0,
    ivar_layout: 0,
    name: c"_NSServicesMenuUpdater".as_ptr().cast(),
    methods: ptr::null(),
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});

static NSSERVICESMENUUPDATER_META: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const OBJC_METACLASS_NSOBJECT,
    superclass: &raw const OBJC_METACLASS_NSOBJECT,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const NSSERVICESMENUUPDATER_META_RO.0,
});

static NSSERVICESMENUUPDATER_CLASS: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const NSSERVICESMENUUPDATER_META.0,
    superclass: &raw const OBJC_CLASS_NSOBJECT,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const NSSERVICESMENUUPDATER_RO.0,
});

static NSSTATUSITEM_RO: Shared<Ro> = Shared(Ro {
    flags: 0x0080_0000, // RO_POLY_STUB
    instance_start: 8,
    instance_size: 8,
    reserved: 0,
    ivar_layout: 0,
    name: c"NSStatusItem".as_ptr().cast(),
    methods: &raw const NSSTATUSITEM_INST_M.0 as *const u8,
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});
static NSSTATUSITEM_META_RO: Shared<Ro> = Shared(Ro {
    flags: 0x0080_0001, // RO_META | RO_POLY_STUB
    instance_start: 40,
    instance_size: 40,
    reserved: 0,
    ivar_layout: 0,
    name: c"NSStatusItem".as_ptr().cast(),
    methods: ptr::null(),
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});
static NSSTATUSITEM_META: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const OBJC_METACLASS_NSOBJECT,
    superclass: &raw const OBJC_METACLASS_NSOBJECT,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const NSSTATUSITEM_META_RO.0,
});
static NSSTATUSITEM_CLASS: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const NSSTATUSITEM_META.0,
    superclass: &raw const OBJC_CLASS_NSOBJECT,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const NSSTATUSITEM_RO.0,
});

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static EXTRA_CLASS_LIST: Shared<[*const ClassObj; 33]> = Shared([
    &raw const NSAXCUSTOMACTION_CLASS.0,
    &raw const NSAXELEMENT_CLASS.0,
    &raw const NSAXREMOTEUI_CLASS.0,
    &raw const NSBEZIERPATH_CLASS.0,
    &raw const NSCANDIDATETB_CLASS.0,
    &raw const NSCOLORSAMPLER_CLASS.0,
    &raw const NSCUSTOMTB_CLASS.0,
    &raw const NSDRAGGINGITEM_CLASS.0,
    &raw const NSGLASSEFFECTVIEW_CLASS.0,
    &raw const NSGROUPTB_CLASS.0,
    &raw const NSPARAGRAPHSTYLE_CLASS.0,
    &raw const NSMUTPSTYLE_CLASS.0,
    &raw const NSNEXTSTEPFRAME_CLASS.0,
    &raw const NSTHEMEFRAME_CLASS.0,
    &raw const NSTHEMEWIDGET_CLASS.0,
    &raw const NSPREVIEWITEM_CLASS.0,
    &raw const NSPRINTINFO_CLASS.0,
    &raw const NSPRINTPANEL_CLASS.0,
    &raw const NSSHADOW_CLASS.0,
    &raw const NSSHARINGSERVICE_CLASS.0,
    &raw const NSSHARINGPICKER_CLASS.0,
    &raw const NSSPEECHSYNTH_CLASS.0,
    &raw const NSSPELLCHECKER_CLASS.0,
    &raw const NSSTATUSBAR_CLASS.0,
    &raw const NSSTATUSBARBUTTON_CLASS.0,
    &raw const NSSTATUSITEM_CLASS.0,
    &raw const NSTEXTATTACHMENT_CLASS.0,
    &raw const NSTEXTINPUTCONTEXT_CLASS.0,
    &raw const NSTITLEBARVC_CLASS.0,
    &raw const NSTOUCHBAR_CLASS.0,
    &raw const NSWSOPENCONFIG_CLASS.0,
    &raw const NSSERVICEENTRY_CLASS.0,
    &raw const NSSERVICESMENUUPDATER_CLASS.0,
]);
