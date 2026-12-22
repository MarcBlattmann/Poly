//! Win32 Fibers (`fibersapi.h` / `winbase.h` / `winnt.h`):
//! `IsThreadAFiber`, `ConvertThreadToFiber`, `ConvertThreadToFiberEx`,
//! `ConvertFiberToThread`, `CreateFiber`, `CreateFiberEx`, `DeleteFiber`,
//! and `SwitchToFiber`.
//!
//! Written strictly from Microsoft Learn public documentation and `winnt.h`
//! (`NT_TIB`: `ExceptionList`, `StackBase`, `StackLimit`, `FiberData`) so
//! 32-bit and 64-bit Windows apps (including 32-bit Chrome's large-stack fiber
//! trampoline) can convert threads to fibers, allocate fiber stacks, and switch
//! contexts cleanly.

use core::ptr;

#[cfg_attr(target_arch = "x86", link(name = "kernelbase", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernelbase", kind = "raw-dylib"))]
unsafe extern "system" {
    fn LocalAlloc(flags: u32, bytes: usize) -> *mut u8;
    fn LocalFree(mem: *mut u8) -> *mut u8;
    fn SetLastError(error: u32);
    fn VirtualAlloc(addr: *mut u8, size: usize, alloc_type: u32, protect: u32) -> *mut u8;
    fn VirtualFree(addr: *mut u8, size: usize, free_type: u32) -> i32;
    fn ExitThread(code: u32) -> !;
}

/// `winerror.h`: `ERROR_NOT_ENOUGH_MEMORY`, `ERROR_INVALID_PARAMETER`, `ERROR_ALREADY_FIBER`.
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_ALREADY_FIBER: u32 = 1280;

/// `winnt.h`: `MEM_COMMIT | MEM_RESERVE`, `MEM_RELEASE`, `PAGE_READWRITE`.
const MEM_COMMIT_RESERVE: u32 = 0x3000;
const MEM_RELEASE: u32 = 0x8000;
const PAGE_READWRITE: u32 = 0x04;

/// Default fiber stack reserve size (1 MiB) and 64 KiB granularity.
const DEFAULT_STACK_RESERVE: usize = 1 << 20;
const MAX_STACK_RESERVE: usize = 64 << 20;
const STACK_GRANULARITY: usize = 64 << 10;

/// `NT_TIB` and `TEB` byte offsets (`winnt.h`, matching `poly_rtl::layout`).
#[cfg(target_arch = "x86")]
const TEB_EXCEPTION_LIST: usize = 0x00;
#[cfg(target_arch = "x86")]
const TEB_STACK_BASE: usize = 0x04;
#[cfg(target_arch = "x86")]
const TEB_STACK_LIMIT: usize = 0x08;
#[cfg(target_arch = "x86")]
const TEB_FIBER_DATA: usize = 0x10;
#[cfg(target_arch = "x86")]
const TEB_DEALLOCATION_STACK: usize = 0xE0C;

#[cfg(target_arch = "x86_64")]
const TEB_EXCEPTION_LIST: usize = 0x00;
#[cfg(target_arch = "x86_64")]
const TEB_STACK_BASE: usize = 0x08;
#[cfg(target_arch = "x86_64")]
const TEB_STACK_LIMIT: usize = 0x10;
#[cfg(target_arch = "x86_64")]
const TEB_FIBER_DATA: usize = 0x20;
#[cfg(target_arch = "x86_64")]
const TEB_DEALLOCATION_STACK: usize = 0x1478;

/// Saved state of a Win32 fiber.
///
/// `parameter` MUST stay at offset 0: `winnt.h`'s inline `GetFiberData()`
/// reads `*(PVOID *)GetCurrentFiber()`.
#[repr(C)]
struct Fiber {
    parameter: *mut u8,
    exception_list: usize,
    stack_base: usize,
    stack_limit: usize,
    deallocation_stack: usize,
    alloc_base: *mut u8,
    start: usize,
    sp: usize,
}

#[cfg(target_arch = "x86")]
#[inline]
fn teb() -> usize {
    let p: usize;
    // SAFETY: `fs:[0x18]` is `NT_TIB.Self` in every 32-bit Windows thread.
    unsafe { core::arch::asm!("mov {}, fs:[0x18]", out(reg) p, options(nostack, readonly, preserves_flags)) };
    p
}

