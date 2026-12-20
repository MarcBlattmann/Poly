//! Installed system configuration generator for Phase 12's lean OS installer.
//!
//! Generates the complete configuration file tree written into the newly
//! formatted ext4 root filesystem, including:
//! - `/etc/passwd`, `/etc/shadow` (SHA-512 `$6$`), `/etc/group` (sudo/wheel + hardware groups)
//! - `/etc/hostname`, `/etc/hosts`
//! - `/etc/locale.conf`, `/etc/vconsole.conf`, `/etc/default/keyboard`, `/etc/timezone`
//! - `/etc/fstab` (using PARTUUIDs from the generated GPT)
//! - `/etc/poly/session.conf` & `/var/lib/poly/users/<name>.conf` (exact format of `poly-session`)
//! - `/etc/poly/first-boot.conf` (one-time auto-login into the chosen desktop)
//! - `/etc/poly/homes.conf` (unified `/home/<name>`, `C:\Users\<name>`, `/Users/<name>`, SID)
//! - `/etc/poly/installer-result.json` (cleanly escaped JSON summary)
//! - `/etc/xdg/mimeapps.list` (default browser association)
//! - `/home/<name>/.config/poly/shell.conf` (matching `poly-shell::settings` keys)
//! - `/etc/poly/uefi-entry.json` (UEFI boot entry metadata)

use crate::crypt::{CryptError, sha512_crypt};
use crate::gpt::GptLayout;
use crate::state::{InstallSummary, PRIMARY_GID, PRIMARY_UID};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// Default UEFI bootloader path on the FAT32 EFI System Partition.
pub const UEFI_LOADER_PATH: &str = "\\EFI\\POLY\\BOOTX64.EFI";
/// Default shadow `lastchg` day when no RTC clock is supplied (2024-10-04).
pub const DEFAULT_SHADOW_DAY: u64 = 20_000;

/// One generated file destined for the installed root filesystem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigFile {
    pub path: String,
    pub content: String,
    /// POSIX permission bits (e.g. `0o644`, `0o640`).
    pub mode: u32,
}

/// UEFI boot entry registered on the target firmware / ESP metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UefiBootEntry {
    pub label: String,
    pub loader_path: String,
    pub esp_partuuid: String,
    pub root_partuuid: String,
    pub kernel_cmdline: String,
}

/// Output of [`generate_config`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedConfig {
    pub files: Vec<ConfigFile>,
    pub uefi_entry: UefiBootEntry,
    pub windows_sid: String,
    pub shadow_hash: String,
}

impl GeneratedConfig {
    /// Look up a generated file by absolute target path.
    pub fn file(&self, path: &str) -> Option<&ConfigFile> {
        self.files.iter().find(|f| f.path == path)
    }
}

/// Derive a deterministic Windows domain-local SID for `uid` using `disk_guid`.
pub fn derive_windows_sid(disk_guid_bytes: [u8; 16], uid: u32) -> String {
    let a = u32::from_le_bytes(disk_guid_bytes[0..4].try_into().unwrap());
    let b = u32::from_le_bytes(disk_guid_bytes[4..8].try_into().unwrap());
    let c = u32::from_le_bytes(disk_guid_bytes[8..12].try_into().unwrap());
    format!("S-1-5-21-{a}-{b}-{c}-{uid}")
}

