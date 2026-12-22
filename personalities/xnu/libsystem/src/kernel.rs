//! libsystem_kernel: BSD syscall wrappers, Mach trap wrappers, MIG/Mach
//! helpers, `posix_spawnattr_*` / `posix_spawn_file_actions_*`, and VM page
//! constants (ADR 0258).

use core::ffi::{c_char, c_void};
use poly_libsystem::mach_util::{self, NdrRecord, VM_PAGE_MASK, VM_PAGE_SHIFT, VM_PAGE_SIZE};
use poly_libsystem::spawn::{FileActions, SpawnAttr};

/// A BSD wrapper per (name, number), then the error tail.
macro_rules! bsd {
    ($($name:literal = $num:literal),* $(,)?) => {
        core::arch::global_asm!(
            $(
                concat!(".globl \"_", $name, "\""),
                ".p2align 4",
                concat!("\"_", $name, "\":"),
                concat!("    mov eax, 0x2000000 + ", $num),
                "    mov r10, rcx",
                "    syscall",
                "    jae 2f",
                "    mov rdi, rax",
                "    jmp _poly_cerror",
                "2:",
                "    ret",
            )*
        );
    };
}

/// A Mach trap wrapper per trap, under one or more names.
macro_rules! mach {
    ($($num:literal => [$($name:literal),+]),* $(,)?) => {
        core::arch::global_asm!(
            $(
                $(concat!(".globl \"_", $name, "\""),)+
                ".p2align 4",
                $(concat!("\"_", $name, "\":"),)+
                concat!("    mov eax, 0x1000000 + ", $num),
                "    mov r10, rcx",
                "    syscall",
                "    ret",
            )*
        );
    };
}

bsd! {
    "_exit" = 1, "__exit" = 1,
    "read" = 3, "read$NOCANCEL" = 3,
    "write" = 4, "write$NOCANCEL" = 4, "__write_nocancel" = 4,
    "open" = 5, "open$NOCANCEL" = 5, "__open_nocancel" = 5,
    "close" = 6, "close$NOCANCEL" = 6,
    "wait4" = 7,
    "link" = 9,
    "unlink" = 10,
    "chdir" = 12,
    "chmod" = 15,
    "chown" = 16,
    "getpid" = 20,
    "getuid" = 24,
    "geteuid" = 25,
    "recvmsg" = 27,
    "sendmsg" = 28,
    "accept" = 30,
    "getpeername" = 31,
    "getsockname" = 32,
    "access" = 33,
    "chflags" = 34,
    "kill" = 37,
    "getppid" = 39,
    "dup" = 41,
    "getegid" = 43,
    "getgid" = 47,
    "sigprocmask" = 48,
    "sigpending" = 52,
    "ioctl" = 54,
    "symlink" = 57,
    "readlink" = 58,
    "execve" = 59,
    "umask" = 60,
    "msync" = 65,
    "munmap" = 73,
    "mprotect" = 74,
    "madvise" = 75,
    "mincore" = 78,
    "dup2" = 90,
    "fcntl" = 92,
    "select$1050" = 93,
    "fsync" = 95,
    "socket" = 97,
    "connect" = 98,
    "getpriority" = 100,
    "bind" = 104,
    "setsockopt" = 105,
    "listen" = 106,
    "sigsuspend" = 111,
    "getsockopt" = 118,
    "writev" = 121,
    "fchown" = 123,
    "fchmod" = 124,
    "rename" = 128,
    "flock" = 131,
    "sendto" = 133,
    "shutdown" = 134,
    "socketpair" = 135,
    "mkdir" = 136,
    "rmdir" = 137,
    "utimes" = 138,
    "futimes" = 139,
    "gethostuuid" = 142,
    "setsid" = 147,
    "pread" = 153,
    "pwrite" = 154,
    "csops" = 169,
    "waitid" = 173,
    "pathconf" = 191,
    "getrlimit" = 194,
    "setrlimit" = 195,
    "mmap" = 197,
    "lseek" = 199,
    "ftruncate" = 201,
    "__sysctl" = 202,
    "mlock" = 203,
    "getattrlist" = 220,
    "setattrlist" = 221,
    "fgetattrlist" = 228,
    "poll" = 230,
    "getxattr" = 234,
    "fgetxattr" = 235,
    "setxattr" = 236,
    "fsetxattr" = 237,
    "removexattr" = 238,
    "fremovexattr" = 239,
    "listxattr" = 240,
    "flistxattr" = 241,
    "fsctl" = 242,
    "__posix_spawn" = 244,
    "minherit" = 250,
    "shm_open" = 266,
    "shm_unlink" = 267,
    "sem_open" = 268,
    "sem_close" = 269,
    "sem_unlink" = 270,
    "sem_wait" = 271,
    "sem_trywait" = 272,
    "sem_post" = 273,
    "__sysctlbyname" = 274,
    "__shared_region_check_np" = 294,
    "__psynch_mutexwait" = 301,
    "__psynch_mutexdrop" = 302,
    "__psynch_cvbroad" = 303,
    "__psynch_cvsignal" = 304,
    "__psynch_cvwait" = 305,
    "issetugid" = 327,
    "__proc_info" = 336,
    "stat$INODE64" = 338, "stat64" = 338,
    "fstat$INODE64" = 339, "fstat64" = 339,
    "lstat$INODE64" = 340, "lstat64" = 340,
    "__getdirentries64" = 344,
    "statfs$INODE64" = 345,
    "fstatfs$INODE64" = 346,
    "__bsdthread_create" = 360,
    "kqueue" = 362,
    "kevent" = 363,
    "__bsdthread_register" = 366,
    "kevent64" = 369,
    "__thread_selfid" = 372,
    "__mac_syscall" = 381,
    "fileport_makeport" = 430,
    "fileport_makefd" = 431,
    "guarded_close_np" = 442,
    "change_fdguard_np" = 444,
    "getattrlistbulk" = 461,
    "clonefileat" = 462,
    "openat" = 463,
    "renameat" = 465,
    "fstatat$INODE64" = 470, "fstatat64" = 470,
    "unlinkat" = 472,
    "mkdirat" = 475,
    "renameatx_np" = 488,
    "getentropy" = 500,
    "__ulock_wait" = 515,
    "__ulock_wake" = 516,
    "fclonefileat" = 517,
    "__ulock_wait2" = 544,
}

