//! Poly's own `QuartzCore.framework`: a thin Mach-O dylib shim built for
//! `x86_64-apple-darwin` and linked via `rust-lld -flavor darwin` against
//! Poly's `libSystem`, `libobjc`, and `CoreFoundation`.
//!
//! Exports all 21 symbols Chrome for macOS imports from
//! `/System/Library/Frameworks/QuartzCore.framework/Versions/A/QuartzCore`
//! (`docs/macos/chrome-mac-imports.md`). Core layer tree, `CATransaction`,
//! `CAMetalLayer` swapchain ring, and premultiplied BGRA8 compositor logic
//! live in `poly_cg::ca_layer` and `poly_iosurface`.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, Ordering};
use poly_appkit::geometry::Transform3D;
use poly_appkit::quartzcore::{
    CA_DYNAMIC_RANGE_HIGH, CA_DYNAMIC_RANGE_STANDARD, CA_FILTER_LINEAR, CA_FILTER_NEAREST, CA_GRAVITY_TOP_LEFT,
    CA_TRANSACTION_DISABLE_ACTIONS,
};
use poly_cg::ca_layer::{LayerContents, LayerId, LayerTree};
use poly_cg::color::Rgba;
use poly_cg::context::Image;
use poly_cg::geom::{Point, Rect, Size};
use poly_iosurface::SurfaceStore;

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
    fn dlsym(handle: *mut c_void, symbol: *const u8) -> *mut c_void;
    fn CFAbsoluteTimeGetCurrent() -> f64;
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFRelease(cf: *const c_void);
    fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
    fn CFDataGetLength(data: *const c_void) -> isize;
    fn class_createInstance(cls: u64, extra_bytes: usize) -> u64;
    fn sel_registerName(name: *const u8) -> u64;
    fn objc_msgSend(obj: u64, sel: u64) -> u64;
    fn _Block_copy(a_block: *const c_void) -> *mut c_void;
    fn _Block_release(a_block: *const c_void);
    static __CFConstantStringClassReference: u8;
    #[link_name = "OBJC_CLASS_$_NSObject"]
    static OBJC_CLASS_NSOBJECT: ClassObj;
    #[link_name = "OBJC_METACLASS_$_NSObject"]
    static OBJC_METACLASS_NSOBJECT: ClassObj;
    #[link_name = "_objc_empty_cache"]
    static OBJC_EMPTY_CACHE: u64;
}

const RTLD_DEFAULT: *mut c_void = (-2isize) as *mut c_void;

unsafe fn resolve_sym(name: &[u8]) -> *mut c_void {
    // SAFETY: `name` is NUL-terminated; `RTLD_DEFAULT` searches loaded Mach-O images.
    unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) }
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
    let msg = b"quartzcore[poly]: internal error\n";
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

cfstr_export!(kCAFilterLinear, DATA_FILTER_LINEAR, CA_FILTER_LINEAR);
cfstr_export!(kCAFilterNearest, DATA_FILTER_NEAREST, CA_FILTER_NEAREST);
cfstr_export!(kCAGravityTopLeft, DATA_GRAVITY_TOP_LEFT, CA_GRAVITY_TOP_LEFT);
cfstr_export!(kCATransactionDisableActions, DATA_TX_DISABLE_ACTIONS, CA_TRANSACTION_DISABLE_ACTIONS);
cfstr_export!(CADynamicRangeStandard, DATA_DR_STANDARD, CA_DYNAMIC_RANGE_STANDARD);
cfstr_export!(CADynamicRangeHigh, DATA_DR_HIGH, CA_DYNAMIC_RANGE_HIGH);

/// `_CATransform3DIdentity`.
#[unsafe(no_mangle)]
pub static CATransform3DIdentity: Transform3D = Transform3D::IDENTITY;

/// `_CATransform3DMakeTranslation`.
#[unsafe(no_mangle)]
pub extern "C" fn CATransform3DMakeTranslation(tx: f64, ty: f64, tz: f64) -> Transform3D {
    Transform3D::make_translation(tx, ty, tz)
}

/// `_CACurrentMediaTime`.
#[unsafe(no_mangle)]
pub extern "C" fn CACurrentMediaTime() -> f64 {
    // SAFETY: plain C call into CoreFoundation.
    unsafe { CFAbsoluteTimeGetCurrent() }
}

// ---------------------------------------------------------------------------
// Global state for CALayer, CAMetalLayer, CAContext, DisplayLink, Transaction
// ---------------------------------------------------------------------------

/// Internal Objective-C object returned by `[CAMetalLayer nextDrawable]` so
/// `objc_msgSend` calls such as `[drawable present]` dispatch safely.
#[repr(C)]
struct DrawableObj {
    isa: *const ClassObj,
    layer_obj: u64,
    layer_id: LayerId,
    surface_id: u32,
}
// SAFETY: guarded by `LOCKED` when mutated; `isa` points to immutable class object.
unsafe impl Send for DrawableObj {}

struct DisplayLinkState {
    preferred_fps: isize,
    paused: bool,
    invalidated: bool,
    timestamp: f64,
}

struct ContextState {
    context_id: u32,
    layer_obj: u64,
    invalidated: bool,
}

struct BackdropLayerState {
    enabled: bool,
    window_server_aware: bool,
    scale: f64,
    bleed_amount: f64,
    allows_in_place_filtering: bool,
    group_name: u64,
}

impl Default for BackdropLayerState {
    fn default() -> Self {
        Self {
            enabled: true,
            window_server_aware: true,
            scale: 1.0,
            bleed_amount: 0.0,
            allows_in_place_filtering: false,
            group_name: 0,
        }
    }
}

struct CaState {
    layers: LayerTree,
    surfaces: SurfaceStore,
    obj_to_layer: BTreeMap<u64, LayerId>,
    layer_to_obj: BTreeMap<LayerId, u64>,
    contents_handles: BTreeMap<LayerId, u64>,
    bg_color_handles: BTreeMap<LayerId, u64>,
    host_context_ids: BTreeMap<LayerId, u32>,
    metal_devices: BTreeMap<LayerId, u64>,
    backdrop_layers: BTreeMap<LayerId, BackdropLayerState>,
    drawable_objs: BTreeMap<(LayerId, u32), Box<DrawableObj>>,
    contexts: BTreeMap<u64, ContextState>,
    next_context_id: u32,
    display_links: BTreeMap<u64, DisplayLinkState>,
    /// Commit handlers registered via `+[CATransaction addCommitHandler:forPhase:]` as `(phase, copied_block_ptr)`.
    commit_handlers: Vec<(u32, usize)>,
    /// Completion blocks registered via `+[CATransaction setCompletionBlock:]`.
    completion_blocks: Vec<usize>,
}

#[repr(C)]
struct BlockLiteral {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: Option<unsafe extern "C" fn(*mut c_void)>,
}

fn invoke_and_release_block(ptr: usize) {
    if ptr == 0 {
        return;
    }
    let blk = ptr as *mut c_void;
    // SAFETY: `blk` was copied via `_Block_copy` and conforms to the Clang Block ABI.
    let invoke = unsafe { (*(blk as *const BlockLiteral)).invoke };
    if let Some(f) = invoke {
        // SAFETY: invoking a valid `void (^)(void)` block.
        unsafe { f(blk) };
    }
    // SAFETY: balances `_Block_copy`.
    unsafe { _Block_release(blk) };
}

fn drain_tx_handlers() {
    for _ in 0..8 {
        let (mut handlers, completions) = {
            let mut st = lock();
            if st.commit_handlers.is_empty() && st.completion_blocks.is_empty() {
                break;
            }
            (core::mem::take(&mut st.commit_handlers), core::mem::take(&mut st.completion_blocks))
        };
        handlers.sort_by_key(|&(phase, _)| phase);
        for (_, ptr) in handlers {
            invoke_and_release_block(ptr);
        }
        for ptr in completions {
            invoke_and_release_block(ptr);
        }
    }
}

static LOCKED: AtomicBool = AtomicBool::new(false);
struct StateCell(core::cell::UnsafeCell<Option<CaState>>);
// SAFETY: guarded by `LOCKED`.
unsafe impl Sync for StateCell {}
static STATE: StateCell = StateCell(core::cell::UnsafeCell::new(None));

struct Guard;
impl core::ops::Deref for Guard {
    type Target = CaState;
    fn deref(&self) -> &CaState {
        // SAFETY: lock held and initialized in `lock()`.
        unsafe { (*STATE.0.get()).as_ref().unwrap_unchecked() }
    }
}
impl core::ops::DerefMut for Guard {
    fn deref_mut(&mut self) -> &mut CaState {
        // SAFETY: lock held and exclusively owned.
        unsafe { (*STATE.0.get()).as_mut().unwrap_unchecked() }
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        LOCKED.store(false, Ordering::Release);
    }
}

