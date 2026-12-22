//! overlayfs (ADR 0168) as a [`poly_vfs::FileSystem`] over directories of
//! other file systems.
//!
//! An [`Overlay`] shows an optional writable *upper* layer and one or more
//! read-only *lower* layers as one tree:
//!
//! - **Lookup** takes a name from the highest layer that has it. A
//!   non-directory hides everything below it, a directory merges with the
//!   directories of the same name below it, unless it is *opaque* (it carries
//!   the extended attribute `overlay.opaque` = `y`), and a *whiteout* (a
//!   character device 0:0) hides the name in every layer below.
//! - **Reading** is done on the highest layer's object. Anything that
//!   changes an object first *copies it up* to the upper layer (missing
//!   parent directories as empty copies with the lower directory's mode and
//!   owner, files with their data, holes kept, times and extended
//!   attributes); the lower layers are never changed.
//! - **Deleting** a name that a lower layer has leaves a whiteout; a
//!   directory created over a whiteout is opaque.
//! - **Renaming** a file moves its upper copy and leaves a whiteout behind
//!   if a lower layer has the old name; a directory that exists in a lower
//!   layer can only be renamed with `redirect_dir=on` (`EXDEV` otherwise): the
//!   upper layer then gets the directory under the new name with a
//!   `trusted.overlay.redirect` attribute naming the lower directory, which
//!   lookups follow (`redirect_dir=on|off|follow`; `nofollow` refuses entries
//!   that carry one).
//!
//! Every overlay inode is one name in the merged tree (a lower file with two
//! names is two inodes, as with `index=off`), found again by its place in
//! the tree; an inode whose name was removed keeps what it showed, so an
//! unlinked open file stays readable. The attributes `trusted.overlay.*`
//! (`user.overlay.*` with `userxattr`) are the overlay's own and hidden.

#![no_std]
extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use poly_vfs::lock::{Lock, RawLock, RawSpinLock};
use poly_vfs::xattr::SetMode;
use poly_vfs::{
    Attr, DeviceId, DirEntry, Errno, FileSystem, FileType, FsInfo, FsStats, Ino, NewNode, RenameFlags, Result, SetAttr,
    SetTime,
};

/// The `f_type` of overlayfs (`linux/magic.h`).
pub const OVERLAYFS_SUPER_MAGIC: u64 = 0x794c_7630;
const ROOT: Ino = 1;
const COPY_CHUNK: usize = 128 * 1024;
type ReaddirRow = (Ino, FileType, usize, usize, u64);

/// One layer: a directory of a file system.
#[derive(Clone)]
pub struct Layer {
    pub fs: Arc<dyn FileSystem>,
    pub root: Ino,
}

impl core::fmt::Debug for Layer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Layer").field("root", &self.root).finish_non_exhaustive()
    }
}

/// `redirect_dir=`: whether renaming a lower directory is supported, and
/// whether redirects that are in the layers already are followed. Only `On`
/// makes redirects; `NoFollow` makes every entry that carries one unusable
/// (`EPERM`); `Off` and `Follow` follow them (a kernel built with the
/// always-follow setting does that for `off`, the spec sheet of
/// overlayfs_copyup).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redirect {
    Off,
    Follow,
    NoFollow,
    On,
}

impl Redirect {
    /// The option's value (`on`, `off`, `follow`, `nofollow`).
    pub fn from_value(v: &[u8]) -> Result<Redirect> {
        match v {
            b"on" => Ok(Redirect::On),
            b"off" => Ok(Redirect::Off),
            b"nofollow" => Ok(Redirect::NoFollow),
            b"follow" => Ok(Redirect::Follow),
            _ => Err(Errno::EINVAL),
        }
    }
}

/// The option string as mountinfo shows it: `redirect_dir=off` and
/// `redirect_dir=follow` are left out (they are what the kernel does without
/// the option), `on` and `nofollow` stay.
pub fn shown_options(data: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    for part in data.split(|&b| b == b',') {
        if part == b"redirect_dir=off" || part == b"redirect_dir=follow" {
            continue;
        }
        if !out.is_empty() {
            out.push(b',');
        }
        out.extend_from_slice(part);
    }
    out
}

/// The longest absolute redirect value (the leading `/` counted).
const MAX_REDIRECT: usize = 256;
/// How many redirects in a row are followed.
const MAX_FOLLOW: usize = 8;

/// How an overlay is made.
#[derive(Clone, Debug)]
pub struct Config {
    /// The writable layer, if any.
    pub upper: Option<Layer>,
    /// The lower layers, highest first.
    pub lowers: Vec<Layer>,
    /// `userxattr`: keep the markers in `user.overlay.*`.
    pub userxattr: bool,
    pub redirect: Redirect,
}

#[derive(Clone, Copy, Debug)]
struct Real {
    layer: usize,
    ino: Ino,
}

/// Inline storage for the underlying layer object(s) an overlay inode maps to.
/// Regular files, symlinks, and single-layer directories never heap-allocate.
#[derive(Clone, Debug)]
enum RealSet {
    Unresolved,
    Single(Real),
    Merged(Vec<Real>),
}

impl RealSet {
    #[inline]
    fn from_vec(mut v: Vec<Real>) -> RealSet {
        if v.len() == 1 { RealSet::Single(v.pop().unwrap()) } else { RealSet::Merged(v) }
    }

    #[inline]
    fn as_slice(&self) -> Option<&[Real]> {
        match self {
            RealSet::Unresolved => None,
            RealSet::Single(r) => Some(core::slice::from_ref(r)),
            RealSet::Merged(v) => Some(v.as_slice()),
        }
    }

    #[inline]
    fn first(&self) -> Option<Real> {
        match self {
            RealSet::Unresolved => None,
            RealSet::Single(r) => Some(*r),
            RealSet::Merged(v) => v.first().copied(),
        }
    }

    #[inline]
    fn is_resolved(&self) -> bool {
        !matches!(self, RealSet::Unresolved)
    }
}

#[derive(Debug)]
struct Node {
    parent: Ino,
    name: Box<[u8]>,
    kind: FileType,
    /// The objects it shows, highest first (a merged directory has several,
    /// anything else one); `Unresolved` until looked up.
    real: RealSet,
    /// Directories: interned child name → overlay inode (borrowed `&[u8]` lookups).
    children: BTreeMap<Box<[u8]>, Ino>,
    /// Directories: a stable position for each name listed so far.
    cookies: BTreeMap<Box<[u8]>, u64>,
    next_cookie: u64,
}

