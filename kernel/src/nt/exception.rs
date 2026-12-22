//! The kernel side of NT exception dispatch (ADR 0068): a CPU exception in
//! an NT thread, or `NtRaiseException`, reaches the process's user-mode
//! dispatcher; `NtContinue` loads a `CONTEXT`; an unhandled exception ends
//! the process with the exception code.
//!
//! Everything that decides — the exception code and parameters, the frame
//! on the user stack, the dispatcher's registers, whether the exception can
//! be delivered at all — is `poly_personality_nt::exception`'s, host-tested.
//! Here the trap frame and FPU state become a `CONTEXT` and back, and an
//! unhandled exception's process is ended (with a backtrace of the user
//! stack in the log, walked by `poly-seh` through the image's `.pdata`).

use super::{Kernel, with};
use crate::process::{ExitStatus, Process};
use crate::sync::Mutex;
use crate::user::{self, Fault, UserRegs};
use alloc::string::String;
use alloc::vec::Vec;
use poly_ntobj::{NtStatus, ProcessId, ThreadRef};
use poly_personality_nt::exception::{self as nt_exception, CpuFault};
use poly_personality_nt::exec::{TEB_STACK_BASE, TEB_STACK_LIMIT};
use poly_seh::context::{
    CONTEXT_CONTROL, CONTEXT_FLOATING_POINT, CONTEXT_FULL, CONTEXT_INTEGER, CONTEXT_SEGMENTS, FLT_SAVE_MX_CSR,
    FLT_SAVE_SIZE,
};
use poly_seh::{BadAddress, Context, ExceptionRecord, Memory, Modules, StackLimits};

/// What a service or fault asked of the exception side, acted on when it
/// returns.
#[derive(Default)]
pub(super) struct Pending {
    /// RAX to return to user mode with, all 64 bits (a loaded context).
    pub rax: Option<u64>,
    /// An exception nobody handles: the process ends with its code.
    /// Boxed: [`Kernel`] is in the frame of every service and fault.
    pub unhandled: Option<alloc::boxed::Box<(ExceptionRecord, Context)>>,
}

/// An unhandled exception, kept for the kernel tests: the process, the
/// code and the return addresses of the stack walk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unhandled {
    pub pid: u32,
    pub code: u32,
    pub address: u64,
    pub frames: Vec<u64>,
}

static LAST_UNHANDLED: Mutex<Option<Unhandled>> = Mutex::new(None);

/// The last unhandled NT exception (kernel tests).
pub fn last_unhandled() -> Option<Unhandled> {
    LAST_UNHANDLED.lock().clone()
}

/// x87 + SSE state bits of an XSAVE header's XSTATE_BV (Intel SDM Vol. 1
/// §13.4.2), set so the legacy region of a loaded image is used.
const XSTATE_LEGACY: u64 = 0b11;
/// Where the XSAVE header (XSTATE_BV first) follows the legacy region.
const XSAVE_HEADER: usize = 512;

/// The running thread's registers as a `CONTEXT` (`CONTEXT_FULL |
/// CONTEXT_SEGMENTS`): the trap frame and the FPU legacy region.
fn current_context() -> Context {
    let r = user::registers();
    let mut c = Context {
        context_flags: CONTEXT_FULL | CONTEXT_SEGMENTS,
        seg_cs: r.cs as u16,
        seg_ss: r.ss as u16,
        // 64-bit user code has one data selector; DS, ES, FS and GS read
        // as SS (FS and GS bases are what matters, and GS is the TEB).
        seg_ds: r.ss as u16,
        seg_es: r.ss as u16,
        seg_fs: r.ss as u16,
        seg_gs: r.ss as u16,
        eflags: r.rflags as u32,
        rip: r.rip,
        ..Context::default()
    };
    c.gpr =
        [r.rax, r.rcx, r.rdx, r.rbx, r.rsp, r.rbp, r.rsi, r.rdi, r.r8, r.r9, r.r10, r.r11, r.r12, r.r13, r.r14, r.r15];
    if let Some((image, _)) = user::fpu_image()
        && image.len() >= FLT_SAVE_SIZE
    {
        c.flt_save.copy_from_slice(&image[..FLT_SAVE_SIZE]);
        c.mx_csr = u32::from_le_bytes(image[FLT_SAVE_MX_CSR..FLT_SAVE_MX_CSR + 4].try_into().expect("4 bytes"));
    }
    c
}

