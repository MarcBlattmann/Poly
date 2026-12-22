//! Darwin malloc zone table and process zone registry (ADR 0258).
//!
//! Matches the `struct malloc_zone_t` layout (200 bytes on 64-bit) and the
//! behaviours recorded in `specs/macos/libsystem_malloc.dylib/`:
//! - `malloc_default_zone.yaml`
//! - `malloc_create_zone.yaml`
//! - `malloc_zone_malloc.yaml`

use core::ffi::c_void;

pub type ZoneSizeFn = unsafe extern "C" fn(zone: *mut MallocZone, ptr: *const c_void) -> usize;
pub type ZoneMallocFn = unsafe extern "C" fn(zone: *mut MallocZone, size: usize) -> *mut c_void;
pub type ZoneCallocFn = unsafe extern "C" fn(zone: *mut MallocZone, num_items: usize, size: usize) -> *mut c_void;
pub type ZoneVallocFn = unsafe extern "C" fn(zone: *mut MallocZone, size: usize) -> *mut c_void;
pub type ZoneFreeFn = unsafe extern "C" fn(zone: *mut MallocZone, ptr: *mut c_void);
pub type ZoneReallocFn = unsafe extern "C" fn(zone: *mut MallocZone, ptr: *mut c_void, size: usize) -> *mut c_void;
pub type ZoneDestroyFn = unsafe extern "C" fn(zone: *mut MallocZone);
pub type ZoneBatchMallocFn =
    unsafe extern "C" fn(zone: *mut MallocZone, size: usize, results: *mut *mut c_void, num_requested: u32) -> u32;
pub type ZoneBatchFreeFn =
    unsafe extern "C" fn(zone: *mut MallocZone, to_be_freed: *mut *mut c_void, num_to_be_freed: u32);
pub type ZoneMemalignFn = unsafe extern "C" fn(zone: *mut MallocZone, alignment: usize, size: usize) -> *mut c_void;
pub type ZoneFreeDefiniteSizeFn = unsafe extern "C" fn(zone: *mut MallocZone, ptr: *mut c_void, size: usize);
pub type ZonePressureReliefFn = unsafe extern "C" fn(zone: *mut MallocZone, goal: usize) -> usize;
pub type ZoneClaimedAddressFn = unsafe extern "C" fn(zone: *mut MallocZone, ptr: *mut c_void) -> u32;
pub type ZoneTryFreeDefaultFn = unsafe extern "C" fn(zone: *mut MallocZone, ptr: *mut c_void);

pub type IntrospectEnumeratorFn = unsafe extern "C" fn(
    task: u32,
    context: *mut c_void,
    type_mask: u32,
    zone_address: usize,
    reader: *const c_void,
    recorder: *const c_void,
) -> i32;
pub type IntrospectGoodSizeFn = unsafe extern "C" fn(zone: *mut MallocZone, size: usize) -> usize;
pub type IntrospectCheckFn = unsafe extern "C" fn(zone: *mut MallocZone) -> i32;
pub type IntrospectPrintFn = unsafe extern "C" fn(zone: *mut MallocZone, verbose: i32);
pub type IntrospectLogFn = unsafe extern "C" fn(zone: *mut MallocZone, address: *mut c_void);
pub type IntrospectZoneVoidFn = unsafe extern "C" fn(zone: *mut MallocZone);
pub type IntrospectStatisticsFn = unsafe extern "C" fn(zone: *mut MallocZone, stats: *mut MallocStatistics);
pub type IntrospectZoneBoolFn = unsafe extern "C" fn(zone: *mut MallocZone) -> i32;
pub type IntrospectDischargeFn = unsafe extern "C" fn(zone: *mut MallocZone, memory: *mut c_void);
pub type IntrospectPrintTaskFn =
    unsafe extern "C" fn(task: u32, level: u32, zone_address: usize, reader: *const c_void, printer: *const c_void);
pub type IntrospectTaskStatisticsFn =
    unsafe extern "C" fn(task: u32, zone_address: usize, reader: *const c_void, stats: *mut MallocStatistics);

/// Darwin's `malloc_statistics_t` (`<malloc/malloc.h>`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MallocStatistics {
    pub blocks_in_use: u32,
    pub size_in_use: usize,
    pub max_size_in_use: usize,
    pub size_allocated: usize,
}