fn lock() -> Guard {
    while LOCKED.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: lock is held.
    unsafe {
        let s = &mut *STATE.0.get();
        if s.is_none() {
            *s = Some(CaState {
                layers: LayerTree::new(),
                surfaces: SurfaceStore::new(),
                obj_to_layer: BTreeMap::new(),
                layer_to_obj: BTreeMap::new(),
                contents_handles: BTreeMap::new(),
                bg_color_handles: BTreeMap::new(),
                host_context_ids: BTreeMap::new(),
                metal_devices: BTreeMap::new(),
                backdrop_layers: BTreeMap::new(),
                drawable_objs: BTreeMap::new(),
                contexts: BTreeMap::new(),
                next_context_id: 1,
                display_links: BTreeMap::new(),
                commit_handlers: Vec::new(),
                completion_blocks: Vec::new(),
            });
        }
    }
    Guard
}

fn ensure_layer(st: &mut CaState, obj: u64) -> LayerId {
    if let Some(&id) = st.obj_to_layer.get(&obj) {
        return id;
    }
    let id = st.layers.create_layer();
    st.obj_to_layer.insert(obj, id);
    st.layer_to_obj.insert(id, obj);
    id
}

fn ensure_context(st: &mut CaState, obj: u64) -> &mut ContextState {
    if !st.contexts.contains_key(&obj) {
        let cid = st.next_context_id;
        st.next_context_id = st.next_context_id.wrapping_add(1).max(1);
        st.contexts.insert(obj, ContextState { context_id: cid, layer_obj: 0, invalidated: false });
    }
    st.contexts.get_mut(&obj).expect("inserted")
}

fn ensure_display_link(st: &mut CaState, obj: u64) -> &mut DisplayLinkState {
    st.display_links.entry(obj).or_insert_with(|| DisplayLinkState {
        preferred_fps: 60,
        paused: false,
        invalidated: false,
        timestamp: CACurrentMediaTime(),
    })
}

// ---------------------------------------------------------------------------
// Objective-C method implementations
// ---------------------------------------------------------------------------

extern "C" fn ca_layer_init(this: u64, _cmd: u64) -> u64 {
    if this != 0 {
        let mut st = lock();
        ensure_layer(&mut st, this);
    }
    this
}

extern "C" fn ca_layer_frame(this: u64, _cmd: u64) -> Rect {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.get(id).map_or(Rect::ZERO, |l| l.frame())
}

extern "C" fn ca_layer_set_frame(this: u64, _cmd: u64, frame: Rect) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.set_frame(id, frame);
}

extern "C" fn ca_layer_bounds(this: u64, _cmd: u64) -> Rect {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.get(id).map_or(Rect::ZERO, |l| l.bounds)
}

extern "C" fn ca_layer_set_bounds(this: u64, _cmd: u64, bounds: Rect) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    if let Some(l) = st.layers.get_mut(id) {
        l.bounds = bounds;
    }
    st.layers.mark_dirty(id);
}

extern "C" fn ca_layer_position(this: u64, _cmd: u64) -> Point {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.get(id).map_or(Point::ZERO, |l| l.position)
}

extern "C" fn ca_layer_set_position(this: u64, _cmd: u64, position: Point) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    if let Some(l) = st.layers.get_mut(id) {
        l.position = position;
    }
    st.layers.mark_dirty(id);
}

extern "C" fn ca_layer_anchor_point(this: u64, _cmd: u64) -> Point {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.get(id).map_or(Point::new(0.5, 0.5), |l| l.anchor_point)
}

extern "C" fn ca_layer_set_anchor_point(this: u64, _cmd: u64, anchor: Point) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    if let Some(l) = st.layers.get_mut(id) {
        l.anchor_point = anchor;
    }
    st.layers.mark_dirty(id);
}

extern "C" fn ca_layer_z_position(this: u64, _cmd: u64) -> f64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.get(id).map_or(0.0, |l| l.z_position)
}

extern "C" fn ca_layer_set_z_position(this: u64, _cmd: u64, z: f64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.set_z_position(id, z);
}

fn decode_cg_color(color: u64) -> Option<Rgba> {
    if color == 0 {
        return None;
    }
    // SAFETY: dynamically resolve CoreGraphics `CGColorGetNumberOfComponents` / `CGColorGetComponents`.
    unsafe {
        let n_fn = resolve_sym(b"CGColorGetNumberOfComponents\0");
        let c_fn = resolve_sym(b"CGColorGetComponents\0");
        if n_fn.is_null() || c_fn.is_null() {
            return None;
        }
        let get_n: extern "C" fn(*const c_void) -> usize = core::mem::transmute(n_fn);
        let get_c: extern "C" fn(*const c_void) -> *const f64 = core::mem::transmute(c_fn);
        let n = get_n(color as *const c_void);
        let ptr = get_c(color as *const c_void);
        if ptr.is_null() || n == 0 {
            return None;
        }
        let comps = core::slice::from_raw_parts(ptr, n.min(4));
        match comps.len() {
            1 => Some(Rgba::new(comps[0], comps[0], comps[0], 1.0)),
            2 => Some(Rgba::new(comps[0], comps[0], comps[0], comps[1])),
            3 => Some(Rgba::new(comps[0], comps[1], comps[2], 1.0)),
            _ => Some(Rgba::new(comps[0], comps[1], comps[2], comps[3])),
        }
    }
}

fn decode_contents_image(handle: u64) -> Option<Image> {
    if handle == 0 {
        return None;
    }
    let cf = handle as *const c_void;
    // SAFETY: query `CFGetTypeID` and inspect `IOSurfaceRef` or `CGImageRef` via loaded frameworks.
    unsafe {
        let tid = CFGetTypeID(cf);
        let io_tid_fn = resolve_sym(b"IOSurfaceGetTypeID\0");
        if !io_tid_fn.is_null() {
            let io_tid: extern "C" fn() -> usize = core::mem::transmute(io_tid_fn);
            if tid == io_tid() {
                let w_fn = resolve_sym(b"IOSurfaceGetWidth\0");
                let h_fn = resolve_sym(b"IOSurfaceGetHeight\0");
                let bpr_fn = resolve_sym(b"IOSurfaceGetBytesPerRow\0");
                let base_fn = resolve_sym(b"IOSurfaceGetBaseAddress\0");
                if !w_fn.is_null() && !h_fn.is_null() && !bpr_fn.is_null() && !base_fn.is_null() {
                    let get_w: extern "C" fn(*const c_void) -> usize = core::mem::transmute(w_fn);
                    let get_h: extern "C" fn(*const c_void) -> usize = core::mem::transmute(h_fn);
                    let get_bpr: extern "C" fn(*const c_void) -> usize = core::mem::transmute(bpr_fn);
                    let get_base: extern "C" fn(*const c_void) -> *const u8 = core::mem::transmute(base_fn);
                    let w = get_w(cf);
                    let h = get_h(cf);
                    let bpr = get_bpr(cf);
                    let base = get_base(cf);
                    if w > 0 && h > 0 && w <= 4096 && h <= 4096 && bpr >= w * 4 && !base.is_null() {
                        let total = bpr.checked_mul(h)?;
                        let data = core::slice::from_raw_parts(base, total).to_vec();
                        return Image::from_bgra8(w, h, bpr, data);
                    }
                }
                return None;
            }
        }
        let img_tid_fn = resolve_sym(b"CGImageGetTypeID\0");
        if !img_tid_fn.is_null() {
            let img_tid: extern "C" fn() -> usize = core::mem::transmute(img_tid_fn);
            if tid == img_tid() {
                let w_fn = resolve_sym(b"CGImageGetWidth\0");
                let h_fn = resolve_sym(b"CGImageGetHeight\0");
                let bpr_fn = resolve_sym(b"CGImageGetBytesPerRow\0");
                let prov_fn = resolve_sym(b"CGImageGetDataProvider\0");
                let copy_fn = resolve_sym(b"CGDataProviderCopyData\0");
                if !w_fn.is_null() && !h_fn.is_null() && !bpr_fn.is_null() && !prov_fn.is_null() && !copy_fn.is_null() {
                    let get_w: extern "C" fn(*const c_void) -> usize = core::mem::transmute(w_fn);
                    let get_h: extern "C" fn(*const c_void) -> usize = core::mem::transmute(h_fn);
                    let get_bpr: extern "C" fn(*const c_void) -> usize = core::mem::transmute(bpr_fn);
                    let get_prov: extern "C" fn(*const c_void) -> *const c_void = core::mem::transmute(prov_fn);
                    let copy_data: extern "C" fn(*const c_void) -> *const c_void = core::mem::transmute(copy_fn);
                    let w = get_w(cf);
                    let h = get_h(cf);
                    let bpr = get_bpr(cf);
                    let prov = get_prov(cf);
                    if w > 0 && h > 0 && w <= 4096 && h <= 4096 && bpr >= w * 4 && !prov.is_null() {
                        let cf_data = copy_data(prov);
                        if !cf_data.is_null() {
                            let ptr = CFDataGetBytePtr(cf_data);
                            let len = CFDataGetLength(cf_data).max(0) as usize;
                            let need = bpr.saturating_mul(h);
                            let img = if !ptr.is_null() && len >= need {
                                let data = core::slice::from_raw_parts(ptr, need).to_vec();
                                Image::from_bgra8(w, h, bpr, data)
                            } else {
                                None
                            };
                            CFRelease(cf_data);
                            return img;
                        }
                    }
                }
            }
        }
    }
    None
}

