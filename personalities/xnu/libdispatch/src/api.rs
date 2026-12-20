//! Exported C ABI for Poly's `libdispatch.dylib`.

use alloc::boxed::Box;
use core::ffi::{c_char, c_void};
use core::sync::atomic::AtomicIsize;

use poly_dispatch::data::DispatchData;
use poly_dispatch::group::{Group, NotifyItem};
use poly_dispatch::object::ObjectMeta;
use poly_dispatch::once::run_once;
use poly_dispatch::qos::{CONCURRENT_ATTR, GlobalQueueKind, QOS_CLASS_DEFAULT, QueueAttr, attr_make_with_qos_class};
use poly_dispatch::queue::{Queue, QueueKind, SpecificLookup, WorkItem};
use poly_dispatch::semaphore::Semaphore;
use poly_dispatch::source::{Source, SourceType, TimerConfig};
use poly_dispatch::time::{
    DISPATCH_TIME_FOREVER, DISPATCH_TIME_NOW, dispatch_time as calc_time, dispatch_walltime as calc_walltime,
    walltime_ns,
};

use crate::engine::{
    drain_main_queue, drain_queue_for_sync, enqueue, enqueue_delayed, ensure_main_queue_port, invoke_dtors, invoke_fn,
    notify_to_work, pop_current_queue, push_current_queue, run_main_forever, wait_until,
};
use crate::object::{
    DataObj, DispatchHeader, GLOBAL_DEFAULT_ID, GLOBAL_DEFAULT_OVERCOMMIT_ID, GroupObj, MAIN_QUEUE_ID, QueueObj, STATE,
    SemaphoreObj, SourceObj, SourceTypeDesc, destroy_object, global_queue_header, global_queue_id, header_of,
    is_static_queue_id, kind, meta_mut,
};
use crate::sys;

/// Static `timespec` layout for `dispatch_walltime`.
#[repr(C)]
pub struct Timespec {
    pub tv_sec: i64,
    pub tv_nsec: i64,
}

// ---------------------------------------------------------------------------
// Exported static data symbols
// ---------------------------------------------------------------------------

/// `DISPATCH_QUEUE_CONCURRENT` backing attribute struct.
#[unsafe(no_mangle)]
pub static _dispatch_queue_attr_concurrent: QueueAttr = CONCURRENT_ATTR;

#[unsafe(no_mangle)]
pub static _dispatch_source_type_data_add: SourceTypeDesc = SourceTypeDesc { ty: SourceType::DataAdd };
#[unsafe(no_mangle)]
pub static _dispatch_source_type_data_or: SourceTypeDesc = SourceTypeDesc { ty: SourceType::DataOr };
#[unsafe(no_mangle)]
pub static _dispatch_source_type_timer: SourceTypeDesc = SourceTypeDesc { ty: SourceType::Timer };
#[unsafe(no_mangle)]
pub static _dispatch_source_type_read: SourceTypeDesc = SourceTypeDesc { ty: SourceType::Read };
#[unsafe(no_mangle)]
pub static _dispatch_source_type_write: SourceTypeDesc = SourceTypeDesc { ty: SourceType::Write };
#[unsafe(no_mangle)]
pub static _dispatch_source_type_signal: SourceTypeDesc = SourceTypeDesc { ty: SourceType::Signal };
#[unsafe(no_mangle)]
pub static _dispatch_source_type_proc: SourceTypeDesc = SourceTypeDesc { ty: SourceType::Proc };
#[unsafe(no_mangle)]
pub static _dispatch_source_type_mach_recv: SourceTypeDesc = SourceTypeDesc { ty: SourceType::MachRecv };
#[unsafe(no_mangle)]
pub static _dispatch_source_type_memorypressure: SourceTypeDesc = SourceTypeDesc { ty: SourceType::MemoryPressure };

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/// Resolves a queue pointer to its numeric queue id (`MAIN_QUEUE_ID` if null).
///
/// # Safety
/// `queue` must be null or a valid dispatch queue pointer.
unsafe fn queue_id_of(queue: *const c_void) -> Option<u64> {
    // SAFETY: caller guarantees `queue` is null or starts with `DispatchHeader`.
    let hdr = unsafe { header_of(queue)? };
    (hdr.kind == kind::QUEUE).then_some(hdr.id)
}

/// Copies a block and builds a `WorkItem`.
///
/// # Safety
/// `block` must be null or a valid Clang block pointer.
unsafe fn block_work_item(block: *const c_void, barrier: bool, group_id: u64) -> Option<WorkItem> {
    if block.is_null() {
        return None;
    }
    // SAFETY: caller guarantees `block` is a valid Clang block pointer.
    let copied = unsafe { sys::block_copy(block) };
    if copied.is_null() {
        return None;
    }
    // SAFETY: `copied` is a valid non-null block returned by `_Block_copy`.
    let invoke = unsafe { sys::block_invoke_ptr(copied) };
    Some(WorkItem { func: invoke, context: copied as usize, is_block: true, barrier, group_id })
}

fn fn_work_item(func: usize, ctx: usize, barrier: bool, group_id: u64) -> WorkItem {
    WorkItem { func, context: ctx, is_block: false, barrier, group_id }
}

