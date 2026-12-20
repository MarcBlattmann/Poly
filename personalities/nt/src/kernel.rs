//! What the NT services need from the kernel, as a trait the kernel
//! implements for the calling thread (one value per system call), so the
//! services run on the host against a fake.
//!
//! The object, memory and section services reach the kernel only through
//! [`NtKernel::with_state`] (they are pure logic over [`NtSystem`]); the
//! process, thread, synchronisation and APC services also need the kernel to
//! *act* — create and end ring-3 threads, block the caller until a wait is
//! satisfied, suspend a thread and read its context, deliver APCs, sleep and
//! yield — which [`NtKernel`]'s other methods do. The blocking, the clock
//! and SMP wake-ups are the kernel's (ADR 0030, ADR 0065); the decisions
//! (which wait is satisfied, mutant ownership, limits) are `poly-ntobj`'s.

use crate::backend::Backend;
use crate::context::NtContext;
use crate::system::{NtProcess, NtSystem};
use poly_ntobj::{Caller, NtStatus, ObjectId, ProcessId, ThreadRef, WaitId};

/// A user-memory access failed (the address is not mapped user memory
/// with the needed rights).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserFault;

/// A thread's client id (`CLIENT_ID`, `ntdef.h`): the owning process and the
/// thread. Poly's thread ids come from one space (the first thread's id is
/// the process id), as on Linux's `tgid`/`tid`, so both are plain ids here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientId {
    pub process: ProcessId,
    pub thread: ThreadRef,
}

/// A relative or absolute timeout for a wait, a delay or a sleep, decoded
/// from a `LARGE_INTEGER*` (Learn: "KeWaitForSingleObject", "NtWaitFor…":
/// a null pointer waits forever; a non-negative value is an absolute time in
/// 100 ns units since 1601; a negative value is a relative interval).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NtTimeout {
    /// A null `LARGE_INTEGER*`: wait forever.
    Infinite,
    /// A relative interval in 100 ns units (the magnitude of a negative
    /// `LARGE_INTEGER`). Zero means do not block.
    Relative(u64),
    /// An absolute time in 100 ns units since 1601 (a non-negative
    /// `LARGE_INTEGER`).
    Absolute(i64),
}

impl NtTimeout {
    /// Whether this timeout means "do not block" (a relative zero).
    pub fn is_zero(self) -> bool {
        self == NtTimeout::Relative(0)
    }

    /// The `poly_ntobj::Timeout` the dispatcher uses: only "not at all"
    /// versus "maybe block" matters there; the kernel runs the clock.
    pub fn dispatch(self) -> poly_ntobj::Timeout {
        match self {
            NtTimeout::Infinite => poly_ntobj::Timeout::Infinite,
            NtTimeout::Relative(0) => poly_ntobj::Timeout::Zero,
            _ => poly_ntobj::Timeout::Finite,
        }
    }
}

/// A user-mode APC the kernel queues on a thread (`NtQueueApcThread`): the
/// routine and its three arguments, delivered at an alertable wait or
/// `NtTestAlert` (Learn: "QueueUserAPC", "APCs").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Apc {
    pub routine: u64,
    pub arg1: u64,
    pub arg2: u64,
    pub arg3: u64,
}

/// A request to create a thread (`NtCreateThreadEx`), once the service has decoded its
/// arguments.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadCreate {
    /// The process the thread is made in: `None` for the caller's own, else another process
    /// (`CreateRemoteThread`, specs/windows/ntdll.dll/NtCreateThreadEx.yaml). The thread's stack
    /// and TEB are that process's; the handle is the caller's.
    pub process: Option<ProcessId>,
    /// The user routine the thread runs, called as `routine(argument)`.
    pub start_routine: u64,
    pub argument: u64,
    /// `MaximumStackSize`: the stack reserve asked for (0: the image default; see
    /// [`crate::exec::stack_sizes`]).
    pub stack_reserve: u64,
    /// `StackSize`: the initial commit asked for (0: the image default).
    pub stack_commit: u64,
    /// `THREAD_CREATE_FLAGS_SKIP_THREAD_ATTACH`: the loader does not tell the DLLs about this
    /// thread (no `DLL_THREAD_ATTACH`, no `DLL_THREAD_DETACH`).
    pub skip_attach: bool,
    /// `THREAD_CREATE_FLAGS_HIDE_FROM_DEBUGGER`: `ThreadHideFromDebugger` reports 1.
    pub hide_from_debugger: bool,
    /// The caller's handle is inheritable (`OBJ_INHERIT` in the object attributes).
    pub inherit: bool,
    /// Start the thread suspended (`THREAD_CREATE_FLAGS_CREATE_SUSPENDED`).
    pub suspended: bool,
    /// The access mask the new thread handle is opened with.
    pub desired_access: u32,
    /// The security descriptor the new thread object gets (`lpThreadAttributes`, self-relative);
    /// the creator's handle is opened before it applies, so it keeps all access
    /// (specs/windows/kernel32.dll/DuplicateHandle.yaml: `empty_dacl`, thread).
    pub security: Option<alloc::vec::Vec<u8>>,
}

