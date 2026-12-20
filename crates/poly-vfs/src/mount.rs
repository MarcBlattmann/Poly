//! Mounts, superblocks and the lookup (dentry) cache.
//!
//! A [`Mount`] puts the subtree of one file system below inode `root`
//! (its root for a normal mount, any directory for a bind mount) at a
//! mount point: an inode on another mount. Mounts on the same mount point
//! stack; the last one is visible, and unmounting it uncovers the one below.
//! Mounting on `/` covers the old root the same way, which is how a real
//! root file system later replaces the initial RAM disk.
//!
//! Every file system mounted at least once has one [`Superblock`], shared by
//! all its mounts (bind mounts included): its device number and, if the file
//! system allows it, the cache of name lookups. Caching is safe because every
//! change to a directory of such a file system goes through the [`Vfs`],
//! which forgets the names it changes.
//!
//! [`Vfs`]: crate::Vfs

use crate::fs::{FileSystem, FsInfo};
use crate::sync::SpinMutex;
use crate::{DeviceId, Errno, Ino, Result};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};

/// Identifies a mount for as long as the VFS lives (ids are not reused).
pub type MountId = u32;

/// Per-mount options (`mount(2)`'s `MS_RDONLY`, `MS_NOEXEC`, `MS_NOSUID`,
/// `MS_NODEV`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MountFlags {
    /// Changes fail with `EROFS`.
    pub read_only: bool,
    /// Files here cannot be executed; see [`Vfs::open_exec`](crate::Vfs::open_exec).
    pub no_exec: bool,
    /// Set-user-ID and set-group-ID bits are ignored at exec (the ELF
    /// loader asks [`Mount::flags`]).
    pub no_suid: bool,
    /// Device nodes here cannot be opened (`EACCES`).
    pub no_dev: bool,
}

impl MountFlags {
    const READ_ONLY: u8 = 1;
    const NO_EXEC: u8 = 2;
    const NO_SUID: u8 = 4;
    const NO_DEV: u8 = 8;

    fn to_bits(self) -> u8 {
        [
            (self.read_only, Self::READ_ONLY),
            (self.no_exec, Self::NO_EXEC),
            (self.no_suid, Self::NO_SUID),
            (self.no_dev, Self::NO_DEV),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .fold(0, |acc, (_, bit)| acc | bit)
    }

    fn from_bits(bits: u8) -> MountFlags {
        MountFlags {
            read_only: bits & Self::READ_ONLY != 0,
            no_exec: bits & Self::NO_EXEC != 0,
            no_suid: bits & Self::NO_SUID != 0,
            no_dev: bits & Self::NO_DEV != 0,
        }
    }
}

/// What a mount is locked against ([`Mount::locks`]; ADR 0177). The locks
/// are set when a mount namespace is copied for a user namespace other
/// than the one that owns it (mount_namespaces(7), "Restrictions on mount
/// namespaces"): the less privileged namespace must not uncover what a
/// mount hides or drop the restrictions a mount came with.
pub mod lock {
    /// In place: the mount cannot be unmounted or moved off its mount
    /// point by itself (`EINVAL`); it goes with the mount it is on.
    pub const PLACE: u8 = 1;
    /// The per-mount flag was set when the lock was made and cannot be
    /// cleared again (`EPERM`).
    pub const READ_ONLY: u8 = 2;
    pub const NO_SUID: u8 = 4;
    pub const NO_DEV: u8 = 8;
    pub const NO_EXEC: u8 = 16;
    /// The access time mode cannot be changed (`EPERM`), whatever it is.
    pub const ATIME: u8 = 32;
    /// The locks a copy of the mount keeps (a bind mount of it).
    pub const FLAGS: u8 = READ_ONLY | NO_SUID | NO_DEV | NO_EXEC | ATIME;
}

/// One mounted subtree.
pub struct Mount {
    pub(crate) id: MountId,
    pub(crate) sb: Arc<Superblock>,
    pub(crate) root: Ino,
    /// The mount point: a mount and an inode on it. `None` for the root
    /// of a tree (a namespace's first mount) and for a detached mount.
    /// Moving a mount (`move_mount(2)`, `pivot_root(2)`) changes it.
    /// A mount below the top of a detached tree holds its parent weakly
    /// (see `subtree`).
    parent: SpinMutex<Option<(Link, Ino)>>,
    /// The top of a detached tree (`open_tree(OPEN_TREE_CLONE |
    /// AT_RECURSIVE)`): the copied mounts below it, at any depth, parents
    /// before their children. They are in no table; this list keeps them
    /// (they point back weakly), so they go with the top when its last
    /// descriptor is closed. Attaching the top moves them into the table.
    subtree: SpinMutex<Vec<Arc<Mount>>>,
    /// [`MountFlags`] as bits: a remount changes them in place.
    flags: AtomicU8,
    /// [`lock`] bits.
    locks: AtomicU8,
    /// Stacked under the mount whose root it is mounted on, not over it:
    /// `pivot_root(2)` with `put_old` = `new_root` puts the old root
    /// there. Path lookups do not enter it (what is above hides it);
    /// unmounting that place removes it. Moving it ends this.
    beneath: AtomicBool,
    /// The rest of the per-mount attributes, as Linux's `MOUNT_ATTR_*`
    /// bits other than the four of [`MountFlags`] (`linux/mount.h`: the
    /// access time mode `0x70`, `NODIRATIME 0x80`, `NOSYMFOLLOW
    /// 0x200000`): kept for `statmount(2)` and reported by `statfs(2)`;
    /// `NOSYMFOLLOW` is enforced by path resolution, the access time
    /// modes are not (Poly's tmpfs keeps access times as asked).
    attrs: AtomicU32,
    /// The peer group the mount is in, and the group it is a slave of
    /// (0: none), see `propagation.rs`; `propagation_mark`: unbindable.
    pub(crate) peer: AtomicU32,
    pub(crate) master: AtomicU32,
    pub(crate) propagation_mark: AtomicBool,
    /// Open files writing to inodes through this mount: making it
    /// read-only then is `EBUSY` (`mount_setattr(2)`, `mount(2)` with
    /// `MS_REMOUNT | MS_BIND | MS_RDONLY`). An open file description
    /// counts once however many descriptors (dups) and mappings share it,
    /// for as long as one of them lives.
    writers: AtomicU32,
    /// `MNT_EXPIRE`: the namespace generation the first call saw plus one
    /// (0: not marked).
    pub(crate) expire: AtomicU64,
    /// The mount holds a pin on its root inode ([`FileSystem::open`]): a
    /// bind mount of something that is not its file system's root keeps
    /// that inode, whatever happens to its names (a namespace file of
    /// procfs keeps its namespace alive, as `ip netns add` relies on).
    pub(crate) pins_root: AtomicBool,
    /// 64-bit bloom filter of inode numbers on this mount that currently
    /// have an attached non-beneath mount covering them. Lets `follow_mounts`
    /// skip locking `Vfs::mounts` on the 99.9% non-mountpoint fast path.
    covering_bloom: AtomicU64,
    /// True only while this mount belongs to a detached subtree that keeps
    /// child mounts in `top.subtree`. Lets `follow_mounts` skip
    /// `detached_covering` for all attached or single mounts.
    in_detached_tree: AtomicBool,
}

/// 64-bit bloom bit for inode `ino` in [`Mount::covering_bloom`].
#[inline]
pub(crate) const fn covering_bloom_bit(ino: Ino) -> u64 {
    1u64 << ((ino.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 58) as u32)
}

impl Drop for Mount {
    fn drop(&mut self) {
        if self.pins_root.load(Ordering::Relaxed) {
            self.sb.fs.release(self.root);
        }
    }
}

/// How a mount refers to the mount it is on.
#[derive(Clone)]
enum Link {
    Strong(Arc<Mount>),
    /// Below the top of a detached tree, which owns it (`Mount::subtree`).
    Weak(Weak<Mount>, MountId),
}

impl Link {
    fn id(&self) -> MountId {
        match self {
            Link::Strong(m) => m.id,
            Link::Weak(_, id) => *id,
        }
    }

