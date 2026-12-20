//! libsystem_malloc: `malloc(3)`, `malloc_zone_*`, and `mstats` over the
//! host-tested allocator (`poly_libsystem::heap`) and zone registry
//! (`poly_libsystem::zone`).
//!
//! Arenas come from `mmap`; while the kernel has no `mmap` for Mach-O
//! programs they come from a zero-filled area of this library's own data.
//! Per `malloc_zone_malloc.yaml`, `malloc`/`calloc`/`realloc` set `errno`
//! to `ENOMEM` on failure while `malloc_zone_*` leave `errno` unchanged.

use core::ffi::c_void;
use poly_libsystem::heap::{ARENA, Heap, Morecore};
use poly_libsystem::sys::{errno::*, mman};
use poly_libsystem::zone::{MAX_ZONES, MallocIntrospection, MallocStatistics, MallocZone, Mstats, ZoneRegistry};

unsafe extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut c_void;
}

/// The area used when `mmap` is not there: 8 MiB of zero fill.
const STATIC: usize = 8 << 20;
#[repr(C, align(4096))]
struct Area([u8; STATIC]);
static mut AREA: Area = Area([0; STATIC]);
static mut AREA_USED: usize = 0;

struct Pages;

impl Morecore for Pages {
    fn grow(&mut self, min: usize) -> Option<(usize, usize)> {
        let len = min.max(ARENA).next_multiple_of(4096);
        // SAFETY: anonymous private memory; no file.
        let p = unsafe {
            mmap(
                core::ptr::null_mut(),
                len,
                mman::PROT_READ | mman::PROT_WRITE,
                mman::MAP_PRIVATE | mman::MAP_ANON,
                -1,
                0,
            )
        };
        if p as usize != mman::FAILED && !p.is_null() {
            return Some((p as usize, len));
        }
        // SAFETY: single-threaded (v0): nobody else touches the area's
        // bookkeeping.
        unsafe {
            let used = AREA_USED;
            if STATIC - used < len {
                return None;
            }
            AREA_USED = used + len;
            Some(((&raw mut AREA) as usize + used, len))
        }
    }
}

static HEAP: crate::Global<Heap> = crate::Global::new(Heap::new());
static ZONES: crate::Global<ZoneRegistry> = crate::Global::new(ZoneRegistry::new());
static ZONE_LIST: crate::Global<[*mut MallocZone; MAX_ZONES]> = crate::Global::new([core::ptr::null_mut(); MAX_ZONES]);
static INIT_DONE: crate::Global<bool> = crate::Global::new(false);
static PURGEABLE_ADDED: crate::Global<bool> = crate::Global::new(false);

fn heap() -> &'static mut Heap {
    // SAFETY: single-threaded (v0); every entry point takes the heap once.
    unsafe { HEAP.get() }
}

fn registry() -> &'static mut ZoneRegistry {
    // SAFETY: single-threaded (v0).
    let reg = unsafe { ZONES.get() };
    // SAFETY: single-threaded one-time registration of the default zone.
    let done = unsafe { INIT_DONE.get() };
    if !*done {
        *done = true;
        // SAFETY: `DEFAULT_ZONE` is a valid `'static` `MallocZone`.
        let dz = unsafe { DEFAULT_ZONE.get() as *mut MallocZone };
        reg.register(dz);
    }
    reg
}

fn bad(what: &[u8]) -> ! {
    let _ = what;
    crate::die(b"poly libSystem: free or realloc of a pointer malloc did not return\n")
}

fn nomem<T>() -> *mut T {
    crate::set_errno(ENOMEM);
    core::ptr::null_mut()
}

// ------------------------------------------------ zone vtable callbacks

unsafe extern "C" fn zone_size_cb(_zone: *mut MallocZone, p: *const c_void) -> usize {
    // SAFETY: `usable_size` checks arena ownership before reading.
    unsafe { heap().usable_size(p as *mut u8) }.unwrap_or(0)
}

