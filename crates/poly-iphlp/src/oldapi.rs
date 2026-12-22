//! The older calls: `GetAdaptersInfo` (`IP_ADAPTER_INFO`, 704 bytes each,
//! `iptypes.h`), `GetInterfaceInfo` (`IP_INTERFACE_INFO`) and
//! `if_indextoname`. They list the IPv4 adapters; the loopback is not one
//! of them (Learn: `GetAdaptersInfo` returns Ethernet and similar adapters).
//!
//! `IP_ADAPTER_INFO` (x64): Next 0, ComboIndex 8, AdapterName[260] 12,
//! Description[132] 272, AddressLength 404, Address[8] 408, Index 416,
//! Type 420, DhcpEnabled 424, CurrentIpAddress 432, IpAddressList 440,
//! GatewayList 488, DhcpServer 536, HaveWins 584, PrimaryWinsServer 592,
//! SecondaryWinsServer 640, LeaseObtained 688, LeaseExpires 696.
//! `IP_ADDR_STRING` (48): Next 0, IpAddress[16] 8, IpMask[16] 24, Context 40.

use crate::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA, IfInfo, Kind, NO_ERROR, Out};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

pub const ADAPTER_INFO_SIZE: usize = 704;
pub const ADDR_STRING_SIZE: usize = 48;
pub const ADAPTER_INFO_SIZE_32: usize = 640;
pub const ADDR_STRING_SIZE_32: usize = 40;

/// Dotted-decimal text of an IPv4 address.
pub fn dotted(a: [u8; 4]) -> String {
    let mut s = String::new();
    let _ = write!(s, "{}.{}.{}.{}", a[0], a[1], a[2], a[3]);
    s
}

/// The netmask of a prefix length.
pub fn mask(prefix: u8) -> [u8; 4] {
    let m = if prefix == 0 { 0 } else { u32::MAX << (32 - u32::from(prefix.min(32))) };
    m.to_be_bytes()
}

fn adapters(ifs: &[IfInfo]) -> Vec<&IfInfo> {
    ifs.iter().filter(|f| f.kind == Kind::Ethernet && f.ipv4.is_some()).collect()
}

fn addr_string(o: &mut Out, at: usize, ip: [u8; 4], netmask: [u8; 4], context: u32, ptr_size: usize) {
    o.put_bytes(at + ptr_size, dotted(ip).as_bytes());
    o.put_bytes(at + ptr_size + 16, dotted(netmask).as_bytes());
    o.put_u32(at + ptr_size + 32, context);
}

/// The `IP_ADAPTER_INFO` list for a buffer at `base` and pointer width (4 or 8).
pub fn adapter_info_for(ifs: &[IfInfo], base: u64, ptr_size: usize) -> Result<Vec<u8>, u32> {
    let list = adapters(ifs);
    if list.is_empty() {
        return Err(ERROR_NO_DATA);
    }
    let size = if ptr_size == 4 { ADAPTER_INFO_SIZE_32 } else { ADAPTER_INFO_SIZE };
    let combo = ptr_size;
    let name_off = combo + 4;
    let desc_off = name_off + 260;
    let addr_len_off = desc_off + 132;
    let addr_off = addr_len_off + 4;
    let index_off = addr_off + 8;
    let type_off = index_off + 4;
    let dhcp_off = type_off + 4;
    let cur_ip_off = if ptr_size == 4 { dhcp_off + 4 } else { dhcp_off + 8 };
    let ip_list_off = cur_ip_off + ptr_size;
    let addr_sz = if ptr_size == 4 { ADDR_STRING_SIZE_32 } else { ADDR_STRING_SIZE };
    let gw_list_off = ip_list_off + addr_sz;

    let mut o = Out::new(base);
    let mut prev: Option<usize> = None;
    for f in list {
        let a = o.alloc(size);
        if let Some(p) = prev {
            let ptr = o.ptr(a);
            o.put_ptr(p, ptr, ptr_size);
        }
        prev = Some(a);
        o.put_u32(a + combo, f.index);
        let name = f.adapter_name();
        o.put_bytes(a + name_off, &name.as_bytes()[..name.len().min(259)]);
        let d = f.description();
        o.put_bytes(a + desc_off, &d.as_bytes()[..d.len().min(131)]);
        o.put_u32(a + addr_len_off, 6);
        o.put_bytes(a + addr_off, &f.mac);
        o.put_u32(a + index_off, f.index);
        // MIB_IF_TYPE_ETHERNET = 6.
        o.put_u32(a + type_off, f.if_type());
        o.put_u32(a + dhcp_off, 0);
        let (ip, plen) = f.ipv4.unwrap_or(([0; 4], 0));
        addr_string(&mut o, a + ip_list_off, ip, mask(plen), 1, ptr_size);
        // CurrentIpAddress stays NULL (Learn: only for DHCP-assigned addresses).
        if let Some(g) = f.gateway {
            addr_string(&mut o, a + gw_list_off, g, [0; 4], 0, ptr_size);
        }
    }
    Ok(o.buf)
}

