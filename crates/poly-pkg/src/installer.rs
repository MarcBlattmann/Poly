//! The installer's model (ADR 0132: one installer for every package
//! format; ADR 0173): what its window says about a package file and which
//! command runs next. No I/O: the program (`poly-installer`) reads the
//! file, runs the commands and feeds their output in, so every state is
//! tested on the host.
//!
//! A package goes through: [`Phase::Ready`] (the window says what the
//! package is; **Install** waits for a click), [`Phase::Working`] (`dpkg
//! --configure -a` if the base root's own packages are not configured yet,
//! which is once per disk; `apt-get update` if it has no package lists yet;
//! then `apt-get install` of the file, with the progress `apt` reports),
//! then [`Phase::Done`] or [`Phase::Failed`]. A file that is no package Poly installs stays in
//! [`Phase::Refused`] with the reason.
//!
//! A Windows program (ADR 0230) is shown from its version resource; an
//! installer's **Install** runs it on the NT personality with its own
//! windows ([`Step::Program`]: the program waits for it and every process it
//! started), then the launcher entries are the shortcuts it made. A plain
//! program gets **Run**. Uninstalling a Windows app runs its own uninstaller
//! the same way.

use crate::appimage::Image;
use crate::apt::{self, Progress};
use crate::deb::{self, DebBase, Info};
use crate::flatpak::{self, FlatpakInfo, FlatpakKind};
use crate::format::{self, Format};
use crate::macos::MacPackageInfo;
use crate::rpm::{self, RpmInfo};
use crate::windows::msi::{MsiInfo, MsiPayload};
use crate::windows::program::Program;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// What `polyopen.exe` (ADR 0230: how the window starts a Windows program,
/// through `ShellExecuteExW`) writes when the shell would not start it; the
/// Win32 error follows.
pub const OPEN_FAILED: &str = "polyopen: ShellExecuteExW failed: ";
/// What `polyopen.exe` writes while it waits for what the program started; the
/// number follows, then ` it started`.
pub const OPEN_WAITING: &str = "polyopen: the program has ended; waiting for ";

/// The number of programs a line of `polyopen.exe` says it waits for.
pub fn open_waiting(line: &str) -> Option<usize> {
    line.trim().strip_prefix(OPEN_WAITING)?.split_whitespace().next()?.parse().ok()
}

/// `ERROR_CANCELLED` (`winerror.h`): the user said no to the consent prompt.
pub const ERROR_CANCELLED: u32 = 1223;

/// The descriptor number `apt-get` finds its progress pipe under, unless
/// the program has it under another ([`Installer::status_fd`]).
pub const STATUS_FD: u32 = 3;

/// How many lines of the commands' output are kept (the window shows the
/// last few, a failure's report the last many).
pub const LOG_LINES: usize = 400;

/// A command of an installation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// `dpkg --configure -a`.
    Configure,
    /// `apt-get update`.
    Update,
    /// `flatpak remote-add --if-not-exists ...` (Flathub or RuntimeRepo setup).
    RemoteAdd,
    /// `apt-get install <file>`, `dnf install -y -- <file>`, or `flatpak install -y ...`.
    Install,
    /// `apt-get remove <package>`, `rpm -e -- <package>`, or `flatpak uninstall -y <app-id>`.
    Remove,
    /// `apt-get autoremove`: the packages that only the removed one needed.
    Autoremove,
    /// Take an installed AppImage's files away (the program does it).
    Delete,
    /// Copy an AppImage into the user's folder and add its launcher entry
    /// (the program does it).
    Place,
    /// A Windows installer or uninstaller runs, with its own windows; the
    /// program waits for it and what it started (ADR 0230).
    Program,
}

/// What the window is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    /// Install the package file.
    Install,
    /// Remove an installed app (ADR 0180).
    Uninstall,
    /// Install an AppImage, or run it without (ADR 0180).
    Image,
    /// Run a Windows installer, or a Windows program (ADR 0230).
    Windows,
    /// Install a Windows Installer package (`.msi`).
    Msi,
    /// Install a macOS package (`.pkg`) or disk image (`.dmg`).
    Mac,
    /// Install an RPM package (`.rpm`) into the Fedora base.
    Rpm,
    /// Install a Flatpak app (`.flatpakref`, `.flatpak`) or remote (`.flatpakrepo`).
    Flatpak,
}

/// Where the installer is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The file is not something Poly installs: why.
    Refused(String),
    /// The package is shown; nothing has run.
    Ready,
    /// A command runs.
    Working(Step),
    /// Installed.
    Done,
    /// A command failed: what went wrong.
    Failed(String),
}

/// A button of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Start the installation.
    Install,
    /// Close the window.
    Close,
    /// Start the app that was installed.
    Open,
    /// Remove the app (ADR 0180).
    Uninstall,
    /// Start the AppImage or Windows program from where it is, without
    /// installing it.
    Run,
    /// Stop waiting for the programs a Windows installer left running, and
    /// pick up what it installed.
    Finish,
}

/// What an uninstall removes (ADR 0180).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Removal {
    /// A Debian package (`Installer::package` has what dpkg knows of it).
    Package,
    /// An AppImage Poly installed: its slug ([`crate::appimage::slug`]) and
    /// the size of its file in bytes.
    Image { slug: String, size: u64 },
    /// A Windows app (ADR 0230): its uninstaller's command (the program a
    /// path of Poly's file system), and who made the app.
    Windows { command: Vec<String>, publisher: String, version: String },
    /// A Windows Installer package (`.msi`) unpacked by Poly's installer: its
    /// manifest slug, metadata, and installed size in bytes.
    Msi { slug: String, publisher: String, version: String, size: u64 },
    /// A macOS `.pkg` or `.dmg` app installed into `/Applications` with a
    /// `poly-mac-pkg` receipt.
    Mac { package_id: String, kind: crate::macos::MacKind, version: String, size: u64 },
    /// An RPM package installed into Poly's Fedora base via `dnf`/`rpm`.
    Rpm { name: String, version: String, base_root: String },
    /// A Flatpak app installed via `flatpak`.
    Flatpak { app_id: String, remote: String, branch: String },
}

/// What the program found out about an app to uninstall.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The app's name.
    pub app: String,
    pub removal: Removal,
    /// The package, for [`Removal::Package`].
    pub package: Option<Info>,
    /// The launcher entries that go with it (desktop file ID, name).
    pub apps: Vec<(String, String)>,
}

/// The installer for one package file.
#[derive(Clone, Debug)]
pub struct Installer {
    /// What the window is for.
    pub task: Task,
    /// The package file's absolute path (for an uninstall: the app's
    /// desktop file ID).
    pub path: String,
    /// For an uninstall: the app's name, the window's heading.
    pub title: Option<String>,
    /// For an uninstall: which kind of install it removes.
    pub removal: Option<Removal>,
    /// For an AppImage: what was read from it.
    pub image: Option<Image>,
    /// For a Windows program: what was read from it (ADR 0230).
    pub program: Option<Program>,
    /// For a Windows Installer package (`.msi`): what was read from it.
    pub msi: Option<MsiInfo>,
    /// For a macOS package (`.pkg` or `.dmg`): what was read from it.
    pub mac: Option<MacPackageInfo>,
    /// For an RPM package (`.rpm`): what was read from its headers.
    pub rpm: Option<RpmInfo>,
    /// For a Flatpak descriptor or bundle: what was read from it.
    pub flatpak: Option<FlatpakInfo>,
    /// While a Windows program runs: `Some(n)` once it has ended and `n`
    /// programs it started still run.
    pub waiting: Option<usize>,
    /// What the package says about itself, if it could be read.
    pub package: Option<Info>,
    /// The version of this package installed already, if any.
    pub installed: Option<String>,
    pub phase: Phase,
    /// How far the running command is, 0 to 100, once it says.
    pub percent: Option<u8>,
    /// What the running command is doing, in its words.
    pub activity: String,
    /// The last [`LOG_LINES`] lines the commands wrote.
    pub log: Vec<String>,
    /// The launcher entries the package brought (desktop file ID, name),
    /// known once it is installed.
    pub apps: Vec<(String, String)>,
    /// The descriptor number the commands write their progress to.
    pub status_fd: u32,
    /// Whether the base root has package lists (`apt-get update` ran).
    have_lists: bool,
    /// How many of the base root's packages are not configured yet.
    unconfigured: usize,
    /// How many of them the running `dpkg --configure -a` has started on.
    configured: usize,
}

/// Why the base root cannot install packages at all.
pub const NO_TOOLS: &str = "This Poly disk was made before it could install apps. Start Poly with a fresh disk (Fresh disk in the start menu, or --fresh-disk) to get the package tools.";

impl Installer {
    /// The installer for the file at `path`, from what was read of it:
    /// `head`, its first bytes (at least [`format::HEAD`] and [`deb::HEAD`],
    /// or all of it), and `control`, the control member's bytes if `head`
    /// said where it is ([`deb::control_member`]). `Err` in `head`: why the
    /// file could not be read at all.
    pub fn new(path: &str, head: Result<&[u8], &str>, control: Option<&[u8]>) -> Installer {
        let mut it = Installer {
            task: Task::Install,
            path: path.to_string(),
            title: None,
            removal: None,
            image: None,
            program: None,
            msi: None,
            mac: None,
            rpm: None,
            flatpak: None,
            waiting: None,
            package: None,
            installed: None,
            phase: Phase::Ready,
            percent: None,
            activity: String::new(),
            log: Vec::new(),
            apps: Vec::new(),
            status_fd: STATUS_FD,
            have_lists: false,
            unconfigured: 0,
            configured: 0,
        };
        let head = match head {
            Ok(head) => head,
            Err(why) => {
                it.phase = Phase::Refused(alloc::format!("The file cannot be read: {why}."));
                return it;
            }
        };
        match format::detect(head) {
            Some(Format::Deb) => {}
            Some(other) => {
                let why = other.not_yet().unwrap_or("This file is read by Installer::for_image.");
                it.phase = Phase::Refused(why.to_string());
                return it;
            }
            None => {
                it.phase = Phase::Refused("This file is not an app package Poly knows.".to_string());
                return it;
            }
        }
        let info = deb::control_member(head).and_then(|m| {
            let data = control.ok_or(crate::Error::Truncated)?;
            let files = deb::control_files(&m.name, data)?;
            let (_, text) = files.iter().find(|(n, _)| n == "control").ok_or(crate::Error::NoControl)?;
            Info::parse(core::str::from_utf8(text).map_err(|_| crate::Error::Corrupt)?)
        });
        match info {
            Ok(info) => it.package = Some(info),
            Err(e) => it.phase = Phase::Refused(e.describe().to_string()),
        }
        it
    }

