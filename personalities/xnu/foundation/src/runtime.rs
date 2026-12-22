//! `NSProcessInfo`, `NSRunLoop`, `NSTimer`, `NSNotificationCenter`,
//! `NSNotification`, `NSOperationQueue`, `NSThread`, and `NSUserDefaults`.

use crate::SpinCell;
use crate::collections;
use crate::number;
use crate::objc_class::{self, ClassObj, define_class, m};
use crate::string;
use crate::sys::{self, Ref};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use poly_foundation::notification::NotificationTable;
use poly_foundation::version::{DEFAULT_OS_BUILD, DEFAULT_OS_VERSION, OperatingSystemVersion};

// ---- NSProcessInfo ---------------------------------------------------------

static PROCESS_INFO: AtomicU64 = AtomicU64::new(0);
static UNIQUE_COUNTER: AtomicU64 = AtomicU64::new(1);

extern "C" fn c_process_info(_cls: u64, _cmd: u64) -> u64 {
    let cur = PROCESS_INFO.load(Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    // SAFETY: allocate singleton `NSProcessInfo`.
    let inst = unsafe { sys::class_createInstance(process_info::CLASS_PTR(), 0) };
    match PROCESS_INFO.compare_exchange(0, inst, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => inst,
        Err(existing) => {
            // SAFETY: dispose loser.
            unsafe { sys::object_dispose(inst) };
            existing
        }
    }
}

extern "C" fn ipi_pid(_this: u64, _cmd: u64) -> i32 {
    // SAFETY: plain BSD call.
    unsafe { sys::getpid() }
}

extern "C" fn ipi_host_name(_this: u64, _cmd: u64) -> u64 {
    string::from_rust_str("poly.local")
}

extern "C" fn ipi_processor_count(_this: u64, _cmd: u64) -> usize {
    4
}

extern "C" fn ipi_physical_memory(_this: u64, _cmd: u64) -> u64 {
    4 * 1024 * 1024 * 1024
}

extern "C" fn ipi_system_uptime(_this: u64, _cmd: u64) -> f64 {
    // SAFETY: plain CF time call.
    let t = unsafe { sys::CFAbsoluteTimeGetCurrent() };
    if t > 0.0 { t } else { 1.0 }
}

extern "C" fn ipi_unique_string(_this: u64, _cmd: u64) -> u64 {
    let n = UNIQUE_COUNTER.fetch_add(1, Ordering::Relaxed);
    // SAFETY: plain BSD call.
    let pid = unsafe { sys::getpid() };
    let s = alloc::format!("POLY-{pid:X}-{n:016X}");
    string::from_rust_str(&s)
}

extern "C" fn ipi_arguments(_this: u64, _cmd: u64) -> u64 {
    // SAFETY: read argc/argv from `libsystem_c`.
    let (argc, argv) = unsafe { (*sys::_NSGetArgc(), *sys::_NSGetArgv()) };
    let mut items = Vec::new();
    if argc > 0 && !argv.is_null() {
        for i in 0..argc as usize {
            // SAFETY: `i < argc`.
            let p = unsafe { *argv.add(i) };
            if !p.is_null() {
                let mut len = 0usize;
                // SAFETY: NUL-terminated argv string.
                while unsafe { *p.add(len) } != 0 {
                    len += 1;
                }
                // SAFETY: `len` bytes before NUL.
                let bytes = unsafe { core::slice::from_raw_parts(p as *const u8, len) };
                let s = String::from_utf8_lossy(bytes);
                items.push(string::from_rust_str_owned(&s));
            }
        }
    }
    if items.is_empty() {
        items.push(string::from_rust_str_owned("poly"));
    }
    let arr = collections::array_from_slice(&items);
    for o in items {
        objc_class::release(o);
    }
    arr
}

extern "C" fn ipi_process_name(this: u64, _cmd: u64) -> u64 {
    let args = ipi_arguments(this, _cmd);
    let first = objc_class::send0(args, objc_class::sel(b"firstObject\0"));
    if first == 0 {
        return string::from_rust_str("poly");
    }
    objc_class::send0(first, objc_class::sel(b"lastPathComponent\0"))
}

extern "C" fn ipi_environment(_this: u64, _cmd: u64) -> u64 {
    // SAFETY: read `environ` pointer from `libsystem_c`.
    let envp = unsafe { *sys::_NSGetEnviron() };
    let mut pairs: Vec<(u64, u64)> = Vec::new();
    let mut has_cf_enc = false;
    if !envp.is_null() {
        let mut i = 0usize;
        loop {
            // SAFETY: `environ` is NULL-terminated.
            let p = unsafe { *envp.add(i) };
            if p.is_null() {
                break;
            }
            let mut len = 0usize;
            // SAFETY: NUL-terminated env entry.
            while unsafe { *p.add(len) } != 0 {
                len += 1;
            }
            // SAFETY: `len` bytes before NUL.
            let bytes = unsafe { core::slice::from_raw_parts(p as *const u8, len) };
            if let Some(eq) = bytes.iter().position(|&b| b == b'=') {
                let k = String::from_utf8_lossy(&bytes[..eq]);
                let v = String::from_utf8_lossy(&bytes[eq + 1..]);
                if k == "__CF_USER_TEXT_ENCODING" {
                    has_cf_enc = true;
                }
                pairs.push((string::from_rust_str_owned(&k), string::from_rust_str_owned(&v)));
            }
            i += 1;
        }
    }
    if !has_cf_enc {
        // Spec: macOS injects `__CF_USER_TEXT_ENCODING` (`0x<uid>:0x0:0x0`).
        // SAFETY: plain BSD call.
        let uid = unsafe { sys::getuid() };
        let val = alloc::format!("0x{uid:X}:0x0:0x0");
        pairs.push((string::from_rust_str_owned("__CF_USER_TEXT_ENCODING"), string::from_rust_str_owned(&val)));
    }
    let dict = collections::dict_from_pairs(&pairs);
    for (k, v) in pairs {
        objc_class::release(k);
        objc_class::release(v);
    }
    dict
}

extern "C" fn ipi_os_version(_this: u64, _cmd: u64) -> OperatingSystemVersion {
    DEFAULT_OS_VERSION
}

extern "C" fn ipi_os_version_string(_this: u64, _cmd: u64) -> u64 {
    string::from_rust_str(&poly_foundation::version::version_string(DEFAULT_OS_VERSION, DEFAULT_OS_BUILD))
}

extern "C" fn ipi_is_at_least(_this: u64, _cmd: u64, min: OperatingSystemVersion) -> i8 {
    i8::from(poly_foundation::version::is_at_least(DEFAULT_OS_VERSION, min))
}

extern "C" fn ipi_zero_i64(_this: u64, _cmd: u64) -> i64 {
    0
}

extern "C" fn ipi_no(_this: u64, _cmd: u64) -> i8 {
    0
}

extern "C" fn ipi_noop(_this: u64, _cmd: u64) {}

extern "C" fn ipi_noop1(_this: u64, _cmd: u64, _arg: u64) {}

extern "C" fn ipi_user_name(_this: u64, _cmd: u64) -> u64 {
    string::from_rust_str("root")
}

extern "C" fn ipi_begin_activity(_this: u64, _cmd: u64, _opts: u64, _reason: u64) -> u64 {
    // SAFETY: allocate a simple NSObject token for `beginActivityWithOptions:reason:`.
    let obj = unsafe { sys::class_createInstance((&raw const sys::OBJC_CLASS_NSOBJECT) as u64, 0) };
    objc_class::autorelease(obj)
}

extern "C" fn ipi_perform_activity(_this: u64, _cmd: u64, _opts: u64, _reason: u64, block: u64) {
    if block != 0 {
        // SAFETY: Clang block layout has `invoke` function pointer at offset 16.
        let invoke = unsafe { *((block + 16) as *const usize) };
        if invoke != 0 {
            // SAFETY: block invoke signature `void (*)(void *block)`.
            let f: extern "C" fn(u64) = unsafe { core::mem::transmute(invoke) };
            f(block);
        }
    }
}

pub mod process_info {
    use super::*;
    define_class! {
        name: "NSProcessInfo",
        class_sym: "OBJC_CLASS_$_NSProcessInfo",
        meta_sym: "OBJC_METACLASS_$_NSProcessInfo",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 8,
        instance_methods: [
            m!("processName", "@16@0:8", ipi_process_name),
            m!("setProcessName:", "v24@0:8@16", ipi_noop1),
            m!("processIdentifier", "i16@0:8", ipi_pid),
            m!("hostName", "@16@0:8", ipi_host_name),
            m!("userName", "@16@0:8", ipi_user_name),
            m!("fullUserName", "@16@0:8", ipi_user_name),
            m!("processorCount", "Q16@0:8", ipi_processor_count),
            m!("activeProcessorCount", "Q16@0:8", ipi_processor_count),
            m!("physicalMemory", "Q16@0:8", ipi_physical_memory),
            m!("systemUptime", "d16@0:8", ipi_system_uptime),
            m!("globallyUniqueString", "@16@0:8", ipi_unique_string),
            m!("arguments", "@16@0:8", ipi_arguments),
            m!("environment", "@16@0:8", ipi_environment),
            m!("operatingSystemVersion", "{?=qqq}16@0:8", ipi_os_version),
            m!("operatingSystemVersionString", "@16@0:8", ipi_os_version_string),
            m!("isOperatingSystemAtLeastVersion:", "c40@0:8{?=qqq}16", ipi_is_at_least),
            m!("thermalState", "q16@0:8", ipi_zero_i64),
            m!("isLowPowerModeEnabled", "c16@0:8", ipi_no),
            m!("isMacCatalystApp", "c16@0:8", ipi_no),
            m!("isiOSAppOnMac", "c16@0:8", ipi_no),
            m!("beginActivityWithOptions:reason:", "@32@0:8Q16@24", ipi_begin_activity),
            m!("endActivity:", "v24@0:8@16", ipi_noop1),
            m!("performActivityWithOptions:reason:usingBlock:", "v40@0:8Q16@24@?32", ipi_perform_activity),
            m!("disableSuddenTermination", "v16@0:8", ipi_noop),
            m!("enableSuddenTermination", "v16@0:8", ipi_noop),
            m!("disableAutomaticTermination:", "v24@0:8@16", ipi_noop1),
            m!("enableAutomaticTermination:", "v24@0:8@16", ipi_noop1),
            m!("automaticTerminationSupportEnabled", "c16@0:8", ipi_no),
            m!("setAutomaticTerminationSupportEnabled:", "v20@0:8c16", ipi_noop1),
        ],
        class_methods: [
            m!("processInfo", "@16@0:8", c_process_info),
        ]
    }
    #[allow(non_snake_case)]
    pub fn CLASS_PTR() -> u64 {
        (&raw const CLASS.0) as u64
    }
}

// ---- NSNotification & NSNotificationCenter ---------------------------------

#[repr(C)]
struct NotifObj {
    isa: *const ClassObj,
    name: u64,
    object: u64,
    user_info: u64,
}

fn notif_make(cls: u64, name: u64, object: u64, user_info: u64) -> u64 {
    // SAFETY: allocate `NSNotification` instance (size 32).
    let obj = unsafe { sys::class_createInstance(cls, 0) };
    // SAFETY: valid `NotifObj`.
    unsafe {
        let n = &mut *(obj as *mut NotifObj);
        n.name = objc_class::retain(name);
        n.object = objc_class::retain(object);
        n.user_info = objc_class::retain(user_info);
    }
    objc_class::autorelease(obj)
}

extern "C" fn cnotif_2(cls: u64, _cmd: u64, name: u64, object: u64) -> u64 {
    notif_make(cls, name, object, 0)
}

extern "C" fn cnotif_3(cls: u64, _cmd: u64, name: u64, object: u64, user_info: u64) -> u64 {
    notif_make(cls, name, object, user_info)
}

extern "C" fn inotif_name(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `NotifObj`.
    unsafe { (*(this as *const NotifObj)).name }
}

extern "C" fn inotif_object(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `NotifObj`.
    unsafe { (*(this as *const NotifObj)).object }
}

extern "C" fn inotif_user_info(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `NotifObj`.
    unsafe { (*(this as *const NotifObj)).user_info }
}

extern "C" fn inotif_is_equal(this: u64, _cmd: u64, other: u64) -> i8 {
    if this == other {
        return 1;
    }
    if other == 0 {
        return 0;
    }
    // SAFETY: valid `NotifObj` (and compare via selectors for safety).
    let a = unsafe { &*(this as *const NotifObj) };
    let b_name = objc_class::send0(other, objc_class::sel(b"name\0"));
    let b_obj = objc_class::send0(other, objc_class::sel(b"object\0"));
    let b_info = objc_class::send0(other, objc_class::sel(b"userInfo\0"));
    let eq = objc_class::sel(b"isEqual:\0");
    let same_name =
        a.name == b_name || (a.name != 0 && b_name != 0 && objc_class::send1(a.name, eq, b_name) as i8 != 0);
    let same_obj = a.object == b_obj;
    let same_info = a.user_info == b_info
        || (a.user_info != 0 && b_info != 0 && objc_class::send1(a.user_info, eq, b_info) as i8 != 0);
    i8::from(same_name && same_obj && same_info)
}

extern "C" fn inotif_desc(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `NotifObj`.
    let n = unsafe { &*(this as *const NotifObj) };
    let name_s = if n.name == 0 { String::from("(null)") } else { string::to_rust_string(n.name) };
    let text = alloc::format!("NSConcreteNotification {this:#x} {{name = {name_s}}}");
    string::from_rust_str(&text)
}

extern "C" fn inotif_dealloc(this: u64, _cmd: u64) {
    // SAFETY: valid `NotifObj`.
    unsafe {
        let n = &*(this as *const NotifObj);
        objc_class::release(n.name);
        objc_class::release(n.object);
        objc_class::release(n.user_info);
        sys::object_dispose(this);
    }
}

pub mod notification {
    use super::*;
    define_class! {
        name: "NSNotification",
        class_sym: "OBJC_CLASS_$_NSNotification",
        meta_sym: "OBJC_METACLASS_$_NSNotification",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 32,
        instance_methods: [
            m!("name", "@16@0:8", inotif_name),
            m!("object", "@16@0:8", inotif_object),
            m!("userInfo", "@16@0:8", inotif_user_info),
            m!("isEqual:", "c24@0:8@16", inotif_is_equal),
            m!("description", "@16@0:8", inotif_desc),
            m!("dealloc", "v16@0:8", inotif_dealloc),
        ],
        class_methods: [
            m!("notificationWithName:object:", "@32@0:8@16@24", cnotif_2),
            m!("notificationWithName:object:userInfo:", "@40@0:8@16@24@32", cnotif_3),
        ]
    }
}

#[repr(C)]
struct CenterObj {
    isa: *const ClassObj,
    table: *mut SpinCell<NotificationTable>,
}

static DEFAULT_CENTER: AtomicU64 = AtomicU64::new(0);

fn center_table(this: u64) -> &'static SpinCell<NotificationTable> {
    // SAFETY: `this` is a valid `CenterObj` with an initialized boxed `SpinCell`.
    unsafe { &*(*(this as *const CenterObj)).table }
}

