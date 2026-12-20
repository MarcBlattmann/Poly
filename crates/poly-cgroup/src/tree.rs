//! In-memory unified cgroup v2 hierarchy state machine.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use poly_vfs::Errno;

/// The ID of the root cgroup (`/`).
pub const ROOT_ID: u64 = 1;

/// Cgroup type (`cgroup.type` in cgroup v2 docs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CgroupType {
    /// Normal domain cgroup containing processes.
    #[default]
    Domain,
    /// Domain cgroup that serves as the threaded root for threaded children.
    DomainThreaded,
    /// Invalid domain (child of a threaded cgroup).
    DomainInvalid,
    /// Threaded cgroup containing individual threads.
    Threaded,
}

impl CgroupType {
    /// The text reported when reading `cgroup.type`.
    pub const fn as_str(self) -> &'static str {
        match self {
            CgroupType::Domain => "domain",
            CgroupType::DomainThreaded => "domain threaded",
            CgroupType::DomainInvalid => "domain invalid",
            CgroupType::Threaded => "threaded",
        }
    }
}

/// Errors produced by [`CgroupTree`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CgroupError {
    NotFound,
    AlreadyExists,
    Busy,
    InvalidArg,
    NotSupported,
    PermissionDenied,
    NoProcess,
}

impl CgroupError {
    /// Convert to the corresponding Linux [`Errno`].
    pub const fn to_errno(self) -> Errno {
        match self {
            CgroupError::NotFound => Errno::ENOENT,
            CgroupError::AlreadyExists => Errno::EEXIST,
            CgroupError::Busy => Errno::EBUSY,
            CgroupError::InvalidArg => Errno::EINVAL,
            CgroupError::NotSupported => Errno::EOPNOTSUPP,
            CgroupError::PermissionDenied => Errno::EPERM,
            CgroupError::NoProcess => Errno::ESRCH,
        }
    }
}

/// One node in the cgroup v2 hierarchy.
#[derive(Clone, Debug)]
pub struct CgroupNode {
    pub id: u64,
    pub parent: u64,
    pub name: Vec<u8>,
    pub perm: u16,
    pub uid: u32,
    pub gid: u32,
    pub kind: CgroupType,
    pub children: BTreeMap<Vec<u8>, u64>,
    /// Controllers enabled in `cgroup.subtree_control`.
    pub subtree_control: BTreeSet<String>,
    /// Processes directly attached to this cgroup.
    pub procs: BTreeSet<u32>,
    /// Threads directly attached to this cgroup (used in `Threaded` mode).
    pub threads: BTreeSet<u32>,
}

/// Format `/proc/<pid>/cgroup` for the unified cgroup v2 hierarchy.
pub fn format_proc_cgroup(path: &str) -> Vec<u8> {
    let p = if path.is_empty() { "/" } else { path };
    format!("0::{p}\n").into_bytes()
}

/// The unified cgroup v2 hierarchy.
#[derive(Debug)]
pub struct CgroupTree {
    nodes: BTreeMap<u64, CgroupNode>,
    /// Reverse index: PID -> cgroup node ID (absent means implicit root).
    pid_to_node: BTreeMap<u32, u64>,
    /// Reverse index: TID -> cgroup node ID (only for explicitly moved threads).
    tid_to_node: BTreeMap<u32, u64>,
    /// Available controllers on the root hierarchy (e.g. empty, or `["cpu", "pids"]`).
    available_controllers: BTreeSet<String>,
    next_id: u64,
}

impl Default for CgroupTree {
    fn default() -> Self {
        Self::new(&[])
    }
}

