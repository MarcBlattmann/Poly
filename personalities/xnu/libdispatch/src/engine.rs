//! Cooperative single-threaded-safe dispatch pump engine.
//!
//! All state mutations happen under [`STATE`]; the spinlock is ALWAYS
//! released before invoking any user block, function pointer, finalizer, or
//! destructor.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::ffi::c_void;

use poly_dispatch::group::NotifyItem;
use poly_dispatch::queue::{DelayedItem, WorkItem};
use poly_dispatch::semaphore::KERN_OPERATION_TIMED_OUT;
use poly_dispatch::time::{DISPATCH_TIME_FOREVER, DISPATCH_TIME_NOW, NSEC_PER_MSEC, remaining_ns};

use crate::object::{
    GLOBAL_DEFAULT_OVERCOMMIT_ID, GLOBAL_USER_INTERACTIVE_ID, MAIN_QUEUE_ID, QueueObj, STATE, SourceObj,
};
use crate::sys;

/// Invokes a C callback `fn(ctx)` without holding any lock.
pub fn invoke_fn(func: usize, ctx: usize) {
    if func == 0 {
        return;
    }
    // SAFETY: `func` is a caller-supplied `extern "C" fn(*mut c_void)`.
    let f: unsafe extern "C" fn(*mut c_void) = unsafe { core::mem::transmute(func) };
    // SAFETY: calling user callback outside of `STATE` lock.
    unsafe { f(ctx as *mut c_void) };
}

/// Invokes a [`WorkItem`] (block or function pointer) and releases the block
/// afterward if `item.is_block` is `true`.
pub fn invoke_work(item: WorkItem) {
    if item.is_block {
        let block = item.context as *const c_void;
        if !block.is_null() {
            // SAFETY: `block` was copied via `_Block_copy` when enqueued.
            unsafe {
                sys::invoke_block(block);
                sys::block_release(block);
            }
        }
    } else {
        invoke_fn(item.func, item.context);
    }
}

/// Invokes a list of `(func, ctx)` destructors/finalizers without holding any lock.
pub fn invoke_dtors(dtors: Vec<(usize, usize)>) {
    for (func, ctx) in dtors {
        invoke_fn(func, ctx);
    }
}

/// Converts a `NotifyItem` from `Group::leave` / `Group::add_notify` into a `WorkItem`.
pub fn notify_to_work(n: NotifyItem) -> WorkItem {
    WorkItem { func: n.work_fn as usize, context: n.ctx as usize, is_block: n.is_block, barrier: false, group_id: 0 }
}

/// Enqueues `item` onto `queue_id` under lock.
pub fn enqueue(queue_id: u64, item: WorkItem) {
    let mut state = STATE.lock();
    state.ensure_init();
    if let Some(q) = state.queue_mut(queue_id) {
        q.push_work(item);
    }
}

/// Enqueues a delayed work item scheduled for `deadline`.
pub fn enqueue_delayed(deadline: u64, queue_id: u64, item: WorkItem) {
    let mut state = STATE.lock();
    state.ensure_init();
    let seq = state.delayed_seq;
    state.delayed_seq = state.delayed_seq.saturating_add(1);
    state.delayed.push(DelayedItem { deadline, seq, queue_id, item });
}

