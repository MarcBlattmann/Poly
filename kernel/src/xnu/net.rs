//! BSD socket system calls and `poll`/`select` for the XNU personality.
//!
//! Uses Darwin's `sockaddr` (`sa_len: u8, sa_family: u8`), `AF_INET6 = 30`,
//! `SOL_SOCKET = 0xffff`, and `msghdr`/`cmsghdr` (4-byte aligned `cmsg_len`)
//! over Poly's `poly_unix::UnixFile` and `crate::net::file::InetSocket`.

use crate::fs::poll::ThreadBlocker;
use crate::fs::{self, FileType, OpenFile, OpenFlags};
use crate::net::file::{InetSocket, errno as net_errno};
use crate::net::{Domain, Protocol, Shutdown as NetShutdown, SockType as NetType};
use crate::process::{Process, ThreadFlags};
use crate::time;
use crate::user;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use poly_abi::{Outcome, RFLAGS_CF, SyscallRegs};
use poly_personality_xnu::bsd::errno;
use poly_unix::{Address, Ancillary, Credentials, Shutdown as UnixShutdown, SocketType, UnixFile, UnixSocket};
use poly_vfs::poll::{self, Timeout, WaitQueue};
use poly_vfs::{At, FileObject, PollEvents};

const AF_UNSPEC: u8 = 0;
const AF_UNIX: u8 = 1;
const AF_INET: u8 = 2;
const AF_INET6: u8 = 30;

const SOCK_STREAM: u32 = 1;
const SOCK_DGRAM: u32 = 2;
const SOCK_RAW: u32 = 3;
const SOCK_SEQPACKET: u32 = 5;

const SOL_SOCKET: i32 = 0xffff;
const IPPROTO_TCP: i32 = 6;
const IPPROTO_UDP: i32 = 17;
const IPPROTO_IPV6: i32 = 41;

const SO_ACCEPTCONN: i32 = 0x0002;
const SO_REUSEADDR: i32 = 0x0004;
const SO_KEEPALIVE: i32 = 0x0008;
const SO_BROADCAST: i32 = 0x0020;
const SO_LINGER: i32 = 0x0080;
const SO_OOBINLINE: i32 = 0x0100;
const SO_REUSEPORT: i32 = 0x0200;
const SO_SNDBUF: i32 = 0x1001;
const SO_RCVBUF: i32 = 0x1002;
const SO_SNDLOWAT: i32 = 0x1003;
const SO_RCVLOWAT: i32 = 0x1004;
const SO_SNDTIMEO: i32 = 0x1005;
const SO_RCVTIMEO: i32 = 0x1006;
const SO_ERROR: i32 = 0x1007;
const SO_TYPE: i32 = 0x1008;
const SO_NOSIGPIPE: i32 = 0x1022;

const TCP_NODELAY: i32 = 0x01;
const TCP_MAXSEG: i32 = 0x02;
const IPV6_V6ONLY: i32 = 27;

const MSG_PEEK: i32 = 0x2;
const MSG_WAITALL: i32 = 0x40;
const MSG_DONTWAIT: i32 = 0x80;
const MSG_CTRUNC: i32 = 0x20;
const SCM_RIGHTS: i32 = 0x01;

const POLLIN: i16 = 0x0001;
const POLLPRI: i16 = 0x0002;
const POLLOUT: i16 = 0x0004;
const POLLERR: i16 = 0x0008;
const POLLHUP: i16 = 0x0010;
const POLLNVAL: i16 = 0x0020;
const POLLRDNORM: i16 = 0x0040;
const POLLWRNORM: i16 = 0x0004;

/// Try to handle a Darwin BSD socket / `poll` / `select` syscall.
pub fn try_dispatch(process: &Process, flags: &Arc<ThreadFlags>, regs: &mut SyscallRegs) -> Option<Outcome> {
    let (cls, num) = poly_personality_xnu::decode(regs.rax);
    if cls != poly_personality_xnu::Class::Bsd {
        return None;
    }
    let res: Result<u64, u32> = match num {
        27 | 401 => sys_recvmsg(process, flags, regs.rdi as i32, regs.rsi, regs.rdx as i32),
        28 | 402 => sys_sendmsg(process, flags, regs.rdi as i32, regs.rsi, regs.rdx as i32),
        29 | 403 => sys_recvfrom(
            process,
            flags,
            regs.rdi as i32,
            regs.rsi,
            regs.rdx as usize,
            regs.r10 as i32,
            regs.r8,
            regs.r9,
        ),
        30 | 404 => sys_accept(process, flags, regs.rdi as i32, regs.rsi, regs.rdx),
        31 => sys_sockname(process, regs.rdi as i32, regs.rsi, regs.rdx, true),
        32 => sys_sockname(process, regs.rdi as i32, regs.rsi, regs.rdx, false),
        93 | 407 => sys_select(process, flags, regs.rdi as i32, regs.rsi, regs.rdx, regs.r10, regs.r8),
        97 => sys_socket(process, regs.rdi as i32, regs.rsi as u32, regs.rdx as i32),
        98 | 409 => sys_connect(process, flags, regs.rdi as i32, regs.rsi, regs.rdx as u32),
        104 => sys_bind(process, regs.rdi as i32, regs.rsi, regs.rdx as u32),
        105 => sys_setsockopt(process, regs.rdi as i32, regs.rsi as i32, regs.rdx as i32, regs.r10, regs.r8 as u32),
        106 => sys_listen(process, regs.rdi as i32, regs.rsi as i32),
        118 => sys_getsockopt(process, regs.rdi as i32, regs.rsi as i32, regs.rdx as i32, regs.r10, regs.r8),
        133 | 413 => sys_sendto(
            process,
            flags,
            regs.rdi as i32,
            regs.rsi,
            regs.rdx as usize,
            regs.r10 as i32,
            regs.r8,
            regs.r9 as u32,
        ),
        134 => sys_shutdown(process, regs.rdi as i32, regs.rsi as i32),
        135 => sys_socketpair(process, regs.rdi as i32, regs.rsi as u32, regs.rdx as i32, regs.r10),
        230 | 417 => sys_poll(process, flags, regs.rdi, regs.rsi as usize, regs.rdx as i32),
        _ => return None,
    };
    match res {
        Ok(val) => {
            regs.rax = val;
            regs.rflags &= !RFLAGS_CF;
        }
        Err(e) => {
            regs.rax = u64::from(e);
            regs.rflags |= RFLAGS_CF;
        }
    }
    Some(Outcome::Handled)
}

fn de(e: poly_vfs::Errno) -> u32 {
    errno::from_linux(e as u32)
}

fn nerr(e: poly_net::Errno) -> u32 {
    de(net_errno(e))
}

fn timeout(nonblock: bool, ns: u64) -> Timeout {
    if nonblock {
        Timeout::Now
    } else if ns == 0 {
        Timeout::Never
    } else {
        Timeout::At(time::now_ns().saturating_add(ns))
    }
}

fn wait_for<T>(
    process: &Process,
    flags: &Arc<ThreadFlags>,
    queue: &Arc<WaitQueue>,
    interest: PollEvents,
    wait: Timeout,
    attempt: impl FnMut() -> Result<T, poly_vfs::Errno>,
) -> Result<T, u32> {
    let mut blocker = ThreadBlocker::new(process, Arc::clone(flags));
    poll::wait_until_done(queue, interest, &mut blocker, wait, attempt).map_err(de)
}