    fn get(&self) -> Option<Arc<Mount>> {
        match self {
            Link::Strong(m) => Some(m.clone()),
            Link::Weak(w, _) => w.upgrade(),
        }
    }
}

/// `MOUNT_ATTR_NOSYMFOLLOW` (`linux/mount.h`) in [`Mount::attrs`]: path
/// resolution does not follow symbolic links on the mount (`ELOOP`).
pub const ATTR_NOSYMFOLLOW: u32 = 0x0020_0000;

/// `MS_PRIVATE` (`linux/mount.h`): the propagation type of a new mount.
pub const PROPAGATION_PRIVATE: u32 = 1 << 18;
/// `MS_SHARED` (`linux/mount.h`).
pub const PROPAGATION_SHARED: u32 = 1 << 20;

impl Mount {
    pub fn id(&self) -> MountId {
        self.id
    }

    pub fn flags(&self) -> MountFlags {
        MountFlags::from_bits(self.flags.load(Ordering::Relaxed))
    }

    pub(crate) fn set_flags(&self, flags: MountFlags) {
        self.flags.store(flags.to_bits(), Ordering::Relaxed);
    }

    /// Change the per-mount flags in place (`mount_setattr(2)`,
    /// `fsmount(2)`'s attributes).
    pub fn change_flags(&self, flags: MountFlags) {
        self.set_flags(flags);
    }

    /// What the mount is locked against ([`lock`]).
    pub fn locks(&self) -> u8 {
        self.locks.load(Ordering::Relaxed)
    }

    pub(crate) fn set_locks(&self, locks: u8) {
        self.locks.store(locks, Ordering::Relaxed);
    }

    /// Whether the mount cannot be unmounted or moved by itself
    /// ([`lock::PLACE`]).
    pub fn locked_in_place(&self) -> bool {
        self.locks() & lock::PLACE != 0
    }

