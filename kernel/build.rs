use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-arg-bins=-T{dir}/linker.ld");
    println!("cargo:rerun-if-changed=linker.ld");
    build_vdso(Path::new(&dir));
    embed_ntdll();
    embed_win32();
    embed_wow64();
}

/// Where `cargo xtask` names the directory with our `kernelbase.dll`,
/// `kernel32.dll` and the test program `k32test.exe` (ADR 0079), cached by
/// content hash like `ntdll` (`tools/xtask/src/win32.rs`).
const WIN32_ENV: &str = "POLY_WIN32_DIR";

/// Copy the Win32 modules to `$OUT_DIR`, which the kernel embeds
/// (`nt::KERNELBASE`, `nt::KERNEL32`, `nt::K32TEST`). Without `xtask` they
/// are empty files: that kernel starts Windows programs that need only
/// `ntdll`.
fn embed_win32() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-env-changed={WIN32_ENV}");
    let dir = std::env::var_os(WIN32_ENV).map(PathBuf::from);
    if dir.is_none() {
        println!("cargo:warning={WIN32_ENV} is not set: this kernel has no kernel32.dll (build with `cargo xtask`)");
    }
    // advapi32.dll and a32test.exe: ADR 0083; ucrtbase.dll, msvcrt.dll and
    // crttest.exe: ADR 0084; user32.dll and oleaut32.dll: ADR 0087.
    for name in [
        "kernelbase.dll",
        "kernel32.dll",
        "k32test.exe",
        "contest.exe",
        "advapi32.dll",
        "a32test.exe",
        "ucrtbase.dll",
        "msvcrt.dll",
        "crttest.exe",
        // ADR 0094.
        "crtloctest.exe",
        // ADR 0087.
        "user32.dll",
        "oleaut32.dll",
        // ADR 0096.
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
        "userenv.dll",
        // ADR 0155: file version information.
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
        // ADR 0220: the COM activation process.
        "comlaunch.exe",
        // ADR 0226: the Task Scheduler.
        "taskschd.dll",
        "schedsvc.exe",
        // ADR 0199.
        "vcruntime140.dll",
        "vcruntime140_1.dll",
        "msvcp140.dll",
        "msvcp140_1.dll",
        // ADR 0221.
        "services.exe",
        // ADR 0222.
        "explorer.exe",
        // ADR 0240.
        "cmd.exe",
        // ADR 0230.
        "polyopen.exe",
        // The Windows Firewall's COM objects.
        "hnetcfg.dll",
        // AlphaBlend (it was a generated stub DLL).
        "msimg32.dll",
    ] {
        match &dir {
            Some(d) => {
                let path = d.join(name);
                println!("cargo:rerun-if-changed={}", path.display());
                std::fs::copy(&path, out.join(name)).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                // ADR 0199: a DLL the user's installer may replace carries Poly's marker, which the
                // layout looks for (`create::OWN_COPY_MARKER`).
                if name.starts_with("vcruntime140") || name.starts_with("msvcp140") {
                    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                    assert!(
                        bytes.windows(OWN_COPY_MARKER.len()).any(|w| w == OWN_COPY_MARKER),
                        "{name} lacks Poly's own-copy marker (ADR 0199)"
                    );
                }
            }
            None => std::fs::write(out.join(name), []).expect("write an empty module"),
        }
    }
    embed_stub_dlls(&out, dir.as_deref());
}

/// The generated system DLLs (ADR 0155, step 10: `poly-stubs`' `system` module): `xtask` writes them next to
/// the Win32 modules and lists their file names in `stub-dlls.txt`. The kernel gets one table of
/// `(file name, bytes)` (`nt::STUB_DLLS`), empty without `xtask`.
fn embed_stub_dlls(out: &Path, dir: Option<&Path>) {
    let mut table = String::from("pub static STUB_DLLS: &[(&str, &[u8])] = &[\n");
    if let Some(d) = dir {
        let list = d.join("stub-dlls.txt");
        println!("cargo:rerun-if-changed={}", list.display());
        for name in std::fs::read_to_string(&list).unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty())
        {
            let path = d.join(name);
            println!("cargo:rerun-if-changed={}", path.display());
            let embedded = format!("stub-{name}");
            std::fs::copy(&path, out.join(&embedded)).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            table.push_str(&format!("    ({name:?}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{embedded}\"))),\n"));
        }
    }
    table.push_str("];\n");
    std::fs::write(out.join("stub_dlls.rs"), table).expect("write stub_dlls.rs");
}

/// Where `cargo xtask` names the directory with the 32-bit modules (ADR 0186): the i686
/// `ntdll.dll`, `kernelbase.dll`, `kernel32.dll` and the 32-bit test programs
/// (`tools/xtask/src/wow64.rs`).
const WOW64_ENV: &str = "POLY_WOW64_DIR";

