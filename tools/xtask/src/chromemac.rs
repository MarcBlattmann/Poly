//! Black-box runner and Mach-O stub framework generator for Chrome for
//! Testing (`mac-x64`, pinned version [`VERSION`]).
//!
//! Nothing of Chrome is disassembled or read to learn how macOS behaves
//! (CLEAN_ROOM.md): only Mach-O load commands and import *names* (via
//! `poly-macho` / `docs/macos/chrome-mac-imports.md`) are used, and Chrome
//! runs on Poly as a black box.
//!
//! - `cargo xtask chrome-mac fetch`: download, verify SHA-256 and size, and
//!   unpack `chrome-mac-x64.zip` into `<main checkout>/target/chrome-mac/<version>/`
//!   (pure Rust ZIP extraction, recording symlinks and POSIX modes in
//!   manifests so both Windows and Linux hosts behave identically).
//! - `cargo xtask chrome-mac stubs [--out DIR]`: stage Poly's real macOS
//!   dylibs (`libSystem.B.dylib` with its sub-libraries including
//!   `libdispatch.dylib` and `libsystem_blocks.dylib`, `libobjc.A.dylib`,
//!   `CoreFoundation`, `Foundation`, `IOSurface`, `CoreGraphics`, `CoreText`,
//!   `IOKit`, `Security`, `SystemConfiguration`, `CoreServices`, `AppKit`,
//!   and `QuartzCore`) and generate clean x86_64 Mach-O stub dylibs (compiled
//!   via `llc` and linked via `rust-lld -flavor darwin`, no Mac required) for
//!   the remaining frameworks and missing symbols listed in
//!   `docs/macos/chrome-mac-imports.md`.
//! - `cargo xtask chrome-mac disk [--fresh-disk]`: build the ext4 disk image
//!   `target/poly-chrome-mac-disk.img` containing Chrome `.app` and the
//!   staged `/usr/lib` + `/System/Library/Frameworks`.
//! - `cargo xtask chrome-mac run [--headless] [--args "..."] [--seconds N]
//!   [--fresh-disk] [--release] [--memory=SIZE] [--cpus=N]`: boot Poly in
//!   QEMU, launch `Google Chrome for Testing`, capture serial output, `stub:`
//!   hits, loader errors, faults and exit code, and print a diagnostic summary.

use crate::Result;
use poly_macho::MachO;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Chrome for Testing, stable channel (mac-x64).
pub const VERSION: &str = "157.0.8103.38";
/// The archive URL (same pin as `macimports.rs` / `docs/macos/chrome-mac-imports.md`).
pub const URL: &str =
    "https://storage.googleapis.com/chrome-for-testing-public/157.0.8103.38/mac-x64/chrome-mac-x64.zip";
pub const FILE: &str = "chrome-mac-x64.zip";
pub const SIZE: u64 = 207_117_913;
pub const SHA256: &str = "c6fcc2869b0d5a421e880d7bcdabe96e4261c4100e125fc4e4daf6346474efa6";
/// Top-level directory inside the archive.
pub const TOP: &str = "chrome-mac-x64";
/// App bundle directory inside [`TOP`].
pub const APP_BUNDLE: &str = "Google Chrome for Testing.app";
/// Executable path inside [`APP_BUNDLE`].
pub const APP_EXE_REL: &str = "Contents/MacOS/Google Chrome for Testing";
/// Path to the generated import report.
pub const IMPORTS_DOC: &str = "docs/macos/chrome-mac-imports.md";
/// Ext4 disk image written by `chrome-mac disk`.
pub const DISK_FILE: &str = "poly-chrome-mac-disk.img";
/// Where the app bundle is mounted inside the guest.
pub const APP_ON_DISK: &str = "Applications/Google Chrome for Testing.app";
/// Convenience symlink with no spaces so `poly.init=` can launch Chrome.
pub const INIT_SYMLINK: &str = "bin/chrome-mac";
/// Default Chrome command-line args for `--headless`.
pub const DEFAULT_HEADLESS_ARGS: &[&str] =
    &["--headless", "--disable-gpu", "--no-sandbox", "--dump-dom", "about:blank"];
/// Default guest memory and virtual CPUs.
pub const MEMORY: &str = "4G";
pub const CPUS: u32 = 4;
/// Default timeout in seconds for `chrome-mac run`.
pub const DEFAULT_SECONDS: u64 = 120;
/// Manifest file recording symlink entries `(rel, target)` on all hosts.
const SYMLINKS_FILE: &str = ".symlinks";
/// Manifest file recording POSIX modes `(octal, rel)` on all hosts.
const MODES_FILE: &str = ".modes";

/// LLVM IR triple and Mach-O link flags for stub dylibs.
const LLVM_TRIPLE: &str = "x86_64-apple-macosx13.0.0";
const LLVM_DATALAYOUT: &str = "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128";
const MIN_MACOS: &str = "13.0";
const STUB_LINK_FLAGS: &[&str] = &["-flavor", "darwin", "-arch", "x86_64", "-dylib", "-fixup_chains"];

/// `<main checkout>/target/chrome-mac/<version>/`, shared by worktrees and
/// matching `macimports.rs`.
pub fn cache_dir() -> PathBuf {
    let ntdll = crate::ntdll::cache_dir(&crate::root());
    ntdll.parent().map_or_else(|| crate::root().join("target"), Path::to_path_buf).join("chrome-mac").join(VERSION)
}

/// Directory containing the unpacked package (`Google Chrome for Testing.app` is inside it).
pub fn app_dir() -> PathBuf {
    cache_dir().join(TOP)
}

fn matches_zip(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() == SIZE) && crate::sha256::file(path).as_deref() == Some(SHA256)
}

/// Whether the package is downloaded and unpacked.
pub fn fetched() -> bool {
    cache_dir().join(".unpacked").is_file() && app_dir().join(APP_BUNDLE).join(APP_EXE_REL).is_file()
}

/// Validate a zip member relative path inside [`TOP`].
pub fn validate_member_rel(name: &str) -> Result<&str> {
    let rel = name.strip_prefix(&format!("{TOP}/")).ok_or_else(|| format!("{name}: outside {TOP}/"))?;
    let rel = rel.trim_end_matches('/');
    if rel.is_empty() {
        return Ok("");
    }
    if rel.split('/').any(|c| c.is_empty() || c == ".." || c.contains(':') || c.contains('\\')) {
        return Err(format!("{name}: an unsafe name"));
    }
    Ok(rel)
}

/// Download, verify, and unpack `chrome-mac-x64.zip` into [`cache_dir`].
pub fn fetch() -> Result<PathBuf> {
    let dir = cache_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if fetched() {
        return Ok(app_dir());
    }
    let zip = dir.join(FILE);
    if !matches_zip(&zip) {
        eprintln!("==> downloading {URL}");
        let partial = dir.join(format!("{FILE}.part"));
        let got = Command::new("curl")
            .args(["-fsSL", "--proto", "=https", "--tlsv1.2", "--retry", "3", "-o"])
            .arg(&partial)
            .arg(URL)
            .status();
        if !got.is_ok_and(|s| s.success()) {
            let _ = std::fs::remove_file(&partial);
            return Err(format!("downloading {URL} failed (needs `curl`)"));
        }
        std::fs::rename(&partial, &zip).map_err(|e| e.to_string())?;
    }
    if !matches_zip(&zip) {
        let got = crate::sha256::file(&zip).unwrap_or_default();
        let _ = std::fs::remove_file(&zip);
        return Err(format!("{FILE} is not the pinned file (SHA-256 {SHA256}, got {got}); removed"));
    }
    let bytes = std::fs::read(&zip).map_err(|e| format!("{}: {e}", zip.display()))?;
    let out = app_dir();
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    eprintln!("==> unpacking {} ({} MiB)", zip.display(), bytes.len() >> 20);
    let started = std::time::Instant::now();
    let members = crate::unzip::members(&bytes)?;
    let mut files = 0usize;
    let mut symlinks = Vec::new();
    let mut modes = Vec::new();
    for m in &members {
        if m.name.ends_with('/') {
            let rel = validate_member_rel(&m.name)?;
            if !rel.is_empty() {
                let d = out.join(rel);
                std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
            }
            continue;
        }
        let rel = validate_member_rel(&m.name)?;
        if rel.is_empty() {
            continue;
        }
        let data = crate::unzip::read(&bytes, m)?;
        if m.is_symlink() {
            let target = String::from_utf8(data).map_err(|_| format!("{rel}: non-UTF-8 symlink target"))?;
            symlinks.push((rel.to_string(), target));
            continue;
        }
        let path = out.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&path, &data).map_err(|e| format!("{}: {e}", path.display()))?;
        let mode = if m.mode != 0 { m.mode & 0o7777 } else { 0o644 };
        let _ = crate::hostfs::set_mode(&path, mode);
        modes.push((mode, rel.to_string()));
        files += 1;
    }
    let sym_text: String = symlinks.iter().fold(String::new(), |mut s, (rel, target)| {
        let _ = writeln!(s, "{rel}\t{target}");
        s
    });
    let mode_text: String = modes.iter().fold(String::new(), |mut s, (mode, rel)| {
        let _ = writeln!(s, "{mode:o}\t{rel}");
        s
    });
    std::fs::write(dir.join(SYMLINKS_FILE), sym_text).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(MODES_FILE), mode_text).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(".unpacked"), format!("{files} files, {} symlinks\n", symlinks.len()))
        .map_err(|e| e.to_string())?;
    eprintln!("==> {files} files, {} symlinks in {} ({:.0?})", symlinks.len(), out.display(), started.elapsed());
    Ok(out)
}

/// Read the recorded `(rel, target)` symlink manifest from [`cache_dir`].
fn read_symlinks(dir: &Path) -> Result<Vec<(String, String)>> {
    let path = dir.join(SYMLINKS_FILE);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some((rel, target)) = line.split_once('\t') {
            out.push((rel.to_string(), target.to_string()));
        }
    }
    Ok(out)
}

/// Read the recorded `rel -> mode` POSIX permission manifest from [`cache_dir`].
fn read_modes(dir: &Path) -> Result<BTreeMap<String, u16>> {
    let path = dir.join(MODES_FILE);
    if !path.is_file() {
        return Ok(BTreeMap::new());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = BTreeMap::new();
    for line in text.lines() {
        if let Some((oct, rel)) = line.split_once('\t')
            && let Ok(mode) = u16::from_str_radix(oct, 8)
        {
            out.insert(rel.to_string(), mode);
        }
    }
    Ok(out)
}

// ---- parsing docs/macos/chrome-mac-imports.md -----------------------------

/// One system library required by `chrome-x64`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibSpec {
    /// Install name (e.g. `/System/Library/Frameworks/CoreMIDI.framework/Versions/A/CoreMIDI`).
    pub install_name: String,
    /// Whether it is linked via `LC_LOAD_WEAK_DYLIB`.
    pub weak: bool,
    /// All distinct Mach-O symbol names imported from it (with leading `_`).
    pub symbols: BTreeSet<String>,
}

/// Parse all `chrome-x64` system libraries and their imported symbol names from
/// the markdown report (`docs/macos/chrome-mac-imports.md`).
pub fn parse_imports_doc(md: &str) -> Result<BTreeMap<String, LibSpec>> {
    let mut libs: BTreeMap<String, LibSpec> = BTreeMap::new();
    let x64_start = md.find("## chrome-x64 (").ok_or("chrome-mac-imports.md: missing `## chrome-x64 (` section")?;
    let x64_body = &md[x64_start..];
    let x64_end = x64_body.find("\n## chrome-arm64 (").unwrap_or(x64_body.len());
    let x64_section = &x64_body[..x64_end];

    // 1. Parse the system libraries table.
    let table_start = x64_section
        .find("### System libraries and frameworks")
        .ok_or("chrome-mac-imports.md: missing system libraries table")?;
    for line in x64_section[table_start..].lines().skip(1) {
        if line.starts_with("### ") {
            break;
        }
        let line = line.trim();
        if !line.starts_with("| `/") {
            continue;
        }
        let cols: Vec<&str> = line.split('|').map(str::trim).collect();
        if cols.len() < 4 {
            continue;
        }
        let install_name = cols[1].trim_matches('`').to_string();
        let weak = cols[2] == "weak";
        libs.entry(install_name.clone()).or_insert(LibSpec { install_name, weak, symbols: BTreeSet::new() });
    }

    // 2. Parse the symbol lists for `chrome-x64`.
    let sym_header = "## The symbols, by area and library (chrome-x64 (";
    let sym_start = md.find(sym_header).ok_or("chrome-mac-imports.md: missing chrome-x64 symbol lists")?;
    let sym_body = &md[sym_start..];
    let sym_end = sym_body.find("\n## chrome-arm64 (").unwrap_or(sym_body.len());
    let mut current_lib: Option<String> = None;
    for line in sym_body[..sym_end].lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("<details><summary><code>")
            && let Some((lib, _)) = rest.split_once("</code>")
        {
            current_lib = Some(lib.to_string());
            libs.entry(lib.to_string()).or_insert(LibSpec {
                install_name: lib.to_string(),
                weak: false,
                symbols: BTreeSet::new(),
            });
            continue;
        }
        if trimmed == "</details>" {
            current_lib = None;
            continue;
        }
        if let Some(lib) = &current_lib
            && let Some(rest) = trimmed.strip_prefix("- `")
            && let Some((sym, _)) = rest.split_once('`')
            && !sym.is_empty()
            && let Some(spec) = libs.get_mut(lib)
        {
            spec.symbols.insert(sym.to_string());
        }
    }

    if libs.is_empty() {
        return Err("chrome-mac-imports.md: parsed 0 system libraries".into());
    }
    Ok(libs)
}

/// Short human-readable library/framework name for `stub: <framework>: <symbol>`.
pub fn short_lib_name(install_name: &str) -> String {
    if let Some(i) = install_name.find(".framework/") {
        let start = install_name[..i].rfind('/').map_or(0, |s| s + 1);
        return install_name[start..i].to_string();
    }
    let file = install_name.rsplit('/').next().unwrap_or(install_name);
    file.strip_suffix(".dylib").unwrap_or(file).to_string()
}

