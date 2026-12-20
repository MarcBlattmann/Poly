//! Unix domain sockets (`AF_UNIX`), as unix(7), socket(7) and the
//! section 2 pages of the socket calls describe them (ADR 0048).
//!
//! - [`UnixSocket`] is one socket: `SOCK_STREAM`, `SOCK_DGRAM` or
//!   `SOCK_SEQPACKET`, with its receive queue, connection state, name and
//!   options. Its calls never block: one that would returns `EAGAIN`
//!   (`connect` too, while the listener's backlog is full), and the
//!   socket's [`WaitQueue`] is notified whenever its readiness may have
//!   changed, so the kernel's blocking calls, `poll` and `epoll` work on it
//!   like on a pipe (ADR 0042).
//! - [`UnixFile`] is the [`FileObject`] behind an open socket: `read` /
//!   `write` are `recv` / `send` without flags, dropping it (the last
//!   close of the open file description) closes the socket.
//! - [`Namespace`] holds the names: the abstract namespace (`sun_path[0]
//!   == 0`) and sockets bound to a path, keyed by the socket inode the
//!   bind made in the VFS (`S_IFSOCK`, unix(7): "connecting to a stream
//!   socket object requires write permission on that socket"). It also
//!   counts descriptors in flight and collects unreachable cycles of them
//!   ([`Namespace::collect`], `gc.rs`).
//!
//! # Messages
//!
//! Every send makes one packet: the bytes, the sender's address, its
//! credentials (explicit `SCM_CREDENTIALS` or the sender's own) and the
//! open files of `SCM_RIGHTS` (references to open file descriptions,
//! counted as "in flight" until received). Datagram and sequenced-packet
//! receives take one packet (the rest of a longer one is dropped,
//! `MSG_TRUNC`); stream receives take bytes across packets, but stop after
//! a packet that carried descriptors, the "barrier" unix(7) describes, and
//! before a packet whose credentials differ while `SO_PASSCRED` is on.
//! Descriptors of a packet that is dropped (queue purged at close, a
//! datagram read with `read`, a truncated receive) are released with it.
//!
//! # Points the manual pages leave open (Poly's choices, to be confirmed by
//! the diff runner)
//!
//! - Buffer sizes: [`DEFAULT_BUFFER`] for `SO_SNDBUF` / `SO_RCVBUF`; a
//!   stream or sequenced-packet sender may have that many bytes waiting at
//!   its peer; a datagram receiver holds at most [`MAX_DGRAM_QUEUE`]
//!   datagrams and [`DEFAULT_BUFFER`] bytes (one datagram always fits).
//! - A socket closed with unread data gives its stream peer `ECONNRESET`
//!   once, after the peer has read what was queued for it; otherwise the
//!   peer reads end of file. Writing to a closed or read-shut peer is
//!   `EPIPE`.
//! - Sending a datagram to a socket connected to someone else is `EPERM`;
//!   to a closed connected peer `ECONNREFUSED`; without a destination
//!   `ENOTCONN` (unix(7)'s list).
//! - `read` / `write` through [`UnixFile`] use the credentials the socket
//!   was created with.

#![no_std]

extern crate alloc;

mod gc;
mod sync;
#[cfg(test)]
mod tests;

use crate::sync::SpinMutex;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use poly_vfs::poll::{PollEvents, WaitQueue};
use poly_vfs::{Access, At, Cred, DeviceId, FileObject, FileType, FsContext, OpenFile, Vfs};

pub use poly_vfs::Errno;

/// Every fallible call's result.
pub type Result<T, E = Errno> = core::result::Result<T, E>;

/// Descriptors one `SCM_RIGHTS` message may carry (unix(7): `SCM_MAX_FD`,
/// 253; more is `EINVAL`).
pub const SCM_MAX_FD: usize = 253;

/// `SO_SNDBUF` / `SO_RCVBUF` of a new socket, as `getsockopt` reports them
/// (Poly's choice; socket(7) leaves the default to `wmem_default`).
pub const DEFAULT_BUFFER: usize = 212_992;

/// Datagrams a receiving datagram socket holds.
pub const MAX_DGRAM_QUEUE: usize = 512;

/// The largest listen backlog (`SOMAXCONN`, 4096 on current Linux, listen(2)).
pub const MAX_BACKLOG: usize = 4096;

/// The smallest (doubled) buffer sizes socket(7) gives: 2048 for
/// `SO_SNDBUF`, 256 for `SO_RCVBUF`.
pub const MIN_SNDBUF: usize = 2048;
pub const MIN_RCVBUF: usize = 256;

/// unix(7): a datagram may be at most the (doubled) `SO_SNDBUF` "less 32
/// bytes used for overhead".
const DGRAM_OVERHEAD: usize = 32;

/// `SOCK_STREAM`, `SOCK_DGRAM`, `SOCK_SEQPACKET`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocketType {
    Stream,
    Datagram,
    SeqPacket,
}

impl SocketType {
    /// Connection-oriented (stream and sequenced-packet).
    pub const fn connected_kind(self) -> bool {
        !matches!(self, SocketType::Datagram)
    }
}

/// `struct ucred`: a process id and its user and group ids.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Credentials {
    pub pid: i32,
    pub uid: u32,
    pub gid: u32,
}

/// A socket's address, as `getsockname`, `getpeername`, `accept` and
/// `recvfrom` report it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Address {
    /// Not bound: `addrlen` is `sizeof(sa_family_t)`.
    #[default]
    Unnamed,
    /// Bound to this path (without the terminating NUL).
    Path(Vec<u8>),
    /// Bound in the abstract namespace (the bytes after `sun_path[0]`).
    Abstract(Vec<u8>),
}

/// Ancillary data of a send: `SCM_RIGHTS` and `SCM_CREDENTIALS`.
#[derive(Default)]
pub struct Ancillary {
    pub rights: Vec<Arc<OpenFile>>,
    /// Explicit credentials, already checked by the caller (unix(7): only
    /// privileged processes may name other ids).
    pub creds: Option<Credentials>,
}

impl core::fmt::Debug for Ancillary {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Ancillary").field("rights", &self.rights.len()).field("creds", &self.creds).finish()
    }
}

/// What a receive got.
pub struct Received {
    /// Bytes copied into the buffer.
    pub len: usize,
    /// The packet's full length for datagram and sequenced-packet sockets
    /// (more than `len` when it was truncated); `len` for streams.
    pub full_len: usize,
    /// The sender's address.
    pub from: Address,
    /// `SCM_RIGHTS`: the open files that came with the data, now the
    /// receiver's (to install as descriptors, or drop).
    pub rights: Vec<Arc<OpenFile>>,
    /// `SCM_CREDENTIALS`, when `SO_PASSCRED` is on.
    pub creds: Option<Credentials>,
}

impl core::fmt::Debug for Received {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Received")
            .field("len", &self.len)
            .field("full_len", &self.full_len)
            .field("from", &self.from)
            .field("rights", &self.rights.len())
            .field("creds", &self.creds)
            .finish()
    }
}

/// The socket-level options a system call layer keeps for any socket and
/// reports back, though Unix sockets do not act on them (`SO_REUSEADDR`,
/// `SO_KEEPALIVE`, `SO_LINGER`, ...; socket(7)).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SocketOptions {
    pub reuse_addr: bool,
    pub reuse_port: bool,
    pub keepalive: bool,
    pub broadcast: bool,
    pub oob_inline: bool,
    /// `SO_LINGER`: `None` off, else seconds.
    pub linger: Option<u32>,
    pub priority: i32,
    pub rcv_lowat: i32,
}

