//! procfs in the kernel: [`KernelProc`], the kernel's
//! [`ProcSource`](poly_procfs::ProcSource) over its process table, memory
//! maps, descriptor tables, mounts, clocks and CPUID; what the kernel
//! remembers about each program it started ([`record_exec`]); and the
//! mounts made at boot: procfs on `/proc`, sysfs on `/sys` (`sysfs.rs`),
//! a tmpfs on `/dev/shm`. Decisions are in ADR 0043.
//!
//! Every method runs in the thread that reads `/proc`, with no VFS or
//! [`Files`](super::Files) lock held (path walks work on a copy of the
//! context), so it may lock any process's files and memory map.
//!
//! What is not tracked yet reads as 0: CPU time of the system as a whole
//! (all of it counts as idle; processes' own CPU time is `crate::cputime`'s),
//! load averages, context switches, page faults. A process the kernel did not start through
//! [`record_exec`] (the kernel tests' bare processes) has no command line
//! and is named `?`; its memory map is shown only to itself.

use super::vfs;
use crate::process::{self, ExitStatus, Process};
use crate::sync::Mutex;
use crate::user::memory::{Backing, Kind, Prot, Vma};
use crate::user::{self, FileRef, Memory};
use crate::{arch, kprintln, random, thread, time};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use poly_personality_linux::admin::SystemName;
use poly_personality_linux::ns;
use poly_procfs::{
    CpuInfo, CpuTimes, FdInfo, IdMapFile, KernelInfo, KernelName, MagicLink, MapEntry, MapName, MountEntry, Owner,
    ProcFs, ProcSource, ProcState, ProcessInfo, SignalSets, SystemInfo,
};
use poly_vfs::{At, Cred, FileType, FsContext, MountFlags, OpenFile, Vfs};

/// What the kernel remembers about the program a process runs.
#[derive(Clone)]
struct Record {
    /// The executable, while something keeps it open (its mappings do).
    exe_file: Weak<OpenFile>,
    /// Its path at exec, for when the file is gone.
    exe: Vec<u8>,
    /// The command name: the file name, at most 15 bytes.
    comm: Vec<u8>,
    memory: Weak<Memory>,
    start_ns: u64,
    start_stack: u64,
    arg: (u64, u64),
    env: (u64, u64),
}

static RECORDS: Mutex<BTreeMap<u32, Record>> = Mutex::new(BTreeMap::new());

/// The extent of strings laid out one after another from `start`, each
/// with its NUL.
fn extent(start: u64, strings: &[&[u8]]) -> (u64, u64) {
    let len: u64 = strings.iter().map(|s| s.len() as u64 + 1).sum();
    (start, start + len)
}

/// Note that `process` now runs the program in `file`, with memory
/// `memory` whose initial stack holds `argv` and `envp` as `stack`
/// describes. `program::prepare` and `execve` call this.
pub fn record_exec(
    process: &Arc<Process>,
    file: &Arc<OpenFile>,
    memory: &Arc<Memory>,
    stack: &poly_elf::StackLayout,
    argv: &[&[u8]],
    envp: &[&[u8]],
) {
    let pointer = |at: u64| {
        let mut b = [0u8; 8];
        memory.read(at, &mut b).ok().map(|()| u64::from_le_bytes(b))
    };
    let arg = match argv.first().and(pointer(stack.argv)) {
        Some(p) => extent(p, argv),
        None => (0, 0),
    };
    let env = match envp.first().and(pointer(stack.envp)) {
        Some(p) => extent(p, envp),
        None => (arg.1, arg.1),
    };
    let ctx = vfs().root_context().ok();
    let exe = ctx.and_then(|c| vfs().file_path(&c, file).ok()).unwrap_or_default();
    let name = exe.rsplit(|&b| b == b'/').next().unwrap_or(&exe);
    let record = Record {
        exe_file: Arc::downgrade(file),
        comm: name[..name.len().min(15)].to_vec(),
        exe,
        memory: Arc::downgrade(memory),
        start_ns: time::now_ns(),
        start_stack: stack.rsp,
        arg,
        env,
    };
    insert(process.pid, record);
}

/// Keep `record` for `pid`, forgetting the records of processes that are
/// gone (no memory left, not in the process table, not a zombie).
fn insert(pid: u32, record: Record) {
    let mut records = RECORDS.lock();
    records.retain(|&p, r| r.memory.strong_count() > 0 || find(p).is_some());
    records.insert(pid, record);
}

/// `fork`: process `child` runs what `parent` ran, in `memory` (a copy of
/// the parent's, so the strings are at the same addresses).
pub fn record_fork(parent: u32, child: u32, memory: &Arc<Memory>) {
    let Some(mut record) = RECORDS.lock().get(&parent).cloned() else { return };
    record.memory = Arc::downgrade(memory);
    record.start_ns = time::now_ns();
    insert(child, record);
}

/// Process `pid`: a live one, or a zombie waiting for its parent.
fn find(pid: u32) -> Option<Arc<Process>> {
    process::find(pid).or_else(|| crate::linux::task::zombie(pid))
}

/// The kernel's facts for procfs.
#[derive(Debug, Default)]
pub struct KernelProc {
    /// The pid namespace this procfs shows (the initial one: `None`).
    view: ns::pid::PidNsRef,
}