fn refresh_subtree_contents(st: &mut CaState, id: LayerId, hosted_roots: &mut Vec<LayerId>, depth: usize) {
    if depth >= 32 {
        return;
    }
    if let Some(&handle) = st.contents_handles.get(&id) {
        if handle == 0 {
            if let Some(l) = st.layers.get_mut(id) {
                l.contents = LayerContents::None;
            }
        } else if let Some(img) = decode_contents_image(handle) {
            st.layers.set_contents_image(id, img);
        }
    }
    if let Some(&cid) = st.host_context_ids.get(&id)
        && cid != 0
    {
        let remote_obj = st
            .contexts
            .values()
            .find(|c| c.context_id == cid && !c.invalidated && c.layer_obj != 0)
            .map(|c| c.layer_obj);
        if let Some(obj) = remote_obj {
            let remote_id = ensure_layer(st, obj);
            if remote_id != id && !hosted_roots.contains(&remote_id) {
                hosted_roots.push(remote_id);
                refresh_subtree_contents(st, remote_id, hosted_roots, depth + 1);
            }
        }
    }
    let children: Vec<LayerId> = st.layers.get(id).map(|l| l.sublayers.clone()).unwrap_or_default();
    for child in children {
        refresh_subtree_contents(st, child, hosted_roots, depth + 1);
    }
}

extern "C" fn ca_layer_contents(this: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.contents_handles.get(&id).copied().unwrap_or(0)
}

extern "C" fn ca_layer_set_contents(this: u64, _cmd: u64, contents: u64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.contents_handles.insert(id, contents);
    if contents == 0 {
        if let Some(l) = st.layers.get_mut(id) {
            l.contents = LayerContents::None;
        }
    } else if let Some(img) = decode_contents_image(contents) {
        st.layers.set_contents_image(id, img);
    }
    st.layers.mark_dirty(id);
}

extern "C" fn ca_layer_sublayers(this: u64, _cmd: u64) -> u64 {
    let subs: Vec<u64> = {
        let mut st = lock();
        let id = ensure_layer(&mut st, this);
        st.layers
            .get(id)
            .map(|l| l.sublayers.iter().filter_map(|cid| st.layer_to_obj.get(cid).copied()).collect())
            .unwrap_or_default()
    };
    if subs.is_empty() {
        return 0;
    }
    // SAFETY: construct an autoreleased NSArray via `+[NSArray arrayWithObjects:count:]`.
    unsafe {
        let get_cls = resolve_sym(b"objc_getClass\0");
        if get_cls.is_null() {
            return 0;
        }
        let f_cls: extern "C" fn(*const u8) -> u64 = core::mem::transmute(get_cls);
        let arr_cls = f_cls(c"NSArray".as_ptr().cast());
        if arr_cls == 0 {
            return 0;
        }
        let sel = sel_registerName(c"arrayWithObjects:count:".as_ptr().cast());
        let f_arr: extern "C" fn(u64, u64, *const u64, usize) -> u64 = core::mem::transmute(objc_msgSend as *const ());
        f_arr(arr_cls, sel, subs.as_ptr(), subs.len())
    }
}

extern "C" fn ca_layer_set_sublayers(this: u64, _cmd: u64, arr: u64) {
    let mut new_children: Vec<u64> = Vec::new();
    if arr != 0 {
        // SAFETY: read elements from `NSArray` via `-count` and `-objectAtIndex:`.
        unsafe {
            let count = objc_msgSend(arr, sel_registerName(c"count".as_ptr().cast())) as usize;
            let sel_at = sel_registerName(c"objectAtIndex:".as_ptr().cast());
            let f_at: extern "C" fn(u64, u64, usize) -> u64 = core::mem::transmute(objc_msgSend as *const ());
            for i in 0..count.min(4096) {
                let c = f_at(arr, sel_at, i);
                if c != 0 {
                    new_children.push(c);
                }
            }
        }
    }
    let mut st = lock();
    let p = ensure_layer(&mut st, this);
    let old_children: Vec<LayerId> = st.layers.get(p).map(|l| l.sublayers.clone()).unwrap_or_default();
    for old in old_children {
        st.layers.remove_from_superlayer(old);
    }
    for c_obj in new_children {
        let c = ensure_layer(&mut st, c_obj);
        st.layers.add_sublayer(p, c);
    }
}

extern "C" fn ca_layer_background_color(this: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.bg_color_handles.get(&id).copied().unwrap_or(0)
}

extern "C" fn ca_layer_set_background_color(this: u64, _cmd: u64, color: u64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.bg_color_handles.insert(id, color);
    st.layers.set_background_color(id, decode_cg_color(color));
}

fn subtree_has_visuals(st: &CaState, id: LayerId, depth: usize) -> bool {
    if depth >= 32 {
        return false;
    }
    let Some(l) = st.layers.get(id) else {
        return false;
    };
    if l.hidden || l.opacity <= 0.0 {
        return false;
    }
    let has_bg = l.background_color.is_some_and(|c| c.a > 0.0);
    let has_contents = !matches!(l.contents, LayerContents::None);
    if has_bg || has_contents {
        return true;
    }
    l.sublayers.iter().any(|&c| subtree_has_visuals(st, c, depth + 1))
}

extern "C" fn ca_layer_render_in_context(this: u64, _cmd: u64, cg_ctx: *const c_void) {
    if this == 0 || cg_ctx.is_null() {
        return;
    }
    // SAFETY: query `CGBitmapContext` backing storage via loaded `CoreGraphics`.
    let (data_ptr, width, height, bpr) = unsafe {
        let d_fn = resolve_sym(b"CGBitmapContextGetData\0");
        let w_fn = resolve_sym(b"CGBitmapContextGetWidth\0");
        let h_fn = resolve_sym(b"CGBitmapContextGetHeight\0");
        let b_fn = resolve_sym(b"CGBitmapContextGetBytesPerRow\0");
        if d_fn.is_null() || w_fn.is_null() || h_fn.is_null() || b_fn.is_null() {
            return;
        }
        let get_d: extern "C" fn(*const c_void) -> *mut u8 = core::mem::transmute(d_fn);
        let get_w: extern "C" fn(*const c_void) -> usize = core::mem::transmute(w_fn);
        let get_h: extern "C" fn(*const c_void) -> usize = core::mem::transmute(h_fn);
        let get_b: extern "C" fn(*const c_void) -> usize = core::mem::transmute(b_fn);
        (get_d(cg_ctx), get_w(cg_ctx), get_h(cg_ctx), get_b(cg_ctx))
    };
    if data_ptr.is_null() || width == 0 || height == 0 || width > 4096 || height > 4096 || bpr < width * 4 {
        return;
    }
    let Some(total) = width.checked_mul(height) else {
        return;
    };

    let mut st = lock();
    let root_id = ensure_layer(&mut st, this);
    let mut hosted_roots = Vec::new();
    refresh_subtree_contents(&mut st, root_id, &mut hosted_roots, 0);

    let any_visual =
        subtree_has_visuals(&st, root_id, 0) || hosted_roots.iter().any(|&hr| subtree_has_visuals(&st, hr, 0));
    if !any_visual {
        return;
    }

    // Seed framebuffer with current CGBitmapContext contents so transparent layers blend over it.
    let mut fb = vec![0u32; total];
    for y in 0..height {
        let row_off = y * bpr;
        // SAFETY: `data_ptr` holds `height * bpr` bytes owned by the caller's `CGBitmapContext`.
        let src_row = unsafe { core::slice::from_raw_parts(data_ptr.add(row_off), width * 4) };
        let dst_row = &mut fb[y * width..(y + 1) * width];
        for (x, slot) in dst_row.iter_mut().enumerate() {
            let o = x * 4;
            *slot = u32::from_le_bytes([src_row[o], src_row[o + 1], src_row[o + 2], src_row[o + 3]]);
        }
    }

    let fb_scale = st.layers.get(root_id).map_or(1.0, |l| {
        if l.bounds.size.width > 1.0 {
            (width as f64 / l.bounds.size.width).clamp(1.0, 4.0)
        } else {
            l.contents_scale.clamp(1.0, 4.0)
        }
    });

    let st_ref = &*st;
    st_ref.layers.composite_subtree_scaled(root_id, &mut fb, width, height, Some(&st_ref.surfaces), fb_scale);
    for hosted in hosted_roots {
        st_ref.layers.composite_subtree_scaled(hosted, &mut fb, width, height, Some(&st_ref.surfaces), fb_scale);
    }

    for y in 0..height {
        let row_off = y * bpr;
        // SAFETY: `data_ptr` holds `height * bpr` writable bytes owned by the caller's `CGBitmapContext`.
        let dst_row = unsafe { core::slice::from_raw_parts_mut(data_ptr.add(row_off), width * 4) };
        let src_row = &fb[y * width..(y + 1) * width];
        for (x, &px) in src_row.iter().enumerate() {
            let b = px.to_le_bytes();
            let o = x * 4;
            dst_row[o..o + 4].copy_from_slice(&b);
        }
    }
}

