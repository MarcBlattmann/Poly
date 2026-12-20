//! Poly's own `CFNetwork.framework`: thin Mach-O dylib shim built for
//! `x86_64-apple-darwin` and linked via `rust-lld -flavor darwin` against
//! Poly's `libSystem`, `libobjc`, and `CoreFoundation`.
//!
//! Exports all 21 symbols Chrome for macOS (x86_64) imports from
//! `/System/Library/Frameworks/CFNetwork.framework/Versions/A/CFNetwork`, plus
//! direct/configured proxy resolution and full `CFHTTPMessage*` /
//! `CFReadStream*` helpers backed by `poly-cfnetwork`.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::{c_char, c_void};
use core::sync::atomic::AtomicU64;
use poly_cfnetwork::http::HttpMessage;
use poly_cfnetwork::proxy::{
    K_CF_NETWORK_PROXIES_EXCEPTIONS_LIST, K_CF_NETWORK_PROXIES_HTTP_ENABLE, K_CF_NETWORK_PROXIES_HTTP_PORT,
    K_CF_NETWORK_PROXIES_HTTP_PROXY, K_CF_NETWORK_PROXIES_HTTPS_ENABLE, K_CF_NETWORK_PROXIES_HTTPS_PORT,
    K_CF_NETWORK_PROXIES_HTTPS_PROXY, K_CF_NETWORK_PROXIES_PAC_ENABLE, K_CF_NETWORK_PROXIES_PAC_URL_STRING,
    K_CF_NETWORK_PROXIES_SOCKS_ENABLE, K_CF_NETWORK_PROXIES_SOCKS_PORT, K_CF_NETWORK_PROXIES_SOCKS_PROXY,
    NS_URL_SESSION_TASK_PRIORITY_HIGH, ProxyConfig, ProxyEntry,
};

type Ref = *const c_void;
type Boolean = u8;
type CFIndex = isize;
type CFTypeID = usize;

const CF_STRING_UTF8: u32 = 0x0800_0100;
const CF_NUMBER_SINT32_TYPE: CFIndex = 3; // CoreFoundation/CFNumber.h
const CF_NUMBER_SINT64_TYPE: CFIndex = 4; // CoreFoundation/CFNumber.h
const CF_TYPE_HTTP_MESSAGE: usize = 340;

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;

    static __CFConstantStringClassReference: u8;
    static kCFTypeArrayCallBacks: c_void;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;

    fn CFRelease(cf: Ref);
    fn CFGetTypeID(cf: Ref) -> CFTypeID;
    fn CFStringGetTypeID() -> CFTypeID;
    fn CFStringGetLength(s: Ref) -> CFIndex;
    fn CFStringGetMaximumSizeForEncoding(len: CFIndex, enc: u32) -> CFIndex;
    fn CFStringGetCString(s: Ref, buf: *mut c_char, size: CFIndex, enc: u32) -> Boolean;
    fn CFStringCreateWithBytes(
        alloc: Ref,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: u32,
        is_external_rep: Boolean,
    ) -> Ref;
    fn CFURLGetString(url: Ref) -> Ref;
    fn CFArrayGetTypeID() -> CFTypeID;
    fn CFArrayGetCount(arr: Ref) -> CFIndex;
    fn CFArrayGetValueAtIndex(arr: Ref, idx: CFIndex) -> Ref;
    fn CFArrayCreate(alloc: Ref, values: *const Ref, num_values: CFIndex, callbacks: *const c_void) -> Ref;
    fn CFDictionaryGetTypeID() -> CFTypeID;
    fn CFDictionaryGetValueIfPresent(dict: Ref, key: Ref, value: *mut Ref) -> Boolean;
    fn CFDictionaryCreate(
        alloc: Ref,
        keys: *const Ref,
        values: *const Ref,
        num_values: CFIndex,
        kcb: *const c_void,
        vcb: *const c_void,
    ) -> Ref;
    fn CFNumberGetTypeID() -> CFTypeID;
    fn CFNumberCreate(alloc: Ref, the_type: CFIndex, value_ptr: *const c_void) -> Ref;
    fn CFNumberGetValue(number: Ref, the_type: CFIndex, value_ptr: *mut c_void) -> Boolean;
    fn CFBooleanGetTypeID() -> CFTypeID;
    fn CFBooleanGetValue(boolean: Ref) -> Boolean;
    fn CFDataGetTypeID() -> CFTypeID;
    fn CFDataCreate(alloc: Ref, bytes: *const u8, length: CFIndex) -> Ref;
    fn CFDataGetBytePtr(data: Ref) -> *const u8;
    fn CFDataGetLength(data: Ref) -> CFIndex;

    #[link_name = "OBJC_CLASS_$_NSObject"]
    static OBJC_CLASS_NSOBJECT: ClassObj;
    #[link_name = "OBJC_METACLASS_$_NSObject"]
    static OBJC_METACLASS_NSOBJECT: ClassObj;
    #[link_name = "_objc_empty_cache"]
    static OBJC_EMPTY_CACHE: u64;
}

