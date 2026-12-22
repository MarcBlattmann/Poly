//! Build our Win32 modules above `ntdll` (ADR 0079) — `kernelbase.dll`,
//! `kernel32.dll` and the test program `k32test.exe`, plus `advapi32.dll`
//! and its test program `a32test.exe` (ADR 0083), the C runtime (ADR 0084),
//! `user32.dll` and `oleaut32.dll` (ADR 0087), `bcrypt.dll`, `crypt32.dll`
//! and `cryptest.exe` (ADR 0096), `ws2_32.dll`, `winhttp.dll`, `wininet.dll`
//! and their test programs (ADR 0095), `gdi32.dll` and `win32u.dll` (ADR
//! 0128) — and check them.
//!
//! They are one Cargo workspace, `personalities/nt/win32`, built the way
//! `ntdll` is (ADR 0071, `ntdll.rs`): `no_std` Rust for
//! `x86_64-pc-windows-msvc`, `-Zbuild-std` from the toolchain's `rust-src`,
//! linked by `rust-lld` in its `lld-link` flavour. One `cargo build`
//! compiles `core`/`alloc` for the target once for all three.
//!
//! # Delivery: built once per source version, cached by content hash
//!
//! As for `ntdll`: [`ensure`] hashes everything the modules are built from
//! (the four crates, the repo crates they reach through path dependencies,
//! the workspace manifest and lock file, the toolchain pin and the flags)
//! and looks for `win32-<hash>/` in the cache next to `ntdll`'s (`<main
//! checkout>/target/win32-cache`, shared by every worktree). Only a miss
//! builds; its build directory (`target/win32`, about 360 MB) stays for the
//! next build after an edit, which then compiles only what changed, except in
//! CI (`POLY_WIN32_KEEP_BUILD=0`/`1` decides; `ntdll::keep_build`, ADR 0270).
//! The modules (~150 KB each) go to the cache. The kernel's `build.rs`
//! embeds them from the directory `POLY_WIN32_DIR` names, which
//! [`crate::kernel_cargo`] sets.

use crate::{Result, cargo, root, step};
use std::path::{Path, PathBuf};

/// The build's flags, part of the cache key. Entry points and subsystems
/// come from each crate's `build.rs`.
const RUSTFLAGS: &str = "-Clinker=rust-lld -Clinker-flavor=lld-link -Clink-arg=/NODEFAULTLIB";
/// The environment variable that gives the kernel's `build.rs` the
/// directory with the three modules.
pub const KERNEL_ENV: &str = "POLY_WIN32_DIR";
/// The workspace.
const WORKSPACE: &str = "personalities/nt/win32";
/// What the build produces (in the target's release directory).
pub const OUTPUTS: &[&str] = &[
    "kernelbase.dll",
    "kernel32.dll",
    "k32test.exe",
    "contest.exe",
    "advapi32.dll",
    "a32test.exe",
    "ucrtbase.dll",
    "msvcrt.dll",
    "crttest.exe",
    "crtloctest.exe",
    "user32.dll",
    "oleaut32.dll",
    "bcrypt.dll",
    "crypt32.dll",
    "cryptest.exe",
    // ADR 0093.
    "crtiotest.exe",
    // ADR 0095.
    "ws2_32.dll",
    "wstest.exe",
    "winhttp.dll",
    "wininet.dll",
    "httptest.exe",
    // ADR 0128.
    "gdi32.dll",
    "win32u.dll",
    // ADR 0155.
    "bcryptprimitives.dll",
    // ADR 0171.
    "userenv.dll",
    "version.dll",
    "winmm.dll",
    "shell32.dll",
    "ole32.dll",
    "s1test.exe",
    "iphlpapi.dll",
    "netapi32.dll",
    "secur32.dll",
    "dhcpcsvc.dll",
    "dnsapi.dll",
    // ADR 0195.
    "mswsock.dll",
    "dbghelp.dll",
    "b35test.exe",
    // ADR 0170.
    "dwrite.dll",
    "d2d1.dll",
    // ADR 0172.
    "shcore.dll",
    "dwmapi.dll",
    "imm32.dll",
    // ADR 0155, step 9.
    "shlwapi.dll",
    "wtsapi32.dll",
    "comctl32.dll",
    "comdlg32.dll",
    "oleacc.dll",
    "uiautomationcore.dll",
    "mfplat.dll",
    "mmdevapi.dll",
    "audioses.dll",
    "powrprof.dll",
    "uxtheme.dll",
    // ADR 0155, step 12.
    "setupapi.dll",
    "pdh.dll",
    "tbs.dll",
    "cfgmgr32.dll",
    "wintrust.dll",
    "ncrypt.dll",
    "propsys.dll",
    "wevtapi.dll",
    "hid.dll",
    "mdmregistration.dll",
    "dxgi.dll",
    "d3d11.dll",
    "dcomp.dll",
    // ADR 0220.
    "comlaunch.exe",
    // ADR 0226.
    "taskschd.dll",
    "schedsvc.exe",
    // ADR 0199.
    "vcruntime140.dll",
    "vcruntime140_1.dll",
    "msvcp140.dll",
    "msvcp140_1.dll",
    // ADR 0221.
    "services.exe",
    // ADR 0222: the session's shell stand-in.
    "explorer.exe",
    // ADR 0240: the command processor.
    "cmd.exe",
    // ADR 0230: how Poly's installer window starts a Windows program.
    "polyopen.exe",
    // The Windows Firewall's COM objects.
    "hnetcfg.dll",
    // AlphaBlend, for 64-bit and 32-bit programs (it was a generated stub DLL).
    "msimg32.dll",
];
/// The file listing the generated system DLLs (ADR 0155, step 10), next to them: the kernel's `build.rs`
/// embeds what it names.
pub const STUB_LIST: &str = "stub-dlls.txt";

