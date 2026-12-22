//! The Windows file system layout Poly presents on `C:` ([ADR 0073]): the
//! folders, which known folder, environment variable and registry value
//! name each one, making them on the VFS, keeping the registry in step with
//! them, and the environment block a new NT process gets.
//!
//! The table is Poly's own, written from public documentation only:
//! Microsoft Learn's "KNOWNFOLDERID" reference (each folder's default path
//! and its `CSIDL` / legacy shell-folder name), "Recognized environment
//! variables", "WOW64 Implementation Details" (the program-files variables
//! and registry values a 64-bit process sees), "File System Redirector",
//! "User Profiles" (`GetProfilesDirectory`, `GetDefaultUserProfileDirectory`,
//! `GetAllUsersProfileDirectory`) and "Naming Files, Paths, and Namespaces".
//!
//! - [`FOLDERS`]: every folder made on the system drive, machine-wide or
//!   below the user's profile ([`Base`]).
//! - [`create`]: make them on the VFS, idempotently, finding existing
//!   folders without case.
//! - [`sync`]: the registry values that must agree with the layout.
//! - [`env`]: the default environment of an NT process, from the registry.
//!
//! The process parameters that carry the environment into a process are
//! [`crate::params`].
//!
//! [ADR 0073]: ../../../../docs/adr/0073-windows-file-system-layout.md

pub mod create;
pub mod env;
pub mod sync;

#[cfg(test)]
mod tests;

use alloc::string::String;
use alloc::vec::Vec;

/// The system drive (Learn: `%SystemDrive%`, "the drive containing the
/// Windows directory").
pub const SYSTEM_DRIVE: &str = "C:";
/// `%SystemRoot%` / `%windir%`, `FOLDERID_Windows`.
pub const SYSTEM_ROOT: &str = "C:\\Windows";
/// `FOLDERID_System`: where Poly's own system DLLs live, the loader's
/// system directory (ADR 0071's search order, ADR 0073).
pub const SYSTEM32: &str = "C:\\Windows\\System32";
/// `%ProgramFiles%`, `FOLDERID_ProgramFiles`.
pub const PROGRAM_FILES: &str = "C:\\Program Files";
/// `%ProgramFiles(x86)%`, `FOLDERID_ProgramFilesX86`.
pub const PROGRAM_FILES_X86: &str = "C:\\Program Files (x86)";
/// `%CommonProgramFiles%`, `FOLDERID_ProgramFilesCommon`.
pub const COMMON_FILES: &str = "C:\\Program Files\\Common Files";
/// `%CommonProgramFiles(x86)%`, `FOLDERID_ProgramFilesCommonX86`.
pub const COMMON_FILES_X86: &str = "C:\\Program Files (x86)\\Common Files";
/// `%ProgramData%` / `%ALLUSERSPROFILE%`, `FOLDERID_ProgramData`.
pub const PROGRAM_DATA: &str = "C:\\ProgramData";
/// `FOLDERID_UserProfiles` (`GetProfilesDirectory`).
pub const USERS: &str = "C:\\Users";
/// `%PUBLIC%`, `FOLDERID_Public`.
pub const PUBLIC: &str = "C:\\Users\\Public";
/// The profile new users are copied from (`GetDefaultUserProfileDirectory`).
pub const DEFAULT_PROFILE: &str = "C:\\Users\\Default";
/// The POSIX parent directory for user homes (`/home/<name>`).
pub const POSIX_HOMES: &str = "/home";

/// A user with a profile on the system drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct User {
    /// The account name (`%USERNAME%`), also the profile folder's name.
    pub name: &'static str,
    /// Its security identifier: `HKEY_USERS\<sid>` is its hive.
    pub sid: &'static str,
}

/// Poly's single user (ADR 0066): `poly`, `S-1-5-21-520193847-884726105-1936024571-1002`.
pub const POLY_USER: User =
    User { name: poly_registry::defaults::POLY_USER_NAME, sid: poly_registry::defaults::POLY_USER_SID };

