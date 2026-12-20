//! Our `winhttp.dll` (ADR 0095): plain HTTP/1.1 requests, synchronously,
//! over our `ws2_32` (the shared work in `poly-win32-inet`, the HTTP in
//! the host-tested `poly-http`). Learn's page of each function is the
//! reference; what Poly does not do yet fails plainly: the asynchronous
//! mode (`WINHTTP_FLAG_ASYNC`: `ERROR_NOT_SUPPORTED`), `https`
//! (`WINHTTP_FLAG_SECURE`: `ERROR_WINHTTP_SECURE_FAILURE` when the request
//! is sent), proxies (ignored: requests go to the server).

#![no_std]
#![allow(clippy::missing_safety_doc)]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use poly_http::compress::{self, ContentEncoding};
use poly_http::consts::*;
use poly_http::date::{self, DateTime};
use poly_http::options::{self, Kind, Options};
use poly_http::query;
use poly_http::request;
use poly_win32_inet::{self as inet, Connect, Handle, Object, Request, Session, fail};
use poly_win32_rt as _;

const MAX_DECOMPRESSED_BYTES: usize = 64 * 1024 * 1024;
/// Per-handle decompressed body buffers when `WINHTTP_OPTION_DECOMPRESSION` is active.
static DECODED: inet::Lock<Vec<(Handle, Vec<u8>, usize)>> = inet::Lock::new(Vec::new());

const TRUE: i32 = 1;

fn ret(r: Result<(), u32>) -> i32 {
    match r {
        Ok(()) => TRUE,
        Err(e) => fail(e),
    }
}

fn ret_handle(r: Result<Handle, u32>) -> Handle {
    r.unwrap_or_else(|e| {
        fail(e);
        0
    })
}

/// `WinHttpOpen`: a session with its user agent.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpOpen(
    agent: *const u16,
    _access: u32,
    _proxy: *const u16,
    _bypass: *const u16,
    flags: u32,
) -> Handle {
    if flags & WINHTTP_FLAG_ASYNC != 0 {
        fail(ERROR_NOT_SUPPORTED);
        return 0;
    }
    // SAFETY: the caller's string.
    let agent = unsafe { inet::wstr(agent) };
    inet::new_handle(Object::Session(Session { agent, ..Session::default() }))
}

/// `WinHttpConnect`: the server's name and port (`INTERNET_DEFAULT_PORT`:
/// 80).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpConnect(session: Handle, server: *const u16, port: u16, _reserved: u32) -> Handle {
    // SAFETY: the caller's string.
    let Some(host) = (unsafe { inet::wstr(server) }).filter(|h| !h.is_empty()) else {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let port = if port == INTERNET_DEFAULT_PORT { INTERNET_DEFAULT_HTTP_PORT } else { port };
    ret_handle(inet::with_object(session, |o| {
        let s = inet::session_of(o)?.clone();
        Ok(inet::new_handle(Object::Connect(Connect::new(s, host, port))))
    }))
}

/// The object name as a request target (`/` when absent).
pub fn target(object: Option<String>) -> String {
    match object {
        None => String::from("/"),
        Some(o) if o.is_empty() => String::from("/"),
        Some(o) if o.starts_with('/') || o.starts_with('*') || o.contains("://") => o,
        Some(o) => alloc::format!("/{o}"),
    }
}

/// `WinHttpOpenRequest`: the verb (`GET` when null), the object, and
/// `WINHTTP_FLAG_SECURE`. The version, referrer and accept types are
/// ignored (HTTP/1.1 always).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpOpenRequest(
    connect: Handle,
    verb: *const u16,
    object: *const u16,
    _version: *const u16,
    _referrer: *const u16,
    _accept: *const *const u16,
    flags: u32,
) -> Handle {
    // SAFETY: the caller's strings.
    let (verb, object) = unsafe { (inet::wstr(verb), inet::wstr(object)) };
    let verb = verb.filter(|v| !v.is_empty()).unwrap_or_else(|| String::from("GET"));
    ret_handle(inet::with_object(connect, |o| {
        let c = inet::connect_of(o)?;
        let r = Request::new(c, &verb, &target(object), flags & WINHTTP_FLAG_SECURE != 0);
        Ok(inet::new_handle(Object::Request(alloc::boxed::Box::new(r))))
    }))
}

