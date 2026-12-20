//! Unified cgroup v2 (`cgroup2`) filesystem in the kernel (Phase 12).
//!
//! One global [`CgroupFs`](poly_cgroup::CgroupFs) backs `/sys/fs/cgroup` and
//! any subsequent `mount -t cgroup2` call, so all processes, `logind`/`elogind`,
//! and `/proc/<pid>/cgroup` see a single unified hierarchy.

use crate::sync::SetOnce;
use crate::{process, user};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use poly_cgroup::{CgroupFs, CgroupSource};
use poly_vfs::FileSystem;

/// Kernel callback implementation for [`CgroupFs`].
struct KernelCgroupSource;

impl CgroupSource for KernelCgroupSource {
    fn current_pid(&self) -> Option<u32> {
        user::current_process().map(|p| p.pid)
    }

    fn current_tid(&self) -> Option<u32> {
        user::current_tid().or_else(|| self.current_pid())
    }

    fn pid_exists(&self, pid: u32) -> bool {
        process::find(pid).is_some()
    }

    fn live_pids(&self) -> Vec<u32> {
        process::all().into_iter().map(|p| p.pid).collect()
    }

    fn threads_of(&self, pid: u32) -> Vec<u32> {
        let Some(p) = process::find(pid) else { return Vec::new() };
        match p.linux.as_ref() {
            Some(l) => l.with(|s| s.thread_ids().map(|t| t as u32).collect()),
            None => alloc::vec![pid],
        }
    }
}

static CGROUP: SetOnce<Arc<CgroupFs>> = SetOnce::new();

fn global() -> &'static Arc<CgroupFs> {
    if let Some(cg) = CGROUP.get() {
        return cg;
    }
    let candidate = Arc::new(CgroupFs::new(Arc::new(KernelCgroupSource), super::clock().now()));
    match CGROUP.set(candidate) {
        Ok(cg) => cg,
        Err(_) => loop {
            if let Some(cg) = CGROUP.get() {
                return cg;
            }
            core::hint::spin_loop();
        },
    }
}

/// The shared unified cgroup v2 filesystem mounted at `/sys/fs/cgroup`.
pub fn shared() -> Arc<dyn FileSystem> {
    Arc::clone(global()) as Arc<dyn FileSystem>
}

/// Copy `parent_pid`'s cgroup membership to newly forked `child_pid`.
pub fn on_fork(parent_pid: u32, child_pid: u32) {
    if let Some(cg) = CGROUP.get() {
        cg.on_fork(parent_pid, child_pid);
    }
}

/// Remove `pid` from its cgroup when the process terminates.
pub fn on_exit(pid: u32) {
    if let Some(cg) = CGROUP.get() {
        cg.on_exit(pid);
    }
}

/// The unified cgroup v2 path of process `pid` (e.g. `"/"` or
/// `"/user.slice/session-1.scope"`).
pub fn path_of(pid: u32) -> String {
    match CGROUP.get() {
        Some(cg) => cg.cgroup_path(pid),
        None => String::from("/"),
    }
}
