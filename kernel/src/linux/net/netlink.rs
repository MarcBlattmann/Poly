//! `AF_NETLINK` sockets (ADR 0048): [`NetlinkFile`] backs both
//! `NETLINK_ROUTE` and `NETLINK_KOBJECT_UEVENT` sockets.
//!
//! - `NETLINK_ROUTE` delegates request/reply handling to
//!   `poly_personality_linux::net::netlink`, giving it the devices of the
//!   socket's network namespace ([`interfaces_of`], [`set_link_up`]; ADR 0178).
//! - `NETLINK_KOBJECT_UEVENT` subscribes to the kernel-wide [`UEVENT_BUS`]
//!   (`poly_udev::UeventBus`), receiving kernel/sysfs synthetic uevents on
//!   multicast group 1 and `systemd-udevd` broadcasts on group 2, with
//!   `SO_PASSCRED` / `SCM_CREDENTIALS` and `SO_ATTACH_FILTER` cBPF support.

use super::{NO_CREDS, bool_opt, generic_get, generic_set};
use crate::net;
use crate::sync::SpinLock;
use alloc::collections::BTreeSet;
use alloc::sync::Arc;
use core::net::IpAddr;
use core::sync::atomic::{AtomicU32, Ordering};
use poly_net::NetDevice;
use poly_personality_linux::errno::Errno;
use poly_personality_linux::net::abi;
use poly_personality_linux::net::dev::LO_INDEX;
use poly_personality_linux::net::netlink::{IfAddr, Interfaces, Link, LinkEnv, LinkStats, NetlinkSocket};
use poly_personality_linux::net::{OptName, OptValue, SockAddr, SockOpt, SockType, Ucred};
use poly_personality_linux::ns::{self, NetNs};
use poly_udev::{BindError, SendError, SubId, UeventBus, UeventDevice};
use poly_unix::{DEFAULT_BUFFER, SocketOptions};
use poly_vfs::{FileObject, PollEvents, WaitQueue};

/// Port ids in use by `NETLINK_ROUTE` sockets.
static PORTS: SpinLock<BTreeSet<u32>> = SpinLock::new(BTreeSet::new());
/// The next port id handed out when a process's pid is taken.
static NEXT_PORT: AtomicU32 = AtomicU32::new(0xffff_f000);
/// Global broker for `NETLINK_KOBJECT_UEVENT` sockets and synthetic uevents.
static UEVENT_BUS: SpinLock<UeventBus> = SpinLock::new(UeventBus::new());

/// Interface index of `eth0` (the loopback device is 1 in every network
/// namespace).
pub const ETH_INDEX: u32 = 2;

/// Handle a write to a sysfs `/sys/.../uevent` file by broadcasting a
/// synthetic kernel uevent to all subscribed `NETLINK_KOBJECT_UEVENT` sockets.
pub fn trigger_uevent(dev: &UeventDevice, buf: &[u8]) -> poly_vfs::Result<usize> {
    let (written, wake) = {
        let mut bus = UEVENT_BUS.lock();
        bus.trigger(dev, buf).map_err(|_| poly_vfs::Errno::EINVAL)?
    };
    for q in wake {
        q.notify(PollEvents::READABLE);
    }
    Ok(written)
}

#[derive(Debug)]
struct Options {
    generic: SocketOptions,
    passcred: bool,
    rcv_timeout: u64,
    snd_timeout: u64,
    sndbuf: usize,
    rcvbuf: usize,
}

#[derive(Debug)]
enum Proto {
    Route(SpinLock<NetlinkSocket>),
    Uevent(SubId),
}

/// An `AF_NETLINK` socket (`NETLINK_ROUTE` or `NETLINK_KOBJECT_UEVENT`).
#[derive(Debug)]
pub struct NetlinkFile {
    ty: SockType,
    protocol: i32,
    owner: u32,
    /// The network namespace it was made in (`None`: the initial one).
    ns: Option<Arc<NetNs>>,
    proto: Proto,
    options: SpinLock<Options>,
    queue: Arc<WaitQueue>,
}

