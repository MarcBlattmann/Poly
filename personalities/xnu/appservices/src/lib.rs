//! Poly's own `ApplicationServices.framework`: a thin Mach-O dylib shim over
//! [`poly_appservices`], linked against Poly's `libSystem.B.dylib` and
//! `CoreFoundation.framework`.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals, clippy::not_unsafe_ptr_arg_deref)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ffi::{c_char, c_void};
use core::sync::atomic::{AtomicU64, Ordering};
use poly_appservices::{
    AxElementState, AxObserverState, AxTrustState, AxValueData, ColorSyncProfile, K_AX_ERROR_ACTION_UNSUPPORTED,
    K_AX_ERROR_ATTRIBUTE_UNSUPPORTED, K_AX_ERROR_CANNOT_COMPLETE, K_AX_ERROR_ILLEGAL_ARGUMENT,
    K_AX_ERROR_INVALID_UI_ELEMENT, K_AX_ERROR_PARAMETERIZED_ATTRIBUTE_UNSUPPORTED, K_AX_ERROR_SUCCESS,
    K_LS_APPLICATION_NOT_FOUND_ERR, K_PM_INVALID_PAGE_FORMAT, K_PM_INVALID_PAPER, K_PM_INVALID_PARAMETER,
    K_PM_INVALID_PRINT_SESSION, K_PM_INVALID_PRINT_SETTINGS, K_PM_INVALID_PRINTER, K_PM_NO_ERROR, NO_ERR,
    PMPaperMargins, PMRect, PMResolution, PageFormat, Paper, PrintSessionState, PrintSettings, Printer,
    ProcessSerialNumber, ProcessState, ProfileKind,
};

type Ref = *const c_void;
type Boolean = u8;
type CFIndex = isize;
type CFTypeID = usize;
type OSStatus = i32;
type AXError = i32;

const CF_STRING_UTF8: u32 = 0x0800_0100;

// Distinct stable CFTypeIDs for ApplicationServices objects.
const TYPE_AX_UI_ELEMENT: usize = 350;
const TYPE_AX_OBSERVER: usize = 351;
const TYPE_AX_TEXT_MARKER: usize = 352;
const TYPE_AX_TEXT_MARKER_RANGE: usize = 353;
const TYPE_AX_VALUE: usize = 354;
const TYPE_COLOR_SYNC_PROFILE: usize = 355;
const TYPE_PM_PAGE_FORMAT: usize = 356;
const TYPE_PM_PAPER: usize = 357;
const TYPE_PM_PRINT_SETTINGS: usize = 358;
const TYPE_PM_PRINTER: usize = 359;
const TYPE_PM_PRINT_SESSION: usize = 360;

#[repr(C)]
pub struct Class {
    objc: [usize; 10],
    type_id: usize,
}
// SAFETY: static class records are immutable.
unsafe impl Sync for Class {}

#[repr(C)]
pub struct ConstStr {
    isa: *const Class,
    flags: u32,
    pad: u32,
    ptr: *const u8,
    len: isize,
}
// SAFETY: static constant strings are immutable.
unsafe impl Sync for ConstStr {}

#[repr(C)]
pub struct Shared<T>(*const T);
// SAFETY: points to immutable static data.
unsafe impl<T> Sync for Shared<T> {}

#[repr(C)]
struct Header {
    isa: *const Class,
    info: u64,
    rc: AtomicU64,
    alloc: Ref,
}

impl Header {
    const fn new(class: &'static Class, type_id: usize) -> Self {
        Self { isa: class, info: type_id as u64, rc: AtomicU64::new(1), alloc: core::ptr::null() }
    }
}

static AX_ELEM_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_AX_UI_ELEMENT };
static AX_OBS_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_AX_OBSERVER };
static AX_TM_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_AX_TEXT_MARKER };
static AX_TMR_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_AX_TEXT_MARKER_RANGE };
static AX_VAL_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_AX_VALUE };
static CS_PROF_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_COLOR_SYNC_PROFILE };
static PM_PF_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_PM_PAGE_FORMAT };
static PM_PAPER_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_PM_PAPER };
static PM_PS_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_PM_PRINT_SETTINGS };
static PM_PRN_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_PM_PRINTER };
static PM_SESS_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_PM_PRINT_SESSION };

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn posix_memalign(out: *mut *mut c_void, align: usize, n: usize) -> i32;
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn getpid() -> i32;

    static __CFConstantStringClassReference: Class;
    static kCFTypeArrayCallBacks: c_void;
    static kCFBooleanFalse: Ref;
    static kCFBooleanTrue: Ref;

    fn CFRetain(cf: Ref) -> Ref;
    fn CFRelease(cf: Ref);
    fn CFGetTypeID(cf: Ref) -> CFTypeID;
    fn CFBooleanGetTypeID() -> CFTypeID;
    fn CFBooleanGetValue(b: Ref) -> Boolean;
    fn CFStringGetTypeID() -> CFTypeID;
    fn CFStringGetLength(s: Ref) -> CFIndex;
    fn CFStringGetMaximumSizeForEncoding(len: CFIndex, enc: u32) -> CFIndex;
    fn CFStringGetCString(s: Ref, buf: *mut c_char, size: CFIndex, enc: u32) -> Boolean;
    fn CFStringCreateWithBytes(alloc: Ref, bytes: *const u8, len: CFIndex, enc: u32, ext: Boolean) -> Ref;
    fn CFDataCreate(alloc: Ref, bytes: *const u8, len: CFIndex) -> Ref;
    fn CFDataGetBytePtr(data: Ref) -> *const u8;
    fn CFDataGetLength(data: Ref) -> CFIndex;
    fn CFArrayCreate(alloc: Ref, values: *const Ref, num_values: CFIndex, cb: *const c_void) -> Ref;
}

struct Malloc;

// SAFETY: delegates to libSystem allocator.
unsafe impl GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: plain C call.
            unsafe { malloc(layout.size().max(1)) as *mut u8 }
        } else {
            let mut p = core::ptr::null_mut();
            // SAFETY: valid out pointer.
            let r = unsafe { posix_memalign(&mut p, layout.align(), layout.size().max(1)) };
            if r == 0 { p as *mut u8 } else { core::ptr::null_mut() }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        // SAFETY: `ptr` came from malloc/posix_memalign.
        unsafe { free(ptr as *mut c_void) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: `ptr` came from malloc.
            unsafe { realloc(ptr as *mut c_void, new_size.max(1)) as *mut u8 }
        } else {
            // SAFETY: allocate, copy, free.
            unsafe {
                let new = self.alloc(Layout::from_size_align_unchecked(new_size, layout.align()));
                if !new.is_null() {
                    core::ptr::copy_nonoverlapping(ptr, new, layout.size().min(new_size));
                    self.dealloc(ptr, layout);
                }
                new
            }
        }
    }
}

