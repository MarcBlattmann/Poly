//! Poly's own `libSystem.B.dylib` and the sub-libraries it re-exports
//! (ADR 0258): `libsystem_kernel`, `libsystem_platform`, `libsystem_c`,
//! `libsystem_malloc`, `libsystem_pthread` and `libdyld`, each a Mach-O
//! dylib with Apple's install name, so programs linked against the macOS
//! SDK load them in place of Apple's. `cargo xtask libsystem` builds this
//! crate once per library (one feature each) for `x86_64-apple-darwin` and
//! links every build with `rust-lld -flavor darwin`; the export lists are
//! in `exports/`.
//!
//! Inputs: the C standard, POSIX and the macOS manual pages for what the
//! functions do, the macOS SDK headers for constants and layouts, the
//! export names of the SDK's `.tbd` files (`coverage/macos/api/`), and the
//! spec sheets of `specs/macos/` for the system calls. No part of Apple's
//! libraries, dyld or XNU was read or disassembled.
//!
//! v0 is single-threaded: nothing takes a lock yet (threads come with
//! `bsdthread_create`, ADR 0246).

#![no_std]

mod mem;

#[cfg(feature = "blocks")]
mod blocks;
#[cfg(feature = "c")]
mod c;
#[cfg(feature = "c")]
mod c_extra;
#[cfg(feature = "common_crypto")]
mod common_crypto;
#[cfg(feature = "compiler_rt")]
mod compiler_rt;
#[cfg(feature = "copyfile")]
mod copyfile;
#[cfg(feature = "coreservices")]
mod coreservices;
#[cfg(feature = "dyld")]
mod dyld;
#[cfg(feature = "info")]
mod info;
#[cfg(feature = "kernel")]
mod kernel;
#[cfg(feature = "launch")]
mod launch;
#[cfg(feature = "m")]
mod m;
#[cfg(feature = "macho")]
mod macho;
#[cfg(feature = "malloc")]
mod malloc;
#[cfg(feature = "notify")]
mod notify;
#[cfg(feature = "platform")]
mod platform;
#[cfg(feature = "pthread")]
mod pthread;
#[cfg(feature = "quarantine")]
mod quarantine;
#[cfg(feature = "sandbox")]
mod sandbox;
#[cfg(feature = "system")]
mod system;
#[cfg(feature = "trace")]
mod trace;
#[cfg(feature = "unwind")]
mod unwind;
#[cfg(feature = "xpc")]
mod xpc;

/// A library-wide variable. v0 has one thread, so nothing locks it; each
/// user takes it once per call.
#[allow(dead_code)]
struct Global<T>(core::cell::UnsafeCell<T>);

// SAFETY: one thread in v0 (see the crate documentation).
unsafe impl<T> Sync for Global<T> {}

#[allow(dead_code)]
impl<T> Global<T> {
    const fn new(v: T) -> Self {
        Global(core::cell::UnsafeCell::new(v))
    }

    /// The value.
    ///
    /// # Safety
    /// No other reference to it is alive (one thread, one use per call).
    #[allow(clippy::mut_from_ref)]
    unsafe fn get(&self) -> &mut T {
        // SAFETY: the caller's contract.
        unsafe { &mut *self.0.get() }
    }
}

#[cfg(not(feature = "kernel"))]
unsafe extern "C" {
    /// libsystem_kernel's `__error()`: the calling thread's `errno`.
    fn __error() -> *mut i32;
}

/// Set `errno`.
#[allow(dead_code)]
fn set_errno(e: i32) {
    #[cfg(feature = "kernel")]
    use kernel::__error;
    // SAFETY: `__error` returns the calling thread's errno variable.
    unsafe { *__error() = e };
}

/// The current `errno`.
#[allow(dead_code)]
fn errno() -> i32 {
    #[cfg(feature = "kernel")]
    use kernel::__error;
    // SAFETY: as for `set_errno`.
    unsafe { *__error() }
}

