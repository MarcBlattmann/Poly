//! Poly's own `/usr/lib/libbz2.1.0.dylib`: thin Mach-O dylib shim over
//! `poly_mac_syslibs::bzip2`'s clean-room streaming bzip2 decompressor.

#![no_std]
#![allow(non_snake_case)]

extern crate alloc;

use alloc::boxed::Box;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::{c_int, c_uint, c_void};
use poly_mac_syslibs::bzip2::{BZ_OK, BZ_PARAM_ERROR, BZ_SEQUENCE_ERROR, Decompressor};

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
    let msg = b"libbz2[poly]: internal error\n";
    // SAFETY: static buffer write to stderr followed by abort.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

/// Public `<bzlib.h>` `bz_stream` ABI layout (x86_64).
#[repr(C)]
pub struct BzStream {
    pub next_in: *mut u8,
    pub avail_in: c_uint,
    pub total_in_lo32: c_uint,
    pub total_in_hi32: c_uint,
    pub next_out: *mut u8,
    pub avail_out: c_uint,
    pub total_out_lo32: c_uint,
    pub total_out_hi32: c_uint,
    pub state: *mut c_void,
    pub bzalloc: *const c_void,
    pub bzfree: *const c_void,
    pub opaque: *mut c_void,
}

#[unsafe(no_mangle)]
pub extern "C" fn BZ2_bzDecompressInit(strm: *mut BzStream, _verbosity: c_int, _small: c_int) -> c_int {
    if strm.is_null() {
        return BZ_PARAM_ERROR;
    }
    // SAFETY: caller provides a valid writable `bz_stream` pointer.
    let s = unsafe { &mut *strm };
    let dec = Box::new(Decompressor::new());
    s.state = Box::into_raw(dec).cast();
    s.total_in_lo32 = 0;
    s.total_in_hi32 = 0;
    s.total_out_lo32 = 0;
    s.total_out_hi32 = 0;
    BZ_OK
}

#[unsafe(no_mangle)]
pub extern "C" fn BZ2_bzDecompress(strm: *mut BzStream) -> c_int {
    if strm.is_null() {
        return BZ_PARAM_ERROR;
    }
    // SAFETY: caller provides a valid `bz_stream` initialized by `BZ2_bzDecompressInit`.
    let s = unsafe { &mut *strm };
    if s.state.is_null() {
        return BZ_SEQUENCE_ERROR;
    }
    if (s.avail_in > 0 && s.next_in.is_null()) || (s.avail_out > 0 && s.next_out.is_null()) {
        return BZ_PARAM_ERROR;
    }
    // SAFETY: `s.state` was allocated by `Box::into_raw` in `BZ2_bzDecompressInit`.
    let dec = unsafe { &mut *s.state.cast::<Decompressor>() };
    let in_slice = if s.avail_in == 0 {
        &[]
    } else {
        // SAFETY: `next_in` is valid for `avail_in` bytes per `<bzlib.h>`.
        unsafe { core::slice::from_raw_parts(s.next_in, s.avail_in as usize) }
    };
    let out_slice = if s.avail_out == 0 {
        &mut []
    } else {
        // SAFETY: `next_out` is valid and writable for `avail_out` bytes per `<bzlib.h>`.
        unsafe { core::slice::from_raw_parts_mut(s.next_out, s.avail_out as usize) }
    };
    let (rc, used, produced) = dec.decompress(in_slice, out_slice);
    // SAFETY: advancing within the caller-provided buffers by `used` / `produced`.
    unsafe {
        if used > 0 {
            s.next_in = s.next_in.add(used);
        }
        if produced > 0 {
            s.next_out = s.next_out.add(produced);
        }
    }
    s.avail_in -= used as c_uint;
    s.avail_out -= produced as c_uint;
    let total_in = (u64::from(s.total_in_hi32) << 32 | u64::from(s.total_in_lo32)).wrapping_add(used as u64);
    s.total_in_lo32 = total_in as u32;
    s.total_in_hi32 = (total_in >> 32) as u32;
    let total_out = (u64::from(s.total_out_hi32) << 32 | u64::from(s.total_out_lo32)).wrapping_add(produced as u64);
    s.total_out_lo32 = total_out as u32;
    s.total_out_hi32 = (total_out >> 32) as u32;
    rc
}

#[unsafe(no_mangle)]
pub extern "C" fn BZ2_bzDecompressEnd(strm: *mut BzStream) -> c_int {
    if strm.is_null() {
        return BZ_PARAM_ERROR;
    }
    // SAFETY: caller provides a valid `bz_stream` pointer.
    let s = unsafe { &mut *strm };
    if s.state.is_null() {
        return BZ_PARAM_ERROR;
    }
    // SAFETY: `s.state` was allocated by `Box::into_raw` in `BZ2_bzDecompressInit`.
    let _ = unsafe { Box::from_raw(s.state.cast::<Decompressor>()) };
    s.state = core::ptr::null_mut();
    BZ_OK
}
