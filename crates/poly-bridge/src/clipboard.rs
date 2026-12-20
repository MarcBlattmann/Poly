//! Shared cross-world clipboard hub and format codecs.
//!
//! Converts lazily between:
//! - **Linux / Wayland / X11 MIME types**: `text/plain;charset=utf-8`,
//!   `UTF8_STRING`, `text/html`, `image/png`, `text/uri-list`.
//! - **Windows clipboard formats** (`winuser.h`, `shlobj_core.h`, `wingdi.h`):
//!   `CF_UNICODETEXT`, `CF_TEXT`, `CF_HTML`, `CF_DIB`, `CF_DIBV5`, `CF_HDROP`.
//! - **macOS `NSPasteboard` UTIs**: `public.utf8-plain-text`, `public.html`,
//!   `public.png`, `public.tiff`, `public.file-url`.
//!
//! All file paths inside `CF_HDROP`, `text/uri-list`, and `public.file-url`
//! are canonicalized and re-mapped through [`HomeConfig`] so files copied in
//! any OS world paste cleanly with the target world's path conventions.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::home::{HomeConfig, PathError, World};

// Win32 standard clipboard format identifiers (`winuser.h`).
/// ANSI text (`CF_TEXT`, CP1252, CRLF, NUL-terminated).
pub const CF_TEXT: u32 = 1;
/// Packed device-independent bitmap (`CF_DIB`).
pub const CF_DIB: u32 = 8;
/// UTF-16LE Unicode text (`CF_UNICODETEXT`, CRLF, NUL-terminated).
pub const CF_UNICODETEXT: u32 = 13;
/// Shell file drop list (`CF_HDROP`, `DROPFILES` struct + double-NUL list).
pub const CF_HDROP: u32 = 15;
/// Version 5 packed device-independent bitmap (`CF_DIBV5`).
pub const CF_DIBV5: u32 = 17;
/// Registered format name for HTML clipboard format on Windows.
pub const CF_HTML: &str = "HTML Format";

/// `BI_RGB` compression identifier (`wingdi.h`).
const BI_RGB: u32 = 0;
/// `BI_BITFIELDS` compression identifier (`wingdi.h`).
const BI_BITFIELDS: u32 = 3;
/// `LCS_sRGB` color space signature `'sRGB'` (`wingdi.h`).
const LCS_SRGB: u32 = 0x7352_4742;
/// `LCS_GM_IMAGES` rendering intent (`wingdi.h`).
const LCS_GM_IMAGES: u32 = 4;

/// Header sizes for Windows packed DIBs (`wingdi.h`).
const BITMAPINFOHEADER_SIZE: usize = 40;
const BITMAPV5HEADER_SIZE: usize = 124;
/// `sizeof(DROPFILES)` (`shlobj_core.h`).
const DROPFILES_SIZE: usize = 20;

/// Safety cap for decoded image dimensions (pixels).
const MAX_IMAGE_PIXELS: usize = 16 * 1024 * 1024;

/// Errors returned by clipboard decoding, encoding, or lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardError {
    /// Requested format is not present and cannot be synthesized from current contents.
    FormatUnavailable,
    /// Input bytes are not valid UTF-8.
    InvalidUtf8,
    /// Input bytes are not valid UTF-16LE (odd byte count or unpaired surrogate).
    InvalidUtf16,
    /// Malformed Windows `CF_HTML` framing header or out-of-range offsets.
    InvalidHtmlFormat,
    /// Malformed `CF_DIB` or `CF_DIBV5` header or truncated pixel buffer.
    InvalidDib,
    /// Malformed or unsupported PNG image bytes.
    InvalidPng(poly_png::Error),
    /// Malformed or unsupported TIFF image bytes.
    InvalidTiff,
    /// Malformed `CF_HDROP` `DROPFILES` structure.
    InvalidHdrop,
    /// Image dimensions are zero or exceed safety limits.
    ImageTooLarge,
    /// A file path or URI failed validation or translation.
    Path(PathError),
    /// Format identifier is unsupported or unknown.
    UnsupportedFormat,
}

impl fmt::Display for ClipboardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClipboardError::FormatUnavailable => f.write_str("clipboard format unavailable"),
            ClipboardError::InvalidUtf8 => f.write_str("invalid UTF-8 data"),
            ClipboardError::InvalidUtf16 => f.write_str("invalid UTF-16LE data"),
            ClipboardError::InvalidHtmlFormat => f.write_str("invalid CF_HTML framing"),
            ClipboardError::InvalidDib => f.write_str("invalid CF_DIB/CF_DIBV5 image"),
            ClipboardError::InvalidPng(e) => write!(f, "invalid PNG image: {e}"),
            ClipboardError::InvalidTiff => f.write_str("invalid TIFF image"),
            ClipboardError::InvalidHdrop => f.write_str("invalid CF_HDROP payload"),
            ClipboardError::ImageTooLarge => f.write_str("image dimensions out of bounds"),
            ClipboardError::Path(e) => write!(f, "clipboard path error: {e}"),
            ClipboardError::UnsupportedFormat => f.write_str("unsupported clipboard format"),
        }
    }
}

impl From<PathError> for ClipboardError {
    fn from(e: PathError) -> Self {
        ClipboardError::Path(e)
    }
}

impl From<poly_png::Error> for ClipboardError {
    fn from(e: poly_png::Error) -> Self {
        ClipboardError::InvalidPng(e)
    }
}

/// Logical representation of every clipboard format understood across all three worlds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipboardFormat {
    /// Linux / Wayland / X11 `text/plain;charset=utf-8`.
    LinuxUtf8Text,
    /// X11 `UTF8_STRING`.
    LinuxUtf8String,
    /// Linux / Wayland / X11 `text/html`.
    LinuxHtml,
    /// Linux / Wayland / X11 `image/png`.
    LinuxPng,
    /// Linux / Wayland / X11 `text/uri-list`.
    LinuxUriList,

    /// Windows `CF_UNICODETEXT` (UTF-16LE, CRLF, NUL-terminated).
    WinUnicodeText,
    /// Windows `CF_TEXT` (CP1252, CRLF, NUL-terminated).
    WinText,
    /// Windows `CF_HTML` (`HTML Format` header framing).
    WinHtml,
    /// Windows `CF_DIB` (40-byte `BITMAPINFOHEADER`, bottom-up BGRA).
    WinDib,
    /// Windows `CF_DIBV5` (124-byte `BITMAPV5HEADER`, bottom-up BGRA).
    WinDibV5,
    /// Windows `CF_HDROP` (`DROPFILES` + double-NUL UTF-16LE paths).
    WinHdrop,

    /// macOS `public.utf8-plain-text`.
    MacUtf8Text,
    /// macOS `public.html`.
    MacHtml,
    /// macOS `public.png`.
    MacPng,
    /// macOS `public.tiff`.
    MacTiff,
    /// macOS `public.file-url`.
    MacFileUrl,
}

