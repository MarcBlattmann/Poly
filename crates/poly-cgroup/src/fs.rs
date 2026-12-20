//! `poly_vfs::FileSystem` adapter for the unified cgroup v2 hierarchy.

use crate::tree::{CgroupError, CgroupTree, ROOT_ID};
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use poly_vfs::lock::{Lock, RawSpinLock};
use poly_vfs::{
    Attr, CGROUP2_SUPER_MAGIC, DeviceId, DirEntry, Errno, FileSystem, FileType, FsInfo, FsStats, Ino, NewNode,
    RenameFlags, Result, SetAttr, Timespec,
};

/// Kernel callbacks needed by [`CgroupFs`] to validate PIDs/TIDs and report
/// root-cgroup membership.
pub trait CgroupSource: Send + Sync {
    /// Calling process ID (for writing `0` to `cgroup.procs`).
    fn current_pid(&self) -> Option<u32>;

    /// Calling thread ID (for writing `0` to `cgroup.threads`).
    fn current_tid(&self) -> Option<u32> {
        self.current_pid()
    }

    /// Whether process `pid` currently exists.
    fn pid_exists(&self, pid: u32) -> bool;

    /// All currently live PIDs (used to populate the root cgroup's
    /// `cgroup.procs` and `cgroup.events`).
    fn live_pids(&self) -> Vec<u32>;

    /// Thread IDs belonging to process `pid`.
    fn threads_of(&self, pid: u32) -> Vec<u32> {
        if self.pid_exists(pid) { alloc::vec![pid] } else { Vec::new() }
    }
}

/// Control file kinds encoded into the low byte of an inode number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum FileKind {
    Dir = 0,
    Procs = 1,
    Threads = 2,
    Controllers = 3,
    SubtreeControl = 4,
    Events = 5,
    Type = 6,
}

impl FileKind {
    fn from_byte(b: u8) -> Option<FileKind> {
        Some(match b {
            0 => FileKind::Dir,
            1 => FileKind::Procs,
            2 => FileKind::Threads,
            3 => FileKind::Controllers,
            4 => FileKind::SubtreeControl,
            5 => FileKind::Events,
            6 => FileKind::Type,
            _ => return None,
        })
    }

    const fn name(self) -> &'static [u8] {
        match self {
            FileKind::Dir => b"",
            FileKind::Procs => b"cgroup.procs",
            FileKind::Threads => b"cgroup.threads",
            FileKind::Controllers => b"cgroup.controllers",
            FileKind::SubtreeControl => b"cgroup.subtree_control",
            FileKind::Events => b"cgroup.events",
            FileKind::Type => b"cgroup.type",
        }
    }

    const fn perm(self) -> u16 {
        match self {
            FileKind::Dir => 0o755,
            FileKind::Procs | FileKind::Threads | FileKind::SubtreeControl | FileKind::Type => 0o644,
            FileKind::Controllers | FileKind::Events => 0o444,
        }
    }

    fn from_name(name: &[u8]) -> Option<FileKind> {
        match name {
            b"cgroup.procs" => Some(FileKind::Procs),
            b"cgroup.threads" => Some(FileKind::Threads),
            b"cgroup.controllers" => Some(FileKind::Controllers),
            b"cgroup.subtree_control" => Some(FileKind::SubtreeControl),
            b"cgroup.events" => Some(FileKind::Events),
            b"cgroup.type" => Some(FileKind::Type),
            _ => None,
        }
    }
}

const ALL_ROOT_FILES: [FileKind; 5] =
    [FileKind::Procs, FileKind::Threads, FileKind::Controllers, FileKind::SubtreeControl, FileKind::Events];
const ALL_CHILD_FILES: [FileKind; 6] = [
    FileKind::Procs,
    FileKind::Threads,
    FileKind::Controllers,
    FileKind::SubtreeControl,
    FileKind::Events,
    FileKind::Type,
];

fn encode_ino(dir_id: u64, kind: FileKind) -> Ino {
    (dir_id << 8) | u64::from(kind as u8)
}

fn decode_ino(ino: Ino) -> Option<(u64, FileKind)> {
    let dir_id = ino >> 8;
    if dir_id == 0 {
        return None;
    }
    Some((dir_id, FileKind::from_byte((ino & 0xff) as u8)?))
}

