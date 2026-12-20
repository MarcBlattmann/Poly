//! Trait-based clean installer and uninstaller engine for macOS `.pkg` and `.dmg`
//! app bundles.
//!
//! Operates through [`TargetFs`] so the full install -> launcher -> receipt ->
//! uninstall lifecycle is deterministic and host-testable using [`MemoryFs`].

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::dmg::DmgArchive;
use crate::pkg::{InstallPlan, LauncherEntry, PayloadKind, PkgPackage, normalize_abs_dir, sanitize_rel_path};
use crate::{Error, Limits};

/// Default macOS application installation directory.
pub const DEFAULT_APPLICATIONS_DIR: &str = "/Applications";
/// Default directory for Poly macOS package receipts.
pub const DEFAULT_RECEIPTS_DIR: &str = "/Library/Receipts/poly";
/// Default directory for generated launcher entries.
pub const DEFAULT_LAUNCHERS_DIR: &str = "/Applications/.poly-launchers";

/// Errors returned by [`TargetFs`] implementations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FsError {
    NotFound,
    AlreadyExists,
    NotEmpty,
    InvalidPath,
    Io,
}

/// Abstract target file system for installing and uninstalling macOS apps.
pub trait TargetFs {
    fn create_dir_all(&mut self, path: &str) -> Result<(), FsError>;
    fn write_file(&mut self, path: &str, data: &[u8], mode: u32) -> Result<(), FsError>;
    fn create_symlink(&mut self, path: &str, target: &str) -> Result<(), FsError>;
    fn read_file(&self, path: &str) -> Result<Vec<u8>, FsError>;
    fn remove_file(&mut self, path: &str) -> Result<(), FsError>;
    fn remove_dir(&mut self, path: &str) -> Result<(), FsError>;
    fn exists(&self, path: &str) -> bool;
}

/// Configuration controlling where apps, launchers, and receipts are written.
#[derive(Clone, Debug)]
pub struct InstallConfig {
    pub applications_dir: String,
    pub receipts_dir: String,
    pub launchers_dir: String,
    pub limits: Limits,
}

impl Default for InstallConfig {
    fn default() -> Self {
        Self {
            applications_dir: String::from(DEFAULT_APPLICATIONS_DIR),
            receipts_dir: String::from(DEFAULT_RECEIPTS_DIR),
            launchers_dir: String::from(DEFAULT_LAUNCHERS_DIR),
            limits: Limits::default(),
        }
    }
}

/// Persistent receipt recorded for clean uninstall.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub package_id: String,
    pub version: String,
    pub title: String,
    pub install_root: String,
    pub receipt_path: String,
    pub launcher_paths: Vec<String>,
    pub installed_files: Vec<String>,
    pub installed_symlinks: Vec<String>,
    pub installed_dirs: Vec<String>,
}

impl Receipt {
    /// Serialize the receipt into a deterministic line-oriented text format.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("id={}\n", self.package_id));
        out.push_str(&format!("version={}\n", self.version));
        out.push_str(&format!("title={}\n", self.title));
        out.push_str(&format!("root={}\n", self.install_root));
        out.push_str(&format!("receipt={}\n", self.receipt_path));
        for p in &self.launcher_paths {
            out.push_str(&format!("launcher={p}\n"));
        }
        for p in &self.installed_dirs {
            out.push_str(&format!("dir={p}\n"));
        }
        for p in &self.installed_files {
            out.push_str(&format!("file={p}\n"));
        }
        for p in &self.installed_symlinks {
            out.push_str(&format!("symlink={p}\n"));
        }
        out
    }

    /// Parse a receipt previously produced by [`Receipt::to_text`].
    pub fn from_text(text: &str) -> Result<Self, Error> {
        let mut package_id = String::new();
        let mut version = String::new();
        let mut title = String::new();
        let mut install_root = String::from(DEFAULT_APPLICATIONS_DIR);
        let mut receipt_path = String::new();
        let mut launcher_paths = Vec::new();
        let mut installed_dirs = Vec::new();
        let mut installed_files = Vec::new();
        let mut installed_symlinks = Vec::new();

        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Some((key, val)) = line.split_once('=') else {
                return Err(Error::InvalidFormat("malformed receipt line"));
            };
            match key {
                "id" => package_id = String::from(val),
                "version" => version = String::from(val),
                "title" => title = String::from(val),
                "root" => install_root = String::from(val),
                "receipt" => receipt_path = String::from(val),
                "launcher" => launcher_paths.push(String::from(val)),
                "dir" => installed_dirs.push(String::from(val)),
                "file" => installed_files.push(String::from(val)),
                "symlink" => installed_symlinks.push(String::from(val)),
                _ => {}
            }
        }

        if package_id.is_empty() {
            return Err(Error::InvalidFormat("receipt missing package id"));
        }
        Ok(Self {
            package_id,
            version,
            title,
            install_root,
            receipt_path,
            launcher_paths,
            installed_files,
            installed_symlinks,
            installed_dirs,
        })
    }
}

