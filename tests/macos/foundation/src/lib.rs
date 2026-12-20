//! Pure-Rust x86-64 Mach-O smoke test for Poly's `Foundation.framework`
//! (with `libSystem.B.dylib`, `libobjc.A.dylib`, and `CoreFoundation`).
//! Built on any host with `rust-lld -flavor darwin` (`cargo xtask boot-tests foundation`).

#![no_std]

use core::ffi::{c_char, c_void};
use core::sync::atomic::{AtomicI32, Ordering};

#[repr(C)]
#[derive(Clone, Copy)]
struct OperatingSystemVersion {
    major: isize,
    minor: isize,
    patch: isize,
}

unsafe extern "C" {
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
    fn strcmp(a: *const c_char, b: *const c_char) -> i32;

    // libobjc
    fn objc_msgSend(this: u64, sel: u64) -> u64;
    fn objc_msgSend_stret(out: *mut c_void, this: u64, sel: u64);
    fn sel_registerName(name: *const c_char) -> u64;
    fn objc_getClass(name: *const c_char) -> u64;

    // CoreFoundation (re-exported by Foundation)
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFDataGetTypeID() -> usize;
    static kCFBooleanTrue: *const c_void;
    static kCFNull: *const c_void;

    // Foundation C functions & classes
    fn NSHomeDirectory() -> u64;
    fn NSTemporaryDirectory() -> u64;
    fn NSSearchPathForDirectoriesInDomains(dir: usize, mask: usize, expand: i8) -> u64;
    fn NSClassFromString(name: u64) -> u64;
    static NSCocoaErrorDomain: *const c_void;
    #[link_name = "OBJC_CLASS_$_NSString"]
    static OBJC_CLASS_NSSTRING: u8;
    #[link_name = "OBJC_CLASS_$_NSArray"]
    static OBJC_CLASS_NSARRAY: u8;
    #[link_name = "OBJC_CLASS_$_NSDictionary"]
    static OBJC_CLASS_NSDICTIONARY: u8;
    #[link_name = "OBJC_CLASS_$_NSData"]
    static OBJC_CLASS_NSDATA: u8;
    #[link_name = "OBJC_CLASS_$_NSNumber"]
    static OBJC_CLASS_NSNUMBER: u8;
    #[link_name = "OBJC_CLASS_$_NSAutoreleasePool"]
    static OBJC_CLASS_NSAUTORELEASEPOOL: u8;
    #[link_name = "OBJC_CLASS_$_NSBundle"]
    static OBJC_CLASS_NSBUNDLE: u8;
    #[link_name = "OBJC_CLASS_$_NSFileManager"]
    static OBJC_CLASS_NSFILEMANAGER: u8;
    #[link_name = "OBJC_CLASS_$_NSException"]
    static OBJC_CLASS_NSEXCEPTION: u8;
    #[link_name = "OBJC_CLASS_$_NSProcessInfo"]
    static OBJC_CLASS_NSPROCESSINFO: u8;
}

static FAILURES: AtomicI32 = AtomicI32::new(0);

fn say(s: &[u8]) {
    // SAFETY: valid slice write to stdout.
    unsafe { write(1, s.as_ptr().cast(), s.len()) };
}

fn check(name: &[u8], ok: bool) {
    if ok {
        say(b"ok ");
    } else {
        say(b"not ok ");
        FAILURES.fetch_add(1, Ordering::Relaxed);
    }
    say(name);
    say(b"\n");
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    say(b"not ok panic\n");
    // SAFETY: abort never returns.
    unsafe { abort() }
}

fn sel(name: &core::ffi::CStr) -> u64 {
    // SAFETY: valid C string selector name.
    unsafe { sel_registerName(name.as_ptr()) }
}

fn send0(obj: u64, s: u64) -> u64 {
    // SAFETY: 0-arg ObjC message send.
    unsafe { objc_msgSend(obj, s) }
}

