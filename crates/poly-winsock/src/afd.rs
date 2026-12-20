//! Poly's own protocol between `ws2_32` and `\Device\Afd` (ADR 0095).
//!
//! A socket is a file object on `\Device\Afd\Endpoint` (opened with
//! `NtCreateFile`, closed with `NtClose`); everything else is
//! `NtDeviceIoControlFile` with the codes below. Windows' own driver
//! interface behind Winsock is not documented, so these codes, names and
//! buffers are Poly's, chosen like the console's (ADR 0080):
//! `CTL_CODE(FILE_DEVICE_NETWORK, function, METHOD_NEITHER,
//! FILE_ANY_ACCESS)` with functions from 0x800, the range Learn ("Defining
//! I/O Control Codes") leaves to vendors. Buffers are little-endian with
//! fixed offsets; socket addresses inside them are the program's own
//! `SOCKADDR_IN` / `SOCKADDR_IN6` bytes ([`crate::addr`]); data buffers are
//! passed by address and length and read or written in the caller's
//! memory directly (no copy through the ioctl buffers). Results: the
//! `IO_STATUS_BLOCK`'s status, and its `Information` as the request says.
//!
//! | Code | Input | Output | `Information` |
//! |---|---|---|---|
//! | [`SOCKET`] | [`SocketReq`] | | |
//! | [`BIND`], [`CONNECT`] | a socket address | | |
//! | [`LISTEN`] | backlog (u32) | | |
//! | [`ACCEPT`] | the new endpoint's handle (u64) | the peer's address | its length |
//! | [`SEND`] | [`SendReq`] | | bytes sent |
//! | [`RECV`] | [`RecvReq`] | [`RecvReply`] | bytes received |
//! | [`SHUTDOWN`] | `SD_*` (u32) | | |
//! | [`NAME`] | 0 local, 1 peer (u32) | the address | its length |
//! | [`SET_OPTION`] | level, name (i32 each), value | | |
//! | [`GET_OPTION`] | level, name | the value | its length |
//! | [`SET_NONBLOCKING`] | 0 or 1 (u32) | | |
//! | [`READABLE`] | | bytes readable (u32) | 4 |
//! | [`POLL`] | [`PollReq`] and its entries | `revents` per entry (u32) | entries ready |
//! | [`NET_INFO`] | | [`NetInfo`] | its size |
//! | [`INFO`] | | [`Info`] | its size |
//!
//! [`SEND`] and [`RECV`] with [`FLAG_OVERLAPPED`] never wait in the call:
//! what cannot finish at once is pending (`STATUS_PENDING`) and completes
//! later through the event, the status block and the APC, like any
//! asynchronous request (ADR 0067). Without it a call waits as the
//! socket's mode says (non-blocking: `STATUS_CANT_WAIT`, else until done
//! or the socket's `SO_RCVTIMEO` / `SO_SNDTIMEO`).

use crate::addr::MAX_SIZE;

/// The device and the name `ws2_32` opens a new endpoint by.
pub const DEVICE: &str = "\\Device\\Afd";
pub const ENDPOINT: &str = "\\Device\\Afd\\Endpoint";

/// `FILE_DEVICE_NETWORK` (`winioctl.h`).
pub const FILE_DEVICE_NETWORK: u32 = 0x12;
/// `METHOD_NEITHER` (`winioctl.h`).
pub const METHOD_NEITHER: u32 = 3;

pub const fn code(function: u32) -> u32 {
    (FILE_DEVICE_NETWORK << 16) | (function << 2) | METHOD_NEITHER
}

pub const SOCKET: u32 = code(0x800);
pub const BIND: u32 = code(0x801);
pub const LISTEN: u32 = code(0x802);
pub const ACCEPT: u32 = code(0x803);
pub const CONNECT: u32 = code(0x804);
pub const SEND: u32 = code(0x805);
pub const RECV: u32 = code(0x806);
pub const SHUTDOWN: u32 = code(0x807);
pub const NAME: u32 = code(0x808);
pub const SET_OPTION: u32 = code(0x809);
pub const GET_OPTION: u32 = code(0x80A);
pub const SET_NONBLOCKING: u32 = code(0x80B);
pub const READABLE: u32 = code(0x80C);
pub const POLL: u32 = code(0x80D);
pub const NET_INFO: u32 = code(0x80E);
pub const INFO: u32 = code(0x80F);
/// The network interfaces and their addresses, for `iphlpapi.dll`
/// (`poly_iphlp::wire`; ADR 0155). Takes nothing; the output is the list.
pub const IF_LIST: u32 = code(0x810);
/// `AcceptEx` (`mswsock.dll`, ADR 0195): wait for a connection on the listener (the request's own
/// endpoint) and, with a receive length, for its first data; the connection goes into the endpoint
/// the request names. Always overlapped: it pends, its completion writes the data and the two
/// addresses into the buffer. Input: [`AcceptExReq`].
pub const ACCEPT_EX: u32 = code(0x811);
/// `ConnectEx` (`mswsock.dll`, ADR 0195): an overlapped connect, then the data to send. Input:
/// [`ConnectExReq`].
pub const CONNECT_EX: u32 = code(0x812);