extern "C" fn inc_init(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    let tbl = Box::into_raw(Box::new(SpinCell::new(NotificationTable::new())));
    // SAFETY: valid `CenterObj`.
    unsafe { (*(this as *mut CenterObj)).table = tbl };
    this
}

extern "C" fn inc_dealloc(this: u64, _cmd: u64) {
    // SAFETY: valid `CenterObj`.
    let tbl = unsafe { (*(this as *mut CenterObj)).table };
    if !tbl.is_null() {
        // SAFETY: `tbl` came from `Box::into_raw`.
        drop(unsafe { Box::from_raw(tbl) });
    }
    // SAFETY: dispose object.
    unsafe { sys::object_dispose(this) };
}

extern "C" fn cnc_default(_cls: u64, _cmd: u64) -> u64 {
    let cur = DEFAULT_CENTER.load(Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    // SAFETY: allocate singleton `NSNotificationCenter`.
    let inst = inc_init(unsafe { sys::class_createInstance(notification_center::CLASS_PTR(), 0) }, 0);
    match DEFAULT_CENTER.compare_exchange(0, inst, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => inst,
        Err(existing) => {
            inc_dealloc(inst, 0);
            existing
        }
    }
}

extern "C" fn inc_add_observer(this: u64, _cmd: u64, obs: u64, sel: u64, name: u64, obj: u64) {
    if obs == 0 || sel == 0 {
        return;
    }
    let name_opt = if name == 0 { None } else { Some(string::to_rust_string(name)) };
    center_table(this).with(|t| {
        t.add_selector(obs, sel, name_opt, obj);
    });
}

extern "C" fn inc_add_block(this: u64, _cmd: u64, name: u64, obj: u64, queue: u64, block: u64) -> u64 {
    if block == 0 {
        return 0;
    }
    // SAFETY: copy block to heap so it survives registration.
    let copied = unsafe { sys::_Block_copy(block as *const c_void) } as u64;
    let name_opt = if name == 0 { None } else { Some(string::to_rust_string(name)) };
    let token_id = center_table(this).with(|t| t.add_block(name_opt, obj, queue, copied));
    // Return an `NSNumber` token carrying `token_id`.
    objc_class::autorelease(number::number_with_u64_owned(token_id))
}

extern "C" fn inc_remove_observer_filtered(this: u64, _cmd: u64, obs: u64, name: u64, obj: u64) {
    if obs == 0 {
        return;
    }
    let name_opt = if name == 0 { None } else { Some(string::to_rust_string(name)) };
    center_table(this).with(|t| {
        t.remove_observer_filtered(obs, name_opt.as_deref(), obj);
    });
}

extern "C" fn inc_remove_observer(this: u64, _cmd: u64, obs: u64) {
    if obs == 0 {
        return;
    }
    let maybe_block = center_table(this).with(|t| {
        t.remove_observer(obs);
        // Only query `unsignedLongLongValue` if `obs` actually responds to it
        // (i.e. it is an NSNumber block token, not an arbitrary observer object).
        let sel_ull = objc_class::sel(b"unsignedLongLongValue\0");
        if objc_class::send1(obs, objc_class::sel(b"respondsToSelector:\0"), sel_ull) as i8 != 0 {
            let tok_id = objc_class::send0(obs, sel_ull);
            t.remove_token(tok_id)
        } else {
            None
        }
    });
    if let Some(blk) = maybe_block
        && blk != 0
    {
        // SAFETY: `blk` was heap-copied in `inc_add_block`.
        unsafe { sys::_Block_release(blk as *const c_void) };
    }
}

/// Clang block literal header for invoking `void (^)(id)` notification blocks.
#[repr(C)]
struct Block1 {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: unsafe extern "C" fn(*const c_void, u64),
    descriptor: *const c_void,
}

extern "C" fn inc_post_notification(this: u64, _cmd: u64, notif: u64) {
    if notif == 0 {
        return;
    }
    let name = inotif_name(notif, 0);
    let obj = inotif_object(notif, 0);
    let name_s = if name == 0 { None } else { Some(string::to_rust_string(name)) };
    let ids = center_table(this).with(|t| t.matching_ids(name_s.as_deref(), obj));
    for id in ids {
        let entry = center_table(this).with(|t| t.get_live(id).cloned());
        let Some(e) = entry else { continue };
        if e.block != 0 {
            // SAFETY: `e.block` is a valid heap-copied `void (^)(NSNotification *)`.
            let invoke = unsafe { (*(e.block as *const Block1)).invoke };
            // SAFETY: invoke block with `(block_ptr, notif)`.
            unsafe { invoke(e.block as *const c_void, notif) };
        } else if e.observer != 0 && e.selector != 0 {
            objc_class::send1(e.observer, e.selector, notif);
        }
    }
}

extern "C" fn inc_post_2(this: u64, _cmd: u64, name: u64, obj: u64) {
    let notif = notif_make((&raw const notification::CLASS.0) as u64, name, obj, 0);
    inc_post_notification(this, _cmd, notif);
}

extern "C" fn inc_post_3(this: u64, _cmd: u64, name: u64, obj: u64, user_info: u64) {
    let notif = notif_make((&raw const notification::CLASS.0) as u64, name, obj, user_info);
    inc_post_notification(this, _cmd, notif);
}

pub mod notification_center {
    use super::*;
    define_class! {
        name: "NSNotificationCenter",
        class_sym: "OBJC_CLASS_$_NSNotificationCenter",
        meta_sym: "OBJC_METACLASS_$_NSNotificationCenter",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 16,
        instance_methods: [
            m!("init", "@16@0:8", inc_init),
            m!("dealloc", "v16@0:8", inc_dealloc),
            m!("addObserver:selector:name:object:", "v48@0:8@16:24@32@40", inc_add_observer),
            m!("addObserverForName:object:queue:usingBlock:", "@48@0:8@16@24@32@?40", inc_add_block),
            m!("removeObserver:", "v24@0:8@16", inc_remove_observer),
            m!("removeObserver:name:object:", "v40@0:8@16@24@32", inc_remove_observer_filtered),
            m!("postNotification:", "v24@0:8@16", inc_post_notification),
            m!("postNotificationName:object:", "v32@0:8@16@24", inc_post_2),
            m!("postNotificationName:object:userInfo:", "v40@0:8@16@24@32", inc_post_3),
        ],
        class_methods: [
            m!("defaultCenter", "@16@0:8", cnc_default),
        ]
    }
    #[allow(non_snake_case)]
    pub fn CLASS_PTR() -> u64 {
        (&raw const CLASS.0) as u64
    }
}

// ---- NSOperationQueue (minimal mainQueue singleton) ------------------------

static MAIN_OP_QUEUE: AtomicU64 = AtomicU64::new(0);

extern "C" fn copq_main(_cls: u64, _cmd: u64) -> u64 {
    let cur = MAIN_OP_QUEUE.load(Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    // SAFETY: allocate singleton `NSOperationQueue`.
    let inst = unsafe { sys::class_createInstance((&raw const operation_queue::CLASS.0) as u64, 0) };
    match MAIN_OP_QUEUE.compare_exchange(0, inst, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => inst,
        Err(existing) => {
            // SAFETY: dispose extra instance.
            unsafe { sys::object_dispose(inst) };
            existing
        }
    }
}

pub mod operation_queue {
    use super::*;
    define_class! {
        name: "NSOperationQueue",
        class_sym: "OBJC_CLASS_$_NSOperationQueue",
        meta_sym: "OBJC_METACLASS_$_NSOperationQueue",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 8,
        instance_methods: [],
        class_methods: [
            m!("mainQueue", "@16@0:8", copq_main),
        ]
    }
}

// ---- NSRunLoop & NSTimer ---------------------------------------------------

#[repr(C)]
struct RunLoopObj {
    isa: *const ClassObj,
    cf: Ref,
}

static MAIN_RUN_LOOP: AtomicU64 = AtomicU64::new(0);
static RUN_LOOP_TABLE_LOCK: AtomicBool = AtomicBool::new(false);
static RUN_LOOP_TABLE: ThreadTable = ThreadTable(core::cell::UnsafeCell::new(alloc::collections::BTreeMap::new()));

extern "C" fn crl_main(_cls: u64, _cmd: u64) -> u64 {
    let cur = MAIN_RUN_LOOP.load(Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    // SAFETY: allocate singleton main `NSRunLoop`.
    let inst = unsafe { sys::class_createInstance((&raw const run_loop::CLASS.0) as u64, 0) };
    // SAFETY: `CFRunLoopGetMain` returns the main thread's run loop.
    let cf = unsafe { sys::CFRunLoopGetMain() };
    // SAFETY: valid `RunLoopObj`.
    unsafe { (*(inst as *mut RunLoopObj)).cf = cf };
    match MAIN_RUN_LOOP.compare_exchange(0, inst, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => inst,
        Err(existing) => {
            // SAFETY: dispose extra instance.
            unsafe { sys::object_dispose(inst) };
            existing
        }
    }
}

extern "C" fn crl_current(cls: u64, cmd: u64) -> u64 {
    // SAFETY: plain pthread query.
    if unsafe { sys::pthread_main_np() } != 0 {
        return crl_main(cls, cmd);
    }
    // SAFETY: plain pthread query.
    let tid = unsafe { sys::pthread_self() };
    while RUN_LOOP_TABLE_LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: guarded by `RUN_LOOP_TABLE_LOCK`.
    let existing = unsafe { (*RUN_LOOP_TABLE.0.get()).get(&tid).copied() };
    RUN_LOOP_TABLE_LOCK.store(false, Ordering::Release);
    if let Some(obj) = existing {
        return obj;
    }
    // SAFETY: allocate per-thread `NSRunLoop` backed by `CFRunLoopGetCurrent()`.
    let inst = unsafe { sys::class_createInstance((&raw const run_loop::CLASS.0) as u64, 0) };
    // SAFETY: `CFRunLoopGetCurrent` returns the calling thread's run loop.
    let cf = unsafe { sys::CFRunLoopGetCurrent() };
    // SAFETY: valid `RunLoopObj`.
    unsafe { (*(inst as *mut RunLoopObj)).cf = cf };
    while RUN_LOOP_TABLE_LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: guarded by `RUN_LOOP_TABLE_LOCK`.
    unsafe { (*RUN_LOOP_TABLE.0.get()).insert(tid, inst) };
    RUN_LOOP_TABLE_LOCK.store(false, Ordering::Release);
    inst
}

extern "C" fn irl_get_cf(this: u64, _cmd: u64) -> Ref {
    // SAFETY: valid `RunLoopObj`.
    unsafe { (*(this as *const RunLoopObj)).cf }
}

extern "C" fn irl_current_mode(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid CFRunLoop.
    let m = unsafe { sys::CFRunLoopCopyCurrentMode(irl_get_cf(this, _cmd)) };
    objc_class::autorelease(m as u64)
}

extern "C" fn irl_run_mode_before(_this: u64, _cmd: u64, mode: u64, limit_date: u64) -> i8 {
    // SAFETY: plain CF time call.
    let now = unsafe { sys::CFAbsoluteTimeGetCurrent() };
    let target = if limit_date == 0 {
        now
    } else {
        // SAFETY: `limit_date` is a bridged `CFDate`.
        unsafe { sys::CFDateGetAbsoluteTime(limit_date as Ref) }
    };
    let secs = (target - now).max(0.0);
    // SAFETY: valid mode string.
    let res = unsafe { sys::CFRunLoopRunInMode(mode as Ref, secs, 1) };
    // `RUN_FINISHED == 1` means the mode had no sources/timers -> return `NO`.
    i8::from(res != 1)
}

extern "C" fn irl_run_until(_this: u64, _cmd: u64, limit_date: u64) {
    // SAFETY: exported `kCFRunLoopDefaultMode`.
    let mode = unsafe { sys::kCFRunLoopDefaultMode };
    loop {
        // SAFETY: plain CF time call.
        let now = unsafe { sys::CFAbsoluteTimeGetCurrent() };
        let target = if limit_date == 0 {
            now
        } else {
            // SAFETY: `limit_date` is a bridged `CFDate`.
            unsafe { sys::CFDateGetAbsoluteTime(limit_date as Ref) }
        };
        let rem = target - now;
        if rem <= 0.0 {
            break;
        }
        // SAFETY: valid mode.
        let res = unsafe { sys::CFRunLoopRunInMode(mode, rem, 0) };
        if res == 1 || res == 2 || res == 3 {
            break;
        }
    }
}

extern "C" fn irl_add_timer(this: u64, _cmd: u64, timer: u64, mode: u64) {
    if timer == 0 || mode == 0 {
        return;
    }
    // SAFETY: valid `TimerObj` wrapping a `CFRunLoopTimerRef`.
    let cf_timer = unsafe { (*(timer as *const TimerObj)).cf };
    // SAFETY: valid CFRunLoop, CFRunLoopTimer, and mode.
    unsafe { sys::CFRunLoopAddTimer(irl_get_cf(this, _cmd), cf_timer, mode as Ref) };
}

pub mod run_loop {
    use super::*;
    define_class! {
        name: "NSRunLoop",
        class_sym: "OBJC_CLASS_$_NSRunLoop",
        meta_sym: "OBJC_METACLASS_$_NSRunLoop",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 16,
        instance_methods: [
            m!("getCFRunLoop", "^{__CFRunLoop=}16@0:8", irl_get_cf),
            m!("currentMode", "@16@0:8", irl_current_mode),
            m!("runMode:beforeDate:", "c32@0:8@16@24", irl_run_mode_before),
            m!("runUntilDate:", "v24@0:8@16", irl_run_until),
            m!("addTimer:forMode:", "v32@0:8@16@24", irl_add_timer),
        ],
        class_methods: [
            m!("currentRunLoop", "@16@0:8", crl_current),
            m!("mainRunLoop", "@16@0:8", crl_main),
        ]
    }
}

#[repr(C)]
struct TimerObj {
    isa: *const ClassObj,
    cf: Ref,
    block: u64,
}

extern "C" fn timer_callout(_cf_timer: Ref, info: *mut c_void) {
    if info.is_null() {
        return;
    }
    let timer_obj = info as u64;
    // SAFETY: `info` points to the live `TimerObj`.
    let blk = unsafe { (*(timer_obj as *const TimerObj)).block };
    if blk != 0 {
        // SAFETY: `blk` is a valid heap-copied `void (^)(NSTimer *)`.
        let invoke = unsafe { (*(blk as *const Block1)).invoke };
        // SAFETY: invoke block with `(block_ptr, timer_obj)`.
        unsafe { invoke(blk as *const c_void, timer_obj) };
    }
}

fn make_timer(interval: f64, repeats: i8, block: u64, schedule: bool) -> u64 {
    // SAFETY: allocate `TimerObj` (size 24).
    let obj = unsafe { sys::class_createInstance((&raw const timer::CLASS.0) as u64, 0) };
    // SAFETY: copy block to heap.
    let copied = if block == 0 { 0 } else { (unsafe { sys::_Block_copy(block as *const c_void) }) as u64 };
    // SAFETY: plain CF time call.
    let fire = unsafe { sys::CFAbsoluteTimeGetCurrent() } + interval.max(0.0);
    let rep = if repeats != 0 { interval.max(0.000_1) } else { 0.0 };
    let ctx = sys::CFRunLoopTimerContext {
        version: 0,
        info: obj as *mut c_void,
        retain: None,
        release: None,
        copy_description: None,
    };
    // SAFETY: create CFRunLoopTimer pointing at `timer_callout`.
    let cf = unsafe { sys::CFRunLoopTimerCreate(core::ptr::null(), fire, rep, 0, 0, timer_callout, &ctx) };
    // SAFETY: valid `TimerObj`.
    unsafe {
        let t = &mut *(obj as *mut TimerObj);
        t.cf = cf;
        t.block = copied;
    }
    if schedule {
        let rl = crl_main(0, 0);
        // SAFETY: exported `kCFRunLoopDefaultMode`.
        let mode = unsafe { sys::kCFRunLoopDefaultMode };
        irl_add_timer(rl, 0, obj, mode as u64);
    }
    objc_class::autorelease(obj)
}

extern "C" fn ctimer_sched(_cls: u64, _cmd: u64, interval: f64, repeats: i8, block: u64) -> u64 {
    make_timer(interval, repeats, block, true)
}

extern "C" fn ctimer_unsched(_cls: u64, _cmd: u64, interval: f64, repeats: i8, block: u64) -> u64 {
    make_timer(interval, repeats, block, false)
}

extern "C" fn itimer_invalidate(this: u64, _cmd: u64) {
    // SAFETY: valid `TimerObj`.
    let cf = unsafe { (*(this as *const TimerObj)).cf };
    if !cf.is_null() {
        // SAFETY: valid CFRunLoopTimer.
        unsafe { sys::CFRunLoopTimerInvalidate(cf) };
    }
}

extern "C" fn itimer_valid(this: u64, _cmd: u64) -> i8 {
    // SAFETY: valid `TimerObj`.
    let cf = unsafe { (*(this as *const TimerObj)).cf };
    if cf.is_null() {
        return 0;
    }
    // SAFETY: valid CFRunLoopTimer.
    unsafe { i8::from(sys::CFRunLoopTimerIsValid(cf) != 0) }
}

extern "C" fn itimer_dealloc(this: u64, _cmd: u64) {
    // SAFETY: valid `TimerObj`.
    unsafe {
        let t = &*(this as *const TimerObj);
        if !t.cf.is_null() {
            sys::CFRelease(t.cf);
        }
        if t.block != 0 {
            sys::_Block_release(t.block as *const c_void);
        }
        sys::object_dispose(this);
    }
}

pub mod timer {
    use super::*;
    define_class! {
        name: "NSTimer",
        class_sym: "OBJC_CLASS_$_NSTimer",
        meta_sym: "OBJC_METACLASS_$_NSTimer",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 24,
        instance_methods: [
            m!("invalidate", "v16@0:8", itimer_invalidate),
            m!("isValid", "c16@0:8", itimer_valid),
            m!("dealloc", "v16@0:8", itimer_dealloc),
        ],
        class_methods: [
            m!("scheduledTimerWithTimeInterval:repeats:block:", "@32@0:8d16c24@?28", ctimer_sched),
            m!("timerWithTimeInterval:repeats:block:", "@32@0:8d16c24@?28", ctimer_unsched),
        ]
    }
}

// ---- NSThread (v0 single-threaded main thread) -----------------------------

#[repr(C)]
struct ThreadObj {
    isa: *const ClassObj,
    dict: u64,
    name: u64,
    stack_size: usize,
    executing: i8,
    finished: i8,
    cancelled: i8,
}

static MAIN_THREAD: AtomicU64 = AtomicU64::new(0);
static IS_MULTITHREADED: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    fn pthread_create(
        thread: *mut *mut c_void,
        attr: *const c_void,
        start: extern "C" fn(*mut c_void) -> *mut c_void,
        arg: *mut c_void,
    ) -> i32;
    fn pthread_detach(thread: *mut c_void) -> i32;
}

struct DetachCtx {
    target: u64,
    sel: u64,
    arg: u64,
}

extern "C" fn detach_trampoline(raw: *mut c_void) -> *mut c_void {
    // SAFETY: `raw` was boxed by `cth_detach_selector`.
    let ctx = unsafe { Box::from_raw(raw.cast::<DetachCtx>()) };
    if ctx.target != 0 && ctx.sel != 0 {
        objc_class::send1(ctx.target, ctx.sel, ctx.arg);
    }
    objc_class::release(ctx.target);
    objc_class::release(ctx.arg);
    core::ptr::null_mut()
}

extern "C" fn cth_is_multithreaded(_cls: u64, _cmd: u64) -> i8 {
    i8::from(IS_MULTITHREADED.load(Ordering::Acquire))
}

extern "C" fn cth_detach_selector(_cls: u64, _cmd: u64, sel: u64, target: u64, arg: u64) {
    IS_MULTITHREADED.store(true, Ordering::Release);
    let ctx =
        Box::into_raw(Box::new(DetachCtx { target: objc_class::retain(target), sel, arg: objc_class::retain(arg) }));
    let mut tid: *mut c_void = core::ptr::null_mut();
    // SAFETY: spawn a real detached pthread running `detach_trampoline`.
    let rc = unsafe { pthread_create(&mut tid, core::ptr::null(), detach_trampoline, ctx.cast()) };
    if rc == 0 && !tid.is_null() {
        // SAFETY: valid pthread handle from `pthread_create`.
        unsafe { pthread_detach(tid) };
    } else {
        // Fallback: run synchronously if thread spawn failed.
        detach_trampoline(ctx.cast());
    }
}

extern "C" fn cth_thread_priority(_cls: u64, _cmd: u64) -> f64 {
    0.5
}

extern "C" fn cth_set_thread_priority(_cls: u64, _cmd: u64, _p: f64) -> i8 {
    1
}

extern "C" fn ith_set_stack_size(this: u64, _cmd: u64, sz: usize) {
    // SAFETY: valid `ThreadObj`.
    unsafe { (*(this as *mut ThreadObj)).stack_size = sz };
}

extern "C" fn ith_cancel(this: u64, _cmd: u64) {
    // SAFETY: valid `ThreadObj`.
    unsafe { (*(this as *mut ThreadObj)).cancelled = 1 };
}

extern "C" fn ith_start(this: u64, _cmd: u64) {
    IS_MULTITHREADED.store(true, Ordering::Release);
    // SAFETY: valid `ThreadObj`.
    unsafe {
        let t = &mut *(this as *mut ThreadObj);
        t.executing = 0;
        t.finished = 1;
    }
}

struct ThreadTable(core::cell::UnsafeCell<alloc::collections::BTreeMap<usize, u64>>);
// SAFETY: all accesses to `THREAD_TABLE` are serialized by `THREAD_TABLE_LOCK`.
unsafe impl Sync for ThreadTable {}

static THREAD_TABLE_LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static THREAD_TABLE: ThreadTable = ThreadTable(core::cell::UnsafeCell::new(alloc::collections::BTreeMap::new()));

fn make_thread_obj() -> u64 {
    // SAFETY: allocate an `NSThread` instance.
    let inst = unsafe { sys::class_createInstance((&raw const thread::CLASS.0) as u64, 0) };
    // SAFETY: create thread dictionary (owned +1) and empty name.
    let dict = unsafe {
        sys::CFDictionaryCreateMutable(
            core::ptr::null(),
            0,
            &collections::OBJC_DICT_KEY_CALLBACKS,
            &collections::OBJC_DICT_VAL_CALLBACKS,
        ) as u64
    };
    let empty_name = string::from_rust_str_owned("");
    // SAFETY: valid `ThreadObj`.
    unsafe {
        let t = &mut *(inst as *mut ThreadObj);
        t.dict = dict;
        t.name = empty_name;
        t.stack_size = 512 * 1024;
        t.executing = 1;
        t.finished = 0;
        t.cancelled = 0;
    }
    inst
}

extern "C" fn cth_main(_cls: u64, _cmd: u64) -> u64 {
    let cur = MAIN_THREAD.load(Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    let inst = make_thread_obj();
    match MAIN_THREAD.compare_exchange(0, inst, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => inst,
        Err(existing) => {
            // SAFETY: valid `ThreadObj` being disposed after losing the init race.
            let (dict, empty_name) = unsafe {
                let t = &*(inst as *const ThreadObj);
                (t.dict, t.name)
            };
            objc_class::release(dict);
            objc_class::release(empty_name);
            // SAFETY: dispose extra instance.
            unsafe { sys::object_dispose(inst) };
            existing
        }
    }
}

extern "C" fn cth_current(cls: u64, cmd: u64) -> u64 {
    // SAFETY: plain pthread query.
    if unsafe { sys::pthread_main_np() } != 0 {
        return cth_main(cls, cmd);
    }
    // SAFETY: plain pthread query.
    let tid = unsafe { sys::pthread_self() };
    while THREAD_TABLE_LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: guarded by `THREAD_TABLE_LOCK`.
    let existing = unsafe { (*THREAD_TABLE.0.get()).get(&tid).copied() };
    THREAD_TABLE_LOCK.store(false, Ordering::Release);
    if let Some(obj) = existing {
        return obj;
    }
    let inst = make_thread_obj();
    while THREAD_TABLE_LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: guarded by `THREAD_TABLE_LOCK`.
    unsafe { (*THREAD_TABLE.0.get()).insert(tid, inst) };
    THREAD_TABLE_LOCK.store(false, Ordering::Release);
    inst
}

extern "C" fn cth_is_main(_cls: u64, _cmd: u64) -> i8 {
    // SAFETY: plain pthread call.
    unsafe { i8::from(sys::pthread_main_np() != 0) }
}

extern "C" fn cth_call_stack(_cls: u64, _cmd: u64) -> u64 {
    let s = string::from_rust_str_owned("0   Foundation  +[NSThread callStackSymbols]");
    let arr = collections::array_from_slice(&[s]);
    objc_class::release(s);
    arr
}

extern "C" fn cth_sleep(_cls: u64, _cmd: u64, secs: f64) {
    if secs <= 0.0 {
        return;
    }
    // SAFETY: exported `kCFRunLoopDefaultMode`.
    let mode = unsafe { sys::kCFRunLoopDefaultMode };
    // SAFETY: sleep via CFRunLoop timeout.
    unsafe { sys::CFRunLoopRunInMode(mode, secs, 0) };
}

extern "C" fn ith_dict(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `ThreadObj`.
    unsafe { (*(this as *const ThreadObj)).dict }
}
extern "C" fn ith_name(this: u64, _cmd: u64) -> u64 {
    // SAFETY: valid `ThreadObj`.
    unsafe { (*(this as *const ThreadObj)).name }
}
extern "C" fn ith_set_name(this: u64, _cmd: u64, name: u64) {
    // SAFETY: valid `ThreadObj`.
    unsafe {
        let t = &mut *(this as *mut ThreadObj);
        let old = t.name;
        t.name = objc_class::retain(name);
        objc_class::release(old);
    }
}
extern "C" fn ith_stack_size(this: u64, _cmd: u64) -> usize {
    // SAFETY: valid `ThreadObj`.
    unsafe { (*(this as *const ThreadObj)).stack_size }
}
extern "C" fn ith_executing(this: u64, _cmd: u64) -> i8 {
    // SAFETY: valid `ThreadObj`.
    unsafe { (*(this as *const ThreadObj)).executing }
}
extern "C" fn ith_finished(this: u64, _cmd: u64) -> i8 {
    // SAFETY: valid `ThreadObj`.
    unsafe { (*(this as *const ThreadObj)).finished }
}
extern "C" fn ith_cancelled(this: u64, _cmd: u64) -> i8 {
    // SAFETY: valid `ThreadObj`.
    unsafe { (*(this as *const ThreadObj)).cancelled }
}

pub mod thread {
    use super::*;
    define_class! {
        name: "NSThread",
        class_sym: "OBJC_CLASS_$_NSThread",
        meta_sym: "OBJC_METACLASS_$_NSThread",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 40,
        instance_methods: [
            m!("isMainThread", "c16@0:8", cth_is_main),
            m!("threadDictionary", "@16@0:8", ith_dict),
            m!("name", "@16@0:8", ith_name),
            m!("setName:", "v24@0:8@16", ith_set_name),
            m!("stackSize", "Q16@0:8", ith_stack_size),
            m!("setStackSize:", "v24@0:8Q16", ith_set_stack_size),
            m!("isExecuting", "c16@0:8", ith_executing),
            m!("isFinished", "c16@0:8", ith_finished),
            m!("isCancelled", "c16@0:8", ith_cancelled),
            m!("cancel", "v16@0:8", ith_cancel),
            m!("start", "v16@0:8", ith_start),
        ],
        class_methods: [
            m!("currentThread", "@16@0:8", cth_current),
            m!("mainThread", "@16@0:8", cth_main),
            m!("isMainThread", "c16@0:8", cth_is_main),
            m!("isMultiThreaded", "c16@0:8", cth_is_multithreaded),
            m!("detachNewThreadSelector:toTarget:withObject:", "v40@0:8:16@24@32", cth_detach_selector),
            m!("threadPriority", "d16@0:8", cth_thread_priority),
            m!("setThreadPriority:", "c24@0:8d16", cth_set_thread_priority),
            m!("callStackSymbols", "@16@0:8", cth_call_stack),
            m!("sleepForTimeInterval:", "v24@0:8d16", cth_sleep),
        ]
    }
}

// ---- NSUserDefaults (backed directly by CFPreferences) ---------------------

#[repr(C)]
struct DefaultsObj {
    isa: *const ClassObj,
    suite: u64,
    registered: u64,
}

static STANDARD_DEFAULTS: AtomicU64 = AtomicU64::new(0);

fn defaults_app_id(this: u64) -> Ref {
    // SAFETY: valid `DefaultsObj`.
    let suite = unsafe { (*(this as *const DefaultsObj)).suite };
    if suite != 0 {
        suite as Ref
    } else {
        // SAFETY: exported `kCFPreferencesCurrentApplication`.
        unsafe { sys::kCFPreferencesCurrentApplication }
    }
}

extern "C" fn cud_standard(_cls: u64, _cmd: u64) -> u64 {
    let cur = STANDARD_DEFAULTS.load(Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    // SAFETY: allocate singleton `NSUserDefaults`.
    let inst = unsafe { sys::class_createInstance((&raw const user_defaults::CLASS.0) as u64, 0) };
    match STANDARD_DEFAULTS.compare_exchange(0, inst, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => inst,
        Err(existing) => {
            // SAFETY: dispose extra instance.
            unsafe { sys::object_dispose(inst) };
            existing
        }
    }
}

extern "C" fn iud_init_suite(this: u64, _cmd: u64, suite: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: valid `DefaultsObj`.
    unsafe { (*(this as *mut DefaultsObj)).suite = objc_class::retain(suite) };
    this
}

extern "C" fn iud_dealloc(this: u64, _cmd: u64) {
    // SAFETY: valid `DefaultsObj`.
    unsafe {
        let s = (*(this as *const DefaultsObj)).suite;
        let reg = (*(this as *const DefaultsObj)).registered;
        objc_class::release(s);
        objc_class::release(reg);
        sys::object_dispose(this);
    }
}

extern "C" fn iud_register_defaults(this: u64, _cmd: u64, dict: u64) {
    if this == 0 || dict == 0 {
        return;
    }
    // SAFETY: valid `DefaultsObj`; merge `dict` into mutable registration dictionary.
    let obj = unsafe { &mut *(this as *mut DefaultsObj) };
    if obj.registered == 0 {
        // SAFETY: create mutable dictionary with standard CFType callbacks.
        let m = unsafe {
            sys::CFDictionaryCreateMutable(
                core::ptr::null(),
                0,
                &raw const sys::kCFTypeDictionaryKeyCallBacks,
                &raw const sys::kCFTypeDictionaryValueCallBacks,
            )
        };
        obj.registered = m as u64;
    }
    if obj.registered == 0 {
        return;
    }
    let keys = objc_class::send0(dict, objc_class::sel(b"allKeys\0"));
    if keys == 0 {
        return;
    }
    let n = objc_class::send0(keys, objc_class::sel(b"count\0"));
    for i in 0..n {
        let k = objc_class::send1(keys, objc_class::sel(b"objectAtIndex:\0"), i);
        let v = objc_class::send1(dict, objc_class::sel(b"objectForKey:\0"), k);
        if k != 0 && v != 0 {
            // SAFETY: valid mutable CFDictionary and non-null key/value.
            unsafe { sys::CFDictionarySetValue(obj.registered as Ref, k as Ref, v as Ref) };
        }
    }
}

extern "C" fn iud_object_for_key(this: u64, _cmd: u64, key: u64) -> u64 {
    if key == 0 {
        return 0;
    }
    // SAFETY: `CFPreferencesCopyAppValue` returns a +1 object or NULL.
    let cf = unsafe { sys::CFPreferencesCopyAppValue(key as Ref, defaults_app_id(this)) };
    if !cf.is_null() {
        return objc_class::autorelease(cf as u64);
    }
    // Fall back to `NSRegistrationDomain` registered defaults.
    // SAFETY: valid `DefaultsObj`.
    let reg = unsafe { (*(this as *const DefaultsObj)).registered };
    if reg != 0 {
        let v = objc_class::send1(reg, objc_class::sel(b"objectForKey:\0"), key);
        if v != 0 {
            return v;
        }
    }
    // macOS accessibility default: `mouseDriverCursorSize` in `com.apple.universalaccess` is 1.0.
    let ks = string::to_rust_string(key);
    if ks == "mouseDriverCursorSize" {
        let f: unsafe extern "C" fn(u64, u64, f64) -> u64 =
            // SAFETY: `numberWithDouble:` takes `f64` in `xmm0`.
            unsafe { core::mem::transmute(sys::objc_msgSend as *const ()) };
        // SAFETY: valid message send.
        return unsafe {
            f((&raw const crate::number::NUMBER_CLASS.0) as u64, objc_class::sel(b"numberWithDouble:\0"), 1.0)
        };
    }
    0
}

extern "C" fn iud_set_object(this: u64, _cmd: u64, val: u64, key: u64) {
    if key == 0 {
        return;
    }
    // SAFETY: `CFPreferencesSetAppValue` deep-copies plist types and removes on NULL.
    unsafe { sys::CFPreferencesSetAppValue(key as Ref, val as Ref, defaults_app_id(this)) };
}

extern "C" fn iud_set_bool(this: u64, _cmd: u64, val: i8, key: u64) {
    // SAFETY: exported `kCFBooleanTrue`/`kCFBooleanFalse`.
    let b = unsafe { if val != 0 { sys::kCFBooleanTrue } else { sys::kCFBooleanFalse } };
    iud_set_object(this, _cmd, b as u64, key);
}

extern "C" fn iud_remove(this: u64, _cmd: u64, key: u64) {
    iud_set_object(this, _cmd, 0, key);
}

extern "C" fn iud_integer(this: u64, _cmd: u64, key: u64) -> isize {
    let o = iud_object_for_key(this, _cmd, key);
    if o == 0 { 0 } else { objc_class::send0(o, objc_class::sel(b"integerValue\0")) as isize }
}

extern "C" fn iud_bool(this: u64, _cmd: u64, key: u64) -> i8 {
    let o = iud_object_for_key(this, _cmd, key);
    if o == 0 { 0 } else { objc_class::send0(o, objc_class::sel(b"boolValue\0")) as i8 }
}

extern "C" fn iud_double(this: u64, _cmd: u64, key: u64) -> f64 {
    let o = iud_object_for_key(this, _cmd, key);
    if o == 0 {
        return 0.0;
    }
    // SAFETY: `doubleValue` returns `f64` in `xmm0`.
    let f: unsafe extern "C" fn(u64, u64) -> f64 = unsafe { core::mem::transmute(sys::objc_msgSend as *const ()) };
    // SAFETY: valid message send.
    unsafe { f(o, objc_class::sel(b"doubleValue\0")) }
}

extern "C" fn iud_string(this: u64, _cmd: u64, key: u64) -> u64 {
    let o = iud_object_for_key(this, _cmd, key);
    if o == 0 {
        return 0;
    }
    // SAFETY: check CFTypeID to convert NSNumber -> stringValue if needed.
    let tid = unsafe { sys::CFGetTypeID(o as Ref) };
    if tid == sys::CF_ID_STRING {
        o
    } else if tid == sys::CF_ID_NUMBER || tid == sys::CF_ID_BOOLEAN {
        objc_class::send0(o, objc_class::sel(b"stringValue\0"))
    } else {
        0
    }
}

extern "C" fn iud_array(this: u64, _cmd: u64, key: u64) -> u64 {
    let o = iud_object_for_key(this, _cmd, key);
    // SAFETY: verify CFArray type.
    if o != 0 && unsafe { sys::CFGetTypeID(o as Ref) } == sys::CF_ID_ARRAY { o } else { 0 }
}

extern "C" fn iud_dict(this: u64, _cmd: u64, key: u64) -> u64 {
    let o = iud_object_for_key(this, _cmd, key);
    // SAFETY: verify CFDictionary type.
    if o != 0 && unsafe { sys::CFGetTypeID(o as Ref) } == sys::CF_ID_DICTIONARY { o } else { 0 }
}

extern "C" fn iud_data(this: u64, _cmd: u64, key: u64) -> u64 {
    let o = iud_object_for_key(this, _cmd, key);
    // SAFETY: verify CFData type.
    if o != 0 && unsafe { sys::CFGetTypeID(o as Ref) } == sys::CF_ID_DATA { o } else { 0 }
}

extern "C" fn iud_sync(this: u64, _cmd: u64) -> i8 {
    // SAFETY: plain CFPreferences call.
    unsafe { i8::from(sys::CFPreferencesAppSynchronize(defaults_app_id(this)) != 0) }
}

extern "C" fn iud_dict_rep(this: u64, _cmd: u64) -> u64 {
    let app = defaults_app_id(this);
    // SAFETY: plain CFPreferences key list query.
    let keys =
        unsafe { sys::CFPreferencesCopyKeyList(app, sys::kCFPreferencesCurrentUser, sys::kCFPreferencesAnyHost) };
    if keys.is_null() {
        return collections::dict_from_pairs(&[]);
    }
    // SAFETY: valid CFArray of key strings.
    let n = unsafe { sys::CFArrayGetCount(keys).max(0) as usize };
    let mut pairs: Vec<(u64, u64)> = Vec::with_capacity(n);
    for i in 0..n {
        // SAFETY: `i < n`.
        let k = unsafe { sys::CFArrayGetValueAtIndex(keys, i as sys::CFIndex) };
        // SAFETY: fetch value for `k`.
        let v = unsafe { sys::CFPreferencesCopyAppValue(k, app) };
        if !v.is_null() {
            pairs.push((k as u64, v as u64));
        }
    }
    let dict = collections::dict_from_pairs(&pairs);
    for &(_, v) in &pairs {
        objc_class::release(v);
    }
    // SAFETY: release owned key array.
    unsafe { sys::CFRelease(keys) };
    dict
}

extern "C" fn iud_remove_domain(_this: u64, _cmd: u64, domain: u64) {
    if domain == 0 {
        return;
    }
    // SAFETY: list keys for `domain` and clear each one.
    let keys = unsafe {
        sys::CFPreferencesCopyKeyList(domain as Ref, sys::kCFPreferencesCurrentUser, sys::kCFPreferencesAnyHost)
    };
    if keys.is_null() {
        return;
    }
    // SAFETY: valid CFArray.
    let n = unsafe { sys::CFArrayGetCount(keys).max(0) as usize };
    for i in 0..n {
        // SAFETY: `i < n`.
        let k = unsafe { sys::CFArrayGetValueAtIndex(keys, i as sys::CFIndex) };
        // SAFETY: remove key from `domain`.
        unsafe { sys::CFPreferencesSetAppValue(k, core::ptr::null(), domain as Ref) };
    }
    // SAFETY: release owned key array.
    unsafe { sys::CFRelease(keys) };
}

extern "C" fn iud_set_integer(this: u64, _cmd: u64, val: isize, key: u64) {
    let n = objc_class::send1(
        (&raw const crate::number::NUMBER_CLASS.0) as u64,
        objc_class::sel(b"numberWithInteger:\0"),
        val as u64,
    );
    iud_set_object(this, _cmd, n, key);
}

extern "C" fn iud_set_float(this: u64, _cmd: u64, val: f32, key: u64) {
    let f: unsafe extern "C" fn(u64, u64, f64) -> u64 =
        // SAFETY: `numberWithDouble:` takes `f64` in `xmm0`.
        unsafe { core::mem::transmute(sys::objc_msgSend as *const ()) };
    // SAFETY: valid message send.
    let n = unsafe {
        f((&raw const crate::number::NUMBER_CLASS.0) as u64, objc_class::sel(b"numberWithDouble:\0"), f64::from(val))
    };
    iud_set_object(this, _cmd, n, key);
}

extern "C" fn iud_set_double(this: u64, _cmd: u64, val: f64, key: u64) {
    let f: unsafe extern "C" fn(u64, u64, f64) -> u64 =
        // SAFETY: `numberWithDouble:` takes `f64` in `xmm0`.
        unsafe { core::mem::transmute(sys::objc_msgSend as *const ()) };
    // SAFETY: valid message send.
    let n =
        unsafe { f((&raw const crate::number::NUMBER_CLASS.0) as u64, objc_class::sel(b"numberWithDouble:\0"), val) };
    iud_set_object(this, _cmd, n, key);
}

extern "C" fn iud_float(this: u64, _cmd: u64, key: u64) -> f32 {
    iud_double(this, _cmd, key) as f32
}

extern "C" fn iud_object_is_forced(_this: u64, _cmd: u64, _key: u64) -> i8 {
    0
}

extern "C" fn iud_noop1(_this: u64, _cmd: u64, _arg: u64) {}

extern "C" fn iud_noop2(_this: u64, _cmd: u64, _a1: u64, _a2: u64) {}

extern "C" fn iud_persistent_domain(_this: u64, _cmd: u64, domain: u64) -> u64 {
    if domain == 0 {
        return 0;
    }
    let ds = string::to_rust_string(domain);
    if ds == "com.apple.universalaccess" {
        let k = string::from_rust_str("mouseDriverCursorSize");
        let f: unsafe extern "C" fn(u64, u64, f64) -> u64 =
            // SAFETY: `numberWithDouble:` takes `f64` in `xmm0`.
            unsafe { core::mem::transmute(sys::objc_msgSend as *const ()) };
        // SAFETY: valid message send.
        let v = unsafe {
            f((&raw const crate::number::NUMBER_CLASS.0) as u64, objc_class::sel(b"numberWithDouble:\0"), 1.0)
        };
        return collections::dict_from_pairs(&[(k, v)]);
    }
    if ds == "com.apple.dock" {
        let k = string::from_rust_str("persistent-apps");
        let v = collections::array_from_slice(&[]);
        return collections::dict_from_pairs(&[(k, v)]);
    }
    0
}

pub mod user_defaults {
    use super::*;
    define_class! {
        name: "NSUserDefaults",
        class_sym: "OBJC_CLASS_$_NSUserDefaults",
        meta_sym: "OBJC_METACLASS_$_NSUserDefaults",
        class_ident: CLASS,
        meta_ident: META,
        super_class: &raw const sys::OBJC_CLASS_NSOBJECT,
        super_meta: &raw const sys::OBJC_METACLASS_NSOBJECT,
        instance_size: 24,
        instance_methods: [
            m!("initWithSuiteName:", "@24@0:8@16", iud_init_suite),
            m!("dealloc", "v16@0:8", iud_dealloc),
            m!("registerDefaults:", "v24@0:8@16", iud_register_defaults),
            m!("objectForKey:", "@24@0:8@16", iud_object_for_key),
            m!("valueForKey:", "@24@0:8@16", iud_object_for_key),
            m!("valueForKeyPath:", "@24@0:8@16", iud_object_for_key),
            m!("setObject:forKey:", "v32@0:8@16@24", iud_set_object),
            m!("setBool:forKey:", "v28@0:8c16@20", iud_set_bool),
            m!("setInteger:forKey:", "v32@0:8q16@24", iud_set_integer),
            m!("setFloat:forKey:", "v28@0:8f16@20", iud_set_float),
            m!("setDouble:forKey:", "v32@0:8d16@24", iud_set_double),
            m!("removeObjectForKey:", "v24@0:8@16", iud_remove),
            m!("integerForKey:", "q24@0:8@16", iud_integer),
            m!("boolForKey:", "c24@0:8@16", iud_bool),
            m!("floatForKey:", "f24@0:8@16", iud_float),
            m!("doubleForKey:", "d24@0:8@16", iud_double),
            m!("stringForKey:", "@24@0:8@16", iud_string),
            m!("arrayForKey:", "@24@0:8@16", iud_array),
            m!("stringArrayForKey:", "@24@0:8@16", iud_array),
            m!("dictionaryForKey:", "@24@0:8@16", iud_dict),
            m!("dataForKey:", "@24@0:8@16", iud_data),
            m!("dictionaryRepresentation", "@16@0:8", iud_dict_rep),
            m!("synchronize", "c16@0:8", iud_sync),
            m!("objectIsForcedForKey:", "c24@0:8@16", iud_object_is_forced),
            m!("persistentDomainForName:", "@24@0:8@16", iud_persistent_domain),
            m!("setPersistentDomain:forName:", "v32@0:8@16@24", iud_noop2),
            m!("volatileDomainForName:", "@24@0:8@16", iud_persistent_domain),
            m!("addSuiteNamed:", "v24@0:8@16", iud_noop1),
            m!("removeSuiteNamed:", "v24@0:8@16", iud_noop1),
            m!("removePersistentDomainForName:", "v24@0:8@16", iud_remove_domain),
        ],
        class_methods: [
            m!("standardUserDefaults", "@16@0:8", cud_standard),
        ]
    }
}