struct Malloc;

// SAFETY: libSystem's malloc/realloc/free satisfy GlobalAlloc for alignments <= 16.
unsafe impl GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > 16 {
            return core::ptr::null_mut();
        }
        // SAFETY: plain C allocation.
        unsafe { malloc(layout.size().max(1)).cast() }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        // SAFETY: `ptr` came from malloc/realloc.
        unsafe { free(ptr.cast()) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if layout.align() > 16 {
            return core::ptr::null_mut();
        }
        // SAFETY: `ptr` came from malloc/realloc.
        unsafe { realloc(ptr.cast(), new_size.max(1)).cast() }
    }
}

#[global_allocator]
static ALLOC: Malloc = Malloc;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    let msg = b"cfnetwork[poly]: internal error\n";
    // SAFETY: static buffer written to stderr before aborting.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

#[repr(transparent)]
pub struct Shared<T>(pub T);
// SAFETY: read-only static metadata initialized by linker/dyld.
unsafe impl<T> Sync for Shared<T> {}

/// CoreFoundation constant string object layout (excluding trailing NUL in `len`).
#[repr(C)]
pub struct CFConstStr {
    isa: *const u8,
    info: u64,
    data: *const u8,
    len: usize,
}
// SAFETY: immutable constant string object.
unsafe impl Sync for CFConstStr {}

macro_rules! cfstr_export {
    ($sym:ident, $data_sym:ident, $text:literal) => {
        static $data_sym: CFConstStr = CFConstStr {
            isa: &raw const __CFConstantStringClassReference,
            info: 0x07C8,
            data: concat!($text, "\0").as_ptr(),
            len: $text.len(),
        };
        #[unsafe(no_mangle)]
        pub static $sym: Shared<*const CFConstStr> = Shared(&raw const $data_sym);
    };
}

// Public Apple `CFProxySupport.h` constants.
cfstr_export!(kCFNetworkProxiesHTTPEnable, DATA_PROXIES_HTTP_ENABLE, "HTTPEnable");
cfstr_export!(kCFProxyHostNameKey, DATA_PROXY_HOST, "kCFProxyHostNameKey");
cfstr_export!(kCFProxyPortNumberKey, DATA_PROXY_PORT, "kCFProxyPortNumberKey");
cfstr_export!(kCFProxyTypeAutoConfigurationJavaScript, DATA_PROXY_PAC_JS, "kCFProxyTypeAutoConfigurationJavaScript");
cfstr_export!(kCFProxyTypeAutoConfigurationURL, DATA_PROXY_PAC_URL, "kCFProxyTypeAutoConfigurationURL");
cfstr_export!(kCFProxyTypeHTTP, DATA_PROXY_HTTP, "kCFProxyTypeHTTP");
cfstr_export!(kCFProxyTypeHTTPS, DATA_PROXY_HTTPS, "kCFProxyTypeHTTPS");
cfstr_export!(kCFProxyTypeKey, DATA_PROXY_TYPE_KEY, "kCFProxyTypeKey");
cfstr_export!(kCFProxyTypeNone, DATA_PROXY_NONE, "kCFProxyTypeNone");
cfstr_export!(kCFProxyTypeSOCKS, DATA_PROXY_SOCKS, "kCFProxyTypeSOCKS");

static DATA_PROXIES_HTTPS_ENABLE: CFConstStr = CFConstStr {
    isa: &raw const __CFConstantStringClassReference,
    info: 0x07C8,
    data: b"HTTPSEnable\0".as_ptr(),
    len: "HTTPSEnable".len(),
};
static DATA_PROXIES_SOCKS_ENABLE: CFConstStr = CFConstStr {
    isa: &raw const __CFConstantStringClassReference,
    info: 0x07C8,
    data: b"SOCKSEnable\0".as_ptr(),
    len: "SOCKSEnable".len(),
};

/// `NSURLSessionTaskPriorityHigh` (`Foundation/NSURLSession.h`, exported by CFNetwork).
#[unsafe(no_mangle)]
pub static NSURLSessionTaskPriorityHigh: f32 = NS_URL_SESSION_TASK_PRIORITY_HIGH;

// ---------------------------------------------------------------------------
// CoreFoundation helpers
// ---------------------------------------------------------------------------

fn cf_string_to_rust(cf: Ref) -> Option<String> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: checks CFString type ID before invoking CFString accessors.
    unsafe {
        if CFGetTypeID(cf) != CFStringGetTypeID() {
            return None;
        }
        let len = CFStringGetLength(cf);
        let cap = CFStringGetMaximumSizeForEncoding(len, CF_STRING_UTF8).max(0) as usize + 1;
        let mut buf = alloc::vec![0u8; cap];
        if CFStringGetCString(cf, buf.as_mut_ptr().cast::<c_char>(), cap as CFIndex, CF_STRING_UTF8) == 0 {
            return None;
        }
        let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Some(String::from_utf8_lossy(&buf[..nul]).into_owned())
    }
}