/// `shutdown(2)`'s `how`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shutdown {
    Read,
    Write,
    Both,
}

/// Return type of `UnixSocket::recv_locked`: received message, optional peer to wake,
/// and datagram senders waiting for receive space.
type RecvLocked = (Received, Option<Arc<UnixSocket>>, Vec<Weak<UnixSocket>>);

/// One datagram or sequenced-packet message in a receive queue.
struct Packet {
    data: Vec<u8>,
    from: Address,
    creds: Credentials,
    rights: Vec<Arc<OpenFile>>,
}

/// Sideband metadata for a contiguous byte span in `State::stream_buf`.
/// Plain stream writes with matching `(from, creds)` and no `SCM_RIGHTS`
/// coalesce into the tail entry, so streaming IPC does zero heap allocs.
struct StreamMeta {
    len: usize,
    from: Address,
    creds: Credentials,
    rights: Vec<Arc<OpenFile>>,
}

#[inline]
fn count_unix_rights(rights: &[Arc<OpenFile>]) -> usize {
    let mut n = 0;
    for f in rights {
        if f.object_as::<UnixFile>().is_some() {
            n += 1;
        }
    }
    n
}

/// Power-of-two byte ring buffer using `copy_from_slice` (SIMD `memcpy`)
/// on both writes and reads instead of `VecDeque::extend`'s byte-by-byte loop.
#[derive(Default)]
struct ByteRing {
    buf: Vec<u8>,
    head: usize,
    len: usize,
}

impl ByteRing {
    #[inline]
    fn ensure_room(&mut self, extra: usize) {
        let need = self.len + extra;
        if need <= self.buf.len() {
            return;
        }
        let new_cap = need.next_power_of_two().max(4096);
        let mut next = alloc::vec![0u8; new_cap];
        if self.len > 0 {
            let cap = self.buf.len();
            let first = (cap - self.head).min(self.len);
            next[..first].copy_from_slice(&self.buf[self.head..self.head + first]);
            if first < self.len {
                next[first..self.len].copy_from_slice(&self.buf[..self.len - first]);
            }
        }
        self.buf = next;
        self.head = 0;
    }

    #[inline]
    fn push_slice(&mut self, src: &[u8]) {
        if src.is_empty() {
            return;
        }
        self.ensure_room(src.len());
        let cap = self.buf.len();
        let mask = cap - 1;
        let tail = (self.head + self.len) & mask;
        let first = (cap - tail).min(src.len());
        self.buf[tail..tail + first].copy_from_slice(&src[..first]);
        if first < src.len() {
            self.buf[..src.len() - first].copy_from_slice(&src[first..]);
        }
        self.len += src.len();
    }

    #[inline]
    fn copy_at(&self, skip: usize, dst: &mut [u8]) {
        let len = dst.len();
        if len == 0 {
            return;
        }
        let cap = self.buf.len();
        let mask = cap - 1;
        let start = (self.head + skip) & mask;
        let first = (cap - start).min(len);
        dst[..first].copy_from_slice(&self.buf[start..start + first]);
        if first < len {
            dst[first..].copy_from_slice(&self.buf[..len - first]);
        }
    }

    #[inline]
    fn pop_into(&mut self, dst: &mut [u8]) {
        let n = dst.len();
        if n == 0 {
            return;
        }
        self.copy_at(0, dst);
        self.len -= n;
        if self.len == 0 {
            self.head = 0;
        } else {
            self.head = (self.head + n) & (self.buf.len() - 1);
        }
    }

    #[inline]
    fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }
}

/// Connections waiting for `accept`.
struct Listen {
    backlog: usize,
    pending: VecDeque<Arc<UnixSocket>>,
    /// Sockets whose `connect` found the backlog full, to wake when a slot
    /// frees.
    connectors: Vec<Weak<UnixSocket>>,
}

enum Conn {
    /// Neither listening nor connected.
    Fresh,
    Listening(Listen),
    /// A stream or sequenced-packet connection (the peer is in `peer`).
    Connected,
    /// The connection is over: the peer closed (or was never accepted
    /// and its listener went away).
    Disconnected,
}

struct State {
    conn: Conn,
    /// The other end of a connection.
    peer: Option<Arc<UnixSocket>>,
    /// The default destination of a connected datagram socket.
    dgram_peer: Option<Weak<UnixSocket>>,
    name: Address,
    peer_name: Address,
    /// Receive queue for `Datagram` / `SeqPacket` sockets.
    rx: VecDeque<Packet>,
    /// Contiguous byte ring buffer for `Stream` sockets (zero per-message allocs).
    stream_buf: ByteRing,
    /// Sideband metadata spans matching `stream_buf` (coalesced when no rights).
    stream_meta: VecDeque<StreamMeta>,
    rx_bytes: usize,
    /// This side's shutdowns.
    rd_shut: bool,
    wr_shut: bool,
    /// The peer will send nothing more (it shut down writing or closed):
    /// end of file once the queue is empty.
    peer_done: bool,
    /// The peer takes nothing more (it shut down reading or closed):
    /// writes fail with `EPIPE`.
    peer_gone: bool,
    closed: bool,
    /// Reported once by the next receive (`ECONNRESET`).
    error: Option<Errno>,
    /// Reported once by the next receive, before anything queued
    /// ([`UnixSocket::keep_error`]).
    kept: Option<Errno>,
    passcred: bool,
    /// The owner's credentials, for `read` / `write` and `SO_PEERCRED` of
    /// the peer.
    creds: Credentials,
    /// `SO_PEERCRED`.
    peer_creds: Option<Credentials>,
    sndbuf: usize,
    rcvbuf: usize,
    /// Datagram senders that found this socket's queue full.
    blocked_senders: Vec<Weak<UnixSocket>>,
    /// On the namespace's list of sockets holding descriptors in flight.
    holds_rights: bool,
    /// The inode a path bind made, to drop the name at close.
    path_key: Option<PathKey>,
}

/// One Unix domain socket.
pub struct UnixSocket {
    ns: Arc<Namespace>,
    /// The network namespace it was made in ([`UnixSocket::new_in`]): its
    /// abstract names are that namespace's.
    scope: u32,
    kind: SocketType,
    queue: Arc<WaitQueue>,
    state: SpinMutex<State>,
    /// Atomic mirrors of peer-visible queue state so `poll()` checks peer
    /// writability without acquiring `peer.state.lock()`.
    rx_bytes_atomic: AtomicUsize,
    rx_packets_atomic: AtomicUsize,
    closed_atomic: AtomicBool,
    /// `SO_RCVTIMEO` / `SO_SNDTIMEO` in nanoseconds; 0: none.
    rcv_timeout: AtomicU64,
    snd_timeout: AtomicU64,
    options: SpinMutex<SocketOptions>,
}

impl core::fmt::Debug for UnixSocket {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let s = self.state.lock();
        f.debug_struct("UnixSocket")
            .field("kind", &self.kind)
            .field("name", &s.name)
            .field("queued", &s.rx_bytes)
            .field("closed", &s.closed)
            .finish_non_exhaustive()
    }
}

/// Where a path-bound socket's inode is: device and inode number.
type PathKey = (u32, u32, u64);

#[derive(Default)]
struct Names {
    /// By scope (the network namespace), then name (borrowed `&[u8]` lookups).
    abstract_names: BTreeMap<u32, BTreeMap<Vec<u8>, Weak<UnixSocket>>>,
    paths: BTreeMap<PathKey, Weak<UnixSocket>>,
    next_auto: u32,
}

