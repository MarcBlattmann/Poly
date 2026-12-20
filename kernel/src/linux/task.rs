//! Processes and threads of the Linux personality in the kernel (ADR
//! 0041): `clone` / `fork` / `vfork`, `execve`, the process tree with its
//! zombies, waiting for children, and what happens when a process ends.
//!
//! - **clone** ([`clone_task`]): a thread is another user thread in the
//!   caller's process and memory; a process gets a copy of the memory
//!   (`Memory::fork`, copy on write) or the same one (`CLONE_VM`), a copy
//!   of the open files and of the signal state (`LinuxProcess::fork`), and
//!   a node in the [`TREE`]. Either way the child starts with the caller's
//!   registers (rax 0, the new stack and TLS if given) and FPU state
//!   (`user::spawn_child`). The tid stores and `clear_child_tid` are done
//!   before it runs. A `CLONE_VFORK` caller then waits ([`vfork_release`]).
//! - **execve** ([`execve`]): open the file through the process's own
//!   directories, follow `#!` lines, load the ELF (`user::exec::load`);
//!   then end the other threads, take over the pid, swap the memory, close
//!   close-on-exec descriptors and reset what execve(2) resets.
//! - **The tree** is the personality's `ProcessTree` behind a spinlock
//!   ([`with_tree`]); a generation counter and a wait queue let `wait4`
//!   sleep until a child changes ([`wait_tree`]). Processes the tree keeps
//!   as zombies keep their record in [`ZOMBIES`] (so `kill` still finds
//!   them, as kill(2) says) until their parent reaps them.
//! - **The end of a process** ([`process_exit`], from `user::end_thread`
//!   once the last thread left): the personality updates the tree and
//!   signals the parent.
//!
//! - **Namespaces** (ADR 0054): clone(2)'s `CLONE_NEW*` flags make the
//!   child's namespaces with the personality's `ns::make` (a new mount
//!   namespace is a copy of the mount table for the child's files); every
//!   thread and process gets a number in each pid namespace it is in
//!   (`ns::pid::attach`), given back when a thread ends or a process is
//!   reaped, and a process is adopted by the init of its namespace.
//!
//! `CLONE_FILES` between *processes* (without `CLONE_THREAD`) shares the
//! descriptor table (`Files::share_table`, ADR 0111), and `CLONE_FS` its
//! root, working directory and umask (`Files::clone_for`, ADR 0121). Not
//! done yet: `CLONE_SIGHAND` between processes copies the signal
//! handlers instead of sharing them, since a process owns its signal
//! state (kcmp(2) still reports them shared, see `procaccess.rs`);
//! threads share everything.
//! `CLONE_PTRACE`, `CLONE_IO`, `CLONE_SYSVSEM` have no effect. Resource
//! usage (`wait4`'s `rusage`) is all zero.

use super::services::vfs_errno;
use super::{LinuxState, Thread};
use crate::fs::cache::FileSource;
use crate::process::{self, ExitStatus, Process};
use crate::sync::SpinLock;
use crate::thread;
use crate::user::exec::{self, ExecError, ExecParams};
use crate::user::memory::PageSource;
use crate::user::{self, UserRegs};
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use poly_abi::Personality;
use poly_personality_linux::abi::signal::SIGSEGV;
use poly_personality_linux::errno::Errno;
use poly_personality_linux::kernel::{CpuTimes, LinuxKernel, Wakeup};
use poly_personality_linux::ns::pid as pid_ns;
use poly_personality_linux::ns::user::UserNsRef;
use poly_personality_linux::ns::{self, UtsNames};
use poly_personality_linux::sys::ns::initial_names;
use poly_personality_linux::task::clone::{CLONE_NEWUTS, CLONE_SIGHAND, CloneRequest};
use poly_personality_linux::task::exec::{ELOOP, ExecRequest, MAX_SCRIPT_DEPTH, parse_shebang, script_argv};
use poly_personality_linux::task::tree::{ProcessTree, Termination};

