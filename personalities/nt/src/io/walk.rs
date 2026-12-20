//! Case-insensitive, case-preserving lookup over the case-sensitive VFS.
//!
//! An NT path below a volume is walked one component at a time from the
//! volume's root (or from the directory a relative open starts at). Each
//! component is looked up in its directory:
//!
//! 1. the name exactly as given (UTF-8), which is one VFS lookup;
//! 2. otherwise every entry of the directory whose name equals the
//!    component without case ([`super::names::eq_fold`]).
//!
//! **Names that differ only in case.** The VFS can hold `Readme` and
//! `README` side by side (a Linux program made them); NT cannot tell them
//! apart. Poly decides: an exact match wins; otherwise the entry whose name
//! is smallest as bytes (`README` before `Readme`) is the one a lookup
//! finds, so the choice is stable whatever order the directory lists in.
//! Directory enumeration lists both, each with its own case. Creating a
//! name that matches an existing one without case finds that one (a
//! `FILE_CREATE` is `STATUS_OBJECT_NAME_COLLISION`), as on Windows.
//!
//! Intermediate components follow symbolic links (with the VFS's own rules:
//! an absolute target starts at the VFS root, the host-visible `Z:`); the
//! last one does unless the open asks for `FILE_OPEN_REPARSE_POINT`. Below
//! a symbolic link's target, names are case-sensitive again (the VFS
//! resolves the target). A missing directory on the way is
//! `STATUS_OBJECT_PATH_NOT_FOUND`, a file on the way too (to be confirmed by
//! the spec agent: Windows may say `STATUS_OBJECT_PATH_NOT_FOUND` or
//! `STATUS_NOT_A_DIRECTORY`).

use super::names::{self, component_to_vfs, eq_fold, fold, vfs_to_wide};
use super::{NodeKey, VfsRoot, status_of};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use poly_ntobj::NtStatus;
use poly_ntobj::status::STATUS_OBJECT_PATH_NOT_FOUND;
use poly_vfs::{At, Errno, FileType, NodeRef, OpenFlags};

/// Where a walk ended.
#[derive(Debug)]
pub struct Resolved {
    /// The directory the last component is in; `None` when the path named
    /// the starting directory itself.
    pub parent: Option<NodeRef>,
    /// The last component's name on disk (as found, or as it would be
    /// created). Empty when `parent` is `None`.
    pub name: Vec<u8>,
    /// The path below the volume root, `\`-separated, with each existing
    /// component in its on-disk case.
    pub path: Vec<u16>,
    /// The node the path names, if it exists.
    pub node: Option<NodeRef>,
}

/// The name in `dir` that `component` finds, without case, if any.
///
/// When `dir` already has a fresh [`FoldCache`] index (its per-directory
/// generation has not moved), the index is checked first so case-mismatched
/// names and negative probes never trigger an uncached linear filesystem
/// directory scan (ADR 0091). Otherwise an exact VFS lookup is tried before
/// indexing the directory.
pub fn find_child(vr: &VfsRoot, dir: &NodeRef, component: &[u16]) -> Result<Option<Vec<u8>>, NtStatus> {
    Ok(find_child_node(vr, dir, component)?.map(|(name, _)| name))
}

/// A matched directory entry name and, when resolved by exact lookup, its already-opened node.
type FoundEntry = (Vec<u8>, Option<NodeRef>);

/// Like [`find_child`], also returning the `NodeRef` if an exact lookup already
/// resolved it so [`resolve`] avoids a redundant second `vfs.lookup`.
fn find_child_node(vr: &VfsRoot, dir: &NodeRef, component: &[u16]) -> Result<Option<FoundEntry>, NtStatus> {
    let found = find_named(vr, dir, component)?;
    if found.is_none() && component.contains(&u16::from(b'~')) {
        return Ok(find_alias(vr, dir, component)?.map(|n| (n, None)));
    }
    Ok(found)
}