/// Socket names and descriptors in flight: one per system. Abstract names
/// are kept per scope, a number that stands for a network namespace
/// (unix(7): the abstract namespace belongs to the network namespace; 0 is
/// the initial one), while sockets bound to paths are found through the
/// file system by anyone who can reach the path, and descriptors in flight
/// may cross between scopes.
#[derive(Default)]
pub struct Namespace {
    names: SpinMutex<Names>,
    /// Sockets whose queues hold open files (`SCM_RIGHTS`).
    holding: SpinMutex<Vec<Weak<UnixSocket>>>,
    /// Open files in flight.
    in_flight: AtomicUsize,
    /// `UnixFile` descriptors in flight (only these can form GC cycles).
    unix_in_flight: AtomicUsize,
    /// One collection at a time.
    collecting: SpinMutex<()>,
}

impl core::fmt::Debug for Namespace {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Namespace").field("in_flight", &self.in_flight()).finish_non_exhaustive()
    }
}

fn key_of(st: &poly_vfs::Stat) -> PathKey {
    (st.dev.major, st.dev.minor, st.ino)
}

/// Readiness may have changed: these queues get these events once every
/// lock is released. Inline capacity for 2 avoids heap allocation on
/// common 1–2 socket wakes (`connect`, `accept`, `shutdown`, `close`).
#[derive(Default)]
struct Wakes {
    inline: [Option<(Arc<WaitQueue>, PollEvents)>; 2],
    extra: Vec<(Arc<WaitQueue>, PollEvents)>,
}

impl Wakes {
    fn add(&mut self, sock: &UnixSocket, events: PollEvents) {
        let entry = (Arc::clone(&sock.queue), events);
        for slot in &mut self.inline {
            if slot.is_none() {
                *slot = Some(entry);
                return;
            }
        }
        self.extra.push(entry);
    }

    fn run(self) {
        for (q, e) in self.inline.into_iter().flatten() {
            q.notify(e);
        }
        for (q, e) in self.extra {
            q.notify(e);
        }
    }
}

const IN: PollEvents = PollEvents::READABLE;
const OUT: PollEvents = PollEvents::WRITABLE;
const HUP_ALL: PollEvents = PollEvents::from_bits(
    PollEvents::READABLE.bits()
        | PollEvents::WRITABLE.bits()
        | PollEvents::HUP.bits()
        | PollEvents::ERR.bits()
        | PollEvents::RDHUP.bits(),
);

impl Namespace {
    pub fn new() -> Arc<Namespace> {
        Arc::new(Namespace::default())
    }

    #[inline]
    fn add_in_flight(&self, rights: &[Arc<OpenFile>]) {
        if !rights.is_empty() {
            let unix = count_unix_rights(rights);
            self.in_flight.fetch_add(rights.len(), Ordering::AcqRel);
            if unix > 0 {
                self.unix_in_flight.fetch_add(unix, Ordering::AcqRel);
            }
        }
    }

    #[inline]
    fn sub_in_flight(&self, rights: &[Arc<OpenFile>]) {
        if !rights.is_empty() {
            let unix = count_unix_rights(rights);
            self.in_flight.fetch_sub(rights.len(), Ordering::AcqRel);
            if unix > 0 {
                self.unix_in_flight.fetch_sub(unix, Ordering::AcqRel);
            }
        }
    }

    /// The socket bound to abstract name `name` in scope 0, if one is.
    pub fn lookup_abstract(&self, name: &[u8]) -> Option<Arc<UnixSocket>> {
        self.lookup_abstract_in(0, name)
    }

    /// The socket bound to abstract name `name` in `scope`, if one is.
    pub fn lookup_abstract_in(&self, scope: u32, name: &[u8]) -> Option<Arc<UnixSocket>> {
        self.names.lock().abstract_names.get(&scope).and_then(|m| m.get(name)).and_then(Weak::upgrade)
    }

    /// The socket a path names, for `connect` and `sendto`: `ENOENT` and
    /// the path walk's errors, `ECONNREFUSED` if the path is no socket or
    /// no socket is bound to it any more, `EACCES` without write
    /// permission on the socket inode (unix(7)).
    pub fn lookup_path(
        &self,
        vfs: &Vfs,
        ctx: &FsContext,
        cred: &Cred,
        at: At<'_>,
        path: &[u8],
    ) -> Result<Arc<UnixSocket>> {
        let node = vfs.lookup(ctx, cred, at, path, true)?;
        let st = node.stat()?;
        if st.kind() != Some(FileType::Socket) {
            return Err(Errno::ECONNREFUSED);
        }
        node.access(cred, Access::WRITE)?;
        self.names.lock().paths.get(&key_of(&st)).and_then(Weak::upgrade).ok_or(Errno::ECONNREFUSED)
    }

    /// Open files in flight (sent and not yet received or dropped).
    pub fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::Acquire)
    }

    /// Bound names (both namespaces), for tests and diagnostics.
    pub fn bound_names(&self) -> usize {
        let n = self.names.lock();
        n.abstract_names.values().flat_map(|m| m.values()).filter(|w| w.strong_count() > 0).count()
            + n.paths.values().filter(|w| w.strong_count() > 0).count()
    }

    fn note_holding(&self, sock: &Arc<UnixSocket>) {
        self.holding.lock().push(Arc::downgrade(sock));
    }

    fn remove_name(&self, sock: &UnixSocket, name: &Address, key: Option<PathKey>) {
        let mut n = self.names.lock();
        let is_me = |w: &Weak<UnixSocket>| w.upgrade().is_none_or(|s| core::ptr::eq(&*s, sock));
        match name {
            Address::Abstract(a) => {
                if let Some(map) = n.abstract_names.get_mut(&sock.scope) {
                    if map.get(a.as_slice()).is_some_and(is_me) {
                        map.remove(a.as_slice());
                    }
                    if map.is_empty() {
                        n.abstract_names.remove(&sock.scope);
                    }
                }
            }
            Address::Path(_) => {
                if let Some(k) = key
                    && n.paths.get(&k).is_some_and(is_me)
                {
                    n.paths.remove(&k);
                }
            }
            Address::Unnamed => {}
        }
    }
}

impl UnixSocket {
    /// A new, unconnected socket owned by a process with credentials
    /// `creds`, in scope 0.
    pub fn new(ns: &Arc<Namespace>, kind: SocketType, creds: Credentials) -> Arc<UnixSocket> {
        UnixSocket::new_in(ns, 0, kind, creds)
    }

    /// A new, unconnected socket made in `scope` (see [`Namespace`]) by a
    /// process with credentials `creds`.
    pub fn new_in(ns: &Arc<Namespace>, scope: u32, kind: SocketType, creds: Credentials) -> Arc<UnixSocket> {
        Arc::new(UnixSocket {
            ns: Arc::clone(ns),
            scope,
            kind,
            queue: Arc::new(WaitQueue::new()),
            state: SpinMutex::new(State {
                conn: Conn::Fresh,
                peer: None,
                dgram_peer: None,
                name: Address::Unnamed,
                peer_name: Address::Unnamed,
                rx: VecDeque::new(),
                stream_buf: ByteRing::default(),
                stream_meta: VecDeque::new(),
                rx_bytes: 0,
                rd_shut: false,
                wr_shut: false,
                peer_done: false,
                peer_gone: false,
                closed: false,
                error: None,
                kept: None,
                passcred: false,
                creds,
                peer_creds: None,
                sndbuf: DEFAULT_BUFFER,
                rcvbuf: DEFAULT_BUFFER,
                blocked_senders: Vec::new(),
                holds_rights: false,
                path_key: None,
            }),
            rx_bytes_atomic: AtomicUsize::new(0),
            rx_packets_atomic: AtomicUsize::new(0),
            closed_atomic: AtomicBool::new(false),
            rcv_timeout: AtomicU64::new(0),
            snd_timeout: AtomicU64::new(0),
            options: SpinMutex::new(SocketOptions { rcv_lowat: 1, ..SocketOptions::default() }),
        })
    }