/// Classify obvious Mach-O data symbols so they are emitted in `__DATA` rather
/// than as executable code stubs.
pub fn is_data_symbol(sym: &str) -> bool {
    const DATA_PREFIXES: &[&str] = &[
        "_OBJC_CLASS_$_",
        "_OBJC_METACLASS_$_",
        "_OBJC_EHTYPE_$_",
        "_OBJC_IVAR_$_",
        "_kCF",
        "_kCG",
        "_kCI",
        "_kCA",
        "_kCM",
        "_kCV",
        "_kCT",
        "_kVT",
        "_kIO",
        "_kSC",
        "_kSec",
        "_kUT",
        "_kNW",
        "_kOD",
        "_kDA",
        "_kAX",
        "_kLS",
        "_kMD",
        "_kML",
        "_kMA",
        "_kAV",
        "_kAudio",
        "_kMIDI",
        "_kGC",
        "_kUN",
        "_kCH",
        "_VNBarcodeSymbology",
        "_APP_SANDBOX_",
        "__DefaultRuneLocale",
        "__NSConcreteGlobalBlock",
        "__NSConcreteStackBlock",
        "__dispatch_main_q",
        "__dispatch_source_type_",
        "__os_log_default",
        "___stack_chk_guard",
        "___stderrp",
        "___stdinp",
        "___stdoutp",
        "_daylight",
        "_environ",
        "_in6addr_",
        "_optarg",
        "_optind",
        "_NDR_record",
    ];
    if DATA_PREFIXES.iter().any(|p| sym.starts_with(p)) {
        return true;
    }
    if sym.starts_with("_NS") && sym.ends_with("Notification") {
        return true;
    }
    false
}

/// Escape bytes for an LLVM IR string literal (`c"..."`).
fn llvm_escape(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        match b {
            b'\\' => out.push_str("\\5C"),
            b'"' => out.push_str("\\22"),
            0x20..=0x7E => out.push(b as char),
            _ => {
                let _ = write!(out, "\\{b:02X}");
            }
        }
    }
    out
}

/// Emit LLVM IR (`x86_64-apple-macosx13.0.0`) for a stub dylib exporting
/// `symbols` under framework name `framework`.
///
/// Function stubs log `stub: <framework>: <symbol>\n` once (guarded by an
/// atomic flag) via the raw Darwin `write(2, msg, len)` syscall (so stub
/// dylibs have zero runtime dependency on `libSystem.B.dylib`) and return 0.
/// Obvious data symbols are emitted as zero-initialized globals in `__DATA`.
pub fn generate_stub_ir(framework: &str, symbols: &[String]) -> String {
    let mut ir = String::new();
    let _ = writeln!(ir, "target datalayout = \"{LLVM_DATALAYOUT}\"");
    let _ = writeln!(ir, "target triple = \"{LLVM_TRIPLE}\"");
    let _ = writeln!(ir);

    let has_fn = symbols.iter().any(|s| !is_data_symbol(s));
    if has_fn {
        // Darwin x86_64 SYS_write = 0x2000000 | 4 = 33554436.
        let _ = writeln!(
            ir,
            "define internal void @poly_stub_log(ptr %msg, i64 %len) {{\n\
               %r = call {{ i64, i64, i64, i64 }} asm sideeffect \"syscall\", \
                 \"={{rax}},={{rdi}},={{rsi}},={{rdx}},{{rax}},{{rdi}},{{rsi}},{{rdx}},~{{rcx}},~{{r11}},~{{cc}},~{{memory}}\"\
                 (i64 33554436, i64 2, ptr %msg, i64 %len)\n\
               ret void\n\
             }}\n"
        );
    }

    let mut objc_classes: Vec<String> = Vec::new();
    let mut objc_metaclasses: BTreeSet<String> = BTreeSet::new();
    for sym in symbols {
        if let Some(name) = sym.strip_prefix("_OBJC_METACLASS_$_") {
            objc_metaclasses.insert(name.to_string());
        }
    }
    let has_objc_class = symbols.iter().any(|s| s.starts_with("_OBJC_CLASS_$_"));
    if has_objc_class {
        let _ = writeln!(ir, "%objc_ro = type {{ i32, i32, i32, i32, ptr, ptr, ptr, ptr, ptr, ptr, ptr }}");
        let _ = writeln!(ir, "%objc_cls = type {{ ptr, ptr, ptr, ptr, ptr }}\n");
    }

    let mut emitted_metas: BTreeSet<String> = BTreeSet::new();
    for (idx, sym) in symbols.iter().enumerate() {
        let escaped_sym = llvm_escape(sym.as_bytes());
        if let Some(cls_name) = sym.strip_prefix("_OBJC_CLASS_$_") {
            let name_bytes = [cls_name.as_bytes(), b"\0"].concat();
            let name_len = name_bytes.len();
            let name_esc = llvm_escape(&name_bytes);
            let meta_sym = if objc_metaclasses.contains(cls_name) {
                emitted_metas.insert(cls_name.to_string());
                format!("@\"\\01_OBJC_METACLASS_$_{}\"", llvm_escape(cls_name.as_bytes()))
            } else {
                format!("@objc_meta_{idx}")
            };
            let meta_linkage = if objc_metaclasses.contains(cls_name) { "" } else { "internal " };
            let _ = writeln!(ir, "@objc_name_{idx} = private unnamed_addr constant [{name_len} x i8] c\"{name_esc}\"");
            let _ = writeln!(
                ir,
                "@objc_ro_{idx} = internal constant %objc_ro {{ i32 8388608, i32 8, i32 8, i32 0, ptr null, ptr @objc_name_{idx}, ptr null, ptr null, ptr null, ptr null, ptr null }}, align 8"
            );
            let _ = writeln!(
                ir,
                "@objc_mro_{idx} = internal constant %objc_ro {{ i32 8388609, i32 40, i32 40, i32 0, ptr null, ptr @objc_name_{idx}, ptr null, ptr null, ptr null, ptr null, ptr null }}, align 8"
            );
            let _ = writeln!(
                ir,
                "{meta_sym} = {meta_linkage}global %objc_cls {{ ptr {meta_sym}, ptr null, ptr null, ptr null, ptr @objc_mro_{idx} }}, align 8"
            );
            let _ = writeln!(
                ir,
                "@\"\\01{escaped_sym}\" = global %objc_cls {{ ptr {meta_sym}, ptr null, ptr null, ptr null, ptr @objc_ro_{idx} }}, align 8"
            );
            objc_classes.push(format!("ptr @\"\\01{escaped_sym}\""));
            continue;
        }
        if let Some(cls_name) = sym.strip_prefix("_OBJC_METACLASS_$_")
            && emitted_metas.contains(cls_name)
        {
            continue;
        }
        if is_data_symbol(sym) {
            let _ = writeln!(ir, "@\"\\01{escaped_sym}\" = global [64 x i8] zeroinitializer, align 8");
            continue;
        }
        let msg = format!("stub: {framework}: {sym}\n");
        let msg_len = msg.len();
        let msg_esc = llvm_escape(msg.as_bytes());
        let _ = writeln!(ir, "@logged_{idx} = internal global i8 0");
        let _ = writeln!(ir, "@msg_{idx} = private unnamed_addr constant [{msg_len} x i8] c\"{msg_esc}\"");
        let _ = writeln!(
            ir,
            "define i64 @\"\\01{escaped_sym}\"(...) {{\n\
             entry:\n\
               %was = atomicrmw xchg ptr @logged_{idx}, i8 1 seq_cst\n\
               %first = icmp eq i8 %was, 0\n\
               br i1 %first, label %log, label %done\n\
             log:\n\
               call void @poly_stub_log(ptr @msg_{idx}, i64 {msg_len})\n\
               br label %done\n\
             done:\n\
               ret i64 0\n\
             }}\n"
        );
    }

    if !objc_classes.is_empty() {
        let n = objc_classes.len();
        let list = objc_classes.join(", ");
        let _ = writeln!(
            ir,
            "@stub_objc_classlist = internal global [{n} x ptr] [{list}], section \"__DATA,__objc_classlist,regular,no_dead_strip\", align 8"
        );
        let _ = writeln!(
            ir,
            "@llvm.used = appending global [1 x ptr] [ptr @stub_objc_classlist], section \"llvm.metadata\""
        );
    }

    ir
}

/// Locate a tool (`rust-lld` or `llc`) shipped inside the active Rust toolchain.
fn rust_tool(base: &str) -> Result<PathBuf> {
    let rustc = |arg: &str| -> Result<String> {
        let o = Command::new("rustc").args(arg.split(' ')).output().map_err(|e| format!("rustc: {e}"))?;
        if !o.status.success() {
            return Err(format!("rustc {arg} failed"));
        }
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    };
    let sysroot = rustc("--print sysroot")?.trim().to_string();
    let host =
        rustc("-vV")?.lines().find_map(|l| l.strip_prefix("host: ").map(str::to_string)).ok_or("rustc -vV: no host")?;
    let exe = if cfg!(windows) { format!("{base}.exe") } else { base.to_string() };
    let path = PathBuf::from(sysroot).join("lib/rustlib").join(host).join("bin").join(&exe);
    if !path.is_file() {
        return Err(format!("{} not found (expected in the Rust toolchain bin directory)", path.display()));
    }
    Ok(path)
}

/// Toolchain binaries and scratch directory used to build stub dylibs.
struct StubTools<'a> {
    llc: &'a Path,
    lld: &'a Path,
    work_dir: &'a Path,
    sysroot: &'a Path,
}

/// Compile LLVM IR to an x86_64 Mach-O object file with `llc` and link it into
/// a Mach-O dylib with `rust-lld -flavor darwin`.
fn compile_and_link_stub(
    tools: &StubTools<'_>,
    stem: &str,
    install_name: &str,
    symbols: &[String],
    reexports: &[PathBuf],
    out_path: &Path,
) -> Result {
    let framework = short_lib_name(install_name);
    let ir = generate_stub_ir(&framework, symbols);
    let ll = tools.work_dir.join(format!("{stem}.ll"));
    let obj = tools.work_dir.join(format!("{stem}.o"));
    std::fs::write(&ll, ir).map_err(|e| format!("{}: {e}", ll.display()))?;

    let llc_out = Command::new(tools.llc)
        .args(["-filetype=obj", "-mtriple", LLVM_TRIPLE, "-mcpu=x86-64"])
        .arg(&ll)
        .arg("-o")
        .arg(&obj)
        .output()
        .map_err(|e| format!("llc: {e}"))?;
    if !llc_out.status.success() {
        return Err(format!("llc failed for {install_name}: {}", String::from_utf8_lossy(&llc_out.stderr).trim()));
    }

    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let mut cmd = Command::new(tools.lld);
    cmd.args(STUB_LINK_FLAGS)
        .args(["-platform_version", "macos", MIN_MACOS, MIN_MACOS])
        .args(["-install_name", install_name])
        .args(["-compatibility_version", "1", "-current_version", "1"])
        .arg("-syslibroot")
        .arg(tools.sysroot)
        .arg(&obj);
    for r in reexports {
        cmd.arg("-reexport_library").arg(r);
    }
    cmd.arg("-o").arg(out_path);
    let lld_out = cmd.output().map_err(|e| format!("rust-lld: {e}"))?;
    if !lld_out.status.success() {
        return Err(format!("rust-lld failed for {install_name}: {}", String::from_utf8_lossy(&lld_out.stderr).trim()));
    }
    Ok(())
}

/// Collect all exported symbol names of a Mach-O dylib (following re-exports
/// within `by_install_name`).
fn exported_symbols_of(bytes: &[u8]) -> Result<BTreeSet<String>> {
    let m = MachO::parse(bytes).map_err(|e| format!("not a Mach-O file: {e:?}"))?;
    let mut out = BTreeSet::new();
    if let Some(ex) = m.exports().map_err(|e| format!("exports: {e:?}"))? {
        ex.walk(|name, _| {
            out.insert(String::from_utf8_lossy(name).into_owned());
            ControlFlow::Continue(())
        })
        .map_err(|e| format!("export trie: {e:?}"))?;
    }
    Ok(out)
}

/// Patch the `LC_ID_DYLIB` install name in a thin 64-bit Mach-O binary in
/// place, provided `new_name.len() <= old_name.len()`.
pub fn patch_install_name(bytes: &mut [u8], new_name: &str) -> Result {
    const MH_MAGIC_64: u32 = 0xfeed_facf;
    const LC_ID_DYLIB: u32 = 0x0d;
    if bytes.len() < 32 {
        return Err("Mach-O too short".into());
    }
    let magic = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
    if magic != MH_MAGIC_64 {
        return Err(format!("expected MH_MAGIC_64, got {magic:#x}"));
    }
    let ncmds = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) as usize;
    let sizeofcmds = u32::from_le_bytes(bytes[20..24].try_into().unwrap()) as usize;
    let mut off = 32usize;
    let end = off.checked_add(sizeofcmds).filter(|&e| e <= bytes.len()).ok_or("load commands out of bounds")?;
    for _ in 0..ncmds {
        if off + 8 > end {
            return Err("truncated load command".into());
        }
        let cmd = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
        let cmdsize = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().unwrap()) as usize;
        if cmdsize < 8 || off + cmdsize > end {
            return Err("invalid load command size".into());
        }
        if cmd == LC_ID_DYLIB {
            if cmdsize < 24 {
                return Err("truncated LC_ID_DYLIB".into());
            }
            let name_off = u32::from_le_bytes(bytes[off + 8..off + 12].try_into().unwrap()) as usize;
            if name_off >= cmdsize {
                return Err("LC_ID_DYLIB name offset out of range".into());
            }
            let field = &mut bytes[off + name_off..off + cmdsize];
            let old_len = field.iter().position(|&b| b == 0).unwrap_or(field.len());
            if new_name.len() > old_len {
                return Err(format!("new install name {new_name:?} ({} B) exceeds slot ({old_len} B)", new_name.len()));
            }
            field.fill(0);
            field[..new_name.len()].copy_from_slice(new_name.as_bytes());
            return Ok(());
        }
        off += cmdsize;
    }
    Err("no LC_ID_DYLIB found".into())
}

/// Patch a matching `LC_LOAD_DYLIB` / `LC_REEXPORT_DYLIB` dependency path in a
/// thin 64-bit Mach-O binary in place, provided `new_dep.len() <= old_dep.len()`.
fn patch_dylib_dep(bytes: &mut [u8], old_dep: &str, new_dep: &str) -> Result {
    const MH_MAGIC_64: u32 = 0xfeed_facf;
    const LC_LOAD_DYLIB: u32 = 0x0c;
    const LC_REEXPORT_DYLIB: u32 = 0x8000_001f;
    if bytes.len() < 32 {
        return Err("Mach-O too short".into());
    }
    let magic = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
    if magic != MH_MAGIC_64 {
        return Err(format!("expected MH_MAGIC_64, got {magic:#x}"));
    }
    let ncmds = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) as usize;
    let sizeofcmds = u32::from_le_bytes(bytes[20..24].try_into().unwrap()) as usize;
    let mut off = 32usize;
    let end = off.checked_add(sizeofcmds).filter(|&e| e <= bytes.len()).ok_or("load commands out of bounds")?;
    for _ in 0..ncmds {
        if off + 8 > end {
            return Err("truncated load command".into());
        }
        let cmd = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
        let cmdsize = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().unwrap()) as usize;
        if cmdsize < 8 || off + cmdsize > end {
            return Err("invalid load command size".into());
        }
        if (cmd == LC_LOAD_DYLIB || cmd == LC_REEXPORT_DYLIB) && cmdsize >= 24 {
            let name_off = u32::from_le_bytes(bytes[off + 8..off + 12].try_into().unwrap()) as usize;
            if name_off < cmdsize {
                let field = &mut bytes[off + name_off..off + cmdsize];
                let old_len = field.iter().position(|&b| b == 0).unwrap_or(field.len());
                if &field[..old_len] == old_dep.as_bytes() {
                    if new_dep.len() > old_len {
                        return Err(format!("new dep {new_dep:?} exceeds {old_dep:?}"));
                    }
                    field.fill(0);
                    field[..new_dep.len()].copy_from_slice(new_dep.as_bytes());
                }
            }
        }
        off += cmdsize;
    }
    Ok(())
}

