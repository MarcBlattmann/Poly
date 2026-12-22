//! Poly's own `UserNotifications.framework`: thin Mach-O dylib shim over
//! `poly_mac_syslibs::usernotif`, exporting all 12 Chrome-for-macOS x64 imports.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals)]

use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{AtomicU64, Ordering};
use poly_mac_syslibs::usernotif::*;

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn calloc(n: usize, size: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
    static __CFConstantStringClassReference: u8;
    #[link_name = "OBJC_CLASS_$_NSObject"]
    static OBJC_CLASS_NSOBJECT: ClassObj;
    #[link_name = "OBJC_METACLASS_$_NSObject"]
    static OBJC_METACLASS_NSOBJECT: ClassObj;
    #[link_name = "_objc_empty_cache"]
    static OBJC_EMPTY_CACHE: u64;
}

struct Malloc;

// SAFETY: delegates to libSystem's 16-byte-aligned C allocator.
unsafe impl GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > 16 {
            return ptr::null_mut();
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
            return ptr::null_mut();
        }
        // SAFETY: `ptr` came from malloc/realloc.
        unsafe { realloc(ptr.cast(), new_size.max(1)).cast() }
    }
}

#[global_allocator]
static ALLOC: Malloc = Malloc;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    let msg = b"UserNotifications[poly]: internal error\n";
    // SAFETY: static buffer write to stderr followed by abort.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

#[repr(transparent)]
pub struct Shared<T>(pub T);
// SAFETY: read-only static metadata.
unsafe impl<T> Sync for Shared<T> {}

#[repr(C)]
pub struct CFConstStr {
    isa: *const u8,
    info: u64,
    data: *const u8,
    len: usize,
}
// SAFETY: immutable CFConstantString record.
unsafe impl Sync for CFConstStr {}

macro_rules! un_str {
    ($sym:ident, $data:ident, $val:expr) => {
        static $data: CFConstStr = CFConstStr {
            isa: &raw const __CFConstantStringClassReference,
            info: 0x07C8,
            data: $val.as_ptr(),
            len: $val.len(),
        };
        #[unsafe(no_mangle)]
        pub static $sym: Shared<*const CFConstStr> = Shared(&raw const $data);
    };
}

un_str!(UNErrorDomain, D_ERR, UN_ERROR_DOMAIN);
un_str!(UNNotificationAttachmentOptionsTypeHintKey, D_HINT, UN_NOTIFICATION_ATTACHMENT_OPTIONS_TYPE_HINT_KEY);
un_str!(UNNotificationDefaultActionIdentifier, D_DEF, UN_NOTIFICATION_DEFAULT_ACTION_IDENTIFIER);
un_str!(UNNotificationDismissActionIdentifier, D_DISMISS, UN_NOTIFICATION_DISMISS_ACTION_IDENTIFIER);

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

static CURRENT_CENTER: AtomicU64 = AtomicU64::new(0);

fn alloc_obj(cls: &ClassObj) -> u64 {
    // SAFETY: allocates an 8-byte ObjC instance header pointing to `cls`.
    unsafe {
        let p = calloc(1, 8).cast::<*const ClassObj>();
        if p.is_null() {
            return 0;
        }
        *p = cls;
        p as u64
    }
}

extern "C" fn center_current(_cls: u64, _cmd: u64) -> u64 {
    let existing = CURRENT_CENTER.load(Ordering::Acquire);
    if existing != 0 {
        return existing;
    }
    let obj = alloc_obj(&UNCENTER_CLASS.0);
    CURRENT_CENTER.store(obj, Ordering::Release);
    obj
}
extern "C" fn request_with_id(_cls: u64, _cmd: u64, _id: u64, _content: u64, _trigger: u64) -> u64 {
    alloc_obj(&UNREQUEST_CLASS.0)
}
extern "C" fn center_set_categories(_this: u64, _cmd: u64, _cats: u64) {}
extern "C" fn center_remove_all(_this: u64, _cmd: u64) {}

macro_rules! m {
    ($name:literal, $types:literal, $f:expr) => {
        Entry { name: concat!($name, "\0").as_ptr(), types: concat!($types, "\0").as_ptr(), imp: $f as *const () }
    };
}

static UNCENTER_CLS_M: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("currentNotificationCenter", "@16@0:8", center_current)] });
static UNCENTER_INST_M: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [
        m!("setNotificationCategories:", "v24@0:8@16", center_set_categories),
        m!("removeAllDeliveredNotifications", "v16@0:8", center_remove_all),
    ],
});
static UNREQUEST_CLS_M: Shared<List<1>> = Shared(List {
    entsize: 24,
    count: 1,
    entries: [m!("requestWithIdentifier:content:trigger:", "@40@0:8@16@24@32", request_with_id)],
});