    /// socketpair(2): two connected unnamed sockets, each with the other's
    /// (the creator's) credentials as `SO_PEERCRED`.
    pub fn pair(ns: &Arc<Namespace>, kind: SocketType, creds: Credentials) -> (Arc<UnixSocket>, Arc<UnixSocket>) {
        UnixSocket::pair_in(ns, 0, kind, creds)
    }

    /// [`pair`](Self::pair) in `scope`.
    pub fn pair_in(
        ns: &Arc<Namespace>,
        scope: u32,
        kind: SocketType,
        creds: Credentials,
    ) -> (Arc<UnixSocket>, Arc<UnixSocket>) {
        let a = UnixSocket::new_in(ns, scope, kind, creds);
        let b = UnixSocket::new_in(ns, scope, kind, creds);
        for (me, other) in [(&a, &b), (&b, &a)] {
            let mut s = me.state.lock();
            s.peer_creds = Some(creds);
            if kind.connected_kind() {
                s.conn = Conn::Connected;
                s.peer = Some(Arc::clone(other));
            } else {
                s.dgram_peer = Some(Arc::downgrade(other));
            }
        }
        (a, b)
    }

    pub fn kind(&self) -> SocketType {
        self.kind
    }

    /// The scope it was made in.
    pub fn scope(&self) -> u32 {
        self.scope
    }

    /// The queue to wait on for this socket's readiness.
    pub fn wait_queue(&self) -> &Arc<WaitQueue> {
        &self.queue
    }

    // ---- names -----------------------------------------------------------

    fn check_bindable(&self) -> Result<()> {
        let s = self.state.lock();
        if s.closed {
            return Err(Errno::EBADF);
        }
        if s.name != Address::Unnamed {
            return Err(Errno::EINVAL);
        }
        Ok(())
    }

    /// bind(2) in the abstract namespace (`EADDRINUSE` if taken, `EINVAL`
    /// if this socket has a name already; a taken name is reported first:
    /// bind's spec sheet).
    pub fn bind_abstract(self: &Arc<Self>, name: &[u8]) -> Result<()> {
        let taken = |n: &Names| {
            n.abstract_names.get(&self.scope).and_then(|m| m.get(name)).is_some_and(|w| w.strong_count() > 0)
        };
        if taken(&self.ns.names.lock()) {
            return Err(Errno::EADDRINUSE);
        }
        self.check_bindable()?;
        {
            let mut n = self.ns.names.lock();
            if taken(&n) {
                return Err(Errno::EADDRINUSE);
            }
            n.abstract_names.entry(self.scope).or_default().insert(name.to_vec(), Arc::downgrade(self));
        }
        self.set_name(Address::Abstract(name.to_vec()))
    }

    /// Bind to a name in the abstract namespace the kernel picks: a NUL and
    /// five hexadecimal digits (unix(7), "Autobind feature").
    pub fn autobind(self: &Arc<Self>) -> Result<()> {
        self.check_bindable()?;
        let name = {
            let mut n = self.ns.names.lock();
            let mut found = None;
            for _ in 0..(1u32 << 20) {
                let v = n.next_auto & 0xf_ffff;
                n.next_auto = n.next_auto.wrapping_add(1);
                let mut buf = [0u8; 5];
                for shift in 0..5 {
                    buf[4 - shift] = b"0123456789abcdef"[((v >> (shift * 4)) & 0xf) as usize];
                }
                let exists = n
                    .abstract_names
                    .get(&self.scope)
                    .and_then(|m| m.get(buf.as_slice()))
                    .is_some_and(|w| w.strong_count() > 0);
                if !exists {
                    found = Some(buf);
                    break;
                }
            }
            let buf = found.ok_or(Errno::EADDRINUSE)?;
            let name = buf.to_vec();
            n.abstract_names.entry(self.scope).or_default().insert(name.clone(), Arc::downgrade(self));
            name
        };
        self.set_name(Address::Abstract(name))
    }

    /// bind(2) to a path: makes the socket inode (mode `0777` less the
    /// umask, unix(7)) with `Vfs::mknod`; `EADDRINUSE` if the path exists,
    /// even for a socket that has a name already (bind's spec sheet: the
    /// socket's own path again), else `EINVAL` for that.
    pub fn bind_path(self: &Arc<Self>, vfs: &Vfs, ctx: &FsContext, cred: &Cred, at: At<'_>, path: &[u8]) -> Result<()> {
        if self.check_bindable().is_err() {
            return match vfs.stat(ctx, cred, at, path, false) {
                Ok(_) => Err(Errno::EADDRINUSE),
                Err(_) => Err(Errno::EINVAL),
            };
        }
        let made = vfs.mknod(ctx, cred, at, path, FileType::Socket, 0o777, DeviceId::default());
        made.map_err(|e| if e == Errno::EEXIST { Errno::EADDRINUSE } else { e })?;
        let st = vfs.stat(ctx, cred, at, path, false)?;
        let key = key_of(&st);
        self.ns.names.lock().paths.insert(key, Arc::downgrade(self));
        self.state.lock().path_key = Some(key);
        self.set_name(Address::Path(path.to_vec()))
    }

    fn set_name(&self, name: Address) -> Result<()> {
        let mut s = self.state.lock();
        if s.name != Address::Unnamed {
            // Raced with another bind of this socket.
            return Err(Errno::EINVAL);
        }
        s.name = name;
        Ok(())
    }

    /// getsockname(2).
    pub fn local_name(&self) -> Address {
        self.state.lock().name.clone()
    }

    /// getpeername(2): `ENOTCONN` unless connected.
    pub fn peer_name(&self) -> Result<Address> {
        let s = self.state.lock();
        if self.kind.connected_kind() {
            match s.conn {
                Conn::Connected | Conn::Disconnected => Ok(s.peer_name.clone()),
                _ => Err(Errno::ENOTCONN),
            }
        } else {
            let peer = s.dgram_peer.as_ref().and_then(Weak::upgrade).ok_or(Errno::ENOTCONN)?;
            drop(s);
            Ok(peer.local_name())
        }
    }

    // ---- connections -------------------------------------------------------

    /// listen(2): `EINVAL` for a connected or an unbound socket (listen's
    /// spec sheet), `EOPNOTSUPP` for a datagram one. A listening socket's
    /// backlog can be changed by listening again; the queue holds
    /// `backlog + 1` pending connections.
    pub fn listen(self: &Arc<Self>, backlog: usize, creds: Credentials) -> Result<()> {
        if !self.kind.connected_kind() {
            return Err(Errno::EOPNOTSUPP);
        }
        if self.state.lock().name == Address::Unnamed {
            return Err(Errno::EINVAL);
        }
        let mut s = self.state.lock();
        let backlog = backlog.min(MAX_BACKLOG);
        match &mut s.conn {
            Conn::Fresh => {
                s.conn = Conn::Listening(Listen { backlog, pending: VecDeque::new(), connectors: Vec::new() });
                s.creds = creds;
                Ok(())
            }
            Conn::Listening(l) => {
                l.backlog = backlog;
                Ok(())
            }
            _ => Err(Errno::EINVAL),
        }
    }

