//! The XNU personality's processes: starting a Mach-O program with Poly's
//! own dyld, and its first BSD system calls (ADR 0237).
//!
//! [`prepare`] links the program and its libraries with `poly-dyld`
//! (reading them through the VFS), maps every segment, writes every fixup,
//! gives each image with thread-local variables its block for the main
//! thread, and maps Poly's start code (`poly_dyld::start`) with its data
//! block: the first thread runs the initializers, then `main`, then
//! libSystem's `exit`. A static program (`LC_UNIXTHREAD`, no
//! `LC_LOAD_DYLINKER`) starts at its own entry point instead. The stack is
//! `poly_dyld::stack`'s: the header address below `argc` when dyld runs,
//! `apple[0]` = `executable_path=<path>`.
//!
//! System calls go to the BSD layer of the personality
//! (`poly_personality_xnu::bsd`, ADR 0246) with this module's [`Thread`] as
//! its kernel: files on the process's descriptor table, mappings in its
//! `Memory`, sysctl values, signals and `posix_spawn` children in
//! [`XnuState`].
//!
//! arm64 programs run in the translator's runtime ([`arm64`], ADR 0257).
//! Segments are mapped file-backed and demand-paged through the page cache
//! (ADR 0265), reading only headers, load commands and `__LINKEDIT` export /
//! fixup metadata into kernel heap.

pub mod arm64;
mod net;

use crate::fs::cache::FileSource;
use crate::fs::poll::ThreadBlocker;
use crate::fs::{FileType, OpenFile};
use crate::process::{self, ExitStatus, Process, ThreadFlags};
use crate::sync::SpinLock;
use crate::user::memory::{Layout, Memory, MemoryError, PageSource, Placement, Prot};
use crate::user::{self, Entry, FileRef};
use crate::{fs, program, thread};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use poly_abi::{Outcome, RFLAGS_CF, SyscallRegs};
use poly_dyld::{Program, start};
use poly_personality_xnu::bsd::signal::{self, Signals};
use poly_personality_xnu::bsd::{self, BsdKernel, errno, file};
use poly_vfs::{At, Cred, OpenFlags, Whence};

/// The initial stack region.
const STACK_SIZE: u64 = 512 << 10;

/// A Mach-O program ready to start.
pub struct Loaded {
    pub memory: Arc<Memory>,
    pub entry: Entry,
    pub dyld: Option<DyldState>,
    pub boot_gs_base: u64,
}

/// Template metadata for one Mach-O image's thread-local storage (`__thread_data` + `__thread_bss`).
#[derive(Clone, Copy, Debug)]
pub struct TlvTemplate {
    pub template: u64,
    pub init_size: u64,
    pub size: u64,
}

/// Per-process dynamic loader state kept for runtime `dlopen` and per-thread TLV.
#[derive(Clone, Debug)]
pub struct DyldState {
    program: Program<VfsFile>,
    opts: poly_dyld::Options,
    tlv_thunk: u64,
    tlv_templates: Vec<TlvTemplate>,
}

/// An open VFS file handed to `poly_dyld`: serves random-access reads for
/// header/metadata parsing and page-by-page fixup walks, and retains its
/// [`FileSource`] so segments map file-backed without re-opening the file.
#[derive(Clone)]
pub(crate) struct VfsFile {
    source: Arc<FileSource>,
    len: u64,
    canonical: Option<String>,
}

impl core::fmt::Debug for VfsFile {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VfsFile").field("len", &self.len).field("canonical", &self.canonical).finish()
    }
}

impl VfsFile {
    pub(crate) fn page_source(&self) -> Arc<dyn PageSource> {
        Arc::clone(&self.source) as Arc<dyn PageSource>
    }
}

impl poly_dyld::File for VfsFile {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Option<usize> {
        self.source.read_at(offset, buf).ok()
    }

    fn canonical_path(&self) -> Option<&str> {
        self.canonical.as_deref()
    }
}

/// Files for the loader, opened through the VFS as the kernel.
pub(crate) struct VfsFiles;

impl poly_dyld::FileSystem for VfsFiles {
    type File = VfsFile;

    fn open(&mut self, path: &str) -> Option<VfsFile> {
        let vfs = fs::vfs();
        let ctx = vfs.root_context().ok()?;
        let file = vfs.open(&ctx, &Cred::root(), At::Cwd, path.as_bytes(), OpenFlags::RDONLY, 0).ok()?;
        if file.kind() != FileType::Regular {
            return None;
        }
        let len = file.node().attr().ok()?.size;
        let canonical = vfs.file_path(&ctx, &file).ok().and_then(|p| String::from_utf8(p).ok());
        let source = Arc::new(FileSource::of(&file).backed(false));
        Some(VfsFile { source, len, canonical })
    }
}

fn prot(read: bool, write: bool, exec: bool) -> Prot {
    let bits = u64::from(read) | u64::from(write) << 1 | u64::from(exec) << 2;
    Prot::from_bits(bits).expect("three bits")
}

fn page_up(x: u64) -> u64 {
    (x + 4095) & !4095
}

/// Link and map the Mach-O program at `path`; its first thread is not
/// started. Errors are dyld-style messages.
#[inline(never)]
pub fn prepare(path: &[u8], argv: &[&[u8]], envp: &[&[u8]]) -> Result<Box<Loaded>, String> {
    let path = core::str::from_utf8(path).map_err(|_| "the path is not UTF-8".to_string())?;
    let program = poly_dyld::link(&mut VfsFiles, path, &poly_dyld::Options::X86_64).map_err(|e| e.to_string())?;
    let memory = Memory::new(Layout::default()).map_err(|e| format!("no memory: {e:?}"))?;
    let all = 0..program.images.len();
    map_images_range(&memory, &program, all.clone())?;
    let mut failed = None;
    program
        .apply_fixups(&mut |addr, bytes| {
            if failed.is_none() && memory.write(addr, bytes).is_err() {
                failed = Some(addr);
            }
        })
        .map_err(|e| e.to_string())?;
    if let Some(addr) = failed {
        return Err(format!("a fixup at {addr:#x} is outside the mapped segments"));
    }

    let header = program.images[0].base;
    let mut tlv_templates = Vec::new();
    let (rip, with_header, tlv_thunk) = match (program.dynamic, program.entry) {
        (false, poly_dyld::Entry::Thread { pc, .. }) => (pc, false, 0),
        (_, entry) => {
            let code = map_start(&memory, &program, entry, &mut tlv_templates)?;
            (code, true, code + X86_64_TLV_PER_THREAD_OFFSET)
        }
    };
    protect_images_range(&memory, &program, all)?;

    // Allocate an initial 8 KiB TSD page for the main thread so `gs:[slot*8]`
    // works immediately from the very first initializer (before `pthread_init`
    // switches `GS_BASE` to `MAIN` and migrates slots 16..256).
    let boot_gs_base =
        memory.map_anonymous(Placement::Hint(0), 8192, Prot::RW).map_err(|e| format!("no boot tsd: {e:?}"))?;

    // The stack: the header address (when dyld runs), argc, argv, envp,
    // apple, the strings.
    let apple0 = format!("executable_path={}", program.images[0].path);
    let apple: [&[u8]; 1] = [apple0.as_bytes()];
    let layout = memory.layout();
    memory.setup_stack(STACK_SIZE, Prot::RW).map_err(|e| format!("no stack: {e:?}"))?;
    let (stack, _) = poly_dyld::stack::build(layout.stack_top, argv, envp, &apple, with_header.then_some(header))
        .ok_or("the arguments do not fit the stack")?;
    if stack.bytes.len() as u64 > STACK_SIZE / 2 {
        return Err("the arguments do not fit the stack".into());
    }
    memory.write(stack.sp, &stack.bytes).map_err(|_| "the stack cannot be written".to_string())?;
    let dyld = with_header.then_some(DyldState { program, opts: poly_dyld::Options::X86_64, tlv_thunk, tlv_templates });
    Ok(Box::new(Loaded {
        memory: Arc::new(memory),
        entry: Entry { rip, rsp: stack.sp, args: [0; 3] },
        dyld,
        boot_gs_base,
    }))
}

/// Map every segment of `program.images[range]` file-backed (demand-paged
/// through the page cache) with a demand-zero anonymous tail for any BSS pages
/// past `file_size`. Read-only segments (`__TEXT`, `__LINKEDIT`) receive their
/// final protection at once; writable and `SG_READ_ONLY` segments start `rw-`
/// for fixups.
fn map_images_range(memory: &Memory, program: &Program<VfsFile>, range: core::ops::Range<usize>) -> Result<(), String> {
    for im in &program.images[range] {
        let source = im.file.page_source();
        for s in &im.segments {
            let plan = s.plan(poly_vm::PAGE_SIZE);
            let p = prot(plan.load_prot.read, plan.load_prot.write, plan.load_prot.execute);
            if let Some(f) = plan.file {
                let window = FileRef::window(Arc::clone(&source), f.limit);
                memory
                    .map_file(Placement::FixedNoReplace(f.addr), f.len, p, window, f.offset)
                    .map_err(|e| format!("{}: segment {} at {:#x}: {e:?}", im.path, s.name, f.addr))?;
            }
            if let Some(z) = plan.zero {
                memory
                    .map_anonymous(Placement::FixedNoReplace(z.addr), z.len, p)
                    .map_err(|e| format!("{}: segment {} tail at {:#x}: {e:?}", im.path, s.name, z.addr))?;
            }
        }
    }
    Ok(())
}

fn protect_images_range(
    memory: &Memory,
    program: &Program<VfsFile>,
    range: core::ops::Range<usize>,
) -> Result<(), String> {
    for im in &program.images[range] {
        for s in &im.segments {
            let plan = s.plan(poly_vm::PAGE_SIZE);
            if plan.load_prot == plan.final_prot {
                continue;
            }
            let p = prot(plan.final_prot.read, plan.final_prot.write, plan.final_prot.execute);
            memory.protect(s.addr, s.mem_size, p).map_err(|e| format!("{}: {e:?}", im.path))?;
        }
    }
    Ok(())
}

/// Offset inside the executable start page where the per-thread x86_64 TLV
/// getter thunk sits (after `X86_64_START`, which is 169 bytes).
const X86_64_TLV_PER_THREAD_OFFSET: u64 = 0x100;

/// First reserved TSD slot index used for per-image TLV blocks (`16..256`).
const TLV_TSD_BASE: u64 = 16;

/// Per-thread x86_64 TLV thunk (`rdi = &tlv_descriptor { thunk, key, offset }`).
/// Reads `gs:[key * 8]`; on first access for the calling thread, invokes
/// `SYS_POLY_TLV_ALLOC` (`0x5000_0006`) to allocate & initialize a per-thread
/// copy of that image's TLV template and caches it in `gs:[key * 8]`.
/// Preserves every register except `rax` and `rflags`.
#[rustfmt::skip]
const X86_64_TLV_PER_THREAD: [u8; 67] = [
    0x48, 0x8b, 0x47, 0x08,                               // mov rax, [rdi + 8]
    0x65, 0x48, 0x8b, 0x04, 0xc5, 0x00, 0x00, 0x00, 0x00, // mov rax, gs:[rax*8 + 0]
    0x48, 0x85, 0xc0,                                     // test rax, rax
    0x74, 0x05,                                           // jz +5 (.alloc)
    0x48, 0x03, 0x47, 0x10,                               // add rax, [rdi + 16]
    0xc3,                                                 // ret
    // .alloc:
    0x51,                                                 // push rcx
    0x41, 0x53,                                           // push r11
    0x57,                                                 // push rdi
    0x52,                                                 // push rdx
    0x48, 0x8b, 0x7f, 0x08,                               // mov rdi, [rdi + 8]
    0xb8, 0x06, 0x00, 0x00, 0x50,                         // mov eax, 0x50000006 (SYS_POLY_TLV_ALLOC)
    0x0f, 0x05,                                           // syscall
    0x48, 0x8b, 0x54, 0x24, 0x08,                         // mov rdx, [rsp + 8] (saved rdi)
    0x48, 0x8b, 0x52, 0x08,                               // mov rdx, [rdx + 8] (key)
    0x65, 0x48, 0x89, 0x04, 0xd5, 0x00, 0x00, 0x00, 0x00, // mov gs:[rdx*8 + 0], rax
    0x5a,                                                 // pop rdx
    0x5f,                                                 // pop rdi
    0x41, 0x5b,                                           // pop r11
    0x59,                                                 // pop rcx
    0x48, 0x03, 0x47, 0x10,                               // add rax, [rdi + 16]
    0xc3,                                                 // ret
];

fn setup_tlv_range<F>(
    memory: &Memory,
    program: &Program<F>,
    range: core::ops::Range<usize>,
    thunk: u64,
    templates: &mut Vec<TlvTemplate>,
) -> Result<(), String> {
    for i in range {
        let im = &program.images[i];
        let Some(t) = &im.tlv else { continue };
        let key = TLV_TSD_BASE + templates.len() as u64;
        if key >= 256 {
            return Err(format!("{}: too many TLV images", im.path));
        }
        templates.push(TlvTemplate { template: t.template, init_size: t.init_size, size: page_up(t.size.max(1)) });
        let mut failed = false;
        program.tlv_writes(i, key, thunk, &mut |a, v| failed |= memory.write(a, &v.to_le_bytes()).is_err());
        if failed {
            return Err(format!("{}: thread-local descriptors cannot be written", im.path));
        }
    }
    Ok(())
}