/// The process tree of every Linux process.
static TREE: SpinLock<ProcessTree> = SpinLock::new(ProcessTree::new());
/// The tree's generation as of the last change, readable without the lock.
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// The records of processes that ended and wait for their parent, by pid.
static ZOMBIES: SpinLock<BTreeMap<u32, Arc<Process>>> = SpinLock::new(BTreeMap::new());
/// vfork children whose parent waits, by the child's thread id.
static VFORKS: SpinLock<BTreeMap<u32, Arc<AtomicBool>>> = SpinLock::new(BTreeMap::new());

/// Bytes read from the start of a file to decide what it is.
const HEADER_BYTES: usize = 4096;

/// Run `f` on the process tree, locked; then wake waiters if it changed and
/// let go of the records of the processes it reaped.
///
/// The generation is published while the tree is still locked, so
/// [`GENERATION`] only ever moves forward, in the order of the changes.
/// Published after the unlock, a caller that changed nothing could be
/// preempted between the two while another thread changed the tree and
/// published the new generation; the late caller then wrote its older one
/// back, and a `wait4` that had polled the tree at that older generation
/// slept until the next change, which might never come (a hang in the
/// fork test, ADR 0041).
pub fn with_tree<R>(f: impl FnOnce(&mut ProcessTree) -> R) -> R {
    let (r, reaped, moved) = {
        let mut t = TREE.lock();
        let r = f(&mut t);
        (r, t.take_reaped(), publish(&GENERATION, t.generation()))
    };
    // Woken after the unlock: a waiter that checks GENERATION meanwhile
    // sees the new value already and does not sleep.
    if moved {
        process::wake_waiters();
        super::pidfd::changed();
    }
    if !reaped.is_empty() {
        let gone: Vec<Arc<Process>> = {
            let mut zombies = ZOMBIES.lock();
            reaped.iter().filter_map(|&pid| zombies.remove(&(pid as u32))).collect()
        };
        // A child the running process waited for: what it used (and its
        // own waited-for children) counts as the waiter's children's time
        // (getrusage(2) `RUSAGE_CHILDREN`) and is wait4(2)'s `rusage`. A
        // process reaped as it ends (its parent ignores SIGCHLD) was not
        // waited for.
        if let Some(waiter) = user::current_process() {
            for p in gone.iter().filter(|p| p.pid != waiter.pid) {
                let (own, children) = (crate::cputime::process(p), p.cpu.children());
                let t =
                    CpuTimes { user_ns: own.user_ns + children.user_ns, system_ns: own.system_ns + children.system_ns };
                waiter.cpu.add_child(t);
                let mut reaped = REAPED_TIMES.lock();
                while reaped.len() >= MAX_REAPED_TIMES {
                    reaped.pop_first();
                }
                reaped.insert(p.pid, t);
            }
        }
        // A reaped process's numbers in its pid namespaces are free again
        // (ADR 0054).
        for p in &gone {
            if let Some(ns) = p.linux.as_ref().map(|l| l.with(|s| s.ns.pid.clone())) {
                poly_personality_linux::ns::pid::detach(&ns, p.pid as i32);
            }
        }
        // The last reference to a process record may go here: its file
        // system context may take sleeping locks, so not under the lock.
        drop(gone);
        release_mount_namespaces();
    }
    r
}

/// What children that were just waited for used, by pid, until the
/// waiter's wait4(2) reads it ([`reaped_times`]); at most
/// [`MAX_REAPED_TIMES`], the oldest pids go first.
static REAPED_TIMES: SpinLock<BTreeMap<u32, CpuTimes>> = SpinLock::new(BTreeMap::new());
const MAX_REAPED_TIMES: usize = 64;

/// `LinuxKernel::cpu_times(CpuTimesOf::Reaped(pid))`: what the child
/// `pid` the caller just waited for used, once.
pub fn reaped_times(pid: u32) -> Option<CpuTimes> {
    REAPED_TIMES.lock().remove(&pid)
}