macro_rules! define_un_cls {
    ($name:literal, $cls:ident, $meta:ident, $ro:ident, $mro:ident, $super_c:expr, $super_m:expr, $inst:expr, $cls_m:expr) => {
        static $ro: Shared<Ro> = Shared(Ro {
            flags: 0x0080_0000, // RO_POLY_STUB
            instance_start: 8,
            instance_size: 8,
            reserved: 0,
            ivar_layout: 0,
            name: concat!($name, "\0").as_ptr(),
            methods: $inst,
            protocols: 0,
            ivars: 0,
            weak_ivar_layout: 0,
            properties: 0,
        });
        static $mro: Shared<Ro> = Shared(Ro {
            flags: 0x0080_0001, // RO_META | RO_POLY_STUB
            instance_start: 40,
            instance_size: 40,
            reserved: 0,
            ivar_layout: 0,
            name: concat!($name, "\0").as_ptr(),
            methods: $cls_m,
            protocols: 0,
            ivars: 0,
            weak_ivar_layout: 0,
            properties: 0,
        });
        #[unsafe(export_name = concat!("OBJC_METACLASS_$_", $name))]
        pub static $meta: Shared<ClassObj> = Shared(ClassObj {
            isa: &raw const OBJC_METACLASS_NSOBJECT,
            superclass: $super_m,
            cache: &raw const OBJC_EMPTY_CACHE,
            vtable: 0,
            data: &raw const $mro.0,
        });
        #[unsafe(export_name = concat!("OBJC_CLASS_$_", $name))]
        pub static $cls: Shared<ClassObj> = Shared(ClassObj {
            isa: &raw const $meta.0,
            superclass: $super_c,
            cache: &raw const OBJC_EMPTY_CACHE,
            vtable: 0,
            data: &raw const $ro.0,
        });
    };
}

define_un_cls!(
    "UNMutableNotificationContent",
    UNCONTENT_CLASS,
    UNCONTENT_META,
    UNCONTENT_RO,
    UNCONTENT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    ptr::null(),
    ptr::null()
);
define_un_cls!(
    "UNNotificationAction",
    UNACTION_CLASS,
    UNACTION_META,
    UNACTION_RO,
    UNACTION_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    ptr::null(),
    ptr::null()
);
define_un_cls!(
    "UNNotificationAttachment",
    UNATTACH_CLASS,
    UNATTACH_META,
    UNATTACH_RO,
    UNATTACH_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    ptr::null(),
    ptr::null()
);
define_un_cls!(
    "UNNotificationCategory",
    UNCAT_CLASS,
    UNCAT_META,
    UNCAT_RO,
    UNCAT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    ptr::null(),
    ptr::null()
);
define_un_cls!(
    "UNNotificationRequest",
    UNREQUEST_CLASS,
    UNREQUEST_META,
    UNREQUEST_RO,
    UNREQUEST_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    ptr::null(),
    &raw const UNREQUEST_CLS_M.0 as *const u8
);
define_un_cls!(
    "UNTextInputNotificationAction",
    UNTIACTION_CLASS,
    UNTIACTION_META,
    UNTIACTION_RO,
    UNTIACTION_META_RO,
    &raw const UNACTION_CLASS.0,
    &raw const UNACTION_META.0,
    ptr::null(),
    ptr::null()
);
define_un_cls!(
    "UNTextInputNotificationResponse",
    UNTIRESP_CLASS,
    UNTIRESP_META,
    UNTIRESP_RO,
    UNTIRESP_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    ptr::null(),
    ptr::null()
);
define_un_cls!(
    "UNUserNotificationCenter",
    UNCENTER_CLASS,
    UNCENTER_META,
    UNCENTER_RO,
    UNCENTER_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const UNCENTER_INST_M.0 as *const u8,
    &raw const UNCENTER_CLS_M.0 as *const u8
);

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static CLASS_LIST: Shared<[*const ClassObj; 8]> = Shared([
    &raw const UNCONTENT_CLASS.0,
    &raw const UNACTION_CLASS.0,
    &raw const UNATTACH_CLASS.0,
    &raw const UNCAT_CLASS.0,
    &raw const UNREQUEST_CLASS.0,
    &raw const UNTIACTION_CLASS.0,
    &raw const UNTIRESP_CLASS.0,
    &raw const UNCENTER_CLASS.0,
]);
