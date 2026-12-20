//! Comprehensive unit & end-to-end host tests for `poly-installer`.

use crate::gpt::DiskStorage;
use crate::*;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

fn sample_devices() -> Vec<BlockDeviceInfo> {
    vec![
        BlockDeviceInfo {
            path: String::from("/dev/sda"),
            model: String::from("Poly Live USB"),
            size_bytes: 16 * 1024 * 1024 * 1024,
            sector_size: 512,
            removable: true,
            is_install_medium: true,
        },
        BlockDeviceInfo {
            path: String::from("/dev/vdb"),
            model: String::from("Tiny Disk"),
            size_bytes: 4 * 1024 * 1024 * 1024,
            sector_size: 512,
            removable: false,
            is_install_medium: false,
        },
        BlockDeviceInfo {
            path: String::from("/dev/nvme0n1"),
            model: String::from("Poly NVMe SSD"),
            size_bytes: 64 * 1024 * 1024 * 1024,
            sector_size: 512,
            removable: false,
            is_install_medium: false,
        },
    ]
}

fn completed_wizard() -> InstallerWizard {
    let mut w = InstallerWizard::with_devices(sample_devices());
    w.set_locale("de_CH.UTF-8").unwrap();
    w.keyboard_test_text = String::from("qwertz äöü");
    assert_eq!(w.next(), Ok(InstallerStep::Disk));

    assert_eq!(w.selected_disk, Some(2));
    w.wipe_confirmed = true;
    assert_eq!(w.next(), Ok(InstallerStep::UserAccount));

    w.user.username = String::from("marc");
    w.user.full_name = String::from("Marc Blattmann");
    w.user.password = String::from("CorrectHorse9!");
    w.user.password_confirm = String::from("CorrectHorse9!");
    w.user.hostname = String::from("poly-laptop");
    assert_eq!(w.next(), Ok(InstallerStep::Desktop));

    w.toggle_desktop(DesktopChoice::Plasma);
    assert_eq!(w.next(), Ok(InstallerStep::Browser));

    w.browser = BrowserChoice::Firefox;
    assert_eq!(w.next(), Ok(InstallerStep::Finish));
    w
}

#[test]
fn wizard_has_exactly_six_lean_steps_in_order() {
    assert_eq!(InstallerStep::ALL.len(), 6);
    let titles: Vec<&str> = InstallerStep::ALL.iter().map(|s| s.title()).collect();
    assert_eq!(titles, vec!["Language & keyboard", "Disk", "User & password", "Desktop", "Default browser", "Finish",]);
    assert_eq!(InstallerStep::LanguageKeyboard.prev(), None);
    assert_eq!(InstallerStep::Finish.next(), None);
    for (idx, step) in InstallerStep::ALL.iter().enumerate() {
        assert_eq!(step.index(), idx);
        assert_eq!(step.number(), idx + 1);
    }
}

#[test]
fn step1_locale_sets_defaults_and_rejects_invalid() {
    let mut w = InstallerWizard::default();
    assert_eq!(w.locale, "en_US.UTF-8");
    assert_eq!(w.keyboard, "us");
    assert_eq!(w.timezone, "America/New_York");

    w.set_locale("de_CH.UTF-8").unwrap();
    assert_eq!(w.timezone, "Europe/Zurich");
    assert_eq!(w.keyboard, "de-ch");

    // Explicit overrides stay valid.
    w.set_keyboard("ch").unwrap();
    assert_eq!(w.keyboard, "de-ch");
    w.set_timezone("UTC").unwrap();
    assert_eq!(w.timezone, "UTC");

    assert_eq!(w.set_locale("xx_YY.UTF-8"), Err(ValidationError::InvalidLocale));
    assert_eq!(w.set_keyboard("dvorak-mars"), Err(ValidationError::InvalidKeyboard));
    assert_eq!(w.set_timezone("BadZone"), Err(ValidationError::InvalidTimezone));
    assert_eq!(w.set_timezone(""), Err(ValidationError::InvalidTimezone));
}

