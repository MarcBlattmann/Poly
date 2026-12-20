//! Starting an NT process from a PE executable, ending it, and what a CPU
//! exception in it means.
//!
//! The kernel does only what `ntdll` cannot do for itself (ADR 0063,
//! 0071): it maps the executable and our `ntdll`, makes the PEB, the first
//! TEB and stack, and starts the first thread in `ntdll`'s
//! `LdrInitializeThunk`, which binds the executable's imports, runs TLS
//! callbacks and `DllMain`s and calls the entry point:
//!
//! 1. The process gets its handle table and a process object; its first
//!    thread a thread object (`NtCurrentProcess()`, `NtCurrentThread()`).
//! 2. The executable and `ntdll` become image sections, each mapped at its
//!    preferred base, or, if that is taken and it has relocations,
//!    anywhere and relocated (`poly_pe::relocate`). `ntdll` goes second
//!    (its base, `0x7FF0_0000_0000`, is free in a new process).
//! 3. The PEB (one page) and the first TEB (two pages) are private memory,
//!    allocated top down. The stack is a reservation of the image's
//!    `SizeOfStackReserve` (64 KiB at least) with `SizeOfStackCommit`
//!    committed at its top and a guard page below that, so it grows on
//!    demand ([`crate::vm`]).
//! 4. Every thread starts at `ntdll`'s `LdrInitializeThunk` (Poly's own
//!    convention, both sides ours): RDI = its start routine, RSI = its
//!    argument, RDX = the executable's base, RSP 8 bytes below the 16-byte
//!    aligned top of its stack, where a zero return address ends a stack
//!    walk (as after a `call`, Learn: "x64 calling convention"), and GS
//!    based at its TEB. The first thread's routine is the executable's
//!    entry point and its argument the PEB.
//! 5. User APCs are delivered through `ntdll`'s `KiUserApcDispatcher` and
//!    exceptions through its `KiUserExceptionDispatcher` (ADR 0065, 0068):
//!    the kernel takes their addresses from `ntdll`'s export table.
//!
//! # The TEB and PEB the kernel fills in
//!
//! Only fields whose offsets public headers give:
//!
//! | Field | Offset | Header | Value |
//! |---|---|---|---|
//! | `NT_TIB.StackBase` | TEB + 0x08 | `winnt.h` (`NT_TIB`) | top of the stack |
//! | `NT_TIB.StackLimit` | TEB + 0x10 | `winnt.h` | lowest committed stack address above the guard page (moves as the stack grows) |
//! | `NT_TIB.Self` | TEB + 0x30 | `winnt.h` (`NtCurrentTeb` reads `gs:[0x30]`) | the TEB |
//! | `TEB.ProcessEnvironmentBlock` | TEB + 0x60 | `winternl.h` (after `Reserved1[12]`) | the PEB |
//! | `PEB.BeingDebugged` | PEB + 0x02 | `winternl.h` | 0 |
//!
//! Everything else is zero, or `ntdll`'s to fill in (`PEB.Ldr`, the TLS
//! pointer, ADR 0071).

use crate::backend::{Backend, SectionSource};
use crate::consts::*;
use crate::image::ImageSection;
use crate::protect::Protection;
use crate::section::{self, MapView};
use crate::system::{NtProcess, NtSystem, NtThread, Section, SectionKind};
use crate::vm::{ALLOCATION_GRANULARITY, AccessFault, PAGE_SIZE, page_up};
use alloc::vec::Vec;
use core::result::Result;
use poly_ntobj::status::*;
use poly_ntobj::{Handle, NewObject, NtStatus, ObjectId, ObjectType, ThreadRef};

/// Bytes of a TEB (the `winternl.h` layout is 0x1838 bytes on x64).
pub const TEB_SIZE: u64 = 2 * PAGE_SIZE;
pub const TEB_STACK_BASE: u64 = 0x08;
pub const TEB_STACK_LIMIT: u64 = 0x10;
pub const TEB_SELF: u64 = 0x30;
/// `TEB.ClientId` (`winternl.h`): two `HANDLE`s, the process and thread id.
pub const TEB_CLIENT_ID: u64 = 0x40;
pub const TEB_PEB: u64 = 0x60;
/// `TEB.DeallocationStack` (`ntpebteb.h`): the base of the stack's reservation, the low limit
/// `GetCurrentThreadStackLimits` reports.
pub const TEB_DEALLOCATION_STACK: u64 = 0x1478;
pub const PEB_BEING_DEBUGGED: u64 = 0x02;
/// `PEB.ImageBaseAddress` (`winternl.h`): where the executable is mapped. Programs read it
/// straight from the PEB (Chrome's `chrome_elf.dll` does; with 0 it faulted at address 0x10).
pub const PEB_IMAGE_BASE_ADDRESS: u64 = 0x10;
/// The x64 PEB's pointer-sized field at 0x2D8 (no public name: `winternl.h` ends at `SessionId`,
/// 0x2C0): on Windows a pointer to a private, committed, zero-filled read-write region of 8 KiB
/// of its own, present in a just-created suspended process (specs/windows/apps/chrome/
/// s2-interception.md, `NtQueryInformationProcess` rule `peb_0x2d8_*`). Chrome's sandbox broker
/// writes into the field of some of its targets from outside; nothing reads it back.
pub const PEB_SLOT_2D8: u64 = 0x2D8;
/// The size of the region [`PEB_SLOT_2D8`] points to.
pub const PEB_SLOT_2D8_SIZE: u64 = 0x2000;

