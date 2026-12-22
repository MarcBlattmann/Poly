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

#[repr(transparent)]
struct Shared<T>(T);
// SAFETY: static Objective-C class metadata is immutable once loaded by dyld.
unsafe impl<T> Sync for Shared<T> {}

#[repr(C)]
struct ObjcClass {
    isa: *const ObjcClass,
    superclass: *const ObjcClass,
    cache: *const u64,
    vtable: usize,
    data: *const ObjcRo,
}

#[repr(C)]
struct ObjcRo {
    flags: u32,
    instance_start: u32,
    instance_size: u32,
    reserved: u32,
    ivar_layout: usize,
    name: *const u8,
    methods: *const u8,
    protocols: usize,
    ivars: usize,
    weak_ivar_layout: usize,
    properties: usize,
}

#[repr(C)]
struct ObjcMethod {
    name: *const u8,
    types: *const u8,
    imp: *const (),
}

#[repr(C)]
struct ObjcMethodList<const N: usize> {
    entsize: u32,
    count: u32,
    entries: [ObjcMethod; N],
}

static EMPTY_CACHE: u64 = 0;

extern "C" fn blk_initialize(_cls: u64, _cmd: u64) {}

extern "C" fn blk_copy(this: *const c_void, _cmd: u64) -> *mut c_void {
    // SAFETY: `this` is a valid Block object.
    unsafe { _Block_copy(this) }
}

extern "C" fn blk_copy_zone(this: *const c_void, _cmd: u64, _zone: *const c_void) -> *mut c_void {
    // SAFETY: `this` is a valid Block object.
    unsafe { _Block_copy(this) }
}

extern "C" fn blk_retain_noop(this: *mut c_void, _cmd: u64) -> *mut c_void {
    this
}

extern "C" fn blk_retain_malloc(this: *const c_void, _cmd: u64) -> *mut c_void {
    // SAFETY: `_Block_copy` increments the refcount of a malloc block and returns it.
    unsafe { _Block_copy(this) }
}

extern "C" fn blk_release(this: *const c_void, _cmd: u64) {
    // SAFETY: `_Block_release` safely ignores stack/global blocks and decrements malloc blocks.
    unsafe { _Block_release(this) }
}

extern "C" fn blk_autorelease(this: *mut c_void, _cmd: u64) -> *mut c_void {
    this
}

extern "C" fn blk_retain_count(_this: u64, _cmd: u64) -> usize {
    1
}

extern "C" fn blk_self(this: u64, _cmd: u64) -> u64 {
    this
}

extern "C" fn blk_class(this: *const u64, _cmd: u64) -> u64 {
    if this.is_null() {
        0
    } else {
        // SAFETY: first word of a Block object is its `isa` class pointer.
        unsafe { *this }
    }
}

extern "C" fn blk_is_equal(this: u64, _cmd: u64, other: u64) -> i8 {
    i8::from(this == other)
}

extern "C" fn blk_hash(this: u64, _cmd: u64) -> usize {
    this as usize
}

extern "C" fn blk_responds(_this: u64, _cmd: u64, _sel: u64) -> i8 {
    0
}

static BLOCK_CLS_METHODS: Shared<ObjcMethodList<1>> = Shared(ObjcMethodList {
    entsize: 24,
    count: 1,
    entries: [ObjcMethod {
        name: b"initialize\0".as_ptr(),
        types: b"v16@0:8\0".as_ptr(),
        imp: blk_initialize as *const (),
    }],
});

static BLOCK_NONHEAP_METHODS: Shared<ObjcMethodList<11>> = Shared(ObjcMethodList {
    entsize: 24,
    count: 11,
    entries: [
        ObjcMethod { name: b"copy\0".as_ptr(), types: b"@16@0:8\0".as_ptr(), imp: blk_copy as *const () },
        ObjcMethod {
            name: b"copyWithZone:\0".as_ptr(),
            types: b"@24@0:8^{_NSZone=}16\0".as_ptr(),
            imp: blk_copy_zone as *const (),
        },
        ObjcMethod { name: b"retain\0".as_ptr(), types: b"@16@0:8\0".as_ptr(), imp: blk_retain_noop as *const () },
        ObjcMethod { name: b"release\0".as_ptr(), types: b"v16@0:8\0".as_ptr(), imp: blk_release as *const () },
        ObjcMethod { name: b"autorelease\0".as_ptr(), types: b"@16@0:8\0".as_ptr(), imp: blk_autorelease as *const () },
        ObjcMethod {
            name: b"retainCount\0".as_ptr(),
            types: b"Q16@0:8\0".as_ptr(),
            imp: blk_retain_count as *const (),
        },
        ObjcMethod { name: b"self\0".as_ptr(), types: b"@16@0:8\0".as_ptr(), imp: blk_self as *const () },
        ObjcMethod { name: b"class\0".as_ptr(), types: b"#16@0:8\0".as_ptr(), imp: blk_class as *const () },
        ObjcMethod { name: b"isEqual:\0".as_ptr(), types: b"B24@0:8@16\0".as_ptr(), imp: blk_is_equal as *const () },
        ObjcMethod { name: b"hash\0".as_ptr(), types: b"Q16@0:8\0".as_ptr(), imp: blk_hash as *const () },
        ObjcMethod {
            name: b"respondsToSelector:\0".as_ptr(),
            types: b"B24@0:8:16\0".as_ptr(),
            imp: blk_responds as *const (),
        },
    ],
});

