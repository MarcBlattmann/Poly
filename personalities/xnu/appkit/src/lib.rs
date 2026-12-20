//! Poly's own `AppKit.framework` (first slice): a thin Mach-O dylib shim built
//! for `x86_64-apple-darwin` and linked via `rust-lld -flavor darwin` against
//! Poly's `libSystem`, `libobjc`, and `CoreFoundation`.
//!
//! Exports core Objective-C classes/metaclasses, `_NSApp`, `_NSBeep`,
//! `_NSRectFill`, and AppKit constants imported by Chrome for macOS and native
//! Cocoa apps. Core state and geometry logic lives in `poly_appkit`.

#![no_std]

extern crate alloc;

mod ax;
mod extra;

use alloc::collections::BTreeMap;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use poly_appkit::accessibility::AccessibilityLog;
use poly_appkit::appearance::{
    APPEARANCE_NAME_ACCESSIBILITY_HIGH_CONTRAST_AQUA, APPEARANCE_NAME_ACCESSIBILITY_HIGH_CONTRAST_DARK_AQUA,
    APPEARANCE_NAME_AQUA, APPEARANCE_NAME_DARK_AQUA, AppearanceStore,
};
use poly_appkit::application::Application;
use poly_appkit::color::Color;
use poly_appkit::event::{
    CursorKind, CursorStack, Event, PASTEBOARD_NAME_DRAG, PASTEBOARD_NAME_FIND, PASTEBOARD_NAME_GENERAL,
    PASTEBOARD_TYPE_FILE_URL, PASTEBOARD_TYPE_HTML, PASTEBOARD_TYPE_PNG, PASTEBOARD_TYPE_RTF, PASTEBOARD_TYPE_STRING,
    PASTEBOARD_TYPE_TIFF, PASTEBOARD_TYPE_URL, Pasteboard,
};
use poly_appkit::kill_ring::KillRing;
use poly_appkit::font::{
    FONT_WEIGHT_BLACK, FONT_WEIGHT_BOLD, FONT_WEIGHT_HEAVY, FONT_WEIGHT_LIGHT, FONT_WEIGHT_MEDIUM, FONT_WEIGHT_REGULAR,
    FONT_WEIGHT_SEMIBOLD, FONT_WEIGHT_THIN, FONT_WEIGHT_ULTRA_LIGHT, LABEL_FONT_SIZE, SMALL_SYSTEM_FONT_SIZE,
    SYSTEM_FONT_SIZE,
};
use poly_appkit::geometry::{Point, Rect, Size};
use poly_appkit::screen::{CALIBRATED_RGB_COLOR_SPACE, Screen};
use poly_appkit::view::{ViewId, ViewTree};
use poly_appkit::window::{
    BackingStoreType, Window, WindowId, WindowOrderingMode, WindowStyleMask, content_rect_for_frame_rect,
    frame_rect_for_content_rect,
};
use poly_appkit::window_server::{BackingStore, NullTransport, PixelFormat, WindowServerBridge};

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn calloc(n: usize, size: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
    static __CFConstantStringClassReference: u8;
    #[link_name = "OBJC_CLASS_$_NSObject"]
    pub(crate) static OBJC_CLASS_NSOBJECT: ClassObj;
    #[link_name = "OBJC_METACLASS_$_NSObject"]
    pub(crate) static OBJC_METACLASS_NSOBJECT: ClassObj;
    #[link_name = "_objc_empty_cache"]
    pub(crate) static OBJC_EMPTY_CACHE: u64;
}

struct Malloc;

// SAFETY: malloc/realloc/free are the libSystem C allocator (16-byte aligned).
unsafe impl core::alloc::GlobalAlloc for Malloc {
    unsafe fn alloc(&self, l: core::alloc::Layout) -> *mut u8 {
        if l.align() > 16 {
            return core::ptr::null_mut();
        }
        // SAFETY: plain C allocation.
        unsafe { malloc(l.size().max(1)).cast() }
    }
    unsafe fn dealloc(&self, p: *mut u8, _l: core::alloc::Layout) {
        // SAFETY: `p` came from malloc/realloc.
        unsafe { free(p.cast()) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: core::alloc::Layout, n: usize) -> *mut u8 {
        if l.align() > 16 {
            return core::ptr::null_mut();
        }
        // SAFETY: `p` came from malloc/realloc.
        unsafe { realloc(p.cast(), n.max(1)).cast() }
    }
}

#[global_allocator]
static ALLOC: Malloc = Malloc;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    let msg = b"appkit[poly]: internal error\n";
    // SAFETY: valid static buffer write to stderr followed by abort.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

/// Compiler ABI class object layout (`poly_objc::abi`).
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

#[repr(transparent)]
pub struct Shared<T>(pub T);
// SAFETY: read-only static metadata initialized by linker/dyld.
unsafe impl<T> Sync for Shared<T> {}

/// CoreFoundation constant string object layout.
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
    ($sym:ident, $data_sym:ident, $val:expr) => {
        static $data_sym: CFConstStr = CFConstStr {
            isa: &raw const __CFConstantStringClassReference,
            info: 0x07C8,
            data: $val.as_ptr(),
            len: $val.len(),
        };
        #[unsafe(no_mangle)]
        pub static $sym: Shared<*const CFConstStr> = Shared(&raw const $data_sym);
    };
}

// Appearance name constants
cfstr_export!(NSAppearanceNameAqua, DATA_APP_AQUA, APPEARANCE_NAME_AQUA);
cfstr_export!(NSAppearanceNameDarkAqua, DATA_APP_DARK_AQUA, APPEARANCE_NAME_DARK_AQUA);
cfstr_export!(
    NSAppearanceNameAccessibilityHighContrastAqua,
    DATA_APP_HC_AQUA,
    APPEARANCE_NAME_ACCESSIBILITY_HIGH_CONTRAST_AQUA
);
cfstr_export!(
    NSAppearanceNameAccessibilityHighContrastDarkAqua,
    DATA_APP_HC_DARK_AQUA,
    APPEARANCE_NAME_ACCESSIBILITY_HIGH_CONTRAST_DARK_AQUA
);

