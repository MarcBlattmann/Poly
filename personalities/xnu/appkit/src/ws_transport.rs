//! Live Unix-domain socket + shared-memory (`SCM_RIGHTS`) [`Transport`]
//! connecting Poly's `AppKit.framework` [`WindowServerBridge`] to
//! `poly-compositor`'s `MacOsLink` (`$POLY_MACOS_WS`,
//! `$XDG_RUNTIME_DIR/poly-macos-ws`, or `/run/user/0/poly-macos-ws`).
//!
//! When no compositor socket is listening (e.g., headless `--dump-dom` or
//! serial-only runs), `UnixWsTransport` stays gracefully disconnected and
//! behaves identically to `NullTransport`.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::ffi::c_void;
use poly_appkit::window_server::{BufferId, DEFAULT_SOCKET_NAME, ShmOffer, Transport};

// Darwin x86_64 POSIX / BSD constants (<sys/socket.h>, <sys/fcntl.h>, <sys/mman.h>).
const AF_UNIX: i32 = 1;
const SOCK_STREAM: i32 = 1;
const SOL_SOCKET: i32 = 0xffff;
const SCM_RIGHTS: i32 = 0x01;
const MSG_DONTWAIT: i32 = 0x80;

const O_RDWR: i32 = 0x0002;
const O_NONBLOCK: i32 = 0x0004;
const O_CREAT: i32 = 0x0200;
const O_TRUNC: i32 = 0x0400;
const F_SETFL: i32 = 4;

const PROT_READ: i32 = 0x01;
const PROT_WRITE: i32 = 0x02;
const MAP_SHARED: i32 = 0x0001;
const MAP_FAILED: *mut c_void = usize::MAX as *mut c_void;

/// `ToCompositor::AttachBuffer` wire kind (`crates/poly-appkit/src/window_server.rs`).
const KIND_ATTACH_BUFFER: u16 = 0x0006;

