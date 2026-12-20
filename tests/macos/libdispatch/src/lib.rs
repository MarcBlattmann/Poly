//! Pure-Rust x86-64 Mach-O smoke test for Poly's `libdispatch.dylib`
//! (re-exported via `/usr/lib/libSystem.B.dylib`). Built on any host with
//! `rust-lld -flavor darwin` (`cargo xtask boot-tests libdispatch`).

#![no_std]

use core::ffi::{c_char, c_void};
use core::sync::atomic::{AtomicI32, AtomicIsize, Ordering};

const DISPATCH_TIME_NOW: u64 = 0;
const DISPATCH_TIME_FOREVER: u64 = u64::MAX;

unsafe extern "C" {
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn exit(code: i32) -> !;
    fn abort() -> !;
    fn strcmp(a: *const c_char, b: *const c_char) -> i32;

    static _dispatch_main_q: u8;
    static _dispatch_queue_attr_concurrent: u8;
    static _dispatch_source_type_data_add: u8;

    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
    fn dispatch_queue_get_label(q: *const c_void) -> *const c_char;
    fn dispatch_get_global_queue(id: isize, flags: usize) -> *mut c_void;
    fn dispatch_queue_attr_make_with_qos_class(attr: *const c_void, qos: u32, rel: i32) -> *const c_void;
    fn dispatch_queue_get_qos_class(q: *const c_void, rel: *mut i32) -> u32;
    fn dispatch_queue_set_specific(
        q: *mut c_void,
        key: *const c_void,
        ctx: *mut c_void,
        dtor: Option<extern "C" fn(*mut c_void)>,
    );
    fn dispatch_get_specific(key: *const c_void) -> *mut c_void;
    fn dispatch_once_f(pred: *mut isize, ctx: *mut c_void, f: extern "C" fn(*mut c_void));
    fn dispatch_async_f(q: *mut c_void, ctx: *mut c_void, f: extern "C" fn(*mut c_void));
    fn dispatch_sync_f(q: *mut c_void, ctx: *mut c_void, f: extern "C" fn(*mut c_void));
    fn dispatch_barrier_async_f(q: *mut c_void, ctx: *mut c_void, f: extern "C" fn(*mut c_void));
    fn dispatch_after_f(when: u64, q: *mut c_void, ctx: *mut c_void, f: extern "C" fn(*mut c_void));
    fn dispatch_apply_f(iters: usize, q: *mut c_void, ctx: *mut c_void, f: extern "C" fn(*mut c_void, usize));
    fn dispatch_group_create() -> *mut c_void;
    fn dispatch_group_enter(g: *mut c_void);
    fn dispatch_group_leave(g: *mut c_void);
    fn dispatch_group_async_f(g: *mut c_void, q: *mut c_void, ctx: *mut c_void, f: extern "C" fn(*mut c_void));
    fn dispatch_group_notify_f(g: *mut c_void, q: *mut c_void, ctx: *mut c_void, f: extern "C" fn(*mut c_void));
    fn dispatch_group_wait(g: *mut c_void, timeout: u64) -> isize;
    fn dispatch_semaphore_create(val: isize) -> *mut c_void;
    fn dispatch_semaphore_wait(s: *mut c_void, timeout: u64) -> isize;
    fn dispatch_semaphore_signal(s: *mut c_void) -> isize;
    fn dispatch_source_create(ty: *const c_void, handle: usize, mask: usize, q: *mut c_void) -> *mut c_void;
    fn dispatch_source_set_event_handler_f(src: *mut c_void, f: extern "C" fn(*mut c_void));
    fn dispatch_source_merge_data(src: *mut c_void, val: usize);
    fn dispatch_source_get_data(src: *mut c_void) -> usize;
    fn dispatch_source_cancel(src: *mut c_void);
    fn dispatch_source_testcancel(src: *mut c_void) -> isize;
    fn dispatch_set_context(obj: *mut c_void, ctx: *mut c_void);
    fn dispatch_resume(obj: *mut c_void);
    fn dispatch_release(obj: *mut c_void);
    fn dispatch_time(when: u64, delta: i64) -> u64;
    fn dispatch_main() -> !;
}

static FAILURES: AtomicI32 = AtomicI32::new(0);

fn say(s: &[u8]) {
    // SAFETY: valid slice write to stdout.
    unsafe { write(1, s.as_ptr().cast(), s.len()) };
}