// Notification / key constants
cfstr_export!(
    NSApplicationDidBecomeActiveNotification,
    DATA_N_APP_DID_BECOME,
    "NSApplicationDidBecomeActiveNotification"
);
cfstr_export!(
    NSApplicationDidChangeScreenParametersNotification,
    DATA_N_APP_SCREEN_PARAMS,
    "NSApplicationDidChangeScreenParametersNotification"
);
cfstr_export!(
    NSApplicationDidFinishLaunchingNotification,
    DATA_N_APP_DID_LAUNCH,
    "NSApplicationDidFinishLaunchingNotification"
);
cfstr_export!(NSApplicationDidHideNotification, DATA_N_APP_DID_HIDE, "NSApplicationDidHideNotification");
cfstr_export!(
    NSApplicationDidResignActiveNotification,
    DATA_N_APP_DID_RESIGN,
    "NSApplicationDidResignActiveNotification"
);
cfstr_export!(
    NSApplicationLaunchIsDefaultLaunchKey,
    DATA_K_APP_DEFAULT_LAUNCH,
    "NSApplicationLaunchIsDefaultLaunchKey"
);
cfstr_export!(NSApplicationLaunchUserNotificationKey, DATA_K_APP_USER_NOTIF, "NSApplicationLaunchUserNotificationKey");
cfstr_export!(
    NSApplicationWillBecomeActiveNotification,
    DATA_N_APP_WILL_BECOME,
    "NSApplicationWillBecomeActiveNotification"
);
cfstr_export!(NSApplicationWillTerminateNotification, DATA_N_APP_WILL_TERM, "NSApplicationWillTerminateNotification");
cfstr_export!(NSCalibratedRGBColorSpace, DATA_CS_CAL_RGB, CALIBRATED_RGB_COLOR_SPACE);
cfstr_export!(NSDeviceRGBColorSpace, DATA_CS_DEV_RGB, "NSDeviceRGBColorSpace");
cfstr_export!(NSEventTrackingRunLoopMode, DATA_RL_EVENT_TRACK, "NSEventTrackingRunLoopMode");
cfstr_export!(NSMenuDidBeginTrackingNotification, DATA_N_MENU_BEGIN, "NSMenuDidBeginTrackingNotification");
cfstr_export!(NSMenuDidEndTrackingNotification, DATA_N_MENU_END, "NSMenuDidEndTrackingNotification");
cfstr_export!(NSPasteboardNameDrag, DATA_PB_DRAG, PASTEBOARD_NAME_DRAG);
cfstr_export!(NSPasteboardNameFind, DATA_PB_FIND, PASTEBOARD_NAME_FIND);
cfstr_export!(NSPasteboardNameGeneral, DATA_PB_GENERAL, PASTEBOARD_NAME_GENERAL);
cfstr_export!(NSPasteboardTypeFileURL, DATA_PBT_FILE_URL, PASTEBOARD_TYPE_FILE_URL);
cfstr_export!(NSPasteboardTypeHTML, DATA_PBT_HTML, PASTEBOARD_TYPE_HTML);
cfstr_export!(NSPasteboardTypePNG, DATA_PBT_PNG, PASTEBOARD_TYPE_PNG);
cfstr_export!(NSPasteboardTypeRTF, DATA_PBT_RTF, PASTEBOARD_TYPE_RTF);
cfstr_export!(NSPasteboardTypeString, DATA_PBT_STRING, PASTEBOARD_TYPE_STRING);
cfstr_export!(NSPasteboardTypeTIFF, DATA_PBT_TIFF, PASTEBOARD_TYPE_TIFF);
cfstr_export!(NSPasteboardTypeURL, DATA_PBT_URL, PASTEBOARD_TYPE_URL);
cfstr_export!(NSScreenColorSpaceDidChangeNotification, DATA_N_SCREEN_CS, "NSScreenColorSpaceDidChangeNotification");
cfstr_export!(NSSystemColorsDidChangeNotification, DATA_N_SYS_COLORS, "NSSystemColorsDidChangeNotification");
cfstr_export!(NSViewFrameDidChangeNotification, DATA_N_VIEW_FRAME, "NSViewFrameDidChangeNotification");
cfstr_export!(NSWindowDidBecomeKeyNotification, DATA_N_WIN_BECOME_KEY, "NSWindowDidBecomeKeyNotification");
cfstr_export!(NSWindowDidBecomeMainNotification, DATA_N_WIN_BECOME_MAIN, "NSWindowDidBecomeMainNotification");
cfstr_export!(
    NSWindowDidChangeBackingPropertiesNotification,
    DATA_N_WIN_BACKING,
    "NSWindowDidChangeBackingPropertiesNotification"
);
cfstr_export!(
    NSWindowDidChangeOcclusionStateNotification,
    DATA_N_WIN_OCCL,
    "NSWindowDidChangeOcclusionStateNotification"
);
cfstr_export!(NSWindowDidChangeScreenNotification, DATA_N_WIN_SCREEN, "NSWindowDidChangeScreenNotification");
cfstr_export!(NSWindowDidEndLiveResizeNotification, DATA_N_WIN_END_RESIZE, "NSWindowDidEndLiveResizeNotification");
cfstr_export!(NSWindowDidEnterFullScreenNotification, DATA_N_WIN_ENTER_FS, "NSWindowDidEnterFullScreenNotification");
cfstr_export!(NSWindowDidExitFullScreenNotification, DATA_N_WIN_EXIT_FS, "NSWindowDidExitFullScreenNotification");
cfstr_export!(NSWindowDidMoveNotification, DATA_N_WIN_MOVE, "NSWindowDidMoveNotification");
cfstr_export!(NSWindowDidResignKeyNotification, DATA_N_WIN_RESIGN_KEY, "NSWindowDidResignKeyNotification");
cfstr_export!(NSWindowDidResignMainNotification, DATA_N_WIN_RESIGN_MAIN, "NSWindowDidResignMainNotification");
cfstr_export!(NSWindowDidResizeNotification, DATA_N_WIN_RESIZE, "NSWindowDidResizeNotification");
cfstr_export!(NSWindowWillCloseNotification, DATA_N_WIN_WILL_CLOSE, "NSWindowWillCloseNotification");
cfstr_export!(
    NSWindowWillEnterFullScreenNotification,
    DATA_N_WIN_WILL_ENTER_FS,
    "NSWindowWillEnterFullScreenNotification"
);
cfstr_export!(
    NSWindowWillExitFullScreenNotification,
    DATA_N_WIN_WILL_EXIT_FS,
    "NSWindowWillExitFullScreenNotification"
);
cfstr_export!(NSWindowWillMoveNotification, DATA_N_WIN_WILL_MOVE, "NSWindowWillMoveNotification");
cfstr_export!(
    NSWindowWillStartLiveResizeNotification,
    DATA_N_WIN_START_RESIZE,
    "NSWindowWillStartLiveResizeNotification"
);

// Font weight constants
#[unsafe(no_mangle)]
pub static NSFontWeightUltraLight: f64 = FONT_WEIGHT_ULTRA_LIGHT;
#[unsafe(no_mangle)]
pub static NSFontWeightThin: f64 = FONT_WEIGHT_THIN;
#[unsafe(no_mangle)]
pub static NSFontWeightLight: f64 = FONT_WEIGHT_LIGHT;
#[unsafe(no_mangle)]
pub static NSFontWeightRegular: f64 = FONT_WEIGHT_REGULAR;
#[unsafe(no_mangle)]
pub static NSFontWeightMedium: f64 = FONT_WEIGHT_MEDIUM;
#[unsafe(no_mangle)]
pub static NSFontWeightSemibold: f64 = FONT_WEIGHT_SEMIBOLD;
#[unsafe(no_mangle)]
pub static NSFontWeightBold: f64 = FONT_WEIGHT_BOLD;
#[unsafe(no_mangle)]
pub static NSFontWeightHeavy: f64 = FONT_WEIGHT_HEAVY;
#[unsafe(no_mangle)]
pub static NSFontWeightBlack: f64 = FONT_WEIGHT_BLACK;

/// `_NSApp` global: starts nil (0), set on first `+[NSApplication sharedApplication]`.
#[unsafe(no_mangle)]
pub static NSApp: AtomicU64 = AtomicU64::new(0);

/// `_NSBeep`.
#[unsafe(no_mangle)]
pub extern "C" fn NSBeep() {}

/// `_NSRectFill`.
#[unsafe(no_mangle)]
pub extern "C" fn NSRectFill(_rect: Rect) {}

// ---------------------------------------------------------------------------
// Global AppKit state
// ---------------------------------------------------------------------------

struct AppKitState {
    app: Application,
    appearances: AppearanceStore,
    appearance_objs: BTreeMap<poly_appkit::appearance::AppearanceId, u64>,
    main_screen: Screen,
    main_screen_obj: u64,
    next_window_num: i64,
    obj_to_window: BTreeMap<u64, WindowId>,
    windows: BTreeMap<WindowId, Window>,
    backings: BTreeMap<WindowId, BackingStore>,
    bridge: WindowServerBridge,
    transport: NullTransport,
    events: BTreeMap<u64, Event>,
    current_event_obj: u64,
    views: ViewTree,
    obj_to_view: BTreeMap<u64, ViewId>,
    colors: BTreeMap<u64, Color>,
    ax_log: AccessibilityLog,
    kill_ring: KillRing,
    pasteboards: BTreeMap<u64, Pasteboard>,
    general_pb_obj: u64,
    cursors: CursorStack,
    cursor_objs: BTreeMap<u64, CursorKind>,
    workspace_obj: u64,
    running_app_obj: u64,
    status_bar_obj: u64,
    print_info_obj: u64,
    spell_checker_obj: u64,
    text_input_context_obj: u64,
}

static LOCKED: AtomicBool = AtomicBool::new(false);
struct StateCell(core::cell::UnsafeCell<Option<AppKitState>>);
// SAFETY: guarded by `LOCKED`.
unsafe impl Sync for StateCell {}
static STATE: StateCell = StateCell(core::cell::UnsafeCell::new(None));