/// Pend instead of waiting ([`SEND`], [`RECV`]).
pub const FLAG_OVERLAPPED: u32 = 0x1;
/// `MSG_PEEK`.
pub const FLAG_PEEK: u32 = 0x2;
/// `MSG_WAITALL`.
pub const FLAG_WAITALL: u32 = 0x4;

/// [`RecvReply::msg_flags`]: the datagram was longer than the buffer
/// (`MSG_TRUNC`; the request's status is `STATUS_BUFFER_OVERFLOW`).
pub const MSG_TRUNCATED: u32 = 0x0100;

/// [`POLL`]'s events are `WSAPoll`'s bits (`POLLRDNORM`, `POLLWRNORM`,
/// `POLLERR`, `POLLHUP`, `POLLNVAL`, as u32).
pub const POLL_ENTRY_SIZE: usize = 16;
pub const POLL_HEADER_SIZE: usize = 16;
/// The most entries one [`POLL`] takes.
pub const POLL_MAX: usize = 4096;

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    b.get(at..at + 8).map(|x| {
        let mut a = [0u8; 8];
        a.copy_from_slice(x);
        u64::from_le_bytes(a)
    })
}

/// A 4-byte little-endian value in an ioctl buffer.
pub fn read_u32(b: &[u8], at: usize) -> Option<u32> {
    u32_at(b, at)
}

/// An 8-byte little-endian value in an ioctl buffer.
pub fn read_u64(b: &[u8], at: usize) -> Option<u64> {
    u64_at(b, at)
}

/// [`SOCKET`]: the arguments of `socket` / `WSASocket`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SocketReq {
    pub family: i32,
    pub ty: i32,
    pub protocol: i32,
}

impl SocketReq {
    pub const SIZE: usize = 12;

    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut b = [0u8; Self::SIZE];
        b[0..4].copy_from_slice(&self.family.to_le_bytes());
        b[4..8].copy_from_slice(&self.ty.to_le_bytes());
        b[8..12].copy_from_slice(&self.protocol.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8]) -> Option<SocketReq> {
        Some(SocketReq { family: u32_at(b, 0)? as i32, ty: u32_at(b, 4)? as i32, protocol: u32_at(b, 8)? as i32 })
    }
}

/// [`SEND`]: flags, the destination (`addr_len` 0: none), the data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SendReq {
    pub flags: u32,
    pub addr_len: u32,
    pub buf: u64,
    pub len: u64,
    pub addr: [u8; MAX_SIZE],
}

impl SendReq {
    pub const SIZE: usize = 24 + MAX_SIZE;

    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut b = [0u8; Self::SIZE];
        b[0..4].copy_from_slice(&self.flags.to_le_bytes());
        b[4..8].copy_from_slice(&self.addr_len.to_le_bytes());
        b[8..16].copy_from_slice(&self.buf.to_le_bytes());
        b[16..24].copy_from_slice(&self.len.to_le_bytes());
        b[24..].copy_from_slice(&self.addr);
        b
    }

    pub fn decode(b: &[u8]) -> Option<SendReq> {
        let mut addr = [0u8; MAX_SIZE];
        addr.copy_from_slice(b.get(24..24 + MAX_SIZE)?);
        Some(SendReq { flags: u32_at(b, 0)?, addr_len: u32_at(b, 4)?, buf: u64_at(b, 8)?, len: u64_at(b, 16)?, addr })
    }

    /// The destination's bytes, if any.
    pub fn to(&self) -> Option<&[u8]> {
        (self.addr_len != 0).then(|| &self.addr[..(self.addr_len as usize).min(MAX_SIZE)])
    }
}

/// [`ACCEPT_EX`]: the endpoint that takes the connection, the buffer (data first, then the local
/// and the remote address, each in the length given) and its three lengths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcceptExReq {
    pub accept: u64,
    pub buf: u64,
    pub recv_len: u32,
    pub local_len: u32,
    pub remote_len: u32,
}

