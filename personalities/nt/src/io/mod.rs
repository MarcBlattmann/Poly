//! NT file I/O (ADR 0067): file and device objects over the VFS, drive
//! letters, case-insensitive lookup, share modes, byte-range locks, and
//! IRP-style asynchronous I/O.
//!
//! # Objects and names
//!
//! Each volume is a device object `\Device\HarddiskVolume<N>` in the object
//! manager (ADR 0185: Windows' name for a disk volume, the system volume
//! `C:` the lowest number), created with a parse procedure (ADR 0030's
//! [`ParseHook`]): a lookup that reaches it hands the rest of the path to
//! [`create::CreateHook`], which walks the VFS below the volume's root
//! directory ([`walk`], case-insensitive and case-preserving) and makes a
//! *file object*. Drive letters are symbolic links in `\??`:
//!
//! | Name | Target | VFS directory |
//! |---|---|---|
//! | `\??\C:` | `\Device\HarddiskVolume1` | [`SYSTEM_ROOT`] (`/nt/c`), the NT system root |
//! | `\??\Z:` | `\Device\HarddiskVolume2` | `/`, the whole host-visible VFS |
//! | (none) | `\Device\HarddiskVolume3`... | every other VFS mount, by mount point |
//! | (none) | `\Device\PolyPipe` | Poly's loopback byte pipes (below) |
//! | (none) | `\Device\PolyConsole` | the consoles ([`crate::console`], ADR 0080) |
//! | (none) | `\Device\Afd` | sockets ([`crate::afd`], ADR 0095) |
//!
//! So `\??\C:\Windows\win.ini` reaches `\Device\HarddiskVolume1` through the link
//! and becomes `/nt/c/Windows/win.ini` (in whatever case it has on disk).
//! The table of mounts is taken when the NT personality first starts;
//! later mounts appear below `Z:` but get no device of their own (a later
//! milestone can watch the mount table). A file object is itself a parse
//! object, so an open relative to a directory handle (`RootDirectory`)
//! continues from that directory.
//!
//! # State
//!
//! [`IoState`] lives in [`crate::NtSystem`] behind the NT lock: the volumes,
//! each file object's [`FileRecord`] (keyed by the object's cookie), each
//! open node's share access and delete-pending state ([`NodeState`]), the
//! byte-range locks ([`locks`]), the pipes, and the I/O request packets
//! ([`irp`]). A file object's last reference going (`NtSystem::reap`) is its
//! cleanup *and* close: its share access and locks go, delete-on-close
//! happens, and its pending requests are cancelled. Poly does not separate
//! the two the way `IRP_MJ_CLEANUP` and `IRP_MJ_CLOSE` do, so a section
//! mapping a file keeps its share access until the section goes (to be
//! confirmed by the spec agent).
//!
//! # `\Device\PolyPipe`
//!
//! A stand-in for named pipes until they exist: `\Device\PolyPipe\<name>`
//! opens (creating on first open) a byte stream every opener of the name
//! shares. A write appends and completes waiting reads; a read takes what
//! is there or waits, which is what the asynchronous-I/O and cancellation
//! tests need from a "slow device". It is Poly's own device, not a Windows
//! interface. Once a stream has had an open with write access and the last
//! of them closes, a read of an empty stream fails with
//! `STATUS_PIPE_BROKEN` and so do the reads waiting then (ADR 0093:
//! `kernelbase`'s anonymous pipes are such streams, and Learn's `ReadFile`
//! fails with `ERROR_BROKEN_PIPE` once "the write handle has been
//! closed").

pub mod consts;
pub mod create;
pub mod dir;
pub mod fileinfo;
pub mod info;
pub mod iocp;
pub mod irp;
pub mod locks;
pub mod names;
pub mod notify;
pub mod npfs;
pub mod npservices;
pub mod services;
pub mod share;
pub mod streams;
pub mod volume;
pub mod walk;

#[cfg(test)]
mod tests;

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use consts::*;
use core::result::Result;
use info::{Facts, NT_XATTR, Stored};
pub use irp::{Completion, Irp, IrpOp, IrpState, Work, WorkOp};
use locks::LockTable;
use poly_ntobj::name::wide;
use poly_ntobj::status::*;
use poly_ntobj::{
    Caller, NewObject, NoParse, NtStatus, OBJ_CASE_INSENSITIVE, OBJ_KERNEL_HANDLE, OBJ_PERMANENT, ObjectAttributes,
    ObjectId, ObjectManager, ObjectType, ProcessId, ThreadRef,
};
use poly_vfs::{At, Cred, Errno, FileType, FsContext, NodeRef, OpenFile, Vfs};
use share::{ShareAccess, ShareRequest};

/// The VFS directory of the NT system root, `C:`.
pub const SYSTEM_ROOT: &[u8] = b"/nt/c";

/// File and device object cookies start here, far from the keys the
/// kernel's minimal file objects of ADR 0063 use.
const COOKIE_BASE: u64 = 1 << 40;

/// The VFS as the NT personality uses it: one context (root at `/`) and one
/// set of credentials (root) for every NT process until NT processes have
/// tokens (single user, Phase 5).
#[derive(Debug)]
pub struct VfsRoot {
    pub vfs: &'static Vfs,
    pub ctx: FsContext,
    pub cred: Cred,
    /// Case-folded indexes of the directories looked up last
    /// ([`walk::FoldCache`], ADR 0091).
    pub fold: core::cell::RefCell<walk::FoldCache>,
}

impl VfsRoot {
    pub fn new(vfs: &'static Vfs, ctx: FsContext, cred: Cred) -> VfsRoot {
        VfsRoot { vfs, ctx, cred, fold: core::cell::RefCell::default() }
    }
}

/// A file as the share-access, delete and lock tables name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeKey {
    pub dev: u64,
    pub ino: u64,
}

impl NodeKey {
    pub fn of(node: &NodeRef) -> Result<NodeKey, NtStatus> {
        let dev = node.mount().dev();
        Ok(NodeKey { dev: (u64::from(dev.major) << 32) | u64::from(dev.minor), ino: node.ino() })
    }
}

