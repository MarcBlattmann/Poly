//! Mapping: mmap, munmap, mprotect and mremap, and the region rewrite they share.

use super::*;

impl<F: Clone + PartialEq> VmMap<F> {
    /// Create a mapping (`mmap`). Returns its address and, for
    /// [`Placement::Fixed`], the regions it replaced.
    ///
    /// Errors, checked in this order: zero length ([`Error::Invalid`]);
    /// `prot` beyond `max_prot` ([`Error::Access`]); a file offset that is
    /// not page-aligned ([`Error::Invalid`]); a length that does not fit in
    /// the address space ([`Error::NoMemory`]); a file offset plus length
    /// that overflows ([`Error::Overflow`]); for fixed placements a
    /// misaligned address ([`Error::Invalid`]), an address below
    /// [`Layout::min_addr`] ([`Error::Permission`]), a range past
    /// [`Layout::max_addr`] ([`Error::NoMemory`]), an occupied range for
    /// [`Placement::FixedNoReplace`] ([`Error::Exists`]); no hole large
    /// enough, or too many regions ([`Error::NoMemory`]).
    pub fn map(&mut self, req: MapRequest<F>) -> Result<Mapped<F>, Error> {
        self.map_within(req, None)
    }

    /// [`VmMap::map`] for `MAP_32BIT`: a mapping without a fixed address
    /// ([`Placement::Hint`]) must end at or below `limit` (2 GiB, [`LOW_2G`]);
    /// it goes at the hint if that range is free, else in the lowest hole at
    /// or above [`LOW_SEARCH_BASE`], else the lowest one below it. With
    /// nothing free there it fails with [`Error::NoMemory`]. Fixed
    /// placements ignore `limit` (mmap(2): `MAP_32BIT` is ignored with
    /// `MAP_FIXED`).
    pub fn map_below(&mut self, req: MapRequest<F>, limit: u64) -> Result<Mapped<F>, Error> {
        self.map_within(req, Some(limit))
    }

    fn map_within(&mut self, req: MapRequest<F>, below: Option<u64>) -> Result<Mapped<F>, Error> {
        let MapRequest { placement, len, prot, max_prot, backing } = req;
        if len == 0 {
            return Err(Error::Invalid);
        }
        if !max_prot.contains(prot) {
            return Err(Error::Access);
        }
        if let Backing::File { offset, .. } = backing
            && !is_page_aligned(offset)
        {
            return Err(Error::Invalid);
        }
        let len = page_up(len).ok_or(Error::NoMemory)?;
        if len > self.layout.max_addr - self.layout.min_addr {
            return Err(Error::NoMemory);
        }
        if let Backing::File { offset, .. } = backing
            && offset.checked_add(len).is_none()
        {
            return Err(Error::Overflow);
        }
        let addr = match placement {
            Placement::Fixed(addr) | Placement::FixedNoReplace(addr) => {
                if !is_page_aligned(addr) {
                    return Err(Error::Invalid);
                }
                if addr < self.layout.min_addr {
                    return Err(Error::Permission);
                }
                if addr.checked_add(len).is_none_or(|end| end > self.layout.max_addr) {
                    return Err(Error::NoMemory);
                }
                if matches!(placement, Placement::FixedNoReplace(_))
                    && self.regions_in(addr, addr + len).next().is_some()
                {
                    return Err(Error::Exists);
                }
                if self.is_sealed(addr, addr + len) {
                    return Err(Error::Permission);
                }
                addr
            }
            Placement::Hint(hint) => match below {
                None => self.place(hint, len),
                Some(limit) => self.place_below(hint, len, limit),
            }
            .ok_or(Error::NoMemory)?,
        };
        let vma = Vma {
            start: addr,
            end: addr + len,
            prot,
            max_prot,
            kind: Kind::Normal,
            backing,
            wipe_on_fork: false,
            locked: self.lock_future.is_some(),
            sealed: false,
            uffd: 0,
            name: None,
        };
        let replaced = self.rewrite(addr, addr + len, Op::Insert(vma))?;
        Ok(Mapped { addr, replaced })
    }