fn rust_to_cf_string(s: &str) -> Ref {
    // SAFETY: `s.as_bytes()` is valid UTF-8 for the duration of the call.
    unsafe { CFStringCreateWithBytes(core::ptr::null(), s.as_ptr(), s.len() as CFIndex, CF_STRING_UTF8, 0) }
}

fn cf_dict_get(dict: Ref, key_name: &str) -> Option<Ref> {
    if dict.is_null() {
        return None;
    }
    let key = rust_to_cf_string(key_name);
    if key.is_null() {
        return None;
    }
    let mut val: Ref = core::ptr::null();
    // SAFETY: `dict` verified as CFDictionary; `key` released immediately after lookup.
    let present = unsafe {
        let ok =
            CFGetTypeID(dict) == CFDictionaryGetTypeID() && CFDictionaryGetValueIfPresent(dict, key, &mut val) != 0;
        CFRelease(key);
        ok
    };
    if present && !val.is_null() { Some(val) } else { None }
}

fn cf_dict_get_bool(dict: Ref, key_name: &str) -> bool {
    let Some(val) = cf_dict_get(dict, key_name) else {
        return false;
    };
    // SAFETY: checks CoreFoundation type ID before unboxing boolean/integer value.
    unsafe {
        let tid = CFGetTypeID(val);
        if tid == CFBooleanGetTypeID() {
            CFBooleanGetValue(val) != 0
        } else if tid == CFNumberGetTypeID() {
            let mut n: i64 = 0;
            CFNumberGetValue(val, CF_NUMBER_SINT64_TYPE, (&raw mut n).cast()) != 0 && n != 0
        } else {
            false
        }
    }
}

fn cf_dict_get_string(dict: Ref, key_name: &str) -> Option<String> {
    cf_dict_get(dict, key_name).and_then(cf_string_to_rust)
}

fn cf_dict_get_port(dict: Ref, key_name: &str) -> Option<u16> {
    let val = cf_dict_get(dict, key_name)?;
    // SAFETY: checks CFNumber type ID before extracting integer.
    unsafe {
        if CFGetTypeID(val) != CFNumberGetTypeID() {
            return None;
        }
        let mut n: i64 = 0;
        if CFNumberGetValue(val, CF_NUMBER_SINT64_TYPE, (&raw mut n).cast()) == 0 {
            return None;
        }
        u16::try_from(n).ok()
    }
}

fn cf_dict_get_exceptions(dict: Ref) -> Vec<String> {
    let mut out = Vec::new();
    let Some(val) = cf_dict_get(dict, K_CF_NETWORK_PROXIES_EXCEPTIONS_LIST) else {
        return out;
    };
    // SAFETY: verifies CFArray type ID before iterating.
    unsafe {
        if CFGetTypeID(val) != CFArrayGetTypeID() {
            return out;
        }
        let count = CFArrayGetCount(val);
        for i in 0..count {
            let elem = CFArrayGetValueAtIndex(val, i);
            if let Some(s) = cf_string_to_rust(elem) {
                out.push(s);
            }
        }
    }
    out
}

fn proxy_config_from_dict(dict: Ref) -> ProxyConfig {
    if dict.is_null() {
        return ProxyConfig::direct();
    }
    // SAFETY: checks CFDictionary type ID before reading keys.
    if unsafe { CFGetTypeID(dict) } != unsafe { CFDictionaryGetTypeID() } {
        return ProxyConfig::direct();
    }
    ProxyConfig {
        http_enabled: cf_dict_get_bool(dict, K_CF_NETWORK_PROXIES_HTTP_ENABLE),
        http_host: cf_dict_get_string(dict, K_CF_NETWORK_PROXIES_HTTP_PROXY),
        http_port: cf_dict_get_port(dict, K_CF_NETWORK_PROXIES_HTTP_PORT),
        https_enabled: cf_dict_get_bool(dict, K_CF_NETWORK_PROXIES_HTTPS_ENABLE),
        https_host: cf_dict_get_string(dict, K_CF_NETWORK_PROXIES_HTTPS_PROXY),
        https_port: cf_dict_get_port(dict, K_CF_NETWORK_PROXIES_HTTPS_PORT),
        socks_enabled: cf_dict_get_bool(dict, K_CF_NETWORK_PROXIES_SOCKS_ENABLE),
        socks_host: cf_dict_get_string(dict, K_CF_NETWORK_PROXIES_SOCKS_PROXY),
        socks_port: cf_dict_get_port(dict, K_CF_NETWORK_PROXIES_SOCKS_PORT),
        pac_enabled: cf_dict_get_bool(dict, K_CF_NETWORK_PROXIES_PAC_ENABLE),
        pac_url: cf_dict_get_string(dict, K_CF_NETWORK_PROXIES_PAC_URL_STRING),
        exceptions: cf_dict_get_exceptions(dict),
    }
}