    /// The locks a mount with the flags and attributes it has now gets
    /// when its namespace is copied for a less privileged user namespace:
    /// every flag it has, and its access time mode.
    pub(crate) fn locks_of_flags(&self) -> u8 {
        let f = self.flags();
        [
            (f.read_only, lock::READ_ONLY),
            (f.no_suid, lock::NO_SUID),
            (f.no_dev, lock::NO_DEV),
            (f.no_exec, lock::NO_EXEC),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .fold(lock::ATIME, |acc, (_, bit)| acc | bit)
    }

    /// Whether a remount of this mount to `flags` (`MS_REMOUNT | MS_BIND`,
    /// `mount_setattr(2)`) would clear a flag that is locked on (`EPERM`).
    pub fn flags_locked_against(&self, flags: MountFlags) -> bool {
        let l = self.locks();
        (l & lock::READ_ONLY != 0 && !flags.read_only)
            || (l & lock::NO_SUID != 0 && !flags.no_suid)
            || (l & lock::NO_DEV != 0 && !flags.no_dev)
            || (l & lock::NO_EXEC != 0 && !flags.no_exec)
    }

    /// Whether the access time mode is locked and `attrs` (`MOUNT_ATTR_*`
    /// bits, the mode in `0x70` and `NODIRATIME` 0x80) names another mode than the mount has
    /// (`EPERM`).
    pub fn atime_locked_against(&self, attrs: u32) -> bool {
        self.locks() & lock::ATIME != 0 && (attrs ^ self.attrs()) & 0xf0 != 0
    }

    /// After a copy of `original` was made (a bind mount, a copied
    /// namespace, propagation): hold the root inode as the original does
    /// (see `pins_root`). Not under the mount table's lock: the file
    /// system is asked.
    pub(crate) fn pin_like(&self, original: &Mount) {
        if original.pins_root.load(Ordering::Relaxed)
            && !self.pins_root.load(Ordering::Relaxed)
            && self.sb.fs.open(self.root).is_ok()
        {
            self.pins_root.store(true, Ordering::Relaxed);
        }
    }

    /// The user namespace that owns the file system (a number the caller
    /// chooses; 0, the initial one, until [`set_sb_owner`](Self::set_sb_owner)):
    /// only its root may change the file system itself (a remount without
    /// `MS_BIND`, `FSCONFIG_CMD_RECONFIGURE`).
    pub fn sb_owner(&self) -> u32 {
        self.sb.owner.load(Ordering::Relaxed)
    }

    /// Record who made the file system (shared by all its mounts).
    pub fn set_sb_owner(&self, owner: u32) {
        self.sb.owner.store(owner, Ordering::Relaxed);
    }

    /// Where this mount is mounted: the mount and inode of its mount
    /// point; `None` for the root of a tree or a detached mount.
    pub fn parent(&self) -> Option<(Arc<Mount>, Ino)> {
        let link = self.parent.lock().clone();
        link.and_then(|(l, ino)| l.get().map(|m| (m, ino)))
    }

    pub(crate) fn set_parent(&self, parent: Option<(Arc<Mount>, Ino)>) {
        *self.parent.lock() = parent.map(|(m, ino)| (Link::Strong(m), ino));
        self.set_beneath(false);
    }

    /// Whether the mount is stacked under the root it is mounted on (see
    /// the field).
    pub fn is_beneath(&self) -> bool {
        self.beneath.load(Ordering::Relaxed)
    }

    pub(crate) fn set_beneath(&self, beneath: bool) {
        self.beneath.store(beneath, Ordering::Relaxed);
    }

    /// Mount this (a copy below the top of a detached tree) on `(parent,
    /// ino)` without keeping `parent` alive.
    pub(crate) fn set_weak_parent(&self, parent: &Arc<Mount>, ino: Ino) {
        *self.parent.lock() = Some((Link::Weak(Arc::downgrade(parent), parent.id), ino));
    }

    /// Whether this mount is mounted on `(mount, ino)` (any inode of
    /// `mount` when `ino` is `None`).
    pub(crate) fn is_on(&self, mount: MountId, ino: Option<Ino>) -> bool {
        matches!(&*self.parent.lock(), Some((p, i)) if p.id() == mount && ino.is_none_or(|x| x == *i))
    }

    /// The first mount of the tree this mount is in (itself for a
    /// namespace's first mount or a detached mount).
    pub(crate) fn top(self: &Arc<Self>) -> Arc<Mount> {
        let mut cur = self.clone();
        while let Some((p, _)) = cur.parent() {
            cur = p;
        }
        cur
    }

    /// The mounts a detached tree's top keeps below it (empty for any
    /// other mount).
    pub(crate) fn subtree(&self) -> Vec<Arc<Mount>> {
        self.subtree.lock().clone()
    }

    pub(crate) fn set_subtree(&self, mounts: Vec<Arc<Mount>>) {
        let non_empty = !mounts.is_empty();
        if non_empty {
            self.in_detached_tree.store(true, Ordering::Release);
            for m in &mounts {
                m.in_detached_tree.store(true, Ordering::Release);
            }
        }
        *self.subtree.lock() = mounts;
    }

    /// The tree is being attached: hand over the mounts below and make
    /// their links to their parents strong, as in the table.
    pub(crate) fn take_subtree(&self) -> Vec<Arc<Mount>> {
        let mounts = core::mem::take(&mut *self.subtree.lock());
        self.in_detached_tree.store(false, Ordering::Release);
        for m in &mounts {
            m.in_detached_tree.store(false, Ordering::Release);
            let mut link = m.parent.lock();
            if let Some((l, ino)) = link.clone()
                && let Some(p) = l.get()
            {
                *link = Some((Link::Strong(p), ino));
            }
        }
        mounts
    }

    /// Fast lock-free check: whether `(self, ino)` *might* have a covering
    /// mount (either attached or in a detached subtree). When `false`,
    /// `follow_mounts` can return immediately without acquiring `Vfs::mounts`.
    #[inline]
    pub(crate) fn may_have_covering(&self, ino: Ino) -> bool {
        (self.covering_bloom.load(Ordering::Acquire) & covering_bloom_bit(ino)) != 0
            || self.in_detached_tree.load(Ordering::Acquire)
    }

    /// The topmost mount on `(self, ino)` among the mounts a detached
    /// tree keeps (the table does not know them).
    pub(crate) fn detached_covering(self: &Arc<Self>, ino: Ino) -> Option<Arc<Mount>> {
        if !self.in_detached_tree.load(Ordering::Acquire) {
            return None;
        }
        let top = self.top();
        let kept = top.subtree.lock();
        kept.iter().rev().find(|m| m.is_on(self.id, Some(ino))).cloned()
    }

    /// The Linux `MOUNT_ATTR_*` bits beyond [`MountFlags`] (see the field).
    pub fn attrs(&self) -> u32 {
        self.attrs.load(Ordering::Relaxed)
    }

    pub fn set_attrs(&self, attrs: u32) {
        self.attrs.store(attrs, Ordering::Relaxed);
    }

    /// The propagation type (an `MS_*` value).
    pub fn propagation(&self) -> u32 {
        self.type_bits()
    }

    /// Open files writing through this mount.
    pub fn writers(&self) -> u32 {
        self.writers.load(Ordering::Relaxed)
    }

    /// One more (`true`) or one fewer open file writes through this mount
    /// and to its superblock.
    pub(crate) fn count_writer(&self, more: bool) {
        if more {
            self.writers.fetch_add(1, Ordering::Relaxed);
            self.sb.writers.fetch_add(1, Ordering::Relaxed);
        } else {
            self.writers.fetch_sub(1, Ordering::Relaxed);
            self.sb.writers.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// Open files writing to the file system this mount shows, through
    /// any of its mounts (a read-only reconfiguration is then `EBUSY`).
    pub fn sb_writers(&self) -> u32 {
        self.sb.writers.load(Ordering::Relaxed)
    }

    /// Whether making the file system read-only as a whole (`mount(2)`
    /// with `MS_REMOUNT | MS_RDONLY`) must be refused with `EBUSY`: a file
    /// of it is open for writing through any of its mounts
    /// ([`sb_writers`](Self::sb_writers)), or a file without names
    /// (unlinked, `nlink` 0) is still open, even read-only. A file system
    /// that is read-only already is never busy.
    pub fn sb_busy_for_read_only(&self) -> bool {
        !self.sb_read_only() && (self.sb_writers() > 0 || self.sb.has_unlinked_open())
    }

    /// Whether making only this mount read-only (`MS_REMOUNT | MS_BIND |
    /// MS_RDONLY`, `mount_setattr(2)`) must be refused with `EBUSY`: a
    /// file is open for writing through this mount. Writers through other
    /// mounts of the same file system do not count.
    pub fn busy_for_read_only(&self) -> bool {
        !self.flags().read_only && self.writers() > 0
    }

    /// Whether the file system itself is read-only (made so by a remount
    /// without `MS_BIND` or an `fsconfig(2)` reconfiguration, or by its
    /// nature): every mount of it is then read-only.
    pub fn sb_read_only(&self) -> bool {
        self.sb.ro.load(Ordering::Relaxed) || self.sb.info.read_only
    }

    /// Whether the file system was made read-only
    /// ([`set_sb_read_only`](Self::set_sb_read_only)), as opposed to one
    /// that never takes changes (procfs): `/proc/<pid>/mounts` shows only
    /// the former as `ro`.
    pub fn sb_made_read_only(&self) -> bool {
        self.sb.ro.load(Ordering::Relaxed)
    }

    /// Make the file system read-only as a whole, or writable again.
    pub fn set_sb_read_only(&self, ro: bool) {
        self.sb.ro.store(ro, Ordering::Relaxed);
    }

    /// What the file system was mounted from (`mount(2)`'s source, the
    /// `source` parameter of `fsconfig(2)`), as recorded by
    /// [`set_sb_info`](Self::set_sb_info).
    pub fn sb_source(&self) -> Vec<u8> {
        self.sb.meta.lock().0.clone()
    }

    /// The file system's options as `/proc/self/mountinfo` shows them
    /// (without `rw`/`ro`), as recorded by [`set_sb_info`](Self::set_sb_info).
    pub fn sb_options(&self) -> Vec<u8> {
        self.sb.meta.lock().1.clone()
    }

    /// Record the source and options of the file system (shared by all
    /// its mounts).
    pub fn set_sb_info(&self, source: &[u8], options: &[u8]) {
        *self.sb.meta.lock() = (source.to_vec(), options.to_vec());
    }

    /// The file system's type name (`"tmpfs"`).
    pub fn fs_name(&self) -> &'static str {
        self.sb.info.name
    }

    /// Whether `other` shows the same file system (superblock).
    pub fn same_sb(&self, other: &Mount) -> bool {
        Arc::ptr_eq(&self.sb, &other.sb)
    }

    pub fn fs(&self) -> &Arc<dyn FileSystem> {
        &self.sb.fs
    }

    /// The file system's device number (`st_dev`).
    pub fn dev(&self) -> DeviceId {
        self.sb.dev
    }

    /// The inode this mount shows at its mount point.
    pub fn root_ino(&self) -> Ino {
        self.root
    }

    /// Whether changes must fail with `EROFS`.
    pub fn read_only(&self) -> bool {
        self.flags().read_only || self.sb_read_only()
    }

    /// Whether writing inode `ino` must fail with `EROFS`: as
    /// [`read_only`](Self::read_only), but a file the file system makes
    /// writable ([`FileSystem::writable_file`]) may be written unless the
    /// mount is read-only.
    pub fn read_only_for(&self, ino: Ino) -> bool {
        self.flags().read_only
            || self.sb.ro.load(Ordering::Relaxed)
            || (self.sb.info.read_only && !self.sb.fs.writable_file(ino))
    }
}

impl core::fmt::Debug for Mount {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Mount")
            .field("id", &self.id)
            .field("fs", &self.sb.info.name)
            .field("root", &self.root)
            .field("parent", &self.parent().map(|(m, ino)| (m.id, ino)))
            .field("flags", &self.flags())
            .finish()
    }
}

/// The first mount of the tree `m` belongs to: the root of its mount
/// namespace ([`Vfs::copy_namespace`](crate::Vfs::copy_namespace)).
pub(crate) fn base_of(m: &Arc<Mount>) -> MountId {
    let mut cur = m.clone();
    while let Some((p, _)) = cur.parent() {
        cur = p;
    }
    cur.id
}

/// What [`Vfs::mounts`](crate::Vfs::mounts) reports about a mount.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MountInfo {
    pub id: MountId,
    /// The mount the mount point is on, and the mount point's inode.
    pub parent: Option<(MountId, Ino)>,
    pub fs_name: &'static str,
    pub dev: DeviceId,
    pub root: Ino,
    pub flags: MountFlags,
}

/// Bounded per-directory namespace mutation generations on one [`Superblock`].
/// Any directory whose generation equals a previously recorded value has not had
/// an entry created, unlinked, or renamed since then — even when unrelated
/// directories on the same or other file systems change.
struct DirGens {
    next: u64,
    floor: u64,
    map: BTreeMap<Ino, u64>,
}

const DIR_GENS_MAX: usize = 4096;

impl DirGens {
    fn new() -> Self {
        Self { next: 0, floor: 0, map: BTreeMap::new() }
    }