    /// Remove every mapping in `[addr, addr + len)` (`munmap`), splitting
    /// regions that straddle the ends. Holes are fine. Returns the removed
    /// parts in address order; the kernel unmaps their pages.
    ///
    /// Errors: a misaligned `addr`, a zero length or a range that leaves the
    /// address space ([`Error::Invalid`]); a split that would exceed the map
    /// count ([`Error::NoMemory`]).
    pub fn unmap(&mut self, addr: u64, len: u64) -> Result<Vec<Vma<F>>, Error> {
        if !is_page_aligned(addr) || len == 0 {
            return Err(Error::Invalid);
        }
        let end = page_up(len).and_then(|len| addr.checked_add(len)).ok_or(Error::Invalid)?;
        if end > self.layout.max_addr {
            return Err(Error::Invalid);
        }
        if self.is_sealed(addr, end) {
            return Err(Error::Permission);
        }
        self.rewrite(addr, end, Op::Remove)
    }

    /// Change the protection of `[addr, addr + len)` (`mprotect`). A zero
    /// length succeeds without doing anything. The kernel then updates the
    /// present pages in the range (see the crate docs).
    ///
    /// Errors: a misaligned `addr` ([`Error::Invalid`]); a range that leaves
    /// the address space or contains unmapped pages ([`Error::NoMemory`],
    /// checked before the next one); `prot` beyond some region's
    /// [`Vma::max_prot`] ([`Error::Access`]); too many regions
    /// ([`Error::NoMemory`]).
    pub fn protect(&mut self, addr: u64, len: u64, prot: Prot) -> Result<(), Error> {
        if !is_page_aligned(addr) {
            return Err(Error::Invalid);
        }
        if len == 0 {
            return Ok(());
        }
        let end = page_up(len).and_then(|len| addr.checked_add(len)).ok_or(Error::NoMemory)?;
        if end > self.layout.max_addr {
            return Err(Error::NoMemory);
        }
        let range = self.overlap_bounds(addr, end);
        let slice = &self.vmas[range.clone()];
        let mut covered = addr;
        let mut allowed = true;
        let mut sealed = false;
        let mut all_same = true;
        for v in slice {
            if v.start > covered {
                return Err(Error::NoMemory);
            }
            allowed &= v.max_prot.contains(prot);
            sealed |= v.sealed;
            all_same &= v.prot == prot;
            covered = v.end;
        }
        if covered < end {
            return Err(Error::NoMemory);
        }
        if sealed {
            return Err(Error::Permission);
        }
        if !allowed {
            return Err(Error::Access);
        }
        if all_same {
            return Ok(());
        }
        // Fast path: exact single-VMA re-protect that neither splits nor merges.
        if range.len() == 1 {
            let idx = range.start;
            let v = &self.vmas[idx];
            if v.start == addr && v.end == end {
                let mut updated = v.clone();
                updated.prot = prot;
                let merges_left = idx > 0 && self.vmas[idx - 1].can_merge(&updated);
                let merges_right = idx + 1 < self.vmas.len() && updated.can_merge(&self.vmas[idx + 1]);
                if !merges_left && !merges_right {
                    self.vmas[idx].prot = prot;
                    *self.last_idx.get_mut() = idx;
                    return Ok(());
                }
            }
        }
        self.rewrite(addr, end, Op::Protect(prot)).map(|_| ())
    }