/// Mount namespaces whose last process left them, to be dropped where no
/// lock is held ([`release_mount_namespaces`]).
static RELEASED_MOUNTS: SpinLock<Vec<u32>> = SpinLock::new(Vec::new());

/// The personality let go of mount namespace `base` (its `MntNs` went,
/// perhaps with the personality's state locked): noted for later.
fn mounts_released(base: u32) {
    RELEASED_MOUNTS.lock().push(base);
}

/// Drop the mount tables of the mount namespaces nobody is in any more.
pub fn release_mount_namespaces() {
    let bases = core::mem::take(&mut *RELEASED_MOUNTS.lock());
    for base in bases {
        let _ = crate::fs::vfs().drop_namespace(base);
    }
}

/// Install the kernel's side of the personality's namespaces (ADR 0054).
pub fn init_namespaces() {
    poly_personality_linux::ns::on_mounts_released(mounts_released);
    super::landlock::init();
}

/// Make `generation` (the tree's, read with it locked) the published one
/// in `published`, unless that is newer already: a generation never goes
/// back. Returns whether it moved, i.e. whether waiters need waking.
fn publish(published: &AtomicU64, generation: u64) -> bool {
    published.fetch_max(generation, Ordering::SeqCst) < generation
}

/// The tree's published generation: it moves with every change.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::SeqCst)
}

/// Whether process `pid` has ended: a zombie, or not in the tree (reaped,
/// or never a process of it). A pidfd is readable then (`pidfd.rs`).
pub fn exited_or_gone(pid: i32) -> bool {
    let t = TREE.lock();
    !t.contains(pid) || t.is_zombie(pid)
}

/// A process the kernel started: the root of a tree of its own (its
/// parent is the kernel).
pub fn register_root(pid: u32) {
    with_tree(|t| t.insert_root(pid as i32, 0));
}

/// The record of zombie `pid`, if it is one.
pub fn zombie(pid: u32) -> Option<Arc<Process>> {
    ZOMBIES.lock().get(&pid).cloned()
}

/// The current parent of `process` (its creator's pid until that ended,
/// then init's or 0).
pub fn parent_of(process: &Process) -> u32 {
    TREE.lock().parent(process.pid as i32).map_or_else(
        || match process.adopted.load(core::sync::atomic::Ordering::Relaxed) {
            0 => process.ppid,
            adopted => adopted,
        },
        |p| p as u32,
    )
}

/// The process group and session of `pid` (its own pid if the tree does
/// not know it).
pub fn group_and_session(pid: u32) -> (i32, i32) {
    let t = TREE.lock();
    let pid = pid as i32;
    (t.pgid(pid).unwrap_or(pid), t.sid(pid).unwrap_or(pid))
}

/// `LinuxKernel::wait_tree`: block until the tree's generation moves, or
/// the thread has a signal to act on (or must end).
pub fn wait_tree(k: &Thread<'_>, generation: u64) -> Wakeup {
    let flags = &k.flags;
    let process = k.process;
    let interrupted =
        || flags.notified.load(Ordering::SeqCst) || flags.killed.load(Ordering::SeqCst) || process.is_exiting();
    // The process events queue: signal notifications, group exits and
    // `execve` ending threads wake it too.
    process::wait_event(|| GENERATION.load(Ordering::SeqCst) != generation || interrupted());
    if GENERATION.load(Ordering::SeqCst) != generation { Wakeup::Woken } else { Wakeup::Signal }
}

/// The personality state of a child process of `parent`'s thread
/// `parent_tid`: `LinuxProcess::fork`, and with `clear_handlers`
/// (`CLONE_CLEAR_SIGHAND`) every caught signal back at `SIG_DFL`.
fn child_state(parent: &LinuxState, parent_tid: u32, child: u32, clear_handlers: bool) -> LinuxState {
    // Fork state is a few KiB; build it behind a box instead of keeping both
    // the parent copy and child result on the 16 KiB kernel stack.
    let mut state = parent.with(|p| alloc::boxed::Box::new(p.fork(parent_tid as i32, child as i32)));
    state.started_ns = crate::time::now_ns();
    if clear_handlers {
        state.reset_handlers();
    }
    // Filters are inherited (seccomp(2)): so is the dispatcher's check.
    let seccomp = AtomicBool::new(parent.seccomp.load(Ordering::SeqCst));
    LinuxState { process: SpinLock::new(state), seccomp }
}

