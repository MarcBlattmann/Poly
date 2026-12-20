//! Shared builder, verifier and linter for Poly's macOS framework dylibs
//! built on top of `libSystem.B.dylib` and `CoreFoundation.framework`
//! (`IOKit`, `Security`, `SystemConfiguration`, `CoreServices`).
//!
//! Each framework crate lives under `personalities/xnu/<dir>` as a standalone
//! `no_std` + `alloc` staticlib workspace built for `x86_64-apple-darwin` with
//! `-Zbuild-std` and linked into a Mach-O dylib by `rust-lld -flavor darwin`.
//! No Apple tool, SDK or library takes part.

use crate::{Result, cargo, corefoundation, libsystem, ntdll, root, step};
use poly_macho::MachO;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

const TARGET: &str = "x86_64-apple-darwin";
const MIN_MACOS: &str = "13.0";
const RUSTFLAGS: &str = "-Ctarget-cpu=x86-64";
const LINK_FLAGS: &[&str] = &["-flavor", "darwin", "-arch", "x86_64", "-dylib", "-fixup_chains", "-dead_strip"];

/// Static metadata describing one framework dylib.
pub struct Spec {
    /// Subcommand / cache / build directory name (e.g. `"iokit"`).
    pub name: &'static str,
    /// Standalone crate path relative to the repo root.
    pub crate_dir: &'static str,
    /// Static archive filename produced by Cargo (e.g. `"libiokit.a"`).
    pub archive: &'static str,
    /// Export list path relative to the repo root.
    pub exports: &'static str,
    /// Mach-O install name (`LC_ID_DYLIB`).
    pub install_name: &'static str,
    /// Compatibility version string for `-compatibility_version`.
    pub compatibility: &'static str,
    /// Current version string for `-current_version`.
    pub current: &'static str,
    /// Output binary filename inside its framework bundle.
    pub file: &'static str,
    /// `coverage/macos/api/*.json` files that may contain the exported names.
    pub sdk_json: &'static [&'static str],
    /// Whether the framework links against Poly's `CoreFoundation.framework`.
    pub links_cf: bool,
}

pub const IOKIT: Spec = Spec {
    name: "iokit",
    crate_dir: "personalities/xnu/iokit",
    archive: "libiokit.a",
    exports: "personalities/xnu/iokit/exports/IOKit.txt",
    install_name: "/System/Library/Frameworks/IOKit.framework/Versions/A/IOKit",
    compatibility: "1",
    current: "275",
    file: "IOKit",
    sdk_json: &["coverage/macos/api/IOKit.framework.json"],
    links_cf: true,
};

pub const SECURITY: Spec = Spec {
    name: "security",
    crate_dir: "personalities/xnu/security",
    archive: "libsecurity.a",
    exports: "personalities/xnu/security/exports/Security.txt",
    install_name: "/System/Library/Frameworks/Security.framework/Versions/A/Security",
    compatibility: "1",
    current: "61439",
    file: "Security",
    sdk_json: &["coverage/macos/api/Security.framework.json"],
    links_cf: true,
};

pub const SYSTEMCONFIGURATION: Spec = Spec {
    name: "systemconfiguration",
    crate_dir: "personalities/xnu/systemconfiguration",
    archive: "libsystemconfiguration.a",
    exports: "personalities/xnu/systemconfiguration/exports/SystemConfiguration.txt",
    install_name: "/System/Library/Frameworks/SystemConfiguration.framework/Versions/A/SystemConfiguration",
    compatibility: "1",
    current: "1351",
    file: "SystemConfiguration",
    sdk_json: &["coverage/macos/api/SystemConfiguration.framework.json"],
    links_cf: true,
};

