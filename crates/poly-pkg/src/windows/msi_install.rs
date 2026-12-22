//! Host-testable clean install & uninstall engine for Windows Installer (`.msi`)
//! packages, parameterized over a [`TargetFs`] abstraction.
//!
//! Enforces [`is_safe_install_path`] and [`is_removable_dir`] on every file and
//! directory mutation so untrusted packages or tampered manifests cannot escape
//! `/nt/c/...` or delete shared Windows system directories.

use super::{
    InstallPlan, MsiDatabase, MsiInfo, MsiManifest, MsiWrapperExe, UninstallEntry, desktop_file, is_removable_dir,
    is_safe_install_path, manifest_path,
};
use crate::Error;
use crate::appimage;
use crate::windows::apps as winapps;
use crate::windows::program::ReadAt;
use alloc::collections::BTreeSet;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Filesystem operations needed to install and cleanly uninstall an `.msi`
/// package under Poly's `C:` root (`/nt/c`).
pub trait TargetFs {
    /// Read an external sibling file (external CAB or loose uncompressed file)
    /// relative to the `.msi`'s directory.
    fn read_external(&mut self, rel_path: &str) -> Option<Vec<u8>>;
    /// Read a UTF-8 text file (used to load the persisted install manifest).
    fn read_text(&mut self, path: &str) -> Result<String, String>;
    /// Whether `path` already exists on disk.
    fn exists(&mut self, path: &str) -> bool;
    /// Create `path` and any missing parent directories.
    fn create_dir_all(&mut self, path: &str) -> Result<(), String>;
    /// Write `bytes` to `path`, creating or overwriting the file.
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), String>;
    /// Mark an installed executable runnable (`.exe` files under `/nt/c`).
    fn make_executable(&mut self, path: &str) -> Result<(), String>;
    /// Remove a file. Missing files should return `Ok(())`.
    fn remove_file(&mut self, path: &str) -> Result<(), String>;
    /// Remove an empty directory. Failures on non-empty/missing dirs are ignored.
    fn remove_dir(&mut self, path: &str) -> Result<(), String>;
    /// Optional fallback to extract a PNG icon directly from an installed `.exe`
    /// when the MSI `Icon` table has no entry for a shortcut.
    fn exe_icon_png(&mut self, _target_vfs: &str, _icon_index: i32) -> Option<Vec<u8>> {
        None
    }
    /// Optional progress log sink.
    fn report(&mut self, _message: &str) {}
}

/// Summary returned by [`install_package`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallOutcome {
    /// Manifest slug derived from `info.name`.
    pub slug: String,
    /// Launcher entries created: `(desktop_id, display_name, icon_path)`.
    pub entries: Vec<(String, String, Option<String>)>,
    /// Persisted uninstall manifest.
    pub manifest: MsiManifest,
    /// Standard Windows Installer `Uninstall` registry metadata.
    pub uninstall: UninstallEntry,
}

/// Extract, register shortcuts, and persist the uninstall manifest for `db`.
pub fn install_package(
    fs: &mut dyn TargetFs,
    db: &MsiDatabase,
    plan: &InstallPlan,
    info: &MsiInfo,
    data_home: &str,
    read_msi: ReadAt<'_>,
) -> Result<InstallOutcome, String> {
    if plan.files.is_empty() {
        return Err("this Windows Installer package contains no standard installable files".to_string());
    }
    let mut created_dirs: BTreeSet<String> = BTreeSet::new();
    let mut installed_files: Vec<String> = Vec::new();
    let mut total_written: u64 = 0;
    let mut io_err: Option<String> = None;

    let extracted = db.extract_files_with(
        plan,
        read_msi,
        &mut *fs,
        |fs, rel| {
            if rel.contains("..") || rel.starts_with('/') || rel.contains('\0') {
                return None;
            }
            fs.read_external(rel)
        },
        |fs, vfs_path, bytes| {
            if !is_safe_install_path(vfs_path) {
                io_err = Some(alloc::format!("{vfs_path}: unsafe install path"));
                return Err(Error::Corrupt);
            }
            if let Some((parent, _)) = vfs_path.rsplit_once('/') {
                let mut anc = Vec::new();
                let mut cur = parent;
                while cur.starts_with(winapps::C_ROOT) && cur.len() > winapps::C_ROOT.len() {
                    if !fs.exists(cur) && is_removable_dir(cur) {
                        anc.push(cur.to_string());
                    }
                    let Some((p, _)) = cur.rsplit_once('/') else { break };
                    cur = p;
                }
                if let Err(e) = fs.create_dir_all(parent) {
                    io_err = Some(alloc::format!("{parent}: {e}"));
                    return Err(Error::Corrupt);
                }
                for d in anc {
                    created_dirs.insert(d);
                }
            }
            if let Err(e) = fs.write_file(vfs_path, bytes) {
                io_err = Some(alloc::format!("{vfs_path}: {e}"));
                return Err(Error::Corrupt);
            }
            if vfs_path.len() > 4
                && vfs_path.is_char_boundary(vfs_path.len() - 4)
                && vfs_path[vfs_path.len() - 4..].eq_ignore_ascii_case(".exe")
                && let Err(why) = fs.make_executable(vfs_path)
            {
                io_err = Some(why);
                return Err(Error::Corrupt);
            }
            total_written = total_written.saturating_add(bytes.len() as u64);
            installed_files.push(vfs_path.to_string());
            Ok(())
        },
    );
    if let Some(why) = io_err {
        return Err(why);
    }
    extracted.map_err(|e| e.describe().to_string())?;

    let msi_slug = appimage::slug(&info.name);
    let apps_dir = appimage::applications_dir(data_home);
    let mut desktop_ids = Vec::new();
    let mut icon_paths = Vec::new();
    let mut entries = Vec::new();

    for sc in &plan.shortcuts {
        let icon_png = sc
            .icon_name
            .as_deref()
            .and_then(|name| db.read_icon_png(name, sc.icon_index, read_msi))
            .or_else(|| fs.exe_icon_png(&sc.target_vfs, sc.icon_index))
            .or_else(|| info.icon.clone());

        let icon_file = icon_png.and_then(|png| {
            let p = winapps::icon_path(data_home, &sc.id);
            let dir = p.rsplit_once('/').map_or("/", |(d, _)| d);
            fs.create_dir_all(dir).ok()?;
            fs.write_file(&p, &png).ok()?;
            Some(p)
        });

        let text = desktop_file(sc, icon_file.as_deref(), &msi_slug, info);
        let desktop_path = alloc::format!("{apps_dir}/{}", sc.id);
        fs.create_dir_all(&apps_dir)
            .and_then(|()| fs.write_file(&desktop_path, text.as_bytes()))
            .map_err(|e| alloc::format!("{desktop_path}: {e}"))?;
        fs.report(&alloc::format!("launcher entry {} for {}", sc.id, sc.target_dos));
        desktop_ids.push(sc.id.clone());
        if let Some(ic) = &icon_file {
            icon_paths.push(ic.clone());
        }
        entries.push((sc.id.clone(), sc.name.clone(), icon_file));
    }

    let mut dirs: Vec<String> = created_dirs.into_iter().collect();
    // Deepest paths first so uninstall removes child folders before parents.
    dirs.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    let manifest = MsiManifest {
        name: info.name.clone(),
        version: info.version.clone(),
        publisher: info.manufacturer.clone(),
        product_code: info.product_code.clone(),
        upgrade_code: info.upgrade_code.clone(),
        size: total_written,
        desktops: desktop_ids,
        icons: icon_paths,
        files: installed_files,
        dirs,
    };
    let mpath = manifest_path(data_home, &msi_slug);
    let mdir = mpath.rsplit_once('/').map_or("/", |(d, _)| d);
    fs.create_dir_all(mdir)
        .and_then(|()| fs.write_file(&mpath, manifest.encode().as_bytes()))
        .map_err(|e| alloc::format!("{mpath}: {e}"))?;

    Ok(InstallOutcome { slug: msi_slug, entries, manifest, uninstall: plan.uninstall.clone() })
}