enum Sock {
    Unix(Arc<UnixFile>),
    Inet(Arc<InetSocket>),
}

fn sock_file(process: &Process, fd: i32) -> Result<(Arc<OpenFile>, Sock), u32> {
    let file = process.files.file(fd).map_err(de)?;
    if let Some(u) = file.object_as::<UnixFile>() {
        return Ok((file, Sock::Unix(u)));
    }
    if let Some(i) = file.object_as::<InetSocket>() {
        return Ok((file, Sock::Inet(i)));
    }
    Err(errno::from_linux(88)) // ENOTSOCK (Darwin 38)
}

fn unix_creds(process: &Process) -> Credentials {
    let c = process.files.cred();
    Credentials { pid: process.pid as i32, uid: c.uid, gid: c.gid }
}

fn install_socket(process: &Process, object: Arc<dyn FileObject>) -> Result<i32, u32> {
    let node = fs::vfs().anon_node(FileType::Socket, 0o777, &process.files.cred()).map_err(de)?;
    process.files.install(Arc::new(OpenFile::on_object(node, object, OpenFlags::RDWR)), false).map_err(de)
}

#[derive(Clone, Debug)]
enum DarwinAddr {
    Unspec,
    Unix(Vec<u8>),
    Inet(SocketAddrV4),
    Inet6(SocketAddrV6),
}

fn read_sockaddr(ptr: u64, len: u32) -> Result<DarwinAddr, u32> {
    let len = len as usize;
    if ptr == 0 || !(2..=256).contains(&len) {
        return Err(errno::EINVAL);
    }
    let mut buf = vec![0u8; len];
    user::copy_from_user(&mut buf, ptr).map_err(|_| errno::EFAULT)?;
    let family = buf[1];
    match family {
        AF_UNSPEC => Ok(DarwinAddr::Unspec),
        AF_UNIX => {
            let path = &buf[2..];
            let end = path.iter().position(|&b| b == 0).unwrap_or(path.len());
            Ok(DarwinAddr::Unix(path[..end].to_vec()))
        }
        AF_INET => {
            if len < 16 {
                return Err(errno::EINVAL);
            }
            let port = u16::from_be_bytes([buf[2], buf[3]]);
            let ip = Ipv4Addr::new(buf[4], buf[5], buf[6], buf[7]);
            Ok(DarwinAddr::Inet(SocketAddrV4::new(ip, port)))
        }
        AF_INET6 => {
            if len < 28 {
                return Err(errno::EINVAL);
            }
            let port = u16::from_be_bytes([buf[2], buf[3]]);
            let flowinfo = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&buf[8..24]);
            let scope_id = u32::from_ne_bytes([buf[24], buf[25], buf[26], buf[27]]);
            Ok(DarwinAddr::Inet6(SocketAddrV6::new(Ipv6Addr::from(octets), port, flowinfo, scope_id)))
        }
        _ => Err(errno::from_linux(97)), // EAFNOSUPPORT
    }
}

fn encode_sockaddr(addr: &DarwinAddr) -> Vec<u8> {
    match addr {
        DarwinAddr::Unspec => vec![2, AF_UNSPEC],
        DarwinAddr::Unix(path) => {
            if path.is_empty() {
                return vec![2, AF_UNIX];
            }
            let n = path.len().min(103);
            let total = 2 + n + 1;
            let mut out = vec![0u8; total];
            out[0] = total as u8;
            out[1] = AF_UNIX;
            out[2..2 + n].copy_from_slice(&path[..n]);
            out
        }
        DarwinAddr::Inet(v4) => {
            let mut out = [0u8; 16];
            out[0] = 16;
            out[1] = AF_INET;
            out[2..4].copy_from_slice(&v4.port().to_be_bytes());
            out[4..8].copy_from_slice(&v4.ip().octets());
            out.to_vec()
        }
        DarwinAddr::Inet6(v6) => {
            let mut out = [0u8; 28];
            out[0] = 28;
            out[1] = AF_INET6;
            out[2..4].copy_from_slice(&v6.port().to_be_bytes());
            out[4..8].copy_from_slice(&v6.flowinfo().to_be_bytes());
            out[8..24].copy_from_slice(&v6.ip().octets());
            out[24..28].copy_from_slice(&v6.scope_id().to_ne_bytes());
            out.to_vec()
        }
    }
}

fn write_sockaddr_out(addr_ptr: u64, len_ptr: u64, addr: &DarwinAddr) -> Result<(), u32> {
    if addr_ptr == 0 || len_ptr == 0 {
        return Ok(());
    }
    let mut len_buf = [0u8; 4];
    user::copy_from_user(&mut len_buf, len_ptr).map_err(|_| errno::EFAULT)?;
    let cap = u32::from_le_bytes(len_buf) as usize;
    let bytes = encode_sockaddr(addr);
    let copy = cap.min(bytes.len());
    if copy > 0 {
        user::copy_to_user(addr_ptr, &bytes[..copy]).map_err(|_| errno::EFAULT)?;
    }
    user::copy_to_user(len_ptr, &(bytes.len() as u32).to_le_bytes()).map_err(|_| errno::EFAULT)?;
    Ok(())
}

fn unix_addr_to_darwin(a: Address) -> DarwinAddr {
    match a {
        Address::Unnamed => DarwinAddr::Unix(Vec::new()),
        Address::Path(p) | Address::Abstract(p) => DarwinAddr::Unix(p),
    }
}

fn inet_addr_to_darwin(a: SocketAddr) -> DarwinAddr {
    match a {
        SocketAddr::V4(v4) => DarwinAddr::Inet(v4),
        SocketAddr::V6(v6) => DarwinAddr::Inet6(v6),
    }
}

fn to_inet(domain: Domain, a: &DarwinAddr) -> Result<SocketAddr, u32> {
    match (domain, a) {
        (Domain::Inet, DarwinAddr::Inet(v4)) => Ok(SocketAddr::V4(*v4)),
        (Domain::Inet6, DarwinAddr::Inet6(v6)) => Ok(SocketAddr::V6(*v6)),
        _ => Err(errno::from_linux(97)), // EAFNOSUPPORT
    }
}

fn unix_sock_type(ty: u32) -> Result<SocketType, u32> {
    match ty {
        SOCK_STREAM => Ok(SocketType::Stream),
        SOCK_DGRAM => Ok(SocketType::Datagram),
        SOCK_SEQPACKET => Ok(SocketType::SeqPacket),
        _ => Err(errno::from_linux(94)), // ESOCKTNOSUPPORT
    }
}