/// Map the start code and its data block, and register the per-image TLV
/// templates; returns where the thread starts.
fn map_start<F>(
    memory: &Memory,
    program: &Program<F>,
    entry: poly_dyld::Entry,
    templates: &mut Vec<TlvTemplate>,
) -> Result<u64, String> {
    let (target, mode) = match entry {
        poly_dyld::Entry::Main { addr, .. } => (addr, start::Mode::CallMain),
        poly_dyld::Entry::Thread { pc, .. } => (pc, start::Mode::Jump),
    };
    let data = start::StartData {
        entry: target,
        mode,
        exit: program.exit_function().map_err(|e| e.to_string())?.unwrap_or(0),
        initializers: program.initializers(),
        images: program
            .images
            .iter()
            .map(|im| start::ImageInfo { header: im.base, slide: im.slide, path: im.path.clone() })
            .collect(),
    }
    .to_bytes();
    let len = start::DATA_OFFSET + page_up(data.len() as u64);
    let code = memory.map_anonymous(Placement::Hint(0), len, Prot::RW).map_err(|e| format!("no memory: {e:?}"))?;
    let w = |at: u64, bytes: &[u8]| memory.write(at, bytes).map_err(|_| "the start code cannot be written".to_string());
    w(code, &start::X86_64_START)?;
    w(code + X86_64_TLV_PER_THREAD_OFFSET, &X86_64_TLV_PER_THREAD)?;
    w(code + start::DATA_OFFSET, &data)?;
    memory.protect(code, start::DATA_OFFSET, Prot::from_bits(0x5).expect("r-x")).map_err(|e| format!("{e:?}"))?;
    memory.protect(code + start::DATA_OFFSET, len - start::DATA_OFFSET, Prot::READ).map_err(|e| format!("{e:?}"))?;

    // Thread-local variables: register each image's template and assign a TSD
    // key so every thread gets its own isolated TLV block on first access.
    setup_tlv_range(memory, program, 0..program.images.len(), code + X86_64_TLV_PER_THREAD_OFFSET, templates)?;
    Ok(code)
}

const RECENT_SYSCALL_CAP: usize = 64;

/// Compact 64-entry ring buffer of recent XNU syscalls for fault diagnostics.
#[derive(Clone, Debug, Default)]
pub struct RecentSyscalls {
    entries: alloc::vec::Vec<(u64, u64, u64, u64, u64, bool)>,
    next: usize,
    count: usize,
}

impl RecentSyscalls {
    fn push(&mut self, call: u64, a0: u64, a1: u64, a2: u64, ret: u64, err: bool) {
        if self.entries.len() < RECENT_SYSCALL_CAP {
            self.entries.resize(RECENT_SYSCALL_CAP, (0, 0, 0, 0, 0, false));
        }
        self.entries[self.next] = (call, a0, a1, a2, ret, err);
        self.next = (self.next + 1) % self.entries.len();
        if self.count < self.entries.len() {
            self.count += 1;
        }
    }
}

/// Registered kevent entry inside an XNU `kqueue`.
#[derive(Debug, Clone)]
pub struct KeventEntry {
    pub ident: u64,
    pub filter: i16,
    pub flags: u16,
    pub fflags: u32,
    pub data: i64,
    pub udata: u64,
    pub ext: [u64; 2],
    pub enabled: bool,
    pub triggered: bool,
    pub deadline_ns: Option<u64>,
}

/// Per-kqueue state stored in [`XnuState::kqueues`].
#[derive(Debug, Default)]
pub struct KqueueState {
    pub events: alloc::vec::Vec<KeventEntry>,
    pub waiters: alloc::vec::Vec<Arc<ThreadFlags>>,
}

/// The per-process state of the XNU personality: signals and the children
/// `posix_spawn` started that were not waited for yet.
#[derive(Debug)]
pub struct XnuState {
    pub signals: SpinLock<Signals>,
    pub children: SpinLock<BTreeMap<u32, Arc<Process>>>,
    /// The process group: 0 for the process's own pid (a group of its own).
    pub pgid: core::sync::atomic::AtomicU32,
    /// Ranges minherit gave `VM_INHERIT_NONE`: left out of a fork child.
    pub no_inherit: SpinLock<alloc::vec::Vec<(u64, u64)>>,
    /// The user and group the process runs as; `None`: root.
    pub ids: SpinLock<Option<(u32, u32)>>,
    /// Dynamic loader state (loaded images, next library address, TLV thunk)
    /// for runtime `dlopen`.
    pub dyld: crate::sync::Mutex<Option<DyldState>>,
    /// Recent syscalls ring buffer for post-mortem fault diagnostics.
    pub recent: SpinLock<RecentSyscalls>,
    /// Registered userspace flight-recorder ring buffer addresses (one per dylib).
    pub trace_rings: SpinLock<alloc::vec::Vec<u64>>,
    /// Open kqueue descriptors keyed by fd number.
    pub kqueues: SpinLock<BTreeMap<i32, KqueueState>>,
}

impl XnuState {
    /// minherit's inheritance for `[start, end)`: NONE is recorded, other
    /// values clear it.
    pub fn set_inherit(&self, start: u64, end: u64, none: bool) {
        let mut r = self.no_inherit.lock();
        forget_range(&mut r, start, end);
        if none {
            r.push((start, end));
        }
    }

    /// The range is unmapped: what minherit said of it goes.
    pub fn unmapped(&self, start: u64, end: u64) {
        forget_range(&mut self.no_inherit.lock(), start, end);
    }
}

fn forget_range(r: &mut alloc::vec::Vec<(u64, u64)>, start: u64, end: u64) {
    let old = core::mem::take(r);
    for (s, e) in old {
        if s < start {
            r.push((s, e.min(start)));
        }
        if e > end {
            r.push((s.max(end), e));
        }
    }
}

impl Default for XnuState {
    fn default() -> Self {
        XnuState {
            signals: SpinLock::new(Signals::default()),
            children: SpinLock::new(BTreeMap::new()),
            pgid: core::sync::atomic::AtomicU32::new(0),
            no_inherit: SpinLock::new(alloc::vec::Vec::new()),
            ids: SpinLock::new(None),
            dyld: crate::sync::Mutex::new(None),
            recent: SpinLock::new(RecentSyscalls::default()),
            trace_rings: SpinLock::new(alloc::vec::Vec::new()),
            kqueues: SpinLock::new(BTreeMap::new()),
        }
    }
}

/// The process group of `p` (its pid unless it joined another).
pub fn pgid_of(p: &Process) -> u32 {
    match p.xnu.as_ref().map(|s| s.pgid.load(core::sync::atomic::Ordering::SeqCst)) {
        Some(0) | None => p.pid,
        Some(g) => g,
    }
}

/// A system call of an XNU process: the BSD layer first, then the "not
/// implemented" answers (the Mach core's table joins here, ADR 0238).
pub fn syscall(process: &Process, regs: &mut SyscallRegs) -> Outcome {
    let Some(flags) = user::current_flags() else {
        return <poly_personality_xnu::Xnu as poly_abi::SyscallDispatch>::dispatch(regs);
    };
    let Some(state) = process.xnu.as_ref() else {
        return <poly_personality_xnu::Xnu as poly_abi::SyscallDispatch>::dispatch(regs);
    };
    let call_in = regs.rax;
    let a0 = regs.rdi;
    let a1 = regs.rsi;
    let a2 = regs.rdx;
    let outcome = if regs.rax == start::SYS_POLY_DLOPEN {
        poly_dlopen_syscall(state, regs)
    } else if regs.rax == SYS_POLY_VM_REGION {
        poly_vm_region_syscall(regs)
    } else if regs.rax == SYS_POLY_SET_TRACE_RING {
        poly_set_trace_ring_syscall(state, regs)
    } else if regs.rax == SYS_POLY_THREAD_SPAWN {
        poly_thread_spawn_syscall(regs)
    } else if regs.rax == SYS_POLY_THREAD_EXIT {
        user::exit(0)
    } else if regs.rax == SYS_POLY_TLV_ALLOC {
        poly_tlv_alloc_syscall(state, regs)
    } else if regs.rax == SYS_MDEP_SET_CTHREAD_SELF64 {
        mdep_set_cthread_self64(regs)
    } else if regs.rax == SYS_BSD_KQUEUE {
        bsd_kqueue_syscall(process, state, regs)
    } else if regs.rax == SYS_BSD_KEVENT || regs.rax == SYS_BSD_KEVENT64 || regs.rax == SYS_BSD_KEVENT_QOS {
        bsd_kevent_syscall(process, state, &flags, regs)
    } else if regs.rax == SYS_BSD_ACCESS {
        bsd_access_syscall(process, regs)
    } else if regs.rax == SYS_BSD_DUP {
        bsd_dup_syscall(process, regs)
    } else if regs.rax == SYS_BSD_FLOCK {
        bsd_flock_syscall(process, regs)
    } else if regs.rax == SYS_BSD_GETRLIMIT {
        bsd_getrlimit_syscall(regs)
    } else if regs.rax == SYS_BSD_SETRLIMIT || regs.rax == SYS_BSD_MAC_SYSCALL {
        regs.rax = 0;
        regs.rflags &= !RFLAGS_CF;
        Outcome::Handled
    } else if let Some(out) = net::try_dispatch(process, &flags, regs) {
        out
    } else if let Some(out) = bsd_extra_dispatch(process, state, &flags, regs) {
        out
    } else {
        match bsd::dispatch_with(&mut Thread { process, state, flags: Arc::clone(&flags) }, regs) {
            Some(outcome) => outcome,
            // Not a call of the BSD layer (the registers are untouched): the
            // Mach core's (ADR 0238).
            None => {
                let tid = user::current_tid().unwrap_or(0);
                let out =
                    poly_personality_xnu::dispatch_with(&mut crate::xnu_mach::MachThread { process, flags, tid }, regs);
                // If `mach_msg_trap` sent a message, wake any threads parked in
                // `kqueue` waiting on `EVFILT_MACHPORT`.
                if call_in == 0x0100_001f && (a1 & u64::from(poly_mach::consts::msg::MACH_SEND_MSG) != 0) {
                    wake_kqueue_waiters(state);
                }
                out
            }
        }
    };
    if call_in == (0x0200_0000 | 274) && (regs.rflags & RFLAGS_CF != 0) && regs.rax == u64::from(errno::ENOENT) {
        let len = (a1 as usize).min(96);
        let mut buf = [0u8; 96];
        if user::copy_from_user(&mut buf[..len], a0).is_ok()
            && let Ok(name) = core::str::from_utf8(&buf[..len])
        {
            crate::kprintln!("xnu: sysctlbyname ENOENT: {name:?}");
        }
    }
    state.recent.lock().push(call_in, a0, a1, a2, regs.rax, regs.rflags & RFLAGS_CF != 0);
    outcome
}

struct Thread<'a> {
    process: &'a Process,
    state: &'a XnuState,
    flags: Arc<ThreadFlags>,
}

/// A VFS (Linux-numbered) errno as Darwin's.
fn de(e: poly_vfs::Errno) -> u32 {
    errno::from_linux(e as u32)
}

fn mem_err(e: MemoryError) -> u32 {
    errno::from_linux(e.linux_errno() as u32)
}

/// Darwin's `AT_FDCWD` (-2) as the kernel's.
fn at(dirfd: i32) -> i32 {
    if dirfd == file::AT_FDCWD { fs::AT_FDCWD } else { dirfd }
}

fn darwin_stat(st: &poly_vfs::Stat) -> file::Stat {
    let dev = |d: poly_vfs::DeviceId| (d.major << 24) | (d.minor & 0xff_ffff);
    let t = |t: poly_vfs::Timespec| (t.sec, i64::from(t.nsec));
    file::Stat {
        dev: dev(st.dev),
        ino: st.ino,
        mode: st.mode,
        nlink: st.nlink,
        uid: st.uid,
        gid: st.gid,
        rdev: dev(st.rdev),
        size: st.size,
        blocks: st.blocks,
        blksize: st.blksize,
        times: [t(st.atime), t(st.mtime), t(st.ctime), t(st.ctime)],
    }
}

impl Thread<'_> {
    fn blocker(&self) -> ThreadBlocker<'_> {
        ThreadBlocker::new(self.process, Arc::clone(&self.flags))
    }

    fn memory(&self) -> Result<Arc<Memory>, u32> {
        user::current_memory().ok_or(errno::ENOMEM)
    }

    /// Whether the process is an arm64 program (run by the translator).
    fn arm64(&self) -> bool {
        matches!(self.process.format, poly_binfmt::Format::MachO { arch: poly_binfmt::Arch::Aarch64, .. })
    }
}