/// The entry of `dir` whose generated short name is `component` (`poly_kernelbase::shortname`:
/// Poly's file systems keep no short names, so `GetShortPathNameW` makes them from the
/// directory's entries, and a path made of them opens the same files).
fn find_alias(vr: &VfsRoot, dir: &NodeRef, component: &[u16]) -> Result<Option<Vec<u8>>, NtStatus> {
    let names: Vec<Vec<u8>> = list(vr, dir)?.into_iter().filter(|n| n != b"." && n != b"..").collect();
    let wide: Vec<Vec<u16>> = names.iter().map(|n| vfs_to_wide(n)).collect();
    // The creation time as directory queries report it: the stored one, else the last write.
    let creation = |i: usize| -> u64 {
        let Ok(node) = vr.vfs.lookup(&vr.ctx, &vr.cred, At::Node(dir), &names[i], false) else { return 0 };
        let stored = node.getxattr(&vr.cred, super::info::NT_XATTR).map(|v| super::info::Stored::parse(&v));
        match stored.ok().and_then(|s| s.creation) {
            Some(c) => c as u64,
            None => node.attr().map_or(0, |a| super::info::nt_time(a.mtime) as u64),
        }
    };
    let at = poly_kernelbase::shortname::alias_target(&wide, component, creation);
    Ok(at.map(|i| names[i].clone()))
}

/// [`find_child_node`] without the short names.
fn find_named(vr: &VfsRoot, dir: &NodeRef, component: &[u16]) -> Result<Option<FoundEntry>, NtStatus> {
    let exact = component_to_vfs(component)?;
    if !FoldCache::may_index(dir) {
        if let Some(node) = lookup_exact(vr, dir, &exact)? {
            return Ok(Some((exact, Some(node))));
        }
        return Ok(scan(vr, dir, component)?.map(|n| (n, None)));
    }
    let key = NodeKey::of(dir)?;
    let dir_gen = vr.vfs.dir_generation(dir);
    let folded = fold(component);
    {
        let mut cache = vr.fold.borrow_mut();
        if let Some(found) = cache.try_cached(vr, dir, key, dir_gen, &exact, &folded)? {
            if found.is_none() {
                cache.pending = Some((key, dir_gen, exact));
            }
            return Ok(found.map(|n| (n, None)));
        }
    }
    // Directory is not yet indexed (or its generation moved past any single-entry pending update):
    // try one exact lookup first so exact-case opens on cold directories avoid `readdir`.
    if let Some(node) = lookup_exact(vr, dir, &exact)? {
        return Ok(Some((exact, Some(node))));
    }
    // Miss: snapshot the directory into FoldCache (reading generation before `list` so any
    // concurrent mutation invalidates the snapshot cleanly).
    let snap_gen = vr.vfs.dir_generation(dir);
    let mut index = DirIndex::new();
    for name in list(vr, dir)? {
        if name != b"." && name != b".." {
            index.entry(fold(&vfs_to_wide(&name))).or_default().insert(name);
        }
    }
    let mut cache = vr.fold.borrow_mut();
    let chosen = choose_spelling(index.get(&folded), &exact);
    cache.insert(key, snap_gen, index);
    if chosen.is_none() {
        cache.pending = Some((key, snap_gen, exact));
    }
    Ok(chosen.map(|n| (n, None)))
}

/// Pick the NT spelling from a bucket of case-equal names: exact match wins, else smallest bytes.
fn choose_spelling(names: Option<&BTreeSet<Vec<u8>>>, exact: &[u8]) -> Option<Vec<u8>> {
    let names = names?;
    if names.contains(exact) { Some(exact.to_vec()) } else { names.iter().next().cloned() }
}