unsafe extern "C" fn zone_malloc_cb(_zone: *mut MallocZone, size: usize) -> *mut c_void {
    // SAFETY: arenas are the heap's own; leaves errno untouched on failure.
    unsafe { heap().alloc(size, &mut Pages) }.map_or(core::ptr::null_mut(), |p| p.cast())
}

unsafe extern "C" fn zone_calloc_cb(_zone: *mut MallocZone, n: usize, size: usize) -> *mut c_void {
    let Some(total) = n.checked_mul(size) else { return core::ptr::null_mut() };
    // SAFETY: as for `zone_malloc_cb`.
    let p: *mut c_void = unsafe { heap().alloc(total, &mut Pages) }.map_or(core::ptr::null_mut(), |q| q.cast());
    if !p.is_null() {
        // SAFETY: newly allocated block holds `total` bytes.
        unsafe { core::ptr::write_bytes(p.cast::<u8>(), 0, total) };
    }
    p
}

unsafe extern "C" fn zone_valloc_cb(_zone: *mut MallocZone, size: usize) -> *mut c_void {
    // SAFETY: page-aligned allocation; leaves errno untouched.
    unsafe { heap().alloc_aligned(size, 4096, &mut Pages) }.map_or(core::ptr::null_mut(), |p| p.cast())
}

unsafe extern "C" fn zone_free_cb(_zone: *mut MallocZone, p: *mut c_void) {
    // SAFETY: `p` is null or came from the heap.
    if unsafe { heap().free(p.cast()) }.is_err() {
        bad(b"free");
    }
}

unsafe extern "C" fn zone_realloc_cb(_zone: *mut MallocZone, p: *mut c_void, size: usize) -> *mut c_void {
    // SAFETY: as for `zone_free_cb`; leaves errno untouched on failure.
    match unsafe { heap().realloc(p.cast(), size, &mut Pages) } {
        Ok(Some(q)) => q.cast(),
        Ok(None) => core::ptr::null_mut(),
        Err(_) => bad(b"realloc"),
    }
}

unsafe extern "C" fn zone_destroy_cb(zone: *mut MallocZone) {
    // SAFETY: unregisters and frees a dynamically created zone.
    unsafe { malloc_destroy_zone(zone) };
}

unsafe extern "C" fn zone_batch_malloc_cb(
    zone: *mut MallocZone,
    size: usize,
    results: *mut *mut c_void,
    num_requested: u32,
) -> u32 {
    let mut i = 0u32;
    while i < num_requested {
        // SAFETY: caller provides `results` array of `num_requested` pointers.
        let p = unsafe { zone_malloc_cb(zone, size) };
        if p.is_null() {
            break;
        }
        // SAFETY: index `i < num_requested`.
        unsafe { *results.add(i as usize) = p };
        i += 1;
    }
    i
}

unsafe extern "C" fn zone_batch_free_cb(zone: *mut MallocZone, to_be_freed: *mut *mut c_void, num_to_be_freed: u32) {
    for i in 0..num_to_be_freed as usize {
        // SAFETY: caller provides array of pointers to free.
        unsafe { zone_free_cb(zone, *to_be_freed.add(i)) };
    }
}

unsafe extern "C" fn zone_memalign_cb(_zone: *mut MallocZone, align: usize, size: usize) -> *mut c_void {
    if !align.is_power_of_two() || align < core::mem::size_of::<usize>() {
        return core::ptr::null_mut();
    }
    // SAFETY: aligned allocation; leaves errno untouched.
    unsafe { heap().alloc_aligned(size, align, &mut Pages) }.map_or(core::ptr::null_mut(), |p| p.cast())
}

unsafe extern "C" fn zone_free_definite_size_cb(zone: *mut MallocZone, p: *mut c_void, _size: usize) {
    // SAFETY: delegates to `zone_free_cb`.
    unsafe { zone_free_cb(zone, p) };
}