/// Apply the groups `flags` selects of `ctx` to the trap frame `r`.
fn apply(r: &mut UserRegs, ctx: &Context, flags: u32) {
    if flags & CONTEXT_CONTROL == CONTEXT_CONTROL {
        r.rip = ctx.rip;
        r.rsp = ctx.rsp();
        r.rflags = u64::from(ctx.eflags);
    }
    if flags & CONTEXT_INTEGER == CONTEXT_INTEGER {
        let g = &ctx.gpr;
        (r.rax, r.rcx, r.rdx, r.rbx, r.rbp, r.rsi, r.rdi) = (g[0], g[1], g[2], g[3], g[5], g[6], g[7]);
        (r.r8, r.r9, r.r10, r.r11, r.r12, r.r13, r.r14, r.r15) = (g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15]);
    }
}

/// `NtKernel::load_context` for the running thread: the FPU legacy state
/// first (refused, changing nothing, if it would fault), then the
/// registers. Returns the RAX to return with, if the integer group was
/// loaded.
pub(super) fn load(ctx: &Context, flags: u32) -> Result<Option<u64>, NtStatus> {
    if flags & CONTEXT_FLOATING_POINT == CONTEXT_FLOATING_POINT {
        let (mut image, _) = user::fpu_image().ok_or(poly_ntobj::status::STATUS_UNSUCCESSFUL)?;
        image[..FLT_SAVE_SIZE].copy_from_slice(&ctx.flt_save);
        image[FLT_SAVE_MX_CSR..FLT_SAVE_MX_CSR + 4].copy_from_slice(&ctx.mx_csr.to_le_bytes());
        if image.len() >= XSAVE_HEADER + 8 {
            let bv = u64::from_le_bytes(image[XSAVE_HEADER..XSAVE_HEADER + 8].try_into().expect("8 bytes"));
            image[XSAVE_HEADER..XSAVE_HEADER + 8].copy_from_slice(&(bv | XSTATE_LEGACY).to_le_bytes());
        }
        user::load_fpu(&image).map_err(|_| poly_ntobj::status::STATUS_INVALID_PARAMETER)?;
    }
    let mut regs = user::registers();
    apply(&mut regs, ctx, flags);
    user::set_registers(&regs).map_err(|_| poly_ntobj::status::STATUS_UNSUCCESSFUL)?;
    Ok((flags & CONTEXT_INTEGER == CONTEXT_INTEGER).then_some(ctx.gpr[0]))
}

/// Up to 16 bytes of code at `rip`, as many as can be read.
fn code_at(rip: u64) -> Vec<u8> {
    let mut out = Vec::new();
    for i in 0..16u64 {
        let mut b = [0u8; 1];
        match rip.checked_add(i) {
            Some(a) if user::copy_from_user(&mut b, a).is_ok() => out.push(b[0]),
            _ => break,
        }
    }
    out
}

