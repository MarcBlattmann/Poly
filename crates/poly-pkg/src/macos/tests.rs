use super::*;
use crate::remove::{self, Disk};
use alloc::collections::BTreeMap;
use alloc::vec;
use poly_mac_pkg::install::MemoryFs;
use poly_mac_pkg::{
    BLKX_RAW, BlkxRun, KOLY_MAGIC, KOLY_SIZE, MISH_MAGIC, ODC_HEADER_LEN, XAR_MAGIC, XAR_MIN_HEADER_SIZE,
};

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

fn deflate_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let chunks: Vec<&[u8]> = if data.is_empty() { vec![&[][..]] } else { data.chunks(65_535).collect() };
    for (idx, chunk) in chunks.iter().enumerate() {
        let is_final = u8::from(idx + 1 == chunks.len());
        out.push(is_final);
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    out
}

fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    out.extend_from_slice(&deflate_stored(data));
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn base64_encode(data: &[u8]) -> String {
    const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TBL[((n >> 18) & 63) as usize] as char);
        out.push(TBL[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TBL[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TBL[(n & 63) as usize] as char } else { '=' });
    }
    out
}

fn sample_info_plist(id: &str, name: &str, display: &str, ver: &str, exec: &str, icon: &str) -> Vec<u8> {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict>\
         <key>CFBundleIdentifier</key><string>{id}</string>\
         <key>CFBundleName</key><string>{name}</string>\
         <key>CFBundleDisplayName</key><string>{display}</string>\
         <key>CFBundleShortVersionString</key><string>{ver}</string>\
         <key>CFBundleExecutable</key><string>{exec}</string>\
         <key>CFBundleIconFile</key><string>{icon}</string>\
         </dict></plist>"
    )
    .into_bytes()
}