impl BsdKernel for Thread<'_> {
    fn copy_in(&self, addr: u64, buf: &mut [u8]) -> Result<(), ()> {
        if buf.is_empty() {
            return Ok(());
        }
        user::copy_from_user(buf, addr).map_err(|_| ())
    }

    fn copy_out(&mut self, addr: u64, buf: &[u8]) -> Result<(), ()> {
        if buf.is_empty() {
            return Ok(());
        }
        user::copy_to_user(addr, buf).map_err(|_| ())
    }

    fn exit(&mut self, status: u8) {
        crate::xnu_mach::task_ended(self.process.pid);
        let status = self.process.group_exit(ExitStatus::Exited(status));
        let _ = user::request_exit(status);
    }

    fn write(&mut self, fd: i32, buf: &[u8], offset: Option<u64>) -> Result<usize, u32> {
        let file = self.process.files.file(fd).map_err(de)?;
        self.process.files.before_write(&file, buf.len()).map_err(de)?;
        match offset {
            Some(o) => file.write_at(o, buf).map_err(de),
            None => {
                let mut blocker = self.blocker();
                file.write_wait(buf, &mut blocker).map_err(de)
            }
        }
    }

    fn read(&mut self, fd: i32, buf: &mut [u8], offset: Option<u64>) -> Result<usize, u32> {
        let file = self.process.files.file(fd).map_err(de)?;
        if !file.readable() {
            return Err(errno::EBADF);
        }
        if file.kind() == FileType::Directory {
            return Err(errno::EISDIR);
        }
        match offset {
            Some(o) => file.read_at(o, buf).map_err(de),
            None => {
                let mut blocker = self.blocker();
                file.read_wait(buf, &mut blocker).map_err(de)
            }
        }
    }

    fn open(&mut self, dirfd: i32, path: &[u8], how: &file::OpenHow) -> Result<i32, u32> {
        let mut flags = match how.access {
            file::Access::Read => OpenFlags::RDONLY,
            file::Access::Write => OpenFlags::WRONLY,
            file::Access::ReadWrite => OpenFlags::RDWR,
        };
        for (on, f) in [
            (how.create, OpenFlags::CREAT),
            (how.truncate, OpenFlags::TRUNC),
            (how.exclusive, OpenFlags::EXCL),
            (how.append, OpenFlags::APPEND),
            (how.nonblock, OpenFlags::NONBLOCK),
            (how.directory, OpenFlags::DIRECTORY),
            (how.nofollow, OpenFlags::NOFOLLOW),
            (how.cloexec, OpenFlags::CLOEXEC),
            (how.noctty, OpenFlags::NOCTTY),
        ] {
            if on {
                flags = flags | f;
            }
        }
        self.process.files.openat(at(dirfd), path, flags, how.mode).map_err(de)
    }

    fn close(&mut self, fd: i32) -> Result<(), u32> {
        self.state.kqueues.lock().remove(&fd);
        self.process.files.close(fd).map_err(de)
    }

    fn lseek(&mut self, fd: i32, offset: i64, whence: u32) -> Result<u64, u32> {
        let whence = match whence {
            0 => Whence::Set,
            1 => Whence::Cur,
            _ => Whence::End,
        };
        self.process.files.lseek(fd, offset, whence).map_err(de)
    }

    fn stat(&mut self, of: bsd::StatOf<'_>) -> Result<file::Stat, u32> {
        let st = match of {
            bsd::StatOf::Fd(fd) => self.process.files.fstat(fd),
            bsd::StatOf::Path { dirfd, path, follow } => self.process.files.statat(at(dirfd), path, follow),
        };
        st.map(|s| darwin_stat(&s)).map_err(de)
    }

    fn read_dir(&mut self, fd: i32, emit: &mut dyn FnMut(&file::DirEntry<'_>) -> bool) -> Result<(), u32> {
        self.process
            .files
            .getdents(fd, &mut |e| {
                // Darwin's d_type values are Linux's (S_IFMT >> 12).
                emit(&file::DirEntry { ino: e.ino, kind: e.kind.dirent_type(), name: e.name })
            })
            .map(|_| ())
            .map_err(de)
    }

    fn dup(&mut self, fd: i32, min: i32, cloexec: bool) -> Result<i32, u32> {
        self.process.files.dup_from(fd, min, cloexec).map_err(de)
    }

    fn dup2(&mut self, old: i32, new: i32) -> Result<i32, u32> {
        self.process.files.dup2(old, new).map_err(de)
    }

    fn cloexec(&self, fd: i32) -> Result<bool, u32> {
        self.process.files.cloexec(fd).map_err(de)
    }

    fn set_cloexec(&mut self, fd: i32, on: bool) -> Result<(), u32> {
        self.process.files.set_cloexec(fd, on).map_err(de)
    }

    fn status(&self, fd: i32) -> Result<file::Status, u32> {
        let f = self.process.files.file(fd).map_err(de)?;
        let flags = f.flags();
        let access = match (f.readable(), f.writable()) {
            (true, true) => file::Access::ReadWrite,
            (false, true) => file::Access::Write,
            _ => file::Access::Read,
        };
        Ok(file::Status {
            access,
            append: flags.contains(OpenFlags::APPEND),
            nonblock: flags.contains(OpenFlags::NONBLOCK),
        })
    }

    fn set_status(&mut self, fd: i32, append: bool, nonblock: bool) -> Result<(), u32> {
        let files = &self.process.files;
        let mut flags = files.status_flags(fd).map_err(de)?;
        for (on, f) in [(append, OpenFlags::APPEND), (nonblock, OpenFlags::NONBLOCK)] {
            flags = if on { flags | f } else { flags.without(f) };
        }
        files.set_status_flags(fd, flags).map_err(de)
    }

    fn path_of(&self, fd: i32) -> Result<Vec<u8>, u32> {
        let file = self.process.files.file(fd).map_err(de)?;
        let ctx = self.process.files.context();
        fs::vfs().file_path(&ctx, &file).map_err(de)
    }

    fn chdir(&mut self, path: &[u8]) -> Result<(), u32> {
        self.process.files.chdir(path).map_err(de)
    }

    fn fchdir(&mut self, fd: i32) -> Result<(), u32> {
        self.process.files.fchdir(fd).map_err(de)
    }

    fn pipe(&mut self) -> Result<(i32, i32), u32> {
        let (r, w) = poly_vfs::pipe::Pipe::pair(false);
        let files = &self.process.files;
        let node = fs::vfs().anon_node(FileType::Fifo, 0o660, &files.cred()).map_err(de)?;
        let read = Arc::new(OpenFile::on_object(node.clone(), Arc::new(r), OpenFlags::RDONLY));
        let write = Arc::new(OpenFile::on_object(node, Arc::new(w), OpenFlags::WRONLY));
        let rfd = files.install(read, false).map_err(de)?;
        match files.install(write, false) {
            Ok(wfd) => Ok((rfd, wfd)),
            Err(e) => {
                let _ = files.close(rfd);
                Err(de(e))
            }
        }
    }

    fn mmap(&mut self, r: &bsd::MapRequest) -> Result<u64, u32> {
        let memory = self.memory()?;
        let mut tail = None;
        let prot = Prot::from_bits(u64::from(r.prot)).ok_or(errno::EINVAL)?;
        let req = match r.file {
            None if r.shared => {
                let object = FileRef::new(Arc::new(user::AnonShared::new(r.len)));
                poly_vm::MapRequest::file(r.len, prot, object, 0, true)
            }
            None => poly_vm::MapRequest::anonymous(r.len, prot),
            Some((fd, offset)) => {
                let file = self.process.files.file(fd).map_err(|_| errno::EBADF)?;
                if file.kind() == FileType::CharDevice || file.object().is_some() {
                    return Err(errno::ENODEV);
                }
                if file.kind() != FileType::Regular {
                    return Err(errno::EACCES);
                }
                let source = FileSource::of(&file).backed(r.shared && r.prot & 2 != 0);
                let eof = file.node().attr().map(|a| a.size).unwrap_or(0);
                tail = Some((offset, eof));
                poly_vm::MapRequest::file(r.len, prot, FileRef::new(Arc::new(source)), offset, r.shared)
            }
        };
        let placement = if r.fixed { Placement::Fixed(r.addr) } else { Placement::Hint(r.addr) };
        let addr = memory.map(req.at(placement)).map_err(mem_err)?;
        // An arm64 program's pages are 16 KiB (ADR 0257): the bytes past the
        // end of the file up to the end of its last 16 KiB page read as zero,
        // as on its Mac, where Poly's 4 KiB file pages would be SIGBUS. Those
        // 4 KiB pages become zero-filled memory.
        if let Some((offset, eof)) = tail
            && self.arm64()
        {
            const SMALL: u64 = 4096;
            const LARGE: u64 = 16384;
            let in_file = eof.saturating_sub(offset);
            let start = addr + in_file.div_ceil(SMALL) * SMALL;
            let end = (addr + in_file.div_ceil(LARGE) * LARGE).min(addr + r.len.div_ceil(SMALL) * SMALL);
            if start < end {
                let _ = memory.map_anonymous(Placement::Fixed(start), end - start, prot);
            }
        }
        Ok(addr)
    }

    fn munmap(&mut self, addr: u64, len: u64) -> Result<(), u32> {
        self.memory()?.unmap(addr, len).map_err(mem_err)?;
        self.state.unmapped(addr, addr.saturating_add(len));
        Ok(())
    }

    fn page_size(&self) -> u64 {
        4096
    }

    fn pid(&self) -> u32 {
        self.process.pid
    }

    fn ppid(&self) -> u32 {
        // A process without a parent of its own is launchd's (pid 1), as
        // on macOS; pid 1 itself has none.
        match self.process.ppid {
            0 if self.process.pid != 1 => 1,
            p => p,
        }
    }

    fn thread_id(&self) -> u64 {
        u64::from(user::current_tid().unwrap_or(self.process.pid))
    }

    fn ids(&self) -> (u32, u32) {
        let c = self.process.files.cred();
        (c.uid, c.gid)
    }

    fn process_exists(&self, pid: u32) -> bool {
        // A child that ended exists until it is waited for (the wait4 sheet:
        // kill(pid, 0) works on a zombie).
        process::find(pid).is_some_and(|p| !p.has_ended()) || self.is_zombie_child(pid)
    }

    fn random(&mut self, buf: &mut [u8]) {
        crate::random::fill(buf);
    }

    fn wall_clock_ns(&self) -> u64 {
        crate::time::realtime_ns()
    }

    fn system(&self) -> bsd::sysctl::System {
        use poly_procfs::ProcSource;
        let s = fs::proc::KernelProc::default().system();
        let boot = crate::time::realtime_offset_ns();
        // An arm64 program (through the translator, ADR 0257) sees an arm64
        // Mac: 16 KiB pages, arm64, not translated.
        let arm64 = matches!(self.process.format, poly_binfmt::Format::MachO { arch: poly_binfmt::Arch::Aarch64, .. });
        bsd::sysctl::System {
            ncpu: crate::smp::cpus_online() as u32,
            memsize: s.mem_total,
            page_size: if arm64 { 16384 } else { 4096 },
            hostname: "poly".into(),
            boottime: ((boot / 1_000_000_000) as i64, ((boot % 1_000_000_000) / 1000) as i64),
            machine: if arm64 { "arm64" } else { "x86_64" },
            translated: false,
        }
    }

    fn with_signals(&mut self, f: &mut dyn FnMut(&mut Signals)) {
        f(&mut self.state.signals.lock());
    }

    fn exit_signal(&mut self, sig: u32) {
        crate::xnu_mach::task_ended(self.process.pid);
        let status = self.process.group_exit(ExitStatus::Signaled { signal: sig, core: false });
        let _ = user::request_exit(status);
    }

    fn kill(&mut self, pid: u32, sig: u32) -> Result<(), u32> {
        if self.is_zombie_child(pid) {
            // A zombie takes the signal and nothing happens.
            return Ok(());
        }
        let target = process::find(pid).filter(|p| !p.has_ended()).ok_or(errno::ESRCH)?;
        let Some(state) = target.xnu.as_ref() else {
            // A process of another personality: the signals both name the
            // same way end it as killed by that signal.
            if matches!(sig, signal::SIGHUP | signal::SIGINT | signal::SIGKILL | signal::SIGTERM) {
                target.group_exit(ExitStatus::Signaled { signal: sig, core: false });
            }
            return Ok(());
        };
        let d = state.signals.lock().deliver(sig);
        if d == signal::Disposition::Terminate {
            target.group_exit(ExitStatus::Signaled { signal: sig, core: false });
        }
        Ok(())
    }

    fn spawn(&mut self, path: &[u8], argv: &[Vec<u8>], envp: &[Vec<u8>]) -> Result<u32, u32> {
        let prepared = prepare_child_deep(path, argv, envp, self.process).map_err(|e| match e {
            program::ExecPathError::Open(e) => de(e),
            program::ExecPathError::Unsupported(_) => errno::ENOEXEC,
            program::ExecPathError::Exec(e) => errno::from_linux(e.linux_errno() as u32),
        })?;
        let child = Arc::clone(prepared.process());
        // What an exec keeps: descriptors without close-on-exec, the mask
        // and ignored signals (the posix_spawn sheet).
        for (fd, _, _) in child.files.fd_list() {
            let _ = child.files.close(fd);
        }
        for (fd, file, cloexec) in self.process.files.fd_list() {
            if cloexec {
                continue;
            }
            let at = child.files.install(file, false).map_err(de)?;
            if at != fd {
                child.files.dup2(at, fd).map_err(de)?;
                let _ = child.files.close(at);
            }
        }
        if let Some(cs) = child.xnu.as_ref() {
            *cs.signals.lock() = self.state.signals.lock().for_exec();
            *cs.ids.lock() = *self.state.ids.lock();
        }
        let child = prepared.start().map_err(|_| errno::ENOEXEC)?;
        let pid = child.pid;
        self.state.children.lock().insert(pid, child);
        Ok(pid)
    }

    fn wait(&mut self, pid: i32, nohang: bool) -> Result<Option<(u32, bsd::ChildStatus)>, u32> {
        self.wait_child(pid, nohang, true)
    }

    fn wait_for(&mut self, pid: i32, nohang: bool, reap: bool) -> Result<Option<(u32, bsd::ChildStatus)>, u32> {
        self.wait_child(pid, nohang, reap)
    }

    fn mkdir(&mut self, dirfd: i32, path: &[u8], mode: u16) -> Result<(), u32> {
        self.process.files.mkdirat(at(dirfd), path, mode).map_err(de)
    }

    fn unlink(&mut self, dirfd: i32, path: &[u8], dir: bool) -> Result<(), u32> {
        let flags = if dir { fs::AT_REMOVEDIR } else { 0 };
        self.process.files.unlinkat(at(dirfd), path, flags).map_err(de)
    }

    fn link(&mut self, fd1: i32, old: &[u8], fd2: i32, new: &[u8], follow: bool) -> Result<(), u32> {
        self.process.files.linkat(at(fd1), old, at(fd2), Ok(new), follow).map_err(de)
    }

    fn symlink(&mut self, target: &[u8], dirfd: i32, path: &[u8]) -> Result<(), u32> {
        self.process.files.symlinkat(target, at(dirfd), path).map_err(de)
    }

    fn readlink(&mut self, dirfd: i32, path: &[u8]) -> Result<alloc::vec::Vec<u8>, u32> {
        self.process.files.readlinkat(at(dirfd), path).map_err(de)
    }

    fn rename(&mut self, fd1: i32, old: &[u8], fd2: i32, new: &[u8], how: bsd::path::RenameHow) -> Result<(), u32> {
        let flags = poly_vfs::RenameFlags { noreplace: how.excl, exchange: how.swap };
        self.process.files.renameat(at(fd1), old, at(fd2), Ok(new), flags).map_err(de)
    }

    fn chmod(&mut self, target: bsd::path::Target<'_>, mode: u16) -> Result<(), u32> {
        match target {
            bsd::path::Target::Fd(fd) => self.process.files.fchmod(fd, mode),
            bsd::path::Target::Path { path, follow } => self.process.files.fchmodat2(fs::AT_FDCWD, path, mode, follow),
        }
        .map_err(de)
    }

    fn chmod_at(&mut self, dirfd: i32, path: &[u8], mode: u16, follow: bool) -> Result<(), u32> {
        self.process.files.fchmodat2(at(dirfd), path, mode, follow).map_err(de)
    }

    fn umask(&mut self, mask: u16) -> u16 {
        self.process.files.umask(mask)
    }

    fn mknod(&mut self, path: &[u8], mode: u32, dev: u32) -> Result<(), u32> {
        let kind = match mode & 0o170000 {
            0o010000 => poly_vfs::FileType::Fifo,
            0o020000 => poly_vfs::FileType::CharDevice,
            0o060000 => poly_vfs::FileType::BlockDevice,
            0o140000 => poly_vfs::FileType::Socket,
            0 | 0o100000 => poly_vfs::FileType::Regular,
            _ => return Err(errno::EINVAL),
        };
        // Darwin's dev_t: major in the top 8 bits, minor in the low 24.
        let rdev = poly_vfs::DeviceId::new(dev >> 24, dev & 0xff_ffff);
        // Device nodes need the superuser (EPERM otherwise).
        let may = self.process.files.cred().uid == 0;
        self.process.files.mknodat(fs::AT_FDCWD, path, kind, (mode & 0o7777) as u16, rdev, may).map_err(de)
    }

    fn truncate(&mut self, target: bsd::path::Target<'_>, len: u64) -> Result<(), u32> {
        match target {
            bsd::path::Target::Fd(fd) => self.process.files.ftruncate(fd, len),
            bsd::path::Target::Path { path, .. } => self.process.files.truncate(path, len),
        }
        .map_err(de)
    }

    fn xattr(&mut self, target: bsd::path::Target<'_>, op: bsd::path::XattrOp<'_>) -> Result<alloc::vec::Vec<u8>, u32> {
        use bsd::path::XattrOp;
        let files = &self.process.files;
        let node = match target {
            bsd::path::Target::Fd(fd) => {
                let file = files.file(fd).map_err(de)?;
                // Pipes and sockets carry no attributes (the fgetxattr sheet).
                if matches!(file.node().kind(), Ok(poly_vfs::FileType::Fifo | poly_vfs::FileType::Socket)) {
                    return Err(errno::EINVAL);
                }
                file.node().clone()
            }
            bsd::path::Target::Path { path, follow } => files.lookupat(fs::AT_FDCWD, path, follow).map_err(de)?,
        };
        let cred = files.cred();
        // A missing attribute: ENOATTR (93), the VFS's ENODATA.
        let e = |err: poly_vfs::Errno| if err == poly_vfs::Errno::ENODATA { bsd::path::ENOATTR } else { de(err) };
        match op {
            XattrOp::Get { name } => node.getxattr(&cred, name).map_err(e),
            XattrOp::List => node.listxattr(&cred).map_err(e),
            XattrOp::Set { name, value, create, replace } => {
                // XATTR_CREATE / XATTR_REPLACE as the VFS's Linux flags.
                let flags = u32::from(create) | (u32::from(replace) << 1);
                node.setxattr(&cred, name, value, flags).map(|()| alloc::vec::Vec::new()).map_err(e)
            }
            XattrOp::Remove { name } => node.removexattr(&cred, name).map(|()| alloc::vec::Vec::new()).map_err(e),
        }
    }

    fn bytes_readable(&mut self, fd: i32) -> Result<Option<usize>, u32> {
        Ok(self.process.files.file(fd).map_err(de)?.bytes_readable())
    }

    fn pgid(&self, pid: u32) -> Result<u32, u32> {
        if pid == 0 || pid == self.process.pid {
            return Ok(pgid_of(self.process));
        }
        let p = process::find(pid).ok_or(errno::ESRCH)?;
        Ok(pgid_of(&p))
    }

    fn set_pgid(&mut self, pid: u32, pgid: u32) -> Result<(), u32> {
        let target = if pid == 0 || pid == self.process.pid {
            None
        } else {
            Some(self.state.children.lock().get(&pid).cloned().ok_or(errno::ESRCH)?)
        };
        let p: &Process = target.as_deref().unwrap_or(self.process);
        let g = if pgid == 0 { p.pid } else { pgid };
        let state = p.xnu.as_ref().ok_or(errno::ESRCH)?;
        state.pgid.store(if g == p.pid { 0 } else { g }, core::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    fn fork(&mut self) -> Result<u32, u32> {
        let memory = self.memory()?;
        let child_memory = memory.fork().map_err(|_| errno::ENOMEM)?;
        // minherit(VM_INHERIT_NONE): those ranges are not in the child.
        for (start, end) in self.state.no_inherit.lock().clone() {
            let _ = child_memory.unmap(start, end - start);
        }
        let child_memory = Arc::new(child_memory);
        let pid = process::alloc_pid();
        let files = self.process.files.clone_for(false, false);
        let child = Process::new_xnu_child(pid, self.process.pid, self.process.format, self.process.traced, files);
        if let Some(cs) = child.xnu.as_ref() {
            // The handlers and the mask, no pending signals (the fork sheet).
            let mut signals = *self.state.signals.lock();
            signals.pending = 0;
            *cs.signals.lock() = signals;
            cs.pgid.store(pgid_of(self.process), core::sync::atomic::Ordering::SeqCst);
            *cs.ids.lock() = *self.state.ids.lock();
            *cs.dyld.lock() = self.state.dyld.lock().clone();
        }
        // The child returns from the call with its own pid, 1 in rdx and
        // the carry clear.
        let mut regs = user::registers();
        regs.rax = u64::from(pid);
        regs.rdx = 1;
        regs.rflags &= !RFLAGS_CF;
        let (fpu, _) = user::fpu_image().ok_or(errno::ENOMEM)?;
        let hook = user::current_hook().unwrap_or(user::DEFAULT_HOOK);
        let child = Arc::new(child);
        let started = user::spawn_child(
            Arc::clone(&child),
            child_memory,
            &regs,
            &fpu,
            user::fs_base(),
            user::gs_base(),
            hook,
            None,
        );
        let (id, _) = started.map_err(|_| errno::EAGAIN)?;
        let _ = thread::detach(id);
        self.state.children.lock().insert(pid, child);
        Ok(pid)
    }

    fn execve(&mut self, path: &[u8], argv: &[Vec<u8>], envp: &[Vec<u8>]) -> Result<(), u32> {
        let prepared = prepare_child_deep(path, argv, envp, self.process).map_err(exec_errno)?;
        let program::Prepared::Xnu { loaded, .. } = prepared else {
            // A program of another personality: not from a Mach-O process yet.
            return Err(errno::ENOEXEC);
        };
        // The point of no return: the new program's memory and registers.
        let _old = user::replace_memory(loaded.memory);
        let _ = user::set_gs_base(loaded.boot_gs_base);
        *self.state.dyld.lock() = loaded.dyld;
        self.state.trace_rings.lock().clear();
        self.state.kqueues.lock().clear();
        *self.state.recent.lock() = RecentSyscalls::default();
        let mut regs = user::registers();
        regs.rip = loaded.entry.rip;
        regs.rsp = loaded.entry.rsp;
        (regs.rdi, regs.rsi, regs.rdx) = (loaded.entry.args[0], loaded.entry.args[1], loaded.entry.args[2]);
        (regs.rax, regs.rbx, regs.rcx, regs.rbp) = (0, 0, 0, 0);
        (regs.r8, regs.r9, regs.r10, regs.r11, regs.r12, regs.r13, regs.r14, regs.r15) = (0, 0, 0, 0, 0, 0, 0, 0);
        regs.rflags = 0x202;
        let _ = user::set_registers(&regs);
        // Close-on-exec descriptors close; handlers go back to the default
        // (the ignored signals and the mask stay).
        for (fd, _, cloexec) in self.process.files.fd_list() {
            if cloexec {
                let _ = self.process.files.close(fd);
            }
        }
        let reset = self.state.signals.lock().for_exec();
        *self.state.signals.lock() = reset;
        Ok(())
    }
}

/// What a failed program load is as a Darwin errno.
fn exec_errno(e: program::ExecPathError) -> u32 {
    match e {
        program::ExecPathError::Open(e) => de(e),
        program::ExecPathError::Unsupported(_) => errno::ENOEXEC,
        program::ExecPathError::Exec(e) => errno::from_linux(e.linux_errno() as u32),
    }
}

impl Thread<'_> {
    /// Whether `pid` is a child of the caller that ended and was not waited
    /// for yet.
    fn is_zombie_child(&self, pid: u32) -> bool {
        self.state.children.lock().get(&pid).is_some_and(|p| p.has_ended())
    }

    /// Wait for the child `pid`: -1 any child, 0 one in the caller's group,
    /// -g one in group g.
    fn wait_child(&mut self, pid: i32, nohang: bool, reap: bool) -> Result<Option<(u32, bsd::ChildStatus)>, u32> {
        let my_group = pgid_of(self.process);
        let matching = |c: &BTreeMap<u32, Arc<Process>>| -> Vec<Arc<Process>> {
            c.values()
                .filter(|p| match pid {
                    -1 => true,
                    0 => pgid_of(p) == my_group,
                    g if g < -1 => pgid_of(p) == g.unsigned_abs(),
                    _ => p.pid == pid as u32,
                })
                .cloned()
                .collect()
        };
        if matching(&self.state.children.lock()).is_empty() {
            return Err(errno::ECHILD);
        }
        let me = self.process;
        let ended = || matching(&self.state.children.lock()).into_iter().find(|p| p.has_ended());
        let child = match ended() {
            Some(c) => c,
            None if nohang => return Ok(None),
            None => {
                process::wait_event(|| ended().is_some() || me.is_exiting());
                ended().ok_or(errno::EINTR)?
            }
        };
        if reap {
            self.state.children.lock().remove(&child.pid);
        }
        let status = match child.status() {
            Some(ExitStatus::Exited(c)) => bsd::ChildStatus::Exited(c),
            Some(ExitStatus::Signaled { signal, .. }) => bsd::ChildStatus::Signaled(signal),
            _ => bsd::ChildStatus::Signaled(signal::SIGSEGV),
        };
        Ok(Some((child.pid, status)))
    }
}

/// What [`prepare_child_deep`] hands its helper thread, and what comes
/// back.
struct SpawnJob<'a> {
    path: &'a [u8],
    argv: &'a [Vec<u8>],
    envp: &'a [Vec<u8>],
    parent: &'a Process,
    result: Option<Result<program::Prepared, program::ExecPathError>>,
}