/// A staged macOS system library or framework.
#[derive(Clone, Debug)]
pub struct StagedLib {
    /// Guest path without leading `/` (e.g. `usr/lib/libSystem.B.dylib`).
    pub path: String,
    pub bytes: Vec<u8>,
}

/// Result of staging Poly's real dylibs + generated Mach-O stub dylibs.
pub struct StagedSystem {
    pub files: Vec<StagedLib>,
    pub symlinks: Vec<(String, String)>,
    pub real_libs: usize,
    pub stub_libs: usize,
    pub wrapped_libs: usize,
    pub real_symbols: usize,
    pub stub_symbols: usize,
    /// Per-real-framework summary: `(name, real_provided, total_imported)`.
    pub real_breakdown: Vec<(String, usize, usize)>,
}

/// One real Poly macOS dylib loaded for staging (and optional wrapping).
struct RealFramework {
    stem: String,
    install: String,
    real_install: String,
    rel: String,
    bytes: Vec<u8>,
    exports: BTreeSet<String>,
}

fn load_real_framework(
    stem: &str,
    install: &str,
    real_install: &str,
    loaded: (String, Vec<u8>),
) -> Result<RealFramework> {
    debug_assert!(real_install.len() <= install.len(), "real_install {real_install:?} longer than install {install:?}");
    let (rel, bytes) = loaded;
    let exports = exported_symbols_of(&bytes)?;
    Ok(RealFramework {
        stem: stem.to_string(),
        install: install.to_string(),
        real_install: real_install.to_string(),
        rel,
        bytes,
        exports,
    })
}

/// Stage Poly's real macOS dylibs and generate Mach-O stub dylibs for all
/// remaining libraries and missing symbols in `docs/macos/chrome-mac-imports.md`.
pub fn stage_system(work_dir: &Path) -> Result<StagedSystem> {
    let md_path = crate::root().join(IMPORTS_DOC);
    let md = std::fs::read_to_string(&md_path).map_err(|e| format!("{}: {e}", md_path.display()))?;
    let specs = parse_imports_doc(&md)?;
    stage_system_for(&specs, work_dir)
}

/// Stage real dylibs and generate stubs for an explicit `LibSpec` map.
pub fn stage_system_for(specs: &BTreeMap<String, LibSpec>, work_dir: &Path) -> Result<StagedSystem> {
    let llc = rust_tool("llc")?;
    let lld = rust_tool("rust-lld")?;
    let _ = std::fs::remove_dir_all(work_dir);
    std::fs::create_dir_all(work_dir).map_err(|e| format!("{}: {e}", work_dir.display()))?;
    let sysroot = work_dir.join("sysroot");
    std::fs::create_dir_all(&sysroot).map_err(|e| format!("{}: {e}", sysroot.display()))?;

    let mut files: Vec<StagedLib> = Vec::new();
    let mut symlinks: Vec<(String, String)> = Vec::new();
    let mut seen_fw_links = BTreeSet::new();
    let mut real_libs = 0usize;
    let mut stub_libs = 0usize;
    let mut wrapped_libs = 0usize;
    let mut real_symbols = 0usize;
    let mut stub_symbols = 0usize;
    let mut real_breakdown: Vec<(String, usize, usize)> = Vec::new();

    // 1. Gather Poly's real libSystem (all 7 sub-libraries including
    //    libdispatch.dylib and libsystem_blocks.dylib + umbrella).
    let libsys = crate::libsystem::tree_files()?;
    let mut libsys_sub_paths = Vec::new();
    let mut libsys_exports = BTreeSet::new();
    for (rel, bytes) in &libsys {
        let dest = sysroot.join(rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&dest, bytes).map_err(|e| format!("{}: {e}", dest.display()))?;
        if rel != "usr/lib/libSystem.B.dylib" {
            libsys_sub_paths.push(dest);
            libsys_exports.extend(exported_symbols_of(bytes)?);
            files.push(StagedLib { path: rel.clone(), bytes: bytes.clone() });
        }
    }
    real_libs += 1;

    // 2. All other real Poly macOS runtime libraries and frameworks (25 total).
    let mut real_frameworks = vec![
        load_real_framework(
            "libobjc",
            "/usr/lib/libobjc.A.dylib",
            "/usr/lib/libobjc.R.dylib",
            crate::libobjc::tree_file()?,
        )?,
        load_real_framework(
            "CoreFoundation",
            crate::corefoundation::INSTALL,
            "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CFReal",
            crate::corefoundation::tree_file()?,
        )?,
        load_real_framework(
            "Foundation",
            crate::foundation::INSTALL,
            "/System/Library/Frameworks/Foundation.framework/Versions/C/FoundReal",
            crate::foundation::tree_file()?,
        )?,
        load_real_framework(
            "IOSurface",
            crate::macfw::IOSURFACE.install,
            "/System/Library/Frameworks/IOSurface.framework/Versions/A/IOSurfR",
            crate::macfw::tree_file(&crate::macfw::IOSURFACE)?,
        )?,
        load_real_framework(
            "CoreGraphics",
            crate::macfw::COREGRAPHICS.install,
            "/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CGReal",
            crate::macfw::tree_file(&crate::macfw::COREGRAPHICS)?,
        )?,
        load_real_framework(
            "CoreText",
            crate::macfw::CORETEXT.install,
            "/System/Library/Frameworks/CoreText.framework/Versions/A/CTReal",
            crate::macfw::tree_file(&crate::macfw::CORETEXT)?,
        )?,
        load_real_framework(
            "IOKit",
            crate::macfw::IOKIT.install,
            "/System/Library/Frameworks/IOKit.framework/Versions/A/IOR",
            crate::macfw::tree_file(&crate::macfw::IOKIT)?,
        )?,
        load_real_framework(
            "Security",
            crate::macfw::SECURITY.install,
            "/System/Library/Frameworks/Security.framework/Versions/A/SecReal",
            crate::macfw::tree_file(&crate::macfw::SECURITY)?,
        )?,
        load_real_framework(
            "SystemConfiguration",
            crate::macfw::SYSTEMCONFIGURATION.install,
            "/System/Library/Frameworks/SystemConfiguration.framework/Versions/A/SCReal",
            crate::macfw::tree_file(&crate::macfw::SYSTEMCONFIGURATION)?,
        )?,
        load_real_framework(
            "CoreServices",
            crate::macfw::CORESERVICES.install,
            "/System/Library/Frameworks/CoreServices.framework/Versions/A/CSReal",
            crate::macfw::tree_file(&crate::macfw::CORESERVICES)?,
        )?,
        load_real_framework(
            "AppKit",
            crate::appkit::INSTALL,
            "/System/Library/Frameworks/AppKit.framework/Versions/C/AKReal",
            crate::appkit::tree_file()?,
        )?,
        load_real_framework(
            "QuartzCore",
            crate::quartzcore::INSTALL,
            "/System/Library/Frameworks/QuartzCore.framework/Versions/A/CAReal",
            crate::quartzcore::tree_file()?,
        )?,
    ];
    for group in [
        crate::macfw_media::tree_files()?,
        crate::macfw_net::tree_files()?,
        crate::macfw_av::tree_files()?,
        crate::macfw_sys::tree_files()?,
        crate::macfw_extra::tree_files()?,
    ] {
        for (rel, bytes) in group {
            let install = format!("/{rel}");
            let stem = short_lib_name(&install);
            let real_install = match install.rsplit_once('/') {
                Some((dir, name)) => {
                    let base = name.strip_prefix("lib").unwrap_or(name);
                    let tag = &base[..base.len().min(4)];
                    let candidate = format!("{dir}/{tag}R");
                    if candidate.len() <= install.len() { candidate } else { format!("{dir}/R") }
                }
                None => install.clone(),
            };
            real_frameworks.push(load_real_framework(&stem, &install, &real_install, (rel, bytes))?);
        }
    }
    // When CoreFoundation is wrapped (because real macOS places bridged
    // Foundation ObjC classes like `NSArray`, `NSDictionary`, `NSUserDefaults`
    // in CoreFoundation while Poly defines them in Foundation), retarget
    // Foundation's CoreFoundation dependency to `CFReal` so `CoreFoundation`
    // can cleanly `-reexport_library` both `CFReal` and `Foundation` with a
    // strict acyclic DAG (`CoreFoundation -> Foundation -> CFReal`).
    let cf_needs_wrap = real_frameworks.iter().find(|fw| fw.install == crate::corefoundation::INSTALL).and_then(|cf| {
        let spec = specs.get(crate::corefoundation::INSTALL)?;
        spec.symbols.iter().any(|s| !cf.exports.contains(s)).then(|| cf.real_install.clone())
    });
    if let Some(cf_real) = cf_needs_wrap
        && let Some(found) = real_frameworks.iter_mut().find(|fw| fw.install == crate::foundation::INSTALL)
    {
        patch_dylib_dep(&mut found.bytes, crate::corefoundation::INSTALL, &cf_real)?;
    }

    real_libs += real_frameworks.len();
    let real_by_install: BTreeMap<&str, &RealFramework> =
        real_frameworks.iter().map(|fw| (fw.install.as_str(), fw)).collect();

    let mut add_framework_symlinks = |install_name: &str| {
        if let Some((fw_dir, rest)) = install_name.trim_start_matches('/').split_once(".framework/Versions/")
            && let Some((ver, name)) = rest.split_once('/')
            && seen_fw_links.insert(fw_dir.to_string())
        {
            symlinks.push((format!("{fw_dir}.framework/Versions/Current"), ver.to_string()));
            symlinks.push((format!("{fw_dir}.framework/{name}"), format!("Versions/Current/{name}")));
        }
    };

    let tools = StubTools { llc: &llc, lld: &lld, work_dir, sysroot: &sysroot };
    for (idx, (install, spec)) in specs.iter().enumerate() {
        let rel = install.trim_start_matches('/');
        add_framework_symlinks(install);

        if install == "/usr/lib/libSystem.B.dylib" {
            let missing: Vec<String> = spec.symbols.iter().filter(|s| !libsys_exports.contains(*s)).cloned().collect();
            let provided = spec.symbols.len() - missing.len();
            real_symbols += provided;
            real_breakdown.push(("libSystem.B".into(), provided, spec.symbols.len()));
            if missing.is_empty() {
                if let Some((_, b)) = libsys.iter().find(|(p, _)| p == "usr/lib/libSystem.B.dylib") {
                    files.push(StagedLib { path: rel.to_string(), bytes: b.clone() });
                }
            } else {
                let out = sysroot.join(rel);
                compile_and_link_stub(&tools, "wrap_libSystem", install, &missing, &libsys_sub_paths, &out)?;
                let bytes = std::fs::read(&out).map_err(|e| format!("{}: {e}", out.display()))?;
                files.push(StagedLib { path: rel.to_string(), bytes });
                wrapped_libs += 1;
                stub_symbols += missing.len();
            }
            continue;
        }

        if let Some(fw) = real_by_install.get(install.as_str()) {
            // Real macOS places bridged Foundation ObjC classes (`NSArray`,
            // `NSDictionary`, `NSUserDefaults`, `NSURL`, ...) in CoreFoundation;
            // Poly implements them in `Foundation`. Re-export `Foundation` from
            // `CoreFoundation`'s wrapper so binaries importing those classes from
            // CoreFoundation bind to the real ObjC classes instead of zero stubs.
            let mut extra_reexports: Vec<PathBuf> = Vec::new();
            let mut extra_exports: BTreeSet<&str> = BTreeSet::new();
            if install == crate::corefoundation::INSTALL
                && let Some(found) = real_by_install.get(crate::foundation::INSTALL)
            {
                let found_path = sysroot.join(&found.rel);
                if let Some(p) = found_path.parent() {
                    std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
                }
                std::fs::write(&found_path, &found.bytes).map_err(|e| format!("{}: {e}", found_path.display()))?;
                extra_reexports.push(found_path);
                for sym in &found.exports {
                    extra_exports.insert(sym.as_str());
                }
            }
            let missing: Vec<String> = spec
                .symbols
                .iter()
                .filter(|s| !fw.exports.contains(*s) && !extra_exports.contains(s.as_str()))
                .cloned()
                .collect();
            let provided = spec.symbols.len() - missing.len();
            real_symbols += provided;
            real_breakdown.push((fw.stem.clone(), provided, spec.symbols.len()));
            if missing.is_empty() && extra_reexports.is_empty() {
                files.push(StagedLib { path: fw.rel.clone(), bytes: fw.bytes.clone() });
            } else {
                let mut patched = fw.bytes.clone();
                patch_install_name(&mut patched, &fw.real_install)?;
                let real_rel = fw.real_install.trim_start_matches('/');
                let real_path = sysroot.join(real_rel);
                if let Some(p) = real_path.parent() {
                    std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
                }
                std::fs::write(&real_path, &patched).map_err(|e| format!("{}: {e}", real_path.display()))?;
                files.push(StagedLib { path: real_rel.to_string(), bytes: patched });

                let mut reexports = vec![real_path];
                reexports.extend(extra_reexports);
                let out = sysroot.join(rel);
                let stem = format!("wrap_{}", fw.stem);
                compile_and_link_stub(&tools, &stem, install, &missing, &reexports, &out)?;
                let bytes = std::fs::read(&out).map_err(|e| format!("{}: {e}", out.display()))?;
                files.push(StagedLib { path: rel.to_string(), bytes });
                wrapped_libs += 1;
                stub_symbols += missing.len();
            }
            continue;
        }

        // Pure stub dylib for every remaining framework / system library.
        let symbols: Vec<String> = spec.symbols.iter().cloned().collect();
        let out = sysroot.join(rel);
        let stem = format!("stub_{idx:02}_{}", short_lib_name(install));
        compile_and_link_stub(&tools, &stem, install, &symbols, &[], &out)?;
        let bytes = std::fs::read(&out).map_err(|e| format!("{}: {e}", out.display()))?;
        files.push(StagedLib { path: rel.to_string(), bytes });
        stub_libs += 1;
        stub_symbols += symbols.len();
    }

    // Also include any real framework not present in `specs` (e.g. partial unit test).
    for fw in &real_frameworks {
        if !specs.contains_key(&fw.install) {
            files.push(StagedLib { path: fw.rel.clone(), bytes: fw.bytes.clone() });
        }
    }

    symlinks.push(("usr/lib/libSystem.dylib".into(), "libSystem.B.dylib".into()));

    Ok(StagedSystem { files, symlinks, real_libs, stub_libs, wrapped_libs, real_symbols, stub_symbols, real_breakdown })
}