/// A volume to create: its device name, its root directory in the VFS and
/// its drive letter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeConfig {
    pub device: String,
    pub path: Vec<u8>,
    pub letter: Option<char>,
    pub label: String,
}

/// One volume device.
#[derive(Debug)]
pub struct Volume {
    /// `HarddiskVolume<N>` ([`harddisk_volume`]).
    pub device: Vec<u16>,
    pub root: NodeRef,
    pub path: Vec<u8>,
    pub label: Vec<u16>,
    pub letter: Option<char>,
    pub serial: u32,
}

/// What a device object is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Volume(usize),
    Pipe,
    /// `\Device\PolyConsole` (ADR 0080, [`crate::console`]).
    Console,
    /// `\Device\Afd`, the sockets of `ws2_32` (ADR 0095, [`crate::afd`]).
    Afd,
    /// `\Device\NamedPipe`, reached as `\??\pipe` ([`npfs`], ADR 0169).
    NamedPipe,
    /// `\Device\Null`, reached as `\??\NUL` (the reserved name `NUL`).
    Null,
    /// `\Device\PolyAudio`, the audio server's streams (ADR 0244, [`crate::audio`]).
    Audio,
}

/// The null device's name in the object namespace.
pub const NULL_DEVICE: &str = "\\Device\\Null";

/// A file object's target on a volume.
#[derive(Debug)]
pub struct DiskFile {
    pub volume: usize,
    pub node: NodeRef,
    pub key: NodeKey,
    /// The VFS open file (`None` for nothing but a symbolic link itself).
    pub open: Option<Arc<OpenFile>>,
    /// The path below the volume root (`FileNameInformation`).
    pub path: Vec<u16>,
    /// The directory and name it was opened by (for rename and delete).
    pub parent: Option<NodeRef>,
    pub name: Vec<u8>,
    /// The named stream this file object is open on (ADR 0223): then `node`
    /// is the stream's backing file and `parent`/`name` its place in the
    /// file's stream directory.
    pub stream: Option<Vec<u16>>,
}

/// What a file object is open on.
#[derive(Debug)]
pub enum Target {
    Disk(DiskFile),
    /// A `\Device\PolyPipe` stream, by its upcased name.
    Pipe(Vec<u16>),
    /// A console handle (ADR 0080).
    Console(crate::console::ConsoleTarget),
    /// An open file of Poly's own a process was started with (a
    /// redirected standard handle, ADR 0080): read and written as it is.
    Host(Arc<OpenFile>),
    /// A socket endpoint on `\Device\Afd` (ADR 0095).
    Socket(crate::afd::Endpoint),
    /// One end of a named pipe instance (ADR 0169).
    NamedPipe(npfs::NpEnd),
    /// The root of the named pipe device (`\??\pipe\`), opened for
    /// `FSCTL_PIPE_WAIT`.
    PipeRoot,
    /// The named pipe device itself (`\Device\NamedPipe` without a final
    /// backslash): the same uses as the root, but it has no file name.
    PipeDevice,
    /// The null device (`NUL`): what is written is dropped, a read is at the
    /// end of the file.
    Null,
    /// A volume opened as a device (`\\.\C:`, [`volume`]), by its index.
    Volume(usize),
    /// A stream of `\Device\PolyAudio` (ADR 0244).
    Audio(crate::audio::AudioEnd),
}

/// The kernel's data for one file object.
#[derive(Debug)]
pub struct FileRecord {
    pub object: ObjectId,
    pub target: Target,
    pub kind: FileType,
    /// The access the open asked for, generic rights mapped.
    pub access: u32,
    pub share: ShareRequest,
    /// The create options (`FILE_SYNCHRONOUS_IO_*`, `FILE_DELETE_ON_CLOSE`,
    /// ...).
    pub options: u32,
    /// `CurrentByteOffset`, used by synchronous file objects.
    pub position: u64,
    pub delete_on_close: bool,
    /// The last handle closed (cleanup): its share access is counted out already.
    pub cleaned: bool,
    /// The directory scan of `NtQueryDirectoryFile`.
    pub scan: Option<dir::Scan>,
    /// The completion port this file object is associated with (ADR 0169).
    pub port: Option<iocp::PortAssoc>,
    /// `FILE_SKIP_COMPLETION_PORT_ON_SUCCESS`, `FILE_SKIP_SET_EVENT_ON_HANDLE`.
    pub skip_port: bool,
    pub skip_event: bool,
}

impl FileRecord {
    /// Opened for synchronous I/O (`FILE_SYNCHRONOUS_IO_ALERT` or
    /// `_NONALERT`): the I/O manager keeps a file position and every call
    /// waits for its request to finish.
    pub fn is_sync(&self) -> bool {
        self.options & (FILE_SYNCHRONOUS_IO_ALERT | FILE_SYNCHRONOUS_IO_NONALERT) != 0
    }

    pub fn disk(&self) -> Option<&DiskFile> {
        match &self.target {
            Target::Disk(d) => Some(d),
            _ => None,
        }
    }

    pub fn disk_mut(&mut self) -> Option<&mut DiskFile> {
        match &mut self.target {
            Target::Disk(d) => Some(d),
            _ => None,
        }
    }
}

/// Per open file (node): what every file object on it shares.
#[derive(Debug, Default)]
pub struct NodeState {
    pub share: ShareAccess,
    /// File objects open on it.
    pub opens: u32,
    /// `FileDispositionInformation` or a closed `FILE_DELETE_ON_CLOSE`
    /// handle asked for deletion; it happens when the last file object
    /// goes, and new opens fail with `STATUS_DELETE_PENDING`.
    pub delete_pending: bool,
    /// Where it was last opened (directory and name), to delete it.
    pub link: Option<(NodeRef, Vec<u8>)>,
}