pub(crate) struct Guard;
impl core::ops::Deref for Guard {
    type Target = AppKitState;
    fn deref(&self) -> &AppKitState {
        // SAFETY: lock held and initialized in `lock()`.
        unsafe { (*STATE.0.get()).as_ref().unwrap_unchecked() }
    }
}
impl core::ops::DerefMut for Guard {
    fn deref_mut(&mut self) -> &mut AppKitState {
        // SAFETY: lock held and exclusively owned.
        unsafe { (*STATE.0.get()).as_mut().unwrap_unchecked() }
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        LOCKED.store(false, Ordering::Release);
    }
}

pub(crate) fn lock() -> Guard {
    while LOCKED.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: lock held.
    unsafe {
        let s = &mut *STATE.0.get();
        if s.is_none() {
            *s = Some(AppKitState {
                app: Application::new(),
                appearances: AppearanceStore::new(),
                appearance_objs: BTreeMap::new(),
                main_screen: Screen::main_default(),
                main_screen_obj: 0,
                next_window_num: 1,
                obj_to_window: BTreeMap::new(),
                windows: BTreeMap::new(),
                backings: BTreeMap::new(),
                bridge: WindowServerBridge::new(),
                transport: NullTransport,
                events: BTreeMap::new(),
                current_event_obj: 0,
                views: ViewTree::new(),
                obj_to_view: BTreeMap::new(),
                colors: BTreeMap::new(),
                ax_log: AccessibilityLog::new(),
                kill_ring: KillRing::default(),
                pasteboards: BTreeMap::new(),
                general_pb_obj: 0,
                cursors: CursorStack::default(),
                cursor_objs: BTreeMap::new(),
                workspace_obj: 0,
                running_app_obj: 0,
                status_bar_obj: 0,
                print_info_obj: 0,
                spell_checker_obj: 0,
                text_input_context_obj: 0,
            });
        }
    }
    Guard
}

pub(crate) fn alloc_obj(cls: &ClassObj) -> u64 {
    // SAFETY: allocates an 8-byte ObjC instance header pointing to `cls`.
    unsafe {
        let p = calloc(1, 8) as *mut *const ClassObj;
        if p.is_null() {
            return 0;
        }
        *p = cls;
        p as u64
    }
}

fn alloc_backing_for(w: &Window) -> Option<BackingStore> {
    let cr = w.content_rect_for_frame_rect(w.frame);
    let scale = w.backing_scale_factor().max(1.0);
    let pw = (cr.size.width * scale) as u32;
    let ph = (cr.size.height * scale) as u32;
    let fmt = if w.opaque { PixelFormat::Bgrx8888 } else { PixelFormat::Bgra8888 };
    BackingStore::new(pw, ph, fmt)
}

fn ensure_view(st: &mut AppKitState, obj: u64, frame: Rect) -> ViewId {
    if let Some(&id) = st.obj_to_view.get(&obj) {
        return id;
    }
    let id = st.views.create_view(frame);
    st.obj_to_view.insert(obj, id);
    id
}

// ---------------------------------------------------------------------------
// Objective-C method implementations
// ---------------------------------------------------------------------------

// NSApplication
extern "C" fn app_shared(_cls: u64, _cmd: u64) -> u64 {
    let existing = NSApp.load(Ordering::Acquire);
    if existing != 0 {
        return existing;
    }
    let obj = alloc_obj(&NSAPPLICATION_CLASS.0);
    NSApp.store(obj, Ordering::Release);
    obj
}
extern "C" fn app_activation_policy(_this: u64, _cmd: u64) -> i64 {
    lock().app.activation_policy as i64
}
extern "C" fn app_set_activation_policy(_this: u64, _cmd: u64, raw: i64) -> i8 {
    i8::from(lock().app.set_activation_policy(raw))
}
extern "C" fn app_is_running(_this: u64, _cmd: u64) -> i8 {
    i8::from(lock().app.is_running)
}
extern "C" fn app_is_active(_this: u64, _cmd: u64) -> i8 {
    i8::from(lock().app.is_active)
}
extern "C" fn app_is_hidden(_this: u64, _cmd: u64) -> i8 {
    i8::from(lock().app.is_hidden)
}
extern "C" fn app_finish_launching(_this: u64, _cmd: u64) {
    let mut st = lock();
    st.app.finish_launching();
    let st = &mut *st;
    st.bridge.connect(0, &mut st.transport);
}
extern "C" fn app_stop(_this: u64, _cmd: u64, _sender: u64) {
    lock().app.stop();
}
extern "C" fn app_current_event(_this: u64, _cmd: u64) -> u64 {
    lock().current_event_obj
}
extern "C" fn app_post_event(_this: u64, _cmd: u64, ev_obj: u64, at_start: i8) {
    let mut st = lock();
    if let Some(ev) = st.events.get(&ev_obj).cloned() {
        st.app.post_event(ev, at_start != 0);
    }
}
extern "C" fn app_send_event(_this: u64, _cmd: u64, ev_obj: u64) {
    let mut st = lock();
    if let Some(ev) = st.events.get(&ev_obj).cloned() {
        st.app.current_event = Some(ev);
        st.current_event_obj = ev_obj;
    }
}
extern "C" fn app_next_event(_this: u64, _cmd: u64, mask: u64, _until_date: u64, _in_mode: u64, dequeue: i8) -> u64 {
    let mut st = lock();
    let st = &mut *st;
    let _ = st.bridge.poll_events(&mut st.app, &mut st.windows, &mut st.transport);
    let Some(ev) = st.app.next_event_matching_mask(mask, dequeue != 0) else {
        return 0;
    };
    let obj = alloc_obj(&NSEVENT_CLASS.0);
    if obj != 0 {
        st.events.insert(obj, ev);
        st.current_event_obj = obj;
    }
    obj
}

// NSScreen
extern "C" fn screen_main(_cls: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    if st.main_screen_obj == 0 {
        st.main_screen_obj = alloc_obj(&NSSCREEN_CLASS.0);
    }
    st.main_screen_obj
}
extern "C" fn screen_frame(_this: u64, _cmd: u64) -> Rect {
    lock().main_screen.frame
}
extern "C" fn screen_visible_frame(_this: u64, _cmd: u64) -> Rect {
    lock().main_screen.visible_frame
}
extern "C" fn screen_scale(_this: u64, _cmd: u64) -> f64 {
    lock().main_screen.backing_scale_factor
}
extern "C" fn screen_max_fps(_this: u64, _cmd: u64) -> i64 {
    i64::from(lock().main_screen.maximum_frames_per_second)
}
extern "C" fn screen_convert_to_backing(_this: u64, _cmd: u64, rect: Rect) -> Rect {
    lock().main_screen.convert_rect_to_backing(rect)
}

// NSWindow
extern "C" fn win_cls_frame_for_content(_cls: u64, _cmd: u64, content: Rect, mask: u64) -> Rect {
    frame_rect_for_content_rect(content, WindowStyleMask::new(mask))
}
extern "C" fn win_cls_content_for_frame(_cls: u64, _cmd: u64, frame: Rect, mask: u64) -> Rect {
    content_rect_for_frame_rect(frame, WindowStyleMask::new(mask))
}
fn win_of(st: &AppKitState, this: u64) -> Option<&Window> {
    let id = st.obj_to_window.get(&this)?;
    st.windows.get(id)
}