unsafe extern "C" {
    fn socket(domain: i32, ty: i32, proto: i32) -> i32;
    fn connect(fd: i32, addr: *const u8, addrlen: u32) -> i32;
    fn send(fd: i32, buf: *const c_void, len: usize, flags: i32) -> isize;
    fn recv(fd: i32, buf: *mut c_void, len: usize, flags: i32) -> isize;
    fn sendmsg(fd: i32, msg: *const MsgHdr, flags: i32) -> isize;
    fn open(path: *const u8, oflag: i32, mode: u32) -> i32;
    fn ftruncate(fd: i32, length: i64) -> i32;
    fn unlink(path: *const u8) -> i32;
    fn close(fd: i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
    fn getpid() -> i32;
    fn getenv(name: *const u8) -> *const u8;
}

/// Darwin `struct iovec`.
#[repr(C)]
struct IoVec {
    iov_base: *mut c_void,
    iov_len: usize,
}

/// Darwin x86_64 `struct msghdr` (48 bytes).
#[repr(C)]
struct MsgHdr {
    msg_name: *mut c_void,
    msg_namelen: u32,
    _pad0: u32,
    msg_iov: *mut IoVec,
    msg_iovlen: i32,
    _pad1: u32,
    msg_control: *mut c_void,
    msg_controllen: u32,
    msg_flags: i32,
}

/// Darwin `struct cmsghdr` carrying one `SCM_RIGHTS` file descriptor (16 bytes).
#[repr(C, align(4))]
struct CmsgFd {
    cmsg_len: u32,
    cmsg_level: i32,
    cmsg_type: i32,
    fd: i32,
}

struct ShmSlot {
    fd: i32,
    ptr: *mut u8,
    len: usize,
}

impl Drop for ShmSlot {
    fn drop(&mut self) {
        if !self.ptr.is_null() && self.len > 0 {
            // SAFETY: `ptr`/`len` came from a successful `mmap` in `create_shm_slot`.
            unsafe { munmap(self.ptr.cast(), self.len) };
            self.ptr = core::ptr::null_mut();
            self.len = 0;
        }
        if self.fd >= 0 {
            // SAFETY: closing our owned SHM file descriptor.
            unsafe { close(self.fd) };
            self.fd = -1;
        }
    }
}

/// Live Unix-domain socket + shared-memory transport to `poly-compositor`.
pub struct UnixWsTransport {
    sock: i32,
    attempted: bool,
    slots: BTreeMap<BufferId, ShmSlot>,
    seq: u32,
}

impl UnixWsTransport {
    pub const fn new() -> Self {
        Self { sock: -1, attempted: false, slots: BTreeMap::new(), seq: 0 }
    }

    /// Whether the transport has an active socket connection to `poly-compositor`.
    pub fn is_connected(&self) -> bool {
        self.sock >= 0
    }

    /// Process ID for the initial `Hello` handshake.
    pub fn pid(&self) -> u32 {
        // SAFETY: `getpid` is always safe.
        let p = unsafe { getpid() };
        if p > 0 { p as u32 } else { 1 }
    }

    /// Attempt to connect to the compositor socket once. Safe to call repeatedly.
    pub fn try_connect(&mut self) -> bool {
        if self.sock >= 0 {
            return true;
        }
        if self.attempted {
            return false;
        }
        self.attempted = true;

        let mut candidates: Vec<Vec<u8>> = Vec::new();
        if let Some(p) = read_env(c"POLY_MACOS_WS".as_ptr().cast())
            && !p.is_empty()
        {
            candidates.push(p);
        }
        if let Some(mut dir) = read_env(c"XDG_RUNTIME_DIR".as_ptr().cast())
            && !dir.is_empty()
        {
            while dir.last() == Some(&b'/') {
                dir.pop();
            }
            dir.push(b'/');
            dir.extend_from_slice(DEFAULT_SOCKET_NAME.as_bytes());
            candidates.push(dir);
        }
        candidates.push(b"/run/user/0/poly-macos-ws".to_vec());

        for path in &candidates {
            if let Some(fd) = connect_unix(path) {
                self.sock = fd;
                return true;
            }
        }
        false
    }

    /// Release a shared-memory backing slot once the compositor sends `BufferReleased`.
    pub fn release_buffer(&mut self, id: BufferId) {
        self.slots.remove(&id);
    }

    fn disconnect(&mut self) {
        if self.sock >= 0 {
            // SAFETY: closing owned socket descriptor.
            unsafe { close(self.sock) };
            self.sock = -1;
        }
        self.slots.clear();
    }

    fn create_shm_slot(&mut self, data: &[u8]) -> Option<ShmSlot> {
        let len = data.len();
        if len == 0 {
            return None;
        }
        self.seq = self.seq.wrapping_add(1);
        let pid = self.pid();
        let seq = self.seq;

        let fd = open_anon_shm(b"/tmp", pid, seq).or_else(|| open_anon_shm(b"/run/user/0", pid, seq))?;
        // SAFETY: `fd` is a valid newly opened regular file descriptor.
        if unsafe { ftruncate(fd, len as i64) } != 0 {
            // SAFETY: closing failed descriptor.
            unsafe { close(fd) };
            return None;
        }
        // SAFETY: map `len` writable shared bytes of `fd`.
        let mapped = unsafe { mmap(core::ptr::null_mut(), len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0) };
        if mapped.is_null() || mapped == MAP_FAILED {
            // SAFETY: closing failed descriptor.
            unsafe { close(fd) };
            return None;
        }
        let ptr = mapped.cast::<u8>();
        // SAFETY: `ptr` is valid for `len` writable bytes; `data` is `len` readable bytes.
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), ptr, len) };
        Some(ShmSlot { fd, ptr, len })
    }

    fn send_all(&mut self, bytes: &[u8]) -> bool {
        if self.sock < 0 || bytes.is_empty() {
            return self.sock >= 0;
        }
        let mut off = 0usize;
        while off < bytes.len() {
            // SAFETY: valid slice pointer and socket descriptor.
            let n = unsafe { send(self.sock, bytes.as_ptr().add(off).cast(), bytes.len() - off, 0) };
            if n <= 0 {
                self.disconnect();
                return false;
            }
            off += n as usize;
        }
        true
    }

    fn send_with_fd(&mut self, bytes: &[u8], fd: i32) -> bool {
        if self.sock < 0 || bytes.is_empty() {
            return false;
        }
        let mut iov = IoVec { iov_base: bytes.as_ptr().cast_mut().cast(), iov_len: bytes.len() };
        let mut cmsg = CmsgFd {
            cmsg_len: core::mem::size_of::<CmsgFd>() as u32,
            cmsg_level: SOL_SOCKET,
            cmsg_type: SCM_RIGHTS,
            fd,
        };
        let hdr = MsgHdr {
            msg_name: core::ptr::null_mut(),
            msg_namelen: 0,
            _pad0: 0,
            msg_iov: &raw mut iov,
            msg_iovlen: 1,
            _pad1: 0,
            msg_control: (&raw mut cmsg).cast(),
            msg_controllen: core::mem::size_of::<CmsgFd>() as u32,
            msg_flags: 0,
        };
        // SAFETY: `hdr`, `iov`, and `cmsg` are valid for the duration of `sendmsg`.
        let n = unsafe { sendmsg(self.sock, &raw const hdr, 0) };
        if n <= 0 {
            self.disconnect();
            return false;
        }
        let sent = n as usize;
        if sent < bytes.len() {
            return self.send_all(&bytes[sent..]);
        }
        true
    }
}