impl AcceptExReq {
    pub const SIZE: usize = 28;

    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut b = [0u8; Self::SIZE];
        b[0..8].copy_from_slice(&self.accept.to_le_bytes());
        b[8..16].copy_from_slice(&self.buf.to_le_bytes());
        b[16..20].copy_from_slice(&self.recv_len.to_le_bytes());
        b[20..24].copy_from_slice(&self.local_len.to_le_bytes());
        b[24..28].copy_from_slice(&self.remote_len.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8]) -> Option<AcceptExReq> {
        Some(AcceptExReq {
            accept: u64_at(b, 0)?,
            buf: u64_at(b, 8)?,
            recv_len: u32_at(b, 16)?,
            local_len: u32_at(b, 20)?,
            remote_len: u32_at(b, 24)?,
        })
    }
}

/// [`CONNECT_EX`]: the data to send once connected (address and length) and the destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectExReq {
    pub buf: u64,
    pub len: u32,
    pub addr_len: u32,
    pub addr: [u8; MAX_SIZE],
}

impl ConnectExReq {
    pub const SIZE: usize = 16 + MAX_SIZE;

    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut b = [0u8; Self::SIZE];
        b[0..8].copy_from_slice(&self.buf.to_le_bytes());
        b[8..12].copy_from_slice(&self.len.to_le_bytes());
        b[12..16].copy_from_slice(&self.addr_len.to_le_bytes());
        b[16..].copy_from_slice(&self.addr);
        b
    }

    pub fn decode(b: &[u8]) -> Option<ConnectExReq> {
        let mut addr = [0u8; MAX_SIZE];
        addr.copy_from_slice(b.get(16..16 + MAX_SIZE)?);
        Some(ConnectExReq { buf: u64_at(b, 0)?, len: u32_at(b, 8)?, addr_len: u32_at(b, 12)?, addr })
    }

    /// The destination's bytes.
    pub fn to(&self) -> &[u8] {
        &self.addr[..(self.addr_len as usize).min(MAX_SIZE)]
    }
}

/// [`RECV`]: flags and where the data goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecvReq {
    pub flags: u32,
    pub buf: u64,
    pub len: u64,
}

impl RecvReq {
    pub const SIZE: usize = 24;

    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut b = [0u8; Self::SIZE];
        b[0..4].copy_from_slice(&self.flags.to_le_bytes());
        b[8..16].copy_from_slice(&self.buf.to_le_bytes());
        b[16..24].copy_from_slice(&self.len.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8]) -> Option<RecvReq> {
        Some(RecvReq { flags: u32_at(b, 0)?, buf: u64_at(b, 8)?, len: u64_at(b, 16)? })
    }
}

/// [`RECV`]'s output: the sender (datagrams; `from_len` 0 for a stream)
/// and [`MSG_TRUNCATED`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecvReply {
    pub from: [u8; MAX_SIZE],
    pub from_len: u32,
    pub msg_flags: u32,
}

impl RecvReply {
    pub const SIZE: usize = MAX_SIZE + 8;

    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut b = [0u8; Self::SIZE];
        b[..MAX_SIZE].copy_from_slice(&self.from);
        b[MAX_SIZE..MAX_SIZE + 4].copy_from_slice(&self.from_len.to_le_bytes());
        b[MAX_SIZE + 4..].copy_from_slice(&self.msg_flags.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8]) -> Option<RecvReply> {
        let mut from = [0u8; MAX_SIZE];
        from.copy_from_slice(b.get(..MAX_SIZE)?);
        Some(RecvReply { from, from_len: u32_at(b, MAX_SIZE)?, msg_flags: u32_at(b, MAX_SIZE + 4)? })
    }
}

/// [`POLL`]'s header: the timeout (milliseconds; negative waits for
/// ever) and the number of entries that follow, each a handle (u64) and
/// its events (u32, then 4 bytes of padding).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PollReq {
    pub timeout_ms: i64,
    pub count: u32,
}

impl PollReq {
    pub fn encode(&self, entries: &[(u64, u32)]) -> alloc::vec::Vec<u8> {
        let mut b = alloc::vec![0u8; POLL_HEADER_SIZE + entries.len() * POLL_ENTRY_SIZE];
        b[0..8].copy_from_slice(&self.timeout_ms.to_le_bytes());
        b[8..12].copy_from_slice(&self.count.to_le_bytes());
        for (i, (h, ev)) in entries.iter().enumerate() {
            let at = POLL_HEADER_SIZE + i * POLL_ENTRY_SIZE;
            b[at..at + 8].copy_from_slice(&h.to_le_bytes());
            b[at + 8..at + 12].copy_from_slice(&ev.to_le_bytes());
        }
        b
    }

