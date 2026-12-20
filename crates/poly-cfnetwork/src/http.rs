//! HTTP message and read-stream state models (`CFNetwork/CFHTTPMessage.h`,
//! `CFNetwork/CFHTTPStream.h`).

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Clean-room representation of a `CFHTTPMessageRef`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpMessage {
    pub is_request: bool,
    pub method: String,
    pub url: String,
    pub version: String,
    pub status_code: u16,
    pub status_desc: String,
    headers: BTreeMap<String, (String, String)>,
    pub body: Vec<u8>,
}

impl HttpMessage {
    /// Creates an empty request or response message (`CFHTTPMessageCreateEmpty`).
    pub fn empty(is_request: bool) -> Self {
        Self {
            is_request,
            method: if is_request { "GET".into() } else { String::new() },
            url: String::new(),
            version: "HTTP/1.1".into(),
            status_code: if is_request { 0 } else { 200 },
            status_desc: if is_request { String::new() } else { "OK".into() },
            headers: BTreeMap::new(),
            body: Vec::new(),
        }
    }

    /// Creates an HTTP request message (`CFHTTPMessageCreateRequest`).
    pub fn request(method: &str, url: &str, version: &str) -> Self {
        Self {
            is_request: true,
            method: method.to_string(),
            url: url.to_string(),
            version: version.to_string(),
            status_code: 0,
            status_desc: String::new(),
            headers: BTreeMap::new(),
            body: Vec::new(),
        }
    }

    /// Sets or removes a header field (`CFHTTPMessageSetHeaderFieldValue`).
    /// Header names are matched ASCII case-insensitively.
    pub fn set_header(&mut self, name: &str, value: Option<&str>) {
        let key = name.to_ascii_lowercase();
        match value {
            Some(v) => {
                self.headers.insert(key, (name.to_string(), v.to_string()));
            }
            None => {
                self.headers.remove(&key);
            }
        }
    }

    /// Looks up a header field value case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_ascii_lowercase()).map(|(_, v)| v.as_str())
    }

    /// Serializes the HTTP message (`CFHTTPMessageCopySerializedMessage`).
    pub fn serialize(&self) -> Vec<u8> {
        let mut out = if self.is_request {
            format!("{} {} {}\r\n", self.method, self.url, self.version)
        } else {
            format!("{} {} {}\r\n", self.version, self.status_code, self.status_desc)
        };
        for (name, value) in self.headers.values() {
            out.push_str(name);
            out.push_str(": ");
            out.push_str(value);
            out.push_str("\r\n");
        }
        out.push_str("\r\n");
        let mut bytes = out.into_bytes();
        bytes.extend_from_slice(&self.body);
        bytes
    }
}

/// Lifecycle state of a `CFReadStreamRef` created via
/// `CFReadStreamCreateForHTTPRequest`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadStreamState {
    NotOpen,
    Opening,
    Open,
    Reading,
    AtEnd,
    Closed,
    Error,
}

impl ReadStreamState {
    pub const fn can_open(self) -> bool {
        matches!(self, Self::NotOpen)
    }

    pub const fn open(self) -> Self {
        if self.can_open() { Self::Error } else { self }
    }

    pub const fn close(self) -> Self {
        Self::Closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_message_sets_headers_case_insensitively_and_serializes() {
        let mut msg = HttpMessage::request("GET", "/index.html", "HTTP/1.1");
        msg.set_header("Host", Some("example.com"));
        msg.set_header("X-Test", Some("1"));
        assert_eq!(msg.header("host"), Some("example.com"));
        msg.set_header("x-test", None);
        assert_eq!(msg.header("X-Test"), None);

        let raw = msg.serialize();
        let text = core::str::from_utf8(&raw).unwrap();
        assert_eq!(text, "GET /index.html HTTP/1.1\r\nHost: example.com\r\n\r\n");
    }

    #[test]
    fn empty_response_serializes_status_line() {
        let mut msg = HttpMessage::empty(false);
        msg.body.extend_from_slice(b"hi");
        let raw = msg.serialize();
        assert_eq!(raw, b"HTTP/1.1 200 OK\r\n\r\nhi");
    }

    #[test]
    fn read_stream_transitions_cleanly() {
        let s = ReadStreamState::NotOpen;
        assert!(s.can_open());
        let s = s.open();
        assert_eq!(s, ReadStreamState::Error);
        assert_eq!(s.close(), ReadStreamState::Closed);
    }
}
