//! FFI declarations for Poly's `libSystem.B.dylib`, `libobjc.A.dylib`, and
//! `CoreFoundation.framework`.

#![allow(dead_code)]

use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::{c_char, c_void};

pub type Ref = *const c_void;
pub type CFIndex = isize;
pub type Boolean = u8;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CFRange {
    pub location: CFIndex,
    pub length: CFIndex,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NSRange {
    pub location: usize,
    pub length: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CFArrayCallBacks {
    pub version: CFIndex,
    pub retain: Option<unsafe extern "C" fn(Ref, Ref) -> Ref>,
    pub release: Option<unsafe extern "C" fn(Ref, Ref)>,
    pub copy_description: Option<unsafe extern "C" fn(Ref) -> Ref>,
    pub equal: Option<unsafe extern "C" fn(Ref, Ref) -> Boolean>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CFDictionaryKeyCallBacks {
    pub version: CFIndex,
    pub retain: Option<unsafe extern "C" fn(Ref, Ref) -> Ref>,
    pub release: Option<unsafe extern "C" fn(Ref, Ref)>,
    pub copy_description: Option<unsafe extern "C" fn(Ref) -> Ref>,
    pub equal: Option<unsafe extern "C" fn(Ref, Ref) -> Boolean>,
    pub hash: Option<unsafe extern "C" fn(Ref) -> usize>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CFDictionaryValueCallBacks {
    pub version: CFIndex,
    pub retain: Option<unsafe extern "C" fn(Ref, Ref) -> Ref>,
    pub release: Option<unsafe extern "C" fn(Ref, Ref)>,
    pub copy_description: Option<unsafe extern "C" fn(Ref) -> Ref>,
    pub equal: Option<unsafe extern "C" fn(Ref, Ref) -> Boolean>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CFSetCallBacks {
    pub version: CFIndex,
    pub retain: Option<unsafe extern "C" fn(Ref, Ref) -> Ref>,
    pub release: Option<unsafe extern "C" fn(Ref, Ref)>,
    pub copy_description: Option<unsafe extern "C" fn(Ref) -> Ref>,
    pub equal: Option<unsafe extern "C" fn(Ref, Ref) -> Boolean>,
    pub hash: Option<unsafe extern "C" fn(Ref) -> usize>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CFRunLoopTimerContext {
    pub version: CFIndex,
    pub info: *mut c_void,
    pub retain: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    pub release: Option<unsafe extern "C" fn(*const c_void)>,
    pub copy_description: Option<unsafe extern "C" fn(*const c_void) -> Ref>,
}

pub const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
pub const K_CF_URL_POSIX_PATH_STYLE: CFIndex = 0;

pub const K_CF_NUMBER_SINT8_TYPE: CFIndex = 1;
pub const K_CF_NUMBER_SINT16_TYPE: CFIndex = 2;
pub const K_CF_NUMBER_SINT32_TYPE: CFIndex = 3;
pub const K_CF_NUMBER_SINT64_TYPE: CFIndex = 4;
pub const K_CF_NUMBER_FLOAT32_TYPE: CFIndex = 5;
pub const K_CF_NUMBER_FLOAT64_TYPE: CFIndex = 6;
pub const K_CF_NUMBER_CHAR_TYPE: CFIndex = 7;
pub const K_CF_NUMBER_SHORT_TYPE: CFIndex = 8;
pub const K_CF_NUMBER_INT_TYPE: CFIndex = 9;
pub const K_CF_NUMBER_LONG_TYPE: CFIndex = 10;
pub const K_CF_NUMBER_LONG_LONG_TYPE: CFIndex = 11;
pub const K_CF_NUMBER_FLOAT_TYPE: CFIndex = 12;
pub const K_CF_NUMBER_DOUBLE_TYPE: CFIndex = 13;

pub const CF_ID_STRING: usize = 7;
pub const CF_ID_NULL: usize = 16;
pub const CF_ID_SET: usize = 17;
pub const CF_ID_DICTIONARY: usize = 18;
pub const CF_ID_ARRAY: usize = 19;
pub const CF_ID_DATA: usize = 20;
pub const CF_ID_BOOLEAN: usize = 21;
pub const CF_ID_NUMBER: usize = 22;
pub const CF_ID_URL: usize = 29;
pub const CF_ID_DATE: usize = 42;
pub const CF_MUTABLE_BIT: usize = 1 << 17;

pub const O_RDONLY: i32 = 0;
pub const O_WRONLY: i32 = 1;
pub const O_CREAT: i32 = 0x0200;
pub const O_TRUNC: i32 = 0x0400;
pub const O_DIRECTORY: i32 = 0x0010_0000;
pub const F_GETPATH: i32 = 50;
pub const S_IFMT: u16 = 0o170000;
pub const S_IFDIR: u16 = 0o040000;
pub const S_IFREG: u16 = 0o100000;

unsafe extern "C" {
    // ---- libSystem ----
    pub fn malloc(n: usize) -> *mut c_void;
    pub fn calloc(n: usize, size: usize) -> *mut c_void;
    pub fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    pub fn free(p: *mut c_void);
    pub fn posix_memalign(out: *mut *mut c_void, align: usize, n: usize) -> i32;
    pub fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    pub fn read(fd: i32, buf: *mut c_void, n: usize) -> isize;
    pub fn open(path: *const c_char, flags: i32, ...) -> i32;
    pub fn close(fd: i32) -> i32;
    pub fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    pub fn abort() -> !;
    pub fn getpid() -> i32;
    pub fn getuid() -> u32;
    pub fn getentropy(buf: *mut c_void, len: usize) -> i32;
    pub fn __error() -> *mut i32;
    pub fn mkdir(path: *const c_char, mode: u16) -> i32;
    pub fn rmdir(path: *const c_char) -> i32;
    pub fn unlink(path: *const c_char) -> i32;
    pub fn chmod(path: *const c_char, mode: u16) -> i32;
    pub fn symlink(target: *const c_char, linkpath: *const c_char) -> i32;
    #[link_name = "stat$INODE64"]
    pub fn stat(path: *const c_char, buf: *mut u8) -> i32;
    #[link_name = "lstat$INODE64"]
    pub fn lstat(path: *const c_char, buf: *mut u8) -> i32;
    pub fn _NSGetArgc() -> *mut i32;
    pub fn _NSGetArgv() -> *mut *const *const c_char;
    pub fn _NSGetEnviron() -> *mut *const *const c_char;
    pub fn _NSGetExecutablePath(buf: *mut c_char, size: *mut u32) -> i32;
    pub fn pthread_main_np() -> i32;
    pub fn pthread_self() -> usize;
    pub fn _Block_copy(block: *const c_void) -> *mut c_void;
    pub fn _Block_release(block: *const c_void);

    // ---- libobjc ----
    #[link_name = "OBJC_CLASS_$_NSObject"]
    pub static OBJC_CLASS_NSOBJECT: crate::objc_class::ClassObj;
    #[link_name = "OBJC_METACLASS_$_NSObject"]
    pub static OBJC_METACLASS_NSOBJECT: crate::objc_class::ClassObj;
    pub static _objc_empty_cache: [u64; 2];

    pub fn objc_msgSend(this: u64, sel: u64) -> u64;
    pub fn objc_retain(obj: u64) -> u64;
    pub fn objc_release(obj: u64);
    pub fn objc_autorelease(obj: u64) -> u64;
    pub fn objc_autoreleasePoolPush() -> *mut c_void;
    pub fn objc_autoreleasePoolPop(token: *mut c_void);
    pub fn objc_exception_throw(exc: u64) -> !;
    pub fn objc_getClass(name: *const c_char) -> u64;
    pub fn objc_lookUpClass(name: *const c_char) -> u64;
    pub fn sel_registerName(name: *const c_char) -> u64;
    pub fn sel_getName(sel: u64) -> *const c_char;
    pub fn object_getClass(obj: u64) -> u64;
    pub fn object_isClass(obj: u64) -> i8;
    pub fn object_dispose(obj: u64) -> u64;
    pub fn class_createInstance(cls: u64, extra_bytes: usize) -> u64;
    pub fn class_getName(cls: u64) -> *const c_char;
    pub fn class_addMethod(cls: u64, sel: u64, imp: *const (), types: *const c_char) -> i8;
    pub fn class_replaceMethod(cls: u64, sel: u64, imp: *const (), types: *const c_char) -> *const ();
    pub fn class_copyMethodList(cls: u64, out_count: *mut u32) -> *mut *mut c_void;
    pub fn method_getName(m: *mut c_void) -> u64;
    pub fn method_getImplementation(m: *mut c_void) -> *const ();
    pub fn method_getTypeEncoding(m: *mut c_void) -> *const c_char;

    // ---- CoreFoundation ----
    pub static __CFConstantStringClassReference: u8;
    pub static kCFBooleanTrue: Ref;
    pub static kCFBooleanFalse: Ref;
    pub static kCFNull: Ref;
    pub static kCFRunLoopDefaultMode: Ref;
    pub static kCFRunLoopCommonModes: Ref;
    pub static NSGenericException: Ref;
    pub static NSRangeException: Ref;
    pub static NSInvalidArgumentException: Ref;
    pub static kCFTypeArrayCallBacks: CFArrayCallBacks;
    pub static kCFTypeDictionaryKeyCallBacks: CFDictionaryKeyCallBacks;
    pub static kCFTypeDictionaryValueCallBacks: CFDictionaryValueCallBacks;
    pub static kCFTypeSetCallBacks: CFSetCallBacks;

    pub fn _CFRuntimeBridgeClasses(type_and_flags: usize, objc_class: *const c_void);
    pub fn CFRetain(cf: Ref) -> Ref;
    pub fn CFRelease(cf: Ref);
    pub fn CFGetRetainCount(cf: Ref) -> CFIndex;
    pub fn CFGetTypeID(cf: Ref) -> usize;
    pub fn CFEqual(a: Ref, b: Ref) -> Boolean;
    pub fn CFHash(cf: Ref) -> usize;
    pub fn CFCopyDescription(cf: Ref) -> Ref;

    // CFString
    pub fn CFStringCreateWithBytes(
        alloc: Ref,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: u32,
        is_external: Boolean,
    ) -> Ref;
    pub fn CFStringCreateWithCharacters(alloc: Ref, chars: *const u16, num_chars: CFIndex) -> Ref;
    pub fn CFStringCreateCopy(alloc: Ref, s: Ref) -> Ref;
    pub fn CFStringCreateMutable(alloc: Ref, max_len: CFIndex) -> Ref;
    pub fn CFStringCreateMutableCopy(alloc: Ref, max_len: CFIndex, s: Ref) -> Ref;
    pub fn CFStringGetLength(s: Ref) -> CFIndex;
    pub fn CFStringGetCharacterAtIndex(s: Ref, idx: CFIndex) -> u16;
    pub fn CFStringGetCharacters(s: Ref, range: CFRange, buf: *mut u16);
    pub fn CFStringGetCString(s: Ref, buf: *mut c_char, buf_size: CFIndex, encoding: u32) -> Boolean;
    pub fn CFStringAppend(s: Ref, appended: Ref);
    pub fn CFStringReplaceAll(s: Ref, replacement: Ref);

    // CFData
    pub fn CFDataCreate(alloc: Ref, bytes: *const u8, len: CFIndex) -> Ref;
    pub fn CFDataCreateCopy(alloc: Ref, d: Ref) -> Ref;
    pub fn CFDataCreateMutable(alloc: Ref, capacity: CFIndex) -> Ref;
    pub fn CFDataCreateMutableCopy(alloc: Ref, capacity: CFIndex, d: Ref) -> Ref;
    pub fn CFDataGetLength(d: Ref) -> CFIndex;
    pub fn CFDataGetBytePtr(d: Ref) -> *const u8;
    pub fn CFDataGetMutableBytePtr(d: Ref) -> *mut u8;
    pub fn CFDataAppendBytes(d: Ref, bytes: *const u8, len: CFIndex);
    pub fn CFDataSetLength(d: Ref, len: CFIndex);
    pub fn CFDataIncreaseLength(d: Ref, extra: CFIndex);
    pub fn CFDataReplaceBytes(d: Ref, range: CFRange, bytes: *const u8, len: CFIndex);

    // CFArray
    pub fn CFArrayCreate(alloc: Ref, values: *const Ref, num: CFIndex, cb: *const CFArrayCallBacks) -> Ref;
    pub fn CFArrayCreateCopy(alloc: Ref, arr: Ref) -> Ref;
    pub fn CFArrayCreateMutable(alloc: Ref, capacity: CFIndex, cb: *const CFArrayCallBacks) -> Ref;
    pub fn CFArrayCreateMutableCopy(alloc: Ref, capacity: CFIndex, arr: Ref) -> Ref;
    pub fn CFArrayGetCount(arr: Ref) -> CFIndex;
    pub fn CFArrayGetValueAtIndex(arr: Ref, idx: CFIndex) -> Ref;
    pub fn CFArrayAppendValue(arr: Ref, val: Ref);
    pub fn CFArrayInsertValueAtIndex(arr: Ref, idx: CFIndex, val: Ref);
    pub fn CFArrayRemoveValueAtIndex(arr: Ref, idx: CFIndex);
    pub fn CFArrayRemoveAllValues(arr: Ref);

    // CFDictionary
    pub fn CFDictionaryCreate(
        alloc: Ref,
        keys: *const Ref,
        values: *const Ref,
        num: CFIndex,
        kcb: *const CFDictionaryKeyCallBacks,
        vcb: *const CFDictionaryValueCallBacks,
    ) -> Ref;
    pub fn CFDictionaryCreateCopy(alloc: Ref, d: Ref) -> Ref;
    pub fn CFDictionaryCreateMutable(
        alloc: Ref,
        capacity: CFIndex,
        kcb: *const CFDictionaryKeyCallBacks,
        vcb: *const CFDictionaryValueCallBacks,
    ) -> Ref;
    pub fn CFDictionaryCreateMutableCopy(alloc: Ref, capacity: CFIndex, d: Ref) -> Ref;
    pub fn CFDictionaryGetCount(d: Ref) -> CFIndex;
    pub fn CFDictionaryGetValue(d: Ref, key: Ref) -> Ref;
    pub fn CFDictionaryGetKeysAndValues(d: Ref, keys: *mut Ref, values: *mut Ref);
    pub fn CFDictionarySetValue(d: Ref, key: Ref, val: Ref);
    pub fn CFDictionaryRemoveValue(d: Ref, key: Ref);
    pub fn CFDictionaryRemoveAllValues(d: Ref);

    // CFSet
    pub fn CFSetCreate(alloc: Ref, values: *const Ref, num: CFIndex, cb: *const CFSetCallBacks) -> Ref;
    pub fn CFSetCreateMutable(alloc: Ref, capacity: CFIndex, cb: *const CFSetCallBacks) -> Ref;
    pub fn CFSetGetCount(s: Ref) -> CFIndex;
    pub fn CFSetContainsValue(s: Ref, val: Ref) -> Boolean;
    pub fn CFSetAddValue(s: Ref, val: Ref);
    pub fn CFSetRemoveValue(s: Ref, val: Ref);
    pub fn CFSetGetValues(s: Ref, values: *mut Ref);

    // CFNumber / CFBoolean / CFDate / CFURL
    pub fn CFNumberCreate(alloc: Ref, ty: CFIndex, val_ptr: *const c_void) -> Ref;
    pub fn CFNumberGetType(num: Ref) -> CFIndex;
    pub fn CFNumberGetValue(num: Ref, ty: CFIndex, out_ptr: *mut c_void) -> Boolean;
    pub fn CFNumberCompare(a: Ref, b: Ref, ctx: *mut c_void) -> CFIndex;
    pub fn CFBooleanGetValue(b: Ref) -> Boolean;
    pub fn CFAbsoluteTimeGetCurrent() -> f64;
    pub fn CFDateCreate(alloc: Ref, at: f64) -> Ref;
    pub fn CFDateGetAbsoluteTime(d: Ref) -> f64;
    pub fn CFURLCreateWithFileSystemPath(alloc: Ref, path: Ref, style: CFIndex, is_dir: Boolean) -> Ref;
    pub fn CFURLCreateWithString(alloc: Ref, s: Ref, base: Ref) -> Ref;
    pub fn CFURLCopyFileSystemPath(url: Ref, style: CFIndex) -> Ref;
    pub fn CFURLGetString(url: Ref) -> Ref;
    pub fn CFURLCopyScheme(url: Ref) -> Ref;

    // CFBundle
    pub fn CFBundleGetMainBundle() -> Ref;
    pub fn CFBundleCreate(alloc: Ref, url: Ref) -> Ref;
    pub fn CFBundleGetBundleWithIdentifier(ident: Ref) -> Ref;
    pub fn CFBundleGetIdentifier(bundle: Ref) -> Ref;
    pub fn CFBundleGetInfoDictionary(bundle: Ref) -> Ref;
    pub fn CFBundleGetValueForInfoDictionaryKey(bundle: Ref, key: Ref) -> Ref;
    pub fn CFBundleCopyBundleURL(bundle: Ref) -> Ref;
    pub fn CFBundleCopyExecutableURL(bundle: Ref) -> Ref;
    pub fn CFBundleCopyResourcesDirectoryURL(bundle: Ref) -> Ref;
    pub fn CFBundleCopyResourceURL(bundle: Ref, name: Ref, ext: Ref, subdir: Ref) -> Ref;
    pub fn CFBundleCopyResourceURLsOfType(bundle: Ref, ext: Ref, subdir: Ref) -> Ref;

    // CFPreferences
    pub fn CFPreferencesCopyAppValue(key: Ref, app_id: Ref) -> Ref;
    pub fn CFPreferencesSetAppValue(key: Ref, val: Ref, app_id: Ref);
    pub fn CFPreferencesAppSynchronize(app_id: Ref) -> Boolean;
    pub fn CFPreferencesCopyKeyList(app_id: Ref, user: Ref, host: Ref) -> Ref;
    pub static kCFPreferencesCurrentApplication: Ref;
    pub static kCFPreferencesCurrentUser: Ref;
    pub static kCFPreferencesAnyHost: Ref;

    // CFRunLoop
    pub fn CFRunLoopGetCurrent() -> Ref;
    pub fn CFRunLoopGetMain() -> Ref;
    pub fn CFRunLoopCopyCurrentMode(rl: Ref) -> Ref;
    pub fn CFRunLoopRunInMode(mode: Ref, seconds: f64, return_after_source: Boolean) -> i32;
    pub fn CFRunLoopAddTimer(rl: Ref, timer: Ref, mode: Ref);
    pub fn CFRunLoopTimerCreate(
        alloc: Ref,
        fire_date: f64,
        interval: f64,
        flags: usize,
        order: CFIndex,
        callout: extern "C" fn(Ref, *mut c_void),
        ctx: *const CFRunLoopTimerContext,
    ) -> Ref;
    pub fn CFRunLoopTimerInvalidate(timer: Ref);
    pub fn CFRunLoopTimerIsValid(timer: Ref) -> Boolean;
}

pub fn stderr(bytes: &[u8]) {
    // SAFETY: valid buffer write to fd 2.
    unsafe { write(2, bytes.as_ptr().cast(), bytes.len()) };
}

pub fn current_errno() -> i32 {
    // SAFETY: `__error` returns the thread's errno pointer.
    unsafe { *__error() }
}

/// Raw BSD call with up to four arguments (for syscalls not directly exported
/// by libSystem v0 such as `getdirentries64`).
pub fn bsd4(n: u64, a: u64, b: u64, c: u64, d: u64) -> Result<(u64, u64), i32> {
    let rax: u64;
    let rdx: u64;
    let cf: u8;
    // SAFETY: Darwin x86-64 syscall convention.
    unsafe {
        core::arch::asm!(
            "syscall",
            "setc {cf}",
            cf = out(reg_byte) cf,
            inlateout("rax") 0x0200_0000u64 | n => rax,
            in("rdi") a,
            in("rsi") b,
            inlateout("rdx") c => rdx,
            in("r10") d,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        );
    }
    if cf != 0 { Err(rax as i32) } else { Ok((rax, rdx)) }
}

pub fn c_bytes(s: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(s.len() + 1);
    v.extend_from_slice(s.as_bytes());
    v.push(0);
    v
}

pub fn cwd() -> String {
    // SAFETY: valid C path `"."`.
    let fd = unsafe { open(c".".as_ptr(), O_RDONLY | O_DIRECTORY) };
    if fd < 0 {
        return String::from("/");
    }
    let mut buf = [0u8; 1024];
    // SAFETY: valid 1024-byte buffer for `F_GETPATH`.
    let r = unsafe { fcntl(fd, F_GETPATH, buf.as_mut_ptr()) };
    // SAFETY: our descriptor.
    unsafe { close(fd) };
    if r < 0 {
        return String::from("/");
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(0);
    let s = String::from_utf8_lossy(&buf[..len]).into_owned();
    if s.is_empty() { String::from("/") } else { s }
}
