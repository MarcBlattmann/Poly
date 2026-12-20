//! The 6-step lean OS installer wizard state machine (roadmap Phase 12).
//!
//! Asks only six things, with zero telemetry, account, or ad pages:
//! 1. Language & keyboard (locale, timezone default from locale, XKB layout + live test field)
//! 2. Disk (block devices, clean GPT + ESP FAT32 + ext4 root preview, wipe confirmation)
//! 3. User & password (real non-root POSIX account, full name, password + confirm)
//! 4. Desktop (Poly Desktop default, GNOME, KDE Plasma; multi-select + primary)
//! 5. Default browser (Chromium preinstalled default, Firefox, Google Chrome on request)
//! 6. Finish (summary of the 5 choices, ready to install & reboot into first boot)

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

/// Minimum disk size accepted by the installer: 8 GiB.
pub const MIN_DISK_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Base Debian + Chromium root disk size estimate (MiB), per `docs/desktop-sessions-plan.md` §6.2.
pub const BASE_INSTALLED_MIB: u32 = 1100;
/// Minimum password length accepted by the installer.
pub const MIN_PASSWORD_LEN: usize = 8;
/// Default hostname when the user does not customize it.
pub const DEFAULT_HOSTNAME: &str = "poly";
/// Primary user UID/GID created by the installer.
pub const PRIMARY_UID: u32 = 1000;
pub const PRIMARY_GID: u32 = 1000;

/// The six steps of Poly's lean OS installer, in fixed order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InstallerStep {
    LanguageKeyboard = 0,
    Disk = 1,
    UserAccount = 2,
    Desktop = 3,
    Browser = 4,
    Finish = 5,
}

impl InstallerStep {
    /// All six steps in presentation order.
    pub const ALL: [InstallerStep; 6] = [
        InstallerStep::LanguageKeyboard,
        InstallerStep::Disk,
        InstallerStep::UserAccount,
        InstallerStep::Desktop,
        InstallerStep::Browser,
        InstallerStep::Finish,
    ];

    /// 0-based index (`0..=5`).
    pub const fn index(self) -> usize {
        self as usize
    }

    /// 1-based step number (`1..=6`).
    pub const fn number(self) -> usize {
        self as usize + 1
    }

    /// Short title shown in the sidebar and page header.
    pub const fn title(self) -> &'static str {
        match self {
            InstallerStep::LanguageKeyboard => "Language & keyboard",
            InstallerStep::Disk => "Disk",
            InstallerStep::UserAccount => "User & password",
            InstallerStep::Desktop => "Desktop",
            InstallerStep::Browser => "Default browser",
            InstallerStep::Finish => "Finish",
        }
    }

    /// Brief one-line subtitle shown under the page title.
    pub const fn subtitle(self) -> &'static str {
        match self {
            InstallerStep::LanguageKeyboard => "Choose your language, time zone, and keyboard layout.",
            InstallerStep::Disk => "Select the disk where Poly will be installed. All data on it will be erased.",
            InstallerStep::UserAccount => "Create your administrator account for Poly, Windows, and macOS apps.",
            InstallerStep::Desktop => {
                "Pick your default desktop. You can install or switch desktops later in Settings."
            }
            InstallerStep::Browser => "Chromium is preinstalled. Choose your default web browser.",
            InstallerStep::Finish => "Review your choices and install Poly.",
        }
    }

    /// Next step, or `None` on [`InstallerStep::Finish`].
    pub const fn next(self) -> Option<InstallerStep> {
        match self {
            InstallerStep::LanguageKeyboard => Some(InstallerStep::Disk),
            InstallerStep::Disk => Some(InstallerStep::UserAccount),
            InstallerStep::UserAccount => Some(InstallerStep::Desktop),
            InstallerStep::Desktop => Some(InstallerStep::Browser),
            InstallerStep::Browser => Some(InstallerStep::Finish),
            InstallerStep::Finish => None,
        }
    }

    /// Previous step, or `None` on [`InstallerStep::LanguageKeyboard`].
    pub const fn prev(self) -> Option<InstallerStep> {
        match self {
            InstallerStep::LanguageKeyboard => None,
            InstallerStep::Disk => Some(InstallerStep::LanguageKeyboard),
            InstallerStep::UserAccount => Some(InstallerStep::Disk),
            InstallerStep::Desktop => Some(InstallerStep::UserAccount),
            InstallerStep::Browser => Some(InstallerStep::Desktop),
            InstallerStep::Finish => Some(InstallerStep::Browser),
        }
    }
}