impl ClipboardFormat {
    /// The world whose native wire convention this format uses.
    pub const fn world(self) -> World {
        match self {
            Self::LinuxUtf8Text | Self::LinuxUtf8String | Self::LinuxHtml | Self::LinuxPng | Self::LinuxUriList => {
                World::Linux
            }
            Self::WinUnicodeText | Self::WinText | Self::WinHtml | Self::WinDib | Self::WinDibV5 | Self::WinHdrop => {
                World::Windows
            }
            Self::MacUtf8Text | Self::MacHtml | Self::MacPng | Self::MacTiff | Self::MacFileUrl => World::MacOs,
        }
    }

    /// Canonical wire name (MIME type, Windows format name, or Apple UTI).
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::LinuxUtf8Text => "text/plain;charset=utf-8",
            Self::LinuxUtf8String => "UTF8_STRING",
            Self::LinuxHtml => "text/html",
            Self::LinuxPng => "image/png",
            Self::LinuxUriList => "text/uri-list",
            Self::WinUnicodeText => "CF_UNICODETEXT",
            Self::WinText => "CF_TEXT",
            Self::WinHtml => CF_HTML,
            Self::WinDib => "CF_DIB",
            Self::WinDibV5 => "CF_DIBV5",
            Self::WinHdrop => "CF_HDROP",
            Self::MacUtf8Text => "public.utf8-plain-text",
            Self::MacHtml => "public.html",
            Self::MacPng => "public.png",
            Self::MacTiff => "public.tiff",
            Self::MacFileUrl => "public.file-url",
        }
    }

    /// Parse a MIME type or macOS UTI string into a [`ClipboardFormat`].
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "text/plain;charset=utf-8" | "text/plain" => Some(Self::LinuxUtf8Text),
            "UTF8_STRING" => Some(Self::LinuxUtf8String),
            "text/html" => Some(Self::LinuxHtml),
            "image/png" => Some(Self::LinuxPng),
            "text/uri-list" => Some(Self::LinuxUriList),
            "CF_UNICODETEXT" => Some(Self::WinUnicodeText),
            "CF_TEXT" => Some(Self::WinText),
            CF_HTML | "CF_HTML" => Some(Self::WinHtml),
            "CF_DIB" => Some(Self::WinDib),
            "CF_DIBV5" => Some(Self::WinDibV5),
            "CF_HDROP" => Some(Self::WinHdrop),
            "public.utf8-plain-text" => Some(Self::MacUtf8Text),
            "public.html" => Some(Self::MacHtml),
            "public.png" => Some(Self::MacPng),
            "public.tiff" => Some(Self::MacTiff),
            "public.file-url" => Some(Self::MacFileUrl),
            _ => None,
        }
    }

    /// Parse a numeric Windows `CF_*` format ID.
    pub const fn from_win32_id(cf: u32) -> Option<Self> {
        match cf {
            CF_TEXT => Some(Self::WinText),
            CF_DIB => Some(Self::WinDib),
            CF_UNICODETEXT => Some(Self::WinUnicodeText),
            CF_HDROP => Some(Self::WinHdrop),
            CF_DIBV5 => Some(Self::WinDibV5),
            _ => None,
        }
    }

    /// Numeric Windows `CF_*` format ID when the format is a predefined Win32 ID.
    pub const fn win32_id(self) -> Option<u32> {
        match self {
            Self::WinText => Some(CF_TEXT),
            Self::WinDib => Some(CF_DIB),
            Self::WinUnicodeText => Some(CF_UNICODETEXT),
            Self::WinHdrop => Some(CF_HDROP),
            Self::WinDibV5 => Some(CF_DIBV5),
            _ => None,
        }
    }
}

/// Top-down, tightly packed 8-bit RGBA image (`width * height * 4` bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageRgba {
    pub width: u32,
    pub height: u32,
    /// Straight-alpha RGBA bytes, row-major from top to bottom.
    pub pixels: Vec<u8>,
}

impl ImageRgba {
    /// Validate dimensions and byte count.
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self, ClipboardError> {
        let count = check_image_dims(width, height)?;
        let expected = count.checked_mul(4).ok_or(ClipboardError::ImageTooLarge)?;
        if pixels.len() != expected {
            return Err(ClipboardError::InvalidDib);
        }
        Ok(Self { width, height, pixels })
    }
}

/// Canonical multi-format payload stored inside [`ClipboardHub`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardPayload {
    /// Plain UTF-8 text with LF (`\n`) line endings.
    pub text: Option<String>,
    /// HTML fragment UTF-8 string with LF line endings.
    pub html: Option<String>,
    /// Canonical top-down RGBA8 image.
    pub image: Option<ImageRgba>,
    /// Canonical POSIX file paths (e.g. `/home/<user>/Documents/a.txt`).
    pub files: Option<Vec<String>>,
}

impl ClipboardPayload {
    /// Returns `true` if no payload slot is populated.
    pub fn is_empty(&self) -> bool {
        self.text.is_none() && self.html.is_none() && self.image.is_none() && self.files.is_none()
    }

    /// Encode this canonical payload into any target wire format using `home`
    /// for file path translation.
    pub fn encode(&self, format: ClipboardFormat, home: &HomeConfig) -> Result<Vec<u8>, ClipboardError> {
        match format {
            ClipboardFormat::LinuxUtf8Text | ClipboardFormat::LinuxUtf8String | ClipboardFormat::MacUtf8Text => {
                let text = self.text.as_deref().ok_or(ClipboardError::FormatUnavailable)?;
                Ok(text.as_bytes().to_vec())
            }
            ClipboardFormat::WinUnicodeText => {
                let text = self.text.as_deref().ok_or(ClipboardError::FormatUnavailable)?;
                Ok(encode_cf_unicodetext(text))
            }
            ClipboardFormat::WinText => {
                let text = self.text.as_deref().ok_or(ClipboardError::FormatUnavailable)?;
                Ok(encode_cf_text(text))
            }
            ClipboardFormat::LinuxHtml | ClipboardFormat::MacHtml => {
                let html = self.html.as_deref().ok_or(ClipboardError::FormatUnavailable)?;
                Ok(html.as_bytes().to_vec())
            }
            ClipboardFormat::WinHtml => {
                let html = self.html.as_deref().ok_or(ClipboardError::FormatUnavailable)?;
                Ok(encode_cf_html(html))
            }
            ClipboardFormat::LinuxPng | ClipboardFormat::MacPng => {
                let img = self.image.as_ref().ok_or(ClipboardError::FormatUnavailable)?;
                encode_png(img)
            }
            ClipboardFormat::WinDib => {
                let img = self.image.as_ref().ok_or(ClipboardError::FormatUnavailable)?;
                encode_cf_dib(img)
            }
            ClipboardFormat::WinDibV5 => {
                let img = self.image.as_ref().ok_or(ClipboardError::FormatUnavailable)?;
                encode_cf_dibv5(img)
            }
            ClipboardFormat::MacTiff => {
                let img = self.image.as_ref().ok_or(ClipboardError::FormatUnavailable)?;
                encode_tiff(img)
            }
            ClipboardFormat::LinuxUriList => {
                let files = self.files.as_deref().ok_or(ClipboardError::FormatUnavailable)?;
                Ok(encode_uri_list(files, home, World::Linux)?)
            }
            ClipboardFormat::WinHdrop => {
                let files = self.files.as_deref().ok_or(ClipboardError::FormatUnavailable)?;
                Ok(encode_cf_hdrop(files, home)?)
            }
            ClipboardFormat::MacFileUrl => {
                let files = self.files.as_deref().ok_or(ClipboardError::FormatUnavailable)?;
                Ok(encode_mac_file_urls(files, home)?)
            }
        }
    }

