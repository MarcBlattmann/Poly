//! Thin shim for `IOBluetooth.framework` (8 Chrome x86_64 imports).

use crate::cf::empty_array;
use crate::objc::List;
use crate::{Shared, define_objc_class, objc_method};

#[unsafe(no_mangle)]
pub extern "C" fn IOBluetoothPreferenceSetControllerPowerState(_state: i32) {}

extern "C" fn ret_empty_paired_devices(_this: u64, _cmd: u64) -> u64 {
    empty_array() as u64
}

static IOBT_DEV_CLS_METHODS: Shared<List<1>> = Shared(List {
    entsize: 24,
    count: 1,
    entries: [objc_method!("pairedDevices", "@16@0:8", ret_empty_paired_devices)],
});

define_objc_class!(
    "IOBluetoothDevice",
    OBJC_CLASS_IOBLUETOOTHDEVICE,
    META_IOBLUETOOTHDEVICE,
    RO_IOBLUETOOTHDEVICE,
    MRO_IOBLUETOOTHDEVICE,
    core::ptr::null(),
    (&raw const IOBT_DEV_CLS_METHODS.0).cast()
);
define_objc_class!(
    "IOBluetoothDeviceInquiry",
    OBJC_CLASS_IOBLUETOOTHDEVICEINQUIRY,
    META_IOBLUETOOTHDEVICEINQUIRY,
    RO_IOBLUETOOTHDEVICEINQUIRY,
    MRO_IOBLUETOOTHDEVICEINQUIRY,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "IOBluetoothHostController",
    OBJC_CLASS_IOBLUETOOTHHOSTCONTROLLER,
    META_IOBLUETOOTHHOSTCONTROLLER,
    RO_IOBLUETOOTHHOSTCONTROLLER,
    MRO_IOBLUETOOTHHOSTCONTROLLER,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "IOBluetoothL2CAPChannel",
    OBJC_CLASS_IOBLUETOOTHL2CAPCHANNEL,
    META_IOBLUETOOTHL2CAPCHANNEL,
    RO_IOBLUETOOTHL2CAPCHANNEL,
    MRO_IOBLUETOOTHL2CAPCHANNEL,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "IOBluetoothRFCOMMChannel",
    OBJC_CLASS_IOBLUETOOTHRFCOMMCHANNEL,
    META_IOBLUETOOTHRFCOMMCHANNEL,
    RO_IOBLUETOOTHRFCOMMCHANNEL,
    MRO_IOBLUETOOTHRFCOMMCHANNEL,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "IOBluetoothSDPServiceRecord",
    OBJC_CLASS_IOBLUETOOTHSDPSERVICERECORD,
    META_IOBLUETOOTHSDPSERVICERECORD,
    RO_IOBLUETOOTHSDPSERVICERECORD,
    MRO_IOBLUETOOTHSDPSERVICERECORD,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "IOBluetoothSDPUUID",
    OBJC_CLASS_IOBLUETOOTHSDPUUID,
    META_IOBLUETOOTHSDPUUID,
    RO_IOBLUETOOTHSDPUUID,
    MRO_IOBLUETOOTHSDPUUID,
    core::ptr::null(),
    core::ptr::null()
);