/// Every name in `dir` equal to `component` without case, smallest (as
/// bytes) first: what a directory query for a pattern without wildcards
/// lists, without reading the whole directory where it has an index.
pub fn find_all(vr: &VfsRoot, dir: &NodeRef, component: &[u16]) -> Result<Vec<Vec<u8>>, NtStatus> {
    if !FoldCache::may_index(dir) {
        let mut all: Vec<Vec<u8>> = list(vr, dir)?
            .into_iter()
            .filter(|n| n != b"." && n != b".." && eq_fold(&vfs_to_wide(n), component))
            .collect();
        all.sort();
        return Ok(all);
    }
    let key = NodeKey::of(dir)?;
    let dir_gen = vr.vfs.dir_generation(dir);
    vr.fold.borrow_mut().spellings(vr, dir, key, dir_gen, component)
}

/// Look up `name` exactly in `dir`, returning its `NodeRef` if present.
fn lookup_exact(vr: &VfsRoot, dir: &NodeRef, name: &[u8]) -> Result<Option<NodeRef>, NtStatus> {
    match vr.vfs.lookup(&vr.ctx, &vr.cred, At::Node(dir), name, false) {
        Ok(node) => Ok(Some(node)),
        Err(Errno::ENOENT) => Ok(None),
        Err(e) => Err(status_of(e)),
    }
}

/// Whether `dir` has an entry spelled exactly `name`.
fn exists(vr: &VfsRoot, dir: &NodeRef, name: &[u8]) -> Result<bool, NtStatus> {
    Ok(lookup_exact(vr, dir, name)?.is_some())
}

/// The smallest name (as bytes) in `dir` equal to `component` without case,
/// by reading the whole directory.
fn scan(vr: &VfsRoot, dir: &NodeRef, component: &[u16]) -> Result<Option<Vec<u8>>, NtStatus> {
    let mut best: Option<Vec<u8>> = None;
    for name in list(vr, dir)? {
        if name == b"." || name == b".." {
            continue;
        }
        if eq_fold(&vfs_to_wide(&name), component) && best.as_ref().is_none_or(|b| name < *b) {
            best = Some(name);
        }
    }
    Ok(best)
}

/// The names of one directory by their upcased form, each with every
/// spelling the directory has (smallest first).
type DirIndex = BTreeMap<Vec<u16>, BTreeSet<Vec<u8>>>;

/// How many directories a [`FoldCache`] keeps.
const FOLD_CACHE_DIRS: usize = 128;

#[derive(Debug)]
struct DirEntry {
    key: NodeKey,
    /// Per-directory VFS generation when `index` was built or updated.
    dir_gen: u64,
    /// True if `index` was incrementally updated via the `pending` fast path
    /// (e.g., a create or rename in this directory), so matched names are
    /// re-checked with `exists` in case an old name disappeared in a rename.
    may_have_stale: bool,
    index: DirIndex,
}

/// Case-folded indexes of the directories case-insensitive lookups visited
/// last (ADR 0091).
///
/// Each cached directory tracks its own per-directory VFS generation
/// ([`Vfs::dir_generation`]), so mutations in unrelated directories (such as
/// temp/cache writes) never invalidate hot read-mostly directories like
/// `C:\Windows\System32`. One step more in the same directory is accepted when
/// it is the name the last lookup missed now being there (making thousands of
/// files in one directory stays O(log N) per file).
///
/// [`Vfs::dir_generation`]: poly_vfs::Vfs::dir_generation
#[derive(Debug, Default)]
pub struct FoldCache {
    /// Most recently used last.
    dirs: Vec<DirEntry>,
    /// The last lookup that found nothing: `(dir_key, dir_gen_at_miss, name)`.
    pending: Option<(NodeKey, u64, Vec<u8>)>,
}

impl FoldCache {
    /// Only directories whose names change through the VFS alone are
    /// indexed: the file systems that let the VFS cache lookups, and tmpfs
    /// (which does not, lookups being as cheap there). A procfs or devpts
    /// makes and removes entries by itself.
    fn may_index(dir: &NodeRef) -> bool {
        let info = dir.mount().fs().info();
        info.cache_lookups || info.name == "tmpfs"
    }

