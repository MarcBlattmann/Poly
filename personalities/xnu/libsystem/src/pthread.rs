//! libsystem_pthread: threads, mutexes, condition variables, rwlocks,
//! `pthread_once`, thread-specific keys, attributes, names, stack info,
//! QoS, signals, and scheduling (`<pthread.h>`, `<pthread/pthread_impl.h>`,
//! `specs/macos/libsystem_pthread.dylib/*.yaml`).
//!
//! Static initializers keep the signatures named in
//! `<pthread/pthread_impl.h>`. Thread-local names, IDs, and stack bounds
//! live in the thread record (starting with the main thread).

use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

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
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
    fn __ulock_wait(operation: u32, addr: *mut c_void, value: u64, timeout: u32) -> i32;
    fn __ulock_wake(operation: u32, addr: *mut c_void, wake_value: u64) -> i32;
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

const TSD_SLOTS: usize = FIRST_KEY + KEYS + 1;
const SYS_MDEP_SET_CTHREAD_SELF64: u64 = 0x0300_0003;
const SYS_POLY_THREAD_SPAWN: u64 = 0x5000_0004;
const SYS_POLY_THREAD_EXIT: u64 = 0x5000_0005;
const UL_COMPARE_AND_WAIT: u32 = 1;
const ULF_WAKE_ALL: u32 = 0x0000_0100;

/// Thread record (`pthread_t` points to it, and `GS_BASE` points to `&tsd[0]`
/// at offset 0 so inline macOS `gs:[key * 8]` TSD reads and `gs:[0]`
/// (`pthread_self`) map directly onto this struct).
#[repr(C, align(16))]
struct Thread {
    tsd: [usize; TSD_SLOTS],
    alive: AtomicU32,
    done: AtomicU32,
    detached: AtomicU32,
    name_len: u32,
    tid: AtomicU64,
    mach_port: AtomicU32,
    _pad: u32,
    stack_base: usize,
    stack_addr: usize,
    stack_size: usize,
    start_fn: usize,
    start_arg: usize,
    retval: AtomicUsize,
    name: [u8; MAX_NAME_LEN + 1],
}

static GS_READY: AtomicBool = AtomicBool::new(false);

static MAIN: crate::Global<Thread> = crate::Global::new(Thread {
    tsd: [0; TSD_SLOTS],
    alive: AtomicU32::new(1),
    done: AtomicU32::new(0),
    detached: AtomicU32::new(0),
    name_len: 0,
    tid: AtomicU64::new(0),
    mach_port: AtomicU32::new(0),
    _pad: 0,
    stack_base: 0,
    stack_addr: 0,
    stack_size: MAIN_STACK_SIZE,
    start_fn: 0,
    start_arg: 0,
    retval: AtomicUsize::new(0),
    name: [0; MAX_NAME_LEN + 1],
});

fn main_thread() -> *mut Thread {
    // SAFETY: single static record for the main thread.
    unsafe { MAIN.get() as *mut Thread }
}

#[cfg(target_arch = "x86_64")]
fn set_gs_base(base: u64) {
    let _r: u64;
    // SAFETY: Darwin x86_64 machdep syscall #3 (`thread_fast_set_cthread_self64`).
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") SYS_MDEP_SET_CTHREAD_SELF64 => _r,
            in("rdi") base,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        );
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn set_gs_base(_base: u64) {}

extern "C" fn pthread_init(
    _argc: i32,
    _argv: *const *const u8,
    _envp: *const *const u8,
    _apple: *const *const u8,
    _start: *const u8,
) {
    let main = main_thread();
    // SAFETY: one-time main-thread initialization during dyld startup.
    // Migrate any early per-image TLV block pointers (slots 16..256) from the
    // kernel's boot TSD page into `MAIN.tsd` before switching `GS_BASE`.
    unsafe {
        #[cfg(target_arch = "x86_64")]
        for slot in 16..256usize {
            let val: usize;
            let off = slot * 8;
            core::arch::asm!(
                "mov {val}, qword ptr gs:[{off}]",
                val = out(reg) val,
                off = in(reg) off,
                options(nostack, readonly, preserves_flags),
            );
            if val != 0 {
                (*main).tsd[slot] = val;
            }
        }
        (*main).tsd[0] = main as usize;
        let tid = __thread_selfid();
        (*main).tid.store(if tid == 0 { 1 } else { tid }, Ordering::Release);
    }
    let _ = ensure_main_stack();
    set_gs_base(main as u64);
    GS_READY.store(true, Ordering::Release);
}

#[used]
#[unsafe(link_section = "__DATA,__mod_init_func,mod_init_funcs")]
static PTHREAD_INIT: extern "C" fn(i32, *const *const u8, *const *const u8, *const *const u8, *const u8) = pthread_init;