fn spawn_job(arg: usize) -> usize {
    // SAFETY: `arg` is the address of the `SpawnJob` of `prepare_child_deep`,
    // which waits for this thread before the job goes away, and nothing
    // else touches the job meanwhile.
    let job = unsafe { &mut *(arg as *mut SpawnJob<'_>) };
    let argv: Vec<&[u8]> = job.argv.iter().map(Vec::as_slice).collect();
    let envp: Vec<&[u8]> = job.envp.iter().map(Vec::as_slice).collect();
    job.result = Some(program::prepare_child(job.path, &argv, &envp, job.parent));
    0
}

/// `program::prepare_child` on a kernel thread of its own: loading a
/// program (dyld's linking above all) is deep, and a system call already
/// sits deep in its thread's 16 KiB kernel stack.
fn prepare_child_deep(
    path: &[u8],
    argv: &[Vec<u8>],
    envp: &[Vec<u8>],
    parent: &Process,
) -> Result<program::Prepared, program::ExecPathError> {
    let mut job = SpawnJob { path, argv, envp, parent, result: None };
    let addr = &raw mut job as usize;
    let unsupported = || program::ExecPathError::Unsupported("no thread to load the program on".into());
    let tid = thread::spawn_named("xnu-spawn", spawn_job, addr).map_err(|_| unsupported())?;
    // The job lives until the helper has ended.
    let _ = thread::join(tid);
    job.result.take().unwrap_or_else(|| Err(unsupported()))
}

/// A new XNU process record for a Mach-O program.
#[inline(never)]
pub fn new_process(ppid: u32, format: poly_binfmt::Format, traced: bool) -> Arc<Process> {
    Arc::new(Process::new_xnu(process::alloc_pid(), ppid, format, traced))
}

/// Human-readable name for common XNU BSD syscalls, Mach traps, and Poly calls.
fn xnu_call_name(call: u64) -> &'static str {
    if call == start::SYS_POLY_DLOPEN {
        return "poly_dlopen";
    }
    if call == SYS_POLY_VM_REGION {
        return "poly_vm_region";
    }
    if call == SYS_POLY_SET_TRACE_RING {
        return "poly_set_trace_ring";
    }
    if call == SYS_POLY_THREAD_SPAWN {
        return "poly_thread_spawn";
    }
    if call == SYS_POLY_THREAD_EXIT {
        return "poly_thread_exit";
    }
    if call == SYS_POLY_TLV_ALLOC {
        return "poly_tlv_alloc";
    }
    let (cls, num) = poly_personality_xnu::decode(call);
    match (cls, num) {
        (poly_personality_xnu::Class::MachineDependent, 3) => "thread_fast_set_cthread_self64",
        (poly_personality_xnu::Class::Mach, 24) => "mach_port_construct",
        (poly_personality_xnu::Class::Bsd, 369) => "kevent64",
        (poly_personality_xnu::Class::Bsd, 374) => "kevent_qos",
        (poly_personality_xnu::Class::Bsd, 381) => "__mac_syscall",
        (poly_personality_xnu::Class::Mach, 10) => "mach_vm_allocate",
        (poly_personality_xnu::Class::Mach, 11) => "mach_vm_purgable_control",
        (poly_personality_xnu::Class::Mach, 12) => "mach_vm_deallocate",
        (poly_personality_xnu::Class::Mach, 14) => "mach_vm_protect",
        (poly_personality_xnu::Class::Mach, 15) => "mach_vm_map",
        (poly_personality_xnu::Class::Mach, 16) => "mach_port_allocate",
        (poly_personality_xnu::Class::Mach, 18) => "mach_port_deallocate",
        (poly_personality_xnu::Class::Mach, 19) => "mach_port_mod_refs",
        (poly_personality_xnu::Class::Mach, 21) => "mach_port_insert_right",
        (poly_personality_xnu::Class::Mach, 26) => "mach_reply_port",
        (poly_personality_xnu::Class::Mach, 27) => "thread_self_trap",
        (poly_personality_xnu::Class::Mach, 28) => "task_self_trap",
        (poly_personality_xnu::Class::Mach, 29) => "host_self_trap",
        (poly_personality_xnu::Class::Mach, 31) => "mach_msg_trap",
        (poly_personality_xnu::Class::Mach, 76) => "mach_port_type",
        (poly_personality_xnu::Class::Mach, 89) => "mach_timebase_info",
        (poly_personality_xnu::Class::Bsd, 1) => "exit",
        (poly_personality_xnu::Class::Bsd, 3) => "read",
        (poly_personality_xnu::Class::Bsd, 4) => "write",
        (poly_personality_xnu::Class::Bsd, 5) => "open",
        (poly_personality_xnu::Class::Bsd, 6) => "close",
        (poly_personality_xnu::Class::Bsd, 20) => "getpid",
        (poly_personality_xnu::Class::Bsd, 27 | 401) => "recvmsg",
        (poly_personality_xnu::Class::Bsd, 28 | 402) => "sendmsg",
        (poly_personality_xnu::Class::Bsd, 29 | 403) => "recvfrom",
        (poly_personality_xnu::Class::Bsd, 30 | 404) => "accept",
        (poly_personality_xnu::Class::Bsd, 31) => "getpeername",
        (poly_personality_xnu::Class::Bsd, 32) => "getsockname",
        (poly_personality_xnu::Class::Bsd, 33) => "access",
        (poly_personality_xnu::Class::Bsd, 46) => "sigaction",
        (poly_personality_xnu::Class::Bsd, 48) => "sigprocmask",
        (poly_personality_xnu::Class::Bsd, 58) => "readlink",
        (poly_personality_xnu::Class::Bsd, 73) => "munmap",
        (poly_personality_xnu::Class::Bsd, 74) => "mprotect",
        (poly_personality_xnu::Class::Bsd, 75) => "madvise",
        (poly_personality_xnu::Class::Bsd, 92) => "fcntl",
        (poly_personality_xnu::Class::Bsd, 93 | 407) => "select",
        (poly_personality_xnu::Class::Bsd, 95) => "fsync",
        (poly_personality_xnu::Class::Bsd, 97) => "socket",
        (poly_personality_xnu::Class::Bsd, 98 | 409) => "connect",
        (poly_personality_xnu::Class::Bsd, 104) => "bind",
        (poly_personality_xnu::Class::Bsd, 105) => "setsockopt",
        (poly_personality_xnu::Class::Bsd, 106) => "listen",
        (poly_personality_xnu::Class::Bsd, 116) => "gettimeofday",
        (poly_personality_xnu::Class::Bsd, 118) => "getsockopt",
        (poly_personality_xnu::Class::Bsd, 120) => "readv",
        (poly_personality_xnu::Class::Bsd, 121) => "writev",
        (poly_personality_xnu::Class::Bsd, 133 | 413) => "sendto",
        (poly_personality_xnu::Class::Bsd, 134) => "shutdown",
        (poly_personality_xnu::Class::Bsd, 135) => "socketpair",
        (poly_personality_xnu::Class::Bsd, 169) => "csops",
        (poly_personality_xnu::Class::Bsd, 194) => "getrlimit",
        (poly_personality_xnu::Class::Bsd, 197) => "mmap",
        (poly_personality_xnu::Class::Bsd, 199) => "lseek",
        (poly_personality_xnu::Class::Bsd, 202) => "sysctl",
        (poly_personality_xnu::Class::Bsd, 230 | 417) => "poll",
        (poly_personality_xnu::Class::Bsd, 274) => "sysctlbyname",
        (poly_personality_xnu::Class::Bsd, 294) => "shared_region_check_np",
        (poly_personality_xnu::Class::Bsd, 327) => "issetugid",
        (poly_personality_xnu::Class::Bsd, 336) => "proc_info",
        (poly_personality_xnu::Class::Bsd, 338) => "stat64",
        (poly_personality_xnu::Class::Bsd, 339) => "fstat64",
        (poly_personality_xnu::Class::Bsd, 340) => "lstat64",
        (poly_personality_xnu::Class::Bsd, 344) => "getdirentries64",
        (poly_personality_xnu::Class::Bsd, 345) => "statfs64",
        (poly_personality_xnu::Class::Bsd, 346) => "fstatfs64",
        (poly_personality_xnu::Class::Bsd, 360) => "bsdthread_create",
        (poly_personality_xnu::Class::Bsd, 362) => "kqueue",
        (poly_personality_xnu::Class::Bsd, 363) => "kevent",
        (poly_personality_xnu::Class::Bsd, 366) => "bsdthread_register",
        (poly_personality_xnu::Class::Bsd, 372) => "thread_selfid",
        (poly_personality_xnu::Class::Bsd, 463) => "openat",
        (poly_personality_xnu::Class::Bsd, 470) => "fstatat64",
        (poly_personality_xnu::Class::Bsd, 500) => "getentropy",
        (poly_personality_xnu::Class::Bsd, 515) => "ulock_wait",
        (poly_personality_xnu::Class::Bsd, 516) => "ulock_wake",
        (poly_personality_xnu::Class::Bsd, 544) => "ulock_wait2",
        _ => "",
    }
}

fn read_user_cstr<'a>(mem: &Memory, ptr: u64, buf: &'a mut [u8]) -> &'a str {
    if ptr == 0 || ptr >= 0x0000_8000_0000_0000 {
        return "?";
    }
    if mem.read(ptr, buf).is_err() {
        // Try shorter reads down to 16 bytes in case the string sits near page end.
        let mut n = 0usize;
        while n < buf.len() {
            let mut b = [0u8; 1];
            if mem.read(ptr + n as u64, &mut b).is_err() || b[0] == 0 {
                break;
            }
            buf[n] = b[0];
            n += 1;
        }
        return core::str::from_utf8(&buf[..n]).unwrap_or("?");
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    core::str::from_utf8(&buf[..len]).unwrap_or("?")
}

