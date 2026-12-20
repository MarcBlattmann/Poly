//! File descriptor I/O: read(2), write(2), readv(2), writev(2), close(2),
//! fstat(2), ioctl(2).
//!
//! The VFS works on kernel buffers, so data moves through a bounce buffer
//! of at most [`CHUNK`] bytes: a write copies a chunk from user memory and
//! hands it to [`LinuxKernel::write`], until everything is written or the
//! file takes less than offered; a read does one [`LinuxKernel::read`] of
//! up to one chunk and copies the result out, and goes on chunk by chunk for
//! files whose reads never wait (regular files, the memory devices). Both
//! may transfer fewer bytes than asked, which read(2) and write(2) allow.

use crate::abi::signal::{SI_KERNEL, SIGPIPE};
use crate::abi::{FileStat, IOV_MAX, Iovec, MAX_RW_COUNT, PAGE_SIZE, SigInfo, ioctl, mode};
use crate::args::Args;
use crate::errno::{Errno, SysResult};
use crate::kernel::{LinuxKernel, Target, UserPtr};
use crate::signal::deliver::{eintr_if_acting, send};
use alloc::vec::Vec;

/// The largest bounce buffer: 64 KiB. Writes of up to this size reach the
/// file in one piece, which covers the atomicity pipes promise for writes
/// of up to `PIPE_BUF` (4 KiB) bytes and keeps writev(2)'s "single block"
/// for every vector up to 64 KiB.
pub const CHUNK: usize = 64 * 1024;

/// A zeroed kernel buffer of `len` bytes; `ENOMEM` if the heap cannot
/// provide it.
pub(crate) fn bounce(len: usize) -> Result<Vec<u8>, Errno> {
    let mut v = Vec::new();
    v.try_reserve_exact(len).map_err(|_| Errno::ENOMEM)?;
    v.resize(len, 0);
    Ok(v)
}

/// A file descriptor argument: `EBADF` for negative values, which can never
/// name an open file (close(2), read(2), write(2): "fd is not a valid file
/// descriptor").
fn fd_arg(a: &Args, i: usize) -> Result<i32, Errno> {
    let fd = a.fd(i);
    if fd < 0 { Err(Errno::EBADF) } else { Ok(fd) }
}

/// read(fd, buf, count)
pub fn read(k: &mut dyn LinuxKernel, a: &Args) -> SysResult {
    let fd = fd_arg(a, 0)?;
    let count = a.ulong(2).min(MAX_RW_COUNT);
    read_into(k, fd, &[Iovec { base: a.ptr(1).0, len: count }], count)
}

/// write(fd, buf, count)
pub fn write(k: &mut dyn LinuxKernel, a: &Args) -> SysResult {
    let fd = fd_arg(a, 0)?;
    let count = a.ulong(2).min(MAX_RW_COUNT);
    let result = write_from(k, fd, &[Iovec { base: a.ptr(1).0, len: count }], count);
    sigpipe_on_epipe(k, result)
}

/// readv(fd, iov, iovcnt)
pub fn readv(k: &mut dyn LinuxKernel, a: &Args) -> SysResult {
    let fd = fd_arg(a, 0)?;
    let (iovs, total) = load_iovecs(k, a.ptr(1), a.int(2))?;
    read_into(k, fd, &iovs, total)
}

/// writev(fd, iov, iovcnt)
pub fn writev(k: &mut dyn LinuxKernel, a: &Args) -> SysResult {
    let fd = fd_arg(a, 0)?;
    let (iovs, total) = load_iovecs(k, a.ptr(1), a.int(2))?;
    let result = write_from(k, fd, &iovs, total);
    sigpipe_on_epipe(k, result)
}

/// write(2): "EPIPE fd is connected to a pipe or socket whose reading end
/// is closed. When this happens the writing process will also receive a
/// SIGPIPE signal." It goes to the writing thread, with `SI_KERNEL` as its
/// code (Poly's choice, to be confirmed by the diff runner).
pub(crate) fn sigpipe_on_epipe(k: &mut dyn LinuxKernel, result: SysResult) -> SysResult {
    if result == Err(Errno::EPIPE) {
        let tid = k.tid();
        let info = SigInfo::new(SIGPIPE, SI_KERNEL);
        let _ = send(k, Target::Thread(tid), Some(tid), None, info);
    }
    result
}

/// close(fd)
pub fn close(k: &mut dyn LinuxKernel, a: &Args) -> SysResult {
    let fd = fd_arg(a, 0)?;
    k.close(fd).map(|()| 0)
}

