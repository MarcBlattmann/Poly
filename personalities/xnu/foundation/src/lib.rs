//! Poly's own `Foundation.framework`, v0: a Mach-O dylib with Apple's install
//! name (`/System/Library/Frameworks/Foundation.framework/Versions/C/Foundation`)
//! built on Poly's `libSystem.B.dylib`, `libobjc.A.dylib`, and
//! `CoreFoundation.framework` (`cargo xtask foundation`).
//!
//! Reusable pure logic (paths, search paths, string comparison options,
//! notification tables, description formatting, OS version comparison, Cocoa
//! error mapping) lives in `crates/poly-foundation`; this crate exports the
//! Objective-C classes, C functions, and constants of Foundation's first slice.

#![no_std]

extern crate alloc;

mod bridge;
mod bundle;
mod chrome_extras;
mod collections;
mod data;
mod exception;
mod file_manager;
mod functions;
mod memory;
mod number;
mod objc_class;
mod runtime;
mod string;
mod sys;

use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, Ordering};

/// A spinlock-guarded global cell so Foundation tables remain safe across
/// threads once `pthread_create` lands.
pub struct SpinCell<T> {
    locked: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: every access acquires `locked` before touching `value`.
unsafe impl<T> Sync for SpinCell<T> {}

impl<T> SpinCell<T> {
    pub const fn new(value: T) -> Self {
        Self { locked: AtomicBool::new(false), value: UnsafeCell::new(value) }
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        while self.locked.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            core::hint::spin_loop();
        }
        struct Unlock<'a>(&'a AtomicBool);
        impl Drop for Unlock<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _guard = Unlock(&self.locked);
        // SAFETY: `locked` is held exclusively for the duration of `f`.
        f(unsafe { &mut *self.value.get() })
    }
}

/// Rust's heap is libSystem's `malloc`.
struct Malloc;

// SAFETY: macOS malloc returns 16-byte aligned blocks; larger alignments go
// through `posix_memalign`.
unsafe impl core::alloc::GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: plain C allocation.
            unsafe { sys::malloc(layout.size().max(1)).cast() }
        } else {
            let mut p: *mut c_void = core::ptr::null_mut();
            // SAFETY: valid out pointer.
            let r = unsafe { sys::posix_memalign(&mut p, layout.align(), layout.size().max(1)) };
            if r == 0 { p.cast() } else { core::ptr::null_mut() }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: core::alloc::Layout) {
        // SAFETY: `ptr` came from `malloc` or `posix_memalign`.
        unsafe { sys::free(ptr.cast()) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: core::alloc::Layout, new_size: usize) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: `ptr` came from `malloc`.
            unsafe { sys::realloc(ptr.cast(), new_size.max(1)).cast() }
        } else {
            // SAFETY: allocate, copy, free fallback for over-aligned layouts.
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
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    sys::stderr(b"Foundation[poly]: internal error\n");
    // SAFETY: `abort` never returns.
    unsafe { sys::abort() }
}

/// `core` references `__atomic_load_16` from 128-bit atomic `Debug` code that
/// is dead-stripped at link time; define it so baseline `x86-64` links cleanly.
#[unsafe(no_mangle)]
extern "C" fn __atomic_load_16(_p: *const u8, _order: i32) -> u128 {
    sys::stderr(b"Foundation[poly]: 16-byte atomics unsupported\n");
    // SAFETY: `abort` never returns.
    unsafe { sys::abort() }
}

extern "C" fn init(_: i32, _: *const *const u8, _: *const *const u8, _: *const *const u8, _: *const u8) {
    bridge::install_bridges();
}

#[used]
#[unsafe(link_section = "__DATA,__mod_init_func,mod_init_funcs")]
static INIT: extern "C" fn(i32, *const *const u8, *const *const u8, *const *const u8, *const u8) = init;