impl Transport for UnixWsTransport {
    fn send(&mut self, bytes: &[u8], shm: Option<ShmOffer<'_>>) -> bool {
        if !self.try_connect() {
            return false;
        }
        if let Some(offer) = shm {
            let kind = if bytes.len() >= 2 { u16::from_le_bytes([bytes[0], bytes[1]]) } else { 0 };
            if kind == KIND_ATTACH_BUFFER {
                let Some(slot) = self.create_shm_slot(offer.bytes) else {
                    return false;
                };
                let fd = slot.fd;
                self.slots.insert(offer.buffer, slot);
                return self.send_with_fd(bytes, fd);
            }
            if let Some(slot) = self.slots.get(&offer.buffer) {
                let n = offer.bytes.len().min(slot.len);
                if n > 0 && !slot.ptr.is_null() {
                    // SAFETY: `slot.ptr` is mapped for `slot.len` writable bytes.
                    unsafe { core::ptr::copy_nonoverlapping(offer.bytes.as_ptr(), slot.ptr, n) };
                }
            }
        }
        self.send_all(bytes)
    }

    fn recv(&mut self, out: &mut Vec<u8>) -> usize {
        if self.sock < 0 {
            return 0;
        }
        // Poly's `libSystem` `recv()` delegates to `read()` without translating
        // `MSG_DONTWAIT`, so temporarily enable `O_NONBLOCK` on the socket while
        // draining incoming compositor records so the main thread never blocks.
        // SAFETY: valid socket fd and Darwin `F_SETFL` / `O_NONBLOCK`.
        unsafe { fcntl(self.sock, F_SETFL, O_NONBLOCK) };
        let mut total = 0usize;
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: valid buffer and non-blocking socket receive.
            let n = unsafe { recv(self.sock, buf.as_mut_ptr().cast(), buf.len(), MSG_DONTWAIT) };
            if n > 0 {
                let count = n as usize;
                out.extend_from_slice(&buf[..count]);
                total += count;
                if count < buf.len() {
                    break;
                }
            } else if n == 0 {
                self.disconnect();
                break;
            } else {
                break;
            }
        }
        if self.sock >= 0 {
            // SAFETY: restore blocking mode for `send`/`sendmsg`.
            unsafe { fcntl(self.sock, F_SETFL, 0) };
        }
        total
    }
}

fn read_env(name: *const u8) -> Option<Vec<u8>> {
    // SAFETY: `name` is a NUL-terminated C string.
    let p = unsafe { getenv(name) };
    if p.is_null() {
        return None;
    }
    let mut len = 0usize;
    while len < 100 {
        // SAFETY: scanning NUL-terminated environment string.
        if unsafe { *p.add(len) } == 0 {
            break;
        }
        len += 1;
    }
    // SAFETY: `p[..len]` is valid for reading.
    Some(unsafe { core::slice::from_raw_parts(p, len).to_vec() })
}

fn connect_unix(path: &[u8]) -> Option<i32> {
    if path.is_empty() || path.len() >= 104 {
        return None;
    }
    // SAFETY: creating an AF_UNIX SOCK_STREAM socket.
    let fd = unsafe { socket(AF_UNIX, SOCK_STREAM, 0) };
    if fd < 0 {
        return None;
    }
    // Darwin `struct sockaddr_un`: [sun_len: u8, sun_family: u8, sun_path: [u8; 104]].
    let mut sa = [0u8; 106];
    let addr_len = 2 + path.len() + 1;
    sa[0] = addr_len as u8;
    sa[1] = AF_UNIX as u8;
    sa[2..2 + path.len()].copy_from_slice(path);
    // SAFETY: `sa` is initialized for `addr_len` bytes.
    let rc = unsafe { connect(fd, sa.as_ptr(), addr_len as u32) };
    if rc == 0 {
        Some(fd)
    } else {
        // SAFETY: closing failed socket.
        unsafe { close(fd) };
        None
    }
}

fn open_anon_shm(dir: &[u8], pid: u32, seq: u32) -> Option<i32> {
    let mut path = Vec::with_capacity(dir.len() + 40);
    path.extend_from_slice(dir);
    path.extend_from_slice(b"/.poly-macos-ws-");
    push_u32_dec(&mut path, pid);
    path.push(b'-');
    push_u32_dec(&mut path, seq);
    path.push(0);

    // SAFETY: `path` is NUL-terminated.
    let fd = unsafe { open(path.as_ptr(), O_RDWR | O_CREAT | O_TRUNC, 0o600) };
    if fd < 0 {
        return None;
    }
    // Unlink immediately so the backing file disappears automatically when both
    // processes close their descriptors.
    // SAFETY: `path` is NUL-terminated.
    unsafe { unlink(path.as_ptr()) };
    Some(fd)
}

fn push_u32_dec(out: &mut Vec<u8>, mut v: u32) {
    if v == 0 {
        out.push(b'0');
        return;
    }
    let mut tmp = [0u8; 10];
    let mut n = 0usize;
    while v > 0 {
        tmp[n] = b'0' + (v % 10) as u8;
        v /= 10;
        n += 1;
    }
    while n > 0 {
        n -= 1;
        out.push(tmp[n]);
    }
}
