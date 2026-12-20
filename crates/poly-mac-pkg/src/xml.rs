//! Minimal panic-free, iterative XML parser for XAR TOC, `PackageInfo`, and
//! `Distribution` documents, plus a nesting-depth guard for `poly_cf::plist`.
//!
//! Written from the public W3C XML 1.0 grammar subset needed by macOS flat
//! packages. Enforces strict nesting depth and node-count limits so crafted
//! inputs cannot overflow the stack or exhaust memory.

use alloc::string::String;
use alloc::vec::Vec;

use crate::Error;

/// Maximum element nesting depth accepted by the XML and plist guards.
pub const MAX_XML_DEPTH: usize = 64;
/// Maximum total XML elements accepted per document.
pub const MAX_XML_NODES: usize = 65_536;

/// One parsed XML element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub text: String,
    pub children: Vec<Element>,
}

impl Element {
    /// Look up an attribute value by exact name.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// Return the first direct child element with the given name.
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }

    /// Return an iterator over all direct child elements with the given name.
    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// Trimmed direct text content of this element.
    pub fn trimmed_text(&self) -> &str {
        self.text.trim()
    }

    /// Trimmed direct text content of a named direct child element.
    pub fn child_text(&self, name: &str) -> Option<&str> {
        self.child(name).map(Element::trimmed_text)
    }
}

/// Parse an XML document into its root [`Element`] without recursion.
pub fn parse(input: &[u8]) -> Result<Element, Error> {
    let mut pos = 0usize;
    let mut stack: Vec<Element> = Vec::new();
    let mut root: Option<Element> = None;
    let mut node_count = 0usize;

    while pos < input.len() {
        let Some(rel_lt) = input[pos..].iter().position(|&b| b == b'<') else {
            if let Some(top) = stack.last_mut() {
                append_unescaped(&input[pos..], &mut top.text)?;
            }
            break;
        };

        if rel_lt > 0 {
            if let Some(top) = stack.last_mut() {
                append_unescaped(&input[pos..pos + rel_lt], &mut top.text)?;
            }
            pos += rel_lt;
        }

        let rest = &input[pos..];
        if rest.starts_with(b"<!--") {
            let end = find_subslice(&rest[4..], b"-->").ok_or(Error::InvalidFormat("unterminated XML comment"))?;
            pos += 4 + end + 3;
            continue;
        }
        if rest.starts_with(b"<?") {
            let end = find_subslice(&rest[2..], b"?>")
                .ok_or(Error::InvalidFormat("unterminated XML processing instruction"))?;
            pos += 2 + end + 2;
            continue;
        }
        if rest.starts_with(b"<![CDATA[") {
            let end =
                find_subslice(&rest[9..], b"]]>").ok_or(Error::InvalidFormat("unterminated XML CDATA section"))?;
            if let Some(top) = stack.last_mut() {
                let s = core::str::from_utf8(&rest[9..9 + end]).map_err(|_| Error::InvalidFormat("non-UTF-8 CDATA"))?;
                top.text.push_str(s);
            }
            pos += 9 + end + 3;
            continue;
        }
        if rest.starts_with(b"<!") {
            pos = skip_doctype(input, pos)?;
            continue;
        }
        if rest.starts_with(b"</") {
            pos += 2;
            let end = find_tag_end(input, pos)?;
            let raw_name = &input[pos..end];
            let name = core::str::from_utf8(trim_ascii(raw_name))
                .map_err(|_| Error::InvalidFormat("non-UTF-8 XML closing tag"))?;
            let elem = stack.pop().ok_or(Error::InvalidFormat("unexpected XML closing tag"))?;
            if elem.name != name {
                return Err(Error::InvalidFormat("mismatched XML closing tag"));
            }
            attach_element(elem, &mut stack, &mut root)?;
            pos = end + 1;
            continue;
        }

        // Opening or self-closing tag.
        pos += 1;
        let end = find_tag_end(input, pos)?;
        let tag_body = trim_ascii(&input[pos..end]);
        pos = end + 1;
        if tag_body.is_empty() {
            return Err(Error::InvalidFormat("empty XML tag"));
        }
        let (self_closing, inner) = if let Some(stripped) = tag_body.strip_suffix(b"/") {
            (true, trim_ascii(stripped))
        } else {
            (false, tag_body)
        };
        let (name, attrs) = parse_tag_header(inner)?;

        node_count += 1;
        if node_count > MAX_XML_NODES {
            return Err(Error::LimitExceeded("XML node limit exceeded"));
        }
        let elem = Element { name, attrs, text: String::new(), children: Vec::new() };
        if self_closing {
            attach_element(elem, &mut stack, &mut root)?;
        } else {
            if stack.len() >= MAX_XML_DEPTH {
                return Err(Error::LimitExceeded("XML nesting depth limit exceeded"));
            }
            stack.push(elem);
        }
    }

    if !stack.is_empty() {
        return Err(Error::InvalidFormat("unclosed XML element"));
    }
    root.ok_or(Error::InvalidFormat("empty XML document"))
}