/// Register a vfork child (thread `tid`): its parent waits on the flag.
fn vfork_register(tid: u32) -> Arc<AtomicBool> {
    let done = Arc::new(AtomicBool::new(false));
    VFORKS.lock().insert(tid, Arc::clone(&done));
    done
}

/// Thread `tid` exec'd or ended: a parent waiting for it in vfork goes on.
pub fn vfork_release(tid: u32) {
    let done = VFORKS.lock().remove(&tid);
    if let Some(done) = done {
        done.store(true, Ordering::SeqCst);
        process::wake_waiters();
    }
}

/// `LinuxKernel::clone_task` (see the module docs).
pub fn clone_task(k: &mut Thread<'_>, req: &CloneRequest) -> Result<i32, Errno> {
    let process = user::current_process().ok_or(Errno::EAGAIN)?;
    let memory = user::current_memory().ok_or(Errno::ENOMEM)?;
    let hook = user::current_hook().ok_or(Errno::EAGAIN)?;
    let mut regs = user::registers();
    regs.rax = 0;
    if let Some(stack) = req.stack {
        regs.rsp = stack;
    }
    let (fpu, _) = user::fpu_image().unwrap_or_default();
    let fs_base = req.tls.unwrap_or_else(user::fs_base);
    let gs_base = user::gs_base();
    let clear_child_tid = req.clear_child_tid.unwrap_or_default();
    // Ids are stored as each side sees them (ADR 0054).
    let own_ns = k.linux.with(|p| p.ns.pid.clone());
    // Each kind of child in a frame of its own: the process's needs a
    // few KiB of large values (its memory map, its personality state),
    // which a thread's clone, deep in a thread stack, need not pay for.
    let tid = if req.thread() {
        out_of_line(move || -> Result<u32, Errno> {
            let tid = process::alloc_pid();
            pid_ns::attach(&own_ns, tid as i32, false)?;
            k.linux.with(|p| {
                p.add_thread(k.tid as i32, tid as i32, req.drops_altstack());
                p.thread_mut(tid as i32).clear_child_tid = clear_child_tid;
            });
            let seen = pid_ns::local_or_zero(&own_ns, tid as i32);
            store_tids(k, req, seen, seen, None);
            let done = req.vfork_wait().then(|| vfork_register(tid));
            let started = user::spawn_child(process, memory, &regs, &fpu, fs_base, gs_base, hook, Some(tid));
            if started.is_err() {
                k.linux.remove_thread(k.process.pid, tid);
                VFORKS.lock().remove(&tid);
                return Err(Errno::EAGAIN);
            }
            start(started, done, k)?;
            Ok(tid)
        })?
    } else {
        out_of_line(move || -> Result<u32, Errno> {
            let names = if req.flags & CLONE_NEWUTS != 0 { initial_names(k) } else { UtsNames::default() };
            let pid = process::alloc_pid();
            // CLONE_FILES: the child shares the caller's descriptor table;
            // CLONE_FS: its root, working directory and umask.
            let files = k.process.files.clone_for(req.shares_files(), req.shares_fs());
            let linux = child_state(k.linux, k.tid, pid, req.clears_handlers());
            // CLONE_UNTRACED: a tracer of the caller (the test run's too)
            // does not follow the child (ptrace(2), ADR 0135).
            let untraced = req.flags & poly_personality_linux::task::clone::CLONE_UNTRACED != 0;
            if untraced {
                linux.with(|p| p.traced = false);
            }
            // CLONE_SIGHAND: the handlers are copied, but kcmp(2) sees one
            // table (ADR 0121).
            if req.flags & CLONE_SIGHAND != 0 {
                let parent = k.linux.with(|p| p.sighand);
                linux.with(|c| c.sighand = parent);
            }
            // A child sharing the memory starts without an rseq(2) area: the
            // parent's is the parent's (ADR 0111).
            if req.shares_memory() {
                linux.with(|p| p.thread_mut(pid as i32).rseq = None);
            }
            // The namespaces clone(2) asks for (the checks are done): made for
            // the child, its mount namespace a copy for its own files.
            let new = req.flags & ns::NEW_NAMESPACES;
            if new != 0 {
                let (mut n, mut c) = linux.with(|p| (p.ns.clone(), p.thread(pid as i32).creds.clone()));
                ns::make(&mut n, &mut c, new, true, names, &mut |owner, slave| copy_mounts(&files, owner, slave))?;
                linux.with(|p| {
                    p.ns = n;
                    p.thread_mut(pid as i32).creds = c;
                });
            }
            let child_ns = linux.with(|p| p.ns.pid.clone());
            pid_ns::attach(&child_ns, pid as i32, true)?;
            let memory = if req.shares_memory() {
                memory
            } else {
                match memory.fork() {
                    Ok(m) => Arc::new(m),
                    Err(_) => {
                        pid_ns::detach(&child_ns, pid as i32);
                        return Err(Errno::ENOMEM);
                    }
                }
            };
            // CLONE_PIDFD: the child's pidfd in the caller's table (the
            // child's copy of the table was made above, so it has none),
            // stored in the caller's memory (the child's copy was made too).
            let pidfd = match req.pidfd {
                Some(ptr) => match super::pidfd::install(&k.process.files, pid as i32, false, false) {
                    Ok(fd) if k.copy_to_user(ptr, &fd.to_le_bytes()).is_ok() => Some(fd),
                    other => {
                        if let Ok(fd) = other {
                            let _ = k.process.files.close(fd);
                        }
                        pid_ns::detach(&child_ns, pid as i32);
                        return Err(other.err().unwrap_or(Errno::EFAULT));
                    }
                },
                None => None,
            };
            crate::fs::proc::record_fork(k.process.pid, pid, &memory);
            crate::fs::cgroup::on_fork(k.process.pid, pid);
            linux.with(|p| p.thread_mut(pid as i32).clear_child_tid = clear_child_tid);
            let traced_run = k.process.traced && !untraced;
            let child = Process::new_linux_child(pid, k.process.pid, k.process.format, traced_run, files, linux);
            let me = k.process.pid as i32;
            let creator = k.tid as i32;
            let uid = k.credentials().uid;
            let reaper = pid_ns::reaper_of_new(&child_ns, pid as i32);
            let ptraced = with_tree(|t| {
                let parent = if req.sibling() { t.parent(me).unwrap_or(0) } else { me };
                t.insert_child(me, parent, pid as i32, req.exit_signal, uid);
                t.set_reaper(pid as i32, reaper);
                // A traced caller's tracer may follow the child from its start.
                poly_personality_linux::sys::ptrace::trace_new_child(t, creator, pid as i32, req.flags, req.exit_signal)
            });
            if ptraced && let Some(state) = child.linux.as_ref() {
                state.with(|p| p.ptraced = true);
            }
            let (parent_sees, child_sees) =
                (pid_ns::local_or_zero(&own_ns, pid as i32), pid_ns::local_or_zero(&child_ns, pid as i32));
            store_tids(k, req, parent_sees, child_sees, (!req.shares_memory()).then_some(&memory));
            let done = req.vfork_wait().then(|| vfork_register(pid));
            let started = user::spawn_child(Arc::new(child), memory, &regs, &fpu, fs_base, gs_base, hook, None);
            if started.is_err() {
                with_tree(|t| t.remove(pid as i32));
                if let Some(fd) = pidfd {
                    let _ = k.process.files.close(fd);
                }
                pid_ns::detach(&child_ns, pid as i32);
                VFORKS.lock().remove(&pid);
                return Err(Errno::EAGAIN);
            }
            if ptraced {
                // Its first stop comes before it runs much: on its first
                // way back to user mode.
                k.notify_signal(pid as i32);
            }
            // ptrace(2): the caller's fork / vfork / clone event stop, before
            // a vfork parent waits.
            poly_personality_linux::sys::ptrace::clone_event(k, pid as i32, req.flags, req.exit_signal);
            start(started, done, k)?;
            Ok(pid)
        })?
    };
    Ok(tid as i32)
}

