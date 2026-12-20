//! Clang Blocks runtime logic (`libsystem_blocks.dylib`), following the
//! public Clang Block Implementation Specification:
//! <https://clang.llvm.org/docs/Block-ABI-Apple.html>.
//!
//! Kept in `poly-libsystem` so stack-to-heap promotion, reference counting,
//! copy/dispose helpers, `__block` byref forwarding and descriptor queries
//! are unit-tested on the host before linking into `libsystem_blocks.dylib`.

use core::ffi::c_void;
use core::sync::atomic::{AtomicI32, Ordering};

// Block literal flags (Clang Block ABI Specification).
pub const BLOCK_DEALLOCATING: i32 = 0x0001;
pub const BLOCK_REFCOUNT_MASK: i32 = 0xfffe;
pub const BLOCK_NEEDS_FREE: i32 = 1 << 24;
pub const BLOCK_HAS_COPY_DISPOSE: i32 = 1 << 25;
pub const BLOCK_HAS_CTOR: i32 = 1 << 26;
pub const BLOCK_IS_GC: i32 = 1 << 27;
pub const BLOCK_IS_GLOBAL: i32 = 1 << 28;
pub const BLOCK_USE_STRET: i32 = 1 << 29;
pub const BLOCK_HAS_SIGNATURE: i32 = 1 << 30;
pub const BLOCK_HAS_EXTENDED_LAYOUT: i32 = 1 << 31;

// `_Block_object_assign` / `_Block_object_dispose` field flags.
pub const BLOCK_FIELD_IS_OBJECT: i32 = 3;
pub const BLOCK_FIELD_IS_BLOCK: i32 = 7;
pub const BLOCK_FIELD_IS_BYREF: i32 = 8;
pub const BLOCK_FIELD_IS_WEAK: i32 = 16;
pub const BLOCK_BYREF_CALLER: i32 = 128;

// `Block_byref` flags.
pub const BLOCK_BYREF_NEEDS_FREE: i32 = 1 << 24;
pub const BLOCK_BYREF_HAS_COPY_DISPOSE: i32 = 1 << 25;

/// Header of every Clang block literal (`struct Block_layout`).
#[repr(C)]
#[derive(Debug)]
pub struct BlockLayout {
    pub isa: *const c_void,
    pub flags: AtomicI32,
    pub reserved: i32,
    pub invoke: Option<unsafe extern "C" fn(*mut c_void)>,
    pub descriptor: *const BlockDescriptor1,
}

/// Base descriptor present on every block (`struct Block_descriptor_1`).
#[repr(C)]
#[derive(Debug)]
pub struct BlockDescriptor1 {
    pub reserved: usize,
    pub size: usize,
}

/// Optional copy/dispose descriptor immediately after [`BlockDescriptor1`]
/// when `BLOCK_HAS_COPY_DISPOSE` is set.
#[repr(C)]
#[derive(Debug)]
pub struct BlockDescriptor2 {
    pub copy: Option<unsafe extern "C" fn(*mut c_void, *const c_void)>,
    pub dispose: Option<unsafe extern "C" fn(*const c_void)>,
}

/// Optional signature/layout descriptor after [`BlockDescriptor2`] (or
/// [`BlockDescriptor1`] when `BLOCK_HAS_COPY_DISPOSE` is clear) when
/// `BLOCK_HAS_SIGNATURE` is set.
#[repr(C)]
#[derive(Debug)]
pub struct BlockDescriptor3 {
    pub signature: *const u8,
    pub layout: *const u8,
}

/// Header of a `__block` variable (`struct Block_byref`).
#[repr(C)]
#[derive(Debug)]
pub struct BlockByref {
    pub isa: *const c_void,
    pub forwarding: *mut BlockByref,
    pub flags: AtomicI32,
    pub size: u32,
}

/// Optional copy/dispose helpers immediately after [`BlockByref`] when
/// `BLOCK_BYREF_HAS_COPY_DISPOSE` is set.
#[repr(C)]
#[derive(Debug)]
pub struct BlockByref2 {
    pub byref_keep: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    pub byref_destroy: Option<unsafe extern "C" fn(*mut c_void)>,
}

