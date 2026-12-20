//! Poly's own `Carbon.framework`: a thin Mach-O dylib shim over
//! [`poly_carbon`], linked against Poly's `libSystem.B.dylib` and
//! `CoreFoundation.framework`.

#![no_std]
#![allow(non_snake_case, non_upper_case_globals, clippy::not_unsafe_ptr_arg_deref)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::string::String;
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ffi::{c_char, c_void};
use core::sync::atomic::AtomicU64;
use poly_carbon::{
    EVENT_LOOP_TIMED_OUT_ERR, EVENT_NOT_HANDLED_ERR, EVENT_PARAMETER_NOT_FOUND_ERR, HotKeyRegistry,
    K_KEYBOARD_TYPE_ANSI, K_TIS_INPUT_SOURCE_ID_US, K_TIS_PROPERTY_INPUT_SOURCE_ID,
    K_TIS_PROPERTY_UNICODE_KEY_LAYOUT_DATA, NO_ERR, PARAM_ERR, SecureEventInput, build_us_keyboard_layout,
    uc_key_translate,
};

type Ref = *const c_void;
type Boolean = u8;
type CFIndex = isize;
type CFTypeID = usize;
type OSStatus = i32;

const CF_STRING_UTF8: u32 = 0x0800_0100;
const IMMORTAL: u64 = 1 << 16;

// Distinct stable CFTypeIDs for Carbon objects.
const TYPE_TIS_INPUT_SOURCE: usize = 370;
const TYPE_HI_EVENT_TARGET: usize = 374;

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
// SAFETY: immortal statics never mutate after initialization.
unsafe impl Sync for Header {}

impl Header {
    const fn immortal(class: &'static Class, type_id: usize) -> Self {
        Self { isa: class, info: type_id as u64 | IMMORTAL, rc: AtomicU64::new(1), alloc: core::ptr::null() }
    }
}

static TIS_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_TIS_INPUT_SOURCE };
static TARGET_CLASS: Class = Class { objc: [0; 10], type_id: TYPE_HI_EVENT_TARGET };

#[repr(C)]
struct TisSourceObj {
    header: Header,
}

#[repr(C)]
struct EventTargetObj {
    header: Header,
}

static US_INPUT_SOURCE: TisSourceObj = TisSourceObj { header: Header::immortal(&TIS_CLASS, TYPE_TIS_INPUT_SOURCE) };
static APP_EVENT_TARGET: EventTargetObj =
    EventTargetObj { header: Header::immortal(&TARGET_CLASS, TYPE_HI_EVENT_TARGET) };
static DISPATCHER_EVENT_TARGET: EventTargetObj =
    EventTargetObj { header: Header::immortal(&TARGET_CLASS, TYPE_HI_EVENT_TARGET) };

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn posix_memalign(out: *mut *mut c_void, align: usize, n: usize) -> i32;
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;

    static __CFConstantStringClassReference: Class;
    static kCFTypeArrayCallBacks: c_void;

    fn CFGetTypeID(cf: Ref) -> CFTypeID;
    fn CFStringGetTypeID() -> CFTypeID;
    fn CFStringGetLength(s: Ref) -> CFIndex;
    fn CFStringGetMaximumSizeForEncoding(len: CFIndex, enc: u32) -> CFIndex;
    fn CFStringGetCString(s: Ref, buf: *mut c_char, size: CFIndex, enc: u32) -> Boolean;
    fn CFStringCreateWithBytes(alloc: Ref, bytes: *const u8, len: CFIndex, enc: u32, ext: Boolean) -> Ref;
    fn CFDataCreate(alloc: Ref, bytes: *const u8, len: CFIndex) -> Ref;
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
        write(2, b"Carbon: ".as_ptr() as *const c_void, 8);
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

static SECURE_INPUT: Global<SecureEventInput> = Global::new(SecureEventInput::new());
static HOT_KEYS: Global<HotKeyRegistry> = Global::new(HotKeyRegistry::new());
static LAYOUT_DATA: Global<Ref> = Global::new(core::ptr::null());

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

