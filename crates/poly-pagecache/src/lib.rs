//! The page cache: file contents in page-sized frames, per inode, between
//! the VFS and a disk file system.
//!
//! A [`PageCache`] holds pages of every file system registered with it,
//! keyed by file system, inode and page index ([`Key`]). Registering a file
//! system ([`PageCache::register`]) gives a [`CachedFs`]: a
//! [`poly_vfs::FileSystem`] that wraps the real one and is what gets
//! mounted. Its `read` and `write` go through the cache; everything else
//! passes through (with the bookkeeping the cache needs when files go away
//! or shrink). Memory mappings take pages with [`CachedFs::page`], which
//! hands out the *same* frame `read` and `write` use: a [`PageRef`] that
//! keeps the page in memory while it is mapped.
//!
//! ```text
//!   Vfs ── OpenFile::read/write ──▶ CachedFs ──▶ inner FileSystem (ext2) ──▶ disk
//!                                     │  ▲ fill (with read-ahead) / writeback
//!   user mapping ── CachedFs::page ──▶ PageCache: Key → Page { frame, dirty }
//! ```
//!
//! - **Reads** copy from cached pages; a miss reads the page and up to
//!   [`READAHEAD_PAGES`] - 1 uncached pages after it from the inner file
//!   system in one call.
//! - **Writes** copy into cached pages (read first unless the write covers
//!   the page or the page lies wholly past the old end of the file), mark
//!   them dirty and update the size and modification time in the inner
//!   file system at once, so `stat` is always right. The data reaches the
//!   inner file system at **writeback**: [`CachedFs::writeback`],
//!   [`PageCache::writeback_all`] (a kernel thread calls it periodically)
//!   and [`FileSystem::sync`], which then syncs the inner file system too.
//!   Blocks are therefore allocated at writeback ("delayed allocation"): a
//!   full disk shows as an error from the next `sync`, not from `write`.
//! - **Mappings**: a page mapped writable is dirty for as long as it is
//!   mapped so ([`PageRef::map_writable`]), since the CPU writes it behind
//!   the cache's back; writeback writes it each time and keeps it dirty
//!   until the last writable mapping goes.
//! - **Eviction**: clean pages nobody else references (no mapping, no
//!   copy in progress) are dropped least recently used first when the cache
//!   is over its limit ([`PageCache::shrink`]), and when a frame cannot be
//!   allocated. Dropping a page drops its frame, which the kernel's
//!   [`PageFrame`] gives back to the frame allocator.
//! - **Coherence**: every read and write of a file's data goes through
//!   here, so the cache is the truth for file contents. Truncation drops
//!   the pages past the new end and zeroes the rest of the last one; a
//!   file whose inode is deleted (last name removed and last pin dropped)
//!   loses its pages before anything can reuse the inode number.
//!
//! # Locking
//!
//! - The index (pages, LRU order, the dirty set) is behind a spinlock held
//!   only for in-memory work, never across a call into a file system.
//! - Each inode has a lock of type `L` (the kernel's sleeping mutex) held
//!   across everything that reads or changes that file's pages, including
//!   the inner file system's I/O: reads, writes, truncation, writeback,
//!   discarding. So a page is filled once, and writeback never races a
//!   write or a truncation of the same file.
//! - Looking a cached page up ([`PageCache::cached`],
//!   [`PageCache::cached_run`]) takes the index's lock only, not the
//!   inode's (page faults do this, ADR 0148). So a page enters the index
//!   with its contents: read from the inner file system, or the first
//!   bytes written to it, never the zeros of a new frame that is about to
//!   be filled.
//! - Each file system has a namespace lock of type `L`, held across
//!   operations that may delete an inode, so that its pages are gone before
//!   any other operation can create a file with the same inode number.
//!
//! Lock order: namespace, then inode, then whatever the inner file system
//! takes, then the index. Nothing takes a namespace or inode lock while
//! holding an inode lock of another file.

#![no_std]

extern crate alloc;

mod fs;

pub use fs::CachedFs;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use poly_vfs::lock::{Lock, RawLock, RawSpinLock};
use poly_vfs::{Errno, FileSystem, Ino, Result};

/// Bytes per cached page.
pub const PAGE_SIZE: usize = 4096;
pub(crate) const PAGE: u64 = PAGE_SIZE as u64;

/// Pages one miss reads from the inner file system at most: the missed
/// page and the uncached pages after it, up to the end of the file.
pub const READAHEAD_PAGES: usize = 16;

/// Dirty pages one writeback call hands the inner file system at most
/// (consecutive pages of one file).
pub const WRITEBACK_RUN_PAGES: usize = 16;

/// Dirty pages one writeback pass collects at once, so the list it keeps
/// stays small (16384 keys of 24 bytes, 384 KiB) however much is dirty: a
/// kernel heap allocation is at most 4 MiB, and collecting every dirty key of
/// a 1 GiB copy into one list (about 6 MiB) was a kernel panic.
pub const WRITEBACK_BATCH: usize = if cfg!(test) { 40 } else { 16 * 1024 };

/// Pages the loops that drop many (discarding a file, forgetting a file
/// system, punching a hole, eviction) look at under one hold of the index's
/// lock, for the same reason: every list they keep stays this short, and
/// the frames of a batch are freed before the next.
pub const DROP_BATCH: usize = WRITEBACK_BATCH;

/// Pages one page added over the limit makes eviction look at, at most.
/// A cache full of dirty pages (a big copy faster than writeback) has
/// nothing to evict until writeback has run; looking at every page for each
/// page added (a quarter of RAM, under the index's lock) made a 600 MB copy
/// next to `dpkg` take many minutes. The cache then stays over its limit a
/// little while, as it does with mapped pages; a frame that cannot be
/// allocated, or low memory, still looks at everything.
const INSERT_SCAN: usize = 64;

/// Clean pages evicted to make room when a frame cannot be allocated.
const EVICT_ON_FAILURE: usize = 32;

/// A frame of [`PAGE_SIZE`] bytes that holds one cached page. Dropping it
/// gives the memory back.
///
/// # Safety
///
/// [`PageFrame::as_ptr`] must point to [`PAGE_SIZE`] bytes that are valid
/// for reads and writes for as long as the frame lives, belong to this
/// frame alone (no other `PageFrame` overlaps them), and start out zeroed.
pub unsafe trait PageFrame: Send + Sync + Sized + 'static {
    /// A zeroed frame, or `None` when memory ran out.
    fn alloc() -> Option<Self>;

    /// The frame's first byte.
    fn as_ptr(&self) -> *mut u8;
}