impl User {
    /// `%USERPROFILE%`: `C:\Users\<name>`.
    pub fn profile(&self) -> String {
        alloc::format!("{USERS}\\{}", self.name)
    }

    /// The POSIX home directory (`~`): `/home/<name>`.
    pub fn posix_home(&self) -> String {
        alloc::format!("{POSIX_HOMES}/{}", self.name)
    }

    /// The VFS path of the user's Windows profile below `c_path` (e.g. `/nt/c/Users/<name>`).
    pub fn profile_vfs(&self, c_path: &str) -> String {
        alloc::format!("{}/Users/{}", c_path.trim_end_matches('/'), self.name)
    }

    /// `%HOMEPATH%`: the profile without the drive.
    pub fn home_path(&self) -> String {
        alloc::format!("\\Users\\{}", self.name)
    }

    /// `%APPDATA%`, `FOLDERID_RoamingAppData`.
    pub fn app_data(&self) -> String {
        alloc::format!("{}\\AppData\\Roaming", self.profile())
    }

    /// `%LOCALAPPDATA%`, `FOLDERID_LocalAppData`.
    pub fn local_app_data(&self) -> String {
        alloc::format!("{}\\AppData\\Local", self.profile())
    }

    /// The user's `%TEMP%` and `%TMP%` (Learn: "GetTempPath" reads them).
    pub fn temp(&self) -> String {
        alloc::format!("{}\\Temp", self.local_app_data())
    }
}

/// What a folder's path is relative to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base {
    /// The system drive's root (`C:\`): machine-wide.
    Drive,
    /// The user's profile (`%USERPROFILE%`): one per user.
    Profile,
}

/// One folder of the layout.
#[derive(Clone, Copy, Debug)]
pub struct Folder {
    pub base: Base,
    /// The path below [`Self::base`], `\`-separated, in the case it is made
    /// with; empty for the profile itself.
    pub path: &'static str,
    /// The `KNOWNFOLDERID` naming it (Learn: "KNOWNFOLDERID"), if any.
    pub known: Option<&'static str>,
    /// The environment variables whose value is this folder.
    pub env: &'static [&'static str],
    /// Its value name under `Explorer\Shell Folders` and `Explorer\User
    /// Shell Folders` (the legacy name the KNOWNFOLDERID reference lists
    /// beside each `CSIDL`), if it has one.
    pub shell: Option<&'static str>,
    /// Made with `FILE_ATTRIBUTE_HIDDEN` (as Windows shows `ProgramData`,
    /// `AppData` and the default profile; to be confirmed by the spec
    /// agent).
    pub hidden: bool,
}

const fn drive(path: &'static str, known: Option<&'static str>) -> Folder {
    Folder { base: Base::Drive, path, known, env: &[], shell: None, hidden: false }
}

const fn profile(path: &'static str, known: Option<&'static str>) -> Folder {
    Folder { base: Base::Profile, path, known, env: &[], shell: None, hidden: false }
}

const fn with_env(mut f: Folder, env: &'static [&'static str]) -> Folder {
    f.env = env;
    f
}

const fn with_shell(mut f: Folder, shell: &'static str) -> Folder {
    f.shell = Some(shell);
    f
}

const fn hidden(mut f: Folder) -> Folder {
    f.hidden = true;
    f
}

