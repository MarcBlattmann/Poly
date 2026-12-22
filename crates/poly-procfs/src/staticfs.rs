//! A read-only file system of fixed directories, symbolic links and files
//! whose contents a function makes on every read: what the kernel's sysfs
//! is (sysfs(5)).

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use poly_vfs::{Attr, DirEntry, Errno, FileSystem, FileType, FsInfo, FsStats, Ino, NewNode, RenameFlags, Result};
use poly_vfs::{DeviceId, SetAttr, Timespec};

/// Makes a file's contents.
pub type Contents = Box<dyn Fn() -> Vec<u8> + Send + Sync>;

/// Handles writes to a writable attribute file (e.g. `/sys/.../uevent`).
pub type Writer = Box<dyn Fn(&[u8]) -> Result<usize> + Send + Sync>;

enum Kind {
    Dir {
        /// Entries in insertion order (preserved by `readdir`).
        entries: Vec<(Box<[u8]>, Ino)>,
        /// Indices into `entries` sorted by name for O(log N) `lookup`.
        sorted: Vec<usize>,
    },
    File {
        read: Contents,
        write: Option<Writer>,
    },
    StaticFile {
        bytes: Box<[u8]>,
        write: Option<Writer>,
    },
    Link(Box<[u8]>),
}

struct Node {
    parent: Ino,
    kind: Kind,
    perm: u16,
}

/// A tree built once with [`StaticFsBuilder`] and never changed by anyone:
/// every change is `EROFS` (the file system reports itself read-only), and
/// the contents of a file are made afresh on each read.
pub struct StaticFs {
    name: &'static str,
    magic: u64,
    nodes: Vec<Node>,
    time: Timespec,
}

impl core::fmt::Debug for StaticFs {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StaticFs").field("name", &self.name).field("nodes", &self.nodes.len()).finish()
    }
}

/// Builds a [`StaticFs`] from paths.
pub struct StaticFsBuilder {
    fs: StaticFs,
}

impl core::fmt::Debug for StaticFsBuilder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.fs.fmt(f)
    }
}

/// The root's inode number. Inode `n` is entry `n - 1` of the node table.
const ROOT: Ino = 1;

impl StaticFsBuilder {
    /// An empty tree named `name` (its type in `/proc/mounts`), with
    /// `statfs` magic number `magic`, whose nodes all have timestamp `time`.
    pub fn new(name: &'static str, magic: u64, time: Timespec) -> StaticFsBuilder {
        let root = Node { parent: ROOT, kind: Kind::Dir { entries: Vec::new(), sorted: Vec::new() }, perm: 0o755 };
        StaticFsBuilder { fs: StaticFs { name, magic, nodes: alloc::vec![root], time } }
    }

    /// The inode of directory `path` (`/`-separated, relative to the root),
    /// made with its missing parents.
    pub fn dir(&mut self, path: &str) -> Ino {
        let mut at = ROOT;
        for name in path.split('/').filter(|n| !n.is_empty()) {
            at = match self.child(at, name.as_bytes()) {
                Some(ino) => ino,
                None => self.add(at, name.as_bytes(), Kind::Dir { entries: Vec::new(), sorted: Vec::new() }, 0o755),
            };
        }
        at
    }

    fn child(&self, dir: Ino, name: &[u8]) -> Option<Ino> {
        match &self.fs.nodes[(dir - 1) as usize].kind {
            Kind::Dir { entries, .. } => entries.iter().find(|(n, _)| &**n == name).map(|(_, i)| *i),
            _ => None,
        }
    }

    fn add(&mut self, dir: Ino, name: &[u8], kind: Kind, perm: u16) -> Ino {
        let ino = self.fs.nodes.len() as Ino + 1;
        self.fs.nodes.push(Node { parent: dir, kind, perm });
        match &mut self.fs.nodes[(dir - 1) as usize].kind {
            Kind::Dir { entries, .. } => entries.push((name.into(), ino)),
            _ => panic!("StaticFs: a parent that is not a directory"),
        }
        ino
    }

    fn split(path: &str) -> (&str, &str) {
        let path = path.trim_end_matches('/');
        match path.rfind('/') {
            Some(i) => (&path[..i], &path[i + 1..]),
            None => ("", path),
        }
    }

    /// A file at `path` (parents made as needed) whose contents `f` makes,
    /// readable by everyone.
    pub fn file(&mut self, path: &str, f: impl Fn() -> Vec<u8> + Send + Sync + 'static) -> &mut Self {
        let (dir, name) = Self::split(path);
        let dir = self.dir(dir);
        assert!(self.child(dir, name.as_bytes()).is_none(), "StaticFs: {path} made twice");
        self.add(dir, name.as_bytes(), Kind::File { read: Box::new(f), write: None }, 0o444);
        self
    }

