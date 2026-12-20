//! libsystem_pthread: threads, mutexes, condition variables, rwlocks,
//! `pthread_once`, thread-specific keys, attributes, names, stack info,
//! QoS, signals, and scheduling (`<pthread.h>`, `<pthread/pthread_impl.h>`,
//! `specs/macos/libsystem_pthread.dylib/*.yaml`).
//!
//! Static initializers keep the signatures named in
//! `<pthread/pthread_impl.h>`. Thread-local names, IDs, and stack bounds
//! live in the thread record (starting with the main thread).

use core::ffi::c_void;
use core::sync::atomic::{AtomicU32, Ordering};

const EPERM: i32 = 1;
const ESRCH: i32 = 3;
const EDEADLK: i32 = 11;
const ENOMEM: i32 = 12;
const EBUSY: i32 = 16;
const EINVAL: i32 = 22;
const EAGAIN: i32 = 35;
const ETIMEDOUT: i32 = 60;
const ENAMETOOLONG: i32 = 63;

/// `_PTHREAD_MUTEX_SIG_init` and the errorcheck, recursive, and firstfit forms.
const SIG_NORMAL: i64 = 0x32AA_ABA7;
const SIG_ERRORCHECK: i64 = 0x32AA_ABA1;
const SIG_RECURSIVE: i64 = 0x32AA_ABA2;
const SIG_FIRSTFIT: i64 = 0x32AA_ABA3;
/// `_PTHREAD_COND_SIG_init`.
const SIG_COND: i64 = 0x3CB0_B1BB;
/// `_PTHREAD_RWLOCK_SIG_init`.
const SIG_RWLOCK: i64 = 0x2DA8_B3B4;
/// Signatures Poly gives initialized attribute objects.
const SIG_MUTEX_ATTR: i64 = 0x4D54_5841;
const SIG_THREAD_ATTR: i64 = 0x5448_5241;

const NORMAL: i32 = 0;
const ERRORCHECK: i32 = 1;
const RECURSIVE: i32 = 2;

const PTHREAD_CREATE_JOINABLE: i32 = 1;
const PTHREAD_CREATE_DETACHED: i32 = 2;
const DEFAULT_STACK_SIZE: usize = 524_288;
/// Main thread soft `RLIMIT_STACK` (8 MiB less 16 KiB;
/// `pthread_get_stacksize_np.yaml`).
const MAIN_STACK_SIZE: usize = 8_372_224;
/// Max thread name bytes (excluding NUL; `pthread_setname_np.yaml`).
const MAX_NAME_LEN: usize = 63;

unsafe extern "C" {
    fn __thread_selfid() -> u64;
    fn mach_thread_self() -> u32;
    fn __psynch_cvwait(
        cv: *mut u32,
        cvlsgen: u32,
        cvugen: u32,
        mutex: *mut c_void,
        mugen: u32,
        flags: i32,
        sec: i64,
        nsec: u32,
    ) -> i32;
    fn __psynch_cvsignal(
        cv: *mut u32,
        cvlsgen: u32,
        cvugen: u32,
        thread_port: i32,
        mutex: *mut c_void,
        mugen: u32,
        tid: u64,
        flags: i32,
    ) -> i32;
    fn __psynch_cvbroad(
        cv: *mut u32,
        cvlsgen: u32,
        cvudgen: u32,
        flags: i32,
        mutex: *mut c_void,
        mugen: u32,
        tid: u64,
    ) -> i32;
}

/// `pthread_mutex_t` (64 bytes): the signature, then Poly's state.
#[repr(C)]
struct Mutex {
    sig: i64,
    lock: AtomicU32,
    count: u32,
    owner: usize,
    _rest: [u8; 40],
}

/// `pthread_cond_t` (48 bytes on x86-64 Darwin).
#[repr(C)]
struct Cond {
    sig: i64,
    seq: AtomicU32,
    _rest: [u8; 36],
}