    /// Decode an incoming wire payload into the appropriate canonical slot.
    pub fn insert_format(
        &mut self,
        format: ClipboardFormat,
        bytes: &[u8],
        home: &HomeConfig,
    ) -> Result<(), ClipboardError> {
        match format {
            ClipboardFormat::LinuxUtf8Text | ClipboardFormat::LinuxUtf8String | ClipboardFormat::MacUtf8Text => {
                let s = core::str::from_utf8(bytes).map_err(|_| ClipboardError::InvalidUtf8)?;
                self.text = Some(normalize_lf(s));
            }
            ClipboardFormat::WinUnicodeText => {
                self.text = Some(decode_cf_unicodetext(bytes)?);
            }
            ClipboardFormat::WinText => {
                self.text = Some(decode_cf_text(bytes));
            }
            ClipboardFormat::LinuxHtml | ClipboardFormat::MacHtml => {
                let s = core::str::from_utf8(bytes).map_err(|_| ClipboardError::InvalidUtf8)?;
                self.html = Some(normalize_lf(s));
            }
            ClipboardFormat::WinHtml => {
                self.html = Some(decode_cf_html(bytes)?);
            }
            ClipboardFormat::LinuxPng | ClipboardFormat::MacPng => {
                self.image = Some(decode_png(bytes)?);
            }
            ClipboardFormat::WinDib | ClipboardFormat::WinDibV5 => {
                self.image = Some(decode_cf_dib(bytes)?);
            }
            ClipboardFormat::MacTiff => {
                self.image = Some(decode_tiff(bytes)?);
            }
            ClipboardFormat::LinuxUriList => {
                self.files = Some(decode_uri_list(bytes, home, World::Linux)?);
            }
            ClipboardFormat::WinHdrop => {
                self.files = Some(decode_cf_hdrop(bytes, home)?);
            }
            ClipboardFormat::MacFileUrl => {
                self.files = Some(decode_uri_list(bytes, home, World::MacOs)?);
            }
        }
        Ok(())
    }

    /// Enumerate every cross-world format that can currently be served from
    /// this payload (including lazily converted formats).
    pub fn offered_formats(&self) -> Vec<ClipboardFormat> {
        let mut out = Vec::new();
        if self.text.is_some() {
            out.extend_from_slice(&[
                ClipboardFormat::LinuxUtf8Text,
                ClipboardFormat::LinuxUtf8String,
                ClipboardFormat::WinUnicodeText,
                ClipboardFormat::WinText,
                ClipboardFormat::MacUtf8Text,
            ]);
        }
        if self.html.is_some() {
            out.extend_from_slice(&[ClipboardFormat::LinuxHtml, ClipboardFormat::WinHtml, ClipboardFormat::MacHtml]);
        }
        if self.image.is_some() {
            out.extend_from_slice(&[
                ClipboardFormat::LinuxPng,
                ClipboardFormat::WinDib,
                ClipboardFormat::WinDibV5,
                ClipboardFormat::MacPng,
                ClipboardFormat::MacTiff,
            ]);
        }
        if self.files.is_some() {
            out.extend_from_slice(&[
                ClipboardFormat::LinuxUriList,
                ClipboardFormat::WinHdrop,
                ClipboardFormat::MacFileUrl,
            ]);
        }
        out
    }

    /// Enumerate formats available for a single target `world`.
    pub fn offered_for_world(&self, world: World) -> Vec<ClipboardFormat> {
        self.offered_formats().into_iter().filter(|f| f.world() == world).collect()
    }
}

/// Shared clipboard state bridging Linux, Windows, and macOS apps.
#[derive(Clone, Debug)]
pub struct ClipboardHub {
    home: HomeConfig,
    generation: u64,
    owner: Option<World>,
    payload: ClipboardPayload,
}

impl ClipboardHub {
    /// Create an empty clipboard hub using `home` for file path translation.
    pub fn new(home: HomeConfig) -> Self {
        Self { home, generation: 0, owner: None, payload: ClipboardPayload::default() }
    }

    /// Current monotonic clipboard generation (bumped on every write or clear).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The world that performed the most recent write, if any.
    pub fn owner(&self) -> Option<World> {
        self.owner
    }

    /// Borrow the underlying [`HomeConfig`].
    pub fn home(&self) -> &HomeConfig {
        &self.home
    }

    /// Borrow the current canonical payload.
    pub fn payload(&self) -> &ClipboardPayload {
        &self.payload
    }