/// Copy the 32-bit modules to `$OUT_DIR/wow64-<name>`, which the kernel embeds
/// (`nt::NTDLL32`, ...). Without `xtask` they are empty files: that kernel refuses 32-bit
/// programs as before.
fn embed_wow64() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-env-changed={WOW64_ENV}");
    let dir = std::env::var_os(WOW64_ENV).map(PathBuf::from);
    if dir.is_none() {
        println!(
            "cargo:warning={WOW64_ENV} is not set: this kernel runs no 32-bit programs (build with `cargo xtask`)"
        );
    }
    // The modules the kernel names (`nt::NTDLL32`, ...) and the test programs; always present
    // (empty without `xtask`).
    let mut names: Vec<String> = [
        "ntdll.dll",
        "kernelbase.dll",
        "kernel32.dll",
        "win32u.dll",
        "gdi32.dll",
        "user32.dll",
        "hello32.exe",
        "gui32.exe",
        "sys32.exe",
        "safeseh32.exe",
        "ansi32.exe",
        "msgloop32.exe",
    ]
    .iter()
    .map(|n| n.to_string())
    .collect();
    // Every other DLL of the directory (ADR 0186 stage 3: advapi32, ole32, ...) and every other
    // program (the 32-bit system programs: cmd.exe) goes into SysWOW64 by the layout, through the
    // generated table `WOW64_DLLS`.
    let mut system_programs: Vec<String> = Vec::new();
    if let Some(d) = &dir {
        let mut extra: Vec<String> = std::fs::read_dir(d)
            .unwrap_or_else(|e| panic!("{}: {e}", d.display()))
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| (n.ends_with(".dll") || n.ends_with(".exe")) && !names.contains(n))
            .collect();
        extra.sort();
        system_programs = extra.iter().filter(|n| n.ends_with(".exe")).cloned().collect();
        names.extend(extra);
    }
    let mut table = String::from(
        "/// Every 32-bit system DLL `cargo xtask wow64` built (generated by `kernel/build.rs`).
pub static WOW64_DLLS: &[(&str, &[u8])] = &[
",
    );
    for name in &names {
        let to = out.join(format!("wow64-{name}"));
        match &dir {
            Some(d) => {
                let path = d.join(name);
                println!("cargo:rerun-if-changed={}", path.display());
                std::fs::copy(&path, &to).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            }
            None => std::fs::write(&to, []).expect("write an empty module"),
        }
        if name.ends_with(".dll") || system_programs.contains(name) {
            table.push_str(&format!(
                "    ({name:?}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/wow64-{name}\"))),
"
            ));
        }
    }
    table.push_str(
        "];
",
    );
    std::fs::write(out.join("wow64_dlls.rs"), table).expect("write the 32-bit module table");
}

/// Where `cargo xtask` names our `ntdll.dll` (ADR 0071): built once per
/// source version and cached by content hash (`tools/xtask/src/ntdll.rs`),
/// so the kernel build itself never runs the `-Zbuild-std` compile.
const NTDLL_ENV: &str = "POLY_NTDLL_DLL";

/// Copy our `ntdll.dll` to `$OUT_DIR/ntdll.dll`, which the kernel embeds
/// (`nt::ntdll`). A build without `xtask` (a bare `cargo build` in
/// `kernel/`) gets an empty file and a warning: that kernel boots, but
/// cannot start Windows programs.
fn embed_ntdll() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("ntdll.dll");
    println!("cargo:rerun-if-env-changed={NTDLL_ENV}");
    match std::env::var_os(NTDLL_ENV) {
        Some(path) => {
            let path = PathBuf::from(path);
            println!("cargo:rerun-if-changed={}", path.display());
            std::fs::copy(&path, &out).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
        None => {
            println!("cargo:warning={NTDLL_ENV} is not set: this kernel has no ntdll.dll (build with `cargo xtask`)");
            std::fs::write(&out, []).expect("write an empty ntdll.dll");
        }
    }
}

/// The vDSO's source, linker script and version script, and the crate it
/// shares with the kernel (ADR 0044).
const VDSO_DIR: &str = "src/arch/x86_64/vdso";
const VDSO_DATA_CRATE: &str = "../crates/poly-vdso/src/lib.rs";