    /// Whether `listen` was called (`SO_ACCEPTCONN`).
    pub fn is_listening(&self) -> bool {
        matches!(self.state.lock().conn, Conn::Listening(_))
    }

    /// connect(2) of a stream or sequenced-packet socket to the listening
    /// socket `target`, or of a datagram socket (its default destination
    /// and only source). `EAGAIN` while the backlog is full (this socket
    /// is woken when a slot frees), `ECONNREFUSED` if `target` does not
    /// listen, `EPROTOTYPE` for a socket of another type, `EISCONN` if
    /// connected already, `EINVAL` on a listening socket.
    pub fn connect(self: &Arc<Self>, target: &Arc<UnixSocket>, creds: Credentials) -> Result<()> {
        if target.kind != self.kind {
            return Err(Errno::EPROTOTYPE);
        }
        if !self.kind.connected_kind() {
            return self.connect_dgram(target);
        }
        let passcred_unnamed = {
            let s = self.state.lock();
            match s.conn {
                Conn::Fresh => {}
                Conn::Listening(_) => return Err(Errno::EINVAL),
                Conn::Connected | Conn::Disconnected => return Err(Errno::EISCONN),
            }
            s.passcred && s.name == Address::Unnamed
        };
        if passcred_unnamed {
            // unix(7): SO_PASSCRED on an unbound socket autobinds it.
            let _ = self.autobind();
        }
        let my_name = self.local_name();
        // The server's end, handed out by accept: in the listener's scope.
        let server = UnixSocket::new_in(&self.ns, target.scope, self.kind, creds);
        let (listener_name, listener_creds) = {
            let mut t = target.state.lock();
            let name = t.name.clone();
            let lcreds = t.creds;
            let Conn::Listening(l) = &mut t.conn else { return Err(Errno::ECONNREFUSED) };
            if l.pending.len() > l.backlog {
                l.connectors.push(Arc::downgrade(self));
                return Err(Errno::EAGAIN);
            }
            {
                let mut e = server.state.lock();
                e.conn = Conn::Connected;
                e.peer = Some(Arc::clone(self));
                e.name = name.clone();
                e.peer_name = my_name;
                e.peer_creds = Some(creds);
                e.creds = lcreds;
            }
            l.pending.push_back(Arc::clone(&server));
            (name, lcreds)
        };
        {
            let mut s = self.state.lock();
            s.conn = Conn::Connected;
            s.peer = Some(server);
            s.peer_name = listener_name;
            s.peer_creds = Some(listener_creds);
            s.creds = creds;
        }
        let mut w = Wakes::default();
        w.add(target, IN);
        w.add(self, OUT);
        w.run();
        Ok(())
    }

    fn connect_dgram(self: &Arc<Self>, target: &Arc<UnixSocket>) -> Result<()> {
        if target.state.lock().closed {
            return Err(Errno::ECONNREFUSED);
        }
        let mut s = self.state.lock();
        s.dgram_peer = Some(Arc::downgrade(target));
        s.peer_creds = Some(target.state.lock().creds);
        Ok(())
    }

    /// connect(2) with `AF_UNSPEC` on a datagram socket: no default
    /// destination any more.
    pub fn disconnect(&self) -> Result<()> {
        if self.kind.connected_kind() {
            return Err(Errno::EINVAL);
        }
        self.state.lock().dgram_peer = None;
        Ok(())
    }

    /// Is this a connected stream or sequenced-packet socket (perhaps with
    /// its peer gone)?
    pub fn is_connected(&self) -> bool {
        matches!(self.state.lock().conn, Conn::Connected | Conn::Disconnected)
    }

    /// accept(2): the next pending connection; `EAGAIN` if none, `EINVAL`
    /// if not listening, `EOPNOTSUPP` for a datagram socket.
    pub fn accept(&self) -> Result<Arc<UnixSocket>> {
        if !self.kind.connected_kind() {
            return Err(Errno::EOPNOTSUPP);
        }
        let (sock, connectors) = {
            let mut s = self.state.lock();
            let Conn::Listening(l) = &mut s.conn else { return Err(Errno::EINVAL) };
            let sock = l.pending.pop_front().ok_or(Errno::EAGAIN)?;
            (sock, core::mem::take(&mut l.connectors))
        };
        // A slot freed: connectors waiting for one try again.
        let mut w = Wakes::default();
        for c in connectors.iter().filter_map(Weak::upgrade) {
            w.add(&c, OUT);
        }
        w.run();
        Ok(sock)
    }

    // ---- data ----------------------------------------------------------------

    /// send(2) / sendmsg(2): queue `data` (with `anc`) at the peer, or at
    /// `to` for a datagram socket. Streams take what fits (at least one
    /// byte) and return how much; datagram and sequenced-packet sockets
    /// take all of it or nothing. `creds` are the sender's, reported to a
    /// receiver with `SO_PASSCRED` unless `anc.creds` names others.
    ///
    /// Errors: `EAGAIN` without room, `EPIPE` on a stream whose peer is
    /// gone or that shut down writing, `ENOTCONN` without a peer or
    /// destination, `EISCONN` with a destination on a connected socket,
    /// `EMSGSIZE` for a datagram above the send buffer, `EINVAL` for more
    /// than [`SCM_MAX_FD`] descriptors, `ECONNREFUSED`, `EPROTOTYPE`,
    /// `EPERM` (see the crate documentation).
    pub fn send(
        self: &Arc<Self>,
        data: &[u8],
        to: Option<&Arc<UnixSocket>>,
        anc: Ancillary,
        creds: Credentials,
    ) -> Result<usize> {
        if anc.rights.len() > SCM_MAX_FD {
            return Err(Errno::EINVAL);
        }
        if self.kind.connected_kind() {
            self.send_connected(data, to, anc, creds)
        } else {
            self.send_dgram(data, to, anc, creds)
        }
    }

    fn send_connected(
        self: &Arc<Self>,
        data: &[u8],
        to: Option<&Arc<UnixSocket>>,
        anc: Ancillary,
        creds: Credentials,
    ) -> Result<usize> {
        let (peer, from, limit) = {
            let s = self.state.lock();
            match s.conn {
                Conn::Fresh | Conn::Listening(_) => {
                    return Err(if to.is_some() { Errno::EOPNOTSUPP } else { Errno::ENOTCONN });
                }
                Conn::Connected | Conn::Disconnected => {}
            }
            if to.is_some() {
                return Err(Errno::EISCONN);
            }
            if s.wr_shut || s.peer_gone {
                return Err(Errno::EPIPE);
            }
            let Some(peer) = s.peer.clone() else { return Err(Errno::EPIPE) };
            (peer, s.name.clone(), s.sndbuf)
        };
        if self.kind == SocketType::SeqPacket && data.len() > limit.saturating_sub(DGRAM_OVERHEAD) {
            return Err(Errno::EMSGSIZE);
        }
        if data.is_empty() && self.kind == SocketType::Stream {
            // Nothing to queue; descriptors need a byte to travel with
            // (unix(7)) and are dropped.
            return Ok(0);
        }
        let n = {
            let mut p = peer.state.lock();
            if p.closed || p.rd_shut {
                return Err(Errno::EPIPE);
            }
            let room = limit.saturating_sub(p.rx_bytes);
            let n = match self.kind {
                SocketType::Stream => data.len().min(room),
                _ if p.rx.is_empty() || data.len() <= room => data.len(),
                _ => 0,
            };
            if n == 0 && !(self.kind == SocketType::SeqPacket && data.is_empty()) {
                drop(p);
                return Err(Errno::EAGAIN);
            }
            let rights = anc.rights;
            let held = !rights.is_empty();
            self.ns.add_in_flight(&rights);
            p.rx_bytes += n;
            peer.rx_bytes_atomic.store(p.rx_bytes, Ordering::Release);
            let pkt_creds = anc.creds.unwrap_or(creds);
            if self.kind == SocketType::Stream {
                p.stream_buf.push_slice(&data[..n]);
                let coalesced = if !held
                    && let Some(back) = p.stream_meta.back_mut()
                    && back.rights.is_empty()
                    && back.creds == pkt_creds
                    && back.from == from
                {
                    back.len += n;
                    true
                } else {
                    false
                };
                if !coalesced {
                    p.stream_meta.push_back(StreamMeta { len: n, from, creds: pkt_creds, rights });
                }
            } else {
                p.rx.push_back(Packet { data: data[..n].to_vec(), from, creds: pkt_creds, rights });
                peer.rx_packets_atomic.store(p.rx.len(), Ordering::Release);
            }
            let note = held && !p.holds_rights;
            if note {
                p.holds_rights = true;
            }
            drop(p);
            if note {
                self.ns.note_holding(&peer);
            }
            n
        };
        peer.queue.notify(IN);
        Ok(n)
    }

