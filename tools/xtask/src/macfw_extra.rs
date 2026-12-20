//! Builder, linker, cache, and `poly-macho` verifier for Poly's 18 extra
//! macOS frameworks and `libcups.2.dylib` (~252 Chrome x86_64 imports):
//! - `AVFoundation` (27)
//! - `AVFAudio` (5)
//! - `libcups.2.dylib` (51)
//! - `CoreMIDI` (22)
//! - `Vision` (20)
//! - `AuthenticationServices` (20)
//! - `ScreenCaptureKit` (13)
//! - `GameController` (12)
//! - `MediaAccessibility` (11)
//! - `MediaPlayer` (11)
//! - `CoreBluetooth` (10)
//! - `CoreML` (9)
//! - `CoreHaptics` (9)
//! - `ForceFeedback` (9)
//! - `IOBluetooth` (8)
//! - `OpenDirectory` (9)
//! - `Accessibility` (3)
//! - `CoreLocation` (3)
//!
//! All 18 dylibs build from ONE Cargo crate
//! (`personalities/xnu/frameworks/extra`, one feature per library) sharing a
//! single `--target-dir` so `-Zbuild-std` compiles once instead of 18 times,
//! matching `libsystem.rs`. Cached together under
//! `target/macfw-extra-cache/<hash>/`.

use crate::{Result, cargo, corefoundation, libobjc, libsystem, ntdll, root, step};
use poly_macho::MachO;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

const CRATE_DIR: &str = "personalities/xnu/frameworks/extra";
const ARCHIVE_NAME: &str = "libpoly_macfw_extra.a";
const TARGET: &str = "x86_64-apple-darwin";
const MIN_MACOS: &str = "13.0";
const RUSTFLAGS: &str = "-Ctarget-cpu=x86-64";
const LINK_FLAGS: &[&str] = &["-flavor", "darwin", "-arch", "x86_64", "-dylib", "-fixup_chains", "-dead_strip"];

/// Configuration for one extra macOS framework or system dylib.
pub struct ExtraFramework {
    pub feature: &'static str,
    pub exports_file: &'static str,
    pub file: &'static str,
    pub install: &'static str,
    pub compatibility: &'static str,
    pub current: &'static str,
    pub sdk_json: &'static [&'static str],
    pub needs_cf: bool,
    pub needs_objc: bool,
}

