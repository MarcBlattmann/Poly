//! Builder, linker, cache, and `poly-macho` verifier for Poly's media and
//! desktop Carbon-era macOS frameworks: `CoreVideo`, `ApplicationServices`,
//! and `Carbon`.
//!
//! Kept in its own module so parallel framework branches can avoid merge
//! conflicts in `macfw.rs`. Builds all three dylibs for `x86_64-apple-darwin`
//! with `-Zbuild-std`, links them via `rust-lld -flavor darwin`, verifies
//! install names, versions, dependencies, export tries, SDK membership, and
//! full coverage of the 174 Chrome-for-macOS x64 imports listed in
//! `docs/macos/chrome-mac-imports.md`, and caches the resulting dylibs under
//! `target/macfw-media-cache/<hash>/`.

use crate::{Result, cargo, corefoundation, libsystem, macfw, ntdll, root, step};
use poly_macho::MachO;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

const TARGET: &str = "x86_64-apple-darwin";
const MIN_MACOS: &str = "13.0";
const RUSTFLAGS: &str = "-Ctarget-cpu=x86-64";
const LINK_FLAGS: &[&str] = &["-flavor", "darwin", "-arch", "x86_64", "-dylib", "-fixup_chains", "-dead_strip"];

/// Configuration for one framework built by `macfw_media`.
pub struct MediaFramework {
    pub name: &'static str,
    pub crate_dir: &'static str,
    pub logic_dir: &'static str,
    pub archive: &'static str,
    pub exports_file: &'static str,
    pub file: &'static str,
    pub install: &'static str,
    pub compatibility: &'static str,
    pub current: &'static str,
    pub sdk_json: &'static [&'static str],
    pub needs_iosurface: bool,
}

pub const COREVIDEO: MediaFramework = MediaFramework {
    name: "corevideo",
    crate_dir: "personalities/xnu/corevideo",
    logic_dir: "crates/poly-corevideo",
    archive: "libcorevideo.a",
    exports_file: "CoreVideo.txt",
    file: "CoreVideo",
    install: "/System/Library/Frameworks/CoreVideo.framework/Versions/A/CoreVideo",
    compatibility: "1.2",
    current: "1.5",
    sdk_json: &["CoreVideo.framework.json"],
    needs_iosurface: true,
};

pub const APPLICATIONSERVICES: MediaFramework = MediaFramework {
    name: "appservices",
    crate_dir: "personalities/xnu/appservices",
    logic_dir: "crates/poly-appservices",
    archive: "libappservices.a",
    exports_file: "ApplicationServices.txt",
    file: "ApplicationServices",
    install: "/System/Library/Frameworks/ApplicationServices.framework/Versions/A/ApplicationServices",
    compatibility: "1",
    current: "58",
    sdk_json: &[
        "ApplicationServices.framework.json",
        "HIServices.framework.json",
        "PrintCore.framework.json",
        "ColorSync.framework.json",
        "LaunchServices.framework.json",
    ],
    needs_iosurface: false,
};

pub const CARBON: MediaFramework = MediaFramework {
    name: "carbon",
    crate_dir: "personalities/xnu/carbon",
    logic_dir: "crates/poly-carbon",
    archive: "libcarbon.a",
    exports_file: "Carbon.txt",
    file: "Carbon",
    install: "/System/Library/Frameworks/Carbon.framework/Versions/A/Carbon",
    compatibility: "2",
    current: "169",
    sdk_json: &["Carbon.framework.json", "HIToolbox.framework.json", "CarbonCore.framework.json"],
    needs_iosurface: false,
};

pub const ALL: &[&MediaFramework] = &[&COREVIDEO, &APPLICATIONSERVICES, &CARBON];

static ENSURING: Mutex<()> = Mutex::new(());

/// `cargo xtask macfw-media [--out DIR] [--cache-key]`.
pub fn command(args: &[String]) -> Result {
    if args.iter().any(|a| a == "--cache-key") {
        println!("macfw-media-{:016x}", hash_inputs(&root())?);
        return Ok(());
    }
    let dir = ensure()?;
    let out = args.windows(2).find(|w| w[0] == "--out").map(|w| PathBuf::from(&w[1]));
    for fw in ALL {
        let p = dir.join(fw.file);
        if let Some(out_dir) = &out {
            let to = out_dir.join(fw.install.trim_start_matches('/'));
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            std::fs::copy(&p, &to).map_err(|e| format!("{}: {e}", to.display()))?;
        }
        let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        eprintln!("{} {size} bytes, {} exports", fw.install, read_exports(fw)?.len());
    }
    Ok(())
}

