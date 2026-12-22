//! CFAllocator (`<CoreFoundation/CFBase.h>`): the standard allocators and
//! allocators made from a `CFAllocatorContext`.

use crate::base::{self, CFIndex, Header, Ref, Shared, id};
use core::ffi::c_void;

type RetainFn = Option<unsafe extern "C" fn(*const c_void) -> *const c_void>;
type ReleaseFn = Option<unsafe extern "C" fn(*const c_void)>;
type DescFn = Option<unsafe extern "C" fn(*const c_void) -> Ref>;
type AllocFn = Option<unsafe extern "C" fn(CFIndex, u64, *mut c_void) -> *mut c_void>;
type ReallocFn = Option<unsafe extern "C" fn(*mut c_void, CFIndex, u64, *mut c_void) -> *mut c_void>;
type DeallocFn = Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>;
type SizeFn = Option<unsafe extern "C" fn(CFIndex, u64, *mut c_void) -> CFIndex>;

/// `CFAllocatorContext` (`<CoreFoundation/CFBase.h>`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Context {
    pub version: CFIndex,
    pub info: *mut c_void,
    pub retain: RetainFn,
    pub release: ReleaseFn,
    pub copy_description: DescFn,
    pub allocate: AllocFn,
    pub reallocate: ReallocFn,
    pub deallocate: DeallocFn,
    pub preferred_size: SizeFn,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// malloc and free (`kCFAllocatorSystemDefault`, `kCFAllocatorMalloc`,
    /// `kCFAllocatorMallocZone`).
    Malloc,
    /// Allocates nothing, frees nothing (`kCFAllocatorNull`).
    Null,
    /// The marker `kCFAllocatorUseContext`.
    UseContext,
    Custom,
}

type AllocTypedFn = Option<unsafe extern "C" fn(CFIndex, u64, *mut c_void, u64) -> *mut c_void>;
type ReallocTypedFn = Option<unsafe extern "C" fn(*mut c_void, CFIndex, u64, *mut c_void, u64) -> *mut c_void>;

/// Embedded `malloc_zone_t` prefix (bytes `+0..+128`) of Darwin's immortal
/// `struct __CFAllocator` (`kCFAllocatorSystemDefault`, etc.).
///
/// Bytes `+0..+16` hold CoreFoundation's `isa` + `info` (with `IMMORTAL` set,
/// so `base.rs` never accesses `Header::{rc, alloc}` on these static objects).
/// Bytes `+16..+128` hold the standard `malloc_zone_t` v6 callbacks.
#[repr(C)]
struct CfZonePrefix {
    isa: *const base::Class,
    info: u64,
    size: unsafe extern "C" fn(*mut c_void, *const c_void) -> usize,
    malloc: unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void,
    calloc: unsafe extern "C" fn(*mut c_void, usize, usize) -> *mut c_void,
    valloc: unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void,
    free: unsafe extern "C" fn(*mut c_void, *mut c_void),
    realloc: unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void,
    destroy: unsafe extern "C" fn(*mut c_void),
    zone_name: *const u8,
    batch_malloc: *const c_void,
    batch_free: *const c_void,
    introspect: *const c_void,
    version: usize,
    memalign: *const c_void,
    free_definite_size: *const c_void,
}

/// Leading 128 bytes of [`Allocator`]: immortal singletons use `zone` (exact
/// Darwin `malloc_zone_t` v6 prefix); dynamically created allocators from
/// `CFAllocatorCreate` use `header` (`base::Header` for refcounting).
#[repr(C)]
union AllocatorHead {
    header: core::mem::ManuallyDrop<Header>,
    zone: core::mem::ManuallyDrop<CfZonePrefix>,
}

