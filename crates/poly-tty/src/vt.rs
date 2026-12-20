//! Virtual terminal (VT) state machine and console ioctls (`linux/vt.h`,
//! `linux/kd.h`, ioctl_console(2)).
//!
//! Manages virtual consoles `/dev/tty1`..`/dev/tty<N>` and the active-VT
//! alias `/dev/tty0`, including `VT_GETSTATE`, `VT_OPENQRY`, `VT_GETMODE`,
//! `VT_SETMODE`, `VT_ACTIVATE`, `VT_RELDISP`, `VT_WAITACTIVE`,
//! `VT_DISALLOCATE`, `KDSETMODE`/`KDGETMODE`, and `KDSKBMODE`/`KDGKBMODE`.

use crate::hw::KB_101;
use crate::ioctl::{
    K_OFF, K_RAW, K_UNICODE, KD_GRAPHICS, KD_TEXT, KDGETLED, KDGETMODE, KDGKBMODE, KDGKBTYPE, KDMKTONE, KDSETLED,
    KDSETMODE, KDSKBMODE, KIOCSOUND, VT_ACKACQ, VT_ACTIVATE, VT_AUTO, VT_DISALLOCATE, VT_GETMODE, VT_GETSTATE,
    VT_OPENQRY, VT_PROCESS, VT_RELDISP, VT_SETMODE, VT_WAITACTIVE,
};
use crate::tty::Host;
use alloc::sync::Arc;
use alloc::vec::Vec;
use poly_vfs::lock::{Lock, RawSpinLock};
use poly_vfs::poll::wait_until_done;
use poly_vfs::{Errno, PollEvents, Result, Timeout, WaitQueue};

/// Default number of virtual consoles (`/dev/tty1` .. `/dev/tty6`).
pub const NUM_VTS: u16 = 6;

/// `struct vt_mode` (`linux/vt.h`, 8 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VtMode {
    /// `VT_AUTO` (0) or `VT_PROCESS` (1).
    pub mode: u8,
    pub waitv: u8,
    /// Signal sent to the owning process to release the VT.
    pub relsig: i16,
    /// Signal sent to the owning process when the VT is acquired.
    pub acqsig: i16,
    /// Unused on Linux (`frsig`).
    pub frsig: i16,
}

impl VtMode {
    pub const SIZE: usize = 8;

    pub fn to_bytes(self) -> [u8; Self::SIZE] {
        let mut b = [0u8; Self::SIZE];
        b[0] = self.mode;
        b[1] = self.waitv;
        b[2..4].copy_from_slice(&self.relsig.to_le_bytes());
        b[4..6].copy_from_slice(&self.acqsig.to_le_bytes());
        b[6..8].copy_from_slice(&self.frsig.to_le_bytes());
        b
    }

    pub fn from_bytes(b: &[u8; Self::SIZE]) -> Self {
        Self {
            mode: b[0],
            waitv: b[1],
            relsig: i16::from_le_bytes([b[2], b[3]]),
            acqsig: i16::from_le_bytes([b[4], b[5]]),
            frsig: i16::from_le_bytes([b[6], b[7]]),
        }
    }
}

/// Callback invoked after the active VT changes: `(old_vt, new_vt, new_kd_mode)`.
pub type SwitchCallback = Arc<dyn Fn(u16, u16, u32) + Send + Sync>;

#[derive(Clone, Debug)]
struct Slot {
    open: bool,
    mode: VtMode,
    owner_pid: Option<i32>,
    kd_mode: u32,
    kb_mode: u32,
    leds: u8,
}

impl Default for Slot {
    fn default() -> Self {
        Self { open: false, mode: VtMode::default(), owner_pid: None, kd_mode: KD_TEXT, kb_mode: K_UNICODE, leds: 0 }
    }
}

struct Inner {
    active: u16,
    pending: Option<u16>,
    slots: Vec<Slot>,
    on_switch: Option<SwitchCallback>,
}

/// Shared coordinator for a machine's virtual consoles (`/dev/tty0` and
/// `/dev/tty1..N`).
pub struct VtManager {
    inner: Lock<RawSpinLock, Inner>,
    waitq: Arc<WaitQueue>,
}

impl core::fmt::Debug for VtManager {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let g = self.inner.lock();
        f.debug_struct("VtManager")
            .field("active", &g.active)
            .field("pending", &g.pending)
            .field("count", &g.slots.len())
            .finish()
    }
}

