//! Minimal unified cgroup v2 (`cgroup2`) filesystem for Poly (Phase 12).
//!
//! Provides the exact unified-hierarchy interface that `elogind`,
//! `systemd-logind`, `seatd`, `KWin`, and `Mutter` expect when mounted at
//! `/sys/fs/cgroup`, without implementing resource controllers (CPU/memory/IO
//! accounting) yet:
//!
//! - Hierarchy creation/removal with `mkdir` and `rmdir` (`EBUSY` if a cgroup
//!   still has child cgroups or live processes).
//! - Process tracking via `cgroup.procs` (read: sorted PIDs, one per line;
//!   write: decimal PID, or `0` for the caller's own PID, migrates the process
//!   from its previous cgroup).
//! - Thread listing/migration via `cgroup.threads` (read: sorted TIDs of all
//!   member processes in domain mode, or directly assigned TIDs in threaded
//!   mode; write moves a TID when the cgroup is `threaded`, else `EOPNOTSUPP`).
//! - `cgroup.controllers` (read-only list of available controllers; empty by
//!   default when no resource controllers are configured).
//! - `cgroup.subtree_control` (read/write `+ctrl`/`-ctrl` toggles checked
//!   against available controllers).
//! - `cgroup.events` (`populated 0|1\nfrozen 0\n`, where `populated` reflects
//!   both direct members and descendant cgroups).
//! - `cgroup.type` (non-root cgroups: `domain`, `domain threaded`,
//!   `domain invalid`, `threaded`).
//! - `/proc/<pid>/cgroup` formatting helper: [`format_proc_cgroup`] emits
//!   `0::<path>\n`.
//!
//! Sources (public documentation only, `CLEAN_ROOM.md`): the Linux kernel
//! cgroup v2 administration guide (`admin-guide/cgroup-v2.rst`), `cgroups(7)`,
//! and `linux/magic.h` (`CGROUP2_SUPER_MAGIC`).
//!
//! `#![no_std]` with `alloc`; host-testable and used directly by the kernel.

#![no_std]

extern crate alloc;

mod fs;
mod tree;

pub use fs::{CgroupFs, CgroupSource};
pub use tree::{CgroupError, CgroupTree, CgroupType, format_proc_cgroup};