#[cfg(target_arch = "x86_64")]
#[inline]
fn teb() -> usize {
    let p: usize;
    // SAFETY: `gs:[0x30]` is `NT_TIB.Self` in every 64-bit Windows thread.
    unsafe { core::arch::asm!("mov {}, gs:[0x30]", out(reg) p, options(nostack, readonly, preserves_flags)) };
    p
}

#[inline]
unsafe fn teb_read(t: usize, offset: usize) -> usize {
    // SAFETY: `t` is the current thread's valid TEB and `offset` is a valid pointer-aligned field.
    unsafe { *((t + offset) as *const usize) }
}

#[inline]
unsafe fn teb_write(t: usize, offset: usize, val: usize) {
    // SAFETY: `t` is the current thread's valid TEB and `offset` is a valid pointer-aligned field.
    unsafe { *((t + offset) as *mut usize) = val };
}

#[inline]
fn current_fiber() -> *mut Fiber {
    // SAFETY: `TEB_FIBER_DATA` is `NT_TIB.FiberData`, initialized to 0 for new threads.
    unsafe { teb_read(teb(), TEB_FIBER_DATA) as *mut Fiber }
}

/// Entry routine called by [`fiber_entry`] on a newly created fiber's stack.
extern "C" fn fiber_run() -> ! {
    let cur = current_fiber();
    if cur.is_null() {
        // SAFETY: terminates the current thread cleanly.
        unsafe { ExitThread(0) };
    }
    // SAFETY: `cur` was allocated by `CreateFiberEx` and set as `NT_TIB.FiberData` before switching.
    let (start, param) = unsafe { ((*cur).start, (*cur).parameter) };
    if start != 0 {
        // SAFETY: `start` is the caller-supplied `LPFIBER_START_ROUTINE`.
        let entry: unsafe extern "system" fn(*mut u8) = unsafe { core::mem::transmute(start) };
        // SAFETY: invoking the fiber's start function with its caller-supplied parameter.
        unsafe { entry(param) };
    }
    // Per Microsoft Learn ("CreateFiber"): returning from a fiber's start function exits the thread.
    // SAFETY: terminates the current thread cleanly.
    unsafe { ExitThread(0) }
}

#[cfg(target_arch = "x86")]
const INITIAL_FRAME_BYTES: usize = 5 * 4;

#[cfg(target_arch = "x86_64")]
const INITIAL_FRAME_BYTES: usize = 160 + 9 * 8;

#[cfg(target_arch = "x86")]
#[unsafe(naked)]
unsafe extern "C" fn switch_stack(_old_sp: *mut usize, _new_sp: usize) {
    core::arch::naked_asm!(
        "push ebp",
        "push ebx",
        "push esi",
        "push edi",
        "mov eax, [esp + 20]",
        "mov [eax], esp",
        "mov esp, [esp + 24]",
        "pop edi",
        "pop esi",
        "pop ebx",
        "pop ebp",
        "ret",
    );
}

#[cfg(target_arch = "x86")]
#[unsafe(naked)]
unsafe extern "C" fn fiber_entry() -> ! {
    core::arch::naked_asm!("and esp, -16", "call {run}", "ud2", run = sym fiber_run);
}

#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
unsafe extern "C" fn switch_stack(_old_sp: *mut usize, _new_sp: usize) {
    core::arch::naked_asm!(
        "push rbp",
        "push rbx",
        "push rsi",
        "push rdi",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "sub rsp, 160",
        "movups [rsp + 0], xmm6",
        "movups [rsp + 16], xmm7",
        "movups [rsp + 32], xmm8",
        "movups [rsp + 48], xmm9",
        "movups [rsp + 64], xmm10",
        "movups [rsp + 80], xmm11",
        "movups [rsp + 96], xmm12",
        "movups [rsp + 112], xmm13",
        "movups [rsp + 128], xmm14",
        "movups [rsp + 144], xmm15",
        "mov [rcx], rsp",
        "mov rsp, rdx",
        "movups xmm6, [rsp + 0]",
        "movups xmm7, [rsp + 16]",
        "movups xmm8, [rsp + 32]",
        "movups xmm9, [rsp + 48]",
        "movups xmm10, [rsp + 64]",
        "movups xmm11, [rsp + 80]",
        "movups xmm12, [rsp + 96]",
        "movups xmm13, [rsp + 112]",
        "movups xmm14, [rsp + 128]",
        "movups xmm15, [rsp + 144]",
        "add rsp, 160",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rdi",
        "pop rsi",
        "pop rbx",
        "pop rbp",
        "ret",
    );
}

