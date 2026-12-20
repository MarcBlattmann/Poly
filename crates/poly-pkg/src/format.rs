//! Which package format a file is, from its content and not its name
//! (ADR 0132, decision 2): a download may be called anything.

use crate::ar;

/// A package format the installer knows by sight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// A Debian package: an ar(5) archive whose first member is
    /// `debian-binary` (deb(5)).
    Deb,
    /// An RPM package: the lead's magic `ed ab ee db`.
    Rpm,
    /// An AppImage: an ELF program with `AI` and the type (1 or 2) at
    /// offset 8.
    AppImage,
    /// A Flatpak reference or repository file: a key file whose first
    /// group is `[Flatpak Ref]` or `[Flatpak Repo]`.
    Flatpak,
    /// A squashfs image (`hsqs`): what a snap is.
    Snap,
    /// A Windows program (`.exe`): `MZ`, and the PE signature where the DOS
    /// header's `e_lfanew` points (PE format specification), unless that is
    /// past what was read. An installer is one too (ADR 0230).
    WindowsProgram,
    /// A compound file ([MS-CFB]: `D0 CF 11 E0 A1 B1 1A E1`), which a
    /// Windows Installer package (`.msi`) is; whether it is one is
    /// `windows::program::is_msi`'s to say.
    WindowsInstaller,
    /// A macOS flat installer package (`.pkg`): an XAR archive starting with
    /// `xar!`.
    MacPkg,
    /// A macOS UDIF disk image (`.dmg`): a file ending with a 512-byte `koly`
    /// trailer.
    MacDmg,
}

/// How many bytes from the start of a file [`detect`] wants.
pub const HEAD: usize = 256;

/// How many bytes from the end of a file [`detect_with_tail`] wants to detect
/// a macOS UDIF `.dmg` trailer.
pub const TAIL: usize = poly_mac_pkg::KOLY_SIZE;

