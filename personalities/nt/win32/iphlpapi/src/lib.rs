//! Our `iphlpapi.dll` (ADR 0155): the interface and address queries
//! Chrome's network service makes (`GetAdaptersAddresses`, `GetIfTable2`,
//! `NotifyAddrChange`). Poly's interfaces come from `\Device\Afd`
//! (`IF_LIST`, via `poly-win32-netrt`); the memory layouts are
//! `poly-iphlp`'s (host-tested). Address changes never happen (Poly's
//! addresses are the boot setting), so a notification stays pending until
//! it is cancelled.

#![no_std]
#![allow(clippy::missing_safety_doc)]

extern crate alloc;

use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use poly_iphlp::{self as ip, luid, oldapi, routes, tables};
use poly_win32_netrt as rt;
use rt::Handle;

const TRUE: i32 = 1;
const FALSE: i32 = 0;
/// `ERROR_NETWORK_UNREACHABLE` (`winerror.h`).
const ERROR_NETWORK_UNREACHABLE: u32 = 1231;
/// `STATUS_CANCELLED`, `STATUS_PENDING` (`ntstatus.h`).
const STATUS_CANCELLED: usize = 0xC000_0120;
const STATUS_PENDING: usize = 0x103;
/// `OVERLAPPED` (`minwinbase.h`): `hEvent` is at 24.
const OVERLAPPED_INTERNAL: usize = 0;
/// `OVERLAPPED.hEvent`: 16 on 32-bit x86 (2 * 4 + 8), 24 on 64-bit x86_64 (2 * 8 + 8).
const OVERLAPPED_EVENT: usize = 2 * core::mem::size_of::<usize>() + 8;
const PTR_SIZE: usize = core::mem::size_of::<usize>();

// ----- GetAdaptersAddresses and the older calls -----------------------------------------

/// Copy `bytes` to the caller's buffer.
unsafe fn copy_out(bytes: &[u8], to: *mut u8) {
    // SAFETY: the caller's buffer, checked to hold at least `bytes.len()`.
    unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), to, bytes.len()) };
}

/// `GetAdaptersAddresses(Family, Flags, Reserved, AdapterAddresses, SizePointer)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetAdaptersAddresses(
    family: u32,
    flags: u32,
    reserved: *mut u8,
    addresses: *mut u8,
    size: *mut u32,
) -> u32 {
    // A non-NULL `reserved` is not refused (observed on Windows).
    let _ = reserved;
    if size.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    let capacity = if addresses.is_null() { 0 } else { unsafe { size.read() } };
    match ip::adapters::call_for(&rt::interfaces(), family, flags, addresses as u64, capacity, PTR_SIZE) {
        Ok(bytes) => {
            // SAFETY: `capacity` covered `bytes`.
            unsafe { copy_out(&bytes, addresses) };
            ip::NO_ERROR
        }
        Err((e, need)) => {
            if e == ip::ERROR_BUFFER_OVERFLOW {
                // SAFETY: checked non-null.
                unsafe { size.write(need) };
            }
            e
        }
    }
}

/// `GetAdaptersInfo(AdapterInfo, SizePointer)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetAdaptersInfo(info: *mut u8, size: *mut u32) -> u32 {
    if size.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    let capacity = if info.is_null() { 0 } else { unsafe { size.read() } };
    match oldapi::adapter_info_call_for(&rt::interfaces(), info as u64, capacity, PTR_SIZE) {
        Ok(bytes) => {
            // SAFETY: `capacity` covered `bytes`.
            unsafe { copy_out(&bytes, info) };
            ip::NO_ERROR
        }
        Err((e, need)) => {
            if e == ip::ERROR_BUFFER_OVERFLOW {
                // SAFETY: checked non-null.
                unsafe { size.write(need) };
            }
            e
        }
    }
}

