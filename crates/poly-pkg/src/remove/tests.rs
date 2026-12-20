use super::*;
use alloc::collections::BTreeMap;

#[derive(Default)]
struct Mem {
    files: BTreeMap<String, String>,
    sizes: BTreeMap<String, u64>,
}

impl Mem {
    fn put(&mut self, path: &str, text: &str) {
        self.files.insert(path.to_string(), text.to_string());
    }
}

impl Disk for Mem {
    fn list(&self, dir: &str) -> Vec<String> {
        let prefix = alloc::format!("{}/", dir.trim_end_matches('/'));
        self.files
            .keys()
            .filter_map(|p| p.strip_prefix(&prefix))
            .map(|rest| rest.split('/').next().unwrap_or(rest).to_string())
            .collect::<alloc::collections::BTreeSet<String>>()
            .into_iter()
            .collect()
    }

    fn read(&self, path: &str) -> Option<String> {
        self.files.get(path).cloned()
    }

    fn size(&self, path: &str) -> Option<u64> {
        self.sizes.get(path).copied()
    }
}

const STATUS: &str = "Package: galculator\nStatus: install ok installed\nVersion: 2.1.4-2\nArchitecture: amd64\n\
Maintainer: Debian QA Group <packages@qa.debian.org>\nInstalled-Size: 1297\nDescription: scientific calculator\n A GTK 3 calculator.\n\n\
Package: chromium\nStatus: install ok installed\nVersion: 140.0\nArchitecture: amd64\nDescription: web browser\n\n\
Package: oldtool\nStatus: deinstall ok config-files\nVersion: 1\nArchitecture: amd64\nDescription: gone\n";

fn disk() -> Mem {
    let mut d = Mem::default();
    d.put(BASE_PACKAGES, "chromium\nlibc6\n\n");
    d.put(apt::DPKG_STATUS, STATUS);
    d.put(
        "/var/lib/dpkg/info/galculator.list",
        "/.\n/usr/bin/galculator\n/usr/share/applications/galculator.desktop\n",
    );
    d.put("/var/lib/dpkg/info/chromium.list", "/usr/share/applications/chromium.desktop\n");
    d.put("/var/lib/dpkg/info/libc6:amd64.list", "/usr/lib/x86_64-linux-gnu/libc.so.6\n");
    d.put("/var/lib/dpkg/info/galculator.md5sums", "x  usr/bin/galculator\n");
    d.put(
        "/usr/share/applications/galculator.desktop",
        "[Desktop Entry]\nType=Application\nName=Galculator\nExec=galculator\n",
    );
    d.put(
        "/usr/share/applications/chromium.desktop",
        "[Desktop Entry]\nType=Application\nName=Chromium\nExec=chromium\n",
    );
    d
}

fn with_image(d: &mut Mem) {
    let l = appimage::layout("/home/poly/.local/share", "hello-pixels");
    d.put(
        &l.desktop,
        &alloc::format!(
            "[Desktop Entry]\nType=Application\nName=Hello Pixels\nExec={0}\nX-Poly-AppImage={0}\n",
            l.image
        ),
    );
    d.sizes.insert(l.image, 5_000_000);
}

#[test]
fn list_files_name_their_package() {
    assert_eq!(list_package("galculator.list"), Some("galculator"));
    assert_eq!(list_package("libc6:amd64.list"), Some("libc6"));
    assert_eq!(list_package("galculator.md5sums"), None);
    assert_eq!(list_package(".list"), None);
    assert_eq!(list_package("Bad Name.list"), None);
}

