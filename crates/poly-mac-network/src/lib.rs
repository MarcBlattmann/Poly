//! Clean-room host-testable logic for Poly's `Network.framework`.
//!
//! Reports a satisfied online wired Ethernet path by default so Chrome's
//! network service initializes cleanly as online. Constants follow Apple's
//! public `Network` framework documentation (`path.h`, `interface.h`,
//! `error.h`, `browse_result.h`, `browser.h`, `parameters.h`, `endpoint.h`,
//! `connection.h`).

#![no_std]

extern crate alloc;

use alloc::collections::VecDeque;
use alloc::ffi::CString;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::CStr;

/// Darwin POSIX error codes used by `nw_error_t` (`sys/errno.h`).
pub const NW_ERR_EINVAL: i32 = 22;
pub const NW_ERR_ENOTCONN: i32 = 57;
pub const NW_ERR_ECANCELED: i32 = 89;

/// Darwin socket address family constants (`sys/socket.h`).
pub const AF_INET: u8 = 2;
pub const AF_INET6: u8 = 30;

/// `nw_path_status_t` (`Network/path.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum NwPathStatus {
    Invalid = 0,
    Satisfied = 1,
    Unsatisfied = 2,
    Satisfiable = 3,
}

/// `nw_interface_type_t` (`Network/interface.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum NwInterfaceType {
    Other = 0,
    Wifi = 1,
    Cellular = 2,
    Wired = 3,
    Loopback = 4,
}

impl NwInterfaceType {
    pub const fn from_raw(raw: u32) -> Self {
        match raw {
            1 => Self::Wifi,
            2 => Self::Cellular,
            3 => Self::Wired,
            4 => Self::Loopback,
            _ => Self::Other,
        }
    }
}

/// `nw_connection_state_t` (`Network/connection.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum NwConnectionStateCode {
    Invalid = 0,
    Waiting = 1,
    Preparing = 2,
    Ready = 3,
    Failed = 4,
    Cancelled = 5,
}

/// `nw_browse_result_change_t` bit flags (`Network/browse_result.h`).
pub const NW_BROWSE_RESULT_CHANGE_INVALID: u64 = 0x00;
pub const NW_BROWSE_RESULT_CHANGE_IDENTICAL: u64 = 0x01;
pub const NW_BROWSE_RESULT_CHANGE_RESULT_ADDED: u64 = 0x02;
pub const NW_BROWSE_RESULT_CHANGE_RESULT_REMOVED: u64 = 0x04;
pub const NW_BROWSE_RESULT_CHANGE_INTERFACE_ADDED: u64 = 0x08;
pub const NW_BROWSE_RESULT_CHANGE_INTERFACE_REMOVED: u64 = 0x10;
pub const NW_BROWSE_RESULT_CHANGE_TXT_RECORD_CHANGED: u64 = 0x20;

/// Snapshot of a network path (`nw_path_t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NwPathState {
    pub status: NwPathStatus,
    pub primary_interface: NwInterfaceType,
    pub expensive: bool,
    pub constrained: bool,
}

impl Default for NwPathState {
    fn default() -> Self {
        Self::online_wired()
    }
}

impl NwPathState {
    /// Default satisfied online path backed by a wired Ethernet interface.
    pub const fn online_wired() -> Self {
        Self {
            status: NwPathStatus::Satisfied,
            primary_interface: NwInterfaceType::Wired,
            expensive: false,
            constrained: false,
        }
    }

    pub const fn unsatisfied(iface: NwInterfaceType) -> Self {
        Self { status: NwPathStatus::Unsatisfied, primary_interface: iface, expensive: false, constrained: false }
    }

    pub const fn uses_interface_type(self, iface: NwInterfaceType) -> bool {
        self.status as u32 == NwPathStatus::Satisfied as u32 && self.primary_interface as u32 == iface as u32
    }
}

/// Lifecycle state for `nw_path_monitor_t`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NwMonitorState {
    pub required_interface: Option<NwInterfaceType>,
    pub started: bool,
    pub cancelled: bool,
}

impl NwMonitorState {
    pub const fn new(required_interface: Option<NwInterfaceType>) -> Self {
        Self { required_interface, started: false, cancelled: false }
    }

    /// Transitions the monitor into `started` state if not already cancelled.
    /// Returns the initial path snapshot to deliver to the update handler.
    pub fn start(&mut self) -> Option<NwPathState> {
        if self.cancelled || self.started {
            return None;
        }
        self.started = true;
        let path = match self.required_interface {
            None | Some(NwInterfaceType::Wired) => NwPathState::online_wired(),
            Some(other) => NwPathState::unsatisfied(other),
        };
        Some(path)
    }

    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.started = false;
    }
}