/// Run `f` in a frame of its own, not its caller's.
#[inline(never)]
fn out_of_line<R>(f: impl FnOnce() -> R) -> R {
    f()
}

/// A copy of `files`' mount namespace, which `files` moves to, as the
/// personality's mount namespace owned by `owner`.
pub fn copy_mounts(files: &crate::fs::Files, owner: &UserNsRef, to_slave: bool) -> Result<Arc<ns::MntNs>, Errno> {
    let base = files.copy_mount_namespace(to_slave).map_err(super::services::vfs_errno)?;
    Ok(ns::MntNs::new(owner, base))
}

/// The child is running: let it go, and for vfork wait until it exec'd or
/// ended (vfork(2): "until the child terminates ... or it makes a call to
/// execve(2)"), or this thread must end.
fn start(
    started: Result<(thread::ThreadId, u32), thread::SpawnError>,
    done: Option<Arc<AtomicBool>>,
    k: &Thread<'_>,
) -> Result<(), Errno> {
    let (id, _) = started.map_err(|_| Errno::EAGAIN)?;
    let _ = thread::detach(id);
    if let Some(done) = done {
        let flags = &k.flags;
        process::wait_event(|| {
            done.load(Ordering::SeqCst) || flags.killed.load(Ordering::SeqCst) || k.process.is_exiting()
        });
    }
    Ok(())
}