    /// The header and its entries; `None` if the buffer is short or there
    /// are more than [`POLL_MAX`].
    pub fn decode(b: &[u8]) -> Option<(PollReq, alloc::vec::Vec<(u64, u32)>)> {
        let req = PollReq { timeout_ms: u64_at(b, 0)? as i64, count: u32_at(b, 8)? };
        if req.count as usize > POLL_MAX || b.len() < POLL_HEADER_SIZE + req.count as usize * POLL_ENTRY_SIZE {
            return None;
        }
        let mut v = alloc::vec::Vec::with_capacity(req.count as usize);
        for i in 0..req.count as usize {
            let at = POLL_HEADER_SIZE + i * POLL_ENTRY_SIZE;
            v.push((u64_at(b, at)?, u32_at(b, at + 8)?));
        }
        Some((req, v))
    }
}

/// [`NET_INFO`]: the DNS servers (IPv4, up to three) and the host name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetInfo {
    pub dns: [[u8; 4]; 3],
    pub dns_count: u32,
    pub host: [u8; 64],
    pub host_len: u32,
}

impl NetInfo {
    pub const SIZE: usize = 4 + 12 + 4 + 64;

    pub fn new(dns: &[[u8; 4]], host: &str) -> NetInfo {
        let mut n = NetInfo { dns: [[0; 4]; 3], dns_count: 0, host: [0; 64], host_len: 0 };
        for (i, d) in dns.iter().take(3).enumerate() {
            n.dns[i] = *d;
            n.dns_count += 1;
        }
        let h = host.as_bytes();
        let len = h.len().min(63);
        n.host[..len].copy_from_slice(&h[..len]);
        n.host_len = len as u32;
        n
    }

    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut b = [0u8; Self::SIZE];
        b[0..4].copy_from_slice(&self.dns_count.to_le_bytes());
        for (i, d) in self.dns.iter().enumerate() {
            b[4 + i * 4..8 + i * 4].copy_from_slice(d);
        }
        b[16..20].copy_from_slice(&self.host_len.to_le_bytes());
        b[20..].copy_from_slice(&self.host);
        b
    }

    pub fn decode(b: &[u8]) -> Option<NetInfo> {
        let mut n = NetInfo { dns: [[0; 4]; 3], dns_count: u32_at(b, 0)?.min(3), host: [0; 64], host_len: 0 };
        for i in 0..3 {
            n.dns[i].copy_from_slice(b.get(4 + i * 4..8 + i * 4)?);
        }
        n.host_len = u32_at(b, 16)?.min(63);
        n.host.copy_from_slice(b.get(20..84)?);
        Some(n)
    }

    pub fn servers(&self) -> &[[u8; 4]] {
        &self.dns[..self.dns_count as usize]
    }

    pub fn host_name(&self) -> &str {
        core::str::from_utf8(&self.host[..self.host_len as usize]).unwrap_or("poly")
    }
}

/// The largest buffer [`IF_LIST`] can return (8-byte header + up to 8 72-byte records;
/// matches `poly_iphlp::wire`).
pub const IF_LIST_MAX_BYTES: usize = 8 + 8 * 72;

/// Size of a Windows `INTERFACE_INFO` record (`ws2ipdef.h`):
/// `ULONG iiFlags` (4) + three `sockaddr_gen` (24 each) = 76 bytes.
pub const INTERFACE_INFO_SIZE: usize = 76;

/// One decoded interface from an [`IF_LIST`] reply (`poly_iphlp::wire` format).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IfRecord {
    pub index: u32,
    pub is_loopback: bool,
    pub up: bool,
    pub ipv4: Option<([u8; 4], u8)>,
    pub ipv6: Option<([u8; 16], u8)>,
}

/// Decode all interface records from an [`IF_LIST`] reply (`poly_iphlp::wire` format).
pub fn decode_if_list(b: &[u8]) -> alloc::vec::Vec<IfRecord> {
    const HEADER: usize = 8;
    const RECORD: usize = 72;
    const MAX_IF: usize = 8;
    const UP: u32 = 1;
    const HAS_V4: u32 = 2;
    const HAS_V6: u32 = 8;

    let Some(count) = u32_at(b, 0).map(|n| n as usize) else {
        return alloc::vec::Vec::new();
    };
    if count > MAX_IF || b.len() < HEADER + count * RECORD {
        return alloc::vec::Vec::new();
    }
    let mut out = alloc::vec::Vec::with_capacity(count);
    for i in 0..count {
        let r = &b[HEADER + i * RECORD..HEADER + (i + 1) * RECORD];
        let index = u32_at(r, 0).unwrap_or(0);
        let kind = u32_at(r, 4).unwrap_or(0);
        let flags = u32_at(r, 8).unwrap_or(0);
        let ipv4 = (flags & HAS_V4 != 0).then(|| ([r[32], r[33], r[34], r[35]], r[36]));
        let ipv6 = (flags & HAS_V6 != 0).then(|| {
            let mut a = [0u8; 16];
            a.copy_from_slice(&r[56..72]);
            (a, r[38])
        });
        out.push(IfRecord { index, is_loopback: kind == 0, up: flags & UP != 0, ipv4, ipv6 });
    }
    out
}

