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
mod color;
mod extra;
mod glass;
mod menu;
mod ui;
mod ws_transport;

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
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
use poly_appkit::font::{
    FONT_WEIGHT_BLACK, FONT_WEIGHT_BOLD, FONT_WEIGHT_HEAVY, FONT_WEIGHT_LIGHT, FONT_WEIGHT_MEDIUM, FONT_WEIGHT_REGULAR,
    FONT_WEIGHT_SEMIBOLD, FONT_WEIGHT_THIN, FONT_WEIGHT_ULTRA_LIGHT,
};
use poly_appkit::geometry::{Point, Rect, Size};
use poly_appkit::kill_ring::KillRing;
use poly_appkit::screen::{CALIBRATED_RGB_COLOR_SPACE, Screen};
use poly_appkit::view::{ViewId, ViewTree};
use poly_appkit::window::{
    BackingStoreType, Window, WindowId, WindowOrderingMode, WindowStyleMask, content_rect_for_frame_rect,
    frame_rect_for_content_rect,
};
use poly_appkit::window_server::{
    BackingStore, BridgeNotification, PixelFormat, WindowServerBridge, WsGlassRegion, WsGlassStyle,
};
use ws_transport::UnixWsTransport;

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn calloc(n: usize, size: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
    fn dlsym(handle: *mut c_void, symbol: *const u8) -> *mut c_void;
    fn _NSGetExecutablePath(buf: *mut u8, size: *mut u32) -> i32;
    fn usleep(usec: u32) -> i32;
    fn class_createInstance(cls: u64, extra_bytes: usize) -> u64;
    fn objc_getClass(name: *const u8) -> u64;
    fn sel_registerName(name: *const u8) -> u64;
    fn objc_msgSend(obj: u64, sel: u64) -> u64;
    fn objc_retain(obj: u64) -> u64;
    fn objc_release(obj: u64);
    fn CFAbsoluteTimeGetCurrent() -> f64;
    fn CFRunLoopGetMain() -> *const c_void;
    fn CFRunLoopStop(rl: *const c_void);
    fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, return_after_source_handled: u8) -> i32;
    static kCFRunLoopDefaultMode: *const c_void;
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
        pub(crate) static $data_sym: CFConstStr = CFConstStr {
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
pub extern "C" fn NSRectFill(rect: Rect) {
    let cg = ui::current_cg_context();
    if cg.is_null() {
        return;
    }
    let (r, g, b, a) = color::current_fill_rgba();
    let set_fn = cached_cg_sym(&CG_SET_FILL_FN, b"CGContextSetRGBFillColor\0");
    let fill_fn = cached_cg_sym(&CG_FILL_RECT_FN, b"CGContextFillRect\0");
    if set_fn != 0 && fill_fn != 0 {
        // SAFETY: CoreGraphics `CGContextSetRGBFillColor` and `CGContextFillRect` match these exact C ABIs.
        unsafe {
            let f_set: extern "C" fn(*const c_void, f64, f64, f64, f64) = core::mem::transmute(set_fn);
            let f_fill: extern "C" fn(*const c_void, Rect) = core::mem::transmute(fill_fn);
            f_set(cg, r, g, b, a);
            f_fill(cg, rect);
        }
    }
}

const RTLD_DEFAULT: *mut c_void = (-2isize) as *mut c_void;
static CG_SET_FILL_FN: AtomicUsize = AtomicUsize::new(0);
static CG_FILL_RECT_FN: AtomicUsize = AtomicUsize::new(0);
static CG_CS_RGB_FN: AtomicUsize = AtomicUsize::new(0);
static CG_CS_REL_FN: AtomicUsize = AtomicUsize::new(0);
static CG_BMP_CREATE_FN: AtomicUsize = AtomicUsize::new(0);
static CG_SCALE_CTM_FN: AtomicUsize = AtomicUsize::new(0);
static CG_TRANS_CTM_FN: AtomicUsize = AtomicUsize::new(0);
static CG_SAVE_FN: AtomicUsize = AtomicUsize::new(0);
static CG_RESTORE_FN: AtomicUsize = AtomicUsize::new(0);
static CG_CTX_REL_FN: AtomicUsize = AtomicUsize::new(0);

fn cached_cg_sym(slot: &AtomicUsize, name: &[u8]) -> usize {
    let cur = slot.load(Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    // SAFETY: `name` is NUL-terminated; `RTLD_DEFAULT` looks up symbols in loaded CoreGraphics.
    let ptr = unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) as usize };
    if ptr != 0 {
        slot.store(ptr, Ordering::Release);
    }
    ptr
}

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
    transport: UnixWsTransport,
    last_pump_flush: f64,
    events: BTreeMap<u64, Event>,
    current_event_obj: u64,
    views: ViewTree,
    obj_to_view: BTreeMap<u64, ViewId>,
    colors: BTreeMap<u64, Color>,
    fonts: BTreeMap<u64, poly_appkit::font::Font>,
    font_descriptors: BTreeMap<u64, color::FontDesc>,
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

fn is_bundled_gui_app() -> bool {
    let mut buf = [0u8; 512];
    let mut len = buf.len() as u32;
    // SAFETY: `_NSGetExecutablePath` writes a NUL-terminated path into `buf` up to `len`.
    if unsafe { _NSGetExecutablePath(buf.as_mut_ptr(), &raw mut len) } != 0 {
        return false;
    }
    let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let Ok(path) = core::str::from_utf8(&buf[..nul]) else {
        return false;
    };
    path.contains(".app/Contents/MacOS/")
}