/// What [`NtKernel::create_thread`] produced: a handle to the new thread's
/// object in the caller's table and the new thread's client id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadCreated {
    pub handle: poly_ntobj::Handle,
    pub client: ClientId,
}

/// A request to create a process (`NtCreateUserProcess`, ADR 0079), once
/// the service has decoded it: the executable's image (opened from the
/// image path for the caller; only its headers are read, its pages come
/// from the file when they are touched, ADR 0155) and the new process's
/// parameters.
#[derive(Clone, Debug)]
pub struct ProcessCreate {
    pub image: crate::image::ImageSection,
    pub params: crate::params::Parameters,
    /// The access the handles to the new process and its first thread are
    /// opened with.
    pub process_access: u32,
    pub thread_access: u32,
    /// The new process gets the creator's inheritable handles at the same
    /// values (ADR 0089: `bInheritHandles`).
    pub inherit_handles: bool,
    /// Its first thread starts suspended, until `NtResumeThread` (ADR
    /// 0089: `CREATE_SUSPENDED`).
    pub suspended: bool,
    /// The primary token the new process gets (`CreateProcessAsUserW`, ADR
    /// 0171); `None`: a copy of its creator's.
    pub token: Option<u64>,
    /// With `inherit_handles`, only these handles are inherited (the
    /// `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, ADR 0169).
    pub inherit_only: Option<alloc::vec::Vec<poly_ntobj::Handle>>,
    /// The jobs (cookies) it is created in (`PROC_THREAD_ATTRIBUTE_JOB_LIST`),
    /// and whether it joins its creator's too.
    pub jobs: alloc::vec::Vec<u64>,
    pub join_creator_jobs: bool,
    /// Its mitigation policies from the creation attributes (ADR 0192); a dynamic-code policy
    /// in them means it cannot make memory executable.
    pub mitigation: poly_kernelbase::mitigation::State,
    /// The window station and desktop it starts on (`lpDesktop` and what it inherits, ADR 0192).
    pub desktop: crate::winsta::Start,
    /// The creator's error mode (`SetErrorMode`): the new process starts with it
    /// ([`crate::procattrs`]).
    pub error_mode: u32,
    /// The security descriptors of the new process object and of its first thread object
    /// (`lpProcessAttributes`, `lpThreadAttributes`; self-relative). The creator's handles are
    /// opened before they apply.
    pub process_security: Option<alloc::vec::Vec<u8>>,
    pub thread_security: Option<alloc::vec::Vec<u8>>,
    /// The process it is created as a child of (`PROC_THREAD_ATTRIBUTE_PARENT_PROCESS`): its
    /// parent, whose token it gets a copy of (Learn, "UpdateProcThreadAttribute": the process
    /// token is inherited from the specified process). `None`: the creator.
    pub parent: Option<poly_ntobj::ProcessId>,
}

/// What [`NtKernel::create_process`] produced: handles in the caller's
/// table to the new process and its first thread, and its client id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessCreated {
    pub process: poly_ntobj::Handle,
    pub thread: poly_ntobj::Handle,
    pub client: ClientId,
}

/// The calling thread's view of the kernel.
pub trait NtKernel {
    /// Copy from the caller's memory.
    fn read_user(&mut self, addr: u64, buf: &mut [u8]) -> Result<(), UserFault>;

    /// Copy to the caller's memory.
    fn write_user(&mut self, addr: u64, data: &[u8]) -> Result<(), UserFault>;

    /// Who is calling (process, thread, previous mode).
    fn caller(&self) -> Caller;

    /// Run `f` with the system-wide NT state, the calling process's state
    /// and the kernel's side of its memory, all locked. Nothing in `f`
    /// touches user memory through [`read_user`](Self::read_user) or
    /// [`write_user`](Self::write_user).
    fn with_state<R>(&mut self, f: impl FnOnce(&mut NtSystem, &mut NtProcess, &mut dyn Backend) -> R) -> R;