    /// A writable attribute file at `path` (mode `0o644`): `read` makes its
    /// contents and `write` receives writes (e.g. sysfs `uevent` triggers).
    pub fn rw_file(
        &mut self,
        path: &str,
        read: impl Fn() -> Vec<u8> + Send + Sync + 'static,
        write: impl Fn(&[u8]) -> Result<usize> + Send + Sync + 'static,
    ) -> &mut Self {
        let (dir, name) = Self::split(path);
        let dir = self.dir(dir);
        assert!(self.child(dir, name.as_bytes()).is_none(), "StaticFs: {path} made twice");
        self.add(dir, name.as_bytes(), Kind::File { read: Box::new(read), write: Some(Box::new(write)) }, 0o644);
        self
    }

    /// A file with fixed text.
    pub fn text(&mut self, path: &str, text: &str) -> &mut Self {
        let (dir, name) = Self::split(path);
        let dir = self.dir(dir);
        assert!(self.child(dir, name.as_bytes()).is_none(), "StaticFs: {path} made twice");
        self.add(dir, name.as_bytes(), Kind::StaticFile { bytes: text.as_bytes().into(), write: None }, 0o444);
        self
    }

    /// A writable attribute file with fixed text on read and a write handler.
    pub fn rw_text(
        &mut self,
        path: &str,
        text: &str,
        write: impl Fn(&[u8]) -> Result<usize> + Send + Sync + 'static,
    ) -> &mut Self {
        let (dir, name) = Self::split(path);
        let dir = self.dir(dir);
        assert!(self.child(dir, name.as_bytes()).is_none(), "StaticFs: {path} made twice");
        self.add(
            dir,
            name.as_bytes(),
            Kind::StaticFile { bytes: text.as_bytes().into(), write: Some(Box::new(write)) },
            0o644,
        );
        self
    }

    /// A symbolic link at `path` to `target`.
    pub fn link(&mut self, path: &str, target: &str) -> &mut Self {
        let (dir, name) = Self::split(path);
        let dir = self.dir(dir);
        assert!(self.child(dir, name.as_bytes()).is_none(), "StaticFs: {path} made twice");
        self.add(dir, name.as_bytes(), Kind::Link(target.as_bytes().into()), 0o777);
        self
    }

    pub fn build(mut self) -> Arc<StaticFs> {
        for node in &mut self.fs.nodes {
            if let Kind::Dir { entries, sorted } = &mut node.kind {
                *sorted = (0..entries.len()).collect();
                sorted.sort_unstable_by(|&a, &b| entries[a].0.cmp(&entries[b].0));
            }
        }
        Arc::new(self.fs)
    }
}

impl StaticFs {
    #[inline]
    fn node(&self, ino: Ino) -> Result<&Node> {
        usize::try_from(ino).ok().and_then(|i| i.checked_sub(1)).and_then(|i| self.nodes.get(i)).ok_or(Errno::ENOENT)
    }

    #[inline]
    fn node_kind(kind: &Kind) -> FileType {
        match kind {
            Kind::Dir { .. } => FileType::Directory,
            Kind::File { .. } | Kind::StaticFile { .. } => FileType::Regular,
            Kind::Link(_) => FileType::Symlink,
        }
    }
}

impl FileSystem for StaticFs {
    fn info(&self) -> FsInfo {
        FsInfo { name: self.name, read_only: true, cache_lookups: true }
    }

    fn root(&self) -> Ino {
        ROOT
    }

    fn lookup(&self, dir: Ino, name: &[u8]) -> Result<Ino> {
        let node = self.node(dir)?;
        let Kind::Dir { entries, sorted } = &node.kind else { return Err(Errno::ENOTDIR) };
        if name == b".." {
            return Ok(node.parent);
        }
        sorted
            .binary_search_by(|&idx| (*entries[idx].0).cmp(name))
            .map(|pos| entries[sorted[pos]].1)
            .map_err(|_| Errno::ENOENT)
    }

    fn getattr(&self, ino: Ino) -> Result<Attr> {
        let node = self.node(ino)?;
        let (kind, nlink, size) = match &node.kind {
            Kind::Dir { .. } => (FileType::Directory, 2, 0),
            Kind::File { .. } | Kind::StaticFile { .. } => (FileType::Regular, 1, 4096),
            Kind::Link(t) => (FileType::Symlink, 1, t.len() as u64),
        };
        Ok(Attr {
            ino,
            kind,
            perm: node.perm,
            nlink,
            uid: 0,
            gid: 0,
            size,
            rdev: DeviceId::default(),
            atime: self.time,
            mtime: self.time,
            ctime: self.time,
            blocks: 0,
            blksize: 4096,
        })
    }

    fn setattr(&self, _: Ino, _: &SetAttr) -> Result<Attr> {
        Err(Errno::EROFS)
    }

    fn create(&self, _: Ino, _: &[u8], _: &NewNode) -> Result<Ino> {
        Err(Errno::EROFS)
    }

    fn mkdir(&self, _: Ino, _: &[u8], _: u16, _: u32, _: u32) -> Result<Ino> {
        Err(Errno::EROFS)
    }

    fn symlink(&self, _: Ino, _: &[u8], _: &[u8], _: u32, _: u32) -> Result<Ino> {
        Err(Errno::EROFS)
    }