/// Layout matches Darwin `struct __CFAllocator`:
/// - `+0..+128`: `CFRuntimeBase` (`isa`, `info`) + embedded `malloc_zone_t` v6
/// - `+128`: `_allocator` (self pointer for `kCFAllocatorSystemDefault`)
/// - `+136..+208`: `CFAllocatorContext` (`allocate` +176, `reallocate` +184, `deallocate` +192)
/// - `+208..+224`: `allocate_typed` (+208), `reallocate_typed` (+216)
#[repr(C)]
pub struct Allocator {
    head: AllocatorHead,
    parent: Ref,
    ctx: Context,
    allocate_typed: AllocTypedFn,
    reallocate_typed: ReallocTypedFn,
    kind: Kind,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(core::mem::offset_of!(Allocator, parent) == 128);
    assert!(core::mem::offset_of!(Allocator, ctx) == 136);
    assert!(core::mem::offset_of!(Allocator, allocate_typed) == 208);
    assert!(core::mem::offset_of!(Allocator, reallocate_typed) == 216);
};

// SAFETY: the static allocators live in writable `__DATA` (`Global`).
unsafe impl Sync for Allocator {}

unsafe extern "C" fn cf_zone_size(_zone: *mut c_void, _ptr: *const c_void) -> usize {
    0
}

unsafe extern "C" fn cf_zone_malloc(zone: *mut c_void, size: usize) -> *mut c_void {
    allocate(zone as Ref, size)
}

unsafe extern "C" fn cf_zone_calloc(zone: *mut c_void, num: usize, size: usize) -> *mut c_void {
    let Some(total) = num.checked_mul(size) else {
        return core::ptr::null_mut();
    };
    let p = allocate(zone as Ref, total);
    if !p.is_null() && total > 0 {
        // SAFETY: `p` is freshly allocated with at least `total` bytes.
        unsafe { core::ptr::write_bytes(p.cast::<u8>(), 0, total) };
    }
    p
}

unsafe extern "C" fn cf_zone_valloc(zone: *mut c_void, size: usize) -> *mut c_void {
    allocate(zone as Ref, size)
}

unsafe extern "C" fn cf_zone_free(zone: *mut c_void, ptr: *mut c_void) {
    deallocate(zone as Ref, ptr);
}

unsafe extern "C" fn cf_zone_realloc(zone: *mut c_void, ptr: *mut c_void, size: usize) -> *mut c_void {
    reallocate(zone as Ref, ptr, size)
}

unsafe extern "C" fn cf_zone_destroy(_zone: *mut c_void) {}

static CF_ZONE_NAME: &[u8] = b"kCFAllocatorSystemDefault\0";
static CF_ZONE_INTROSPECT: [usize; 17] = [0; 17];

unsafe extern "C" fn sys_allocate(size: CFIndex, _hint: u64, _info: *mut c_void) -> *mut c_void {
    if size <= 0 {
        return core::ptr::null_mut();
    }
    // SAFETY: plain C malloc call.
    unsafe { crate::sys::malloc(size as usize) }
}

unsafe extern "C" fn sys_reallocate(ptr: *mut c_void, newsize: CFIndex, _hint: u64, _info: *mut c_void) -> *mut c_void {
    if newsize <= 0 {
        if !ptr.is_null() {
            // SAFETY: `ptr` came from malloc.
            unsafe { crate::sys::free(ptr) };
        }
        return core::ptr::null_mut();
    }
    // SAFETY: `ptr` is null or came from malloc.
    unsafe { crate::sys::realloc(ptr, newsize as usize) }
}

unsafe extern "C" fn sys_deallocate(ptr: *mut c_void, _info: *mut c_void) {
    if !ptr.is_null() {
        // SAFETY: `ptr` came from malloc.
        unsafe { crate::sys::free(ptr) };
    }
}

unsafe extern "C" fn sys_allocate_typed(size: CFIndex, hint: u64, info: *mut c_void, _type_id: u64) -> *mut c_void {
    // SAFETY: delegates to `sys_allocate`.
    unsafe { sys_allocate(size, hint, info) }
}

