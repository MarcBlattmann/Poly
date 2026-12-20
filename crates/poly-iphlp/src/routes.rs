//! Routing tables and best-route queries (`ipmib.h`, `netioapi.h`):
//!
//! - `GetIpForwardTable` / `GetBestRoute`: `MIB_IPFORWARDTABLE` / `MIB_IPFORWARDROW` (56 bytes).
//! - `GetIpForwardTable2` / `GetBestRoute2`: `MIB_IPFORWARD_TABLE2` / `MIB_IPFORWARD_ROW2` (104 bytes, x64).
//!
//! Sources (clean room, `CLEAN_ROOM.md`): Microsoft Learn pages for each function and
//! structure; `ipmib.h`, `netioapi.h`, `ws2ipdef.h`, `nldef.h`.

use crate::{
    AF_INET, AF_INET6, AF_UNSPEC, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER, IfInfo, Kind, Out, oldapi,
};
use alloc::vec::Vec;

/// `ERROR_NOT_FOUND` (`winerror.h`).
pub const ERROR_NOT_FOUND: u32 = 1168;

/// `MIB_IPFORWARDROW` (`ipmib.h`): 14 `DWORD`s = 56 bytes.
pub const FORWARD_ROW_SIZE: usize = 56;
/// `MIB_IPFORWARDTABLE` header: `DWORD dwNumEntries`.
pub const FORWARD_TABLE_HEADER: usize = 4;

/// `MIB_IPROUTE_TYPE_DIRECT` / `MIB_IPROUTE_TYPE_INDIRECT` (`ipmib.h`).
const ROUTE_TYPE_DIRECT: u32 = 3;
const ROUTE_TYPE_INDIRECT: u32 = 4;
/// `MIB_IPPROTO_LOCAL` / `MIB_IPPROTO_NETMGMT` (`ipmib.h`).
const ROUTE_PROTO_LOCAL: u32 = 2;
const ROUTE_PROTO_NETMGMT: u32 = 3;

/// `MIB_IPFORWARD_ROW2` (`netioapi.h`, x64): 104 bytes.
///
/// Layout: `InterfaceLuid` (8) @ 0, `InterfaceIndex` (4) @ 8,
/// `DestinationPrefix` (`SOCKADDR_INET` 28 + `UINT8` PrefixLength + 3 pad = 32) @ 12,
/// `NextHop` (`SOCKADDR_INET`, 28) @ 44, `SitePrefixLength` (1 + 3 pad) @ 72,
/// `ValidLifetime` @ 76, `PreferredLifetime` @ 80, `Metric` @ 84, `Protocol` @ 88,
/// `Loopback` @ 92, `AutoconfigureAddress` @ 93, `Publish` @ 94, `Immortal` @ 95,
/// `Age` @ 96, `Origin` @ 100.
pub const FORWARD_ROW2_SIZE: usize = 104;
/// `MIB_IPFORWARD_TABLE2` header (x64): `ULONG NumEntries` + 4 pad.
pub const FORWARD_TABLE2_HEADER: usize = 8;

/// `NL_ROUTE_PROTOCOL`: `RouteProtocolLocal` / `RouteProtocolNetMgmt` (`nldef.h`).
const NL_PROTO_LOCAL: u32 = 2;
const NL_PROTO_NETMGMT: u32 = 3;
/// `NL_ROUTE_ORIGIN`: `NlroManual` (`nldef.h`).
const NL_ORIGIN_MANUAL: u32 = 0;
/// `INFINITE` lifetime (`winbase.h`).
const INFINITE: u32 = 0xFFFF_FFFF;

/// One derived route from Poly's interface list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteAddr {
    V4 { dest: [u8; 4], prefix_len: u8, next_hop: [u8; 4] },
    V6 { dest: [u8; 16], prefix_len: u8, next_hop: [u8; 16] },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route {
    pub luid: u64,
    pub index: u32,
    pub addr: RouteAddr,
    pub metric: u32,
    pub direct: bool,
    pub loopback: bool,
}

fn interface_metric(f: &IfInfo) -> u32 {
    match f.kind {
        Kind::Loopback => 75,
        Kind::Ethernet => 25,
    }
}

fn mask_v4(addr: [u8; 4], plen: u8) -> [u8; 4] {
    let m = u32::from_be_bytes(oldapi::mask(plen));
    (u32::from_be_bytes(addr) & m).to_be_bytes()
}

fn mask_v6(addr: [u8; 16], plen: u8) -> [u8; 16] {
    let mut out = [0u8; 16];
    let bits = usize::from(plen.min(128));
    for (i, b) in out.iter_mut().enumerate() {
        let start = i * 8;
        if start + 8 <= bits {
            *b = addr[i];
        } else if start < bits {
            let rem = bits - start;
            *b = addr[i] & (0xFFu8 << (8 - rem));
        }
    }
    out
}