/// Make the system DLLs of `poly_stubs::sysdlls::SYSTEM_DLLS` in `dir`, and the list that names them.
fn write_stub_dlls(dir: &Path) -> Result {
    let mut list = String::new();
    for dll in poly_stubs::sysdlls::SYSTEM_DLLS {
        let bytes = poly_stubs::system::build_system_dll(dll);
        std::fs::write(dir.join(dll.file), bytes).map_err(|e| format!("{}: {e}", dll.file))?;
        list.push_str(dll.file);
        list.push('\n');
    }
    std::fs::write(dir.join(STUB_LIST), list).map_err(|e| format!("{STUB_LIST}: {e}"))
}

/// Cached versions kept.
const CACHE_KEEP: usize = 6;

/// `cargo xtask win32 [--clippy]`: make sure the cached modules are up to
/// date (building them if not) and verify them; `--clippy` lints the
/// workspace for the Windows target instead (into `target/win32-clippy`,
/// kept as the build directory is).
pub fn command(args: &[String]) -> Result {
    // The name the modules are cached under, a hash of their inputs (CI
    // keys its cache of `target/win32-cache` with it).
    if args.iter().any(|a| a == "--cache-key") {
        println!("win32-{:016x}", cache_key(&root())?);
        return Ok(());
    }
    if args.iter().any(|a| a == "--clippy") {
        let target = root().join("target").join("win32-clippy");
        let mut cmd = cargo_for(&target, "clippy")?;
        cmd.args(["--", "-D", "warnings"]);
        let r = step("clippy (win32)", &mut cmd);
        if !crate::ntdll::keep_build("POLY_WIN32_KEEP_BUILD") {
            let _ = std::fs::remove_dir_all(&target);
        }
        return r;
    }
    let dir = ensure()?;
    verify(&dir)?;
    for f in OUTPUTS {
        let p = dir.join(f);
        eprintln!("{}: {} bytes", p.display(), std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0));
    }
    Ok(())
}