    /// Run `f` on the calling process's own state and memory with only that process locked, not
    /// the system's state (ADR 0262: a process's memory calls on its own private memory, the
    /// common case, wait for no other process). `f` must not need the system's state, its objects
    /// or its sections. A host model without a separate process lock runs it through
    /// [`with_state`](Self::with_state).
    fn with_own_vm<R>(&mut self, f: impl FnOnce(&mut NtProcess, &mut dyn Backend) -> R) -> R {
        self.with_state(|_, proc, b| f(proc, b))
    }

    /// End the calling process with `status` once the current call
    /// returns (`NtTerminateProcess` of the current process).
    fn terminate_process(&mut self, status: NtStatus);

    /// End the calling thread with `status` once the current call returns
    /// (`NtTerminateThread` of the current thread). If it is the last thread
    /// the process ends with that status.
    fn terminate_current_thread(&mut self, status: NtStatus);

    /// Create a thread in the calling process or, with `req.process`, in another one
    /// (`NtCreateThreadEx`). The kernel allocates a thread id and its stack and TEB in that
    /// process, creates the thread object, starts it in ring 3 (suspended if asked) and returns a
    /// handle to it in the caller's table. A process that has ended or is ending is
    /// `STATUS_PROCESS_IS_TERMINATING`.
    fn create_thread(&mut self, req: ThreadCreate) -> Result<ThreadCreated, NtStatus>;

    /// Create a process running `req.image` (`NtCreateUserProcess`): a new
    /// address space with the image, our `ntdll`, its PEB, TEB, stack and
    /// `req.params` ([`crate::exec::start_process`],
    /// [`crate::params::write`]), handles to its process and thread
    /// objects in the caller's table (opened before it runs, so a child
    /// that ends at once is still there to wait for), then its first
    /// thread started at `LdrInitializeThunk`. A kernel that cannot
    /// answers `STATUS_NOT_IMPLEMENTED`.
    fn create_process(&mut self, req: ProcessCreate) -> Result<ProcessCreated, NtStatus> {
        let _ = req;
        Err(poly_ntobj::status::STATUS_NOT_IMPLEMENTED)
    }

    /// End another thread of this process (`NtTerminateThread` of a thread
    /// that is not the caller). `None` means it is already gone.
    fn terminate_thread(&mut self, thread: ThreadRef, status: NtStatus) -> Result<(), NtStatus>;

    /// Run `f` on another NT process's state and address space (ADR 0169:
    /// `NtMapViewOfSection` and `NtUnmapViewOfSection` with a process
    /// handle that is not the caller's). `None` when that process is gone.
    fn with_process<R>(
        &mut self,
        _pid: poly_ntobj::ProcessId,
        _f: impl FnOnce(&mut NtSystem, &mut NtProcess, &mut dyn Backend) -> R,
    ) -> Option<R> {
        None
    }

    /// `NtTerminateProcess` of another process (ADR 0169): every thread of
    /// `pid` ends with `status`, which becomes the process's exit status
    /// unless it already has one.
    fn terminate_other_process(&mut self, _pid: poly_ntobj::ProcessId, _status: NtStatus) -> Result<(), NtStatus> {
        Err(poly_ntobj::status::STATUS_NOT_IMPLEMENTED)
    }

    /// Suspend a thread (`NtSuspendThread`): raise its suspend count and, if
    /// it was zero, stop it before it next runs user code. Returns the
    /// previous count.
    fn suspend_thread(&mut self, thread: ThreadRef) -> Result<u32, NtStatus>;

    /// Resume a thread (`NtResumeThread`): lower its suspend count and let it
    /// run again when it reaches zero. Returns the previous count.
    fn resume_thread(&mut self, thread: ThreadRef) -> Result<u32, NtStatus>;

    /// Suspend every thread of process `pid` once (`NtSuspendProcess`, ADR
    /// 0155 step 9): each thread's suspend count goes up by one, as
    /// [`NtKernel::suspend_thread`] does for one thread. A kernel that
    /// cannot reach another process's threads answers
    /// `STATUS_NOT_IMPLEMENTED`.
    fn suspend_process(&mut self, _pid: poly_ntobj::ProcessId) -> Result<(), NtStatus> {
        Err(poly_ntobj::status::STATUS_NOT_IMPLEMENTED)
    }