/// The 64-bit `IP_ADAPTER_INFO` list for a buffer at `base`.
pub fn adapter_info(ifs: &[IfInfo], base: u64) -> Result<Vec<u8>, u32> {
    adapter_info_for(ifs, base, 8)
}

/// `GetAdaptersInfo`'s whole call for pointer width `ptr_size` (4 or 8).
pub fn adapter_info_call_for(ifs: &[IfInfo], base: u64, capacity: u32, ptr_size: usize) -> Result<Vec<u8>, (u32, u32)> {
    let need = adapter_info_for(ifs, 0, ptr_size).map_err(|e| (e, 0))?.len();
    if (capacity as usize) < need {
        return Err((ERROR_BUFFER_OVERFLOW, need as u32));
    }
    adapter_info_for(ifs, base, ptr_size).map_err(|e| (e, 0))
}

/// `GetAdaptersInfo`'s whole 64-bit call: `capacity` is `*pOutBufLen`.
pub fn adapter_info_call(ifs: &[IfInfo], base: u64, capacity: u32) -> Result<Vec<u8>, (u32, u32)> {
    adapter_info_call_for(ifs, base, capacity, 8)
}

/// `IP_ADAPTER_INDEX_MAP`: `ULONG Index; WCHAR Name[MAX_ADAPTER_NAME = 128]`.
pub const INDEX_MAP_SIZE: usize = 4 + 256;

/// `GetInterfaceInfo`: `LONG NumAdapters` then the maps, the name
/// `\DEVICE\TCPIP_{GUID}`.
pub fn interface_info(ifs: &[IfInfo]) -> Vec<u8> {
    let list = adapters(ifs);
    let mut b = alloc::vec![0u8; 4 + list.len() * INDEX_MAP_SIZE];
    b[0..4].copy_from_slice(&(list.len() as i32).to_le_bytes());
    for (i, f) in list.iter().enumerate() {
        let at = 4 + i * INDEX_MAP_SIZE;
        b[at..at + 4].copy_from_slice(&f.index.to_le_bytes());
        let name = alloc::format!("\\DEVICE\\TCPIP_{}", f.adapter_name());
        for (k, c) in name.encode_utf16().take(127).enumerate() {
            b[at + 4 + k * 2..at + 6 + k * 2].copy_from_slice(&c.to_le_bytes());
        }
    }
    b
}

/// `GetInterfaceInfo`'s call: `Err((ERROR_INSUFFICIENT_BUFFER, size))` for a short buffer.
pub fn interface_info_call(ifs: &[IfInfo], capacity: u32) -> Result<Vec<u8>, (u32, u32)> {
    let b = interface_info(ifs);
    if (capacity as usize) < b.len() {
        return Err((crate::ERROR_INSUFFICIENT_BUFFER, b.len() as u32));
    }
    Ok(b)
}

/// `FIXED_INFO` (`FIXED_INFO_W2KSP1`, `iptypes.h`, x64): HostName[132] 0,
/// DomainName[132] 132, CurrentDnsServer 264, DnsServerList (an
/// `IP_ADDR_STRING`) 272, NodeType 320, ScopeId[260] 324, EnableRouting 584,
/// EnableProxy 588, EnableDns 592; 600 bytes. More DNS servers follow it as
/// `IP_ADDR_STRING`s linked from `DnsServerList.Next`.
pub const FIXED_INFO_SIZE: usize = 600;
pub const FIXED_INFO_SIZE_32: usize = 584;
/// `BROADCAST_NODETYPE` (`iptypes.h`): Poly has no WINS server.
pub const BROADCAST_NODETYPE: u32 = 1;