/// One [`ensure`] at a time in this process. Two threads can ask at once (`desktop --chrome-win`
/// builds the kernel while `polystub.dll` reads our exports): without it both built the Win32 modules into
/// the same target directory and the first to finish removed it under the other's build.
static ENSURING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The directory with the up-to-date modules: from the cache, or built,
/// verified and cached.
pub fn ensure() -> Result<PathBuf> {
    // The second caller waits here and then finds the first one's result in the cache.
    let _one = ENSURING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = root();
    let key = cache_key(&root)?;
    let cache = cache_dir(&root);
    let cached = cache.join(format!("win32-{key:016x}"));
    if OUTPUTS.iter().all(|f| cached.join(f).is_file()) && cached.join(STUB_LIST).is_file() {
        return Ok(cached);
    }
    let target = root.join("target").join("win32");
    let started = std::time::Instant::now();
    let built = build(&target)?;
    verify(&built)?;
    std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    // Fill a private directory and rename it, so a parallel worktree never
    // sees half a set.
    let tmp = cache.join(format!(".win32-{key:016x}.{}.tmp", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    for f in OUTPUTS {
        std::fs::copy(built.join(f), tmp.join(f)).map_err(|e| format!("{f}: {e}"))?;
    }
    write_stub_dlls(&tmp)?;
    install_set(&tmp, &cached, RENAME_RETRIES, RENAME_PAUSE)?;
    if !crate::ntdll::keep_build("POLY_WIN32_KEEP_BUILD") {
        let _ = std::fs::remove_dir_all(&target);
    }
    prune(&cache);
    crate::progress::note(&format!("Win32 modules built in {:.0?}, cached as {}", started.elapsed(), cached.display()));
    Ok(cached)
}

/// How often and how long [`install_set`] waits for a directory rename that fails.
const RENAME_RETRIES: u32 = 10;
const RENAME_PAUSE: std::time::Duration = std::time::Duration::from_secs(2);

/// Whether `dir` holds a whole cached set: every module and the stub list.
fn set_complete(dir: &Path) -> bool {
    OUTPUTS.iter().all(|f| dir.join(f).is_file()) && dir.join(STUB_LIST).is_file()
}

/// Put the filled private directory `tmp` in place as `cached`, and remove `tmp`, **without ever
/// losing the set**. The rename can fail for two reasons: another worktree cached the same version
/// first (then `cached` is complete and `tmp` is not needed), or the host refused it. Windows refuses
/// to rename a directory while another program, a virus scanner or the indexer, has a file of it
/// open, and an earlier version deleted the set whatever the reason, so the kernel build that
/// followed could not find `kernelbase.dll`. So: retry the rename `retries` times `pause` apart
/// (stopping as soon as `cached` is complete), then copy the files, the stub list last so that
/// [`set_complete`] only holds when all of it is there, and fail with the rename's error if even that
/// does not give a complete set. `tmp` is removed only once `cached` is complete.
fn install_set(tmp: &Path, cached: &Path, retries: u32, pause: std::time::Duration) -> Result {
    let mut last = String::new();
    for attempt in 0..=retries {
        match std::fs::rename(tmp, cached) {
            Ok(()) => return Ok(()),
            Err(e) => last = e.to_string(),
        }
        if set_complete(cached) {
            // Another worktree cached the same version first.
            let _ = std::fs::remove_dir_all(tmp);
            return Ok(());
        }
        if attempt < retries {
            std::thread::sleep(pause);
        }
    }
    std::fs::create_dir_all(cached).map_err(|e| format!("{}: {e}", cached.display()))?;
    let mut names: Vec<std::ffi::OsString> = std::fs::read_dir(tmp)
        .map_err(|e| format!("{}: {e}", tmp.display()))?
        .flatten()
        .map(|e| e.file_name())
        .collect();
    names.sort_by_key(|n| n.to_str() == Some(STUB_LIST));
    for n in &names {
        std::fs::copy(tmp.join(n), cached.join(n)).map_err(|e| format!("{}: {e}", n.to_string_lossy()))?;
    }
    if !set_complete(cached) {
        return Err(format!(
            "could not cache the Win32 modules: renaming {} to {} failed ({last}) and copying them did not give a complete set",
            tmp.display(),
            cached.display()
        ));
    }
    let _ = std::fs::remove_dir_all(tmp);
    Ok(())
}

/// The hash of everything the modules are built from: the name they are
/// cached under.
fn cache_key(root: &Path) -> Result<u64> {
    let files = crate::ntdll::inputs_from(
        root,
        &[
            "personalities/nt/win32/rt",
            "personalities/nt/win32/kernelbase",
            "personalities/nt/win32/kernel32",
            "personalities/nt/win32/k32test",
            "personalities/nt/win32/contest",
            "personalities/nt/win32/advapi32",
            "personalities/nt/win32/a32test",
            "personalities/nt/win32/crt",
            "personalities/nt/win32/ucrtbase",
            "personalities/nt/win32/msvcrt",
            "personalities/nt/win32/crttest",
            "personalities/nt/win32/crtloctest",
            "personalities/nt/win32/user32",
            "personalities/nt/win32/oleaut32",
            "personalities/nt/win32/cryptrt",
            "personalities/nt/win32/bcrypt",
            "personalities/nt/win32/crypt32",
            "personalities/nt/win32/cryptest",
            "personalities/nt/win32/crtiotest",
            "personalities/nt/win32/ws2_32",
            "personalities/nt/win32/wstest",
            "personalities/nt/win32/inet",
            "personalities/nt/win32/winhttp",
            "personalities/nt/win32/wininet",
            "personalities/nt/win32/httptest",
            "personalities/nt/win32/gui",
            "personalities/nt/win32/gdi32",
            "personalities/nt/win32/win32u",
            "personalities/nt/win32/bcryptprimitives",
            "personalities/nt/win32/userenv",
            "personalities/nt/win32/version",
            "personalities/nt/win32/winmm",
            "personalities/nt/win32/shell32",
            "personalities/nt/win32/ole32",
            "personalities/nt/win32/s1test",
            "personalities/nt/win32/netrt",
            "personalities/nt/win32/iphlpapi",
            "personalities/nt/win32/netapi32",
            "personalities/nt/win32/secur32",
            "personalities/nt/win32/dhcpcsvc",
            "personalities/nt/win32/mswsock",
            "personalities/nt/win32/dnsapi",
            "personalities/nt/win32/dbghelp",
            "personalities/nt/win32/b35test",
            // Host crates the new DLLs link (ADR 0155).
            "crates/poly-etw",
            "crates/poly-iphlp",
            "crates/poly-netapi",
            "personalities/nt/win32/dwrite",
            "personalities/nt/win32/d2d1",
            "personalities/nt/win32/shcore",
            "personalities/nt/win32/dwmapi",
            "personalities/nt/win32/imm32",
            "personalities/nt/win32/shlwapi",
            "personalities/nt/win32/wtsapi32",
            "personalities/nt/win32/comctl32",
            "personalities/nt/win32/comdlg32",
            "personalities/nt/win32/oleacc",
            "personalities/nt/win32/uiautomationcore",
            "personalities/nt/win32/mfplat",
            "personalities/nt/win32/mmdevapi",
            "personalities/nt/win32/audioses",
            "personalities/nt/win32/powrprof",
            "personalities/nt/win32/uxtheme",
            // The generated system DLLs (ADR 0155, step 10).
            "crates/poly-stubs",
            "crates/poly-ldr",
            "personalities/nt/win32/setupapi",
            "personalities/nt/win32/pdh",
            "personalities/nt/win32/tbs",
            "personalities/nt/win32/cfgmgr32",
            "personalities/nt/win32/wintrust",
            "personalities/nt/win32/ncrypt",
            "personalities/nt/win32/propsys",
            "personalities/nt/win32/wevtapi",
            "personalities/nt/win32/hid",
            "personalities/nt/win32/mdmregistration",
            "personalities/nt/win32/dxgi",
            "personalities/nt/win32/d3d11",
            "personalities/nt/win32/dcomp",
            // ADR 0220.
            "personalities/nt/win32/comlaunch",
            // ADR 0226.
            "personalities/nt/win32/taskschd",
            "personalities/nt/win32/schedsvc",
            // ADR 0199.
            "personalities/nt/win32/vcruntime140",
            "personalities/nt/win32/vcruntime140_1",
            "personalities/nt/win32/msvcp140",
            "personalities/nt/win32/msvcp140_1",
            "personalities/nt/win32/hnetcfg",
            "personalities/nt/win32/msimg32",
            // ADR 0221, 0222.
            "personalities/nt/win32/services",
            "personalities/nt/win32/explorer",
            // ADR 0240.
            "personalities/nt/win32/cmd",
            // ADR 0230.
            "personalities/nt/win32/polyopen",
        ],
        &[
            "personalities/nt/win32/Cargo.toml",
            "personalities/nt/win32/Cargo.lock",
            "personalities/nt/src/services.rs",
            // win32u's stubs come from win32k's table (ADR 0128).
            "crates/poly-win32k/src/services.rs",
            // The 32-bit fail stubs' argument sizes, compiled into the Win32 runtime by path
            // (ADR 0222), not through a Cargo dependency.
            "crates/poly-stubs/src/x86slots.rs",
            "crates/poly-stubs/src/x86_signatures.txt",
            "rust-toolchain.toml",
        ],
    )?;
    crate::ntdll::hash_files(root, RUSTFLAGS, &files)
}

/// `win32-cache`, beside `ntdll`'s cache.
fn cache_dir(root: &Path) -> PathBuf {
    let ntdll = crate::ntdll::cache_dir(root);
    ntdll.parent().map_or_else(|| root.join("target"), Path::to_path_buf).join("win32-cache")
}

/// Keep the [`CACHE_KEEP`] newest versions.
fn prune(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut sets: Vec<(std::time::SystemTime, PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("win32-"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    sets.sort();
    let excess = sets.len().saturating_sub(CACHE_KEEP);
    for (_, p) in sets.into_iter().take(excess) {
        let _ = std::fs::remove_dir_all(p);
    }
}

/// Build the workspace into `target_dir`; the directory with the outputs.
fn build(target_dir: &Path) -> Result<PathBuf> {
    let mut cmd = cargo_for(target_dir, "build")?;
    step(
        "build kernelbase.dll, kernel32.dll, advapi32.dll, ucrtbase.dll, msvcrt.dll, bcryptprimitives.dll, version.dll, iphlpapi.dll and the other network DLLs and the test programs",
        &mut cmd,
    )?;
    let out = target_dir.join("x86_64-pc-windows-msvc/release");
    for f in OUTPUTS {
        if !out.join(f).is_file() {
            return Err(format!("{} was not produced", out.join(f).display()));
        }
    }
    Ok(out)
}

/// `cargo <verb>` for the workspace and the Windows target, with
/// `-Zbuild-std` from the toolchain's `rust-src` (ADR 0071).
fn cargo_for(target_dir: &Path, verb: &str) -> Result<std::process::Command> {
    let manifest = root().join(WORKSPACE).join("Cargo.toml");
    let vendor = crate::ntdll::vendor_dir()?;
    let mut cmd = cargo();
    cmd.env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_INCREMENTAL", "0")
        .env("RUSTFLAGS", RUSTFLAGS)
        .arg(verb)
        .arg("--release")
        .arg("--workspace")
        .arg("--manifest-path")
        .arg(&manifest)
        .args(["-Zbuild-std=core,alloc,compiler_builtins", "-Zbuild-std-features=compiler-builtins-mem"])
        .args(["--target", "x86_64-pc-windows-msvc"])
        .arg("--target-dir")
        .arg(target_dir)
        .arg("--offline")
        .arg("--config")
        .arg("source.crates-io.replace-with=\"rustsrc\"")
        .arg("--config")
        .arg(format!("source.rustsrc.directory={:?}", vendor.to_string_lossy()));
    Ok(cmd)
}

fn parse(bytes: &[u8]) -> Result<poly_pe::Pe<'_>> {
    let pe = poly_pe::Pe::parse(bytes).map_err(|e| format!("not a PE: {e:?}"))?;
    if pe.info().machine() != poly_pe::machine::AMD64 || pe.info().bits() != poly_pe::Bits::Pe32Plus {
        return Err("not an x64 PE32+ image".into());
    }
    Ok(pe)
}

fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))
}