/// Generate the full installed configuration tree from a validated [`InstallSummary`]
/// and planned [`GptLayout`].
pub fn generate_config(
    summary: &InstallSummary,
    gpt: &GptLayout,
    password: &str,
    salt: &str,
    shadow_day: u64,
    crypt_rounds: Option<u32>,
) -> Result<GeneratedConfig, CryptError> {
    let shadow_hash = sha512_crypt(password.as_bytes(), salt, crypt_rounds)?;
    let user = &summary.username;
    let uid = PRIMARY_UID;
    let gid = PRIMARY_GID;
    let windows_sid = derive_windows_sid(gpt.disk_guid.to_bytes_le(), uid);
    let esp_uuid = gpt.esp.unique_guid.to_partuuid();
    let root_uuid = gpt.root.unique_guid.to_partuuid();
    let session_id = summary.primary_desktop.session_id();
    let browser_desktop = summary.browser.desktop_entry();

    let uefi_entry = UefiBootEntry {
        label: String::from("Poly"),
        loader_path: String::from(UEFI_LOADER_PATH),
        esp_partuuid: esp_uuid.clone(),
        root_partuuid: root_uuid.clone(),
        kernel_cmdline: format!("root=PARTUUID={root_uuid} rw quiet"),
    };

    let passwd = format!(
        "root:x:0:0:root:/root:/bin/sh\n\
         nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\n\
         {user}:x:{uid}:{gid}:{gecos}:{home}:/bin/bash\n",
        gecos = summary.full_name,
        home = summary.linux_home,
    );

    let shadow = format!(
        "root:*:{shadow_day}:0:99999:7:::\n\
         nobody:*:{shadow_day}:0:99999:7:::\n\
         {user}:{shadow_hash}:{shadow_day}:0:99999:7:::\n",
    );

    let group = format!(
        "root:x:0:\n\
         adm:x:4:{user}\n\
         wheel:x:10:{user}\n\
         sudo:x:27:{user}\n\
         audio:x:29:{user}\n\
         video:x:44:{user}\n\
         plugdev:x:46:{user}\n\
         input:x:104:{user}\n\
         render:x:105:{user}\n\
         netdev:x:110:{user}\n\
         {user}:x:{gid}:\n",
    );

    let hostname = format!("{}\n", summary.hostname);
    let hosts = format!(
        "127.0.0.1\tlocalhost\n\
         127.0.1.1\t{}\n\
         ::1\tlocalhost ip6-localhost ip6-loopback\n",
        summary.hostname
    );

    let locale_conf = format!("LANG={code}\nLC_ALL={code}\n", code = summary.locale.code);
    let vconsole_conf = format!("KEYMAP={}\n", summary.keyboard.vconsole_keymap);
    let default_keyboard = format!(
        "XKBMODEL=\"pc105\"\n\
         XKBLAYOUT=\"{}\"\n\
         XKBVARIANT=\"{}\"\n\
         XKBOPTIONS=\"\"\n",
        summary.keyboard.xkb_layout, summary.keyboard.xkb_variant
    );
    let timezone = format!("{}\n", summary.timezone);

    let fstab = format!(
        "# Generated by Poly OS Installer\n\
         PARTUUID={root_uuid}\t/\text4\terrors=remount-ro\t0\t1\n\
         PARTUUID={esp_uuid}\t/boot/efi\tvfat\tumask=0077\t0\t2\n\
         tmpfs\t/tmp\ttmpfs\tdefaults,nosuid,nodev\t0\t0\n",
    );

    // Format matches crates/poly-session/src/config.rs verbatim.
    let session_conf = format!(
        "# Poly system default desktop session\n\
         default-session={session_id}\n",
    );
    let user_session_conf = format!(
        "# Poly user session preferences\n\
         last-session={session_id}\n",
    );
    let user_session_path = format!("/var/lib/poly/users/{user}.conf");

    let first_boot_conf = format!(
        "# One-time first-boot auto-login written by Poly OS Installer\n\
         auto-login={}\n\
         user={user}\n\
         session={session_id}\n\
         consumed=false\n",
        if summary.first_boot_autologin { "true" } else { "false" }
    );

    let homes_conf = format!(
        "# Unified cross-personality home directory mapping\n\
         username={user}\n\
         uid={uid}\n\
         gid={gid}\n\
         linux-home={}\n\
         windows-profile={}\n\
         windows-sid={windows_sid}\n\
         macos-home={}\n",
        summary.linux_home, summary.windows_profile, summary.macos_home
    );

    let mimeapps = format!(
        "[Default Applications]\n\
         x-scheme-handler/http={browser_desktop}\n\
         x-scheme-handler/https={browser_desktop}\n\
         text/html={browser_desktop}\n\
         application/xhtml+xml={browser_desktop}\n",
    );

    // Matches poly-shell::settings keys.
    let shell_conf = format!(
        "# Generated by Poly OS Installer\n\
         keyboard={}\n\
         time_zone={}\n",
        summary.keyboard.poly_name, summary.timezone
    );
    let shell_conf_path = format!("{}/.config/poly/shell.conf", summary.linux_home);

    let installer_result_json = format_installer_result_json(summary, gpt, &windows_sid, &uefi_entry);
    let uefi_entry_json = format_uefi_entry_json(&uefi_entry);

    let files = vec![
        file("/etc/passwd", passwd, 0o644),
        file("/etc/shadow", shadow, 0o640),
        file("/etc/group", group, 0o644),
        file("/etc/hostname", hostname, 0o644),
        file("/etc/hosts", hosts, 0o644),
        file("/etc/locale.conf", locale_conf, 0o644),
        file("/etc/vconsole.conf", vconsole_conf, 0o644),
        file("/etc/default/keyboard", default_keyboard, 0o644),
        file("/etc/timezone", timezone, 0o644),
        file("/etc/fstab", fstab, 0o644),
        file("/etc/poly/session.conf", session_conf, 0o644),
        file(&user_session_path, user_session_conf, 0o644),
        file("/etc/poly/first-boot.conf", first_boot_conf, 0o644),
        file("/etc/poly/homes.conf", homes_conf, 0o644),
        file("/etc/poly/installer-result.json", installer_result_json, 0o644),
        file("/etc/poly/uefi-entry.json", uefi_entry_json, 0o644),
        file("/etc/xdg/mimeapps.list", mimeapps, 0o644),
        file(&shell_conf_path, shell_conf, 0o644),
    ];

    Ok(GeneratedConfig { files, uefi_entry, windows_sid, shadow_hash })
}