/// A raw BSD call with up to three arguments; `Err(errno)` on failure.
/// Used where a library must not depend on another one (the panic path).
#[allow(dead_code)]
fn raw3(n: u64, a: u64, b: u64, c: u64) -> Result<u64, u64> {
    let rax: u64;
    let cf: u8;
    // SAFETY: a Darwin system call: arguments in rdi, rsi, rdx; rcx and
    // r11 are clobbered by `syscall`; the carry flag tells failure.
    unsafe {
        core::arch::asm!(
            "syscall",
            "setc {cf}",
            cf = out(reg_byte) cf,
            inlateout("rax") poly_libsystem::sys::unix(n) => rax,
            in("rdi") a,
            in("rsi") b,
            inlateout("rdx") c => _,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        );
    }
    if cf != 0 { Err(rax) } else { Ok(rax) }
}

/// Print `msg` on stderr and end the process with SIGABRT (or status 134
/// if the signal cannot be sent). What `abort` does, without depending on
/// libsystem_c.
#[allow(dead_code)]
fn die(msg: &[u8]) -> ! {
    let _ = raw3(4, 2, msg.as_ptr() as u64, msg.len() as u64);
    if let Ok(pid) = raw3(20, 0, 0, 0) {
        let _ = raw3(37, pid, poly_libsystem::sys::SIGABRT as u64, 1);
    }
    let _ = raw3(1, 134, 0, 0);
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    die(b"poly libSystem: internal error\n")
}

/// Lock-free 64-entry userspace flight recorder registered with the XNU kernel
/// via `SYS_POLY_SET_TRACE_RING` (`0x5000_0003`) so any fault immediately dumps
/// the last 64 library calls without runtime serial overhead.
#[allow(dead_code)]
pub(crate) mod flight {
    use core::cell::UnsafeCell;
    use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    const CAP: usize = 64;
    const SYS_POLY_SET_TRACE_RING: u64 = 0x5000_0003;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Entry {
        tag_ptr: u64,
        a0: u64,
        a1: u64,
        a2: u64,
        ret: u64,
    }

    impl Entry {
        const fn empty() -> Self {
            Self { tag_ptr: 0, a0: 0, a1: 0, a2: 0, ret: 0 }
        }
    }

    #[repr(C)]
    struct Ring {
        head: AtomicU32,
        capacity: u32,
        name_ptr: u64,
        entries: UnsafeCell<[Entry; CAP]>,
    }

    // SAFETY: single-writer / lock-free diagnostic ring buffer read only by kernel on fault.
    unsafe impl Sync for Ring {}

    static REGISTERED: AtomicBool = AtomicBool::new(false);
    static RING: Ring = Ring {
        head: AtomicU32::new(0),
        capacity: CAP as u32,
        name_ptr: 0,
        entries: UnsafeCell::new([Entry::empty(); CAP]),
    };

    #[cfg(target_arch = "x86_64")]
    fn register_once(lib_name: &'static [u8]) {
        if !REGISTERED.swap(true, Ordering::AcqRel) {
            let ptr = &raw const RING as *mut Ring;
            // SAFETY: one-time initialization before kernel sees `RING`.
            unsafe { (*ptr).name_ptr = lib_name.as_ptr() as u64 };
            let _ret: u64;
            // SAFETY: Poly-private XNU syscall `SYS_POLY_SET_TRACE_RING`.
            unsafe {
                core::arch::asm!(
                    "syscall",
                    inlateout("rax") SYS_POLY_SET_TRACE_RING => _ret,
                    in("rdi") ptr as u64,
                    lateout("rcx") _,
                    lateout("r11") _,
                    options(nostack),
                );
            }
        }
    }

    #[cfg(not(target_arch = "x86_64"))]
    fn register_once(_lib_name: &'static [u8]) {}

    /// Append one event `(tag, a0, a1, a2, ret)` into this dylib's ring buffer.
    /// `lib_name` and `tag` must be NUL-terminated static ASCII byte slices.
    #[inline]
    pub(crate) fn record(lib_name: &'static [u8], tag: &'static [u8], a0: u64, a1: u64, a2: u64, ret: u64) {
        register_once(lib_name);
        let idx = RING.head.fetch_add(1, Ordering::Relaxed) as usize % CAP;
        // SAFETY: diagnostic ring buffer; each slot is overwritten in wrap order.
        unsafe {
            (*RING.entries.get())[idx] = Entry { tag_ptr: tag.as_ptr() as u64, a0, a1, a2, ret };
        }
    }
}
