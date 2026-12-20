//! [`CachedFs`]: a file system seen through the page cache.

use crate::{Core, FsId, FsState, Key, PAGE, PAGE_SIZE, Page, PageCache, PageFrame, PageRef, READAHEAD_PAGES};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::Ordering::Relaxed;
use poly_vfs::lock::RawLock;
use poly_vfs::{
    Attr, DirEntry, Errno, FALLOC_FL_KEEP_SIZE, FALLOC_FL_PUNCH_HOLE, FileSystem, FileType, FsInfo, Ino, MAX_FILE_SIZE,
    NewNode, RenameFlags, Result, SetAttr, SetTime,
};

/// A registered file system: what gets mounted in place of the inner one
/// ([`PageCache::register`]). Regular files' data goes through the cache;
/// the rest passes through to the inner file system.
pub struct CachedFs<F: PageFrame, L: RawLock + Default> {
    core: Arc<Core<F, L>>,
    st: Arc<FsState<L>>,
}

impl<F: PageFrame, L: RawLock + Default> core::fmt::Debug for CachedFs<F, L> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CachedFs").field("id", &self.st.id).field("fs", &self.st.inner.info().name).finish()
    }
}

impl<F: PageFrame, L: RawLock + Default> CachedFs<F, L> {
    pub(crate) fn new(core: Arc<Core<F, L>>, st: Arc<FsState<L>>) -> CachedFs<F, L> {
        CachedFs { core, st }
    }

    /// The id its pages carry in their [`Key`]s.
    pub fn id(&self) -> FsId {
        self.st.id
    }

    /// The file system behind the cache.
    pub fn inner(&self) -> &Arc<dyn FileSystem> {
        &self.st.inner
    }

    /// The cache it is registered with.
    pub fn cache(&self) -> PageCache<F, L> {
        PageCache { core: Arc::clone(&self.core) }
    }

    /// Whether anything changed (data or metadata) since the last call: the
    /// file system needs a `sync`.
    pub fn take_changed(&self) -> bool {
        self.st.changed.swap(false, Relaxed)
    }

    fn changed(&self) {
        self.st.changed.store(true, Relaxed);
    }

    fn key(&self, ino: Ino, index: u64) -> Key {
        Key::new(self.st.id, ino, index)
    }

    /// Page `index` of regular file `ino`, read from the file system if it
    /// is not cached: the frame `read` and `write` use too, for a memory
    /// mapping. `ENXIO` if the page lies wholly past the end of the file,
    /// `EINVAL` for anything but a regular file.
    pub fn page(&self, ino: Ino, index: u64) -> Result<PageRef<F, L>> {
        let lock = self.core.inode_lock(self.st.id, ino);
        let _held = lock.lock();
        let attr = self.st.inner.getattr(ino)?;
        if attr.kind != FileType::Regular {
            return Err(Errno::EINVAL);
        }
        if index >= attr.size.div_ceil(PAGE) {
            return Err(Errno::ENXIO);
        }
        let page = self.get_or_fill(ino, index, attr.size)?;
        Ok(PageRef::new(page, Arc::clone(&self.core)))
    }

    /// Page `index` of `ino` if it is cached; nothing is read.
    pub fn cached_page(&self, ino: Ino, index: u64) -> Option<PageRef<F, L>> {
        self.cache().cached(&self.key(ino, index))
    }

    /// The cached pages of `ino` among the `count` from page `index` on, with
    /// their indexes; nothing is read (see [`PageCache::cached_run`]).
    pub fn cached_run(&self, ino: Ino, index: u64, count: u64) -> Vec<(u64, PageRef<F, L>)> {
        self.cache().cached_run(self.st.id, ino, index, count)
    }

    /// Write back this file system's dirty pages (all, or those of one
    /// inode) to the inner file system, without syncing it. Returns how
    /// many pages were written.
    pub fn writeback(&self, only: Option<Ino>) -> Result<usize> {
        self.core.writeback(&self.st, only)
    }

    /// Drop this file system's clean pages that nobody holds. Returns how
    /// many went.
    pub fn evict_clean(&self) -> usize {
        // The inodes with pages, each once (not a key per page).
        let keys: Vec<Ino> = self.core.index.lock().fs_inodes(self.st.id);
        let mut evicted = 0;
        for ino in keys {
            let lock = self.core.inode_lock(self.st.id, ino);
            let _held = lock.lock();
            let clean_and_free = |page: &Arc<Page<F>>| !page.is_dirty() && Arc::strong_count(page) == 1;
            evicted += self.core.remove_range(self.key(ino, 0), self.key(ino, u64::MAX), &clean_and_free);
        }
        self.core.c.evicted.fetch_add(evicted as u64, Relaxed);
        evicted
    }

