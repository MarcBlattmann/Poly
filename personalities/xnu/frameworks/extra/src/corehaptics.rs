//! Thin shim for `CoreHaptics.framework` (9 Chrome x86_64 imports).

use crate::{cfstr_export, define_objc_class};
use poly_mac_extra::constants::*;

cfstr_export!(
    CHHapticDynamicParameterIDHapticIntensityControl,
    DATA_CH_DYN_INTENSITY,
    CH_DYNAMIC_PARAM_INTENSITY_CONTROL_Z
);
cfstr_export!(
    CHHapticDynamicParameterIDHapticSharpnessControl,
    DATA_CH_DYN_SHARPNESS,
    CH_DYNAMIC_PARAM_SHARPNESS_CONTROL_Z
);
cfstr_export!(
    CHHapticEventParameterIDHapticIntensity,
    DATA_CH_EVT_INTENSITY,
    CH_EVENT_PARAM_INTENSITY_Z
);
cfstr_export!(
    CHHapticEventParameterIDHapticSharpness,
    DATA_CH_EVT_SHARPNESS,
    CH_EVENT_PARAM_SHARPNESS_Z
);
cfstr_export!(
    CHHapticEventTypeHapticContinuous,
    DATA_CH_EVT_CONTINUOUS,
    CH_EVENT_TYPE_HAPTIC_CONTINUOUS_Z
);

define_objc_class!(
    "CHHapticDynamicParameter",
    OBJC_CLASS_CHHAPTICDYNAMICPARAMETER,
    META_CHHAPTICDYNAMICPARAMETER,
    RO_CHHAPTICDYNAMICPARAMETER,
    MRO_CHHAPTICDYNAMICPARAMETER,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "CHHapticEvent",
    OBJC_CLASS_CHHAPTICEVENT,
    META_CHHAPTICEVENT,
    RO_CHHAPTICEVENT,
    MRO_CHHAPTICEVENT,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "CHHapticEventParameter",
    OBJC_CLASS_CHHAPTICEVENTPARAMETER,
    META_CHHAPTICEVENTPARAMETER,
    RO_CHHAPTICEVENTPARAMETER,
    MRO_CHHAPTICEVENTPARAMETER,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "CHHapticPattern",
    OBJC_CLASS_CHHAPTICPATTERN,
    META_CHHAPTICPATTERN,
    RO_CHHAPTICPATTERN,
    MRO_CHHAPTICPATTERN,
    core::ptr::null(),
    core::ptr::null()
);
