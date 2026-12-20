//! Our `wininet.dll` (ADR 0095): its HTTP basics, synchronously, over our
//! `ws2_32` (the shared work in `poly-win32-inet`, the HTTP in the
//! host-tested `poly-http`). Learn's page of each function is the
//! reference; what Poly does not do yet fails plainly: the asynchronous
//! mode (`INTERNET_FLAG_ASYNC`: `ERROR_NOT_SUPPORTED`), `https`
//! (`ERROR_INTERNET_SECURITY_CHANNEL_ERROR` when the request is sent),
//! FTP and Gopher (`ERROR_NOT_SUPPORTED`, or an unrecognised scheme in a
//! URL), proxies, caching and cookies.

#![no_std]
#![allow(clippy::missing_safety_doc)]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use poly_http::compress::{self, ContentEncoding};
use poly_http::consts::*;
use poly_http::options::{self, Kind};
use poly_http::query;
use poly_http::request;
use poly_http::url::{self, Scheme, UrlError};
use poly_win32_inet::{self as inet, Connect, Handle, Object, Request, Session, fail};
use poly_win32_rt as _;

const TRUE: i32 = 1;
const MAX_DECOMPRESSED_BYTES: usize = 64 * 1024 * 1024;
/// Per-handle decompressed body buffers when `INTERNET_OPTION_HTTP_DECODING` is enabled.
static DECODED: inet::Lock<Vec<(Handle, Vec<u8>, usize)>> = inet::Lock::new(Vec::new());

/// `SYSTEMTIME` (`minwinbase.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

/// WinINet's code for a failure of the shared request code.
fn wininet_error(e: u32) -> u32 {
    if e == ERROR_SECURE_FAILURE { ERROR_INTERNET_SECURITY_CHANNEL_ERROR } else { e }
}

fn ret(r: Result<(), u32>) -> i32 {
    match r {
        Ok(()) => TRUE,
        Err(e) => fail(wininet_error(e)),
    }
}

fn ret_handle(r: Result<Handle, u32>) -> Handle {
    r.unwrap_or_else(|e| {
        fail(wininet_error(e));
        0
    })
}

/// Read a NUL-terminated ANSI string as UTF-16 units (`None` for NULL).
unsafe fn astr_to_wvec(p: *const u8) -> Option<Vec<u16>> {
    if p.is_null() {
        return None;
    }
    let mut v = Vec::new();
    let mut i = 0usize;
    // SAFETY: caller passes a NUL-terminated ANSI string.
    unsafe {
        loop {
            let b = *p.add(i);
            if b == 0 {
                break;
            }
            v.push(u16::from(b));
            i += 1;
        }
    }
    v.push(0);
    Some(v)
}

/// Read an ANSI string of `len` bytes (`u32::MAX`: NUL-terminated) as UTF-16.
unsafe fn astr_len_to_wvec(p: *const u8, len: u32) -> Option<Vec<u16>> {
    if p.is_null() {
        return None;
    }
    if len == u32::MAX {
        // SAFETY: caller indicated NUL-terminated string.
        return unsafe { astr_to_wvec(p) };
    }
    // SAFETY: `len` bytes of the caller's buffer.
    let bytes = unsafe { core::slice::from_raw_parts(p, len as usize) };
    let mut v: Vec<u16> = bytes.iter().map(|&b| u16::from(b)).collect();
    v.push(0);
    Some(v)
}

fn wptr(v: &Option<Vec<u16>>) -> *const u16 {
    v.as_ref().map_or(core::ptr::null(), Vec::as_ptr)
}

fn request_url(r: &Request) -> String {
    let (scheme, default) =
        if r.secure { ("https", INTERNET_DEFAULT_HTTPS_PORT) } else { ("http", INTERNET_DEFAULT_HTTP_PORT) };
    if r.port == default {
        alloc::format!("{scheme}://{}{}", r.host, r.path)
    } else {
        alloc::format!("{scheme}://{}:{}{}", r.host, r.port, r.path)
    }
}

/// After `r.receive()`, transparently decode `gzip`/`deflate` when
/// `INTERNET_OPTION_HTTP_DECODING` is enabled on the request/session.
fn maybe_decode(req: Handle, r: &mut Request) -> Result<(), u32> {
    let enabled = r.session.options.get(options::OPTION_DECOMPRESSION).unwrap_or(0) != 0;
    if !enabled {
        return Ok(());
    }
    let enc = r.head()?.content_encoding();
    if !matches!(enc, ContentEncoding::Gzip | ContentEncoding::Deflate) {
        return Ok(());
    }
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let k = r.read(&mut chunk)?;
        if k == 0 {
            break;
        }
        if raw.len().saturating_add(k) > MAX_DECOMPRESSED_BYTES {
            return Err(ERROR_INTERNET_DECODING_FAILED);
        }
        raw.extend_from_slice(&chunk[..k]);
    }
    let decoded =
        compress::decompress(enc, &raw, MAX_DECOMPRESSED_BYTES).map_err(|_| ERROR_INTERNET_DECODING_FAILED)?;
    DECODED.with(|list| {
        list.retain(|(h, _, _)| *h != req);
        list.push((req, decoded, 0));
    });
    Ok(())
}