fn build_odc_cpio(entries: &[(&str, u32, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (ino, &(name, mode, body)) in (1u32..).zip(entries.iter()) {
        let name_bytes = name.as_bytes();
        let namesize = name_bytes.len() + 1;
        let hdr = format!(
            "070707{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:011o}{:06o}{:011o}",
            0,
            ino,
            mode,
            0,
            0,
            1,
            0,
            1_700_000_000u32,
            namesize,
            body.len()
        );
        assert_eq!(hdr.len(), ODC_HEADER_LEN);
        out.extend_from_slice(hdr.as_bytes());
        out.extend_from_slice(name_bytes);
        out.push(0);
        out.extend_from_slice(body);
    }
    let trailer = b"TRAILER!!!\0";
    let hdr = format!(
        "070707{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:011o}{:06o}{:011o}",
        0,
        0,
        0,
        0,
        0,
        1,
        0,
        0,
        trailer.len(),
        0
    );
    out.extend_from_slice(hdr.as_bytes());
    out.extend_from_slice(trailer);
    out
}

fn build_test_pkg(package_id: &str, version: &str, title: &str, app_dir: &str, exe: &str, icon: &str) -> Vec<u8> {
    let plist = sample_info_plist(package_id, title, title, version, exe, icon);
    let cpio = build_odc_cpio(&[
        (app_dir, 0o040755, b""),
        (&format!("{app_dir}/Contents"), 0o040755, b""),
        (&format!("{app_dir}/Contents/MacOS"), 0o040755, b""),
        (&format!("{app_dir}/Contents/Resources"), 0o040755, b""),
        (&format!("{app_dir}/Contents/Info.plist"), 0o100644, &plist),
        (&format!("{app_dir}/Contents/MacOS/{exe}"), 0o100755, b"\xcf\xfa\xed\xfe"),
        (&format!("{app_dir}/Contents/Resources/{icon}"), 0o100644, b"icns"),
    ]);
    let pkg_info = format!(
        "<pkg-info format-version=\"2\" identifier=\"{package_id}\" version=\"{version}\" install-location=\"/Applications\"/>"
    );
    let files: [(&str, &[u8], u32); 2] = [("PackageInfo", pkg_info.as_bytes(), 0o644), ("Payload", &cpio, 0o644)];

    let mut heap = Vec::new();
    let mut toc = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?><xar><toc>");
    for (idx, (name, raw, mode)) in files.iter().enumerate() {
        let offset = heap.len();
        heap.extend_from_slice(raw);
        toc.push_str(&format!(
            "<file id=\"{}\"><name>{name}</name><type>file</type><mode>{mode:04o}</mode>\
             <data><offset>{offset}</offset><length>{}</length><size>{}</size>\
             <encoding style=\"application/octet-stream\"/></data></file>",
            idx + 1,
            raw.len(),
            raw.len()
        ));
    }
    toc.push_str("</toc></xar>");

    let toc_bytes = toc.as_bytes();
    let toc_z = zlib_stored(toc_bytes);
    let mut out = Vec::new();
    out.extend_from_slice(&XAR_MAGIC);
    out.extend_from_slice(&(XAR_MIN_HEADER_SIZE as u16).to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&(toc_z.len() as u64).to_be_bytes());
    out.extend_from_slice(&(toc_bytes.len() as u64).to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // no TOC checksum
    out.extend_from_slice(&toc_z);
    out.extend_from_slice(&heap);
    out
}

fn encode_hfs_key(parent_id: u32, name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let key_len = 4 + 2 + units.len() * 2;
    let mut k = Vec::with_capacity(2 + key_len);
    k.extend_from_slice(&(key_len as u16).to_be_bytes());
    k.extend_from_slice(&parent_id.to_be_bytes());
    k.extend_from_slice(&(units.len() as u16).to_be_bytes());
    for u in units {
        k.extend_from_slice(&u.to_be_bytes());
    }
    k
}

fn encode_folder_record(parent_id: u32, name: &str, cnid: u32, mode: u32) -> Vec<u8> {
    let mut r = encode_hfs_key(parent_id, name);
    let mut body = [0u8; 88];
    body[0..2].copy_from_slice(&1u16.to_be_bytes());
    body[8..12].copy_from_slice(&cnid.to_be_bytes());
    body[42..44].copy_from_slice(&(mode as u16).to_be_bytes());
    r.extend_from_slice(&body);
    r
}

fn encode_file_record(
    parent_id: u32,
    name: &str,
    cnid: u32,
    mode: u32,
    logical_size: u64,
    start_block: u32,
    block_count: u32,
) -> Vec<u8> {
    let mut r = encode_hfs_key(parent_id, name);
    let mut body = [0u8; 248];
    body[0..2].copy_from_slice(&2u16.to_be_bytes());
    body[8..12].copy_from_slice(&cnid.to_be_bytes());
    body[42..44].copy_from_slice(&(mode as u16).to_be_bytes());
    body[88..96].copy_from_slice(&logical_size.to_be_bytes());
    body[100..104].copy_from_slice(&block_count.to_be_bytes());
    body[104..108].copy_from_slice(&start_block.to_be_bytes());
    body[108..112].copy_from_slice(&block_count.to_be_bytes());
    r.extend_from_slice(&body);
    r
}

fn encode_leaf_node(records: &[Vec<u8>], node_size: usize) -> Vec<u8> {
    let mut node = vec![0u8; node_size];
    node[8] = (-1i8) as u8;
    node[10..12].copy_from_slice(&(records.len() as u16).to_be_bytes());
    let mut cursor = 14usize;
    for (i, rec) in records.iter().enumerate() {
        let off_pos = node_size - 2 * (i + 1);
        node[off_pos..off_pos + 2].copy_from_slice(&(cursor as u16).to_be_bytes());
        node[cursor..cursor + rec.len()].copy_from_slice(rec);
        cursor += rec.len();
    }
    let sentinel_pos = node_size - 2 * (records.len() + 1);
    node[sentinel_pos..sentinel_pos + 2].copy_from_slice(&(cursor as u16).to_be_bytes());
    node
}

fn build_test_dmg(id: &str, title: &str, version: &str, app_dir: &str, exe: &str) -> Vec<u8> {
    let block_size = 512usize;
    let node_size = 512usize;
    let plist = sample_info_plist(id, title, title, version, exe, "app.icns");
    let exe_bytes = b"\xcf\xfa\xed\xfe\x07\x00\x00\x01".to_vec();

    let catalog_start_block = 4u32;
    let catalog_node_count = 4usize; // 1 header + 3 leaves
    let plist_block = catalog_start_block + catalog_node_count as u32;
    let exe_block = plist_block + 1;
    let total_blocks = exe_block + 2;
    let mut vol = vec![0u8; total_blocks as usize * block_size];

    let vh = &mut vol[1024..1024 + 512];
    vh[0..2].copy_from_slice(b"H+");
    vh[2..4].copy_from_slice(&4u16.to_be_bytes());
    vh[40..44].copy_from_slice(&(block_size as u32).to_be_bytes());
    vh[44..48].copy_from_slice(&total_blocks.to_be_bytes());
    vh[272..280].copy_from_slice(&((catalog_node_count * node_size) as u64).to_be_bytes());
    vh[284..288].copy_from_slice(&(catalog_node_count as u32).to_be_bytes());
    vh[288..292].copy_from_slice(&catalog_start_block.to_be_bytes());
    vh[292..296].copy_from_slice(&(catalog_node_count as u32).to_be_bytes());

    let leaf1 = encode_leaf_node(
        &[
            encode_folder_record(2, app_dir, 16, 0o040755),
            encode_folder_record(16, "Contents", 17, 0o040755),
            encode_folder_record(17, "MacOS", 18, 0o040755),
        ],
        node_size,
    );
    let leaf2 = encode_leaf_node(
        &[encode_file_record(17, "Info.plist", 19, 0o100644, plist.len() as u64, plist_block, 1)],
        node_size,
    );
    let leaf3 =
        encode_leaf_node(&[encode_file_record(18, exe, 20, 0o100755, exe_bytes.len() as u64, exe_block, 1)], node_size);

    let cat_off = catalog_start_block as usize * block_size;
    vol[cat_off + 8] = 1; // header node
    vol[cat_off + 10..cat_off + 12].copy_from_slice(&1u16.to_be_bytes());
    vol[cat_off + 24..cat_off + 28].copy_from_slice(&1u32.to_be_bytes()); // firstLeafNode = 1
    vol[cat_off + 32..cat_off + 34].copy_from_slice(&(node_size as u16).to_be_bytes());

    let mut leaf1 = leaf1;
    leaf1[0..4].copy_from_slice(&2u32.to_be_bytes());
    let mut leaf2 = leaf2;
    leaf2[0..4].copy_from_slice(&3u32.to_be_bytes());
    vol[cat_off + node_size..cat_off + 2 * node_size].copy_from_slice(&leaf1);
    vol[cat_off + 2 * node_size..cat_off + 3 * node_size].copy_from_slice(&leaf2);
    vol[cat_off + 3 * node_size..cat_off + 4 * node_size].copy_from_slice(&leaf3);

    let po = plist_block as usize * block_size;
    vol[po..po + plist.len()].copy_from_slice(&plist);
    let eo = exe_block as usize * block_size;
    vol[eo..eo + exe_bytes.len()].copy_from_slice(&exe_bytes);

    let total_sectors = total_blocks as u64;
    let runs = [BlkxRun {
        entry_type: BLKX_RAW,
        comment: 0,
        sector_start: 0,
        sector_count: total_sectors,
        comp_offset: 0,
        comp_length: vol.len() as u64,
    }];
    let mut mish = vec![0u8; 204 + 40];
    mish[0..4].copy_from_slice(&MISH_MAGIC);
    mish[4..8].copy_from_slice(&1u32.to_be_bytes());
    mish[16..24].copy_from_slice(&total_sectors.to_be_bytes());
    mish[200..204].copy_from_slice(&1u32.to_be_bytes());
    mish[204..208].copy_from_slice(&runs[0].entry_type.to_be_bytes());
    mish[212..220].copy_from_slice(&runs[0].sector_start.to_be_bytes());
    mish[220..228].copy_from_slice(&runs[0].sector_count.to_be_bytes());
    mish[228..236].copy_from_slice(&runs[0].comp_offset.to_be_bytes());
    mish[236..244].copy_from_slice(&runs[0].comp_length.to_be_bytes());

    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <plist version=\"1.0\"><dict>\
         <key>resource-fork</key><dict>\
         <key>blkx</key><array><dict>\
         <key>Name</key><string>Apple_HFS</string>\
         <key>ID</key><string>0</string>\
         <key>Data</key><data>{}</data>\
         </dict></array>\
         </dict></dict></plist>",
        base64_encode(&mish)
    );
    let xml_bytes = xml.as_bytes();
    let mut koly = [0u8; KOLY_SIZE];
    koly[0..4].copy_from_slice(&KOLY_MAGIC);
    koly[4..8].copy_from_slice(&4u32.to_be_bytes());
    koly[8..12].copy_from_slice(&(KOLY_SIZE as u32).to_be_bytes());
    koly[32..40].copy_from_slice(&(vol.len() as u64).to_be_bytes());
    koly[216..224].copy_from_slice(&(vol.len() as u64).to_be_bytes());
    koly[224..232].copy_from_slice(&(xml_bytes.len() as u64).to_be_bytes());
    koly[492..500].copy_from_slice(&total_sectors.to_be_bytes());

    let mut out = Vec::with_capacity(vol.len() + xml_bytes.len() + KOLY_SIZE);
    out.extend_from_slice(&vol);
    out.extend_from_slice(xml_bytes);
    out.extend_from_slice(&koly);
    out
}

struct MemFsDisk<'a>(&'a MemoryFs);

impl Disk for MemFsDisk<'_> {
    fn list(&self, dir: &str) -> Vec<String> {
        let prefix = format!("{}/", dir.trim_end_matches('/'));
        self.0
            .paths()
            .into_iter()
            .filter_map(|p| p.strip_prefix(&prefix))
            .map(|rest| rest.split('/').next().unwrap_or(rest).to_string())
            .collect::<alloc::collections::BTreeSet<String>>()
            .into_iter()
            .collect()
    }

    fn read(&self, path: &str) -> Option<String> {
        self.0.read_file(path).ok().and_then(|b| String::from_utf8(b).ok())
    }

    fn size(&self, path: &str) -> Option<u64> {
        match self.0.entry(path)? {
            poly_mac_pkg::MemoryEntry::File { data, .. } => Some(data.len() as u64),
            _ => None,
        }
    }
}

