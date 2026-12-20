//! Builder, linker, cache, and `poly-macho` verifier for Poly's macOS
//! media, audio, and vector-math frameworks:
//! - `Accelerate` (12 Chrome x64 imports)
//! - `CoreAudio` (19 imports)
//! - `AudioToolbox` (13 imports)
//! - `AudioUnit` (12 imports)
//! - `CoreMedia` (55 imports)
//! - `VideoToolbox` (57 imports)
//!
//! All 6 Mach-O dylibs are cached together under
//! `target/macfw-av-cache/<hash>/`, following the same content-hash model as
//! `corefoundation.rs` and `macfw.rs`. Kept in its own module to avoid merge
//! conflicts with parallel framework branches.

use crate::{Result, cargo, corefoundation, libobjc, libsystem, ntdll, root, step};
use poly_macho::MachO;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

const TARGET: &str = "x86_64-apple-darwin";
const MIN_MACOS: &str = "13.0";
const RUSTFLAGS: &str = "-Ctarget-cpu=x86-64";
const LINK_FLAGS: &[&str] = &["-flavor", "darwin", "-arch", "x86_64", "-dylib", "-fixup_chains", "-dead_strip"];

/// Configuration for one AV/Accelerate framework dylib.
pub struct AvFramework {
    pub name: &'static str,
    pub crate_dir: &'static str,
    pub archive: &'static str,
    pub exports_file: &'static str,
    pub file: &'static str,
    pub install: &'static str,
    pub compatibility: &'static str,
    pub current: &'static str,
    pub sdk_json: &'static [&'static str],
    pub needs_cf: bool,
    pub needs_objc: bool,
}

pub const FRAMEWORKS: &[AvFramework] = &[
    AvFramework {
        name: "accelerate",
        crate_dir: "personalities/xnu/frameworks/accelerate",
        archive: "libaccelerate.a",
        exports_file: "Accelerate.txt",
        file: "Accelerate",
        install: "/System/Library/Frameworks/Accelerate.framework/Versions/A/Accelerate",
        compatibility: "1",
        current: "4",
        sdk_json: &["vecLib.framework.json"],
        needs_cf: false,
        needs_objc: false,
    },
    AvFramework {
        name: "coreaudio",
        crate_dir: "personalities/xnu/frameworks/coreaudio",
        archive: "libcoreaudio.a",
        exports_file: "CoreAudio.txt",
        file: "CoreAudio",
        install: "/System/Library/Frameworks/CoreAudio.framework/Versions/A/CoreAudio",
        compatibility: "1",
        current: "1",
        sdk_json: &["CoreAudio.framework.json"],
        needs_cf: false,
        needs_objc: true,
    },
    AvFramework {
        name: "audiotoolbox",
        crate_dir: "personalities/xnu/frameworks/audiotoolbox",
        archive: "libaudiotoolbox.a",
        exports_file: "AudioToolbox.txt",
        file: "AudioToolbox",
        install: "/System/Library/Frameworks/AudioToolbox.framework/Versions/A/AudioToolbox",
        compatibility: "1",
        current: "1000",
        sdk_json: &["AudioToolbox.framework.json"],
        needs_cf: false,
        needs_objc: false,
    },
    AvFramework {
        name: "audiounit",
        crate_dir: "personalities/xnu/frameworks/audiounit",
        archive: "libaudiounit.a",
        exports_file: "AudioUnit.txt",
        file: "AudioUnit",
        install: "/System/Library/Frameworks/AudioUnit.framework/Versions/A/AudioUnit",
        compatibility: "1",
        current: "1",
        sdk_json: &["AudioUnit.framework.json", "AudioToolbox.framework.json"],
        needs_cf: false,
        needs_objc: false,
    },
    AvFramework {
        name: "coremedia",
        crate_dir: "personalities/xnu/frameworks/coremedia",
        archive: "libcoremedia.a",
        exports_file: "CoreMedia.txt",
        file: "CoreMedia",
        install: "/System/Library/Frameworks/CoreMedia.framework/Versions/A/CoreMedia",
        compatibility: "1",
        current: "1",
        sdk_json: &["CoreMedia.framework.json"],
        needs_cf: true,
        needs_objc: false,
    },
    AvFramework {
        name: "videotoolbox",
        crate_dir: "personalities/xnu/frameworks/videotoolbox",
        archive: "libvideotoolbox.a",
        exports_file: "VideoToolbox.txt",
        file: "VideoToolbox",
        install: "/System/Library/Frameworks/VideoToolbox.framework/Versions/A/VideoToolbox",
        compatibility: "1",
        current: "1",
        sdk_json: &["VideoToolbox.framework.json"],
        needs_cf: true,
        needs_objc: false,
    },
];

static LOCK: Mutex<()> = Mutex::new(());

