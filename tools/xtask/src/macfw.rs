//! Shared builder, linker, cache, and `poly-macho` verifier for Poly's own
//! macOS framework dylibs (`IOSurface`, `CoreGraphics`, `CoreText`, `IOKit`,
//! `Security`, `SystemConfiguration`, `CoreServices`), following the exact
//! build model of `corefoundation.rs` (ADR 0260):
//!
//! 1. Build the `no_std` + `alloc` crate in `personalities/xnu/<dir>` for
//!    `x86_64-apple-darwin` with `-Zbuild-std=core,compiler_builtins,alloc`.
//! 2. Populate a minimal sysroot with Poly's `libSystem` dylibs and any
//!    prerequisite Poly frameworks (`CoreFoundation`, `CoreGraphics`).
//! 3. Link with the toolchain's `rust-lld -flavor darwin` using the SDK's
//!    install name, compatibility/current versions, and export list.
//! 4. Read the linked Mach-O back with `poly-macho` and verify: install name,
//!    versions, dependencies (only allowed Poly dylibs), exact export set,
//!    and that every exported name exists in `coverage/macos/api/<json>`.

use crate::{Result, cargo, corefoundation, libsystem, ntdll, root, step};
use poly_macho::MachO;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

const TARGET: &str = "x86_64-apple-darwin";
const MIN_MACOS: &str = "13.0";
const RUSTFLAGS: &str = "-Ctarget-cpu=x86-64";
const LINK_FLAGS: &[&str] = &["-flavor", "darwin", "-arch", "x86_64", "-dylib", "-fixup_chains", "-dead_strip"];

/// Configuration for one Poly-built macOS framework dylib.
pub struct Framework {
    /// Short CLI / cache name (`"iosurface"`, `"coregraphics"`, `"coretext"`, ...).
    pub name: &'static str,
    /// Path to the standalone Cargo workspace relative to repo root.
    pub crate_dir: &'static str,
    /// Static archive filename produced by Cargo (`"libiosurface.a"`).
    pub archive: &'static str,
    /// Export list filename under `<crate_dir>/exports/`.
    pub exports_file: &'static str,
    /// Output Mach-O filename (`"IOSurface"`).
    pub file: &'static str,
    /// Install name (`"/System/Library/Frameworks/..."`).
    pub install: &'static str,
    pub compatibility: &'static str,
    pub current: &'static str,
    /// SDK API map JSON filenames under `coverage/macos/api/`.
    pub sdk_json: &'static [&'static str],
    /// Prerequisite Poly frameworks linked directly (`coretext` needs `CoreGraphics`).
    pub needs_cg: bool,
}

pub const IOSURFACE: Framework = Framework {
    name: "iosurface",
    crate_dir: "personalities/xnu/iosurface",
    archive: "libiosurface.a",
    exports_file: "IOSurface.txt",
    file: "IOSurface",
    install: "/System/Library/Frameworks/IOSurface.framework/Versions/A/IOSurface",
    compatibility: "1",
    current: "1",
    sdk_json: &["IOSurface.framework.json"],
    needs_cg: false,
};

pub const COREGRAPHICS: Framework = Framework {
    name: "coregraphics",
    crate_dir: "personalities/xnu/coregraphics",
    archive: "libcoregraphics.a",
    exports_file: "CoreGraphics.txt",
    file: "CoreGraphics",
    install: "/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics",
    compatibility: "64",
    current: "1690",
    sdk_json: &["CoreGraphics.framework.json"],
    needs_cg: false,
};

pub const CORETEXT: Framework = Framework {
    name: "coretext",
    crate_dir: "personalities/xnu/coretext",
    archive: "libcoretext.a",
    exports_file: "CoreText.txt",
    file: "CoreText",
    install: "/System/Library/Frameworks/CoreText.framework/Versions/A/CoreText",
    compatibility: "1",
    current: "1",
    sdk_json: &["CoreText.framework.json"],
    needs_cg: true,
};

pub const IOKIT: Framework = Framework {
    name: "iokit",
    crate_dir: "personalities/xnu/iokit",
    archive: "libiokit.a",
    exports_file: "IOKit.txt",
    file: "IOKit",
    install: "/System/Library/Frameworks/IOKit.framework/Versions/A/IOKit",
    compatibility: "1",
    current: "275",
    sdk_json: &["IOKit.framework.json"],
    needs_cg: false,
};

pub const SECURITY: Framework = Framework {
    name: "security",
    crate_dir: "personalities/xnu/security",
    archive: "libsecurity.a",
    exports_file: "Security.txt",
    file: "Security",
    install: "/System/Library/Frameworks/Security.framework/Versions/A/Security",
    compatibility: "1",
    current: "61439",
    sdk_json: &["Security.framework.json"],
    needs_cg: false,
};

