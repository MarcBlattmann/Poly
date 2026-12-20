//! `qsort` (iterative heapsort: O(n log n) worst-case, zero heap allocation),
//! `bsearch`, and `div` (C11 7.22.5 / 7.22.6).

use core::ptr;

/// Result of integer division (`div_t` from `<stdlib.h>`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DivT {
    pub quot: i32,
    pub rem: i32,
}

/// `div(numer, denom)`: returns quotient and remainder with truncation toward zero.
pub const fn div(numer: i32, denom: i32) -> DivT {
    DivT { quot: numer.wrapping_div(denom), rem: numer.wrapping_rem(denom) }
}

/// Swaps `width` bytes between `a` and `b` without heap allocation.
///
/// # Safety
/// Both `a` and `b` must be valid for reads and writes of `width` bytes, and
/// if `a != b` the two regions must not overlap.
unsafe fn swap_bytes(a: *mut u8, b: *mut u8, width: usize) {
    if a == b || width == 0 {
        return;
    }
    let mut tmp = [0u8; 64];
    let mut off = 0;
    while off < width {
        let chunk = (width - off).min(tmp.len());
        // SAFETY: caller guarantees `a` and `b` are disjoint and valid for `width` bytes.
        unsafe {
            ptr::copy_nonoverlapping(a.add(off), tmp.as_mut_ptr(), chunk);
            ptr::copy_nonoverlapping(b.add(off), a.add(off), chunk);
            ptr::copy_nonoverlapping(tmp.as_ptr(), b.add(off), chunk);
        }
        off += chunk;
    }
}

/// Restores the max-heap property for subtree rooted at `start` within
/// `[0, end)`.
///
/// # Safety
/// `base` must point to at least `end * width` valid, initialized bytes.
unsafe fn sift_down<F>(base: *mut u8, start: usize, end: usize, width: usize, compar: &mut F)
where
    F: FnMut(*const u8, *const u8) -> i32,
{
    let mut root = start;
    while let Some(left) = root.checked_mul(2).and_then(|v| v.checked_add(1)) {
        if left >= end {
            break;
        }
        let mut largest = root;
        // SAFETY: `largest` and `left` are strictly less than `end`.
        if unsafe { compar(base.add(largest * width), base.add(left * width)) } < 0 {
            largest = left;
        }
        if let Some(right) = left.checked_add(1)
            && right < end
        {
            // SAFETY: `largest` and `right` are strictly less than `end`.
            if unsafe { compar(base.add(largest * width), base.add(right * width)) } < 0 {
                largest = right;
            }
        }
        if largest == root {
            break;
        }
        // SAFETY: `root != largest`, both are distinct element indices `< end`.
        unsafe {
            swap_bytes(base.add(root * width), base.add(largest * width), width);
        }
        root = largest;
    }
}

/// Sorts `nel` elements of size `width` starting at `base` using an iterative
/// heapsort (O(n log n) worst-case, O(1) stack space, zero heap allocation).
///
/// # Safety
/// If `nel > 1 && width > 0`, `base` must be valid for reads and writes of
/// `nel * width` bytes and `compar` must define a strict weak ordering.
pub unsafe fn qsort_by<F>(base: *mut u8, nel: usize, width: usize, mut compar: F)
where
    F: FnMut(*const u8, *const u8) -> i32,
{
    if nel <= 1 || width == 0 {
        return;
    }
    // Build max-heap.
    let mut start = nel / 2;
    while start > 0 {
        start -= 1;
        // SAFETY: caller guarantees `base` has `nel * width` valid bytes.
        unsafe {
            sift_down(base, start, nel, width, &mut compar);
        }
    }
    // Extract maximum element repeatedly.
    let mut end = nel;
    while end > 1 {
        end -= 1;
        // SAFETY: `0` and `end` are distinct indices `< nel`.
        unsafe {
            swap_bytes(base, base.add(end * width), width);
            sift_down(base, 0, end, width, &mut compar);
        }
    }
}

/// C-ABI `qsort`.
///
/// # Safety
/// Same requirements as [`qsort_by`].
pub unsafe fn qsort(
    base: *mut u8,
    nel: usize,
    width: usize,
    compar: unsafe extern "C" fn(*const u8, *const u8) -> i32,
) {
    // SAFETY: caller guarantees `base` and `compar` satisfy `qsort_by`'s contract.
    unsafe {
        qsort_by(base, nel, width, |a, b| compar(a, b));
    }
}