pub const FRAMEWORKS: &[ExtraFramework] = &[
    ExtraFramework {
        feature: "avfoundation",
        exports_file: "AVFoundation.txt",
        file: "AVFoundation",
        install: "/System/Library/Frameworks/AVFoundation.framework/Versions/A/AVFoundation",
        compatibility: "1",
        current: "1",
        sdk_json: &["AVFoundation.framework.json"],
        needs_cf: true,
        needs_objc: true,
    },
    ExtraFramework {
        feature: "avfaudio",
        exports_file: "AVFAudio.txt",
        file: "AVFAudio",
        install: "/System/Library/Frameworks/AVFAudio.framework/Versions/A/AVFAudio",
        compatibility: "1",
        current: "1",
        sdk_json: &["AVFAudio.framework.json"],
        needs_cf: false,
        needs_objc: true,
    },
    ExtraFramework {
        feature: "libcups",
        exports_file: "libcups.2.txt",
        file: "libcups.2.dylib",
        install: "/usr/lib/libcups.2.dylib",
        compatibility: "2",
        current: "2",
        sdk_json: &["libcups.2.dylib.json"],
        needs_cf: false,
        needs_objc: false,
    },
    ExtraFramework {
        feature: "coremidi",
        exports_file: "CoreMIDI.txt",
        file: "CoreMIDI",
        install: "/System/Library/Frameworks/CoreMIDI.framework/Versions/A/CoreMIDI",
        compatibility: "1",
        current: "1",
        sdk_json: &["CoreMIDI.framework.json"],
        needs_cf: true,
        needs_objc: false,
    },
    ExtraFramework {
        feature: "vision",
        exports_file: "Vision.txt",
        file: "Vision",
        install: "/System/Library/Frameworks/Vision.framework/Versions/A/Vision",
        compatibility: "1",
        current: "1",
        sdk_json: &["Vision.framework.json"],
        needs_cf: true,
        needs_objc: true,
    },
    ExtraFramework {
        feature: "authenticationservices",
        exports_file: "AuthenticationServices.txt",
        file: "AuthenticationServices",
        install: "/System/Library/Frameworks/AuthenticationServices.framework/Versions/A/AuthenticationServices",
        compatibility: "1",
        current: "1",
        sdk_json: &["AuthenticationServices.framework.json"],
        needs_cf: true,
        needs_objc: true,
    },
    ExtraFramework {
        feature: "screencapturekit",
        exports_file: "ScreenCaptureKit.txt",
        file: "ScreenCaptureKit",
        install: "/System/Library/Frameworks/ScreenCaptureKit.framework/Versions/A/ScreenCaptureKit",
        compatibility: "1",
        current: "1",
        sdk_json: &["ScreenCaptureKit.framework.json"],
        needs_cf: true,
        needs_objc: true,
    },
    ExtraFramework {
        feature: "gamecontroller",
        exports_file: "GameController.txt",
        file: "GameController",
        install: "/System/Library/Frameworks/GameController.framework/Versions/A/GameController",
        compatibility: "1",
        current: "1",
        sdk_json: &["GameController.framework.json"],
        needs_cf: true,
        needs_objc: true,
    },
    ExtraFramework {
        feature: "mediaaccessibility",
        exports_file: "MediaAccessibility.txt",
        file: "MediaAccessibility",
        install: "/System/Library/Frameworks/MediaAccessibility.framework/Versions/A/MediaAccessibility",
        compatibility: "1",
        current: "1",
        sdk_json: &["MediaAccessibility.framework.json"],
        needs_cf: true,
        needs_objc: false,
    },
    ExtraFramework {
        feature: "mediaplayer",
        exports_file: "MediaPlayer.txt",
        file: "MediaPlayer",
        install: "/System/Library/Frameworks/MediaPlayer.framework/Versions/A/MediaPlayer",
        compatibility: "1",
        current: "1",
        sdk_json: &["MediaPlayer.framework.json"],
        needs_cf: true,
        needs_objc: true,
    },
    ExtraFramework {
        feature: "corebluetooth",
        exports_file: "CoreBluetooth.txt",
        file: "CoreBluetooth",
        install: "/System/Library/Frameworks/CoreBluetooth.framework/Versions/A/CoreBluetooth",
        compatibility: "1",
        current: "1",
        sdk_json: &["CoreBluetooth.framework.json"],
        needs_cf: true,
        needs_objc: true,
    },
    ExtraFramework {
        feature: "coreml",
        exports_file: "CoreML.txt",
        file: "CoreML",
        install: "/System/Library/Frameworks/CoreML.framework/Versions/A/CoreML",
        compatibility: "1",
        current: "1",
        sdk_json: &["CoreML.framework.json"],
        needs_cf: false,
        needs_objc: true,
    },
    ExtraFramework {
        feature: "corehaptics",
        exports_file: "CoreHaptics.txt",
        file: "CoreHaptics",
        install: "/System/Library/Frameworks/CoreHaptics.framework/Versions/A/CoreHaptics",
        compatibility: "1",
        current: "1",
        sdk_json: &["CoreHaptics.framework.json"],
        needs_cf: true,
        needs_objc: true,
    },
    ExtraFramework {
        feature: "forcefeedback",
        exports_file: "ForceFeedback.txt",
        file: "ForceFeedback",
        install: "/System/Library/Frameworks/ForceFeedback.framework/Versions/A/ForceFeedback",
        compatibility: "1",
        current: "1",
        sdk_json: &["ForceFeedback.framework.json"],
        needs_cf: false,
        needs_objc: false,
    },
    ExtraFramework {
        feature: "iobluetooth",
        exports_file: "IOBluetooth.txt",
        file: "IOBluetooth",
        install: "/System/Library/Frameworks/IOBluetooth.framework/Versions/A/IOBluetooth",
        compatibility: "1",
        current: "1",
        sdk_json: &["IOBluetooth.framework.json"],
        needs_cf: true,
        needs_objc: true,
    },
    ExtraFramework {
        feature: "opendirectory",
        exports_file: "OpenDirectory.txt",
        file: "OpenDirectory",
        install: "/System/Library/Frameworks/OpenDirectory.framework/Versions/A/OpenDirectory",
        compatibility: "1",
        current: "1",
        sdk_json: &["OpenDirectory.framework.json", "CFOpenDirectory.framework.json"],
        needs_cf: true,
        needs_objc: true,
    },
    ExtraFramework {
        feature: "accessibility",
        exports_file: "Accessibility.txt",
        file: "Accessibility",
        install: "/System/Library/Frameworks/Accessibility.framework/Versions/A/Accessibility",
        compatibility: "1",
        current: "1",
        sdk_json: &["Accessibility.framework.json"],
        needs_cf: true,
        needs_objc: true,
    },
    ExtraFramework {
        feature: "corelocation",
        exports_file: "CoreLocation.txt",
        file: "CoreLocation",
        install: "/System/Library/Frameworks/CoreLocation.framework/Versions/A/CoreLocation",
        compatibility: "1",
        current: "1",
        sdk_json: &["CoreLocation.framework.json", "_LocationEssentials.framework.json"],
        needs_cf: false,
        needs_objc: true,
    },
];

