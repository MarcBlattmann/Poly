//! `NETLINK_KOBJECT_UEVENT` multicast bus and per-socket receive queues.
//!
//! Handles netlink port assignment, group subscriptions (`KERNEL_GROUP_MASK`
//! for kernel kobject uevents and `UDEV_GROUP_MASK` for `systemd-udevd`
//! broadcasts), optional classic BPF socket filters (`SO_ATTACH_FILTER`), and
//! sender credentials (`SCM_CREDENTIALS` / `SO_PASSCRED`).

use crate::uevent::{SynthTrigger, Uevent, UeventDevice};
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::sync::Arc;
use alloc::vec::Vec;
use poly_bpf::SocketFilter;
use poly_vfs::WaitQueue;

/// Netlink multicast group 1 (`UDEV_MONITOR_KERNEL`): kernel kobject uevents.
pub const KERNEL_GROUP_MASK: u32 = 1 << 0;
/// Netlink multicast group 2 (`UDEV_MONITOR_UDEV`): udev daemon broadcasts.
pub const UDEV_GROUP_MASK: u32 = 1 << 1;

/// Maximum queued packets per subscriber before oldest packets are dropped.
const MAX_QUEUE: usize = 256;

/// Handle identifying a registered uevent socket on a [`UeventBus`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SubId(pub u64);

/// Sender credentials (`struct ucred`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ucred {
    pub pid: i32,
    pub uid: u32,
    pub gid: u32,
}

/// Errors from [`UeventBus::bind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindError {
    /// Requested netlink port ID is already bound by another uevent socket.
    AddrInUse,
    /// Socket is already bound to a different port ID.
    Invalid,
}

/// Errors from [`UeventBus::send_userspace`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    /// Multicast send requires `CAP_NET_ADMIN`.
    Permission,
    /// Destination port does not exist (or kernel port 0 on uevent socket).
    ConnRefused,
}

/// Errors from [`UeventBus::trigger`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerError {
    /// Unrecognized action or malformed trigger syntax.
    Invalid,
}

/// A received packet from a uevent socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecvPacket {
    /// Bytes copied into the caller's buffer.
    pub len: usize,
    /// Full datagram length (may exceed `len` if truncated).
    pub full_len: usize,
    /// Sender netlink port ID (`0` for kernel uevents).
    pub from_pid: u32,
    /// Multicast group bitmask the message was sent to (`0` for unicast).
    pub from_groups: u32,
    /// Sender credentials (`{ pid: 0, uid: 0, gid: 0 }` for kernel uevents).
    pub creds: Ucred,
}

#[derive(Clone, Debug)]
struct QueuedPacket {
    data: Vec<u8>,
    from_pid: u32,
    from_groups: u32,
    creds: Ucred,
}

struct Subscriber {
    port: u32,
    groups: u32,
    filter: Option<SocketFilter>,
    queue: VecDeque<QueuedPacket>,
    waitq: Arc<WaitQueue>,
}

impl core::fmt::Debug for Subscriber {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Subscriber")
            .field("port", &self.port)
            .field("groups", &self.groups)
            .field("has_filter", &self.filter.is_some())
            .field("queued", &self.queue.len())
            .finish()
    }
}

/// Central broker for `NETLINK_KOBJECT_UEVENT` sockets.
#[derive(Debug)]
pub struct UeventBus {
    next_id: u64,
    next_seqnum: u64,
    next_auto_port: u32,
    ports: BTreeSet<u32>,
    subs: BTreeMap<SubId, Subscriber>,
}

impl Default for UeventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl UeventBus {
    /// Create a new empty uevent bus.
    pub const fn new() -> Self {
        Self { next_id: 1, next_seqnum: 1, next_auto_port: 0xffff_f000, ports: BTreeSet::new(), subs: BTreeMap::new() }
    }

    /// Current next sequence number (for diagnostics/tests).
    pub fn next_seqnum(&self) -> u64 {
        self.next_seqnum
    }

    /// Register a new unbound `NETLINK_KOBJECT_UEVENT` socket.
    pub fn register(&mut self, waitq: Arc<WaitQueue>) -> SubId {
        let id = SubId(self.next_id);
        self.next_id += 1;
        self.subs.insert(id, Subscriber { port: 0, groups: 0, filter: None, queue: VecDeque::new(), waitq });
        id
    }

    /// Remove a closed socket and release its port ID.
    pub fn unregister(&mut self, id: SubId) {
        if let Some(sub) = self.subs.remove(&id)
            && sub.port != 0
        {
            self.ports.remove(&sub.port);
        }
    }