    /// Whether the registry may have pending change notifications or completions
    /// to deliver (`registry::finish`). Defaults to `true` so host test kernels
    /// always run delivery; the kernel answers from an atomic pending bitmask.
    fn has_registry_work(&self) -> bool {
        true
    }

    /// Lock-free check of whether the calling process has win32k disabled
    /// (`ProcessSystemCallDisablePolicy`). `None` falls back to reading
    /// `NtProcess::win32k_disabled` under the NT state lock.
    fn is_win32k_disabled(&self) -> Option<bool> {
        None
    }

    /// The CPU the calling thread runs on (`NtGetCurrentProcessorNumber`).
    fn current_processor(&mut self) -> u32 {
        0
    }

    /// The CPUs `thread` may run on, as a mask (`ThreadBasicInformation.AffinityMask`); the
    /// threads of the calling process only. A kernel without per-thread affinity says CPU 0.
    fn thread_affinity(&mut self, _thread: ThreadRef) -> Result<u64, NtStatus> {
        Ok(1)
    }

    /// Let `thread` run only on the CPUs of `mask` that exist (`NtSetInformationThread`,
    /// `ThreadAffinityMask`); a mask with none of them is `STATUS_INVALID_PARAMETER`.
    fn set_thread_affinity(&mut self, _thread: ThreadRef, _mask: u64) -> Result<(), NtStatus> {
        Ok(())
    }

    /// Resume every thread of process `pid` once (`NtResumeProcess`).
    fn resume_process(&mut self, _pid: poly_ntobj::ProcessId) -> Result<(), NtStatus> {
        Err(poly_ntobj::status::STATUS_NOT_IMPLEMENTED)
    }

    /// Read a suspended thread's CPU context (`NtGetContextThread`). Blocks
    /// until the thread is actually stopped so the context is stable; the
    /// caller's own context is read directly.
    fn get_context(&mut self, thread: ThreadRef) -> Result<NtContext, NtStatus>;

    /// Replace a suspended thread's CPU context (`NtSetContextThread`),
    /// keeping the fields `want` does not select.
    fn set_context(&mut self, thread: ThreadRef, ctx: &NtContext, want: u32) -> Result<(), NtStatus>;

    /// Block the calling thread until wait `id` is satisfied, the timeout
    /// expires (`STATUS_TIMEOUT`), or — if `alertable` — an APC is delivered
    /// (`STATUS_USER_APC`) or it is alerted (`STATUS_ALERTED`). Returns the
    /// `NTSTATUS` the wait finishes with.
    fn wait(&mut self, id: WaitId, timeout: NtTimeout, alertable: bool) -> NtStatus;

    /// Arm a waitable timer (`NtSetTimer`): the kernel runs the clock and,
    /// when the due time arrives, signals the timer object and (for a
    /// periodic timer) re-arms it `period_ms` later, delivering `apc` to the
    /// setting thread each time it fires. Returns the timer's previous signal
    /// state. Re-arming a set timer cancels the previous arming.
    fn arm_timer(
        &mut self,
        timer: ObjectId,
        due: NtTimeout,
        period_ms: u32,
        apc: Option<Apc>,
    ) -> Result<bool, NtStatus>;

    /// Disarm a waitable timer (`NtCancelTimer`); returns its signal state.
    fn disarm_timer(&mut self, timer: ObjectId) -> Result<bool, NtStatus>;

    /// Queue a user-mode APC on a thread (`NtQueueApcThread`).
    fn queue_apc(&mut self, thread: ThreadRef, apc: Apc) -> Result<(), NtStatus>;

    /// Deliver any pending user APC to the calling thread now
    /// (`NtTestAlert`): returns `STATUS_USER_APC` if one ran, else
    /// `STATUS_SUCCESS`.
    fn test_alert(&mut self) -> NtStatus;

    /// Sleep for `timeout` (`NtDelayExecution`); `alertable` lets an APC cut
    /// it short with `STATUS_USER_APC`. Returns `STATUS_SUCCESS` (or
    /// `STATUS_ALERTED`/`STATUS_USER_APC`).
    fn delay(&mut self, timeout: NtTimeout, alertable: bool) -> NtStatus;

    /// Yield the rest of the time slice (`NtYieldExecution`): `STATUS_SUCCESS`
    /// if another thread ran, else `STATUS_NO_YIELD_PERFORMED`.
    fn yield_execution(&mut self) -> NtStatus;

