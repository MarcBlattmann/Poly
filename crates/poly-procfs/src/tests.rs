//! Host tests: procfs and a static tree mounted in a VFS, over a fake
//! source of facts, and the text of each file.

extern crate std;

use crate::format;
use crate::*;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use poly_vfs::{At, Clock, Cred, FileType, FsContext, MountFlags, OpenFlags, Timespec, Tmpfs, Vfs};
use std::string::ToString;
use std::sync::Mutex;

#[derive(Debug, Default)]
struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> Timespec {
        Timespec::new(1000, 0)
    }
}

/// A fake kernel: processes 1 and 42, the caller is `current`.
#[derive(Debug, Default)]
struct Fake {
    current: Mutex<Option<u32>>,
    pids: Mutex<Vec<u32>>,
    /// What was written to uid_map: (pid, offset, data).
    uid_map: Mutex<Vec<(u32, u64, Vec<u8>)>>,
    /// Pins of namespace files: (inum, kind) to the count.
    pins: Mutex<std::collections::BTreeMap<(u32, usize), i32>>,
    /// What was written to hostname and domainname.
    names: Mutex<Vec<(KernelName, Vec<u8>)>>,
    /// oom_score_adj per process (0 when absent); lowering needs `root`.
    oom: Mutex<std::collections::BTreeMap<u32, i32>>,
    /// What process 42's descriptor 5 is open on, for following its link.
    fd5: Mutex<Option<Arc<poly_vfs::OpenFile>>>,
    /// What was written to the IPC settings.
    ipc: Mutex<Vec<(crate::IpcFile, Vec<u8>)>>,
}

/// Process 42's namespaces have inode numbers 100 + kind (pid 1's: 200 +
/// kind), but it has no network namespace.
fn fake_inum(pid: u32, kind: usize) -> Option<u32> {
    let base = if pid == 42 { 100 } else { 200 };
    (pid != 42 || NS_KINDS[kind] != "net").then_some(base + kind as u32)
}

const EXE: &[u8] = b"/bin/prog";

fn maps_of(pid: u32) -> Vec<MapEntry> {
    let file = |start, end, w, x, off| MapEntry {
        start,
        end,
        read: true,
        write: w,
        exec: x,
        shared: false,
        offset: off,
        dev: (0, 1),
        ino: 77,
        name: MapName::Path(EXE.to_vec()),
        locked: false,
    };
    let mut v = std::vec![
        file(0x40_0000, 0x40_1000, false, false, 0),
        file(0x40_1000, 0x40_3000, false, true, 0x1000),
        file(0x40_3000, 0x40_4000, true, false, 0x3000),
        MapEntry {
            start: 0x50_0000,
            end: 0x52_0000,
            read: true,
            write: true,
            name: MapName::Heap,
            locked: true,
            ..Default::default()
        },
        MapEntry {
            start: 0x7f00_0000_0000,
            end: 0x7f00_0000_2000,
            read: true,
            exec: true,
            dev: (8, 2),
            ino: 5,
            name: MapName::Path(b"/lib/libx.so".to_vec()),
            ..Default::default()
        },
        MapEntry {
            start: 0x7fff_fffd_e000,
            end: 0x7fff_ffff_f000,
            read: true,
            write: true,
            name: MapName::Stack,
            ..Default::default()
        },
    ];
    if pid == 1 {
        v.truncate(1);
    }
    v
}

impl ProcSource for Fake {
    fn current_pid(&self) -> Option<u32> {
        *self.current.lock().unwrap()
    }

    fn pids(&self) -> Vec<u32> {
        self.pids.lock().unwrap().clone()
    }

    /// Process 42 has threads 42 and 43; 43 named itself "worker".
    fn threads(&self, pid: u32) -> Vec<u32> {
        match pid {
            42 => std::vec![43, 42],
            p if self.pids.lock().unwrap().contains(&p) => std::vec![p],
            _ => Vec::new(),
        }
    }

    fn thread_comm(&self, pid: u32, tid: u32) -> Option<Vec<u8>> {
        (pid == 42 && tid == 43).then(|| b"worker".to_vec())
    }

    fn process(&self, pid: u32) -> Option<ProcessInfo> {
        if !self.pids.lock().unwrap().contains(&pid) {
            return None;
        }
        Some(ProcessInfo {
            ns_pids: Vec::new(),
            ns_pgids: Vec::new(),
            ns_sids: Vec::new(),
            pid,
            ppid: 1,
            pgrp: pid,
            session: pid,
            comm: b"a-very-long-program-name".to_vec(),
            state: if pid == 42 { ProcState::Running } else { ProcState::Sleeping },
            uids: [1000, 1001, 1002, 1003],
            gids: [100, 101, 102, 103],
            umask: 0o022,
            threads: 3,
            fd_slots: 64,
            start_ns: 2_500_000_000,
            user_ns: 70_000_000,
            system_ns: 30_000_000,
            resident_pages: 10,
            resident_file_pages: 4,
            rss_limit: u64::MAX,
            start_stack: 0x7fff_ffff_e000,
            start_brk: 0x50_0000,
            arg: (0x7fff_ffff_e100, 0x7fff_ffff_e110),
            env: (0x7fff_ffff_e110, 0x7fff_ffff_e120),
            exe: Some(EXE.to_vec()),
            signals: SignalSets {
                pending: 0,
                shared_pending: 1 << 9,
                blocked: 1 << 1,
                ignored: 1 << 12,
                caught: 1 << 16,
                queued: 1,
                queue_limit: 4096,
            },
            exit_code: 0,
        })
    }

    fn owner(&self, pid: u32) -> Option<Owner> {
        self.process(pid).map(|p| Owner { uid: p.uids[1], gid: p.gids[1], start_ns: p.start_ns })
    }

    fn maps(&self, pid: u32) -> Vec<MapEntry> {
        maps_of(pid)
    }

    fn cmdline(&self, _: u32) -> Vec<u8> {
        b"/bin/prog\0-x\0".to_vec()
    }

    fn environ(&self, _: u32) -> Vec<u8> {
        b"HOME=/\0".to_vec()
    }

    fn exe(&self, _: u32) -> Option<Vec<u8>> {
        Some(EXE.to_vec())
    }

    fn cwd(&self, _: u32) -> Option<Vec<u8>> {
        Some(b"/tmp".to_vec())
    }

    fn root(&self, _: u32) -> Option<Vec<u8>> {
        Some(b"/".to_vec())
    }

    fn fds(&self, pid: u32) -> Vec<u32> {
        if pid == 42 { std::vec![5, 0, 1, 2] } else { std::vec![0] }
    }

    fn fd(&self, pid: u32, fd: u32) -> Option<FdInfo> {
        self.fds(pid).contains(&fd).then(|| FdInfo {
            target: if fd == 5 { b"/tmp/data".to_vec() } else { b"/dev/console".to_vec() },
            pos: u64::from(fd) * 10,
            flags: if fd == 5 { 0o2 | format::O_CLOEXEC } else { 0o2 },
            mnt_id: 1,
            ino: 100 + u64::from(fd),
            read: true,
            write: fd != 0,
            extra: Vec::new(),
        })
    }

    fn mounts(&self, _: u32) -> Vec<MountEntry> {
        std::vec![
            MountEntry {
                id: 1,
                parent: 1,
                dev: (0, 1),
                root: b"/".to_vec(),
                mount_point: b"/".to_vec(),
                source: b"rootfs".to_vec(),
                fstype: "tmpfs".into(),
                ..Default::default()
            },
            MountEntry {
                id: 3,
                parent: 1,
                dev: (0, 3),
                root: b"/".to_vec(),
                mount_point: b"/my disk".to_vec(),
                source: b"virtio2".to_vec(),
                fstype: "ext2".into(),
                read_only: true,
                no_exec: true,
                sb_read_only: true,
                sb_made_read_only: true,
                ..Default::default()
            },
        ]
    }