/// A `\Device\PolyPipe` stream.
#[derive(Debug, Default)]
pub struct Pipe {
    pub data: VecDeque<u8>,
    pub opens: u32,
    /// Reads waiting for data, oldest first (IRP ids).
    pub readers: VecDeque<u64>,
    /// Opens with write access now, and whether there ever was one.
    pub writers: u32,
    pub had_writer: bool,
}

/// The machine-wide file I/O state (in [`crate::NtSystem`]).
pub struct IoState {
    pub(crate) root: Option<VfsRoot>,
    pub volumes: Vec<Volume>,
    pub(crate) devices: BTreeMap<u64, Device>,
    pub(crate) files: BTreeMap<u64, FileRecord>,
    pub(crate) nodes: BTreeMap<NodeKey, NodeState>,
    pub locks: LockTable,
    pub(crate) pipes: BTreeMap<Vec<u16>, Pipe>,
    /// The named pipe file system (ADR 0169).
    pub(crate) np: npfs::Npfs,
    /// The completion ports, by their object's cookie (ADR 0169).
    pub(crate) ports: BTreeMap<u64, iocp::Port>,
    /// Port objects whose reference a closed file object held; the
    /// object manager drops them ([`crate::NtSystem::reap`]).
    pub(crate) released: Vec<ObjectId>,
    pub(crate) irps: BTreeMap<u64, Irp>,
    /// The pending `AcceptEx` requests and the socket (file object) each one is to put its
    /// connection in: closing that socket ends the request (`ERROR_OPERATION_ABORTED`), so it
    /// does not take a connection meant for a later one.
    pub accept_targets: BTreeMap<u64, u64>,
    pub(crate) queues: BTreeMap<u32, VecDeque<u64>>,
    pub(crate) kicks: BTreeSet<u32>,
    pub(crate) completions: VecDeque<Completion>,
    /// Completions ever queued: the kernel tells by it which system call queued one.
    pub(crate) completions_queued: u64,
    pub(crate) sync_done: BTreeMap<u64, (NtStatus, u64)>,
    /// The consoles (ADR 0080).
    pub(crate) consoles: crate::console::Consoles,
    /// The directory watches of change notification, by file object ([`notify`]).
    pub(crate) watches: BTreeMap<u64, notify::DirWatch>,
    /// Unified user home mapping (`(profile_vfs_prefix, posix_home)`, e.g.
    /// `("/nt/c/Users/poly", "/home/poly")`) for rewriting [`Self::native_path`].
    home_alias: Option<(String, String)>,
    next_cookie: u64,
    pub(crate) next_irp: u64,
}

impl core::fmt::Debug for IoState {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("IoState")
            .field("attached", &self.root.is_some())
            .field("volumes", &self.volumes.len())
            .field("files", &self.files.len())
            .field("irps", &self.irps.len())
            .finish()
    }
}

impl Default for IoState {
    fn default() -> Self {
        Self::new()
    }
}

/// Map a VFS error to the `NTSTATUS` a file service returns (the pairs are
/// Poly's: the nearest documented meaning; to be confirmed by the spec
/// agent where Windows has a choice).
pub fn status_of(e: Errno) -> NtStatus {
    match e {
        Errno::ENOENT => STATUS_OBJECT_NAME_NOT_FOUND,
        Errno::ENOTDIR => STATUS_OBJECT_PATH_NOT_FOUND,
        Errno::EEXIST => STATUS_OBJECT_NAME_COLLISION,
        Errno::EACCES | Errno::EPERM => STATUS_ACCESS_DENIED,
        Errno::EISDIR => STATUS_FILE_IS_A_DIRECTORY,
        Errno::ENOTEMPTY => STATUS_DIRECTORY_NOT_EMPTY,
        Errno::ENOSPC | Errno::EFBIG | Errno::EDQUOT => STATUS_DISK_FULL,
        Errno::EROFS => STATUS_MEDIA_WRITE_PROTECTED,
        Errno::ENAMETOOLONG => STATUS_OBJECT_NAME_INVALID,
        Errno::ELOOP => STATUS_REPARSE_POINT_NOT_RESOLVED,
        Errno::EXDEV => STATUS_NOT_SAME_DEVICE,
        Errno::EBUSY => STATUS_SHARING_VIOLATION,
        Errno::EIO => STATUS_IO_DEVICE_ERROR,
        Errno::EMFILE | Errno::ENFILE => STATUS_TOO_MANY_OPENED_FILES,
        Errno::ENOMEM => STATUS_NO_MEMORY,
        Errno::EINVAL => STATUS_INVALID_PARAMETER,
        Errno::EBADF => STATUS_INVALID_HANDLE,
        Errno::ENXIO | Errno::ENODEV | Errno::EOPNOTSUPP => STATUS_INVALID_DEVICE_REQUEST,
        _ => STATUS_UNSUCCESSFUL,
    }
}

/// `C:\Windows\SystemTemp` below the system volume's root, and the descriptor it has on Windows
/// (`specs/windows/kernel32.dll/SystemTemp.yaml`): owner and group the local system, a protected
/// DACL that gives full control, inherited by files and directories, to the local system and the
/// Administrators group only. The filtered token of an administrator (Administrators deny-only)
/// can neither open nor create anything in it.
pub const SYSTEM_TEMP: &str = "\\Windows\\SystemTemp";
pub const SYSTEM_TEMP_SDDL: &str = "O:SYG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

/// The name of the volume device with `number`, as Windows spells a disk
/// volume's device (`\Device\HarddiskVolume<number>`; ADR 0185).
pub fn harddisk_volume(number: usize) -> String {
    alloc::format!("HarddiskVolume{number}")
}

