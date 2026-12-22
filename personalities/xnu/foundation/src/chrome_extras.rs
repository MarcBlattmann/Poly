//! Additional Foundation constants, geometry functions, and Objective-C
//! classes imported by real macOS applications (clean-room implementation
//! based on Apple's public Foundation API documentation).

use crate::collections;
use crate::objc_class::{self, ClassObj, Shared, define_class, m};
use crate::string;
use crate::sys;
use poly_foundation::geometry::{self, Point, Rect, Size};

// ---- Constant strings ------------------------------------------------------

#[repr(C)]
pub struct ConstStr {
    isa: *const u8,
    flags: u32,
    pad: u32,
    ptr: *const u8,
    len: isize,
}

// SAFETY: immutable static constant strings laid out in the CFSTR ABI.
unsafe impl Sync for ConstStr {}

macro_rules! fn_const_str {
    ($sym:ident = $text:literal) => {
        static $sym: ConstStr = ConstStr {
            isa: &raw const sys::__CFConstantStringClassReference,
            flags: 0x07C8,
            pad: 0,
            ptr: concat!($text, "\0").as_ptr(),
            len: $text.len() as isize,
        };
    };
}

fn_const_str!(DEBUG_DESC_ERR_KEY = "NSDebugDescription");
fn_const_str!(KVO_CHANGE_NEW_KEY = "new");
fn_const_str!(KEYED_ARCHIVE_ROOT_KEY = "root");
fn_const_str!(OSSTATUS_ERR_DOMAIN = "NSOSStatusErrorDomain");
fn_const_str!(THERMAL_STATE_NOTIF = "NSProcessInfoThermalStateDidChangeNotification");
fn_const_str!(PROGRESS_OP_DOWNLOADING = "NSProgressFileOperationKindDownloading");
fn_const_str!(PROGRESS_KIND_FILE = "NSProgressKindFile");
fn_const_str!(URL_ERR_DOMAIN = "NSURLErrorDomain");
fn_const_str!(USER_ACTIVITY_BROWSING_WEB = "NSUserActivityTypeBrowsingWeb");

#[unsafe(no_mangle)]
pub static NSDebugDescriptionErrorKey: Shared<*const ConstStr> = Shared(&raw const DEBUG_DESC_ERR_KEY);
#[unsafe(no_mangle)]
pub static NSKeyValueChangeNewKey: Shared<*const ConstStr> = Shared(&raw const KVO_CHANGE_NEW_KEY);
#[unsafe(no_mangle)]
pub static NSKeyedArchiveRootObjectKey: Shared<*const ConstStr> = Shared(&raw const KEYED_ARCHIVE_ROOT_KEY);
#[unsafe(no_mangle)]
pub static NSOSStatusErrorDomain: Shared<*const ConstStr> = Shared(&raw const OSSTATUS_ERR_DOMAIN);
#[unsafe(no_mangle)]
pub static NSProcessInfoThermalStateDidChangeNotification: Shared<*const ConstStr> =
    Shared(&raw const THERMAL_STATE_NOTIF);
#[unsafe(no_mangle)]
pub static NSProgressFileOperationKindDownloading: Shared<*const ConstStr> = Shared(&raw const PROGRESS_OP_DOWNLOADING);
#[unsafe(no_mangle)]
pub static NSProgressKindFile: Shared<*const ConstStr> = Shared(&raw const PROGRESS_KIND_FILE);
#[unsafe(no_mangle)]
pub static NSURLErrorDomain: Shared<*const ConstStr> = Shared(&raw const URL_ERR_DOMAIN);
#[unsafe(no_mangle)]
pub static NSUserActivityTypeBrowsingWeb: Shared<*const ConstStr> = Shared(&raw const USER_ACTIVITY_BROWSING_WEB);

// ---- Geometry constants & functions ----------------------------------------

#[unsafe(no_mangle)]
pub static NSZeroPoint: Point = geometry::ZERO_POINT;
#[unsafe(no_mangle)]
pub static NSZeroSize: Size = geometry::ZERO_SIZE;
#[unsafe(no_mangle)]
pub static NSZeroRect: Rect = geometry::ZERO_RECT;

#[unsafe(no_mangle)]
pub extern "C" fn NSContainsRect(a: Rect, b: Rect) -> i8 {
    i8::from(geometry::contains_rect(a, b))
}

#[unsafe(no_mangle)]
pub extern "C" fn NSEqualPoints(a: Point, b: Point) -> i8 {
    i8::from(geometry::equal_points(a, b))
}