fn sys_socket(process: &Process, domain: i32, ty: u32, protocol: i32) -> Result<u64, u32> {
    let object: Arc<dyn FileObject> = match domain as u8 {
        AF_UNIX => {
            let ns = crate::linux::net::namespace();
            let sock = UnixSocket::new_in(ns, 0, unix_sock_type(ty)?, unix_creds(process));
            Arc::new(UnixFile::new(sock))
        }
        AF_INET | AF_INET6 => {
            let dom = if domain as u8 == AF_INET { Domain::Inet } else { Domain::Inet6 };
            let nty = match ty {
                SOCK_STREAM => NetType::Stream,
                SOCK_DGRAM => NetType::Datagram,
                SOCK_RAW => return Err(errno::EPERM),
                _ => return Err(errno::from_linux(94)),
            };
            let proto = match protocol {
                0 => {
                    if nty == NetType::Stream {
                        Protocol::Tcp
                    } else {
                        Protocol::Udp
                    }
                }
                IPPROTO_TCP => Protocol::Tcp,
                IPPROTO_UDP => Protocol::Udp,
                1 => Protocol::Icmp,
                _ => return Err(errno::from_linux(93)), // EPROTONOSUPPORT
            };
            InetSocket::new(dom, nty, proto).map_err(nerr)?
        }
        _ => return Err(errno::from_linux(97)), // EAFNOSUPPORT
    };
    let fd = install_socket(process, object)?;
    Ok(fd as u64)
}

fn sys_socketpair(process: &Process, domain: i32, ty: u32, _protocol: i32, sv_ptr: u64) -> Result<u64, u32> {
    if domain as u8 != AF_UNIX {
        return Err(errno::from_linux(95)); // EOPNOTSUPP
    }
    let ns = crate::linux::net::namespace();
    let (a, b) = UnixSocket::pair_in(ns, 0, unix_sock_type(ty)?, unix_creds(process));
    let fa = install_socket(process, Arc::new(UnixFile::new(a)))?;
    let fb = match install_socket(process, Arc::new(UnixFile::new(b))) {
        Ok(fd) => fd,
        Err(e) => {
            let _ = process.files.close(fa);
            return Err(e);
        }
    };
    let mut out = [0u8; 8];
    out[0..4].copy_from_slice(&fa.to_le_bytes());
    out[4..8].copy_from_slice(&fb.to_le_bytes());
    if user::copy_to_user(sv_ptr, &out).is_err() {
        let _ = process.files.close(fa);
        let _ = process.files.close(fb);
        return Err(errno::EFAULT);
    }
    Ok(0)
}

fn sys_bind(process: &Process, fd: i32, addr_ptr: u64, addr_len: u32) -> Result<u64, u32> {
    let addr = read_sockaddr(addr_ptr, addr_len)?;
    match sock_file(process, fd)?.1 {
        Sock::Unix(u) => {
            let sock = u.socket();
            match addr {
                DarwinAddr::Unix(p) if p.is_empty() => sock.autobind().map_err(de)?,
                DarwinAddr::Unix(p) => {
                    let files = &process.files;
                    sock.bind_path(fs::vfs(), &files.context(), &files.cred(), At::Cwd, &p).map_err(de)?;
                }
                _ => return Err(errno::EINVAL),
            }
        }
        Sock::Inet(s) => {
            let a = to_inet(s.domain, &addr)?;
            s.with(|st, h| st.bind(h, a)).map_err(nerr)?;
        }
    }
    Ok(0)
}

fn sys_listen(process: &Process, fd: i32, backlog: i32) -> Result<u64, u32> {
    let backlog = backlog.max(1) as usize;
    match sock_file(process, fd)?.1 {
        Sock::Unix(u) => u.socket().listen(backlog, unix_creds(process)).map_err(de)?,
        Sock::Inet(s) => {
            s.with(|st, h| st.listen(h, backlog)).map_err(nerr)?;
            s.update(|st| st.listening = true);
        }
    }
    Ok(0)
}

fn sys_accept(process: &Process, flags: &Arc<ThreadFlags>, fd: i32, addr_ptr: u64, len_ptr: u64) -> Result<u64, u32> {
    let (file, sock) = sock_file(process, fd)?;
    let nonblock = file.flags().contains(OpenFlags::NONBLOCK);
    let (new_fd, peer) = match sock {
        Sock::Unix(u) => {
            let s = Arc::clone(u.socket());
            let wait = timeout(nonblock, s.timeouts().0);
            let conn = wait_for(process, flags, s.wait_queue(), PollEvents::READABLE, wait, || s.accept())?;
            let peer = conn.peer_name().map(unix_addr_to_darwin).unwrap_or(DarwinAddr::Unix(Vec::new()));
            let new_fd = install_socket(process, Arc::new(UnixFile::new(conn)))?;
            (new_fd, peer)
        }
        Sock::Inet(s) => {
            if s.ty != NetType::Stream {
                return Err(errno::from_linux(95));
            }
            let wait = timeout(nonblock, s.state().rcv_timeout);
            let (h, peer) = wait_for(process, flags, s.queue(), PollEvents::READABLE, wait, || {
                s.with(|st, h| st.accept(h)).map_err(net_errno)
            })?;
            let conn = s.accepted(h);
            let new_fd = install_socket(process, conn)?;
            (new_fd, inet_addr_to_darwin(peer))
        }
    };
    if let Err(e) = write_sockaddr_out(addr_ptr, len_ptr, &peer) {
        let _ = process.files.close(new_fd);
        return Err(e);
    }
    Ok(new_fd as u64)
}

fn sys_connect(process: &Process, flags: &Arc<ThreadFlags>, fd: i32, addr_ptr: u64, addr_len: u32) -> Result<u64, u32> {
    let addr = read_sockaddr(addr_ptr, addr_len)?;
    let (file, sock) = sock_file(process, fd)?;
    let nonblock = file.flags().contains(OpenFlags::NONBLOCK);
    match sock {
        Sock::Unix(u) => {
            let s = Arc::clone(u.socket());
            if matches!(addr, DarwinAddr::Unspec) {
                s.disconnect().map_err(de)?;
                return Ok(0);
            }
            let DarwinAddr::Unix(p) = addr else {
                return Err(errno::EINVAL);
            };
            let ns = crate::linux::net::namespace();
            let files = &process.files;
            let target = ns.lookup_path(fs::vfs(), &files.context(), &files.cred(), At::Cwd, &p).map_err(de)?;
            let creds = unix_creds(process);
            let wait = timeout(nonblock, s.timeouts().1);
            wait_for(process, flags, s.wait_queue(), PollEvents::WRITABLE, wait, || s.connect(&target, creds))?;
        }
        Sock::Inet(s) => {
            if matches!(addr, DarwinAddr::Unspec) {
                s.with(|st, h| st.disconnect(h)).map_err(nerr)?;
                return Ok(0);
            }
            let to = to_inet(s.domain, &addr)?;
            let pending = s.state().connecting;
            match s.with(|st, h| st.connect(h, to)) {
                Ok(()) => return Ok(0),
                Err(poly_net::Errno::EINPROGRESS) => {}
                Err(poly_net::Errno::EALREADY) if pending && !nonblock => {}
                Err(poly_net::Errno::EISCONN) if pending => {
                    s.update(|st| st.connecting = false);
                    return Ok(0);
                }
                Err(e) => return Err(nerr(e)),
            }
            if nonblock {
                return Err(errno::from_linux(115)); // EINPROGRESS (Darwin 36)
            }
            let wait = timeout(false, s.state().snd_timeout);
            let done = poly_net::Readiness::WRITABLE | poly_net::Readiness::ERROR | poly_net::Readiness::HANGUP;
            let r = wait_for(process, flags, s.queue(), PollEvents::WRITABLE, wait, || {
                let ready = s.with(|st, h| st.readiness(h)).map_err(net_errno)?;
                if ready.0 & done.0 == 0 {
                    return Err(poly_vfs::Errno::EAGAIN);
                }
                if let Some(e) = s.with(|st, h| st.take_error(h)).map_err(net_errno)? {
                    return Err(net_errno(e));
                }
                match s.with(|st, h| st.tcp_state(h)).map_err(net_errno)? {
                    poly_net::TcpState::Established | poly_net::TcpState::CloseWait => Ok(()),
                    _ => Err(poly_vfs::Errno::ECONNREFUSED),
                }
            });
            match r {
                Ok(()) => s.update(|st| st.connecting = false),
                Err(e) => {
                    s.update(|st| st.connecting = e == errno::EINTR || e == errno::EAGAIN);
                    return Err(if e == errno::EAGAIN { errno::from_linux(115) } else { e });
                }
            }
        }
    }
    Ok(0)
}