extern "C" fn ca_layer_host_context_id(this: u64, _cmd: u64) -> u32 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.host_context_ids.get(&id).copied().unwrap_or(0)
}

extern "C" fn ca_layer_host_set_context_id(this: u64, _cmd: u64, cid: u32) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.host_context_ids.insert(id, cid);
    st.layers.mark_dirty(id);
}

extern "C" fn ca_layer_is_hidden(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    i8::from(st.layers.get(id).is_some_and(|l| l.hidden))
}

extern "C" fn ca_layer_set_hidden(this: u64, _cmd: u64, hidden: i8) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.set_hidden(id, hidden != 0);
}

extern "C" fn ca_layer_opacity(this: u64, _cmd: u64) -> f32 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.get(id).map_or(1.0, |l| l.opacity)
}

extern "C" fn ca_layer_set_opacity(this: u64, _cmd: u64, opacity: f32) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.set_opacity(id, opacity);
}

extern "C" fn ca_layer_is_opaque(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    i8::from(st.layers.get(id).is_some_and(|l| l.opaque))
}

extern "C" fn ca_layer_set_opaque(this: u64, _cmd: u64, opaque: i8) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    if let Some(l) = st.layers.get_mut(id) {
        l.opaque = opaque != 0;
    }
    st.layers.mark_dirty(id);
}

extern "C" fn ca_layer_contents_scale(this: u64, _cmd: u64) -> f64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.get(id).map_or(1.0, |l| l.contents_scale)
}

extern "C" fn ca_layer_set_contents_scale(this: u64, _cmd: u64, scale: f64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.set_contents_scale(id, scale);
}

extern "C" fn ca_layer_corner_radius(this: u64, _cmd: u64) -> f64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.get(id).map_or(0.0, |l| l.corner_radius)
}

extern "C" fn ca_layer_set_corner_radius(this: u64, _cmd: u64, r: f64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.set_corner_radius(id, r);
}

extern "C" fn ca_layer_border_width(this: u64, _cmd: u64) -> f64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.get(id).map_or(0.0, |l| l.border_width)
}

extern "C" fn ca_layer_set_border_width(this: u64, _cmd: u64, w: f64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    if let Some(l) = st.layers.get_mut(id) {
        l.border_width = w;
    }
    st.layers.mark_dirty(id);
}

extern "C" fn ca_layer_masks_to_bounds(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    i8::from(st.layers.get(id).is_some_and(|l| l.masks_to_bounds))
}

extern "C" fn ca_layer_set_masks_to_bounds(this: u64, _cmd: u64, m: i8) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.set_masks_to_bounds(id, m != 0);
}

extern "C" fn ca_layer_set_needs_display(this: u64, _cmd: u64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    if let Some(l) = st.layers.get_mut(id) {
        l.set_needs_display();
    }
    st.layers.transactions.mark_dirty(id);
}

extern "C" fn ca_layer_display_if_needed(this: u64, _cmd: u64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    if let Some(l) = st.layers.get_mut(id) {
        let _ = l.display_if_needed();
    }
}

extern "C" fn ca_layer_superlayer(this: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    let sup = st.layers.get(id).and_then(|l| l.superlayer);
    sup.and_then(|s| st.layer_to_obj.get(&s).copied()).unwrap_or(0)
}

extern "C" fn ca_layer_add_sublayer(this: u64, _cmd: u64, child: u64) {
    if child == 0 {
        return;
    }
    let mut st = lock();
    let p = ensure_layer(&mut st, this);
    let c = ensure_layer(&mut st, child);
    st.layers.add_sublayer(p, c);
}

extern "C" fn ca_layer_remove_from_superlayer(this: u64, _cmd: u64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.remove_from_superlayer(id);
}

extern "C" fn ca_layer_new_cls(cls: u64, _cmd: u64) -> u64 {
    // SAFETY: `+[CALayer layer]` returns `[[[self alloc] init] autorelease]`.
    unsafe {
        let obj = class_createInstance(cls, 0);
        if obj == 0 {
            return 0;
        }
        let obj = objc_msgSend(obj, sel_registerName(c"init".as_ptr().cast()));
        objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast()))
    }
}

// --- CAMetalLayer methods ---

extern "C" fn ca_metal_init(this: u64, _cmd: u64) -> u64 {
    if this != 0 {
        let mut st = lock();
        let id = ensure_layer(&mut st, this);
        st.layers.ensure_metal_layer(id);
    }
    this
}

extern "C" fn ca_metal_drawable_size(this: u64, _cmd: u64) -> Size {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.ensure_metal_layer(id);
    st.layers.metal_state(id).map_or(Size::ZERO, |m| Size::new(m.drawable_size.0 as f64, m.drawable_size.1 as f64))
}

extern "C" fn ca_metal_set_drawable_size(this: u64, _cmd: u64, size: Size) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    let w = size.width.max(0.0) as usize;
    let h = size.height.max(0.0) as usize;
    // Drop cached DrawableObjs whose IOSurfaces are being replaced.
    let stale: Vec<(LayerId, u32)> = st.drawable_objs.keys().copied().filter(|(lid, _)| *lid == id).collect();
    for key in stale {
        st.drawable_objs.remove(&key);
    }
    let st_ref = &mut *st;
    st_ref.layers.configure_metal_layer(id, w, h, &mut st_ref.surfaces);
}

extern "C" fn ca_metal_max_drawables(this: u64, _cmd: u64) -> usize {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.ensure_metal_layer(id);
    st.layers.metal_state(id).map_or(3, |m| m.max_drawables)
}

extern "C" fn ca_metal_set_max_drawables(this: u64, _cmd: u64, count: usize) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.ensure_metal_layer(id);
    if let Some(m) = st.layers.metal_state_mut(id) {
        m.max_drawables = count.clamp(2, 3);
    }
}

extern "C" fn ca_metal_pixel_format(this: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.ensure_metal_layer(id);
    st.layers.metal_state(id).map_or(80, |m| u64::from(m.pixel_format))
}

extern "C" fn ca_metal_set_pixel_format(this: u64, _cmd: u64, fmt: u64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.ensure_metal_layer(id);
    if let Some(m) = st.layers.metal_state_mut(id) {
        m.pixel_format = fmt as u32;
    }
}

extern "C" fn ca_metal_framebuffer_only(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.ensure_metal_layer(id);
    i8::from(st.layers.metal_state(id).is_some_and(|m| m.framebuffer_only))
}

extern "C" fn ca_metal_set_framebuffer_only(this: u64, _cmd: u64, v: i8) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.ensure_metal_layer(id);
    if let Some(m) = st.layers.metal_state_mut(id) {
        m.framebuffer_only = v != 0;
    }
}

extern "C" fn ca_metal_presents_with_tx(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.ensure_metal_layer(id);
    i8::from(st.layers.metal_state(id).is_some_and(|m| m.presents_with_transaction))
}

extern "C" fn ca_metal_set_presents_with_tx(this: u64, _cmd: u64, v: i8) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.ensure_metal_layer(id);
    if let Some(m) = st.layers.metal_state_mut(id) {
        m.presents_with_transaction = v != 0;
    }
}

extern "C" fn ca_metal_device(this: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.metal_devices.get(&id).copied().unwrap_or(0)
}

extern "C" fn ca_metal_set_device(this: u64, _cmd: u64, dev: u64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.metal_devices.insert(id, dev);
}

extern "C" fn ca_metal_next_drawable(this: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    let st_ref = &mut *st;
    let Some(drawable) = st_ref.layers.next_drawable(id, &mut st_ref.surfaces) else {
        return 0;
    };
    let entry = st_ref.drawable_objs.entry((id, drawable.surface_id)).or_insert_with(|| {
        Box::new(DrawableObj {
            isa: &raw const CAMETALDRAWABLE_CLASS.0,
            layer_obj: this,
            layer_id: id,
            surface_id: drawable.surface_id,
        })
    });
    entry.layer_obj = this;
    entry.as_ref() as *const DrawableObj as u64
}

// --- Private CAMetalDrawable methods ---

extern "C" fn ca_drawable_present(this: u64, _cmd: u64) {
    if this == 0 {
        return;
    }
    // SAFETY: `this` is a `DrawableObj` allocated by `ca_metal_next_drawable`.
    let (layer_id, surface_id) = unsafe {
        let d = &*(this as *const DrawableObj);
        (d.layer_id, d.surface_id)
    };
    let mut st = lock();
    let _ = st.layers.present_drawable(layer_id, surface_id);
}

extern "C" fn ca_drawable_present_at_time(this: u64, cmd: u64, _time: f64) {
    ca_drawable_present(this, cmd);
}

extern "C" fn ca_drawable_layer(this: u64, _cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    // SAFETY: `this` is a `DrawableObj` allocated by `ca_metal_next_drawable`.
    unsafe { (*(this as *const DrawableObj)).layer_obj }
}