/// Summary returned after a successful installation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallResult {
    pub plan: InstallPlan,
    pub receipt: Receipt,
}

/// Summary returned after uninstalling a package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UninstallReport {
    pub package_id: String,
    pub removed_files: usize,
    pub removed_symlinks: usize,
    pub removed_dirs: usize,
    pub removed_launchers: usize,
    pub receipt_removed: bool,
}

/// Inspect, validate, and install a macOS flat `.pkg` onto `fs`.
pub fn install_pkg(fs: &mut dyn TargetFs, pkg_bytes: &[u8], config: &InstallConfig) -> Result<InstallResult, Error> {
    let pkg = PkgPackage::parse_with_limits(pkg_bytes, &config.limits)?;
    let plan = pkg.build_install_plan(&config.applications_dir)?;
    install_plan(fs, plan, config)
}

/// Inspect, validate, and install `.app` bundles from a UDIF `.dmg` onto `fs`.
pub fn install_dmg(fs: &mut dyn TargetFs, dmg_bytes: &[u8], config: &InstallConfig) -> Result<InstallResult, Error> {
    let dmg = DmgArchive::parse_with_limits(dmg_bytes, &config.limits)?;
    let plan = dmg.build_install_plan(&config.applications_dir, &config.limits)?;
    install_plan(fs, plan, config)
}

/// Execute a prepared [`InstallPlan`], validating `Info.plist` files, preserving
/// executable modes & symlinks, writing launcher metadata, and recording a receipt.
pub fn install_plan(fs: &mut dyn TargetFs, plan: InstallPlan, config: &InstallConfig) -> Result<InstallResult, Error> {
    let apps_root = normalize_abs_dir(&plan.install_root)?;
    let receipts_dir = normalize_abs_dir(&config.receipts_dir)?;
    let launchers_dir = normalize_abs_dir(&config.launchers_dir)?;

    if plan.apps.is_empty() {
        return Err(Error::InvalidFormat("install plan contains no valid .app bundle"));
    }
    for app in &plan.apps {
        if app.identifier.is_empty() {
            return Err(Error::InvalidFormat("app bundle missing CFBundleIdentifier"));
        }
    }

    fs.create_dir_all(&apps_root).map_err(Error::Fs)?;
    let mut installed_dirs = Vec::new();
    let mut installed_files = Vec::new();
    let mut installed_symlinks = Vec::new();

    for entry in &plan.entries {
        let Some(rel) = sanitize_rel_path(&entry.path)? else {
            continue;
        };
        let dest = join_abs(&apps_root, &rel);
        match entry.kind {
            PayloadKind::Directory => {
                fs.create_dir_all(&dest).map_err(Error::Fs)?;
                record_unique(&mut installed_dirs, dest);
            }
            PayloadKind::File => {
                if let Some(parent) = parent_dir(&dest) {
                    fs.create_dir_all(parent).map_err(Error::Fs)?;
                    record_parent_dirs(&mut installed_dirs, &apps_root, parent);
                }
                let mode = entry.mode & 0o7777;
                fs.write_file(&dest, &entry.data, if mode == 0 { 0o644 } else { mode }).map_err(Error::Fs)?;
                record_unique(&mut installed_files, dest);
            }
            PayloadKind::Symlink => {
                let target =
                    entry.symlink_target.as_deref().ok_or(Error::InvalidFormat("symlink entry missing target"))?;
                if let Some(parent) = parent_dir(&dest) {
                    fs.create_dir_all(parent).map_err(Error::Fs)?;
                    record_parent_dirs(&mut installed_dirs, &apps_root, parent);
                }
                fs.create_symlink(&dest, target).map_err(Error::Fs)?;
                record_unique(&mut installed_symlinks, dest);
            }
        }
    }

    // Write launcher descriptors.
    let mut launcher_paths = Vec::new();
    if !plan.launchers.is_empty() {
        fs.create_dir_all(&launchers_dir).map_err(Error::Fs)?;
        for launcher in &plan.launchers {
            let file_name = format!("{}.launcher", sanitize_filename(&launcher.identifier));
            let lpath = join_abs(&launchers_dir, &file_name);
            let content = format_launcher_entry(launcher);
            fs.write_file(&lpath, content.as_bytes(), 0o644).map_err(Error::Fs)?;
            launcher_paths.push(lpath);
        }
    }

    // Persist receipt for clean uninstall.
    fs.create_dir_all(&receipts_dir).map_err(Error::Fs)?;
    let receipt_name = format!("{}.receipt", sanitize_filename(&plan.package_id));
    let receipt_path = join_abs(&receipts_dir, &receipt_name);
    let receipt = Receipt {
        package_id: plan.package_id.clone(),
        version: plan.version.clone(),
        title: plan.title.clone(),
        install_root: apps_root,
        receipt_path: receipt_path.clone(),
        launcher_paths,
        installed_files,
        installed_symlinks,
        installed_dirs,
    };
    fs.write_file(&receipt_path, receipt.to_text().as_bytes(), 0o644).map_err(Error::Fs)?;

    Ok(InstallResult { plan, receipt })
}

