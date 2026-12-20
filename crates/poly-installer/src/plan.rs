//! Deterministic installation plan and step-by-step execution engine.
//!
//! All system side effects go through [`TargetBackend`], so host unit tests
//! can run the entire 6-step installation end-to-end against [`MemoryBackend`]
//! and verify the written GPT headers + CRC32, FAT32 ESP + ext4 root format
//! calls, installed desktops/browser, `/etc/passwd` + `/etc/shadow`, and UEFI
//! boot entry.

use crate::config::{DEFAULT_SHADOW_DAY, GeneratedConfig, UefiBootEntry, generate_config};
use crate::crypt::CryptError;
use crate::gpt::{DiskStorage, GptError, GptLayout, Guid, MemoryDisk, ParsedGpt, validate_gpt};
use crate::state::{
    BrowserChoice, DesktopChoice, InstallSummary, InstallerWizard, PRIMARY_GID, PRIMARY_UID, ValidationError,
};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

/// Ordered phases displayed in step 6's progress log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InstallPhase {
    PartitionGpt,
    FormatFilesystems,
    InstallBaseAndDesktop,
    WriteSystemConfig,
    RegisterUefiBoot,
    Complete,
}

impl InstallPhase {
    /// Human-readable phase label.
    pub const fn label(self) -> &'static str {
        match self {
            InstallPhase::PartitionGpt => "Partition GPT",
            InstallPhase::FormatFilesystems => "Format ESP & ext4",
            InstallPhase::InstallBaseAndDesktop => "Install base OS, desktop(s) & browser",
            InstallPhase::WriteSystemConfig => "Write system configuration",
            InstallPhase::RegisterUefiBoot => "Register UEFI boot entry",
            InstallPhase::Complete => "Ready to reboot",
        }
    }
}

/// One progress event emitted while executing an [`InstallPlan`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallLogEntry {
    pub phase: InstallPhase,
    pub progress_pct: u8,
    pub message: String,
}

/// Error returned by a [`TargetBackend`] operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendError {
    pub message: String,
}

impl BackendError {
    pub fn new(message: impl Into<String>) -> Self {
        BackendError { message: message.into() }
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// Top-level error returned by [`InstallPlan::from_wizard`] or [`InstallRunner::execute`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallError {
    Validation(ValidationError),
    Gpt(GptError),
    Crypt(CryptError),
    Backend(BackendError),
}

impl From<ValidationError> for InstallError {
    fn from(e: ValidationError) -> Self {
        InstallError::Validation(e)
    }
}

impl From<GptError> for InstallError {
    fn from(e: GptError) -> Self {
        InstallError::Gpt(e)
    }
}

impl From<CryptError> for InstallError {
    fn from(e: CryptError) -> Self {
        InstallError::Crypt(e)
    }
}

impl From<BackendError> for InstallError {
    fn from(e: BackendError) -> Self {
        InstallError::Backend(e)
    }
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InstallError::Validation(e) => fmt::Display::fmt(e, f),
            InstallError::Gpt(e) => fmt::Display::fmt(e, f),
            InstallError::Crypt(e) => fmt::Display::fmt(e, f),
            InstallError::Backend(e) => fmt::Display::fmt(e, f),
        }
    }
}

/// Deterministic, side-effect-free installation plan built from validated wizard choices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallPlan {
    pub summary: InstallSummary,
    pub gpt: GptLayout,
    pub config: GeneratedConfig,
}

impl InstallPlan {
    /// Build a deterministic install plan from a completed wizard state.
    pub fn from_wizard(
        wizard: &InstallerWizard,
        salt: &str,
        guid_seed: &[u8],
        shadow_day: u64,
        crypt_rounds: Option<u32>,
    ) -> Result<Self, InstallError> {
        let summary = wizard.build_summary()?;
        let disk_guid = Guid::deterministic(guid_seed, 1);
        let esp_guid = Guid::deterministic(guid_seed, 2);
        let root_guid = Guid::deterministic(guid_seed, 3);
        let gpt =
            GptLayout::plan_poly(summary.disk.size_bytes, summary.disk.sector_size, disk_guid, esp_guid, root_guid)?;
        let config = generate_config(&summary, &gpt, &wizard.user.password, salt, shadow_day, crypt_rounds)?;
        Ok(InstallPlan { summary, gpt, config })
    }