    /// Bring `key`'s cached entry (if present) up to `dir_gen`. Returns its
    /// index in `self.dirs` if fresh, or `None` if missing or invalidated.
    fn fresh_pos(&mut self, vr: &VfsRoot, dir: &NodeRef, key: NodeKey, dir_gen: u64) -> Option<usize> {
        let pos = self.dirs.iter().position(|e| e.key == key)?;
        if self.dirs[pos].dir_gen == dir_gen {
            return Some(pos);
        }
        // Single-entry create shortcut in the same directory: accept `dir_gen + 1`
        // if the previously missed name now exists in `dir`.
        if self.dirs[pos].dir_gen + 1 == dir_gen
            && let Some((pkey, pgen, pname)) = self.pending.take()
            && pkey == key
            && pgen + 1 == dir_gen
            && exists(vr, dir, &pname).unwrap_or(false)
        {
            self.dirs[pos].index.entry(fold(&vfs_to_wide(&pname))).or_default().insert(pname);
            self.dirs[pos].dir_gen = dir_gen;
            self.dirs[pos].may_have_stale = true;
            return Some(pos);
        }
        self.dirs.remove(pos);
        None
    }

    fn touch(&mut self, pos: usize) -> usize {
        let last = self.dirs.len() - 1;
        if pos != last {
            let entry = self.dirs.remove(pos);
            self.dirs.push(entry);
        }
        last
    }

    /// Try to answer a lookup for `(exact, folded)` from an already-cached
    /// fresh entry for `key`. Returns `Ok(None)` if `key` is not cached fresh;
    /// `Ok(Some(None))` on a definitive cache negative hit; `Ok(Some(Some(name)))`
    /// on a cache positive hit.
    fn try_cached(
        &mut self,
        vr: &VfsRoot,
        dir: &NodeRef,
        key: NodeKey,
        dir_gen: u64,
        exact: &[u8],
        folded: &[u16],
    ) -> Result<Option<Option<Vec<u8>>>, NtStatus> {
        let Some(pos) = self.fresh_pos(vr, dir, key, dir_gen) else {
            return Ok(None);
        };
        let pos = self.touch(pos);
        let may_have_stale = self.dirs[pos].may_have_stale;
        let chosen = choose_spelling(self.dirs[pos].index.get(folded), exact);
        if may_have_stale
            && let Some(ref name) = chosen
            && !exists(vr, dir, name)?
        {
            // A rename removed an older entry while adding `pending`: drop stale index.
            self.dirs.remove(pos);
            return Ok(None);
        }
        Ok(Some(chosen))
    }

    fn insert(&mut self, key: NodeKey, dir_gen: u64, index: DirIndex) {
        if let Some(pos) = self.dirs.iter().position(|e| e.key == key) {
            self.dirs.remove(pos);
        } else if self.dirs.len() >= FOLD_CACHE_DIRS {
            self.dirs.remove(0);
        }
        self.dirs.push(DirEntry { key, dir_gen, may_have_stale: false, index });
    }

    /// The names `component` finds in `dir` (key `key`), smallest first,
    /// from its index, read now if it has none.
    fn lookup(
        &mut self,
        vr: &VfsRoot,
        dir: &NodeRef,
        key: NodeKey,
        dir_gen: u64,
        component: &[u16],
    ) -> Result<(Vec<Vec<u8>>, bool), NtStatus> {
        let pos = match self.fresh_pos(vr, dir, key, dir_gen) {
            Some(i) => self.touch(i),
            None => {
                let snap_gen = vr.vfs.dir_generation(dir);
                let mut index = DirIndex::new();
                for name in list(vr, dir)? {
                    if name != b"." && name != b".." {
                        index.entry(fold(&vfs_to_wide(&name))).or_default().insert(name);
                    }
                }
                self.insert(key, snap_gen, index);
                self.dirs.len() - 1
            }
        };
        let entry = &self.dirs[pos];
        let names = entry.index.get(&fold(component)).map(|n| n.iter().cloned().collect()).unwrap_or_default();
        Ok((names, entry.may_have_stale))
    }

