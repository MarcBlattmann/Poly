//! Poly's own `CFNetwork.framework`: thin Mach-O dylib shim built for
//! `x86_64-apple-darwin` and linked via `rust-lld -flavor darwin` against
//! Poly's `libSystem`, `libobjc`, and `CoreFoundation`.
//!
//! Exports all 21 symbols Chrome for macOS (x86_64) imports from
//! `/System/Library/Frameworks/CFNetwork.framework/Versions/A/CFNetwork`, plus
//! direct-proxy and `CFHTTPMessage*`/`CFReadStream*` helpers backed by
//! `poly-cfnetwork`.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::string::String;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::{c_char, c_void};
use core::sync::atomic::AtomicU64;
use poly_cfnetwork::http::HttpMessage;
use poly_cfnetwork::proxy::NS_URL_SESSION_TASK_PRIORITY_HIGH;

type Ref = *const c_void;
type Boolean = u8;
type CFIndex = isize;
type CFTypeID = usize;

const CF_STRING_UTF8: u32 = 0x0800_0100;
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
    fn CFURLGetString(url: Ref) -> Ref;
    fn CFArrayCreate(alloc: Ref, values: *const Ref, num_values: CFIndex, callbacks: *const c_void) -> Ref;
    fn CFDictionaryCreate(
        alloc: Ref,
        keys: *const Ref,
        values: *const Ref,
        num_values: CFIndex,
        kcb: *const c_void,
        vcb: *const c_void,
    ) -> Ref;
    fn CFDataCreate(alloc: Ref, bytes: *const u8, length: CFIndex) -> Ref;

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

/// `NSURLSessionTaskPriorityHigh` (`Foundation/NSURLSession.h`, exported by CFNetwork).
#[unsafe(no_mangle)]
pub static NSURLSessionTaskPriorityHigh: f32 = NS_URL_SESSION_TASK_PRIORITY_HIGH;

// ---------------------------------------------------------------------------
// Proxy APIs
// ---------------------------------------------------------------------------

/// `_CFNetworkCopySystemProxySettings()`: returns an empty `CFDictionary`
/// indicating direct connection with no system proxy configured.
#[unsafe(no_mangle)]
pub extern "C" fn CFNetworkCopySystemProxySettings() -> Ref {
    // SAFETY: creates an empty immutable CFDictionary with standard type callbacks.
    unsafe {
        CFDictionaryCreate(
            core::ptr::null(),
            core::ptr::null(),
            core::ptr::null(),
            0,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    }
}

/// `_CFNetworkCopyProxiesForURL(url, proxy_settings)`: returns a 1-element
/// `CFArray` containing `{ kCFProxyTypeKey: kCFProxyTypeNone }`.
#[unsafe(no_mangle)]
pub extern "C" fn CFNetworkCopyProxiesForURL(_url: Ref, _proxy_settings: Ref) -> Ref {
    let key: Ref = (&raw const DATA_PROXY_TYPE_KEY).cast();
    let val: Ref = (&raw const DATA_PROXY_NONE).cast();
    // SAFETY: valid stack arrays of length 1 pointing to immortal static CFStrings.
    unsafe {
        let dict = CFDictionaryCreate(
            core::ptr::null(),
            &raw const key,
            &raw const val,
            1,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        );
        if dict.is_null() {
            return core::ptr::null();
        }
        let arr = CFArrayCreate(core::ptr::null(), &raw const dict, 1, &raw const kCFTypeArrayCallBacks);
        CFRelease(dict);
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

/// `_CFReadStreamCreateForHTTPRequest(alloc, request)`: returns null in v0
/// (Chrome uses its own network stack / BoringSSL sockets rather than CFReadStream).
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
