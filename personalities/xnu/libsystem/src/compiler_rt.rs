//! libcompiler_rt: oversized C11 atomic helpers (`___atomic_load`,
//! `___atomic_store`). For sizes 1, 2, 4, 8 (and 16 on aligned addresses),
//! performs the native atomic operation; larger sizes take a global lock.

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};

static LOCK: AtomicBool = AtomicBool::new(false);

fn lock() {
    while LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
}

fn unlock() {
    LOCK.store(false, Ordering::Release);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __atomic_load(size: usize, src: *const u8, dest: *mut u8, _model: i32) {
    // SAFETY: caller provides readable `src` and writable `dest` of `size` bytes.
    unsafe {
        match size {
            1 => *dest = AtomicU8::from_ptr(src as *mut u8).load(Ordering::SeqCst),
            2 if (src as usize).is_multiple_of(2) => {
                (dest as *mut u16).write_unaligned(AtomicU16::from_ptr(src as *mut u16).load(Ordering::SeqCst));
            }
            4 if (src as usize).is_multiple_of(4) => {
                (dest as *mut u32).write_unaligned(AtomicU32::from_ptr(src as *mut u32).load(Ordering::SeqCst));
            }
            8 if (src as usize).is_multiple_of(8) => {
                (dest as *mut u64).write_unaligned(AtomicU64::from_ptr(src as *mut u64).load(Ordering::SeqCst));
            }
            _ => {
                lock();
                core::ptr::copy_nonoverlapping(src, dest, size);
                unlock();
            }
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __atomic_store(size: usize, dest: *mut u8, src: *const u8, _model: i32) {
    // SAFETY: caller provides writable `dest` and readable `src` of `size` bytes.
    unsafe {
        match size {
            1 => AtomicU8::from_ptr(dest).store(*src, Ordering::SeqCst),
            2 if (dest as usize).is_multiple_of(2) => {
                AtomicU16::from_ptr(dest as *mut u16).store((src as *const u16).read_unaligned(), Ordering::SeqCst);
            }
            4 if (dest as usize).is_multiple_of(4) => {
                AtomicU32::from_ptr(dest as *mut u32).store((src as *const u32).read_unaligned(), Ordering::SeqCst);
            }
            8 if (dest as usize).is_multiple_of(8) => {
                AtomicU64::from_ptr(dest as *mut u64).store((src as *const u64).read_unaligned(), Ordering::SeqCst);
            }
            _ => {
                lock();
                core::ptr::copy_nonoverlapping(src, dest, size);
                unlock();
            }
        }
    }
}