/// The `ntdll` exports the kernel enters (ADR 0071).
pub const NTDLL_THREAD_START: &[u8] = b"LdrInitializeThunk";
pub const NTDLL_APC_DISPATCHER: &[u8] = b"KiUserApcDispatcher";
pub const NTDLL_EXCEPTION_DISPATCHER: &[u8] = b"KiUserExceptionDispatcher";

/// Where `ntdll`'s entry points are, as RVAs (read from its export table).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NtdllEntries {
    pub thread_start: u32,
    pub apc_dispatcher: u32,
    pub exception_dispatcher: u32,
}

impl NtdllEntries {
    /// The three exports of the `ntdll` image `image`; each must be code in
    /// the image (not a forwarder). A DLL without them is not our `ntdll`:
    /// `STATUS_INVALID_IMAGE_FORMAT`.
    pub fn of(image: &ImageSection) -> Result<NtdllEntries, NtStatus> {
        let held = image.image.held().ok_or(STATUS_INVALID_IMAGE_FORMAT)?;
        let pe = poly_pe::Pe::parse_mapped(held).map_err(|_| STATUS_INVALID_IMAGE_FORMAT)?;
        let exports = pe.exports().ok().flatten().ok_or(STATUS_INVALID_IMAGE_FORMAT)?;
        let rva = |name: &[u8]| match exports.by_name(name) {
            Ok(Some(poly_pe::ExportTarget::Rva(r))) if u64::from(r) < image.size => Ok(r),
            _ => Err(STATUS_INVALID_IMAGE_FORMAT),
        };
        Ok(NtdllEntries {
            thread_start: rva(NTDLL_THREAD_START)?,
            apc_dispatcher: rva(NTDLL_APC_DISPATCHER)?,
            exception_dispatcher: rva(NTDLL_EXCEPTION_DISPATCHER)?,
        })
    }
}

/// Where a new process's first thread starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessStart {
    /// The thread's starting RIP: `ntdll`'s `LdrInitializeThunk`, which
    /// calls [`Self::start_routine`] with [`Self::argument`].
    pub entry: u64,
    pub rsp: u64,
    /// The image entry point, called as `start_routine(argument)`.
    pub start_routine: u64,
    /// Its argument (the PEB, for the first thread).
    pub argument: u64,
    /// The GS base.
    pub teb: u64,
    pub peb: u64,
    pub image_base: u64,
    /// The executable was moved from its preferred base.
    pub relocated: bool,
    /// Where `ntdll` is mapped.
    pub ntdll_base: u64,
    pub stack_base: u64,
    pub stack_limit: u64,
    /// A 32-bit process (ADR 0186): the thread runs in compatibility mode with FS (not GS)
    /// based at its TEB, and its start arguments are on its stack ([`crate::wow64`]).
    pub wow64: bool,
}

/// Where a new thread of a running process starts ([`create_thread`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadStart {
    /// The thread's starting RIP (`ntdll`'s `LdrInitializeThunk`).
    pub entry: u64,
    pub rsp: u64,
    /// The user start routine, called as `start_routine(argument)`.
    pub start_routine: u64,
    pub argument: u64,
    /// The GS base (the new thread's TEB).
    pub teb: u64,
    pub stack_base: u64,
    pub stack_limit: u64,
    /// A thread of a 32-bit process (see [`ProcessStart::wow64`]).
    pub wow64: bool,
    /// What `LdrInitializeThunk` gets in RDX: the executable's base, with bit 0 set when the
    /// loader is not to tell the DLLs about the thread (`THREAD_CREATE_FLAGS_SKIP_THREAD_ATTACH`).
    /// A thread made in a process whose first thread has not run yet starts the process's loader
    /// with it (`ntdll`'s `start.rs`).
    pub exe_base: u64,
}