/// The initial network namespace's devices, as `NETLINK_ROUTE` reports
/// them: `lo` (the stack's internal loopback), `eth0` when there is a
/// network device.
pub fn interfaces() -> Interfaces {
    interfaces_of(&None)
}

/// The devices of network namespace `ns` (`None`: the initial one): its
/// `lo` as the namespace keeps it (`poly_personality_linux::net::dev`),
/// with the loopback counters of its stack, and in the initial namespace
/// `eth0` when there is a network device.
pub fn interfaces_of(ns: &Option<Arc<NetNs>>) -> Interfaces {
    let stack = super::existing_stack(ns);
    let looped = match (ns, &stack) {
        // A namespace nothing was sent in yet.
        (Some(_), None) => None,
        _ => net::with_interface_in(stack.as_deref(), |iface| iface.stack.stats()),
    };
    let lo_stats = looped.map_or_else(LinkStats::default, |s| LinkStats {
        rx_packets: s.loop_packets,
        tx_packets: s.loop_packets,
        rx_bytes: s.loop_bytes,
        tx_bytes: s.loop_bytes,
        ..LinkStats::default()
    });
    let mut ifs = ns::with_net_devices(ns, |d| d.interfaces(lo_stats));
    if ns.is_some() {
        return ifs;
    }
    let has_device = net::info().is_some_and(|i| i.bdf.is_some());
    let _ = net::with_interface(|iface| {
        let stats = iface.stack.stats();
        if has_device {
            ifs.links.push(Link {
                index: ETH_INDEX,
                name: net::NAME.as_bytes().to_vec(),
                loopback: false,
                mac: iface.dev.mac().0,
                mtu: iface.dev.mtu() as u32,
                up: true,
                carrier: iface.dev.link_up(),
                stats: LinkStats {
                    rx_packets: stats.rx_frames,
                    tx_packets: stats.tx_frames,
                    tx_dropped: stats.tx_dropped,
                    ..LinkStats::default()
                },
            });
            let cfg = iface.stack.config();
            if let Some(c) = cfg.ipv4 {
                ifs.addrs.push(IfAddr { index: ETH_INDEX, addr: IpAddr::V4(c.addr), prefix_len: c.prefix_len });
            }
            if let Some(ll) = iface.stack.ipv6_link_local() {
                ifs.addrs.push(IfAddr { index: ETH_INDEX, addr: IpAddr::V6(ll), prefix_len: 64 });
            }
            if let Some(g) = cfg.ipv6_global {
                ifs.addrs.push(IfAddr { index: ETH_INDEX, addr: IpAddr::V6(g.addr), prefix_len: g.prefix_len });
            }
            if let Some(gw) = cfg.gateway {
                ifs.gateways.push((IpAddr::V4(gw), ETH_INDEX));
            }
            if let Some(gw) = cfg.gateway6 {
                ifs.gateways.push((IpAddr::V6(gw), ETH_INDEX));
            }
        }
    });
    ifs
}

/// Bring link `index` of network namespace `ns` up or down. The loopback
/// device of any namespace: the namespace's devices record it and its
/// stack routes to 127.0.0.0/8 and ::1 or stops. `eth0` is always up and
/// cannot be taken down (`EOPNOTSUPP`). `ENODEV` for any other index.
pub fn set_link_up(ns: &Option<Arc<NetNs>>, index: u32, up: bool) -> Result<(), Errno> {
    match index {
        LO_INDEX => {
            ns::with_net_devices(ns, |d| d.set_lo_up(up));
            let stack = super::stack_of(ns);
            net::call_and_wake_in(stack.as_deref(), |s| s.set_loopback(up));
            Ok(())
        }
        ETH_INDEX if ns.is_none() && net::info().is_some_and(|i| i.bdf.is_some()) => {
            if up {
                Ok(())
            } else {
                Err(Errno::EOPNOTSUPP)
            }
        }
        _ => Err(Errno::ENODEV),
    }
}