#[test]
fn only_apps_installed_after_the_base_root_can_be_uninstalled() {
    let mut d = disk();
    assert_eq!(removable(&d, "/home/poly/.local/share"), ["galculator.desktop"]);
    with_image(&mut d);
    assert_eq!(removable(&d, "/home/poly/.local/share"), ["galculator.desktop", "poly-appimage-hello-pixels.desktop"]);
    // A disk that never had the base list removes nothing of dpkg's.
    d.files.remove(BASE_PACKAGES);
    assert_eq!(removable(&d, "/home/poly/.local/share"), ["poly-appimage-hello-pixels.desktop"]);
    // A desktop file of the user that is no AppImage of ours is not offered.
    d.put("/home/poly/.local/share/applications/mine.desktop", "[Desktop Entry]\n");
    d.put("/home/poly/.local/share/applications/poly-appimage-..x.desktop", "[Desktop Entry]\n");
    assert_eq!(removable(&d, "/home/poly/.local/share"), ["poly-appimage-hello-pixels.desktop"]);
}

#[test]
fn a_package_that_came_later_is_planned_with_what_goes() {
    let d = disk();
    let plan = plan("galculator.desktop", "/home/poly/.local/share", &d).unwrap();
    assert_eq!(plan.app, "Galculator");
    assert_eq!(plan.removal, Removal::Package);
    assert_eq!(plan.apps, [("galculator.desktop".to_string(), "Galculator".to_string())]);
    let info = plan.package.unwrap();
    assert_eq!(
        (info.name.as_str(), info.version.as_str(), info.summary.as_str()),
        ("galculator", "2.1.4-2", "scientific calculator")
    );
    assert_eq!(info.installed_kib, Some(1297));
}

#[test]
fn the_base_root_and_poly_itself_stay() {
    let d = disk();
    let why = plan("chromium.desktop", "/h", &d).unwrap_err();
    assert!(why.starts_with("chromium is part of Poly's base system"), "{why}");
    assert_eq!(plan("poly:Files", "/h", &d).unwrap_err(), "Files is part of Poly and cannot be uninstalled.");
    assert!(plan("nothing.desktop", "/h", &d).unwrap_err().contains("did not come from a package"));
    for bad in ["../etc/passwd", "a/b.desktop", "x", ""] {
        assert!(plan(bad, "/h", &d).is_err(), "{bad}");
    }
    // A package dpkg no longer has installed.
    let mut d = disk();
    d.put("/var/lib/dpkg/info/oldtool.list", "/usr/share/applications/old.desktop\n");
    assert_eq!(plan("old.desktop", "/h", &d).unwrap_err(), "oldtool is not installed.");
}

#[test]
fn an_appimage_is_planned_from_its_desktop_file() {
    let mut d = disk();
    with_image(&mut d);
    let plan = plan("poly-appimage-hello-pixels.desktop", "/home/poly/.local/share", &d).unwrap();
    assert_eq!(plan.app, "Hello Pixels");
    assert_eq!(plan.removal, Removal::Image { slug: "hello-pixels".into(), size: 5_000_000 });
    assert_eq!(plan.package, None);
    // Not there, or a desktop file that does not name its image.
    assert_eq!(
        super::plan("poly-appimage-gone.desktop", "/home/poly/.local/share", &d).unwrap_err(),
        "This app is not installed."
    );
    let l = appimage::layout("/home/poly/.local/share", "other");
    d.put(&l.desktop, "[Desktop Entry]\nName=Other\nExec=x\n");
    assert!(super::plan(&l.id, "/home/poly/.local/share", &d).unwrap_err().contains("not installed by Poly"));
}

/// A Windows app as Poly's installer leaves it (ADR 0230): two launcher
/// entries of one `Uninstall` key, and its uninstaller on `C:`.
fn with_windows(d: &mut Mem) {
    let apps = "/home/poly/.local/share/applications";
    d.put(
        &alloc::format!("{apps}/poly-windows-example-browser.desktop"),
        "[Desktop Entry]\nType=Application\nName=Example Browser\nExec=x\nX-Poly-Windows-Key=HKLM\\Example\n\
         X-Poly-Windows-Uninstall=\"C:\\Program Files\\Example\\setup.exe\" --uninstall\n\
         X-Poly-Windows-Publisher=Example Corp\nX-Poly-Windows-Version=1.2\n",
    );
    d.put(
        &alloc::format!("{apps}/poly-windows-example-help.desktop"),
        "[Desktop Entry]\nType=Application\nName=Example Help\nExec=y\nX-Poly-Windows-Key=HKLM\\Example\n",
    );
    d.put(
        &alloc::format!("{apps}/poly-windows-plain.desktop"),
        "[Desktop Entry]\nType=Application\nName=Plain\nExec=z\n",
    );
    d.put("/nt/c/Program Files/Example/setup.exe", "MZ");
    d.sizes.insert("/nt/c/Program Files/Example/setup.exe".into(), 2);
}