/// A CPU exception the running thread of NT process `process` caused in
/// ring 3 (from `user::fault`, interrupts on). Returns `true` if the thread
/// goes on in its process's dispatcher, `false` if the process has no NT
/// state (a bare record: the caller kills the thread). An exception that
/// cannot be delivered ends the process here.
pub fn fault(process: &Process, fault: &Fault) -> bool {
    let Some(memory) = user::current_memory() else { return false };
    if !super::is_nt_process(process.pid) {
        return false;
    }
    let tid = ThreadRef(u64::from(user::current_tid().unwrap_or(process.pid)));
    // What the memory model said about this page fault (resolve_fault).
    let stashed = with(|s| s.ctl.get_mut(&tid).and_then(|c| c.page_fault.take()));
    let page = match (fault.address, fault.page) {
        (Some(_), Some(user::FaultError::Bus)) => Some(NtStatus(poly_seh::consts::STATUS_IN_PAGE_ERROR)),
        (Some(addr), _) => stashed.filter(|(at, _)| *at == addr).map(|(_, status)| status),
        _ => None,
    };
    let code = code_at(fault.rip);
    // On the heap: an exception that cannot be delivered is walked for its
    // backtrace below this frame, reading user memory that can fault
    // again, and every frame of that path counts against the thread's
    // 16 KiB stack (ADR 0061, 0091).
    // The kernel's heap may be out of frames (it shares them with user memory): then the process
    // ends with `STATUS_NO_MEMORY` instead of the whole kernel (ADR 0188).
    let mut ctx: Vec<Context> = Vec::new();
    if ctx.try_reserve_exact(1).is_err() {
        drop((code, memory));
        end_out_of_memory(ProcessId(process.pid), tid);
    }
    ctx.push(current_context());
    let mut k = Kernel::new(ProcessId(process.pid), tid, memory);
    {
        let cpu =
            CpuFault { vector: fault.vector, error_code: fault.error_code, address: fault.address, page, code: &code };
        nt_exception::dispatch_fault(&mut k, &cpu, &mut ctx[0]);
    }
    drop(code);
    drop(ctx);
    finish(k);
    true
}

/// The kernel could not allocate what delivering an exception needs: end the calling thread's
/// process with `STATUS_NO_MEMORY` (`ntstatus.h`). Nothing is allocated on the way.
#[cold]
#[inline(never)]
fn end_out_of_memory(pid: ProcessId, tid: ThreadRef) -> ! {
    const STATUS_NO_MEMORY: u32 = 0xC000_0017;
    crate::kprintln!("nt: pid {} t{}: kernel out of memory delivering an exception; the process ends", pid.0, tid.0);
    with(|s| {
        if let Some(c) = s.ctl.get_mut(&tid) {
            c.exit_status = Some(NtStatus(STATUS_NO_MEMORY));
        }
    });
    let status = ExitStatus::Exited(STATUS_NO_MEMORY as u8);
    if let Some(process) = user::current_process() {
        process.group_exit(status);
    }
    user::end_thread(status, STATUS_NO_MEMORY as usize)
}

/// After a service or a fault, with the calling thread's [`Kernel`]: end
/// the process for an unhandled exception (never returns then; `k` and its
/// memory reference are dropped first, as the thread does not come back),
/// else give back the RAX a loaded context asked for.
pub(super) fn finish(mut k: Kernel) -> Option<u64> {
    if k.seh.unhandled.is_none() {
        return k.seh.rax.take();
    }
    end_after_unhandled(k)
}

