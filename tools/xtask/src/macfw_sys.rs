//! Builder, linker, cache, and `poly-macho` verifier for Poly's additional
//! macOS system libraries and frameworks:
//! - `DiskArbitration.framework` (28 Chrome x64 imports)
//! - `CoreImage.framework` (7 imports)
//! - `UniformTypeIdentifiers.framework` (11 imports)
//! - `UserNotifications.framework` (12 imports)
//! - `/usr/lib/libbz2.1.0.dylib` (3 imports)
//! - `/usr/lib/libresolv.9.dylib` (3 imports)
//! - `/usr/lib/libsandbox.1.dylib` (6 imports)
//! - `/usr/lib/libbsm.0.dylib` (1 import)
//!
//! All 8 Mach-O dylibs are cached together under
//! `target/macfw-sys-cache/<hash>/`, following the same content-hash model as
//! `corefoundation.rs`, `macfw.rs`, and `macfw_av.rs`. Kept in its own module
//! to avoid merge conflicts with parallel framework branches.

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

/// Configuration for one system library or framework built by `macfw_sys`.
pub struct SysLib {
    pub name: &'static str,
    pub crate_dir: &'static str,
    pub archive: &'static str,
    pub exports_file: &'static str,
    pub file: &'static str,
    pub install: &'static str,
    pub compatibility: &'static str,
    pub current: &'static str,
    pub sdk_json: &'static str,
    pub needs_cf: bool,
    pub needs_objc: bool,
}

pub const LIBRARIES: &[SysLib] = &[
    SysLib {
        name: "diskarb",
        crate_dir: "personalities/xnu/frameworks/diskarb",
        archive: "libdiskarb.a",
        exports_file: "DiskArbitration.txt",
        file: "DiskArbitration",
        install: "/System/Library/Frameworks/DiskArbitration.framework/Versions/A/DiskArbitration",
        compatibility: "1",
        current: "1",
        sdk_json: "DiskArbitration.framework.json",
        needs_cf: true,
        needs_objc: false,
    },
    SysLib {
        name: "coreimage",
        crate_dir: "personalities/xnu/frameworks/coreimage",
        archive: "libcoreimage.a",
        exports_file: "CoreImage.txt",
        file: "CoreImage",
        install: "/System/Library/Frameworks/CoreImage.framework/Versions/A/CoreImage",
        compatibility: "1",
        current: "1",
        sdk_json: "CoreImage.framework.json",
        needs_cf: true,
        needs_objc: true,
    },
    SysLib {
        name: "uttype",
        crate_dir: "personalities/xnu/frameworks/uttype",
        archive: "libuttype.a",
        exports_file: "UniformTypeIdentifiers.txt",
        file: "UniformTypeIdentifiers",
        install: "/System/Library/Frameworks/UniformTypeIdentifiers.framework/Versions/A/UniformTypeIdentifiers",
        compatibility: "1",
        current: "1",
        sdk_json: "UniformTypeIdentifiers.framework.json",
        needs_cf: true,
        needs_objc: true,
    },
    SysLib {
        name: "usernotif",
        crate_dir: "personalities/xnu/frameworks/usernotif",
        archive: "libusernotif.a",
        exports_file: "UserNotifications.txt",
        file: "UserNotifications",
        install: "/System/Library/Frameworks/UserNotifications.framework/Versions/A/UserNotifications",
        compatibility: "1",
        current: "1",
        sdk_json: "UserNotifications.framework.json",
        needs_cf: true,
        needs_objc: true,
    },
    SysLib {
        name: "libbz2",
        crate_dir: "personalities/xnu/frameworks/libbz2",
        archive: "liblibbz2.a",
        exports_file: "libbz2.txt",
        file: "libbz2.1.0.dylib",
        install: "/usr/lib/libbz2.1.0.dylib",
        compatibility: "1",
        current: "1.0.8",
        sdk_json: "libbz2.1.0.dylib.json",
        needs_cf: false,
        needs_objc: false,
    },
    SysLib {
        name: "libresolv",
        crate_dir: "personalities/xnu/frameworks/libresolv",
        archive: "liblibresolv.a",
        exports_file: "libresolv.txt",
        file: "libresolv.9.dylib",
        install: "/usr/lib/libresolv.9.dylib",
        compatibility: "1",
        current: "1",
        sdk_json: "libresolv.9.dylib.json",
        needs_cf: false,
        needs_objc: false,
    },
    SysLib {
        name: "libsandbox",
        crate_dir: "personalities/xnu/frameworks/libsandbox",
        archive: "liblibsandbox.a",
        exports_file: "libsandbox.txt",
        file: "libsandbox.1.dylib",
        install: "/usr/lib/libsandbox.1.dylib",
        compatibility: "1",
        current: "1",
        sdk_json: "libsandbox.1.dylib.json",
        needs_cf: false,
        needs_objc: false,
    },
    SysLib {
        name: "libbsm",
        crate_dir: "personalities/xnu/frameworks/libbsm",
        archive: "liblibbsm.a",
        exports_file: "libbsm.txt",
        file: "libbsm.0.dylib",
        install: "/usr/lib/libbsm.0.dylib",
        compatibility: "1",
        current: "1",
        sdk_json: "libbsm.0.dylib.json",
        needs_cf: false,
        needs_objc: false,
    },
];

