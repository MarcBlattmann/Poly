//! Builder, linker, cache, and `poly-macho` verifier for Poly's own macOS
//! `Metal`, `OpenGL`, `CFNetwork`, and `Network` frameworks.
//!
//! Kept separate from `macfw.rs` to avoid merge conflicts with parallel
//! framework branches. Builds each standalone `personalities/xnu/frameworks/*`
//! crate for `x86_64-apple-darwin` with `-Zbuild-std=core,compiler_builtins,alloc`,
//! links with `rust-lld -flavor darwin` against Poly's `libSystem`, `libobjc`,
//! and `CoreFoundation` as needed, verifies every dylib with `poly-macho`
//! against `coverage/macos/api/<Framework>.framework.json`, and caches all
//! four under `target/macfw-net-cache/<hash>/`.

use crate::{Result, cargo, corefoundation, libobjc, libsystem, ntdll, root, step};
use poly_macho::MachO;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

const TARGET: &str = "x86_64-apple-darwin";
const MIN_MACOS: &str = "13.0";
const LIBOBJC_INSTALL: &str = "/usr/lib/libobjc.A.dylib";
const RUSTFLAGS: &str = "-Ctarget-cpu=x86-64";
const LINK_FLAGS: &[&str] = &["-flavor", "darwin", "-arch", "x86_64", "-dylib", "-fixup_chains", "-dead_strip"];

/// Configuration for one framework built by `cargo xtask macfw-net`.
pub struct NetFramework {
    pub name: &'static str,
    pub crate_dir: &'static str,
    pub logic_dir: &'static str,
    pub archive: &'static str,
    pub exports_file: &'static str,
    pub file: &'static str,
    pub install: &'static str,
    pub compatibility: &'static str,
    pub current: &'static str,
    pub sdk_json: &'static str,
    pub needs_objc: bool,
    pub needs_cf: bool,
}

pub const METAL: NetFramework = NetFramework {
    name: "metal",
    crate_dir: "personalities/xnu/frameworks/metal",
    logic_dir: "crates/poly-mac-metal",
    archive: "libmetal.a",
    exports_file: "Metal.txt",
    file: "Metal",
    install: "/System/Library/Frameworks/Metal.framework/Versions/A/Metal",
    compatibility: "1",
    current: "306.7.5",
    sdk_json: "Metal.framework.json",
    needs_objc: true,
    needs_cf: true,
};

pub const OPENGL: NetFramework = NetFramework {
    name: "opengl",
    crate_dir: "personalities/xnu/frameworks/opengl",
    logic_dir: "crates/poly-mac-metal",
    archive: "libopengl.a",
    exports_file: "OpenGL.txt",
    file: "OpenGL",
    install: "/System/Library/Frameworks/OpenGL.framework/Versions/A/OpenGL",
    compatibility: "1",
    current: "1",
    sdk_json: "OpenGL.framework.json",
    needs_objc: false,
    needs_cf: false,
};

pub const CFNETWORK: NetFramework = NetFramework {
    name: "cfnetwork",
    crate_dir: "personalities/xnu/frameworks/cfnetwork",
    logic_dir: "crates/poly-cfnetwork",
    archive: "libcfnetwork.a",
    exports_file: "CFNetwork.txt",
    file: "CFNetwork",
    install: "/System/Library/Frameworks/CFNetwork.framework/Versions/A/CFNetwork",
    compatibility: "1",
    current: "1410.0.3",
    sdk_json: "CFNetwork.framework.json",
    needs_objc: true,
    needs_cf: true,
};

pub const NETWORK: NetFramework = NetFramework {
    name: "network",
    crate_dir: "personalities/xnu/frameworks/network",
    logic_dir: "crates/poly-mac-network",
    archive: "libnetwork.a",
    exports_file: "Network.txt",
    file: "Network",
    install: "/System/Library/Frameworks/Network.framework/Versions/A/Network",
    compatibility: "1",
    current: "1",
    sdk_json: "Network.framework.json",
    needs_objc: false,
    needs_cf: false,
};

pub const ALL: &[&NetFramework] = &[&METAL, &OPENGL, &CFNETWORK, &NETWORK];

static ENSURING: Mutex<()> = Mutex::new(());

/// `cargo xtask macfw-net [--out DIR] [--cache-key]`.
pub fn command(args: &[String]) -> Result {
    if args.iter().any(|a| a == "--cache-key") {
        println!("macfw-net-{:016x}", hash_inputs(&root())?);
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

/// All four frameworks as files of a Poly tree: `(path without leading '/', bytes)`.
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

/// Build (if needed), verify, and cache all four frameworks under
/// `target/macfw-net-cache/<hash>/`, returning the cache directory path.
pub fn ensure() -> Result<PathBuf> {
    let _one = ENSURING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = root();
    let key = hash_inputs(&root)?;
    let cache = ntdll::cache_dir(&root).with_file_name("macfw-net-cache");
    let cached = cache.join(format!("{key:016x}"));
    if ALL.iter().all(|fw| cached.join(fw.file).is_file()) {
        return Ok(cached);
    }
    let started = std::time::Instant::now();
    let work = root.join("target").join("macfw-net");
    let out = work.join("out");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;

    let sysroot = work.join("sysroot");
    stage_sysroot(&sysroot)?;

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
        "macfw-net (Metal, OpenGL, CFNetwork, Network) built in {:.0?}, cached as {}",
        started.elapsed(),
        cached.display()
    ));
    Ok(cached)
}