unsafe extern "C" fn zone_pressure_relief_cb(_zone: *mut MallocZone, _goal: usize) -> usize {
    0
}

unsafe extern "C" fn zone_claimed_address_cb(_zone: *mut MallocZone, p: *mut c_void) -> u32 {
    // SAFETY: checks ownership without reading invalid memory.
    u32::from(unsafe { heap().usable_size(p.cast()) }.is_ok())
}

unsafe extern "C" fn zone_try_free_default_cb(zone: *mut MallocZone, p: *mut c_void) {
    // SAFETY: delegates to `zone_free_cb`.
    unsafe { zone_free_cb(zone, p) };
}

unsafe extern "C" fn introspect_enumerator(
    _task: u32,
    _context: *mut c_void,
    _type_mask: u32,
    _zone_address: usize,
    _reader: *const c_void,
    _recorder: *const c_void,
) -> i32 {
    0
}

unsafe extern "C" fn introspect_good_size(_zone: *mut MallocZone, size: usize) -> usize {
    poly_libsystem::heap::good_size(size)
}

unsafe extern "C" fn introspect_check(_zone: *mut MallocZone) -> i32 {
    1
}

unsafe extern "C" fn introspect_print(_zone: *mut MallocZone, _verbose: i32) {}
unsafe extern "C" fn introspect_log(_zone: *mut MallocZone, _address: *mut c_void) {}
unsafe extern "C" fn introspect_noop(_zone: *mut MallocZone) {}

unsafe extern "C" fn introspect_statistics(_zone: *mut MallocZone, stats: *mut MallocStatistics) {
    if !stats.is_null() {
        // SAFETY: caller provides writable `malloc_statistics_t`.
        unsafe { stats.write(MallocStatistics::default()) };
    }
}

unsafe extern "C" fn introspect_false(_zone: *mut MallocZone) -> i32 {
    0
}

unsafe extern "C" fn introspect_discharge(_zone: *mut MallocZone, _memory: *mut c_void) {}

unsafe extern "C" fn introspect_print_task(
    _task: u32,
    _level: u32,
    _zone_address: usize,
    _reader: *const c_void,
    _printer: *const c_void,
) {
}

unsafe extern "C" fn introspect_task_statistics(
    _task: u32,
    _zone_address: usize,
    _reader: *const c_void,
    stats: *mut MallocStatistics,
) {
    if !stats.is_null() {
        // SAFETY: caller provides writable `malloc_statistics_t`.
        unsafe { stats.write(MallocStatistics::default()) };
    }
}

static DEFAULT_INTROSPECT: crate::Global<MallocIntrospection> = crate::Global::new(MallocIntrospection {
    enumerator: Some(introspect_enumerator),
    good_size: Some(introspect_good_size),
    check: Some(introspect_check),
    print: Some(introspect_print),
    log: Some(introspect_log),
    force_lock: Some(introspect_noop),
    force_unlock: Some(introspect_noop),
    statistics: Some(introspect_statistics),
    zone_locked: Some(introspect_false),
    enable_discharge_checking: Some(introspect_false),
    disable_discharge_checking: Some(introspect_noop),
    discharge: Some(introspect_discharge),
    enumerate_discharged_pointers: Some(introspect_discharge),
    reinit_lock: Some(introspect_noop),
    print_task: Some(introspect_print_task),
    task_statistics: Some(introspect_task_statistics),
});

