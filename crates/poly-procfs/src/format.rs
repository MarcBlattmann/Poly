//! The text of each procfs file, from the facts a [`ProcSource`] reports.
//! Formats follow the proc(5) family of manual pages, cited per function.
//!
//! [`ProcSource`]: crate::ProcSource

use crate::cpuflags::for_each_flag;
use crate::source::{
    CpuInfo, FdInfo, KernelInfo, MapEntry, MapName, MountEntry, NANOS_PER_TICK, ProcessInfo, SystemInfo,
};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

/// Page size in bytes.
pub const PAGE: u64 = 4096;

/// `O_CLOEXEC` (`asm-generic/fcntl.h`), shown in `fdinfo` flags for a
/// descriptor with close-on-exec set.
pub const O_CLOEXEC: u32 = 0o2000000;

/// A byte buffer `write!` can append to.
#[derive(Debug, Default)]
pub struct Out(pub Vec<u8>);

impl Write for Out {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

impl Out {
    #[inline]
    fn with_capacity(cap: usize) -> Out {
        Out(Vec::with_capacity(cap))
    }

    #[inline]
    fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }

    #[inline]
    fn push(&mut self, b: u8) {
        self.0.push(b);
    }

    /// Formats `v` in decimal directly into `self.0` (no `core::fmt` overhead).
    #[inline]
    fn dec(&mut self, mut v: u64) {
        let mut buf = [0u8; 20];
        let mut i = buf.len();
        loop {
            i -= 1;
            buf[i] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        self.0.extend_from_slice(&buf[i..]);
    }

    /// Formats `v` right-aligned in `width` spaces (or wider if `v` has more digits).
    #[inline]
    fn dec_right(&mut self, mut v: u64, width: usize) {
        let mut buf = [b' '; 20];
        let mut i = buf.len();
        loop {
            i -= 1;
            buf[i] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        let digits = buf.len() - i;
        let start = if digits < width { buf.len() - width } else { i };
        self.0.extend_from_slice(&buf[start..]);
    }

    /// Formats `v` in lowercase hex with at least `min_digits` zero-padded digits.
    #[inline]
    fn hex_min(&mut self, mut v: u64, min_digits: usize) {
        let mut buf = [b'0'; 16];
        let mut i = 16usize;
        while v != 0 {
            i -= 1;
            buf[i] = HEX[(v & 0xf) as usize];
            v >>= 4;
        }
        let start = i.min(16 - min_digits);
        self.0.extend_from_slice(&buf[start..]);
    }

    /// Formats `v` in 16-digit zero-padded lowercase hex (`{:016x}`).
    #[inline]
    fn hex16(&mut self, v: u64) {
        let mut buf = [0u8; 16];
        for i in 0..16 {
            buf[i] = HEX[((v >> (60 - i * 4)) & 0xf) as usize];
        }
        self.0.extend_from_slice(&buf);
    }

    /// Formats `v` in 4-digit zero-padded octal (`{:04o}`).
    #[inline]
    fn oct4(&mut self, mut v: u16) {
        let mut buf = [b'0'; 6];
        let mut i = 6usize;
        while v != 0 {
            i -= 1;
            buf[i] = b'0' + (v & 7) as u8;
            v >>= 3;
        }
        let start = i.min(2);
        self.0.extend_from_slice(&buf[start..]);
    }
}

fn ticks(ns: u64) -> u64 {
    ns / NANOS_PER_TICK
}

/// `comm`: at most 15 bytes (TASK_COMM_LEN 16 with its NUL).
pub fn comm(name: &[u8]) -> &[u8] {
    &name[..name.len().min(15)]
}

/// Sizes derived from the mappings, in bytes, as `/proc/<pid>/status`
/// names them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VmSizes {
    /// Everything mapped (`VmSize`).
    pub size: u64,
    /// Private writable memory other than the stack (`VmData`).
    pub data: u64,
    /// The stack (`VmStk`).
    pub stack: u64,
    /// Locked mappings (`VmLck`).
    pub locked: u64,
    /// Executable mappings of the program file (`VmExe`).
    pub exe: u64,
    /// Executable mappings of other files (`VmLib`).
    pub lib: u64,
    /// The program's text and data ranges (`startcode`/`endcode`,
    /// `start_data`/`end_data` of `/proc/<pid>/stat`).
    pub code: (u64, u64),
    pub data_range: (u64, u64),
}

/// Adds up the mappings the way `/proc/<pid>/status` reports them.
pub fn vm_sizes(maps: &[MapEntry], exe: Option<&[u8]>) -> VmSizes {
    let mut v = VmSizes::default();
    for m in maps {
        let size = m.size();
        v.size += size;
        if m.locked {
            v.locked += size;
        }
        let of_exe = matches!((&m.name, exe), (MapName::Path(p), Some(e)) if p.as_slice() == e);
        match m.name {
            MapName::Stack => v.stack += size,
            _ if m.write && !m.shared => v.data += size,
            _ => {}
        }
        if m.exec && of_exe {
            v.exe += size;
            if v.code.0 == 0 {
                v.code = (m.start, m.end);
            } else {
                v.code.1 = m.end;
            }
        } else if m.exec && m.is_file() {
            v.lib += size;
        }
        if of_exe && m.write {
            if v.data_range.0 == 0 {
                v.data_range = (m.start, m.end);
            } else {
                v.data_range.1 = m.end;
            }
        }
    }
    v
}

/// `/proc/<pid>/stat`: 52 fields on one line (proc_pid_stat(5)). Fields
/// the kernel does not track (faults, priorities, the kernel stack
/// pointer, wait channel, swap) are 0; the scheduling policy is
/// `SCHED_OTHER` (0) and the nice value 0, so `priority` is 20.
pub fn stat(p: &ProcessInfo, maps: &[MapEntry], sys: &SystemInfo) -> Vec<u8> {
    thread_stat(p, p.pid, maps, sys)
}

/// `/proc/<pid>/task/<tid>/stat`: the process's line with the thread's id
/// in the first field (`p.comm` is the thread's name: the caller puts it
/// there).
pub fn thread_stat(p: &ProcessInfo, tid: u32, maps: &[MapEntry], sys: &SystemInfo) -> Vec<u8> {
    let _ = sys;
    let v = vm_sizes(maps, p.exe.as_deref());
    let mut o = Out::default();
    let _ = write!(o, "{tid} (");
    o.bytes(comm(&p.comm));
    let _ = writeln!(
        o,
        ") {} {} {} {} 0 -1 {} 0 0 0 0 {} {} 0 0 20 0 {} 0 {} {} {} {} {} {} {} 0 0 {} {} {} {} 0 0 0 17 0 0 0 0 0 0 {} {} {} {} {} {} {} {}",
        p.state.letter(),
        p.ppid,
        p.pgrp,
        p.session,
        // flags: none of the kernel's PF_* bits are meaningful here.
        0,
        ticks(p.user_ns),
        ticks(p.system_ns),
        p.threads,
        ticks(p.start_ns),
        v.size,
        p.resident_pages,
        p.rss_limit,
        v.code.0,
        v.code.1,
        p.start_stack,
        // signal, blocked, sigignore, sigcatch (decimal bitmaps of the
        // standard signals).
        p.signals.pending | p.signals.shared_pending,
        p.signals.blocked,
        p.signals.ignored,
        p.signals.caught,
        v.data_range.0,
        v.data_range.1,
        p.start_brk,
        p.arg.0,
        p.arg.1,
        p.env.0,
        p.env.1,
        p.exit_code,
    );
    o.0
}

/// `/proc/<pid>/statm`: sizes in pages (proc_pid_statm(5)): size,
/// resident, shared (file-backed resident), text, lib (0), data + stack,
/// dirty (0).
pub fn statm(p: &ProcessInfo, maps: &[MapEntry]) -> Vec<u8> {
    let v = vm_sizes(maps, p.exe.as_deref());
    let mut o = Out::default();
    let _ = writeln!(
        o,
        "{} {} {} {} 0 {} 0",
        v.size / PAGE,
        p.resident_pages,
        p.resident_file_pages,
        v.exe / PAGE,
        (v.data + v.stack) / PAGE
    );
    o.0
}

#[inline]
fn kb(o: &mut Out, label: &[u8], bytes: u64) {
    o.bytes(label);
    o.dec_right(bytes / 1024, 8);
    o.bytes(b" kB\n");
}

/// `/proc/<pid>/status` (proc_pid_status(5)): the fields of the manual's
/// example, in its order, `Key:\tvalue` per line.
pub fn status(p: &ProcessInfo, maps: &[MapEntry]) -> Vec<u8> {
    thread_status(p, p.pid, maps)
}

/// Writes `list` joined by tabs directly into `o`, or just `one` if empty.
#[inline]
fn write_chain(o: &mut Out, list: &[u32], one: u32) {
    if list.is_empty() {
        o.dec(u64::from(one));
        return;
    }
    for (i, &v) in list.iter().enumerate() {
        if i > 0 {
            o.push(b'\t');
        }
        o.dec(u64::from(v));
    }
}

pub fn thread_status(p: &ProcessInfo, tid: u32, maps: &[MapEntry]) -> Vec<u8> {
    let v = vm_sizes(maps, p.exe.as_deref());
    let rss = p.resident_pages * PAGE;
    let rss_file = p.resident_file_pages.min(p.resident_pages) * PAGE;
    let mut o = Out::with_capacity(1152);
    o.bytes(b"Name:\t");
    o.bytes(comm(&p.comm));
    o.bytes(b"\nUmask:\t");
    o.oct4(p.umask);
    o.bytes(b"\nState:\t");
    o.bytes(p.state.status().as_bytes());
    o.bytes(b"\nTgid:\t");
    o.dec(u64::from(p.pid));
    o.bytes(b"\nNgid:\t0\nPid:\t");
    o.dec(u64::from(tid));
    o.bytes(b"\nPPid:\t");
    o.dec(u64::from(p.ppid));
    o.bytes(b"\nTracerPid:\t0\nUid:\t");
    let [u0, u1, u2, u3] = p.uids;
    o.dec(u64::from(u0));
    o.push(b'\t');
    o.dec(u64::from(u1));
    o.push(b'\t');
    o.dec(u64::from(u2));
    o.push(b'\t');
    o.dec(u64::from(u3));
    o.bytes(b"\nGid:\t");
    let [g0, g1, g2, g3] = p.gids;
    o.dec(u64::from(g0));
    o.push(b'\t');
    o.dec(u64::from(g1));
    o.push(b'\t');
    o.dec(u64::from(g2));
    o.push(b'\t');
    o.dec(u64::from(g3));
    o.bytes(b"\nFDSize:\t");
    o.dec(u64::from(p.fd_slots));
    o.bytes(b"\nGroups:\t\nNStgid:\t");
    write_chain(&mut o, &p.ns_pids, p.pid);
    o.bytes(b"\nNSpid:\t");
    if tid == p.pid {
        write_chain(&mut o, &p.ns_pids, tid);
    } else {
        o.dec(u64::from(tid));
    }
    o.bytes(b"\nNSpgid:\t");
    write_chain(&mut o, &p.ns_pgids, p.pgrp);
    o.bytes(b"\nNSsid:\t");
    write_chain(&mut o, &p.ns_sids, p.session);
    o.push(b'\n');

    kb(&mut o, b"VmPeak:\t", v.size);
    kb(&mut o, b"VmSize:\t", v.size);
    kb(&mut o, b"VmLck:\t", v.locked);
    kb(&mut o, b"VmPin:\t", 0);
    kb(&mut o, b"VmHWM:\t", rss);
    kb(&mut o, b"VmRSS:\t", rss);
    kb(&mut o, b"RssAnon:\t", rss - rss_file);
    kb(&mut o, b"RssFile:\t", rss_file);
    kb(&mut o, b"RssShmem:\t", 0);
    kb(&mut o, b"VmData:\t", v.data);
    kb(&mut o, b"VmStk:\t", v.stack);
    kb(&mut o, b"VmExe:\t", v.exe);
    kb(&mut o, b"VmLib:\t", v.lib);
    kb(&mut o, b"VmPTE:\t", 0);
    kb(&mut o, b"VmSwap:\t", 0);
    kb(&mut o, b"HugetlbPages:\t", 0);

    let s = &p.signals;
    let caps = if p.uids[1] == 0 { ALL_CAPS } else { 0 };
    o.bytes(b"CoreDumping:\t0\nThreads:\t");
    o.dec(u64::from(p.threads));
    o.bytes(b"\nSigQ:\t");
    o.dec(s.queued);
    o.push(b'/');
    o.dec(s.queue_limit);
    o.bytes(b"\nSigPnd:\t");
    o.hex16(s.pending);
    o.bytes(b"\nShdPnd:\t");
    o.hex16(s.shared_pending);
    o.bytes(b"\nSigBlk:\t");
    o.hex16(s.blocked);
    o.bytes(b"\nSigIgn:\t");
    o.hex16(s.ignored);
    o.bytes(b"\nSigCgt:\t");
    o.hex16(s.caught);
    o.bytes(b"\nCapInh:\t");
    o.hex16(0);
    o.bytes(b"\nCapPrm:\t");
    o.hex16(caps);
    o.bytes(b"\nCapEff:\t");
    o.hex16(caps);
    o.bytes(b"\nCapBnd:\t");
    o.hex16(ALL_CAPS);
    o.bytes(b"\nCapAmb:\t");
    o.hex16(0);
    o.bytes(
        b"\nNoNewPrivs:\t0\nSeccomp:\t0\nSeccomp_filters:\t0\n\
          Cpus_allowed:\t1\nCpus_allowed_list:\t0\nMems_allowed:\t1\nMems_allowed_list:\t0\n\
          voluntary_ctxt_switches:\t0\nnonvoluntary_ctxt_switches:\t0\n",
    );
    o.0
}

/// Every capability bit (0 to `CAP_CHECKPOINT_RESTORE`, 40;
/// `linux/capability.h`).
pub const ALL_CAPS: u64 = (1 << 41) - 1;

/// Escapes what `/proc/<pid>/maps` cannot show: a newline becomes `\012`
/// (proc_pid_maps(5)).
#[inline]
fn map_path(o: &mut Out, path: &[u8]) {
    if !path.contains(&b'\n') {
        o.bytes(path);
        return;
    }
    for &b in path {
        if b == b'\n' {
            o.bytes(b"\\012");
        } else {
            o.0.push(b);
        }
    }
}

/// The column where the path of a `/proc/<pid>/maps` line starts (the
/// fields before it padded with spaces), when the line has one.
pub const MAPS_PATH_COLUMN: usize = 73;

/// `/proc/<pid>/maps` (proc_pid_maps(5)): `start-end perms offset
/// major:minor inode` and the path or pseudo-path, addresses and offset in
/// hex (at least 8 digits), the device numbers in hex (2 digits).
pub fn maps(entries: &[MapEntry]) -> Vec<u8> {
    let mut o = Out::with_capacity(entries.len() * 100);
    for m in entries {
        let line_start = o.0.len();
        o.hex_min(m.start, 8);
        o.push(b'-');
        o.hex_min(m.end, 8);
        let perms = [
            b' ',
            if m.read { b'r' } else { b'-' },
            if m.write { b'w' } else { b'-' },
            if m.exec { b'x' } else { b'-' },
            if m.shared { b's' } else { b'p' },
            b' ',
        ];
        o.bytes(&perms);
        o.hex_min(m.offset, 8);
        o.push(b' ');
        o.hex_min(u64::from(m.dev.0), 2);
        o.push(b':');
        o.hex_min(u64::from(m.dev.1), 2);
        o.push(b' ');
        o.dec(m.ino);
        let name: Option<&[u8]> = match &m.name {
            MapName::None => None,
            MapName::Path(p) => Some(p),
            MapName::Heap => Some(b"[heap]"),
            MapName::Stack => Some(b"[stack]"),
            MapName::Label(l) => Some(l.as_bytes()),
        };
        if let Some(name) = name {
            let used = o.0.len() - line_start;
            let pad = MAPS_PATH_COLUMN.saturating_sub(used).max(1);
            o.0.resize(o.0.len() + pad, b' ');
            map_path(&mut o, name);
        }
        o.0.push(b'\n');
    }
    o.0
}

/// `/proc/<pid>/fdinfo/<n>` (proc_pid_fdinfo(5)): `pos`, `flags` in octal
/// with a leading 0, `mnt_id`, `ino`.
pub fn fdinfo(f: &FdInfo) -> Vec<u8> {
    let mut o = Out::default();
    let _ = write!(o, "pos:\t{}\nflags:\t0{:o}\nmnt_id:\t{}\nino:\t{}\n", f.pos, f.flags, f.mnt_id, f.ino);
    o.0.extend_from_slice(&f.extra);
    o.0
}

/// Escapes a field of `/proc/mounts` the way fstab(5) describes: space,
/// tab, newline and backslash as octal (`\040`, `\011`, `\012`, `\134`).
fn mount_field(o: &mut Out, field: &[u8]) {
    for &b in field {
        match b {
            b' ' | b'\t' | b'\n' | b'\\' => {
                let _ = write!(o, "\\{b:03o}");
            }
            _ => o.0.push(b),
        }
    }
}

/// The source field has one more: every `#` is `\043`, wherever it stands
/// (a mount point or root keeps `#`); the spec sheet of proc_mountinfo,
/// "Escaping". A backslash is always `\134`, also in text that looks like
/// an escape already.
fn mount_source(o: &mut Out, source: &[u8]) {
    for &b in source {
        match b {
            b' ' | b'\t' | b'\n' | b'\\' | b'#' => {
                let _ = write!(o, "\\{b:03o}");
            }
            _ => o.0.push(b),
        }
    }
}

fn write_mount_options(o: &mut Out, m: &MountEntry, force_ro: bool) {
    o.bytes(if m.read_only || force_ro { b"ro" } else { b"rw" });
    if m.no_suid {
        o.bytes(b",nosuid");
    }
    if m.no_dev {
        o.bytes(b",nodev");
    }
    if m.no_exec {
        o.bytes(b",noexec");
    }
    if m.attrs & 0x70 == 0x10 {
        o.bytes(b",noatime");
    }
    if m.attrs & 0x80 != 0 {
        o.bytes(b",nodiratime");
    }
    if m.attrs & 0x70 == 0 {
        o.bytes(b",relatime");
    }
}

/// The file system's options after `rw` or `ro` (`mountinfo`'s last field).
fn write_super_options(o: &mut Out, m: &MountEntry) {
    o.bytes(if m.sb_read_only { b"ro" } else { b"rw" });
    if !m.sb_options.is_empty() {
        o.push(b',');
        o.bytes(String::from_utf8_lossy(&m.sb_options).as_bytes());
    }
}

/// `/proc/<pid>/mounts` (proc_pid_mounts(5): "documented in fstab(5)"):
/// source, mount point, type, options, and the dump and pass fields (0).
pub fn mounts(entries: &[MountEntry]) -> Vec<u8> {
    let mut o = Out::with_capacity(entries.len() * 64);
    for m in entries {
        mount_source(&mut o, &m.source);
        o.push(b' ');
        mount_field(&mut o, &m.mount_point);
        o.push(b' ');
        o.bytes(m.fstype.as_bytes());
        o.push(b' ');
        write_mount_options(&mut o, m, m.sb_made_read_only);
        if !m.sb_options.is_empty() {
            o.push(b',');
            o.bytes(String::from_utf8_lossy(&m.sb_options).as_bytes());
        }
        o.bytes(b" 0 0\n");
    }
    o.0
}

/// `/proc/<pid>/mountinfo` (proc_pid_mountinfo(5)): id, parent id,
/// major:minor, root, mount point, per-mount options, no optional fields,
/// `-`, type, source, per-superblock options.
pub fn mountinfo(entries: &[MountEntry]) -> Vec<u8> {
    let mut o = Out::with_capacity(entries.len() * 96);
    for m in entries {
        o.dec(u64::from(m.id));
        o.push(b' ');
        o.dec(u64::from(m.parent));
        o.push(b' ');
        o.dec(u64::from(m.dev.0));
        o.push(b':');
        o.dec(u64::from(m.dev.1));
        o.push(b' ');
        mount_field(&mut o, &m.root);
        o.push(b' ');
        mount_field(&mut o, &m.mount_point);
        o.push(b' ');
        write_mount_options(&mut o, m, false);
        if m.peer_group != 0 {
            o.bytes(b" shared:");
            o.dec(u64::from(m.peer_group));
        }
        if m.master_group != 0 {
            o.bytes(b" master:");
            o.dec(u64::from(m.master_group));
        }
        if m.unbindable {
            o.bytes(b" unbindable");
        }
        o.bytes(b" - ");
        o.bytes(m.fstype.as_bytes());
        o.push(b' ');
        mount_source(&mut o, &m.source);
        o.push(b' ');
        write_super_options(&mut o, m);
        o.push(b'\n');
    }
    o.0
}

/// `/proc/filesystems` (proc_filesystems(5)): `nodev` before the types
/// that need no device, a tab, the name.
pub fn filesystems(list: &[(String, bool)]) -> Vec<u8> {
    let mut o = Out::default();
    for (name, nodev) in list {
        let _ = writeln!(o, "{}\t{name}", if *nodev { "nodev" } else { "" });
    }
    o.0
}

/// Seconds with two decimals, from nanoseconds.
fn centis(o: &mut Out, ns: u64) {
    let c = ns / 10_000_000;
    let _ = write!(o, "{}.{:02}", c / 100, c % 100);
}

/// `/proc/uptime` (proc_uptime(5)): uptime and idle time in seconds.
pub fn uptime(s: &SystemInfo) -> Vec<u8> {
    let mut o = Out::default();
    centis(&mut o, s.uptime_ns);
    o.0.push(b' ');
    centis(&mut o, s.idle_ns);
    o.0.push(b'\n');
    o.0
}

/// A load average (16 fractional bits) with two decimals, rounded.
fn load(o: &mut Out, fixed: u64) {
    let hundredths = (fixed * 100 + (1 << 15)) >> 16;
    let _ = write!(o, "{}.{:02}", hundredths / 100, hundredths % 100);
}

/// `/proc/loadavg` (proc_loadavg(5)): three load averages, runnable/all
/// scheduling entities, the newest pid.
pub fn loadavg(s: &SystemInfo) -> Vec<u8> {
    let mut o = Out::default();
    for (i, l) in s.loads.iter().enumerate() {
        if i > 0 {
            o.0.push(b' ');
        }
        load(&mut o, *l);
    }
    let _ = writeln!(o, " {}/{} {}", s.runnable, s.threads, s.last_pid);
    o.0
}

/// `/proc/stat` (proc_stat(5)): CPU time in ticks for the system (`cpu`)
/// and each CPU (one here), then interrupts, context switches, boot time,
/// processes created, running and blocked.
pub fn system_stat(s: &SystemInfo, cpus: usize) -> Vec<u8> {
    let n = cpus.max(1) as u64;
    let mut o = Out::with_capacity(192 + (n as usize) * 48);
    let c = &s.cpu;
    let times = [c.user, c.nice, c.system, c.idle, c.iowait, c.irq, c.softirq, c.steal, 0, 0];
    o.bytes(b"cpu");
    for t in times {
        o.push(b' ');
        o.dec(ticks(t));
    }
    o.push(b'\n');
    for i in 0..n {
        o.bytes(b"cpu");
        o.dec(i);
        for t in times {
            o.push(b' ');
            o.dec(ticks(t) / n);
        }
        o.push(b'\n');
    }
    o.bytes(b"intr ");
    o.dec(s.interrupts);
    o.bytes(b"\nctxt ");
    o.dec(s.context_switches);
    o.bytes(b"\nbtime ");
    o.dec(s.boot_time);
    o.bytes(b"\nprocesses ");
    o.dec(s.forks);
    o.bytes(b"\nprocs_running ");
    o.dec(u64::from(s.procs_running));
    o.bytes(b"\nprocs_blocked ");
    o.dec(u64::from(s.procs_blocked));
    o.push(b'\n');
    o.0
}

/// One `/proc/meminfo` line: the name and colon padded to 16 columns, the
/// value in kB right-aligned in 8.
#[inline]
fn meminfo_line(o: &mut Out, prefix: &[u8], bytes: u64) {
    o.bytes(prefix);
    o.dec_right(bytes / 1024, 8);
    o.bytes(b" kB\n");
}

/// `/proc/meminfo` (proc_meminfo(5)). There is no swap, no high memory
/// and no vmalloc area to speak of.
pub fn meminfo(s: &SystemInfo) -> Vec<u8> {
    let mut o = Out::with_capacity(720);
    // Exact 16-byte prefixes (`{name:}:` left-padded to 15 + 1 space) matching
    // `writeln!(o, "{label:<15} {:>8} kB", bytes / 1024)`.
    let lines: [(&[u8], u64); 25] = [
        (b"MemTotal:       ", s.mem_total),
        (b"MemFree:        ", s.mem_free),
        (b"MemAvailable:   ", s.mem_available),
        (b"Buffers:        ", s.buffers),
        (b"Cached:         ", s.cached),
        (b"SwapCached:     ", 0),
        (b"Active:         ", 0),
        (b"Inactive:       ", s.cached),
        (b"Active(anon):   ", 0),
        (b"Inactive(anon): ", 0),
        (b"Active(file):   ", 0),
        (b"Inactive(file): ", s.cached),
        (b"Unevictable:    ", 0),
        (b"Mlocked:        ", 0),
        (b"SwapTotal:      ", 0),
        (b"SwapFree:       ", 0),
        (b"Dirty:          ", s.dirty),
        (b"Writeback:      ", 0),
        (b"Shmem:          ", s.shmem),
        (b"KernelStack:    ", s.kernel_stack),
        (b"PageTables:     ", s.page_tables),
        (b"CommitLimit:    ", s.mem_total),
        (b"VmallocTotal:   ", 0),
        (b"VmallocUsed:    ", 0),
        (b"VmallocChunk:   ", 0),
    ];
    for (prefix, bytes) in lines {
        meminfo_line(&mut o, prefix, bytes);
    }
    o.0
}

/// `/proc/cpuinfo` (proc_cpuinfo(5): "processor" and "bogomips", the rest
/// x86's usual `key\t: value` lines), one block per CPU, separated by an
/// empty line.
pub fn cpuinfo(cpus: &[CpuInfo]) -> Vec<u8> {
    let mut o = Out::with_capacity(cpus.len() * 768);
    let n = cpus.len() as u64;
    for c in cpus {
        let mhz = c.khz / 1000;
        let frac = c.khz % 1000;
        o.bytes(b"processor\t: ");
        o.dec(u64::from(c.index));
        o.bytes(b"\nvendor_id\t: ");
        o.bytes(c.vendor.as_bytes());
        o.bytes(b"\ncpu family\t: ");
        o.dec(u64::from(c.family));
        o.bytes(b"\nmodel\t\t: ");
        o.dec(u64::from(c.model));
        o.bytes(b"\nmodel name\t: ");
        o.bytes(c.model_name.as_bytes());
        o.bytes(b"\nstepping\t: ");
        o.dec(u64::from(c.stepping));
        o.bytes(b"\ncpu MHz\t\t: ");
        o.dec(mhz);
        o.push(b'.');
        o.push(b'0' + ((frac / 100) % 10) as u8);
        o.push(b'0' + ((frac / 10) % 10) as u8);
        o.push(b'0' + (frac % 10) as u8);
        o.bytes(b"\nphysical id\t: 0\nsiblings\t: ");
        o.dec(n);
        o.bytes(b"\ncore id\t\t: ");
        o.dec(u64::from(c.index));
        o.bytes(b"\ncpu cores\t: ");
        o.dec(n);
        o.bytes(b"\napicid\t\t: ");
        o.dec(u64::from(c.apic_id));
        o.bytes(b"\nfpu\t\t: yes\nfpu_exception\t: yes\ncpuid level\t: ");
        o.dec(u64::from(c.cpuid_level));
        o.bytes(b"\nwp\t\t: yes\nflags\t\t:");
        for_each_flag(&c.features, |f| {
            o.push(b' ');
            o.bytes(f.as_bytes());
        });
        // BogoMIPS: twice the clock in MHz, the conventional value of a
        // calibrated delay loop.
        let bogo = c.khz * 2 / 10;
        o.bytes(b"\nbogomips\t: ");
        o.dec(bogo / 100);
        o.push(b'.');
        o.push(b'0' + (((bogo % 100) / 10) as u8));
        o.push(b'0' + ((bogo % 10) as u8));
        o.bytes(b"\nclflush size\t: ");
        o.dec(u64::from(c.clflush));
        o.bytes(b"\ncache_alignment\t: ");
        o.dec(u64::from(c.clflush));
        o.bytes(b"\naddress sizes\t: ");
        o.dec(u64::from(c.phys_bits));
        o.bytes(b" bits physical, ");
        o.dec(u64::from(c.virt_bits));
        o.bytes(b" bits virtual\npower management:\n\n");
    }
    o.0
}

/// `/proc/version` (proc_version(5)): "It includes the contents of
/// /proc/sys/kernel/ostype, /proc/sys/kernel/osrelease, and
/// /proc/sys/kernel/version", as in `Linux version 1.0.9 (who@where) #1
/// date`.
pub fn version(k: &KernelInfo) -> Vec<u8> {
    let mut o = Out::default();
    let _ = writeln!(o, "{} version {} (poly@poly) {}", k.ostype, k.osrelease, k.version);
    o.0
}

/// A line of text.
pub fn line(text: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(text.len() + 1);
    v.extend_from_slice(text);
    v.push(b'\n');
    v
}

/// `/proc/<pid>/cgroup` for the unified cgroup v2 hierarchy (`0::<path>\n`).
pub fn cgroup(path: &str) -> Vec<u8> {
    let p = if path.is_empty() { "/" } else { path };
    let mut o = Out::default();
    let _ = writeln!(o, "0::{p}");
    o.0
}

/// A UUID in its text form, `6fd5a44b-35f4-4ad4-a9b9-6b9be13e1fe9`
/// (random(4)), from 16 random bytes made a version 4 (random) UUID of
/// the RFC 4122 variant (RFC 4122 section 4.4: the version in the top
/// four bits of byte 6, the variant `10` in the top bits of byte 8).
pub fn uuid(mut bytes: [u8; 16]) -> Vec<u8> {
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut o = Out::with_capacity(37);
    for (i, &b) in bytes.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            o.push(b'-');
        }
        o.push(HEX[(b >> 4) as usize]);
        o.push(HEX[(b & 0xf) as usize]);
    }
    o.push(b'\n');
    o.0
}
