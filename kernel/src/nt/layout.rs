//! The kernel's side of the Windows file system layout ([ADR 0073]).
//!
//! The table, the case-insensitive creation, the registry sync and the
//! environment block are `poly_personality_nt::layout` (host-tested); this
//! file only decides where `C:` lives and runs them once, when the NT state
//! is first made:
//!
//! - **Where `C:` lives.** On the disk that keeps the registry hives
//!   (ADR 0066: the first writable disk with a `/poly` directory), in
//!   `<disk>/poly/nt/c`, so installed programs and the user's files
//!   survive a reboot; `/nt/c` (ADR 0067's path for `C:`) is then a
//!   symbolic link to it, so ADR 0067's mapping stays true and Linux
//!   programs find `C:` at one path. With no such disk `C:` is `/nt/c` on
//!   the boot file system and lasts one boot, like the in-memory registry.
//! - **The folders** are made (or found, without case) at every first NT
//!   use of a boot; then the registry values that must agree with them are
//!   synced (written only where they differ).
//!
//! [ADR 0073]: ../../../docs/adr/0073-windows-file-system-layout.md

use crate::fs;
use crate::sync::Mutex;
use alloc::string::String;
use alloc::vec::Vec;
use poly_personality_nt::io::VfsRoot;
use poly_personality_nt::layout::{self, POLY_USER, create, env, sync};
use poly_personality_nt::system::NtSystem;
use poly_vfs::{At, Cred, Errno, FileType};

/// The VFS path ADR 0067 maps `\??\C:` to.
pub const C_PATH: &str = "/nt/c";

/// The directory `C:` really is (after following `/nt/c`), once decided.
static C_ROOT: Mutex<Option<String>> = Mutex::new(None);
/// The unified user home mapping `(posix_home, dos_profile)` (e.g. `("/home/poly",
/// "C:\\Users\\poly")`), set when [`create::unify_home`] succeeds.
static HOME_ALIAS: Mutex<Option<(String, String)>> = Mutex::new(None);

/// The VFS directories that are `C:`: `/nt/c` and, when it is a link, its
/// target (for naming executables, [`layout::dos_path_of_vfs`]).
pub fn c_roots() -> Vec<String> {
    let mut v = alloc::vec![String::from(C_PATH)];
    if let Some(r) = C_ROOT.lock().clone()
        && r != C_PATH
    {
        v.push(r);
    }
    v
}

/// An argument of a Windows program started from Poly's side, as the program is given it
/// ([`layout::dos_argument_with`], ADR 0234): an absolute path naming a file or folder is its DOS
/// path (including unified `/home/poly/...` → `C:\Users\poly\...`).
pub fn dos_argument(arg: String) -> String {
    let roots = c_roots();
    let roots: Vec<&[u8]> = roots.iter().map(|r| r.as_bytes()).collect();
    let home = HOME_ALIAS.lock().clone();
    let aliases: Vec<layout::PathAlias<'_>> = home
        .as_ref()
        .map(|(vfs, dos)| alloc::vec![layout::PathAlias { vfs: vfs.as_bytes(), dos: dos.as_str() }])
        .unwrap_or_default();
    let exists = |p: &str| {
        let vfs = fs::vfs();
        vfs.root_context().is_ok_and(|ctx| vfs.lookup(&ctx, &Cred::root(), At::Cwd, p.as_bytes(), true).is_ok())
    };
    layout::dos_argument_with(&arg, &roots, &aliases, exists).unwrap_or(arg)
}