#[test]
fn pkg_inspect_install_plan_and_uninstall_roundtrip() {
    let pkg = build_test_pkg("com.example.hello", "2.1.0", "Hello Mac", "HelloMac.app", "HelloMac", "hello.icns");
    assert_eq!(crate::format::detect(&pkg), Some(crate::format::Format::MacPkg));

    let info = inspect_pkg(&pkg).expect("inspect pkg");
    assert_eq!(info.kind, MacKind::Pkg);
    assert_eq!(info.name, "Hello Mac");
    assert_eq!(info.version, "2.1.0");
    assert_eq!(info.bundle_id, "com.example.hello");
    assert_eq!(info.package_id, "com.example.hello");
    assert_eq!(info.bundle_name, "HelloMac.app");
    assert_eq!(info.summary, "Installs HelloMac.app into /Applications");
    assert_eq!(info.kind_label(), "macOS package (.pkg)");
    assert!(info.installed_size > 0);

    let mut fs = MemoryFs::new();
    let data_home = "/home/poly/.local/share";
    let config = default_config();
    let outcome = install_package(&mut fs, MacKind::Pkg, &pkg, data_home, &config).expect("install pkg");
    assert_eq!(outcome.package_id, "com.example.hello");
    assert_eq!(outcome.entries.len(), 1);
    let (desk_id, desk_name, desk_icon) = &outcome.entries[0];
    assert_eq!(desk_id, "poly-macos-com-example-hello.desktop");
    assert_eq!(desk_name, "Hello Mac");
    assert_eq!(desk_icon.as_deref(), Some("/Applications/HelloMac.app/Contents/Resources/hello.icns"));

    // Files landed in /Applications with executable mode preserved.
    assert!(fs.exists("/Applications/HelloMac.app/Contents/Info.plist"));
    assert_eq!(fs.file_mode("/Applications/HelloMac.app/Contents/MacOS/HelloMac"), Some(0o755));
    assert!(fs.exists(&outcome.receipt_path));

    // XDG launcher entry exists and is discovered by remove::removable & remove::plan.
    let desk_path = format!("{data_home}/applications/{desk_id}");
    assert!(fs.exists(&desk_path));
    let rem = remove::removable(&MemFsDisk(&fs), data_home);
    assert_eq!(rem, core::slice::from_ref(desk_id));
    let plan = remove::plan(desk_id, data_home, &MemFsDisk(&fs)).expect("removal plan");
    assert_eq!(plan.app, "Hello Mac");
    assert!(matches!(
        &plan.removal,
        crate::installer::Removal::Mac { package_id, kind: MacKind::Pkg, version, size }
            if package_id == "com.example.hello" && version == "2.1.0" && *size > 0
    ));

    // Uninstall cleans up app bundle, receipt, .launcher, and XDG .desktop entry.
    let ids: Vec<String> = plan.apps.iter().map(|(id, _)| id.clone()).collect();
    let report = uninstall_package(&mut fs, "com.example.hello", &ids, data_home, RECEIPTS_DIR).expect("uninstall pkg");
    assert!(report.receipt_removed);
    assert!(report.removed_files >= 3);
    assert!(report.removed_launchers >= 1);
    assert!(!fs.exists("/Applications/HelloMac.app/Contents/MacOS/HelloMac"));
    assert!(!fs.exists("/Applications/HelloMac.app"));
    assert!(!fs.exists(&outcome.receipt_path));
    assert!(!fs.exists(&desk_path));
    assert!(remove::removable(&MemFsDisk(&fs), data_home).is_empty());
}