static LOCK: Mutex<()> = Mutex::new(());

/// `cargo xtask macfw-sys [--out DIR] [--cache-key]`.
pub fn command(args: &[String]) -> Result {
    if args.iter().any(|a| a == "--cache-key") {
        println!("macfw-sys-{:016x}", hash_inputs(&root())?);
        return Ok(());
    }
    let dir = ensure()?;
    let out = args.windows(2).find(|w| w[0] == "--out").map(|w| PathBuf::from(&w[1]));
    let mut total_exports = 0usize;
    for lib in LIBRARIES {
        let p = dir.join(lib.file);
        if let Some(ref out_dir) = out {
            let to = out_dir.join(lib.install.trim_start_matches('/'));
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            std::fs::copy(&p, &to).map_err(|e| format!("{}: {e}", to.display()))?;
        }
        let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        let exports = read_exports(lib)?.len();
        total_exports += exports;
        eprintln!("{} {size} bytes, {exports} exports", lib.install);
    }
    eprintln!("macfw-sys: {} libraries, {total_exports} total exports cached at {}", LIBRARIES.len(), dir.display());
    Ok(())
}

/// All 8 libraries as `(relative_path_without_leading_slash, bytes)`.
#[allow(dead_code)]
pub fn tree_files() -> Result<Vec<(String, Vec<u8>)>> {
    let dir = ensure()?;
    let mut out = Vec::with_capacity(LIBRARIES.len());
    for lib in LIBRARIES {
        let p = dir.join(lib.file);
        let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        out.push((lib.install.trim_start_matches('/').to_string(), bytes));
    }
    Ok(out)
}