    /// The window for the AppImage at `path`: what was read of it, or why
    /// it cannot be (ADR 0180). **Run** starts it from where it is,
    /// **Install** copies it into the user's folder.
    pub fn for_image(path: &str, image: Result<Image, crate::Error>) -> Installer {
        let mut it = Installer::new(path, Err("nothing to read"), None);
        it.task = Task::Image;
        it.phase = Phase::Ready;
        it.have_lists = true;
        match image {
            Ok(image) => it.image = Some(image),
            Err(e) => it.phase = Phase::Refused(e.describe().to_string()),
        }
        it
    }

    /// The window for the Windows program at `path` (ADR 0230): what was
    /// read of it, or why it cannot be run. An installer gets **Install**, a
    /// plain program **Run**.
    pub fn for_windows(path: &str, program: Result<Program, crate::Error>) -> Installer {
        let mut it = Installer::new(path, Err("nothing to read"), None);
        it.task = Task::Windows;
        it.phase = Phase::Ready;
        it.have_lists = true;
        match program {
            Ok(program) => it.program = Some(program),
            Err(e) => it.phase = Phase::Refused(e.describe().to_string()),
        }
        it
    }

    /// The window for the Windows Installer package (`.msi`) at `path`: what
    /// was read from its database, or why it cannot be installed.
    pub fn for_msi(path: &str, msi: Result<MsiInfo, crate::Error>) -> Installer {
        let mut it = Installer::new(path, Err("nothing to read"), None);
        it.task = Task::Msi;
        it.phase = Phase::Ready;
        it.have_lists = true;
        match msi {
            Ok(msi) => {
                if let MsiPayload::Empty { custom_action_count } = msi.payload {
                    let why = if custom_action_count > 0 {
                        alloc::format!(
                            "This Windows Installer package contains no standard files and relies on {custom_action_count} custom installer {} with no runnable installer Poly can extract.",
                            if custom_action_count == 1 { "action" } else { "actions" }
                        )
                    } else {
                        "This Windows Installer package contains no installable files or applications.".to_string()
                    };
                    it.phase = Phase::Refused(why);
                }
                it.msi = Some(msi);
            }
            Err(e) => it.phase = Phase::Refused(e.describe().to_string()),
        }
        it
    }

    /// The window for the macOS `.pkg` or `.dmg` at `path`: what was read
    /// from its `Info.plist` / metadata, or why it cannot be installed.
    pub fn for_mac(path: &str, mac: Result<MacPackageInfo, crate::Error>) -> Installer {
        let mut it = Installer::new(path, Err("nothing to read"), None);
        it.task = Task::Mac;
        it.phase = Phase::Ready;
        it.have_lists = true;
        match mac {
            Ok(mac) => it.mac = Some(mac),
            Err(e) => it.phase = Phase::Refused(e.describe().to_string()),
        }
        it
    }

    /// The window for the RPM package (`.rpm`) at `path`: what was read from
    /// its binary headers, or why it cannot be installed.
    pub fn for_rpm(path: &str, rpm: Result<RpmInfo, crate::Error>) -> Installer {
        let mut it = Installer::new(path, Err("nothing to read"), None);
        it.task = Task::Rpm;
        it.phase = Phase::Ready;
        it.have_lists = true;
        match rpm {
            Ok(rpm) => it.rpm = Some(rpm),
            Err(e) => it.phase = Phase::Refused(e.describe().to_string()),
        }
        it
    }

    /// The window for the Flatpak descriptor (`.flatpakref` / `.flatpakrepo`)
    /// or single-file bundle (`.flatpak`) at `path`.
    pub fn for_flatpak(path: &str, flatpak: Result<FlatpakInfo, crate::Error>) -> Installer {
        let mut it = Installer::new(path, Err("nothing to read"), None);
        it.task = Task::Flatpak;
        it.phase = Phase::Ready;
        it.have_lists = true;
        match flatpak {
            Ok(flatpak) => it.flatpak = Some(flatpak),
            Err(e) => it.phase = Phase::Refused(e.describe().to_string()),
        }
        it
    }