    /// Empty the clipboard and increment the generation counter.
    pub fn clear(&mut self) -> u64 {
        self.payload = ClipboardPayload::default();
        self.owner = None;
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    /// Replace the clipboard with a single encoded format from `source_world`.
    pub fn set_format(
        &mut self,
        source_world: World,
        format: ClipboardFormat,
        bytes: &[u8],
    ) -> Result<u64, ClipboardError> {
        let mut next = ClipboardPayload::default();
        next.insert_format(format, bytes, &self.home)?;
        self.payload = next;
        self.owner = Some(source_world);
        self.generation = self.generation.wrapping_add(1);
        Ok(self.generation)
    }

    /// Add or replace one format inside the current clipboard generation
    /// (e.g. an app offering both `text/plain` and `text/html` together).
    pub fn add_format(
        &mut self,
        source_world: World,
        format: ClipboardFormat,
        bytes: &[u8],
    ) -> Result<u64, ClipboardError> {
        let mut next = self.payload.clone();
        next.insert_format(format, bytes, &self.home)?;
        self.payload = next;
        self.owner = Some(source_world);
        self.generation = self.generation.wrapping_add(1);
        Ok(self.generation)
    }

    /// Replace the clipboard contents directly with a canonical payload.
    pub fn set_payload(&mut self, source_world: World, payload: ClipboardPayload) -> u64 {
        self.payload = payload;
        self.owner = Some(source_world);
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    /// Lazily convert and return the clipboard contents in `target_format`.
    pub fn get_format(&self, target_format: ClipboardFormat) -> Result<Vec<u8>, ClipboardError> {
        self.payload.encode(target_format, &self.home)
    }

    /// All clipboard formats currently offered across all three worlds.
    pub fn offered_formats(&self) -> Vec<ClipboardFormat> {
        self.payload.offered_formats()
    }

    /// Clipboard formats currently offered for `world`.
    pub fn offered_for_world(&self, world: World) -> Vec<ClipboardFormat> {
        self.payload.offered_for_world(world)
    }
}

// ---------------------------------------------------------------------------
// Text codecs (LF/CRLF, UTF-16LE, CP1252)
// ---------------------------------------------------------------------------

/// Normalize CRLF (`\r\n`) and lone CR (`\r`) to LF (`\n`).
pub fn normalize_lf(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

/// Normalize LF (`\n`) and lone CR (`\r`) to CRLF (`\r\n`).
pub fn normalize_crlf(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push_str("\r\n");
        } else if c == '\n' {
            out.push_str("\r\n");
        } else {
            out.push(c);
        }
    }
    out
}

/// Encode UTF-8 text as Windows `CF_UNICODETEXT` (CRLF, UTF-16LE, trailing NUL).
pub fn encode_cf_unicodetext(utf8: &str) -> Vec<u8> {
    let crlf = normalize_crlf(utf8);
    let mut out = Vec::with_capacity((crlf.len() + 1) * 2);
    for unit in crlf.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// Decode Windows `CF_UNICODETEXT` (UTF-16LE, optional trailing NUL) to LF UTF-8.
pub fn decode_cf_unicodetext(bytes: &[u8]) -> Result<String, ClipboardError> {
    if !bytes.len().is_multiple_of(2) {
        return Err(ClipboardError::InvalidUtf16);
    }
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let u = u16::from_le_bytes([chunk[0], chunk[1]]);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    let decoded = String::from_utf16(&units).map_err(|_| ClipboardError::InvalidUtf16)?;
    Ok(normalize_lf(&decoded))
}

/// Windows-1252 high byte mapping (`0x80..=0x9F`).
const CP1252_HIGH: [char; 32] = [
    '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}', '\u{02C6}',
    '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}', '\u{0090}', '\u{2018}',
    '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}', '\u{02DC}', '\u{2122}', '\u{0161}',
    '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
];

/// Encode UTF-8 text as Windows `CF_TEXT` (CP1252, CRLF, trailing NUL).
pub fn encode_cf_text(utf8: &str) -> Vec<u8> {
    let crlf = normalize_crlf(utf8);
    let mut out = Vec::with_capacity(crlf.len() + 1);
    for ch in crlf.chars() {
        let code = ch as u32;
        if code <= 0x7F || (0xA0..=0xFF).contains(&code) {
            out.push(code as u8);
        } else if let Some(idx) = CP1252_HIGH.iter().position(|&c| c == ch) {
            out.push(0x80 + idx as u8);
        } else {
            out.push(b'?');
        }
    }
    out.push(0);
    out
}

/// Decode Windows `CF_TEXT` (CP1252, optional trailing NUL) to LF UTF-8.
pub fn decode_cf_text(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len());
    for &b in bytes {
        if b == 0 {
            break;
        }
        if (0x80..=0x9F).contains(&b) {
            s.push(CP1252_HIGH[(b - 0x80) as usize]);
        } else {
            s.push(b as char);
        }
    }
    normalize_lf(&s)
}

// ---------------------------------------------------------------------------
// CF_HTML codec (Windows "HTML Format" Version:0.9)
// ---------------------------------------------------------------------------

/// Encode an HTML fragment using Windows `CF_HTML` `Version:0.9` framing with
/// exact 10-digit byte offsets.
pub fn encode_cf_html(fragment: &str) -> Vec<u8> {
    let frag = normalize_crlf(fragment);
    let prefix = "<html><body><!--StartFragment-->";
    let suffix = "<!--EndFragment--></body></html>";

    let header_len = "Version:0.9\r\n\
                      StartHTML:0000000000\r\n\
                      EndHTML:0000000000\r\n\
                      StartFragment:0000000000\r\n\
                      EndFragment:0000000000\r\n"
        .len();

    let start_html = header_len;
    let start_fragment = start_html + prefix.len();
    let end_fragment = start_fragment + frag.len();
    let end_html = end_fragment + suffix.len();

    let out = format!(
        "Version:0.9\r\n\
         StartHTML:{start_html:010}\r\n\
         EndHTML:{end_html:010}\r\n\
         StartFragment:{start_fragment:010}\r\n\
         EndFragment:{end_fragment:010}\r\n\
         {prefix}{frag}{suffix}"
    );
    out.into_bytes()
}

/// Decode Windows `CF_HTML` framed bytes back into an LF-normalized HTML fragment.
pub fn decode_cf_html(bytes: &[u8]) -> Result<String, ClipboardError> {
    let text = core::str::from_utf8(bytes).map_err(|_| ClipboardError::InvalidUtf8)?;
    let mut start_html: Option<usize> = None;
    let mut end_html: Option<usize> = None;
    let mut start_fragment: Option<usize> = None;
    let mut end_fragment: Option<usize> = None;

    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            break;
        }
        let Some((key, val)) = line.split_once(':') else {
            break;
        };
        let key_lower = key.trim().to_ascii_lowercase();
        let val_trim = val.trim();
        match key_lower.as_str() {
            "version" => {
                if val_trim.is_empty() {
                    return Err(ClipboardError::InvalidHtmlFormat);
                }
            }
            "starthtml" => {
                start_html = Some(val_trim.parse::<usize>().map_err(|_| ClipboardError::InvalidHtmlFormat)?);
            }
            "endhtml" => {
                end_html = Some(val_trim.parse::<usize>().map_err(|_| ClipboardError::InvalidHtmlFormat)?);
            }
            "startfragment" => {
                start_fragment = Some(val_trim.parse::<usize>().map_err(|_| ClipboardError::InvalidHtmlFormat)?);
            }
            "endfragment" => {
                end_fragment = Some(val_trim.parse::<usize>().map_err(|_| ClipboardError::InvalidHtmlFormat)?);
            }
            _ => {}
        }
    }

    let (start, end) = match (start_fragment, end_fragment, start_html, end_html) {
        (Some(sf), Some(ef), _, _) => (sf, ef),
        (_, _, Some(sh), Some(eh)) => (sh, eh),
        _ => return Err(ClipboardError::InvalidHtmlFormat),
    };

    if start > end || end > bytes.len() {
        return Err(ClipboardError::InvalidHtmlFormat);
    }
    let slice = core::str::from_utf8(&bytes[start..end]).map_err(|_| ClipboardError::InvalidHtmlFormat)?;
    Ok(normalize_lf(slice))
}

// ---------------------------------------------------------------------------
// CF_DIB / CF_DIBV5 <-> RGBA8
// ---------------------------------------------------------------------------

/// Encode an [`ImageRgba`] as a Windows `CF_DIB` (40-byte `BITMAPINFOHEADER`,
/// bottom-up 32-bpp BGRA).
pub fn encode_cf_dib(img: &ImageRgba) -> Result<Vec<u8>, ClipboardError> {
    let pixel_count = check_image_dims(img.width, img.height)?;
    let byte_len = pixel_count.checked_mul(4).ok_or(ClipboardError::ImageTooLarge)?;
    if img.pixels.len() != byte_len {
        return Err(ClipboardError::InvalidDib);
    }

    let mut out = Vec::with_capacity(BITMAPINFOHEADER_SIZE + byte_len);
    out.extend_from_slice(&(BITMAPINFOHEADER_SIZE as u32).to_le_bytes()); // biSize
    out.extend_from_slice(&(img.width as i32).to_le_bytes()); // biWidth
    out.extend_from_slice(&(img.height as i32).to_le_bytes()); // biHeight (>0 bottom-up)
    out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    out.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    out.extend_from_slice(&BI_RGB.to_le_bytes()); // biCompression
    out.extend_from_slice(&(byte_len as u32).to_le_bytes()); // biSizeImage
    out.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    out.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    append_bottom_up_bgra(&mut out, img);
    Ok(out)
}