#[global_allocator]
static HEAP: Malloc = Malloc;

fn crash(msg: &str) -> ! {
    // SAFETY: valid stderr buffers.
    unsafe {
        write(2, b"ApplicationServices: ".as_ptr() as *const c_void, 21);
        write(2, msg.as_ptr() as *const c_void, msg.len());
        write(2, b"\n".as_ptr() as *const c_void, 1);
        core::arch::asm!("ud2", options(noreturn));
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    crash("internal error")
}

#[unsafe(no_mangle)]
extern "C" fn __atomic_load_16(_p: *const u8, _order: i32) -> u128 {
    crash("16-byte atomics are not supported")
}

struct Global<T>(UnsafeCell<T>);
// SAFETY: single-threaded v0 runtime.
unsafe impl<T> Sync for Global<T> {}
impl<T> Global<T> {
    const fn new(v: T) -> Self {
        Self(UnsafeCell::new(v))
    }
    #[allow(clippy::mut_from_ref)]
    unsafe fn get(&self) -> &mut T {
        // SAFETY: single-threaded v0 runtime.
        unsafe { &mut *self.0.get() }
    }
}

static PROC_STATE: Global<ProcessState> = Global::new(ProcessState::new(0));
static AX_TRUST: Global<AxTrustState> = Global::new(AxTrustState::new(false));

fn proc_state() -> &'static mut ProcessState {
    // SAFETY: single-threaded v0 runtime.
    let s = unsafe { PROC_STATE.get() };
    if s.pid == 0 {
        // SAFETY: plain POSIX syscall.
        s.pid = unsafe { getpid() };
    }
    s
}

fn cf_str_to_rust(cf: Ref) -> Option<String> {
    if cf.is_null() {
        return None;
    }
    // SAFETY: verifies CFString type ID before calling CFString APIs.
    unsafe {
        if CFGetTypeID(cf) != CFStringGetTypeID() {
            return None;
        }
        let len = CFStringGetLength(cf);
        let cap = CFStringGetMaximumSizeForEncoding(len, CF_STRING_UTF8).max(0) as usize + 1;
        let mut buf = alloc::vec![0u8; cap];
        if CFStringGetCString(cf, buf.as_mut_ptr() as *mut c_char, cap as CFIndex, CF_STRING_UTF8) == 0 {
            return None;
        }
        let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Some(String::from_utf8_lossy(&buf[..nul]).into_owned())
    }
}

fn rust_to_cf_str(s: &str) -> Ref {
    // SAFETY: valid UTF-8 slice.
    unsafe { CFStringCreateWithBytes(core::ptr::null(), s.as_ptr(), s.len() as CFIndex, CF_STRING_UTF8, 0) }
}

fn empty_cf_array() -> Ref {
    let dummy: [Ref; 1] = [core::ptr::null()];
    // SAFETY: passes non-null pointer with length 0 to satisfy CFArrayCreate.
    unsafe { CFArrayCreate(core::ptr::null(), dummy.as_ptr(), 0, &raw const kCFTypeArrayCallBacks) }
}

unsafe fn release_as<T>(cf: Ref) {
    if cf.is_null() {
        return;
    }
    // SAFETY: caller guarantees `cf` was boxed as `T` with `Header` first.
    let h = unsafe { &*(cf as *const Header) };
    if h.rc.fetch_sub(1, Ordering::AcqRel) == 1 {
        // SAFETY: last reference dropped.
        unsafe { drop(Box::from_raw(cf as *mut T)) };
    }
}

// ---------------------------------------------------------------------------
// ColorSync constants & profile APIs
// ---------------------------------------------------------------------------

macro_rules! key_const {
    ($static_name:ident, $export_name:ident, $text:literal) => {
        static $static_name: ConstStr = ConstStr {
            isa: &raw const __CFConstantStringClassReference,
            flags: 0x07C8,
            pad: 0,
            ptr: concat!($text, "\0").as_ptr(),
            len: $text.len() as isize,
        };
        #[unsafe(no_mangle)]
        pub static $export_name: Shared<ConstStr> = Shared(&$static_name);
    };
}

key_const!(K_CS_SRGB, kColorSyncSRGBProfile, "kColorSyncSRGBProfile");
key_const!(K_CS_P3, kColorSyncDisplayP3Profile, "kColorSyncDisplayP3Profile");
key_const!(K_CS_GENERIC_RGB, kColorSyncGenericRGBProfile, "kColorSyncGenericRGBProfile");

#[repr(C)]
struct ColorSyncProfileObj {
    header: Header,
    profile: ColorSyncProfile,
}

#[unsafe(no_mangle)]
pub extern "C" fn ColorSyncProfileGetTypeID() -> CFTypeID {
    TYPE_COLOR_SYNC_PROFILE
}