    /// Pages of this file system in the cache, and how many are dirty.
    /// Whether any page of this file system waits to be written back: a look at the first dirty
    /// entry, not a count (writeback asks every pass; counting walked every cached page of the
    /// file system with the index locked, tens of milliseconds for a large cache).
    pub fn has_dirty(&self) -> bool {
        let index = self.core.index.lock();
        let lo = Key::new(self.st.id, 0, 0);
        let hi = Key::new(self.st.id, Ino::MAX, u64::MAX);
        index.dirty.range(lo..=hi).next().is_some()
    }

    pub fn page_counts(&self) -> (usize, usize) {
        let index = self.core.index.lock();
        let lo = Key::new(self.st.id, 0, 0);
        let hi = Key::new(self.st.id, Ino::MAX, u64::MAX);
        (index.fs_page_count(self.st.id), index.dirty.range(lo..=hi).count())
    }

    /// Fill `index` (and up to [`READAHEAD_PAGES`] - 1 uncached pages after it,
    /// within `size`) after a cache miss. Caller holds the inode lock and has
    /// already accounted for the miss.
    fn fill_miss(&self, ino: Ino, index: u64, size: u64) -> Result<Arc<Page<F>>> {
        let end = size.div_ceil(PAGE);
        let max_run = (end.saturating_sub(index)).min(READAHEAD_PAGES as u64) as usize;
        let run = self.core.uncached_run(self.st.id, ino, index, max_run.max(1));
        let mut frames = Vec::with_capacity(run);
        for i in 0..run {
            match self.core.alloc_frame() {
                Ok(f) => frames.push(f),
                Err(e) if i == 0 => return Err(e),
                // Read ahead only as far as memory allows.
                Err(_) => break,
            }
        }
        let start = index * PAGE;
        let count = frames.len();
        let len = ((count as u64 * PAGE).min(size - start)) as usize;
        if count == 1 {
            let frame = frames.into_iter().next().expect("one frame");
            // SAFETY: `frame` is freshly allocated and exclusively owned here;
            // `PageFrame` guarantees `PAGE_SIZE` valid writable bytes and `len <= PAGE_SIZE`.
            let dst = unsafe { core::slice::from_raw_parts_mut(frame.as_ptr(), len) };
            crate::read_full(&*self.st.inner, ino, start, dst)?;
            let page = self.core.insert(self.key(ino, index), frame, |_| {});
            self.core.count_filled(1);
            return Ok(page);
        }
        let mut buf = vec![0u8; len];
        crate::read_full(&*self.st.inner, ino, start, &mut buf)?;
        let mut pages = Vec::with_capacity(count);
        for (i, frame) in frames.into_iter().enumerate() {
            let at = i * PAGE_SIZE;
            let data = &buf[at..(at + PAGE_SIZE).min(len)];
            let page = Arc::new(Page::new(self.key(ino, index + i as u64), frame));
            page.write(0, data);
            pages.push(page);
        }
        let first = self.core.insert_batch(pages);
        self.core.count_filled(count);
        Ok(first)
    }

    /// The cached page for `index`, or read it (and up to
    /// [`READAHEAD_PAGES`] - 1 uncached pages after it, within `size`) from
    /// the inner file system. The caller holds the inode's lock and knows
    /// the page starts before `size`.
    fn get_or_fill(&self, ino: Ino, index: u64, size: u64) -> Result<Arc<Page<F>>> {
        if let Some(p) = self.core.lookup(&self.key(ino, index)) {
            return Ok(p);
        }
        self.fill_miss(ino, index, size)
    }

    /// Copy `data` into page `index` at `in_page`; the page. It is the
    /// cached one, or a fresh zeroed one when nothing of it is on the inner
    /// file system (`fresh`), or read. A fresh page enters the cache with
    /// `data` in it (see `Core::insert`).
    fn write_page(
        &self,
        ino: Ino,
        index: u64,
        size: u64,
        fresh: bool,
        in_page: usize,
        data: &[u8],
    ) -> Result<Arc<Page<F>>> {
        let key = self.key(ino, index);
        let cached = if fresh { self.core.lookup(&key) } else { Some(self.get_or_fill(ino, index, size)?) };
        if let Some(page) = cached {
            page.write(in_page, data);
            return Ok(page);
        }
        let frame = self.core.alloc_frame()?;
        Ok(self.core.insert(key, frame, |p| p.write(in_page, data)))
    }