mach! {
    10 => ["_kernelrpc_mach_vm_allocate_trap", "mach_vm_allocate", "vm_allocate"],
    11 => ["mach_vm_purgable_control"],
    12 => ["_kernelrpc_mach_vm_deallocate_trap", "mach_vm_deallocate", "vm_deallocate"],
    14 => ["_kernelrpc_mach_vm_protect_trap", "mach_vm_protect", "vm_protect"],
    16 => ["_kernelrpc_mach_port_allocate_trap", "mach_port_allocate"],
    18 => ["_kernelrpc_mach_port_deallocate_trap", "mach_port_deallocate"],
    19 => ["_kernelrpc_mach_port_mod_refs_trap", "mach_port_mod_refs"],
    21 => ["_kernelrpc_mach_port_insert_right_trap", "mach_port_insert_right"],
    22 => ["mach_port_insert_member"],
    24 => ["mach_port_construct"],
    26 => ["mach_reply_port"],
    27 => ["thread_self_trap", "mach_thread_self"],
    28 => ["task_self_trap", "mach_task_self"],
    29 => ["host_self_trap", "mach_host_self"],
    31 => ["mach_msg_trap", "mach_msg"],
    33 => ["semaphore_signal_trap", "semaphore_signal"],
    34 => ["semaphore_signal_all_trap", "semaphore_signal_all"],
    35 => ["semaphore_signal_thread_trap", "semaphore_signal_thread"],
    36 => ["semaphore_wait_trap", "semaphore_wait"],
    37 => ["semaphore_wait_signal_trap", "semaphore_wait_signal"],
    38 => ["semaphore_timedwait_trap"],
    39 => ["semaphore_timedwait_signal_trap"],
    46 => ["pid_for_task"],
    61 => ["thread_switch"],
    76 => ["_kernelrpc_mach_port_type_trap", "mach_port_type"],
    77 => ["mach_port_request_notification"],
    89 => ["mach_timebase_info_trap", "mach_timebase_info"],
}

core::arch::global_asm!(
    // posix_spawn(pid, path, file_actions, attrp, argv, envp)
    ".globl _posix_spawn",
    ".p2align 4",
    "_posix_spawn:",
    "    test rdx, rdx",
    "    je 4f",
    "    cmp qword ptr [rdx], 0",
    "    jne 6f",
    "4:",
    "    test rcx, rcx",
    "    je 5f",
    "    cmp qword ptr [rcx], 0",
    "    jne 6f",
    "5:",
    "    xor edx, edx",
    "    mov r10, r8",
    "    mov r8, r9",
    "    mov eax, 0x2000000 + 244",
    "    syscall",
    "    jb 7f",
    "    xor eax, eax",
    "7:",
    "    ret",
    "6:",
    "    mov eax, 22",
    "    ret",
    // pipe(fds): the two descriptors come back in rax and rdx.
    ".globl _pipe",
    ".p2align 4",
    "_pipe:",
    "    push rdi",
    "    mov eax, 0x2000000 + 42",
    "    syscall",
    "    pop rdi",
    "    jae 2f",
    "    mov rdi, rax",
    "    jmp _poly_cerror",
    "2:",
    "    mov dword ptr [rdi], eax",
    "    mov dword ptr [rdi + 4], edx",
    "    xor eax, eax",
    "    ret",
    // semaphore_timedwait(sem, mach_timespec_t {sec, nsec}).
    ".globl _semaphore_timedwait",
    ".p2align 4",
    "_semaphore_timedwait:",
    "    mov edx, esi",
    "    shr rsi, 32",
    "    xchg esi, edx",
    "    mov eax, 0x1000000 + 38",
    "    syscall",
    "    ret",
    // semaphore_timedwait_signal(wait, signal, mach_timespec_t).
    ".globl _semaphore_timedwait_signal",
    ".p2align 4",
    "_semaphore_timedwait_signal:",
    "    mov ecx, edx",
    "    shr rdx, 32",
    "    xchg edx, ecx",
    "    mov r10, rcx",
    "    mov eax, 0x1000000 + 39",
    "    syscall",
    "    ret",
);

// errno: one `int` per thread, a Mach-O thread-local variable.
core::arch::global_asm!(
    ".section __DATA,__thread_vars,thread_local_variables",
    ".p2align 3",
    "_poly_errno:",
    "    .quad _poly_tlv_unbound",
    "    .quad 0",
    "    .quad _poly_errno_init",
    ".tbss _poly_errno_init, 4, 2",
    ".text",
    ".p2align 4",
    "_poly_tlv_unbound:",
    "    ud2",
    ".globl ___error",
    ".p2align 4",
    "___error:",
    "    movq _poly_errno@TLVP(%rip), %rdi",
    "    jmpq *(%rdi)",
    options(att_syntax),
);

unsafe extern "C" {
    pub fn __error() -> *mut i32;
    fn clonefileat(src_dirfd: i32, src: *const c_char, dst_dirfd: i32, dst: *const c_char, flags: u32) -> i32;
    fn mach_reply_port() -> u32;
    fn mach_msg(
        msg: *mut c_void,
        option: u32,
        send_size: u32,
        rcv_size: u32,
        rcv_name: u32,
        timeout: u32,
        notify: u32,
    ) -> i32;
    fn task_self_trap() -> u32;
    fn getpid() -> i32;
    fn __proc_info(callnum: i32, pid: i32, flavor: i32, arg: u64, buffer: *mut c_void, buffersize: i32) -> i32;
}

const AT_FDCWD: i32 = -2;
const KERN_SUCCESS: i32 = 0;
const KERN_INVALID_ARGUMENT: i32 = 4;
const KERN_FAILURE: i32 = 5;
const KERN_NOT_SUPPORTED: i32 = 46;
const MACH_SEND_MSG: u32 = 1;
const MACH_PORT_RIGHT_RECEIVE: u32 = 1;

#[unsafe(no_mangle)]
extern "C" fn poly_cerror(errno: u64) -> i64 {
    crate::set_errno(errno as i32);
    -1
}

/// `mach_absolute_time`: monotonic ticks in nanoseconds (matching x86-64's
/// 1/1 `mach_timebase_info`), derived from BSD `gettimeofday` (116) with a
/// monotonic floor so it never returns 0 or goes backwards.
static LAST_ABS_TIME: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);

#[unsafe(no_mangle)]
extern "C" fn mach_absolute_time() -> u64 {
    let mut tv = [0u8; 16];
    let sample = match crate::raw3(116, tv.as_mut_ptr() as u64, 0, 0) {
        Ok(_) => {
            let sec = u64::from_le_bytes([tv[0], tv[1], tv[2], tv[3], tv[4], tv[5], tv[6], tv[7]]);
            let usec = u32::from_le_bytes([tv[8], tv[9], tv[10], tv[11]]) as u64;
            sec.saturating_mul(1_000_000_000).saturating_add(usec.saturating_mul(1_000)).max(1)
        }
        Err(_) => 1,
    };
    let mut prev = LAST_ABS_TIME.load(core::sync::atomic::Ordering::Relaxed);
    loop {
        let next = sample.max(prev);
        match LAST_ABS_TIME.compare_exchange_weak(
            prev,
            next,
            core::sync::atomic::Ordering::Relaxed,
            core::sync::atomic::Ordering::Relaxed,
        ) {
            Ok(_) => return next,
            Err(cur) => prev = cur,
        }
    }
}

// --------------------------------------------------- Mach data & helpers
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static mut mach_task_self_: u32 = 0;

#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static mut bootstrap_port: u32 = 0;

#[unsafe(no_mangle)]
static NDR_record: NdrRecord = mach_util::NDR_RECORD;

#[unsafe(no_mangle)]
static vm_page_size: usize = VM_PAGE_SIZE;