/// `GetNetworkParams(pFixedInfo, pOutBufLen)` (Learn): the host name and
/// DNS servers; a NULL buffer is a short one.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetNetworkParams(info: *mut u8, size: *mut u32) -> u32 {
    if size.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    let capacity = if info.is_null() { 0 } else { unsafe { size.read() } };
    match oldapi::network_params_call_for(&rt::host_name(), &rt::interfaces(), info as u64, capacity, PTR_SIZE) {
        Ok(bytes) => {
            // SAFETY: `capacity` covered `bytes`.
            unsafe { copy_out(&bytes, info) };
            ip::NO_ERROR
        }
        Err((e, need)) => {
            // SAFETY: checked non-null.
            unsafe { size.write(need) };
            e
        }
    }
}

/// `GetInterfaceInfo(IfTable, SizePointer)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetInterfaceInfo(info: *mut u8, size: *mut u32) -> u32 {
    if size.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    let capacity = if info.is_null() { 0 } else { unsafe { size.read() } };
    match oldapi::interface_info_call(&rt::interfaces(), capacity) {
        Ok(bytes) => {
            // SAFETY: `capacity` covered `bytes`.
            unsafe { copy_out(&bytes, info) };
            ip::NO_ERROR
        }
        Err((e, need)) => {
            // SAFETY: checked non-null.
            unsafe { size.write(need) };
            e
        }
    }
}

/// `GetNumberOfInterfaces(NumInterfaces*)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetNumberOfInterfaces(n: *mut u32) -> u32 {
    if n.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    unsafe { n.write(rt::interfaces().len() as u32) };
    ip::NO_ERROR
}

/// `IpReleaseAddress` / `IpRenewAddress`: Poly's addresses are static.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn IpReleaseAddress(_map: *const u8) -> u32 {
    ip::ERROR_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn IpRenewAddress(_map: *const u8) -> u32 {
    ip::ERROR_NOT_SUPPORTED
}

// ----- GetIfTable2 / FreeMibTable ---------------------------------------------------------

/// `GetIfTable2(Table**)`: the table is allocated here and freed by `FreeMibTable`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetIfTable2(table: *mut *mut u8) -> u32 {
    if table.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    let bytes = ip::ifrow::table(&rt::interfaces());
    let p = rt::heap_copy(&bytes);
    if p.is_null() {
        return ip::ERROR_NOT_ENOUGH_MEMORY;
    }
    // SAFETY: checked non-null.
    unsafe { table.write(p) };
    ip::NO_ERROR
}

/// `FreeMibTable(Memory)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn FreeMibTable(memory: *mut u8) {
    // SAFETY: a table from `GetIfTable2` / `GetIpForwardTable2`, or null.
    unsafe { rt::heap_free(memory) };
}

/// `GetIfEntry2(Row: PMIB_IF_ROW2)`: reads `InterfaceLuid` (offset 0) or `InterfaceIndex`
/// (offset 8) and fills the 1352-byte row.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetIfEntry2(row: *mut u8) -> u32 {
    if row.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: caller provides a 1352-byte `MIB_IF_ROW2`.
    let (luid_val, index) =
        unsafe { (core::ptr::read_unaligned(row.cast::<u64>()), core::ptr::read_unaligned(row.add(8).cast::<u32>())) };
    match ip::ifrow::entry(&rt::interfaces(), luid_val, index) {
        Some(bytes) => {
            // SAFETY: caller's buffer is `MIB_IF_ROW2` (1352 bytes).
            unsafe { copy_out(&bytes, row) };
            ip::NO_ERROR
        }
        None => routes::ERROR_NOT_FOUND,
    }
}

// ----- routing tables and best route -------------------------------------------------------

/// `GetIpForwardTable(pIpForwardTable, pdwSize, bOrder)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetIpForwardTable(table: *mut u8, size: *mut u32, _order: i32) -> u32 {
    if size.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    let capacity = if table.is_null() { 0 } else { unsafe { size.read() } };
    match routes::forward_table_v4_call(&rt::interfaces(), capacity) {
        Ok(bytes) => {
            // SAFETY: `capacity` covered `bytes`.
            unsafe {
                copy_out(&bytes, table);
                size.write(bytes.len() as u32);
            }
            ip::NO_ERROR
        }
        Err((e, need)) => {
            // SAFETY: checked non-null.
            unsafe { size.write(need) };
            e
        }
    }
}

