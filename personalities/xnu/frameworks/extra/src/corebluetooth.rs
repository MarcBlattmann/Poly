//! Thin shim for `CoreBluetooth.framework` (10 Chrome x86_64 imports).

use crate::{cfstr_export, define_objc_class};
use poly_mac_extra::constants::*;

cfstr_export!(CBAdvertisementDataLocalNameKey, DATA_CB_LOCAL_NAME, CB_ADV_DATA_LOCAL_NAME_KEY_Z);
cfstr_export!(
    CBAdvertisementDataManufacturerDataKey,
    DATA_CB_MFG_DATA,
    CB_ADV_DATA_MANUFACTURER_DATA_KEY_Z
);
cfstr_export!(
    CBAdvertisementDataOverflowServiceUUIDsKey,
    DATA_CB_OVERFLOW_UUIDS,
    CB_ADV_DATA_OVERFLOW_SERVICE_UUIDS_KEY_Z
);
cfstr_export!(
    CBAdvertisementDataServiceDataKey,
    DATA_CB_SVC_DATA,
    CB_ADV_DATA_SERVICE_DATA_KEY_Z
);
cfstr_export!(
    CBAdvertisementDataServiceUUIDsKey,
    DATA_CB_SVC_UUIDS,
    CB_ADV_DATA_SERVICE_UUIDS_KEY_Z
);
cfstr_export!(
    CBAdvertisementDataTxPowerLevelKey,
    DATA_CB_TX_POWER,
    CB_ADV_DATA_TX_POWER_LEVEL_KEY_Z
);
cfstr_export!(
    CBCentralManagerScanOptionAllowDuplicatesKey,
    DATA_CB_ALLOW_DUP,
    CB_SCAN_OPTION_ALLOW_DUPLICATES_KEY_Z
);

define_objc_class!(
    "CBCentralManager",
    OBJC_CLASS_CBCENTRALMANAGER,
    META_CBCENTRALMANAGER,
    RO_CBCENTRALMANAGER,
    MRO_CBCENTRALMANAGER,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "CBPeripheralManager",
    OBJC_CLASS_CBPERIPHERALMANAGER,
    META_CBPERIPHERALMANAGER,
    RO_CBPERIPHERALMANAGER,
    MRO_CBPERIPHERALMANAGER,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "CBUUID",
    OBJC_CLASS_CBUUID,
    META_CBUUID,
    RO_CBUUID,
    MRO_CBUUID,
    core::ptr::null(),
    core::ptr::null()
);