pub(crate) fn lock() -> Guard {
    while LOCKED.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: lock held.
    unsafe {
        let s = &mut *STATE.0.get();
        if s.is_none() {
            let mut app = Application::new();
            if is_bundled_gui_app() {
                // Bundled `.app` GUI apps default to Regular activation policy on macOS
                // (unbundled CLI tools remain Prohibited until they opt in).
                app.activation_policy = poly_appkit::application::ActivationPolicy::Regular;
            }
            *s = Some(AppKitState {
                app,
                appearances: AppearanceStore::new(),
                appearance_objs: BTreeMap::new(),
                main_screen: Screen::main_default(),
                main_screen_obj: 0,
                next_window_num: 1,
                obj_to_window: BTreeMap::new(),
                windows: BTreeMap::new(),
                backings: BTreeMap::new(),
                bridge: WindowServerBridge::new(),
                transport: UnixWsTransport::new(),
                last_pump_flush: 0.0,
                events: BTreeMap::new(),
                current_event_obj: 0,
                views: ViewTree::new(),
                obj_to_view: BTreeMap::new(),
                colors: BTreeMap::new(),
                fonts: BTreeMap::new(),
                font_descriptors: BTreeMap::new(),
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

fn is_macos_fullsize_titled(mask: WindowStyleMask) -> bool {
    mask.contains(WindowStyleMask::TITLED) && mask.contains(WindowStyleMask::FULL_SIZE_CONTENT_VIEW)
}

fn alloc_backing_for(w: &Window) -> Option<BackingStore> {
    let cr = w.content_rect_for_frame_rect(w.frame);
    let scale = w.backing_scale_factor().max(1.0);
    let pw = ((cr.size.width * scale) as u32).clamp(1, 2560);
    let ph = ((cr.size.height * scale) as u32).clamp(1, 2048);
    let fmt =
        if w.opaque && !is_macos_fullsize_titled(w.style_mask) { PixelFormat::Bgrx8888 } else { PixelFormat::Bgra8888 };
    BackingStore::new(pw, ph, fmt)
}

fn apply_bridge_notes(st: &mut AppKitState, notes: Vec<BridgeNotification>) -> Vec<(u64, bool)> {
    let mut focus_changes = Vec::new();
    for note in notes {
        match note {
            BridgeNotification::Connected { width, height, scale } => {
                let w = f64::from(width.max(1));
                let h = f64::from(height.max(1));
                st.main_screen.frame = Rect::new(0.0, 0.0, w, h);
                st.main_screen.visible_frame = Rect::new(0.0, 0.0, w, (h - 24.0).max(1.0));
                st.main_screen.backing_scale_factor = f64::from(scale.max(1));
            }
            BridgeNotification::BufferReleased { buffer } => {
                st.transport.release_buffer(buffer);
            }
            BridgeNotification::Resized { window, .. } => {
                if let Some(w) = st.windows.get(&window)
                    && let Some(buf) = alloc_backing_for(w)
                {
                    st.backings.insert(window, buf);
                }
            }
            BridgeNotification::FocusChanged { window, focused } => {
                if let Some((&obj, _)) = st.obj_to_window.iter().find(|&(_, &wid)| wid == window) {
                    focus_changes.push((obj, focused));
                }
            }
            _ => {}
        }
    }
    focus_changes
}

fn dispatch_focus_notifications(changes: Vec<(u64, bool)>) {
    for (win_obj, focused) in changes {
        if focused {
            notify_window(win_obj, &raw const DATA_N_WIN_BECOME_KEY, b"windowDidBecomeKey:\0");
        } else {
            notify_window(win_obj, &raw const DATA_N_WIN_RESIGN_KEY, b"windowDidResignKey:\0");
        }
    }
}

fn ensure_ws_connected(st: &mut AppKitState) {
    let was_connected = st.transport.is_connected();
    if st.transport.try_connect() {
        let pid = st.transport.pid();
        st.bridge.connect(pid, &mut st.transport);
        if !was_connected {
            // Briefly wait for the compositor's `Welcome` record so `NSScreen.mainScreen`
            // and initial window coordinates use the real output size and scale.
            for _ in 0..200 {
                let notes = st.bridge.poll_events(&mut st.app, &mut st.windows, &mut st.transport);
                let got_welcome = notes.iter().any(|n| matches!(n, BridgeNotification::Connected { .. }));
                apply_bridge_notes(st, notes);
                if got_welcome {
                    break;
                }
                // SAFETY: brief 5ms sleep awaiting immediate compositor Welcome reply.
                unsafe { usleep(5_000) };
            }
        }
    }
}

pub(crate) fn on_window_title_changed(win_obj: u64, title_obj: u64) {
    let title = ax::cfstring_to_rust(title_obj as *const c_void).unwrap_or_default();
    let mut st = lock();
    let st = &mut *st;
    ensure_ws_connected(st);
    if let Some(&id) = st.obj_to_window.get(&win_obj)
        && let Some(w) = st.windows.get_mut(&id)
    {
        w.title = title;
        st.bridge.update_title(w, &mut st.transport);
    }
}

fn rgba_to_argb_premul(r: f64, g: f64, b: f64, a: f64, force_opaque: bool) -> u32 {
    let a = if force_opaque { 1.0 } else { a.clamp(0.0, 1.0) };
    let pr = (r.clamp(0.0, 1.0) * a * 255.0 + 0.5) as u32;
    let pg = (g.clamp(0.0, 1.0) * a * 255.0 + 0.5) as u32;
    let pb = (b.clamp(0.0, 1.0) * a * 255.0 + 0.5) as u32;
    let pa = (a * 255.0 + 0.5) as u32;
    ((pa & 0xff) << 24) | ((pr & 0xff) << 16) | ((pg & 0xff) << 8) | (pb & 0xff)
}

#[allow(clippy::too_many_arguments)]
fn render_view_tree(
    view_obj: u64,
    cg_ctx: *const c_void,
    backing: &mut BackingStore,
    parent_bl_origin: Point,
    content_size: Size,
    scale: f64,
    active: bool,
    dark: bool,
    depth: usize,
) {
    if view_obj == 0 || depth >= 32 {
        return;
    }
    if view_is_hidden(view_obj, 0) != 0 {
        return;
    }
    let frame = view_frame(view_obj, 0);
    let mut bounds = view_bounds(view_obj, 0);
    let layer = ui::view_layer_opt(view_obj);
    let subs = ui::view_subviews_vec(view_obj);
    if depth == 0 && (bounds.size.width <= 0.0 || bounds.size.height <= 0.0) {
        bounds = Rect::new(0.0, 0.0, content_size.width, content_size.height);
    }
    let abs_bl = if depth == 0 {
        Point::ZERO
    } else {
        Point::new(parent_bl_origin.x + frame.origin.x, parent_bl_origin.y + frame.origin.y)
    };
    let save_fn = cached_cg_sym(&CG_SAVE_FN, b"CGContextSaveGState\0");
    let rest_fn = cached_cg_sym(&CG_RESTORE_FN, b"CGContextRestoreGState\0");
    let trans_fn = cached_cg_sym(&CG_TRANS_CTM_FN, b"CGContextTranslateCTM\0");

    // If this view is a behind-window glass/vibrancy view, punch a transparent
    // rounded-rect hole in `backing` before drawing its subviews so the
    // compositor's live Liquid Glass shines cleanly underneath its foreground.
    if glass::is_behind_window_glass_view(view_obj) {
        let mut regs = glass::collect_window_glass_regions(view_obj, content_size, active, dark);
        if let Some(mut r) = regs.drain(..).next() {
            let h = frame.size.height.max(0.0);
            r.x = abs_bl.x as i32;
            r.y = (content_size.height - (abs_bl.y + h)).max(0.0) as i32;
            glass::punch_glass_hole(backing, &r, scale);
        }
    }

    // SAFETY: invoke CoreGraphics CTM save/translate and ObjC `drawRect:` / `renderInContext:`.
    unsafe {
        if save_fn != 0 {
            let f_save: extern "C" fn(*const c_void) = core::mem::transmute(save_fn);
            f_save(cg_ctx);
        }
        if depth > 0 && trans_fn != 0 && (frame.origin.x != 0.0 || frame.origin.y != 0.0) {
            let f_trans: extern "C" fn(*const c_void, f64, f64) = core::mem::transmute(trans_fn);
            f_trans(cg_ctx, frame.origin.x, frame.origin.y);
        }

        if layer != 0 {
            let sel_render = sel_registerName(c"renderInContext:".as_ptr().cast());
            let f_render: extern "C" fn(u64, u64, *const c_void) = core::mem::transmute(objc_msgSend as *const ());
            f_render(layer, sel_render, cg_ctx);
        } else {
            let sel_draw = sel_registerName(c"drawRect:".as_ptr().cast());
            let f_draw: extern "C" fn(u64, u64, Rect) = core::mem::transmute(objc_msgSend as *const ());
            f_draw(view_obj, sel_draw, bounds);
        }
    }

    for sub in subs {
        render_view_tree(sub, cg_ctx, backing, abs_bl, content_size, scale, active, dark, depth + 1);
    }

    if rest_fn != 0 {
        // SAFETY: balanced with `CGContextSaveGState` above.
        unsafe {
            let f_rest: extern "C" fn(*const c_void) = core::mem::transmute(rest_fn);
            f_rest(cg_ctx);
        }
    }
}

static RENDERING_WINDOW: AtomicBool = AtomicBool::new(false);

struct RenderGuard;
impl Drop for RenderGuard {
    fn drop(&mut self) {
        RENDERING_WINDOW.store(false, Ordering::Release);
    }
}

pub(crate) fn sqrt_f64(x: f64) -> f64 {
    if x <= 0.0 || !x.is_finite() {
        return 0.0;
    }
    let mut g = if x >= 1.0 { x * 0.5 } else { 1.0 };
    for _ in 0..8 {
        g = 0.5 * (g + x / g);
    }
    g
}

fn blend_premul_pixel(dst: [u8; 4], sr: f64, sg: f64, sb: f64, sa: f64) -> [u8; 4] {
    let sa = sa.clamp(0.0, 1.0);
    let inv = 1.0 - sa;
    let b = (sb * sa + f64::from(dst[0]) * inv + 0.5).clamp(0.0, 255.0) as u8;
    let g = (sg * sa + f64::from(dst[1]) * inv + 0.5).clamp(0.0, 255.0) as u8;
    let r = (sr * sa + f64::from(dst[2]) * inv + 0.5).clamp(0.0, 255.0) as u8;
    let a = (255.0 * sa + f64::from(dst[3]) * inv + 0.5).clamp(0.0, 255.0) as u8;
    [b, g, r, a]
}

fn draw_traffic_light(
    backing: &mut BackingStore,
    cx: f64,
    cy: f64,
    radius: f64,
    fill: (f64, f64, f64),
    stroke: (f64, f64, f64),
) {
    let w = backing.width as usize;
    let h = backing.height as usize;
    let stride = backing.stride as usize;
    let x0 = ((cx - radius - 1.5).max(0.0) as usize).min(w);
    let y0 = ((cy - radius - 1.5).max(0.0) as usize).min(h);
    let x1 = ((cx + radius + 2.0).max(0.0) as usize).min(w);
    let y1 = ((cy + radius + 2.0).max(0.0) as usize).min(h);
    let inner_r = (radius - 0.85).max(0.5);
    for py in y0..y1 {
        let dy = (py as f64 + 0.5) - cy;
        let row = py * stride;
        for px in x0..x1 {
            let dx = (px as f64 + 0.5) - cx;
            let dist = sqrt_f64(dx * dx + dy * dy);
            let outer_cov = (radius + 0.5 - dist).clamp(0.0, 1.0);
            if outer_cov <= 0.0 {
                continue;
            }
            let inner_t = (inner_r + 0.5 - dist).clamp(0.0, 1.0);
            let r = stroke.0 + (fill.0 - stroke.0) * inner_t;
            let g = stroke.1 + (fill.1 - stroke.1) * inner_t;
            let b = stroke.2 + (fill.2 - stroke.2) * inner_t;
            let off = row + px * 4;
            let dst = [backing.pixels[off], backing.pixels[off + 1], backing.pixels[off + 2], backing.pixels[off + 3]];
            let out = blend_premul_pixel(dst, r, g, b, outer_cov);
            backing.pixels[off..off + 4].copy_from_slice(&out);
        }
    }
}

/// Sample a top-down pixel `(x, y)` from `backing` as `(r, g, b, a)`.
fn sample_rgba(backing: &BackingStore, x: usize, y: usize) -> Option<(u8, u8, u8, u8)> {
    if x >= backing.width as usize || y >= backing.height as usize {
        return None;
    }
    let off = y * backing.stride as usize + x * 4;
    if off + 4 > backing.pixels.len() {
        return None;
    }
    Some((backing.pixels[off + 2], backing.pixels[off + 1], backing.pixels[off], backing.pixels[off + 3]))
}

/// Detect an opaque uniform tab-strip/titlebar frame fill in a full-size-content
/// macOS window (such as Chrome's `#D3E3FD` / `#DEE1E6` tab-strip background) and
/// soften only matching frame-fill pixels to translucent glaze so the compositor's
/// live behind-window Liquid Glass shines cleanly through while keeping active
/// tabs, text, favicons, and controls 100% opaque and crisp.
fn apply_titlebar_glass_translucency(backing: &mut BackingStore, titlebar_h: usize, scale: f64) {
    let w = backing.width as usize;
    let h = backing.height as usize;
    let tb_h = titlebar_h.min(h);
    if w < 160 || tb_h < 16 {
        return;
    }
    let s = scale.clamp(1.0, 4.0);
    let sy_top = ((6.0 * s) as usize).min(tb_h - 1);
    let sy_mid = ((16.0 * s) as usize).min(tb_h - 1);
    let probes = [
        sample_rgba(backing, ((12.0 * s) as usize).min(w - 1), sy_top),
        sample_rgba(backing, (w / 2).min(w - 1), sy_top),
        sample_rgba(backing, (w * 3 / 4).min(w - 1), sy_top),
        sample_rgba(backing, w.saturating_sub((24.0 * s) as usize).max(1), sy_mid),
    ];

    let close = |a: (u8, u8, u8, u8), b: (u8, u8, u8, u8)| -> bool {
        a.3 >= 250 && b.3 >= 250 && a.0.abs_diff(b.0) <= 6 && a.1.abs_diff(b.1) <= 6 && a.2.abs_diff(b.2) <= 6
    };
    let mut frame_rgb: Option<(u8, u8, u8)> = None;
    'outer: for i in 0..probes.len() {
        if let Some(a) = probes[i] {
            for p_b in probes.iter().skip(i + 1) {
                if let Some(b) = *p_b
                    && close(a, b)
                {
                    frame_rgb = Some((
                        ((u16::from(a.0) + u16::from(b.0)) / 2) as u8,
                        ((u16::from(a.1) + u16::from(b.1)) / 2) as u8,
                        ((u16::from(a.2) + u16::from(b.2)) / 2) as u8,
                    ));
                    break 'outer;
                }
            }
        }
    }
    let Some((fr, fg, fb)) = frame_rgb else {
        return;
    };

    let stride = backing.stride as usize;
    // Target subtle premultiplied glaze alpha for matching titlebar background pixels.
    const GLAZE_ALPHA: f64 = 0.16;
    for py in 0..tb_h {
        let row = py * stride;
        for px in 0..w {
            let off = row + px * 4;
            let a = backing.pixels[off + 3];
            if a < 245 {
                continue;
            }
            let b = backing.pixels[off];
            let g = backing.pixels[off + 1];
            let r = backing.pixels[off + 2];
            let diff = r.abs_diff(fr).max(g.abs_diff(fg)).max(b.abs_diff(fb));
            if diff >= 22 {
                continue;
            }
            let new_a = if diff <= 10 {
                GLAZE_ALPHA
            } else {
                let t = f64::from(diff - 10) / 12.0;
                GLAZE_ALPHA + (1.0 - GLAZE_ALPHA) * t
            };
            let pr = (f64::from(r) * new_a + 0.5).clamp(0.0, 255.0) as u8;
            let pg = (f64::from(g) * new_a + 0.5).clamp(0.0, 255.0) as u8;
            let pb = (f64::from(b) * new_a + 0.5).clamp(0.0, 255.0) as u8;
            let pa = (255.0 * new_a + 0.5).clamp(0.0, 255.0) as u8;
            backing.pixels[off..off + 4].copy_from_slice(&[pb, pg, pr, pa]);
        }
    }
}

/// Draw native macOS `NSThemeFrame` window controls (close/minimize/zoom traffic
/// lights), live Liquid Glass titlebar translucency, and 14pt Tahoe rounded
/// corners + hairline border for titled `NSWindowStyleMaskFullSizeContentView`
/// windows.
fn draw_macos_fullsize_window_chrome(
    backing: &mut BackingStore,
    style_mask: WindowStyleMask,
    scale: f64,
    active: bool,
) {
    let w = backing.width as usize;
    let h = backing.height as usize;
    if w < 80 || h < 40 {
        return;
    }

    let s = scale.clamp(1.0, 4.0);
    let tb_h = ((40.0 * s) as usize).min(h);
    apply_titlebar_glass_translucency(backing, tb_h, s);

    // 1. Traffic lights centered in macOS's 40pt unified titlebar/tab strip
    //    (measured Chrome 157 on macOS 27.2.1: Ø=13–14pt at x=19, 42.5, 65.5, cy=19.5).
    let r = 6.5 * s;
    let cy = 19.5 * s;
    let inactive = ((209.0, 209.0, 214.0), (185.0, 185.0, 190.0));
    let buttons = [
        (19.0 * s, style_mask.contains(WindowStyleMask::CLOSABLE), ((255.0, 95.0, 87.0), (224.0, 68.0, 62.0))),
        (42.5 * s, style_mask.contains(WindowStyleMask::MINIATURIZABLE), ((254.0, 188.0, 46.0), (216.0, 158.0, 36.0))),
        (65.5 * s, style_mask.contains(WindowStyleMask::RESIZABLE), ((40.0, 200.0, 64.0), (26.0, 171.0, 41.0))),
    ];
    for (cx, enabled, colors) in buttons {
        let (fill, stroke) = if active && enabled { colors } else { inactive };
        draw_traffic_light(backing, cx, cy, r, fill, stroke);
    }

    // 2. 16pt Tahoe concentric rounded corners + crisp hairline border (measured on Chrome 157).
    let corner_r = (16.0 * s).min(0.5 * (w.min(h) as f64));
    let hw = w as f64 * 0.5;
    let hh = h as f64 * 0.5;
    let stride = backing.stride as usize;
    let corner_px = (corner_r as usize + 3).min(w / 2).min(h / 2);

    for py in 0..h {
        let near_v = py < corner_px || py + corner_px >= h;
        let in_titlebar = py < tb_h;
        let row = py * stride;
        let y_c = py as f64 + 0.5;
        let qy = (y_c - hh).abs() - (hh - corner_r);
        let oy = qy.max(0.0);

        let mut apply_px = |px: usize| {
            let x_c = px as f64 + 0.5;
            let qx = (x_c - hw).abs() - (hw - corner_r);
            let ox = qx.max(0.0);
            let dist = sqrt_f64(ox * ox + oy * oy) + qx.max(qy).min(0.0) - corner_r;
            let off = row + px * 4;
            if dist >= 0.5 {
                backing.pixels[off..off + 4].copy_from_slice(&[0, 0, 0, 0]);
                return;
            }
            let mut p =
                [backing.pixels[off], backing.pixels[off + 1], backing.pixels[off + 2], backing.pixels[off + 3]];
            // Leave the glass titlebar's luminous specular rim to the compositor; apply a crisp
            // hairline border around the opaque lower window body.
            if !in_titlebar && dist >= -1.1 {
                let border_a = if active { 0.14 } else { 0.10 };
                p = blend_premul_pixel(p, 0.0, 0.0, 0.0, border_a);
            }
            if dist > -0.5 {
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                for ch in &mut p {
                    *ch = (f64::from(*ch) * cov + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
            backing.pixels[off..off + 4].copy_from_slice(&p);
        };

        if near_v {
            for px in 0..w {
                apply_px(px);
            }
        } else {
            for px in 0..2.min(w) {
                apply_px(px);
            }
            for px in w.saturating_sub(2)..w {
                apply_px(px);
            }
        }
    }
}

fn render_and_flush_window(win_obj: u64) {
    if win_obj == 0 {
        return;
    }
    if RENDERING_WINDOW.compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed).is_err() {
        return;
    }
    let _guard = RenderGuard;

    let content_view = ui::window_content_view_opt(win_obj);

    let (id, cw, ch, scale, opaque, style_mask, active) = {
        let mut st = lock();
        let st = &mut *st;
        ensure_ws_connected(st);
        if !st.transport.is_connected() {
            return;
        }
        let Some(&id) = st.obj_to_window.get(&win_obj) else { return };
        let Some(w) = st.windows.get(&id) else { return };
        let cr = w.content_rect_for_frame_rect(w.frame);
        let scale = w.backing_scale_factor().max(1.0);
        (id, cr.size.width.max(1.0), cr.size.height.max(1.0), scale, w.opaque, w.style_mask, w.key || w.main)
    };

    let mut glass_regions = glass::collect_window_glass_regions(content_view, Size::new(cw, ch), active, false);
    if is_macos_fullsize_titled(style_mask) {
        let has_titlebar_glass =
            glass_regions.iter().any(|r| r.y <= 4 && r.height >= 28 && r.width >= ((cw as u32) / 2));
        if !has_titlebar_glass {
            glass_regions.insert(
                0,
                WsGlassRegion::preset(0, 0, (cw + 0.5) as u32, 40.min(ch as u32), WsGlassStyle::Titlebar, 16, false),
            );
        }
    }
    let has_glass = !glass_regions.is_empty();

    let mut backing = {
        let mut st = lock();
        let pw = ((cw * scale) as u32).clamp(1, 2560);
        let ph = ((ch * scale) as u32).clamp(1, 2048);
        let fmt = if opaque && !has_glass && !is_macos_fullsize_titled(style_mask) {
            PixelFormat::Bgrx8888
        } else {
            PixelFormat::Bgra8888
        };
        let existing = st.backings.remove(&id);
        match existing {
            Some(b) if b.width == pw && b.height == ph && b.format == fmt => b,
            _ => match BackingStore::new(pw, ph, fmt) {
                Some(b) => b,
                None => return,
            },
        }
    };

    // Paint window background color (preserving alpha for transparent / glass windows) before
    // running `drawRect:` and `CALayer` compositing.
    let force_opaque = opaque && !has_glass && !is_macos_fullsize_titled(style_mask);
    let bg_argb = if let Some(c_obj) = ui::window_bg_color_obj(win_obj) {
        let (r, g, b, a) = color::color_rgba_of(c_obj);
        rgba_to_argb_premul(r, g, b, a, force_opaque)
    } else if !opaque {
        0x0000_0000
    } else {
        0xFFF6_F6F6 // Aqua light window background
    };
    backing.clear(bg_argb);

    let cs_fn = cached_cg_sym(&CG_CS_RGB_FN, b"CGColorSpaceCreateDeviceRGB\0");
    let cs_rel_fn = cached_cg_sym(&CG_CS_REL_FN, b"CGColorSpaceRelease\0");
    let bmp_fn = cached_cg_sym(&CG_BMP_CREATE_FN, b"CGBitmapContextCreate\0");
    let scale_fn = cached_cg_sym(&CG_SCALE_CTM_FN, b"CGContextScaleCTM\0");
    let ctx_rel_fn = cached_cg_sym(&CG_CTX_REL_FN, b"CGContextRelease\0");

    if cs_fn != 0 && bmp_fn != 0 {
        // SAFETY: create a `CGBitmapContext` over `backing.pixels` (kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little = 0x2002).
        let (cs, cg_ctx) = unsafe {
            let mk_cs: extern "C" fn() -> *mut c_void = core::mem::transmute(cs_fn);
            let mk_bmp: extern "C" fn(*mut c_void, usize, usize, usize, usize, *mut c_void, u32) -> *mut c_void =
                core::mem::transmute(bmp_fn);
            let cs = mk_cs();
            let ctx = mk_bmp(
                backing.pixels.as_mut_ptr().cast(),
                backing.width as usize,
                backing.height as usize,
                8,
                backing.stride as usize,
                cs,
                0x2002,
            );
            if !ctx.is_null() && scale_fn != 0 && (scale - 1.0).abs() > 0.001 {
                let f_scale: extern "C" fn(*const c_void, f64, f64) = core::mem::transmute(scale_fn);
                f_scale(ctx.cast_const(), scale, scale);
            }
            (cs, ctx)
        };

        if !cg_ctx.is_null() {
            let (gfx_obj, prev_gfx) = ui::push_cg_context(cg_ctx.cast_const(), false);
            if content_view != 0 {
                render_view_tree(
                    content_view,
                    cg_ctx.cast_const(),
                    &mut backing,
                    Point::ZERO,
                    Size::new(cw, ch),
                    scale,
                    active,
                    false,
                    0,
                );
            }
            ui::pop_cg_context(gfx_obj, prev_gfx);
            if ctx_rel_fn != 0 {
                // SAFETY: release `CGBitmapContext` created above.
                unsafe {
                    let f_rel: extern "C" fn(*mut c_void) = core::mem::transmute(ctx_rel_fn);
                    f_rel(cg_ctx);
                }
            }
        }
        if !cs.is_null() && cs_rel_fn != 0 {
            // SAFETY: release `CGColorSpace` created above.
            unsafe {
                let f_rel: extern "C" fn(*mut c_void) = core::mem::transmute(cs_rel_fn);
                f_rel(cs);
            }
        }
    }

    if is_macos_fullsize_titled(style_mask) {
        draw_macos_fullsize_window_chrome(&mut backing, style_mask, scale, active);
    }

    let mut st = lock();
    let st = &mut *st;
    st.backings.insert(id, backing);
    st.bridge.set_glass_regions(id, &glass_regions, &mut st.transport);
    if let (Some(w), Some(buf)) = (st.windows.get(&id), st.backings.get(&id)) {
        st.bridge.flush_window(w, buf, None, &mut st.transport);
    }
}

fn flush_ca_transactions() {
    // SAFETY: invoke `+[CATransaction flush]` on main run loop turn so registered
    // Core Animation commit handlers (e.g. `CATransactionCoordinator`) fire promptly.
    unsafe {
        let cls = objc_getClass(c"CATransaction".as_ptr().cast());
        if cls != 0 {
            objc_msgSend(cls, sel_registerName(c"flush".as_ptr().cast()));
        }
    }
}

fn pump_bridge_and_flush() {
    flush_ca_transactions();
    let (focus_changes, visible_wins): (Vec<(u64, bool)>, Vec<u64>) = {
        let mut st = lock();
        let st = &mut *st;
        ensure_ws_connected(st);
        let notes = st.bridge.poll_events(&mut st.app, &mut st.windows, &mut st.transport);
        let focus_changes = apply_bridge_notes(st, notes);
        if !st.transport.is_connected() {
            return;
        }
        // SAFETY: plain CoreFoundation monotonic wall clock query.
        let now = unsafe { CFAbsoluteTimeGetCurrent() };
        let should_flush = !focus_changes.is_empty() || now - st.last_pump_flush >= 0.25;
        let wins = if should_flush {
            st.last_pump_flush = now;
            st.obj_to_window
                .iter()
                .filter_map(|(&obj, &id)| st.windows.get(&id).and_then(|w| w.visible.then_some(obj)))
                .collect()
        } else {
            Vec::new()
        };
        (focus_changes, wins)
    };

    dispatch_focus_notifications(focus_changes);
    for win_obj in visible_wins {
        render_and_flush_window(win_obj);
    }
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

static APP_DELEGATE: AtomicU64 = AtomicU64::new(0);
static APP_MAIN_MENU: AtomicU64 = AtomicU64::new(0);

// NSApplication
extern "C" fn app_shared(cls: u64, _cmd: u64) -> u64 {
    let existing = NSApp.load(Ordering::Acquire);
    if existing != 0 {
        return existing;
    }
    let target_cls = if cls != 0 { cls } else { (&raw const NSAPPLICATION_CLASS.0) as u64 };
    // SAFETY: allocate instance of the requested `NSApplication` (or subclass) with full ivar size.
    let obj = unsafe { class_createInstance(target_cls, 0) };
    if obj == 0 {
        return 0;
    }
    NSApp.store(obj, Ordering::Release);
    // SAFETY: invoke `-init` on the freshly allocated application instance.
    let inited = unsafe { objc_msgSend(obj, sel_registerName(c"init".as_ptr().cast())) };
    let final_obj = if inited != 0 { inited } else { obj };
    NSApp.store(final_obj, Ordering::Release);
    final_obj
}
extern "C" fn app_delegate(_this: u64, _cmd: u64) -> u64 {
    APP_DELEGATE.load(Ordering::Acquire)
}
extern "C" fn app_set_delegate(_this: u64, _cmd: u64, delegate: u64) {
    APP_DELEGATE.store(delegate, Ordering::Release);
}
fn swap_retained(slot: &AtomicU64, new_val: u64) {
    if new_val != 0 {
        // SAFETY: retain strong ObjC property before storing.
        unsafe { objc_retain(new_val) };
    }
    let old = slot.swap(new_val, Ordering::AcqRel);
    if old != 0 {
        // SAFETY: release previously stored strong ObjC property.
        unsafe { objc_release(old) };
    }
}

extern "C" fn app_main_menu(_this: u64, _cmd: u64) -> u64 {
    APP_MAIN_MENU.load(Ordering::Acquire)
}
extern "C" fn app_set_main_menu(_this: u64, _cmd: u64, menu: u64) {
    swap_retained(&APP_MAIN_MENU, menu);
}
static APP_SERVICES_MENU: AtomicU64 = AtomicU64::new(0);
static APP_WINDOWS_MENU: AtomicU64 = AtomicU64::new(0);
static APP_HELP_MENU: AtomicU64 = AtomicU64::new(0);
static APP_APPEARANCE: AtomicU64 = AtomicU64::new(0);

extern "C" fn app_services_menu(_this: u64, _cmd: u64) -> u64 {
    APP_SERVICES_MENU.load(Ordering::Acquire)
}
extern "C" fn app_set_services_menu(_this: u64, _cmd: u64, menu: u64) {
    swap_retained(&APP_SERVICES_MENU, menu);
}
extern "C" fn app_windows_menu(_this: u64, _cmd: u64) -> u64 {
    APP_WINDOWS_MENU.load(Ordering::Acquire)
}
extern "C" fn app_set_windows_menu(_this: u64, _cmd: u64, menu: u64) {
    swap_retained(&APP_WINDOWS_MENU, menu);
}
extern "C" fn app_help_menu(_this: u64, _cmd: u64) -> u64 {
    APP_HELP_MENU.load(Ordering::Acquire)
}
extern "C" fn app_set_help_menu(_this: u64, _cmd: u64, menu: u64) {
    swap_retained(&APP_HELP_MENU, menu);
}
extern "C" fn app_appearance(_this: u64, _cmd: u64) -> u64 {
    APP_APPEARANCE.load(Ordering::Acquire)
}
extern "C" fn app_set_appearance(_this: u64, _cmd: u64, a: u64) {
    swap_retained(&APP_APPEARANCE, a);
}
extern "C" fn app_effective_appearance(_this: u64, _cmd: u64) -> u64 {
    let a = APP_APPEARANCE.load(Ordering::Acquire);
    if a != 0 { a } else { appearance_current(0, 0) }
}
extern "C" fn app_noop(_this: u64, _cmd: u64) {}
extern "C" fn app_noop1(_this: u64, _cmd: u64, _a: u64) {}
static DISPATCH_MAIN_CB_FN: AtomicUsize = AtomicUsize::new(0);

fn drain_libdispatch() {
    let f = cached_cg_sym(&DISPATCH_MAIN_CB_FN, b"_dispatch_main_queue_callback_4CF\0");
    if f != 0 {
        // SAFETY: `_dispatch_main_queue_callback_4CF(void *msg)` drains pending main dispatch work.
        unsafe {
            let cb: extern "C" fn(*mut c_void) = core::mem::transmute(f);
            cb(core::ptr::null_mut());
        }
    }
}

extern "C" fn app_run(this: u64, _cmd: u64) {
    app_finish_launching(this, _cmd);
    lock().app.is_running = true;
    while lock().app.is_running {
        drain_libdispatch();
        pump_bridge_and_flush();
        // SAFETY: runs the main CFRunLoop until `[NSApp stop:]` clears `is_running`.
        let _ = unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.016, 0) };
    }
}
extern "C" fn app_terminate(this: u64, _cmd: u64, sender: u64) {
    app_stop(this, _cmd, sender);
}
extern "C" fn app_nil(_this: u64, _cmd: u64) -> u64 {
    0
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
static APP_FINISHED_LAUNCHING: AtomicBool = AtomicBool::new(false);

fn notify_app_launch(this: u64, notif_name: *const CFConstStr, delegate_sel: &[u8]) {
    // SAFETY: construct NSNotification, invoke optional delegate selector, and post to defaultCenter.
    unsafe {
        let notif_cls = objc_getClass(c"NSNotification".as_ptr().cast());
        let sel_with = sel_registerName(c"notificationWithName:object:".as_ptr().cast());
        let f_notif: extern "C" fn(u64, u64, u64, u64) -> u64 = core::mem::transmute(objc_msgSend as *const ());
        let notif = if notif_cls != 0 { f_notif(notif_cls, sel_with, notif_name as u64, this) } else { 0 };

        let del = APP_DELEGATE.load(Ordering::Acquire);
        if del != 0 && notif != 0 {
            let sel = sel_registerName(delegate_sel.as_ptr());
            let sel_resp = sel_registerName(c"respondsToSelector:".as_ptr().cast());
            let f_resp: extern "C" fn(u64, u64, u64) -> i8 = core::mem::transmute(objc_msgSend as *const ());
            if f_resp(del, sel_resp, sel) != 0 {
                let f_call: extern "C" fn(u64, u64, u64) = core::mem::transmute(objc_msgSend as *const ());
                f_call(del, sel, notif);
            }
        }

        let nc_cls = objc_getClass(c"NSNotificationCenter".as_ptr().cast());
        if nc_cls != 0 && notif != 0 {
            let nc = objc_msgSend(nc_cls, sel_registerName(c"defaultCenter".as_ptr().cast()));
            if nc != 0 {
                let sel_post = sel_registerName(c"postNotification:".as_ptr().cast());
                let f_post: extern "C" fn(u64, u64, u64) = core::mem::transmute(objc_msgSend as *const ());
                f_post(nc, sel_post, notif);
            }
        }
    }
}

fn post_notification(notif_name: *const CFConstStr, obj: u64) {
    // SAFETY: construct NSNotification and post to `[NSNotificationCenter defaultCenter]`.
    unsafe {
        let notif_cls = objc_getClass(c"NSNotification".as_ptr().cast());
        let nc_cls = objc_getClass(c"NSNotificationCenter".as_ptr().cast());
        if notif_cls == 0 || nc_cls == 0 {
            return;
        }
        let sel_with = sel_registerName(c"notificationWithName:object:".as_ptr().cast());
        let f_notif: extern "C" fn(u64, u64, u64, u64) -> u64 = core::mem::transmute(objc_msgSend as *const ());
        let notif = f_notif(notif_cls, sel_with, notif_name as u64, obj);
        if notif == 0 {
            return;
        }
        let nc = objc_msgSend(nc_cls, sel_registerName(c"defaultCenter".as_ptr().cast()));
        if nc != 0 {
            let sel_post = sel_registerName(c"postNotification:".as_ptr().cast());
            let f_post: extern "C" fn(u64, u64, u64) = core::mem::transmute(objc_msgSend as *const ());
            f_post(nc, sel_post, notif);
        }
    }
}

pub(crate) fn notify_window(win: u64, notif_name: *const CFConstStr, delegate_sel: &[u8]) {
    if win == 0 {
        return;
    }
    // SAFETY: build NSNotification, invoke optional window delegate method, and post to defaultCenter.
    unsafe {
        let notif_cls = objc_getClass(c"NSNotification".as_ptr().cast());
        if notif_cls == 0 {
            return;
        }
        let sel_with = sel_registerName(c"notificationWithName:object:".as_ptr().cast());
        let f_notif: extern "C" fn(u64, u64, u64, u64) -> u64 = core::mem::transmute(objc_msgSend as *const ());
        let notif = f_notif(notif_cls, sel_with, notif_name as u64, win);
        if notif == 0 {
            return;
        }
        let del = ui::win_delegate(win, 0);
        if del != 0 && !delegate_sel.is_empty() {
            let sel = sel_registerName(delegate_sel.as_ptr());
            let sel_resp = sel_registerName(c"respondsToSelector:".as_ptr().cast());
            let f_resp: extern "C" fn(u64, u64, u64) -> i8 = core::mem::transmute(objc_msgSend as *const ());
            if f_resp(del, sel_resp, sel) != 0 {
                let f_call: extern "C" fn(u64, u64, u64) = core::mem::transmute(objc_msgSend as *const ());
                f_call(del, sel, notif);
            }
        }
        let nc_cls = objc_getClass(c"NSNotificationCenter".as_ptr().cast());
        if nc_cls != 0 {
            let nc = objc_msgSend(nc_cls, sel_registerName(c"defaultCenter".as_ptr().cast()));
            if nc != 0 {
                let sel_post = sel_registerName(c"postNotification:".as_ptr().cast());
                let f_post: extern "C" fn(u64, u64, u64) = core::mem::transmute(objc_msgSend as *const ());
                f_post(nc, sel_post, notif);
            }
        }
    }
}

pub(crate) fn window_content_bounds(win_obj: u64) -> Rect {
    let st = lock();
    win_of(&st, win_obj).map_or(Rect::ZERO, |w| {
        let cr = w.content_rect_for_frame_rect(w.frame);
        Rect::new(0.0, 0.0, cr.size.width.max(0.0), cr.size.height.max(0.0))
    })
}

fn sync_view_layer_frame(view_obj: u64, size: Size) {
    let layer = ui::view_layer_opt(view_obj);
    if layer == 0 {
        return;
    }
    let layer_rect = Rect::new(0.0, 0.0, size.width.max(0.0), size.height.max(0.0));
    // SAFETY: update backing `CALayer` frame to match view bounds size.
    unsafe {
        let sel_frame = sel_registerName(c"setFrame:".as_ptr().cast());
        let f_frame: extern "C" fn(u64, u64, Rect) = core::mem::transmute(objc_msgSend as *const ());
        f_frame(layer, sel_frame, layer_rect);
    }
}

fn sync_window_content_view_size(win_obj: u64) {
    let cv = ui::window_content_view_opt(win_obj);
    if cv == 0 {
        return;
    }
    let cb = window_content_bounds(win_obj);
    // SAFETY: invoke `-[NSView setFrame:]` on the window's contentView.
    unsafe {
        let sel_frame = sel_registerName(c"setFrame:".as_ptr().cast());
        let f_frame: extern "C" fn(u64, u64, Rect) = core::mem::transmute(objc_msgSend as *const ());
        f_frame(cv, sel_frame, cb);
    }
}

extern "C" fn app_main_window(_this: u64, _cmd: u64) -> u64 {
    let st = lock();
    let Some(id) = st.app.main_window else { return 0 };
    st.obj_to_window.iter().find_map(|(&obj, &wid)| (wid == id).then_some(obj)).unwrap_or(0)
}
extern "C" fn app_key_window(_this: u64, _cmd: u64) -> u64 {
    let st = lock();
    let Some(id) = st.app.key_window else { return 0 };
    st.obj_to_window.iter().find_map(|(&obj, &wid)| (wid == id).then_some(obj)).unwrap_or(0)
}
extern "C" fn app_windows(_this: u64, _cmd: u64) -> u64 {
    let objs: Vec<u64> = {
        let st = lock();
        st.obj_to_window.keys().copied().collect()
    };
    menu::make_array(&objs)
}
extern "C" fn app_window_with_number(_this: u64, _cmd: u64, num: i64) -> u64 {
    let st = lock();
    st.obj_to_window.iter().find_map(|(&obj, &wid)| (wid.0 == num).then_some(obj)).unwrap_or(0)
}

extern "C" fn app_finish_launching(this: u64, _cmd: u64) {
    if APP_FINISHED_LAUNCHING.swap(true, Ordering::AcqRel) {
        return;
    }
    let became_active = {
        let mut st = lock();
        st.app.finish_launching();
        let became =
            if st.app.activation_policy == poly_appkit::application::ActivationPolicy::Regular && !st.app.is_active {
                st.app.is_active = true;
                true
            } else {
                false
            };
        let st = &mut *st;
        ensure_ws_connected(st);
        became
    };
    notify_app_launch(this, &raw const DATA_N_APP_DID_LAUNCH, b"applicationWillFinishLaunching:\0");
    notify_app_launch(this, &raw const DATA_N_APP_DID_LAUNCH, b"applicationDidFinishLaunching:\0");
    if became_active {
        notify_app_launch(this, &raw const DATA_N_APP_WILL_BECOME, b"applicationWillBecomeActive:\0");
        notify_app_launch(this, &raw const DATA_N_APP_DID_BECOME, b"applicationDidBecomeActive:\0");
    }
}
extern "C" fn app_activate_ignoring(this: u64, _cmd: u64, _flag: i8) {
    let became = {
        let mut st = lock();
        let was = st.app.is_active;
        st.app.is_active = true;
        !was
    };
    if became {
        notify_app_launch(this, &raw const DATA_N_APP_WILL_BECOME, b"applicationWillBecomeActive:\0");
        notify_app_launch(this, &raw const DATA_N_APP_DID_BECOME, b"applicationDidBecomeActive:\0");
    }
}

extern "C" fn win_numbers_with_options(_cls: u64, _cmd: u64, _opts: u64) -> u64 {
    let ids: Vec<i64> = {
        let st = lock();
        st.windows.values().filter(|w| w.visible).map(|w| w.id.0).collect()
    };
    let mut nums = Vec::with_capacity(ids.len());
    // SAFETY: box visible window IDs as NSNumber objects.
    unsafe {
        let num_cls = objc_getClass(c"NSNumber".as_ptr().cast());
        let sel = sel_registerName(c"numberWithInteger:".as_ptr().cast());
        let f: extern "C" fn(u64, u64, i64) -> u64 = core::mem::transmute(objc_msgSend as *const ());
        for id in ids {
            if num_cls != 0 {
                let n = f(num_cls, sel, id);
                if n != 0 {
                    nums.push(n);
                }
            }
        }
    }
    menu::make_array(&nums)
}

extern "C" fn app_stop(_this: u64, _cmd: u64, _sender: u64) {
    lock().app.stop();
    // SAFETY: wake and stop the main CFRunLoop so `app_run` returns immediately.
    unsafe { CFRunLoopStop(CFRunLoopGetMain()) };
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
    pump_bridge_and_flush();
    let mut st = lock();
    let st = &mut *st;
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
    ensure_ws_connected(&mut st);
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
    ensure_ws_connected(st);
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
extern "C" fn win_init_screen(
    this: u64,
    cmd: u64,
    content: Rect,
    mask: u64,
    backing: u64,
    defer: i8,
    _screen: u64,
) -> u64 {
    win_init(this, cmd, content, mask, backing, defer)
}
extern "C" fn win_frame(this: u64, _cmd: u64) -> Rect {
    win_of(&lock(), this).map_or(Rect::ZERO, |w| w.frame)
}
extern "C" fn win_content_layout_rect(this: u64, _cmd: u64) -> Rect {
    win_of(&lock(), this).map_or(Rect::ZERO, |w| w.content_layout_rect())
}
extern "C" fn win_set_content_size(this: u64, _cmd: u64, size: Size) {
    let changed = {
        let mut st = lock();
        let st = &mut *st;
        let Some(&id) = st.obj_to_window.get(&this) else { return };
        if let Some(w) = st.windows.get_mut(&id) {
            let old = w.frame;
            w.set_content_size(size);
            if let Some(buf) = alloc_backing_for(w) {
                st.backings.insert(id, buf);
            }
            st.bridge.update_geometry(w, &mut st.transport);
            (old.size != w.frame.size, old.origin != w.frame.origin)
        } else {
            (false, false)
        }
    };
    if changed.0 {
        sync_window_content_view_size(this);
        notify_window(this, &raw const DATA_N_WIN_RESIZE, b"windowDidResize:\0");
    }
    if changed.1 {
        notify_window(this, &raw const DATA_N_WIN_MOVE, b"windowDidMove:\0");
    }
}
extern "C" fn win_set_frame_origin(this: u64, _cmd: u64, origin: Point) {
    let moved = {
        let mut st = lock();
        let st = &mut *st;
        let Some(&id) = st.obj_to_window.get(&this) else { return };
        if let Some(w) = st.windows.get_mut(&id) {
            let old = w.frame.origin;
            w.set_frame_origin(origin);
            st.bridge.update_geometry(w, &mut st.transport);
            old != w.frame.origin
        } else {
            false
        }
    };
    if moved {
        notify_window(this, &raw const DATA_N_WIN_MOVE, b"windowDidMove:\0");
    }
}
extern "C" fn win_set_frame_display(this: u64, _cmd: u64, frame: Rect, display: i8) {
    let (resized, moved) = {
        let mut st = lock();
        let st = &mut *st;
        let Some(&id) = st.obj_to_window.get(&this) else { return };
        if let Some(w) = st.windows.get_mut(&id) {
            let old = w.frame;
            w.set_frame(frame);
            if let Some(buf) = alloc_backing_for(w) {
                st.backings.insert(id, buf);
            }
            st.bridge.update_geometry(w, &mut st.transport);
            (old.size != w.frame.size, old.origin != w.frame.origin)
        } else {
            (false, false)
        }
    };
    if resized {
        sync_window_content_view_size(this);
        notify_window(this, &raw const DATA_N_WIN_RESIZE, b"windowDidResize:\0");
    }
    if moved {
        notify_window(this, &raw const DATA_N_WIN_MOVE, b"windowDidMove:\0");
    }
    if display != 0 {
        render_and_flush_window(this);
    }
}
extern "C" fn win_content_rect_for_frame(this: u64, _cmd: u64, frame: Rect) -> Rect {
    win_of(&lock(), this).map_or(frame, |w| w.content_rect_for_frame_rect(frame))
}
extern "C" fn win_frame_rect_for_content(this: u64, _cmd: u64, content: Rect) -> Rect {
    win_of(&lock(), this).map_or(content, |w| w.frame_rect_for_content_rect(content))
}
extern "C" fn win_convert_rect_to_screen(this: u64, _cmd: u64, r: Rect) -> Rect {
    let origin = win_of(&lock(), this).map_or(Point::ZERO, |w| w.frame.origin);
    Rect::new(r.origin.x + origin.x, r.origin.y + origin.y, r.size.width, r.size.height)
}
extern "C" fn win_convert_rect_from_screen(this: u64, _cmd: u64, r: Rect) -> Rect {
    let origin = win_of(&lock(), this).map_or(Point::ZERO, |w| w.frame.origin);
    Rect::new(r.origin.x - origin.x, r.origin.y - origin.y, r.size.width, r.size.height)
}
extern "C" fn win_convert_point_to_screen(this: u64, _cmd: u64, p: Point) -> Point {
    let origin = win_of(&lock(), this).map_or(Point::ZERO, |w| w.frame.origin);
    Point::new(p.x + origin.x, p.y + origin.y)
}
extern "C" fn win_convert_point_from_screen(this: u64, _cmd: u64, p: Point) -> Point {
    let origin = win_of(&lock(), this).map_or(Point::ZERO, |w| w.frame.origin);
    Point::new(p.x - origin.x, p.y - origin.y)
}
extern "C" fn win_flush_window(this: u64, _cmd: u64) {
    render_and_flush_window(this);
}
extern "C" fn win_display_if_needed(this: u64, _cmd: u64) {
    render_and_flush_window(this);
}
extern "C" fn win_set_background_color(this: u64, cmd: u64, color: u64) {
    ui::win_set_bg_color(this, cmd, color);
    let visible = win_of(&lock(), this).is_some_and(|w| w.visible);
    if visible {
        render_and_flush_window(this);
    }
}
extern "C" fn win_is_opaque(this: u64, _cmd: u64) -> i8 {
    i8::from(win_of(&lock(), this).is_none_or(|w| w.opaque))
}
extern "C" fn win_set_opaque(this: u64, _cmd: u64, opaque: i8) {
    let mut st = lock();
    if let Some(&id) = st.obj_to_window.get(&this)
        && let Some(w) = st.windows.get_mut(&id)
    {
        w.opaque = opaque != 0;
    }
}
extern "C" fn win_alpha_value(this: u64, _cmd: u64) -> f64 {
    win_of(&lock(), this).map_or(1.0, |w| w.alpha_value)
}
extern "C" fn win_set_alpha_value(this: u64, _cmd: u64, alpha: f64) {
    let mut st = lock();
    if let Some(&id) = st.obj_to_window.get(&this)
        && let Some(w) = st.windows.get_mut(&id)
    {
        w.alpha_value = alpha;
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
extern "C" fn win_make_key_window(this: u64, _cmd: u64) {
    let became_key = {
        let mut st = lock();
        let st = &mut *st;
        let policy = st.app.activation_policy;
        let Some(&id) = st.obj_to_window.get(&this) else { return };
        if let Some(w) = st.windows.get_mut(&id) {
            let was_key = w.key;
            if w.can_become_key_window() && policy != poly_appkit::application::ActivationPolicy::Prohibited {
                w.key = true;
                st.app.key_window = Some(id);
            }
            !was_key && w.key
        } else {
            false
        }
    };
    if became_key {
        notify_window(this, &raw const DATA_N_WIN_BECOME_KEY, b"windowDidBecomeKey:\0");
    }
}
extern "C" fn win_make_main_window(this: u64, _cmd: u64) {
    let became_main = {
        let mut st = lock();
        let st = &mut *st;
        let policy = st.app.activation_policy;
        let Some(&id) = st.obj_to_window.get(&this) else { return };
        if let Some(w) = st.windows.get_mut(&id) {
            let was_main = w.main;
            if w.can_become_main_window(policy) {
                w.main = true;
                st.app.main_window = Some(id);
            }
            !was_main && w.main
        } else {
            false
        }
    };
    let _ = became_main;
}
extern "C" fn win_make_key_and_order_front(this: u64, _cmd: u64, sender: u64) {
    // SAFETY: dispatch through `[self orderFront:]`, `[self makeKeyWindow]`, and
    // `[self makeMainWindow]` so `NSWindow` subclasses overriding `orderWindow:relativeTo:`
    // (such as Chromium's `NativeWidgetMacNSWindow`) receive visibility transitions.
    unsafe {
        let sel_order = sel_registerName(c"orderFront:".as_ptr().cast());
        let f_order: extern "C" fn(u64, u64, u64) = core::mem::transmute(objc_msgSend as *const ());
        f_order(this, sel_order, sender);
        objc_msgSend(this, sel_registerName(c"makeKeyWindow".as_ptr().cast()));
        objc_msgSend(this, sel_registerName(c"makeMainWindow".as_ptr().cast()));
    }
}
extern "C" fn win_order_front(this: u64, _cmd: u64, _sender: u64) {
    // SAFETY: route through `[self orderWindow:NSWindowAbove relativeTo:0]`.
    unsafe {
        let sel = sel_registerName(c"orderWindow:relativeTo:".as_ptr().cast());
        let f: extern "C" fn(u64, u64, i64, i64) = core::mem::transmute(objc_msgSend as *const ());
        f(this, sel, 1, 0);
    }
}
extern "C" fn win_order_front_regardless(this: u64, cmd: u64) {
    win_order_front(this, cmd, 0);
}
extern "C" fn win_order_back(this: u64, _cmd: u64, _sender: u64) {
    // SAFETY: route through `[self orderWindow:NSWindowBelow relativeTo:0]`.
    unsafe {
        let sel = sel_registerName(c"orderWindow:relativeTo:".as_ptr().cast());
        let f: extern "C" fn(u64, u64, i64, i64) = core::mem::transmute(objc_msgSend as *const ());
        f(this, sel, -1, 0);
    }
}
extern "C" fn win_order_out(this: u64, _cmd: u64, _sender: u64) {
    // SAFETY: route through `[self orderWindow:NSWindowOut relativeTo:0]`.
    unsafe {
        let sel = sel_registerName(c"orderWindow:relativeTo:".as_ptr().cast());
        let f: extern "C" fn(u64, u64, i64, i64) = core::mem::transmute(objc_msgSend as *const ());
        f(this, sel, 0, 0);
    }
}
extern "C" fn win_order_window(this: u64, _cmd: u64, mode: i64, _other: i64) {
    let m = match mode {
        -1 => WindowOrderingMode::Below,
        1 => WindowOrderingMode::Above,
        _ => WindowOrderingMode::Out,
    };
    let (became_visible, is_vis) = {
        let mut st = lock();
        let st = &mut *st;
        ensure_ws_connected(st);
        let Some(&id) = st.obj_to_window.get(&this) else { return };
        if let Some(w) = st.windows.get_mut(&id) {
            let was = w.visible;
            w.order_window(m);
            st.bridge.set_visible(w, w.visible, &mut st.transport);
            (!was && w.visible, w.visible)
        } else {
            (false, false)
        }
    };
    if is_vis {
        sync_window_content_view_size(this);
        if became_visible {
            notify_window(this, &raw const DATA_N_WIN_OCCL, b"windowDidChangeOcclusionState:\0");
        }
        render_and_flush_window(this);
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
    let std_frame = frame.standardize();
    let (old_frame, new_size) = {
        let mut st = lock();
        let id = ensure_view(&mut st, this, std_frame);
        let old = st.views.get(id).map_or(Rect::ZERO, |v| v.frame);
        if let Some(v) = st.views.get_mut(id) {
            v.set_frame_origin(std_frame.origin);
            let _ = v.set_frame_size(std_frame.size);
        }
        (old, std_frame.size)
    };
    sync_view_layer_frame(this, new_size);
    if old_frame.size != new_size {
        // SAFETY: notify subviews via `-[NSView resizeSubviewsWithOldSize:]`.
        unsafe {
            let sel = sel_registerName(c"resizeSubviewsWithOldSize:".as_ptr().cast());
            let f: extern "C" fn(u64, u64, Size) = core::mem::transmute(objc_msgSend as *const ());
            f(this, sel, old_frame.size);
        }
    }
    if old_frame != std_frame {
        post_notification(&raw const DATA_N_VIEW_FRAME, this);
    }
}
extern "C" fn view_set_frame_size(this: u64, _cmd: u64, size: Size) {
    let cur = view_frame(this, 0);
    view_set_frame(this, 0, Rect::new(cur.origin.x, cur.origin.y, size.width, size.height));
}
extern "C" fn view_set_frame_origin(this: u64, _cmd: u64, origin: Point) {
    let cur = view_frame(this, 0);
    view_set_frame(this, 0, Rect::new(origin.x, origin.y, cur.size.width, cur.size.height));
}
extern "C" fn view_set_bounds_size(this: u64, _cmd: u64, size: Size) {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    if let Some(v) = st.views.get_mut(id) {
        v.set_bounds_size(size);
    }
}
extern "C" fn view_set_bounds_origin(this: u64, _cmd: u64, origin: Point) {
    let mut st = lock();
    let id = ensure_view(&mut st, this, Rect::ZERO);
    if let Some(v) = st.views.get_mut(id) {
        v.set_bounds_origin(origin);
    }
}
extern "C" fn view_resize_subviews_with_old_size(this: u64, _cmd: u64, old_size: Size) {
    let subs = ui::view_subviews_vec(this);
    // SAFETY: invoke `-[NSView resizeWithOldSuperviewSize:]` on each subview.
    unsafe {
        let sel = sel_registerName(c"resizeWithOldSuperviewSize:".as_ptr().cast());
        let f: extern "C" fn(u64, u64, Size) = core::mem::transmute(objc_msgSend as *const ());
        for sub in subs {
            f(sub, sel, old_size);
        }
    }
}
extern "C" fn view_resize_with_old_superview_size(this: u64, _cmd: u64, old_size: Size) {
    let sup = ui::view_superview(this, 0);
    if sup == 0 {
        return;
    }
    let mask = ui::view_autoresizing(this, 0);
    if mask == 0 {
        return;
    }
    let new_sup_size = view_frame(sup, 0).size;
    let dx = new_sup_size.width - old_size.width;
    let dy = new_sup_size.height - old_size.height;
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    let mut f = view_frame(this, 0);
    let flex_min_x = (mask & 1) != 0;
    let flex_w = (mask & 2) != 0;
    let flex_max_x = (mask & 4) != 0;
    let flex_min_y = (mask & 8) != 0;
    let flex_h = (mask & 16) != 0;
    let flex_max_y = (mask & 32) != 0;

    let x_parts = (flex_min_x as u8) + (flex_w as u8) + (flex_max_x as u8);
    if x_parts > 0 {
        let share = dx / f64::from(x_parts);
        if flex_min_x {
            f.origin.x += share;
        }
        if flex_w {
            f.size.width = (f.size.width + share).max(0.0);
        }
    }
    let y_parts = (flex_min_y as u8) + (flex_h as u8) + (flex_max_y as u8);
    if y_parts > 0 {
        let share = dy / f64::from(y_parts);
        if flex_min_y {
            f.origin.y += share;
        }
        if flex_h {
            f.size.height = (f.size.height + share).max(0.0);
        }
    }
    // SAFETY: update frame via `-[NSView setFrame:]` so subclasses and notifications run.
    unsafe {
        let sel = sel_registerName(c"setFrame:".as_ptr().cast());
        let call: extern "C" fn(u64, u64, Rect) = core::mem::transmute(objc_msgSend as *const ());
        call(this, sel, f);
    }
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
    let bounds = {
        let mut st = lock();
        let id = ensure_view(&mut st, this, Rect::ZERO);
        st.views.set_wants_layer(id, flag != 0);
        st.views.get(id).map_or(Rect::ZERO, |v| v.bounds)
    };
    if flag != 0 && ui::view_layer_opt(this) == 0 {
        // SAFETY: on macOS AppKit, enabling `wantsLayer` creates a backing `CALayer`
        // via `[view makeBackingLayer]` and installs it via `[view setLayer:]`.
        unsafe {
            let layer = objc_msgSend(this, sel_registerName(c"makeBackingLayer".as_ptr().cast()));
            if layer != 0 {
                if bounds.size.width > 0.0 && bounds.size.height > 0.0 {
                    let sel_frame = sel_registerName(c"setFrame:".as_ptr().cast());
                    let f_frame: extern "C" fn(u64, u64, Rect) = core::mem::transmute(objc_msgSend as *const ());
                    f_frame(layer, sel_frame, bounds);
                }
                let sel_set = sel_registerName(c"setLayer:".as_ptr().cast());
                let f_set: extern "C" fn(u64, u64, u64) = core::mem::transmute(objc_msgSend as *const ());
                f_set(this, sel_set, layer);
            }
        }
    }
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
pub(crate) fn make_color(c: Color) -> u64 {
    let obj = alloc_obj(&NSCOLOR_CLASS.0);
    lock().colors.insert(obj, c);
    // SAFETY: convenience constructors return autoreleased objects.
    unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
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
static NSAPP_INST_METHODS: Shared<List<69>> = Shared(List {
    entsize: 24,
    count: 69,
    entries: [
        m!("activationPolicy", "q16@0:8", app_activation_policy),
        m!("setActivationPolicy:", "c24@0:8q16", app_set_activation_policy),
        m!("isRunning", "c16@0:8", app_is_running),
        m!("isActive", "c16@0:8", app_is_active),
        m!("isHidden", "c16@0:8", app_is_hidden),
        m!("finishLaunching", "v16@0:8", app_finish_launching),
        m!("run", "v16@0:8", app_run),
        m!("stop:", "v24@0:8@16", app_stop),
        m!("terminate:", "v24@0:8@16", app_terminate),
        m!("delegate", "@16@0:8", app_delegate),
        m!("setDelegate:", "v24@0:8@16", app_set_delegate),
        m!("mainMenu", "@16@0:8", app_main_menu),
        m!("setMainMenu:", "v24@0:8@16", app_set_main_menu),
        m!("servicesMenu", "@16@0:8", app_services_menu),
        m!("setServicesMenu:", "v24@0:8@16", app_set_services_menu),
        m!("windowsMenu", "@16@0:8", app_windows_menu),
        m!("setWindowsMenu:", "v24@0:8@16", app_set_windows_menu),
        m!("helpMenu", "@16@0:8", app_help_menu),
        m!("setHelpMenu:", "v24@0:8@16", app_set_help_menu),
        m!("appearance", "@16@0:8", app_appearance),
        m!("setAppearance:", "v24@0:8@16", app_set_appearance),
        m!("effectiveAppearance", "@16@0:8", app_effective_appearance),
        m!("activateIgnoringOtherApps:", "v20@0:8c16", app_activate_ignoring),
        m!("updateWindows", "v16@0:8", app_noop),
        m!("hide:", "v24@0:8@16", app_noop1),
        m!("unhide:", "v24@0:8@16", app_noop1),
        m!("hideOtherApplications:", "v24@0:8@16", app_noop1),
        m!("unhideAllApplications:", "v24@0:8@16", app_noop1),
        m!("arrangeInFront:", "v24@0:8@16", app_noop1),
        m!("orderFrontStandardAboutPanel:", "v24@0:8@16", app_noop1),
        m!("dockTile", "@16@0:8", app_nil),
        m!("mainWindow", "@16@0:8", app_main_window),
        m!("keyWindow", "@16@0:8", app_key_window),
        m!("modalWindow", "@16@0:8", app_nil),
        m!("windows", "@16@0:8", app_windows),
        m!("orderedWindows", "@16@0:8", app_windows),
        m!("windowWithWindowNumber:", "@24@0:8q16", app_window_with_number),
        m!("enumerateWindowsWithOptions:usingBlock:", "v32@0:8Q16@?24", ui::noop2),
        m!("currentEvent", "@16@0:8", app_current_event),
        m!("postEvent:atStart:", "v28@0:8@16c24", app_post_event),
        m!("sendEvent:", "v24@0:8@16", app_send_event),
        m!("nextEventMatchingMask:untilDate:inMode:dequeue:", "@44@0:8Q16@24@32c40", app_next_event),
        m!("isFullKeyboardAccessEnabled", "c16@0:8", ui::ret_no),
        m!("userInterfaceLayoutDirection", "q16@0:8", ui::ret_zero_i64),
        m!("presentationOptions", "Q16@0:8", ui::ret_zero_i64),
        m!("setPresentationOptions:", "v24@0:8Q16", app_noop1),
        m!("currentSystemPresentationOptions", "Q16@0:8", ui::ret_zero_i64),
        m!("occlusionState", "Q16@0:8", ui::win_occlusion_state),
        m!("applicationIconImage", "@16@0:8", app_nil),
        m!("setApplicationIconImage:", "v24@0:8@16", app_noop1),
        m!("servicesProvider", "@16@0:8", app_nil),
        m!("setServicesProvider:", "v24@0:8@16", app_noop1),
        m!("registerServicesMenuSendTypes:returnTypes:", "v32@0:8@16@24", ui::noop2),
        m!("isAutomaticCustomizeTouchBarMenuItemEnabled", "c16@0:8", ui::ret_no),
        m!("setAutomaticCustomizeTouchBarMenuItemEnabled:", "v20@0:8c16", app_noop1),
        m!("sendAction:to:from:", "c40@0:8:16@24@32", ui::ret_no),
        m!("targetForAction:", "@24@0:8:16", ui::ret_nil1),
        m!("targetForAction:to:from:", "@40@0:8:16@24@32", ui::ret_nil2),
        m!("requestUserAttention:", "q24@0:8Q16", ui::ret_zero_i64),
        m!("cancelUserAttentionRequest:", "v24@0:8q16", app_noop1),
        m!("addWindowsItem:title:filename:", "v36@0:8@16@24c32", ui::noop2),
        m!("changeWindowsItem:title:filename:", "v36@0:8@16@24c32", ui::noop2),
        m!("removeWindowsItem:", "v24@0:8@16", app_noop1),
        m!("updateWindowsItem:", "v24@0:8@16", app_noop1),
        m!("preventWindowOrdering", "v16@0:8", app_noop),
        m!("setWindowsNeedUpdate:", "v20@0:8c16", app_noop1),
        m!("replyToApplicationShouldTerminate:", "v20@0:8c16", app_noop1),
        m!("replyToOpenOrPrint:", "v24@0:8Q16", app_noop1),
        m!("registerForRemoteNotifications", "v16@0:8", app_noop),
    ],
});
extern "C" fn screen_screens(_cls: u64, _cmd: u64) -> u64 {
    let main = screen_main(0, 0);
    menu::make_array(&[main])
}
static NSSCREEN_CLS_METHODS: Shared<List<3>> = Shared(List {
    entsize: 24,
    count: 3,
    entries: [
        m!("mainScreen", "@16@0:8", screen_main),
        m!("screens", "@16@0:8", screen_screens),
        m!("screensHaveSeparateSpaces", "c16@0:8", ui::ret_yes),
    ],
});
static NSSCREEN_INST_METHODS: Shared<List<19>> = Shared(List {
    entsize: 24,
    count: 19,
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
        m!("deviceDescription", "@16@0:8", ui::screen_device_description),
        m!("colorSpace", "@16@0:8", ui::screen_color_space),
        m!("depth", "i16@0:8", ui::screen_depth),
        m!("localizedName", "@16@0:8", ui::screen_localized_name),
        m!("safeAreaInsets", "{NSEdgeInsets=dddd}16@0:8", ui::zero_insets),
        m!("maximumExtendedDynamicRangeColorComponentValue", "d16@0:8", ui::ret_one_f64),
        m!("maximumPotentialExtendedDynamicRangeColorComponentValue", "d16@0:8", ui::ret_one_f64),
        m!("maximumReferenceExtendedDynamicRangeColorComponentValue", "d16@0:8", ui::ret_one_f64),
        m!("minimumRefreshInterval", "d16@0:8", ui::screen_refresh_interval),
        m!("maximumRefreshInterval", "d16@0:8", ui::screen_refresh_interval),
        m!("displayUpdateGranularity", "d16@0:8", ui::screen_refresh_interval),
        m!("auxiliaryTopLeftArea", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", ui::zero_rect),
        m!("auxiliaryTopRightArea", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", ui::zero_rect),
        m!("canRepresentDisplayGamut:", "c24@0:8q16", ui::screen_can_gamut),
    ],
});
static NSWIN_CLS_METHODS: Shared<List<8>> = Shared(List {
    entsize: 24,
    count: 8,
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
        m!("setAllowsAutomaticWindowTabbing:", "v20@0:8c16", ui::noop1),
        m!("allowsAutomaticWindowTabbing", "c16@0:8", ui::ret_no),
        m!("userTabbingPreference", "q16@0:8", ui::ret_zero_i64),
        m!("windowNumbersWithOptions:", "@24@0:8Q16", win_numbers_with_options),
        m!("menuChanged:", "v24@0:8@16", ui::noop1),
        m!("removeFrameUsingName:", "v24@0:8@16", ui::noop1),
    ],
});
static NSWIN_INST_METHODS: Shared<List<178>> = Shared(List {
    entsize: 24,
    count: 178,
    entries: [
        m!(
            "initWithContentRect:styleMask:backing:defer:",
            "@68@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16Q48Q56c64",
            win_init
        ),
        m!(
            "initWithContentRect:styleMask:backing:defer:screen:",
            "@76@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16Q48Q56c64@68",
            win_init_screen
        ),
        m!("frame", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", win_frame),
        m!("contentLayoutRect", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", win_content_layout_rect),
        m!("setContentSize:", "v32@0:8{CGSize=dd}16", win_set_content_size),
        m!("setFrameOrigin:", "v32@0:8{CGPoint=dd}16", win_set_frame_origin),
        m!("setFrame:display:", "v52@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16c48", win_set_frame_display),
        m!("setFrame:display:animate:", "v56@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16c48c52", win_set_frame_display),
        m!("flushWindow", "v16@0:8", win_flush_window),
        m!("displayIfNeeded", "v16@0:8", win_display_if_needed),
        m!("display", "v16@0:8", win_display_if_needed),
        m!("center", "v16@0:8", ui::noop0),
        m!("update", "v16@0:8", ui::noop0),
        m!("windowNumber", "q16@0:8", win_number),
        m!("backingScaleFactor", "d16@0:8", win_backing_scale),
        m!("styleMask", "Q16@0:8", win_style_mask),
        m!("setStyleMask:", "v24@0:8Q16", ui::win_set_style_mask),
        m!("isVisible", "c16@0:8", win_is_visible),
        m!("isKeyWindow", "c16@0:8", win_is_key),
        m!("isMainWindow", "c16@0:8", win_is_main),
        m!("canBecomeKeyWindow", "c16@0:8", win_can_become_key),
        m!("canBecomeMainWindow", "c16@0:8", win_can_become_key),
        m!("makeKeyAndOrderFront:", "v24@0:8@16", win_make_key_and_order_front),
        m!("orderFront:", "v24@0:8@16", win_order_front),
        m!("orderFrontRegardless", "v16@0:8", win_order_front_regardless),
        m!("orderBack:", "v24@0:8@16", win_order_back),
        m!("orderOut:", "v24@0:8@16", win_order_out),
        m!("orderWindow:relativeTo:", "v32@0:8q16q24", win_order_window),
        m!("close", "v16@0:8", win_close),
        m!("performClose:", "v24@0:8@16", ui::noop1),
        m!("contentView", "@16@0:8", ui::win_content_view),
        m!("setContentView:", "v24@0:8@16", ui::win_set_content_view),
        m!("delegate", "@16@0:8", ui::win_delegate),
        m!("setDelegate:", "v24@0:8@16", ui::win_set_delegate),
        m!("title", "@16@0:8", ui::win_title),
        m!("setTitle:", "v24@0:8@16", ui::win_set_title),
        m!("screen", "@16@0:8", ui::win_screen),
        m!("isMiniaturized", "c16@0:8", ui::ret_no),
        m!("isZoomed", "c16@0:8", ui::ret_no),
        m!("level", "q16@0:8", ui::win_level),
        m!("setLevel:", "v24@0:8q16", ui::win_set_level),
        m!("isOpaque", "c16@0:8", win_is_opaque),
        m!("setOpaque:", "v20@0:8c16", win_set_opaque),
        m!("backgroundColor", "@16@0:8", ui::win_bg_color),
        m!("setBackgroundColor:", "v24@0:8@16", win_set_background_color),
        m!("alphaValue", "d16@0:8", win_alpha_value),
        m!("setAlphaValue:", "v24@0:8d16", win_set_alpha_value),
        m!("hasShadow", "c16@0:8", ui::ret_yes),
        m!("setHasShadow:", "v20@0:8c16", ui::noop1),
        m!("isReleasedWhenClosed", "c16@0:8", ui::ret_no),
        m!("setReleasedWhenClosed:", "v20@0:8c16", ui::noop1),
        m!("collectionBehavior", "Q16@0:8", ui::win_collection_behavior),
        m!("setCollectionBehavior:", "v24@0:8Q16", ui::win_set_collection_behavior),
        m!("titleVisibility", "q16@0:8", ui::ret_zero_i64),
        m!("setTitleVisibility:", "v24@0:8q16", ui::noop1),
        m!("titlebarAppearsTransparent", "c16@0:8", ui::ret_no),
        m!("setTitlebarAppearsTransparent:", "v20@0:8c16", ui::noop1),
        m!("titlebarSeparatorStyle", "q16@0:8", ui::ret_zero_i64),
        m!("setTitlebarSeparatorStyle:", "v24@0:8q16", ui::noop1),
        m!("titlebarAccessoryViewControllers", "@16@0:8", ui::ret_empty_array),
        m!("addTitlebarAccessoryViewController:", "v24@0:8@16", ui::noop1),
        m!("insertTitlebarAccessoryViewController:atIndex:", "v32@0:8@16q24", ui::noop2),
        m!("removeTitlebarAccessoryViewControllerAtIndex:", "v24@0:8q16", ui::noop1),
        m!("toolbar", "@16@0:8", ui::ret_nil),
        m!("setToolbar:", "v24@0:8@16", ui::noop1),
        m!("toolbarStyle", "q16@0:8", ui::ret_zero_i64),
        m!("setToolbarStyle:", "v24@0:8q16", ui::noop1),
        m!("showsToolbarButton", "c16@0:8", ui::ret_no),
        m!("setShowsToolbarButton:", "v20@0:8c16", ui::noop1),
        m!("standardWindowButton:", "@24@0:8Q16", ui::ret_nil1),
        m!("minSize", "{CGSize=dd}16@0:8", ui::zero_size),
        m!("setMinSize:", "v32@0:8{CGSize=dd}16", ui::noop_size),
        m!("maxSize", "{CGSize=dd}16@0:8", ui::zero_size),
        m!("setMaxSize:", "v32@0:8{CGSize=dd}16", ui::noop_size),
        m!("contentMinSize", "{CGSize=dd}16@0:8", ui::zero_size),
        m!("setContentMinSize:", "v32@0:8{CGSize=dd}16", ui::noop_size),
        m!("contentMaxSize", "{CGSize=dd}16@0:8", ui::zero_size),
        m!("setContentMaxSize:", "v32@0:8{CGSize=dd}16", ui::noop_size),
        m!("appearance", "@16@0:8", ui::win_appearance),
        m!("setAppearance:", "v24@0:8@16", ui::win_set_appearance),
        m!("effectiveAppearance", "@16@0:8", ui::win_effective_appearance),
        m!("colorSpace", "@16@0:8", ui::screen_color_space),
        m!("setColorSpace:", "v24@0:8@16", ui::noop1),
        m!("firstResponder", "@16@0:8", ui::win_first_responder),
        m!("makeFirstResponder:", "c24@0:8@16", ui::win_make_first_responder),
        m!("initialFirstResponder", "@16@0:8", ui::ret_nil),
        m!("setInitialFirstResponder:", "v24@0:8@16", ui::noop1),
        m!(
            "convertRectToScreen:",
            "{CGRect={CGPoint=dd}{CGSize=dd}}48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16",
            win_convert_rect_to_screen
        ),
        m!(
            "convertRectFromScreen:",
            "{CGRect={CGPoint=dd}{CGSize=dd}}48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16",
            win_convert_rect_from_screen
        ),
        m!("convertPointToScreen:", "{CGPoint=dd}32@0:8{CGPoint=dd}16", win_convert_point_to_screen),
        m!("convertPointFromScreen:", "{CGPoint=dd}32@0:8{CGPoint=dd}16", win_convert_point_from_screen),
        m!(
            "convertRectToBacking:",
            "{CGRect={CGPoint=dd}{CGSize=dd}}48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16",
            ui::id_rect_1
        ),
        m!(
            "convertRectFromBacking:",
            "{CGRect={CGPoint=dd}{CGSize=dd}}48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16",
            ui::id_rect_1
        ),
        m!("convertPointToBacking:", "{CGPoint=dd}32@0:8{CGPoint=dd}16", ui::id_point_1),
        m!("convertPointFromBacking:", "{CGPoint=dd}32@0:8{CGPoint=dd}16", ui::id_point_1),
        m!(
            "contentRectForFrameRect:",
            "{CGRect={CGPoint=dd}{CGSize=dd}}48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16",
            win_content_rect_for_frame
        ),
        m!(
            "frameRectForContentRect:",
            "{CGRect={CGPoint=dd}{CGSize=dd}}48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16",
            win_frame_rect_for_content
        ),
        m!(
            "backingAlignedRect:options:",
            "{CGRect={CGPoint=dd}{CGSize=dd}}56@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16Q48",
            ui::win_backing_aligned
        ),
        m!("setAcceptsMouseMovedEvents:", "v20@0:8c16", ui::noop1),
        m!("acceptsMouseMovedEvents", "c16@0:8", ui::ret_no),
        m!("setIgnoresMouseEvents:", "v20@0:8c16", ui::noop1),
        m!("ignoresMouseEvents", "c16@0:8", ui::ret_no),
        m!("setMovable:", "v20@0:8c16", ui::noop1),
        m!("isMovable", "c16@0:8", ui::ret_yes),
        m!("setMovableByWindowBackground:", "v20@0:8c16", ui::noop1),
        m!("setHidesOnDeactivate:", "v20@0:8c16", ui::noop1),
        m!("setCanHide:", "v20@0:8c16", ui::noop1),
        m!("setAnimationBehavior:", "v24@0:8q16", ui::noop1),
        m!("setTabbingMode:", "v24@0:8q16", ui::noop1),
        m!("setRestorable:", "v20@0:8c16", ui::noop1),
        m!("invalidateShadow", "v16@0:8", ui::noop0),
        m!("setExcludedFromWindowsMenu:", "v20@0:8c16", ui::noop1),
        m!("setSharingType:", "v24@0:8Q16", ui::noop1),
        m!("sharingType", "Q16@0:8", ui::ret_zero_i64),
        m!("setRepresentedURL:", "v24@0:8@16", ui::noop1),
        m!("representedURL", "@16@0:8", ui::ret_nil),
        m!("setDocumentEdited:", "v20@0:8c16", ui::noop1),
        m!("isDocumentEdited", "c16@0:8", ui::ret_no),
        m!("setAutorecalculatesKeyViewLoop:", "v20@0:8c16", ui::noop1),
        m!("recalculateKeyViewLoop", "v16@0:8", ui::noop0),
        m!("setPreventsApplicationTerminationWhenModal:", "v20@0:8c16", ui::noop1),
        m!("setAllowsToolTipsWhenApplicationIsInactive:", "v20@0:8c16", ui::noop1),
        m!("setContentBorderThickness:forEdge:", "v32@0:8d16I24", ui::noop_f64_u64),
        m!("setFrameAutosaveName:", "c24@0:8@16", ui::ret_yes),
        m!("setIdentifier:", "v24@0:8@16", ui::noop1),
        m!("identifier", "@16@0:8", ui::ret_nil),
        m!("setAspectRatio:", "v32@0:8{CGSize=dd}16", ui::noop_size),
        m!("setResizeIncrements:", "v32@0:8{CGSize=dd}16", ui::noop_size),
        m!("disableCursorRects", "v16@0:8", ui::noop0),
        m!("enableCursorRects", "v16@0:8", ui::noop0),
        m!("invalidateCursorRectsForView:", "v24@0:8@16", ui::noop1),
        m!("resetCursorRects", "v16@0:8", ui::noop0),
        m!("disableScreenUpdatesUntilFlush", "v16@0:8", ui::noop0),
        m!("viewsNeedDisplay", "c16@0:8", ui::ret_no),
        m!("setViewsNeedDisplay:", "v20@0:8c16", ui::noop1),
        m!("isOnActiveSpace", "c16@0:8", ui::ret_yes),
        m!("isSheet", "c16@0:8", ui::ret_no),
        m!("isModalPanel", "c16@0:8", ui::ret_no),
        m!("worksWhenModal", "c16@0:8", ui::ret_no),
        m!("mouseLocationOutsideOfEventStream", "{CGPoint=dd}16@0:8", ui::zero_point),
        m!("registerForDraggedTypes:", "v24@0:8@16", ui::noop1),
        m!("unregisterDraggedTypes", "v16@0:8", ui::noop0),
        m!("toggleFullScreen:", "v24@0:8@16", ui::noop1),
        m!("setShowsResizeIndicator:", "v20@0:8c16", ui::noop1),
        m!("setPreservesContentDuringLiveResize:", "v20@0:8c16", ui::noop1),
        m!("setAllowsConcurrentViewDrawing:", "v20@0:8c16", ui::noop1),
        m!("setDisplaysWhenScreenProfileChanges:", "v20@0:8c16", ui::noop1),
        m!("windowController", "@16@0:8", ui::win_controller),
        m!("setWindowController:", "v24@0:8@16", ui::win_set_controller),
        m!("parentWindow", "@16@0:8", ui::ret_nil),
        m!("childWindows", "@16@0:8", ui::ret_empty_array),
        m!("addChildWindow:ordered:", "v32@0:8@16q24", ui::noop2),
        m!("removeChildWindow:", "v24@0:8@16", ui::noop1),
        m!("attachedSheet", "@16@0:8", ui::ret_nil),
        m!("sheets", "@16@0:8", ui::ret_empty_array),
        m!("occlusionState", "Q16@0:8", ui::win_occlusion_state),
        m!("deminiaturize:", "v24@0:8@16", ui::noop1),
        m!("miniaturize:", "v24@0:8@16", ui::noop1),
        m!("performMiniaturize:", "v24@0:8@16", ui::noop1),
        m!("zoom:", "v24@0:8@16", ui::noop1),
        m!("performZoom:", "v24@0:8@16", ui::noop1),
        m!("setIsZoomed:", "v20@0:8c16", ui::noop1),
        m!("setIsMiniaturized:", "v20@0:8c16", ui::noop1),
        m!("setIsVisible:", "v20@0:8c16", ui::noop1),
        m!("canHide", "c16@0:8", ui::ret_yes),
        m!("isExcludedFromWindowsMenu", "c16@0:8", ui::ret_no),
        m!(
            "constrainFrameRect:toScreen:",
            "{CGRect={CGPoint=dd}{CGSize=dd}}56@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16@48",
            ui::id_rect
        ),
        m!("setFrameTopLeftPoint:", "v32@0:8{CGPoint=dd}16", ui::noop_point),
        m!("makeKeyWindow", "v16@0:8", win_make_key_window),
        m!("makeMainWindow", "v16@0:8", win_make_main_window),
        m!("resignKeyWindow", "v16@0:8", ui::noop0),
        m!("resignMainWindow", "v16@0:8", ui::noop0),
        m!("windowTitlebarLayoutDirection", "q16@0:8", ui::ret_zero_i64),
        m!("tabbingMode", "q16@0:8", ui::ret_zero_i64),
        m!("tabbingIdentifier", "@16@0:8", ui::ret_nil),
        m!("setTabbingIdentifier:", "v24@0:8@16", ui::noop1),
        m!("animationBehavior", "q16@0:8", ui::ret_zero_i64),
        m!("isRestorable", "c16@0:8", ui::ret_no),
    ],
});
static NSVIEW_INST_METHODS: Shared<List<132>> = Shared(List {
    entsize: 24,
    count: 132,
    entries: [
        m!("init", "@16@0:8", view_init),
        m!("initWithFrame:", "@48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", view_init_with_frame),
        m!("initWithCoder:", "@24@0:8@16", ui::ret_self_1),
        m!("frame", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", view_frame),
        m!("setFrame:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", view_set_frame),
        m!("setFrameSize:", "v32@0:8{CGSize=dd}16", view_set_frame_size),
        m!("setFrameOrigin:", "v32@0:8{CGPoint=dd}16", view_set_frame_origin),
        m!("bounds", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", view_bounds),
        m!("setBounds:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", view_set_bounds),
        m!("setBoundsSize:", "v32@0:8{CGSize=dd}16", view_set_bounds_size),
        m!("setBoundsOrigin:", "v32@0:8{CGPoint=dd}16", view_set_bounds_origin),
        m!("isFlipped", "c16@0:8", view_is_flipped),
        m!("isHidden", "c16@0:8", view_is_hidden),
        m!("isHiddenOrHasHiddenAncestor", "c16@0:8", view_is_hidden),
        m!("setHidden:", "v20@0:8c16", view_set_hidden),
        m!("needsDisplay", "c16@0:8", view_needs_display),
        m!("setNeedsDisplay:", "v20@0:8c16", view_set_needs_display),
        m!("setNeedsDisplayInRect:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", view_set_needs_display_in_rect),
        m!("displayIfNeeded", "v16@0:8", view_display_if_needed),
        m!("wantsLayer", "c16@0:8", view_wants_layer),
        m!("setWantsLayer:", "v20@0:8c16", view_set_wants_layer),
        m!("wantsUpdateLayer", "c16@0:8", ui::ret_no),
        m!("updateLayer", "v16@0:8", ui::noop0),
        m!("drawRect:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", ui::noop_rect),
        m!("tag", "q16@0:8", view_tag),
        m!("setTag:", "v24@0:8q16", view_set_tag),
        m!("superview", "@16@0:8", ui::view_superview),
        m!("subviews", "@16@0:8", ui::view_subviews),
        m!("window", "@16@0:8", ui::view_window),
        m!("addSubview:", "v24@0:8@16", ui::view_add_subview),
        m!("addSubview:positioned:relativeTo:", "v40@0:8@16q24@32", ui::view_add_subview_pos),
        m!("removeFromSuperview", "v16@0:8", ui::view_remove_from_superview),
        m!("autoresizingMask", "Q16@0:8", ui::view_autoresizing),
        m!("setAutoresizingMask:", "v24@0:8Q16", ui::view_set_autoresizing),
        m!("autoresizesSubviews", "c16@0:8", ui::ret_yes),
        m!("setAutoresizesSubviews:", "v20@0:8c16", ui::noop1),
        m!("layer", "@16@0:8", ui::view_layer),
        m!("setLayer:", "v24@0:8@16", ui::view_set_layer),
        m!("makeBackingLayer", "@16@0:8", ui::view_make_backing_layer),
        m!("layerContentsRedrawPolicy", "q16@0:8", ui::ret_zero_i64),
        m!("setLayerContentsRedrawPolicy:", "v24@0:8q16", ui::noop1),
        m!("layerContentsPlacement", "q16@0:8", ui::ret_zero_i64),
        m!("setLayerContentsPlacement:", "v24@0:8q16", ui::noop1),
        m!("convertPoint:fromView:", "{CGPoint=dd}40@0:8{CGPoint=dd}16@32", ui::id_point),
        m!("convertPoint:toView:", "{CGPoint=dd}40@0:8{CGPoint=dd}16@32", ui::id_point),
        m!(
            "convertRect:fromView:",
            "{CGRect={CGPoint=dd}{CGSize=dd}}56@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16@48",
            ui::id_rect
        ),
        m!(
            "convertRect:toView:",
            "{CGRect={CGPoint=dd}{CGSize=dd}}56@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16@48",
            ui::id_rect
        ),
        m!("convertSize:fromView:", "{CGSize=dd}40@0:8{CGSize=dd}16@32", ui::id_size),
        m!("convertSize:toView:", "{CGSize=dd}40@0:8{CGSize=dd}16@32", ui::id_size),
        m!("visibleRect", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", view_bounds),
        m!("inLiveResize", "c16@0:8", ui::ret_no),
        m!("isOpaque", "c16@0:8", ui::ret_yes),
        m!("alphaValue", "d16@0:8", ui::ret_one_f64),
        m!("setAlphaValue:", "v24@0:8d16", ui::noop_f64),
        m!("appearance", "@16@0:8", ui::view_appearance),
        m!("setAppearance:", "v24@0:8@16", ui::view_set_appearance),
        m!("effectiveAppearance", "@16@0:8", ui::view_effective_appearance),
        m!("postsFrameChangedNotifications", "c16@0:8", ui::ret_yes),
        m!("setPostsFrameChangedNotifications:", "v20@0:8c16", ui::noop1),
        m!("postsBoundsChangedNotifications", "c16@0:8", ui::ret_yes),
        m!("setPostsBoundsChangedNotifications:", "v20@0:8c16", ui::noop1),
        m!("trackingAreas", "@16@0:8", ui::ret_empty_array),
        m!("addTrackingArea:", "v24@0:8@16", ui::noop1),
        m!("removeTrackingArea:", "v24@0:8@16", ui::noop1),
        m!("setToolTip:", "v24@0:8@16", ui::noop1),
        m!("registerForDraggedTypes:", "v24@0:8@16", ui::noop1),
        m!("unregisterDraggedTypes", "v16@0:8", ui::noop0),
        m!("layout", "v16@0:8", ui::noop0),
        m!("layoutSubtreeIfNeeded", "v16@0:8", ui::noop0),
        m!("needsLayout", "c16@0:8", ui::ret_no),
        m!("setNeedsLayout:", "v20@0:8c16", ui::noop1),
        m!("translatesAutoresizingMaskIntoConstraints", "c16@0:8", ui::ret_yes),
        m!("setTranslatesAutoresizingMaskIntoConstraints:", "v20@0:8c16", ui::noop1),
        m!("inputContext", "@16@0:8", ui::ret_nil),
        m!("enclosingScrollView", "@16@0:8", ui::ret_nil),
        m!("viewDidChangeEffectiveAppearance", "v16@0:8", ui::noop0),
        m!("viewDidChangeBackingProperties", "v16@0:8", ui::noop0),
        m!("viewWillDraw", "v16@0:8", ui::noop0),
        m!("viewDidMoveToSuperview", "v16@0:8", ui::noop0),
        m!("viewWillMoveToSuperview:", "v24@0:8@16", ui::noop1),
        m!("viewDidMoveToWindow", "v16@0:8", ui::noop0),
        m!("viewWillMoveToWindow:", "v24@0:8@16", ui::noop1),
        m!("viewWillStartLiveResize", "v16@0:8", ui::noop0),
        m!("viewDidEndLiveResize", "v16@0:8", ui::noop0),
        m!("resetCursorRects", "v16@0:8", ui::noop0),
        m!("discardCursorRects", "v16@0:8", ui::noop0),
        m!("addCursorRect:cursor:", "v56@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16@48", ui::noop_rect1),
        m!("hitTest:", "@32@0:8{CGPoint=dd}16", ui::ret_nil),
        m!("isDescendantOf:", "c24@0:8@16", ui::view_is_descendant_of),
        m!("setNextKeyView:", "v24@0:8@16", ui::noop1),
        m!("nextKeyView", "@16@0:8", ui::ret_nil),
        m!("canBecomeKeyView", "c16@0:8", ui::ret_yes),
        m!("setFocusRingType:", "v24@0:8Q16", ui::noop1),
        m!("focusRingType", "Q16@0:8", ui::ret_zero_i64),
        m!("lockFocus", "v16@0:8", ui::noop0),
        m!("unlockFocus", "v16@0:8", ui::noop0),
        m!("setWantsBestResolutionOpenGLSurface:", "v20@0:8c16", ui::noop1),
        m!("wantsBestResolutionOpenGLSurface", "c16@0:8", ui::ret_no),
        m!("setWantsExtendedDynamicRangeOpenGLSurface:", "v20@0:8c16", ui::noop1),
        m!("wantsExtendedDynamicRangeOpenGLSurface", "c16@0:8", ui::ret_no),
        m!("setCanDrawConcurrently:", "v20@0:8c16", ui::noop1),
        m!("canDrawConcurrently", "c16@0:8", ui::ret_no),
        m!("setAllowedTouchTypes:", "v24@0:8Q16", ui::noop1),
        m!("allowedTouchTypes", "Q16@0:8", ui::ret_zero_i64),
        m!("setAcceptsTouchEvents:", "v20@0:8c16", ui::noop1),
        m!("acceptsTouchEvents", "c16@0:8", ui::ret_no),
        m!("setWantsRestingTouches:", "v20@0:8c16", ui::noop1),
        m!("wantsRestingTouches", "c16@0:8", ui::ret_no),
        m!("setClipsToBounds:", "v20@0:8c16", ui::noop1),
        m!("clipsToBounds", "c16@0:8", ui::ret_no),
        m!("setIdentifier:", "v24@0:8@16", ui::noop1),
        m!("identifier", "@16@0:8", ui::ret_nil),
        m!("setContentHuggingPriority:forOrientation:", "v28@0:8f16q20", ui::noop_f32_i64),
        m!("sortSubviewsUsingFunction:context:", "v32@0:8^?16^v24", ui::noop2),
        m!("replaceSubview:with:", "v32@0:8@16@24", ui::noop2),
        m!("setSubviews:", "v24@0:8@16", ui::noop1),
        m!("viewWithTag:", "@24@0:8q16", ui::ret_nil1),
        m!("acceptsFirstMouse:", "c24@0:8@16", ui::ret_yes),
        m!("mouseDownCanMoveWindow", "c16@0:8", ui::ret_no),
        m!("isInFullScreenMode", "c16@0:8", ui::ret_no),
        m!("resizeSubviewsWithOldSize:", "v32@0:8{CGSize=dd}16", view_resize_subviews_with_old_size),
        m!("resizeWithOldSuperviewSize:", "v32@0:8{CGSize=dd}16", view_resize_with_old_superview_size),
        m!("viewDidHide", "v16@0:8", ui::noop0),
        m!("viewDidUnhide", "v16@0:8", ui::noop0),
        m!("updateTrackingAreas", "v16@0:8", ui::noop0),
        m!("performKeyEquivalent:", "c24@0:8@16", ui::ret_no1),
        m!("setLayerUsesCoreImageFilters:", "v20@0:8c16", ui::noop1),
        m!("layerUsesCoreImageFilters", "c16@0:8", ui::ret_no),
        m!("menuForEvent:", "@24@0:8@16", ui::ret_nil1),
        m!("accessibilityFocusedUIElement", "@16@0:8", ui::ret_nil),
        m!("accessibilityHitTest:", "@32@0:8{CGPoint=dd}16", ui::ret_nil),
        m!("setContentCompressionResistancePriority:forOrientation:", "v28@0:8f16q20", ui::noop_f32_i64),
    ],
});
extern "C" fn img_ret_nil(_this: u64, _cmd: u64) -> u64 {
    0
}
extern "C" fn img_ret_nil1(_this: u64, _cmd: u64, _a: u64) -> u64 {
    0
}
extern "C" fn img_ret_nil2(_this: u64, _cmd: u64, _a: u64, _b: u64) -> u64 {
    0
}
extern "C" fn img_init_self(this: u64, _cmd: u64, _a: u64) -> u64 {
    this
}
extern "C" fn img_init_size(this: u64, _cmd: u64, _sz: Size) -> u64 {
    this
}
extern "C" fn img_size(_this: u64, _cmd: u64) -> Size {
    Size { width: 16.0, height: 16.0 }
}
extern "C" fn img_set_size(_this: u64, _cmd: u64, _sz: Size) {}
extern "C" fn img_no(_this: u64, _cmd: u64) -> i8 {
    0
}
extern "C" fn img_noop1(_this: u64, _cmd: u64, _a: u64) {}
extern "C" fn img_copy(this: u64, _cmd: u64, _zone: u64) -> u64 {
    // SAFETY: `copyWithZone:` returns a +1 retained object.
    unsafe { objc_retain(this) }
}
extern "C" fn img_with_size_handler(_cls: u64, _cmd: u64, _sz: Size, _flipped: i8, _handler: u64) -> u64 {
    let obj = alloc_obj(&NSIMAGE_CLASS.0);
    // SAFETY: autorelease freshly allocated NSImage.
    unsafe { objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast())) }
}

static NSIMAGE_CLS_METHODS: Shared<List<3>> = Shared(List {
    entsize: 24,
    count: 3,
    entries: [
        m!("imageWithSystemSymbolName:accessibilityDescription:", "@32@0:8@16@24", img_ret_nil2),
        m!("imageNamed:", "@24@0:8@16", img_ret_nil1),
        m!("imageWithSize:flipped:drawingHandler:", "@44@0:8{CGSize=dd}16c32@?36", img_with_size_handler),
    ],
});
static NSIMAGE_INST_METHODS: Shared<List<19>> = Shared(List {
    entsize: 24,
    count: 19,
    entries: [
        m!("initWithSize:", "@32@0:8{CGSize=dd}16", img_init_size),
        m!("initWithData:", "@24@0:8@16", img_init_self),
        m!("initWithContentsOfFile:", "@24@0:8@16", img_init_self),
        m!("initWithCGImage:size:", "@40@0:8^{CGImage=}16{CGSize=dd}24", img_init_self),
        m!("size", "{CGSize=dd}16@0:8", img_size),
        m!("setSize:", "v32@0:8{CGSize=dd}16", img_set_size),
        m!("isTemplate", "c16@0:8", img_no),
        m!("setTemplate:", "v20@0:8c16", img_noop1),
        m!("isValid", "c16@0:8", ui::ret_yes),
        m!("addRepresentation:", "v24@0:8@16", img_noop1),
        m!("representations", "@16@0:8", ws_running_apps),
        m!("TIFFRepresentation", "@16@0:8", img_ret_nil),
        m!(
            "CGImageForProposedRect:context:hints:",
            "^{CGImage=}40@0:8^{CGRect={CGPoint=dd}{CGSize=dd}}16@24@32",
            ui::dummy_cgimage
        ),
        m!("bestRepresentationForRect:context:hints:", "@64@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16@48@56", ui::ret_nil),
        m!("lockFocus", "v16@0:8", ui::noop0),
        m!("unlockFocus", "v16@0:8", ui::noop0),
        m!("setName:", "c24@0:8@16", ui::ret_yes),
        m!("imageWithSymbolConfiguration:", "@24@0:8@16", img_init_self),
        m!("copyWithZone:", "@24@0:8^{_NSZone=}16", img_copy),
    ],
});

extern "C" fn appearance_named(_cls: u64, _cmd: u64, _name: u64) -> u64 {
    appearance_current(0, 0)
}
extern "C" fn appearance_name(_this: u64, _cmd: u64) -> u64 {
    (&raw const DATA_APP_AQUA) as u64
}
extern "C" fn appearance_best_match(_this: u64, _cmd: u64, _names: u64) -> u64 {
    (&raw const DATA_APP_AQUA) as u64
}
extern "C" fn appearance_perform(_this: u64, _cmd: u64, block: u64) {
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

static NSAPPEARANCE_CLS_METHODS: Shared<List<4>> = Shared(List {
    entsize: 24,
    count: 4,
    entries: [
        m!("currentDrawingAppearance", "@16@0:8", appearance_current),
        m!("currentAppearance", "@16@0:8", appearance_current),
        m!("setCurrentAppearance:", "v24@0:8@16", app_noop1),
        m!("appearanceNamed:", "@24@0:8@16", appearance_named),
    ],
});
static NSAPPEARANCE_INST_METHODS: Shared<List<3>> = Shared(List {
    entsize: 24,
    count: 3,
    entries: [
        m!("name", "@16@0:8", appearance_name),
        m!("bestMatchFromAppearancesWithNames:", "@24@0:8@16", appearance_best_match),
        m!("performAsCurrentDrawingAppearance:", "v24@0:8@?16", appearance_perform),
    ],
});
static NSPB_CLS_METHODS: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [m!("generalPasteboard", "@16@0:8", pb_general), m!("pasteboardWithName:", "@24@0:8@16", pb_with_name)],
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
static WS_NOTIF_CENTER: AtomicU64 = AtomicU64::new(0);

extern "C" fn ws_notification_center(_this: u64, _cmd: u64) -> u64 {
    let cur = WS_NOTIF_CENTER.load(Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    // SAFETY: instantiate an `NSNotificationCenter` for `NSWorkspace`.
    let nc = unsafe {
        let cls = objc_getClass(c"NSNotificationCenter".as_ptr().cast());
        if cls != 0 {
            let inst = objc_msgSend(cls, sel_registerName(c"alloc".as_ptr().cast()));
            objc_msgSend(inst, sel_registerName(c"init".as_ptr().cast()))
        } else {
            0
        }
    };
    if nc != 0 {
        WS_NOTIF_CENTER.store(nc, Ordering::Release);
    }
    nc
}

extern "C" fn ws_ret_no(_this: u64, _cmd: u64) -> i8 {
    0
}

extern "C" fn ws_ret_nil(_this: u64, _cmd: u64) -> u64 {
    0
}

extern "C" fn ws_running_apps(_this: u64, _cmd: u64) -> u64 {
    // SAFETY: returns an empty autoreleased `NSArray`.
    unsafe {
        let cls = objc_getClass(c"NSArray".as_ptr().cast());
        if cls != 0 { objc_msgSend(cls, sel_registerName(c"array".as_ptr().cast())) } else { 0 }
    }
}

extern "C" fn ws_frontmost_app(_this: u64, _cmd: u64) -> u64 {
    running_app_current(0, 0)
}

extern "C" fn running_app_pid(_this: u64, _cmd: u64) -> i32 {
    1
}

extern "C" fn running_app_yes(_this: u64, _cmd: u64) -> i8 {
    1
}

extern "C" fn running_app_no(_this: u64, _cmd: u64) -> i8 {
    0
}

extern "C" fn running_app_zero(_this: u64, _cmd: u64) -> i64 {
    0
}

extern "C" fn running_app_activate(_this: u64, _cmd: u64, _opts: u64) -> i8 {
    1
}

static NSWS_CLS_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("sharedWorkspace", "@16@0:8", ws_shared)] });
static NSWS_INST_METHODS: Shared<List<18>> = Shared(List {
    entsize: 24,
    count: 18,
    entries: [
        m!("notificationCenter", "@16@0:8", ws_notification_center),
        m!("accessibilityDisplayShouldIncreaseContrast", "c16@0:8", ws_ret_no),
        m!("accessibilityDisplayShouldDifferentiateWithoutColor", "c16@0:8", ws_ret_no),
        m!("accessibilityDisplayShouldReduceTransparency", "c16@0:8", ws_ret_no),
        m!("accessibilityDisplayShouldReduceMotion", "c16@0:8", ws_ret_no),
        m!("accessibilityDisplayShouldInvertColors", "c16@0:8", ws_ret_no),
        m!("isVoiceOverEnabled", "c16@0:8", ws_ret_no),
        m!("isSwitchControlEnabled", "c16@0:8", ws_ret_no),
        m!("runningApplications", "@16@0:8", ws_running_apps),
        m!("frontmostApplication", "@16@0:8", ws_frontmost_app),
        m!("activeApplication", "@16@0:8", ws_ret_nil),
        m!("URLForApplicationToOpenURL:", "@24@0:8@16", ui::ret_nil1),
        m!("URLForApplicationWithBundleIdentifier:", "@24@0:8@16", ui::ret_nil1),
        m!("URLsForApplicationsToOpenURL:", "@24@0:8@16", ui::ret_empty_array1),
        m!("URLForApplicationToOpenContentType:", "@24@0:8@16", ui::ret_nil1),
        m!("openURL:", "c24@0:8@16", ui::ret_no1),
        m!("iconForFile:", "@24@0:8@16", ui::ret_nil1),
        m!("fullPathForApplication:", "@24@0:8@16", ui::ret_nil1),
    ],
});
static NSRA_CLS_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("currentApplication", "@16@0:8", running_app_current)] });
static NSRA_INST_METHODS: Shared<List<8>> = Shared(List {
    entsize: 24,
    count: 8,
    entries: [
        m!("isActive", "c16@0:8", running_app_is_active),
        m!("processIdentifier", "i16@0:8", running_app_pid),
        m!("activationPolicy", "q16@0:8", running_app_zero),
        m!("isHidden", "c16@0:8", running_app_no),
        m!("isFinishedLaunching", "c16@0:8", running_app_yes),
        m!("isTerminated", "c16@0:8", running_app_no),
        m!("activateWithOptions:", "c24@0:8Q16", running_app_activate),
        m!("bundleIdentifier", "@16@0:8", ws_ret_nil),
    ],
});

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
define_class!(
    "NSResponder",
    NSRESPONDER_CLASS,
    NSRESPONDER_META,
    NSRESPONDER_RO,
    NSRESPONDER_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const ui::NSRESPONDER_INST_METHODS.0 as *const u8,
    core::ptr::null()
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
define_class!(
    "NSScroller",
    NSSCROLLER_CLASS,
    NSSCROLLER_META,
    NSSCROLLER_RO,
    NSSCROLLER_META_RO,
    &raw const NSCONTROL_CLASS.0,
    &raw const NSCONTROL_META.0,
    &raw const ui::NSSCROLLER_INST_METHODS.0 as *const u8,
    &raw const ui::NSSCROLLER_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSVisualEffectView",
    NSVISUALEFFECTVIEW_CLASS,
    NSVISUALEFFECTVIEW_META,
    NSVISUALEFFECTVIEW_RO,
    NSVISUALEFFECTVIEW_META_RO,
    &raw const NSVIEW_CLASS.0,
    &raw const NSVIEW_META.0,
    &raw const glass::NSVISUALEFFECTVIEW_INST_METHODS.0 as *const u8,
    core::ptr::null()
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
    &raw const color::NSCOLOR_INST_METHODS.0 as *const u8,
    &raw const color::NSCOLOR_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSColorSpace",
    NSCOLORSPACE_CLASS,
    NSCOLORSPACE_META,
    NSCOLORSPACE_RO,
    NSCOLORSPACE_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const color::NSCOLORSPACE_INST_METHODS.0 as *const u8,
    &raw const color::NSCOLORSPACE_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSFont",
    NSFONT_CLASS,
    NSFONT_META,
    NSFONT_RO,
    NSFONT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const color::NSFONT_INST_METHODS.0 as *const u8,
    &raw const color::NSFONT_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSFontDescriptor",
    NSFONTDESCRIPTOR_CLASS,
    NSFONTDESCRIPTOR_META,
    NSFONTDESCRIPTOR_RO,
    NSFONTDESCRIPTOR_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const color::NSFONTDESC_INST_METHODS.0 as *const u8,
    &raw const color::NSFONTDESC_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSFontManager",
    NSFONTMANAGER_CLASS,
    NSFONTMANAGER_META,
    NSFONTMANAGER_RO,
    NSFONTMANAGER_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const color::NSFONTMGR_INST_METHODS.0 as *const u8,
    &raw const color::NSFONTMGR_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSAppearance",
    NSAPPEARANCE_CLASS,
    NSAPPEARANCE_META,
    NSAPPEARANCE_RO,
    NSAPPEARANCE_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const NSAPPEARANCE_INST_METHODS.0 as *const u8,
    &raw const NSAPPEARANCE_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSEvent",
    NSEVENT_CLASS,
    NSEVENT_META,
    NSEVENT_RO,
    NSEVENT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const ui::NSEVENT_INST_METHODS.0 as *const u8,
    &raw const ui::NSEVENT_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSMenu",
    NSMENU_CLASS,
    NSMENU_META,
    NSMENU_RO,
    NSMENU_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const menu::NSMENU_INST_METHODS.0 as *const u8,
    &raw const menu::NSMENU_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSMenuItem",
    NSMENUITEM_CLASS,
    NSMENUITEM_META,
    NSMENUITEM_RO,
    NSMENUITEM_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const menu::NSMENUITEM_INST_METHODS.0 as *const u8,
    &raw const menu::NSMENUITEM_CLS_METHODS.0 as *const u8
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
define_class!(
    "NSGraphicsContext",
    NSGRAPHICSCONTEXT_CLASS,
    NSGRAPHICSCONTEXT_META,
    NSGRAPHICSCONTEXT_RO,
    NSGRAPHICSCONTEXT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const ui::NSGFXCTX_INST_METHODS.0 as *const u8,
    &raw const ui::NSGFXCTX_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSBitmapImageRep",
    NSBITMAPIMAGEREP_CLASS,
    NSBITMAPIMAGEREP_META,
    NSBITMAPIMAGEREP_RO,
    NSBITMAPIMAGEREP_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const ui::NSBITMAPREP_INST_METHODS.0 as *const u8,
    &raw const ui::NSBITMAPREP_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSImage",
    NSIMAGE_CLASS,
    NSIMAGE_META,
    NSIMAGE_RO,
    NSIMAGE_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const NSIMAGE_INST_METHODS.0 as *const u8,
    &raw const NSIMAGE_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSWorkspace",
    NSWORKSPACE_CLASS,
    NSWORKSPACE_META,
    NSWORKSPACE_RO,
    NSWORKSPACE_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const NSWS_INST_METHODS.0 as *const u8,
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
define_class!(
    "NSAnimationContext",
    NSANIMATIONCONTEXT_CLASS,
    NSANIMATIONCONTEXT_META,
    NSANIMATIONCONTEXT_RO,
    NSANIMATIONCONTEXT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const ui::NSANIMCTX_INST_METHODS.0 as *const u8,
    &raw const ui::NSANIMCTX_CLS_METHODS.0 as *const u8
);
define_class!(
    "NSTrackingArea",
    NSTRACKINGAREA_CLASS,
    NSTRACKINGAREA_META,
    NSTRACKINGAREA_RO,
    NSTRACKINGAREA_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const ui::NSTRACKINGAREA_INST_METHODS.0 as *const u8,
    core::ptr::null()
);
define_class!(
    "NSViewController",
    NSVIEWCONTROLLER_CLASS,
    NSVIEWCONTROLLER_META,
    NSVIEWCONTROLLER_RO,
    NSVIEWCONTROLLER_META_RO,
    &raw const NSRESPONDER_CLASS.0,
    &raw const NSRESPONDER_META.0,
    &raw const ui::NSVIEWCTRL_INST_METHODS.0 as *const u8,
    core::ptr::null()
);
define_class!(
    "NSWindowController",
    NSWINDOWCONTROLLER_CLASS,
    NSWINDOWCONTROLLER_META,
    NSWINDOWCONTROLLER_RO,
    NSWINDOWCONTROLLER_META_RO,
    &raw const NSRESPONDER_CLASS.0,
    &raw const NSRESPONDER_META.0,
    &raw const ui::NSWINCTRL_INST_METHODS.0 as *const u8,
    core::ptr::null()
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
define_class!(
    "NSToolbar",
    NSTOOLBAR_CLASS,
    NSTOOLBAR_META,
    NSTOOLBAR_RO,
    NSTOOLBAR_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const ui::NSTOOLBAR_INST_METHODS.0 as *const u8,
    core::ptr::null()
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
