//! Our `msvcp140_1.dll` (ADR 0199): the seven `std::pmr` memory-resource exports
//! (`_Aligned_get_default_resource.yaml`, `_Aligned_new_delete_resource.yaml`,
//! `null_memory_resource.yaml`).
//!
//! All decision logic lives in `poly_msvcp::pmr` (host-tested); this crate provides the static
//! `std::pmr::memory_resource` singletons, their 4-slot virtual tables (`dtor`, `do_allocate`,
//! `do_deallocate`, `do_is_equal`), and the thin CRT heap glue.

#![no_std]
#![allow(clippy::missing_safety_doc)]

poly_win32_rt::process_heap_allocator!();

use poly_msvcp::pmr::{self, AllocPlan, DefaultSlot, ResourceKind};

/// Marks this file as Poly's own copy (ADR 0199), matching `OWN_COPY_MARKER` in
/// `personalities/nt/src/layout/create.rs`.
static OWN_COPY_MARKER: &[u8] = b"Poly's own copy of a Visual C++ runtime DLL (ADR 0199)";

#[unsafe(no_mangle)]
pub extern "system" fn msvcp140_1_main(_module: *mut u8, _reason: u32, _reserved: *mut u8) -> i32 {
    core::hint::black_box(OWN_COPY_MARKER.as_ptr());
    1
}

#[cfg_attr(target_arch = "x86", link(name = "ucrtbase", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ucrtbase", kind = "raw-dylib"))]
unsafe extern "C" {
    fn malloc(size: usize) -> *mut u8;
    fn free(p: *mut u8);
    fn _aligned_malloc(size: usize, alignment: usize) -> *mut u8;
    fn _aligned_free(p: *mut u8);
}

#[cfg_attr(target_arch = "x86", link(name = "msvcp140", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "msvcp140", kind = "raw-dylib"))]
unsafe extern "C" {
    #[link_name = "?_Xbad_alloc@std@@YAXXZ"]
    fn x_bad_alloc() -> !;
}

/// The 4-slot vtable of `std::pmr::memory_resource` (`null_memory_resource.yaml`):
/// 0: scalar deleting destructor, 1: `do_allocate`, 2: `do_deallocate`, 3: `do_is_equal`.
#[repr(C)]
struct ResourceVtable {
    dtor: unsafe extern "C" fn(*mut MemoryResource, u32) -> *mut MemoryResource,
    do_allocate: unsafe extern "C" fn(*mut MemoryResource, usize, usize) -> *mut u8,
    do_deallocate: unsafe extern "C" fn(*mut MemoryResource, *mut u8, usize, usize),
    do_is_equal: unsafe extern "C" fn(*const MemoryResource, *const MemoryResource) -> bool,
}

// SAFETY: read-only table of function pointers.
unsafe impl Sync for ResourceVtable {}

/// `std::pmr::memory_resource` (8 bytes, alignment 8: a single vtable pointer).
#[repr(C, align(8))]
pub struct MemoryResource {
    vptr: *const ResourceVtable,
}

// SAFETY: immutable static singleton objects.
unsafe impl Sync for MemoryResource {}

const _: () = assert!(core::mem::size_of::<MemoryResource>() == 8);
const _: () = assert!(core::mem::align_of::<MemoryResource>() == 8);

unsafe extern "C" fn static_dtor(this: *mut MemoryResource, _flags: u32) -> *mut MemoryResource {
    this
}

unsafe extern "C" fn identity_is_equal(this: *const MemoryResource, other: *const MemoryResource) -> bool {
    core::ptr::eq(this, other)
}

unsafe fn alloc_with_kind(kind: ResourceKind, bytes: usize, align: usize) -> *mut u8 {
    let plan = match pmr::plan_allocate(kind, bytes, align) {
        Some(p) => p,
        None => {
            // SAFETY: throws `std::bad_alloc` and never returns.
            unsafe { x_bad_alloc() }
        }
    };
    let ptr = match plan {
        // SAFETY: `ucrtbase::malloc` takes any validated size.
        AllocPlan::Plain(size) => unsafe { malloc(size) },
        // SAFETY: `ucrtbase::_aligned_malloc` takes validated power-of-two align and size.
        AllocPlan::OverAligned { size, align } => unsafe { _aligned_malloc(size, align) },
    };
    if ptr.is_null() {
        // SAFETY: throws `std::bad_alloc` and never returns.
        unsafe { x_bad_alloc() }
    }
    ptr
}

unsafe fn dealloc_with_kind(kind: ResourceKind, p: *mut u8, _bytes: usize, align: usize) {
    if p.is_null() {
        return;
    }
    if pmr::is_over_aligned(kind, align) {
        // SAFETY: pointer came from `_aligned_malloc` for an over-aligned request.
        unsafe { _aligned_free(p) };
    } else {
        // SAFETY: pointer came from `malloc`.
        unsafe { free(p) };
    }
}