#[test]
fn step2_disk_filters_medium_and_small_disks_and_requires_confirmation() {
    let mut w = InstallerWizard::with_devices(sample_devices());
    assert_eq!(w.selected_disk, Some(2));
    assert_eq!(w.select_disk(0), Err(ValidationError::DiskIsInstallMedium));
    assert_eq!(w.select_disk(1), Err(ValidationError::DiskTooSmall));
    assert_eq!(w.select_disk(99), Err(ValidationError::NoDiskSelected));

    assert_eq!(w.validate_step(InstallerStep::Disk), Err(ValidationError::WipeNotConfirmed));
    w.wipe_confirmed = true;
    assert_eq!(w.validate_step(InstallerStep::Disk), Ok(()));

    // Switching to another valid disk clears wipe_confirmed.
    w.devices.push(BlockDeviceInfo {
        path: String::from("/dev/vdc"),
        model: String::from("Second SSD"),
        size_bytes: 32 * 1024 * 1024 * 1024,
        sector_size: 4096,
        removable: false,
        is_install_medium: false,
    });
    w.select_disk(3).unwrap();
    assert!(!w.wipe_confirmed);
    assert_eq!(w.validate_step(InstallerStep::Disk), Err(ValidationError::WipeNotConfirmed));
    assert!(w.current_disk().unwrap().partition_preview().is_some());
}

#[test]
fn step3_user_and_password_validation_edge_cases() {
    let mut w = InstallerWizard::with_devices(sample_devices());
    w.wipe_confirmed = true;
    w.next().unwrap(); // Disk
    w.next().unwrap(); // UserAccount

    assert_eq!(w.validate_step(InstallerStep::UserAccount), Err(ValidationError::EmptyUsername));

    w.user.username = String::from("root");
    assert_eq!(w.validate_step(InstallerStep::UserAccount), Err(ValidationError::ReservedUsername));

    w.user.username = String::from("sudo");
    assert_eq!(w.validate_step(InstallerStep::UserAccount), Err(ValidationError::ReservedUsername));

    w.user.username = String::from("Alice");
    assert_eq!(w.validate_step(InstallerStep::UserAccount), Err(ValidationError::InvalidUsernameChars));

    w.user.username = String::from("1alice");
    assert_eq!(w.validate_step(InstallerStep::UserAccount), Err(ValidationError::InvalidUsernameChars));

    w.user.username = "a".repeat(33);
    assert_eq!(w.validate_step(InstallerStep::UserAccount), Err(ValidationError::UsernameTooLong));

    w.user.username = String::from("alice_01");
    w.user.hostname = String::from("-bad");
    assert_eq!(w.validate_step(InstallerStep::UserAccount), Err(ValidationError::InvalidHostname));

    w.user.hostname = String::from("poly-box");
    w.user.full_name = String::from("Alice:Smith");
    assert_eq!(w.validate_step(InstallerStep::UserAccount), Err(ValidationError::InvalidFullName));

    w.user.full_name = String::from("Alice Smith");
    w.user.password = String::from("short");
    w.user.password_confirm = String::from("short");
    assert_eq!(w.validate_step(InstallerStep::UserAccount), Err(ValidationError::PasswordTooShort));
    assert_eq!(w.user.password_strength(), PasswordStrength::TooShort);

    w.user.password = String::from("        ");
    w.user.password_confirm = String::from("        ");
    assert_eq!(w.validate_step(InstallerStep::UserAccount), Err(ValidationError::PasswordBlank));

    w.user.password = String::from("ValidPass1!");
    w.user.password_confirm = String::from("Different1!");
    assert_eq!(w.validate_step(InstallerStep::UserAccount), Err(ValidationError::PasswordMismatch));

    w.user.password_confirm = String::from("ValidPass1!");
    assert_eq!(w.validate_step(InstallerStep::UserAccount), Ok(()));
    assert_eq!(w.user.linux_home(), "/home/alice_01");
    assert_eq!(w.user.windows_profile(), "C:\\Users\\alice_01");
    assert_eq!(w.user.macos_home(), "/Users/alice_01");
}