impl VtManager {
    /// Create a manager with `count` virtual terminals (`1..=count`), starting
    /// with VT 1 active.
    pub fn new(count: u16) -> Arc<VtManager> {
        let count = count.max(1);
        let slots = (0..count).map(|_| Slot::default()).collect();
        Arc::new(VtManager {
            inner: Lock::new(Inner { active: 1, pending: None, slots, on_switch: None }),
            waitq: Arc::new(WaitQueue::new()),
        })
    }

    /// Number of virtual terminals managed (`1..=count`).
    pub fn count(&self) -> u16 {
        self.inner.lock().slots.len() as u16
    }

    /// Register a callback invoked whenever the active VT changes.
    pub fn set_on_switch(&self, cb: SwitchCallback) {
        self.inner.lock().on_switch = Some(cb);
    }

    /// Currently active 1-based VT number.
    pub fn active(&self) -> u16 {
        self.inner.lock().active
    }

    /// Whether VT `vt` (1-based) is in `KD_TEXT` or `KD_GRAPHICS` mode.
    pub fn kd_mode(&self, vt: u16) -> u32 {
        let g = self.inner.lock();
        Self::slot(&g, vt).map_or(KD_TEXT, |s| s.kd_mode)
    }

    /// Keyboard mode (`K_*`) of VT `vt`.
    pub fn kb_mode(&self, vt: u16) -> u32 {
        let g = self.inner.lock();
        Self::slot(&g, vt).map_or(K_UNICODE, |s| s.kb_mode)
    }

    /// Whether any VT is currently open.
    pub fn any_open(&self) -> bool {
        self.inner.lock().slots.iter().any(|s| s.open)
    }

    /// Record whether VT `vt` has open file descriptors (`Driver::opened`).
    pub fn set_opened(&self, vt: u16, open: bool) {
        let mut g = self.inner.lock();
        if let Some(s) = Self::slot_mut(&mut g, vt) {
            s.open = open;
            if !open {
                // Prevent a closed VT_PROCESS owner from blocking future switches.
                s.mode = VtMode::default();
                s.owner_pid = None;
                s.kd_mode = KD_TEXT;
                s.kb_mode = K_UNICODE;
            }
        }
    }

    /// Clean up any `VT_PROCESS` ownership held by exiting process `pid`.
    pub fn process_exited(&self, pid: i32, host: &dyn Host) {
        let transition = {
            let mut g = self.inner.lock();
            let active = g.active;
            let mut active_released = false;
            for (idx, s) in g.slots.iter_mut().enumerate() {
                if s.owner_pid == Some(pid) {
                    s.owner_pid = None;
                    s.mode = VtMode::default();
                    if idx as u16 + 1 == active {
                        active_released = true;
                    }
                }
            }
            if active_released && let Some(target) = g.pending.take() {
                Some(Self::finish_switch(&mut g, target))
            } else {
                None
            }
        };
        if let Some((old, new, kd, acq, cb)) = transition {
            self.notify_switch(old, new, kd, acq, cb, host);
        }
    }

    fn slot(g: &Inner, vt: u16) -> Option<&Slot> {
        vt.checked_sub(1).and_then(|i| g.slots.get(usize::from(i)))
    }

    fn slot_mut(g: &mut Inner, vt: u16) -> Option<&mut Slot> {
        vt.checked_sub(1).and_then(|i| g.slots.get_mut(usize::from(i)))
    }

    fn valid_vt(g: &Inner, arg: u64) -> Result<u16> {
        let n = u16::try_from(arg).map_err(|_| Errno::EINVAL)?;
        if n >= 1 && usize::from(n) <= g.slots.len() { Ok(n) } else { Err(Errno::EINVAL) }
    }

    /// Complete the transition to `target` with `g` locked. Returns
    /// `(old_vt, new_vt, new_kd_mode, optional_acq_signal, optional_cb)`.
    fn finish_switch(g: &mut Inner, target: u16) -> (u16, u16, u32, Option<(i32, u32)>, Option<SwitchCallback>) {
        let old = g.active;
        g.active = target;
        g.pending = None;
        let (kd, acq) = match Self::slot(g, target) {
            Some(s) => {
                let sig = if s.mode.mode == VT_PROCESS && s.mode.acqsig > 0 {
                    s.owner_pid.map(|pid| (pid, s.mode.acqsig as u32))
                } else {
                    None
                };
                (s.kd_mode, sig)
            }
            None => (KD_TEXT, None),
        };
        (old, target, kd, acq, g.on_switch.clone())
    }