    fn get(&self, dir: Ino) -> u64 {
        self.map.get(&dir).copied().unwrap_or(self.floor)
    }

    fn bump(&mut self, dir: Ino) {
        self.next += 1;
        if self.map.len() >= DIR_GENS_MAX && !self.map.contains_key(&dir) {
            self.map.clear();
            self.floor = self.next;
        }
        self.map.insert(dir, self.next);
    }
}

/// The state shared by all mounts of one file system.
pub(crate) struct Superblock {
    pub(crate) fs: Arc<dyn FileSystem>,
    pub(crate) info: FsInfo,
    pub(crate) dev: DeviceId,
    cache: Option<SpinMutex<NameCache>>,
    dir_gens: SpinMutex<DirGens>,
    /// Inodes running as programs, and how many open files say so
    /// ([`Vfs::open_exec`](crate::Vfs::open_exec)): opening them for
    /// writing or truncating them is `ETXTBSY` (open(2), truncate(2)).
    exec_busy: SpinMutex<BTreeMap<Ino, u32>>,
    /// Regular files open for writing, and how many open files write
    /// them: running them as programs is `ETXTBSY` (execve(2)).
    text_writers: SpinMutex<BTreeMap<Ino, u32>>,
    /// Made read-only as a whole (see [`Mount::sb_read_only`]).
    ro: AtomicBool,
    /// Open files writing to it ([`Mount::sb_writers`]).
    writers: AtomicU32,
    /// Inodes other than directories that open files (not `O_PATH`) are
    /// open on, and how many: one of them without names keeps the file
    /// system from going read-only ([`Mount::sb_busy_for_read_only`]).
    open_inodes: SpinMutex<BTreeMap<Ino, u32>>,
    /// The source and options recorded by [`Mount::set_sb_info`].
    meta: SpinMutex<(Vec<u8>, Vec<u8>)>,
    /// [`Mount::sb_owner`].
    owner: AtomicU32,
}

impl Superblock {
    /// Monotonic generation for entries directly inside directory `dir`.
    pub(crate) fn dir_generation(&self, dir: Ino) -> u64 {
        self.dir_gens.lock().get(dir)
    }