/// The unified cgroup v2 filesystem mounted at `/sys/fs/cgroup`.
pub struct CgroupFs {
    tree: Lock<RawSpinLock, CgroupTree>,
    src: Arc<dyn CgroupSource>,
    time: Timespec,
}

impl core::fmt::Debug for CgroupFs {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CgroupFs").finish_non_exhaustive()
    }
}

impl CgroupFs {
    /// Create a cgroup v2 filesystem with no resource controllers enabled.
    pub fn new(src: Arc<dyn CgroupSource>, time: Timespec) -> CgroupFs {
        Self::with_controllers(src, time, &[])
    }

    /// Create a cgroup v2 filesystem with the given root controllers.
    pub fn with_controllers(src: Arc<dyn CgroupSource>, time: Timespec, controllers: &[&str]) -> CgroupFs {
        CgroupFs { tree: Lock::new(CgroupTree::new(controllers)), src, time }
    }

    /// Copy `parent_pid`'s cgroup membership to `child_pid`.
    pub fn on_fork(&self, parent_pid: u32, child_pid: u32) {
        self.tree.lock().on_fork(parent_pid, child_pid);
    }

    /// Remove `pid` from its cgroup when the process exits.
    pub fn on_exit(&self, pid: u32) {
        self.tree.lock().on_exit(pid);
    }

    /// The cgroup path of `pid` (e.g. `"/"` or `"/user.slice/session-1.scope"`).
    pub fn cgroup_path(&self, pid: u32) -> String {
        self.tree.lock().cgroup_path(pid)
    }

    /// Format `/proc/<pid>/cgroup` for `pid`.
    pub fn proc_cgroup(&self, pid: u32) -> Vec<u8> {
        crate::tree::format_proc_cgroup(&self.cgroup_path(pid))
    }

    fn copy_at(data: &[u8], offset: u64, buf: &mut [u8]) -> usize {
        let Ok(start) = usize::try_from(offset) else { return 0 };
        if start >= data.len() {
            return 0;
        }
        let avail = &data[start..];
        let n = avail.len().min(buf.len());
        buf[..n].copy_from_slice(&avail[..n]);
        n
    }

    fn dir_attr(&self, dir_id: u64, perm: u16, uid: u32, gid: u32, nlink: u32) -> Attr {
        Attr {
            ino: encode_ino(dir_id, FileKind::Dir),
            kind: FileType::Directory,
            perm,
            nlink,
            uid,
            gid,
            size: 0,
            rdev: DeviceId::default(),
            atime: self.time,
            mtime: self.time,
            ctime: self.time,
            blocks: 0,
            blksize: 4096,
        }
    }

    fn file_attr(&self, dir_id: u64, kind: FileKind, uid: u32, gid: u32) -> Attr {
        Attr {
            ino: encode_ino(dir_id, kind),
            kind: FileType::Regular,
            perm: kind.perm(),
            nlink: 1,
            uid,
            gid,
            size: 0,
            rdev: DeviceId::default(),
            atime: self.time,
            mtime: self.time,
            ctime: self.time,
            blocks: 0,
            blksize: 4096,
        }
    }

    fn read_file(&self, dir_id: u64, kind: FileKind) -> Result<Vec<u8>> {
        match kind {
            FileKind::Dir => Err(Errno::EISDIR),
            FileKind::Procs => {
                let live = self.src.live_pids();
                let pids = self.tree.lock().procs_of(dir_id, &live).map_err(CgroupError::to_errno)?;
                Ok(CgroupTree::format_id_list(&pids))
            }
            FileKind::Threads => {
                let live = self.src.live_pids();
                let (procs, direct_threads) = {
                    let tree = self.tree.lock();
                    let node = tree.node(dir_id).ok_or(Errno::ENOENT)?;
                    let procs = tree.procs_of(dir_id, &live).map_err(CgroupError::to_errno)?;
                    (procs, node.threads.iter().copied().collect::<Vec<u32>>())
                };
                let mut all: BTreeSet<u32> = direct_threads.into_iter().collect();
                for pid in procs {
                    for tid in self.src.threads_of(pid) {
                        all.insert(tid);
                    }
                }
                let sorted: Vec<u32> = all.into_iter().collect();
                Ok(CgroupTree::format_id_list(&sorted))
            }
            FileKind::Controllers => self.tree.lock().format_controllers(dir_id).map_err(CgroupError::to_errno),
            FileKind::SubtreeControl => self.tree.lock().format_subtree_control(dir_id).map_err(CgroupError::to_errno),
            FileKind::Events => {
                let live = self.src.live_pids();
                self.tree.lock().format_events(dir_id, &live).map_err(CgroupError::to_errno)
            }
            FileKind::Type => self.tree.lock().format_type(dir_id).map_err(CgroupError::to_errno),
        }
    }
}