fn inputs(root: &Path) -> Result<Vec<PathBuf>> {
    ntdll::inputs_from(
        root,
        &[
            METAL.crate_dir,
            OPENGL.crate_dir,
            CFNETWORK.crate_dir,
            NETWORK.crate_dir,
            METAL.logic_dir,
            CFNETWORK.logic_dir,
            NETWORK.logic_dir,
        ],
        &["rust-toolchain.toml", "tools/xtask/src/macfw_net.rs"],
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

fn cargo_for_target(fw: &NetFramework, subcommand: &str, target_dir: &Path) -> Result<Command> {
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

fn stage_sysroot(sysroot: &Path) -> Result {
    let _ = std::fs::remove_dir_all(sysroot);
    for (path, bytes) in libsystem::tree_files()? {
        write_sysroot_file(sysroot, &path, &bytes)?;
    }
    let (objc_path, objc_bytes) = libobjc::tree_file()?;
    write_sysroot_file(sysroot, &objc_path, &objc_bytes)?;
    let (cf_path, cf_bytes) = corefoundation::tree_file()?;
    write_sysroot_file(sysroot, &cf_path, &cf_bytes)?;
    Ok(())
}

fn build_one(fw: &NetFramework, fw_work: &Path, sysroot: &Path, out: &Path) -> Result {
    let _ = fw_work;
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
        .arg(sysroot.join("usr/lib/libSystem.B.dylib"));
    if fw.needs_objc {
        cmd.arg(sysroot.join(LIBOBJC_INSTALL.trim_start_matches('/')));
    }
    if fw.needs_cf {
        cmd.arg(sysroot.join(corefoundation::INSTALL.trim_start_matches('/')));
    }
    cmd.arg("-o").arg(out.join(fw.file));
    step(&format!("link {} (rust-lld, Mach-O)", fw.file), &mut cmd)
}

fn read_exports(fw: &NetFramework) -> Result<BTreeSet<String>> {
    let p = root().join(fw.crate_dir).join("exports").join(fw.exports_file);
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

fn sdk_names(fw: &NetFramework) -> Result<BTreeSet<String>> {
    let p = root().join("coverage/macos/api").join(fw.sdk_json);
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

fn verify_one(fw: &NetFramework, p: &Path) -> Result {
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
    let mut allowed = vec!["/usr/lib/libSystem.B.dylib"];
    if fw.needs_objc {
        allowed.push(LIBOBJC_INSTALL);
    }
    if fw.needs_cf {
        allowed.push(corefoundation::INSTALL);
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
    let listed = read_exports(fw)?;
    if exported != listed {
        let missing: Vec<_> = listed.difference(&exported).collect();
        let extra: Vec<_> = exported.difference(&listed).collect();
        return Err(err(format!("exports differ from the list: missing {missing:?}, extra {extra:?}")));
    }
    let sdk = sdk_names(fw)?;
    let foreign: Vec<_> = listed.iter().filter(|s| !sdk.contains(&map_name(s))).collect();
    if !foreign.is_empty() {
        return Err(err(format!("exports names not in SDK {}: {foreign:?}", fw.sdk_json)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macfw_net_exports_are_all_real_sdk_names() {
        for fw in ALL {
            let sdk = sdk_names(fw).unwrap();
            let listed = read_exports(fw).unwrap();
            assert!(!listed.is_empty(), "{} exports empty", fw.name);
            let foreign: Vec<_> = listed.iter().filter(|s| !sdk.contains(&map_name(s))).collect();
            assert!(foreign.is_empty(), "{}: foreign exports {foreign:?}", fw.name);
        }
    }

    #[test]
    fn macfw_net_covers_all_75_chrome_x64_imports() {
        let chrome_metal = [
            "_MTLCommonCounterSetTimestamp",
            "_MTLCommonCounterTimestamp",
            "_MTLCopyAllDevices",
            "_MTLCopyAllDevicesWithObserver",
            "_MTLCreateSystemDefaultDevice",
            "_MTLDeviceRemovalRequestedNotification",
            "_MTLDeviceWasRemovedNotification",
            "_OBJC_CLASS_$_MTLArgumentDescriptor",
            "_OBJC_CLASS_$_MTLBlitPassDescriptor",
            "_OBJC_CLASS_$_MTLCaptureDescriptor",
            "_OBJC_CLASS_$_MTLCaptureManager",
            "_OBJC_CLASS_$_MTLCommandQueueDescriptor",
            "_OBJC_CLASS_$_MTLCompileOptions",
            "_OBJC_CLASS_$_MTLComputePassDescriptor",
            "_OBJC_CLASS_$_MTLComputePipelineDescriptor",
            "_OBJC_CLASS_$_MTLCounterSampleBufferDescriptor",
            "_OBJC_CLASS_$_MTLDepthStencilDescriptor",
            "_OBJC_CLASS_$_MTLFunctionConstantValues",
            "_OBJC_CLASS_$_MTLIndirectCommandBufferDescriptor",
            "_OBJC_CLASS_$_MTLLogStateDescriptor",
            "_OBJC_CLASS_$_MTLRenderPassDescriptor",
            "_OBJC_CLASS_$_MTLRenderPipelineColorAttachmentDescriptor",
            "_OBJC_CLASS_$_MTLRenderPipelineDescriptor",
            "_OBJC_CLASS_$_MTLSamplerDescriptor",
            "_OBJC_CLASS_$_MTLSharedEventListener",
            "_OBJC_CLASS_$_MTLStencilDescriptor",
            "_OBJC_CLASS_$_MTLTextureDescriptor",
            "_OBJC_CLASS_$_MTLVertexAttributeDescriptor",
            "_OBJC_CLASS_$_MTLVertexBufferLayoutDescriptor",
            "_OBJC_CLASS_$_MTLVertexDescriptor",
        ];
        let chrome_opengl = ["_CGLChoosePixelFormat", "_CGLReleasePixelFormat"];
        let chrome_cfnetwork = [
            "_CFNetworkCopyProxiesForURL",
            "_CFNetworkExecuteProxyAutoConfigurationURL",
            "_NSURLSessionTaskPriorityHigh",
            "_OBJC_CLASS_$_NSHTTPURLResponse",
            "_OBJC_CLASS_$_NSMutableURLRequest",
            "_OBJC_CLASS_$_NSNetService",
            "_OBJC_CLASS_$_NSNetServiceBrowser",
            "_OBJC_CLASS_$_NSURLProtocol",
            "_OBJC_CLASS_$_NSURLRequest",
            "_OBJC_CLASS_$_NSURLSession",
            "_OBJC_CLASS_$_NSURLSessionConfiguration",
            "_OBJC_METACLASS_$_NSURLProtocol",
            "_kCFProxyHostNameKey",
            "_kCFProxyPortNumberKey",
            "_kCFProxyTypeAutoConfigurationJavaScript",
            "_kCFProxyTypeAutoConfigurationURL",
            "_kCFProxyTypeHTTP",
            "_kCFProxyTypeHTTPS",
            "_kCFProxyTypeKey",
            "_kCFProxyTypeNone",
            "_kCFProxyTypeSOCKS",
        ];
        let chrome_network = [
            "__nw_parameters_configure_protocol_default_configuration",
            "__nw_parameters_configure_protocol_disable",
            "_nw_browse_descriptor_create_bonjour_service",
            "_nw_browse_result_copy_endpoint",
            "_nw_browse_result_get_changes",
            "_nw_browser_cancel",
            "_nw_browser_create",
            "_nw_browser_set_browse_results_changed_handler",
            "_nw_browser_set_queue",
            "_nw_browser_set_state_changed_handler",
            "_nw_browser_start",
            "_nw_endpoint_get_bonjour_service_name",
            "_nw_error_get_error_code",
            "_nw_interface_get_type",
            "_nw_parameters_create_secure_tcp",
            "_nw_path_enumerate_interfaces",
            "_nw_path_get_status",
            "_nw_path_monitor_cancel",
            "_nw_path_monitor_create",
            "_nw_path_monitor_set_queue",
            "_nw_path_monitor_set_update_handler",
            "_nw_path_monitor_start",
        ];

        assert_eq!(chrome_metal.len() + chrome_opengl.len() + chrome_cfnetwork.len() + chrome_network.len(), 75);

        let check = |fw: &NetFramework, want: &[&str]| {
            let have = read_exports(fw).unwrap();
            let missing: Vec<_> = want.iter().filter(|s| !have.contains(**s)).collect();
            assert!(missing.is_empty(), "{} missing Chrome imports: {missing:?}", fw.name);
        };
        check(&METAL, &chrome_metal);
        check(&OPENGL, &chrome_opengl);
        check(&CFNETWORK, &chrome_cfnetwork);
        check(&NETWORK, &chrome_network);
    }

    #[test]
    fn macfw_net_inputs_include_all_crates() {
        let files = inputs(&root()).unwrap();
        for want in [
            "crates/poly-mac-metal/src/lib.rs",
            "crates/poly-cfnetwork/src/lib.rs",
            "crates/poly-mac-network/src/lib.rs",
            "personalities/xnu/frameworks/metal/src/lib.rs",
            "personalities/xnu/frameworks/opengl/src/lib.rs",
            "personalities/xnu/frameworks/cfnetwork/src/lib.rs",
            "personalities/xnu/frameworks/network/src/lib.rs",
            "tools/xtask/src/macfw_net.rs",
        ] {
            assert!(files.iter().any(|f| f == Path::new(want)), "{want} not in macfw_net inputs");
        }
    }
}