/// The stack reserve and initial commit of a new thread, from what `NtCreateThreadEx` was given
/// (`StackSize` = `commit`, `MaximumStackSize` = `reserve`, 0 = not given) and the image's
/// defaults (specs/windows/ntdll.dll/NtCreateThreadEx.yaml, `stack_sizes`;
/// kernel32.dll/CreateRemoteThread.yaml, `stack`):
///
/// - the reserve is the image's unless `reserve` is at least 64 KiB and larger than `commit`;
///   then it is `reserve` rounded up to 64 KiB (the allocation granularity);
/// - the commit is `commit`, or the image's when 0;
/// - a commit as large as the reserve or larger makes the reserve the commit rounded up to
///   1 MiB, all of it committed (Learn, "Thread Stack Size": "If the specified commit size is
///   larger than the default reserve size, the reserve size is the specified commit size rounded
///   up to the nearest multiple of 1 MB").
///
/// A size that cannot be rounded (all ones) is `STATUS_INVALID_PARAMETER`.
pub fn stack_sizes(
    default_reserve: u64,
    default_commit: u64,
    commit: u64,
    reserve: u64,
) -> Result<(u64, u64), NtStatus> {
    const MIB: u64 = 0x10_0000;
    let round = |v: u64, to: u64| v.checked_add(to - 1).map(|x| x & !(to - 1)).ok_or(STATUS_INVALID_PARAMETER);
    let commit = round(if commit == 0 { default_commit } else { commit }, PAGE_SIZE)?;
    let asked = reserve;
    let reserve = round(asked, ALLOCATION_GRANULARITY)?;
    let mut reserve = if asked >= ALLOCATION_GRANULARITY && asked > commit { reserve } else { default_reserve };
    if commit >= reserve {
        reserve = round(commit, MIB)?;
        return Ok((reserve, reserve));
    }
    Ok((reserve, commit))
}

/// A thread's stack, laid out in the process's address space.
struct ThreadStack {
    /// The reservation's base.
    alloc: u64,
    /// The top of the stack (highest committed address + 1).
    top: u64,
    /// The lowest committed stack page above the guard page.
    limit: u64,
}

/// Reserve a stack of `reserve` bytes with `commit` committed at its top and
/// a guard page below that, top down, in `proc`'s address space.
fn make_stack(
    proc: &mut NtProcess,
    b: &mut dyn Backend,
    reserve: u64,
    commit: u64,
    top_down: bool,
) -> Result<ThreadStack, NtStatus> {
    let reserve = page_up(reserve.max(ALLOCATION_GRANULARITY)).ok_or(STATUS_INVALID_IMAGE_FORMAT)?;
    let commit = page_up(commit.max(PAGE_SIZE)).ok_or(STATUS_INVALID_IMAGE_FORMAT)?;
    // A commit of the whole reserve leaves no guard page: the stack cannot grow, and need not
    // (Learn, "Thread Stack Size": a commit above the reserve makes the reserve as large).
    let whole = commit >= reserve;
    let commit = if whole { reserve } else { commit.min(reserve - 2 * PAGE_SIZE) };
    let rw = PAGE_READWRITE;
    let (alloc, size) =
        proc.vm.allocate(b, 0, reserve, 0, MEM_RESERVE | if top_down { MEM_TOP_DOWN } else { 0 }, rw)?;
    let top = alloc + size;
    let limit = top - commit;
    proc.vm.allocate(b, limit, commit, 0, MEM_COMMIT, rw)?;
    if !whole {
        proc.vm.allocate(b, limit - PAGE_SIZE, PAGE_SIZE, 0, MEM_COMMIT, rw | PAGE_GUARD)?;
    }
    // Every thread's stack grows through its guard page, not only the
    // first thread's (ADR 0091).
    proc.vm.set_stack(alloc);
    Ok(ThreadStack { alloc, top, limit })
}

/// Write a thread's TEB: the `NT_TIB` stack fields and self pointer, the
/// `ClientId`, and the PEB pointer (the fields ADR 0063 and 0065 list), at
/// the offsets of the process's layout (a 32-bit TEB has 4-byte pointers and
/// starts its SEH chain empty, `ExceptionList` = -1, ADR 0186).
fn write_teb(
    b: &mut dyn Backend,
    l: &poly_rtl::layout::Layout,
    teb: u64,
    peb: u64,
    stack: &ThreadStack,
    client: crate::kernel::ClientId,
) -> Result<(), NtStatus> {
    let n = l.ptr as usize;
    let mut tib = [0u8; 0x68];
    let mut put = |at: u64, v: u64| tib[at as usize..][..n].copy_from_slice(&v.to_le_bytes()[..n]);
    if l.ptr == 4 {
        put(l.teb_exception_list, 0xFFFF_FFFF);
    }
    put(l.teb_stack_base, stack.top);
    put(l.teb_stack_limit, stack.limit);
    put(l.teb_self, teb);
    put(l.teb_client_id, u64::from(client.process.0));
    put(l.teb_client_id + l.ptr, client.thread.0);
    put(l.teb_peb, peb);
    b.write(teb, &tib[..(l.teb_peb + l.ptr) as usize])?;
    b.write(teb + l.teb_deallocation_stack, &stack.alloc.to_le_bytes()[..n])
}