fn check(name: &[u8], ok: bool) {
    if ok {
        say(b"ok ");
    } else {
        say(b"not ok ");
        FAILURES.fetch_add(1, Ordering::Relaxed);
    }
    say(name);
    say(b"\n");
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    say(b"not ok panic\n");
    // SAFETY: abort never returns.
    unsafe { abort() }
}

static ONCE_COUNT: AtomicI32 = AtomicI32::new(0);
extern "C" fn once_fn(_ctx: *mut c_void) {
    ONCE_COUNT.fetch_add(1, Ordering::SeqCst);
}

static SERIAL_LOG: [AtomicI32; 4] = [const { AtomicI32::new(0) }; 4];
static SERIAL_POS: AtomicI32 = AtomicI32::new(0);
extern "C" fn serial_step(ctx: *mut c_void) {
    let idx = SERIAL_POS.fetch_add(1, Ordering::SeqCst) as usize;
    if idx < 4 {
        SERIAL_LOG[idx].store(ctx as i32, Ordering::SeqCst);
    }
}

static SPECIFIC_KEY: u8 = 0;
static SPECIFIC_SEEN: AtomicIsize = AtomicIsize::new(0);
extern "C" fn specific_reader(_ctx: *mut c_void) {
    // SAFETY: valid static key pointer.
    let v = unsafe { dispatch_get_specific((&raw const SPECIFIC_KEY).cast()) };
    SPECIFIC_SEEN.store(v as isize, Ordering::SeqCst);
}

static APPLY_SUM: AtomicI32 = AtomicI32::new(0);
extern "C" fn apply_add(_ctx: *mut c_void, i: usize) {
    APPLY_SUM.fetch_add(i as i32, Ordering::SeqCst);
}

static GROUP_DONE: AtomicI32 = AtomicI32::new(0);
extern "C" fn group_work(_ctx: *mut c_void) {
    GROUP_DONE.fetch_add(1, Ordering::SeqCst);
}
extern "C" fn group_notify_cb(_ctx: *mut c_void) {
    GROUP_DONE.fetch_add(100, Ordering::SeqCst);
}

static SOURCE_SUM: AtomicI32 = AtomicI32::new(0);
extern "C" fn source_event(ctx: *mut c_void) {
    // SAFETY: `ctx` holds the dispatch source handle.
    let d = unsafe { dispatch_source_get_data(ctx) };
    SOURCE_SUM.fetch_add(d as i32, Ordering::SeqCst);
}

static BARRIER_OK: AtomicI32 = AtomicI32::new(0);
extern "C" fn barrier_work(ctx: *mut c_void) {
    BARRIER_OK.fetch_add(ctx as i32, Ordering::SeqCst);
}

extern "C" fn main_finish(_ctx: *mut c_void) {
    check(b"dispatch_main drains main queue", true);
    say(b"dispatch: done\n");
    let code = if FAILURES.load(Ordering::Relaxed) == 0 { 0 } else { 1 };
    // SAFETY: terminate cleanly.
    unsafe { exit(code) }
}