fn sys_sockname(process: &Process, fd: i32, addr_ptr: u64, len_ptr: u64, peer: bool) -> Result<u64, u32> {
    let addr = match sock_file(process, fd)?.1 {
        Sock::Unix(u) => {
            let s = u.socket();
            if peer { unix_addr_to_darwin(s.peer_name().map_err(de)?) } else { unix_addr_to_darwin(s.local_name()) }
        }
        Sock::Inet(s) => {
            let a = if peer { s.with(|st, h| st.peer_addr(h)) } else { s.with(|st, h| st.local_addr(h)) };
            inet_addr_to_darwin(a.map_err(nerr)?)
        }
    };
    write_sockaddr_out(addr_ptr, len_ptr, &addr)?;
    Ok(0)
}

fn do_send(
    process: &Process,
    flags: &Arc<ThreadFlags>,
    fd: i32,
    data: &[u8],
    msg_flags: i32,
    to: Option<DarwinAddr>,
    right_fds: &[i32],
) -> Result<usize, u32> {
    let (file, sock) = sock_file(process, fd)?;
    let nonblock = file.flags().contains(OpenFlags::NONBLOCK) || (msg_flags & MSG_DONTWAIT != 0);
    match sock {
        Sock::Unix(u) => {
            let s = Arc::clone(u.socket());
            let target = match to {
                None => None,
                Some(_) if s.kind() != SocketType::Datagram => {
                    return Err(if s.is_connected() {
                        errno::from_linux(106) // EISCONN
                    } else {
                        errno::from_linux(95) // EOPNOTSUPP
                    });
                }
                Some(DarwinAddr::Unix(p)) => {
                    let ns = crate::linux::net::namespace();
                    let files = &process.files;
                    Some(ns.lookup_path(fs::vfs(), &files.context(), &files.cred(), At::Cwd, &p).map_err(de)?)
                }
                Some(_) => return Err(errno::EINVAL),
            };
            let mut rights = Vec::with_capacity(right_fds.len());
            for &rfd in right_fds {
                rights.push(process.files.file(rfd).map_err(de)?);
            }
            let creds = unix_creds(process);
            let wait = timeout(nonblock, s.timeouts().1);
            let mut anc = Some(Ancillary { rights, creds: None });
            let stream = s.kind() == SocketType::Stream;
            let mut done = 0usize;
            loop {
                let r = wait_for(process, flags, s.wait_queue(), PollEvents::WRITABLE, wait, || {
                    let a = anc.take().unwrap_or_default();
                    let held = Ancillary { rights: a.rights.clone(), creds: a.creds };
                    let res = s.send(&data[done..], target.as_ref(), held, creds);
                    if res.is_err() {
                        anc = Some(a);
                    }
                    res
                });
                match r {
                    Ok(n) => {
                        done += n;
                        if !stream || done >= data.len() || wait == Timeout::Now || n == 0 {
                            return Ok(done);
                        }
                    }
                    Err(_) if done > 0 => return Ok(done),
                    Err(e) => return Err(e),
                }
            }
        }
        Sock::Inet(s) => {
            let dest = match to {
                None => None,
                Some(_) if s.ty == NetType::Stream => None,
                Some(a) => Some(to_inet(s.domain, &a)?),
            };
            let wait = timeout(nonblock, s.state().snd_timeout);
            let queue = Arc::clone(s.queue());
            if s.ty != NetType::Stream {
                return wait_for(process, flags, &queue, PollEvents::WRITABLE, wait, || s.send(data, dest));
            }
            let mut done = 0usize;
            loop {
                match wait_for(process, flags, &queue, PollEvents::WRITABLE, wait, || s.send(&data[done..], None)) {
                    Ok(n) => {
                        done += n;
                        if done >= data.len() || wait == Timeout::Now || n == 0 {
                            return Ok(done);
                        }
                    }
                    Err(_) if done > 0 => return Ok(done),
                    Err(e) => return Err(e),
                }
            }
        }
    }
}

struct RecvOut {
    len: usize,
    from: Option<DarwinAddr>,
    rights: Vec<i32>,
    rights_truncated: bool,
}