/// Build (if needed), verify, and cache all 8 libraries under
/// `target/macfw-sys-cache/<hash>/`.
pub fn ensure() -> Result<PathBuf> {
    let _one = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = root();
    let key = hash_inputs(&root)?;
    let cache = ntdll::cache_dir(&root).with_file_name("macfw-sys-cache");
    let cached = cache.join(format!("{key:016x}"));
    if LIBRARIES.iter().all(|lib| cached.join(lib.file).is_file()) {
        return Ok(cached);
    }
    let started = std::time::Instant::now();
    let work = root.join("target").join("macfw-sys");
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

    for lib in LIBRARIES {
        build_one(lib, &work, &sysroot, &cf_lib, &objc_lib, &out)?;
        verify_one(lib, &out.join(lib.file))?;
    }

    std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let tmp = cache.join(format!(".{key:016x}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    for lib in LIBRARIES {
        std::fs::copy(out.join(lib.file), tmp.join(lib.file)).map_err(|e| format!("{}: {e}", lib.file))?;
    }
    if std::fs::rename(&tmp, &cached).is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    crate::progress::note(&format!(
        "macfw-sys ({} libraries) built in {:.0?}, cached as {}",
        LIBRARIES.len(),
        started.elapsed(),
        cached.display()
    ));
    Ok(cached)
}

fn inputs(root: &Path) -> Result<Vec<PathBuf>> {
    let dirs = [
        "crates/poly-mac-syslibs",
        "personalities/xnu/frameworks/diskarb",
        "personalities/xnu/frameworks/coreimage",
        "personalities/xnu/frameworks/uttype",
        "personalities/xnu/frameworks/usernotif",
        "personalities/xnu/frameworks/libbz2",
        "personalities/xnu/frameworks/libresolv",
        "personalities/xnu/frameworks/libsandbox",
        "personalities/xnu/frameworks/libbsm",
    ];
    ntdll::inputs_from(root, &dirs, &["rust-toolchain.toml", "tools/xtask/src/macfw_sys.rs"])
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

fn cargo_for_target(lib: &SysLib, subcommand: &str, target_dir: &Path) -> Result<Command> {
    let vendor = ntdll::vendor_dir()?;
    let mut cmd = cargo();
    cmd.env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_INCREMENTAL", "0")
        .env("RUSTFLAGS", RUSTFLAGS)
        .arg(subcommand)
        .arg("--release")
        .arg("--manifest-path")
        .arg(root().join(lib.crate_dir).join("Cargo.toml"))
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

fn build_one(lib: &SysLib, work: &Path, sysroot: &Path, cf_lib: &Path, objc_lib: &Path, out: &Path) -> Result {
    let _ = (work, lib.name);
    let target_dir = crate::macfw::shared_cargo_target_dir();
    step(&format!("build {} (Rust)", lib.file), &mut cargo_for_target(lib, "build", &target_dir)?)?;
    let archive = target_dir.join(TARGET).join("release").join(lib.archive);
    let list = root().join(lib.crate_dir).join("exports").join(lib.exports_file);
    let mut cmd = Command::new(rust_lld()?);
    cmd.args(LINK_FLAGS)
        .args(["-platform_version", "macos", MIN_MACOS, MIN_MACOS])
        .args(["-install_name", lib.install])
        .args(["-compatibility_version", lib.compatibility, "-current_version", lib.current])
        .arg("-syslibroot")
        .arg(sysroot)
        .arg("-force_load")
        .arg(&archive)
        .arg("-exported_symbols_list")
        .arg(&list)
        .arg(sysroot.join("usr/lib/libSystem.B.dylib"));
    if lib.needs_cf {
        cmd.arg(cf_lib);
    }
    if lib.needs_objc {
        cmd.arg(objc_lib);
    }
    cmd.arg("-o").arg(out.join(lib.file));
    step(&format!("link {} (rust-lld, Mach-O)", lib.file), &mut cmd)
}

fn read_exports(lib: &SysLib) -> Result<BTreeSet<String>> {
    let p = root().join(lib.crate_dir).join("exports").join(lib.exports_file);
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

fn sdk_names(lib: &SysLib) -> Result<BTreeSet<String>> {
    let p = root().join("coverage/macos/api").join(lib.sdk_json);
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

fn verify_one(lib: &SysLib, p: &Path) -> Result {
    let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let err = |what: String| format!("{}: {what}", p.display());
    let m = MachO::parse(&bytes).map_err(|e| err(format!("not a Mach-O file: {e:?}")))?;
    let id = m.dylib_id().ok_or_else(|| err("no LC_ID_DYLIB".into()))?;
    if id.name != lib.install {
        return Err(err(format!("install name {}, expected {}", id.name, lib.install)));
    }
    let version = |v: poly_macho::Version| {
        let s = format!("{}.{}.{}", v.major(), v.minor(), v.patch());
        s.trim_end_matches(".0").trim_end_matches(".0").to_string()
    };
    if version(id.current_version) != lib.current || version(id.compatibility_version) != lib.compatibility {
        return Err(err(format!(
            "versions {} / {}, expected {} / {}",
            version(id.current_version),
            version(id.compatibility_version),
            lib.current,
            lib.compatibility
        )));
    }
    let mut allowed = vec!["/usr/lib/libSystem.B.dylib"];
    if lib.needs_cf {
        allowed.push(corefoundation::INSTALL);
    }
    if lib.needs_objc {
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
    let listed = read_exports(lib)?;
    if exported != listed {
        let missing: Vec<_> = listed.difference(&exported).collect();
        let extra: Vec<_> = exported.difference(&listed).collect();
        return Err(err(format!("exports differ from the list: missing {missing:?}, extra {extra:?}")));
    }
    let sdk = sdk_names(lib)?;
    let foreign: Vec<_> = listed.iter().filter(|s| !sdk.contains(&map_name(s))).collect();
    if !foreign.is_empty() {
        return Err(err(format!("exports names not in SDK {}: {foreign:?}", lib.sdk_json)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sys_libraries_export_counts_and_sdk_names() {
        let expected = [
            ("diskarb", 28),
            ("coreimage", 7),
            ("uttype", 11),
            ("usernotif", 12),
            ("libbz2", 3),
            ("libresolv", 3),
            ("libsandbox", 6),
            ("libbsm", 1),
        ];
        assert_eq!(LIBRARIES.len(), expected.len());
        let mut total = 0;
        for (lib, (name, count)) in LIBRARIES.iter().zip(expected.iter()) {
            assert_eq!(lib.name, *name);
            let listed = read_exports(lib).unwrap();
            assert_eq!(listed.len(), *count, "{} export count mismatch", lib.name);
            total += listed.len();
            let sdk = sdk_names(lib).unwrap();
            let foreign: Vec<_> = listed.iter().filter(|s| !sdk.contains(&map_name(s))).collect();
            assert!(foreign.is_empty(), "{}: foreign exports {foreign:?}", lib.name);
        }
        assert_eq!(total, 71);
    }
}