    fn alloc_auto_port(&mut self, owner: u32) -> u32 {
        if owner != 0 && self.ports.insert(owner) {
            return owner;
        }
        loop {
            let p = self.next_auto_port;
            self.next_auto_port = self.next_auto_port.wrapping_sub(1);
            if p != 0 && self.ports.insert(p) {
                return p;
            }
        }
    }

    fn ensure_bound(&mut self, id: SubId, owner: u32) -> u32 {
        let current = self.subs.get(&id).map_or(0, |s| s.port);
        if current != 0 {
            return current;
        }
        let port = self.alloc_auto_port(owner);
        if let Some(sub) = self.subs.get_mut(&id) {
            sub.port = port;
        }
        port
    }

    /// Bind socket `id` to `(pid, groups)`. `pid == 0` autobinds to `owner`
    /// (or a unique high port if `owner` is already in use).
    pub fn bind(&mut self, id: SubId, pid: u32, groups: u32, owner: u32) -> Result<(u32, u32), BindError> {
        let current_port = self.subs.get(&id).ok_or(BindError::Invalid)?.port;
        let port = if pid == 0 {
            if current_port != 0 { current_port } else { self.alloc_auto_port(owner) }
        } else if current_port == pid {
            pid
        } else if current_port != 0 {
            return Err(BindError::Invalid);
        } else {
            if !self.ports.insert(pid) {
                return Err(BindError::AddrInUse);
            }
            pid
        };
        let sub = self.subs.get_mut(&id).ok_or(BindError::Invalid)?;
        sub.port = port;
        sub.groups = groups;
        Ok((port, groups))
    }

    /// Local `(port, groups)` of socket `id`.
    pub fn local(&self, id: SubId) -> (u32, u32) {
        self.subs.get(&id).map_or((0, 0), |s| (s.port, s.groups))
    }

    /// `NETLINK_ADD_MEMBERSHIP` (`group` is 1-based, 1..=32).
    pub fn add_membership(&mut self, id: SubId, group: u32) -> bool {
        if !(1..=32).contains(&group) {
            return false;
        }
        if let Some(sub) = self.subs.get_mut(&id) {
            sub.groups |= 1u32 << (group - 1);
            true
        } else {
            false
        }
    }

    /// `NETLINK_DROP_MEMBERSHIP` (`group` is 1-based, 1..=32).
    pub fn drop_membership(&mut self, id: SubId, group: u32) -> bool {
        if !(1..=32).contains(&group) {
            return false;
        }
        if let Some(sub) = self.subs.get_mut(&id) {
            sub.groups &= !(1u32 << (group - 1));
            true
        } else {
            false
        }
    }

    /// Attach or detach a classic BPF socket filter (`SO_ATTACH_FILTER` / `SO_DETACH_FILTER`).
    pub fn set_filter(&mut self, id: SubId, filter: Option<SocketFilter>) {
        if let Some(sub) = self.subs.get_mut(&id) {
            sub.filter = filter;
        }
    }

    /// Length of the next queued packet for `id`, if any.
    pub fn next_len(&self, id: SubId) -> Option<usize> {
        self.subs.get(&id).and_then(|s| s.queue.front()).map(|p| p.data.len())
    }

    /// Pop (or peek) the next queued packet for `id`.
    pub fn recv(&mut self, id: SubId, buf: &mut [u8], peek: bool) -> Option<RecvPacket> {
        let sub = self.subs.get_mut(&id)?;
        let pkt = if peek { sub.queue.front()?.clone() } else { sub.queue.pop_front()? };
        let full_len = pkt.data.len();
        let len = full_len.min(buf.len());
        buf[..len].copy_from_slice(&pkt.data[..len]);
        Some(RecvPacket { len, full_len, from_pid: pkt.from_pid, from_groups: pkt.from_groups, creds: pkt.creds })
    }

    /// Assign a monotonic `SEQNUM` to `uevent`, format it, and broadcast to
    /// all subscribers listening to [`KERNEL_GROUP_MASK`]. Returns the wait
    /// queues of subscribers that received the message so the caller can wake
    /// them after releasing any lock on the bus.
    pub fn broadcast_kernel(&mut self, uevent: &mut Uevent) -> Vec<Arc<WaitQueue>> {
        uevent.seqnum = self.next_seqnum;
        self.next_seqnum += 1;
        let payload = uevent.format_kobject();
        let creds = Ucred { pid: 0, uid: 0, gid: 0 };
        let mut wake = Vec::new();
        for sub in self.subs.values_mut() {
            if sub.groups & KERNEL_GROUP_MASK == 0 {
                continue;
            }
            if let Some(pkt) = filter_and_make(sub.filter.as_ref(), &payload, 0, KERNEL_GROUP_MASK, creds) {
                enqueue(sub, pkt);
                wake.push(Arc::clone(&sub.waitq));
            }
        }
        wake
    }