impl FileSystem for CgroupFs {
    fn info(&self) -> FsInfo {
        FsInfo { name: "cgroup2", read_only: false, cache_lookups: false }
    }

    fn root(&self) -> Ino {
        encode_ino(ROOT_ID, FileKind::Dir)
    }

    fn lookup(&self, dir: Ino, name: &[u8]) -> Result<Ino> {
        let (dir_id, kind) = decode_ino(dir).ok_or(Errno::ENOENT)?;
        if kind != FileKind::Dir {
            return Err(Errno::ENOTDIR);
        }
        if let Some(fk) = FileKind::from_name(name) {
            if fk == FileKind::Type && CgroupTree::is_root(dir_id) {
                return Err(Errno::ENOENT);
            }
            if self.tree.lock().node(dir_id).is_none() {
                return Err(Errno::ENOENT);
            }
            return Ok(encode_ino(dir_id, fk));
        }
        let child_id = self.tree.lock().lookup_child(dir_id, name).map_err(CgroupError::to_errno)?;
        Ok(encode_ino(child_id, FileKind::Dir))
    }

    fn getattr(&self, ino: Ino) -> Result<Attr> {
        let (dir_id, kind) = decode_ino(ino).ok_or(Errno::ENOENT)?;
        let tree = self.tree.lock();
        let node = tree.node(dir_id).ok_or(Errno::ENOENT)?;
        match kind {
            FileKind::Dir => Ok(self.dir_attr(dir_id, node.perm, node.uid, node.gid, 2 + node.children.len() as u32)),
            FileKind::Type if CgroupTree::is_root(dir_id) => Err(Errno::ENOENT),
            fk => Ok(self.file_attr(dir_id, fk, node.uid, node.gid)),
        }
    }

    fn setattr(&self, ino: Ino, set: &SetAttr) -> Result<Attr> {
        let (dir_id, kind) = decode_ino(ino).ok_or(Errno::ENOENT)?;
        if kind == FileKind::Dir {
            self.tree.lock().setattr(dir_id, set.perm, set.uid, set.gid).map_err(CgroupError::to_errno)?;
        }
        self.getattr(ino)
    }

    fn create(&self, _: Ino, _: &[u8], _: &NewNode) -> Result<Ino> {
        Err(Errno::EPERM)
    }

    fn mkdir(&self, dir: Ino, name: &[u8], perm: u16, uid: u32, gid: u32) -> Result<Ino> {
        let (dir_id, kind) = decode_ino(dir).ok_or(Errno::ENOENT)?;
        if kind != FileKind::Dir {
            return Err(Errno::ENOTDIR);
        }
        let child_id = self.tree.lock().mkdir(dir_id, name, perm, uid, gid).map_err(CgroupError::to_errno)?;
        Ok(encode_ino(child_id, FileKind::Dir))
    }

    fn symlink(&self, _: Ino, _: &[u8], _: &[u8], _: u32, _: u32) -> Result<Ino> {
        Err(Errno::EPERM)
    }

    fn link(&self, _: Ino, _: &[u8], _: Ino) -> Result<()> {
        Err(Errno::EPERM)
    }

    fn unlink(&self, dir: Ino, name: &[u8]) -> Result<()> {
        let (dir_id, kind) = decode_ino(dir).ok_or(Errno::ENOENT)?;
        if kind != FileKind::Dir {
            return Err(Errno::ENOTDIR);
        }
        if FileKind::from_name(name).is_some() {
            return Err(Errno::EPERM);
        }
        if self.tree.lock().lookup_child(dir_id, name).is_ok() {
            return Err(Errno::EISDIR);
        }
        Err(Errno::ENOENT)
    }