    /// Resize the mapping `[old, old + old_len)` to `new_len` bytes, moving
    /// it if `how` allows (`mremap`). Lengths are rounded up to pages.
    ///
    /// The range must lie inside one region of [`Kind::Normal`] (the break
    /// area and the stack are not remapped; they are the kernel's to grow).
    /// Shrinking removes the end of the range. Growing extends the region
    /// in place when the range ends where the region does and the space
    /// after it is free; otherwise, with [`RemapPlacement::MayMove`], the
    /// range moves to a free hole of the new size (search order as for
    /// [`VmMap::map`]) and grows there, the rest of the old region staying
    /// where it was. The moved part keeps its protection and backing (a
    /// file mapping keeps its offset; the grown pages continue the file).
    /// [`RemapPlacement::Fixed`] moves it to that address in every case,
    /// replacing whatever was there.
    ///
    /// Errors, in this order (mremap(2)): a misaligned `old` or a zero
    /// `new_len` ([`Error::Invalid`]), a zero `old_len` (Poly does not
    /// duplicate shared mappings: [`Error::Invalid`]); a range outside
    /// the address space or not inside one region, or in the break area or
    /// the stack ([`Error::Fault`]); for `Fixed`, a misaligned address or a
    /// new range overlapping the old one ([`Error::Invalid`]) or leaving the
    /// address space ([`Error::NoMemory`]); no room to grow in place without
    /// `MayMove`, no hole, or too many regions ([`Error::NoMemory`]). Nothing
    /// changes on error.
    pub fn remap(&mut self, old: u64, old_len: u64, new_len: u64, how: RemapPlacement) -> Result<Remap<F>, Error> {
        if !is_page_aligned(old) || new_len == 0 || old_len == 0 {
            return Err(Error::Invalid);
        }
        let old_len = page_up(old_len).ok_or(Error::Fault)?;
        let new_len = page_up(new_len).ok_or(Error::NoMemory)?;
        let old_end = old.checked_add(old_len).ok_or(Error::Fault)?;
        let vma = self.find(old).filter(|v| v.end >= old_end && v.kind == Kind::Normal).ok_or(Error::Fault)?.clone();
        if let RemapPlacement::Fixed(to) = how {
            if !is_page_aligned(to) {
                return Err(Error::Invalid);
            }
            let to_end = to.checked_add(new_len).ok_or(Error::NoMemory)?;
            if to < old_end && old < to_end {
                return Err(Error::Invalid);
            }
            if to < self.layout.min_addr || to_end > self.layout.max_addr {
                return Err(Error::NoMemory);
            }
            if self.is_sealed(to, to_end) {
                return Err(Error::Permission);
            }
        }
        if vma.sealed {
            return Err(Error::Permission);
        }
        // Fast path: in-place shrink or in-place grow uses a single atomic rewrite,
        // avoiding cloning the entire address space.
        if !matches!(how, RemapPlacement::Fixed(_)) {
            if new_len == old_len {
                return Ok(Remap { addr: old, moved: None, removed: Vec::new() });
            }
            if new_len < old_len {
                let removed = self.rewrite(old + new_len, old_end, Op::Remove)?;
                return Ok(Remap { addr: old, moved: None, removed });
            }
            if vma.end == old_end
                && old.checked_add(new_len).is_some_and(|end| end <= self.layout.max_addr && self.is_free(old_end, end))
            {
                let grown = vma.clip(old, old_end);
                let tail =
                    Vma { start: old_end, end: old + new_len, backing: shifted(&grown.backing, old_len), ..grown };
                self.rewrite(old_end, old + new_len, Op::Insert(tail))?;
                return Ok(Remap { addr: old, moved: None, removed: Vec::new() });
            }
            if matches!(how, RemapPlacement::InPlace) {
                return Err(Error::NoMemory);
            }
        }
        // Moving remap: work on a copy so an error half-way changes nothing.
        let mut next = self.clone();
        let mut removed = Vec::new();
        let kept = old_len.min(new_len);
        if new_len < old_len {
            removed.extend(next.rewrite(old + new_len, old_end, Op::Remove)?);
        }
        let to = match how {
            RemapPlacement::Fixed(to) => to,
            RemapPlacement::MayMove => next.place(0, new_len).ok_or(Error::NoMemory)?,
            RemapPlacement::InPlace => return Err(Error::NoMemory),
        };
        // Move: the kept part leaves its place (its pages move, nothing is
        // freed), the destination is cleared and gets the region.
        let part = vma.clip(old, old + kept);
        next.rewrite(old, old + kept, Op::Remove)?;
        let moved = Vma { start: to, end: to + new_len, ..part };
        removed.extend(next.rewrite(to, to + new_len, Op::Insert(moved))?);
        *self = next;
        Ok(Remap { addr: to, moved: Some(Move { from: old, to, len: kept }), removed })
    }