/// Safely parse an Apple XML property list via [`poly_cf::plist::parse`]
/// after validating that container nesting depth cannot overflow the stack.
pub fn safe_parse_plist(bytes: &[u8]) -> Result<poly_cf::plist::Value, Error> {
    check_plist_depth(bytes, MAX_XML_DEPTH)?;
    poly_cf::plist::parse(bytes).ok_or(Error::InvalidFormat("invalid XML property list"))
}

/// Linear scan ensuring `<dict>`/`<array>` nesting never exceeds `max_depth`.
fn check_plist_depth(bytes: &[u8], max_depth: usize) -> Result<(), Error> {
    let mut i = 0usize;
    let mut depth = 0usize;
    while i < bytes.len() {
        let Some(rel) = bytes[i..].iter().position(|&b| b == b'<') else {
            break;
        };
        i += rel;
        let rest = &bytes[i..];
        if rest.starts_with(b"<!--") {
            let end = find_subslice(&rest[4..], b"-->").ok_or(Error::InvalidFormat("unterminated plist comment"))?;
            i += 4 + end + 3;
            continue;
        }
        if rest.starts_with(b"<?") {
            let end = find_subslice(&rest[2..], b"?>").ok_or(Error::InvalidFormat("unterminated plist PI"))?;
            i += 2 + end + 2;
            continue;
        }
        if rest.starts_with(b"<!") {
            i = skip_doctype(bytes, i)?;
            continue;
        }
        let closing = rest.starts_with(b"</");
        let name_start = i + if closing { 2 } else { 1 };
        let Some(gt_rel) = bytes[name_start..].iter().position(|&b| b == b'>') else {
            return Err(Error::InvalidFormat("unterminated plist tag"));
        };
        let body = trim_ascii(&bytes[name_start..name_start + gt_rel]);
        let self_closing = !closing && body.ends_with(b"/");
        let name_end = body.iter().position(|b| b.is_ascii_whitespace() || *b == b'/').unwrap_or(body.len());
        let name = &body[..name_end];
        if name == b"dict" || name == b"array" {
            if closing {
                depth = depth.saturating_sub(1);
            } else if !self_closing {
                depth += 1;
                if depth > max_depth {
                    return Err(Error::LimitExceeded("plist nesting depth limit exceeded"));
                }
            }
        }
        i = name_start + gt_rel + 1;
    }
    Ok(())
}

/// Look up a key inside a `poly_cf::plist::Value::Dict`.
pub fn plist_dict_get<'a>(value: &'a poly_cf::plist::Value, key: &str) -> Option<&'a poly_cf::plist::Value> {
    match value {
        poly_cf::plist::Value::Dict(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

/// Extract a string value for `key` from a plist dict.
pub fn plist_dict_str<'a>(value: &'a poly_cf::plist::Value, key: &str) -> Option<&'a str> {
    match plist_dict_get(value, key)? {
        poly_cf::plist::Value::String(s) => Some(s.as_str()),
        _ => None,
    }
}

fn attach_element(elem: Element, stack: &mut [Element], root: &mut Option<Element>) -> Result<(), Error> {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(elem);
    } else if root.is_none() {
        *root = Some(elem);
    } else {
        return Err(Error::InvalidFormat("multiple XML root elements"));
    }
    Ok(())
}

fn skip_doctype(input: &[u8], start: usize) -> Result<usize, Error> {
    let mut pos = start + 2;
    let mut bracket_depth = 0usize;
    let mut quote: Option<u8> = None;
    while pos < input.len() {
        let b = input[pos];
        pos += 1;
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'>' if bracket_depth == 0 => return Ok(pos),
            _ => {}
        }
    }
    Err(Error::InvalidFormat("unterminated XML DOCTYPE declaration"))
}