/// Write a staged system tree to a host directory (`chrome-mac stubs --out DIR`).
fn write_staged_to_dir(staged: &StagedSystem, out: &Path) -> Result {
    for lib in &staged.files {
        let dest = out.join(&lib.path);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&dest, &lib.bytes).map_err(|e| format!("{}: {e}", dest.display()))?;
        let _ = crate::hostfs::set_mode(&dest, 0o755);
    }
    Ok(())
}

// ---- disk assembly --------------------------------------------------------

/// Build the `RootTree` containing Chrome `.app`, staged system dylibs and
/// frameworks, standard directories, and a space-free `bin/chrome-mac` symlink.
pub fn build_tree(staged: &StagedSystem) -> Result<crate::rootdisk::RootTree> {
    let app = fetch()?;
    let cache = cache_dir();
    let symlinks = read_symlinks(&cache)?;
    let modes = read_modes(&cache)?;

    let mut tree = crate::rootdisk::RootTree::default();
    for dir in ["bin", "etc", "tmp", "var/tmp", "Users/poly", "Applications", "usr/lib", "System/Library/Frameworks"] {
        tree.dir(dir, 0o755);
    }
    tree.dir("tmp", 0o1777);

    // Stage Chrome `.app` files with their recorded POSIX modes.
    let bundle_dir = app.join(APP_BUNDLE);
    for (rel, path) in crate::chromewin::walk(&bundle_dir)? {
        let manifest_rel = format!("{APP_BUNDLE}/{rel}");
        let mode = modes.get(&manifest_rel).copied().unwrap_or(0o644);
        let meta = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        tree.host_file(&format!("{APP_ON_DISK}/{rel}"), mode, &path, crate::hostfs::mtime(&meta));
    }

    // Preserve all bundle symlinks from the archive manifest.
    let prefix = format!("{APP_BUNDLE}/");
    for (rel, target) in symlinks {
        if let Some(inner) = rel.strip_prefix(&prefix) {
            tree.symlink(&format!("{APP_ON_DISK}/{inner}"), &target);
        }
    }

    // Space-free convenience symlink for `poly.init=`.
    tree.symlink(INIT_SYMLINK, &format!("/{APP_ON_DISK}/{APP_EXE_REL}"));

    // Stage system dylibs and frameworks.
    for lib in &staged.files {
        tree.file(&lib.path, 0o755, &lib.bytes);
    }
    for (link, target) in &staged.symlinks {
        tree.symlink(link, target);
    }

    Ok(tree)
}

/// Build (or reuse) `target/poly-chrome-mac-disk.img`.
pub fn disk(fresh: bool) -> Result<PathBuf> {
    let image = crate::root().join("target").join(DISK_FILE);
    let stamp = image.with_extension("stamp");
    let work_dir = crate::root().join("target").join("chrome-mac-stubs");
    let staged = stage_system(&work_dir)?;
    eprintln!(
        "==> staged macOS system: {} real ({} real syms), {} wrapped (+{} stub syms), {} stub-only libraries",
        staged.real_libs, staged.real_symbols, staged.wrapped_libs, staged.stub_symbols, staged.stub_libs
    );
    let mut parts: Vec<&[u8]> = vec![VERSION.as_bytes()];
    for f in &staged.files {
        parts.push(f.path.as_bytes());
        parts.push(&f.bytes);
    }
    let print = crate::chromewin::fingerprint(&parts);
    if !fresh && image.exists() && std::fs::read_to_string(&stamp).is_ok_and(|s| s.trim() == print) {
        return Ok(image);
    }
    let tree = build_tree(&staged)?;
    let started = std::time::Instant::now();
    crate::rootdisk::write_image_poly_ext2(&tree, &image)?;
    std::fs::write(&stamp, &print).map_err(|e| format!("{}: {e}", stamp.display()))?;
    eprintln!("==> chrome-mac disk {} ({} entries, {:.0?})", image.display(), tree.entries.len(), started.elapsed());
    Ok(image)
}

// ---- serial log summary ---------------------------------------------------

/// Parsed diagnostics from a `chrome-mac run` serial log.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RunSummary {
    /// Unique `stub: <framework>: <symbol>` hits in order of first appearance.
    pub stubs: Vec<String>,
    /// Dyld / loader errors (`init: cannot run`, `LibraryNotFound`, `SymbolNotFound`, etc.).
    pub loader_errors: Vec<String>,
    /// Kernel faults / panics / unimplemented syscall lines.
    pub faults: Vec<String>,
    /// `POLY-EXIT:` line if the process ended.
    pub exit: Option<String>,
    /// Whether `POLY-EXIT:` appeared.
    pub done: bool,
}

impl RunSummary {
    pub fn parse(log: &str) -> Self {
        let mut s = Self::default();
        for raw in log.lines() {
            let line = crate::console::strip_ansi(raw);
            let line = line.trim_end_matches('\r');
            if let Some(at) = line.find("stub: ") {
                let hit = line[at + 6..].trim().to_string();
                if !s.stubs.contains(&hit) {
                    s.stubs.push(hit);
                }
            }
            if line.contains("init: cannot run")
                || line.contains("LibraryNotFound")
                || line.contains("SymbolNotFound")
                || line.contains("dyld:")
                || line.contains("not found in")
            {
                s.loader_errors.push(line.to_string());
            }
            let lower = line.to_ascii_lowercase();
            if lower.contains("panic")
                || lower.contains("page fault")
                || lower.contains("general protection")
                || lower.contains("not implemented")
                || lower.contains("unimplemented")
            {
                s.faults.push(line.to_string());
            }
            if let Some(at) = line.find("POLY-EXIT:") {
                s.done = true;
                s.exit = Some(line[at..].trim().to_string());
            }
        }
        s
    }

    pub fn print(&self, log: &Path, elapsed: std::time::Duration, timed_out: bool) {
        println!("chrome-mac run: {:.1?}{}", elapsed, if timed_out { ", TIMED OUT" } else { "" });
        println!("serial log: {}", log.display());
        if !self.loader_errors.is_empty() {
            println!("loader errors ({}):", self.loader_errors.len());
            for e in &self.loader_errors {
                println!("  {e}");
            }
        }
        if !self.stubs.is_empty() {
            println!("stub hits ({}):", self.stubs.len());
            for h in &self.stubs {
                println!("  stub: {h}");
            }
        }
        if !self.faults.is_empty() {
            println!("faults / unimplemented ({}):", self.faults.len());
            for f in self.faults.iter().take(40) {
                println!("  {f}");
            }
            if self.faults.len() > 40 {
                println!("  ... ({} more in log)", self.faults.len() - 40);
            }
        }
        println!("exit: {} (done={})", self.exit.as_deref().unwrap_or("none"), self.done);
    }
}

// ---- CLI ------------------------------------------------------------------

/// Parsed arguments for `cargo xtask chrome-mac run`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunArgs {
    pub headless: bool,
    pub extra_args: Vec<String>,
    pub seconds: u64,
    pub fresh_disk: bool,
    pub release: bool,
    pub resource_args: Vec<String>,
}

/// Parse CLI arguments after `chrome-mac run`.
pub fn parse_run_args(args: &[String]) -> Result<RunArgs> {
    let mut out = RunArgs {
        headless: false,
        extra_args: Vec::new(),
        seconds: DEFAULT_SECONDS,
        fresh_disk: false,
        release: false,
        resource_args: Vec::new(),
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--headless" => out.headless = true,
            "--fresh-disk" => out.fresh_disk = true,
            "--release" => out.release = true,
            "--args" => {
                let raw = it.next().ok_or("--args needs a value")?;
                out.extra_args.extend(raw.split_ascii_whitespace().map(str::to_string));
            }
            "--seconds" => {
                out.seconds =
                    it.next().ok_or("--seconds needs a number")?.parse().map_err(|e| format!("--seconds: {e}"))?;
            }
            flag if crate::resources::is_flag(flag) => out.resource_args.push(flag.to_string()),
            other => return Err(format!("chrome-mac run: unknown argument {other}")),
        }
    }
    Ok(out)
}

/// Build the kernel command line for booting Chrome for Testing.
pub fn kernel_cmdline(opts: &RunArgs) -> String {
    let mut append = format!(
        "poly.mount=virtio0:/ poly.init=/{INIT_SYMLINK} poly.qemu_exit console=ttyS0 \
         poly.terminal=off poly.net=qemu"
    );
    let chrome_args: Vec<&str> = if opts.headless && opts.extra_args.is_empty() {
        DEFAULT_HEADLESS_ARGS.to_vec()
    } else if opts.headless {
        let mut v = vec!["--headless"];
        v.extend(opts.extra_args.iter().map(String::as_str));
        v
    } else {
        opts.extra_args.iter().map(String::as_str).collect()
    };
    for a in chrome_args {
        append.push_str(" poly.init.arg=");
        append.push_str(a);
    }
    append
}

fn run_command(args: &[String]) -> Result {
    let opts = parse_run_args(args)?;
    let image = disk(opts.fresh_disk)?;
    let kernel = crate::build_kernel(opts.release)?;
    let work = crate::root().join("target/chrome-mac-run");
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let run_image = work.join(DISK_FILE);
    std::fs::copy(&image, &run_image).map_err(|e| format!("{}: {e}", run_image.display()))?;
    let log = work.join("chrome-mac.serial.log");
    let _ = std::fs::remove_file(&log);

    let res = crate::resources::Resources::from_args(&opts.resource_args)?;
    eprintln!("{}", res.describe(MEMORY, CPUS));
    let append = kernel_cmdline(&opts);
    let mut cmd = crate::qemu_with(
        &kernel,
        &res.memory(MEMORY),
        res.cpus_or(CPUS),
        &append,
        crate::Devices::None,
        &format!("file:{}", log.display()),
    );
    cmd.args(crate::rootdisk::drive_args(&run_image));
    cmd.args(crate::net::nic_args(None, false));
    cmd.args(["-display", "none"]).stdin(std::process::Stdio::null());

    let started = std::time::Instant::now();
    let mut child = cmd.spawn().map_err(|e| format!("qemu-system-x86_64 not available or failed to start: {e}"))?;
    let limit = std::time::Duration::from_secs(opts.seconds);
    let mut timed_out = false;
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            break;
        }
        if started.elapsed() > limit {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    let summary = RunSummary::parse(&text);
    summary.print(&log, started.elapsed(), timed_out);
    Ok(())
}

// ---- link verification against real Chrome Mach-O images ----------------

/// Normalize a POSIX path (`.` / `..` / repeated slashes).
fn normalize_posix(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for c in path.split('/') {
        match c {
            "" | "." => {}
            ".." => match parts.last() {
                Some(&p) if p != ".." => {
                    parts.pop();
                }
                _ if absolute => {}
                _ => parts.push(".."),
            },
            c => parts.push(c),
        }
    }
    let mut out = String::new();
    if absolute {
        out.push('/');
    }
    out.push_str(&parts.join("/"));
    if out.is_empty() { ".".into() } else { out }
}