/// Encode an [`ImageRgba`] as a Windows `CF_DIBV5` (124-byte `BITMAPV5HEADER`,
/// `BI_BITFIELDS` BGRA masks, `LCS_sRGB`, bottom-up 32-bpp BGRA).
pub fn encode_cf_dibv5(img: &ImageRgba) -> Result<Vec<u8>, ClipboardError> {
    let pixel_count = check_image_dims(img.width, img.height)?;
    let byte_len = pixel_count.checked_mul(4).ok_or(ClipboardError::ImageTooLarge)?;
    if img.pixels.len() != byte_len {
        return Err(ClipboardError::InvalidDib);
    }

    let mut header = [0u8; BITMAPV5HEADER_SIZE];
    header[0..4].copy_from_slice(&(BITMAPV5HEADER_SIZE as u32).to_le_bytes());
    header[4..8].copy_from_slice(&(img.width as i32).to_le_bytes());
    header[8..12].copy_from_slice(&(img.height as i32).to_le_bytes());
    header[12..14].copy_from_slice(&1u16.to_le_bytes());
    header[14..16].copy_from_slice(&32u16.to_le_bytes());
    header[16..20].copy_from_slice(&BI_BITFIELDS.to_le_bytes());
    header[20..24].copy_from_slice(&(byte_len as u32).to_le_bytes());
    // RGBA channel bitmasks in BGRA memory order (little-endian u32).
    header[40..44].copy_from_slice(&0x00FF_0000u32.to_le_bytes()); // Red
    header[44..48].copy_from_slice(&0x0000_FF00u32.to_le_bytes()); // Green
    header[48..52].copy_from_slice(&0x0000_00FFu32.to_le_bytes()); // Blue
    header[52..56].copy_from_slice(&0xFF00_0000u32.to_le_bytes()); // Alpha
    header[56..60].copy_from_slice(&LCS_SRGB.to_le_bytes());
    header[108..112].copy_from_slice(&LCS_GM_IMAGES.to_le_bytes());

    let mut out = Vec::with_capacity(BITMAPV5HEADER_SIZE + byte_len);
    out.extend_from_slice(&header);
    append_bottom_up_bgra(&mut out, img);
    Ok(out)
}

fn append_bottom_up_bgra(out: &mut Vec<u8>, img: &ImageRgba) {
    let row_bytes = img.width as usize * 4;
    for y in (0..img.height as usize).rev() {
        let row = &img.pixels[y * row_bytes..(y + 1) * row_bytes];
        for px in row.chunks_exact(4) {
            out.push(px[2]); // B
            out.push(px[1]); // G
            out.push(px[0]); // R
            out.push(px[3]); // A
        }
    }
}

/// Decode a Windows `CF_DIB` or `CF_DIBV5` (32-bpp BGRA or 24-bpp BGR,
/// bottom-up or top-down) into a top-down [`ImageRgba`].
pub fn decode_cf_dib(bytes: &[u8]) -> Result<ImageRgba, ClipboardError> {
    if bytes.len() < BITMAPINFOHEADER_SIZE {
        return Err(ClipboardError::InvalidDib);
    }
    let header_size = rd_u32_le(bytes, 0)? as usize;
    if header_size < BITMAPINFOHEADER_SIZE || bytes.len() < header_size {
        return Err(ClipboardError::InvalidDib);
    }
    let width_i = rd_u32_le(bytes, 4)? as i32;
    let height_i = rd_u32_le(bytes, 8)? as i32;
    let bpp = rd_u16_le(bytes, 14)?;
    let compression = rd_u32_le(bytes, 16)?;
    let clr_used = rd_u32_le(bytes, 32)?;

    if width_i <= 0 || height_i == 0 {
        return Err(ClipboardError::InvalidDib);
    }
    let width = width_i as u32;
    let top_down = height_i < 0;
    let height = height_i.unsigned_abs();
    let pixel_count = check_image_dims(width, height)?;

    if !matches!(bpp, 24 | 32) || !matches!(compression, BI_RGB | BI_BITFIELDS) {
        return Err(ClipboardError::InvalidDib);
    }

    let masks_len = if header_size == BITMAPINFOHEADER_SIZE && compression == BI_BITFIELDS { 12 } else { 0 };
    let palette_len = if header_size == BITMAPINFOHEADER_SIZE && compression == BI_RGB {
        (clr_used as usize).checked_mul(4).ok_or(ClipboardError::InvalidDib)?
    } else {
        0
    };
    let bits_offset = header_size
        .checked_add(masks_len)
        .and_then(|v| v.checked_add(palette_len))
        .ok_or(ClipboardError::InvalidDib)?;

    let stride = (width as usize)
        .checked_mul(usize::from(bpp))
        .ok_or(ClipboardError::ImageTooLarge)?
        .div_ceil(32)
        .checked_mul(4)
        .ok_or(ClipboardError::ImageTooLarge)?;
    let needed = stride
        .checked_mul(height as usize)
        .and_then(|v| v.checked_add(bits_offset))
        .ok_or(ClipboardError::ImageTooLarge)?;
    if bytes.len() < needed {
        return Err(ClipboardError::InvalidDib);
    }

    let mut rgba = vec![0u8; pixel_count * 4];
    let dst_row = width as usize * 4;
    for row in 0..height as usize {
        let src_y = if top_down { row } else { height as usize - 1 - row };
        let src = &bytes[bits_offset + src_y * stride..bits_offset + src_y * stride + stride];
        let dst = &mut rgba[row * dst_row..(row + 1) * dst_row];
        if bpp == 32 {
            for x in 0..width as usize {
                let s = x * 4;
                let d = x * 4;
                dst[d] = src[s + 2]; // R
                dst[d + 1] = src[s + 1]; // G
                dst[d + 2] = src[s]; // B
                dst[d + 3] = src[s + 3]; // A
            }
        } else {
            for x in 0..width as usize {
                let s = x * 3;
                let d = x * 4;
                dst[d] = src[s + 2]; // R
                dst[d + 1] = src[s + 1]; // G
                dst[d + 2] = src[s]; // B
                dst[d + 3] = 255; // Opaque A
            }
        }
    }

    Ok(ImageRgba { width, height, pixels: rgba })
}

// ---------------------------------------------------------------------------
// PNG codec (uses poly-png for decoding and CRC-32; stored DEFLATE encoder)
// ---------------------------------------------------------------------------

/// Decode PNG bytes into a top-down [`ImageRgba`] using `poly-png`.
pub fn decode_png(bytes: &[u8]) -> Result<ImageRgba, ClipboardError> {
    let img = poly_png::decode(bytes)?;
    let count = check_image_dims(img.width, img.height)?;
    let mut pixels = Vec::with_capacity(count * 4);
    for argb in img.pixels {
        let a = ((argb >> 24) & 0xFF) as u8;
        let r = ((argb >> 16) & 0xFF) as u8;
        let g = ((argb >> 8) & 0xFF) as u8;
        let b = (argb & 0xFF) as u8;
        pixels.extend_from_slice(&[r, g, b, a]);
    }
    Ok(ImageRgba { width: img.width, height: img.height, pixels })
}