    fn system(&self) -> SystemInfo {
        SystemInfo {
            uptime_ns: 12_345_678_901,
            idle_ns: 10_000_000_000,
            boot_time: 1_700_000_000,
            mem_total: 512 << 20,
            mem_free: 400 << 20,
            mem_available: 450 << 20,
            cached: 8 << 20,
            loads: [1 << 16, (1 << 16) / 2, 3 * (1 << 16) / 100],
            runnable: 1,
            threads: 12,
            last_pid: 42,
            procs_running: 1,
            cpu: CpuTimes { user: 1_000_000_000, system: 500_000_000, idle: 10_000_000_000, ..Default::default() },
            interrupts: 5000,
            context_switches: 700,
            forks: 41,
            ..Default::default()
        }
    }

    fn boot_time(&self) -> u64 {
        self.system().boot_time
    }

    fn cpus(&self) -> Vec<CpuInfo> {
        std::vec![CpuInfo {
            index: 0,
            vendor: "GenuineIntel".into(),
            model_name: "Test CPU @ 2.00GHz".into(),
            family: 6,
            model: 85,
            stepping: 7,
            cpuid_level: 13,
            khz: 2_000_123,
            apic_id: 0,
            clflush: 64,
            phys_bits: 40,
            virt_bits: 48,
            features: CpuFeatures {
                leaf1_edx: 1 | (1 << 25) | (1 << 26),
                leaf1_ecx: (1 << 19) | (1 << 20) | (1 << 25),
                leaf7_ebx: 1 << 5,
                ext1_edx: 1 << 29,
                ..Default::default()
            },
        }]
    }

    fn filesystems(&self) -> Vec<(String, bool)> {
        std::vec![("tmpfs".into(), true), ("ext2".into(), false), ("proc".into(), true)]
    }

    fn kernel(&self) -> KernelInfo {
        KernelInfo {
            ostype: "Linux".into(),
            osrelease: "6.1.0-poly".into(),
            version: "#1 Poly".into(),
            hostname: b"poly".to_vec(),
            domainname: b"(none)".to_vec(),
        }
    }

    fn random_uuid(&self) -> [u8; 16] {
        [0xff; 16]
    }

    fn boot_id(&self) -> [u8; 16] {
        core::array::from_fn(|i| i as u8)
    }

    fn entropy_avail(&self) -> u32 {
        256
    }

    fn namespace(&self, pid: u32, kind: usize) -> Option<u32> {
        match NS_KINDS[kind] {
            "pid_for_children" => fake_inum(pid, 3),
            "time_for_children" => fake_inum(pid, 8),
            _ => fake_inum(pid, kind),
        }
    }

    fn pin_namespace(&self, inum: u32, kind: usize, pin: bool) {
        *self.pins.lock().unwrap().entry((inum, kind)).or_default() += if pin { 1 } else { -1 };
    }

    fn write_kernel_name(&self, which: KernelName, _offset: u64, data: &[u8]) -> Result<usize, poly_vfs::Errno> {
        self.names.lock().unwrap().push((which, data.to_vec()));
        Ok(data.len())
    }

    fn namespace_exists(&self, inum: u32, kind: usize) -> bool {
        [42, 1].iter().any(|&p| fake_inum(p, kind) == Some(inum))
    }

    fn net_file(&self, pid: u32, file: crate::NetFile) -> Option<Vec<u8>> {
        self.owner(pid)?;
        Some(alloc::format!("{file:?} of {pid}\n").into_bytes())
    }

    fn ipc_file(&self, file: crate::IpcFile) -> Vec<u8> {
        match self.ipc.lock().unwrap().iter().rev().find(|(f, _)| *f == file) {
            Some((_, text)) => text.clone(),
            None => alloc::format!("{file:?}\n").into_bytes(),
        }
    }

    fn write_ipc_file(&self, file: crate::IpcFile, data: &[u8]) -> Result<usize, poly_vfs::Errno> {
        if data.iter().any(|b| b.is_ascii_alphabetic()) {
            return Err(poly_vfs::Errno::EINVAL);
        }
        self.ipc.lock().unwrap().push((file, data.to_vec()));
        Ok(data.len())
    }

    fn id_map(&self, pid: u32, file: IdMapFile) -> Vec<u8> {
        match file {
            IdMapFile::Uid => alloc::format!("{:>10} {:>10} {:>10}\n", 0, pid, 1).into_bytes(),
            IdMapFile::Gid => Vec::new(),
            IdMapFile::Setgroups => b"allow\n".to_vec(),
        }
    }

    fn write_id_map(&self, pid: u32, file: IdMapFile, offset: u64, data: &[u8]) -> Result<usize, poly_vfs::Errno> {
        if file != IdMapFile::Uid {
            return Err(poly_vfs::Errno::EPERM);
        }
        self.uid_map.lock().unwrap().push((pid, offset, data.to_vec()));
        Ok(data.len())
    }

    fn magic_target(&self, pid: u32, link: MagicLink) -> Option<poly_vfs::MagicTarget> {
        match (pid, link) {
            (42, MagicLink::Fd(5)) => self.fd5.lock().unwrap().clone().map(poly_vfs::MagicTarget::File),
            _ => None,
        }
    }

    fn oom_score_adj(&self, pid: u32) -> i32 {
        self.oom.lock().unwrap().get(&pid).copied().unwrap_or(0)
    }

    /// Lowering below -500 is refused (as a caller without
    /// `CAP_SYS_RESOURCE` would be).
    fn set_oom_score_adj(&self, pid: u32, value: i32) -> Result<(), poly_vfs::Errno> {
        if value < -500 {
            return Err(poly_vfs::Errno::EACCES);
        }
        self.oom.lock().unwrap().insert(pid, value);
        Ok(())
    }
}

struct Env {
    fake: Arc<Fake>,
    vfs: Vfs,
    ctx: FsContext,
    cred: Cred,
}

fn env() -> Env {
    let fake = Arc::new(Fake::default());
    *fake.pids.lock().unwrap() = std::vec![42, 1];
    *fake.current.lock().unwrap() = Some(42);
    let vfs = Vfs::new(Arc::new(Tmpfs::new(Arc::new(FixedClock))));
    let ctx = vfs.root_context().unwrap();
    let cred = Cred::root();
    for d in ["/proc", "/tmp", "/bin", "/sys"] {
        vfs.mkdir(&ctx, &cred, At::Cwd, d.as_bytes(), 0o755).unwrap();
    }
    let f = vfs.open(&ctx, &cred, At::Cwd, b"/tmp/data", OpenFlags::CREAT | OpenFlags::WRONLY, 0o644).unwrap();
    f.write(b"payload").unwrap();
    vfs.mount(&ctx, &cred, At::Cwd, b"/proc", Arc::new(ProcFs::new(fake.clone())), MountFlags::default()).unwrap();
    Env { fake, vfs, ctx, cred }
}

impl Env {
    fn read(&self, path: &str) -> poly_vfs::Result<Vec<u8>> {
        let f = self.vfs.open(&self.ctx, &self.cred, At::Cwd, path.as_bytes(), OpenFlags::RDONLY, 0)?;
        let mut out = Vec::new();
        let mut buf = [0u8; 7]; // small, to cross every boundary
        loop {
            match f.read(&mut buf)? {
                0 => return Ok(out),
                n => out.extend_from_slice(&buf[..n]),
            }
        }
    }