/// fstat(fd, statbuf): `EBADF` for a closed fd, `EFAULT` if `statbuf`
/// cannot be written.
pub fn fstat(k: &mut dyn LinuxKernel, a: &Args) -> SysResult {
    let fd = fd_arg(a, 0)?;
    let mut st: FileStat = k.fstat(fd)?;
    crate::sys::path::view_ids(k, &mut st.uid, &mut st.gid);
    k.copy_to_user(a.ptr(1), &st.to_bytes())?;
    Ok(0)
}

/// ioctl(fd, request, arg)
///
/// ioctl(2): `EBADF` for a closed fd; "ENOTTY fd is not associated with a
/// character special device". The personality answers the terminal
/// requests ([`ioctl::is_terminal_request`], e.g. `TCGETS`, which C
/// libraries use to ask "is this a terminal?") with `ENOTTY` for every file
/// that is not a character device; all other requests, and terminal
/// requests on character devices, go to the kernel, which returns `ENOTTY`
/// for devices that are not terminals.
pub fn ioctl(k: &mut dyn LinuxKernel, a: &Args) -> SysResult {
    let fd = fd_arg(a, 0)?;
    let request = a.uint(1);
    if let Some(r) = crate::sys::fdioctl::generic(k, fd, request, a) {
        return r;
    }
    // A perf event's PERF_EVENT_IOC_* requests (perf_event_open(2)).
    if let Some(r) = crate::sys::perf::ioctl(k, fd, request, a.ulong(2)) {
        return r;
    }
    // A namespace file's requests (ioctl_nsfs(2)).
    if let Some(r) = crate::sys::nsfs::ioctl(k, fd, request, a.ptr(2)) {
        return r;
    }
    // A seccomp notification descriptor's requests (seccomp_unotify(2)).
    if let Some(r) = crate::sys::seccomp::ioctl(k, fd, request, a.ptr(2)) {
        return r;
    }
    // A userfaultfd's UFFDIO_* requests (ioctl_userfaultfd(2)).
    if let Some(r) = crate::sys::userfaultfd::ioctl(k, fd, request, a.ptr(2)) {
        return r;
    }
    // The interface requests on a socket (netdevice(7), ADR 0178).
    if let Some(r) = crate::sys::netdev::ioctl(k, fd, request, a.ptr(2)) {
        return r;
    }
    // SIOCOUTQ on a socket (ADR 0048): the same number as the terminal
    // request TIOCOUTQ, so it is answered before the terminal check.
    if request == crate::net::abi::SIOCOUTQ
        && let Some(r) = crate::sys::socket::ioctl_outq(k, fd, a.ptr(2))
    {
        return r;
    }
    // FIONREAD on a regular file, FICLONE and friends (sys::fileioctl).
    if let Some(r) = crate::sys::fileioctl::ioctl(k, fd, request, a.ulong(2)) {
        return r;
    }
    let st = k.fstat(fd)?;
    if ioctl::is_terminal_request(request) && st.file_type() != mode::S_IFCHR {
        return Err(Errno::ENOTTY);
    }
    // FIONREAD on a pipe (and other byte streams the kernel knows the
    // length of): the bytes a read would return, as an int.
    if request == ioctl::FIONREAD
        && let Some(io) = k.file_io()
        && let Some(n) = io.bytes_readable(fd)?
    {
        let n = n.min(i32::MAX as usize) as i32;
        k.copy_to_user(a.ptr(2), &n.to_le_bytes())?;
        return Ok(0);
    }
    k.ioctl(fd, request, a.ulong(2))
}

/// Where and how one transfer of a vectored call goes: at the file offset
/// (`at: None`, which advances) or at an explicit offset (preadv(2),
/// pwritev(2)), with preadv2(2)/pwritev2(2)'s `RWF_APPEND` /
/// `RWF_NOAPPEND` (`append`) and `RWF_NOWAIT` (`nowait`).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct How {
    pub at: Option<u64>,
    pub append: Option<bool>,
    pub nowait: bool,
}

impl How {
    /// The offset `done` bytes into the transfer, if it has one.
    fn at_after(self, done: u64) -> Option<u64> {
        self.at.map(|o| o.saturating_add(done))
    }
}

/// One read of `fd` into `buf`, `done` bytes into a transfer `how`.
fn read_once(k: &mut dyn LinuxKernel, fd: i32, buf: &mut [u8], how: How, done: u64) -> Result<usize, Errno> {
    let at = how.at_after(done);
    match at {
        _ if how.nowait => crate::sys::path::fs(k)?.read_nowait(fd, buf, at),
        Some(offset) => crate::sys::path::fs(k)?.pread(fd, buf, offset),
        None => k.read(fd, buf).map_err(|e| timed_out_by_signal(k, e)),
    }
}