/// Encode an [`ImageRgba`] as a valid W3C PNG (color type 6 RGBA, 8-bit,
/// filter 0, RFC 1950 zlib + RFC 1951 stored DEFLATE blocks).
pub fn encode_png(img: &ImageRgba) -> Result<Vec<u8>, ClipboardError> {
    let pixel_count = check_image_dims(img.width, img.height)?;
    if img.pixels.len() != pixel_count * 4 {
        return Err(ClipboardError::InvalidDib);
    }

    let row_bytes = img.width as usize * 4;
    let mut raw = Vec::with_capacity((row_bytes + 1) * img.height as usize);
    for y in 0..img.height as usize {
        raw.push(0); // Filter type 0 (None).
        raw.extend_from_slice(&img.pixels[y * row_bytes..(y + 1) * row_bytes]);
    }

    let zlib = zlib_stored(&raw);
    let mut out = Vec::with_capacity(8 + 25 + 12 + zlib.len() + 12);
    out.extend_from_slice(&poly_png::SIGNATURE);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&img.width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&img.height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // RGBA
    ihdr[10] = 0; // compression method: deflate
    ihdr[11] = 0; // filter method: adaptive
    ihdr[12] = 0; // interlace: none
    write_png_chunk(&mut out, *b"IHDR", &ihdr);
    write_png_chunk(&mut out, *b"IDAT", &zlib);
    write_png_chunk(&mut out, *b"IEND", &[]);
    Ok(out)
}

fn write_png_chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let crc = poly_png::crc32(&[&kind, data]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Wrap `raw` in an RFC 1950 zlib stream using RFC 1951 uncompressed blocks.
fn zlib_stored(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + (raw.len() / 65535 + 1) * 5 + 6);
    out.extend_from_slice(&[0x78, 0x01]); // CMF=8/32K, FLG valid (0x7801 % 31 == 0)

    if raw.is_empty() {
        out.push(0x01); // BFINAL=1, BTYPE=00
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    } else {
        let mut offset = 0;
        while offset < raw.len() {
            let chunk_len = (raw.len() - offset).min(65535);
            let is_last = offset + chunk_len == raw.len();
            out.push(if is_last { 0x01 } else { 0x00 });
            let len16 = chunk_len as u16;
            out.extend_from_slice(&len16.to_le_bytes());
            out.extend_from_slice(&(!len16).to_le_bytes());
            out.extend_from_slice(&raw[offset..offset + chunk_len]);
            offset += chunk_len;
        }
    }

    let adler = adler32(raw);
    out.extend_from_slice(&adler.to_be_bytes());
    out
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in data {
        s1 = (s1 + u32::from(b)) % MOD_ADLER;
        s2 = (s2 + s1) % MOD_ADLER;
    }
    (s2 << 16) | s1
}

// ---------------------------------------------------------------------------
// Baseline uncompressed RGBA TIFF 6.0 codec (macOS `public.tiff`)
// ---------------------------------------------------------------------------

/// Encode an [`ImageRgba`] as a baseline uncompressed little-endian RGBA TIFF 6.0.
pub fn encode_tiff(img: &ImageRgba) -> Result<Vec<u8>, ClipboardError> {
    let pixel_count = check_image_dims(img.width, img.height)?;
    if img.pixels.len() != pixel_count * 4 {
        return Err(ClipboardError::InvalidDib);
    }
    // Layout: 8-byte header | IFD (2 + 10*12 + 4 = 126 bytes) | BitsPerSample[4] (8 bytes) | pixels
    let ifd_offset = 8u32;
    let bps_offset = ifd_offset + 2 + 10 * 12 + 4;
    let strip_offset = bps_offset + 8;
    let strip_bytes = img.pixels.len() as u32;

    let mut out = Vec::with_capacity(strip_offset as usize + img.pixels.len());
    out.extend_from_slice(b"II"); // little-endian
    out.extend_from_slice(&42u16.to_le_bytes()); // magic
    out.extend_from_slice(&ifd_offset.to_le_bytes());

    out.extend_from_slice(&10u16.to_le_bytes()); // entry count
    write_ifd_entry(&mut out, 256, 4, 1, img.width); // ImageWidth
    write_ifd_entry(&mut out, 257, 4, 1, img.height); // ImageLength
    write_ifd_entry(&mut out, 258, 3, 4, bps_offset); // BitsPerSample
    write_ifd_entry(&mut out, 259, 3, 1, 1); // Compression = None
    write_ifd_entry(&mut out, 262, 3, 1, 2); // PhotometricInterpretation = RGB
    write_ifd_entry(&mut out, 273, 4, 1, strip_offset); // StripOffsets
    write_ifd_entry(&mut out, 277, 3, 1, 4); // SamplesPerPixel = 4
    write_ifd_entry(&mut out, 278, 4, 1, img.height); // RowsPerStrip
    write_ifd_entry(&mut out, 279, 4, 1, strip_bytes); // StripByteCounts
    write_ifd_entry(&mut out, 338, 3, 1, 2); // ExtraSamples = unassociated alpha
    out.extend_from_slice(&0u32.to_le_bytes()); // next IFD offset = 0

    for _ in 0..4 {
        out.extend_from_slice(&8u16.to_le_bytes());
    }
    out.extend_from_slice(&img.pixels);
    Ok(out)
}

fn write_ifd_entry(out: &mut Vec<u8>, tag: u16, field_type: u16, count: u32, value: u32) {
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&field_type.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&value.to_le_bytes());
}