/// `GetIpForwardTable2(Family, Table**)`: allocated here and freed by `FreeMibTable`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetIpForwardTable2(family: u16, table: *mut *mut u8) -> u32 {
    if table.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    let bytes = match routes::forward_table2(&rt::interfaces(), u32::from(family)) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let p = rt::heap_copy(&bytes);
    if p.is_null() {
        return ip::ERROR_NOT_ENOUGH_MEMORY;
    }
    // SAFETY: checked non-null.
    unsafe { table.write(p) };
    ip::NO_ERROR
}

/// `GetBestRoute(dwDestAddr, dwSourceAddr, pBestRoute)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetBestRoute(dest: u32, _source: u32, best_route: *mut u8) -> u32 {
    if best_route.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    match routes::best_route_v4(&rt::interfaces(), dest.to_le_bytes()) {
        Some(r) => {
            let row = routes::encode_best_route_v4(&r);
            // SAFETY: caller's `MIB_IPFORWARDROW` (56 bytes).
            unsafe { copy_out(&row, best_route) };
            ip::NO_ERROR
        }
        None => ERROR_NETWORK_UNREACHABLE,
    }
}

/// `GetBestRoute2(InterfaceLuid, InterfaceIndex, SourceAddress, DestinationAddress,
/// AddressSortOptions, BestRoute, BestSourceAddress)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetBestRoute2(
    _if_luid: *const u64,
    _if_index: u32,
    _source: *const u8,
    dest: *const u8,
    _sort_options: u32,
    best_route: *mut u8,
    best_source: *mut u8,
) -> u32 {
    if dest.is_null() || best_route.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    let ifs = rt::interfaces();
    // SAFETY: `dest` points to a `SOCKADDR_INET`.
    let route = unsafe {
        match core::ptr::read_unaligned(dest.cast::<u16>()) {
            2 => {
                let mut ip4 = [0u8; 4];
                core::ptr::copy_nonoverlapping(dest.add(4), ip4.as_mut_ptr(), 4);
                routes::best_route_v4(&ifs, ip4)
            }
            23 => {
                let mut ip6 = [0u8; 16];
                core::ptr::copy_nonoverlapping(dest.add(8), ip6.as_mut_ptr(), 16);
                routes::best_route_v6(&ifs, ip6)
            }
            _ => return ip::ERROR_INVALID_PARAMETER,
        }
    };
    let Some(r) = route else { return ERROR_NETWORK_UNREACHABLE };
    let row = routes::encode_best_route2(&r);
    // SAFETY: caller's `MIB_IPFORWARD_ROW2` (104 bytes).
    unsafe { copy_out(&row, best_route) };
    if !best_source.is_null() {
        let src = routes::best_source_addr(&ifs, &r);
        // SAFETY: caller's `SOCKADDR_INET` (28 bytes).
        unsafe { copy_out(&src, best_source) };
    }
    ip::NO_ERROR
}

// ----- TCP / UDP connection tables ---------------------------------------------------------

/// `GetTcpTable2(TcpTable, SizePointer, Order)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetTcpTable2(table: *mut u8, size: *mut u32, _order: i32) -> u32 {
    if size.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    let capacity = if table.is_null() { 0 } else { unsafe { size.read() } };
    match tables::tcp_table2_call(&[], capacity) {
        Ok(bytes) => {
            // SAFETY: `capacity` covered `bytes`.
            unsafe {
                copy_out(&bytes, table);
                size.write(bytes.len() as u32);
            }
            ip::NO_ERROR
        }
        Err((e, need)) => {
            // SAFETY: checked non-null.
            unsafe { size.write(need) };
            e
        }
    }
}

/// `GetExtendedTcpTable(pTcpTable, pdwSize, bOrder, ulAf, TableClass, Reserved)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetExtendedTcpTable(
    table: *mut u8,
    size: *mut u32,
    _order: i32,
    family: u32,
    table_class: u32,
    _reserved: u32,
) -> u32 {
    if size.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    let capacity = if table.is_null() { 0 } else { unsafe { size.read() } };
    match tables::extended_tcp_table_empty(family, table_class, capacity) {
        Ok(bytes) => {
            // SAFETY: `capacity` covered `bytes`.
            unsafe {
                copy_out(&bytes, table);
                size.write(bytes.len() as u32);
            }
            ip::NO_ERROR
        }
        Err((e, need)) => {
            if need != 0 {
                // SAFETY: checked non-null.
                unsafe { size.write(need) };
            }
            e
        }
    }
}