    fn send_dgram(
        self: &Arc<Self>,
        data: &[u8],
        to: Option<&Arc<UnixSocket>>,
        anc: Ancillary,
        creds: Credentials,
    ) -> Result<usize> {
        let (dest, from, limit, passcred_unnamed) = {
            let s = self.state.lock();
            if s.wr_shut {
                return Err(Errno::EPIPE);
            }
            let connected = s.dgram_peer.clone();
            let dest = match (to, connected) {
                (Some(_), Some(_)) => return Err(Errno::EISCONN),
                (Some(t), None) => Arc::clone(t),
                (None, Some(w)) => w.upgrade().ok_or(Errno::ECONNREFUSED)?,
                (None, None) => return Err(Errno::ENOTCONN),
            };
            (dest, s.name.clone(), s.sndbuf, s.passcred && s.name == Address::Unnamed)
        };
        if dest.kind != SocketType::Datagram {
            return Err(Errno::EPROTOTYPE);
        }
        if data.len() > limit.saturating_sub(DGRAM_OVERHEAD) {
            return Err(Errno::EMSGSIZE);
        }
        let from = if passcred_unnamed && self.autobind().is_ok() { self.local_name() } else { from };
        let payload = data.to_vec();
        {
            let mut d = dest.state.lock();
            if d.closed {
                return Err(Errno::ECONNREFUSED);
            }
            if let Some(p) = &d.dgram_peer
                && !core::ptr::eq(p.as_ptr(), Arc::as_ptr(self))
            {
                // A connected datagram socket takes datagrams from its peer
                // only (connect(2)).
                return Err(Errno::EPERM);
            }
            if d.rd_shut {
                return Err(Errno::EPIPE);
            }
            let full = !d.rx.is_empty() && (d.rx.len() >= MAX_DGRAM_QUEUE || d.rx_bytes + data.len() > DEFAULT_BUFFER);
            if full {
                d.blocked_senders.push(Arc::downgrade(self));
                return Err(Errno::EAGAIN);
            }
            let rights = anc.rights;
            let held = !rights.is_empty();
            self.ns.add_in_flight(&rights);
            d.rx_bytes += data.len();
            dest.rx_bytes_atomic.store(d.rx_bytes, Ordering::Release);
            d.rx.push_back(Packet { data: payload, from, creds: anc.creds.unwrap_or(creds), rights });
            dest.rx_packets_atomic.store(d.rx.len(), Ordering::Release);
            let note = held && !d.holds_rights;
            if note {
                d.holds_rights = true;
            }
            drop(d);
            if note {
                self.ns.note_holding(&dest);
            }
        }
        dest.queue.notify(IN);
        Ok(data.len())
    }

    /// recv(2) / recvmsg(2): see the crate documentation for what one
    /// receive takes. `EAGAIN` with nothing queued (unless at end of
    /// file: `len` 0), `EINVAL` on a listening socket, `ENOTCONN` on an
    /// unconnected stream, a pending `ECONNRESET` once the queue is empty.
    pub fn recv(&self, buf: &mut [u8], peek: bool) -> Result<Received> {
        let (r, peer_wake, senders_wake) = self.recv_locked(buf, peek)?;
        if let Some(p) = peer_wake {
            p.queue.notify(OUT);
        }
        for snd in senders_wake.iter().filter_map(Weak::upgrade) {
            snd.queue.notify(OUT);
        }
        Ok(r)
    }

    fn recv_locked(&self, buf: &mut [u8], peek: bool) -> Result<RecvLocked> {
        let mut s = self.state.lock();
        if let Some(e) = s.kept.take() {
            return Err(e);
        }
        if let Conn::Listening(_) = s.conn {
            return Err(Errno::EINVAL);
        }
        let empty = if self.kind == SocketType::Stream { s.stream_meta.is_empty() } else { s.rx.is_empty() };
        if empty {
            if let Some(e) = s.error.take() {
                return Err(e);
            }
            let eof = s.rd_shut || s.peer_done || matches!(s.conn, Conn::Disconnected);
            if self.kind.connected_kind() && matches!(s.conn, Conn::Fresh) && !s.rd_shut {
                return Err(Errno::ENOTCONN);
            }
            if eof || (!self.kind.connected_kind() && s.rd_shut) {
                return Ok((
                    Received { len: 0, full_len: 0, from: Address::Unnamed, rights: Vec::new(), creds: None },
                    None,
                    Vec::new(),
                ));
            }
            return Err(Errno::EAGAIN);
        }
        let passcred = s.passcred;
        if self.kind != SocketType::Stream {
            let p = s.rx.front().expect("not empty");
            let n = p.data.len().min(buf.len());
            buf[..n].copy_from_slice(&p.data[..n]);
            let full_len = p.data.len();
            let from = p.from.clone();
            let creds = passcred.then_some(p.creds);
            let mut dropped_pkt = None;
            let (rights, peer_wake, senders_wake) = if peek {
                (p.rights.clone(), None, Vec::new())
            } else {
                let mut p = s.rx.pop_front().expect("not empty");
                s.rx_bytes -= p.data.len();
                self.rx_bytes_atomic.store(s.rx_bytes, Ordering::Release);
                self.rx_packets_atomic.store(s.rx.len(), Ordering::Release);
                let rights = core::mem::take(&mut p.rights);
                self.ns.sub_in_flight(&rights);
                dropped_pkt = Some(p);
                let wake_peer = if full_len > 0 { s.peer.clone() } else { None };
                let wake_senders = if full_len > 0 { core::mem::take(&mut s.blocked_senders) } else { Vec::new() };
                (rights, wake_peer, wake_senders)
            };
            drop(s);
            drop(dropped_pkt);
            return Ok((Received { len: n, full_len, from, rights, creds }, peer_wake, senders_wake));
        }
        // A stream: copy bytes directly from the ring buffer up to any
        // ancillary (`SCM_RIGHTS`) barrier or `SO_PASSCRED` boundary.
        let mut copied = 0;
        let mut rights = Vec::new();
        let mut first_creds = None;
        let mut from = Address::Unnamed;
        if peek {
            let mut index = 0;
            while copied < buf.len() {
                let Some(m) = s.stream_meta.get(index) else { break };
                if let Some(c) = first_creds
                    && passcred
                    && c != m.creds
                {
                    break;
                }
                if index == 0 {
                    first_creds = Some(m.creds);
                    from = m.from.clone();
                }
                let n = m.len.min(buf.len() - copied);
                s.stream_buf.copy_at(copied, &mut buf[copied..copied + n]);
                copied += n;
                if !m.rights.is_empty() {
                    rights = m.rights.clone();
                    break;
                }
                index += 1;
            }
            let creds = if passcred { first_creds } else { None };
            return Ok((Received { len: copied, full_len: copied, from, rights, creds }, None, Vec::new()));
        }
        let mut first = true;
        while copied < buf.len() {
            let Some(m) = s.stream_meta.front_mut() else { break };
            if let Some(c) = first_creds
                && passcred
                && c != m.creds
            {
                break;
            }
            if first {
                first = false;
                first_creds = Some(m.creds);
                if m.from != Address::Unnamed {
                    from = m.from.clone();
                }
            }
            let n = m.len.min(buf.len() - copied);
            m.len -= n;
            copied += n;
            let barrier = !m.rights.is_empty();
            if barrier {
                rights = core::mem::take(&mut m.rights);
                self.ns.sub_in_flight(&rights);
            }
            if m.len == 0 {
                s.stream_meta.pop_front();
            }
            if barrier {
                break;
            }
        }
        if copied > 0 {
            s.stream_buf.pop_into(&mut buf[..copied]);
            s.rx_bytes -= copied;
            self.rx_bytes_atomic.store(s.rx_bytes, Ordering::Release);
        }
        let peer_wake = if copied > 0 { s.peer.clone() } else { None };
        let creds = if passcred { first_creds } else { None };
        drop(s);
        Ok((Received { len: copied, full_len: copied, from, rights, creds }, peer_wake, Vec::new()))
    }

