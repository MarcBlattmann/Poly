//! Poly's own `Security.framework`: a Mach-O dylib with Apple's install name
//! (`/System/Library/Frameworks/Security.framework/Versions/A/Security`),
//! linked against Poly's CoreFoundation and libSystem.
//!
//! Clean-room implementation built from public Apple documentation, SDK header
//! constants, export names, and RFCs. Logic lives in `crates/poly-mac-security`.

#![no_std]

extern crate alloc;

mod auth;
mod cert_trust;
mod cf;
mod code;
mod consts;
mod key;
mod keychain;
mod random;

use core::ffi::c_void;

unsafe extern "C" {
    pub(crate) fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    pub(crate) fn free(p: *mut c_void);
    fn posix_memalign(out: *mut *mut c_void, align: usize, n: usize) -> i32;
}

/// Library-wide variable (single-threaded v0 runtime).
pub(crate) struct Global<T>(core::cell::UnsafeCell<T>);

// SAFETY: Single-threaded v0 runtime.
unsafe impl<T> Sync for Global<T> {}

impl<T> Global<T> {
    pub const fn new(v: T) -> Self {
        Global(core::cell::UnsafeCell::new(v))
    }

    /// Return a mutable reference to the inner value.
    ///
    /// # Safety
    /// No other reference to it is alive (single-threaded v0).
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn get(&self) -> &mut T {
        // SAFETY: Caller's contract.
        unsafe { &mut *self.0.get() }
    }
}

/// Rust's heap is libSystem's `malloc`.
struct Malloc;

// SAFETY: `malloc` returns 16-byte aligned blocks; larger alignments use
// `posix_memalign`.
unsafe impl core::alloc::GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: Plain C call.
            unsafe { malloc(layout.size().max(1)).cast::<u8>() }
        } else {
            let mut p = core::ptr::null_mut();
            // SAFETY: Plain C call with valid out pointer.
            let r = unsafe { posix_memalign(&mut p, layout.align(), layout.size().max(1)) };
            if r == 0 { p.cast::<u8>() } else { core::ptr::null_mut() }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: core::alloc::Layout) {
        // SAFETY: `ptr` came from `malloc` or `posix_memalign`.
        unsafe { free(ptr.cast::<c_void>()) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: core::alloc::Layout, new_size: usize) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: `ptr` came from `malloc`.
            unsafe { realloc(ptr.cast::<c_void>(), new_size.max(1)).cast::<u8>() }
        } else {
            // SAFETY: Allocate, copy, free.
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

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // SAFETY: Raises #UD (SIGILL) on unrecoverable panic.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}

/// Link-time stub for 16-byte atomic loads not supported on baseline x86-64.
#[unsafe(no_mangle)]
extern "C" fn __atomic_load_16(_p: *const u8, _order: i32) -> u128 {
    // SAFETY: Raises #UD (SIGILL).
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}