/// Which file system a page belongs to (assigned at registration).
pub type FsId = u32;

/// What a cached page is: page `index` (bytes `index * PAGE_SIZE` on) of
/// inode `ino` of file system `fs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub fs: FsId,
    pub ino: Ino,
    pub index: u64,
}

impl Key {
    pub const fn new(fs: FsId, ino: Ino, index: u64) -> Key {
        Key { fs, ino, index }
    }

    /// The file offset of the page's first byte.
    pub const fn offset(&self) -> u64 {
        self.index * PAGE
    }
}

/// One cached page: its frame and state. Shared (`Arc`) between the index
/// and whoever uses it at the moment (a copy, a mapping).
pub struct Page<F> {
    key: Key,
    frame: F,
    /// Holds data the inner file system does not have yet. Changed only
    /// with the index locked, together with the index's dirty set.
    dirty: AtomicBool,
    /// Writable mappings of the page.
    writable_maps: AtomicU32,
}

impl<F> core::fmt::Debug for Page<F> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Page")
            .field("key", &self.key)
            .field("dirty", &self.dirty.load(Relaxed))
            .field("writable_maps", &self.writable_maps.load(Relaxed))
            .finish_non_exhaustive()
    }
}

impl<F: PageFrame> Page<F> {
    fn new(key: Key, frame: F) -> Page<F> {
        Page { key, frame, dirty: AtomicBool::new(false), writable_maps: AtomicU32::new(0) }
    }

    pub fn key(&self) -> Key {
        self.key
    }

    pub fn frame(&self) -> &F {
        &self.frame
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty.load(Relaxed)
    }

    pub fn writable_maps(&self) -> u32 {
        self.writable_maps.load(Relaxed)
    }

    /// Copy bytes `offset..offset + buf.len()` of the page into `buf`.
    pub fn read(&self, offset: usize, buf: &mut [u8]) {
        assert!(offset <= PAGE_SIZE && buf.len() <= PAGE_SIZE - offset, "read past the end of a page");
        // SAFETY: `PageFrame` promises PAGE_SIZE valid bytes while the frame
        // lives (`self` holds it), and the range is inside them. A user
        // mapping may change the bytes meanwhile; a byte copy through raw
        // pointers takes whatever is there (bytes have no invalid values)
        // and never forms a reference to the frame's memory.
        unsafe { core::ptr::copy_nonoverlapping(self.frame.as_ptr().add(offset), buf.as_mut_ptr(), buf.len()) }
    }

    /// Copy `data` into the page at `offset`.
    pub(crate) fn write(&self, offset: usize, data: &[u8]) {
        assert!(offset <= PAGE_SIZE && data.len() <= PAGE_SIZE - offset, "write past the end of a page");
        // SAFETY: as in `read`; writers inside the cache hold the inode's
        // lock, so they do not overlap each other.
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), self.frame.as_ptr().add(offset), data.len()) }
    }

    /// Zero the page from `offset` to its end.
    pub(crate) fn zero_from(&self, offset: usize) {
        let offset = offset.min(PAGE_SIZE);
        // SAFETY: as in `write`.
        unsafe { core::ptr::write_bytes(self.frame.as_ptr().add(offset), 0, PAGE_SIZE - offset) }
    }
}

const NONE: u32 = u32::MAX;

#[inline]
fn hash_key(k: Key) -> usize {
    let a = (u64::from(k.fs) << 32) ^ k.ino;
    let mut h = a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ k.index.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 30)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (h ^ (h >> 31)) as usize
}

/// Chunk size for `Index::slots`: 4,096 slots (~96 KiB per chunk), staying well
/// below the kernel buddy allocator's 4 MiB maximum contiguous allocation even
/// when caching hundreds of thousands of pages.
const SLOT_CHUNK_SHIFT: usize = 12;
const SLOT_CHUNK: usize = 1 << SLOT_CHUNK_SHIFT;
const SLOT_CHUNK_MASK: usize = SLOT_CHUNK - 1;

/// Chunk size for `Index::table`: 16,384 `u32` entries (64 KiB per chunk),
/// keeping every hash-table growth well below the 4 MiB kernel allocation cap.
const TABLE_CHUNK_SHIFT: usize = 14;
const TABLE_CHUNK: usize = 1 << TABLE_CHUNK_SHIFT;
const TABLE_CHUNK_MASK: usize = TABLE_CHUNK - 1;

/// A page in the index, and its place in the intrusive LRU list.
struct Slot<F> {
    page: Option<Arc<Page<F>>>,
    stamp: u64,
    /// More-recently-used neighbour (`NONE` at `head`).
    prev: u32,
    /// Less-recently-used neighbour (`NONE` at `tail`); when free, links the free list.
    next: u32,
}

/// Every cached page, the O(1) hash index, the intrusive O(1) LRU order, the
/// per-inode page index (for range drops/scans), and the dirty set.
struct Index<F> {
    /// Fixed-size 96 KiB slot chunks so growth never triggers a >4 MiB contiguous allocation.
    slots: Vec<alloc::boxed::Box<[Slot<F>]>>,
    /// Total slot indices ever handed out (`<= slots.len() * SLOT_CHUNK`).
    slot_count: usize,
    /// Power-of-2 open-addressed hash table (`Key` -> slot index, `NONE` = empty),
    /// stored in <=64 KiB chunks.
    table: Vec<alloc::boxed::Box<[u32]>>,
    table_len: usize,
    /// Most-recently-used slot index.
    head: u32,
    /// Least-recently-used slot index.
    tail: u32,
    /// Head of recycled slot free list.
    free_head: u32,
    count: usize,
    /// Per-inode sorted page indexes (touched only on insert/remove, never on lookup).
    by_inode: BTreeMap<(FsId, Ino), BTreeSet<u64>>,
    dirty: BTreeSet<Key>,
    clock: u64,
}

impl<F> Index<F> {
    fn new() -> Index<F> {
        Index {
            slots: Vec::new(),
            slot_count: 0,
            table: Vec::new(),
            table_len: 0,
            head: NONE,
            tail: NONE,
            free_head: NONE,
            count: 0,
            by_inode: BTreeMap::new(),
            dirty: BTreeSet::new(),
            clock: 0,
        }
    }