fn layout_cf_data() -> Ref {
    // SAFETY: single-threaded v0 lazy init of immutable CFData.
    let slot = unsafe { LAYOUT_DATA.get() };
    if slot.is_null() {
        let bytes = build_us_keyboard_layout();
        // SAFETY: creates CFData copy of US QWERTY UCKeyboardLayout.
        *slot = unsafe { CFDataCreate(core::ptr::null(), bytes.as_ptr(), bytes.len() as CFIndex) };
    }
    *slot
}

// ---------------------------------------------------------------------------
// TIS property constants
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

key_const!(K_TIS_ID, kTISPropertyInputSourceID, "TISPropertyInputSourceID");
key_const!(K_TIS_LAYOUT, kTISPropertyUnicodeKeyLayoutData, "TISPropertyUnicodeKeyLayoutData");

// ---------------------------------------------------------------------------
// TISInputSource APIs
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn TISCopyCurrentKeyboardInputSource() -> Ref {
    (&raw const US_INPUT_SOURCE) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> Ref {
    (&raw const US_INPUT_SOURCE) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn TISCopyCurrentKeyboardLayoutInputSource() -> Ref {
    (&raw const US_INPUT_SOURCE) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn TISCreateASCIICapableInputSourceList() -> Ref {
    let vals = [(&raw const US_INPUT_SOURCE) as Ref];
    // SAFETY: returns a CFArray containing the single US input source singleton.
    unsafe { CFArrayCreate(core::ptr::null(), vals.as_ptr(), 1, &raw const kCFTypeArrayCallBacks) }
}

#[unsafe(no_mangle)]
pub extern "C" fn TISGetInputSourceProperty(_input_source: Ref, property_key: Ref) -> Ref {
    let Some(key) = cf_str_to_rust(property_key) else {
        return core::ptr::null();
    };
    if key == K_TIS_PROPERTY_INPUT_SOURCE_ID {
        rust_to_cf_str(K_TIS_INPUT_SOURCE_ID_US)
    } else if key == K_TIS_PROPERTY_UNICODE_KEY_LAYOUT_DATA {
        layout_cf_data()
    } else {
        core::ptr::null()
    }
}

// ---------------------------------------------------------------------------
// UCKeyTranslate & keyboard type queries
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn UCKeyTranslate(
    key_layout_ptr: *const u8,
    virtual_key_code: u16,
    key_action: u16,
    modifier_key_state: u32,
    keyboard_type: u32,
    key_translate_options: u32,
    dead_key_state: *mut u32,
    max_string_length: usize,
    actual_string_length: *mut usize,
    unicode_string: *mut u16,
) -> OSStatus {
    if key_layout_ptr.is_null() || dead_key_state.is_null() || actual_string_length.is_null() {
        return PARAM_ERR;
    }
    if max_string_length > 0 && unicode_string.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: caller provides a valid UCKeyboardLayout buffer (at least 584 bytes for our layout).
    let layout = unsafe { core::slice::from_raw_parts(key_layout_ptr, 584) };
    let out = if max_string_length == 0 {
        &mut [][..]
    } else {
        // SAFETY: caller provides `max_string_length` writable UTF-16 slots.
        unsafe { core::slice::from_raw_parts_mut(unicode_string, max_string_length) }
    };
    // SAFETY: validated non-null dead_key_state.
    let dead = unsafe { &mut *dead_key_state };
    match uc_key_translate(
        layout,
        virtual_key_code,
        key_action,
        modifier_key_state,
        keyboard_type,
        key_translate_options,
        dead,
        out,
    ) {
        Ok(written) => {
            // SAFETY: validated non-null out pointer.
            unsafe { *actual_string_length = written };
            NO_ERR
        }
        Err(err) => {
            // SAFETY: validated non-null out pointer.
            unsafe { *actual_string_length = 0 };
            err
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn LMGetKbdType() -> u8 {
    K_KEYBOARD_TYPE_ANSI
}

#[unsafe(no_mangle)]
pub extern "C" fn LMGetKbdLast() -> u8 {
    K_KEYBOARD_TYPE_ANSI
}

// ---------------------------------------------------------------------------
// HIToolbox Event Manager & TSM safe stubs
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn GetApplicationEventTarget() -> Ref {
    (&raw const APP_EVENT_TARGET) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn GetEventDispatcherTarget() -> Ref {
    (&raw const DISPATCHER_EVENT_TARGET) as Ref
}

#[unsafe(no_mangle)]
pub extern "C" fn InstallEventHandler(
    _target: Ref,
    _handler: Ref,
    _num_types: usize,
    _list: *const c_void,
    _user_data: *mut c_void,
    out_ref: *mut Ref,
) -> OSStatus {
    if !out_ref.is_null() {
        let token = Box::into_raw(Box::new(0u64)) as Ref;
        // SAFETY: validated non-null out pointer.
        unsafe { *out_ref = token };
    }
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn RemoveEventHandler(handler_ref: Ref) -> OSStatus {
    if !handler_ref.is_null() {
        // SAFETY: allocated by `InstallEventHandler`.
        unsafe { drop(Box::from_raw(handler_ref as *mut u64)) };
    }
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn CallNextEventHandler(_next_handler: Ref, _event: Ref) -> OSStatus {
    EVENT_NOT_HANDLED_ERR
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct EventHotKeyID {
    pub signature: u32,
    pub id: u32,
}

#[unsafe(no_mangle)]
pub extern "C" fn RegisterEventHotKey(
    hot_key_code: u32,
    hot_key_modifiers: u32,
    hot_key_id: EventHotKeyID,
    _target: Ref,
    _options: u32,
    out_ref: *mut Ref,
) -> OSStatus {
    if out_ref.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: single-threaded v0 runtime.
    let reg = unsafe { HOT_KEYS.get() };
    match reg.register(hot_key_code, hot_key_modifiers, hot_key_id.signature, hot_key_id.id) {
        Ok(handle) => {
            let boxed = Box::into_raw(Box::new(handle)) as Ref;
            // SAFETY: validated non-null out pointer.
            unsafe { *out_ref = boxed };
            NO_ERR
        }
        Err(e) => e,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn UnregisterEventHotKey(hot_key_ref: Ref) -> OSStatus {
    if hot_key_ref.is_null() {
        return PARAM_ERR;
    }
    // SAFETY: allocated by `RegisterEventHotKey`.
    let handle = unsafe { *Box::from_raw(hot_key_ref as *mut u32) };
    // SAFETY: single-threaded v0 runtime.
    unsafe { HOT_KEYS.get() }.unregister(handle)
}

#[unsafe(no_mangle)]
pub extern "C" fn ReceiveNextEvent(
    _num_types: usize,
    _list: *const c_void,
    _timeout: f64,
    _pull_event: Boolean,
    out_event: *mut Ref,
) -> OSStatus {
    if !out_event.is_null() {
        // SAFETY: validated non-null out pointer.
        unsafe { *out_event = core::ptr::null() };
    }
    EVENT_LOOP_TIMED_OUT_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn ReleaseEvent(_event: Ref) {}

#[unsafe(no_mangle)]
pub extern "C" fn GetEventKind(_event: Ref) -> u32 {
    0
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn GetEventParameter(
    _event: Ref,
    _name: u32,
    _desired_type: u32,
    _actual_type: *mut u32,
    _buffer_size: usize,
    _actual_size: *mut usize,
    _data: *mut c_void,
) -> OSStatus {
    EVENT_PARAMETER_NOT_FOUND_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn GetCurrentKeyModifiers() -> u32 {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn EnableSecureEventInput() -> OSStatus {
    // SAFETY: single-threaded v0 runtime.
    unsafe { SECURE_INPUT.get() }.enable()
}

#[unsafe(no_mangle)]
pub extern "C" fn DisableSecureEventInput() -> OSStatus {
    // SAFETY: single-threaded v0 runtime.
    unsafe { SECURE_INPUT.get() }.disable()
}

#[unsafe(no_mangle)]
pub extern "C" fn AEProcessEvent(_event: Ref) -> OSStatus {
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn TSMSetDocumentProperty(_doc_id: Ref, _tag: u32, _size: u32, _data: *const c_void) -> OSStatus {
    NO_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn TSMRemoveDocumentProperty(_doc_id: Ref, _tag: u32) -> OSStatus {
    NO_ERR
}
