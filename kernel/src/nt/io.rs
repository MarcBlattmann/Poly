//! The kernel's side of NT file I/O ([ADR 0067]): putting the VFS into the
//! object namespace, one worker thread per volume device that carries out
//! queued I/O request packets, and the delivery of completions.
//!
//! The decisions — what a request does, whether a lock or share mode
//! allows it, when it is cancelled — are `poly_personality_nt::io`'s,
//! host-tested. This file only acts:
//!
//! - [`attach`] gives the personality the kernel's VFS and its volume list
//!   when the NT state is first made.
//! - [`after_call`] runs after every NT system call: it wakes the workers of
//!   devices that got requests ([`IoState::take_kicks`]) and [`drain`]s
//!   completions.
//! - A worker ([`worker_main`]) takes the next request of its device
//!   (`next_work`, under the NT lock), runs the transfer on the VFS with no
//!   NT lock held, records the result (`work_done`) and drains.
//! - [`drain`] delivers each completion in the order a waiter needs: the
//!   data and the `IO_STATUS_BLOCK` are written into the requesting
//!   process's memory first (outside the NT lock: a user page fault takes
//!   the NT lock, so the NT lock is never held across user-memory access),
//!   then the event or file object is signalled and the dispatcher's wakes
//!   drained, then the APC queued on the requesting thread.
//!
//! Each NT process's memory is registered here as a `Weak` reference, so a
//! completion for a process that is gone writes nothing and nothing here
//! keeps an address space alive.
//!
//! [ADR 0067]: ../../../docs/adr/0067-nt-file-io.md
//! [`IoState::take_kicks`]: poly_personality_nt::io::IoState::take_kicks

use super::{sched, with};
use crate::sync::Mutex;
use crate::thread::{self, WaitQueue};
use crate::user::Memory;
use alloc::collections::BTreeMap;
use alloc::sync::{Arc, Weak};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use poly_ntobj::ProcessId;
use poly_personality_nt::io::{IoState, default_volumes};
use poly_personality_nt::system::NtSystem;

/// Every NT process's memory, for writing completions into it.
static MEMORY: Mutex<BTreeMap<u32, Weak<Memory>>> = Mutex::new(BTreeMap::new());

/// One device's worker.
struct Worker {
    queue: WaitQueue,
    pending: AtomicBool,
}

static WORKERS: Mutex<BTreeMap<u32, Arc<Worker>>> = Mutex::new(BTreeMap::new());

/// Held across one whole [`drain`]: a completion another thread popped is
/// delivered (memory written, signalled) before a later drainer returns, so
/// a system call that completed a request (a cancel, a pipe write) returns
/// to user mode only after its status block is written. Taken before the
/// NT lock and never while holding it.
static DRAINING: Mutex<()> = Mutex::new(());

/// Completions popped from the queue and not yet delivered (memory written, waiters woken). Raised
/// under the NT lock in the same look that pops, so a look that finds the queue empty and this
/// at 0 knows every completion queued before it was delivered (ADR 0247).
static IN_DELIVERY: AtomicUsize = AtomicUsize::new(0);

/// Per thread (by slot): the thread queued an I/O completion in its current system call, so it
/// waits for every delivery before it returns ([`after_call`]).
static OWES_DRAIN: [AtomicBool; crate::thread::MAX_THREADS] =
    [const { AtomicBool::new(false) }; crate::thread::MAX_THREADS];

/// The current thread queued a completion (under the NT lock, [`super::with`]).
pub(super) fn owe_drain() {
    OWES_DRAIN[crate::thread::current().slot()].store(true, Ordering::Relaxed);
}

/// [`DRAINING`]'s queue, for the timeline.
pub(super) fn draining_queue() -> u64 {
    DRAINING.queue_address()
}

/// Put the VFS into the NT namespace (`\Device\HarddiskVolume<N>`, `\??\C:`,
/// `\??\Z:`, `\Device\PolyPipe`). Called once, when the NT state is made.
pub(super) fn attach(sys: &mut NtSystem) {
    let vfs = crate::fs::vfs();
    let Ok(ctx) = vfs.root_context() else { return };
    let volumes = default_volumes(vfs, &ctx);
    if let Err(e) = sys.io.attach(&mut sys.objects, vfs, &volumes) {
        crate::kprintln!("nt: file I/O not attached: {:#x}", e.0);
    }
}

/// NT process `pid` runs in `memory`.
pub(super) fn register(pid: u32, memory: &Arc<Memory>) {
    MEMORY.lock().insert(pid, Arc::downgrade(memory));
}

/// NT process `pid`'s memory, while it runs (the console host starts
/// control-handler threads in it, ADR 0080).
pub(super) fn memory_of(pid: u32) -> Option<Arc<Memory>> {
    MEMORY.lock().get(&pid).and_then(Weak::upgrade)
}

/// Every running NT process's memory, by process id (`poly.nt.mem`).
pub(super) fn memories() -> alloc::vec::Vec<(u32, Arc<Memory>)> {
    MEMORY.lock().iter().filter_map(|(pid, m)| Some((*pid, m.upgrade()?))).collect()
}

/// NT process `pid` has ended.
pub(super) fn unregister(pid: u32) {
    MEMORY.lock().remove(&pid);
}