    #[inline]
    fn slot(&self, idx: u32) -> &Slot<F> {
        let i = idx as usize;
        &self.slots[i >> SLOT_CHUNK_SHIFT][i & SLOT_CHUNK_MASK]
    }

    #[inline]
    fn slot_mut(&mut self, idx: u32) -> &mut Slot<F> {
        let i = idx as usize;
        &mut self.slots[i >> SLOT_CHUNK_SHIFT][i & SLOT_CHUNK_MASK]
    }

    #[inline]
    fn table_get(&self, pos: usize) -> u32 {
        self.table[pos >> TABLE_CHUNK_SHIFT][pos & TABLE_CHUNK_MASK]
    }

    #[inline]
    fn table_set(&mut self, pos: usize, val: u32) {
        self.table[pos >> TABLE_CHUNK_SHIFT][pos & TABLE_CHUNK_MASK] = val;
    }

    #[inline]
    fn len(&self) -> usize {
        self.count
    }

    #[inline]
    fn stamp(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    #[inline]
    fn find_slot(&self, key: &Key) -> Option<u32> {
        let len = self.table_len;
        if len == 0 {
            return None;
        }
        let mask = len - 1;
        let mut pos = hash_key(*key) & mask;
        loop {
            let idx = self.table_get(pos);
            if idx == NONE {
                return None;
            }
            if let Some(p) = &self.slot(idx).page
                && p.key == *key
            {
                return Some(idx);
            }
            pos = (pos + 1) & mask;
        }
    }

    #[inline]
    fn contains_key(&self, key: &Key) -> bool {
        self.find_slot(key).is_some()
    }

    #[inline]
    fn get_slot_touch(&mut self, key: &Key) -> Option<u32> {
        let idx = self.find_slot(key)?;
        let age = self.touch_age();
        let clock = self.clock;
        if clock - self.slot(idx).stamp > age {
            let stamp = self.stamp();
            self.slot_mut(idx).stamp = stamp;
            self.move_to_front(idx);
        }
        Some(idx)
    }

    /// The page, marked as just used. A page used a moment ago (within the
    /// last 1/16 of the uses the cache has seen, [`Index::touch_age`]) keeps
    /// its place: most lookups of a hot page (a program's code faulting in
    /// from several processes) then neither move it in the LRU order nor
    /// take more than a lookup in the index (ADR 0148).
    #[inline]
    fn get(&mut self, key: &Key) -> Option<Arc<Page<F>>> {
        let idx = self.get_slot_touch(key)?;
        self.slot(idx).page.as_ref().map(Arc::clone)
    }

    /// Borrow a cached page without cloning its `Arc` (touches LRU).
    #[inline]
    fn get_ref(&mut self, key: &Key) -> Option<&Page<F>> {
        let idx = self.get_slot_touch(key)?;
        self.slot(idx).page.as_deref()
    }

    /// Look up without touching LRU.
    #[inline]
    fn peek(&self, key: &Key) -> Option<&Arc<Page<F>>> {
        let idx = self.find_slot(key)?;
        self.slot(idx).page.as_ref()
    }

    /// How many uses ago a page may have been used and still count as just
    /// used: 1/16 of the pages cached.
    #[inline]
    fn touch_age(&self) -> u64 {
        (self.count / 16) as u64
    }

    /// The cached pages of inode `ino` of `fs` with indexes from `first` on
    /// (`count` at most), without marking them used: fault-around takes the
    /// neighbours of a page that was used.
    fn run(&self, fs: FsId, ino: Ino, first: u64, count: u64) -> Vec<Arc<Page<F>>> {
        if count == 0 {
            return Vec::new();
        }
        let end = first.saturating_add(count.saturating_sub(1));
        if count <= 64 {
            let mut out = Vec::new();
            let mut idx = first;
            loop {
                if let Some(p) = self.peek(&Key::new(fs, ino, idx)) {
                    out.push(Arc::clone(p));
                }
                if idx == end {
                    break;
                }
                idx += 1;
            }
            return out;
        }
        let Some(set) = self.by_inode.get(&(fs, ino)) else {
            return Vec::new();
        };
        set.range(first..=end).filter_map(|&i| self.peek(&Key::new(fs, ino, i)).map(Arc::clone)).collect()
    }

    fn ensure_capacity(&mut self, extra: usize) {
        let cap = self.table_len;
        let need = self.count + extra;
        if cap == 0 || need * 8 > cap * 5 {
            let mut new_cap = cap.max(64);
            while need * 8 > new_cap * 5 {
                new_cap *= 2;
            }
            let n_chunks = new_cap.div_ceil(TABLE_CHUNK);
            let chunk_size = new_cap.min(TABLE_CHUNK);
            let mut new_table = Vec::with_capacity(n_chunks);
            for _ in 0..n_chunks {
                new_table.push(vec![NONE; chunk_size].into_boxed_slice());
            }
            let mask = new_cap - 1;
            let mut cur = self.head;
            while cur != NONE {
                let s = self.slot(cur);
                let k = s.page.as_ref().expect("occupied").key;
                let next = s.next;
                let mut pos = hash_key(k) & mask;
                while new_table[pos >> TABLE_CHUNK_SHIFT][pos & TABLE_CHUNK_MASK] != NONE {
                    pos = (pos + 1) & mask;
                }
                new_table[pos >> TABLE_CHUNK_SHIFT][pos & TABLE_CHUNK_MASK] = cur;
                cur = next;
            }
            self.table = new_table;
            self.table_len = new_cap;
        }
    }

    #[inline]
    fn table_insert(&mut self, key: Key, slot_idx: u32) {
        let mask = self.table_len - 1;
        let mut pos = hash_key(key) & mask;
        while self.table_get(pos) != NONE {
            pos = (pos + 1) & mask;
        }
        self.table_set(pos, slot_idx);
    }

    /// Backward-shift deletion from open-addressed table (keeps zero tombstones).
    fn table_remove(&mut self, key: Key, slot_idx: u32) {
        let len = self.table_len;
        if len == 0 {
            return;
        }
        let mask = len - 1;
        let mut pos = hash_key(key) & mask;
        loop {
            let idx = self.table_get(pos);
            if idx == NONE {
                return;
            }
            if idx == slot_idx {
                break;
            }
            pos = (pos + 1) & mask;
        }
        let mut hole = pos;
        let mut cur = (hole + 1) & mask;
        loop {
            let idx = self.table_get(cur);
            if idx == NONE {
                self.table_set(hole, NONE);
                return;
            }
            let k = self.slot(idx).page.as_ref().expect("occupied").key;
            let home = hash_key(k) & mask;
            let dist_cur = cur.wrapping_sub(home) & mask;
            let dist_hole = hole.wrapping_sub(home) & mask;
            if dist_hole < dist_cur {
                self.table_set(hole, idx);
                hole = cur;
            }
            cur = (cur + 1) & mask;
        }
    }

    #[inline]
    fn link_front(&mut self, idx: u32) {
        let old_head = self.head;
        let s = self.slot_mut(idx);
        s.prev = NONE;
        s.next = old_head;
        if old_head != NONE {
            self.slot_mut(old_head).prev = idx;
        } else {
            self.tail = idx;
        }
        self.head = idx;
    }

    #[inline]
    fn unlink(&mut self, idx: u32) {
        let (prev, next) = {
            let s = self.slot(idx);
            (s.prev, s.next)
        };
        if prev != NONE {
            self.slot_mut(prev).next = next;
        } else {
            self.head = next;
        }
        if next != NONE {
            self.slot_mut(next).prev = prev;
        } else {
            self.tail = prev;
        }
    }

    #[inline]
    fn move_to_front(&mut self, idx: u32) {
        if self.head == idx {
            return;
        }
        self.unlink(idx);
        self.link_front(idx);
    }

    fn alloc_slot(&mut self, page: Arc<Page<F>>, stamp: u64) -> u32 {
        if self.free_head != NONE {
            let idx = self.free_head;
            let next_free = {
                let s = self.slot_mut(idx);
                let next = s.next;
                s.page = Some(page);
                s.stamp = stamp;
                s.prev = NONE;
                s.next = NONE;
                next
            };
            self.free_head = next_free;
            idx
        } else {
            let idx = self.slot_count as u32;
            let chunk = self.slot_count >> SLOT_CHUNK_SHIFT;
            if chunk == self.slots.len() {
                let mut v = Vec::with_capacity(SLOT_CHUNK);
                v.resize_with(SLOT_CHUNK, || Slot { page: None, stamp: 0, prev: NONE, next: NONE });
                self.slots.push(v.into_boxed_slice());
            }
            self.slot_count += 1;
            let s = self.slot_mut(idx);
            s.page = Some(page);
            s.stamp = stamp;
            s.prev = NONE;
            s.next = NONE;
            idx
        }
    }

    fn insert(&mut self, page: Arc<Page<F>>) {
        let key = page.key;
        let stamp = self.stamp();
        // The inode lock keeps a key from being filled twice; replace
        // cleanly anyway.
        if let Some(existing) = self.find_slot(&key) {
            self.dirty.remove(&key);
            let s = self.slot_mut(existing);
            s.page = Some(page);
            s.stamp = stamp;
            self.move_to_front(existing);
            return;
        }
        self.ensure_capacity(1);
        let idx = self.alloc_slot(page, stamp);
        self.count += 1;
        self.link_front(idx);
        self.table_insert(key, idx);
        self.by_inode.entry((key.fs, key.ino)).or_default().insert(key.index);
    }

    fn remove_slot(&mut self, idx: u32) -> Arc<Page<F>> {
        let key = self.slot(idx).page.as_ref().expect("occupied").key;
        self.table_remove(key, idx);
        self.unlink(idx);
        let free_head = self.free_head;
        let s = self.slot_mut(idx);
        let page = s.page.take().expect("occupied");
        s.prev = NONE;
        s.next = free_head;
        self.free_head = idx;
        self.count -= 1;
        if let Some(set) = self.by_inode.get_mut(&(key.fs, key.ino)) {
            set.remove(&key.index);
            if set.is_empty() {
                self.by_inode.remove(&(key.fs, key.ino));
            }
        }
        self.dirty.remove(&key);
        page.dirty.store(false, Relaxed);
        page
    }

    fn remove(&mut self, key: &Key) -> Option<Arc<Page<F>>> {
        let idx = self.find_slot(key)?;
        Some(self.remove_slot(idx))
    }

    /// Whether `page` is the page the index holds for its key (and not one
    /// that was dropped from the index while someone still held it).
    fn holds(&self, page: &Arc<Page<F>>) -> bool {
        self.peek(&page.key).is_some_and(|p| Arc::ptr_eq(p, page))
    }

    fn mark_dirty(&mut self, page: &Arc<Page<F>>) {
        if self.holds(page) {
            page.dirty.store(true, Relaxed);
            self.dirty.insert(page.key);
        }
    }

    /// Clears the dirty mark; returns whether it was set.
    fn take_dirty(&mut self, page: &Arc<Page<F>>) -> bool {
        if !self.holds(page) {
            return false;
        }
        self.dirty.remove(&page.key);
        page.dirty.swap(false, Relaxed)
    }

    /// Remove the pages with keys from `from` to `hi` that `pick` accepts,
    /// looking at [`DROP_BATCH`] of them at most: the pages removed, and
    /// where the range goes on (`None`: it is done).
    fn remove_batch(
        &mut self,
        from: core::ops::Bound<Key>,
        hi: Key,
        pick: &dyn Fn(&Arc<Page<F>>) -> bool,
    ) -> (Vec<Arc<Page<F>>>, Option<core::ops::Bound<Key>>) {
        use core::ops::Bound;
        let (lo_pair, first_idx_bound) = match from {
            Bound::Included(k) => ((k.fs, k.ino), Bound::Included(k.index)),
            Bound::Excluded(k) => ((k.fs, k.ino), Bound::Excluded(k.index)),
            Bound::Unbounded => ((0, 0), Bound::Unbounded),
        };
        let hi_pair = (hi.fs, hi.ino);
        if lo_pair > hi_pair {
            return (Vec::new(), None);
        }
        let (mut keys, mut looked, mut last) = (Vec::new(), 0usize, None);
        'outer: for (&(fs, ino), set) in self.by_inode.range(lo_pair..=hi_pair) {
            let idx_lo = if (fs, ino) == lo_pair { first_idx_bound } else { Bound::Unbounded };
            let idx_hi = if (fs, ino) == hi_pair { Bound::Included(hi.index) } else { Bound::Unbounded };
            match (idx_lo, idx_hi) {
                (Bound::Included(a), Bound::Included(b)) if a > b => continue,
                (Bound::Excluded(a), Bound::Included(b)) if a >= b => continue,
                (Bound::Excluded(u64::MAX), _) => continue,
                _ => {}
            }
            for &idx in set.range((idx_lo, idx_hi)) {
                let k = Key::new(fs, ino, idx);
                looked += 1;
                last = Some(k);
                if let Some(page) = self.peek(&k)
                    && pick(page)
                {
                    keys.push(k);
                }
                if looked == DROP_BATCH {
                    break 'outer;
                }
            }
        }
        let pages = keys.iter().filter_map(|k| self.remove(k)).collect();
        (pages, last.filter(|_| looked == DROP_BATCH).map(Bound::Excluded))
    }