#[unsafe(no_mangle)]
pub extern "C" fn main(_argc: i32, _argv: *const *const c_char) -> i32 {
    // SAFETY: calling Poly's `libdispatch.dylib` through `libSystem.B.dylib`.
    unsafe {
        // 1. dispatch_once_f
        let mut pred: isize = 0;
        for _ in 0..5 {
            dispatch_once_f(&raw mut pred, core::ptr::null_mut(), once_fn);
        }
        check(b"dispatch_once_f runs once", ONCE_COUNT.load(Ordering::SeqCst) == 1 && pred != 0);

        // 2. Queues, labels, QoS, specific
        let attr = dispatch_queue_attr_make_with_qos_class(core::ptr::null(), 17, -3);
        let q = dispatch_queue_create(c"poly.test.serial".as_ptr(), attr);
        let mut rp = 0i32;
        let qos = dispatch_queue_get_qos_class(q, &raw mut rp);
        check(
            b"serial queue label and qos",
            !q.is_null()
                && strcmp(dispatch_queue_get_label(q), c"poly.test.serial".as_ptr()) == 0
                && qos == 17
                && rp == -3,
        );
        dispatch_queue_set_specific(q, (&raw const SPECIFIC_KEY).cast(), 0x1234 as *mut c_void, None);
        dispatch_sync_f(q, core::ptr::null_mut(), specific_reader);
        check(b"dispatch_get_specific inside sync", SPECIFIC_SEEN.load(Ordering::SeqCst) == 0x1234);

        // 3. Serial FIFO ordering (async + sync fence)
        dispatch_async_f(q, 1 as *mut c_void, serial_step);
        dispatch_async_f(q, 2 as *mut c_void, serial_step);
        dispatch_async_f(q, 3 as *mut c_void, serial_step);
        dispatch_sync_f(q, 4 as *mut c_void, serial_step);
        check(
            b"serial async FIFO + sync fence",
            SERIAL_LOG[0].load(Ordering::SeqCst) == 1
                && SERIAL_LOG[1].load(Ordering::SeqCst) == 2
                && SERIAL_LOG[2].load(Ordering::SeqCst) == 3
                && SERIAL_LOG[3].load(Ordering::SeqCst) == 4,
        );

        // 4. Global queue & concurrent barrier
        let gq = dispatch_get_global_queue(0, 0);
        check(b"dispatch_get_global_queue(0, 0) non-null", !gq.is_null());
        let cq = dispatch_queue_create(
            c"poly.test.concurrent".as_ptr(),
            (&raw const _dispatch_queue_attr_concurrent).cast(),
        );
        dispatch_async_f(cq, 10 as *mut c_void, barrier_work);
        dispatch_barrier_async_f(cq, 20 as *mut c_void, barrier_work);
        dispatch_sync_f(cq, 30 as *mut c_void, barrier_work);
        check(b"concurrent barrier_async_f", BARRIER_OK.load(Ordering::SeqCst) == 60);

        // 5. dispatch_apply_f
        dispatch_apply_f(10, gq, core::ptr::null_mut(), apply_add);
        check(b"dispatch_apply_f sums 0..10", APPLY_SUM.load(Ordering::SeqCst) == 45);

        // 6. Semaphores
        check(b"dispatch_semaphore_create(-1) is NULL", dispatch_semaphore_create(-1).is_null());
        let sem = dispatch_semaphore_create(1);
        let w1 = dispatch_semaphore_wait(sem, DISPATCH_TIME_NOW);
        let w2 = dispatch_semaphore_wait(sem, DISPATCH_TIME_NOW);
        let sig = dispatch_semaphore_signal(sem);
        check(b"semaphore acquire/timeout/signal", w1 == 0 && w2 == 49 && sig == 0);
        dispatch_release(sem);

        // 7. Groups
        let grp = dispatch_group_create();
        dispatch_group_enter(grp);
        dispatch_group_async_f(grp, q, core::ptr::null_mut(), group_work);
        dispatch_group_notify_f(grp, q, core::ptr::null_mut(), group_notify_cb);
        dispatch_group_leave(grp);
        let gw = dispatch_group_wait(grp, DISPATCH_TIME_FOREVER);
        dispatch_sync_f(q, core::ptr::null_mut(), serial_step);
        check(b"group wait + notify", gw == 0 && GROUP_DONE.load(Ordering::SeqCst) == 101);
        dispatch_release(grp);

        // 8. Dispatch data-add source
        let src = dispatch_source_create((&raw const _dispatch_source_type_data_add).cast(), 0, 0, q);
        dispatch_set_context(src, src);
        dispatch_source_set_event_handler_f(src, source_event);
        dispatch_source_merge_data(src, 7);
        dispatch_source_merge_data(src, 5);
        dispatch_resume(src);
        dispatch_sync_f(q, core::ptr::null_mut(), serial_step);
        dispatch_source_cancel(src);
        check(
            b"source DATA_ADD coalesces and cancels",
            SOURCE_SUM.load(Ordering::SeqCst) == 12 && dispatch_source_testcancel(src) != 0,
        );
        dispatch_release(src);
        dispatch_release(cq);
        dispatch_release(q);

        // 9. dispatch_after_f + dispatch_main on _dispatch_main_q
        let main_q = (&raw const _dispatch_main_q) as *mut c_void;
        let soon = dispatch_time(DISPATCH_TIME_NOW, 1_000_000);
        dispatch_after_f(soon, main_q, core::ptr::null_mut(), main_finish);
        dispatch_main();
    }
}
