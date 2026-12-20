//! Poly's own `DiskArbitration.framework`: thin Mach-O dylib shim over
//! `poly_mac_syslibs::diskarb`, exporting all 28 Chrome-for-macOS x64 imports.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::vec;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::{CStr, c_char, c_void};
use core::ptr;
use poly_mac_syslibs::diskarb::*;

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT64_TYPE: isize = 4;

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
    static __CFConstantStringClassReference: u8;
    static kCFBooleanTrue: *const c_void;
    static kCFBooleanFalse: *const c_void;
    fn CFDictionaryCreateMutable(
        alloc: *const c_void,
        cap: isize,
        key_cb: *const c_void,
        val_cb: *const c_void,
    ) -> *mut c_void;
    fn CFDictionarySetValue(dict: *mut c_void, key: *const c_void, val: *const c_void);
    fn CFStringCreateWithBytes(
        alloc: *const c_void,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external: u8,
    ) -> *const c_void;
    fn CFStringGetCString(s: *const c_void, buf: *mut c_char, cap: isize, encoding: u32) -> u8;
    fn CFStringGetLength(s: *const c_void) -> isize;
    fn CFNumberCreate(alloc: *const c_void, the_type: isize, value_ptr: *const c_void) -> *const c_void;
    fn CFRelease(cf: *const c_void);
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
    let msg = b"DiskArbitration[poly]: internal error\n";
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

macro_rules! da_key {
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

da_key!(kDADiskDescriptionDeviceModelKey, D_MODEL, K_DA_DISK_DESCRIPTION_DEVICE_MODEL_KEY);
da_key!(kDADiskDescriptionDeviceRevisionKey, D_REV, K_DA_DISK_DESCRIPTION_DEVICE_REVISION_KEY);
da_key!(kDADiskDescriptionDeviceVendorKey, D_VENDOR, K_DA_DISK_DESCRIPTION_DEVICE_VENDOR_KEY);
da_key!(kDADiskDescriptionMatchVolumeMountable, D_MOUNTABLE, K_DA_DISK_DESCRIPTION_MATCH_VOLUME_MOUNTABLE);
da_key!(kDADiskDescriptionMediaBSDNameKey, D_BSD, K_DA_DISK_DESCRIPTION_MEDIA_BSD_NAME_KEY);
da_key!(kDADiskDescriptionMediaRemovableKey, D_REM, K_DA_DISK_DESCRIPTION_MEDIA_REMOVABLE_KEY);
da_key!(kDADiskDescriptionMediaSizeKey, D_SIZE, K_DA_DISK_DESCRIPTION_MEDIA_SIZE_KEY);
da_key!(kDADiskDescriptionVolumeNameKey, D_VNAME, K_DA_DISK_DESCRIPTION_VOLUME_NAME_KEY);
da_key!(kDADiskDescriptionVolumePathKey, D_VPATH, K_DA_DISK_DESCRIPTION_VOLUME_PATH_KEY);
da_key!(kDADiskDescriptionVolumeUUIDKey, D_VUUID, K_DA_DISK_DESCRIPTION_VOLUME_UUID_KEY);
da_key!(kDADiskDescriptionWatchVolumePath, D_WATCH, K_DA_DISK_DESCRIPTION_WATCH_VOLUME_PATH);

fn cfstr(s: &str) -> *const c_void {
    // SAFETY: `s` is valid UTF-8 for the duration of the copy.
    unsafe { CFStringCreateWithBytes(ptr::null(), s.as_ptr(), s.len() as isize, K_CF_STRING_ENCODING_UTF8, 0) }
}

fn from_cfstr(cf: *const c_void) -> Option<alloc::string::String> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: caller passed a valid CFStringRef (non-null).
    let len = unsafe { CFStringGetLength(cf) };
    if len <= 0 {
        return Some(alloc::string::String::new());
    }
    let cap = (len as usize).saturating_mul(4).saturating_add(1).min(4096);
    let mut buf = vec![0u8; cap];
    // SAFETY: `buf` is writable for `cap` bytes.
    if unsafe { CFStringGetCString(cf, buf.as_mut_ptr().cast(), cap as isize, K_CF_STRING_ENCODING_UTF8) } == 0 {
        return None;
    }
    let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    core::str::from_utf8(&buf[..nul]).ok().map(alloc::string::String::from)
}

type DADiskCallback = extern "C" fn(disk: *mut Disk, context: *mut c_void);
type DADissenterCallback = extern "C" fn(disk: *mut Disk, dissenter: *const Dissenter, context: *mut c_void);

#[unsafe(no_mangle)]
pub extern "C" fn DASessionCreate(_allocator: *const c_void) -> *mut Session {
    Box::into_raw(Box::new(Session::new()))
}