/// Darwin's `struct malloc_introspection_t` (`<malloc/malloc.h>`): 136 bytes on x86-64.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct MallocIntrospection {
    pub enumerator: Option<IntrospectEnumeratorFn>,                   // 0
    pub good_size: Option<IntrospectGoodSizeFn>,                      // 8
    pub check: Option<IntrospectCheckFn>,                             // 16
    pub print: Option<IntrospectPrintFn>,                             // 24
    pub log: Option<IntrospectLogFn>,                                 // 32
    pub force_lock: Option<IntrospectZoneVoidFn>,                     // 40
    pub force_unlock: Option<IntrospectZoneVoidFn>,                   // 48
    pub statistics: Option<IntrospectStatisticsFn>,                   // 56
    pub zone_locked: Option<IntrospectZoneBoolFn>,                    // 64
    pub enable_discharge_checking: Option<IntrospectZoneBoolFn>,      // 72
    pub disable_discharge_checking: Option<IntrospectZoneVoidFn>,     // 80
    pub discharge: Option<IntrospectDischargeFn>,                     // 88
    pub enumerate_discharged_pointers: Option<IntrospectDischargeFn>, // 96
    pub reinit_lock: Option<IntrospectZoneVoidFn>,                    // 104
    pub print_task: Option<IntrospectPrintTaskFn>,                    // 112
    pub task_statistics: Option<IntrospectTaskStatisticsFn>,          // 120
    pub zone_in_use: Option<IntrospectZoneBoolFn>,                    // 128
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(core::mem::size_of::<MallocIntrospection>() == 136);

/// Darwin's `struct malloc_zone_t` (`<malloc/malloc.h>`): 200 bytes on x86-64.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct MallocZone {
    pub reserved1: *mut c_void,                             // 0
    pub reserved2: *mut c_void,                             // 8
    pub size: Option<ZoneSizeFn>,                           // 16
    pub malloc: Option<ZoneMallocFn>,                       // 24
    pub calloc: Option<ZoneCallocFn>,                       // 32
    pub valloc: Option<ZoneVallocFn>,                       // 40
    pub free: Option<ZoneFreeFn>,                           // 48
    pub realloc: Option<ZoneReallocFn>,                     // 56
    pub destroy: Option<ZoneDestroyFn>,                     // 64
    pub zone_name: *const u8,                               // 72
    pub batch_malloc: Option<ZoneBatchMallocFn>,            // 80
    pub batch_free: Option<ZoneBatchFreeFn>,                // 88
    pub introspect: *mut c_void,                            // 96
    pub version: u32,                                       // 104 (+4 pad)
    pub memalign: Option<ZoneMemalignFn>,                   // 112
    pub free_definite_size: Option<ZoneFreeDefiniteSizeFn>, // 120
    pub pressure_relief: Option<ZonePressureReliefFn>,      // 128
    pub claimed_address: Option<ZoneClaimedAddressFn>,      // 136
    pub try_free_default: Option<ZoneTryFreeDefaultFn>,     // 144
    pub reserved3: *mut c_void,                             // 152
    pub reserved4: *mut c_void,                             // 160
    pub reserved5: *mut c_void,                             // 168
    pub reserved6: *mut c_void,                             // 176
    pub reserved7: *mut c_void,                             // 184
    pub reserved8: *mut c_void,                             // 192
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(core::mem::size_of::<MallocZone>() == 200);

impl Default for MallocZone {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl MallocZone {
    pub const fn zeroed() -> Self {
        Self {
            reserved1: core::ptr::null_mut(),
            reserved2: core::ptr::null_mut(),
            size: None,
            malloc: None,
            calloc: None,
            valloc: None,
            free: None,
            realloc: None,
            destroy: None,
            zone_name: core::ptr::null(),
            batch_malloc: None,
            batch_free: None,
            introspect: core::ptr::null_mut(),
            version: 0,
            memalign: None,
            free_definite_size: None,
            pressure_relief: None,
            claimed_address: None,
            try_free_default: None,
            reserved3: core::ptr::null_mut(),
            reserved4: core::ptr::null_mut(),
            reserved5: core::ptr::null_mut(),
            reserved6: core::ptr::null_mut(),
            reserved7: core::ptr::null_mut(),
            reserved8: core::ptr::null_mut(),
        }
    }
}

/// Darwin's `struct mstats` (`<malloc/malloc.h>`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mstats {
    pub bytes_total: usize,
    pub chunks_used: usize,
    pub bytes_used: usize,
    pub chunks_free: usize,
    pub bytes_free: usize,
}