/// `CLONE_PARENT_SETTID` and `CLONE_CHILD_SETTID`: the child's id, as an
/// `int`, in the caller's memory (as the caller's pid namespace sees it,
/// `parent_sees`) and in the child's (`child_memory`, when it is not the
/// caller's; as the child's namespace sees it, `child_sees`). Failures are
/// ignored (to be confirmed by the diff runner).
fn store_tids(
    k: &mut Thread<'_>,
    req: &CloneRequest,
    parent_sees: i32,
    child_sees: i32,
    child_memory: Option<&Arc<user::Memory>>,
) {
    if let Some(ptr) = req.parent_tid {
        let _ = k.copy_to_user(ptr, &parent_sees.to_le_bytes());
    }
    if let Some(ptr) = req.child_tid {
        let bytes = child_sees.to_le_bytes();
        match child_memory {
            Some(memory) => {
                let _ = memory.write(ptr.0, &bytes);
            }
            None => {
                let _ = k.copy_to_user(ptr, &bytes);
            }
        }
    }
}

/// How the personality's tree records an exit status.
fn termination(status: ExitStatus) -> Termination {
    match status {
        ExitStatus::Exited(code) => Termination::Exited(code),
        ExitStatus::Signaled { signal, core } => Termination::Killed { signal, core },
        // A Linux process's faults are signals; a bare fault reads as one.
        ExitStatus::Faulted(_) => Termination::Killed { signal: SIGSEGV, core: false },
    }
}