    /// Record a name addition, removal, or rename in directory `dir`.
    pub(crate) fn bump_dir_generation(&self, dir: Ino) {
        self.dir_gens.lock().bump(dir);
    }

    /// `fs.lookup`, through the cache when the file system allows one.
    pub(crate) fn lookup(&self, dir: Ino, name: &[u8]) -> Result<Ino> {
        let Some(cache) = &self.cache else { return self.fs.lookup(dir, name) };
        if name == b".." {
            // Not cached: a directory's parent changes when it is moved,
            // and the move is recorded under the directory's name, not "..".
            return self.fs.lookup(dir, name);
        }
        if let Some(ino) = cache.lock().get(dir, name) {
            return Ok(ino);
        }
        let ino = self.fs.lookup(dir, name)?;
        cache.lock().insert(dir, name, ino);
        Ok(ino)
    }

    /// Whether `ino` is running as a program (`ETXTBSY` for writers).
    pub(crate) fn exec_busy(&self, ino: Ino) -> bool {
        self.exec_busy.lock().contains_key(&ino)
    }

    /// One more open file runs `ino` as a program.
    pub(crate) fn deny_write(&self, ino: Ino) {
        *self.exec_busy.lock().entry(ino).or_insert(0) += 1;
    }

    /// One open file running `ino` as a program is gone.
    pub(crate) fn allow_write(&self, ino: Ino) {
        let mut busy = self.exec_busy.lock();
        if let Some(n) = busy.get_mut(&ino) {
            *n -= 1;
            if *n == 0 {
                busy.remove(&ino);
            }
        }
    }

    /// Whether an open file writes `ino` (`ETXTBSY` for execve(2)).
    pub(crate) fn has_text_writers(&self, ino: Ino) -> bool {
        self.text_writers.lock().contains_key(&ino)
    }

    /// One more open file writes `ino`.
    pub(crate) fn add_text_writer(&self, ino: Ino) {
        *self.text_writers.lock().entry(ino).or_insert(0) += 1;
    }

    /// One open file writing `ino` is gone.
    pub(crate) fn drop_text_writer(&self, ino: Ino) {
        let mut writers = self.text_writers.lock();
        if let Some(n) = writers.get_mut(&ino) {
            *n -= 1;
            if *n == 0 {
                writers.remove(&ino);
            }
        }
    }

    /// One more open file is open on `ino`.
    pub(crate) fn add_open(&self, ino: Ino) {
        *self.open_inodes.lock().entry(ino).or_insert(0) += 1;
    }