/// `pthread_rwlock_t` (200 bytes on x86-64 Darwin).
#[repr(C)]
struct RwLock {
    sig: i64,
    /// `0` = unlocked, `>0` = reader count, `u32::MAX` = write-locked.
    state: AtomicU32,
    _pad: u32,
    writer: usize,
    _rest: [u8; 176],
}

/// `pthread_attr_t` (64 bytes on x86-64 Darwin).
#[repr(C)]
struct ThreadAttr {
    sig: i64,
    stack_size: usize,
    detach_state: i32,
    sched_policy: i32,
    scope: i32,
    _rest: [u8; 36],
}

/// `pthread_mutexattr_t` (16 bytes on x86-64 Darwin).
#[repr(C)]
struct MutexAttr {
    sig: i64,
    kind: i32,
    flags: i32,
}

/// Thread record (`pthread_t` points to it).
#[repr(C, align(16))]
struct Thread {
    alive: AtomicU32,
    name_len: u32,
    tid: u64,
    stack_addr: usize,
    stack_size: usize,
    name: [u8; MAX_NAME_LEN + 1],
    _rest: [u8; 160],
}

static MAIN: crate::Global<Thread> = crate::Global::new(Thread {
    alive: AtomicU32::new(1),
    name_len: 0,
    tid: 0,
    stack_addr: 0,
    stack_size: MAIN_STACK_SIZE,
    name: [0; MAX_NAME_LEN + 1],
    _rest: [0; 160],
});

fn main_thread() -> *mut Thread {
    // SAFETY: single static record for the main thread.
    unsafe { MAIN.get() as *mut Thread }
}

fn me() -> usize {
    main_thread() as usize
}

/// Record the main thread's stack top (page-aligned up from a local frame)
/// on first query so `pthread_get_stackaddr_np` stays constant per run.
fn ensure_main_stack() -> usize {
    let t = main_thread();
    // SAFETY: single-threaded init of the main thread's stack top.
    unsafe {
        if (*t).stack_addr == 0 {
            let local = 0u64;
            let sp = &raw const local as usize;
            (*t).stack_addr = sp.next_multiple_of(4096);
        }
        (*t).stack_addr
    }
}

#[unsafe(no_mangle)]
extern "C" fn pthread_self() -> *const c_void {
    me() as *const c_void
}

#[unsafe(no_mangle)]
extern "C" fn pthread_main_np() -> i32 {
    1
}

#[unsafe(no_mangle)]
extern "C" fn pthread_equal(a: usize, b: usize) -> i32 {
    i32::from(a == b)
}