pub const SYSTEMCONFIGURATION: Framework = Framework {
    name: "systemconfiguration",
    crate_dir: "personalities/xnu/systemconfiguration",
    archive: "libsystemconfiguration.a",
    exports_file: "SystemConfiguration.txt",
    file: "SystemConfiguration",
    install: "/System/Library/Frameworks/SystemConfiguration.framework/Versions/A/SystemConfiguration",
    compatibility: "1",
    current: "1351",
    sdk_json: &["SystemConfiguration.framework.json"],
    needs_cg: false,
};

pub const CORESERVICES: Framework = Framework {
    name: "coreservices",
    crate_dir: "personalities/xnu/coreservices",
    archive: "libcoreservices.a",
    exports_file: "CoreServices.txt",
    file: "CoreServices",
    install: "/System/Library/Frameworks/CoreServices.framework/Versions/A/CoreServices",
    compatibility: "1",
    current: "1226",
    sdk_json: &[
        "AE.framework.json",
        "CarbonCore.framework.json",
        "FSEvents.framework.json",
        "HIToolbox.framework.json",
        "LaunchServices.framework.json",
        "Metadata.framework.json",
        "SharedFileList.framework.json",
        "libsystem_coreservices.dylib.json",
        "libSystem.B.dylib.json",
    ],
    needs_cg: false,
};

static IOSURFACE_LOCK: Mutex<()> = Mutex::new(());
static CG_LOCK: Mutex<()> = Mutex::new(());
static CT_LOCK: Mutex<()> = Mutex::new(());
static IOKIT_LOCK: Mutex<()> = Mutex::new(());
static SECURITY_LOCK: Mutex<()> = Mutex::new(());
static SYSCONFIG_LOCK: Mutex<()> = Mutex::new(());
static CORESERVICES_LOCK: Mutex<()> = Mutex::new(());

fn lock_for(fw: &Framework) -> &'static Mutex<()> {
    match fw.name {
        "iosurface" => &IOSURFACE_LOCK,
        "coregraphics" => &CG_LOCK,
        "coretext" => &CT_LOCK,
        "iokit" => &IOKIT_LOCK,
        "security" => &SECURITY_LOCK,
        "systemconfiguration" => &SYSCONFIG_LOCK,
        _ => &CORESERVICES_LOCK,
    }
}

