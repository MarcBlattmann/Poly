//! Thin shim for `Accessibility.framework` (3 Chrome x86_64 imports).

use crate::{cfstr_export, define_objc_class};
use poly_mac_extra::constants::AX_PREFERS_NON_BLINKING_CURSOR_NOTIFICATION_Z;

cfstr_export!(
    AXPrefersNonBlinkingTextInsertionIndicatorDidChangeNotification,
    DATA_AX_NON_BLINK,
    AX_PREFERS_NON_BLINKING_CURSOR_NOTIFICATION_Z
);

#[unsafe(no_mangle)]
pub extern "C" fn AXPrefersNonBlinkingTextInsertionIndicator() -> u8 {
    0
}

define_objc_class!(
    "AXCustomContent",
    OBJC_CLASS_AXCUSTOMCONTENT,
    META_AXCUSTOMCONTENT,
    RO_AXCUSTOMCONTENT,
    MRO_AXCUSTOMCONTENT,
    core::ptr::null(),
    core::ptr::null()
);