static LOCK: Mutex<()> = Mutex::new(());

/// `cargo xtask macfw-extra [--out DIR] [--cache-key]`.
pub fn command(args: &[String]) -> Result {
    if args.iter().any(|a| a == "--cache-key") {
        println!("macfw-extra-{:016x}", hash_inputs(&root())?);
        return Ok(());
    }
    let dir = ensure()?;
    let out = args.windows(2).find(|w| w[0] == "--out").map(|w| PathBuf::from(&w[1]));
    let mut total_exports = 0usize;
    for fw in FRAMEWORKS {
        let p = dir.join(fw.file);
        if let Some(ref out_dir) = out {
            let to = out_dir.join(fw.install.trim_start_matches('/'));
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            std::fs::copy(&p, &to).map_err(|e| format!("{}: {e}", to.display()))?;
        }
        let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        let exports = read_exports(fw)?.len();
        total_exports += exports;
        eprintln!("{} {size} bytes, {exports} exports", fw.install);
    }
    eprintln!(
        "macfw-extra: {} libraries, {total_exports} total exports cached at {}",
        FRAMEWORKS.len(),
        dir.display()
    );
    Ok(())
}

/// All 18 libraries as `(relative_path_without_leading_slash, bytes)`.
#[allow(dead_code)]
pub fn tree_files() -> Result<Vec<(String, Vec<u8>)>> {
    let dir = ensure()?;
    let mut out = Vec::with_capacity(FRAMEWORKS.len());
    for fw in FRAMEWORKS {
        let p = dir.join(fw.file);
        let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        out.push((fw.install.trim_start_matches('/').to_string(), bytes));
    }
    Ok(out)
}