/// `WinHttpAddRequestHeaders`: header lines added (or replacing / coalescing
/// fields of the same name per `WINHTTP_ADDREQ_FLAG_*`).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpAddRequestHeaders(
    req: Handle,
    headers: *const u16,
    len: u32,
    modifiers: u32,
) -> i32 {
    // SAFETY: the caller's string.
    let Some(text) = (unsafe { inet::wstr_len(headers, len) }) else { return fail(ERROR_INVALID_PARAMETER) };
    let Some(fields) = request::parse_lines(&text) else { return fail(ERROR_INVALID_PARAMETER) };
    ret(inet::with_object(req, |o| {
        let r = inet::request_of(o)?;
        request::add_with_modifiers(&mut r.headers, fields, modifiers);
        Ok(())
    }))
}

/// `WinHttpSendRequest`: connect and send the head, the optional data,
/// and announce `total` bytes of body (the rest through
/// `WinHttpWriteData`).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpSendRequest(
    req: Handle,
    headers: *const u16,
    len: u32,
    optional: *const u8,
    optional_len: u32,
    total: u32,
    _context: usize,
) -> i32 {
    // SAFETY: the caller's string.
    let extra = match unsafe { inet::wstr_len(headers, len) } {
        None => alloc::vec::Vec::new(),
        Some(t) => match request::parse_lines(&t) {
            Some(f) => f,
            None => return fail(ERROR_INVALID_PARAMETER),
        },
    };
    let body: &[u8] = if optional.is_null() || optional_len == 0 {
        &[]
    } else {
        // SAFETY: `optional_len` bytes of the caller's.
        unsafe { core::slice::from_raw_parts(optional, optional_len as usize) }
    };
    ret(inet::with_object(req, |o| inet::request_of(o)?.send(&extra, body, u64::from(total))))
}

/// `WinHttpWriteData`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpWriteData(req: Handle, buf: *const u8, n: u32, written: *mut u32) -> i32 {
    if buf.is_null() && n > 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: `n` bytes of the caller's.
    let data = if n == 0 { &[][..] } else { unsafe { core::slice::from_raw_parts(buf, n as usize) } };
    ret(inet::with_object(req, |o| {
        let k = inet::request_of(o)?.write(data)?;
        if !written.is_null() {
            // SAFETY: the caller's count.
            unsafe { *written = k as u32 };
        }
        Ok(())
    }))
}

/// `WinHttpReceiveResponse`: wait for the response head, and transparently
/// decompress `gzip`/`deflate` bodies when `WINHTTP_OPTION_DECOMPRESSION`
/// enables the matching coding.
#[unsafe(no_mangle)]
pub extern "system" fn WinHttpReceiveResponse(req: Handle, _reserved: *mut u8) -> i32 {
    ret(inet::with_object(req, |o| {
        let r = inet::request_of(o)?;
        r.receive()?;
        let flags = r.session.options.get(options::OPTION_DECOMPRESSION).unwrap_or(0) as u32;
        if flags != 0 {
            let enc = r.head()?.content_encoding();
            let wanted = (enc == ContentEncoding::Gzip && flags & WINHTTP_DECOMPRESSION_FLAG_GZIP != 0)
                || (enc == ContentEncoding::Deflate && flags & WINHTTP_DECOMPRESSION_FLAG_DEFLATE != 0);
            if wanted {
                let mut raw = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let k = r.read(&mut chunk)?;
                    if k == 0 {
                        break;
                    }
                    if raw.len().saturating_add(k) > MAX_DECOMPRESSED_BYTES {
                        return Err(ERROR_INVALID_SERVER_RESPONSE);
                    }
                    raw.extend_from_slice(&chunk[..k]);
                }
                let decoded = compress::decompress(enc, &raw, MAX_DECOMPRESSED_BYTES)
                    .map_err(|_| ERROR_INVALID_SERVER_RESPONSE)?;
                DECODED.with(|list| {
                    list.retain(|(h, _, _)| *h != req);
                    list.push((req, decoded, 0));
                });
            }
        }
        Ok(())
    }))
}

