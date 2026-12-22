//! Common dispatch object header, heap object layouts, static dispatch
//! singletons, and library-wide runtime state.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::ffi::c_void;

use poly_dispatch::data::DispatchData;
use poly_dispatch::group::Group;
use poly_dispatch::object::ObjectMeta;
use poly_dispatch::qos::GlobalQueueKind;
use poly_dispatch::queue::{DelayedItem, Queue};
use poly_dispatch::semaphore::Semaphore;
use poly_dispatch::source::{Source, SourceType};
use poly_dispatch::time::Timebase;

use crate::SpinCell;

/// Reserved id for `_dispatch_main_q`.
pub const MAIN_QUEUE_ID: u64 = 1;

/// Reserved ids for global concurrent root queues.
pub const GLOBAL_USER_INTERACTIVE_ID: u64 = 2;
pub const GLOBAL_USER_INITIATED_ID: u64 = 3;
pub const GLOBAL_DEFAULT_ID: u64 = 4;
pub const GLOBAL_UTILITY_ID: u64 = 5;
pub const GLOBAL_BACKGROUND_ID: u64 = 6;
pub const GLOBAL_DEFAULT_OVERCOMMIT_ID: u64 = 7;

/// First dynamically allocated dispatch object id.
const FIRST_DYNAMIC_ID: u64 = 100;

/// Discriminants stored in [`DispatchHeader::kind`].
pub mod kind {
    pub const QUEUE: u32 = 1;
    pub const GROUP: u32 = 2;
    pub const SEMAPHORE: u32 = 3;
    pub const SOURCE: u32 = 4;
    pub const DATA: u32 = 5;
}

/// Common header at offset 0 of every dispatch object (both static and heap).
#[repr(C)]
pub struct DispatchHeader {
    pub isa: *const c_void,
    pub kind: u32,
    pub _pad: u32,
    pub id: u64,
}

// SAFETY: `DispatchHeader` is read-only static metadata or protected by `STATE`.
unsafe impl Sync for DispatchHeader {}
// SAFETY: `isa` points to an immutable static ObjC class descriptor.
unsafe impl Send for DispatchHeader {}

impl DispatchHeader {
    pub const fn new(kind: u32, id: u64) -> Self {
        Self { isa: (&raw const OS_DISPATCH_OBJECT_CLASS.0).cast(), kind, _pad: 0, id }
    }
}

#[repr(transparent)]
struct Shared<T>(T);
// SAFETY: static Objective-C class metadata is immutable once loaded by dyld.
unsafe impl<T> Sync for Shared<T> {}

#[repr(C)]
struct ObjcClass {
    isa: *const ObjcClass,
    superclass: *const ObjcClass,
    cache: *const u64,
    vtable: usize,
    data: *const ObjcRo,
}