/// What a socket's requests act on: the devices of its network namespace,
/// for a sender who may change them or not.
struct Env<'a> {
    ns: &'a Option<Arc<NetNs>>,
    admin: bool,
}

impl LinkEnv for Env<'_> {
    fn interfaces(&mut self) -> Interfaces {
        interfaces_of(self.ns)
    }

    fn admin(&self) -> bool {
        self.admin
    }

    fn set_up(&mut self, index: u32, up: bool) -> Result<(), Errno> {
        set_link_up(self.ns, index, up)
    }

    fn add_loopback_address(&mut self, index: u32) -> Result<(), Errno> {
        if index != LO_INDEX {
            return Err(Errno::EOPNOTSUPP);
        }
        ns::with_net_devices(self.ns, |d| d.add_lo_addr())
    }
}

impl NetlinkFile {
    /// A new socket of process `owner`, made in network namespace `ns`.
    pub fn new(ty: SockType, protocol: i32, owner: u32, ns: Option<Arc<NetNs>>) -> Arc<NetlinkFile> {
        let queue = Arc::new(WaitQueue::new());
        let proto = if protocol == abi::NETLINK_KOBJECT_UEVENT {
            Proto::Uevent(UEVENT_BUS.lock().register(Arc::clone(&queue)))
        } else {
            Proto::Route(SpinLock::new(NetlinkSocket::new()))
        };
        Arc::new(NetlinkFile {
            ty,
            protocol,
            owner,
            ns,
            proto,
            options: SpinLock::new(Options {
                generic: SocketOptions { rcv_lowat: 1, ..SocketOptions::default() },
                passcred: false,
                rcv_timeout: 0,
                snd_timeout: 0,
                sndbuf: DEFAULT_BUFFER,
                rcvbuf: DEFAULT_BUFFER,
            }),
            queue,
        })
    }

    pub fn queue(&self) -> &Arc<WaitQueue> {
        &self.queue
    }

    /// The network namespace it was made in.
    pub fn netns(&self) -> &Option<Arc<NetNs>> {
        &self.ns
    }

    /// `(SO_RCVTIMEO, SO_SNDTIMEO)` in nanoseconds; 0: none.
    pub fn timeouts(&self) -> (u64, u64) {
        let o = self.options.lock();
        (o.rcv_timeout, o.snd_timeout)
    }

    /// A port id for this socket: the owner's pid if free, else a fresh
    /// one. Called with the protocol state locked.
    fn autobind_route(&self, nl: &mut NetlinkSocket) {
        if nl.port != 0 {
            return;
        }
        let mut ports = PORTS.lock();
        let port = if ports.contains(&self.owner) || self.owner == 0 {
            loop {
                let p = NEXT_PORT.fetch_sub(1, Ordering::Relaxed);
                if p != 0 && !ports.contains(&p) {
                    break p;
                }
            }
        } else {
            self.owner
        };
        ports.insert(port);
        nl.port = port;
    }

    /// bind(2): `pid` 0 lets the kernel choose; a taken pid is
    /// `EADDRINUSE`, rebinding to another pid `EINVAL`.
    pub fn bind(&self, pid: u32, groups: u32) -> Result<(), Errno> {
        match &self.proto {
            Proto::Route(lock) => {
                let mut nl = lock.lock();
                if pid == 0 {
                    self.autobind_route(&mut nl);
                } else if nl.port != pid {
                    if nl.port != 0 {
                        return Err(Errno::EINVAL);
                    }
                    let mut ports = PORTS.lock();
                    if !ports.insert(pid) {
                        return Err(Errno::EADDRINUSE);
                    }
                    nl.port = pid;
                }
                nl.groups = groups;
                Ok(())
            }
            Proto::Uevent(id) => {
                UEVENT_BUS.lock().bind(*id, pid, groups, self.owner).map(|_| ()).map_err(|e| match e {
                    BindError::AddrInUse => Errno::EADDRINUSE,
                    BindError::Invalid => Errno::EINVAL,
                })
            }
        }
    }

