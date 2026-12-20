//! Poly's own `libdispatch.dylib`: a Mach-O dylib with Apple's install name
//! (`/usr/lib/system/libdispatch.dylib`), linked against `libsystem_kernel`,
//! `libsystem_malloc`, `libsystem_pthread`, `libsystem_c`, and
//! `libsystem_blocks` (never `libSystem.B.dylib`).
//!
//! Core state machines and pure algorithms live in `crates/poly-dispatch`.

#![no_std]

extern crate alloc;

mod api;
mod engine;
mod object;
mod sys;

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

/// A spinlock-guarded cell for library-wide state.
///
/// Guards MUST NEVER be held while invoking user blocks, callbacks,
/// finalizers, or destructors.
pub struct SpinCell<T> {
    locked: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: Access to `value` is serialized by the `locked` atomic flag.
unsafe impl<T: Send> Sync for SpinCell<T> {}

impl<T> SpinCell<T> {
    pub const fn new(value: T) -> Self {
        Self { locked: AtomicBool::new(false), value: UnsafeCell::new(value) }
    }

    pub fn lock(&self) -> SpinGuard<'_, T> {
        while self.locked.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            core::hint::spin_loop();
        }
        SpinGuard { cell: self }
    }
}

pub struct SpinGuard<'a, T> {
    cell: &'a SpinCell<T>,
}

impl<T> Deref for SpinGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        // SAFETY: `SpinGuard` holds the `locked` flag exclusively.
        unsafe { &*self.cell.value.get() }
    }
}

impl<T> DerefMut for SpinGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: `SpinGuard` holds the `locked` flag exclusively.
        unsafe { &mut *self.cell.value.get() }
    }
}

impl<T> Drop for SpinGuard<'_, T> {
    fn drop(&mut self) {
        self.cell.locked.store(false, Ordering::Release);
    }
}

/// Rust's heap is `libsystem_malloc`.
struct Malloc;

// SAFETY: malloc returns 16-byte aligned blocks of at least the size asked;
// larger alignments go through posix_memalign.
unsafe impl core::alloc::GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: plain C call into libsystem_malloc.
            unsafe { sys::malloc(layout.size().max(1)) as *mut u8 }
        } else {
            let mut p = core::ptr::null_mut();
            // SAFETY: plain C call with a valid out pointer.
            let r = unsafe { sys::posix_memalign(&mut p, layout.align(), layout.size().max(1)) };
            if r == 0 { p as *mut u8 } else { core::ptr::null_mut() }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: core::alloc::Layout) {
        // SAFETY: `ptr` came from malloc or posix_memalign.
        unsafe { sys::free(ptr as *mut core::ffi::c_void) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: core::alloc::Layout, new_size: usize) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: `ptr` came from malloc.
            unsafe { sys::realloc(ptr as *mut core::ffi::c_void, new_size.max(1)) as *mut u8 }
        } else {
            // SAFETY: caller provides a valid allocation and non-zero alignment.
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
    sys::crash(b"libdispatch: internal error\n")
}

/// `core` refers to the 16-byte atomic load of the compiler's runtime from
/// code this library never runs (the `Debug` of 128-bit atomics; the
/// baseline x86-64 CPU has no `cmpxchg16b`). `-dead_strip` removes the
/// caller; this definition only lets the link resolve it.
#[unsafe(no_mangle)]
extern "C" fn __atomic_load_16(_p: *const u8, _order: i32) -> u128 {
    sys::crash(b"libdispatch: 16-byte atomics are not supported\n")
}
