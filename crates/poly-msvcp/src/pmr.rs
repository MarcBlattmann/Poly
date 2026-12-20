//! Host-testable logic for `msvcp140_1.dll` (`std::pmr` memory resources):
//! `_Aligned_get_default_resource.yaml`, `_Aligned_new_delete_resource.yaml`,
//! `null_memory_resource.yaml`.

use core::sync::atomic::{AtomicUsize, Ordering};

/// `__STDCPP_DEFAULT_NEW_ALIGNMENT__` on x64 (`16` bytes).
pub const DEFAULT_NEW_ALIGNMENT: usize = 16;

/// Which kind of `new_delete_resource` is being used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceKind {
    /// Over-aligned requests (`align > 16`) use aligned allocation.
    Aligned,
    /// Only alignments `<= 16` are supported; `align > 16` fails with `bad_alloc`.
    Unaligned,
}

/// How an allocation request should be satisfied by the DLL's CRT heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocPlan {
    /// Plain `malloc(size)` (returns at least 16-byte aligned on x64).
    Plain(usize),
    /// Over-aligned `_aligned_malloc(size, align)`.
    OverAligned { size: usize, align: usize },
}

/// Decide how to execute `do_allocate(bytes, align)` for a `new_delete_resource`.
/// Returns `None` when the request must throw `std::bad_alloc`.
pub fn plan_allocate(kind: ResourceKind, bytes: usize, align: usize) -> Option<AllocPlan> {
    // Reject impossible sizes (overflow / above half address space).
    if bytes > isize::MAX as usize {
        return None;
    }
    let eff_align = align.max(1);
    if !eff_align.is_power_of_two() {
        return None;
    }
    // `allocate(0, 1)` must return a valid non-null pointer; `malloc(1)` guarantees that.
    let alloc_size = bytes.max(1);
    if eff_align > DEFAULT_NEW_ALIGNMENT {
        match kind {
            ResourceKind::Aligned => {
                // Ensure `_aligned_malloc`'s internal `size + align + 8` cannot overflow `isize::MAX`.
                if alloc_size
                    .checked_add(eff_align)
                    .and_then(|n| n.checked_add(8))
                    .is_none_or(|n| n > isize::MAX as usize)
                {
                    return None;
                }
                Some(AllocPlan::OverAligned { size: alloc_size, align: eff_align })
            }
            ResourceKind::Unaligned => None,
        }
    } else {
        Some(AllocPlan::Plain(alloc_size))
    }
}

/// Whether `do_deallocate(p, bytes, align)` should call `_aligned_free` instead of `free`.
pub fn is_over_aligned(kind: ResourceKind, align: usize) -> bool {
    kind == ResourceKind::Aligned && align > DEFAULT_NEW_ALIGNMENT
}

/// Process-wide shared default memory resource pointer (`0` = unset).
/// Both aligned and unaligned `get`/`set` share this single atomic slot.
#[derive(Debug)]
pub struct DefaultSlot {
    ptr: AtomicUsize,
}

impl DefaultSlot {
    pub const fn new() -> Self {
        Self { ptr: AtomicUsize::new(0) }
    }

    /// Read the current default resource, falling back to `fallback` when unset (`0`).
    pub fn get(&self, fallback: usize) -> usize {
        let cur = self.ptr.load(Ordering::Acquire);
        if cur == 0 { fallback } else { cur }
    }

    /// Replace the stored default resource (`0` clears it to unset) and return the previous
    /// value, using `fallback` if it was previously unset.
    pub fn set(&self, new_val: usize, fallback: usize) -> usize {
        let prev = self.ptr.swap(new_val, Ordering::AcqRel);
        if prev == 0 { fallback } else { prev }
    }
}

impl Default for DefaultSlot {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_default_slot_semantics() {
        const ALIGNED_ND: usize = 0x1000;
        const UNALIGNED_ND: usize = 0x2000;
        const CUSTOM_1: usize = 0x3000;
        const CUSTOM_2: usize = 0x4000;

        let slot = DefaultSlot::new();
        // Initially unset: each kind sees its own new/delete resource.
        assert_eq!(slot.get(ALIGNED_ND), ALIGNED_ND);
        assert_eq!(slot.get(UNALIGNED_ND), UNALIGNED_ND);

        // Setting via unaligned returns unaligned fallback; both getters now observe CUSTOM_1.
        assert_eq!(slot.set(CUSTOM_1, UNALIGNED_ND), UNALIGNED_ND);
        assert_eq!(slot.get(ALIGNED_ND), CUSTOM_1);
        assert_eq!(slot.get(UNALIGNED_ND), CUSTOM_1);

        // Setting via aligned returns CUSTOM_1; both getters now observe CUSTOM_2.
        assert_eq!(slot.set(CUSTOM_2, ALIGNED_ND), CUSTOM_1);
        assert_eq!(slot.get(ALIGNED_ND), CUSTOM_2);
        assert_eq!(slot.get(UNALIGNED_ND), CUSTOM_2);

        // Setting same resource twice returns itself.
        assert_eq!(slot.set(CUSTOM_2, ALIGNED_ND), CUSTOM_2);

        // Clearing with null (0) returns CUSTOM_2 and restores per-kind defaults.
        assert_eq!(slot.set(0, ALIGNED_ND), CUSTOM_2);
        assert_eq!(slot.get(ALIGNED_ND), ALIGNED_ND);
        assert_eq!(slot.get(UNALIGNED_ND), UNALIGNED_ND);

        // Clearing when already unset returns caller's fallback.
        assert_eq!(slot.set(0, ALIGNED_ND), ALIGNED_ND);
        assert_eq!(slot.set(0, UNALIGNED_ND), UNALIGNED_ND);
    }

    #[test]
    fn allocate_plans() {
        // Zero bytes gets a 1-byte allocation so pointer is non-null.
        assert_eq!(plan_allocate(ResourceKind::Aligned, 0, 1), Some(AllocPlan::Plain(1)));
        assert_eq!(plan_allocate(ResourceKind::Aligned, 200, 16), Some(AllocPlan::Plain(200)));
        assert_eq!(plan_allocate(ResourceKind::Aligned, 64, 32), Some(AllocPlan::OverAligned { size: 64, align: 32 }));
        assert_eq!(
            plan_allocate(ResourceKind::Aligned, 16, 65536),
            Some(AllocPlan::OverAligned { size: 16, align: 65536 })
        );
        // Unaligned rejects alignments > 16.
        for a in [1, 2, 4, 8, 16] {
            assert_eq!(plan_allocate(ResourceKind::Unaligned, 32, a), Some(AllocPlan::Plain(32)));
        }
        for a in [32, 64, 4096] {
            assert_eq!(plan_allocate(ResourceKind::Unaligned, 32, a), None);
        }
        // Huge sizes fail on both.
        assert_eq!(plan_allocate(ResourceKind::Aligned, 0xFFFF_FFFF_FFFF_FFF0, 16), None);
        assert_eq!(plan_allocate(ResourceKind::Aligned, 0xFFFF_FFFF_FFFF_FFF0, 64), None);
        assert_eq!(plan_allocate(ResourceKind::Unaligned, 0xFFFF_FFFF_FFFF_FFF0, 8), None);
        // Over-aligned deallocate check.
        assert!(!is_over_aligned(ResourceKind::Aligned, 16));
        assert!(is_over_aligned(ResourceKind::Aligned, 32));
        assert!(!is_over_aligned(ResourceKind::Unaligned, 32));
    }
}
