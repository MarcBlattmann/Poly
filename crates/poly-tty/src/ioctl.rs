//! Terminal ioctl requests (`asm-generic/ioctls.h`, which x86-64 uses),
//! as ioctl_tty(2) describes them.
//!
//! The requests with a size in their number are `_IOR` / `_IOW`
//! encodings (`asm-generic/ioctl.h`: direction in bits 30-31, size in
//! bits 16-29, type `'T'` in bits 8-15, number in bits 0-7).

pub const TCGETS: u32 = 0x5401;
pub const TCSETS: u32 = 0x5402;
pub const TCSETSW: u32 = 0x5403;
pub const TCSETSF: u32 = 0x5404;
pub const TCGETA: u32 = 0x5405;
pub const TCSETA: u32 = 0x5406;
pub const TCSETAW: u32 = 0x5407;
pub const TCSETAF: u32 = 0x5408;
pub const TCSBRK: u32 = 0x5409;
pub const TCXONC: u32 = 0x540A;
pub const TCFLSH: u32 = 0x540B;
pub const TIOCEXCL: u32 = 0x540C;
pub const TIOCNXCL: u32 = 0x540D;
pub const TIOCSCTTY: u32 = 0x540E;
pub const TIOCGPGRP: u32 = 0x540F;
pub const TIOCSPGRP: u32 = 0x5410;
pub const TIOCOUTQ: u32 = 0x5411;
pub const TIOCSTI: u32 = 0x5412;
/// `TIOCPKT` (ioctl_tty(2)): switch a pty master's packet mode on (the
/// `int` argument points to is nonzero) or off.
pub const TIOCPKT: u32 = 0x5420;
pub const TIOCGWINSZ: u32 = 0x5413;
pub const TIOCSWINSZ: u32 = 0x5414;
pub const FIONREAD: u32 = 0x541B;
/// `TIOCINQ` is `FIONREAD`.
pub const TIOCINQ: u32 = FIONREAD;
pub const TIOCNOTTY: u32 = 0x5422;
pub const TIOCSETD: u32 = 0x5423;
pub const TIOCGETD: u32 = 0x5424;
pub const TCSBRKP: u32 = 0x5425;
pub const TIOCGSID: u32 = 0x5429;
/// `_IOR('T', 0x2A, struct termios2)`.
pub const TCGETS2: u32 = 0x802C_542A;
/// `_IOW('T', 0x2B, struct termios2)`.
pub const TCSETS2: u32 = 0x402C_542B;
pub const TCSETSW2: u32 = 0x402C_542C;
pub const TCSETSF2: u32 = 0x402C_542D;
/// `_IOR('T', 0x30, unsigned int)`: the pty number of a master.
pub const TIOCGPTN: u32 = 0x8004_5430;
/// `TIOCGPTPEER`, `_IO('T', 0x41)`: open the master's slave
/// (`asm-generic/ioctls.h`).
pub const TIOCGPTPEER: u32 = 0x5441;
/// `_IOW('T', 0x31, int)`: lock or unlock the slave of a master.
pub const TIOCSPTLCK: u32 = 0x4004_5431;
/// `_IOW('T', 0x36, int)`: send a signal to the slave's foreground group.
pub const TIOCSIG: u32 = 0x4004_5436;
/// `_IOR('T', 0x38, int)`: whether a pty master is in packet mode.
pub const TIOCGPKT: u32 = 0x8004_5438;
/// `_IOR('T', 0x39, int)`: whether the slave is locked.
pub const TIOCGPTLCK: u32 = 0x8004_5439;
/// `_IOR('T', 0x40, int)`: whether the terminal is in exclusive mode.
pub const TIOCGEXCL: u32 = 0x8004_5440;