    /// Zero the cached last page of a file of `size` bytes past its end:
    /// what the file holds there must read as zeros once it grows, whatever
    /// a mapping wrote there meanwhile. The caller holds the inode's lock.
    fn zero_tail(&self, ino: Ino, size: u64) {
        let in_page = (size % PAGE) as usize;
        if in_page == 0 {
            return;
        }
        if let Some(page) = self.core.index.lock().get(&self.key(ino, size / PAGE)) {
            page.zero_from(in_page);
        }
    }

    /// The cache's copy of `[offset, end)` of `ino` reads as zeros, as
    /// the file will after a hole is punched there: whole pages leave the
    /// cache (their data is gone, dirty or not), the bytes of the pages at
    /// the edges are zeroed. The caller holds the inode's lock.
    fn punch_cached(&self, ino: Ino, offset: u64, end: u64) {
        let (first_whole, end_whole) = (offset.div_ceil(PAGE), end / PAGE);
        if end_whole > first_whole {
            self.core.remove_range(self.key(ino, first_whole), self.key(ino, end_whole - 1), &|_| true);
        }
        for i in [offset / PAGE, end.saturating_sub(1) / PAGE] {
            if (first_whole..end_whole).contains(&i) {
                continue;
            }
            if let Some(page) = self.core.lookup(&self.key(ino, i)) {
                let start = offset.max(i * PAGE) - i * PAGE;
                let stop = end.min((i + 1) * PAGE) - i * PAGE;
                page.write(start as usize, &vec![0; (stop - start) as usize]);
            }
        }
    }

    /// `write` with the inode's lock held.
    fn write_locked(&self, ino: Ino, offset: u64, buf: &[u8]) -> Result<usize> {
        let attr = self.st.inner.getattr(ino)?;
        if attr.kind != FileType::Regular {
            return self.st.inner.write(ino, offset, buf);
        }
        if buf.is_empty() {
            return Ok(0);
        }
        let end = offset.checked_add(buf.len() as u64).filter(|&e| e <= MAX_FILE_SIZE).ok_or(Errno::EFBIG)?;
        self.changed();
        let old = attr.size;
        if end > old {
            self.zero_tail(ino, old);
        }
        // Size and times now, so `stat` is right; the data at writeback.
        let set = SetAttr { size: (end > old).then_some(end), mtime: Some(SetTime::Now), ..SetAttr::default() };
        let size = self.st.inner.setattr(ino, &set)?.size;
        let mut done = 0;
        while done < buf.len() {
            let pos = offset + done as u64;
            let (index, in_page) = (pos / PAGE, (pos % PAGE) as usize);
            let n = (PAGE_SIZE - in_page).min(buf.len() - done);
            // Nothing to read if the write covers the page or the page lies
            // wholly past the old end of the file.
            let fresh = n == PAGE_SIZE || index * PAGE >= old;
            let page = match self.write_page(ino, index, size, fresh, in_page, &buf[done..done + n]) {
                Ok(p) => p,
                Err(e) if done == 0 => return Err(e),
                Err(_) => break,
            };
            self.core.mark_dirty(&page);
            done += n;
        }
        Ok(done)
    }

    /// Drop the pages of `ino` if the inner file system no longer has the
    /// inode. The caller holds the namespace lock.
    fn forget_if_gone(&self, ino: Ino) {
        if !self.core.has_inode(self.st.id, ino) {
            return;
        }
        if matches!(self.st.inner.getattr(ino), Err(Errno::ENOENT)) {
            self.discard_inode(ino);
        }
    }

    fn discard_inode(&self, ino: Ino) {
        if !self.core.has_inode(self.st.id, ino) {
            return;
        }
        let lock = self.core.inode_lock(self.st.id, ino);
        let _held = lock.lock();
        self.core.discard(self.st.id, ino, 0);
    }
}

impl<F: PageFrame, L: RawLock + Default> Drop for CachedFs<F, L> {
    fn drop(&mut self) {
        self.core.unregister(self.st.id);
    }
}

impl<F: PageFrame, L: RawLock + Default> FileSystem for CachedFs<F, L> {
    fn info(&self) -> FsInfo {
        self.st.inner.info()
    }