#[unsafe(no_mangle)]
extern "C" fn pthread_mach_thread_np(_t: usize) -> u32 {
    // SAFETY: Mach trap without arguments.
    unsafe { mach_thread_self() }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_threadid_np(thread: *const Thread, id: *mut u64) -> i32 {
    if id.is_null() {
        return EINVAL;
    }
    let t = if thread.is_null() { main_thread() as *const Thread } else { thread };
    // SAFETY: caller provides a valid or null `pthread_t` and non-null `id`.
    unsafe {
        if (*t).alive.load(Ordering::Acquire) == 0 {
            return ESRCH;
        }
        let mut tid = (*t).tid;
        if tid == 0 {
            tid = __thread_selfid();
            if tid == 0 {
                tid = 1;
            }
            if core::ptr::eq(t, main_thread()) {
                (*main_thread()).tid = tid;
            }
        }
        *id = tid;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_get_stackaddr_np(thread: *const Thread) -> *mut c_void {
    let t = if thread.is_null() { main_thread() as *const Thread } else { thread };
    // SAFETY: caller provides a valid or null `pthread_t`.
    let addr = unsafe { if core::ptr::eq(t, main_thread()) { ensure_main_stack() } else { (*t).stack_addr } };
    addr as *mut c_void
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_get_stacksize_np(thread: *const Thread) -> usize {
    let t = if thread.is_null() { main_thread() as *const Thread } else { thread };
    // SAFETY: caller provides a valid or null `pthread_t`.
    unsafe { (*t).stack_size }
}

/// `pthread_setname_np(name)`: names the calling thread. Per
/// `pthread_setname_np.yaml`, >= 64 bytes returns `-1` and sets
/// `errno = ENAMETOOLONG` (63).
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_setname_np(name: *const u8) -> i32 {
    if name.is_null() {
        crate::set_errno(EINVAL);
        return -1;
    }
    // SAFETY: caller passes a NUL-terminated string.
    let len = unsafe { poly_libsystem::cstr::strlen(name) };
    if len > MAX_NAME_LEN {
        crate::set_errno(ENAMETOOLONG);
        return -1;
    }
    let t = main_thread();
    // SAFETY: main thread record in v0.
    unsafe {
        core::ptr::copy_nonoverlapping(name, (*t).name.as_mut_ptr(), len);
        (*t).name[len] = 0;
        (*t).name_len = len as u32;
    }
    0
}

/// `pthread_getname_np(thread, buf, len)`: copies up to `len - 1` bytes + NUL.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_getname_np(thread: *const Thread, buf: *mut u8, len: usize) -> i32 {
    if thread.is_null() {
        return EINVAL;
    }
    // SAFETY: caller provides a valid `pthread_t` and writable `buf` of `len` bytes.
    unsafe {
        if (*thread).alive.load(Ordering::Acquire) == 0 {
            return ESRCH;
        }
        if len == 0 || buf.is_null() {
            return 0;
        }
        let n = ((*thread).name_len as usize).min(len - 1);
        core::ptr::copy_nonoverlapping((*thread).name.as_ptr(), buf, n);
        *buf.add(n) = 0;
    }
    0
}

// ------------------------------------------------------------ thread attrs

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_attr_init(attr: *mut ThreadAttr) -> i32 {
    if attr.is_null() {
        return EINVAL;
    }
    // SAFETY: `pthread_attr_t` is 64 bytes.
    unsafe {
        attr.write(ThreadAttr {
            sig: SIG_THREAD_ATTR,
            stack_size: DEFAULT_STACK_SIZE,
            detach_state: PTHREAD_CREATE_JOINABLE,
            sched_policy: 1, // SCHED_OTHER
            scope: 2,        // PTHREAD_SCOPE_SYSTEM
            _rest: [0; 36],
        });
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_attr_destroy(attr: *mut ThreadAttr) -> i32 {
    if attr.is_null() {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe {
        if (*attr).sig != SIG_THREAD_ATTR {
            return EINVAL;
        }
        (*attr).sig = 0;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_attr_getstacksize(attr: *const ThreadAttr, size: *mut usize) -> i32 {
    if attr.is_null() || size.is_null() {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe {
        if (*attr).sig != SIG_THREAD_ATTR {
            return EINVAL;
        }
        *size = (*attr).stack_size;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_attr_setstacksize(attr: *mut ThreadAttr, size: usize) -> i32 {
    if attr.is_null() || size < 16_384 || !size.is_multiple_of(4096) {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe {
        if (*attr).sig != SIG_THREAD_ATTR {
            return EINVAL;
        }
        (*attr).stack_size = size;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_attr_setdetachstate(attr: *mut ThreadAttr, state: i32) -> i32 {
    if attr.is_null() || (state != PTHREAD_CREATE_JOINABLE && state != PTHREAD_CREATE_DETACHED) {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe {
        if (*attr).sig != SIG_THREAD_ATTR {
            return EINVAL;
        }
        (*attr).detach_state = state;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_attr_setschedpolicy(attr: *mut ThreadAttr, policy: i32) -> i32 {
    if attr.is_null() || !(1..=4).contains(&policy) {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe {
        if (*attr).sig != SIG_THREAD_ATTR {
            return EINVAL;
        }
        (*attr).sched_policy = policy;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_attr_setscope(attr: *mut ThreadAttr, scope: i32) -> i32 {
    if attr.is_null() || (scope != 1 && scope != 2) {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe {
        if (*attr).sig != SIG_THREAD_ATTR {
            return EINVAL;
        }
        (*attr).scope = scope;
    }
    0
}

// ------------------------------------------------------ thread lifecycle

/// `pthread_create`: thread spawning requires `bsdthread_register` +
/// custom stack setup; until that lands in libsystem_pthread, return
/// `EAGAIN` rather than claiming a thread started when it did not.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_create(
    thread: *mut *mut Thread,
    _attr: *const ThreadAttr,
    _start: usize,
    _arg: usize,
) -> i32 {
    if !thread.is_null() {
        // SAFETY: caller provides output pointer.
        unsafe { *thread = core::ptr::null_mut() };
    }
    EAGAIN
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_join(thread: *mut Thread, _value_ptr: *mut *mut c_void) -> i32 {
    if thread.is_null() {
        return ESRCH;
    }
    if core::ptr::eq(thread, main_thread()) {
        return EDEADLK;
    }
    ESRCH
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_detach(thread: *mut Thread) -> i32 {
    if thread.is_null() {
        return ESRCH;
    }
    if core::ptr::eq(thread, main_thread()) {
        return EINVAL;
    }
    ESRCH
}

#[unsafe(no_mangle)]
extern "C" fn pthread_exit(_value: *mut c_void) -> ! {
    let _ = crate::raw3(1, 0, 0, 0);
    loop {
        core::hint::spin_loop();
    }
}

#[unsafe(no_mangle)]
extern "C" fn sched_yield() -> i32 {
    // Mach trap 59 (`swtch_pri`), best effort.
    let _ = unsafe {
        let mut r: u64;
        core::arch::asm!(
            "syscall",
            inlateout("rax") poly_libsystem::sys::mach(59) => r,
            in("rdi") 0u64,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        );
        r
    };
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_kill(thread: *const Thread, sig: i32) -> i32 {
    if thread.is_null() {
        return ESRCH;
    }
    // SAFETY: `__pthread_kill` is BSD 328: `(thread_port, sig)`.
    let port = unsafe { mach_thread_self() };
    match crate::raw3(328, u64::from(port), sig as u64, 0) {
        Ok(_) => 0,
        Err(e) => e as i32,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_sigmask(how: i32, set: *const u32, oset: *mut u32) -> i32 {
    // BSD 329 (`__pthread_sigmask`).
    match crate::raw3(329, how as u64, set as u64, oset as u64) {
        Ok(_) => 0,
        Err(e) => e as i32,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_getschedparam(thread: *const Thread, policy: *mut i32, param: *mut i32) -> i32 {
    if thread.is_null() {
        return ESRCH;
    }
    // SAFETY: caller provides output pointers.
    unsafe {
        if (*thread).alive.load(Ordering::Acquire) == 0 {
            return ESRCH;
        }
        if !policy.is_null() {
            *policy = 1; // SCHED_OTHER
        }
        if !param.is_null() {
            *param = 31; // default priority
        }
    }
    0
}

#[unsafe(no_mangle)]
extern "C" fn pthread_set_qos_class_self_np(_qos_class: u32, _relative_priority: i32) -> i32 {
    0
}

#[unsafe(no_mangle)]
extern "C" fn pthread_override_qos_class_start_np(
    _thread: *const c_void,
    _qos_class: u32,
    _relative_priority: i32,
) -> *mut c_void {
    core::ptr::null_mut()
}

#[unsafe(no_mangle)]
extern "C" fn pthread_override_qos_class_end_np(_override: *mut c_void) -> i32 {
    0
}

/// `pthread_stack_frame_decode_np`: on x86-64 without PAC, returns the
/// frame pointer unchanged and writes `*return_address` from `[frame + 8]`.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_stack_frame_decode_np(frame_addr: usize, return_addr: *mut usize) -> usize {
    if frame_addr != 0 && !return_addr.is_null() {
        // SAFETY: caller's stack frame layout on x86-64 (`rbp` -> `[rbp+8]`).
        unsafe { *return_addr = *((frame_addr + 8) as *const usize) };
    }
    frame_addr
}

// ----------------------------------------------------------------- mutexes

/// The kind a mutex's signature names; `None` for one not initialized or
/// destroyed (`EINVAL`).
fn kind(sig: i64) -> Option<i32> {
    match sig {
        SIG_NORMAL | SIG_FIRSTFIT => Some(NORMAL),
        SIG_ERRORCHECK => Some(ERRORCHECK),
        SIG_RECURSIVE => Some(RECURSIVE),
        _ => None,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutexattr_init(a: *mut MutexAttr) -> i32 {
    if a.is_null() {
        return EINVAL;
    }
    // SAFETY: `pthread_mutexattr_t` is 16 bytes.
    unsafe { a.write(MutexAttr { sig: SIG_MUTEX_ATTR, kind: NORMAL, flags: 0 }) };
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutexattr_destroy(a: *mut MutexAttr) -> i32 {
    if a.is_null() {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe { (*a).sig = 0 };
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutexattr_settype(a: *mut MutexAttr, t: i32) -> i32 {
    if a.is_null() || !(NORMAL..=RECURSIVE).contains(&t) {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe {
        if (*a).sig != SIG_MUTEX_ATTR {
            return EINVAL;
        }
        (*a).kind = t;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutexattr_gettype(a: *const MutexAttr, t: *mut i32) -> i32 {
    if a.is_null() || t.is_null() {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe {
        if (*a).sig != SIG_MUTEX_ATTR {
            return EINVAL;
        }
        *t = (*a).kind;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutexattr_setprotocol(a: *mut MutexAttr, protocol: i32) -> i32 {
    if a.is_null() || !(0..=2).contains(&protocol) {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe {
        if (*a).sig != SIG_MUTEX_ATTR {
            return EINVAL;
        }
        (*a).flags = ((*a).flags & !0xff) | protocol;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutexattr_setpolicy_np(a: *mut MutexAttr, policy: i32) -> i32 {
    if a.is_null() || !(1..=3).contains(&policy) {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe {
        if (*a).sig != SIG_MUTEX_ATTR {
            return EINVAL;
        }
        (*a).flags = ((*a).flags & !0xff00) | (policy << 8);
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutex_init(m: *mut Mutex, a: *const MutexAttr) -> i32 {
    if m.is_null() {
        return EINVAL;
    }
    // SAFETY: the caller passes a mutex and an attribute or null.
    unsafe {
        let t = if a.is_null() { NORMAL } else { (*a).kind };
        m.write(Mutex {
            sig: [SIG_NORMAL, SIG_ERRORCHECK, SIG_RECURSIVE][t.clamp(0, 2) as usize],
            lock: AtomicU32::new(0),
            count: 0,
            owner: 0,
            _rest: [0; 40],
        });
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutex_destroy(m: *mut Mutex) -> i32 {
    if m.is_null() {
        return EINVAL;
    }
    // SAFETY: as above.
    let m = unsafe { &mut *m };
    if kind(m.sig).is_none() {
        return EINVAL;
    }
    if m.lock.load(Ordering::Relaxed) != 0 {
        return EBUSY;
    }
    m.sig = 0;
    0
}

unsafe fn acquire(m: *mut Mutex, wait: bool) -> i32 {
    // SAFETY: the caller's mutex.
    let m = unsafe { &mut *m };
    let Some(k) = kind(m.sig) else { return EINVAL };
    if m.lock.load(Ordering::Relaxed) != 0 && m.owner == me() {
        match k {
            RECURSIVE => {
                m.count += 1;
                return 0;
            }
            ERRORCHECK if wait => return EDEADLK,
            _ => {}
        }
    }
    loop {
        if m.lock.compare_exchange_weak(0, 1, Ordering::Acquire, Ordering::Relaxed).is_ok() {
            m.owner = me();
            m.count = 1;
            return 0;
        }
        if !wait {
            return EBUSY;
        }
        core::hint::spin_loop();
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutex_lock(m: *mut Mutex) -> i32 {
    // SAFETY: the caller's mutex.
    unsafe { acquire(m, true) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutex_trylock(m: *mut Mutex) -> i32 {
    // SAFETY: the caller's mutex.
    unsafe { acquire(m, false) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutex_unlock(m: *mut Mutex) -> i32 {
    // SAFETY: the caller's mutex.
    let m = unsafe { &mut *m };
    let Some(k) = kind(m.sig) else { return EINVAL };
    if k != NORMAL && (m.lock.load(Ordering::Relaxed) == 0 || m.owner != me()) {
        return EPERM;
    }
    if k == RECURSIVE && m.count > 1 {
        m.count -= 1;
        return 0;
    }
    m.owner = 0;
    m.count = 0;
    m.lock.store(0, Ordering::Release);
    0
}

// ------------------------------------------------------ condition variables

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_cond_init(c: *mut Cond, _attr: *const c_void) -> i32 {
    if c.is_null() {
        return EINVAL;
    }
    // SAFETY: `pthread_cond_t` is 48 bytes.
    unsafe { c.write(Cond { sig: SIG_COND, seq: AtomicU32::new(0), _rest: [0; 36] }) };
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_cond_destroy(c: *mut Cond) -> i32 {
    if c.is_null() {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe {
        if (*c).sig != SIG_COND {
            return EINVAL;
        }
        (*c).sig = 0;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_cond_signal(c: *mut Cond) -> i32 {
    if c.is_null() {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe {
        if (*c).sig != SIG_COND {
            return EINVAL;
        }
        let seq = (*c).seq.fetch_add(1, Ordering::Release) + 1;
        let _ = __psynch_cvsignal((*c).seq.as_ptr(), seq, 0, 0, core::ptr::null_mut(), 0, 0, 0);
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_cond_broadcast(c: *mut Cond) -> i32 {
    if c.is_null() {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe {
        if (*c).sig != SIG_COND {
            return EINVAL;
        }
        let seq = (*c).seq.fetch_add(1, Ordering::Release) + 1;
        let _ = __psynch_cvbroad((*c).seq.as_ptr(), seq, 0, 0, core::ptr::null_mut(), 0, 0);
    }
    0
}

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_cond_wait(c: *mut Cond, m: *mut Mutex) -> i32 {
    if c.is_null() || m.is_null() {
        return EINVAL;
    }
    // SAFETY: caller provides initialized cond and held mutex.
    unsafe {
        if (*c).sig != SIG_COND || kind((*m).sig).is_none() {
            return EINVAL;
        }
        let seq = (*c).seq.load(Ordering::Acquire);
        pthread_mutex_unlock(m);
        let r = __psynch_cvwait((*c).seq.as_ptr(), seq, 0, m.cast(), 0, 0, 0, 0);
        pthread_mutex_lock(m);
        if r < 0 { -r } else { 0 }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_cond_timedwait_relative_np(c: *mut Cond, m: *mut Mutex, rel: *const Timespec) -> i32 {
    if c.is_null() || m.is_null() || rel.is_null() {
        return EINVAL;
    }
    // SAFETY: caller provides initialized cond, held mutex, and timespec.
    unsafe {
        if (*c).sig != SIG_COND || kind((*m).sig).is_none() {
            return EINVAL;
        }
        let ts = &*rel;
        if ts.tv_nsec < 0 || ts.tv_nsec >= 1_000_000_000 {
            return EINVAL;
        }
        if ts.tv_sec < 0 || (ts.tv_sec == 0 && ts.tv_nsec == 0) {
            return ETIMEDOUT;
        }
        let seq = (*c).seq.load(Ordering::Acquire);
        pthread_mutex_unlock(m);
        let r = __psynch_cvwait((*c).seq.as_ptr(), seq, 0, m.cast(), 0, 0, ts.tv_sec, ts.tv_nsec as u32);
        pthread_mutex_lock(m);
        if r < 0 { ETIMEDOUT } else { 0 }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_cond_timedwait(c: *mut Cond, m: *mut Mutex, abstime: *const Timespec) -> i32 {
    if abstime.is_null() {
        return EINVAL;
    }
    // SAFETY: caller provides `abstime`.
    let ts = unsafe { &*abstime };
    if ts.tv_nsec < 0 || ts.tv_nsec >= 1_000_000_000 {
        return EINVAL;
    }
    // Query current realtime clock via BSD `gettimeofday` (116).
    let mut tv = [0i64; 2];
    if crate::raw3(116, (&raw mut tv) as u64, 0, 0).is_ok() {
        let now_sec = tv[0];
        let now_nsec = tv[1] * 1000;
        let mut dsec = ts.tv_sec - now_sec;
        let mut dnsec = ts.tv_nsec - now_nsec;
        if dnsec < 0 {
            dsec -= 1;
            dnsec += 1_000_000_000;
        }
        if dsec < 0 || (dsec == 0 && dnsec <= 0) {
            return ETIMEDOUT;
        }
        let rel = Timespec { tv_sec: dsec, tv_nsec: dnsec };
        // SAFETY: as above.
        return unsafe { pthread_cond_timedwait_relative_np(c, m, &rel) };
    }
    ETIMEDOUT
}

// ----------------------------------------------------------------- rwlocks

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlock_init(rw: *mut RwLock, _attr: *const c_void) -> i32 {
    if rw.is_null() {
        return EINVAL;
    }
    // SAFETY: `pthread_rwlock_t` is 200 bytes.
    unsafe {
        rw.write(RwLock { sig: SIG_RWLOCK, state: AtomicU32::new(0), _pad: 0, writer: 0, _rest: [0; 176] });
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlock_destroy(rw: *mut RwLock) -> i32 {
    if rw.is_null() {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe {
        if (*rw).sig != SIG_RWLOCK {
            return EINVAL;
        }
        if (*rw).state.load(Ordering::Relaxed) != 0 {
            return EBUSY;
        }
        (*rw).sig = 0;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlock_rdlock(rw: *mut RwLock) -> i32 {
    if rw.is_null() {
        return EINVAL;
    }
    // SAFETY: as above.
    let rw = unsafe { &*rw };
    if rw.sig != SIG_RWLOCK {
        return EINVAL;
    }
    loop {
        let s = rw.state.load(Ordering::Relaxed);
        if s == u32::MAX {
            if rw.writer == me() {
                return EDEADLK;
            }
            core::hint::spin_loop();
            continue;
        }
        if rw.state.compare_exchange_weak(s, s + 1, Ordering::Acquire, Ordering::Relaxed).is_ok() {
            return 0;
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlock_wrlock(rw: *mut RwLock) -> i32 {
    if rw.is_null() {
        return EINVAL;
    }
    // SAFETY: as above.
    let rw = unsafe { &mut *rw };
    if rw.sig != SIG_RWLOCK {
        return EINVAL;
    }
    loop {
        if rw.state.compare_exchange_weak(0, u32::MAX, Ordering::Acquire, Ordering::Relaxed).is_ok() {
            rw.writer = me();
            return 0;
        }
        if rw.state.load(Ordering::Relaxed) == u32::MAX && rw.writer == me() {
            return EDEADLK;
        }
        core::hint::spin_loop();
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlock_unlock(rw: *mut RwLock) -> i32 {
    if rw.is_null() {
        return EINVAL;
    }
    // SAFETY: as above.
    let rw = unsafe { &mut *rw };
    if rw.sig != SIG_RWLOCK {
        return EINVAL;
    }
    let s = rw.state.load(Ordering::Relaxed);
    if s == 0 {
        return EPERM;
    }
    if s == u32::MAX {
        rw.writer = 0;
        rw.state.store(0, Ordering::Release);
    } else {
        rw.state.fetch_sub(1, Ordering::Release);
    }
    0
}

// ------------------------------------------------------------------- once

/// `pthread_once_t`: the signature, then the state (0 not run, 1
/// running, 2 done).
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_once(o: *mut i64, f: extern "C" fn()) -> i32 {
    // SAFETY: `pthread_once_t` has 8 bytes after its signature.
    let state = unsafe { AtomicU32::from_ptr(o.add(1) as *mut u32) };
    loop {
        match state.compare_exchange(0, 1, Ordering::Acquire, Ordering::Acquire) {
            Ok(_) => {
                f();
                state.store(2, Ordering::Release);
                return 0;
            }
            Err(2) => return 0,
            Err(_) => core::hint::spin_loop(),
        }
    }
}

// -------------------------------------------------------------------- TSD

/// `PTHREAD_KEYS_MAX` (`<limits.h>`) is 512; the pthread_key_create sheet
/// saw keys 258 to 766 (509 keys).
const FIRST_KEY: usize = 258;
const KEYS: usize = 509;

struct Keys {
    used: [bool; KEYS],
    dtor: [usize; KEYS],
    value: [usize; KEYS],
}

static KEY_TABLE: crate::Global<Keys> =
    crate::Global::new(Keys { used: [false; KEYS], dtor: [0; KEYS], value: [0; KEYS] });

fn keys() -> &'static mut Keys {
    // SAFETY: single thread (v0); each call takes the table once.
    unsafe { KEY_TABLE.get() }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_key_create(key: *mut usize, dtor: usize) -> i32 {
    let t = keys();
    let Some(k) = t.used.iter().position(|&u| !u) else { return EAGAIN };
    t.used[k] = true;
    t.dtor[k] = dtor;
    t.value[k] = 0;
    // SAFETY: the C contract: `key` points to a `pthread_key_t`.
    unsafe { *key = FIRST_KEY + k };
    0
}

fn index(key: usize) -> Option<usize> {
    key.checked_sub(FIRST_KEY).filter(|&k| k < KEYS)
}

#[unsafe(no_mangle)]
extern "C" fn pthread_key_delete(key: usize) -> i32 {
    let t = keys();
    let Some(k) = index(key).filter(|&k| t.used[k]) else { return EINVAL };
    t.used[k] = false;
    t.value[k] = 0;
    0
}

#[unsafe(no_mangle)]
extern "C" fn pthread_getspecific(key: usize) -> usize {
    let t = keys();
    index(key).filter(|&k| t.used[k]).map_or(0, |k| t.value[k])
}

#[unsafe(no_mangle)]
extern "C" fn pthread_setspecific(key: usize, value: usize) -> i32 {
    let t = keys();
    let Some(k) = index(key).filter(|&k| t.used[k]) else { return EINVAL };
    t.value[k] = value;
    0
}

#[unsafe(no_mangle)]
extern "C" fn pthread_atfork(_prepare: usize, _parent: usize, _child: usize) -> i32 {
    0
}

/// Current thread QoS class (defaults to `QOS_CLASS_USER_INTERACTIVE` = 0x21).
static CURRENT_QOS: AtomicU32 = AtomicU32::new(0x21);

#[unsafe(no_mangle)]
extern "C" fn qos_class_main() -> u32 {
    0x21
}

#[unsafe(no_mangle)]
extern "C" fn qos_class_self() -> u32 {
    CURRENT_QOS.load(Ordering::Relaxed)
}

#[allow(dead_code)]
const _: i32 = ENOMEM;