/// Platform hooks supplied by `libsystem_blocks.dylib` (or a host test).
pub trait BlockRuntime {
    /// Allocate `size` bytes (16-byte aligned), or null on OOM.
    fn alloc(&self, size: usize) -> *mut u8;
    /// Free a pointer returned by [`Self::alloc`].
    ///
    /// # Safety
    /// `ptr` must have been allocated by [`Self::alloc`] and not yet freed.
    unsafe fn free(&self, ptr: *mut u8);
    /// The isa pointer installed on heap-copied blocks (`&_NSConcreteMallocBlock`).
    fn malloc_block_isa(&self) -> *const c_void;
    /// Retain a captured Objective-C object (if `libobjc` is wired).
    fn retain_object(&self, _obj: *const c_void) {}
    /// Release a captured Objective-C object (if `libobjc` is wired).
    fn release_object(&self, _obj: *const c_void) {}
}

/// Size of `block` from its descriptor, or 0 for null.
///
/// # Safety
/// `block` must be null or a valid [`BlockLayout`].
pub unsafe fn block_size(block: *const c_void) -> usize {
    if block.is_null() {
        return 0;
    }
    // SAFETY: caller guarantees `block` is a valid `BlockLayout`.
    let desc = unsafe { (*(block as *const BlockLayout)).descriptor };
    if desc.is_null() {
        return 0;
    }
    // SAFETY: every valid block has a non-null `BlockDescriptor1`.
    unsafe { (*desc).size }
}

/// Pointer to the optional [`BlockDescriptor2`] if `BLOCK_HAS_COPY_DISPOSE` is set.
///
/// # Safety
/// `block` must be a valid [`BlockLayout`].
unsafe fn descriptor2(block: *const BlockLayout) -> Option<*const BlockDescriptor2> {
    // SAFETY: caller guarantees `block` is valid.
    let b = unsafe { &*block };
    if b.flags.load(Ordering::Relaxed) & BLOCK_HAS_COPY_DISPOSE == 0 || b.descriptor.is_null() {
        return None;
    }
    // SAFETY: ABI places `BlockDescriptor2` right after `BlockDescriptor1`.
    let ptr = unsafe { (b.descriptor as *const u8).add(core::mem::size_of::<BlockDescriptor1>()) };
    Some(ptr as *const BlockDescriptor2)
}

/// Pointer to the optional [`BlockDescriptor3`] if `BLOCK_HAS_SIGNATURE` is set.
///
/// # Safety
/// `block` must be a valid [`BlockLayout`].
unsafe fn descriptor3(block: *const BlockLayout) -> Option<*const BlockDescriptor3> {
    // SAFETY: caller guarantees `block` is valid.
    let b = unsafe { &*block };
    let flags = b.flags.load(Ordering::Relaxed);
    if flags & BLOCK_HAS_SIGNATURE == 0 || b.descriptor.is_null() {
        return None;
    }
    let mut off = core::mem::size_of::<BlockDescriptor1>();
    if flags & BLOCK_HAS_COPY_DISPOSE != 0 {
        off += core::mem::size_of::<BlockDescriptor2>();
    }
    // SAFETY: ABI places `BlockDescriptor3` immediately after descriptor 1 (and 2 if present).
    let ptr = unsafe { (b.descriptor as *const u8).add(off) };
    Some(ptr as *const BlockDescriptor3)
}

/// Whether `block` carries an ObjC type-encoding signature.
///
/// # Safety
/// `block` must be null or a valid [`BlockLayout`].
pub unsafe fn block_has_signature(block: *const c_void) -> bool {
    if block.is_null() {
        return false;
    }
    // SAFETY: caller guarantees `block` is valid.
    unsafe { (*(block as *const BlockLayout)).flags.load(Ordering::Relaxed) & BLOCK_HAS_SIGNATURE != 0 }
}

