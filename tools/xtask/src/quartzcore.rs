//! Poly's own `QuartzCore.framework`: build, link against Poly's `libSystem`,
//! `libobjc`, and `CoreFoundation` via `rust-lld -flavor darwin`, and verify
//! with `poly-macho` against `coverage/macos/api/QuartzCore.framework.json`.

use crate::{Result, cargo, corefoundation, libobjc, libsystem, ntdll, root, step};
use poly_macho::MachO;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

const CRATE: &str = "personalities/xnu/quartzcore";
const TARGET: &str = "x86_64-apple-darwin";
const MIN_MACOS: &str = "13.0";
const RUSTFLAGS: &str = "-Ctarget-cpu=x86-64";
const LINK_FLAGS: &[&str] = &["-flavor", "darwin", "-arch", "x86_64", "-dylib", "-fixup_chains", "-dead_strip"];
/// Install name and versions of QuartzCore.framework.
pub const INSTALL: &str = "/System/Library/Frameworks/QuartzCore.framework/Versions/A/QuartzCore";
const COMPATIBILITY: &str = "1.2";
const CURRENT: &str = "1.11";
const FILE: &str = "QuartzCore";

/// `cargo xtask quartzcore [--out DIR] [--cache-key]`.
pub fn command(args: &[String]) -> Result {
    if args.iter().any(|a| a == "--cache-key") {
        println!("quartzcore-{:016x}", hash_inputs(&root())?);
        return Ok(());
    }
    let dir = ensure()?;
    let p = dir.join(FILE);
    if let Some(out) = args.windows(2).find(|w| w[0] == "--out").map(|w| PathBuf::from(&w[1])) {
        let to = out.join(INSTALL.trim_start_matches('/'));
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::copy(&p, &to).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
    eprintln!("{INSTALL} {size} bytes, {} exports", read_exports()?.len());
    Ok(())
}

/// The framework as a file of a Poly tree: (path without leading `/`, bytes).
pub fn tree_file() -> Result<(String, Vec<u8>)> {
    let p = ensure()?.join(FILE);
    Ok((INSTALL.trim_start_matches('/').to_string(), std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?))
}

static ENSURING: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn ensure() -> Result<PathBuf> {
    let _one = ENSURING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = root();
    let key = hash_inputs(&root)?;
    let cache = ntdll::cache_dir(&root).with_file_name("quartzcore-cache");
    let cached = cache.join(format!("{key:016x}"));
    if cached.join(FILE).is_file() {
        return Ok(cached);
    }
    let started = std::time::Instant::now();
    let work = root.join("target").join("quartzcore");
    let out = work.join("out");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    build(&work, &out)?;
    verify(&out.join(FILE))?;
    std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let tmp = cache.join(format!(".{key:016x}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::copy(out.join(FILE), tmp.join(FILE)).map_err(|e| format!("{FILE}: {e}"))?;
    if std::fs::rename(&tmp, &cached).is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    crate::progress::note(&format!("QuartzCore built in {:.0?}, cached as {}", started.elapsed(), cached.display()));
    Ok(cached)
}

fn inputs(root: &Path) -> Result<Vec<PathBuf>> {
    ntdll::inputs_from(
        root,
        &[CRATE, "crates/poly-appkit", "crates/poly-cg", "crates/poly-iosurface", "crates/poly-ct"],
        &["rust-toolchain.toml", "tools/xtask/src/quartzcore.rs"],
    )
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

fn cargo_for_target(subcommand: &str, target_dir: &Path) -> Result<Command> {
    let vendor = ntdll::vendor_dir()?;
    let mut cmd = cargo();
    cmd.env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_INCREMENTAL", "0")
        .env("RUSTFLAGS", RUSTFLAGS)
        .arg(subcommand)
        .arg("--release")
        .arg("--manifest-path")
        .arg(root().join(CRATE).join("Cargo.toml"))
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

fn write_sysroot(sysroot: &Path) -> Result {
    let _ = std::fs::remove_dir_all(sysroot);
    let write = |rel: &str, bytes: &[u8]| -> Result {
        let to = sysroot.join(rel);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&to, bytes).map_err(|e| format!("{}: {e}", to.display()))
    };
    for (path, bytes) in libsystem::tree_files()? {
        write(&path, &bytes)?;
    }
    let (objc_path, objc_bytes) = libobjc::tree_file()?;
    write(&objc_path, &objc_bytes)?;
    let (cf_path, cf_bytes) = corefoundation::tree_file()?;
    write(&cf_path, &cf_bytes)?;
    Ok(())
}

fn build(work: &Path, out: &Path) -> Result {
    let target_dir = work.join("cargo");
    step("build QuartzCore (Rust)", &mut cargo_for_target("build", &target_dir)?)?;
    let archive = target_dir.join(TARGET).join("release").join("libquartzcore.a");
    let sysroot = work.join("sysroot");
    write_sysroot(&sysroot)?;
    let list = root().join(CRATE).join("exports").join("QuartzCore.txt");
    let mut cmd = Command::new(rust_lld()?);
    cmd.args(LINK_FLAGS)
        .args(["-platform_version", "macos", MIN_MACOS, MIN_MACOS])
        .args(["-install_name", INSTALL])
        .args(["-compatibility_version", COMPATIBILITY, "-current_version", CURRENT])
        .arg("-syslibroot")
        .arg(&sysroot)
        .arg("-force_load")
        .arg(&archive)
        .arg("-exported_symbols_list")
        .arg(&list)
        .arg(sysroot.join("usr/lib/libSystem.B.dylib"))
        .arg(sysroot.join("usr/lib/libobjc.A.dylib"))
        .arg(sysroot.join("System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation"))
        .arg("-o")
        .arg(out.join(FILE));
    step("link QuartzCore (rust-lld, Mach-O)", &mut cmd)
}

/// Clippy of the crate for its Darwin target (`cargo xtask ci lint`).
pub fn lint() -> Result {
    let mut cmd = cargo_for_target("clippy", &root().join("target").join("quartzcore").join("clippy"))?;
    cmd.args(["--", "-D", "warnings"]);
    step("clippy (quartzcore)", &mut cmd)
}

fn read_exports() -> Result<BTreeSet<String>> {
    let p = root().join(CRATE).join("exports").join("QuartzCore.txt");
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

fn sdk_names() -> Result<BTreeSet<String>> {
    let p = root().join("coverage/macos/api/QuartzCore.framework.json");
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e.get("symbol").and_then(|s| s.as_str()).map(str::to_string))
        .collect())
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

fn verify(p: &Path) -> Result {
    let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let err = |what: String| format!("{}: {what}", p.display());
    let m = MachO::parse(&bytes).map_err(|e| err(format!("not a Mach-O file: {e:?}")))?;
    let id = m.dylib_id().ok_or_else(|| err("no LC_ID_DYLIB".into()))?;
    if id.name != INSTALL {
        return Err(err(format!("install name {}, expected {INSTALL}", id.name)));
    }
    let allowed = [
        "/usr/lib/libSystem.B.dylib",
        "/usr/lib/libobjc.A.dylib",
        "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation",
    ];
    for d in m.dylibs() {
        if !allowed.contains(&d.name) {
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
    let listed = read_exports()?;
    if exported != listed {
        let missing: Vec<_> = listed.difference(&exported).collect();
        let extra: Vec<_> = exported.difference(&listed).collect();
        return Err(err(format!("exports differ from the list: missing {missing:?}, not listed {extra:?}")));
    }
    let sdk = sdk_names()?;
    let foreign: Vec<_> = listed.iter().filter(|s| !sdk.contains(&map_name(s))).collect();
    if !foreign.is_empty() {
        return Err(err(format!("exports names not in SDK QuartzCore list: {foreign:?}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quartzcore_export_list_matches_sdk_names() {
        let sdk = sdk_names().unwrap();
        for s in read_exports().unwrap() {
            assert!(sdk.contains(&map_name(&s)), "{s} is not in the SDK's QuartzCore list");
        }
    }

    #[test]
    fn quartzcore_cache_inputs_include_cg_and_iosurface() {
        let root = root();
        let files = inputs(&root).unwrap();
        let has_dir = |prefix: &str| {
            let p = Path::new(prefix);
            files.iter().any(|f| f.starts_with(p))
        };
        assert!(has_dir("crates/poly-cg"), "missing crates/poly-cg in quartzcore cache inputs");
        assert!(has_dir("crates/poly-iosurface"), "missing crates/poly-iosurface in quartzcore cache inputs");
        assert!(has_dir("crates/poly-ct"), "missing crates/poly-ct in quartzcore cache inputs");
        assert!(has_dir("crates/poly-appkit"), "missing crates/poly-appkit in quartzcore cache inputs");
    }
}