/// `GetUdpTable(pUdpTable, pdwSize, bOrder)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetUdpTable(table: *mut u8, size: *mut u32, _order: i32) -> u32 {
    if size.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    let capacity = if table.is_null() { 0 } else { unsafe { size.read() } };
    match tables::udp_table_call(&[], capacity) {
        Ok(bytes) => {
            // SAFETY: `capacity` covered `bytes`.
            unsafe {
                copy_out(&bytes, table);
                size.write(bytes.len() as u32);
            }
            ip::NO_ERROR
        }
        Err((e, need)) => {
            // SAFETY: checked non-null.
            unsafe { size.write(need) };
            e
        }
    }
}

/// `GetExtendedUdpTable(pUdpTable, pdwSize, bOrder, ulAf, TableClass, Reserved)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetExtendedUdpTable(
    table: *mut u8,
    size: *mut u32,
    _order: i32,
    family: u32,
    table_class: u32,
    _reserved: u32,
) -> u32 {
    if size.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    let capacity = if table.is_null() { 0 } else { unsafe { size.read() } };
    match tables::extended_udp_table_empty(family, table_class, capacity) {
        Ok(bytes) => {
            // SAFETY: `capacity` covered `bytes`.
            unsafe {
                copy_out(&bytes, table);
                size.write(bytes.len() as u32);
            }
            ip::NO_ERROR
        }
        Err((e, need)) => {
            if need != 0 {
                // SAFETY: checked non-null.
                unsafe { size.write(need) };
            }
            e
        }
    }
}

// ----- LUID conversions --------------------------------------------------------------------

/// `ConvertInterfaceIndexToLuid(InterfaceIndex, InterfaceLuid)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ConvertInterfaceIndexToLuid(index: u32, out_luid: *mut u64) -> u32 {
    if out_luid.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    match luid::index_to_luid(&rt::interfaces(), index) {
        Ok(v) => {
            // SAFETY: checked non-null.
            unsafe { out_luid.write(v) };
            ip::NO_ERROR
        }
        Err(e) => e,
    }
}

/// `ConvertInterfaceLuidToIndex(InterfaceLuid, InterfaceIndex)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ConvertInterfaceLuidToIndex(in_luid: *const u64, out_index: *mut u32) -> u32 {
    if in_luid.is_null() || out_index.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    let v = unsafe { in_luid.read_unaligned() };
    match luid::luid_to_index(&rt::interfaces(), v) {
        Ok(idx) => {
            // SAFETY: checked non-null.
            unsafe { out_index.write(idx) };
            ip::NO_ERROR
        }
        Err(e) => e,
    }
}

/// `ConvertInterfaceLuidToGuid(InterfaceLuid, InterfaceGuid)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ConvertInterfaceLuidToGuid(in_luid: *const u64, out_guid: *mut u8) -> u32 {
    if in_luid.is_null() || out_guid.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    let v = unsafe { in_luid.read_unaligned() };
    match luid::luid_to_guid(&rt::interfaces(), v) {
        Ok(g) => {
            // SAFETY: caller's 16-byte GUID buffer.
            unsafe { copy_out(&g, out_guid) };
            ip::NO_ERROR
        }
        Err(e) => e,
    }
}

unsafe fn write_wide_exact(s: &str, out: *mut u16, cap: usize) -> u32 {
    if out.is_null() || cap == 0 {
        return ip::ERROR_INVALID_PARAMETER;
    }
    let units: Vec<u16> = s.encode_utf16().collect();
    if units.len() + 1 > cap {
        return ip::ERROR_NOT_ENOUGH_MEMORY;
    }
    // SAFETY: `out` holds at least `units.len() + 1` UTF-16 code units.
    unsafe {
        core::ptr::copy_nonoverlapping(units.as_ptr(), out, units.len());
        out.add(units.len()).write(0);
    }
    ip::NO_ERROR
}