/// The volumes Poly creates on `vfs`, named the way Windows names disk
/// volumes (ADR 0185): `\Device\HarddiskVolume1` on [`SYSTEM_ROOT`] as `C:`
/// (the system volume has the lowest number), `\Device\HarddiskVolume2` on
/// `/` as `Z:`, then `HarddiskVolume3`... one per other mount (by mount
/// point, no letter). The order of the list is the volumes' index (the
/// number a file object's [`DiskFile::volume`] holds), not their number:
/// `Z:` first.
pub fn default_volumes(vfs: &Vfs, ctx: &FsContext) -> Vec<VolumeConfig> {
    let mut v = alloc::vec![
        VolumeConfig { device: harddisk_volume(2), path: b"/".to_vec(), letter: Some('Z'), label: "Poly".into() },
        VolumeConfig {
            device: harddisk_volume(1),
            path: SYSTEM_ROOT.to_vec(),
            letter: Some('C'),
            label: "System".into()
        },
    ];
    // Internal bind mounts strictly below `C:` (such as a unified user profile bound at
    // `/nt/c/Users/poly` or `<disk>/poly/nt/c/Users/poly`) are part of `C:`, not separate volumes.
    let c_real = vfs.lookup(ctx, &Cred::root(), At::Cwd, SYSTEM_ROOT, true).and_then(|n| vfs.path_of(ctx, &n)).ok();
    let below_c = |p: &[u8]| -> bool {
        let starts = |base: &[u8]| {
            let b = base.strip_suffix(b"/").unwrap_or(base);
            !b.is_empty() && p.starts_with(b) && p.get(b.len()) == Some(&b'/')
        };
        starts(SYSTEM_ROOT) || c_real.as_deref().is_some_and(starts)
    };
    let mut paths: Vec<Vec<u8>> = vfs
        .mounts()
        .iter()
        .filter(|m| m.parent.is_some())
        .filter_map(|m| vfs.mount_path(ctx, m.id).ok())
        .filter(|p| p.as_slice() != b"/" && !below_c(p))
        .collect();
    paths.sort();
    paths.dedup();
    for (i, path) in paths.into_iter().enumerate() {
        v.push(VolumeConfig { device: harddisk_volume(i + 3), path, letter: None, label: String::new() });
    }
    v
}

/// The user's profile below `C:` (`\Users\<name>`).
fn profile_path() -> String {
    alloc::format!("\\Users\\{}", poly_registry::defaults::POLY_USER_NAME)
}

/// The profile's security (ADR 0222): owned by the user, SYSTEM, Administrators and the user in
/// full control of everything below, nothing inherited from above (Windows' profile folders).
/// The directory Windows tests run in (`tools/pipeline`, ADR 0185).
pub const TEST_DIR: &str = "\\PolyTests";

/// Its descriptor: the user owns it (the oracle's runner puts a test there as the user who runs
/// it, with the standard token as with the elevated one); SYSTEM, Administrators and the user
/// have full access, and nothing is inherited.
pub fn test_dir_sddl() -> String {
    let u = poly_registry::defaults::POLY_USER_SID;
    alloc::format!("O:{u}G:{u}D:(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{u})")
}

pub fn profile_sddl() -> String {
    let u = poly_registry::defaults::POLY_USER_SID;
    alloc::format!("O:{u}G:{u}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{u})")
}

