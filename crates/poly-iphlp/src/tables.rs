//! TCP and UDP connection table layouts (`tcpmib.h`, `udpmib.h`, `iprtrmib.h`):
//!
//! - `GetTcpTable2`: `MIB_TCPTABLE2` / `MIB_TCPROW2` (28 bytes)
//! - `GetExtendedTcpTable`: `MIB_TCPTABLE_OWNER_PID` (24-byte row) / `MIB_TCP6TABLE_OWNER_PID` (56-byte row)
//! - `GetUdpTable`: `MIB_UDPTABLE` / `MIB_UDPROW` (8 bytes)
//! - `GetExtendedUdpTable`: `MIB_UDPTABLE_OWNER_PID` (12-byte row) / `MIB_UDP6TABLE_OWNER_PID` (28-byte row)
//!
//! Sources (clean room, `CLEAN_ROOM.md`): Microsoft Learn pages for each API and
//! structure; `tcpmib.h`, `udpmib.h`, `iprtrmib.h`.

use crate::{AF_INET, AF_INET6, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER, Out};
use alloc::vec::Vec;

pub const TCP_ROW2_SIZE: usize = 28;
pub const TCP_ROW_OWNER_PID_SIZE: usize = 24;
pub const TCP6_ROW_OWNER_PID_SIZE: usize = 56;
pub const UDP_ROW_SIZE: usize = 8;
pub const UDP_ROW_OWNER_PID_SIZE: usize = 12;
pub const UDP6_ROW_OWNER_PID_SIZE: usize = 28;
pub const TABLE_HEADER_SIZE: usize = 4;

/// `TCP_TABLE_CLASS` (`iprtrmib.h`).
pub const TCP_TABLE_BASIC_LISTENER: u32 = 0;
pub const TCP_TABLE_BASIC_CONNECTIONS: u32 = 1;
pub const TCP_TABLE_BASIC_ALL: u32 = 2;
pub const TCP_TABLE_OWNER_PID_LISTENER: u32 = 3;
pub const TCP_TABLE_OWNER_PID_CONNECTIONS: u32 = 4;
pub const TCP_TABLE_OWNER_PID_ALL: u32 = 5;
pub const TCP_TABLE_OWNER_MODULE_LISTENER: u32 = 6;
pub const TCP_TABLE_OWNER_MODULE_CONNECTIONS: u32 = 7;
pub const TCP_TABLE_OWNER_MODULE_ALL: u32 = 8;

/// `UDP_TABLE_CLASS` (`iprtrmib.h`).
pub const UDP_TABLE_BASIC: u32 = 0;
pub const UDP_TABLE_OWNER_PID: u32 = 1;
pub const UDP_TABLE_OWNER_MODULE: u32 = 2;

/// One IPv4 TCP row for `MIB_TCPTABLE2` / `MIB_TCPTABLE_OWNER_PID`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TcpRow4 {
    pub state: u32,
    pub local_addr: [u8; 4],
    pub local_port: u16,
    pub remote_addr: [u8; 4],
    pub remote_port: u16,
    pub owning_pid: u32,
    pub offload_state: u32,
}

/// One IPv4 UDP row for `MIB_UDPTABLE` / `MIB_UDPTABLE_OWNER_PID`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UdpRow4 {
    pub local_addr: [u8; 4],
    pub local_port: u16,
    pub owning_pid: u32,
}

/// Encode `MIB_TCPTABLE2` (`GetTcpTable2`).
pub fn tcp_table2(rows: &[TcpRow4]) -> Vec<u8> {
    let mut o = Out::new(0);
    o.buf.resize(TABLE_HEADER_SIZE + rows.len() * TCP_ROW2_SIZE, 0);
    o.put_u32(0, rows.len() as u32);
    for (i, r) in rows.iter().enumerate() {
        let at = TABLE_HEADER_SIZE + i * TCP_ROW2_SIZE;
        o.put_u32(at, r.state);
        o.put_bytes(at + 4, &r.local_addr);
        o.put_u32(at + 8, u32::from(r.local_port.to_be()));
        o.put_bytes(at + 12, &r.remote_addr);
        o.put_u32(at + 16, u32::from(r.remote_port.to_be()));
        o.put_u32(at + 20, r.owning_pid);
        o.put_u32(at + 24, r.offload_state);
    }
    o.buf
}

/// `GetTcpTable2` call helper with size checking.
pub fn tcp_table2_call(rows: &[TcpRow4], capacity: u32) -> Result<Vec<u8>, (u32, u32)> {
    let b = tcp_table2(rows);
    if (capacity as usize) < b.len() {
        return Err((ERROR_INSUFFICIENT_BUFFER, b.len() as u32));
    }
    Ok(b)
}

/// Encode `MIB_UDPTABLE` (`GetUdpTable`).
pub fn udp_table(rows: &[UdpRow4]) -> Vec<u8> {
    let mut o = Out::new(0);
    o.buf.resize(TABLE_HEADER_SIZE + rows.len() * UDP_ROW_SIZE, 0);
    o.put_u32(0, rows.len() as u32);
    for (i, r) in rows.iter().enumerate() {
        let at = TABLE_HEADER_SIZE + i * UDP_ROW_SIZE;
        o.put_bytes(at, &r.local_addr);
        o.put_u32(at + 4, u32::from(r.local_port.to_be()));
    }
    o.buf
}