    /// The inner file system's data pages and the dirty pages not written
    /// back to it yet; for a file system that cannot tell, the pages in
    /// the cache. Within the file's size in every case.
    fn data_pages(&self, ino: Ino, first: u64, end: u64) -> Option<Vec<u64>> {
        let size = self.st.inner.getattr(ino).ok()?.size;
        let end = end.min(size.div_ceil(PAGE)).max(first);
        let inner = self.st.inner.data_pages(ino, first, end);
        let (lo, hi) = (Key::new(self.st.id, ino, first), Key::new(self.st.id, ino, end));
        let index = self.core.index.lock();
        let mut pages: Vec<u64> = match inner {
            Some(mut held) => {
                held.extend(index.dirty.range(lo..hi).map(|k| k.index));
                held
            }
            None => index.inode_pages_in_range(self.st.id, ino, first, end),
        };
        drop(index);
        pages.sort_unstable();
        pages.dedup();
        Some(pages)
    }

    fn root(&self) -> Ino {
        self.st.inner.root()
    }

    fn prepare_write(&self, ino: Ino) -> Result<()> {
        self.st.inner.prepare_write(ino)
    }

    fn set_limits(&self, bytes: Option<u64>, inodes: Option<u64>) -> Result<()> {
        self.st.inner.set_limits(bytes, inodes)
    }

    fn lookup(&self, dir: Ino, name: &[u8]) -> Result<Ino> {
        self.st.inner.lookup(dir, name)
    }

    /// The inner file system's attributes, but a regular file's
    /// `st_blocks` counts at least its dirty pages: data written uses
    /// storage (stat(2): "the number of blocks allocated to the file")
    /// before writeback gives the inner file system its blocks.
    fn getattr(&self, ino: Ino) -> Result<Attr> {
        let mut attr = self.st.inner.getattr(ino)?;
        if attr.kind == FileType::Regular {
            let dirty = {
                let index = self.core.index.lock();
                index.dirty.range(self.key(ino, 0)..=self.key(ino, u64::MAX)).count() as u64
            };
            attr.blocks = attr.blocks.max(dirty * (PAGE / 512));
        }
        Ok(attr)
    }

    fn setattr(&self, ino: Ino, set: &SetAttr) -> Result<Attr> {
        self.changed();
        let Some(size) = set.size else { return self.st.inner.setattr(ino, set) };
        let lock = self.core.inode_lock(self.st.id, ino);
        let _held = lock.lock();
        let old = self.st.inner.getattr(ino)?;
        if old.kind == FileType::Regular && size > old.size {
            self.zero_tail(ino, old.size);
        }
        let attr = self.st.inner.setattr(ino, set)?;
        if attr.kind == FileType::Regular && size < old.size {
            self.core.discard(self.st.id, ino, size.div_ceil(PAGE));
            self.zero_tail(ino, size);
        }
        Ok(attr)
    }

    fn create(&self, dir: Ino, name: &[u8], node: &NewNode) -> Result<Ino> {
        self.changed();
        let _ns = self.st.ns.lock();
        let ino = self.st.inner.create(dir, name, node)?;
        // A new inode has no pages; any left from an earlier inode with
        // this number would be stale (they were dropped when it went, so
        // this is only a safety net).
        self.discard_inode(ino);
        Ok(ino)
    }

    fn create_tmpfile(&self, dir: Ino, node: &NewNode) -> Result<Ino> {
        self.changed();
        let _ns = self.st.ns.lock();
        let ino = self.st.inner.create_tmpfile(dir, node)?;
        self.discard_inode(ino);
        Ok(ino)
    }

    fn mkdir(&self, dir: Ino, name: &[u8], perm: u16, uid: u32, gid: u32) -> Result<Ino> {
        self.changed();
        let _ns = self.st.ns.lock();
        let ino = self.st.inner.mkdir(dir, name, perm, uid, gid)?;
        self.discard_inode(ino);
        Ok(ino)
    }

    fn symlink(&self, dir: Ino, name: &[u8], target: &[u8], uid: u32, gid: u32) -> Result<Ino> {
        self.changed();
        let _ns = self.st.ns.lock();
        let ino = self.st.inner.symlink(dir, name, target, uid, gid)?;
        self.discard_inode(ino);
        Ok(ino)
    }