/// Derive the IPv4 and/or IPv6 routes from `ifs` filtered by `family`.
pub fn collect(ifs: &[IfInfo], family: u32) -> Vec<Route> {
    let mut out = Vec::new();
    for f in ifs.iter().filter(|f| f.up) {
        let luid = f.luid();
        let metric = interface_metric(f);
        let loopback = f.kind == Kind::Loopback;
        if family != AF_INET6
            && let Some((ip, plen)) = f.ipv4
        {
            // On-link subnet route.
            out.push(Route {
                luid,
                index: f.index,
                addr: RouteAddr::V4 { dest: mask_v4(ip, plen), prefix_len: plen, next_hop: [0; 4] },
                metric,
                direct: true,
                loopback,
            });
            // Default gateway route.
            if let Some(gw) = f.gateway {
                out.push(Route {
                    luid,
                    index: f.index,
                    addr: RouteAddr::V4 { dest: [0; 4], prefix_len: 0, next_hop: gw },
                    metric,
                    direct: false,
                    loopback: false,
                });
            }
        }
        if family != AF_INET
            && let Some((ip, plen)) = f.ipv6
        {
            out.push(Route {
                luid,
                index: f.index,
                addr: RouteAddr::V6 { dest: mask_v6(ip, plen), prefix_len: plen, next_hop: [0; 16] },
                metric,
                direct: true,
                loopback,
            });
        }
    }
    out
}

fn write_forward_row(o: &mut Out, at: usize, r: &Route) {
    let RouteAddr::V4 { dest, prefix_len, next_hop } = r.addr else { return };
    o.put_bytes(at, &dest);
    o.put_bytes(at + 4, &oldapi::mask(prefix_len));
    o.put_u32(at + 8, 0); // dwForwardPolicy
    o.put_bytes(at + 12, &next_hop);
    o.put_u32(at + 16, r.index);
    o.put_u32(at + 20, if r.direct { ROUTE_TYPE_DIRECT } else { ROUTE_TYPE_INDIRECT });
    o.put_u32(at + 24, if r.direct { ROUTE_PROTO_LOCAL } else { ROUTE_PROTO_NETMGMT });
    o.put_u32(at + 28, 0); // dwForwardAge
    o.put_u32(at + 32, 0); // dwForwardNextHopAS
    o.put_u32(at + 36, r.metric);
}

/// Encode `MIB_IPFORWARDTABLE` for `GetIpForwardTable`.
pub fn forward_table_v4(ifs: &[IfInfo]) -> Vec<u8> {
    let routes = collect(ifs, AF_INET);
    let mut o = Out::new(0);
    o.buf.resize(FORWARD_TABLE_HEADER + routes.len() * FORWARD_ROW_SIZE, 0);
    o.put_u32(0, routes.len() as u32);
    for (i, r) in routes.iter().enumerate() {
        write_forward_row(&mut o, FORWARD_TABLE_HEADER + i * FORWARD_ROW_SIZE, r);
    }
    o.buf
}

/// `GetIpForwardTable` call helper with size checking.
pub fn forward_table_v4_call(ifs: &[IfInfo], capacity: u32) -> Result<Vec<u8>, (u32, u32)> {
    let b = forward_table_v4(ifs);
    if (capacity as usize) < b.len() {
        return Err((ERROR_INSUFFICIENT_BUFFER, b.len() as u32));
    }
    Ok(b)
}

fn write_sockaddr_inet_v4(o: &mut Out, at: usize, ip: [u8; 4]) {
    o.put_u16(at, AF_INET as u16);
    o.put_bytes(at + 4, &ip);
}

fn write_sockaddr_inet_v6(o: &mut Out, at: usize, ip: [u8; 16], scope: u32) {
    o.put_u16(at, AF_INET6 as u16);
    o.put_bytes(at + 8, &ip);
    o.put_u32(at + 24, scope);
}

fn write_forward_row2(o: &mut Out, at: usize, r: &Route) {
    o.put_u64(at, r.luid);
    o.put_u32(at + 8, r.index);
    match r.addr {
        RouteAddr::V4 { dest, prefix_len, next_hop } => {
            write_sockaddr_inet_v4(o, at + 12, dest);
            o.put_u8(at + 40, prefix_len);
            write_sockaddr_inet_v4(o, at + 44, next_hop);
        }
        RouteAddr::V6 { dest, prefix_len, next_hop } => {
            let scope = if r.loopback { 0 } else { r.index };
            write_sockaddr_inet_v6(o, at + 12, dest, scope);
            o.put_u8(at + 40, prefix_len);
            write_sockaddr_inet_v6(o, at + 44, next_hop, scope);
        }
    }
    o.put_u32(at + 76, INFINITE);
    o.put_u32(at + 80, INFINITE);
    o.put_u32(at + 84, r.metric);
    o.put_u32(at + 88, if r.direct { NL_PROTO_LOCAL } else { NL_PROTO_NETMGMT });
    o.put_u8(at + 92, u8::from(r.loopback));
    o.put_u8(at + 95, 1); // Immortal
    o.put_u32(at + 100, NL_ORIGIN_MANUAL);
}