/// Whether `block` returns via struct-return (`stret`).
///
/// # Safety
/// `block` must be null or a valid [`BlockLayout`].
pub unsafe fn block_use_stret(block: *const c_void) -> bool {
    if block.is_null() {
        return false;
    }
    // SAFETY: caller guarantees `block` is valid.
    let flags = unsafe { (*(block as *const BlockLayout)).flags.load(Ordering::Relaxed) };
    (flags & BLOCK_HAS_SIGNATURE != 0) && (flags & BLOCK_USE_STRET != 0)
}

/// The block's signature C string, or null if absent.
///
/// # Safety
/// `block` must be null or a valid [`BlockLayout`].
pub unsafe fn block_signature(block: *const c_void) -> *const u8 {
    if block.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller guarantees `block` is valid.
    match unsafe { descriptor3(block as *const BlockLayout) } {
        // SAFETY: `descriptor3` verified `BLOCK_HAS_SIGNATURE`.
        Some(d) => unsafe { (*d).signature },
        None => core::ptr::null(),
    }
}

/// The block's layout pointer (extended or compact), or null if absent.
///
/// # Safety
/// `block` must be null or a valid [`BlockLayout`].
pub unsafe fn block_layout(block: *const c_void) -> *const u8 {
    if block.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller guarantees `block` is valid.
    let flags = unsafe { (*(block as *const BlockLayout)).flags.load(Ordering::Relaxed) };
    if flags & BLOCK_HAS_EXTENDED_LAYOUT == 0 {
        return core::ptr::null();
    }
    // SAFETY: caller guarantees `block` is valid.
    match unsafe { descriptor3(block as *const BlockLayout) } {
        // SAFETY: `descriptor3` verified `BLOCK_HAS_SIGNATURE`.
        Some(d) => unsafe { (*d).layout },
        None => core::ptr::null(),
    }
}

/// Whether `block` is currently deallocating.
///
/// # Safety
/// `block` must be null or a valid [`BlockLayout`].
pub unsafe fn block_is_deallocating(block: *const c_void) -> bool {
    if block.is_null() {
        return false;
    }
    // SAFETY: caller guarantees `block` is valid.
    unsafe { (*(block as *const BlockLayout)).flags.load(Ordering::Acquire) & BLOCK_DEALLOCATING != 0 }
}

/// Try to retain a heap block without resurrecting a deallocating one.
///
/// # Safety
/// `block` must be null or a valid [`BlockLayout`].
pub unsafe fn block_try_retain(block: *const c_void) -> bool {
    if block.is_null() {
        return false;
    }
    // SAFETY: caller guarantees `block` is valid.
    let b = unsafe { &*(block as *const BlockLayout) };
    loop {
        let cur = b.flags.load(Ordering::Acquire);
        if cur & BLOCK_DEALLOCATING != 0 {
            return false;
        }
        if cur & BLOCK_IS_GLOBAL != 0 || cur & BLOCK_NEEDS_FREE == 0 {
            return true;
        }
        if cur & BLOCK_REFCOUNT_MASK == BLOCK_REFCOUNT_MASK {
            return true;
        }
        if b.flags.compare_exchange_weak(cur, cur + 2, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            return true;
        }
    }
}

