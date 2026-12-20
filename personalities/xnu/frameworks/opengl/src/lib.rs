//! Poly's own `OpenGL.framework`: thin Mach-O dylib shim built for
//! `x86_64-apple-darwin` and linked via `rust-lld -flavor darwin` against
//! Poly's `libSystem`.
//!
//! Exports both symbols Chrome for macOS (x86_64) imports from
//! `/System/Library/Frameworks/OpenGL.framework/Versions/A/OpenGL`:
//! `CGLChoosePixelFormat` and `CGLReleasePixelFormat`.

#![no_std]
#![allow(non_snake_case)]

extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_void;
use poly_mac_metal::cgl::{CGL_BAD_ADDRESS, choose_pixel_format};

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn abort() -> !;
}

struct Malloc;

// SAFETY: libSystem's malloc/realloc/free satisfy GlobalAlloc for alignments <= 16.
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
    let msg = b"opengl[poly]: internal error\n";
    // SAFETY: static buffer written to stderr before aborting.
    unsafe {
        write(2, msg.as_ptr().cast(), msg.len());
        abort();
    }
}

/// `_CGLChoosePixelFormat(attribs, pix, npix)`.
///
/// Validates the 0-terminated `CGLPixelFormatAttribute` list and returns
/// `kCGLBadMatch` with `*pix = NULL` and `*npix = 0` (no hardware OpenGL
/// renderer is exposed in v0).
#[unsafe(no_mangle)]
pub extern "C" fn CGLChoosePixelFormat(attribs: *const i32, pix: *mut *mut c_void, npix: *mut i32) -> i32 {
    if !pix.is_null() {
        // SAFETY: caller supplied a valid out pointer for `CGLPixelFormatObj`.
        unsafe { *pix = core::ptr::null_mut() };
    }
    if !npix.is_null() {
        // SAFETY: caller supplied a valid out pointer for the renderer count.
        unsafe { *npix = 0 };
    }
    if pix.is_null() || npix.is_null() || attribs.is_null() {
        return CGL_BAD_ADDRESS;
    }

    // Bounded scan to the terminating 0 attribute (`kCGLPFANone`), skipping
    // the integer operand of value-bearing attributes so a 0 value does not
    // terminate parsing prematurely.
    const MAX_ATTRIBS: usize = 256;
    let mut len = 0;
    while len < MAX_ATTRIBS {
        // SAFETY: caller passes a 0-terminated attribute list (`OpenGL/OpenGL.h`).
        let v = unsafe { *attribs.add(len) };
        len += 1;
        if v == 0 {
            break;
        }
        if poly_mac_metal::cgl::attribute_takes_value(v) && len < MAX_ATTRIBS {
            len += 1;
        }
    }
    // SAFETY: `attribs` is valid for at least `len` elements up to the terminator.
    let slice = unsafe { core::slice::from_raw_parts(attribs, len) };
    let (err, count) = choose_pixel_format(Some(slice));
    // SAFETY: `npix` was checked non-null above.
    unsafe { *npix = count };
    err
}

/// `_CGLReleasePixelFormat(pix)`: no-op for null or synthetic handles in v0.
#[unsafe(no_mangle)]
pub extern "C" fn CGLReleasePixelFormat(_pix: *mut c_void) {}