    /// Target base or sandbox badge shown in the confirmation header.
    pub fn base_badge(&self) -> Option<&'static str> {
        if let Some(p) = &self.package {
            return Some(p.base().badge());
        }
        if self.rpm.is_some() || matches!(self.removal, Some(Removal::Rpm { .. })) {
            return Some("Fedora base");
        }
        if let Some(fp) = &self.flatpak {
            return Some(fp.kind.badge());
        }
        if matches!(self.removal, Some(Removal::Flatpak { .. })) {
            return Some("Flatpak sandbox");
        }
        None
    }

    /// Whether the Windows program installs something (**Install**), not
    /// just runs (**Run**).
    pub fn windows_installer(&self) -> bool {
        self.program.as_ref().is_some_and(|p| p.installer)
    }

    /// While a Windows program runs: it ended and `others` programs it
    /// started still run (`None`: it still runs).
    pub fn waiting_for(&mut self, others: Option<usize>) {
        if self.phase == Phase::Working(Step::Program) {
            self.waiting = others;
        }
    }

    /// The window that uninstalls the app with desktop file ID `id`: what
    /// the program found out about it (`Err`: why it cannot be removed).
    pub fn for_removal(id: &str, plan: Result<Plan, String>) -> Installer {
        let mut it = Installer::new(id, Err("nothing to read"), None);
        it.task = Task::Uninstall;
        it.phase = Phase::Ready;
        match plan {
            Ok(plan) => {
                it.title = Some(plan.app);
                it.removal = Some(plan.removal);
                it.package = plan.package;
                it.apps = plan.apps;
                // The base root's state does not matter for a removal.
                it.have_lists = true;
            }
            Err(why) => it.phase = Phase::Refused(why),
        }
        it
    }

    /// What the base root has: the installed version of this package (from
    /// dpkg's status file), whether `apt-get` is there, whether its package
    /// lists are, and how many of its packages are not configured yet
    /// ([`crate::dpkgdb::unconfigured`]).
    pub fn base_root(&mut self, installed: Option<String>, have_apt: bool, have_lists: bool, unconfigured: usize) {
        self.installed = installed;
        self.have_lists = have_lists;
        self.unconfigured = unconfigured;
        if !have_apt && self.phase == Phase::Ready {
            self.phase = Phase::Refused(NO_TOOLS.to_string());
        }
    }

    /// The package's name as the window's heading: `Package` as written.
    pub fn name(&self) -> &str {
        if let Some(title) = &self.title {
            return title;
        }
        if let Some(image) = &self.image {
            return &image.name;
        }
        if let Some(program) = &self.program {
            return &program.name;
        }
        if let Some(msi) = &self.msi {
            return &msi.name;
        }
        if let Some(mac) = &self.mac {
            return &mac.name;
        }
        if let Some(rpm) = &self.rpm {
            return &rpm.name;
        }
        if let Some(fp) = &self.flatpak {
            return fp.display_name();
        }
        self.package.as_ref().map_or_else(|| file_name(&self.path), |p| p.name.as_str())
    }

    /// The line under the heading: the package's own summary.
    pub fn summary(&self) -> &str {
        if let Some(p) = &self.program {
            return if !p.description.is_empty() && p.description != p.name { &p.description } else { &p.company };
        }
        if let Some(m) = &self.msi {
            return if !m.summary.is_empty() && m.summary != m.name { &m.summary } else { &m.manufacturer };
        }
        if let Some(mac) = &self.mac {
            return &mac.summary;
        }
        if let Some(rpm) = &self.rpm {
            return &rpm.summary;
        }
        if let Some(fp) = &self.flatpak {
            return fp.summary();
        }
        match &self.image {
            Some(image) => image.summary.as_str(),
            None => self.package.as_ref().map_or("", |p| p.summary.as_str()),
        }
    }

    /// The installation failed in a way only the program knows (a file it
    /// could not write): say so.
    pub fn fail(&mut self, why: &str) {
        self.phase = Phase::Failed(why.to_string());
    }

    /// Whether the window is for removing an app.
    pub fn uninstalling(&self) -> bool {
        self.task == Task::Uninstall
    }

    /// The facts the window lists: label and value.
    pub fn facts(&self) -> Vec<(&'static str, String)> {
        if let Some(image) = &self.image {
            let mut out = Vec::new();
            if !image.version.is_empty() {
                out.push(("Version", image.version.clone()));
            }
            out.push(("Size", deb::human_kib(image.size.div_ceil(1024))));
            out.push(("Kind", alloc::format!("Linux app, {}", Format::AppImage.name())));
            return out;
        }
        if let Some(p) = &self.program {
            let mut out = Vec::new();
            if !p.version.is_empty() {
                out.push(("Version", p.version.clone()));
            }
            out.push(("Size", deb::human_kib(p.size.div_ceil(1024))));
            out.push(("Publisher", p.publisher_text()));
            out.push(("Kind", p.kind()));
            return out;
        }
        if let Some(m) = &self.msi {
            let mut out = Vec::new();
            if !m.version.is_empty() {
                out.push(("Version", m.version.clone()));
            }
            let size = if m.installed_size > 0 { m.installed_size } else { m.size };
            out.push(("Size", deb::human_kib(size.div_ceil(1024))));
            if !m.manufacturer.is_empty() {
                out.push(("Publisher", m.manufacturer.clone()));
            }
            out.push(("Kind", m.kind()));
            return out;
        }
        if let Some(mac) = &self.mac {
            let mut out = Vec::new();
            if !mac.version.is_empty() {
                out.push(("Version", mac.version.clone()));
            }
            let size = if mac.installed_size > 0 { mac.installed_size } else { mac.size };
            out.push(("Size", deb::human_kib(size.div_ceil(1024))));
            if !mac.bundle_id.is_empty() {
                out.push(("Bundle ID", mac.bundle_id.clone()));
            }
            out.push(("Kind", mac.kind_label().to_string()));
            return out;
        }
        if let Some(rpm) = &self.rpm {
            let mut out = Vec::new();
            let ver = rpm.full_version();
            if !ver.is_empty() {
                out.push(("Version", ver));
            }
            let size = rpm.size_bytes.unwrap_or(rpm.archive_size);
            if size > 0 {
                out.push(("Size", deb::human_kib(size.div_ceil(1024))));
            }
            if !rpm.publisher().is_empty() {
                out.push(("From", rpm.publisher().to_string()));
            }
            let kind = if rpm.arch.is_empty() {
                alloc::format!("Linux app, {}", Format::Rpm.name())
            } else {
                alloc::format!("Linux app, {} ({})", Format::Rpm.name(), rpm.arch)
            };
            out.push(("Kind", kind));
            out.push(("Base", alloc::format!("Fedora ({})", rpm::FEDORA_BASE_ROOT)));
            if !rpm.requires.is_empty() {
                out.push(("Needs", needs(&rpm.requires)));
            }
            return out;
        }
        if let Some(fp) = &self.flatpak {
            let mut out = Vec::new();
            if !fp.app_id.is_empty() {
                out.push(("App ID", fp.app_id.clone()));
            }
            if !fp.branch.is_empty() {
                out.push(("Branch", fp.branch.clone()));
            }
            if !fp.remote_name.is_empty() {
                out.push(("Remote", fp.remote_name.clone()));
            }
            out.push(("Kind", fp.kind_label().to_string()));
            if fp.kind != FlatpakKind::Repo {
                out.push(("Sandbox", fp.permissions.summary()));
            }
            return out;
        }
        if let Some(Removal::Rpm { version, base_root, .. }) = &self.removal {
            let mut out = Vec::new();
            if !version.is_empty() {
                out.push(("Version", version.clone()));
            }
            out.push(("Base", alloc::format!("Fedora ({base_root})")));
            out.push(("Kind", alloc::format!("Linux app, {}", Format::Rpm.name())));
            return out;
        }
        if let Some(Removal::Flatpak { app_id, remote, branch }) = &self.removal {
            let mut out = Vec::new();
            if !app_id.is_empty() {
                out.push(("App ID", app_id.clone()));
            }
            if !branch.is_empty() {
                out.push(("Branch", branch.clone()));
            }
            if !remote.is_empty() {
                out.push(("Remote", remote.clone()));
            }
            out.push(("Kind", alloc::format!("Linux app, {}", Format::Flatpak.name())));
            return out;
        }
        if let Some(Removal::Windows { publisher, version, .. }) = &self.removal {
            let mut out = Vec::new();
            if !version.is_empty() {
                out.push(("Version", version.clone()));
            }
            if !publisher.is_empty() {
                out.push(("Publisher", publisher.clone()));
            }
            out.push(("Kind", "Windows app".to_string()));
            return out;
        }
        if let Some(Removal::Msi { publisher, version, size, .. }) = &self.removal {
            let mut out = Vec::new();
            if !version.is_empty() {
                out.push(("Version", version.clone()));
            }
            if *size > 0 {
                out.push(("Size", deb::human_kib(size.div_ceil(1024))));
            }
            if !publisher.is_empty() {
                out.push(("Publisher", publisher.clone()));
            }
            out.push(("Kind", "Windows app (MSI)".to_string()));
            return out;
        }
        if let Some(Removal::Mac { package_id, kind, version, size }) = &self.removal {
            let mut out = Vec::new();
            if !version.is_empty() {
                out.push(("Version", version.clone()));
            }
            if *size > 0 {
                out.push(("Size", deb::human_kib(size.div_ceil(1024))));
            }
            if !package_id.is_empty() {
                out.push(("Bundle ID", package_id.clone()));
            }
            out.push(("Kind", kind.installed_label().to_string()));
            return out;
        }
        if let Some(Removal::Image { size, .. }) = &self.removal {
            return alloc::vec![
                ("Size", deb::human_kib(size.div_ceil(1024))),
                ("Kind", alloc::format!("Linux app, {}", Format::AppImage.name())),
            ];
        }
        let Some(p) = &self.package else { return Vec::new() };
        let mut out = alloc::vec![("Version", p.version.clone())];
        if let Some(v) = &self.installed {
            let value = if *v == p.version { alloc::format!("{v} (this version)") } else { v.clone() };
            out.push(("Installed", value));
        }
        if let Some(kib) = p.installed_kib {
            out.push(("Size", deb::human_kib(kib)));
        }
        if !p.publisher().is_empty() {
            out.push(("From", p.publisher().to_string()));
        }
        out.push(("Kind", alloc::format!("Linux app, {} ({})", Format::Deb.name(), p.architecture)));
        if p.base() == DebBase::UbuntuLts && !self.uninstalling() {
            out.push(("Base", alloc::format!("Ubuntu LTS ({})", p.base_root())));
        }
        if !p.depends.is_empty() && !self.uninstalling() {
            out.push(("Needs", needs(&p.depends)));
        }
        out
    }

    /// The sentence under the facts: what happens next, is happening, or
    /// happened.
    pub fn message(&self) -> String {
        if self.uninstalling() {
            return self.removal_message();
        }
        match &self.phase {
            Phase::Refused(why) | Phase::Failed(why) => why.clone(),
            Phase::Ready if self.image.is_some() => {
                "Install copies the app to your user folder and adds it to the launcher and to Applications. Run starts it from where it is."
                    .to_string()
            }
            Phase::Ready if self.windows_installer() => {
                "Install runs this installer as on Windows. Its own windows ask what they need; when it is done, what it installed is in the launcher and in Applications."
                    .to_string()
            }
            Phase::Ready if self.program.is_some() => "Run starts this Windows program. Nothing is installed.".to_string(),
            Phase::Ready if self.msi.as_ref().and_then(MsiInfo::wrapper_exe).is_some() => {
                let exe = self.msi.as_ref().and_then(MsiInfo::wrapper_exe).expect("checked");
                alloc::format!(
                    "This Windows Installer package wraps an embedded installer ({}). Install extracts and runs it as on Windows; when it is done, what it installed is in the launcher and in Applications.",
                    exe.file_name
                )
            }
            Phase::Ready if self.msi.is_some() => {
                "Install unpacks this Windows Installer package into C: and adds its apps to the launcher and to Applications."
                    .to_string()
            }
            Phase::Ready if self.mac.is_some() => {
                "Install copies this macOS app into /Applications and adds it to the launcher and to Applications."
                    .to_string()
            }
            Phase::Ready if self.rpm.is_some() => {
                alloc::format!(
                    "Installing adds the app and what it needs into Poly's Fedora base ({}) using dnf.",
                    rpm::FEDORA_BASE_ROOT
                )
            }
            Phase::Ready if self.flatpak.as_ref().is_some_and(|fp| fp.kind == FlatpakKind::Repo) => {
                "Installing adds this Flatpak software repository to Poly.".to_string()
            }
            Phase::Ready if self.flatpak.is_some() => {
                "Installing sets up Flathub if needed, installs this sandboxed Flatpak app, and adds it to the launcher."
                    .to_string()
            }
            Phase::Ready if self.package.as_ref().is_some_and(|p| p.base() == DebBase::UbuntuLts) => {
                alloc::format!(
                    "Installing adds the app and what it needs into Poly's Ubuntu LTS base ({}).",
                    deb::UBUNTU_LTS_BASE_ROOT
                )
            }
            Phase::Ready => {
                "Installing adds the app and what it needs from Debian's archive to this computer.".to_string()
            }
            Phase::Working(Step::Program) => match self.waiting {
                None => "The installer is running. Follow its own windows; Poly waits until it is done.".to_string(),
                Some(n) => alloc::format!(
                    "The installer has ended. Waiting for {n} program{} it started\u{2026}",
                    if n == 1 { "" } else { "s" }
                ),
            },
            Phase::Working(Step::Configure) if self.activity.is_empty() => {
                "Preparing this computer for Linux apps (once)\u{2026}".to_string()
            }
            Phase::Working(Step::Configure) => alloc::format!("Preparing this computer (once): {}", self.activity),
            Phase::Working(Step::Update) => "Getting the list of Debian's packages\u{2026}".to_string(),
            Phase::Working(Step::RemoteAdd) => "Setting up the Flatpak remote\u{2026}".to_string(),
            Phase::Working(Step::Install) if self.activity.is_empty() => "Installing\u{2026}".to_string(),
            Phase::Working(Step::Place) => "Installing\u{2026}".to_string(),
            // The steps of an uninstall ([`Installer::removal_message`]).
            Phase::Working(_) => self.activity.clone(),
            Phase::Done => match self.apps.first() {
                Some((_, name)) => alloc::format!("{name} is installed. It is in the launcher and in Applications."),
                None if self.program.is_some()
                    || self.msi.as_ref().is_some_and(|m| m.wrapper_exe().is_some()) =>
                {
                    "The installer has ended. It added no app to the launcher.".to_string()
                }
                None if self.msi.is_some() => {
                    let count = self.msi.as_ref().map_or(0, |m| m.file_count);
                    alloc::format!(
                        "Installed {count} {} into C:, but this package provides no launchable application.",
                        if count == 1 { "file" } else { "files" }
                    )
                }
                None => alloc::format!("{} is installed.", self.name()),
            },
        }
    }

    fn removal_message(&self) -> String {
        let app = self.name();
        match &self.phase {
            Phase::Refused(why) | Phase::Failed(why) => why.clone(),
            Phase::Ready => match &self.removal {
                Some(Removal::Windows { .. }) => alloc::format!(
                    "Uninstalling runs {app}'s own uninstaller, as on Windows. Its windows ask what they need; then {app} is gone from the launcher."
                ),
                Some(Removal::Msi { .. }) => alloc::format!(
                    "Uninstalling removes {app} and the files its Windows Installer package installed. Your own files stay."
                ),
                Some(Removal::Mac { .. }) => alloc::format!(
                    "Uninstalling removes {app} from /Applications and deletes its receipt and launcher entry. Your own files stay."
                ),
                Some(Removal::Rpm { .. }) => {
                    alloc::format!("Uninstalling removes {app} from Poly's Fedora base using rpm. Your own files stay.")
                }
                Some(Removal::Flatpak { .. }) => {
                    alloc::format!("Uninstalling removes the sandboxed Flatpak app {app}. Your own files stay.")
                }
                Some(Removal::Image { .. }) => alloc::format!(
                    "Uninstalling removes {app} and its files from your user folder. Your own files stay."
                ),
                _ => alloc::format!(
                    "Uninstalling removes {app} and what only it needed from this computer. Your own files stay."
                ),
            },
            Phase::Working(Step::Autoremove) if self.activity.is_empty() => {
                alloc::format!("Removing what only {app} needed\u{2026}")
            }
            Phase::Working(Step::Autoremove) => self.activity.clone(),
            Phase::Working(Step::Remove) if !self.activity.is_empty() => self.activity.clone(),
            Phase::Working(Step::Program) => match self.waiting {
                None => alloc::format!("{app}'s uninstaller is running. Follow its own windows."),
                Some(_) => alloc::format!("{app}'s uninstaller has ended. Waiting for what it started\u{2026}"),
            },
            Phase::Working(_) => alloc::format!("Removing {app}\u{2026}"),
            Phase::Done => alloc::format!("{app} is uninstalled. It is gone from the launcher and from Applications."),
        }
    }

    /// The window's buttons, the main one last (it is drawn on the right).
    pub fn buttons(&self) -> Vec<(&'static str, Action)> {
        if self.uninstalling() {
            return match &self.phase {
                Phase::Ready => alloc::vec![("Cancel", Action::Close), ("Uninstall", Action::Uninstall)],
                Phase::Working(Step::Program) if self.waiting.is_some() => {
                    alloc::vec![("Stop waiting", Action::Finish)]
                }
                Phase::Working(_) => Vec::new(),
                _ => alloc::vec![("Close", Action::Close)],
            };
        }
        match &self.phase {
            Phase::Refused(_) | Phase::Failed(_) => alloc::vec![("Close", Action::Close)],
            Phase::Ready if self.image.is_some() => {
                alloc::vec![("Cancel", Action::Close), ("Run", Action::Run), ("Install", Action::Install)]
            }
            Phase::Ready
                if self.windows_installer()
                    || self.msi.is_some()
                    || self.mac.is_some()
                    || self.rpm.is_some()
                    || self.flatpak.is_some() =>
            {
                alloc::vec![("Cancel", Action::Close), ("Install", Action::Install)]
            }
            Phase::Ready if self.program.is_some() => alloc::vec![("Cancel", Action::Close), ("Run", Action::Run)],
            Phase::Working(Step::Program) if self.waiting.is_some() => alloc::vec![("Stop waiting", Action::Finish)],
            Phase::Ready => {
                let same = self.package.as_ref().is_some_and(|p| self.installed.as_deref() == Some(p.version.as_str()));
                alloc::vec![
                    ("Cancel", Action::Close),
                    (if same { "Install again" } else { "Install" }, Action::Install)
                ]
            }
            Phase::Working(_) => Vec::new(),
            Phase::Done if self.apps.is_empty() => alloc::vec![("Close", Action::Close)],
            Phase::Done => alloc::vec![("Close", Action::Close), ("Open", Action::Open)],
        }
    }

    /// Whether a command runs (the window cannot be closed meanwhile:
    /// `dpkg` must not be cut off half way).
    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Working(_))
    }

    fn command(&self, step: Step) -> Vec<String> {
        if let Some(fp) = &self.flatpak {
            let plan = flatpak::plan_install(&self.path, fp);
            return match step {
                Step::RemoteAdd => plan.remote_add_cmd,
                Step::Install => plan.install_cmd,
                _ => Vec::new(),
            };
        }
        if self.rpm.is_some() {
            return match step {
                Step::Install => rpm::install_command(&self.path),
                _ => Vec::new(),
            };
        }
        if let Some(Removal::Rpm { name, .. }) = &self.removal {
            return match step {
                Step::Remove => rpm::uninstall_command(name),
                _ => Vec::new(),
            };
        }
        if let Some(Removal::Flatpak { app_id, .. }) = &self.removal {
            return match step {
                Step::Remove => flatpak::uninstall_command(app_id),
                _ => Vec::new(),
            };
        }
        match step {
            Step::Configure => apt::configure(),
            Step::Update => apt::update(self.status_fd),
            Step::Install => apt::install(&self.path, self.status_fd),
            Step::Remove => apt::remove(self.package.as_ref().map_or("", |p| p.name.as_str()), self.status_fd),
            Step::Autoremove => apt::autoremove(self.status_fd),
            // The program does it.
            Step::RemoteAdd | Step::Delete | Step::Place | Step::Program => Vec::new(),
        }
    }

    /// The step after `done` (`None`: the first), if one is left.
    fn next_step(&self, done: Option<Step>) -> Option<Step> {
        let all: Vec<(Step, bool)> = match &self.removal {
            None if self.msi.as_ref().is_some_and(|m| m.wrapper_exe().is_some()) => {
                alloc::vec![(Step::Program, true)]
            }
            None if self.image.is_some() || self.msi.is_some() || self.mac.is_some() => {
                alloc::vec![(Step::Place, true)]
            }
            None if self.rpm.is_some() => alloc::vec![(Step::Install, true)],
            None if self.flatpak.is_some() => {
                let fp = self.flatpak.as_ref().expect("checked");
                let plan = flatpak::plan_install(&self.path, fp);
                alloc::vec![
                    (Step::RemoteAdd, plan.needs_remote_setup && fp.kind != FlatpakKind::Repo),
                    (Step::Install, true)
                ]
            }
            None if self.program.is_some() => alloc::vec![(Step::Program, self.windows_installer())],
            None => alloc::vec![
                (Step::Configure, self.unconfigured > 0),
                (Step::Update, !self.have_lists),
                (Step::Install, true)
            ],
            Some(Removal::Package) => alloc::vec![(Step::Remove, true), (Step::Autoremove, true)],
            Some(Removal::Rpm { .. } | Removal::Flatpak { .. }) => alloc::vec![(Step::Remove, true)],
            Some(Removal::Image { .. } | Removal::Msi { .. } | Removal::Mac { .. }) => {
                alloc::vec![(Step::Delete, true)]
            }
            Some(Removal::Windows { .. }) => alloc::vec![(Step::Program, true)],
        };
        let from = done.map_or(0, |d| all.iter().position(|(s, _)| *s == d).map_or(all.len(), |i| i + 1));
        all[from..].iter().find(|(_, needed)| *needed).map(|(s, _)| *s)
    }

    fn begin(&mut self, step: Step) -> Vec<String> {
        self.phase = Phase::Working(step);
        self.percent = None;
        self.waiting = None;
        self.activity.clear();
        self.command(step)
    }

    /// **Install** was clicked: the first command to run, if the package
    /// can be installed.
    pub fn start(&mut self) -> Option<Vec<String>> {
        let known = self.package.is_some()
            || self.image.is_some()
            || self.msi.is_some()
            || self.mac.is_some()
            || self.rpm.is_some()
            || self.flatpak.is_some()
            || self.windows_installer()
            || matches!(
                self.removal,
                Some(
                    Removal::Image { .. }
                        | Removal::Windows { .. }
                        | Removal::Msi { .. }
                        | Removal::Mac { .. }
                        | Removal::Rpm { .. }
                        | Removal::Flatpak { .. }
                )
            );
        if self.phase != Phase::Ready || !known {
            return None;
        }
        let first = self.next_step(None)?;
        Some(self.begin(first))
    }

    /// The running command wrote `line` (its output or error stream).
    pub fn output(&mut self, line: &str) {
        let line = line.trim_end();
        if line.is_empty() {
            return;
        }
        if self.log.len() == LOG_LINES {
            self.log.remove(0);
        }
        self.log.push(line.to_string());
        // dpkg configuring the base root says which package it is at.
        if self.phase == Phase::Working(Step::Configure)
            && let Some(package) = apt::setting_up(line)
        {
            self.configured += 1;
            self.activity = package.to_string();
            let total = self.unconfigured.max(self.configured) as u64;
            self.percent = Some((self.configured as u64 * 100 / total).min(99) as u8);
        }
    }

    /// The running command wrote `line` to its status descriptor.
    pub fn status(&mut self, line: &str) {
        let Phase::Working(step) = self.phase else { return };
        match apt::parse_status(line) {
            // The download is the first third of an installation, `dpkg`'s
            // work the rest; an update is all download.
            Some(Progress::Download { percent, text }) => {
                self.percent = Some(if step == Step::Install { percent / 3 } else { percent });
                self.activity = alloc::format!("Downloading: {}", text.trim());
            }
            // A removal is two commands, a half of the bar each.
            Some(Progress::Install { percent, text }) if self.uninstalling() => {
                let half = (u32::from(percent.min(100)) / 2) as u8;
                self.percent = Some(if step == Step::Autoremove { 50 + half } else { half });
                self.activity = text.trim().to_string();
            }
            Some(Progress::Install { percent, text }) => {
                self.percent = Some(33 + (u32::from(percent) * 67 / 100) as u8);
                self.activity = text.trim().to_string();
            }
            Some(Progress::Error { package, text }) => self.output(&alloc::format!("E: {package}: {text}")),
            None => {}
        }
    }

    /// The running command ended (`ok`: with exit status 0). Returns the
    /// next command, if there is one. After the last, `apps` (the launcher
    /// entries the package brought: desktop file ID and name) says what
    /// **Open** starts.
    pub fn finished(&mut self, ok: bool, apps: impl FnOnce(&str) -> Vec<(String, String)>) -> Option<Vec<String>> {
        let Phase::Working(step) = self.phase else { return None };
        self.waiting = None;
        if step == Step::Program {
            return self.program_ended(ok, apps);
        }
        if !ok {
            let what = match step {
                Step::Configure => "This computer could not be prepared for Linux apps",
                Step::Update => "The list of Debian's packages could not be downloaded",
                Step::RemoteAdd => "The Flatpak remote could not be added",
                Step::Install => "The app could not be installed",
                Step::Remove => "The app could not be uninstalled",
                Step::Autoremove => "What only the app needed could not be removed",
                Step::Delete => "The app's files could not be removed",
                Step::Place | Step::Program => "The app could not be installed",
            };
            let lines: Vec<&str> = self.log.iter().map(String::as_str).collect();
            let why = match (step, apt::dpkg_error(&lines), apt::error_line(lines.iter().copied())) {
                // apt's own last word about a failed dpkg run names no cause.
                (Step::Configure, Some(dpkg), _) | (_, Some(dpkg), None) => dpkg,
                (_, _, Some(apt)) => apt.to_string(),
                _ => "the package tools stopped".to_string(),
            };
            self.phase = Phase::Failed(alloc::format!("{what}: {why}."));
            return None;
        }
        match step {
            Step::Configure | Step::Update | Step::RemoteAdd => {
                if step == Step::Configure {
                    self.unconfigured = 0;
                } else if step == Step::Update {
                    self.have_lists = true;
                }
                let next = self.next_step(Some(step))?;
                Some(self.begin(next))
            }
            Step::Remove | Step::Autoremove => match self.next_step(Some(step)) {
                Some(next) => Some(self.begin(next)),
                None => {
                    self.percent = Some(100);
                    self.installed = None;
                    self.phase = Phase::Done;
                    None
                }
            },
            Step::Delete => {
                self.percent = Some(100);
                self.phase = Phase::Done;
                None
            }
            Step::Install | Step::Place | Step::Program => {
                let name = self
                    .package
                    .as_ref()
                    .map(|p| p.name.clone())
                    .or_else(|| self.rpm.as_ref().map(|r| r.name.clone()))
                    .or_else(|| self.flatpak.as_ref().map(|f| f.app_id.clone()))
                    .unwrap_or_default();
                self.apps = apps(&name);
                self.installed = self
                    .package
                    .as_ref()
                    .map(|p| p.version.clone())
                    .or_else(|| self.rpm.as_ref().map(RpmInfo::full_version).filter(|v| !v.is_empty()))
                    .or_else(|| self.flatpak.as_ref().map(|f| f.branch.clone()).filter(|v| !v.is_empty()))
                    .or_else(|| self.msi.as_ref().filter(|m| !m.version.is_empty()).map(|m| m.version.clone()))
                    .or_else(|| self.mac.as_ref().filter(|m| !m.version.is_empty()).map(|m| m.version.clone()));
                self.percent = Some(100);
                self.phase = Phase::Done;
                None
            }
        }
    }
}