/// Check the three modules: `kernelbase` exports every function `kernel32`
/// forwards, as code; `kernel32` forwards each to its API-set contract and
/// exports its own functions as code; `k32test.exe` is an executable that
/// imports from `kernel32.dll` only.
fn verify(dir: &Path) -> Result {
    use poly_kernelbase::exports::{KERNEL32_FORWARDS, KERNEL32_OWN, forwarder, kernelbase_exports};
    use poly_pe::ExportTarget;
    let kb = read(&dir.join("kernelbase.dll"))?;
    let kb = parse(&kb)?;
    let kb_exports = kb.exports().map_err(|e| format!("kernelbase exports: {e:?}"))?.ok_or("kernelbase: no exports")?;
    let mut missing = Vec::new();
    for name in kernelbase_exports() {
        match kb_exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))? {
            Some(ExportTarget::Rva(rva)) if rva < kb.info().size_of_image() => {}
            _ => missing.push(name),
        }
    }
    if !missing.is_empty() {
        return Err(format!("kernelbase.dll lacks exports: {}", missing.join(", ")));
    }
    let k32 = read(&dir.join("kernel32.dll"))?;
    let k32 = parse(&k32)?;
    let k32_exports = k32.exports().map_err(|e| format!("kernel32 exports: {e:?}"))?.ok_or("kernel32: no exports")?;
    for &(name, _) in KERNEL32_FORWARDS.iter().chain(poly_kernelbase::exports::KERNEL32_NTDLL_FORWARDS) {
        let want = forwarder(name).unwrap_or_default();
        match k32_exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))? {
            Some(ExportTarget::Forwarder(f)) if f.raw == want.as_bytes() => {}
            other => return Err(format!("kernel32!{name} should forward to {want}, is {other:?}")),
        }
    }
    for name in KERNEL32_OWN {
        match k32_exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))? {
            Some(ExportTarget::Rva(_)) => {}
            other => return Err(format!("kernel32!{name} should be code, is {other:?}")),
        }
    }
    // The test programs (ADR 0079, 0080, 0083).
    verify_exe(dir, "k32test.exe", &["kernel32.dll"])?;
    verify_exe(dir, "contest.exe", &["kernel32.dll"])?;
    // ADR 0221.
    verify_exe(dir, "services.exe", &["ntdll.dll"])?;
    // ADR 0222.
    verify_exe(dir, "explorer.exe", &["ntdll.dll"])?;
    // ADR 0240.
    verify_exe(dir, "cmd.exe", &["kernel32.dll"])?;
    // ADR 0230.
    verify_exe(dir, "polyopen.exe", &["kernel32.dll", "shell32.dll"])?;
    verify_advapi32(dir)?;
    verify_exe(dir, "a32test.exe", &["advapi32.dll", "kernel32.dll"])?;
    verify_crt(dir)?;
    verify_user32_oleaut32(dir)?;
    verify_ole32(dir)?;
    verify_crypto(dir)?;
    verify_ws2_32(dir)?;
    verify_mswsock(dir)?;
    verify_msvcp(dir)?;
    verify_gui(dir)
}