    fn link(&self, dir: Ino, name: &[u8], ino: Ino) -> Result<()> {
        self.changed();
        let _ns = self.st.ns.lock();
        self.st.inner.link(dir, name, ino)
    }

    fn unlink(&self, dir: Ino, name: &[u8]) -> Result<()> {
        self.changed();
        let _ns = self.st.ns.lock();
        let victim = self.st.inner.lookup(dir, name).ok();
        self.st.inner.unlink(dir, name)?;
        if let Some(v) = victim {
            self.forget_if_gone(v);
        }
        Ok(())
    }

    fn rmdir(&self, dir: Ino, name: &[u8]) -> Result<()> {
        self.changed();
        let _ns = self.st.ns.lock();
        self.st.inner.rmdir(dir, name)
    }

    fn rename(&self, old_dir: Ino, old_name: &[u8], new_dir: Ino, new_name: &[u8], flags: RenameFlags) -> Result<()> {
        self.changed();
        let _ns = self.st.ns.lock();
        // A file renamed over another replaces it: the other may go.
        let victim =
            if flags.exchange || flags.noreplace { None } else { self.st.inner.lookup(new_dir, new_name).ok() };
        self.st.inner.rename(old_dir, old_name, new_dir, new_name, flags)?;
        if let Some(v) = victim {
            self.forget_if_gone(v);
        }
        Ok(())
    }

    fn readlink(&self, ino: Ino) -> Result<Vec<u8>> {
        self.st.inner.readlink(ino)
    }

    // Extended attributes are metadata: they pass through.
    fn getxattr(&self, ino: Ino, name: &[u8]) -> Result<Vec<u8>> {
        self.st.inner.getxattr(ino, name)
    }

    fn setxattr(&self, ino: Ino, name: &[u8], value: &[u8], how: poly_vfs::xattr::SetMode) -> Result<()> {
        self.changed();
        self.st.inner.setxattr(ino, name, value, how)
    }

    fn listxattr(&self, ino: Ino) -> Result<Vec<u8>> {
        self.st.inner.listxattr(ino)
    }

    fn removexattr(&self, ino: Ino, name: &[u8]) -> Result<()> {
        self.changed();
        self.st.inner.removexattr(ino, name)
    }

    fn xflags(&self, ino: Ino) -> Result<u32> {
        self.st.inner.xflags(ino)
    }

    fn set_xflags(&self, ino: Ino, flags: u32) -> Result<()> {
        self.changed();
        self.st.inner.set_xflags(ino, flags)
    }

    fn handle(&self, ino: Ino) -> Result<poly_vfs::fileattr::FileHandle> {
        self.st.inner.handle(ino)
    }

    fn handle_ino(&self, kind: i32, bytes: &[u8]) -> Result<Ino> {
        self.st.inner.handle_ino(kind, bytes)
    }

    fn read(&self, ino: Ino, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let lock = self.core.inode_lock(self.st.id, ino);
        let _held = lock.lock();
        let attr = self.st.inner.getattr(ino)?;
        if attr.kind != FileType::Regular {
            return self.st.inner.read(ino, offset, buf);
        }
        if offset >= attr.size || buf.is_empty() {
            return Ok(0);
        }
        let len = (buf.len() as u64).min(attr.size - offset) as usize;
        let mut done = 0;
        while done < len {
            // Fast path: serve up to 16 consecutive cached pages under one index
            // lock hold, avoiding per-page spinlock traffic and Arc refcount ops.
            let mut batch_hits = 0u64;
            let mut missed = false;
            {
                let mut index = self.core.index.lock();
                while done < len && batch_hits < 16 {
                    let pos = offset + done as u64;
                    let (page_idx, in_page) = (pos / PAGE, (pos % PAGE) as usize);
                    let n = (PAGE_SIZE - in_page).min(len - done);
                    let key = self.key(ino, page_idx);
                    if let Some(page) = index.get_ref(&key) {
                        page.read(in_page, &mut buf[done..done + n]);
                        done += n;
                        batch_hits += 1;
                    } else {
                        missed = true;
                        break;
                    }
                }
            }
            if batch_hits > 0 {
                self.core.c.hits.fetch_add(batch_hits, Relaxed);
            }
            if missed {
                self.core.c.misses.fetch_add(1, Relaxed);
                let pos = offset + done as u64;
                let (page_idx, in_page) = (pos / PAGE, (pos % PAGE) as usize);
                let n = (PAGE_SIZE - in_page).min(len - done);
                let page = match self.fill_miss(ino, page_idx, attr.size) {
                    Ok(p) => p,
                    Err(e) if done == 0 => return Err(e),
                    Err(_) => break,
                };
                page.read(in_page, &mut buf[done..done + n]);
                done += n;
            }
        }
        Ok(done)
    }

