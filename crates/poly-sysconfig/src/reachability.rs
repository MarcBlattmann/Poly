//! `SCNetworkReachability` targets and flag evaluation.
//!
//! Flag bit positions follow Apple's public `<SystemConfiguration/SCNetworkReachability.h>`.

use alloc::string::String;
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// The target can be reached using a transient connection (e.g., PPP).
pub const kSCNetworkReachabilityFlagsTransientConnection: u32 = 1 << 0;
/// The target can be reached using the current network configuration.
pub const kSCNetworkReachabilityFlagsReachable: u32 = 1 << 1;
/// The target can be reached, but a connection must first be established.
pub const kSCNetworkReachabilityFlagsConnectionRequired: u32 = 1 << 2;
/// The target address is associated with a local network interface.
pub const kSCNetworkReachabilityFlagsIsLocalAddress: u32 = 1 << 16;
/// Traffic to the target will not go through a gateway.
pub const kSCNetworkReachabilityFlagsIsDirect: u32 = 1 << 17;

/// Describes the endpoint monitored by an `SCNetworkReachability` object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReachabilityTarget {
    /// A single socket address.
    Address(SocketAddr),
    /// A hostname string.
    Name(String),
    /// A local/remote socket address pair.
    AddressPair { local: SocketAddr, remote: SocketAddr },
}

fn is_loopback_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

fn is_loopback_name(name: &str) -> bool {
    let lower_eq = |s: &str| name.eq_ignore_ascii_case(s);
    lower_eq("localhost") || name == "127.0.0.1" || name == "::1"
}

/// Evaluates `SCNetworkReachabilityFlags` for `target`.
pub fn evaluate_flags(target: &ReachabilityTarget) -> u32 {
    let is_local = match target {
        ReachabilityTarget::Address(addr) => is_loopback_ip(addr.ip()),
        ReachabilityTarget::Name(name) => is_loopback_name(name),
        ReachabilityTarget::AddressPair { remote, .. } => is_loopback_ip(remote.ip()),
    };

    if is_local {
        kSCNetworkReachabilityFlagsReachable
            | kSCNetworkReachabilityFlagsIsLocalAddress
            | kSCNetworkReachabilityFlagsIsDirect
    } else {
        kSCNetworkReachabilityFlagsReachable
    }
}

/// Parses a Darwin/BSD `struct sockaddr` buffer (`sa_len`, `sa_family`, ...)
/// into a [`SocketAddr`].
pub fn parse_bsd_sockaddr(bytes: &[u8]) -> Option<SocketAddr> {
    if bytes.len() < 4 {
        return None;
    }
    let family = bytes[1];
    match family {
        // AF_INET = 2, struct sockaddr_in is 16 bytes
        2 if bytes.len() >= 16 => {
            let port = u16::from_be_bytes([bytes[2], bytes[3]]);
            let ip = Ipv4Addr::new(bytes[4], bytes[5], bytes[6], bytes[7]);
            Some(SocketAddr::new(IpAddr::V4(ip), port))
        }
        // AF_INET6 = 30 on Darwin, struct sockaddr_in6 is 28 bytes
        30 if bytes.len() >= 28 => {
            let port = u16::from_be_bytes([bytes[2], bytes[3]]);
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&bytes[8..24]);
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn flag_bit_values_match_sdk() {
        assert_eq!(kSCNetworkReachabilityFlagsTransientConnection, 1 << 0);
        assert_eq!(kSCNetworkReachabilityFlagsReachable, 1 << 1);
        assert_eq!(kSCNetworkReachabilityFlagsConnectionRequired, 1 << 2);
        assert_eq!(kSCNetworkReachabilityFlagsIsLocalAddress, 1 << 16);
        assert_eq!(kSCNetworkReachabilityFlagsIsDirect, 1 << 17);
    }

    #[test]
    fn loopback_gets_local_and_direct() {
        let expected = kSCNetworkReachabilityFlagsReachable
            | kSCNetworkReachabilityFlagsIsLocalAddress
            | kSCNetworkReachabilityFlagsIsDirect;

        let v4 = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 80);
        assert_eq!(evaluate_flags(&ReachabilityTarget::Address(v4)), expected);

        let v6 = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 443);
        assert_eq!(evaluate_flags(&ReachabilityTarget::Address(v6)), expected);

        assert_eq!(evaluate_flags(&ReachabilityTarget::Name("localhost".to_string())), expected);
        assert_eq!(evaluate_flags(&ReachabilityTarget::Name("LOCALHOST".to_string())), expected);
        assert_eq!(evaluate_flags(&ReachabilityTarget::Name("127.0.0.1".to_string())), expected);
        assert_eq!(evaluate_flags(&ReachabilityTarget::Name("::1".to_string())), expected);
    }

    #[test]
    fn remote_targets_are_reachable() {
        let remote = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)), 53);
        assert_eq!(evaluate_flags(&ReachabilityTarget::Address(remote)), kSCNetworkReachabilityFlagsReachable);
        assert_eq!(
            evaluate_flags(&ReachabilityTarget::Name("example.com".to_string())),
            kSCNetworkReachabilityFlagsReachable
        );
    }

    #[test]
    fn parse_darwin_sockaddr_ipv4_and_ipv6() {
        let mut sin = [0u8; 16];
        sin[0] = 16;
        sin[1] = 2;
        sin[2..4].copy_from_slice(&443u16.to_be_bytes());
        sin[4..8].copy_from_slice(&[127, 0, 0, 1]);
        assert_eq!(parse_bsd_sockaddr(&sin), Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 443)));

        let mut sin6 = [0u8; 28];
        sin6[0] = 28;
        sin6[1] = 30;
        sin6[2..4].copy_from_slice(&8080u16.to_be_bytes());
        sin6[23] = 1;
        assert_eq!(parse_bsd_sockaddr(&sin6), Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 8080)));
    }

    #[test]
    fn address_pair_and_sockaddr_edge_cases() {
        let local_expected = kSCNetworkReachabilityFlagsReachable
            | kSCNetworkReachabilityFlagsIsLocalAddress
            | kSCNetworkReachabilityFlagsIsDirect;
        let lo = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 1234);
        let ext = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), 443);

        assert_eq!(evaluate_flags(&ReachabilityTarget::AddressPair { local: ext, remote: lo }), local_expected);
        assert_eq!(
            evaluate_flags(&ReachabilityTarget::AddressPair { local: lo, remote: ext }),
            kSCNetworkReachabilityFlagsReachable
        );
        // 0.0.0.0 (general connectivity monitor used by Chrome) reports reachable.
        let unspec = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
        assert_eq!(evaluate_flags(&ReachabilityTarget::Address(unspec)), kSCNetworkReachabilityFlagsReachable);

        // Truncated or unknown family returns None.
        assert_eq!(parse_bsd_sockaddr(&[]), None);
        assert_eq!(parse_bsd_sockaddr(&[2, 2]), None);
        assert_eq!(parse_bsd_sockaddr(&[8, 2, 0, 80, 1, 2, 3, 4]), None);
        assert_eq!(parse_bsd_sockaddr(&[16, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), None);
    }
}