impl IoState {
    /// The same file in Poly's own file system (the volume's root directory, then the path with
    /// `/` separators), for the desktop's consent prompt to read the publisher from (ADR 0222).
    /// The name is spelled as given: a file found only case-insensitively gives no such path.
    pub fn vfs_path_of_dos(&self, dos: &[u16]) -> Option<Vec<u8>> {
        let (device, path) = self.dos_file_name(dos)?;
        let name = device.strip_prefix(wide(r"\Device\").as_slice())?;
        let volume = self.volumes.iter().find(|v| v.device == name)?;
        let mut out = volume.path.clone();
        while out.last() == Some(&b'/') {
            out.pop();
        }
        let text = String::from_utf16(&path).ok()?;
        for part in text.split('\\').filter(|p| !p.is_empty()) {
            out.push(b'/');
            out.extend_from_slice(part.as_bytes());
        }
        Some(out)
    }

    /// The file a DOS path (`X:\dir\file`, or `\??\X:\dir\file`) names, as the object manager spells
    /// it: `(\Device\HarddiskVolume<N>, the path below that volume)`. The drive letter picks the volume.
    pub fn dos_file_name(&self, dos: &[u16]) -> Option<(Vec<u16>, Vec<u16>)> {
        let sep = |c: u16| c == u16::from(b'\\') || c == u16::from(b'/');
        let nt_prefix = wide("\\??\\");
        let d = dos.strip_prefix(nt_prefix.as_slice()).unwrap_or(dos);
        if d.len() < 3 || d[1] != u16::from(b':') || !sep(d[2]) {
            return None;
        }
        let letter = char::from_u32(u32::from(d[0]))?.to_ascii_uppercase();
        let volume = self.volumes.iter().find(|v| v.letter == Some(letter))?;
        let mut device = wide("\\Device\\");
        device.extend_from_slice(&volume.device);
        let path = d[2..].iter().map(|&c| if c == u16::from(b'/') { u16::from(b'\\') } else { c }).collect();
        Some((device, path))
    }

    pub fn new() -> IoState {
        IoState {
            root: None,
            volumes: Vec::new(),
            devices: BTreeMap::new(),
            files: BTreeMap::new(),
            nodes: BTreeMap::new(),
            locks: LockTable::default(),
            pipes: BTreeMap::new(),
            np: npfs::Npfs::default(),
            ports: BTreeMap::new(),
            released: Vec::new(),
            irps: BTreeMap::new(),
            queues: BTreeMap::new(),
            kicks: BTreeSet::new(),
            completions: VecDeque::new(),
            completions_queued: 0,
            sync_done: BTreeMap::new(),
            consoles: crate::console::Consoles::default(),
            next_cookie: COOKIE_BASE,
            next_irp: 1,
            watches: BTreeMap::new(),
            accept_targets: BTreeMap::new(),
            home_alias: None,
        }
    }

    /// Record the unified user home mapping so [`Self::native_path`] reports files under the
    /// Windows profile (`profile_vfs`, e.g. `/nt/c/Users/poly`) at their POSIX home path
    /// (`posix_home`, e.g. `/home/poly`).
    pub fn set_home_alias(&mut self, profile_vfs: &str, posix_home: &str) {
        self.home_alias = Some((String::from(profile_vfs), String::from(posix_home)));
    }

    pub fn is_attached(&self) -> bool {
        self.root.is_some()
    }

    pub(crate) fn cookie(&mut self) -> u64 {
        let c = self.next_cookie;
        self.next_cookie += 1;
        c
    }

    /// Put the file system into the object namespace: a device per volume
    /// (its root directory made if missing), the drive letters in `\??`,
    /// and `\Device\PolyPipe`. Called once, when the NT personality starts.
    pub fn attach(
        &mut self,
        om: &mut ObjectManager,
        vfs: &'static Vfs,
        volumes: &[VolumeConfig],
    ) -> Result<(), NtStatus> {
        if self.root.is_some() {
            return Ok(());
        }
        let ctx = vfs.root_context().map_err(status_of)?;
        let cred = Cred::root();
        let kernel = Caller::kernel(ProcessId(0), ThreadRef(0));
        for (index, config) in volumes.iter().enumerate() {
            make_dirs(vfs, &ctx, &cred, &config.path);
            let Ok(root) = vfs.lookup(&ctx, &cred, At::Cwd, &config.path, true) else { continue };
            let cookie = self.cookie();
            let device = wide(&config.device);
            let mut path = wide("\\Device\\");
            path.extend_from_slice(&device);
            add_named(
                om,
                &kernel,
                &path,
                NewObject::Opaque { kind: ObjectType::Device, cookie, signaled: None, parse: true },
            )?;
            if let Some(letter) = config.letter {
                let link = wide(&alloc::format!("\\??\\{letter}:"));
                add_named(om, &kernel, &link, NewObject::SymbolicLink { target: &path })?;
            }
            self.devices.insert(cookie, Device::Volume(self.volumes.len()));
            if config.letter == Some('C') {
                // The user's profile is the user's (ADR 0222): a program without administrator
                // rights owns what it makes there, as on Windows.
                let key = poly_ntobj::path_key(&alloc::format!("F{}", self.volumes.len()), &wide(&profile_path()));
                om.seed_path_security(&key, &profile_sddl());
                let key = poly_ntobj::path_key(&alloc::format!("F{}", self.volumes.len()), &wide(SYSTEM_TEMP));
                om.set_path_security(&key, SYSTEM_TEMP_SDDL);
                // The directory Windows tests run in (ADR 0185) passes nothing down, as the
                // oracle's scratch directory does (specs/windows/advapi32.dll/GetFileSecurityW.yaml,
                // `default_security`).
                let key = poly_ntobj::path_key(&alloc::format!("F{}", self.volumes.len()), &wide(TEST_DIR));
                om.seed_verbatim_path(&key, &test_dir_sddl());
            }
            self.volumes.push(Volume {
                device,
                root,
                path: config.path.clone(),
                label: wide(&config.label),
                letter: config.letter,
                serial: 0x5059_0000 | index as u32,
            });
        }
        let cookie = self.cookie();
        add_named(
            om,
            &kernel,
            &wide("\\Device\\PolyPipe"),
            NewObject::Opaque { kind: ObjectType::Device, cookie, signaled: None, parse: true },
        )?;
        self.devices.insert(cookie, Device::Pipe);
        let cookie = self.cookie();
        add_named(
            om,
            &kernel,
            &wide(poly_console::ioctl::DEVICE),
            NewObject::Opaque { kind: ObjectType::Device, cookie, signaled: None, parse: true },
        )?;
        self.add_console_device(cookie);
        let cookie = self.cookie();
        add_named(
            om,
            &kernel,
            &wide(poly_winsock::afd::DEVICE),
            NewObject::Opaque { kind: ObjectType::Device, cookie, signaled: None, parse: true },
        )?;
        self.devices.insert(cookie, Device::Afd);
        // Named pipes: `\Device\NamedPipe`, and `\??\pipe` for `\\.\pipe\`.
        let cookie = self.cookie();
        let np = wide("\\Device\\NamedPipe");
        add_named(
            om,
            &kernel,
            &np,
            NewObject::Opaque { kind: ObjectType::Device, cookie, signaled: None, parse: true },
        )?;
        self.devices.insert(cookie, Device::NamedPipe);
        add_named(om, &kernel, &wide("\\??\\pipe"), NewObject::SymbolicLink { target: &np })?;
        // The null device, which the reserved name `NUL` (Learn: "Naming Files, Paths, and
        // Namespaces") reaches as `\\.\NUL`, i.e. `\??\NUL`.
        let cookie = self.cookie();
        let null = wide(NULL_DEVICE);
        add_named(
            om,
            &kernel,
            &null,
            NewObject::Opaque { kind: ObjectType::Device, cookie, signaled: None, parse: true },
        )?;
        self.devices.insert(cookie, Device::Null);
        add_named(om, &kernel, &wide("\\??\\NUL"), NewObject::SymbolicLink { target: &null })?;
        let cookie = self.cookie();
        add_named(
            om,
            &kernel,
            &wide(poly_audio::nt::DEVICE_NAME),
            NewObject::Opaque { kind: ObjectType::Device, cookie, signaled: None, parse: true },
        )?;
        self.devices.insert(cookie, Device::Audio);
        self.root = Some(VfsRoot::new(vfs, ctx, cred));
        Ok(())
    }

    /// What a handle of volume `v` opened as a device answers about it ([`volume`]).
    pub fn volume_facts(&self, v: usize) -> volume::VolumeFacts {
        let vol = &self.volumes[v];
        let (size, free) = vol.root.statfs().map_or((64 << 30, 32 << 30), |s| {
            let unit = s.block_size.max(1);
            (s.blocks.saturating_mul(unit), s.blocks_avail.saturating_mul(unit))
        });
        volume::VolumeFacts { serial: vol.serial, size, free }
    }

    /// The volume a file object opened as a device, if it is one.
    pub fn device_volume_of(&self, cookie: u64) -> Option<usize> {
        match self.files.get(&cookie)?.target {
            Target::Volume(v) => Some(v),
            _ => None,
        }
    }

    pub fn vfs(&self) -> Result<&VfsRoot, NtStatus> {
        self.root.as_ref().ok_or(STATUS_OBJECT_PATH_NOT_FOUND)
    }

    pub fn device(&self, cookie: u64) -> Option<Device> {
        self.devices.get(&cookie).copied()
    }

    pub fn file(&self, cookie: u64) -> Option<&FileRecord> {
        self.files.get(&cookie)
    }

    /// The path in Poly's file system of a file object of a disk volume: the volume's VFS
    /// path and the file's path below it, with `/` between the names (ADR 0223: what a
    /// Windows program's "open" or "show in folder" hands to the desktop). When the user's
    /// Windows profile is unified with their POSIX home ([`Self::set_home_alias`]), paths
    /// under the profile are reported at the POSIX home (e.g. `/home/poly/Downloads/...`).
    pub fn native_path(&self, cookie: u64) -> Option<alloc::string::String> {
        let disk = self.file(cookie)?.disk()?;
        let volume = self.volumes.get(disk.volume)?;
        let mut out = alloc::string::String::from_utf8_lossy(&volume.path).into_owned();
        for part in disk.path.split(|&c| c == u16::from(b'\\')).filter(|p| !p.is_empty()) {
            out.push('/');
            out.push_str(&alloc::string::String::from_utf16_lossy(part));
        }
        if out.is_empty() {
            out.push('/');
        }
        if let Some((profile_vfs, posix_home)) = &self.home_alias
            && let Some(rewritten) = crate::layout::rewrite_prefix_ci(&out, profile_vfs, posix_home)
        {
            return Some(rewritten);
        }
        Some(out)
    }

    pub fn file_mut(&mut self, cookie: u64) -> Option<&mut FileRecord> {
        self.files.get_mut(&cookie)
    }

    /// File objects open.
    /// The VFS file a disk file object is open on (sections of it, ADR
    /// 0079): `STATUS_INVALID_DEVICE_REQUEST` for anything else.
    pub fn open_file(&self, cookie: u64) -> Result<Arc<OpenFile>, NtStatus> {
        let rec = self.files.get(&cookie).ok_or(STATUS_INVALID_HANDLE)?;
        if rec.kind == FileType::Directory {
            return Err(STATUS_INVALID_DEVICE_REQUEST);
        }
        rec.disk().and_then(|d| d.open.clone()).ok_or(STATUS_INVALID_DEVICE_REQUEST)
    }

    /// The image of a disk file object: an executable for
    /// `NtCreateUserProcess` (ADR 0079). Nothing of it is read here; the
    /// image section reads its headers and then each page when a view
    /// touches it, from the file's cached pages (ADR 0155). An executable
    /// is never held whole in the kernel heap: that fails above 4 MiB.
    pub fn image_file(&self, cookie: u64) -> Result<Arc<dyn crate::image::ImageFile>, NtStatus> {
        Ok(Arc::new(crate::image::VfsFile(self.open_file(cookie)?)))
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn node(&self, key: NodeKey) -> Option<&NodeState> {
        self.nodes.get(&key)
    }

    pub fn node_mut(&mut self, key: NodeKey) -> &mut NodeState {
        self.nodes.entry(key).or_default()
    }

    /// The NT facts of a node: times, size, attributes.
    pub fn facts(&self, node: &NodeRef) -> Result<Facts, NtStatus> {
        let attr = node.attr().map_err(status_of)?;
        let stored = self.stored(node);
        let key = NodeKey::of(node)?;
        let directory = attr.kind == FileType::Directory;
        // A symbolic link holds no data of its own (its target is the
        // reparse point's, `FSCTL_GET_REPARSE_POINT`), so it has no size.
        let empty = directory || attr.kind == FileType::Symlink;
        let size = if empty { 0 } else { attr.size };
        Ok(Facts {
            creation: stored.creation.unwrap_or_else(|| info::nt_time(attr.mtime)),
            access: info::nt_time(attr.atime),
            write: info::nt_time(attr.mtime),
            change: info::nt_time(attr.ctime),
            size,
            allocation: if empty { 0 } else { info::allocation(attr.size, attr.blocks) },
            links: attr.nlink,
            attributes: info::attributes_of(attr.kind, attr.perm, stored.attributes),
            directory,
            delete_pending: self.nodes.get(&key).is_some_and(|n| n.delete_pending),
            id: attr.ino,
            reparse_tag: if attr.kind == FileType::Symlink { IO_REPARSE_TAG_SYMLINK } else { 0 },
        })
    }

    /// The attributes stored in [`NT_XATTR`].
    pub fn stored(&self, node: &NodeRef) -> Stored {
        let Some(root) = &self.root else { return Stored::default() };
        node.getxattr(&root.cred, NT_XATTR).map(|v| Stored::parse(&v)).unwrap_or_default()
    }

    /// Store attributes (best effort: a file system without extended
    /// attributes keeps none).
    pub fn set_stored(&self, node: &NodeRef, stored: Stored) {
        let Some(root) = &self.root else { return };
        if matches!(node.kind(), Ok(FileType::Regular | FileType::Directory)) {
            let _ = node.setxattr(&root.cred, NT_XATTR, &stored.encode(), 0);
        }
    }

    /// The last reference to file object `cookie` went: its cleanup and
    /// close. Pending requests are cancelled, its locks and share access
    /// go, `FILE_DELETE_ON_CLOSE` marks the file for deletion, and the file
    /// is deleted if it was the last open of a file marked so.
    /// The last handle of a file object closed (`IRP_MJ_CLEANUP`): its share access is removed
    /// now, though the object may live on (a section that maps the file holds a reference); Learn,
    /// "IoRemoveShareAccess": a file system removes the share access of a file object when it
    /// processes the cleanup request.
    pub fn file_cleanup(&mut self, cookie: u64) {
        let Some(rec) = self.files.get_mut(&cookie) else { return };
        if rec.cleaned {
            return;
        }
        rec.cleaned = true;
        let share = rec.share;
        if let Target::Disk(d) = &rec.target {
            let key = d.key;
            if let Some(state) = self.nodes.get_mut(&key) {
                state.share.remove(&share);
            }
        }
    }

    pub fn file_closed(&mut self, cookie: u64) {
        let Some(rec) = self.files.get(&cookie) else { return };
        let _ = rec;
        // The `AcceptEx` requests that were to fill this socket end.
        let waiting: Vec<u64> = self.accept_targets.iter().filter(|(_, t)| **t == cookie).map(|(i, _)| *i).collect();
        for id in waiting {
            self.complete(id, STATUS_CANCELLED, 0, None);
        }
        // A named pipe end closing fails what waits on it as a broken pipe
        // (Learn: "ReadFile": "the write handle has been closed"), the others
        // are cancelled.
        let status = if self.np_end(cookie).is_some() { STATUS_PIPE_BROKEN } else { STATUS_CANCELLED };
        if self.files.get(&cookie).is_some_and(|r| matches!(r.target, Target::Socket(_))) {
            // A receive or send pending on a socket that is closed ends as an aborted connection
            // (Winsock: `WSAECONNABORTED`), a pending accept or connect is cancelled; the newest
            // request first, as Windows completes them.
            self.cancel_socket_requests(cookie);
        } else {
            self.cancel_where_status(|irp| irp.file == cookie, self.np_end(cookie).is_none(), status);
        }
        let rec = self.files.remove(&cookie).expect("checked");
        if let Some(port) = rec.port {
            self.released.push(port.object);
        }
        match rec.target {
            Target::NamedPipe(end) => self.np_closed(cookie, end),
            Target::PipeRoot | Target::PipeDevice | Target::Null | Target::Volume(_) | Target::Audio(_) => {}
            Target::Console(t) => self.console_file_closed(cookie, t),
            Target::Host(_) => {}
            Target::Socket(e) => crate::afd::services::endpoint_closed(e),
            Target::Pipe(key) => {
                let mut broken = Vec::new();
                if let Some(p) = self.pipes.get_mut(&key) {
                    p.opens -= 1;
                    if rec.access & (FILE_WRITE_DATA | FILE_APPEND_DATA) != 0 {
                        p.writers = p.writers.saturating_sub(1);
                        if p.writers == 0 {
                            broken = p.readers.drain(..).collect();
                        }
                    }
                    if p.opens == 0 {
                        self.pipes.remove(&key);
                    }
                }
                for id in broken {
                    self.complete(id, STATUS_PIPE_BROKEN, 0, None);
                }
            }
            Target::Disk(d) => {
                if self.locks.release_file(d.key, cookie) {
                    self.retry_locks(d.key);
                }
                let state = self.nodes.entry(d.key).or_default();
                if !rec.cleaned {
                    state.share.remove(&rec.share);
                }
                state.opens = state.opens.saturating_sub(1);
                if rec.delete_on_close {
                    state.delete_pending = true;
                }
                if state.opens == 0 {
                    let state = self.nodes.remove(&d.key).expect("there");
                    if state.delete_pending {
                        self.delete_node(d.key, &d.node, state.link);
                        if d.stream.is_none() {
                            self.drop_streams_if_gone(d.volume, &d.node);
                            let directory = rec.kind == FileType::Directory;
                            let change = notify::Change::Name { action: notify::FILE_ACTION_REMOVED, directory };
                            self.note_change(d.volume, &d.path, change);
                        }
                    }
                }
            }
        }
    }

    /// Remove a file whose deletion was pending, by the name it was last
    /// opened by, if that name still names it.
    fn delete_node(&self, key: NodeKey, node: &NodeRef, link: Option<(NodeRef, Vec<u8>)>) {
        let (Some(root), Some((dir, name))) = (&self.root, link) else { return };
        let Ok(now) = root.vfs.lookup(&root.ctx, &root.cred, At::Node(&dir), &name, false) else { return };
        if NodeKey::of(&now) != Ok(key) {
            return;
        }
        let _ = if matches!(node.kind(), Ok(FileType::Directory)) {
            root.vfs.rmdir(&root.ctx, &root.cred, At::Node(&dir), &name)
        } else {
            root.vfs.unlink(&root.ctx, &root.cred, At::Node(&dir), &name)
        };
    }

    /// The volume device and the path below it that a fully qualified NT
    /// path names, following the namespace's symbolic links (for
    /// `FileRenameInformation` with a full path): a walk with a hook that
    /// stops at the device.
    pub fn resolve_device_path(
        &self,
        om: &mut ObjectManager,
        caller: &Caller,
        attrs: &ObjectAttributes<'_>,
    ) -> Result<(usize, Vec<u16>), NtStatus> {
        struct Stop<'a> {
            io: &'a IoState,
            found: Option<(usize, Vec<u16>)>,
        }
        impl poly_ntobj::ParseHook for Stop<'_> {
            fn parse(&mut self, _: &mut ObjectManager, r: &poly_ntobj::ParseRequest<'_>) -> poly_ntobj::Parsed {
                let found = match r.kind {
                    ObjectType::Device => match self.io.device(r.cookie) {
                        Some(Device::Volume(v)) => Some((v, r.remaining.to_vec())),
                        _ => None,
                    },
                    ObjectType::File => self.io.file(r.cookie).and_then(|f| f.disk()).map(|d| {
                        let mut p = d.path.clone();
                        if !r.remaining.is_empty() {
                            walk::push_component(&mut p, r.remaining);
                        }
                        (d.volume, p)
                    }),
                    _ => None,
                };
                match found {
                    Some(f) => {
                        self.found = Some(f);
                        poly_ntobj::Parsed::Fail(STATUS_REPARSE_POINT_ENCOUNTERED)
                    }
                    None => poly_ntobj::Parsed::Fail(STATUS_NOT_SAME_DEVICE),
                }
            }
        }
        let mut hook = Stop { io: self, found: None };
        let r = om.open_object(caller, attrs, 0, Some(ObjectType::File), &mut hook);
        match (hook.found, r) {
            (Some(found), _) => Ok(found),
            (None, Ok(h)) => {
                let _ = om.close(caller, h);
                Err(STATUS_OBJECT_TYPE_MISMATCH)
            }
            (None, Err(e)) => Err(e),
        }
    }

    /// Direct attribute query for disk paths (`NtQueryAttributesFile` /
    /// `NtQueryFullAttributesFile`): resolves the path and reads `facts()`
    /// without opening a VFS `OpenFile`, allocating an NT `FileRecord` or
    /// handle, or running `reap()`. Returns `None` for non-disk devices,
    /// volume-device opens, or alternate data streams so the caller can fall
    /// back to the full open+query+close path.
    pub fn query_disk_attributes(
        &self,
        om: &mut ObjectManager,
        caller: &Caller,
        attrs: &ObjectAttributes<'_>,
        full: bool,
    ) -> Option<Result<Vec<u8>, NtStatus>> {
        struct Stop<'a> {
            io: &'a IoState,
            found: Option<(NodeRef, Vec<u16>, Vec<u16>)>,
            fallback: bool,
        }
        impl poly_ntobj::ParseHook for Stop<'_> {
            fn parse(&mut self, _: &mut ObjectManager, r: &poly_ntobj::ParseRequest<'_>) -> poly_ntobj::Parsed {
                let start = match r.kind {
                    ObjectType::Device => match self.io.device(r.cookie) {
                        Some(Device::Volume(v)) if !r.remaining.is_empty() => {
                            let vol = &self.io.volumes[v];
                            Some((vol.root.clone(), Vec::new(), r.remaining.to_vec()))
                        }
                        _ => None,
                    },
                    ObjectType::File => self.io.file(r.cookie).and_then(|rec| {
                        let d = rec.disk()?;
                        if !r.remaining.is_empty() && rec.kind != FileType::Directory {
                            return None;
                        }
                        Some((d.node.clone(), d.path.clone(), r.remaining.to_vec()))
                    }),
                    _ => None,
                };
                match start {
                    Some(s) => {
                        self.found = Some(s);
                        poly_ntobj::Parsed::Fail(STATUS_REPARSE_POINT_ENCOUNTERED)
                    }
                    None => {
                        self.fallback = true;
                        poly_ntobj::Parsed::Fail(STATUS_NOT_SAME_DEVICE)
                    }
                }
            }
        }
        let mut hook = Stop { io: self, found: None, fallback: false };
        let r = om.open_object(caller, attrs, 0, None, &mut hook);
        if hook.fallback {
            return None;
        }
        let (start, start_path, remaining) = match (hook.found, r) {
            (Some(found), _) => found,
            (None, Ok(h)) => {
                let _ = om.close(caller, h);
                return None;
            }
            (None, Err(e)) => return Some(Err(e)),
        };
        let (parts, trailing) = match names::split_path(&remaining) {
            Ok(p) => p,
            Err(e) => return Some(Err(e)),
        };
        if let Some(last) = parts.last()
            && last.contains(&(b':' as u16))
        {
            // Alternate data stream (`file:stream`): use the full open path.
            return None;
        }
        let is_dots = |p: &[u16]| !p.is_empty() && p.len() <= 2 && p.iter().all(|&c| c == u16::from(b'.'));
        for part in parts.iter().filter(|p| !is_dots(p)) {
            if let Err(e) = names::check_component(part) {
                return Some(Err(e));
            }
        }
        let vr = match self.vfs() {
            Ok(vr) => vr,
            Err(e) => return Some(Err(e)),
        };
        if let Some(dots) = parts.iter().position(|p| is_dots(p)) {
            let before = match walk::resolve(vr, &start, &start_path, &parts[..dots], true) {
                Ok(b) => b,
                Err(e) => return Some(Err(e)),
            };
            if dots > 0 && before.node.is_none() {
                return Some(Err(STATUS_OBJECT_PATH_NOT_FOUND));
            }
            return Some(Err(STATUS_OBJECT_NAME_INVALID));
        }
        let found = match walk::resolve(vr, &start, &start_path, &parts, true) {
            Ok(f) => f,
            Err(e) => return Some(Err(e)),
        };
        let Some(node) = found.node else {
            return Some(Err(STATUS_OBJECT_NAME_NOT_FOUND));
        };
        if trailing {
            match node.kind().map_err(status_of) {
                Ok(FileType::Directory) => {}
                Ok(_) => return Some(Err(STATUS_OBJECT_NAME_INVALID)),
                Err(e) => return Some(Err(e)),
            }
        }
        if !self.nodes.is_empty() {
            let key = match NodeKey::of(&node) {
                Ok(k) => k,
                Err(e) => return Some(Err(e)),
            };
            if self.nodes.get(&key).is_some_and(|n| n.delete_pending) {
                return Some(Err(STATUS_DELETE_PENDING));
            }
        }
        let facts = match self.facts(&node) {
            Ok(f) => f,
            Err(e) => return Some(Err(e)),
        };
        Some(Ok(if full { info::network_open(&facts).to_vec() } else { info::basic(&facts).to_vec() }))
    }
}

/// `mkdir -p` (as root), ignoring what exists.
fn make_dirs(vfs: &Vfs, ctx: &FsContext, cred: &Cred, path: &[u8]) {
    let mut at = Vec::new();
    for part in path.split(|&b| b == b'/').filter(|p| !p.is_empty()) {
        at.push(b'/');
        at.extend_from_slice(part);
        let _ = vfs.mkdir(ctx, cred, At::Cwd, &at, 0o755);
    }
}

/// Create a permanent named object as the kernel and drop the handle.
fn add_named(om: &mut ObjectManager, kernel: &Caller, path: &[u16], new: NewObject<'_>) -> Result<(), NtStatus> {
    let attrs = ObjectAttributes::named(path, OBJ_PERMANENT | OBJ_KERNEL_HANDLE | OBJ_CASE_INSENSITIVE);
    let created = om.create_object(kernel, &attrs, 0, new, &mut NoParse)?;
    om.close(kernel, created.handle)
}