/// A blocking read or write that a signal interrupted comes back as an
/// internal restart code, except on a socket with a timeout in that
/// direction (`SO_RCVTIMEO` / `SO_SNDTIMEO`), which socket(7) and
/// signal(7) have fail with `EINTR`: after a handler or a stop, not after a
/// signal that is ignored ([`eintr_if_acting`]).
fn timed_out_by_signal(k: &mut dyn LinuxKernel, e: Errno) -> Errno {
    if e == Errno::EINTR { eintr_if_acting(k) } else { e }
}

/// One write of `buf` to `fd`, `done` bytes into a transfer `how`.
fn write_once(k: &mut dyn LinuxKernel, fd: i32, buf: &[u8], how: How, done: u64) -> Result<usize, Errno> {
    let at = how.at_after(done);
    match at {
        _ if how.nowait || how.append.is_some() => {
            crate::sys::path::fs(k)?.write_flags(fd, buf, at, how.append, how.nowait)
        }
        Some(offset) => crate::sys::path::fs(k)?.pwrite(fd, buf, offset),
        None => k.write(fd, buf).map_err(|e| timed_out_by_signal(k, e)),
    }
}

/// Inline-or-heap iovec list: avoids heap allocations for the common `<= 8` iovecs.
pub(crate) enum SmallIovecs {
    Inline([Iovec; 8], usize),
    Heap(Vec<Iovec>),
}

impl SmallIovecs {
    #[inline]
    pub(crate) fn single(v: Iovec) -> Self {
        let mut arr = [Iovec { base: 0, len: 0 }; 8];
        arr[0] = v;
        SmallIovecs::Inline(arr, 1)
    }
}

impl core::ops::Deref for SmallIovecs {
    type Target = [Iovec];
    #[inline]
    fn deref(&self) -> &[Iovec] {
        match self {
            SmallIovecs::Inline(arr, n) => &arr[..*n],
            SmallIovecs::Heap(v) => v,
        }
    }
}

/// Read an iovec array from user memory and check it (readv(2)): `EINVAL`
/// if `count` is negative or above `IOV_MAX`, or if the lengths, as
/// `ssize_t`, are negative or add up past `SSIZE_MAX`; `EFAULT` if the
/// array cannot be read. Returns the vectors and the byte total, capped at
/// [`MAX_RW_COUNT`].
pub(crate) fn load_iovecs(k: &mut dyn LinuxKernel, iov: UserPtr, count: i32) -> Result<(SmallIovecs, u64), Errno> {
    if count < 0 || count as u32 > IOV_MAX {
        return Err(Errno::EINVAL);
    }
    let count = count as usize;
    if count == 0 {
        return Ok((SmallIovecs::Inline([Iovec { base: 0, len: 0 }; 8], 0), 0));
    }
    if count <= 8 {
        let mut raw = [0u8; 8 * Iovec::SIZE];
        let slice = &mut raw[..count * Iovec::SIZE];
        k.copy_from_user(iov, slice)?;
        let mut arr = [Iovec { base: 0, len: 0 }; 8];
        let mut total: i64 = 0;
        for (dst, entry) in arr[..count].iter_mut().zip(slice.chunks_exact(Iovec::SIZE)) {
            let v = Iovec::from_bytes(entry.try_into().expect("chunks_exact yields whole entries"));
            let len = i64::try_from(v.len).map_err(|_| Errno::EINVAL)?;
            total = total.checked_add(len).ok_or(Errno::EINVAL)?;
            *dst = v;
        }
        return Ok((SmallIovecs::Inline(arr, count), (total as u64).min(MAX_RW_COUNT)));
    }
    let mut raw = bounce(count * Iovec::SIZE)?;
    k.copy_from_user(iov, &mut raw)?;
    let mut iovs = Vec::new();
    iovs.try_reserve_exact(count).map_err(|_| Errno::ENOMEM)?;
    let mut total: i64 = 0;
    for entry in raw.chunks_exact(Iovec::SIZE) {
        let v = Iovec::from_bytes(entry.try_into().expect("chunks_exact yields whole entries"));
        let len = i64::try_from(v.len).map_err(|_| Errno::EINVAL)?;
        total = total.checked_add(len).ok_or(Errno::EINVAL)?;
        iovs.push(v);
    }
    Ok((SmallIovecs::Heap(iovs), (total as u64).min(MAX_RW_COUNT)))
}

/// Walks the bytes described by a list of iovecs, at most `total` of them.
struct Cursor<'a> {
    iovs: &'a [Iovec],
    index: usize,
    offset: u64,
    left: u64,
}