#[unsafe(no_mangle)]
pub extern "C" fn NSEqualRects(a: Rect, b: Rect) -> i8 {
    i8::from(geometry::equal_rects(a, b))
}

#[unsafe(no_mangle)]
pub extern "C" fn NSEqualSizes(a: Size, b: Size) -> i8 {
    i8::from(geometry::equal_sizes(a, b))
}

#[unsafe(no_mangle)]
pub extern "C" fn NSInsetRect(r: Rect, dx: f64, dy: f64) -> Rect {
    geometry::inset_rect(r, dx, dy)
}

#[unsafe(no_mangle)]
pub extern "C" fn NSIntegralRect(r: Rect) -> Rect {
    geometry::integral_rect(r)
}

#[unsafe(no_mangle)]
pub extern "C" fn NSIntersectionRect(a: Rect, b: Rect) -> Rect {
    geometry::intersection_rect(a, b)
}

#[unsafe(no_mangle)]
pub extern "C" fn NSMouseInRect(p: Point, r: Rect, flipped: i8) -> i8 {
    i8::from(geometry::mouse_in_rect(p, r, flipped != 0))
}

#[unsafe(no_mangle)]
pub extern "C" fn NSOffsetRect(r: Rect, dx: f64, dy: f64) -> Rect {
    geometry::offset_rect(r, dx, dy)
}

#[unsafe(no_mangle)]
pub extern "C" fn NSPointInRect(p: Point, r: Rect) -> i8 {
    i8::from(geometry::point_in_rect(p, r))
}

#[unsafe(no_mangle)]
pub extern "C" fn NSStringFromPoint(p: Point) -> u64 {
    string::from_rust_str(&geometry::string_from_point(p))
}

#[unsafe(no_mangle)]
pub extern "C" fn NSStringFromRect(r: Rect) -> u64 {
    string::from_rust_str(&geometry::string_from_rect(r))
}

// ---- Objective-C class helpers ---------------------------------------------

extern "C" fn stub_init(this: u64, _cmd: u64) -> u64 {
    this
}

extern "C" fn stub_zero(_this: u64, _cmd: u64) -> u64 {
    0
}

extern "C" fn stub_empty_dict(_this: u64, _cmd: u64) -> u64 {
    collections::dict_from_pairs(&[])
}

extern "C" fn stub_empty_array(_this: u64, _cmd: u64) -> u64 {
    collections::array_from_slice(&[])
}

extern "C" fn stub_noop(_this: u64, _cmd: u64) {}

extern "C" fn stub_singleton(cls: u64, _cmd: u64) -> u64 {
    // SAFETY: allocate a lightweight singleton/instance of `cls`.
    let inst = unsafe { sys::class_createInstance(cls, 0) };
    objc_class::autorelease(inst)
}

// ---- Simple value-backed Objective-C classes -------------------------------

#[repr(C)]
struct AttributedStringObj {
    isa: *const ClassObj,
    string_obj: u64,
    attrs: u64,
}

extern "C" fn attr_init_with_string(this: u64, _cmd: u64, s: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: `this` is an `NSAttributedString` (or mutable subclass) instance (size 24).
    let o = unsafe { &mut *(this as *mut AttributedStringObj) };
    o.string_obj = if s != 0 { objc_class::retain(s) } else { string::from_rust_str_owned("") };
    o.attrs = objc_class::retain(collections::dict_from_pairs(&[]));
    this
}

extern "C" fn attr_init_with_string_attrs(this: u64, _cmd: u64, s: u64, attrs: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: `this` is an `NSAttributedString` instance (size 24).
    let o = unsafe { &mut *(this as *mut AttributedStringObj) };
    o.string_obj = if s != 0 { objc_class::retain(s) } else { string::from_rust_str_owned("") };
    o.attrs =
        if attrs != 0 { objc_class::retain(attrs) } else { objc_class::retain(collections::dict_from_pairs(&[])) };
    this
}

extern "C" fn attr_string(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: valid `AttributedStringObj`.
    let s = unsafe { (*(this as *const AttributedStringObj)).string_obj };
    if s != 0 { s } else { string::from_rust_str("") }
}

extern "C" fn attr_length(this: u64, _cmd: u64) -> usize {
    let s = attr_string(this, 0);
    if s == 0 { 0 } else { string::to_rust_string(s).encode_utf16().count() }
}

extern "C" fn attr_attrs(this: u64, _cmd: u64, _idx: usize, _eff: *mut u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: valid `AttributedStringObj`.
    let a = unsafe { (*(this as *const AttributedStringObj)).attrs };
    if a != 0 { a } else { collections::dict_from_pairs(&[]) }
}