/// `InternetOpenW`: a session with its user agent.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetOpenW(
    agent: *const u16,
    _access: u32,
    _proxy: *const u16,
    _bypass: *const u16,
    flags: u32,
) -> Handle {
    if flags & INTERNET_FLAG_ASYNC != 0 {
        fail(ERROR_NOT_SUPPORTED);
        return 0;
    }
    // SAFETY: the caller's string.
    let agent = unsafe { inet::wstr(agent) };
    inet::new_handle(Object::Session(Session { agent, ..Session::default() }))
}

/// `InternetOpenA`: ANSI wrapper around `InternetOpenW`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetOpenA(
    agent: *const u8,
    access: u32,
    proxy: *const u8,
    bypass: *const u8,
    flags: u32,
) -> Handle {
    // SAFETY: the caller's NUL-terminated ANSI strings.
    let (agent, proxy, bypass) = unsafe { (astr_to_wvec(agent), astr_to_wvec(proxy), astr_to_wvec(bypass)) };
    // SAFETY: converted UTF-16 buffers stay alive for the call.
    unsafe { InternetOpenW(wptr(&agent), access, wptr(&proxy), wptr(&bypass), flags) }
}

/// `InternetConnectW`: HTTP only; port 0 is the service's default (80).
/// User name and password are not sent (no authentication yet).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetConnectW(
    session: Handle,
    server: *const u16,
    port: u16,
    _user: *const u16,
    _password: *const u16,
    service: u32,
    _flags: u32,
    _context: usize,
) -> Handle {
    if service != INTERNET_SERVICE_HTTP {
        fail(ERROR_NOT_SUPPORTED);
        return 0;
    }
    // SAFETY: the caller's string.
    let Some(host) = (unsafe { inet::wstr(server) }).filter(|h| !h.is_empty()) else {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let port = if port == 0 { INTERNET_DEFAULT_HTTP_PORT } else { port };
    ret_handle(inet::with_object(session, |o| {
        let s = inet::session_of(o)?.clone();
        Ok(inet::new_handle(Object::Connect(Connect::new(s, host, port))))
    }))
}

/// `InternetConnectA`: ANSI wrapper around `InternetConnectW`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetConnectA(
    session: Handle,
    server: *const u8,
    port: u16,
    user: *const u8,
    password: *const u8,
    service: u32,
    flags: u32,
    context: usize,
) -> Handle {
    // SAFETY: the caller's ANSI strings.
    let (server, user, password) = unsafe { (astr_to_wvec(server), astr_to_wvec(user), astr_to_wvec(password)) };
    // SAFETY: converted UTF-16 buffers stay alive for the call.
    unsafe { InternetConnectW(session, wptr(&server), port, wptr(&user), wptr(&password), service, flags, context) }
}

fn target(object: Option<String>) -> String {
    match object {
        None => String::from("/"),
        Some(o) if o.is_empty() => String::from("/"),
        Some(o) if o.starts_with('/') => o,
        Some(o) => alloc::format!("/{o}"),
    }
}

/// `HttpOpenRequestW`: the verb (`GET` when null), the object, and
/// `INTERNET_FLAG_SECURE`; version, referrer and accept types ignored.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn HttpOpenRequestW(
    connect: Handle,
    verb: *const u16,
    object: *const u16,
    _version: *const u16,
    _referrer: *const u16,
    _accept: *const *const u16,
    flags: u32,
    _context: usize,
) -> Handle {
    // SAFETY: the caller's strings.
    let (verb, object) = unsafe { (inet::wstr(verb), inet::wstr(object)) };
    let verb = verb.filter(|v| !v.is_empty()).unwrap_or_else(|| String::from("GET"));
    ret_handle(inet::with_object(connect, |o| {
        let c = inet::connect_of(o)?;
        let r = Request::new(c, &verb, &target(object), flags & INTERNET_FLAG_SECURE != 0);
        Ok(inet::new_handle(Object::Request(alloc::boxed::Box::new(r))))
    }))
}

/// `HttpOpenRequestA`: ANSI wrapper around `HttpOpenRequestW`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn HttpOpenRequestA(
    connect: Handle,
    verb: *const u8,
    object: *const u8,
    version: *const u8,
    referrer: *const u8,
    _accept: *const *const u8,
    flags: u32,
    context: usize,
) -> Handle {
    // SAFETY: the caller's ANSI strings.
    let (verb, object, version, referrer) =
        unsafe { (astr_to_wvec(verb), astr_to_wvec(object), astr_to_wvec(version), astr_to_wvec(referrer)) };
    // SAFETY: converted UTF-16 buffers stay alive for the call.
    unsafe {
        HttpOpenRequestW(
            connect,
            wptr(&verb),
            wptr(&object),
            wptr(&version),
            wptr(&referrer),
            core::ptr::null(),
            flags,
            context,
        )
    }
}