/// Decode a baseline uncompressed little-endian RGB/RGBA TIFF 6.0.
pub fn decode_tiff(bytes: &[u8]) -> Result<ImageRgba, ClipboardError> {
    if bytes.len() < 8 || &bytes[0..2] != b"II" || rd_u16_le(bytes, 2)? != 42 {
        return Err(ClipboardError::InvalidTiff);
    }
    let ifd = rd_u32_le(bytes, 4)? as usize;
    let count = rd_u16_le(bytes, ifd)? as usize;
    let mut width = None;
    let mut height = None;
    let mut compression = 1u32;
    let mut strip_offset = None;
    let mut samples = 4u32;
    let mut strip_bytes = None;

    for i in 0..count {
        let base = ifd + 2 + i * 12;
        if base + 12 > bytes.len() {
            return Err(ClipboardError::InvalidTiff);
        }
        let tag = rd_u16_le(bytes, base)?;
        let ftype = rd_u16_le(bytes, base + 2)?;
        let val = if ftype == 3 { u32::from(rd_u16_le(bytes, base + 8)?) } else { rd_u32_le(bytes, base + 8)? };
        match tag {
            256 => width = Some(val),
            257 => height = Some(val),
            259 => compression = val,
            273 => strip_offset = Some(val as usize),
            277 => samples = val,
            279 => strip_bytes = Some(val as usize),
            _ => {}
        }
    }

    let (Some(w), Some(h), Some(off), Some(len)) = (width, height, strip_offset, strip_bytes) else {
        return Err(ClipboardError::InvalidTiff);
    };
    if compression != 1 || !matches!(samples, 3 | 4) {
        return Err(ClipboardError::InvalidTiff);
    }
    let pixel_count = check_image_dims(w, h)?;
    let expected = pixel_count.checked_mul(samples as usize).ok_or(ClipboardError::InvalidTiff)?;
    if len < expected || off.checked_add(expected).is_none_or(|e| e > bytes.len()) {
        return Err(ClipboardError::InvalidTiff);
    }
    let src = &bytes[off..off + expected];
    let pixels = if samples == 4 {
        src.to_vec()
    } else {
        let mut out = Vec::with_capacity(pixel_count * 4);
        for rgb in src.chunks_exact(3) {
            out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        out
    };
    Ok(ImageRgba { width: w, height: h, pixels })
}

// ---------------------------------------------------------------------------
// File list codecs (`CF_HDROP`, `text/uri-list`, `public.file-url`)
// ---------------------------------------------------------------------------

/// Encode canonical POSIX paths into a Windows `CF_HDROP` (`DROPFILES` +
/// double-NUL UTF-16LE list of Windows-translated paths).
pub fn encode_cf_hdrop(canonical_paths: &[String], home: &HomeConfig) -> Result<Vec<u8>, PathError> {
    let mut out = Vec::with_capacity(DROPFILES_SIZE + canonical_paths.len() * 64);
    out.extend_from_slice(&(DROPFILES_SIZE as u32).to_le_bytes()); // pFiles
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.x
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.y
    out.extend_from_slice(&0u32.to_le_bytes()); // fNC
    out.extend_from_slice(&1u32.to_le_bytes()); // fWide = TRUE (UTF-16LE)

    for path in canonical_paths {
        let win_path = home.from_canonical(path, World::Windows)?;
        for unit in win_path.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes()); // double-NUL terminator
    Ok(out)
}

/// Decode a Windows `CF_HDROP` buffer (`fWide == 1` UTF-16LE or `fWide == 0`
/// ANSI) into canonical POSIX paths.
pub fn decode_cf_hdrop(bytes: &[u8], home: &HomeConfig) -> Result<Vec<String>, ClipboardError> {
    if bytes.len() < DROPFILES_SIZE {
        return Err(ClipboardError::InvalidHdrop);
    }
    let p_files = rd_u32_le(bytes, 0).map_err(|_| ClipboardError::InvalidHdrop)? as usize;
    let f_wide = rd_u32_le(bytes, 16).map_err(|_| ClipboardError::InvalidHdrop)? != 0;
    if p_files < DROPFILES_SIZE || p_files >= bytes.len() {
        return Err(ClipboardError::InvalidHdrop);
    }

    let list = &bytes[p_files..];
    let mut out = Vec::new();
    if f_wide {
        if !list.len().is_multiple_of(2) {
            return Err(ClipboardError::InvalidHdrop);
        }
        let mut units = Vec::new();
        for chunk in list.chunks_exact(2) {
            let u = u16::from_le_bytes([chunk[0], chunk[1]]);
            if u == 0 {
                if units.is_empty() {
                    break;
                }
                let win_path = String::from_utf16(&units).map_err(|_| ClipboardError::InvalidUtf16)?;
                out.push(home.to_canonical(&win_path, World::Windows)?);
                units.clear();
            } else {
                units.push(u);
            }
        }
    } else {
        let mut cur = Vec::new();
        for &b in list {
            if b == 0 {
                if cur.is_empty() {
                    break;
                }
                let win_path = decode_cf_text(&cur);
                out.push(home.to_canonical(&win_path, World::Windows)?);
                cur.clear();
            } else {
                cur.push(b);
            }
        }
    }
    Ok(out)
}

/// Encode canonical POSIX paths as an RFC 2483 `text/uri-list` (CRLF-delimited
/// `file://` URIs formatted for `target`).
pub fn encode_uri_list(canonical_paths: &[String], home: &HomeConfig, target: World) -> Result<Vec<u8>, PathError> {
    let mut out = String::new();
    for path in canonical_paths {
        let uri = home.to_file_uri(path, World::Linux, target)?;
        out.push_str(&uri);
        out.push_str("\r\n");
    }
    Ok(out.into_bytes())
}

/// Encode canonical POSIX paths as macOS `public.file-url` (`file:///Users/...`).
/// A single file emits no trailing newline; multiple files are LF-separated.
pub fn encode_mac_file_urls(canonical_paths: &[String], home: &HomeConfig) -> Result<Vec<u8>, PathError> {
    let mut out = String::new();
    for (idx, path) in canonical_paths.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let uri = home.to_file_uri(path, World::Linux, World::MacOs)?;
        out.push_str(&uri);
    }
    Ok(out.into_bytes())
}