#[test]
fn step4_and_step5_defaults_multiselect_and_navigation() {
    let mut w = completed_wizard();
    assert_eq!(w.primary_desktop, DesktopChoice::Poly);
    assert_eq!(w.selected_desktops, vec![DesktopChoice::Poly, DesktopChoice::Plasma]);
    assert_eq!(w.browser, BrowserChoice::Firefox);

    // Toggling off primary selects the remaining desktop as primary.
    w.toggle_desktop(DesktopChoice::Poly);
    assert_eq!(w.selected_desktops, vec![DesktopChoice::Plasma]);
    assert_eq!(w.primary_desktop, DesktopChoice::Plasma);

    // Cannot deselect the very last desktop.
    w.toggle_desktop(DesktopChoice::Plasma);
    assert_eq!(w.selected_desktops, vec![DesktopChoice::Plasma]);

    // Setting primary automatically selects it.
    w.set_primary_desktop(DesktopChoice::Gnome);
    assert_eq!(w.primary_desktop, DesktopChoice::Gnome);
    assert_eq!(w.selected_desktops, vec![DesktopChoice::Gnome, DesktopChoice::Plasma]);

    // Jump backwards and preserve inputs.
    assert_eq!(w.jump_to(InstallerStep::Disk), Ok(InstallerStep::Disk));
    assert_eq!(w.back(), InstallerStep::LanguageKeyboard);
    assert_eq!(w.keyboard_test_text, "qwertz äöü");
    assert_eq!(w.jump_to(InstallerStep::Finish), Ok(InstallerStep::Finish));

    // Fresh wizard cannot jump straight to Finish.
    let mut fresh = InstallerWizard::default();
    assert_eq!(fresh.jump_to(InstallerStep::Finish), Err(ValidationError::StepNotReachable));
    assert_eq!(fresh.primary_desktop, DesktopChoice::Poly);
    assert_eq!(fresh.browser, BrowserChoice::Chromium);
}

#[test]
fn crc32_ieee_and_guid_round_trip() {
    assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
    assert_eq!(crc32_ieee(b""), 0x0000_0000);

    assert_eq!(ESP_TYPE_GUID.to_guid_string(), "C12A7328-F81F-11D2-BA4B-00A0C93EC93B");
    assert_eq!(LINUX_ROOT_TYPE_GUID.to_guid_string(), "0FC63DAF-8483-4772-8E79-3D69D8477DE4");
    assert_eq!(Guid::parse("c12a7328-f81f-11d2-ba4b-00a0c93ec93b").unwrap(), ESP_TYPE_GUID);
    assert_eq!(Guid::parse("not-a-guid"), Err(GptError::InvalidGuid));
}