    /// Convenience builder with default shadow day and standard 5000 SHA-512 rounds.
    pub fn from_wizard_default(wizard: &InstallerWizard, salt: &str) -> Result<Self, InstallError> {
        let seed = format!("{}:{}", wizard.user.username, wizard.user.hostname);
        Self::from_wizard(wizard, salt, seed.as_bytes(), DEFAULT_SHADOW_DAY, None)
    }
}

/// Result returned when an installation completes and passes GPT verification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallReport {
    pub verified_gpt: ParsedGpt,
    pub uefi_entry: UefiBootEntry,
    pub written_files: Vec<String>,
    pub installed_desktops: Vec<DesktopChoice>,
    pub default_browser: BrowserChoice,
    pub first_boot_autologin: bool,
    pub reboot_ready: bool,
    pub log: Vec<InstallLogEntry>,
}

/// Abstraction over target disk, formatters, package installer, filesystem, and UEFI firmware.
pub trait TargetBackend {
    /// Total disk capacity in bytes.
    fn disk_size_bytes(&self) -> u64;
    /// Write raw bytes to the target disk at byte `offset`.
    fn disk_write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), BackendError>;
    /// Read raw bytes from the target disk at byte `offset`.
    fn disk_read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), BackendError>;
    /// Format the EFI System Partition as FAT32.
    fn format_fat32_esp(&mut self, start_lba: u64, sector_count: u64, label: &str) -> Result<(), BackendError>;
    /// Format the root partition as ext4.
    fn format_ext4_root(&mut self, start_lba: u64, sector_count: u64, label: &str) -> Result<(), BackendError>;
    /// Copy/unpack the base OS image onto the formatted root filesystem.
    fn install_base_os(&mut self) -> Result<(), BackendError>;
    /// Install a desktop environment's pinned package set (no-op for built-in Poly Desktop).
    fn install_desktop_packages(&mut self, desktop: DesktopChoice, package_set: &[&str]) -> Result<(), BackendError>;
    /// Install the chosen browser if not preinstalled (no-op for Chromium).
    fn install_browser(&mut self, browser: BrowserChoice, package: Option<&str>) -> Result<(), BackendError>;
    /// Create a directory in the target root with ownership and POSIX permissions.
    fn create_dir(&mut self, path: &str, owner_uid: u32, owner_gid: u32, mode: u32) -> Result<(), BackendError>;
    /// Write a file in the target root with POSIX permissions.
    fn write_file(&mut self, path: &str, content: &[u8], mode: u32) -> Result<(), BackendError>;
    /// Register the UEFI boot entry pointing to `\EFI\POLY\BOOTX64.EFI`.
    fn register_uefi_boot_entry(&mut self, entry: &UefiBootEntry) -> Result<(), BackendError>;
    /// Flush all disk and filesystem writes before rebooting.
    fn sync(&mut self) -> Result<(), BackendError>;
}

/// Adapter letting `gpt::GptLayout::write_to` and `gpt::validate_gpt` talk to any `TargetBackend`.
struct BackendDiskAdapter<'a, B: TargetBackend>(&'a mut B);

impl<B: TargetBackend> DiskStorage for BackendDiskAdapter<'_, B> {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), GptError> {
        self.0.disk_read_at(offset, buf).map_err(|_| GptError::IoError)
    }

    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), GptError> {
        self.0.disk_write_at(offset, data).map_err(|_| GptError::IoError)
    }

    fn size_bytes(&self) -> u64 {
        self.0.disk_size_bytes()
    }
}

/// Executes an [`InstallPlan`] sequentially against any [`TargetBackend`].
#[derive(Debug, Default)]
pub struct InstallRunner;