/// `msvcp140.dll` and `msvcp140_1.dll` (ADR 0199): our C++ standard library DLLs export the
/// spec'd `std::pmr` and iostreams/locale/error-category symbols.
fn verify_msvcp(dir: &Path) -> Result {
    use poly_pe::ExportTarget;
    for (file, required) in [
        (
            "msvcp140_1.dll",
            &[
                "_Aligned_get_default_resource",
                "_Aligned_set_default_resource",
                "_Unaligned_get_default_resource",
                "_Unaligned_set_default_resource",
                "_Aligned_new_delete_resource",
                "_Unaligned_new_delete_resource",
                "null_memory_resource",
            ][..],
        ),
        (
            "msvcp140.dll",
            &[
                "?_Syserror_map@std@@YAPEBDH@Z",
                "?_Winerror_map@std@@YAHH@Z",
                "?_Winerror_message@std@@YAKKPEADK@Z",
                "?_Throw_C_error@std@@YAXH@Z",
                "?_Throw_Cpp_error@std@@YAXH@Z",
                "?_XGetLastError@std@@YAXXZ",
                "?classic@locale@std@@SAAEBV12@XZ",
                "?id@?$ctype@D@std@@2V0locale@2@A",
                "?cout@std@@3V?$basic_ostream@DU?$char_traits@D@std@@@1@A",
                "?cin@std@@3V?$basic_istream@DU?$char_traits@D@std@@@1@A",
            ][..],
        ),
    ] {
        let bytes = read(&dir.join(file))?;
        let dll = parse(&bytes)?;
        let exports =
            dll.exports().map_err(|e| format!("{file} exports: {e:?}"))?.ok_or(format!("{file}: no exports"))?;
        for name in required {
            if !matches!(exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))?, Some(ExportTarget::Rva(_))) {
                return Err(format!("{file} lacks {name}"));
            }
        }
    }
    Ok(())
}