#[repr(C)]
struct ObjcRo {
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
struct ObjcMethod {
    name: *const u8,
    types: *const u8,
    imp: *const (),
}

#[repr(C)]
struct ObjcMethodList<const N: usize> {
    entsize: u32,
    count: u32,
    entries: [ObjcMethod; N],
}

static EMPTY_CACHE: u64 = 0;

extern "C" fn os_obj_initialize(_cls: u64, _cmd: u64) {}

extern "C" fn os_obj_retain(this: *mut c_void, _cmd: u64) -> *mut c_void {
    // SAFETY: `this` is a dispatch object whose header starts with `DispatchHeader`.
    unsafe { crate::api::dispatch_retain(this) };
    this
}

extern "C" fn os_obj_release(this: *mut c_void, _cmd: u64) {
    // SAFETY: `this` is a dispatch object whose header starts with `DispatchHeader`.
    unsafe { crate::api::dispatch_release(this) };
}

extern "C" fn os_obj_autorelease(this: *mut c_void, _cmd: u64) -> *mut c_void {
    this
}

extern "C" fn os_obj_retain_count(_this: u64, _cmd: u64) -> usize {
    1
}

extern "C" fn os_obj_self(this: u64, _cmd: u64) -> u64 {
    this
}

extern "C" fn os_obj_class(_this: u64, _cmd: u64) -> u64 {
    (&raw const OS_DISPATCH_OBJECT_CLASS.0) as u64
}

extern "C" fn os_obj_is_equal(this: u64, _cmd: u64, other: u64) -> i8 {
    i8::from(this == other)
}

extern "C" fn os_obj_hash(this: u64, _cmd: u64) -> usize {
    this as usize
}

extern "C" fn os_obj_responds(_this: u64, _cmd: u64, _sel: u64) -> i8 {
    0
}

static OS_DISPATCH_INST_METHODS: Shared<ObjcMethodList<9>> = Shared(ObjcMethodList {
    entsize: 24,
    count: 9,
    entries: [
        ObjcMethod { name: b"retain\0".as_ptr(), types: b"@16@0:8\0".as_ptr(), imp: os_obj_retain as *const () },
        ObjcMethod { name: b"release\0".as_ptr(), types: b"v16@0:8\0".as_ptr(), imp: os_obj_release as *const () },
        ObjcMethod {
            name: b"autorelease\0".as_ptr(),
            types: b"@16@0:8\0".as_ptr(),
            imp: os_obj_autorelease as *const (),
        },
        ObjcMethod {
            name: b"retainCount\0".as_ptr(),
            types: b"Q16@0:8\0".as_ptr(),
            imp: os_obj_retain_count as *const (),
        },
        ObjcMethod { name: b"self\0".as_ptr(), types: b"@16@0:8\0".as_ptr(), imp: os_obj_self as *const () },
        ObjcMethod { name: b"class\0".as_ptr(), types: b"#16@0:8\0".as_ptr(), imp: os_obj_class as *const () },
        ObjcMethod { name: b"isEqual:\0".as_ptr(), types: b"B24@0:8@16\0".as_ptr(), imp: os_obj_is_equal as *const () },
        ObjcMethod { name: b"hash\0".as_ptr(), types: b"Q16@0:8\0".as_ptr(), imp: os_obj_hash as *const () },
        ObjcMethod {
            name: b"respondsToSelector:\0".as_ptr(),
            types: b"B24@0:8:16\0".as_ptr(),
            imp: os_obj_responds as *const (),
        },
    ],
});

static OS_DISPATCH_CLS_METHODS: Shared<ObjcMethodList<1>> = Shared(ObjcMethodList {
    entsize: 24,
    count: 1,
    entries: [ObjcMethod {
        name: b"initialize\0".as_ptr(),
        types: b"v16@0:8\0".as_ptr(),
        imp: os_obj_initialize as *const (),
    }],
});

static OS_DISPATCH_RO: Shared<ObjcRo> = Shared(ObjcRo {
    flags: 2, // RO_ROOT
    instance_start: 8,
    instance_size: 24,
    reserved: 0,
    ivar_layout: 0,
    name: b"OS_dispatch_object\0".as_ptr(),
    methods: (&raw const OS_DISPATCH_INST_METHODS.0).cast(),
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});

static OS_DISPATCH_META_RO: Shared<ObjcRo> = Shared(ObjcRo {
    flags: 3, // RO_META | RO_ROOT
    instance_start: 40,
    instance_size: 40,
    reserved: 0,
    ivar_layout: 0,
    name: b"OS_dispatch_object\0".as_ptr(),
    methods: (&raw const OS_DISPATCH_CLS_METHODS.0).cast(),
    protocols: 0,
    ivars: 0,
    weak_ivar_layout: 0,
    properties: 0,
});

static OS_DISPATCH_META_CLASS: Shared<ObjcClass> = Shared(ObjcClass {
    isa: &raw const OS_DISPATCH_META_CLASS.0,
    superclass: &raw const OS_DISPATCH_OBJECT_CLASS.0,
    cache: &raw const EMPTY_CACHE,
    vtable: 0,
    data: &raw const OS_DISPATCH_META_RO.0,
});

static OS_DISPATCH_OBJECT_CLASS: Shared<ObjcClass> = Shared(ObjcClass {
    isa: &raw const OS_DISPATCH_META_CLASS.0,
    superclass: core::ptr::null(),
    cache: &raw const EMPTY_CACHE,
    vtable: 0,
    data: &raw const OS_DISPATCH_RO.0,
});

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static OS_DISPATCH_CLASSLIST: Shared<*const ObjcClass> = Shared(&raw const OS_DISPATCH_OBJECT_CLASS.0);

/// Descriptor stored in each exported `_dispatch_source_type_*` symbol.
#[repr(C)]
pub struct SourceTypeDesc {
    pub ty: SourceType,
}

// SAFETY: `SourceTypeDesc` is immutable static data.
unsafe impl Sync for SourceTypeDesc {}

/// Heap-allocated custom dispatch queue object.
#[repr(C)]
pub struct QueueObj {
    pub header: DispatchHeader,
    pub meta: ObjectMeta,
    pub queue: Queue,
}

/// Heap-allocated dispatch group object.
#[repr(C)]
pub struct GroupObj {
    pub header: DispatchHeader,
    pub meta: ObjectMeta,
    pub group: Group,
}

/// Heap-allocated dispatch semaphore object.
#[repr(C)]
pub struct SemaphoreObj {
    pub header: DispatchHeader,
    pub meta: ObjectMeta,
    pub semaphore: Semaphore,
}

/// Heap-allocated dispatch source object.
#[repr(C)]
pub struct SourceObj {
    pub header: DispatchHeader,
    pub meta: ObjectMeta,
    pub source: Source,
}

/// Heap-allocated dispatch data object (immutable byte buffer).
#[repr(C)]
pub struct DataObj {
    pub header: DispatchHeader,
    pub meta: ObjectMeta,
    pub data: DispatchData,
}

/// Static header for the main queue (`_dispatch_main_q`).
#[unsafe(no_mangle)]
pub static _dispatch_main_q: DispatchHeader = DispatchHeader::new(kind::QUEUE, MAIN_QUEUE_ID);

/// Static headers for the global concurrent queues.
pub static GLOBAL_USER_INTERACTIVE_Q: DispatchHeader = DispatchHeader::new(kind::QUEUE, GLOBAL_USER_INTERACTIVE_ID);
pub static GLOBAL_USER_INITIATED_Q: DispatchHeader = DispatchHeader::new(kind::QUEUE, GLOBAL_USER_INITIATED_ID);
pub static GLOBAL_DEFAULT_Q: DispatchHeader = DispatchHeader::new(kind::QUEUE, GLOBAL_DEFAULT_ID);
pub static GLOBAL_UTILITY_Q: DispatchHeader = DispatchHeader::new(kind::QUEUE, GLOBAL_UTILITY_ID);
pub static GLOBAL_BACKGROUND_Q: DispatchHeader = DispatchHeader::new(kind::QUEUE, GLOBAL_BACKGROUND_ID);
pub static GLOBAL_DEFAULT_OVERCOMMIT_Q: DispatchHeader = DispatchHeader::new(kind::QUEUE, GLOBAL_DEFAULT_OVERCOMMIT_ID);

pub const fn global_queue_id(kind: GlobalQueueKind) -> u64 {
    match kind {
        GlobalQueueKind::UserInteractive => GLOBAL_USER_INTERACTIVE_ID,
        GlobalQueueKind::UserInitiated => GLOBAL_USER_INITIATED_ID,
        GlobalQueueKind::Default => GLOBAL_DEFAULT_ID,
        GlobalQueueKind::Utility => GLOBAL_UTILITY_ID,
        GlobalQueueKind::Background => GLOBAL_BACKGROUND_ID,
        GlobalQueueKind::DefaultOvercommit => GLOBAL_DEFAULT_OVERCOMMIT_ID,
    }
}

pub fn global_queue_header(kind: GlobalQueueKind) -> *const DispatchHeader {
    match kind {
        GlobalQueueKind::UserInteractive => &GLOBAL_USER_INTERACTIVE_Q,
        GlobalQueueKind::UserInitiated => &GLOBAL_USER_INITIATED_Q,
        GlobalQueueKind::Default => &GLOBAL_DEFAULT_Q,
        GlobalQueueKind::Utility => &GLOBAL_UTILITY_Q,
        GlobalQueueKind::Background => &GLOBAL_BACKGROUND_Q,
        GlobalQueueKind::DefaultOvercommit => &GLOBAL_DEFAULT_OVERCOMMIT_Q,
    }
}

/// Returns `true` if `id` identifies the main queue or a global root queue.
#[inline]
pub const fn is_static_queue_id(id: u64) -> bool {
    id >= MAIN_QUEUE_ID && id <= GLOBAL_DEFAULT_OVERCOMMIT_ID
}

/// Global dispatch runtime state protected by [`STATE`].
pub struct GlobalState {
    initialized: bool,
    pub main_queue: Option<Queue>,
    pub global_queues: [Option<Queue>; 6],
    pub main_meta: ObjectMeta,
    pub global_metas: [ObjectMeta; 6],
    /// Raw pointers to live custom `QueueObj` allocations.
    pub custom_queues: Vec<usize>,
    /// Raw pointers to live `SourceObj` allocations.
    pub sources: Vec<usize>,
    /// Raw pointers to live `GroupObj` allocations.
    pub groups: Vec<usize>,
    /// Delayed items scheduled via `dispatch_after` / `dispatch_after_f`.
    pub delayed: Vec<DelayedItem>,
    pub delayed_seq: u64,
    /// Stack of queue ids currently executing on the thread.
    pub current_queue_stack: Vec<u64>,
    /// Lazily allocated Mach receive port for `_dispatch_get_main_queue_port_4CF`.
    pub main_queue_port: u32,
    /// Lazily allocated Mach receive port for timed waits.
    pub wait_port: u32,
    /// Cached Mach timebase info.
    pub timebase: Option<Timebase>,
    /// Monotonic id generator for dynamically allocated objects.
    pub next_id: u64,
}

// SAFETY: `GlobalState` is only accessed while holding the `STATE` spinlock.
unsafe impl Send for GlobalState {}

impl GlobalState {
    pub const fn new() -> Self {
        Self {
            initialized: false,
            main_queue: None,
            global_queues: [None, None, None, None, None, None],
            main_meta: ObjectMeta::immortal(),
            global_metas: [
                ObjectMeta::immortal(),
                ObjectMeta::immortal(),
                ObjectMeta::immortal(),
                ObjectMeta::immortal(),
                ObjectMeta::immortal(),
                ObjectMeta::immortal(),
            ],
            custom_queues: Vec::new(),
            sources: Vec::new(),
            groups: Vec::new(),
            delayed: Vec::new(),
            delayed_seq: 0,
            current_queue_stack: Vec::new(),
            main_queue_port: 0,
            wait_port: 0,
            timebase: None,
            next_id: FIRST_DYNAMIC_ID,
        }
    }