#[unsafe(no_mangle)]
static vm_page_mask: usize = VM_PAGE_MASK;

#[unsafe(no_mangle)]
static vm_page_shift: i32 = VM_PAGE_SHIFT as i32;

#[unsafe(no_mangle)]
extern "C" fn mach_error_string(kr: i32) -> *const u8 {
    mach_util::mach_error_string(kr)
}

#[unsafe(no_mangle)]
extern "C" fn mig_get_reply_port() -> u32 {
    // SAFETY: Mach trap 26 without arguments.
    unsafe { mach_reply_port() }
}

#[unsafe(no_mangle)]
extern "C" fn mig_dealloc_reply_port(_port: u32) {}

#[unsafe(no_mangle)]
extern "C" fn mig_put_reply_port(_port: u32) {}

#[unsafe(no_mangle)]
unsafe extern "C" fn mach_msg_send(msg: *mut u32) -> i32 {
    if msg.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    // SAFETY: `msgh_size` is the second u32 in `mach_msg_header_t`.
    let send_size = unsafe { *msg.add(1) };
    // SAFETY: forwards to `mach_msg` with `MACH_SEND_MSG`.
    unsafe { mach_msg(msg.cast(), MACH_SEND_MSG, send_size, 0, 0, 0, 0) }
}

#[unsafe(no_mangle)]
extern "C" fn mach_msg_destroy(_msg: *mut c_void) {}

#[unsafe(no_mangle)]
extern "C" fn voucher_mach_msg_set(_msg: *mut c_void) -> bool {
    false
}