/// Every folder of the layout, parents before children. Paths and names
/// are Learn's (see the module documentation); which ones Poly makes at
/// all is ADR 0073's choice.
pub const FOLDERS: &[Folder] = &[
    // The Windows directory.
    with_env(drive("Windows", Some("FOLDERID_Windows")), &["SystemRoot", "windir"]),
    drive("Windows\\System32", Some("FOLDERID_System")),
    drive("Windows\\System32\\drivers", None),
    drive("Windows\\System32\\drivers\\etc", None),
    // Learn ("File System Redirector"): 32-bit programs' system directory
    // on 64-bit Windows. Poly runs 64-bit programs only, so nothing is
    // redirected; it exists for programs that look for it.
    drive("Windows\\SysWOW64", Some("FOLDERID_SystemX86")),
    drive("Windows\\Fonts", Some("FOLDERID_Fonts")),
    // The system TEMP of `Session Manager\Environment` (ADR 0066).
    drive("Windows\\Temp", None),
    // The system and the elevated administrators' temporary directory (Google's installers unpack
    // their updater there; its descriptor: `poly_nt::io::SYSTEM_TEMP_SDDL`).
    drive("Windows\\SystemTemp", None),
    // Side-by-side assemblies (ADR 0055: the VC++ 2005/2008 runtimes).
    drive("Windows\\WinSxS", None),
    // Programs.
    with_env(drive("Program Files", Some("FOLDERID_ProgramFiles")), &["ProgramFiles", "ProgramW6432"]),
    with_env(
        drive("Program Files\\Common Files", Some("FOLDERID_ProgramFilesCommon")),
        &["CommonProgramFiles", "CommonProgramW6432"],
    ),
    with_env(drive("Program Files (x86)", Some("FOLDERID_ProgramFilesX86")), &["ProgramFiles(x86)"]),
    with_env(
        drive("Program Files (x86)\\Common Files", Some("FOLDERID_ProgramFilesCommonX86")),
        &["CommonProgramFiles(x86)"],
    ),
    // Machine-wide program data.
    hidden(with_shell(
        with_env(drive("ProgramData", Some("FOLDERID_ProgramData")), &["ProgramData", "ALLUSERSPROFILE"]),
        "Common AppData",
    )),
    with_shell(
        drive("ProgramData\\Microsoft\\Windows\\Start Menu", Some("FOLDERID_CommonStartMenu")),
        "Common Start Menu",
    ),
    with_shell(
        drive("ProgramData\\Microsoft\\Windows\\Start Menu\\Programs", Some("FOLDERID_CommonPrograms")),
        "Common Programs",
    ),
    with_shell(
        drive("ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\Startup", Some("FOLDERID_CommonStartup")),
        "Common Startup",
    ),
    with_shell(
        drive("ProgramData\\Microsoft\\Windows\\Templates", Some("FOLDERID_CommonTemplates")),
        "Common Templates",
    ),
    // Profiles.
    drive("Users", Some("FOLDERID_UserProfiles")),
    with_env(drive("Users\\Public", Some("FOLDERID_Public")), &["PUBLIC"]),
    with_shell(drive("Users\\Public\\Desktop", Some("FOLDERID_PublicDesktop")), "Common Desktop"),
    with_shell(drive("Users\\Public\\Documents", Some("FOLDERID_PublicDocuments")), "Common Documents"),
    drive("Users\\Public\\Downloads", Some("FOLDERID_PublicDownloads")),
    with_shell(drive("Users\\Public\\Music", Some("FOLDERID_PublicMusic")), "CommonMusic"),
    with_shell(drive("Users\\Public\\Pictures", Some("FOLDERID_PublicPictures")), "CommonPictures"),
    with_shell(drive("Users\\Public\\Videos", Some("FOLDERID_PublicVideos")), "CommonVideo"),
    hidden(drive("Users\\Default", None)),
    // The default user's profile is a template for new accounts: `SHGetKnownFolderPath` with
    // `hToken` -1 names folders in it, and the sheet saw all three directories on Windows.
    hidden(drive("Users\\Default\\AppData", None)),
    drive("Users\\Default\\AppData\\Local", None),
    drive("Users\\Default\\Downloads", None),
    // The user's profile.
    with_env(profile("", Some("FOLDERID_Profile")), &["USERPROFILE"]),
    with_shell(profile("Desktop", Some("FOLDERID_Desktop")), "Desktop"),
    with_shell(profile("Documents", Some("FOLDERID_Documents")), "Personal"),
    profile("Downloads", Some("FOLDERID_Downloads")),
    with_shell(profile("Music", Some("FOLDERID_Music")), "My Music"),
    with_shell(profile("Pictures", Some("FOLDERID_Pictures")), "My Pictures"),
    with_shell(profile("Videos", Some("FOLDERID_Videos")), "My Video"),
    with_shell(profile("Favorites", Some("FOLDERID_Favorites")), "Favorites"),
    hidden(profile("AppData", None)),
    with_shell(with_env(profile("AppData\\Roaming", Some("FOLDERID_RoamingAppData")), &["APPDATA"]), "AppData"),
    with_shell(with_env(profile("AppData\\Local", Some("FOLDERID_LocalAppData")), &["LOCALAPPDATA"]), "Local AppData"),
    with_env(profile("AppData\\Local\\Temp", None), &["TEMP", "TMP"]),
    profile("AppData\\LocalLow", Some("FOLDERID_LocalAppDataLow")),
    with_shell(profile("AppData\\Roaming\\Microsoft\\Windows\\Start Menu", Some("FOLDERID_StartMenu")), "Start Menu"),
    with_shell(
        profile("AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs", Some("FOLDERID_Programs")),
        "Programs",
    ),
    with_shell(
        profile("AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Startup", Some("FOLDERID_Startup")),
        "Startup",
    ),
    with_shell(profile("AppData\\Roaming\\Microsoft\\Windows\\SendTo", Some("FOLDERID_SendTo")), "SendTo"),
    // Where installers put the user's taskbar shortcuts: both exist on a clean Windows 11 (the
    // sheet `shell32.dll/KnownFolders.Common.yaml`), and Chrome's setup writes into the first.
    profile("AppData\\Roaming\\Microsoft\\Internet Explorer", None),
    profile("AppData\\Roaming\\Microsoft\\Internet Explorer\\Quick Launch", Some("FOLDERID_QuickLaunch")),
    profile("AppData\\Roaming\\Microsoft\\Internet Explorer\\Quick Launch\\User Pinned", Some("FOLDERID_UserPinned")),
    with_shell(profile("AppData\\Roaming\\Microsoft\\Windows\\Templates", Some("FOLDERID_Templates")), "Templates"),
    with_shell(profile("AppData\\Roaming\\Microsoft\\Windows\\Recent", Some("FOLDERID_Recent")), "Recent"),
];