    pub fn ensure_init(&mut self) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        self.main_queue = Some(Queue::new_main(MAIN_QUEUE_ID));
        self.global_queues[0] = Some(Queue::new_global(GLOBAL_USER_INTERACTIVE_ID, GlobalQueueKind::UserInteractive));
        self.global_queues[1] = Some(Queue::new_global(GLOBAL_USER_INITIATED_ID, GlobalQueueKind::UserInitiated));
        self.global_queues[2] = Some(Queue::new_global(GLOBAL_DEFAULT_ID, GlobalQueueKind::Default));
        self.global_queues[3] = Some(Queue::new_global(GLOBAL_UTILITY_ID, GlobalQueueKind::Utility));
        self.global_queues[4] = Some(Queue::new_global(GLOBAL_BACKGROUND_ID, GlobalQueueKind::Background));
        self.global_queues[5] =
            Some(Queue::new_global(GLOBAL_DEFAULT_OVERCOMMIT_ID, GlobalQueueKind::DefaultOvercommit));
    }

    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    pub fn timebase(&mut self) -> Timebase {
        if let Some(tb) = self.timebase {
            tb
        } else {
            let tb = crate::sys::query_timebase();
            self.timebase = Some(tb);
            tb
        }
    }

    pub fn queue_mut(&mut self, id: u64) -> Option<&mut Queue> {
        self.ensure_init();
        if id == MAIN_QUEUE_ID {
            return self.main_queue.as_mut();
        }
        if (GLOBAL_USER_INTERACTIVE_ID..=GLOBAL_DEFAULT_OVERCOMMIT_ID).contains(&id) {
            let idx = (id - GLOBAL_USER_INTERACTIVE_ID) as usize;
            return self.global_queues[idx].as_mut();
        }
        for &ptr in &self.custom_queues {
            // SAFETY: `custom_queues` only holds pointers to live `QueueObj` allocations.
            let obj = unsafe { &mut *(ptr as *mut QueueObj) };
            if obj.header.id == id {
                return Some(&mut obj.queue);
            }
        }
        None
    }