extern "C" fn ca_drawable_texture(_this: u64, _cmd: u64) -> u64 {
    0
}

// --- CAContext methods ---

extern "C" fn ca_context_layer(this: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    ensure_context(&mut st, this).layer_obj
}

extern "C" fn ca_context_set_layer(this: u64, _cmd: u64, layer: u64) {
    let mut st = lock();
    ensure_context(&mut st, this).layer_obj = layer;
}

extern "C" fn ca_context_id(this: u64, _cmd: u64) -> u32 {
    let mut st = lock();
    ensure_context(&mut st, this).context_id
}

extern "C" fn ca_context_invalidate(this: u64, _cmd: u64) {
    let mut st = lock();
    ensure_context(&mut st, this).invalidated = true;
}

// --- CAMetalDisplayLink methods ---

extern "C" fn ca_dlink_preferred_fps(this: u64, _cmd: u64) -> isize {
    let mut st = lock();
    ensure_display_link(&mut st, this).preferred_fps
}

extern "C" fn ca_dlink_set_preferred_fps(this: u64, _cmd: u64, fps: isize) {
    let mut st = lock();
    ensure_display_link(&mut st, this).preferred_fps = fps.max(1);
}

extern "C" fn ca_dlink_is_paused(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    i8::from(ensure_display_link(&mut st, this).paused)
}

extern "C" fn ca_dlink_set_paused(this: u64, _cmd: u64, paused: i8) {
    let mut st = lock();
    ensure_display_link(&mut st, this).paused = paused != 0;
}

extern "C" fn ca_dlink_invalidate(this: u64, _cmd: u64) {
    let mut st = lock();
    ensure_display_link(&mut st, this).invalidated = true;
}

extern "C" fn ca_dlink_timestamp(this: u64, _cmd: u64) -> f64 {
    let mut st = lock();
    ensure_display_link(&mut st, this).timestamp
}

extern "C" fn ca_dlink_target_timestamp(this: u64, _cmd: u64) -> f64 {
    let mut st = lock();
    let dl = ensure_display_link(&mut st, this);
    dl.timestamp + 1.0 / (dl.preferred_fps.max(1) as f64)
}

// --- CABackdropLayer methods ---

extern "C" fn ca_backdrop_init(this: u64, _cmd: u64) -> u64 {
    if this != 0 {
        let mut st = lock();
        let id = ensure_layer(&mut st, this);
        st.backdrop_layers.entry(id).or_default();
    }
    this
}

extern "C" fn ca_backdrop_is_enabled(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    i8::from(st.backdrop_layers.entry(id).or_default().enabled)
}

extern "C" fn ca_backdrop_set_enabled(this: u64, _cmd: u64, v: i8) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.backdrop_layers.entry(id).or_default().enabled = v != 0;
    st.layers.mark_dirty(id);
}

extern "C" fn ca_backdrop_group_name(this: u64, _cmd: u64) -> u64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.backdrop_layers.entry(id).or_default().group_name
}

extern "C" fn ca_backdrop_set_group_name(this: u64, _cmd: u64, name: u64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.backdrop_layers.entry(id).or_default().group_name = name;
}

extern "C" fn ca_backdrop_scale(this: u64, _cmd: u64) -> f64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.backdrop_layers.entry(id).or_default().scale
}

extern "C" fn ca_backdrop_set_scale(this: u64, _cmd: u64, scale: f64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.backdrop_layers.entry(id).or_default().scale = if scale > 0.0 && scale.is_finite() { scale } else { 1.0 };
}

extern "C" fn ca_backdrop_ws_aware(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    i8::from(st.backdrop_layers.entry(id).or_default().window_server_aware)
}

extern "C" fn ca_backdrop_set_ws_aware(this: u64, _cmd: u64, v: i8) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.backdrop_layers.entry(id).or_default().window_server_aware = v != 0;
}

extern "C" fn ca_backdrop_bleed(this: u64, _cmd: u64) -> f64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.backdrop_layers.entry(id).or_default().bleed_amount
}

extern "C" fn ca_backdrop_set_bleed(this: u64, _cmd: u64, bleed: f64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.backdrop_layers.entry(id).or_default().bleed_amount = bleed.max(0.0);
}

extern "C" fn ca_backdrop_in_place(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    i8::from(st.backdrop_layers.entry(id).or_default().allows_in_place_filtering)
}

extern "C" fn ca_backdrop_set_in_place(this: u64, _cmd: u64, v: i8) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.backdrop_layers.entry(id).or_default().allows_in_place_filtering = v != 0;
}

extern "C" fn ca_backdrop_poly_active(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    let active = {
        let b = st.backdrop_layers.entry(id).or_default();
        b.enabled && b.window_server_aware
    };
    let hidden = st.layers.get(id).is_some_and(|l| l.hidden);
    i8::from(active && !hidden)
}

// --- CATransaction class methods ---

extern "C" fn ca_tx_begin(_cls: u64, _cmd: u64) {
    lock().layers.begin_transaction();
}
extern "C" fn ca_tx_commit(_cls: u64, _cmd: u64) {
    let _ = lock().layers.commit_transaction();
    drain_tx_handlers();
}
extern "C" fn ca_tx_flush(_cls: u64, _cmd: u64) {
    let _ = lock().layers.flush_transactions();
    drain_tx_handlers();
}
extern "C" fn ca_tx_add_commit_handler(_cls: u64, _cmd: u64, block: u64, phase: u32) {
    if block == 0 {
        return;
    }
    // SAFETY: copy Objective-C block onto heap before storing.
    let copied = unsafe { _Block_copy(block as *const c_void) } as usize;
    if copied != 0 {
        lock().commit_handlers.push((phase, copied));
    }
}
extern "C" fn ca_tx_set_completion_block(_cls: u64, _cmd: u64, block: u64) {
    if block == 0 {
        return;
    }
    // SAFETY: copy Objective-C block onto heap before storing.
    let copied = unsafe { _Block_copy(block as *const c_void) } as usize;
    if copied != 0 {
        lock().completion_blocks.push(copied);
    }
}
extern "C" fn ca_tx_lock(_cls: u64, _cmd: u64) {
    lock().layers.transactions.lock();
}
extern "C" fn ca_tx_unlock(_cls: u64, _cmd: u64) {
    lock().layers.transactions.unlock();
}
extern "C" fn ca_tx_anim_duration(_cls: u64, _cmd: u64) -> f64 {
    lock().layers.transactions.animation_duration()
}
extern "C" fn ca_tx_set_anim_duration(_cls: u64, _cmd: u64, d: f64) {
    lock().layers.transactions.set_animation_duration(d);
}
extern "C" fn ca_tx_disable_actions(_cls: u64, _cmd: u64) -> i8 {
    i8::from(lock().layers.transactions.disable_actions())
}
extern "C" fn ca_tx_set_disable_actions(_cls: u64, _cmd: u64, d: i8) {
    lock().layers.transactions.set_disable_actions(d != 0);
}
extern "C" fn ca_ret_nil(_this: u64, _cmd: u64) -> u64 {
    0
}
extern "C" fn ca_ret_nil1(_this: u64, _cmd: u64, _a: u64) -> u64 {
    0
}
extern "C" fn ca_ret_no(_this: u64, _cmd: u64) -> i8 {
    0
}
extern "C" fn ca_ret_zero_u32(_this: u64, _cmd: u64) -> u32 {
    0
}
extern "C" fn ca_ret_zero_u64(_this: u64, _cmd: u64) -> u64 {
    0
}
extern "C" fn ca_ret_zero_f32(_this: u64, _cmd: u64) -> f32 {
    0.0
}
extern "C" fn ca_ret_zero_f64(_this: u64, _cmd: u64) -> f64 {
    0.0
}
extern "C" fn ca_ret_one_f64(_this: u64, _cmd: u64) -> f64 {
    1.0
}
extern "C" fn ca_ret_zero_size(_this: u64, _cmd: u64) -> Size {
    Size { width: 0.0, height: 0.0 }
}
extern "C" fn ca_ret_unit_rect(_this: u64, _cmd: u64) -> Rect {
    Rect { origin: Point { x: 0.0, y: 0.0 }, size: Size { width: 1.0, height: 1.0 } }
}
extern "C" fn ca_ret_ident_xform(_this: u64, _cmd: u64) -> Transform3D {
    Transform3D::IDENTITY
}
extern "C" fn ca_noop0(_this: u64, _cmd: u64) {}
extern "C" fn ca_noop1(_this: u64, _cmd: u64, _a: u64) {}
extern "C" fn ca_noop2(_this: u64, _cmd: u64, _a: u64, _b: u64) {}
extern "C" fn ca_noop_f32(_this: u64, _cmd: u64, _v: f32) {}
extern "C" fn ca_noop_f64(_this: u64, _cmd: u64, _v: f64) {}
extern "C" fn ca_noop_size(_this: u64, _cmd: u64, _s: Size) {}
extern "C" fn ca_noop_rect(_this: u64, _cmd: u64, _r: Rect) {}
extern "C" fn ca_noop_xform(_this: u64, _cmd: u64, _t: Transform3D) {}
extern "C" fn ca_id_point(_this: u64, _cmd: u64, p: Point, _l: u64) -> Point {
    p
}
extern "C" fn ca_id_rect(_this: u64, _cmd: u64, r: Rect, _l: u64) -> Rect {
    r
}
extern "C" fn ca_layer_insert_sublayer(this: u64, cmd: u64, sub: u64, _arg: u64) {
    ca_layer_add_sublayer(this, cmd, sub);
}
extern "C" fn ca_layer_replace_sublayer(this: u64, cmd: u64, old: u64, new: u64) {
    if old != 0 {
        ca_layer_remove_from_superlayer(old, cmd);
    }
    if new != 0 {
        ca_layer_add_sublayer(this, cmd, new);
    }
}
extern "C" fn ca_context_remote(_cls: u64, _cmd: u64, _opts: u64) -> u64 {
    // SAFETY: allocate an autoreleased `CAContext` instance via `libobjc`.
    unsafe {
        let obj = class_createInstance((&raw const CACONTEXT_CLASS.0) as u64, 0);
        if obj == 0 {
            return 0;
        }
        let _ = ensure_context(&mut lock(), obj);
        objc_msgSend(obj, sel_registerName(c"autorelease".as_ptr().cast()))
    }
}
extern "C" fn ca_context_cgs(cls: u64, cmd: u64, _conn: u32, opts: u64) -> u64 {
    ca_context_remote(cls, cmd, opts)
}