unsafe extern "C" fn sys_reallocate_typed(
    ptr: *mut c_void,
    newsize: CFIndex,
    hint: u64,
    info: *mut c_void,
    _type_id: u64,
) -> *mut c_void {
    // SAFETY: delegates to `sys_reallocate`.
    unsafe { sys_reallocate(ptr, newsize, hint, info) }
}

/// Non-null sentinel for `kCFAllocatorSystemDefault`'s `CFAllocatorContext.info`
/// (real macOS exposes a non-NULL `info` and NULL `preferredSize`).
static SYSTEM_DEFAULT_INFO: u8 = 0;

const SYS_CONTEXT: Context = Context {
    version: 0,
    info: (&raw const SYSTEM_DEFAULT_INFO).cast_mut().cast(),
    retain: None,
    release: None,
    copy_description: None,
    allocate: Some(sys_allocate),
    reallocate: Some(sys_reallocate),
    deallocate: Some(sys_deallocate),
    preferred_size: None,
};

const NO_CONTEXT: Context = Context {
    version: 0,
    info: core::ptr::null_mut(),
    retain: None,
    release: None,
    copy_description: None,
    allocate: None,
    reallocate: None,
    deallocate: None,
    preferred_size: None,
};

const fn standard(kind: Kind, parent: Ref, ctx: Context, typed: bool) -> Allocator {
    Allocator {
        head: AllocatorHead {
            zone: core::mem::ManuallyDrop::new(CfZonePrefix {
                isa: &raw const base::ALLOCATOR_CLASS,
                info: id::ALLOCATOR as u64 | base::IMMORTAL,
                size: cf_zone_size,
                malloc: cf_zone_malloc,
                calloc: cf_zone_calloc,
                valloc: cf_zone_valloc,
                free: cf_zone_free,
                realloc: cf_zone_realloc,
                destroy: cf_zone_destroy,
                zone_name: CF_ZONE_NAME.as_ptr(),
                batch_malloc: core::ptr::null(),
                batch_free: core::ptr::null(),
                introspect: (&raw const CF_ZONE_INTROSPECT).cast(),
                version: 6,
                memalign: core::ptr::null(),
                free_definite_size: core::ptr::null(),
            }),
        },
        parent,
        ctx,
        allocate_typed: if typed { Some(sys_allocate_typed) } else { None },
        reallocate_typed: if typed { Some(sys_reallocate_typed) } else { None },
        kind,
    }
}

static SYSTEM_DEFAULT: crate::Global<Allocator> =
    crate::Global::new(standard(Kind::Malloc, SYSTEM_DEFAULT.as_ptr().cast(), SYS_CONTEXT, true));
static MALLOC: crate::Global<Allocator> =
    crate::Global::new(standard(Kind::Malloc, SYSTEM_DEFAULT.as_ptr().cast(), SYS_CONTEXT, true));
static MALLOC_ZONE: crate::Global<Allocator> =
    crate::Global::new(standard(Kind::Malloc, SYSTEM_DEFAULT.as_ptr().cast(), SYS_CONTEXT, true));
static NULL: Allocator = standard(Kind::Null, SYSTEM_DEFAULT.as_ptr().cast(), NO_CONTEXT, false);
static USE_CONTEXT: Allocator = standard(Kind::UseContext, SYSTEM_DEFAULT.as_ptr().cast(), NO_CONTEXT, false);

#[unsafe(no_mangle)]
pub static kCFAllocatorDefault: Shared<c_void> = Shared(core::ptr::null());
#[unsafe(no_mangle)]
pub static kCFAllocatorSystemDefault: Shared<Allocator> = Shared(SYSTEM_DEFAULT.as_ptr());
#[unsafe(no_mangle)]
pub static kCFAllocatorMalloc: Shared<Allocator> = Shared(MALLOC.as_ptr());
#[unsafe(no_mangle)]
pub static kCFAllocatorMallocZone: Shared<Allocator> = Shared(MALLOC_ZONE.as_ptr());
#[unsafe(no_mangle)]
pub static kCFAllocatorNull: Shared<Allocator> = Shared(&NULL);
#[unsafe(no_mangle)]
pub static kCFAllocatorUseContext: Shared<Allocator> = Shared(&USE_CONTEXT);

