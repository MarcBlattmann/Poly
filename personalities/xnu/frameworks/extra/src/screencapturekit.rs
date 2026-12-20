//! Thin shim for `ScreenCaptureKit.framework` (13 Chrome x86_64 imports).

use crate::{cfstr_export, define_objc_class};
use poly_mac_extra::constants::*;

cfstr_export!(SCStreamFrameInfoBoundingRect, DATA_SC_BOUNDING, SC_FRAME_INFO_BOUNDING_RECT_Z);
cfstr_export!(SCStreamFrameInfoContentRect, DATA_SC_CONTENT_RECT, SC_FRAME_INFO_CONTENT_RECT_Z);
cfstr_export!(SCStreamFrameInfoContentScale, DATA_SC_CONTENT_SCALE, SC_FRAME_INFO_CONTENT_SCALE_Z);
cfstr_export!(SCStreamFrameInfoDirtyRects, DATA_SC_DIRTY_RECTS, SC_FRAME_INFO_DIRTY_RECTS_Z);
cfstr_export!(
    SCStreamFrameInfoPresenterOverlayContentRect,
    DATA_SC_PRESENTER_RECT,
    SC_FRAME_INFO_PRESENTER_OVERLAY_CONTENT_RECT_Z
);
cfstr_export!(SCStreamFrameInfoScaleFactor, DATA_SC_SCALE_FACTOR, SC_FRAME_INFO_SCALE_FACTOR_Z);
cfstr_export!(SCStreamFrameInfoStatus, DATA_SC_STATUS, SC_FRAME_INFO_STATUS_Z);

define_objc_class!(
    "SCContentFilter",
    OBJC_CLASS_SCCONTENTFILTER,
    META_SCCONTENTFILTER,
    RO_SCCONTENTFILTER,
    MRO_SCCONTENTFILTER,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "SCContentSharingPicker",
    OBJC_CLASS_SCCONTENTSHARINGPICKER,
    META_SCCONTENTSHARINGPICKER,
    RO_SCCONTENTSHARINGPICKER,
    MRO_SCCONTENTSHARINGPICKER,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "SCScreenshotManager",
    OBJC_CLASS_SCSCREENSHOTMANAGER,
    META_SCSCREENSHOTMANAGER,
    RO_SCSCREENSHOTMANAGER,
    MRO_SCSCREENSHOTMANAGER,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "SCShareableContent",
    OBJC_CLASS_SCSHAREABLECONTENT,
    META_SCSHAREABLECONTENT,
    RO_SCSHAREABLECONTENT,
    MRO_SCSHAREABLECONTENT,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "SCStream",
    OBJC_CLASS_SCSTREAM,
    META_SCSTREAM,
    RO_SCSTREAM,
    MRO_SCSTREAM,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "SCStreamConfiguration",
    OBJC_CLASS_SCSTREAMCONFIGURATION,
    META_SCSTREAMCONFIGURATION,
    RO_SCSTREAMCONFIGURATION,
    MRO_SCSTREAMCONFIGURATION,
    core::ptr::null(),
    core::ptr::null()
);