/// Calls `group.leave()` after a `dispatch_group_async` item finishes and
/// submits any newly triggered notify callbacks. Traps on underflow.
fn finish_group_if_any(group_id: u64) {
    if group_id == 0 {
        return;
    }
    let notifies = {
        let mut state = STATE.lock();
        let Some(group) = state.group_mut(group_id) else {
            return;
        };
        match group.leave() {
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

/// Moves any due delayed items onto their target queues and polls timer sources.
/// Returns `true` if any work or event became ready.
fn poll_timers_and_sources() -> bool {
    let mut state = STATE.lock();
    state.ensure_init();

    let tb = state.timebase();
    let now_t = sys::now_ticks();
    let now_mono_ns = tb.ticks_to_ns(now_t);
    let now_wall_raw = sys::now_wall_ns();
    let now_wall_ns = if now_wall_raw <= 0 { 0u64 } else { now_wall_raw as u64 };

    // Promote due delayed items.
    let mut due = Vec::new();
    let mut remaining = Vec::with_capacity(state.delayed.len());
    for d in state.delayed.drain(..) {
        if d.deadline == DISPATCH_TIME_FOREVER {
            remaining.push(d);
            continue;
        }
        let is_due = d.deadline == DISPATCH_TIME_NOW || remaining_ns(d.deadline, now_t, now_wall_ns, tb) == Some(0);
        if is_due {
            due.push(d);
        } else {
            remaining.push(d);
        }
    }
    state.delayed = remaining;

    let mut progressed = !due.is_empty();
    due.sort_by_key(|d| (d.deadline, d.seq));
    for d in due {
        if let Some(q) = state.queue_mut(d.queue_id) {
            q.push_work(d.item);
        }
    }

    // Poll active (non-suspended, non-cancelled) timer sources.
    for &ptr in &state.sources {
        // SAFETY: `state.sources` only contains live `SourceObj` pointers.
        let src = unsafe { &mut *(ptr as *mut SourceObj) };
        if !src.meta.is_suspended() && src.source.poll_timer(now_mono_ns, now_wall_ns) {
            progressed = true;
        }
    }

    progressed
}

/// Pops one runnable source event whose target queue matches `main_only`.
fn pop_ready_source_event(main_only: bool) -> Option<(u64, u64, WorkItem)> {
    let mut state = STATE.lock();
    state.ensure_init();
    for &ptr in &state.sources {
        // SAFETY: `state.sources` only contains live `SourceObj` pointers.
        let src = unsafe { &mut *(ptr as *mut SourceObj) };
        if src.meta.is_suspended() {
            continue;
        }
        let target = src.source.target_queue;
        let is_main = target == MAIN_QUEUE_ID;
        if is_main != main_only {
            continue;
        }
        if state.is_queue_suspended(target) {
            continue;
        }
        if let Some((handler, _data)) = src.source.take_event() {
            return Some((src.header.id, target, handler));
        }
    }
    None
}

/// Marks a source event finished and returns any deferred cancel handler.
fn finish_source_event(source_id: u64, queue_id: u64) {
    let cancel = {
        let mut state = STATE.lock();
        let Some(src) = state.source_mut(source_id) else {
            return;
        };
        let cancel = src.source.finish_event();
        if cancel.is_some() && src.meta.is_suspended() {
            // Re-defer if suspended while running.
            src.source.cancel_delivered = false;
            src.source.cancel_handler = cancel;
            None
        } else {
            cancel
        }
    };
    if let Some(handler) = cancel {
        enqueue(queue_id, handler);
    }
}

/// Pops one runnable work item from any non-main queue (global or custom).
fn pop_next_non_main_item() -> Option<(u64, WorkItem)> {
    let mut state = STATE.lock();
    state.ensure_init();

    // Global queues first (in QoS priority order: 2..=7).
    for id in GLOBAL_USER_INTERACTIVE_ID..=GLOBAL_DEFAULT_OVERCOMMIT_ID {
        if let Some(q) = state.queue_mut(id)
            && let Some(item) = q.pop_next_runnable()
        {
            return Some((id, item));
        }
    }

    // Custom non-suspended queues.
    let queue_ptrs = state.custom_queues.clone();
    for ptr in queue_ptrs {
        // SAFETY: `ptr` came from `state.custom_queues` while `state` is locked.
        let obj = unsafe { &mut *(ptr as *mut QueueObj) };
        if obj.meta.is_suspended() {
            continue;
        }
        if let Some(item) = obj.queue.pop_next_runnable() {
            return Some((obj.header.id, item));
        }
    }

    None
}

/// Marks a work item finished on `queue_id`.
fn finish_queue_item(queue_id: u64, was_barrier: bool) {
    let mut state = STATE.lock();
    if let Some(q) = state.queue_mut(queue_id) {
        q.finish_work(was_barrier);
    }
}

/// Pushes `queue_id` onto the current-thread queue stack.
pub fn push_current_queue(queue_id: u64) {
    let mut state = STATE.lock();
    state.current_queue_stack.push(queue_id);
}

/// Pops the current-thread queue stack.
pub fn pop_current_queue() {
    let mut state = STATE.lock();
    state.current_queue_stack.pop();
}

/// Runs a work item with `queue_id` on the current-thread queue stack.
fn run_on_queue(queue_id: u64, item: WorkItem) {
    push_current_queue(queue_id);
    invoke_work(item);
    pop_current_queue();
    finish_queue_item(queue_id, item.barrier);
    finish_group_if_any(item.group_id);
}

/// Runs a source event handler with `queue_id` on the current-thread queue stack.
/// Note: source event handlers are retained inside the `Source` until replaced,
/// so we do NOT `_Block_release` the block after invoking it.
fn run_source_event(source_id: u64, queue_id: u64, handler: WorkItem) {
    push_current_queue(queue_id);
    if handler.is_block {
        let block = handler.context as *const c_void;
        if !block.is_null() {
            // SAFETY: `handler.context` is a block retained by the source.
            unsafe { sys::invoke_block(block) };
        }
    } else {
        invoke_fn(handler.func, handler.context);
    }
    pop_current_queue();
    finish_source_event(source_id, queue_id);
}

/// Pumps all due timers/sources and runnable non-main queue items until idle.
pub fn pump_non_main() {
    loop {
        let mut did_work = false;
        let _ = poll_timers_and_sources();

        while let Some((src_id, target_q, handler)) = pop_ready_source_event(false) {
            did_work = true;
            run_source_event(src_id, target_q, handler);
        }

        while let Some((queue_id, item)) = pop_next_non_main_item() {
            did_work = true;
            run_on_queue(queue_id, item);
            // Re-check ready non-main source events and timers after each item.
            let _ = poll_timers_and_sources();
            while let Some((src_id, target_q, handler)) = pop_ready_source_event(false) {
                run_source_event(src_id, target_q, handler);
            }
        }

        if !did_work {
            break;
        }
    }
}

/// Drains all currently queued items on `_dispatch_main_q` (and any ready
/// main-queue source events).
pub fn drain_main_queue() {
    let _ = poll_timers_and_sources();

    // Snapshot currently queued main-queue items so items enqueued during
    // drain are left for the next turn (matching runloop fairness).
    let mut snapshot = VecDeque::new();
    {
        let mut state = STATE.lock();
        state.ensure_init();
        if let Some(q) = state.queue_mut(MAIN_QUEUE_ID) {
            while let Some(item) = q.pop_next_runnable() {
                snapshot.push_back(item);
                // Main queue is serial; reset active_count only after each run below.
                q.active_count = 0;
            }
        }
    }

    for item in snapshot {
        {
            let mut state = STATE.lock();
            if let Some(q) = state.queue_mut(MAIN_QUEUE_ID) {
                q.active_count = 1;
            }
        }
        run_on_queue(MAIN_QUEUE_ID, item);
    }

    while let Some((src_id, target_q, handler)) = pop_ready_source_event(true) {
        run_source_event(src_id, target_q, handler);
    }
}

/// Pops one runnable source event targeting `queue_id`.
fn pop_ready_source_event_for_queue(queue_id: u64) -> Option<(u64, WorkItem)> {
    let mut state = STATE.lock();
    state.ensure_init();
    if state.is_queue_suspended(queue_id) {
        return None;
    }
    for &ptr in &state.sources {
        // SAFETY: `state.sources` only contains live `SourceObj` pointers.
        let src = unsafe { &mut *(ptr as *mut SourceObj) };
        if src.meta.is_suspended() || src.source.target_queue != queue_id {
            continue;
        }
        if let Some((handler, _data)) = src.source.take_event() {
            return Some((src.header.id, handler));
        }
    }
    None
}

/// Drains any prior runnable items and ready source events on `queue_id`
/// before executing a `dispatch_sync` block inline.
pub fn drain_queue_for_sync(queue_id: u64) {
    let _ = poll_timers_and_sources();
    loop {
        let mut did_work = false;
        while let Some((src_id, handler)) = pop_ready_source_event_for_queue(queue_id) {
            did_work = true;
            run_source_event(src_id, queue_id, handler);
        }
        let next = {
            let mut state = STATE.lock();
            state.ensure_init();
            if state.is_queue_suspended(queue_id) {
                None
            } else {
                state.queue_mut(queue_id).and_then(|q| q.pop_next_runnable())
            }
        };
        if let Some(item) = next {
            did_work = true;
            run_on_queue(queue_id, item);
            let _ = poll_timers_and_sources();
        }
        if !did_work {
            break;
        }
    }
}

/// Ensures the wait Mach port is allocated and returns it.
fn ensure_wait_port() -> u32 {
    let mut state = STATE.lock();
    if state.wait_port == 0 {
        state.wait_port = sys::alloc_receive_port();
    }
    state.wait_port
}

/// Ensures the main queue Mach port is allocated and returns it.
pub fn ensure_main_queue_port() -> u32 {
    let mut state = STATE.lock();
    if state.main_queue_port == 0 {
        state.main_queue_port = sys::alloc_receive_port();
    }
    state.main_queue_port
}

/// Computes the nearest deadline (in remaining milliseconds) among all
/// delayed items and active timer sources, capped at `max_ms`.
pub fn next_timer_wait_ms(max_ms: u32) -> u32 {
    let mut state = STATE.lock();
    let tb = state.timebase();
    let now_t = sys::now_ticks();
    let now_mono_ns = tb.ticks_to_ns(now_t);
    let now_wall_raw = sys::now_wall_ns();
    let now_wall_ns = if now_wall_raw <= 0 { 0u64 } else { now_wall_raw as u64 };

    let mut min_ns: Option<u64> = None;
    for d in &state.delayed {
        if let Some(rem) = remaining_ns(d.deadline, now_t, now_wall_ns, tb) {
            min_ns = Some(min_ns.map_or(rem, |m| m.min(rem)));
        }
    }
    for &ptr in &state.sources {
        // SAFETY: `state.sources` only holds live `SourceObj` pointers.
        let src = unsafe { &*(ptr as *const SourceObj) };
        if src.meta.is_suspended() || src.source.cancelled {
            continue;
        }
        if let Some(timer) = src.source.timer {
            let now = if timer.walltime { now_wall_ns } else { now_mono_ns };
            let rem = timer.next_fire_ns.saturating_sub(now);
            min_ns = Some(min_ns.map_or(rem, |m| m.min(rem)));
        }
    }

    match min_ns {
        None => max_ms,
        Some(0) => 0,
        Some(ns) => {
            let ms = ns.saturating_add(NSEC_PER_MSEC - 1) / NSEC_PER_MSEC;
            (ms.min(max_ms as u64)) as u32
        }
    }
}

/// Cooperatively waits until `check()` returns `true` or `deadline` expires.
/// Returns `0` on success or `KERN_OPERATION_TIMED_OUT` (49) on timeout.
pub fn wait_until(deadline: u64, mut check: impl FnMut() -> bool) -> isize {
    pump_non_main();
    if check() {
        return 0;
    }
    if deadline == DISPATCH_TIME_NOW {
        return KERN_OPERATION_TIMED_OUT;
    }

    let port = ensure_wait_port();
    loop {
        let sleep_ms = if deadline == DISPATCH_TIME_FOREVER {
            next_timer_wait_ms(10)
        } else {
            let (tb, now_t, now_wall_ns) = {
                let mut state = STATE.lock();
                let tb = state.timebase();
                let now_t = sys::now_ticks();
                let w = sys::now_wall_ns();
                (tb, now_t, if w <= 0 { 0u64 } else { w as u64 })
            };
            let rem_ns = remaining_ns(deadline, now_t, now_wall_ns, tb).unwrap_or(0);
            if rem_ns == 0 {
                return KERN_OPERATION_TIMED_OUT;
            }
            let rem_ms = (rem_ns.saturating_add(NSEC_PER_MSEC - 1) / NSEC_PER_MSEC).min(10) as u32;
            next_timer_wait_ms(rem_ms)
        };

        if sleep_ms > 0 && port != 0 {
            let _ = sys::wait_port_timeout(port, sleep_ms);
        }

        pump_non_main();
        if check() {
            return 0;
        }
    }
}

/// Runs the main dispatch loop forever (`dispatch_main`).
pub fn run_main_forever() -> ! {
    let port = ensure_main_queue_port();
    loop {
        drain_main_queue();
        pump_non_main();

        let has_more = {
            let mut state = STATE.lock();
            state.ensure_init();
            state.main_queue.as_ref().is_some_and(|q| !q.pending.is_empty())
        };
        if has_more {
            continue;
        }

        let sleep_ms = next_timer_wait_ms(50);
        if sleep_ms > 0 && port != 0 {
            let _ = sys::wait_port_timeout(port, sleep_ms);
        }
    }
}