/// Build (if needed), verify, and cache all 18 libraries under
/// `target/macfw-extra-cache/<hash>/`.
pub fn ensure() -> Result<PathBuf> {
    let _one = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = root();
    let key = hash_inputs(&root)?;
    let cache = ntdll::cache_dir(&root).with_file_name("macfw-extra-cache");
    let cached = cache.join(format!("{key:016x}"));
    if FRAMEWORKS.iter().all(|fw| cached.join(fw.file).is_file()) {
        return Ok(cached);
    }
    let started = std::time::Instant::now();
    let work = root.join("target").join("macfw-extra");
    let out = work.join("out");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;

    let archives = work.join("archives");
    std::fs::create_dir_all(&archives).map_err(|e| format!("{}: {e}", archives.display()))?;

    let sysroot = work.join("sysroot");
    let _ = std::fs::remove_dir_all(&sysroot);
    for (path, bytes) in libsystem::tree_files()? {
        write_sysroot_file(&sysroot, &path, &bytes)?;
    }
    let (cf_path, cf_bytes) = corefoundation::tree_file()?;
    let cf_lib = write_sysroot_file(&sysroot, &cf_path, &cf_bytes)?;
    let (objc_path, objc_bytes) = libobjc::tree_file()?;
    let objc_lib = write_sysroot_file(&sysroot, &objc_path, &objc_bytes)?;

    // Single shared cargo target directory so `-Zbuild-std` compiles ONCE.
    let cargo_target_dir = work.join("cargo");
    let manifest = root.join(CRATE_DIR).join("Cargo.toml");
    let vendor = ntdll::vendor_dir()?;

    for fw in FRAMEWORKS {
        let mut cmd = cargo();
        cmd.env("RUSTC_BOOTSTRAP", "1")
            .env("CARGO_INCREMENTAL", "0")
            .env("RUSTFLAGS", RUSTFLAGS)
            .arg("build")
            .arg("--release")
            .arg("--manifest-path")
            .arg(&manifest)
            .args(["--features", fw.feature])
            .args(["-Zbuild-std=core,compiler_builtins,alloc", "--target", TARGET])
            .arg("--target-dir")
            .arg(&cargo_target_dir)
            .arg("--offline")
            .arg("--config")
            .arg("source.crates-io.replace-with=\"rustsrc\"")
            .arg("--config")
            .arg(format!("source.rustsrc.directory={:?}", vendor.to_string_lossy()));
        step(&format!("build {} (Rust)", fw.file), &mut cmd)?;
        let built = cargo_target_dir.join(TARGET).join("release").join(ARCHIVE_NAME);
        let saved = archives.join(format!("{}.a", fw.feature));
        std::fs::copy(&built, &saved).map_err(|e| format!("{}: {e}", built.display()))?;
    }

    let lld = rust_lld()?;
    for fw in FRAMEWORKS {
        link_one(&lld, fw, &archives, &sysroot, &cf_lib, &objc_lib, &out)?;
        verify_one(fw, &out.join(fw.file))?;
    }

    std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let tmp = cache.join(format!(".{key:016x}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    for fw in FRAMEWORKS {
        std::fs::copy(out.join(fw.file), tmp.join(fw.file)).map_err(|e| format!("{}: {e}", fw.file))?;
    }
    if std::fs::rename(&tmp, &cached).is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    crate::progress::note(&format!(
        "macfw-extra ({} libraries) built in {:.0?}, cached as {}",
        FRAMEWORKS.len(),
        started.elapsed(),
        cached.display()
    ));
    Ok(cached)
}

fn inputs(root: &Path) -> Result<Vec<PathBuf>> {
    let dirs = ["crates/poly-mac-extra", CRATE_DIR];
    ntdll::inputs_from(root, &dirs, &["rust-toolchain.toml", "tools/xtask/src/macfw_extra.rs"])
}

fn hash_inputs(root: &Path) -> Result<u64> {
    ntdll::hash_files(root, &format!("{RUSTFLAGS} {}", LINK_FLAGS.join(" ")), &inputs(root)?)
}

fn rust_lld() -> Result<PathBuf> {
    let rustc = |arg: &str| -> Result<String> {
        let o = Command::new("rustc").args(arg.split(' ')).output().map_err(|e| format!("rustc: {e}"))?;
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    };
    let sysroot = rustc("--print sysroot")?.trim().to_string();
    let host =
        rustc("-vV")?.lines().find_map(|l| l.strip_prefix("host: ").map(str::to_string)).ok_or("rustc -vV: no host")?;
    let exe = if cfg!(windows) { "rust-lld.exe" } else { "rust-lld" };
    let lld = PathBuf::from(sysroot).join("lib/rustlib").join(host).join("bin").join(exe);
    if !lld.is_file() {
        return Err(format!("{} not found (it ships with every Rust toolchain)", lld.display()));
    }
    Ok(lld)
}

fn write_sysroot_file(sysroot: &Path, rel: &str, bytes: &[u8]) -> Result<PathBuf> {
    let to = sysroot.join(rel.trim_start_matches('/'));
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(&to, bytes).map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(to)
}

fn link_one(
    lld: &Path,
    fw: &ExtraFramework,
    archives: &Path,
    sysroot: &Path,
    cf_lib: &Path,
    objc_lib: &Path,
    out: &Path,
) -> Result {
    let archive = archives.join(format!("{}.a", fw.feature));
    let list = root().join(CRATE_DIR).join("exports").join(fw.exports_file);
    let mut cmd = Command::new(lld);
    cmd.args(LINK_FLAGS)
        .args(["-platform_version", "macos", MIN_MACOS, MIN_MACOS])
        .args(["-install_name", fw.install])
        .args(["-compatibility_version", fw.compatibility, "-current_version", fw.current])
        .arg("-syslibroot")
        .arg(sysroot)
        .arg("-force_load")
        .arg(&archive)
        .arg("-exported_symbols_list")
        .arg(&list)
        .arg(sysroot.join("usr/lib/libSystem.B.dylib"));
    if fw.needs_cf {
        cmd.arg(cf_lib);
    }
    if fw.needs_objc {
        cmd.arg(objc_lib);
    }
    cmd.arg("-o").arg(out.join(fw.file));
    step(&format!("link {} (rust-lld, Mach-O)", fw.file), &mut cmd)
}

fn read_exports(fw: &ExtraFramework) -> Result<BTreeSet<String>> {
    let p = root().join(CRATE_DIR).join("exports").join(fw.exports_file);
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

fn sdk_names(fw: &ExtraFramework) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for file in fw.sdk_json {
        let p = root().join("coverage/macos/api").join(file);
        if !p.is_file() {
            continue;
        }
        let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
        for sym in v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e.get("symbol").and_then(|s| s.as_str()))
        {
            // Some JSON files (e.g. libcups.2.dylib.json) keep a leading `_`.
            names.insert(sym.strip_prefix('_').unwrap_or(sym).to_string());
        }
    }
    Ok(names)
}

