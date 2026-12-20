//! Clean-room `libresolv.9.dylib` (`<resolv.h>`): DNS resolver initialization,
//! teardown, and configured nameserver enumeration.

use alloc::vec;
use alloc::vec::Vec;
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub const DNS_PORT: u16 = 53;
pub const AF_INET: u8 = 2;
pub const AF_INET6: u8 = 30; // Darwin AF_INET6

/// Darwin `union res_9_sockaddr_union` (padded to 128 bytes per `<resolv.h>`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ResSockaddrUnion {
    pub bytes: [u8; 128],
}

impl Default for ResSockaddrUnion {
    fn default() -> Self {
        Self { bytes: [0; 128] }
    }
}

impl core::fmt::Debug for ResSockaddrUnion {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ResSockaddrUnion").field("len", &self.bytes[0]).field("family", &self.bytes[1]).finish()
    }
}

impl ResSockaddrUnion {
    /// Encode a Darwin `struct sockaddr_in` (len=16, family=2, big-endian port, IPv4 octets).
    pub fn from_ipv4(addr: Ipv4Addr, port: u16) -> Self {
        let mut s = Self::default();
        s.bytes[0] = 16;
        s.bytes[1] = AF_INET;
        s.bytes[2..4].copy_from_slice(&port.to_be_bytes());
        s.bytes[4..8].copy_from_slice(&addr.octets());
        s
    }

    /// Encode a Darwin `struct sockaddr_in6` (len=28, family=30, big-endian port, flow=0, IPv6 bytes).
    pub fn from_ipv6(addr: Ipv6Addr, port: u16) -> Self {
        let mut s = Self::default();
        s.bytes[0] = 28;
        s.bytes[1] = AF_INET6;
        s.bytes[2..4].copy_from_slice(&port.to_be_bytes());
        s.bytes[8..24].copy_from_slice(&addr.octets());
        s
    }

    pub fn from_ip(ip: IpAddr, port: u16) -> Self {
        match ip {
            IpAddr::V4(v4) => Self::from_ipv4(v4, port),
            IpAddr::V6(v6) => Self::from_ipv6(v6, port),
        }
    }
}

/// Clean-room resolver state backing `res_9_ninit`, `res_9_ndestroy`, `res_9_getservers`.
#[derive(Debug, Clone)]
pub struct ResState {
    pub initialized: bool,
    pub nameservers: Vec<IpAddr>,
}

impl Default for ResState {
    fn default() -> Self {
        Self::new()
    }
}

impl ResState {
    pub fn new() -> Self {
        Self { initialized: true, nameservers: vec![IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))] }
    }

    pub fn init_from_conf(&mut self, resolv_conf: &str) {
        let parsed = parse_resolv_conf(resolv_conf);
        self.nameservers = if parsed.is_empty() { vec![IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))] } else { parsed };
        self.initialized = true;
    }

    pub fn destroy(&mut self) {
        self.nameservers.clear();
        self.initialized = false;
    }

    /// Copy up to `out.len()` nameservers into `out`, returning the count written.
    pub fn get_servers(&self, out: &mut [ResSockaddrUnion]) -> usize {
        if !self.initialized {
            return 0;
        }
        let n = self.nameservers.len().min(out.len());
        for (dst, &ip) in out.iter_mut().zip(self.nameservers.iter()).take(n) {
            *dst = ResSockaddrUnion::from_ip(ip, DNS_PORT);
        }
        n
    }
}

/// Parse `nameserver <ip>` lines from a `/etc/resolv.conf` document.
pub fn parse_resolv_conf(text: &str) -> Vec<IpAddr> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.split(['#', ';']).next().unwrap_or("").trim();
        let mut parts = line.split_whitespace();
        if parts.next() == Some("nameserver")
            && let Some(addr_str) = parts.next()
            && let Ok(ip) = addr_str.parse::<IpAddr>()
        {
            out.push(ip);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_resolv_conf_and_encodes_sockaddrs() {
        let conf = "# local dns\nnameserver 8.8.8.8\nsearch example.com\nnameserver 2001:4860:4860::8888 ; google\n";
        let mut state = ResState::new();
        state.init_from_conf(conf);
        let mut buf = [ResSockaddrUnion::default(); 4];
        let count = state.get_servers(&mut buf);
        assert_eq!(count, 2);
        assert_eq!(buf[0].bytes[0], 16);
        assert_eq!(buf[0].bytes[1], AF_INET);
        assert_eq!(u16::from_be_bytes([buf[0].bytes[2], buf[0].bytes[3]]), 53);
        assert_eq!(&buf[0].bytes[4..8], &[8, 8, 8, 8]);
        assert_eq!(buf[1].bytes[0], 28);
        assert_eq!(buf[1].bytes[1], AF_INET6);

        state.destroy();
        assert_eq!(state.get_servers(&mut buf), 0);
    }

    #[test]
    fn defaults_to_loopback_when_empty() {
        let mut state = ResState::new();
        state.init_from_conf("# empty\n");
        assert_eq!(state.nameservers, vec![IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))]);
    }
}