/// Build (if needed), verify, and cache all three frameworks under
/// `target/macfw-media-cache/<hash>/`.
pub fn ensure() -> Result<PathBuf> {
    let _one = ENSURING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = root();
    let key = hash_inputs(&root)?;
    let cache = ntdll::cache_dir(&root).with_file_name("macfw-media-cache");
    let cached = cache.join(format!("{key:016x}"));
    if ALL.iter().all(|fw| cached.join(fw.file).is_file()) {
        return Ok(cached);
    }

    let started = std::time::Instant::now();
    let work = root.join("target").join("macfw-media");
    let out = work.join("out");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;

    let sysroot = work.join("sysroot");
    write_sysroot(&sysroot)?;

    for fw in ALL {
        let fw_work = work.join(fw.name);
        build_one(fw, &fw_work, &sysroot, &out)?;
        verify_one(fw, &out.join(fw.file))?;
    }

    std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let tmp = cache.join(format!(".{key:016x}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    for fw in ALL {
        std::fs::copy(out.join(fw.file), tmp.join(fw.file)).map_err(|e| format!("{}: {e}", fw.file))?;
    }
    if std::fs::rename(&tmp, &cached).is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    crate::progress::note(&format!(
        "macfw-media (CoreVideo, ApplicationServices, Carbon) built in {:.0?}, cached as {}",
        started.elapsed(),
        cached.display()
    ));
    Ok(cached)
}

/// All three frameworks as `(guest_rel_path, bytes)` entries for `chromemac`.
#[allow(dead_code)]
pub fn tree_files() -> Result<Vec<(String, Vec<u8>)>> {
    let dir = ensure()?;
    let mut files = Vec::with_capacity(ALL.len());
    for fw in ALL {
        let p = dir.join(fw.file);
        let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        files.push((fw.install.trim_start_matches('/').to_string(), bytes));
    }
    Ok(files)
}

fn inputs(root: &Path) -> Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    for fw in ALL {
        dirs.push(fw.crate_dir);
        dirs.push(fw.logic_dir);
    }
    ntdll::inputs_from(root, &dirs, &["rust-toolchain.toml", "tools/xtask/src/macfw_media.rs"])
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

fn cargo_for_target(fw: &MediaFramework, subcommand: &str, target_dir: &Path) -> Result<Command> {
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

fn write_sysroot(sysroot: &Path) -> Result {
    let _ = std::fs::remove_dir_all(sysroot);
    for (path, bytes) in libsystem::tree_files()? {
        write_sysroot_file(sysroot, &path, &bytes)?;
    }
    let (cf_path, cf_bytes) = corefoundation::tree_file()?;
    write_sysroot_file(sysroot, &cf_path, &cf_bytes)?;
    let ios_dir = macfw::ensure(&macfw::IOSURFACE)?;
    let ios_bytes = std::fs::read(ios_dir.join(macfw::IOSURFACE.file)).map_err(|e| format!("IOSurface: {e}"))?;
    write_sysroot_file(sysroot, macfw::IOSURFACE.install, &ios_bytes)?;
    Ok(())
}

fn build_one(fw: &MediaFramework, work: &Path, sysroot: &Path, out: &Path) -> Result {
    let _ = work;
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
        .arg(sysroot.join("usr/lib/libSystem.B.dylib"))
        .arg(sysroot.join(corefoundation::INSTALL.trim_start_matches('/')));
    if fw.needs_iosurface {
        cmd.arg(sysroot.join(macfw::IOSURFACE.install.trim_start_matches('/')));
    }
    cmd.arg("-o").arg(out.join(fw.file));
    step(&format!("link {} (rust-lld, Mach-O)", fw.file), &mut cmd)
}

fn read_exports(fw: &MediaFramework) -> Result<BTreeSet<String>> {
    let p = root().join(fw.crate_dir).join("exports").join(fw.exports_file);
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

fn sdk_names(fw: &MediaFramework) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for file in fw.sdk_json {
        let p = root().join("coverage/macos/api").join(file);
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

fn verify_one(fw: &MediaFramework, p: &Path) -> Result {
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
    let allowed: &[&str] = if fw.needs_iosurface {
        &["/usr/lib/libSystem.B.dylib", corefoundation::INSTALL, macfw::IOSURFACE.install]
    } else {
        &["/usr/lib/libSystem.B.dylib", corefoundation::INSTALL]
    };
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
    let foreign: Vec<_> = listed.iter().filter(|s| !sdk.contains(s.strip_prefix('_').unwrap_or(s))).collect();
    if !foreign.is_empty() {
        return Err(err(format!("exports names not in SDK {:?}: {foreign:?}", fw.sdk_json)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_framework_exports_are_real_sdk_names() {
        for fw in ALL {
            let sdk = sdk_names(fw).unwrap();
            let listed = read_exports(fw).unwrap();
            assert!(!listed.is_empty(), "{} exports empty", fw.name);
            let foreign: Vec<_> = listed.iter().filter(|s| !sdk.contains(s.strip_prefix('_').unwrap_or(s))).collect();
            assert!(foreign.is_empty(), "{}: foreign exports {foreign:?}", fw.name);
        }
    }

    #[test]
    fn media_frameworks_cover_all_chrome_x64_imports() {
        let md_path = root().join(crate::chromemac::IMPORTS_DOC);
        let md = std::fs::read_to_string(&md_path).unwrap();
        let specs = crate::chromemac::parse_imports_doc(&md).unwrap();
        let expected_counts = [(&COREVIDEO, 76usize), (&APPLICATIONSERVICES, 73usize), (&CARBON, 25usize)];
        for (fw, count) in expected_counts {
            let spec = specs.get(fw.install).unwrap_or_else(|| panic!("missing {} in imports doc", fw.install));
            assert_eq!(spec.symbols.len(), count, "{} Chrome import count changed", fw.name);
            let listed = read_exports(fw).unwrap();
            let missing: Vec<_> = spec.symbols.difference(&listed).collect();
            assert!(missing.is_empty(), "{}: missing Chrome imports {missing:?}", fw.name);
        }
    }
}