fn find_tag_end(input: &[u8], start: usize) -> Result<usize, Error> {
    let mut pos = start;
    let mut quote: Option<u8> = None;
    while pos < input.len() {
        let b = input[pos];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Ok(pos);
        }
        pos += 1;
    }
    Err(Error::InvalidFormat("unterminated XML tag"))
}

fn parse_tag_header(body: &[u8]) -> Result<(String, Vec<(String, String)>), Error> {
    let mut i = 0usize;
    while i < body.len() && !body[i].is_ascii_whitespace() {
        i += 1;
    }
    let name = core::str::from_utf8(&body[..i]).map_err(|_| Error::InvalidFormat("non-UTF-8 XML tag name"))?;
    if name.is_empty() {
        return Err(Error::InvalidFormat("empty XML tag name"));
    }

    let mut attrs = Vec::new();
    while i < body.len() {
        while i < body.len() && body[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= body.len() {
            break;
        }
        let k_start = i;
        while i < body.len() && body[i] != b'=' && !body[i].is_ascii_whitespace() {
            i += 1;
        }
        let key = core::str::from_utf8(&body[k_start..i])
            .map_err(|_| Error::InvalidFormat("non-UTF-8 XML attribute name"))?;
        if key.is_empty() {
            return Err(Error::InvalidFormat("empty XML attribute name"));
        }
        while i < body.len() && body[i].is_ascii_whitespace() {
            i += 1;
        }
        if body.get(i) != Some(&b'=') {
            return Err(Error::InvalidFormat("missing '=' in XML attribute"));
        }
        i += 1;
        while i < body.len() && body[i].is_ascii_whitespace() {
            i += 1;
        }
        let quote = match body.get(i) {
            Some(&q @ (b'"' | b'\'')) => q,
            _ => return Err(Error::InvalidFormat("unquoted XML attribute value")),
        };
        i += 1;
        let v_start = i;
        let rel_end = body[i..]
            .iter()
            .position(|&b| b == quote)
            .ok_or(Error::InvalidFormat("unterminated XML attribute value"))?;
        let mut val = String::new();
        append_unescaped(&body[v_start..v_start + rel_end], &mut val)?;
        i += rel_end + 1;
        attrs.push((String::from(key), val));
    }

    Ok((String::from(name), attrs))
}

fn append_unescaped(bytes: &[u8], out: &mut String) -> Result<(), Error> {
    let mut i = 0usize;
    let mut buf = Vec::with_capacity(bytes.len());
    while i < bytes.len() {
        if bytes[i] == b'&' {
            let rel =
                bytes[i..].iter().position(|&b| b == b';').ok_or(Error::InvalidFormat("unterminated XML entity"))?;
            let ent = &bytes[i + 1..i + rel];
            let ch = match ent {
                b"amp" => '&',
                b"lt" => '<',
                b"gt" => '>',
                b"quot" => '"',
                b"apos" => '\'',
                _ if ent.starts_with(b"#x") || ent.starts_with(b"#X") => {
                    let s = core::str::from_utf8(&ent[2..]).map_err(|_| Error::InvalidFormat("bad XML hex entity"))?;
                    let code = u32::from_str_radix(s, 16).map_err(|_| Error::InvalidFormat("bad XML hex entity"))?;
                    char::from_u32(code).ok_or(Error::InvalidFormat("invalid XML Unicode scalar"))?
                }
                _ if ent.starts_with(b"#") => {
                    let s = core::str::from_utf8(&ent[1..]).map_err(|_| Error::InvalidFormat("bad XML dec entity"))?;
                    let code = s.parse::<u32>().map_err(|_| Error::InvalidFormat("bad XML dec entity"))?;
                    char::from_u32(code).ok_or(Error::InvalidFormat("invalid XML Unicode scalar"))?
                }
                _ => return Err(Error::InvalidFormat("unknown XML entity")),
            };
            let mut enc = [0u8; 4];
            buf.extend_from_slice(ch.encode_utf8(&mut enc).as_bytes());
            i += rel + 1;
        } else {
            buf.push(bytes[i]);
            i += 1;
        }
    }
    let s = core::str::from_utf8(&buf).map_err(|_| Error::InvalidFormat("non-UTF-8 XML text"))?;
    out.push_str(s);
    Ok(())
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn trim_ascii(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(bytes.len());
    let end = bytes.iter().rposition(|b| !b.is_ascii_whitespace()).map_or(start, |i| i + 1);
    &bytes[start..end]
}