/// `HttpAddRequestHeadersW`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn HttpAddRequestHeadersW(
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

/// `HttpAddRequestHeadersA`: ANSI wrapper around `HttpAddRequestHeadersW`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn HttpAddRequestHeadersA(req: Handle, headers: *const u8, len: u32, modifiers: u32) -> i32 {
    // SAFETY: the caller's ANSI string.
    let Some(w) = (unsafe { astr_len_to_wvec(headers, len) }) else { return fail(ERROR_INVALID_PARAMETER) };
    // SAFETY: `w` holds `w.len() - 1` characters before the NUL.
    unsafe { HttpAddRequestHeadersW(req, w.as_ptr(), (w.len() - 1) as u32, modifiers) }
}

fn header_fields(headers: *const u16, len: u32) -> Result<Vec<(String, String)>, u32> {
    // SAFETY: the caller's string.
    match unsafe { inet::wstr_len(headers, len) } {
        None => Ok(Vec::new()),
        Some(t) => request::parse_lines(&t).ok_or(ERROR_INVALID_PARAMETER),
    }
}

/// `HttpSendRequestW`: connect, send the head and the optional data, and
/// read the response head.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn HttpSendRequestW(
    req: Handle,
    headers: *const u16,
    len: u32,
    optional: *const u8,
    optional_len: u32,
) -> i32 {
    let extra = match header_fields(headers, len) {
        Ok(f) => f,
        Err(e) => return fail(e),
    };
    let body: &[u8] = if optional.is_null() || optional_len == 0 {
        &[]
    } else {
        // SAFETY: `optional_len` bytes of the caller's.
        unsafe { core::slice::from_raw_parts(optional, optional_len as usize) }
    };
    ret(inet::with_object(req, |o| {
        let r = inet::request_of(o)?;
        r.send(&extra, body, body.len() as u64)?;
        r.receive()?;
        maybe_decode(req, r)
    }))
}

/// `HttpSendRequestA`: ANSI wrapper around `HttpSendRequestW`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn HttpSendRequestA(
    req: Handle,
    headers: *const u8,
    len: u32,
    optional: *const u8,
    optional_len: u32,
) -> i32 {
    // SAFETY: the caller's ANSI header string.
    let w = unsafe { astr_len_to_wvec(headers, len) };
    let wlen = w.as_ref().map_or(0, |v| (v.len() - 1) as u32);
    // SAFETY: converted UTF-16 buffer stays alive for the call.
    unsafe { HttpSendRequestW(req, wptr(&w), wlen, optional, optional_len) }
}

/// `InternetOpenUrlW`: a session's request for an `http` URL, sent and
/// its head received; other schemes are `ERROR_INTERNET_UNRECOGNIZED_SCHEME`
/// (`https`: the security channel error, no TLS yet).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetOpenUrlW(
    session: Handle,
    url: *const u16,
    headers: *const u16,
    len: u32,
    _flags: u32,
    _context: usize,
) -> Handle {
    // SAFETY: the caller's string.
    let Some(text) = (unsafe { inet::wstr(url) }) else {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let u = match url::parse(&text) {
        Ok(u) => u,
        Err(UrlError::Scheme) => {
            fail(ERROR_UNRECOGNIZED_SCHEME);
            return 0;
        }
        Err(UrlError::Invalid) => {
            fail(ERROR_INVALID_URL);
            return 0;
        }
    };
    let extra = match header_fields(headers, len) {
        Ok(f) => f,
        Err(e) => {
            fail(e);
            return 0;
        }
    };
    ret_handle(inet::with_object(session, |o| {
        let s = inet::session_of(o)?.clone();
        let c = Connect::new(s, u.host.clone(), u.port);
        let mut r = Request::new(&c, "GET", &u.path, u.scheme == Scheme::Https);
        r.send(&extra, &[], 0)?;
        r.receive()?;
        let h = inet::new_handle(Object::Request(alloc::boxed::Box::new(r)));
        let decode_res = inet::with_object(h, |obj| maybe_decode(h, inet::request_of(obj)?));
        if let Err(e) = decode_res {
            let _ = inet::close_handle(h);
            return Err(e);
        }
        Ok(h)
    }))
}

/// `InternetOpenUrlA`: ANSI wrapper around `InternetOpenUrlW`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetOpenUrlA(
    session: Handle,
    url: *const u8,
    headers: *const u8,
    len: u32,
    flags: u32,
    context: usize,
) -> Handle {
    // SAFETY: the caller's ANSI strings.
    let (url, headers) = unsafe { (astr_to_wvec(url), astr_len_to_wvec(headers, len)) };
    let hlen = headers.as_ref().map_or(0, |v| (v.len() - 1) as u32);
    // SAFETY: converted UTF-16 buffers stay alive for the call.
    unsafe { InternetOpenUrlW(session, wptr(&url), wptr(&headers), hlen, flags, context) }
}

// ----- URL_COMPONENTS: InternetCrackUrlW/A and InternetCreateUrlW

pub use poly_win32_inet::UrlComponents;

