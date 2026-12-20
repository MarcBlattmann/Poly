//! Low-level FFI bindings for `libdispatch.dylib`.
//!
//! All imports come exclusively from `libsystem_kernel`, `libsystem_malloc`,
//! `libsystem_pthread`, `libsystem_c`, and `libsystem_blocks`. NEVER import
//! from `libSystem.B.dylib`, because `libSystem.B.dylib` re-exports
//! `libdispatch.dylib`.

use core::ffi::{c_char, c_void};

use poly_dispatch::time::Timebase;

/// Clang Blocks ABI layout for a block object.
#[repr(C)]
pub struct BlockLayout {
    pub isa: *const c_void,
    pub flags: i32,
    pub reserved: i32,
    pub invoke: unsafe extern "C" fn(*const c_void),
    pub descriptor: *const c_void,
}

/// Clang Blocks ABI layout for a `dispatch_apply` block (`void (^)(size_t)`).
#[repr(C)]
pub struct BlockApplyLayout {
    pub isa: *const c_void,
    pub flags: i32,
    pub reserved: i32,
    pub invoke: unsafe extern "C" fn(*const c_void, usize),
    pub descriptor: *const c_void,
}

#[repr(C)]
struct MachTimebaseInfo {
    numer: u32,
    denom: u32,
}

#[repr(C)]
struct Timeval {
    tv_sec: i64,
    tv_usec: i32,
    _pad: i32,
}

unsafe extern "C" {
    // libsystem_malloc
    pub fn malloc(n: usize) -> *mut c_void;
    pub fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    pub fn free(p: *mut c_void);
    pub fn posix_memalign(out: *mut *mut c_void, align: usize, n: usize) -> i32;

    // libsystem_blocks
    fn _Block_copy(block: *const c_void) -> *mut c_void;
    fn _Block_release(block: *const c_void);

    // libsystem_c / libsystem_kernel
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
    fn gettimeofday(tv: *mut Timeval, tz: *mut c_void) -> i32;
    fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut MachTimebaseInfo) -> i32;
    static mach_task_self_: u32;
    fn mach_port_allocate(task: u32, right: u32, name: *mut u32) -> i32;
    fn mach_msg(msg: *mut c_void, option: i32, send: u32, rcv: u32, name: u32, timeout: u32, notify: u32) -> i32;

    // libsystem_pthread
    fn pthread_main_np() -> i32;
    fn qos_class_self() -> u32;
}

const MACH_PORT_RIGHT_RECEIVE: u32 = 1;
const MACH_RCV_MSG: i32 = 0x2;
const MACH_RCV_TIMEOUT: i32 = 0x100;

/// Writes a diagnostic message to stderr and aborts.
pub fn crash(msg: &[u8]) -> ! {
    // SAFETY: `msg` is a valid byte slice and fd 2 is standard error.
    unsafe {
        let _ = write(2, msg.as_ptr() as *const c_void, msg.len());
        abort();
    }
}

/// Traps the process immediately (matches macOS `libdispatch` BUG traps).
#[cfg(target_arch = "x86_64")]
pub fn trap() -> ! {
    // SAFETY: intentional illegal-instruction trap for unbalanced group/semaphore API misuse.
    unsafe {
        core::arch::asm!("ud2", options(noreturn, nostack));
    }
}

#[cfg(not(target_arch = "x86_64"))]
pub fn trap() -> ! {
    crash(b"libdispatch: fatal misuse trap\n")
}

/// Returns `true` if called on the main thread.
pub fn is_main_thread() -> bool {
    // SAFETY: plain C call with no preconditions.
    unsafe { pthread_main_np() != 0 }
}

/// Returns the calling thread's QoS class.
#[allow(dead_code)]
pub fn current_qos_class() -> u32 {
    // SAFETY: plain C call with no preconditions.
    unsafe { qos_class_self() }
}

/// Samples the monotonic clock in Mach absolute time ticks.
pub fn now_ticks() -> u64 {
    // SAFETY: plain C call with no preconditions.
    unsafe { mach_absolute_time() }
}

/// Queries the Mach timebase conversion ratio.
pub fn query_timebase() -> Timebase {
    let mut info = MachTimebaseInfo { numer: 1, denom: 1 };
    // SAFETY: `info` is a valid writable `MachTimebaseInfo` pointer.
    let kr = unsafe { mach_timebase_info(&mut info) };
    if kr != 0 || info.numer == 0 || info.denom == 0 {
        Timebase::NSEC
    } else {
        Timebase { numer: info.numer, denom: info.denom }
    }
}