/// `TIOCGSERIAL` (`asm-generic/ioctls.h`): a serial port's settings as a
/// `struct serial_struct` ([`crate::hw::SerialInfo`]); setserial(8).
pub const TIOCGSERIAL: u32 = 0x541E;
/// `VT_OPENQRY` (`linux/vt.h`, ioctl_console(2)): the first free virtual
/// console, as an `int`.
pub const VT_OPENQRY: u32 = 0x5600;
/// `VT_GETMODE` (`linux/vt.h`): get `struct vt_mode`.
pub const VT_GETMODE: u32 = 0x5601;
/// `VT_SETMODE` (`linux/vt.h`): set `struct vt_mode`.
pub const VT_SETMODE: u32 = 0x5602;
/// `VT_GETSTATE` (`linux/vt.h`, ioctl_console(2)): the active virtual
/// console and which are open, as a `struct vt_stat`.
pub const VT_GETSTATE: u32 = 0x5603;
/// `VT_RELDISP` (`linux/vt.h`): release or acknowledge a VT switch.
pub const VT_RELDISP: u32 = 0x5605;
/// `VT_ACTIVATE` (`linux/vt.h`): switch to virtual console `arg` (1-based).
pub const VT_ACTIVATE: u32 = 0x5606;
/// `VT_WAITACTIVE` (`linux/vt.h`): wait until virtual console `arg` is active.
pub const VT_WAITACTIVE: u32 = 0x5607;
/// `VT_DISALLOCATE` (`linux/vt.h`): free memory associated with a VT.
pub const VT_DISALLOCATE: u32 = 0x5608;

/// `VT_AUTO` / `VT_PROCESS` / `VT_ACKACQ` (`linux/vt.h`).
pub const VT_AUTO: u8 = 0x00;
pub const VT_PROCESS: u8 = 0x01;
pub const VT_ACKACQ: u64 = 0x02;

/// `KIOCSOUND` / `KDMKTONE` / `KDGETLED` / `KDSETLED` (`linux/kd.h`).
pub const KIOCSOUND: u32 = 0x4B2F;
pub const KDMKTONE: u32 = 0x4B30;
pub const KDGETLED: u32 = 0x4B31;
pub const KDSETLED: u32 = 0x4B32;
/// `KDGKBTYPE` (`linux/kd.h`, ioctl_console(2)): the keyboard type, one byte.
pub const KDGKBTYPE: u32 = 0x4B33;
/// `KDSETMODE` / `KDGETMODE` (`linux/kd.h`): text vs graphics console mode.
pub const KDSETMODE: u32 = 0x4B3A;
pub const KDGETMODE: u32 = 0x4B3B;
pub const KD_TEXT: u32 = 0x00;
pub const KD_GRAPHICS: u32 = 0x01;
/// `KDGKBMODE` / `KDSKBMODE` (`linux/kd.h`): keyboard translation mode.
pub const KDGKBMODE: u32 = 0x4B44;
pub const KDSKBMODE: u32 = 0x4B45;
pub const K_RAW: u32 = 0x00;
pub const K_XLATE: u32 = 0x01;
pub const K_MEDIUMRAW: u32 = 0x02;
pub const K_UNICODE: u32 = 0x03;
pub const K_OFF: u32 = 0x04;

/// The status byte that starts every read of a pty master in packet mode
/// (ioctl_tty(2), `TIOCPKT`): `TIOCPKT_DATA` (0) means data follows, the
/// other values are bits set by what happened on the slave side.
pub const TIOCPKT_DATA: u8 = 0;
/// The slave's read (input) queue was flushed.
pub const TIOCPKT_FLUSHREAD: u8 = 1;
/// The slave's write (output) queue was flushed.
pub const TIOCPKT_FLUSHWRITE: u8 = 2;
/// Output was stopped (`^S`, `TCOOFF`).
pub const TIOCPKT_STOP: u8 = 4;
/// Output was started again.
pub const TIOCPKT_START: u8 = 8;
/// `^S` / `^Q` flow control was switched off.
pub const TIOCPKT_NOSTOP: u8 = 16;
/// `^S` / `^Q` flow control was switched on.
pub const TIOCPKT_DOSTOP: u8 = 32;
/// The slave's termios state changed.
pub const TIOCPKT_IOCTL: u8 = 64;