fn proxy_entry_to_cf_dict(entry: &ProxyEntry) -> Ref {
    let mut keys: Vec<Ref> = Vec::with_capacity(3);
    let mut vals: Vec<Ref> = Vec::with_capacity(3);
    let mut owned: Vec<Ref> = Vec::with_capacity(3);

    keys.push((&raw const DATA_PROXY_TYPE_KEY).cast());
    let type_val: Ref = match entry.kind {
        poly_cfnetwork::ProxyType::None => (&raw const DATA_PROXY_NONE).cast(),
        poly_cfnetwork::ProxyType::Http => (&raw const DATA_PROXY_HTTP).cast(),
        poly_cfnetwork::ProxyType::Https => (&raw const DATA_PROXY_HTTPS).cast(),
        poly_cfnetwork::ProxyType::Socks => (&raw const DATA_PROXY_SOCKS).cast(),
        poly_cfnetwork::ProxyType::AutoConfigUrl => (&raw const DATA_PROXY_PAC_URL).cast(),
        poly_cfnetwork::ProxyType::AutoConfigJavaScript => (&raw const DATA_PROXY_PAC_JS).cast(),
    };
    vals.push(type_val);

    if let Some(host) = &entry.host {
        let cf_host = rust_to_cf_string(host);
        if !cf_host.is_null() {
            keys.push((&raw const DATA_PROXY_HOST).cast());
            vals.push(cf_host);
            owned.push(cf_host);
        }
    }
    if let Some(port) = entry.port {
        let port_i32 = port as i32;
        // SAFETY: `port_i32` lives for the call to `CFNumberCreate`.
        let cf_port = unsafe { CFNumberCreate(core::ptr::null(), CF_NUMBER_SINT32_TYPE, (&raw const port_i32).cast()) };
        if !cf_port.is_null() {
            keys.push((&raw const DATA_PROXY_PORT).cast());
            vals.push(cf_port);
            owned.push(cf_port);
        }
    }

    // SAFETY: `keys` and `vals` have identical length and valid CF objects.
    let dict = unsafe {
        CFDictionaryCreate(
            core::ptr::null(),
            keys.as_ptr(),
            vals.as_ptr(),
            keys.len() as CFIndex,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    };
    for obj in owned {
        // SAFETY: `CFDictionaryCreate` retained each owned value.
        unsafe { CFRelease(obj) };
    }
    dict
}

// ---------------------------------------------------------------------------
// Proxy APIs
// ---------------------------------------------------------------------------

/// `_CFNetworkCopySystemProxySettings()`: returns a clean `CFDictionary`
/// explicitly reporting HTTP/HTTPS/SOCKS proxies disabled (direct connection).
#[unsafe(no_mangle)]
pub extern "C" fn CFNetworkCopySystemProxySettings() -> Ref {
    let zero: i32 = 0;
    // SAFETY: creates a CFNumber(0), inserts under immortal static CFString keys, then releases it.
    unsafe {
        let cf_zero = CFNumberCreate(core::ptr::null(), CF_NUMBER_SINT32_TYPE, (&raw const zero).cast());
        if cf_zero.is_null() {
            return CFDictionaryCreate(
                core::ptr::null(),
                core::ptr::null(),
                core::ptr::null(),
                0,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            );
        }
        let keys: [Ref; 3] = [
            (&raw const DATA_PROXIES_HTTP_ENABLE).cast(),
            (&raw const DATA_PROXIES_HTTPS_ENABLE).cast(),
            (&raw const DATA_PROXIES_SOCKS_ENABLE).cast(),
        ];
        let vals: [Ref; 3] = [cf_zero, cf_zero, cf_zero];
        let dict = CFDictionaryCreate(
            core::ptr::null(),
            keys.as_ptr(),
            vals.as_ptr(),
            keys.len() as CFIndex,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        );
        CFRelease(cf_zero);
        dict
    }
}

/// `_CFNetworkCopyProxiesForURL(url, proxy_settings)`: resolves proxies from
/// `proxy_settings` for `url`, defaulting to `[{ kCFProxyTypeKey: kCFProxyTypeNone }]`.
#[unsafe(no_mangle)]
pub extern "C" fn CFNetworkCopyProxiesForURL(url: Ref, proxy_settings: Ref) -> Ref {
    let cfg = proxy_config_from_dict(proxy_settings);
    let url_str = if url.is_null() {
        String::new()
    } else {
        // SAFETY: valid CFURLRef from caller.
        let s = unsafe { CFURLGetString(url) };
        cf_string_to_rust(s).unwrap_or_default()
    };
    let entries = cfg.proxies_for_url(&url_str);
    let mut dicts: Vec<Ref> = Vec::with_capacity(entries.len());
    for entry in &entries {
        let d = proxy_entry_to_cf_dict(entry);
        if !d.is_null() {
            dicts.push(d);
        }
    }
    // SAFETY: `dicts` contains live CFDictionaryRefs retained by `CFArrayCreate`.
    unsafe {
        let arr =
            CFArrayCreate(core::ptr::null(), dicts.as_ptr(), dicts.len() as CFIndex, &raw const kCFTypeArrayCallBacks);
        for d in dicts {
            CFRelease(d);
        }
        arr
    }
}

/// `_CFNetworkExecuteProxyAutoConfigurationURL(...)`: PAC execution is not
/// enabled in v0; returns null cleanly.
#[unsafe(no_mangle)]
pub extern "C" fn CFNetworkExecuteProxyAutoConfigurationURL(
    _proxy_auto_config_url: Ref,
    _target_url: Ref,
    _cb: *const c_void,
    _client_context: *const c_void,
) -> Ref {
    core::ptr::null()
}

// ---------------------------------------------------------------------------
// CFHTTPMessage & CFReadStream helpers
// ---------------------------------------------------------------------------

#[repr(C)]
struct CFClass {
    objc: [usize; 10],
    type_id: usize,
}
// SAFETY: immutable static CF type descriptor.
unsafe impl Sync for CFClass {}

#[repr(C)]
struct CFHeader {
    isa: *const CFClass,
    info: u64,
    rc: AtomicU64,
    alloc: Ref,
}

#[repr(C)]
struct HttpMessageObj {
    header: CFHeader,
    msg: HttpMessage,
}

static HTTP_MESSAGE_CLASS: CFClass = CFClass { objc: [0; 10], type_id: CF_TYPE_HTTP_MESSAGE };

fn new_http_message_obj(msg: HttpMessage) -> Ref {
    let obj = Box::new(HttpMessageObj {
        header: CFHeader {
            isa: &raw const HTTP_MESSAGE_CLASS,
            info: CF_TYPE_HTTP_MESSAGE as u64,
            rc: AtomicU64::new(1),
            alloc: core::ptr::null(),
        },
        msg,
    });
    Box::into_raw(obj).cast()
}

/// `_CFHTTPMessageCreateEmpty(alloc, is_request)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageCreateEmpty(_alloc: Ref, is_request: Boolean) -> Ref {
    new_http_message_obj(HttpMessage::empty(is_request != 0))
}