fn mkdir_all(path: &str) -> Result<(), Errno> {
    let vfs = fs::vfs();
    let ctx = vfs.root_context()?;
    let mut at = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        at.push('/');
        at.push_str(part);
        match vfs.mkdir(&ctx, &Cred::root(), At::Cwd, at.as_bytes(), 0o755) {
            Ok(()) | Err(Errno::EEXIST) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Point `link` (`/nt/c`) at `target` (a directory on the hive disk),
/// unless something else is already there: an empty directory is replaced,
/// a link to `target` kept; anything else is kept (`EEXIST`) and `C:`
/// stays on it.
pub(super) fn link_c(link: &str, target: &str) -> Result<(), Errno> {
    let vfs = fs::vfs();
    let ctx = vfs.root_context()?;
    let cred = Cred::root();
    mkdir_all(target)?;
    if let Some(cut) = link.rfind('/')
        && cut > 0
    {
        mkdir_all(&link[..cut])?;
    }
    match vfs.lookup(&ctx, &cred, At::Cwd, link.as_bytes(), false) {
        Err(Errno::ENOENT) => {}
        Err(e) => return Err(e),
        Ok(node) => match node.kind()? {
            FileType::Symlink if node.readlink()? == target.as_bytes() => return Ok(()),
            FileType::Directory => vfs.rmdir(&ctx, &cred, At::Cwd, link.as_bytes())?,
            _ => return Err(Errno::EEXIST),
        },
    }
    vfs.symlink(&ctx, &cred, target.as_bytes(), At::Cwd, link.as_bytes())
}

/// Make the layout and sync the registry (once, as the NT state is made,
/// before file I/O attaches `C:`).
pub(super) fn prepare(sys: &mut NtSystem) {
    // Where the hives live decides where C: lives.
    if let Some(hives) = super::registry::store_dir() {
        let disk_c = alloc::format!("{}/c", hives.trim_end_matches('/').trim_end_matches("/registry"));
        if let Err(e) = link_c(C_PATH, &disk_c) {
            crate::kprintln!("nt: layout: {C_PATH} not linked to {disk_c} ({e:?}); C: stays on {C_PATH}");
        }
    } else if let Err(e) = mkdir_all(C_PATH) {
        crate::kprintln!("nt: layout: cannot make {C_PATH}: {e:?}");
        return;
    }
    let vfs = fs::vfs();
    let Ok(ctx) = vfs.root_context() else { return };
    let cred = Cred::root();
    let Ok(root) = vfs.lookup(&ctx, &cred, At::Cwd, C_PATH.as_bytes(), true) else {
        crate::kprintln!("nt: layout: {C_PATH} is not there");
        return;
    };
    let real = vfs.path_of(&ctx, &root).ok().map(|p| String::from_utf8_lossy(&p).into_owned());
    *C_ROOT.lock() = real.clone();
    let vr = VfsRoot::new(vfs, ctx, cred);
    let posix_home = POLY_USER.posix_home();
    match create::unify_home(&vr, &root, C_PATH, &POLY_USER, &posix_home) {
        Ok(how) => {
            if how != create::HomeUnified::Conflict {
                *HOME_ALIAS.lock() = Some((posix_home.clone(), POLY_USER.profile()));
                sys.io.set_home_alias(&POLY_USER.profile_vfs(C_PATH), &posix_home);
            }
            crate::kprintln!("nt: layout: user home {posix_home} <-> {} ({how:?})", POLY_USER.profile());
        }
        Err(e) => {
            crate::kprintln!("nt: layout: cannot unify {posix_home} with {}: {:#x}", POLY_USER.profile(), e.0);
        }
    }
    let report = create::create(&vr, &root, &POLY_USER);
    for (path, status) in &report.conflicts {
        crate::kprintln!("nt: layout: {path} cannot be made ({:#x}): something else is there", status.0);
    }
    // Poly's own system DLLs go into System32 (rewritten only when their
    // bytes differ, so a replaced one is restored): our ntdll (ADR 0071).
    if !super::NTDLL.is_empty() {
        match create::install_file(&vr, &root, "Windows\\System32", "ntdll.dll", super::NTDLL) {
            Ok(create::Installed::Written) => crate::kprintln!("nt: layout: ntdll.dll written to System32"),
            Ok(_) => {}
            Err(e) => crate::kprintln!("nt: layout: cannot install ntdll.dll ({:#x})", e.0),
        }
    }
    // And kernelbase.dll and kernel32.dll (ADR 0079), ucrtbase.dll and
    // msvcrt.dll (ADR 0084), user32.dll and oleaut32.dll (ADR 0087).
    for (name, bytes) in [
        ("kernelbase.dll", super::KERNELBASE),
        ("kernel32.dll", super::KERNEL32),
        ("ucrtbase.dll", super::UCRTBASE),
        ("msvcrt.dll", super::MSVCRT),
        ("user32.dll", super::USER32),
        ("oleaut32.dll", super::OLEAUT32),
        // ADR 0096.
        ("bcrypt.dll", super::BCRYPT),
        ("crypt32.dll", super::CRYPT32),
        // ADR 0095.
        ("ws2_32.dll", super::WS2_32),
        ("winhttp.dll", super::WINHTTP),
        ("wininet.dll", super::WININET),
        // ADR 0128.
        ("gdi32.dll", super::GDI32),
        ("win32u.dll", super::WIN32U),
        // ADR 0155.
        ("bcryptprimitives.dll", super::BCRYPTPRIMITIVES),
        ("userenv.dll", super::USERENV),
        ("version.dll", super::VERSION),
        ("winmm.dll", super::WINMM),
        ("shell32.dll", super::SHELL32),
        ("ole32.dll", super::OLE32),
        ("iphlpapi.dll", super::IPHLPAPI),
        ("netapi32.dll", super::NETAPI32),
        ("secur32.dll", super::SECUR32),
        ("dhcpcsvc.dll", super::DHCPCSVC),
        ("mswsock.dll", super::MSWSOCK),
        ("dnsapi.dll", super::DNSAPI),
        ("dbghelp.dll", super::DBGHELP),
        // ADR 0170.
        ("dwrite.dll", super::DWRITE),
        ("d2d1.dll", super::D2D1),
        // ADR 0172.
        ("shcore.dll", super::SHCORE),
        ("dwmapi.dll", super::DWMAPI),
        ("imm32.dll", super::IMM32),
        // ADR 0155, step 9.
        ("shlwapi.dll", super::SHLWAPI),
        ("wtsapi32.dll", super::WTSAPI32),
        ("comctl32.dll", super::COMCTL32),
        ("comdlg32.dll", super::COMDLG32),
        ("oleacc.dll", super::OLEACC),
        ("uiautomationcore.dll", super::UIAUTOMATIONCORE),
        ("mfplat.dll", super::MFPLAT),
        ("mmdevapi.dll", super::MMDEVAPI),
        ("audioses.dll", super::AUDIOSES),
        ("powrprof.dll", super::POWRPROF),
        ("uxtheme.dll", super::UXTHEME),
        // ADR 0155, step 12.
        ("setupapi.dll", super::SETUPAPI),
        ("pdh.dll", super::PDH),
        ("tbs.dll", super::TBS),
        ("cfgmgr32.dll", super::CFGMGR32),
        ("wintrust.dll", super::WINTRUST),
        ("ncrypt.dll", super::NCRYPT),
        ("propsys.dll", super::PROPSYS),
        ("wevtapi.dll", super::WEVTAPI),
        ("hid.dll", super::HID),
        ("mdmregistration.dll", super::MDMREGISTRATION),
        ("dxgi.dll", super::DXGI),
        ("d3d11.dll", super::D3D11),
        ("dcomp.dll", super::DCOMP),
        // ADR 0220.
        ("comlaunch.exe", super::COMLAUNCH),
        // ADR 0226.
        ("taskschd.dll", super::TASKSCHD),
        ("schedsvc.exe", super::SCHEDSVC),
        // ADR 0221.
        ("services.exe", super::SERVICES_EXE),
        ("hnetcfg.dll", super::HNETCFG),
        ("msimg32.dll", super::MSIMG32),
        // ADR 0240.
        ("cmd.exe", super::CMD_EXE),
        // ADR 0230.
        ("polyopen.exe", super::POLYOPEN_EXE),
    ] {
        if bytes.is_empty() {
            continue;
        }
        match create::install_file(&vr, &root, "Windows\\System32", name, bytes) {
            Ok(create::Installed::Written) => crate::kprintln!("nt: layout: {name} written to System32"),
            Ok(_) => {}
            Err(e) => crate::kprintln!("nt: layout: cannot install {name} ({:#x})", e.0),
        }
    }
    // Poly's own copy of the standard type library `stdole` 2.0 (ADR 0220, B2b), in Poly's
    // type-library format: every library's interfaces refer to it for `IUnknown` and `IDispatch`.
    if !super::OLEAUT32.is_empty() {
        let bytes = poly_com::typelib::stdole::file_bytes();
        // Both views' paths of the registration (`ComDefaults.StdOleTypeLib.yaml` `paths_2_0`:
        // `win64` in System32, `win32` in SysWOW64); the library is the same.
        for dir in ["System32", "SysWOW64"] {
            match create::install_file(&vr, &root, &alloc::format!("Windows\\{dir}"), "stdole2.tlb", &bytes) {
                Ok(create::Installed::Written) => crate::kprintln!("nt: layout: stdole2.tlb written to {dir}"),
                Ok(_) => {}
                Err(e) => crate::kprintln!("nt: layout: cannot install stdole2.tlb in {dir} ({:#x})", e.0),
            }
        }
    }
    /// Poly's `win.ini`: its own comment and the sections, CR LF ends of lines.
    const WIN_INI: &[u8] = b"; Poly\r\n[fonts]\r\n[extensions]\r\n[files]\r\n";
    // `C:\Windows\win.ini`: every Windows has one (programs open it as a file any user may read,
    // the ImpersonateNamedPipeClient sheet's tests among them). Poly's own, with the sections of
    // the profile functions' documentation (Learn, "GetProfileStringW") and nothing in them.
    match create::install_file(&vr, &root, "Windows", "win.ini", WIN_INI) {
        Ok(create::Installed::Written) => crate::kprintln!("nt: layout: win.ini written to Windows"),
        Ok(_) => {}
        Err(e) => crate::kprintln!("nt: layout: cannot install win.ini ({:#x})", e.0),
    }
    /// Poly's default `hosts` file (`%SystemRoot%\System32\drivers\etc\hosts`).
    const HOSTS_FILE: &[u8] = b"# Poly hosts file\r\n";
    match create::install_if_missing(&vr, &root, "Windows\\System32\\drivers\\etc", "hosts", HOSTS_FILE) {
        Ok(create::Installed::Written) => crate::kprintln!("nt: layout: hosts written to System32\\drivers\\etc"),
        Ok(_) => {}
        Err(e) => crate::kprintln!("nt: layout: cannot install hosts ({:#x})", e.0),
    }
    // The session shell's stand-in (ADR 0222), where Windows keeps its shell.
    if !super::EXPLORER_EXE.is_empty() {
        match create::install_file(&vr, &root, "Windows", "explorer.exe", super::EXPLORER_EXE) {
            Ok(create::Installed::Written) => crate::kprintln!("nt: layout: explorer.exe written to Windows"),
            Ok(_) => {}
            Err(e) => crate::kprintln!("nt: layout: cannot install explorer.exe ({:#x})", e.0),
        }
    }
    // Poly's own Visual C++ runtime (ADR 0199). A user who installs
    // Microsoft's (`vc_redist`) keeps it: a file there without Poly's marker
    // is not rewritten (owner decision 5).
    for (name, bytes) in [
        ("vcruntime140.dll", super::VCRUNTIME140),
        ("vcruntime140_1.dll", super::VCRUNTIME140_1),
        ("msvcp140.dll", super::MSVCP140),
        ("msvcp140_1.dll", super::MSVCP140_1),
    ] {
        if bytes.is_empty() {
            continue;
        }
        match create::install_own_copy(&vr, &root, "Windows\\System32", name, bytes, create::OWN_COPY_MARKER) {
            Ok(create::Installed::Written) => crate::kprintln!("nt: layout: {name} written to System32"),
            Ok(create::Installed::Yielded) => {
                crate::kprintln!("nt: layout: {name} in System32 is not Poly's (an installed runtime): kept")
            }
            Ok(_) => {}
            Err(e) => crate::kprintln!("nt: layout: cannot install {name} ({:#x})", e.0),
        }
    }
    // The generated stub DLLs of the Windows applications (ADR 0155, step 10).
    for &(name, bytes) in super::STUB_DLLS {
        if bytes.is_empty() {
            continue;
        }
        match create::install_file(&vr, &root, "Windows\\System32", name, bytes) {
            Ok(create::Installed::Written) => crate::kprintln!("nt: layout: {name} written to System32"),
            Ok(_) => {}
            Err(e) => crate::kprintln!("nt: layout: cannot install {name} ({:#x})", e.0),
        }
    }
    // And advapi32.dll (ADR 0083).
    if !super::ADVAPI32.is_empty() {
        match create::install_file(&vr, &root, "Windows\\System32", "advapi32.dll", super::ADVAPI32) {
            Ok(create::Installed::Written) => crate::kprintln!("nt: layout: advapi32.dll written to System32"),
            Ok(_) => {}
            Err(e) => crate::kprintln!("nt: layout: cannot install advapi32.dll ({:#x})", e.0),
        }
    }
    // The 32-bit modules go into SysWOW64, the System32 of a 32-bit program (ADR 0186; Learn:
    // "File System Redirector").
    for &(name, bytes) in super::WOW64_DLLS {
        if bytes.is_empty() {
            continue;
        }
        match create::install_file(&vr, &root, "Windows\\SysWOW64", name, bytes) {
            Ok(create::Installed::Written) => crate::kprintln!("nt: layout: {name} written to SysWOW64"),
            Ok(_) => {}
            Err(e) => crate::kprintln!("nt: layout: cannot install the 32-bit {name} ({:#x})", e.0),
        }
    }
    let synced = sync::sync(&mut sys.registry.reg, &POLY_USER, super::registry::filetime_now());
    crate::kprintln!(
        "nt: C: is {}; {} folders made, {} registry values synced",
        real.as_deref().unwrap_or(C_PATH),
        report.created.len(),
        synced.as_ref().map_or(0, Vec::len)
    );
    if let Err(e) = synced {
        crate::kprintln!("nt: layout: registry sync failed: {:#x}", e.0);
    }
}

/// The environment block a new NT process gets (from the registry, under
/// the NT lock).
pub(super) fn environment(sys: &NtSystem) -> Vec<u16> {
    let processors = crate::thread::online_cpus().len() as u32;
    let id = crate::arch::cpu::identify();
    let processor = env::Processor { vendor: id.vendor, family: id.family, model: id.model, stepping: id.stepping };
    env::build(&sys.registry.reg, &POLY_USER, env::Machine { processors, processor: Some(processor) }).to_utf16()
}

/// The DOS path of an executable at VFS path `path`.
pub fn dos_path(path: &[u8]) -> String {
    let roots = c_roots();
    let roots: Vec<&[u8]> = roots.iter().map(|r| r.as_bytes()).collect();
    let home = HOME_ALIAS.lock().clone();
    let aliases: Vec<layout::PathAlias<'_>> = home
        .as_ref()
        .map(|(vfs, dos)| alloc::vec![layout::PathAlias { vfs: vfs.as_bytes(), dos: dos.as_str() }])
        .unwrap_or_default();
    let mut abs = Vec::new();
    if !path.starts_with(b"/") {
        abs.push(b'/');
    }
    abs.extend_from_slice(path);
    layout::dos_path_of_vfs_with(&abs, &roots, &aliases)
}

mod tests {
    use crate::kernel_test;
    use alloc::string::String;
    use poly_personality_nt::io::VfsRoot;
    use poly_personality_nt::layout::{POLY_USER, create};
    use poly_vfs::{At, Cred, Errno, OpenFlags};

    kernel_test! {
        /// `C:` on a disk (ADR 0073): the link to the disk directory is
        /// made, kept when right, replaces an empty directory and leaves
        /// anything else alone; the layout made through the link lands on
        /// the target.
        fn nt_layout_links_c_to_the_disk_directory() -> TestResult {
            let vfs = crate::fs::vfs();
            let ctx = vfs.root_context().map_err(|_| "no VFS")?;
            let cred = Cred::root();
            let base = "/tmp/poly-layout-test";
            let (link, target) = (alloc::format!("{base}/nt/c"), alloc::format!("{base}/disk/poly/nt/c"));
            super::link_c(&link, &target).map_err(|_| "the first link failed")?;
            super::link_c(&link, &target).map_err(|_| "a second link failed")?;
            let read = vfs.readlink(&ctx, &cred, At::Cwd, link.as_bytes()).map_err(|_| "no link")?;
            if read != target.as_bytes() {
                return Err("the link points elsewhere");
            }
            let root = vfs.lookup(&ctx, &cred, At::Cwd, link.as_bytes(), true).map_err(|_| "link unresolved")?;
            let vr = VfsRoot::new(vfs, vfs.root_context().map_err(|_| "no VFS")?, cred.clone());
            let report = create::create(&vr, &root, &POLY_USER);
            if !report.conflicts.is_empty() {
                return Err("the layout through the link had conflicts");
            }
            let on_disk = alloc::format!("{target}/Windows/System32");
            if vfs.lookup(&ctx, &cred, At::Cwd, on_disk.as_bytes(), true).is_err() {
                return Err("the layout did not land on the disk directory");
            }
            // An empty directory in the way is replaced; a file is not.
            let other: String = alloc::format!("{base}/nt/d");
            vfs.mkdir(&ctx, &cred, At::Cwd, other.as_bytes(), 0o755).map_err(|_| "mkdir")?;
            super::link_c(&other, &target).map_err(|_| "an empty directory was not replaced")?;
            let file = alloc::format!("{base}/nt/e");
            drop(vfs.open(&ctx, &cred, At::Cwd, file.as_bytes(), OpenFlags::WRONLY | OpenFlags::CREAT, 0o644).map_err(|_| "create")?);
            if super::link_c(&file, &target) != Err(Errno::EEXIST) {
                return Err("a file in the way was replaced");
            }
            Ok(())
        }
    }

    kernel_test! {
        /// Unified user home (Phase 8): `/home/poly` and `C:\Users\poly` name the same directory
        /// tree, so files written via either side appear immediately on the other.
        fn nt_layout_unifies_user_home() -> TestResult {
            let vfs = crate::fs::vfs();
            let ctx = vfs.root_context().map_err(|_| "no VFS")?;
            let cred = Cred::root();
            let base = "/tmp/poly-home-unify-test";
            let c_dir = alloc::format!("{base}/nt/c");
            let posix_home = alloc::format!("{base}/home/poly");
            super::mkdir_all(&c_dir).map_err(|_| "mkdir c_dir")?;
            let root = vfs.lookup(&ctx, &cred, At::Cwd, c_dir.as_bytes(), true).map_err(|_| "lookup c_dir")?;
            let vr = VfsRoot::new(vfs, vfs.root_context().map_err(|_| "no VFS")?, cred.clone());
            let how = create::unify_home(&vr, &root, &c_dir, &POLY_USER, &posix_home)
                .map_err(|_| "unify_home failed")?;
            if how != create::HomeUnified::LinkedPosixToProfile {
                return Err("expected LinkedPosixToProfile for missing posix home");
            }
            if create::unify_home(&vr, &root, &c_dir, &POLY_USER, &posix_home) != Ok(create::HomeUnified::AlreadyUnified) {
                return Err("second unify_home was not idempotent");
            }
            let report = create::create(&vr, &root, &POLY_USER);
            if !report.conflicts.is_empty() {
                return Err("layout create had conflicts on unified home");
            }
            // Write via POSIX home, read via NT profile.
            let from_posix = alloc::format!("{posix_home}/Downloads/hello.txt");
            let f = vfs
                .open(&ctx, &cred, At::Cwd, from_posix.as_bytes(), OpenFlags::WRONLY | OpenFlags::CREAT, 0o644)
                .map_err(|_| "create via posix home")?;
            f.write_at(0, b"shared").map_err(|_| "write")?;
            drop(f);
            let via_nt = alloc::format!("{c_dir}/Users/poly/Downloads/hello.txt");
            if vfs.lookup(&ctx, &cred, At::Cwd, via_nt.as_bytes(), true).is_err() {
                return Err("file written via POSIX home was not visible under NT profile");
            }
            Ok(())
        }
    }
}