    /// One open file on `ino` is gone.
    pub(crate) fn drop_open(&self, ino: Ino) {
        let mut open = self.open_inodes.lock();
        if let Some(n) = open.get_mut(&ino) {
            *n -= 1;
            if *n == 0 {
                open.remove(&ino);
            }
        }
    }

    /// Whether an open file is open on an inode that has no names left.
    pub(crate) fn has_unlinked_open(&self) -> bool {
        // Copied out first: the file system takes its own locks.
        let open: Vec<Ino> = self.open_inodes.lock().keys().copied().collect();
        open.into_iter().any(|ino| self.fs.getattr(ino).is_ok_and(|a| a.nlink == 0))
    }

    /// Drops what the cache knows about `dir/name`.
    pub(crate) fn forget(&self, dir: Ino, name: &[u8]) {
        if let Some(cache) = &self.cache {
            cache.lock().remove(dir, name);
        }
    }

    #[cfg(test)]
    pub(crate) fn cached(&self) -> usize {
        self.cache.as_ref().map_or(0, |c| c.lock().entries)
    }
}

/// Positive lookups only (a missing name is asked again), bounded open-addressed
/// hash table: O(1) lookup without nested `BTreeMap` traversals.
struct NameCache {
    slots: Vec<Option<NameSlot>>,
    entries: usize,
}

struct NameSlot {
    hash: u64,
    dir: Ino,
    name: Box<[u8]>,
    ino: Ino,
}

/// Entries the lookup cache holds before it is cleared.
const NAME_CACHE_ENTRIES: usize = 4096;
/// Power-of-two table size (~50% max load factor).
const NAME_CACHE_SLOTS: usize = 8192;
const NAME_CACHE_MASK: usize = NAME_CACHE_SLOTS - 1;

#[inline]
fn hash_dir_name(dir: Ino, name: &[u8]) -> u64 {
    let mut h = dir.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0xcbf2_9ce4_8422_2325;
    for &b in name {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h ^ (h >> 32)
}

impl NameCache {
    fn new() -> NameCache {
        NameCache { slots: Vec::new(), entries: 0 }
    }

    #[inline]
    fn get(&self, dir: Ino, name: &[u8]) -> Option<Ino> {
        if self.slots.is_empty() {
            return None;
        }
        let h = hash_dir_name(dir, name);
        let mut idx = (h as usize) & NAME_CACHE_MASK;
        loop {
            let slot = self.slots[idx].as_ref()?;
            if slot.hash == h && slot.dir == dir && &*slot.name == name {
                return Some(slot.ino);
            }
            idx = (idx + 1) & NAME_CACHE_MASK;
        }
    }

    fn insert(&mut self, dir: Ino, name: &[u8], ino: Ino) {
        if self.entries >= NAME_CACHE_ENTRIES {
            for s in &mut self.slots {
                *s = None;
            }
            self.entries = 0;
        }
        if self.slots.is_empty() {
            self.slots.resize_with(NAME_CACHE_SLOTS, || None);
        }
        let h = hash_dir_name(dir, name);
        let mut idx = (h as usize) & NAME_CACHE_MASK;
        loop {
            match &mut self.slots[idx] {
                Some(slot) => {
                    if slot.hash == h && slot.dir == dir && &*slot.name == name {
                        slot.ino = ino;
                        return;
                    }
                    idx = (idx + 1) & NAME_CACHE_MASK;
                }
                slot @ None => {
                    *slot = Some(NameSlot { hash: h, dir, name: name.into(), ino });
                    self.entries += 1;
                    return;
                }
            }
        }
    }

    fn remove(&mut self, dir: Ino, name: &[u8]) {
        if self.slots.is_empty() {
            return;
        }
        let h = hash_dir_name(dir, name);
        let mut idx = (h as usize) & NAME_CACHE_MASK;
        loop {
            match &self.slots[idx] {
                Some(slot) => {
                    if slot.hash == h && slot.dir == dir && &*slot.name == name {
                        break;
                    }
                    idx = (idx + 1) & NAME_CACHE_MASK;
                }
                None => return,
            }
        }
        // Backward-shift deletion preserves linear-probing chains without tombstones.
        self.slots[idx] = None;
        self.entries -= 1;
        let mut hole = idx;
        let mut cur = (idx + 1) & NAME_CACHE_MASK;
        while let Some(slot) = &self.slots[cur] {
            let home = (slot.hash as usize) & NAME_CACHE_MASK;
            let dist_cur = cur.wrapping_sub(home) & NAME_CACHE_MASK;
            let dist_hole = hole.wrapping_sub(home) & NAME_CACHE_MASK;
            if dist_hole < dist_cur {
                self.slots[hole] = self.slots[cur].take();
                hole = cur;
            }
            cur = (cur + 1) & NAME_CACHE_MASK;
        }
    }
}

/// All mounts, in mount order.
pub(crate) struct MountTable {
    pub(crate) mounts: Vec<Arc<Mount>>,
    next_id: MountId,
    next_anon_minor: u32,
    pub(crate) next_group: u32,
    supers: Vec<Weak<Superblock>>,
    /// Copies of mounts that pin their root, not pinned yet (`copy_of`).
    pending_pins: Vec<(Arc<Mount>, Arc<Mount>)>,
    /// Namespaces whose first mount changed (`pivot_root(2)`): the id a
    /// namespace was named by when it was made, and its first mount now.
    aliases: BTreeMap<MountId, MountId>,
}

impl MountTable {
    pub(crate) fn new() -> MountTable {
        MountTable {
            mounts: Vec::new(),
            next_id: 1,
            next_anon_minor: 1,
            next_group: 1,
            supers: Vec::new(),
            pending_pins: Vec::new(),
            aliases: BTreeMap::new(),
        }
    }

    /// The first mount now of the namespace named `name` (its first mount
    /// when it was made).
    pub(crate) fn current_base(&self, name: MountId) -> MountId {
        self.aliases.get(&name).copied().unwrap_or(name)
    }

    /// The namespace whose first mount was `old` now starts at `new`.
    pub(crate) fn rebase(&mut self, old: MountId, new: MountId) {
        let mut renamed = false;
        for v in self.aliases.values_mut() {
            if *v == old {
                *v = new;
                renamed = true;
            }
        }
        if !renamed {
            self.aliases.insert(old, new);
        }
    }

    /// The namespace named `name` is gone.
    pub(crate) fn forget_alias(&mut self, name: MountId) {
        self.aliases.remove(&name);
    }

    /// The superblock of `fs`, made on its first mount. `info` is
    /// `fs.info()`, asked by the caller before taking the table's lock.
    pub(crate) fn superblock(&mut self, fs: Arc<dyn FileSystem>, info: FsInfo) -> Arc<Superblock> {
        self.supers.retain(|w| w.strong_count() > 0);
        let key = Arc::as_ptr(&fs) as *const u8;
        if let Some(sb) =
            self.supers.iter().filter_map(Weak::upgrade).find(|sb| Arc::as_ptr(&sb.fs) as *const u8 == key)
        {
            return sb;
        }
        // Anonymous device numbers, major 0, as Linux gives memory file systems.
        let dev = DeviceId::new(0, self.next_anon_minor);
        self.next_anon_minor += 1;
        let cache = info.cache_lookups.then(|| SpinMutex::new(NameCache::new()));
        let sb = Arc::new(Superblock {
            fs,
            info,
            dev,
            cache,
            dir_gens: SpinMutex::new(DirGens::new()),
            exec_busy: SpinMutex::new(BTreeMap::new()),
            text_writers: SpinMutex::new(BTreeMap::new()),
            ro: AtomicBool::new(false),
            writers: AtomicU32::new(0),
            open_inodes: SpinMutex::new(BTreeMap::new()),
            meta: SpinMutex::new((Vec::new(), Vec::new())),
            owner: AtomicU32::new(0),
        });
        self.supers.push(Arc::downgrade(&sb));
        sb
    }

    pub(crate) fn add(
        &mut self,
        sb: Arc<Superblock>,
        root: Ino,
        parent: Option<(Arc<Mount>, Ino)>,
        flags: MountFlags,
    ) -> Arc<Mount> {
        let m = self.new_mount(sb, root, parent, flags);
        self.mounts.push(m.clone());
        self.sync_covering_hints();
        m
    }

    /// Recomputes each mount's [`Mount::covering_bloom`] mask from the
    /// current attached mount table. Called on mount/umount/move/pivot
    /// (rare) so `follow_mounts` can be lock-free on the hot path.
    pub(crate) fn sync_covering_hints(&self) {
        let mut bits: BTreeMap<MountId, u64> = BTreeMap::new();
        for m in &self.mounts {
            if !m.is_beneath()
                && let Some((p, ino)) = m.parent()
            {
                *bits.entry(p.id).or_insert(0) |= covering_bloom_bit(ino);
            }
        }
        for m in &self.mounts {
            m.covering_bloom.store(bits.get(&m.id).copied().unwrap_or(0), Ordering::Release);
        }
    }

    /// A mount with the next id, in no list yet.
    pub(crate) fn new_mount(
        &mut self,
        sb: Arc<Superblock>,
        root: Ino,
        parent: Option<(Arc<Mount>, Ino)>,
        flags: MountFlags,
    ) -> Arc<Mount> {
        let m = Arc::new(Mount {
            id: self.next_id,
            sb,
            root,
            parent: SpinMutex::new(parent.map(|(m, ino)| (Link::Strong(m), ino))),
            subtree: SpinMutex::new(Vec::new()),
            flags: AtomicU8::new(flags.to_bits()),
            locks: AtomicU8::new(0),
            beneath: AtomicBool::new(false),
            attrs: AtomicU32::new(0),
            peer: AtomicU32::new(0),
            master: AtomicU32::new(0),
            propagation_mark: AtomicBool::new(false),
            writers: AtomicU32::new(0),
            expire: AtomicU64::new(0),
            pins_root: AtomicBool::new(false),
            covering_bloom: AtomicU64::new(0),
            in_detached_tree: AtomicBool::new(false),
        });
        self.next_id += 1;
        m
    }

    /// A copy of `m` showing `root` of the same file system, in no list
    /// yet and on no mount point: with the flags, attributes and flag
    /// locks of `m` (a copy is not locked in place by itself), private.
    /// If `m` pins its root the copy is noted to be pinned too, once the
    /// table's lock is released (`take_pending_pins`).
    pub(crate) fn copy_of(&mut self, m: &Arc<Mount>, root: Ino) -> Arc<Mount> {
        let copy = self.new_mount(m.sb.clone(), root, None, m.flags());
        copy.set_attrs(m.attrs());
        copy.set_locks(m.locks() & lock::FLAGS);
        if m.pins_root.load(Ordering::Relaxed) {
            self.pending_pins.push((m.clone(), copy.clone()));
        }
        copy
    }

    /// The copies made of mounts that pin their root, for
    /// [`Vfs::settle_pins`](crate::Vfs) to pin outside the lock.
    pub(crate) fn take_pending_pins(&mut self) -> Vec<(Arc<Mount>, Arc<Mount>)> {
        core::mem::take(&mut self.pending_pins)
    }

    /// Whether `m` is in the table (attached), not detached.
    pub(crate) fn contains(&self, m: &Arc<Mount>) -> bool {
        self.mounts.iter().any(|x| Arc::ptr_eq(x, m))
    }

    /// The mounts below `id` (at any depth), not `id` itself, in table
    /// order.
    pub(crate) fn descendants(&self, id: MountId) -> Vec<Arc<Mount>> {
        let mut ids = alloc::vec![id];
        let mut i = 0;
        while i < ids.len() {
            let d = ids[i];
            ids.extend(self.mounts.iter().filter(|m| m.is_on(d, None)).map(|m| m.id));
            i += 1;
        }
        self.mounts.iter().filter(|m| m.id != id && ids.contains(&m.id)).cloned().collect()
    }

    /// Put the tree whose first mount is `base` back in an order where
    /// every mount comes after the mount it is on (what [`tree`](Self::tree)
    /// and namespace copies rely on) after mounts moved, keeping the
    /// relative order of mounts on the same mount point (the last one
    /// stays the visible one).
    pub(crate) fn reorder(&mut self, base: MountId) {
        let members = self.tree(base);
        let mut ordered: Vec<Arc<Mount>> = members.iter().filter(|m| m.id == base).cloned().collect();
        let mut i = 0;
        while i < ordered.len() {
            let parent = ordered[i].id;
            ordered.extend(members.iter().filter(|m| m.is_on(parent, None)).cloned());
            i += 1;
        }
        self.mounts.retain(|m| !members.iter().any(|x| Arc::ptr_eq(x, m)));
        self.mounts.extend(ordered);
    }

    /// A mount that is in no tree: the anonymous file system of file
    /// objects, which no path reaches and nothing can unmount.
    pub(crate) fn detached(&mut self, sb: Arc<Superblock>, root: Ino) -> Arc<Mount> {
        self.new_mount(sb, root, None, MountFlags::default())
    }

    /// The topmost mount on mount point `(mount, ino)` (not one stacked
    /// beneath it, [`Mount::is_beneath`]).
    pub(crate) fn covering(&self, mount: MountId, ino: Ino) -> Option<&Arc<Mount>> {
        self.mounts.iter().rev().find(|m| m.is_on(mount, Some(ino)) && !m.is_beneath())
    }

    /// The mount stacked beneath `(mount, ino)` ([`Mount::is_beneath`]),
    /// the last one if there are several.
    pub(crate) fn beneath(&self, mount: MountId, ino: Ino) -> Option<&Arc<Mount>> {
        self.mounts.iter().rev().find(|m| m.is_on(mount, Some(ino)) && m.is_beneath())
    }

    /// The mounts of the tree whose first mount is `base`, in mount order
    /// (parents before their children).
    pub(crate) fn tree(&self, base: MountId) -> Vec<Arc<Mount>> {
        self.mounts.iter().filter(|m| base_of(m) == base).cloned().collect()
    }

    pub(crate) fn has_children(&self, mount: MountId) -> bool {
        self.mounts.iter().any(|m| m.is_on(mount, None))
    }

    /// Removes `id` and, transitively, everything mounted below it, and
    /// returns what was removed: the caller drops it after it released the
    /// table's lock, because a mount that goes may release an inode it
    /// pinned (a namespace file, whose namespace may be a mount namespace
    /// that then takes this lock to drop its mounts).
    pub(crate) fn remove_tree(&mut self, id: MountId) -> Result<Vec<Arc<Mount>>> {
        if !self.mounts.iter().any(|m| m.id == id) {
            return Err(Errno::EINVAL);
        }
        let mut doomed = alloc::vec![id];
        let mut i = 0;
        while i < doomed.len() {
            let d = doomed[i];
            doomed.extend(self.mounts.iter().filter(|m| m.is_on(d, None)).map(|m| m.id));
            i += 1;
        }
        let removed: Vec<Arc<Mount>> = self.mounts.iter().filter(|m| doomed.contains(&m.id)).cloned().collect();
        self.mounts.retain(|m| !doomed.contains(&m.id));
        for m in &removed {
            m.covering_bloom.store(0, Ordering::Release);
        }
        self.sync_covering_hints();
        Ok(removed)
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn name_cache_backward_shift_delete_preserves_probe_chains() {
        let mut cache = NameCache::new();
        for i in 0..500u64 {
            let name = alloc::format!("entry_{i:04}");
            cache.insert(1, name.as_bytes(), i + 10);
        }
        for i in 0..500u64 {
            let name = alloc::format!("entry_{i:04}");
            assert_eq!(cache.get(1, name.as_bytes()), Some(i + 10));
        }
        // Delete every even entry and verify all odd entries remain reachable.
        for i in (0..500u64).step_by(2) {
            let name = alloc::format!("entry_{i:04}");
            cache.remove(1, name.as_bytes());
            assert_eq!(cache.get(1, name.as_bytes()), None);
        }
        for i in (1..500u64).step_by(2) {
            let name = alloc::format!("entry_{i:04}");
            assert_eq!(cache.get(1, name.as_bytes()), Some(i + 10));
        }
        // Overwrite an existing entry and verify entries in another directory stay isolated.
        cache.insert(1, b"entry_0001", 777);
        cache.insert(2, b"entry_0001", 999);
        assert_eq!(cache.get(1, b"entry_0001"), Some(777));
        assert_eq!(cache.get(2, b"entry_0001"), Some(999));
        cache.remove(1, b"entry_0001");
        assert_eq!(cache.get(1, b"entry_0001"), None);
        assert_eq!(cache.get(2, b"entry_0001"), Some(999));
    }
}