extern "C" fn win_init(this: u64, _cmd: u64, content: Rect, mask: u64, backing: u64, defer: i8) -> u64 {
    if this == 0 {
        return 0;
    }
    let mut st = lock();
    let st = &mut *st;
    let num = st.next_window_num;
    st.next_window_num += 1;
    let id = WindowId(num);
    let bs = match backing {
        0 => BackingStoreType::Retained,
        1 => BackingStoreType::Nonretained,
        _ => BackingStoreType::Buffered,
    };
    let w = Window::new(id, content, WindowStyleMask::new(mask), bs, defer != 0, st.main_screen.clone());
    st.app.register_window(id);
    if let Some(buf) = alloc_backing_for(&w) {
        st.backings.insert(id, buf);
    }
    st.bridge.create_window(&w, &mut st.transport);
    st.obj_to_window.insert(this, id);
    st.windows.insert(id, w);
    this
}
extern "C" fn win_frame(this: u64, _cmd: u64) -> Rect {
    win_of(&lock(), this).map_or(Rect::ZERO, |w| w.frame)
}
extern "C" fn win_content_layout_rect(this: u64, _cmd: u64) -> Rect {
    win_of(&lock(), this).map_or(Rect::ZERO, |w| w.content_layout_rect())
}
extern "C" fn win_set_content_size(this: u64, _cmd: u64, size: Size) {
    let mut st = lock();
    let st = &mut *st;
    let Some(&id) = st.obj_to_window.get(&this) else { return };
    if let Some(w) = st.windows.get_mut(&id) {
        w.set_content_size(size);
        if let Some(buf) = alloc_backing_for(w) {
            st.backings.insert(id, buf);
        }
        st.bridge.update_geometry(w, &mut st.transport);
    }
}
extern "C" fn win_set_frame_origin(this: u64, _cmd: u64, origin: Point) {
    let mut st = lock();
    let st = &mut *st;
    let Some(&id) = st.obj_to_window.get(&this) else { return };
    if let Some(w) = st.windows.get_mut(&id) {
        w.set_frame_origin(origin);
        st.bridge.update_geometry(w, &mut st.transport);
    }
}
extern "C" fn win_set_frame_display(this: u64, _cmd: u64, frame: Rect, display: i8) {
    let mut st = lock();
    let st = &mut *st;
    let Some(&id) = st.obj_to_window.get(&this) else { return };
    if let Some(w) = st.windows.get_mut(&id) {
        w.set_frame(frame);
        if let Some(buf) = alloc_backing_for(w) {
            st.backings.insert(id, buf);
        }
        st.bridge.update_geometry(w, &mut st.transport);
        if display != 0
            && let Some(buf) = st.backings.get(&id)
        {
            st.bridge.flush_window(w, buf, None, &mut st.transport);
        }
    }
}
extern "C" fn win_flush_window(this: u64, _cmd: u64) {
    let mut st = lock();
    let st = &mut *st;
    let Some(&id) = st.obj_to_window.get(&this) else { return };
    if let (Some(w), Some(buf)) = (st.windows.get(&id), st.backings.get(&id)) {
        st.bridge.flush_window(w, buf, None, &mut st.transport);
    }
}
extern "C" fn win_display_if_needed(this: u64, _cmd: u64) {
    let mut st = lock();
    let st = &mut *st;
    let Some(&id) = st.obj_to_window.get(&this) else { return };
    if let (Some(w), Some(buf)) = (st.windows.get(&id), st.backings.get(&id)) {
        if let Some(root_id) = w.content_view_id {
            let _ = st.bridge.display_if_needed(w, &mut st.views, ViewId(root_id), buf, &mut st.transport);
        } else {
            st.bridge.flush_window(w, buf, None, &mut st.transport);
        }
    }
}
extern "C" fn win_number(this: u64, _cmd: u64) -> i64 {
    win_of(&lock(), this).map_or(0, |w| w.window_number())
}
extern "C" fn win_backing_scale(this: u64, _cmd: u64) -> f64 {
    win_of(&lock(), this).map_or(2.0, |w| w.backing_scale_factor())
}
extern "C" fn win_style_mask(this: u64, _cmd: u64) -> u64 {
    win_of(&lock(), this).map_or(0, |w| w.style_mask.0)
}
extern "C" fn win_is_visible(this: u64, _cmd: u64) -> i8 {
    i8::from(win_of(&lock(), this).is_some_and(|w| w.visible))
}
extern "C" fn win_is_key(this: u64, _cmd: u64) -> i8 {
    i8::from(win_of(&lock(), this).is_some_and(|w| w.key))
}
extern "C" fn win_is_main(this: u64, _cmd: u64) -> i8 {
    i8::from(win_of(&lock(), this).is_some_and(|w| w.main))
}
extern "C" fn win_can_become_key(this: u64, _cmd: u64) -> i8 {
    i8::from(win_of(&lock(), this).is_some_and(|w| w.can_become_key_window()))
}
extern "C" fn win_make_key_and_order_front(this: u64, _cmd: u64, _sender: u64) {
    let mut st = lock();
    let st = &mut *st;
    let policy = st.app.activation_policy;
    let Some(&id) = st.obj_to_window.get(&this) else { return };
    if let Some(w) = st.windows.get_mut(&id) {
        w.make_key_and_order_front(policy);
        if w.key {
            st.app.key_window = Some(id);
        }
        if w.main {
            st.app.main_window = Some(id);
        }
        st.bridge.set_visible(w, true, &mut st.transport);
        if let Some(buf) = st.backings.get(&id) {
            st.bridge.flush_window(w, buf, None, &mut st.transport);
        }
    }
}
extern "C" fn win_order_front(this: u64, _cmd: u64, _sender: u64) {
    let mut st = lock();
    let st = &mut *st;
    let Some(&id) = st.obj_to_window.get(&this) else { return };
    if let Some(w) = st.windows.get_mut(&id) {
        w.order_front();
        st.bridge.set_visible(w, true, &mut st.transport);
    }
}
extern "C" fn win_order_back(this: u64, _cmd: u64, _sender: u64) {
    let mut st = lock();
    let st = &mut *st;
    let Some(&id) = st.obj_to_window.get(&this) else { return };
    if let Some(w) = st.windows.get_mut(&id) {
        w.order_back();
        st.bridge.set_visible(w, true, &mut st.transport);
    }
}
extern "C" fn win_order_out(this: u64, _cmd: u64, _sender: u64) {
    let mut st = lock();
    let st = &mut *st;
    let Some(&id) = st.obj_to_window.get(&this) else { return };
    if let Some(w) = st.windows.get_mut(&id) {
        w.order_out();
        st.bridge.set_visible(w, false, &mut st.transport);
    }
}
extern "C" fn win_order_window(this: u64, _cmd: u64, mode: i64, _other: i64) {
    let m = match mode {
        -1 => WindowOrderingMode::Below,
        1 => WindowOrderingMode::Above,
        _ => WindowOrderingMode::Out,
    };
    let mut st = lock();
    let st = &mut *st;
    let Some(&id) = st.obj_to_window.get(&this) else { return };
    if let Some(w) = st.windows.get_mut(&id) {
        w.order_window(m);
        st.bridge.set_visible(w, w.visible, &mut st.transport);
    }
}
extern "C" fn win_close(this: u64, _cmd: u64) {
    let mut st = lock();
    let st = &mut *st;
    let Some(&id) = st.obj_to_window.get(&this) else { return };
    if let Some(w) = st.windows.get_mut(&id)
        && w.close()
    {
        if st.app.key_window == Some(id) {
            st.app.key_window = None;
        }
        if st.app.main_window == Some(id) {
            st.app.main_window = None;
        }
        st.backings.remove(&id);
        st.bridge.close_window(id, &mut st.transport);
    }
}