    fn has_inode(&self, fs: FsId, ino: Ino) -> bool {
        self.by_inode.contains_key(&(fs, ino))
    }

    fn fs_inodes(&self, fs: FsId) -> Vec<Ino> {
        self.by_inode.range((fs, 0)..=(fs, Ino::MAX)).map(|((_, ino), _)| *ino).collect()
    }

    fn fs_page_count(&self, fs: FsId) -> usize {
        self.by_inode.range((fs, 0)..=(fs, Ino::MAX)).map(|(_, s)| s.len()).sum()
    }

    fn inode_pages_in_range(&self, fs: FsId, ino: Ino, first: u64, end: u64) -> Vec<u64> {
        if first >= end {
            return Vec::new();
        }
        self.by_inode.get(&(fs, ino)).map(|s| s.range(first..end).copied().collect()).unwrap_or_default()
    }

    /// Up to `excess` clean pages that nobody but the index holds, taken
    /// out, least recently used first, looking at [`DROP_BATCH`] pages at
    /// most. A page looked at that cannot go (dirty, or held: mapped, being
    /// copied) gets a second chance: it moves to the newest end of the
    /// order, so the next eviction does not look at it again. The pages taken,
    /// and how many were looked at.
    fn evict_batch(&mut self, excess: usize, at_most: usize) -> (Vec<Arc<Page<F>>>, usize) {
        let scan_limit = DROP_BATCH.min(at_most).min(self.count);
        let mut victims = Vec::new();
        let mut looked = 0usize;
        let mut cur = self.tail;
        while cur != NONE && victims.len() < excess && looked < scan_limit {
            let prev = self.slot(cur).prev;
            looked += 1;
            let evictable = {
                let page = self.slot(cur).page.as_ref().expect("occupied");
                !page.dirty.load(Relaxed) && Arc::strong_count(page) == 1
            };
            if evictable {
                victims.push(self.remove_slot(cur));
            } else {
                let stamp = self.stamp();
                self.slot_mut(cur).stamp = stamp;
                self.move_to_front(cur);
            }
            cur = prev;
        }
        (victims, looked)
    }
}