/// `cargo xtask <framework> [--out DIR] [--cache-key]`.
pub fn command(fw: &Framework, args: &[String]) -> Result {
    if args.iter().any(|a| a == "--cache-key") {
        println!("{}-{:016x}", fw.name, hash_inputs(fw, &root())?);
        return Ok(());
    }
    let dir = ensure(fw)?;
    let p = dir.join(fw.file);
    if let Some(out) = args.windows(2).find(|w| w[0] == "--out").map(|w| PathBuf::from(&w[1])) {
        let to = out.join(fw.install.trim_start_matches('/'));
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::copy(&p, &to).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
    eprintln!("{} {size} bytes, {} exports", fw.install, read_exports(fw)?.len());
    Ok(())
}

/// The framework as a file of a Poly tree: `(path without leading '/', bytes)`.
pub fn tree_file(fw: &Framework) -> Result<(String, Vec<u8>)> {
    let p = ensure(fw)?.join(fw.file);
    Ok((
        fw.install.trim_start_matches('/').to_string(),
        std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?,
    ))
}

/// Build (if needed), verify and cache the framework, returning its cache directory.
pub fn ensure(fw: &Framework) -> Result<PathBuf> {
    let _one = lock_for(fw).lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = root();
    let key = hash_inputs(fw, &root)?;
    let cache = ntdll::cache_dir(&root).with_file_name(format!("{}-cache", fw.name));
    let cached = cache.join(format!("{key:016x}"));
    if cached.join(fw.file).is_file() {
        return Ok(cached);
    }
    let started = std::time::Instant::now();
    let work = root.join("target").join(fw.name);
    let out = work.join("out");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    build(fw, &work, &out)?;
    verify(fw, &out.join(fw.file))?;
    std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let tmp = cache.join(format!(".{key:016x}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::copy(out.join(fw.file), tmp.join(fw.file)).map_err(|e| format!("{}: {e}", fw.file))?;
    if std::fs::rename(&tmp, &cached).is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    crate::progress::note(&format!("{} built in {:.0?}, cached as {}", fw.file, started.elapsed(), cached.display()));
    Ok(cached)
}

/// Clippy of `fw`'s crate for `x86_64-apple-darwin` (`cargo xtask ci lint`).
pub fn lint(fw: &Framework) -> Result {
    let mut cmd = cargo_for_target(fw, "clippy", &root().join("target").join(fw.name).join("clippy"))?;
    cmd.args(["--", "-D", "warnings"]);
    step(&format!("clippy ({})", fw.name), &mut cmd)
}

fn inputs(fw: &Framework, root: &Path) -> Result<Vec<PathBuf>> {
    ntdll::inputs_from(root, &[fw.crate_dir], &["rust-toolchain.toml", "tools/xtask/src/macfw.rs"])
}

fn hash_inputs(fw: &Framework, root: &Path) -> Result<u64> {
    ntdll::hash_files(root, &format!("{RUSTFLAGS} {}", LINK_FLAGS.join(" ")), &inputs(fw, root)?)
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

fn cargo_for_target(fw: &Framework, subcommand: &str, target_dir: &Path) -> Result<Command> {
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

/// Shared Cargo `--target-dir` for `-Zbuild-std=core,compiler_builtins,alloc`
/// across all `x86_64-apple-darwin` macOS framework builders so `core`/`alloc`
/// compile once instead of once per framework.
pub fn shared_cargo_target_dir() -> PathBuf {
    let base = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| root().join("target"));
    base.join("macfw-std-cargo")
}

fn build(fw: &Framework, work: &Path, out: &Path) -> Result {
    let target_dir = shared_cargo_target_dir();
    step(&format!("build {} (Rust)", fw.file), &mut cargo_for_target(fw, "build", &target_dir)?)?;
    let archive = target_dir.join(TARGET).join("release").join(fw.archive);

    let sysroot = work.join("sysroot");
    let _ = std::fs::remove_dir_all(&sysroot);
    for (path, bytes) in libsystem::tree_files()? {
        write_sysroot_file(&sysroot, &path, &bytes)?;
    }
    let (cf_path, cf_bytes) = corefoundation::tree_file()?;
    let cf_lib = write_sysroot_file(&sysroot, &cf_path, &cf_bytes)?;
    let cg_lib = if fw.needs_cg {
        let dir = ensure(&COREGRAPHICS)?;
        let bytes = std::fs::read(dir.join(COREGRAPHICS.file)).map_err(|e| format!("CoreGraphics: {e}"))?;
        Some(write_sysroot_file(&sysroot, COREGRAPHICS.install, &bytes)?)
    } else {
        None
    };

    let list = root().join(fw.crate_dir).join("exports").join(fw.exports_file);
    let mut cmd = Command::new(rust_lld()?);
    cmd.args(LINK_FLAGS)
        .args(["-platform_version", "macos", MIN_MACOS, MIN_MACOS])
        .args(["-install_name", fw.install])
        .args(["-compatibility_version", fw.compatibility, "-current_version", fw.current])
        .arg("-syslibroot")
        .arg(&sysroot)
        .arg("-force_load")
        .arg(&archive)
        .arg("-exported_symbols_list")
        .arg(&list)
        .arg(sysroot.join("usr/lib/libSystem.B.dylib"))
        .arg(&cf_lib);
    if let Some(cg) = &cg_lib {
        cmd.arg(cg);
    }
    cmd.arg("-o").arg(out.join(fw.file));
    step(&format!("link {} (rust-lld, Mach-O)", fw.file), &mut cmd)
}

fn read_exports(fw: &Framework) -> Result<BTreeSet<String>> {
    let p = root().join(fw.crate_dir).join("exports").join(fw.exports_file);
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

fn sdk_names(fw: &Framework) -> Result<BTreeSet<String>> {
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

fn verify(fw: &Framework, p: &Path) -> Result {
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
    let allowed: &[&str] = if fw.needs_cg {
        &["/usr/lib/libSystem.B.dylib", corefoundation::INSTALL, COREGRAPHICS.install]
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
    fn all_framework_exports_are_real_sdk_names() {
        for fw in [&IOSURFACE, &COREGRAPHICS, &CORETEXT, &IOKIT, &SECURITY, &SYSTEMCONFIGURATION, &CORESERVICES] {
            let sdk = sdk_names(fw).unwrap();
            let listed = read_exports(fw).unwrap();
            assert!(!listed.is_empty(), "{} exports empty", fw.name);
            let foreign: Vec<_> = listed.iter().filter(|s| !sdk.contains(s.strip_prefix('_').unwrap_or(s))).collect();
            assert!(foreign.is_empty(), "{}: foreign exports {foreign:?}", fw.name);
        }
    }
}