// NSView
extern "C" fn view_init(this: u64, _cmd: u64) -> u64 {
    view_init_with_frame(this, _cmd, Rect::ZERO)
}
extern "C" fn view_init_with_frame(this: u64, _cmd: u64, frame: Rect) -> u64 {
    if this != 0 {
        let mut st = lock();
        ensure_view(&mut st, this, frame);
    }
    this
}
extern "C" fn view_frame(this: u64, _cmd: u64) -> Rect {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    st.views.get(id).map_or(Rect::ZERO, |v| v.frame)
}
extern "C" fn view_set_frame(this: u64, _cmd: u64, frame: Rect) {
    let mut st = lock();
    let id = ensure_view(&mut st, this, frame);
    if let Some(v) = st.views.get_mut(id) {
        v.set_frame_origin(frame.origin);
    }
    st.views.resize_view(id, frame.size);
}
extern "C" fn view_bounds(this: u64, _cmd: u64) -> Rect {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    st.views.get(id).map_or(Rect::ZERO, |v| v.bounds)
}
extern "C" fn view_set_bounds(this: u64, _cmd: u64, bounds: Rect) {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    if let Some(v) = st.views.get_mut(id) {
        v.set_bounds(bounds);
    }
}
extern "C" fn view_is_flipped(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    i8::from(st.views.get(id).is_some_and(|v| v.flipped))
}
extern "C" fn view_is_hidden(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    i8::from(st.views.get(id).is_some_and(|v| v.hidden))
}
extern "C" fn view_set_hidden(this: u64, _cmd: u64, hidden: i8) {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    if let Some(v) = st.views.get_mut(id) {
        v.hidden = hidden != 0;
    }
}
extern "C" fn view_needs_display(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    i8::from(st.views.get(id).is_some_and(|v| v.needs_display))
}
extern "C" fn view_set_needs_display(this: u64, _cmd: u64, flag: i8) {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    if let Some(v) = st.views.get_mut(id) {
        v.set_needs_display(flag != 0);
    }
}
extern "C" fn view_set_needs_display_in_rect(this: u64, _cmd: u64, rect: Rect) {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    if let Some(v) = st.views.get_mut(id) {
        v.set_needs_display_in_rect(rect);
    }
}
extern "C" fn view_wants_layer(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    i8::from(st.views.get(id).is_some_and(|v| v.wants_layer))
}
extern "C" fn view_set_wants_layer(this: u64, _cmd: u64, flag: i8) {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    st.views.set_wants_layer(id, flag != 0);
}
extern "C" fn view_tag(this: u64, _cmd: u64) -> i64 {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    st.views.get(id).map_or(-1, |v| v.tag)
}
extern "C" fn view_set_tag(this: u64, _cmd: u64, tag: i64) {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    if let Some(v) = st.views.get_mut(id) {
        v.tag = tag;
    }
}
extern "C" fn view_display_if_needed(this: u64, _cmd: u64) {
    let mut st = lock();
    let st = &mut *st;
    let id = ensure_view(st, this, Rect::ZERO);
    let win_id = st.views.get(id).and_then(|v| v.window_id);
    if let Some(wid) = win_id
        && let (Some(w), Some(buf)) = (st.windows.get(&wid), st.backings.get(&wid))
    {
        let _ = st.bridge.display_if_needed(w, &mut st.views, id, buf, &mut st.transport);
    } else if let Some(v) = st.views.get_mut(id) {
        let _ = v.display_if_needed();
    }
}

// NSColor
fn make_color(c: Color) -> u64 {
    let obj = alloc_obj(&NSCOLOR_CLASS.0);
    lock().colors.insert(obj, c);
    obj
}
extern "C" fn color_srgb(_cls: u64, _cmd: u64, r: f64, g: f64, b: f64, a: f64) -> u64 {
    make_color(Color::srgb(r, g, b, a))
}
extern "C" fn color_white(_cls: u64, _cmd: u64, w: f64, a: f64) -> u64 {
    make_color(Color::white(w, a))
}
extern "C" fn color_black(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::BLACK)
}
extern "C" fn color_clear(_cls: u64, _cmd: u64) -> u64 {
    make_color(Color::CLEAR)
}

// NSAppearance
extern "C" fn appearance_current(_cls: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    let id = st.appearances.current_drawing_appearance();
    if let Some(&obj) = st.appearance_objs.get(&id) {
        return obj;
    }
    let obj = alloc_obj(&NSAPPEARANCE_CLASS.0);
    st.appearance_objs.insert(id, obj);
    obj
}

// NSFont
extern "C" fn font_sys_size(_cls: u64, _cmd: u64) -> f64 {
    SYSTEM_FONT_SIZE
}
extern "C" fn font_small_sys_size(_cls: u64, _cmd: u64) -> f64 {
    SMALL_SYSTEM_FONT_SIZE
}
extern "C" fn font_label_size(_cls: u64, _cmd: u64) -> f64 {
    LABEL_FONT_SIZE
}

// NSPasteboard
extern "C" fn pb_general(_cls: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    if st.general_pb_obj == 0 {
        let obj = alloc_obj(&NSPASTEBOARD_CLASS.0);
        st.general_pb_obj = obj;
        st.pasteboards.insert(obj, Pasteboard::general());
    }
    st.general_pb_obj
}
extern "C" fn pb_with_name(_cls: u64, _cmd: u64, name: *const c_void) -> u64 {
    let name_s = ax::cfstring_to_rust(name).unwrap_or_else(|| alloc::string::String::from(PASTEBOARD_NAME_GENERAL));
    if name_s == PASTEBOARD_NAME_GENERAL {
        return pb_general(_cls, _cmd);
    }
    let mut st = lock();
    let obj = alloc_obj(&NSPASTEBOARD_CLASS.0);
    st.pasteboards.insert(obj, Pasteboard::with_name(&name_s));
    obj
}
extern "C" fn pb_clear_contents(this: u64, _cmd: u64) -> i64 {
    let mut st = lock();
    st.pasteboards.get_mut(&this).map_or(0, Pasteboard::clear_contents)
}
extern "C" fn pb_change_count(this: u64, _cmd: u64) -> i64 {
    lock().pasteboards.get(&this).map_or(0, |pb| pb.change_count)
}
extern "C" fn pb_set_string(this: u64, _cmd: u64, text: *const c_void, ptype: *const c_void) -> i8 {
    let (Some(text_s), Some(type_s)) = (ax::cfstring_to_rust(text), ax::cfstring_to_rust(ptype)) else {
        return 0;
    };
    let mut st = lock();
    i8::from(st.pasteboards.get_mut(&this).is_some_and(|pb| pb.set_string(&text_s, &type_s)))
}
extern "C" fn pb_string_for_type(this: u64, _cmd: u64, ptype: *const c_void) -> *const c_void {
    let Some(type_s) = ax::cfstring_to_rust(ptype) else {
        return core::ptr::null();
    };
    let st = lock();
    match st.pasteboards.get(&this).and_then(|pb| pb.string_for_type(&type_s)) {
        Some(text) => ax::rust_to_cfstring(text),
        None => core::ptr::null(),
    }
}

// NSCursor
fn make_cursor(kind: CursorKind) -> u64 {
    let obj = alloc_obj(&NSCURSOR_CLASS.0);
    lock().cursor_objs.insert(obj, kind);
    obj
}
extern "C" fn cursor_arrow(_cls: u64, _cmd: u64) -> u64 {
    make_cursor(CursorKind::Arrow)
}
extern "C" fn cursor_ibeam(_cls: u64, _cmd: u64) -> u64 {
    make_cursor(CursorKind::IBeam)
}
extern "C" fn cursor_pointing_hand(_cls: u64, _cmd: u64) -> u64 {
    make_cursor(CursorKind::PointingHand)
}
extern "C" fn cursor_crosshair(_cls: u64, _cmd: u64) -> u64 {
    make_cursor(CursorKind::Crosshair)
}
extern "C" fn cursor_open_hand(_cls: u64, _cmd: u64) -> u64 {
    make_cursor(CursorKind::OpenHand)
}
extern "C" fn cursor_closed_hand(_cls: u64, _cmd: u64) -> u64 {
    make_cursor(CursorKind::ClosedHand)
}
extern "C" fn cursor_hide(_cls: u64, _cmd: u64) {
    lock().cursors.hide();
}
extern "C" fn cursor_unhide(_cls: u64, _cmd: u64) {
    lock().cursors.unhide();
}
extern "C" fn cursor_pop(_cls: u64, _cmd: u64) {
    lock().cursors.pop();
}
extern "C" fn cursor_set(this: u64, _cmd: u64) {
    let mut st = lock();
    let kind = st.cursor_objs.get(&this).copied().unwrap_or(CursorKind::Arrow);
    st.cursors.set(kind);
}
extern "C" fn cursor_push(this: u64, _cmd: u64) {
    let mut st = lock();
    let kind = st.cursor_objs.get(&this).copied().unwrap_or(CursorKind::Arrow);
    st.cursors.push(kind);
}