/// Counters of a [`PageCache`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Pages in the cache, and how many of them are dirty.
    pub pages: usize,
    pub dirty: usize,
    /// Pages the cache tries not to exceed ([`PageCache::set_limit`]).
    pub limit: usize,
    /// File systems registered.
    pub filesystems: usize,
    /// Page lookups by reads, writes and mappings that found the page, and
    /// that did not.
    pub hits: u64,
    pub misses: u64,
    /// Pages read from inner file systems (read-ahead included).
    pub filled: u64,
    /// Pages written back to inner file systems.
    pub written: u64,
    /// Clean pages dropped to make room.
    pub evicted: u64,
    /// Pages eviction looked at (evicted or given a second chance).
    pub scanned: u64,
    /// Pages dropped because their file shrank or went away.
    pub discarded: u64,
    /// Writebacks that failed (the data is lost; the next `sync` of the
    /// file system reports the error).
    pub write_errors: u64,
}

#[derive(Default)]
struct Counters {
    hits: AtomicU64,
    misses: AtomicU64,
    filled: AtomicU64,
    written: AtomicU64,
    evicted: AtomicU64,
    scanned: AtomicU64,
    discarded: AtomicU64,
    write_errors: AtomicU64,
}

/// What the cache keeps about a registered file system.
pub(crate) struct FsState<L> {
    pub(crate) id: FsId,
    pub(crate) inner: Arc<dyn FileSystem>,
    /// Held across operations that may delete an inode (see the crate docs).
    pub(crate) ns: Lock<L, ()>,
    /// The first writeback error since the last `sync`.
    pub(crate) error: Lock<RawSpinLock, Option<Errno>>,
    /// Something changed since [`CachedFs::take_changed`] last looked.
    pub(crate) changed: AtomicBool,
}

type InodeLock<L> = Arc<Lock<L, ()>>;

/// The lock of each inode that has (or had lately) pages, with a 1-slot MRU cache.
struct InodeLocks<L> {
    last: Option<(FsId, Ino, InodeLock<L>)>,
    map: BTreeMap<(FsId, Ino), InodeLock<L>>,
}

impl<L> InodeLocks<L> {
    fn new() -> Self {
        Self { last: None, map: BTreeMap::new() }
    }
}

/// The state every handle shares.
pub(crate) struct Core<F, L> {
    index: Lock<RawSpinLock, Index<F>>,
    inodes: Lock<RawSpinLock, InodeLocks<L>>,
    filesystems: Lock<RawSpinLock, BTreeMap<FsId, Arc<FsState<L>>>>,
    next_fs: AtomicU32,
    limit: AtomicUsize,
    c: Counters,
}

impl<F: PageFrame, L: RawLock + Default> Core<F, L> {
    /// The lock of inode `ino` of `fs` (made on first use).
    pub(crate) fn inode_lock(&self, fs: FsId, ino: Ino) -> Arc<Lock<L, ()>> {
        let mut guard = self.inodes.lock();
        if let Some((lfs, lino, ref lock)) = guard.last
            && lfs == fs
            && lino == ino
        {
            return Arc::clone(lock);
        }
        let lock = Arc::clone(guard.map.entry((fs, ino)).or_insert_with(|| Arc::new(Lock::new(()))));
        guard.last = Some((fs, ino, Arc::clone(&lock)));
        lock
    }