#[unsafe(no_mangle)]
unsafe extern "C" fn clonefile(src: *const c_char, dst: *const c_char, flags: u32) -> i32 {
    // SAFETY: delegates to `clonefileat(AT_FDCWD, src, AT_FDCWD, dst, flags)`.
    unsafe { clonefileat(AT_FDCWD, src, AT_FDCWD, dst, flags) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn csr_get_active_config(config: *mut u32) -> i32 {
    if !config.is_null() {
        // SAFETY: caller provides output pointer.
        unsafe { *config = 0 };
    }
    0
}

#[unsafe(no_mangle)]
extern "C" fn __darwin_check_fd_set_overflow(_fd: i32, _buf: *const c_void, _check_for_zero: i32) -> i32 {
    1
}

// -------------------------------------------- Mach port/VM/host/task/thread

#[unsafe(no_mangle)]
unsafe extern "C" fn mach_port_extract_right(
    _task: u32,
    _name: u32,
    _msgt_name: u32,
    _poly: *mut u32,
    _poly_poly: *mut u32,
) -> i32 {
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mach_port_peek(
    _task: u32,
    name: u32,
    _trailer_type: u32,
    request_seqnop: *mut u32,
    msg_sizep: *mut u32,
    msg_idp: *mut i32,
    trailer_infop: *mut u8,
    trailer_sizep: *mut u32,
) -> i32 {
    const MACH_RCV_MSG: u32 = 0x0000_0002;
    const MACH_RCV_LARGE: u32 = 0x0000_0004;
    const MACH_RCV_TIMEOUT: u32 = 0x0000_0100;
    const MACH_RCV_INVALID_NAME: i32 = 0x1000_4002;
    const MACH_RCV_TIMED_OUT: i32 = 0x1000_4003;
    const MACH_RCV_TOO_LARGE: i32 = 0x1000_4004;
    const KERN_INVALID_NAME: i32 = 15;

    let mut hdr = [0u8; 32];
    // SAFETY: `rcv_size = 0` with `MACH_RCV_LARGE | MACH_RCV_TIMEOUT` peeks at
    // the head message header without dequeuing it.
    let kr = unsafe {
        mach_msg(hdr.as_mut_ptr().cast(), MACH_RCV_MSG | MACH_RCV_LARGE | MACH_RCV_TIMEOUT, 0, 0, name, 0, 0)
    };
    if kr == MACH_RCV_TOO_LARGE || kr == KERN_SUCCESS {
        let msg_size = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        let msg_id = i32::from_le_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]);
        // SAFETY: caller provides optional output pointers.
        unsafe {
            if !request_seqnop.is_null() {
                *request_seqnop = 0;
            }
            if !msg_sizep.is_null() {
                *msg_sizep = msg_size;
            }
            if !msg_idp.is_null() {
                *msg_idp = msg_id;
            }
            if !trailer_sizep.is_null() {
                let cap = (*trailer_sizep as usize).min(8);
                if !trailer_infop.is_null() && cap > 0 {
                    core::ptr::write_bytes(trailer_infop, 0, cap);
                }
                *trailer_sizep = cap as u32;
            }
        }
        KERN_SUCCESS
    } else if kr == MACH_RCV_TIMED_OUT {
        KERN_FAILURE
    } else if kr == MACH_RCV_INVALID_NAME {
        KERN_INVALID_NAME
    } else {
        KERN_FAILURE
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mach_port_set_attributes(
    _task: u32,
    _name: u32,
    _flavor: i32,
    _port_info: *const i32,
    _count: u32,
) -> i32 {
    KERN_SUCCESS
}

const MAX_MEM_ENTRIES: usize = 512;

#[derive(Clone, Copy)]
struct MemEntry {
    port: u32,
    fd: i32,
    size: u64,
    last_addr: u64,
    base_off: u64,
    max_prot: i32,
}

impl MemEntry {
    const EMPTY: Self = Self { port: 0, fd: -1, size: 0, last_addr: 0, base_off: 0, max_prot: 0 };
}

static MEM_LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static MEM_SEQ: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);
static MEM_ENTRIES: crate::Global<[MemEntry; MAX_MEM_ENTRIES]> = crate::Global::new([MemEntry::EMPTY; MAX_MEM_ENTRIES]);

fn with_mem_entries<R>(f: impl FnOnce(&mut [MemEntry; MAX_MEM_ENTRIES]) -> R) -> R {
    use core::sync::atomic::Ordering;
    while MEM_LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: protected by `MEM_LOCK`.
    let r = f(unsafe { MEM_ENTRIES.get() });
    MEM_LOCK.store(false, Ordering::Release);
    r
}

unsafe extern "C" {
    fn mach_task_self() -> u32;
    fn mach_port_allocate(task: u32, right: u32, name: *mut u32) -> i32;
    fn mach_port_insert_right(task: u32, name: u32, poly: u32, poly_poly: u32) -> i32;
    fn mach_port_deallocate(task: u32, name: u32) -> i32;
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut c_void;
    fn pwrite(fd: i32, buf: *const c_void, n: usize, off: i64) -> isize;
}

fn create_shm_fd(size: u64) -> Option<i32> {
    use core::sync::atomic::Ordering;
    const O_RDWR_CREAT_TRUNC: i32 = 0x0002 | 0x0200 | 0x0400; // Darwin O_RDWR|O_CREAT|O_TRUNC
    let seq = MEM_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut path = [0u8; 32];
    let prefix = b"/dev/shm/pm_";
    path[..prefix.len()].copy_from_slice(prefix);
    let mut i = prefix.len();
    let mut n = seq;
    let mut digits = [0u8; 20];
    let mut dlen = 0usize;
    loop {
        digits[dlen] = b'0' + (n % 10) as u8;
        dlen += 1;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    for k in (0..dlen).rev() {
        path[i] = digits[k];
        i += 1;
    }
    path[i] = 0;
    // Darwin BSD `open(5)`, `unlink(10)`, `ftruncate(201)`.
    let fd = match crate::raw3(5, path.as_ptr() as u64, O_RDWR_CREAT_TRUNC as u64, 0o600) {
        Ok(f) => f as i32,
        Err(_) => return None,
    };
    let _ = crate::raw3(10, path.as_ptr() as u64, 0, 0);
    if crate::raw3(201, fd as u64, size, 0).is_err() {
        let _ = crate::raw3(6, fd as u64, 0, 0);
        return None;
    }
    Some(fd)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mach_make_memory_entry_64(
    target_task: u32,
    size: *mut u64,
    offset: u64,
    permission: i32,
    object_handle: *mut u32,
    parent_entry: u32,
) -> i32 {
    const MAP_MEM_NAMED_CREATE: i32 = 0x0002_0000;
    const MACH_PORT_RIGHT_RECEIVE: u32 = 1;
    const MACH_MSG_TYPE_MAKE_SEND: u32 = 20;
    if size.is_null() || object_handle.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    // SAFETY: caller provides writable `size` and `object_handle`.
    let raw_size = unsafe { *size };
    let aligned_size = raw_size.next_multiple_of(4096).max(4096);
    let mut port = 0u32;
    // SAFETY: Mach traps `mach_port_allocate` + `mach_port_insert_right`.
    let kr = unsafe {
        let task = mach_task_self();
        let kr1 = mach_port_allocate(task, MACH_PORT_RIGHT_RECEIVE, &mut port);
        if kr1 != KERN_SUCCESS { kr1 } else { mach_port_insert_right(task, port, port, MACH_MSG_TYPE_MAKE_SEND) }
    };
    if kr != KERN_SUCCESS {
        return kr;
    }
    let named_create = (permission & MAP_MEM_NAMED_CREATE) != 0 || (target_task == 0 && parent_entry == 0);
    // Reuse an existing backing fd when creating a sub/ro entry from a `parent_entry`
    // or over an existing mapped address range.
    let existing = if parent_entry != 0 {
        with_mem_entries(|entries| {
            entries.iter().find(|e| e.port == parent_entry).map(|e| (e.fd, e.base_off.saturating_add(offset)))
        })
    } else if !named_create && offset != 0 {
        with_mem_entries(|entries| {
            entries
                .iter()
                .rfind(|e| e.port != 0 && e.last_addr != 0 && offset >= e.last_addr && offset < e.last_addr + e.size)
                .map(|e| (e.fd, e.base_off.saturating_add(offset - e.last_addr)))
        })
    } else {
        None
    };
    let (fd, base_off) = if let Some((src_fd, src_off)) = existing {
        (src_fd, src_off)
    } else {
        let Some(new_fd) = create_shm_fd(aligned_size) else {
            // SAFETY: clean up port.
            unsafe {
                let _ = mach_port_deallocate(mach_task_self(), port);
            }
            return KERN_FAILURE;
        };
        if !named_create && offset != 0 {
            // SAFETY: copy existing region bytes into the new shared memory object.
            unsafe {
                let _ = pwrite(new_fd, offset as *const c_void, aligned_size as usize, 0);
            }
        }
        (new_fd, 0)
    };
    let stored = with_mem_entries(|entries| {
        if let Some(slot) = entries.iter_mut().find(|e| e.port == 0) {
            *slot = MemEntry { port, fd, size: aligned_size, last_addr: 0, base_off, max_prot: permission & 7 };
            true
        } else {
            false
        }
    });
    if !stored {
        let _ = crate::raw3(6, fd as u64, 0, 0);
        // SAFETY: clean up port.
        unsafe {
            let _ = mach_port_deallocate(mach_task_self(), port);
        }
        return KERN_FAILURE;
    }
    // SAFETY: caller provides writable `size` and `object_handle`.
    unsafe {
        *size = aligned_size;
        *object_handle = port;
    }
    trace(
        b"mach_make_memory_entry_64\0",
        ((parent_entry as u64) << 32) | (aligned_size & 0xffff_ffff),
        permission as u64,
        offset,
        port as u64,
    );
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mach_vm_map(
    _target_task: u32,
    address: *mut u64,
    size: u64,
    _mask: u64,
    flags: i32,
    object: u32,
    offset: u64,
    copy: i32,
    cur_protection: i32,
    max_protection: i32,
    _inheritance: u32,
) -> i32 {
    const KERN_INVALID_RIGHT: i32 = 17;
    const VM_FLAGS_ANYWHERE: i32 = 0x0001;
    const VM_FLAGS_OVERWRITE: i32 = 0x4000;
    const MAP_SHARED: i32 = 0x0001;
    const MAP_PRIVATE: i32 = 0x0002;
    const MAP_FIXED: i32 = 0x0010;
    const MAP_ANON: i32 = 0x1000;
    if address.is_null() || size == 0 {
        return KERN_INVALID_ARGUMENT;
    }
    let aligned_size = size.next_multiple_of(4096);
    // SAFETY: caller provides readable/writable `address`.
    let hint = unsafe { *address };
    let fixed = (flags & VM_FLAGS_ANYWHERE) == 0 || (flags & VM_FLAGS_OVERWRITE) != 0;
    let prot = (cur_protection & 7).max(1);
    let mut mflags = if fixed { MAP_FIXED } else { 0 };
    let (fd, map_off) = if object != 0 {
        let found = with_mem_entries(|entries| entries.iter().find(|e| e.port == object).copied());
        let Some(entry) = found else {
            trace(b"mach_vm_map:NOOBJ\0", object as u64, size, offset, KERN_INVALID_ARGUMENT as u64);
            return KERN_INVALID_ARGUMENT;
        };
        if entry.max_prot != 0 && (((cur_protection | max_protection) & 7) & !entry.max_prot) != 0 {
            trace(
                b"mach_vm_map:PROT\0",
                object as u64,
                ((max_protection as u64) << 16) | (cur_protection as u64),
                ((copy as u64) << 16) | (entry.max_prot as u64),
                KERN_INVALID_RIGHT as u64,
            );
            return KERN_INVALID_RIGHT;
        }
        mflags |= if copy != 0 { MAP_PRIVATE } else { MAP_SHARED };
        (entry.fd, entry.base_off.saturating_add(offset) as i64)
    } else {
        mflags |= MAP_PRIVATE | MAP_ANON;
        (-1, 0)
    };
    let req_addr = if fixed { hint as *mut c_void } else { core::ptr::null_mut() };
    // SAFETY: Darwin BSD `mmap(197)` via `libsystem_kernel`'s own syscall stub.
    let ptr = unsafe { mmap(req_addr, aligned_size as usize, prot, mflags, fd, map_off) };
    if ptr.is_null() || ptr as isize == -1 {
        return KERN_FAILURE;
    }
    let mapped = ptr as u64;
    if object != 0 {
        with_mem_entries(|entries| {
            if let Some(e) = entries.iter_mut().find(|e| e.port == object) {
                e.last_addr = mapped;
            }
        });
    }
    // SAFETY: caller provides writable `address`.
    unsafe { *address = mapped };
    trace(b"mach_vm_map\0", object as u64, aligned_size, prot as u64, mapped);
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
unsafe extern "C" fn vm_map(
    target_task: u32,
    address: *mut u64,
    size: u64,
    mask: u64,
    flags: i32,
    object: u32,
    offset: u64,
    copy: i32,
    cur_protection: i32,
    max_protection: i32,
    inheritance: u32,
) -> i32 {
    // SAFETY: forwards directly to `mach_vm_map`.
    unsafe {
        mach_vm_map(
            target_task,
            address,
            size,
            mask,
            flags,
            object,
            offset,
            copy,
            cur_protection,
            max_protection,
            inheritance,
        )
    }
}

const LIB_TAG: &[u8] = b"libsystem_kernel\0";

#[inline]
fn trace(tag: &'static [u8], a0: u64, a1: u64, a2: u64, ret: u64) {
    crate::flight::record(LIB_TAG, tag, a0, a1, a2, ret);
}

/// Raw result of `SYS_POLY_VM_REGION` (`0x5000_0002`).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PolyVmRegion {
    start: u64,
    len: u64,
    prot: u32,
    max_prot: u32,
    shared: u32,
    is_file: u32,
}

#[cfg(target_arch = "x86_64")]
unsafe fn poly_vm_region_raw(addr: u64, out: &mut PolyVmRegion) -> i32 {
    const SYS_POLY_VM_REGION: u64 = 0x5000_0002;
    let ret: u64;
    // SAFETY: Poly-private XNU syscall writing 32 bytes into `out`.
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") SYS_POLY_VM_REGION => ret,
            in("rdi") addr,
            in("rsi") out as *mut PolyVmRegion,
            out("rcx") _,
            out("r11") _,
            options(nostack),
        );
    }
    ret as i32
}

#[cfg(not(target_arch = "x86_64"))]
unsafe fn poly_vm_region_raw(_addr: u64, _out: &mut PolyVmRegion) -> i32 {
    KERN_NOT_SUPPORTED
}

/// Fill Darwin `vm_region_basic_info_64` / `vm_region_extended_info` / submap info.
/// `<mach/vm_region.h>`:
/// - `VM_REGION_BASIC_INFO_64 = 9` (9 words = 36 bytes)
/// - `VM_REGION_BASIC_INFO = 10` (8 words = 32 bytes)
/// - `VM_REGION_EXTENDED_INFO = 13` (8 words = 32 bytes)
unsafe fn write_vm_region_info(flavor: i32, reg: &PolyVmRegion, info: *mut i32, info_cnt: *mut u32) -> i32 {
    if info.is_null() || info_cnt.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    // SAFETY: caller provides writable `info_cnt` and `info` of `*info_cnt` words.
    unsafe {
        let cap = *info_cnt as usize;
        let inheritance: u32 = if reg.shared != 0 { 0 } else { 1 }; // VM_INHERIT_SHARE : VM_INHERIT_COPY
        // Real macOS reports `R-X/R-X` for file-backed `__TEXT`, `RW-/RW-` for
        // file-backed `__DATA` (e.g. `malloc_default_zone`), and `RW-/RWX` for
        // anonymous `vm_allocate`/`mmap` regions (e.g. `malloc_default_purgeable_zone`).
        let max_prot =
            if reg.is_file != 0 { if reg.prot & 4 != 0 { reg.prot } else { reg.max_prot & 3 } } else { reg.max_prot };
        match flavor {
            9 | 10 => {
                // VM_REGION_BASIC_INFO_64 (9 words) / VM_REGION_BASIC_INFO (8 words).
                let need = if flavor == 9 { 9 } else { 8 };
                if cap < need {
                    return KERN_INVALID_ARGUMENT;
                }
                core::ptr::write_bytes(info, 0, need);
                *info.add(0) = reg.prot as i32;
                *info.add(1) = max_prot as i32;
                *info.add(2) = inheritance as i32;
                *info.add(3) = reg.shared as i32;
                *info_cnt = need as u32;
                KERN_SUCCESS
            }
            13 => {
                // VM_REGION_EXTENDED_INFO (8 words).
                let need = 8usize;
                if cap < need {
                    return KERN_INVALID_ARGUMENT;
                }
                core::ptr::write_bytes(info, 0, need);
                *info.add(0) = reg.prot as i32;
                *info_cnt = need as u32;
                KERN_SUCCESS
            }
            _ => {
                let n = cap.min(12);
                core::ptr::write_bytes(info, 0, n);
                if n >= 1 {
                    *info.add(0) = reg.prot as i32;
                }
                if n >= 2 {
                    *info.add(1) = max_prot as i32;
                }
                if n >= 3 {
                    *info.add(2) = inheritance as i32;
                }
                *info_cnt = n as u32;
                KERN_SUCCESS
            }
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mach_vm_read(
    _target_task: u32,
    address: u64,
    size: u64,
    data: *mut usize,
    data_cnt: *mut u32,
) -> i32 {
    if data.is_null() || data_cnt.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let mut dst: u64 = 0;
    unsafe extern "C" {
        fn mach_vm_allocate(task: u32, addr: *mut u64, size: u64, flags: i32) -> i32;
    }
    // SAFETY: allocate anonymous pages in self task via mach_vm_allocate (trap 10, VM_FLAGS_ANYWHERE=1).
    let kr = unsafe {
        let task = mach_task_self_;
        mach_vm_allocate(task, &raw mut dst, size, 1)
    };
    if kr != KERN_SUCCESS {
        return kr;
    }
    // SAFETY: caller requests reading `size` bytes from `address` in self task.
    unsafe {
        if size > 0 {
            core::ptr::copy_nonoverlapping(address as *const u8, dst as *mut u8, size as usize);
        }
        *data = dst as usize;
        *data_cnt = size as u32;
    }
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mach_vm_region(
    _target_task: u32,
    address: *mut u64,
    size: *mut u64,
    flavor: i32,
    info: *mut i32,
    info_cnt: *mut u32,
    object_name: *mut u32,
) -> i32 {
    if address.is_null() || size.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let mut reg = PolyVmRegion::default();
    // SAFETY: `address` is non-null; `reg` is a valid stack struct.
    let in_addr = unsafe { *address };
    let kr = unsafe { poly_vm_region_raw(in_addr, &mut reg) };
    if kr != KERN_SUCCESS {
        trace(b"mach_vm_region\0", in_addr, flavor as u64, 0, kr as u64);
        return kr;
    }
    // SAFETY: caller provides writable output pointers.
    let r = unsafe {
        *address = reg.start;
        *size = reg.len;
        if !object_name.is_null() {
            *object_name = 0;
        }
        write_vm_region_info(flavor, &reg, info, info_cnt)
    };
    trace(
        b"mach_vm_region\0",
        in_addr,
        reg.start,
        ((u64::from(flavor as u32)) << 16) | ((u64::from(reg.prot)) << 8) | u64::from(reg.max_prot),
        ((r as u64) << 32) | (reg.len & 0xffff_ffff),
    );
    r
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mach_vm_region_recurse(
    _target_task: u32,
    address: *mut u64,
    size: *mut u64,
    nesting_depth: *mut u32,
    info: *mut i32,
    info_cnt: *mut u32,
) -> i32 {
    if address.is_null() || size.is_null() || info.is_null() || info_cnt.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let mut reg = PolyVmRegion::default();
    // SAFETY: `address` is non-null; `reg` is a valid stack struct.
    let kr = unsafe { poly_vm_region_raw(*address, &mut reg) };
    if kr != KERN_SUCCESS {
        return kr;
    }
    // SAFETY: caller provides writable output pointers.
    unsafe {
        *address = reg.start;
        *size = reg.len;
        if !nesting_depth.is_null() {
            *nesting_depth = 0;
        }
        let n = (*info_cnt as usize).min(12);
        core::ptr::write_bytes(info, 0, n);
        let inheritance: i32 = if reg.shared != 0 { 0 } else { 1 };
        if n >= 1 {
            *info.add(0) = reg.prot as i32;
        }
        if n >= 2 {
            *info.add(1) = reg.max_prot as i32;
        }
        if n >= 3 {
            *info.add(2) = inheritance;
        }
        *info_cnt = n as u32;
    }
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
extern "C" fn mach_vm_remap(
    _target_task: u32,
    _target_address: *mut u64,
    size: u64,
    _mask: u64,
    _flags: i32,
    _src_task: u32,
    src_address: u64,
    _copy: i32,
    _cur_protection: *mut i32,
    _max_protection: *mut i32,
    _inheritance: u32,
) -> i32 {
    trace(b"mach_vm_remap\0", src_address, size, 0, KERN_NOT_SUPPORTED as u64);
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
unsafe extern "C" fn vm_region_64(
    target_task: u32,
    address: *mut usize,
    size: *mut usize,
    flavor: i32,
    info: *mut i32,
    info_cnt: *mut u32,
    object_name: *mut u32,
) -> i32 {
    if address.is_null() || size.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    // SAFETY: caller provides writable `address` and `size` pointers.
    unsafe {
        let mut a = *address as u64;
        let mut s = *size as u64;
        let kr = mach_vm_region(target_task, &raw mut a, &raw mut s, flavor, info, info_cnt, object_name);
        if kr == KERN_SUCCESS {
            *address = a as usize;
            *size = s as usize;
        }
        kr
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn semaphore_create(task: u32, semaphore: *mut u32, policy: i32, value: i32) -> i32 {
    if task == 0 || semaphore.is_null() || value < 0 || !(policy == 0 || policy == 2 || policy == 4) {
        return KERN_INVALID_ARGUMENT;
    }
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
extern "C" fn semaphore_destroy(_task: u32, _semaphore: u32) -> i32 {
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
unsafe extern "C" fn host_info(_host: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32 {
    const HOST_BASIC_INFO: i32 = 1;
    if info.is_null() || count.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    // SAFETY: caller provides `*count` 32-bit words.
    unsafe {
        let cap = *count as usize;
        core::ptr::write_bytes(info, 0, cap);
        if flavor == HOST_BASIC_INFO && cap >= 12 {
            // `host_basic_info` (12 words = 48 bytes):
            // max_cpus, avail_cpus, memory_size (u32), cpu_type, cpu_subtype,
            // cpu_threadtype, physical_cpu, physical_cpu_max, logical_cpu,
            // logical_cpu_max, max_mem (u64, words 10..12).
            *info.add(0) = 4;
            *info.add(1) = 4;
            *info.add(2) = 0x8000_0000u32 as i32;
            *info.add(3) = 0x0100_0007; // CPU_TYPE_X86_64
            *info.add(4) = 3; // CPU_SUBTYPE_X86_64_ALL
            *info.add(5) = 0;
            *info.add(6) = 4;
            *info.add(7) = 4;
            *info.add(8) = 4;
            *info.add(9) = 4;
            let mem: u64 = 4 * 1024 * 1024 * 1024;
            *info.add(10) = (mem & 0xffff_ffff) as i32;
            *info.add(11) = (mem >> 32) as i32;
            *count = 12;
        }
    }
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
unsafe extern "C" fn host_statistics(_host: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32 {
    const HOST_VM_INFO: i32 = 2;
    if info.is_null() || count.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    // SAFETY: caller provides `*count` 32-bit words.
    unsafe {
        let cap = *count as usize;
        core::ptr::write_bytes(info, 0, cap);
        if flavor == HOST_VM_INFO && cap >= 4 {
            // `vm_statistics`: free_count, active_count, inactive_count, wire_count (4 KiB pages).
            *info.add(0) = 512 * 1024; // 2 GiB free
            *info.add(1) = 128 * 1024; // 512 MiB active
            *info.add(2) = 128 * 1024; // 512 MiB inactive
            *info.add(3) = 64 * 1024; // 256 MiB wired
        }
    }
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
unsafe extern "C" fn host_statistics64(_host: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32 {
    const HOST_VM_INFO64: i32 = 4;
    if info.is_null() || count.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    // SAFETY: caller provides `*count` 32-bit words.
    unsafe {
        let cap = *count as usize;
        core::ptr::write_bytes(info, 0, cap);
        if flavor == HOST_VM_INFO64 && cap >= 4 {
            // `vm_statistics64`: free(0), active(1), inactive(2), wire(3),
            // purgeable(22), speculative(23), compressor(32), throttled(33),
            // external(34), internal(35).
            *info.add(0) = 512 * 1024; // 2 GiB free
            *info.add(1) = 128 * 1024; // 512 MiB active
            *info.add(2) = 128 * 1024; // 512 MiB inactive
            *info.add(3) = 64 * 1024; // 256 MiB wired
            if cap >= 36 {
                *info.add(34) = 64 * 1024; // 256 MiB external
                *info.add(35) = 128 * 1024; // 512 MiB internal
            }
        }
    }
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
extern "C" fn host_processor_info(
    _host: u32,
    _flavor: i32,
    _out_processor_count: *mut u32,
    _out_processor_info: *mut *mut i32,
    _out_processor_info_cnt: *mut u32,
) -> i32 {
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
extern "C" fn host_get_clock_service(_host: u32, _clock_id: i32, _clock_serv: *mut u32) -> i32 {
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
extern "C" fn clock_get_time(_clock_serv: u32, cur_time: *mut i32) -> i32 {
    if cur_time.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let mut tv = [0i64; 2];
    if crate::raw3(116, (&raw mut tv) as u64, 0, 0).is_ok() {
        // SAFETY: `mach_timespec_t { tv_sec: u32, tv_nsec: i32 }`.
        unsafe {
            *cur_time = tv[0] as i32;
            *cur_time.add(1) = (tv[1] * 1000) as i32;
        }
        KERN_SUCCESS
    } else {
        KERN_FAILURE
    }
}

#[unsafe(no_mangle)]
extern "C" fn host_get_exception_ports(
    _host: u32,
    _mask: u32,
    _masks: *mut u32,
    masks_cnt: *mut u32,
    _ports: *mut u32,
    _behaviors: *mut i32,
    _flavors: *mut i32,
) -> i32 {
    if !masks_cnt.is_null() {
        // SAFETY: caller provides count pointer.
        unsafe { *masks_cnt = 0 };
    }
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
extern "C" fn host_set_exception_ports(_host: u32, _mask: u32, _port: u32, _behavior: i32, _flavor: i32) -> i32 {
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
extern "C" fn host_swap_exception_ports(
    _host: u32,
    _mask: u32,
    _port: u32,
    _behavior: i32,
    _flavor: i32,
    _masks: *mut u32,
    masks_cnt: *mut u32,
    _ports: *mut u32,
    _behaviors: *mut i32,
    _flavors: *mut i32,
) -> i32 {
    if !masks_cnt.is_null() {
        // SAFETY: caller provides count pointer.
        unsafe { *masks_cnt = 0 };
    }
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
extern "C" fn task_create_identity_token(_task: u32, _token: *mut u32) -> i32 {
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
extern "C" fn task_identity_token_get_task_port(_host: u32, _token: u32, _flavor: i32, _task_port: *mut u32) -> i32 {
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
unsafe extern "C" fn task_info(_task: u32, _flavor: i32, info: *mut i32, count: *mut u32) -> i32 {
    if info.is_null() || count.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    // SAFETY: caller provides `count` words.
    unsafe { core::ptr::write_bytes(info, 0, *count as usize) };
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
extern "C" fn task_policy_get(
    _task: u32,
    _flavor: u32,
    _info: *mut i32,
    _count: *mut u32,
    _get_default: *mut i32,
) -> i32 {
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
extern "C" fn task_policy_set(_task: u32, _flavor: u32, _info: *const i32, _count: u32) -> i32 {
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
extern "C" fn task_suspend(_task: u32) -> i32 {
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
extern "C" fn task_resume(_task: u32) -> i32 {
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
extern "C" fn task_threads(_task: u32, _act_list: *mut *mut u32, act_list_cnt: *mut u32) -> i32 {
    if !act_list_cnt.is_null() {
        // SAFETY: caller provides count pointer.
        unsafe { *act_list_cnt = 0 };
    }
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
extern "C" fn task_get_exception_ports(
    _task: u32,
    _mask: u32,
    _masks: *mut u32,
    masks_cnt: *mut u32,
    _ports: *mut u32,
    _behaviors: *mut i32,
    _flavors: *mut i32,
) -> i32 {
    if !masks_cnt.is_null() {
        // SAFETY: caller provides count pointer.
        unsafe { *masks_cnt = 0 };
    }
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
extern "C" fn task_set_exception_ports(_task: u32, _mask: u32, _port: u32, _behavior: i32, _flavor: i32) -> i32 {
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
extern "C" fn task_swap_exception_ports(
    _task: u32,
    _mask: u32,
    _port: u32,
    _behavior: i32,
    _flavor: i32,
    _masks: *mut u32,
    masks_cnt: *mut u32,
    _ports: *mut u32,
    _behaviors: *mut i32,
    _flavors: *mut i32,
) -> i32 {
    if !masks_cnt.is_null() {
        // SAFETY: caller provides count pointer.
        unsafe { *masks_cnt = 0 };
    }
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
unsafe extern "C" fn thread_info(_thread: u32, _flavor: u32, info: *mut i32, count: *mut u32) -> i32 {
    if info.is_null() || count.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    // SAFETY: caller provides `count` words.
    unsafe { core::ptr::write_bytes(info, 0, *count as usize) };
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
extern "C" fn thread_get_state(_thread: u32, _flavor: i32, _old_state: *mut u32, _old_state_cnt: *mut u32) -> i32 {
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
extern "C" fn thread_policy_get(
    _thread: u32,
    _flavor: u32,
    _info: *mut i32,
    _count: *mut u32,
    _get_default: *mut i32,
) -> i32 {
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
extern "C" fn thread_policy_set(_thread: u32, _flavor: u32, _info: *const i32, _count: u32) -> i32 {
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
extern "C" fn thread_suspend(_thread: u32) -> i32 {
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
extern "C" fn thread_resume(_thread: u32) -> i32 {
    KERN_NOT_SUPPORTED
}

#[unsafe(no_mangle)]
extern "C" fn thread_get_exception_ports(
    _thread: u32,
    _mask: u32,
    _masks: *mut u32,
    masks_cnt: *mut u32,
    _ports: *mut u32,
    _behaviors: *mut i32,
    _flavors: *mut i32,
) -> i32 {
    if !masks_cnt.is_null() {
        // SAFETY: caller provides count pointer.
        unsafe { *masks_cnt = 0 };
    }
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
extern "C" fn thread_set_exception_ports(_thread: u32, _mask: u32, _port: u32, _behavior: i32, _flavor: i32) -> i32 {
    KERN_SUCCESS
}

#[unsafe(no_mangle)]
extern "C" fn thread_swap_exception_ports(
    _thread: u32,
    _mask: u32,
    _port: u32,
    _behavior: i32,
    _flavor: i32,
    _masks: *mut u32,
    masks_cnt: *mut u32,
    _ports: *mut u32,
    _behaviors: *mut i32,
    _flavors: *mut i32,
) -> i32 {
    if !masks_cnt.is_null() {
        // SAFETY: caller provides count pointer.
        unsafe { *masks_cnt = 0 };
    }
    KERN_SUCCESS
}

// ------------------------------------------------------------ libproc

#[unsafe(no_mangle)]
unsafe extern "C" fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut c_void, buffersize: i32) -> i32 {
    // `PROC_INFO_CALL_PIDINFO = 2`.
    // SAFETY: forwards to `__proc_info` (BSD 336).
    unsafe { __proc_info(2, pid, flavor, arg, buffer, buffersize) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn proc_pidpath(pid: i32, buffer: *mut c_void, buffersize: u32) -> i32 {
    // `PROC_PIDPATHINFO = 11`.
    // SAFETY: forwards to `__proc_info` (BSD 336).
    unsafe { __proc_info(2, pid, 11, 0, buffer, buffersize as i32) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn proc_get_wakemon_params(_pid: i32, rate_hz: *mut i32, flags: *mut i32) -> i32 {
    // SAFETY: caller provides optional output pointers.
    unsafe {
        if !rate_hz.is_null() {
            *rate_hz = 0;
        }
        if !flags.is_null() {
            *flags = 0;
        }
    }
    0
}

// --------------------------------------------- posix_spawn attr/actions

const POOL: usize = 32;
static ATTR_USED: crate::Global<[bool; POOL]> = crate::Global::new([false; POOL]);
static ATTR_POOL: crate::Global<[SpawnAttr; POOL]> = crate::Global::new([SpawnAttr::new(); POOL]);
static ACT_USED: crate::Global<[bool; POOL]> = crate::Global::new([false; POOL]);
static ACT_POOL: crate::Global<[FileActions; POOL]> = crate::Global::new([FileActions::new(); POOL]);

#[unsafe(no_mangle)]
unsafe extern "C" fn posix_spawnattr_init(attr: *mut *mut SpawnAttr) -> i32 {
    if attr.is_null() {
        return poly_libsystem::sys::errno::EINVAL;
    }
    // SAFETY: single-threaded pool allocation (no malloc dep in libsystem_kernel).
    unsafe {
        let used = ATTR_USED.get();
        let Some(i) = used.iter().position(|&u| !u) else {
            return poly_libsystem::sys::errno::ENOMEM;
        };
        used[i] = true;
        let slot = &mut ATTR_POOL.get()[i];
        slot.init();
        *attr = slot;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn posix_spawnattr_destroy(attr: *mut *mut SpawnAttr) -> i32 {
    if attr.is_null() {
        return poly_libsystem::sys::errno::EINVAL;
    }
    // SAFETY: return slot to pool.
    unsafe {
        let p = *attr;
        if !p.is_null() {
            let base = ATTR_POOL.get().as_mut_ptr();
            let off = p.offset_from(base);
            if off >= 0 && (off as usize) < POOL {
                ATTR_POOL.get()[off as usize].destroy();
                ATTR_USED.get()[off as usize] = false;
            }
            *attr = core::ptr::null_mut();
        }
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn posix_spawnattr_setflags(attr: *mut *mut SpawnAttr, flags: i16) -> i32 {
    if attr.is_null() {
        return poly_libsystem::sys::errno::EINVAL;
    }
    // SAFETY: caller provides initialized attr handle.
    unsafe {
        let p = *attr;
        if p.is_null() {
            return poly_libsystem::sys::errno::EINVAL;
        }
        (*p).setflags(flags)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn posix_spawnattr_setpgroup(attr: *mut *mut SpawnAttr, pgroup: i32) -> i32 {
    if attr.is_null() {
        return poly_libsystem::sys::errno::EINVAL;
    }
    // SAFETY: caller provides initialized attr handle.
    unsafe {
        let p = *attr;
        if p.is_null() {
            return poly_libsystem::sys::errno::EINVAL;
        }
        (*p).setpgroup(pgroup)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn posix_spawnattr_set_csm_np(attr: *mut *mut SpawnAttr, flags: u32) -> i32 {
    if attr.is_null() {
        return poly_libsystem::sys::errno::EINVAL;
    }
    // SAFETY: caller provides initialized attr handle.
    unsafe {
        let p = *attr;
        if p.is_null() {
            return poly_libsystem::sys::errno::EINVAL;
        }
        (*p).set_csm_np(flags)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn posix_spawn_file_actions_init(actions: *mut *mut FileActions) -> i32 {
    if actions.is_null() {
        return poly_libsystem::sys::errno::EINVAL;
    }
    // SAFETY: single-threaded pool allocation.
    unsafe {
        let used = ACT_USED.get();
        let Some(i) = used.iter().position(|&u| !u) else {
            return poly_libsystem::sys::errno::ENOMEM;
        };
        used[i] = true;
        let slot = &mut ACT_POOL.get()[i];
        slot.init();
        *actions = slot;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn posix_spawn_file_actions_destroy(actions: *mut *mut FileActions) -> i32 {
    if actions.is_null() {
        return poly_libsystem::sys::errno::EINVAL;
    }
    // SAFETY: return slot to pool.
    unsafe {
        let p = *actions;
        if !p.is_null() {
            let base = ACT_POOL.get().as_mut_ptr();
            let off = p.offset_from(base);
            if off >= 0 && (off as usize) < POOL {
                ACT_POOL.get()[off as usize].destroy();
                ACT_USED.get()[off as usize] = false;
            }
            *actions = core::ptr::null_mut();
        }
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn posix_spawn_file_actions_adddup2(actions: *mut *mut FileActions, fd: i32, newfd: i32) -> i32 {
    if actions.is_null() {
        return poly_libsystem::sys::errno::EINVAL;
    }
    // SAFETY: caller provides initialized actions handle.
    unsafe {
        let p = *actions;
        if p.is_null() {
            return poly_libsystem::sys::errno::EINVAL;
        }
        (*p).adddup2(fd, newfd)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn posix_spawn_file_actions_addinherit_np(actions: *mut *mut FileActions, fd: i32) -> i32 {
    if actions.is_null() {
        return poly_libsystem::sys::errno::EINVAL;
    }
    // SAFETY: caller provides initialized actions handle.
    unsafe {
        let p = *actions;
        if p.is_null() {
            return poly_libsystem::sys::errno::EINVAL;
        }
        (*p).addinherit_np(fd)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn posix_spawn_file_actions_addopen(
    actions: *mut *mut FileActions,
    fd: i32,
    path: *const c_char,
    oflag: i32,
    mode: u16,
) -> i32 {
    if actions.is_null() || path.is_null() {
        return poly_libsystem::sys::errno::EINVAL;
    }
    // SAFETY: caller provides initialized actions handle and NUL-terminated path.
    unsafe {
        let p = *actions;
        if p.is_null() {
            return poly_libsystem::sys::errno::EINVAL;
        }
        let len = poly_libsystem::cstr::strlen(path as *const u8);
        (*p).addopen(fd, core::slice::from_raw_parts(path as *const u8, len), oflag, mode)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn posix_spawn_file_actions_addchdir(actions: *mut *mut FileActions, path: *const c_char) -> i32 {
    if actions.is_null() || path.is_null() {
        return poly_libsystem::sys::errno::EINVAL;
    }
    // SAFETY: caller provides initialized actions handle and NUL-terminated path.
    unsafe {
        let p = *actions;
        if p.is_null() {
            return poly_libsystem::sys::errno::EINVAL;
        }
        let len = poly_libsystem::cstr::strlen(path as *const u8);
        (*p).addchdir(core::slice::from_raw_parts(path as *const u8, len))
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn posix_spawn_file_actions_addchdir_np(actions: *mut *mut FileActions, path: *const c_char) -> i32 {
    // SAFETY: identical semantics to `posix_spawn_file_actions_addchdir`.
    unsafe { posix_spawn_file_actions_addchdir(actions, path) }
}

// Keep unused items silent if any.
#[allow(dead_code)]
const _: (unsafe extern "C" fn() -> i32, u32) = (getpid, MACH_PORT_RIGHT_RECEIVE);

extern "C" fn init(_: i32, _: *const *const u8, _: *const *const u8, _: *const *const u8, _: *const u8) {
    // SAFETY: a trap without arguments; initializers run before any other thread.
    unsafe { mach_task_self_ = task_self_trap() };
}

#[used]
#[unsafe(link_section = "__DATA,__mod_init_func,mod_init_funcs")]
static INIT: extern "C" fn(i32, *const *const u8, *const *const u8, *const *const u8, *const u8) = init;