/// The GUI modules (ADR 0128): `user32` and `gdi32` export the first
/// slice's functions (stubs for now) as code; `win32u` exports exactly the
/// win32k service table, each export the system-call stub of its number.
fn verify_gui(dir: &Path) -> Result {
    use poly_pe::ExportTarget;
    use poly_win32k::exports::{
        DWMAPI_EXPORTS, GDI32_EXPORTS, GDI32_STUBS, IMM32_EXPORTS, SHCORE_EXPORTS, USER32_EXPORTS, USER32_STUBS,
    };
    use poly_win32k::services::{WIN32K_SERVICES, stub_bytes};
    for (file, names) in [
        ("user32.dll", USER32_STUBS),
        ("user32.dll", USER32_EXPORTS),
        ("gdi32.dll", GDI32_STUBS),
        ("gdi32.dll", GDI32_EXPORTS),
        ("shcore.dll", SHCORE_EXPORTS),
        ("dwmapi.dll", DWMAPI_EXPORTS),
        ("imm32.dll", IMM32_EXPORTS),
    ] {
        let bytes = read(&dir.join(file))?;
        let dll = parse(&bytes)?;
        let exports =
            dll.exports().map_err(|e| format!("{file} exports: {e:?}"))?.ok_or(format!("{file}: no exports"))?;
        for name in names {
            if !matches!(exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))?, Some(ExportTarget::Rva(_))) {
                return Err(format!("{file} lacks {name}"));
            }
        }
    }
    let bytes = read(&dir.join("win32u.dll"))?;
    let dll = parse(&bytes)?;
    let exports = dll.exports().map_err(|e| format!("win32u exports: {e:?}"))?.ok_or("win32u: no exports")?;
    // Poly's services and nothing of Windows' (`NtUser*`, `NtGdi*`); the
    // entry point and `_fltused` are exported too, as from every module.
    let mut poly = 0;
    for n in exports.names() {
        let (name, _) = n.map_err(|e| format!("win32u exports: {e:?}"))?;
        if name.starts_with(b"Nt") {
            return Err(format!("win32u.dll exports Windows' {}", String::from_utf8_lossy(name)));
        }
        poly += usize::from(name.starts_with(b"Poly"));
    }
    if poly != WIN32K_SERVICES.len() {
        return Err(format!("win32u.dll exports {poly} Poly names, the win32k table has {}", WIN32K_SERVICES.len()));
    }
    for &(_, number, name) in &WIN32K_SERVICES {
        let Some(ExportTarget::Rva(rva)) = exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))? else {
            return Err(format!("win32u.dll lacks {name}"));
        };
        let code = dll.bytes_at_rva(rva, 11).map_err(|e| format!("win32u!{name}: {e:?}"))?;
        if code != stub_bytes(number) {
            return Err(format!("win32u!{name} is not the stub of service {number:#x}: {code:02x?}"));
        }
    }
    Ok(())
}

/// `bcrypt` and `crypt32` export their functions by name; `cryptest.exe`
/// imports from them and `kernel32` only (ADR 0096).
fn verify_crypto(dir: &Path) -> Result {
    use poly_pe::ExportTarget;
    for (file, names) in
        [("bcrypt.dll", poly_wincrypt::BCRYPT_EXPORTS), ("crypt32.dll", poly_wincrypt::CRYPT32_EXPORTS)]
    {
        let bytes = read(&dir.join(file))?;
        let dll = parse(&bytes)?;
        let exports =
            dll.exports().map_err(|e| format!("{file} exports: {e:?}"))?.ok_or(format!("{file}: no exports"))?;
        for name in names {
            if !matches!(exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))?, Some(ExportTarget::Rva(_))) {
                return Err(format!("{file} lacks {name}"));
            }
        }
    }
    verify_exe(dir, "cryptest.exe", &["bcrypt.dll", "crypt32.dll", "kernel32.dll"])
}

/// `mswsock.dll` exports `AcceptEx`, `GetAcceptExSockaddrs`, `ConnectEx` and `DisconnectEx` by name,
/// as code (ADR 0195).
fn verify_mswsock(dir: &Path) -> Result {
    use poly_pe::ExportTarget;
    let bytes = read(&dir.join("mswsock.dll"))?;
    let dll = parse(&bytes)?;
    let exports = dll.exports().map_err(|e| format!("mswsock exports: {e:?}"))?.ok_or("mswsock: no exports")?;
    for name in ["AcceptEx", "GetAcceptExSockaddrs", "ConnectEx", "DisconnectEx", "TransmitFile"] {
        if !matches!(exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))?, Some(ExportTarget::Rva(_))) {
            return Err(format!("mswsock.dll lacks {name}"));
        }
    }
    Ok(())
}

/// `ws2_32` exports every function of `poly_winsock::exports` by name, as
/// code, and `wstest.exe` imports from it and `kernel32` only (ADR 0095).
fn verify_ws2_32(dir: &Path) -> Result {
    use poly_pe::ExportTarget;
    let bytes = read(&dir.join("ws2_32.dll"))?;
    let dll = parse(&bytes)?;
    let exports = dll.exports().map_err(|e| format!("ws2_32 exports: {e:?}"))?.ok_or("ws2_32: no exports")?;
    for name in poly_winsock::exports::WS2_32_EXPORTS {
        if !matches!(exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))?, Some(ExportTarget::Rva(_))) {
            return Err(format!("ws2_32.dll lacks {name}"));
        }
    }
    verify_exe(dir, "wstest.exe", &["ws2_32.dll", "kernel32.dll"])?;
    verify_exe(
        dir,
        "b35test.exe",
        &[
            "advapi32.dll",
            "iphlpapi.dll",
            "netapi32.dll",
            "secur32.dll",
            "dhcpcsvc.dll",
            "dbghelp.dll",
            "crypt32.dll",
            "kernel32.dll",
        ],
    )?;
    verify_http(dir)
}