fn send1(obj: u64, s: u64, a: u64) -> u64 {
    // SAFETY: `objc_msgSend` dispatches to the 1-arg signature.
    let f: unsafe extern "C" fn(u64, u64, u64) -> u64 = unsafe { core::mem::transmute(objc_msgSend as *const ()) };
    // SAFETY: valid message send.
    unsafe { f(obj, s, a) }
}

fn send2(obj: u64, s: u64, a: u64, b: u64) -> u64 {
    // SAFETY: `objc_msgSend` dispatches to the 2-arg signature.
    let f: unsafe extern "C" fn(u64, u64, u64, u64) -> u64 = unsafe { core::mem::transmute(objc_msgSend as *const ()) };
    // SAFETY: valid message send.
    unsafe { f(obj, s, a, b) }
}

fn send3(obj: u64, s: u64, a: u64, b: u64, c: u64) -> u64 {
    // SAFETY: `objc_msgSend` dispatches to the 3-arg signature.
    let f: unsafe extern "C" fn(u64, u64, u64, u64, u64) -> u64 =
        unsafe { core::mem::transmute(objc_msgSend as *const ()) };
    // SAFETY: valid message send.
    unsafe { f(obj, s, a, b, c) }
}

fn nsstr(s: &core::ffi::CStr) -> u64 {
    let cls = (&raw const OBJC_CLASS_NSSTRING) as u64;
    send1(cls, sel(c"stringWithUTF8String:"), s.as_ptr() as u64)
}