    fn notify_switch(
        &self,
        old: u16,
        new: u16,
        kd: u32,
        acq: Option<(i32, u32)>,
        cb: Option<SwitchCallback>,
        host: &dyn Host,
    ) {
        self.waitq.notify(PollEvents::READABLE);
        if let Some(cb) = cb {
            cb(old, new, kd);
        }
        if let Some((pid, sig)) = acq {
            host.signal_process(pid, sig);
        }
    }

    /// Handle a VT or KD console ioctl on VT `vt_num` (`None` = `/dev/tty0`,
    /// which always targets the currently active VT). Returns `None` if
    /// `request` is not a VT/KD console ioctl.
    pub fn ioctl(&self, vt_num: Option<u16>, request: u32, arg: u64, host: &dyn Host) -> Option<Result<u64>> {
        Some(match request {
            VT_OPENQRY => {
                let free = {
                    let g = self.inner.lock();
                    g.slots.iter().enumerate().find(|(_, s)| !s.open).map_or(-1i32, |(i, _)| i as i32 + 1)
                };
                host.copy_to_user(arg, &free.to_le_bytes()).map(|()| 0)
            }
            VT_GETSTATE => {
                let bytes = {
                    let g = self.inner.lock();
                    let mut mask = 1u16.checked_shl(u32::from(g.active)).unwrap_or(0);
                    for (i, s) in g.slots.iter().enumerate() {
                        if s.open
                            && let Some(bit) = 1u16.checked_shl(i as u32 + 1)
                        {
                            mask |= bit;
                        }
                    }
                    let mut b = [0u8; 6];
                    b[0..2].copy_from_slice(&g.active.to_le_bytes());
                    b[2..4].copy_from_slice(&0u16.to_le_bytes());
                    b[4..6].copy_from_slice(&mask.to_le_bytes());
                    b
                };
                host.copy_to_user(arg, &bytes).map(|()| 0)
            }
            VT_GETMODE => {
                let mode = {
                    let g = self.inner.lock();
                    let vt = vt_num.unwrap_or(g.active);
                    Self::slot(&g, vt).map(|s| s.mode).ok_or(Errno::ENXIO)
                };
                match mode {
                    Ok(m) => host.copy_to_user(arg, &m.to_bytes()).map(|()| 0),
                    Err(e) => Err(e),
                }
            }
            VT_SETMODE => {
                let mut raw = [0u8; VtMode::SIZE];
                if let Err(e) = host.copy_from_user(arg, &mut raw) {
                    return Some(Err(e));
                }
                let m = VtMode::from_bytes(&raw);
                if m.mode != VT_AUTO && m.mode != VT_PROCESS {
                    return Some(Err(Errno::EINVAL));
                }
                if !(0..=64).contains(&m.relsig) || !(0..=64).contains(&m.acqsig) {
                    return Some(Err(Errno::EINVAL));
                }
                let caller_pid = host.caller().map(|c| c.pid);
                let mut g = self.inner.lock();
                let vt = vt_num.unwrap_or(g.active);
                let Some(slot) = Self::slot_mut(&mut g, vt) else { return Some(Err(Errno::ENXIO)) };
                slot.mode = m;
                slot.owner_pid = if m.mode == VT_PROCESS { caller_pid } else { None };
                Ok(0)
            }
            VT_ACTIVATE => {
                enum Action {
                    None,
                    AskRelease(i32, u32),
                    Switched(u16, u16, u32, Option<(i32, u32)>, Option<SwitchCallback>),
                }
                let action = {
                    let mut g = self.inner.lock();
                    let target = match Self::valid_vt(&g, arg) {
                        Ok(n) => n,
                        Err(e) => return Some(Err(e)),
                    };
                    if target == g.active {
                        Action::None
                    } else if let Some(cur) = Self::slot(&g, g.active)
                        && cur.mode.mode == VT_PROCESS
                        && cur.mode.relsig > 0
                        && let Some(pid) = cur.owner_pid
                    {
                        let sig = cur.mode.relsig as u32;
                        g.pending = Some(target);
                        Action::AskRelease(pid, sig)
                    } else {
                        let (old, new, kd, acq, cb) = Self::finish_switch(&mut g, target);
                        Action::Switched(old, new, kd, acq, cb)
                    }
                };
                match action {
                    Action::None => Ok(0),
                    Action::AskRelease(pid, sig) => {
                        host.signal_process(pid, sig);
                        Ok(0)
                    }
                    Action::Switched(old, new, kd, acq, cb) => {
                        self.notify_switch(old, new, kd, acq, cb, host);
                        Ok(0)
                    }
                }
            }
            VT_RELDISP => match arg {
                0 => {
                    self.inner.lock().pending = None;
                    Ok(0)
                }
                1 => {
                    let transition = {
                        let mut g = self.inner.lock();
                        let Some(target) = g.pending.take() else { return Some(Err(Errno::EINVAL)) };
                        Self::finish_switch(&mut g, target)
                    };
                    let (old, new, kd, acq, cb) = transition;
                    self.notify_switch(old, new, kd, acq, cb, host);
                    Ok(0)
                }
                VT_ACKACQ => Ok(0),
                _ => Err(Errno::EINVAL),
            },
            VT_WAITACTIVE => {
                let target = {
                    let g = self.inner.lock();
                    match Self::valid_vt(&g, arg) {
                        Ok(n) => n,
                        Err(e) => return Some(Err(e)),
                    }
                };
                if self.active() == target {
                    return Some(Ok(0));
                }
                let Some(mut blocker) = host.blocker() else {
                    return Some(Err(Errno::EAGAIN));
                };
                match wait_until_done(&self.waitq, PollEvents::READABLE, &mut *blocker, Timeout::Never, || {
                    if self.active() == target { Ok(()) } else { Err(Errno::EAGAIN) }
                }) {
                    Ok(()) => Ok(0),
                    Err(e) => Err(e),
                }
            }
            VT_DISALLOCATE => {
                let g = self.inner.lock();
                if arg == 0 {
                    Ok(0)
                } else {
                    match Self::valid_vt(&g, arg) {
                        Ok(n) if n == g.active || Self::slot(&g, n).is_some_and(|s| s.open) => Err(Errno::EBUSY),
                        Ok(_) => Ok(0),
                        Err(e) => Err(e),
                    }
                }
            }
            KDSETMODE => {
                let mode = arg as u32;
                if mode != KD_TEXT && mode != KD_GRAPHICS {
                    return Some(Err(Errno::EINVAL));
                }
                let mut g = self.inner.lock();
                let vt = vt_num.unwrap_or(g.active);
                let Some(slot) = Self::slot_mut(&mut g, vt) else { return Some(Err(Errno::ENXIO)) };
                slot.kd_mode = mode;
                Ok(0)
            }
            KDGETMODE => {
                let mode = {
                    let g = self.inner.lock();
                    let vt = vt_num.unwrap_or(g.active);
                    Self::slot(&g, vt).map(|s| s.kd_mode as i32).ok_or(Errno::ENXIO)
                };
                match mode {
                    Ok(m) => host.copy_to_user(arg, &m.to_le_bytes()).map(|()| 0),
                    Err(e) => Err(e),
                }
            }
            KDSKBMODE => {
                let mode = arg as u32;
                if !(K_RAW..=K_OFF).contains(&mode) {
                    return Some(Err(Errno::EINVAL));
                }
                let mut g = self.inner.lock();
                let vt = vt_num.unwrap_or(g.active);
                let Some(slot) = Self::slot_mut(&mut g, vt) else { return Some(Err(Errno::ENXIO)) };
                slot.kb_mode = mode;
                Ok(0)
            }
            KDGKBMODE => {
                let mode = {
                    let g = self.inner.lock();
                    let vt = vt_num.unwrap_or(g.active);
                    Self::slot(&g, vt).map(|s| s.kb_mode as i32).ok_or(Errno::ENXIO)
                };
                match mode {
                    Ok(m) => host.copy_to_user(arg, &m.to_le_bytes()).map(|()| 0),
                    Err(e) => Err(e),
                }
            }
            KDGKBTYPE => host.copy_to_user(arg, &[KB_101]).map(|()| 0),
            KDGETLED => {
                let leds = {
                    let g = self.inner.lock();
                    let vt = vt_num.unwrap_or(g.active);
                    Self::slot(&g, vt).map(|s| s.leds).ok_or(Errno::ENXIO)
                };
                match leds {
                    Ok(l) => host.copy_to_user(arg, &[l]).map(|()| 0),
                    Err(e) => Err(e),
                }
            }
            KDSETLED => {
                let mut g = self.inner.lock();
                let vt = vt_num.unwrap_or(g.active);
                let Some(slot) = Self::slot_mut(&mut g, vt) else { return Some(Err(Errno::ENXIO)) };
                slot.leds = (arg & 0x07) as u8;
                Ok(0)
            }
            KDMKTONE | KIOCSOUND => Ok(0),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::CurrentVt;
    use crate::termios::{Termios, Winsize};
    use crate::tests::fake::{FakeHost, Target, USER, act_as, caller};
    use crate::{Driver, Tty};
    use alloc::vec;
    use core::sync::atomic::{AtomicU16, Ordering};
    use poly_vfs::{CharDevice, OpenFlags};

    struct VtTestDriver {
        vt: u16,
        mgr: Arc<VtManager>,
    }

    impl Driver for VtTestDriver {
        fn write(&self, _bytes: &[u8]) {}

        fn opened(&self, open: bool) {
            self.mgr.set_opened(self.vt, open);
        }

        fn ioctl(&self, request: u32, arg: u64, host: &dyn Host) -> Option<Result<u64>> {
            self.mgr.ioctl(Some(self.vt), request, arg, host)
        }
    }

    #[test]
    fn vt_auto_switch_getstate_openqry_and_kd_modes() {
        let mgr = VtManager::new(6);
        let switched_to = Arc::new(AtomicU16::new(0));
        let sw_cb = Arc::clone(&switched_to);
        mgr.set_on_switch(Arc::new(move |_old, new, _kd| sw_cb.store(new, Ordering::SeqCst)));

        let host = FakeHost::new();
        act_as(Some(caller(10, 10, 10)));
        mgr.set_opened(1, true);

        // VT_OPENQRY returns 2 (tty1 is open, tty2 is free).
        assert_eq!(mgr.ioctl(None, VT_OPENQRY, USER, &*host), Some(Ok(0)));
        assert_eq!(host.peek_int(USER), 2);

        // VT_GETSTATE: active = 1, state = (1 << 1).
        assert_eq!(mgr.ioctl(None, VT_GETSTATE, USER, &*host), Some(Ok(0)));
        let st = host.peek(USER, 6);
        assert_eq!(u16::from_le_bytes([st[0], st[1]]), 1);
        assert_eq!(u16::from_le_bytes([st[4], st[5]]), 1 << 1);

        // Auto-switch to VT 3.
        assert_eq!(mgr.ioctl(None, VT_ACTIVATE, 3, &*host), Some(Ok(0)));
        assert_eq!(mgr.active(), 3);
        assert_eq!(switched_to.load(Ordering::SeqCst), 3);
        assert_eq!(mgr.ioctl(None, VT_WAITACTIVE, 3, &*host), Some(Ok(0)));

        // Out-of-range VT is EINVAL.
        assert_eq!(mgr.ioctl(None, VT_ACTIVATE, 0, &*host), Some(Err(Errno::EINVAL)));
        assert_eq!(mgr.ioctl(None, VT_ACTIVATE, 7, &*host), Some(Err(Errno::EINVAL)));

        // KDSETMODE / KDGETMODE & KDSKBMODE / KDGKBMODE on active VT (tty3).
        assert_eq!(mgr.ioctl(None, KDSETMODE, u64::from(KD_GRAPHICS), &*host), Some(Ok(0)));
        assert_eq!(mgr.kd_mode(3), KD_GRAPHICS);
        assert_eq!(mgr.ioctl(Some(3), KDGETMODE, USER, &*host), Some(Ok(0)));
        assert_eq!(host.peek_int(USER), KD_GRAPHICS as i32);
        assert_eq!(mgr.ioctl(Some(3), KDSETMODE, 99, &*host), Some(Err(Errno::EINVAL)));

        assert_eq!(mgr.ioctl(Some(3), KDSKBMODE, u64::from(K_OFF), &*host), Some(Ok(0)));
        assert_eq!(mgr.kb_mode(3), K_OFF);
        assert_eq!(mgr.ioctl(None, KDGKBMODE, USER, &*host), Some(Ok(0)));
        assert_eq!(host.peek_int(USER), K_OFF as i32);
        act_as(None);
    }

    #[test]
    fn vt_process_handshake_signals_release_and_acquire() {
        let mgr = VtManager::new(6);
        let host = FakeHost::new();

        // Process 100 owns VT 1 with VT_PROCESS (SIGUSR1=10 release, SIGUSR2=12 acquire).
        act_as(Some(caller(100, 100, 100)));
        let mode1 = VtMode { mode: VT_PROCESS, waitv: 0, relsig: 10, acqsig: 12, frsig: 0 };
        host.poke(USER, &mode1.to_bytes());
        assert_eq!(mgr.ioctl(Some(1), VT_SETMODE, USER, &*host), Some(Ok(0)));

        // Process 200 owns VT 2 with VT_PROCESS.
        act_as(Some(caller(200, 200, 200)));
        assert_eq!(mgr.ioctl(Some(2), VT_SETMODE, USER, &*host), Some(Ok(0)));

        // Request switch to VT 2 -> stays on VT 1 until process 100 calls VT_RELDISP(1),
        // and sends relsig (10) to pid 100.
        assert_eq!(mgr.ioctl(None, VT_ACTIVATE, 2, &*host), Some(Ok(0)));
        assert_eq!(mgr.active(), 1);
        assert_eq!(host.take_signals(), vec![(Target::Process(100), 10)]);

        // Process 100 refuses -> stays on VT 1.
        assert_eq!(mgr.ioctl(Some(1), VT_RELDISP, 0, &*host), Some(Ok(0)));
        assert_eq!(mgr.active(), 1);

        // Request switch again and accept -> switches to VT 2 and sends acqsig (12) to pid 200.
        assert_eq!(mgr.ioctl(None, VT_ACTIVATE, 2, &*host), Some(Ok(0)));
        let _ = host.take_signals();
        assert_eq!(mgr.ioctl(Some(1), VT_RELDISP, 1, &*host), Some(Ok(0)));
        assert_eq!(mgr.active(), 2);
        assert_eq!(host.take_signals(), vec![(Target::Process(200), 12)]);

        // Process 200 acknowledges acquire.
        assert_eq!(mgr.ioctl(Some(2), VT_RELDISP, VT_ACKACQ, &*host), Some(Ok(0)));

        // If process 200 exits while a switch back to VT 1 is pending, switch completes automatically.
        assert_eq!(mgr.ioctl(None, VT_ACTIVATE, 1, &*host), Some(Ok(0)));
        assert_eq!(mgr.active(), 2);
        let _ = host.take_signals();
        mgr.process_exited(200, &*host);
        assert_eq!(mgr.active(), 1);
        assert_eq!(host.take_signals(), vec![(Target::Process(100), 12)]);
        act_as(None);
    }

    #[test]
    fn tty0_routes_to_active_vt_and_waitactive_blocks_until_switch() {
        let host = FakeHost::new();
        let ttys = host.ttys();
        let mgr = VtManager::new(3);
        let vts: Vec<Arc<Tty>> = (1..=3u16)
            .map(|n| {
                let drv = Arc::new(VtTestDriver { vt: n, mgr: Arc::clone(&mgr) });
                Tty::new(&ttys, "tty", drv, Termios::sane(38400), Winsize::default())
            })
            .collect();
        let tty0 = CurrentVt::new(vts, Arc::clone(&mgr), host.clone());
        let f = tty0.open(OpenFlags::RDWR).unwrap().unwrap();

        // Spawn a waiter thread blocked in VT_WAITACTIVE(2) on /dev/tty0.
        let f_wait = Arc::clone(&f);
        let waiter = std::thread::spawn(move || {
            act_as(Some(caller(55, 55, 55)));
            let r = f_wait.ioctl(VT_WAITACTIVE, 2);
            act_as(None);
            r
        });

        // Wait until the thread is blocked, then activate VT 2 from /dev/tty0.
        while host.blocking.load(Ordering::SeqCst) == 0 {
            std::thread::yield_now();
        }
        act_as(Some(caller(1, 1, 1)));
        assert_eq!(f.ioctl(VT_ACTIVATE, 2), Ok(0));
        assert_eq!(waiter.join().unwrap(), Ok(0));
        assert_eq!(mgr.active(), 2);
        act_as(None);
    }
}