/// Resolve a POSIX path through a manifest of `(link_path, target)` symlinks.
fn resolve_symlinks(path: &str, links: &BTreeMap<String, String>) -> String {
    let mut cur = normalize_posix(path);
    for _ in 0..16 {
        let mut changed = false;
        let parts: Vec<&str> = cur.trim_start_matches('/').split('/').filter(|s| !s.is_empty()).collect();
        for len in 1..=parts.len() {
            let prefix = format!("/{}", parts[..len].join("/"));
            if let Some(target) = links.get(&prefix) {
                let rest = if len < parts.len() { format!("/{}", parts[len..].join("/")) } else { String::new() };
                cur = if target.starts_with('/') {
                    normalize_posix(&format!("{target}{rest}"))
                } else {
                    let parent = if len > 1 { format!("/{}", parts[..len - 1].join("/")) } else { "/".into() };
                    normalize_posix(&format!("{parent}/{target}{rest}"))
                };
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }
    cur
}

fn dir_of(p: &str) -> &str {
    p.rsplit_once('/').map_or("/", |(d, _)| if d.is_empty() { "/" } else { d })
}

/// Expand `@executable_path` / `@loader_path` for a dependency load command.
fn expand_dep(name: &str, exe_path: &str, loader_path: &str, rpaths: &[String]) -> Vec<String> {
    if let Some(rest) = name.strip_prefix("@executable_path/") {
        return vec![normalize_posix(&format!("{}/{rest}", dir_of(exe_path)))];
    }
    if let Some(rest) = name.strip_prefix("@loader_path/") {
        return vec![normalize_posix(&format!("{}/{rest}", dir_of(loader_path)))];
    }
    if let Some(rest) = name.strip_prefix("@rpath/") {
        return rpaths.iter().flat_map(|rp| expand_dep(&format!("{rp}/{rest}"), exe_path, loader_path, &[])).collect();
    }
    vec![normalize_posix(name)]
}

struct ImageExports {
    exports: BTreeSet<String>,
    reexports: Vec<String>,
}

fn has_symbol(map: &BTreeMap<String, ImageExports>, lib: &str, sym: &str, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    let Some(entry) = map.get(lib) else { return false };
    if entry.exports.contains(sym) {
        return true;
    }
    entry.reexports.iter().any(|r| has_symbol(map, r, sym, depth + 1))
}

/// Verify all 17 Mach-O images of Chrome for Testing resolve every dependency
/// and non-weak import against the staged system libraries and bundle symlinks
/// (reads only headers, load commands, export tries, and import names).
pub fn check_link() -> Result {
    let app = fetch()?;
    let cache = cache_dir();
    let work = crate::root().join("target").join("chrome-mac-stubs");
    let staged = stage_system(&work)?;

    let mut links: BTreeMap<String, String> = BTreeMap::new();
    let prefix = format!("{APP_BUNDLE}/");
    for (rel, target) in read_symlinks(&cache)? {
        if let Some(inner) = rel.strip_prefix(&prefix) {
            links.insert(format!("/{APP_ON_DISK}/{inner}"), target);
        }
    }
    for (link, target) in &staged.symlinks {
        links.insert(format!("/{link}"), target.clone());
    }

    let mut by_key: BTreeMap<String, ImageExports> = BTreeMap::new();
    let mut load_index = |guest_path: &str, bytes: &[u8]| -> Result {
        let m = MachO::parse(bytes).map_err(|e| format!("{guest_path}: {e:?}"))?;
        let exports = exported_symbols_of(bytes)?;
        let reexports: Vec<String> =
            m.dylibs().filter(|d| d.kind == poly_macho::DylibKind::Reexport).map(|d| d.name.to_string()).collect();
        let entry = ImageExports { exports, reexports };
        if let Some(id) = m.dylib_id() {
            by_key.insert(
                id.name.to_string(),
                ImageExports { exports: entry.exports.clone(), reexports: entry.reexports.clone() },
            );
        }
        by_key.insert(guest_path.to_string(), entry);
        Ok(())
    };

    for lib in &staged.files {
        load_index(&format!("/{}", lib.path), &lib.bytes)?;
    }

    // Collect all Mach-O files in the unpacked Chrome bundle.
    let bundle_dir = app.join(APP_BUNDLE);
    let mut machos: Vec<(String, Vec<u8>)> = Vec::new();
    for (rel, path) in crate::chromewin::walk(&bundle_dir)? {
        let Ok(bytes) = std::fs::read(&path) else { continue };
        if poly_macho::FileKind::detect(&bytes).is_ok() {
            let guest = format!("/{APP_ON_DISK}/{rel}");
            load_index(&guest, &bytes)?;
            machos.push((guest, bytes));
        }
    }

    let mut missing_deps = Vec::new();
    let mut missing_syms = Vec::new();
    let mut weak_missing = 0usize;
    println!("checked {} staged libs + {} Chrome Mach-O images:", staged.files.len(), machos.len());
    for (guest, bytes) in &machos {
        let m = MachO::parse(bytes).map_err(|e| format!("{guest}: {e:?}"))?;
        let rpaths: Vec<String> = m.rpaths().map(str::to_string).collect();
        let mut resolved: Vec<Option<String>> = Vec::new();
        let mut dep_ok = 0usize;
        for d in m.dylibs() {
            let found = if by_key.contains_key(d.name) {
                Some(d.name.to_string())
            } else {
                expand_dep(d.name, guest, guest, &rpaths)
                    .into_iter()
                    .map(|c| resolve_symlinks(&c, &links))
                    .find(|c| by_key.contains_key(c))
            };
            if found.is_some() {
                dep_ok += 1;
            } else if d.kind != poly_macho::DylibKind::Weak {
                missing_deps.push(format!("{guest}: missing {} ({:?})", d.name, d.kind));
            }
            resolved.push(found);
        }

        let mut sym_ok = 0usize;
        let mut sym_miss = 0usize;
        let mut check_imp = |ordinal: i32, name: &[u8], weak: bool| {
            if name == b"dyld_stub_binder" {
                sym_ok += 1;
                return;
            }
            let sym = String::from_utf8_lossy(name);
            let ok = match ordinal {
                poly_macho::BIND_SPECIAL_DYLIB_SELF => has_symbol(&by_key, guest, &sym, 0),
                poly_macho::BIND_SPECIAL_DYLIB_MAIN_EXECUTABLE => true,
                poly_macho::BIND_SPECIAL_DYLIB_FLAT_LOOKUP | poly_macho::BIND_SPECIAL_DYLIB_WEAK_LOOKUP => true,
                o if o > 0 => match resolved.get(o as usize - 1).and_then(Option::as_deref) {
                    Some(target) => has_symbol(&by_key, target, &sym, 0),
                    None => weak,
                },
                _ => false,
            };
            if ok {
                sym_ok += 1;
            } else if weak {
                weak_missing += 1;
            } else {
                sym_miss += 1;
                let dep_name = if ordinal > 0 {
                    m.dylib_by_ordinal(ordinal as u32).map(|d| d.name).unwrap_or("?")
                } else {
                    "special"
                };
                missing_syms.push(format!("{guest}: {sym} from {dep_name}"));
            }
        };

        if let Some(cf) = m.chained_fixups().map_err(|e| format!("{guest}: {e:?}"))? {
            for imp in cf.imports() {
                let imp = imp.map_err(|e| format!("{guest}: {e:?}"))?;
                check_imp(imp.lib_ordinal, imp.name, imp.weak_import);
            }
        }
        if let Some(info) = m.dyld_info().map_err(|e| format!("{guest}: {e:?}"))? {
            for b in info.binds().chain(info.lazy_binds()) {
                let b = b.map_err(|e| format!("{guest}: {e:?}"))?;
                check_imp(b.ordinal, b.symbol, b.is_weak_import());
            }
        }

        let short = guest.rsplit('/').next().unwrap_or(guest);
        println!("  {short:<58} deps {dep_ok:>2}/{:<2}  syms ok={sym_ok:>4} miss={sym_miss}", resolved.len());
    }

    if weak_missing > 0 {
        println!("weak imports allowed missing: {weak_missing}");
    }
    if !missing_deps.is_empty() || !missing_syms.is_empty() {
        for d in &missing_deps {
            eprintln!("MISSING DEP: {d}");
        }
        for s in missing_syms.iter().take(40) {
            eprintln!("MISSING SYM: {s}");
        }
        return Err(format!("{} missing deps, {} missing non-weak symbols", missing_deps.len(), missing_syms.len()));
    }
    println!("link check passed: all 17 Mach-O images resolve 100% of dependencies and non-weak imports");
    Ok(())
}

/// `cargo xtask chrome-mac <fetch | stubs [--out DIR] | check-link | disk [--fresh-disk] | run ... | desktop ...>`.
pub fn command(args: &[String]) -> Result {
    match args.first().map(String::as_str) {
        Some("fetch") => fetch().map(|dir| println!("{}", dir.display())),
        Some("stubs") => {
            let work = crate::root().join("target").join("chrome-mac-stubs");
            let staged = stage_system(&work)?;
            if let Some(out) = args[1..].windows(2).find(|w| w[0] == "--out").map(|w| PathBuf::from(&w[1])) {
                write_staged_to_dir(&staged, &out)?;
                eprintln!("==> wrote staged system tree to {}", out.display());
            }
            for (name, real, total) in &staged.real_breakdown {
                println!("  real: {name:<22} {real:>4}/{total:<4} real ({} stubbed)", total - real);
            }
            println!(
                "staged: {} real ({} real symbols), {} wrapped ({} stub symbols), {} stub-only libraries, {} files total",
                staged.real_libs,
                staged.real_symbols,
                staged.wrapped_libs,
                staged.stub_symbols,
                staged.stub_libs,
                staged.files.len()
            );
            Ok(())
        }
        Some("check-link") => check_link(),
        Some("disk") => disk(args.iter().any(|a| a == "--fresh-disk")).map(|p| println!("{}", p.display())),
        Some("run") => run_command(&args[1..]),
        Some("desktop") => desktop_command(&args[1..]),
        _ => Err("usage: cargo xtask chrome-mac <fetch | stubs [--out DIR] | check-link | disk [--fresh-disk] | \
             run [--headless] [--args \"...\"] [--seconds N] [--fresh-disk] [--release] [--memory=SIZE] [--cpus=N] | \
             desktop [--mode cocoa|chrome] [--seconds N] [--fresh-disk] [--release] [--args \"...\"]>"
            .into()),
    }
}

/// Compile a native x86_64 Mach-O Cocoa `.app` binary (`PolyCocoaDemo`)
/// using `llc` + `rust-lld -flavor darwin`. Opens two native AppKit windows:
/// 1. A vibrant Tahoe colorful geometric + crisp-stripe artwork canvas window
///    (`CALayer` circles, vivid color bands, and high-contrast refraction bars).
/// 2. A transparent floating Liquid Glass showcase window straddling BOTH the
///    vibrant colorful canvas AND the live Poly Desktop wallpaper, featuring
///    floating `NSGlassEffectView` (`Regular`, `Clear`, and tinted) toolbar
///    capsules, sidebar, and cards alongside an `NSVisualEffectView` card so
///    live optical clarity, Snell bevel refraction, chromatic RGB dispersion,
///    dual-corner Fresnel specular rims, and floating drop shadows are
///    unmistakably visible.
pub fn build_cocoa_demo_macho(work_dir: &Path, staged: &StagedSystem) -> Result<Vec<u8>> {
    let llc = rust_tool("llc")?;
    let lld = rust_tool("rust-lld")?;
    let dir = work_dir.join("cocoa-demo");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let sysroot = dir.join("sysroot");
    write_staged_to_dir(staged, &sysroot)?;

    let strings: &[(&str, &str)] = &[
        ("s_NSApplication", "NSApplication"),
        ("s_NSWindow", "NSWindow"),
        ("s_NSView", "NSView"),
        ("s_NSVisualEffectView", "NSVisualEffectView"),
        ("s_NSGlassEffectView", "NSGlassEffectView"),
        ("s_NSColor", "NSColor"),
        ("s_CALayer", "CALayer"),
        ("s_sharedApp", "sharedApplication"),
        ("s_setActPol", "setActivationPolicy:"),
        ("s_alloc", "alloc"),
        ("s_initWin", "initWithContentRect:styleMask:backing:defer:"),
        ("s_initFrame", "initWithFrame:"),
        ("s_setTitle", "setTitle:"),
        ("s_clearColor", "clearColor"),
        ("s_colorSrgb", "colorWithSRGBRed:green:blue:alpha:"),
        ("s_setOpaque", "setOpaque:"),
        ("s_setBg", "setBackgroundColor:"),
        ("s_contentView", "contentView"),
        ("s_setContentView", "setContentView:"),
        ("s_addSubview", "addSubview:"),
        ("s_setMaterial", "setMaterial:"),
        ("s_setBlendingMode", "setBlendingMode:"),
        ("s_setStyle", "setStyle:"),
        ("s_setCornerRadius", "setCornerRadius:"),
        ("s_setTintColor", "setTintColor:"),
        ("s_setWantsLayer", "setWantsLayer:"),
        ("s_layer", "layer"),
        ("s_setLayer", "setLayer:"),
        ("s_setFrame", "setFrame:"),
        ("s_setMasks", "setMasksToBounds:"),
        ("s_addSublayer", "addSublayer:"),
        ("s_makeKey", "makeKeyAndOrderFront:"),
        ("s_run", "run"),
        ("s_title_bg", "Poly Optical Canvas"),
        ("s_title_fg", "Poly Liquid Glass"),
    ];
    let mut consts = String::new();
    for &(sym, val) in strings {
        let _ = writeln!(consts, "@{sym} = private unnamed_addr constant [{} x i8] c\"{val}\\00\"", val.len() + 1);
    }
    consts.push_str("@s_log = private unnamed_addr constant [29 x i8] c\"PolyCocoaDemo: window shown\\0A\\00\"\n");

    // Helper to emit a colored rounded CALayer sublayer onto `%bg_root`.
    type CanvasLayer = (&'static str, [f64; 4], [f64; 4], f64);
    let mut layer_ir = String::new();
    let layers: &[CanvasLayer] = &[
        // Deep ocean-blue base fill + vivid Tahoe color bands & glowing spheres
        ("base_band", [0.0, 40.0, 740.0, 500.0], [0.05, 0.16, 0.40, 1.0], 0.0),
        ("ocean_panel", [0.0, 40.0, 380.0, 250.0], [0.12, 0.55, 0.78, 0.96], 0.0),
        ("coral_panel", [380.0, 40.0, 360.0, 250.0], [0.95, 0.35, 0.25, 0.96], 0.0),
        ("indigo_panel", [0.0, 290.0, 380.0, 250.0], [0.28, 0.20, 0.76, 0.96], 0.0),
        ("gold_panel", [380.0, 290.0, 360.0, 250.0], [0.97, 0.68, 0.16, 0.96], 0.0),
        // Vivid circular discs so curvature bends cleanly under curved glass bevels
        ("teal_orb", [42.0, 96.0, 250.0, 250.0], [0.08, 0.84, 0.72, 0.95], 125.0),
        ("magenta_orb", [275.0, 74.0, 270.0, 270.0], [0.96, 0.18, 0.46, 0.94], 135.0),
        ("amber_orb", [160.0, 292.0, 240.0, 240.0], [1.00, 0.84, 0.14, 0.95], 120.0),
        ("cobalt_orb", [435.0, 270.0, 240.0, 240.0], [0.14, 0.46, 0.98, 0.94], 120.0),
        // Crisp high-contrast white & dark geometric stripes crossing behind glass edges
        // (makes Snell refraction bend + RGB chromatic dispersion immediately visible!)
        ("wbar_h1", [0.0, 98.0, 740.0, 10.0], [1.0, 1.0, 1.0, 0.95], 0.0),
        ("wbar_h2", [0.0, 168.0, 740.0, 10.0], [1.0, 1.0, 1.0, 0.95], 0.0),
        ("wbar_h3", [0.0, 244.0, 740.0, 10.0], [1.0, 1.0, 1.0, 0.95], 0.0),
        ("wbar_h4", [0.0, 326.0, 740.0, 10.0], [1.0, 1.0, 1.0, 0.95], 0.0),
        ("wbar_h5", [0.0, 412.0, 740.0, 10.0], [1.0, 1.0, 1.0, 0.95], 0.0),
        ("wbar_h6", [0.0, 486.0, 740.0, 10.0], [1.0, 1.0, 1.0, 0.95], 0.0),
        ("dbar_h1", [0.0, 368.0, 740.0, 12.0], [0.06, 0.08, 0.14, 0.95], 0.0),
        ("dbar_h2", [0.0, 448.0, 740.0, 12.0], [0.06, 0.08, 0.14, 0.95], 0.0),
        ("wbar_v1", [92.0, 40.0, 10.0, 500.0], [1.0, 1.0, 1.0, 0.92], 0.0),
        ("wbar_v2", [216.0, 40.0, 10.0, 500.0], [1.0, 1.0, 1.0, 0.92], 0.0),
        ("wbar_v3", [342.0, 40.0, 10.0, 500.0], [1.0, 1.0, 1.0, 0.92], 0.0),
        ("wbar_v4", [472.0, 40.0, 10.0, 500.0], [1.0, 1.0, 1.0, 0.92], 0.0),
        ("wbar_v5", [596.0, 40.0, 10.0, 500.0], [1.0, 1.0, 1.0, 0.92], 0.0),
        ("wbar_v6", [704.0, 40.0, 10.0, 500.0], [1.0, 1.0, 1.0, 0.92], 0.0),
    ];
    for &(name, [x, y, w, h], [r, g, b, a], cr) in layers {
        let _ = write!(
            layer_ir,
            "  %{name}_r = alloca %CGRect, align 8\n\
             \x20 store %CGRect {{ double {x:.1}, double {y:.1}, double {w:.1}, double {h:.1} }}, ptr %{name}_r, align 8\n\
             \x20 %{name}_l = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_layer, i64 %sel_layer)\n\
             \x20 %_f_{name} = call i64 (i64, i64, ...) @objc_msgSend(i64 %{name}_l, i64 %sel_frame, ptr byval(%CGRect) align 8 %{name}_r)\n\
             \x20 %{name}_c = call ptr @CGColorCreateGenericRGB(double {r:.3}, double {g:.3}, double {b:.3}, double {a:.3})\n\
             \x20 %_b_{name} = call i64 (i64, i64, ...) @objc_msgSend(i64 %{name}_l, i64 %sel_bg, ptr %{name}_c)\n\
             \x20 %_cr_{name} = call i64 (i64, i64, ...) @objc_msgSend(i64 %{name}_l, i64 %sel_cr, double {cr:.1})\n\
             \x20 %_m_{name} = call i64 (i64, i64, ...) @objc_msgSend(i64 %{name}_l, i64 %sel_masks, i8 1)\n\
             \x20 %_a_{name} = call i64 (i64, i64, ...) @objc_msgSend(i64 %bg_root, i64 %sel_add_subl, i64 %{name}_l)\n"
        );
    }

    let ir = format!(
        r#"; Native x86_64 Mach-O AppKit + QuartzCore 1:1 Optical Liquid Glass Showcase
target datalayout = "{LLVM_DATALAYOUT}"
target triple = "{LLVM_TRIPLE}"

%CGRect = type {{ double, double, double, double }}

{consts}
declare i64 @objc_getClass(ptr)
declare i64 @sel_registerName(ptr)
declare i64 @objc_msgSend(i64, i64, ...)
declare ptr @CFStringCreateWithCString(ptr, ptr, i32)
declare ptr @CGColorCreateGenericRGB(double, double, double, double)
declare i64 @write(i32, ptr, i64)

define i32 @main(i32 %argc, ptr %argv) {{
entry:
  ; Window 1 (Lower artwork canvas): x=70, top_y=122 (982 - (320 + 540)), 740x540 -> x=70..810, y=122..662
  %bg_win_rect = alloca %CGRect, align 8
  store %CGRect {{ double 70.0, double 320.0, double 740.0, double 540.0 }}, ptr %bg_win_rect, align 8
  %bg_root_rect = alloca %CGRect, align 8
  store %CGRect {{ double 0.0, double 0.0, double 740.0, double 540.0 }}, ptr %bg_root_rect, align 8

  ; Window 2 (Upper floating Liquid Glass overlay): x=120, top_y=104 (982 - (298 + 580)), 1060x580 -> x=120..1180, y=104..684
  ; Left 690px overlaps the vibrant colorful canvas; right 370px floats over live Poly Desktop wallpaper!
  %fg_win_rect = alloca %CGRect, align 8
  store %CGRect {{ double 120.0, double 298.0, double 1060.0, double 580.0 }}, ptr %fg_win_rect, align 8

  ; Floating glass regions in AppKit bottom-left coordinates (window height = 580):
  ; 1. Floating Tahoe Sidebar (Regular Glass, r=24): top-down (20, 24, 210, 532) -> bl y=24
  %sb_rect = alloca %CGRect, align 8
  store %CGRect {{ double 20.0, double 24.0, double 210.0, double 532.0 }}, ptr %sb_rect, align 8
  ; 2. Top Toolbar Pill 1 (Regular Glass capsule, r=26): top-down (256, 26, 266, 52) -> bl y=502
  %pill1_rect = alloca %CGRect, align 8
  store %CGRect {{ double 256.0, double 502.0, double 266.0, double 52.0 }}, ptr %pill1_rect, align 8
  ; 3. Top Toolbar Pill 2 (Clear Glass capsule, r=26): top-down (546, 26, 266, 52) -> bl y=502
  %pill2_rect = alloca %CGRect, align 8
  store %CGRect {{ double 546.0, double 502.0, double 266.0, double 52.0 }}, ptr %pill2_rect, align 8
  ; 4. Top Toolbar Pill 3 (Aqua-tinted Glass capsule, r=26): top-down (836, 26, 198, 52) -> bl y=502
  %pill3_rect = alloca %CGRect, align 8
  store %CGRect {{ double 836.0, double 502.0, double 198.0, double 52.0 }}, ptr %pill3_rect, align 8
  ; 5. Row 1 Left Card (Regular Glass, r=28): top-down (256, 108, 366, 206) -> bl y=266
  %card1_rect = alloca %CGRect, align 8
  store %CGRect {{ double 256.0, double 266.0, double 366.0, double 206.0 }}, ptr %card1_rect, align 8
  ; 6. Row 1 Right Card (Clear Glass, r=28, straddling canvas edge + desktop wallpaper!): top-down (650, 108, 384, 206) -> bl y=266
  %card2_rect = alloca %CGRect, align 8
  store %CGRect {{ double 650.0, double 266.0, double 384.0, double 206.0 }}, ptr %card2_rect, align 8
  ; 7. Row 2 Left Card (Clear Glass, r=28, over crisp high-contrast stripes & orbs): top-down (256, 344, 366, 208) -> bl y=28
  %card3_rect = alloca %CGRect, align 8
  store %CGRect {{ double 256.0, double 28.0, double 366.0, double 208.0 }}, ptr %card3_rect, align 8
  ; 8. Row 2 Right Card (NSVisualEffectView Popover vibrancy comparison over wallpaper): top-down (650, 344, 384, 208) -> bl y=28
  %card4_rect = alloca %CGRect, align 8
  store %CGRect {{ double 650.0, double 28.0, double 384.0, double 208.0 }}, ptr %card4_rect, align 8

  %cls_app = call i64 @objc_getClass(ptr @s_NSApplication)
  %sel_shared = call i64 @sel_registerName(ptr @s_sharedApp)
  %app = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_app, i64 %sel_shared)
  %sel_pol = call i64 @sel_registerName(ptr @s_setActPol)
  %r_pol = call i64 (i64, i64, ...) @objc_msgSend(i64 %app, i64 %sel_pol, i64 0)

  %cls_win = call i64 @objc_getClass(ptr @s_NSWindow)
  %sel_alloc = call i64 @sel_registerName(ptr @s_alloc)
  %sel_init = call i64 @sel_registerName(ptr @s_initWin)
  %sel_title = call i64 @sel_registerName(ptr @s_setTitle)
  %sel_opaque = call i64 @sel_registerName(ptr @s_setOpaque)
  %sel_bg = call i64 @sel_registerName(ptr @s_setBg)
  %sel_cv = call i64 @sel_registerName(ptr @s_contentView)
  %sel_wl = call i64 @sel_registerName(ptr @s_setWantsLayer)
  %sel_front = call i64 @sel_registerName(ptr @s_makeKey)
  %cls_col = call i64 @objc_getClass(ptr @s_NSColor)
  %sel_srgb = call i64 @sel_registerName(ptr @s_colorSrgb)
  %sel_clear = call i64 @sel_registerName(ptr @s_clearColor)

  ; --- Window 1: Vibrant colorful geometric canvas (titled full-size content view) ---
  %bg_raw = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_win, i64 %sel_alloc)
  %bg_win = call i64 (i64, i64, ...) @objc_msgSend(i64 %bg_raw, i64 %sel_init, ptr byval(%CGRect) align 8 %bg_win_rect, i64 32783, i64 2, i8 0)
  %t1 = call ptr @CFStringCreateWithCString(ptr null, ptr @s_title_bg, i32 134217984)
  %_t1 = call i64 (i64, i64, ...) @objc_msgSend(i64 %bg_win, i64 %sel_title, ptr %t1)
  %bg_base_col = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_col, i64 %sel_srgb, double 0.90, double 0.93, double 0.98, double 1.0)
  %_bgc = call i64 (i64, i64, ...) @objc_msgSend(i64 %bg_win, i64 %sel_bg, i64 %bg_base_col)

  %bg_cv = call i64 (i64, i64, ...) @objc_msgSend(i64 %bg_win, i64 %sel_cv)
  %_bw = call i64 (i64, i64, ...) @objc_msgSend(i64 %bg_cv, i64 %sel_wl, i8 1)

  %cls_layer = call i64 @objc_getClass(ptr @s_CALayer)
  %sel_layer = call i64 @sel_registerName(ptr @s_layer)
  %sel_frame = call i64 @sel_registerName(ptr @s_setFrame)
  %sel_set_layer = call i64 @sel_registerName(ptr @s_setLayer)
  %sel_cr = call i64 @sel_registerName(ptr @s_setCornerRadius)
  %sel_masks = call i64 @sel_registerName(ptr @s_setMasks)
  %sel_add_subl = call i64 @sel_registerName(ptr @s_addSublayer)

  %bg_root = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_layer, i64 %sel_layer)
  %_brf = call i64 (i64, i64, ...) @objc_msgSend(i64 %bg_root, i64 %sel_frame, ptr byval(%CGRect) align 8 %bg_root_rect)
  %_bsl = call i64 (i64, i64, ...) @objc_msgSend(i64 %bg_cv, i64 %sel_set_layer, i64 %bg_root)

{layer_ir}
  %_bf = call i64 (i64, i64, ...) @objc_msgSend(i64 %bg_win, i64 %sel_front, i64 0)

  ; --- Window 2: Borderless transparent floating Liquid Glass showcase window ---
  %fg_raw = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_win, i64 %sel_alloc)
  %fg_win = call i64 (i64, i64, ...) @objc_msgSend(i64 %fg_raw, i64 %sel_init, ptr byval(%CGRect) align 8 %fg_win_rect, i64 0, i64 2, i8 0)
  %t2 = call ptr @CFStringCreateWithCString(ptr null, ptr @s_title_fg, i32 134217984)
  %_t2 = call i64 (i64, i64, ...) @objc_msgSend(i64 %fg_win, i64 %sel_title, ptr %t2)
  %_fop = call i64 (i64, i64, ...) @objc_msgSend(i64 %fg_win, i64 %sel_opaque, i8 0)
  %clear_col = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_col, i64 %sel_clear)
  %_fbg = call i64 (i64, i64, ...) @objc_msgSend(i64 %fg_win, i64 %sel_bg, i64 %clear_col)

  %fg_cv = call i64 (i64, i64, ...) @objc_msgSend(i64 %fg_win, i64 %sel_cv)
  %sel_init_frame = call i64 @sel_registerName(ptr @s_initFrame)
  %sel_add_sub = call i64 @sel_registerName(ptr @s_addSubview)
  %cls_gv = call i64 @objc_getClass(ptr @s_NSGlassEffectView)
  %sel_style = call i64 @sel_registerName(ptr @s_setStyle)
  %sel_tint = call i64 @sel_registerName(ptr @s_setTintColor)

  ; 1. Floating Tahoe Sidebar (Regular Liquid Glass, r=24)
  %sb_raw = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_gv, i64 %sel_alloc)
  %sb = call i64 (i64, i64, ...) @objc_msgSend(i64 %sb_raw, i64 %sel_init_frame, ptr byval(%CGRect) align 8 %sb_rect)
  %_sb_st = call i64 (i64, i64, ...) @objc_msgSend(i64 %sb, i64 %sel_style, i64 0)
  %_sb_cr = call i64 (i64, i64, ...) @objc_msgSend(i64 %sb, i64 %sel_cr, double 24.0)
  %_sb_add = call i64 (i64, i64, ...) @objc_msgSend(i64 %fg_cv, i64 %sel_add_sub, i64 %sb)

  ; 2. Floating Regular Liquid Glass Toolbar Pill (r=26)
  %p1_raw = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_gv, i64 %sel_alloc)
  %p1 = call i64 (i64, i64, ...) @objc_msgSend(i64 %p1_raw, i64 %sel_init_frame, ptr byval(%CGRect) align 8 %pill1_rect)
  %_p1_st = call i64 (i64, i64, ...) @objc_msgSend(i64 %p1, i64 %sel_style, i64 0)
  %_p1_cr = call i64 (i64, i64, ...) @objc_msgSend(i64 %p1, i64 %sel_cr, double 26.0)
  %_p1_add = call i64 (i64, i64, ...) @objc_msgSend(i64 %fg_cv, i64 %sel_add_sub, i64 %p1)

  ; 3. Floating Clear Liquid Glass Toolbar Pill (r=26)
  %p2_raw = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_gv, i64 %sel_alloc)
  %p2 = call i64 (i64, i64, ...) @objc_msgSend(i64 %p2_raw, i64 %sel_init_frame, ptr byval(%CGRect) align 8 %pill2_rect)
  %_p2_st = call i64 (i64, i64, ...) @objc_msgSend(i64 %p2, i64 %sel_style, i64 1)
  %_p2_cr = call i64 (i64, i64, ...) @objc_msgSend(i64 %p2, i64 %sel_cr, double 26.0)
  %_p2_add = call i64 (i64, i64, ...) @objc_msgSend(i64 %fg_cv, i64 %sel_add_sub, i64 %p2)

  ; 4. Floating Blue-Tinted Liquid Glass Toolbar Pill (r=26)
  %p3_raw = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_gv, i64 %sel_alloc)
  %p3 = call i64 (i64, i64, ...) @objc_msgSend(i64 %p3_raw, i64 %sel_init_frame, ptr byval(%CGRect) align 8 %pill3_rect)
  %_p3_st = call i64 (i64, i64, ...) @objc_msgSend(i64 %p3, i64 %sel_style, i64 0)
  %_p3_cr = call i64 (i64, i64, ...) @objc_msgSend(i64 %p3, i64 %sel_cr, double 26.0)
  %tint_col = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_col, i64 %sel_srgb, double 0.16, double 0.56, double 1.0, double 0.24)
  %_p3_t = call i64 (i64, i64, ...) @objc_msgSend(i64 %p3, i64 %sel_tint, i64 %tint_col)
  %_p3_add = call i64 (i64, i64, ...) @objc_msgSend(i64 %fg_cv, i64 %sel_add_sub, i64 %p3)

  ; 5. Floating Regular Liquid Glass Card (r=28) over colorful orbs & stripes
  %c1_raw = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_gv, i64 %sel_alloc)
  %c1 = call i64 (i64, i64, ...) @objc_msgSend(i64 %c1_raw, i64 %sel_init_frame, ptr byval(%CGRect) align 8 %card1_rect)
  %_c1_st = call i64 (i64, i64, ...) @objc_msgSend(i64 %c1, i64 %sel_style, i64 0)
  %_c1_cr = call i64 (i64, i64, ...) @objc_msgSend(i64 %c1, i64 %sel_cr, double 28.0)
  %_c1_add = call i64 (i64, i64, ...) @objc_msgSend(i64 %fg_cv, i64 %sel_add_sub, i64 %c1)

  ; 6. Floating Clear Liquid Glass Card (r=28) straddling canvas edge + live desktop wallpaper
  %c2_raw = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_gv, i64 %sel_alloc)
  %c2 = call i64 (i64, i64, ...) @objc_msgSend(i64 %c2_raw, i64 %sel_init_frame, ptr byval(%CGRect) align 8 %card2_rect)
  %_c2_st = call i64 (i64, i64, ...) @objc_msgSend(i64 %c2, i64 %sel_style, i64 1)
  %_c2_cr = call i64 (i64, i64, ...) @objc_msgSend(i64 %c2, i64 %sel_cr, double 28.0)
  %_c2_add = call i64 (i64, i64, ...) @objc_msgSend(i64 %fg_cv, i64 %sel_add_sub, i64 %c2)

  ; 7. Floating Clear Liquid Glass Card (r=28) over crisp white/dark refraction bars
  %c3_raw = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_gv, i64 %sel_alloc)
  %c3 = call i64 (i64, i64, ...) @objc_msgSend(i64 %c3_raw, i64 %sel_init_frame, ptr byval(%CGRect) align 8 %card3_rect)
  %_c3_st = call i64 (i64, i64, ...) @objc_msgSend(i64 %c3, i64 %sel_style, i64 1)
  %_c3_cr = call i64 (i64, i64, ...) @objc_msgSend(i64 %c3, i64 %sel_cr, double 28.0)
  %_c3_add = call i64 (i64, i64, ...) @objc_msgSend(i64 %fg_cv, i64 %sel_add_sub, i64 %c3)

  ; 8. Classic NSVisualEffectView Popover Vibrancy Card over live wallpaper (for contrast)
  %cls_ve = call i64 @objc_getClass(ptr @s_NSVisualEffectView)
  %ve_raw = call i64 (i64, i64, ...) @objc_msgSend(i64 %cls_ve, i64 %sel_alloc)
  %ve = call i64 (i64, i64, ...) @objc_msgSend(i64 %ve_raw, i64 %sel_init_frame, ptr byval(%CGRect) align 8 %card4_rect)
  %sel_mat = call i64 @sel_registerName(ptr @s_setMaterial)
  %_ve_m = call i64 (i64, i64, ...) @objc_msgSend(i64 %ve, i64 %sel_mat, i64 6)
  %sel_bm = call i64 @sel_registerName(ptr @s_setBlendingMode)
  %_ve_b = call i64 (i64, i64, ...) @objc_msgSend(i64 %ve, i64 %sel_bm, i64 0)
  %_ve_add = call i64 (i64, i64, ...) @objc_msgSend(i64 %fg_cv, i64 %sel_add_sub, i64 %ve)

  %_ff = call i64 (i64, i64, ...) @objc_msgSend(i64 %fg_win, i64 %sel_front, i64 0)

  %r_wr = call i64 @write(i32 2, ptr @s_log, i64 28)

  %sel_run = call i64 @sel_registerName(ptr @s_run)
  %r_run = call i64 (i64, i64, ...) @objc_msgSend(i64 %app, i64 %sel_run)
  ret i32 0
}}
"#
    );

    let ll_path = dir.join("cocoa_demo.ll");
    let obj_path = dir.join("cocoa_demo.o");
    let bin_path = dir.join("PolyCocoaDemo");
    std::fs::write(&ll_path, ir).map_err(|e| format!("{}: {e}", ll_path.display()))?;

    let status = Command::new(&llc)
        .args(["-filetype=obj", "-mtriple", LLVM_TRIPLE, "-o"])
        .arg(&obj_path)
        .arg(&ll_path)
        .status()
        .map_err(|e| format!("llc: {e}"))?;
    if !status.success() {
        return Err("llc failed compiling PolyCocoaDemo".into());
    }

    let mut link = Command::new(&lld);
    link.args([
        "-flavor",
        "darwin",
        "-arch",
        "x86_64",
        "-platform_version",
        "macos",
        MIN_MACOS,
        MIN_MACOS,
        "-fixup_chains",
    ])
    .arg("-syslibroot")
    .arg(&sysroot)
    .arg("-o")
    .arg(&bin_path)
    .arg(&obj_path);
    for rel in [
        "usr/lib/libSystem.B.dylib",
        "usr/lib/libobjc.A.dylib",
        "System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation",
        "System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics",
        "System/Library/Frameworks/AppKit.framework/Versions/C/AppKit",
        "System/Library/Frameworks/QuartzCore.framework/Versions/A/QuartzCore",
    ] {
        link.arg(sysroot.join(rel));
    }
    let status = link.status().map_err(|e| format!("rust-lld: {e}"))?;
    if !status.success() {
        return Err("rust-lld failed linking PolyCocoaDemo".into());
    }
    std::fs::read(&bin_path).map_err(|e| format!("{}: {e}", bin_path.display()))
}