/// `ConvertInterfaceLuidToAlias(InterfaceLuid, InterfaceAlias, Length)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ConvertInterfaceLuidToAlias(in_luid: *const u64, alias: *mut u16, length: usize) -> u32 {
    if in_luid.is_null() || alias.is_null() || length == 0 {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    let v = unsafe { in_luid.read_unaligned() };
    match luid::luid_to_alias(&rt::interfaces(), v) {
        // SAFETY: caller's buffer of `length` UTF-16 code units.
        Ok(s) => unsafe { write_wide_exact(&s, alias, length) },
        Err(e) => e,
    }
}

/// `ConvertInterfaceLuidToNameW(InterfaceLuid, InterfaceName, Length)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ConvertInterfaceLuidToNameW(in_luid: *const u64, name: *mut u16, length: usize) -> u32 {
    if in_luid.is_null() || name.is_null() || length == 0 {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    let v = unsafe { in_luid.read_unaligned() };
    match luid::luid_to_name(&rt::interfaces(), v) {
        // SAFETY: caller's buffer of `length` UTF-16 code units.
        Ok(s) => unsafe { write_wide_exact(&s, name, length) },
        Err(e) => e,
    }
}

/// `ConvertInterfaceLuidToNameA(InterfaceLuid, InterfaceName, Length)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ConvertInterfaceLuidToNameA(in_luid: *const u64, name: *mut u8, length: usize) -> u32 {
    if in_luid.is_null() || name.is_null() || length == 0 {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: checked non-null.
    let v = unsafe { in_luid.read_unaligned() };
    match luid::luid_to_name(&rt::interfaces(), v) {
        Ok(s) => {
            if s.len() + 1 > length {
                return ip::ERROR_NOT_ENOUGH_MEMORY;
            }
            // SAFETY: caller's buffer holds `s.len() + 1` bytes.
            unsafe {
                copy_out(s.as_bytes(), name);
                name.add(s.len()).write(0);
            }
            ip::NO_ERROR
        }
        Err(e) => e,
    }
}

/// `ConvertInterfaceNameToLuidW(InterfaceName, InterfaceLuid)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ConvertInterfaceNameToLuidW(name: *const u16, out_luid: *mut u64) -> u32 {
    if name.is_null() || out_luid.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: NUL-terminated UTF-16 string.
    let Some(s) = (unsafe { rt::wstr(name) }) else { return ip::ERROR_INVALID_PARAMETER };
    match luid::name_to_luid(&rt::interfaces(), &s) {
        Ok(v) => {
            // SAFETY: checked non-null.
            unsafe { out_luid.write(v) };
            ip::NO_ERROR
        }
        Err(e) => e,
    }
}

// ----- index and name ----------------------------------------------------------------------

/// `if_indextoname(InterfaceIndex, InterfaceName[IF_NAMESIZE = 256])`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn if_indextoname(index: u32, name: *mut u8) -> *mut u8 {
    if name.is_null() {
        return core::ptr::null_mut();
    }
    match oldapi::index_to_name(&rt::interfaces(), index) {
        Some(n) => {
            // SAFETY: the caller's buffer of IF_NAMESIZE bytes.
            unsafe {
                core::ptr::copy_nonoverlapping(n.as_ptr(), name, n.len());
                name.add(n.len()).write(0);
            }
            name
        }
        None => core::ptr::null_mut(),
    }
}

/// `if_nametoindex(InterfaceName)`: 0 for an unknown name.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn if_nametoindex(name: *const u8) -> u32 {
    if name.is_null() {
        return 0;
    }
    let mut n = 0;
    // SAFETY: a NUL-terminated string.
    let s = unsafe {
        while *name.add(n) != 0 {
            n += 1;
        }
        core::slice::from_raw_parts(name, n)
    };
    core::str::from_utf8(s).map_or(0, |s| oldapi::name_to_index(&rt::interfaces(), s))
}

// ----- the best interface -------------------------------------------------------------------

