//! Poly's own `libdispatch.dylib` (Grand Central Dispatch): build, link,
//! verify, and the boot test that runs a dynamically linked Mach-O program
//! with it.
//!
//! Built from `personalities/xnu/libdispatch` (`no_std` + `alloc`, reusable
//! logic in `crates/poly-dispatch`) for `x86_64-apple-darwin` with
//! `-Zbuild-std`, linked by `rust-lld -flavor darwin` against Poly's lower
//! `libSystem` sub-libraries (`libsystem_kernel`, `libsystem_malloc`,
//! `libsystem_pthread`, `libsystem_c`, `libsystem_blocks`), and re-exported
//! by Poly's `libSystem.B.dylib`.

use crate::initramfs::{self, Tree};
use crate::programs::run_as_init;
use crate::symbols::Symbols;
use crate::{Result, cargo, libsystem, ntdll, root, step};
use poly_macho::MachO;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

const CRATE: &str = "personalities/xnu/libdispatch";
const TARGET: &str = "x86_64-apple-darwin";
const MIN_MACOS: &str = "13.0";
const RUSTFLAGS: &str = "-Ctarget-cpu=x86-64";
const LINK_FLAGS: &[&str] = &["-flavor", "darwin", "-arch", "x86_64", "-dylib", "-fixup_chains", "-dead_strip"];

/// Install name and versions matching the macOS SDK's `libdispatch.tbd`.
pub const INSTALL: &str = "/usr/lib/system/libdispatch.dylib";
const COMPATIBILITY: &str = "1";
const CURRENT: &str = "1567.40.2";
const FILE: &str = "libdispatch.dylib";

/// Lower `libSystem` sub-libraries `libdispatch.dylib` links directly against
/// (never `libSystem.B.dylib`, which re-exports `libdispatch.dylib`).
const SUBLIB_DEPS: &[&str] = &[
    "libsystem_kernel",
    "libsystem_platform",
    "libsystem_malloc",
    "libsystem_pthread",
    "libsystem_c",
    "libsystem_blocks",
];