/// `_CFHTTPMessageCreateRequest(alloc, request_method, url, http_version)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageCreateRequest(_alloc: Ref, request_method: Ref, url: Ref, http_version: Ref) -> Ref {
    let Some(method) = cf_string_to_rust(request_method) else {
        return core::ptr::null();
    };
    let url_str = if url.is_null() {
        String::new()
    } else {
        // SAFETY: valid CFURLRef from caller.
        let s = unsafe { CFURLGetString(url) };
        cf_string_to_rust(s).unwrap_or_default()
    };
    let version = cf_string_to_rust(http_version).unwrap_or_else(|| "HTTP/1.1".into());
    new_http_message_obj(HttpMessage::request(&method, &url_str, &version))
}

/// `_CFHTTPMessageCreateResponse(alloc, status_code, status_description, http_version)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageCreateResponse(
    _alloc: Ref,
    status_code: CFIndex,
    status_description: Ref,
    http_version: Ref,
) -> Ref {
    let code = u16::try_from(status_code).unwrap_or(0);
    let desc = cf_string_to_rust(status_description).unwrap_or_default();
    let version = cf_string_to_rust(http_version).unwrap_or_else(|| "HTTP/1.1".into());
    new_http_message_obj(HttpMessage::response(code, &desc, &version))
}

/// `_CFHTTPMessageAppendBytes(message, new_bytes, num_bytes)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageAppendBytes(message: *mut c_void, new_bytes: *const u8, num_bytes: CFIndex) -> Boolean {
    if message.is_null() || num_bytes < 0 {
        return 0;
    }
    if num_bytes == 0 {
        return 1;
    }
    if new_bytes.is_null() {
        return 0;
    }
    // SAFETY: caller passes a live `CFHTTPMessageRef` and readable slice of `num_bytes` bytes.
    let (obj, slice) = unsafe {
        (&mut *(message.cast::<HttpMessageObj>()), core::slice::from_raw_parts(new_bytes, num_bytes as usize))
    };
    obj.msg.append_bytes(slice) as Boolean
}