    /// getsockname(2): the port id (0 until bound) and groups.
    pub fn local(&self) -> SockAddr {
        match &self.proto {
            Proto::Route(lock) => {
                let nl = lock.lock();
                SockAddr::Netlink { pid: nl.port, groups: nl.groups }
            }
            Proto::Uevent(id) => {
                let (pid, groups) = UEVENT_BUS.lock().local(*id);
                SockAddr::Netlink { pid, groups }
            }
        }
    }

    /// Send a datagram to `(dst_pid, dst_groups)`.
    pub fn send(
        &self,
        dst_pid: u32,
        dst_groups: u32,
        data: &[u8],
        creds: Ucred,
        privileged: bool,
    ) -> Result<(), Errno> {
        match &self.proto {
            Proto::Route(lock) => {
                if dst_pid != 0 {
                    return Err(Errno::ECONNREFUSED);
                }
                let port = {
                    let mut nl = lock.lock();
                    self.autobind_route(&mut nl);
                    nl.port
                };
                // Answered on a copy, with the socket unlocked: the devices sit
                // behind a sleeping mutex.
                let mut env = Env { ns: &self.ns, admin: super::net_admin(&self.ns) };
                let mut answering = NetlinkSocket::new();
                answering.port = port;
                answering.request(data, &mut env);
                lock.lock().take_replies(&mut answering);
                self.queue.notify(PollEvents::READABLE);
                Ok(())
            }
            Proto::Uevent(id) => {
                let ucred = poly_udev::Ucred { pid: creds.pid, uid: creds.uid, gid: creds.gid };
                let wake = {
                    let mut bus = UEVENT_BUS.lock();
                    bus.send_userspace(*id, self.owner, ucred, privileged, dst_pid, dst_groups, data).map_err(|e| {
                        match e {
                            SendError::Permission => Errno::EPERM,
                            SendError::ConnRefused => Errno::ECONNREFUSED,
                        }
                    })?
                };
                for q in wake {
                    q.notify(PollEvents::READABLE);
                }
                Ok(())
            }
        }
    }

    /// Receive one datagram: `(copied, full_len, from, optional_creds)`; `EAGAIN` when none.
    pub fn recv_packet(
        &self,
        buf: &mut [u8],
        peek: bool,
    ) -> Result<(usize, usize, SockAddr, Option<Ucred>), poly_vfs::Errno> {
        let passcred = self.options.lock().passcred;
        match &self.proto {
            Proto::Route(lock) => {
                let (len, full_len) = lock.lock().read(buf, peek).map_err(|_| poly_vfs::Errno::EAGAIN)?;
                let creds = passcred.then_some(Ucred { pid: 0, uid: 0, gid: 0 });
                Ok((len, full_len, SockAddr::Netlink { pid: 0, groups: 0 }, creds))
            }
            Proto::Uevent(id) => {
                let pkt = UEVENT_BUS.lock().recv(*id, buf, peek).ok_or(poly_vfs::Errno::EAGAIN)?;
                let from = SockAddr::Netlink { pid: pkt.from_pid, groups: pkt.from_groups };
                let creds = passcred.then_some(Ucred { pid: pkt.creds.pid, uid: pkt.creds.uid, gid: pkt.creds.gid });
                Ok((pkt.len, pkt.full_len, from, creds))
            }
        }
    }

    fn next_len(&self) -> Option<usize> {
        match &self.proto {
            Proto::Route(lock) => lock.lock().next_len(),
            Proto::Uevent(id) => UEVENT_BUS.lock().next_len(*id),
        }
    }