/// `WinHttpQueryHeaders` (`poly_http::query`): the answer in the caller's
/// buffer, `ERROR_INSUFFICIENT_BUFFER` with the size needed,
/// `ERROR_WINHTTP_HEADER_NOT_FOUND`; `*index` advanced for repeated
/// fields. Supports `WINHTTP_QUERY_FLAG_SYSTEMTIME` and
/// `WINHTTP_QUERY_FLAG_REQUEST_HEADERS`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpQueryHeaders(
    req: Handle,
    level: u32,
    name: *const u16,
    buf: *mut u8,
    len: *mut u32,
    index: *mut u32,
) -> i32 {
    // SAFETY: the caller's string and index.
    let (name, start) = unsafe { (inet::wstr(name), if index.is_null() { 0 } else { *index }) };
    ret(inet::with_object(req, |o| {
        let r = inet::request_of(o)?;
        let flags = level & QUERY_MODIFIER_FLAGS_MASK;
        let base = level & !QUERY_MODIFIER_FLAGS_MASK;
        let next = if flags & QUERY_FLAG_SYSTEMTIME != 0 {
            if len.is_null() {
                return Err(ERROR_INVALID_PARAMETER);
            }
            let (dt, nxt) = query::query_systemtime(r.head()?, level, name.as_deref(), start)?;
            let st = SystemTime {
                year: dt.year,
                month: dt.month,
                day_of_week: dt.day_of_week,
                day: dt.day,
                hour: dt.hour,
                minute: dt.minute,
                second: dt.second,
                milliseconds: dt.millis,
            };
            let need = core::mem::size_of::<SystemTime>() as u32;
            // SAFETY: the caller's length pointer.
            let room = unsafe { len.read_unaligned() };
            if buf.is_null() || room < need {
                // SAFETY: as above.
                unsafe { len.write_unaligned(need) };
                return Err(ERROR_INSUFFICIENT_BUFFER);
            }
            // SAFETY: the caller's buffer holds `need` bytes.
            unsafe {
                core::ptr::copy_nonoverlapping((&st as *const SystemTime).cast::<u8>(), buf, need as usize);
                len.write_unaligned(need);
            }
            nxt
        } else if flags & QUERY_FLAG_REQUEST_HEADERS != 0 || base == QUERY_REQUEST_METHOD {
            let (answer, nxt) = query::query_request(&r.verb, &r.headers, level, name.as_deref(), start)?;
            // SAFETY: the caller's buffer and length.
            unsafe { inet::put_answer(&answer, buf, len)? };
            nxt
        } else {
            let (answer, nxt) = r.query(level, name.as_deref(), start)?;
            // SAFETY: the caller's buffer and length.
            unsafe { inet::put_answer(&answer, buf, len)? };
            nxt
        };
        if !index.is_null() {
            // SAFETY: the caller's index.
            unsafe { *index = next };
        }
        Ok(())
    }))
}

/// `WinHttpQueryDataAvailable`: body bytes readable now, waiting for some
/// if none (0 at the end).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpQueryDataAvailable(req: Handle, n: *mut u32) -> i32 {
    let buffered =
        DECODED.with(|list| list.iter().find(|(h, _, _)| *h == req).map(|(_, d, pos)| d.len().saturating_sub(*pos)));
    if let Some(k) = buffered {
        if !n.is_null() {
            // SAFETY: the caller's count.
            unsafe { *n = k.min(u32::MAX as usize) as u32 };
        }
        return TRUE;
    }
    ret(inet::with_object(req, |o| {
        let k = inet::request_of(o)?.available()?;
        if !n.is_null() {
            // SAFETY: the caller's count.
            unsafe { *n = k.min(u32::MAX as usize) as u32 };
        }
        Ok(())
    }))
}