    fn write(&self, ino: Ino, offset: u64, buf: &[u8]) -> Result<usize> {
        let lock = self.core.inode_lock(self.st.id, ino);
        let _held = lock.lock();
        self.write_locked(ino, offset, buf)
    }

    fn append(&self, ino: Ino, buf: &[u8]) -> Result<(u64, usize)> {
        let lock = self.core.inode_lock(self.st.id, ino);
        let _held = lock.lock();
        let at = self.st.inner.getattr(ino)?.size;
        Ok((at, self.write_locked(ino, at, buf)?))
    }

    fn readdir(&self, dir: Ino, pos: u64, emit: &mut dyn FnMut(&DirEntry<'_>) -> bool) -> Result<()> {
        self.st.inner.readdir(dir, pos, emit)
    }

    /// fallocate(2) through the cache: growing the size zeroes the cached
    /// tail of the old last page (as a truncation would), punching a hole
    /// makes the cached copy of the range read as zeros too.
    fn fallocate(&self, ino: Ino, mode: u32, offset: u64, len: u64) -> Result<()> {
        self.changed();
        // Allocating must see what the file system really holds: data
        // still dirty in the cache takes room it has not been charged for
        // yet (a full tmpfs `size=` mount is ENOSPC, the spec of
        // fallocate). Written back first, without the inode's lock.
        if mode & FALLOC_FL_PUNCH_HOLE == 0 {
            self.writeback(None)?;
        }
        let lock = self.core.inode_lock(self.st.id, ino);
        let _held = lock.lock();
        let old = self.st.inner.getattr(ino)?;
        if old.kind == FileType::Regular {
            let end = offset.saturating_add(len);
            if mode & FALLOC_FL_PUNCH_HOLE != 0 {
                if mode == FALLOC_FL_KEEP_SIZE | FALLOC_FL_PUNCH_HOLE {
                    self.punch_cached(ino, offset, end);
                }
            } else if mode & FALLOC_FL_KEEP_SIZE == 0 && end > old.size {
                self.zero_tail(ino, old.size);
            }
        }
        self.st.inner.fallocate(ino, mode, offset, len)
    }

    fn typeless(&self, ino: Ino) -> bool {
        self.st.inner.typeless(ino)
    }

    fn readdir_end(&self) -> Option<u64> {
        self.st.inner.readdir_end()
    }

    fn open(&self, ino: Ino) -> Result<()> {
        self.st.inner.open(ino)
    }

    fn release(&self, ino: Ino) {
        if !self.core.has_inode(self.st.id, ino) {
            self.st.inner.release(ino);
            return;
        }
        // The last pin of an unlinked file deletes it: drop its pages under
        // the namespace lock, before anything can reuse the number.
        let _ns = self.st.ns.lock();
        self.st.inner.release(ino);
        self.forget_if_gone(ino);
    }

    /// Write back the dirty pages, then sync the inner file system. Reports
    /// the first writeback error since the last `sync` (also from the
    /// writeback thread), once.
    fn sync(&self) -> Result<()> {
        let written = self.writeback(None);
        let synced = self.st.inner.sync();
        let earlier = self.st.error.lock().take();
        written?;
        synced?;
        earlier.map_or(Ok(()), Err)
    }

    /// fsync(2) of one file: its dirty pages only, then the inner file
    /// system's sync of it. (Writing back every file's pages for each
    /// fsync made `dpkg`, which syncs its status files hundreds of times,
    /// write a big download or copy again and again: `dpkg --configure -a`
    /// next to a 600 MB copy took six minutes.)
    fn sync_inode(&self, ino: Ino, data_only: bool) -> Result<()> {
        let written = self.writeback(Some(ino));
        let synced = self.st.inner.sync_inode(ino, data_only);
        let earlier = self.st.error.lock().take();
        written?;
        synced?;
        earlier.map_or(Ok(()), Err)
    }

    /// The inner file system's counts (dirty pages not yet written back
    /// have no blocks yet, so free space may be overstated).
    fn statfs(&self) -> Result<poly_vfs::FsStats> {
        self.st.inner.statfs()
    }
}