    fn text(&self, path: &str) -> String {
        String::from_utf8(self.read(path).unwrap()).unwrap()
    }

    fn list(&self, path: &str) -> Vec<(String, FileType)> {
        let f = self.vfs.open(&self.ctx, &self.cred, At::Cwd, path.as_bytes(), OpenFlags::RDONLY, 0).unwrap();
        let mut out = Vec::new();
        loop {
            let mut batch = Vec::new();
            // Two entries per call, so positions are used between calls.
            let n = f
                .read_dir(&mut |e| {
                    if batch.len() == 2 {
                        return false;
                    }
                    batch.push((String::from_utf8(e.name.to_vec()).unwrap(), e.kind));
                    true
                })
                .unwrap();
            if n == 0 {
                return out;
            }
            out.append(&mut batch);
        }
    }

    fn readlink(&self, path: &str) -> poly_vfs::Result<Vec<u8>> {
        self.vfs.readlink(&self.ctx, &self.cred, At::Cwd, path.as_bytes())
    }
}

fn names(list: &[(String, FileType)]) -> Vec<&str> {
    list.iter().map(|(n, _)| n.as_str()).collect()
}

#[test]
fn the_root_lists_fixed_files_then_processes_in_pid_order() {
    let e = env();
    let list = e.list("/proc");
    assert_eq!(
        names(&list),
        [
            ".",
            "..",
            "self",
            "mounts",
            "cpuinfo",
            "meminfo",
            "uptime",
            "loadavg",
            "version",
            "stat",
            "filesystems",
            "sys",
            "thread-self",
            "net",
            "sysvipc",
            "1",
            "42"
        ]
    );
    assert_eq!(list[2].1, FileType::Symlink);
    assert_eq!(list[11].1, FileType::Directory);
    assert_eq!(list[12].1, FileType::Symlink);
    assert_eq!(list[13].1, FileType::Symlink);
    assert_eq!(list[14].1, FileType::Directory);
    assert_eq!(list[15].1, FileType::Directory);
}

#[test]
fn positions_survive_processes_coming_and_going() {
    let e = env();
    let f = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc", OpenFlags::RDONLY, 0).unwrap();
    let mut seen = Vec::new();
    // Read up to and including "1".
    f.read_dir(&mut |d| {
        seen.push(String::from_utf8(d.name.to_vec()).unwrap());
        d.name != b"1"
    })
    .unwrap();
    // "1" was refused, so it comes again; meanwhile 1 ends and 7 starts.
    *e.fake.pids.lock().unwrap() = std::vec![7, 42];
    let mut rest = Vec::new();
    f.read_dir(&mut |d| {
        rest.push(String::from_utf8(d.name.to_vec()).unwrap());
        true
    })
    .unwrap();
    assert_eq!(rest, ["7", "42"], "7 sorts after the position reached; 1 is gone");
}

#[test]
fn self_names_the_caller_and_leads_into_its_directory() {
    let e = env();
    assert_eq!(e.readlink("/proc/self").unwrap(), b"42");
    assert_eq!(e.readlink("/proc/mounts").unwrap(), b"self/mounts");
    assert!(e.text("/proc/self/status").contains("\nPid:\t42\n"));
    *e.fake.current.lock().unwrap() = Some(1);
    assert!(e.text("/proc/self/status").contains("\nPid:\t1\n"));
    // A kernel thread has no /proc/self.
    *e.fake.current.lock().unwrap() = None;
    assert_eq!(e.readlink("/proc/self"), Err(poly_vfs::Errno::ENOENT));
    assert_eq!(e.read("/proc/self/status"), Err(poly_vfs::Errno::ENOENT));
}

#[test]
fn process_directories_list_their_files() {
    let e = env();
    assert_eq!(
        names(&e.list("/proc/42")),
        [
            ".",
            "..",
            "stat",
            "statm",
            "status",
            "maps",
            "cmdline",
            "environ",
            "comm",
            "exe",
            "cwd",
            "root",
            "fd",
            "fdinfo",
            "mounts",
            "mountinfo",
            "ns",
            "uid_map",
            "gid_map",
            "setgroups",
            "task",
            "oom_score_adj",
            "oom_score",
            "clear_refs",
            "net",
            "cgroup"
        ]
    );
    assert_eq!(names(&e.list("/proc/42/fd")), [".", "..", "0", "1", "2", "5"]);
    assert_eq!(names(&e.list("/proc/1/fdinfo")), [".", "..", "0"]);
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/42/status", true).unwrap();
    assert_eq!((st.uid, st.gid, st.mode), (1001, 101, 0o100444));
    assert_eq!(st.size, 0);
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/42", true).unwrap();
    assert_eq!(st.mtime, Timespec::new(1_700_000_002, 500_000_000), "boot time plus the start");
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/42/fd/0", false).unwrap();
    assert_eq!(st.mode, 0o120500 | 0o400, "read-only descriptor: lr-x------");
}

#[test]
fn missing_things_are_enoent() {
    let e = env();
    use poly_vfs::Errno::ENOENT;
    for path in
        ["/proc/7", "/proc/7/status", "/proc/42/nope", "/proc/42/fd/3", "/proc/42/fd/05", "/proc/0", "/proc/042"]
    {
        assert_eq!(e.read(path).err(), Some(ENOENT), "{path}");
    }
    assert_eq!(e.read("/proc/42/fd/x").err(), Some(ENOENT));
    // A directory whose process ended.
    let dir = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/1", OpenFlags::RDONLY, 0).unwrap();
    *e.fake.pids.lock().unwrap() = std::vec![42];
    assert_eq!(dir.read_dir(&mut |_| true), Err(ENOENT));
}

#[test]
fn links_lead_to_files() {
    let e = env();
    assert_eq!(e.readlink("/proc/42/exe").unwrap(), EXE);
    assert_eq!(e.readlink("/proc/42/cwd").unwrap(), b"/tmp");
    assert_eq!(e.readlink("/proc/42/root").unwrap(), b"/");
    assert_eq!(e.readlink("/proc/42/fd/5").unwrap(), b"/tmp/data");
    // Followed, the link opens the file it names.
    assert_eq!(e.read("/proc/self/fd/5").unwrap(), b"payload");
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/self/cwd", true).unwrap();
    assert_eq!(st.kind(), Some(FileType::Directory));
}

#[test]
fn process_directories_name_their_process() {
    let e = env();
    let dir = |path: &[u8]| {
        let flags = OpenFlags::RDONLY | OpenFlags::DIRECTORY;
        let f = e.vfs.open(&e.ctx, &e.cred, At::Cwd, path, flags, 0).unwrap();
        process_dir(f.node().ino())
    };
    assert_eq!(dir(b"/proc/42"), Some(42));
    assert_eq!(dir(b"/proc/self"), Some(42), "the link leads to the caller's directory");
    assert_eq!(dir(b"/proc/1"), Some(1));
    assert_eq!(dir(b"/proc"), None);
    assert_eq!(dir(b"/proc/42/fd"), None);
    assert_eq!(dir(b"/proc/42/ns"), None);
}