/// Bonjour browse descriptor (`nw_browse_descriptor_t`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NwBrowseDescriptor {
    pub service_type: String,
    pub domain: Option<String>,
}

/// Network endpoint (`nw_endpoint_t`) supporting host, socket address, and Bonjour service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NwEndpoint {
    Host { hostname: CString, port: u16 },
    Address { sockaddr: Vec<u8>, port: u16, family: u8 },
    Bonjour { service_name: CString, service_type: CString },
}

impl NwEndpoint {
    /// Creates a host endpoint (`nw_endpoint_create_host`).
    pub fn host(hostname: &str, port: u16) -> Option<Self> {
        if hostname.is_empty() {
            return None;
        }
        let c_host = CString::new(hostname).ok()?;
        Some(Self::Host { hostname: c_host, port })
    }

    /// Parses a port string (decimal) and builds a host endpoint (`nw_endpoint_create_host`).
    pub fn host_with_port_str(hostname: &str, port_str: &str) -> Option<Self> {
        let port = port_str.parse::<u16>().ok()?;
        Self::host(hostname, port)
    }

    /// Creates an address endpoint from a Darwin `struct sockaddr` byte slice
    /// (`nw_endpoint_create_address`). Supports `AF_INET` (16 bytes) and `AF_INET6` (28 bytes).
    pub fn address(sockaddr: &[u8]) -> Option<Self> {
        if sockaddr.len() < 4 {
            return None;
        }
        let family = sockaddr[1];
        let port = u16::from_be_bytes([sockaddr[2], sockaddr[3]]);
        match family {
            AF_INET if sockaddr.len() >= 16 => Some(Self::Address { sockaddr: sockaddr[..16].to_vec(), port, family }),
            AF_INET6 if sockaddr.len() >= 28 => Some(Self::Address { sockaddr: sockaddr[..28].to_vec(), port, family }),
            _ => None,
        }
    }

    /// Creates a Bonjour service endpoint.
    pub fn bonjour(service_name: CString, service_type: CString) -> Self {
        Self::Bonjour { service_name, service_type }
    }

    pub fn hostname(&self) -> Option<&CStr> {
        match self {
            Self::Host { hostname, .. } => Some(hostname.as_c_str()),
            _ => None,
        }
    }

    pub fn bonjour_service_name(&self) -> Option<&CStr> {
        match self {
            Self::Bonjour { service_name, .. } => Some(service_name.as_c_str()),
            _ => None,
        }
    }

    pub fn port(&self) -> u16 {
        match self {
            Self::Host { port, .. } | Self::Address { port, .. } => *port,
            Self::Bonjour { .. } => 0,
        }
    }

    pub fn is_valid(&self) -> bool {
        match self {
            Self::Host { hostname, port } => !hostname.as_bytes().is_empty() && *port > 0,
            Self::Address { family, port, .. } => (*family == AF_INET || *family == AF_INET6) && *port > 0,
            Self::Bonjour { service_name, .. } => !service_name.as_bytes().is_empty(),
        }
    }
}

/// Security / transport options for `nw_parameters_t`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NwParametersState {
    pub tls_enabled: bool,
    pub tcp_enabled: bool,
    pub udp_enabled: bool,
}

impl NwParametersState {
    pub const fn secure_tcp(tls_enabled: bool, tcp_enabled: bool) -> Self {
        Self { tls_enabled, tcp_enabled, udp_enabled: false }
    }

    pub const fn secure_udp(tls_enabled: bool, udp_enabled: bool) -> Self {
        Self { tls_enabled, tcp_enabled: false, udp_enabled }
    }
}

/// Stateful lifecycle model for `nw_connection_t` (`Network/connection.h`).
#[derive(Clone, Debug)]
pub struct NwConnectionState {
    pub endpoint: Option<NwEndpoint>,
    pub parameters: NwParametersState,
    pub state: NwConnectionStateCode,
    pub started: bool,
    pub cancelled: bool,
    pub last_error: Option<i32>,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    tx_log: Vec<Vec<u8>>,
    rx_queue: VecDeque<u8>,
}

impl NwConnectionState {
    pub fn new(endpoint: Option<NwEndpoint>, parameters: NwParametersState) -> Self {
        Self {
            endpoint,
            parameters,
            state: NwConnectionStateCode::Invalid,
            started: false,
            cancelled: false,
            last_error: None,
            bytes_sent: 0,
            bytes_received: 0,
            tx_log: Vec::new(),
            rx_queue: VecDeque::new(),
        }
    }