extern "C" fn attr_dealloc(this: u64, _cmd: u64) {
    // SAFETY: valid `AttributedStringObj`.
    let o = unsafe { &mut *(this as *mut AttributedStringObj) };
    objc_class::release(o.string_obj);
    objc_class::release(o.attrs);
    // SAFETY: dispose via libobjc.
    unsafe { sys::object_dispose(this) };
}

#[repr(C)]
struct SortDescriptorObj {
    isa: *const ClassObj,
    key: u64,
    ascending: i8,
}

extern "C" fn sd_create(cls: u64, _cmd: u64, key: u64, ascending: i8) -> u64 {
    // SAFETY: allocate `NSSortDescriptor` instance (size 24).
    let inst = unsafe { sys::class_createInstance(cls, 0) };
    if inst != 0 {
        // SAFETY: valid `SortDescriptorObj`.
        let o = unsafe { &mut *(inst as *mut SortDescriptorObj) };
        o.key = objc_class::retain(key);
        o.ascending = ascending;
    }
    objc_class::autorelease(inst)
}

extern "C" fn sd_key(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `SortDescriptorObj`.
    unsafe { (*(this as *const SortDescriptorObj)).key }
}

extern "C" fn sd_ascending(this: u64, _cmd: u64) -> i8 {
    // SAFETY: valid `SortDescriptorObj`.
    unsafe { (*(this as *const SortDescriptorObj)).ascending }
}

#[repr(C)]
struct QueryItemObj {
    isa: *const ClassObj,
    name: u64,
    value: u64,
}

extern "C" fn qi_create(cls: u64, _cmd: u64, name: u64, value: u64) -> u64 {
    // SAFETY: allocate `NSURLQueryItem` instance (size 24).
    let inst = unsafe { sys::class_createInstance(cls, 0) };
    if inst != 0 {
        // SAFETY: valid `QueryItemObj`.
        let o = unsafe { &mut *(inst as *mut QueryItemObj) };
        o.name = objc_class::retain(name);
        o.value = objc_class::retain(value);
    }
    objc_class::autorelease(inst)
}

extern "C" fn qi_name(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `QueryItemObj`.
    unsafe { (*(this as *const QueryItemObj)).name }
}

extern "C" fn qi_value(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `QueryItemObj`.
    unsafe { (*(this as *const QueryItemObj)).value }
}

#[repr(C)]
struct URLRequestObj {
    isa: *const ClassObj,
    url: u64,
    method: u64,
    body: u64,
    headers: u64,
}

extern "C" fn req_create(cls: u64, _cmd: u64, url: u64) -> u64 {
    // SAFETY: allocate `NSURLRequest` instance (size 40).
    let inst = unsafe { sys::class_createInstance(cls, 0) };
    if inst != 0 {
        // SAFETY: valid `URLRequestObj`.
        let o = unsafe { &mut *(inst as *mut URLRequestObj) };
        o.url = objc_class::retain(url);
        o.method = string::from_rust_str_owned("GET");
    }
    objc_class::autorelease(inst)
}

extern "C" fn req_url(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `URLRequestObj`.
    unsafe { (*(this as *const URLRequestObj)).url }
}

extern "C" fn req_method(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `URLRequestObj`.
    unsafe { (*(this as *const URLRequestObj)).method }
}

extern "C" fn req_set_method(this: u64, _cmd: u64, method: u64) {
    // SAFETY: valid `URLRequestObj`.
    let o = unsafe { &mut *(this as *mut URLRequestObj) };
    objc_class::release(o.method);
    o.method = objc_class::retain(method);
}

extern "C" fn req_body(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `URLRequestObj`.
    unsafe { (*(this as *const URLRequestObj)).body }
}

extern "C" fn req_set_body(this: u64, _cmd: u64, body: u64) {
    // SAFETY: valid `URLRequestObj`.
    let o = unsafe { &mut *(this as *mut URLRequestObj) };
    objc_class::release(o.body);
    o.body = objc_class::retain(body);
}

#[repr(C)]
struct HTTPResponseObj {
    isa: *const ClassObj,
    url: u64,
    status_code: isize,
    headers: u64,
}

extern "C" fn resp_status(this: u64, _cmd: u64) -> isize {
    // SAFETY: valid `HTTPResponseObj`.
    unsafe { (*(this as *const HTTPResponseObj)).status_code }
}

extern "C" fn resp_headers(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `HTTPResponseObj`.
    let h = unsafe { (*(this as *const HTTPResponseObj)).headers };
    if h != 0 { h } else { collections::dict_from_pairs(&[]) }
}