    /// Bytes a read would return (`FIONREAD`): everything queued for a
    /// stream, the next packet's size otherwise. `EINVAL` on a listening
    /// socket (unix(7)).
    pub fn bytes_readable(&self) -> Result<usize> {
        let s = self.state.lock();
        if let Conn::Listening(_) = s.conn {
            return Err(Errno::EINVAL);
        }
        Ok(match self.kind {
            SocketType::Stream => s.rx_bytes,
            _ => s.rx.front().map_or(0, |p| p.data.len()),
        })
    }

    /// Bytes this socket has queued at its peer that the peer has not read
    /// (`SIOCOUTQ`, for connected sockets; 0 otherwise).
    pub fn send_queued(&self) -> usize {
        let peer = self.state.lock().peer.clone();
        peer.map_or(0, |p| p.state.lock().rx_bytes)
    }

    /// shutdown(2). The peer sees end of file (`SHUT_WR`) or gets `EPIPE`
    /// when it writes (`SHUT_RD`). A socket that is not connected accepts
    /// it too (shutdown's spec sheet: an unconnected `AF_UNIX` stream).
    pub fn shutdown(&self, how: Shutdown) -> Result<()> {
        let peer = {
            let mut s = self.state.lock();
            if matches!(how, Shutdown::Read | Shutdown::Both) {
                s.rd_shut = true;
            }
            if matches!(how, Shutdown::Write | Shutdown::Both) {
                s.wr_shut = true;
            }
            s.peer.clone()
        };
        if let Some(p) = &peer {
            let mut ps = p.state.lock();
            if matches!(how, Shutdown::Write | Shutdown::Both) {
                ps.peer_done = true;
            }
            if matches!(how, Shutdown::Read | Shutdown::Both) {
                ps.peer_gone = true;
            }
        }
        let mut w = Wakes::default();
        w.add(self, HUP_ALL);
        if let Some(p) = &peer {
            w.add(p, HUP_ALL);
        }
        w.run();
        Ok(())
    }

    /// The last reference from user space is gone (close(2) of the last
    /// descriptor): drop the name, the queue (and the descriptors in it)
    /// and pending connections, and tell the peer.
    pub fn close(&self) {
        let (peer, queue, stream_meta, pending, name, key, connectors, senders, had_data) = {
            let mut s = self.state.lock();
            if s.closed {
                return;
            }
            s.closed = true;
            self.closed_atomic.store(true, Ordering::Release);
            let had_data = !s.rx.is_empty() || !s.stream_meta.is_empty();
            let queue = core::mem::take(&mut s.rx);
            let stream_meta = core::mem::take(&mut s.stream_meta);
            s.stream_buf.clear();
            s.rx_bytes = 0;
            self.rx_bytes_atomic.store(0, Ordering::Release);
            self.rx_packets_atomic.store(0, Ordering::Release);
            let (pending, connectors) = match core::mem::replace(&mut s.conn, Conn::Disconnected) {
                Conn::Listening(l) => (l.pending, l.connectors),
                _ => (VecDeque::new(), Vec::new()),
            };
            let key = s.path_key.take();
            (
                s.peer.take(),
                queue,
                stream_meta,
                pending,
                s.name.clone(),
                key,
                connectors,
                core::mem::take(&mut s.blocked_senders),
                had_data,
            )
        };
        self.ns.remove_name(self, &name, key);
        let mut w = Wakes::default();
        if let Some(p) = &peer {
            let mut ps = p.state.lock();
            ps.peer_done = true;
            ps.peer_gone = true;
            if matches!(ps.conn, Conn::Connected) {
                ps.conn = Conn::Disconnected;
            }
            if had_data {
                ps.error = Some(Errno::ECONNRESET);
            }
            drop(ps);
            w.add(p, HUP_ALL);
        }
        for c in connectors.iter().filter_map(Weak::upgrade) {
            w.add(&c, HUP_ALL);
        }
        for snd in senders.iter().filter_map(Weak::upgrade) {
            w.add(&snd, HUP_ALL);
        }
        w.add(self, HUP_ALL);
        // Connections nobody accepted end: their clients see a reset.
        for e in &pending {
            let peer = e.state.lock().peer.clone();
            if let Some(c) = peer {
                c.state.lock().error = Some(Errno::ECONNRESET);
            }
            e.close();
        }
        for p in &queue {
            self.ns.sub_in_flight(&p.rights);
        }
        for m in &stream_meta {
            self.ns.sub_in_flight(&m.rights);
        }
        drop(peer);
        // The queued descriptors go now, with no lock held (closing one may
        // close sockets in turn).
        drop(queue);
        drop(stream_meta);
        drop(pending);
        w.run();
    }

    /// Whether the socket was closed.
    pub fn is_closed(&self) -> bool {
        self.closed_atomic.load(Ordering::Acquire)
    }

    // ---- readiness and options -------------------------------------------------