/// The last thread of Linux process `process` (the running thread) left it
/// with `status`: the personality updates the tree and tells the parent;
/// the record stays (for `kill` and the parent's `wait`) while the process
/// is a zombie.
pub fn process_exit(process: &Process, status: ExitStatus) {
    let Some(me) = user::current_process() else { return };
    let pid = process.pid;
    if crate::profile::enabled() {
        let cpu = crate::cputime::process(process);
        let status =
            alloc::format!("{status:?}, {} ms user, {} ms system", cpu.user_ns / 1_000_000, cpu.system_ns / 1_000_000);
        crate::profile::process("exit", pid, status.as_bytes());
    }
    // Listed first, so a parent that reaps at once finds it to let go of.
    ZOMBIES.lock().insert(pid, me);
    // Terminals: hangups and orphaned process groups (ADR 0046).
    let jobs = crate::tty::before_exit(pid);
    crate::fs::cgroup::on_exit(pid);
    if let Some(mut k) = Thread::current(process) {
        poly_personality_linux::task::process_exited(&mut k, termination(status));
        crate::tty::after_exit(&mut k, pid, jobs);
    }
    if !with_tree(|t| t.is_zombie(pid as i32)) {
        let gone = ZOMBIES.lock().remove(&pid);
        drop(gone);
    }
}