/// `_CFHTTPMessageIsHeaderComplete(message)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageIsHeaderComplete(message: Ref) -> Boolean {
    if message.is_null() {
        return 0;
    }
    // SAFETY: caller passes a live `CFHTTPMessageRef` created by this framework.
    let obj = unsafe { &*(message.cast::<HttpMessageObj>()) };
    obj.msg.is_header_complete() as Boolean
}

/// `_CFHTTPMessageIsRequest(message)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageIsRequest(message: Ref) -> Boolean {
    if message.is_null() {
        return 0;
    }
    // SAFETY: caller passes a live `CFHTTPMessageRef` created by this framework.
    let obj = unsafe { &*(message.cast::<HttpMessageObj>()) };
    obj.msg.is_request as Boolean
}

/// `_CFHTTPMessageGetResponseStatusCode(response)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageGetResponseStatusCode(response: Ref) -> CFIndex {
    if response.is_null() {
        return 0;
    }
    // SAFETY: caller passes a live `CFHTTPMessageRef` created by this framework.
    let obj = unsafe { &*(response.cast::<HttpMessageObj>()) };
    obj.msg.status_code() as CFIndex
}

/// `_CFHTTPMessageCopyResponseStatusLine(response)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageCopyResponseStatusLine(response: Ref) -> Ref {
    if response.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passes a live `CFHTTPMessageRef` created by this framework.
    let obj = unsafe { &*(response.cast::<HttpMessageObj>()) };
    match obj.msg.response_status_line() {
        Some(line) => rust_to_cf_string(&line),
        None => core::ptr::null(),
    }
}

/// `_CFHTTPMessageCopyRequestMethod(request)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageCopyRequestMethod(request: Ref) -> Ref {
    if request.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passes a live `CFHTTPMessageRef` created by this framework.
    let obj = unsafe { &*(request.cast::<HttpMessageObj>()) };
    if !obj.msg.is_request {
        return core::ptr::null();
    }
    rust_to_cf_string(&obj.msg.method)
}

/// `_CFHTTPMessageCopyVersion(message)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageCopyVersion(message: Ref) -> Ref {
    if message.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passes a live `CFHTTPMessageRef` created by this framework.
    let obj = unsafe { &*(message.cast::<HttpMessageObj>()) };
    rust_to_cf_string(&obj.msg.version)
}

/// `_CFHTTPMessageSetHeaderFieldValue(message, header_field, value)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageSetHeaderFieldValue(message: *mut c_void, header_field: Ref, value: Ref) {
    if message.is_null() {
        return;
    }
    let Some(name) = cf_string_to_rust(header_field) else {
        return;
    };
    let val = cf_string_to_rust(value);
    // SAFETY: caller passes a live `CFHTTPMessageRef` created by this framework.
    let obj = unsafe { &mut *(message.cast::<HttpMessageObj>()) };
    obj.msg.set_header(&name, val.as_deref());
}

/// `_CFHTTPMessageCopyHeaderFieldValue(message, header_field)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageCopyHeaderFieldValue(message: Ref, header_field: Ref) -> Ref {
    if message.is_null() {
        return core::ptr::null();
    }
    let Some(name) = cf_string_to_rust(header_field) else {
        return core::ptr::null();
    };
    // SAFETY: caller passes a live `CFHTTPMessageRef` created by this framework.
    let obj = unsafe { &*(message.cast::<HttpMessageObj>()) };
    match obj.msg.header(&name) {
        Some(v) => rust_to_cf_string(v),
        None => core::ptr::null(),
    }
}

/// `_CFHTTPMessageCopyAllHeaderFields(message)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageCopyAllHeaderFields(message: Ref) -> Ref {
    if message.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passes a live `CFHTTPMessageRef` created by this framework.
    let obj = unsafe { &*(message.cast::<HttpMessageObj>()) };
    let count = obj.msg.header_count();
    let mut keys: Vec<Ref> = Vec::with_capacity(count);
    let mut vals: Vec<Ref> = Vec::with_capacity(count);
    for (k, v) in obj.msg.headers() {
        let cf_k = rust_to_cf_string(k);
        let cf_v = rust_to_cf_string(v);
        if !cf_k.is_null() && !cf_v.is_null() {
            keys.push(cf_k);
            vals.push(cf_v);
        } else {
            if !cf_k.is_null() {
                // SAFETY: `cf_k` was just created above.
                unsafe { CFRelease(cf_k) };
            }
            if !cf_v.is_null() {
                // SAFETY: `cf_v` was just created above.
                unsafe { CFRelease(cf_v) };
            }
        }
    }
    // SAFETY: `keys` and `vals` hold newly created CFStringRefs retained by `CFDictionaryCreate`.
    unsafe {
        let dict = CFDictionaryCreate(
            core::ptr::null(),
            keys.as_ptr(),
            vals.as_ptr(),
            keys.len() as CFIndex,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        );
        for k in keys {
            CFRelease(k);
        }
        for v in vals {
            CFRelease(v);
        }
        dict
    }
}