/// `_Block_copy`: promote a stack block to the heap, retain a heap block, or
/// return a global block unchanged.
///
/// # Safety
/// `arg` must be null or a valid [`BlockLayout`].
pub unsafe fn block_copy<R: BlockRuntime>(rt: &R, arg: *const c_void) -> *mut c_void {
    if arg.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: caller guarantees `arg` is a valid `BlockLayout`.
    let b = unsafe { &*(arg as *const BlockLayout) };
    let flags = b.flags.load(Ordering::Acquire);
    if flags & BLOCK_IS_GLOBAL != 0 {
        return arg as *mut c_void;
    }
    if flags & BLOCK_NEEDS_FREE != 0 {
        // Already on the heap: bump reference count by 2 unless saturated.
        let mut cur = flags;
        loop {
            if cur & BLOCK_REFCOUNT_MASK == BLOCK_REFCOUNT_MASK {
                break;
            }
            match b.flags.compare_exchange_weak(cur, cur + 2, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => break,
                Err(next) => cur = next,
            }
        }
        return arg as *mut c_void;
    }
    // Stack block: copy bytes into a fresh heap allocation.
    // SAFETY: valid block descriptor.
    let size = unsafe { block_size(arg) };
    if size < core::mem::size_of::<BlockLayout>() {
        return core::ptr::null_mut();
    }
    let dst = rt.alloc(size);
    if dst.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: `arg` has `size` readable bytes and `dst` has `size` fresh writable bytes.
    unsafe { core::ptr::copy_nonoverlapping(arg as *const u8, dst, size) };
    let new_block = dst as *mut BlockLayout;
    let new_flags = (flags & !(BLOCK_REFCOUNT_MASK | BLOCK_DEALLOCATING)) | BLOCK_NEEDS_FREE | 2;
    // SAFETY: `new_block` is our freshly allocated, uniquely owned heap copy.
    unsafe {
        (*new_block).isa = rt.malloc_block_isa();
        (*new_block).flags.store(new_flags, Ordering::Release);
    }
    // SAFETY: `arg` is a valid block layout.
    if let Some(d2) = unsafe { descriptor2(arg as *const BlockLayout) } {
        // SAFETY: `d2` is a valid `BlockDescriptor2`.
        if let Some(copy_helper) = unsafe { (*d2).copy } {
            // SAFETY: ABI copy helper copies captured objects/byrefs from `arg` into `dst`.
            unsafe { copy_helper(dst as *mut c_void, arg) };
        }
    }
    dst as *mut c_void
}

/// `_Block_release`: decrement refcount of a heap block and dispose/free at 0.
///
/// # Safety
/// `arg` must be null or a valid [`BlockLayout`].
pub unsafe fn block_release<R: BlockRuntime>(rt: &R, arg: *const c_void) {
    if arg.is_null() {
        return;
    }
    // SAFETY: caller guarantees `arg` is a valid `BlockLayout`.
    let b = unsafe { &*(arg as *const BlockLayout) };
    loop {
        let cur = b.flags.load(Ordering::Acquire);
        if cur & BLOCK_IS_GLOBAL != 0 || cur & BLOCK_NEEDS_FREE == 0 {
            return;
        }
        let rc = cur & BLOCK_REFCOUNT_MASK;
        if rc == BLOCK_REFCOUNT_MASK || rc == 0 {
            return;
        }
        if rc == 2 {
            // Last reference: transition to deallocating.
            let next = (cur & !BLOCK_REFCOUNT_MASK) | BLOCK_DEALLOCATING;
            if b.flags.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                // SAFETY: `arg` is uniquely owned now and still holds its descriptor.
                if let Some(d2) = unsafe { descriptor2(arg as *const BlockLayout) } {
                    // SAFETY: `d2` is a valid `BlockDescriptor2`.
                    if let Some(dispose_helper) = unsafe { (*d2).dispose } {
                        // SAFETY: ABI dispose helper releases captured resources.
                        unsafe { dispose_helper(arg) };
                    }
                }
                // SAFETY: `arg` was allocated by `rt.alloc`.
                unsafe { rt.free(arg as *mut u8) };
                return;
            }
        } else if b.flags.compare_exchange_weak(cur, cur - 2, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            return;
        }
    }
}