    fn link(&self, _: Ino, _: &[u8], _: Ino) -> Result<()> {
        Err(Errno::EROFS)
    }

    fn unlink(&self, _: Ino, _: &[u8]) -> Result<()> {
        Err(Errno::EROFS)
    }

    fn rmdir(&self, _: Ino, _: &[u8]) -> Result<()> {
        Err(Errno::EROFS)
    }

    fn rename(&self, _: Ino, _: &[u8], _: Ino, _: &[u8], _: RenameFlags) -> Result<()> {
        Err(Errno::EROFS)
    }

    fn readlink(&self, ino: Ino) -> Result<Vec<u8>> {
        match &self.node(ino)?.kind {
            Kind::Link(t) => Ok(t.to_vec()),
            _ => Err(Errno::EINVAL),
        }
    }

    fn writable_file(&self, ino: Ino) -> bool {
        matches!(
            self.node(ino),
            Ok(Node { kind: Kind::File { write: Some(_), .. } | Kind::StaticFile { write: Some(_), .. }, .. })
        )
    }

    fn read(&self, ino: Ino, offset: u64, buf: &mut [u8]) -> Result<usize> {
        match &self.node(ino)?.kind {
            Kind::StaticFile { bytes, .. } => Ok(crate::copy_at(bytes, offset, buf)),
            Kind::File { read, .. } => Ok(crate::copy_at(&read(), offset, buf)),
            Kind::Dir { .. } => Err(Errno::EISDIR),
            Kind::Link(_) => Err(Errno::EINVAL),
        }
    }

    fn write(&self, ino: Ino, _offset: u64, buf: &[u8]) -> Result<usize> {
        match &self.node(ino)?.kind {
            Kind::File { write: Some(w), .. } | Kind::StaticFile { write: Some(w), .. } => w(buf),
            Kind::File { write: None, .. } | Kind::StaticFile { write: None, .. } | Kind::Link(_) => Err(Errno::EROFS),
            Kind::Dir { .. } => Err(Errno::EISDIR),
        }
    }

    fn truncate(&self, ino: Ino, _size: u64) -> Result<()> {
        if self.writable_file(ino) { Ok(()) } else { Err(Errno::EROFS) }
    }

    fn readdir(&self, dir: Ino, pos: u64, emit: &mut dyn FnMut(&DirEntry<'_>) -> bool) -> Result<()> {
        let node = self.node(dir)?;
        let Kind::Dir { entries, .. } = &node.kind else { return Err(Errno::ENOTDIR) };
        let dots = [(&b"."[..], dir), (&b".."[..], node.parent)];
        let all = dots.iter().map(|(n, i)| (*n, *i)).chain(entries.iter().map(|(n, i)| (&**n, *i)));
        for (at, (name, ino)) in all.enumerate().skip(usize::try_from(pos).unwrap_or(usize::MAX)) {
            let kind = Self::node_kind(&self.node(ino)?.kind);
            if !emit(&DirEntry { ino, kind, name, next: at as u64 + 1 }) {
                break;
            }
        }
        Ok(())
    }

    fn statfs(&self) -> Result<FsStats> {
        Ok(FsStats { magic: self.magic, block_size: 4096, fragment_size: 4096, name_max: 255, ..FsStats::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::sync::Arc;
    use core::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn writable_attribute_file_reads_writes_and_truncates() {
        let writes = Arc::new(AtomicUsize::new(0));
        let writes_cb = Arc::clone(&writes);
        let mut b = StaticFsBuilder::new("sysfs", poly_vfs::SYSFS_MAGIC, Timespec::default());
        b.text("ro", "readonly\n");
        b.rw_text("uevent", "MAJOR=13\nMINOR=64\n", move |buf| {
            writes_cb.fetch_add(1, Ordering::Relaxed);
            if buf.starts_with(b"add") { Ok(buf.len()) } else { Err(Errno::EINVAL) }
        });
        let fs = b.build();
        let ro = fs.lookup(fs.root(), b"ro").unwrap();
        let rw = fs.lookup(fs.root(), b"uevent").unwrap();

        assert!(!fs.writable_file(ro));
        assert!(fs.writable_file(rw));
        assert_eq!(fs.getattr(ro).unwrap().perm, 0o444);
        assert_eq!(fs.getattr(rw).unwrap().perm, 0o644);
        assert_eq!(fs.write(ro, 0, b"x"), Err(Errno::EROFS));
        assert_eq!(fs.truncate(ro, 0), Err(Errno::EROFS));

        let mut buf = [0u8; 32];
        let n = fs.read(rw, 0, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"MAJOR=13\nMINOR=64\n");
        assert_eq!(fs.truncate(rw, 0), Ok(()));
        assert_eq!(fs.write(rw, 0, b"add\n"), Ok(4));
        assert_eq!(fs.write(rw, 0, b"bogus\n"), Err(Errno::EINVAL));
        assert_eq!(writes.load(Ordering::Relaxed), 2);
    }
}