    pub fn queue_ref(&self, id: u64) -> Option<&Queue> {
        if id == MAIN_QUEUE_ID {
            return self.main_queue.as_ref();
        }
        if (GLOBAL_USER_INTERACTIVE_ID..=GLOBAL_DEFAULT_OVERCOMMIT_ID).contains(&id) {
            let idx = (id - GLOBAL_USER_INTERACTIVE_ID) as usize;
            return self.global_queues[idx].as_ref();
        }
        for &ptr in &self.custom_queues {
            // SAFETY: `custom_queues` only holds pointers to live `QueueObj` allocations.
            let obj = unsafe { &*(ptr as *const QueueObj) };
            if obj.header.id == id {
                return Some(&obj.queue);
            }
        }
        None
    }

    pub fn queue_meta_mut(&mut self, id: u64) -> Option<&mut ObjectMeta> {
        if id == MAIN_QUEUE_ID {
            return Some(&mut self.main_meta);
        }
        if (GLOBAL_USER_INTERACTIVE_ID..=GLOBAL_DEFAULT_OVERCOMMIT_ID).contains(&id) {
            let idx = (id - GLOBAL_USER_INTERACTIVE_ID) as usize;
            return Some(&mut self.global_metas[idx]);
        }
        for &ptr in &self.custom_queues {
            // SAFETY: `custom_queues` only holds pointers to live `QueueObj` allocations.
            let obj = unsafe { &mut *(ptr as *mut QueueObj) };
            if obj.header.id == id {
                return Some(&mut obj.meta);
            }
        }
        None
    }