#[derive(Debug)]
struct State {
    /// Dense inode table: `ino` 1 is `nodes[0]`, `ino` k is `nodes[k - 1]`.
    nodes: Vec<Node>,
}

/// A mounted overlay.
pub struct Overlay<L: RawLock + Default + 'static = RawSpinLock> {
    layers: Vec<Layer>,
    has_upper: bool,
    opaque: &'static [u8],
    redirect_attr: &'static [u8],
    internal: &'static [u8],
    redirect: Redirect,
    state: Lock<L, State>,
}

impl<L: RawLock + Default + 'static> core::fmt::Debug for Overlay<L> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Overlay").field("layers", &self.layers.len()).finish_non_exhaustive()
    }
}

/// The names of a redirect value: one name (relative), or the parts of an
/// absolute path. A value that is empty, ends in `/`, has a `/` inside a
/// relative value or `..` (or an empty part) in it is unusable.
fn redirect_components(value: &[u8]) -> Result<Vec<Vec<u8>>> {
    if value.is_empty() || value.last() == Some(&b'/') {
        return Err(Errno::EINVAL);
    }
    let body = if value[0] == b'/' { &value[1..] } else { value };
    if value[0] != b'/' && body.contains(&b'/') {
        return Err(Errno::EINVAL);
    }
    let mut out = Vec::new();
    for c in body.split(|&b| b == b'/') {
        if c.is_empty() || c == b".." || c == b"." {
            return Err(Errno::EINVAL);
        }
        out.push(c.to_vec());
    }
    Ok(out)
}

fn whiteout_node() -> NewNode {
    NewNode { kind: FileType::CharDevice, perm: 0, uid: 0, gid: 0, rdev: DeviceId::new(0, 0) }
}

fn is_whiteout(a: &Attr) -> bool {
    a.kind == FileType::CharDevice && a.rdev == DeviceId::new(0, 0)
}

struct Ops<'a, L: RawLock + Default + 'static> {
    o: &'a Overlay<L>,
    s: &'a mut State,
}

impl<L: RawLock + Default + 'static> Overlay<L> {
    /// Makes the overlay of `config`'s layers.
    pub fn new(config: Config) -> Result<Overlay<L>> {
        if config.lowers.is_empty() {
            return Err(Errno::EINVAL);
        }
        let has_upper = config.upper.is_some();
        let mut layers = Vec::new();
        layers.extend(config.upper);
        layers.extend(config.lowers);
        let (opaque, redirect_attr, internal): (&'static [u8], &'static [u8], &'static [u8]) = if config.userxattr {
            (b"user.overlay.opaque", b"user.overlay.redirect", b"user.overlay.")
        } else {
            (b"trusted.overlay.opaque", b"trusted.overlay.redirect", b"trusted.overlay.")
        };
        let mut root_real = Vec::new();
        for (i, l) in layers.iter().enumerate() {
            root_real.push(Real { layer: i, ino: l.root });
            // An opaque root hides the layers below it.
            if i + 1 < layers.len() && l.fs.getxattr(l.root, opaque).is_ok_and(|v| v == b"y") {
                break;
            }
        }
        let nodes = vec![Node {
            parent: ROOT,
            name: Box::new([]),
            kind: FileType::Directory,
            real: RealSet::from_vec(root_real),
            children: BTreeMap::new(),
            cookies: BTreeMap::new(),
            next_cookie: 2,
        }];
        Ok(Overlay {
            layers,
            has_upper,
            opaque,
            redirect_attr,
            internal,
            redirect: config.redirect,
            state: Lock::new(State { nodes }),
        })
    }

    fn with<R>(&self, f: impl FnOnce(&mut Ops<'_, L>) -> Result<R>) -> Result<R> {
        let mut s = self.state.lock();
        let mut ops = Ops { o: self, s: &mut s };
        f(&mut ops)
    }
}

impl<L: RawLock + Default + 'static> Ops<'_, L> {
    #[inline]
    fn layer(&self, i: usize) -> &Layer {
        &self.o.layers[i]
    }

    #[inline]
    fn up(&self) -> Result<&Layer> {
        if self.o.has_upper { Ok(&self.o.layers[0]) } else { Err(Errno::EROFS) }
    }

    #[inline]
    fn is_upper(&self, r: &Real) -> bool {
        self.o.has_upper && r.layer == 0
    }

    #[inline]
    fn node(&self, ino: Ino) -> Result<&Node> {
        usize::try_from(ino).ok().and_then(|i| i.checked_sub(1)).and_then(|i| self.s.nodes.get(i)).ok_or(Errno::ENOENT)
    }