/// After an NT system call (or anything else that may have queued or
/// completed requests): wake the workers with work, deliver completions.
pub(super) fn after_call() {
    // A call that queued a completion delivers it, or waits until the thread delivering it is
    // done, before it returns: its status block is written by then. Any other call only helps
    // while no thread is delivering, and never waits: [`DRAINING`] on every call put every NT
    // thread of every process in one queue (ADR 0247).
    let owed = OWES_DRAIN[crate::thread::current().slot()].swap(false, Ordering::Relaxed);
    if super::has_pending(super::PENDING_IO_KICKS) {
        let kicks = with(|s| s.sys.io.take_kicks());
        for dev in kicks {
            kick(dev);
        }
    }
    if owed {
        drain();
    } else if super::has_pending(super::PENDING_IO_COMPLETIONS)
        && let Some(serial) = DRAINING.try_lock()
    {
        deliver_all(serial);
    }
    kill_pending();
}

/// End the processes jobs asked to be ended (kill on close, `NtTerminateJobObject`,
/// ADR 0169).
pub(super) fn kill_pending() {
    if !super::has_pending(super::PENDING_JOB_KILLS) {
        return;
    }
    let kills = with(|s| core::mem::take(&mut s.sys.jobs.kills));
    for (pid, status) in kills {
        let _ = super::sched::terminate_process_by_id(pid, status);
    }
}

/// Wake device `dev`'s worker, starting it on first use.
fn kick(dev: u32) {
    let (worker, new) = {
        let mut workers = WORKERS.lock();
        match workers.get(&dev) {
            Some(w) => (Arc::clone(w), false),
            None => {
                let w = Arc::new(Worker { queue: WaitQueue::new(), pending: AtomicBool::new(true) });
                workers.insert(dev, Arc::clone(&w));
                (w, true)
            }
        }
    };
    if new {
        match thread::spawn_named("nt-io", worker_main, dev as usize) {
            Ok(tid) => {
                let _ = thread::detach(tid);
            }
            Err(_) => {
                crate::kprintln!("nt: no worker thread for device {dev}");
                WORKERS.lock().remove(&dev);
            }
        }
        return;
    }
    worker.pending.store(true, Ordering::SeqCst);
    worker.queue.wake_all();
}

/// A device's worker: run its queue, sleep until kicked, forever.
fn worker_main(arg: usize) -> usize {
    let dev = arg as u32;
    let Some(worker) = WORKERS.lock().get(&dev).cloned() else { return 0 };
    loop {
        worker.pending.store(false, Ordering::SeqCst);
        while let Some(work) = with(|s| s.sys.io.next_work(dev)) {
            let result = work.run();
            with(|s| s.sys.io.work_done(work.irp, result));
            drain();
        }
        // `next_work` may have completed requests itself (lock conflicts).
        drain();
        worker.queue.wait_until(|| worker.pending.load(Ordering::SeqCst));
    }
}

/// Deliver every queued completion.
pub(super) fn drain() {
    deliver_all(DRAINING.lock());
}

/// [`drain`]'s work, with [`DRAINING`] held.
fn deliver_all(_serial: crate::sync::MutexGuard<'_, ()>) {
    while let Some(c) = with(|s| {
        let c = s.sys.io.pop_completion();
        if c.is_some() {
            IN_DELIVERY.fetch_add(1, Ordering::SeqCst);
        }
        c
    }) {
        let memory = MEMORY.lock().get(&c.process.0).and_then(Weak::upgrade);
        if let Some(m) = &memory {
            if let Some((addr, data)) = &c.data
                && m.write(*addr, data).is_err()
            {
                crate::kprintln!(
                    "nt: p{}: a completion's {} bytes could not be written at {addr:#x}",
                    c.process.0,
                    data.len()
                );
            }
            if c.iosb != 0 {
                let w = c.iosb_write();
                if m.write(w.addr, w.bytes()).is_err() {
                    crate::kprintln!(
                        "nt: p{}: a completion's status block could not be written at {:#x}",
                        c.process.0,
                        w.addr
                    );
                }
            }
        }
        drop(memory);
        let apc = with(|s| {
            let apc = s.sys.io.finish(&mut s.sys.objects, &c);
            apc.filter(|(t, _)| s.processes.get(&c.process).is_some_and(|p| p.has_live_thread(*t)))
        });
        sched::drain_wakes();
        if let Some((thread, apc)) = apc {
            let _ = sched::queue_apc(thread, apc);
        }
        IN_DELIVERY.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Requests in flight and file objects open (debugging, tests).
#[allow(dead_code, reason = "read by the kernel tests and the shell")]
pub fn stats() -> (usize, usize) {
    with(|s| (s.sys.io.pending_irps(), s.sys.io.file_count()))
}

/// For the kernel tests: whether the personality has the VFS.
#[allow(dead_code, reason = "read by the kernel tests")]
pub fn attached() -> bool {
    with(|s| IoState::is_attached(&s.sys.io))
}

/// For the kernel tests: whether `pid`'s memory is registered.
#[allow(dead_code, reason = "read by the kernel tests")]
pub fn registered(pid: u32) -> bool {
    MEMORY.lock().contains_key(&ProcessId(pid).0)
}