    /// Transitions the connection on `nw_connection_start`.
    /// Returns the sequence of `(state, optional_posix_error)` notifications to emit.
    pub fn start(&mut self) -> Vec<(NwConnectionStateCode, Option<i32>)> {
        if self.cancelled || self.started {
            return Vec::new();
        }
        self.started = true;
        let valid_endpoint = self.endpoint.as_ref().is_some_and(NwEndpoint::is_valid);
        let valid_transport = self.parameters.tcp_enabled || self.parameters.udp_enabled;
        if !valid_endpoint || !valid_transport {
            self.state = NwConnectionStateCode::Failed;
            self.last_error = Some(NW_ERR_EINVAL);
            return vec![
                (NwConnectionStateCode::Preparing, None),
                (NwConnectionStateCode::Failed, Some(NW_ERR_EINVAL)),
            ];
        }
        self.state = NwConnectionStateCode::Ready;
        self.last_error = None;
        vec![(NwConnectionStateCode::Preparing, None), (NwConnectionStateCode::Ready, None)]
    }

    /// Sends outbound payload bytes if the connection is in `Ready` state.
    pub fn send(&mut self, data: &[u8]) -> Result<usize, i32> {
        if self.cancelled {
            return Err(NW_ERR_ECANCELED);
        }
        if self.state != NwConnectionStateCode::Ready {
            return Err(NW_ERR_ENOTCONN);
        }
        if !data.is_empty() {
            self.tx_log.push(data.to_vec());
            self.bytes_sent = self.bytes_sent.saturating_add(data.len() as u64);
        }
        Ok(data.len())
    }

    /// Injects inbound bytes (used by host tests / loopback paths).
    pub fn push_inbound(&mut self, data: &[u8]) {
        self.rx_queue.extend(data.iter().copied());
    }

    /// Receives up to `max_len` bytes from the inbound queue.
    /// Returns `Ok(None)` when the connection is ready but no bytes are queued yet.
    pub fn receive(&mut self, max_len: usize) -> Result<Option<Vec<u8>>, i32> {
        if self.cancelled {
            return Err(NW_ERR_ECANCELED);
        }
        if self.state != NwConnectionStateCode::Ready {
            return Err(NW_ERR_ENOTCONN);
        }
        if self.rx_queue.is_empty() {
            return Ok(None);
        }
        let n = max_len.min(self.rx_queue.len());
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            if let Some(b) = self.rx_queue.pop_front() {
                out.push(b);
            }
        }
        self.bytes_received = self.bytes_received.saturating_add(out.len() as u64);
        Ok(Some(out))
    }

    /// Returns outbound frames recorded via `send`.
    pub fn sent_chunks(&self) -> &[Vec<u8>] {
        &self.tx_log
    }

    /// Cancels the connection (`nw_connection_cancel`).
    /// Returns `Some(Cancelled)` on the first cancellation, `None` if already cancelled.
    pub fn cancel(&mut self) -> Option<NwConnectionStateCode> {
        if self.cancelled {
            return None;
        }
        self.cancelled = true;
        self.started = false;
        self.state = NwConnectionStateCode::Cancelled;
        Some(NwConnectionStateCode::Cancelled)
    }
}