#[test]
fn gpt_round_trip_512_and_4096_and_corruption_detection() {
    for sector_size in [512u32, 4096u32] {
        let size = 16 * 1024 * 1024 * 1024u64;
        let disk_guid = Guid::deterministic(b"test-disk", 1);
        let esp_guid = Guid::deterministic(b"test-disk", 2);
        let root_guid = Guid::deterministic(b"test-disk", 3);

        let layout = GptLayout::plan_poly(size, sector_size, disk_guid, esp_guid, root_guid).unwrap();
        let mut disk = MemoryDisk::new(size);
        layout.write_to(&mut disk).unwrap();
        assert!(disk.allocated_pages() < 32, "sparse disk should use tiny memory");

        let parsed = validate_gpt(&disk, size, sector_size).unwrap();
        assert_eq!(parsed.disk_guid, disk_guid);
        assert_eq!(parsed.sector_size, sector_size);
        assert_eq!(parsed.partitions.len(), 2);

        let esp = &parsed.partitions[0];
        assert_eq!(esp.type_guid, ESP_TYPE_GUID);
        assert_eq!(esp.unique_guid, esp_guid);
        assert_eq!(esp.name, "EFI System");
        assert_eq!((esp.last_lba - esp.first_lba + 1) * sector_size as u64, ESP_SIZE_BYTES);
        assert_eq!((esp.first_lba * sector_size as u64) % ALIGN_BYTES, 0);

        let root = &parsed.partitions[1];
        assert_eq!(root.type_guid, LINUX_ROOT_TYPE_GUID);
        assert_eq!(root.unique_guid, root_guid);
        assert_eq!(root.name, "Poly Root");
        assert_eq!((root.first_lba * sector_size as u64) % ALIGN_BYTES, 0);
        assert!(root.first_lba > esp.last_lba);

        // Tamper with primary header -> CRC mismatch.
        let mut bad_hdr = disk.clone();
        bad_hdr.write_at(sector_size as u64 + 60, &[0xFF]).unwrap();
        assert_eq!(validate_gpt(&bad_hdr, size, sector_size), Err(GptError::PrimaryHeaderCrcMismatch));

        // Tamper with backup header -> CRC mismatch.
        let mut bad_bak = disk.clone();
        bad_bak.write_at((layout.backup_header_lba * sector_size as u64) + 60, &[0xFF]).unwrap();
        assert_eq!(validate_gpt(&bad_bak, size, sector_size), Err(GptError::BackupHeaderCrcMismatch));

        // Tamper with MBR signature.
        let mut bad_mbr = disk.clone();
        bad_mbr.write_at(510, &[0x00, 0x00]).unwrap();
        assert_eq!(validate_gpt(&bad_mbr, size, sector_size), Err(GptError::InvalidMbrSignature));

        // Tamper with backup entries array.
        let mut bad_entries = disk;
        bad_entries.write_at(layout.backup_entries_lba * sector_size as u64 + 100, &[0xAA]).unwrap();
        assert_eq!(validate_gpt(&bad_entries, size, sector_size), Err(GptError::BackupEntriesCrcMismatch));
    }
}

#[test]
fn sha512_crypt_matches_drepper_reference_vectors() {
    // Official reference vectors from Ulrich Drepper's SHA-crypt specification.
    let v1 = sha512_crypt(b"Hello world!", "saltstring", None).unwrap();
    assert_eq!(
        v1,
        "$6$saltstring$svn8UoSVapNtMuq1ukKS4tPQd8iKwSMHWjl/O817G3uBnIFNjnQJuesI68u4OTLiBFdcbYEdFCoEOfaS35inz1"
    );
    assert!(verify_sha512_crypt(b"Hello world!", &v1));
    assert!(!verify_sha512_crypt(b"wrong", &v1));

    let v2 = sha512_crypt(b"Hello world!", "saltstringsaltstring", Some(10_000)).unwrap();
    assert_eq!(
        v2,
        "$6$rounds=10000$saltstringsaltst$OW1/O6BYHV6BcXZu8QVeXbDWra3Oeqh0sbHbbMCVNSnCM/UrjmM0Dp8vOuZeHBy/YTBmSK6H9qs/y3RnOaw5v."
    );
    assert!(verify_sha512_crypt(b"Hello world!", &v2));

    let v3 = sha512_crypt(b"", "salt", Some(1000)).unwrap();
    assert!(v3.starts_with("$6$rounds=1000$salt$"));
    assert!(verify_sha512_crypt(b"", &v3));

    assert_eq!(sha512_crypt(b"pw", "", None), Err(CryptError::EmptySalt));
    assert_eq!(sha512_crypt(b"pw", "bad$salt", None), Err(CryptError::InvalidSaltChar));
    assert_eq!(sha512_crypt(b"a\0b", "salt", None), Err(CryptError::PasswordContainsNul));
}