    /// The spellings of `component` in `dir` (key `key`), smallest first,
    /// each checked to exist when the entry used the `pending` shortcut.
    fn spellings(
        &mut self,
        vr: &VfsRoot,
        dir: &NodeRef,
        key: NodeKey,
        dir_gen: u64,
        component: &[u16],
    ) -> Result<Vec<Vec<u8>>, NtStatus> {
        let (names, may_have_stale) = self.lookup(vr, dir, key, dir_gen, component)?;
        if !may_have_stale {
            return Ok(names);
        }
        let mut all = true;
        for n in &names {
            all &= exists(vr, dir, n)?;
        }
        if all {
            return Ok(names);
        }
        self.forget(key);
        let dir_gen = vr.vfs.dir_generation(dir);
        Ok(self.lookup(vr, dir, key, dir_gen, component)?.0)
    }

    /// Drop `key`'s index.
    fn forget(&mut self, key: NodeKey) {
        self.dirs.retain(|e| e.key != key);
    }
}

/// Every name in directory `dir`, in the order the file system lists them
/// (`.` and `..` included when it has them).
pub fn list(vr: &VfsRoot, dir: &NodeRef) -> Result<Vec<Vec<u8>>, NtStatus> {
    let file = vr
        .vfs
        .open(&vr.ctx, &vr.cred, At::Node(dir), b".", OpenFlags::RDONLY | OpenFlags::DIRECTORY, 0)
        .map_err(status_of)?;
    let mut out = Vec::new();
    file.read_dir(&mut |e| {
        out.push(e.name.to_vec());
        true
    })
    .map_err(status_of)?;
    Ok(out)
}

/// Walk `components` from `start` (whose own path below the volume root is
/// `start_path`).
pub fn resolve(
    vr: &VfsRoot,
    start: &NodeRef,
    start_path: &[u16],
    components: &[&[u16]],
    follow_last: bool,
) -> Result<Resolved, NtStatus> {
    let mut path: Vec<u16> = start_path.to_vec();
    let Some((last, middle)) = components.split_last() else {
        return Ok(Resolved { parent: None, name: Vec::new(), path, node: Some(start.clone()) });
    };
    let mut dir = start.clone();
    for comp in middle {
        let (name, cached_node) = find_child_node(vr, &dir, comp)?.ok_or(STATUS_OBJECT_PATH_NOT_FOUND)?;
        let next = match cached_node {
            Some(n) if n.kind().map_err(status_of)? != FileType::Symlink => n,
            _ => vr.vfs.lookup(&vr.ctx, &vr.cred, At::Node(&dir), &name, true).map_err(|e| match e {
                Errno::ENOENT | Errno::ENOTDIR => STATUS_OBJECT_PATH_NOT_FOUND,
                e => status_of(e),
            })?,
        };
        if next.kind().map_err(status_of)? != FileType::Directory {
            return Err(STATUS_OBJECT_PATH_NOT_FOUND);
        }
        push_component(&mut path, &vfs_to_wide(&name));
        dir = next;
    }
    let found = find_child_node(vr, &dir, last)?;
    let (name, node) = match found {
        Some((name, cached_node)) => {
            let node = match cached_node {
                Some(n) if !follow_last || n.kind().map_err(status_of)? != FileType::Symlink => Some(n),
                _ => match vr.vfs.lookup(&vr.ctx, &vr.cred, At::Node(&dir), &name, follow_last) {
                    Ok(n) => Some(n),
                    // A dangling symbolic link, followed: the name exists but
                    // there is nothing to open.
                    Err(Errno::ENOENT) => None,
                    Err(e) => return Err(status_of(e)),
                },
            };
            push_component(&mut path, &vfs_to_wide(&name));
            (name, node)
        }
        None => {
            push_component(&mut path, last);
            (component_to_vfs(last)?, None)
        }
    };
    Ok(Resolved { parent: Some(dir), name, path, node })
}

