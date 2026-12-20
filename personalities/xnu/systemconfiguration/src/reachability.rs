//! `SCNetworkReachability` exported functions.

use crate::cf::{Boolean, CfObjHeader, NETWORK_REACHABILITY_CLASS, Ref, id};
use alloc::boxed::Box;
use alloc::string::String;
use core::ffi::{CStr, c_char, c_void};
use core::net::{IpAddr, Ipv4Addr, SocketAddr};
use poly_sysconfig::error;
use poly_sysconfig::reachability::{self, ReachabilityTarget};

/// Opaque CoreFoundation-compatible `SCNetworkReachability` object.
#[repr(C)]
pub struct SCNetworkReachabilityObj {
    header: CfObjHeader,
    target: ReachabilityTarget,
    callback: Option<extern "C" fn(Ref, u32, *mut c_void)>,
    info: *mut c_void,
    scheduled: bool,
}

/// Creates an `SCNetworkReachability` target for a BSD `struct sockaddr`.
#[unsafe(no_mangle)]
pub extern "C" fn SCNetworkReachabilityCreateWithAddress(_allocator: Ref, address: *const u8) -> Ref {
    if address.is_null() {
        error::set_last_error(error::kSCStatusInvalidArgument);
        return core::ptr::null();
    }
    // SAFETY: `address` points to a BSD `struct sockaddr` whose first byte is `sa_len`.
    let sa_len = unsafe { *address } as usize;
    let slice_len = sa_len.clamp(4, 28);
    // SAFETY: `address` is valid for `slice_len` bytes per the BSD `sockaddr` contract.
    let bytes = unsafe { core::slice::from_raw_parts(address, slice_len) };
    let addr = reachability::parse_bsd_sockaddr(bytes)
        .unwrap_or_else(|| SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0));

    let obj = Box::new(SCNetworkReachabilityObj {
        header: CfObjHeader::new(&NETWORK_REACHABILITY_CLASS, id::NETWORK_REACHABILITY),
        target: ReachabilityTarget::Address(addr),
        callback: None,
        info: core::ptr::null_mut(),
        scheduled: false,
    });
    error::set_last_error(error::kSCStatusOK);
    Box::into_raw(obj) as Ref
}

/// Creates an `SCNetworkReachability` target for a hostname C string.
#[unsafe(no_mangle)]
pub extern "C" fn SCNetworkReachabilityCreateWithName(_allocator: Ref, nodename: *const c_char) -> Ref {
    if nodename.is_null() {
        error::set_last_error(error::kSCStatusInvalidArgument);
        return core::ptr::null();
    }
    // SAFETY: `nodename` is a NUL-terminated C string per the API contract.
    let name = unsafe { CStr::from_ptr(nodename) }.to_string_lossy().into_owned();
    let obj = Box::new(SCNetworkReachabilityObj {
        header: CfObjHeader::new(&NETWORK_REACHABILITY_CLASS, id::NETWORK_REACHABILITY),
        target: ReachabilityTarget::Name(String::from(name.as_str())),
        callback: None,
        info: core::ptr::null_mut(),
        scheduled: false,
    });
    error::set_last_error(error::kSCStatusOK);
    Box::into_raw(obj) as Ref
}

/// Determines the reachability flags for `target`.
#[unsafe(no_mangle)]
pub extern "C" fn SCNetworkReachabilityGetFlags(target: Ref, flags: *mut u32) -> Boolean {
    if target.is_null() || flags.is_null() {
        error::set_last_error(error::kSCStatusInvalidArgument);
        return 0;
    }
    // SAFETY: `target` is a valid `SCNetworkReachabilityObj` and `flags` is writable.
    let obj = unsafe { &*(target as *const SCNetworkReachabilityObj) };
    let value = reachability::evaluate_flags(&obj.target);
    // SAFETY: `flags` is non-null and writable per the API contract.
    unsafe { *flags = value };
    error::set_last_error(error::kSCStatusOK);
    1
}

/// Assigns a client callback to be invoked on reachability changes.
#[unsafe(no_mangle)]
pub extern "C" fn SCNetworkReachabilitySetCallback(
    target: Ref,
    callout: Option<extern "C" fn(Ref, u32, *mut c_void)>,
    context: *const c_void,
) -> Boolean {
    if target.is_null() {
        error::set_last_error(error::kSCStatusInvalidArgument);
        return 0;
    }
    // SAFETY: `target` is a valid `SCNetworkReachabilityObj`.
    let obj = unsafe { &mut *(target as *mut SCNetworkReachabilityObj) };
    obj.callback = callout;
    obj.info = if context.is_null() {
        core::ptr::null_mut()
    } else {
        // `SCNetworkReachabilityContext` layout: { version: CFIndex, info: *mut c_void, ... }.
        // SAFETY: `context` is non-null and points to `SCNetworkReachabilityContext`.
        unsafe { *(context as *const *mut c_void).add(1) }
    };
    error::set_last_error(error::kSCStatusOK);
    1
}

/// Schedules `target` with the given run loop.
#[unsafe(no_mangle)]
pub extern "C" fn SCNetworkReachabilityScheduleWithRunLoop(
    target: Ref,
    _run_loop: Ref,
    _run_loop_mode: Ref,
) -> Boolean {
    if target.is_null() {
        error::set_last_error(error::kSCStatusInvalidArgument);
        return 0;
    }
    // SAFETY: `target` is a valid `SCNetworkReachabilityObj`.
    unsafe { (*(target as *mut SCNetworkReachabilityObj)).scheduled = true };
    error::set_last_error(error::kSCStatusOK);
    1
}

/// Unschedules `target` from the given run loop.
#[unsafe(no_mangle)]
pub extern "C" fn SCNetworkReachabilityUnscheduleFromRunLoop(
    target: Ref,
    _run_loop: Ref,
    _run_loop_mode: Ref,
) -> Boolean {
    if target.is_null() {
        error::set_last_error(error::kSCStatusInvalidArgument);
        return 0;
    }
    // SAFETY: `target` is a valid `SCNetworkReachabilityObj`.
    unsafe { (*(target as *mut SCNetworkReachabilityObj)).scheduled = false };
    error::set_last_error(error::kSCStatusOK);
    1
}