#[unsafe(no_mangle)]
pub extern "C" fn ColorSyncProfileCreateWithName(name: Ref) -> Ref {
    let Some(s) = cf_str_to_rust(name) else {
        return core::ptr::null();
    };
    let Some(profile) = ColorSyncProfile::from_name(&s) else {
        return core::ptr::null();
    };
    Box::into_raw(Box::new(ColorSyncProfileObj {
        header: Header::new(&CS_PROF_CLASS, TYPE_COLOR_SYNC_PROFILE),
        profile,
    })) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn ColorSyncProfileCreateWithDisplayID(_display_id: u32) -> Ref {
    Box::into_raw(Box::new(ColorSyncProfileObj {
        header: Header::new(&CS_PROF_CLASS, TYPE_COLOR_SYNC_PROFILE),
        profile: ColorSyncProfile::from_kind(ProfileKind::SRgb),
    })) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn ColorSyncProfileCopyData(profile: Ref, _error: *mut Ref) -> Ref {
    if profile.is_null() {
        return core::ptr::null();
    }
    // SAFETY: checks profile type ID before reading bytes.
    unsafe {
        if CFGetTypeID(profile) != TYPE_COLOR_SYNC_PROFILE {
            return core::ptr::null();
        }
        let p = &(*(profile as *const ColorSyncProfileObj)).profile;
        CFDataCreate(core::ptr::null(), p.icc.as_ptr(), p.icc.len() as CFIndex)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ColorSyncProfileCopyDescriptionString(profile: Ref) -> Ref {
    if profile.is_null() {
        return core::ptr::null();
    }
    // SAFETY: checks profile type ID before reading description.
    unsafe {
        if CFGetTypeID(profile) != TYPE_COLOR_SYNC_PROFILE {
            return core::ptr::null();
        }
        let p = &(*(profile as *const ColorSyncProfileObj)).profile;
        rust_to_cf_str(p.description())
    }
}

// ---------------------------------------------------------------------------
// Process Manager (<HIServices/Processes.h>)
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn GetCurrentProcess(psn: *mut ProcessSerialNumber) -> OSStatus {
    if psn.is_null() {
        return -50;
    }
    let state = proc_state();
    // SAFETY: validated non-null out pointer.
    unsafe { *psn = state.psn };
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn GetProcessInformation(psn: *const ProcessSerialNumber, info: *mut u8) -> OSStatus {
    if psn.is_null() || info.is_null() {
        return -50;
    }
    // SAFETY: caller provides a valid ProcessSerialNumber.
    let target = unsafe { *psn };
    let state = proc_state();
    if !state.resolves_to_self(target) {
        return -600;
    }
    // SAFETY: reads `processInfoLength` at offset 0 and writes only within it.
    unsafe {
        let len = (info as *const u32).read_unaligned() as usize;
        if len >= 20 {
            let psn_bytes = state.psn.high_long_of_psn.to_le_bytes();
            let low_bytes = state.psn.low_long_of_psn.to_le_bytes();
            // `ProcessInfoRec` (mac68k aligned): processNumber at offset 12.
            core::ptr::copy_nonoverlapping(psn_bytes.as_ptr(), info.add(12), 4);
            core::ptr::copy_nonoverlapping(low_bytes.as_ptr(), info.add(16), 4);
        }
        if len >= 24 {
            core::ptr::copy_nonoverlapping(b"APPL".as_ptr(), info.add(20), 4);
        }
    }
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn TransformProcessType(psn: *const ProcessSerialNumber, transform_state: u32) -> OSStatus {
    if psn.is_null() {
        return -50;
    }
    // SAFETY: caller provides valid ProcessSerialNumber.
    let target = unsafe { *psn };
    proc_state().transform(target, transform_state)
}

#[unsafe(no_mangle)]
pub extern "C" fn SetApplicationIsDaemon(is_daemon: Boolean) -> OSStatus {
    proc_state().set_daemon(is_daemon != 0)
}

#[unsafe(no_mangle)]
pub extern "C" fn SetFrontProcess(psn: *const ProcessSerialNumber) -> OSStatus {
    if psn.is_null() {
        return -50;
    }
    // SAFETY: caller provides valid ProcessSerialNumber.
    proc_state().set_front(unsafe { *psn })
}

#[unsafe(no_mangle)]
pub extern "C" fn SetFrontProcessWithOptions(psn: *const ProcessSerialNumber, _options: u32) -> OSStatus {
    SetFrontProcess(psn)
}

#[unsafe(no_mangle)]
pub extern "C" fn GetProcessPID(psn: *const ProcessSerialNumber, pid: *mut i32) -> OSStatus {
    if psn.is_null() || pid.is_null() {
        return -50;
    }
    // SAFETY: caller provides valid ProcessSerialNumber.
    let target = unsafe { *psn };
    let state = proc_state();
    if !state.resolves_to_self(target) {
        return -600;
    }
    // SAFETY: validated non-null out pointer.
    unsafe { *pid = state.pid };
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn SameProcess(
    psn1: *const ProcessSerialNumber,
    psn2: *const ProcessSerialNumber,
    result: *mut Boolean,
) -> OSStatus {
    if psn1.is_null() || psn2.is_null() || result.is_null() {
        return -50;
    }
    // SAFETY: validated non-null pointers.
    unsafe {
        *result = proc_state().same_process(*psn1, *psn2) as Boolean;
    }
    NO_ERR
}

// ---------------------------------------------------------------------------
// LaunchServices helpers
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn LSOpenCFURLRef(_url: Ref, _out_launched_url: *mut Ref) -> OSStatus {
    K_LS_APPLICATION_NOT_FOUND_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn LSGetApplicationForURL(
    _url: Ref,
    _role_mask: u32,
    _out_app_ref: *mut c_void,
    out_app_url: *mut Ref,
) -> OSStatus {
    if !out_app_url.is_null() {
        // SAFETY: validated non-null out pointer.
        unsafe { *out_app_url = core::ptr::null() };
    }
    K_LS_APPLICATION_NOT_FOUND_ERR
}

// ---------------------------------------------------------------------------
// Accessibility (HIServices)
// ---------------------------------------------------------------------------

#[repr(C)]
struct AxUIElementObj {
    header: Header,
    state: AxElementState,
}

#[repr(C)]
struct AxObserverObj {
    header: Header,
    state: AxObserverState,
}

fn as_ax_element(el: Ref) -> Option<&'static mut AxUIElementObj> {
    if el.is_null() {
        return None;
    }
    // SAFETY: validates CFTypeID before dereferencing.
    unsafe { (CFGetTypeID(el) == TYPE_AX_UI_ELEMENT).then(|| &mut *(el as *mut AxUIElementObj)) }
}

fn as_ax_observer(obs: Ref) -> Option<&'static mut AxObserverObj> {
    if obs.is_null() {
        return None;
    }
    // SAFETY: validates CFTypeID before dereferencing.
    unsafe { (CFGetTypeID(obs) == TYPE_AX_OBSERVER).then(|| &mut *(obs as *mut AxObserverObj)) }
}

#[repr(C)]
struct AxTextMarkerObj {
    header: Header,
    bytes: Vec<u8>,
}

#[repr(C)]
struct AxTextMarkerRangeObj {
    header: Header,
    start: Ref,
    end: Ref,
}

impl Drop for AxTextMarkerRangeObj {
    fn drop(&mut self) {
        if !self.start.is_null() {
            // SAFETY: retained on creation.
            unsafe { CFRelease(self.start) };
        }
        if !self.end.is_null() {
            // SAFETY: retained on creation.
            unsafe { CFRelease(self.end) };
        }
    }
}

#[repr(C)]
struct AxValueObj {
    header: Header,
    data: AxValueData,
}

#[unsafe(no_mangle)]
pub extern "C" fn AXIsProcessTrusted() -> Boolean {
    // SAFETY: single-threaded v0 runtime.
    unsafe { AX_TRUST.get() }.is_trusted() as Boolean
}

#[unsafe(no_mangle)]
pub extern "C" fn AXIsProcessTrustedWithOptions(_options: Ref) -> Boolean {
    AXIsProcessTrusted()
}

#[unsafe(no_mangle)]
pub extern "C" fn AXUIElementGetTypeID() -> CFTypeID {
    TYPE_AX_UI_ELEMENT
}

#[unsafe(no_mangle)]
pub extern "C" fn AXUIElementCreateApplication(pid: i32) -> Ref {
    Box::into_raw(Box::new(AxUIElementObj {
        header: Header::new(&AX_ELEM_CLASS, TYPE_AX_UI_ELEMENT),
        state: AxElementState::application(pid),
    })) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn AXUIElementCreateSystemWide() -> Ref {
    Box::into_raw(Box::new(AxUIElementObj {
        header: Header::new(&AX_ELEM_CLASS, TYPE_AX_UI_ELEMENT),
        state: AxElementState::system_wide(),
    })) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn AXUIElementGetPid(element: Ref, pid: *mut i32) -> AXError {
    if pid.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    let Some(el) = as_ax_element(element) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *pid = el.state.pid };
    K_AX_ERROR_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn AXUIElementSetMessagingTimeout(element: Ref, timeout_in_seconds: f32) -> AXError {
    let Some(el) = as_ax_element(element) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    el.state.set_messaging_timeout(timeout_in_seconds)
}

#[unsafe(no_mangle)]
pub extern "C" fn AXUIElementCopyActionNames(element: Ref, names: *mut Ref) -> AXError {
    if names.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    if as_ax_element(element).is_none() {
        // SAFETY: validated non-null out pointer.
        unsafe { *names = core::ptr::null() };
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    }
    // SAFETY: validated non-null out pointer.
    unsafe { *names = empty_cf_array() };
    K_AX_ERROR_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn AXUIElementCopyAttributeNames(element: Ref, names: *mut Ref) -> AXError {
    if names.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    let Some(el) = as_ax_element(element) else {
        // SAFETY: validated non-null out pointer.
        unsafe { *names = core::ptr::null() };
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    let attr_names = el.state.attribute_names();
    let mut vals: Vec<Ref> = Vec::with_capacity(attr_names.len());
    for name in attr_names {
        let s = rust_to_cf_str(name);
        if !s.is_null() {
            vals.push(s);
        }
    }
    // SAFETY: `vals.as_ptr()` is non-null with `vals.len()` valid CFStrings.
    let arr = unsafe {
        CFArrayCreate(core::ptr::null(), vals.as_ptr(), vals.len() as CFIndex, &raw const kCFTypeArrayCallBacks)
    };
    for s in vals {
        // SAFETY: array retained each CFString.
        unsafe { CFRelease(s) };
    }
    // SAFETY: validated non-null out pointer.
    unsafe { *names = arr };
    K_AX_ERROR_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn AXUIElementCopyAttributeValue(element: Ref, attribute: Ref, value: *mut Ref) -> AXError {
    if value.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    // SAFETY: initialize out pointer.
    unsafe { *value = core::ptr::null() };
    let Some(el) = as_ax_element(element) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    let Some(attr) = cf_str_to_rust(attribute) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    let out = match attr.as_str() {
        "AXRole" => rust_to_cf_str(el.state.role()),
        "AXRoleDescription" => rust_to_cf_str(el.state.role_description()),
        "AXTitle" => rust_to_cf_str(&el.state.title),
        "AXChildren" | "AXWindows" => empty_cf_array(),
        "AXFocused" => {
            // SAFETY: reads immortal CoreFoundation boolean constant.
            unsafe { kCFBooleanFalse }
        }
        "AXEnhancedUserInterface" => {
            // SAFETY: reads immortal CoreFoundation boolean constant.
            unsafe { if el.state.enhanced_ui { kCFBooleanTrue } else { kCFBooleanFalse } }
        }
        _ => return K_AX_ERROR_ATTRIBUTE_UNSUPPORTED,
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *value = out };
    K_AX_ERROR_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn AXUIElementGetAttributeValueCount(element: Ref, attribute: Ref, count: *mut CFIndex) -> AXError {
    if count.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    let Some(el) = as_ax_element(element) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    let Some(attr) = cf_str_to_rust(attribute) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    match el.state.attribute_value_count(&attr) {
        Ok(n) => {
            // SAFETY: validated non-null out pointer.
            unsafe { *count = n };
            K_AX_ERROR_SUCCESS
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AXUIElementIsAttributeSettable(element: Ref, attribute: Ref, settable: *mut Boolean) -> AXError {
    if settable.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    let Some(el) = as_ax_element(element) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    let Some(attr) = cf_str_to_rust(attribute) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    match el.state.is_attribute_settable(&attr) {
        Ok(yes) => {
            // SAFETY: validated non-null out pointer.
            unsafe { *settable = yes as Boolean };
            K_AX_ERROR_SUCCESS
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AXUIElementCopyParameterizedAttributeNames(_element: Ref, names: *mut Ref) -> AXError {
    if !names.is_null() {
        // SAFETY: validated non-null out pointer.
        unsafe { *names = empty_cf_array() };
    }
    K_AX_ERROR_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn AXUIElementCopyParameterizedAttributeValue(
    _element: Ref,
    _attribute: Ref,
    _parameter: Ref,
    result: *mut Ref,
) -> AXError {
    if !result.is_null() {
        // SAFETY: validated non-null out pointer.
        unsafe { *result = core::ptr::null() };
    }
    K_AX_ERROR_PARAMETERIZED_ATTRIBUTE_UNSUPPORTED
}

#[unsafe(no_mangle)]
pub extern "C" fn AXUIElementPerformAction(_element: Ref, _action: Ref) -> AXError {
    K_AX_ERROR_ACTION_UNSUPPORTED
}

#[unsafe(no_mangle)]
pub extern "C" fn AXUIElementSetAttributeValue(element: Ref, attribute: Ref, value: Ref) -> AXError {
    let Some(el) = as_ax_element(element) else {
        return K_AX_ERROR_INVALID_UI_ELEMENT;
    };
    let Some(attr) = cf_str_to_rust(attribute) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    match attr.as_str() {
        "AXTitle" => {
            el.state.title = cf_str_to_rust(value).unwrap_or_default();
            K_AX_ERROR_SUCCESS
        }
        "AXEnhancedUserInterface" => {
            if !value.is_null()
                // SAFETY: checks CFBoolean type ID before reading.
                && unsafe { CFGetTypeID(value) == CFBooleanGetTypeID() }
            {
                // SAFETY: verified CFBoolean.
                el.state.enhanced_ui = unsafe { CFBooleanGetValue(value) != 0 };
                K_AX_ERROR_SUCCESS
            } else {
                K_AX_ERROR_ILLEGAL_ARGUMENT
            }
        }
        _ => K_AX_ERROR_ATTRIBUTE_UNSUPPORTED,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AXObserverGetTypeID() -> CFTypeID {
    TYPE_AX_OBSERVER
}

#[unsafe(no_mangle)]
pub extern "C" fn AXObserverCreate(application: i32, callback: Ref, out_observer: *mut Ref) -> AXError {
    AXObserverCreateWithInfoCallback(application, callback, out_observer)
}

#[unsafe(no_mangle)]
pub extern "C" fn AXObserverCreateWithInfoCallback(
    application: i32,
    _callback: Ref,
    out_observer: *mut Ref,
) -> AXError {
    if out_observer.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    let obj = Box::into_raw(Box::new(AxObserverObj {
        header: Header::new(&AX_OBS_CLASS, TYPE_AX_OBSERVER),
        state: AxObserverState::new(application),
    })) as Ref;
    // SAFETY: validated non-null out pointer.
    unsafe { *out_observer = obj };
    K_AX_ERROR_SUCCESS
}

#[unsafe(no_mangle)]
pub extern "C" fn AXObserverAddNotification(
    observer: Ref,
    element: Ref,
    notification: Ref,
    _refcon: *mut c_void,
) -> AXError {
    let Some(obs) = as_ax_observer(observer) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    let Some(notif) = cf_str_to_rust(notification) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    obs.state.add_notification(element as usize, &notif)
}

#[unsafe(no_mangle)]
pub extern "C" fn AXObserverRemoveNotification(observer: Ref, element: Ref, notification: Ref) -> AXError {
    let Some(obs) = as_ax_observer(observer) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    let Some(notif) = cf_str_to_rust(notification) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    obs.state.remove_notification(element as usize, &notif)
}

#[unsafe(no_mangle)]
pub extern "C" fn AXObserverGetRunLoopSource(_observer: Ref) -> Ref {
    core::ptr::null()
}

#[unsafe(no_mangle)]
pub extern "C" fn AXTextMarkerGetTypeID() -> CFTypeID {
    TYPE_AX_TEXT_MARKER
}

#[unsafe(no_mangle)]
pub extern "C" fn AXTextMarkerCreate(_allocator: Ref, bytes: *const u8, length: CFIndex) -> Ref {
    if length < 0 || (bytes.is_null() && length > 0) {
        return core::ptr::null();
    }
    let data = if length == 0 {
        Vec::new()
    } else {
        // SAFETY: caller provides `length` readable bytes.
        unsafe { core::slice::from_raw_parts(bytes, length as usize).to_vec() }
    };
    Box::into_raw(Box::new(AxTextMarkerObj { header: Header::new(&AX_TM_CLASS, TYPE_AX_TEXT_MARKER), bytes: data }))
        as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn AXTextMarkerGetLength(marker: Ref) -> CFIndex {
    if marker.is_null() {
        return 0;
    }
    // SAFETY: checks marker type ID.
    unsafe {
        if CFGetTypeID(marker) != TYPE_AX_TEXT_MARKER {
            0
        } else {
            (*(marker as *const AxTextMarkerObj)).bytes.len() as CFIndex
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AXTextMarkerGetBytePtr(marker: Ref) -> *const u8 {
    if marker.is_null() {
        return core::ptr::null();
    }
    // SAFETY: checks marker type ID.
    unsafe {
        if CFGetTypeID(marker) != TYPE_AX_TEXT_MARKER {
            core::ptr::null()
        } else {
            (*(marker as *const AxTextMarkerObj)).bytes.as_ptr()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AXTextMarkerRangeGetTypeID() -> CFTypeID {
    TYPE_AX_TEXT_MARKER_RANGE
}

#[unsafe(no_mangle)]
pub extern "C" fn AXTextMarkerRangeCreate(_allocator: Ref, start_marker: Ref, end_marker: Ref) -> Ref {
    if start_marker.is_null() || end_marker.is_null() {
        return core::ptr::null();
    }
    // SAFETY: retains both marker references for the range's lifetime.
    unsafe {
        CFRetain(start_marker);
        CFRetain(end_marker);
    }
    Box::into_raw(Box::new(AxTextMarkerRangeObj {
        header: Header::new(&AX_TMR_CLASS, TYPE_AX_TEXT_MARKER_RANGE),
        start: start_marker,
        end: end_marker,
    })) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn AXTextMarkerRangeCopyStartMarker(range: Ref) -> Ref {
    if range.is_null() {
        return core::ptr::null();
    }
    // SAFETY: checks range type ID and returns retained marker.
    unsafe {
        if CFGetTypeID(range) != TYPE_AX_TEXT_MARKER_RANGE {
            return core::ptr::null();
        }
        CFRetain((*(range as *const AxTextMarkerRangeObj)).start)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AXTextMarkerRangeCopyEndMarker(range: Ref) -> Ref {
    if range.is_null() {
        return core::ptr::null();
    }
    // SAFETY: checks range type ID and returns retained marker.
    unsafe {
        if CFGetTypeID(range) != TYPE_AX_TEXT_MARKER_RANGE {
            return core::ptr::null();
        }
        CFRetain((*(range as *const AxTextMarkerRangeObj)).end)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn AXValueGetTypeID() -> CFTypeID {
    TYPE_AX_VALUE
}

#[unsafe(no_mangle)]
pub extern "C" fn AXValueCreate(the_type: u32, value_ptr: *const c_void) -> Ref {
    if value_ptr.is_null() {
        return core::ptr::null();
    }
    let Some(size) = AxValueData::expected_size(the_type) else {
        return core::ptr::null();
    };
    // SAFETY: caller provides `size` readable bytes matching `the_type`.
    let raw = unsafe { core::slice::from_raw_parts(value_ptr as *const u8, size) };
    let Some(data) = AxValueData::create(the_type, raw) else {
        return core::ptr::null();
    };
    Box::into_raw(Box::new(AxValueObj { header: Header::new(&AX_VAL_CLASS, TYPE_AX_VALUE), data })) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn AXValueGetType(value: Ref) -> u32 {
    if value.is_null() {
        return 0;
    }
    // SAFETY: checks AXValue type ID.
    unsafe { if CFGetTypeID(value) != TYPE_AX_VALUE { 0 } else { (*(value as *const AxValueObj)).data.value_type } }
}

#[unsafe(no_mangle)]
pub extern "C" fn AXValueGetValue(value: Ref, the_type: u32, value_ptr: *mut c_void) -> Boolean {
    if value.is_null() || value_ptr.is_null() {
        return 0;
    }
    // SAFETY: checks AXValue type ID and copies into caller buffer.
    unsafe {
        if CFGetTypeID(value) != TYPE_AX_VALUE {
            return 0;
        }
        let val = &(*(value as *const AxValueObj)).data;
        let out = core::slice::from_raw_parts_mut(value_ptr as *mut u8, val.bytes.len());
        val.copy_into(the_type, out) as Boolean
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn UAZoomEnabled() -> Boolean {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn UAZoomChangeFocus(
    _in_rect: *const c_void,
    _in_highlight_rect: *const c_void,
    _in_type: u32,
) -> OSStatus {
    K_AX_ERROR_CANNOT_COMPLETE
}

// ---------------------------------------------------------------------------
// PrintCore (<PrintCore/PMCore.h>)
// ---------------------------------------------------------------------------

#[repr(C)]
struct PaperObj {
    header: Header,
    paper: Paper,
}

#[repr(C)]
struct PageFormatObj {
    header: Header,
    format: PageFormat,
}

#[repr(C)]
struct PrintSettingsObj {
    header: Header,
    settings: PrintSettings,
}

#[repr(C)]
struct PrinterObj {
    header: Header,
    printer: Printer,
}

#[repr(C)]
struct PrintSessionObj {
    header: Header,
    state: PrintSessionState,
    printer: Ref,
}

impl Drop for PrintSessionObj {
    fn drop(&mut self) {
        if !self.printer.is_null() {
            // SAFETY: retained printer reference.
            unsafe { release_as::<PrinterObj>(self.printer) };
        }
    }
}

fn as_paper(r: Ref) -> Option<&'static PaperObj> {
    if r.is_null() {
        return None;
    }
    // SAFETY: checks paper type ID.
    unsafe { (CFGetTypeID(r) == TYPE_PM_PAPER).then(|| &*(r as *const PaperObj)) }
}

fn as_page_format(r: Ref) -> Option<&'static mut PageFormatObj> {
    if r.is_null() {
        return None;
    }
    // SAFETY: checks page format type ID.
    unsafe { (CFGetTypeID(r) == TYPE_PM_PAGE_FORMAT).then(|| &mut *(r as *mut PageFormatObj)) }
}

fn as_print_settings(r: Ref) -> Option<&'static mut PrintSettingsObj> {
    if r.is_null() {
        return None;
    }
    // SAFETY: checks print settings type ID.
    unsafe { (CFGetTypeID(r) == TYPE_PM_PRINT_SETTINGS).then(|| &mut *(r as *mut PrintSettingsObj)) }
}

fn as_printer(r: Ref) -> Option<&'static mut PrinterObj> {
    if r.is_null() {
        return None;
    }
    // SAFETY: checks printer type ID.
    unsafe { (CFGetTypeID(r) == TYPE_PM_PRINTER).then(|| &mut *(r as *mut PrinterObj)) }
}

fn as_session(r: Ref) -> Option<&'static mut PrintSessionObj> {
    if r.is_null() {
        return None;
    }
    // SAFETY: checks print session type ID.
    unsafe { (CFGetTypeID(r) == TYPE_PM_PRINT_SESSION).then(|| &mut *(r as *mut PrintSessionObj)) }
}

#[unsafe(no_mangle)]
pub extern "C" fn PMRelease(object: Ref) -> OSStatus {
    if object.is_null() {
        return K_PM_NO_ERROR;
    }
    // SAFETY: dispatches drop according to CFTypeID.
    unsafe {
        match CFGetTypeID(object) {
            TYPE_PM_PAGE_FORMAT => release_as::<PageFormatObj>(object),
            TYPE_PM_PAPER => release_as::<PaperObj>(object),
            TYPE_PM_PRINT_SETTINGS => release_as::<PrintSettingsObj>(object),
            TYPE_PM_PRINTER => release_as::<PrinterObj>(object),
            TYPE_PM_PRINT_SESSION => release_as::<PrintSessionObj>(object),
            _ => CFRelease(object),
        }
    }
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPaperCreateCustom(
    _printer: Ref,
    _id: Ref,
    name: Ref,
    width: f64,
    height: f64,
    margins: *const PMPaperMargins,
    paper_p: *mut Ref,
) -> OSStatus {
    if paper_p.is_null() || margins.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let label = cf_str_to_rust(name).unwrap_or_else(|| String::from("custom"));
    // SAFETY: validated non-null margins pointer.
    let m = unsafe { *margins };
    let Some(paper) = Paper::custom(&label, width, height, m) else {
        return K_PM_INVALID_PARAMETER;
    };
    let obj = Box::into_raw(Box::new(PaperObj { header: Header::new(&PM_PAPER_CLASS, TYPE_PM_PAPER), paper })) as Ref;
    // SAFETY: validated non-null out pointer.
    unsafe { *paper_p = obj };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPaperGetWidth(paper: Ref, width: *mut f64) -> OSStatus {
    let (Some(p), false) = (as_paper(paper), width.is_null()) else {
        return K_PM_INVALID_PAPER;
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *width = p.paper.width };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPaperGetHeight(paper: Ref, height: *mut f64) -> OSStatus {
    let (Some(p), false) = (as_paper(paper), height.is_null()) else {
        return K_PM_INVALID_PAPER;
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *height = p.paper.height };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPaperGetMargins(paper: Ref, margins: *mut PMPaperMargins) -> OSStatus {
    let (Some(p), false) = (as_paper(paper), margins.is_null()) else {
        return K_PM_INVALID_PAPER;
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *margins = p.paper.margins };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPaperGetPPDPaperName(paper: Ref, name: *mut Ref) -> OSStatus {
    let (Some(p), false) = (as_paper(paper), name.is_null()) else {
        return K_PM_INVALID_PAPER;
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *name = rust_to_cf_str(&p.paper.name) };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMCreatePageFormatWithPMPaper(page_format: *mut Ref, paper: Ref) -> OSStatus {
    if page_format.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let Some(p) = as_paper(paper) else {
        return K_PM_INVALID_PAPER;
    };
    let obj = Box::into_raw(Box::new(PageFormatObj {
        header: Header::new(&PM_PF_CLASS, TYPE_PM_PAGE_FORMAT),
        format: PageFormat::new(p.paper.clone()),
    })) as Ref;
    // SAFETY: validated non-null out pointer.
    unsafe { *page_format = obj };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMCopyPageFormat(format_src: Ref, format_dest: Ref) -> OSStatus {
    let (Some(src), Some(dst)) = (as_page_format(format_src), as_page_format(format_dest)) else {
        return K_PM_INVALID_PAGE_FORMAT;
    };
    dst.format = src.format.clone();
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMGetAdjustedPageRect(page_format: Ref, page_rect: *mut PMRect) -> OSStatus {
    let (Some(pf), false) = (as_page_format(page_format), page_rect.is_null()) else {
        return K_PM_INVALID_PAGE_FORMAT;
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *page_rect = pf.format.page_rect() };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMGetAdjustedPaperRect(page_format: Ref, paper_rect: *mut PMRect) -> OSStatus {
    let (Some(pf), false) = (as_page_format(page_format), paper_rect.is_null()) else {
        return K_PM_INVALID_PAGE_FORMAT;
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *paper_rect = pf.format.paper_rect() };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMGetOrientation(page_format: Ref, orientation: *mut u16) -> OSStatus {
    let (Some(pf), false) = (as_page_format(page_format), orientation.is_null()) else {
        return K_PM_INVALID_PAGE_FORMAT;
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *orientation = pf.format.orientation };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSetOrientation(page_format: Ref, orientation: u16, _lock: Boolean) -> OSStatus {
    let Some(pf) = as_page_format(page_format) else {
        return K_PM_INVALID_PAGE_FORMAT;
    };
    pf.format.orientation = orientation;
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMGetPageFormatPaper(page_format: Ref, paper: *mut Ref) -> OSStatus {
    let (Some(pf), false) = (as_page_format(page_format), paper.is_null()) else {
        return K_PM_INVALID_PAGE_FORMAT;
    };
    let obj = Box::into_raw(Box::new(PaperObj {
        header: Header::new(&PM_PAPER_CLASS, TYPE_PM_PAPER),
        paper: pf.format.paper.clone(),
    })) as Ref;
    // SAFETY: validated non-null out pointer.
    unsafe { *paper = obj };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPageFormatCreateDataRepresentation(
    page_format: Ref,
    data_representation: *mut Ref,
    _format: i32,
) -> OSStatus {
    let (Some(pf), false) = (as_page_format(page_format), data_representation.is_null()) else {
        return K_PM_INVALID_PAGE_FORMAT;
    };
    let bytes = pf.format.encode();
    // SAFETY: creates CFData copy of encoded bytes.
    unsafe { *data_representation = CFDataCreate(core::ptr::null(), bytes.as_ptr(), bytes.len() as CFIndex) };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPageFormatCreateWithDataRepresentation(
    data_representation: Ref,
    page_format: *mut Ref,
) -> OSStatus {
    if data_representation.is_null() || page_format.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    // SAFETY: reads CFData slice.
    let slice = unsafe {
        let ptr = CFDataGetBytePtr(data_representation);
        let len = CFDataGetLength(data_representation).max(0) as usize;
        if ptr.is_null() { &[] } else { core::slice::from_raw_parts(ptr, len) }
    };
    let Some(format) = PageFormat::decode(slice) else {
        return K_PM_INVALID_PAGE_FORMAT;
    };
    let obj = Box::into_raw(Box::new(PageFormatObj { header: Header::new(&PM_PF_CLASS, TYPE_PM_PAGE_FORMAT), format }))
        as Ref;
    // SAFETY: validated non-null out pointer.
    unsafe { *page_format = obj };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMCopyPrintSettings(setting_src: Ref, setting_dest: Ref) -> OSStatus {
    let (Some(src), Some(dst)) = (as_print_settings(setting_src), as_print_settings(setting_dest)) else {
        return K_PM_INVALID_PRINT_SETTINGS;
    };
    dst.settings = src.settings.clone();
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPrintSettingsCreateDataRepresentation(
    print_settings: Ref,
    data_representation: *mut Ref,
    _format: i32,
) -> OSStatus {
    let (Some(ps), false) = (as_print_settings(print_settings), data_representation.is_null()) else {
        return K_PM_INVALID_PRINT_SETTINGS;
    };
    let bytes = ps.settings.encode();
    // SAFETY: creates CFData copy of encoded bytes.
    unsafe { *data_representation = CFDataCreate(core::ptr::null(), bytes.as_ptr(), bytes.len() as CFIndex) };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPrintSettingsCreateWithDataRepresentation(
    data_representation: Ref,
    print_settings: *mut Ref,
) -> OSStatus {
    if data_representation.is_null() || print_settings.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    // SAFETY: reads CFData slice.
    let slice = unsafe {
        let ptr = CFDataGetBytePtr(data_representation);
        let len = CFDataGetLength(data_representation).max(0) as usize;
        if ptr.is_null() { &[] } else { core::slice::from_raw_parts(ptr, len) }
    };
    let Some(settings) = PrintSettings::decode(slice) else {
        return K_PM_INVALID_PRINT_SETTINGS;
    };
    let obj = Box::into_raw(Box::new(PrintSettingsObj {
        header: Header::new(&PM_PS_CLASS, TYPE_PM_PRINT_SETTINGS),
        settings,
    })) as Ref;
    // SAFETY: validated non-null out pointer.
    unsafe { *print_settings = obj };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPrintSettingsSetJobName(print_settings: Ref, name: Ref) -> OSStatus {
    let Some(ps) = as_print_settings(print_settings) else {
        return K_PM_INVALID_PRINT_SETTINGS;
    };
    ps.settings.job_name = cf_str_to_rust(name).unwrap_or_default();
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPrintSettingsSetValue(print_settings: Ref, key: Ref, value: Ref, _locked: Boolean) -> OSStatus {
    let Some(ps) = as_print_settings(print_settings) else {
        return K_PM_INVALID_PRINT_SETTINGS;
    };
    if let Some(k) = cf_str_to_rust(key) {
        let v = cf_str_to_rust(value).unwrap_or_default();
        ps.settings.values.insert(k, v);
    }
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSetCollate(print_settings: Ref, collate: Boolean) -> OSStatus {
    let Some(ps) = as_print_settings(print_settings) else {
        return K_PM_INVALID_PRINT_SETTINGS;
    };
    ps.settings.collate = collate != 0;
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSetCopies(print_settings: Ref, copies: u32, _lock: Boolean) -> OSStatus {
    let Some(ps) = as_print_settings(print_settings) else {
        return K_PM_INVALID_PRINT_SETTINGS;
    };
    ps.settings.copies = copies;
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSetDuplex(print_settings: Ref, duplex_setting: u32) -> OSStatus {
    let Some(ps) = as_print_settings(print_settings) else {
        return K_PM_INVALID_PRINT_SETTINGS;
    };
    ps.settings.duplex = duplex_setting;
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSetFirstPage(print_settings: Ref, first: u32, _lock: Boolean) -> OSStatus {
    let Some(ps) = as_print_settings(print_settings) else {
        return K_PM_INVALID_PRINT_SETTINGS;
    };
    ps.settings.first_page = first;
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSetLastPage(print_settings: Ref, last: u32, _lock: Boolean) -> OSStatus {
    let Some(ps) = as_print_settings(print_settings) else {
        return K_PM_INVALID_PRINT_SETTINGS;
    };
    ps.settings.last_page = last;
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPrinterCreateFromPrinterID(printer_id: Ref) -> Ref {
    let id = cf_str_to_rust(printer_id).unwrap_or_else(|| String::from("poly-default"));
    Box::into_raw(Box::new(PrinterObj {
        header: Header::new(&PM_PRN_CLASS, TYPE_PM_PRINTER),
        printer: Printer::new(&id),
    })) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPrinterGetID(printer: Ref) -> Ref {
    as_printer(printer).map_or(core::ptr::null(), |p| rust_to_cf_str(&p.printer.id))
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPrinterGetPrinterResolutionCount(printer: Ref, count_p: *mut u32) -> OSStatus {
    let (Some(p), false) = (as_printer(printer), count_p.is_null()) else {
        return K_PM_INVALID_PRINTER;
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *count_p = p.printer.resolutions.len() as u32 };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPrinterGetIndexedPrinterResolution(
    printer: Ref,
    index: u32,
    resolution_p: *mut PMResolution,
) -> OSStatus {
    let (Some(p), false) = (as_printer(printer), resolution_p.is_null()) else {
        return K_PM_INVALID_PRINTER;
    };
    let idx = index.saturating_sub(1) as usize;
    let Some(&res) = p.printer.resolutions.get(idx) else {
        return K_PM_INVALID_PARAMETER;
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *resolution_p = res };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPrinterSetOutputResolution(
    printer: Ref,
    _print_settings: Ref,
    resolution_p: *const PMResolution,
) -> OSStatus {
    let (Some(p), false) = (as_printer(printer), resolution_p.is_null()) else {
        return K_PM_INVALID_PRINTER;
    };
    // SAFETY: validated non-null pointer.
    p.printer.output_resolution = unsafe { *resolution_p };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMPrinterGetPaperList(_printer: Ref, paper_list: *mut Ref) -> OSStatus {
    if paper_list.is_null() {
        return K_PM_INVALID_PARAMETER;
    }
    let letter = Box::into_raw(Box::new(PaperObj {
        header: Header::new(&PM_PAPER_CLASS, TYPE_PM_PAPER),
        paper: Paper::us_letter(),
    })) as Ref;
    let vals = [letter];
    // SAFETY: creates a CFArray holding the single default paper.
    let arr = unsafe { CFArrayCreate(core::ptr::null(), vals.as_ptr(), 1, &raw const kCFTypeArrayCallBacks) };
    // SAFETY: array retained the paper object.
    unsafe { release_as::<PaperObj>(letter) };
    // SAFETY: validated non-null out pointer.
    unsafe { *paper_list = arr };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSessionBeginCGDocumentNoDialog(
    print_session: Ref,
    _print_settings: Ref,
    _page_format: Ref,
) -> OSStatus {
    let Some(s) = as_session(print_session) else {
        return K_PM_INVALID_PRINT_SESSION;
    };
    s.state.in_document = true;
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSessionEndDocumentNoDialog(print_session: Ref) -> OSStatus {
    let Some(s) = as_session(print_session) else {
        return K_PM_INVALID_PRINT_SESSION;
    };
    s.state.in_document = false;
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSessionBeginPageNoDialog(
    print_session: Ref,
    _page_format: Ref,
    _page_frame: *const PMRect,
) -> OSStatus {
    let Some(s) = as_session(print_session) else {
        return K_PM_INVALID_PRINT_SESSION;
    };
    s.state.in_page = true;
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSessionEndPageNoDialog(print_session: Ref) -> OSStatus {
    let Some(s) = as_session(print_session) else {
        return K_PM_INVALID_PRINT_SESSION;
    };
    s.state.in_page = false;
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSessionGetCGGraphicsContext(_print_session: Ref, context: *mut Ref) -> OSStatus {
    if !context.is_null() {
        // SAFETY: validated non-null out pointer.
        unsafe { *context = core::ptr::null() };
    }
    K_PM_INVALID_PRINT_SESSION
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSessionGetCurrentPrinter(print_session: Ref, current_printer: *mut Ref) -> OSStatus {
    let (Some(s), false) = (as_session(print_session), current_printer.is_null()) else {
        return K_PM_INVALID_PRINT_SESSION;
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *current_printer = s.printer };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSessionSetCurrentPMPrinter(print_session: Ref, printer: Ref) -> OSStatus {
    let Some(s) = as_session(print_session) else {
        return K_PM_INVALID_PRINT_SESSION;
    };
    if !s.printer.is_null() {
        // SAFETY: releases previous retained printer.
        unsafe { release_as::<PrinterObj>(s.printer) };
    }
    if !printer.is_null() {
        // SAFETY: retains new printer.
        unsafe { (*(printer as *const Header)).rc.fetch_add(1, Ordering::Relaxed) };
    }
    s.printer = printer;
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSessionGetDestinationType(
    print_session: Ref,
    _print_settings: Ref,
    dest_type_p: *mut u16,
) -> OSStatus {
    let (Some(s), false) = (as_session(print_session), dest_type_p.is_null()) else {
        return K_PM_INVALID_PRINT_SESSION;
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *dest_type_p = s.state.destination_type };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSessionCopyDestinationFormat(
    print_session: Ref,
    _print_settings: Ref,
    dest_format_p: *mut Ref,
) -> OSStatus {
    let (Some(s), false) = (as_session(print_session), dest_format_p.is_null()) else {
        return K_PM_INVALID_PRINT_SESSION;
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *dest_format_p = rust_to_cf_str(&s.state.destination_format) };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSessionCopyDestinationLocation(
    print_session: Ref,
    _print_settings: Ref,
    dest_location_p: *mut Ref,
) -> OSStatus {
    let (Some(s), false) = (as_session(print_session), dest_location_p.is_null()) else {
        return K_PM_INVALID_PRINT_SESSION;
    };
    // SAFETY: validated non-null out pointer.
    unsafe { *dest_location_p = rust_to_cf_str(&s.state.destination_location) };
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSessionSetDestination(
    print_session: Ref,
    _print_settings: Ref,
    dest_type: u16,
    dest_format: Ref,
    dest_location: Ref,
) -> OSStatus {
    let Some(s) = as_session(print_session) else {
        return K_PM_INVALID_PRINT_SESSION;
    };
    s.state.destination_type = dest_type;
    if let Some(fmt) = cf_str_to_rust(dest_format) {
        s.state.destination_format = fmt;
    }
    if let Some(loc) = cf_str_to_rust(dest_location) {
        s.state.destination_location = loc;
    }
    let _ = &PM_SESS_CLASS;
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSessionValidatePageFormat(_print_session: Ref, page_format: Ref, result: *mut Boolean) -> OSStatus {
    if as_page_format(page_format).is_none() {
        return K_PM_INVALID_PAGE_FORMAT;
    }
    if !result.is_null() {
        // SAFETY: validated non-null out pointer.
        unsafe { *result = 0 };
    }
    K_PM_NO_ERROR
}

#[unsafe(no_mangle)]
pub extern "C" fn PMSessionValidatePrintSettings(
    _print_session: Ref,
    print_settings: Ref,
    result: *mut Boolean,
) -> OSStatus {
    if as_print_settings(print_settings).is_none() {
        return K_PM_INVALID_PRINT_SETTINGS;
    }
    if !result.is_null() {
        // SAFETY: validated non-null out pointer.
        unsafe { *result = 0 };
    }
    K_PM_NO_ERROR
}
