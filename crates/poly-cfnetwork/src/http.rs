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
    header_complete: bool,
    parse_failed: bool,
    raw_headers: Vec<u8>,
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
            header_complete: false,
            parse_failed: false,
            raw_headers: Vec::new(),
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
            header_complete: true,
            parse_failed: false,
            raw_headers: Vec::new(),
        }
    }

    /// Creates an HTTP response message (`CFHTTPMessageCreateResponse`).
    pub fn response(status_code: u16, status_desc: &str, version: &str) -> Self {
        Self {
            is_request: false,
            method: String::new(),
            url: String::new(),
            version: if version.is_empty() { "HTTP/1.1".into() } else { version.to_string() },
            status_code,
            status_desc: status_desc.to_string(),
            headers: BTreeMap::new(),
            body: Vec::new(),
            header_complete: true,
            parse_failed: false,
            raw_headers: Vec::new(),
        }
    }

    /// Returns whether header parsing or construction is complete (`CFHTTPMessageIsHeaderComplete`).
    pub fn is_header_complete(&self) -> bool {
        self.header_complete
    }

    /// Returns the HTTP response status code (`CFHTTPMessageGetResponseStatusCode`).
    pub fn status_code(&self) -> u16 {
        self.status_code
    }

    /// Returns the formatted response status line (`CFHTTPMessageCopyResponseStatusLine`).
    pub fn response_status_line(&self) -> Option<String> {
        if self.is_request {
            return None;
        }
        if self.status_desc.is_empty() {
            Some(format!("{} {}", self.version, self.status_code))
        } else {
            Some(format!("{} {} {}", self.version, self.status_code, self.status_desc))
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

    /// Looks up a header field value case-insensitively (`CFHTTPMessageCopyHeaderFieldValue`).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_ascii_lowercase()).map(|(_, v)| v.as_str())
    }

    /// Iterates over all `(header_name, value)` pairs (`CFHTTPMessageCopyAllHeaderFields`).
    pub fn headers(&self) -> impl Iterator<Item = (&str, &str)> {
        self.headers.values().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Number of distinct header fields.
    pub fn header_count(&self) -> usize {
        self.headers.len()
    }

    /// Replaces the message body (`CFHTTPMessageSetBody`).
    pub fn set_body(&mut self, body: &[u8]) {
        self.body.clear();
        self.body.extend_from_slice(body);
    }

    /// Incrementally parses incoming HTTP bytes (`CFHTTPMessageAppendBytes`).
    /// Returns `false` if the header block is malformed.
    pub fn append_bytes(&mut self, bytes: &[u8]) -> bool {
        if self.parse_failed {
            return false;
        }
        if self.header_complete {
            self.body.extend_from_slice(bytes);
            return true;
        }
        self.raw_headers.extend_from_slice(bytes);
        let Some((header_end, body_start)) = find_header_end(&self.raw_headers) else {
            return true;
        };
        let header_bytes = core::mem::take(&mut self.raw_headers);
        let head = &header_bytes[..header_end];
        let rest = &header_bytes[body_start..];
        let Ok(head_str) = core::str::from_utf8(head) else {
            self.parse_failed = true;
            return false;
        };
        if !self.parse_header_block(head_str) {
            self.parse_failed = true;
            return false;
        }
        self.header_complete = true;
        if !rest.is_empty() {
            self.body.extend_from_slice(rest);
        }
        true
    }

    fn parse_header_block(&mut self, block: &str) -> bool {
        let mut lines = block.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l));
        let Some(start_line) = lines.next() else {
            return false;
        };
        if self.is_request {
            let mut parts = start_line.split_whitespace();
            let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next()) else {
                return false;
            };
            if method.is_empty() || target.is_empty() || !version.starts_with("HTTP/") || parts.next().is_some() {
                return false;
            }
            self.method = method.to_string();
            self.url = target.to_string();
            self.version = version.to_string();
        } else {
            let Some((version, after_version)) = start_line.split_once(' ') else {
                return false;
            };
            if !version.starts_with("HTTP/") {
                return false;
            }
            let after_version = after_version.trim_start_matches(' ');
            let (code_str, reason) = match after_version.split_once(' ') {
                Some((c, r)) => (c, r.trim_start_matches(' ')),
                None => (after_version, ""),
            };
            if code_str.len() != 3 {
                return false;
            }
            let Ok(code) = code_str.parse::<u16>() else {
                return false;
            };
            self.version = version.to_string();
            self.status_code = code;
            self.status_desc = reason.to_string();
        }
        for line in lines {
            if line.is_empty() {
                continue;
            }
            let Some((name, value)) = line.split_once(':') else {
                return false;
            };
            let trimmed_name = name.trim_matches(|c| c == ' ' || c == '\t');
            if trimmed_name.is_empty() {
                return false;
            }
            let trimmed_val = value.trim_matches(|c| c == ' ' || c == '\t');
            let key = trimmed_name.to_ascii_lowercase();
            if let Some((_, existing)) = self.headers.get_mut(&key) {
                existing.push_str(", ");
                existing.push_str(trimmed_val);
            } else {
                self.headers.insert(key, (trimmed_name.to_string(), trimmed_val.to_string()));
            }
        }
        true
    }

    /// Serializes the HTTP message (`CFHTTPMessageCopySerializedMessage`).
    pub fn serialize(&self) -> Vec<u8> {
        let mut out = if self.is_request {
            format!("{} {} {}\r\n", self.method, self.url, self.version)
        } else if self.status_desc.is_empty() {
            format!("{} {}\r\n", self.version, self.status_code)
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

fn find_header_end(buf: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i < buf.len() {
        if i + 4 <= buf.len() && &buf[i..i + 4] == b"\r\n\r\n" {
            return Some((i, i + 4));
        }
        if i + 2 <= buf.len() && &buf[i..i + 2] == b"\n\n" {
            return Some((i, i + 2));
        }
        i += 1;
    }
    None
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

    /// Default v0 open transition (no socket backend attached directly in `CFNetwork`).
    pub const fn open(self) -> Self {
        if self.can_open() { Self::Error } else { self }
    }

    pub const fn begin_open(self) -> Self {
        if matches!(self, Self::NotOpen) { Self::Opening } else { self }
    }

    pub const fn mark_open(self) -> Self {
        if matches!(self, Self::Opening) { Self::Open } else { self }
    }

    pub const fn begin_read(self) -> Self {
        if matches!(self, Self::Open | Self::Reading) { Self::Reading } else { self }
    }

    pub const fn mark_at_end(self) -> Self {
        if matches!(self, Self::Open | Self::Reading) { Self::AtEnd } else { self }
    }

    pub const fn fail(self) -> Self {
        if matches!(self, Self::Closed) { self } else { Self::Error }
    }

    pub const fn close(self) -> Self {
        Self::Closed
    }
}

/// Stateful in-memory HTTP read stream model backing unit tests and future
/// `CFReadStreamCreateForHTTPRequest` plumbing.
#[derive(Clone, Debug)]
pub struct HttpReadStream {
    pub request: HttpMessage,
    pub response: Option<HttpMessage>,
    pub state: ReadStreamState,
    offset: usize,
}

impl HttpReadStream {
    pub fn new(request: HttpMessage) -> Self {
        Self { request, response: None, state: ReadStreamState::NotOpen, offset: 0 }
    }

    pub fn open_with_response(&mut self, response: HttpMessage) -> bool {
        if !self.state.can_open() {
            return false;
        }
        self.state = self.state.begin_open();
        self.response = Some(response);
        self.offset = 0;
        self.state = self.state.mark_open();
        true
    }

    pub fn read(&mut self, dst: &mut [u8]) -> usize {
        if !matches!(self.state, ReadStreamState::Open | ReadStreamState::Reading) {
            return 0;
        }
        let Some(resp) = &self.response else {
            self.state = self.state.fail();
            return 0;
        };
        if self.offset >= resp.body.len() {
            self.state = self.state.mark_at_end();
            return 0;
        }
        self.state = self.state.begin_read();
        let avail = &resp.body[self.offset..];
        let n = avail.len().min(dst.len());
        dst[..n].copy_from_slice(&avail[..n]);
        self.offset += n;
        if self.offset >= resp.body.len() {
            self.state = self.state.mark_at_end();
        }
        n
    }

    pub fn close(&mut self) {
        self.state = self.state.close();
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
    fn append_bytes_parses_chunked_response_and_combines_duplicate_headers() {
        let mut msg = HttpMessage::empty(false);
        assert!(msg.append_bytes(b"HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\n"));
        assert!(!msg.is_header_complete());
        assert!(msg.append_bytes(b"Set-Cookie: a=1\r\nset-cookie: b=2\r\n\r\nmiss"));
        assert!(msg.is_header_complete());
        assert!(msg.append_bytes(b"ing"));
        assert_eq!(msg.status_code(), 404);
        assert_eq!(msg.response_status_line().as_deref(), Some("HTTP/1.1 404 Not Found"));
        assert_eq!(msg.header("content-type"), Some("text/plain"));
        assert_eq!(msg.header("Set-Cookie"), Some("a=1, b=2"));
        assert_eq!(msg.body, b"missing");
        assert_eq!(msg.header_count(), 2);
    }

    #[test]
    fn append_bytes_parses_request_and_rejects_malformed_headers() {
        let mut req = HttpMessage::empty(true);
        assert!(req.append_bytes(b"POST /submit HTTP/1.1\nHost: example.org\nContent-Length: 2\n\nok"));
        assert!(req.is_header_complete());
        assert_eq!(req.method, "POST");
        assert_eq!(req.url, "/submit");
        assert_eq!(req.version, "HTTP/1.1");
        assert_eq!(req.header("HOST"), Some("example.org"));
        assert_eq!(req.body, b"ok");

        let mut bad = HttpMessage::empty(false);
        assert!(!bad.append_bytes(b"NOT_HTTP 200 OK\r\n\r\n"));
        assert!(!bad.append_bytes(b"HTTP/1.1 200 OK\r\n\r\n"));
    }

    #[test]
    fn response_constructor_and_body_replacement() {
        let mut resp = HttpMessage::response(201, "Created", "HTTP/1.1");
        assert!(resp.is_header_complete());
        assert_eq!(resp.status_code(), 201);
        assert_eq!(resp.response_status_line().as_deref(), Some("HTTP/1.1 201 Created"));
        resp.set_body(b"first");
        resp.set_body(b"second");
        assert_eq!(resp.body, b"second");
        assert_eq!(resp.serialize(), b"HTTP/1.1 201 Created\r\n\r\nsecond");
    }

    #[test]
    fn read_stream_transitions_cleanly() {
        let s = ReadStreamState::NotOpen;
        assert!(s.can_open());
        let s = s.open();
        assert_eq!(s, ReadStreamState::Error);
        assert_eq!(s.close(), ReadStreamState::Closed);

        let mut stream = HttpReadStream::new(HttpMessage::request("GET", "/", "HTTP/1.1"));
        let mut resp = HttpMessage::response(200, "OK", "HTTP/1.1");
        resp.set_body(b"hello!");
        assert!(stream.open_with_response(resp));
        assert_eq!(stream.state, ReadStreamState::Open);
        let mut buf = [0u8; 4];
        assert_eq!(stream.read(&mut buf), 4);
        assert_eq!(&buf, b"hell");
        assert_eq!(stream.state, ReadStreamState::Reading);
        assert_eq!(stream.read(&mut buf), 2);
        assert_eq!(&buf[..2], b"o!");
        assert_eq!(stream.state, ReadStreamState::AtEnd);
        assert_eq!(stream.read(&mut buf), 0);
        stream.close();
        assert_eq!(stream.state, ReadStreamState::Closed);
    }
}