macro_rules! m {
    ($name:literal, $types:literal, $f:expr) => {
        Entry { name: concat!($name, "\0").as_ptr(), types: concat!($types, "\0").as_ptr(), imp: $f as *const () }
    };
}

static CALAYER_INSTANCE_METHODS: Shared<List<115>> = Shared(List {
    entsize: 24,
    count: 115,
    entries: [
        m!("init", "@16@0:8", ca_layer_init),
        m!("renderInContext:", "v24@0:8^{CGContext=}16", ca_layer_render_in_context),
        m!("frame", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", ca_layer_frame),
        m!("setFrame:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", ca_layer_set_frame),
        m!("bounds", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", ca_layer_bounds),
        m!("setBounds:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", ca_layer_set_bounds),
        m!("position", "{CGPoint=dd}16@0:8", ca_layer_position),
        m!("setPosition:", "v32@0:8{CGPoint=dd}16", ca_layer_set_position),
        m!("anchorPoint", "{CGPoint=dd}16@0:8", ca_layer_anchor_point),
        m!("setAnchorPoint:", "v32@0:8{CGPoint=dd}16", ca_layer_set_anchor_point),
        m!("zPosition", "d16@0:8", ca_layer_z_position),
        m!("setZPosition:", "v24@0:8d16", ca_layer_set_z_position),
        m!("contents", "@16@0:8", ca_layer_contents),
        m!("setContents:", "v24@0:8@16", ca_layer_set_contents),
        m!("backgroundColor", "^{CGColor=}16@0:8", ca_layer_background_color),
        m!("setBackgroundColor:", "v24@0:8^{CGColor=}16", ca_layer_set_background_color),
        m!("isHidden", "c16@0:8", ca_layer_is_hidden),
        m!("setHidden:", "v20@0:8c16", ca_layer_set_hidden),
        m!("opacity", "f16@0:8", ca_layer_opacity),
        m!("setOpacity:", "v20@0:8f16", ca_layer_set_opacity),
        m!("isOpaque", "c16@0:8", ca_layer_is_opaque),
        m!("setOpaque:", "v20@0:8c16", ca_layer_set_opaque),
        m!("contentsScale", "d16@0:8", ca_layer_contents_scale),
        m!("setContentsScale:", "v24@0:8d16", ca_layer_set_contents_scale),
        m!("cornerRadius", "d16@0:8", ca_layer_corner_radius),
        m!("setCornerRadius:", "v24@0:8d16", ca_layer_set_corner_radius),
        m!("borderWidth", "d16@0:8", ca_layer_border_width),
        m!("setBorderWidth:", "v24@0:8d16", ca_layer_set_border_width),
        m!("masksToBounds", "c16@0:8", ca_layer_masks_to_bounds),
        m!("setMasksToBounds:", "v20@0:8c16", ca_layer_set_masks_to_bounds),
        m!("setNeedsDisplay", "v16@0:8", ca_layer_set_needs_display),
        m!("setNeedsDisplayInRect:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", ca_noop_rect),
        m!("needsDisplay", "c16@0:8", ca_ret_no),
        m!("display", "v16@0:8", ca_layer_display_if_needed),
        m!("displayIfNeeded", "v16@0:8", ca_layer_display_if_needed),
        m!("superlayer", "@16@0:8", ca_layer_superlayer),
        m!("sublayers", "@16@0:8", ca_layer_sublayers),
        m!("setSublayers:", "v24@0:8@16", ca_layer_set_sublayers),
        m!("addSublayer:", "v24@0:8@16", ca_layer_add_sublayer),
        m!("insertSublayer:atIndex:", "v28@0:8@16I24", ca_layer_insert_sublayer),
        m!("insertSublayer:below:", "v32@0:8@16@24", ca_layer_insert_sublayer),
        m!("insertSublayer:above:", "v32@0:8@16@24", ca_layer_insert_sublayer),
        m!("replaceSublayer:with:", "v32@0:8@16@24", ca_layer_replace_sublayer),
        m!("removeFromSuperlayer", "v16@0:8", ca_layer_remove_from_superlayer),
        m!("isGeometryFlipped", "c16@0:8", ca_ret_no),
        m!("setGeometryFlipped:", "v20@0:8c16", ca_noop1),
        m!("autoresizingMask", "I16@0:8", ca_ret_zero_u32),
        m!("setAutoresizingMask:", "v20@0:8I16", ca_noop1),
        m!("contentsGravity", "@16@0:8", ca_ret_nil),
        m!("setContentsGravity:", "v24@0:8@16", ca_noop1),
        m!("minificationFilter", "@16@0:8", ca_ret_nil),
        m!("setMinificationFilter:", "v24@0:8@16", ca_noop1),
        m!("magnificationFilter", "@16@0:8", ca_ret_nil),
        m!("setMagnificationFilter:", "v24@0:8@16", ca_noop1),
        m!("transform", "{CATransform3D=dddddddddddddddd}16@0:8", ca_ret_ident_xform),
        m!("setTransform:", "v144@0:8{CATransform3D=dddddddddddddddd}16", ca_noop_xform),
        m!("sublayerTransform", "{CATransform3D=dddddddddddddddd}16@0:8", ca_ret_ident_xform),
        m!("setSublayerTransform:", "v144@0:8{CATransform3D=dddddddddddddddd}16", ca_noop_xform),
        m!("actions", "@16@0:8", ca_ret_nil),
        m!("setActions:", "v24@0:8@16", ca_noop1),
        m!("actionForKey:", "@24@0:8@16", ca_ret_nil1),
        m!("addAnimation:forKey:", "v32@0:8@16@24", ca_noop2),
        m!("removeAnimationForKey:", "v24@0:8@16", ca_noop1),
        m!("removeAllAnimations", "v16@0:8", ca_noop0),
        m!("animationForKey:", "@24@0:8@16", ca_ret_nil1),
        m!("delegate", "@16@0:8", ca_ret_nil),
        m!("setDelegate:", "v24@0:8@16", ca_noop1),
        m!("mask", "@16@0:8", ca_ret_nil),
        m!("setMask:", "v24@0:8@16", ca_noop1),
        m!("borderColor", "^{CGColor=}16@0:8", ca_ret_nil),
        m!("setBorderColor:", "v24@0:8^{CGColor=}16", ca_noop1),
        m!("shadowOpacity", "f16@0:8", ca_ret_zero_f32),
        m!("setShadowOpacity:", "v20@0:8f16", ca_noop_f32),
        m!("shadowRadius", "d16@0:8", ca_ret_zero_f64),
        m!("setShadowRadius:", "v24@0:8d16", ca_noop_f64),
        m!("shadowColor", "^{CGColor=}16@0:8", ca_ret_nil),
        m!("setShadowColor:", "v24@0:8^{CGColor=}16", ca_noop1),
        m!("shadowOffset", "{CGSize=dd}16@0:8", ca_ret_zero_size),
        m!("setShadowOffset:", "v32@0:8{CGSize=dd}16", ca_noop_size),
        m!("edgeAntialiasingMask", "I16@0:8", ca_ret_zero_u32),
        m!("setEdgeAntialiasingMask:", "v20@0:8I16", ca_noop1),
        m!("needsDisplayOnBoundsChange", "c16@0:8", ca_ret_no),
        m!("setNeedsDisplayOnBoundsChange:", "v20@0:8c16", ca_noop1),
        m!("setNeedsLayout", "v16@0:8", ca_noop0),
        m!("layoutIfNeeded", "v16@0:8", ca_noop0),
        m!("name", "@16@0:8", ca_ret_nil),
        m!("setName:", "v24@0:8@16", ca_noop1),
        m!("contentsRect", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", ca_ret_unit_rect),
        m!("setContentsRect:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", ca_noop_rect),
        m!("rasterizationScale", "d16@0:8", ca_ret_one_f64),
        m!("setRasterizationScale:", "v24@0:8d16", ca_noop_f64),
        m!("maskedCorners", "Q16@0:8", ca_ret_zero_u64),
        m!("setMaskedCorners:", "v24@0:8Q16", ca_noop1),
        m!("convertPoint:fromLayer:", "{CGPoint=dd}40@0:8{CGPoint=dd}16@32", ca_id_point),
        m!(
            "convertRect:fromLayer:",
            "{CGRect={CGPoint=dd}{CGSize=dd}}56@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16@48",
            ca_id_rect
        ),
        m!("contentsHeadroom", "d16@0:8", ca_ret_one_f64),
        m!("setContentsHeadroom:", "v24@0:8d16", ca_noop_f64),
        m!("wantsExtendedDynamicRangeContent", "c16@0:8", ca_ret_no),
        m!("setWantsExtendedDynamicRangeContent:", "v20@0:8c16", ca_noop1),
        m!("EDRMetadata", "@16@0:8", ca_ret_nil),
        m!("setEDRMetadata:", "v24@0:8@16", ca_noop1),
        m!("toneMapMode", "@16@0:8", ca_ret_nil),
        m!("setToneMapMode:", "v24@0:8@16", ca_noop1),
        m!("preferredDynamicRange", "@16@0:8", ca_ret_nil),
        m!("setPreferredDynamicRange:", "v24@0:8@16", ca_noop1),
        m!("cornerCurve", "@16@0:8", ca_ret_nil),
        m!("setCornerCurve:", "v24@0:8@16", ca_noop1),
        m!("contentsFormat", "@16@0:8", ca_ret_nil),
        m!("setContentsFormat:", "v24@0:8@16", ca_noop1),
        m!("contentsCenter", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", ca_ret_unit_rect),
        m!("setContentsCenter:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", ca_noop_rect),
        m!("filters", "@16@0:8", ca_ret_nil),
        m!("setFilters:", "v24@0:8@16", ca_noop1),
        m!("compositingFilter", "@16@0:8", ca_ret_nil),
        m!("setCompositingFilter:", "v24@0:8@16", ca_noop1),
    ],
});

static CALAYERHOST_INSTANCE_METHODS: Shared<List<4>> = Shared(List {
    entsize: 24,
    count: 4,
    entries: [
        m!("contextId", "I16@0:8", ca_layer_host_context_id),
        m!("setContextId:", "v20@0:8I16", ca_layer_host_set_context_id),
        m!("preservesFlip", "c16@0:8", ca_ret_no),
        m!("setPreservesFlip:", "v20@0:8c16", ca_noop1),
    ],
});

static CAMETALLAYER_INSTANCE_METHODS: Shared<List<14>> = Shared(List {
    entsize: 24,
    count: 14,
    entries: [
        m!("init", "@16@0:8", ca_metal_init),
        m!("drawableSize", "{CGSize=dd}16@0:8", ca_metal_drawable_size),
        m!("setDrawableSize:", "v32@0:8{CGSize=dd}16", ca_metal_set_drawable_size),
        m!("maximumDrawableCount", "Q16@0:8", ca_metal_max_drawables),
        m!("setMaximumDrawableCount:", "v24@0:8Q16", ca_metal_set_max_drawables),
        m!("pixelFormat", "Q16@0:8", ca_metal_pixel_format),
        m!("setPixelFormat:", "v24@0:8Q16", ca_metal_set_pixel_format),
        m!("framebufferOnly", "c16@0:8", ca_metal_framebuffer_only),
        m!("setFramebufferOnly:", "v20@0:8c16", ca_metal_set_framebuffer_only),
        m!("presentsWithTransaction", "c16@0:8", ca_metal_presents_with_tx),
        m!("setPresentsWithTransaction:", "v20@0:8c16", ca_metal_set_presents_with_tx),
        m!("device", "@16@0:8", ca_metal_device),
        m!("setDevice:", "v24@0:8@16", ca_metal_set_device),
        m!("nextDrawable", "@16@0:8", ca_metal_next_drawable),
    ],
});

static CAMETALDRAWABLE_INSTANCE_METHODS: Shared<List<4>> = Shared(List {
    entsize: 24,
    count: 4,
    entries: [
        m!("present", "v16@0:8", ca_drawable_present),
        m!("presentAtTime:", "v24@0:8d16", ca_drawable_present_at_time),
        m!("layer", "@16@0:8", ca_drawable_layer),
        m!("texture", "@16@0:8", ca_drawable_texture),
    ],
});

static CACONTEXT_INSTANCE_METHODS: Shared<List<4>> = Shared(List {
    entsize: 24,
    count: 4,
    entries: [
        m!("layer", "@16@0:8", ca_context_layer),
        m!("setLayer:", "v24@0:8@16", ca_context_set_layer),
        m!("contextId", "I16@0:8", ca_context_id),
        m!("invalidate", "v16@0:8", ca_context_invalidate),
    ],
});

static CAMETALDISPLAYLINK_INSTANCE_METHODS: Shared<List<7>> = Shared(List {
    entsize: 24,
    count: 7,
    entries: [
        m!("preferredFramesPerSecond", "q16@0:8", ca_dlink_preferred_fps),
        m!("setPreferredFramesPerSecond:", "v24@0:8q16", ca_dlink_set_preferred_fps),
        m!("isPaused", "c16@0:8", ca_dlink_is_paused),
        m!("setPaused:", "v20@0:8c16", ca_dlink_set_paused),
        m!("invalidate", "v16@0:8", ca_dlink_invalidate),
        m!("timestamp", "d16@0:8", ca_dlink_timestamp),
        m!("targetTimestamp", "d16@0:8", ca_dlink_target_timestamp),
    ],
});

static CABACKDROPLAYER_INSTANCE_METHODS: Shared<List<14>> = Shared(List {
    entsize: 24,
    count: 14,
    entries: [
        m!("init", "@16@0:8", ca_backdrop_init),
        m!("isEnabled", "c16@0:8", ca_backdrop_is_enabled),
        m!("setEnabled:", "v20@0:8c16", ca_backdrop_set_enabled),
        m!("groupName", "@16@0:8", ca_backdrop_group_name),
        m!("setGroupName:", "v24@0:8@16", ca_backdrop_set_group_name),
        m!("scale", "d16@0:8", ca_backdrop_scale),
        m!("setScale:", "v24@0:8d16", ca_backdrop_set_scale),
        m!("windowServerAware", "c16@0:8", ca_backdrop_ws_aware),
        m!("setWindowServerAware:", "v20@0:8c16", ca_backdrop_set_ws_aware),
        m!("bleedAmount", "d16@0:8", ca_backdrop_bleed),
        m!("setBleedAmount:", "v24@0:8d16", ca_backdrop_set_bleed),
        m!("allowsInPlaceFiltering", "c16@0:8", ca_backdrop_in_place),
        m!("setAllowsInPlaceFiltering:", "v20@0:8c16", ca_backdrop_set_in_place),
        m!("polyIsActiveBackdrop", "c16@0:8", ca_backdrop_poly_active),
    ],
});

static CALAYER_CLASS_METHODS: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [m!("layer", "@16@0:8", ca_layer_new_cls), m!("defaultActionForKey:", "@24@0:8@16", ca_ret_nil1)],
});

static CACONTEXT_CLASS_METHODS: Shared<List<2>> = Shared(List {
    entsize: 24,
    count: 2,
    entries: [
        m!("remoteContextWithOptions:", "@24@0:8@16", ca_context_remote),
        m!("contextWithCGSConnection:options:", "@28@0:8I16@20", ca_context_cgs),
    ],
});

static CATX_CLASS_METHODS: Shared<List<14>> = Shared(List {
    entsize: 24,
    count: 14,
    entries: [
        m!("begin", "v16@0:8", ca_tx_begin),
        m!("commit", "v16@0:8", ca_tx_commit),
        m!("flush", "v16@0:8", ca_tx_flush),
        m!("lock", "v16@0:8", ca_tx_lock),
        m!("unlock", "v16@0:8", ca_tx_unlock),
        m!("animationDuration", "d16@0:8", ca_tx_anim_duration),
        m!("setAnimationDuration:", "v24@0:8d16", ca_tx_set_anim_duration),
        m!("disableActions", "c16@0:8", ca_tx_disable_actions),
        m!("setDisableActions:", "v20@0:8c16", ca_tx_set_disable_actions),
        m!("valueForKey:", "@24@0:8@16", ca_ret_nil1),
        m!("setValue:forKey:", "v32@0:8@16@24", ca_noop2),
        m!("completionBlock", "@?16@0:8", ca_ret_nil),
        m!("setCompletionBlock:", "v24@0:8@?16", ca_tx_set_completion_block),
        m!("addCommitHandler:forPhase:", "v28@0:8@?16I24", ca_tx_add_commit_handler),
    ],
});

macro_rules! define_class {
    ($name:literal, $cls_sym:ident, $meta_sym:ident, $cls_export:literal, $meta_export:literal,
     $cls_ro:ident, $meta_ro:ident, $super_cls:expr, $super_meta:expr, $inst_methods:expr, $cls_methods:expr) => {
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
        #[unsafe(export_name = $meta_export)]
        pub static $meta_sym: Shared<ClassObj> = Shared(ClassObj {
            isa: &raw const OBJC_METACLASS_NSOBJECT,
            superclass: $super_meta,
            cache: &raw const OBJC_EMPTY_CACHE,
            vtable: 0,
            data: &raw const $meta_ro.0,
        });
        #[unsafe(export_name = $cls_export)]
        pub static $cls_sym: Shared<ClassObj> = Shared(ClassObj {
            isa: &raw const $meta_sym.0,
            superclass: $super_cls,
            cache: &raw const OBJC_EMPTY_CACHE,
            vtable: 0,
            data: &raw const $cls_ro.0,
        });
    };
}

define_class!(
    "CALayer",
    CALAYER_CLASS,
    CALAYER_META,
    "OBJC_CLASS_$_CALayer",
    "OBJC_METACLASS_$_CALayer",
    CALAYER_RO,
    CALAYER_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const CALAYER_INSTANCE_METHODS.0 as *const u8,
    &raw const CALAYER_CLASS_METHODS.0 as *const u8
);

define_class!(
    "CALayerHost",
    CALAYERHOST_CLASS,
    CALAYERHOST_META,
    "OBJC_CLASS_$_CALayerHost",
    "OBJC_METACLASS_$_CALayerHost",
    CALAYERHOST_RO,
    CALAYERHOST_META_RO,
    &raw const CALAYER_CLASS.0,
    &raw const CALAYER_META.0,
    &raw const CALAYERHOST_INSTANCE_METHODS.0 as *const u8,
    core::ptr::null()
);

define_class!(
    "CAMetalLayer",
    CAMETALLAYER_CLASS,
    CAMETALLAYER_META,
    "OBJC_CLASS_$_CAMetalLayer",
    "OBJC_METACLASS_$_CAMetalLayer",
    CAMETALLAYER_RO,
    CAMETALLAYER_META_RO,
    &raw const CALAYER_CLASS.0,
    &raw const CALAYER_META.0,
    &raw const CAMETALLAYER_INSTANCE_METHODS.0 as *const u8,
    core::ptr::null()
);

// Private internal drawable class (not exported in QuartzCore.txt).
static CAMETALDRAWABLE_RO: Shared<Ro> = Shared(Ro {
    flags: 0,
    instance_start: 8,
    instance_size: 32,
    reserved: 0,
    ivar_layout: 0,
    name: c"CAMetalDrawable".as_ptr().cast::<u8>(),
    methods: &raw const CAMETALDRAWABLE_INSTANCE_METHODS.0 as *const u8,
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});
static CAMETALDRAWABLE_META_RO: Shared<Ro> = Shared(Ro {
    flags: 1,
    instance_start: 40,
    instance_size: 40,
    reserved: 0,
    ivar_layout: 0,
    name: c"CAMetalDrawable".as_ptr().cast::<u8>(),
    methods: core::ptr::null(),
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});
static CAMETALDRAWABLE_META: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const OBJC_METACLASS_NSOBJECT,
    superclass: &raw const OBJC_METACLASS_NSOBJECT,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const CAMETALDRAWABLE_META_RO.0,
});
static CAMETALDRAWABLE_CLASS: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const CAMETALDRAWABLE_META.0,
    superclass: &raw const OBJC_CLASS_NSOBJECT,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const CAMETALDRAWABLE_RO.0,
});