/// Map `image` as an image section view in `proc` (at its preferred base,
/// or relocated anywhere); `file_object`, if any, is referenced by the
/// section. Returns the view's base and the image's preferred base.
fn map_image(
    sys: &mut NtSystem,
    proc: &mut NtProcess,
    b: &mut dyn Backend,
    mut image: ImageSection,
    file_object: Option<ObjectId>,
    thread: ThreadRef,
    name: Option<(Vec<u16>, Vec<u16>)>,
) -> Result<(u64, u64), NtStatus> {
    image.name = name;
    map_image_arc(sys, proc, b, alloc::sync::Arc::new(image), file_object, thread)
}

fn map_image_arc(
    sys: &mut NtSystem,
    proc: &mut NtProcess,
    b: &mut dyn Backend,
    image: alloc::sync::Arc<ImageSection>,
    file_object: Option<ObjectId>,
    thread: ThreadRef,
) -> Result<(u64, u64), NtStatus> {
    let source = SectionSource::Image(image.image.clone());
    let backing = b.create_section(&source)?;
    if let Some(f) = file_object {
        sys.objects.reference(f)?;
    }
    let protect = Protection::new(PAGE_EXECUTE_WRITECOPY, false).expect("valid");
    let (size, preferred) = (image.size, image.image_base());
    let key = sys.add_section(Section {
        size,
        protect,
        attributes: SEC_IMAGE,
        backing,
        kind: SectionKind::Image { image, file: file_object },
        chosen_base: None,
    });
    let new = NewObject::Opaque { kind: ObjectType::Section, cookie: key, signaled: None, parse: false };
    let section_object = match sys.objects.new_object(new, thread) {
        Ok(id) => id,
        Err(e) => {
            sys.remove_section(key, b);
            return Err(e);
        }
    };
    let req = MapView {
        section: Handle::NULL,
        base: 0,
        zero_bits: 0,
        commit_size: 0,
        offset: None,
        view_size: 0,
        inherit: VIEW_SHARE,
        allocation_type: 0,
        protect: PAGE_EXECUTE_WRITECOPY,
    };
    let mapped = section::map_section(sys, proc, b, section_object, &req, true);
    // The view holds its own reference; the section goes with the view.
    let _ = sys.objects.dereference(section_object);
    sys.reap(b);
    Ok((mapped?.base, preferred))
}

/// Set up `proc` (new, empty) to run the PE executable `file` in its
/// first thread `thread`, with our `ntdll` (the DLL file `ntdll`) mapped
/// beside it; `file_object` is the executable's File object, if the kernel
/// made one (the image section references it). `b` is the new process's
/// memory. On failure the caller ends the process with [`process_exit`].
pub fn start_process(
    sys: &mut NtSystem,
    proc: &mut NtProcess,
    b: &mut dyn Backend,
    file: &[u8],
    ntdll: &[u8],
    file_object: Option<ObjectId>,
    thread: ThreadRef,
) -> Result<ProcessStart, NtStatus> {
    start_process_from(sys, proc, b, file, ntdll, file_object, thread, None)
}

/// [`start_process`] for a process whose handle table starts with the
/// inheritable handles of `inherit_from` at the same values (ADR 0089:
/// `CreateProcessW`'s `bInheritHandles`; Learn: "Handle Inheritance"),
/// before any other handle of the new process is made.
#[allow(clippy::too_many_arguments)] // what a new process is made of
pub fn start_process_from(
    sys: &mut NtSystem,
    proc: &mut NtProcess,
    b: &mut dyn Backend,
    file: &[u8],
    ntdll: &[u8],
    file_object: Option<ObjectId>,
    thread: ThreadRef,
    inherit_from: Option<poly_ntobj::ProcessId>,
) -> Result<ProcessStart, NtStatus> {
    let image = ImageSection::from_file(file)?;
    start_process_listed(sys, proc, b, image, ntdll, file_object, thread, inherit_from, None)
}