// NSWorkspace & NSRunningApplication
extern "C" fn ws_shared(_cls: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    if st.workspace_obj == 0 {
        st.workspace_obj = alloc_obj(&NSWORKSPACE_CLASS.0);
    }
    st.workspace_obj
}
extern "C" fn running_app_current(_cls: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    if st.running_app_obj == 0 {
        st.running_app_obj = alloc_obj(&NSRUNNINGAPPLICATION_CLASS.0);
    }
    st.running_app_obj
}
extern "C" fn running_app_is_active(_this: u64, _cmd: u64) -> i8 {
    i8::from(lock().app.is_active)
}

// Method tables
macro_rules! m {
    ($name:literal, $types:literal, $f:expr) => {
        Entry { name: concat!($name, "\0").as_ptr(), types: concat!($types, "\0").as_ptr(), imp: $f as *const () }
    };
}

static NSAPP_CLS_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("sharedApplication", "@16@0:8", app_shared)] });
static NSAPP_INST_METHODS: Shared<List<11>> = Shared(List {
    entsize: 24,
    count: 11,
    entries: [
        m!("activationPolicy", "q16@0:8", app_activation_policy),
        m!("setActivationPolicy:", "c24@0:8q16", app_set_activation_policy),
        m!("isRunning", "c16@0:8", app_is_running),
        m!("isActive", "c16@0:8", app_is_active),
        m!("isHidden", "c16@0:8", app_is_hidden),
        m!("finishLaunching", "v16@0:8", app_finish_launching),
        m!("stop:", "v24@0:8@16", app_stop),
        m!("currentEvent", "@16@0:8", app_current_event),
        m!("postEvent:atStart:", "v28@0:8@16c24", app_post_event),
        m!("sendEvent:", "v24@0:8@16", app_send_event),
        m!("nextEventMatchingMask:untilDate:inMode:dequeue:", "@44@0:8Q16@24@32c40", app_next_event),
    ],
});
static NSSCREEN_CLS_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("mainScreen", "@16@0:8", screen_main)] });
static NSSCREEN_INST_METHODS: Shared<List<5>> = Shared(List {
    entsize: 24,
    count: 5,
    entries: [
        m!("frame", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", screen_frame),
        m!("visibleFrame", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", screen_visible_frame),
        m!("backingScaleFactor", "d16@0:8", screen_scale),
        m!("maximumFramesPerSecond", "q16@0:8", screen_max_fps),
        m!(
            "convertRectToBacking:",
            "{CGRect={CGPoint=dd}{CGSize=dd}}48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16",
            screen_convert_to_backing
        ),
    ],
});
static NSWIN_CLS_METHODS: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [
        m!(
            "frameRectForContentRect:styleMask:",
            "{CGRect={CGPoint=dd}{CGSize=dd}}56@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16Q48",
            win_cls_frame_for_content
        ),
        m!(
            "contentRectForFrameRect:styleMask:",
            "{CGRect={CGPoint=dd}{CGSize=dd}}56@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16Q48",
            win_cls_content_for_frame
        ),
    ],
});
static NSWIN_INST_METHODS: Shared<List<21>> = Shared(List {
    entsize: 24,
    count: 21,
    entries: [
        m!(
            "initWithContentRect:styleMask:backing:defer:",
            "@68@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16Q48Q56c64",
            win_init
        ),
        m!("frame", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", win_frame),
        m!("contentLayoutRect", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", win_content_layout_rect),
        m!("setContentSize:", "v32@0:8{CGSize=dd}16", win_set_content_size),
        m!("setFrameOrigin:", "v32@0:8{CGPoint=dd}16", win_set_frame_origin),
        m!("setFrame:display:", "v52@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16c48", win_set_frame_display),
        m!("flushWindow", "v16@0:8", win_flush_window),
        m!("displayIfNeeded", "v16@0:8", win_display_if_needed),
        m!("windowNumber", "q16@0:8", win_number),
        m!("backingScaleFactor", "d16@0:8", win_backing_scale),
        m!("styleMask", "Q16@0:8", win_style_mask),
        m!("isVisible", "c16@0:8", win_is_visible),
        m!("isKeyWindow", "c16@0:8", win_is_key),
        m!("isMainWindow", "c16@0:8", win_is_main),
        m!("canBecomeKeyWindow", "c16@0:8", win_can_become_key),
        m!("makeKeyAndOrderFront:", "v24@0:8@16", win_make_key_and_order_front),
        m!("orderFront:", "v24@0:8@16", win_order_front),
        m!("orderBack:", "v24@0:8@16", win_order_back),
        m!("orderOut:", "v24@0:8@16", win_order_out),
        m!("orderWindow:relativeTo:", "v32@0:8q16q24", win_order_window),
        m!("close", "v16@0:8", win_close),
    ],
});
static NSVIEW_INST_METHODS: Shared<List<17>> = Shared(List {
    entsize: 24,
    count: 17,
    entries: [
        m!("init", "@16@0:8", view_init),
        m!("initWithFrame:", "@48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", view_init_with_frame),
        m!("frame", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", view_frame),
        m!("setFrame:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", view_set_frame),
        m!("bounds", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", view_bounds),
        m!("setBounds:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", view_set_bounds),
        m!("isFlipped", "c16@0:8", view_is_flipped),
        m!("isHidden", "c16@0:8", view_is_hidden),
        m!("setHidden:", "v20@0:8c16", view_set_hidden),
        m!("needsDisplay", "c16@0:8", view_needs_display),
        m!("setNeedsDisplay:", "v20@0:8c16", view_set_needs_display),
        m!("setNeedsDisplayInRect:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", view_set_needs_display_in_rect),
        m!("displayIfNeeded", "v16@0:8", view_display_if_needed),
        m!("wantsLayer", "c16@0:8", view_wants_layer),
        m!("setWantsLayer:", "v20@0:8c16", view_set_wants_layer),
        m!("tag", "q16@0:8", view_tag),
        m!("setTag:", "v24@0:8q16", view_set_tag),
    ],
});
static NSCOLOR_CLS_METHODS: Shared<List<4>> = Shared(List {
    entsize: 24,
    count: 4,
    entries: [
        m!("colorWithSRGBRed:green:blue:alpha:", "@48@0:8d16d24d32d40", color_srgb),
        m!("colorWithWhite:alpha:", "@32@0:8d16d24", color_white),
        m!("blackColor", "@16@0:8", color_black),
        m!("clearColor", "@16@0:8", color_clear),
    ],
});
static NSAPPEARANCE_CLS_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("currentDrawingAppearance", "@16@0:8", appearance_current)] });
static NSFONT_CLS_METHODS: Shared<List<3>> = Shared(List {
    entsize: 24,
    count: 3,
    entries: [
        m!("systemFontSize", "d16@0:8", font_sys_size),
        m!("smallSystemFontSize", "d16@0:8", font_small_sys_size),
        m!("labelFontSize", "d16@0:8", font_label_size),
    ],
});
static NSPB_CLS_METHODS: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [
        m!("generalPasteboard", "@16@0:8", pb_general),
        m!("pasteboardWithName:", "@24@0:8@16", pb_with_name),
    ],
});
static NSPB_INST_METHODS: Shared<List<4>> = Shared(List {
    entsize: 24,
    count: 4,
    entries: [
        m!("clearContents", "q16@0:8", pb_clear_contents),
        m!("changeCount", "q16@0:8", pb_change_count),
        m!("setString:forType:", "c32@0:8@16@24", pb_set_string),
        m!("stringForType:", "@24@0:8@16", pb_string_for_type),
    ],
});
static NSCURSOR_CLS_METHODS: Shared<List<9>> = Shared(List {
    entsize: 24,
    count: 9,
    entries: [
        m!("arrowCursor", "@16@0:8", cursor_arrow),
        m!("IBeamCursor", "@16@0:8", cursor_ibeam),
        m!("pointingHandCursor", "@16@0:8", cursor_pointing_hand),
        m!("crosshairCursor", "@16@0:8", cursor_crosshair),
        m!("openHandCursor", "@16@0:8", cursor_open_hand),
        m!("closedHandCursor", "@16@0:8", cursor_closed_hand),
        m!("hide", "v16@0:8", cursor_hide),
        m!("unhide", "v16@0:8", cursor_unhide),
        m!("pop", "v16@0:8", cursor_pop),
    ],
});
static NSCURSOR_INST_METHODS: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [m!("set", "v16@0:8", cursor_set), m!("push", "v16@0:8", cursor_push)],
});
static NSWS_CLS_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("sharedWorkspace", "@16@0:8", ws_shared)] });
static NSRA_CLS_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("currentApplication", "@16@0:8", running_app_current)] });
static NSRA_INST_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("isActive", "c16@0:8", running_app_is_active)] });