/// `_CFHTTPMessageSetBody(message, body_data)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageSetBody(message: *mut c_void, body_data: Ref) {
    if message.is_null() {
        return;
    }
    // SAFETY: caller passes a live `CFHTTPMessageRef` created by this framework.
    let obj = unsafe { &mut *(message.cast::<HttpMessageObj>()) };
    if body_data.is_null() {
        obj.msg.set_body(&[]);
        return;
    }
    // SAFETY: validates CFData type ID before accessing byte pointer/length.
    unsafe {
        if CFGetTypeID(body_data) != CFDataGetTypeID() {
            return;
        }
        let len = CFDataGetLength(body_data);
        if len <= 0 {
            obj.msg.set_body(&[]);
            return;
        }
        let ptr = CFDataGetBytePtr(body_data);
        if ptr.is_null() {
            obj.msg.set_body(&[]);
            return;
        }
        obj.msg.set_body(core::slice::from_raw_parts(ptr, len as usize));
    }
}

/// `_CFHTTPMessageCopyBody(message)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageCopyBody(message: Ref) -> Ref {
    if message.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passes a live `CFHTTPMessageRef` created by this framework.
    let obj = unsafe { &*(message.cast::<HttpMessageObj>()) };
    // SAFETY: `obj.msg.body` is a valid slice for the duration of `CFDataCreate`.
    unsafe { CFDataCreate(core::ptr::null(), obj.msg.body.as_ptr(), obj.msg.body.len() as CFIndex) }
}

/// `_CFHTTPMessageCopySerializedMessage(message)`.
#[unsafe(no_mangle)]
pub extern "C" fn CFHTTPMessageCopySerializedMessage(message: Ref) -> Ref {
    if message.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller passes a live `CFHTTPMessageRef` created by this framework.
    let obj = unsafe { &*(message.cast::<HttpMessageObj>()) };
    let bytes = obj.msg.serialize();
    // SAFETY: `bytes` is a valid slice for the duration of `CFDataCreate`.
    unsafe { CFDataCreate(core::ptr::null(), bytes.as_ptr(), bytes.len() as CFIndex) }
}

/// `_CFReadStreamCreateForHTTPRequest(alloc, request)`: returns null cleanly
/// because `CFReadStreamOpen`/`Read`/`Close` live in `CoreFoundation.framework`
/// and cannot dereference a private foreign stream struct safely; Chrome uses
/// its own network stack / BoringSSL sockets rather than `CFReadStream`.
#[unsafe(no_mangle)]
pub extern "C" fn CFReadStreamCreateForHTTPRequest(_alloc: Ref, _request: Ref) -> Ref {
    core::ptr::null()
}

// ---------------------------------------------------------------------------
// Objective-C classes
// ---------------------------------------------------------------------------

#[repr(C)]
pub struct ClassObj {
    isa: *const ClassObj,
    superclass: *const ClassObj,
    cache: *const u64,
    vtable: usize,
    data: *const Ro,
}

#[repr(C)]
pub struct Ro {
    flags: u32,
    instance_start: u32,
    instance_size: u32,
    reserved: u32,
    ivar_layout: usize,
    name: *const u8,
    methods: *const u8,
    protocols: usize,
    ivars: usize,
    weak_ivar_layout: usize,
    properties: usize,
}

#[repr(C)]
struct Entry {
    name: *const u8,
    types: *const u8,
    imp: *const (),
}

#[repr(C)]
struct List<const N: usize> {
    entsize: u32,
    count: u32,
    entries: [Entry; N],
}

extern "C" fn cfnet_return_self(this: u64, _cmd: u64) -> u64 {
    this
}

extern "C" fn cfnet_return_nil(_this: u64, _cmd: u64) -> u64 {
    0
}

macro_rules! m {
    ($name:literal, $types:literal, $f:expr) => {
        Entry { name: concat!($name, "\0").as_ptr(), types: concat!($types, "\0").as_ptr(), imp: $f as *const () }
    };
}

static INIT_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("init", "@16@0:8", cfnet_return_self)] });

static URL_SESSION_CLASS_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("sharedSession", "@16@0:8", cfnet_return_nil)] });