/// [`start_process_from`] for an executable already laid out as an image
/// section (a big one reads its pages from its file as they are touched,
/// ADR 0155), inheriting only the handles of `only` (ADR 0169).
#[allow(clippy::too_many_arguments)] // what a new process is made of
pub fn start_process_listed(
    sys: &mut NtSystem,
    proc: &mut NtProcess,
    b: &mut dyn Backend,
    image: ImageSection,
    ntdll: &[u8],
    file_object: Option<ObjectId>,
    thread: ThreadRef,
    inherit_from: Option<poly_ntobj::ProcessId>,
    only: Option<&[Handle]>,
) -> Result<ProcessStart, NtStatus> {
    let om = &mut sys.objects;
    om.create_process_with(proc.pid, inherit_from, only)?;
    let pobj =
        NewObject::Opaque { kind: ObjectType::Process, cookie: proc.pid.0.into(), signaled: Some(false), parse: false };
    let pid_object = om.new_object(pobj, thread)?;
    proc.object = Some(pid_object);
    om.set_process_object(proc.pid, pid_object)?;

    // A PE32 executable runs in a 32-bit process (ADR 0186): its address space ends at 2 GiB,
    // or 4 GiB if it is large-address aware, and it gets the i686 `ntdll`.
    if image.is_x86() {
        if sys.ntdll32.is_empty() {
            return Err(STATUS_INVALID_IMAGE_FORMAT);
        }
        proc.wow64 = true;
        proc.vm = crate::vm::VirtualMemory::with_range(
            crate::vm::LOWEST_ADDRESS,
            crate::wow64::address_end(image.info.file_header.characteristics),
        );
    }
    let l = proc.layout();
    let ntdll_bytes = if proc.wow64 { sys.ntdll32 } else { ntdll };
    let ntdll_path = if proc.wow64 { crate::wow64::NTDLL_PATH } else { "C:\\Windows\\System32\\ntdll.dll" };
    let ntdll_name = sys.io.dos_file_name(&ntdll_path.encode_utf16().collect::<Vec<u16>>());
    let cache_slot = usize::from(proc.wow64);
    let (ntdll, entries) = match &sys.ntdll_cache[cache_slot] {
        Some(c)
            if c.ptr == ntdll_bytes.as_ptr() as usize && c.len == ntdll_bytes.len() && c.image.name == ntdll_name =>
        {
            (alloc::sync::Arc::clone(&c.image), c.entries)
        }
        _ => {
            let mut parsed = ImageSection::from_file(ntdll_bytes)?;
            let entries = NtdllEntries::of(&parsed)?;
            parsed.name = ntdll_name;
            let image = alloc::sync::Arc::new(parsed);
            sys.ntdll_cache[cache_slot] = Some(crate::system::CachedNtdll {
                ptr: ntdll_bytes.as_ptr() as usize,
                len: ntdll_bytes.len(),
                image: alloc::sync::Arc::clone(&image),
                entries,
            });
            (image, entries)
        }
    };
    let subsystem = image.info.optional.subsystem;
    let (entry_rva, reserve, commit) = (
        u64::from(image.info.entry_point()),
        image.info.optional.size_of_stack_reserve,
        image.info.optional.size_of_stack_commit,
    );
    let image_name = proc.image_name.clone();
    let (image_base, preferred) = map_image(sys, proc, b, image, file_object, thread, image_name)?;
    let (ntdll_base, _) = map_image_arc(sys, proc, b, ntdll, None, thread)?;
    proc.thread_start = ntdll_base + u64::from(entries.thread_start);
    proc.apc_dispatcher = ntdll_base + u64::from(entries.apc_dispatcher);
    proc.exception_dispatcher = ntdll_base + u64::from(entries.exception_dispatcher);
    proc.ntdll_base = ntdll_base;

    let rw = PAGE_READWRITE;
    // Top down in a 64-bit process. A 32-bit one's space ends right above `KUSER_SHARED_DATA`
    // (0x7FFE0000), which the kernel maps after this: bottom up there.
    let anywhere_top = if proc.wow64 { MEM_RESERVE | MEM_COMMIT } else { MEM_RESERVE | MEM_COMMIT | MEM_TOP_DOWN };
    let (peb, _) = proc.vm.allocate(b, 0, PAGE_SIZE, 0, anywhere_top, rw)?;
    let (teb, _) = proc.vm.allocate(b, 0, TEB_SIZE, 0, anywhere_top, rw)?;
    b.write(peb + l.peb_image_base, &image_base.to_le_bytes()[..l.ptr as usize])?;
    if !proc.wow64 {
        let (slot, _) = proc.vm.allocate(b, 0, PEB_SLOT_2D8_SIZE, 0, anywhere_top, rw)?;
        b.write(peb + PEB_SLOT_2D8, &slot.to_le_bytes())?;
    }

    let stack = make_stack(proc, b, reserve, commit, false)?;
    let client = crate::kernel::ClientId { process: proc.pid, thread };
    write_teb(b, &l, teb, peb, &stack, client)?;
    let start_routine = image_base + entry_rva;
    let rsp = if proc.wow64 {
        crate::wow64::start_esp(b, stack.top, [start_routine, peb, image_base])?
    } else {
        start_rsp(b, &stack)?
    };

    let tobj = NewObject::Opaque { kind: ObjectType::Thread, cookie: thread.0, signaled: Some(false), parse: false };
    let thread_object = sys.objects.new_object(tobj, thread)?;
    sys.objects.set_thread_object(thread, Some(thread_object))?;
    sys.thread_records.insert(
        thread,
        crate::system::ThreadRecord { process: proc.pid, exit: None, hidden: false, affinity: None, ideal: None },
    );
    proc.threads.push(NtThread {
        thread,
        object: thread_object,
        teb,
        stack: stack.alloc,
        start: start_routine,
        base_priority: 0,
    });
    proc.peb = peb;
    proc.image_base = image_base;
    proc.subsystem = subsystem;
    proc.default_stack_reserve = reserve;
    proc.default_stack_commit = commit;

    Ok(ProcessStart {
        entry: proc.thread_start,
        rsp,
        start_routine,
        argument: peb,
        teb,
        peb,
        image_base,
        relocated: image_base != preferred,
        ntdll_base,
        stack_base: stack.top,
        stack_limit: stack.limit,
        wow64: proc.wow64,
    })
}