/// One language/locale option with sensible timezone and keyboard defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocaleOption {
    /// POSIX locale code (e.g. `"en_US.UTF-8"`).
    pub code: &'static str,
    /// Human-readable label shown in the picker.
    pub label: &'static str,
    /// Default IANA timezone selected when this locale is chosen.
    pub default_timezone: &'static str,
    /// Default Poly keyboard layout ID selected when this locale is chosen.
    pub default_keyboard: &'static str,
}

/// Supported locales offered in step 1.
pub const LOCALES: &[LocaleOption] = &[
    LocaleOption {
        code: "en_US.UTF-8",
        label: "English (United States)",
        default_timezone: "America/New_York",
        default_keyboard: "us",
    },
    LocaleOption {
        code: "en_GB.UTF-8",
        label: "English (United Kingdom)",
        default_timezone: "Europe/London",
        default_keyboard: "gb",
    },
    LocaleOption {
        code: "de_CH.UTF-8",
        label: "Deutsch (Schweiz)",
        default_timezone: "Europe/Zurich",
        default_keyboard: "de-ch",
    },
    LocaleOption {
        code: "de_DE.UTF-8",
        label: "Deutsch (Deutschland)",
        default_timezone: "Europe/Berlin",
        default_keyboard: "de",
    },
    LocaleOption {
        code: "fr_CH.UTF-8",
        label: "Français (Suisse)",
        default_timezone: "Europe/Zurich",
        default_keyboard: "de-ch",
    },
    LocaleOption {
        code: "fr_FR.UTF-8",
        label: "Français (France)",
        default_timezone: "Europe/Paris",
        default_keyboard: "fr",
    },
    LocaleOption {
        code: "it_IT.UTF-8",
        label: "Italiano (Italia)",
        default_timezone: "Europe/Rome",
        default_keyboard: "it",
    },
    LocaleOption {
        code: "es_ES.UTF-8",
        label: "Español (España)",
        default_timezone: "Europe/Madrid",
        default_keyboard: "es",
    },
    LocaleOption {
        code: "ja_JP.UTF-8",
        label: "日本語 (日本)",
        default_timezone: "Asia/Tokyo",
        default_keyboard: "jp",
    },
];

/// One keyboard layout option mapping Poly's layout ID to XKB and vconsole names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyboardOption {
    /// Poly shell/input layout identifier (matches `poly-shell::settings::KEYBOARDS` where defined).
    pub poly_name: &'static str,
    /// XKB layout name for `/etc/default/keyboard`.
    pub xkb_layout: &'static str,
    /// Optional XKB variant for `/etc/default/keyboard`.
    pub xkb_variant: &'static str,
    /// Console keymap name for `/etc/vconsole.conf`.
    pub vconsole_keymap: &'static str,
    /// Display label.
    pub label: &'static str,
}

/// Supported keyboard layouts offered in step 1.
pub const KEYBOARDS: &[KeyboardOption] = &[
    KeyboardOption { poly_name: "us", xkb_layout: "us", xkb_variant: "", vconsole_keymap: "us", label: "English (US)" },
    KeyboardOption {
        poly_name: "de-ch",
        xkb_layout: "ch",
        xkb_variant: "de_nodeadkeys",
        vconsole_keymap: "sg",
        label: "German (Switzerland)",
    },
    KeyboardOption { poly_name: "de", xkb_layout: "de", xkb_variant: "", vconsole_keymap: "de", label: "German" },
    KeyboardOption { poly_name: "gb", xkb_layout: "gb", xkb_variant: "", vconsole_keymap: "uk", label: "English (UK)" },
    KeyboardOption { poly_name: "fr", xkb_layout: "fr", xkb_variant: "", vconsole_keymap: "fr", label: "French" },
    KeyboardOption { poly_name: "it", xkb_layout: "it", xkb_variant: "", vconsole_keymap: "it", label: "Italian" },
    KeyboardOption { poly_name: "es", xkb_layout: "es", xkb_variant: "", vconsole_keymap: "es", label: "Spanish" },
    KeyboardOption { poly_name: "jp", xkb_layout: "jp", xkb_variant: "", vconsole_keymap: "jp106", label: "Japanese" },
];

/// Look up a locale option by code.
pub fn find_locale(code: &str) -> Option<&'static LocaleOption> {
    LOCALES.iter().find(|l| l.code == code)
}