/// `WinHttpReadData`: body bytes (0 read at the end).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpReadData(req: Handle, buf: *mut u8, n: u32, read: *mut u32) -> i32 {
    if read.is_null() || (buf.is_null() && n > 0) {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let buffered = DECODED.with(|list| {
        let entry = list.iter_mut().find(|(h, _, _)| *h == req)?;
        let avail = &entry.1[entry.2..];
        let k = avail.len().min(n as usize);
        if k > 0 {
            // SAFETY: `n` bytes of the caller's buffer.
            unsafe { core::ptr::copy_nonoverlapping(avail.as_ptr(), buf, k) };
            entry.2 += k;
        }
        Some(k)
    });
    if let Some(k) = buffered {
        // SAFETY: the caller's count.
        unsafe { *read = k as u32 };
        return TRUE;
    }
    ret(inet::with_object(req, |o| {
        let r = inet::request_of(o)?;
        // SAFETY: `n` bytes of the caller's.
        let out = if n == 0 { &mut [][..] } else { unsafe { core::slice::from_raw_parts_mut(buf, n as usize) } };
        let k = r.read(out)?;
        // SAFETY: the caller's count.
        unsafe { *read = k as u32 };
        Ok(())
    }))
}

/// `WinHttpSetTimeouts`: the receive timeout is kept (on a session for
/// its new requests, on a request for itself before it is sent); the
/// others are accepted.
#[unsafe(no_mangle)]
pub extern "system" fn WinHttpSetTimeouts(h: Handle, resolve: i32, connect: i32, send: i32, receive: i32) -> i32 {
    if [resolve, connect, send, receive].iter().any(|&t| t < -1) {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let ms = if receive <= 0 { 0 } else { receive as u32 };
    ret(inet::with_object(h, |o| {
        let s = match o {
            Object::Session(s) => s,
            Object::Request(r) => &mut r.session,
            Object::Connect(_) => return Err(ERROR_INCORRECT_HANDLE_TYPE),
        };
        s.timeout_ms = ms;
        for (option, t) in [
            (options::OPTION_RESOLVE_TIMEOUT, resolve),
            (options::OPTION_CONNECT_TIMEOUT, connect),
            (options::OPTION_SEND_TIMEOUT, send),
            (options::OPTION_RECEIVE_TIMEOUT, receive),
        ] {
            let _ = s.options.set(Kind::Session, option, Some(&(t as u32).to_le_bytes()), 4);
        }
        Ok(())
    }))
}

/// The kind of a handle's object and the options it reads and writes: a
/// session's and a request's own, a connection's own (its requests start
/// from the session's).
fn options_of(o: &mut Object) -> (Kind, &mut Session, Option<&mut Options>) {
    match o {
        Object::Session(s) => (Kind::Session, s, None),
        Object::Connect(c) => (Kind::Connect, &mut c.session, Some(&mut c.own)),
        Object::Request(r) => (Kind::Request, &mut r.session, None),
    }
}

/// Run `f` on the handle's kind, options and (for a request) URL. A NULL
/// handle is `ERROR_WINHTTP_INCORRECT_HANDLE_TYPE` (the sheets of
/// `WinHttpSetOption` and `WinHttpSetStatusCallback`).
fn with_options<R>(
    h: Handle,
    f: impl FnOnce(Kind, &mut Session, &mut Options, Option<String>) -> Result<R, u32>,
) -> Result<R, u32> {
    if h == 0 {
        return Err(ERROR_INCORRECT_HANDLE_TYPE);
    }
    inet::with_object(h, |o| {
        let url = match o {
            Object::Request(r) => Some(request_url(r)),
            _ => None,
        };
        let (kind, session, own) = options_of(o);
        match own {
            Some(own) => f(kind, session, own, url),
            None => {
                let mut opts = core::mem::take(&mut session.options);
                let r = f(kind, session, &mut opts, url);
                session.options = opts;
                r
            }
        }
    })
}

/// A request's URL as `WINHTTP_OPTION_URL` reads it: the scheme, the
/// server, the port when it is not the scheme's, the object.
fn request_url(r: &inet::Request) -> String {
    let (scheme, default) =
        if r.secure { ("https", INTERNET_DEFAULT_HTTPS_PORT) } else { ("http", INTERNET_DEFAULT_HTTP_PORT) };
    if r.port == default {
        alloc::format!("{scheme}://{}{}", r.host, r.path)
    } else {
        alloc::format!("{scheme}://{}:{}{}", r.host, r.port, r.path)
    }
}

/// `WinHttpSetOption` (`poly_http::options`): the option's value from the
/// caller's `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpSetOption(h: Handle, option: u32, buf: *const u8, len: u32) -> i32 {
    // Every option Poly keeps is at most 8 bytes; the length is checked
    // against the option's size before the value is used.
    let bytes = if buf.is_null() {
        None
    } else {
        // SAFETY: the caller's buffer of `len` bytes; at most 8 are read.
        Some(unsafe { core::slice::from_raw_parts(buf, (len as usize).min(8)) })
    };
    ret(with_options(h, |kind, session, opts, _| {
        opts.set(kind, option, bytes, len)?;
        if option == options::OPTION_RECEIVE_TIMEOUT {
            session.timeout_ms = opts.get(option).unwrap_or(0) as u32;
        }
        Ok(())
    }))
}