impl CgroupTree {
    /// Create a new unified hierarchy with the given root controllers.
    pub fn new(controllers: &[&str]) -> CgroupTree {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            ROOT_ID,
            CgroupNode {
                id: ROOT_ID,
                parent: ROOT_ID,
                name: Vec::new(),
                perm: 0o755,
                uid: 0,
                gid: 0,
                kind: CgroupType::Domain,
                children: BTreeMap::new(),
                subtree_control: BTreeSet::new(),
                procs: BTreeSet::new(),
                threads: BTreeSet::new(),
            },
        );
        let available_controllers = controllers.iter().map(|s| s.to_string()).collect();
        CgroupTree {
            nodes,
            pid_to_node: BTreeMap::new(),
            tid_to_node: BTreeMap::new(),
            available_controllers,
            next_id: ROOT_ID + 1,
        }
    }

    pub fn node(&self, id: u64) -> Option<&CgroupNode> {
        self.nodes.get(&id)
    }

    pub fn is_root(id: u64) -> bool {
        id == ROOT_ID
    }

    /// Look up a child directory ID by name.
    pub fn lookup_child(&self, dir_id: u64, name: &[u8]) -> Result<u64, CgroupError> {
        let node = self.nodes.get(&dir_id).ok_or(CgroupError::NotFound)?;
        if name == b".." {
            return Ok(node.parent);
        }
        node.children.get(name).copied().ok_or(CgroupError::NotFound)
    }

    /// Create a child cgroup directory.
    pub fn mkdir(&mut self, parent_id: u64, name: &[u8], perm: u16, uid: u32, gid: u32) -> Result<u64, CgroupError> {
        if name.is_empty() || name == b"." || name == b".." || name.contains(&b'/') {
            return Err(CgroupError::InvalidArg);
        }
        // Control filenames are reserved.
        if is_reserved_name(name) {
            return Err(CgroupError::AlreadyExists);
        }
        let parent_kind = {
            let parent = self.nodes.get(&parent_id).ok_or(CgroupError::NotFound)?;
            if parent.children.contains_key(name) {
                return Err(CgroupError::AlreadyExists);
            }
            parent.kind
        };
        let child_kind = match parent_kind {
            CgroupType::Threaded | CgroupType::DomainInvalid => CgroupType::DomainInvalid,
            CgroupType::Domain | CgroupType::DomainThreaded => CgroupType::Domain,
        };
        let id = self.next_id;
        self.next_id += 1;
        let node = CgroupNode {
            id,
            parent: parent_id,
            name: name.to_vec(),
            perm: perm & 0o777,
            uid,
            gid,
            kind: child_kind,
            children: BTreeMap::new(),
            subtree_control: BTreeSet::new(),
            procs: BTreeSet::new(),
            threads: BTreeSet::new(),
        };
        self.nodes.insert(id, node);
        if let Some(parent) = self.nodes.get_mut(&parent_id) {
            parent.children.insert(name.to_vec(), id);
        }
        Ok(id)
    }

    /// Remove an empty, unpopulated child cgroup directory.
    pub fn rmdir(&mut self, parent_id: u64, name: &[u8]) -> Result<(), CgroupError> {
        let child_id = {
            let parent = self.nodes.get(&parent_id).ok_or(CgroupError::NotFound)?;
            parent.children.get(name).copied().ok_or(CgroupError::NotFound)?
        };
        let child = self.nodes.get(&child_id).ok_or(CgroupError::NotFound)?;
        if !child.children.is_empty() || !child.procs.is_empty() || !child.threads.is_empty() {
            return Err(CgroupError::Busy);
        }
        self.nodes.remove(&child_id);
        if let Some(parent) = self.nodes.get_mut(&parent_id) {
            parent.children.remove(name);
            // If a domain threaded parent has no threaded children left, keep it
            // as DomainThreaded (Linux allows reverting via `cgroup.type` or
            // automatically when empty; keeping it simple is safe).
        }
        Ok(())
    }

    /// Update directory permission bits / owner.
    pub fn setattr(
        &mut self,
        id: u64,
        perm: Option<u16>,
        uid: Option<u32>,
        gid: Option<u32>,
    ) -> Result<(), CgroupError> {
        let node = self.nodes.get_mut(&id).ok_or(CgroupError::NotFound)?;
        if let Some(p) = perm {
            node.perm = p & 0o777;
        }
        if let Some(u) = uid {
            node.uid = u;
        }
        if let Some(g) = gid {
            node.gid = g;
        }
        Ok(())
    }

    /// Move `pid` into cgroup `target_id`.
    pub fn attach_pid(&mut self, target_id: u64, pid: u32) -> Result<(), CgroupError> {
        let target = self.nodes.get(&target_id).ok_or(CgroupError::NotFound)?;
        if matches!(target.kind, CgroupType::Threaded | CgroupType::DomainInvalid) {
            return Err(CgroupError::NotSupported);
        }
        if let Some(old_id) = self.pid_to_node.insert(pid, target_id)
            && old_id != target_id
            && let Some(old) = self.nodes.get_mut(&old_id)
        {
            old.procs.remove(&pid);
        }
        if let Some(node) = self.nodes.get_mut(&target_id) {
            node.procs.insert(pid);
        }
        // Moving the process clears any stale direct thread placement for its main TID.
        if let Some(old_tid_node) = self.tid_to_node.remove(&pid)
            && let Some(old) = self.nodes.get_mut(&old_tid_node)
        {
            old.threads.remove(&pid);
        }
        Ok(())
    }

    /// Move a single thread `tid` into a threaded cgroup `target_id`.
    pub fn attach_tid(&mut self, target_id: u64, tid: u32) -> Result<(), CgroupError> {
        let target = self.nodes.get(&target_id).ok_or(CgroupError::NotFound)?;
        if target.kind != CgroupType::Threaded {
            return Err(CgroupError::NotSupported);
        }
        if let Some(old_id) = self.tid_to_node.insert(tid, target_id)
            && old_id != target_id
            && let Some(old) = self.nodes.get_mut(&old_id)
        {
            old.threads.remove(&tid);
        }
        if let Some(node) = self.nodes.get_mut(&target_id) {
            node.threads.insert(tid);
        }
        Ok(())
    }

    /// Inherit `parent_pid`'s cgroup for a newly forked `child_pid`.
    pub fn on_fork(&mut self, parent_pid: u32, child_pid: u32) {
        let target = self.pid_to_node.get(&parent_pid).copied().unwrap_or(ROOT_ID);
        if target != ROOT_ID {
            let _ = self.attach_pid(target, child_pid);
        }
    }

    /// Remove a terminated process (and any tracked thread id) from its cgroup.
    pub fn on_exit(&mut self, pid: u32) {
        if let Some(node_id) = self.pid_to_node.remove(&pid)
            && let Some(node) = self.nodes.get_mut(&node_id)
        {
            node.procs.remove(&pid);
        }
        if let Some(node_id) = self.tid_to_node.remove(&pid)
            && let Some(node) = self.nodes.get_mut(&node_id)
        {
            node.threads.remove(&pid);
        }
    }

    /// The cgroup ID that currently owns `pid` (`ROOT_ID` if never moved).
    pub fn cgroup_of(&self, pid: u32) -> u64 {
        self.pid_to_node.get(&pid).copied().unwrap_or(ROOT_ID)
    }

    /// The absolute path of cgroup `id` inside the cgroup v2 hierarchy (e.g.
    /// `"/"` or `"/user.slice/user-1000.slice/session-1.scope"`).
    pub fn path_of_node(&self, mut id: u64) -> String {
        if id == ROOT_ID || !self.nodes.contains_key(&id) {
            return String::from("/");
        }
        let mut parts: Vec<String> = Vec::new();
        while id != ROOT_ID {
            let Some(node) = self.nodes.get(&id) else { break };
            parts.push(String::from_utf8_lossy(&node.name).into_owned());
            if node.parent == id {
                break;
            }
            id = node.parent;
        }
        parts.reverse();
        let mut out = String::new();
        for p in parts {
            out.push('/');
            out.push_str(&p);
        }
        if out.is_empty() { String::from("/") } else { out }
    }

    /// The cgroup v2 path of `pid` (suitable for `/proc/<pid>/cgroup`).
    pub fn cgroup_path(&self, pid: u32) -> String {
        self.path_of_node(self.cgroup_of(pid))
    }

    /// The sorted PIDs directly attached to `id`. For the root cgroup, merges
    /// `untracked_root_pids` (live processes never explicitly moved).
    pub fn procs_of(&self, id: u64, all_live_pids: &[u32]) -> Result<Vec<u32>, CgroupError> {
        let node = self.nodes.get(&id).ok_or(CgroupError::NotFound)?;
        let mut out: BTreeSet<u32> = node.procs.iter().copied().collect();
        if id == ROOT_ID {
            for &pid in all_live_pids {
                if !self.pid_to_node.contains_key(&pid) {
                    out.insert(pid);
                }
            }
        }
        Ok(out.into_iter().collect())
    }

    /// Whether cgroup `id` or any descendant has at least one process/thread.
    pub fn is_populated(&self, id: u64, all_live_pids: &[u32]) -> Result<bool, CgroupError> {
        let node = self.nodes.get(&id).ok_or(CgroupError::NotFound)?;
        if !node.procs.is_empty() || !node.threads.is_empty() {
            return Ok(true);
        }
        if id == ROOT_ID && all_live_pids.iter().any(|pid| !self.pid_to_node.contains_key(pid)) {
            return Ok(true);
        }
        for &child_id in node.children.values() {
            if self.is_populated(child_id, all_live_pids)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The controllers readable from `cgroup.controllers` at `id`.
    pub fn controllers_of(&self, id: u64) -> Result<Vec<String>, CgroupError> {
        let node = self.nodes.get(&id).ok_or(CgroupError::NotFound)?;
        if id == ROOT_ID {
            return Ok(self.available_controllers.iter().cloned().collect());
        }
        let parent = self.nodes.get(&node.parent).ok_or(CgroupError::NotFound)?;
        Ok(parent.subtree_control.iter().cloned().collect())
    }

    /// Format `cgroup.controllers` text.
    pub fn format_controllers(&self, id: u64) -> Result<Vec<u8>, CgroupError> {
        let ctrls = self.controllers_of(id)?;
        if ctrls.is_empty() { Ok(Vec::new()) } else { Ok(format!("{}\n", ctrls.join(" ")).into_bytes()) }
    }

    /// Format `cgroup.subtree_control` text.
    pub fn format_subtree_control(&self, id: u64) -> Result<Vec<u8>, CgroupError> {
        let node = self.nodes.get(&id).ok_or(CgroupError::NotFound)?;
        if node.subtree_control.is_empty() {
            Ok(Vec::new())
        } else {
            let ctrls: Vec<&str> = node.subtree_control.iter().map(String::as_str).collect();
            Ok(format!("{}\n", ctrls.join(" ")).into_bytes())
        }
    }

    /// Apply a `cgroup.subtree_control` write (`+cpu -pids ...`).
    pub fn write_subtree_control(&mut self, id: u64, data: &[u8]) -> Result<(), CgroupError> {
        let text = core::str::from_utf8(data).map_err(|_| CgroupError::InvalidArg)?;
        let allowed: BTreeSet<String> = self.controllers_of(id)?.into_iter().collect();
        let mut ops: Vec<(bool, String)> = Vec::new();
        for tok in text.split_whitespace() {
            let (enable, name) = if let Some(n) = tok.strip_prefix('+') {
                (true, n)
            } else if let Some(n) = tok.strip_prefix('-') {
                (false, n)
            } else {
                return Err(CgroupError::InvalidArg);
            };
            if name.is_empty() {
                return Err(CgroupError::InvalidArg);
            }
            if !allowed.contains(name) {
                return Err(CgroupError::NotFound);
            }
            ops.push((enable, name.to_string()));
        }
        let node = self.nodes.get_mut(&id).ok_or(CgroupError::NotFound)?;
        for (enable, name) in ops {
            if enable {
                node.subtree_control.insert(name);
            } else {
                node.subtree_control.remove(&name);
            }
        }
        Ok(())
    }

    /// Format `cgroup.events` text.
    pub fn format_events(&self, id: u64, all_live_pids: &[u32]) -> Result<Vec<u8>, CgroupError> {
        let pop = u8::from(self.is_populated(id, all_live_pids)?);
        Ok(format!("populated {pop}\nfrozen 0\n").into_bytes())
    }

    /// Format `cgroup.type` text (non-root cgroups only).
    pub fn format_type(&self, id: u64) -> Result<Vec<u8>, CgroupError> {
        if id == ROOT_ID {
            return Err(CgroupError::NotFound);
        }
        let node = self.nodes.get(&id).ok_or(CgroupError::NotFound)?;
        Ok(format!("{}\n", node.kind.as_str()).into_bytes())
    }

    /// Write `cgroup.type` (only `"threaded"` transitions are implemented).
    pub fn write_type(&mut self, id: u64, data: &[u8]) -> Result<(), CgroupError> {
        if id == ROOT_ID {
            return Err(CgroupError::NotFound);
        }
        let text = core::str::from_utf8(data).map_err(|_| CgroupError::InvalidArg)?.trim();
        if text != "threaded" {
            return Err(CgroupError::InvalidArg);
        }
        let (parent_id, has_children) = {
            let node = self.nodes.get(&id).ok_or(CgroupError::NotFound)?;
            if node.kind == CgroupType::Threaded {
                return Ok(());
            }
            (node.parent, !node.children.is_empty())
        };
        if has_children || parent_id == ROOT_ID {
            return Err(CgroupError::NotSupported);
        }
        if let Some(parent) = self.nodes.get_mut(&parent_id)
            && parent.kind == CgroupType::Domain
        {
            parent.kind = CgroupType::DomainThreaded;
        }
        if let Some(node) = self.nodes.get_mut(&id) {
            node.kind = CgroupType::Threaded;
        }
        Ok(())
    }

    /// List sorted child directory names of `id`.
    pub fn children_of(&self, id: u64) -> Result<Vec<(Vec<u8>, u64)>, CgroupError> {
        let node = self.nodes.get(&id).ok_or(CgroupError::NotFound)?;
        Ok(node.children.iter().map(|(k, &v)| (k.clone(), v)).collect())
    }

    /// Parse a PID/TID write buffer (`"123\n"` or `"0\n"`).
    pub fn parse_pid_write(data: &[u8]) -> Result<u32, CgroupError> {
        let text = core::str::from_utf8(data).map_err(|_| CgroupError::InvalidArg)?.trim();
        if text.is_empty() {
            return Err(CgroupError::InvalidArg);
        }
        text.parse::<u32>().map_err(|_| CgroupError::InvalidArg)
    }

    /// Format a sorted slice of PIDs/TIDs, one per line.
    pub fn format_id_list(ids: &[u32]) -> Vec<u8> {
        let mut out = String::new();
        for id in ids {
            out.push_str(&format!("{id}\n"));
        }
        out.into_bytes()
    }
}

/// Control file names reserved in every cgroup directory.
pub fn is_reserved_name(name: &[u8]) -> bool {
    matches!(
        name,
        b"cgroup.procs"
            | b"cgroup.threads"
            | b"cgroup.controllers"
            | b"cgroup.subtree_control"
            | b"cgroup.events"
            | b"cgroup.type"
    )
}