/// `cargo xtask libdispatch [--out DIR] [--cache-key]`.
pub fn command(args: &[String]) -> Result {
    if args.iter().any(|a| a == "--cache-key") {
        println!("libdispatch-{:016x}", hash_inputs(&root(), "standalone")?);
        return Ok(());
    }
    let dir = libsystem::ensure()?;
    let p = dir.join(FILE);
    if let Some(out) = args.windows(2).find(|w| w[0] == "--out").map(|w| PathBuf::from(&w[1])) {
        let to = out.join(INSTALL.trim_start_matches('/'));
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::copy(&p, &to).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
    eprintln!("{INSTALL:<56} {size:>7} bytes, {:>3} exports", read_exports()?.len());
    if args.iter().any(|a| a == "--smoke") {
        let bin = build_smoke_test()?;
        eprintln!("dispatch-smoke (x86_64 Mach-O): {} bytes", bin.len());
    }
    Ok(())
}

/// The input files that decide `libdispatch.dylib` (also included in
/// `libsystem`'s cache key because `libSystem.B.dylib` re-exports it).
pub fn inputs(root: &Path) -> Result<Vec<PathBuf>> {
    ntdll::inputs_from(root, &[CRATE], &["rust-toolchain.toml", "tools/xtask/src/libdispatch.rs"])
}

fn hash_inputs(root: &Path, extra_tag: &str) -> Result<u64> {
    ntdll::hash_files(root, &format!("{RUSTFLAGS} {} {extra_tag}", LINK_FLAGS.join(" ")), &inputs(root)?)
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

/// Build and link `libdispatch.dylib` into `out` against the lower `libSystem`
/// sub-libraries already built in `out`, then verify it with `poly-macho`.
pub fn build_into(out: &Path) -> Result {
    let work = root().join("target").join("libdispatch");
    let target_dir = work.join("cargo");
    let mut cmd = cargo_for_target("build", &target_dir)?;
    cmd.arg("--release");
    step("build libdispatch (Rust)", &mut cmd)?;
    let archive = target_dir.join(TARGET).join("release").join("libdispatch.a");
    let list = root().join(CRATE).join("exports").join("libdispatch.txt");
    let mut link = Command::new(rust_lld()?);
    link.args(LINK_FLAGS)
        .args(["-platform_version", "macos", MIN_MACOS, MIN_MACOS])
        .args(["-install_name", INSTALL])
        .args(["-compatibility_version", COMPATIBILITY, "-current_version", CURRENT])
        .arg("-force_load")
        .arg(&archive)
        .arg("-exported_symbols_list")
        .arg(&list)
        .arg("-o")
        .arg(out.join(FILE));
    for dep in SUBLIB_DEPS {
        link.arg(out.join(format!("{dep}.dylib")));
    }
    step("link libdispatch.dylib (rust-lld, Mach-O)", &mut link)?;
    verify(&out.join(FILE))
}

/// Clippy of `personalities/xnu/libdispatch` for its Darwin target (`cargo xtask ci lint`).
pub fn lint() -> Result {
    let mut cmd = cargo_for_target("clippy", &root().join("target").join("libdispatch").join("clippy"))?;
    cmd.args(["--", "-D", "warnings"]);
    step("clippy (libdispatch)", &mut cmd)
}

fn read_exports() -> Result<BTreeSet<String>> {
    let p = root().join(CRATE).join("exports").join("libdispatch.txt");
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

fn sdk_names() -> Result<BTreeSet<String>> {
    let p = root().join("coverage/macos/api/libdispatch.dylib.json");
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e.get("symbol").and_then(|s| s.as_str()).map(str::to_string))
        .collect())
}

fn map_name(symbol: &str) -> &str {
    symbol.strip_prefix('_').unwrap_or(symbol)
}

/// Read `libdispatch.dylib` back with `poly-macho` and verify its identity,
/// dependencies, export trie, and SDK compliance.
pub fn verify(p: &Path) -> Result {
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
    let allowed: BTreeSet<String> = SUBLIB_DEPS.iter().map(|d| format!("/usr/lib/system/{d}.dylib")).collect();
    for d in m.dylibs() {
        if !allowed.contains(d.name) {
            return Err(err(format!("loads {}, not in Poly's lower libSystem sub-libraries", d.name)));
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
    let foreign: Vec<_> = listed.iter().filter(|s| !sdk.contains(map_name(s))).collect();
    if !foreign.is_empty() {
        return Err(err(format!("exports names the SDK's libdispatch does not: {foreign:?}")));
    }
    Ok(())
}

/// Build the pure-Rust x86-64 Mach-O smoke test program against Poly's
/// `libSystem.B.dylib` (which re-exports `libdispatch.dylib`). Works on both
/// Windows and Linux hosts with no Mac or host C compiler required.
pub fn build_smoke_test() -> Result<Vec<u8>> {
    let work = root().join("target").join("libdispatch-smoke");
    let sysroot = work.join("sysroot");
    let _ = std::fs::remove_dir_all(&sysroot);
    for (path, bytes) in libsystem::tree_files()? {
        let to = sysroot.join(&path);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&to, bytes).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    let target_dir = work.join("cargo");
    let vendor = ntdll::vendor_dir()?;
    let mut cmd = cargo();
    cmd.env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_INCREMENTAL", "0")
        .env("RUSTFLAGS", RUSTFLAGS)
        .arg("build")
        .arg("--release")
        .arg("--manifest-path")
        .arg(root().join("tests/macos/libdispatch/Cargo.toml"))
        .args(["-Zbuild-std=core,compiler_builtins", "--target", TARGET])
        .arg("--target-dir")
        .arg(&target_dir)
        .arg("--offline")
        .arg("--config")
        .arg("source.crates-io.replace-with=\"rustsrc\"")
        .arg("--config")
        .arg(format!("source.rustsrc.directory={:?}", vendor.to_string_lossy()));
    step("build libdispatch smoke test (Rust)", &mut cmd)?;
    let archive = target_dir.join(TARGET).join("release").join("libdispatch_smoke.a");
    let bin = work.join("dispatch-smoke");
    let mut link = Command::new(rust_lld()?);
    link.args(["-flavor", "darwin", "-arch", "x86_64", "-execute", "-fixup_chains", "-dead_strip"])
        .args(["-platform_version", "macos", MIN_MACOS, MIN_MACOS])
        .args(["-e", "_main"])
        .arg("-syslibroot")
        .arg(&sysroot)
        .arg(&archive)
        .arg(sysroot.join("usr/lib/libSystem.B.dylib"))
        .arg("-o")
        .arg(&bin);
    step("link dispatch-smoke (rust-lld, Mach-O)", &mut link)?;
    let bytes = std::fs::read(&bin).map_err(|e| format!("{}: {e}", bin.display()))?;
    MachO::parse(&bytes).map_err(|e| format!("dispatch-smoke: invalid Mach-O: {e:?}"))?;
    Ok(bytes)
}

/// The boot test group `libdispatch`: runs `/bin/mdispatch` with Poly's
/// `libSystem.B.dylib` (re-exporting `libdispatch.dylib` and `libsystem_blocks.dylib`).
pub fn boot_test(kernel: &Path, syms: &Arc<Symbols>) -> Result {
    let bin = build_smoke_test()?;
    let programs: Vec<(&str, &[u8])> = vec![("mdispatch", &bin)];
    let mut tree = Tree::default();
    for (path, bytes) in libsystem::tree_files()? {
        tree.files.push((path, 0o755, bytes));
    }
    let image = initramfs::write(
        &root(),
        "poly-libdispatch-initramfs.cpio",
        &initramfs::programs_image_with(&programs, &tree),
    )?;
    eprintln!("==> boot test: libdispatch.dylib smoke test (queues, once, groups, semaphores, sources, main)");
    let b = run_as_init(kernel, syms, &image, "mdispatch", "dispatch: done")?;
    if let Some(line) = b.output.lines().find(|l| l.contains("not ok ") || l.contains(" not implemented")) {
        return Err(format!("/bin/mdispatch: {line}"));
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
        assert!(list.len() >= 60, "expected >= 60 libdispatch exports, got {}", list.len());
        for s in &list {
            assert!(sdk.contains(map_name(s)), "{s} is not in the SDK's libdispatch.dylib list");
        }
    }

    #[test]
    fn inputs_cover_the_crate_and_its_logic() {
        let files = inputs(&root()).unwrap();
        for want in [
            "personalities/xnu/libdispatch/src/lib.rs",
            "personalities/xnu/libdispatch/exports/libdispatch.txt",
            "crates/poly-dispatch/src/queue.rs",
            "rust-toolchain.toml",
        ] {
            assert!(files.iter().any(|f| f == Path::new(want)), "{want} not an input");
        }
    }
}