/// [`finish`] for an unhandled exception, out of line so that the record
/// and context it takes out are not in the frame of every caller.
#[cold]
#[inline(never)]
fn end_after_unhandled(mut k: Kernel) -> ! {
    let unhandled = k.seh.unhandled.take().expect("checked by finish");
    let frames = backtrace(&k, &unhandled.1);
    let regs = unhandled.1.gpr;
    // 64 quadwords of the user stack at the fault, for reading the call chain off the return
    // addresses in them (Chrome's bring-up, ADR 0155).
    // The thread's TLS pointer array (`TEB.ThreadLocalStoragePointer`, gs:[0x58]) and its first
    // slots: the implicit TLS of the modules loaded.
    let teb = with(|s| s.processes.get(&k.pid)?.thread(k.tid).map(|t| t.teb)).unwrap_or(0);
    let tls: Vec<u64> = {
        let read = |base: u64, off: u64| {
            let at = base.checked_add(off)?;
            let mut b = [0u8; 8];
            user::copy_from_user(&mut b, at).ok().map(|()| u64::from_le_bytes(b))
        };
        let array = read(teb, 0x58).unwrap_or(0);
        // And the PEB: its address, ImageBaseAddress (+0x10), Ldr (+0x18), ProcessParameters (+0x20).
        let peb = read(teb, 0x60).unwrap_or(0);
        let mut v = alloc::vec![
            teb,
            array,
            peb,
            read(peb, 0x10).unwrap_or(0),
            read(peb, 0x18).unwrap_or(0),
            read(peb, 0x20).unwrap_or(0)
        ];
        // The first 0x1d0 bytes of the PEB, after the fields above.
        v.extend((0..58u64).map(|i| read(peb, 8 * i).unwrap_or(u64::MAX)));
        if array != 0 {
            v.extend((0..6u64).map(|i| read(array, 8 * i).unwrap_or(u64::MAX)));
        }
        v
    };
    let mut structures: Vec<alloc::string::String> =
        poly_personality_nt::diag::describe(&|at, buf| user::copy_from_user(buf, at).is_ok(), teb);
    let mut stack = alloc::vec![0u8; 1024];
    let words: Vec<u64> = if user::copy_from_user(&mut stack, regs[4]).is_ok() {
        stack.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().expect("8 bytes"))).collect()
    } else {
        Vec::new()
    };
    let (pid, tid) = (k.pid, k.tid);
    // Nothing on the heap is left behind: the thread does not come back.
    let record = unhandled.0;
    drop(unhandled);
    drop(k);
    // What the exception's parameters point at: a language runtime's exception object (Delphi's
    // 0x0EEDFADE carries one) says its class by its first word and its message by a text field.
    for (i, &p) in record.parameters().iter().enumerate() {
        if !(0x1_0000..0xffff_ffff).contains(&p) {
            continue;
        }
        let mut b = [0u8; 64];
        if user::copy_from_user(&mut b, p).is_err() {
            continue;
        }
        let hex: alloc::string::String = b.iter().map(|x| alloc::format!("{x:02x}")).collect();
        structures.push(alloc::format!("parameter {i} {p:#x}: {hex}"));
        for (j, d) in b.chunks_exact(4).take(8).enumerate() {
            let d = u64::from(u32::from_le_bytes([d[0], d[1], d[2], d[3]]));
            if d < 0x1_0000 {
                continue;
            }
            // A Delphi `UnicodeString`: code page and element size (2), reference count, length, then units.
            let mut head = [0u8; 12];
            if user::copy_from_user(&mut head, d - 12).is_err() {
                continue;
            }
            let (size, len) =
                (u16::from_le_bytes([head[2], head[3]]), u32::from_le_bytes([head[8], head[9], head[10], head[11]]));
            if size == 2 && (1..=400).contains(&len) {
                let mut units = alloc::vec![0u8; len as usize * 2];
                if user::copy_from_user(&mut units, d).is_ok() {
                    let text: alloc::vec::Vec<u16> =
                        units.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                    structures.push(alloc::format!(
                        "parameter {i} field +{:#x} is the text {:?}",
                        4 * j,
                        alloc::string::String::from_utf16_lossy(&text)
                    ));
                }
            }
        }
    }
    structures.push(alloc::format!("teb, tls array, peb, image base, ldr, params, first tls slots {tls:x?}"));
    drop(tls);
    end_unhandled(pid, tid, &record, frames, regs, words, structures)
}