static BLOCK_MALLOC_METHODS: Shared<ObjcMethodList<11>> = Shared(ObjcMethodList {
    entsize: 24,
    count: 11,
    entries: [
        ObjcMethod { name: b"copy\0".as_ptr(), types: b"@16@0:8\0".as_ptr(), imp: blk_copy as *const () },
        ObjcMethod {
            name: b"copyWithZone:\0".as_ptr(),
            types: b"@24@0:8^{_NSZone=}16\0".as_ptr(),
            imp: blk_copy_zone as *const (),
        },
        ObjcMethod { name: b"retain\0".as_ptr(), types: b"@16@0:8\0".as_ptr(), imp: blk_retain_malloc as *const () },
        ObjcMethod { name: b"release\0".as_ptr(), types: b"v16@0:8\0".as_ptr(), imp: blk_release as *const () },
        ObjcMethod { name: b"autorelease\0".as_ptr(), types: b"@16@0:8\0".as_ptr(), imp: blk_autorelease as *const () },
        ObjcMethod {
            name: b"retainCount\0".as_ptr(),
            types: b"Q16@0:8\0".as_ptr(),
            imp: blk_retain_count as *const (),
        },
        ObjcMethod { name: b"self\0".as_ptr(), types: b"@16@0:8\0".as_ptr(), imp: blk_self as *const () },
        ObjcMethod { name: b"class\0".as_ptr(), types: b"#16@0:8\0".as_ptr(), imp: blk_class as *const () },
        ObjcMethod { name: b"isEqual:\0".as_ptr(), types: b"B24@0:8@16\0".as_ptr(), imp: blk_is_equal as *const () },
        ObjcMethod { name: b"hash\0".as_ptr(), types: b"Q16@0:8\0".as_ptr(), imp: blk_hash as *const () },
        ObjcMethod {
            name: b"respondsToSelector:\0".as_ptr(),
            types: b"B24@0:8:16\0".as_ptr(),
            imp: blk_responds as *const (),
        },
    ],
});

macro_rules! define_block_class {
    ($sym:ident, $meta:ident, $ro:ident, $mro:ident, $name:literal, $methods:ident) => {
        static $ro: Shared<ObjcRo> = Shared(ObjcRo {
            flags: 2,
            instance_start: 8,
            instance_size: 32,
            reserved: 0,
            ivar_layout: 0,
            name: concat!($name, "\0").as_ptr(),
            methods: (&raw const $methods.0).cast(),
            protocols: 0,
            ivars: 0,
            weak_ivar_layout: 0,
            properties: 0,
        });
        static $mro: Shared<ObjcRo> = Shared(ObjcRo {
            flags: 3,
            instance_start: 40,
            instance_size: 40,
            reserved: 0,
            ivar_layout: 0,
            name: concat!($name, "\0").as_ptr(),
            methods: (&raw const BLOCK_CLS_METHODS.0).cast(),
            protocols: 0,
            ivars: 0,
            weak_ivar_layout: 0,
            properties: 0,
        });
        static $meta: Shared<ObjcClass> = Shared(ObjcClass {
            isa: &raw const $meta.0,
            superclass: &raw const $sym.0,
            cache: &raw const EMPTY_CACHE,
            vtable: 0,
            data: &raw const $mro.0,
        });
        #[unsafe(no_mangle)]
        static $sym: Shared<ObjcClass> = Shared(ObjcClass {
            isa: &raw const $meta.0,
            superclass: core::ptr::null(),
            cache: &raw const EMPTY_CACHE,
            vtable: 0,
            data: &raw const $ro.0,
        });
    };
}

define_block_class!(
    _NSConcreteStackBlock,
    META_STACK_BLOCK,
    RO_STACK_BLOCK,
    MRO_STACK_BLOCK,
    "__NSStackBlock__",
    BLOCK_NONHEAP_METHODS
);
define_block_class!(
    _NSConcreteMallocBlock,
    META_MALLOC_BLOCK,
    RO_MALLOC_BLOCK,
    MRO_MALLOC_BLOCK,
    "__NSMallocBlock__",
    BLOCK_MALLOC_METHODS
);
define_block_class!(
    _NSConcreteAutoBlock,
    META_AUTO_BLOCK,
    RO_AUTO_BLOCK,
    MRO_AUTO_BLOCK,
    "__NSAutoBlock__",
    BLOCK_NONHEAP_METHODS
);
define_block_class!(
    _NSConcreteFinalizingBlock,
    META_FINALIZING_BLOCK,
    RO_FINALIZING_BLOCK,
    MRO_FINALIZING_BLOCK,
    "__NSFinalizingBlock__",
    BLOCK_NONHEAP_METHODS
);
define_block_class!(
    _NSConcreteGlobalBlock,
    META_GLOBAL_BLOCK,
    RO_GLOBAL_BLOCK,
    MRO_GLOBAL_BLOCK,
    "__NSGlobalBlock__",
    BLOCK_NONHEAP_METHODS
);
define_block_class!(
    _NSConcreteWeakBlockVariable,
    META_WEAK_BLOCK,
    RO_WEAK_BLOCK,
    MRO_WEAK_BLOCK,
    "__NSWeakBlockVariable__",
    BLOCK_NONHEAP_METHODS
);

#[used]
#[unsafe(link_section = "__DATA,__objc_classlist,regular,no_dead_strip")]
static BLOCK_CLASSLIST: Shared<[*const ObjcClass; 6]> = Shared([
    &raw const _NSConcreteStackBlock.0,
    &raw const _NSConcreteMallocBlock.0,
    &raw const _NSConcreteAutoBlock.0,
    &raw const _NSConcreteFinalizingBlock.0,
    &raw const _NSConcreteGlobalBlock.0,
    &raw const _NSConcreteWeakBlockVariable.0,
]);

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