/// `LinuxKernel::execve` (see the module docs).
pub fn execve(k: &mut Thread<'_>, req: &ExecRequest<'_>) -> Result<(), Errno> {
    let mut path = req.path.to_vec();
    let mut argv = req.argv.to_vec();
    let mut dirfd = req.dirfd;
    let mut depth = 0;
    // A native program (ADR 0125): the process becomes native at the point
    // of no return, keeping its Linux state (tree, parent, signals).
    let mut native = false;
    let file = loop {
        let file = if depth == 0 {
            k.process.files.open_exec_with(dirfd, &path, req.follow)
        } else {
            k.process.files.open_exec_at(dirfd, &path)
        };
        let file = file.map_err(vfs_errno)?;
        let mut header = alloc::vec![0u8; HEADER_BYTES];
        let mut len = 0;
        while len < header.len() {
            match file.read_at(len as u64, &mut header[len..]) {
                Ok(0) => break,
                Ok(n) => len += n,
                Err(e) => return Err(vfs_errno(e)),
            }
        }
        let Some(script) = parse_shebang(&header[..len])? else {
            match poly_binfmt::detect(&header[..len]).map(|f| f.personality()) {
                Ok(Some(Personality::Linux)) => break file,
                Ok(Some(Personality::Native)) => {
                    let abi = match poly_binfmt::detect(&header[..len]) {
                        Ok(poly_binfmt::Format::Native { abi, .. }) => abi,
                        _ => 0,
                    };
                    if !(1..=poly_personality_native::abi::ABI_VERSION).contains(&abi) {
                        return Err(Errno::ENOEXEC);
                    }
                    native = true;
                    break file;
                }
                _ => return Err(Errno::ENOEXEC),
            }
        };
        // The interpreter opens the script by its name; through a
        // descriptor the exec closes, it could not (execveat's spec sheet).
        if depth == 0 && !req.script_reachable {
            return Err(Errno::ENOENT);
        }
        // The first script is passed on by the name the caller knows it by.
        let name = if depth == 0 { req.name } else { &path };
        argv = script_argv(&script, name, &argv);
        depth += 1;
        if depth > MAX_SCRIPT_DEPTH {
            return Err(ELOOP);
        }
        path = script.interpreter;
        // The interpreter's path is the system's, not relative to dirfd.
        dirfd = crate::fs::AT_FDCWD;
    };
    let argv_refs: Vec<&[u8]> = argv.iter().map(Vec::as_slice).collect();
    let envp_refs: Vec<&[u8]> = req.envp.iter().map(Vec::as_slice).collect();
    // AT_EXECFN: the name the program was started by, not that of a
    // script's interpreter.
    let mut params = ExecParams::new(&argv_refs, &envp_refs, req.name);
    // The credentials the program will run with (set-user-ID and
    // set-group-ID bits of the executable, not of a script; capabilities):
    // computed now for the auxiliary vector, installed past the point of
    // no return (ADR 0045).
    let (creds, _secure) = super::cred::exec_creds(k, &file)?;
    params.creds = super::cred::aux_creds(&creds);
    // A dynamically linked program's interpreter (ADR 0049), opened like
    // the program: from the working directory if its path is relative.
    let files = &k.process.files;
    let open_interp = |interp: &[u8]| -> Result<Arc<dyn PageSource>, ExecError> {
        let file = files.open_exec_at(crate::fs::AT_FDCWD, interp);
        let file = file.map_err(|e| ExecError::InterpreterOpen(e.code() as u16))?;
        Ok(Arc::new(FileSource::of(&file)))
    };
    let image = exec::load_dynamic(Arc::new(FileSource::of(&file)), &params, &open_interp)
        .map_err(|e| Errno::new(e.linux_errno() as u16).unwrap_or(Errno::ENOEXEC))?;
    if let Some(me) = user::current_process() {
        crate::fs::proc::record_exec(&me, &file, &image.memory, &image.info.stack, &argv_refs, &envp_refs);
    }
    drop(file);
    // The point of no return: the other threads go (execve(2): "All
    // threads other than the calling thread are destroyed").
    if !k.process.end_other_threads(k.tid, &k.flags) {
        // This thread is being ended itself; it never returns to user mode.
        return Err(Errno::EAGAIN);
    }
    let pid = k.process.pid;
    let old_tid = k.tid;
    if old_tid != pid {
        // "the calling thread ... takes the thread group leader's PID".
        k.process.rename_thread(old_tid, pid);
        user::set_current_tid(pid);
        let ns = k.linux.with(|p| {
            p.add_thread(old_tid as i32, pid as i32, false);
            p.remove_thread(old_tid as i32);
            p.ns.pid.clone()
        });
        poly_personality_linux::ns::pid::detach(&ns, old_tid as i32);
        k.tid = pid;
    }
    k.linux.with(|p| p.exec(pid as i32));
    if native {
        k.process.native.activate();
    }
    super::cred::commit_exec(k, pid, creds, req.name);
    let old = user::replace_memory(image.memory);
    // Dropping the old memory may take file system locks: fine here.
    drop(old);
    k.process.files.close_on_exec();
    user::reset_fpu();
    let _ = user::set_fs_base(0);
    let _ = user::set_gs_base(0);
    // The psABI's initial process state: every register 0 but rsp (rdx 0:
    // no function for atexit) and rip at the entry point.
    let regs = UserRegs { rip: image.entry.rip, rsp: image.entry.rsp, rflags: 0x202, ..UserRegs::default() };
    if user::set_registers(&regs).is_ok() {
        k.replaced = true;
    }
    vfork_release(old_tid);
    vfork_release(pid);
    if crate::profile::enabled() || crate::timeline::on() {
        let line: Vec<u8> = argv_refs.iter().flat_map(|a| a.iter().copied().chain(*b" ")).collect();
        crate::profile::process("exec", pid, &line);
        crate::timeline::name_process(pid, &alloc::string::String::from_utf8_lossy(&line));
    }
    Ok(())
}

crate::kernel_test! {
    fn a_late_publish_never_moves_the_tree_generation_back() -> TestResult {
        // The interleaving that hung the fork test: wait4 polls the tree
        // and finds nothing yet; before it has published the generation it
        // saw, the child ends (a change, published with it); then the
        // poller's publish comes, late. Waiting for a move away from what it
        // saw must not sleep: the generation has to stay the newer one.
        let seen = with_tree(|t| t.generation());
        let pid = process::alloc_pid() as i32;
        let changed = with_tree(|t| {
            // A process of the kernel's that ends: reaped at once, no trace.
            t.insert_root(pid, 0);
            t.exit(pid, Termination::Exited(0), false);
            t.generation()
        });
        if changed == seen || GENERATION.load(Ordering::SeqCst) < changed {
            return Err("a change to the tree was not published with it");
        }
        if publish(&GENERATION, seen) {
            return Err("publishing an older generation counted as a change");
        }
        if GENERATION.load(Ordering::SeqCst) < changed {
            return Err("a late publish moved the generation back: a waiter would sleep through the change");
        }
        Ok(())
    }
}