/// Look up a keyboard option by Poly name or XKB layout name.
pub fn find_keyboard(name: &str) -> Option<&'static KeyboardOption> {
    KEYBOARDS.iter().find(|k| k.poly_name == name || k.xkb_layout == name)
}

/// Check whether a timezone string looks like a valid IANA zone or `"UTC"`.
pub fn is_valid_timezone(tz: &str) -> bool {
    if tz.is_empty() || tz.len() > 64 {
        return false;
    }
    if tz == "UTC" {
        return true;
    }
    let Some((region, rest)) = tz.split_once('/') else {
        return false;
    };
    !region.is_empty()
        && !rest.is_empty()
        && tz.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'+'))
}

/// A discovered block device presented in step 2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockDeviceInfo {
    /// Device node path (e.g. `"/dev/nvme0n1"`, `"/dev/vda"`).
    pub path: String,
    /// Human-readable model string.
    pub model: String,
    /// Total capacity in bytes.
    pub size_bytes: u64,
    /// Logical sector size in bytes (512 or 4096).
    pub sector_size: u32,
    /// Whether the device is removable media.
    pub removable: bool,
    /// Whether this device currently holds the live install medium.
    pub is_install_medium: bool,
}

impl BlockDeviceInfo {
    /// Whether this disk can be targeted for installation.
    pub fn eligible(&self) -> bool {
        !self.is_install_medium && self.size_bytes >= MIN_DISK_BYTES && matches!(self.sector_size, 512 | 4096)
    }

    /// Preview of the clean GPT partition plan (512 MiB ESP + remaining ext4 root).
    pub fn partition_preview(&self) -> Option<DiskPlanPreview> {
        if !self.eligible() {
            return None;
        }
        let esp_bytes = crate::gpt::ESP_SIZE_BYTES;
        let overhead = crate::gpt::ALIGN_BYTES * 2;
        let root_bytes = self.size_bytes.checked_sub(esp_bytes + overhead)?;
        Some(DiskPlanPreview { esp_bytes, root_bytes, usable_bytes: esp_bytes + root_bytes })
    }

    /// Human-readable capacity in GiB (e.g. `"64.0 GiB"`).
    pub fn size_gib_string(&self) -> String {
        let tenths = (self.size_bytes as u128 * 10) / (1024 * 1024 * 1024);
        format!("{}.{} GiB", tenths / 10, tenths % 10)
    }
}

/// Summary of the planned GPT layout shown on step 2 and step 6.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskPlanPreview {
    pub esp_bytes: u64,
    pub root_bytes: u64,
    pub usable_bytes: u64,
}

/// Rough password strength indicator for the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PasswordStrength {
    TooShort,
    Weak,
    Fair,
    Strong,
}

/// User account details entered in step 3.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserAccountInput {
    /// Real non-root POSIX username.
    pub username: String,
    /// Full display name (GECOS field).
    pub full_name: String,
    /// Plaintext password (cleared after hashing during install).
    pub password: String,
    /// Confirmation password; must match `password`.
    pub password_confirm: String,
    /// Machine hostname (defaults to `"poly"`).
    pub hostname: String,
}

impl Default for UserAccountInput {
    fn default() -> Self {
        UserAccountInput {
            username: String::new(),
            full_name: String::new(),
            password: String::new(),
            password_confirm: String::new(),
            hostname: String::from(DEFAULT_HOSTNAME),
        }
    }
}

impl UserAccountInput {
    /// Linux home directory (`/home/<username>`).
    pub fn linux_home(&self) -> String {
        format!("/home/{}", self.username)
    }

    /// Matching Windows personality profile directory (`C:\Users\<username>`).
    pub fn windows_profile(&self) -> String {
        format!("C:\\Users\\{}", self.username)
    }

    /// Matching macOS personality home directory (`/Users/<username>`).
    pub fn macos_home(&self) -> String {
        format!("/Users/{}", self.username)
    }

    /// Evaluate password strength for UI feedback.
    pub fn password_strength(&self) -> PasswordStrength {
        let len = self.password.len();
        if len < MIN_PASSWORD_LEN {
            return PasswordStrength::TooShort;
        }
        let mut classes = 0u8;
        if self.password.bytes().any(|b| b.is_ascii_lowercase()) {
            classes += 1;
        }
        if self.password.bytes().any(|b| b.is_ascii_uppercase()) {
            classes += 1;
        }
        if self.password.bytes().any(|b| b.is_ascii_digit()) {
            classes += 1;
        }
        if self.password.bytes().any(|b| !b.is_ascii_alphanumeric()) {
            classes += 1;
        }
        if len >= 12 && classes >= 3 {
            PasswordStrength::Strong
        } else if classes >= 2 {
            PasswordStrength::Fair
        } else {
            PasswordStrength::Weak
        }
    }
}