#[test]
fn dmg_inspect_install_plan_and_uninstall_roundtrip() {
    let dmg = build_test_dmg("org.poly.sketch", "Sketch", "3.4.5", "Sketch.app", "Sketch");
    let tail = &dmg[dmg.len() - KOLY_SIZE..];
    assert_eq!(
        crate::format::detect_with_path("/home/poly/Downloads/Sketch.dmg", &dmg[..64], Some(tail)),
        Some(crate::format::Format::MacDmg)
    );

    let info = inspect_dmg(&dmg).expect("inspect dmg");
    assert_eq!(info.kind, MacKind::Dmg);
    assert_eq!(info.name, "Sketch");
    assert_eq!(info.version, "3.4.5");
    assert_eq!(info.bundle_id, "org.poly.sketch");
    assert_eq!(info.bundle_name, "Sketch.app");
    assert_eq!(info.kind_label(), "macOS disk image (.dmg)");

    let mut fs = MemoryFs::new();
    let data_home = "/home/poly/.local/share";
    let config = default_config();
    let outcome = install_package(&mut fs, MacKind::Dmg, &dmg, data_home, &config).expect("install dmg");
    let desk_id = &outcome.entries[0].0;
    assert_eq!(desk_id, "poly-macos-org-poly-sketch.desktop");
    assert!(fs.exists("/Applications/Sketch.app/Contents/Info.plist"));
    assert_eq!(fs.file_mode("/Applications/Sketch.app/Contents/MacOS/Sketch"), Some(0o755));

    let desk_bytes = fs.read_file(&format!("{data_home}/applications/{desk_id}")).unwrap();
    let desk_text = core::str::from_utf8(&desk_bytes).unwrap();
    assert_eq!(desktop_value(desk_text, KIND_KEY), Some("dmg"));
    assert_eq!(desktop_value(desk_text, PACKAGE_ID_KEY), Some("org.poly.sketch"));
    assert_eq!(desktop_value(desk_text, BUNDLE_PATH_KEY), Some("/Applications/Sketch.app"));

    let plan = remove::plan(desk_id, data_home, &MemFsDisk(&fs)).expect("dmg removal plan");
    assert!(matches!(
        &plan.removal,
        crate::installer::Removal::Mac { package_id, kind: MacKind::Dmg, version, .. }
            if package_id == "org.poly.sketch" && version == "3.4.5"
    ));

    let ids: Vec<String> = plan.apps.iter().map(|(id, _)| id.clone()).collect();
    let report = uninstall_package(&mut fs, "org.poly.sketch", &ids, data_home, RECEIPTS_DIR).expect("uninstall dmg");
    assert!(report.receipt_removed);
    assert!(!fs.exists("/Applications/Sketch.app"));
    assert!(!fs.exists(&format!("{data_home}/applications/{desk_id}")));
}