fn do_recv(
    process: &Process,
    flags: &Arc<ThreadFlags>,
    fd: i32,
    buf: &mut [u8],
    msg_flags: i32,
    max_rights: usize,
) -> Result<RecvOut, u32> {
    let (file, sock) = sock_file(process, fd)?;
    let nonblock = file.flags().contains(OpenFlags::NONBLOCK) || (msg_flags & MSG_DONTWAIT != 0);
    let peek = msg_flags & MSG_PEEK != 0;
    let waitall = msg_flags & MSG_WAITALL != 0;
    match sock {
        Sock::Unix(u) => {
            let s = Arc::clone(u.socket());
            let wait = timeout(nonblock, s.timeouts().0);
            let got = wait_for(process, flags, s.wait_queue(), PollEvents::READABLE, wait, || s.recv(buf, peek))?;
            let stream = s.kind() == SocketType::Stream;
            let mut len = got.len;
            let no_rights = got.rights.is_empty();
            let mut rights = Vec::new();
            let mut truncated = got.rights.len() > max_rights;
            for f in got.rights.into_iter().take(max_rights) {
                match process.files.install(f, false) {
                    Ok(rfd) => rights.push(rfd),
                    Err(_) => truncated = true,
                }
            }
            if stream && waitall && !peek && no_rights && wait != Timeout::Now {
                while len < buf.len() && got.len > 0 {
                    match wait_for(process, flags, s.wait_queue(), PollEvents::READABLE, wait, || {
                        s.recv(&mut buf[len..], false)
                    }) {
                        Ok(r) if r.len > 0 => {
                            len += r.len;
                            if !r.rights.is_empty() {
                                break;
                            }
                        }
                        _ => break,
                    }
                }
            }
            Ok(RecvOut {
                len,
                from: (!stream).then(|| unix_addr_to_darwin(got.from)),
                rights,
                rights_truncated: truncated,
            })
        }
        Sock::Inet(s) => {
            let wait = timeout(nonblock, s.state().rcv_timeout);
            let queue = Arc::clone(s.queue());
            let stream = s.ty == NetType::Stream;
            let first = wait_for(process, flags, &queue, PollEvents::READABLE, wait, || s.recv(buf, peek))?;
            let mut len = first.len;
            if stream && waitall && !peek && wait != Timeout::Now {
                while len < buf.len() && first.len > 0 {
                    match wait_for(process, flags, &queue, PollEvents::READABLE, wait, || {
                        s.recv(&mut buf[len..], false)
                    }) {
                        Ok(r) if r.len > 0 => len += r.len,
                        _ => break,
                    }
                }
            }
            Ok(RecvOut {
                len,
                from: (!stream).then(|| inet_addr_to_darwin(first.from)),
                rights: Vec::new(),
                rights_truncated: false,
            })
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn sys_sendto(
    process: &Process,
    flags: &Arc<ThreadFlags>,
    fd: i32,
    buf_ptr: u64,
    len: usize,
    msg_flags: i32,
    to_ptr: u64,
    to_len: u32,
) -> Result<u64, u32> {
    let to = if to_ptr != 0 && to_len > 0 { Some(read_sockaddr(to_ptr, to_len)?) } else { None };
    let mut data = vec![0u8; len.min(4 * 1024 * 1024)];
    if !data.is_empty() {
        user::copy_from_user(&mut data, buf_ptr).map_err(|_| errno::EFAULT)?;
    }
    let n = do_send(process, flags, fd, &data, msg_flags, to, &[])?;
    Ok(n as u64)
}

#[allow(clippy::too_many_arguments)]
fn sys_recvfrom(
    process: &Process,
    flags: &Arc<ThreadFlags>,
    fd: i32,
    buf_ptr: u64,
    len: usize,
    msg_flags: i32,
    from_ptr: u64,
    from_len_ptr: u64,
) -> Result<u64, u32> {
    let mut data = vec![0u8; len.min(4 * 1024 * 1024)];
    let out = do_recv(process, flags, fd, &mut data, msg_flags, 0)?;
    if out.len > 0 {
        user::copy_to_user(buf_ptr, &data[..out.len]).map_err(|_| errno::EFAULT)?;
    }
    if let Some(addr) = &out.from {
        write_sockaddr_out(from_ptr, from_len_ptr, addr)?;
    }
    Ok(out.len as u64)
}

fn cmsg_align(n: usize) -> usize {
    (n + 3) & !3
}

fn sys_sendmsg(process: &Process, flags: &Arc<ThreadFlags>, fd: i32, msg_ptr: u64, msg_flags: i32) -> Result<u64, u32> {
    let mut hdr = [0u8; 48];
    user::copy_from_user(&mut hdr, msg_ptr).map_err(|_| errno::EFAULT)?;
    let msg_name = u64::from_le_bytes(hdr[0..8].try_into().unwrap());
    let msg_namelen = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
    let msg_iov = u64::from_le_bytes(hdr[16..24].try_into().unwrap());
    let msg_iovlen = i32::from_le_bytes(hdr[24..28].try_into().unwrap());
    let msg_control = u64::from_le_bytes(hdr[32..40].try_into().unwrap());
    let msg_controllen = u32::from_le_bytes(hdr[40..44].try_into().unwrap()) as usize;

    if !(0..=1024).contains(&msg_iovlen) {
        return Err(errno::EINVAL);
    }
    let to = if msg_name != 0 && msg_namelen > 0 { Some(read_sockaddr(msg_name, msg_namelen)?) } else { None };
    let mut data = Vec::new();
    for i in 0..(msg_iovlen as usize) {
        let mut iov = [0u8; 16];
        user::copy_from_user(&mut iov, msg_iov + (i * 16) as u64).map_err(|_| errno::EFAULT)?;
        let base = u64::from_le_bytes(iov[0..8].try_into().unwrap());
        let ilen = u64::from_le_bytes(iov[8..16].try_into().unwrap()) as usize;
        if ilen > 0 {
            let start = data.len();
            data.resize(start + ilen, 0);
            user::copy_from_user(&mut data[start..], base).map_err(|_| errno::EFAULT)?;
        }
    }
    let mut right_fds = Vec::new();
    if msg_control != 0 && msg_controllen >= 12 {
        let mut cbuf = vec![0u8; msg_controllen.min(65536)];
        user::copy_from_user(&mut cbuf, msg_control).map_err(|_| errno::EFAULT)?;
        let mut off = 0usize;
        while off + 12 <= cbuf.len() {
            let clen = u32::from_le_bytes(cbuf[off..off + 4].try_into().unwrap()) as usize;
            let clevel = i32::from_le_bytes(cbuf[off + 4..off + 8].try_into().unwrap());
            let ctype = i32::from_le_bytes(cbuf[off + 8..off + 12].try_into().unwrap());
            if clen < 12 || off + clen > cbuf.len() {
                break;
            }
            if clevel == SOL_SOCKET && ctype == SCM_RIGHTS {
                let mut p = off + 12;
                while p + 4 <= off + clen {
                    right_fds.push(i32::from_le_bytes(cbuf[p..p + 4].try_into().unwrap()));
                    p += 4;
                }
            }
            let step = cmsg_align(clen);
            if step == 0 {
                break;
            }
            off += step;
        }
    }
    let n = do_send(process, flags, fd, &data, msg_flags, to, &right_fds)?;
    Ok(n as u64)
}

fn sys_recvmsg(process: &Process, flags: &Arc<ThreadFlags>, fd: i32, msg_ptr: u64, msg_flags: i32) -> Result<u64, u32> {
    let mut hdr = [0u8; 48];
    user::copy_from_user(&mut hdr, msg_ptr).map_err(|_| errno::EFAULT)?;
    let msg_name = u64::from_le_bytes(hdr[0..8].try_into().unwrap());
    let msg_namelen = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
    let msg_iov = u64::from_le_bytes(hdr[16..24].try_into().unwrap());
    let msg_iovlen = i32::from_le_bytes(hdr[24..28].try_into().unwrap());
    let msg_control = u64::from_le_bytes(hdr[32..40].try_into().unwrap());
    let msg_controllen = u32::from_le_bytes(hdr[40..44].try_into().unwrap()) as usize;

    if !(0..=1024).contains(&msg_iovlen) {
        return Err(errno::EINVAL);
    }
    let mut iovs = Vec::with_capacity(msg_iovlen as usize);
    let mut total_cap = 0usize;
    for i in 0..(msg_iovlen as usize) {
        let mut iov = [0u8; 16];
        user::copy_from_user(&mut iov, msg_iov + (i * 16) as u64).map_err(|_| errno::EFAULT)?;
        let base = u64::from_le_bytes(iov[0..8].try_into().unwrap());
        let ilen = u64::from_le_bytes(iov[8..16].try_into().unwrap()) as usize;
        iovs.push((base, ilen));
        total_cap = total_cap.saturating_add(ilen);
    }
    let max_rights = if msg_control != 0 && msg_controllen >= 16 { (msg_controllen - 12) / 4 } else { 0 };
    let mut data = vec![0u8; total_cap.min(4 * 1024 * 1024)];
    let out = do_recv(process, flags, fd, &mut data, msg_flags, max_rights)?;

    let mut pos = 0usize;
    for (base, ilen) in iovs {
        if pos >= out.len {
            break;
        }
        let chunk = ilen.min(out.len - pos);
        if chunk > 0 {
            user::copy_to_user(base, &data[pos..pos + chunk]).map_err(|_| errno::EFAULT)?;
            pos += chunk;
        }
    }
    let mut out_namelen = 0u32;
    if msg_name != 0
        && msg_namelen > 0
        && let Some(addr) = &out.from
    {
        let bytes = encode_sockaddr(addr);
        let copy = (msg_namelen as usize).min(bytes.len());
        if copy > 0 {
            user::copy_to_user(msg_name, &bytes[..copy]).map_err(|_| errno::EFAULT)?;
        }
        out_namelen = bytes.len() as u32;
    }
    let mut out_controllen = 0u32;
    let mut out_flags = 0i32;
    if out.rights_truncated {
        out_flags |= MSG_CTRUNC;
    }
    if msg_control != 0 && !out.rights.is_empty() {
        let clen = 12 + out.rights.len() * 4;
        if clen <= msg_controllen {
            let mut cbuf = vec![0u8; cmsg_align(clen).min(msg_controllen)];
            cbuf[0..4].copy_from_slice(&(clen as u32).to_le_bytes());
            cbuf[4..8].copy_from_slice(&SOL_SOCKET.to_le_bytes());
            cbuf[8..12].copy_from_slice(&SCM_RIGHTS.to_le_bytes());
            for (i, &rfd) in out.rights.iter().enumerate() {
                cbuf[12 + i * 4..16 + i * 4].copy_from_slice(&rfd.to_le_bytes());
            }
            user::copy_to_user(msg_control, &cbuf).map_err(|_| errno::EFAULT)?;
            out_controllen = cbuf.len() as u32;
        } else {
            out_flags |= MSG_CTRUNC;
        }
    }
    // Update msg_namelen, msg_controllen, msg_flags in user msghdr.
    if msg_name != 0 {
        user::copy_to_user(msg_ptr + 8, &out_namelen.to_le_bytes()).map_err(|_| errno::EFAULT)?;
    }
    user::copy_to_user(msg_ptr + 40, &out_controllen.to_le_bytes()).map_err(|_| errno::EFAULT)?;
    user::copy_to_user(msg_ptr + 44, &out_flags.to_le_bytes()).map_err(|_| errno::EFAULT)?;
    Ok(out.len as u64)
}

fn sys_shutdown(process: &Process, fd: i32, how: i32) -> Result<u64, u32> {
    match sock_file(process, fd)?.1 {
        Sock::Unix(u) => {
            let h = match how {
                0 => UnixShutdown::Read,
                1 => UnixShutdown::Write,
                2 => UnixShutdown::Both,
                _ => return Err(errno::EINVAL),
            };
            u.socket().shutdown(h).map_err(de)?;
        }
        Sock::Inet(s) => {
            let h = match how {
                0 => NetShutdown::Read,
                1 => NetShutdown::Write,
                2 => NetShutdown::Both,
                _ => return Err(errno::EINVAL),
            };
            s.with_wake(|st, handle| st.shutdown(handle, h)).map_err(nerr)?;
        }
    }
    Ok(0)
}

fn read_opt_i32(ptr: u64, len: u32) -> Result<i32, u32> {
    if len < 4 {
        return Err(errno::EINVAL);
    }
    let mut b = [0u8; 4];
    user::copy_from_user(&mut b, ptr).map_err(|_| errno::EFAULT)?;
    Ok(i32::from_le_bytes(b))
}

fn read_opt_timeval_ns(ptr: u64, len: u32) -> Result<u64, u32> {
    if len < 16 {
        return Err(errno::EINVAL);
    }
    let mut b = [0u8; 16];
    user::copy_from_user(&mut b, ptr).map_err(|_| errno::EFAULT)?;
    let sec = i64::from_le_bytes(b[0..8].try_into().unwrap());
    let usec = i32::from_le_bytes(b[8..12].try_into().unwrap());
    if sec < 0 || usec < 0 {
        return Err(errno::EINVAL);
    }
    Ok((sec as u64).saturating_mul(1_000_000_000).saturating_add((usec as u64).saturating_mul(1_000)))
}

fn sys_setsockopt(process: &Process, fd: i32, level: i32, optname: i32, optval: u64, optlen: u32) -> Result<u64, u32> {
    let (_, sock) = sock_file(process, fd)?;
    match (level, optname) {
        (SOL_SOCKET, SO_NOSIGPIPE) => Ok(0),
        (SOL_SOCKET, SO_REUSEADDR) => {
            let v = read_opt_i32(optval, optlen)? != 0;
            match sock {
                Sock::Unix(u) => u.socket().with_options(|o| o.reuse_addr = v),
                Sock::Inet(s) => s.with(|st, h| st.set_reuse_addr(h, v)).map_err(nerr)?,
            }
            Ok(0)
        }
        (SOL_SOCKET, SO_REUSEPORT) => {
            let v = read_opt_i32(optval, optlen)? != 0;
            match sock {
                Sock::Unix(u) => u.socket().with_options(|o| o.reuse_port = v),
                Sock::Inet(s) => {
                    s.with(|st, h| st.set_reuse_port(h, v)).map_err(nerr)?;
                    s.update(|st| st.options.reuse_port = v);
                }
            }
            Ok(0)
        }
        (SOL_SOCKET, SO_KEEPALIVE) => {
            let v = read_opt_i32(optval, optlen)? != 0;
            match sock {
                Sock::Unix(u) => u.socket().with_options(|o| o.keepalive = v),
                Sock::Inet(s) => {
                    if s.protocol == Protocol::Tcp {
                        let _ = s.with(|st, h| st.set_keepalive(h, v));
                    }
                    s.update(|st| st.options.keepalive = v);
                }
            }
            Ok(0)
        }
        (SOL_SOCKET, SO_BROADCAST) => {
            let v = read_opt_i32(optval, optlen)? != 0;
            match sock {
                Sock::Unix(u) => u.socket().with_options(|o| o.broadcast = v),
                Sock::Inet(s) => s.with(|st, h| st.set_broadcast(h, v)).map_err(nerr)?,
            }
            Ok(0)
        }
        (SOL_SOCKET, SO_SNDBUF) => {
            let v = read_opt_i32(optval, optlen)?.max(1024) as usize;
            match sock {
                Sock::Unix(u) => u.socket().set_buffers(Some(v), None),
                Sock::Inet(s) => {
                    let _ = s.with(|st, h| st.set_buffer_sizes(h, Some(v), None));
                    s.update(|st| st.sndbuf = Some(v));
                }
            }
            Ok(0)
        }
        (SOL_SOCKET, SO_RCVBUF) => {
            let v = read_opt_i32(optval, optlen)?.max(1024) as usize;
            match sock {
                Sock::Unix(u) => u.socket().set_buffers(None, Some(v)),
                Sock::Inet(s) => {
                    let _ = s.with(|st, h| st.set_buffer_sizes(h, None, Some(v)));
                    s.update(|st| st.rcvbuf = Some(v));
                }
            }
            Ok(0)
        }
        (SOL_SOCKET, SO_RCVTIMEO) => {
            let ns = read_opt_timeval_ns(optval, optlen)?;
            match sock {
                Sock::Unix(u) => u.socket().set_timeouts(Some(ns), None),
                Sock::Inet(s) => s.update(|st| st.rcv_timeout = ns),
            }
            Ok(0)
        }
        (SOL_SOCKET, SO_SNDTIMEO) => {
            let ns = read_opt_timeval_ns(optval, optlen)?;
            match sock {
                Sock::Unix(u) => u.socket().set_timeouts(None, Some(ns)),
                Sock::Inet(s) => s.update(|st| st.snd_timeout = ns),
            }
            Ok(0)
        }
        (IPPROTO_TCP, TCP_NODELAY) => {
            let v = read_opt_i32(optval, optlen)? != 0;
            if let Sock::Inet(s) = sock
                && s.protocol == Protocol::Tcp
            {
                s.with(|st, h| st.set_nodelay(h, v)).map_err(nerr)?;
            }
            Ok(0)
        }
        (IPPROTO_IPV6, IPV6_V6ONLY) => {
            let v = read_opt_i32(optval, optlen)? != 0;
            if let Sock::Inet(s) = sock {
                s.update(|st| st.v6only = v);
            }
            Ok(0)
        }
        _ => Ok(0),
    }
}

fn write_opt_bytes(val_ptr: u64, len_ptr: u64, bytes: &[u8]) -> Result<(), u32> {
    let mut len_buf = [0u8; 4];
    user::copy_from_user(&mut len_buf, len_ptr).map_err(|_| errno::EFAULT)?;
    let cap = u32::from_le_bytes(len_buf) as usize;
    let copy = cap.min(bytes.len());
    if copy > 0 {
        user::copy_to_user(val_ptr, &bytes[..copy]).map_err(|_| errno::EFAULT)?;
    }
    user::copy_to_user(len_ptr, &(copy as u32).to_le_bytes()).map_err(|_| errno::EFAULT)?;
    Ok(())
}

fn sys_getsockopt(
    process: &Process,
    fd: i32,
    level: i32,
    optname: i32,
    optval: u64,
    optlen_ptr: u64,
) -> Result<u64, u32> {
    let (_, sock) = sock_file(process, fd)?;
    let val: i32 = match (level, optname) {
        (SOL_SOCKET, SO_ERROR) => match &sock {
            Sock::Unix(u) => u.socket().take_error().map_or(0, |e| de(e) as i32),
            Sock::Inet(s) => s.with(|x, h| x.take_error(h)).map_err(nerr)?.map_or(0, |e| nerr(e) as i32),
        },
        (SOL_SOCKET, SO_TYPE) => match &sock {
            Sock::Unix(u) => match u.socket().kind() {
                SocketType::Stream => SOCK_STREAM as i32,
                SocketType::Datagram => SOCK_DGRAM as i32,
                SocketType::SeqPacket => SOCK_SEQPACKET as i32,
            },
            Sock::Inet(s) => match s.ty {
                NetType::Stream => SOCK_STREAM as i32,
                NetType::Datagram => SOCK_DGRAM as i32,
            },
        },
        (SOL_SOCKET, SO_ACCEPTCONN) => match &sock {
            Sock::Unix(u) => i32::from(u.socket().is_listening()),
            Sock::Inet(s) => i32::from(s.state().listening),
        },
        (SOL_SOCKET, SO_SNDBUF) => match &sock {
            Sock::Unix(u) => u.socket().buffers().0 as i32,
            Sock::Inet(s) => {
                let (snd, _) = s.with(|x, h| x.buffer_sizes(h)).map_err(nerr)?;
                s.state().sndbuf.unwrap_or(snd).min(i32::MAX as usize) as i32
            }
        },
        (SOL_SOCKET, SO_RCVBUF) => match &sock {
            Sock::Unix(u) => u.socket().buffers().1 as i32,
            Sock::Inet(s) => {
                let (_, rcv) = s.with(|x, h| x.buffer_sizes(h)).map_err(nerr)?;
                s.state().rcvbuf.unwrap_or(rcv).min(i32::MAX as usize) as i32
            }
        },
        (SOL_SOCKET, SO_REUSEADDR) => match &sock {
            Sock::Unix(u) => i32::from(u.socket().with_options(|o| o.reuse_addr)),
            Sock::Inet(s) => i32::from(s.with(|x, h| x.flags(h)).map_err(nerr)?.reuse_addr),
        },
        (SOL_SOCKET, SO_REUSEPORT) => match &sock {
            Sock::Unix(u) => i32::from(u.socket().with_options(|o| o.reuse_port)),
            Sock::Inet(s) => i32::from(s.state().options.reuse_port),
        },
        (SOL_SOCKET, SO_KEEPALIVE) => match &sock {
            Sock::Unix(u) => i32::from(u.socket().with_options(|o| o.keepalive)),
            Sock::Inet(s) => i32::from(s.state().options.keepalive),
        },
        (SOL_SOCKET, SO_BROADCAST) => match &sock {
            Sock::Unix(u) => i32::from(u.socket().with_options(|o| o.broadcast)),
            Sock::Inet(s) => i32::from(s.with(|x, h| x.flags(h)).map_err(nerr)?.broadcast),
        },
        (SOL_SOCKET, SO_OOBINLINE) => match &sock {
            Sock::Unix(u) => i32::from(u.socket().with_options(|o| o.oob_inline)),
            Sock::Inet(s) => i32::from(s.state().options.oob_inline),
        },
        (SOL_SOCKET, SO_SNDLOWAT | SO_RCVLOWAT) => 1,
        (SOL_SOCKET, SO_NOSIGPIPE) => 1,
        (SOL_SOCKET, SO_LINGER) => {
            let b = [0u8; 8];
            write_opt_bytes(optval, optlen_ptr, &b)?;
            return Ok(0);
        }
        (SOL_SOCKET, SO_RCVTIMEO | SO_SNDTIMEO) => {
            let ns = match &sock {
                Sock::Unix(u) => {
                    if optname == SO_RCVTIMEO {
                        u.socket().timeouts().0
                    } else {
                        u.socket().timeouts().1
                    }
                }
                Sock::Inet(s) => {
                    let st = s.state();
                    if optname == SO_RCVTIMEO { st.rcv_timeout } else { st.snd_timeout }
                }
            };
            let mut b = [0u8; 16];
            b[0..8].copy_from_slice(&((ns / 1_000_000_000) as i64).to_le_bytes());
            b[8..12].copy_from_slice(&(((ns % 1_000_000_000) / 1_000) as i32).to_le_bytes());
            write_opt_bytes(optval, optlen_ptr, &b)?;
            return Ok(0);
        }
        (IPPROTO_TCP, TCP_NODELAY) => match &sock {
            Sock::Inet(s) if s.protocol == Protocol::Tcp => i32::from(s.with(|x, h| x.flags(h)).map_err(nerr)?.nodelay),
            _ => 0,
        },
        (IPPROTO_TCP, TCP_MAXSEG) => 1460,
        (IPPROTO_IPV6, IPV6_V6ONLY) => match &sock {
            Sock::Inet(s) => i32::from(s.state().v6only),
            _ => 0,
        },
        _ => 0,
    };
    write_opt_bytes(optval, optlen_ptr, &val.to_le_bytes())?;
    Ok(0)
}

fn poll_events_want(ev: i16) -> PollEvents {
    let mut want = PollEvents::ERR | PollEvents::HUP;
    if ev & (POLLIN | POLLRDNORM | POLLPRI) != 0 {
        want = want | PollEvents::READABLE;
    }
    if ev & (POLLOUT | POLLWRNORM) != 0 {
        want = want | PollEvents::WRITABLE;
    }
    want
}

fn poll_revents(ev: i16, pe: PollEvents) -> i16 {
    let mut rev = 0i16;
    if pe.intersects(PollEvents::READABLE) {
        if ev & POLLIN != 0 {
            rev |= POLLIN;
        }
        if ev & POLLRDNORM != 0 {
            rev |= POLLRDNORM;
        }
    }
    if pe.intersects(PollEvents::WRITABLE) && (ev & POLLOUT != 0) {
        rev |= POLLOUT;
    }
    if pe.intersects(PollEvents::ERR) {
        rev |= POLLERR;
    }
    if pe.intersects(PollEvents::HUP) {
        rev |= POLLHUP;
    }
    rev
}

fn sys_poll(
    process: &Process,
    flags: &Arc<ThreadFlags>,
    fds_ptr: u64,
    nfds: usize,
    timeout_ms: i32,
) -> Result<u64, u32> {
    if nfds > 4096 {
        return Err(errno::EINVAL);
    }
    let mut pfds = Vec::with_capacity(nfds);
    for i in 0..nfds {
        let mut raw = [0u8; 8];
        user::copy_from_user(&mut raw, fds_ptr + (i * 8) as u64).map_err(|_| errno::EFAULT)?;
        let fd = i32::from_le_bytes(raw[0..4].try_into().unwrap());
        let events = i16::from_le_bytes(raw[4..6].try_into().unwrap());
        pfds.push((fd, events, 0i16));
    }
    let deadline = if timeout_ms < 0 {
        None
    } else if timeout_ms == 0 {
        Some(0u64)
    } else {
        Some(time::now_ns().saturating_add((timeout_ms as u64).saturating_mul(1_000_000)))
    };

    loop {
        let mut ready = 0usize;
        let mut watch = Vec::new();
        for (fd, events, revents) in &mut pfds {
            *revents = 0;
            if *fd < 0 {
                continue;
            }
            match process.files.file(*fd) {
                Ok(file) => {
                    let pe = file.poll();
                    let r = poll_revents(*events, pe);
                    if r != 0 {
                        *revents = r;
                        ready += 1;
                    } else {
                        watch.push((file, poll_events_want(*events)));
                    }
                }
                Err(_) => {
                    *revents = POLLNVAL;
                    ready += 1;
                }
            }
        }
        if ready > 0 || deadline.is_some_and(|d| d == 0 || time::now_ns() >= d) {
            for (i, (_, _, rev)) in pfds.iter().enumerate() {
                user::copy_to_user(fds_ptr + (i * 8 + 6) as u64, &rev.to_le_bytes()).map_err(|_| errno::EFAULT)?;
            }
            return Ok(ready as u64);
        }
        let blocker = ThreadBlocker::new(process, Arc::clone(flags));
        let waker = poly_vfs::Blocker::waker(&blocker);
        let _regs: Vec<_> =
            watch.iter().filter_map(|(f, evs)| f.wait_queue().map(|q| q.register(*evs, Arc::clone(&waker)))).collect();
        match crate::process::park(process, flags, deadline) {
            crate::process::Unparked::Interrupted => return Err(errno::EINTR),
            crate::process::Unparked::Woken | crate::process::Unparked::TimedOut => {}
        }
    }
}

fn sys_select(
    process: &Process,
    flags: &Arc<ThreadFlags>,
    nfds: i32,
    read_ptr: u64,
    write_ptr: u64,
    exc_ptr: u64,
    tv_ptr: u64,
) -> Result<u64, u32> {
    if !(0..=1024).contains(&nfds) {
        return Err(errno::EINVAL);
    }
    let nfds = nfds as usize;
    let words = nfds.div_ceil(32);
    let read_set = |ptr: u64| -> Result<Vec<u32>, u32> {
        if ptr == 0 || words == 0 {
            return Ok(vec![0u32; words]);
        }
        let mut raw = vec![0u8; words * 4];
        user::copy_from_user(&mut raw, ptr).map_err(|_| errno::EFAULT)?;
        Ok(raw.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect())
    };
    let in_r = read_set(read_ptr)?;
    let in_w = read_set(write_ptr)?;
    let in_e = read_set(exc_ptr)?;
    let deadline = if tv_ptr != 0 {
        let ns = read_opt_timeval_ns(tv_ptr, 16)?;
        if ns == 0 { Some(0u64) } else { Some(time::now_ns().saturating_add(ns)) }
    } else {
        None
    };

    let bit = |s: &[u32], fd: usize| (s[fd / 32] & (1u32 << (fd % 32))) != 0;
    let set_bit = |s: &mut [u32], fd: usize| s[fd / 32] |= 1u32 << (fd % 32);

    loop {
        let mut out_r = vec![0u32; words];
        let mut out_w = vec![0u32; words];
        let mut out_e = vec![0u32; words];
        let mut ready = 0usize;
        let mut watch = Vec::new();
        for fd in 0..nfds {
            let want_r = bit(&in_r, fd);
            let want_w = bit(&in_w, fd);
            let want_e = bit(&in_e, fd);
            if !want_r && !want_w && !want_e {
                continue;
            }
            let file = process.files.file(fd as i32).map_err(de)?;
            let pe = file.poll();
            let mut hit = false;
            if want_r && pe.intersects(PollEvents::READABLE | PollEvents::HUP | PollEvents::ERR) {
                set_bit(&mut out_r, fd);
                ready += 1;
                hit = true;
            }
            if want_w && pe.intersects(PollEvents::WRITABLE | PollEvents::ERR) {
                set_bit(&mut out_w, fd);
                ready += 1;
                hit = true;
            }
            if want_e && pe.intersects(PollEvents::ERR) {
                set_bit(&mut out_e, fd);
                ready += 1;
                hit = true;
            }
            if !hit {
                let mut ev = PollEvents::ERR | PollEvents::HUP;
                if want_r {
                    ev = ev | PollEvents::READABLE;
                }
                if want_w {
                    ev = ev | PollEvents::WRITABLE;
                }
                watch.push((file, ev));
            }
        }
        if ready > 0 || deadline.is_some_and(|d| d == 0 || time::now_ns() >= d) {
            let write_set = |ptr: u64, s: &[u32]| -> Result<(), u32> {
                if ptr != 0 && !s.is_empty() {
                    let mut raw = Vec::with_capacity(s.len() * 4);
                    for &w in s {
                        raw.extend_from_slice(&w.to_le_bytes());
                    }
                    user::copy_to_user(ptr, &raw).map_err(|_| errno::EFAULT)?;
                }
                Ok(())
            };
            write_set(read_ptr, &out_r)?;
            write_set(write_ptr, &out_w)?;
            write_set(exc_ptr, &out_e)?;
            return Ok(ready as u64);
        }
        let blocker = ThreadBlocker::new(process, Arc::clone(flags));
        let waker = poly_vfs::Blocker::waker(&blocker);
        let _regs: Vec<_> =
            watch.iter().filter_map(|(f, evs)| f.wait_queue().map(|q| q.register(*evs, Arc::clone(&waker)))).collect();
        match crate::process::park(process, flags, deadline) {
            crate::process::Unparked::Interrupted => return Err(errno::EINTR),
            crate::process::Unparked::Woken | crate::process::Unparked::TimedOut => {}
        }
    }
}