static DEFAULT: crate::Global<Ref> = crate::Global::new(core::ptr::null());

pub fn system_default() -> Ref {
    SYSTEM_DEFAULT.as_ptr() as Ref
}

pub fn null_allocator() -> Ref {
    &NULL as *const Allocator as Ref
}

/// The allocator `a` stands for: null is the current default.
pub fn resolve(a: Ref) -> Ref {
    if !a.is_null() {
        return a;
    }
    // SAFETY: one thread (v0).
    let d = unsafe { *DEFAULT.get() };
    if d.is_null() { system_default() } else { d }
}

fn get<'a>(a: Ref) -> &'a Allocator {
    // SAFETY: an allocator object (the API's contract).
    unsafe { &*(resolve(a) as *const Allocator) }
}

/// What an object keeps of its allocator: null for the standard ones,
/// otherwise the allocator, retained.
pub fn retain_for_object(a: Ref) -> Ref {
    let al = get(a);
    if al.kind == Kind::Custom {
        base::retain(a);
        a
    } else {
        core::ptr::null()
    }
}

pub fn release_for_object(a: Ref) {
    if !a.is_null() {
        base::release(a);
    }
}

pub fn allocate(a: Ref, size: usize) -> *mut c_void {
    let al = get(a);
    match al.kind {
        Kind::Null => core::ptr::null_mut(),
        Kind::Malloc | Kind::UseContext => match al.ctx.allocate {
            // SAFETY: invoke context's `allocate` callback (supports runtime hooks).
            Some(f) => unsafe { f(size.max(1) as CFIndex, 0, al.ctx.info) },
            // SAFETY: plain C call fallback.
            None => unsafe { crate::sys::malloc(size.max(1)) },
        },
        // SAFETY: the context's function, as the program gave it.
        Kind::Custom => match al.ctx.allocate {
            Some(f) => unsafe { f(size as CFIndex, 0, al.ctx.info) },
            None => core::ptr::null_mut(),
        },
    }
}

pub fn deallocate(a: Ref, p: *mut c_void) {
    if p.is_null() {
        return;
    }
    let al = get(a);
    match al.kind {
        Kind::Null => {}
        Kind::Malloc | Kind::UseContext => match al.ctx.deallocate {
            // SAFETY: invoke context's `deallocate` callback.
            Some(f) => unsafe { f(p, al.ctx.info) },
            // SAFETY: `p` came from malloc.
            None => unsafe { crate::sys::free(p) },
        },
        Kind::Custom => {
            if let Some(f) = al.ctx.deallocate {
                // SAFETY: the context's function with memory it gave.
                unsafe { f(p, al.ctx.info) }
            }
        }
    }
}

pub fn reallocate(a: Ref, p: *mut c_void, size: usize) -> *mut c_void {
    let al = get(a);
    match al.kind {
        Kind::Null => core::ptr::null_mut(),
        Kind::Malloc | Kind::UseContext => match al.ctx.reallocate {
            // SAFETY: invoke context's `reallocate` callback.
            Some(f) => unsafe { f(p, size.max(1) as CFIndex, 0, al.ctx.info) },
            // SAFETY: `p` is null or came from malloc.
            None => unsafe { crate::sys::realloc(p, size.max(1)) },
        },
        // SAFETY: the context's function.
        Kind::Custom => match (p.is_null(), al.ctx.reallocate) {
            (true, _) => allocate(a, size),
            (false, Some(f)) => unsafe { f(p, size as CFIndex, 0, al.ctx.info) },
            (false, None) => core::ptr::null_mut(),
        },
    }
}