impl Installer {
    /// A Windows installer or uninstaller and what it started have ended
    /// (`ok`: with exit code 0). `apps` gives, for an installation, the
    /// launcher entries made from its shortcuts; for an uninstall, the
    /// app's entries that are still there.
    fn program_ended(&mut self, ok: bool, apps: impl FnOnce(&str) -> Vec<(String, String)>) -> Option<Vec<String>> {
        let found = apps(self.name());
        self.percent = Some(100);
        // The shell did not start it at all: why, in words.
        let refused =
            self.log.iter().rev().find_map(|l| l.trim().strip_prefix(OPEN_FAILED)?.trim().parse::<u32>().ok());
        if let Some(error) = refused.filter(|_| !ok) {
            let what = if self.uninstalling() {
                alloc::format!("{}'s uninstaller", self.name())
            } else {
                self.name().to_string()
            };
            self.phase = Phase::Failed(if error == ERROR_CANCELLED {
                alloc::format!("{what} did not run: it asks for administrator rights, and they were not given.")
            } else {
                alloc::format!("{what} could not be started (Windows error {error}).")
            });
            return None;
        }
        if self.uninstalling() {
            if found.is_empty() {
                self.phase = Phase::Done;
            } else {
                self.phase = Phase::Failed(alloc::format!(
                    "The uninstaller has ended, but {} is still installed{}.",
                    self.name(),
                    if ok { "" } else { " (it reported an error)" }
                ));
            }
            return None;
        }
        if found.is_empty() && !ok {
            self.phase = Phase::Failed(
                "The installer ended with an error and installed no app. Its own windows said why.".to_string(),
            );
            return None;
        }
        self.apps = found;
        self.installed = self
            .program
            .as_ref()
            .map(|p| p.version.clone())
            .or_else(|| self.msi.as_ref().filter(|m| !m.version.is_empty()).map(|m| m.version.clone()));
        self.phase = Phase::Done;
        None
    }
}