    /// What the socket is ready for (poll(2), socket(7)'s table).
    pub fn poll(&self) -> PollEvents {
        let s = self.state.lock();
        let mut e = PollEvents::NONE;
        if s.error.is_some() {
            e = e | PollEvents::ERR;
        }
        match &s.conn {
            Conn::Listening(l) => {
                if !l.pending.is_empty() {
                    e = e | IN;
                }
                return e;
            }
            Conn::Fresh if self.kind.connected_kind() => {
                // Never connected: nothing to read or write.
                return e | PollEvents::HUP | OUT;
            }
            _ => {}
        }
        let has_rx = if self.kind == SocketType::Stream { !s.stream_meta.is_empty() } else { !s.rx.is_empty() };
        if has_rx || s.rd_shut || s.peer_done || s.error.is_some() || s.kept.is_some() {
            e = e | IN;
        }
        if s.rd_shut || s.peer_done {
            e = e | PollEvents::RDHUP;
        }
        let both = (s.rd_shut || s.peer_done) && (s.wr_shut || s.peer_gone);
        if both || matches!(s.conn, Conn::Disconnected) {
            e = e | PollEvents::HUP;
        }
        if s.wr_shut || s.peer_gone {
            // A write would not block: it fails at once.
            return e | OUT;
        }
        // Check peer writability lock-free via atomic mirrors (no peer lock,
        // no `Arc<UnixSocket>` refcount churn on connected sockets).
        let writable = if self.kind.connected_kind() {
            match &s.peer {
                None => false,
                Some(p) => {
                    p.closed_atomic.load(Ordering::Acquire) || p.rx_bytes_atomic.load(Ordering::Acquire) < s.sndbuf
                }
            }
        } else {
            match s.dgram_peer.as_ref().and_then(Weak::upgrade) {
                None => true,
                Some(p) => {
                    p.closed_atomic.load(Ordering::Acquire)
                        || (p.rx_packets_atomic.load(Ordering::Acquire) < MAX_DGRAM_QUEUE
                            && p.rx_bytes_atomic.load(Ordering::Acquire) < DEFAULT_BUFFER)
                }
            }
        };
        if writable {
            e = e | OUT;
        }
        e
    }

    /// `SO_PASSCRED`.
    pub fn set_passcred(&self, on: bool) {
        self.state.lock().passcred = on;
    }

    pub fn passcred(&self) -> bool {
        self.state.lock().passcred
    }

    /// `SO_PEERCRED`: the peer's credentials as of `connect`, `listen` or
    /// `socketpair` (unix(7)); `None` when not connected.
    pub fn peer_credentials(&self) -> Option<Credentials> {
        self.state.lock().peer_creds
    }

    /// `SO_SNDBUF` / `SO_RCVBUF` as set (already doubled and clamped by the
    /// caller).
    pub fn set_buffers(&self, send: Option<usize>, recv: Option<usize>) {
        let mut s = self.state.lock();
        if let Some(v) = send {
            s.sndbuf = v.max(MIN_SNDBUF);
        }
        if let Some(v) = recv {
            s.rcvbuf = v.max(MIN_RCVBUF);
        }
    }

    /// `(SO_SNDBUF, SO_RCVBUF)`.
    pub fn buffers(&self) -> (usize, usize) {
        let s = self.state.lock();
        (s.sndbuf, s.rcvbuf)
    }

    /// Keep `e` for the next receive, which fails with it once, whatever is
    /// queued (recvmmsg(2): an error after the first message is returned
    /// by the next receive call).
    pub fn keep_error(&self, e: Errno) {
        self.state.lock().kept = Some(e);
    }

    /// `SO_ERROR`: take the pending error.
    pub fn take_error(&self) -> Option<Errno> {
        self.state.lock().error.take()
    }

    /// `SO_RCVTIMEO` / `SO_SNDTIMEO` in nanoseconds (0: none).
    pub fn set_timeouts(&self, recv: Option<u64>, send: Option<u64>) {
        if let Some(t) = recv {
            self.rcv_timeout.store(t, Ordering::Relaxed);
        }
        if let Some(t) = send {
            self.snd_timeout.store(t, Ordering::Relaxed);
        }
    }

    /// `(SO_RCVTIMEO, SO_SNDTIMEO)` in nanoseconds; 0 for none.
    pub fn timeouts(&self) -> (u64, u64) {
        (self.rcv_timeout.load(Ordering::Relaxed), self.snd_timeout.load(Ordering::Relaxed))
    }

    /// Read or change the generic options.
    pub fn with_options<R>(&self, f: impl FnOnce(&mut SocketOptions) -> R) -> R {
        f(&mut self.options.lock())
    }

    /// The credentials of the owning process, as `read` / `write` use them.
    pub fn owner_credentials(&self) -> Credentials {
        self.state.lock().creds
    }
}

impl Drop for UnixSocket {
    fn drop(&mut self) {
        // A socket that was never closed (an unaccepted connection whose
        // listener is gone without closing it, a test's socket): its
        // queued descriptors leave the in-flight count with it.
        let s = self.state.get_mut();
        for p in &s.rx {
            self.ns.sub_in_flight(&p.rights);
        }
        for m in &s.stream_meta {
            self.ns.sub_in_flight(&m.rights);
        }
    }
}

/// The open file behind a socket descriptor.
pub struct UnixFile {
    sock: Arc<UnixSocket>,
}

impl UnixFile {
    pub fn new(sock: Arc<UnixSocket>) -> UnixFile {
        UnixFile { sock }
    }

    pub fn socket(&self) -> &Arc<UnixSocket> {
        &self.sock
    }
}

impl core::fmt::Debug for UnixFile {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("UnixFile").field(&self.sock).finish()
    }
}

impl Drop for UnixFile {
    fn drop(&mut self) {
        self.sock.close();
    }
}

fn nonzero(t: u64) -> Option<u64> {
    (t != 0).then_some(t)
}

impl FileObject for UnixFile {
    fn read(&self, buf: &mut [u8]) -> Result<usize> {
        // Descriptors that came with the data are dropped (read(2) has no
        // way to take them).
        self.sock.recv(buf, false).map(|r| r.len)
    }

    fn write(&self, buf: &[u8]) -> Result<usize> {
        let creds = self.sock.owner_credentials();
        self.sock.send(buf, None, Ancillary::default(), creds)
    }

    fn poll(&self) -> PollEvents {
        self.sock.poll()
    }

    fn wait_queue(&self) -> Option<&Arc<WaitQueue>> {
        Some(&self.sock.queue)
    }

    fn bytes_readable(&self) -> Option<usize> {
        self.sock.bytes_readable().ok()
    }

    fn timeouts(&self) -> (Option<u64>, Option<u64>) {
        let (r, w) = self.sock.timeouts();
        (nonzero(r), nonzero(w))
    }
}

#[cfg(test)]
mod ring_tests {
    use super::*;

    #[test]
    fn byte_ring_wraparound_and_peek_parity() {
        let mut ring = ByteRing::default();
        let mut model = VecDeque::new();
        let mut seq = 0u8;
        for step in 0..200 {
            let push_len = ((step * 37) % 193) + 1;
            let mut chunk = Vec::with_capacity(push_len);
            for _ in 0..push_len {
                chunk.push(seq);
                seq = seq.wrapping_add(1);
            }
            ring.push_slice(&chunk);
            model.extend(&chunk);
            assert_eq!(ring.len, model.len());

            // Verify peek at an arbitrary offset across wrap boundaries.
            let skip = (step * 13) % ring.len;
            let peek_len = ((step * 29) % (ring.len - skip)).min(97);
            let mut peeked = alloc::vec![0u8; peek_len];
            ring.copy_at(skip, &mut peeked);
            let expected_peek: Vec<u8> = model.iter().skip(skip).take(peek_len).copied().collect();
            assert_eq!(peeked, expected_peek);

            // Pop a varying slice.
            let pop_len = ((step * 53) % ring.len).max(1);
            let mut got = alloc::vec![0u8; pop_len];
            ring.pop_into(&mut got);
            let expected: Vec<u8> = model.drain(..pop_len).collect();
            assert_eq!(got, expected);
            assert_eq!(ring.len, model.len());
        }
        ring.clear();
        assert_eq!(ring.len, 0);
    }
}