/// `WinHttpQueryOption`: the value into the caller's buffer; a buffer too
/// small (or none) is `ERROR_INSUFFICIENT_BUFFER` with the size needed in
/// `*len`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpQueryOption(h: Handle, option: u32, buf: *mut u8, len: *mut u32) -> i32 {
    if len.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    ret(with_options(h, |kind, _, opts, url| {
        let answer = opts.query(kind, option, url.as_deref())?;
        // SAFETY: the caller's length.
        let room = unsafe { len.read_unaligned() } as usize;
        if buf.is_null() || room < answer.bytes.len() {
            // SAFETY: as above.
            unsafe { len.write_unaligned(answer.bytes.len() as u32) };
            return Err(ERROR_INSUFFICIENT_BUFFER);
        }
        // SAFETY: the caller's buffer of `room >= answer.bytes.len()` bytes and its length.
        unsafe {
            core::ptr::copy_nonoverlapping(answer.bytes.as_ptr(), buf, answer.bytes.len());
            len.write_unaligned(answer.length);
        }
        Ok(())
    }))
}

/// `WinHttpSetStatusCallback`: the previous callback, or
/// `WINHTTP_INVALID_STATUS_CALLBACK` with the error. Poly's handles are
/// synchronous and report no notifications yet; the callback is kept so
/// that it reads back (`WINHTTP_OPTION_CALLBACK`) and children inherit it.
#[unsafe(no_mangle)]
pub extern "system" fn WinHttpSetStatusCallback(h: Handle, callback: usize, flags: u32, reserved: usize) -> usize {
    match with_options(h, |_, _, opts, _| opts.set_callback(callback as u64, flags, reserved as u64)) {
        Ok(previous) => previous as usize,
        Err(e) => {
            fail(e);
            options::INVALID_STATUS_CALLBACK as usize
        }
    }
}

/// `WinHttpCloseHandle`.
#[unsafe(no_mangle)]
pub extern "system" fn WinHttpCloseHandle(h: Handle) -> i32 {
    DECODED.with(|list| list.retain(|(x, _, _)| *x != h));
    ret(inet::close_handle(h))
}

