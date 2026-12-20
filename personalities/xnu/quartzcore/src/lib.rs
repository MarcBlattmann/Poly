//! Poly's own `QuartzCore.framework`: a thin Mach-O dylib shim built for
//! `x86_64-apple-darwin` and linked via `rust-lld -flavor darwin` against
//! Poly's `libSystem`, `libobjc`, and `CoreFoundation`.
//!
//! Exports all 21 symbols Chrome for macOS imports from
//! `/System/Library/Frameworks/QuartzCore.framework/Versions/A/QuartzCore`
//! (`docs/macos/chrome-mac-imports.md`). Core logic lives in
//! `poly_appkit::quartzcore` and `poly_appkit::geometry`.

#![no_std]

extern crate alloc;

use alloc::collections::BTreeMap;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, Ordering};
use poly_appkit::geometry::{Point, Rect, Transform3D};
use poly_appkit::quartzcore::{
    CA_DYNAMIC_RANGE_HIGH, CA_DYNAMIC_RANGE_STANDARD, CA_FILTER_LINEAR, CA_FILTER_NEAREST, CA_GRAVITY_TOP_LEFT,
    CA_TRANSACTION_DISABLE_ACTIONS, LayerId, LayerTree, TransactionStack,
};

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
    fn CFAbsoluteTimeGetCurrent() -> f64;
    static __CFConstantStringClassReference: u8;
    #[link_name = "OBJC_CLASS_$_NSObject"]
    static OBJC_CLASS_NSOBJECT: ClassObj;
    #[link_name = "OBJC_METACLASS_$_NSObject"]
    static OBJC_METACLASS_NSOBJECT: ClassObj;
    #[link_name = "_objc_empty_cache"]
    static OBJC_EMPTY_CACHE: u64;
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
// Global state for CALayer and CATransaction
// ---------------------------------------------------------------------------

struct CaState {
    layers: LayerTree,
    obj_to_layer: BTreeMap<u64, LayerId>,
    layer_to_obj: BTreeMap<LayerId, u64>,
    tx: TransactionStack,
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
                obj_to_layer: BTreeMap::new(),
                layer_to_obj: BTreeMap::new(),
                tx: TransactionStack::new(),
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
    if let Some(l) = st.layers.get_mut(id) {
        l.set_frame(frame);
    }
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
}

extern "C" fn ca_layer_is_hidden(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    i8::from(st.layers.get(id).is_some_and(|l| l.hidden))
}

extern "C" fn ca_layer_set_hidden(this: u64, _cmd: u64, hidden: i8) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    if let Some(l) = st.layers.get_mut(id) {
        l.hidden = hidden != 0;
    }
}

extern "C" fn ca_layer_opacity(this: u64, _cmd: u64) -> f32 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.get(id).map_or(1.0, |l| l.opacity)
}

extern "C" fn ca_layer_set_opacity(this: u64, _cmd: u64, opacity: f32) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    if let Some(l) = st.layers.get_mut(id) {
        l.opacity = opacity;
    }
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
}

extern "C" fn ca_layer_contents_scale(this: u64, _cmd: u64) -> f64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.get(id).map_or(1.0, |l| l.contents_scale)
}

extern "C" fn ca_layer_set_contents_scale(this: u64, _cmd: u64, scale: f64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    if let Some(l) = st.layers.get_mut(id) {
        l.contents_scale = scale;
    }
}

extern "C" fn ca_layer_corner_radius(this: u64, _cmd: u64) -> f64 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    st.layers.get(id).map_or(0.0, |l| l.corner_radius)
}

extern "C" fn ca_layer_set_corner_radius(this: u64, _cmd: u64, r: f64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    if let Some(l) = st.layers.get_mut(id) {
        l.corner_radius = r;
    }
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
}

extern "C" fn ca_layer_masks_to_bounds(this: u64, _cmd: u64) -> i8 {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    i8::from(st.layers.get(id).is_some_and(|l| l.masks_to_bounds))
}

extern "C" fn ca_layer_set_masks_to_bounds(this: u64, _cmd: u64, m: i8) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    if let Some(l) = st.layers.get_mut(id) {
        l.masks_to_bounds = m != 0;
    }
}