impl InstallRunner {
    /// Execute every install phase in order, verifying GPT integrity immediately
    /// after writing it and reporting structured progress events via `on_progress`.
    pub fn execute<B: TargetBackend>(
        plan: &InstallPlan,
        backend: &mut B,
        mut on_progress: impl FnMut(&InstallLogEntry),
    ) -> Result<InstallReport, InstallError> {
        let mut log = Vec::new();
        let mut emit = |phase: InstallPhase, progress_pct: u8, message: String| {
            let entry = InstallLogEntry { phase, progress_pct, message };
            on_progress(&entry);
            log.push(entry);
        };

        // Phase 1: Partition GPT & verify round-trip immediately.
        emit(
            InstallPhase::PartitionGpt,
            5,
            format!(
                "Writing protective MBR and GPT tables to {} ({})",
                plan.summary.disk.path,
                plan.summary.disk.size_gib_string()
            ),
        );
        let verified_gpt = {
            let mut adapter = BackendDiskAdapter(backend);
            plan.gpt.write_to(&mut adapter)?;
            validate_gpt(&adapter, plan.gpt.total_bytes, plan.gpt.sector_size)?
        };
        emit(
            InstallPhase::PartitionGpt,
            18,
            format!(
                "Verified GPT header CRC32 {:#010x} (backup {:#010x}), {} partitions",
                verified_gpt.primary_header_crc32,
                verified_gpt.backup_header_crc32,
                verified_gpt.partitions.len()
            ),
        );

        // Phase 2: Format FAT32 ESP & ext4 root.
        emit(
            InstallPhase::FormatFilesystems,
            24,
            format!(
                "Formatting EFI System Partition (FAT32, LBAs {}..={})",
                plan.gpt.esp.first_lba, plan.gpt.esp.last_lba
            ),
        );
        backend.format_fat32_esp(plan.gpt.esp.first_lba, plan.gpt.esp.sector_count(), "POLY_EFI")?;
        emit(
            InstallPhase::FormatFilesystems,
            34,
            format!("Formatting root partition (ext4, LBAs {}..={})", plan.gpt.root.first_lba, plan.gpt.root.last_lba),
        );
        backend.format_ext4_root(plan.gpt.root.first_lba, plan.gpt.root.sector_count(), "POLY_ROOT")?;

        // Phase 3: Base OS + chosen desktop(s) + browser.
        emit(InstallPhase::InstallBaseAndDesktop, 42, String::from("Installing base Poly OS image"));
        backend.install_base_os()?;

        let desktop_count = plan.summary.desktops.len().max(1);
        for (i, &desktop) in plan.summary.desktops.iter().enumerate() {
            let pct = 50 + ((i + 1) * 18 / desktop_count) as u8;
            emit(InstallPhase::InstallBaseAndDesktop, pct, format!("Configuring desktop: {}", desktop.display_name()));
            let pkgs = desktop.package_set();
            backend.install_desktop_packages(desktop, &pkgs)?;
        }

        emit(
            InstallPhase::InstallBaseAndDesktop,
            74,
            format!(
                "Configuring default browser: {}{}",
                plan.summary.browser.display_name(),
                if plan.summary.browser.preinstalled() { " (preinstalled)" } else { "" }
            ),
        );
        backend.install_browser(plan.summary.browser, plan.summary.browser.package_name())?;

        // Phase 4: Create user home directories and write config tree.
        emit(
            InstallPhase::WriteSystemConfig,
            80,
            format!(
                "Creating user '{}' ({} / {})",
                plan.summary.username, plan.summary.linux_home, plan.summary.windows_profile
            ),
        );
        backend.create_dir(&plan.summary.linux_home, PRIMARY_UID, PRIMARY_GID, 0o750)?;
        backend.create_dir(&format!("{}/.config", plan.summary.linux_home), PRIMARY_UID, PRIMARY_GID, 0o755)?;
        backend.create_dir(&format!("{}/.config/poly", plan.summary.linux_home), PRIMARY_UID, PRIMARY_GID, 0o755)?;
        backend.create_dir("/etc/poly", 0, 0, 0o755)?;
        backend.create_dir("/var/lib/poly/users", 0, 0, 0o755)?;
        backend.create_dir("/etc/xdg", 0, 0, 0o755)?;

        let mut written_files = Vec::with_capacity(plan.config.files.len());
        for cfg in &plan.config.files {
            backend.write_file(&cfg.path, cfg.content.as_bytes(), cfg.mode)?;
            written_files.push(cfg.path.clone());
        }
        emit(InstallPhase::WriteSystemConfig, 90, format!("Wrote {} system configuration files", written_files.len()));

        // Phase 5: Register UEFI boot entry & sync.
        emit(
            InstallPhase::RegisterUefiBoot,
            95,
            format!(
                "Registering UEFI boot entry '{}' ({})",
                plan.config.uefi_entry.label, plan.config.uefi_entry.loader_path
            ),
        );
        backend.register_uefi_boot_entry(&plan.config.uefi_entry)?;
        backend.sync()?;

        // Phase 6: Complete.
        emit(
            InstallPhase::Complete,
            100,
            format!(
                "Installation complete. Reboot to log into {} as '{}'.",
                plan.summary.primary_desktop.display_name(),
                plan.summary.username
            ),
        );

        Ok(InstallReport {
            verified_gpt,
            uefi_entry: plan.config.uefi_entry.clone(),
            written_files,
            installed_desktops: plan.summary.desktops.clone(),
            default_browser: plan.summary.browser,
            first_boot_autologin: plan.summary.first_boot_autologin,
            reboot_ready: true,
            log,
        })
    }
}