/// Samples the wall clock as nanoseconds since the Unix epoch.
pub fn now_wall_ns() -> i128 {
    let mut tv = Timeval { tv_sec: 0, tv_usec: 0, _pad: 0 };
    // SAFETY: `tv` is a valid writable `Timeval` pointer; NULL tz is permitted.
    let rc = unsafe { gettimeofday(&mut tv, core::ptr::null_mut()) };
    if rc != 0 {
        return 0;
    }
    (tv.tv_sec as i128).saturating_mul(1_000_000_000).saturating_add((tv.tv_usec as i128).saturating_mul(1_000))
}

/// Allocates a new Mach receive port in this task, returning `0` on failure.
pub fn alloc_receive_port() -> u32 {
    let mut name = 0u32;
    // SAFETY: `mach_task_self_` is the current task port and `name` is valid.
    let kr = unsafe { mach_port_allocate(mach_task_self_, MACH_PORT_RIGHT_RECEIVE, &mut name) };
    if kr == 0 { name } else { 0 }
}

/// Waits on `port` for up to `timeout_ms` milliseconds using `mach_msg`.
/// Returns `true` if a message was received.
pub fn wait_port_timeout(port: u32, timeout_ms: u32) -> bool {
    let mut buf = [0u64; 32];
    // SAFETY: `buf` is a writable receive buffer whose byte length is passed as `rcv`.
    let kr = unsafe {
        mach_msg(
            buf.as_mut_ptr() as *mut c_void,
            MACH_RCV_MSG | MACH_RCV_TIMEOUT,
            0,
            core::mem::size_of_val(&buf) as u32,
            port,
            timeout_ms,
            0,
        )
    };
    kr == 0
}

/// Copies a block onto the heap via `_Block_copy`.
///
/// # Safety
/// `block` must be null or a valid Clang block pointer.
pub unsafe fn block_copy(block: *const c_void) -> *mut c_void {
    if block.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: caller guarantees `block` is a valid block pointer.
    unsafe { _Block_copy(block) }
}

/// Releases a heap-copied block via `_Block_release`.
///
/// # Safety
/// `block` must be null or a valid heap block returned by `_Block_copy`.
pub unsafe fn block_release(block: *const c_void) {
    if !block.is_null() {
        // SAFETY: caller guarantees `block` was obtained from `_Block_copy`.
        unsafe { _Block_release(block) };
    }
}

/// Reads the invoke function pointer from a Clang block layout.
///
/// # Safety
/// `block` must be a valid non-null Clang block pointer.
pub unsafe fn block_invoke_ptr(block: *const c_void) -> usize {
    // SAFETY: caller guarantees `block` points to a valid `BlockLayout`.
    unsafe { (*(block as *const BlockLayout)).invoke as usize }
}

/// Invokes a copied or stack Clang block with signature `void (^)(void)`.
///
/// # Safety
/// `block` must be a valid non-null Clang block pointer.
pub unsafe fn invoke_block(block: *const c_void) {
    // SAFETY: caller guarantees `block` points to a valid `BlockLayout` whose `invoke` is callable.
    unsafe {
        let layout = &*(block as *const BlockLayout);
        (layout.invoke)(block);
    }
}

/// Invokes a Clang block with signature `void (^)(size_t)` for `dispatch_apply`.
///
/// # Safety
/// `block` must be a valid non-null Clang block pointer taking `(block, index)`.
pub unsafe fn invoke_block_apply(block: *const c_void, index: usize) {
    // SAFETY: caller guarantees `block` points to a valid `BlockApplyLayout`.
    unsafe {
        let layout = &*(block as *const BlockApplyLayout);
        (layout.invoke)(block, index);
    }
}

/// Reads a NUL-terminated C string pointer into a byte slice (without the trailing NUL).
///
/// # Safety
/// `ptr` must be null or point to a valid NUL-terminated byte sequence.
pub unsafe fn c_str_bytes<'a>(ptr: *const c_char) -> Option<&'a [u8]> {
    if ptr.is_null() {
        return None;
    }
    let mut len = 0usize;
    // SAFETY: caller guarantees `ptr` is NUL-terminated.
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
        Some(core::slice::from_raw_parts(ptr as *const u8, len))
    }
}
