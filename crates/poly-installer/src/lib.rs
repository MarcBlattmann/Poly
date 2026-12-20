//! Poly's lean 6-step OS installer core (roadmap Phase 12).
//!
//! Pure `no_std` + `alloc` logic tested on the host, with zero third-party
//! crates (reusing only `poly-crypto` for SHA-512 `$6$` password hashes):
//!
//! - [`state`]: the 6-step wizard state machine (Language & keyboard, Disk,
//!   User & password, Desktop, Default browser, Finish) with strict per-step
//!   validation, navigation, and summary modeling. No telemetry, account, or
//!   ad pages.
//! - [`gpt`]: pure-Rust protective MBR + primary/backup GPT partition table
//!   writer and round-trip validator with real IEEE 802.3 CRC32 (512 MiB EFI
//!   System Partition + Linux ext4 root, 1 MiB alignment).
//! - [`crypt`]: pure-Rust SHA-512 `$6$` crypt password hashing and
//!   constant-time verification built on `poly_crypto::sha512::Sha512`.
//! - [`config`]: installed system configuration generator (`/etc/passwd`,
//!   `/etc/shadow`, `/etc/group`, `/etc/hostname`, `/etc/hosts`,
//!   `/etc/locale.conf`, `/etc/vconsole.conf`, `/etc/default/keyboard`,
//!   `/etc/timezone`, `/etc/fstab`, `/etc/poly/session.conf`,
//!   `/var/lib/poly/users/<name>.conf`, `/etc/poly/first-boot.conf`,
//!   `/etc/poly/homes.conf`, `/etc/poly/installer-result.json`,
//!   `/etc/xdg/mimeapps.list`, `~/.config/poly/shell.conf`, and UEFI boot
//!   entry metadata).
//! - [`plan`]: deterministic installation plan and step-by-step execution
//!   engine over the [`plan::TargetBackend`] trait, plus an in-memory
//!   [`plan::MemoryBackend`] for end-to-end host tests.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod config;
pub mod crypt;
pub mod gpt;
pub mod plan;
pub mod state;

pub use config::{ConfigFile, GeneratedConfig, UefiBootEntry, generate_config};
pub use crypt::{CryptError, DEFAULT_ROUNDS, sha512_crypt, verify_sha512_crypt};
pub use gpt::{
    ALIGN_BYTES, ESP_SIZE_BYTES, ESP_TYPE_GUID, GptError, GptLayout, Guid, LINUX_ROOT_TYPE_GUID, MemoryDisk, ParsedGpt,
    ParsedPartition, crc32_ieee, validate_gpt,
};
pub use plan::{
    BackendError, InstallError, InstallLogEntry, InstallPhase, InstallPlan, InstallReport, InstallRunner,
    MemoryBackend, RecordedDir, RecordedFile, TargetBackend,
};
pub use state::{
    BASE_INSTALLED_MIB, BlockDeviceInfo, BrowserChoice, DesktopChoice, DiskPlanPreview, InstallSummary, InstallerStep,
    InstallerWizard, KEYBOARDS, KeyboardOption, LOCALES, LocaleOption, MIN_DISK_BYTES, MIN_PASSWORD_LEN,
    PasswordStrength, UserAccountInput, ValidationError, find_keyboard, find_locale,
};

#[cfg(test)]
mod tests;