impl Folder {
    /// The path below the drive root (no drive, no leading `\`).
    pub fn below_drive(&self, user: &User) -> String {
        match self.base {
            Base::Drive => self.path.into(),
            Base::Profile if self.path.is_empty() => alloc::format!("Users\\{}", user.name),
            Base::Profile => alloc::format!("Users\\{}\\{}", user.name, self.path),
        }
    }

    /// The full DOS path, `C:\...`.
    pub fn dos_path(&self, user: &User) -> String {
        alloc::format!("{SYSTEM_DRIVE}\\{}", self.below_drive(user))
    }

    /// The path as `User Shell Folders` stores it (`REG_EXPAND_SZ`): below
    /// `%USERPROFILE%` for the user's folders, below `%ProgramData%` or
    /// `%PUBLIC%` for the machine's.
    pub fn unexpanded(&self, user: &User) -> String {
        match self.base {
            Base::Profile if self.path.is_empty() => "%USERPROFILE%".into(),
            Base::Profile => alloc::format!("%USERPROFILE%\\{}", self.path),
            Base::Drive => {
                let full = self.dos_path(user);
                for (prefix, var) in [(PROGRAM_DATA, "%ProgramData%"), (PUBLIC, "%PUBLIC%")] {
                    if let Some(rest) = full.strip_prefix(prefix) {
                        return alloc::format!("{var}{rest}");
                    }
                }
                full
            }
        }
    }
}

/// The folder an environment variable names, if the layout has one
/// (without case, as variable names are).
pub fn folder_of_variable(name: &str) -> Option<&'static Folder> {
    FOLDERS.iter().find(|f| f.env.iter().any(|e| e.eq_ignore_ascii_case(name)))
}

/// The folder a `KNOWNFOLDERID` names, if the layout has one.
pub fn known_folder(id: &str) -> Option<&'static Folder> {
    FOLDERS.iter().find(|f| f.known == Some(id))
}