    pub fn is_queue_suspended(&self, id: u64) -> bool {
        if is_static_queue_id(id) {
            return false;
        }
        for &ptr in &self.custom_queues {
            // SAFETY: `custom_queues` only holds pointers to live `QueueObj` allocations.
            let obj = unsafe { &*(ptr as *const QueueObj) };
            if obj.header.id == id {
                return obj.meta.is_suspended();
            }
        }
        false
    }

    pub fn group_mut(&mut self, id: u64) -> Option<&mut Group> {
        for &ptr in &self.groups {
            // SAFETY: `groups` only holds pointers to live `GroupObj` allocations.
            let obj = unsafe { &mut *(ptr as *mut GroupObj) };
            if obj.header.id == id {
                return Some(&mut obj.group);
            }
        }
        None
    }

    pub fn source_mut(&mut self, id: u64) -> Option<&mut SourceObj> {
        for &ptr in &self.sources {
            // SAFETY: `sources` only holds pointers to live `SourceObj` allocations.
            let obj = unsafe { &mut *(ptr as *mut SourceObj) };
            if obj.header.id == id {
                return Some(obj);
            }
        }
        None
    }
}

pub static STATE: SpinCell<GlobalState> = SpinCell::new(GlobalState::new());

/// Reads the `DispatchHeader` of an opaque dispatch object pointer.
///
/// # Safety
/// `obj` must be null or a valid dispatch object pointer starting with `DispatchHeader`.
pub unsafe fn header_of<'a>(obj: *const c_void) -> Option<&'a DispatchHeader> {
    if obj.is_null() {
        return None;
    }
    // SAFETY: caller guarantees `obj` begins with a `DispatchHeader`.
    Some(unsafe { &*(obj as *const DispatchHeader) })
}