/// `GetNetworkParams`' `FIXED_INFO` for a buffer at `base` and pointer width (4 or 8).
pub fn network_params_for(host: &str, ifs: &[IfInfo], base: u64, ptr_size: usize) -> Vec<u8> {
    let mut servers: Vec<[u8; 4]> = Vec::new();
    for d in adapters(ifs).iter().flat_map(|f| f.dns.iter()) {
        if !servers.contains(d) {
            servers.push(*d);
        }
    }
    let fixed_size = if ptr_size == 4 { FIXED_INFO_SIZE_32 } else { FIXED_INFO_SIZE };
    let addr_size = if ptr_size == 4 { ADDR_STRING_SIZE_32 } else { ADDR_STRING_SIZE };
    let dns_list_off = 264 + ptr_size;
    let node_type_off = dns_list_off + addr_size;
    let enable_dns_off = node_type_off + 4 + 260 + 8;

    let mut o = Out::new(base);
    let f = o.alloc(fixed_size);
    o.put_bytes(f, &host.as_bytes()[..host.len().min(131)]);
    o.put_u32(f + node_type_off, BROADCAST_NODETYPE);
    o.put_u32(f + enable_dns_off, 1);
    let mut prev = f + dns_list_off;
    for (i, s) in servers.iter().enumerate() {
        let at = if i == 0 {
            f + dns_list_off
        } else {
            let at = o.alloc(addr_size);
            let ptr = o.ptr(at);
            o.put_ptr(prev, ptr, ptr_size);
            at
        };
        o.put_bytes(at + ptr_size, dotted(*s).as_bytes());
        prev = at;
    }
    o.buf
}

/// `GetNetworkParams`' 64-bit `FIXED_INFO` for a buffer at `base`.
pub fn network_params(host: &str, ifs: &[IfInfo], base: u64) -> Vec<u8> {
    network_params_for(host, ifs, base, 8)
}

/// `GetNetworkParams`' whole call for pointer width `ptr_size` (4 or 8).
pub fn network_params_call_for(
    host: &str,
    ifs: &[IfInfo],
    base: u64,
    capacity: u32,
    ptr_size: usize,
) -> Result<Vec<u8>, (u32, u32)> {
    let need = network_params_for(host, ifs, 0, ptr_size).len();
    if (capacity as usize) < need {
        return Err((ERROR_BUFFER_OVERFLOW, need as u32));
    }
    Ok(network_params_for(host, ifs, base, ptr_size))
}

/// `GetNetworkParams`' whole 64-bit call: `capacity` is `*pOutBufLen`.
pub fn network_params_call(host: &str, ifs: &[IfInfo], base: u64, capacity: u32) -> Result<Vec<u8>, (u32, u32)> {
    network_params_call_for(host, ifs, base, capacity, 8)
}

/// `if_indextoname`: the interface's name as Windows spells it
/// (`ethernet_<n>`, `loopback_0`), or `None` for an unknown index.
pub fn index_to_name(ifs: &[IfInfo], index: u32) -> Option<String> {
    let f = ifs.iter().find(|f| f.index == index)?;
    Some(match f.kind {
        Kind::Loopback => String::from("loopback_0"),
        Kind::Ethernet => alloc::format!("ethernet_{}", 32768 + f.index),
    })
}

/// `if_nametoindex` for the same names.
pub fn name_to_index(ifs: &[IfInfo], name: &str) -> u32 {
    ifs.iter().find(|f| index_to_name(ifs, f.index).as_deref() == Some(name)).map_or(0, |f| f.index)
}

/// `GetBestInterface`: the interface that reaches IPv4 `dest` best: the one
/// whose subnet holds it (longest prefix), else the one with a default gateway,
/// else `None` (`ERROR_NETWORK_UNREACHABLE`, 1231). The loopback range goes to the loopback.
pub fn best_interface_v4(ifs: &[IfInfo], dest: [u8; 4]) -> Option<u32> {
    let d = u32::from_be_bytes(dest);
    let mut best: Option<(u8, u32)> = None;
    for f in ifs.iter().filter(|f| f.up) {
        if let Some((a, plen)) = f.ipv4 {
            let m = u32::from_be_bytes(mask(plen));
            if u32::from_be_bytes(a) & m == d & m && best.is_none_or(|(p, _)| plen > p) {
                best = Some((plen, f.index));
            }
        }
    }
    best.map(|(_, i)| i).or_else(|| ifs.iter().find(|f| f.up && f.gateway.is_some()).map(|f| f.index))
}

