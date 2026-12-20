# 0263: udev uevents, sysfs device attributes, and VT/DRM seat plumbing for foreign desktops

**Status:** Accepted. Builds on [ADR 0046](0046-terminals-and-pseudo-terminals.md) (terminals),
[ADR 0048](0048-networking-and-sockets.md) (netlink sockets),
[ADR 0103](0103-input-events.md) (input events), and
[ADR 0108](0108-drm-kms-for-mesa.md) (DRM/KMS). Implements the kernel foundations for
[Phase 12](../desktop-sessions-plan.md) batches B0 and B1.

## Context

The desktop-sessions survey (`docs/desktop-sessions-plan.md`) showed that Poly's DRM/KMS device
already carries foreign compositors (`weston`) through atomic modesetting and GL ES rendering, but
every foreign desktop (`weston`, `KWin`, `Mutter`, `systemd-logind`, and stock `seatd`) stopped at
two missing kernel plumbing layers:

1. **udev plumbing (Batch B0):** `socket(AF_NETLINK, SOCK_RAW, NETLINK_KOBJECT_UEVENT)` returned
   `EPROTONOSUPPORT`; `/sys/class/input` and `/sys/dev/char/13:*` did not exist; `/sys/.../uevent`
   files were read-only (`EROFS`), so `udevadm trigger` could not synthesize coldplug events; and
   `SO_PASSCRED` / `SO_ATTACH_FILTER` were missing on netlink sockets.
2. **Seat & VT semantics (Batch B1):** Only `/dev/tty1` existed (no `/dev/tty0` or `/dev/tty2..6`),
   `VT_SETMODE` / `VT_ACTIVATE` / `VT_WAITACTIVE` / `VT_RELDISP` / `KDSETMODE` / `KDSKBMODE` were
   absent, switching back to a text VT after dropping DRM master did not restore the console, and
   `DRM_IOCTL_MODE_CURSOR` / `DRM_IOCTL_MODE_CURSOR2` returned `ENXIO`.

## Decision

Keep all protocol, formatting, filtering, and state-machine logic in host-testable `#![no_std]`
crates, keeping `kernel/` thin:

1. **Writable sysfs attribute files (`crates/poly-procfs`):**
   - Extend `StaticFsBuilder` with `rw_file` / `rw_text` (mode `0o644`), implementing
     `FileSystem::writable_file`, `write`, and `truncate` (so `O_TRUNC` writes such as
     `echo add > /sys/.../uevent` succeed on an otherwise read-only sysfs tree).
2. **Classic BPF packet filters (`crates/poly-bpf`):**
   - Add `SocketFilter` supporting classic socket-filter packet instructions (`LD B/H/W ABS/IND`,
     `LDX B MSH`, `MOD`, `RET X`) for `SO_ATTACH_FILTER` / `SO_DETACH_FILTER`, as used by
     `libudev`'s bloom-filter monitors.
3. **`NETLINK_KOBJECT_UEVENT` & sysfs synthesis (`crates/poly-udev`):**
   - `Uevent` and `SynthTrigger` format NUL-delimited kobject uevents (`<action>@<devpath>\0...`)
     and parse synthetic trigger writes (`ACTION [UUID [KEY=VALUE ...]]`).
   - `UeventBus` manages netlink port allocation (separate from `NETLINK_ROUTE`), multicast group 1
     (`UDEV_MONITOR_KERNEL`) and group 2 (`UDEV_MONITOR_UDEV`, excluding the sender and gated on
     `CAP_NET_ADMIN`), per-socket `SocketFilter` evaluation, and `SCM_CREDENTIALS` (`pid = 0` for
     kernel uevents, preserved across PID namespaces).
   - `sysfs` builders synthesize `/sys/class/input/{inputN,eventN}` (with `name`, `phys`, `uniq`,
     `properties`, `modalias`, `id/{bustype,vendor,product,version}`,
     `capabilities/{ev,key,rel,abs,msc,led,snd,ff,sw}` in 64-bit MSB-first hex bitmap format,
     `dev`, `device`, `subsystem`, and writable `uevent`), `/sys/dev/char/13:*`, PCI `boot_vga` +
     `MODALIAS`, and writable `uevent` files for DRM minors and virtual char devices.
4. **Virtual terminals & `/dev/tty0` (`crates/poly-tty`):**
   - Extend `Driver` with a default `ioctl(request, arg, host)` hook so VT drivers can handle
     mutating and blocking ioctls without breaking `SerialDriver`.
   - Add `VtManager` managing `/dev/tty1..tty6` and `CurrentVt` (`/dev/tty0`, major 4 minor 0)
     dynamically targeting the active VT, supporting `VT_OPENQRY`, `VT_GETSTATE`, `VT_GETMODE`,
     `VT_SETMODE`, `VT_ACTIVATE`, `VT_RELDISP`, `VT_WAITACTIVE`, `VT_DISALLOCATE`,
     `KDSETMODE`/`KDGETMODE`, `KDSKBMODE`/`KDGKBMODE`, `KDGKBTYPE`, `KDGETLED`/`KDSETLED`,
     `VT_PROCESS` release/acquire signaling, and automatic cleanup on process exit.
5. **DRM cursor & VT-switch handover (`crates/poly-drm`):**
   - Implement `DRM_IOCTL_MODE_CURSOR` and `DRM_IOCTL_MODE_CURSOR2` (`CURSOR_BO` / `CURSOR_MOVE` /
     hotspot, validated up to 64x64, ref-counted BOs cleaned up on file close) with an optional
     `Hardware::set_cursor` hook.
   - Add `Device::on_vt_switch(to_text, now)` wired to `VtManager`'s switch callback so switching
     to a `KD_TEXT` VT after a compositor drops DRM master restores the kernel console cleanly.

## Consequences

- `NETLINK_KOBJECT_UEVENT`, synthetic `uevent` coldplug triggers, BPF socket filters,
  `/sys/class/input` + `/sys/class/drm` + `/sys/class/tty` attributes, `/dev/tty0..tty6` VT
  switching, DRM cursor ioctls, and master handover are all unit-tested on the host (`poly-bpf`,
  `poly-procfs`, `poly-udev`, `poly-personality-linux`, `poly-tty`, `poly-drm`) and covered by
  in-kernel tests (`kernel/src/input.rs`, `kernel/src/tty/tests.rs`).
- Roadmap milestones B0 and B1 remain unticked until verified end-to-end in QEMU against Debian's
  `systemd-udevd`, `seatd`, `weston`, and `sway` on a Linux host with QEMU.
- Remaining work for GNOME/KDE Plasma sessions follows Phase 12 B2–B4: system D-Bus startup,
  cgroup v2 filesystem, elogind/systemd-logind + PAM + polkit, and hardware cursor rendering
  (virtio-gpu cursor queue or software cursor compositing in `KernelHw`).
