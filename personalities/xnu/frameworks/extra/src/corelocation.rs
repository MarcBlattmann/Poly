//! Thin shim for `CoreLocation.framework` (3 Chrome x86_64 imports).

use crate::define_objc_class;
use poly_mac_extra::constants::{CL_LOCATION_ACCURACY_BEST, CL_LOCATION_ACCURACY_HUNDRED_METERS};

#[unsafe(no_mangle)]
pub static kCLLocationAccuracyBest: f64 = CL_LOCATION_ACCURACY_BEST;
#[unsafe(no_mangle)]
pub static kCLLocationAccuracyHundredMeters: f64 = CL_LOCATION_ACCURACY_HUNDRED_METERS;

define_objc_class!(
    "CLLocationManager",
    OBJC_CLASS_CLLOCATIONMANAGER,
    META_CLLOCATIONMANAGER,
    RO_CLLOCATIONMANAGER,
    MRO_CLLOCATIONMANAGER,
    core::ptr::null(),
    core::ptr::null()
);