define_class!(
    "CAOpenGLLayer",
    CAOPENGLLAYER_CLASS,
    CAOPENGLLAYER_META,
    "OBJC_CLASS_$_CAOpenGLLayer",
    "OBJC_METACLASS_$_CAOpenGLLayer",
    CAOPENGLLAYER_RO,
    CAOPENGLLAYER_META_RO,
    &raw const CALAYER_CLASS.0,
    &raw const CALAYER_META.0,
    core::ptr::null(),
    core::ptr::null()
);

define_class!(
    "CAShapeLayer",
    CASHAPELAYER_CLASS,
    CASHAPELAYER_META,
    "OBJC_CLASS_$_CAShapeLayer",
    "OBJC_METACLASS_$_CAShapeLayer",
    CASHAPELAYER_RO,
    CASHAPELAYER_META_RO,
    &raw const CALAYER_CLASS.0,
    &raw const CALAYER_META.0,
    core::ptr::null(),
    core::ptr::null()
);

define_class!(
    "CATransformLayer",
    CATRANSFORMLAYER_CLASS,
    CATRANSFORMLAYER_META,
    "OBJC_CLASS_$_CATransformLayer",
    "OBJC_METACLASS_$_CATransformLayer",
    CATRANSFORMLAYER_RO,
    CATRANSFORMLAYER_META_RO,
    &raw const CALAYER_CLASS.0,
    &raw const CALAYER_META.0,
    core::ptr::null(),
    core::ptr::null()
);