/// A VFS path prefix mapped directly to a DOS path prefix (e.g. `/home/poly` → `C:\Users\poly`
/// when the POSIX home and Windows profile are unified).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathAlias<'a> {
    pub vfs: &'a [u8],
    pub dos: &'a str,
}

/// An NT-side path for a VFS path (an executable a Linux program started):
/// below `c_root` (the VFS directory behind `C:`) it is `C:\...`, below any
/// `aliases` (such as `/home/poly` → `C:\Users\poly`) it uses that DOS prefix,
/// and anything else is on `Z:` (ADR 0067: `Z:` is the whole VFS). `/` becomes `\`.
/// Bytes that are not UTF-8 are shown as U+FFFD.
pub fn dos_path_of_vfs_with(path: &[u8], c_roots: &[&[u8]], aliases: &[PathAlias<'_>]) -> String {
    let path = String::from_utf8_lossy(path);
    let path = path.as_ref();
    for root in c_roots {
        let root = String::from_utf8_lossy(root);
        let root = root.trim_end_matches('/');
        if root.is_empty() {
            continue;
        }
        if let Some(rest) = path.strip_prefix(root)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return alloc::format!("{SYSTEM_DRIVE}\\{}", rest.trim_start_matches('/').replace('/', "\\"));
        }
    }
    for alias in aliases {
        let prefix = String::from_utf8_lossy(alias.vfs);
        let prefix = prefix.trim_end_matches('/');
        if prefix.is_empty() {
            continue;
        }
        if let Some(rest) = path.strip_prefix(prefix)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            let base = alias.dos.trim_end_matches('\\');
            let tail = rest.trim_start_matches('/');
            return if tail.is_empty() {
                String::from(base)
            } else {
                alloc::format!("{base}\\{}", tail.replace('/', "\\"))
            };
        }
    }
    let rest = path.trim_start_matches('/');
    alloc::format!("Z:\\{}", rest.replace('/', "\\"))
}

/// [`dos_path_of_vfs_with`] without extra path aliases.
pub fn dos_path_of_vfs(path: &[u8], c_roots: &[&[u8]]) -> String {
    dos_path_of_vfs_with(path, c_roots, &[])
}

/// An argument of a Windows program started from Poly's side (a launcher entry, Files' "open
/// with", `xdg-open`) as the program is given it (ADR 0234): an absolute path that names a file or
/// folder of Poly's file system (`exists`) becomes its DOS path ([`dos_path_of_vfs_with`]:
/// `/nt/c/Users/poly/Downloads/a.txt` and unified `/home/poly/Downloads/a.txt` are
/// `C:\Users\poly\Downloads\a.txt`), since a Windows program cannot open the other kind. `None`
/// for every other argument: switches such as `/S` (no such file), relative paths, URLs, `//`
/// names.
pub fn dos_argument_with(
    arg: &str,
    c_roots: &[&[u8]],
    aliases: &[PathAlias<'_>],
    exists: impl Fn(&str) -> bool,
) -> Option<String> {
    let path = arg.strip_prefix('/')?;
    if path.is_empty() || path.starts_with('/') || !exists(arg) {
        return None;
    }
    Some(dos_path_of_vfs_with(arg.as_bytes(), c_roots, aliases))
}

/// [`dos_argument_with`] without extra path aliases.
pub fn dos_argument(arg: &str, c_roots: &[&[u8]], exists: impl Fn(&str) -> bool) -> Option<String> {
    dos_argument_with(arg, c_roots, &[], exists)
}

/// Rewrite a VFS path under `vfs_prefix` (matched ASCII case-insensitively on a `/` component
/// boundary) to `replacement` (e.g. `/nt/c/Users/poly/Downloads/a.txt` →
/// `/home/poly/Downloads/a.txt`). Returns `None` if `path` is not equal to or inside `vfs_prefix`.
pub fn rewrite_prefix_ci(path: &str, vfs_prefix: &str, replacement: &str) -> Option<String> {
    let prefix = vfs_prefix.trim_end_matches('/');
    if prefix.is_empty() || path.len() < prefix.len() {
        return None;
    }
    let (head, rest) = path.split_at(prefix.len());
    if !head.eq_ignore_ascii_case(prefix) {
        return None;
    }
    if !rest.is_empty() && !rest.starts_with('/') {
        return None;
    }
    let rep = replacement.trim_end_matches('/');
    let tail = rest.trim_start_matches('/');
    if tail.is_empty() {
        Some(if rep.is_empty() { "/".into() } else { String::from(rep) })
    } else {
        Some(alloc::format!("{rep}/{tail}"))
    }
}

/// The folders of the layout as full DOS paths, in [`FOLDERS`] order.
pub fn dos_paths(user: &User) -> Vec<String> {
    FOLDERS.iter().map(|f| f.dos_path(user)).collect()
}

/// Minimum total volume size (bytes) required to stage Windows `C:` (`System32` + `SysWOW64` +
/// stub DLLs + registry hives + headroom). Legacy 8 MiB settings disks cannot hold Poly's NT
/// system DLLs and would fail with `ENOSPC`.
pub const MIN_NT_DISK_BYTES: u64 = 32 << 20;

/// Minimum free space (bytes) required when initializing a fresh `poly/nt` tree on a disk.
pub const MIN_NT_FREE_BYTES: u64 = 24 << 20;

/// Minimum free space (bytes) required on a disk that already contains `poly/nt`.
pub const MIN_NT_EXISTING_FREE_BYTES: u64 = 4 << 20;

/// A writable disk mount considered for storing NT registry hives and `C:`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreMount {
    /// Current VFS mount point path (e.g. `"/"`, `"/mnt"`, `"/winc"`, `"/settings"`).
    pub path: String,
    /// Whether `<mount>/poly` exists.
    pub has_poly: bool,
    /// Whether `<mount>/poly/nt` already exists.
    pub has_nt: bool,
    /// Total volume capacity in bytes.
    pub total_bytes: u64,
    /// Free space on the volume in bytes.
    pub free_bytes: u64,
}