/// Promote or retain a `__block` byref variable.
///
/// # Safety
/// `dest` must be a valid writable pointer slot and `src` a valid [`BlockByref`].
unsafe fn byref_assign_copy<R: BlockRuntime>(rt: &R, dest: *mut *mut c_void, src: *mut BlockByref) {
    // Follow forwarding pointer in case the variable is already on the heap.
    // SAFETY: caller guarantees `src` is a valid `BlockByref`.
    let orig = unsafe { (*src).forwarding };
    // SAFETY: `orig` is the live `BlockByref`.
    let flags = unsafe { (*orig).flags.load(Ordering::Acquire) };
    if flags & BLOCK_BYREF_NEEDS_FREE != 0 {
        // Already heap-allocated: bump refcount by 2.
        let mut cur = flags;
        loop {
            if cur & BLOCK_REFCOUNT_MASK == BLOCK_REFCOUNT_MASK {
                break;
            }
            // SAFETY: `orig` is live.
            match unsafe { (*orig).flags.compare_exchange_weak(cur, cur + 2, Ordering::AcqRel, Ordering::Acquire) } {
                Ok(_) => break,
                Err(next) => cur = next,
            }
        }
        // SAFETY: `dest` is a writable pointer slot.
        unsafe { *dest = orig as *mut c_void };
        return;
    }

    // Stack byref: copy to heap, update both forwarding pointers.
    // SAFETY: `orig` is a valid `BlockByref`.
    let size = unsafe { (*orig).size } as usize;
    if size < core::mem::size_of::<BlockByref>() {
        // SAFETY: fallback to original pointer on malformed size.
        unsafe { *dest = orig as *mut c_void };
        return;
    }
    let copy_mem = rt.alloc(size);
    if copy_mem.is_null() {
        // SAFETY: `dest` is writable.
        unsafe { *dest = core::ptr::null_mut() };
        return;
    }
    // SAFETY: `orig` has `size` readable bytes and `copy_mem` has `size` writable bytes.
    unsafe { core::ptr::copy_nonoverlapping(orig as *const u8, copy_mem, size) };
    let copy = copy_mem as *mut BlockByref;
    // Count = 4 (2 for stack owner, 2 for the heap block referencing it).
    let copy_flags = (flags & !BLOCK_REFCOUNT_MASK) | BLOCK_BYREF_NEEDS_FREE | 4;
    // SAFETY: `copy` is uniquely owned; `orig` is the stack original whose forwarding we update.
    unsafe {
        (*copy).isa = core::ptr::null();
        (*copy).forwarding = copy;
        (*copy).flags.store(copy_flags, Ordering::Release);
        (*orig).forwarding = copy;
    }
    if flags & BLOCK_BYREF_HAS_COPY_DISPOSE != 0 {
        // SAFETY: ABI places `BlockByref2` right after `BlockByref`.
        let b2 = unsafe { (copy_mem.add(core::mem::size_of::<BlockByref>())) as *const BlockByref2 };
        // SAFETY: `b2` is within the allocated byref struct.
        if let Some(keep) = unsafe { (*b2).byref_keep } {
            // SAFETY: ABI byref keep helper copies inner captures from `orig` to `copy`.
            unsafe { keep(copy as *mut c_void, orig as *mut c_void) };
        }
    }
    // SAFETY: `dest` is writable.
    unsafe { *dest = copy as *mut c_void };
}

/// Release a `__block` byref variable when the stack frame or a heap block exits.
///
/// # Safety
/// `src` must be a valid [`BlockByref`].
unsafe fn byref_release<R: BlockRuntime>(rt: &R, src: *mut BlockByref) {
    // SAFETY: caller guarantees `src` is valid.
    let byref = unsafe { (*src).forwarding };
    // SAFETY: `byref` is the live `BlockByref`.
    let b = unsafe { &*byref };
    loop {
        let cur = b.flags.load(Ordering::Acquire);
        if cur & BLOCK_BYREF_NEEDS_FREE == 0 {
            return;
        }
        let rc = cur & BLOCK_REFCOUNT_MASK;
        if rc == 0 || rc == BLOCK_REFCOUNT_MASK {
            return;
        }
        if rc == 2 {
            let next = (cur & !BLOCK_REFCOUNT_MASK) | BLOCK_DEALLOCATING;
            if b.flags.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                if cur & BLOCK_BYREF_HAS_COPY_DISPOSE != 0 {
                    // SAFETY: ABI places `BlockByref2` right after `BlockByref`.
                    let b2 =
                        unsafe { (byref as *const u8).add(core::mem::size_of::<BlockByref>()) as *const BlockByref2 };
                    // SAFETY: `b2` is valid.
                    if let Some(destroy) = unsafe { (*b2).byref_destroy } {
                        // SAFETY: ABI byref destroy helper cleans up inner captures.
                        unsafe { destroy(byref as *mut c_void) };
                    }
                }
                // SAFETY: `byref` was allocated by `rt.alloc`.
                unsafe { rt.free(byref as *mut u8) };
                return;
            }
        } else if b.flags.compare_exchange_weak(cur, cur - 2, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            return;
        }
    }
}