    /// The cached page for `key`, counted as a hit or a miss.
    pub(crate) fn lookup(&self, key: &Key) -> Option<Arc<Page<F>>> {
        let page = self.index.lock().get(key);
        let counter = if page.is_some() { &self.c.hits } else { &self.c.misses };
        counter.fetch_add(1, Relaxed);
        page
    }

    /// Count how many consecutive pages from `start` (at least 1, at most `max`)
    /// are not cached yet, under a single lock acquisition.
    pub(crate) fn uncached_run(&self, fs: FsId, ino: Ino, start: u64, max: usize) -> usize {
        if max <= 1 {
            return max;
        }
        let index = self.index.lock();
        let mut run = 1usize;
        while run < max && !index.contains_key(&Key::new(fs, ino, start + run as u64)) {
            run += 1;
        }
        run
    }

    pub(crate) fn has_inode(&self, fs: FsId, ino: Ino) -> bool {
        self.index.lock().has_inode(fs, ino)
    }

    /// A zeroed frame; when memory is short, evicts clean pages and tries
    /// once more.
    pub(crate) fn alloc_frame(&self) -> Result<F> {
        if let Some(f) = F::alloc() {
            return Ok(f);
        }
        let pages = self.index.lock().len();
        self.shrink(pages.saturating_sub(EVICT_ON_FAILURE));
        F::alloc().ok_or(Errno::ENOMEM)
    }

    /// A new page for `key` in `frame`, put into the index once `fill` has
    /// written what it holds: a lookup that does not take the inode's lock
    /// ([`PageCache::cached`], [`PageCache::cached_run`]: a page fault) never
    /// finds a page whose contents are not there yet.
    pub(crate) fn insert(&self, key: Key, frame: F, fill: impl FnOnce(&Page<F>)) -> Arc<Page<F>> {
        let page = Arc::new(Page::new(key, frame));
        fill(&page);
        let over = {
            let mut index = self.index.lock();
            index.insert(Arc::clone(&page));
            index.len() > self.limit.load(Relaxed)
        };
        if over {
            self.shrink_looking(self.limit.load(Relaxed), INSERT_SCAN);
        }
        page
    }

    /// Insert a batch of already-filled pages under a single index lock hold,
    /// returning the first page. Moves `pages` into the index before shrinking
    /// so read-ahead tail pages have `strong_count == 1` and are evictable if
    /// the cache is over its limit.
    pub(crate) fn insert_batch(&self, pages: Vec<Arc<Page<F>>>) -> Arc<Page<F>> {
        let count = pages.len();
        let first = Arc::clone(&pages[0]);
        let over = {
            let mut index = self.index.lock();
            index.ensure_capacity(count);
            for p in pages {
                index.insert(p);
            }
            index.len() > self.limit.load(Relaxed)
        };
        if over {
            self.shrink_looking(self.limit.load(Relaxed), INSERT_SCAN.saturating_mul(count.max(1)));
        }
        first
    }

    pub(crate) fn mark_dirty(&self, page: &Arc<Page<F>>) {
        self.index.lock().mark_dirty(page);
    }

    /// Drop pages of inode `ino` of `fs` from page `from` on, dirty or not.
    /// The caller holds the inode's lock. Pages someone still holds (a
    /// mapping) live on outside the cache until they are let go.
    pub(crate) fn discard(&self, fs: FsId, ino: Ino, from: u64) -> usize {
        let n = self.remove_range(Key::new(fs, ino, from), Key::new(fs, ino, u64::MAX), &|_| true);
        self.c.discarded.fetch_add(n as u64, Relaxed);
        n
    }

    /// Remove the pages with keys in `lo..=hi` that `pick` accepts, a
    /// batch at a time ([`Index::remove_batch`]); each batch's frames are
    /// freed after the index is unlocked. How many went.
    pub(crate) fn remove_range(&self, lo: Key, hi: Key, pick: &dyn Fn(&Arc<Page<F>>) -> bool) -> usize {
        let mut from = core::ops::Bound::Included(lo);
        let mut removed = 0;
        loop {
            let (dropped, next) = self.index.lock().remove_batch(from, hi, pick);
            removed += dropped.len();
            drop(dropped);
            match next {
                Some(b) => from = b,
                None => return removed,
            }
        }
    }

    /// Evict clean pages that nobody but the index holds, least recently
    /// used first, until at most `target` pages are cached. Returns how
    /// many went. Their frames are freed after the index is unlocked.
    pub(crate) fn shrink(&self, target: usize) -> usize {
        self.shrink_looking(target, usize::MAX)
    }

    /// [`Core::shrink`], looking at `budget` pages at most.
    fn shrink_looking(&self, target: usize, budget: usize) -> usize {
        let (mut total, mut spared, mut looked) = (0, 0, 0);
        loop {
            // Each page is looked at once at most per call: once as many
            // pages got a second chance as are cached, every page left was
            // looked at and none of them can go.
            let (evicted, n, done) = {
                let mut index = self.index.lock();
                let excess = index.len().saturating_sub(target);
                if excess == 0 || spared >= index.len() || looked >= budget {
                    (Vec::new(), 0, true)
                } else {
                    let (evicted, n) = index.evict_batch(excess, budget - looked);
                    (evicted, n, false)
                }
            };
            if done || n == 0 {
                return total;
            }
            spared += n - evicted.len();
            looked += n;
            total += evicted.len();
            self.c.evicted.fetch_add(evicted.len() as u64, Relaxed);
            self.c.scanned.fetch_add(n as u64, Relaxed);
        }
    }