/// Shared implementation for `dispatch_queue_create`,
/// `dispatch_queue_create_with_target`, and `dispatch_queue_create_with_target$V2`.
///
/// # Safety
/// `label` must be null or NUL-terminated; `attr` must be null or a valid `QueueAttr`;
/// `target` must be null or a valid dispatch queue pointer.
unsafe fn create_queue(label: *const c_char, attr: *const QueueAttr, target: *const c_void) -> *mut c_void {
    // SAFETY: caller guarantees `label` is null or NUL-terminated.
    let label_bytes = unsafe { sys::c_str_bytes(label) };
    let (concurrent, qos_class, rel_prio) = if attr.is_null() {
        (false, 0u32, 0i32)
    } else {
        // SAFETY: caller guarantees `attr` points to a valid `QueueAttr`.
        let a = unsafe { &*attr };
        (a.concurrent, a.qos_class, a.relative_priority)
    };
    let target_id = if target.is_null() {
        None
    } else {
        // SAFETY: caller guarantees `target` is null or a valid dispatch queue.
        unsafe { queue_id_of(target) }
    };
    let qkind = if concurrent { QueueKind::Concurrent } else { QueueKind::Serial };

    let mut state = STATE.lock();
    state.ensure_init();
    let id = state.alloc_id();
    let obj = Box::new(QueueObj {
        header: DispatchHeader { isa: 0, kind: kind::QUEUE, _pad: 0, id },
        meta: ObjectMeta { target_queue: target_id, ..ObjectMeta::new() },
        queue: Queue::new(id, qkind, label_bytes, qos_class, rel_prio, target_id),
    });
    let ptr = Box::into_raw(obj);
    state.custom_queues.push(ptr as usize);
    ptr as *mut c_void
}

/// Shared implementation for `dispatch_sync` / `dispatch_barrier_sync` and `_f`.
///
/// # Safety
/// `queue` must be a valid dispatch queue pointer.
unsafe fn run_sync_with<F: FnOnce()>(queue: *const c_void, f: F) {
    // SAFETY: caller guarantees `queue` is a valid dispatch queue pointer.
    let Some(qid) = (unsafe { queue_id_of(queue) }) else {
        f();
        return;
    };

    // Avoid draining the main queue inline if called from a non-main context.
    if qid != MAIN_QUEUE_ID || sys::is_main_thread() {
        drain_queue_for_sync(qid);
    }

    push_current_queue(qid);
    f();
    pop_current_queue();
}

/// Shared implementation for `dispatch_source_set_event_handler` / `_f` and cancel handlers.
///
/// # Safety
/// `source` must be a valid dispatch source pointer; `new_handler` must own any copied block.
unsafe fn replace_source_handler(source: *mut c_void, is_event: bool, new_handler: Option<WorkItem>) {
    let old = {
        let _state = STATE.lock();
        // SAFETY: caller guarantees `source` is null or a valid dispatch object.
        let Some(hdr) = (unsafe { header_of(source) }) else {
            return;
        };
        if hdr.kind != kind::SOURCE {
            return;
        }
        // SAFETY: `hdr.kind == SOURCE` guarantees `source` is a `SourceObj`.
        let obj = unsafe { &mut *(source as *mut SourceObj) };
        if is_event {
            let p = obj.source.event_handler.take();
            obj.source.set_event_handler(new_handler);
            p
        } else {
            let p = obj.source.cancel_handler.take();
            obj.source.set_cancel_handler(new_handler);
            p
        }
    };
    if let Some(old_item) = old
        && old_item.is_block
    {
        // SAFETY: old handler block was copied via `_Block_copy` when installed.
        unsafe { sys::block_release(old_item.context as *const c_void) };
    }
}

