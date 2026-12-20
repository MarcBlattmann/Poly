//! Poly's own `/usr/lib/libresolv.9.dylib`: thin Mach-O dylib shim over
//! `poly_mac_syslibs::resolv`.

#![no_std]
#![allow(non_snake_case)]

extern crate alloc;

use alloc::collections::BTreeMap;
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ffi::{c_int, c_void};
use poly_mac_syslibs::resolv::{ResSockaddrUnion, ResState};

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
}

struct Malloc;

// SAFETY: delegates to libSystem's 16-byte-aligned C allocator.
unsafe impl GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > 16 {
            return core::ptr::null_mut();
        }
        // SAFETY: plain C allocation.
        unsafe { malloc(layout.size().max(1)).cast() }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        // SAFETY: `ptr` came from malloc/realloc.
        unsafe { free(ptr.cast()) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if layout.align() > 16 {
            return core::ptr::null_mut();
        }
        // SAFETY: `ptr` came from malloc/realloc.
        unsafe { realloc(ptr.cast(), new_size.max(1)).cast() }
    }
}

#[global_allocator]
static ALLOC: Malloc = Malloc;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    let msg = b"libresolv[poly]: internal error\n";
    // SAFETY: static buffer write to stderr followed by abort.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

struct Global<T>(UnsafeCell<T>);
// SAFETY: single-threaded v0 runtime.
unsafe impl<T> Sync for Global<T> {}
impl<T> Global<T> {
    const fn new(v: T) -> Self {
        Self(UnsafeCell::new(v))
    }
    #[allow(clippy::mut_from_ref)]
    fn get(&self) -> &mut T {
        // SAFETY: single-threaded v0 runtime.
        unsafe { &mut *self.0.get() }
    }
}

static STATES: Global<BTreeMap<usize, ResState>> = Global::new(BTreeMap::new());

#[unsafe(no_mangle)]
pub extern "C" fn res_9_ninit(statp: *mut c_void) -> c_int {
    if statp.is_null() {
        return -1;
    }
    STATES.get().insert(statp as usize, ResState::new());
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn res_9_ndestroy(statp: *mut c_void) {
    if statp.is_null() {
        return;
    }
    if let Some(st) = STATES.get().get_mut(&(statp as usize)) {
        st.destroy();
    }
    STATES.get().remove(&(statp as usize));
}

#[unsafe(no_mangle)]
pub extern "C" fn res_9_getservers(statp: *mut c_void, set: *mut ResSockaddrUnion, cnt: c_int) -> c_int {
    if statp.is_null() || set.is_null() || cnt <= 0 {
        return 0;
    }
    let map = STATES.get();
    let Some(st) = map.get(&(statp as usize)) else {
        return 0;
    };
    // SAFETY: caller provides `cnt` writable `res_9_sockaddr_union` entries.
    let out = unsafe { core::slice::from_raw_parts_mut(set, cnt as usize) };
    st.get_servers(out) as c_int
}