    /// Write back the dirty pages of `st` (all of them, or those of one
    /// inode). Returns how many pages were written; errors are recorded for
    /// the file system's next `sync`, and the first is returned.
    pub(crate) fn writeback(&self, st: &FsState<L>, only: Option<Ino>) -> Result<usize> {
        use core::ops::Bound;
        let (lo, hi) = match only {
            Some(ino) => (Key::new(st.id, ino, 0), Key::new(st.id, ino, u64::MAX)),
            None => (Key::new(st.id, 0, 0), Key::new(st.id, Ino::MAX, u64::MAX)),
        };
        let mut written = 0;
        let mut first_error = None;
        // In batches of at most `WRITEBACK_BATCH` keys, each after the
        // last key of the one before (pages dirtied behind it meanwhile are
        // the next pass's).
        let mut from = Bound::Included(lo);
        loop {
            let keys: Vec<Key> = {
                let index = self.index.lock();
                index.dirty.range((from, Bound::Included(hi))).take(WRITEBACK_BATCH).copied().collect()
            };
            let Some(&last) = keys.last() else { break };
            let mut rest = keys.as_slice();
            while let Some(first) = rest.first() {
                let n = rest.iter().take_while(|k| k.ino == first.ino).count();
                match self.writeback_inode(st, first.ino, &rest[..n]) {
                    Ok(w) => written += w,
                    Err(e) => {
                        first_error.get_or_insert(e);
                        let mut slot = st.error.lock();
                        slot.get_or_insert(e);
                    }
                }
                rest = &rest[n..];
            }
            if keys.len() < WRITEBACK_BATCH {
                break;
            }
            from = Bound::Excluded(last);
        }
        match first_error {
            Some(e) => Err(e),
            None => Ok(written),
        }
    }

    /// Write back the dirty pages `keys` (sorted) of one inode, in runs of
    /// consecutive pages.
    fn writeback_inode(&self, st: &FsState<L>, ino: Ino, keys: &[Key]) -> Result<usize> {
        let lock = self.inode_lock(st.id, ino);
        let _held = lock.lock();
        let size = match st.inner.getattr(ino) {
            Ok(a) => a.size,
            // Deleted since: its data does not matter any more.
            Err(Errno::ENOENT) => {
                self.discard(st.id, ino, 0);
                return Ok(0);
            }
            Err(e) => return Err(e),
        };
        // The pages still dirty now (a page may have been written back or
        // dropped since the keys were collected), each taken clean.
        let mut pages = Vec::with_capacity(keys.len());
        {
            let mut index = self.index.lock();
            for k in keys {
                if let Some(p) = index.peek(k) {
                    let page = Arc::clone(p);
                    if index.take_dirty(&page) {
                        pages.push(page);
                    }
                }
            }
        }
        // Pages wholly past the end: only if the file shrank behind the
        // cache's back (truncation through the cache drops them). Dropped.
        let end_page = size.div_ceil(PAGE);
        if pages.iter().any(|p| p.key.index >= end_page) {
            self.discard(st.id, ino, end_page);
            pages.retain(|p| p.key.index < end_page);
        }
        let mut written = 0;
        let mut result = Ok(());
        let mut rest = pages.as_slice();
        while let Some(first) = rest.first() {
            let run = rest
                .iter()
                .enumerate()
                .take_while(|(i, p)| p.key.index == first.key.index + *i as u64)
                .take(WRITEBACK_RUN_PAGES)
                .count();
            let start = first.key.offset();
            let len = ((run as u64 * PAGE).min(size - start)) as usize;
            let mut buf = vec![0u8; len];
            for (i, p) in rest[..run].iter().enumerate() {
                let at = i * PAGE_SIZE;
                let n = PAGE_SIZE.min(len - at);
                p.read(0, &mut buf[at..at + n]);
            }
            match write_all(&*st.inner, ino, start, &buf) {
                Ok(()) => {
                    written += run;
                    self.c.written.fetch_add(run as u64, Relaxed);
                }
                // Deleted after the size was read (an unlink does not take
                // the inode lock): as above, its data does not matter any
                // more, and it is no error for whoever syncs next.
                Err(Errno::ENOENT) if matches!(st.inner.getattr(ino), Err(Errno::ENOENT)) => {
                    self.discard(st.id, ino, 0);
                    return Ok(written);
                }
                Err(e) => {
                    self.c.write_errors.fetch_add(run as u64, Relaxed);
                    if result.is_ok() {
                        result = Err(e);
                    }
                }
            }
            // Pages mapped writable may change at any time: still dirty.
            for p in &rest[..run] {
                if p.writable_maps() > 0 {
                    self.mark_dirty(p);
                }
            }
            rest = &rest[run..];
        }
        result.map(|()| written)
    }

    fn stats(&self) -> Stats {
        let (pages, dirty) = {
            let index = self.index.lock();
            (index.len(), index.dirty.len())
        };
        let c = &self.c;
        Stats {
            pages,
            dirty,
            limit: self.limit.load(Relaxed),
            filesystems: self.filesystems.lock().len(),
            hits: c.hits.load(Relaxed),
            misses: c.misses.load(Relaxed),
            filled: c.filled.load(Relaxed),
            written: c.written.load(Relaxed),
            evicted: c.evicted.load(Relaxed),
            scanned: c.scanned.load(Relaxed),
            discarded: c.discarded.load(Relaxed),
            write_errors: c.write_errors.load(Relaxed),
        }
    }

    pub(crate) fn count_filled(&self, pages: usize) {
        self.c.filled.fetch_add(pages as u64, Relaxed);
    }

    /// Forget file system `fs`: drop all its pages (dirty ones too) and
    /// inode locks.
    pub(crate) fn unregister(&self, fs: FsId) {
        self.filesystems.lock().remove(&fs);
        let n = self.remove_range(Key::new(fs, 0, 0), Key::new(fs, Ino::MAX, u64::MAX), &|_| true);
        self.c.discarded.fetch_add(n as u64, Relaxed);
        let mut inodes = self.inodes.lock();
        if inodes.last.as_ref().is_some_and(|(f, _, _)| *f == fs) {
            inodes.last = None;
        }
        inodes.map.retain(|(f, _), _| *f != fs);
    }

    /// Forget inode locks nobody holds whose inode has no pages.
    fn prune_inode_locks(&self) {
        let mut inodes = self.inodes.lock();
        inodes.last = None;
        let index = self.index.lock();
        inodes.map.retain(|(fs, ino), lock| Arc::strong_count(lock) > 1 || index.has_inode(*fs, *ino));
    }
}

/// Write all of `buf` at `offset` of `ino`, back from the cache (the
/// times stay as they are).
fn write_all(fs: &dyn FileSystem, ino: Ino, offset: u64, buf: &[u8]) -> Result<()> {
    let mut done = 0;
    while done < buf.len() {
        match fs.write_back(ino, offset + done as u64, &buf[done..])? {
            0 => return Err(Errno::EIO),
            n => done += n,
        }
    }
    Ok(())
}