// ---- Class definitions (32 classes) ----------------------------------------

macro_rules! simple_nsobject_class {
    ($mod_name:ident, $name:literal, $cls_sym:literal, $meta_sym:literal, [$($im:expr),* $(,)?], [$($cm:expr),* $(,)?]) => {
        pub mod $mod_name {
            use super::*;
            define_class! {
                name: $name,
                class_sym: $cls_sym,
                meta_sym: $meta_sym,
                class_ident: CLASS,
                meta_ident: META,
                super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
                super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
                instance_size: 16,
                instance_methods: [$($im),*],
                class_methods: [$($cm),*]
            }
        }
    };
}

simple_nsobject_class!(
    affine_transform,
    "NSAffineTransform",
    "OBJC_CLASS_$_NSAffineTransform",
    "OBJC_METACLASS_$_NSAffineTransform",
    [m!("init", "@16@0:8", stub_init)],
    [m!("transform", "@16@0:8", stub_singleton)]
);
simple_nsobject_class!(
    apple_event_descriptor,
    "NSAppleEventDescriptor",
    "OBJC_CLASS_$_NSAppleEventDescriptor",
    "OBJC_METACLASS_$_NSAppleEventDescriptor",
    [m!("init", "@16@0:8", stub_init)],
    [m!("nullDescriptor", "@16@0:8", stub_singleton)]
);
simple_nsobject_class!(
    apple_event_manager,
    "NSAppleEventManager",
    "OBJC_CLASS_$_NSAppleEventManager",
    "OBJC_METACLASS_$_NSAppleEventManager",
    [
        m!("setEventHandler:andSelector:forEventClass:andEventID:", "v40@0:8@16:24I32I36", stub_noop),
        m!("removeEventHandlerForEventClass:andEventID:", "v24@0:8I16I20", stub_noop),
        m!("currentAppleEvent", "@16@0:8", stub_zero),
        m!("currentReplyAppleEvent", "@16@0:8", stub_zero),
    ],
    [m!("sharedAppleEventManager", "@16@0:8", stub_singleton)]
);
simple_nsobject_class!(
    assertion_handler,
    "NSAssertionHandler",
    "OBJC_CLASS_$_NSAssertionHandler",
    "OBJC_METACLASS_$_NSAssertionHandler",
    [m!("init", "@16@0:8", stub_init)],
    [m!("currentHandler", "@16@0:8", stub_singleton)]
);

#[repr(C)]
#[derive(Clone, Copy)]
struct NSSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NSRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

extern "C" fn attr_size(this: u64, _cmd: u64) -> NSSize {
    let len = attr_length(this, 0);
    NSSize { width: (len as f64) * 7.0, height: 16.0 }
}

extern "C" fn attr_bounding_rect(this: u64, _cmd: u64, _size: NSSize, _opts: u64) -> NSRect {
    let sz = attr_size(this, 0);
    NSRect { x: 0.0, y: 0.0, w: sz.width, h: sz.height }
}

extern "C" fn attr_bounding_rect_ctx(this: u64, _cmd: u64, _size: NSSize, _opts: u64, _ctx: u64) -> NSRect {
    let sz = attr_size(this, 0);
    NSRect { x: 0.0, y: 0.0, w: sz.width, h: sz.height }
}

extern "C" fn attr_init_with_attr(this: u64, _cmd: u64, other: u64) -> u64 {
    let s = if other != 0 { attr_string(other, 0) } else { 0 };
    attr_init_with_string(this, 0, s)
}

extern "C" fn attr_copy(this: u64, _cmd: u64, _zone: u64) -> u64 {
    objc_class::retain(this)
}

extern "C" fn attr_noop_point(_this: u64, _cmd: u64, _pt: NSSize) {}
extern "C" fn attr_noop_rect(_this: u64, _cmd: u64, _r: NSRect) {}
extern "C" fn attr_noop0(_this: u64, _cmd: u64) {}
extern "C" fn attr_noop1(_this: u64, _cmd: u64, _a: u64) {}
extern "C" fn attr_noop_range2(_this: u64, _cmd: u64, _a: u64, _b: u64, _loc: usize, _len: usize) {}
extern "C" fn attr_noop_range1(_this: u64, _cmd: u64, _a: u64, _loc: usize, _len: usize) {}