extern "C" fn ca_layer_set_needs_display(this: u64, _cmd: u64) {
    let mut st = lock();
    let id = ensure_layer(&mut st, this);
    if let Some(l) = st.layers.get_mut(id) {
        l.set_needs_display();
    }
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

extern "C" fn ca_layer_new_cls(this: u64, _cmd: u64) -> u64 {
    // Minimal alloc+init helper handled via libobjc's NSObject alloc/init path.
    this
}

extern "C" fn ca_tx_begin(_cls: u64, _cmd: u64) {
    lock().tx.begin();
}
extern "C" fn ca_tx_commit(_cls: u64, _cmd: u64) {
    lock().tx.commit();
}
extern "C" fn ca_tx_flush(_cls: u64, _cmd: u64) {
    lock().tx.flush();
}
extern "C" fn ca_tx_lock(_cls: u64, _cmd: u64) {
    lock().tx.lock();
}
extern "C" fn ca_tx_unlock(_cls: u64, _cmd: u64) {
    lock().tx.unlock();
}
extern "C" fn ca_tx_anim_duration(_cls: u64, _cmd: u64) -> f64 {
    lock().tx.animation_duration()
}
extern "C" fn ca_tx_set_anim_duration(_cls: u64, _cmd: u64, d: f64) {
    lock().tx.set_animation_duration(d);
}
extern "C" fn ca_tx_disable_actions(_cls: u64, _cmd: u64) -> i8 {
    i8::from(lock().tx.disable_actions())
}
extern "C" fn ca_tx_set_disable_actions(_cls: u64, _cmd: u64, d: i8) {
    lock().tx.set_disable_actions(d != 0);
}

macro_rules! m {
    ($name:literal, $types:literal, $f:expr) => {
        Entry { name: concat!($name, "\0").as_ptr(), types: concat!($types, "\0").as_ptr(), imp: $f as *const () }
    };
}

static CALAYER_INSTANCE_METHODS: Shared<List<26>> = Shared(List {
    entsize: 24,
    count: 26,
    entries: [
        m!("init", "@16@0:8", ca_layer_init),
        m!("frame", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", ca_layer_frame),
        m!("setFrame:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", ca_layer_set_frame),
        m!("bounds", "{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8", ca_layer_bounds),
        m!("setBounds:", "v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16", ca_layer_set_bounds),
        m!("position", "{CGPoint=dd}16@0:8", ca_layer_position),
        m!("setPosition:", "v32@0:8{CGPoint=dd}16", ca_layer_set_position),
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
        m!("displayIfNeeded", "v16@0:8", ca_layer_display_if_needed),
        m!("superlayer", "@16@0:8", ca_layer_superlayer),
        m!("addSublayer:", "v24@0:8@16", ca_layer_add_sublayer),
        m!("removeFromSuperlayer", "v16@0:8", ca_layer_remove_from_superlayer),
    ],
});

static CALAYER_CLASS_METHODS: Shared<List<1>> =
    Shared(List { entsize: 24, count: 1, entries: [m!("layer", "@16@0:8", ca_layer_new_cls)] });

static CATX_CLASS_METHODS: Shared<List<9>> = Shared(List {
    entsize: 24,
    count: 9,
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
    core::ptr::null(),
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
    core::ptr::null(),
    core::ptr::null()
);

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
    core::ptr::null(),
    core::ptr::null()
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
    core::ptr::null(),
    core::ptr::null()
);

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static CLASS_LIST: Shared<[*const ClassObj; 10]> = Shared([
    &raw const CALAYER_CLASS.0,
    &raw const CALAYERHOST_CLASS.0,
    &raw const CAMETALLAYER_CLASS.0,
    &raw const CAOPENGLLAYER_CLASS.0,
    &raw const CASHAPELAYER_CLASS.0,
    &raw const CATRANSFORMLAYER_CLASS.0,
    &raw const CATRANSACTION_CLASS.0,
    &raw const CACONTEXT_CLASS.0,
    &raw const CAEDRMETADATA_CLASS.0,
    &raw const CAMETALDISPLAYLINK_CLASS.0,
]);