/// The root context paths are shown from: the reading process's root
/// directory (chroot(2): a chrooted shell reads `/proc/self/exe` as
/// `/usr/bin/readlink`, not with the chroot's own path in front, ADR 0059),
/// the system's for kernel threads. A file outside that root is named from
/// the system's root.
fn root() -> Option<FsContext> {
    match user::current_process() {
        Some(p) => Some(p.files.context()),
        None => vfs().root_context().ok(),
    }
}

fn with_record<R>(pid: u32, f: impl FnOnce(&Record) -> R) -> Option<R> {
    RECORDS.lock().get(&pid).map(f)
}

/// The command name of process `pid` (`/proc/<pid>/comm`), if it was
/// started from a program.
pub fn comm(pid: u32) -> Option<Vec<u8>> {
    let recorded = with_record(pid, |r| r.comm.clone())?;
    Some(find(pid).and_then(|p| crate::linux::cred::process_comm(&p)).unwrap_or(recorded))
}

/// The command line of process `pid` as `/proc/<pid>/cmdline` shows it
/// (arguments separated by NULs), empty if it has none or is gone.
pub fn cmdline_of(pid: u32) -> Vec<u8> {
    KernelProc::default().cmdline(pid)
}

/// The memory map of process `pid`: the caller's own, or the one recorded
/// at exec.
pub(crate) fn memory_of(pid: u32) -> Option<Arc<Memory>> {
    if user::current_process().is_some_and(|p| p.pid == pid) {
        return user::current_memory();
    }
    with_record(pid, |r| r.memory.upgrade()).flatten()
}

/// What `/proc/<pid>/fd/<n>` links to for a file without a path.
fn anonymous_target(file: &OpenFile) -> Vec<u8> {
    if let Some(name) = file.object().and_then(|o| o.anon_name()) {
        return alloc::format!("anon_inode:{name}").into_bytes();
    }
    let what = match file.kind() {
        FileType::Fifo => "pipe",
        FileType::Socket => "socket",
        _ => "anon_inode",
    };
    alloc::format!("{what}:[{}]", file.node().ino()).into_bytes()
}

/// A mapping's name in `maps`, its device and inode number.
type Named = (MapName, (u32, u32), u64);

/// `MapName` for a mapping of `vma`.
fn map_name(vma: &Vma<FileRef>, ctx: Option<&FsContext>) -> Named {
    match (&vma.backing, vma.kind) {
        (_, Kind::Heap) => (MapName::Heap, (0, 0), 0),
        (_, Kind::Stack) => (MapName::Stack, (0, 0), 0),
        // proc_pid_maps(5): "[anon:<name>]" for memory named with
        // prctl(PR_SET_VMA_ANON_NAME).
        (Backing::Anonymous, _) => match &vma.name {
            Some(name) => (MapName::Label(alloc::format!("[anon:{name}]")), (0, 0), 0),
            None => (MapName::None, (0, 0), 0),
        },
        (Backing::File { file, .. }, _) => {
            let source = file.source();
            if let Some(open) = source.file() {
                let node = open.node();
                let dev = node.mount().dev();
                let path = ctx.and_then(|c| vfs().file_path(c, open).ok()).unwrap_or_default();
                (MapName::Path(path), (dev.major, dev.minor), node.ino())
            } else if let Some(label) = source.label() {
                (MapName::Label(String::from(label)), (0, 0), 0)
            } else {
                (MapName::None, (0, 0), 0)
            }
        }
    }
}

/// The waitpid(2) status word of a process that ended.
fn wait_status(s: ExitStatus) -> i32 {
    match s {
        ExitStatus::Exited(code) => i32::from(code) << 8,
        ExitStatus::Signaled { signal, core } => signal as i32 | if core { 0x80 } else { 0 },
        ExitStatus::Faulted(_) => 0,
    }
}

fn signal_sets(p: &Process) -> (SignalSets, u64) {
    use poly_personality_linux::abi::signal::{SIG_DFL, SIG_IGN};
    use poly_personality_linux::fs::rlimit::RLIMIT_RSS;
    let Some(linux) = p.linux.as_ref() else { return (SignalSets::default(), u64::MAX) };
    linux.with(|lp| {
        let main = lp.thread_ids().next();
        let mut s = SignalSets {
            shared_pending: lp.shared.set().0,
            queue_limit: lp.queue_limit as u64,
            queued: lp.shared.len() as u64,
            ..SignalSets::default()
        };
        if let Some(tid) = main {
            let t = lp.thread(tid);
            s.pending = t.pending.set().0;
            s.blocked = t.mask.0;
            s.queued += t.pending.len() as u64;
        }
        for signal in 1..=poly_personality_linux::abi::signal::NSIG {
            let bit = 1u64 << (signal - 1);
            match lp.actions.get(signal).handler {
                SIG_IGN => s.ignored |= bit,
                SIG_DFL => {}
                _ => s.caught |= bit,
            }
        }
        (s, lp.limits.get(RLIMIT_RSS).map_or(u64::MAX, |l| l.cur))
    })
}

impl ProcSource for KernelProc {
    fn current_pid(&self) -> Option<u32> {
        let pid = user::current_process()?.pid;
        if self.view.is_none() {
            return Some(pid);
        }
        ns::pid::local(&self.view, pid as i32).map(|l| l as u32)
    }

    fn current_tid(&self) -> Option<u32> {
        let tid = user::current_tid()?;
        if self.view.is_none() {
            return Some(tid);
        }
        ns::pid::local(&self.view, tid as i32).map(|l| l as u32)
    }

    fn ns_last_pid(&self) -> u32 {
        match &self.view {
            Some(ns) => ns::pid::last(ns) as u32,
            // The initial namespace: the highest id in use stands in.
            None => process::all().iter().map(|p| p.pid).max().unwrap_or(0),
        }
    }