/// Recorded filesystem file written into [`MemoryBackend`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedFile {
    pub content: Vec<u8>,
    pub mode: u32,
}

/// Recorded directory created in [`MemoryBackend`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedDir {
    pub owner_uid: u32,
    pub owner_gid: u32,
    pub mode: u32,
}

/// Recorded filesystem format call in [`MemoryBackend`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatRecord {
    pub kind: String,
    pub start_lba: u64,
    pub sector_count: u64,
    pub label: String,
}

/// Full in-memory [`TargetBackend`] for end-to-end host testing (zero disk I/O).
#[derive(Clone, Debug)]
pub struct MemoryBackend {
    pub disk: MemoryDisk,
    pub formats: Vec<FormatRecord>,
    pub base_os_installed: bool,
    pub installed_desktops: Vec<(DesktopChoice, Vec<String>)>,
    pub installed_browser: Option<(BrowserChoice, Option<String>)>,
    pub dirs: BTreeMap<String, RecordedDir>,
    pub files: BTreeMap<String, RecordedFile>,
    pub uefi_entry: Option<UefiBootEntry>,
    pub synced: bool,
}

impl MemoryBackend {
    /// Create a fresh in-memory backend with a sparse disk of `disk_size_bytes`.
    pub fn new(disk_size_bytes: u64) -> Self {
        MemoryBackend {
            disk: MemoryDisk::new(disk_size_bytes),
            formats: Vec::new(),
            base_os_installed: false,
            installed_desktops: Vec::new(),
            installed_browser: None,
            dirs: BTreeMap::new(),
            files: BTreeMap::new(),
            uefi_entry: None,
            synced: false,
        }
    }

    /// Read a written file as UTF-8 text.
    pub fn read_text(&self, path: &str) -> Option<&str> {
        self.files.get(path).and_then(|f| core::str::from_utf8(&f.content).ok())
    }
}

impl TargetBackend for MemoryBackend {
    fn disk_size_bytes(&self) -> u64 {
        self.disk.size_bytes()
    }

    fn disk_write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), BackendError> {
        self.disk.write_at(offset, data).map_err(|e| BackendError::new(e.message()))
    }

    fn disk_read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), BackendError> {
        self.disk.read_at(offset, buf).map_err(|e| BackendError::new(e.message()))
    }

    fn format_fat32_esp(&mut self, start_lba: u64, sector_count: u64, label: &str) -> Result<(), BackendError> {
        self.formats.push(FormatRecord {
            kind: String::from("fat32"),
            start_lba,
            sector_count,
            label: label.to_string(),
        });
        Ok(())
    }

    fn format_ext4_root(&mut self, start_lba: u64, sector_count: u64, label: &str) -> Result<(), BackendError> {
        self.formats.push(FormatRecord {
            kind: String::from("ext4"),
            start_lba,
            sector_count,
            label: label.to_string(),
        });
        Ok(())
    }

    fn install_base_os(&mut self) -> Result<(), BackendError> {
        self.base_os_installed = true;
        Ok(())
    }

    fn install_desktop_packages(&mut self, desktop: DesktopChoice, package_set: &[&str]) -> Result<(), BackendError> {
        let pkgs = package_set.iter().map(|s| s.to_string()).collect();
        self.installed_desktops.push((desktop, pkgs));
        Ok(())
    }

    fn install_browser(&mut self, browser: BrowserChoice, package: Option<&str>) -> Result<(), BackendError> {
        self.installed_browser = Some((browser, package.map(str::to_string)));
        Ok(())
    }

    fn create_dir(&mut self, path: &str, owner_uid: u32, owner_gid: u32, mode: u32) -> Result<(), BackendError> {
        self.dirs.insert(path.to_string(), RecordedDir { owner_uid, owner_gid, mode });
        Ok(())
    }

    fn write_file(&mut self, path: &str, content: &[u8], mode: u32) -> Result<(), BackendError> {
        self.files.insert(path.to_string(), RecordedFile { content: content.to_vec(), mode });
        Ok(())
    }

    fn register_uefi_boot_entry(&mut self, entry: &UefiBootEntry) -> Result<(), BackendError> {
        self.uefi_entry = Some(entry.clone());
        Ok(())
    }

    fn sync(&mut self) -> Result<(), BackendError> {
        self.synced = true;
        Ok(())
    }
}