/// `URL_COMPONENTSA` (`wininet.h`): identical layout to `URL_COMPONENTSW`
/// with `*mut u8` string pointers.
#[repr(C)]
#[derive(Debug)]
pub struct UrlComponentsA {
    pub struct_size: u32,
    pub scheme: *mut u8,
    pub scheme_length: u32,
    pub scheme_id: i32,
    pub host_name: *mut u8,
    pub host_name_length: u32,
    pub port: u16,
    pub user_name: *mut u8,
    pub user_name_length: u32,
    pub password: *mut u8,
    pub password_length: u32,
    pub url_path: *mut u8,
    pub url_path_length: u32,
    pub extra_info: *mut u8,
    pub extra_info_length: u32,
}

/// `InternetCrackUrlW`: `URL_COMPONENTS` filled from `url` (the same
/// shared code as `WinHttpCrackUrl`).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetCrackUrlW(
    url: *const u16,
    len: u32,
    flags: u32,
    components: *mut UrlComponents,
) -> i32 {
    // SAFETY: the caller's URL and structure.
    ret(unsafe { inet::crack_url(url, len, flags, components) })
}

unsafe fn put_component_a(
    raw: &[u8],
    source: *const u8,
    field: &mut *mut u8,
    length: &mut u32,
    flags: u32,
) -> Result<(), u32> {
    if field.is_null() {
        if *length == 0 {
            return Ok(());
        }
        *field = source as *mut u8;
        *length = raw.len() as u32;
        return Ok(());
    }
    let out_bytes: Vec<u8> = if flags & (ICU_ESCAPE | ICU_DECODE) == 0 {
        raw.to_vec()
    } else {
        let text: String = raw.iter().map(|&b| char::from(b)).collect();
        let text = if flags & ICU_DECODE != 0 { url::decode(&text) } else { text };
        let text = if flags & ICU_ESCAPE != 0 { url::escape(&text) } else { text };
        text.into_bytes()
    };
    let need = out_bytes.len() + 1;
    if (*length as usize) < need {
        *length = need as u32;
        return Err(ERROR_INSUFFICIENT_BUFFER);
    }
    // SAFETY: caller buffer holds `need` bytes.
    unsafe {
        core::ptr::copy_nonoverlapping(out_bytes.as_ptr(), *field, out_bytes.len());
        (*field).add(out_bytes.len()).write(0);
    }
    *length = out_bytes.len() as u32;
    Ok(())
}

/// `InternetCrackUrlA`: cracks an ANSI URL into `URL_COMPONENTSA` using
/// the shared `poly_http::url::crack`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetCrackUrlA(
    url_ptr: *const u8,
    len: u32,
    flags: u32,
    components: *mut UrlComponentsA,
) -> i32 {
    if components.is_null() || url_ptr.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: checked non-null.
    let c = unsafe { &mut *components };
    if c.struct_size as usize != core::mem::size_of::<UrlComponentsA>() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let n = if len == 0 {
        let mut i = 0usize;
        // SAFETY: NUL-terminated ANSI URL.
        while unsafe { *url_ptr.add(i) } != 0 {
            i += 1;
        }
        i
    } else {
        len as usize
    };
    // SAFETY: `n` bytes of caller's URL.
    let raw = unsafe { core::slice::from_raw_parts(url_ptr, n) };
    // 1:1 byte-to-UTF-16 mapping preserves span indices directly.
    let units: Vec<u16> = raw.iter().map(|&b| u16::from(b)).collect();
    let k = match url::crack(&units) {
        Ok(k) => k,
        Err(UrlError::Scheme) => return fail(ERROR_UNRECOGNIZED_SCHEME),
        Err(UrlError::Invalid) => return fail(ERROR_INVALID_URL),
    };
    if flags & ICU_REJECT_USERPWD != 0 && (!k.user.is_empty() || !k.password.is_empty()) {
        return fail(ERROR_INVALID_URL);
    }
    let extra_wanted = !c.extra_info.is_null() || c.extra_info_length != 0;
    let path = k.path.start..if extra_wanted { k.path.end } else { raw.len() };
    let slash = b"/";
    let (path_bytes, path_src) = if path.is_empty() {
        (&slash[..], slash.as_ptr())
    } else {
        // SAFETY: `path.start` is within `raw`.
        (&raw[path.clone()], unsafe { raw.as_ptr().add(path.start) })
    };
    let r = (|| {
        // SAFETY: every span is within `raw`.
        unsafe {
            put_component_a(
                &raw[k.scheme.clone()],
                raw.as_ptr().add(k.scheme.start),
                &mut c.scheme,
                &mut c.scheme_length,
                flags,
            )?;
            put_component_a(
                &raw[k.host.clone()],
                raw.as_ptr().add(k.host.start),
                &mut c.host_name,
                &mut c.host_name_length,
                flags,
            )?;
            put_component_a(
                &raw[k.user.clone()],
                raw.as_ptr().add(k.user.start),
                &mut c.user_name,
                &mut c.user_name_length,
                flags,
            )?;
            put_component_a(
                &raw[k.password.clone()],
                raw.as_ptr().add(k.password.start),
                &mut c.password,
                &mut c.password_length,
                flags,
            )?;
            put_component_a(path_bytes, path_src, &mut c.url_path, &mut c.url_path_length, flags)?;
            if extra_wanted {
                put_component_a(
                    &raw[k.extra.clone()],
                    raw.as_ptr().add(k.extra.start),
                    &mut c.extra_info,
                    &mut c.extra_info_length,
                    flags,
                )?;
            }
        }
        c.scheme_id = k.scheme_id;
        c.port = k.port;
        Ok(())
    })();
    ret(r)
}