#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
unsafe extern "C" fn fiber_entry() -> ! {
    core::arch::naked_asm!("and rsp, -16", "sub rsp, 32", "call {run}", "ud2", run = sym fiber_run);
}

/// `IsThreadAFiber` (Learn: `fibersapi.h`): returns `TRUE` (1) if the current thread has been
/// converted to a fiber, `FALSE` (0) otherwise.
#[unsafe(no_mangle)]
pub extern "system" fn IsThreadAFiber() -> i32 {
    i32::from(!current_fiber().is_null())
}

/// `ConvertThreadToFiberEx` (Learn: `winbase.h`): converts the current thread into a fiber and
/// returns the fiber pointer, or `NULL` with `ERROR_ALREADY_FIBER` if it is already a fiber.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ConvertThreadToFiberEx(parameter: *mut u8, _flags: u32) -> *mut u8 {
    let t = teb();
    if !current_fiber().is_null() {
        // SAFETY: `SetLastError` has no preconditions.
        unsafe { SetLastError(ERROR_ALREADY_FIBER) };
        return ptr::null_mut();
    }
    // SAFETY: allocates a `Fiber` struct on the process heap.
    let raw = unsafe { LocalAlloc(0, core::mem::size_of::<Fiber>()) } as *mut Fiber;
    if raw.is_null() {
        // SAFETY: `SetLastError` has no preconditions.
        unsafe { SetLastError(ERROR_NOT_ENOUGH_MEMORY) };
        return ptr::null_mut();
    }
    // SAFETY: `raw` is a fresh writable `Fiber` allocation and `t` is the current thread's TEB.
    unsafe {
        raw.write(Fiber {
            parameter,
            exception_list: teb_read(t, TEB_EXCEPTION_LIST),
            stack_base: teb_read(t, TEB_STACK_BASE),
            stack_limit: teb_read(t, TEB_STACK_LIMIT),
            deallocation_stack: teb_read(t, TEB_DEALLOCATION_STACK),
            alloc_base: ptr::null_mut(),
            start: 0,
            sp: 0,
        });
        teb_write(t, TEB_FIBER_DATA, raw as usize);
    }
    raw as *mut u8
}

/// `ConvertThreadToFiber` (Learn: `winbase.h`): converts the current thread into a fiber.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ConvertThreadToFiber(parameter: *mut u8) -> *mut u8 {
    // SAFETY: delegates directly to `ConvertThreadToFiberEx`.
    unsafe { ConvertThreadToFiberEx(parameter, 0) }
}

/// `ConvertFiberToThread` (Learn: `winbase.h`): converts the current fiber back into a thread.
#[unsafe(no_mangle)]
pub extern "system" fn ConvertFiberToThread() -> i32 {
    let t = teb();
    let cur = current_fiber();
    if cur.is_null() {
        // SAFETY: `SetLastError` has no preconditions.
        unsafe { SetLastError(ERROR_INVALID_PARAMETER) };
        return 0;
    }
    // SAFETY: clears `NT_TIB.FiberData` and frees the fiber record (not the thread's own stack).
    unsafe {
        teb_write(t, TEB_FIBER_DATA, 0);
        LocalFree(cur as *mut u8);
    }
    1
}