macro_rules! define_class {
    ($name:literal, $cls_sym:ident, $meta_sym:ident, $cls_ro:ident, $meta_ro:ident,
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
        #[unsafe(export_name = concat!("OBJC_METACLASS_$_", $name))]
        pub static $meta_sym: Shared<ClassObj> = Shared(ClassObj {
            isa: &raw const OBJC_METACLASS_NSOBJECT,
            superclass: $super_meta,
            cache: &raw const OBJC_EMPTY_CACHE,
            vtable: 0,
            data: &raw const $meta_ro.0,
        });
        #[unsafe(export_name = concat!("OBJC_CLASS_$_", $name))]
        pub static $cls_sym: Shared<ClassObj> = Shared(ClassObj {
            isa: &raw const $meta_sym.0,
            superclass: $super_cls,
            cache: &raw const OBJC_EMPTY_CACHE,
            vtable: 0,
            data: &raw const $cls_ro.0,
        });
    };
}

macro_rules! stub_class {
    ($name:literal, $cls_sym:ident, $meta_sym:ident, $cls_ro:ident, $meta_ro:ident, $super_cls:expr, $super_meta:expr) => {
        define_class!(
            $name,
            $cls_sym,
            $meta_sym,
            $cls_ro,
            $meta_ro,
            $super_cls,
            $super_meta,
            core::ptr::null(),
            core::ptr::null()
        );
    };
}