impl<'a> Cursor<'a> {
    fn new(iovs: &'a [Iovec], total: u64) -> Self {
        Cursor { iovs, index: 0, offset: 0, left: total }
    }

    /// The next contiguous user range of at most `max` bytes, or `None`
    /// when everything has been walked.
    fn next(&mut self, max: u64) -> Option<(UserPtr, u64)> {
        while self.left > 0 && self.index < self.iovs.len() {
            let v = self.iovs[self.index];
            let remaining = v.len - self.offset;
            if remaining == 0 {
                self.index += 1;
                self.offset = 0;
                continue;
            }
            let n = remaining.min(max).min(self.left);
            let at = UserPtr(v.base.wrapping_add(self.offset));
            self.offset += n;
            self.left -= n;
            return Some((at, n));
        }
        None
    }
}

/// Write the `total` bytes described by `iovs` to `fd`, chunk by chunk.
/// An error after some bytes went out ends the call with the count so far
/// (write(2): a partial write is a success).
fn write_from(k: &mut dyn LinuxKernel, fd: i32, iovs: &[Iovec], total: u64) -> SysResult {
    if total == 0 {
        return k.write(fd, &[]).map(|n| n as u64);
    }
    write_from_how(k, fd, iovs, total, How::default())
}

/// [`write_from`] for a transfer `how` (`total` not zero).
pub(crate) fn write_from_how(k: &mut dyn LinuxKernel, fd: i32, iovs: &[Iovec], total: u64, how: How) -> SysResult {
    // RLIMIT_FSIZE: the write may be cut short, or refused.
    let total = crate::sys::fsize::allowed_with(k, fd, how.at, total, how.append)?;
    const STACK_IO: usize = 512;
    let mut stack_buf = [0u8; STACK_IO];
    let mut heap_buf: Vec<u8>;
    let piece = k.io_piece(fd).max(CHUNK) as u64;
    let chunk: &mut [u8] = if total <= STACK_IO as u64 {
        &mut stack_buf[..total as usize]
    } else {
        heap_buf = bounce(total.min(piece) as usize)?;
        &mut heap_buf
    };
    let mut cursor = Cursor::new(iovs, total);
    let mut done: u64 = 0;
    while done < total {
        let want = (total - done).min(piece) as usize;
        let mut filled = 0;
        let mut fault = false;
        while filled < want {
            let (at, n) = cursor.next((want - filled) as u64).expect("iovecs cover the total");
            let got = copy_in_partial(k, at, &mut chunk[filled..filled + n as usize]);
            filled += got;
            if got < n as usize {
                fault = true;
                break;
            }
        }
        if fault {
            // The bytes before the first one that cannot be read are
            // written (writev(2) with a bad second buffer writes the first);
            // with none, the call fails with EFAULT.
            if filled == 0 {
                return if done == 0 { Err(Errno::EFAULT) } else { Ok(done) };
            }
            return match write_once(k, fd, &chunk[..filled], how, done) {
                Ok(n) => Ok(done + n.min(filled) as u64),
                Err(e) if done == 0 => Err(e),
                Err(_) => Ok(done),
            };
        }
        match write_once(k, fd, &chunk[..want], how, done) {
            Ok(n) => {
                done += n.min(want) as u64;
                if n < want {
                    break;
                }
            }
            Err(e) if done == 0 => return Err(e),
            Err(_) => break,
        }
    }
    Ok(done)
}

/// Read from `fd` into the `total` bytes described by `iovs`: one read of
/// up to [`CHUNK`] bytes, scattered in order (readv(2) fills `iov[0]`
/// before `iov[1]`).
fn read_into(k: &mut dyn LinuxKernel, fd: i32, iovs: &[Iovec], total: u64) -> SysResult {
    if total == 0 {
        return k.read(fd, &mut []).map(|n| n as u64);
    }
    read_into_how(k, fd, iovs, total, How::default())
}