/// `WinHttpCheckPlatform`: WinHTTP is supported.
#[unsafe(no_mangle)]
pub extern "system" fn WinHttpCheckPlatform() -> i32 {
    TRUE
}

/// The entry point (`DllMain`): nothing to set up.
#[unsafe(no_mangle)]
pub extern "system" fn winhttp_main(_module: *mut u8, _reason: u32, _reserved: *mut u8) -> i32 {
    TRUE
}

// ----- URL_COMPONENTS: WinHttpCrackUrl and WinHttpCreateUrl

pub use poly_win32_inet::UrlComponents;

/// `WinHttpCrackUrl`: `URL_COMPONENTS` filled from `url`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpCrackUrl(
    url: *const u16,
    len: u32,
    flags: u32,
    components: *mut UrlComponents,
) -> i32 {
    // SAFETY: the caller's URL and structure.
    ret(unsafe { inet::crack_url(url, len, flags, components) })
}

/// `WinHttpCreateUrl`: a URL from `URL_COMPONENTS`; a buffer too small (or
/// none) is `ERROR_INSUFFICIENT_BUFFER` with the characters needed, the
/// terminator included.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpCreateUrl(
    components: *const UrlComponents,
    flags: u32,
    out: *mut u16,
    len: *mut u32,
) -> i32 {
    // SAFETY: the caller's structure, buffer and length.
    ret(unsafe { inet::create_url(components, flags, out, len) })
}

// ----- HTTP dates: WinHttpTimeFromSystemTime and WinHttpTimeToSystemTime

/// `SYSTEMTIME` (`minwinbase.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemTime {
    pub year: u16,
    pub month: u16,
    pub day_of_week: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub milliseconds: u16,
}

/// `WinHttpTimeFromSystemTime`: the preferred HTTP date (RFC 9110 section
/// 5.6.7) into the caller's `WINHTTP_TIME_FORMAT_BUFSIZE` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpTimeFromSystemTime(time: *const SystemTime, out: *mut u16) -> i32 {
    if time.is_null() || out.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: checked non-null; the caller owns it for this call.
    let t = unsafe { *time };
    let date = DateTime {
        year: t.year,
        month: t.month,
        day_of_week: t.day_of_week,
        day: t.day,
        hour: t.hour,
        minute: t.minute,
        second: t.second,
        millis: t.milliseconds,
    };
    let Some(text) = date::format_http_date(&date) else { return fail(ERROR_INVALID_PARAMETER) };
    let units: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: the caller's buffer of `WINHTTP_TIME_FORMAT_BUFSIZE` bytes,
    // longer than the 30 units written.
    unsafe {
        core::ptr::copy_nonoverlapping(units.as_ptr(), out, units.len());
        out.add(units.len()).write(0);
    }
    TRUE
}

/// `WinHttpTimeToSystemTime`: any of the three HTTP date forms into
/// `SYSTEMTIME` (`wDayOfWeek` worked out from the date, `wMilliseconds`
/// zero).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpTimeToSystemTime(text: *const u16, time: *mut SystemTime) -> i32 {
    if text.is_null() || time.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: the caller's string.
    let Some(s) = (unsafe { inet::wstr(text) }) else { return fail(ERROR_INVALID_PARAMETER) };
    let Some(d) = date::parse_http_date(&s) else { return fail(ERROR_INVALID_PARAMETER) };
    // SAFETY: checked non-null.
    unsafe {
        *time = SystemTime {
            year: d.year,
            month: d.month,
            day_of_week: d.day_of_week,
            day: d.day,
            hour: d.hour,
            minute: d.minute,
            second: d.second,
            milliseconds: d.millis,
        }
    };
    TRUE
}