/// `InternetCreateUrlW`: a URL from `URL_COMPONENTS`; a buffer too small
/// (or none) is `ERROR_INSUFFICIENT_BUFFER` with the characters needed,
/// the terminator included.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetCreateUrlW(
    components: *const UrlComponents,
    flags: u32,
    out: *mut u16,
    len: *mut u32,
) -> i32 {
    // SAFETY: the caller's structure, buffer and length.
    ret(unsafe { inet::create_url(components, flags, out, len) })
}

/// `InternetReadFile`: body bytes (`*read` 0 at the end).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetReadFile(req: Handle, buf: *mut u8, n: u32, read: *mut u32) -> i32 {
    if read.is_null() || (buf.is_null() && n > 0) {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let buffered = DECODED.with(|list| {
        let entry = list.iter_mut().find(|(h, _, _)| *h == req)?;
        let avail = &entry.1[entry.2..];
        let k = avail.len().min(n as usize);
        if k > 0 {
            // SAFETY: caller buffer holds `n` bytes.
            unsafe { core::ptr::copy_nonoverlapping(avail.as_ptr(), buf, k) };
            entry.2 += k;
        }
        Some(k)
    });
    if let Some(k) = buffered {
        // SAFETY: caller count pointer.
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

/// `InternetQueryDataAvailable`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetQueryDataAvailable(
    req: Handle,
    n: *mut u32,
    _flags: u32,
    _context: usize,
) -> i32 {
    let buffered =
        DECODED.with(|list| list.iter().find(|(h, _, _)| *h == req).map(|(_, d, pos)| d.len().saturating_sub(*pos)));
    if let Some(k) = buffered {
        if !n.is_null() {
            // SAFETY: caller count pointer.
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

/// `HttpQueryInfoW` (`poly_http::query`): for `HTTP_QUERY_CUSTOM` the
/// field's name is the buffer's contents on entry (Learn).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn HttpQueryInfoW(
    req: Handle,
    level: u32,
    buf: *mut u8,
    len: *mut u32,
    index: *mut u32,
) -> i32 {
    let flags = level & QUERY_MODIFIER_FLAGS_MASK;
    let base = level & !QUERY_MODIFIER_FLAGS_MASK;
    let custom = base == QUERY_CUSTOM;
    // SAFETY: the caller's buffer holds the name for a custom query.
    let name = if custom && !buf.is_null() { unsafe { inet::wstr(buf.cast::<u16>()) } } else { None };
    // SAFETY: the caller's index.
    let start = if index.is_null() { 0 } else { unsafe { *index } };
    ret(inet::with_object(req, |o| {
        let r = inet::request_of(o)?;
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
            // SAFETY: caller length pointer.
            let room = unsafe { len.read_unaligned() };
            if buf.is_null() || room < need {
                // SAFETY: as above.
                unsafe { len.write_unaligned(need) };
                return Err(ERROR_INSUFFICIENT_BUFFER);
            }
            // SAFETY: caller buffer holds `need` bytes.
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

/// `HttpQueryInfoA`: ANSI counterpart of `HttpQueryInfoW`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn HttpQueryInfoA(
    req: Handle,
    level: u32,
    buf: *mut u8,
    len: *mut u32,
    index: *mut u32,
) -> i32 {
    if len.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let flags = level & QUERY_MODIFIER_FLAGS_MASK;
    let base = level & !QUERY_MODIFIER_FLAGS_MASK;
    let custom = base == QUERY_CUSTOM;
    // SAFETY: for HTTP_QUERY_CUSTOM the caller places the ANSI name in `buf`.
    let name = if custom && !buf.is_null() {
        unsafe { astr_to_wvec(buf) }.map(|v| String::from_utf16_lossy(&v[..v.len() - 1]))
    } else {
        None
    };
    // SAFETY: caller index pointer.
    let start = if index.is_null() { 0 } else { unsafe { *index } };
    if flags & (QUERY_FLAG_NUMBER | QUERY_FLAG_SYSTEMTIME) != 0 {
        // Binary outputs (DWORD / SYSTEMTIME) are identical between A and W.
        // SAFETY: caller pointers forwarded directly.
        return unsafe { HttpQueryInfoW(req, level, buf, len, index) };
    }
    ret(inet::with_object(req, |o| {
        let r = inet::request_of(o)?;
        let (answer, next) = if flags & QUERY_FLAG_REQUEST_HEADERS != 0 || base == QUERY_REQUEST_METHOD {
            query::query_request(&r.verb, &r.headers, level, name.as_deref(), start)?
        } else {
            r.query(level, name.as_deref(), start)?
        };
        if let query::Answer::Text(t) = answer {
            let need = t.len() as u32 + 1;
            // SAFETY: caller length pointer.
            let room = unsafe { len.read_unaligned() };
            if buf.is_null() || room < need {
                // SAFETY: as above.
                unsafe { len.write_unaligned(need) };
                return Err(ERROR_INSUFFICIENT_BUFFER);
            }
            // SAFETY: caller buffer holds `need` bytes.
            unsafe {
                core::ptr::copy_nonoverlapping(t.as_ptr(), buf, t.len());
                buf.add(t.len()).write(0);
                len.write_unaligned(t.len() as u32);
            }
        }
        if !index.is_null() {
            // SAFETY: caller index pointer.
            unsafe { *index = next };
        }
        Ok(())
    }))
}

/// Write a fixed 4-byte or 8-byte option answer.
unsafe fn put_fixed(bytes: &[u8], buf: *mut u8, len: *mut u32) -> Result<(), u32> {
    // SAFETY: caller length pointer.
    let room = unsafe { len.read_unaligned() } as usize;
    if buf.is_null() || room < bytes.len() {
        // SAFETY: as above.
        unsafe { len.write_unaligned(bytes.len() as u32) };
        return Err(ERROR_INSUFFICIENT_BUFFER);
    }
    // SAFETY: caller buffer holds `bytes.len()` bytes.
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, bytes.len());
        len.write_unaligned(bytes.len() as u32);
    }
    Ok(())
}

/// `InternetQueryOptionW`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetQueryOptionW(h: Handle, option: u32, buf: *mut u8, len: *mut u32) -> i32 {
    if len.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    if matches!(option, INTERNET_OPTION_REFRESH | INTERNET_OPTION_SETTINGS_CHANGED) {
        return TRUE;
    }
    if h == 0 {
        return fail(ERROR_INCORRECT_HANDLE_TYPE);
    }
    ret(inet::with_object(h, |o| {
        let (handle_type, session, url) = match o {
            Object::Session(s) => (INTERNET_HANDLE_TYPE_INTERNET, s, None),
            Object::Connect(c) => (INTERNET_HANDLE_TYPE_CONNECT_HTTP, &mut c.session, None),
            Object::Request(r) => {
                let u = request_url(r);
                (INTERNET_HANDLE_TYPE_HTTP_REQUEST, &mut r.session, Some(u))
            }
        };
        let put4 = |v: u32| -> Result<(), u32> {
            // SAFETY: caller buffer and length.
            unsafe { put_fixed(&v.to_le_bytes(), buf, len) }
        };
        let put8 = |v: u64| -> Result<(), u32> {
            // SAFETY: caller buffer and length.
            unsafe { put_fixed(&v.to_le_bytes(), buf, len) }
        };
        match option {
            INTERNET_OPTION_HANDLE_TYPE => put4(handle_type),
            INTERNET_OPTION_CONNECT_TIMEOUT => {
                put4(session.options.get(options::OPTION_CONNECT_TIMEOUT).unwrap_or(60_000) as u32)
            }
            INTERNET_OPTION_CONNECT_RETRIES => {
                put4(session.options.get(options::OPTION_CONNECT_RETRIES).unwrap_or(5) as u32)
            }
            INTERNET_OPTION_SEND_TIMEOUT => {
                put4(session.options.get(options::OPTION_SEND_TIMEOUT).unwrap_or(30_000) as u32)
            }
            INTERNET_OPTION_RECEIVE_TIMEOUT => {
                put4(session.options.get(options::OPTION_RECEIVE_TIMEOUT).unwrap_or(30_000) as u32)
            }
            INTERNET_OPTION_SECURITY_FLAGS => {
                put4(session.options.get(options::OPTION_SECURITY_FLAGS).unwrap_or(0) as u32)
            }
            INTERNET_OPTION_CONTEXT_VALUE => put8(session.options.get(options::OPTION_CONTEXT_VALUE).unwrap_or(0)),
            INTERNET_OPTION_HTTP_DECODING => {
                put4(u32::from(session.options.get(options::OPTION_DECOMPRESSION).unwrap_or(0) != 0))
            }
            INTERNET_OPTION_MAX_CONNS_PER_SERVER => {
                put4(session.options.get(options::OPTION_MAX_CONNS_PER_SERVER).unwrap_or(u32::MAX as u64) as u32)
            }
            INTERNET_OPTION_MAX_CONNS_PER_1_0_SERVER => {
                put4(session.options.get(options::OPTION_MAX_CONNS_PER_1_0_SERVER).unwrap_or(u32::MAX as u64) as u32)
            }
            INTERNET_OPTION_HTTP_VERSION => {
                put8(session.options.get(options::OPTION_HTTP_VERSION).unwrap_or(0x1_0000_0001))
            }
            INTERNET_OPTION_REQUEST_FLAGS => put4(0),
            INTERNET_OPTION_URL => {
                let Some(u) = url else { return Err(ERROR_INCORRECT_HANDLE_TYPE) };
                let units: Vec<u16> = u.encode_utf16().collect();
                let need = (units.len() as u32 + 1) * 2;
                // SAFETY: caller length pointer.
                let room = unsafe { len.read_unaligned() };
                if buf.is_null() || room < need {
                    // SAFETY: as above.
                    unsafe { len.write_unaligned(need) };
                    return Err(ERROR_INSUFFICIENT_BUFFER);
                }
                // SAFETY: caller buffer holds `need` bytes.
                unsafe {
                    let out = buf.cast::<u16>();
                    for (i, ch) in units.iter().enumerate() {
                        core::ptr::write_unaligned(out.add(i), *ch);
                    }
                    core::ptr::write_unaligned(out.add(units.len()), 0);
                    len.write_unaligned(need - 2);
                }
                Ok(())
            }
            INTERNET_OPTION_USER_AGENT => {
                let agent = session.agent.as_deref().unwrap_or("");
                let units: Vec<u16> = agent.encode_utf16().collect();
                let need = (units.len() as u32 + 1) * 2;
                // SAFETY: caller length pointer.
                let room = unsafe { len.read_unaligned() };
                if buf.is_null() || room < need {
                    // SAFETY: as above.
                    unsafe { len.write_unaligned(need) };
                    return Err(ERROR_INSUFFICIENT_BUFFER);
                }
                // SAFETY: caller buffer holds `need` bytes.
                unsafe {
                    let out = buf.cast::<u16>();
                    for (i, ch) in units.iter().enumerate() {
                        core::ptr::write_unaligned(out.add(i), *ch);
                    }
                    core::ptr::write_unaligned(out.add(units.len()), 0);
                    len.write_unaligned(need - 2);
                }
                Ok(())
            }
            _ => Err(ERROR_INVALID_OPTION),
        }
    }))
}

/// `InternetSetOptionW`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetSetOptionW(h: Handle, option: u32, buf: *const u8, len: u32) -> i32 {
    if matches!(
        option,
        INTERNET_OPTION_REFRESH | INTERNET_OPTION_SETTINGS_CHANGED | INTERNET_OPTION_END_BROWSER_SESSION
    ) {
        return TRUE;
    }
    if h == 0 {
        return fail(ERROR_INCORRECT_HANDLE_TYPE);
    }
    let read_u32 = || -> Result<u32, u32> {
        if buf.is_null() || len < 4 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        // SAFETY: caller buffer holds at least 4 bytes.
        Ok(unsafe { buf.cast::<u32>().read_unaligned() })
    };
    let read_u64 = || -> Result<u64, u32> {
        if buf.is_null() || len < 8 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        // SAFETY: caller buffer holds at least 8 bytes.
        Ok(unsafe { buf.cast::<u64>().read_unaligned() })
    };
    ret(inet::with_object(h, |o| {
        let (kind, session) = match o {
            Object::Session(s) => (Kind::Session, s),
            Object::Connect(c) => (Kind::Connect, &mut c.session),
            Object::Request(r) => (Kind::Request, &mut r.session),
        };
        let mut set_opt = |opt: u32, val: u32| {
            let k = if kind == Kind::Connect { Kind::Session } else { kind };
            session.options.set(k, opt, Some(&val.to_le_bytes()), 4)
        };
        match option {
            INTERNET_OPTION_CONNECT_TIMEOUT => set_opt(options::OPTION_CONNECT_TIMEOUT, read_u32()?),
            INTERNET_OPTION_CONNECT_RETRIES => set_opt(options::OPTION_CONNECT_RETRIES, read_u32()?),
            INTERNET_OPTION_SEND_TIMEOUT => set_opt(options::OPTION_SEND_TIMEOUT, read_u32()?),
            INTERNET_OPTION_RECEIVE_TIMEOUT => {
                let v = read_u32()?;
                session.timeout_ms = v;
                set_opt(options::OPTION_RECEIVE_TIMEOUT, v)
            }
            INTERNET_OPTION_SECURITY_FLAGS => {
                session.options.set(Kind::Request, options::OPTION_SECURITY_FLAGS, Some(&read_u32()?.to_le_bytes()), 4)
            }
            INTERNET_OPTION_CONTEXT_VALUE => {
                let v = read_u64()?;
                session.options.set(kind, options::OPTION_CONTEXT_VALUE, Some(&v.to_le_bytes()), 8)
            }
            INTERNET_OPTION_HTTP_DECODING => {
                let on = read_u32()? != 0;
                let flags: u32 = if on { 3 } else { 0 };
                let k = if kind == Kind::Connect { Kind::Session } else { kind };
                session.options.set(k, options::OPTION_DECOMPRESSION, Some(&flags.to_le_bytes()), 4)
            }
            INTERNET_OPTION_MAX_CONNS_PER_SERVER => session.options.set(
                Kind::Session,
                options::OPTION_MAX_CONNS_PER_SERVER,
                Some(&read_u32()?.to_le_bytes()),
                4,
            ),
            INTERNET_OPTION_MAX_CONNS_PER_1_0_SERVER => session.options.set(
                Kind::Session,
                options::OPTION_MAX_CONNS_PER_1_0_SERVER,
                Some(&read_u32()?.to_le_bytes()),
                4,
            ),
            INTERNET_OPTION_HTTP_VERSION => {
                let v = read_u64()?;
                session.options.set(kind, options::OPTION_HTTP_VERSION, Some(&v.to_le_bytes()), 8)
            }
            INTERNET_OPTION_USER_AGENT => {
                // SAFETY: caller's wide string of `len` characters.
                session.agent = unsafe { inet::wstr_len(buf.cast(), len) };
                Ok(())
            }
            _ => Err(ERROR_INVALID_OPTION),
        }
    }))
}

/// `InternetSetOptionA`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetSetOptionA(h: Handle, option: u32, buf: *const u8, len: u32) -> i32 {
    if option == INTERNET_OPTION_USER_AGENT {
        // SAFETY: caller's ANSI string.
        let w = unsafe { astr_len_to_wvec(buf, len) };
        let wlen = w.as_ref().map_or(0, |v| (v.len() - 1) as u32);
        // SAFETY: converted UTF-16 buffer stays alive for the call.
        return unsafe { InternetSetOptionW(h, option, wptr(&w).cast(), wlen) };
    }
    // SAFETY: numeric options have identical binary layouts in A and W.
    unsafe { InternetSetOptionW(h, option, buf, len) }
}

/// `InternetGetConnectedState(lpdwFlags, dwReserved)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetGetConnectedState(flags: *mut u32, reserved: u32) -> i32 {
    if reserved != 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    if !flags.is_null() {
        // SAFETY: caller DWORD pointer.
        unsafe { flags.write_unaligned(INTERNET_CONNECTION_LAN | INTERNET_CONNECTION_CONFIGURED) };
    }
    TRUE
}