pub mod attributed_string {
    use super::*;
    define_class! {
        name: "NSAttributedString",
        class_sym: "OBJC_CLASS_$_NSAttributedString",
        meta_sym: "OBJC_METACLASS_$_NSAttributedString",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 24,
        instance_methods: [
            m!("initWithString:", "@24@0:8@16", attr_init_with_string),
            m!("initWithString:attributes:", "@32@0:8@16@24", attr_init_with_string_attrs),
            m!("initWithAttributedString:", "@24@0:8@16", attr_init_with_attr),
            m!("string", "@16@0:8", attr_string),
            m!("length", "Q16@0:8", attr_length),
            m!("attributesAtIndex:effectiveRange:", "@32@0:8Q16^{_NSRange=QQ}24", attr_attrs),
            m!("size", "{CGSize=dd}16@0:8", attr_size),
            m!("boundingRectWithSize:options:", "{CGRect={CGPoint=dd}{CGSize=dd}}40@0:8{CGSize=dd}16q32", attr_bounding_rect),
            m!("boundingRectWithSize:options:context:", "{CGRect={CGPoint=dd}{CGSize=dd}}48@0:8{CGSize=dd}16q32@40", attr_bounding_rect_ctx),
            m!("drawAtPoint:", "v32@0:8{CGPoint=dd}16", attr_noop_point),
            m!("drawInRect:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", attr_noop_rect),
            m!("copyWithZone:", "@24@0:8^{_NSZone=}16", attr_copy),
            m!("mutableCopyWithZone:", "@24@0:8^{_NSZone=}16", attr_copy),
            m!("dealloc", "v16@0:8", attr_dealloc),
        ],
        class_methods: []
    }
}

pub mod mutable_attributed_string {
    use super::*;
    define_class! {
        name: "NSMutableAttributedString",
        class_sym: "OBJC_CLASS_$_NSMutableAttributedString",
        meta_sym: "OBJC_METACLASS_$_NSMutableAttributedString",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const attributed_string::CLASS.0,
        super_meta: &raw const attributed_string::META.0,
        instance_size: 24,
        instance_methods: [
            m!("addAttribute:value:range:", "v48@0:8@16@24{_NSRange=QQ}32", attr_noop_range2),
            m!("addAttributes:range:", "v40@0:8@16{_NSRange=QQ}24", attr_noop_range1),
            m!("setAttributes:range:", "v40@0:8@16{_NSRange=QQ}24", attr_noop_range1),
            m!("removeAttribute:range:", "v40@0:8@16{_NSRange=QQ}24", attr_noop_range1),
            m!("appendAttributedString:", "v24@0:8@16", attr_noop1),
            m!("beginEditing", "v16@0:8", attr_noop0),
            m!("endEditing", "v16@0:8", attr_noop0),
        ],
        class_methods: []
    }
}

simple_nsobject_class!(
    character_set,
    "NSCharacterSet",
    "OBJC_CLASS_$_NSCharacterSet",
    "OBJC_METACLASS_$_NSCharacterSet",
    [m!("init", "@16@0:8", stub_init)],
    [
        m!("whitespaceAndNewlineCharacterSet", "@16@0:8", stub_singleton),
        m!("whitespaceCharacterSet", "@16@0:8", stub_singleton),
        m!("decimalDigitCharacterSet", "@16@0:8", stub_singleton),
        m!("URLQueryAllowedCharacterSet", "@16@0:8", stub_singleton),
        m!("URLPathAllowedCharacterSet", "@16@0:8", stub_singleton),
    ]
);

pub mod constant_double_number {
    use super::*;
    define_class! {
        name: "NSConstantDoubleNumber",
        class_sym: "OBJC_CLASS_$_NSConstantDoubleNumber",
        meta_sym: "OBJC_METACLASS_$_NSConstantDoubleNumber",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const crate::number::NUMBER_CLASS.0,
        super_meta: &raw const crate::number::NUMBER_META.0,
        instance_size: 48,
        instance_methods: [],
        class_methods: []
    }
}

pub mod constant_integer_number {
    use super::*;
    define_class! {
        name: "NSConstantIntegerNumber",
        class_sym: "OBJC_CLASS_$_NSConstantIntegerNumber",
        meta_sym: "OBJC_METACLASS_$_NSConstantIntegerNumber",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const crate::number::NUMBER_CLASS.0,
        super_meta: &raw const crate::number::NUMBER_META.0,
        instance_size: 48,
        instance_methods: [],
        class_methods: []
    }
}

simple_nsobject_class!(
    date_formatter,
    "NSDateFormatter",
    "OBJC_CLASS_$_NSDateFormatter",
    "OBJC_METACLASS_$_NSDateFormatter",
    [m!("init", "@16@0:8", stub_init), m!("stringFromDate:", "@24@0:8@16", stub_zero)],
    []
);