    /// Handle a synthetic uevent write (e.g. `"add\n"` written to `/sys/.../uevent`).
    pub fn trigger(
        &mut self,
        dev: &UeventDevice,
        write_buf: &[u8],
    ) -> Result<(usize, Vec<Arc<WaitQueue>>), TriggerError> {
        let trigger = SynthTrigger::parse(write_buf).ok_or(TriggerError::Invalid)?;
        let mut uevent = dev.to_synth_uevent(&trigger);
        let wake = self.broadcast_kernel(&mut uevent);
        Ok((write_buf.len(), wake))
    }

    /// Deliver a userspace `NETLINK_KOBJECT_UEVENT` message (used by
    /// `systemd-udevd` to broadcast processed udev events on group 2, or
    /// unicast to another bound netlink peer).
    #[allow(clippy::too_many_arguments)]
    pub fn send_userspace(
        &mut self,
        sender: SubId,
        owner: u32,
        creds: Ucred,
        privileged: bool,
        dst_pid: u32,
        dst_groups: u32,
        payload: &[u8],
    ) -> Result<Vec<Arc<WaitQueue>>, SendError> {
        let from_pid = self.ensure_bound(sender, owner);
        let mut wake = Vec::new();
        if dst_groups != 0 {
            if !privileged {
                return Err(SendError::Permission);
            }
            for (&id, sub) in &mut self.subs {
                if id == sender || (sub.groups & dst_groups) == 0 {
                    continue;
                }
                if let Some(pkt) = filter_and_make(sub.filter.as_ref(), payload, from_pid, dst_groups, creds) {
                    enqueue(sub, pkt);
                    wake.push(Arc::clone(&sub.waitq));
                }
            }
            return Ok(wake);
        }
        if dst_pid == 0 {
            return Err(SendError::ConnRefused);
        }
        let target = self.subs.values_mut().find(|s| s.port == dst_pid).ok_or(SendError::ConnRefused)?;
        if let Some(pkt) = filter_and_make(target.filter.as_ref(), payload, from_pid, 0, creds) {
            enqueue(target, pkt);
            wake.push(Arc::clone(&target.waitq));
        }
        Ok(wake)
    }
}

fn filter_and_make(
    filter: Option<&SocketFilter>,
    payload: &[u8],
    from_pid: u32,
    from_groups: u32,
    creds: Ucred,
) -> Option<QueuedPacket> {
    let keep = match filter {
        Some(f) => {
            let n = f.run(payload) as usize;
            if n == 0 {
                return None;
            }
            n.min(payload.len())
        }
        None => payload.len(),
    };
    Some(QueuedPacket { data: payload[..keep].to_vec(), from_pid, from_groups, creds })
}