const fn make_zone(version: u32, name: *const u8) -> MallocZone {
    MallocZone {
        reserved1: core::ptr::null_mut(),
        reserved2: core::ptr::null_mut(),
        size: Some(zone_size_cb),
        malloc: Some(zone_malloc_cb),
        calloc: Some(zone_calloc_cb),
        valloc: Some(zone_valloc_cb),
        free: Some(zone_free_cb),
        realloc: Some(zone_realloc_cb),
        destroy: Some(zone_destroy_cb),
        zone_name: name,
        batch_malloc: Some(zone_batch_malloc_cb),
        batch_free: Some(zone_batch_free_cb),
        introspect: (&raw const DEFAULT_INTROSPECT).cast_mut().cast(),
        version,
        memalign: Some(zone_memalign_cb),
        free_definite_size: Some(zone_free_definite_size_cb),
        pressure_relief: Some(zone_pressure_relief_cb),
        claimed_address: Some(zone_claimed_address_cb),
        try_free_default: Some(zone_try_free_default_cb),
        reserved3: core::ptr::null_mut(),
        reserved4: core::ptr::null_mut(),
        reserved5: core::ptr::null_mut(),
        reserved6: core::ptr::null_mut(),
        reserved7: core::ptr::null_mut(),
        reserved8: core::ptr::null_mut(),
    }
}

#[inline(never)]
unsafe extern "C" fn pzone_size_cb(z: *mut MallocZone, p: *const c_void) -> usize {
    // SAFETY: delegates to default zone implementation.
    unsafe { zone_size_cb(z, p) }
}
#[inline(never)]
unsafe extern "C" fn pzone_malloc_cb(z: *mut MallocZone, size: usize) -> *mut c_void {
    // SAFETY: delegates to default zone implementation.
    unsafe { zone_malloc_cb(z, size) }
}
#[inline(never)]
unsafe extern "C" fn pzone_calloc_cb(z: *mut MallocZone, n: usize, size: usize) -> *mut c_void {
    // SAFETY: delegates to default zone implementation.
    unsafe { zone_calloc_cb(z, n, size) }
}
#[inline(never)]
unsafe extern "C" fn pzone_valloc_cb(z: *mut MallocZone, size: usize) -> *mut c_void {
    // SAFETY: delegates to default zone implementation.
    unsafe { zone_valloc_cb(z, size) }
}
#[inline(never)]
unsafe extern "C" fn pzone_free_cb(z: *mut MallocZone, p: *mut c_void) {
    // SAFETY: delegates to default zone implementation.
    unsafe { zone_free_cb(z, p) }
}
#[inline(never)]
unsafe extern "C" fn pzone_realloc_cb(z: *mut MallocZone, p: *mut c_void, size: usize) -> *mut c_void {
    // SAFETY: delegates to default zone implementation.
    unsafe { zone_realloc_cb(z, p, size) }
}
#[inline(never)]
unsafe extern "C" fn pzone_batch_malloc_cb(
    z: *mut MallocZone,
    size: usize,
    results: *mut *mut c_void,
    num_requested: u32,
) -> u32 {
    // SAFETY: delegates to default zone implementation.
    unsafe { zone_batch_malloc_cb(z, size, results, num_requested) }
}
#[inline(never)]
unsafe extern "C" fn pzone_batch_free_cb(z: *mut MallocZone, to_be_freed: *mut *mut c_void, num_to_be_freed: u32) {
    // SAFETY: delegates to default zone implementation.
    unsafe { zone_batch_free_cb(z, to_be_freed, num_to_be_freed) }
}
#[inline(never)]
unsafe extern "C" fn pzone_memalign_cb(z: *mut MallocZone, align: usize, size: usize) -> *mut c_void {
    // SAFETY: delegates to default zone implementation.
    unsafe { zone_memalign_cb(z, align, size) }
}
#[inline(never)]
unsafe extern "C" fn pzone_free_definite_size_cb(z: *mut MallocZone, p: *mut c_void, size: usize) {
    // SAFETY: delegates to default zone implementation.
    unsafe { zone_free_definite_size_cb(z, p, size) }
}
#[inline(never)]
unsafe extern "C" fn pzone_claimed_address_cb(z: *mut MallocZone, p: *mut c_void) -> u32 {
    // SAFETY: delegates to default zone implementation.
    unsafe { zone_claimed_address_cb(z, p) }
}