/// Encode `MIB_IPFORWARD_TABLE2` for `GetIpForwardTable2`.
pub fn forward_table2(ifs: &[IfInfo], family: u32) -> Result<Vec<u8>, u32> {
    if !matches!(family, AF_UNSPEC | AF_INET | AF_INET6) {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let routes = collect(ifs, family);
    let mut o = Out::new(0);
    o.buf.resize(FORWARD_TABLE2_HEADER + routes.len() * FORWARD_ROW2_SIZE, 0);
    o.put_u32(0, routes.len() as u32);
    for (i, r) in routes.iter().enumerate() {
        write_forward_row2(&mut o, FORWARD_TABLE2_HEADER + i * FORWARD_ROW2_SIZE, r);
    }
    Ok(o.buf)
}

/// Find the best IPv4 route (longest prefix match, preferring lower metric on ties).
pub fn best_route_v4(ifs: &[IfInfo], dest: [u8; 4]) -> Option<Route> {
    let d = u32::from_be_bytes(dest);
    collect(ifs, AF_INET)
        .into_iter()
        .filter(|r| {
            let RouteAddr::V4 { dest: rd, prefix_len, .. } = r.addr else { return false };
            let m = u32::from_be_bytes(oldapi::mask(prefix_len));
            u32::from_be_bytes(rd) & m == d & m
        })
        .max_by_key(|r| {
            let RouteAddr::V4 { prefix_len, .. } = r.addr else { return (0u8, 0u32) };
            (prefix_len, u32::MAX - r.metric)
        })
}

/// Find the best IPv6 route (longest prefix match, preferring lower metric on ties).
pub fn best_route_v6(ifs: &[IfInfo], dest: [u8; 16]) -> Option<Route> {
    collect(ifs, AF_INET6)
        .into_iter()
        .filter(|r| {
            let RouteAddr::V6 { dest: rd, prefix_len, .. } = r.addr else { return false };
            mask_v6(rd, prefix_len) == mask_v6(dest, prefix_len)
        })
        .max_by_key(|r| {
            let RouteAddr::V6 { prefix_len, .. } = r.addr else { return (0u8, 0u32) };
            (prefix_len, u32::MAX - r.metric)
        })
}

/// Encode a single `MIB_IPFORWARDROW` for `GetBestRoute`.
pub fn encode_best_route_v4(r: &Route) -> [u8; FORWARD_ROW_SIZE] {
    let mut o = Out::new(0);
    o.buf.resize(FORWARD_ROW_SIZE, 0);
    write_forward_row(&mut o, 0, r);
    o.buf.try_into().unwrap()
}

/// Encode a single `MIB_IPFORWARD_ROW2` for `GetBestRoute2`.
pub fn encode_best_route2(r: &Route) -> [u8; FORWARD_ROW2_SIZE] {
    let mut o = Out::new(0);
    o.buf.resize(FORWARD_ROW2_SIZE, 0);
    write_forward_row2(&mut o, 0, r);
    o.buf.try_into().unwrap()
}

/// Encode the best source `SOCKADDR_INET` for a chosen route.
pub fn best_source_addr(ifs: &[IfInfo], r: &Route) -> [u8; 28] {
    let mut o = Out::new(0);
    o.buf.resize(28, 0);
    if let Some(f) = ifs.iter().find(|f| f.index == r.index) {
        match r.addr {
            RouteAddr::V4 { .. } => {
                if let Some((ip, _)) = f.ipv4 {
                    write_sockaddr_inet_v4(&mut o, 0, ip);
                }
            }
            RouteAddr::V6 { .. } => {
                if let Some((ip, _)) = f.ipv6 {
                    let scope = if f.kind == Kind::Loopback { 0 } else { f.index };
                    write_sockaddr_inet_v6(&mut o, 0, ip, scope);
                }
            }
        }
    }
    o.buf.try_into().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    #[test]
    fn forward_table_v4_has_subnet_and_default_routes() {
        let ifs = [IfInfo::loopback(), eth()];
        let t = forward_table_v4(&ifs);
        // Loopback /8, Eth /24, Eth default 0.0.0.0/0.
        assert_eq!(u32_at(&t, 0), 3);
        assert_eq!(t.len(), FORWARD_TABLE_HEADER + 3 * FORWARD_ROW_SIZE);
        // Record 0: 127.0.0.0/8 direct on if 1.
        let r0 = FORWARD_TABLE_HEADER;
        assert_eq!(&t[r0..r0 + 4], &[127, 0, 0, 0]);
        assert_eq!(&t[r0 + 4..r0 + 8], &[255, 0, 0, 0]);
        assert_eq!(u32_at(&t, r0 + 16), 1);
        assert_eq!(u32_at(&t, r0 + 20), ROUTE_TYPE_DIRECT);
        // Record 1: 10.0.2.0/24 direct on if 2.
        let r1 = r0 + FORWARD_ROW_SIZE;
        assert_eq!(&t[r1..r1 + 4], &[10, 0, 2, 0]);
        assert_eq!(&t[r1 + 4..r1 + 8], &[255, 255, 255, 0]);
        assert_eq!(u32_at(&t, r1 + 16), 2);
        // Record 2: default route via 10.0.2.2 on if 2.
        let r2 = r1 + FORWARD_ROW_SIZE;
        assert_eq!(&t[r2..r2 + 4], &[0, 0, 0, 0]);
        assert_eq!(&t[r2 + 12..r2 + 16], &[10, 0, 2, 2]);
        assert_eq!(u32_at(&t, r2 + 20), ROUTE_TYPE_INDIRECT);
        // Short buffer reports required size.
        assert_eq!(forward_table_v4_call(&ifs, 4), Err((ERROR_INSUFFICIENT_BUFFER, t.len() as u32)));
        assert!(forward_table_v4_call(&ifs, t.len() as u32).is_ok());
    }

    #[test]
    fn forward_table2_includes_v4_and_v6_with_x64_layout() {
        let ifs = [IfInfo::loopback(), eth()];
        let t = forward_table2(&ifs, AF_UNSPEC).unwrap();
        // 3 v4 routes + 2 v6 routes (::1/128, fe80::/64).
        assert_eq!(u32_at(&t, 0), 5);
        assert_eq!(t.len(), FORWARD_TABLE2_HEADER + 5 * FORWARD_ROW2_SIZE);
        // Record 1 is loopback ::1/128.
        let r1 = FORWARD_TABLE2_HEADER + FORWARD_ROW2_SIZE;
        assert_eq!(u64_at(&t, r1), IfInfo::loopback().luid());
        assert_eq!(u32_at(&t, r1 + 8), 1);
        assert_eq!(u16_at(&t, r1 + 12), AF_INET6 as u16);
        assert_eq!(t[r1 + 12 + 23], 1);
        assert_eq!(t[r1 + 40], 128);
        assert_eq!(t[r1 + 92], 1); // Loopback
        // Invalid family rejected.
        assert_eq!(forward_table2(&ifs, 99), Err(ERROR_INVALID_PARAMETER));
    }

    #[test]
    fn best_route_selects_longest_prefix_or_gateway() {
        let ifs = [IfInfo::loopback(), eth()];
        let lo = best_route_v4(&ifs, [127, 0, 0, 5]).unwrap();
        assert_eq!(lo.index, 1);
        assert!(lo.direct);
        let row = encode_best_route_v4(&lo);
        assert_eq!(&row[0..4], &[127, 0, 0, 0]);
        assert_eq!(u32_at(&row, 16), 1);

        let lan = best_route_v4(&ifs, [10, 0, 2, 99]).unwrap();
        assert_eq!(lan.index, 2);
        assert!(lan.direct);

        let wan = best_route_v4(&ifs, [1, 1, 1, 1]).unwrap();
        assert_eq!(wan.index, 2);
        assert!(!wan.direct);
        assert_eq!(wan.addr, RouteAddr::V4 { dest: [0; 4], prefix_len: 0, next_hop: [10, 0, 2, 2] });
        let src = best_source_addr(&ifs, &wan);
        assert_eq!(u16_at(&src, 0), AF_INET as u16);
        assert_eq!(&src[4..8], &[10, 0, 2, 15]);

        let mut lo6 = [0u8; 16];
        lo6[15] = 1;
        let r6 = best_route_v6(&ifs, lo6).unwrap();
        assert_eq!(r6.index, 1);
        let row2 = encode_best_route2(&r6);
        assert_eq!(u64_at(&row2, 0), IfInfo::loopback().luid());
        assert_eq!(row2[40], 128);

        let mut ll = [0u8; 16];
        ll[0] = 0xfe;
        ll[1] = 0x80;
        ll[15] = 0x42;
        assert_eq!(best_route_v6(&ifs, ll).unwrap().index, 2);
        assert_eq!(best_route_v6(&ifs, [0x20; 16]), None);
        assert_eq!(best_route_v4(&[IfInfo::loopback()], [1, 1, 1, 1]), None);
    }
}