define_class!(
    "CATransaction",
    CATRANSACTION_CLASS,
    CATRANSACTION_META,
    "OBJC_CLASS_$_CATransaction",
    "OBJC_METACLASS_$_CATransaction",
    CATRANSACTION_RO,
    CATRANSACTION_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    core::ptr::null(),
    &raw const CATX_CLASS_METHODS.0 as *const u8
);

define_class!(
    "CAContext",
    CACONTEXT_CLASS,
    CACONTEXT_META,
    "OBJC_CLASS_$_CAContext",
    "OBJC_METACLASS_$_CAContext",
    CACONTEXT_RO,
    CACONTEXT_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const CACONTEXT_INSTANCE_METHODS.0 as *const u8,
    &raw const CACONTEXT_CLASS_METHODS.0 as *const u8
);

define_class!(
    "CAEDRMetadata",
    CAEDRMETADATA_CLASS,
    CAEDRMETADATA_META,
    "OBJC_CLASS_$_CAEDRMetadata",
    "OBJC_METACLASS_$_CAEDRMetadata",
    CAEDRMETADATA_RO,
    CAEDRMETADATA_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    core::ptr::null(),
    core::ptr::null()
);

define_class!(
    "CAMetalDisplayLink",
    CAMETALDISPLAYLINK_CLASS,
    CAMETALDISPLAYLINK_META,
    "OBJC_CLASS_$_CAMetalDisplayLink",
    "OBJC_METACLASS_$_CAMetalDisplayLink",
    CAMETALDISPLAYLINK_RO,
    CAMETALDISPLAYLINK_META_RO,
    &raw const OBJC_CLASS_NSOBJECT,
    &raw const OBJC_METACLASS_NSOBJECT,
    &raw const CAMETALDISPLAYLINK_INSTANCE_METHODS.0 as *const u8,
    core::ptr::null()
);

static CABACKDROPLAYER_RO: Shared<Ro> = Shared(Ro {
    flags: 0,
    instance_start: 8,
    instance_size: 8,
    reserved: 0,
    ivar_layout: 0,
    name: c"CABackdropLayer".as_ptr().cast::<u8>(),
    methods: &raw const CABACKDROPLAYER_INSTANCE_METHODS.0 as *const u8,
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});
static CABACKDROPLAYER_META_RO: Shared<Ro> = Shared(Ro {
    flags: 1,
    instance_start: 40,
    instance_size: 40,
    reserved: 0,
    ivar_layout: 0,
    name: c"CABackdropLayer".as_ptr().cast::<u8>(),
    methods: core::ptr::null(),
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});
static CABACKDROPLAYER_META: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const OBJC_METACLASS_NSOBJECT,
    superclass: &raw const CALAYER_META.0,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const CABACKDROPLAYER_META_RO.0,
});
static CABACKDROPLAYER_CLASS: Shared<ClassObj> = Shared(ClassObj {
    isa: &raw const CABACKDROPLAYER_META.0,
    superclass: &raw const CALAYER_CLASS.0,
    cache: &raw const OBJC_EMPTY_CACHE,
    vtable: 0,
    data: &raw const CABACKDROPLAYER_RO.0,
});

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static CLASS_LIST: Shared<[*const ClassObj; 12]> = Shared([
    &raw const CALAYER_CLASS.0,
    &raw const CALAYERHOST_CLASS.0,
    &raw const CAMETALLAYER_CLASS.0,
    &raw const CAMETALDRAWABLE_CLASS.0,
    &raw const CABACKDROPLAYER_CLASS.0,
    &raw const CAOPENGLLAYER_CLASS.0,
    &raw const CASHAPELAYER_CLASS.0,
    &raw const CATRANSFORMLAYER_CLASS.0,
    &raw const CATRANSACTION_CLASS.0,
    &raw const CACONTEXT_CLASS.0,
    &raw const CAEDRMETADATA_CLASS.0,
    &raw const CAMETALDISPLAYLINK_CLASS.0,
]);
