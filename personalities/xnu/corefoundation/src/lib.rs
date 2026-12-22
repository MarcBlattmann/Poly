//! Poly's own `CoreFoundation.framework` (ADR 0260): a Mach-O dylib with
//! Apple's install name (`/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation`),
//! so programs linked against the macOS SDK load it in place of Apple's.
//! `cargo xtask corefoundation` builds this crate for `x86_64-apple-darwin`
//! and links it with `rust-lld -flavor darwin` against Poly's libSystem;
//! the export list is `exports/CoreFoundation.txt`.
//!
//! Inputs: Apple's public CoreFoundation documentation, the SDK headers
//! `CoreFoundation/*.h` for constants, callback tables and the `CFSTR`
//! layout, the export names of the SDK's `.tbd`, and the spec sheets and
//! visible tests of `specs/macos/CoreFoundation.framework`. No part of
//! Apple's CoreFoundation, CF-Lite or swift-corelibs-foundation was read or
//! disassembled.
//!
//! Every object starts with a pointer-sized class word, so the Objective-C
//! runtime can later treat CF objects as objects (toll-free bridging); the
//! type is kept in CoreFoundation's own header word, never derived from the
//! class word (`base.rs`).
//!
//! v0 is single-threaded, like Poly's libSystem v0: reference counts are
//! atomic, everything else assumes one thread.

#![no_std]

extern crate alloc;

mod allocator;
mod array;
mod attr_string;
mod base;
mod bundle;
mod charset;
mod data;
mod date;
mod dict;
mod error;
mod format;
mod locale;
mod mach_port;
mod notification;
mod number;
mod prefs;
mod runloop;
mod string;
mod sys;
mod url;
mod uuid;

/// A library-wide variable. v0 has one thread, so nothing locks it; each
/// user takes it once per call and never across a callback into the
/// program.
struct Global<T>(core::cell::UnsafeCell<T>);

// SAFETY: one thread in v0 (see the crate documentation).
unsafe impl<T> Sync for Global<T> {}

impl<T> Global<T> {
    const fn new(v: T) -> Self {
        Global(core::cell::UnsafeCell::new(v))
    }

    const fn as_ptr(&self) -> *const T {
        self.0.get()
    }

    /// The value.
    ///
    /// # Safety
    /// No other reference to it is alive (one thread, one use per call, none
    /// held across a callback).
    #[allow(clippy::mut_from_ref)]
    unsafe fn get(&self) -> &mut T {
        // SAFETY: the caller's contract.
        unsafe { &mut *self.0.get() }
    }
}

/// Rust's heap is libSystem's `malloc`.
struct Malloc;

// SAFETY: malloc returns 16-byte aligned blocks of at least the size asked;
// larger alignments go through posix_memalign.
unsafe impl core::alloc::GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
        if layout.align() <= 16 {
            // SAFETY: plain C call.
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
            // SAFETY: the default: allocate, copy, free.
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
    base::crash("internal error")
}

/// Lock-free 64-entry flight recorder for CoreFoundation (registers with XNU via `SYS_POLY_SET_TRACE_RING`).
pub(crate) mod flight {
    use core::cell::UnsafeCell;
    use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    const CAP: usize = 64;
    const SYS_POLY_SET_TRACE_RING: u64 = 0x5000_0003;
    const LIB_TAG: &[u8] = b"CoreFoundation\0";

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Entry {
        tag_ptr: u64,
        a0: u64,
        a1: u64,
        a2: u64,
        ret: u64,
    }

    #[repr(C)]
    struct Ring {
        head: AtomicU32,
        capacity: u32,
        name_ptr: u64,
        entries: UnsafeCell<[Entry; CAP]>,
    }

    // SAFETY: diagnostic ring read by kernel only on fault.
    unsafe impl Sync for Ring {}

    static REGISTERED: AtomicBool = AtomicBool::new(false);
    static RING: Ring = Ring {
        head: AtomicU32::new(0),
        capacity: CAP as u32,
        name_ptr: 0,
        entries: UnsafeCell::new([Entry { tag_ptr: 0, a0: 0, a1: 0, a2: 0, ret: 0 }; CAP]),
    };

    #[inline]
    pub(crate) fn record(tag: &'static [u8], a0: u64, a1: u64, a2: u64, ret: u64) {
        if !REGISTERED.swap(true, Ordering::AcqRel) {
            let ptr = &raw const RING as *mut Ring;
            // SAFETY: one-time init before kernel reads ring.
            unsafe { (*ptr).name_ptr = LIB_TAG.as_ptr() as u64 };
            #[cfg(target_arch = "x86_64")]
            {
                let _r: u64;
                // SAFETY: Poly-private XNU syscall `SYS_POLY_SET_TRACE_RING`.
                unsafe {
                    core::arch::asm!(
                        "syscall",
                        inlateout("rax") SYS_POLY_SET_TRACE_RING => _r,
                        in("rdi") ptr as u64,
                        lateout("rcx") _,
                        lateout("r11") _,
                        options(nostack),
                    );
                }
            }
        }
        let idx = RING.head.fetch_add(1, Ordering::Relaxed) as usize % CAP;
        // SAFETY: diagnostic ring buffer.
        unsafe {
            (*RING.entries.get())[idx] = Entry { tag_ptr: tag.as_ptr() as u64, a0, a1, a2, ret };
        }
    }
}

/// `core` refers to the 16-byte atomic load of the compiler's runtime from
/// code this library never runs (the `Debug` of 128-bit atomics; the
/// baseline x86-64 CPU has no `cmpxchg16b`). `-dead_strip` removes the
/// caller; this definition only lets the link resolve it.
#[unsafe(no_mangle)]
extern "C" fn __atomic_load_16(_p: *const u8, _order: i32) -> u128 {
    base::crash("16-byte atomics are not supported")
}