    fn write_ns_last_pid(&self, data: &[u8]) -> Result<usize, poly_vfs::Errno> {
        use poly_vfs::Errno;
        // pid_namespaces(7): CAP_SYS_ADMIN over the namespace.
        let writer = crate::linux::cred::current_creds().ok_or(Errno::EPERM)?;
        if !writer.capable(poly_personality_linux::cred::cap::SYS_ADMIN) {
            return Err(Errno::EPERM);
        }
        let text = core::str::from_utf8(data).map_err(|_| Errno::EINVAL)?;
        let last: i32 = text.trim_end_matches('\n').trim().parse().map_err(|_| Errno::EINVAL)?;
        let ns = self.view.as_ref().ok_or(Errno::EPERM)?;
        ns::pid::set_last(ns, last).map_err(|_| Errno::EINVAL)?;
        Ok(data.len())
    }

    fn pids(&self) -> Vec<u32> {
        if self.view.is_none() {
            return process::all().iter().map(|p| p.pid).collect();
        }
        let mut v: Vec<u32> =
            process::all().iter().filter_map(|p| ns::pid::local(&self.view, p.pid as i32)).map(|l| l as u32).collect();
        v.sort_unstable();
        v
    }

    fn process(&self, pid: u32) -> Option<ProcessInfo> {
        let pid = self.global(pid)?;
        let p = find(pid)?;
        let (pgrp, session) = crate::linux::task::group_and_session(pid);
        let current = user::current_process().is_some_and(|c| c.pid == pid);
        // `R` while one of its threads is on a CPU or waiting for one (the
        // caller's own process always), `S` only when every thread waits.
        let running = core::iter::once(current).chain(p.threads_running());
        let state = ProcState::of(p.has_ended(), p.is_stopped(), running);
        // proc(5): real, effective, saved set and file system ids, of
        // the main thread (ADR 0045: credentials are per thread).
        let cred = crate::linux::cred::process_creds(&p);
        let fds = p.files.fd_list();
        let slots = fds.last().map_or(0, |(fd, _, _)| *fd as u32 + 1).next_multiple_of(64).max(64);
        let memory = memory_of(pid);
        let (signals, rss_limit) = signal_sets(&p);
        let cpu = crate::cputime::process(&p);
        let rec = with_record(pid, |r| (r.comm.clone(), r.start_ns, r.start_stack, r.arg, r.env, r.exe.clone()));
        let (comm, start_ns, start_stack, arg, env, exe) =
            rec.unwrap_or_else(|| (b"?".to_vec(), 0, 0, (0, 0), (0, 0), Vec::new()));
        // The name prctl(PR_SET_NAME) may have changed (ADR 0045).
        let comm = crate::linux::cred::process_comm(&p).unwrap_or(comm);
        let (ns_pids, ns_pgids, ns_sids) =
            (self.chain(&p, pid), self.chain(&p, pgrp as u32), self.chain(&p, session as u32));
        Some(ProcessInfo {
            ns_pids,
            ns_pgids,
            ns_sids,
            pid: self.local(pid),
            ppid: self.local(crate::linux::task::parent_of(&p)),
            pgrp: self.local(pgrp as u32),
            session: self.local(session as u32),
            comm,
            state,
            uids: [cred.uid, cred.euid, cred.suid, cred.fsuid].map(|u| self.view_uid(u)),
            gids: [cred.gid, cred.egid, cred.sgid, cred.fsgid].map(|g| self.view_gid(g)),
            umask: p.files.current_umask(),
            threads: p.thread_count() as u32,
            fd_slots: slots,
            start_ns,
            user_ns: cpu.user_ns,
            system_ns: cpu.system_ns,
            resident_pages: memory.as_ref().map_or(0, |m| m.resident_pages()),
            resident_file_pages: memory.as_ref().map_or(0, |m| m.cached_pages()),
            rss_limit,
            start_stack,
            start_brk: memory.as_ref().and_then(|m| m.brk_start()).unwrap_or(0),
            arg,
            env,
            exe: self.exe(pid).or(Some(exe)),
            signals,
            exit_code: p.status().map_or(0, wait_status),
        })
    }

    fn owner(&self, pid: u32) -> Option<Owner> {
        let pid = self.global(pid)?;
        let p = find(pid)?;
        // proc(5): owned by the process's effective user and group ids.
        let cred = crate::linux::cred::process_creds(&p);
        Some(Owner { uid: cred.euid, gid: cred.egid, start_ns: with_record(pid, |r| r.start_ns).unwrap_or(0) })
    }

    fn threads(&self, pid: u32) -> Vec<u32> {
        let Some(pid) = self.global(pid) else { return Vec::new() };
        let Some(p) = find(pid) else { return Vec::new() };
        match p.linux.as_ref() {
            Some(l) => l.with(|s| s.thread_ids().map(|t| t as u32).collect()),
            None => alloc::vec![pid],
        }
        .into_iter()
        .map(|t| self.local(t))
        .collect()
    }

    fn thread_comm(&self, pid: u32, tid: u32) -> Option<Vec<u8>> {
        let pid = self.global(pid)?;
        let p = find(pid)?;
        let comm = p.linux.as_ref()?.with(|s| s.has_thread(tid as i32).then(|| s.thread(tid as i32).comm))?;
        let len = comm.iter().position(|&b| b == 0).unwrap_or(comm.len());
        Some(comm[..len].to_vec())
    }