/// `InternetGetConnectedStateExW(lpdwFlags, lpszConnectionName, cchNameLen, dwReserved)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetGetConnectedStateExW(
    flags: *mut u32,
    name: *mut u16,
    name_len: u32,
    reserved: u32,
) -> i32 {
    if reserved != 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    if !flags.is_null() {
        // SAFETY: caller DWORD pointer.
        unsafe { flags.write_unaligned(INTERNET_CONNECTION_LAN | INTERNET_CONNECTION_CONFIGURED) };
    }
    if !name.is_null() && name_len > 0 {
        let label = "LAN";
        let units: Vec<u16> = label.encode_utf16().collect();
        let n = units.len().min(name_len as usize - 1);
        // SAFETY: caller buffer holds `name_len` UTF-16 units.
        unsafe {
            core::ptr::copy_nonoverlapping(units.as_ptr(), name, n);
            name.add(n).write(0);
        }
    }
    TRUE
}

/// `InternetGetLastResponseInfoW`: no extended server error string is queued.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetGetLastResponseInfoW(error: *mut u32, buf: *mut u16, len: *mut u32) -> i32 {
    if len.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    if !error.is_null() {
        // SAFETY: caller DWORD pointer.
        unsafe { error.write_unaligned(0) };
    }
    // SAFETY: caller length pointer.
    let room = unsafe { len.read_unaligned() };
    if buf.is_null() || room == 0 {
        // SAFETY: as above.
        unsafe { len.write_unaligned(1) };
        return fail(ERROR_INSUFFICIENT_BUFFER);
    }
    // SAFETY: caller buffer holds at least 1 WCHAR.
    unsafe {
        buf.write_unaligned(0);
        len.write_unaligned(0);
    }
    TRUE
}