/// Read `buf.len()` bytes at `offset` of `ino` (zeros past the end).
pub(crate) fn read_full(fs: &dyn FileSystem, ino: Ino, offset: u64, buf: &mut [u8]) -> Result<()> {
    let mut done = 0;
    while done < buf.len() {
        match fs.read(ino, offset + done as u64, &mut buf[done..])? {
            0 => break,
            n => done += n,
        }
    }
    Ok(())
}

/// The page cache (see the crate docs). A handle: clones share the cache.
pub struct PageCache<F, L = RawSpinLock> {
    core: Arc<Core<F, L>>,
}

impl<F, L> Clone for PageCache<F, L> {
    fn clone(&self) -> Self {
        PageCache { core: Arc::clone(&self.core) }
    }
}

impl<F, L> core::fmt::Debug for PageCache<F, L> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PageCache").field("limit", &self.core.limit.load(Relaxed)).finish_non_exhaustive()
    }
}

impl<F: PageFrame, L: RawLock + Default> PageCache<F, L> {
    /// An empty cache that tries to stay within `limit` pages.
    pub fn new(limit: usize) -> PageCache<F, L> {
        PageCache {
            core: Arc::new(Core {
                index: Lock::new(Index::new()),
                inodes: Lock::new(InodeLocks::new()),
                filesystems: Lock::new(BTreeMap::new()),
                next_fs: AtomicU32::new(1),
                limit: AtomicUsize::new(limit),
                c: Counters::default(),
            }),
        }
    }

    /// Put the cache in front of `inner`: mount the returned file system
    /// instead of `inner`. Dropping the last reference to it drops its
    /// pages, dirty ones too, so sync it before (unmounting does).
    pub fn register(&self, inner: Arc<dyn FileSystem>) -> Arc<CachedFs<F, L>> {
        let id = self.core.next_fs.fetch_add(1, Relaxed);
        let st =
            Arc::new(FsState { id, inner, ns: Lock::new(()), error: Lock::new(None), changed: AtomicBool::new(false) });
        self.core.filesystems.lock().insert(id, Arc::clone(&st));
        Arc::new(CachedFs::new(Arc::clone(&self.core), st))
    }

    pub fn stats(&self) -> Stats {
        self.core.stats()
    }

    pub fn limit(&self) -> usize {
        self.core.limit.load(Relaxed)
    }

    /// Pages the cache keeps at most before it evicts clean ones. Dirty
    /// and mapped pages are never evicted, so it can be exceeded until
    /// writeback cleans them.
    pub fn set_limit(&self, pages: usize) {
        self.core.limit.store(pages, Relaxed);
        self.shrink(pages);
    }

    /// Evict clean, unused pages (least recently used first) until at most
    /// `target` remain or none can go. Returns how many went.
    pub fn shrink(&self, target: usize) -> usize {
        let n = self.core.shrink(target);
        self.core.prune_inode_locks();
        n
    }

    /// Write back every dirty page of every file system. Returns how many
    /// pages were written; the first error (also kept for the file system's
    /// next `sync`).
    pub fn writeback_all(&self) -> Result<usize> {
        let all: Vec<Arc<FsState<L>>> = self.core.filesystems.lock().values().cloned().collect();
        let mut written = 0;
        let mut first_error = None;
        for st in all {
            match self.core.writeback(&st, None) {
                Ok(n) => written += n,
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        match first_error {
            Some(e) => Err(e),
            None => Ok(written),
        }
    }

    /// The cached pages of inode `ino` of `fs` among the `count` from page
    /// `first` on, in order, with their indexes; nothing is read, and the
    /// pages are not marked used (one lookup of the index for all of them).
    pub fn cached_run(&self, fs: FsId, ino: Ino, first: u64, count: u64) -> Vec<(u64, PageRef<F, L>)> {
        let pages = self.core.index.lock().run(fs, ino, first, count);
        pages.into_iter().map(|p| (p.key.index, PageRef { page: p, core: Arc::clone(&self.core) })).collect()
    }

    /// The page for `key` if it is cached (no read from the file system).
    pub fn cached(&self, key: &Key) -> Option<PageRef<F, L>> {
        let page = self.core.index.lock().get(key)?;
        Some(PageRef { page, core: Arc::clone(&self.core) })
    }
}

/// A cached page held by its user (a memory mapping): it stays in memory
/// while any `PageRef` to it exists, and is never evicted meanwhile.
pub struct PageRef<F, L> {
    page: Arc<Page<F>>,
    core: Arc<Core<F, L>>,
}

impl<F, L> Clone for PageRef<F, L> {
    fn clone(&self) -> Self {
        PageRef { page: Arc::clone(&self.page), core: Arc::clone(&self.core) }
    }
}

impl<F, L> core::fmt::Debug for PageRef<F, L> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("PageRef").field(&self.page).finish()
    }
}

impl<F, L> core::ops::Deref for PageRef<F, L> {
    type Target = Page<F>;

    fn deref(&self) -> &Page<F> {
        &self.page
    }
}

impl<F: PageFrame, L: RawLock + Default> PageRef<F, L> {
    pub(crate) fn new(page: Arc<Page<F>>, core: Arc<Core<F, L>>) -> PageRef<F, L> {
        PageRef { page, core }
    }

    /// Whether both are the same page (the same frame).
    pub fn same(&self, other: &PageRef<F, L>) -> bool {
        Arc::ptr_eq(&self.page, &other.page)
    }

    /// Whether the page is still the cache's page for its key: false once
    /// its file shrank past it or went away (the holder keeps a copy that
    /// nothing writes back).
    pub fn is_cached(&self) -> bool {
        self.core.index.lock().holds(&self.page)
    }

    /// The page's contents changed behind the cache's back.
    pub fn mark_dirty(&self) {
        self.core.mark_dirty(&self.page);
    }

    /// The page was mapped writable: the CPU may change it from now on, so
    /// it is dirty until [`PageRef::unmap_writable`] (and written back each
    /// time meanwhile).
    pub fn map_writable(&self) {
        self.page.writable_maps.fetch_add(1, Relaxed);
        self.mark_dirty();
    }

    /// A writable mapping of the page went away; what it wrote is written
    /// back with the next writeback.
    pub fn unmap_writable(&self) {
        let before = self.page.writable_maps.fetch_sub(1, Relaxed);
        assert!(before > 0, "unmap_writable without map_writable");
        self.mark_dirty();
    }
}

#[cfg(test)]
mod tests;