impl StoreMount {
    /// Whether this mount has enough room to safely hold Windows `C:` and registry hives without
    /// running out of space while staging `System32` + `SysWOW64` DLLs.
    pub fn fits_nt(&self) -> bool {
        if !self.has_poly || self.total_bytes < MIN_NT_DISK_BYTES {
            return false;
        }
        if self.has_nt { self.free_bytes >= MIN_NT_EXISTING_FREE_BYTES } else { self.free_bytes >= MIN_NT_FREE_BYTES }
    }
}

/// Relative path below a disk's root where NT registry hives live.
pub const NT_REGISTRY_DIR: &str = "poly/nt/registry";

/// Choose the best writable disk mount for NT registry hives (`<mount>/poly/nt/registry`) and `C:`
/// (`<mount>/poly/nt/c`).
///
/// Prefers mounts that:
/// 1. Have a `<mount>/poly` directory and enough capacity/free space ([`StoreMount::fits_nt`]) so
///    staging `System32` + `SysWOW64` never overflows tiny settings disks (`ENOSPC`).
/// 2. Already have `<mount>/poly/nt` (e.g. a dedicated Windows disk or spacious root disk), then
///    the mount with the most free space (tie-breaking by total capacity).
///
/// Returns the registry directory path (`"<mount>/poly/nt/registry"`, or `"/poly/nt/registry"` when
/// the chosen mount is `"/"`), or `None` to fall back to in-memory `/nt/c`.
pub fn select_nt_store_mount(mounts: &[StoreMount]) -> Option<String> {
    let best = mounts
        .iter()
        .enumerate()
        .filter(|(_, m)| m.fits_nt())
        .max_by(|(i_a, a), (i_b, b)| {
            a.has_nt
                .cmp(&b.has_nt)
                .then_with(|| a.free_bytes.cmp(&b.free_bytes))
                .then_with(|| a.total_bytes.cmp(&b.total_bytes))
                .then_with(|| i_b.cmp(i_a))
        })
        .map(|(_, m)| m)?;
    let base = best.path.trim_end_matches('/');
    Some(alloc::format!("{base}/{NT_REGISTRY_DIR}"))
}