/// `InternetGetLastResponseInfoA`: no extended server error string is queued.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn InternetGetLastResponseInfoA(error: *mut u32, buf: *mut u8, len: *mut u32) -> i32 {
    if len.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    if !error.is_null() {
        // SAFETY: caller DWORD pointer.
        unsafe { error.write_unaligned(0) };
    }
    // SAFETY: caller length pointer.
    let room = unsafe { len.read_unaligned() };
    if buf.is_null() || room == 0 {
        // SAFETY: as above.
        unsafe { len.write_unaligned(1) };
        return fail(ERROR_INSUFFICIENT_BUFFER);
    }
    // SAFETY: caller buffer holds at least 1 byte.
    unsafe {
        buf.write_unaligned(0);
        len.write_unaligned(0);
    }
    TRUE
}

/// `InternetCloseHandle`.
#[unsafe(no_mangle)]
pub extern "system" fn InternetCloseHandle(h: Handle) -> i32 {
    DECODED.with(|list| list.retain(|(x, _, _)| *x != h));
    ret(inet::close_handle(h))
}

/// The entry point (`DllMain`): nothing to set up.
#[unsafe(no_mangle)]
pub extern "system" fn wininet_main(_module: *mut u8, _reason: u32, _reserved: *mut u8) -> i32 {
    TRUE
}

mod delayed;

mod apps;