    fn maps(&self, pid: u32) -> Vec<MapEntry> {
        let Some(pid) = self.global(pid) else { return Vec::new() };
        let Some(memory) = memory_of(pid) else { return Vec::new() };
        let ctx = root();
        // A file mapped as several regions (a library's segments, the parts
        // mprotect split) is named once: naming walks directories.
        let mut named: Vec<(*const OpenFile, Named)> = Vec::new();
        memory
            .regions()
            .iter()
            .map(|vma| {
                let open = match &vma.backing {
                    Backing::File { file, .. } => file.source().file().map(Arc::as_ptr),
                    Backing::Anonymous => None,
                };
                let known = open
                    .filter(|_| vma.kind == Kind::Normal)
                    .and_then(|p| named.iter().find(|(q, _)| *q == p).map(|(_, n)| n.clone()));
                let (name, dev, ino) = match known {
                    Some(n) => n,
                    None => {
                        let n = map_name(vma, ctx.as_ref());
                        if let Some(p) = open {
                            named.push((p, n.clone()));
                        }
                        n
                    }
                };
                let offset = match vma.backing {
                    Backing::File { offset, .. } => offset,
                    Backing::Anonymous => 0,
                };
                MapEntry {
                    start: vma.start,
                    end: vma.end,
                    read: vma.prot.contains(Prot::READ),
                    write: vma.prot.contains(Prot::WRITE),
                    exec: vma.prot.contains(Prot::EXEC),
                    shared: vma.is_shared(),
                    offset,
                    dev,
                    ino,
                    name,
                    locked: vma.locked,
                }
            })
            .collect()
    }

    /// Every descriptor's file is followed to its node (a socket's or an
    /// event file's too, which stat(2) then describes). A pipe's node opens
    /// as another end of the same pipe (`Vfs::pipe_node`), as on Linux:
    /// bash's `exec > >(cat)` opens `/dev/fd/63` for writing.
    fn magic_target(&self, pid: u32, link: MagicLink) -> Option<poly_vfs::MagicTarget> {
        let pid = self.global(pid)?;
        use poly_vfs::MagicTarget;
        let p = find(pid)?;
        match link {
            MagicLink::Fd(fd) => {
                let (_, file, _) = p.files.fd_list().into_iter().find(|(n, _, _)| *n as u32 == fd)?;
                Some(MagicTarget::File(file))
            }
            MagicLink::Exe => with_record(pid, |r| r.exe_file.upgrade()).flatten().map(MagicTarget::File),
            MagicLink::Cwd => Some(MagicTarget::Node(p.files.context().cwd().clone())),
            MagicLink::Root => Some(MagicTarget::Node(p.files.context().root().clone())),
        }
    }

    /// No file is named but the program: its regions get the program's
    /// path (from the record), other files a placeholder.
    fn size_maps(&self, pid: u32) -> Vec<MapEntry> {
        let Some(pid) = self.global(pid) else { return Vec::new() };
        let Some(memory) = memory_of(pid) else { return Vec::new() };
        let exe = with_record(pid, |r| (r.exe_file.upgrade(), r.exe.clone()));
        let (exe_file, exe_path) = exe.unwrap_or((None, Vec::new()));
        let exe_node = exe_file.as_ref().map(|f| (f.node().mount().dev(), f.node().ino()));
        let exe_path = self.exe(pid).unwrap_or(exe_path);
        memory
            .regions()
            .iter()
            .map(|vma| {
                let name = match (&vma.backing, vma.kind) {
                    (_, Kind::Heap) => MapName::Heap,
                    (_, Kind::Stack) => MapName::Stack,
                    (Backing::Anonymous, _) => MapName::None,
                    (Backing::File { file, .. }, _) => match file.source().file() {
                        Some(f) if Some((f.node().mount().dev(), f.node().ino())) == exe_node => {
                            MapName::Path(exe_path.clone())
                        }
                        Some(_) => MapName::Path(b"?".to_vec()),
                        None => MapName::None,
                    },
                };
                MapEntry {
                    start: vma.start,
                    end: vma.end,
                    read: vma.prot.contains(Prot::READ),
                    write: vma.prot.contains(Prot::WRITE),
                    exec: vma.prot.contains(Prot::EXEC),
                    shared: vma.is_shared(),
                    name,
                    locked: vma.locked,
                    ..MapEntry::default()
                }
            })
            .collect()
    }

    fn cmdline(&self, pid: u32) -> Vec<u8> {
        let Some(pid) = self.global(pid) else { return Vec::new() };
        self.strings(pid, |r| r.arg)
    }

    fn environ(&self, pid: u32) -> Vec<u8> {
        let Some(pid) = self.global(pid) else { return Vec::new() };
        self.strings(pid, |r| r.env)
    }

    fn exe(&self, pid: u32) -> Option<Vec<u8>> {
        let pid = self.global(pid)?;
        let (file, path) = with_record(pid, |r| (r.exe_file.upgrade(), r.exe.clone()))?;
        match (file, root()) {
            (Some(f), Some(ctx)) => vfs().file_path(&ctx, &f).ok().or(Some(path)),
            _ => Some(path),
        }
    }

    fn cwd(&self, pid: u32) -> Option<Vec<u8>> {
        let pid = self.global(pid)?;
        let p = find(pid)?;
        let cwd = p.files.context().cwd().clone();
        vfs().path_of(&root()?, &cwd).ok()
    }