#[test]
fn namespace_links_and_id_maps() {
    let e = env();
    assert_eq!(
        names(&e.list("/proc/42/ns")),
        [".", "..", "ipc", "mnt", "pid", "pid_for_children", "user", "uts", "cgroup", "time", "time_for_children"]
    );
    assert_eq!(e.readlink("/proc/42/ns/time_for_children").unwrap(), b"time:[108]");
    assert_eq!(e.readlink("/proc/42/ns/cgroup").unwrap(), b"cgroup:[107]");
    assert_eq!(e.readlink("/proc/42/ns/uts").unwrap(), b"uts:[106]");
    assert_eq!(e.readlink("/proc/42/ns/pid_for_children").unwrap(), b"pid:[103]");
    assert_eq!(e.readlink("/proc/1/ns/net").unwrap(), b"net:[202]");
    assert_eq!(e.readlink("/proc/42/ns/net"), Err(poly_vfs::Errno::ENOENT));
    // Followed, a link reaches the hidden file of its namespace: the same
    // inode from every process in that namespace.
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/42/ns/uts", true).unwrap();
    assert_eq!((st.kind(), st.mode & 0o777), (Some(FileType::Regular), 0o444));
    let f = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/self/ns/user", OpenFlags::RDONLY, 0).unwrap();
    assert_eq!(namespace_file(f.node().ino()), Some((105, 5)));
    let by_name = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/1/ns/user:[105]", true).unwrap();
    assert_eq!(by_name.ino, 105, "a namespace file's inode number is the namespace's");
    // An open namespace file pins its namespace, until it is closed.
    assert!(e.fake.pins.lock().unwrap().get(&(105, 5)).is_some_and(|&n| n > 0));
    let time = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/42/ns/time_for_children", OpenFlags::RDONLY, 0).unwrap();
    assert_eq!(namespace_file(time.node().ino()), Some((108, 8)), "the time namespace itself");
    drop(time);
    assert_eq!(e.fake.pins.lock().unwrap().get(&(108, 8)), Some(&0));
    let mut buf = [0u8; 8];
    assert_eq!(f.read(&mut buf), Err(poly_vfs::Errno::EINVAL));
    assert_eq!(e.read("/proc/42/ns/net:[999]"), Err(poly_vfs::Errno::ENOENT));
    assert_eq!(e.read("/proc/42/ns/uts:[105]"), Err(poly_vfs::Errno::ENOENT), "wrong type");
    let lst = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/42/ns/uts", false).unwrap();
    assert_eq!(lst.kind(), Some(FileType::Symlink));
    assert_eq!(namespace_file(lst.ino), None);
    // The user namespace files are read through the source, and written.
    assert_eq!(e.text("/proc/42/uid_map"), "         0         42          1\n");
    assert_eq!(e.text("/proc/self/setgroups"), "allow\n");
    let flags = OpenFlags::WRONLY | OpenFlags::TRUNC;
    let w = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/42/uid_map", flags, 0).unwrap();
    assert_eq!(w.write(b"0 1000 1\n"), Ok(9));
    assert_eq!(*e.fake.uid_map.lock().unwrap(), [(42, 0, b"0 1000 1\n".to_vec())]);
    let w = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/42/gid_map", OpenFlags::WRONLY, 0).unwrap();
    assert_eq!(w.write(b"0 1000 1\n"), Err(poly_vfs::Errno::EPERM));
    // So are the host and domain names.
    let w = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/sys/kernel/hostname", OpenFlags::WRONLY, 0).unwrap();
    assert_eq!(w.write(b"box\n"), Ok(4));
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/sys/kernel/domainname", true).unwrap();
    assert_eq!(st.mode & 0o777, 0o644);
    assert_eq!(*e.fake.names.lock().unwrap(), [(KernelName::Host, b"box\n".to_vec())]);
    // Other files stay read-only.
    let w = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/42/comm", OpenFlags::WRONLY, 0);
    assert_eq!(w.err(), Some(poly_vfs::Errno::EROFS));
}

#[test]
fn everything_is_read_only() {
    let e = env();
    use poly_vfs::Errno::EROFS;
    let w = |p: &str| e.vfs.open(&e.ctx, &e.cred, At::Cwd, p.as_bytes(), OpenFlags::WRONLY, 0).err();
    assert_eq!(w("/proc/meminfo"), Some(EROFS));
    assert_eq!(e.vfs.mkdir(&e.ctx, &e.cred, At::Cwd, b"/proc/x", 0o755), Err(EROFS));
    assert_eq!(e.vfs.unlink(&e.ctx, &e.cred, At::Cwd, b"/proc/meminfo"), Err(EROFS));
    let root = e.vfs.lookup(&e.ctx, &e.cred, At::Cwd, b"/proc", true).unwrap();
    let st = root.statfs().unwrap();
    assert_eq!(st.magic, poly_vfs::PROC_SUPER_MAGIC);
    assert_eq!(st.flags & poly_vfs::ST_RDONLY, poly_vfs::ST_RDONLY);
}

#[test]
fn stat_has_52_fields() {
    let e = env();
    let text = e.text("/proc/42/stat");
    assert!(text.starts_with("42 (a-very-long-pro) R 1 42 42 0 -1 "), "{text}");
    assert!(text.ends_with('\n'));
    let after = &text[text.rfind(')').unwrap() + 2..];
    let fields: Vec<&str> = after.split_whitespace().collect();
    assert_eq!(fields.len() + 2, 52, "{text}");
    // Field n is fields[n - 3].
    let f = |n: usize| fields[n - 3];
    assert_eq!((f(14), f(15)), ("7", "3"), "utime and stime in ticks");
    assert_eq!(f(18), "20");
    assert_eq!(f(20), "3", "threads");
    assert_eq!(f(22), "250", "start time in ticks");
    assert_eq!(f(23), (0x52_0000 - 0x50_0000 + 0x4000 + 0x2000 + 0x21000).to_string(), "vsize");
    assert_eq!(f(24), "10");
    assert_eq!((f(26), f(27)), ("4198400", "4206592"), "the program's executable mapping");
    assert_eq!(f(31), (1 << 9).to_string());
    assert_eq!(f(38), "17");
    assert_eq!((f(45), f(46)), ("4206592", "4210688"), "the program's data");
    assert_eq!(f(47), (0x50_0000).to_string());
    assert_eq!(f(52), "0");
}

#[test]
fn status_reports_the_process() {
    let e = env();
    let text = e.text("/proc/42/status");
    for line in [
        "Name:\ta-very-long-pro\n",
        "Umask:\t0022\n",
        "State:\tR (running)\n",
        "Tgid:\t42\n",
        "PPid:\t1\n",
        "Uid:\t1000\t1001\t1002\t1003\n",
        "Gid:\t100\t101\t102\t103\n",
        "FDSize:\t64\n",
        "VmRSS:\t      40 kB\n",
        "RssFile:\t      16 kB\n",
        "VmStk:\t     132 kB\n",
        "VmExe:\t       8 kB\n",
        "VmLib:\t       8 kB\n",
        "VmLck:\t     128 kB\n",
        "Threads:\t3\n",
        "SigQ:\t1/4096\n",
        "ShdPnd:\t0000000000000200\n",
        "SigBlk:\t0000000000000002\n",
        "SigIgn:\t0000000000001000\n",
        "SigCgt:\t0000000000010000\n",
        "CapEff:\t0000000000000000\n",
    ] {
        assert!(text.contains(line), "{line:?} in\n{text}");
    }
    // VmData: the private writable data mapping and the heap.
    assert!(text.contains(&std::format!("VmData:\t{:>8} kB\n", (0x1000 + 0x20000) / 1024)), "{text}");
    assert_eq!(e.text("/proc/1/status").lines().next(), Some("Name:\ta-very-long-pro"));
    assert_eq!(
        e.text("/proc/42/statm"),
        std::format!(
            "{} 10 4 2 0 {} 0\n",
            (0x4000 + 0x20000 + 0x2000 + 0x21000) / 4096,
            (0x1000 + 0x20000 + 0x21000) / 4096
        )
    );
}