/// Log which loaded Mach-O image contains `rip`, the register state, a frame
/// backtrace mapped to loaded images, recent XNU syscalls, and userspace
/// libSystem flight-recorder rings when an XNU process faults.
pub fn log_fault_image(process: &Process, rip: u64) {
    let Some(state) = process.xnu.as_ref() else { return };
    let guard = state.dyld.lock();
    let describe = |addr: u64| -> Option<(&str, u64, u64)> {
        let dyld = guard.as_ref()?;
        for im in &dyld.program.images {
            let range = im.range();
            if addr >= range.start && addr < range.end {
                let short = im.path.rsplit('/').next().unwrap_or(&im.path);
                return Some((short, addr - im.base, im.base));
            }
        }
        None
    };
    if let Some((name, off, base)) = describe(rip) {
        crate::kprintln!("xnu: fault rip {rip:#x} in {name} +{off:#x} (base {base:#x})");
    } else {
        crate::kprintln!("xnu: fault rip {rip:#x} outside loaded Mach-O images");
    }
    let regs = user::registers();
    crate::kprintln!(
        "xnu: regs rax={:#x} rbx={:#x} rcx={:#x} rdx={:#x} rdi={:#x} rsi={:#x} rbp={:#x} rsp={:#x}",
        regs.rax,
        regs.rbx,
        regs.rcx,
        regs.rdx,
        regs.rdi,
        regs.rsi,
        regs.rbp,
        regs.rsp,
    );
    crate::kprintln!(
        "xnu: regs r8={:#x} r9={:#x} r10={:#x} r11={:#x} r12={:#x} r13={:#x} r14={:#x} r15={:#x} rflags={:#x}",
        regs.r8,
        regs.r9,
        regs.r10,
        regs.r11,
        regs.r12,
        regs.r13,
        regs.r14,
        regs.r15,
        regs.rflags,
    );
    let mem_opt = user::current_memory();
    if let Some(mem) = &mem_opt {
        let mut fp = regs.rbp;
        for depth in 0..16 {
            if fp == 0 || fp & 7 != 0 || fp >= 0x0000_8000_0000_0000 {
                break;
            }
            let mut frame = [0u8; 16];
            if mem.read(fp, &mut frame).is_err() {
                break;
            }
            let next_fp = u64::from_le_bytes(frame[0..8].try_into().unwrap());
            let ret = u64::from_le_bytes(frame[8..16].try_into().unwrap());
            if let Some((name, off, _)) = describe(ret) {
                crate::kprintln!("xnu:   bt#{depth} {ret:#x} {name} +{off:#x}");
            } else {
                crate::kprintln!("xnu:   bt#{depth} {ret:#x}");
            }
            if next_fp <= fp {
                break;
            }
            fp = next_fp;
        }
    }
    drop(guard);
    let rec = state.recent.lock().clone();
    if rec.count > 0 {
        crate::kprintln!("xnu: last {} syscalls:", rec.count);
        let start = if rec.count == rec.entries.len() { rec.next } else { 0 };
        for i in 0..rec.count {
            let (call, a0, a1, a2, ret, err) = rec.entries[(start + i) % rec.entries.len()];
            let (cls, num) = poly_personality_xnu::decode(call);
            let sym = xnu_call_name(call);
            if sym.is_empty() {
                crate::kprintln!(
                    "xnu:   {} #{} (a0={:#x}, a1={:#x}, a2={:#x}) -> {}{:#x}",
                    cls.name(),
                    num,
                    a0,
                    a1,
                    a2,
                    if err { "ERR " } else { "" },
                    ret,
                );
            } else {
                crate::kprintln!(
                    "xnu:   {sym} (a0={:#x}, a1={:#x}, a2={:#x}) -> {}{:#x}",
                    a0,
                    a1,
                    a2,
                    if err { "ERR " } else { "" },
                    ret,
                );
            }
        }
    }
    if let Some(mem) = &mem_opt {
        let rings = state.trace_rings.lock().clone();
        for ring_addr in rings {
            let mut hdr = [0u8; 16];
            if mem.read(ring_addr, &mut hdr).is_err() {
                continue;
            }
            let head = u32::from_le_bytes(hdr[0..4].try_into().unwrap()) as usize;
            let cap = u32::from_le_bytes(hdr[4..8].try_into().unwrap()) as usize;
            let name_ptr = u64::from_le_bytes(hdr[8..16].try_into().unwrap());
            if cap == 0 || cap > 256 || head == 0 {
                continue;
            }
            let mut name_buf = [0u8; 48];
            let ring_name = read_user_cstr(mem, name_ptr, &mut name_buf);
            let total = head.min(cap);
            let start_idx = if head >= cap { head % cap } else { 0 };
            crate::kprintln!("xnu: flight[{ring_name}] last {total} event(s) (total={head}):");
            for i in 0..total {
                let slot = (start_idx + i) % cap;
                let entry_addr = ring_addr + 16 + (slot as u64) * 40;
                let mut eb = [0u8; 40];
                if mem.read(entry_addr, &mut eb).is_err() {
                    break;
                }
                let tag_ptr = u64::from_le_bytes(eb[0..8].try_into().unwrap());
                let a0 = u64::from_le_bytes(eb[8..16].try_into().unwrap());
                let a1 = u64::from_le_bytes(eb[16..24].try_into().unwrap());
                let a2 = u64::from_le_bytes(eb[24..32].try_into().unwrap());
                let ret = u64::from_le_bytes(eb[32..40].try_into().unwrap());
                let mut tag_buf = [0u8; 48];
                let tag = read_user_cstr(mem, tag_ptr, &mut tag_buf);
                crate::kprintln!("xnu:   {tag}({a0:#x}, {a1:#x}, {a2:#x}) -> {ret:#x}");
            }
        }
    }
}

/// Start `loaded`'s first thread in `process`.
pub fn start(process: &Arc<Process>, loaded: Loaded) -> Result<(), thread::SpawnError> {
    if let Some(state) = process.xnu.as_ref() {
        *state.dyld.lock() = loaded.dyld;
    }
    let tid =
        user::spawn_nt(Arc::clone(process), loaded.memory, loaded.entry, loaded.boot_gs_base, user::DEFAULT_HOOK)?;
    let _ = thread::detach(tid);
    Ok(())
}