/// [`read_into`] for a transfer `how` (`total` not zero).
pub(crate) fn read_into_how(k: &mut dyn LinuxKernel, fd: i32, iovs: &[Iovec], total: u64, how: How) -> SysResult {
    const STACK_IO: usize = 512;
    let piece = k.read_piece(fd).max(CHUNK) as u64;
    let mut stack_buf = [0u8; STACK_IO];
    let mut heap_buf: Option<Vec<u8>> =
        if total <= STACK_IO as u64 { None } else { Some(bounce(total.min(piece) as usize)?) };
    let mut cursor = Cursor::new(iovs, total);
    let mut done: u64 = 0;
    // Files whose reads never wait (regular files, the memory devices)
    // give as much as asked, a chunk after another (ADR 0059: `dd bs=1M`
    // counts a short read of /dev/zero as a partial record); a pipe or a
    // terminal gets one read.
    let mut whole = None;
    loop {
        let buf: &mut [u8] = match &mut heap_buf {
            Some(v) => v.as_mut_slice(),
            None => &mut stack_buf[..total as usize],
        };
        let buf_len = buf.len() as u64;
        let want = (total - done).min(buf_len) as usize;
        let n = match read_once(k, fd, &mut buf[..want], how, done) {
            Ok(n) => n.min(want),
            // A message device whose message came while the read waited,
            // larger than the buffer but not than the caller's: again, with
            // room for it ([`LinuxKernel::read_piece`]).
            Err(Errno::EINVAL) if done == 0 && buf_len < total => {
                let need = (k.read_piece(fd) as u64).min(total);
                if need <= buf_len {
                    return Err(Errno::EINVAL);
                }
                heap_buf = Some(bounce(need as usize)?);
                continue;
            }
            Err(e) if done == 0 => return Err(e),
            Err(_) => break,
        };
        let mut copied = 0;
        while copied < n {
            let Some((at, len)) = cursor.next((n - copied) as u64) else { break };
            let got = copy_out_partial(k, at, &buf[copied..copied + len as usize]);
            copied += got;
            if got < len as usize {
                // The bytes read but not delivered were not read, as far
                // as the file's offset goes (read(2) returns the bytes it
                // copied; with none, EFAULT and the offset is unchanged).
                // (An explicit offset moves nothing.)
                if how.at.is_none() {
                    unread(k, fd, (n - copied) as u64);
                }
                return if done == 0 && copied == 0 { Err(Errno::EFAULT) } else { Ok(done + copied as u64) };
            }
        }
        done += n as u64;
        if n < want || done >= total || !*whole.get_or_insert_with(|| reads_whole(k, fd)) {
            break;
        }
    }
    Ok(done)
}

/// Copy `buf` to user memory at `at`: all of it, or page by page up to
/// the first page that cannot be written. Returns the bytes copied.
pub(crate) fn copy_out_partial(k: &mut dyn LinuxKernel, at: UserPtr, buf: &[u8]) -> usize {
    if k.copy_to_user(at, buf).is_ok() {
        return buf.len();
    }
    let mut done = 0;
    while done < buf.len() {
        let addr = at.0.wrapping_add(done as u64);
        let n = ((PAGE_SIZE - addr % PAGE_SIZE) as usize).min(buf.len() - done);
        if k.copy_to_user(UserPtr(addr), &buf[done..done + n]).is_err() {
            break;
        }
        done += n;
    }
    done
}

/// Copy user memory at `at` into `buf`: all of it, or page by page up to
/// the first page that cannot be read. Returns the bytes copied.
pub(crate) fn copy_in_partial(k: &mut dyn LinuxKernel, at: UserPtr, buf: &mut [u8]) -> usize {
    if k.copy_from_user(at, buf).is_ok() {
        return buf.len();
    }
    let mut done = 0;
    while done < buf.len() {
        let addr = at.0.wrapping_add(done as u64);
        let n = ((PAGE_SIZE - addr % PAGE_SIZE) as usize).min(buf.len() - done);
        if k.copy_from_user(UserPtr(addr), &mut buf[done..done + n]).is_err() {
            break;
        }
        done += n;
    }
    done
}

/// `bytes` read from `fd` could not be delivered: move a file's offset
/// back over them (a regular file or memory device; for a pipe or a
/// terminal they are gone).
fn unread(k: &mut dyn LinuxKernel, fd: i32, bytes: u64) {
    if bytes == 0 || !reads_whole(k, fd) {
        return;
    }
    if let Ok(fs) = crate::sys::path::fs(k) {
        let _ = fs.lseek(fd, -(bytes as i64), SEEK_CUR);
    }
}

/// `SEEK_CUR` (`linux/fs.h`).
const SEEK_CUR: u32 = 1;

/// Whether reads of `fd` never wait, so a read may go on after a full
/// chunk: a regular file, or a memory device (major 1: `/dev/null`,
/// `/dev/zero`, `/dev/full`, `/dev/random`, `/dev/urandom`).
fn reads_whole(k: &mut dyn LinuxKernel, fd: i32) -> bool {
    k.fstat(fd).is_ok_and(|st| {
        st.file_type() == mode::S_IFREG || (st.file_type() == mode::S_IFCHR && crate::fs::major(st.rdev) == 1)
    })
}