/// Map `KUSER_SHARED_DATA` (`poly_kernelbase::kuser`, ADR 0155) read-only at 0x7FFE0000 in `proc`,
/// filled from `facts`. Programs read the OS version, processor features and clock there directly;
/// a process without the page faults on the first such read.
pub fn map_user_shared_data(
    proc: &mut NtProcess,
    b: &mut dyn Backend,
    facts: &poly_kernelbase::kuser::Facts,
) -> Result<(), NtStatus> {
    use poly_kernelbase::kuser;
    let (base, size) = (kuser::ADDRESS, kuser::SIZE as u64);
    proc.vm.allocate(b, base, size, 0, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE)?;
    b.write(base, &kuser::page(facts))?;
    proc.vm.protect(b, base, size, PAGE_READONLY)?;
    Ok(())
}

/// [`start_process`] for a process another one creates
/// (`NtCreateUserProcess`, ADR 0079), with its process parameters
/// ([`crate::params::write`]) and, with `inherit_from`, its creator's
/// inheritable handles ([`start_process_from`], ADR 0089). On failure the
/// caller ends the process with [`process_exit`].
#[allow(clippy::too_many_arguments)] // what a new process is made of
pub fn start_child(
    sys: &mut NtSystem,
    proc: &mut NtProcess,
    b: &mut dyn Backend,
    image: ImageSection,
    ntdll: &[u8],
    params: &crate::params::Parameters,
    thread: ThreadRef,
    inherit_from: Option<poly_ntobj::ProcessId>,
) -> Result<ProcessStart, NtStatus> {
    let ps = start_process_listed(sys, proc, b, image, ntdll, None, thread, inherit_from, None)?;
    crate::params::write(proc, b, ps.peb, params)?;
    Ok(ps)
}

/// Handles in `caller`'s table to the new process `pid` and its first
/// thread `thread`, with the given access (`NtCreateUserProcess`).
pub fn child_handles(
    sys: &mut NtSystem,
    caller: &poly_ntobj::Caller,
    pid: poly_ntobj::ProcessId,
    thread: ThreadRef,
    process_access: u32,
    thread_access: u32,
) -> Result<(Handle, Handle), NtStatus> {
    let p = sys.objects.process_object(pid).ok_or(STATUS_INVALID_CID)?;
    let t = sys.objects.thread_object(thread).ok_or(STATUS_INVALID_CID)?;
    let ph = sys.objects.open_by_pointer(caller, p, process_access, 0)?;
    match sys.objects.open_by_pointer(caller, t, thread_access, 0) {
        Ok(th) => Ok((ph, th)),
        Err(e) => {
            let _ = sys.objects.close(caller, ph);
            Err(e)
        }
    }
}

/// A thread's first RSP: the zero return address at the top of its stack
/// (see the module documentation).
fn start_rsp(b: &mut dyn Backend, stack: &ThreadStack) -> Result<u64, NtStatus> {
    let rsp = stack.top - 8;
    b.write(rsp, &0u64.to_le_bytes())?;
    Ok(rsp)
}