/// The dependencies as a short list: the first few names and how many more.
fn needs(depends: &[String]) -> String {
    const SHOWN: usize = 4;
    let mut text = depends.iter().take(SHOWN).map(String::as_str).collect::<Vec<_>>().join(", ");
    if depends.len() > SHOWN {
        text.push_str(&alloc::format!(" and {} more", depends.len() - SHOWN));
    }
    text
}

/// The last component of a path.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').find(|s| !s.is_empty()).unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ar;
    use crate::windows::program::Program;

    const CONTROL: &[u8] = b"Package: galculator\nVersion: 2.1.4-2\nArchitecture: amd64\n\
Maintainer: Debian QA Group <packages@qa.debian.org>\nInstalled-Size: 1297\n\
Depends: libc6 (>= 2.34), libgdk-pixbuf-2.0-0, libglib2.0-0t64, libgtk-3-0t64, libpango-1.0-0, libx\n\
Description: scientific calculator\n A GTK 3 calculator.\n";

    fn package() -> (Vec<u8>, Vec<u8>) {
        let deb = deb::build(&[("control", CONTROL)], &[("usr/bin/galculator", b"\x7fELF")]);
        let m = deb::control_member(&deb).unwrap();
        let control = ar::data(&deb, &m).unwrap().to_vec();
        (deb, control)
    }

    fn ready() -> Installer {
        let (deb, control) = package();
        let mut it = Installer::new("/home/poly/Downloads/galculator_2.1.4-2_amd64.deb", Ok(&deb), Some(&control));
        it.base_root(None, true, false, 0);
        it
    }

    #[test]
    fn the_window_says_what_the_package_is() {
        let it = ready();
        assert_eq!(it.phase, Phase::Ready);
        assert_eq!(it.name(), "galculator");
        assert_eq!(it.summary(), "scientific calculator");
        assert_eq!(
            it.facts(),
            [
                ("Version", "2.1.4-2".to_string()),
                ("Size", "1.2 MB".to_string()),
                ("From", "Debian QA Group".to_string()),
                ("Kind", "Linux app, Debian package (amd64)".to_string()),
                ("Needs", "libc6, libgdk-pixbuf-2.0-0, libglib2.0-0t64, libgtk-3-0t64 and 2 more".to_string()),
            ]
        );
        assert_eq!(it.buttons(), [("Cancel", Action::Close), ("Install", Action::Install)]);
        assert!(!it.busy());
    }

    #[test]
    fn the_first_install_fetches_the_lists_then_installs() {
        let mut it = ready();
        let update = it.start().unwrap();
        assert_eq!(update.last().map(String::as_str), Some("update"));
        assert_eq!(it.phase, Phase::Working(Step::Update));
        assert!(it.busy() && it.buttons().is_empty());
        // A second click does nothing.
        assert_eq!(it.start(), None);
        it.status("dlstatus:1:50.0:Retrieving file 1 of 2");
        assert_eq!(it.percent, Some(50));
        let install = it.finished(true, |_| Vec::new()).unwrap();
        assert_eq!(install.last().map(String::as_str), Some("/home/poly/Downloads/galculator_2.1.4-2_amd64.deb"));
        assert_eq!(it.phase, Phase::Working(Step::Install));
        assert_eq!(it.percent, None, "a new command starts from nothing");
        it.status("dlstatus:1:90:Retrieving file 3 of 3");
        assert_eq!(it.percent, Some(30));
        it.status("pmstatus:galculator:50.0:Unpacking galculator (amd64)");
        assert_eq!((it.percent, it.message().as_str()), (Some(66), "Unpacking galculator (amd64)"));
        it.output("Setting up galculator (2.1.4-2) ...\n");
        let next = it.finished(true, |name| {
            assert_eq!(name, "galculator");
            alloc::vec![("galculator.desktop".to_string(), "Galculator".to_string())]
        });
        assert_eq!(next, None);
        assert_eq!(it.phase, Phase::Done);
        assert_eq!(it.percent, Some(100));
        assert_eq!(it.message(), "Galculator is installed. It is in the launcher and in Applications.");
        assert_eq!(it.buttons(), [("Close", Action::Close), ("Open", Action::Open)]);
        assert_eq!(it.installed.as_deref(), Some("2.1.4-2"));
    }

    #[test]
    fn with_the_lists_there_it_installs_at_once() {
        let (deb, control) = package();
        let mut it = Installer::new("/tmp/g.deb", Ok(&deb), Some(&control));
        it.base_root(Some("2.1.4-2".into()), true, true, 0);
        assert_eq!(it.buttons()[1], ("Install again", Action::Install));
        assert!(it.facts().contains(&("Installed", "2.1.4-2 (this version)".to_string())));
        let cmd = it.start().unwrap();
        assert!(cmd.contains(&"install".to_string()));
        assert_eq!(it.phase, Phase::Working(Step::Install));
        // A package without a launcher entry is still done.
        it.finished(true, |_| Vec::new());
        assert_eq!(it.message(), "galculator is installed.");
        assert_eq!(it.buttons(), [("Close", Action::Close)]);
    }

    #[test]
    fn a_failure_says_what_apt_said() {
        let mut it = ready();
        it.start();
        it.output("Err:1 http://snapshot.debian.org trixie InRelease");
        it.output("E: Failed to fetch http://snapshot.debian.org/x  Temporary failure resolving 'snapshot.debian.org'");
        assert_eq!(it.finished(false, |_| Vec::new()), None);
        let Phase::Failed(why) = &it.phase else { panic!("{:?}", it.phase) };
        assert!(why.starts_with("The list of Debian's packages could not be downloaded: Failed to fetch"), "{why}");
        assert!(why.ends_with("'snapshot.debian.org'."), "{why}");
        assert_eq!(it.buttons(), [("Close", Action::Close)]);
        assert_eq!(it.start(), None);

        let (deb, control) = package();
        let mut it = Installer::new("/tmp/g.deb", Ok(&deb), Some(&control));
        it.base_root(None, true, true, 0);
        it.start();
        it.status("pmerror:galculator:40:dependency problems - leaving unconfigured");
        it.finished(false, |_| Vec::new());
        assert_eq!(
            it.phase,
            Phase::Failed(
                "The app could not be installed: galculator: dependency problems - leaving unconfigured.".into()
            )
        );
    }

    #[test]
    fn other_files_are_refused_with_the_reason() {
        let snap = b"hsqs\x07\x00\x00\x00";
        let it = Installer::new("/tmp/app.snap", Ok(snap), None);
        assert!(matches!(&it.phase, Phase::Refused(why) if why.contains("Snap")));
        assert_eq!(it.name(), "app.snap");
        assert_eq!(it.buttons(), [("Close", Action::Close)]);
        assert!(it.facts().is_empty());

        let it = Installer::new("/tmp/notes.txt", Ok(b"hello"), None);
        assert_eq!(it.phase, Phase::Refused("This file is not an app package Poly knows.".into()));

        let it = Installer::new("/tmp/gone.deb", Err("no such file"), None);
        assert_eq!(it.phase, Phase::Refused("The file cannot be read: no such file.".into()));

        // A download that was cut off.
        let (deb, _) = package();
        let it = Installer::new("/tmp/cut.deb", Ok(&deb[..200]), None);
        assert_eq!(it.phase, Phase::Refused(crate::Error::Truncated.describe().into()));

        // A disk without the package tools.
        let mut it = ready();
        it.base_root(None, false, false, 0);
        assert_eq!(it.phase, Phase::Refused(NO_TOOLS.into()));
        assert_eq!(it.start(), None);
    }

    #[test]
    fn a_new_disk_is_configured_first_once() {
        let (deb, control) = package();
        let mut it = Installer::new("/tmp/g.deb", Ok(&deb), Some(&control));
        it.status_fd = 9;
        it.base_root(None, true, false, 4);
        assert_eq!(it.start().unwrap(), apt::configure());
        assert_eq!(it.phase, Phase::Working(Step::Configure));
        assert!(it.message().starts_with("Preparing this computer for Linux apps"));
        it.output("Setting up libc-bin (2.41-12+deb13u4) ...");
        it.output(
            "update-alternatives: using /usr/bin/which.debianutils to provide /usr/bin/which (which) in auto mode",
        );
        it.output("Setting up debianutils (5.23.2) ...");
        assert_eq!((it.percent, it.message().as_str()), (Some(50), "Preparing this computer (once): debianutils"));
        // Then the lists, then the package, with the program's descriptor.
        let update = it.finished(true, |_| Vec::new()).unwrap();
        assert!(update.contains(&"APT::Status-Fd=9".to_string()) && update.contains(&"update".to_string()));
        let install = it.finished(true, |_| Vec::new()).unwrap();
        assert!(install.contains(&"install".to_string()));
        assert_eq!(it.finished(true, |_| Vec::new()), None);
        assert_eq!(it.phase, Phase::Done);

        // A script that fails stops everything, with dpkg's words.
        let mut it = Installer::new("/tmp/g.deb", Ok(&deb), Some(&control));
        it.base_root(None, true, true, 2);
        it.start();
        it.output("Setting up base-files (13.8+deb13u7) ...");
        it.output("chown: invalid group: 'root:mail'");
        it.output("dpkg: error processing package base-files (--configure):");
        it.output(" installed base-files package post-installation script subprocess returned error exit status 1");
        assert_eq!(it.finished(false, |_| Vec::new()), None);
        assert_eq!(
            it.phase,
            Phase::Failed(
                "This computer could not be prepared for Linux apps: base-files could not be set up (chown: invalid group: 'root:mail')."
                    .into()
            )
        );
    }

    fn galculator_plan() -> Plan {
        let info = Info::parse("Package: galculator\nVersion: 2.1.4-2\nArchitecture: amd64\nMaintainer: Debian QA Group <packages@qa.debian.org>\nInstalled-Size: 1297\nDescription: scientific calculator\n A GTK 3 calculator.\n").unwrap();
        Plan {
            app: "Galculator".into(),
            removal: Removal::Package,
            package: Some(info),
            apps: alloc::vec![("galculator.desktop".to_string(), "Galculator".to_string())],
        }
    }

    #[test]
    fn an_uninstall_asks_first_then_removes_then_autoremoves() {
        let mut it = Installer::for_removal("galculator.desktop", Ok(galculator_plan()));
        it.status_fd = 5;
        assert_eq!(it.phase, Phase::Ready);
        assert!(it.uninstalling());
        assert_eq!((it.name(), it.summary()), ("Galculator", "scientific calculator"));
        assert_eq!(
            it.facts(),
            [
                ("Version", "2.1.4-2".to_string()),
                ("Size", "1.2 MB".to_string()),
                ("From", "Debian QA Group".to_string()),
                ("Kind", "Linux app, Debian package (amd64)".to_string()),
            ]
        );
        assert_eq!(
            it.message(),
            "Uninstalling removes Galculator and what only it needed from this computer. Your own files stay."
        );
        assert_eq!(it.buttons(), [("Cancel", Action::Close), ("Uninstall", Action::Uninstall)]);
        // Nothing happened yet; a click starts apt's remove.
        let remove = it.start().unwrap();
        assert_eq!(&remove[remove.len() - 3..], ["remove", "--", "galculator"]);
        assert!(remove.contains(&"APT::Status-Fd=5".to_string()));
        assert_eq!(it.phase, Phase::Working(Step::Remove));
        assert!(it.busy() && it.buttons().is_empty());
        assert_eq!(it.message(), "Removing Galculator\u{2026}");
        it.status("pmstatus:galculator:50.0:Removing galculator (amd64)");
        assert_eq!((it.percent, it.message().as_str()), (Some(25), "Removing galculator (amd64)"));
        // Then what only it needed.
        let auto = it.finished(true, |_| panic!("nothing is read after a removal")).unwrap();
        assert_eq!(auto.last().map(String::as_str), Some("autoremove"));
        assert_eq!(it.phase, Phase::Working(Step::Autoremove));
        assert_eq!(it.message(), "Removing what only Galculator needed\u{2026}");
        it.status("pmstatus:libquadmath0:100.0:Removing libquadmath0:amd64 (amd64)");
        assert_eq!(it.percent, Some(100));
        assert_eq!(it.finished(true, |_| panic!("nothing is read after a removal")), None);
        assert_eq!(it.phase, Phase::Done);
        assert_eq!(it.message(), "Galculator is uninstalled. It is gone from the launcher and from Applications.");
        assert_eq!(it.buttons(), [("Close", Action::Close)]);
        assert_eq!(it.installed, None);
        // The launcher entries that went stay known, for the desktop's rescan.
        assert_eq!(it.apps, [("galculator.desktop".to_string(), "Galculator".to_string())]);
    }

    #[test]
    fn an_uninstall_that_apt_refuses_says_why() {
        let mut it = Installer::for_removal("galculator.desktop", Ok(galculator_plan()));
        it.start();
        it.output("E: Could not get lock /var/lib/dpkg/lock-frontend");
        assert_eq!(it.finished(false, |_| Vec::new()), None);
        assert_eq!(
            it.phase,
            Phase::Failed("The app could not be uninstalled: Could not get lock /var/lib/dpkg/lock-frontend.".into())
        );
        assert_eq!(it.buttons(), [("Close", Action::Close)]);
        // The first command failing leaves the second unstarted.
        assert_eq!(it.start(), None);
    }

    #[test]
    fn an_app_that_cannot_be_uninstalled_is_refused_with_the_reason() {
        let it = Installer::for_removal("chromium.desktop", Err("chromium is part of Poly's base system.".into()));
        assert!(it.uninstalling());
        assert_eq!(it.phase, Phase::Refused("chromium is part of Poly's base system.".into()));
        assert_eq!(it.message(), "chromium is part of Poly's base system.");
        assert_eq!(it.buttons(), [("Close", Action::Close)]);
        assert!(it.facts().is_empty());
        let mut it = it;
        assert_eq!(it.start(), None);
    }

    #[test]
    fn an_appimage_is_removed_by_the_program_in_one_step() {
        let plan = Plan {
            app: "Hello Pixels".into(),
            removal: Removal::Image { slug: "hello-pixels".into(), size: 5_000_000 },
            package: None,
            apps: alloc::vec![("poly-appimage-hello-pixels.desktop".to_string(), "Hello Pixels".to_string())],
        };
        let mut it = Installer::for_removal("poly-appimage-hello-pixels.desktop", Ok(plan));
        assert_eq!(it.facts(), [("Size", "4.7 MB".to_string()), ("Kind", "Linux app, AppImage".to_string())]);
        assert_eq!(
            it.message(),
            "Uninstalling removes Hello Pixels and its files from your user folder. Your own files stay."
        );
        // No command: the program deletes the files itself.
        assert_eq!(it.start(), Some(Vec::new()));
        assert_eq!(it.phase, Phase::Working(Step::Delete));
        assert_eq!(it.message(), "Removing Hello Pixels\u{2026}");
        assert_eq!(it.finished(true, |_| Vec::new()), None);
        assert_eq!(it.phase, Phase::Done);
        assert_eq!(it.percent, Some(100));
        // A failure to delete is the program's words.
        let plan = Plan {
            app: "X".into(),
            removal: Removal::Image { slug: "x".into(), size: 1 },
            package: None,
            apps: Vec::new(),
        };
        let mut it = Installer::for_removal("poly-appimage-x.desktop", Ok(plan));
        it.start();
        it.output("E: /home/poly/.local/share/poly/appimages/x: Permission denied");
        it.finished(false, |_| Vec::new());
        assert_eq!(
            it.phase,
            Phase::Failed(
                "The app's files could not be removed: /home/poly/.local/share/poly/appimages/x: Permission denied."
                    .into()
            )
        );
    }

    fn hello_image() -> Image {
        Image {
            name: "Hello Pixels".into(),
            summary: "Draws a few pixels".into(),
            version: "1.2.3".into(),
            desktop: String::new(),
            icon: None,
            size: 5_000_000,
        }
    }

    #[test]
    fn an_appimage_is_run_or_installed_in_one_step_done_by_the_program() {
        let mut it = Installer::for_image("/home/poly/Downloads/Hello.AppImage", Ok(hello_image()));
        assert!(!it.uninstalling());
        assert_eq!((it.name(), it.summary()), ("Hello Pixels", "Draws a few pixels"));
        assert_eq!(
            it.facts(),
            [
                ("Version", "1.2.3".to_string()),
                ("Size", "4.7 MB".to_string()),
                ("Kind", "Linux app, AppImage".to_string())
            ]
        );
        assert_eq!(it.buttons(), [("Cancel", Action::Close), ("Run", Action::Run), ("Install", Action::Install)]);
        assert!(it.message().starts_with("Install copies the app to your user folder"));
        // Install: no command, the program places the files.
        assert_eq!(it.start(), Some(Vec::new()));
        assert_eq!(it.phase, Phase::Working(Step::Place));
        assert!(it.buttons().is_empty() && it.busy());
        assert_eq!(it.message(), "Installing\u{2026}");
        let id = "poly-appimage-hello-pixels.desktop".to_string();
        assert_eq!(it.finished(true, |_| alloc::vec![(id.clone(), "Hello Pixels".to_string())]), None);
        assert_eq!(it.phase, Phase::Done);
        assert_eq!(it.message(), "Hello Pixels is installed. It is in the launcher and in Applications.");
        assert_eq!(it.buttons(), [("Close", Action::Close), ("Open", Action::Open)]);
        assert_eq!(it.apps[0].0, id);
        // An AppImage that cannot be read is refused with the reason.
        let it = Installer::for_image("/tmp/old.AppImage", Err(crate::Error::OldAppImage));
        assert_eq!(it.phase, Phase::Refused(crate::Error::OldAppImage.describe().into()));
        assert_eq!(it.buttons(), [("Close", Action::Close)]);
        assert_eq!(it.name(), "old.AppImage");
        // The program's own failure.
        let mut it = Installer::for_image("/tmp/a.AppImage", Ok(hello_image()));
        it.start();
        it.output("E: /root/.local/share/poly: No space left on device");
        it.finished(false, |_| Vec::new());
        assert_eq!(
            it.phase,
            Phase::Failed("The app could not be installed: /root/.local/share/poly: No space left on device.".into())
        );
    }

    #[test]
    fn the_log_keeps_the_last_lines() {
        let mut it = ready();
        for i in 0..LOG_LINES + 5 {
            it.output(&alloc::format!("line {i}"));
        }
        it.output("   \n");
        assert_eq!(it.log.len(), LOG_LINES);
        assert_eq!(it.log[0], "line 5");
    }
    fn setup_program(installer: bool) -> Program {
        Program {
            name: "Example Browser".into(),
            description: "Example Browser Installer".into(),
            company: "Example Corp".into(),
            version: "157.0.8103.38".into(),
            size: 13 * 1024 * 1024,
            bits: 32,
            gui: true,
            installer,
            signed: true,
            publisher: None,
            icon: None,
        }
    }

    #[test]
    fn a_windows_installer_runs_waits_and_picks_up_its_shortcuts() {
        let mut it = Installer::for_windows("/root/Downloads/ExampleSetup.exe", Ok(setup_program(true)));
        assert_eq!(it.task, Task::Windows);
        assert_eq!((it.name(), it.summary()), ("Example Browser", "Example Browser Installer"));
        assert_eq!(
            it.facts(),
            [
                ("Version", "157.0.8103.38".to_string()),
                ("Size", "13.0 MB".to_string()),
                ("Publisher", "Unknown publisher (signed)".to_string()),
                ("Kind", "Windows installer (32-bit)".to_string()),
            ]
        );
        assert_eq!(it.buttons(), [("Cancel", Action::Close), ("Install", Action::Install)]);
        assert!(it.message().starts_with("Install runs this installer as on Windows."));
        // Install: the program runs it (no command line of the model's).
        assert_eq!(it.start(), Some(Vec::new()));
        assert_eq!(it.phase, Phase::Working(Step::Program));
        assert!(it.busy() && it.buttons().is_empty());
        assert!(it.message().starts_with("The installer is running."));
        // It ended; two programs it started still run.
        it.waiting_for(Some(2));
        assert_eq!(it.message(), "The installer has ended. Waiting for 2 programs it started\u{2026}");
        assert_eq!(it.buttons(), [("Stop waiting", Action::Finish)]);
        it.waiting_for(Some(1));
        assert!(it.message().contains("1 program it started"));
        // All ended: its shortcuts are the launcher's entries.
        let id = "poly-windows-example-browser.desktop".to_string();
        assert_eq!(
            it.finished(true, |name| {
                assert_eq!(name, "Example Browser");
                alloc::vec![(id.clone(), "Example Browser".to_string())]
            }),
            None
        );
        assert_eq!(it.phase, Phase::Done);
        assert_eq!(it.waiting, None);
        assert_eq!(it.message(), "Example Browser is installed. It is in the launcher and in Applications.");
        assert_eq!(it.buttons(), [("Close", Action::Close), ("Open", Action::Open)]);
        assert_eq!(it.installed.as_deref(), Some("157.0.8103.38"));
    }

    #[test]
    fn an_installer_that_adds_nothing_or_fails() {
        // A non-zero exit with shortcuts made still installed them.
        let mut it = Installer::for_windows("/x/Setup.exe", Ok(setup_program(true)));
        it.start();
        it.finished(false, |_| alloc::vec![("poly-windows-x.desktop".to_string(), "X".to_string())]);
        assert_eq!(it.phase, Phase::Done);
        // Exit 0 and nothing made: done, said so.
        let mut it = Installer::for_windows("/x/Setup.exe", Ok(setup_program(true)));
        it.start();
        it.finished(true, |_| Vec::new());
        assert_eq!(it.phase, Phase::Done);
        assert_eq!(it.message(), "The installer has ended. It added no app to the launcher.");
        assert_eq!(it.buttons(), [("Close", Action::Close)]);
        // An error and nothing made (the user cancelled it): failed.
        let mut it = Installer::for_windows("/x/Setup.exe", Ok(setup_program(true)));
        it.start();
        it.finished(false, |_| Vec::new());
        assert!(matches!(&it.phase, Phase::Failed(why) if why.contains("installed no app")));
    }

    #[test]
    fn a_plain_windows_program_is_only_run() {
        let mut p = setup_program(false);
        p.description = p.name.clone();
        let mut it = Installer::for_windows("/x/tool.exe", Ok(p));
        assert_eq!(it.summary(), "Example Corp");
        assert_eq!(it.buttons(), [("Cancel", Action::Close), ("Run", Action::Run)]);
        assert_eq!(it.message(), "Run starts this Windows program. Nothing is installed.");
        assert_eq!(it.facts()[3], ("Kind", "Windows program (32-bit)".to_string()));
        // Install is not offered and does nothing.
        assert_eq!(it.start(), None);
        // A file that is not a program.
        let it = Installer::for_windows("/x/a.dll", Err(crate::Error::Library));
        assert!(matches!(&it.phase, Phase::Refused(why) if why.contains("library")));
        assert_eq!(it.buttons(), [("Close", Action::Close)]);
        assert_eq!(it.name(), "a.dll");
    }

    #[test]
    fn a_windows_app_is_uninstalled_by_its_uninstaller() {
        let plan = Plan {
            app: "Example Browser".into(),
            removal: Removal::Windows {
                command: alloc::vec!["/nt/c/Program Files/Example/setup.exe".into(), "--uninstall".into()],
                publisher: "Example Corp".into(),
                version: "1.2".into(),
            },
            package: None,
            apps: alloc::vec![("poly-windows-example-browser.desktop".to_string(), "Example Browser".to_string())],
        };
        let mut it = Installer::for_removal("poly-windows-example-browser.desktop", Ok(plan.clone()));
        assert_eq!(
            it.facts(),
            [
                ("Version", "1.2".to_string()),
                ("Publisher", "Example Corp".to_string()),
                ("Kind", "Windows app".to_string())
            ]
        );
        assert!(it.message().starts_with("Uninstalling runs Example Browser's own uninstaller"));
        assert_eq!(it.start(), Some(Vec::new()));
        assert_eq!(it.phase, Phase::Working(Step::Program));
        assert_eq!(it.message(), "Example Browser's uninstaller is running. Follow its own windows.");
        it.waiting_for(Some(1));
        assert_eq!(it.buttons(), [("Stop waiting", Action::Finish)]);
        // Gone from the disk: done.
        it.finished(true, |_| Vec::new());
        assert_eq!(it.phase, Phase::Done);
        assert!(it.message().contains("is uninstalled"));
        // Still there (the user said no in the uninstaller): failed.
        let mut it = Installer::for_removal("poly-windows-example-browser.desktop", Ok(plan));
        it.start();
        it.finished(false, |_| alloc::vec![("poly-windows-example-browser.desktop".into(), "Example Browser".into())]);
        assert_eq!(
            it.phase,
            Phase::Failed(
                "The uninstaller has ended, but Example Browser is still installed (it reported an error).".into()
            )
        );
    }

    #[test]
    fn a_program_the_shell_would_not_start_says_why() {
        // The consent prompt was answered No: polyopen.exe says so, nothing ran.
        let mut it = Installer::for_windows("/x/Setup.exe", Ok(setup_program(true)));
        it.start();
        it.output(&alloc::format!("{OPEN_FAILED}{ERROR_CANCELLED}"));
        it.finished(false, |_| Vec::new());
        assert_eq!(
            it.phase,
            Phase::Failed(
                "Example Browser did not run: it asks for administrator rights, and they were not given.".into()
            )
        );
        assert_eq!(it.buttons(), [("Close", Action::Close)]);
        // Another error of the shell.
        let mut it = Installer::for_windows("/x/Setup.exe", Ok(setup_program(true)));
        it.start();
        it.output("polyopen: ShellExecuteExW failed: 2");
        it.finished(false, |_| Vec::new());
        assert_eq!(it.phase, Phase::Failed("Example Browser could not be started (Windows error 2).".into()));
        // An uninstaller refused the same way.
        let plan = Plan {
            app: "Example Browser".into(),
            removal: Removal::Windows {
                command: alloc::vec!["/x/u.exe".into()],
                publisher: String::new(),
                version: String::new(),
            },
            package: None,
            apps: alloc::vec![("poly-windows-example-browser.desktop".into(), "Example Browser".into())],
        };
        let mut it = Installer::for_removal("poly-windows-example-browser.desktop", Ok(plan));
        it.start();
        it.output(&alloc::format!("{OPEN_FAILED}{ERROR_CANCELLED}"));
        it.finished(false, |_| alloc::vec![("poly-windows-example-browser.desktop".into(), "Example Browser".into())]);
        assert!(
            matches!(&it.phase, Phase::Failed(why) if why.starts_with("Example Browser's uninstaller did not run"))
        );
        // A program that ran and failed by itself is not mistaken for one the shell refused.
        let mut it = Installer::for_windows("/x/Setup.exe", Ok(setup_program(true)));
        it.start();
        it.output("setup: something went wrong");
        it.finished(false, |_| Vec::new());
        assert!(matches!(&it.phase, Phase::Failed(why) if why.contains("installed no app")));
    }

    #[test]
    fn polyopen_says_how_many_it_waits_for() {
        assert_eq!(open_waiting("polyopen: the program has ended; waiting for 2 it started"), Some(2));
        assert_eq!(open_waiting("  polyopen: the program has ended; waiting for 1 it started\r"), Some(1));
        assert_eq!(open_waiting("polyopen: ShellExecuteExW failed: 1223"), None);
        assert_eq!(open_waiting("setup: waiting for 3"), None);
    }

    #[test]
    fn an_msi_package_installs_and_uninstalls_through_the_model() {
        let info = MsiInfo {
            name: "Widget Studio".into(),
            version: "2.4.1".into(),
            manufacturer: "Widget Corp".into(),
            summary: "Design widgets".into(),
            product_code: "{1111}".into(),
            upgrade_code: "{2222}".into(),
            size: 50_000,
            installed_size: 450_000,
            file_count: 3,
            bits: Some(64),
            icon: None,
            payload: MsiPayload::Files,
        };
        let mut it = Installer::for_msi("/home/poly/Downloads/widget.msi", Ok(info));
        assert_eq!(it.task, Task::Msi);
        assert_eq!((it.name(), it.summary()), ("Widget Studio", "Design widgets"));
        assert_eq!(
            it.facts(),
            [
                ("Version", "2.4.1".to_string()),
                ("Size", "440 KB".to_string()),
                ("Publisher", "Widget Corp".to_string()),
                ("Kind", "Windows Installer package (64-bit)".to_string()),
            ]
        );
        assert_eq!(it.buttons(), [("Cancel", Action::Close), ("Install", Action::Install)]);
        assert_eq!(it.start(), Some(Vec::new()));
        assert_eq!(it.phase, Phase::Working(Step::Place));
        let id = "poly-windows-widget-studio.desktop".to_string();
        assert_eq!(it.finished(true, |_| alloc::vec![(id.clone(), "Widget Studio".to_string())]), None);
        assert_eq!(it.phase, Phase::Done);
        assert_eq!(it.installed.as_deref(), Some("2.4.1"));
        assert_eq!(it.buttons(), [("Close", Action::Close), ("Open", Action::Open)]);

        // Refused MSI.
        let bad = Installer::for_msi("/tmp/broken.msi", Err(crate::Error::Compression));
        assert_eq!(bad.phase, Phase::Refused(crate::Error::Compression.describe().into()));

        // Empty / CustomAction-only MSI is refused with an actionable explanation instead of silently saying Done.
        let empty_info = MsiInfo {
            name: "Script Only".into(),
            version: "1.0".into(),
            manufacturer: "Acme".into(),
            size: 10_000,
            payload: MsiPayload::Empty { custom_action_count: 2 },
            ..MsiInfo::default()
        };
        let empty = Installer::for_msi("/tmp/script.msi", Ok(empty_info));
        assert!(matches!(&empty.phase, Phase::Refused(why) if why.contains("2 custom installer actions")));
        assert_eq!(empty.buttons(), [("Close", Action::Close)]);

        // Wrapper MSI runs via Step::Program (extract + run embedded bootstrapper).
        let wrapper_info = MsiInfo {
            name: "Google Chrome".into(),
            version: "159.0.8154.113".into(),
            manufacturer: "Google LLC".into(),
            size: 120_000_000,
            installed_size: 118_000_000,
            bits: Some(64),
            payload: MsiPayload::WrapperExe(crate::windows::msi::MsiWrapperExe {
                stream: "GoogleUpdateSetup.exe".into(),
                file_name: "GoogleUpdateSetup.exe".into(),
                arguments: "/silent /install".into(),
                size: 118_000_000,
            }),
            ..MsiInfo::default()
        };
        let mut wrap = Installer::for_msi("/home/poly/Downloads/chrome.msi", Ok(wrapper_info));
        assert_eq!(wrap.phase, Phase::Ready);
        assert!(wrap.message().contains("GoogleUpdateSetup.exe"));
        assert_eq!(wrap.start(), Some(Vec::new()));
        assert_eq!(wrap.phase, Phase::Working(Step::Program));
        wrap.finished(true, |_| alloc::vec![("poly-windows-google-chrome.desktop".into(), "Google Chrome".into())]);
        assert_eq!(wrap.phase, Phase::Done);
        assert_eq!(wrap.installed.as_deref(), Some("159.0.8154.113"));

        // Standard MSI with extracted files but 0 shortcuts states clearly that no launchable app was provided.
        let lib_info = MsiInfo {
            name: "Runtime Libs".into(),
            version: "1.0".into(),
            file_count: 4,
            installed_size: 80_000,
            payload: MsiPayload::Files,
            ..MsiInfo::default()
        };
        let mut lib_it = Installer::for_msi("/tmp/libs.msi", Ok(lib_info));
        assert_eq!(lib_it.start(), Some(Vec::new()));
        lib_it.finished(true, |_| Vec::new());
        assert_eq!(lib_it.phase, Phase::Done);
        assert!(
            lib_it
                .message()
                .contains("Installed 4 files into C:, but this package provides no launchable application.")
        );

        // Uninstall an MSI app.
        let plan = Plan {
            app: "Widget Studio".into(),
            removal: Removal::Msi {
                slug: "widget-studio".into(),
                publisher: "Widget Corp".into(),
                version: "2.4.1".into(),
                size: 450_000,
            },
            package: None,
            apps: alloc::vec![(id.clone(), "Widget Studio".to_string())],
        };
        let mut rem = Installer::for_removal(&id, Ok(plan));
        assert_eq!(
            rem.facts(),
            [
                ("Version", "2.4.1".to_string()),
                ("Size", "440 KB".to_string()),
                ("Publisher", "Widget Corp".to_string()),
                ("Kind", "Windows app (MSI)".to_string()),
            ]
        );
        assert_eq!(rem.start(), Some(Vec::new()));
        assert_eq!(rem.phase, Phase::Working(Step::Delete));
        assert_eq!(rem.finished(true, |_| Vec::new()), None);
        assert_eq!(rem.phase, Phase::Done);
    }

    #[test]
    fn a_macos_package_installs_and_uninstalls_through_the_model() {
        let info = MacPackageInfo {
            kind: crate::macos::MacKind::Dmg,
            name: "Sketch".into(),
            version: "3.4.5".into(),
            bundle_id: "org.poly.sketch".into(),
            package_id: "org.poly.sketch".into(),
            bundle_name: "Sketch.app".into(),
            summary: "Installs Sketch.app into /Applications".into(),
            size: 120_000,
            installed_size: 450_000,
            app_count: 1,
            executable: Some("Sketch".into()),
            icon_file: Some("sketch.icns".into()),
            arch: crate::macos::MacArch::X86_64,
        };
        let mut it = Installer::for_mac("/home/poly/Downloads/Sketch.dmg", Ok(info));
        assert_eq!(it.task, Task::Mac);
        assert_eq!((it.name(), it.summary()), ("Sketch", "Installs Sketch.app into /Applications"));
        assert_eq!(
            it.facts(),
            [
                ("Version", "3.4.5".to_string()),
                ("Size", "440 KB".to_string()),
                ("Bundle ID", "org.poly.sketch".to_string()),
                ("Kind", "macOS disk image (.dmg)".to_string()),
            ]
        );
        assert_eq!(it.buttons(), [("Cancel", Action::Close), ("Install", Action::Install)]);
        assert_eq!(it.start(), Some(Vec::new()));
        assert_eq!(it.phase, Phase::Working(Step::Place));
        let id = "poly-macos-org-poly-sketch.desktop".to_string();
        assert_eq!(it.finished(true, |_| alloc::vec![(id.clone(), "Sketch".to_string())]), None);
        assert_eq!(it.phase, Phase::Done);
        assert_eq!(it.installed.as_deref(), Some("3.4.5"));
        assert_eq!(it.buttons(), [("Close", Action::Close), ("Open", Action::Open)]);

        // Refused macOS package.
        let bad = Installer::for_mac("/tmp/broken.pkg", Err(crate::Error::Corrupt));
        assert_eq!(bad.phase, Phase::Refused(crate::Error::Corrupt.describe().into()));

        // Uninstall a macOS app.
        let plan = Plan {
            app: "Sketch".into(),
            removal: Removal::Mac {
                package_id: "org.poly.sketch".into(),
                kind: crate::macos::MacKind::Dmg,
                version: "3.4.5".into(),
                size: 450_000,
            },
            package: None,
            apps: alloc::vec![(id.clone(), "Sketch".to_string())],
        };
        let mut rem = Installer::for_removal(&id, Ok(plan));
        assert_eq!(
            rem.facts(),
            [
                ("Version", "3.4.5".to_string()),
                ("Size", "440 KB".to_string()),
                ("Bundle ID", "org.poly.sketch".to_string()),
                ("Kind", "macOS app (.dmg)".to_string()),
            ]
        );
        assert_eq!(rem.start(), Some(Vec::new()));
        assert_eq!(rem.phase, Phase::Working(Step::Delete));
        assert_eq!(rem.finished(true, |_| Vec::new()), None);
        assert_eq!(rem.phase, Phase::Done);
    }

    #[test]
    fn an_ubuntu_deb_shows_its_base_and_badge() {
        let ctrl = b"Package: ubuntu-tool\nVersion: 2.0-1ubuntu2\nArchitecture: amd64\n\
Maintainer: Ubuntu Developers <ubuntu-devel-discuss@lists.ubuntu.com>\n\
Depends: libc6 (>= 2.39)\nDescription: Ubuntu utility\n Runs in Ubuntu LTS.\n";
        let deb = deb::build(&[("control", ctrl)], &[]);
        let m = deb::control_member(&deb).unwrap();
        let control = ar::data(&deb, &m).unwrap();
        let mut it = Installer::new("/tmp/ubuntu-tool.deb", Ok(&deb), Some(control));
        it.base_root(None, true, true, 0);
        assert_eq!(it.base_badge(), Some("Ubuntu LTS"));
        assert!(it.facts().contains(&("Base", "Ubuntu LTS (/var/lib/poly/bases/ubuntu-lts)".to_string())));
        assert!(it.message().contains("Ubuntu LTS"), "{}", it.message());

        let deb_it = ready();
        assert_eq!(deb_it.base_badge(), Some("Debian stable"));
    }

    #[test]
    fn an_rpm_package_installs_and_uninstalls_via_fedora_base() {
        let info = RpmInfo {
            name: "neocalc".into(),
            version: "1.4.2".into(),
            release: "1.fc41".into(),
            arch: "x86_64".into(),
            summary: "Scientific calculator".into(),
            vendor: "Fedora Project".into(),
            size_bytes: Some(2_048_000),
            requires: alloc::vec!["glibc".into(), "gtk3".into()],
            ..RpmInfo::default()
        };
        let mut it = Installer::for_rpm("/home/poly/Downloads/neocalc.rpm", Ok(info));
        assert_eq!(it.task, Task::Rpm);
        assert_eq!(it.base_badge(), Some("Fedora base"));
        assert_eq!(it.name(), "neocalc");
        assert!(it.facts().contains(&("Base", "Fedora (/var/lib/poly/bases/fedora)".to_string())));
        assert!(it.message().contains("Fedora base"));
        assert_eq!(it.start().unwrap(), ["/usr/bin/dnf", "install", "-y", "--", "/home/poly/Downloads/neocalc.rpm"]);
        assert_eq!(it.phase, Phase::Working(Step::Install));
        assert_eq!(it.finished(true, |_| alloc::vec![("poly-rpm-neocalc.desktop".into(), "neocalc".into())]), None);
        assert_eq!(it.phase, Phase::Done);
        assert_eq!(it.installed.as_deref(), Some("1.4.2-1.fc41"));

        let plan = Plan {
            app: "neocalc".into(),
            removal: Removal::Rpm {
                name: "neocalc".into(),
                version: "1.4.2-1.fc41".into(),
                base_root: rpm::FEDORA_BASE_ROOT.into(),
            },
            package: None,
            apps: alloc::vec![("poly-rpm-neocalc.desktop".into(), "neocalc".into())],
        };
        let mut rem = Installer::for_removal("poly-rpm-neocalc.desktop", Ok(plan));
        assert_eq!(rem.base_badge(), Some("Fedora base"));
        assert_eq!(rem.start().unwrap(), ["/usr/bin/rpm", "-e", "--", "neocalc"]);
        assert_eq!(rem.finished(true, |_| Vec::new()), None);
        assert_eq!(rem.phase, Phase::Done);
    }

    #[test]
    fn a_flatpakref_sets_up_flathub_then_installs_and_uninstalls() {
        let info = FlatpakInfo {
            kind: FlatpakKind::Ref,
            app_id: "org.example.Editor".into(),
            title: "Example Editor".into(),
            branch: "stable".into(),
            runtime_repo: flatpak::FLATHUB_REPO_URL.into(),
            remote_name: "flathub".into(),
            comment: "Fast editor".into(),
            ..FlatpakInfo::default()
        };
        let mut it = Installer::for_flatpak("/home/poly/Downloads/editor.flatpakref", Ok(info));
        assert_eq!(it.task, Task::Flatpak);
        assert_eq!(it.base_badge(), Some("Flatpak sandbox"));
        assert!(it.facts().contains(&("Sandbox", "Sandboxed (XDG portals)".to_string())));
        let remote_cmd = it.start().unwrap();
        assert_eq!(
            remote_cmd,
            ["/usr/bin/flatpak", "remote-add", "--if-not-exists", "flathub", flatpak::FLATHUB_REPO_URL]
        );
        assert_eq!(it.phase, Phase::Working(Step::RemoteAdd));
        let install_cmd = it.finished(true, |_| Vec::new()).unwrap();
        assert_eq!(
            install_cmd,
            ["/usr/bin/flatpak", "install", "-y", "--from", "/home/poly/Downloads/editor.flatpakref"]
        );
        assert_eq!(it.phase, Phase::Working(Step::Install));
        assert_eq!(
            it.finished(true, |_| alloc::vec![(
                "poly-flatpak-org-example-editor.desktop".into(),
                "Example Editor".into()
            )]),
            None
        );
        assert_eq!(it.phase, Phase::Done);

        let plan = Plan {
            app: "Example Editor".into(),
            removal: Removal::Flatpak {
                app_id: "org.example.Editor".into(),
                remote: "flathub".into(),
                branch: "stable".into(),
            },
            package: None,
            apps: alloc::vec![("poly-flatpak-org-example-editor.desktop".into(), "Example Editor".into())],
        };
        let mut rem = Installer::for_removal("poly-flatpak-org-example-editor.desktop", Ok(plan));
        assert_eq!(rem.base_badge(), Some("Flatpak sandbox"));
        assert_eq!(rem.start().unwrap(), ["/usr/bin/flatpak", "uninstall", "-y", "org.example.Editor"]);
        assert_eq!(rem.finished(true, |_| Vec::new()), None);
        assert_eq!(rem.phase, Phase::Done);
    }
}