/// Build the vDSO (`src/arch/x86_64/vdso/vdso.rs`) into `$OUT_DIR/vdso.so`,
/// which the kernel embeds. The pinned `rustc` compiles `poly-vdso` and the
/// vDSO for the bare-metal target, position independent, and its
/// `rust-lld` links them as a shared object with our linker and version
/// scripts. The result must have one loadable segment and no relocations:
/// nothing relocates a vDSO.
fn build_vdso(kernel: &Path) {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let src = kernel.join(VDSO_DIR);
    for file in ["vdso.rs", "vdso.lds", "vdso.ver"] {
        println!("cargo:rerun-if-changed={VDSO_DIR}/{file}");
    }
    println!("cargo:rerun-if-changed={VDSO_DATA_CRATE}");
    let common = [
        "--edition=2024",
        "--target=x86_64-unknown-none",
        "-Cpanic=abort",
        "-Copt-level=2",
        "-Crelocation-model=pie",
        "-Cdebuginfo=0",
        "-Cforce-unwind-tables=yes",
    ];
    run(Command::new(&rustc)
        .args(common)
        .args(["--crate-type=rlib", "--crate-name=poly_vdso", "--out-dir"])
        .arg(&out)
        .arg(kernel.join(VDSO_DATA_CRATE)));
    let image = out.join("vdso.so");
    run(Command::new(&rustc)
        .args(common)
        .args(["--crate-type=bin", "--crate-name=vdso", "-Clto=fat", "-Ccodegen-units=1", "--extern"])
        .arg(format!("poly_vdso={}", out.join("libpoly_vdso.rlib").display()))
        .args(["-Clink-arg=--no-pie", "-Clink-arg=-shared", "-Clink-arg=-znorelro"])
        .arg(format!("-Clink-arg=-T{}", src.join("vdso.lds").display()))
        .arg(format!("-Clink-arg=--version-script={}", src.join("vdso.ver").display()))
        .args(["-Clink-arg=--hash-style=both", "-Clink-arg=--build-id=none", "-Clink-arg=-soname=linux-vdso.so.1"])
        .arg("-o")
        .arg(&image)
        .arg(src.join("vdso.rs")));
    let bytes = std::fs::read(&image).expect("read the vDSO image");
    if let Err(why) = check_vdso(&bytes) {
        panic!("{}: {why}", image.display());
    }
}

fn run(cmd: &mut Command) {
    let status = cmd.status().unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
    assert!(status.success(), "{cmd:?} failed ({status})");
}

fn u16_at(b: &[u8], at: usize) -> u64 {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap()).into()
}

fn u32_at(b: &[u8], at: usize) -> u64 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap()).into()
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// What the kernel relies on (ELF-64 gABI layouts): a shared object with
/// exactly one `PT_LOAD`, at address 0, file offset 0, readable and
/// executable but not writable, file size equal to memory size, and a
/// `PT_DYNAMIC` without relocation tables (`DT_RELA`, `DT_REL`,
/// `DT_JMPREL`, `DT_TEXTREL`).
fn check_vdso(b: &[u8]) -> Result<(), String> {
    const ET_DYN: u64 = 3;
    const PT_LOAD: u64 = 1;
    const PT_DYNAMIC: u64 = 2;
    const PF_W: u64 = 2;
    const RELOCATION_TAGS: [u64; 4] = [7, 17, 23, 22];
    if b.len() < 64 || &b[..4] != b"\x7fELF" || u16_at(b, 16) != ET_DYN {
        return Err("not an ELF shared object".into());
    }
    let (phoff, phentsize, phnum) = (u64_at(b, 32) as usize, u16_at(b, 54) as usize, u16_at(b, 56) as usize);
    let mut loads = 0;
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        let (ty, flags, offset) = (u32_at(b, ph), u32_at(b, ph + 4), u64_at(b, ph + 8) as usize);
        let (vaddr, filesz, memsz) = (u64_at(b, ph + 16), u64_at(b, ph + 32), u64_at(b, ph + 40));
        match ty {
            PT_LOAD => {
                loads += 1;
                if vaddr != 0 || offset != 0 || flags & PF_W != 0 || filesz != memsz {
                    return Err(format!("unexpected PT_LOAD: vaddr {vaddr:#x}, offset {offset:#x}, flags {flags:#x}"));
                }
            }
            PT_DYNAMIC => {
                for entry in b[offset..offset + filesz as usize].chunks_exact(16) {
                    let tag = u64_at(entry, 0);
                    if RELOCATION_TAGS.contains(&tag) {
                        return Err(format!("the vDSO needs relocations (dynamic tag {tag})"));
                    }
                }
            }
            _ => {}
        }
    }
    if loads != 1 {
        return Err(format!("{loads} loadable segments, expected one"));
    }
    Ok(())
}

/// `poly_personality_nt::layout::create::OWN_COPY_MARKER` (ADR 0199), which Poly's own
/// `vcruntime140*.dll` and `msvcp140.dll` must contain.
const OWN_COPY_MARKER: &[u8] = b"Poly's own copy of a Visual C++ runtime DLL (ADR 0199)";