/// `_Block_object_assign`: copy/retain a captured object, block, or `__block` variable.
///
/// # Safety
/// `dest_addr` must be a valid writable pointer slot and `object` valid for `flags`.
pub unsafe fn block_object_assign<R: BlockRuntime>(rt: &R, dest_addr: *mut c_void, object: *const c_void, flags: i32) {
    if dest_addr.is_null() {
        return;
    }
    let dest = dest_addr as *mut *mut c_void;
    let kind = flags & (BLOCK_FIELD_IS_OBJECT | BLOCK_FIELD_IS_BLOCK | BLOCK_FIELD_IS_BYREF | BLOCK_FIELD_IS_WEAK);
    if flags & BLOCK_FIELD_IS_BYREF != 0 {
        if object.is_null() {
            // SAFETY: `dest` is writable.
            unsafe { *dest = core::ptr::null_mut() };
        } else {
            // SAFETY: `object` is a `BlockByref` per `BLOCK_FIELD_IS_BYREF`.
            unsafe { byref_assign_copy(rt, dest, object as *mut BlockByref) };
        }
    } else if kind == BLOCK_FIELD_IS_BLOCK {
        // SAFETY: `object` is a block literal per `BLOCK_FIELD_IS_BLOCK`.
        let copied = unsafe { block_copy(rt, object) };
        // SAFETY: `dest` is writable.
        unsafe { *dest = copied };
    } else if kind == BLOCK_FIELD_IS_OBJECT {
        if flags & BLOCK_BYREF_CALLER == 0 && !object.is_null() {
            rt.retain_object(object);
        }
        // SAFETY: `dest` is writable.
        unsafe { *dest = object as *mut c_void };
    } else {
        // Weak or unknown: store raw pointer (v0 weak handling delegates to libobjc when present).
        // SAFETY: `dest` is writable.
        unsafe { *dest = object as *mut c_void };
    }
}