pub mod distributed_notification_center {
    use super::*;
    use core::sync::atomic::{AtomicU64, Ordering};

    static DIST_DEFAULT_CENTER: AtomicU64 = AtomicU64::new(0);

    extern "C" fn dnc_default(_cls: u64, _cmd: u64) -> u64 {
        let cur = DIST_DEFAULT_CENTER.load(Ordering::Acquire);
        if cur != 0 {
            return cur;
        }
        // SAFETY: allocate and initialize singleton `NSDistributedNotificationCenter`.
        let inst = unsafe { sys::class_createInstance((&raw const CLASS.0) as u64, 0) };
        let inst = objc_class::send0(inst, objc_class::sel(b"init\0"));
        match DIST_DEFAULT_CENTER.compare_exchange(0, inst, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => inst,
            Err(existing) => {
                objc_class::release(inst);
                existing
            }
        }
    }
    extern "C" fn dnc_for_type(cls: u64, cmd: u64, _ty: u64) -> u64 {
        dnc_default(cls, cmd)
    }
    extern "C" fn dnc_add_susp(_this: u64, _cmd: u64, _obs: u64, _sel: u64, _name: u64, _obj: u64, _susp: u64) {}
    extern "C" fn dnc_post_opts(_this: u64, _cmd: u64, _name: u64, _obj: u64, _info: u64, _opts: u64) {}
    extern "C" fn dnc_set_susp(_this: u64, _cmd: u64, _susp: i8) {}
    extern "C" fn dnc_susp(_this: u64, _cmd: u64) -> i8 {
        0
    }
    define_class! {
        name: "NSDistributedNotificationCenter",
        class_sym: "OBJC_CLASS_$_NSDistributedNotificationCenter",
        meta_sym: "OBJC_METACLASS_$_NSDistributedNotificationCenter",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const crate::runtime::notification_center::CLASS.0,
        super_meta: &raw const crate::runtime::notification_center::META.0,
        instance_size: 16,
        instance_methods: [
            m!("addObserver:selector:name:object:suspensionBehavior:", "v56@0:8@16:24@32@40Q48", dnc_add_susp),
            m!("postNotificationName:object:userInfo:deliverImmediately:", "v44@0:8@16@24@32c40", dnc_post_opts),
            m!("postNotificationName:object:userInfo:options:", "v48@0:8@16@24@32Q40", dnc_post_opts),
            m!("setSuspended:", "v20@0:8c16", dnc_set_susp),
            m!("suspended", "c16@0:8", dnc_susp),
        ],
        class_methods: [
            m!("defaultCenter", "@16@0:8", dnc_default),
            m!("notificationCenterForType:", "@24@0:8@16", dnc_for_type),
        ]
    }
}

pub mod http_url_response {
    use super::*;
    define_class! {
        name: "NSHTTPURLResponse",
        class_sym: "OBJC_CLASS_$_NSHTTPURLResponse",
        meta_sym: "OBJC_METACLASS_$_NSHTTPURLResponse",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 32,
        instance_methods: [
            m!("statusCode", "q16@0:8", resp_status),
            m!("allHeaderFields", "@16@0:8", resp_headers),
        ],
        class_methods: []
    }
}

simple_nsobject_class!(
    json_serialization,
    "NSJSONSerialization",
    "OBJC_CLASS_$_NSJSONSerialization",
    "OBJC_METACLASS_$_NSJSONSerialization",
    [],
    [
        m!("JSONObjectWithData:options:error:", "@40@0:8@16Q24^@32", stub_zero),
        m!("dataWithJSONObject:options:error:", "@40@0:8@16Q24^@32", stub_zero),
        m!("isValidJSONObject:", "c24@0:8@16", stub_zero),
    ]
);
simple_nsobject_class!(
    keyed_archiver,
    "NSKeyedArchiver",
    "OBJC_CLASS_$_NSKeyedArchiver",
    "OBJC_METACLASS_$_NSKeyedArchiver",
    [m!("init", "@16@0:8", stub_init)],
    [m!("archivedDataWithRootObject:requiringSecureCoding:error:", "@36@0:8@16c20^@28", stub_zero)]
);
simple_nsobject_class!(
    keyed_unarchiver,
    "NSKeyedUnarchiver",
    "OBJC_CLASS_$_NSKeyedUnarchiver",
    "OBJC_METACLASS_$_NSKeyedUnarchiver",
    [m!("init", "@16@0:8", stub_init)],
    [m!("unarchivedObjectOfClass:fromData:error:", "@40@0:8#16@24^@32", stub_zero)]
);
simple_nsobject_class!(
    layout_constraint,
    "NSLayoutConstraint",
    "OBJC_CLASS_$_NSLayoutConstraint",
    "OBJC_METACLASS_$_NSLayoutConstraint",
    [m!("init", "@16@0:8", stub_init)],
    [m!("activateConstraints:", "v24@0:8@16", stub_noop)]
);