#[test]
fn a_windows_app_is_uninstalled_by_its_own_uninstaller() {
    let mut d = disk();
    with_windows(&mut d);
    let home = "/home/poly/.local/share";
    let removable = removable(&d, home);
    assert!(removable.contains(&"poly-windows-example-browser.desktop".to_string()));
    // Without an UninstallString there is nothing to run.
    assert!(!removable.contains(&"poly-windows-plain.desktop".to_string()));
    let plan = plan("poly-windows-example-browser.desktop", home, &d).unwrap();
    assert_eq!(plan.app, "Example Browser");
    assert_eq!(
        plan.removal,
        Removal::Windows {
            command: alloc::vec!["/nt/c/Program Files/Example/setup.exe".into(), "--uninstall".into()],
            publisher: "Example Corp".into(),
            version: "1.2".into(),
        }
    );
    assert_eq!(
        plan.apps,
        [
            ("poly-windows-example-browser.desktop".to_string(), "Example Browser".to_string()),
            ("poly-windows-example-help.desktop".to_string(), "Example Help".to_string())
        ]
    );
    let why = super::plan("poly-windows-plain.desktop", home, &d).unwrap_err();
    assert!(why.contains("did not register an uninstaller"), "{why}");
    // The uninstaller is gone.
    d.sizes.clear();
    d.files.remove("/nt/c/Program Files/Example/setup.exe");
    let why = super::plan("poly-windows-example-browser.desktop", home, &d).unwrap_err();
    assert!(why.contains("uninstaller is not there"), "{why}");
}

#[test]
fn an_msi_app_is_planned_from_its_manifest() {
    let mut d = disk();
    let home = "/home/poly/.local/share";
    let apps = alloc::format!("{home}/applications");
    d.put(
        &alloc::format!("{apps}/poly-windows-widget-studio.desktop"),
        "[Desktop Entry]\nType=Application\nName=Widget Studio\nExec=/nt/c/Program Files/Widget/widget.exe\n\
         X-Poly-Msi-Id=widget-studio\nX-Poly-Windows-Publisher=Widget Corp\nX-Poly-Windows-Version=2.4.1\n",
    );
    d.put(
        &crate::windows::msi::manifest_path(home, "widget-studio"),
        "Name=Widget Studio\nVersion=2.4.1\nPublisher=Widget Corp\nSize=450000\n\
         Desktop=poly-windows-widget-studio.desktop\nFile=/nt/c/Program Files/Widget/widget.exe\n",
    );
    let rem = removable(&d, home);
    assert!(rem.contains(&"poly-windows-widget-studio.desktop".to_string()));
    let p = plan("poly-windows-widget-studio.desktop", home, &d).unwrap();
    assert_eq!(p.app, "Widget Studio");
    assert_eq!(
        p.removal,
        Removal::Msi {
            slug: "widget-studio".into(),
            publisher: "Widget Corp".into(),
            version: "2.4.1".into(),
            size: 450_000,
        }
    );
    assert_eq!(p.apps, [("poly-windows-widget-studio.desktop".to_string(), "Widget Studio".to_string())]);

    // Missing manifest is refused cleanly.
    d.files.remove(&crate::windows::msi::manifest_path(home, "widget-studio"));
    let why = super::plan("poly-windows-widget-studio.desktop", home, &d).unwrap_err();
    assert!(why.contains("install record is missing"), "{why}");
}