/// Searches a sorted array of `nel` elements of size `width` starting at `base`
/// for an element matching `key`. Returns null if not found.
///
/// # Safety
/// If `nel > 0 && width > 0`, `base` must be valid for reads of `nel * width`
/// bytes and sorted according to `compar`, and `key` must be valid for `compar`.
pub unsafe fn bsearch_by<F>(key: *const u8, base: *const u8, nel: usize, width: usize, mut compar: F) -> *mut u8
where
    F: FnMut(*const u8, *const u8) -> i32,
{
    if nel == 0 || width == 0 {
        return ptr::null_mut();
    }
    let mut lo = 0;
    let mut hi = nel;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        // SAFETY: `mid < nel`, so `base.add(mid * width)` is in bounds.
        let elem = unsafe { base.add(mid * width) };
        let cmp = compar(key, elem);
        if cmp < 0 {
            hi = mid;
        } else if cmp > 0 {
            lo = mid + 1;
        } else {
            return elem.cast_mut();
        }
    }
    ptr::null_mut()
}

/// C-ABI `bsearch`.
///
/// # Safety
/// Same requirements as [`bsearch_by`].
pub unsafe fn bsearch(
    key: *const u8,
    base: *const u8,
    nel: usize,
    width: usize,
    compar: unsafe extern "C" fn(*const u8, *const u8) -> i32,
) -> *mut u8 {
    // SAFETY: caller guarantees `key`, `base`, and `compar` satisfy `bsearch_by`'s contract.
    unsafe { bsearch_by(key, base, nel, width, |k, e| compar(k, e)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn cmp_i32(a: *const u8, b: *const u8) -> i32 {
        // SAFETY: test passes pointers to aligned `i32` elements.
        let (x, y) = unsafe { (*(a as *const i32), *(b as *const i32)) };
        x.cmp(&y) as i32
    }

    #[test]
    fn qsort_edge_cases_and_i32() {
        // Empty / single element tolerate null or trivial slices.
        // SAFETY: nel == 0 and width == 4; qsort returns immediately.
        unsafe { qsort(ptr::null_mut(), 0, 4, cmp_i32) };

        let mut single = [42i32];
        // SAFETY: single element slice is valid for 4 bytes.
        unsafe { qsort(single.as_mut_ptr().cast(), single.len(), 4, cmp_i32) };
        assert_eq!(single, [42]);

        let mut data = [9i32, -3, 7, 7, 0, -100, 50, 1, 2, -3, 8, 4];
        // SAFETY: `data` has 12 valid `i32` elements.
        unsafe { qsort(data.as_mut_ptr().cast(), data.len(), 4, cmp_i32) };
        assert_eq!(data, [-100, -3, -3, 0, 1, 2, 4, 7, 7, 8, 9, 50]);
    }

    #[test]
    fn qsort_large_struct_exceeds_stack_chunk() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        struct Big {
            key: i32,
            payload: [u8; 100],
        }
        let mut items =
            [Big { key: 3, payload: [3; 100] }, Big { key: 1, payload: [1; 100] }, Big { key: 2, payload: [2; 100] }];
        let width = core::mem::size_of::<Big>();
        // SAFETY: `items` is a contiguous array of 3 `Big` structs.
        unsafe {
            qsort_by(items.as_mut_ptr().cast(), items.len(), width, |a, b| {
                // SAFETY: `qsort_by` passes pointers to elements of `items`.
                let (x, y) = ((*(a as *const Big)).key, (*(b as *const Big)).key);
                x.cmp(&y) as i32
            });
        }
        assert_eq!(items.map(|x| x.key), [1, 2, 3]);
        assert!(items[0].payload.iter().all(|&b| b == 1));
        assert!(items[2].payload.iter().all(|&b| b == 3));
    }

    #[test]
    fn bsearch_finds_and_misses() {
        let arr = [-10i32, -3, 0, 5, 12, 99];
        for (idx, &val) in arr.iter().enumerate() {
            // SAFETY: `val` and `arr` are valid `i32` values and `arr` is sorted.
            let found =
                unsafe { bsearch(core::ptr::from_ref(&val).cast(), arr.as_ptr().cast(), arr.len(), 4, cmp_i32) };
            assert!(!found.is_null());
            // SAFETY: `found` points to an element of `arr`.
            assert_eq!(unsafe { *(found as *const i32) }, val);
            // SAFETY: both pointers are within `arr`.
            assert_eq!(unsafe { found.offset_from(arr.as_ptr().cast()) as usize }, idx * 4);
        }

        let miss = 6i32;
        // SAFETY: `miss` and `arr` are valid `i32` values.
        let found = unsafe { bsearch(core::ptr::from_ref(&miss).cast(), arr.as_ptr().cast(), arr.len(), 4, cmp_i32) };
        assert!(found.is_null());
    }

    #[test]
    fn div_signs() {
        assert_eq!(div(17, 5), DivT { quot: 3, rem: 2 });
        assert_eq!(div(-17, 5), DivT { quot: -3, rem: -2 });
        assert_eq!(div(17, -5), DivT { quot: -3, rem: 2 });
        assert_eq!(div(-17, -5), DivT { quot: 3, rem: -2 });
    }
}
