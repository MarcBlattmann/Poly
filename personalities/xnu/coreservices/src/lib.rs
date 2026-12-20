//! Poly's own `CoreServices.framework` Mach-O shim.
//!
//! Clean-room implementation using Apple's public `CoreServices` API
//! documentation and SDK header constants. Logic lives in
//! `crates/poly-coreservices`.

#![no_std]
#![allow(non_upper_case_globals)]

extern crate alloc;

mod ae;
mod cf;
mod consts;
mod fsevents;
mod launch;
mod metadata;
mod uc;

/// A library-wide variable. v0 is single-threaded, matching CoreFoundation.
pub(crate) struct Global<T>(core::cell::UnsafeCell<T>);

// SAFETY: Single-threaded execution in v0 (matches CoreFoundation shim).
unsafe impl<T> Sync for Global<T> {}

impl<T> Global<T> {
    pub(crate) const fn new(v: T) -> Self {
        Self(core::cell::UnsafeCell::new(v))
    }

    /// Returns a mutable reference to the contained value.
    ///
    /// # Safety
    /// No other reference to the value may be alive at the same time.
    #[allow(clippy::mut_from_ref)]
    pub(crate) unsafe fn get(&self) -> &mut T {
        // SAFETY: Caller guarantees exclusive access in single-threaded v0.
        unsafe { &mut *self.0.get() }
    }
}

/// Rust's heap is libSystem's `malloc`.
struct Malloc;

// SAFETY: `malloc` returns 16-byte aligned blocks; larger alignments use `posix_memalign`.
unsafe impl core::alloc::GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: plain C call to libSystem's malloc.
            unsafe { cf::malloc(layout.size().max(1)) as *mut u8 }
        } else {
            let mut p = core::ptr::null_mut();
            // SAFETY: plain C call with a valid out pointer.
            let r = unsafe { cf::posix_memalign(&mut p, layout.align(), layout.size().max(1)) };
            if r == 0 { p as *mut u8 } else { core::ptr::null_mut() }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: core::alloc::Layout) {
        // SAFETY: `ptr` came from malloc or posix_memalign.
        unsafe { cf::free(ptr as *mut core::ffi::c_void) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: core::alloc::Layout, new_size: usize) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: `ptr` came from malloc.
            unsafe { cf::realloc(ptr as *mut core::ffi::c_void, new_size.max(1)) as *mut u8 }
        } else {
            // SAFETY: allocate a new buffer, copy the overlapping prefix, and free the old buffer.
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
    // SAFETY: `ud2` raises #UD on x86_64; on other targets loop forever as a fallback.
    #[cfg(target_arch = "x86_64")]
    unsafe {
        core::arch::asm!("ud2", options(noreturn))
    }
    #[cfg(not(target_arch = "x86_64"))]
    loop {
        core::hint::spin_loop();
    }
}