/// Create a new thread in the running process `proc`, with id `thread`: its
/// stack, its TEB, and its thread object (waitable, signalled at exit). The
/// kernel then starts it in ring 3 at the returned [`ThreadStart`]. The
/// image's stack sizes are the default when the request gives none. The
/// caller (the kernel) owns actually spawning the ring-3 thread and, on
/// failure there, calling [`thread_exit`] to undo this.
pub fn create_thread(
    sys: &mut NtSystem,
    proc: &mut NtProcess,
    b: &mut dyn Backend,
    req: &crate::kernel::ThreadCreate,
    thread: ThreadRef,
) -> Result<ThreadStart, NtStatus> {
    let (reserve, commit) =
        stack_sizes(proc.default_stack_reserve, proc.default_stack_commit, req.stack_commit, req.stack_reserve)?;
    let anywhere_top = MEM_RESERVE | MEM_COMMIT | MEM_TOP_DOWN;
    let (teb, _) = proc.vm.allocate(b, 0, TEB_SIZE, 0, anywhere_top, PAGE_READWRITE)?;
    // A thread another process makes here (`CreateRemoteThread`) takes its stack from the top,
    // as its TEB: in a process whose loader has not run yet, a stack low down would move the
    // DLLs the loader places in the first free space (`kernelbase.dll`, and Chrome's DLLs), and
    // the creator passes addresses it found in its own process.
    let stack = match make_stack(proc, b, reserve, commit, req.process.is_some()) {
        Ok(s) => s,
        Err(e) => {
            proc.vm.free(b, teb, 0, MEM_RELEASE).ok();
            return Err(e);
        }
    };
    // It grows through its guard page like the first thread's (Learn:
    // "Thread Stack Size").
    proc.vm.set_stack(stack.alloc);
    let client = crate::kernel::ClientId { process: proc.pid, thread };
    let l = proc.layout();
    write_teb(b, &l, teb, peb_of(proc), &stack, client)?;
    let exe_base = proc.image_base | u64::from(req.skip_attach);
    let rsp = if proc.wow64 {
        crate::wow64::start_esp(b, stack.top, [req.start_routine, req.argument, exe_base])?
    } else {
        start_rsp(b, &stack)?
    };

    let tobj = NewObject::Opaque { kind: ObjectType::Thread, cookie: thread.0, signaled: Some(false), parse: false };
    let thread_object = sys.objects.new_object(tobj, thread)?;
    sys.objects.set_thread_object(thread, Some(thread_object))?;
    sys.thread_records.insert(
        thread,
        crate::system::ThreadRecord {
            process: proc.pid,
            exit: None,
            hidden: req.hide_from_debugger,
            affinity: None,
            ideal: None,
        },
    );
    proc.threads.push(NtThread {
        thread,
        object: thread_object,
        teb,
        stack: stack.alloc,
        start: req.start_routine,
        base_priority: 0,
    });

    Ok(ThreadStart {
        entry: proc.thread_start,
        rsp,
        start_routine: req.start_routine,
        argument: req.argument,
        teb,
        stack_base: stack.top,
        stack_limit: stack.limit,
        wow64: proc.wow64,
        exe_base,
    })
}

fn peb_of(proc: &NtProcess) -> u64 {
    proc.peb
}

/// A thread of `proc` has ended with `status`: signal its thread object,
/// remember its exit status, free its stack and TEB, and drop the process's
/// reference to its object (a held handle keeps it alive and signalled).
/// Returns whether it was the process's last thread (then the caller runs
/// [`process_exit`]).
pub fn thread_exit(
    sys: &mut NtSystem,
    proc: &mut NtProcess,
    b: &mut dyn Backend,
    thread: ThreadRef,
    status: NtStatus,
) -> bool {
    let Some(pos) = proc.threads.iter().position(|t| t.thread == thread) else {
        return proc.threads.is_empty();
    };
    let t = proc.threads.remove(pos);
    proc.exited.insert(thread, status);
    if let Some(r) = sys.thread_records.get_mut(&thread) {
        r.exit = Some(status);
    }
    // Its windows, queue and timers go (ADR 0128).
    sys.win32k.thread_exited(&mut sys.objects, proc.pid.0, thread.0 as u32);
    // Tell the dispatcher the thread is gone (abandon its mutants, drop its
    // waits), then signal its object so waiters on it wake.
    sys.objects.thread_terminated(thread);
    sys.objects.forget_thread_token(thread);
    sys.winsta.thread_exited(&mut sys.objects, thread);
    let _ = sys.objects.set_signaled(t.object, true);
    let _ = sys.objects.set_thread_object(thread, None);
    let _ = sys.objects.dereference(t.object);
    // Free the thread's stack and TEB (its own, not shared).
    proc.vm.free(b, t.stack, 0, MEM_RELEASE).ok();
    proc.vm.free(b, t.teb, 0, MEM_RELEASE).ok();
    sys.reap(b);
    if proc.threads.is_empty() {
        proc.exit_status.get_or_insert(status);
    }
    proc.threads.is_empty()
}