#[test]
fn maps_lines_are_formatted_per_proc_pid_maps() {
    let e = env();
    let text = e.text("/proc/42/maps");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 6);
    assert!(lines[0].starts_with("00400000-00401000 r--p 00000000 00:01 77 "));
    assert!(lines[0].ends_with(" /bin/prog"));
    assert_eq!(lines[0].find("/bin/prog"), Some(format::MAPS_PATH_COLUMN));
    assert!(lines[1].starts_with("00401000-00403000 r-xp 00001000 00:01 77 "));
    assert!(lines[2].starts_with("00403000-00404000 rw-p 00003000 "));
    let heap = "00500000-00520000 rw-p 00000000 00:00 0";
    assert_eq!(lines[3], std::format!("{heap}{}[heap]", " ".repeat(format::MAPS_PATH_COLUMN - heap.len())));
    assert!(lines[4].starts_with("7f0000000000-7f0000002000 r-xp 00000000 08:02 5 "));
    assert!(lines[5].starts_with("7ffffffde000-7ffffffff000 rw-p 00000000 00:00 0 ") && lines[5].ends_with("[stack]"));
    // Anonymous memory has no name; a newline in a path is escaped.
    let anon = MapEntry { start: 0x1000, end: 0x2000, read: true, ..Default::default() };
    assert_eq!(format::maps(&[anon]), b"00001000-00002000 r--p 00000000 00:00 0\n");
    let odd = MapEntry { name: MapName::Path(b"/a\nb".to_vec()), end: 0x1000, ..Default::default() };
    assert!(std::str::from_utf8(&format::maps(&[odd])).unwrap().ends_with(" /a\\012b\n"));
}

#[test]
fn cmdline_environ_and_comm() {
    let e = env();
    assert_eq!(e.read("/proc/42/cmdline").unwrap(), b"/bin/prog\0-x\0");
    assert_eq!(e.read("/proc/42/environ").unwrap(), b"HOME=/\0");
    assert_eq!(e.text("/proc/42/comm"), "a-very-long-pro\n");
}

#[test]
fn fdinfo_shows_position_flags_mount_and_inode() {
    let e = env();
    assert_eq!(e.text("/proc/42/fdinfo/5"), "pos:\t50\nflags:\t02000002\nmnt_id:\t1\nino:\t105\n");
    assert_eq!(e.text("/proc/42/fdinfo/0"), "pos:\t0\nflags:\t02\nmnt_id:\t1\nino:\t100\n");
}

#[test]
fn mounts_and_mountinfo() {
    let e = env();
    assert_eq!(
        e.text("/proc/self/mounts"),
        "rootfs / tmpfs rw,relatime 0 0\nvirtio2 /my\\040disk ext2 ro,noexec,relatime 0 0\n"
    );
    assert_eq!(e.text("/proc/mounts"), e.text("/proc/42/mounts"));
    assert_eq!(
        e.text("/proc/42/mountinfo"),
        "1 1 0:1 / / rw,relatime - tmpfs rootfs rw\n3 1 0:3 / /my\\040disk ro,noexec,relatime - ext2 virtio2 ro\n"
    );
}

/// The spec sheet of proc_mountinfo, "Escaping": the source field escapes
/// `#` too, the paths do not; a backslash is always escaped.
#[test]
fn mount_fields_are_escaped_and_the_source_escapes_hash() {
    let line = |mount_point: &str, root: &str, source: &str| {
        let m = MountEntry {
            id: 7,
            parent: 1,
            dev: (0, 9),
            root: root.as_bytes().to_vec(),
            mount_point: mount_point.as_bytes().to_vec(),
            source: source.as_bytes().to_vec(),
            fstype: String::from("tmpfs"),
            ..MountEntry::default()
        };
        let info = String::from_utf8(format::mountinfo(core::slice::from_ref(&m))).unwrap();
        let old = String::from_utf8(format::mounts(&[m])).unwrap();
        (info, old)
    };
    for (source, shown) in [
        ("dev#1", r"dev\0431"),
        ("#tag", r"\043tag"),
        ("tag#", r"tag\043"),
        ("#", r"\043"),
        ("a##b", r"a\043\043b"),
        ("# a\tb", r"\043\040a\011b"),
        (r"s\043t", r"s\134043t"),
        ("host:/ex port", r"host:/ex\040port"),
        ("p%20:q\n", r"p%20:q\012"),
    ] {
        let (info, old) = line("/m", "/", source);
        assert_eq!(info, std::format!("7 1 0:9 / /m rw,relatime - tmpfs {shown} rw\n"), "{source:?}");
        assert_eq!(old, std::format!("{shown} /m tmpfs rw,relatime 0 0\n"), "{source:?}");
    }
    let (info, old) = line(r"/t/dir#1 x/lit\040y", "/sub#dir/in ner", "plain");
    let point = r"/t/dir#1\040x/lit\134040y";
    assert_eq!(info, std::format!("7 1 0:9 /sub#dir/in\\040ner {point} rw,relatime - tmpfs plain rw\n"));
    assert_eq!(old, std::format!("plain {point} tmpfs rw,relatime 0 0\n"));
}

#[test]
fn system_files() {
    let e = env();
    assert_eq!(e.text("/proc/uptime"), "12.34 10.00\n");
    assert_eq!(e.text("/proc/loadavg"), "1.00 0.50 0.03 1/12 42\n");
    assert_eq!(e.text("/proc/version"), "Linux version 6.1.0-poly (poly@poly) #1 Poly\n");
    assert_eq!(e.text("/proc/filesystems"), "nodev\ttmpfs\n\text2\nnodev\tproc\n");
    let stat = e.text("/proc/stat");
    assert!(stat.starts_with("cpu 100 0 50 1000 0 0 0 0 0 0\ncpu0 100 0 50 1000 0 0 0 0 0 0\n"), "{stat}");
    for l in ["intr 5000\n", "ctxt 700\n", "btime 1700000000\n", "processes 41\n", "procs_running 1\n"] {
        assert!(stat.contains(l), "{l}");
    }
    let mem = e.text("/proc/meminfo");
    assert!(
        mem.starts_with("MemTotal:         524288 kB\nMemFree:          409600 kB\nMemAvailable:     460800 kB\n"),
        "{mem}"
    );
    assert!(mem.contains("\nSwapTotal:             0 kB\n"));
    assert!(mem.lines().all(|l| l.ends_with(" kB") && l.len() == 27), "{mem}");
}

#[test]
fn cpuinfo_names_the_cpu_and_its_flags() {
    let e = env();
    let text = e.text("/proc/cpuinfo");
    for line in [
        "processor\t: 0\n",
        "vendor_id\t: GenuineIntel\n",
        "cpu family\t: 6\n",
        "model\t\t: 85\n",
        "model name\t: Test CPU @ 2.00GHz\n",
        "stepping\t: 7\n",
        "cpu MHz\t\t: 2000.123\n",
        "flags\t\t: fpu sse sse2 lm sse4_1 sse4_2 aes avx2\n",
        "bogomips\t: 4000.24\n",
        "address sizes\t: 40 bits physical, 48 bits virtual\n",
    ] {
        assert!(text.contains(line), "{line:?} in\n{text}");
    }
    assert!(text.ends_with("\n\n"));
}

