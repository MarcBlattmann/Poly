//! `libsystem_blocks.dylib`: Clang Blocks runtime (public Block ABI).
//!
//! All logic lives in [`poly_libsystem::blocks`]; this module exports the
//! C entry points and class symbols and wires them to `libsystem_malloc`.

use core::ffi::c_void;
use core::sync::atomic::{AtomicUsize, Ordering};
use poly_libsystem::blocks::{self, BlockRuntime};

unsafe extern "C" {
    fn malloc(size: usize) -> *mut u8;
    fn free(p: *mut u8);
}

/// Optional ObjC retain/release callbacks installed via `_Block_use_RR2`.
static OBJC_RETAIN: AtomicUsize = AtomicUsize::new(0);
static OBJC_RELEASE: AtomicUsize = AtomicUsize::new(0);

/// Class-sized placeholder for the compiler-referenced `_NSConcrete*Block`
/// symbols (room for an ObjC class structure if bridged later).
#[repr(C, align(8))]
struct BlockClass([usize; 32]);

#[unsafe(no_mangle)]
static _NSConcreteStackBlock: BlockClass = BlockClass([0; 32]);
#[unsafe(no_mangle)]
static _NSConcreteMallocBlock: BlockClass = BlockClass([0; 32]);
#[unsafe(no_mangle)]
static _NSConcreteAutoBlock: BlockClass = BlockClass([0; 32]);
#[unsafe(no_mangle)]
static _NSConcreteFinalizingBlock: BlockClass = BlockClass([0; 32]);
#[unsafe(no_mangle)]
static _NSConcreteGlobalBlock: BlockClass = BlockClass([0; 32]);
#[unsafe(no_mangle)]
static _NSConcreteWeakBlockVariable: BlockClass = BlockClass([0; 32]);

struct SysBlocks;

impl BlockRuntime for SysBlocks {
    fn alloc(&self, size: usize) -> *mut u8 {
        // SAFETY: plain C allocation from `libsystem_malloc`.
        unsafe { malloc(size.max(1)) }
    }
    unsafe fn free(&self, ptr: *mut u8) {
        // SAFETY: `ptr` came from `malloc`.
        unsafe { free(ptr) };
    }
    fn malloc_block_isa(&self) -> *const c_void {
        (&raw const _NSConcreteMallocBlock).cast()
    }
    fn retain_object(&self, obj: *const c_void) {
        let f = OBJC_RETAIN.load(Ordering::Acquire);
        if f != 0 {
            // SAFETY: callback installed by `_Block_use_RR2` has signature `extern "C" fn(*const c_void)`.
            let retain: extern "C" fn(*const c_void) = unsafe { core::mem::transmute(f) };
            retain(obj);
        }
    }
    fn release_object(&self, obj: *const c_void) {
        let f = OBJC_RELEASE.load(Ordering::Acquire);
        if f != 0 {
            // SAFETY: callback installed by `_Block_use_RR2` has signature `extern "C" fn(*const c_void)`.
            let release: extern "C" fn(*const c_void) = unsafe { core::mem::transmute(f) };
            release(obj);
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _Block_copy(arg: *const c_void) -> *mut c_void {
    // SAFETY: the C ABI contract of `_Block_copy`.
    unsafe { blocks::block_copy(&SysBlocks, arg) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _Block_release(arg: *const c_void) {
    // SAFETY: the C ABI contract of `_Block_release`.
    unsafe { blocks::block_release(&SysBlocks, arg) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _Block_object_assign(dest: *mut c_void, object: *const c_void, flags: i32) {
    // SAFETY: the C ABI contract of `_Block_object_assign`.
    unsafe { blocks::block_object_assign(&SysBlocks, dest, object, flags) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _Block_object_dispose(object: *const c_void, flags: i32) {
    // SAFETY: the C ABI contract of `_Block_object_dispose`.
    unsafe { blocks::block_object_dispose(&SysBlocks, object, flags) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn Block_size(block: *const c_void) -> usize {
    // SAFETY: the C ABI contract of `Block_size`.
    unsafe { blocks::block_size(block) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _Block_has_signature(block: *const c_void) -> bool {
    // SAFETY: the C ABI contract of `_Block_has_signature`.
    unsafe { blocks::block_has_signature(block) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _Block_signature(block: *const c_void) -> *const u8 {
    // SAFETY: the C ABI contract of `_Block_signature`.
    unsafe { blocks::block_signature(block) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _Block_layout(block: *const c_void) -> *const u8 {
    // SAFETY: the C ABI contract of `_Block_layout`.
    unsafe { blocks::block_layout(block) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _Block_extended_layout(block: *const c_void) -> *const u8 {
    // SAFETY: the C ABI contract of `_Block_extended_layout`.
    unsafe { blocks::block_layout(block) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _Block_use_stret(block: *const c_void) -> bool {
    // SAFETY: the C ABI contract of `_Block_use_stret`.
    unsafe { blocks::block_use_stret(block) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _Block_isDeallocating(block: *const c_void) -> bool {
    // SAFETY: the C ABI contract of `_Block_isDeallocating`.
    unsafe { blocks::block_is_deallocating(block) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _Block_tryRetain(block: *const c_void) -> bool {
    // SAFETY: the C ABI contract of `_Block_tryRetain`.
    unsafe { blocks::block_try_retain(block) }
}

/// Public Block ABI `struct Block_callbacks_RR`.
#[repr(C)]
struct BlockCallbacksRR {
    size: usize,
    retain: usize,
    release: usize,
    destruct_instance: usize,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _Block_use_RR2(callbacks: *const BlockCallbacksRR) {
    if callbacks.is_null() {
        return;
    }
    // SAFETY: caller passes a valid `Block_callbacks_RR`.
    let cb = unsafe { &*callbacks };
    if cb.size >= core::mem::size_of::<usize>() * 3 {
        OBJC_RETAIN.store(cb.retain, Ordering::Release);
        OBJC_RELEASE.store(cb.release, Ordering::Release);
    }
}