#[test]
fn a_macos_app_is_planned_from_its_receipt() {
    let mut d = disk();
    let home = "/home/poly/.local/share";
    let apps = alloc::format!("{home}/applications");
    let receipt_path = macos::receipt_path(macos::RECEIPTS_DIR, "com.example.hello");
    d.put(
        &alloc::format!("{apps}/poly-macos-com-example-hello.desktop"),
        &alloc::format!(
            "[Desktop Entry]\nType=Application\nName=Hello Mac\nExec=/Applications/HelloMac.app/Contents/MacOS/HelloMac\n\
             X-Poly-Mac-Package-Id=com.example.hello\nX-Poly-Mac-Kind=pkg\nX-Poly-Mac-Version=2.1.0\n\
             X-Poly-Mac-Receipt={receipt_path}\n"
        ),
    );
    d.put(
        &receipt_path,
        "id=com.example.hello\nversion=2.1.0\ntitle=Hello Mac\nroot=/Applications\n\
         receipt=/Library/Receipts/poly/com.example.hello.receipt\n\
         file=/Applications/HelloMac.app/Contents/MacOS/HelloMac\n",
    );
    d.sizes.insert("/Applications/HelloMac.app/Contents/MacOS/HelloMac".into(), 65_536);

    let rem = removable(&d, home);
    assert!(rem.contains(&"poly-macos-com-example-hello.desktop".to_string()));
    let p = plan("poly-macos-com-example-hello.desktop", home, &d).unwrap();
    assert_eq!(p.app, "Hello Mac");
    assert_eq!(
        p.removal,
        Removal::Mac {
            package_id: "com.example.hello".into(),
            kind: macos::MacKind::Pkg,
            version: "2.1.0".into(),
            size: 65_536,
        }
    );
    assert_eq!(p.apps, [("poly-macos-com-example-hello.desktop".to_string(), "Hello Mac".to_string())]);

    // Missing receipt is refused cleanly.
    d.files.remove(&receipt_path);
    let why = super::plan("poly-macos-com-example-hello.desktop", home, &d).unwrap_err();
    assert!(why.contains("install record is missing"), "{why}");
}

#[test]
fn rpm_and_flatpak_apps_are_removable_and_planned() {
    let mut d = Mem::default();
    let home = "/home/poly/.local/share";
    let dir = appimage::applications_dir(home);

    let rpm_id = rpm::desktop_id("neocalc");
    d.put(
        &alloc::format!("{dir}/{rpm_id}"),
        &alloc::format!(
            "[Desktop Entry]\nType=Application\nName=NeoCalc\nExec=/usr/bin/neocalc\n\
             {}=neocalc\n{}=1.4.2-1.fc41\n{}={}\n",
            rpm::PACKAGE_KEY,
            rpm::VERSION_KEY,
            rpm::BASE_KEY,
            rpm::FEDORA_BASE_ROOT
        ),
    );

    let fp_id = flatpak::desktop_id("org.example.Editor");
    d.put(
        &alloc::format!("{dir}/{fp_id}"),
        &alloc::format!(
            "[Desktop Entry]\nType=Application\nName=Example Editor\nExec=/usr/bin/flatpak run org.example.Editor\n\
             {}=org.example.Editor\n{}=flathub\n{}=stable\n",
            flatpak::APP_ID_KEY,
            flatpak::REMOTE_KEY,
            flatpak::BRANCH_KEY
        ),
    );

    let rem = removable(&d, home);
    assert!(rem.contains(&rpm_id));
    assert!(rem.contains(&fp_id));

    let rp = plan(&rpm_id, home, &d).unwrap();
    assert_eq!(
        rp.removal,
        Removal::Rpm {
            name: "neocalc".into(),
            version: "1.4.2-1.fc41".into(),
            base_root: rpm::FEDORA_BASE_ROOT.into(),
        }
    );

    let fp = plan(&fp_id, home, &d).unwrap();
    assert_eq!(
        fp.removal,
        Removal::Flatpak { app_id: "org.example.Editor".into(), remote: "flathub".into(), branch: "stable".into() }
    );
}