fn map_name(symbol: &str) -> String {
    let s = symbol.strip_prefix('_').unwrap_or(symbol);
    for prefix in ["OBJC_CLASS_$_", "OBJC_METACLASS_$_"] {
        if let Some(name) = s.strip_prefix(prefix) {
            return format!("objc:{name}");
        }
    }
    s.to_string()
}

fn foreign_exports<'a>(listed: &'a BTreeSet<String>, sdk: &BTreeSet<String>) -> Vec<&'a String> {
    if sdk.is_empty() {
        return Vec::new();
    }
    let has_c_sdk = sdk.iter().any(|s| !s.starts_with("objc:") && !s.starts_with("swift:"));
    listed
        .iter()
        .filter(|s| {
            let mapped = map_name(s);
            if !has_c_sdk && !mapped.starts_with("objc:") {
                // e.g. AuthenticationServices.framework.json holds macos-objc-api
                // and macos-swift-interface entries only (no macos-sdk .tbd list).
                false
            } else {
                !sdk.contains(&mapped)
            }
        })
        .collect()
}

fn verify_one(fw: &ExtraFramework, p: &Path) -> Result {
    let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let err = |what: String| format!("{}: {what}", p.display());
    let m = MachO::parse(&bytes).map_err(|e| err(format!("not a Mach-O file: {e:?}")))?;
    let id = m.dylib_id().ok_or_else(|| err("no LC_ID_DYLIB".into()))?;
    if id.name != fw.install {
        return Err(err(format!("install name {}, expected {}", id.name, fw.install)));
    }
    let version = |v: poly_macho::Version| {
        let s = format!("{}.{}.{}", v.major(), v.minor(), v.patch());
        s.trim_end_matches(".0").trim_end_matches(".0").to_string()
    };
    if version(id.current_version) != fw.current || version(id.compatibility_version) != fw.compatibility {
        return Err(err(format!(
            "versions {} / {}, expected {} / {}",
            version(id.current_version),
            version(id.compatibility_version),
            fw.current,
            fw.compatibility
        )));
    }
    let mut allowed = vec!["/usr/lib/libSystem.B.dylib"];
    if fw.needs_cf {
        allowed.push(corefoundation::INSTALL);
    }
    if fw.needs_objc {
        allowed.push("/usr/lib/libobjc.A.dylib");
    }
    for d in m.dylibs() {
        if !allowed.contains(&d.name) {
            return Err(err(format!("loads unexpected dylib {}", d.name)));
        }
    }
    let mut exported = BTreeSet::new();
    if let Some(ex) = m.exports().map_err(|e| err(format!("exports: {e:?}")))? {
        ex.walk(|name, _| {
            exported.insert(String::from_utf8_lossy(name).into_owned());
            std::ops::ControlFlow::Continue(())
        })
        .map_err(|e| err(format!("export trie: {e:?}")))?;
    }
    let listed = read_exports(fw)?;
    if exported != listed {
        let missing: Vec<_> = listed.difference(&exported).collect();
        let extra: Vec<_> = exported.difference(&listed).collect();
        return Err(err(format!("exports differ from the list: missing {missing:?}, extra {extra:?}")));
    }
    let sdk = sdk_names(fw)?;
    let foreign = foreign_exports(&listed, &sdk);
    if !foreign.is_empty() {
        return Err(err(format!("exports names not in SDK {:?}: {foreign:?}", fw.sdk_json)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_frameworks_export_counts_and_sdk_names() {
        let expected = [
            ("avfoundation", 27),
            ("avfaudio", 5),
            ("libcups", 51),
            ("coremidi", 22),
            ("vision", 20),
            ("authenticationservices", 20),
            ("screencapturekit", 13),
            ("gamecontroller", 12),
            ("mediaaccessibility", 11),
            ("mediaplayer", 11),
            ("corebluetooth", 10),
            ("coreml", 9),
            ("corehaptics", 9),
            ("forcefeedback", 9),
            ("iobluetooth", 8),
            ("opendirectory", 9),
            ("accessibility", 3),
            ("corelocation", 3),
        ];
        assert_eq!(FRAMEWORKS.len(), expected.len());
        let mut total = 0;
        for (fw, (feat, count)) in FRAMEWORKS.iter().zip(expected.iter()) {
            assert_eq!(fw.feature, *feat);
            let listed = read_exports(fw).unwrap();
            assert_eq!(listed.len(), *count, "{} export count mismatch", fw.feature);
            total += listed.len();
            let sdk = sdk_names(fw).unwrap();
            let foreign = foreign_exports(&listed, &sdk);
            assert!(foreign.is_empty(), "{}: foreign exports {foreign:?}", fw.feature);
        }
        assert_eq!(total, 252);
    }
}