#[test]
fn sys_kernel_files() {
    let e = env();
    assert_eq!(e.text("/proc/sys/kernel/ostype"), "Linux\n");
    assert_eq!(e.text("/proc/sys/kernel/osrelease"), "6.1.0-poly\n");
    assert_eq!(e.text("/proc/sys/kernel/version"), "#1 Poly\n");
    assert_eq!(e.text("/proc/sys/kernel/hostname"), "poly\n");
    assert_eq!(e.text("/proc/sys/kernel/domainname"), "(none)\n");
    assert_eq!(e.text("/proc/sys/kernel/pid_max"), "32768\n");
    assert_eq!(e.text("/proc/sys/fs/nr_open"), "1048576\n");
    // The values are the region map's: nothing is mapped below 64 KiB, and
    // a process has 65530 regions at most.
    assert_eq!(e.text("/proc/sys/vm/mmap_min_addr"), "65536\n");
    assert_eq!(e.text("/proc/sys/vm/max_map_count"), "65530\n");
    assert_eq!(names(&e.list("/proc/sys/vm")), [".", "..", "mmap_min_addr", "max_map_count"]);
    assert_eq!(e.text("/proc/sys/kernel/cap_last_cap"), "40\n");
    assert_eq!(e.text("/proc/sys/fs/inotify/max_user_watches"), "65536\n");
    assert_eq!(e.text("/proc/sys/fs/inotify/max_user_instances"), "128\n");
    assert_eq!(e.text("/proc/sys/fs/inotify/max_queued_events"), "16384\n");
    assert_eq!(e.text("/proc/sys/kernel/random/poolsize"), "4096\n");
    assert_eq!(e.text("/proc/sys/kernel/random/entropy_avail"), "256\n");
    assert_eq!(e.text("/proc/sys/kernel/random/boot_id"), "00010203-0405-4607-8809-0a0b0c0d0e0f\n");
    assert_eq!(e.text("/proc/sys/kernel/random/uuid"), "ffffffff-ffff-4fff-bfff-ffffffffffff\n");
    assert_eq!(names(&e.list("/proc/sys")), [".", "..", "kernel", "fs", "vm"]);
    // `..` climbs back to /proc and then out of the mount.
    assert_eq!(e.text("/proc/sys/kernel/../../uptime"), "12.34 10.00\n");
    let mut ctx = e.ctx.clone();
    e.vfs.chdir(&mut ctx, &e.cred, At::Cwd, b"/proc/sys/kernel/random").unwrap();
    assert_eq!(e.vfs.getcwd(&ctx).unwrap(), b"/proc/sys/kernel/random");
    e.vfs.chdir(&mut ctx, &e.cred, At::Cwd, b"/proc/42/fd").unwrap();
    assert_eq!(e.vfs.getcwd(&ctx).unwrap(), b"/proc/42/fd");
}

#[test]
fn reads_at_offsets() {
    let e = env();
    let f = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/version", OpenFlags::RDONLY, 0).unwrap();
    let mut buf = [0u8; 7];
    assert_eq!(f.read_at(6, &mut buf), Ok(7));
    assert_eq!(&buf, b"version");
    assert_eq!(f.read_at(10_000, &mut buf), Ok(0));
    assert_eq!(f.seek(0, poly_vfs::Whence::End), Ok(0), "size 0: SEEK_END is the start");
}

#[test]
fn inode_numbers_are_distinct() {
    let e = env();
    let mut seen = std::collections::BTreeSet::new();
    for dir in ["/proc", "/proc/42", "/proc/1", "/proc/42/fd", "/proc/42/fdinfo", "/proc/sys/kernel/random"] {
        let f = e.vfs.open(&e.ctx, &e.cred, At::Cwd, dir.as_bytes(), OpenFlags::RDONLY, 0).unwrap();
        f.read_dir(&mut |d| {
            if d.name != b"." && d.name != b".." {
                assert!(seen.insert(d.ino), "{dir}/{}", String::from_utf8_lossy(d.name));
                let path = std::format!("{dir}/{}", String::from_utf8_lossy(d.name));
                let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, path.as_bytes(), false).unwrap();
                assert_eq!(st.ino, d.ino, "{path}");
            }
            true
        })
        .unwrap();
    }
}

#[test]
fn uuid_sets_version_and_variant() {
    assert_eq!(format::uuid([0; 16]), b"00000000-0000-4000-8000-000000000000\n");
}

#[test]
fn flag_names_follow_the_register_order() {
    let f = CpuFeatures { leaf1_ecx: 1 | (1 << 30), leaf7_ebx: 1 << 18, ext1_ecx: 1, ..Default::default() };
    assert_eq!(cpuflags::flag_names(&f), ["sse3", "rdrand", "lahf_lm", "rdseed"]);
    assert!(cpuflags::flag_names(&CpuFeatures::default()).is_empty());
}

#[test]
fn a_static_tree_serves_sysfs() {
    let mut b = StaticFsBuilder::new("sysfs", poly_vfs::SYSFS_MAGIC, Timespec::new(5, 0));
    b.text("devices/system/cpu/online", "0\n")
        .text("devices/system/cpu/possible", "0\n")
        .text("devices/virtual/mem/null/dev", "1:3\n")
        .link("dev/char/1:3", "../../devices/virtual/mem/null")
        .file("kernel/counter", {
            let n = std::sync::atomic::AtomicU32::new(0);
            move || std::format!("{}\n", n.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).into_bytes()
        });
    b.dir("block");
    let fs = b.build();
    let e = env();
    e.vfs.mount(&e.ctx, &e.cred, At::Cwd, b"/sys", fs, MountFlags::default()).unwrap();
    assert_eq!(e.text("/sys/devices/system/cpu/online"), "0\n");
    assert_eq!(e.readlink("/sys/dev/char/1:3").unwrap(), b"../../devices/virtual/mem/null");
    assert_eq!(e.text("/sys/dev/char/1:3/dev"), "1:3\n");
    // Every read call makes the contents again: the second call (which
    // finds the end) counted too.
    assert_eq!(e.text("/sys/kernel/counter"), "0\n");
    assert_eq!(e.text("/sys/kernel/counter"), "2\n");
    assert_eq!(names(&e.list("/sys")), [".", "..", "devices", "dev", "kernel", "block"]);
    assert_eq!(names(&e.list("/sys/devices/system/cpu")), [".", "..", "online", "possible"]);
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/sys/devices/system/cpu/online", true).unwrap();
    assert_eq!((st.mode, st.size), (0o100444, 4096));
    let w = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/sys/devices/system/cpu/online", OpenFlags::WRONLY, 0);
    assert_eq!(w.err(), Some(poly_vfs::Errno::EROFS));
    let root = e.vfs.lookup(&e.ctx, &e.cred, At::Cwd, b"/sys", true).unwrap();
    assert_eq!(root.statfs().unwrap().magic, poly_vfs::SYSFS_MAGIC);
    let mut ctx = e.ctx.clone();
    e.vfs.chdir(&mut ctx, &e.cred, At::Cwd, b"/sys/devices/virtual/mem").unwrap();
    assert_eq!(e.vfs.getcwd(&ctx).unwrap(), b"/sys/devices/virtual/mem");
}

#[test]
fn task_lists_threads_with_their_own_names() {
    let e = env();
    assert_eq!(names(&e.list("/proc/42/task")), [".", "..", "42", "43"]);
    assert_eq!(names(&e.list("/proc/42/task/43")), [".", "..", "comm", "stat", "status"]);
    assert_eq!(e.text("/proc/42/task/43/comm"), "worker\n");
    assert_eq!(e.text("/proc/42/task/42/comm"), "a-very-long-pro\n", "the process's comm, 15 bytes");
    assert_eq!(e.read("/proc/42/task/44/comm"), Err(poly_vfs::Errno::ENOENT));
    assert_eq!(e.read("/proc/1/task/43/comm"), Err(poly_vfs::Errno::ENOENT));
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/42/task/43", true).unwrap();
    assert_eq!(st.mode, 0o040555);
}