/// Encode IPv4 interfaces into `INTERFACE_INFO` entries for `SIO_GET_INTERFACE_LIST`.
pub fn encode_interface_list(records: &[IfRecord]) -> alloc::vec::Vec<u8> {
    use crate::consts::{AF_INET, IFF_BROADCAST, IFF_LOOPBACK, IFF_MULTICAST, IFF_UP};
    let mut out = alloc::vec::Vec::new();
    for r in records {
        let Some((ip, plen)) = r.ipv4 else { continue };
        let mut entry = [0u8; INTERFACE_INFO_SIZE];
        let mut flags = 0u32;
        if r.up {
            flags |= IFF_UP;
        }
        if r.is_loopback {
            flags |= IFF_LOOPBACK;
        } else {
            flags |= IFF_BROADCAST | IFF_MULTICAST;
        }
        entry[0..4].copy_from_slice(&flags.to_le_bytes());
        let mask_u32 = if plen == 0 { 0 } else { u32::MAX << (32 - u32::from(plen.min(32))) };
        let mask = mask_u32.to_be_bytes();
        let bcast = if r.is_loopback { [0u8; 4] } else { (u32::from_be_bytes(ip) | !mask_u32).to_be_bytes() };
        // iiAddress (offset 4), iiBroadcastAddress (offset 28), iiNetmask (offset 52).
        for (off, addr) in [(4usize, ip), (28, bcast), (52, mask)] {
            entry[off..off + 2].copy_from_slice(&(AF_INET as u16).to_le_bytes());
            entry[off + 4..off + 8].copy_from_slice(&addr);
        }
        out.extend_from_slice(&entry);
    }
    out
}

/// Decode the interface addresses from an [`IF_LIST`] reply (`poly_iphlp::wire` format):
/// returns `(is_loopback, ip)` for every up interface.
pub fn decode_if_addrs(b: &[u8]) -> alloc::vec::Vec<(bool, core::net::IpAddr)> {
    let mut out = alloc::vec::Vec::new();
    for r in decode_if_list(b) {
        if !r.up {
            continue;
        }
        if let Some((a, _)) = r.ipv6 {
            out.push((r.is_loopback, core::net::IpAddr::V6(core::net::Ipv6Addr::from(a))));
        }
        if let Some((a, _)) = r.ipv4 {
            out.push((r.is_loopback, core::net::IpAddr::V4(core::net::Ipv4Addr::from(a))));
        }
    }
    out
}

/// [`INFO`]: what the endpoint is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub family: i32,
    pub ty: i32,
    pub protocol: i32,
    pub listening: u32,
    pub nonblocking: u32,
}

impl Info {
    pub const SIZE: usize = 20;

    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut b = [0u8; Self::SIZE];
        b[0..4].copy_from_slice(&self.family.to_le_bytes());
        b[4..8].copy_from_slice(&self.ty.to_le_bytes());
        b[8..12].copy_from_slice(&self.protocol.to_le_bytes());
        b[12..16].copy_from_slice(&self.listening.to_le_bytes());
        b[16..20].copy_from_slice(&self.nonblocking.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8]) -> Option<Info> {
        Some(Info {
            family: u32_at(b, 0)? as i32,
            ty: u32_at(b, 4)? as i32,
            protocol: u32_at(b, 8)? as i32,
            listening: u32_at(b, 12)?,
            nonblocking: u32_at(b, 16)?,
        })
    }
}

