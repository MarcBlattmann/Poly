//! Interface LUID conversion helpers (`netioapi.h`):
//!
//! - `ConvertInterfaceIndexToLuid`
//! - `ConvertInterfaceLuidToIndex`
//! - `ConvertInterfaceLuidToGuid`
//! - `ConvertInterfaceLuidToAlias`
//! - `ConvertInterfaceLuidToNameW` / `ConvertInterfaceLuidToNameA`
//! - `ConvertInterfaceNameToLuidW`
//!
//! Reuses `oldapi::index_to_name` so `if_indextoname` and `ConvertInterfaceLuidToName*`
//! always agree on interface names (`loopback_0`, `ethernet_32770`, ...).

use crate::{ERROR_INVALID_PARAMETER, IfInfo, oldapi};
use alloc::string::String;

/// `ERROR_FILE_NOT_FOUND` (`winerror.h`): returned when an interface index/LUID/name does not exist.
pub const ERROR_FILE_NOT_FOUND: u32 = 2;

/// Find an interface by `IfIndex`.
pub fn by_index(ifs: &[IfInfo], index: u32) -> Option<&IfInfo> {
    ifs.iter().find(|f| f.index == index)
}

/// Find an interface by `NET_LUID`.
pub fn by_luid(ifs: &[IfInfo], luid: u64) -> Option<&IfInfo> {
    ifs.iter().find(|f| f.luid() == luid)
}

/// `ConvertInterfaceIndexToLuid`.
pub fn index_to_luid(ifs: &[IfInfo], index: u32) -> Result<u64, u32> {
    if index == 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    by_index(ifs, index).map(IfInfo::luid).ok_or(ERROR_FILE_NOT_FOUND)
}

/// `ConvertInterfaceLuidToIndex`.
pub fn luid_to_index(ifs: &[IfInfo], luid: u64) -> Result<u32, u32> {
    if luid == 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    by_luid(ifs, luid).map(|f| f.index).ok_or(ERROR_FILE_NOT_FOUND)
}

/// `ConvertInterfaceLuidToGuid`.
pub fn luid_to_guid(ifs: &[IfInfo], luid: u64) -> Result<[u8; 16], u32> {
    if luid == 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    by_luid(ifs, luid).map(IfInfo::guid).ok_or(ERROR_FILE_NOT_FOUND)
}

/// `ConvertInterfaceLuidToAlias`: returns the interface's friendly name.
pub fn luid_to_alias(ifs: &[IfInfo], luid: u64) -> Result<String, u32> {
    if luid == 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    by_luid(ifs, luid).map(IfInfo::friendly_name).ok_or(ERROR_FILE_NOT_FOUND)
}

/// `ConvertInterfaceLuidToNameA` / `ConvertInterfaceLuidToNameW`.
pub fn luid_to_name(ifs: &[IfInfo], luid: u64) -> Result<String, u32> {
    if luid == 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let f = by_luid(ifs, luid).ok_or(ERROR_FILE_NOT_FOUND)?;
    oldapi::index_to_name(ifs, f.index).ok_or(ERROR_FILE_NOT_FOUND)
}

/// `ConvertInterfaceNameToLuidW` (case-insensitive match against `luid_to_name`).
pub fn name_to_luid(ifs: &[IfInfo], name: &str) -> Result<u64, u32> {
    if name.is_empty() {
        return Err(ERROR_INVALID_PARAMETER);
    }
    ifs.iter()
        .find(|f| oldapi::index_to_name(ifs, f.index).is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .map(IfInfo::luid)
        .ok_or(ERROR_INVALID_PARAMETER)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    #[test]
    fn round_trips_and_errors() {
        let lo = IfInfo::loopback();
        let e = eth();
        let ifs = [lo.clone(), e.clone()];

        assert_eq!(index_to_luid(&ifs, 1), Ok(lo.luid()));
        assert_eq!(index_to_luid(&ifs, 2), Ok(e.luid()));
        assert_eq!(index_to_luid(&ifs, 0), Err(ERROR_INVALID_PARAMETER));
        assert_eq!(index_to_luid(&ifs, 99), Err(ERROR_FILE_NOT_FOUND));

        assert_eq!(luid_to_index(&ifs, lo.luid()), Ok(1));
        assert_eq!(luid_to_index(&ifs, e.luid()), Ok(2));
        assert_eq!(luid_to_index(&ifs, 0), Err(ERROR_INVALID_PARAMETER));
        assert_eq!(luid_to_index(&ifs, 0xdead), Err(ERROR_FILE_NOT_FOUND));

        assert_eq!(luid_to_guid(&ifs, e.luid()), Ok(e.guid()));
        assert_eq!(luid_to_alias(&ifs, lo.luid()).as_deref(), Ok("Loopback Pseudo-Interface 1"));
        assert_eq!(luid_to_alias(&ifs, e.luid()).as_deref(), Ok("Ethernet"));
        assert_eq!(luid_to_name(&ifs, lo.luid()).as_deref(), Ok("loopback_0"));
        assert_eq!(luid_to_name(&ifs, e.luid()).as_deref(), Ok("ethernet_32770"));

        assert_eq!(name_to_luid(&ifs, "ethernet_32770"), Ok(e.luid()));
        assert_eq!(name_to_luid(&ifs, "ETHERNET_32770"), Ok(e.luid()));
        assert_eq!(name_to_luid(&ifs, "loopback_0"), Ok(lo.luid()));
        assert_eq!(name_to_luid(&ifs, ""), Err(ERROR_INVALID_PARAMETER));
        assert_eq!(name_to_luid(&ifs, "missing_0"), Err(ERROR_INVALID_PARAMETER));
    }
}