/// Decode an RFC 2483 `text/uri-list` or macOS `public.file-url` payload into
/// canonical POSIX paths.
pub fn decode_uri_list(bytes: &[u8], home: &HomeConfig, source: World) -> Result<Vec<String>, ClipboardError> {
    let text = core::str::from_utf8(bytes).map_err(|_| ClipboardError::InvalidUtf8)?;
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        out.push(home.from_file_uri(trimmed, source)?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn check_image_dims(width: u32, height: u32) -> Result<usize, ClipboardError> {
    if width == 0 || height == 0 {
        return Err(ClipboardError::ImageTooLarge);
    }
    let count = (width as usize).checked_mul(height as usize).ok_or(ClipboardError::ImageTooLarge)?;
    if count > MAX_IMAGE_PIXELS {
        return Err(ClipboardError::ImageTooLarge);
    }
    Ok(count)
}

fn rd_u16_le(bytes: &[u8], at: usize) -> Result<u16, ClipboardError> {
    let s = bytes.get(at..at + 2).ok_or(ClipboardError::InvalidDib)?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn rd_u32_le(bytes: &[u8], at: usize) -> Result<u32, ClipboardError> {
    let s = bytes.get(at..at + 4).ok_or(ClipboardError::InvalidDib)?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> HomeConfig {
        HomeConfig::new("alice")
    }

    #[test]
    fn text_round_trip_all_worlds_with_crlf_and_unicode() {
        let mut hub = ClipboardHub::new(home());
        let src = "Hello, 世界!\nSecond line\n";
        let gen1 = hub.set_format(World::Linux, ClipboardFormat::LinuxUtf8Text, src.as_bytes()).unwrap();
        assert_eq!(gen1, 1);

        let win_bytes = hub.get_format(ClipboardFormat::WinUnicodeText).unwrap();
        // Verify trailing NUL UTF-16LE and CRLF inside.
        assert!(win_bytes.ends_with(&[0, 0]));
        let decoded_win = decode_cf_unicodetext(&win_bytes).unwrap();
        assert_eq!(decoded_win, src);
        let raw_units: Vec<u16> = win_bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let raw_str = String::from_utf16(&raw_units[..raw_units.len() - 1]).unwrap();
        assert_eq!(raw_str, "Hello, 世界!\r\nSecond line\r\n");

        let mac_bytes = hub.get_format(ClipboardFormat::MacUtf8Text).unwrap();
        assert_eq!(core::str::from_utf8(&mac_bytes).unwrap(), src);

        // Now write from Windows and read on Linux/macOS.
        let gen2 = hub
            .set_format(World::Windows, ClipboardFormat::WinUnicodeText, &encode_cf_unicodetext("Alpha\r\nBeta"))
            .unwrap();
        assert_eq!(gen2, 2);
        assert_eq!(hub.owner(), Some(World::Windows));
        assert_eq!(String::from_utf8(hub.get_format(ClipboardFormat::LinuxUtf8Text).unwrap()).unwrap(), "Alpha\nBeta");
        assert_eq!(String::from_utf8(hub.get_format(ClipboardFormat::MacUtf8Text).unwrap()).unwrap(), "Alpha\nBeta");

        // CP1252 CF_TEXT round-trip.
        let cp = encode_cf_text("café — €10\n");
        assert_eq!(decode_cf_text(&cp), "café — €10\n");
    }

    #[test]
    fn cf_html_framing_exact_offsets_and_round_trip() {
        let mut hub = ClipboardHub::new(home());
        let fragment = "<b>Poly</b> — naïve café";
        hub.set_format(World::Linux, ClipboardFormat::LinuxHtml, fragment.as_bytes()).unwrap();

        let win_html = hub.get_format(ClipboardFormat::WinHtml).unwrap();
        let text = core::str::from_utf8(&win_html).unwrap();
        assert!(text.starts_with("Version:0.9\r\nStartHTML:"));
        assert!(text.contains("<!--StartFragment-->"));
        assert!(text.contains("<!--EndFragment-->"));
        assert_eq!(decode_cf_html(&win_html).unwrap(), fragment);

        // Parse back through hub from Windows -> macOS.
        hub.set_format(World::Windows, ClipboardFormat::WinHtml, &win_html).unwrap();
        let mac_html = hub.get_format(ClipboardFormat::MacHtml).unwrap();
        assert_eq!(core::str::from_utf8(&mac_html).unwrap(), fragment);

        // Malformed offsets rejected cleanly.
        assert_eq!(
            decode_cf_html(b"Version:0.9\r\nStartFragment:99\r\nEndFragment:10\r\n"),
            Err(ClipboardError::InvalidHtmlFormat)
        );
    }

    #[test]
    fn image_round_trip_dib_dibv5_png_tiff() {
        let img = ImageRgba::new(
            2,
            2,
            vec![
                255, 0, 0, 255, // top-left: red
                0, 255, 0, 128, // top-right: semi-green
                0, 0, 255, 255, // bottom-left: blue
                255, 255, 0, 64, // bottom-right: translucent yellow
            ],
        )
        .unwrap();

        let mut hub = ClipboardHub::new(home());
        let dib = encode_cf_dib(&img).unwrap();
        // Verify bottom-up BGRA first pixel is bottom-left (blue: B=255, G=0, R=0, A=255).
        assert_eq!(&dib[40..44], &[255, 0, 0, 255]);
        // Verify last pixel is top-right (semi-green: B=0, G=255, R=0, A=128).
        assert_eq!(&dib[dib.len() - 4..], &[0, 255, 0, 128]);

        hub.set_format(World::Windows, ClipboardFormat::WinDib, &dib).unwrap();

        // DIB -> PNG -> decode back with poly-png.
        let png = hub.get_format(ClipboardFormat::LinuxPng).unwrap();
        assert_eq!(decode_png(&png).unwrap(), img);

        // DIB -> DIBV5 -> decode back.
        let dibv5 = hub.get_format(ClipboardFormat::WinDibV5).unwrap();
        assert_eq!(rd_u32_le(&dibv5, 0).unwrap(), 124);
        assert_eq!(decode_cf_dib(&dibv5).unwrap(), img);

        // DIB -> macOS TIFF -> decode back.
        let tiff = hub.get_format(ClipboardFormat::MacTiff).unwrap();
        assert_eq!(decode_tiff(&tiff).unwrap(), img);

        // Paste PNG from Linux, read CF_DIB on Windows.
        hub.set_format(World::Linux, ClipboardFormat::LinuxPng, &png).unwrap();
        let dib2 = hub.get_format(ClipboardFormat::WinDib).unwrap();
        assert_eq!(dib2, dib);
    }

    #[test]
    fn files_round_trip_hdrop_uri_list_and_mac_file_url() {
        let mut hub = ClipboardHub::new(home());
        let uri_list = b"# comment line\r\nfile:///home/alice/Documents/report%201.pdf\r\nfile:///tmp/scratch.txt\r\n";
        hub.set_format(World::Linux, ClipboardFormat::LinuxUriList, uri_list).unwrap();

        // Read on Windows as CF_HDROP.
        let hdrop = hub.get_format(ClipboardFormat::WinHdrop).unwrap();
        assert_eq!(rd_u32_le(&hdrop, 0).unwrap(), 20);
        assert_eq!(rd_u32_le(&hdrop, 16).unwrap(), 1);
        let decoded_hdrop = decode_cf_hdrop(&hdrop, &home()).unwrap();
        assert_eq!(decoded_hdrop, vec!["/home/alice/Documents/report 1.pdf", "/tmp/scratch.txt"]);

        // Read on macOS as public.file-url.
        let mac_urls = String::from_utf8(hub.get_format(ClipboardFormat::MacFileUrl).unwrap()).unwrap();
        assert_eq!(mac_urls, "file:///Users/alice/Documents/report%201.pdf\nfile:///private/tmp/scratch.txt");

        // Paste back from Windows CF_HDROP -> Linux text/uri-list.
        hub.set_format(World::Windows, ClipboardFormat::WinHdrop, &hdrop).unwrap();
        let out_uri_list = String::from_utf8(hub.get_format(ClipboardFormat::LinuxUriList).unwrap()).unwrap();
        assert_eq!(out_uri_list, "file:///home/alice/Documents/report%201.pdf\r\nfile:///tmp/scratch.txt\r\n");

        // Verify per-world filtering.
        assert_eq!(hub.offered_for_world(World::Linux), vec![ClipboardFormat::LinuxUriList]);
        assert_eq!(hub.offered_for_world(World::Windows), vec![ClipboardFormat::WinHdrop]);
        assert_eq!(hub.offered_for_world(World::MacOs), vec![ClipboardFormat::MacFileUrl]);
    }

    #[test]
    fn dib_24bpp_and_top_down_supported() {
        // 2x1 24-bpp top-down (height = -1), 4-byte padded row (6 bytes -> 8 bytes stride).
        let mut dib = vec![0u8; 40 + 8];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&2i32.to_le_bytes());
        dib[8..12].copy_from_slice(&(-1i32).to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&24u16.to_le_bytes());
        // Pixel 0: BGR (10, 20, 30) -> RGB (30, 20, 10)
        dib[40..43].copy_from_slice(&[10, 20, 30]);
        // Pixel 1: BGR (40, 50, 60) -> RGB (60, 50, 40)
        dib[43..46].copy_from_slice(&[40, 50, 60]);

        let img = decode_cf_dib(&dib).unwrap();
        assert_eq!(img.width, 2);
        assert_eq!(img.height, 1);
        assert_eq!(img.pixels, vec![30, 20, 10, 255, 60, 50, 40, 255]);
    }
}