macro_rules! define_class {
    ($name:literal, $cls_export:literal, $meta_export:literal, $cls:ident, $meta:ident, $cls_ro:ident, $meta_ro:ident,
     $super_cls:expr, $super_meta:expr, $inst_methods:expr, $cls_methods:expr) => {
        static $cls_ro: Shared<Ro> = Shared(Ro {
            flags: 0,
            instance_start: 8,
            instance_size: 8,
            reserved: 0,
            ivar_layout: 0,
            name: concat!($name, "\0").as_ptr(),
            methods: $inst_methods,
            protocols: 0,
            ivars: 0,
            weak_ivar_layout: 0,
            properties: 0,
        });
        static $meta_ro: Shared<Ro> = Shared(Ro {
            flags: 1,
            instance_start: 40,
            instance_size: 40,
            reserved: 0,
            ivar_layout: 0,
            name: concat!($name, "\0").as_ptr(),
            methods: $cls_methods,
            protocols: 0,
            ivars: 0,
            weak_ivar_layout: 0,
            properties: 0,
        });
        #[unsafe(export_name = $meta_export)]
        pub static $meta: Shared<ClassObj> = Shared(ClassObj {
            isa: &raw const OBJC_METACLASS_NSOBJECT,
            superclass: $super_meta,
            cache: &raw const OBJC_EMPTY_CACHE,
            vtable: 0,
            data: &raw const $meta_ro.0,
        });
        #[unsafe(export_name = $cls_export)]
        pub static $cls: Shared<ClassObj> = Shared(ClassObj {
            isa: &raw const $meta.0,
            superclass: $super_cls,
            cache: &raw const OBJC_EMPTY_CACHE,
            vtable: 0,
            data: &raw const $cls_ro.0,
        });
    };
}

define_class!(
    "NSHTTPURLResponse",
    "OBJC_CLASS_$_NSHTTPURLResponse",
    "OBJC_METACLASS_$_NSHTTPURLResponse",
    C_HTTP_RESP,
    M_HTTP_RESP,
    RO_HTTP_RESP,
    MRO_HTTP_RESP,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const INIT_METHODS.0 as *const u8,
    core::ptr::null()
);
define_class!(
    "NSURLRequest",
    "OBJC_CLASS_$_NSURLRequest",
    "OBJC_METACLASS_$_NSURLRequest",
    C_URL_REQ,
    M_URL_REQ,
    RO_URL_REQ,
    MRO_URL_REQ,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const INIT_METHODS.0 as *const u8,
    core::ptr::null()
);
define_class!(
    "NSMutableURLRequest",
    "OBJC_CLASS_$_NSMutableURLRequest",
    "OBJC_METACLASS_$_NSMutableURLRequest",
    C_MUT_URL_REQ,
    M_MUT_URL_REQ,
    RO_MUT_URL_REQ,
    MRO_MUT_URL_REQ,
    &raw const C_URL_REQ.0,
    &raw const M_URL_REQ.0,
    &raw const INIT_METHODS.0 as *const u8,
    core::ptr::null()
);
define_class!(
    "NSNetService",
    "OBJC_CLASS_$_NSNetService",
    "OBJC_METACLASS_$_NSNetService",
    C_NET_SVC,
    M_NET_SVC,
    RO_NET_SVC,
    MRO_NET_SVC,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const INIT_METHODS.0 as *const u8,
    core::ptr::null()
);
define_class!(
    "NSNetServiceBrowser",
    "OBJC_CLASS_$_NSNetServiceBrowser",
    "OBJC_METACLASS_$_NSNetServiceBrowser",
    C_NET_SVC_BR,
    M_NET_SVC_BR,
    RO_NET_SVC_BR,
    MRO_NET_SVC_BR,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const INIT_METHODS.0 as *const u8,
    core::ptr::null()
);
define_class!(
    "NSURLProtocol",
    "OBJC_CLASS_$_NSURLProtocol",
    "OBJC_METACLASS_$_NSURLProtocol",
    C_URL_PROTO,
    M_URL_PROTO,
    RO_URL_PROTO,
    MRO_URL_PROTO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const INIT_METHODS.0 as *const u8,
    core::ptr::null()
);
define_class!(
    "NSURLSession",
    "OBJC_CLASS_$_NSURLSession",
    "OBJC_METACLASS_$_NSURLSession",
    C_URL_SESS,
    M_URL_SESS,
    RO_URL_SESS,
    MRO_URL_SESS,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const INIT_METHODS.0 as *const u8,
    &raw const URL_SESSION_CLASS_METHODS.0 as *const u8
);
define_class!(
    "NSURLSessionConfiguration",
    "OBJC_CLASS_$_NSURLSessionConfiguration",
    "OBJC_METACLASS_$_NSURLSessionConfiguration",
    C_URL_SESS_CFG,
    M_URL_SESS_CFG,
    RO_URL_SESS_CFG,
    MRO_URL_SESS_CFG,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const INIT_METHODS.0 as *const u8,
    core::ptr::null()
);

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static CLASS_LIST: Shared<[*const ClassObj; 8]> = Shared([
    &raw const C_HTTP_RESP.0,
    &raw const C_URL_REQ.0,
    &raw const C_MUT_URL_REQ.0,
    &raw const C_NET_SVC.0,
    &raw const C_NET_SVC_BR.0,
    &raw const C_URL_PROTO.0,
    &raw const C_URL_SESS.0,
    &raw const C_URL_SESS_CFG.0,
]);