    fn rmdir(&self, dir: Ino, name: &[u8]) -> Result<()> {
        let (dir_id, kind) = decode_ino(dir).ok_or(Errno::ENOENT)?;
        if kind != FileKind::Dir {
            return Err(Errno::ENOTDIR);
        }
        if FileKind::from_name(name).is_some() {
            return Err(Errno::ENOTDIR);
        }
        self.tree.lock().rmdir(dir_id, name).map_err(CgroupError::to_errno)
    }

    fn rename(&self, _: Ino, _: &[u8], _: Ino, _: &[u8], _: RenameFlags) -> Result<()> {
        Err(Errno::EPERM)
    }

    fn readlink(&self, _: Ino) -> Result<Vec<u8>> {
        Err(Errno::EINVAL)
    }

    fn read(&self, ino: Ino, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let (dir_id, kind) = decode_ino(ino).ok_or(Errno::ENOENT)?;
        let data = self.read_file(dir_id, kind)?;
        Ok(Self::copy_at(&data, offset, buf))
    }

    fn write(&self, ino: Ino, _: u64, data: &[u8]) -> Result<usize> {
        let (dir_id, kind) = decode_ino(ino).ok_or(Errno::ENOENT)?;
        match kind {
            FileKind::Dir => Err(Errno::EISDIR),
            FileKind::Controllers | FileKind::Events => Err(Errno::EACCES),
            FileKind::Procs => {
                let raw_pid = CgroupTree::parse_pid_write(data).map_err(CgroupError::to_errno)?;
                let pid = if raw_pid == 0 { self.src.current_pid().ok_or(Errno::ESRCH)? } else { raw_pid };
                if !self.src.pid_exists(pid) {
                    return Err(Errno::ESRCH);
                }
                self.tree.lock().attach_pid(dir_id, pid).map_err(CgroupError::to_errno)?;
                Ok(data.len())
            }
            FileKind::Threads => {
                let raw_tid = CgroupTree::parse_pid_write(data).map_err(CgroupError::to_errno)?;
                let tid = if raw_tid == 0 { self.src.current_tid().ok_or(Errno::ESRCH)? } else { raw_tid };
                self.tree.lock().attach_tid(dir_id, tid).map_err(CgroupError::to_errno)?;
                Ok(data.len())
            }
            FileKind::SubtreeControl => {
                self.tree.lock().write_subtree_control(dir_id, data).map_err(CgroupError::to_errno)?;
                Ok(data.len())
            }
            FileKind::Type => {
                self.tree.lock().write_type(dir_id, data).map_err(CgroupError::to_errno)?;
                Ok(data.len())
            }
        }
    }

    fn truncate(&self, ino: Ino, _: u64) -> Result<()> {
        let (_, kind) = decode_ino(ino).ok_or(Errno::ENOENT)?;
        if kind == FileKind::Dir { Err(Errno::EISDIR) } else { Ok(()) }
    }