#[test]
fn desktop_file_strips_newlines_from_metadata() {
    let launcher = LauncherEntry {
        name: "Evil\nExec=/bin/sh".into(),
        identifier: "com.evil.app".into(),
        bundle_path: "/Applications/Evil.app".into(),
        exec_path: Some("/Applications/Evil.app/Contents/MacOS/Evil".into()),
        icon_path: None,
        version: Some("1.0\r\nHidden=true".into()),
    };
    let text = desktop_file(&launcher, "com.evil.app", MacKind::Pkg, "/Library/Receipts/poly/com.evil.app.receipt");
    let mut keys = BTreeMap::new();
    for (k, v) in appimage::desktop_keys(&text) {
        assert_ne!(k, "Hidden", "newline injection must be blocked");
        keys.insert(k, v);
    }
    assert_eq!(keys.get("Name").copied(), Some("Evil Exec=/bin/sh"));
}

#[test]
fn arm64_only_pkg_and_app_bundle_refused_with_friendly_message() {
    let plist = sample_info_plist("com.apple.silicon", "SiliconApp", "Silicon App", "1.0", "SiliconApp", "icon");
    let arm64_exe = [0xCF, 0xFA, 0xED, 0xFE, 0x0C, 0x00, 0x00, 0x01];
    let x86_exe = [0xCF, 0xFA, 0xED, 0xFE, 0x07, 0x00, 0x00, 0x01];

    // Direct `.app` bundle inspection rejects arm64-only with the exact friendly message.
    let err = inspect_app_bundle("SiliconApp.app", Some(&plist), Some(&arm64_exe)).unwrap_err();
    assert_eq!(err, Error::Arm64OnlyMacApp);
    assert_eq!(err.describe(), "ARM64-only macOS app; x86_64 or Universal binary required on x86_64 Poly");

    // Installer model surfaces Phase::Refused with the friendly message.
    let model = crate::installer::Installer::for_mac("/Applications/SiliconApp.app", Err(err));
    assert_eq!(
        model.phase,
        crate::installer::Phase::Refused(String::from(
            "ARM64-only macOS app; x86_64 or Universal binary required on x86_64 Poly"
        ))
    );

    // Direct `.app` bundle inspection accepts x86_64.
    let ok = inspect_app_bundle("SiliconApp.app", Some(&plist), Some(&x86_exe)).expect("x86_64 accepted");
    assert_eq!(ok.arch, MacArch::X86_64);

    // Flat `.pkg` containing an arm64-only Mach-O executable is rejected cleanly.
    let cpio = build_odc_cpio(&[
        ("SiliconApp.app/Contents/Info.plist", 0o100644, &plist),
        ("SiliconApp.app/Contents/MacOS/SiliconApp", 0o100755, &arm64_exe),
    ]);
    let pkg_info = b"<pkg-info format-version=\"2\" identifier=\"com.apple.silicon\" version=\"1.0\" install-location=\"/Applications\"/>";
    let mut heap = Vec::new();
    let mut toc = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?><xar><toc>");
    for (idx, (name, raw)) in [("PackageInfo", pkg_info.as_slice()), ("Payload", cpio.as_slice())].iter().enumerate() {
        let offset = heap.len();
        heap.extend_from_slice(raw);
        toc.push_str(&format!(
            "<file id=\"{}\"><name>{name}</name><type>file</type><mode>0644</mode>\
             <data><offset>{offset}</offset><length>{}</length><size>{}</size>\
             <encoding style=\"application/octet-stream\"/></data></file>",
            idx + 1,
            raw.len(),
            raw.len()
        ));
    }
    toc.push_str("</toc></xar>");
    let toc_z = zlib_stored(toc.as_bytes());
    let mut pkg_bytes = Vec::new();
    pkg_bytes.extend_from_slice(&XAR_MAGIC);
    pkg_bytes.extend_from_slice(&(XAR_MIN_HEADER_SIZE as u16).to_be_bytes());
    pkg_bytes.extend_from_slice(&1u16.to_be_bytes());
    pkg_bytes.extend_from_slice(&(toc_z.len() as u64).to_be_bytes());
    pkg_bytes.extend_from_slice(&(toc.len() as u64).to_be_bytes());
    pkg_bytes.extend_from_slice(&0u32.to_be_bytes());
    pkg_bytes.extend_from_slice(&toc_z);
    pkg_bytes.extend_from_slice(&heap);

    let pkg_err = inspect_pkg(&pkg_bytes).unwrap_err();
    assert_eq!(pkg_err, Error::Arm64OnlyMacApp);
    assert_eq!(pkg_err.describe(), ARM64_ONLY_MESSAGE);
}