/// `poly.nt.exceptions`: log an exception that is being handed to the running thread's
/// dispatcher: where it was raised (module and offset), the registers, and `words` quadwords of
/// the stack with the code addresses and the text found in them. Everything is on the heap (the
/// thread's kernel stack is 16 KiB) and freed before the thread goes back to user mode.
pub(super) fn report_delivered(
    pid: ProcessId,
    tid: ThreadRef,
    record: &ExceptionRecord,
    ctx: &Context,
    words: usize,
    memory: usize,
) {
    use poly_personality_nt::diag;
    let read = |at: u64, buf: &mut [u8]| user::copy_from_user(buf, at).is_ok();
    let teb = with(|s| s.processes.get(&pid)?.thread(tid).map(|t| t.teb)).unwrap_or(0);
    let modules = if crate::arch::user::compat() { diag::modules32(&read, teb) } else { diag::modules(&read, teb) };
    let rsp = ctx.rsp();
    // Whole pages may be missing above the stack's top: read a quadword at a time.
    let mut stack: Vec<u64> = Vec::with_capacity(words);
    for i in 0..words as u64 {
        let mut b = [0u8; 8];
        if !read(rsp.wrapping_add(8 * i), &mut b) {
            break;
        }
        stack.push(u64::from_le_bytes(b));
    }
    let at = diag::Raised { pid: pid.0, tid: tid.0, code: record.code, address: record.address };
    // A 32-bit thread's stack is read as 32-bit words, and its registers are the low halves.
    let compat = crate::arch::user::compat();
    let stack: Vec<u64> = if compat { stack.iter().flat_map(|&w| [w & 0xffff_ffff, w >> 32]).collect() } else { stack };
    for line in
        diag::exception_report_words(&at, record.parameters(), &ctx.gpr, &stack, &modules, if compat { 4 } else { 8 })
    {
        crate::kprintln!("{line}");
    }
    if memory != 0 {
        let text: Vec<String> = diag::referenced_text(&read, &stack, &modules)
            .into_iter()
            .map(|(i, t)| alloc::format!("+{:#x} {t}", i * 8))
            .collect();
        if !text.is_empty() {
            crate::kprintln!("nt-exc: pid {} tid {} text the stack points to: {}", at.pid, at.tid, text.join(", "));
        }
    }
    drop(stack);
    super::apitrace::dump_ring();
    if memory != 0 {
        // What the thread's last calls left below its stack pointer.
        let mut below: Vec<u64> = Vec::with_capacity(diag::STALE_WORDS);
        for i in 1..=diag::STALE_WORDS as u64 {
            let mut b = [0u8; 8];
            below.push(if read(rsp.wrapping_sub(8 * i), &mut b) { u64::from_le_bytes(b) } else { 0 });
        }
        if let Some(line) = diag::stale_code(&at, &below, &modules) {
            crate::kprintln!("{line}");
        }
        let text: Vec<String> = diag::referenced_text(&read, &below, &modules)
            .into_iter()
            .map(|(i, t)| alloc::format!("-{:#x} {t}", (i + 1) * 8))
            .collect();
        if !text.is_empty() {
            crate::kprintln!("nt-exc: pid {} tid {} text its last calls point to: {}", at.pid, at.tid, text.join(", "));
        }
        // The nearest of those quadwords as they are: the locals of the last call.
        for (i, line) in below.chunks(4).take(24).enumerate() {
            let words: Vec<String> = line.iter().map(|w| alloc::format!("{w:016x}")).collect();
            crate::kprintln!(
                "nt-exc: pid {} tid {} below -{:#06x}: {}",
                at.pid,
                at.tid,
                (i * 4 + 1) * 8,
                words.join(" ")
            );
        }
    }
    if memory != 0 {
        // `poly.nt.exceptions.mem`: what the registers point to, a line at a time (a line that
        // cannot be read, an unmapped page, is left out).
        for (name, pointer) in diag::pointer_registers(&ctx.gpr) {
            let start = (pointer - (memory as u64 / 4).min(pointer)) & !(diag::MEMORY_LINE as u64 - 1);
            let end = pointer.saturating_add(memory as u64);
            let mut line = [0u8; diag::MEMORY_LINE];
            let mut address = start;
            while address < end {
                if read(address, &mut line) {
                    crate::kprintln!("{}", diag::memory_line(&at, name, pointer, address, &line));
                }
                address += diag::MEMORY_LINE as u64;
            }
        }
    }
    if record.code == diag::STATUS_STACK_OVERFLOW {
        // What fills the stack: every value up to the stack's base (`NT_TIB.StackBase`,
        // TEB + 8) that points into a module, counted. Read a page at a time.
        let mut b = [0u8; 8];
        let base = if read(teb + TEB_STACK_BASE, &mut b) { u64::from_le_bytes(b) } else { 0 };
        let mut counts: alloc::collections::BTreeMap<u64, u32> = alloc::collections::BTreeMap::new();
        let mut page = alloc::vec![0u8; 4096];
        let mut at_address = rsp & !7;
        while at_address < base && base - rsp <= 64 << 20 {
            let n = (4096 - (at_address & 4095)).min(base - at_address) as usize;
            if read(at_address, &mut page[..n]) {
                for chunk in page[..n].chunks_exact(8) {
                    let value = u64::from_le_bytes(chunk.try_into().expect("8 bytes"));
                    if modules.iter().any(|m| value >= m.base && value - m.base < m.size) {
                        *counts.entry(value).or_insert(0) += 1;
                    }
                }
            }
            at_address += n as u64;
        }
        let counts: Vec<(u64, u32)> = counts.into_iter().collect();
        crate::kprintln!("{}", diag::frequent_addresses(&at, &counts, &modules));
    }
}