fn file(path: &str, content: String, mode: u32) -> ConfigFile {
    ConfigFile { path: path.to_string(), content, mode }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn format_installer_result_json(
    summary: &InstallSummary,
    gpt: &GptLayout,
    windows_sid: &str,
    uefi: &UefiBootEntry,
) -> String {
    let desktops_json: Vec<String> = summary.desktops.iter().map(|d| format!("\"{}\"", d.session_id())).collect();
    format!(
        "{{\n\
         \x20 \"schema\": 1,\n\
         \x20 \"locale\": \"{}\",\n\
         \x20 \"timezone\": \"{}\",\n\
         \x20 \"keyboard\": \"{}\",\n\
         \x20 \"xkb_layout\": \"{}\",\n\
         \x20 \"xkb_variant\": \"{}\",\n\
         \x20 \"vconsole_keymap\": \"{}\",\n\
         \x20 \"hostname\": \"{}\",\n\
         \x20 \"user\": {{\n\
         \x20   \"username\": \"{}\",\n\
         \x20   \"full_name\": \"{}\",\n\
         \x20   \"uid\": {PRIMARY_UID},\n\
         \x20   \"gid\": {PRIMARY_GID},\n\
         \x20   \"linux_home\": \"{}\",\n\
         \x20   \"windows_profile\": \"{}\",\n\
         \x20   \"windows_sid\": \"{}\",\n\
         \x20   \"macos_home\": \"{}\"\n\
         \x20 }},\n\
         \x20 \"disk\": {{\n\
         \x20   \"path\": \"{}\",\n\
         \x20   \"size_bytes\": {},\n\
         \x20   \"sector_size\": {},\n\
         \x20   \"disk_guid\": \"{}\",\n\
         \x20   \"esp_partuuid\": \"{}\",\n\
         \x20   \"root_partuuid\": \"{}\",\n\
         \x20   \"esp_first_lba\": {},\n\
         \x20   \"esp_last_lba\": {},\n\
         \x20   \"root_first_lba\": {},\n\
         \x20   \"root_last_lba\": {}\n\
         \x20 }},\n\
         \x20 \"primary_desktop\": \"{}\",\n\
         \x20 \"desktops\": [{}],\n\
         \x20 \"default_browser\": \"{}\",\n\
         \x20 \"default_browser_desktop\": \"{}\",\n\
         \x20 \"first_boot_autologin\": {},\n\
         \x20 \"uefi_loader\": \"{}\"\n\
         }}\n",
        json_escape(summary.locale.code),
        json_escape(&summary.timezone),
        json_escape(summary.keyboard.poly_name),
        json_escape(summary.keyboard.xkb_layout),
        json_escape(summary.keyboard.xkb_variant),
        json_escape(summary.keyboard.vconsole_keymap),
        json_escape(&summary.hostname),
        json_escape(&summary.username),
        json_escape(&summary.full_name),
        json_escape(&summary.linux_home),
        json_escape(&summary.windows_profile),
        json_escape(windows_sid),
        json_escape(&summary.macos_home),
        json_escape(&summary.disk.path),
        summary.disk.size_bytes,
        gpt.sector_size,
        gpt.disk_guid,
        uefi.esp_partuuid,
        uefi.root_partuuid,
        gpt.esp.first_lba,
        gpt.esp.last_lba,
        gpt.root.first_lba,
        gpt.root.last_lba,
        summary.primary_desktop.session_id(),
        desktops_json.join(", "),
        summary.browser.id(),
        summary.browser.desktop_entry(),
        if summary.first_boot_autologin { "true" } else { "false" },
        json_escape(&uefi.loader_path),
    )
}

fn format_uefi_entry_json(uefi: &UefiBootEntry) -> String {
    format!(
        "{{\n\
         \x20 \"label\": \"{}\",\n\
         \x20 \"loader_path\": \"{}\",\n\
         \x20 \"esp_partuuid\": \"{}\",\n\
         \x20 \"root_partuuid\": \"{}\",\n\
         \x20 \"kernel_cmdline\": \"{}\"\n\
         }}\n",
        json_escape(&uefi.label),
        json_escape(&uefi.loader_path),
        json_escape(&uefi.esp_partuuid),
        json_escape(&uefi.root_partuuid),
        json_escape(&uefi.kernel_cmdline),
    )
}