/// `socket`'s and `WSASocketW`'s checks (Learn: "socket", "WSASocketW"; observed on Windows, see
/// the spec sheet of `WSASocketW`): the family (`WSAEAFNOSUPPORT`; `AF_UNSPEC` needs a protocol that
/// says what to make, else `WSAEINVAL`; `AF_UNIX` makes a stream socket only), the type (type 0 takes
/// it from the protocol, stream when that is 0 as well; `SOCK_RAW` needs a privilege Poly has no use
/// for: `WSAEACCES`; any other type `WSAESOCKTNOSUPPORT`) and the protocol (one that does not belong
/// to the type: `WSAEPROTONOSUPPORT`). A zero protocol becomes the type's (TCP for streams, UDP for
/// datagrams); the request returned is what [`SOCKET`] takes. `AF_UNSPEC` and `AF_UNIX` sockets are
/// made as IPv4 ones.
pub fn check_socket(family: i32, ty: i32, protocol: i32) -> Result<SocketReq, u32> {
    use crate::consts::*;
    let family = match family {
        AF_INET | AF_INET6 => family,
        AF_UNSPEC if matches!(protocol, IPPROTO_TCP | IPPROTO_UDP) => AF_INET,
        AF_UNSPEC => return Err(WSAEINVAL),
        // `AF_UNIX`: a stream socket is made, a datagram one is not.
        1 if matches!(ty, SOCK_STREAM | 0) => AF_INET,
        _ => return Err(WSAEAFNOSUPPORT),
    };
    let ty = match (ty, protocol) {
        (0, IPPROTO_UDP) => SOCK_DGRAM,
        (0, 0 | IPPROTO_TCP) => SOCK_STREAM,
        (0, _) => return Err(WSAEPROTONOSUPPORT),
        _ => ty,
    };
    let protocol = match (ty, protocol) {
        (SOCK_STREAM, 0 | IPPROTO_TCP) => IPPROTO_TCP,
        (SOCK_DGRAM, 0 | IPPROTO_UDP) => IPPROTO_UDP,
        (SOCK_STREAM | SOCK_DGRAM, _) => return Err(WSAEPROTONOSUPPORT),
        (SOCK_RAW, _) => return Err(WSAEACCES),
        _ => return Err(WSAESOCKTNOSUPPORT),
    };
    Ok(SocketReq { family, ty, protocol })
}

/// Whether `(level, name)` is an option Poly knows (for some kind of socket). `getsockopt` of an
/// unknown option sets the length it returns to 0; one that is known but not the socket's own
/// (`SO_BROADCAST` on a stream) leaves it.
pub fn option_known(level: i32, name: i32) -> bool {
    use crate::consts::*;
    match level {
        SOL_SOCKET => matches!(
            name,
            SO_DEBUG
                | SO_ACCEPTCONN
                | SO_REUSEADDR
                | SO_KEEPALIVE
                | SO_DONTROUTE
                | SO_BROADCAST
                | SO_LINGER
                | SO_OOBINLINE
                | SO_DONTLINGER
                | SO_EXCLUSIVEADDRUSE
                | SO_SNDBUF
                | SO_RCVBUF
                | SO_SNDTIMEO
                | SO_RCVTIMEO
                | SO_ERROR
                | SO_TYPE
                | SO_CONDITIONAL_ACCEPT
                // `SO_MAX_MSG_SIZE`, `SO_PROTOCOL_INFOW`, `SO_RANDOMIZE_PORT`, `SO_CONNECT_TIME`
                // (`winsock2.h`, `ws2def.h`, `mswsock.h`).
                | 0x2003
                | 0x2005
                | 0x3005
                | 0x700C
        ),
        IPPROTO_TCP => matches!(name, TCP_NODELAY | TCP_KEEPALIVE | TCP_KEEPINTVL | TCP_KEEPCNT),
        IPPROTO_IP => matches!(name, IP_TTL | IP_TOS | 50),
        IPPROTO_IPV6 => matches!(name, IPV6_UNICAST_HOPS | IPV6_V6ONLY | 50),
        _ => false,
    }
}

/// [`SET_OPTION`]'s and [`GET_OPTION`]'s level and name, then the value.
pub fn option_header(level: i32, name: i32) -> [u8; 8] {
    let mut b = [0u8; 8];
    b[0..4].copy_from_slice(&level.to_le_bytes());
    b[4..8].copy_from_slice(&name.to_le_bytes());
    b
}

/// Set in the level of a [`GET_OPTION`] that the event helper makes on its own account: reading
/// `SO_ERROR` that way does not count as the program having read the failure of a connect.
pub const INTERNAL_LOOK: i32 = 0x4000_0000;