/// `CreateFiberEx` (Learn: `winbase.h`): allocates a new fiber and stack without running it.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CreateFiberEx(
    commit_size: usize,
    reserve_size: usize,
    _flags: u32,
    start: usize,
    parameter: *mut u8,
) -> *mut u8 {
    let want = reserve_size.max(commit_size).max(DEFAULT_STACK_RESERVE).min(MAX_STACK_RESERVE);
    let size = (want + STACK_GRANULARITY - 1) & !(STACK_GRANULARITY - 1);
    // SAFETY: allocates a private read-write stack region via `VirtualAlloc`.
    let stack = unsafe { VirtualAlloc(ptr::null_mut(), size, MEM_COMMIT_RESERVE, PAGE_READWRITE) };
    if stack.is_null() {
        // SAFETY: `SetLastError` has no preconditions.
        unsafe { SetLastError(ERROR_NOT_ENOUGH_MEMORY) };
        return ptr::null_mut();
    }
    // SAFETY: allocates a `Fiber` record on the process heap.
    let raw = unsafe { LocalAlloc(0, core::mem::size_of::<Fiber>()) } as *mut Fiber;
    if raw.is_null() {
        // SAFETY: `stack` came from `VirtualAlloc` above.
        unsafe {
            VirtualFree(stack, 0, MEM_RELEASE);
            SetLastError(ERROR_NOT_ENOUGH_MEMORY);
        }
        return ptr::null_mut();
    }
    let top = (stack as usize + size) & !15usize;
    let ret_slot = top - core::mem::size_of::<usize>();
    let init_sp = top - INITIAL_FRAME_BYTES;
    // SAFETY: `stack..stack+size` is freshly committed zeroed RW memory; `ret_slot` lies inside it.
    unsafe {
        (ret_slot as *mut usize).write(fiber_entry as *const () as usize);
        raw.write(Fiber {
            parameter,
            exception_list: if cfg!(target_arch = "x86") { usize::MAX } else { 0 },
            stack_base: top,
            stack_limit: stack as usize,
            deallocation_stack: stack as usize,
            alloc_base: stack,
            start,
            sp: init_sp,
        });
    }
    raw as *mut u8
}

/// `CreateFiber` (Learn: `winbase.h`): allocates a new fiber with default reserve size.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CreateFiber(stack_size: usize, start: usize, parameter: *mut u8) -> *mut u8 {
    // SAFETY: delegates directly to `CreateFiberEx`.
    unsafe { CreateFiberEx(stack_size, 0, 0, start, parameter) }
}

/// `DeleteFiber` (Learn: `winbase.h`): frees a fiber's stack and record, or exits the thread if
/// called on the currently executing fiber.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DeleteFiber(fiber: *mut u8) {
    if fiber.is_null() {
        return;
    }
    let target = fiber as *mut Fiber;
    if target == current_fiber() {
        // SAFETY: per Microsoft Learn, deleting the currently running fiber calls `ExitThread`.
        unsafe { ExitThread(0) };
    }
    // SAFETY: `target` is an inactive fiber previously returned by `CreateFiber(Ex)` or `ConvertThreadToFiber(Ex)`.
    unsafe {
        let stack = (*target).alloc_base;
        if !stack.is_null() {
            VirtualFree(stack, 0, MEM_RELEASE);
        }
        LocalFree(target as *mut u8);
    }
}

/// `SwitchToFiber` (Learn: `winbase.h`): saves the current fiber's registers and TEB stack limits
/// and resumes `fiber`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SwitchToFiber(fiber: *mut u8) {
    let cur = current_fiber();
    let dst = fiber as *mut Fiber;
    if cur.is_null() || dst.is_null() || cur == dst {
        return;
    }
    let t = teb();
    // SAFETY: `cur` and `dst` are valid `Fiber` records on this thread, and `t` is the current TEB.
    unsafe {
        (*cur).exception_list = teb_read(t, TEB_EXCEPTION_LIST);
        (*cur).stack_base = teb_read(t, TEB_STACK_BASE);
        (*cur).stack_limit = teb_read(t, TEB_STACK_LIMIT);
        (*cur).deallocation_stack = teb_read(t, TEB_DEALLOCATION_STACK);

        teb_write(t, TEB_EXCEPTION_LIST, (*dst).exception_list);
        teb_write(t, TEB_STACK_BASE, (*dst).stack_base);
        teb_write(t, TEB_STACK_LIMIT, (*dst).stack_limit);
        teb_write(t, TEB_DEALLOCATION_STACK, (*dst).deallocation_stack);
        teb_write(t, TEB_FIBER_DATA, dst as usize);

        switch_stack(&raw mut (*cur).sp, (*dst).sp);
    }
}