pub mod url_request {
    use super::*;
    define_class! {
        name: "NSURLRequest",
        class_sym: "OBJC_CLASS_$_NSURLRequest",
        meta_sym: "OBJC_METACLASS_$_NSURLRequest",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 40,
        instance_methods: [
            m!("URL", "@16@0:8", req_url),
            m!("HTTPMethod", "@16@0:8", req_method),
            m!("HTTPBody", "@16@0:8", req_body),
            m!("allHTTPHeaderFields", "@16@0:8", stub_empty_dict),
        ],
        class_methods: [m!("requestWithURL:", "@24@0:8@16", req_create)]
    }
}

pub mod mutable_url_request {
    use super::*;
    define_class! {
        name: "NSMutableURLRequest",
        class_sym: "OBJC_CLASS_$_NSMutableURLRequest",
        meta_sym: "OBJC_METACLASS_$_NSMutableURLRequest",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const url_request::CLASS.0,
        super_meta: &raw const url_request::META.0,
        instance_size: 40,
        instance_methods: [
            m!("setHTTPMethod:", "v24@0:8@16", req_set_method),
            m!("setHTTPBody:", "v24@0:8@16", req_set_body),
        ],
        class_methods: []
    }
}

simple_nsobject_class!(
    number_formatter,
    "NSNumberFormatter",
    "OBJC_CLASS_$_NSNumberFormatter",
    "OBJC_METACLASS_$_NSNumberFormatter",
    [m!("init", "@16@0:8", stub_init), m!("stringFromNumber:", "@24@0:8@16", stub_zero)],
    []
);
simple_nsobject_class!(
    predicate,
    "NSPredicate",
    "OBJC_CLASS_$_NSPredicate",
    "OBJC_METACLASS_$_NSPredicate",
    [m!("evaluateWithObject:", "c24@0:8@16", stub_zero)],
    [m!("predicateWithValue:", "@20@0:8c16", stub_singleton)]
);
simple_nsobject_class!(
    progress,
    "NSProgress",
    "OBJC_CLASS_$_NSProgress",
    "OBJC_METACLASS_$_NSProgress",
    [m!("init", "@16@0:8", stub_init), m!("cancel", "v16@0:8", stub_noop)],
    [m!("progressWithTotalUnitCount:", "@24@0:8q16", stub_singleton)]
);
simple_nsobject_class!(
    property_list_serialization,
    "NSPropertyListSerialization",
    "OBJC_CLASS_$_NSPropertyListSerialization",
    "OBJC_METACLASS_$_NSPropertyListSerialization",
    [],
    [
        m!("propertyListWithData:options:format:error:", "@48@0:8@16Q24^Q32^@40", stub_zero),
        m!("dataWithPropertyList:format:options:error:", "@48@0:8@16Q24Q32^@40", stub_zero),
    ]
);
simple_nsobject_class!(
    script_class_description,
    "NSScriptClassDescription",
    "OBJC_CLASS_$_NSScriptClassDescription",
    "OBJC_METACLASS_$_NSScriptClassDescription",
    [m!("init", "@16@0:8", stub_init)],
    []
);
simple_nsobject_class!(
    script_command,
    "NSScriptCommand",
    "OBJC_CLASS_$_NSScriptCommand",
    "OBJC_METACLASS_$_NSScriptCommand",
    [m!("init", "@16@0:8", stub_init), m!("evaluatedArguments", "@16@0:8", stub_empty_dict)],
    []
);

pub mod sort_descriptor {
    use super::*;
    define_class! {
        name: "NSSortDescriptor",
        class_sym: "OBJC_CLASS_$_NSSortDescriptor",
        meta_sym: "OBJC_METACLASS_$_NSSortDescriptor",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 24,
        instance_methods: [
            m!("key", "@16@0:8", sd_key),
            m!("ascending", "c16@0:8", sd_ascending),
        ],
        class_methods: [m!("sortDescriptorWithKey:ascending:", "@28@0:8@16c24", sd_create)]
    }
}