    /// The tail of the APC trampoline (`PolyResumeApc`): restore the context
    /// the calling thread had when the APC interrupted it, and return the
    /// status that context's wait should see (`STATUS_USER_APC`).
    fn resume_apc(&mut self) -> NtStatus;

    /// Log three values for a test program (`PolyTrace`).
    fn trace(&mut self, values: [u64; 3]);

    /// Log text for the calling process (`PolyDebugPrint`, ADR 0155).
    fn debug_print(&mut self, _text: &[u8]) {}

    /// The physical memory (total, available) in bytes (`PolyPhysicalMemory`, ADR 0206); `None` from
    /// a kernel that does not count it.
    fn physical_memory(&self) -> Option<(u64, u64)> {
        None
    }

    /// Start `services.exe`, the host of the service control manager (ADR 0221), as soon as the
    /// current call is done: the kernel runs `C:\Windows\System32\services.exe`. A kernel that
    /// cannot does nothing (services then cannot start).
    fn start_service_host(&mut self) {}

    /// Fill `buf` from the kernel's random generator (`PolyRandomBytes`, ADR 0206); false from a
    /// kernel that has none.
    fn random_bytes(&mut self, _buf: &mut [u8]) -> bool {
        false
    }

    /// The system time as a `FILETIME` (100 ns since 1601-01-01 UTC), for
    /// registry last-write times (ADR 0066). A kernel without a clock
    /// answers 0.
    fn system_time(&self) -> u64 {
        0
    }

    /// The time since boot in 100 ns units, never going backwards
    /// (`NtQueryPerformanceCounter`, ADR 0079). A kernel without a clock
    /// answers 0.
    fn monotonic_100ns(&self) -> u64 {
        0
    }

    /// The number of processors programs are told about
    /// (`NtQuerySystemInformation(SystemBasicInformation)`, ADR 0079).
    fn processor_count(&self) -> u32 {
        1
    }

    /// Process `pid`'s creation time (a `FILETIME`) and the kernel and user
    /// CPU time it used (100 ns units), for
    /// `NtQueryInformationProcess(ProcessTimes)` (ADR 0087); `None` when the
    /// kernel does not know the process (all zero then).
    fn process_times(&self, pid: poly_ntobj::ProcessId) -> Option<[u64; 3]> {
        let _ = pid;
        None
    }

    /// Every live NT process of the system, for `PolyProcessList` ([`crate::proclist`]). A kernel
    /// that keeps no list answers with the calling process only.
    fn processes(&mut self) -> alloc::vec::Vec<crate::proclist::ProcessSummary> {
        alloc::vec![self.with_state(|_, p, _| crate::proclist::ProcessSummary::of(p))]
    }

    /// Process `pid`'s memory as `NtQueryInformationProcess(ProcessVmCounters)` reports it:
    /// [`VmCounters`]; `None` when the kernel does not know the process (all zero then).
    fn memory_counters(&self, pid: poly_ntobj::ProcessId) -> Option<crate::threads::VmCounters> {
        let _ = pid;
        None
    }

    /// Thread `thread` of process `pid`: its creation time (a `FILETIME`) and the kernel and
    /// user CPU time it used (100 ns units), for `NtQueryInformationThread(ThreadTimes)`;
    /// `None` when the kernel does not know it (all zero then).
    fn thread_times(&self, pid: poly_ntobj::ProcessId, thread: ThreadRef) -> Option<[u64; 3]> {
        let _ = (pid, thread);
        None
    }

    /// Write hive file `file` (a name like `SOFTWARE`, no directory) with
    /// `data` and return once it is on disk (`NtFlushKey`, ADR 0066). A
    /// kernel with nowhere to keep it succeeds without writing.
    fn save_hive(&mut self, file: &str, data: &[u8]) -> Result<(), NtStatus> {
        let _ = (file, data);
        Ok(())
    }

    /// Make a socket of the kernel's TCP/IP stack (`\Device\Afd`, ADR
    /// 0095). A kernel without sockets answers `STATUS_NOT_IMPLEMENTED`.
    fn socket_create(
        &mut self,
        domain: crate::afd::Domain,
        ty: crate::afd::SockType,
        protocol: crate::afd::Protocol,
    ) -> Result<alloc::sync::Arc<dyn crate::afd::NtSocket>, NtStatus> {
        let _ = (domain, ty, protocol);
        Err(poly_ntobj::status::STATUS_NOT_IMPLEMENTED)
    }