/// Uninstall a package described by `receipt`, removing files, symlinks,
/// empty directories (deepest first), launcher entries, and the receipt file.
pub fn uninstall(fs: &mut dyn TargetFs, receipt: &Receipt) -> Result<UninstallReport, Error> {
    let mut report = UninstallReport { package_id: receipt.package_id.clone(), ..UninstallReport::default() };

    for path in &receipt.installed_files {
        if fs.exists(path) {
            fs.remove_file(path).map_err(Error::Fs)?;
            report.removed_files += 1;
        }
    }

    for path in &receipt.installed_symlinks {
        if fs.exists(path) {
            fs.remove_file(path).map_err(Error::Fs)?;
            report.removed_symlinks += 1;
        }
    }

    for path in &receipt.launcher_paths {
        if fs.exists(path) {
            fs.remove_file(path).map_err(Error::Fs)?;
            report.removed_launchers += 1;
        }
    }

    // Remove directories deepest-first so children disappear before parents.
    let mut dirs = receipt.installed_dirs.clone();
    dirs.sort_by(|a, b| b.matches('/').count().cmp(&a.matches('/').count()).then_with(|| b.cmp(a)));
    for dir in &dirs {
        if fs.exists(dir) && fs.remove_dir(dir).is_ok() {
            report.removed_dirs += 1;
        }
    }

    if !receipt.receipt_path.is_empty() && fs.exists(&receipt.receipt_path) {
        fs.remove_file(&receipt.receipt_path).map_err(Error::Fs)?;
        report.receipt_removed = true;
    }

    Ok(report)
}

/// Load a receipt by `package_id` from `receipts_dir` and uninstall it.
pub fn uninstall_by_id(fs: &mut dyn TargetFs, package_id: &str, receipts_dir: &str) -> Result<UninstallReport, Error> {
    let dir = normalize_abs_dir(receipts_dir)?;
    let path = join_abs(&dir, &format!("{}.receipt", sanitize_filename(package_id)));
    let bytes = fs.read_file(&path).map_err(Error::Fs)?;
    let text = core::str::from_utf8(&bytes).map_err(|_| Error::InvalidFormat("non-UTF-8 receipt file"))?;
    let receipt = Receipt::from_text(text)?;
    uninstall(fs, &receipt)
}

fn format_launcher_entry(l: &LauncherEntry) -> String {
    let mut s = String::new();
    s.push_str(&format!("name={}\n", l.name));
    s.push_str(&format!("id={}\n", l.identifier));
    s.push_str(&format!("bundle={}\n", l.bundle_path));
    if let Some(exec) = &l.exec_path {
        s.push_str(&format!("exec={exec}\n"));
    }
    if let Some(icon) = &l.icon_path {
        s.push_str(&format!("icon={icon}\n"));
    }
    if let Some(ver) = &l.version {
        s.push_str(&format!("version={ver}\n"));
    }
    s
}

fn sanitize_filename(id: &str) -> String {
    let cleaned: String =
        id.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    if cleaned.is_empty() { String::from("package") } else { cleaned }
}

fn join_abs(root: &str, rel: &str) -> String {
    let base = root.trim_end_matches('/');
    if base.is_empty() { format!("/{rel}") } else { format!("{base}/{rel}") }
}

fn parent_dir(path: &str) -> Option<&str> {
    let idx = path.rfind('/')?;
    if idx == 0 { Some("/") } else { Some(&path[..idx]) }
}

fn record_unique(list: &mut Vec<String>, path: String) {
    if !list.iter().any(|existing| existing == &path) {
        list.push(path);
    }
}

fn record_parent_dirs(list: &mut Vec<String>, root: &str, dir: &str) {
    let mut cur = dir;
    while cur != "/" && cur != root && cur.starts_with(root) {
        record_unique(list, String::from(cur));
        match parent_dir(cur) {
            Some(p) if p != cur => cur = p,
            _ => break,
        }
    }
}

/// Stored entry inside [`MemoryFs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryEntry {
    Directory,
    File { data: Vec<u8>, mode: u32 },
    Symlink { target: String },
}

/// Simple deterministic in-memory [`TargetFs`] implementation for tests and staging.
#[derive(Clone, Debug, Default)]
pub struct MemoryFs {
    entries: BTreeMap<String, MemoryEntry>,
}