    fn root(&self, pid: u32) -> Option<Vec<u8>> {
        let pid = self.global(pid)?;
        let p = find(pid)?;
        let dir = p.files.context().root().clone();
        vfs().path_of(&root()?, &dir).ok()
    }

    fn fds(&self, pid: u32) -> Vec<u32> {
        let Some(pid) = self.global(pid) else { return Vec::new() };
        find(pid).map_or_else(Vec::new, |p| p.files.fd_list().iter().map(|(fd, _, _)| *fd as u32).collect())
    }

    fn fd(&self, pid: u32, fd: u32) -> Option<FdInfo> {
        let pid = self.global(pid)?;
        let p = find(pid)?;
        let (_, file, cloexec) = p.files.fd_list().into_iter().find(|(n, _, _)| *n as u32 == fd)?;
        let target =
            root().and_then(|ctx| vfs().file_path(&ctx, &file).ok()).unwrap_or_else(|| anonymous_target(&file));
        let mut flags = file.flags().bits();
        if cloexec {
            flags |= poly_procfs::format::O_CLOEXEC;
        }
        Some(FdInfo {
            target,
            // Unknown while a transfer of this description is under way
            // (perhaps the very read of this file): then 0.
            pos: file.offset_now().unwrap_or(0),
            flags,
            mnt_id: file.node().mount().id(),
            ino: file.node().ino(),
            read: file.readable(),
            write: file.writable(),
            extra: file.object().map(|o| o.fdinfo().into_bytes()).unwrap_or_default(),
        })
    }

    fn mounts(&self, pid: u32) -> Vec<MountEntry> {
        let Some(pid) = self.global(pid) else { return Vec::new() };
        // The mounts of the process's mount namespace, as paths from its
        // root (ADR 0054).
        let Some(ctx) = find(pid).map(|p| p.files.context()).or_else(root) else { return Vec::new() };
        let namespace = vfs().namespace_of(&ctx);
        vfs()
            .namespace_mounts(namespace)
            .iter()
            .filter_map(|m| {
                let at = vfs().mount_path(&ctx, m.id).ok()?;
                let mount = vfs().mount_by_id(m.id);
                let sb_made_read_only = mount.as_ref().is_some_and(|mm| mm.sb_made_read_only());
                let sb_read_only = mount
                    .as_ref()
                    .is_some_and(|mm| mm.sb_read_only() || super::disk::mount_of(m.id).is_some_and(|d| d.read_only));
                Some(MountEntry {
                    id: m.id,
                    parent: m.parent.map_or(m.id, |(p, _)| p),
                    dev: (m.dev.major, m.dev.minor),
                    // A bind mount of a subdirectory shows where in its file system it is.
                    root: mount.as_ref().and_then(|mm| vfs().mount_root_path(mm).ok()).unwrap_or_else(|| b"/".to_vec()),
                    mount_point: at,
                    source: mount.as_ref().map_or_else(
                        || super::disk::source_of(m.id, m.fs_name).into_bytes(),
                        |mm| super::mounts::source_of(mm),
                    ),
                    fstype: String::from(m.fs_name),
                    read_only: m.flags.read_only,
                    no_suid: m.flags.no_suid,
                    no_dev: m.flags.no_dev,
                    no_exec: m.flags.no_exec,
                    attrs: mount.as_ref().map_or(0, |mm| mm.attrs()),
                    sb_options: mount.as_ref().map_or_else(Vec::new, |mm| mm.sb_options()),
                    sb_read_only,
                    sb_made_read_only,
                    peer_group: mount.as_ref().map_or(0, |mm| mm.peer_group()),
                    master_group: mount.as_ref().map_or(0, |mm| mm.master_group()),
                    unbindable: mount.as_ref().is_some_and(|mm| mm.is_unbindable()),
                })
            })
            .collect()
    }

    fn system(&self) -> SystemInfo {
        let now = time::now_ns();
        let (total, free) =
            crate::frames::FRAMES.lock().as_ref().map_or((0, 0), |f| (f.total_frames() * PAGE, f.free_frames() * PAGE));
        let c = super::cache::cache().stats();
        let cached = c.pages as u64 * PAGE;
        let dirty = c.dirty as u64 * PAGE;
        let threads = thread::list();
        let runnable = threads
            .iter()
            .filter(|t| matches!(t.state, poly_sched::State::Running | poly_sched::State::Runnable))
            .count() as u32;
        let procs = process::all();
        SystemInfo {
            uptime_ns: now,
            idle_ns: now,
            boot_time: (time::realtime_ns().saturating_sub(now)) / time::NANOS_PER_SEC,
            mem_total: total,
            mem_free: free,
            mem_available: free + cached.saturating_sub(dirty),
            buffers: 0,
            cached,
            dirty,
            shmem: 0,
            kernel_stack: 0,
            page_tables: 0,
            loads: [0; 3],
            runnable,
            threads: threads.len() as u32,
            last_pid: procs.iter().map(|p| p.pid).max().unwrap_or(0),
            procs_running: runnable,
            procs_blocked: 0,
            cpu: CpuTimes { idle: now, ..CpuTimes::default() },
            interrupts: time::ticks(),
            context_switches: 0,
            forks: procs.iter().map(|p| u64::from(p.pid)).max().unwrap_or(0),
        }
    }

    fn boot_time(&self) -> u64 {
        time::realtime_ns().saturating_sub(time::now_ns()) / time::NANOS_PER_SEC
    }