    /// Wait until one of `socks` has any of its interest (or an error or
    /// a hang-up), or `wait` runs out; returns each socket's readiness
    /// then (`select`, `WSAPoll`). The default looks once.
    fn socket_poll(
        &mut self,
        socks: &[(alloc::sync::Arc<dyn crate::afd::NtSocket>, crate::afd::Readiness)],
        wait: crate::afd::SockWait,
    ) -> Result<alloc::vec::Vec<crate::afd::Readiness>, NtStatus> {
        let _ = wait;
        Ok(socks.iter().map(|(s, _)| s.readiness()).collect())
    }

    /// Finish an overlapped socket request later (ADR 0095): the kernel's
    /// worker retries it when the socket is ready and completes its
    /// request packet. A kernel without one gives it back, and the
    /// personality runs it in the calling thread.
    fn socket_pend(&mut self, io: crate::afd::PendIo) -> Result<(), alloc::boxed::Box<crate::afd::PendIo>> {
        Err(alloc::boxed::Box::new(io))
    }

    /// The sound card's output stream (`\Device\PolyAudio`, ADR 0244);
    /// `None` without a card.
    fn audio_device(&mut self) -> Option<poly_audio::nt::DeviceInfo> {
        None
    }

    /// Make a stream of the audio server in `format` with a buffer of
    /// `buffer_frames` (ADR 0244). A kernel without a card answers
    /// `STATUS_NO_SUCH_DEVICE`.
    fn audio_open(
        &mut self,
        format: poly_audio::Format,
        buffer_frames: u32,
    ) -> Result<alloc::sync::Arc<dyn crate::audio::NtAudioStream>, NtStatus> {
        let _ = (format, buffer_frames);
        Err(crate::audio::STATUS_NO_SUCH_DEVICE)
    }

    /// Queue a pending `\Device\PolyAudio` wait (ADR 0244): the kernel's
    /// worker completes it ([`crate::audio::finish_wait`]) once its stream
    /// has played enough. A kernel without one gives it back, and the
    /// request stays pending until it is cancelled.
    fn audio_pend(&mut self, w: crate::audio::AudioWait) -> Result<(), crate::audio::AudioWait> {
        Err(w)
    }

    /// The DNS servers and the host name `ws2_32` uses
    /// (`poly_winsock::afd::NET_INFO`).
    fn net_info(&self) -> (alloc::vec::Vec<[u8; 4]>, alloc::string::String) {
        (alloc::vec::Vec::new(), alloc::string::String::from("poly"))
    }

    /// The network interfaces `iphlpapi` lists (`poly_winsock::afd::IF_LIST`,
    /// ADR 0155): by default only the loopback inside the stack.
    fn net_interfaces(&self) -> alloc::vec::Vec<poly_iphlp::IfInfo> {
        alloc::vec![poly_iphlp::IfInfo::loopback()]
    }

    /// Make the calling thread resume user mode with the registers of `ctx`
    /// that `flags` selects (`CONTEXT_CONTROL`, `CONTEXT_INTEGER`,
    /// `CONTEXT_FLOATING_POINT`), once the current call or exception returns
    /// (exception dispatch and `NtContinue`, ADR 0068). All 64 bits of RAX
    /// come from `ctx`, not from the call's status. A kernel that cannot do
    /// it answers `STATUS_NOT_IMPLEMENTED`.
    fn load_context(&mut self, ctx: &poly_seh::Context, flags: u32) -> Result<(), NtStatus> {
        let _ = (ctx, flags);
        Err(poly_ntobj::status::STATUS_NOT_IMPLEMENTED)
    }

    /// An exception is about to be handed to the process's user-mode
    /// dispatcher (first chance; ADR 0155 step 9): the kernel may log it
    /// (`poly.nt.exceptions`). `record` and `ctx` are where it was raised.
    fn exception_delivered(&mut self, record: &poly_seh::ExceptionRecord, ctx: &poly_seh::Context) {
        let _ = (record, ctx);
    }

    /// An exception nobody handles (second chance, no dispatcher, a frame
    /// that cannot be written, a fail-fast request): end the calling
    /// process with the exception code as its exit status once the current
    /// call or exception returns (ADR 0068). `ctx` is where it happened, for
    /// the kernel's log.
    fn unhandled_exception(&mut self, record: &poly_seh::ExceptionRecord, ctx: &poly_seh::Context) {
        let _ = ctx;
        self.terminate_process(NtStatus(record.code));
    }
}