/// Validate a POSIX username according to Debian/POSIX conventions (delegating to `poly-session::users`).
pub fn validate_username(name: &str) -> Result<(), ValidationError> {
    poly_session::users::validate_username(name).map_err(|err| match err {
        poly_session::users::AccountError::EmptyUsername => ValidationError::EmptyUsername,
        poly_session::users::AccountError::UsernameTooLong => ValidationError::UsernameTooLong,
        poly_session::users::AccountError::ReservedUsername => ValidationError::ReservedUsername,
        _ => ValidationError::InvalidUsernameChars,
    })
}

/// Validate a hostname (RFC 1123 single label, lowercase ASCII).
pub fn validate_hostname(name: &str) -> Result<(), ValidationError> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 63 {
        return Err(ValidationError::InvalidHostname);
    }
    if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
        return Err(ValidationError::InvalidHostname);
    }
    if !bytes.iter().all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        return Err(ValidationError::InvalidHostname);
    }
    Ok(())
}

/// Desktop environment choices offered in step 4.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DesktopChoice {
    /// Poly's own native desktop (Alpine Shell look). Default.
    Poly,
    /// GNOME (minimal session package set).
    Gnome,
    /// KDE Plasma (minimal session package set).
    Plasma,
}

impl DesktopChoice {
    /// All desktops offered in step 4, with Poly first as default.
    pub const ALL: [DesktopChoice; 3] = [DesktopChoice::Poly, DesktopChoice::Gnome, DesktopChoice::Plasma];

    /// Canonical session ID matching `/etc/poly/session.conf` and `poly-session`.
    pub const fn session_id(self) -> &'static str {
        match self {
            DesktopChoice::Poly => "poly",
            DesktopChoice::Gnome => "gnome",
            DesktopChoice::Plasma => "plasma",
        }
    }

    /// Display name shown in the installer UI.
    pub const fn display_name(self) -> &'static str {
        match self {
            DesktopChoice::Poly => "Poly Desktop",
            DesktopChoice::Gnome => "GNOME",
            DesktopChoice::Plasma => "KDE Plasma",
        }
    }

    /// Short description shown below the desktop name.
    pub const fn description(self) -> &'static str {
        match self {
            DesktopChoice::Poly => "Fast, native Poly desktop (default, included offline).",
            DesktopChoice::Gnome => "Minimal GNOME Wayland session (side-by-side).",
            DesktopChoice::Plasma => "Minimal KDE Plasma Wayland session (side-by-side).",
        }
    }

    /// Estimated extra download size (MiB) on top of the base image.
    pub const fn extra_download_mib(self) -> u32 {
        match self {
            DesktopChoice::Poly => 0,
            DesktopChoice::Gnome => 550,
            DesktopChoice::Plasma => 950,
        }
    }

    /// Estimated extra installed disk footprint (MiB).
    pub const fn extra_installed_mib(self) -> u32 {
        match self {
            DesktopChoice::Poly => 0,
            DesktopChoice::Gnome => 2300,
            DesktopChoice::Plasma => 3200,
        }
    }

    /// Whether this desktop installs offline from the standard install medium.
    pub const fn offline_available(self) -> bool {
        matches!(self, DesktopChoice::Poly)
    }

    /// Pinned Debian package set installed for this desktop (sourced from `poly-session::catalog`).
    pub fn package_set(self) -> Vec<&'static str> {
        poly_session::catalog::find_definition(self.session_id())
            .map(|d| d.packages.iter().map(|p| p.name).collect())
            .unwrap_or_default()
    }

    /// Build the shared `poly-session` install plan for this desktop (supports offline media cache).
    pub fn package_plan(
        self,
        offline_cache: &[&str],
    ) -> Result<poly_session::catalog::PackagePlan, poly_session::catalog::CatalogError> {
        let state = if self == DesktopChoice::Poly {
            poly_session::catalog::DesktopState::BuiltIn
        } else {
            poly_session::catalog::DesktopState::NotInstalled
        };
        poly_session::catalog::plan_install_with_media(self.session_id(), state, offline_cache)
    }
}