/// `GetUdpTable` call helper with size checking.
pub fn udp_table_call(rows: &[UdpRow4], capacity: u32) -> Result<Vec<u8>, (u32, u32)> {
    let b = udp_table(rows);
    if (capacity as usize) < b.len() {
        return Err((ERROR_INSUFFICIENT_BUFFER, b.len() as u32));
    }
    Ok(b)
}

/// Validate `GetExtendedTcpTable(ulAf, TableClass)` and return an empty table
/// (or `ERROR_INSUFFICIENT_BUFFER` with the header size of 4 bytes).
pub fn extended_tcp_table_empty(family: u32, table_class: u32, capacity: u32) -> Result<Vec<u8>, (u32, u32)> {
    if !matches!(family, AF_INET | AF_INET6) || table_class > TCP_TABLE_OWNER_MODULE_ALL {
        return Err((ERROR_INVALID_PARAMETER, 0));
    }
    if (capacity as usize) < TABLE_HEADER_SIZE {
        return Err((ERROR_INSUFFICIENT_BUFFER, TABLE_HEADER_SIZE as u32));
    }
    Ok(alloc::vec![0u8; TABLE_HEADER_SIZE])
}

/// Validate `GetExtendedUdpTable(ulAf, TableClass)` and return an empty table
/// (or `ERROR_INSUFFICIENT_BUFFER` with the header size of 4 bytes).
pub fn extended_udp_table_empty(family: u32, table_class: u32, capacity: u32) -> Result<Vec<u8>, (u32, u32)> {
    if !matches!(family, AF_INET | AF_INET6) || table_class > UDP_TABLE_OWNER_MODULE {
        return Err((ERROR_INVALID_PARAMETER, 0));
    }
    if (capacity as usize) < TABLE_HEADER_SIZE {
        return Err((ERROR_INSUFFICIENT_BUFFER, TABLE_HEADER_SIZE as u32));
    }
    Ok(alloc::vec![0u8; TABLE_HEADER_SIZE])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    #[test]
    fn tcp_and_udp_table_layouts_and_validation() {
        let tcp = [TcpRow4 {
            state: 2, // MIB_TCP_STATE_LISTEN
            local_addr: [127, 0, 0, 1],
            local_port: 8080,
            remote_addr: [0; 4],
            remote_port: 0,
            owning_pid: 42,
            offload_state: 0,
        }];
        let b = tcp_table2(&tcp);
        assert_eq!(b.len(), TABLE_HEADER_SIZE + TCP_ROW2_SIZE);
        assert_eq!(u32_at(&b, 0), 1);
        assert_eq!(u32_at(&b, 4), 2);
        assert_eq!(&b[8..12], &[127, 0, 0, 1]);
        assert_eq!(u32_at(&b, 12), u32::from(8080u16.to_be()));
        assert_eq!(u32_at(&b, 24), 42);
        assert_eq!(tcp_table2_call(&tcp, 4), Err((ERROR_INSUFFICIENT_BUFFER, 32)));
        assert!(tcp_table2_call(&tcp, 32).is_ok());

        let udp = [UdpRow4 { local_addr: [0; 4], local_port: 53, owning_pid: 9 }];
        let ub = udp_table(&udp);
        assert_eq!(ub.len(), TABLE_HEADER_SIZE + UDP_ROW_SIZE);
        assert_eq!(u32_at(&ub, 0), 1);
        assert_eq!(u32_at(&ub, 8), u32::from(53u16.to_be()));
        assert_eq!(udp_table_call(&udp, 0), Err((ERROR_INSUFFICIENT_BUFFER, 12)));

        assert_eq!(extended_tcp_table_empty(AF_INET, TCP_TABLE_OWNER_PID_ALL, 0), Err((ERROR_INSUFFICIENT_BUFFER, 4)));
        assert_eq!(extended_tcp_table_empty(AF_INET6, TCP_TABLE_OWNER_PID_LISTENER, 4), Ok(alloc::vec![0; 4]));
        assert_eq!(extended_tcp_table_empty(99, TCP_TABLE_BASIC_ALL, 16), Err((ERROR_INVALID_PARAMETER, 0)));
        assert_eq!(extended_tcp_table_empty(AF_INET, 99, 16), Err((ERROR_INVALID_PARAMETER, 0)));

        assert_eq!(extended_udp_table_empty(AF_INET, UDP_TABLE_OWNER_PID, 2), Err((ERROR_INSUFFICIENT_BUFFER, 4)));
        assert_eq!(extended_udp_table_empty(AF_INET6, UDP_TABLE_BASIC, 4), Ok(alloc::vec![0; 4]));
        assert_eq!(extended_udp_table_empty(99, UDP_TABLE_BASIC, 16), Err((ERROR_INVALID_PARAMETER, 0)));
        assert_eq!(extended_udp_table_empty(AF_INET, 9, 16), Err((ERROR_INVALID_PARAMETER, 0)));
    }
}