/// `_Block_object_dispose`: release a captured object, block, or `__block` variable.
///
/// # Safety
/// `object` must be null or valid for `flags`.
pub unsafe fn block_object_dispose<R: BlockRuntime>(rt: &R, object: *const c_void, flags: i32) {
    if object.is_null() {
        return;
    }
    let kind = flags & (BLOCK_FIELD_IS_OBJECT | BLOCK_FIELD_IS_BLOCK | BLOCK_FIELD_IS_BYREF | BLOCK_FIELD_IS_WEAK);
    if flags & BLOCK_FIELD_IS_BYREF != 0 {
        // SAFETY: `object` is a `BlockByref` per `BLOCK_FIELD_IS_BYREF`.
        unsafe { byref_release(rt, object as *mut BlockByref) };
    } else if kind == BLOCK_FIELD_IS_BLOCK {
        // SAFETY: `object` is a block literal per `BLOCK_FIELD_IS_BLOCK`.
        unsafe { block_release(rt, object) };
    } else if kind == BLOCK_FIELD_IS_OBJECT && flags & BLOCK_BYREF_CALLER == 0 {
        rt.release_object(object);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::BTreeMap;
    use core::cell::RefCell;
    use core::sync::atomic::AtomicUsize;

    struct HostRt {
        allocs: RefCell<BTreeMap<usize, alloc::vec::Vec<u8>>>,
        retains: AtomicUsize,
        releases: AtomicUsize,
    }

    static MALLOC_ISA: u64 = 0x1234_5678;

    impl HostRt {
        fn new() -> Self {
            Self { allocs: RefCell::new(BTreeMap::new()), retains: AtomicUsize::new(0), releases: AtomicUsize::new(0) }
        }
        fn live_allocs(&self) -> usize {
            self.allocs.borrow().len()
        }
    }

    impl BlockRuntime for HostRt {
        fn alloc(&self, size: usize) -> *mut u8 {
            let mut v = alloc::vec![0u8; size.max(1)];
            let p = v.as_mut_ptr();
            self.allocs.borrow_mut().insert(p as usize, v);
            p
        }
        unsafe fn free(&self, ptr: *mut u8) {
            assert!(self.allocs.borrow_mut().remove(&(ptr as usize)).is_some(), "double free or unknown ptr");
        }
        fn malloc_block_isa(&self) -> *const c_void {
            (&raw const MALLOC_ISA).cast()
        }
        fn retain_object(&self, _obj: *const c_void) {
            self.retains.fetch_add(1, Ordering::Relaxed);
        }
        fn release_object(&self, _obj: *const c_void) {
            self.releases.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[repr(C)]
    struct TestBlock {
        hdr: BlockLayout,
        captured: i64,
    }

    #[repr(C)]
    struct TestDescWithHelpers {
        d1: BlockDescriptor1,
        d2: BlockDescriptor2,
        d3: BlockDescriptor3,
    }

    static COPIES: AtomicUsize = AtomicUsize::new(0);
    static DISPOSES: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn helper_copy(_dst: *mut c_void, _src: *const c_void) {
        COPIES.fetch_add(1, Ordering::Relaxed);
    }
    unsafe extern "C" fn helper_dispose(_src: *const c_void) {
        DISPOSES.fetch_add(1, Ordering::Relaxed);
    }

    #[test]
    fn global_block_is_not_copied_or_freed() {
        let rt = HostRt::new();
        let desc = BlockDescriptor1 { reserved: 0, size: core::mem::size_of::<TestBlock>() };
        let b = TestBlock {
            hdr: BlockLayout {
                isa: core::ptr::null(),
                flags: AtomicI32::new(BLOCK_IS_GLOBAL),
                reserved: 0,
                invoke: None,
                descriptor: &desc,
            },
            captured: 99,
        };
        // SAFETY: valid local block literal.
        unsafe {
            let p = block_copy(&rt, (&raw const b).cast());
            assert_eq!(p as *const TestBlock, &raw const b);
            assert_eq!(rt.live_allocs(), 0);
            block_release(&rt, p);
            assert_eq!(rt.live_allocs(), 0);
            assert_eq!(block_size(p), core::mem::size_of::<TestBlock>());
        }
    }

    #[test]
    fn stack_block_promotes_and_refcounts_with_helpers() {
        let rt = HostRt::new();
        COPIES.store(0, Ordering::Relaxed);
        DISPOSES.store(0, Ordering::Relaxed);
        let sig = b"v8@?0\0";
        let desc = TestDescWithHelpers {
            d1: BlockDescriptor1 { reserved: 0, size: core::mem::size_of::<TestBlock>() },
            d2: BlockDescriptor2 { copy: Some(helper_copy), dispose: Some(helper_dispose) },
            d3: BlockDescriptor3 { signature: sig.as_ptr(), layout: core::ptr::null() },
        };
        let stack = TestBlock {
            hdr: BlockLayout {
                isa: core::ptr::null(),
                flags: AtomicI32::new(BLOCK_HAS_COPY_DISPOSE | BLOCK_HAS_SIGNATURE),
                reserved: 0,
                invoke: None,
                descriptor: &desc.d1,
            },
            captured: 42,
        };
        // SAFETY: valid local block literal.
        unsafe {
            let heap1 = block_copy(&rt, (&raw const stack).cast());
            assert!(!heap1.is_null());
            assert_ne!(heap1 as *const TestBlock, &raw const stack);
            assert_eq!((*(heap1 as *const TestBlock)).captured, 42);
            assert_eq!((*(heap1 as *const BlockLayout)).isa, rt.malloc_block_isa());
            assert_eq!(COPIES.load(Ordering::Relaxed), 1);
            assert_eq!(rt.live_allocs(), 1);
            assert!(block_has_signature(heap1));
            assert!(!block_use_stret(heap1));
            assert_eq!(block_signature(heap1), sig.as_ptr());

            // Second copy retains in-place without allocating.
            let heap2 = block_copy(&rt, heap1);
            assert_eq!(heap2, heap1);
            assert_eq!(rt.live_allocs(), 1);
            assert!(block_try_retain(heap1));

            block_release(&rt, heap2);
            assert_eq!(rt.live_allocs(), 1);
            block_release(&rt, heap1);
            assert_eq!(rt.live_allocs(), 1);
            assert_eq!(DISPOSES.load(Ordering::Relaxed), 0);

            // Final release runs dispose helper and frees.
            block_release(&rt, heap1);
            assert_eq!(DISPOSES.load(Ordering::Relaxed), 1);
            assert_eq!(rt.live_allocs(), 0);
        }
    }

    #[test]
    fn byref_promotes_and_updates_forwarding() {
        #[repr(C)]
        struct IntByref {
            hdr: BlockByref,
            value: i64,
        }
        let rt = HostRt::new();
        let mut stack = IntByref {
            hdr: BlockByref {
                isa: core::ptr::null(),
                forwarding: core::ptr::null_mut(),
                flags: AtomicI32::new(0),
                size: core::mem::size_of::<IntByref>() as u32,
            },
            value: 7,
        };
        stack.hdr.forwarding = &raw mut stack.hdr;
        let mut slot1: *mut c_void = core::ptr::null_mut();
        let mut slot2: *mut c_void = core::ptr::null_mut();

        // SAFETY: valid byref struct and pointer slots.
        unsafe {
            block_object_assign(&rt, (&raw mut slot1).cast(), (&raw const stack).cast(), BLOCK_FIELD_IS_BYREF);
            assert_eq!(rt.live_allocs(), 1);
            assert_eq!(stack.hdr.forwarding as *mut c_void, slot1);
            assert_eq!((*(slot1 as *const IntByref)).value, 7);

            // Second capture reuses the promoted heap copy.
            block_object_assign(&rt, (&raw mut slot2).cast(), (&raw const stack).cast(), BLOCK_FIELD_IS_BYREF);
            assert_eq!(slot2, slot1);
            assert_eq!(rt.live_allocs(), 1);

            // Release both captures, then stack frame exit releases the last ref.
            block_object_dispose(&rt, slot1, BLOCK_FIELD_IS_BYREF);
            assert_eq!(rt.live_allocs(), 1);
            block_object_dispose(&rt, slot2, BLOCK_FIELD_IS_BYREF);
            assert_eq!(rt.live_allocs(), 1);
            block_object_dispose(&rt, (&raw const stack).cast(), BLOCK_FIELD_IS_BYREF);
            assert_eq!(rt.live_allocs(), 0);
        }
    }

    #[test]
    fn object_assign_and_dispose_retains_and_releases() {
        let rt = HostRt::new();
        let dummy = 123u64;
        let mut slot: *mut c_void = core::ptr::null_mut();
        // SAFETY: valid pointer slot and dummy object pointer.
        unsafe {
            block_object_assign(&rt, (&raw mut slot).cast(), (&raw const dummy).cast(), BLOCK_FIELD_IS_OBJECT);
            assert_eq!(slot, (&raw const dummy) as *mut c_void);
            assert_eq!(rt.retains.load(Ordering::Relaxed), 1);
            block_object_dispose(&rt, slot, BLOCK_FIELD_IS_OBJECT);
            assert_eq!(rt.releases.load(Ordering::Relaxed), 1);
        }
    }
}