const COCOA_DEMO_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Poly Cocoa Demo</string>
  <key>CFBundleDisplayName</key><string>Poly Cocoa Demo</string>
  <key>CFBundleIdentifier</key><string>org.polyos.PolyCocoaDemo</string>
  <key>CFBundleExecutable</key><string>PolyCocoaDemo</string>
  <key>CFBundleVersion</key><string>1.0</string>
</dict>
</plist>
"#;

const COCOA_DEMO_DESKTOP: &str = "\
[Desktop Entry]
Type=Application
Name=Poly Cocoa Demo
Comment=Native macOS AppKit and QuartzCore demo window
Exec=/Applications/PolyCocoaDemo.app/Contents/MacOS/PolyCocoaDemo
Categories=Utility;
";

const CHROME_MAC_DESKTOP: &str = "\
[Desktop Entry]
Type=Application
Name=Google Chrome (macOS)
Comment=Unmodified macOS Chrome for Testing on Poly OS
Exec=/bin/chrome-mac --single-process --no-sandbox --test-type --disable-gpu --no-first-run --disable-features=WebUIReloadButton,WebUIToolbar,InitialWebUI --user-data-dir=/tmp/chrome file:///var/poly-chrome.html
Categories=Network;WebBrowser;
";

const POLY_CHROME_TEST_HTML: &str = r#"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<title>Poly OS — macOS Chrome 157</title>
<link rel="icon" type="image/svg+xml" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'%3E%3Crect width='32' height='32' rx='8' fill='%231e88e5'/%3E%3Ccircle cx='16' cy='16' r='8' fill='%23ff6347' stroke='%23ffffff' stroke-width='2.5'/%3E%3C/svg%3E">
<style>
  * { box-sizing: border-box; }
  body { margin: 0; font-family: Helvetica, Arial, sans-serif; background: #ff6347; color: #ffffff; }
  .hero { background: #1e88e5; padding: 36px 44px; border-bottom: 6px solid #0d47a1; }
  h1 { margin: 0 0 10px 0; font-size: 46px; font-weight: 700; letter-spacing: -0.5px; }
  .sub { font-size: 22px; opacity: 0.95; }
  .cards { display: flex; gap: 24px; padding: 36px 44px; }
  .card { flex: 1; background: #ffffff; color: #1a1a1a; border-radius: 14px; padding: 24px 28px; box-shadow: 0 8px 24px rgba(0,0,0,0.2); }
  .card h2 { margin: 0 0 10px 0; font-size: 24px; color: #0d47a1; }
  .card p { margin: 0; font-size: 18px; line-height: 1.5; }
  .badge { display: inline-block; margin-top: 16px; padding: 8px 16px; background: #2e7d32; color: #fff; border-radius: 8px; font-weight: 700; font-size: 18px; }
</style>
</head>
<body>
  <div class="hero">
    <h1>Poly OS — Live macOS Chrome</h1>
    <div class="sub">Unmodified Google Chrome for Testing 157.0.8103.38 (x86_64) running natively on Poly Desktop</div>
  </div>
  <div class="cards">
    <div class="card">
      <h2>Blink + Skia + Viz Software Compositor</h2>
      <p>Full multi-layer browser UI and HTML/CSS webpage composited via IOSurface, CoreAnimation CALayer, CoreText, and AppKit WindowServerBridge.</p>
    </div>
    <div class="card">
      <h2>Live V8 JavaScript Engine</h2>
      <p id="js-out">Running JavaScript...</p>
      <div class="badge" id="js-badge">Checking V8...</div>
    </div>
  </div>
  <script>
    const m = navigator.userAgent.match(/Chrome\/[\d.]+/);
    document.getElementById('js-out').textContent =
      'Rendered live in-guest by ' + (m ? m[0] : navigator.userAgent) +
      ' — viewport ' + window.innerWidth + 'x' + window.innerHeight +
      ' (2 + 2 = ' + (2 + 2) + ').';
    document.getElementById('js-badge').textContent = 'JS + DOM + CSS VERIFIED';
  </script>
</body>
</html>
"#;

/// Build (or reuse) a desktop ext4 disk with Poly Desktop (`poly-compositor`,
/// fonts, wallpapers, cursors), all 52 real macOS frameworks, `PolyCocoaDemo.app`,
/// and unmodified macOS Chrome for Testing.
pub fn desktop_disk(fresh: bool) -> Result<PathBuf> {
    let image = crate::root().join("target").join("poly-chrome-mac-desktop-disk.img");
    let stamp = image.with_extension("stamp");
    let work_dir = crate::root().join("target").join("chrome-mac-stubs");
    let staged = stage_system(&work_dir)?;
    let demo_bin = build_cocoa_demo_macho(&work_dir, &staged)?;
    let native_progs = crate::native::build()?;
    let desk_tree = crate::desktop::image_files(false, false)?;

    let mut parts: Vec<&[u8]> = vec![VERSION.as_bytes(), b"desktop-v2", &demo_bin, POLY_CHROME_TEST_HTML.as_bytes()];
    for f in &staged.files {
        parts.push(f.path.as_bytes());
        parts.push(&f.bytes);
    }
    for (name, bytes) in &native_progs {
        if crate::desktop::PROGRAMS.contains(&name.as_str()) {
            parts.push(name.as_bytes());
            parts.push(bytes);
        }
    }
    let print = crate::chromewin::fingerprint(&parts);
    if !fresh && image.exists() && std::fs::read_to_string(&stamp).is_ok_and(|s| s.trim() == print) {
        return Ok(image);
    }

    let mut tree = build_tree(&staged)?;
    for dir in ["usr/share/applications", "run/user/0", "root"] {
        tree.dir(dir, 0o755);
    }
    for name in crate::desktop::PROGRAMS {
        if let Some((_, bytes)) = native_progs.iter().find(|(n, _)| n == name) {
            tree.file(&format!("bin/{name}"), 0o755, bytes);
        }
    }
    for (path, mode, bytes) in desk_tree.files {
        tree.file(&path, mode, &bytes);
    }
    for (link, target) in desk_tree.symlinks {
        tree.symlink(&link, &target);
    }
    tree.file("Applications/PolyCocoaDemo.app/Contents/Info.plist", 0o644, COCOA_DEMO_PLIST.as_bytes());
    tree.file("Applications/PolyCocoaDemo.app/Contents/MacOS/PolyCocoaDemo", 0o755, &demo_bin);
    tree.file("usr/share/applications/poly-cocoa-demo.desktop", 0o644, COCOA_DEMO_DESKTOP.as_bytes());
    tree.file("usr/share/applications/google-chrome-mac.desktop", 0o644, CHROME_MAC_DESKTOP.as_bytes());
    tree.file("var/poly-chrome.html", 0o644, POLY_CHROME_TEST_HTML.as_bytes());

    let started = std::time::Instant::now();
    crate::rootdisk::write_image_poly_ext2(&tree, &image)?;
    std::fs::write(&stamp, &print).map_err(|e| format!("{}: {e}", stamp.display()))?;
    eprintln!(
        "==> chrome-mac desktop disk {} ({} entries, {:.0?})",
        image.display(),
        tree.entries.len(),
        started.elapsed()
    );
    Ok(image)
}

/// Boot Poly Desktop on virtio-gpu 1280x800 with QMP screenshot capture,
/// auto-launching either `PolyCocoaDemo.app` (`--mode cocoa`) or unmodified
/// macOS Chrome (`--mode chrome`).
fn desktop_command(args: &[String]) -> Result {
    let mut mode = String::from("cocoa");
    let mut seconds: u64 = 35;
    let mut fresh_disk = false;
    let mut release = false;
    let mut kernel_path: Option<PathBuf> = None;
    let mut extra_args: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--mode" => mode = it.next().ok_or("--mode needs cocoa or chrome")?.clone(),
            "--seconds" => {
                seconds =
                    it.next().ok_or("--seconds needs a number")?.parse().map_err(|e| format!("--seconds: {e}"))?;
            }
            "--fresh-disk" => fresh_disk = true,
            "--release" => release = true,
            "--kernel" => {
                kernel_path = Some(PathBuf::from(it.next().ok_or("--kernel needs a path")?));
            }
            "--args" => {
                let raw = it.next().ok_or("--args needs a value")?;
                extra_args.extend(raw.split_ascii_whitespace().map(str::to_string));
            }
            other => return Err(format!("chrome-mac desktop: unknown argument {other}")),
        }
    }

    let image = desktop_disk(fresh_disk)?;
    let kernel = match kernel_path {
        Some(p) => p,
        None => crate::build_kernel(release)?,
    };
    let work = crate::root().join("target/chrome-mac-desktop");
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let run_image = work.join("poly-chrome-mac-desktop-disk.img");
    std::fs::copy(&image, &run_image).map_err(|e| format!("{}: {e}", run_image.display()))?;
    let log = work.join(format!("desktop-{mode}.serial.log"));
    let shot_png = work.join(format!("desktop-{mode}.png"));
    let shot_ppm = work.join(format!("desktop-{mode}.ppm"));
    let _ = std::fs::remove_file(&log);
    let _ = std::fs::remove_file(&shot_png);
    let _ = std::fs::remove_file(&shot_ppm);

    let qmp_port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| format!("bind QMP port: {e}"))?;
        l.local_addr().map_err(|e| format!("QMP local_addr: {e}"))?.port()
    };

    let mut append = String::from(
        "poly.mount=virtio0:/ poly.init=/bin/poly-compositor poly.init.arg=--desktop \
         poly.init.arg=--exec console=ttyS0 poly.terminal=off poly.net=qemu",
    );
    match mode.as_str() {
        "cocoa" => {
            append.push_str(" poly.init.arg=/Applications/PolyCocoaDemo.app/Contents/MacOS/PolyCocoaDemo");
        }
        "chrome" => {
            append.push_str(" poly.init.arg=/bin/chrome-mac");
            let chrome_args: Vec<String> = if extra_args.is_empty() {
                vec![
                    "--single-process".into(),
                    "--no-sandbox".into(),
                    "--test-type".into(),
                    "--disable-gpu".into(),
                    "--no-first-run".into(),
                    "--disable-features=WebUIReloadButton,WebUIToolbar,InitialWebUI".into(),
                    "--user-data-dir=/tmp/chrome".into(),
                    "file:///var/poly-chrome.html".into(),
                ]
            } else {
                extra_args
            };
            for a in chrome_args {
                append.push_str(" poly.init.arg=");
                append.push_str(&a);
            }
        }
        other => return Err(format!("chrome-mac desktop: unknown --mode {other} (expected cocoa or chrome)")),
    }

    let mut cmd =
        crate::qemu_with(&kernel, MEMORY, CPUS, &append, crate::Devices::None, &format!("file:{}", log.display()));
    cmd.args(crate::desktop::devices());
    cmd.args(crate::rootdisk::drive_args(&run_image));
    cmd.args(crate::net::nic_args(None, false));
    cmd.args(["-qmp", &format!("tcp:127.0.0.1:{qmp_port},server=on,wait=off"), "-display", "none"])
        .stdin(std::process::Stdio::null());

    let started = std::time::Instant::now();
    let mut child = cmd.spawn().map_err(|e| format!("qemu failed: {e}"))?;
    let mut qmp = TcpQmp::connect(qmp_port, std::time::Duration::from_secs(20))?;

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    let mut captured = false;
    while std::time::Instant::now() < deadline {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            break;
        }
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        let ready = if mode == "cocoa" {
            text.contains("PolyCocoaDemo: window shown") && text.contains("shown at")
        } else {
            text.contains("shown at")
        };
        if ready {
            let wait_ms = if mode == "cocoa" {
                1500
            } else {
                let rem = deadline.saturating_duration_since(std::time::Instant::now()).as_millis() as u64;
                rem.clamp(8000, 20_000)
            };
            std::thread::sleep(std::time::Duration::from_millis(wait_ms));
            qmp.screendump(&shot_png)?;
            qmp.screendump(&shot_ppm)?;
            captured = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    if !captured {
        let _ = qmp.screendump(&shot_png);
        let _ = qmp.screendump(&shot_ppm);
    }
    qmp.quit();
    let _ = child.wait();

    let text = std::fs::read_to_string(&log).unwrap_or_default();
    println!("chrome-mac desktop ({mode}): {:.1?}", started.elapsed());
    println!("serial log: {}", log.display());
    println!("screenshot: {}", shot_png.display());
    for line in text.lines() {
        if line.contains("macOS Window Server")
            || line.contains("shown at")
            || line.contains("PolyCocoaDemo")
            || line.contains("ClearFirstBrowserWindowKeepAlive")
            || line.contains("fault")
            || line.contains("panic")
        {
            println!("  log: {}", crate::console::strip_ansi(line).trim());
        }
    }
    if shot_ppm.is_file() {
        let img = crate::screen::Image::read_ppm(&shot_ppm)?;
        let _ = std::fs::remove_file(&shot_ppm);
        let mut ocean_blue = 0usize;
        let mut coral_red = 0usize;
        let mut light_surface = 0usize;
        for px in img.rgb.chunks_exact(3) {
            let (r, g, b) = (px[0], px[1], px[2]);
            if (20..=45).contains(&r) && (125..=155).contains(&g) && (185..=215).contains(&b) {
                ocean_blue += 1;
            }
            if (225..=255).contains(&r) && (75..=105).contains(&g) && (50..=80).contains(&b) {
                coral_red += 1;
            }
            if r >= 235 && g >= 235 && b >= 235 {
                light_surface += 1;
            }
        }
        println!(
            "pixels ({}x{}): ocean_blue={ocean_blue}, coral_red={coral_red}, light_surface={light_surface}",
            img.width, img.height
        );
    }
    Ok(())
}

struct TcpQmp {
    reader: std::io::BufReader<std::net::TcpStream>,
    writer: std::net::TcpStream,
}

impl TcpQmp {
    fn connect(port: u16, timeout: std::time::Duration) -> Result<Self> {
        use std::io::BufRead;
        let deadline = std::time::Instant::now() + timeout;
        let stream = loop {
            match std::net::TcpStream::connect(("127.0.0.1", port)) {
                Ok(s) => break s,
                Err(e) if std::time::Instant::now() > deadline => return Err(format!("QMP tcp:{port}: {e}")),
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
            }
        };
        stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).map_err(|e| e.to_string())?;
        let writer = stream.try_clone().map_err(|e| e.to_string())?;
        let mut qmp = Self { reader: std::io::BufReader::new(stream), writer };
        let mut greeting = String::new();
        qmp.reader.read_line(&mut greeting).map_err(|e| format!("QMP greeting: {e}"))?;
        if !greeting.contains("\"QMP\"") {
            return Err(format!("not a QMP greeting: {greeting:?}"));
        }
        qmp.execute("qmp_capabilities", "{}")?;
        Ok(qmp)
    }

    fn execute(&mut self, command: &str, arguments: &str) -> Result<String> {
        use std::io::{BufRead, Write};
        writeln!(self.writer, "{{\"execute\": \"{command}\", \"arguments\": {arguments}}}")
            .map_err(|e| format!("QMP {command}: {e}"))?;
        loop {
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) => return Err(format!("QMP {command}: QEMU closed connection")),
                Ok(_) if line.contains("\"return\"") => return Ok(line),
                Ok(_) if line.contains("\"error\"") => return Err(format!("QMP {command}: {}", line.trim())),
                Ok(_) => {}
                Err(e) => return Err(format!("QMP {command}: {e}")),
            }
        }
    }

    fn screendump(&mut self, file: &Path) -> Result {
        let name = file.to_str().ok_or("screenshot path is not UTF-8")?;
        let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
        let format = if name.ends_with(".png") { ", \"format\": \"png\"" } else { "" };
        self.execute("screendump", &format!("{{\"filename\": \"{escaped}\"{format}}}")).map(drop)
    }

    fn quit(&mut self) {
        let _ = self.execute("quit", "{}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_chrome_x64_libraries_and_symbols() {
        let md = std::fs::read_to_string(crate::root().join(IMPORTS_DOC)).unwrap();
        let specs = parse_imports_doc(&md).unwrap();
        assert_eq!(specs.len(), 66, "expected 66 system libraries");
        let total: usize = specs.values().map(|s| s.symbols.len()).sum();
        assert_eq!(total, 2751, "expected 2751 distinct symbols");
        assert!(specs["/System/Library/Frameworks/ScreenCaptureKit.framework/Versions/A/ScreenCaptureKit"].weak);
        assert!(specs["/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/SkyLight"].weak);
        assert!(!specs["/usr/lib/libSystem.B.dylib"].weak);
        // Merged across libSystem / BSD (619) and Mach / XPC (85) = 704.
        assert_eq!(specs["/usr/lib/libSystem.B.dylib"].symbols.len(), 704);
        assert_eq!(specs["/System/Library/Frameworks/Cocoa.framework/Versions/A/Cocoa"].symbols.len(), 0);
        assert_eq!(specs["/usr/lib/libobjc.A.dylib"].symbols.len(), 61);
        assert_eq!(specs[crate::corefoundation::INSTALL].symbols.len(), 219);
    }

    #[test]
    fn short_names_and_data_classification() {
        assert_eq!(short_lib_name("/System/Library/Frameworks/CoreMIDI.framework/Versions/A/CoreMIDI"), "CoreMIDI");
        assert_eq!(short_lib_name("/System/Library/Frameworks/AppKit.framework/Versions/C/AppKit"), "AppKit");
        assert_eq!(short_lib_name("/usr/lib/libcups.2.dylib"), "libcups.2");
        assert!(is_data_symbol("_OBJC_CLASS_$_NSObject"));
        assert!(is_data_symbol("_kVTCompressionPropertyKey_RealTime"));
        assert!(is_data_symbol("_NSApplicationDidFinishLaunchingNotification"));
        assert!(is_data_symbol("___stack_chk_guard"));
        assert!(!is_data_symbol("_MIDIClientCreate"));
        assert!(!is_data_symbol("_cupsGetDests"));
        assert!(!is_data_symbol("_malloc"));
    }

    #[test]
    fn generates_valid_macho_stub_dylib_with_rust_lld() {
        let llc = rust_tool("llc").expect("llc in toolchain");
        let lld = rust_tool("rust-lld").expect("rust-lld in toolchain");
        let work = crate::root().join("target/test-chromemac-stub");
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).unwrap();
        let install = "/System/Library/Frameworks/PolyStubTest.framework/Versions/A/PolyStubTest";
        let syms = vec![
            "_OBJC_CLASS_$_FakeClass".to_string(),
            "_PolyTestFunc".to_string(),
            "_kPolyTestKey".to_string(),
            "_select$1050".to_string(),
        ];
        let out = work.join("PolyStubTest");
        let tools = StubTools { llc: &llc, lld: &lld, work_dir: &work, sysroot: &work };
        compile_and_link_stub(&tools, "unit", install, &syms, &[], &out).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        let m = MachO::parse(&bytes).expect("valid Mach-O");
        let id = m.dylib_id().expect("LC_ID_DYLIB");
        assert_eq!(id.name, install);
        let exported = exported_symbols_of(&bytes).unwrap();
        for s in &syms {
            assert!(exported.contains(s), "missing export {s} in {exported:?}");
        }
        assert_eq!(exported.len(), syms.len());
        // Verify zero runtime dependency on libSystem.
        assert_eq!(m.dylibs().count(), 0);
        // Verify patch_install_name works in place.
        let mut patched = bytes;
        let shorter = "/System/Library/Frameworks/PolyStubTest.framework/Versions/A/PSTest";
        patch_install_name(&mut patched, shorter).unwrap();
        let m2 = MachO::parse(&patched).unwrap();
        assert_eq!(m2.dylib_id().unwrap().name, shorter);
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn stub_ir_logs_once_via_darwin_write_syscall() {
        let ir = generate_stub_ir("CoreMIDI", &["_MIDIClientCreate".into(), "_OBJC_CLASS_$_Foo".into()]);
        assert!(ir.contains("stub: CoreMIDI: _MIDIClientCreate\\0A"));
        assert!(ir.contains("atomicrmw xchg"));
        assert!(ir.contains("33554436")); // 0x2000000 | SYS_write(4)
        assert!(ir.contains("define i64 @\"\\01_MIDIClientCreate\""));
        assert!(ir.contains("@\"\\01_OBJC_CLASS_$_Foo\" = global %objc_cls"));
        assert!(ir.contains("__DATA,__objc_classlist"));
    }

    #[test]
    fn cli_and_cmdline_parsing() {
        let a = parse_run_args(&[
            "--headless".into(),
            "--seconds".into(),
            "45".into(),
            "--args".into(),
            "--dump-dom https://example.com".into(),
            "--memory=2G".into(),
            "--cpus=2".into(),
            "--fresh-disk".into(),
            "--release".into(),
        ])
        .unwrap();
        assert!(a.headless && a.fresh_disk && a.release);
        assert_eq!(a.seconds, 45);
        assert_eq!(a.extra_args, ["--dump-dom", "https://example.com"]);
        assert_eq!(a.resource_args, ["--memory=2G", "--cpus=2"]);
        let cmdline = kernel_cmdline(&a);
        assert!(cmdline.contains("poly.init=/bin/chrome-mac"));
        assert!(cmdline.contains("poly.init.arg=--headless"));
        assert!(cmdline.contains("poly.init.arg=--dump-dom"));
        assert!(cmdline.contains("poly.init.arg=https://example.com"));

        let default_hl = parse_run_args(&["--headless".into()]).unwrap();
        let def_cmd = kernel_cmdline(&default_hl);
        assert!(def_cmd.contains("poly.init.arg=--disable-gpu"));
        assert!(def_cmd.contains("poly.init.arg=--no-sandbox"));
        assert!(def_cmd.contains("poly.init.arg=about:blank"));

        assert!(parse_run_args(&["--bogus".into()]).is_err());
        assert!(validate_member_rel("chrome-mac-x64/../evil").is_err());
        assert_eq!(validate_member_rel("chrome-mac-x64/Google Chrome for Testing.app/").unwrap(), APP_BUNDLE);
    }

    #[test]
    fn summary_parses_stubs_errors_faults_and_exit() {
        let log = "init: running /mnt/root/bin/chrome-mac\n\
                   stub: CoreMIDI: _MIDIClientCreate\r\n\
                   stub: CoreMIDI: _MIDIClientCreate\n\
                   stub: Security: _SecItemCopyMatching\n\
                   init: cannot run /mnt/root/bin/chrome-mac: SymbolNotFound\n\
                   kernel panic: boom\n\
                   POLY-EXIT: pid=2 code=1\n";
        let s = RunSummary::parse(log);
        assert_eq!(s.stubs, ["CoreMIDI: _MIDIClientCreate", "Security: _SecItemCopyMatching"]);
        assert_eq!(s.loader_errors.len(), 1);
        assert_eq!(s.faults.len(), 1);
        assert!(s.done);
        assert_eq!(s.exit.as_deref(), Some("POLY-EXIT: pid=2 code=1"));
    }

    #[test]
    fn symlink_and_dep_path_resolution() {
        let mut links = BTreeMap::new();
        links.insert(
            "/Applications/Google Chrome for Testing.app/Contents/Frameworks/Google Chrome for Testing Framework.framework/Versions/Current".into(),
            "157.0.8103.38".into(),
        );
        links.insert(
            "/Applications/Google Chrome for Testing.app/Contents/Frameworks/Google Chrome for Testing Framework.framework/Google Chrome for Testing Framework".into(),
            "Versions/Current/Google Chrome for Testing Framework".into(),
        );
        let helper = "/Applications/Google Chrome for Testing.app/Contents/Frameworks/Google Chrome for Testing Framework.framework/Versions/157.0.8103.38/Helpers/web_app_shortcut_copier";
        let deps = expand_dep("@executable_path/../Google Chrome for Testing Framework", helper, helper, &[]);
        assert_eq!(
            deps,
            [
                "/Applications/Google Chrome for Testing.app/Contents/Frameworks/Google Chrome for Testing Framework.framework/Versions/157.0.8103.38/Google Chrome for Testing Framework"
            ]
        );
        let fw_link = "/Applications/Google Chrome for Testing.app/Contents/Frameworks/Google Chrome for Testing Framework.framework/Google Chrome for Testing Framework";
        assert_eq!(
            resolve_symlinks(fw_link, &links),
            "/Applications/Google Chrome for Testing.app/Contents/Frameworks/Google Chrome for Testing Framework.framework/Versions/157.0.8103.38/Google Chrome for Testing Framework"
        );
        assert_eq!(normalize_posix("/a/b/../c//./d"), "/a/c/d");
        let rpath_deps =
            expand_dep("@rpath/libfoo.dylib", "/app/MacOS/exe", "/app/MacOS/exe", &["@executable_path/../lib".into()]);
        assert_eq!(rpath_deps, ["/app/lib/libfoo.dylib"]);
    }
}