pub const CORESERVICES: Spec = Spec {
    name: "coreservices",
    crate_dir: "personalities/xnu/coreservices",
    archive: "libcoreservices.a",
    exports: "personalities/xnu/coreservices/exports/CoreServices.txt",
    install_name: "/System/Library/Frameworks/CoreServices.framework/Versions/A/CoreServices",
    compatibility: "1",
    current: "1226",
    file: "CoreServices",
    sdk_json: &[
        "coverage/macos/api/AE.framework.json",
        "coverage/macos/api/CarbonCore.framework.json",
        "coverage/macos/api/FSEvents.framework.json",
        "coverage/macos/api/HIToolbox.framework.json",
        "coverage/macos/api/LaunchServices.framework.json",
        "coverage/macos/api/Metadata.framework.json",
        "coverage/macos/api/SharedFileList.framework.json",
        "coverage/macos/api/libsystem_coreservices.dylib.json",
        "coverage/macos/api/libSystem.B.dylib.json",
    ],
    links_cf: true,
};

/// `cargo xtask <framework> [--out DIR] [--cache-key]`.
pub fn command(spec: &Spec, args: &[String]) -> Result {
    if args.iter().any(|a| a == "--cache-key") {
        println!("{}-{:016x}", spec.name, hash_inputs(spec, &root())?);
        return Ok(());
    }
    let dir = ensure(spec)?;
    let p = dir.join(spec.file);
    if let Some(out) = args.windows(2).find(|w| w[0] == "--out").map(|w| PathBuf::from(&w[1])) {
        let to = out.join(spec.install_name.trim_start_matches('/'));
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::copy(&p, &to).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
    eprintln!("{} {size} bytes, {} exports", spec.install_name, read_exports(spec)?.len());
    Ok(())
}

/// Build (if needed), verify and cache the framework, returning its cache directory.
pub fn ensure(spec: &Spec) -> Result<PathBuf> {
    let root = root();
    let key = hash_inputs(spec, &root)?;
    let cache = ntdll::cache_dir(&root).with_file_name(format!("{}-cache", spec.name));
    let cached = cache.join(format!("{key:016x}"));
    if cached.join(spec.file).is_file() {
        return Ok(cached);
    }
    let started = std::time::Instant::now();
    let work = root.join("target").join(spec.name);
    let out = work.join("out");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    build(spec, &work, &out)?;
    verify(spec, &out.join(spec.file))?;
    std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let tmp = cache.join(format!(".{key:016x}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::copy(out.join(spec.file), tmp.join(spec.file)).map_err(|e| format!("{}: {e}", spec.file))?;
    if std::fs::rename(&tmp, &cached).is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    crate::progress::note(&format!("{} built in {:.0?}, cached as {}", spec.file, started.elapsed(), cached.display()));
    Ok(cached)
}

/// Clippy of a framework crate for `x86_64-apple-darwin`.
pub fn lint(spec: &Spec) -> Result {
    let mut cmd = cargo_for_target(spec, "clippy", &root().join("target").join(spec.name).join("clippy"))?;
    cmd.args(["--", "-D", "warnings"]);
    step(&format!("clippy ({})", spec.name), &mut cmd)
}

fn inputs(spec: &Spec, root: &Path) -> Result<Vec<PathBuf>> {
    ntdll::inputs_from(root, &[spec.crate_dir], &["rust-toolchain.toml", "tools/xtask/src/macfw.rs"])
}

fn hash_inputs(spec: &Spec, root: &Path) -> Result<u64> {
    let extra =
        format!("{RUSTFLAGS} {} {} {} {}", LINK_FLAGS.join(" "), spec.install_name, spec.compatibility, spec.current);
    ntdll::hash_files(root, &extra, &inputs(spec, root)?)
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

fn cargo_for_target(spec: &Spec, subcommand: &str, target_dir: &Path) -> Result<Command> {
    let vendor = ntdll::vendor_dir()?;
    let mut cmd = cargo();
    cmd.env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_INCREMENTAL", "0")
        .env("RUSTFLAGS", RUSTFLAGS)
        .arg(subcommand)
        .arg("--release")
        .arg("--manifest-path")
        .arg(root().join(spec.crate_dir).join("Cargo.toml"))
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

fn build(spec: &Spec, work: &Path, out: &Path) -> Result {
    let target_dir = work.join("cargo");
    step(&format!("build {} (Rust)", spec.file), &mut cargo_for_target(spec, "build", &target_dir)?)?;
    let archive = target_dir.join(TARGET).join("release").join(spec.archive);
    let sysroot = work.join("sysroot");
    let _ = std::fs::remove_dir_all(&sysroot);
    for (path, bytes) in libsystem::tree_files()? {
        let to = sysroot.join(&path);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&to, bytes).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    if spec.links_cf {
        let (cf_path, cf_bytes) = corefoundation::tree_file()?;
        let to = sysroot.join(&cf_path);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&to, cf_bytes).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    let list = root().join(spec.exports);
    let mut cmd = Command::new(rust_lld()?);
    cmd.args(LINK_FLAGS)
        .args(["-platform_version", "macos", MIN_MACOS, MIN_MACOS])
        .args(["-install_name", spec.install_name])
        .args(["-compatibility_version", spec.compatibility, "-current_version", spec.current])
        .arg("-syslibroot")
        .arg(&sysroot)
        .arg("-force_load")
        .arg(&archive)
        .arg("-exported_symbols_list")
        .arg(&list)
        .arg(sysroot.join("usr/lib/libSystem.B.dylib"));
    if spec.links_cf {
        cmd.arg(sysroot.join(corefoundation::INSTALL.trim_start_matches('/')));
    }
    cmd.arg("-o").arg(out.join(spec.file));
    step(&format!("link {} (rust-lld, Mach-O)", spec.file), &mut cmd)
}

fn read_exports(spec: &Spec) -> Result<BTreeSet<String>> {
    let p = root().join(spec.exports);
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

fn sdk_names(spec: &Spec) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for rel in spec.sdk_json {
        let p = root().join(rel);
        if !p.is_file() {
            continue;
        }
        let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
        for sym in v.as_array().into_iter().flatten().filter_map(|e| e.get("symbol").and_then(|s| s.as_str())) {
            out.insert(sym.to_string());
        }
    }
    Ok(out)
}

fn verify(spec: &Spec, p: &Path) -> Result {
    let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let err = |what: String| format!("{}: {what}", p.display());
    let m = MachO::parse(&bytes).map_err(|e| err(format!("not a Mach-O file: {e:?}")))?;
    let id = m.dylib_id().ok_or_else(|| err("no LC_ID_DYLIB".into()))?;
    if id.name != spec.install_name {
        return Err(err(format!("install name {}, expected {}", id.name, spec.install_name)));
    }
    let version = |v: poly_macho::Version| {
        let s = format!("{}.{}.{}", v.major(), v.minor(), v.patch());
        s.trim_end_matches(".0").trim_end_matches(".0").to_string()
    };
    if version(id.current_version) != spec.current || version(id.compatibility_version) != spec.compatibility {
        return Err(err(format!(
            "versions {} / {}, expected {} / {}",
            version(id.current_version),
            version(id.compatibility_version),
            spec.current,
            spec.compatibility
        )));
    }
    for d in m.dylibs() {
        let allowed = d.name == "/usr/lib/libSystem.B.dylib" || (spec.links_cf && d.name == corefoundation::INSTALL);
        if !allowed {
            return Err(err(format!("loads unexpected dependency {}", d.name)));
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
    let listed = read_exports(spec)?;
    if exported != listed {
        let missing: Vec<_> = listed.difference(&exported).collect();
        let extra: Vec<_> = exported.difference(&listed).collect();
        return Err(err(format!("exports differ from the list: missing {missing:?}, not listed {extra:?}")));
    }
    let sdk = sdk_names(spec)?;
    let foreign: Vec<_> = listed.iter().filter(|s| !sdk.contains(s.strip_prefix('_').unwrap_or(s))).collect();
    if !foreign.is_empty() {
        return Err(err(format!("exports names the SDK's {} does not: {foreign:?}", spec.file)));
    }
    Ok(())
}