// ---------------------------------------------------------------------------
// Object lifecycle
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_retain(object: *mut c_void) {
    if object.is_null() {
        return;
    }
    let mut state = STATE.lock();
    // SAFETY: caller guarantees `object` is a valid dispatch object.
    if let Some(meta) = unsafe { meta_mut(&mut state, object) } {
        meta.retain();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_release(object: *mut c_void) {
    if object.is_null() {
        return;
    }
    let (finalizer, extra_dtors) = {
        let mut state = STATE.lock();
        // SAFETY: caller guarantees `object` is a valid dispatch object.
        let Some(meta) = (unsafe { meta_mut(&mut state, object) }) else {
            return;
        };
        if !meta.release() {
            return;
        }
        // SAFETY: `meta.release()` returned true (refcount transitioned to 0).
        unsafe { destroy_object(&mut state, object) }
    };

    invoke_dtors(extra_dtors);
    if let Some((fin, ctx)) = finalizer {
        invoke_fn(fin, ctx);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_retain(object: *mut c_void) -> *mut c_void {
    // SAFETY: delegates to `dispatch_retain`.
    unsafe { dispatch_retain(object) };
    object
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn os_release(object: *mut c_void) {
    // SAFETY: delegates to `dispatch_release`.
    unsafe { dispatch_release(object) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_set_context(object: *mut c_void, context: *mut c_void) {
    if object.is_null() {
        return;
    }
    let mut state = STATE.lock();
    // SAFETY: caller guarantees `object` is a valid dispatch object.
    if let Some(meta) = unsafe { meta_mut(&mut state, object) } {
        meta.context = context as usize;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_get_context(object: *const c_void) -> *mut c_void {
    if object.is_null() {
        return core::ptr::null_mut();
    }
    let mut state = STATE.lock();
    // SAFETY: caller guarantees `object` is a valid dispatch object.
    match unsafe { meta_mut(&mut state, object as *mut c_void) } {
        Some(meta) => meta.context as *mut c_void,
        None => core::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_set_finalizer_f(
    object: *mut c_void,
    finalizer: Option<unsafe extern "C" fn(*mut c_void)>,
) {
    if object.is_null() {
        return;
    }
    let mut state = STATE.lock();
    // SAFETY: caller guarantees `object` is a valid dispatch object.
    if let Some(meta) = unsafe { meta_mut(&mut state, object) } {
        meta.finalizer = finalizer.map(|f| f as usize);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_set_target_queue(object: *mut c_void, queue: *const c_void) {
    if object.is_null() {
        return;
    }
    // SAFETY: caller guarantees `queue` is null or a valid dispatch queue.
    let target_id = if queue.is_null() { None } else { unsafe { queue_id_of(queue) } };
    let mut state = STATE.lock();
    // SAFETY: caller guarantees `object` is a valid dispatch object.
    let Some(hdr) = (unsafe { header_of(object) }) else {
        return;
    };
    let obj_kind = hdr.kind;
    let obj_id = hdr.id;
    if is_static_queue_id(obj_id) && obj_kind == kind::QUEUE {
        return;
    }
    // SAFETY: caller guarantees `object` is a valid dispatch object.
    if let Some(meta) = unsafe { meta_mut(&mut state, object) } {
        meta.target_queue = target_id;
    }
    match obj_kind {
        kind::QUEUE => {
            // SAFETY: `obj_kind == QUEUE` and non-static guarantees `QueueObj`.
            let qobj = unsafe { &mut *(object as *mut QueueObj) };
            qobj.queue.target_queue = target_id;
        }
        kind::SOURCE => {
            // SAFETY: `obj_kind == SOURCE` guarantees `SourceObj`.
            let sobj = unsafe { &mut *(object as *mut SourceObj) };
            sobj.source.target_queue = target_id.unwrap_or(global_queue_id(GlobalQueueKind::Default));
        }
        _ => {}
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_suspend(object: *mut c_void) {
    if object.is_null() {
        return;
    }
    let mut state = STATE.lock();
    // SAFETY: caller guarantees `object` is a valid dispatch object.
    if let Some(meta) = unsafe { meta_mut(&mut state, object) } {
        meta.suspend();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_resume(object: *mut c_void) {
    if object.is_null() {
        return;
    }
    let deferred_cancel = {
        let mut state = STATE.lock();
        // SAFETY: caller guarantees `object` is a valid dispatch object.
        let Some(hdr) = (unsafe { header_of(object) }) else {
            return;
        };
        let obj_kind = hdr.kind;
        // SAFETY: caller guarantees `object` is a valid dispatch object.
        let Some(meta) = (unsafe { meta_mut(&mut state, object) }) else {
            return;
        };
        if !meta.resume() {
            return;
        }
        if obj_kind == kind::SOURCE {
            // SAFETY: `obj_kind == SOURCE` guarantees `SourceObj`.
            let sobj = unsafe { &mut *(object as *mut SourceObj) };
            sobj.source.take_pending_cancel().map(|handler| (sobj.source.target_queue, handler))
        } else {
            None
        }
    };

    if let Some((target_q, handler)) = deferred_cancel {
        enqueue(target_q, handler);
    }
}

// ---------------------------------------------------------------------------
// Queues
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_queue_create(label: *const c_char, attr: *const QueueAttr) -> *mut c_void {
    // SAFETY: caller satisfies `create_queue` preconditions.
    unsafe { create_queue(label, attr, core::ptr::null()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_queue_create_with_target(
    label: *const c_char,
    attr: *const QueueAttr,
    target: *const c_void,
) -> *mut c_void {
    // SAFETY: caller satisfies `create_queue` preconditions.
    unsafe { create_queue(label, attr, target) }
}

#[unsafe(export_name = "dispatch_queue_create_with_target$V2")]
pub unsafe extern "C" fn dispatch_queue_create_with_target_v2(
    label: *const c_char,
    attr: *const QueueAttr,
    target: *const c_void,
) -> *mut c_void {
    // SAFETY: caller satisfies `create_queue` preconditions.
    unsafe { create_queue(label, attr, target) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_queue_get_label(queue: *const c_void) -> *const c_char {
    let mut state = STATE.lock();
    state.ensure_init();
    let qid = if queue.is_null() {
        match state.current_queue_stack.last().copied() {
            Some(id) => id,
            None => {
                if sys::is_main_thread() {
                    return c"com.apple.main-thread".as_ptr();
                } else {
                    return c"".as_ptr();
                }
            }
        }
    } else {
        // SAFETY: caller guarantees `queue` is a valid dispatch queue pointer.
        let Some(id) = (unsafe { queue_id_of(queue) }) else {
            return c"".as_ptr();
        };
        id
    };

    match state.queue_ref(qid) {
        Some(q) => q.label_bytes().as_ptr() as *const c_char,
        None => c"".as_ptr(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_queue_get_qos_class(queue: *const c_void, relative_priority_ptr: *mut i32) -> u32 {
    // SAFETY: caller guarantees `queue` is null or a valid dispatch queue pointer.
    let Some(qid) = (unsafe { queue_id_of(queue) }) else {
        if !relative_priority_ptr.is_null() {
            // SAFETY: caller guarantees non-null `relative_priority_ptr` is writable.
            unsafe { *relative_priority_ptr = 0 };
        }
        return 0;
    };
    let mut state = STATE.lock();
    state.ensure_init();
    let Some(q) = state.queue_ref(qid) else {
        if !relative_priority_ptr.is_null() {
            // SAFETY: caller guarantees non-null `relative_priority_ptr` is writable.
            unsafe { *relative_priority_ptr = 0 };
        }
        return 0;
    };
    if !relative_priority_ptr.is_null() {
        // SAFETY: caller guarantees non-null `relative_priority_ptr` is writable.
        unsafe { *relative_priority_ptr = q.relative_priority };
    }
    q.qos_class
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_queue_attr_make_with_qos_class(
    attr: *const QueueAttr,
    qos_class: u32,
    relative_priority: i32,
) -> *const QueueAttr {
    // SAFETY: caller guarantees `attr` is null or points to a valid `QueueAttr`.
    let base = if attr.is_null() { None } else { Some(unsafe { &*attr }) };
    match attr_make_with_qos_class(base, qos_class, relative_priority) {
        Some(r) => r as *const QueueAttr,
        None => core::ptr::null(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn dispatch_get_global_queue(identifier: isize, flags: usize) -> *const c_void {
    let Some(gkind) = GlobalQueueKind::from_identifier(identifier, flags) else {
        return core::ptr::null();
    };
    global_queue_header(gkind) as *const c_void
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_queue_set_specific(
    queue: *mut c_void,
    key: *const c_void,
    context: *mut c_void,
    destructor: Option<unsafe extern "C" fn(*mut c_void)>,
) {
    // SAFETY: caller guarantees `queue` is null or a valid dispatch queue.
    let Some(qid) = (unsafe { queue_id_of(queue) }) else {
        return;
    };
    let old = {
        let mut state = STATE.lock();
        state.ensure_init();
        state
            .queue_mut(qid)
            .and_then(|q| q.set_specific(key as usize, context as usize, destructor.map(|d| d as usize)))
    };
    if let Some((dtor, val)) = old {
        enqueue(global_queue_id(GlobalQueueKind::Default), fn_work_item(dtor, val, false, 0));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_queue_get_specific(queue: *const c_void, key: *const c_void) -> *mut c_void {
    // SAFETY: caller guarantees `queue` is null or a valid dispatch queue.
    let Some(qid) = (unsafe { queue_id_of(queue) }) else {
        return core::ptr::null_mut();
    };
    let mut state = STATE.lock();
    state.ensure_init();
    state.queue_ref(qid).map_or(core::ptr::null_mut(), |q| q.get_specific(key as usize) as *mut c_void)
}

#[unsafe(no_mangle)]
pub extern "C" fn dispatch_get_specific(key: *const c_void) -> *mut c_void {
    let mut state = STATE.lock();
    state.ensure_init();
    let Some(start_id) = state.current_queue_stack.last().copied() else {
        return core::ptr::null_mut();
    };
    let val = SpecificLookup::get_following_targets(start_id, key as usize, |id| state.queue_ref(id));
    val as *mut c_void
}

// ---------------------------------------------------------------------------
// Execution: async, barrier_async, sync, barrier_sync, after, apply
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_async(queue: *const c_void, block: *const c_void) {
    // SAFETY: caller guarantees `queue` is a valid queue and `block` is a valid block.
    let Some(qid) = (unsafe { queue_id_of(queue) }) else {
        return;
    };
    // SAFETY: caller guarantees `block` is a valid block pointer.
    if let Some(item) = unsafe { block_work_item(block, false, 0) } {
        enqueue(qid, item);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_async_f(
    queue: *const c_void,
    context: *mut c_void,
    work: Option<unsafe extern "C" fn(*mut c_void)>,
) {
    // SAFETY: caller guarantees `queue` is a valid queue.
    let Some(qid) = (unsafe { queue_id_of(queue) }) else {
        return;
    };
    if let Some(f) = work {
        enqueue(qid, fn_work_item(f as usize, context as usize, false, 0));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_barrier_async(queue: *const c_void, block: *const c_void) {
    // SAFETY: caller guarantees `queue` is a valid queue.
    let Some(qid) = (unsafe { queue_id_of(queue) }) else {
        return;
    };
    // SAFETY: caller guarantees `block` is a valid block pointer.
    if let Some(item) = unsafe { block_work_item(block, true, 0) } {
        enqueue(qid, item);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_barrier_async_f(
    queue: *const c_void,
    context: *mut c_void,
    work: Option<unsafe extern "C" fn(*mut c_void)>,
) {
    // SAFETY: caller guarantees `queue` is a valid queue.
    let Some(qid) = (unsafe { queue_id_of(queue) }) else {
        return;
    };
    if let Some(f) = work {
        enqueue(qid, fn_work_item(f as usize, context as usize, true, 0));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_sync(queue: *const c_void, block: *const c_void) {
    if block.is_null() {
        return;
    }
    // SAFETY: caller guarantees `queue` is valid and `block` is callable.
    unsafe {
        run_sync_with(queue, || sys::invoke_block(block));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_sync_f(
    queue: *const c_void,
    context: *mut c_void,
    work: Option<unsafe extern "C" fn(*mut c_void)>,
) {
    let Some(f) = work else {
        return;
    };
    // SAFETY: caller guarantees `queue` is valid and `f` is callable.
    unsafe {
        run_sync_with(queue, || f(context));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_barrier_sync(queue: *const c_void, block: *const c_void) {
    // SAFETY: delegates to `dispatch_sync` (single-threaded cooperative engine).
    unsafe { dispatch_sync(queue, block) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_barrier_sync_f(
    queue: *const c_void,
    context: *mut c_void,
    work: Option<unsafe extern "C" fn(*mut c_void)>,
) {
    // SAFETY: delegates to `dispatch_sync_f`.
    unsafe { dispatch_sync_f(queue, context, work) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_after(when: u64, queue: *const c_void, block: *const c_void) {
    // SAFETY: caller guarantees `queue` is a valid queue.
    let Some(qid) = (unsafe { queue_id_of(queue) }) else {
        return;
    };
    // SAFETY: caller guarantees `block` is a valid block pointer.
    let Some(item) = (unsafe { block_work_item(block, false, 0) }) else {
        return;
    };
    if when == DISPATCH_TIME_NOW {
        enqueue(qid, item);
    } else {
        enqueue_delayed(when, qid, item);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_after_f(
    when: u64,
    queue: *const c_void,
    context: *mut c_void,
    work: Option<unsafe extern "C" fn(*mut c_void)>,
) {
    // SAFETY: caller guarantees `queue` is a valid queue.
    let Some(qid) = (unsafe { queue_id_of(queue) }) else {
        return;
    };
    let Some(f) = work else {
        return;
    };
    let item = fn_work_item(f as usize, context as usize, false, 0);
    if when == DISPATCH_TIME_NOW {
        enqueue(qid, item);
    } else {
        enqueue_delayed(when, qid, item);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_apply(iterations: usize, queue: *const c_void, block: *const c_void) {
    if block.is_null() || iterations == 0 {
        return;
    }
    // SAFETY: caller guarantees `queue` is null or a valid dispatch queue.
    let qid = unsafe { queue_id_of(queue) }.unwrap_or(GLOBAL_DEFAULT_ID);
    push_current_queue(qid);
    for i in 0..iterations {
        // SAFETY: caller guarantees `block` accepts `(block, index)`.
        unsafe { sys::invoke_block_apply(block, i) };
    }
    pop_current_queue();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_apply_f(
    iterations: usize,
    queue: *const c_void,
    context: *mut c_void,
    work: Option<unsafe extern "C" fn(*mut c_void, usize)>,
) {
    let Some(f) = work else {
        return;
    };
    if iterations == 0 {
        return;
    }
    // SAFETY: caller guarantees `queue` is null or a valid dispatch queue.
    let qid = unsafe { queue_id_of(queue) }.unwrap_or(GLOBAL_DEFAULT_ID);
    push_current_queue(qid);
    for i in 0..iterations {
        // SAFETY: caller guarantees `f` is callable with `(context, i)`.
        unsafe { f(context, i) };
    }
    pop_current_queue();
}

// ---------------------------------------------------------------------------
// Once
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_once(predicate: *mut isize, block: *const c_void) {
    if predicate.is_null() || block.is_null() {
        return;
    }
    // SAFETY: caller guarantees `predicate` is a valid aligned `dispatch_once_t` pointer.
    let pred = unsafe { &*(predicate as *const AtomicIsize) };
    run_once(pred, || {
        // SAFETY: caller guarantees `block` is a valid Clang block.
        unsafe { sys::invoke_block(block) };
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_once_f(
    predicate: *mut isize,
    context: *mut c_void,
    function: Option<unsafe extern "C" fn(*mut c_void)>,
) {
    if predicate.is_null() {
        return;
    }
    let Some(f) = function else {
        return;
    };
    // SAFETY: caller guarantees `predicate` is a valid aligned `dispatch_once_t` pointer.
    let pred = unsafe { &*(predicate as *const AtomicIsize) };
    run_once(pred, || {
        // SAFETY: caller guarantees `f` is callable with `context`.
        unsafe { f(context) };
    });
}

// ---------------------------------------------------------------------------
// Groups
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn dispatch_group_create() -> *mut c_void {
    let mut state = STATE.lock();
    let id = state.alloc_id();
    let obj = Box::new(GroupObj {
        header: DispatchHeader { isa: 0, kind: kind::GROUP, _pad: 0, id },
        meta: ObjectMeta::new(),
        group: Group::new(),
    });
    let ptr = Box::into_raw(obj);
    state.groups.push(ptr as usize);
    ptr as *mut c_void
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_group_enter(group: *mut c_void) {
    if group.is_null() {
        return;
    }
    let _state = STATE.lock();
    // SAFETY: caller guarantees `group` is a valid `GroupObj`.
    let Some(hdr) = (unsafe { header_of(group) }) else {
        return;
    };
    if hdr.kind != kind::GROUP {
        return;
    }
    // SAFETY: `hdr.kind == GROUP` guarantees `GroupObj`.
    let gobj = unsafe { &mut *(group as *mut GroupObj) };
    gobj.group.enter();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_group_leave(group: *mut c_void) {
    if group.is_null() {
        return;
    }
    let notifies = {
        let state = STATE.lock();
        // SAFETY: caller guarantees `group` is a valid `GroupObj`.
        let Some(hdr) = (unsafe { header_of(group) }) else {
            return;
        };
        if hdr.kind != kind::GROUP {
            return;
        }
        // SAFETY: `hdr.kind == GROUP` guarantees `GroupObj`.
        let gobj = unsafe { &mut *(group as *mut GroupObj) };
        match gobj.group.leave() {
            Ok(items) => items,
            Err(_) => {
                drop(state);
                sys::trap();
            }
        }
    };
    for n in notifies {
        enqueue(n.queue_id, notify_to_work(n));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_group_async(group: *mut c_void, queue: *const c_void, block: *const c_void) {
    // SAFETY: caller guarantees `queue` is valid.
    let Some(qid) = (unsafe { queue_id_of(queue) }) else {
        return;
    };
    // SAFETY: caller guarantees `group` is null or a valid `GroupObj`.
    let gid = unsafe { header_of(group) }.filter(|h| h.kind == kind::GROUP).map_or(0, |h| h.id);
    // SAFETY: caller guarantees `block` is a valid block.
    let Some(item) = (unsafe { block_work_item(block, false, gid) }) else {
        return;
    };
    if gid != 0 {
        // SAFETY: `gid != 0` verified `group` is a `GroupObj`.
        unsafe { dispatch_group_enter(group) };
    }
    enqueue(qid, item);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_group_async_f(
    group: *mut c_void,
    queue: *const c_void,
    context: *mut c_void,
    work: Option<unsafe extern "C" fn(*mut c_void)>,
) {
    // SAFETY: caller guarantees `queue` is valid.
    let Some(qid) = (unsafe { queue_id_of(queue) }) else {
        return;
    };
    let Some(f) = work else {
        return;
    };
    // SAFETY: caller guarantees `group` is null or a valid `GroupObj`.
    let gid = unsafe { header_of(group) }.filter(|h| h.kind == kind::GROUP).map_or(0, |h| h.id);
    if gid != 0 {
        // SAFETY: `gid != 0` verified `group` is a `GroupObj`.
        unsafe { dispatch_group_enter(group) };
    }
    enqueue(qid, fn_work_item(f as usize, context as usize, false, gid));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_group_wait(group: *const c_void, timeout: u64) -> isize {
    // SAFETY: caller guarantees `group` is null or a valid `GroupObj`.
    let Some(hdr) = (unsafe { header_of(group) }) else {
        return 0;
    };
    if hdr.kind != kind::GROUP {
        return 0;
    }
    let gid = hdr.id;
    wait_until(timeout, || {
        let mut state = STATE.lock();
        state.group_mut(gid).is_none_or(|g| g.is_empty())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_group_notify(group: *mut c_void, queue: *const c_void, block: *const c_void) {
    // SAFETY: caller guarantees `queue` is valid.
    let Some(qid) = (unsafe { queue_id_of(queue) }) else {
        return;
    };
    // SAFETY: caller guarantees `block` is a valid block.
    let Some(item) = (unsafe { block_work_item(block, false, 0) }) else {
        return;
    };
    let notify = NotifyItem { queue_id: qid, work_fn: item.func as u64, ctx: item.context as u64, is_block: true };
    let immediate = {
        let _state = STATE.lock();
        // SAFETY: caller guarantees `group` is a valid `GroupObj`.
        let Some(hdr) = (unsafe { header_of(group) }) else {
            drop(_state);
            // SAFETY: `item.context` was copied via `_Block_copy` and never enqueued.
            unsafe { sys::block_release(item.context as *const c_void) };
            return;
        };
        if hdr.kind != kind::GROUP {
            drop(_state);
            // SAFETY: `item.context` was copied via `_Block_copy` and never enqueued.
            unsafe { sys::block_release(item.context as *const c_void) };
            return;
        }
        // SAFETY: `hdr.kind == GROUP` guarantees `GroupObj`.
        let gobj = unsafe { &mut *(group as *mut GroupObj) };
        gobj.group.add_notify(notify)
    };
    if let Some(n) = immediate {
        enqueue(n.queue_id, notify_to_work(n));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_group_notify_f(
    group: *mut c_void,
    queue: *const c_void,
    context: *mut c_void,
    work: Option<unsafe extern "C" fn(*mut c_void)>,
) {
    // SAFETY: caller guarantees `queue` is valid.
    let Some(qid) = (unsafe { queue_id_of(queue) }) else {
        return;
    };
    let Some(f) = work else {
        return;
    };
    let notify =
        NotifyItem { queue_id: qid, work_fn: f as usize as u64, ctx: context as usize as u64, is_block: false };
    let immediate = {
        let _state = STATE.lock();
        // SAFETY: caller guarantees `group` is a valid `GroupObj`.
        let Some(hdr) = (unsafe { header_of(group) }) else {
            return;
        };
        if hdr.kind != kind::GROUP {
            return;
        }
        // SAFETY: `hdr.kind == GROUP` guarantees `GroupObj`.
        let gobj = unsafe { &mut *(group as *mut GroupObj) };
        gobj.group.add_notify(notify)
    };
    if let Some(n) = immediate {
        enqueue(n.queue_id, notify_to_work(n));
    }
}

// ---------------------------------------------------------------------------
// Semaphores
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn dispatch_semaphore_create(value: isize) -> *mut c_void {
    let Some(sem) = Semaphore::new(value) else {
        return core::ptr::null_mut();
    };
    let mut state = STATE.lock();
    let id = state.alloc_id();
    let obj = Box::new(SemaphoreObj {
        header: DispatchHeader { isa: 0, kind: kind::SEMAPHORE, _pad: 0, id },
        meta: ObjectMeta::new(),
        semaphore: sem,
    });
    Box::into_raw(obj) as *mut c_void
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_semaphore_signal(dsema: *mut c_void) -> isize {
    if dsema.is_null() {
        return 0;
    }
    let _state = STATE.lock();
    // SAFETY: caller guarantees `dsema` is a valid `SemaphoreObj`.
    let Some(hdr) = (unsafe { header_of(dsema) }) else {
        return 0;
    };
    if hdr.kind != kind::SEMAPHORE {
        return 0;
    }
    // SAFETY: `hdr.kind == SEMAPHORE` guarantees `SemaphoreObj`.
    let obj = unsafe { &mut *(dsema as *mut SemaphoreObj) };
    isize::from(obj.semaphore.signal())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_semaphore_wait(dsema: *mut c_void, timeout: u64) -> isize {
    if dsema.is_null() {
        return 0;
    }
    let addr = dsema as usize;
    let acquired_fast = {
        let _state = STATE.lock();
        // SAFETY: caller guarantees `dsema` is a valid dispatch object.
        if !unsafe { header_of(dsema) }.is_some_and(|h| h.kind == kind::SEMAPHORE) {
            return 0;
        }
        // SAFETY: verified `kind == SEMAPHORE`.
        let obj = unsafe { &mut *(addr as *mut SemaphoreObj) };
        if obj.semaphore.try_acquire() {
            return 0;
        }
        obj.semaphore.add_waiter();
        false
    };
    let _ = acquired_fast;

    let rc = wait_until(timeout, || {
        let _state = STATE.lock();
        // SAFETY: caller keeps semaphore alive during wait.
        let obj = unsafe { &mut *(addr as *mut SemaphoreObj) };
        obj.semaphore.try_acquire()
    });

    {
        let _state = STATE.lock();
        // SAFETY: caller keeps semaphore alive during wait.
        let obj = unsafe { &mut *(addr as *mut SemaphoreObj) };
        obj.semaphore.remove_waiter();
    }

    rc
}

// ---------------------------------------------------------------------------
// Time
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn dispatch_time(when: u64, delta: i64) -> u64 {
    let tb = STATE.lock().timebase();
    calc_time(when, delta, sys::now_ticks, tb)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_walltime(when: *const Timespec, delta: i64) -> u64 {
    let base = if when.is_null() {
        None
    } else {
        // SAFETY: caller guarantees non-null `when` points to a valid `Timespec`.
        let ts = unsafe { &*when };
        Some((ts.tv_sec, ts.tv_nsec))
    };
    calc_walltime(base, delta, sys::now_wall_ns)
}

// ---------------------------------------------------------------------------
// Sources
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_source_create(
    source_type: *const SourceTypeDesc,
    handle: usize,
    mask: usize,
    queue: *const c_void,
) -> *mut c_void {
    if source_type.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: caller guarantees `source_type` points to one of `_dispatch_source_type_*`.
    let ty = unsafe { (*source_type).ty };
    let target_q = if queue.is_null() {
        global_queue_id(GlobalQueueKind::Default)
    } else {
        // SAFETY: caller guarantees `queue` is null or a valid dispatch queue.
        unsafe { queue_id_of(queue) }.unwrap_or(GLOBAL_DEFAULT_ID)
    };
    let Some(source) = Source::new(ty, handle, mask, target_q) else {
        return core::ptr::null_mut();
    };

    let mut state = STATE.lock();
    state.ensure_init();
    let id = state.alloc_id();
    let obj = Box::new(SourceObj {
        header: DispatchHeader { isa: 0, kind: kind::SOURCE, _pad: 0, id },
        // Sources start suspended (suspend_count == 1).
        meta: ObjectMeta::new_suspended(),
        source,
    });
    let ptr = Box::into_raw(obj);
    state.sources.push(ptr as usize);
    ptr as *mut c_void
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_source_set_event_handler(source: *mut c_void, handler: *const c_void) {
    // SAFETY: caller guarantees `handler` is null or a valid block.
    let item = unsafe { block_work_item(handler, false, 0) };
    // SAFETY: caller guarantees `source` is a valid dispatch source.
    unsafe { replace_source_handler(source, true, item) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_source_set_event_handler_f(
    source: *mut c_void,
    handler: Option<unsafe extern "C" fn(*mut c_void)>,
) {
    let ctx = {
        let mut state = STATE.lock();
        // SAFETY: caller guarantees `source` is a valid dispatch object.
        unsafe { meta_mut(&mut state, source) }.map_or(0, |m| m.context)
    };
    let item = handler.map(|f| fn_work_item(f as usize, ctx, false, 0));
    // SAFETY: caller guarantees `source` is a valid dispatch source.
    unsafe { replace_source_handler(source, true, item) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_source_set_cancel_handler(source: *mut c_void, handler: *const c_void) {
    // SAFETY: caller guarantees `handler` is null or a valid block.
    let item = unsafe { block_work_item(handler, false, 0) };
    // SAFETY: caller guarantees `source` is a valid dispatch source.
    unsafe { replace_source_handler(source, false, item) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_source_set_cancel_handler_f(
    source: *mut c_void,
    handler: Option<unsafe extern "C" fn(*mut c_void)>,
) {
    let ctx = {
        let mut state = STATE.lock();
        // SAFETY: caller guarantees `source` is a valid dispatch object.
        unsafe { meta_mut(&mut state, source) }.map_or(0, |m| m.context)
    };
    let item = handler.map(|f| fn_work_item(f as usize, ctx, false, 0));
    // SAFETY: caller guarantees `source` is a valid dispatch source.
    unsafe { replace_source_handler(source, false, item) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_source_set_timer(source: *mut c_void, start: u64, interval: u64, leeway: u64) {
    if source.is_null() {
        return;
    }
    let mut state = STATE.lock();
    let tb = state.timebase();
    // SAFETY: caller guarantees `source` is a valid dispatch object.
    let Some(hdr) = (unsafe { header_of(source) }) else {
        return;
    };
    if hdr.kind != kind::SOURCE {
        return;
    }
    // SAFETY: `hdr.kind == SOURCE` guarantees `SourceObj`.
    let sobj = unsafe { &mut *(source as *mut SourceObj) };
    if start == DISPATCH_TIME_FOREVER {
        sobj.source.clear_timer();
        return;
    }
    let (next_fire_ns, walltime) = if start == DISPATCH_TIME_NOW {
        (tb.ticks_to_ns(sys::now_ticks()), false)
    } else if let Some(w_ns) = walltime_ns(start) {
        (w_ns, true)
    } else {
        (tb.ticks_to_ns(start), false)
    };
    let one_shot = interval == 0 || interval == DISPATCH_TIME_FOREVER;
    sobj.source.set_timer(TimerConfig { next_fire_ns, interval_ns: interval, leeway_ns: leeway, walltime, one_shot });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_source_merge_data(source: *mut c_void, value: usize) {
    if source.is_null() {
        return;
    }
    let _state = STATE.lock();
    // SAFETY: caller guarantees `source` is a valid dispatch object.
    let Some(hdr) = (unsafe { header_of(source) }) else {
        return;
    };
    if hdr.kind != kind::SOURCE {
        return;
    }
    // SAFETY: `hdr.kind == SOURCE` guarantees `SourceObj`.
    let sobj = unsafe { &mut *(source as *mut SourceObj) };
    let _ = sobj.source.merge_data(value);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_source_cancel(source: *mut c_void) {
    if source.is_null() {
        return;
    }
    let cancel_item = {
        let _state = STATE.lock();
        // SAFETY: caller guarantees `source` is a valid dispatch object.
        let Some(hdr) = (unsafe { header_of(source) }) else {
            return;
        };
        if hdr.kind != kind::SOURCE {
            return;
        }
        // SAFETY: `hdr.kind == SOURCE` guarantees `SourceObj`.
        let sobj = unsafe { &mut *(source as *mut SourceObj) };
        sobj.source.mark_cancelled();
        if !sobj.meta.is_suspended() {
            sobj.source.take_pending_cancel().map(|h| (sobj.source.target_queue, h))
        } else {
            None
        }
    };
    if let Some((target_q, handler)) = cancel_item {
        enqueue(target_q, handler);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_source_testcancel(source: *const c_void) -> isize {
    if source.is_null() {
        return 0;
    }
    let _state = STATE.lock();
    // SAFETY: caller guarantees `source` is a valid dispatch object.
    let Some(hdr) = (unsafe { header_of(source) }) else {
        return 0;
    };
    if hdr.kind != kind::SOURCE {
        return 0;
    }
    // SAFETY: `hdr.kind == SOURCE` guarantees `SourceObj`.
    let sobj = unsafe { &*(source as *const SourceObj) };
    isize::from(sobj.source.is_cancelled())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_source_get_handle(source: *const c_void) -> usize {
    if source.is_null() {
        return 0;
    }
    let _state = STATE.lock();
    // SAFETY: caller guarantees `source` is a valid dispatch object.
    let Some(hdr) = (unsafe { header_of(source) }) else {
        return 0;
    };
    if hdr.kind != kind::SOURCE {
        return 0;
    }
    // SAFETY: `hdr.kind == SOURCE` guarantees `SourceObj`.
    let sobj = unsafe { &*(source as *const SourceObj) };
    sobj.source.handle()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_source_get_mask(source: *const c_void) -> usize {
    if source.is_null() {
        return 0;
    }
    let _state = STATE.lock();
    // SAFETY: caller guarantees `source` is a valid dispatch object.
    let Some(hdr) = (unsafe { header_of(source) }) else {
        return 0;
    };
    if hdr.kind != kind::SOURCE {
        return 0;
    }
    // SAFETY: `hdr.kind == SOURCE` guarantees `SourceObj`.
    let sobj = unsafe { &*(source as *const SourceObj) };
    sobj.source.mask()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_source_get_data(source: *const c_void) -> usize {
    if source.is_null() {
        return 0;
    }
    let _state = STATE.lock();
    // SAFETY: caller guarantees `source` is a valid dispatch object.
    let Some(hdr) = (unsafe { header_of(source) }) else {
        return 0;
    };
    if hdr.kind != kind::SOURCE {
        return 0;
    }
    // SAFETY: `hdr.kind == SOURCE` guarantees `SourceObj`.
    let sobj = unsafe { &*(source as *const SourceObj) };
    sobj.source.data()
}

// ---------------------------------------------------------------------------
// Data (immutable byte buffer objects)
// ---------------------------------------------------------------------------

fn alloc_data_obj(data: DispatchData) -> *mut c_void {
    let mut state = STATE.lock();
    let id = state.alloc_id();
    let obj = Box::new(DataObj {
        header: DispatchHeader { isa: 0, kind: kind::DATA, _pad: 0, id },
        meta: ObjectMeta::new(),
        data,
    });
    Box::into_raw(obj) as *mut c_void
}

/// # Safety
/// `data` must be null or a valid `DataObj` pointer.
unsafe fn data_ref<'a>(data: *const c_void) -> Option<&'a DispatchData> {
    // SAFETY: caller guarantees `data` is null or starts with `DispatchHeader`.
    let hdr = unsafe { header_of(data)? };
    if hdr.kind != kind::DATA {
        return None;
    }
    // SAFETY: `hdr.kind == DATA` guarantees `data` points to a `DataObj`.
    Some(unsafe { &(*(data as *const DataObj)).data })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_data_create(
    buffer: *const c_void,
    size: usize,
    _queue: *const c_void,
    _destructor: *const c_void,
) -> *mut c_void {
    let data = if buffer.is_null() || size == 0 {
        DispatchData::empty()
    } else {
        // SAFETY: caller guarantees `buffer` is valid for reading `size` bytes.
        let slice = unsafe { core::slice::from_raw_parts(buffer as *const u8, size) };
        DispatchData::from_bytes(slice)
    };
    alloc_data_obj(data)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_data_get_size(data: *const c_void) -> usize {
    // SAFETY: caller guarantees `data` is null or a valid `DataObj`.
    unsafe { data_ref(data) }.map_or(0, DispatchData::size)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_data_create_map(
    data: *const c_void,
    buffer_ptr: *mut *const c_void,
    size_ptr: *mut usize,
) -> *mut c_void {
    // SAFETY: caller guarantees `data` is null or a valid `DataObj`.
    let mapped = match unsafe { data_ref(data) } {
        Some(d) => d.map(),
        None => DispatchData::empty(),
    };
    let obj_ptr = alloc_data_obj(mapped);
    // SAFETY: `obj_ptr` was just allocated as a live `DataObj` with `refcount == 1`.
    let mapped_ref = unsafe { &(*(obj_ptr as *const DataObj)).data };
    if !size_ptr.is_null() {
        // SAFETY: caller guarantees non-null `size_ptr` is writable.
        unsafe { *size_ptr = mapped_ref.size() };
    }
    if !buffer_ptr.is_null() {
        let ptr =
            if mapped_ref.is_empty() { core::ptr::null() } else { mapped_ref.as_bytes().as_ptr() as *const c_void };
        // SAFETY: caller guarantees non-null `buffer_ptr` is writable.
        unsafe { *buffer_ptr = ptr };
    }
    obj_ptr
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dispatch_data_create_concat(data1: *const c_void, data2: *const c_void) -> *mut c_void {
    // SAFETY: caller guarantees `data1` and `data2` are null or valid `DataObj`s.
    let d1 = unsafe { data_ref(data1) };
    // SAFETY: see above.
    let d2 = unsafe { data_ref(data2) };
    let combined = match (d1, d2) {
        (Some(a), Some(b)) => a.concat(b),
        (Some(a), None) => a.clone(),
        (None, Some(b)) => b.clone(),
        (None, None) => DispatchData::empty(),
    };
    alloc_data_obj(combined)
}

// ---------------------------------------------------------------------------
// Main queue & CoreFoundation integration
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn dispatch_main() -> ! {
    run_main_forever()
}

#[unsafe(no_mangle)]
pub extern "C" fn _dispatch_main_queue_callback_4CF(_msg: *mut c_void) {
    drain_main_queue();
}

#[unsafe(no_mangle)]
pub extern "C" fn _dispatch_get_main_queue_port_4CF() -> u32 {
    ensure_main_queue_port()
}

// Silence unused import warnings for constants that document the mapping.
const _: u32 = QOS_CLASS_DEFAULT;
const _: u64 = GLOBAL_DEFAULT_OVERCOMMIT_ID;