/// `cargo xtask macfw-av [--out DIR] [--cache-key]`.
pub fn command(args: &[String]) -> Result {
    if args.iter().any(|a| a == "--cache-key") {
        println!("macfw-av-{:016x}", hash_inputs(&root())?);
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
    eprintln!("macfw-av: {} frameworks, {total_exports} total exports cached at {}", FRAMEWORKS.len(), dir.display());
    Ok(())
}

/// All 6 frameworks as `(relative_path_without_leading_slash, bytes)`.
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

/// Build (if needed), verify, and cache all 6 frameworks under
/// `target/macfw-av-cache/<hash>/`.
pub fn ensure() -> Result<PathBuf> {
    let _one = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = root();
    let key = hash_inputs(&root)?;
    let cache = ntdll::cache_dir(&root).with_file_name("macfw-av-cache");
    let cached = cache.join(format!("{key:016x}"));
    if FRAMEWORKS.iter().all(|fw| cached.join(fw.file).is_file()) {
        return Ok(cached);
    }
    let started = std::time::Instant::now();
    let work = root.join("target").join("macfw-av");
    let out = work.join("out");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;

    let sysroot = work.join("sysroot");
    let _ = std::fs::remove_dir_all(&sysroot);
    for (path, bytes) in libsystem::tree_files()? {
        write_sysroot_file(&sysroot, &path, &bytes)?;
    }
    let (cf_path, cf_bytes) = corefoundation::tree_file()?;
    let cf_lib = write_sysroot_file(&sysroot, &cf_path, &cf_bytes)?;
    let (objc_path, objc_bytes) = libobjc::tree_file()?;
    let objc_lib = write_sysroot_file(&sysroot, &objc_path, &objc_bytes)?;

    for fw in FRAMEWORKS {
        build_one(fw, &work, &sysroot, &cf_lib, &objc_lib, &out)?;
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
        "macfw-av ({} frameworks) built in {:.0?}, cached as {}",
        FRAMEWORKS.len(),
        started.elapsed(),
        cached.display()
    ));
    Ok(cached)
}

fn inputs(root: &Path) -> Result<Vec<PathBuf>> {
    let dirs = [
        "crates/poly-accelerate",
        "crates/poly-coreaudio",
        "crates/poly-coremedia",
        "personalities/xnu/frameworks/accelerate",
        "personalities/xnu/frameworks/coreaudio",
        "personalities/xnu/frameworks/audiotoolbox",
        "personalities/xnu/frameworks/audiounit",
        "personalities/xnu/frameworks/coremedia",
        "personalities/xnu/frameworks/videotoolbox",
    ];
    ntdll::inputs_from(root, &dirs, &["rust-toolchain.toml", "tools/xtask/src/macfw_av.rs"])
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

fn cargo_for_target(fw: &AvFramework, subcommand: &str, target_dir: &Path) -> Result<Command> {
    let vendor = ntdll::vendor_dir()?;
    let mut cmd = cargo();
    cmd.env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_INCREMENTAL", "0")
        .env("RUSTFLAGS", RUSTFLAGS)
        .arg(subcommand)
        .arg("--release")
        .arg("--manifest-path")
        .arg(root().join(fw.crate_dir).join("Cargo.toml"))
        .args(["-Zbuild-std=core,compiler_builtins,alloc", "--target", TARGET])
        .arg("--target-dir")
        .arg(target_dir)
        .arg("--offline")
        .arg("--config")
        .arg("source.crates-io.replace-with=\"rustsrc\"")
        .arg("--config")
        .arg(format!("source.rustsrc.directory={:?}", vendor.to_string_lossy()));
    Ok(cmd)
}

fn write_sysroot_file(sysroot: &Path, rel: &str, bytes: &[u8]) -> Result<PathBuf> {
    let to = sysroot.join(rel.trim_start_matches('/'));
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(&to, bytes).map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(to)
}

fn build_one(fw: &AvFramework, work: &Path, sysroot: &Path, cf_lib: &Path, objc_lib: &Path, out: &Path) -> Result {
    let _ = (work, fw.name);
    let target_dir = crate::macfw::shared_cargo_target_dir();
    step(&format!("build {} (Rust)", fw.file), &mut cargo_for_target(fw, "build", &target_dir)?)?;
    let archive = target_dir.join(TARGET).join("release").join(fw.archive);
    let list = root().join(fw.crate_dir).join("exports").join(fw.exports_file);
    let mut cmd = Command::new(rust_lld()?);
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

fn read_exports(fw: &AvFramework) -> Result<BTreeSet<String>> {
    let p = root().join(fw.crate_dir).join("exports").join(fw.exports_file);
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

fn sdk_names(fw: &AvFramework) -> Result<BTreeSet<String>> {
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
            .filter_map(|e| e.get("symbol").and_then(|s| s.as_str()).map(str::to_string))
        {
            names.insert(sym);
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

fn verify_one(fw: &AvFramework, p: &Path) -> Result {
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
    if !sdk.is_empty() {
        let foreign: Vec<_> = listed.iter().filter(|s| !sdk.contains(&map_name(s))).collect();
        if !foreign.is_empty() {
            return Err(err(format!("exports names not in SDK {:?}: {foreign:?}", fw.sdk_json)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn av_frameworks_export_counts_and_sdk_names() {
        let expected = [
            ("accelerate", 12),
            ("coreaudio", 19),
            ("audiotoolbox", 13),
            ("audiounit", 12),
            ("coremedia", 55),
            ("videotoolbox", 57),
        ];
        assert_eq!(FRAMEWORKS.len(), expected.len());
        let mut total = 0;
        for (fw, (name, count)) in FRAMEWORKS.iter().zip(expected.iter()) {
            assert_eq!(fw.name, *name);
            let listed = read_exports(fw).unwrap();
            assert_eq!(listed.len(), *count, "{} export count mismatch", fw.name);
            total += listed.len();
            let sdk = sdk_names(fw).unwrap();
            let foreign: Vec<_> = listed.iter().filter(|s| !sdk.contains(&map_name(s))).collect();
            assert!(foreign.is_empty(), "{}: foreign exports {foreign:?}", fw.name);
        }
        assert_eq!(total, 168);
    }
}