/// `GetBestInterface(dwDestAddr, pdwBestIfIndex)`: `dwDestAddr` is the address as it lies in memory
/// (network order bytes in a little-endian `DWORD`).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetBestInterface(dest: u32, index: *mut u32) -> u32 {
    if index.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    match oldapi::best_interface_v4(&rt::interfaces(), dest.to_le_bytes()) {
        Some(i) => {
            // SAFETY: checked non-null.
            unsafe { index.write(i) };
            ip::NO_ERROR
        }
        None => ERROR_NETWORK_UNREACHABLE,
    }
}

/// `GetBestInterfaceEx(pDestAddr: SOCKADDR*, pdwBestIfIndex)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetBestInterfaceEx(dest: *const u8, index: *mut u32) -> u32 {
    if dest.is_null() || index.is_null() {
        return ip::ERROR_INVALID_PARAMETER;
    }
    // SAFETY: a SOCKADDR_IN or SOCKADDR_IN6 (the family says which).
    let best = unsafe {
        match core::ptr::read_unaligned(dest.cast::<u16>()) {
            2 => {
                let mut a = [0u8; 4];
                core::ptr::copy_nonoverlapping(dest.add(4), a.as_mut_ptr(), 4);
                oldapi::best_interface_v4(&rt::interfaces(), a)
            }
            23 => {
                let mut a = [0u8; 16];
                core::ptr::copy_nonoverlapping(dest.add(8), a.as_mut_ptr(), 16);
                oldapi::best_interface_v6(&rt::interfaces(), a)
            }
            _ => return ip::ERROR_INVALID_PARAMETER,
        }
    };
    match best {
        Some(i) => {
            // SAFETY: checked non-null.
            unsafe { index.write(i) };
            ip::NO_ERROR
        }
        None => ERROR_NETWORK_UNREACHABLE,
    }
}

// ----- address-change notification --------------------------------------------------------

/// The `OVERLAPPED`s waiting for an address change (as addresses), behind a spin lock.
struct Pending {
    locked: AtomicBool,
    list: core::cell::UnsafeCell<Vec<usize>>,
}

// SAFETY: access to `list` is serialised by `locked`.
unsafe impl Sync for Pending {}

static PENDING: Pending = Pending { locked: AtomicBool::new(false), list: core::cell::UnsafeCell::new(Vec::new()) };

fn with_pending<R>(f: impl FnOnce(&mut Vec<usize>) -> R) -> R {
    while PENDING.locked.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: the lock is held.
    let r = f(unsafe { &mut *PENDING.list.get() });
    PENDING.locked.store(false, Ordering::Release);
    r
}

/// `NotifyAddrChange(Handle*, OVERLAPPED*)`: with both given, the request is asynchronous
/// (`ERROR_IO_PENDING`; the overlapped's event is signalled at a change, or when the request is
/// cancelled). Without them the call waits for a change, which never comes.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn NotifyAddrChange(handle: *mut Handle, overlapped: *mut u8) -> u32 {
    if overlapped.is_null() {
        // Synchronous: wait for ever on an event nobody signals.
        // SAFETY: plain kernel32 calls.
        unsafe {
            let ev = rt::CreateEventW(core::ptr::null(), 1, 0, core::ptr::null());
            if ev != 0 {
                rt::WaitForSingleObject(ev, u32::MAX);
                rt::CloseHandle(ev);
            }
        }
        return ip::NO_ERROR;
    }
    // SAFETY: the caller's OVERLAPPED.
    let event = unsafe { core::ptr::read_unaligned(overlapped.add(OVERLAPPED_EVENT).cast::<Handle>()) };
    // SAFETY: the caller's OVERLAPPED: the request is pending (`STATUS_PENDING` in `Internal`).
    unsafe { core::ptr::write_unaligned(overlapped.add(OVERLAPPED_INTERNAL).cast::<usize>(), STATUS_PENDING) };
    if !handle.is_null() {
        // SAFETY: the caller's variable. Windows hands back a handle for the request; the
        // overlapped's event (or 1) identifies it here.
        unsafe { handle.write(if event != 0 { event } else { 1 }) };
    }
    with_pending(|l| l.push(overlapped as usize));
    ip::ERROR_IO_PENDING
}