impl MemoryFs {
    pub fn new() -> Self {
        let mut entries = BTreeMap::new();
        entries.insert(String::from("/"), MemoryEntry::Directory);
        Self { entries }
    }

    /// Inspect an entry directly by absolute path.
    pub fn entry(&self, path: &str) -> Option<&MemoryEntry> {
        let norm = normalize_abs_dir(path).ok()?;
        self.entries.get(&norm)
    }

    /// Return all paths currently stored (excluding `/`).
    pub fn paths(&self) -> Vec<&str> {
        self.entries.keys().map(String::as_str).filter(|p| *p != "/").collect()
    }

    /// Return the POSIX mode of a regular file, if present.
    pub fn file_mode(&self, path: &str) -> Option<u32> {
        match self.entry(path)? {
            MemoryEntry::File { mode, .. } => Some(*mode),
            _ => None,
        }
    }

    /// Return the target of a symlink, if present.
    pub fn symlink_target(&self, path: &str) -> Option<&str> {
        match self.entry(path)? {
            MemoryEntry::Symlink { target } => Some(target.as_str()),
            _ => None,
        }
    }
}

impl TargetFs for MemoryFs {
    fn create_dir_all(&mut self, path: &str) -> Result<(), FsError> {
        let norm = normalize_abs_dir(path).map_err(|_| FsError::InvalidPath)?;
        if norm == "/" {
            self.entries.entry(norm).or_insert(MemoryEntry::Directory);
            return Ok(());
        }
        let mut cur = String::new();
        for seg in norm.split('/').filter(|s| !s.is_empty()) {
            cur.push('/');
            cur.push_str(seg);
            match self.entries.get(&cur) {
                Some(MemoryEntry::Directory) => {}
                Some(_) => return Err(FsError::AlreadyExists),
                None => {
                    self.entries.insert(cur.clone(), MemoryEntry::Directory);
                }
            }
        }
        Ok(())
    }

    fn write_file(&mut self, path: &str, data: &[u8], mode: u32) -> Result<(), FsError> {
        let norm = normalize_abs_dir(path).map_err(|_| FsError::InvalidPath)?;
        if norm == "/" {
            return Err(FsError::InvalidPath);
        }
        if let Some(parent) = parent_dir(&norm)
            && !matches!(self.entries.get(parent), Some(MemoryEntry::Directory))
        {
            return Err(FsError::NotFound);
        }
        self.entries.insert(norm, MemoryEntry::File { data: data.to_vec(), mode });
        Ok(())
    }

    fn create_symlink(&mut self, path: &str, target: &str) -> Result<(), FsError> {
        let norm = normalize_abs_dir(path).map_err(|_| FsError::InvalidPath)?;
        if norm == "/" {
            return Err(FsError::InvalidPath);
        }
        if let Some(parent) = parent_dir(&norm)
            && !matches!(self.entries.get(parent), Some(MemoryEntry::Directory))
        {
            return Err(FsError::NotFound);
        }
        self.entries.insert(norm, MemoryEntry::Symlink { target: String::from(target) });
        Ok(())
    }

    fn read_file(&self, path: &str) -> Result<Vec<u8>, FsError> {
        let norm = normalize_abs_dir(path).map_err(|_| FsError::InvalidPath)?;
        match self.entries.get(&norm) {
            Some(MemoryEntry::File { data, .. }) => Ok(data.clone()),
            Some(_) => Err(FsError::InvalidPath),
            None => Err(FsError::NotFound),
        }
    }

    fn remove_file(&mut self, path: &str) -> Result<(), FsError> {
        let norm = normalize_abs_dir(path).map_err(|_| FsError::InvalidPath)?;
        match self.entries.get(&norm) {
            Some(MemoryEntry::File { .. } | MemoryEntry::Symlink { .. }) => {
                self.entries.remove(&norm);
                Ok(())
            }
            Some(MemoryEntry::Directory) => Err(FsError::InvalidPath),
            None => Err(FsError::NotFound),
        }
    }

    fn remove_dir(&mut self, path: &str) -> Result<(), FsError> {
        let norm = normalize_abs_dir(path).map_err(|_| FsError::InvalidPath)?;
        if norm == "/" {
            return Err(FsError::InvalidPath);
        }
        if !matches!(self.entries.get(&norm), Some(MemoryEntry::Directory)) {
            return Err(FsError::NotFound);
        }
        let prefix = format!("{norm}/");
        if self.entries.keys().any(|k| k.starts_with(&prefix)) {
            return Err(FsError::NotEmpty);
        }
        self.entries.remove(&norm);
        Ok(())
    }

    fn exists(&self, path: &str) -> bool {
        normalize_abs_dir(path).is_ok_and(|norm| self.entries.contains_key(&norm))
    }
}