/// Default web browser choices offered in step 5.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BrowserChoice {
    /// Chromium (preinstalled default in the base image).
    Chromium,
    /// Firefox ESR (from Debian).
    Firefox,
    /// Google Chrome (downloaded on request from Google's repository).
    Chrome,
}

impl BrowserChoice {
    /// All browsers offered in step 5, with Chromium first as default.
    pub const ALL: [BrowserChoice; 3] = [BrowserChoice::Chromium, BrowserChoice::Firefox, BrowserChoice::Chrome];

    /// Short canonical identifier.
    pub const fn id(self) -> &'static str {
        match self {
            BrowserChoice::Chromium => "chromium",
            BrowserChoice::Firefox => "firefox",
            BrowserChoice::Chrome => "chrome",
        }
    }

    /// XDG desktop file ID written to `/etc/xdg/mimeapps.list`.
    pub const fn desktop_entry(self) -> &'static str {
        match self {
            BrowserChoice::Chromium => "chromium.desktop",
            BrowserChoice::Firefox => "firefox-esr.desktop",
            BrowserChoice::Chrome => "google-chrome.desktop",
        }
    }

    /// Display name shown in the installer UI.
    pub const fn display_name(self) -> &'static str {
        match self {
            BrowserChoice::Chromium => "Chromium",
            BrowserChoice::Firefox => "Firefox",
            BrowserChoice::Chrome => "Google Chrome",
        }
    }

    /// Short description shown below the browser name.
    pub const fn description(self) -> &'static str {
        match self {
            BrowserChoice::Chromium => "Preinstalled default, ready offline.",
            BrowserChoice::Firefox => "Firefox ESR from Debian packages (~110 MB download).",
            BrowserChoice::Chrome => "Installed on request from Google (~153 MB download).",
        }
    }

    /// Whether the browser is already present in the base image.
    pub const fn preinstalled(self) -> bool {
        matches!(self, BrowserChoice::Chromium)
    }

    /// Extra download size (MiB).
    pub const fn extra_download_mib(self) -> u32 {
        match self {
            BrowserChoice::Chromium => 0,
            BrowserChoice::Firefox => 110,
            BrowserChoice::Chrome => 153,
        }
    }

    /// Extra installed size (MiB).
    pub const fn extra_installed_mib(self) -> u32 {
        match self {
            BrowserChoice::Chromium => 0,
            BrowserChoice::Firefox => 420,
            BrowserChoice::Chrome => 380,
        }
    }

    /// Package to install if not preinstalled (sourced from `poly-session::catalog`).
    pub fn package_name(self) -> Option<&'static str> {
        poly_session::catalog::find_browser_definition(self.id()).and_then(|b| b.packages.first().map(|p| p.name))
    }

    /// Build the shared `poly-session` install plan for this browser (supports offline media cache).
    pub fn package_plan(
        self,
        offline_cache: &[&str],
    ) -> Result<poly_session::catalog::PackagePlan, poly_session::catalog::CatalogError> {
        let state = if self.preinstalled() {
            poly_session::catalog::BrowserState::Preinstalled
        } else {
            poly_session::catalog::BrowserState::NotInstalled
        };
        poly_session::catalog::plan_browser_install(self.id(), state, offline_cache)
    }
}

/// Validation failure returned by [`InstallerWizard::validate_step`] and [`InstallerWizard::next`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValidationError {
    InvalidLocale,
    InvalidKeyboard,
    InvalidTimezone,
    NoDiskSelected,
    DiskIsInstallMedium,
    DiskTooSmall,
    UnsupportedSectorSize,
    WipeNotConfirmed,
    EmptyUsername,
    UsernameTooLong,
    InvalidUsernameChars,
    ReservedUsername,
    InvalidFullName,
    PasswordTooShort,
    PasswordBlank,
    PasswordContainsNul,
    PasswordMismatch,
    InvalidHostname,
    NoDesktopSelected,
    PrimaryDesktopNotSelected,
    StepNotReachable,
}