/// `path` + `\` + `component`.
pub fn push_component(path: &mut Vec<u16>, component: &[u16]) {
    path.push(b'\\' as u16);
    path.extend_from_slice(component);
}

/// For messages: the path as a string.
pub fn show(path: &[u16]) -> alloc::string::String {
    names::display(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::boxed::Box;
    use alloc::sync::Arc;
    use poly_vfs::{Clock, Cred, Timespec, Tmpfs, Vfs};

    struct ZeroClock;
    impl Clock for ZeroClock {
        fn now(&self) -> Timespec {
            Timespec::default()
        }
    }

    #[test]
    fn fold_cache_survives_unrelated_directory_mutations_and_handles_same_dir_changes() {
        let vfs: &'static Vfs = Box::leak(Box::new(Vfs::new(Arc::new(Tmpfs::new(Arc::new(ZeroClock))))));
        let ctx = vfs.root_context().unwrap();
        let cred = Cred::root();
        vfs.mkdir(&ctx, &cred, At::Cwd, b"/sys", 0o755).unwrap();
        vfs.mkdir(&ctx, &cred, At::Cwd, b"/tmp", 0o755).unwrap();
        let _ =
            vfs.open(&ctx, &cred, At::Cwd, b"/sys/Kernel32.dll", OpenFlags::CREAT | OpenFlags::RDWR, 0o644).unwrap();
        let sys_dir = vfs.lookup(&ctx, &cred, At::Cwd, b"/sys", true).unwrap();
        let vr = VfsRoot { vfs, ctx: vfs.root_context().unwrap(), cred: Cred::root(), fold: Default::default() };

        let w = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        // Miss populates FoldCache for /sys and finds case-mismatched entry.
        assert_eq!(find_child(&vr, &sys_dir, &w("KERNEL32.DLL")).unwrap(), Some(b"Kernel32.dll".to_vec()));
        assert_eq!(find_child(&vr, &sys_dir, &w("missing.dll")).unwrap(), None);
        assert_eq!(vr.fold.borrow().dirs.len(), 1);
        let gen_before = vr.fold.borrow().dirs[0].dir_gen;

        // Mutating /tmp must not evict or invalidate /sys's FoldCache entry.
        for i in 0..10 {
            let p = alloc::format!("/tmp/f{i}.tmp");
            let _ = vfs.open(&ctx, &cred, At::Cwd, p.as_bytes(), OpenFlags::CREAT | OpenFlags::RDWR, 0o644).unwrap();
        }
        assert_eq!(find_child(&vr, &sys_dir, &w("kernel32.dll")).unwrap(), Some(b"Kernel32.dll".to_vec()));
        assert_eq!(find_child(&vr, &sys_dir, &w("missing2.dll")).unwrap(), None);
        assert_eq!(vr.fold.borrow().dirs[0].dir_gen, gen_before);

        // Creating a file in /sys is immediately visible via pending shortcut and exact match.
        let _ =
            vfs.open(&ctx, &cred, At::Cwd, b"/sys/missing2.dll", OpenFlags::CREAT | OpenFlags::RDWR, 0o644).unwrap();
        assert_eq!(find_child(&vr, &sys_dir, &w("MISSING2.DLL")).unwrap(), Some(b"missing2.dll".to_vec()));

        // Renaming inside /sys drops any stale old name cleanly.
        vfs.rename(&ctx, &cred, At::Cwd, b"/sys/missing2.dll", At::Cwd, b"/sys/renamed.dll", Default::default())
            .unwrap();
        assert_eq!(find_child(&vr, &sys_dir, &w("missing2.dll")).unwrap(), None);
        assert_eq!(find_child(&vr, &sys_dir, &w("RENAMED.DLL")).unwrap(), Some(b"renamed.dll".to_vec()));
    }
}