/// `CancelIPChangeNotify(OVERLAPPED*)`: the request is completed as cancelled and its event set.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CancelIPChangeNotify(overlapped: *mut u8) -> i32 {
    // A NULL, unknown or already cancelled OVERLAPPED: FALSE, the last error is not set (observed on Windows).
    if overlapped.is_null() {
        return FALSE;
    }
    let found = with_pending(|l| match l.iter().position(|&p| p == overlapped as usize) {
        Some(i) => {
            l.remove(i);
            true
        }
        None => false,
    });
    if !found {
        return FALSE;
    }
    // SAFETY: the caller's OVERLAPPED, still valid while the request was pending (Learn).
    unsafe {
        core::ptr::write_unaligned(overlapped.add(OVERLAPPED_INTERNAL).cast::<usize>(), STATUS_CANCELLED);
        let event = core::ptr::read_unaligned(overlapped.add(OVERLAPPED_EVENT).cast::<Handle>());
        if event != 0 {
            rt::SetEvent(event);
        }
    }
    TRUE
}

/// `NotifyRouteChange(Handle*, OVERLAPPED*)`: the same, for routes (which never change either).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn NotifyRouteChange(handle: *mut Handle, overlapped: *mut u8) -> u32 {
    // SAFETY: the caller's arguments.
    unsafe { NotifyAddrChange(handle, overlapped) }
}

/// Monotonic token generator for `NotifyIpInterfaceChange` handles.
static NEXT_MIB_NOTIFY: AtomicIsize = AtomicIsize::new(0x4D49_0001);

/// Live `NotifyIpInterfaceChange` registration handles.
struct MibNotifies {
    locked: AtomicBool,
    list: core::cell::UnsafeCell<Vec<Handle>>,
}

// SAFETY: access to `list` is serialised by `locked`.
unsafe impl Sync for MibNotifies {}

static MIB_NOTIFIES: MibNotifies =
    MibNotifies { locked: AtomicBool::new(false), list: core::cell::UnsafeCell::new(Vec::new()) };

fn with_mib_notifies<R>(f: impl FnOnce(&mut Vec<Handle>) -> R) -> R {
    while MIB_NOTIFIES.locked.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: the lock is held.
    let r = f(unsafe { &mut *MIB_NOTIFIES.list.get() });
    MIB_NOTIFIES.locked.store(false, Ordering::Release);
    r
}

/// `NotifyIpInterfaceChange(Family, Callback, CallerContext, InitialNotification, NotificationHandle)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn NotifyIpInterfaceChange(
    family: u16,
    callback: *const u8,
    _context: *mut u8,
    _initial: u8,
    out_handle: *mut Handle,
) -> u32 {
    if !matches!(u32::from(family), ip::AF_UNSPEC | ip::AF_INET | ip::AF_INET6)
        || callback.is_null()
        || out_handle.is_null()
    {
        return ip::ERROR_INVALID_PARAMETER;
    }
    let h = NEXT_MIB_NOTIFY.fetch_add(1, Ordering::AcqRel);
    with_mib_notifies(|l| l.push(h));
    // SAFETY: checked non-null.
    unsafe { out_handle.write(h) };
    ip::NO_ERROR
}

/// `CancelMibChangeNotify2(NotificationHandle)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CancelMibChangeNotify2(handle: Handle) -> u32 {
    if handle == 0 {
        return ip::ERROR_INVALID_PARAMETER;
    }
    let removed = with_mib_notifies(|l| match l.iter().position(|&h| h == handle) {
        Some(i) => {
            l.swap_remove(i);
            true
        }
        None => false,
    });
    if removed { ip::NO_ERROR } else { ip::ERROR_INVALID_PARAMETER }
}

/// The entry point (`DllMain`): nothing to set up.
#[unsafe(no_mangle)]
pub extern "system" fn iphlpapi_main(_module: *mut u8, _reason: u32, _reserved: *mut u8) -> i32 {
    TRUE
}

mod apps;