impl ValidationError {
    /// Human-readable message suitable for display in the wizard.
    pub const fn message(self) -> &'static str {
        match self {
            ValidationError::InvalidLocale => "Select a supported language and locale.",
            ValidationError::InvalidKeyboard => "Select a supported keyboard layout.",
            ValidationError::InvalidTimezone => "Enter a valid time zone (for example Europe/Zurich or UTC).",
            ValidationError::NoDiskSelected => "Select a target disk to continue.",
            ValidationError::DiskIsInstallMedium => "Cannot install onto the active installation medium.",
            ValidationError::DiskTooSmall => "Target disk must be at least 8 GiB.",
            ValidationError::UnsupportedSectorSize => "Target disk must use 512-byte or 4096-byte sectors.",
            ValidationError::WipeNotConfirmed => "Confirm that all data on the selected disk will be erased.",
            ValidationError::EmptyUsername => "Enter a username.",
            ValidationError::UsernameTooLong => "Username must be 32 characters or fewer.",
            ValidationError::InvalidUsernameChars => {
                "Username must start with a lowercase letter or '_' and use only lowercase letters, digits, '_' or '-'."
            }
            ValidationError::ReservedUsername => "That username is reserved for the system. Choose another name.",
            ValidationError::InvalidFullName => "Full name cannot contain ':' or control characters.",
            ValidationError::PasswordTooShort => "Password must be at least 8 characters long.",
            ValidationError::PasswordBlank => "Password cannot consist only of whitespace.",
            ValidationError::PasswordContainsNul => "Password cannot contain NUL characters.",
            ValidationError::PasswordMismatch => "Passwords do not match.",
            ValidationError::InvalidHostname => {
                "Hostname must be 1-63 lowercase letters, digits, or hyphens, starting and ending with a letter or digit."
            }
            ValidationError::NoDesktopSelected => "Select at least one desktop environment.",
            ValidationError::PrimaryDesktopNotSelected => "The default desktop must be among the selected desktops.",
            ValidationError::StepNotReachable => "Complete the earlier steps first.",
        }
    }
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

/// Complete validated summary of the five user choices shown on step 6 (Finish).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallSummary {
    pub locale: LocaleOption,
    pub timezone: String,
    pub keyboard: KeyboardOption,
    pub disk: BlockDeviceInfo,
    pub disk_preview: DiskPlanPreview,
    pub username: String,
    pub full_name: String,
    pub hostname: String,
    pub linux_home: String,
    pub windows_profile: String,
    pub macos_home: String,
    pub primary_desktop: DesktopChoice,
    pub desktops: Vec<DesktopChoice>,
    pub browser: BrowserChoice,
    pub extra_download_mib: u32,
    pub total_installed_mib: u32,
    pub first_boot_autologin: bool,
}

/// Stateful controller for Poly's 6-step OS installer wizard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallerWizard {
    pub step: InstallerStep,
    max_reached: InstallerStep,
    // Step 1: Language & keyboard
    pub locale: String,
    pub timezone: String,
    pub keyboard: String,
    pub keyboard_test_text: String,
    // Step 2: Disk
    pub devices: Vec<BlockDeviceInfo>,
    pub selected_disk: Option<usize>,
    pub wipe_confirmed: bool,
    // Step 3: User & password
    pub user: UserAccountInput,
    // Step 4: Desktop
    pub selected_desktops: Vec<DesktopChoice>,
    pub primary_desktop: DesktopChoice,
    // Step 5: Default browser
    pub browser: BrowserChoice,
    // Step 6: Finish
    pub first_boot_autologin: bool,
}

impl Default for InstallerWizard {
    fn default() -> Self {
        let default_locale = &LOCALES[0];
        InstallerWizard {
            step: InstallerStep::LanguageKeyboard,
            max_reached: InstallerStep::LanguageKeyboard,
            locale: String::from(default_locale.code),
            timezone: String::from(default_locale.default_timezone),
            keyboard: String::from(default_locale.default_keyboard),
            keyboard_test_text: String::new(),
            devices: Vec::new(),
            selected_disk: None,
            wipe_confirmed: false,
            user: UserAccountInput::default(),
            selected_desktops: vec![DesktopChoice::Poly],
            primary_desktop: DesktopChoice::Poly,
            browser: BrowserChoice::Chromium,
            first_boot_autologin: true,
        }
    }
}

impl InstallerWizard {
    /// Create a wizard populated with discovered block devices.
    ///
    /// Automatically pre-selects the largest eligible non-medium disk (with
    /// `wipe_confirmed = false`, so the user must still explicitly confirm).
    pub fn with_devices(devices: Vec<BlockDeviceInfo>) -> Self {
        let mut wizard = Self::default();
        wizard.set_devices(devices);
        wizard
    }

    /// Replace the enumerated block device list and pick a sensible default target.
    pub fn set_devices(&mut self, devices: Vec<BlockDeviceInfo>) {
        self.selected_disk =
            devices.iter().enumerate().filter(|(_, d)| d.eligible()).max_by_key(|(_, d)| d.size_bytes).map(|(i, _)| i);
        self.devices = devices;
        self.wipe_confirmed = false;
    }