// ----- aligned new/delete resource ---------------------------------------------------------

unsafe extern "C" fn aligned_do_allocate(_this: *mut MemoryResource, bytes: usize, align: usize) -> *mut u8 {
    // SAFETY: delegates to CRT heap or throws `std::bad_alloc`.
    unsafe { alloc_with_kind(ResourceKind::Aligned, bytes, align) }
}

unsafe extern "C" fn aligned_do_deallocate(_this: *mut MemoryResource, p: *mut u8, bytes: usize, align: usize) {
    // SAFETY: frees pointer allocated by `aligned_do_allocate`.
    unsafe { dealloc_with_kind(ResourceKind::Aligned, p, bytes, align) };
}

static ALIGNED_VTABLE: ResourceVtable = ResourceVtable {
    dtor: static_dtor,
    do_allocate: aligned_do_allocate,
    do_deallocate: aligned_do_deallocate,
    do_is_equal: identity_is_equal,
};

static ALIGNED_ND_RESOURCE: MemoryResource = MemoryResource { vptr: &ALIGNED_VTABLE };

// ----- unaligned new/delete resource -------------------------------------------------------

unsafe extern "C" fn unaligned_do_allocate(_this: *mut MemoryResource, bytes: usize, align: usize) -> *mut u8 {
    // SAFETY: delegates to CRT heap or throws `std::bad_alloc` when `align > 16`.
    unsafe { alloc_with_kind(ResourceKind::Unaligned, bytes, align) }
}

unsafe extern "C" fn unaligned_do_deallocate(_this: *mut MemoryResource, p: *mut u8, bytes: usize, align: usize) {
    // SAFETY: frees pointer allocated by `unaligned_do_allocate`.
    unsafe { dealloc_with_kind(ResourceKind::Unaligned, p, bytes, align) };
}

static UNALIGNED_VTABLE: ResourceVtable = ResourceVtable {
    dtor: static_dtor,
    do_allocate: unaligned_do_allocate,
    do_deallocate: unaligned_do_deallocate,
    do_is_equal: identity_is_equal,
};

static UNALIGNED_ND_RESOURCE: MemoryResource = MemoryResource { vptr: &UNALIGNED_VTABLE };

// ----- null memory resource ----------------------------------------------------------------

unsafe extern "C" fn null_do_allocate(_this: *mut MemoryResource, _bytes: usize, _align: usize) -> *mut u8 {
    // SAFETY: `null_memory_resource::do_allocate` always throws `std::bad_alloc`.
    unsafe { x_bad_alloc() }
}

unsafe extern "C" fn null_do_deallocate(_this: *mut MemoryResource, _p: *mut u8, _bytes: usize, _align: usize) {}

static NULL_VTABLE: ResourceVtable = ResourceVtable {
    dtor: static_dtor,
    do_allocate: null_do_allocate,
    do_deallocate: null_do_deallocate,
    do_is_equal: identity_is_equal,
};

static NULL_RESOURCE: MemoryResource = MemoryResource { vptr: &NULL_VTABLE };

// ----- shared default resource pointer -----------------------------------------------------

static DEFAULT_RESOURCE: DefaultSlot = DefaultSlot::new();

fn aligned_nd_ptr() -> *mut MemoryResource {
    (&raw const ALIGNED_ND_RESOURCE).cast_mut()
}

fn unaligned_nd_ptr() -> *mut MemoryResource {
    (&raw const UNALIGNED_ND_RESOURCE).cast_mut()
}

// ----- the 7 exports -----------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn _Aligned_new_delete_resource() -> *mut MemoryResource {
    aligned_nd_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn _Unaligned_new_delete_resource() -> *mut MemoryResource {
    unaligned_nd_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn null_memory_resource() -> *mut MemoryResource {
    (&raw const NULL_RESOURCE).cast_mut()
}

#[unsafe(no_mangle)]
pub extern "C" fn _Aligned_get_default_resource() -> *mut MemoryResource {
    DEFAULT_RESOURCE.get(aligned_nd_ptr() as usize) as *mut MemoryResource
}

#[unsafe(no_mangle)]
pub extern "C" fn _Aligned_set_default_resource(r: *mut MemoryResource) -> *mut MemoryResource {
    DEFAULT_RESOURCE.set(r as usize, aligned_nd_ptr() as usize) as *mut MemoryResource
}

#[unsafe(no_mangle)]
pub extern "C" fn _Unaligned_get_default_resource() -> *mut MemoryResource {
    DEFAULT_RESOURCE.get(unaligned_nd_ptr() as usize) as *mut MemoryResource
}

#[unsafe(no_mangle)]
pub extern "C" fn _Unaligned_set_default_resource(r: *mut MemoryResource) -> *mut MemoryResource {
    DEFAULT_RESOURCE.set(r as usize, unaligned_nd_ptr() as usize) as *mut MemoryResource
}