    fn cpus(&self) -> Vec<CpuInfo> {
        let khz = arch::time::info().and_then(|i| i.tsc_hz).map_or(0, |hz| hz / 1000);
        crate::arch::percpu::all()
            .filter(|c| crate::smp::online_cpus().contains(c.index()))
            .map(|c| arch::cpuinfo::cpu_info(c.index() as u32, c.apic_id(), khz))
            .collect()
    }

    fn filesystems(&self) -> Vec<(String, bool)> {
        // The list sysfs(2) numbers.
        poly_personality_linux::sys::fsinfo::FILE_SYSTEM_TYPES
            .iter()
            .map(|&(n, nodev)| (String::from(n), nodev))
            .collect()
    }

    fn kernel(&self) -> KernelInfo {
        use poly_personality_linux::sys::system::{UNAME_RELEASE, UNAME_SYSNAME, UNAME_VERSION};
        // The names of the reader's UTS namespace (ADR 0054).
        let uts = user::current_process().and_then(|p| p.linux.as_ref().and_then(|l| l.with(|s| s.ns.uts.clone())));
        let (hostname, domainname) = match uts {
            Some(u) => {
                let n = u.names();
                (n.hostname, n.domainname)
            }
            None => (crate::linux::admin::hostname(), crate::linux::admin::domainname()),
        };
        KernelInfo {
            ostype: String::from(UNAME_SYSNAME),
            osrelease: String::from(UNAME_RELEASE),
            version: String::from(UNAME_VERSION),
            hostname,
            domainname,
        }
    }

    fn random_uuid(&self) -> [u8; 16] {
        let mut b = [0u8; 16];
        random::fill(&mut b);
        b
    }

    fn boot_id(&self) -> [u8; 16] {
        random::boot_id()
    }

    fn entropy_avail(&self) -> u32 {
        random::entropy_avail()
    }

    fn namespace(&self, pid: u32, kind: usize) -> Option<u32> {
        let pid = self.global(pid)?;
        let kind = ns::Kind::from_index(kind as u32)?;
        let p = find(pid)?;
        let (namespaces, user_ns) = namespaces_of(&p)?;
        namespaces.entry_inum(kind, &user_ns)
    }

    fn namespace_exists(&self, inum: u32, kind: usize) -> bool {
        ns::Kind::from_index(kind as u32).is_some_and(|k| ns::lookup(inum, k).is_some())
    }

    fn ipc_file(&self, file: poly_procfs::IpcFile) -> Vec<u8> {
        poly_personality_linux::ipc::files::read(&current_ipc(), ipc_file(file))
    }

    fn write_ipc_file(&self, file: poly_procfs::IpcFile, data: &[u8]) -> Result<usize, poly_vfs::Errno> {
        poly_personality_linux::ipc::files::write(&current_ipc(), ipc_file(file), data)
            .map_err(|e| poly_vfs::Errno::from_code(i32::from(e.get())).unwrap_or(poly_vfs::Errno::EIO))
    }

    fn net_file(&self, pid: u32, file: poly_procfs::NetFile) -> Option<Vec<u8>> {
        use poly_personality_linux::net::dev;
        // The devices of the process's network namespace (ADR 0178); a
        // process without Linux state is in the initial one.
        let p = find(self.global(pid)?)?;
        let net = namespaces_of(&p).and_then(|(n, _)| n.net);
        let ifs = crate::linux::net::interfaces_of(&net);
        Some(match file {
            poly_procfs::NetFile::Dev => dev::proc_net_dev(&ifs),
            poly_procfs::NetFile::Route => dev::proc_net_route(&ifs),
        })
    }

    fn may_follow_namespaces(&self, pid: u32) -> bool {
        let Some(target) = self.global(pid).and_then(find) else { return true };
        let Some(reader) = crate::linux::cred::current_creds() else { return true };
        let target = crate::linux::cred::process_creds(&target);
        // `CAP_SYS_PTRACE` (`linux/capability.h`).
        const CAP_SYS_PTRACE: u32 = 19;
        reader.fsuid == target.euid || reader.capable(CAP_SYS_PTRACE)
    }

    fn pin_namespace(&self, inum: u32, kind: usize, pin: bool) {
        if let Some(k) = ns::Kind::from_index(kind as u32) {
            ns::pin(inum, k, pin);
        }
    }

    fn write_kernel_name(&self, which: KernelName, _offset: u64, data: &[u8]) -> Result<usize, poly_vfs::Errno> {
        use poly_personality_linux::sys::admin::{may_set_names, sysctl_name};
        // The writer's UTS namespace, with sethostname(2)'s privilege
        // (sethostname's spec sheet: "with the same permission").
        let creds = crate::linux::cred::current_creds().ok_or(poly_vfs::Errno::EPERM)?;
        let uts = user::current_process().and_then(|p| p.linux.as_ref().and_then(|l| l.with(|s| s.ns.uts.clone())));
        if !may_set_names(&creds, &uts) {
            return Err(poly_vfs::Errno::EPERM);
        }
        let name = sysctl_name(data);
        match (uts, which) {
            (Some(u), KernelName::Host) => u.set_hostname(name),
            (Some(u), KernelName::Domain) => u.set_domainname(name),
            (None, KernelName::Host) => crate::linux::admin::set_name(SystemName::Host, name),
            (None, KernelName::Domain) => crate::linux::admin::set_name(SystemName::Domain, name),
        }
        Ok(data.len())
    }