/// The format of the file that starts with `head`, if it is a package.
pub fn detect(head: &[u8]) -> Option<Format> {
    if head.starts_with(ar::MAGIC) {
        let first = ar::members(head).ok()?.into_iter().next()?;
        return (first.name == "debian-binary").then_some(Format::Deb);
    }
    if head.starts_with(&[0xed, 0xab, 0xee, 0xdb]) {
        return Some(Format::Rpm);
    }
    if head.starts_with(b"\x7fELF") && head.get(8..10) == Some(b"AI") && matches!(head.get(10), Some(1 | 2)) {
        return Some(Format::AppImage);
    }
    if head.starts_with(b"hsqs") {
        return Some(Format::Snap);
    }
    if head.starts_with(b"MZ") {
        let at = head.get(0x3C..0x40).map_or(usize::MAX, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
        return match head.get(at..at.saturating_add(4)) {
            Some(sig) => (sig == b"PE\0\0").then_some(Format::WindowsProgram),
            None => Some(Format::WindowsProgram),
        };
    }
    if head.starts_with(&crate::windows::program::CFB_SIGNATURE) {
        return Some(Format::WindowsInstaller);
    }
    if head.starts_with(&poly_mac_pkg::XAR_MAGIC) {
        return Some(Format::MacPkg);
    }
    let text = core::str::from_utf8(head).unwrap_or("");
    let first_line = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'));
    if matches!(first_line, Some("[Flatpak Ref]" | "[Flatpak Repo]")) {
        return Some(Format::Flatpak);
    }
    None
}

/// Returns `true` when `tail` ends with a valid 512-byte UDIF `koly` trailer.
pub fn is_dmg_tail(tail: &[u8]) -> bool {
    poly_mac_pkg::parse_koly_trailer(tail).is_ok()
}

/// The format of a file given both its leading bytes (`head`) and optional
/// trailing bytes (`tail`, at least [`TAIL`] bytes for UDIF `.dmg` detection).
pub fn detect_with_tail(head: &[u8], tail: Option<&[u8]>) -> Option<Format> {
    if let Some(fmt) = detect(head) {
        return Some(fmt);
    }
    if tail.is_some_and(is_dmg_tail) {
        return Some(Format::MacDmg);
    }
    None
}

/// The format of a file given its path, leading bytes, and optional trailing
/// bytes. Magic bytes always win; `.pkg` / `.dmg` extensions are additionally
/// validated against `xar!` / trailing `koly` signatures, and `.flatpak`
/// bundles are recognised when non-empty and containing Flatpak metadata or
/// extension match.
pub fn detect_with_path(path: &str, head: &[u8], tail: Option<&[u8]>) -> Option<Format> {
    if let Some(fmt) = detect_with_tail(head, tail) {
        return Some(fmt);
    }
    if has_ext_ascii_case(path, ".pkg") && head.starts_with(&poly_mac_pkg::XAR_MAGIC) {
        return Some(Format::MacPkg);
    }
    if has_ext_ascii_case(path, ".dmg") && tail.is_some_and(is_dmg_tail) {
        return Some(Format::MacDmg);
    }
    if has_ext_ascii_case(path, ".flatpak") && !head.is_empty() {
        return Some(Format::Flatpak);
    }
    None
}

fn has_ext_ascii_case(path: &str, ext: &str) -> bool {
    path.len() >= ext.len()
        && path.is_char_boundary(path.len() - ext.len())
        && path[path.len() - ext.len()..].eq_ignore_ascii_case(ext)
}

impl Format {
    /// What the installer calls it.
    pub fn name(self) -> &'static str {
        match self {
            Format::Deb => "Debian package",
            Format::Rpm => "RPM package",
            Format::AppImage => "AppImage",
            Format::Flatpak => "Flatpak app",
            Format::Snap => "Snap package",
            Format::WindowsProgram => "Windows program",
            Format::WindowsInstaller => "Windows Installer package",
            Format::MacPkg => "macOS package",
            Format::MacDmg => "macOS disk image",
        }
    }

    /// Why the installer cannot install it, for the formats it only
    /// recognises; `None` for the ones it installs.
    pub fn not_yet(self) -> Option<&'static str> {
        match self {
            Format::Deb => None,
            // Installed in the Fedora base via `dnf` / `rpm` (`rpm`).
            Format::Rpm => None,
            // Installed since ADR 0180 (`appimage`).
            Format::AppImage => None,
            // Installed via `flatpak` / Flathub (`flatpak`).
            Format::Flatpak => None,
            // ADR 0132: Snap is not supported; say where to look instead.
            Format::Snap => Some(
                "Poly does not install Snap packages. Most apps that come as a snap also offer a Debian package (.deb).",
            ),
            // Run on the NT personality since ADR 0230.
            Format::WindowsProgram => None,
            // Extracted into C: by Poly's installer (`windows::msi`).
            Format::WindowsInstaller => None,
            // Extracted into /Applications by Poly's installer (`macos` / `poly-mac-pkg`).
            Format::MacPkg | Format::MacDmg => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deb_is_an_archive_that_starts_with_debian_binary() {
        let deb = ar::build(&[("debian-binary", b"2.0\n"), ("control.tar", b"")]);
        assert_eq!(detect(&deb), Some(Format::Deb));
        // Its first 72 bytes are enough.
        assert_eq!(detect(&deb[..72]), Some(Format::Deb));
        // Any other archive (a static library) is not a package.
        assert_eq!(detect(&ar::build(&[("lib.o", b"1234")])), None);
    }

    #[test]
    fn the_other_formats_are_known_by_their_magic() {
        assert_eq!(detect(&[0xed, 0xab, 0xee, 0xdb, 3, 0]), Some(Format::Rpm));
        assert_eq!(detect(b"\x7fELF\x02\x01\x01\x00AI\x02\x00\x00"), Some(Format::AppImage));
        assert_eq!(detect(b"\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00"), None, "an ordinary program");
        assert_eq!(detect(b"hsqs\x07\x00\x00\x00"), Some(Format::Snap));
        assert_eq!(detect(b"# from flathub\n[Flatpak Ref]\nName=org.example.App\n"), Some(Format::Flatpak));
        assert_eq!(detect(b"[Flatpak Repo]\nUrl=https://example.org/\n"), Some(Format::Flatpak));
        assert_eq!(detect(b"[Desktop Entry]\n"), None);
        assert_eq!(detect(b""), None);
    }

    #[test]
    fn debian_packages_and_appimages_are_installed_today() {
        assert_eq!(Format::Deb.not_yet(), None);
        assert_eq!(Format::Rpm.not_yet(), None);
        assert_eq!(Format::AppImage.not_yet(), None);
        assert_eq!(Format::Flatpak.not_yet(), None);
        assert_eq!(Format::WindowsProgram.not_yet(), None);
        assert_eq!(Format::WindowsInstaller.not_yet(), None);
        assert_eq!(Format::MacPkg.not_yet(), None);
        assert_eq!(Format::MacDmg.not_yet(), None);
        let why = Format::Snap.not_yet().unwrap();
        assert!(why.contains(".deb"), "{}", Format::Snap.name());
        assert_eq!(
            detect_with_path("/tmp/app.flatpak", b"[Application]\nname=org.example.App\n", None),
            Some(Format::Flatpak)
        );
        assert_eq!(detect_with_path("/tmp/empty.flatpak", b"", None), None);
    }

    #[test]
    fn macos_pkg_and_dmg_are_detected_by_magic_and_tail() {
        // .pkg: XAR header magic.
        let mut xar = b"xar!\x00\x1c\x00\x01".to_vec();
        xar.resize(28, 0);
        assert_eq!(detect(&xar), Some(Format::MacPkg));
        assert_eq!(detect_with_path("/tmp/App.pkg", &xar, None), Some(Format::MacPkg));
        assert_eq!(detect_with_path("/tmp/renamed.bin", &xar, None), Some(Format::MacPkg));
        assert_eq!(Format::MacPkg.name(), "macOS package");

        // .dmg: trailing 512-byte UDIF koly trailer.
        let mut koly = [0u8; TAIL];
        koly[0..4].copy_from_slice(&poly_mac_pkg::KOLY_MAGIC);
        koly[4..8].copy_from_slice(&4u32.to_be_bytes());
        koly[8..12].copy_from_slice(&(TAIL as u32).to_be_bytes());
        assert!(is_dmg_tail(&koly));
        assert_eq!(detect_with_tail(b"arbitrary-data", Some(&koly)), Some(Format::MacDmg));
        assert_eq!(detect_with_path("/tmp/App.dmg", b"arbitrary-data", Some(&koly)), Some(Format::MacDmg));
        assert_eq!(detect_with_path("/tmp/renamed.img", b"", Some(&koly)), Some(Format::MacDmg));
        assert_eq!(Format::MacDmg.name(), "macOS disk image");

        // Extension alone without valid magic must not match.
        assert_eq!(detect_with_path("/tmp/fake.pkg", b"not-a-xar", None), None);
        assert_eq!(detect_with_path("/tmp/fake.dmg", b"not-a-dmg", Some(b"short")), None);
        assert_eq!(detect_with_tail(b"plain", None), None);
    }
}
