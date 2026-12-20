//! Poly's own `Foundation.framework`: build, link, verify, and the boot test
//! that runs an Objective-C/Foundation smoke test program with Poly's
//! `libSystem`, `libobjc`, `CoreFoundation`, and `Foundation`.

use crate::initramfs::{self, Tree};
use crate::programs::run_as_init;
use crate::symbols::Symbols;
use crate::{Result, cargo, corefoundation, libobjc, libsystem, ntdll, root, step};
use poly_macho::{DylibKind, MachO};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

const CRATE: &str = "personalities/xnu/foundation";
const TARGET: &str = "x86_64-apple-darwin";
const MIN_MACOS: &str = "13.0";
const RUSTFLAGS: &str = "-Ctarget-cpu=x86-64";
const LINK_FLAGS: &[&str] = &["-flavor", "darwin", "-arch", "x86_64", "-dylib", "-fixup_chains", "-dead_strip"];

/// Install name and versions matching the macOS SDK's `Foundation.tbd`.
pub const INSTALL: &str = "/System/Library/Frameworks/Foundation.framework/Versions/C/Foundation";
const COMPATIBILITY: &str = "300";
const CURRENT: &str = "3500";
const FILE: &str = "Foundation";

/// `cargo xtask foundation [--out DIR] [--cache-key]`.
pub fn command(args: &[String]) -> Result {
    if args.iter().any(|a| a == "--cache-key") {
        let sys = libsystem::ensure()?;
        let objc = libobjc::ensure()?;
        let cf = corefoundation::ensure()?;
        println!("foundation-{:016x}", hash_inputs(&root(), &sys, &objc, &cf)?);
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
    if args.iter().any(|a| a == "--smoke") {
        let bin = build_smoke_test()?;
        eprintln!("foundation-smoke (x86_64 Mach-O): {} bytes", bin.len());
    }
    Ok(())
}

/// The framework as a file of a Poly tree: `(path without leading '/', bytes)`.
pub fn tree_file() -> Result<(String, Vec<u8>)> {
    let p = ensure()?.join(FILE);
    Ok((INSTALL.trim_start_matches('/').to_string(), std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?))
}

static ENSURING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The directory with the up-to-date framework: from the cache, or built,
/// verified and cached.
pub fn ensure() -> Result<PathBuf> {
    let _one = ENSURING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = root();
    let sys = libsystem::ensure()?;
    let objc = libobjc::ensure()?;
    let cf = corefoundation::ensure()?;
    let key = hash_inputs(&root, &sys, &objc, &cf)?;
    let cache = ntdll::cache_dir(&root).with_file_name("foundation-cache");
    let cached = cache.join(format!("{key:016x}"));
    if cached.join(FILE).is_file() {
        return Ok(cached);
    }
    let started = std::time::Instant::now();
    let work = root.join("target").join("foundation");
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
    crate::progress::note(&format!("Foundation built in {:.0?}, cached as {}", started.elapsed(), cached.display()));
    Ok(cached)
}

fn inputs(root: &Path) -> Result<Vec<PathBuf>> {
    ntdll::inputs_from(root, &[CRATE], &["rust-toolchain.toml", "tools/xtask/src/foundation.rs"])
}

fn hash_inputs(root: &Path, sys: &Path, objc: &Path, cf: &Path) -> Result<u64> {
    let extra = format!(
        "{RUSTFLAGS} {} {} {} {}",
        LINK_FLAGS.join(" "),
        sys.file_name().unwrap_or_default().to_string_lossy(),
        objc.file_name().unwrap_or_default().to_string_lossy(),
        cf.file_name().unwrap_or_default().to_string_lossy(),
    );
    ntdll::hash_files(root, &extra, &inputs(root)?)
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
        .arg("--manifest-path")
        .arg(root().join(CRATE).join("Cargo.toml"))
        .args(["-Zbuild-std=core,alloc,compiler_builtins", "--target", TARGET])
        .arg("--target-dir")
        .arg(target_dir)
        .arg("--offline")
        .arg("--config")
        .arg("source.crates-io.replace-with=\"rustsrc\"")
        .arg("--config")
        .arg(format!("source.rustsrc.directory={:?}", vendor.to_string_lossy()));
    Ok(cmd)
}

fn stage_sysroot(sysroot: &Path, include_foundation: bool) -> Result {
    let _ = std::fs::remove_dir_all(sysroot);
    let mut files = libsystem::tree_files()?;
    files.push(libobjc::tree_file()?);
    files.push(corefoundation::tree_file()?);
    if include_foundation {
        files.push(tree_file()?);
    }
    for (path, bytes) in files {
        let to = sysroot.join(&path);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&to, bytes).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    Ok(())
}

fn build(work: &Path, out: &Path) -> Result {
    let target_dir = work.join("cargo");
    let mut cmd = cargo_for_target("build", &target_dir)?;
    cmd.arg("--release");
    step("build Foundation (Rust)", &mut cmd)?;
    let archive = target_dir.join(TARGET).join("release").join("libfoundation.a");
    let sysroot = work.join("sysroot");
    stage_sysroot(&sysroot, false)?;
    let list = root().join(CRATE).join("exports").join("Foundation.txt");
    let mut link = Command::new(rust_lld()?);
    link.args(LINK_FLAGS)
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
        .arg("-reexport_library")
        .arg(sysroot.join(corefoundation::INSTALL.trim_start_matches('/')))
        .arg("-o")
        .arg(out.join(FILE));
    step("link Foundation (rust-lld, Mach-O)", &mut link)
}

/// Clippy of `personalities/xnu/foundation` for its Darwin target (`cargo xtask ci lint`).
pub fn lint() -> Result {
    let mut cmd = cargo_for_target("clippy", &root().join("target").join("foundation").join("clippy"))?;
    cmd.args(["--", "-D", "warnings"]);
    step("clippy (foundation)", &mut cmd)
}

fn read_exports() -> Result<BTreeSet<String>> {
    let p = root().join(CRATE).join("exports").join("Foundation.txt");
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

fn sdk_names() -> Result<BTreeSet<String>> {
    let p = root().join("coverage/macos/api/Foundation.framework.json");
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
    let version = |v: poly_macho::Version| {
        let s = format!("{}.{}.{}", v.major(), v.minor(), v.patch());
        s.trim_end_matches(".0").trim_end_matches(".0").to_string()
    };
    if version(id.current_version) != CURRENT || version(id.compatibility_version) != COMPATIBILITY {
        return Err(err(format!(
            "versions {} / {}, expected {CURRENT} / {COMPATIBILITY}",
            version(id.current_version),
            version(id.compatibility_version)
        )));
    }
    let allowed: BTreeSet<&str> =
        ["/usr/lib/libSystem.B.dylib", "/usr/lib/libobjc.A.dylib", corefoundation::INSTALL].into_iter().collect();
    let mut reexported_cf = false;
    for d in m.dylibs() {
        if !allowed.contains(d.name) {
            return Err(err(format!("loads {}, not in Poly's allowed Foundation dependencies", d.name)));
        }
        if d.name == corefoundation::INSTALL && d.kind == DylibKind::Reexport {
            reexported_cf = true;
        }
    }
    if !reexported_cf {
        return Err(err("Foundation does not re-export CoreFoundation".into()));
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
        return Err(err(format!("exports names the SDK's Foundation does not: {foreign:?}")));
    }
    Ok(())
}

/// Build the pure-Rust x86-64 Mach-O smoke test program against Poly's
/// `libSystem.B.dylib`, `libobjc.A.dylib`, `CoreFoundation`, and `Foundation`.
pub fn build_smoke_test() -> Result<Vec<u8>> {
    let work = root().join("target").join("foundation-smoke");
    let sysroot = work.join("sysroot");
    stage_sysroot(&sysroot, true)?;
    let target_dir = work.join("cargo");
    let vendor = ntdll::vendor_dir()?;
    let mut cmd = cargo();
    cmd.env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_INCREMENTAL", "0")
        .env("RUSTFLAGS", RUSTFLAGS)
        .arg("build")
        .arg("--release")
        .arg("--manifest-path")
        .arg(root().join("tests/macos/foundation/Cargo.toml"))
        .args(["-Zbuild-std=core,compiler_builtins", "--target", TARGET])
        .arg("--target-dir")
        .arg(&target_dir)
        .arg("--offline")
        .arg("--config")
        .arg("source.crates-io.replace-with=\"rustsrc\"")
        .arg("--config")
        .arg(format!("source.rustsrc.directory={:?}", vendor.to_string_lossy()));
    step("build Foundation smoke test (Rust)", &mut cmd)?;
    let archive = target_dir.join(TARGET).join("release").join("libfoundation_smoke.a");
    let bin = work.join("foundation-smoke");
    let mut link = Command::new(rust_lld()?);
    link.args(["-flavor", "darwin", "-arch", "x86_64", "-execute", "-fixup_chains", "-dead_strip"])
        .args(["-platform_version", "macos", MIN_MACOS, MIN_MACOS])
        .args(["-e", "_main"])
        .arg("-syslibroot")
        .arg(&sysroot)
        .arg(&archive)
        .arg(sysroot.join("usr/lib/libSystem.B.dylib"))
        .arg(sysroot.join("usr/lib/libobjc.A.dylib"))
        .arg(sysroot.join(corefoundation::INSTALL.trim_start_matches('/')))
        .arg(sysroot.join(INSTALL.trim_start_matches('/')))
        .arg("-o")
        .arg(&bin);
    step("link foundation-smoke (rust-lld, Mach-O)", &mut link)?;
    let bytes = std::fs::read(&bin).map_err(|e| format!("{}: {e}", bin.display()))?;
    MachO::parse(&bytes).map_err(|e| format!("foundation-smoke: invalid Mach-O: {e:?}"))?;
    Ok(bytes)
}

/// The boot test group `foundation`: runs `/bin/mfoundation` with Poly's
/// `libSystem`, `libobjc`, `CoreFoundation`, and `Foundation`.
pub fn boot_test(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    let bin = build_smoke_test()?;
    let programs: Vec<(&str, &[u8])> = vec![("mfoundation", &bin)];
    let mut tree = Tree::default();
    for (path, bytes) in libsystem::tree_files()? {
        tree.files.push((path, 0o755, bytes));
    }
    let (objc_path, objc) = libobjc::tree_file()?;
    tree.files.push((objc_path, 0o755, objc));
    let (cf_path, cf) = corefoundation::tree_file()?;
    tree.files.push((cf_path, 0o755, cf));
    let (fn_path, fnd) = tree_file()?;
    tree.files.push((fn_path, 0o755, fnd));
    let image =
        initramfs::write(&root(), "poly-foundation-initramfs.cpio", &initramfs::programs_image_with(&programs, &tree))?;
    eprintln!(
        "==> boot test: Foundation.framework smoke test (NSString, NSData, NSArray, NSDictionary, NSBundle, NSFileManager)"
    );
    let b = run_as_init(kernel, syms, &image, "mfoundation", "foundation: done")?;
    if let Some(line) = b.output.lines().find(|l| l.contains("not ok ") || l.contains(" not implemented")) {
        return Err(format!("/bin/mfoundation: {line}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_list_names_only_sdk_symbols() {
        let sdk = sdk_names().unwrap();
        let list = read_exports().unwrap();
        assert!(list.len() >= 50, "expected >= 50 Foundation exports, got {}", list.len());
        for s in &list {
            assert!(sdk.contains(&map_name(s)), "{s} is not in the SDK's Foundation.framework list");
        }
    }

    #[test]
    fn inputs_cover_the_crate_and_its_logic() {
        let files = inputs(&root()).unwrap();
        for want in [
            "personalities/xnu/foundation/src/lib.rs",
            "personalities/xnu/foundation/exports/Foundation.txt",
            "crates/poly-foundation/src/path.rs",
            "rust-toolchain.toml",
        ] {
            assert!(files.iter().any(|f| f == Path::new(want)), "{want} not an input");
        }
    }
}