#[test]
fn task_directory_links_count_the_threads() {
    // 2 plus one per thread: Chromium's single-thread check reads 3 for a
    // process with one thread (docs/chromium-linux-gaps.md, A0).
    let e = env();
    let nlink = |p: &str| e.vfs.stat(&e.ctx, &e.cred, At::Cwd, p.as_bytes(), true).unwrap().nlink;
    assert_eq!(nlink("/proc/1/task"), 3);
    assert_eq!(nlink("/proc/42/task"), 4);
    assert_eq!(nlink("/proc/self/task/"), 4);
    assert_eq!(nlink("/proc/42"), 2);
    assert_eq!(nlink("/proc/42/task/43"), 2);
    assert_eq!(nlink("/proc/42/status"), 1);
}

#[test]
fn task_status_and_stat_are_the_threads() {
    let e = env();
    let status = e.text("/proc/42/task/43/status");
    assert!(status.starts_with("Name:\tworker\n"), "{status}");
    assert!(status.contains("\nTgid:\t42\n") && status.contains("\nPid:\t43\n"), "{status}");
    assert!(status.contains("\nNStgid:\t42\nNSpid:\t43\n"), "{status}");
    let leader = e.text("/proc/42/task/42/status");
    assert!(leader.starts_with("Name:\ta-very-long-pro\n") && leader.contains("\nPid:\t42\n"), "{leader}");
    let stat = e.text("/proc/42/task/43/stat");
    assert!(stat.starts_with("43 (worker) R 1 42 42 "), "{stat}");
    assert_eq!(stat.split_whitespace().count(), 52);
    assert_eq!(e.read("/proc/42/task/44/status"), Err(poly_vfs::Errno::ENOENT));
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/42/task/43/status", true).unwrap();
    assert_eq!(st.mode, 0o100444);
}

#[test]
fn oom_score_adj_is_written_through_creat() {
    let e = env();
    use poly_vfs::Errno::{EACCES, EINVAL};
    assert_eq!(e.text("/proc/42/oom_score_adj"), "0\n");
    assert_eq!(e.text("/proc/42/oom_score"), "0\n");
    // creat(2) is O_CREAT | O_WRONLY | O_TRUNC: the existing file opens.
    let creat = OpenFlags::WRONLY | OpenFlags::CREAT | OpenFlags::TRUNC;
    let w = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/42/oom_score_adj", creat, 0o644).unwrap();
    assert_eq!(w.write(b"300"), Ok(3));
    assert_eq!(e.text("/proc/42/oom_score_adj"), "300\n");
    assert_eq!(e.text("/proc/42/oom_score"), "300\n");
    assert_eq!(e.text("/proc/1/oom_score_adj"), "0\n", "per process");
    let w = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/self/oom_score_adj", OpenFlags::WRONLY, 0).unwrap();
    assert_eq!(w.write(b" -200\n"), Ok(6));
    assert_eq!(e.text("/proc/42/oom_score_adj"), "-200\n");
    assert_eq!(e.text("/proc/42/oom_score"), "0\n");
    for bad in [&b"1001"[..], b"-1001", b"abc", b"1 2"] {
        assert_eq!(w.write(bad), Err(EINVAL), "{bad:?}");
    }
    assert_eq!(w.write(b"-1000"), Err(EACCES), "the source refuses");
    assert_eq!(e.text("/proc/42/oom_score_adj"), "-200\n");
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/42/oom_score_adj", true).unwrap();
    assert_eq!((st.mode, st.uid), (0o100644, 1001));
}

#[test]
fn clear_refs_takes_one_to_five() {
    let e = env();
    let w = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/42/clear_refs", OpenFlags::WRONLY, 0).unwrap();
    for v in [&b"1"[..], b"4", b"5\n"] {
        assert_eq!(w.write(v), Ok(v.len()));
    }
    for bad in [&b"0"[..], b"6", b"x"] {
        assert_eq!(w.write(bad), Err(poly_vfs::Errno::EINVAL));
    }
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/42/clear_refs", true).unwrap();
    assert_eq!(st.mode, 0o100200);
}

#[test]
fn a_file_read_in_pieces_continues_in_what_its_first_read_made() {
    let e = env();
    let whole = e.text("/proc/42/stat");
    let f = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/42/stat", OpenFlags::RDONLY, 0).unwrap();
    let mut first = [0u8; 5];
    assert_eq!(f.read(&mut first), Ok(5));
    // The process goes; the rest still comes from the first read's contents.
    *e.fake.pids.lock().unwrap() = std::vec![1];
    let mut rest = std::vec![0u8; 4096];
    let n = f.read(&mut rest).unwrap();
    assert_eq!([&first[..], &rest[..n]].concat(), whole.as_bytes());
    // A read from the start makes the file again: gone now.
    let g = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/1/stat", OpenFlags::RDONLY, 0).unwrap();
    assert!(g.read(&mut rest).unwrap() > 0);
    assert_eq!(e.read("/proc/42/stat"), Err(poly_vfs::Errno::ENOENT));
}

#[test]
fn a_directory_of_a_process_that_ended_stays_pinnable() {
    // Chromium's sandbox: the root becomes /proc/<helper>/fdinfo and the
    // helper exits; copying the context must not fail, lookups say ENOENT.
    let e = env();
    let mut ctx = e.ctx.clone();
    e.vfs.chdir(&mut ctx, &e.cred, At::Cwd, b"/proc/42/fdinfo").unwrap();
    *e.fake.pids.lock().unwrap() = std::vec![1];
    let copy = ctx.clone();
    let r = e.vfs.stat(&copy, &e.cred, At::Cwd, b"5", true);
    assert_eq!(r.err(), Some(poly_vfs::Errno::ENOENT));
    let r = e.vfs.stat(&copy, &e.cred, At::Cwd, b".", true);
    assert_eq!(r.err(), Some(poly_vfs::Errno::ENOENT));
}

#[test]
fn descriptor_links_lead_to_the_open_file_whatever_the_root() {
    let e = env();
    let create = OpenFlags::RDWR | OpenFlags::CREAT;
    let f = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/data", create, 0o644).unwrap();
    assert_eq!(f.write(b"hello"), Ok(5));
    *e.fake.fd5.lock().unwrap() = Some(f.clone());
    // A root where the file's path means nothing: /proc itself.
    let mut ctx = e.ctx.clone();
    e.vfs.chroot(&mut ctx, &e.cred, At::Cwd, b"/proc").unwrap();
    let st = e.vfs.stat(&ctx, &e.cred, At::Cwd, b"/42/fd/5", true).unwrap();
    assert_eq!(st.size, 5);
    let g = e.vfs.open(&ctx, &e.cred, At::Cwd, b"/42/fd/5", OpenFlags::RDONLY, 0).unwrap();
    let mut buf = [0u8; 8];
    assert_eq!(g.read(&mut buf), Ok(5));
    assert_eq!(&buf[..5], b"hello");
    // Not followed: the link itself; others (no target) by their text.
    let st = e.vfs.stat(&ctx, &e.cred, At::Cwd, b"/42/fd/5", false).unwrap();
    assert_eq!(st.mode & 0o170000, 0o120000);
    assert!(e.vfs.stat(&ctx, &e.cred, At::Cwd, b"/42/fd/0", true).is_err());
}

