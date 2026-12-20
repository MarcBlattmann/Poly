//! Poly's own `IOKit.framework`: a Mach-O dylib with Apple's install name
//! (`/System/Library/Frameworks/IOKit.framework/Versions/A/IOKit`), so programs
//! linked against the macOS SDK load it in place of Apple's.
//!
//! Clean-room implementation built from public Apple documentation, SDK header
//! constants, export names, and the committed spec sheets under
//! `specs/macos/IOKit.framework/`. Logic lives in `crates/poly-iokit`.
//!
//! v0 is single-threaded, matching Poly's CoreFoundation and libSystem v0.

#![no_std]

extern crate alloc;

mod cf;
mod hid;
mod io;
mod power;
mod sc;

use core::cell::UnsafeCell;
use core::ffi::c_void;
use poly_iokit::IoKitState;

/// Global IOKit runtime state (single-threaded in v0).
struct GlobalState(UnsafeCell<Option<IoKitState>>);

// SAFETY: v0 runs single-threaded, matching CoreFoundation's `Global<T>`.
unsafe impl Sync for GlobalState {}

static STATE: GlobalState = GlobalState(UnsafeCell::new(None));

/// Executes `f` with mutable access to the lazily initialized [`IoKitState`].
pub(crate) fn with_state<R>(f: impl FnOnce(&mut IoKitState) -> R) -> R {
    // SAFETY: v0 is single-threaded and closures never re-enter `with_state`.
    let slot = unsafe { &mut *STATE.0.get() };
    let state = slot.get_or_insert_with(IoKitState::new);
    f(state)
}

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn posix_memalign(out: *mut *mut c_void, align: usize, n: usize) -> i32;
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
}

/// Rust's heap backed by libSystem's `malloc`.
struct Malloc;

// SAFETY: `malloc` returns 16-byte aligned memory of at least the requested
// size; alignments above 16 go through `posix_memalign`.
unsafe impl core::alloc::GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: plain C call.
            unsafe { malloc(layout.size().max(1)) as *mut u8 }
        } else {
            let mut p = core::ptr::null_mut();
            // SAFETY: valid out pointer passed to `posix_memalign`.
            let r = unsafe { posix_memalign(&mut p, layout.align(), layout.size().max(1)) };
            if r == 0 { p as *mut u8 } else { core::ptr::null_mut() }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: core::alloc::Layout) {
        // SAFETY: `ptr` originated from `malloc` or `posix_memalign`.
        unsafe { free(ptr as *mut c_void) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: core::alloc::Layout, new_size: usize) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: `ptr` originated from `malloc`.
            unsafe { realloc(ptr as *mut c_void, new_size.max(1)) as *mut u8 }
        } else {
            // SAFETY: standard allocate-copy-free fallback.
            unsafe {
                let new = self.alloc(core::alloc::Layout::from_size_align_unchecked(new_size, layout.align()));
                if !new.is_null() {
                    core::ptr::copy_nonoverlapping(ptr, new, layout.size().min(new_size));
                    self.dealloc(ptr, layout);
                }
                new
            }
        }
    }
}

#[global_allocator]
static HEAP: Malloc = Malloc;

/// Print a message to stderr and terminate with `ud2` (SIGILL).
pub(crate) fn crash(msg: &str) -> ! {
    // SAFETY: valid static byte buffers written to stderr fd 2.
    unsafe {
        write(2, b"IOKit: ".as_ptr() as *const c_void, 7);
        write(2, msg.as_ptr() as *const c_void, msg.len());
        write(2, b"\n".as_ptr() as *const c_void, 1);
    }
    // SAFETY: `ud2` raises #UD; process terminates with SIGILL.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    crash("internal error")
}

/// Linker stub for 16-byte atomic loads emitted by `core` (not used here).
#[unsafe(no_mangle)]
extern "C" fn __atomic_load_16(_p: *const u8, _order: i32) -> u128 {
    crash("16-byte atomics are not supported")
}