/// `GetBestInterfaceEx` for an IPv6 destination: the loopback for `::1`, else the interface with
/// an IPv6 address (the link-local scope) or `None`.
pub fn best_interface_v6(ifs: &[IfInfo], dest: [u8; 16]) -> Option<u32> {
    let mut lo = [0u8; 16];
    lo[15] = 1;
    if dest == lo {
        return ifs.iter().find(|f| f.kind == Kind::Loopback).map(|f| f.index);
    }
    if dest[0] == 0xfe && dest[1] & 0xc0 == 0x80 {
        return ifs.iter().find(|f| f.up && f.kind == Kind::Ethernet && f.ipv6.is_some()).map(|f| f.index);
    }
    None
}

#[allow(dead_code)]
const _: u32 = NO_ERROR;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    #[test]
    fn network_params_has_the_host_and_each_dns_server_once() {
        let ifs = [IfInfo::loopback(), eth()];
        let b = network_params("poly", &ifs, 0x5000);
        assert_eq!(b.len(), FIXED_INFO_SIZE);
        assert_eq!(ansi_at(&b, 0), "poly");
        assert_eq!(ansi_at(&b, 132), "");
        assert_eq!(u64_at(&b, 264), 0);
        assert_eq!((u64_at(&b, 272), ansi_at(&b, 280)), (0, String::from("10.0.2.3")));
        assert_eq!((u32_at(&b, 320), u32_at(&b, 584), u32_at(&b, 588), u32_at(&b, 592)), (1, 0, 0, 1));
        // Two servers: the second one follows the structure, linked.
        let mut two = eth();
        two.dns.push([1, 1, 1, 1]);
        let mut again = eth();
        again.index = 3;
        let b = network_params("poly", &[two, again], 0x5000);
        assert_eq!(b.len(), FIXED_INFO_SIZE + ADDR_STRING_SIZE);
        assert_eq!(u64_at(&b, 272), 0x5000 + FIXED_INFO_SIZE as u64);
        assert_eq!(ansi_at(&b, FIXED_INFO_SIZE + 8), "1.1.1.1");
        assert_eq!(u64_at(&b, FIXED_INFO_SIZE), 0);
        // A short buffer (or none) says how much is needed.
        assert_eq!(network_params_call("poly", &ifs, 0, 0), Err((ERROR_BUFFER_OVERFLOW, 600)));
        assert_eq!(network_params_call("poly", &ifs, 0x5000, 599), Err((ERROR_BUFFER_OVERFLOW, 600)));
        assert!(network_params_call("poly", &ifs, 0x5000, 600).is_ok());
        // No adapter: the host name and no server.
        let b = network_params("poly", &[IfInfo::loopback()], 0);
        assert_eq!(ansi_at(&b, 280), "");
    }

    #[test]
    fn adapter_info_lists_the_ethernet_adapter_only() {
        let ifs = [IfInfo::loopback(), eth()];
        let b = adapter_info(&ifs, 0x4000).unwrap();
        assert_eq!(b.len(), ADAPTER_INFO_SIZE);
        assert_eq!(u64_at(&b, 0), 0);
        assert_eq!(u32_at(&b, 8), 2);
        assert_eq!(ansi_at(&b, 12), "{504F4C59-0002-4000-8000-525400123456}");
        assert_eq!(ansi_at(&b, 272), "Poly VirtIO Ethernet Adapter");
        assert_eq!(u32_at(&b, 404), 6);
        assert_eq!(&b[408..414], &eth().mac);
        assert_eq!(u32_at(&b, 416), 2);
        assert_eq!(u32_at(&b, 420), 6);
        assert_eq!(ansi_at(&b, 440 + 8), "10.0.2.15");
        assert_eq!(ansi_at(&b, 440 + 24), "255.255.255.0");
        assert_eq!(ansi_at(&b, 488 + 8), "10.0.2.2");
    }

    #[test]
    fn adapter_info_chains_two_and_checks_size() {
        let mut second = eth();
        second.index = 3;
        let ifs = [eth(), second];
        let b = adapter_info(&ifs, 0x4000).unwrap();
        assert_eq!(b.len(), 2 * ADAPTER_INFO_SIZE);
        assert_eq!(u64_at(&b, 0), 0x4000 + ADAPTER_INFO_SIZE as u64);
        assert_eq!(adapter_info_call(&ifs, 0x4000, 100), Err((ERROR_BUFFER_OVERFLOW, 1408)));
        assert_eq!(adapter_info_call(&[IfInfo::loopback()], 0, 0), Err((ERROR_NO_DATA, 0)));
        assert!(adapter_info_call(&ifs, 0x4000, 1408).is_ok());
    }

    #[test]
    fn interface_info_names_the_device() {
        let b = interface_info(&[IfInfo::loopback(), eth()]);
        assert_eq!(b.len(), 4 + INDEX_MAP_SIZE);
        assert_eq!(u32_at(&b, 0), 1);
        assert_eq!(u32_at(&b, 4), 2);
        assert_eq!(wide_at(&b, 8), "\\DEVICE\\TCPIP_{504F4C59-0002-4000-8000-525400123456}");
        assert_eq!(interface_info_call(&[eth()], 4), Err((crate::ERROR_INSUFFICIENT_BUFFER, 264)));
        assert!(interface_info_call(&[eth()], 264).is_ok());
    }

    #[test]
    fn the_best_interface_is_the_longest_matching_prefix_or_the_gateway() {
        let ifs = [IfInfo::loopback(), eth()];
        assert_eq!(best_interface_v4(&ifs, [127, 0, 0, 1]), Some(1));
        assert_eq!(best_interface_v4(&ifs, [10, 0, 2, 3]), Some(2));
        // Off-link: the default gateway's interface.
        assert_eq!(best_interface_v4(&ifs, [93, 184, 216, 34]), Some(2));
        assert_eq!(best_interface_v4(&[IfInfo::loopback()], [93, 184, 216, 34]), None);
        let mut down = eth();
        down.up = false;
        assert_eq!(best_interface_v4(&[IfInfo::loopback(), down], [10, 0, 2, 3]), None);
        let mut lo6 = [0u8; 16];
        lo6[15] = 1;
        assert_eq!(best_interface_v6(&ifs, lo6), Some(1));
        let mut ll = [0u8; 16];
        ll[0] = 0xfe;
        ll[1] = 0x80;
        assert_eq!(best_interface_v6(&ifs, ll), Some(2));
        assert_eq!(best_interface_v6(&ifs, [0x20; 16]), None);
    }

    #[test]
    fn masks_and_names() {
        assert_eq!(mask(24), [255, 255, 255, 0]);
        assert_eq!(mask(8), [255, 0, 0, 0]);
        assert_eq!(mask(0), [0; 4]);
        assert_eq!(mask(32), [255; 4]);
        let ifs = [IfInfo::loopback(), eth()];
        assert_eq!(index_to_name(&ifs, 1).as_deref(), Some("loopback_0"));
        assert_eq!(index_to_name(&ifs, 2).as_deref(), Some("ethernet_32770"));
        assert_eq!(index_to_name(&ifs, 9), None);
        assert_eq!(name_to_index(&ifs, "ethernet_32770"), 2);
        assert_eq!(name_to_index(&ifs, "nothing"), 0);
    }

    #[test]
    fn x86_network_params_and_adapter_info_use_4_byte_pointers() {
        let ifs = [IfInfo::loopback(), eth()];
        let b = network_params_for("poly", &ifs, 0x5000, 4);
        assert_eq!(b.len(), FIXED_INFO_SIZE_32);
        assert_eq!(ansi_at(&b, 0), "poly");
        assert_eq!(u32_at(&b, 264), 0, "CurrentDnsServer");
        assert_eq!(u32_at(&b, 268), 0, "DnsServerList.Next");
        assert_eq!(ansi_at(&b, 272), "10.0.2.3");
        assert_eq!(u32_at(&b, 308), BROADCAST_NODETYPE);
        assert_eq!(u32_at(&b, 580), 1, "EnableDns");

        let ai = adapter_info_for(&ifs, 0x6000, 4).unwrap();
        assert_eq!(ai.len(), ADAPTER_INFO_SIZE_32);
        assert_eq!(u32_at(&ai, 0), 0, "Next");
        assert_eq!(u32_at(&ai, 4), 2, "ComboIndex");
        assert_eq!(ansi_at(&ai, 432), "10.0.2.15");
    }
}