    pub fn setsockopt(&self, opt: SockOpt) -> Result<(), Errno> {
        let bit = |g: u32| if (1..=32).contains(&g) { Ok(1u32 << (g - 1)) } else { Err(Errno::EINVAL) };
        match opt {
            SockOpt::NetlinkAddMembership(g) => match &self.proto {
                Proto::Route(lock) => lock.lock().groups |= bit(g)?,
                Proto::Uevent(id) => {
                    if !UEVENT_BUS.lock().add_membership(*id, g) {
                        return Err(Errno::EINVAL);
                    }
                }
            },
            SockOpt::NetlinkDropMembership(g) => match &self.proto {
                Proto::Route(lock) => lock.lock().groups &= !bit(g)?,
                Proto::Uevent(id) => {
                    if !UEVENT_BUS.lock().drop_membership(*id, g) {
                        return Err(Errno::EINVAL);
                    }
                }
            },
            SockOpt::AttachFilter(filter) => {
                if let Proto::Uevent(id) = &self.proto {
                    UEVENT_BUS.lock().set_filter(*id, Some(filter));
                }
            }
            SockOpt::DetachFilter => {
                if let Proto::Uevent(id) = &self.proto {
                    UEVENT_BUS.lock().set_filter(*id, None);
                }
            }
            SockOpt::RcvTimeout(t) => self.options.lock().rcv_timeout = t,
            SockOpt::SndTimeout(t) => self.options.lock().snd_timeout = t,
            SockOpt::SndBuf(v) => self.options.lock().sndbuf = v,
            SockOpt::RcvBuf(v) => self.options.lock().rcvbuf = v,
            SockOpt::PassCred(v) => self.options.lock().passcred = v,
            o => {
                if !generic_set(&mut self.options.lock().generic, o) {
                    return Err(Errno::ENOPROTOOPT);
                }
            }
        }
        Ok(())
    }

    pub fn getsockopt(&self, name: OptName) -> Result<OptValue, Errno> {
        let o = self.options.lock();
        Ok(match name {
            OptName::Type => OptValue::Int(self.ty.to_linux() as i32),
            OptName::Domain => OptValue::Int(16),
            OptName::Protocol => OptValue::Int(self.protocol),
            OptName::Error | OptName::AcceptConn => OptValue::Int(0),
            OptName::PeerCred => OptValue::Ucred(NO_CREDS),
            OptName::PassCred => bool_opt(o.passcred),
            OptName::SndBuf => OptValue::Int(o.sndbuf as i32),
            OptName::RcvBuf => OptValue::Int(o.rcvbuf as i32),
            OptName::RcvTimeout => OptValue::Timeval(o.rcv_timeout),
            OptName::SndTimeout => OptValue::Timeval(o.snd_timeout),
            n => generic_get(&o.generic, n).ok_or(Errno::ENOPROTOOPT)?,
        })
    }
}

impl Drop for NetlinkFile {
    fn drop(&mut self) {
        match &self.proto {
            Proto::Route(lock) => {
                let port = lock.lock().port;
                if port != 0 {
                    PORTS.lock().remove(&port);
                }
            }
            Proto::Uevent(id) => UEVENT_BUS.lock().unregister(*id),
        }
    }
}

impl FileObject for NetlinkFile {
    fn read(&self, buf: &mut [u8]) -> Result<usize, poly_vfs::Errno> {
        NetlinkFile::recv_packet(self, buf, false).map(|(n, _, _, _)| n)
    }

    fn write(&self, buf: &[u8]) -> Result<usize, poly_vfs::Errno> {
        let creds = Ucred { pid: self.owner as i32, uid: 0, gid: 0 };
        self.send(0, 0, buf, creds, false).map_err(|_| poly_vfs::Errno::ECONNREFUSED)?;
        Ok(buf.len())
    }

    fn poll(&self) -> PollEvents {
        let ready = self.next_len().is_some();
        if ready { PollEvents::READABLE | PollEvents::WRITABLE } else { PollEvents::WRITABLE }
    }

    fn wait_queue(&self) -> Option<&Arc<WaitQueue>> {
        Some(&self.queue)
    }

    fn bytes_readable(&self) -> Option<usize> {
        Some(self.next_len().unwrap_or(0))
    }

    fn timeouts(&self) -> (Option<u64>, Option<u64>) {
        let (r, w) = NetlinkFile::timeouts(self);
        ((r != 0).then_some(r), (w != 0).then_some(w))
    }
}