/// A pipe's descriptor link opens as another end of the same pipe, as on
/// Linux (proc_pid_fd(5)): bash's process substitution, `exec > >(cat)`,
/// opens `/dev/fd/63`, the write end of a pipe to `cat`, with `O_WRONLY |
/// O_CREAT | O_TRUNC` (Google Chrome's launch script does that; it failed
/// with `EROFS`, the link's text `pipe:[<ino>]` naming nothing in /proc).
#[test]
fn a_pipes_descriptor_link_opens_the_same_pipe() {
    use poly_vfs::pipe::Pipe;
    let e = env();
    let (r, w) = Pipe::pair(false);
    let node = e.vfs.pipe_node(r.pipe(), 0o600, &e.cred).unwrap();
    let read = Arc::new(poly_vfs::OpenFile::on_object(node.clone(), Arc::new(r), OpenFlags::RDONLY));
    let write = Arc::new(poly_vfs::OpenFile::on_object(node, Arc::new(w), OpenFlags::WRONLY));
    *e.fake.fd5.lock().unwrap() = Some(write.clone());
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/42/fd/5", true).unwrap();
    assert_eq!(st.kind(), Some(FileType::Fifo));
    let flags = OpenFlags::WRONLY | OpenFlags::CREAT | OpenFlags::TRUNC;
    let again = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/42/fd/5", flags, 0o666).unwrap();
    assert_eq!(again.kind(), FileType::Fifo);
    assert_eq!(again.write(b"to cat"), Ok(6));
    let mut buf = [0u8; 16];
    assert_eq!(read.read(&mut buf), Ok(6));
    assert_eq!(&buf[..6], b"to cat");
    // Its read side too; the pipe ends only when every write end is gone.
    let reader = e.vfs.open(&e.ctx, &e.cred, At::Cwd, b"/proc/42/fd/5", OpenFlags::RDONLY, 0).unwrap();
    assert_eq!(write.write(b"x"), Ok(1));
    assert_eq!(reader.read(&mut buf), Ok(1));
    drop((write, again));
    *e.fake.fd5.lock().unwrap() = None;
    assert_eq!(read.read(&mut buf), Ok(0), "end of file with no write end left");
}

/// `/proc/net` leads to the caller's `net` directory, whose files the
/// source makes for the process named (ADR 0178).
#[test]
fn net_is_the_callers_network_namespace() {
    let e = env();
    assert_eq!(e.readlink("/proc/net").unwrap(), b"self/net");
    assert_eq!(names(&e.list("/proc/42/net")), [".", "..", "dev", "route"]);
    assert_eq!(e.text("/proc/net/dev"), "Dev of 42\n");
    assert_eq!(e.text("/proc/self/net/route"), "Route of 42\n");
    assert_eq!(e.text("/proc/1/net/dev"), "Dev of 1\n");
    assert_eq!(e.read("/proc/42/net/arp").err(), Some(poly_vfs::Errno::ENOENT));
    assert_eq!(e.read("/proc/7/net/dev").err(), Some(poly_vfs::Errno::ENOENT));
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/42/net/dev", true).unwrap();
    assert_eq!((st.kind(), st.mode & 0o777), (Some(FileType::Regular), 0o444));
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/42/net", true).unwrap();
    assert_eq!((st.kind(), st.mode & 0o777), (Some(FileType::Directory), 0o555));
    let w = |p: &str| e.vfs.open(&e.ctx, &e.cred, At::Cwd, p.as_bytes(), OpenFlags::WRONLY, 0).err();
    assert_eq!(w("/proc/42/net/dev"), Some(poly_vfs::Errno::EROFS));
}

/// The System V listings and the IPC settings come from the source (the
/// reader's IPC namespace); the settings take writes.
#[test]
fn ipc_listings_and_settings() {
    let e = env();
    assert_eq!(names(&e.list("/proc/sysvipc")), [".", "..", "msg", "shm", "sem"]);
    assert_eq!(e.text("/proc/sysvipc/msg"), "SysvMsg\n");
    assert_eq!(e.text("/proc/sysvipc/shm"), "SysvShm\n");
    assert_eq!(e.text("/proc/sysvipc/sem"), "SysvSem\n");
    assert_eq!(e.text("/proc/sys/kernel/msgmni"), "Msgmni\n");
    assert_eq!(e.text("/proc/sys/kernel/sem"), "Sem\n");
    assert_eq!(
        names(&e.list("/proc/sys/fs/mqueue")),
        [".", "..", "queues_max", "msg_max", "msgsize_max", "msg_default", "msgsize_default"]
    );
    let write = |path: &str, data: &[u8]| {
        let f = e.vfs.open(&e.ctx, &e.cred, At::Cwd, path.as_bytes(), OpenFlags::WRONLY | OpenFlags::TRUNC, 0)?;
        f.write(data)
    };
    assert_eq!(write("/proc/sys/kernel/msgmni", b"77"), Ok(2));
    assert_eq!(e.text("/proc/sys/kernel/msgmni"), "77");
    assert_eq!(write("/proc/sys/fs/mqueue/msg_max", b"11\n"), Ok(3));
    assert_eq!(e.text("/proc/sys/fs/mqueue/msg_max"), "11\n");
    assert_eq!(write("/proc/sys/kernel/shmmni", b"abc"), Err(poly_vfs::Errno::EINVAL));
    assert_eq!(write("/proc/sysvipc/msg", b"1").err(), Some(poly_vfs::Errno::EROFS));
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/sys/kernel/msgmni", true).unwrap();
    assert_eq!(st.mode & 0o777, 0o644);
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/sysvipc/msg", true).unwrap();
    assert_eq!(st.mode & 0o777, 0o444);
}

#[test]
fn a_process_sleeps_only_while_every_thread_waits() {
    use std::vec;
    let of = |ended, stopped, runs: Vec<bool>| ProcState::of(ended, stopped, runs.into_iter());
    // Every thread blocked: S.
    assert_eq!(of(false, false, vec![false]), ProcState::Sleeping);
    assert_eq!(of(false, false, vec![false, false]), ProcState::Sleeping);
    // One thread on a CPU or waiting for one (woken, or on its way back
    // from a system call, not yet in the next one): R, not S.
    assert_eq!(of(false, false, vec![true]), ProcState::Running);
    assert_eq!(of(false, false, vec![false, true]), ProcState::Running);
    // No live thread to look at (a process the kernel's own thread works for).
    assert_eq!(of(false, false, vec![]), ProcState::Sleeping);
    // Stopped and ended come first, whatever the threads do.
    assert_eq!(of(false, true, vec![true]), ProcState::Stopped);
    assert_eq!(of(true, true, vec![true]), ProcState::Zombie);
    assert_eq!(of(true, false, vec![false]), ProcState::Zombie);
    assert_eq!((ProcState::Running.letter(), ProcState::Sleeping.letter()), ('R', 'S'));
}

#[test]
fn proc_pid_cgroup_reports_unified_v2_path() {
    let e = env();
    assert_eq!(e.text("/proc/42/cgroup"), "0::/\n");
    let st = e.vfs.stat(&e.ctx, &e.cred, At::Cwd, b"/proc/42/cgroup", true).unwrap();
    assert_eq!(st.mode & 0o777, 0o444);
    assert_eq!(format::cgroup("/user.slice/session-1.scope"), b"0::/user.slice/session-1.scope\n");
    assert_eq!(format::cgroup(""), b"0::/\n");
}