/// Remove every desktop entry, icon, installed file, created empty directory,
/// and manifest recorded for `slug`.
pub fn uninstall_package(fs: &mut dyn TargetFs, slug: &str, data_home: &str) -> Result<(), String> {
    if !appimage::is_slug(slug) {
        return Err(alloc::format!("{slug}: not an MSI package of Poly's installer"));
    }
    let mpath = manifest_path(data_home, slug);
    let text = fs.read_text(&mpath).map_err(|e| alloc::format!("{mpath}: {e}"))?;
    let manifest = MsiManifest::parse(&text).ok_or_else(|| alloc::format!("{mpath}: damaged manifest"))?;
    let apps_dir = appimage::applications_dir(data_home);

    for id in &manifest.desktops {
        let p = alloc::format!("{apps_dir}/{id}");
        fs.remove_file(&p).map_err(|e| alloc::format!("{p}: {e}"))?;
        let _ = fs.remove_file(&winapps::icon_path(data_home, id));
    }
    for ic in &manifest.icons {
        let _ = fs.remove_file(ic);
    }
    for file in &manifest.files {
        if !is_safe_install_path(file) {
            continue;
        }
        fs.remove_file(file).map_err(|e| alloc::format!("{file}: {e}"))?;
    }
    let mut dirs = manifest.dirs;
    dirs.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    for dir in dirs {
        if is_removable_dir(&dir) {
            let _ = fs.remove_dir(&dir);
        }
    }
    fs.remove_file(&mpath).map_err(|e| alloc::format!("{mpath}: {e}"))
}

/// Extract the embedded PE/EXE bootstrapper from a CustomAction wrapper `.msi` into
/// `C:\Users\poly\AppData\Local\Temp\poly-msi-<slug>\<file_name>`, mark it executable, and return
/// the command-line `argv` (`[vfs_path, ...arguments]`) ready to launch on Poly's NT personality.
pub fn extract_wrapper_exe(
    fs: &mut dyn TargetFs,
    db: &MsiDatabase,
    wrapper: &MsiWrapperExe,
    info: &MsiInfo,
    read_msi: ReadAt<'_>,
) -> Result<Vec<String>, String> {
    let bytes = db.read_binary_stream(&wrapper.stream, read_msi).map_err(|e| e.describe().to_string())?;
    let slug = appimage::slug(&info.name);
    let dir = alloc::format!("{}/Users/{}/AppData/Local/Temp/poly-msi-{slug}", winapps::C_ROOT, winapps::USER);
    let dest = alloc::format!("{dir}/{}", wrapper.file_name);
    if !is_safe_install_path(&dest) {
        return Err(alloc::format!("{dest}: unsafe extraction path"));
    }
    fs.create_dir_all(&dir).map_err(|e| alloc::format!("{dir}: {e}"))?;
    fs.write_file(&dest, &bytes).map_err(|e| alloc::format!("{dest}: {e}"))?;
    fs.make_executable(&dest)?;
    fs.report(&alloc::format!(
        "extracted embedded installer {} ({} bytes) from Binary.{}",
        dest,
        bytes.len(),
        wrapper.stream
    ));
    let mut argv = alloc::vec![dest];
    if !wrapper.arguments.is_empty() {
        let expanded = winapps::expand(&wrapper.arguments);
        for arg in winapps::split_command_line(&expanded) {
            if !arg.is_empty() {
                argv.push(arg);
            }
        }
    }
    Ok(argv)
}