fn current_thread() -> *mut Thread {
    #[cfg(target_arch = "x86_64")]
    if GS_READY.load(Ordering::Acquire) {
        let p: usize;
        // SAFETY: `GS_BASE` points to the current thread's `Thread` whose `tsd[0]` holds `self`.
        unsafe {
            core::arch::asm!("mov {}, qword ptr gs:[0]", out(reg) p, options(nostack, readonly, preserves_flags));
        }
        if p != 0 {
            return p as *mut Thread;
        }
    }
    main_thread()
}

fn me() -> usize {
    current_thread() as usize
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
    i32::from(current_thread() == main_thread())
}

#[unsafe(no_mangle)]
extern "C" fn pthread_equal(a: usize, b: usize) -> i32 {
    i32::from(a == b)
}

#[unsafe(no_mangle)]
extern "C" fn pthread_mach_thread_np(t: usize) -> u32 {
    let thr = if t == 0 { current_thread() as *const Thread } else { t as *const Thread };
    // SAFETY: `thr` is the current thread or a valid `pthread_t`.
    let cached = unsafe { (*thr).mach_port.load(Ordering::Acquire) };
    if cached != 0 {
        return cached;
    }
    // SAFETY: Mach trap without arguments; cached once so send-right refcount is not incremented on repeated calls.
    let port = unsafe { mach_thread_self() };
    if port != 0 && thr == current_thread() as *const Thread {
        // SAFETY: as above.
        unsafe { (*thr).mach_port.store(port, Ordering::Release) };
    }
    port
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_threadid_np(thread: *const Thread, id: *mut u64) -> i32 {
    if id.is_null() {
        return EINVAL;
    }
    let t = if thread.is_null() { current_thread() as *const Thread } else { thread };
    // SAFETY: caller provides a valid or null `pthread_t` and non-null `id`.
    unsafe {
        if (*t).alive.load(Ordering::Acquire) == 0 {
            return ESRCH;
        }
        let mut tid = (*t).tid.load(Ordering::Acquire);
        if tid == 0 && t == current_thread() as *const Thread {
            tid = __thread_selfid();
            if tid == 0 {
                tid = 1;
            }
            (*t).tid.store(tid, Ordering::Release);
        }
        *id = tid;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_get_stackaddr_np(thread: *const Thread) -> *mut c_void {
    let t = if thread.is_null() { current_thread() as *const Thread } else { thread };
    // SAFETY: caller provides a valid or null `pthread_t`.
    let addr = unsafe { if core::ptr::eq(t, main_thread()) { ensure_main_stack() } else { (*t).stack_addr } };
    addr as *mut c_void
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_get_stacksize_np(thread: *const Thread) -> usize {
    let t = if thread.is_null() { current_thread() as *const Thread } else { thread };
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
    let t = current_thread();
    // SAFETY: calling thread's own `Thread` record.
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

#[cfg(target_arch = "x86_64")]
fn poly_thread_spawn(rip: u64, rsp: u64, arg0: u64, gs_base: u64) -> Result<u64, i32> {
    let ret: u64;
    let cf: u8;
    // SAFETY: Poly-private XNU syscall `SYS_POLY_THREAD_SPAWN`.
    unsafe {
        core::arch::asm!(
            "syscall",
            "setc {cf}",
            inlateout("rax") SYS_POLY_THREAD_SPAWN => ret,
            in("rdi") rip,
            in("rsi") rsp,
            in("rdx") arg0,
            in("r10") gs_base,
            cf = out(reg_byte) cf,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        );
    }
    if cf != 0 { Err(ret as i32) } else { Ok(ret) }
}

#[cfg(not(target_arch = "x86_64"))]
fn poly_thread_spawn(_rip: u64, _rsp: u64, _arg0: u64, _gs_base: u64) -> Result<u64, i32> {
    Err(EAGAIN)
}

#[cfg(target_arch = "x86_64")]
fn poly_thread_exit() -> ! {
    // SAFETY: Poly-private XNU syscall `SYS_POLY_THREAD_EXIT` terminates only this thread.
    unsafe {
        core::arch::asm!(
            "syscall",
            in("rax") SYS_POLY_THREAD_EXIT,
            options(noreturn, nostack),
        );
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn poly_thread_exit() -> ! {
    let _ = crate::raw3(1, 0, 0, 0);
    loop {
        core::hint::spin_loop();
    }
}

fn run_tsd_destructors(thr: *mut Thread) {
    for _pass in 0..4 {
        let mut any = false;
        for k in 0..KEYS {
            let slot = FIRST_KEY + k;
            // SAFETY: `thr` is the current thread.
            let val = unsafe { (*thr).tsd[slot] };
            if val == 0 {
                continue;
            }
            let dtor = with_keys(|t| if t.used[k] { t.dtor[k] } else { 0 });
            if dtor != 0 {
                // SAFETY: POSIX requires clearing TSD before invoking destructor.
                unsafe { (*thr).tsd[slot] = 0 };
                // SAFETY: `dtor` is a `void (*)(void *)` registered via `pthread_key_create`.
                let f: unsafe extern "C" fn(*mut c_void) = unsafe { core::mem::transmute(dtor) };
                // SAFETY: invoke destructor with the slot's former value.
                unsafe { f(val as *mut c_void) };
                any = true;
            }
        }
        if !any {
            break;
        }
    }
}

fn finish_thread(thr: *mut Thread, ret: *mut c_void) -> ! {
    run_tsd_destructors(thr);
    // SAFETY: `thr` is the exiting thread's record.
    unsafe {
        (*thr).retval.store(ret as usize, Ordering::Release);
        (*thr).alive.store(0, Ordering::Release);
        (*thr).done.store(1, Ordering::Release);
        let _ = __ulock_wake(UL_COMPARE_AND_WAIT | ULF_WAKE_ALL, (&raw const (*thr).done).cast_mut().cast(), 0);
    }
    poly_thread_exit()
}

extern "C" fn thread_trampoline(thr: *mut Thread) -> ! {
    // SAFETY: `thr` was allocated by `pthread_create` and initialized before spawn.
    let (start_fn, start_arg) = unsafe {
        let tid = __thread_selfid();
        if tid != 0 {
            (*thr).tid.store(tid, Ordering::Release);
        }
        ((*thr).start_fn, (*thr).start_arg)
    };
    // SAFETY: `start_fn` is a `void *(*)(void *)` supplied to `pthread_create`.
    let f: unsafe extern "C" fn(*mut c_void) -> *mut c_void = unsafe { core::mem::transmute(start_fn) };
    // SAFETY: invoke thread entry point with caller's `arg`.
    let ret = unsafe { f(start_arg as *mut c_void) };
    finish_thread(thr, ret)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_create(
    thread: *mut *mut Thread,
    attr: *const ThreadAttr,
    start: usize,
    arg: usize,
) -> i32 {
    const PROT_RW: i32 = 3;
    const MAP_PRIVATE_ANON: i32 = 0x1002;
    if start == 0 {
        return EINVAL;
    }
    let (stack_size, detached) = if !attr.is_null() {
        // SAFETY: caller provides a valid `pthread_attr_t`.
        let a = unsafe { &*attr };
        if a.sig == SIG_THREAD_ATTR {
            (a.stack_size.max(65_536).next_multiple_of(4096), a.detach_state == PTHREAD_CREATE_DETACHED)
        } else {
            (DEFAULT_STACK_SIZE, false)
        }
    } else {
        (DEFAULT_STACK_SIZE, false)
    };
    let thr_bytes = core::mem::size_of::<Thread>().next_multiple_of(4096);
    // SAFETY: anonymous RW mapping for the new `Thread` record (zero-filled).
    let thr_mem = unsafe { mmap(core::ptr::null_mut(), thr_bytes, PROT_RW, MAP_PRIVATE_ANON, -1, 0) };
    if thr_mem.is_null() || thr_mem as isize == -1 {
        return EAGAIN;
    }
    // SAFETY: anonymous RW mapping for the new thread's stack.
    let stack_mem = unsafe { mmap(core::ptr::null_mut(), stack_size, PROT_RW, MAP_PRIVATE_ANON, -1, 0) };
    if stack_mem.is_null() || stack_mem as isize == -1 {
        // SAFETY: undo `thr_mem` mapping on failure.
        unsafe { munmap(thr_mem, thr_bytes) };
        return EAGAIN;
    }
    let thr = thr_mem.cast::<Thread>();
    let stack_base = stack_mem as usize;
    let stack_top = stack_base + stack_size;
    // System V x86_64 ABI requires `rsp % 16 == 8` upon entering a C function.
    let rsp = ((stack_top - 16) & !15) | 8;
    // SAFETY: freshly mapped zeroed `Thread` owned exclusively until spawn.
    unsafe {
        (*thr).tsd[0] = thr as usize;
        (*thr).alive.store(1, Ordering::Release);
        (*thr).done.store(0, Ordering::Release);
        (*thr).detached.store(u32::from(detached), Ordering::Release);
        (*thr).stack_base = stack_base;
        (*thr).stack_addr = stack_top;
        (*thr).stack_size = stack_size;
        (*thr).start_fn = start;
        (*thr).start_arg = arg;
    }
    match poly_thread_spawn(thread_trampoline as *const () as usize as u64, rsp as u64, thr as u64, thr as u64) {
        Ok(tid) => {
            // SAFETY: store assigned kernel thread id and return handle.
            unsafe {
                (*thr).tid.store(tid, Ordering::Release);
                if !thread.is_null() {
                    *thread = thr;
                }
            }
            0
        }
        Err(e) => {
            // SAFETY: unmap unused stack and thread record.
            unsafe {
                munmap(stack_mem, stack_size);
                munmap(thr_mem, thr_bytes);
            }
            if !thread.is_null() {
                // SAFETY: caller provides output pointer.
                unsafe { *thread = core::ptr::null_mut() };
            }
            if e == 0 { EAGAIN } else { e }
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_join(thread: *mut Thread, value_ptr: *mut *mut c_void) -> i32 {
    if thread.is_null() {
        return ESRCH;
    }
    if core::ptr::eq(thread, main_thread()) || core::ptr::eq(thread, current_thread()) {
        return EDEADLK;
    }
    // SAFETY: caller provides a valid joinable `pthread_t`.
    unsafe {
        if (*thread).detached.load(Ordering::Acquire) != 0 {
            return EINVAL;
        }
        while (*thread).done.load(Ordering::Acquire) == 0 {
            let _ = __ulock_wait(UL_COMPARE_AND_WAIT, (&raw const (*thread).done).cast_mut().cast(), 0, 0);
        }
        if !value_ptr.is_null() {
            *value_ptr = (*thread).retval.load(Ordering::Acquire) as *mut c_void;
        }
        let stack_base = (*thread).stack_base;
        let stack_size = (*thread).stack_size;
        let thr_bytes = core::mem::size_of::<Thread>().next_multiple_of(4096);
        if stack_base != 0 && stack_size != 0 {
            munmap(stack_base as *mut c_void, stack_size);
        }
        munmap(thread.cast(), thr_bytes);
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_detach(thread: *mut Thread) -> i32 {
    if thread.is_null() {
        return ESRCH;
    }
    if core::ptr::eq(thread, main_thread()) {
        return EINVAL;
    }
    // SAFETY: caller provides a valid `pthread_t`.
    unsafe { (*thread).detached.store(1, Ordering::Release) };
    0
}

#[unsafe(no_mangle)]
extern "C" fn pthread_exit(value: *mut c_void) -> ! {
    finish_thread(current_thread(), value)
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
}

static KEY_LOCK: AtomicBool = AtomicBool::new(false);
static KEY_TABLE: crate::Global<Keys> = crate::Global::new(Keys { used: [false; KEYS], dtor: [0; KEYS] });

fn with_keys<R>(f: impl FnOnce(&mut Keys) -> R) -> R {
    while KEY_LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: protected by `KEY_LOCK`.
    let r = f(unsafe { KEY_TABLE.get() });
    KEY_LOCK.store(false, Ordering::Release);
    r
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_key_create(key: *mut usize, dtor: usize) -> i32 {
    let res = with_keys(|t| {
        let k = t.used.iter().position(|&u| !u)?;
        t.used[k] = true;
        t.dtor[k] = dtor;
        Some(k)
    });
    let Some(k) = res else { return EAGAIN };
    // SAFETY: clear this thread's slot and write the allocated key.
    unsafe {
        (*current_thread()).tsd[FIRST_KEY + k] = 0;
        *key = FIRST_KEY + k;
    }
    0
}

fn index(key: usize) -> Option<usize> {
    key.checked_sub(FIRST_KEY).filter(|&k| k < KEYS)
}

#[unsafe(no_mangle)]
extern "C" fn pthread_key_delete(key: usize) -> i32 {
    let Some(k) = index(key) else { return EINVAL };
    let ok = with_keys(|t| {
        if !t.used[k] {
            return false;
        }
        t.used[k] = false;
        t.dtor[k] = 0;
        true
    });
    if !ok {
        return EINVAL;
    }
    // SAFETY: clear calling thread's TSD slot.
    unsafe { (*current_thread()).tsd[FIRST_KEY + k] = 0 };
    0
}

#[unsafe(no_mangle)]
extern "C" fn pthread_getspecific(key: usize) -> usize {
    let Some(k) = index(key) else { return 0 };
    if !with_keys(|t| t.used[k]) {
        return 0;
    }
    // SAFETY: `FIRST_KEY + k < TSD_SLOTS`, stored in current thread's `tsd` array.
    unsafe { (*current_thread()).tsd[FIRST_KEY + k] }
}

#[unsafe(no_mangle)]
extern "C" fn pthread_setspecific(key: usize, value: usize) -> i32 {
    let Some(k) = index(key) else { return EINVAL };
    if !with_keys(|t| t.used[k]) {
        return EINVAL;
    }
    // SAFETY: `FIRST_KEY + k < TSD_SLOTS`, stored in current thread's `tsd` array.
    unsafe { (*current_thread()).tsd[FIRST_KEY + k] = value };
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