/// [`option_header`] for a look the helper makes ([`INTERNAL_LOOK`]).
pub fn internal_option_header(level: i32, name: i32) -> [u8; 8] {
    option_header(level | INTERNAL_LOOK, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        assert_eq!(SOCKET, 0x0012_2003);
        assert_eq!(INFO, 0x0012_203F);
        let all = [
            SOCKET,
            BIND,
            LISTEN,
            ACCEPT,
            CONNECT,
            SEND,
            RECV,
            SHUTDOWN,
            NAME,
            SET_OPTION,
            GET_OPTION,
            SET_NONBLOCKING,
            READABLE,
            POLL,
            NET_INFO,
            INFO,
        ];
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| b != a));
        }
    }

    #[test]
    fn round_trips() {
        let s = SocketReq { family: 23, ty: 2, protocol: 17 };
        assert_eq!(SocketReq::decode(&s.encode()), Some(s));
        let (addr, n) = crate::addr::encode(&"10.0.2.2:53".parse().unwrap());
        let send = SendReq { flags: FLAG_OVERLAPPED, addr_len: n as u32, buf: 0x1000, len: 99, addr };
        let d = SendReq::decode(&send.encode()).unwrap();
        assert_eq!(d, send);
        assert_eq!(d.to().map(|t| t.len()), Some(16));
        assert_eq!(SendReq { addr_len: 0, ..send }.to(), None);
        let r = RecvReq { flags: FLAG_PEEK | FLAG_WAITALL, buf: 0x2000, len: 7 };
        assert_eq!(RecvReq::decode(&r.encode()), Some(r));
        let rr = RecvReply { from: addr, from_len: 16, msg_flags: MSG_TRUNCATED };
        assert_eq!(RecvReply::decode(&rr.encode()), Some(rr));
        let entries = [(0x40u64, 0x100u32), (0x44, 0x10)];
        let p = PollReq { timeout_ms: -1, count: 2 }.encode(&entries);
        let (h, e) = PollReq::decode(&p).unwrap();
        assert_eq!(h, PollReq { timeout_ms: -1, count: 2 });
        assert_eq!(e, entries);
        assert_eq!(PollReq::decode(&p[..p.len() - 1]), None);
        let ni = NetInfo::new(&[[10, 0, 2, 3]], "poly");
        let d = NetInfo::decode(&ni.encode()).unwrap();
        assert_eq!(d.servers(), &[[10, 0, 2, 3]]);
        assert_eq!(d.host_name(), "poly");
        let ax = AcceptExReq { accept: 0x44, buf: 0x5000, recv_len: 16, local_len: 32, remote_len: 32 };
        assert_eq!(AcceptExReq::decode(&ax.encode()), Some(ax));
        let cx = ConnectExReq { buf: 0x6000, len: 7, addr_len: n as u32, addr };
        let d = ConnectExReq::decode(&cx.encode()).unwrap();
        assert_eq!((d, d.to().len()), (cx, 16));
        let i = Info { family: 2, ty: 1, protocol: 6, listening: 1, nonblocking: 0 };
        assert_eq!(Info::decode(&i.encode()), Some(i));
        assert_eq!(read_u32(&option_header(0xffff, 4), 4), Some(4));
        assert_eq!(read_u32(&internal_option_header(0xffff, 4), 0), Some(0x4000_ffff));
    }

    #[test]
    fn if_list_addrs_decode() {
        let mut buf = alloc::vec![0u8; 8 + 2 * 72];
        buf[0..4].copy_from_slice(&2u32.to_le_bytes());
        // Record 0: loopback, up + v4 + v6.
        let r0 = &mut buf[8..80];
        r0[4..8].copy_from_slice(&0u32.to_le_bytes());
        r0[8..12].copy_from_slice(&(1u32 | 2 | 8).to_le_bytes());
        r0[32..36].copy_from_slice(&[127, 0, 0, 1]);
        r0[71] = 1;
        // Record 1: ethernet, up + v4.
        let r1 = &mut buf[80..152];
        r1[4..8].copy_from_slice(&1u32.to_le_bytes());
        r1[8..12].copy_from_slice(&(1u32 | 2).to_le_bytes());
        r1[32..36].copy_from_slice(&[10, 0, 2, 15]);
        let addrs = decode_if_addrs(&buf);
        assert_eq!(
            addrs,
            alloc::vec![
                (true, core::net::IpAddr::V6(core::net::Ipv6Addr::LOCALHOST)),
                (true, core::net::IpAddr::V4(core::net::Ipv4Addr::LOCALHOST)),
                (false, core::net::IpAddr::V4(core::net::Ipv4Addr::new(10, 0, 2, 15))),
            ]
        );
        assert!(decode_if_addrs(&buf[..10]).is_empty());
        // Full records and SIO_GET_INTERFACE_LIST encoding.
        buf[8 + 36] = 8;
        buf[80 + 36] = 24;
        let recs = decode_if_list(&buf);
        assert_eq!(recs.len(), 2);
        let il = encode_interface_list(&recs);
        assert_eq!(il.len(), 2 * INTERFACE_INFO_SIZE);
        // Loopback: IFF_UP | IFF_LOOPBACK, 127.0.0.1, mask 255.0.0.0.
        assert_eq!(read_u32(&il, 0), Some(0x5));
        assert_eq!(&il[8..12], &[127, 0, 0, 1]);
        assert_eq!(&il[56..60], &[255, 0, 0, 0]);
        // Ethernet: IFF_UP | IFF_BROADCAST | IFF_MULTICAST, 10.0.2.15, bcast 10.0.2.255, mask 255.255.255.0.
        let e = INTERFACE_INFO_SIZE;
        assert_eq!(read_u32(&il, e), Some(0x13));
        assert_eq!(&il[e + 8..e + 12], &[10, 0, 2, 15]);
        assert_eq!(&il[e + 32..e + 36], &[10, 0, 2, 255]);
        assert_eq!(&il[e + 56..e + 60], &[255, 255, 255, 0]);
    }

    #[test]
    fn socket_checks() {
        use crate::consts::*;
        assert_eq!(check_socket(AF_INET, SOCK_STREAM, 0), Ok(SocketReq { family: 2, ty: 1, protocol: 6 }));
        assert_eq!(check_socket(AF_INET6, SOCK_DGRAM, IPPROTO_UDP).map(|r| r.protocol), Ok(17));
        // AF_UNSPEC needs a protocol to say what to make.
        assert_eq!(check_socket(AF_UNSPEC, SOCK_STREAM, 0), Err(WSAEINVAL));
        assert_eq!(check_socket(0, 0, 0), Err(WSAEINVAL));
        assert_eq!(check_socket(AF_UNSPEC, SOCK_STREAM, IPPROTO_TCP), Ok(SocketReq { family: 2, ty: 1, protocol: 6 }));
        assert_eq!(check_socket(AF_UNSPEC, SOCK_DGRAM, IPPROTO_UDP).map(|r| r.family), Ok(2));
        // AF_UNIX: a stream socket is made, a datagram one is not.
        assert_eq!(check_socket(1, SOCK_STREAM, 0).map(|r| r.ty), Ok(1));
        assert_eq!(check_socket(1, SOCK_DGRAM, 0), Err(WSAEAFNOSUPPORT));
        assert_eq!(check_socket(99, SOCK_STREAM, 0), Err(WSAEAFNOSUPPORT));
        assert_eq!(check_socket(-1, SOCK_STREAM, 0), Err(WSAEAFNOSUPPORT));
        assert_eq!(check_socket(65535, SOCK_STREAM, 0), Err(WSAEAFNOSUPPORT));
        // Type 0 takes the type from the protocol.
        assert_eq!(check_socket(AF_INET, 0, 0).map(|r| r.ty), Ok(SOCK_STREAM));
        assert_eq!(check_socket(AF_INET, 0, IPPROTO_TCP).map(|r| r.ty), Ok(SOCK_STREAM));
        assert_eq!(check_socket(AF_INET, 0, IPPROTO_UDP).map(|r| (r.ty, r.protocol)), Ok((SOCK_DGRAM, 17)));
        assert_eq!(check_socket(AF_INET, SOCK_RAW, 255), Err(WSAEACCES));
        assert_eq!(check_socket(AF_INET, 4, 0), Err(WSAESOCKTNOSUPPORT));
        assert_eq!(check_socket(AF_INET, 5, 0), Err(WSAESOCKTNOSUPPORT));
        assert_eq!(check_socket(AF_INET, 99, 0), Err(WSAESOCKTNOSUPPORT));
        // A protocol that is not the type's, or none Poly has: WSAEPROTONOSUPPORT.
        assert_eq!(check_socket(AF_INET, SOCK_STREAM, IPPROTO_UDP), Err(WSAEPROTONOSUPPORT));
        assert_eq!(check_socket(AF_INET, SOCK_DGRAM, IPPROTO_TCP), Err(WSAEPROTONOSUPPORT));
        assert_eq!(check_socket(AF_INET6, SOCK_STREAM, IPPROTO_UDP), Err(WSAEPROTONOSUPPORT));
        assert_eq!(check_socket(AF_INET, SOCK_STREAM, 1), Err(WSAEPROTONOSUPPORT));
        assert_eq!(check_socket(AF_INET, SOCK_STREAM, 99), Err(WSAEPROTONOSUPPORT));
        assert_eq!(check_socket(AF_INET, SOCK_DGRAM, 99), Err(WSAEPROTONOSUPPORT));
    }
}