/// `winhttp` and `wininet` export their functions by name, as code, and
/// `httptest.exe` imports from them, `ws2_32` and `kernel32` only (ADR
/// 0095).
fn verify_http(dir: &Path) -> Result {
    use poly_pe::ExportTarget;
    for (file, names) in
        [("winhttp.dll", poly_http::exports::WINHTTP_EXPORTS), ("wininet.dll", poly_http::exports::WININET_EXPORTS)]
    {
        let bytes = read(&dir.join(file))?;
        let dll = parse(&bytes)?;
        let exports =
            dll.exports().map_err(|e| format!("{file} exports: {e:?}"))?.ok_or(format!("{file}: no exports"))?;
        for name in names {
            if !matches!(exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))?, Some(ExportTarget::Rva(_))) {
                return Err(format!("{file} lacks {name}"));
            }
        }
    }
    verify_exe(dir, "httptest.exe", &["winhttp.dll", "wininet.dll", "ws2_32.dll", "kernel32.dll"])
}

/// `user32` exports its functions by name; `oleaut32` exports each of its
/// functions at its Windows ordinal, the way programs import them (ADR
/// 0087).
fn verify_user32_oleaut32(dir: &Path) -> Result {
    use poly_kernelbase::exports::{OLEAUT32_EXPORTS, USER32_EXPORTS};
    use poly_pe::ExportTarget;
    let bytes = read(&dir.join("user32.dll"))?;
    let dll = parse(&bytes)?;
    let exports = dll.exports().map_err(|e| format!("user32 exports: {e:?}"))?.ok_or("user32: no exports")?;
    for name in USER32_EXPORTS {
        if !matches!(exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))?, Some(ExportTarget::Rva(_))) {
            return Err(format!("user32.dll lacks {name}"));
        }
    }
    let bytes = read(&dir.join("oleaut32.dll"))?;
    let dll = parse(&bytes)?;
    let exports = dll.exports().map_err(|e| format!("oleaut32 exports: {e:?}"))?.ok_or("oleaut32: no exports")?;
    for &(name, ordinal) in OLEAUT32_EXPORTS {
        let by_name = exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))?;
        let by_ordinal = exports.by_ordinal(u32::from(ordinal)).map_err(|e| format!("{e:?}"))?;
        if by_name.is_none() || by_name != by_ordinal {
            return Err(format!("oleaut32.dll does not export {name} at ordinal {ordinal}"));
        }
    }
    Ok(())
}

/// An executable that imports only from `allowed`.
fn verify_exe(dir: &Path, file: &str, allowed: &[&str]) -> Result {
    let exe = read(&dir.join(file))?;
    let exe = parse(&exe)?;
    if exe.info().is_dll() {
        return Err(format!("{file} is a DLL"));
    }
    let imports =
        exe.imports().map_err(|e| format!("{file} imports: {e:?}"))?.ok_or(format!("{file} imports nothing"))?;
    for d in imports {
        let d = d.map_err(|e| format!("{e:?}"))?;
        let name = d.dll_name().map_err(|e| format!("{e:?}"))?;
        if !allowed.iter().any(|a| name.eq_ignore_ascii_case(a.as_bytes())) {
            return Err(format!("{file} imports {}", String::from_utf8_lossy(name)));
        }
    }
    Ok(())
}

/// `ole32.dll` exports its COM and Windows Runtime functions as code, and
/// `s1test.exe` imports only what it should (ADR 0155, batch 4).
fn verify_ole32(dir: &Path) -> Result {
    use poly_pe::ExportTarget;
    let dll = read(&dir.join("ole32.dll"))?;
    let dll = parse(&dll)?;
    let exports = dll.exports().map_err(|e| format!("ole32 exports: {e:?}"))?.ok_or("ole32: no exports")?;
    for name in poly_com::OLE32_EXPORTS {
        if !matches!(exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))?, Some(ExportTarget::Rva(_))) {
            return Err(format!("ole32.dll lacks {name}"));
        }
    }
    verify_exe(
        dir,
        "s1test.exe",
        &[
            "kernel32.dll",
            "ntdll.dll",
            "winmm.dll",
            "shell32.dll",
            "userenv.dll",
            "ole32.dll",
            "user32.dll",
            "gdi32.dll",
            "api-ms-win-core-winrt-l1-1-0.dll",
            "api-ms-win-core-winrt-string-l1-1-0.dll",
            "api-ms-win-shcore-scaling-l1-1-1.dll",
        ],
    )
}

/// `advapi32` forwards each of its `kernelbase` functions to its API-set
/// contract and exports its own as code (ADR 0083).
fn verify_advapi32(dir: &Path) -> Result {
    use poly_kernelbase::advapi::{ADVAPI32_FORWARDS, ADVAPI32_OWN, forwarder};
    use poly_pe::ExportTarget;
    let dll = read(&dir.join("advapi32.dll"))?;
    let dll = parse(&dll)?;
    let exports = dll.exports().map_err(|e| format!("advapi32 exports: {e:?}"))?.ok_or("advapi32: no exports")?;
    for &(name, _) in ADVAPI32_FORWARDS {
        let want = forwarder(name).unwrap_or_default();
        match exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))? {
            Some(ExportTarget::Forwarder(f)) if f.raw == want.as_bytes() => {}
            other => return Err(format!("advapi32!{name} should forward to {want}, is {other:?}")),
        }
    }
    for name in ADVAPI32_OWN {
        match exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))? {
            Some(ExportTarget::Rva(_)) => {}
            other => return Err(format!("advapi32!{name} should be code, is {other:?}")),
        }
    }
    Ok(())
}