/// The process has ended (its last thread is going): drop its views'
/// section references, its threads' and its own objects, and close every
/// handle in its table. Its memory itself goes with the kernel's memory
/// map; `b` is only used to free section pages.
pub fn process_exit(sys: &mut NtSystem, proc: &mut NtProcess, b: &mut dyn Backend) {
    // What it still had committed leaves the system's charge (ADR 0250).
    proc.commit.refund(core::mem::take(&mut proc.commit_charged));
    sys.job_process_exited(proc.pid, proc.exit_status.unwrap_or(STATUS_SUCCESS));
    sys.win32k.process_exited(&mut sys.objects, proc.pid.0);
    sys.consent.process_exited(&mut sys.objects, proc.pid);
    sys.winsta.process_exited(&mut sys.objects, proc.pid);
    for a in proc.vm.clear() {
        if let Some(v) = a.view() {
            let _ = sys.objects.dereference(v.object);
        }
    }
    for t in core::mem::take(&mut proc.threads) {
        // A thread that never ran (its process ended first) ends with the process's status.
        if let Some(r) = sys.thread_records.get_mut(&t.thread) {
            r.exit.get_or_insert(proc.exit_status.unwrap_or(STATUS_SUCCESS));
        }
        sys.objects.forget_thread_token(t.thread);
        sys.winsta.thread_exited(&mut sys.objects, t.thread);
        let _ = sys.objects.set_thread_object(t.thread, None);
        let _ = sys.objects.set_signaled(t.object, true);
        let _ = sys.objects.dereference(t.object);
    }
    let _ = sys.objects.destroy_process(proc.pid);
    sys.objects.forget_process_token(proc.pid);
    if let Some(p) = proc.object.take() {
        // Kept while a handle keeps the object (`GetExitCodeProcess`);
        // `NtSystem::reap` forgets it with the object.
        sys.process_exits.insert(proc.pid, proc.exit_status.unwrap_or(STATUS_SUCCESS));
        let _ = sys.objects.set_signaled(p, true);
        let _ = sys.objects.dereference(p);
    }
    sys.reap(b);
}

/// A page fault at `addr` that the kernel's memory map could not resolve:
/// a guard page fires (and a stack grows: the thread's TEB gets its new
/// `StackLimit`), or it is an access violation.
///
/// The stack that grows is the one the faulting thread's TEB names
/// (`NT_TIB.StackBase`, `winnt.h`) as well as a stack Poly made: a program
/// that runs a thread on memory it allocated itself and points the TEB at
/// it (the MSYS2 runtime does, ADR 0194) gets the growth Learn's "Thread
/// Stack Size" describes there too.
pub fn access_fault(proc: &mut NtProcess, b: &mut dyn Backend, thread: ThreadRef, addr: u64) -> AccessFault {
    let stack_base = proc.thread(thread).and_then(|t| {
        let mut v = [0u8; 8];
        b.read(t.teb + TEB_STACK_BASE, &mut v).ok().map(|()| u64::from_le_bytes(v))
    });
    let fault = proc.vm.access_fault_in_stack(b, addr, stack_base);
    if let AccessFault::StackGrown { limit } = fault
        && let Some(t) = proc.thread(thread)
    {
        let l = proc.layout();
        let _ = b.write(t.teb + l.teb_stack_limit, &limit.to_le_bytes()[..l.ptr as usize]);
    }
    fault
}

/// The exception code a CPU exception in user mode raises (the
/// `EXCEPTION_*` values of `winbase.h` are these `ntstatus.h` codes; which
/// vector raises which is from the Intel SDM's exception list and Learn's
/// `EXCEPTION_RECORD` descriptions). A general protection fault (a
/// privileged instruction or a non-canonical address) is
/// `STATUS_ACCESS_VIOLATION` for now; to be confirmed by the spec agent.
pub fn exception_status(vector: u8) -> NtStatus {
    match vector {
        0 => NtStatus(0xC000_0094),       // STATUS_INTEGER_DIVIDE_BY_ZERO
        1 => NtStatus(0x8000_0004),       // STATUS_SINGLE_STEP
        3 => NtStatus(0x8000_0003),       // STATUS_BREAKPOINT
        4 => NtStatus(0xC000_0095),       // STATUS_INTEGER_OVERFLOW
        5 => NtStatus(0xC000_008C),       // STATUS_ARRAY_BOUNDS_EXCEEDED
        6 => NtStatus(0xC000_001D),       // STATUS_ILLEGAL_INSTRUCTION
        16 | 19 => NtStatus(0xC000_0090), // STATUS_FLOAT_INVALID_OPERATION
        17 => NtStatus(0x8000_0002),      // STATUS_DATATYPE_MISALIGNMENT
        _ => STATUS_ACCESS_VIOLATION,
    }
}