/// Returns a mutable reference to an object's `ObjectMeta` while `state` is locked.
///
/// # Safety
/// `obj` must be a valid dispatch object pointer whose lifetime is protected by `state`.
pub unsafe fn meta_mut(state: &mut GlobalState, obj: *mut c_void) -> Option<&mut ObjectMeta> {
    // SAFETY: caller guarantees `obj` begins with a valid `DispatchHeader`.
    let hdr = unsafe { header_of(obj)? };
    match hdr.kind {
        kind::QUEUE => {
            if is_static_queue_id(hdr.id) {
                state.queue_meta_mut(hdr.id)
            } else {
                // SAFETY: `hdr.kind == QUEUE` and not static means `obj` is a heap `QueueObj`.
                Some(unsafe { &mut (*(obj as *mut QueueObj)).meta })
            }
        }
        // SAFETY: each branch matches the concrete `#[repr(C)]` struct for `hdr.kind`.
        kind::GROUP => Some(unsafe { &mut (*(obj as *mut GroupObj)).meta }),
        // SAFETY: see above.
        kind::SEMAPHORE => Some(unsafe { &mut (*(obj as *mut SemaphoreObj)).meta }),
        // SAFETY: see above.
        kind::SOURCE => Some(unsafe { &mut (*(obj as *mut SourceObj)).meta }),
        // SAFETY: see above.
        kind::DATA => Some(unsafe { &mut (*(obj as *mut DataObj)).meta }),
        _ => None,
    }
}

/// A `(function_ptr, context)` callback pair for finalizers and destructors.
pub type DtorPair = (usize, usize);

/// Finalizes and frees a heap-allocated dispatch object whose refcount reached 0.
///
/// Returns an optional `(finalizer_fn, context)` and any queue-specific
/// destructors to invoke after the lock is released.
///
/// # Safety
/// `obj` must be a heap-allocated dispatch object whose refcount just reached 0.
pub unsafe fn destroy_object(state: &mut GlobalState, obj: *mut c_void) -> (Option<DtorPair>, Vec<DtorPair>) {
    // SAFETY: caller guarantees `obj` is a valid heap dispatch object.
    let hdr = unsafe { &*(obj as *const DispatchHeader) };
    let obj_kind = hdr.kind;
    let obj_addr = obj as usize;
    let mut finalizer = None;
    let mut extra_dtors = Vec::new();

    match obj_kind {
        kind::QUEUE => {
            state.custom_queues.retain(|&p| p != obj_addr);
            // SAFETY: removed from registry; exclusive ownership transfers to `Box`.
            let mut boxed = unsafe { Box::from_raw(obj as *mut QueueObj) };
            finalizer = boxed.meta.finalizer_if_nonnull_context();
            extra_dtors = boxed.queue.take_all_specifics();
        }
        kind::GROUP => {
            state.groups.retain(|&p| p != obj_addr);
            // SAFETY: removed from registry; exclusive ownership transfers to `Box`.
            let boxed = unsafe { Box::from_raw(obj as *mut GroupObj) };
            finalizer = boxed.meta.finalizer_if_nonnull_context();
        }
        kind::SEMAPHORE => {
            // SAFETY: `hdr.kind == SEMAPHORE` means `obj` is a heap `SemaphoreObj`.
            let boxed = unsafe { Box::from_raw(obj as *mut SemaphoreObj) };
            if boxed.semaphore.is_under_initial() {
                drop(boxed);
                crate::sys::trap();
            }
            finalizer = boxed.meta.finalizer_if_nonnull_context();
        }
        kind::SOURCE => {
            state.sources.retain(|&p| p != obj_addr);
            // SAFETY: removed from registry; exclusive ownership transfers to `Box`.
            let boxed = unsafe { Box::from_raw(obj as *mut SourceObj) };
            finalizer = boxed.meta.finalizer_if_nonnull_context();
        }
        kind::DATA => {
            // SAFETY: `hdr.kind == DATA` means `obj` is a heap `DataObj`.
            let boxed = unsafe { Box::from_raw(obj as *mut DataObj) };
            finalizer = boxed.meta.finalizer_if_nonnull_context();
        }
        _ => {}
    }

    (finalizer, extra_dtors)
}