/// Compute `nw_browse_result_get_changes(old, new)`.
pub const fn browse_result_changes(old_present: bool, new_present: bool, same_id: bool) -> u64 {
    match (old_present, new_present) {
        (false, false) => NW_BROWSE_RESULT_CHANGE_INVALID,
        (false, true) => NW_BROWSE_RESULT_CHANGE_RESULT_ADDED,
        (true, false) => NW_BROWSE_RESULT_CHANGE_RESULT_REMOVED,
        (true, true) => {
            if same_id {
                NW_BROWSE_RESULT_CHANGE_IDENTICAL
            } else {
                NW_BROWSE_RESULT_CHANGE_RESULT_ADDED | NW_BROWSE_RESULT_CHANGE_RESULT_REMOVED
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_path_is_satisfied_wired_not_expensive_or_constrained() {
        let p = NwPathState::default();
        assert_eq!(p.status as u32, 1);
        assert_eq!(p.primary_interface, NwInterfaceType::Wired);
        assert!(p.uses_interface_type(NwInterfaceType::Wired));
        assert!(!p.uses_interface_type(NwInterfaceType::Wifi));
        assert!(!p.expensive);
        assert!(!p.constrained);
    }

    #[test]
    fn path_monitor_lifecycle_delivers_initial_path_once() {
        let mut m = NwMonitorState::new(None);
        let first = m.start().expect("first start emits path");
        assert_eq!(first.status, NwPathStatus::Satisfied);
        assert!(m.start().is_none(), "second start is a no-op");
        m.cancel();
        assert!(m.cancelled);
        assert!(m.start().is_none(), "cancelled monitor does not restart");
    }

    #[test]
    fn path_monitor_with_cellular_filter_reports_unsatisfied() {
        let mut m = NwMonitorState::new(Some(NwInterfaceType::Cellular));
        let path = m.start().unwrap();
        assert_eq!(path.status, NwPathStatus::Unsatisfied);
        assert!(!path.uses_interface_type(NwInterfaceType::Cellular));
    }

    #[test]
    fn endpoints_parse_host_ipv4_and_ipv6() {
        let host = NwEndpoint::host_with_port_str("example.com", "443").unwrap();
        assert_eq!(host.hostname().unwrap().to_str().unwrap(), "example.com");
        assert_eq!(host.port(), 443);
        assert!(host.is_valid());

        let mut sin = [0u8; 16];
        sin[0] = 16;
        sin[1] = AF_INET;
        sin[2..4].copy_from_slice(&8080u16.to_be_bytes());
        sin[4..8].copy_from_slice(&[127, 0, 0, 1]);
        let v4 = NwEndpoint::address(&sin).unwrap();
        assert_eq!(v4.port(), 8080);
        assert!(v4.is_valid());

        let mut sin6 = [0u8; 28];
        sin6[0] = 28;
        sin6[1] = AF_INET6;
        sin6[2..4].copy_from_slice(&443u16.to_be_bytes());
        sin6[23] = 1;
        let v6 = NwEndpoint::address(&sin6).unwrap();
        assert_eq!(v6.port(), 443);
        assert!(v6.is_valid());
        assert!(NwEndpoint::address(&[0u8; 4]).is_none());
    }

    #[test]
    fn connection_lifecycle_send_receive_and_cancel() {
        let ep = NwEndpoint::host("example.com", 443).unwrap();
        let params = NwParametersState::secure_tcp(true, true);
        let mut conn = NwConnectionState::new(Some(ep), params);
        assert_eq!(conn.state, NwConnectionStateCode::Invalid);
        assert_eq!(conn.send(b"early"), Err(NW_ERR_ENOTCONN));

        let transitions = conn.start();
        assert_eq!(transitions, vec![(NwConnectionStateCode::Preparing, None), (NwConnectionStateCode::Ready, None)]);
        assert!(conn.start().is_empty());

        assert_eq!(conn.send(b"GET / HTTP/1.1\r\n\r\n"), Ok(18));
        assert_eq!(conn.bytes_sent, 18);
        assert_eq!(conn.sent_chunks().len(), 1);
        assert_eq!(conn.receive(16), Ok(None));

        conn.push_inbound(b"HTTP/1.1 200 OK");
        assert_eq!(conn.receive(8), Ok(Some(b"HTTP/1.1".to_vec())));
        assert_eq!(conn.receive(32), Ok(Some(b" 200 OK".to_vec())));
        assert_eq!(conn.bytes_received, 15);

        assert_eq!(conn.cancel(), Some(NwConnectionStateCode::Cancelled));
        assert_eq!(conn.cancel(), None);
        assert_eq!(conn.send(b"after"), Err(NW_ERR_ECANCELED));
        assert_eq!(conn.receive(8), Err(NW_ERR_ECANCELED));
    }

    #[test]
    fn connection_with_invalid_endpoint_or_disabled_transport_fails() {
        let mut conn = NwConnectionState::new(None, NwParametersState::secure_udp(false, true));
        assert_eq!(
            conn.start(),
            vec![(NwConnectionStateCode::Preparing, None), (NwConnectionStateCode::Failed, Some(NW_ERR_EINVAL))]
        );
        assert_eq!(conn.state, NwConnectionStateCode::Failed);
        assert_eq!(conn.last_error, Some(NW_ERR_EINVAL));

        let ep = NwEndpoint::host("example.com", 443).unwrap();
        let mut no_transport = NwConnectionState::new(Some(ep), NwParametersState::secure_tcp(false, false));
        assert_eq!(no_transport.start().last(), Some(&(NwConnectionStateCode::Failed, Some(NW_ERR_EINVAL))));
    }

    #[test]
    fn browse_result_changes_flags_match_apple_docs() {
        assert_eq!(browse_result_changes(false, false, false), NW_BROWSE_RESULT_CHANGE_INVALID);
        assert_eq!(browse_result_changes(false, true, false), NW_BROWSE_RESULT_CHANGE_RESULT_ADDED);
        assert_eq!(browse_result_changes(true, false, false), NW_BROWSE_RESULT_CHANGE_RESULT_REMOVED);
        assert_eq!(browse_result_changes(true, true, true), NW_BROWSE_RESULT_CHANGE_IDENTICAL);
        assert_eq!(
            browse_result_changes(true, true, false),
            NW_BROWSE_RESULT_CHANGE_RESULT_ADDED | NW_BROWSE_RESULT_CHANGE_RESULT_REMOVED
        );
    }
}
