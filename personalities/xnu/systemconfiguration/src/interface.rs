//! `SCNetworkInterface` exported functions.

use crate::cf::{self, CfObjHeader, NETWORK_INTERFACE_CLASS, Ref, id};
use alloc::boxed::Box;
use alloc::vec::Vec;
use poly_sysconfig::error;
use poly_sysconfig::interface::NetworkInterface;

/// Opaque CoreFoundation-compatible `SCNetworkInterface` object.
#[repr(C)]
pub struct SCNetworkInterfaceObj {
    header: CfObjHeader,
    iface: NetworkInterface,
    bsd_name_cf: Ref,
    hw_addr_cf: Ref,
}

impl SCNetworkInterfaceObj {
    fn new(iface: NetworkInterface) -> Self {
        let bsd_name_cf = cf::make_string(&iface.bsd_name);
        let hw_addr_cf = cf::make_string(&iface.hardware_address);
        Self {
            header: CfObjHeader::new(&NETWORK_INTERFACE_CLASS, id::NETWORK_INTERFACE),
            iface,
            bsd_name_cf,
            hw_addr_cf,
        }
    }
}

/// Returns a `CFArrayRef` containing all virtual network interfaces.
#[unsafe(no_mangle)]
pub extern "C" fn SCNetworkInterfaceCopyAll() -> Ref {
    let ifaces = NetworkInterface::all_default();
    let mut refs: Vec<Ref> = Vec::with_capacity(ifaces.len());
    for iface in ifaces {
        let obj = Box::new(SCNetworkInterfaceObj::new(iface));
        refs.push(Box::into_raw(obj) as Ref);
    }
    let arr = cf::make_array(&refs);
    for r in refs {
        cf::release_opt(r);
    }
    error::set_last_error(error::kSCStatusOK);
    arr
}

/// Returns the BSD name (e.g., `"en0"`) of `interface`.
#[unsafe(no_mangle)]
pub extern "C" fn SCNetworkInterfaceGetBSDName(interface: Ref) -> Ref {
    if interface.is_null() {
        return core::ptr::null();
    }
    // SAFETY: `interface` is a valid `SCNetworkInterfaceObj` per the API contract.
    let obj = unsafe { &*(interface as *const SCNetworkInterfaceObj) };
    let _ = &obj.iface.bsd_name;
    obj.bsd_name_cf
}

/// Returns the hardware MAC address string of `interface`.
#[unsafe(no_mangle)]
pub extern "C" fn SCNetworkInterfaceGetHardwareAddressString(interface: Ref) -> Ref {
    if interface.is_null() {
        return core::ptr::null();
    }
    // SAFETY: `interface` is a valid `SCNetworkInterfaceObj` per the API contract.
    let obj = unsafe { &*(interface as *const SCNetworkInterfaceObj) };
    let _ = &obj.iface.hardware_address;
    obj.hw_addr_cf
}