#[test]
fn end_to_end_mock_install_verifies_gpt_accounts_desktops_browser_and_uefi() {
    let wizard = completed_wizard();
    let plan = InstallPlan::from_wizard(&wizard, "PolyTestSalt1234", b"poly-e2e-seed", 20_400, Some(1000)).unwrap();

    let mut backend = MemoryBackend::new(wizard.current_disk().unwrap().size_bytes);
    let mut seen_phases = Vec::new();
    let report = InstallRunner::execute(&plan, &mut backend, |entry| {
        if seen_phases.last() != Some(&entry.phase) {
            seen_phases.push(entry.phase);
        }
    })
    .unwrap();

    // All 6 execution phases ran in order.
    assert_eq!(
        seen_phases,
        vec![
            InstallPhase::PartitionGpt,
            InstallPhase::FormatFilesystems,
            InstallPhase::InstallBaseAndDesktop,
            InstallPhase::WriteSystemConfig,
            InstallPhase::RegisterUefiBoot,
            InstallPhase::Complete,
        ]
    );
    assert!(report.reboot_ready);
    assert!(report.first_boot_autologin);
    assert!(backend.synced);
    assert!(backend.base_os_installed);

    // Re-validate GPT directly on the backend's disk bytes.
    let rechecked = validate_gpt(&backend.disk, wizard.current_disk().unwrap().size_bytes, 512).unwrap();
    assert_eq!(rechecked, report.verified_gpt);
    assert_eq!(rechecked.partitions.len(), 2);

    // Both FAT32 ESP and ext4 root were formatted with matching LBA spans.
    assert_eq!(backend.formats.len(), 2);
    assert_eq!(backend.formats[0].kind, "fat32");
    assert_eq!(backend.formats[0].label, "POLY_EFI");
    assert_eq!(backend.formats[1].kind, "ext4");
    assert_eq!(backend.formats[1].label, "POLY_ROOT");

    // Multi-desktop & browser installation calls match choices.
    assert_eq!(report.installed_desktops, vec![DesktopChoice::Poly, DesktopChoice::Plasma]);
    assert_eq!(backend.installed_desktops.len(), 2);
    assert!(backend.installed_desktops[0].1.is_empty());
    assert!(backend.installed_desktops[1].1.contains(&String::from("kwin-wayland")));
    assert_eq!(backend.installed_browser, Some((BrowserChoice::Firefox, Some(String::from("firefox-esr")))));

    // /etc/passwd, /etc/shadow, /etc/group, and permissions.
    let passwd = backend.read_text("/etc/passwd").unwrap();
    assert!(passwd.contains("marc:x:1000:1000:Marc Blattmann:/home/marc:/bin/bash"));

    let shadow_file = backend.files.get("/etc/shadow").unwrap();
    assert_eq!(shadow_file.mode, 0o640);
    let shadow = core::str::from_utf8(&shadow_file.content).unwrap();
    let marc_line = shadow.lines().find(|l| l.starts_with("marc:")).unwrap();
    let marc_hash = marc_line.split(':').nth(1).unwrap();
    assert!(verify_sha512_crypt(b"CorrectHorse9!", marc_hash));

    let group = backend.read_text("/etc/group").unwrap();
    assert!(group.contains("sudo:x:27:marc"));
    assert!(group.contains("wheel:x:10:marc"));

    // Locale, keyboard, timezone, hostname, fstab.
    assert_eq!(backend.read_text("/etc/hostname").unwrap(), "poly-laptop\n");
    assert_eq!(backend.read_text("/etc/locale.conf").unwrap(), "LANG=de_CH.UTF-8\nLC_ALL=de_CH.UTF-8\n");
    assert_eq!(backend.read_text("/etc/vconsole.conf").unwrap(), "KEYMAP=sg\n");
    assert!(backend.read_text("/etc/default/keyboard").unwrap().contains("XKBLAYOUT=\"ch\""));
    assert!(backend.read_text("/etc/default/keyboard").unwrap().contains("XKBVARIANT=\"de_nodeadkeys\""));
    assert_eq!(backend.read_text("/etc/timezone").unwrap(), "Europe/Zurich\n");
    let fstab = backend.read_text("/etc/fstab").unwrap();
    assert!(fstab.contains(&format!("PARTUUID={}", report.uefi_entry.root_partuuid)));
    assert!(fstab.contains(&format!("PARTUUID={}", report.uefi_entry.esp_partuuid)));

    // Session config matches poly-session format.
    assert_eq!(
        backend.read_text("/etc/poly/session.conf").unwrap(),
        "# Poly system default desktop session\ndefault-session=poly\n"
    );
    assert_eq!(
        backend.read_text("/var/lib/poly/users/marc.conf").unwrap(),
        "# Poly user session preferences\nlast-session=poly\n"
    );
    assert!(backend.read_text("/etc/poly/first-boot.conf").unwrap().contains("auto-login=true"));

    // Unified Windows & macOS home mapping.
    let homes = backend.read_text("/etc/poly/homes.conf").unwrap();
    assert!(homes.contains("linux-home=/home/marc"));
    assert!(homes.contains("windows-profile=C:\\Users\\marc"));
    assert!(homes.contains("macos-home=/Users/marc"));
    assert!(homes.contains("windows-sid=S-1-5-21-"));

    // Default browser & shell config.
    assert!(
        backend.read_text("/etc/xdg/mimeapps.list").unwrap().contains("x-scheme-handler/https=firefox-esr.desktop")
    );
    assert_eq!(
        backend.read_text("/home/marc/.config/poly/shell.conf").unwrap(),
        "# Generated by Poly OS Installer\nkeyboard=de-ch\ntime_zone=Europe/Zurich\n"
    );

    // JSON result includes escaped Windows path and key fields.
    let result_json = backend.read_text("/etc/poly/installer-result.json").unwrap();
    assert!(result_json.contains("\"default_browser\": \"firefox\""));
    assert!(result_json.contains("\"desktops\": [\"poly\", \"plasma\"]"));
    assert!(result_json.contains("\"windows_profile\": \"C:\\\\Users\\\\marc\""));

    // Home directories created with uid/gid 1000.
    let home_dir = backend.dirs.get("/home/marc").unwrap();
    assert_eq!(home_dir.owner_uid, 1000);
    assert_eq!(home_dir.owner_gid, 1000);
    assert_eq!(home_dir.mode, 0o750);

    // UEFI boot entry registered.
    let uefi = backend.uefi_entry.as_ref().unwrap();
    assert_eq!(uefi.label, "Poly");
    assert_eq!(uefi.loader_path, "\\EFI\\POLY\\BOOTX64.EFI");
    assert!(uefi.kernel_cmdline.contains(&uefi.root_partuuid));
}

#[test]
fn installer_shares_package_sets_with_poly_session_catalog() {
    assert_eq!(DesktopChoice::Poly.package_plan(&[]), Err(poly_session::catalog::CatalogError::AlreadyInstalled));
    let gnome_plan = DesktopChoice::Gnome.package_plan(&[]).unwrap();
    assert!(gnome_plan.packages.contains(&String::from("gnome-shell")));
    assert_eq!(gnome_plan.packages, DesktopChoice::Gnome.package_set());

    let ff_offline = BrowserChoice::Firefox.package_plan(&["firefox-esr"]).unwrap();
    assert!(ff_offline.offline_ready);
    assert_eq!(ff_offline.download_mb, 0);
    assert_eq!(BrowserChoice::Chromium.package_plan(&[]), Err(poly_session::catalog::CatalogError::AlreadyInstalled));
}