/// `WinHttpGetIEProxyConfigForCurrentUser(pProxyConfig)` (ADR 0155): the user's Internet Explorer
/// proxy settings, `WINHTTP_CURRENT_USER_IE_PROXY_CONFIG` (x64, 32 bytes: `fAutoDetect` at 0,
/// `lpszAutoConfigUrl` 8, `lpszProxy` 16, `lpszProxyBypass` 24). Poly has no proxy settings: no
/// automatic detection, no script, no proxy, no bypass list: connections go straight out.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpGetIEProxyConfigForCurrentUser(config: *mut u8) -> i32 {
    if config.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: the caller's structure of 32 bytes.
    unsafe { core::ptr::write_bytes(config, 0, 32) };
    TRUE
}

/// `WinHttpGetProxyForUrl(hSession, lpcwszUrl, pAutoProxyOptions, pProxyInfo)`: the arguments are
/// checked as Windows does (the session handle, the URL, the options: `WINHTTP_AUTOPROXY_OPTIONS`
/// x64, `dwFlags` at 0, `dwAutoDetectFlags` 4, `lpszAutoConfigUrl` 8; a flag from `winhttp.h`
/// `WINHTTP_AUTOPROXY_AUTO_DETECT` 1 or `_CONFIG_URL` 2 is needed, auto-detection needs a detect
/// flag, a script URL needs its URL). Poly has neither WPAD nor a script engine: a valid request
/// fails with `ERROR_WINHTTP_AUTODETECTION_FAILED` (or `ERROR_WINHTTP_UNABLE_TO_DOWNLOAD_SCRIPT`
/// when a script URL was given), which callers treat as "use a direct connection".
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpGetProxyForUrl(
    session: Handle,
    url: *const u16,
    options: *const u8,
    info: *mut u8,
) -> i32 {
    const AUTO_DETECT: u32 = 1;
    const CONFIG_URL: u32 = 2;
    const ERROR_AUTODETECTION_FAILED: u32 = 12180;
    const ERROR_UNABLE_TO_DOWNLOAD_SCRIPT: u32 = 12167;
    if let Err(e) = inet::with_object(session, |o| inet::session_of(o).map(|_| ())) {
        return fail(e);
    }
    if url.is_null() || options.is_null() || info.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: the caller's options structure.
    let (flags, detect, script) = unsafe {
        (
            options.cast::<u32>().read_unaligned(),
            options.add(4).cast::<u32>().read_unaligned(),
            options.add(8).cast::<*const u16>().read_unaligned(),
        )
    };
    if flags & (AUTO_DETECT | CONFIG_URL) == 0
        || (flags & AUTO_DETECT != 0 && detect == 0)
        || (flags & CONFIG_URL != 0 && script.is_null())
    {
        return fail(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: the caller's string.
    let text = unsafe { inet::wstr(url) }.unwrap_or_default();
    let units: Vec<u16> = text.encode_utf16().collect();
    if poly_http::url::crack(&units).is_err() {
        return fail(ERROR_UNRECOGNIZED_SCHEME);
    }
    fail(if flags & CONFIG_URL != 0 { ERROR_UNABLE_TO_DOWNLOAD_SCRIPT } else { ERROR_AUTODETECTION_FAILED })
}

/// `WinHttpGetDefaultProxyConfiguration(pProxyInfo)`: `WINHTTP_PROXY_INFO`
/// (x64, 24 bytes: `dwAccessType` at 0, `lpszProxy` at 8, `lpszProxyBypass`
/// at 16). Poly has no system proxy configured: `WINHTTP_ACCESS_TYPE_NO_PROXY`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WinHttpGetDefaultProxyConfiguration(info: *mut u8) -> i32 {
    if info.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: the caller's WINHTTP_PROXY_INFO (24 bytes on x64).
    unsafe {
        core::ptr::write_bytes(info, 0, 24);
        info.cast::<u32>().write_unaligned(WINHTTP_ACCESS_TYPE_NO_PROXY);
    }
    TRUE
}

mod delayed;

mod apps;