/// The C runtime (ADR 0084): `ucrtbase.dll` exports what MSVC's start-up
/// code imports, `msvcrt.dll` its classic start-up interface; every export
/// of each is a name the coverage map lists for that DLL (so nothing of
/// one leaks into the other); `crttest.exe` imports the UCRT through
/// `api-ms-win-crt-*` names (and `kernel32.dll`) only.
fn verify_crt(dir: &Path) -> Result {
    use poly_crt::exports::{MSVCRT_STARTUP, UCRT_STARTUP};
    for (dll, required) in [("ucrtbase.dll", UCRT_STARTUP), ("msvcrt.dll", MSVCRT_STARTUP)] {
        let bytes = read(&dir.join(dll))?;
        let pe = parse(&bytes)?;
        let exports = pe.exports().map_err(|e| format!("{dll} exports: {e:?}"))?.ok_or(format!("{dll}: no exports"))?;
        for name in required {
            if exports.by_name(name.as_bytes()).map_err(|e| format!("{e:?}"))?.is_none() {
                return Err(format!("{dll} lacks {name}"));
            }
        }
        let listed = std::fs::read_to_string(root().join("coverage/windows/api").join(format!("{dll}.json")))
            .map_err(|e| format!("the coverage list of {dll}: {e}"))?;
        let mut stray = Vec::new();
        for e in exports.names() {
            let (name, _) = e.map_err(|e| format!("{dll}: {e:?}"))?;
            let name = String::from_utf8_lossy(name);
            // The entry point and `_fltused` are Poly's own (ADR 0071, 0079).
            if name == "_fltused" || name.ends_with("_main") {
                continue;
            }
            if !listed.contains(&format!("\"symbol\":\"{name}\"")) {
                stray.push(name.into_owned());
            }
        }
        if !stray.is_empty() {
            return Err(format!("{dll} exports names it does not have on Windows: {}", stray.join(", ")));
        }
    }
    let exe = read(&dir.join("crttest.exe"))?;
    let exe = parse(&exe)?;
    let imports =
        exe.imports().map_err(|e| format!("crttest.exe imports: {e:?}"))?.ok_or("crttest.exe imports nothing")?;
    for d in imports {
        let d = d.map_err(|e| format!("{e:?}"))?;
        let name = d.dll_name().map_err(|e| format!("{e:?}"))?.to_ascii_lowercase();
        if !(name.starts_with(b"api-ms-win-crt-") || name == b"kernel32.dll") {
            return Err(format!("crttest.exe imports {}", String::from_utf8_lossy(&name)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_WAIT: std::time::Duration = std::time::Duration::ZERO;

    /// A fresh scratch directory.
    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("poly-win32-cache-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A directory holding a whole set.
    fn whole_set(dir: &Path, content: &str) {
        std::fs::create_dir_all(dir).unwrap();
        for f in OUTPUTS {
            std::fs::write(dir.join(f), content).unwrap();
        }
        std::fs::write(dir.join(STUB_LIST), content).unwrap();
    }

    #[test]
    fn a_set_is_moved_into_place() {
        let root = scratch("move");
        let (tmp, cached) = (root.join("tmp"), root.join("cached"));
        whole_set(&tmp, "new");
        install_set(&tmp, &cached, 0, NO_WAIT).unwrap();
        assert!(set_complete(&cached));
        assert!(!tmp.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn another_worktrees_set_is_kept_and_ours_removed() {
        let root = scratch("won");
        let (tmp, cached) = (root.join("tmp"), root.join("cached"));
        whole_set(&cached, "theirs");
        whole_set(&tmp, "ours");
        install_set(&tmp, &cached, 1, NO_WAIT).unwrap();
        assert!(set_complete(&cached));
        assert_eq!(std::fs::read_to_string(cached.join(STUB_LIST)).unwrap(), "theirs");
        assert!(!tmp.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The case that lost the set on a Windows PC: the rename fails (here: the target is a
    /// directory that is not empty and holds no whole set) and the set was deleted. It is copied.
    #[test]
    fn a_failed_rename_copies_the_set_and_never_loses_it() {
        let root = scratch("copy");
        let (tmp, cached) = (root.join("tmp"), root.join("cached"));
        std::fs::create_dir_all(&cached).unwrap();
        std::fs::write(cached.join("kernelbase.dll"), "half written").unwrap();
        whole_set(&tmp, "ours");
        install_set(&tmp, &cached, 2, NO_WAIT).unwrap();
        assert!(set_complete(&cached));
        assert_eq!(std::fs::read_to_string(cached.join("kernelbase.dll")).unwrap(), "ours");
        assert!(!tmp.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_incomplete_set_is_an_error_and_keeps_the_private_directory() {
        let root = scratch("err");
        let (tmp, cached) = (root.join("tmp"), root.join("cached"));
        std::fs::create_dir_all(&cached).unwrap();
        std::fs::write(cached.join("other"), "x").unwrap();
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("kernelbase.dll"), "only one file").unwrap();
        let e = install_set(&tmp, &cached, 1, NO_WAIT).unwrap_err();
        assert!(e.contains("could not cache the Win32 modules"), "{e}");
        assert!(tmp.join("kernelbase.dll").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }
}