    /// Apply `op` to `[start, end)`: split the regions that straddle the
    /// ends, remove, replace or re-protect the inside, and merge what now
    /// fits together, including the neighbours just outside the range.
    /// Returns the parts that were removed or replaced. Fails, changing
    /// nothing, if the result would exceed the map count.
    pub(super) fn rewrite(&mut self, start: u64, end: u64, op: Op<F>) -> Result<Vec<Vma<F>>, Error> {
        debug_assert!(start < end && is_page_aligned(start) && is_page_aligned(end));
        // Everything that overlaps `[start, end)`, plus neighbours touching it.
        let first_ge = self.starts.partition_point(|&s| s < start);
        let lo = if first_ge > 0 && self.vmas[first_ge - 1].end >= start { first_ge - 1 } else { first_ge };
        let mut hi = first_ge;
        while hi < self.starts.len() && self.starts[hi] <= end {
            hi += 1;
        }

        // Fast path 1: non-overlapping insert (common `mmap` / `brk` grow).
        if let Op::Insert(ref vma) = op {
            let has_overlap = self.vmas[lo..hi].iter().any(|v| v.end > start && v.start < end);
            if !has_overlap {
                let left_idx = (lo < hi && self.vmas[lo].end == start).then_some(lo);
                let right_idx = (lo < hi && self.vmas[hi - 1].start == end).then(|| hi - 1);
                let merges_left = left_idx.is_some_and(|i| self.vmas[i].can_merge(vma));
                let merges_right = right_idx.is_some_and(|i| vma.can_merge(&self.vmas[i]));
                if merges_left && merges_right {
                    let li = left_idx.unwrap();
                    let ri = right_idx.unwrap();
                    self.vmas[li].end = self.vmas[ri].end;
                    self.starts.remove(ri);
                    self.vmas.remove(ri);
                    *self.last_idx.get_mut() = li;
                    return Ok(Vec::new());
                }
                if merges_left {
                    let li = left_idx.unwrap();
                    self.vmas[li].end = vma.end;
                    *self.last_idx.get_mut() = li;
                    return Ok(Vec::new());
                }
                if merges_right {
                    let ri = right_idx.unwrap();
                    let Op::Insert(vma) = op else { unreachable!() };
                    self.starts[ri] = vma.start;
                    self.vmas[ri].start = vma.start;
                    self.vmas[ri].backing = vma.backing;
                    *self.last_idx.get_mut() = ri;
                    return Ok(Vec::new());
                }
                if self.vmas.len() + 1 > self.layout.max_map_count {
                    return Err(Error::NoMemory);
                }
                let ins = if left_idx.is_some() { lo + 1 } else { lo };
                let Op::Insert(vma) = op else { unreachable!() };
                self.starts.insert(ins, vma.start);
                self.vmas.insert(ins, vma);
                *self.last_idx.get_mut() = ins;
                return Ok(Vec::new());
            }
        }

        // Fast path 2: removing an exact whole VMA (`munmap` of a mapped region).
        if matches!(op, Op::Remove) {
            let mut exact = None;
            let mut overlap_count = 0usize;
            for (offset, v) in self.vmas[lo..hi].iter().enumerate() {
                if v.end > start && v.start < end {
                    overlap_count += 1;
                    if v.start == start && v.end == end {
                        exact = Some(lo + offset);
                    }
                }
            }
            if overlap_count == 0 {
                return Ok(Vec::new());
            }
            if overlap_count == 1
                && let Some(idx) = exact
            {
                self.starts.remove(idx);
                let removed = self.vmas.remove(idx);
                *self.last_idx.get_mut() = idx.saturating_sub(1);
                return Ok(alloc::vec![removed]);
            }
        }

        // Fast path 3: `Op::Protect` splitting a single interior VMA or merging 3 back into 1.
        if let Op::Protect(prot) = op {
            let affected = hi - lo;
            if affected == 1 {
                let v = &self.vmas[lo];
                if v.start < start && v.end > end && v.prot != prot {
                    if self.vmas.len() + 2 > self.layout.max_map_count {
                        return Err(Error::NoMemory);
                    }
                    let mid = Vma { prot, ..v.clip(start, end) };
                    let right = v.clip(end, v.end);
                    self.vmas[lo].end = start;
                    self.starts.splice(lo + 1..lo + 1, [mid.start, right.start]);
                    self.vmas.splice(lo + 1..lo + 1, [mid, right]);
                    *self.last_idx.get_mut() = lo + 1;
                    return Ok(Vec::new());
                }
            } else if affected == 3
                && self.vmas[lo].end == start
                && self.vmas[lo + 1].start == start
                && self.vmas[lo + 1].end == end
                && self.vmas[lo + 2].start == end
            {
                let mut mid = self.vmas[lo + 1].clone();
                mid.prot = prot;
                if self.vmas[lo].can_merge(&mid) {
                    mid.start = self.vmas[lo].start;
                    mid.backing = self.vmas[lo].backing.clone();
                    if mid.can_merge(&self.vmas[lo + 2]) {
                        self.vmas[lo].end = self.vmas[lo + 2].end;
                        self.starts.drain(lo + 1..lo + 3);
                        self.vmas.drain(lo + 1..lo + 3);
                        *self.last_idx.get_mut() = lo;
                        return Ok(Vec::new());
                    }
                }
            }
        }

        let affected = hi - lo;
        let mut pieces = Vec::with_capacity(affected + 2);
        let mut removed = Vec::new();
        for v in &self.vmas[lo..hi] {
            if v.end <= start || v.start >= end {
                pieces.push(v.clone());
                continue;
            }
            if v.start < start {
                pieces.push(v.clip(v.start, start));
            }
            let inside = v.clip(v.start.max(start), v.end.min(end));
            match op {
                Op::Protect(prot) => pieces.push(Vma { prot, ..inside }),
                Op::WipeOnFork(wipe_on_fork) => pieces.push(Vma { wipe_on_fork, ..inside }),
                Op::Lock(locked) => pieces.push(Vma { locked, ..inside }),
                Op::Seal => pieces.push(Vma { sealed: true, ..inside }),
                Op::MaxProt(max) => {
                    let max_prot = inside.max_prot.intersect(max);
                    pieces.push(Vma { max_prot, prot: inside.prot.intersect(max_prot), ..inside })
                }
                Op::UserFault(uffd) => pieces.push(Vma { uffd, ..inside }),
                Op::Name(ref name) => pieces.push(Vma { name: name.clone(), ..inside }),
                Op::Remove | Op::Insert(_) => removed.push(inside),
            }
            if v.end > end {
                pieces.push(v.clip(end, v.end));
            }
        }
        if let Op::Insert(vma) = op {
            let at = pieces.partition_point(|p| p.start < vma.start);
            pieces.insert(at, vma);
        }

        // Merge in-place inside `pieces`.
        let mut write = 0usize;
        for read in 0..pieces.len() {
            if write > 0 && pieces[write - 1].can_merge(&pieces[read]) {
                pieces[write - 1].end = pieces[read].end;
            } else {
                if write != read {
                    pieces.swap(write, read);
                }
                write += 1;
            }
        }
        pieces.truncate(write);

        if self.vmas.len() - affected + pieces.len() > self.layout.max_map_count {
            return Err(Error::NoMemory);
        }

        if pieces.len() == affected {
            for (dst_s, (dst_v, src)) in self.starts[lo..hi].iter_mut().zip(self.vmas[lo..hi].iter_mut().zip(pieces)) {
                *dst_s = src.start;
                *dst_v = src;
            }
        } else {
            self.starts.splice(lo..hi, pieces.iter().map(|v| v.start));
            self.vmas.splice(lo..hi, pieces);
        }
        *self.last_idx.get_mut() = lo.min(self.vmas.len().saturating_sub(1));
        Ok(removed)
    }
}