/// Helper job for kernel-assisted runtime `dlopen` (runs on a dedicated kernel
/// thread so deep Mach-O linking never exhausts the 16 KiB syscall stack).
struct DlopenJob<'a> {
    state: &'a XnuState,
    memory: Arc<Memory>,
    path: &'a str,
    result: Option<Result<(u64, u64), u32>>,
}

fn dlopen_job(arg: usize) -> usize {
    // SAFETY: `arg` points to the `DlopenJob` on the caller's stack in
    // `poly_dlopen_syscall`, which joins this thread before returning; nothing
    // else accesses `job` meanwhile.
    let job = unsafe { &mut *(arg as *mut DlopenJob<'_>) };
    job.result = Some(do_poly_dlopen(job.state, &job.memory, job.path));
    0
}

fn do_poly_dlopen(state: &XnuState, memory: &Memory, path: &str) -> Result<(u64, u64), u32> {
    let mut guard = state.dyld.lock();
    let dyld = guard.as_mut().ok_or(errno::ENOEXEC)?;
    let old_len = dyld.program.images.len();
    let old_next = dyld.program.next_lib;
    let res = match dyld.program.dlopen(&mut VfsFiles, path, &dyld.opts) {
        Ok(r) => r,
        Err(poly_dyld::Error::LibraryNotFound { name, from }) => {
            crate::kprintln!("xnu: dlopen({path}): library not found: {name} (from {from})");
            return Err(errno::ENOENT);
        }
        Err(e) => {
            crate::kprintln!("xnu: dlopen({path}): {e}");
            return Err(errno::ENOEXEC);
        }
    };
    if res.new_images.is_empty() {
        return Ok((res.root as u64, 0));
    }
    let range = res.new_images.clone();
    let map_and_fix = || -> Result<u64, String> {
        map_images_range(memory, &dyld.program, range.clone())?;
        let mut failed = None;
        dyld.program
            .apply_fixups_range(range.clone(), &mut |addr, bytes| {
                if failed.is_none() && memory.write(addr, bytes).is_err() {
                    failed = Some(addr);
                }
            })
            .map_err(|e| e.to_string())?;
        if let Some(addr) = failed {
            return Err(format!("a fixup at {addr:#x} is outside the mapped segments"));
        }
        let old_tpls = dyld.tlv_templates.len();
        if let Err(e) = setup_tlv_range(memory, &dyld.program, range.clone(), dyld.tlv_thunk, &mut dyld.tlv_templates) {
            dyld.tlv_templates.truncate(old_tpls);
            return Err(e);
        }
        protect_images_range(memory, &dyld.program, range.clone())?;
        let data = start::DlopenData {
            first_index: range.start as u64,
            initializers: res.initializers,
            images: dyld.program.images[range.clone()]
                .iter()
                .map(|im| start::ImageInfo { header: im.base, slide: im.slide, path: im.path.clone() })
                .collect(),
        }
        .to_bytes();
        let len = page_up(data.len().max(1) as u64);
        let block = memory.map_anonymous(Placement::Hint(0), len, Prot::RW).map_err(|e| format!("no memory: {e:?}"))?;
        memory.write(block, &data).map_err(|_| "dlopen block cannot be written".to_string())?;
        memory.protect(block, len, Prot::READ).map_err(|e| format!("{e:?}"))?;
        Ok(block)
    };
    match map_and_fix() {
        Ok(block) => {
            crate::kprintln!(
                "xnu: dlopen({path}): loaded {} image(s), root=#{} (total {})",
                range.len(),
                res.root,
                dyld.program.images.len()
            );
            Ok((res.root as u64, block))
        }
        Err(e) => {
            crate::kprintln!("xnu: dlopen({path}): map/fixup failed: {e}");
            dyld.program.images.truncate(old_len);
            dyld.program.next_lib = old_next;
            Err(errno::ENOEXEC)
        }
    }
}

/// Poly-private XNU syscall `SYS_POLY_VM_REGION` (`0x5000_0002`):
/// `rdi = address`, `rsi = out_ptr` (32 bytes: `[start: u64, len: u64, prot: u32, max_prot: u32, shared: u32, is_file: u32]`).
/// Returns `0` (`KERN_SUCCESS`) or `1` (`KERN_INVALID_ADDRESS`) in `rax`.
const SYS_POLY_VM_REGION: u64 = 0x5000_0002;

/// Poly-private XNU syscall `SYS_POLY_SET_TRACE_RING` (`0x5000_0003`):
/// `rdi = ring_ptr` (userspace `PolyTraceRing` header + 64 entries).
/// Registers the ring for post-mortem fault dumps; returns `0`.
const SYS_POLY_SET_TRACE_RING: u64 = 0x5000_0003;

/// Poly-private XNU syscall `SYS_POLY_THREAD_SPAWN` (`0x5000_0004`):
/// `rdi = entry_rip`, `rsi = stack_rsp`, `rdx = arg0`, `r10 = gs_base`.
/// Spawns a real SMP thread inside the current XNU process and returns its `tid`.
const SYS_POLY_THREAD_SPAWN: u64 = 0x5000_0004;

/// Poly-private XNU syscall `SYS_POLY_THREAD_EXIT` (`0x5000_0005`):
/// Exits only the calling thread (or the process if it is the last thread).
const SYS_POLY_THREAD_EXIT: u64 = 0x5000_0005;

/// Poly-private XNU syscall `SYS_POLY_TLV_ALLOC` (`0x5000_0006`):
/// `rdi = key` (`16..255`). Allocates a fresh per-thread copy of the image's
/// TLV template and returns its address in `rax`.
const SYS_POLY_TLV_ALLOC: u64 = 0x5000_0006;

/// Darwin x86_64 machine-dependent syscall #3 (`thread_fast_set_cthread_self64`).
const SYS_MDEP_SET_CTHREAD_SELF64: u64 = 0x0300_0003;

/// Darwin BSD syscalls handled directly by `kernel/src/xnu.rs`.
const SYS_BSD_ACCESS: u64 = 0x0200_0000 | 33;
const SYS_BSD_DUP: u64 = 0x0200_0000 | 41;
const SYS_BSD_FLOCK: u64 = 0x0200_0000 | 131;
const SYS_BSD_GETRLIMIT: u64 = 0x0200_0000 | 194;
const SYS_BSD_SETRLIMIT: u64 = 0x0200_0000 | 195;
const SYS_BSD_KQUEUE: u64 = 0x0200_0000 | 362;
const SYS_BSD_KEVENT: u64 = 0x0200_0000 | 363;
const SYS_BSD_KEVENT64: u64 = 0x0200_0000 | 369;
const SYS_BSD_KEVENT_QOS: u64 = 0x0200_0000 | 374;
const SYS_BSD_MAC_SYSCALL: u64 = 0x0200_0000 | 381;

fn poly_tlv_alloc_syscall(state: &XnuState, regs: &mut SyscallRegs) -> Outcome {
    let key = regs.rdi;
    regs.rflags &= !RFLAGS_CF;
    let alloc = || -> Option<u64> {
        let idx = key.checked_sub(TLV_TSD_BASE)? as usize;
        let tpl = {
            let guard = state.dyld.lock();
            *guard.as_ref()?.tlv_templates.get(idx)?
        };
        let memory = user::current_memory()?;
        let block = memory.map_anonymous(Placement::Hint(0), tpl.size, Prot::RW).ok()?;
        if tpl.init_size > 0 {
            let mut init = alloc::vec![0u8; tpl.init_size as usize];
            memory.read(tpl.template, &mut init).ok()?;
            memory.write(block, &init).ok()?;
        }
        Some(block)
    };
    regs.rax = alloc().unwrap_or(0);
    Outcome::Handled
}

fn wake_kqueue_waiters(state: &XnuState) {
    let mut kqs = state.kqueues.lock();
    for q in kqs.values_mut() {
        for w in q.waiters.drain(..) {
            process::unpark(&w);
        }
    }
}

fn bsd_extra_dispatch(
    process: &Process,
    state: &XnuState,
    flags: &Arc<ThreadFlags>,
    regs: &mut SyscallRegs,
) -> Option<Outcome> {
    let (cls, num) = poly_personality_xnu::decode(regs.rax);
    if cls != poly_personality_xnu::Class::Bsd {
        return None;
    }
    let res: Result<u64, u32> = match num {
        // chown(16), chflags(34), setpriority(96), getpriority(100), fchown(123),
        // utimes(138), futimes(139), setsid(147), change_fdguard_np(444)
        16 | 34 | 96 | 100 | 123 | 138 | 139 | 147 | 444 => Ok(0),
        // fsync(95)
        95 => process.files.file(regs.rdi as i32).map(|_| 0).map_err(de),
        // readv(120) / writev(121)
        120 | 121 => (|| -> Result<u64, u32> {
            let fd = regs.rdi as i32;
            let iov_ptr = regs.rsi;
            let iov_cnt = regs.rdx as i32;
            if !(0..=1024).contains(&iov_cnt) {
                return Err(errno::EINVAL);
            }
            let file = process.files.file(fd).map_err(de)?;
            let mut total = 0usize;
            let mut blocker = ThreadBlocker::new(process, Arc::clone(flags));
            let mut err = None;
            for i in 0..(iov_cnt as usize) {
                let mut raw = [0u8; 16];
                if user::copy_from_user(&mut raw, iov_ptr + (i * 16) as u64).is_err() {
                    err = Some(errno::EFAULT);
                    break;
                }
                let base = u64::from_le_bytes(raw[0..8].try_into().unwrap());
                let len = u64::from_le_bytes(raw[8..16].try_into().unwrap()) as usize;
                if len == 0 {
                    continue;
                }
                let mut buf = alloc::vec![0u8; len.min(1024 * 1024)];
                if num == 121 {
                    if user::copy_from_user(&mut buf, base).is_err() {
                        err = Some(errno::EFAULT);
                        break;
                    }
                    if let Err(e) = process.files.before_write(&file, buf.len()) {
                        err = Some(de(e));
                        break;
                    }
                    match file.write_wait(&buf, &mut blocker) {
                        Ok(n) => {
                            total += n;
                            if n < buf.len() {
                                break;
                            }
                        }
                        Err(e) => {
                            err = Some(de(e));
                            break;
                        }
                    }
                } else {
                    match file.read_wait(&mut buf, &mut blocker) {
                        Ok(n) => {
                            if n > 0 && user::copy_to_user(base, &buf[..n]).is_err() {
                                err = Some(errno::EFAULT);
                                break;
                            }
                            total += n;
                            if n < buf.len() {
                                break;
                            }
                        }
                        Err(e) => {
                            err = Some(de(e));
                            break;
                        }
                    }
                }
            }
            if total > 0 {
                Ok(total as u64)
            } else if let Some(e) = err {
                Err(e)
            } else {
                Ok(0)
            }
        })(),
        // gethostuuid(142): write deterministic 16-byte host UUID.
        142 => {
            let uuid: [u8; 16] =
                [0x50, 0x4f, 0x4c, 0x59, 0x4d, 0x41, 0x43, 0x30, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01];
            user::copy_to_user(regs.rdi, &uuid).map(|()| 0).map_err(|_| errno::EFAULT)
        }
        // pathconf(191) / fpathconf(192)
        191 | 192 => {
            let name = regs.rsi as i32;
            let val: i64 = match name {
                4 => 255,   // _PC_NAME_MAX
                5 => 1024,  // _PC_PATH_MAX
                6 => 512,   // _PC_PIPE_BUF
                1 => 32767, // _PC_LINK_MAX
                _ => 1,
            };
            Ok(val as u64)
        }
        // statfs64(345) / fstatfs64(346): Darwin 64-bit `struct statfs` (2168 bytes).
        345 | 346 => (|| -> Result<u64, u32> {
            if num == 346 {
                let _ = process.files.file(regs.rdi as i32).map_err(de)?;
            }
            let buf_ptr = regs.rsi;
            let mut st = alloc::vec![0u8; 2168];
            st[0..4].copy_from_slice(&4096u32.to_le_bytes()); // f_bsize
            st[4..8].copy_from_slice(&(1024 * 1024i32).to_le_bytes()); // f_iosize
            st[8..16].copy_from_slice(&(2u64 * 1024 * 1024).to_le_bytes()); // f_blocks (8 GiB)
            st[16..24].copy_from_slice(&(1024u64 * 1024).to_le_bytes()); // f_bfree (4 GiB)
            st[24..32].copy_from_slice(&(1024u64 * 1024).to_le_bytes()); // f_bavail (4 GiB)
            st[32..40].copy_from_slice(&1_000_000u64.to_le_bytes()); // f_files
            st[40..48].copy_from_slice(&900_000u64.to_le_bytes()); // f_ffree
            st[72..77].copy_from_slice(b"apfs\0"); // f_fstypename
            st[88..90].copy_from_slice(b"/\0"); // f_mntonname
            st[1112..1123].copy_from_slice(b"/dev/disk0\0"); // f_mntfromname
            user::copy_to_user(buf_ptr, &st).map(|()| 0).map_err(|_| errno::EFAULT)
        })(),
        // guarded_close_np(442)
        442 => {
            let fd = regs.rdi as i32;
            state.kqueues.lock().remove(&fd);
            process.files.close(fd).map(|()| 0).map_err(de)
        }
        _ => return None,
    };
    match res {
        Ok(v) => {
            regs.rax = v;
            regs.rflags &= !RFLAGS_CF;
        }
        Err(e) => {
            regs.rax = u64::from(e);
            regs.rflags |= RFLAGS_CF;
        }
    }
    Some(Outcome::Handled)
}

fn bsd_access_syscall(process: &Process, regs: &mut SyscallRegs) -> Outcome {
    let path_ptr = regs.rdi;
    let mut buf = [0u8; 1024];
    let res = (|| -> Result<(), u32> {
        let mem = user::current_memory().ok_or(errno::EFAULT)?;
        let mut n = 0usize;
        while n < buf.len() {
            let mut b = [0u8; 1];
            mem.read(path_ptr + n as u64, &mut b).map_err(|_| errno::EFAULT)?;
            if b[0] == 0 {
                break;
            }
            buf[n] = b[0];
            n += 1;
        }
        let ctx = process.files.context();
        let cred = process.files.cred();
        fs::vfs().stat(&ctx, &cred, At::Cwd, &buf[..n], true).map_err(de)?;
        Ok(())
    })();
    match res {
        Ok(()) => {
            regs.rax = 0;
            regs.rflags &= !RFLAGS_CF;
        }
        Err(e) => {
            regs.rax = u64::from(e);
            regs.rflags |= RFLAGS_CF;
        }
    }
    Outcome::Handled
}

fn bsd_dup_syscall(process: &Process, regs: &mut SyscallRegs) -> Outcome {
    let fd = regs.rdi as i32;
    let res = (|| -> Result<i32, u32> {
        let file = process.files.file(fd).map_err(de)?;
        process.files.install(file, false).map_err(de)
    })();
    match res {
        Ok(new_fd) => {
            regs.rax = new_fd as u64;
            regs.rflags &= !RFLAGS_CF;
        }
        Err(e) => {
            regs.rax = u64::from(e);
            regs.rflags |= RFLAGS_CF;
        }
    }
    Outcome::Handled
}

fn bsd_flock_syscall(process: &Process, regs: &mut SyscallRegs) -> Outcome {
    let fd = regs.rdi as i32;
    match process.files.file(fd) {
        Ok(_) => {
            regs.rax = 0;
            regs.rflags &= !RFLAGS_CF;
        }
        Err(e) => {
            regs.rax = u64::from(de(e));
            regs.rflags |= RFLAGS_CF;
        }
    }
    Outcome::Handled
}

fn bsd_getrlimit_syscall(regs: &mut SyscallRegs) -> Outcome {
    const RLIM_INFINITY: u64 = 0x7fff_ffff_ffff_ffff;
    const RLIMIT_STACK: u64 = 3;
    const RLIMIT_NOFILE: u64 = 8;
    let resource = regs.rdi & 0xff;
    let rlp = regs.rsi;
    let (cur, max) = match resource {
        RLIMIT_STACK => (8 * 1024 * 1024, 64 * 1024 * 1024),
        RLIMIT_NOFILE => (4096, 65536),
        _ => (RLIM_INFINITY, RLIM_INFINITY),
    };
    let mut out = [0u8; 16];
    out[0..8].copy_from_slice(&cur.to_le_bytes());
    out[8..16].copy_from_slice(&max.to_le_bytes());
    if user::copy_to_user(rlp, &out).is_err() {
        regs.rax = u64::from(errno::EFAULT);
        regs.rflags |= RFLAGS_CF;
    } else {
        regs.rax = 0;
        regs.rflags &= !RFLAGS_CF;
    }
    Outcome::Handled
}

fn mdep_set_cthread_self64(regs: &mut SyscallRegs) -> Outcome {
    match user::set_gs_base(regs.rdi) {
        Ok(()) => {
            regs.rax = 0;
            regs.rflags &= !RFLAGS_CF;
        }
        Err(_) => {
            regs.rax = u64::from(errno::EINVAL);
            regs.rflags |= RFLAGS_CF;
        }
    }
    Outcome::Handled
}

fn poly_thread_spawn_syscall(regs: &mut SyscallRegs) -> Outcome {
    let rip = regs.rdi;
    let rsp = regs.rsi;
    let arg0 = regs.rdx;
    let gs_base = regs.r10;
    let spawn = || -> Result<u64, u32> {
        let process = user::current_process().ok_or(errno::EINVAL)?;
        let memory = user::current_memory().ok_or(errno::ENOMEM)?;
        let hook = user::current_hook().unwrap_or(user::DEFAULT_HOOK);
        let (fpu, _) = user::fpu_image().ok_or(errno::ENOMEM)?;
        let mut child_regs = user::registers();
        child_regs.rip = rip;
        child_regs.rsp = rsp;
        child_regs.rdi = arg0;
        (child_regs.rax, child_regs.rbx, child_regs.rcx, child_regs.rdx) = (0, 0, 0, 0);
        (child_regs.rsi, child_regs.rbp) = (0, 0);
        (child_regs.r8, child_regs.r9, child_regs.r10, child_regs.r11) = (0, 0, 0, 0);
        (child_regs.r12, child_regs.r13, child_regs.r14, child_regs.r15) = (0, 0, 0, 0);
        child_regs.rflags = 0x202;
        let (kthread, tid) =
            user::spawn_child(process, memory, &child_regs, &fpu, 0, gs_base, hook, None).map_err(|_| errno::EAGAIN)?;
        let _ = thread::detach(kthread);
        Ok(u64::from(tid))
    };
    match spawn() {
        Ok(tid) => {
            regs.rax = tid;
            regs.rflags &= !RFLAGS_CF;
        }
        Err(e) => {
            regs.rax = u64::from(e);
            regs.rflags |= RFLAGS_CF;
        }
    }
    Outcome::Handled
}

fn bsd_kqueue_syscall(process: &Process, state: &XnuState, regs: &mut SyscallRegs) -> Outcome {
    let create = || -> Result<i32, u32> {
        let (r, _w) = poly_vfs::pipe::Pipe::pair(false);
        let node = fs::vfs().anon_node(FileType::Fifo, 0o600, &process.files.cred()).map_err(de)?;
        let file = Arc::new(OpenFile::on_object(node, Arc::new(r), OpenFlags::RDONLY));
        let fd = process.files.install(file, true).map_err(de)?;
        state.kqueues.lock().insert(fd, KqueueState::default());
        Ok(fd)
    };
    match create() {
        Ok(fd) => {
            regs.rax = fd as u64;
            regs.rflags &= !RFLAGS_CF;
        }
        Err(e) => {
            regs.rax = u64::from(e);
            regs.rflags |= RFLAGS_CF;
        }
    }
    Outcome::Handled
}

fn decode_kevent(buf: &[u8], is64: bool) -> KeventEntry {
    let ident = u64::from_le_bytes(buf[0..8].try_into().unwrap());
    let filter = i16::from_le_bytes(buf[8..10].try_into().unwrap());
    let flags = u16::from_le_bytes(buf[10..12].try_into().unwrap());
    let fflags = u32::from_le_bytes(buf[12..16].try_into().unwrap());
    let data = i64::from_le_bytes(buf[16..24].try_into().unwrap());
    let udata = u64::from_le_bytes(buf[24..32].try_into().unwrap());
    let ext = if is64 {
        [u64::from_le_bytes(buf[32..40].try_into().unwrap()), u64::from_le_bytes(buf[40..48].try_into().unwrap())]
    } else {
        [0, 0]
    };
    KeventEntry { ident, filter, flags, fflags, data, udata, ext, enabled: true, triggered: false, deadline_ns: None }
}

fn encode_kevent(e: &KeventEntry, is64: bool, out: &mut [u8]) {
    out[0..8].copy_from_slice(&e.ident.to_le_bytes());
    out[8..10].copy_from_slice(&e.filter.to_le_bytes());
    out[10..12].copy_from_slice(&e.flags.to_le_bytes());
    out[12..16].copy_from_slice(&e.fflags.to_le_bytes());
    out[16..24].copy_from_slice(&e.data.to_le_bytes());
    out[24..32].copy_from_slice(&e.udata.to_le_bytes());
    if is64 {
        out[32..40].copy_from_slice(&e.ext[0].to_le_bytes());
        out[40..48].copy_from_slice(&e.ext[1].to_le_bytes());
    }
}

fn bsd_kevent_syscall(
    process: &Process,
    state: &XnuState,
    flags_arc: &Arc<ThreadFlags>,
    regs: &mut SyscallRegs,
) -> Outcome {
    const EV_ADD: u16 = 0x0001;
    const EV_DELETE: u16 = 0x0002;
    const EV_ENABLE: u16 = 0x0004;
    const EV_DISABLE: u16 = 0x0008;
    const EV_ONESHOT: u16 = 0x0010;
    const EV_CLEAR: u16 = 0x0020;
    const EV_RECEIPT: u16 = 0x0040;
    const EV_EOF: u16 = 0x8000;
    const EV_ERROR: u16 = 0x4000;
    const EVFILT_READ: i16 = -1;
    const EVFILT_WRITE: i16 = -2;
    const EVFILT_TIMER: i16 = -7;
    const EVFILT_MACHPORT: i16 = -8;
    const EVFILT_USER: i16 = -10;
    const NOTE_TRIGGER: u32 = 0x0100_0000;
    const NOTE_SECONDS: u32 = 0x0000_0001;
    const NOTE_USECONDS: u32 = 0x0000_0002;
    const NOTE_NSECONDS: u32 = 0x0000_0004;
    const NOTE_ABSOLUTE: u32 = 0x0000_0008;
    const KEVENT_FLAG_IMMEDIATE: u32 = 0x0000_0001;

    let call = regs.rax;
    let is64 = call == SYS_BSD_KEVENT64;
    let is_qos = call == SYS_BSD_KEVENT_QOS;
    let elem_size: usize = if is_qos {
        64
    } else if is64 {
        48
    } else {
        32
    };
    let kq = regs.rdi as i32;
    let changelist = regs.rsi;
    let nchanges = (regs.rdx as i32).max(0) as usize;
    let eventlist = regs.r10;
    let nevents = (regs.r8 as i32).max(0) as usize;
    let kflags = if is64 { regs.r9 as u32 } else { 0 };
    let timeout_ptr = if is_qos {
        0u64
    } else if is64 {
        let mut tptr_buf = [0u8; 8];
        let sp = user::registers().rsp;
        if user::copy_from_user(&mut tptr_buf, sp.wrapping_add(8)).is_ok() { u64::from_le_bytes(tptr_buf) } else { 0 }
    } else {
        regs.r9
    };

    let run = || -> Result<usize, u32> {
        if !state.kqueues.lock().contains_key(&kq) {
            return Err(errno::EBADF);
        }
        let now_ns = crate::time::now_ns();
        let mut receipts: alloc::vec::Vec<KeventEntry> = alloc::vec::Vec::new();
        // 1. Apply changelist.
        if nchanges > 0 && changelist != 0 {
            let mut kqs = state.kqueues.lock();
            let q = kqs.get_mut(&kq).ok_or(errno::EBADF)?;
            let mut wake_waiters = false;
            for i in 0..nchanges.min(1024) {
                let mut raw = [0u8; 64];
                user::copy_from_user(&mut raw[..elem_size], changelist + (i * elem_size) as u64)
                    .map_err(|_| errno::EFAULT)?;
                let mut ev = if is_qos {
                    // kevent_qos_s: ident(0..8), filter(8..10), flags(10..12), qos(12..16),
                    // udata(16..24), fflags(24..28), xflags(28..32), data(32..40), ext(40..72)
                    KeventEntry {
                        ident: u64::from_le_bytes(raw[0..8].try_into().unwrap()),
                        filter: i16::from_le_bytes(raw[8..10].try_into().unwrap()),
                        flags: u16::from_le_bytes(raw[10..12].try_into().unwrap()),
                        fflags: u32::from_le_bytes(raw[24..28].try_into().unwrap()),
                        data: i64::from_le_bytes(raw[32..40].try_into().unwrap()),
                        udata: u64::from_le_bytes(raw[16..24].try_into().unwrap()),
                        ext: [
                            u64::from_le_bytes(raw[40..48].try_into().unwrap()),
                            u64::from_le_bytes(raw[48..56].try_into().unwrap()),
                        ],
                        enabled: true,
                        triggered: false,
                        deadline_ns: None,
                    }
                } else {
                    decode_kevent(&raw[..elem_size], is64)
                };
                if ev.filter == EVFILT_TIMER && ev.flags & EV_ADD != 0 {
                    let mult = if ev.fflags & NOTE_SECONDS != 0 {
                        1_000_000_000u64
                    } else if ev.fflags & NOTE_USECONDS != 0 {
                        1_000u64
                    } else if ev.fflags & NOTE_NSECONDS != 0 {
                        1u64
                    } else {
                        1_000_000u64 // milliseconds default
                    };
                    let val = (ev.data.max(0) as u64).saturating_mul(mult);
                    ev.deadline_ns =
                        Some(if ev.fflags & NOTE_ABSOLUTE != 0 { val } else { now_ns.saturating_add(val) });
                }
                let mut status_err = 0i64;
                if ev.flags & EV_DELETE != 0 {
                    let before = q.events.len();
                    q.events.retain(|e| !(e.ident == ev.ident && e.filter == ev.filter));
                    if q.events.len() == before {
                        status_err = i64::from(errno::ENOENT);
                    }
                } else if ev.flags & EV_ADD != 0 {
                    let triggered = ev.filter == EVFILT_USER && (ev.fflags & NOTE_TRIGGER != 0);
                    ev.triggered = triggered;
                    ev.enabled = ev.flags & EV_DISABLE == 0;
                    if let Some(slot) = q.events.iter_mut().find(|e| e.ident == ev.ident && e.filter == ev.filter) {
                        *slot = ev.clone();
                    } else {
                        q.events.push(ev.clone());
                    }
                    if triggered {
                        wake_waiters = true;
                    }
                } else if let Some(slot) = q.events.iter_mut().find(|e| e.ident == ev.ident && e.filter == ev.filter) {
                    if ev.flags & EV_ENABLE != 0 {
                        slot.enabled = true;
                    }
                    if ev.flags & EV_DISABLE != 0 {
                        slot.enabled = false;
                    }
                    if ev.filter == EVFILT_USER && (ev.fflags & NOTE_TRIGGER != 0) {
                        slot.triggered = true;
                        wake_waiters = true;
                    }
                }
                if ev.flags & EV_RECEIPT != 0 || status_err != 0 {
                    let mut r = ev;
                    r.flags |= EV_ERROR;
                    r.data = status_err;
                    receipts.push(r);
                }
            }
            if wake_waiters {
                for w in q.waiters.drain(..) {
                    process::unpark(&w);
                }
            }
        }
        if nevents == 0 || eventlist == 0 {
            return Ok(0);
        }
        if !receipts.is_empty() {
            let n = receipts.len().min(nevents);
            for (i, r) in receipts.iter().take(n).enumerate() {
                let mut raw = [0u8; 64];
                if is_qos {
                    raw[0..8].copy_from_slice(&r.ident.to_le_bytes());
                    raw[8..10].copy_from_slice(&r.filter.to_le_bytes());
                    raw[10..12].copy_from_slice(&r.flags.to_le_bytes());
                    raw[16..24].copy_from_slice(&r.udata.to_le_bytes());
                    raw[24..28].copy_from_slice(&r.fflags.to_le_bytes());
                    raw[32..40].copy_from_slice(&r.data.to_le_bytes());
                } else {
                    encode_kevent(r, is64, &mut raw[..elem_size]);
                }
                user::copy_to_user(eventlist + (i * elem_size) as u64, &raw[..elem_size]).map_err(|_| errno::EFAULT)?;
            }
            return Ok(n);
        }

        // 2. Compute timeout deadline.
        let deadline_ns: Option<u64> = if kflags & KEVENT_FLAG_IMMEDIATE != 0 {
            Some(now_ns)
        } else if timeout_ptr != 0 {
            let mut ts = [0u8; 16];
            user::copy_from_user(&mut ts, timeout_ptr).map_err(|_| errno::EFAULT)?;
            let sec = i64::from_le_bytes(ts[0..8].try_into().unwrap());
            let nsec = i64::from_le_bytes(ts[8..16].try_into().unwrap());
            if sec < 0 || nsec < 0 {
                return Err(errno::EINVAL);
            }
            Some(now_ns.saturating_add((sec as u64).saturating_mul(1_000_000_000)).saturating_add(nsec as u64))
        } else {
            None
        };

        // 3. Poll & wait until at least one event fires or timeout expires.
        loop {
            let now = crate::time::now_ns();
            let mut ready: alloc::vec::Vec<KeventEntry> = alloc::vec::Vec::new();
            let mut mach_copies: alloc::vec::Vec<(u64, alloc::vec::Vec<u8>)> = alloc::vec::Vec::new();
            let mut next_timer: Option<u64> = None;
            let mut watch_files: alloc::vec::Vec<(Arc<OpenFile>, poly_vfs::PollEvents)> = alloc::vec::Vec::new();
            // Snapshot watched fds under the spinlock, then resolve `OpenFile`s and
            // call `file.poll()` outside the spinlock (both may take sleeping Mutexes).
            let fd_list: alloc::vec::Vec<i32> = {
                let kqs = state.kqueues.lock();
                let q = kqs.get(&kq).ok_or(errno::EBADF)?;
                let mut fds = alloc::vec::Vec::new();
                for ev in &q.events {
                    if ev.enabled && matches!(ev.filter, EVFILT_READ | EVFILT_WRITE) {
                        let fd = ev.ident as i32;
                        if !fds.contains(&fd) {
                            fds.push(fd);
                        }
                    }
                }
                fds
            };
            let mut polled_fds: alloc::vec::Vec<(i32, Arc<OpenFile>, poly_vfs::PollEvents)> =
                alloc::vec::Vec::with_capacity(fd_list.len());
            for fd in fd_list {
                if let Ok(file) = process.files.file(fd) {
                    let pe = file.poll();
                    polled_fds.push((fd, file, pe));
                }
            }
            {
                let mut kqs = state.kqueues.lock();
                let q = kqs.get_mut(&kq).ok_or(errno::EBADF)?;
                let mut remove_indices: alloc::vec::Vec<usize> = alloc::vec::Vec::new();
                for (idx, ev) in q.events.iter_mut().enumerate() {
                    if !ev.enabled {
                        continue;
                    }
                    let mut fired = false;
                    let mut out_ev = ev.clone();
                    match ev.filter {
                        EVFILT_USER => {
                            if ev.triggered {
                                fired = true;
                                if ev.flags & EV_CLEAR != 0 {
                                    ev.triggered = false;
                                }
                            }
                        }
                        EVFILT_TIMER => {
                            if let Some(dl) = ev.deadline_ns {
                                if now >= dl {
                                    fired = true;
                                    out_ev.data = 1;
                                    if ev.flags & EV_ONESHOT != 0 {
                                        ev.deadline_ns = None;
                                    } else {
                                        let mult = if ev.fflags & NOTE_SECONDS != 0 {
                                            1_000_000_000u64
                                        } else if ev.fflags & NOTE_USECONDS != 0 {
                                            1_000u64
                                        } else if ev.fflags & NOTE_NSECONDS != 0 {
                                            1u64
                                        } else {
                                            1_000_000u64
                                        };
                                        let period = (ev.data.max(1) as u64).saturating_mul(mult);
                                        ev.deadline_ns = Some(now.saturating_add(period));
                                    }
                                } else {
                                    next_timer = Some(next_timer.map_or(dl, |m| m.min(dl)));
                                }
                            }
                        }
                        EVFILT_READ | EVFILT_WRITE => {
                            let fd = ev.ident as i32;
                            if let Some((_, file, pe)) = polled_fds.iter().find(|(f, _, _)| *f == fd) {
                                let want = if ev.filter == EVFILT_READ {
                                    poly_vfs::PollEvents::READABLE
                                        | poly_vfs::PollEvents::HUP
                                        | poly_vfs::PollEvents::ERR
                                } else {
                                    poly_vfs::PollEvents::WRITABLE | poly_vfs::PollEvents::ERR
                                };
                                if pe.intersects(want) {
                                    fired = true;
                                    out_ev.data = 1;
                                    if pe.intersects(poly_vfs::PollEvents::HUP) {
                                        out_ev.flags |= EV_EOF;
                                    }
                                } else {
                                    watch_files.push((Arc::clone(file), want));
                                }
                            }
                        }
                        EVFILT_MACHPORT => {
                            let port = ev.ident as u32;
                            let rcv_msg = (ev.fflags & poly_mach::consts::msg::MACH_RCV_MSG != 0)
                                && ev.ext[0] != 0
                                && ev.ext[1] > 0;
                            if rcv_msg {
                                if let Some((kr, bytes)) =
                                    crate::xnu_mach::port_try_receive(process.pid, port, ev.ext[1] as u32, ev.fflags)
                                {
                                    fired = true;
                                    out_ev.fflags = kr;
                                    out_ev.data = bytes.len() as i64;
                                    if !bytes.is_empty() {
                                        mach_copies.push((ev.ext[0], bytes));
                                    }
                                }
                            } else if crate::xnu_mach::port_has_message(process.pid, port) {
                                fired = true;
                                out_ev.data = 1;
                            }
                        }
                        _ => {}
                    }
                    if fired {
                        ready.push(out_ev);
                        if ev.flags & EV_ONESHOT != 0 {
                            remove_indices.push(idx);
                        }
                        if ready.len() >= nevents {
                            break;
                        }
                    }
                }
                for idx in remove_indices.into_iter().rev() {
                    q.events.remove(idx);
                }
                if ready.is_empty() {
                    q.waiters.push(Arc::clone(flags_arc));
                }
            }
            for (dst, bytes) in mach_copies {
                user::copy_to_user(dst, &bytes).map_err(|_| errno::EFAULT)?;
            }
            if !ready.is_empty() {
                let n = ready.len().min(nevents);
                for (i, r) in ready.iter().take(n).enumerate() {
                    let mut raw = [0u8; 64];
                    if is_qos {
                        raw[0..8].copy_from_slice(&r.ident.to_le_bytes());
                        raw[8..10].copy_from_slice(&r.filter.to_le_bytes());
                        raw[10..12].copy_from_slice(&r.flags.to_le_bytes());
                        raw[16..24].copy_from_slice(&r.udata.to_le_bytes());
                        raw[24..28].copy_from_slice(&r.fflags.to_le_bytes());
                        raw[32..40].copy_from_slice(&r.data.to_le_bytes());
                    } else {
                        encode_kevent(r, is64, &mut raw[..elem_size]);
                    }
                    user::copy_to_user(eventlist + (i * elem_size) as u64, &raw[..elem_size])
                        .map_err(|_| errno::EFAULT)?;
                }
                return Ok(n);
            }
            if let Some(dl) = deadline_ns
                && now >= dl
            {
                return Ok(0);
            }
            let wait_until = match (deadline_ns, next_timer) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let blocker = ThreadBlocker::new(process, Arc::clone(flags_arc));
            let waker = poly_vfs::Blocker::waker(&blocker);
            let _regs: alloc::vec::Vec<_> = watch_files
                .iter()
                .filter_map(|(f, evs)| f.wait_queue().map(|q| q.register(*evs, Arc::clone(&waker))))
                .collect();
            match process::park(process, flags_arc, wait_until) {
                process::Unparked::Interrupted => return Err(errno::EINTR),
                process::Unparked::Woken | process::Unparked::TimedOut => {}
            }
        }
    };

    match run() {
        Ok(n) => {
            regs.rax = n as u64;
            regs.rflags &= !RFLAGS_CF;
        }
        Err(e) => {
            regs.rax = u64::from(e);
            regs.rflags |= RFLAGS_CF;
        }
    }
    Outcome::Handled
}

fn poly_set_trace_ring_syscall(state: &XnuState, regs: &mut SyscallRegs) -> Outcome {
    let ring_ptr = regs.rdi;
    regs.rflags &= !RFLAGS_CF;
    if ring_ptr != 0 && ring_ptr < 0x0000_8000_0000_0000 {
        let mut rings = state.trace_rings.lock();
        if !rings.contains(&ring_ptr) && rings.len() < 16 {
            rings.push(ring_ptr);
        }
    }
    regs.rax = 0;
    Outcome::Handled
}

fn poly_vm_region_syscall(regs: &mut SyscallRegs) -> Outcome {
    let addr = regs.rdi;
    let out_ptr = regs.rsi;
    regs.rflags &= !RFLAGS_CF;
    let Some(memory) = user::current_memory() else {
        regs.rax = 1; // KERN_INVALID_ADDRESS
        return Outcome::Handled;
    };
    // Skip `__PAGEZERO` (`start == 0` with zero prot/max_prot) to match macOS `vm_region_64`.
    let found = memory
        .regions()
        .into_iter()
        .find(|v| v.end > addr && !(v.start == 0 && v.prot.bits() == 0 && v.max_prot.bits() == 0));
    let Some(v) = found else {
        regs.rax = 1; // KERN_INVALID_ADDRESS
        return Outcome::Handled;
    };
    let (shared, is_file) = match &v.backing {
        crate::user::memory::Backing::File { shared, .. } => (u32::from(*shared), 1u32),
        crate::user::memory::Backing::Anonymous => (0u32, 0u32),
    };
    let mut out = [0u8; 32];
    out[0..8].copy_from_slice(&v.start.to_le_bytes());
    out[8..16].copy_from_slice(&(v.end - v.start).to_le_bytes());
    out[16..20].copy_from_slice(&(u32::from(v.prot.bits())).to_le_bytes());
    out[20..24].copy_from_slice(&(u32::from(v.max_prot.bits())).to_le_bytes());
    out[24..28].copy_from_slice(&shared.to_le_bytes());
    out[28..32].copy_from_slice(&is_file.to_le_bytes());
    if user::copy_to_user(out_ptr, &out).is_err() {
        regs.rax = 1; // KERN_INVALID_ADDRESS
    } else {
        regs.rax = 0; // KERN_SUCCESS
    }
    Outcome::Handled
}

/// Poly-private XNU syscall `SYS_POLY_DLOPEN` (`0x5000_0001`):
/// `rdi = path_ptr`, `rsi = path_len`, `rdx = out_block_ptr`.
/// Returns `root_index` in `rax` (carry clear) and writes the read-only
/// `DlopenData` block address (or 0 if already loaded) to `*out_block_ptr`.
fn poly_dlopen_syscall(state: &XnuState, regs: &mut SyscallRegs) -> Outcome {
    let path_ptr = regs.rdi;
    let path_len = regs.rsi as usize;
    let out_ptr = regs.rdx;
    let run = || -> Result<(u64, u64), u32> {
        if path_len == 0 || path_len > 4096 {
            return Err(errno::EINVAL);
        }
        let mut buf = alloc::vec![0u8; path_len];
        user::copy_from_user(&mut buf, path_ptr).map_err(|_| errno::EFAULT)?;
        let path = core::str::from_utf8(&buf).map_err(|_| errno::EINVAL)?;
        let memory = user::current_memory().ok_or(errno::ENOMEM)?;
        let mut job = DlopenJob { state, memory, path, result: None };
        let addr = &raw mut job as usize;
        let tid = thread::spawn_named("xnu-dlopen", dlopen_job, addr).map_err(|_| errno::ENOMEM)?;
        let _ = thread::join(tid);
        job.result.take().unwrap_or(Err(errno::ENOMEM))
    };
    match run() {
        Ok((root, block)) => {
            if out_ptr != 0 && user::copy_to_user(out_ptr, &block.to_le_bytes()).is_err() {
                regs.rax = u64::from(errno::EFAULT);
                regs.rflags |= RFLAGS_CF;
            } else {
                regs.rax = root;
                regs.rflags &= !RFLAGS_CF;
            }
        }
        Err(e) => {
            regs.rax = u64::from(e);
            regs.rflags |= RFLAGS_CF;
        }
    }
    Outcome::Handled
}