/// The running thread's user memory, for walking its stack.
struct UserMemory;

impl Memory for UserMemory {
    fn read(&self, addr: u64, buf: &mut [u8]) -> Result<(), BadAddress> {
        user::copy_from_user(buf, addr).map_err(|_| BadAddress(addr))
    }
}

/// Return addresses of the stack at `ctx`, through the image's `.pdata`.
fn backtrace(k: &Kernel, ctx: &Context) -> Vec<u64> {
    let (image_base, stack) = with(|s| {
        let p = s.processes.get(&k.pid)?;
        let t = p.thread(k.tid)?;
        Some((p.image_base, t.teb))
    })
    .unwrap_or((0, 0));
    let mut headers = alloc::vec![0u8; 0x1000];
    let mut modules = Vec::new();
    // Every module on the loader's list, so a stack walk passes through DLLs too (the
    // executable alone left Chrome's crash with a call chain of guesses, ADR 0155).
    let mut bases = poly_personality_nt::diag::module_bases(&|at, buf| user::copy_from_user(buf, at).is_ok(), stack);
    if image_base != 0 && !bases.contains(&image_base) {
        bases.push(image_base);
    }
    for base in bases {
        if user::copy_from_user(&mut headers, base).is_ok() {
            modules.extend(nt_exception::image_module(base, &headers));
        }
    }
    let read = |at: u64| {
        let mut b = [0u8; 8];
        user::copy_from_user(&mut b, at).ok().map(|()| u64::from_le_bytes(b))
    };
    let high = read(stack + TEB_STACK_BASE).unwrap_or(u64::MAX);
    let low = read(stack + TEB_STACK_LIMIT).map_or(0, |l| l.saturating_sub(0x10_0000));
    let target = Modules { memory: UserMemory, modules, stack: StackLimits { low, high } };
    poly_seh::dispatch::walk(&target, ctx, 32).iter().map(|f| f.pc).collect()
}

/// End the calling thread's process for an unhandled exception: its exit
/// status (and the thread object's) is the exception code, and the
/// thread's exit code (what `thread::join` sees) all 32 bits of it.
fn end_unhandled(
    pid: ProcessId,
    tid: ThreadRef,
    record: &ExceptionRecord,
    frames: Vec<u64>,
    regs: [u64; 16],
    stack: Vec<u64>,
    structures: Vec<alloc::string::String>,
) -> ! {
    crate::kprintln!(
        "nt: pid {} unhandled exception {:#010x} at {:#x}, params {:x?}; frames {:x?}",
        pid.0,
        record.code,
        record.address,
        record.parameters(),
        frames
    );
    // The general registers at the fault (rax rcx rdx rbx rsp rbp rsi rdi r8..r15), for working
    // out which value was null (Chrome's bring-up, ADR 0155).
    crate::kprintln!("nt: pid {} registers {:x?}", pid.0, regs);
    crate::kprintln!("nt: pid {} stack {:x?}", pid.0, stack);
    for line in &structures {
        crate::kprintln!("nt: pid {} {line}", pid.0);
    }
    drop(structures);
    drop(stack);
    *LAST_UNHANDLED.lock() = Some(Unhandled { pid: pid.0, code: record.code, address: record.address, frames });
    let code = NtStatus(record.code);
    with(|s| s.ctl.entry(tid).or_default().exit_status = Some(code));
    let status = ExitStatus::Exited(record.code as u8);
    // The reference is dropped before the thread ends (it never returns).
    if let Some(process) = user::current_process() {
        process.group_exit(status);
    }
    user::end_thread(status, record.code as usize)
}