    fn readdir(&self, dir: Ino, pos: u64, emit: &mut dyn FnMut(&DirEntry<'_>) -> bool) -> Result<()> {
        let (dir_id, kind) = decode_ino(dir).ok_or(Errno::ENOENT)?;
        if kind != FileKind::Dir {
            return Err(Errno::ENOTDIR);
        }
        let (parent_id, children) = {
            let tree = self.tree.lock();
            let node = tree.node(dir_id).ok_or(Errno::ENOENT)?;
            (node.parent, tree.children_of(dir_id).map_err(CgroupError::to_errno)?)
        };
        let root_ino = encode_ino(dir_id, FileKind::Dir);
        let parent_ino = encode_ino(parent_id, FileKind::Dir);
        for (at, name, ino) in [(0u64, &b"."[..], root_ino), (1u64, &b".."[..], parent_ino)] {
            if at >= pos && !emit(&DirEntry { ino, kind: FileType::Directory, name, next: at + 1 }) {
                return Ok(());
            }
        }
        let files: &[FileKind] = if CgroupTree::is_root(dir_id) { &ALL_ROOT_FILES } else { &ALL_CHILD_FILES };
        for (idx, fk) in files.iter().enumerate() {
            let at = 2 + idx as u64;
            if at >= pos
                && !emit(&DirEntry {
                    ino: encode_ino(dir_id, *fk),
                    kind: FileType::Regular,
                    name: fk.name(),
                    next: at + 1,
                })
            {
                return Ok(());
            }
        }
        let child_base = 2 + files.len() as u64;
        for (name, child_id) in children {
            let at = child_base + child_id;
            if at >= pos
                && !emit(&DirEntry {
                    ino: encode_ino(child_id, FileKind::Dir),
                    kind: FileType::Directory,
                    name: &name,
                    next: at + 1,
                })
            {
                return Ok(());
            }
        }
        Ok(())
    }

    fn statfs(&self) -> Result<FsStats> {
        Ok(FsStats {
            magic: CGROUP2_SUPER_MAGIC,
            block_size: 4096,
            fragment_size: 4096,
            name_max: 255,
            ..FsStats::default()
        })
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use alloc::string::ToString;
    use poly_vfs::{At, Clock, Cred, MountFlags, OpenFlags, Tmpfs, Vfs};
    use std::sync::Mutex;

    struct FixedClock;
    impl Clock for FixedClock {
        fn now(&self) -> Timespec {
            Timespec::new(1_700_000_000, 0)
        }
    }

    struct FakeSource {
        current: Mutex<Option<u32>>,
        pids: Mutex<Vec<u32>>,
    }

    impl FakeSource {
        fn new(current: u32, pids: &[u32]) -> Arc<FakeSource> {
            Arc::new(FakeSource { current: Mutex::new(Some(current)), pids: Mutex::new(pids.to_vec()) })
        }
    }

    impl CgroupSource for FakeSource {
        fn current_pid(&self) -> Option<u32> {
            *self.current.lock().unwrap()
        }
        fn pid_exists(&self, pid: u32) -> bool {
            self.pids.lock().unwrap().contains(&pid)
        }
        fn live_pids(&self) -> Vec<u32> {
            self.pids.lock().unwrap().clone()
        }
        fn threads_of(&self, pid: u32) -> Vec<u32> {
            if pid == 42 {
                alloc::vec![42, 43]
            } else if self.pid_exists(pid) {
                alloc::vec![pid]
            } else {
                Vec::new()
            }
        }
    }

    struct Env {
        vfs: Vfs,
        ctx: poly_vfs::FsContext,
        cred: Cred,
        cg: Arc<CgroupFs>,
    }

    impl Env {
        fn new(src: Arc<FakeSource>, controllers: &[&str]) -> Env {
            let vfs = Vfs::new(Arc::new(Tmpfs::new(Arc::new(FixedClock))));
            let ctx = vfs.root_context().unwrap();
            let cred = Cred::root();
            vfs.mkdir(&ctx, &cred, At::Cwd, b"/sys", 0o755).unwrap();
            vfs.mkdir(&ctx, &cred, At::Cwd, b"/sys/fs", 0o755).unwrap();
            vfs.mkdir(&ctx, &cred, At::Cwd, b"/sys/fs/cgroup", 0o755).unwrap();
            let cg = Arc::new(CgroupFs::with_controllers(src, Timespec::new(1_700_000_000, 0), controllers));
            vfs.mount(&ctx, &cred, At::Cwd, b"/sys/fs/cgroup", cg.clone(), MountFlags::default()).unwrap();
            Env { vfs, ctx, cred, cg }
        }

        fn read_text(&self, path: &str) -> String {
            let f = self.vfs.open(&self.ctx, &self.cred, At::Cwd, path.as_bytes(), OpenFlags::RDONLY, 0).unwrap();
            let mut buf = [0u8; 512];
            let n = f.read(&mut buf).unwrap();
            String::from_utf8(buf[..n].to_vec()).unwrap()
        }

        fn write_text(&self, path: &str, text: &str) -> Result<usize> {
            let f = self.vfs.open(&self.ctx, &self.cred, At::Cwd, path.as_bytes(), OpenFlags::WRONLY, 0)?;
            f.write(text.as_bytes())
        }

        fn list(&self, path: &str) -> Vec<String> {
            let f = self.vfs.open(&self.ctx, &self.cred, At::Cwd, path.as_bytes(), OpenFlags::RDONLY, 0).unwrap();
            let mut out = Vec::new();
            let mut batch = Vec::new();
            loop {
                let n = f
                    .read_dir(&mut |e| {
                        batch.push(String::from_utf8(e.name.to_vec()).unwrap());
                        true
                    })
                    .unwrap();
                if n == 0 {
                    break;
                }
                out.append(&mut batch);
            }
            out
        }
    }

    #[test]
    fn mount_hierarchy_and_statfs_magic() {
        let src = FakeSource::new(1, &[1, 42]);
        let e = Env::new(src, &[]);
        let root = e.vfs.lookup(&e.ctx, &e.cred, At::Cwd, b"/sys/fs/cgroup", true).unwrap();
        assert_eq!(root.statfs().unwrap().magic, CGROUP2_SUPER_MAGIC);
        let root_entries = e.list("/sys/fs/cgroup");
        assert!(root_entries.contains(&"cgroup.procs".to_string()));
        assert!(root_entries.contains(&"cgroup.threads".to_string()));
        assert!(root_entries.contains(&"cgroup.controllers".to_string()));
        assert!(root_entries.contains(&"cgroup.subtree_control".to_string()));
        assert!(root_entries.contains(&"cgroup.events".to_string()));
        assert!(!root_entries.contains(&"cgroup.type".to_string()));

        // Create nested session scope.
        e.vfs.mkdir(&e.ctx, &e.cred, At::Cwd, b"/sys/fs/cgroup/user.slice", 0o755).unwrap();
        e.vfs.mkdir(&e.ctx, &e.cred, At::Cwd, b"/sys/fs/cgroup/user.slice/session-1.scope", 0o755).unwrap();
        let child_entries = e.list("/sys/fs/cgroup/user.slice/session-1.scope");
        assert!(child_entries.contains(&"cgroup.type".to_string()));
        assert_eq!(e.read_text("/sys/fs/cgroup/user.slice/session-1.scope/cgroup.type"), "domain\n");
        assert_eq!(e.read_text("/sys/fs/cgroup/user.slice/session-1.scope/cgroup.events"), "populated 0\nfrozen 0\n");

        // Cannot remove parent while child exists.
        assert_eq!(e.vfs.rmdir(&e.ctx, &e.cred, At::Cwd, b"/sys/fs/cgroup/user.slice"), Err(Errno::EBUSY));
        // Arbitrary files and symlinks are forbidden.
        assert_eq!(
            e.vfs
                .open(&e.ctx, &e.cred, At::Cwd, b"/sys/fs/cgroup/foo", OpenFlags::CREAT | OpenFlags::WRONLY, 0o644)
                .map(|_| ()),
            Err(Errno::EPERM)
        );
    }

    #[test]
    fn move_pids_threads_fork_exit_and_proc_cgroup() {
        let src = FakeSource::new(42, &[1, 42, 99]);
        let e = Env::new(src, &[]);
        e.vfs.mkdir(&e.ctx, &e.cred, At::Cwd, b"/sys/fs/cgroup/user.slice", 0o755).unwrap();
        e.vfs.mkdir(&e.ctx, &e.cred, At::Cwd, b"/sys/fs/cgroup/user.slice/session-1.scope", 0o755).unwrap();

        // Initially all live processes are in the root cgroup.
        assert_eq!(e.read_text("/sys/fs/cgroup/cgroup.procs"), "1\n42\n99\n");
        assert_eq!(e.cg.cgroup_path(42), "/");
        assert_eq!(e.cg.proc_cgroup(42), b"0::/\n");

        // Writing `0` moves current PID (42) into session-1.scope.
        assert_eq!(e.write_text("/sys/fs/cgroup/user.slice/session-1.scope/cgroup.procs", "0\n"), Ok(2));
        assert_eq!(e.read_text("/sys/fs/cgroup/cgroup.procs"), "1\n99\n");
        assert_eq!(e.read_text("/sys/fs/cgroup/user.slice/session-1.scope/cgroup.procs"), "42\n");
        assert_eq!(e.read_text("/sys/fs/cgroup/user.slice/session-1.scope/cgroup.threads"), "42\n43\n");
        assert_eq!(e.cg.cgroup_path(42), "/user.slice/session-1.scope");
        assert_eq!(e.cg.proc_cgroup(42), b"0::/user.slice/session-1.scope\n");

        // Both scope and ancestor report populated 1.
        assert_eq!(e.read_text("/sys/fs/cgroup/user.slice/cgroup.events"), "populated 1\nfrozen 0\n");
        assert_eq!(e.read_text("/sys/fs/cgroup/user.slice/session-1.scope/cgroup.events"), "populated 1\nfrozen 0\n");

        // Populated scope cannot be removed.
        assert_eq!(
            e.vfs.rmdir(&e.ctx, &e.cred, At::Cwd, b"/sys/fs/cgroup/user.slice/session-1.scope"),
            Err(Errno::EBUSY)
        );

        // Moving unknown PID fails with ESRCH.
        assert_eq!(e.write_text("/sys/fs/cgroup/user.slice/session-1.scope/cgroup.procs", "9999\n"), Err(Errno::ESRCH));

        // Fork inherits parent's cgroup.
        e.cg.on_fork(42, 100);
        assert_eq!(e.cg.cgroup_path(100), "/user.slice/session-1.scope");

        // Exiting removes PIDs and clears populated flag so rmdir succeeds.
        e.cg.on_exit(42);
        e.cg.on_exit(100);
        assert_eq!(e.read_text("/sys/fs/cgroup/user.slice/session-1.scope/cgroup.events"), "populated 0\nfrozen 0\n");
        assert_eq!(e.read_text("/sys/fs/cgroup/user.slice/cgroup.events"), "populated 0\nfrozen 0\n");
        assert_eq!(e.vfs.rmdir(&e.ctx, &e.cred, At::Cwd, b"/sys/fs/cgroup/user.slice/session-1.scope"), Ok(()));
    }

    #[test]
    fn controllers_subtree_control_and_threaded_mode() {
        let src = FakeSource::new(1, &[1, 42]);
        let e = Env::new(src, &["cpu", "pids"]);
        assert_eq!(e.read_text("/sys/fs/cgroup/cgroup.controllers"), "cpu pids\n");
        assert_eq!(e.write_text("/sys/fs/cgroup/cgroup.subtree_control", "+cpu +pids\n"), Ok(11));
        assert_eq!(e.read_text("/sys/fs/cgroup/cgroup.subtree_control"), "cpu pids\n");
        assert_eq!(e.write_text("/sys/fs/cgroup/cgroup.subtree_control", "+memory\n"), Err(Errno::ENOENT));
        assert_eq!(e.write_text("/sys/fs/cgroup/cgroup.subtree_control", "bogus\n"), Err(Errno::EINVAL));
        assert_eq!(e.write_text("/sys/fs/cgroup/cgroup.subtree_control", "-cpu\n"), Ok(5));
        assert_eq!(e.read_text("/sys/fs/cgroup/cgroup.subtree_control"), "pids\n");

        // Child sees only controllers enabled in parent's subtree_control.
        e.vfs.mkdir(&e.ctx, &e.cred, At::Cwd, b"/sys/fs/cgroup/app", 0o755).unwrap();
        assert_eq!(e.read_text("/sys/fs/cgroup/app/cgroup.controllers"), "pids\n");
        e.vfs.mkdir(&e.ctx, &e.cred, At::Cwd, b"/sys/fs/cgroup/app/workers", 0o755).unwrap();

        // Domain cgroup rejects direct thread migration.
        assert_eq!(e.write_text("/sys/fs/cgroup/app/workers/cgroup.threads", "42\n"), Err(Errno::EOPNOTSUPP));
        // Switching to threaded allows thread migration and marks parent domain threaded.
        assert_eq!(e.write_text("/sys/fs/cgroup/app/workers/cgroup.type", "threaded\n"), Ok(9));
        assert_eq!(e.read_text("/sys/fs/cgroup/app/workers/cgroup.type"), "threaded\n");
        assert_eq!(e.read_text("/sys/fs/cgroup/app/cgroup.type"), "domain threaded\n");
        assert_eq!(e.write_text("/sys/fs/cgroup/app/workers/cgroup.threads", "42\n"), Ok(3));
        assert_eq!(e.read_text("/sys/fs/cgroup/app/workers/cgroup.threads"), "42\n");
    }
}