    fn id_map(&self, pid: u32, file: IdMapFile) -> Vec<u8> {
        let Some(pid) = self.global(pid) else { return Vec::new() };
        let Some((_, target)) = find(pid).and_then(|p| namespaces_of(&p)) else { return Vec::new() };
        let reader = crate::linux::cred::current_creds().and_then(|c| c.user_ns);
        match file {
            IdMapFile::Uid => ns::user::format_map(&target, ns::user::IdKind::Uid, &reader),
            IdMapFile::Gid => ns::user::format_map(&target, ns::user::IdKind::Gid, &reader),
            IdMapFile::Setgroups => ns::user::format_setgroups(&target),
        }
    }

    fn oom_score_adj(&self, pid: u32) -> i32 {
        let Some(pid) = self.global(pid) else { return 0 };
        let Some(p) = find(pid) else { return 0 };
        p.linux.as_ref().map_or(0, |l| l.with(|s| i32::from(s.oom_score_adj)))
    }

    /// Raising the value is open to whoever may write the file (its owner,
    /// or a caller that overrides file permissions); lowering it needs
    /// `CAP_SYS_RESOURCE` (proc_pid_oom_score_adj(5), with oom_adj's
    /// "processes need CAP_SYS_RESOURCE to lower the value"): `EACCES`.
    fn set_oom_score_adj(&self, pid: u32, value: i32) -> Result<(), poly_vfs::Errno> {
        let Some(pid) = self.global(pid) else { return Err(poly_vfs::Errno::ESRCH) };
        let p = find(pid).ok_or(poly_vfs::Errno::ESRCH)?;
        let linux = p.linux.as_ref().ok_or(poly_vfs::Errno::ESRCH)?;
        let may_lower = crate::linux::cred::current_creds()
            .is_some_and(|c| c.capable(poly_personality_linux::cred::cap::SYS_RESOURCE));
        let value = value as i16;
        linux.with(|s| {
            if value < s.oom_score_adj && !may_lower {
                return Err(poly_vfs::Errno::EACCES);
            }
            s.oom_score_adj = value;
            Ok(())
        })
    }

    fn write_id_map(&self, pid: u32, file: IdMapFile, offset: u64, data: &[u8]) -> Result<usize, poly_vfs::Errno> {
        let Some(pid) = self.global(pid) else { return Err(poly_vfs::Errno::ESRCH) };
        let (_, target) = find(pid).and_then(|p| namespaces_of(&p)).ok_or(poly_vfs::Errno::ESRCH)?;
        let writer = crate::linux::cred::current_creds().ok_or(poly_vfs::Errno::EPERM)?;
        let written = match file {
            IdMapFile::Uid => ns::user::write_map(&target, ns::user::IdKind::Uid, data, offset, &writer),
            IdMapFile::Gid => ns::user::write_map(&target, ns::user::IdKind::Gid, data, offset, &writer),
            IdMapFile::Setgroups => ns::user::write_setgroups(&target, data, offset, &writer),
        };
        written.map_err(|e| poly_vfs::Errno::from_code(i32::from(e.get())).unwrap_or(poly_vfs::Errno::EIO))
    }

    fn cgroup(&self, pid: u32) -> String {
        match self.global(pid) {
            Some(g) => super::cgroup::path_of(g),
            None => String::from("/"),
        }
    }
}

/// The IPC namespace of the running process (`None`: the initial one):
/// whose listings and settings `/proc/sysvipc` and the IPC files of
/// `/proc/sys` show and change (ADR 0178).
fn current_ipc() -> Option<Arc<ns::IpcNs>> {
    user::current_process().and_then(|p| p.linux.as_ref().and_then(|l| l.with(|s| s.ns.ipc.clone())))
}

/// procfs's name for a file of the IPC namespace as the personality's.
fn ipc_file(file: poly_procfs::IpcFile) -> poly_personality_linux::ipc::files::IpcFile {
    use poly_personality_linux::ipc::files::IpcFile as L;
    use poly_procfs::IpcFile as P;
    match file {
        P::SysvMsg => L::SysvMsg,
        P::SysvShm => L::SysvShm,
        P::SysvSem => L::SysvSem,
        P::Msgmni => L::Msgmni,
        P::Msgmax => L::Msgmax,
        P::Msgmnb => L::Msgmnb,
        P::Shmmax => L::Shmmax,
        P::Shmall => L::Shmall,
        P::Shmmni => L::Shmmni,
        P::Sem => L::Sem,
        P::MqQueuesMax => L::MqQueuesMax,
        P::MqMsgMax => L::MqMsgMax,
        P::MqMsgsizeMax => L::MqMsgsizeMax,
        P::MqMsgDefault => L::MqMsgDefault,
        P::MqMsgsizeDefault => L::MqMsgsizeDefault,
    }
}

/// Process `p`'s namespaces and its main thread's user namespace (ADR
/// 0054), if it is a Linux process.
fn namespaces_of(p: &Process) -> Option<(ns::Namespaces, ns::user::UserNsRef)> {
    let pid = p.pid as i32;
    p.linux.as_ref()?.with(|s| Some((s.ns.clone(), s.process_creds(pid)?.user_ns.clone())))
}

/// Bytes per page.
const PAGE: u64 = 4096;

/// The most a `cmdline` or `environ` read returns.
const STRINGS_MAX: u64 = 128 * 1024;

impl KernelProc {
    /// A kernel user id as the reading process's user namespace names it
    /// (65534 where it maps none).
    fn view_uid(&self, kid: u32) -> u32 {
        self.reader_ns().map_or(kid, |ns| ns::user::up_or_overflow(&ns, ns::user::IdKind::Uid, kid))
    }