fn enqueue(sub: &mut Subscriber, pkt: QueuedPacket) {
    if sub.queue.len() >= MAX_QUEUE {
        sub.queue.pop_front();
    }
    sub.queue.push_back(pkt);
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use poly_bpf::{Insn, code};

    fn wq() -> Arc<WaitQueue> {
        Arc::new(WaitQueue::new())
    }

    #[test]
    fn kernel_trigger_broadcasts_to_group1_subscribers_with_creds() {
        let mut bus = UeventBus::new();
        let s1 = bus.register(wq());
        let s2 = bus.register(wq());
        assert_eq!(bus.bind(s1, 0, KERNEL_GROUP_MASK, 100), Ok((100, KERNEL_GROUP_MASK)));
        assert_eq!(bus.bind(s2, 0, UDEV_GROUP_MASK, 101), Ok((101, UDEV_GROUP_MASK)));

        let dev = UeventDevice::new(
            "/devices/platform/i8042/serio0/input/input0/event0",
            "input",
            vec![
                ("MAJOR".into(), "13".into()),
                ("MINOR".into(), "64".into()),
                ("DEVNAME".into(), "input/event0".into()),
            ],
        );
        let (written, wake) = bus.trigger(&dev, b"add\n").unwrap();
        assert_eq!(written, 4);
        assert_eq!(wake.len(), 1);

        let mut buf = [0u8; 512];
        let pkt = bus.recv(s1, &mut buf, false).unwrap();
        assert_eq!(pkt.from_pid, 0);
        assert_eq!(pkt.from_groups, KERNEL_GROUP_MASK);
        assert_eq!(pkt.creds, Ucred { pid: 0, uid: 0, gid: 0 });
        assert!(buf[..pkt.len].starts_with(b"add@/devices/platform/i8042/serio0/input/input0/event0\0"));
        assert!(buf[..pkt.len].windows(8).any(|w| w == b"SEQNUM=1"));

        // s2 only subscribed to group 2 (udev), so it did not receive kernel uevent.
        assert!(bus.recv(s2, &mut buf, false).is_none());
    }

    #[test]
    fn udevd_broadcasts_to_group2_with_bpf_filter_and_excludes_self() {
        let mut bus = UeventBus::new();
        let udevd = bus.register(wq());
        let client_match = bus.register(wq());
        let client_drop = bus.register(wq());

        bus.bind(udevd, 0, KERNEL_GROUP_MASK | UDEV_GROUP_MASK, 50).unwrap();
        bus.bind(client_match, 0, UDEV_GROUP_MASK, 200).unwrap();
        bus.bind(client_drop, 0, UDEV_GROUP_MASK, 201).unwrap();

        // Filter checking libudev magic 0xfeedcafe at offset 8.
        let match_prog = SocketFilter::new(&[
            Insn::stmt(code::LD | code::W | code::ABS, 8),
            Insn::jump(code::JMP | code::JEQ | code::K, 0xfeed_cafe, 0, 1),
            Insn::stmt(code::RET | code::K, 0xffff_ffff),
            Insn::stmt(code::RET | code::K, 0),
        ])
        .unwrap();
        let drop_prog = SocketFilter::new(&[
            Insn::stmt(code::LD | code::W | code::ABS, 8),
            Insn::jump(code::JMP | code::JEQ | code::K, 0xdead_beef, 0, 1),
            Insn::stmt(code::RET | code::K, 0xffff_ffff),
            Insn::stmt(code::RET | code::K, 0),
        ])
        .unwrap();
        bus.set_filter(client_match, Some(match_prog));
        bus.set_filter(client_drop, Some(drop_prog));

        let mut msg = b"libudev\0\0\0\0\0payload".to_vec();
        msg[8..12].copy_from_slice(&0xfeed_cafeu32.to_be_bytes());
        let creds = Ucred { pid: 50, uid: 0, gid: 0 };

        // Unprivileged multicast send fails with EPERM.
        assert_eq!(
            bus.send_userspace(udevd, 50, creds, false, 0, UDEV_GROUP_MASK, &msg).unwrap_err(),
            SendError::Permission
        );

        let wake = bus.send_userspace(udevd, 50, creds, true, 0, UDEV_GROUP_MASK, &msg).unwrap();
        assert_eq!(wake.len(), 1);

        let mut buf = [0u8; 64];
        let pkt = bus.recv(client_match, &mut buf, false).unwrap();
        assert_eq!(pkt.from_pid, 50);
        assert_eq!(pkt.from_groups, UDEV_GROUP_MASK);
        assert_eq!(pkt.creds, creds);
        assert_eq!(&buf[..pkt.len], &msg[..]);

        // Filtered-out client and sender itself receive nothing.
        assert!(bus.recv(client_drop, &mut buf, false).is_none());
        assert!(bus.recv(udevd, &mut buf, false).is_none());
    }

    #[test]
    fn bind_collision_autobind_and_membership_toggle() {
        let mut bus = UeventBus::new();
        let a = bus.register(wq());
        let b = bus.register(wq());
        assert_eq!(bus.bind(a, 0, 0, 42), Ok((42, 0)));
        assert_eq!(bus.bind(b, 42, 0, 42), Err(BindError::AddrInUse));
        let (pb, _) = bus.bind(b, 0, 0, 42).unwrap();
        assert_ne!(pb, 42);
        assert_ne!(pb, 0);

        assert!(bus.add_membership(a, 1));
        assert_eq!(bus.local(a), (42, KERNEL_GROUP_MASK));
        assert!(bus.drop_membership(a, 1));
        assert_eq!(bus.local(a), (42, 0));
        assert!(!bus.add_membership(a, 0));
        assert!(!bus.add_membership(a, 33));

        bus.unregister(a);
        let c = bus.register(wq());
        assert_eq!(bus.bind(c, 42, 0, 42), Ok((42, 0)));
    }
}