/// Maximum number of zones tracked by [`ZoneRegistry`].
pub const MAX_ZONES: usize = 64;
/// Maximum stored zone name length including the terminating NUL.
pub const MAX_ZONE_NAME: usize = 64;

#[derive(Clone, Copy, Debug)]
struct ZoneSlot {
    zone: *mut MallocZone,
    name: [u8; MAX_ZONE_NAME],
    has_name: bool,
    in_use: bool,
}

impl ZoneSlot {
    const fn empty() -> Self {
        Self { zone: core::ptr::null_mut(), name: [0; MAX_ZONE_NAME], has_name: false, in_use: false }
    }
}

/// Fixed-capacity registry of malloc zones in creation order.
///
/// Name buffers live in stable slots indexed by `order`, so unregistering a
/// zone and shifting `order` never moves another zone's stored name buffer.
#[derive(Debug)]
pub struct ZoneRegistry {
    slots: [ZoneSlot; MAX_ZONES],
    order: [usize; MAX_ZONES],
    len: usize,
}

impl Default for ZoneRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ZoneRegistry {
    pub const fn new() -> Self {
        Self { slots: [ZoneSlot::empty(); MAX_ZONES], order: [0; MAX_ZONES], len: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn find_pos(&self, zone: *const MallocZone) -> Option<usize> {
        (0..self.len).find(|&pos| core::ptr::eq(self.slots[self.order[pos]].zone, zone))
    }

    /// Register `zone` at the end of the registry (creation order).
    ///
    /// Returns `false` if `zone` is null or the registry is full. Registering
    /// an already-registered zone is a no-op returning `true`.
    pub fn register(&mut self, zone: *mut MallocZone) -> bool {
        if zone.is_null() {
            return false;
        }
        if self.find_pos(zone).is_some() {
            return true;
        }
        if self.len >= MAX_ZONES {
            return false;
        }
        let Some(slot_idx) = self.slots.iter().position(|s| !s.in_use) else {
            return false;
        };
        let slot = &mut self.slots[slot_idx];
        slot.zone = zone;
        slot.name[0] = 0;
        slot.has_name = false;
        slot.in_use = true;
        self.order[self.len] = slot_idx;
        self.len += 1;
        true
    }

    /// Remove `zone` from the registry by moving the last registered zone into
    /// its slot (matching Darwin `malloc_zone_unregister`, which swaps the last
    /// zone into index 0 so an app can replace the default zone).
    ///
    /// Returns `true` if `zone` was registered and removed.
    pub fn unregister(&mut self, zone: *mut MallocZone) -> bool {
        let Some(pos) = self.find_pos(zone) else {
            return false;
        };
        let slot_idx = self.order[pos];
        self.slots[slot_idx] = ZoneSlot::empty();
        self.len -= 1;
        if pos < self.len {
            self.order[pos] = self.order[self.len];
        }
        true
    }

    /// Whether `zone` is currently registered.
    pub fn contains(&self, zone: *const MallocZone) -> bool {
        !zone.is_null() && self.find_pos(zone).is_some()
    }

    /// Return the first registered zone (index 0, the process's default zone).
    pub fn first(&self) -> Option<*mut MallocZone> {
        (self.len > 0).then(|| self.slots[self.order[0]].zone)
    }

    /// Copy registered zone pointers in creation order into `out`.
    /// Returns the number of pointers written.
    pub fn list(&self, out: &mut [*mut MallocZone]) -> usize {
        let n = self.len.min(out.len());
        for (i, dst) in out[..n].iter_mut().enumerate() {
            *dst = self.slots[self.order[i]].zone;
        }
        n
    }

    /// Set (or clear when `name` is null) the copied name of a registered zone.
    ///
    /// Copies up to `MAX_ZONE_NAME - 1` (63) bytes plus a NUL terminator into
    /// the zone's stable slot and updates `(*zone).zone_name`. Returns `false`
    /// if `zone` is null or not registered.
    ///
    /// # Safety
    /// `zone` must be valid for write if registered; `name` must be null or a
    /// NUL-terminated string.
    pub unsafe fn set_name(&mut self, zone: *mut MallocZone, name: *const u8) -> bool {
        if zone.is_null() {
            return false;
        }
        let Some(pos) = self.find_pos(zone) else {
            return false;
        };
        let slot = &mut self.slots[self.order[pos]];
        if name.is_null() {
            slot.name[0] = 0;
            slot.has_name = false;
            // SAFETY: caller guarantees `zone` is valid for write.
            unsafe { (*zone).zone_name = core::ptr::null() };
        } else {
            let mut n = 0;
            // SAFETY: caller guarantees `name` is NUL-terminated; bounded by MAX_ZONE_NAME - 1.
            while n < MAX_ZONE_NAME - 1 && unsafe { *name.add(n) } != 0 {
                // SAFETY: inside the string before NUL.
                slot.name[n] = unsafe { *name.add(n) };
                n += 1;
            }
            slot.name[n] = 0;
            slot.has_name = true;
            // SAFETY: caller guarantees `zone` is valid for write, and the slot
            // buffer stays at the same address until `zone` is unregistered.
            unsafe { (*zone).zone_name = slot.name.as_ptr() };
        }
        true
    }

    /// Return the zone's name pointer, or `NULL` if unnamed or not found.
    ///
    /// # Safety
    /// If `zone` is registered, it must be readable.
    pub unsafe fn get_name(&self, zone: *const MallocZone) -> *const u8 {
        if zone.is_null() {
            return core::ptr::null();
        }
        let Some(pos) = self.find_pos(zone) else {
            return core::ptr::null();
        };
        let slot = &self.slots[self.order[pos]];
        if slot.has_name {
            slot.name.as_ptr()
        } else {
            // SAFETY: caller guarantees `zone` is readable.
            unsafe { (*zone).zone_name }
        }
    }

    /// Find the registered zone that owns `ptr` (by calling each zone's `size`
    /// callback in registration order). Returns `NULL` for null or unowned
    /// pointers.
    ///
    /// # Safety
    /// Each registered zone pointer and its `size` callback must be valid and
    /// safe to probe with arbitrary `ptr` values (returning 0 if unowned).
    pub unsafe fn from_ptr(&self, ptr: *const c_void) -> *mut MallocZone {
        if ptr.is_null() {
            return core::ptr::null_mut();
        }
        for i in 0..self.len {
            let zone = self.slots[self.order[i]].zone;
            // SAFETY: caller guarantees registered zones are readable and their
            // `size` callbacks safely return 0 for unowned pointers.
            if let Some(size_fn) = unsafe { (*zone).size }
                // SAFETY: same contract as above for invoking `size_fn`.
                && unsafe { size_fn(zone, ptr) } != 0
            {
                return zone;
            }
        }
        core::ptr::null_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cstr;

    unsafe extern "C" fn stub_size_tag(zone: *mut MallocZone, ptr: *const c_void) -> usize {
        // SAFETY: tests store a tag value in `reserved1`.
        let tag = unsafe { (*zone).reserved1 as usize };
        if ptr as usize == tag { 64 } else { 0 }
    }

    #[test]
    fn malloc_zone_is_200_bytes() {
        #[cfg(target_pointer_width = "64")]
        assert_eq!(core::mem::size_of::<MallocZone>(), 200);
        let z = MallocZone::zeroed();
        assert_eq!(z.version, 0);
        assert!(z.zone_name.is_null());
    }

    #[test]
    fn registry_register_order_and_unregister() {
        let mut z1 = MallocZone::zeroed();
        let mut z2 = MallocZone::zeroed();
        let mut z3 = MallocZone::zeroed();
        let mut reg = ZoneRegistry::new();

        assert!(reg.is_empty());
        assert!(!reg.register(core::ptr::null_mut()));
        assert!(reg.register(&raw mut z1));
        assert!(reg.register(&raw mut z2));
        // Duplicate register is a no-op and does not duplicate.
        assert!(reg.register(&raw mut z1));
        assert!(reg.register(&raw mut z3));
        assert_eq!(reg.len(), 3);
        assert!(reg.contains(&raw const z2));

        let mut out = [core::ptr::null_mut(); 8];
        assert_eq!(reg.list(&mut out), 3);
        assert_eq!(out[0], &raw mut z1);
        assert_eq!(out[1], &raw mut z2);
        assert_eq!(out[2], &raw mut z3);

        assert!(reg.unregister(&raw mut z2));
        assert!(!reg.unregister(&raw mut z2));
        assert!(!reg.contains(&raw const z2));
        assert_eq!(reg.list(&mut out), 2);
        assert_eq!(out[0], &raw mut z1);
        assert_eq!(out[1], &raw mut z3);
    }

    #[test]
    fn registry_names_are_copied_and_clearable() {
        let mut z1 = MallocZone::zeroed();
        let mut z2 = MallocZone::zeroed();
        let mut reg = ZoneRegistry::new();
        reg.register(&raw mut z1);
        reg.register(&raw mut z2);

        let mut buf = *b"MyZone\0";
        // SAFETY: valid zone and NUL-terminated buffer.
        unsafe {
            assert!(reg.set_name(&raw mut z2, buf.as_ptr()));
            // Mutating caller's buffer does not affect stored name.
            buf[0] = b'X';
            assert_eq!(buf[0], b'X');
            let name_ptr = reg.get_name(&raw const z2);
            let len = cstr::strlen(name_ptr);
            assert_eq!(core::slice::from_raw_parts(name_ptr, len), b"MyZone");

            // Unregistering z1 shifts `order` but must not break z2's name pointer.
            assert!(reg.unregister(&raw mut z1));
            let after_ptr = reg.get_name(&raw const z2);
            assert_eq!(after_ptr, name_ptr);
            assert_eq!(z2.zone_name, name_ptr);

            // NULL clears the name.
            assert!(reg.set_name(&raw mut z2, core::ptr::null()));
            assert!(reg.get_name(&raw const z2).is_null());
            assert!(z2.zone_name.is_null());
        }
    }

    #[test]
    fn registry_name_truncation() {
        let mut z = MallocZone::zeroed();
        let mut reg = ZoneRegistry::new();
        reg.register(&raw mut z);

        let mut long = [b'a'; 80];
        long[79] = 0;
        // SAFETY: valid zone and NUL-terminated buffer.
        unsafe {
            assert!(reg.set_name(&raw mut z, long.as_ptr()));
            let p = reg.get_name(&raw const z);
            assert_eq!(cstr::strlen(p), MAX_ZONE_NAME - 1);
        }
    }

    #[test]
    fn registry_from_ptr_and_unregistered() {
        let mut z1 = MallocZone::zeroed();
        z1.size = Some(stub_size_tag);
        z1.reserved1 = 0x1111 as *mut c_void;

        let mut z2 = MallocZone::zeroed();
        z2.size = Some(stub_size_tag);
        z2.reserved1 = 0x2222 as *mut c_void;

        let mut reg = ZoneRegistry::new();
        reg.register(&raw mut z1);
        reg.register(&raw mut z2);

        // SAFETY: stub_size_tag only compares pointer values.
        unsafe {
            assert!(reg.from_ptr(core::ptr::null()).is_null());
            assert!(reg.from_ptr(0x9999 as *const c_void).is_null());
            assert_eq!(reg.from_ptr(0x1111 as *const c_void), &raw mut z1);
            assert_eq!(reg.from_ptr(0x2222 as *const c_void), &raw mut z2);

            // After unregistering z2, its blocks are no longer found.
            assert!(reg.unregister(&raw mut z2));
            assert!(reg.from_ptr(0x2222 as *const c_void).is_null());
        }
    }

    #[test]
    fn registry_capacity_limit() {
        let mut zones = [MallocZone::zeroed(); MAX_ZONES + 1];
        let mut reg = ZoneRegistry::new();
        for z in &mut zones[..MAX_ZONES] {
            assert!(reg.register(z as *mut MallocZone));
        }
        assert!(!reg.register(&raw mut zones[MAX_ZONES]));
        assert_eq!(reg.len(), MAX_ZONES);
    }

    #[test]
    fn mstats_default() {
        let s = Mstats::default();
        assert_eq!(s.bytes_total, 0);
        assert_eq!(s.chunks_used, 0);
        assert_eq!(s.bytes_used, 0);
        assert_eq!(s.chunks_free, 0);
        assert_eq!(s.bytes_free, 0);
    }
}