    fn view_gid(&self, kid: u32) -> u32 {
        self.reader_ns().map_or(kid, |ns| ns::user::up_or_overflow(&ns, ns::user::IdKind::Gid, kid))
    }

    fn reader_ns(&self) -> Option<ns::user::UserNsRef> {
        let p = user::current_process()?;
        namespaces_of(&p).map(|(_, u)| u)
    }

    /// A procfs showing pid namespace `view`.
    pub fn with_view(view: ns::pid::PidNsRef) -> KernelProc {
        KernelProc { view }
    }

    /// The global pid of this view's number `pid` (`None`: it has none).
    fn global(&self, pid: u32) -> Option<u32> {
        if self.view.is_none() {
            return Some(pid);
        }
        ns::pid::global(&self.view, pid as i32).map(|g| g as u32)
    }

    /// Global pid `pid` as this view numbers it (0: not at all).
    fn local(&self, pid: u32) -> u32 {
        if self.view.is_none() {
            return pid;
        }
        ns::pid::local_or_zero(&self.view, pid as i32) as u32
    }

    /// `id` (a pid, group or session of process `p`) in every pid namespace
    /// from this view down to the process's own, outermost first.
    fn chain(&self, p: &Process, id: u32) -> Vec<u32> {
        let Some((names, _)) = namespaces_of(p) else { return Vec::new() };
        let mut out = Vec::new();
        let mut cur = names.pid.clone();
        while let Some(n) = cur {
            // 0 where the namespace cannot see the group or session.
            out.push(ns::pid::local(&Some(n.clone()), id as i32).map_or(0, |l| l as u32));
            if ns::pid::same(&Some(n.clone()), &self.view) {
                out.reverse();
                return out;
            }
            cur = n.parent().clone();
        }
        // The view is the initial namespace: its own number comes first.
        out.push(id);
        out.reverse();
        out
    }

    /// The bytes of `range` (from the record) in the process's memory.
    fn strings(&self, pid: u32, range: impl FnOnce(&Record) -> (u64, u64)) -> Vec<u8> {
        let Some((start, end)) = with_record(pid, range) else { return Vec::new() };
        let Some(memory) = memory_of(pid) else { return Vec::new() };
        if find(pid).is_none_or(|p| p.has_ended()) {
            return Vec::new();
        }
        let len = end.saturating_sub(start).min(STRINGS_MAX) as usize;
        let mut buf = alloc::vec![0u8; len];
        match memory.read(start, &mut buf) {
            Ok(()) => buf,
            Err(_) => Vec::new(),
        }
    }
}

/// A procfs over the kernel's processes: what `/proc` has, and what a
/// mount(2) of `proc` gets (ADR 0051).
pub fn new_procfs() -> Arc<dyn poly_vfs::FileSystem> {
    // The pid namespace of the process that mounts it (the one it is in,
    // not the one its children go to).
    let view = user::current_process().and_then(|p| namespaces_of(&p)).and_then(|(names, _)| names.pid);
    Arc::new(ProcFs::new(Arc::new(KernelProc::with_view(view))))
}

/// A file system mounted at boot: path, file system, mode of its root,
/// `MS_NOEXEC`.
type BootMount = (&'static [u8], Arc<dyn poly_vfs::FileSystem>, u16, bool);

/// The memory file systems a Linux system has at boot (ADR 0122): procfs
/// on `/proc`, sysfs on `/sys`, tmpfs on `/dev/shm`, the POSIX message
/// queue file system on `/dev/mqueue` (mq_overview(7): the queues of the
/// initial IPC namespace), tmpfs on `/run` and `/run/lock`. Each directory is made if
/// missing, in this order (`/run/lock` on the new `/run`). Called once at
/// boot by `fs::init`.
pub fn mount_all(vfs: &Vfs, ctx: &FsContext) {
    let root = Cred::root();
    let mut made = ctx.clone();
    made.set_umask(0);
    let clock = super::clock;
    let tmpfs = || -> Arc<dyn poly_vfs::FileSystem> { super::memfs::cached(super::memfs::new_tmpfs(clock())) };
    let mounts: [BootMount; 7] = [
        (b"/proc", new_procfs(), 0o555, true),
        (b"/sys", super::sysfs::build(), 0o555, true),
        (b"/sys/fs/cgroup", super::cgroup::shared(), 0o755, true),
        (b"/dev/shm", tmpfs(), 0o1777, false),
        (b"/dev/mqueue", super::mqueuefs::new(None), 0o1777, true),
        (b"/run", tmpfs(), 0o755, false),
        (b"/run/lock", tmpfs(), 0o1777, true),
    ];
    let total = mounts.len();
    let mut ok = 0;
    for (path, fs, perm, no_exec) in mounts {
        let _ = vfs.mkdir(&made, &root, At::Cwd, path, perm);
        let flags = MountFlags { no_suid: true, no_dev: true, no_exec, read_only: false };
        match vfs.mount(ctx, &root, At::Cwd, path, fs, flags) {
            Ok(_) => {
                ok += 1;
                // A new tmpfs's root is 0755; set what the directory is for.
                let _ = vfs.chmod(ctx, &root, At::Cwd, path, perm, true);
            }
            Err(e) => kprintln!("fs: mounting on {}: {}", String::from_utf8_lossy(path), e.name()),
        }
    }
    kprintln!(
        "fs: proc, sysfs, cgroup2 on /sys/fs/cgroup, tmpfs on /dev/shm, /run, /run/lock, mqueue on /dev/mqueue; {ok} of {total} mounted"
    );
}