/// # Safety
/// The count of the allocator object reached zero.
pub unsafe fn destroy(cf: Ref) {
    // SAFETY: an allocator made by CFAllocatorCreate.
    let al = unsafe { &*(cf as *const Allocator) };
    if let Some(r) = al.ctx.release {
        // SAFETY: the context's function with its own info.
        unsafe { r(al.ctx.info) };
    }
    // SAFETY: `cf` starts with `{ isa, info }` regardless of `AllocatorHead` variant.
    if unsafe { base::header(cf) }.info & base::IMMORTAL != 0 {
        return;
    }
    // SAFETY: made by `base::make` with the system allocator.
    unsafe { base::destroy::<Allocator>(cf) }
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAllocatorGetTypeID() -> usize {
    id::ALLOCATOR
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAllocatorGetDefault() -> Ref {
    let r = resolve(core::ptr::null());
    crate::flight::record(b"CFAllocatorGetDefault\0", 0, 0, 0, r as u64);
    r
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAllocatorSetDefault(a: Ref) {
    crate::flight::record(b"CFAllocatorSetDefault\0", a as u64, 0, 0, 0);
    if a.is_null() {
        return;
    }
    base::retain(a);
    // SAFETY: one thread (v0).
    unsafe { *DEFAULT.get() = a };
}

/// # Safety
/// `ctx` points to a `CFAllocatorContext`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn CFAllocatorCreate(alloc: Ref, ctx: *const Context) -> Ref {
    if ctx.is_null() {
        return core::ptr::null();
    }
    // SAFETY: the caller's contract.
    let mut c = unsafe { *ctx };
    if let Some(r) = c.retain {
        // SAFETY: the context's own function.
        c.info = unsafe { r(c.info) } as *mut c_void;
    }
    let from = if alloc == (&USE_CONTEXT as *const Allocator as Ref) { system_default() } else { alloc };
    let r = base::make(from, id::ALLOCATOR, false, |h| Allocator {
        head: AllocatorHead { header: core::mem::ManuallyDrop::new(h) },
        parent: from,
        ctx: c,
        allocate_typed: None,
        reallocate_typed: None,
        kind: Kind::Custom,
    }) as Ref;
    crate::flight::record(b"CFAllocatorCreate\0", alloc as u64, c.info as u64, 0, r as u64);
    r
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAllocatorAllocate(a: Ref, size: CFIndex, _hint: u64) -> *mut c_void {
    if size <= 0 {
        return core::ptr::null_mut();
    }
    allocate(resolve(a), size as usize)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAllocatorReallocate(a: Ref, p: *mut c_void, size: CFIndex, _hint: u64) -> *mut c_void {
    let a = resolve(a);
    if size <= 0 {
        deallocate(a, p);
        return core::ptr::null_mut();
    }
    reallocate(a, p, size as usize)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAllocatorDeallocate(a: Ref, p: *mut c_void) {
    deallocate(resolve(a), p)
}

#[unsafe(no_mangle)]
pub extern "C" fn CFAllocatorGetPreferredSizeForSize(a: Ref, size: CFIndex, hint: u64) -> CFIndex {
    let al = get(a);
    match al.ctx.preferred_size {
        // SAFETY: the context's function.
        Some(f) if al.kind == Kind::Custom => unsafe { f(size, hint, al.ctx.info) },
        _ => size,
    }
}

/// # Safety
/// `ctx` points to a `CFAllocatorContext` to fill.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn CFAllocatorGetContext(a: Ref, ctx: *mut Context) {
    let al = get(a);
    crate::flight::record(
        b"CFAllocatorGetContext\0",
        a as u64,
        al.ctx.info as u64,
        al.ctx.allocate.map_or(0, |f| f as usize as u64),
        0,
    );
    if !ctx.is_null() {
        // SAFETY: the caller's contract.
        unsafe { *ctx = al.ctx };
    }
}