    #[inline]
    fn node_mut(&mut self, ino: Ino) -> Result<&mut Node> {
        usize::try_from(ino)
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| self.s.nodes.get_mut(i))
            .ok_or(Errno::ENOENT)
    }

    /// Ensures `ino` has resolved its underlying layer object(s) and returns
    /// its topmost `Real` without cloning a `Vec`.
    #[inline]
    fn top_real(&mut self, ino: Ino) -> Result<Real> {
        if let Some(top) = self.node(ino)?.real.first() {
            return Ok(top);
        }
        self.resolve_real(ino)?;
        self.node(ino)?.real.first().ok_or(Errno::ENOENT)
    }

    /// Resolves `ino`'s `real` set in place if it was only listed so far.
    fn resolve_real(&mut self, ino: Ino) -> Result<()> {
        if self.node(ino)?.real.is_resolved() {
            return Ok(());
        }
        let (parent, name) = {
            let n = self.node(ino)?;
            (n.parent, n.name.to_vec())
        };
        let p = self.real(parent)?;
        let (real, _) = self.find_child(&p, &name)?.ok_or(Errno::ENOENT)?;
        if let Ok(n) = self.node_mut(ino) {
            n.real = RealSet::from_vec(real);
        }
        Ok(())
    }

    /// What the node shows (looked up now if it was only listed).
    fn real(&mut self, ino: Ino) -> Result<Vec<Real>> {
        self.resolve_real(ino)?;
        Ok(self.node(ino)?.real.as_slice().unwrap_or(&[]).to_vec())
    }

    fn is_opaque(&self, r: &Real) -> bool {
        let l = self.layer(r.layer);
        l.fs.getxattr(r.ino, self.o.opaque).is_ok_and(|v| v == b"y")
    }

    /// What `name` is in the merged directory whose parts are `parent`.
    fn find_child(&self, parent: &[Real], name: &[u8]) -> Result<Option<(Vec<Real>, FileType)>> {
        let mut out: Vec<Real> = Vec::new();
        let mut kind: Option<FileType> = None;
        for (idx, p) in parent.iter().enumerate() {
            let l = self.layer(p.layer);
            let child = match l.fs.lookup(p.ino, name) {
                Ok(c) => c,
                Err(Errno::ENOENT) => continue,
                Err(e) => return Err(e),
            };
            let a = l.fs.getattr(child)?;
            if is_whiteout(&a) {
                break;
            }
            let r = Real { layer: p.layer, ino: child };
            match kind {
                None => {
                    kind = Some(a.kind);
                    out.push(r);
                    if a.kind != FileType::Directory {
                        break;
                    }
                }
                Some(_) => {
                    if a.kind != FileType::Directory {
                        break;
                    }
                    out.push(r);
                }
            }
            if a.kind == FileType::Directory {
                let has_more_parent = idx + 1 < parent.len();
                let has_lower_layers = r.layer + 1 < self.o.layers.len();
                if (has_lower_layers || self.o.redirect == Redirect::NoFollow)
                    && let Some(v) = self.redirect_of(&r)
                {
                    // The directory's content is the lower directory the
                    // redirect names, not what the same name has below.
                    if self.o.redirect == Redirect::NoFollow {
                        return Err(Errno::EPERM);
                    }
                    let targets = self.follow_redirect(parent, r.layer, &v, 0)?;
                    out.extend(targets);
                    break;
                }
                if has_more_parent && self.is_opaque(&r) {
                    break;
                }
            }
        }
        Ok(kind.map(|k| (out, k)))
    }

    /// The redirect attribute of directory `r`, if it has one.
    fn redirect_of(&self, r: &Real) -> Option<Vec<u8>> {
        self.layer(r.layer).fs.getxattr(r.ino, self.o.redirect_attr).ok()
    }

    /// The directories a redirect `value` held by an entry of layer `layer`
    /// names: looked up in the layers below that layer only, merged. A
    /// relative value is a sibling of the entry (a name in the parts of its
    /// parent), an absolute one counts from the overlay's root. A value that
    /// names nothing or a file names no directory at all.
    fn follow_redirect(&self, parent: &[Real], layer: usize, value: &[u8], depth: usize) -> Result<Vec<Real>> {
        if depth >= MAX_FOLLOW {
            return Err(Errno::ELOOP);
        }
        let absolute = value.first() == Some(&b'/');
        let comps = redirect_components(value)?;
        let starts: Vec<(usize, Ino)> = if absolute {
            (layer + 1..self.o.layers.len()).map(|j| (j, self.layer(j).root)).collect()
        } else {
            parent.iter().filter(|p| p.layer > layer).map(|p| (p.layer, p.ino)).collect()
        };
        let found = self.walk_layers(&starts, &comps)?;
        let mut out = Vec::new();
        for r in found {
            out.push(r);
            if let Some(v) = self.redirect_of(&r) {
                // A redirect in the layer below is followed in turn.
                let up_parent =
                    if absolute { self.parts_at(&comps[..comps.len() - 1], r.layer)? } else { parent.to_vec() };
                out.extend(self.follow_redirect(&up_parent, r.layer, &v, depth + 1)?);
                break;
            }
        }
        Ok(out)
    }

    /// The merged directories of the absolute path `comps` in the layers
    /// below `layer`.
    fn parts_at(&self, comps: &[Vec<u8>], layer: usize) -> Result<Vec<Real>> {
        let starts: Vec<(usize, Ino)> = (layer + 1..self.o.layers.len()).map(|j| (j, self.layer(j).root)).collect();
        self.walk_layers(&starts, comps)
    }

    /// The directory `comps` names below each of `starts` (a layer and a
    /// directory of it), highest layer first, up to the first layer that
    /// hides what is below it (a whiteout, a file, an opaque directory).
    fn walk_layers(&self, starts: &[(usize, Ino)], comps: &[Vec<u8>]) -> Result<Vec<Real>> {
        let mut out = Vec::new();
        for &(layer, start) in starts {
            let l = self.layer(layer);
            let mut cur = start;
            let mut missing = false;
            let mut blocked = false;
            for c in comps {
                let child = match l.fs.lookup(cur, c) {
                    Ok(c) => c,
                    Err(Errno::ENOENT) => {
                        missing = true;
                        break;
                    }
                    Err(e) => return Err(e),
                };
                let a = l.fs.getattr(child)?;
                if is_whiteout(&a) || a.kind != FileType::Directory {
                    blocked = true;
                    break;
                }
                cur = child;
            }
            if blocked {
                break;
            }
            if missing {
                continue;
            }
            let r = Real { layer, ino: cur };
            out.push(r);
            if self.is_opaque(&r) {
                break;
            }
        }
        Ok(out)
    }

    /// Whether a lower layer of directory `parent` has `name` (not hidden by
    /// a whiteout above it).
    fn lower_has(&self, parent: &[Real], name: &[u8]) -> Result<bool> {
        for p in parent {
            if self.is_upper(p) {
                continue;
            }
            let l = self.layer(p.layer);
            match l.fs.lookup(p.ino, name) {
                Ok(c) => {
                    let a = l.fs.getattr(c)?;
                    return Ok(!is_whiteout(&a));
                }
                Err(Errno::ENOENT) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    fn intern(&mut self, parent: Ino, name: &[u8], kind: FileType, real: RealSet) -> Ino {
        if let Ok(p) = self.node(parent)
            && let Some(&i) = p.children.get(name)
        {
            if real.is_resolved()
                && let Ok(n) = self.node_mut(i)
            {
                n.real = real;
            }
            return i;
        }
        let ino = (self.s.nodes.len() as Ino) + 1;
        let boxed: Box<[u8]> = name.into();
        self.s.nodes.push(Node {
            parent,
            name: boxed.clone(),
            kind,
            real,
            children: BTreeMap::new(),
            cookies: BTreeMap::new(),
            next_cookie: 2,
        });
        if let Ok(p) = self.node_mut(parent) {
            p.children.insert(boxed, ino);
        }
        ino
    }

    /// The node for `name` in `dir`, if the name exists in the merged tree.
    fn lookup_child(&mut self, dir: Ino, name: &[u8]) -> Result<Option<Ino>> {
        if let Some(&i) = self.node(dir)?.children.get(name) {
            return Ok(Some(i));
        }
        let p = self.real(dir)?;
        match self.find_child(&p, name)? {
            Some((real, kind)) => Ok(Some(self.intern(dir, name, kind, RealSet::from_vec(real)))),
            None => Ok(None),
        }
    }

    fn check_dir(&mut self, dir: Ino) -> Result<()> {
        if self.node(dir)?.kind == FileType::Directory { Ok(()) } else { Err(Errno::ENOTDIR) }
    }

    // ----- redirects -----

    /// Where the lower content of directory `ino` is, as an absolute path of
    /// the lower layers (`None` for a directory with no lower content).
    fn origin_path(&mut self, ino: Ino) -> Result<Option<Vec<Vec<u8>>>> {
        if ino == ROOT {
            return Ok(Some(Vec::new()));
        }
        let real = self.real(ino)?;
        if real.iter().all(|r| self.is_upper(r)) {
            return Ok(None);
        }
        let (parent, name) = {
            let n = self.node(ino)?;
            (n.parent, n.name.to_vec())
        };
        let mut base = self.origin_path(parent)?.unwrap_or_default();
        if self.is_upper(&real[0])
            && let Some(v) = self.redirect_of(&real[0])
        {
            // A redirect of the overlay's own: its value names the origin.
            if v.first() == Some(&b'/') {
                return Ok(Some(redirect_components(&v)?));
            }
            base.push(v);
            return Ok(Some(base));
        }
        base.push(name);
        Ok(Some(base))
    }

    /// The redirect value for directory `src` moving from the directory
    /// `from` (where it is called `name`) to the directory `to`: `None` when
    /// it has no lower content, else the name of the lower directory alone
    /// while it stays in its parent, the lower path from the root otherwise
    /// (and an absolute value stays absolute). `EXDEV` when that is too long.
    fn redirect_value(&mut self, src: Ino, from: Ino, name: &[u8], to: Ino) -> Result<Option<Vec<u8>>> {
        let Some(origin) = self.origin_path(src)? else { return Ok(None) };
        let real = self.real(src)?;
        let existing = if self.is_upper(&real[0]) { self.redirect_of(&real[0]) } else { None };
        let value = if from == to {
            match existing {
                Some(v) => v,
                None => name.to_vec(),
            }
        } else {
            let mut v = Vec::new();
            for c in &origin {
                v.push(b'/');
                v.extend_from_slice(c);
            }
            v
        };
        if value.len() > MAX_REDIRECT {
            return Err(Errno::EXDEV);
        }
        Ok(Some(value))
    }

    /// Whether a lower layer has a directory `name` in the merged directory
    /// whose parts are `parent`.
    fn lower_has_dir(&self, parent: &[Real], name: &[u8]) -> Result<bool> {
        for p in parent {
            if self.is_upper(p) {
                continue;
            }
            let l = self.layer(p.layer);
            match l.fs.lookup(p.ino, name) {
                Ok(c) => {
                    let a = l.fs.getattr(c)?;
                    return Ok(a.kind == FileType::Directory);
                }
                Err(Errno::ENOENT) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    // ----- copy-up -----

    fn copy_data(&self, src: &Layer, sino: Ino, dst: &Layer, dino: Ino, size: u64) -> Result<()> {
        if size == 0 {
            return dst.fs.truncate(dino, 0);
        }
        let chunk = (size as usize).min(COPY_CHUNK);
        let mut buf = vec![0u8; chunk];
        let mut at = 0u64;
        while at < size {
            let n = src.fs.read(sino, at, &mut buf)?;
            if n == 0 {
                break;
            }
            // Zero blocks stay holes.
            if buf[..n].iter().any(|&b| b != 0) {
                let mut done = 0;
                while done < n {
                    let w = dst.fs.write(dino, at + done as u64, &buf[done..n])?;
                    if w == 0 {
                        return Err(Errno::EIO);
                    }
                    done += w;
                }
            }
            at += n as u64;
        }
        dst.fs.truncate(dino, size)
    }

    fn copy_xattrs(&self, src: &Layer, sino: Ino, dst: &Layer, dino: Ino) {
        let Ok(list) = src.fs.listxattr(sino) else { return };
        for name in list.split(|&b| b == 0).filter(|n| !n.is_empty()) {
            if name.starts_with(self.o.internal) {
                continue;
            }
            if let Ok(v) = src.fs.getxattr(sino, name) {
                let _ = dst.fs.setxattr(dino, name, &v, SetMode::default());
            }
        }
    }

    /// Makes sure `ino` is in the upper layer and returns its upper inode.
    fn ensure_upper(&mut self, ino: Ino) -> Result<Ino> {
        let up = self.up()?.clone();
        let real = self.real(ino)?;
        if self.is_upper(&real[0]) {
            return Ok(real[0].ino);
        }
        let (parent, name) = {
            let n = self.node(ino)?;
            (n.parent, n.name.to_vec())
        };
        let parent_up = self.ensure_upper(parent)?;
        // The parent may have gained the name meanwhile (a rename).
        let src = real[0];
        let sl = self.layer(src.layer).clone();
        let a = sl.fs.getattr(src.ino)?;
        let new = match a.kind {
            FileType::Directory => up.fs.mkdir(parent_up, &name, a.perm, a.uid, a.gid)?,
            FileType::Symlink => {
                let target = sl.fs.readlink(src.ino)?;
                up.fs.symlink(parent_up, &name, &target, a.uid, a.gid)?
            }
            FileType::Regular => {
                let n = up.fs.create(
                    parent_up,
                    &name,
                    &NewNode {
                        kind: FileType::Regular,
                        perm: a.perm,
                        uid: a.uid,
                        gid: a.gid,
                        rdev: DeviceId::default(),
                    },
                )?;
                self.copy_data(&sl, src.ino, &up, n, a.size)?;
                n
            }
            kind => {
                up.fs.create(parent_up, &name, &NewNode { kind, perm: a.perm, uid: a.uid, gid: a.gid, rdev: a.rdev })?
            }
        };
        let set = SetAttr {
            perm: Some(a.perm),
            uid: Some(a.uid),
            gid: Some(a.gid),
            atime: Some(SetTime::At(a.atime)),
            mtime: Some(SetTime::At(a.mtime)),
            ..SetAttr::default()
        };
        if a.kind == FileType::Symlink {
            let _ = up.fs.setattr(new, &SetAttr { uid: Some(a.uid), gid: Some(a.gid), ..SetAttr::default() });
        } else {
            up.fs.setattr(new, &set)?;
        }
        self.copy_xattrs(&sl, src.ino, &up, new);
        if a.kind == FileType::Directory && self.redirect_of(&src).is_some() {
            // The lower directory shows what its redirect names: the copy
            // keeps that by redirecting to the lower entry itself.
            up.fs.setxattr(new, self.o.redirect_attr, &name, SetMode::default()).map_err(|_| Errno::EIO)?;
        }
        let new_real = if a.kind == FileType::Directory {
            let mut r = Vec::with_capacity(real.len() + 1);
            r.push(Real { layer: 0, ino: new });
            r.extend_from_slice(&real);
            RealSet::Merged(r)
        } else {
            RealSet::Single(Real { layer: 0, ino: new })
        };
        if let Ok(n) = self.node_mut(ino) {
            n.real = new_real;
        }
        Ok(new)
    }

    /// Takes the whiteout at `name` in upper directory `dir` away, if there is one.
    fn remove_whiteout(&self, up: &Layer, dir: Ino, name: &[u8]) -> Result<bool> {
        match up.fs.lookup(dir, name) {
            Ok(c) => {
                let a = up.fs.getattr(c)?;
                if is_whiteout(&a) {
                    up.fs.unlink(dir, name)?;
                    return Ok(true);
                }
                Ok(false)
            }
            Err(Errno::ENOENT) => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn forget(&mut self, parent: Ino, name: &[u8]) {
        if let Ok(p) = self.node_mut(parent) {
            p.children.remove(name);
        }
    }

    // ----- merged listing -----

    /// Collects merged directory entries into a single contiguous name buffer
    /// `name_buf` with `(start, end, kind)` spans — zero per-name heap allocs.
    fn merged_names_flat(&mut self, dir: Ino, name_buf: &mut Vec<u8>) -> Result<Vec<(usize, usize, FileType)>> {
        let parts = self.real(dir)?;
        let multi = parts.len() > 1;
        // Open-addressed hash set over spans `(start, end)` in `name_buf` for O(1) dedup.
        let mut ht_slots: Vec<Option<(u64, usize, usize)>> = Vec::new();
        let mut ht_len = 0usize;
        let mut out: Vec<(usize, usize, FileType)> = Vec::new();
        let mut layer_entries: Vec<(usize, usize, FileType, Ino)> = Vec::new();

        #[inline]
        fn hash_bytes(b: &[u8]) -> u64 {
            let mut h = 0xcbf2_9ce4_8422_2325u64;
            for &x in b {
                h ^= u64::from(x);
                h = h.wrapping_mul(0x1000_0000_01b3);
            }
            h ^ (h >> 32)
        }

        for p in &parts {
            let l = self.layer(p.layer).clone();
            layer_entries.clear();
            let mut pos = 0;
            loop {
                let before = layer_entries.len();
                let mut last_next = pos;
                let mut count = 0usize;
                l.fs.readdir(p.ino, pos, &mut |e| {
                    last_next = e.next;
                    count += 1;
                    if e.name != b"." && e.name != b".." {
                        let s = name_buf.len();
                        name_buf.extend_from_slice(e.name);
                        layer_entries.push((s, name_buf.len(), e.kind, e.ino));
                    }
                    count < 256
                })?;
                if count == 0 {
                    break;
                }
                pos = last_next;
                if count < 256 {
                    break;
                }
                let _ = before;
            }
            for &(s, e, kind, ino) in &layer_entries {
                if multi {
                    let name = &name_buf[s..e];
                    let h = hash_bytes(name);
                    if ht_slots.is_empty() || (ht_len + 1) * 2 >= ht_slots.len() {
                        let new_cap = (ht_slots.len() * 2).max(64);
                        let mut new_slots = vec![None; new_cap];
                        let mask = new_cap - 1;
                        for entry in ht_slots.into_iter().flatten() {
                            let mut idx = (entry.0 as usize) & mask;
                            while new_slots[idx].is_some() {
                                idx = (idx + 1) & mask;
                            }
                            new_slots[idx] = Some(entry);
                        }
                        ht_slots = new_slots;
                    }
                    let mask = ht_slots.len() - 1;
                    let mut idx = (h as usize) & mask;
                    let mut dup = false;
                    loop {
                        match ht_slots[idx] {
                            Some((eh, es, ee)) => {
                                if eh == h && &name_buf[es..ee] == name {
                                    dup = true;
                                    break;
                                }
                                idx = (idx + 1) & mask;
                            }
                            None => {
                                ht_slots[idx] = Some((h, s, e));
                                ht_len += 1;
                                break;
                            }
                        }
                    }
                    if dup {
                        continue;
                    }
                }
                if kind == FileType::CharDevice && is_whiteout(&l.fs.getattr(ino)?) {
                    continue;
                }
                out.push((s, e, kind));
            }
        }
        Ok(out)
    }

    fn dir_is_empty(&mut self, dir: Ino) -> Result<bool> {
        let mut name_buf = Vec::new();
        Ok(self.merged_names_flat(dir, &mut name_buf)?.is_empty())
    }

    fn make_whiteout(&self, up: &Layer, dir: Ino, name: &[u8]) -> Result<()> {
        up.fs.create(dir, name, &whiteout_node()).map(|_| ())
    }

    fn lookup(&mut self, dir: Ino, name: &[u8]) -> Result<Ino> {
        self.check_dir(dir)?;
        if name == b".." {
            return Ok(self.node(dir)?.parent);
        }
        let ino = self.lookup_child(dir, name)?.ok_or(Errno::ENOENT)?;
        // A name that was only listed so far is looked up now: an entry
        // that cannot be used (a redirect that is refused or bad) fails here.
        self.resolve_real(ino)?;
        Ok(ino)
    }

    fn add_child(&mut self, dir: Ino, name: &[u8], kind: FileType, upper: Ino) -> Ino {
        self.intern(dir, name, kind, RealSet::Single(Real { layer: 0, ino: upper }))
    }

    fn create(&mut self, dir: Ino, name: &[u8], node: &NewNode) -> Result<Ino> {
        self.check_dir(dir)?;
        let up = self.up()?.clone();
        if self.lookup_child(dir, name)?.is_some() {
            return Err(Errno::EEXIST);
        }
        let up_dir = self.ensure_upper(dir)?;
        self.remove_whiteout(&up, up_dir, name)?;
        let n = up.fs.create(up_dir, name, node)?;
        Ok(self.add_child(dir, name, node.kind, n))
    }

    fn mkdir(&mut self, dir: Ino, name: &[u8], perm: u16, uid: u32, gid: u32) -> Result<Ino> {
        self.check_dir(dir)?;
        let up = self.up()?.clone();
        if self.lookup_child(dir, name)?.is_some() {
            return Err(Errno::EEXIST);
        }
        let up_dir = self.ensure_upper(dir)?;
        let hid = self.remove_whiteout(&up, up_dir, name)?;
        // With redirect_dir=on a directory made in a directory that exists
        // below is marked opaque too.
        let below = self.o.redirect == Redirect::On && self.real(dir)?.iter().any(|r| !self.is_upper(r));
        let n = up.fs.mkdir(up_dir, name, perm, uid, gid)?;
        if hid || below {
            up.fs.setxattr(n, self.o.opaque, b"y", SetMode::default()).map_err(|_| Errno::EIO)?;
        }
        Ok(self.add_child(dir, name, FileType::Directory, n))
    }

    fn symlink(&mut self, dir: Ino, name: &[u8], target: &[u8], uid: u32, gid: u32) -> Result<Ino> {
        self.check_dir(dir)?;
        let up = self.up()?.clone();
        if self.lookup_child(dir, name)?.is_some() {
            return Err(Errno::EEXIST);
        }
        let up_dir = self.ensure_upper(dir)?;
        self.remove_whiteout(&up, up_dir, name)?;
        let n = up.fs.symlink(up_dir, name, target, uid, gid)?;
        Ok(self.add_child(dir, name, FileType::Symlink, n))
    }

    fn link(&mut self, dir: Ino, name: &[u8], ino: Ino) -> Result<()> {
        self.check_dir(dir)?;
        let up = self.up()?.clone();
        if self.node(ino)?.kind == FileType::Directory {
            return Err(Errno::EPERM);
        }
        if self.lookup_child(dir, name)?.is_some() {
            return Err(Errno::EEXIST);
        }
        let target = self.ensure_upper(ino)?;
        let up_dir = self.ensure_upper(dir)?;
        self.remove_whiteout(&up, up_dir, name)?;
        up.fs.link(up_dir, name, target)?;
        let kind = self.node(ino)?.kind;
        self.add_child(dir, name, kind, target);
        Ok(())
    }

    fn remove(&mut self, dir: Ino, name: &[u8], is_dir: bool) -> Result<()> {
        self.check_dir(dir)?;
        let up = self.up()?.clone();
        let child = self.lookup_child(dir, name)?.ok_or(Errno::ENOENT)?;
        let kind = self.node(child)?.kind;
        if is_dir && kind != FileType::Directory {
            return Err(Errno::ENOTDIR);
        }
        if !is_dir && kind == FileType::Directory {
            return Err(Errno::EISDIR);
        }
        if is_dir && !self.dir_is_empty(child)? {
            return Err(Errno::ENOTEMPTY);
        }
        let up_dir = self.ensure_upper(dir)?;
        let real = self.real(child)?;
        if self.is_upper(&real[0]) {
            if is_dir {
                // What is left of the directory in the upper layer is whiteouts.
                let upper_dir = real[0].ino;
                let mut names = Vec::new();
                up.fs.readdir(upper_dir, 0, &mut |e| {
                    if e.name != b"." && e.name != b".." {
                        names.push(e.name.to_vec());
                    }
                    true
                })?;
                for n in names {
                    up.fs.unlink(upper_dir, &n)?;
                }
                up.fs.rmdir(up_dir, name)?;
            } else {
                up.fs.unlink(up_dir, name)?;
            }
        }
        let parent_real = self.real(dir)?;
        if self.lower_has(&parent_real, name)? {
            self.make_whiteout(&up, up_dir, name)?;
        }
        self.forget(dir, name);
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    fn rename(&mut self, od: Ino, on: &[u8], nd: Ino, nn: &[u8], flags: RenameFlags) -> Result<()> {
        self.check_dir(od)?;
        self.check_dir(nd)?;
        let up = self.up()?.clone();
        let src = self.lookup_child(od, on)?.ok_or(Errno::ENOENT)?;
        let dst = self.lookup_child(nd, nn)?;
        if dst.is_some() && flags.noreplace {
            return Err(Errno::EEXIST);
        }
        if flags.exchange && dst.is_none() {
            return Err(Errno::ENOENT);
        }
        if dst == Some(src) {
            return Ok(());
        }
        let src_kind = self.node(src)?.kind;
        let src_real = self.real(src)?;
        let from_lower = src_real.iter().any(|r| !self.is_upper(r));
        let redirects = self.o.redirect == Redirect::On;
        // The redirects a directory that exists in a lower layer needs at
        // its new place (only redirect_dir=on renames one).
        let mut src_redirect = None;
        let mut dst_redirect = None;
        if src_kind == FileType::Directory && from_lower {
            if !redirects {
                return Err(Errno::EXDEV);
            }
            src_redirect = self.redirect_value(src, od, on, nd)?;
        }
        if let Some(d) = dst {
            let dk = self.node(d)?.kind;
            if flags.exchange {
                if dk == FileType::Directory && self.real(d)?.iter().any(|r| !self.is_upper(r)) {
                    if !redirects {
                        return Err(Errno::EXDEV);
                    }
                    dst_redirect = self.redirect_value(d, nd, nn, od)?;
                }
            } else if src_kind == FileType::Directory {
                if dk != FileType::Directory {
                    return Err(Errno::ENOTDIR);
                }
                if !self.dir_is_empty(d)? {
                    return Err(Errno::ENOTEMPTY);
                }
            } else if dk == FileType::Directory {
                return Err(Errno::EISDIR);
            }
        }
        let src_up = self.ensure_upper(src)?;
        let up_od = self.ensure_upper(od)?;
        let up_nd = self.ensure_upper(nd)?;
        let mut dst_up = None;
        if flags.exchange
            && let Some(d) = dst
        {
            dst_up = Some(self.ensure_upper(d)?);
        }
        let new_parent_real = self.real(nd)?;
        let old_parent_real = self.real(od)?;
        let mut over_lower = false;
        if let Some(d) = dst
            && !flags.exchange
        {
            // A directory replacing a directory must not show what is below.
            over_lower = self.node(d)?.kind == FileType::Directory && self.lower_has(&new_parent_real, nn)?;
            if self.real(d).is_ok_and(|r| self.is_upper(&r[0])) && self.node(d)?.kind == FileType::Directory {
                // Its upper directory only holds whiteouts.
                let ud = self.real(d)?[0].ino;
                let mut names = Vec::new();
                up.fs.readdir(ud, 0, &mut |e| {
                    if e.name != b"." && e.name != b".." {
                        names.push(e.name.to_vec());
                    }
                    true
                })?;
                for n in names {
                    up.fs.unlink(ud, &n)?;
                }
            }
        } else if dst.is_none() {
            self.remove_whiteout(&up, up_nd, nn)?;
            over_lower = src_kind == FileType::Directory && self.lower_has(&new_parent_real, nn)?;
        }
        up.fs.rename(up_od, on, up_nd, nn, RenameFlags { noreplace: false, exchange: flags.exchange })?;
        if let Some(v) = &src_redirect {
            up.fs.setxattr(src_up, self.o.redirect_attr, v, SetMode::default()).map_err(|_| Errno::EIO)?;
        } else if over_lower {
            up.fs.setxattr(src_up, self.o.opaque, b"y", SetMode::default()).map_err(|_| Errno::EIO)?;
        }
        if flags.exchange {
            if let (Some(v), Some(du)) = (&dst_redirect, dst_up) {
                up.fs.setxattr(du, self.o.redirect_attr, v, SetMode::default()).map_err(|_| Errno::EIO)?;
            }
            // A directory that lands on the name of a lower directory must
            // not merge with it.
            if src_kind == FileType::Directory && src_redirect.is_none() && self.lower_has_dir(&new_parent_real, nn)? {
                up.fs.setxattr(src_up, self.o.opaque, b"y", SetMode::default()).map_err(|_| Errno::EIO)?;
            }
            if let (Some(d), Some(du)) = (dst, dst_up)
                && self.node(d)?.kind == FileType::Directory
                && dst_redirect.is_none()
                && self.lower_has_dir(&old_parent_real, on)?
            {
                up.fs.setxattr(du, self.o.opaque, b"y", SetMode::default()).map_err(|_| Errno::EIO)?;
            }
        }
        if !flags.exchange && self.lower_has(&old_parent_real, on)? {
            self.make_whiteout(&up, up_od, on)?;
        }
        // The nodes follow their objects.
        self.forget(od, on);
        self.forget(nd, nn);
        let nn_box: Box<[u8]> = nn.into();
        if let Ok(n) = self.node_mut(src) {
            n.parent = nd;
            n.name = nn_box.clone();
        }
        if let Ok(p) = self.node_mut(nd) {
            p.children.insert(nn_box, src);
        }
        if flags.exchange
            && let Some(d) = dst
        {
            let on_box: Box<[u8]> = on.into();
            if let Ok(n) = self.node_mut(d) {
                n.parent = od;
                n.name = on_box.clone();
            }
            if let Ok(p) = self.node_mut(od) {
                p.children.insert(on_box, d);
            }
        }
        Ok(())
    }

    fn collect_readdir(&mut self, dir: Ino, pos: u64, name_buf: &mut Vec<u8>) -> Result<Vec<ReaddirRow>> {
        self.check_dir(dir)?;
        let parent = self.node(dir)?.parent;
        let mut out: Vec<ReaddirRow> = Vec::new();
        if pos == 0 {
            let s = name_buf.len();
            name_buf.push(b'.');
            out.push((dir, FileType::Directory, s, name_buf.len(), 1));
        }
        if pos <= 1 {
            let s = name_buf.len();
            name_buf.extend_from_slice(b"..");
            out.push((parent, FileType::Directory, s, name_buf.len(), 2));
        }
        let names = self.merged_names_flat(dir, name_buf)?;
        // Give new names the next position; the listing is in position order.
        let mut listing: Vec<(u64, usize, usize, FileType)> = Vec::with_capacity(names.len());
        let mut sorted = true;
        let mut prev_c = 0u64;
        {
            let n = self.node_mut(dir)?;
            for (s, e, kind) in names {
                let name = &name_buf[s..e];
                let c = match n.cookies.get(name) {
                    Some(&c) => c,
                    None => {
                        let c = n.next_cookie;
                        n.next_cookie += 1;
                        n.cookies.insert(name.into(), c);
                        c
                    }
                };
                if c >= pos {
                    if c < prev_c {
                        sorted = false;
                    }
                    prev_c = c;
                    listing.push((c, s, e, kind));
                }
            }
        }
        if !sorted {
            listing.sort_by_key(|e| e.0);
        }
        out.reserve(listing.len());
        for (cookie, s, e, kind) in listing {
            let ino = self.intern(dir, &name_buf[s..e], kind, RealSet::Unresolved);
            out.push((ino, kind, s, e, cookie + 1));
        }
        Ok(out)
    }
}

impl<L: RawLock + Default + 'static> FileSystem for Overlay<L> {
    fn info(&self) -> FsInfo {
        FsInfo { name: "overlay", read_only: !self.has_upper, cache_lookups: false }
    }

    fn root(&self) -> Ino {
        ROOT
    }

    fn lookup(&self, dir: Ino, name: &[u8]) -> Result<Ino> {
        self.with(|o| o.lookup(dir, name))
    }

    fn getattr(&self, ino: Ino) -> Result<Attr> {
        let top = self.with(|o| o.top_real(ino))?;
        let mut a = self.layers[top.layer].fs.getattr(top.ino)?;
        a.ino = ino;
        Ok(a)
    }

    fn setattr(&self, ino: Ino, set: &SetAttr) -> Result<Attr> {
        self.with(|o| {
            let up = o.up()?.clone();
            let u = o.ensure_upper(ino)?;
            let mut a = up.fs.setattr(u, set)?;
            a.ino = ino;
            Ok(a)
        })
    }

    fn create(&self, dir: Ino, name: &[u8], node: &NewNode) -> Result<Ino> {
        self.with(|o| o.create(dir, name, node))
    }

    fn mkdir(&self, dir: Ino, name: &[u8], perm: u16, uid: u32, gid: u32) -> Result<Ino> {
        self.with(|o| o.mkdir(dir, name, perm, uid, gid))
    }

    fn symlink(&self, dir: Ino, name: &[u8], target: &[u8], uid: u32, gid: u32) -> Result<Ino> {
        self.with(|o| o.symlink(dir, name, target, uid, gid))
    }

    fn link(&self, dir: Ino, name: &[u8], ino: Ino) -> Result<()> {
        self.with(|o| o.link(dir, name, ino))
    }

    fn unlink(&self, dir: Ino, name: &[u8]) -> Result<()> {
        self.with(|o| o.remove(dir, name, false))
    }

    fn rmdir(&self, dir: Ino, name: &[u8]) -> Result<()> {
        self.with(|o| o.remove(dir, name, true))
    }

    fn rename(&self, od: Ino, on: &[u8], nd: Ino, nn: &[u8], flags: RenameFlags) -> Result<()> {
        self.with(|o| o.rename(od, on, nd, nn, flags))
    }

    fn readlink(&self, ino: Ino) -> Result<Vec<u8>> {
        let top = self.with(|o| o.top_real(ino))?;
        self.layers[top.layer].fs.readlink(top.ino)
    }

    fn read(&self, ino: Ino, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let top = self.with(|o| o.top_real(ino))?;
        self.layers[top.layer].fs.read(top.ino, offset, buf)
    }

    fn write(&self, ino: Ino, offset: u64, buf: &[u8]) -> Result<usize> {
        self.with(|o| {
            let up = o.up()?.clone();
            let u = o.ensure_upper(ino)?;
            up.fs.write(u, offset, buf)
        })
    }

    fn append(&self, ino: Ino, buf: &[u8]) -> Result<(u64, usize)> {
        self.with(|o| {
            let up = o.up()?.clone();
            let u = o.ensure_upper(ino)?;
            up.fs.append(u, buf)
        })
    }

    fn fallocate(&self, ino: Ino, mode: u32, offset: u64, len: u64) -> Result<()> {
        self.with(|o| {
            let up = o.up()?.clone();
            let u = o.ensure_upper(ino)?;
            up.fs.fallocate(u, mode, offset, len)
        })
    }

    fn prepare_write(&self, ino: Ino) -> Result<()> {
        self.with(|o| {
            if o.node(ino)?.kind == FileType::Regular {
                o.ensure_upper(ino)?;
            }
            Ok(())
        })
    }

    /// A regular file's data are in the layer that shows it: the upper
    /// copy once there is one, else the lower file. A writable shared
    /// mapping copies the file up first (the spec sheet of
    /// overlayfs_copyup), so what is written through it lands in the
    /// upper layer.
    fn backing_file(&self, ino: Ino, for_write: bool) -> Result<Option<(Arc<dyn FileSystem>, Ino)>> {
        self.with(|o| {
            if o.node(ino)?.kind != FileType::Regular {
                return Ok(None);
            }
            if for_write {
                let up = o.up()?.clone();
                let u = o.ensure_upper(ino)?;
                return Ok(Some((up.fs, u)));
            }
            let top = o.top_real(ino)?;
            Ok(Some((o.layer(top.layer).fs.clone(), top.ino)))
        })
    }

    fn readdir(&self, dir: Ino, pos: u64, emit: &mut dyn FnMut(&DirEntry<'_>) -> bool) -> Result<()> {
        // Collect under the lock into a single flat name buffer, hand out without it.
        let mut name_buf = Vec::new();
        let entries = self.with(|o| o.collect_readdir(dir, pos, &mut name_buf))?;
        for (ino, kind, s, e, next) in entries {
            if !emit(&DirEntry { ino, kind, name: &name_buf[s..e], next }) {
                break;
            }
        }
        Ok(())
    }

    fn statfs(&self) -> Result<FsStats> {
        let l = &self.layers[0];
        let mut st = l.fs.statfs()?;
        st.magic = OVERLAYFS_SUPER_MAGIC;
        Ok(st)
    }

    fn getxattr(&self, ino: Ino, name: &[u8]) -> Result<Vec<u8>> {
        if name.starts_with(self.internal) {
            return Err(Errno::ENODATA);
        }
        let top = self.with(|o| o.top_real(ino))?;
        self.layers[top.layer].fs.getxattr(top.ino, name)
    }

    fn setxattr(&self, ino: Ino, name: &[u8], value: &[u8], how: SetMode) -> Result<()> {
        if name.starts_with(self.internal) {
            return Err(Errno::EOPNOTSUPP);
        }
        self.with(|o| {
            let up = o.up()?.clone();
            let u = o.ensure_upper(ino)?;
            up.fs.setxattr(u, name, value, how)
        })
    }

    fn listxattr(&self, ino: Ino) -> Result<Vec<u8>> {
        self.with(|o| {
            let real = o.real(ino)?;
            let raw = o.layer(real[0].layer).fs.listxattr(real[0].ino)?;
            let mut out = Vec::new();
            for n in raw.split(|&b| b == 0).filter(|n| !n.is_empty()) {
                if !n.starts_with(o.o.internal) {
                    out.extend_from_slice(n);
                    out.push(0);
                }
            }
            Ok(out)
        })
    }

    fn removexattr(&self, ino: Ino, name: &[u8]) -> Result<()> {
        if name.starts_with(self.internal) {
            return Err(Errno::ENODATA);
        }
        self.with(|o| {
            let up = o.up()?.clone();
            // A name no layer's object has is ENODATA without a copy-up.
            let real = o.real(ino)?;
            o.layer(real[0].layer).fs.getxattr(real[0].ino, name)?;
            let u = o.ensure_upper(ino)?;
            up.fs.removexattr(u, name)
        })
    }
}

/// Whether directory `ino` of `fs` is `ancestor` or below it (following
/// `..` to the root).
pub fn is_inside(fs: &dyn FileSystem, mut ino: Ino, ancestor: Ino) -> bool {
    for _ in 0..4096 {
        if ino == ancestor {
            return true;
        }
        match fs.lookup(ino, b"..") {
            Ok(p) if p != ino => ino = p,
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests;