#[unsafe(no_mangle)]
pub extern "C" fn DASessionScheduleWithRunLoop(session: *mut Session, run_loop: *mut c_void, _mode: *const c_void) {
    if !session.is_null() {
        // SAFETY: `session` came from `DASessionCreate`.
        unsafe { (*session).schedule(run_loop as usize) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DASessionUnscheduleFromRunLoop(session: *mut Session, run_loop: *mut c_void, _mode: *const c_void) {
    if !session.is_null() {
        // SAFETY: `session` came from `DASessionCreate`.
        unsafe { (*session).unschedule(run_loop as usize) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DADiskCreateFromBSDName(
    _allocator: *const c_void,
    _session: *mut Session,
    name: *const c_char,
) -> *mut Disk {
    if name.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: caller passes a NUL-terminated BSD device name.
    let s = unsafe { CStr::from_ptr(name) }.to_str().unwrap_or("");
    Box::into_raw(Box::new(Disk::from_bsd_name(s)))
}

#[unsafe(no_mangle)]
pub extern "C" fn DADiskCopyWholeDisk(disk: *mut Disk) -> *mut Disk {
    if disk.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: `disk` came from `DADiskCreateFromBSDName` / `DADiskCopyWholeDisk`.
    Box::into_raw(Box::new(unsafe { &*disk }.whole_disk()))
}

#[unsafe(no_mangle)]
pub extern "C" fn DADiskCopyIOMedia(_disk: *mut Disk) -> u32 {
    0 // IO_OBJECT_NULL
}

#[unsafe(no_mangle)]
pub extern "C" fn DADiskCopyDescription(disk: *mut Disk) -> *mut c_void {
    if disk.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: `disk` came from `DADiskCreateFromBSDName`.
    let d = unsafe { &*disk };
    // SAFETY: calls CoreFoundation dictionary/string/number constructors with valid pointers.
    unsafe {
        let dict = CFDictionaryCreateMutable(ptr::null(), 8, ptr::null(), ptr::null());
        if dict.is_null() {
            return ptr::null_mut();
        }
        let pairs: [(&CFConstStr, &str); 6] = [
            (&D_BSD, &d.bsd_name),
            (&D_MODEL, &d.device_model),
            (&D_VENDOR, &d.device_vendor),
            (&D_REV, &d.device_revision),
            (&D_VNAME, &d.volume_name),
            (&D_VPATH, &d.volume_path),
        ];
        for (k, v) in pairs {
            let val = cfstr(v);
            CFDictionarySetValue(dict, (k as *const CFConstStr).cast(), val);
            if !val.is_null() {
                CFRelease(val);
            }
        }
        let size_i64 = d.media_size as i64;
        let num = CFNumberCreate(ptr::null(), K_CF_NUMBER_SINT64_TYPE, (&raw const size_i64).cast());
        if !num.is_null() {
            CFDictionarySetValue(dict, (&raw const D_SIZE).cast(), num);
            CFRelease(num);
        }
        let rem = if d.removable { kCFBooleanTrue } else { kCFBooleanFalse };
        CFDictionarySetValue(dict, (&raw const D_REM).cast(), rem);
        dict
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DADiskClaim(
    disk: *mut Disk,
    _options: u32,
    _release: Option<DADiskCallback>,
    _release_ctx: *mut c_void,
    callback: Option<DADissenterCallback>,
    ctx: *mut c_void,
) {
    if !disk.is_null() {
        // SAFETY: `disk` came from `DADiskCreateFromBSDName`.
        unsafe { (*disk).claimed = true };
    }
    if let Some(cb) = callback {
        cb(disk, ptr::null(), ctx);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DADiskUnclaim(disk: *mut Disk) {
    if !disk.is_null() {
        // SAFETY: `disk` came from `DADiskCreateFromBSDName`.
        unsafe { (*disk).claimed = false };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DADiskUnmount(
    disk: *mut Disk,
    _options: u32,
    callback: Option<DADissenterCallback>,
    ctx: *mut c_void,
) {
    if !disk.is_null() {
        // SAFETY: `disk` came from `DADiskCreateFromBSDName`.
        unsafe { (*disk).mounted = false };
    }
    if let Some(cb) = callback {
        cb(disk, ptr::null(), ctx);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DADiskEject(
    disk: *mut Disk,
    _options: u32,
    callback: Option<DADissenterCallback>,
    ctx: *mut c_void,
) {
    if !disk.is_null() {
        // SAFETY: `disk` came from `DADiskCreateFromBSDName`.
        unsafe { (*disk).ejected = true };
    }
    if let Some(cb) = callback {
        cb(disk, ptr::null(), ctx);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DADissenterCreate(_allocator: *const c_void, status: i32, string: *const c_void) -> *mut Dissenter {
    let s = from_cfstr(string);
    Box::into_raw(Box::new(Dissenter::new(status, s.as_deref())))
}

#[unsafe(no_mangle)]
pub extern "C" fn DADissenterGetStatus(dissenter: *const Dissenter) -> i32 {
    if dissenter.is_null() {
        return K_DA_RETURN_SUCCESS;
    }
    // SAFETY: `dissenter` came from `DADissenterCreate`.
    unsafe { (*dissenter).status }
}

#[unsafe(no_mangle)]
pub extern "C" fn DADissenterGetStatusString(dissenter: *const Dissenter) -> *const c_void {
    if dissenter.is_null() {
        return ptr::null();
    }
    // SAFETY: `dissenter` came from `DADissenterCreate`.
    match unsafe { &(*dissenter).status_string } {
        Some(s) => cfstr(s),
        None => ptr::null(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DARegisterDiskAppearedCallback(
    session: *mut Session,
    _matching: *const c_void,
    callback: *const c_void,
    context: *mut c_void,
) {
    if !session.is_null() {
        // SAFETY: `session` came from `DASessionCreate`.
        unsafe { (*session).register_callback(CallbackKind::Appeared, callback as usize, context as usize) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DARegisterDiskDisappearedCallback(
    session: *mut Session,
    _matching: *const c_void,
    callback: *const c_void,
    context: *mut c_void,
) {
    if !session.is_null() {
        // SAFETY: `session` came from `DASessionCreate`.
        unsafe { (*session).register_callback(CallbackKind::Disappeared, callback as usize, context as usize) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn DARegisterDiskDescriptionChangedCallback(
    session: *mut Session,
    _matching: *const c_void,
    _watch: *const c_void,
    callback: *const c_void,
    context: *mut c_void,
) {
    if !session.is_null() {
        // SAFETY: `session` came from `DASessionCreate`.
        unsafe {
            (*session).register_callback(CallbackKind::DescriptionChanged, callback as usize, context as usize)
        };
    }
}