simple_nsobject_class!(
    task,
    "NSTask",
    "OBJC_CLASS_$_NSTask",
    "OBJC_METACLASS_$_NSTask",
    [m!("init", "@16@0:8", stub_init), m!("terminate", "v16@0:8", stub_noop)],
    []
);

pub mod url_query_item {
    use super::*;
    define_class! {
        name: "NSURLQueryItem",
        class_sym: "OBJC_CLASS_$_NSURLQueryItem",
        meta_sym: "OBJC_METACLASS_$_NSURLQueryItem",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 24,
        instance_methods: [
            m!("name", "@16@0:8", qi_name),
            m!("value", "@16@0:8", qi_value),
        ],
        class_methods: [m!("queryItemWithName:value:", "@32@0:8@16@24", qi_create)]
    }
}

simple_nsobject_class!(
    url_session,
    "NSURLSession",
    "OBJC_CLASS_$_NSURLSession",
    "OBJC_METACLASS_$_NSURLSession",
    [m!("init", "@16@0:8", stub_init), m!("invalidateAndCancel", "v16@0:8", stub_noop)],
    [m!("sharedSession", "@16@0:8", stub_singleton), m!("sessionWithConfiguration:", "@24@0:8@16", stub_singleton),]
);
simple_nsobject_class!(
    url_session_configuration,
    "NSURLSessionConfiguration",
    "OBJC_CLASS_$_NSURLSessionConfiguration",
    "OBJC_METACLASS_$_NSURLSessionConfiguration",
    [m!("init", "@16@0:8", stub_init)],
    [
        m!("defaultSessionConfiguration", "@16@0:8", stub_singleton),
        m!("ephemeralSessionConfiguration", "@16@0:8", stub_singleton),
    ]
);
simple_nsobject_class!(
    unique_id_specifier,
    "NSUniqueIDSpecifier",
    "OBJC_CLASS_$_NSUniqueIDSpecifier",
    "OBJC_METACLASS_$_NSUniqueIDSpecifier",
    [m!("init", "@16@0:8", stub_init)],
    []
);
simple_nsobject_class!(
    user_notification,
    "NSUserNotification",
    "OBJC_CLASS_$_NSUserNotification",
    "OBJC_METACLASS_$_NSUserNotification",
    [
        m!("init", "@16@0:8", stub_init),
        m!("title", "@16@0:8", stub_zero),
        m!("setTitle:", "v24@0:8@16", stub_noop),
        m!("subtitle", "@16@0:8", stub_zero),
        m!("setSubtitle:", "v24@0:8@16", stub_noop),
        m!("informativeText", "@16@0:8", stub_zero),
        m!("setInformativeText:", "v24@0:8@16", stub_noop),
        m!("identifier", "@16@0:8", stub_zero),
        m!("setIdentifier:", "v24@0:8@16", stub_noop),
        m!("userInfo", "@16@0:8", stub_empty_dict),
        m!("setUserInfo:", "v24@0:8@16", stub_noop),
        m!("soundName", "@16@0:8", stub_zero),
        m!("setSoundName:", "v24@0:8@16", stub_noop),
        m!("hasActionButton", "c16@0:8", stub_zero),
        m!("setHasActionButton:", "v20@0:8c16", stub_noop),
        m!("actionButtonTitle", "@16@0:8", stub_zero),
        m!("setActionButtonTitle:", "v24@0:8@16", stub_noop),
        m!("otherButtonTitle", "@16@0:8", stub_zero),
        m!("setOtherButtonTitle:", "v24@0:8@16", stub_noop),
    ],
    []
);
simple_nsobject_class!(
    user_notification_center,
    "NSUserNotificationCenter",
    "OBJC_CLASS_$_NSUserNotificationCenter",
    "OBJC_METACLASS_$_NSUserNotificationCenter",
    [
        m!("delegate", "@16@0:8", stub_zero),
        m!("setDelegate:", "v24@0:8@16", stub_noop),
        m!("deliveredNotifications", "@16@0:8", stub_empty_array),
        m!("scheduledNotifications", "@16@0:8", stub_empty_array),
        m!("deliverNotification:", "v24@0:8@16", stub_noop),
        m!("scheduleNotification:", "v24@0:8@16", stub_noop),
        m!("removeDeliveredNotification:", "v24@0:8@16", stub_noop),
        m!("removeScheduledNotification:", "v24@0:8@16", stub_noop),
        m!("removeAllDeliveredNotifications", "v16@0:8", stub_noop),
    ],
    [m!("defaultUserNotificationCenter", "@16@0:8", stub_singleton)]
);