// Root AppKit hierarchy
stub_class!(
    "NSResponder",
    NSRESPONDER_CLASS,
    NSRESPONDER_META,
    NSRESPONDER_RO,
    NSRESPONDER_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
define_class!(
    "NSApplication",
    NSAPPLICATION_CLASS,
    NSAPPLICATION_META,
    NSAPPLICATION_RO,
    NSAPPLICATION_META_RO,
    &raw const NSRESPONDER_CLASS.0,
    &raw const NSRESPONDER_META.0,
    &raw const NSAPP_INST_METHODS.0 as *const u8,
    &raw const NSAPP_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSScreen",
    NSSCREEN_CLASS,
    NSSCREEN_META,
    NSSCREEN_RO,
    NSSCREEN_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const NSSCREEN_INST_METHODS.0 as *const u8,
    &raw const NSSCREEN_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSWindow",
    NSWINDOW_CLASS,
    NSWINDOW_META,
    NSWINDOW_RO,
    NSWINDOW_META_RO,
    &raw const NSRESPONDER_CLASS.0,
    &raw const NSRESPONDER_META.0,
    &raw const NSWIN_INST_METHODS.0 as *const u8,
    &raw const NSWIN_CLS_METHODS.0 as *const u8
);
stub_class!(
    "NSPanel",
    NSPANEL_CLASS,
    NSPANEL_META,
    NSPANEL_RO,
    NSPANEL_META_RO,
    &raw const NSWINDOW_CLASS.0,
    &raw const NSWINDOW_META.0
);
stub_class!(
    "NSSavePanel",
    NSSAVEPANEL_CLASS,
    NSSAVEPANEL_META,
    NSSAVEPANEL_RO,
    NSSAVEPANEL_META_RO,
    &raw const NSPANEL_CLASS.0,
    &raw const NSPANEL_META.0
);
stub_class!(
    "NSOpenPanel",
    NSOPENPANEL_CLASS,
    NSOPENPANEL_META,
    NSOPENPANEL_RO,
    NSOPENPANEL_META_RO,
    &raw const NSSAVEPANEL_CLASS.0,
    &raw const NSSAVEPANEL_META.0
);
define_class!(
    "NSView",
    NSVIEW_CLASS,
    NSVIEW_META,
    NSVIEW_RO,
    NSVIEW_META_RO,
    &raw const NSRESPONDER_CLASS.0,
    &raw const NSRESPONDER_META.0,
    &raw const NSVIEW_INST_METHODS.0 as *const u8,
    core::ptr::null()
);
stub_class!(
    "NSControl",
    NSCONTROL_CLASS,
    NSCONTROL_META,
    NSCONTROL_RO,
    NSCONTROL_META_RO,
    &raw const NSVIEW_CLASS.0,
    &raw const NSVIEW_META.0
);
stub_class!(
    "NSButton",
    NSBUTTON_CLASS,
    NSBUTTON_META,
    NSBUTTON_RO,
    NSBUTTON_META_RO,
    &raw const NSCONTROL_CLASS.0,
    &raw const NSCONTROL_META.0
);
stub_class!(
    "NSPopUpButton",
    NSPOPUPBUTTON_CLASS,
    NSPOPUPBUTTON_META,
    NSPOPUPBUTTON_RO,
    NSPOPUPBUTTON_META_RO,
    &raw const NSBUTTON_CLASS.0,
    &raw const NSBUTTON_META.0
);
stub_class!(
    "NSTextField",
    NSTEXTFIELD_CLASS,
    NSTEXTFIELD_META,
    NSTEXTFIELD_RO,
    NSTEXTFIELD_META_RO,
    &raw const NSCONTROL_CLASS.0,
    &raw const NSCONTROL_META.0
);
stub_class!(
    "NSImageView",
    NSIMAGEVIEW_CLASS,
    NSIMAGEVIEW_META,
    NSIMAGEVIEW_RO,
    NSIMAGEVIEW_META_RO,
    &raw const NSCONTROL_CLASS.0,
    &raw const NSCONTROL_META.0
);
stub_class!(
    "NSScroller",
    NSSCROLLER_CLASS,
    NSSCROLLER_META,
    NSSCROLLER_RO,
    NSSCROLLER_META_RO,
    &raw const NSCONTROL_CLASS.0,
    &raw const NSCONTROL_META.0
);
stub_class!(
    "NSVisualEffectView",
    NSVISUALEFFECTVIEW_CLASS,
    NSVISUALEFFECTVIEW_META,
    NSVISUALEFFECTVIEW_RO,
    NSVISUALEFFECTVIEW_META_RO,
    &raw const NSVIEW_CLASS.0,
    &raw const NSVIEW_META.0
);
stub_class!(
    "NSCell",
    NSCELL_CLASS,
    NSCELL_META,
    NSCELL_RO,
    NSCELL_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_class!(
    "NSPopUpButtonCell",
    NSPOPUPBUTTONCELL_CLASS,
    NSPOPUPBUTTONCELL_META,
    NSPOPUPBUTTONCELL_RO,
    NSPOPUPBUTTONCELL_META_RO,
    &raw const NSCELL_CLASS.0,
    &raw const NSCELL_META.0
);
define_class!(
    "NSColor",
    NSCOLOR_CLASS,
    NSCOLOR_META,
    NSCOLOR_RO,
    NSCOLOR_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    core::ptr::null(),
    &raw const NSCOLOR_CLS_METHODS.0 as *const u8
);
stub_class!(
    "NSColorSpace",
    NSCOLORSPACE_CLASS,
    NSCOLORSPACE_META,
    NSCOLORSPACE_RO,
    NSCOLORSPACE_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
define_class!(
    "NSFont",
    NSFONT_CLASS,
    NSFONT_META,
    NSFONT_RO,
    NSFONT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    core::ptr::null(),
    &raw const NSFONT_CLS_METHODS.0 as *const u8
);
stub_class!(
    "NSFontDescriptor",
    NSFONTDESCRIPTOR_CLASS,
    NSFONTDESCRIPTOR_META,
    NSFONTDESCRIPTOR_RO,
    NSFONTDESCRIPTOR_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_class!(
    "NSFontManager",
    NSFONTMANAGER_CLASS,
    NSFONTMANAGER_META,
    NSFONTMANAGER_RO,
    NSFONTMANAGER_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
define_class!(
    "NSAppearance",
    NSAPPEARANCE_CLASS,
    NSAPPEARANCE_META,
    NSAPPEARANCE_RO,
    NSAPPEARANCE_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    core::ptr::null(),
    &raw const NSAPPEARANCE_CLS_METHODS.0 as *const u8
);
stub_class!(
    "NSEvent",
    NSEVENT_CLASS,
    NSEVENT_META,
    NSEVENT_RO,
    NSEVENT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_class!(
    "NSMenu",
    NSMENU_CLASS,
    NSMENU_META,
    NSMENU_RO,
    NSMENU_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_class!(
    "NSMenuItem",
    NSMENUITEM_CLASS,
    NSMENUITEM_META,
    NSMENUITEM_RO,
    NSMENUITEM_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
define_class!(
    "NSPasteboard",
    NSPASTEBOARD_CLASS,
    NSPASTEBOARD_META,
    NSPASTEBOARD_RO,
    NSPASTEBOARD_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const NSPB_INST_METHODS.0 as *const u8,
    &raw const NSPB_CLS_METHODS.0 as *const u8
);
stub_class!(
    "NSPasteboardItem",
    NSPASTEBOARDITEM_CLASS,
    NSPASTEBOARDITEM_META,
    NSPASTEBOARDITEM_RO,
    NSPASTEBOARDITEM_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
define_class!(
    "NSCursor",
    NSCURSOR_CLASS,
    NSCURSOR_META,
    NSCURSOR_RO,
    NSCURSOR_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const NSCURSOR_INST_METHODS.0 as *const u8,
    &raw const NSCURSOR_CLS_METHODS.0 as *const u8
);
stub_class!(
    "NSGraphicsContext",
    NSGRAPHICSCONTEXT_CLASS,
    NSGRAPHICSCONTEXT_META,
    NSGRAPHICSCONTEXT_RO,
    NSGRAPHICSCONTEXT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_class!(
    "NSBitmapImageRep",
    NSBITMAPIMAGEREP_CLASS,
    NSBITMAPIMAGEREP_META,
    NSBITMAPIMAGEREP_RO,
    NSBITMAPIMAGEREP_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_class!(
    "NSImage",
    NSIMAGE_CLASS,
    NSIMAGE_META,
    NSIMAGE_RO,
    NSIMAGE_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
define_class!(
    "NSWorkspace",
    NSWORKSPACE_CLASS,
    NSWORKSPACE_META,
    NSWORKSPACE_RO,
    NSWORKSPACE_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    core::ptr::null(),
    &raw const NSWS_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSRunningApplication",
    NSRUNNINGAPPLICATION_CLASS,
    NSRUNNINGAPPLICATION_META,
    NSRUNNINGAPPLICATION_RO,
    NSRUNNINGAPPLICATION_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const NSRA_INST_METHODS.0 as *const u8,
    &raw const NSRA_CLS_METHODS.0 as *const u8
);
stub_class!(
    "NSAlert",
    NSALERT_CLASS,
    NSALERT_META,
    NSALERT_RO,
    NSALERT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_class!(
    "NSAnimation",
    NSANIMATION_CLASS,
    NSANIMATION_META,
    NSANIMATION_RO,
    NSANIMATION_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_class!(
    "NSAnimationContext",
    NSANIMATIONCONTEXT_CLASS,
    NSANIMATIONCONTEXT_META,
    NSANIMATIONCONTEXT_RO,
    NSANIMATIONCONTEXT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_class!(
    "NSTrackingArea",
    NSTRACKINGAREA_CLASS,
    NSTRACKINGAREA_META,
    NSTRACKINGAREA_RO,
    NSTRACKINGAREA_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);
stub_class!(
    "NSViewController",
    NSVIEWCONTROLLER_CLASS,
    NSVIEWCONTROLLER_META,
    NSVIEWCONTROLLER_RO,
    NSVIEWCONTROLLER_META_RO,
    &raw const NSRESPONDER_CLASS.0,
    &raw const NSRESPONDER_META.0
);
stub_class!(
    "NSWindowController",
    NSWINDOWCONTROLLER_CLASS,
    NSWINDOWCONTROLLER_META,
    NSWINDOWCONTROLLER_RO,
    NSWINDOWCONTROLLER_META_RO,
    &raw const NSRESPONDER_CLASS.0,
    &raw const NSRESPONDER_META.0
);
stub_class!(
    "NSPopover",
    NSPOPOVER_CLASS,
    NSPOPOVER_META,
    NSPOPOVER_RO,
    NSPOPOVER_META_RO,
    &raw const NSRESPONDER_CLASS.0,
    &raw const NSRESPONDER_META.0
);
stub_class!(
    "NSToolbar",
    NSTOOLBAR_CLASS,
    NSTOOLBAR_META,
    NSTOOLBAR_RO,
    NSTOOLBAR_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT
);

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static CLASS_LIST: Shared<[*const ClassObj; 42]> = Shared([
    &raw const NSRESPONDER_CLASS.0,
    &raw const NSAPPLICATION_CLASS.0,
    &raw const NSSCREEN_CLASS.0,
    &raw const NSWINDOW_CLASS.0,
    &raw const NSPANEL_CLASS.0,
    &raw const NSSAVEPANEL_CLASS.0,
    &raw const NSOPENPANEL_CLASS.0,
    &raw const NSVIEW_CLASS.0,
    &raw const NSCONTROL_CLASS.0,
    &raw const NSBUTTON_CLASS.0,
    &raw const NSPOPUPBUTTON_CLASS.0,
    &raw const NSTEXTFIELD_CLASS.0,
    &raw const NSIMAGEVIEW_CLASS.0,
    &raw const NSSCROLLER_CLASS.0,
    &raw const NSVISUALEFFECTVIEW_CLASS.0,
    &raw const NSCELL_CLASS.0,
    &raw const NSPOPUPBUTTONCELL_CLASS.0,
    &raw const NSCOLOR_CLASS.0,
    &raw const NSCOLORSPACE_CLASS.0,
    &raw const NSFONT_CLASS.0,
    &raw const NSFONTDESCRIPTOR_CLASS.0,
    &raw const NSFONTMANAGER_CLASS.0,
    &raw const NSAPPEARANCE_CLASS.0,
    &raw const NSEVENT_CLASS.0,
    &raw const NSMENU_CLASS.0,
    &raw const NSMENUITEM_CLASS.0,
    &raw const NSPASTEBOARD_CLASS.0,
    &raw const NSPASTEBOARDITEM_CLASS.0,
    &raw const NSCURSOR_CLASS.0,
    &raw const NSGRAPHICSCONTEXT_CLASS.0,
    &raw const NSBITMAPIMAGEREP_CLASS.0,
    &raw const NSIMAGE_CLASS.0,
    &raw const NSWORKSPACE_CLASS.0,
    &raw const NSRUNNINGAPPLICATION_CLASS.0,
    &raw const NSALERT_CLASS.0,
    &raw const NSANIMATION_CLASS.0,
    &raw const NSANIMATIONCONTEXT_CLASS.0,
    &raw const NSTRACKINGAREA_CLASS.0,
    &raw const NSVIEWCONTROLLER_CLASS.0,
    &raw const NSWINDOWCONTROLLER_CLASS.0,
    &raw const NSPOPOVER_CLASS.0,
    &raw const NSTOOLBAR_CLASS.0,
]);