    /// Set the locale and apply its default timezone and keyboard layout.
    pub fn set_locale(&mut self, code: &str) -> Result<(), ValidationError> {
        let opt = find_locale(code).ok_or(ValidationError::InvalidLocale)?;
        self.locale = String::from(opt.code);
        self.timezone = String::from(opt.default_timezone);
        self.keyboard = String::from(opt.default_keyboard);
        Ok(())
    }

    /// Set the keyboard layout by Poly name or XKB layout name.
    pub fn set_keyboard(&mut self, name: &str) -> Result<(), ValidationError> {
        let opt = find_keyboard(name).ok_or(ValidationError::InvalidKeyboard)?;
        self.keyboard = String::from(opt.poly_name);
        Ok(())
    }

    /// Set the timezone explicitly (overriding the locale default).
    pub fn set_timezone(&mut self, tz: &str) -> Result<(), ValidationError> {
        if !is_valid_timezone(tz) {
            return Err(ValidationError::InvalidTimezone);
        }
        self.timezone = String::from(tz);
        Ok(())
    }

    /// Select a target disk by index (resets wipe confirmation when changing disk).
    pub fn select_disk(&mut self, index: usize) -> Result<(), ValidationError> {
        let dev = self.devices.get(index).ok_or(ValidationError::NoDiskSelected)?;
        if dev.is_install_medium {
            return Err(ValidationError::DiskIsInstallMedium);
        }
        if !matches!(dev.sector_size, 512 | 4096) {
            return Err(ValidationError::UnsupportedSectorSize);
        }
        if dev.size_bytes < MIN_DISK_BYTES {
            return Err(ValidationError::DiskTooSmall);
        }
        if self.selected_disk != Some(index) {
            self.selected_disk = Some(index);
            self.wipe_confirmed = false;
        }
        Ok(())
    }

    /// Currently selected block device, if any.
    pub fn current_disk(&self) -> Option<&BlockDeviceInfo> {
        self.selected_disk.and_then(|idx| self.devices.get(idx))
    }

    /// Toggle whether a desktop is installed side-by-side.
    ///
    /// Keeps at least one desktop selected and keeps `primary_desktop` valid.
    pub fn toggle_desktop(&mut self, choice: DesktopChoice) {
        if let Some(pos) = self.selected_desktops.iter().position(|&d| d == choice) {
            if self.selected_desktops.len() > 1 {
                self.selected_desktops.remove(pos);
                if self.primary_desktop == choice {
                    self.primary_desktop = self.selected_desktops[0];
                }
            }
        } else {
            self.selected_desktops.push(choice);
            self.selected_desktops.sort();
        }
    }

    /// Set the primary (default) desktop; automatically adds it to `selected_desktops`.
    pub fn set_primary_desktop(&mut self, choice: DesktopChoice) {
        if !self.selected_desktops.contains(&choice) {
            self.selected_desktops.push(choice);
            self.selected_desktops.sort();
        }
        self.primary_desktop = choice;
    }

    /// Total extra download estimate (MiB) across selected desktops and browser.
    pub fn extra_download_mib(&self) -> u32 {
        let desktops: u32 = self.selected_desktops.iter().map(|d| d.extra_download_mib()).sum();
        desktops + self.browser.extra_download_mib()
    }

    /// Total installed disk footprint estimate (MiB).
    pub fn total_installed_mib(&self) -> u32 {
        let desktops: u32 = self.selected_desktops.iter().map(|d| d.extra_installed_mib()).sum();
        BASE_INSTALLED_MIB + desktops + self.browser.extra_installed_mib()
    }