const fn make_purgeable_zone(version: u32, name: *const u8) -> MallocZone {
    let mut z = make_zone(version, name);
    z.size = Some(pzone_size_cb);
    z.malloc = Some(pzone_malloc_cb);
    z.calloc = Some(pzone_calloc_cb);
    z.valloc = Some(pzone_valloc_cb);
    z.free = Some(pzone_free_cb);
    z.realloc = Some(pzone_realloc_cb);
    z.batch_malloc = Some(pzone_batch_malloc_cb);
    z.batch_free = Some(pzone_batch_free_cb);
    z.memalign = Some(pzone_memalign_cb);
    z.free_definite_size = Some(pzone_free_definite_size_cb);
    z.claimed_address = Some(pzone_claimed_address_cb);
    z.try_free_default = None;
    z
}

static DEFAULT_ZONE: crate::Global<MallocZone> =
    crate::Global::new(make_zone(10, c"DefaultMallocZone".as_ptr().cast::<u8>()));
static PURGEABLE_ZONE: crate::Global<MallocZone> =
    crate::Global::new(make_purgeable_zone(10, c"DefaultPurgeableMallocZone".as_ptr().cast::<u8>()));

// ------------------------------------------------ standard C allocator

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc(size: usize) -> *mut c_void {
    let z = malloc_default_zone();
    // SAFETY: invoke the active default zone's `malloc` callback.
    let p = unsafe { (*z).malloc.map_or(core::ptr::null_mut(), |f| f(z, size)) };
    if p.is_null() { nomem() } else { p }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn calloc(n: usize, size: usize) -> *mut c_void {
    let z = malloc_default_zone();
    // SAFETY: invoke the active default zone's `calloc` callback.
    let p = unsafe { (*z).calloc.map_or(core::ptr::null_mut(), |f| f(z, n, size)) };
    if p.is_null() { nomem() } else { p }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn free(p: *mut c_void) {
    if p.is_null() {
        return;
    }
    // SAFETY: locate the zone owning `p` and invoke its `free` callback.
    let z = unsafe { malloc_zone_from_ptr(p) };
    if !z.is_null() {
        // SAFETY: `z` is a valid registered zone owning `p`.
        unsafe {
            if let Some(f) = (*z).free {
                f(z, p);
            }
        }
        return;
    }
    // SAFETY: fallback to internal heap check.
    if unsafe { heap().free(p.cast()) }.is_err() {
        bad(b"free");
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn realloc(p: *mut c_void, size: usize) -> *mut c_void {
    if p.is_null() {
        // SAFETY: `realloc(NULL, size)` is `malloc(size)`.
        return unsafe { malloc(size) };
    }
    // SAFETY: locate the zone owning `p`.
    let z = unsafe { malloc_zone_from_ptr(p) };
    let z = if z.is_null() { malloc_default_zone() } else { z };
    // SAFETY: invoke the owning zone's `realloc` callback.
    let q = unsafe { (*z).realloc.map_or(core::ptr::null_mut(), |f| f(z, p, size)) };
    if q.is_null() { nomem() } else { q }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn reallocf(p: *mut c_void, size: usize) -> *mut c_void {
    // SAFETY: as for `realloc`.
    let q = unsafe { realloc(p, size) };
    if q.is_null() && !p.is_null() {
        // SAFETY: `p` is still ours after a failed realloc.
        unsafe { free(p) };
    }
    q
}

#[unsafe(no_mangle)]
unsafe extern "C" fn posix_memalign(out: *mut *mut c_void, align: usize, size: usize) -> i32 {
    if !align.is_power_of_two() || align < core::mem::size_of::<usize>() {
        return EINVAL;
    }
    let z = malloc_default_zone();
    // SAFETY: invoke the active default zone's `memalign` callback.
    let p = unsafe { (*z).memalign.map_or(core::ptr::null_mut(), |f| f(z, align, size)) };
    if p.is_null() {
        return ENOMEM;
    }
    // SAFETY: the C contract: `out` points to a pointer.
    unsafe { *out = p };
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aligned_alloc(align: usize, size: usize) -> *mut c_void {
    if !align.is_power_of_two() {
        crate::set_errno(EINVAL);
        return core::ptr::null_mut();
    }
    let z = malloc_default_zone();
    // SAFETY: invoke the active default zone's `memalign` callback.
    let p = unsafe { (*z).memalign.map_or(core::ptr::null_mut(), |f| f(z, align, size)) };
    if p.is_null() { nomem() } else { p }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn valloc(size: usize) -> *mut c_void {
    let z = malloc_default_zone();
    // SAFETY: invoke the active default zone's `valloc` callback.
    let p = unsafe { (*z).valloc.map_or(core::ptr::null_mut(), |f| f(z, size)) };
    if p.is_null() { nomem() } else { p }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc_size(p: *const c_void) -> usize {
    if p.is_null() {
        return 0;
    }
    // SAFETY: query each registered zone for ownership.
    let z = unsafe { malloc_zone_from_ptr(p) };
    if !z.is_null() {
        // SAFETY: `z` is a valid registered zone.
        return unsafe { (*z).size.map_or(0, |f| f(z, p)) };
    }
    // SAFETY: fallback to internal heap check.
    unsafe { heap().usable_size(p as *mut u8) }.unwrap_or(0)
}

#[unsafe(no_mangle)]
extern "C" fn malloc_good_size(size: usize) -> usize {
    let z = malloc_default_zone();
    // SAFETY: check the active default zone's introspection `good_size` if present.
    unsafe {
        let intro = (*z).introspect as *const MallocIntrospection;
        if !intro.is_null()
            && let Some(f) = (*intro).good_size
        {
            return f(z, size);
        }
    }
    poly_libsystem::heap::good_size(size)
}

// ------------------------------------------------ malloc zones & mstats

#[unsafe(no_mangle)]
extern "C" fn malloc_default_zone() -> *mut MallocZone {
    // SAFETY: `DEFAULT_ZONE` is a valid static fallback.
    registry().first().unwrap_or_else(|| unsafe { DEFAULT_ZONE.get() as *mut MallocZone })
}

#[unsafe(no_mangle)]
extern "C" fn malloc_default_purgeable_zone() -> *mut MallocZone {
    let reg = registry();
    // SAFETY: static zone initialized once.
    let pz = unsafe { PURGEABLE_ZONE.get() as *mut MallocZone };
    // SAFETY: single-threaded v0.
    let added = unsafe { PURGEABLE_ADDED.get() };
    if !*added {
        *added = true;
        reg.register(pz);
    }
    pz
}

#[unsafe(no_mangle)]
extern "C" fn malloc_create_zone(_start_size: usize, _flags: u32) -> *mut MallocZone {
    // SAFETY: allocate a `MallocZone` from the heap (version 16 per spec).
    let Some(raw) = (unsafe { heap().alloc(core::mem::size_of::<MallocZone>(), &mut Pages) }) else {
        return core::ptr::null_mut();
    };
    let z = raw.cast::<MallocZone>();
    // SAFETY: newly allocated buffer holds a full `MallocZone`.
    unsafe { z.write(make_zone(16, core::ptr::null())) };
    registry().register(z);
    z
}

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc_destroy_zone(zone: *mut MallocZone) {
    if zone.is_null() {
        return;
    }
    // SAFETY: never free the static default or purgeable zones.
    if zone == unsafe { DEFAULT_ZONE.get() as *mut MallocZone }
        || zone == unsafe { PURGEABLE_ZONE.get() as *mut MallocZone }
    {
        return;
    }
    registry().unregister(zone);
    // SAFETY: dynamically created zone came from `heap().alloc`.
    let _ = unsafe { heap().free(zone.cast()) };
}

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc_zone_register(zone: *mut MallocZone) {
    registry().register(zone);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc_zone_unregister(zone: *mut MallocZone) {
    registry().unregister(zone);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc_set_zone_name(zone: *mut MallocZone, name: *const u8) {
    // SAFETY: caller provides a valid registered zone and NUL-terminated or null name.
    unsafe {
        registry().set_name(zone, name);
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc_get_zone_name(zone: *mut MallocZone) -> *const u8 {
    if zone.is_null() {
        return core::ptr::null();
    }
    // SAFETY: caller provides a valid zone pointer.
    unsafe { (*zone).zone_name }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc_get_all_zones(
    _task: u32,
    _reader: *const c_void,
    addresses: *mut *mut *mut MallocZone,
    count: *mut u32,
) -> i32 {
    let reg = registry();
    // SAFETY: single-threaded v0.
    let list = unsafe { ZONE_LIST.get() };
    let n = reg.list(list);
    // SAFETY: caller provides output pointers.
    unsafe {
        if !addresses.is_null() {
            *addresses = list.as_mut_ptr();
        }
        if !count.is_null() {
            *count = n as u32;
        }
    }
    0 // KERN_SUCCESS
}

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc_zone_malloc(zone: *mut MallocZone, size: usize) -> *mut c_void {
    let z = if zone.is_null() { malloc_default_zone() } else { zone };
    // SAFETY: invoke zone's `malloc` callback.
    unsafe { (*z).malloc.map_or(core::ptr::null_mut(), |f| f(z, size)) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc_zone_calloc(zone: *mut MallocZone, n: usize, size: usize) -> *mut c_void {
    let z = if zone.is_null() { malloc_default_zone() } else { zone };
    // SAFETY: invoke zone's `calloc` callback.
    unsafe { (*z).calloc.map_or(core::ptr::null_mut(), |f| f(z, n, size)) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc_zone_realloc(zone: *mut MallocZone, p: *mut c_void, size: usize) -> *mut c_void {
    let z = if zone.is_null() { malloc_default_zone() } else { zone };
    // SAFETY: invoke zone's `realloc` callback.
    unsafe { (*z).realloc.map_or(core::ptr::null_mut(), |f| f(z, p, size)) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc_zone_free(zone: *mut MallocZone, p: *mut c_void) {
    let z = if zone.is_null() { malloc_default_zone() } else { zone };
    // SAFETY: invoke zone's `free` callback.
    unsafe {
        if let Some(f) = (*z).free {
            f(z, p);
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc_zone_valloc(zone: *mut MallocZone, size: usize) -> *mut c_void {
    let z = if zone.is_null() { malloc_default_zone() } else { zone };
    // SAFETY: invoke zone's `valloc` callback.
    unsafe { (*z).valloc.map_or(core::ptr::null_mut(), |f| f(z, size)) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc_zone_memalign(zone: *mut MallocZone, align: usize, size: usize) -> *mut c_void {
    let z = if zone.is_null() { malloc_default_zone() } else { zone };
    // SAFETY: invoke zone's `memalign` callback.
    unsafe { (*z).memalign.map_or(core::ptr::null_mut(), |f| f(z, align, size)) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn malloc_zone_from_ptr(p: *const c_void) -> *mut MallocZone {
    if p.is_null() {
        return core::ptr::null_mut();
    }
    let reg = registry();
    let mut zones = [core::ptr::null_mut(); MAX_ZONES];
    let n = reg.list(&mut zones);
    for &z in &zones[..n] {
        // SAFETY: `z` is a registered zone; `size` checks ownership without invalid dereferences.
        if !z.is_null()
            && let Some(sz) = unsafe { (*z).size }
            && unsafe { sz(z, p) } != 0
        {
            return z;
        }
    }
    // SAFETY: fallback check on our internal heap.
    if unsafe { heap().usable_size(p as *mut u8) }.is_ok() {
        // SAFETY: static default zone pointer.
        unsafe { DEFAULT_ZONE.get() as *mut MallocZone }
    } else {
        core::ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
extern "C" fn mstats() -> Mstats {
    Mstats::default()
}