#[unsafe(no_mangle)]
pub extern "C" fn main(_argc: i32, _argv: *const *const c_char) -> i32 {
    // SAFETY: calling Poly's `Foundation.framework`, `CoreFoundation`, and `libobjc`.
    unsafe {
        // 1. NSAutoreleasePool
        let pool_cls = (&raw const OBJC_CLASS_NSAUTORELEASEPOOL) as u64;
        let pool = send0(pool_cls, sel(c"new"));
        check(b"NSAutoreleasePool created", pool != 0);

        // 2. NSString + UTF8String + path + compare + CF toll-free bridge
        let s = nsstr(c"/usr/local/");
        let joined = send1(s, sel(c"stringByAppendingPathComponent:"), nsstr(c"bin"));
        let utf8 = send0(joined, sel(c"UTF8String")) as *const c_char;
        let last = send0(joined, sel(c"lastPathComponent"));
        let last_utf8 = send0(last, sel(c"UTF8String")) as *const c_char;
        check(
            b"NSString path methods + UTF8String + CFString bridge",
            !utf8.is_null()
                && strcmp(utf8, c"/usr/local/bin".as_ptr()) == 0
                && strcmp(last_utf8, c"bin".as_ptr()) == 0
                && CFGetTypeID(joined as *const c_void) == CFStringGetTypeID(),
        );
        let cmp = send1(nsstr(c"abc"), sel(c"compare:"), nsstr(c"abd")) as isize;
        check(b"NSString compare:", cmp == -1);

        // 3. NSData + CFData bridge
        let data_cls = (&raw const OBJC_CLASS_NSDATA) as u64;
        let payload = b"abc";
        let d = send2(data_cls, sel(c"dataWithBytes:length:"), payload.as_ptr() as u64, 3);
        let empty = send2(data_cls, sel(c"dataWithBytes:length:"), 0, 0);
        check(
            b"NSData length/bytes/empty + CFData bridge",
            send0(d, sel(c"length")) == 3
                && send0(empty, sel(c"bytes")) == 0
                && CFGetTypeID(d as *const c_void) == CFDataGetTypeID(),
        );

        // 4. NSArray + CFArray bridge
        let arr_cls = (&raw const OBJC_CLASS_NSARRAY) as u64;
        let elems = [nsstr(c"one"), nsstr(c"two")];
        let arr = send2(arr_cls, sel(c"arrayWithObjects:count:"), elems.as_ptr() as u64, 2);
        check(
            b"NSArray count/objectAtIndex + CFArray bridge",
            send0(arr, sel(c"count")) == 2
                && send1(arr, sel(c"objectAtIndex:"), 1) == elems[1]
                && CFGetTypeID(arr as *const c_void) == CFArrayGetTypeID(),
        );

        // 5. NSDictionary + CFDictionary bridge
        let dict_cls = (&raw const OBJC_CLASS_NSDICTIONARY) as u64;
        let k = [nsstr(c"k")];
        let v = [nsstr(c"v")];
        let dict =
            send3(dict_cls, sel(c"dictionaryWithObjects:forKeys:count:"), v.as_ptr() as u64, k.as_ptr() as u64, 1);
        check(
            b"NSDictionary lookup + CFDictionary bridge",
            send0(dict, sel(c"count")) == 1
                && send1(dict, sel(c"objectForKey:"), nsstr(c"k")) != 0
                && CFGetTypeID(dict as *const c_void) == CFDictionaryGetTypeID(),
        );

        // 6. NSNumber & CFBoolean / NSNull singletons
        let num_cls = (&raw const OBJC_CLASS_NSNUMBER) as u64;
        let n42 = send1(num_cls, sel(c"numberWithInt:"), 42);
        let yes_num = send1(num_cls, sel(c"numberWithBool:"), 1);
        check(
            b"NSNumber intValue & @YES == kCFBooleanTrue",
            send0(n42, sel(c"intValue")) as i32 == 42 && yes_num == kCFBooleanTrue as u64 && !kCFNull.is_null(),
        );

        // 7. NSBundle & NSFileManager
        let bundle = send0((&raw const OBJC_CLASS_NSBUNDLE) as u64, sel(c"mainBundle"));
        let fm = send0((&raw const OBJC_CLASS_NSFILEMANAGER) as u64, sel(c"defaultManager"));
        let fm2 = send0((&raw const OBJC_CLASS_NSFILEMANAGER) as u64, sel(c"defaultManager"));
        check(b"NSBundle mainBundle & NSFileManager singleton", bundle != 0 && fm != 0 && fm == fm2);

        // 8. NSException (unraised properties)
        let exc_cls = (&raw const OBJC_CLASS_NSEXCEPTION) as u64;
        let exc = send3(exc_cls, sel(c"exceptionWithName:reason:userInfo:"), nsstr(c"TestExc"), nsstr(c"because"), 0);
        let addrs = send0(exc, sel(c"callStackReturnAddresses"));
        check(b"NSException init/properties", exc != 0 && send0(addrs, sel(c"count")) == 0);

        // 9. NSHomeDirectory, NSTemporaryDirectory, NSSearchPathForDirectoriesInDomains
        let home = NSHomeDirectory();
        let tmp = NSTemporaryDirectory();
        let libs = NSSearchPathForDirectoriesInDomains(5, 0x0ffff, 1);
        check(
            b"NSHomeDirectory, NSTemporaryDirectory, NSSearchPath",
            home != 0
                && tmp != 0
                && send0(libs, sel(c"count")) >= 4
                && NSClassFromString(nsstr(c"NSString")) == objc_getClass(c"NSString".as_ptr())
                && !NSCocoaErrorDomain.is_null(),
        );

        // 10. NSProcessInfo + operatingSystemVersion (stret >= 13)
        let pi = send0((&raw const OBJC_CLASS_NSPROCESSINFO) as u64, sel(c"processInfo"));
        let mut ver = OperatingSystemVersion { major: 0, minor: 0, patch: 0 };
        objc_msgSend_stret((&raw mut ver).cast(), pi, sel(c"operatingSystemVersion"));
        check(b"NSProcessInfo operatingSystemVersion >= 13", ver.major >= 13);

        // Drain autorelease pool
        send0(pool, sel(c"drain"));
        say(b"foundation: done\n");
        if FAILURES.load(Ordering::Relaxed) == 0 { 0 } else { 1 }
    }
}