    /// Validate a single step's inputs.
    pub fn validate_step(&self, step: InstallerStep) -> Result<(), ValidationError> {
        match step {
            InstallerStep::LanguageKeyboard => {
                if find_locale(&self.locale).is_none() {
                    return Err(ValidationError::InvalidLocale);
                }
                if find_keyboard(&self.keyboard).is_none() {
                    return Err(ValidationError::InvalidKeyboard);
                }
                if !is_valid_timezone(&self.timezone) {
                    return Err(ValidationError::InvalidTimezone);
                }
                Ok(())
            }
            InstallerStep::Disk => {
                let dev = self.current_disk().ok_or(ValidationError::NoDiskSelected)?;
                if dev.is_install_medium {
                    return Err(ValidationError::DiskIsInstallMedium);
                }
                if !matches!(dev.sector_size, 512 | 4096) {
                    return Err(ValidationError::UnsupportedSectorSize);
                }
                if dev.size_bytes < MIN_DISK_BYTES {
                    return Err(ValidationError::DiskTooSmall);
                }
                if !self.wipe_confirmed {
                    return Err(ValidationError::WipeNotConfirmed);
                }
                Ok(())
            }
            InstallerStep::UserAccount => {
                validate_username(&self.user.username)?;
                validate_hostname(&self.user.hostname)?;
                if self.user.full_name.chars().any(|c| c == ':' || c.is_control()) {
                    return Err(ValidationError::InvalidFullName);
                }
                if self.user.password.as_bytes().contains(&0) {
                    return Err(ValidationError::PasswordContainsNul);
                }
                if self.user.password.len() < MIN_PASSWORD_LEN {
                    return Err(ValidationError::PasswordTooShort);
                }
                if self.user.password.trim().is_empty() {
                    return Err(ValidationError::PasswordBlank);
                }
                if self.user.password != self.user.password_confirm {
                    return Err(ValidationError::PasswordMismatch);
                }
                Ok(())
            }
            InstallerStep::Desktop => {
                if self.selected_desktops.is_empty() {
                    return Err(ValidationError::NoDesktopSelected);
                }
                if !self.selected_desktops.contains(&self.primary_desktop) {
                    return Err(ValidationError::PrimaryDesktopNotSelected);
                }
                Ok(())
            }
            InstallerStep::Browser => Ok(()),
            InstallerStep::Finish => self.validate_all(),
        }
    }

    /// Validate all five input steps before starting installation.
    pub fn validate_all(&self) -> Result<(), ValidationError> {
        for step in [
            InstallerStep::LanguageKeyboard,
            InstallerStep::Disk,
            InstallerStep::UserAccount,
            InstallerStep::Desktop,
            InstallerStep::Browser,
        ] {
            self.validate_step(step)?;
        }
        Ok(())
    }

    /// Whether the current step passes validation.
    pub fn can_advance(&self) -> bool {
        self.validate_step(self.step).is_ok()
    }

    /// Highest step the user has unlocked so far.
    pub fn max_reached_step(&self) -> InstallerStep {
        self.max_reached
    }

    /// Validate the current step and advance to the next one.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<InstallerStep, ValidationError> {
        self.validate_step(self.step)?;
        if let Some(next) = self.step.next() {
            self.step = next;
            if next > self.max_reached {
                self.max_reached = next;
            }
        }
        Ok(self.step)
    }

    /// Move to the previous step without discarding entered values.
    pub fn back(&mut self) -> InstallerStep {
        if let Some(prev) = self.step.prev() {
            self.step = prev;
        }
        self.step
    }

    /// Jump to an already-reached step (for clickable sidebar navigation).
    pub fn jump_to(&mut self, target: InstallerStep) -> Result<InstallerStep, ValidationError> {
        if target > self.max_reached {
            return Err(ValidationError::StepNotReachable);
        }
        self.step = target;
        Ok(self.step)
    }

    /// Build the validated summary of all five choices for step 6 and execution.
    pub fn build_summary(&self) -> Result<InstallSummary, ValidationError> {
        self.validate_all()?;
        let locale = *find_locale(&self.locale).ok_or(ValidationError::InvalidLocale)?;
        let keyboard = *find_keyboard(&self.keyboard).ok_or(ValidationError::InvalidKeyboard)?;
        let disk = self.current_disk().ok_or(ValidationError::NoDiskSelected)?.clone();
        let disk_preview = disk.partition_preview().ok_or(ValidationError::DiskTooSmall)?;
        let full_name = if self.user.full_name.trim().is_empty() {
            self.user.username.clone()
        } else {
            self.user.full_name.trim().to_string()
        };
        Ok(InstallSummary {
            locale,
            timezone: self.timezone.clone(),
            keyboard,
            disk,
            disk_preview,
            username: self.user.username.clone(),
            full_name,
            hostname: self.user.hostname.clone(),
            linux_home: self.user.linux_home(),
            windows_profile: self.user.windows_profile(),
            macos_home: self.user.macos_home(),
            primary_desktop: self.primary_desktop,
            desktops: self.selected_desktops.clone(),
            browser: self.browser,
            extra_download_mib: self.extra_download_mib(),
            total_installed_mib: self.total_installed_mib(),
            first_boot_autologin: self.first_boot_autologin,
        })
    }
}
