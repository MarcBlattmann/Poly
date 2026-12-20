//! Thin shim for `GameController.framework` (12 Chrome x86_64 imports).

use crate::cf::empty_array;
use crate::objc::List;
use crate::{Shared, cfstr_export, define_objc_class, objc_method};
use poly_mac_extra::constants::*;

#[unsafe(no_mangle)]
pub static GCHapticDurationInfinite: f32 = GC_HAPTIC_DURATION_INFINITE;

cfstr_export!(
    GCControllerDidConnectNotification,
    DATA_GC_CONNECT,
    GC_CONTROLLER_DID_CONNECT_NOTIFICATION_Z
);
cfstr_export!(
    GCControllerDidDisconnectNotification,
    DATA_GC_DISCONNECT,
    GC_CONTROLLER_DID_DISCONNECT_NOTIFICATION_Z
);
cfstr_export!(GCHapticsLocalityDefault, DATA_GC_LOC_DEFAULT, GC_HAPTICS_LOCALITY_DEFAULT_Z);
cfstr_export!(GCHapticsLocalityLeftHandle, DATA_GC_LOC_LH, GC_HAPTICS_LOCALITY_LEFT_HANDLE_Z);
cfstr_export!(GCHapticsLocalityLeftTrigger, DATA_GC_LOC_LT, GC_HAPTICS_LOCALITY_LEFT_TRIGGER_Z);
cfstr_export!(GCHapticsLocalityRightHandle, DATA_GC_LOC_RH, GC_HAPTICS_LOCALITY_RIGHT_HANDLE_Z);
cfstr_export!(GCHapticsLocalityRightTrigger, DATA_GC_LOC_RT, GC_HAPTICS_LOCALITY_RIGHT_TRIGGER_Z);

extern "C" fn ret_empty_controllers(_this: u64, _cmd: u64) -> u64 {
    empty_array() as u64
}

static GC_CLS_METHODS: Shared<List<1>> = Shared(List {
    entsize: 24,
    count: 1,
    entries: [objc_method!("controllers", "@16@0:8", ret_empty_controllers)],
});

define_objc_class!(
    "GCController",
    OBJC_CLASS_GCCONTROLLER,
    META_GCCONTROLLER,
    RO_GCCONTROLLER,
    MRO_GCCONTROLLER,
    core::ptr::null(),
    (&raw const GC_CLS_METHODS.0).cast()
);
define_objc_class!(
    "GCDualSenseGamepad",
    OBJC_CLASS_GCDUALSENSEGAMEPAD,
    META_GCDUALSENSEGAMEPAD,
    RO_GCDUALSENSEGAMEPAD,
    MRO_GCDUALSENSEGAMEPAD,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "GCDualShockGamepad",
    OBJC_CLASS_GCDUALSHOCKGAMEPAD,
    META_GCDUALSHOCKGAMEPAD,
    RO_GCDUALSHOCKGAMEPAD,
    MRO_GCDUALSHOCKGAMEPAD,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "GCXboxGamepad",
    OBJC_CLASS_GCXBOXGAMEPAD,
    META_GCXBOXGAMEPAD,
    RO_GCXBOXGAMEPAD,
    MRO_GCXBOXGAMEPAD,
    core::ptr::null(),
    core::ptr::null()
);
